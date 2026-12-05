//! Load benchmarks: how fast a node does its work, and where it slows down as
//! its cache grows. Ignored by default; run them in release, one at a time:
//!
//! ```sh
//! cargo test --release --test load -- --ignored --nocapture --test-threads=1
//! ```
//!
//! `SAMETRA_LOAD_EVENTS` sets the large cache size (default 200000, the
//! default `--max-events`).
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
use std::sync::Arc;
use std::time::{Duration, Instant};

fn big() -> usize {
    std::env::var("SAMETRA_LOAD_EVENTS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(200_000)
}

fn rss_mib() -> f64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok())
        })
        .map(|kb| kb / 1024.0)
        .unwrap_or(0.0)
}

/// Anonymous memory (the heap; not file pages the OS can drop).
fn anon_mib() -> f64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("RssAnon:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok())
        })
        .map(|kb| kb / 1024.0)
        .unwrap_or(0.0)
}

fn pct(v: &mut [Duration], p: f64) -> Duration {
    v.sort();
    v[((v.len() as f64 - 1.0) * p).round() as usize]
}

fn per_sec(n: usize, d: Duration) -> String {
    format!("{:.0}/s", n as f64 / d.as_secs_f64())
}

const WORDS: &[&str] = &[
    "protein",
    "folding",
    "cohort",
    "trial",
    "lattice",
    "quantum",
    "graph",
    "proof",
    "enzyme",
    "climate",
    "model",
    "sensor",
    "genome",
    "theorem",
    "dataset",
    "survey",
    "neuron",
    "catalyst",
    "orbit",
    "isotope",
    "vaccine",
    "algorithm",
    "entropy",
    "fluid",
];

fn text(i: usize, n: usize) -> String {
    (0..n)
        .map(|j| WORDS[(i * 31 + j * 7) % WORDS.len()])
        .collect::<Vec<_>>()
        .join(" ")
}

/// A realistic mix from `authors`: a topic in four, replies under earlier topics.
/// Events `start..start + n` of a history (each distinct: its number is in it).
fn history(start: usize, n: usize, authors: &[Keys]) -> Vec<Event> {
    let mut roots: Vec<Event> = vec![];
    let mut out = Vec::with_capacity(n);
    for i in start..start + n {
        let k = &authors[i % authors.len()];
        let e = if i % 4 == 0 || roots.is_empty() {
            let e = k.sign(
                K_POST,
                tags(&[&["title", &text(i, 6)]]),
                format!("{} #{i}", text(i + 1, 60)),
            );
            roots.push(e.clone());
            e
        } else {
            under(
                k,
                &roots[(i * 13) % roots.len()],
                &format!("{} #{i}", text(i, 30)),
            )
        };
        out.push(e);
    }
    out
}

/// Sign `n` events across threads (signing is the slow part of making them).
fn history_par(n: usize, authors: usize) -> Vec<Event> {
    let keys: Vec<Keys> = (0..authors).map(|_| Keys::generate()).collect();
    history_par_from(0, n, &keys)
}

/// Events `start..start + n` of a history by `keys`, signed across threads.
fn history_par_from(start: usize, n: usize, keys: &[Keys]) -> Vec<Event> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let per = n.div_ceil(threads);
    std::thread::scope(|s| {
        let hs: Vec<_> = (0..threads)
            .map(|t| {
                s.spawn(move || history(start + t * per, per.min(n.saturating_sub(t * per)), keys))
            })
            .collect();
        let all: Vec<Event> = hs.into_iter().flat_map(|h| h.join().unwrap()).collect();
        let ids: std::collections::HashSet<Id> = all.iter().map(|e| e.id).collect();
        assert_eq!(ids.len(), all.len(), "every event distinct");
        all
    })
}

