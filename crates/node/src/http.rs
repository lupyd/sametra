//! One port, three faces: the relay (binary WebSocket frames), the protobuf API, and the
//! web UI (SPA + static docs), plus files at /ipfs/.
//! A tiny hand-rolled HTTP/1.1 reader keeps the binary small (no hyper/axum).
//! With a certificate configured the same port also speaks TLS: connections that
//! open with a TLS ClientHello get HTTPS/WSS, the rest plain HTTP/WS.

use crate::node::{self, Node};
use crate::{api, pb};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

mod web {
    include!(concat!(env!("OUT_DIR"), "/web_files.rs"));
}
const NO_UI: &[u8] = b"<!doctype html><meta charset=utf-8><title>Sametra</title><p>Web UI not built. Run <code>pnpm -C web install && pnpm -C web build</code> then rebuild the node. The API is at <code>/api/&lt;tool&gt;</code>.";
const PROTO: &str = "application/x-protobuf";
const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 1 << 20;
/// `ipfs_add` carries a whole file
const MAX_UPLOAD: usize = 32 << 20;

pub async fn serve(node: Arc<Node>, listener: TcpListener) {
    let sem = Arc::new(tokio::sync::Semaphore::new(1024));
    loop {
        let Ok((sock, peer)) = listener.accept().await else {
            continue;
        };
        let Ok(permit) = sem.clone().try_acquire_owned() else {
            continue;
        }; // shed load
        let _ = sock.set_nodelay(true);
        let node = node.clone();
        tokio::spawn(async move {
            let _p = permit;
            let _ = conn(node, sock, peer).await;
        });
    }
}

struct Req {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
}
impl Req {
    fn header(&self, k: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(h, _)| h.eq_ignore_ascii_case(k))
            .map(|(_, v)| v.as_str())
    }
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

const TIMEOUT: Duration = Duration::from_secs(10);

async fn conn(node: Arc<Node>, sock: TcpStream, peer: SocketAddr) -> std::io::Result<()> {
    #[cfg(feature = "tls")]
    if let Some(acceptor) = node.tls.clone() {
        let timed_out = |_| std::io::Error::from(std::io::ErrorKind::TimedOut);
        if tokio::time::timeout(TIMEOUT, sametra_transport::starts_with_tls(&sock))
            .await
            .map_err(timed_out)??
        {
            let tls = tokio::time::timeout(TIMEOUT, acceptor.accept(sock))
                .await
                .map_err(timed_out)??;
            return handle(node, tls, peer, true).await;
        }
    }
    handle(node, sock, peer, false).await
}

async fn handle<S: AsyncRead + AsyncWrite + Unpin + Send>(
    node: Arc<Node>,
    mut sock: S,
    peer: SocketAddr,
    secure: bool,
) -> std::io::Result<()> {
    let r = route(node, &mut sock, peer, secure).await;
    if r.is_ok() {
        linger(&mut sock).await;
    }
    r
}

/// After the response (whose end shut down our side), read and discard what the
/// client still sends, briefly, until it closes. Closing a socket with unread
/// bytes makes the kernel send a reset, which can destroy the response before
/// the client reads it: an error answered before its body was read, say.
async fn linger<S: AsyncRead + Unpin>(sock: &mut S) {
    let mut chunk = [0u8; 4096];
    let mut left: usize = 8 << 20;
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        while left > 0 {
            match sock.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => left = left.saturating_sub(n),
            }
        }
    })
    .await;
}

