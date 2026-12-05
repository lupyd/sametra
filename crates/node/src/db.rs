//! The event database: SQLite, on disk (`store/events.db`) or in memory, under a
//! size limit. It is where events live; memory holds only a cache of decoded
//! ones (see `store.rs`), and the operating system's page cache keeps the hot
//! pages of this file in memory, as for any database.
//!
//! Tables: `events` (each kept event as it travels, with the columns queries
//! need), `tags` (every value of every one-letter tag, so any tag filter is an
//! index lookup), and `counts` (per event: posts under it, citations of it, and
//! its use, which decays). Writes go into one open transaction, committed on
//! every flush (every few seconds) or every `BATCH` writes; this node's own
//! events are committed at once.

use crate::event::*;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use std::path::Path;

/// Bumped when the layout changes; an older database is recreated (it is a cache).
const SCHEMA: i64 = 5;
/// Bytes counted per event and per indexed tag value on top of the event itself.
const ROW_OVERHEAD: u64 = 160;
const TAG_OVERHEAD: u64 = 60;
/// Writes per transaction, at most.
const BATCH: usize = 5000;

pub struct Db {
    conn: Connection,
    limit: u64,
    bytes: u64,
    rows: u64,
    on_disk: bool,
    /// writes in the open transaction (0: none open)
    pending: usize,
}

impl Drop for Db {
    fn drop(&mut self) {
        self.commit();
    }
}

fn id_of(b: &[u8]) -> Option<Id> {
    Id::from_bytes(b)
}
fn h32(b: &[u8]) -> Option<H32> {
    Some(H32(b.try_into().ok()?))
}

/// A tag value as the `tags` table holds it: a type byte (0 text, 1 bytes), then
/// the value, so text and bytes never collide.
pub fn tag_key(v: &Value) -> Vec<u8> {
    match v {
        Value::Text(t) => [&[0u8][..], t.as_bytes()].concat(),
        Value::Raw(b) => [&[1u8][..], b].concat(),
    }
}

/// The one-letter tags of `e` the `tags` table indexes: (name, value), each once.
fn indexed_tags(e: &Event) -> Vec<(String, Vec<u8>)> {
    let mut v: Vec<(String, Vec<u8>)> = e
        .tags
        .iter()
        .filter(|t| t.len() >= 2)
        .filter_map(|t| {
            let name = t[0].text()?;
            (name.chars().count() == 1).then(|| (name.to_string(), tag_key(&t[1])))
        })
        .collect();
    v.sort();
    v.dedup();
    v
}

impl Db {
    /// On disk at `path`, or in memory (nothing written) when None.
    pub fn open(path: Option<&Path>, limit: u64) -> Result<Db, String> {
        let at = |e: rusqlite::Error| match path {
            Some(p) => format!("{}: {e}", p.display()),
            None => e.to_string(),
        };
        let mut conn = match path {
            Some(p) => Connection::open(p),
            None => Connection::open_in_memory(),
        }
        .map_err(at)?;
        if let Some(p) = path {
            let version: i64 = conn
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .map_err(at)?;
            if version != SCHEMA {
                drop(conn);
                for ext in ["", "-wal", "-shm"] {
                    let _ = std::fs::remove_file(format!("{}{ext}", p.display()));
                }
                conn = Connection::open(p).map_err(at)?;
            }
        }
        // auto_vacuum has to be chosen before the first table exists
        conn.execute_batch(&format!(
            "PRAGMA auto_vacuum = INCREMENTAL;
             PRAGMA journal_mode = {};
             PRAGMA synchronous = NORMAL;
             PRAGMA temp_store = MEMORY;
             CREATE TABLE IF NOT EXISTS events (
                 id BLOB NOT NULL UNIQUE,
                 created_at INTEGER NOT NULL,
                 kind INTEGER NOT NULL,
                 pubkey BLOB NOT NULL,
                 d TEXT,
                 top INTEGER NOT NULL DEFAULT 0,
                 root BLOB,
                 protected INTEGER NOT NULL DEFAULT 0,
                 data BLOB NOT NULL
             );
             CREATE INDEX IF NOT EXISTS events_time ON events (created_at, id);
             CREATE INDEX IF NOT EXISTS events_kind ON events (kind, created_at, id);
             CREATE INDEX IF NOT EXISTS events_author ON events (pubkey, kind, d);
             CREATE INDEX IF NOT EXISTS events_author_time ON events (pubkey, created_at, id);
             CREATE INDEX IF NOT EXISTS events_top ON events (created_at) WHERE top = 1;
             CREATE TABLE IF NOT EXISTS tags (
                 name TEXT NOT NULL,
                 value BLOB NOT NULL,
                 created_at INTEGER NOT NULL,
                 id BLOB NOT NULL,
                 PRIMARY KEY (name, value, created_at, id)
             ) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS tags_id ON tags (id);
             CREATE TABLE IF NOT EXISTS counts (
                 id BLOB PRIMARY KEY,
                 under INTEGER NOT NULL DEFAULT 0,
                 cites INTEGER NOT NULL DEFAULT 0,
                 pop REAL NOT NULL DEFAULT 0,
                 pop_at INTEGER NOT NULL DEFAULT 0
             ) WITHOUT ROWID;
             PRAGMA user_version = {SCHEMA};",
            if path.is_some() { "WAL" } else { "MEMORY" }
        ))
        .map_err(at)?;
        let (rows, bytes, tags): (i64, i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(length(data)), 0), (SELECT COUNT(*) FROM tags) FROM events",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(at)?;
        Ok(Db {
            conn,
            limit,
            bytes: bytes as u64 + tags as u64 * TAG_OVERHEAD,
            rows: rows as u64,
            on_disk: path.is_some(),
            pending: 0,
        })
    }

