//! Files on IPFS, through IPFS itself. The node runs no IPFS of its own: it is a
//! proxy, so web apps can reach IPFS through any Sametra node they talk to (or
//! through any other IPFS gateway; the files are the same).
//!
//! - **Adding** a file uploads it at once to IPFS RPC endpoints the operator
//!   names (`--ipfs-upload`: their own Kubo, or a pinning service with Kubo's
//!   API). The CID is the one IPFS answers with; nothing is computed here.
//! - **Reading** `/ipfs/CID[/path]` (and `ipfs_get`) asks IPFS HTTP gateways
//!   (`--ipfs-gateway`) and streams their answer back. `?format=raw` and
//!   `?format=car` pass through too, for clients that check blocks themselves.
//! - **Caching** is optional (`--file-cache SIZE`): recently read and added
//!   files, evicted with SIEVE, to spare the gateways.
//! - **Pinning** asks the upload endpoints to pin or unpin (`/api/v0/pin/*`).

use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper_rustls::HttpsConnector;
use hyper_util::client::legacy::{Client, connect::HttpConnector};
use hyper_util::rt::TokioExecutor;
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// How an error starts when every gateway said the file does not exist.
pub const NOT_FOUND: &str = "not found on IPFS";

/// Public IPFS HTTP gateways (path gateways; redirects to subdomains are followed).
pub const DEFAULT_GATEWAYS: &[&str] = &["https://ipfs.io", "https://dweb.link"];

#[derive(Debug, Clone)]
pub struct Config {
    /// IPFS RPC endpoints to upload files to (`http(s)://host:port`, Kubo's API).
    pub uploads: Vec<String>,
    /// `Authorization` header for them (e.g. a pinning service's `Bearer` token).
    pub upload_auth: Option<String>,
    /// IPFS HTTP gateways to read files from.
    pub gateways: Vec<String>,
    /// The optional file cache's size limit in bytes; 0: no cache.
    pub cache: u64,
    /// The largest file the node proxies.
    pub max_file: u64,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            uploads: vec![],
            upload_auth: None,
            gateways: DEFAULT_GATEWAYS.iter().map(|s| s.to_string()).collect(),
            cache: 0,
            max_file: 64 << 20,
        }
    }
}

type Http = Client<HttpsConnector<HttpConnector>, Full<Bytes>>;

pub struct Ipfs {
    http: Http,
    pub cfg: Config,
    pub cache: Option<Cache>,
    /// the last upload failure, for `info`
    pub upload_error: Mutex<Option<String>>,
}

/// A file being read: from the cache, or streaming from a gateway.
pub enum Body {
    Cached(Vec<u8>),
    Remote(Incoming),
}

