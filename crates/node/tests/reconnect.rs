//! Losing peers and finding them again: a node whose only peer goes away notices,
//! keeps what is written meanwhile, retries on its own, and when the peer is back
//! reconnects and catches it up. `info` tells the app all along.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests fail by panicking"
)]
mod common;
use common::*;
use sametra_node::event::Keys;
use sametra_node::pb;
use std::time::Duration;

const E: pb::Empty = pb::Empty {};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_that_loses_its_peer_reconnects_and_catches_up() {
    let keys = Keys::generate();
    let public = |c: &mut sametra_node::node::Config| c.public_addr = Some(c.listen.clone());
    let a = spawn_with(
        Keys::from_secret(&keys.secret_bytes()).unwrap(),
        tempdir("a"),
        public,
    )
    .await;
    let (a_addr, host) = (a.addr, a.host());
    // B only knows A's address, as --peer, and dials it by itself
    let b = spawn(|c| c.peers = vec![host.clone()]).await;
    assert!(
        eventually(Duration::from_secs(10), || b.node.peer_count() == 1).await,
        "B joins through its --peer"
    );
    let i: pb::InfoResponse = b.ok("info", &E).await;
    assert_eq!((i.peers, i.alone_since), (1, 0));
    assert!(i.known_addrs >= 1);

    // A goes away (and says so): B notices at once and starts looking again
    a.node.p2p.get().unwrap().stop().await;
    drop(a);
    assert!(
        eventually(Duration::from_secs(5), || b.node.peer_count() == 0).await,
        "B notices the peer left"
    );
    let i: pb::InfoResponse = b.ok("info", &E).await;
    assert!(i.alone_since > 0, "B reports it is alone");
    assert!(i.known_addrs >= 1, "and still knows where to look");
    let mut why = String::new();
    for _ in 0..100 {
        let i: pb::InfoResponse = b.ok("info", &E).await;
        if !i.dial_error.is_empty() {
            why = i.dial_error;
            break;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    assert!(!why.is_empty(), "a failed attempt says why");

    // what B writes while alone is kept
    let t: pb::Ack = b
        .ok(
            "post",
            &post("Written while alone", "kept until the network is back"),
        )
        .await;

    // A comes back where it was, with the same key: B reconnects without help
    let a = spawn_on(keys, tempdir("a2"), a_addr, public).await;
    assert!(
        eventually(Duration::from_secs(45), || b.node.peer_count() == 1).await,
        "B reconnects by itself"
    );
    let i: pb::InfoResponse = b.ok("info", &E).await;
    assert_eq!(i.alone_since, 0);
    // and catches A up on what it missed
    assert!(
        eventually(Duration::from_secs(10), || a.has(&t.id)).await,
        "the post written while alone reaches A"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_node_with_nowhere_to_go_says_so() {
    let n = spawn(|_| {}).await;
    let i: pb::InfoResponse = n.ok("info", &E).await;
    assert_eq!(i.peers, 0);
    assert!(i.alone_since > 0);
    assert_eq!(
        i.known_addrs, 0,
        "nothing to try: the app tells the user to add a peer"
    );
}