    pub fn on_disk(&self) -> bool {
        self.on_disk
    }
    pub fn size(&self) -> u64 {
        self.bytes + self.rows * ROW_OVERHEAD
    }
    pub fn limit(&self) -> u64 {
        self.limit
    }
    pub fn set_limit(&mut self, bytes: u64) {
        self.limit = bytes;
    }
    pub fn events(&self) -> u64 {
        self.rows
    }

    /// Into the open transaction (opening one if needed).
    fn write(&mut self) {
        if self.pending == 0 && self.conn.execute_batch("BEGIN").is_err() {
            return;
        }
        self.pending += 1;
        if self.pending >= BATCH {
            self.commit();
        }
    }

    /// Commit what is written so far.
    pub fn commit(&mut self) {
        if self.pending > 0 {
            self.pending = 0;
            if let Err(e) = self.conn.execute_batch("COMMIT") {
                tracing::warn!(error = %e, "could not commit the event database");
            }
        }
    }

    /// Store an event (its encoded form `data`); false if it was already here.
    pub fn put(&mut self, e: &Event, data: &[u8], protected: bool) -> bool {
        self.write();
        let d = (e.is_replaceable() || e.is_param_replaceable()).then(|| e.d_tag().to_string());
        let top = e.kind == K_POST && e.parent().is_none();
        let root = (e.kind == K_POST)
            .then(|| e.root())
            .flatten()
            .map(|r| r.0.to_vec());
        let r = self
            .conn
            .prepare_cached(
                "INSERT OR IGNORE INTO events (id, created_at, kind, pubkey, d, top, root, protected, data)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .and_then(|mut s| {
                s.execute(params![
                    &e.id.0[..],
                    e.created_at as i64,
                    e.kind,
                    &e.pubkey.0[..],
                    d,
                    top,
                    root,
                    protected,
                    data
                ])
            });
        match r {
            Ok(1) => {}
            Ok(_) => return false,
            Err(err) => {
                tracing::warn!(error = %err, "could not store an event");
                return false;
            }
        }
        self.rows += 1;
        self.bytes += data.len() as u64;
        for (name, value) in indexed_tags(e) {
            let _ = self
                .conn
                .prepare_cached(
                    "INSERT OR IGNORE INTO tags (name, value, created_at, id) VALUES (?1, ?2, ?3, ?4)",
                )
                .and_then(|mut s| s.execute(params![name, value, e.created_at as i64, &e.id.0[..]]));
            self.bytes += TAG_OVERHEAD;
        }
        // counters on what it sits under and what it cites
        if e.kind == K_POST {
            for a in e.ancestors() {
                self.count(&a, "under", 1);
            }
        }
        for q in quoted(e) {
            self.count(&q, "cites", 1);
        }
        true
    }

    fn count(&mut self, id: &Id, col: &str, by: i64) {
        let q = format!(
            "INSERT INTO counts (id, {col}) VALUES (?1, MAX(?2, 0))
             ON CONFLICT (id) DO UPDATE SET {col} = MAX({col} + ?2, 0)"
        );
        let _ = self
            .conn
            .prepare_cached(&q)
            .and_then(|mut s| s.execute(params![&id.0[..], by]));
    }

    /// An event's encoded form.
    pub fn get(&self, id: &Id) -> Option<Vec<u8>> {
        self.conn
            .prepare_cached("SELECT data FROM events WHERE id = ?1")
            .and_then(|mut s| s.query_row([&id.0[..]], |r| r.get(0)).optional())
            .ok()
            .flatten()
    }
    pub fn contains(&self, id: &Id) -> bool {
        self.conn
            .prepare_cached("SELECT 1 FROM events WHERE id = ?1")
            .and_then(|mut s| s.exists([&id.0[..]]))
            .unwrap_or(false)
    }

    /// Forget an event (`e`, decoded, to undo its counters).
    pub fn delete(&mut self, e: &Event) {
        self.write();
        let size: Option<i64> = self
            .conn
            .prepare_cached("DELETE FROM events WHERE id = ?1 RETURNING length(data)")
            .and_then(|mut s| s.query_row([&e.id.0[..]], |r| r.get(0)).optional())
            .ok()
            .flatten();
        let Some(n) = size else {
            return;
        };
        self.rows = self.rows.saturating_sub(1);
        self.bytes = self.bytes.saturating_sub(n as u64);
        let tags = self
            .conn
            .prepare_cached("DELETE FROM tags WHERE id = ?1")
            .and_then(|mut s| s.execute([&e.id.0[..]]))
            .unwrap_or(0);
        self.bytes = self.bytes.saturating_sub(tags as u64 * TAG_OVERHEAD);
        if e.kind == K_POST {
            for a in e.ancestors() {
                self.count(&a, "under", -1);
            }
        }
        for q in quoted(e) {
            self.count(&q, "cites", -1);
        }
    }

    /// (created_at, id) of every version of a replaceable event held.
    pub fn replaceable(&self, pk: &H32, kind: u32, d: &str) -> Vec<(u64, Id)> {
        self.conn
            .prepare_cached(
                "SELECT created_at, id FROM events WHERE pubkey = ?1 AND kind = ?2 AND COALESCE(d, '') = ?3",
            )
            .and_then(|mut s| {
                s.query_map(params![&pk.0[..], kind, d], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
                })
                .map(|rows| {
                    rows.flatten()
                        .filter_map(|(t, i)| Some((t as u64, id_of(&i)?)))
                        .collect()
                })
            })
            .unwrap_or_default()
    }

    /// Ids of events with an `e` or `q` tag naming `id`.
    pub fn referencing(&self, id: &Id) -> Vec<Id> {
        let key = tag_key(&Value::from(*id));
        self.conn
            .prepare_cached("SELECT id FROM tags WHERE name IN ('e', 'q') AND value = ?1")
            .and_then(|mut s| {
                s.query_map([&key], |r| r.get::<_, Vec<u8>>(0))
                    .map(|rows| rows.flatten().filter_map(|b| id_of(&b)).collect())
            })
            .unwrap_or_default()
    }

    /// The query for `f` (everything but `search` and tag conditions with longer
    /// names, which the caller checks), selecting `cols` of `e` (events), newest
    /// first, at most `limit`. With ids, the id index leads; with a tag
    /// condition, the tag index does (its rows are in time order per value);
    /// otherwise the time, kind or author index.
    fn select(f: &Filter, cols: &str, limit: usize) -> (String, Vec<rusqlite::types::Value>) {
        use rusqlite::types::Value as V;
        let list = |n: usize| vec!["?"; n.max(1)].join(",");
        let since = V::from(f.since.unwrap_or(0).min(i64::MAX as u64) as i64);
        let until = V::from(f.until.unwrap_or(i64::MAX as u64).min(i64::MAX as u64) as i64);
        let tags: Vec<&(String, Vec<Value>)> = f
            .tags
            .iter()
            .filter(|(n, _)| n.chars().count() == 1)
            .collect();
        let mut a: Vec<V> = vec![];
        let mut w: Vec<String> = vec![];
        let values = |a: &mut Vec<V>, vals: &[V]| {
            a.extend_from_slice(vals);
            if vals.is_empty() {
                a.push(V::Null);
            }
        };
        let lead_tag = f.ids.is_none() && !tags.is_empty();
        let (from, time, order) = if lead_tag {
            let (name, vals) = tags[0];
            w.push(format!("t.name = ? AND t.value IN ({})", list(vals.len())));
            a.push(V::from(name.clone()));
            let keys: Vec<V> = vals.iter().map(|v| V::from(tag_key(v))).collect();
            values(&mut a, &keys);
            (
                "tags t CROSS JOIN events e ON e.id = t.id",
                "t.created_at",
                "t.created_at DESC, t.id DESC",
            )
        } else if f.ids.is_none() && f.authors.is_some() {
            // a few authors among many: their index, whatever the planner guesses
            (
                "events e INDEXED BY events_author_time",
                "e.created_at",
                "e.created_at DESC, e.id DESC",
            )
        } else {
            ("events e", "e.created_at", "e.created_at DESC, e.id DESC")
        };
        w.push(format!("{time} >= ? AND {time} <= ?"));
        a.push(since);
        a.push(until);
        if let Some(ids) = &f.ids {
            w.push(format!("e.id IN ({})", list(ids.len())));
            let v: Vec<V> = ids.iter().map(|i| V::from(i.0.to_vec())).collect();
            values(&mut a, &v);
        }
        if let Some(k) = &f.kinds {
            w.push(format!("e.kind IN ({})", list(k.len())));
            let v: Vec<V> = k.iter().map(|k| V::from(*k as i64)).collect();
            values(&mut a, &v);
        }
        if let Some(pks) = &f.authors {
            w.push(format!("e.pubkey IN ({})", list(pks.len())));
            let v: Vec<V> = pks.iter().map(|k| V::from(k.0.to_vec())).collect();
            values(&mut a, &v);
        }
        for (name, vals) in tags.iter().skip(usize::from(lead_tag)) {
            w.push(format!(
                "e.id IN (SELECT id FROM tags WHERE name = ? AND value IN ({}))",
                list(vals.len())
            ));
            a.push(V::from(name.clone()));
            let keys: Vec<V> = vals.iter().map(|v| V::from(tag_key(v))).collect();
            values(&mut a, &keys);
        }
        a.push(V::from(limit.min(i64::MAX as usize) as i64));
        (
            format!(
                "SELECT DISTINCT {cols}, {time} FROM {from} WHERE {} ORDER BY {order} LIMIT ?",
                w.join(" AND ")
            ),
            a,
        )
    }

    /// Newest-first (id, encoded event) rows matching `f`'s indexed conditions, at
    /// most `limit`.
    pub fn query(&self, f: &Filter, limit: usize) -> Vec<(Id, Vec<u8>)> {
        let (q, a) = Self::select(f, "e.id, e.data", limit);
        let Ok(mut s) = self.conn.prepare_cached(&q) else {
            return vec![];
        };
        s.query_map(params_from_iter(a), |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
        })
        .map(|rows| {
            rows.flatten()
                .filter_map(|(i, d)| Some((id_of(&i)?, d)))
                .collect()
        })
        .unwrap_or_default()
    }

    /// (created_at, id) of the events matching `f`'s indexed conditions, at most
    /// `limit`, without reading the events themselves.
    pub fn times_ids(&self, f: &Filter, limit: usize) -> Vec<(u64, Id)> {
        let (q, a) = Self::select(f, "e.id", limit);
        let Ok(mut s) = self.conn.prepare_cached(&q) else {
            return vec![];
        };
        s.query_map(params_from_iter(a), |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?))
        })
        .map(|rows| {
            rows.flatten()
                .filter_map(|(i, t)| Some((t as u64, id_of(&i)?)))
                .collect()
        })
        .unwrap_or_default()
    }

    /// Top-level topics, newest first.
    pub fn top_level(&self, limit: usize) -> Vec<(Id, Vec<u8>)> {
        let Ok(mut s) = self.conn.prepare_cached(
            "SELECT id, data FROM events WHERE top = 1 ORDER BY created_at DESC, id DESC LIMIT ?1",
        ) else {
            return vec![];
        };
        s.query_map([limit as i64], |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
        })
        .map(|rows| {
            rows.flatten()
                .filter_map(|(i, d)| Some((id_of(&i)?, d)))
                .collect()
        })
        .unwrap_or_default()
    }

    /// Every post's (id, author, root): what the reputation model needs, without
    /// reading the posts.
    pub fn post_meta(&self) -> Vec<(Id, H32, Id)> {
        let Ok(mut s) = self
            .conn
            .prepare_cached("SELECT id, pubkey, root FROM events WHERE kind = ?1")
        else {
            return vec![];
        };
        s.query_map([K_POST], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, Vec<u8>>(1)?,
                r.get::<_, Option<Vec<u8>>>(2)?,
            ))
        })
        .map(|rows| {
            rows.flatten()
                .filter_map(|(i, pk, root)| {
                    let id = id_of(&i)?;
                    Some((id, h32(&pk)?, root.and_then(|r| id_of(&r)).unwrap_or(id)))
                })
                .collect()
        })
        .unwrap_or_default()
    }

    /// (author, cited event) for every citation (`q` tag) held.
    pub fn citations(&self) -> Vec<(H32, Id)> {
        let Ok(mut s) = self.conn.prepare_cached(
            "SELECT e.pubkey, t.value FROM tags t JOIN events e ON e.id = t.id WHERE t.name = 'q'",
        ) else {
            return vec![];
        };
        s.query_map([], |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
        })
        .map(|rows| {
            rows.flatten()
                .filter_map(|(pk, v)| Some((h32(&pk)?, id_of(v.get(1..)?)?)))
                .collect()
        })
        .unwrap_or_default()
    }

    /// (posts under, citations, use score, when used) for an event.
    pub fn counts(&self, id: &Id) -> (u32, u32, f32, u64) {
        self.conn
            .prepare_cached("SELECT under, cites, pop, pop_at FROM counts WHERE id = ?1")
            .and_then(|mut s| {
                s.query_row([&id.0[..]], |r| {
                    Ok((
                        r.get::<_, i64>(0)? as u32,
                        r.get::<_, i64>(1)? as u32,
                        r.get::<_, f64>(2)? as f32,
                        r.get::<_, i64>(3)? as u64,
                    ))
                })
                .optional()
            })
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    /// Set an event's use score.
    pub fn set_pop(&mut self, id: &Id, score: f32, at: u64) {
        self.write();
        let _ = self
            .conn
            .prepare_cached(
                "INSERT INTO counts (id, pop, pop_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (id) DO UPDATE SET pop = ?2, pop_at = ?3",
            )
            .and_then(|mut s| s.execute(params![&id.0[..], score as f64, at as i64]));
    }

    /// The most used events: (id, score, when).
    pub fn top_pop(&self, max: usize) -> Vec<(Id, f32, u64)> {
        let Ok(mut s) = self.conn.prepare_cached(
            "SELECT id, pop, pop_at FROM counts WHERE pop > 0 ORDER BY pop DESC LIMIT ?1",
        ) else {
            return vec![];
        };
        s.query_map([max as i64], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, f64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map(|rows| {
            rows.flatten()
                .filter_map(|(i, p, t)| Some((id_of(&i)?, p as f32, t as u64)))
                .collect()
        })
        .unwrap_or_default()
    }

    /// Unprotected events older than `cutoff`, at most `max`, oldest first.
    pub fn older_than(&self, cutoff: u64, max: usize) -> Vec<(Id, Vec<u8>)> {
        let Ok(mut s) = self.conn.prepare_cached(
            "SELECT id, data FROM events WHERE protected = 0 AND created_at < ?1
             ORDER BY created_at LIMIT ?2",
        ) else {
            return vec![];
        };
        s.query_map(params![cutoff as i64, max as i64], |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
        })
        .map(|rows| {
            rows.flatten()
                .filter_map(|(i, d)| Some((id_of(&i)?, d)))
                .collect()
        })
        .unwrap_or_default()
    }

    /// A sample of what to forget first when over the limit: unprotected events,
    /// the least used and cited for their age first (a month of age weighs like
    /// one use or half a citation). The caller ranks the sample by its own measure.
    pub fn eviction_sample(&self, now: u64, max: usize) -> Vec<(Id, Vec<u8>)> {
        let Ok(mut s) = self.conn.prepare_cached(
            "SELECT e.id, e.data FROM events e LEFT JOIN counts c ON c.id = e.id
             WHERE e.protected = 0
             ORDER BY COALESCE(c.pop, 0) + 2.0 * COALESCE(c.cites, 0)
                      - (?1 - e.created_at) / 2592000.0, e.id
             LIMIT ?2",
        ) else {
            return vec![];
        };
        s.query_map(params![now as i64, max as i64], |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
        })
        .map(|rows| {
            rows.flatten()
                .filter_map(|(i, d)| Some((id_of(&i)?, d)))
                .collect()
        })
        .unwrap_or_default()
    }

    /// Let the query planner refresh its statistics (cheap; SQLite decides what
    /// needs it).
    pub fn optimize(&mut self) {
        self.commit();
        let _ = self.conn.execute_batch("PRAGMA optimize;");
    }

    /// Give freed pages back (after forgetting much).
    pub fn vacuum(&mut self) {
        self.commit();
        let _ = self.conn.execute_batch("PRAGMA incremental_vacuum;");
    }
}

/// The events an event cites (`q`), each once.
pub fn quoted(e: &Event) -> Vec<Id> {
    let mut v: Vec<Id> = e.ids("q").collect();
    v.sort();
    v.dedup();
    v
}
