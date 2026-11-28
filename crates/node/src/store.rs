//! The event cache: the hot part in memory, indexed, over an optional on-disk
//! cache (`disk.rs`, SQLite) holding everything kept, up to a size limit.
//! Memory lets go of events beyond `max_events` (they stay on disk); lookups and
//! queries that miss memory fall through to disk. Without the disk cache, memory
//! is all there is and nothing is written.
//!
//! Retention: content fades when nodes forget it, and each node decides what to
//! forget. Whether the author is still around plays no part: an author keeps
//! hosting their own posts for as long as they run a node.
//!
//! Never forgotten here: this node's own events, events pinned here, and small
//! metadata (profiles, ratings, capabilities, file metadata). Everything
//! else is kept until the node needs room (`max_events` in memory, the disk
//! cache's size limit on disk) or it passes the node's own age limit (`max_age`,
//! off by default); then the node's ranking (`rank`, see `node::Keep`) decides
//! what goes first.

use crate::disk::Disk;
use crate::event::*;
use crate::index::{Hit, Index};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

pub type Ev = Arc<Event>;

/// How long a participant counts as present after their last event or heartbeat
/// (who is around); it has no effect on what is kept.
pub const PRESENCE_TTL: u64 = 7 * 86400;

/// When a node forgets: over `max_events`, or older than `max_age` (seconds).
#[derive(Debug, Clone)]
pub struct Retention {
    pub max_events: usize,
    pub max_age: Option<u64>,
}

pub enum Insert {
    Stored(Ev),
    Duplicate(Ev),
    Rejected(&'static str),
}

pub struct Store {
    ev: HashMap<Id, Ev>,
    by_time: BTreeSet<(u64, Id)>,
    /// the same, per kind, per author, and per person tagged (`p`): queries
    /// narrowed by any of these never scan everything
    by_kind: HashMap<u32, BTreeSet<(u64, Id)>>,
    by_author: HashMap<H32, BTreeSet<(u64, Id)>>,
    by_p: HashMap<H32, BTreeSet<(u64, Id)>>,
    /// posts held under each post, at any depth: every post names its ancestors
    /// (the root, the parent and up to MAX_PATH between), so this is exact for
    /// all but the middle of threads deeper than that
    under: HashMap<Id, u32>,
    /// events citing each event (`q` tags)
    cites: HashMap<Id, u32>,
    /// top-level topics (posts without a parent), by time
    tops: BTreeSet<(u64, Id)>,
    refs: HashMap<Id, Vec<Id>>, // referenced id -> events with e/q tag to it
    repl: HashMap<(H32, u32, String), Id>,
    pub pinned: HashSet<Id>,
    pub last_seen: HashMap<H32, u64>,
    /// this node's own key: its events are never forgotten
    own: H32,
    disk: Option<Disk>,
    pub index: Index,
    /// local usage counter per event: (score at `t`, t); halves every POP_HALF_LIFE
    pop: HashMap<Id, (f32, u64)>,
}

/// The events an event cites (`q`), each once.
fn quoted(e: &Event) -> Vec<Id> {
    let mut v: Vec<Id> = e.tags_named("q").filter_map(Id::from_hex).collect();
    v.sort();
    v.dedup();
    v
}

/// The people an event tags (`p`).
fn tagged(e: &Event) -> impl Iterator<Item = H32> + '_ {
    e.tags_named("p").filter_map(H32::from_hex)
}

fn unindex<K: std::hash::Hash + Eq>(m: &mut HashMap<K, BTreeSet<(u64, Id)>>, k: K, at: &(u64, Id)) {
    if let Some(s) = m.get_mut(&k) {
        s.remove(at);
        if s.is_empty() {
            m.remove(&k);
        }
    }
}

fn is_metadata(kind: u32) -> bool {
    matches!(kind, K_PROFILE | K_RATING | K_CAPABILITY | K_FILE | 3)
}

