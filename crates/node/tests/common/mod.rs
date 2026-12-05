//! Shared harness: in-process nodes on ephemeral ports, a raw HTTP client,
//! protobuf API calls, and polling helpers.
#![allow(dead_code)]

pub mod upload;

use quick_protobuf::{MessageRead, MessageWrite};
use sametra_node::event::{Event, Id, K_POST, Keys, ancestry_tags};
use sametra_node::node::{Config, Node};
use sametra_node::{http, pb};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub struct TempDir(pub PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
pub fn tempdir(name: &str) -> TempDir {
    static N: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!(
        "sametra-it-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    TempDir(d)
}

pub struct TestNode {
    pub node: Arc<Node>,
    pub addr: SocketAddr,
    pub ws: String,
    pub dir: TempDir,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for TestNode {
    fn drop(&mut self) {
        self.server.abort();
    }
}

pub struct Resp {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}
impl Resp {
    pub fn header(&self, k: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(h, _)| h.eq_ignore_ascii_case(k))
            .map(|(_, v)| v.as_str())
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Start a node (relay + API + UI) on 127.0.0.1:<ephemeral>.
pub async fn spawn(f: impl FnOnce(&mut Config)) -> TestNode {
    spawn_with(Keys::generate(), tempdir("node"), f).await
}

/// Logs to stderr when `SAMETRA_TEST_LOG` is set (an env-filter, e.g. `sametra_node=debug`).
pub fn logs() {
    if let Ok(f) = std::env::var("SAMETRA_TEST_LOG") {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::new(f))
            .with_writer(std::io::stderr)
            .try_init();
    }
}

pub async fn spawn_with(keys: Keys, dir: TempDir, f: impl FnOnce(&mut Config)) -> TestNode {
    logs();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    start_on(keys, dir, listener, f).await
}

/// Start a node on a given address (e.g. to bring one back where it was), waiting
/// for the port to be free again.
pub async fn spawn_on(
    keys: Keys,
    dir: TempDir,
    addr: SocketAddr,
    f: impl FnOnce(&mut Config),
) -> TestNode {
    let end = Instant::now() + Duration::from_secs(10);
    let listener = loop {
        match TcpListener::bind(addr).await {
            Ok(l) => break l,
            Err(e) if Instant::now() < end => {
                let _ = e;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(e) => panic!("{addr} stayed busy: {e}"),
        }
    };
    start_on(keys, dir, listener, f).await
}

async fn start_on(
    keys: Keys,
    dir: TempDir,
    listener: TcpListener,
    f: impl FnOnce(&mut Config),
) -> TestNode {
    let addr = listener.local_addr().unwrap();
    let mut cfg = Config {
        listen: addr.to_string(),
        data: dir.0.clone(),
        ..Default::default()
    };
    f(&mut cfg);
    let node = Node::new(cfg, keys).unwrap();
    node.start_p2p().unwrap();
    let server = tokio::spawn(http::serve(node.clone(), listener));
    TestNode {
        node,
        addr,
        ws: format!("ws://{addr}"),
        dir,
        server,
    }
}

impl TestNode {
    pub fn host(&self) -> String {
        self.addr.to_string()
    }

    /// Send raw bytes, read the whole response (the server always closes).
    pub async fn raw(&self, req: &[u8]) -> Resp {
        let mut s = TcpStream::connect(self.addr).await.unwrap();
        s.write_all(req).await.unwrap();
        let mut buf = vec![];
        tokio::time::timeout(Duration::from_secs(15), s.read_to_end(&mut buf))
            .await
            .expect("response timeout")
            .unwrap();
        parse_resp(&buf)
    }

    pub async fn get(&self, path: &str) -> Resp {
        self.raw(format!("GET {path} HTTP/1.1\r\nHost: {}\r\n\r\n", self.host()).as_bytes())
            .await
    }

    pub async fn post_raw(&self, path: &str, extra_headers: &str, body: &[u8]) -> Resp {
        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: {}\r\n{extra_headers}Content-Length: {}\r\n\r\n",
            self.host(),
            body.len()
        );
        self.raw(&[head.as_bytes(), body].concat()).await
    }

    /// The header that lets a client use this node's own key (its API token).
    pub fn auth(&self) -> String {
        format!(
            "Authorization: Bearer {}\r\n",
            self.node.cfg.api_token.as_deref().unwrap_or("")
        )
    }

    /// Protobuf API call, as the node's owner (with its token); Err((status,
    /// message)) on failure.
    pub async fn call<Q: MessageWrite, R: for<'a> MessageRead<'a>>(
        &self,
        tool: &str,
        req: &Q,
    ) -> Result<R, (u16, String)> {
        let r = self
            .post_raw(
                &format!("/api/{tool}"),
                &format!("Content-Type: application/x-protobuf\r\n{}", self.auth()),
                &pb::encode(req),
            )
            .await;
        if r.status == 200 {
            Ok(pb::decode(&r.body).expect("response decodes"))
        } else {
            Err((
                r.status,
                pb::decode::<pb::Error>(&r.body)
                    .map(|e| e.message)
                    .unwrap_or_else(|_| r.text()),
            ))
        }
    }

    pub async fn ok<Q: MessageWrite, R: for<'a> MessageRead<'a>>(&self, tool: &str, req: &Q) -> R {
        match self.call(tool, req).await {
            Ok(r) => r,
            Err(e) => panic!("{tool} failed: {e:?}"),
        }
    }

    pub async fn err<Q: MessageWrite>(&self, tool: &str, req: &Q) -> (u16, String) {
        match self.call::<Q, pb::Empty>(tool, req).await {
            Ok(_) => panic!("{tool} unexpectedly succeeded"),
            Err(e) => e,
        }
    }

    /// This node's libp2p address (QUIC on loopback, with its peer id).
    pub async fn p2p_addr(&self) -> sametra_node::p2p::Multiaddr {
        let p = self.node.p2p.get().expect("p2p running").clone();
        assert!(
            eventually(Duration::from_secs(10), || !p.listen_addrs().is_empty()).await,
            "p2p never listened"
        );
        p.listen_addrs()[0].clone()
    }

    /// Dial `other` and wait until both ends are connected and see each other's
    /// gossip subscriptions (so what one publishes reaches the other).
    pub async fn connect(&self, other: &TestNode) {
        let addr = other.p2p_addr().await;
        let (me, them) = (
            self.node.p2p.get().unwrap().clone(),
            other.node.p2p.get().unwrap().clone(),
        );
        me.dial(addr.clone());
        let meta = sametra_node::p2p::META.to_string();
        let sees = |a: &sametra_node::p2p::P2p, b: &sametra_node::p2p::P2p| {
            a.peers()
                .iter()
                .any(|(id, i)| *id == b.peer_id && i.topics.contains(&meta))
        };
        assert!(
            eventually(Duration::from_secs(10), || sees(&me, &them)
                && sees(&them, &me))
            .await,
            "link to {addr} did not come up"
        );
    }

    /// Raw HTTPS request (trusting `ca`), whole response.
    #[cfg(feature = "tls")]
    pub async fn raw_tls(&self, ca: &std::path::Path, req: &[u8]) -> Result<Resp, String> {
        use sametra_node::transport::tls;
        let cfg = tls::client_config(&[ca.to_path_buf()])?;
        let tcp = TcpStream::connect(self.addr)
            .await
            .map_err(|e| e.to_string())?;
        let mut s = tls::connect(&cfg, "localhost", tcp).await?;
        s.write_all(req).await.map_err(|e| e.to_string())?;
        let mut buf = vec![];
        let _ = tokio::time::timeout(Duration::from_secs(15), s.read_to_end(&mut buf))
            .await
            .map_err(|_| "timeout")?;
        Ok(parse_resp(&buf))
    }

    pub fn has(&self, id: &(impl AsId + ?Sized)) -> bool {
        id.try_id()
            .is_some_and(|i| self.node.store.lock().get(&i).is_some())
    }
}

pub fn parse_resp(buf: &[u8]) -> Resp {
    let split = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("no header terminator");
    let head = String::from_utf8_lossy(&buf[..split]).to_string();
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    let mut body = buf[split + 4..].to_vec();
    let chunked = headers.iter().any(|(k, v): &(String, String)| {
        k.eq_ignore_ascii_case("transfer-encoding") && v.eq_ignore_ascii_case("chunked")
    });
    if chunked {
        body = dechunk(&body);
    }
    Resp {
        status,
        headers,
        body,
    }
}

/// The body of a `Transfer-Encoding: chunked` response.
fn dechunk(mut b: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    while let Some(eol) = b.windows(2).position(|w| w == b"\r\n") {
        let size = std::str::from_utf8(&b[..eol])
            .ok()
            .and_then(|s| usize::from_str_radix(s.split(';').next()?.trim(), 16).ok())
            .expect("chunk size");
        if size == 0 {
            break;
        }
        out.extend_from_slice(&b[eol + 2..eol + 2 + size]);
        b = &b[eol + 2 + size + 2..];
    }
    out
}

/// Poll `f` every 25 ms until true or timeout.
pub async fn eventually(timeout: Duration, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + timeout;
    while Instant::now() < end {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    f()
}

/// A new top-level topic.
pub fn post(title: &str, content: &str) -> pb::PostRequest {
    pb::PostRequest {
        title: title.into(),
        content: content.into(),
        ..Default::default()
    }
}
pub fn reply(parent: &(impl AsId + ?Sized), content: &str) -> pb::PostRequest {
    pb::PostRequest {
        parent: uid(parent),
        content: content.into(),
        ..Default::default()
    }
}
/// A signed post by `k` under `parent` (naming all of parent's ancestors).
pub fn under(k: &Keys, parent: &Event, content: &str) -> Event {
    k.sign(
        K_POST,
        ancestry_tags(&parent.id, &parent.ancestors()),
        content.into(),
    )
}
pub fn id(i: &(impl AsId + ?Sized)) -> pb::IdRequest {
    pb::IdRequest {
        id: uid(i),
        ..Default::default()
    }
}
/// Anything that names an event in a test: its text form (a UUID), the 16 bytes an
/// API request or response carries, or an `Id`.
pub trait AsId {
    fn try_id(&self) -> Option<Id>;
    fn id(&self) -> Id {
        self.try_id().expect("an event id")
    }
}
impl AsId for str {
    fn try_id(&self) -> Option<Id> {
        Id::from_hex(self)
    }
}
impl AsId for String {
    fn try_id(&self) -> Option<Id> {
        Id::from_hex(self)
    }
}
impl AsId for [u8] {
    fn try_id(&self) -> Option<Id> {
        Id::from_bytes(self)
    }
}
impl AsId for Vec<u8> {
    fn try_id(&self) -> Option<Id> {
        Id::from_bytes(self)
    }
}
impl AsId for Id {
    fn try_id(&self) -> Option<Id> {
        Some(*self)
    }
}
/// An event id as an API request carries it: its 16 bytes.
pub fn uid(x: &(impl AsId + ?Sized)) -> Vec<u8> {
    x.id().0.to_vec()
}
/// An event id from an API response, as text (a UUID).
pub fn hexid(b: &[u8]) -> String {
    Id::from_bytes(b).map(|i| i.hex()).unwrap_or_default()
}

pub fn tags(v: &[&[&str]]) -> Vec<Vec<String>> {
    v.iter()
        .map(|t| t.iter().map(|s| s.to_string()).collect())
        .collect()
}

impl TestNode {
    /// Stop serving and hand back the data directory (kept on disk), to start
    /// the node again from it.
    pub fn shut_down(mut self) -> TempDir {
        self.node.store.lock().close();
        std::mem::replace(&mut self.dir, TempDir(PathBuf::new()))
    }
}
