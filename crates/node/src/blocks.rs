//! Files the IPFS way, without an IPFS node: content addressing, a file cache,
//! and the CAR format files travel in.
//!
//! - A file becomes a UnixFS DAG exactly as Kubo builds it with `ipfs add
//!   --cid-version=1` (256 KiB chunks, raw leaves, balanced tree of 174 links,
//!   SHA-256), so its CID is the one any IPFS node would give it.
//! - The cache is one SQLite file (`files.db` in the store) under a size limit.
//!   Files are cached (evicted least recently used first), waiting (kept until
//!   an IPFS service has taken them), or pinned (kept for good).
//! - Every block that comes from elsewhere is checked against its CID before
//!   it is kept or served.

use ipld_core::cid::Cid;
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use rust_unixfs::file::adder::FileAdder;
use rust_unixfs::walk::{ContinuedWalk, Walker};
use rust_unixfs::{MaybeResolved, resolve};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::Path;

pub const RAW: u64 = 0x55;
pub const DAG_PB: u64 = 0x70;
const SHA2_256: u64 = 0x12;

/// Does `data` hash to `cid`? Only the codecs and hash UnixFS files use.
pub fn verify(cid: &Cid, data: &[u8]) -> bool {
    matches!(cid.codec(), RAW | DAG_PB)
        && cid.hash().code() == SHA2_256
        && cid.hash().digest() == Sha256::digest(data).as_slice()
}

/// A file as UnixFS blocks, the root last; and the root's CID.
pub fn chunk(data: &[u8]) -> (Cid, Vec<(Cid, Vec<u8>)>) {
    let mut adder = FileAdder::builder().build();
    let mut blocks = vec![];
    let mut rest = data;
    while !rest.is_empty() {
        let (out, n) = adder.push(rest);
        blocks.extend(out);
        rest = rest.get(n..).unwrap_or_default();
    }
    blocks.extend(adder.finish());
    let root = match blocks.last() {
        Some((c, _)) => *c,
        // an empty file: the empty raw block
        None => {
            let (c, b) = raw_block(&[]);
            blocks.push((c, b));
            c
        }
    };
    (root, blocks)
}

fn raw_block(data: &[u8]) -> (Cid, Vec<u8>) {
    let mut mh = vec![SHA2_256 as u8, 32];
    mh.extend_from_slice(&Sha256::digest(data));
    let cid = ipld_core::cid::multihash::Multihash::from_bytes(&mh)
        .map(|h| Cid::new_v1(RAW, h))
        .unwrap_or_default();
    (cid, data.to_vec())
}

/// Where blocks come from while walking a DAG.
pub trait Source {
    fn get(&self, cid: &Cid) -> Option<Vec<u8>>;
}
impl Source for HashMap<Cid, Vec<u8>> {
    fn get(&self, cid: &Cid) -> Option<Vec<u8>> {
        HashMap::get(self, cid).cloned()
    }
}

/// Follow `segments` (a path inside a directory) from `root` to what they name.
pub fn resolve_path(src: &impl Source, root: Cid, segments: &[&str]) -> Result<Cid, String> {
    let mut at = root;
    for seg in segments.iter().filter(|s| !s.is_empty()) {
        let block = src.get(&at).ok_or_else(|| format!("missing block {at}"))?;
        let mut cache = None;
        let mut step = resolve(&block, seg, &mut cache).map_err(|e| format!("{at}: {e}"))?;
        at = loop {
            match step {
                MaybeResolved::Found(c) => break c,
                MaybeResolved::NotFound => return Err(format!("no '{seg}' in {at}")),
                MaybeResolved::NeedToLoadMore(lookup) => {
                    let next = *lookup.pending_links().0;
                    let b = src
                        .get(&next)
                        .ok_or_else(|| format!("missing block {next}"))?;
                    step = lookup
                        .continue_walk(&b, &mut cache)
                        .map_err(|e| format!("{next}: {e}"))?;
                }
            }
        };
    }
    Ok(at)
}

/// Reads a file's bytes in order, a block at a time.
pub struct Reader<S> {
    src: S,
    walker: Walker,
    cache: Option<rust_unixfs::file::visit::Cache>,
}