/// Where the store keeps events.
#[derive(Debug, Clone)]
pub struct Storage {
    /// the directory for the disk cache (`events.db`)
    pub dir: PathBuf,
    /// the disk cache's size limit in bytes; None: memory only, nothing written
    pub disk_limit: Option<u64>,
    /// how many events memory starts with (the hot part)
    pub hot: usize,
}

/// Popularity halves every week without new use.
pub const POP_HALF_LIFE: u64 = 7 * 86400;

fn decayed(score: f32, at: u64, now: u64) -> f64 {
    score as f64 * 0.5f64.powf(now.saturating_sub(at) as f64 / POP_HALF_LIFE as f64)
}

impl Store {
    pub fn open(at: &Storage, own: H32, pins: HashSet<Id>) -> std::io::Result<Store> {
        let disk = match at.disk_limit {
            Some(limit) => {
                std::fs::create_dir_all(&at.dir)?;
                Some(Disk::open(&at.dir.join("events.db"), limit).map_err(std::io::Error::other)?)
            }
            None => None,
        };
        let mut s = Store {
            ev: HashMap::new(),
            by_time: BTreeSet::new(),
            by_kind: HashMap::new(),
            by_author: HashMap::new(),
            by_p: HashMap::new(),
            under: HashMap::new(),
            cites: HashMap::new(),
            tops: BTreeSet::new(),
            refs: HashMap::new(),
            repl: HashMap::new(),
            pinned: pins,
            last_seen: HashMap::new(),
            own,
            disk: None,
            index: Index::new().map_err(std::io::Error::other)?,
            pop: HashMap::new(),
        };
        // memory starts with what is always kept, then the newest
        if let Some(d) = &disk {
            for e in d.hot(at.hot, |e| s.protected(e)) {
                s.remember(e);
            }
        }
        s.disk = disk;
        Ok(s)
    }

    fn protected(&self, e: &Event) -> bool {
        e.pubkey == self.own || self.pinned.contains(&e.id) || is_metadata(e.kind)
    }

    /// The disk cache's (size, limit, events) in bytes, if there is one.
    pub fn disk_usage(&self) -> Option<(u64, u64, u64)> {
        self.disk
            .as_ref()
            .map(|d| (d.size(), d.limit(), d.events()))
    }

    pub fn len(&self) -> usize {
        self.ev.len()
    }
    pub fn is_empty(&self) -> bool {
        self.ev.is_empty()
    }
    /// In memory only; see `load` for the disk cache too.
    pub fn get(&self, id: &Id) -> Option<&Ev> {
        self.ev.get(id)
    }
    /// From memory, or else from the disk cache (brought back into memory, with
    /// the events that refer to it, so its thread reads whole again).
    pub fn load(&mut self, id: &Id) -> Option<Ev> {
        if let Some(e) = self.ev.get(id) {
            return Some(e.clone());
        }
        let d = self.disk.as_ref()?;
        let e = d.get(id)?;
        let around: Vec<Event> = d
            .referencing(id)
            .iter()
            .filter(|r| !self.ev.contains_key(r))
            .filter_map(|r| d.get(r))
            .collect();
        let e = self.remember(e);
        for r in around {
            self.remember(r);
        }
        Some(e)
    }
    /// Is it held here, in memory or on disk?
    pub fn holds(&self, id: &Id) -> bool {
        self.ev.contains_key(id) || self.disk.as_ref().is_some_and(|d| d.contains(id))
    }
    #[allow(dead_code)]
    pub fn contains(&self, id: &Id) -> bool {
        self.ev.contains_key(id)
    }
    /// Top-level topics, newest first.
    pub fn top_level(&self, limit: usize) -> Vec<Ev> {
        self.tops
            .iter()
            .rev()
            .take(limit)
            .filter_map(|(_, id)| self.ev.get(id).cloned())
            .collect()
    }
    pub fn replaceable(&self, pk: &H32, kind: u32, d: &str) -> Option<&Ev> {
        self.repl
            .get(&(*pk, kind, d.to_string()))
            .and_then(|id| self.ev.get(id))
    }
    pub fn referencing(&self, id: &Id) -> Vec<Ev> {
        self.refs
            .get(id)
            .map(|v| v.iter().filter_map(|i| self.ev.get(i).cloned()).collect())
            .unwrap_or_default()
    }
    /// Posts directly under `id` (whose parent is `id`). Ratings, deletions, deeper
    /// descendants and job results also carry `e` tags pointing here; they are not
    /// its children.
    pub fn children(&self, id: &Id) -> Vec<Ev> {
        let mut v: Vec<Ev> = self
            .referencing(id)
            .into_iter()
            .filter(|e| e.kind == K_POST && e.parent() == Some(*id))
            .collect();
        v.dedup_by_key(|e| e.id);
        v
    }
    /// How many posts are held under `id`, at any depth, without walking the
    /// thread (see `under`).
    pub fn replies_under(&self, id: &Id) -> usize {
        self.under.get(id).copied().unwrap_or(0) as usize
    }
    /// Everything under `id`, at any depth (posts name all their ancestors, up to
    /// MAX_PATH: deeper ones are found by walking down).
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
    pub fn iter(&self) -> impl Iterator<Item = &Ev> {
        self.by_time
            .iter()
            .rev()
            .filter_map(|(_, id)| self.ev.get(id))
    }

