//! Nodes connecting where UDP does not get through: libp2p over WebSocket on the
//! HTTP port. A forwarder that carries TCP only stands in for the web proxy.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests fail by panicking"
)]
mod common;
use common::*;
use sametra_node::pb;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};

const T: Duration = Duration::from_secs(20);

/// Forward TCP (and nothing else) to `to`; counts the connections.
async fn tcp_only() -> (
    SocketAddr,
    Arc<AtomicUsize>,
    tokio::sync::watch::Sender<Option<SocketAddr>>,
) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let n = Arc::new(AtomicUsize::new(0));
    let (to, target) = tokio::sync::watch::channel(None);
    let count = n.clone();
    tokio::spawn(async move {
        while let Ok((mut a, _)) = l.accept().await {
            count.fetch_add(1, Ordering::Relaxed);
            let to: Option<SocketAddr> = *target.borrow();
            tokio::spawn(async move {
                if let Ok(mut b) = TcpStream::connect(to.unwrap()).await {
                    let _ = tokio::io::copy_bidirectional(&mut a, &mut b).await;
                }
            });
        }
    });
    (addr, n, to)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nodes_join_and_exchange_posts_through_a_web_proxy() {
    let (proxy, conns, to) = tcp_only().await;
    let url = format!("http://{proxy}");
    let hub = spawn(|c| c.public_addr = Some(url.clone())).await;
    to.send(Some(hub.addr)).unwrap();
    // two nodes that take no inbound connections and know only the web address
    let join = |c: &mut sametra_node::node::Config| {
        c.peers = vec![url.clone()];
        c.outbound_only = true;
    };
    let (b, c) = (spawn(join).await, spawn(join).await);
    assert!(
        eventually(T, || hub.node.peer_count() == 2).await,
        "both joined"
    );
    let t: pb::Ack = b.ok("post", &post("Over WebSocket", "hello")).await;
    assert!(eventually(T, || c.has(&t.id)).await, "B's post reaches C");
    // they reach each other too, through the hub's relay
    let circuit = |n: &TestNode| {
        let p = n.node.p2p.get().unwrap();
        p.listen_addrs()
            .iter()
            .any(|a| a.to_string().contains("p2p-circuit"))
    };
    assert!(
        eventually(T, || circuit(&b) && circuit(&c)).await,
        "both hold a relay slot"
    );

    // connected is connected: the address is not dialed again
    let before = conns.load(Ordering::Relaxed);
    tokio::time::sleep(Duration::from_secs(11)).await;
    assert_eq!(conns.load(Ordering::Relaxed), before, "no further dials");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_host_and_port_falls_back_when_udp_is_blocked() {
    let (proxy, _, to) = tcp_only().await;
    let a = spawn(|_| {}).await;
    to.send(Some(a.addr)).unwrap();
    let b = spawn(|c| c.peers = vec![proxy.to_string()]).await;
    assert!(
        eventually(Duration::from_secs(40), || b.node.peer_count() == 1).await,
        "B reaches A over TCP after QUIC got no answer"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_door() {
    let ask = |n: &TestNode, extra: &str| {
        format!(
            "GET /p2p HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n{extra}\r\n",
            n.host()
        )
    };
    // an outbound-only node takes no nodes in here either
    let n = spawn(|c| c.outbound_only = true).await;
    assert_eq!(n.raw(ask(&n, "").as_bytes()).await.status, 404);
    // proxies add plenty of headers
    let n = spawn(|_| {}).await;
    let many: String = (0..60).map(|i| format!("X-Proxy-{i}: y\r\n")).collect();
    let mut s = TcpStream::connect(n.addr).await.unwrap();
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    s.write_all(ask(&n, &many).as_bytes()).await.unwrap();
    let mut b = [0u8; 12];
    s.read_exact(&mut b).await.unwrap();
    assert_eq!(&b, b"HTTP/1.1 101");
}
