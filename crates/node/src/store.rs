//! The event store: the event database (`db.rs`, SQLite, on disk or in memory)
//! holds every event this node keeps, with its indexes, up to a size limit;
//! memory holds a cache of decoded events, bounded in bytes and managed with
//! SIEVE (no exact recency needed: SIEVE keeps more of what is used than LRU,
//! for less work); the full-text index lives beside the database. What is not
//! in the cache is read from the database, whose hot pages the operating
//! system keeps in memory.
//!
//! Retention: content fades when nodes forget it, and each node decides what to
//! forget. Whether the author is still around plays no part: an author keeps
//! hosting their own posts for as long as they run a node.
//!
//! Never forgotten here: this node's own events, events pinned here, and small
//! metadata (profiles, ratings, capabilities, file metadata). Everything else is
//! kept until the database reaches its size limit or the event passes the
//! node's own age limit (`max_age`, off by default); then the node's ranking
//! (`rank`, see `node::Keep`) decides what goes first, among a sample of the
//! least used.

use crate::db::Db;
use crate::event::*;
use crate::index::{Hit, Index};
use parking_lot::Mutex;
use sieve_cache::{Weigh, WeightedSieveCache};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

pub type Ev = Arc<Event>;

/// How long a participant counts as present after their last event or heartbeat
/// (who is around); it has no effect on what is kept.
pub const PRESENCE_TTL: u64 = 7 * 86400;

/// When a node forgets: older than `max_age` (seconds); and always when the
/// database is over its size limit.
#[derive(Debug, Clone)]
pub struct Retention {
    pub max_age: Option<u64>,
}

pub enum Insert {
    Stored(Ev),
    Duplicate(Ev),
    Rejected(&'static str),
}

/// Where and how much the store keeps.
#[derive(Debug, Clone)]
pub struct Storage {
    /// the directory for the database (`events.db`) and the search index
    pub dir: PathBuf,
    /// the database on disk (true) or in memory (nothing written)
    pub on_disk: bool,
    /// the database's size limit in bytes
    pub limit: u64,
    /// bytes of decoded events memory keeps (the cache)
    pub memory: u64,
}

/// A cache key: an event id.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Key(Id);
impl Weigh for Key {
    fn weigh(&self) -> usize {
        std::mem::size_of::<Id>()
    }
}
/// A cached event, weighed by what it holds.
struct Hot(Ev);
impl Weigh for Hot {
    fn weigh(&self) -> usize {
        let e = &self.0;
        let tags: usize = e
            .tags
            .iter()
            .map(|t| {
                24 + t
                    .iter()
                    .map(|v| {
                        32 + match v {
                            Value::Text(s) => s.len(),
                            Value::Raw(b) => b.len(),
                        }
                    })
                    .sum::<usize>()
            })
            .sum();
        std::mem::size_of::<Event>()
            + 64
            + e.content.len()
            + e.content_type.len()
            + e.extra.len()
            + tags
    }
}

pub struct Store {
    db: Db,
    /// decoded events, bounded in bytes (SIEVE)
    hot: Mutex<WeightedSieveCache<Key, Hot>>,
    pub index: Index,
    pub pinned: HashSet<Id>,
    pub last_seen: HashMap<H32, u64>,
    /// this node's own key: its events are never forgotten
    own: H32,
}

fn is_metadata(kind: u32) -> bool {
    matches!(kind, K_PROFILE | K_RATING | K_CAPABILITY | K_FILE | 3)
}

/// Popularity halves every week without new use.
pub const POP_HALF_LIFE: u64 = 7 * 86400;

fn decayed(score: f32, at: u64, now: u64) -> f64 {
    score as f64 * 0.5f64.powf(now.saturating_sub(at) as f64 / POP_HALF_LIFE as f64)
}

fn decode(b: &[u8]) -> Option<Event> {
    crate::pb::decode::<crate::pb::Event>(b)
        .ok()
        .and_then(Event::from_pb)
}

impl Store {
    pub fn open(at: &Storage, own: H32, pins: HashSet<Id>) -> std::io::Result<Store> {
        let io = std::io::Error::other;
        let (db, index) = if at.on_disk {
            std::fs::create_dir_all(&at.dir)?;
            let db = Db::open(Some(&at.dir.join("events.db")), at.limit).map_err(io)?;
            // the index belongs to the database: a fresh database, a fresh index
            let dir = at.dir.join("index");
            if db.events() == 0 {
                let _ = std::fs::remove_dir_all(&dir);
            }
            let index = Index::open(Some(&dir)).map_err(|e| {
                io(if e.contains("LockBusy") {
                    format!(
                        "{} is in use by another sametra node (one node per data directory)",
                        at.dir.display()
                    )
                } else {
                    e
                })
            })?;
            (db, index)
        } else {
            (
                Db::open(None, at.limit).map_err(io)?,
                Index::open(None).map_err(io)?,
            )
        };
        // slots for the cache's entries: one per 512 bytes of budget (the
        // cache preallocates them; events weigh more than that)
        let memory = at.memory.max(1 << 20) as usize;
        Ok(Store {
            db,
            hot: Mutex::new(
                WeightedSieveCache::new(memory / 512, memory).map_err(std::io::Error::other)?,
            ),
            index,
            pinned: pins,
            last_seen: HashMap::new(),
            own,
        })
    }

    fn protected(&self, e: &Event) -> bool {
        e.pubkey == self.own || self.pinned.contains(&e.id) || is_metadata(e.kind)
    }

