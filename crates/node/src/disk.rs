//! The on-disk event cache: a SQLite database (`store/events.db`) holding every
//! event this node keeps, up to a size limit. The in-memory store is the hot
//! part of it, with the indexes; what memory lets go of stays here, and lookups
//! and queries that miss memory fall through to it.
//!
//! When the database grows past its limit, the lowest-ranked events go first
//! (the node's ranking when they left memory, minus age), never this node's own
//! events, pinned ones, small metadata, or anything still in memory.
//!
//! Without the `disk` feature (or with `--disk-cache off`) there is no database
//! and a node keeps everything in memory only.

use crate::event::*;

#[cfg(feature = "disk")]
mod imp {
    use super::*;

    /// Bytes counted per row on top of the event itself (keys, indexes, pages).
    const ROW_OVERHEAD: u64 = 160;
    use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
    use std::path::Path;

    /// Bumped when the layout changes; an older database is recreated (it is a cache).
    const SCHEMA: i64 = 1;

    pub struct Disk {
        db: Connection,
        limit: u64,
        bytes: u64,
        rows: u64,
        /// writes in the open transaction (0: none open). Writes are batched: one
        /// transaction per flush (every few seconds) or per BATCH writes, not one
        /// per event. Reads on this connection see them before the commit.
        pending: usize,
    }

    /// Writes per transaction, at most.
    const BATCH: usize = 5000;

    impl Drop for Disk {
        fn drop(&mut self) {
            self.commit();
        }
    }

    fn decode(b: &[u8]) -> Option<Event> {
        crate::pb::decode::<crate::pb::Event>(b)
            .ok()
            .and_then(Event::from_pb)
    }
    fn h32(b: &[u8]) -> Option<H32> {
        Some(H32(b.try_into().ok()?))
    }
    fn id(b: &[u8]) -> Option<Id> {
        Id::from_bytes(b)
    }

