//! Files on IPFS, without running an IPFS node.
//!
//! The node does what it needs itself and leaves the rest to IPFS:
//!
//! - **Adding** a file computes its CID here, exactly as `ipfs add --cid-version=1`
//!   would (see `blocks`), and keeps its blocks in the node's file cache. The file
//!   is announced as a NIP-94 file metadata event (kind 1063) signed with the
//!   node's identity, and works at once: this node serves it, and other Sametra
//!   nodes fetch it from here.
//! - **Uploading** hands the file to IPFS: to any IPFS RPC endpoint the operator
//!   names (`--ipfs-upload`: their own Kubo, or a pinning service that speaks the
//!   same API). Until one has taken it, the file is kept here whatever the cache
//!   pressure; afterwards it is cached like any other, and IPFS keeps it alive.
//! - **Fetching** a file this node lacks asks, in order: Sametra nodes that hold
//!   it (found in the DHT, sent over our own libp2p connections), then public IPFS
//!   gateways (`--ipfs-gateway`), as CAR files. Every block is checked against its
//!   CID, so neither has to be trusted.
//! - **Serving**: `/ipfs/CID[/path]` on the node's HTTP port is a trustless
//!   gateway: the file (sandboxed), its raw blocks (`?format=raw`) or all of them
//!   as a CAR (`?format=car`).

use crate::blocks::{self, Cached, CarReader, Files, Hold, Reader};
use crate::node::Node;
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper_rustls::HttpsConnector;
use hyper_util::client::legacy::{Client, connect::HttpConnector};
use hyper_util::rt::TokioExecutor;
use ipld_core::cid::Cid;
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Public gateways that answer with verifiable data (CAR, raw blocks).
pub const DEFAULT_GATEWAYS: &[&str] = &[
    "https://trustless-gateway.link",
    "https://ipfs.io",
    "https://dweb.link",
];
/// Seconds to wait before each attempt at fetching a file a post links to.
const LINKED_RETRIES: &[u64] = &[0, 3, 10, 30, 90];

pub const DEFAULT_CACHE: u64 = 4 << 30;

#[derive(Debug, Clone)]
pub struct Config {
    /// IPFS RPC endpoints to upload files to (`http(s)://host:port`, Kubo's API).
    pub uploads: Vec<String>,
    /// `Authorization` header for them (e.g. a pinning service's `Bearer` token).
    pub upload_auth: Option<String>,
    /// Trustless gateways to fetch files from.
    pub gateways: Vec<String>,
    /// The file cache's size limit, in bytes.
    pub cache: u64,
    /// Fetch at most this many bytes when keeping a file a post links to.
    pub max_file: u64,
    /// Fetch from the network for anyone asking /ipfs/ over HTTP, not only the
    /// node's operator (others get what this node already has).
    pub open_gateway: bool,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            uploads: vec![],
            upload_auth: None,
            gateways: DEFAULT_GATEWAYS.iter().map(|s| s.to_string()).collect(),
            cache: DEFAULT_CACHE,
            max_file: 32 << 20,
            open_gateway: false,
        }
    }
}

type Http = Client<HttpsConnector<HttpConnector>, Full<Bytes>>;