    /// The database's (size, limit, events), and whether it is on disk.
    pub fn usage(&self) -> (u64, u64, u64, bool) {
        (
            self.db.size(),
            self.db.limit(),
            self.db.events(),
            self.db.on_disk(),
        )
    }
    /// The memory cache's (bytes used, bytes allowed, events).
    pub fn memory(&self) -> (u64, u64, u64) {
        let h = self.hot.lock();
        (
            h.current_weight() as u64,
            h.max_weight() as u64,
            h.len() as u64,
        )
    }

    /// Events kept.
    pub fn len(&self) -> usize {
        self.db.events() as usize
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Cache a decoded event.
    fn keep_hot(&self, e: Ev) -> Ev {
        self.hot.lock().insert(Key(e.id), Hot(e.clone()));
        e
    }
    fn decoded(&self, id: Id, data: &[u8]) -> Option<Ev> {
        if let Some(h) = self.hot.lock().get(&Key(id)) {
            return Some(h.0.clone());
        }
        let e = decode(data)?;
        (e.id == id).then(|| self.keep_hot(Arc::new(e)))
    }
    fn rows(&self, rows: Vec<(Id, Vec<u8>)>) -> Vec<Ev> {
        rows.into_iter()
            .filter_map(|(id, d)| self.decoded(id, &d))
            .collect()
    }

    /// An event, from the cache or the database.
    pub fn get(&self, id: &Id) -> Option<Ev> {
        if let Some(h) = self.hot.lock().get(&Key(*id)) {
            return Some(h.0.clone());
        }
        let d = self.db.get(id)?;
        self.decoded(*id, &d)
    }
    /// Is it kept here?
    pub fn holds(&self, id: &Id) -> bool {
        self.hot.lock().contains_key(&Key(*id)) || self.db.contains(id)
    }
    /// Top-level topics, newest first.
    pub fn top_level(&self, limit: usize) -> Vec<Ev> {
        self.rows(self.db.top_level(limit))
    }
    /// The newest version held of a replaceable event.
    pub fn replaceable(&self, pk: &H32, kind: u32, d: &str) -> Option<Ev> {
        let mut v = self.db.replaceable(pk, kind, d);
        v.sort();
        v.last().and_then(|(_, id)| self.get(id))
    }
    /// Events with an `e` or `q` tag naming `id`.
    pub fn referencing(&self, id: &Id) -> Vec<Ev> {
        self.db
            .referencing(id)
            .iter()
            .filter_map(|i| self.get(i))
            .collect()
    }
    /// Posts directly under `id` (whose parent is `id`). Ratings, deeper
    /// descendants and job results also carry `e` tags pointing here; they are
    /// not its children.
    pub fn children(&self, id: &Id) -> Vec<Ev> {
        let mut v: Vec<Ev> = self
            .referencing(id)
            .into_iter()
            .filter(|e| e.kind == K_POST && e.parent() == Some(*id))
            .collect();
        v.sort_by_key(|e| (e.created_at, e.id));
        v.dedup_by_key(|e| e.id);
        v
    }
    /// How many posts are held under `id`, at any depth, without walking the
    /// thread: every post names its ancestors (the root, the parent and up to
    /// MAX_PATH between), so this is exact for all but the middle of threads
    /// deeper than that.
    pub fn replies_under(&self, id: &Id) -> usize {
        self.db.counts(id).0 as usize
    }
    /// Everything under `id`, at any depth, by walking down.
    pub fn descendant_count(&self, id: &Id, cap: usize) -> usize {
        let (mut n, mut stack, mut seen) = (0, vec![*id], HashSet::new());
        while let Some(x) = stack.pop() {
            for c in self.children(&x) {
                if !seen.insert(c.id) {
                    continue;
                }
                n += 1;
                if n >= cap {
                    return n;
                }
                stack.push(c.id);
            }
        }
        n
    }

    pub fn insert(&mut self, e: Event) -> Insert {
        if e.is_ephemeral() {
            return Insert::Rejected("ephemeral");
        }
        if e.kind == K_DELETE {
            // everything on the network is public and stays so
            return Insert::Rejected("deletions are not accepted: everything stays public");
        }
        if let Some(x) = self.get(&e.id) {
            return Insert::Duplicate(x);
        }
        if e.is_replaceable() || e.is_param_replaceable() {
            let d = if e.is_replaceable() { "" } else { e.d_tag() };
            let versions = self.db.replaceable(&e.pubkey, e.kind, d);
            if versions.iter().any(|v| *v >= (e.created_at, e.id)) {
                return Insert::Rejected("duplicate: have newer version");
            }
            for (_, id) in versions {
                self.remove(&id);
            }
        }
        let data = crate::pb::encode(&e.to_pb());
        let protected = e.pubkey == self.own || is_metadata(e.kind);
        if !self.db.put(&e, &data, protected) {
            return match self.get(&e.id) {
                Some(x) => Insert::Duplicate(x),
                None => Insert::Rejected("could not store it"),
            };
        }
        // this node's own events are on disk before anyone is told they are stored
        if e.pubkey == self.own {
            self.db.commit();
        }
        let ls = self.last_seen.entry(e.pubkey).or_insert(0);
        *ls = (*ls).max(e.created_at);
        self.index.add(&e);
        Insert::Stored(self.keep_hot(Arc::new(e)))
    }

    /// Forget an event.
    pub fn remove(&mut self, id: &Id) -> Option<Ev> {
        let e = self.get(id)?;
        self.db.delete(&e);
        self.hot.lock().remove(&Key(*id));
        self.index.remove(id);
        Some(e)
    }

    /// Newest-first query, at most `hard_cap` (or the filter's own limit). A
    /// `search` filter is answered from the full-text index, in relevance order.
    pub fn query(&self, f: &Filter, hard_cap: usize) -> Vec<Ev> {
        let limit = f.limit.unwrap_or(hard_cap).min(hard_cap);
        if limit == 0 {
            return vec![];
        }
        if let Some(q) = &f.search {
            // NIP-50: every word must match (as the index analyzes them: stemmed,
            // without stopwords); results in relevance order. The rest of the
            // filter still applies.
            let rest = Filter {
                search: None,
                ..f.clone()
            };
            return self
                .index
                .search(q, 5000)
                .into_iter()
                .filter(|h| h.all)
                .filter_map(|h| self.get(&h.id))
                .filter(|e| rest.matches(e))
                .take(limit)
                .collect();
        }
        if let Some(ps) = &f.parents {
            // a watched thread: its posts are found by their parent, not by a scan
            let mut v: Vec<Ev> = ps
                .iter()
                .flat_map(|p| {
                    if *p == Id::default() {
                        self.top_level(limit.max(500))
                    } else {
                        self.children(p)
                    }
                })
                .filter(|e| f.matches(e))
                .collect();
            v.sort_by_key(|e| std::cmp::Reverse((e.created_at, e.id)));
            v.dedup_by_key(|e| e.id);
            v.truncate(limit);
            return v;
        }
        // tag conditions the database does not index (longer names) are checked
        // here, over a wider read
        let exact = f.tags.iter().all(|(n, _)| n.chars().count() == 1);
        let read = if exact {
            limit
        } else {
            limit.saturating_mul(4).max(5000)
        };
        self.rows(self.db.query(f, read))
            .into_iter()
            .filter(|e| exact || f.matches(e))
            .take(limit)
            .collect()
    }

    /// (created_at, id) of what matches `f`, newest first, without reading the
    /// events (for reconciliation). Tag conditions with longer names are ignored.
    pub fn times_ids(&self, f: &Filter, cap: usize) -> Vec<(u64, Id)> {
        let limit = f.limit.unwrap_or(cap).min(cap);
        self.db.times_ids(f, limit)
    }

    /// Every post's (id, author, root), for the reputation model.
    pub fn post_meta(&self) -> Vec<(Id, H32, Id)> {
        self.db.post_meta()
    }
    /// (author, cited event) for every citation held.
    pub fn citations(&self) -> Vec<(H32, Id)> {
        self.db.citations()
    }

    pub fn pin(&mut self, ids: impl IntoIterator<Item = Id>, on: bool) {
        for id in ids {
            if on {
                self.pinned.insert(id);
            } else {
                self.pinned.remove(&id);
            }
        }
    }

    /// Keep to the limits, forgetting at most `budget` events per call (so the
    /// store is never locked for long; call again while it says there is more):
    /// what is past the age limit, and when the database is over its size limit,
    /// down to 90% of it, the lowest-ranked of a sample of the least used first.
    /// Returns how many were forgotten, and whether there is more to do.
    pub fn evict(
        &mut self,
        r: &Retention,
        budget: usize,
        rank: impl Fn(&Store, &Event) -> f64,
    ) -> (usize, bool) {
        let now = now();
        let mut n = 0;
        if let Some(age) = r.max_age {
            while n < budget {
                let old = self
                    .db
                    .older_than(now.saturating_sub(age), 1000.min(budget - n));
                let victims: Vec<Ev> = self
                    .rows(old)
                    .into_iter()
                    .filter(|e| !self.protected(e))
                    .collect();
                if victims.is_empty() {
                    break;
                }
                for e in victims {
                    self.remove(&e.id);
                    n += 1;
                }
            }
        }
        let target = self.db.limit() - self.db.limit() / 10;
        let over = self.db.size() > self.db.limit();
        if over || (n > 0 && self.db.size() > target) {
            while self.db.size() > target && n < budget {
                // a sample twice what has to go (by the average event's size)
                let avg = (self.db.size() / self.db.events().max(1)).max(1);
                let need = ((self.db.size() - target) / avg) as usize + 1;
                let size = (2 * need)
                    .clamp(1000, 20_000)
                    .min((budget - n).saturating_mul(2).saturating_add(1));
                let sample: Vec<Ev> = self
                    .rows(self.db.eviction_sample(now, size))
                    .into_iter()
                    .filter(|e| !self.protected(e))
                    .collect();
                if sample.is_empty() {
                    break;
                }
                let mut ranked: Vec<(f64, Ev)> =
                    sample.into_iter().map(|e| (rank(self, &e), e)).collect();
                ranked.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.id.cmp(&b.1.id)));
                // the lower half of the sample goes, until under the target
                let take = ranked.len().div_ceil(2);
                for (_, e) in ranked.into_iter().take(take) {
                    self.remove(&e.id);
                    n += 1;
                    if self.db.size() <= target || n >= budget {
                        break;
                    }
                }
            }
            if n > 0 {
                tracing::debug!(
                    forgotten = n,
                    "event store over its limit: forgot the lowest-ranked events"
                );
            }
        }
        let more = n >= budget && (self.db.size() > target || r.max_age.is_some());
        if !more && n > 0 {
            self.db.vacuum();
        }
        // forget the presence of authors long gone
        let cutoff = now.saturating_sub(PRESENCE_TTL);
        if self.last_seen.len() > 100_000 {
            self.last_seen.retain(|_, t| *t >= cutoff);
        }
        (n, more)
    }

