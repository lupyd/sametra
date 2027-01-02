//! Nodes remember which public nodes they could reach and how reliable those were,
//! suggest them to others, and find the network again without the node they first
//! joined through.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests fail by panicking"
)]
mod common;
use common::*;
use sametra_node::event::Keys;
use sametra_node::node::Config;
use sametra_node::pb;
use std::time::Duration;

const T: Duration = Duration::from_secs(30);
const E: pb::Empty = pb::Empty {};

fn public(c: &mut Config) {
    c.public_addr = Some(c.listen.clone());
}
fn id(n: &TestNode) -> sametra_node::p2p::PeerId {
    n.node.p2p.get().unwrap().peer_id
}
fn knows(n: &TestNode, other: &TestNode) -> bool {
    n.node.history.lock().get(&id(other)).is_some()
}
async fn suggested(asker: &TestNode, by: &TestNode) -> Vec<String> {
    let req = pb::PeerRequest {
        peers: true,
        ..Default::default()
    };
    let p2p = asker.node.p2p.get().unwrap();
    p2p.request(id(by), req).await.unwrap().peers
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_node_suggests_the_nodes_it_has_reached() {
    let hub = spawn(public).await;
    let join = hub.host();
    let good = spawn(|c| {
        public(c);
        c.peers = vec![join.clone()];
    })
    .await;
    // says it is public, at an address where nobody answers
    let liar = spawn(|c| {
        c.public_addr = Some("127.0.0.1:9".into());
        c.outbound_only = true;
        c.peers = vec![join.clone()];
    })
    .await;
    let new = spawn(|c| {
        c.outbound_only = true;
        c.peers = vec![join.clone()];
    })
    .await;
    assert!(
        eventually(T, || knows(&hub, &good)).await,
        "the hub checked it"
    );
    assert!(
        eventually(T, || new.node.peer_count() >= 1
            && liar.node.peer_count() >= 1)
        .await
    );
    // the check's own connection is gone, the first one stays
    assert!(hub.node.peer_count() >= 3);

    let s = suggested(&new, &hub).await;
    assert!(
        s.iter().any(|a| a.ends_with(&id(&good).to_string())),
        "{s:?}"
    );
    assert!(!s.iter().any(|a| a.ends_with(&id(&new).to_string())));
    // give the hub time for two checks of the false address
    tokio::time::sleep(Duration::from_secs(8)).await;
    assert!(!knows(&hub, &liar), "never reached, so no history");
    let s = suggested(&new, &hub).await;
    assert!(
        !s.iter().any(|a| a.ends_with(&id(&liar).to_string())),
        "{s:?}"
    );

    // the operator can read the history
    let r: pb::PeersResponse = hub.ok("peers", &E).await;
    let h = r
        .history
        .iter()
        .find(|h| h.peer == id(&good).to_string())
        .unwrap();
    assert!(
        h.reached >= 1 && h.failed == 0 && h.reliability > 0.0,
        "{h:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restarted_node_finds_the_network_without_the_first_node() {
    let hub = spawn(public).await;
    let join = hub.host();
    let other = spawn(|c| {
        public(c);
        c.peers = vec![join.clone()];
    })
    .await;
    let keys = Keys::generate();
    let again = || Keys::from_secret(&keys.secret_bytes()).unwrap();
    let dir = tempdir("restart");
    let outbound = |c: &mut Config| {
        c.outbound_only = true;
        c.peers = vec![join.clone()];
    };
    let n = spawn_with(again(), dir, outbound).await;
    assert!(
        eventually(T, || knows(&n, &other)).await,
        "found and reached"
    );
    n.node.save_state();
    let dir = tempdir("restarted");
    std::fs::create_dir_all(&dir.0).unwrap();
    std::fs::copy(n.node.cfg.data.join("state.pb"), dir.0.join("state.pb")).unwrap();
    n.node.p2p.get().unwrap().stop().await;
    drop(n);
    hub.node.p2p.get().unwrap().stop().await;
    assert!(
        eventually(T, || other.node.peer_count() == 0).await,
        "on its own"
    );

    // the same node, whose one configured peer is gone for good
    let n = spawn_with(again(), dir, outbound).await;
    assert!(knows(&n, &other), "the history was kept");
    let connected = || {
        n.node
            .p2p
            .get()
            .unwrap()
            .peers()
            .iter()
            .any(|(p, i)| *p == id(&other) && i.outbound)
    };
    assert!(
        eventually(T, connected).await,
        "it dialed the node it remembered"
    );
}

/// Whoever joins first hears about those who come later, and soon: its first
/// question came too early for an answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_that_joined_first_hears_about_later_ones() {
    let hub = spawn(public).await;
    let join = hub.host();
    let first = spawn(|c| {
        c.outbound_only = true;
        c.peers = vec![join.clone()];
    })
    .await;
    assert!(eventually(T, || first.node.peer_count() == 1).await);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let t = std::time::Instant::now();
    let later = spawn(|c| {
        public(c);
        c.peers = vec![join.clone()];
    })
    .await;
    let ok = eventually(Duration::from_secs(40), || knows(&first, &later)).await;
    eprintln!("took {:?}", t.elapsed());
    assert!(
        ok && t.elapsed() < Duration::from_secs(25),
        "{:?}",
        t.elapsed()
    );
}