async fn route<S: AsyncRead + AsyncWrite + Unpin + Send>(
    node: Arc<Node>,
    mut sock: &mut S,
    peer: SocketAddr,
    secure: bool,
) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(2048);
    let head_end = loop {
        let mut chunk = [0u8; 2048];
        let n = tokio::time::timeout(TIMEOUT, sock.read(&mut chunk))
            .await
            .map_err(|_| std::io::ErrorKind::TimedOut)??;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = find(&buf, b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > MAX_HEAD {
            return respond(&mut sock, 431, "text/plain", b"headers too large").await;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let method = first.next().unwrap_or("").to_string();
    let target = first.next().unwrap_or("/");
    #[cfg_attr(not(feature = "ipfs"), allow(unused_variables))]
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let r = Req {
        method,
        path: path.to_string(),
        headers: lines
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .collect(),
    };

    // --- the relay: binary protobuf frames over WebSocket
    if r.header("upgrade")
        .is_some_and(|u| u.eq_ignore_ascii_case("websocket"))
    {
        let Some(key) = r.header("sec-websocket-key") else {
            return respond(&mut sock, 400, "text/plain", b"missing key").await;
        };
        let accept = tokio_tungstenite::tungstenite::handshake::derive_accept_key(key.as_bytes());
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        sock.write_all(resp.as_bytes()).await?;
        node::serve_ws(node, sock, buf[head_end..].to_vec(), peer.to_string()).await;
        return Ok(());
    }

    // --- files: a proxy to IPFS
    #[cfg(feature = "ipfs")]
    if r.path.starts_with("/ipfs/") {
        return ipfs_gateway(&node, &mut sock, &r, query).await;
    }

    let Some(tool) = r.path.strip_prefix("/api/") else {
        return static_file(&mut sock, &r).await;
    };
    let tool = tool.trim_end_matches('/').to_string();
    if r.method != "POST" {
        return pb_resp(
            &mut sock,
            405,
            &pb::Error {
                message: "use POST with a protobuf body".into(),
            },
        )
        .await;
    }
    // Requiring the protobuf content type also blocks cross-site form posts (CSRF):
    // browsers must preflight it, and we never grant CORS.
    if !r
        .header("content-type")
        .is_some_and(|c| c.starts_with(PROTO))
    {
        return pb_resp(
            &mut sock,
            415,
            &pb::Error {
                message: format!("Content-Type must be {PROTO}"),
            },
        )
        .await;
    }
    let clen: usize = r
        .header("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let max = if tool == "ipfs_add" {
        MAX_UPLOAD
    } else {
        MAX_BODY
    };
    if clen > max {
        return respond(&mut sock, 413, "text/plain", b"body too large").await;
    }
    let mut body = buf[head_end..].to_vec();
    while body.len() < clen {
        let mut chunk = vec![0u8; (clen - body.len()).min(64 * 1024)];
        let n = tokio::time::timeout(TIMEOUT, sock.read(&mut chunk))
            .await
            .map_err(|_| std::io::ErrorKind::TimedOut)??;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(clen);

    // Someone using this node with their own key, which their browser holds:
    // `Sametra-As: KEY` makes reads answer for them, and with `Sametra-Draft: 1`
    // a write tool returns what to sign instead of signing with the node's key.
    let actor = match r.header("sametra-as") {
        None => None,
        Some(v) => match crate::event::parse_pubkey(v) {
            Some(pk) => Some(pk),
            None => {
                let message = "Sametra-As must be a public key (hex or npub)".into();
                return pb_resp(&mut sock, 400, &pb::Error { message }).await;
            }
        },
    };
    let draft = actor.is_some() && r.header("sametra-draft").is_some_and(|v| v.trim() == "1");
    if (tool == "publish" || draft) && !ip_budget(peer.ip()) {
        let message = "rate-limited: too many writes from this address; slow down".into();
        return pb_resp(&mut sock, 429, &pb::Error { message }).await;
    }
    // open to everyone: drafts (nothing is signed here), and someone's own
    // notifications and requests (public data, read state kept by them)
    let open = actor.is_some()
        && ((draft && DRAFTABLE.contains(&tool.as_str())) || VIEWER_READS.contains(&tool.as_str()));
    if api::is_write(&tool)
        && !open
        && let Err(e) = authorize(&node, &r, &peer, secure)
    {
        tracing::info!(%tool, %peer, reason = e, "write tool refused");
        return pb_resp(&mut sock, 403, &pb::Error { message: e.into() }).await;
    }
    let started = std::time::Instant::now();
    let out = match actor {
        None => api::dispatch(&node, &tool, &body).await,
        Some(pk) => {
            let a = crate::node::Actor::new(pk, draft);
            let out = a.scope(api::dispatch(&node, &tool, &body)).await;
            if draft {
                out.map(|r| {
                    r.map(|response| {
                        pb::encode(&pb::Drafted {
                            bodies: std::mem::take(&mut *a.drafted.lock()),
                            response,
                        })
                    })
                })
            } else {
                out
            }
        }
    };
    let ms = started.elapsed().as_millis() as u64;
    match out {
        Some(Ok(bytes)) => {
            tracing::debug!(%tool, ms, bytes = bytes.len(), "api");
            respond(&mut sock, 200, PROTO, &bytes).await
        }
        Some(Err(e)) => {
            tracing::debug!(%tool, ms, error = %e, "api error");
            pb_resp(&mut sock, 400, &pb::Error { message: e }).await
        }
        None => {
            pb_resp(
                &mut sock,
                404,
                &pb::Error {
                    message: format!("unknown tool '{tool}'"),
                },
            )
            .await
        }
    }
}

/// Write tools that only make signed events: for a key the node doesn't hold,
/// they return the bodies to sign (drafts).
const DRAFTABLE: &[&str] = &[
    "post",
    "rate",
    "set_profile",
    "set_capability",
    "request",
    "respond",
];
/// Personal reads, built from public data: anyone may ask them for their key.
const VIEWER_READS: &[&str] = &["notifications", "inbox"];
/// Publishes and drafts one address may make per minute.
const WRITES_PER_IP_MINUTE: u32 = 300;

/// Whether this address may make one more publish or draft this minute.
fn ip_budget(ip: std::net::IpAddr) -> bool {
    static BUDGET: std::sync::LazyLock<
        parking_lot::Mutex<std::collections::HashMap<std::net::IpAddr, (u64, u32)>>,
    > = std::sync::LazyLock::new(Default::default);
    let minute = crate::event::now() / 60;
    let mut b = BUDGET.lock();
    if b.len() > 100_000 {
        b.retain(|_, (m, _)| *m == minute);
    }
    let slot = b.entry(ip).or_insert((minute, 0));
    if slot.0 != minute {
        *slot = (minute, 0);
    }
    slot.1 += 1;
    slot.1 <= WRITES_PER_IP_MINUTE
}

/// `GET /ipfs/CID[/path]`: a proxy to IPFS. The file comes from the cache, if
/// there is one and it holds it, else from an IPFS gateway, streamed as it
/// arrives. `?format=raw` and `?format=car` (or those `Accept` types) pass a
/// gateway's verifiable answer through for clients that check blocks themselves.
#[cfg(feature = "ipfs")]
async fn ipfs_gateway<S: AsyncWrite + Unpin>(
    node: &Arc<Node>,
    sock: &mut S,
    r: &Req,
    query: &str,
) -> std::io::Result<()> {
    use crate::ipfs::Body;
    use http_body_util::BodyExt;
    if r.method != "GET" && r.method != "HEAD" {
        return respond(sock, 405, "text/plain", b"method not allowed").await;
    }
    let Some(ipfs) = node.ipfs.get() else {
        return respond(sock, 404, "text/plain", b"files are off on this node").await;
    };
    let (cid, _) = match crate::files::parse_path(&r.path) {
        Ok(p) => p,
        Err(e) => return respond(sock, 400, "text/plain", e.as_bytes()).await,
    };
    let accept = r.header("accept").unwrap_or("");
    let has = |kv: &str| query.split('&').any(|x| x == kv);
    let format = if has("format=raw") || accept.contains("application/vnd.ipld.raw") {
        Some("raw")
    } else if has("format=car") || accept.contains("application/vnd.ipld.car") {
        Some("car")
    } else {
        None
    };
    let found = match ipfs.open(&r.path, false, format).await {
        Ok(f) => f,
        Err(e) => {
            // missing from IPFS, or the gateways failed (down, rate-limited)
            let code = if e.starts_with(crate::ipfs::NOT_FOUND) {
                404
            } else {
                502
            };
            return respond(sock, code, "text/plain", e.as_bytes()).await;
        }
    };
    let cors = "Access-Control-Allow-Origin: *\r\n";
    let immutable = "Cache-Control: public, max-age=29030400, immutable\r\n";
    // the first bytes, to type the file by
    let (first, mut rest) = match found.body {
        Body::Cached(d) => (d, None),
        Body::Remote(mut b) => {
            let mut first = vec![];
            while first.len() < 512 {
                match b.frame().await {
                    Some(Ok(f)) => {
                        if let Some(d) = f.data_ref() {
                            first.extend_from_slice(d);
                        }
                    }
                    Some(Err(e)) => {
                        return respond(sock, 502, "text/plain", e.to_string().as_bytes()).await;
                    }
                    None => break,
                }
            }
            (first, Some(b))
        }
    };
    let (ctype, etag, csp) = match format {
        Some(f) => (
            found
                .content_type
                .clone()
                .unwrap_or_else(|| format!("application/vnd.ipld.{f}")),
            format!("{cid}.{f}"),
            "",
        ),
        None => {
            let name = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("filename="))
                .map(String::from)
                .or_else(|| {
                    found
                        .path
                        .rsplit('/')
                        .next()
                        .filter(|n| *n != cid)
                        .map(String::from)
                })
                // a bare CID has no name: take it from the file's signed metadata, if known
                .or_else(|| api::file_meta(node, &cid).and_then(|e| e.tag("alt").map(String::from)))
                .unwrap_or_default();
            (
                crate::files::content_type(&name, &first).to_string(),
                found.path.clone(),
                // other people's files, served from this origin: sandboxed, never run as a page
                "Content-Security-Policy: sandbox; default-src 'none'; img-src 'self' data:; media-src 'self'; style-src 'unsafe-inline'\r\n",
            )
        }
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\n{immutable}{csp}{cors}ETag: \"{etag}\"\r\nX-Ipfs-Path: {}\r\n\r\n",
        found.path
    );
    sock.write_all(head.as_bytes()).await?;
    if r.method == "HEAD" {
        return sock.shutdown().await;
    }
    write_chunk(sock, &first).await?;
    // keep what streams by for the cache, if it is small enough to be kept
    let keep_max = ipfs
        .cache
        .as_ref()
        .filter(|_| format.is_none() && rest.is_some())
        .map_or(0, |c| (c.limit / 4) as usize);
    let mut kept = (first.len() <= keep_max).then(|| first.clone());
    let mut total = first.len() as u64;
    if let Some(body) = rest.as_mut() {
        loop {
            let frame = match tokio::time::timeout(Duration::from_secs(60), body.frame()).await {
                Ok(Some(Ok(f))) => f,
                Ok(None) => break,
                // a gateway error or stall mid-file: stop without the final chunk,
                // so the client sees it cut short
                _ => return sock.shutdown().await,
            };
            let Some(d) = frame.data_ref() else { continue };
            total += d.len() as u64;
            if total > ipfs.cfg.max_file {
                return sock.shutdown().await;
            }
            if let Some(k) = kept.as_mut() {
                if k.len() + d.len() > keep_max {
                    kept = None;
                } else {
                    k.extend_from_slice(d);
                }
            }
            write_chunk(sock, d).await?;
        }
    }
    sock.write_all(b"0\r\n\r\n").await?;
    if let (Some(k), Some(c)) = (kept, &ipfs.cache) {
        c.put(&found.path, &k);
    }
    sock.shutdown().await
}

#[cfg(feature = "ipfs")]
async fn write_chunk<S: AsyncWrite + Unpin>(sock: &mut S, c: &[u8]) -> std::io::Result<()> {
    if c.is_empty() {
        return Ok(());
    }
    sock.write_all(format!("{:x}\r\n", c.len()).as_bytes())
        .await?;
    sock.write_all(c).await?;
    sock.write_all(b"\r\n").await
}

/// Embedded SPA: exact file match, else index.html so client-side routes deep-link.
async fn static_file<S: AsyncWrite + Unpin>(sock: &mut S, r: &Req) -> std::io::Result<()> {
    if r.method != "GET" {
        return respond(sock, 405, "text/plain", b"method not allowed").await;
    }
    let find = |p: &str| {
        web::FILES
            .iter()
            .find(|(n, _, _)| *n == p)
            .map(|(_, b, e)| (*b, Some(*e)))
    };
    // static pages (the docs) are built as `<dir>/index.html`
    let dir_index = format!("{}/index.html", r.path.trim_end_matches('/'));
    let (path, (body, etag)) = match find(&r.path) {
        Some(f) => (r.path.as_str(), f),
        None if r.path.rsplit('/').next().is_some_and(|l| l.contains('.')) => {
            return respond(sock, 404, "text/plain", b"not found").await;
        }
        None => match find(&dir_index) {
            Some(f) => (dir_index.as_str(), f),
            None => ("/index.html", find("/index.html").unwrap_or((NO_UI, None))),
        },
    };
    let ct = match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript",
        "css" => "text/css",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "json" | "webmanifest" => "application/json",
        "xml" => "application/xml",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    };
    // Astro fingerprints everything under /_astro/, so those can be cached forever.
    // Everything else keeps its name across releases: revalidate it each time,
    // which costs a 304 and no body while it is unchanged.
    let cache = if path.starts_with("/_astro/") {
        "Cache-Control: public, max-age=31536000, immutable\r\n"
    } else {
        "Cache-Control: no-cache\r\n"
    };
    let tag = etag.map(|e| format!("ETag: {e}\r\n")).unwrap_or_default();
    if let (Some(e), Some(want)) = (etag, r.header("if-none-match"))
        && want.split(',').any(|w| {
            let w = w.trim();
            w == "*" || w.trim_start_matches("W/") == e
        })
    {
        let head = format!("HTTP/1.1 304 Not Modified\r\n{cache}{tag}Connection: close\r\n\r\n");
        sock.write_all(head.as_bytes()).await?;
        return sock.shutdown().await;
    }
    let csp = "Content-Security-Policy: default-src 'self'; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'\r\n";
    write_resp(sock, 200, ct, body, &format!("{cache}{tag}{csp}")).await
}

/// Write tools sign with the node's identity: only the local operator (or a bearer
/// of the API token) may use them. Origin/Host checks stop browsers on other sites
/// (CSRF, DNS rebinding) from driving a node on localhost.
fn authorize(node: &Node, r: &Req, peer: &SocketAddr, secure: bool) -> Result<(), &'static str> {
    if let Some(tok) = &node.cfg.api_token
        && r.header("authorization")
            .and_then(|h| h.strip_prefix("Bearer "))
            == Some(tok.as_str())
    {
        return Ok(());
    }
    if !node.cfg.trusts(peer.ip()) {
        return Err("write tools are only available from localhost or with the API token");
    }
    let host = r.header("host").unwrap_or("");
    let hostname = host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host);
    if !matches!(hostname, "localhost" | "127.0.0.1" | "[::1]") {
        return Err("bad Host header");
    }
    if let Some(o) = r.header("origin") {
        let ok = o == format!("{}://{host}", if secure { "https" } else { "http" });
        if !ok {
            return Err("cross-origin write refused");
        }
    }
    Ok(())
}