pub struct Ipfs {
    http: Http,
    pub cfg: Config,
    pub files: Arc<Files>,
    /// files being fetched (one fetch per CID at a time)
    fetching: Mutex<HashSet<String>>,
    fetch_slots: tokio::sync::Semaphore,
    /// wakes the uploader
    wake: tokio::sync::Notify,
    /// the last upload failure, for `info`
    pub upload_error: Mutex<Option<String>>,
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// `CID`, `ipfs://CID[/path]` or `/ipfs/CID[/path]` → (root, path segments).
pub fn split(path: &str) -> Result<(Cid, Vec<String>), String> {
    let (cid, full) = crate::files::parse_path(path)?;
    let root = Cid::try_from(cid.as_str()).map_err(|e| format!("'{cid}': {e}"))?;
    let rest = full
        .strip_prefix(&format!("/ipfs/{cid}"))
        .unwrap_or("")
        .split('/')
        .filter(|s| !s.is_empty())
        .map(dec)
        .collect();
    Ok((root, rest))
}

impl Ipfs {
    /// `dir`: where the file cache lives (`files.db`); None keeps it in memory.
    pub fn new(cfg: Config, dir: Option<&Path>) -> Result<Ipfs, String> {
        for u in cfg.uploads.iter().chain(&cfg.gateways) {
            if !(u.starts_with("http://") || u.starts_with("https://")) {
                return Err(format!(
                    "'{u}': an IPFS endpoint is an http:// or https:// URL"
                ));
            }
        }
        let files = match dir {
            Some(d) => {
                std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
                Files::open(Some(&d.join("files.db")), cfg.cache)?
            }
            None => Files::open(None, cfg.cache)?,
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
            files: Arc::new(files),
            fetching: Mutex::default(),
            fetch_slots: tokio::sync::Semaphore::new(4),
            wake: tokio::sync::Notify::new(),
            upload_error: Mutex::default(),
        })
    }

    // ---- adding and uploading ---------------------------------------------------

    /// Add a file: its CID, with the file kept here (for good if `pin`, else until
    /// an IPFS service has taken it) and queued for upload.
    pub fn add(&self, data: &[u8], pin: bool) -> Result<Cid, String> {
        let (root, blocks) = blocks::chunk(data);
        let hold = if pin { Hold::Pinned } else { Hold::Waiting };
        self.files.put(&root, data.len() as u64, &blocks, hold)?;
        self.wake.notify_one();
        Ok(root)
    }

