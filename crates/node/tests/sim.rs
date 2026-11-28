//! Simulations of what a real network does to a node: many nodes in a sparse
//! mesh, churn, a network split and healed, a newcomer with a long history to
//! catch up on, a flood from one node, a full cache, files crossing several hops.
//!
//! Each prints what it measured (`--nocapture`). Sizes scale with
//! `SAMETRA_SIM_SCALE` (default 1; try 5 with `--release`).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests fail by panicking"
)]
mod common;
use common::*;
use sametra_node::event::*;
use sametra_node::node::{ORIGIN_LOCAL, ORIGIN_P2P};
use sametra_node::pb;
use std::time::{Duration, Instant};

fn scale() -> usize {
    std::env::var("SAMETRA_SIM_SCALE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1)
        .max(1)
}

fn pct(v: &mut [Duration], p: f64) -> Duration {
    v.sort();
    v[((v.len() as f64 - 1.0) * p).round() as usize]
}

/// A node as `sametra run` starts it: with its upkeep (flush, eviction,
/// heartbeats) running.
async fn node(f: impl FnOnce(&mut sametra_node::node::Config)) -> TestNode {
    let n = spawn(f).await;
    sametra_node::node::spawn_background(n.node.clone());
    n
}

/// A top-level post signed by `k`, as the API would make it.
fn topic(k: &Keys, title: &str, body: String) -> Event {
    k.sign(K_POST, tags(&[&["title", title]]), body)
}

/// Spawn `n` nodes and link them in a ring plus a chord from every third node
/// across the ring: each node has 2–3 links, the way real nodes see only a few.
async fn mesh(n: usize) -> Vec<TestNode> {
    let mut nodes = Vec::with_capacity(n);
    for _ in 0..n {
        nodes.push(node(|_| {}).await);
    }
    for i in 0..n {
        nodes[(i + 1) % n].connect(&nodes[i]).await;
    }
    for i in (0..n).step_by(3) {
        let j = (i + n / 2) % n;
        if j != i && j != (i + 1) % n && (j + 1) % n != i {
            nodes[j].connect(&nodes[i]).await;
        }
    }
    nodes
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_sparse_mesh_converges() {
    let n = 12;
    let per = 5 * scale();
    let nodes = mesh(n).await;
    // everyone writes at once: topics, and replies to a neighbour's topic
    let mut ids = vec![];
    let mut sent = vec![];
    for round in 0..per {
        for (i, node) in nodes.iter().enumerate() {
            let a: pb::Ack = node
                .ok("post", &post(&format!("n{i} r{round}"), "findings"))
                .await;
            sent.push((a.id.id(), Instant::now()));
            ids.push(a.id);
        }
    }
    let first = ids[0].clone();
    for node in &nodes[1..] {
        assert!(eventually(Duration::from_secs(20), || node.has(&first)).await);
    }
    for (i, node) in nodes.iter().enumerate() {
        let r: pb::Ack = node
            .ok("post", &reply(&first, &format!("reply from {i}")))
            .await;
        sent.push((r.id.id(), Instant::now()));
        ids.push(r.id);
    }
    // time until every node holds every event, per event
    let mut lat = vec![];
    let end = Instant::now() + Duration::from_secs(60);
    let mut pending: Vec<(Id, Instant)> = sent.clone();
    while !pending.is_empty() && Instant::now() < end {
        pending.retain(|(id, at)| {
            if nodes.iter().all(|x| x.has(id)) {
                lat.push(at.elapsed());
                false
            } else {
                true
            }
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        pending.is_empty(),
        "{} of {} events never reached every node",
        pending.len(),
        sent.len()
    );
    eprintln!(
        "mesh {n} nodes, {} events: everywhere after p50 {:?}, p99 {:?}, max {:?}",
        sent.len(),
        pct(&mut lat, 0.5),
        pct(&mut lat, 0.99),
        pct(&mut lat, 1.0)
    );
    // the reply thread is the same everywhere, without duplicates
    for node in &nodes {
        let t: pb::ThreadResponse = node.ok("thread", &id(&first)).await;
        assert_eq!(t.root.unwrap().replies.len(), n);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_split_network_heals() {
    let per = 20 * scale();
    let (west, east): (Vec<TestNode>, Vec<TestNode>) = {
        let mut w = vec![];
        let mut e = vec![];
        for _ in 0..3 {
            w.push(node(|_| {}).await);
            e.push(node(|_| {}).await);
        }
        (w, e)
    };
    for side in [&west, &east] {
        side[1].connect(&side[0]).await;
        side[2].connect(&side[1]).await;
    }
    // each side writes on its own, including replies to its own topics
    let mut all = vec![];
    for (s, side) in [&west, &east].into_iter().enumerate() {
        let root: pb::Ack = side[0].ok("post", &post(&format!("side {s}"), "x")).await;
        all.push(root.id.clone());
        for i in 0..per {
            let w = &side[i % 3];
            assert!(eventually(Duration::from_secs(10), || w.has(&root.id)).await);
            let a: pb::Ack = if i % 2 == 0 {
                w.ok("post", &post(&format!("s{s} {i}"), "x")).await
            } else {
                w.ok("post", &reply(&root.id, &format!("s{s} {i}"))).await
            };
            all.push(a.id);
        }
    }
    let nodes: Vec<&TestNode> = west.iter().chain(east.iter()).collect();
    for x in &west {
        assert!(
            eventually(Duration::from_secs(20), || all[..per + 1]
                .iter()
                .all(|i| x.has(i)))
            .await
        );
    }
    assert!(
        !west[0].has(&all[per + 1]),
        "the sides are apart until bridged"
    );
    // one link heals it: the history crosses by reconciliation, not gossip, and
    // spreads on by each node reconciling with a peer every 20 s
    let t = Instant::now();
    east[2].connect(&west[2]).await;
    let ok = eventually(Duration::from_secs(120), || {
        nodes.iter().all(|x| all.iter().all(|i| x.has(i)))
    })
    .await;
    let missing: usize = nodes
        .iter()
        .map(|x| all.iter().filter(|i| !x.has(*i)).count())
        .sum();
    assert!(ok, "{missing} copies missing after the bridge");
    eprintln!(
        "split: {} events on two sides of 3 nodes each, whole again {:?} after one link",
        all.len(),
        t.elapsed()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_restarted_node_keeps_its_disk_and_catches_up() {
    let a = node(|_| {}).await;
    let keys = Keys::generate();
    let dir = tempdir("restart");
    let path = dir.0.clone();
    let b = spawn_with(Keys::from_secret(&keys.secret_bytes()).unwrap(), dir, |_| {}).await;
    sametra_node::node::spawn_background(b.node.clone());
    b.connect(&a).await;
    let mine: pb::Ack = b.ok("post", &post("mine", "written before the restart")).await;
    assert!(eventually(Duration::from_secs(10), || a.has(&mine.id)).await);
    // B goes away; its data stays on disk
    b.node.save_state();
    b.node.p2p.get().unwrap().stop().await;
    let dir = b.shut_down();
    // the network moves on
    let n = 50 * scale();
    let mut missed = vec![];
    for i in 0..n {
        let x: pb::Ack = a.ok("post", &post(&format!("while away {i}"), "x")).await;
        missed.push(x.id);
    }
    // B comes back from the same directory
    let t = Instant::now();
    let b = spawn_with(keys, dir, |_| {}).await;
    sametra_node::node::spawn_background(b.node.clone());
    assert_eq!(b.dir.0, path);
    assert!(b.has(&mine.id), "its own post came back from disk");
    b.connect(&a).await;
    assert!(
        eventually(Duration::from_secs(30), || missed.iter().all(|i| b.has(i))).await,
        "caught up on {} of {n}",
        missed.iter().filter(|i| b.has(*i)).count()
    );
    eprintln!("restart: caught up on {n} missed events in {:?}", t.elapsed());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_newcomer_syncs_a_long_history() {
    let n = 3000 * scale();
    let a = node(|_| {}).await;
    // a history from 50 authors: topics with replies under them
    let authors: Vec<Keys> = (0..50).map(|_| Keys::generate()).collect();
    let t = Instant::now();
    let mut roots: Vec<Event> = vec![];
    let mut ids = vec![];
    for i in 0..n {
        let k = &authors[i % authors.len()];
        let e = if i % 4 == 0 || roots.is_empty() {
            let e = topic(k, &format!("topic {i}"), format!("study {i} on cohort {}", i % 17));
            roots.push(e.clone());
            e
        } else {
            under(k, &roots[i % roots.len()], &format!("comment {i}"))
        };
        ids.push(e.id);
        a.node.ingest(e, ORIGIN_P2P, true).unwrap();
    }
    let ingest = t.elapsed();
    let b = node(|_| {}).await;
    let t = Instant::now();
    b.connect(&a).await;
    let ok = eventually(Duration::from_secs(120), || {
        b.node.store.lock().len() >= n
    })
    .await;
    let got = ids.iter().filter(|i| b.has(*i)).count();
    assert!(ok && got == n, "newcomer has {got} of {n}");
    let sync = t.elapsed();
    // and can search it at once
    let s: pb::Items = b
        .ok(
            "search",
            &pb::SearchRequest {
                query: "cohort study".into(),
                ..Default::default()
            },
        )
        .await;
    assert!(!s.items.is_empty());
    eprintln!(
        "history: {n} events ingested in {ingest:?} ({:.0}/s); newcomer synced in {sync:?} ({:.0}/s)",
        n as f64 / ingest.as_secs_f64(),
        n as f64 / sync.as_secs_f64()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_flood_does_not_drown_other_writers() {
    let flood = 2000 * scale();
    let (a, b, c) = (
        node(|_| {}).await,
        node(|_| {}).await,
        node(|_| {}).await,
    );
    b.connect(&a).await;
    c.connect(&b).await;
    // A floods the network with a burst of valid posts from throwaway keys
    let spam: Vec<Event> = (0..flood)
        .map(|i| topic(&Keys::generate(), "buy now", format!("spam {i}")))
        .collect();
    let last = spam[flood - 1].id;
    let a_node = a.node.clone();
    let flooder = tokio::task::spawn_blocking(move || {
        let t = Instant::now();
        for e in spam {
            let _ = a_node.ingest(e, ORIGIN_LOCAL, true);
        }
        t.elapsed()
    });
    // meanwhile C writes, and B keeps answering
    tokio::time::sleep(Duration::from_millis(50)).await;
    let t = Instant::now();
    let honest: pb::Ack = c.ok("post", &post("real work", "a result")).await;
    let mut api = vec![];
    let reached = loop {
        let q = Instant::now();
        let _: pb::InfoResponse = b.ok("info", &pb::Empty {}).await;
        api.push(q.elapsed());
        if a.has(&honest.id) {
            break Some(t.elapsed());
        }
        if t.elapsed() > Duration::from_secs(30) {
            break None;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let flood_time = flooder.await.unwrap();
    let reached = reached.expect("the honest post reached A through the flood");
    let all = eventually(Duration::from_secs(60), || c.has(&last)).await;
    let at_c = c.node.store.lock().len();
    eprintln!(
        "flood: {flood} posts written in {flood_time:?}; an honest post crossed 2 hops in {reached:?}; \
         B's API p50 {:?} max {:?}; C holds {at_c} events (all spam arrived: {all})",
        pct(&mut api, 0.5),
        pct(&mut api, 1.0)
    );
    assert!(pct(&mut api, 1.0) < Duration::from_secs(2), "B stays responsive");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_full_cache_stays_bounded_and_keeps_what_matters() {
    let cap = 500;
    let a = node(|c| c.max_events = cap).await;
    let mine: pb::Ack = a.ok("post", &post("my own work", "kept")).await;
    let pinned_src = topic(&Keys::generate(), "worth keeping", "pinned by the operator".into());
    let pinned = pinned_src.id;
    a.node.ingest(pinned_src, ORIGIN_P2P, true).unwrap();
    let _: pb::Ack = a.ok("pin", &id(&pinned)).await;
    let n = 4 * cap * scale();
    let t = Instant::now();
    for i in 0..n {
        let e = topic(&Keys::generate(), "noise", format!("noise {i}"));
        a.node.ingest(e, ORIGIN_P2P, true).unwrap();
    }
    let ingest = t.elapsed();
    // eviction runs in the background, within seconds of going over the cap
    assert!(
        eventually(Duration::from_secs(90), || a.node.store.lock().len() <= cap + cap / 5).await,
        "memory holds {} events, cap {cap}",
        a.node.store.lock().len()
    );
    assert!(a.has(&mine.id), "own posts are never forgotten");
    assert!(a.has(&pinned), "pinned posts are never forgotten");
    let i: pb::InfoResponse = a.ok("info", &pb::Empty {}).await;
    eprintln!(
        "cache: {n} events into a cap of {cap} in {ingest:?}; memory holds {}, info says {} events",
        a.node.store.lock().len(),
        i.events_cached
    );
}

#[cfg(feature = "ipfs")]
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_file_crosses_three_hops() {
    use sametra_node::ipfs::{Config, Ipfs};
    let with_files = |n: &TestNode| {
        let ipfs = Ipfs::new(
            Config {
                uploads: vec![],
                upload_auth: None,
                gateways: vec![],
                cache: 256 << 20,
                max_file: 32 << 20,
                open_gateway: false,
            },
            Some(&n.dir.0.join("store")),
        )
        .unwrap();
        let _ = n.node.ipfs.set(std::sync::Arc::new(ipfs));
    };
    let nodes = [
        node(|_| {}).await,
        node(|_| {}).await,
        node(|_| {}).await,
        node(|_| {}).await,
    ];
    for n in &nodes {
        with_files(n);
    }
    for i in 1..nodes.len() {
        nodes[i].connect(&nodes[i - 1]).await;
    }
    let size = (3 * scale()) << 20;
    let data: Vec<u8> = (0..size).map(|i| (i * 7 % 251) as u8).collect();
    let t = Instant::now();
    let added: pb::IpfsAddResponse = nodes[0]
        .ok(
            "ipfs_add",
            &pb::IpfsAddRequest {
                data: data.clone(),
                name: "data.bin".into(),
                ..Default::default()
            },
        )
        .await;
    let add = t.elapsed();
    // a post links it: every node on the way keeps a copy
    let t = Instant::now();
    let _: pb::Ack = nodes[0]
        .ok("post", &post("dataset", &format!("[data]({})", added.url)))
        .await;
    let cid = added.cid.clone();
    let last = &nodes[nodes.len() - 1];
    let has = |n: &TestNode| {
        n.node
            .ipfs
            .get()
            .unwrap()
            .files
            .has(&cid.parse().unwrap())
    };
    assert!(
        eventually(Duration::from_secs(60), || has(last)).await,
        "the file reached the far end"
    );
    let spread = t.elapsed();
    let r = last.get(&format!("/ipfs/{cid}")).await;
    assert_eq!(r.status, 200);
    assert!(r.body == data, "the far end serves the same bytes");
    eprintln!(
        "files: {} MiB added in {add:?}, cached 3 hops away in {spread:?}",
        size >> 20
    );
}