    pub fn insert(&mut self, e: Event) -> Insert {
        if let Some(x) = self.ev.get(&e.id) {
            return Insert::Duplicate(x.clone());
        }
        if e.is_ephemeral() {
            return Insert::Rejected("ephemeral");
        }
        if e.kind == K_DELETE {
            // everything on the network is public and stays so
            return Insert::Rejected("deletions are not accepted: everything stays public");
        }
        if let Some(x) = self.disk.as_ref().and_then(|d| d.get(&e.id)) {
            return Insert::Duplicate(Arc::new(x));
        }
        let rkey = if e.is_replaceable() {
            Some((e.pubkey, e.kind, String::new()))
        } else if e.is_param_replaceable() {
            Some((e.pubkey, e.kind, e.d_tag().to_string()))
        } else {
            None
        };
        if let Some(k) = &rkey {
            if let Some(old) = self.repl.get(k).and_then(|id| self.ev.get(id)).cloned() {
                if (old.created_at, old.id) >= (e.created_at, e.id) {
                    return Insert::Rejected("duplicate: have newer version");
                }
                self.remove(&old.id);
            }
            // older versions that only the disk cache still has
            let on_disk = self
                .disk
                .as_ref()
                .map(|d| d.replaceable(&k.0, k.1, &k.2))
                .unwrap_or_default();
            if on_disk.iter().any(|v| *v >= (e.created_at, e.id)) {
                return Insert::Rejected("duplicate: have newer version");
            }
            for (_, id) in on_disk {
                self.remove(&id);
            }
        }
        if let Some(d) = self.disk.as_mut() {
            d.put(&e);
            // this node's own events are on disk before anyone is told they are stored
            if e.pubkey == self.own {
                d.commit();
            }
        }
        Insert::Stored(self.remember(e))
    }

    /// Into memory and its indexes (not the disk cache).
    fn remember(&mut self, e: Event) -> Ev {
        if let Some(x) = self.ev.get(&e.id) {
            return x.clone();
        }
        let e = Arc::new(e);
        let ls = self.last_seen.entry(e.pubkey).or_insert(0);
        *ls = (*ls).max(e.created_at);
        let at = (e.created_at, e.id);
        self.by_time.insert(at);
        self.by_kind.entry(e.kind).or_default().insert(at);
        self.by_author.entry(e.pubkey).or_default().insert(at);
        for p in tagged(&e) {
            self.by_p.entry(p).or_default().insert(at);
        }
        if e.kind == K_POST {
            for a in e.ancestors() {
                *self.under.entry(a).or_default() += 1;
            }
        }
        for q in quoted(&e) {
            *self.cites.entry(q).or_default() += 1;
        }
        if e.kind == K_POST && e.parent().is_none() {
            self.tops.insert((e.created_at, e.id));
        }
        for t in &e.tags {
            if t.len() >= 2
                && (t[0] == "e" || t[0] == "q")
                && let Some(r) = Id::from_hex(&t[1])
            {
                self.refs.entry(r).or_default().push(e.id);
            }
        }
        if e.is_replaceable() {
            self.repl.insert((e.pubkey, e.kind, String::new()), e.id);
        } else if e.is_param_replaceable() {
            self.repl
                .insert((e.pubkey, e.kind, e.d_tag().to_string()), e.id);
        }
        self.index.add(&e);
        self.ev.insert(e.id, e.clone());
        e
    }