    /// Default ranking: how used and cited something is, minus its age (a month
    /// of age weighs like one doubling of use).
    pub fn usage_rank(&self, e: &Event) -> f64 {
        self.keep_score(&e.id) - now().saturating_sub(e.created_at) as f64 / (30.0 * 86400.0)
    }

    // ---- popularity ----------------------------------------------------------

    /// Record use of an event (viewed, fetched by a peer, returned by a search).
    pub fn bump(&mut self, id: &Id, w: f32) {
        if !self.holds(id) {
            return;
        }
        let now = now();
        let (_, _, s, t) = self.db.counts(id);
        self.db.set_pop(id, (decayed(s, t, now) as f32) + w, now);
    }
    pub fn popularity(&self, id: &Id) -> f64 {
        let (_, _, s, t) = self.db.counts(id);
        decayed(s, t, now())
    }
    /// Events citing `id` with a `q` tag.
    pub fn cited_by(&self, id: &Id) -> usize {
        self.db.counts(id).1 as usize
    }
    /// ln(1 + use + 2·citations): what eviction weighs against age.
    pub fn keep_score(&self, id: &Id) -> f64 {
        let (_, cites, s, t) = self.db.counts(id);
        (1.0 + decayed(s, t, now()) + 2.0 * cites as f64).ln()
    }
    pub fn export_popularity(&self, max: usize) -> Vec<crate::pb::Popularity> {
        self.db
            .top_pop(max)
            .into_iter()
            .map(|(id, score, at)| crate::pb::Popularity {
                id: id.0.to_vec(),
                score,
                at,
            })
            .collect()
    }
    /// Popularity saved by an earlier run, where newer than what the database
    /// has (a database kept in memory starts empty; one on disk has its own).
    pub fn load_popularity(&mut self, entries: &[crate::pb::Popularity]) {
        for p in entries {
            if let Some(id) = Id::from_bytes(&p.id)
                && self.db.counts(&id).3 < p.at
            {
                self.db.set_pop(&id, p.score, p.at);
            }
        }
    }

