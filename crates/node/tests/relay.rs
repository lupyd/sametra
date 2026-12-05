//! Nodes that take no inbound connections (behind NAT, or `--outbound-only`):
//! they dial out, keep a slot on a public node that relays for them, take full
//! part in the network through it, and can be reached through it.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests fail by panicking"
)]
mod common;
use common::*;
use sametra_node::event::*;
use sametra_node::node::ORIGIN_SYNC;
use sametra_node::p2p::Multiaddr;
use sametra_node::pb;
use std::time::Duration;

const T: Duration = Duration::from_secs(30);

fn circuit(a: &Multiaddr) -> bool {
    a.to_string().contains("/p2p-circuit")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_outbound_only_node_takes_part_through_a_relay() {
    // R: public, so a DHT server and a relay
    let r = spawn(|c| c.public_addr = Some(c.listen.clone())).await;
    // P: takes no inbound connections at all; C: knows only R
    let p = spawn(|c| c.outbound_only = true).await;
    let c = spawn(|_| {}).await;
    p.connect(&r).await;
    c.connect(&r).await;
    let pp = p.node.p2p.get().unwrap().clone();
    assert!(
        pp.listen_addrs().iter().all(circuit),
        "P listens on nothing of its own: {:?}",
        pp.listen_addrs()
    );

    // P holds a slot on R: it can be reached at a circuit address through R
    assert!(
        eventually(T, || pp.listen_addrs().iter().any(circuit)).await,
        "P reserved a relay slot on R"
    );

    // what P writes reaches everyone, over its own outbound link
    let a: pb::Ack = p.ok("post", &post("From behind a NAT", "x")).await;
    assert!(eventually(T, || c.has(&a.id)).await, "C has P's post");

    // something only P holds (it came to P by lookup, so P did not gossip it):
    // C finds P through the DHT and fetches it over the relayed circuit
    let only = Keys::generate().sign(K_POST, tags(&[&["title", "only on P"]]), "rare".into());
    p.node.ingest(only.clone(), ORIGIN_SYNC, true).unwrap();
    assert!(!r.has(&only.id) && !c.has(&only.id));
    let got = eventually_async(Duration::from_secs(60), || async {
        c.node.fetch_subtree(only.id, Duration::from_secs(5)).await;
        c.has(&only.id)
    })
    .await;
    assert!(got, "C fetched what only P holds, through R");
    // and C never reached P directly
    let cp = c.node.p2p.get().unwrap().clone();
    let p_id = pp.peer_id;
    let links: Vec<Multiaddr> = cp
        .peers()
        .into_iter()
        .filter(|(id, _)| *id == p_id)
        .map(|(_, i)| i.addr)
        .collect();
    assert!(
        links.iter().all(circuit),
        "C's links to P go through the relay: {links:?}"
    );
}

/// Poll an async check every 500 ms until true or timeout.
async fn eventually_async<F, Fut>(timeout: Duration, mut f: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let end = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < end {
        if f().await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    false
}