    impl Disk {
        pub fn open(path: &Path, limit: u64) -> Result<Disk, String> {
            let err = |e: rusqlite::Error| format!("{}: {e}", path.display());
            let mut db = Connection::open(path).map_err(err)?;
            let version: i64 = db
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .map_err(err)?;
            if version != SCHEMA {
                drop(db);
                for ext in ["", "-wal", "-shm"] {
                    let _ = std::fs::remove_file(format!("{}{ext}", path.display()));
                }
                db = Connection::open(path).map_err(err)?;
            }
            // auto_vacuum has to be chosen before the first table exists
            db.execute_batch(&format!(
                "PRAGMA auto_vacuum = INCREMENTAL;
                 PRAGMA journal_mode = WAL;
                 PRAGMA synchronous = NORMAL;
                 CREATE TABLE IF NOT EXISTS events (
                     id BLOB NOT NULL UNIQUE,
                     created_at INTEGER NOT NULL,
                     kind INTEGER NOT NULL,
                     pubkey BLOB NOT NULL,
                     d TEXT,
                     rank REAL NOT NULL DEFAULT 0,
                     data BLOB NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS events_time ON events (created_at);
                 CREATE INDEX IF NOT EXISTS events_kind ON events (kind, created_at);
                 CREATE INDEX IF NOT EXISTS events_author ON events (pubkey, kind, d);
                 CREATE TABLE IF NOT EXISTS refs (
                     target BLOB NOT NULL,
                     id BLOB NOT NULL,
                     PRIMARY KEY (target, id)
                 ) WITHOUT ROWID;
                 PRAGMA user_version = {SCHEMA};"
            ))
            .map_err(err)?;
            let (rows, bytes): (i64, i64) = db
                .query_row(
                    "SELECT COUNT(*), COALESCE(SUM(length(data)), 0) FROM events",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(err)?;
            Ok(Disk {
                db,
                limit,
                bytes: bytes as u64,
                rows: rows as u64,
                pending: 0,
            })
        }

        /// What the cache takes on disk, roughly.
        pub fn size(&self) -> u64 {
            self.bytes + self.rows * ROW_OVERHEAD
        }
        pub fn limit(&self) -> u64 {
            self.limit
        }
        pub fn events(&self) -> u64 {
            self.rows
        }

        /// Into the open transaction (opening one if needed).
        fn write(&mut self) {
            if self.pending == 0 && self.db.execute_batch("BEGIN").is_err() {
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
                if let Err(e) = self.db.execute_batch("COMMIT") {
                    tracing::warn!(error = %e, "could not commit the disk cache");
                }
            }
        }

        pub fn put(&mut self, e: &Event) {
            self.write();
            let data = crate::pb::encode(&e.to_pb());
            let d = (e.is_replaceable() || e.is_param_replaceable()).then(|| e.d_tag().to_string());
            let r = self.db.prepare_cached(
                "INSERT OR IGNORE INTO events (id, created_at, kind, pubkey, d, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .and_then(|mut s| s.execute(params![&e.id.0[..], e.created_at as i64, e.kind, &e.pubkey.0[..], d, data]));
            match r {
                Ok(1) => {
                    self.rows += 1;
                    self.bytes += data.len() as u64;
                }
                Ok(_) => return, // already here
                Err(err) => {
                    tracing::warn!(error = %err, "could not write an event to the disk cache");
                    return;
                }
            }
            for t in &e.tags {
                if t.len() >= 2
                    && (t[0] == "e" || t[0] == "q")
                    && let Some(r) = Id::from_hex(&t[1])
                {
                    let _ = self
                        .db
                        .prepare_cached("INSERT OR IGNORE INTO refs (target, id) VALUES (?1, ?2)")
                        .and_then(|mut s| s.execute(params![&r.0[..], &e.id.0[..]]));
                }
            }
        }

        pub fn get(&self, id: &Id) -> Option<Event> {
            self.db
                .prepare_cached("SELECT data FROM events WHERE id = ?1")
                .and_then(|mut s| {
                    s.query_row([&id.0[..]], |r| r.get::<_, Vec<u8>>(0))
                        .optional()
                })
                .ok()
                .flatten()
                .and_then(|b| decode(&b))
        }

        pub fn contains(&self, id: &Id) -> bool {
            self.db
                .prepare_cached("SELECT 1 FROM events WHERE id = ?1")
                .and_then(|mut s| s.exists([&id.0[..]]))
                .unwrap_or(false)
        }

        /// Forget an event entirely (replaced, deleted by its author, too old).
        pub fn delete(&mut self, id: &Id) {
            self.write();
            let size: Option<i64> = self
                .db
                .prepare_cached("DELETE FROM events WHERE id = ?1 RETURNING length(data)")
                .and_then(|mut s| s.query_row([&id.0[..]], |r| r.get(0)).optional())
                .ok()
                .flatten();
            if let Some(n) = size {
                self.rows = self.rows.saturating_sub(1);
                self.bytes = self.bytes.saturating_sub(n as u64);
                let _ = self
                    .db
                    .prepare_cached("DELETE FROM refs WHERE id = ?1")
                    .and_then(|mut s| s.execute([&id.0[..]]));
            }
        }

        /// The newest version of a replaceable event held here: (created_at, id).
        pub fn replaceable(&self, pk: &H32, kind: u32, d: &str) -> Vec<(u64, Id)> {
            let Ok(mut s) = self.db.prepare_cached(
                "SELECT created_at, id FROM events WHERE pubkey = ?1 AND kind = ?2 AND d = ?3",
            ) else {
                return vec![];
            };
            s.query_map(params![&pk.0[..], kind, d], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .map(|rows| {
                rows.flatten()
                    .filter_map(|(t, i)| Some((t as u64, id(&i)?)))
                    .collect()
            })
            .unwrap_or_default()
        }

        /// What it ranked when memory let go of it: eviction here starts from there.
        pub fn set_rank(&mut self, id: &Id, rank: f64) {
            self.write();
            let _ = self
                .db
                .prepare_cached("UPDATE events SET rank = ?2 WHERE id = ?1")
                .and_then(|mut s| s.execute(params![&id.0[..], rank]));
        }

        /// Events with an `e` or `q` tag naming `id`.
        pub fn referencing(&self, id: &Id) -> Vec<Id> {
            let Ok(mut s) = self
                .db
                .prepare_cached("SELECT id FROM refs WHERE target = ?1")
            else {
                return vec![];
            };
            s.query_map([&id.0[..]], |r| r.get::<_, Vec<u8>>(0))
                .map(|rows| rows.flatten().filter_map(|b| Id::from_bytes(&b)).collect())
                .unwrap_or_default()
        }

        /// What memory starts with: everything protected (`keep_always`), then the
        /// newest, up to `n` events in all.
        pub fn hot(&self, n: usize, keep_always: impl Fn(&Event) -> bool) -> Vec<Event> {
            let Ok(mut s) = self
                .db
                .prepare("SELECT data FROM events ORDER BY created_at DESC")
            else {
                return vec![];
            };
            let Ok(rows) = s.query_map([], |r| r.get::<_, Vec<u8>>(0)) else {
                return vec![];
            };
            let (mut out, mut newest) = (vec![], 0usize);
            for e in rows.flatten().filter_map(|b| decode(&b)) {
                if keep_always(&e) {
                    out.push(e);
                } else if newest < n {
                    newest += 1;
                    out.push(e);
                }
            }
            out
        }

        /// Newest-first matches of `f` that `skip` does not already have, at most
        /// `limit`, scanning at most `scan` rows.
        pub fn query(
            &self,
            f: &Filter,
            limit: usize,
            scan: usize,
            skip: impl Fn(&Id) -> bool,
        ) -> Vec<Event> {
            let mut out = vec![];
            let mut sql =
                String::from("SELECT data FROM events WHERE created_at >= ?1 AND created_at <= ?2");
            let mut args: Vec<rusqlite::types::Value> = vec![
                (f.since.unwrap_or(0).min(i64::MAX as u64) as i64).into(),
                (f.until.unwrap_or(i64::MAX as u64).min(i64::MAX as u64) as i64).into(),
            ];
            if let Some(k) = &f.kinds {
                sql += &format!(" AND kind IN ({})", vec!["?"; k.len()].join(","));
                args.extend(k.iter().map(|k| rusqlite::types::Value::from(*k as i64)));
            }
            if let Some(a) = &f.authors {
                let keys: Vec<H32> = a.iter().filter_map(|x| H32::from_hex(x)).collect();
                if keys.is_empty() {
                    return out;
                }
                sql += &format!(" AND pubkey IN ({})", vec!["?"; keys.len()].join(","));
                args.extend(
                    keys.iter()
                        .map(|k| rusqlite::types::Value::from(k.0.to_vec())),
                );
            }
            sql += " ORDER BY created_at DESC LIMIT ?";
            args.push((scan as i64).into());
            let Ok(mut s) = self.db.prepare(&sql) else {
                return out;
            };
            let Ok(rows) = s.query_map(params_from_iter(args), |r| r.get::<_, Vec<u8>>(0)) else {
                return out;
            };
            for e in rows.flatten().filter_map(|b| decode(&b)) {
                if !skip(&e.id) && f.matches(&e) {
                    out.push(e);
                    if out.len() >= limit {
                        break;
                    }
                }
            }
            out
        }

        /// Forget unprotected events older than `cutoff`; returns how many.
        pub fn forget_before(
            &mut self,
            cutoff: u64,
            protected: impl Fn(&Id, u32, &H32) -> bool,
        ) -> usize {
            let victims = self.candidates(
                "WHERE created_at < ?1 ORDER BY created_at",
                cutoff as i64,
                usize::MAX,
                &protected,
            );
            for id in &victims {
                self.delete(id);
            }
            victims.len()
        }

        /// Shrink back under the limit (to 90% of it), lowest-ranked first.
        pub fn enforce(&mut self, protected: impl Fn(&Id, u32, &H32) -> bool) -> usize {
            if self.size() <= self.limit {
                return 0;
            }
            let target = self.limit - self.limit / 10;
            let mut n = 0;
            // a month of age weighs like one doubling of use (as in memory)
            let order = "ORDER BY rank - (?1 - created_at) / 2592000.0, id";
            loop {
                let batch = self.candidates(order, now() as i64, 500, &protected);
                if batch.is_empty() {
                    break;
                }
                for id in &batch {
                    self.delete(id);
                    n += 1;
                    if self.size() <= target {
                        break;
                    }
                }
                if self.size() <= target {
                    break;
                }
            }
            self.commit();
            let _ = self.db.execute_batch("PRAGMA incremental_vacuum;");
            n
        }

        /// Ids in `order` that are not protected, up to `max`.
        fn candidates(
            &self,
            order: &str,
            arg: i64,
            max: usize,
            protected: &impl Fn(&Id, u32, &H32) -> bool,
        ) -> Vec<Id> {
            let sql = format!("SELECT id, kind, pubkey FROM events {order}");
            let Ok(mut s) = self.db.prepare(&sql) else {
                return vec![];
            };
            let Ok(rows) = s.query_map([arg], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, u32>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                ))
            }) else {
                return vec![];
            };
            rows.flatten()
                .filter_map(|(i, kind, pk)| Some((id(&i)?, kind, h32(&pk)?)))
                .filter(|(id, kind, pk)| !protected(id, *kind, pk))
                .map(|(id, _, _)| id)
                .take(max)
                .collect()
        }
    }
}

#[cfg(not(feature = "disk"))]
mod imp {
    //! Built without the `disk` feature: there is never a database.
    use super::*;
    use std::path::Path;