impl<S: Source> Reader<S> {
    pub fn new(src: S, root: Cid) -> Reader<S> {
        Reader {
            src,
            walker: Walker::new(root, String::new()),
            cache: None,
        }
    }
    /// The next piece of the file; None at the end. Directories are an error:
    /// ask for a file inside them.
    pub fn next_chunk(&mut self) -> Option<Result<Vec<u8>, String>> {
        while self.walker.should_continue() {
            let next = *self.walker.pending_links().0;
            let Some(block) = self.src.get(&next) else {
                return Some(Err(format!("missing block {next}")));
            };
            match self.walker.next(&block, &mut self.cache) {
                Ok(ContinuedWalk::File(seg, ..)) => {
                    let b = seg.as_bytes();
                    if !b.is_empty() {
                        return Some(Ok(b.to_vec()));
                    }
                }
                Ok(ContinuedWalk::Directory(..) | ContinuedWalk::RootDirectory(..)) => {
                    return Some(Err(
                        "a directory: ask for a file inside it (CID/name)".into()
                    ));
                }
                Ok(ContinuedWalk::Symlink(..)) => return Some(Err("a symlink".into())),
                Ok(ContinuedWalk::Bucket(..)) => {}
                Err(e) => return Some(Err(e.to_string())),
            }
        }
        None
    }
    /// The whole file, at most `max` bytes (true if cut short).
    pub fn read_to(&mut self, max: usize) -> Result<(Vec<u8>, bool), String> {
        let mut out = vec![];
        while let Some(c) = self.next_chunk() {
            out.extend_from_slice(&c?);
            if out.len() >= max {
                out.truncate(max);
                return Ok((out, true));
            }
        }
        Ok((out, false))
    }
}

/// The blocks a file needs, in walk order, and its size: an error if any is
/// missing (or the root is not a file).
pub fn file_blocks(src: &impl Source, root: Cid) -> Result<(Vec<Cid>, u64), String> {
    let mut walker = Walker::new(root, String::new());
    let mut cache = None;
    let mut order = vec![];
    let mut size = 0u64;
    while walker.should_continue() {
        let next = *walker.pending_links().0;
        let block = src
            .get(&next)
            .ok_or_else(|| format!("missing block {next}"))?;
        order.push(next);
        match walker.next(&block, &mut cache).map_err(|e| e.to_string())? {
            ContinuedWalk::File(seg, ..) => size += seg.as_bytes().len() as u64,
            ContinuedWalk::Bucket(..) => {}
            _ => return Err("not a file".into()),
        }
    }
    Ok((order, size))
}

// ---- CAR v1: how blocks travel over HTTP (trustless gateways) ------------------