#[test]
#[ignore = "benchmark"]
fn crypto() {
    let k = Keys::generate();
    let n = 2000;
    let t = Instant::now();
    let evs: Vec<Event> = (0..n)
        .map(|i| k.sign(K_POST, vec![], format!("{} #{i}", text(i, 40))))
        .collect();
    let sign = t.elapsed();
    let t = Instant::now();
    for e in &evs {
        e.validate().unwrap();
    }
    let verify = t.elapsed();
    eprintln!(
        "crypto: sign {:?}/event ({}), verify {:?}/event ({}) on one core",
        sign / n as u32,
        per_sec(n, sign),
        verify / n as u32,
        per_sec(n, verify)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "benchmark"]
async fn a_growing_cache() {
    let total = big();
    // SAMETRA_LOAD_MEMORY: the memory cache (default 128M); SAMETRA_LOAD_NO_DISK:
    // the database in memory instead of on disk
    let a = spawn(|c| {
        c.disk_cache = Some(64 << 30);
        c.memory_cache = std::env::var("SAMETRA_LOAD_MEMORY")
            .ok()
            .and_then(|m| m.trim_end_matches('M').parse::<u64>().ok())
            .map_or(128 << 20, |m| m << 20);
        if std::env::var("SAMETRA_LOAD_NO_DISK").is_ok() {
            c.disk_cache = None;
            c.memory_db = 64 << 30;
        }
    })
    .await;
    let rss0 = rss_mib();
    // made and ingested a fifth at a time, so the benchmark itself holds little:
    // the RSS is the node's
    let keys: Vec<Keys> = (0..500).map(|_| Keys::generate()).collect();
    let step = total / 5;
    let mut done = 0;
    let mut evs: Vec<(Id, H32)> = Vec::with_capacity(total);
    for c in 0..5 {
        let chunk = history_par_from(c * step, step, &keys);
        evs.extend(chunk.iter().map(|e| (e.id, e.pubkey)));
        let t = Instant::now();
        for e in chunk.iter() {
            a.node.ingest(e.clone(), ORIGIN_P2P, false).unwrap();
        }
        drop(chunk);
        let d = t.elapsed();
        let tf = Instant::now();
        a.node.store.lock().flush();
        done += step;
        eprintln!(
            "ingest at {done:>7}: {} ({:?}/event); index commit {:?}; RSS {:.0} MiB",
            per_sec(step, d),
            d / step as u32,
            tf.elapsed(),
            rss_mib()
        );
    }
    let (cached, budget, _) = a.node.store.lock().memory();
    eprintln!(
        "memory: RSS grew {:.0} MiB for {total} events (anonymous: {:.0} MiB); the cache holds {} MiB of a {} MiB budget",
        rss_mib() - rss0,
        anon_mib(),
        cached >> 20,
        budget >> 20,
    );

    // reads at full size, through the API
    let mut feed = vec![];
    for sort in ["top", "new"] {
        for _ in 0..20 {
            let t = Instant::now();
            let r: pb::Items = a
                .ok(
                    "feed",
                    &pb::FeedRequest {
                        sort: sort.into(),
                        ..Default::default()
                    },
                )
                .await;
            feed.push(t.elapsed());
            assert!(!r.items.is_empty());
        }
    }
    let mut search = vec![];
    for q in [
        "protein folding",
        "quantum lattice proof",
        "climate",
        "genome dataset survey",
    ] {
        for _ in 0..5 {
            let t = Instant::now();
            let r: pb::Items = a
                .ok(
                    "search",
                    &pb::SearchRequest {
                        query: q.into(),
                        ..Default::default()
                    },
                )
                .await;
            search.push(t.elapsed());
            assert!(!r.items.is_empty());
        }
    }
    let root = evs[0].0;
    let mut thread = vec![];
    for _ in 0..20 {
        let t = Instant::now();
        let _: pb::ThreadResponse = a.ok("thread", &id(&root)).await;
        thread.push(t.elapsed());
    }
    let t = Instant::now();
    let _: pb::InfoResponse = a.ok("info", &pb::Empty {}).await;
    let info = t.elapsed();
    eprintln!(
        "reads at {total}: feed p50 {:?} p99 {:?}; search p50 {:?} p99 {:?}; thread p50 {:?}; info {info:?}",
        pct(&mut feed, 0.5),
        pct(&mut feed, 0.99),
        pct(&mut search, 0.5),
        pct(&mut search, 0.99),
        pct(&mut thread, 0.5),
    );

    // the reputation model over everything, with ratings
    let raters: Vec<Keys> = (0..200).map(|_| Keys::generate()).collect();
    for (i, k) in raters.iter().enumerate().take(200) {
        for j in 0..10 {
            let (eid, pk) = evs[(i * 97 + j * 1013) % evs.len()];
            let r = k.sign(
                K_RATING,
                tags(&[
                    &["d", &format!("{}:quality", eid.hex())],
                    &["p", &pk.hex()],
                    &["e", &eid.hex()],
                    &["score", "0.8"],
                ]),
                String::new(),
            );
            a.node.ingest(r, ORIGIN_P2P, false).unwrap();
        }
    }
    let t = Instant::now();
    let _ = a.node.model();
    let model = t.elapsed();
    // a rating through the API rebuilds the model before it answers
    let mut rate = vec![];
    for (eid, _) in evs.iter().step_by(evs.len() / 10).take(10) {
        let t = Instant::now();
        let _: pb::Ack = a
            .ok(
                "rate",
                &pb::RateRequest {
                    score: 0.5,
                    event: eid.0.to_vec(),
                    ..Default::default()
                },
            )
            .await;
        rate.push(t.elapsed());
    }
    eprintln!(
        "reputation at {total} events, 2000 ratings: model build {model:?}; rate via API p50 {:?} max {:?}",
        pct(&mut rate, 0.5),
        pct(&mut rate, 1.0)
    );

    // a full store: the limit drops to 3/4 of its size; one eviction pass
    // (ranked by standing, over samples of the least used)
    {
        let mut st = a.node.store.lock();
        let (size, ..) = st.usage();
        st.set_limit(size * 3 / 4);
    }
    let ranking = a.node.ranking();
    let r = sametra_node::store::Retention { max_age: None };
    let t = Instant::now();
    let mut evicted = 0;
    let mut longest = Duration::ZERO;
    loop {
        let b = Instant::now();
        let (k, more) = a.node.store.lock().evict(&r, 2000, |s, e| ranking(s, e));
        longest = longest.max(b.elapsed());
        evicted += k;
        if !more {
            break;
        }
    }
    eprintln!(
        "eviction: {evicted} of {total} events forgotten in {:?}, in batches; the store locked {longest:?} at most",
        t.elapsed()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "benchmark"]
async fn http_under_concurrency() {
    let a = spawn(|_| {}).await;
    for e in history_par(20_000, 200) {
        a.node.ingest(e, ORIGIN_P2P, false).unwrap();
    }
    a.node.store.lock().flush();
    let a = Arc::new(a);
    for (label, clients, tool) in [
        ("info", 64usize, "info"),
        ("feed", 64, "feed"),
        ("post", 16, "post"),
    ] {
        let end = Instant::now() + Duration::from_secs(5);
        let tasks: Vec<_> = (0..clients)
            .map(|c| {
                let a = a.clone();
                tokio::spawn(async move {
                    let mut lat = vec![];
                    let mut i = 0;
                    while Instant::now() < end {
                        let t = Instant::now();
                        match tool {
                            "info" => {
                                let _: pb::InfoResponse = a.ok("info", &pb::Empty {}).await;
                            }
                            "feed" => {
                                let _: pb::Items = a.ok("feed", &pb::FeedRequest::default()).await;
                            }
                            _ => {
                                let _: pb::Ack = a
                                    .ok("post", &post(&format!("c{c} {i}"), &text(i, 40)))
                                    .await;
                            }
                        }
                        lat.push(t.elapsed());
                        i += 1;
                    }
                    lat
                })
            })
            .collect();
        let mut all = vec![];
        for t in tasks {
            all.extend(t.await.unwrap());
        }
        eprintln!(
            "http {label}: {clients} clients, {} over 5 s; p50 {:?} p99 {:?} max {:?}",
            per_sec(all.len(), Duration::from_secs(5)),
            pct(&mut all, 0.5),
            pct(&mut all, 0.99),
            pct(&mut all, 1.0)
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "benchmark"]
async fn gossip_and_sync_throughput() {
    let n = 20_000;
    let (a, b) = (spawn(|_| {}).await, spawn(|_| {}).await);
    b.connect(&a).await;
    let evs = history_par(n, 200);
    let last = evs[n - 1].id;
    let ids: Vec<Id> = evs.iter().map(|e| e.id).collect();
    let t = Instant::now();
    let an = a.node.clone();
    tokio::task::spawn_blocking(move || {
        for e in evs {
            an.ingest(e, ORIGIN_LOCAL, false).unwrap();
        }
    })
    .await
    .unwrap();
    let written = t.elapsed();
    let ok = eventually(Duration::from_secs(120), || b.has(&last)).await;
    let gossip = t.elapsed();
    let got = ids.iter().filter(|i| b.has(*i)).count();
    eprintln!(
        "gossip: {n} events written in {written:?}; at the peer: {got} after {gossip:?} ({}); last arrived: {ok}",
        per_sec(got, gossip)
    );
    // a newcomer catches up on all of it
    let c = spawn(|_| {}).await;
    let t = Instant::now();
    eprintln!("sync: connecting a newcomer");
    c.connect(&a).await;
    eprintln!("sync: connected after {:?}", t.elapsed());
    let mut ok = false;
    for _ in 0..60 {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let have = c.node.store.try_lock().map(|s| s.len());
        eprintln!("sync: at {:?} the newcomer has {have:?}", t.elapsed());
        if have.is_some_and(|h| h >= n) {
            ok = true;
            break;
        }
    }
    // (one lock at a time: holding two guards in one statement deadlocks)
    let have = c.node.store.lock().len();
    eprintln!(
        "sync: a newcomer reconciled {have} of {n} events in {:?} ({})",
        t.elapsed(),
        per_sec(have, t.elapsed())
    );
    assert!(ok);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "benchmark"]
async fn feed_parts() {
    let a = spawn(|_| {}).await;
    for e in history_par(20_000, 200) {
        a.node.ingest(e, ORIGIN_P2P, false).unwrap();
    }
    let m = a.node.model();
    let st = a.node.store.lock();
    let tops = st.top_level(5000);
    let t = Instant::now();
    let x: f64 = tops.iter().map(|e| m.near(&e.pubkey, &e.id)).sum();
    let near = t.elapsed();
    let t = Instant::now();
    let y: f64 = tops
        .iter()
        .map(|e| m.event(&e.id) + m.relevance(&e.id))
        .sum();
    let ev = t.elapsed();
    let t = Instant::now();
    let z: usize = tops.iter().map(|e| st.cited_by(&e.id)).sum();
    let cited = t.elapsed();
    let t = Instant::now();
    let w: usize = tops.iter().map(|e| st.replies_under(&e.id)).sum();
    let under = t.elapsed();
    eprintln!(
        "feed parts over {} topics: near {near:?}, event+relevance {ev:?}, cited_by {cited:?}, replies_under {under:?} ({x} {y} {z} {w})",
        tops.len()
    );
}

/// A newcomer syncing from one node that got its history directly (no gossip).
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "benchmark"]
async fn sync_from_one_node() {
    let n: usize = std::env::var("SYNC_N")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(20_000);
    let a = spawn(|_| {}).await;
    for e in history_par(n, 200) {
        a.node.ingest(e, ORIGIN_P2P, true).unwrap();
    }
    {
        let st = a.node.store.lock();
        let q = st.query(&Filter::default(), 1_000_000);
        let secs: std::collections::BTreeSet<u64> = q.iter().map(|e| e.created_at).collect();
        eprintln!(
            "sync from one node: A holds {}, a full query returns {} over {} distinct seconds",
            st.len(),
            q.len(),
            secs.len()
        );
    }
    let c = spawn(|_| {}).await;
    let t = Instant::now();
    c.connect(&a).await;
    for _ in 0..12 {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let have = c.node.store.lock().len();
        eprintln!(
            "sync from one node: at {:?} the newcomer has {have} of {n}",
            t.elapsed()
        );
        if have >= n {
            break;
        }
    }
}

/// Where `info` spends its time at scale.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "benchmark"]
async fn info_parts() {
    let a = spawn(|_| {}).await;
    for e in history_par(50_000, 200) {
        a.node.ingest(e, ORIGIN_P2P, false).unwrap();
    }
    a.node.store.lock().flush();
    for _ in 0..3 {
        let t = Instant::now();
        let _: pb::InfoResponse = a.ok("info", &pb::Empty {}).await;
        eprintln!("info at 50000: {:?}", t.elapsed());
    }
    let st = a.node.store.lock();
    let me = a.node.keys.pubkey;
    let t = Instant::now();
    let _ = st.query(
        &Filter {
            authors: Some(vec![me]),
            kinds: Some(vec![K_POST]),
            ..Default::default()
        },
        usize::MAX,
    );
    eprintln!("own posts: {:?}", t.elapsed());
    let t = Instant::now();
    let _ = st.query(
        &Filter {
            tags: vec![("p".into(), vec![me.into()])],
            ..Default::default()
        },
        4000,
    );
    eprintln!("mentions: {:?}", t.elapsed());
    let t = Instant::now();
    let _ = st.usage();
    let _ = st.memory();
    eprintln!("usage: {:?}", t.elapsed());
}