pub struct Found {
    /// the normalized path, `/ipfs/CID[/path]`
    pub path: String,
    pub body: Body,
    /// the gateway's Content-Type (for raw blocks and CARs; files are typed here)
    pub content_type: Option<String>,
    pub len: Option<u64>,
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl Ipfs {
    /// `dir`: where the optional file cache lives (`file-cache.db`); None keeps
    /// it in memory.
    pub fn new(cfg: Config, dir: Option<&Path>) -> Result<Ipfs, String> {
        for u in cfg.uploads.iter().chain(&cfg.gateways) {
            if !(u.starts_with("http://") || u.starts_with("https://")) {
                return Err(format!(
                    "'{u}': an IPFS endpoint is an http:// or https:// URL"
                ));
            }
        }
        let cache = match (cfg.cache, dir) {
            (0, _) => None,
            (limit, Some(d)) => {
                std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
                Some(Cache::open(Some(&d.join("file-cache.db")), limit)?)
            }
            (limit, None) => Some(Cache::open(None, limit)?),
        };
        let tls = hyper_rustls::HttpsConnectorBuilder::new()
            .with_provider_and_webpki_roots(Arc::new(rustls::crypto::ring::default_provider()))
            .map_err(err)?
            .https_or_http()
            .enable_http1()
            .build();
        let http = Client::builder(TokioExecutor::new())
            .pool_idle_timeout(Duration::from_secs(30))
            .build(tls);
        Ok(Ipfs {
            http,
            cfg,
            cache,
            upload_error: Mutex::default(),
        })
    }

    // ---- adding ------------------------------------------------------------------

    /// Upload a file to every upload endpoint; its CID, as IPFS made it.
    pub async fn add(&self, data: Vec<u8>, pin: bool) -> Result<String, String> {
        if self.cfg.uploads.is_empty() {
            return Err(
                "no IPFS to upload to: start the node with --ipfs-upload URL \
                        (a Kubo RPC API, or a pinning service with that API)"
                    .into(),
            );
        }
        let data = Bytes::from(data);
        let mut cid: Option<String> = None;
        let mut errors = vec![];
        for api in &self.cfg.uploads {
            match self.rpc_add(api, &data, pin).await {
                Ok(got) => {
                    tracing::info!(cid = %got, to = %api, bytes = data.len(), "uploaded to IPFS");
                    match &cid {
                        Some(c) if *c != got => tracing::warn!(
                            first = %c, other = %got, at = %api,
                            "upload endpoints made different CIDs of the same file"
                        ),
                        Some(_) => {}
                        None => cid = Some(got),
                    }
                }
                Err(e) => errors.push(format!("{api}: {e}")),
            }
        }
        *self.upload_error.lock() = (!errors.is_empty()).then(|| errors.join("; "));
        let cid = cid.ok_or_else(|| format!("upload to IPFS failed: {}", errors.join("; ")))?;
        if let Some(c) = &self.cache {
            c.put(&format!("/ipfs/{cid}"), &data);
        }
        Ok(cid)
    }

    /// `POST /api/v0/add` (Kubo's RPC API, also offered by pinning services).
    async fn rpc_add(&self, api: &str, data: &[u8], pin: bool) -> Result<String, String> {
        let boundary = format!("sametra{:016x}", rand_u64());
        let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"file\"\r\nContent-Type: application/octet-stream\r\n\r\n").into_bytes();
        body.extend_from_slice(data);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let out = self
            .rpc(
                api,
                &format!("add?cid-version=1&pin={pin}&quieter=true"),
                Some((format!("multipart/form-data; boundary={boundary}"), body)),
            )
            .await?;
        // newline-delimited JSON; the last object with a Hash is the file
        String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter_map(|v| v["Hash"].as_str().map(String::from))
            .next_back()
            .ok_or_else(|| "no CID in the reply".to_string())
    }

    /// `POST {api}/api/v0/{call}`; the reply's body.
    async fn rpc(
        &self,
        api: &str,
        call: &str,
        body: Option<(String, Vec<u8>)>,
    ) -> Result<Bytes, String> {
        let url = format!("{}/api/v0/{call}", api.trim_end_matches('/'));
        let mut req = hyper::Request::post(&url);
        if let Some(a) = &self.cfg.upload_auth {
            req = req.header("Authorization", a);
        }
        let req = match body {
            Some((ct, b)) => req
                .header("Content-Type", ct)
                .body(Full::new(Bytes::from(b))),
            None => req.body(Full::new(Bytes::new())),
        }
        .map_err(err)?;
        let resp = tokio::time::timeout(Duration::from_secs(300), self.http.request(req))
            .await
            .map_err(|_| "no answer in time".to_string())?
            .map_err(err)?;
        let status = resp.status();
        let out = resp.into_body().collect().await.map_err(err)?.to_bytes();
        if !status.is_success() {
            let msg = serde_json::from_slice::<serde_json::Value>(&out)
                .ok()
                .and_then(|v| v["Message"].as_str().map(String::from))
                .unwrap_or_else(|| {
                    String::from_utf8_lossy(&out)
                        .trim()
                        .chars()
                        .take(200)
                        .collect()
                });
            return Err(format!("HTTP {status}: {msg}"));
        }
        Ok(out)
    }