async fn pb_resp<S: AsyncWrite + Unpin, M: sametra_proto::quick_protobuf::MessageWrite>(
    sock: &mut S,
    code: u16,
    m: &M,
) -> std::io::Result<()> {
    respond(sock, code, PROTO, &pb::encode(m)).await
}

async fn respond<S: AsyncWrite + Unpin>(
    sock: &mut S,
    code: u16,
    ct: &str,
    body: &[u8],
) -> std::io::Result<()> {
    write_resp(sock, code, ct, body, "").await
}

async fn write_resp<S: AsyncWrite + Unpin>(
    sock: &mut S,
    code: u16,
    ct: &str,
    body: &[u8],
    extra: &str,
) -> std::io::Result<()> {
    let reason = match code {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        502 => "Bad Gateway",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n{}X-Content-Type-Options: nosniff\r\n{extra}\r\n",
        body.len(),
        if extra.contains("Cache-Control") {
            ""
        } else {
            "Cache-Control: no-cache\r\n"
        }
    );
    sock.write_all(head.as_bytes()).await?;
    sock.write_all(body).await?;
    sock.shutdown().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::Keys;
    use crate::node::Config;

    fn node(token: Option<&str>) -> Arc<Node> {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let data = std::env::temp_dir().join(format!("sametra-http-{}-{n}", std::process::id()));
        Node::new(
            Config {
                data,
                api_token: token.map(String::from),
                ..Default::default()
            },
            Keys::generate(),
        )
        .unwrap()
    }
    fn req(h: &[(&str, &str)]) -> Req {
        Req {
            method: "POST".into(),
            path: "/api/post".into(),
            headers: h
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
        }
    }
    const LOCAL: &str = "127.0.0.1:5555";
    const REMOTE: &str = "203.0.113.9:5555";

    #[test]
    fn trusted_networks() {
        use crate::node::parse_cidr;
        let mut cfg = Config {
            trusted: vec![
                parse_cidr("10.42.0.1/32").unwrap(),
                parse_cidr("fd00::/8").unwrap(),
            ],
            ..Default::default()
        };
        assert!(
            cfg.trusts("10.42.0.1".parse().unwrap()) && !cfg.trusts("10.42.0.2".parse().unwrap())
        );
        assert!(
            cfg.trusts("fd12::5".parse().unwrap()) && !cfg.trusts("2001:db8::1".parse().unwrap())
        );
        assert!(cfg.trusts("127.0.0.1".parse().unwrap()));
        cfg.trusted = vec![parse_cidr("172.16.0.0/12").unwrap()];
        assert!(
            cfg.trusts("172.31.255.1".parse().unwrap())
                && !cfg.trusts("172.32.0.1".parse().unwrap())
        );
        assert!(parse_cidr("1.2.3.4/33").is_err() && parse_cidr("nope").is_err());
        assert_eq!(parse_cidr("1.2.3.4").unwrap().1, 32);
        // a trusted peer still needs a local Host (no DNS rebinding through it)
        let data = std::env::temp_dir().join(format!("sametra-http-trust-{}", std::process::id()));
        let n = Node::new(
            Config {
                data,
                trusted: vec![parse_cidr("10.42.0.1").unwrap()],
                ..Default::default()
            },
            Keys::generate(),
        )
        .unwrap();
        let peer = "10.42.0.1:5000".parse().unwrap();
        assert!(authorize(&n, &req(&[("Host", "127.0.0.1:42424")]), &peer, false).is_ok());
        assert_eq!(
            authorize(&n, &req(&[("Host", "evil.example")]), &peer, false),
            Err("bad Host header")
        );
        assert!(
            authorize(
                &n,
                &req(&[("Host", "127.0.0.1:42424")]),
                &"10.42.0.9:1".parse().unwrap(),
                false
            )
            .is_err()
        );
    }

    #[test]
    fn authorize_rules() {
        let n = node(Some("s3cret"));
        let a =
            |h: &[(&str, &str)], peer: &str| authorize(&n, &req(h), &peer.parse().unwrap(), false);
        assert!(a(&[("Host", "127.0.0.1:42424")], LOCAL).is_ok());
        assert!(
            a(
                &[
                    ("host", "localhost:42424"),
                    ("Origin", "http://localhost:42424")
                ],
                LOCAL
            )
            .is_ok()
        );
        assert!(a(&[("Host", "[::1]:42424")], "[::1]:9").is_ok());
        assert!(
            a(&[("Host", "127.0.0.1:42424")], REMOTE).is_err(),
            "remote without token"
        );
        assert_eq!(
            a(&[("Host", "evil.example:42424")], LOCAL),
            Err("bad Host header"),
            "DNS rebinding"
        );
        assert_eq!(
            a(
                &[
                    ("Host", "127.0.0.1:42424"),
                    ("Origin", "http://evil.example")
                ],
                LOCAL
            ),
            Err("cross-origin write refused")
        );
        assert!(
            a(
                &[
                    ("Host", "127.0.0.1:42424"),
                    ("Origin", "http://127.0.0.1:9999")
                ],
                LOCAL
            )
            .is_err(),
            "other local port"
        );
        assert!(a(&[], LOCAL).is_err(), "Host is required");
        // the token admits remote callers regardless of Host
        assert!(
            a(
                &[("Authorization", "Bearer s3cret"), ("Host", "node.example")],
                REMOTE
            )
            .is_ok()
        );
        assert!(
            a(
                &[("Authorization", "Bearer wrong"), ("Host", "node.example")],
                REMOTE
            )
            .is_err()
        );
        assert!(
            a(&[("Authorization", "s3cret")], REMOTE).is_err(),
            "Bearer scheme required"
        );
        // without a configured token, a Bearer header grants nothing
        let open = node(None);
        assert!(
            authorize(
                &open,
                &req(&[("Authorization", "Bearer "), ("Host", "x")]),
                &REMOTE.parse().unwrap(),
                false
            )
            .is_err()
        );
        // over TLS the page's origin is https://
        let s = |o: &str| {
            authorize(
                &open,
                &req(&[("Host", "localhost:42424"), ("Origin", o)]),
                &LOCAL.parse().unwrap(),
                true,
            )
        };
        assert!(s("https://localhost:42424").is_ok());
        assert!(s("http://localhost:42424").is_err());
    }

    #[test]
    fn header_lookup_is_case_insensitive() {
        let r = req(&[("Content-Type", "a"), ("X", "b")]);
        assert_eq!(r.header("content-type"), Some("a"));
        assert_eq!(r.header("CONTENT-TYPE"), Some("a"));
        assert_eq!(r.header("y"), None);
        assert_eq!(find(b"abc\r\n\r\nx", b"\r\n\r\n"), Some(3));
    }
}