fn put_varint(out: &mut Vec<u8>, mut n: u64) {
    loop {
        let b = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}
fn get_varint(b: &[u8]) -> Option<(u64, usize)> {
    let mut n = 0u64;
    for (i, x) in b.iter().enumerate().take(10) {
        n |= u64::from(x & 0x7f) << (7 * i);
        if x & 0x80 == 0 {
            return Some((n, i + 1));
        }
    }
    None
}

/// A CAR header naming `root`: the DAG-CBOR map {roots: [root], version: 1}.
pub fn car_header(root: &Cid) -> Vec<u8> {
    let cid = root.to_bytes();
    let mut h = vec![0xa2, 0x65];
    h.extend_from_slice(b"roots");
    h.extend_from_slice(&[0x81, 0xd8, 0x2a]);
    // bytes: a 0x00 prefix, then the CID
    let n = cid.len() + 1;
    if n < 24 {
        h.push(0x40 | n as u8);
    } else {
        h.extend_from_slice(&[0x58, n as u8]);
    }
    h.push(0);
    h.extend_from_slice(&cid);
    h.push(0x67);
    h.extend_from_slice(b"version");
    h.push(0x01);
    let mut out = vec![];
    put_varint(&mut out, h.len() as u64);
    out.extend_from_slice(&h);
    out
}
/// One block of a CAR.
pub fn car_block(cid: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    put_varint(&mut out, (cid.len() + data.len()) as u64);
    out.extend_from_slice(cid);
    out.extend_from_slice(data);
    out
}

/// Reads a CAR as it arrives, checking each block against its CID.
#[derive(Default)]
pub struct CarReader {
    buf: Vec<u8>,
    header: bool,
}
impl CarReader {
    /// Add bytes; the complete blocks they finish.
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<(Cid, Vec<u8>)>, String> {
        self.buf.extend_from_slice(bytes);
        let mut out = vec![];
        let mut at = 0;
        while let Some((len, n)) = self.buf.get(at..).and_then(get_varint) {
            let end = at + n + len as usize;
            if len > 4 << 20 {
                return Err("CAR: oversized section".into());
            }
            if self.buf.len() < end {
                break;
            }
            let section = self.buf.get(at + n..end).unwrap_or_default();
            if !self.header {
                self.header = true;
            } else {
                let mut cur = std::io::Cursor::new(section);
                let cid = Cid::read_bytes(&mut cur).map_err(|e| format!("CAR: {e}"))?;
                let data = section.get(cur.position() as usize..).unwrap_or_default();
                if !verify(&cid, data) {
                    return Err(format!("CAR: block {cid} does not match its CID"));
                }
                out.push((cid, data.to_vec()));
            }
            at = end;
        }
        self.buf.drain(..at);
        Ok(out)
    }
}

// ---- the cache ------------------------------------------------------------------

/// How long a file stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Hold {
    /// kept while there is room
    Cached = 0,
    /// kept until an IPFS service has taken it (uploaded here, not yet uploaded)
    Waiting = 1,
    /// kept for good
    Pinned = 2,
}
impl Hold {
    fn from_i64(n: i64) -> Hold {
        match n {
            2 => Hold::Pinned,
            1 => Hold::Waiting,
            _ => Hold::Cached,
        }
    }
}

const SCHEMA: i64 = 1;

pub struct Files {
    db: Mutex<Connection>,
    pub limit: u64,
}

/// A block as stored: (CID bytes, data).
pub type RawBlock = (Vec<u8>, Vec<u8>);