    /// Ask the upload endpoints to pin (or unpin) a file; its CID.
    pub async fn pin(&self, path: &str, on: bool) -> Result<String, String> {
        let (cid, full) = crate::files::parse_path(path)?;
        if self.cfg.uploads.is_empty() {
            return Err("no IPFS to pin on: start the node with --ipfs-upload URL".into());
        }
        let call = if on { "pin/add" } else { "pin/rm" };
        let mut errors = vec![];
        for api in &self.cfg.uploads {
            match self
                .rpc(api, &format!("{call}?arg={}", enc_path(&full)), None)
                .await
            {
                Ok(_) => return Ok(cid),
                Err(e) => errors.push(format!("{api}: {e}")),
            }
        }
        Err(errors.join("; "))
    }

    // ---- reading -------------------------------------------------------------------

    /// Open `path` (a CID, `ipfs://…` or `/ipfs/…`): from the cache, else (unless
    /// `local`) from the first gateway that has it. `format`: `raw` or `car` to
    /// pass a gateway's verifiable answer through (never cached).
    pub async fn open(
        &self,
        path: &str,
        local: bool,
        format: Option<&str>,
    ) -> Result<Found, String> {
        let (_, full) = crate::files::parse_path(path)?;
        if format.is_none()
            && let Some(data) = self.cache.as_ref().and_then(|c| c.get(&full))
        {
            return Ok(Found {
                path: full,
                len: Some(data.len() as u64),
                body: Body::Cached(data),
                content_type: None,
            });
        }
        if local {
            return Err("not in this node's cache".into());
        }
        let mut errors = vec![];
        let mut missing = 0;
        for gw in &self.cfg.gateways {
            match self.ask_gateway(gw, &full, format).await {
                Ok(f) => return Ok(f),
                Err(e) => {
                    missing += usize::from(e.starts_with("HTTP 404"));
                    errors.push(format!("{gw}: {e}"));
                }
            }
        }
        Err(if errors.is_empty() {
            "no IPFS gateway to read from (--ipfs-gateway)".into()
        } else if missing == errors.len() {
            format!("{NOT_FOUND}: {}", errors.join("; "))
        } else {
            format!("IPFS gateways did not answer: {}", errors.join("; "))
        })
    }

    async fn ask_gateway(
        &self,
        gw: &str,
        full: &str,
        format: Option<&str>,
    ) -> Result<Found, String> {
        let q = format.map(|f| format!("?format={f}")).unwrap_or_default();
        let mut url = format!("{}{}{q}", gw.trim_end_matches('/'), enc_path(full));
        // gateways may redirect (to a subdomain gateway, say): follow a few hops
        let mut hops = 0;
        let resp = loop {
            let req = hyper::Request::get(&url)
                .body(Full::new(Bytes::new()))
                .map_err(err)?;
            let resp = tokio::time::timeout(Duration::from_secs(60), self.http.request(req))
                .await
                .map_err(|_| "no answer in time".to_string())?
                .map_err(err)?;
            let location = resp
                .headers()
                .get(hyper::header::LOCATION)
                .and_then(|l| l.to_str().ok())
                .map(String::from);
            match location {
                Some(to) if resp.status().is_redirection() && hops < 3 => {
                    hops += 1;
                    url = if to.starts_with("http://") || to.starts_with("https://") {
                        to
                    } else {
                        // relative: on the same host
                        let host_end = url
                            .find("://")
                            .and_then(|i| url[i + 3..].find('/').map(|j| i + 3 + j))
                            .unwrap_or(url.len());
                        format!("{}{to}", url.get(..host_end).unwrap_or(""))
                    };
                }
                _ => break resp,
            }
        };
        if !resp.status().is_success() {
            return Err(format!("HTTP {}", resp.status()));
        }
        let header = |h: hyper::header::HeaderName| {
            resp.headers()
                .get(h)
                .and_then(|v| v.to_str().ok())
                .map(String::from)
        };
        let len = header(hyper::header::CONTENT_LENGTH).and_then(|l| l.parse::<u64>().ok());
        if len.is_some_and(|l| l > self.cfg.max_file) {
            return Err(format!(
                "larger than this node proxies ({} MiB)",
                self.cfg.max_file >> 20
            ));
        }
        let content_type = header(hyper::header::CONTENT_TYPE);
        Ok(Found {
            path: full.to_string(),
            body: Body::Remote(resp.into_body()),
            content_type,
            len,
        })
    }