    /// Ranked full-text hits that are still kept.
    pub fn search(&self, query: &str, cap: usize) -> Vec<Hit> {
        self.index
            .search(query, cap)
            .into_iter()
            .filter(|h| self.holds(&h.id))
            .collect()
    }

    pub fn touch(&mut self, pk: H32, t: u64) {
        let ls = self.last_seen.entry(pk).or_insert(0);
        *ls = (*ls).max(t);
    }

    /// Change the database's size limit (it applies at the next eviction).
    pub fn set_limit(&mut self, bytes: u64) {
        self.db.set_limit(bytes);
    }

    /// Write everything out and release the database directory (the node is
    /// shutting down; later writes are not indexed).
    pub fn close(&mut self) {
        self.index.close();
        self.db.commit();
    }

    /// Upkeep for the database's query planner (every few minutes).
    pub fn optimize(&mut self) {
        self.db.optimize();
    }

    /// Make recent writes durable and searchable.
    pub fn flush(&mut self) {
        self.index.commit();
        self.db.commit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// The key the test stores belong to (their own events are never forgotten).
    fn me() -> Keys {
        Keys::from_secret(&[7u8; 32]).unwrap()
    }
    fn storage(dir: &std::path::Path, disk: Option<u64>) -> Storage {
        Storage {
            dir: dir.to_path_buf(),
            on_disk: disk.is_some(),
            limit: disk.unwrap_or(1 << 30),
            memory: 64 << 20,
        }
    }
    /// A store on disk, as nodes run by default.
    fn reopen(dir: &std::path::Path, pins: HashSet<Id>) -> Store {
        Store::open(&storage(dir, Some(1 << 30)), me().pubkey, pins).unwrap()
    }
    /// Shrink the limit to `frac` of what is stored now, and evict.
    fn squeeze(s: &mut Store, frac: f64, rank: impl Fn(&Store, &Event) -> f64) -> usize {
        let (size, ..) = s.usage();
        s.set_limit((size as f64 * frac) as u64);
        s.evict(&keep(), usize::MAX, rank).0
    }

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sametra-test-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn insert_query_replace_evict_persist() {
        let dir = tmpdir("store");
        let me = me();
        let other = Keys::generate();
        let mut s = reopen(&dir, HashSet::new());
        let c = vec!["c".to_string(), "math".to_string()];
        let root = me.sign(K_POST, vec![c.clone()], "root".into());
        let reply = other.sign_at(
            K_POST,
            vec![
                c.clone(),
                vec!["e".into(), root.id.hex(), "".into(), "root".into()],
                vec!["e".into(), root.id.hex(), "".into(), "reply".into()],
            ],
            "reply".into(),
            now() - 7200,
        );
        assert!(matches!(s.insert(root.clone()), Insert::Stored(_)));
        assert!(matches!(s.insert(reply.clone()), Insert::Stored(_)));
        assert!(matches!(s.insert(reply.clone()), Insert::Duplicate(_)));
        assert_eq!(s.children(&root.id).len(), 1);
        assert_eq!(q(&s, serde_json::json!({"#c":["math"]})).len(), 2);

        // profile replaced by newer
        let p1 = at(&other, K_PROFILE, vec![], "a", now());
        s.insert(p1.clone());
        s.insert(at(&other, K_PROFILE, vec![], "b", p1.created_at + 1));
        assert_eq!(
            s.replaceable(&other.pubkey, K_PROFILE, "").unwrap().text(),
            "b"
        );

        // an author going silent changes nothing: nodes forget by their own rules
        s.last_seen.insert(other.pubkey, 1);
        assert_eq!(s.evict(&keep(), usize::MAX, Store::usage_rank).0, 0);
        // a node that forgets after an hour drops the old reply, never its own root
        let hour = Retention {
            max_age: Some(3600),
        };
        assert_eq!(s.evict(&hour, usize::MAX, Store::usage_rank).0, 1);
        assert!(s.holds(&root.id) && !s.holds(&reply.id));

        // pinned content survives
        s.insert(reply.clone());
        s.pin([reply.id], true);
        assert_eq!(s.evict(&hour, usize::MAX, Store::usage_rank).0, 0);

        s.flush();
        drop(s);
        let s2 = reopen(&dir, HashSet::from([reply.id]));
        assert!(s2.holds(&root.id) && s2.holds(&reply.id) && s2.pinned.contains(&reply.id));
        assert_eq!(
            s2.replaceable(&other.pubkey, K_PROFILE, "").unwrap().text(),
            "b"
        );
        let _ = fs::remove_dir_all(dir);
    }

    fn tg(v: &[&[&str]]) -> Vec<Vec<String>> {
        v.iter()
            .map(|t| t.iter().map(|s| s.to_string()).collect())
            .collect()
    }
    /// Signed event with a chosen timestamp (the store does not re-verify signatures).
    fn at(k: &Keys, kind: u32, tags: Vec<Vec<String>>, content: &str, t: u64) -> Event {
        let mut e = k.sign(kind, tags, content.into());
        e.created_at = t;
        e.id = Event::compute_id(&e.pubkey, t, kind, &e.tags, &e.content, &e.content_type);
        e
    }
    fn reply_to(k: &Keys, root: &Event, parent: &Event, t: u64) -> Event {
        at(
            k,
            K_POST,
            tg(&[
                &["e", &root.id.hex(), "", "root"],
                &["e", &parent.id.hex(), "", "reply"],
            ]),
            "r",
            t,
        )
    }
    fn open(name: &str) -> (Store, PathBuf) {
        let d = tmpdir(name);
        (reopen(&d, HashSet::new()), d)
    }
    fn stored(i: Insert) -> bool {
        matches!(i, Insert::Stored(_))
    }
    /// Filters written as JSON literals, for readable tests (never on the wire).
    fn filter(v: serde_json::Value) -> Filter {
        let strs = |x: &serde_json::Value| {
            x.as_array().map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str().map(String::from))
                    .collect::<Vec<_>>()
            })
        };
        let mut f = Filter::default();
        for (k, x) in v.as_object().unwrap() {
            match k.as_str() {
                "ids" => {
                    f.ids = strs(x).map(|v| v.iter().filter_map(|i| Id::from_hex(i)).collect())
                }
                "authors" => {
                    f.authors = strs(x).map(|v| v.iter().filter_map(|k| H32::from_hex(k)).collect())
                }
                "kinds" => {
                    f.kinds = x.as_array().map(|a| {
                        a.iter()
                            .filter_map(|n| n.as_u64().map(|n| n as u32))
                            .collect()
                    })
                }
                "since" => f.since = x.as_u64(),
                "until" => f.until = x.as_u64(),
                "limit" => f.limit = x.as_u64().map(|n| n as usize),
                "search" => f.search = x.as_str().map(String::from),
                t if t.starts_with('#') => f.tags.push((
                    t[1..].to_string(),
                    strs(x)
                        .unwrap_or_default()
                        .iter()
                        .map(|v| Value::parse(v))
                        .collect(),
                )),
                _ => {}
            }
        }
        f
    }
    fn q(s: &Store, v: serde_json::Value) -> Vec<Ev> {
        s.query(&filter(v), 1000)
    }

    #[test]
    fn deletions_are_refused() {
        let (mut s, dir) = open("delete");
        let a = Keys::generate();
        let post = at(&a, K_POST, tg(&[&["c", "m"]]), "p", 100);
        s.insert(post.clone());
        let del = at(&a, K_DELETE, tg(&[&["e", &post.id.hex()]]), "", 101);
        assert!(matches!(s.insert(del), Insert::Rejected(m) if m.contains("public")));
        assert!(s.holds(&post.id), "even its author cannot take it back");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn ephemeral_events_are_not_stored() {
        let (mut s, dir) = open("ephemeral");
        let k = Keys::generate();
        assert!(matches!(
            s.insert(k.sign(K_HEARTBEAT, vec![], String::new())),
            Insert::Rejected("ephemeral")
        ));
        assert_eq!(s.len(), 0);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn parameterized_replaceable_keyed_by_d_tag() {
        let (mut s, dir) = open("prepl");
        let k = Keys::generate();
        let r = |d: &str, score: &str, t| {
            at(
                &k,
                K_RATING,
                tg(&[&["d", d], &["c", "m"], &["score", score]]),
                "",
                t,
            )
        };
        assert!(stored(s.insert(r("x", "1", 10))));
        assert!(
            stored(s.insert(r("y", "2", 10))),
            "different d tag = different slot"
        );
        assert!(stored(s.insert(r("x", "3", 20))));
        assert!(
            matches!(s.insert(r("x", "4", 15)), Insert::Rejected(_)),
            "older version loses"
        );
        assert_eq!(s.len(), 2);
        assert_eq!(
            s.replaceable(&k.pubkey, K_RATING, "x")
                .unwrap()
                .tag("score"),
            Some("3")
        );
        // the replaced version is gone from every index
        assert_eq!(q(&s, serde_json::json!({"#c": ["m"]})).len(), 2);
        assert_eq!(s.len(), 2);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn query_uses_each_index_correctly() {
        let (mut s, dir) = open("query");
        let (a, b) = (Keys::generate(), Keys::generate());
        let root = at(&a, K_POST, tg(&[&["c", "m"]]), "root", 100);
        let quote = at(
            &b,
            K_POST,
            tg(&[&["c", "bio"], &["q", &root.id.hex()]]),
            "quote",
            105,
        );
        s.insert(root.clone());
        s.insert(quote.clone());
        let mut replies = vec![];
        for i in 0..5 {
            let r = reply_to(&b, &root, &root, 110 + i);
            s.insert(r.clone());
            replies.push(r);
        }
        // ids: exact, newest first, limited
        let got = q(
            &s,
            serde_json::json!({"ids": [root.id.hex(), replies[4].id.hex()], "limit": 1}),
        );
        assert_eq!(
            got.iter().map(|e| e.id).collect::<Vec<_>>(),
            [replies[4].id]
        );
        // ids match exactly: a prefix finds nothing
        assert!(q(&s, serde_json::json!({"ids": [&root.id.hex()[..12]]})).is_empty());
        // #e: referencing events (replies and quotes), no duplicates although replies tag root twice
        let refs = q(&s, serde_json::json!({"#e": [root.id.hex()]}));
        assert_eq!(refs.len(), 5);
        assert_eq!(refs[0].id, replies[4].id);
        assert_eq!(q(&s, serde_json::json!({"#q": [root.id.hex()]})).len(), 1);
        // a tag with a time window, and with a kind
        assert_eq!(
            q(
                &s,
                serde_json::json!({"#e": [root.id.hex()], "since": 111, "until": 113})
            )
            .len(),
            3
        );
        assert_eq!(
            q(&s, serde_json::json!({"#c": ["m"], "kinds": [11]}))[0].id,
            root.id
        );
        assert_eq!(
            q(&s, serde_json::json!({"#c": ["m", "bio"], "limit": 2})).len(),
            2
        );
        // time index
        let all = q(&s, serde_json::json!({}));
        assert_eq!(all.len(), 7);
        assert!(all.windows(2).all(|w| w[0].created_at >= w[1].created_at));
        assert_eq!(
            q(&s, serde_json::json!({"authors": [a.pubkey.hex()]})).len(),
            1
        );
        assert!(q(&s, serde_json::json!({"limit": 0})).is_empty());
        assert_eq!(s.query(&Filter::default(), 3).len(), 3, "hard cap");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn thread_structure() {
        let (mut s, dir) = open("tree");
        let k = Keys::generate();
        let root = at(&k, K_POST, tg(&[&["c", "m"]]), "root", 1);
        let r1 = reply_to(&k, &root, &root, 2);
        let r2 = reply_to(&k, &root, &r1, 3);
        let r3 = reply_to(&k, &root, &r2, 4);
        for e in [&root, &r1, &r2, &r3] {
            s.insert(e.clone());
        }
        assert_eq!(
            s.children(&root.id)
                .iter()
                .map(|e| e.id)
                .collect::<Vec<_>>(),
            [r1.id],
            "r2/r3 tag root but are not its children"
        );
        assert_eq!(s.children(&r1.id)[0].id, r2.id);
        assert_eq!(s.descendant_count(&root.id, 100), 3);
        assert_eq!(s.descendant_count(&root.id, 2), 2, "capped");
        assert_eq!(s.replies_under(&root.id), 3, "counted as posts arrive");
        assert_eq!(s.descendant_count(&r3.id, 100), 0);
        // ratings and deletions point at a message with `e` tags but are not replies
        let rating = at(
            &k,
            K_RATING,
            tg(&[
                &["d", "x"],
                &["e", &root.id.hex()],
                &["p", &k.pubkey.hex()],
                &["score", "5"],
            ]),
            "great",
            5,
        );
        s.insert(rating);
        assert_eq!(s.children(&root.id).len(), 1);
        assert_eq!(s.descendant_count(&root.id, 100), 3);
        s.remove(&r2.id);
        assert_eq!(
            s.descendant_count(&root.id, 100),
            1,
            "orphans are not reachable"
        );
        assert!(s.remove(&r2.id).is_none());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn eviction_spares_own_pinned_and_metadata() {
        let (mut s, dir) = open("cap");
        let (me, other) = (me(), Keys::generate());
        let mine = at(&me, K_POST, tg(&[&["c", "m"]]), "mine", 1);
        let pinned = at(&other, K_POST, tg(&[&["c", "m"]]), "pinned", 2);
        let profile = at(&other, K_PROFILE, vec![], "{}", 3);
        for e in [&mine, &pinned, &profile] {
            s.insert(e.clone());
        }
        s.pin([pinned.id], true);
        let posts: Vec<Event> = (0..20)
            .map(|i| at(&other, K_POST, tg(&[&["c", "m"]]), &format!("p{i}"), 10 + i))
            .collect();
        for p in &posts {
            s.insert(p.clone());
        }
        assert_eq!(
            s.evict(&keep(), usize::MAX, Store::usage_rank).0,
            0,
            "under the limit"
        );
        assert_eq!(s.len(), 23);
        let n = squeeze(&mut s, 0.5, Store::usage_rank);
        let (size, limit, ..) = s.usage();
        assert!(size <= limit - limit / 10, "down to 90% of the limit");
        assert!(n >= 10 && s.len() == 23 - n);
        assert!(s.holds(&mine.id) && s.holds(&pinned.id) && s.holds(&profile.id));
        assert!(
            s.holds(&posts[19].id) && !s.holds(&posts[0].id),
            "oldest go first"
        );
        let _ = fs::remove_dir_all(dir);
    }

    fn keep() -> Retention {
        Retention { max_age: None }
    }

    #[test]
    fn silent_authors_are_not_forgotten() {
        let (mut s, dir) = open("silent");
        let (_, other) = (me(), Keys::generate());
        let old = at(&other, K_POST, tg(&[&["c", "m"]]), "old", 1000);
        s.insert(old.clone());
        assert_eq!(s.last_seen[&other.pubkey], 1000);
        s.touch(other.pubkey, 5); // presence never moves backwards
        assert_eq!(s.last_seen[&other.pubkey], 1000);
        // unseen for decades, still kept while there is room
        assert_eq!(s.evict(&keep(), usize::MAX, Store::usage_rank).0, 0);
        assert!(s.holds(&old.id));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn top_level_index() {
        let (mut s, dir) = open("tops");
        let k = Keys::generate();
        let a = at(&k, K_POST, vec![], "a", 1);
        let b = at(&k, K_POST, vec![], "b", 2);
        s.insert(a.clone());
        s.insert(b.clone());
        s.insert(reply_to(&k, &a, &a, 3));
        let tops: Vec<Id> = s.top_level(10).iter().map(|e| e.id).collect();
        assert_eq!(tops, [b.id, a.id], "top-level topics only, newest first");
        assert_eq!(s.children(&a.id).len(), 1);
        s.remove(&b.id);
        assert_eq!(s.top_level(10).len(), 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn memory_is_a_cache_over_the_database() {
        let dir = tmpdir("spill");
        let (me, other) = (me(), Keys::generate());
        // a cache of 1 MiB, far less than what is stored
        let at_dir = Storage {
            memory: 1 << 20,
            ..storage(&dir, Some(1 << 30))
        };
        let mut s = Store::open(&at_dir, me.pubkey, HashSet::new()).unwrap();
        let body = "x".repeat(4000);
        let root = at(&other, K_POST, tg(&[&["c", "m"]]), "root", 50);
        s.insert(root.clone());
        let replies: Vec<Event> = (0..600)
            .map(|i| {
                let mut r = reply_to(&other, &root, &root, 100 + i);
                r.content = body.clone().into_bytes();
                r.id = Event::compute_id(&r.pubkey, 100 + i, K_POST, &r.tags, &r.content, "");
                r
            })
            .collect();
        for e in &replies {
            s.insert(e.clone());
        }
        let (used, allowed, cached) = s.memory();
        assert!(used <= allowed + 8192, "the cache keeps to its budget");
        assert!(cached < 601, "not everything is in memory");
        // everything is still there: by id, by reference, by time
        assert!(replies.iter().all(|r| s.get(&r.id).is_some()));
        assert_eq!(q(&s, serde_json::json!({"ids": [root.id.hex()]})).len(), 1);
        assert_eq!(q(&s, serde_json::json!({"#e": [root.id.hex()]})).len(), 600);
        assert_eq!(s.children(&root.id).len(), 600);
        assert_eq!(s.replies_under(&root.id), 600);
        assert_eq!(
            q(
                &s,
                serde_json::json!({"authors": [other.pubkey.hex()], "until": 105})
            )
            .len(),
            7
        );
        assert!(matches!(s.insert(root.clone()), Insert::Duplicate(_)));
        // a restart starts from the database
        s.flush();
        drop(s);
        let s = Store::open(&at_dir, me.pubkey, HashSet::new()).unwrap();
        assert_eq!(s.len(), 601);
        assert!(s.holds(&root.id) && s.children(&root.id).len() == 600);
        assert_eq!(
            s.search("root", 10).len(),
            1,
            "the search index is on disk too"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_database_keeps_to_its_size() {
        let dir = tmpdir("disklimit");
        let (me, other) = (me(), Keys::generate());
        let mut s =
            Store::open(&storage(&dir, Some(64 * 1024)), me.pubkey, HashSet::new()).unwrap();
        let body = "x".repeat(900);
        let mine: Vec<Event> = (0..5)
            .map(|i| at(&me, K_POST, vec![], &body, 10 + i))
            .collect();
        for e in &mine {
            s.insert(e.clone());
        }
        let theirs: Vec<Event> = (0..200)
            .map(|i| at(&other, K_POST, vec![], &format!("{body}{i}"), 100 + i))
            .collect();
        for e in &theirs {
            s.insert(e.clone());
        }
        // the lowest-ranked (here: the oldest) go until it fits
        s.evict(&keep(), usize::MAX, |_, e| e.created_at as f64);
        let (size, limit, n, on_disk) = s.usage();
        assert!(on_disk && size <= limit, "{size} > {limit}");
        assert!(n < 205);
        assert!(
            mine.iter().all(|e| s.holds(&e.id)),
            "own events are never forgotten"
        );
        assert!(theirs.iter().rev().take(10).all(|e| s.holds(&e.id)));
        assert!(!s.holds(&theirs[0].id), "the lowest-ranked went first");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn memory_only_writes_nothing() {
        let dir = tmpdir("memonly");
        let me = me();
        let mut s = Store::open(&storage(&dir, None), me.pubkey, HashSet::new()).unwrap();
        let e = at(&me, K_POST, vec![], "here", 10);
        s.insert(e.clone());
        assert!(s.holds(&e.id) && !s.usage().3);
        assert!(!dir.exists(), "no files at all");
        drop(s);
        let s = Store::open(&storage(&dir, None), me.pubkey, HashSet::new()).unwrap();
        assert!(s.is_empty(), "nothing survives a restart");
    }

    #[test]
    fn popularity_decays_persists_and_counts_citations() {
        let (mut s, dir) = open("pop");
        let k = Keys::generate();
        let a = at(&k, K_POST, tg(&[&["c", "m"]]), "a", now());
        s.insert(a.clone());
        s.bump(&a.id, 3.0);
        s.bump(&a.id, 1.0);
        assert!((s.popularity(&a.id) - 4.0).abs() < 1e-3);
        s.bump(&Id([7; 16]), 5.0); // unknown events are ignored
        assert_eq!(s.popularity(&Id([7; 16])), 0.0);
        assert!(
            (decayed(4.0, 0, POP_HALF_LIFE) - 2.0).abs() < 1e-9,
            "halves every half-life"
        );
        let exported = s.export_popularity(10);
        assert_eq!(exported.len(), 1);
        let (mut s2, dir2) = open("pop2");
        s2.insert(a.clone());
        s2.load_popularity(&exported);
        assert!((s2.popularity(&a.id) - 4.0).abs() < 1e-3);
        // citations: q tags only (replies don't count)
        let cite = at(
            &k,
            K_POST,
            tg(&[&["c", "m"], &["q", &a.id.hex()]]),
            "cites a",
            now(),
        );
        let reply = reply_to(&k, &a, &a, now());
        s.insert(cite);
        s.insert(reply);
        assert_eq!(s.cited_by(&a.id), 1);
        assert!(s.keep_score(&a.id) > s.keep_score(&Id([1; 16])));
        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(dir2);
    }

    #[test]
    fn each_node_ranks_by_its_own_strategy() {
        let (mut s, dir) = open("strategy");
        let (_, a, b) = (me(), Keys::generate(), Keys::generate());
        let t = now();
        let from_a: Vec<Event> = (0..6)
            .map(|i| {
                at(
                    &a,
                    K_POST,
                    tg(&[&["c", "m"]]),
                    &format!("a{i}"),
                    t - 100 + i,
                )
            })
            .collect();
        let from_b: Vec<Event> = (0..6)
            .map(|i| at(&b, K_POST, tg(&[&["c", "m"]]), &format!("b{i}"), t - 50 + i))
            .collect();
        for e in from_a.iter().chain(&from_b) {
            s.insert(e.clone());
        }
        // a node that values A's work (say, by reputation) keeps A's posts, whatever their age
        let favour_a = |_: &Store, e: &Event| if e.pubkey == a.pubkey { 1.0 } else { 0.0 };
        squeeze(&mut s, 0.7, favour_a);
        assert!(from_a.iter().all(|e| s.holds(&e.id)));
        assert!(from_b.iter().filter(|e| s.holds(&e.id)).count() < 6);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn cache_pressure_drops_least_popular_first() {
        let (mut s, dir) = open("pressure");
        let (_, other) = (me(), Keys::generate());
        let t = now();
        let old_cited = at(
            &other,
            K_POST,
            tg(&[&["c", "m"]]),
            "old but cited",
            t - 86400,
        );
        s.insert(old_cited.clone());
        let posts: Vec<Event> = (0..15)
            .map(|i| {
                at(
                    &other,
                    K_POST,
                    tg(&[&["c", "m"]]),
                    &format!("p{i}"),
                    t - 3600 + i,
                )
            })
            .collect();
        for p in &posts {
            s.insert(p.clone());
        }
        let hot = posts[0].clone();
        for _ in 0..3 {
            s.insert(at(
                &other,
                K_POST,
                tg(&[&["c", "x"], &["q", &old_cited.id.hex()]]),
                &format!("cite {}", s.len()),
                t,
            ));
        }
        s.bump(&hot.id, 50.0);
        squeeze(&mut s, 0.5, Store::usage_rank);
        assert!(s.len() < 19);
        assert!(s.holds(&old_cited.id), "cited content survives the cap");
        assert!(s.holds(&hot.id), "used content survives the cap");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn nip50_queries_use_the_index() {
        let (mut s, dir) = open("nip50");
        let k = Keys::generate();
        let a = at(
            &k,
            K_POST,
            tg(&[&["c", "bio"], &["title", "CRISPR screen"]]),
            "off-target effects",
            10,
        );
        let b = at(&k, K_POST, tg(&[&["c", "bio2"]]), "crispr reply", 20);
        let c = at(&k, K_POST, tg(&[&["c", "chem"]]), "crispr reagents", 30);
        for e in [&a, &b, &c] {
            s.insert(e.clone());
        }
        let ids = |v: serde_json::Value| q(&s, v).iter().map(|e| e.id).collect::<Vec<_>>();
        assert_eq!(
            ids(serde_json::json!({"search": "crispr", "#c": ["bio"], "kinds": [11]})),
            [a.id]
        );
        assert_eq!(ids(serde_json::json!({"search": "crispr"})).len(), 3);
        assert_eq!(
            ids(serde_json::json!({"search": "crispr effects"})),
            [a.id],
            "all tokens must match"
        );
        assert_eq!(
            ids(serde_json::json!({"search": "crispr", "limit": 1})).len(),
            1
        );
        assert_eq!(
            ids(serde_json::json!({"search": "crispr"}))[0],
            a.id,
            "relevance order: title match first"
        );
        s.remove(&a.id);
        assert!(q(&s, serde_json::json!({"search": "effects"})).is_empty());
        let _ = fs::remove_dir_all(dir);
    }
}