    pub enum Disk {}

    impl Disk {
        pub fn open(_: &Path, _: u64) -> Result<Disk, String> {
            Err("this build has no disk cache (feature `disk`)".into())
        }
        pub fn size(&self) -> u64 {
            match *self {}
        }
        pub fn limit(&self) -> u64 {
            match *self {}
        }
        pub fn events(&self) -> u64 {
            match *self {}
        }
        pub fn put(&mut self, _: &Event) {
            match *self {}
        }
        pub fn get(&self, _: &Id) -> Option<Event> {
            match *self {}
        }
        pub fn contains(&self, _: &Id) -> bool {
            match *self {}
        }
        pub fn delete(&mut self, _: &Id) {
            match *self {}
        }
        pub fn commit(&mut self) {
            match *self {}
        }
        pub fn replaceable(&self, _: &H32, _: u32, _: &str) -> Vec<(u64, Id)> {
            match *self {}
        }
        pub fn set_rank(&mut self, _: &Id, _: f64) {
            match *self {}
        }
        pub fn referencing(&self, _: &Id) -> Vec<Id> {
            match *self {}
        }
        pub fn hot(&self, _: usize, _: impl Fn(&Event) -> bool) -> Vec<Event> {
            match *self {}
        }
        pub fn query(&self, _: &Filter, _: usize, _: usize, _: impl Fn(&Id) -> bool) -> Vec<Event> {
            match *self {}
        }
        pub fn forget_before(&mut self, _: u64, _: impl Fn(&Id, u32, &H32) -> bool) -> usize {
            match *self {}
        }
        pub fn enforce(&mut self, _: impl Fn(&Id, u32, &H32) -> bool) -> usize {
            match *self {}
        }
    }
}

pub use imp::Disk;