    /// Forget an event: from memory and from the disk cache.
    pub fn remove(&mut self, id: &Id) -> Option<Ev> {
        if let Some(d) = self.disk.as_mut() {
            d.delete(id);
        }
        self.unload(id)
    }

    /// Let memory go of an event (the disk cache keeps it, if there is one).
    fn unload(&mut self, id: &Id) -> Option<Ev> {
        let e = self.ev.remove(id)?;
        self.index.remove(id);
        self.pop.remove(id);
        let at = (e.created_at, e.id);
        self.by_time.remove(&at);
        self.tops.remove(&at);
        unindex(&mut self.by_kind, e.kind, &at);
        unindex(&mut self.by_author, e.pubkey, &at);
        for p in tagged(&e) {
            unindex(&mut self.by_p, p, &at);
        }
        if e.kind == K_POST {
            for a in e.ancestors() {
                if let Some(n) = self.under.get_mut(&a) {
                    *n = n.saturating_sub(1);
                    if *n == 0 {
                        self.under.remove(&a);
                    }
                }
            }
        }
        for q in quoted(&e) {
            if let Some(n) = self.cites.get_mut(&q) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    self.cites.remove(&q);
                }
            }
        }
        for t in &e.tags {
            if t.len() >= 2
                && (t[0] == "e" || t[0] == "q")
                && let Some(r) = Id::from_hex(&t[1])
                && let Some(v) = self.refs.get_mut(&r)
            {
                v.retain(|x| x != id);
                if v.is_empty() {
                    self.refs.remove(&r);
                }
            }
        }
        if e.is_replaceable() || e.is_param_replaceable() {
            let d = if e.is_replaceable() {
                String::new()
            } else {
                e.d_tag().to_string()
            };
            self.repl.remove(&(e.pubkey, e.kind, d));
        }
        Some(e)
    }

    /// Newest-first query. Memory first, with the narrowest index available; the
    /// disk cache adds what memory is short of.
    pub fn query(&self, f: &Filter, hard_cap: usize) -> Vec<Ev> {
        let limit = f.limit.unwrap_or(hard_cap).min(hard_cap);
        let mut out = self.query_memory(f, hard_cap);
        let Some(d) = self.disk.as_ref() else {
            return out;
        };
        if out.len() >= limit || f.search.is_some() {
            return out;
        }
        let have: HashSet<Id> = out.iter().map(|e| e.id).collect();
        let skip = |id: &Id| have.contains(id) || self.ev.contains_key(id);
        let more: Vec<Event> = if let Some(ids) = f.ids.as_ref() {
            ids.iter()
                .filter_map(|i| Id::from_hex(i))
                .filter(|i| !skip(i))
                .filter_map(|i| d.get(&i))
                .filter(|e| f.matches(e))
                .collect()
        } else if let Some(es) = f.tags.iter().find(|(k, _)| k == "e").map(|(_, v)| v) {
            es.iter()
                .filter_map(|x| Id::from_hex(x))
                .flat_map(|r| d.referencing(&r))
                .filter(|i| !skip(i))
                .collect::<HashSet<_>>()
                .into_iter()
                .filter_map(|i| d.get(&i))
                .filter(|e| f.matches(e))
                .collect()
        } else {
            d.query(f, limit - out.len(), 5000, skip)
        };
        out.extend(more.into_iter().map(Arc::new));
        out.sort_by_key(|e| std::cmp::Reverse((e.created_at, e.id)));
        out.dedup_by_key(|e| e.id);
        out.truncate(limit);
        out
    }

    /// The same, from memory only (never the disk cache).
    pub fn query_hot(&self, f: &Filter, hard_cap: usize) -> Vec<Ev> {
        self.query_memory(f, hard_cap)
    }

    fn query_memory(&self, f: &Filter, hard_cap: usize) -> Vec<Ev> {
        let limit = f.limit.unwrap_or(hard_cap).min(hard_cap);
        let mut out = Vec::new();
        if limit == 0 {
            return out;
        }
        if let Some(q) = &f.search {
            // NIP-50: every word must match (as the index analyzes them: stemmed,
            // without stopwords); results in relevance order, not time order. The
            // rest of the filter still applies.
            let rest = Filter {
                search: None,
                ..f.clone()
            };
            return self
                .index
                .search(q, 5000)
                .into_iter()
                .filter(|h| h.all)
                .filter_map(|h| self.ev.get(&h.id))
                .filter(|e| rest.matches(e))
                .take(limit)
                .cloned()
                .collect();
        }
        if let Some(ids) = f
            .ids
            .as_ref()
            .filter(|ids| ids.iter().all(|i| Id::from_hex(i).is_some()))
        {
            out = ids
                .iter()
                .filter_map(|i| Id::from_hex(i))
                .filter_map(|i| self.ev.get(&i))
                .filter(|e| f.matches(e))
                .cloned()
                .collect();
            out.sort_by_key(|e| std::cmp::Reverse(e.created_at));
            out.truncate(limit);
            return out;
        }
        let lo = (f.since.unwrap_or(0), Id([0; 16]));
        let hi = (f.until.unwrap_or(u64::MAX), Id([0xff; 16]));
        let tag = |n: &str| f.tags.iter().find(|(k, _)| k == n).map(|(_, v)| v);
        if let Some(es) = tag("e") {
            let mut seen = HashSet::new();
            for r in es.iter().filter_map(|x| Id::from_hex(x)) {
                for e in self.referencing(&r) {
                    if seen.insert(e.id) && f.matches(&e) {
                        out.push(e);
                    }
                }
            }
            out.sort_by_key(|e| std::cmp::Reverse(e.created_at));
            out.truncate(limit);
            return out;
        }
        // the narrowest index the filter allows: its authors, the people it
        // asks to be tagged, or its kinds; else everything, newest first
        let keys =
            |v: &Vec<String>| -> Option<Vec<H32>> { v.iter().map(|h| H32::from_hex(h)).collect() };
        let sets: Option<Vec<&BTreeSet<(u64, Id)>>> =
            if let Some(a) = f.authors.as_ref().and_then(keys) {
                Some(a.iter().filter_map(|k| self.by_author.get(k)).collect())
            } else if let Some(p) = tag("p").and_then(keys) {
                Some(p.iter().filter_map(|k| self.by_p.get(k)).collect())
            } else {
                f.kinds
                    .as_ref()
                    .map(|ks| ks.iter().filter_map(|k| self.by_kind.get(k)).collect())
            };
        let mut take = |id: &Id| {
            if let Some(e) = self.ev.get(id)
                && f.matches(e)
            {
                out.push(e.clone());
            }
            out.len() >= limit
        };
        match sets.as_deref() {
            None => {
                for (_, id) in self.by_time.range(lo..=hi).rev() {
                    if take(id) {
                        break;
                    }
                }
            }
            Some([one]) => {
                for (_, id) in one.range(lo..=hi).rev() {
                    if take(id) {
                        break;
                    }
                }
            }
            Some(many) => {
                let mut all: Vec<&(u64, Id)> = many.iter().flat_map(|s| s.range(lo..=hi)).collect();
                all.sort_unstable_by(|a, b| b.cmp(a));
                all.dedup();
                for (_, id) in all {
                    if take(id) {
                        break;
                    }
                }
            }
        }
        out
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

    /// Keep to the limits: forget what is past the age limit, let memory go of
    /// the lowest-ranked beyond `max_events` (the disk cache keeps them), and
    /// shrink the disk cache back under its size limit. Returns how many events
    /// left memory or were forgotten.
    pub fn evict(&mut self, r: &Retention, rank: impl Fn(&Store, &Event) -> f64) -> usize {
        let now = now();
        // past this node's own age limit, if it has one
        let dead: Vec<Id> = match r.max_age {
            Some(age) => self
                .ev
                .values()
                .filter(|e| !self.protected(e) && e.created_at + age < now)
                .map(|e| e.id)
                .collect(),
            None => vec![],
        };
        let mut n = dead.len();
        for id in dead {
            self.remove(&id);
        }
        if let (Some(age), Some(d)) = (r.max_age, self.disk.as_mut()) {
            let (own, pinned) = (self.own, &self.pinned);
            n += d.forget_before(now.saturating_sub(age), |id, kind, pk| {
                *pk == own || pinned.contains(id) || is_metadata(kind)
            });
        }
        if self.ev.len() > r.max_events {
            let target = r.max_events - r.max_events / 10;
            // lowest-ranked first; ties by id, so every run agrees
            let mut cands: Vec<(f64, Id)> = self
                .ev
                .values()
                .filter(|e| !self.protected(e))
                .map(|e| (rank(self, e), e.id))
                .collect();
            cands.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            let victims: Vec<(f64, Id)> = cands.into_iter().take(self.ev.len() - target).collect();
            n += victims.len();
            for (score, id) in victims {
                // with a disk cache, memory only lets go; it stays on disk
                // with its rank, which the disk cache's own eviction starts from
                if let Some(d) = self.disk.as_mut() {
                    d.set_rank(&id, score);
                }
                self.unload(&id);
            }
        }
        if let Some(d) = self.disk.as_mut() {
            let (own, pinned, mem) = (self.own, &self.pinned, &self.ev);
            let gone = d.enforce(|id, kind, pk| {
                *pk == own || pinned.contains(id) || is_metadata(kind) || mem.contains_key(id)
            });
            if gone > 0 {
                tracing::info!(
                    forgotten = gone,
                    "disk cache over its limit: forgot the lowest-ranked events"
                );
            }
        }
        // forget presence of authors with nothing left here and long gone
        let cutoff = now.saturating_sub(PRESENCE_TTL);
        let ev = &self.ev;
        if self.last_seen.len() > 4 * ev.len() + 1024 {
            let alive: HashSet<H32> = ev.values().map(|e| e.pubkey).collect();
            self.last_seen
                .retain(|pk, t| *t >= cutoff || alive.contains(pk));
        }
        self.pop.retain(|_, (s, t)| decayed(*s, *t, now) >= 0.05);
        n
    }

    /// Default ranking: how used and cited something is, minus its age (a month
    /// of age weighs like one doubling of use).
    pub fn usage_rank(&self, e: &Event) -> f64 {
        self.keep_score(&e.id) - now().saturating_sub(e.created_at) as f64 / (30.0 * 86400.0)
    }

    // ---- popularity ----------------------------------------------------------

    /// Record use of an event (viewed, fetched by a peer, returned by a search).
    pub fn bump(&mut self, id: &Id, w: f32) {
        if !self.ev.contains_key(id) {
            return;
        }
        let now = now();
        let p = self.pop.entry(*id).or_insert((0.0, now));
        *p = ((decayed(p.0, p.1, now) as f32) + w, now);
    }
    pub fn popularity(&self, id: &Id) -> f64 {
        self.pop
            .get(id)
            .map(|(s, t)| decayed(*s, *t, now()))
            .unwrap_or(0.0)
    }
    /// Events citing `id` with a `q` tag.
    pub fn cited_by(&self, id: &Id) -> usize {
        self.cites.get(id).copied().unwrap_or(0) as usize
    }
    /// ln(1 + use + 2·citations): what eviction weighs against age.
    pub fn keep_score(&self, id: &Id) -> f64 {
        (1.0 + self.popularity(id) + 2.0 * self.cited_by(id) as f64).ln()
    }
    pub fn export_popularity(&self, max: usize) -> Vec<crate::pb::Popularity> {
        let mut v: Vec<(&Id, &(f32, u64))> = self.pop.iter().collect();
        v.sort_by(|a, b| b.1.0.total_cmp(&a.1.0));
        v.into_iter()
            .take(max)
            .map(|(id, (s, t))| crate::pb::Popularity {
                id: id.0.to_vec(),
                score: *s,
                at: *t,
            })
            .collect()
    }
    pub fn load_popularity(&mut self, entries: &[crate::pb::Popularity]) {
        for p in entries {
            if let Some(id) = Id::from_bytes(&p.id) {
                self.pop.insert(id, (p.score, p.at));
            }
        }
    }

    /// Ranked full-text hits that are still cached.
    pub fn search(&self, query: &str, cap: usize) -> Vec<Hit> {
        self.index
            .search(query, cap)
            .into_iter()
            .filter(|h| self.ev.contains_key(&h.id))
            .collect()
    }

    pub fn touch(&mut self, pk: H32, t: u64) {
        let ls = self.last_seen.entry(pk).or_insert(0);
        *ls = (*ls).max(t);
    }

    pub fn flush(&mut self) {
        self.index.commit();
        if let Some(d) = self.disk.as_mut() {
            d.commit();
        }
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
            disk_limit: disk,
            hot: 200_000,
        }
    }
    /// A store with a disk cache, as nodes run by default (when built with one).
    fn reopen(dir: &std::path::Path, pins: HashSet<Id>) -> Store {
        Store::open(
            &storage(dir, cfg!(feature = "disk").then_some(1 << 30)),
            me().pubkey,
            pins,
        )
        .unwrap()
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
        let p1 = other.sign(K_PROFILE, vec![], "a".into());
        s.insert(p1);
        let mut p2 = other.sign(K_PROFILE, vec![], "b".into());
        p2.created_at += 1; // signature not rechecked by store
        s.insert(p2);
        assert_eq!(
            s.replaceable(&other.pubkey, K_PROFILE, "").unwrap().text(),
            "b"
        );

        // an author going silent changes nothing: nodes forget by their own rules
        s.last_seen.insert(other.pubkey, 1);
        assert_eq!(s.evict(&keep(1000), Store::usage_rank), 0);
        // a node that forgets after an hour drops the old reply, never its own root
        let hour = Retention {
            max_events: 1000,
            max_age: Some(3600),
        };
        assert_eq!(s.evict(&hour, Store::usage_rank), 1);
        assert!(s.contains(&root.id) && !s.contains(&reply.id));

        // pinned content survives
        s.insert(reply.clone());
        s.pin([reply.id], true);
        assert_eq!(s.evict(&hour, Store::usage_rank), 0);

        s.flush();
        drop(s);
        if !cfg!(feature = "disk") {
            return; // memory only: nothing survives a restart
        }
        let s2 = reopen(&dir, HashSet::from([reply.id]));
        assert!(s2.contains(&root.id) && s2.contains(&reply.id) && s2.pinned.contains(&reply.id));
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
                "ids" => f.ids = strs(x),
                "authors" => f.authors = strs(x),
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
                t if t.starts_with('#') => f
                    .tags
                    .push((t[1..].to_string(), strs(x).unwrap_or_default())),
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
        assert!(s.contains(&post.id), "even its author cannot take it back");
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
        assert_eq!(s.iter().count(), 2);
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
    fn eviction_cap_spares_own_pinned_and_metadata() {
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
        assert_eq!(s.evict(&keep(1000), Store::usage_rank), 0);
        assert_eq!(s.len(), 23);
        let n = s.evict(&keep(10), Store::usage_rank);
        assert_eq!(s.len(), 9, "trimmed to 90% of the cap");
        assert_eq!(n, 14);
        assert!(s.contains(&mine.id) && s.contains(&pinned.id) && s.contains(&profile.id));
        assert!(
            s.contains(&posts[19].id) && !s.contains(&posts[0].id),
            "oldest go first"
        );
        let _ = fs::remove_dir_all(dir);
    }

    fn keep(max_events: usize) -> Retention {
        Retention {
            max_events,
            max_age: None,
        }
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
        assert_eq!(s.evict(&keep(1000), Store::usage_rank), 0);
        assert!(s.contains(&old.id));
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

    #[cfg(feature = "disk")]
    #[test]
    fn memory_lets_go_and_the_disk_cache_keeps() {
        let (mut s, dir) = open("spill");
        let (me, other) = (me(), Keys::generate());
        let root = at(&other, K_POST, tg(&[&["c", "m"]]), "root", 50);
        s.insert(root.clone());
        let replies: Vec<Event> = (0..30)
            .map(|i| reply_to(&other, &root, &root, 100 + i))
            .collect();
        for e in &replies {
            s.insert(e.clone());
        }
        let mine = at(&me, K_POST, tg(&[&["c", "m"]]), "mine", 10);
        s.insert(mine.clone());
        // memory holds 10: the rest leave memory, oldest first, but stay on disk
        let n = s.evict(&keep(10), |_, e| e.created_at as f64);
        assert!(n > 0 && s.len() <= 10);
        assert!(s.contains(&mine.id), "own events stay in memory");
        assert!(!s.contains(&root.id) && s.holds(&root.id));
        assert_eq!(s.disk_usage().unwrap().2, 32);
        // queries fall through: by id, by reference, by time
        assert_eq!(q(&s, serde_json::json!({"ids": [root.id.hex()]})).len(), 1);
        assert_eq!(q(&s, serde_json::json!({"#e": [root.id.hex()]})).len(), 30);
        assert_eq!(
            q(&s, serde_json::json!({"kinds": [K_POST], "limit": 32})).len(),
            32
        );
        assert_eq!(
            q(
                &s,
                serde_json::json!({"authors": [other.pubkey.hex()], "until": 105})
            )
            .len(),
            7
        );
        // a re-sent event already on disk is a duplicate, not new
        assert!(matches!(s.insert(root.clone()), Insert::Duplicate(_)));
        // loading brings it back into memory with what refers to it
        assert!(s.load(&root.id).is_some());
        assert!(s.contains(&root.id) && s.children(&root.id).len() == 30);
        // a restart starts from the disk cache
        drop(s);
        let s = Store::open(
            &Storage {
                hot: 5,
                ..storage(&dir, Some(1 << 30))
            },
            me.pubkey,
            HashSet::new(),
        )
        .unwrap();
        assert!(s.contains(&mine.id), "always kept");
        assert_eq!(s.len(), 6, "own events plus the five newest");
        assert!(s.holds(&root.id));
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(feature = "disk")]
    #[test]
    fn the_disk_cache_keeps_to_its_size() {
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
        // memory lets go of all but 10, with their age as rank; then the disk
        // cache forgets the lowest-ranked of those until it fits
        s.evict(&keep(10), |_, e| e.created_at as f64);
        let (size, limit, n) = s.disk_usage().unwrap();
        assert!(size <= limit, "{size} > {limit}");
        assert!(n < 205);
        assert!(
            mine.iter().all(|e| s.holds(&e.id)),
            "own events are never forgotten"
        );
        assert!(
            theirs.iter().rev().take(10).all(|e| s.holds(&e.id)),
            "nor what is in memory"
        );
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
        assert!(s.contains(&e.id) && s.disk_usage().is_none());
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
        s.evict(&keep(10), favour_a);
        assert_eq!(s.len(), 9);
        assert!(from_a.iter().all(|e| s.contains(&e.id)));
        assert_eq!(from_b.iter().filter(|e| s.contains(&e.id)).count(), 3);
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
        s.evict(&keep(10), Store::usage_rank);
        assert_eq!(s.len(), 9);
        assert!(s.contains(&old_cited.id), "cited content survives the cap");
        assert!(s.contains(&hot.id), "used content survives the cap");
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