    /// Hand files waiting here to the upload endpoints, now and whenever one is
    /// added; retries every few minutes.
    pub fn spawn_uploader(self: &Arc<Self>) {
        if self.cfg.uploads.is_empty() {
            return;
        }
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                let mut failed = false;
                for cid in me.files.waiting() {
                    if let Err(e) = me.upload(&cid).await {
                        tracing::warn!(%cid, error = %e, "upload to IPFS failed; will retry");
                        *me.upload_error.lock() = Some(e);
                        failed = true;
                    }
                }
                if !failed {
                    *me.upload_error.lock() = None;
                }
                let _ = tokio::time::timeout(
                    Duration::from_secs(if failed { 120 } else { 600 }),
                    me.wake.notified(),
                )
                .await;
            }
        });
    }

    /// Upload one file to every endpoint; it counts as taken once any of them
    /// answers with the same CID.
    async fn upload(&self, cid: &Cid) -> Result<(), String> {
        let (data, _) = Reader::new(self.files.clone(), *cid).read_to(usize::MAX)?;
        let mut errors = vec![];
        let mut taken = false;
        for api in &self.cfg.uploads {
            match self.rpc_add(api, &data).await {
                Ok(got) if got == cid.to_string() => {
                    tracing::info!(%cid, to = %api, "uploaded to IPFS");
                    taken = true;
                }
                Ok(got) => errors.push(format!(
                    "{api} made it {got}, not {cid}: it does not add files the way `ipfs add --cid-version=1` does"
                )),
                Err(e) => errors.push(format!("{api}: {e}")),
            }
        }
        if taken {
            self.files.set_uploaded(cid);
            return Ok(());
        }
        Err(errors.join("; "))
    }

    /// `POST /api/v0/add` (Kubo's RPC API, also offered by pinning services).
    async fn rpc_add(&self, api: &str, data: &[u8]) -> Result<String, String> {
        let boundary = format!("sametra{:016x}", rand_u64());
        let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"file\"\r\nContent-Type: application/octet-stream\r\n\r\n").into_bytes();
        body.extend_from_slice(data);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let url = format!(
            "{}/api/v0/add?cid-version=1&raw-leaves=true&chunker=size-262144&hash=sha2-256&pin=true&quieter=true",
            api.trim_end_matches('/')
        );
        let mut req = hyper::Request::post(&url).header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        );
        if let Some(a) = &self.cfg.upload_auth {
            req = req.header("Authorization", a);
        }
        let req = req.body(Full::new(Bytes::from(body))).map_err(err)?;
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
        // newline-delimited JSON; the last object with a Hash is the file
        String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter_map(|v| v["Hash"].as_str().map(String::from))
            .next_back()
            .ok_or_else(|| "no CID in the reply".to_string())
    }

    // ---- finding files -----------------------------------------------------------

    /// What `path` names, here: the file's CID once it is in the cache. Unless
    /// `local`, fetches what is missing from peers and gateways first.
    pub async fn locate(&self, node: &Arc<Node>, path: &str, local: bool) -> Result<Cid, String> {
        let (root, rest) = split(path)?;
        let key = if rest.is_empty() {
            root.to_string()
        } else {
            format!("{root}/{}", rest.join("/"))
        };
        let known = if rest.is_empty() {
            self.files.has(&root).then_some(root)
        } else {
            self.files.lookup(&key)
        };
        if let Some(c) = known {
            self.files.touch(&c);
            return Ok(c);
        }
        if local {
            return Err("not on this node".into());
        }
        if !self.fetching.lock().insert(key.clone()) {
            // someone else is fetching it: wait for them
            for _ in 0..1200 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if !self.fetching.lock().contains(&key) {
                    break;
                }
            }
            return Box::pin(self.locate(node, path, true)).await;
        }
        let out = self
            .fetch(node, root, &rest, self.cfg.max_file.max(16 << 20))
            .await;
        self.fetching.lock().remove(&key);
        let (target, size, found) = out?;
        let need: HashSet<Cid> = blocks::file_blocks(&found, target)?.0.into_iter().collect();
        let blocks: Vec<(Cid, Vec<u8>)> = found
            .into_iter()
            .filter(|(c, _)| need.contains(c))
            .collect();
        self.files.put(&target, size, &blocks, Hold::Cached)?;
        if !rest.is_empty() {
            self.files.alias(&key, &target);
        }
        node.announce_anchors();
        Ok(target)
    }

    /// Fetch a file: from Sametra peers that hold it, else from gateways.
    async fn fetch(
        &self,
        node: &Arc<Node>,
        root: Cid,
        rest: &[String],
        max: u64,
    ) -> Result<(Cid, u64, HashMap<Cid, Vec<u8>>), String> {
        let _slot = self.fetch_slots.acquire().await.map_err(err)?;
        if rest.is_empty()
            && let Some(found) = self.ask_peers(node, root, max).await
            && let Ok((_, size)) = blocks::file_blocks(&found, root)
        {
            return Ok((root, size, found));
        }
        let mut errors = vec![];
        for gw in &self.cfg.gateways {
            match self.ask_gateway(gw, root, rest, max).await {
                Ok(found) => {
                    let segs: Vec<&str> = rest.iter().map(String::as_str).collect();
                    match blocks::resolve_path(&found, root, &segs)
                        .and_then(|t| blocks::file_blocks(&found, t).map(|(_, size)| (t, size)))
                    {
                        Ok((target, size)) => return Ok((target, size, found)),
                        Err(e) => errors.push(format!("{gw}: {e}")),
                    }
                }
                Err(e) => errors.push(format!("{gw}: {e}")),
            }
        }
        Err(if errors.is_empty() {
            "no peer or gateway has it".into()
        } else {
            format!("not found: {}", errors.join("; "))
        })
    }

    /// Ask Sametra nodes for the file's blocks.
    async fn ask_peers(
        &self,
        node: &Arc<Node>,
        root: Cid,
        max: u64,
    ) -> Option<HashMap<Cid, Vec<u8>>> {
        let p2p = node.p2p.get()?.clone();
        // those that announced it, then those we are connected to
        let mut peers = p2p.find_providers(crate::p2p::file_key(&root)).await;
        for (p, _) in p2p.peers() {
            if !peers.contains(&p) {
                peers.push(p);
            }
        }
        peers.truncate(8);
        'peer: for peer in peers {
            let mut found: HashMap<Cid, Vec<u8>> = HashMap::new();
            let mut total = 0u64;
            let mut skip = 0u32;
            loop {
                let req = crate::pb::PeerRequest {
                    file: root.to_bytes(),
                    skip,
                    ..Default::default()
                };
                let resp = match tokio::time::timeout(
                    Duration::from_secs(60),
                    p2p.request(peer, req),
                )
                .await
                {
                    Ok(Ok(r)) => r,
                    Ok(Err(e)) => {
                        tracing::debug!(%root, %peer, error = %e, "a peer did not send the file");
                        continue 'peer;
                    }
                    Err(_) => continue 'peer,
                };
                if !resp.error.is_empty() || resp.blocks.is_empty() {
                    tracing::debug!(%root, %peer, error = %resp.error, "a peer does not have the file");
                    continue 'peer;
                }
                for b in resp.blocks {
                    let Ok(cid) = Cid::try_from(b.cid.as_slice()) else {
                        continue 'peer;
                    };
                    if !blocks::verify(&cid, &b.data) {
                        tracing::debug!(%peer, %cid, "a peer sent a block that does not match its CID");
                        continue 'peer;
                    }
                    total += b.data.len() as u64;
                    skip += 1;
                    found.insert(cid, b.data);
                }
                if total > max + (1 << 20) {
                    continue 'peer;
                }
                if !resp.more {
                    tracing::debug!(%root, %peer, bytes = total, "fetched a file from a peer");
                    return Some(found);
                }
            }
        }
        None
    }

    /// `GET {gateway}/ipfs/CID[/path]?format=car` (the trustless gateway API).
    async fn ask_gateway(
        &self,
        gw: &str,
        root: Cid,
        rest: &[String],
        max: u64,
    ) -> Result<HashMap<Cid, Vec<u8>>, String> {
        let path: String = rest.iter().map(|s| format!("/{}", enc(s))).collect();
        let url = format!(
            "{}/ipfs/{root}{path}?format=car&dag-scope=entity",
            gw.trim_end_matches('/')
        );
        // gateways may redirect (to a subdomain gateway, say): follow a few hops
        let mut url = url;
        let mut hops = 0;
        let resp = loop {
            let req = hyper::Request::get(&url)
                .header("Accept", "application/vnd.ipld.car; version=1")
                .body(Full::new(Bytes::new()))
                .map_err(err)?;
            let resp = tokio::time::timeout(Duration::from_secs(30), self.http.request(req))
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
        let mut body = resp.into_body();
        let mut car = CarReader::default();
        let mut found = HashMap::new();
        let mut total = 0u64;
        let read = async {
            while let Some(frame) = body.frame().await {
                let frame = frame.map_err(err)?;
                if let Some(d) = frame.data_ref() {
                    total += d.len() as u64;
                    if total > max + (1 << 20) {
                        return Err(format!("larger than {max} bytes"));
                    }
                    found.extend(car.push(d)?);
                }
            }
            Ok::<_, String>(())
        };
        tokio::time::timeout(Duration::from_secs(300), read)
            .await
            .map_err(|_| "too slow".to_string())??;
        tracing::debug!(%root, gateway = gw, bytes = total, "fetched a file from a gateway");
        Ok(found)
    }

    // ---- reading -------------------------------------------------------------------

    /// A file in the cache, a piece at a time.
    pub fn reader(&self, cid: Cid) -> Reader<Arc<Files>> {
        Reader::new(self.files.clone(), cid)
    }

    /// At most `max` bytes of a file (true if cut short).
    pub async fn cat(
        &self,
        node: &Arc<Node>,
        path: &str,
        max: usize,
        local: bool,
    ) -> Result<(Cid, Vec<u8>, bool), String> {
        let cid = self.locate(node, path, local).await?;
        let (data, cut) = Reader::new(Cached(&self.files), cid).read_to(max)?;
        Ok((cid, data, cut))
    }

    /// Keep a file for good (fetching it if needed), or let it go when room is needed.
    pub async fn pin(&self, node: &Arc<Node>, path: &str, on: bool) -> Result<Cid, String> {
        let cid = self.locate(node, path, !on).await?;
        let hold = match (on, self.files.hold(&cid)) {
            (true, _) => Hold::Pinned,
            // unpinned and not yet taken by IPFS: still wait for that
            (false, _) if !self.files.uploaded(&cid) && !self.cfg.uploads.is_empty() => {
                Hold::Waiting
            }
            (false, _) => Hold::Cached,
        };
        self.files.set_hold(&cid, hold);
        self.wake.notify_one();
        Ok(cid)
    }

    pub fn is_pinned(&self, cid: &Cid) -> bool {
        self.files.hold(cid) == Some(Hold::Pinned)
    }

    /// Fetch a file a post links to, so this node serves it too (cached: it goes
    /// when room is needed). Skips files over `max_file`.
    pub async fn cache(&self, node: &Arc<Node>, cid: String) {
        let Ok((root, _)) = split(&cid) else {
            return;
        };
        // A post spreads faster than its file: nodes a hop or more from the author
        // ask before their neighbours have a copy. Try again a little later, then
        // later still; by then the nodes in between hold it.
        let mut last = String::new();
        for wait in LINKED_RETRIES {
            tokio::time::sleep(Duration::from_secs(*wait)).await;
            if self.files.has(&root) {
                return;
            }
            match self.fetch(node, root, &[], self.cfg.max_file).await {
                Ok(got) => return self.keep_linked(node, &cid, got),
                Err(e) => last = e,
            }
        }
        tracing::debug!(%cid, error = %last, "could not fetch a linked file");
    }

    fn keep_linked(&self, node: &Arc<Node>, cid: &str, got: (Cid, u64, HashMap<Cid, Vec<u8>>)) {
        let (target, size, found) = got;
        let blocks: Vec<_> = found.into_iter().collect();
        match self.files.put(&target, size, &blocks, Hold::Cached) {
            Ok(()) => {
                tracing::debug!(%cid, bytes = size, "kept a file a post links to");
                node.announce_anchors();
            }
            Err(e) => tracing::debug!(%cid, error = %e, "could not keep a linked file"),
        }
    }

    /// A peer asks for a file's blocks: up to about 24 MiB per answer.
    pub fn answer(&self, file: &[u8], skip: u32) -> crate::pb::PeerResponse {
        let Ok(cid) = Cid::try_from(file) else {
            return crate::pb::PeerResponse {
                error: "not a CID".into(),
                ..Default::default()
            };
        };
        let (blocks, more) = self.files.blocks_of(&cid, skip, 24 << 20);
        crate::pb::PeerResponse {
            blocks: blocks
                .into_iter()
                .map(|(cid, data)| crate::pb::FileBlock { cid, data })
                .collect(),
            more,
            ..Default::default()
        }
    }
}

/// Percent-decode a path segment.
fn dec(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = b
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok());
        match (b.get(i), hex.and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (Some(b'%'), Some(x)) => {
                out.push(x);
                i += 3;
            }
            (Some(c), _) => {
                out.push(*c);
                i += 1;
            }
            (None, _) => break,
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Percent-encode a path segment.
fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

fn rand_u64() -> u64 {
    let mut b = [0u8; 8];
    let _ = getrandom::getrandom(&mut b);
    u64::from_le_bytes(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_config() {
        let (root, rest) =
            split("ipfs://bafkreifzjut3te2nhyekklss27nh3k72ysco7y32koao5eei66wof36n5e/a/b%20c")
                .unwrap();
        assert_eq!(
            root.to_string(),
            "bafkreifzjut3te2nhyekklss27nh3k72ysco7y32koao5eei66wof36n5e"
        );
        assert_eq!(rest, vec!["a".to_string(), "b c".to_string()]);
        assert_eq!(enc("b c/d"), "b%20c%2Fd");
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
        assert!(Ipfs::new(Config::default(), None).is_ok());
    }
}