    /// At most `max` bytes of a file (true if cut short). A file read whole goes
    /// into the cache, if there is one.
    pub async fn cat(
        &self,
        path: &str,
        max: usize,
        local: bool,
    ) -> Result<(Vec<u8>, bool), String> {
        let f = self.open(path, local, None).await?;
        let mut body = match f.body {
            Body::Cached(mut d) => {
                let cut = d.len() > max;
                d.truncate(max);
                return Ok((d, cut));
            }
            Body::Remote(b) => b,
        };
        let mut out = vec![];
        let mut cut = false;
        while let Some(frame) = tokio::time::timeout(Duration::from_secs(60), body.frame())
            .await
            .map_err(|_| "the gateway stalled".to_string())?
        {
            if let Some(d) = frame.map_err(err)?.data_ref() {
                out.extend_from_slice(d);
                if out.len() > max {
                    out.truncate(max);
                    cut = true;
                    break;
                }
            }
        }
        if !cut && let Some(c) = &self.cache {
            c.put(&f.path, &out);
        }
        Ok((out, cut))
    }
}

/// Percent-encode a path's segments (keeping the slashes).
fn enc_path(p: &str) -> String {
    p.split('/')
        .map(|s| {
            s.bytes()
                .map(|b| {
                    if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                        (b as char).to_string()
                    } else {
                        format!("%{b:02X}")
                    }
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn rand_u64() -> u64 {
    let mut b = [0u8; 8];
    let _ = getrandom::getrandom(&mut b);
    u64::from_le_bytes(b)
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The optional file cache: whole files by path, in SQLite, under a size limit.
/// It evicts with SIEVE: a read only marks a file as visited (no write after
/// the first), and a hand sweeping from the oldest file spares visited ones once
/// (clearing the mark) and evicts the first unvisited one.
pub struct Cache {
    db: Mutex<Connection>,
    pub limit: u64,
}

impl Cache {
    pub fn open(path: Option<&Path>, limit: u64) -> Result<Cache, String> {
        let db = match path {
            Some(p) => Connection::open(p),
            None => Connection::open_in_memory(),
        }
        .map_err(err)?;
        // `seq` orders files by arrival; `hand` is where the sweep stopped
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS sieve (seq INTEGER PRIMARY KEY AUTOINCREMENT,
               path TEXT NOT NULL UNIQUE, data BLOB NOT NULL, size INTEGER NOT NULL,
               visited INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS hand (one INTEGER PRIMARY KEY CHECK (one = 1), seq INTEGER NOT NULL);
             INSERT OR IGNORE INTO hand (one, seq) VALUES (1, 0);",
        )
        .map_err(err)?;
        Ok(Cache {
            db: Mutex::new(db),
            limit,
        })
    }

    /// A cached file, marked as visited.
    pub fn get(&self, path: &str) -> Option<Vec<u8>> {
        let db = self.db.lock();
        let row: Option<(Vec<u8>, bool)> = db
            .query_row(
                "SELECT data, visited FROM sieve WHERE path = ?1",
                [path],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        let (data, visited) = row?;
        if !visited {
            let _ = db.execute("UPDATE sieve SET visited = 1 WHERE path = ?1", [path]);
        }
        Some(data)
    }

    /// Keep a file, making room. Files over a quarter of the limit are not kept.
    pub fn put(&self, path: &str, data: &[u8]) {
        let size = data.len() as u64;
        if size > self.limit / 4 {
            return;
        }
        let db = self.db.lock();
        let r = db.execute(
            "INSERT OR REPLACE INTO sieve (path, data, size, visited) VALUES (?1, ?2, ?3, 0)",
            params![path, data, size as i64],
        );
        if let Err(e) = r {
            tracing::debug!(%path, error = %e, "could not cache a file");
            return;
        }
        let total = |db: &Connection| -> u64 {
            db.query_row("SELECT COALESCE(SUM(size), 0) FROM sieve", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_or(0) as u64
        };
        while total(&db) > self.limit {
            if !Self::evict_one(&db, path) {
                break;
            }
        }
    }

    /// One SIEVE step until a file goes: false if nothing can.
    fn evict_one(db: &Connection, keep: &str) -> bool {
        // at most two sweeps: the first may only clear marks
        let n: i64 = db
            .query_row("SELECT COUNT(*) FROM sieve", [], |r| r.get(0))
            .unwrap_or(0);
        let mut hand: i64 = db
            .query_row("SELECT seq FROM hand", [], |r| r.get(0))
            .unwrap_or(0);
        for _ in 0..(2 * n + 2) {
            let next: Option<(i64, String, bool)> = db
                .query_row(
                    "SELECT seq, path, visited FROM sieve WHERE seq >= ?1 ORDER BY seq LIMIT 1",
                    [hand],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .ok()
                .flatten();
            let Some((seq, path, visited)) = next else {
                hand = 0; // wrap around to the oldest
                continue;
            };
            hand = seq + 1;
            if path == keep {
                continue;
            }
            if visited {
                let _ = db.execute("UPDATE sieve SET visited = 0 WHERE seq = ?1", [seq]);
                continue;
            }
            let _ = db.execute("DELETE FROM sieve WHERE seq = ?1", [seq]);
            let _ = db.execute("UPDATE hand SET seq = ?1", [hand]);
            return true;
        }
        let _ = db.execute("UPDATE hand SET seq = ?1", [hand]);
        false
    }

    /// (bytes, files) held.
    pub fn usage(&self) -> (u64, u32) {
        self.db
            .lock()
            .query_row(
                "SELECT COALESCE(SUM(size), 0), COUNT(*) FROM sieve",
                [],
                |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u32)),
            )
            .unwrap_or((0, 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_and_paths() {
        assert!(
            Ipfs::new(
                Config {
                    uploads: vec!["ftp://x".into()],
                    ..Default::default()
                },
                None
            )
            .is_err()
        );
        let i = Ipfs::new(Config::default(), None).unwrap();
        assert!(i.cache.is_none(), "no cache unless asked for");
        assert_eq!(enc_path("/ipfs/bafy/a b/c"), "/ipfs/bafy/a%20b/c");
    }

    #[test]
    fn the_cache_evicts_with_sieve() {
        let c = Cache::open(None, 400).unwrap();
        c.put("/ipfs/a", &[1; 100]);
        c.put("/ipfs/b", &[2; 100]);
        c.put("/ipfs/big", &[0; 101]); // over a quarter of the limit: not kept
        assert!(c.get("/ipfs/big").is_none());
        c.put("/ipfs/c", &[3; 100]);
        c.put("/ipfs/d", &[4; 100]);
        assert_eq!(c.usage(), (400, 4));
        // a was read since it arrived: it is spared once; b, the oldest unread, goes
        assert!(c.get("/ipfs/a").is_some());
        c.put("/ipfs/e", &[5; 100]);
        assert!(c.get("/ipfs/b").is_none(), "the oldest unvisited went");
        assert!(c.get("/ipfs/a").is_some(), "the visited one was spared");
        assert_eq!(c.get("/ipfs/e").unwrap(), vec![5; 100]);
        assert_eq!(c.usage(), (400, 4));
        // the hand moves on: c is next (unvisited), not a again
        c.put("/ipfs/f", &[6; 100]);
        assert!(c.get("/ipfs/c").is_none());
        assert!(c.get("/ipfs/a").is_some());
    }
}