/// Files read from the cache by block.
pub struct Cached<'a>(pub &'a Files);
impl Source for Cached<'_> {
    fn get(&self, cid: &Cid) -> Option<Vec<u8>> {
        self.0.block(cid)
    }
}
impl Source for std::sync::Arc<Files> {
    fn get(&self, cid: &Cid) -> Option<Vec<u8>> {
        self.block(cid)
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
fn e(x: rusqlite::Error) -> String {
    format!("file cache: {x}")
}

impl Files {
    /// The cache in `path`, or in memory (None).
    pub fn open(path: Option<&Path>, limit: u64) -> Result<Files, String> {
        let db = match path {
            Some(p) => Connection::open(p),
            None => Connection::open_in_memory(),
        }
        .map_err(e)?;
        let v: i64 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(e)?;
        if v != SCHEMA {
            db.execute_batch(
                "DROP TABLE IF EXISTS files; DROP TABLE IF EXISTS blocks; DROP TABLE IF EXISTS paths;",
            )
            .map_err(e)?;
        }
        db.execute_batch(&format!(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA auto_vacuum=INCREMENTAL;
             CREATE TABLE IF NOT EXISTS files(cid TEXT PRIMARY KEY, bytes INTEGER NOT NULL,
               size INTEGER NOT NULL, hold INTEGER NOT NULL, uploaded INTEGER NOT NULL DEFAULT 0,
               used INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS blocks(file TEXT NOT NULL, n INTEGER NOT NULL,
               cid BLOB NOT NULL, data BLOB NOT NULL, PRIMARY KEY(file, n));
             CREATE INDEX IF NOT EXISTS blocks_cid ON blocks(cid);
             CREATE TABLE IF NOT EXISTS paths(path TEXT PRIMARY KEY, cid TEXT NOT NULL);
             PRAGMA user_version={SCHEMA};"
        ))
        .map_err(e)?;
        Ok(Files {
            db: Mutex::new(db),
            limit,
        })
    }

    /// Keep a file (its blocks, root last or not). Makes room by dropping the
    /// least recently used cached files; refuses if that is not enough.
    pub fn put(
        &self,
        root: &Cid,
        size: u64,
        blocks: &[(Cid, Vec<u8>)],
        hold: Hold,
    ) -> Result<(), String> {
        let key = root.to_string();
        let mut db = self.db.lock();
        if let Some(old) = db
            .query_row("SELECT hold FROM files WHERE cid=?1", [&key], |r| {
                r.get::<_, i64>(0)
            })
            .optional()
            .map_err(e)?
        {
            if hold > Hold::from_i64(old) {
                db.execute(
                    "UPDATE files SET hold=?2 WHERE cid=?1",
                    params![key, hold as i64],
                )
                .map_err(e)?;
            }
            return Ok(());
        }
        let bytes: u64 = blocks.iter().map(|(_, b)| b.len() as u64).sum();
        Self::make_room(&db, self.limit, bytes)?;
        let tx = db.transaction().map_err(e)?;
        tx.execute(
            "INSERT INTO files(cid, bytes, size, hold, used) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![key, bytes as i64, size as i64, hold as i64, now()],
        )
        .map_err(e)?;
        {
            let mut ins = tx
                .prepare("INSERT OR IGNORE INTO blocks(file, n, cid, data) VALUES (?1, ?2, ?3, ?4)")
                .map_err(e)?;
            for (n, (c, b)) in blocks.iter().enumerate() {
                ins.execute(params![key, n as i64, c.to_bytes(), b])
                    .map_err(e)?;
            }
        }
        tx.commit().map_err(e)
    }

    fn used_bytes(db: &Connection) -> u64 {
        db.query_row("SELECT COALESCE(SUM(bytes), 0) FROM files", [], |r| {
            r.get::<_, i64>(0)
        })
        .map(|n| n as u64)
        .unwrap_or(0)
    }

    fn make_room(db: &Connection, limit: u64, need: u64) -> Result<(), String> {
        if need > limit {
            return Err(format!(
                "the file is larger than this node's file cache ({limit} bytes)"
            ));
        }
        let mut used = Self::used_bytes(db);
        if used + need <= limit {
            return Ok(());
        }
        let victims: Vec<(String, i64)> = {
            let mut q = db
                .prepare("SELECT cid, bytes FROM files WHERE hold=0 ORDER BY used ASC")
                .map_err(e)?;
            q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(e)?
                .filter_map(Result::ok)
                .collect()
        };
        for (cid, b) in victims {
            if used + need <= limit {
                break;
            }
            Self::drop_file(db, &cid)?;
            used = used.saturating_sub(b as u64);
        }
        let _ = db.execute_batch("PRAGMA incremental_vacuum;");
        if used + need > limit {
            return Err(
                "the file cache is full of files kept here (pinned, or waiting for an upload)"
                    .into(),
            );
        }
        Ok(())
    }

    fn drop_file(db: &Connection, cid: &str) -> Result<(), String> {
        db.execute("DELETE FROM blocks WHERE file=?1", [cid])
            .map_err(e)?;
        db.execute("DELETE FROM files WHERE cid=?1", [cid])
            .map_err(e)?;
        db.execute("DELETE FROM paths WHERE cid=?1", [cid])
            .map_err(e)?;
        Ok(())
    }

    pub fn has(&self, root: &Cid) -> bool {
        self.db
            .lock()
            .query_row(
                "SELECT 1 FROM files WHERE cid=?1",
                [root.to_string()],
                |_| Ok(()),
            )
            .optional()
            .ok()
            .flatten()
            .is_some()
    }
    /// Mark a file as just used (it moves to the back of the eviction line).
    pub fn touch(&self, root: &Cid) {
        let _ = self.db.lock().execute(
            "UPDATE files SET used=?2 WHERE cid=?1",
            params![root.to_string(), now()],
        );
    }
    /// A block, from whichever file holds it.
    pub fn block(&self, cid: &Cid) -> Option<Vec<u8>> {
        self.db
            .lock()
            .query_row(
                "SELECT data FROM blocks WHERE cid=?1 LIMIT 1",
                [cid.to_bytes()],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
    }
    /// A file's blocks in stored order, from the `skip`th, up to about `max` bytes;
    /// and whether more follow.
    pub fn blocks_of(&self, root: &Cid, skip: u32, max: usize) -> (Vec<RawBlock>, bool) {
        let db = self.db.lock();
        let Ok(mut q) =
            db.prepare("SELECT cid, data FROM blocks WHERE file=?1 AND n>=?2 ORDER BY n")
        else {
            return (vec![], false);
        };
        let Ok(rows) = q.query_map(params![root.to_string(), skip], |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
        }) else {
            return (vec![], false);
        };
        let mut out = vec![];
        let mut total = 0;
        for row in rows.flatten() {
            if total + row.1.len() > max && !out.is_empty() {
                return (out, true);
            }
            total += row.1.len();
            out.push(row);
        }
        (out, false)
    }
    /// The file's size, if it is here.
    pub fn size(&self, root: &Cid) -> Option<u64> {
        self.db
            .lock()
            .query_row(
                "SELECT size FROM files WHERE cid=?1",
                [root.to_string()],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .ok()
            .flatten()
            .map(|n| n as u64)
    }
    pub fn hold(&self, root: &Cid) -> Option<Hold> {
        self.db
            .lock()
            .query_row(
                "SELECT hold FROM files WHERE cid=?1",
                [root.to_string()],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .ok()
            .flatten()
            .map(Hold::from_i64)
    }
    pub fn set_hold(&self, root: &Cid, hold: Hold) {
        let _ = self.db.lock().execute(
            "UPDATE files SET hold=?2 WHERE cid=?1",
            params![root.to_string(), hold as i64],
        );
    }
    pub fn uploaded(&self, root: &Cid) -> bool {
        self.db
            .lock()
            .query_row(
                "SELECT uploaded FROM files WHERE cid=?1",
                [root.to_string()],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n != 0)
            .unwrap_or(false)
    }
    /// An IPFS service has the file: a waiting file becomes a cached one (a
    /// pinned one stays pinned).
    pub fn set_uploaded(&self, root: &Cid) {
        let _ = self.db.lock().execute(
            "UPDATE files SET uploaded=1, hold=CASE WHEN hold=1 THEN 0 ELSE hold END WHERE cid=?1",
            [root.to_string()],
        );
    }
    /// Files kept here (waiting or pinned) that no IPFS service has taken yet.
    pub fn waiting(&self) -> Vec<Cid> {
        let db = self.db.lock();
        let Ok(mut q) =
            db.prepare("SELECT cid FROM files WHERE hold>=1 AND uploaded=0 ORDER BY used")
        else {
            return vec![];
        };
        q.query_map([], |r| r.get::<_, String>(0))
            .map(|rows| {
                rows.flatten()
                    .filter_map(|s| Cid::try_from(s.as_str()).ok())
                    .collect()
            })
            .unwrap_or_default()
    }
    /// The most recently used files, for announcing that this node has them.
    pub fn recent(&self, max: usize) -> Vec<Cid> {
        let db = self.db.lock();
        let Ok(mut q) = db.prepare("SELECT cid FROM files ORDER BY hold DESC, used DESC LIMIT ?1")
        else {
            return vec![];
        };
        q.query_map([max as i64], |r| r.get::<_, String>(0))
            .map(|rows| {
                rows.flatten()
                    .filter_map(|s| Cid::try_from(s.as_str()).ok())
                    .collect()
            })
            .unwrap_or_default()
    }
    /// (bytes kept, files, files waiting for an upload)
    pub fn usage(&self) -> (u64, u32, u32) {
        let db = self.db.lock();
        let bytes = Self::used_bytes(&db);
        let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0) as u32;
        (
            bytes,
            count("SELECT COUNT(*) FROM files"),
            count("SELECT COUNT(*) FROM files WHERE hold>=1 AND uploaded=0"),
        )
    }
    /// Remember what a path inside a directory names.
    pub fn alias(&self, path: &str, cid: &Cid) {
        let _ = self.db.lock().execute(
            "INSERT OR REPLACE INTO paths(path, cid) VALUES (?1, ?2)",
            params![path, cid.to_string()],
        );
    }
    pub fn lookup(&self, path: &str) -> Option<Cid> {
        self.db
            .lock()
            .query_row("SELECT cid FROM paths WHERE path=?1", [path], |r| {
                r.get::<_, String>(0)
            })
            .optional()
            .ok()
            .flatten()
            .and_then(|s| Cid::try_from(s.as_str()).ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_files_are_one_raw_block_with_the_cid_ipfs_gives_them() {
        let (cid, blocks) = chunk(b"hello world");
        // `ipfs add --cid-version=1` of the same bytes
        assert_eq!(
            cid.to_string(),
            "bafkreifzjut3te2nhyekklss27nh3k72ysco7y32koao5eei66wof36n5e"
        );
        assert_eq!(blocks.len(), 1);
        assert!(verify(&cid, &blocks[0].1));
        assert!(!verify(&cid, b"hello world!"));
        let (empty, b) = chunk(b"");
        assert_eq!(
            empty.to_string(),
            "bafkreihdwdcefgh4dqkjv67uzcmw7ojee6xedzdetojuzjevtenxquvyku"
        );
        assert_eq!(b.len(), 1);
    }

    #[test]
    fn large_files_round_trip_through_the_cache_and_a_car() {
        let data: Vec<u8> = (0..1_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let (root, blocks) = chunk(&data);
        assert_eq!(root.codec(), DAG_PB);
        assert_eq!(blocks.len(), 5, "four 256 KiB leaves and the root");
        let files = Files::open(None, 10 << 20).unwrap();
        files
            .put(&root, data.len() as u64, &blocks, Hold::Cached)
            .unwrap();
        let (order, size) = file_blocks(&Cached(&files), root).unwrap();
        assert_eq!((order.len(), size), (5, data.len() as u64));
        assert_eq!(
            Reader::new(Cached(&files), root)
                .read_to(usize::MAX)
                .unwrap(),
            (data.clone(), false)
        );
        let (head, cut) = Reader::new(Cached(&files), root).read_to(1000).unwrap();
        assert_eq!((head.as_slice(), cut), (&data[..1000], true));

        // as a CAR, read back in pieces of any size
        let mut car = car_header(&root);
        for (c, b) in &blocks {
            car.extend(car_block(&c.to_bytes(), b));
        }
        let mut r = CarReader::default();
        let mut got: HashMap<Cid, Vec<u8>> = HashMap::new();
        for piece in car.chunks(9999) {
            got.extend(r.push(piece).unwrap());
        }
        assert_eq!(Reader::new(got, root).read_to(usize::MAX).unwrap().0, data);
        // a changed byte is caught
        let n = car.len() - 10;
        car[n] ^= 1;
        assert!(CarReader::default().push(&car).is_err());
    }

    #[test]
    fn the_cache_keeps_waiting_and_pinned_files_and_drops_the_oldest_cached() {
        let files = Files::open(None, 25_000).unwrap();
        let file = |i: u8| chunk(&[i; 10_000]);
        let (a, ab) = file(1);
        let (b, bb) = file(2);
        let (c, cb) = file(3);
        files.put(&a, 10_000, &ab, Hold::Cached).unwrap();
        files.put(&b, 10_000, &bb, Hold::Waiting).unwrap();
        files.put(&c, 10_000, &cb, Hold::Cached).unwrap();
        assert!(
            !files.has(&a) && files.has(&b) && files.has(&c),
            "the cached file made room"
        );
        assert_eq!(files.waiting(), vec![b]);
        let (d, db) = file(4);
        files.put(&d, 10_000, &db, Hold::Pinned).unwrap();
        assert!(!files.has(&c));
        let (x, xb) = file(5);
        assert!(
            files.put(&x, 10_000, &xb, Hold::Waiting).is_err(),
            "nothing left to drop"
        );
        assert_eq!(files.waiting(), vec![b, d], "pinned files are uploaded too");
        files.set_uploaded(&b);
        files.set_uploaded(&d);
        assert_eq!(
            (files.hold(&b), files.hold(&d), files.waiting()),
            (Some(Hold::Cached), Some(Hold::Pinned), vec![])
        );
        files.put(&x, 10_000, &xb, Hold::Waiting).unwrap();
        assert!(!files.has(&b), "once taken by IPFS, it can go");
        assert_eq!(files.usage(), (20_000, 2, 1));
    }
}
