//! Compatibility across versions (see /docs/compatibility): today's nodes playing
//! host to a later version's traffic. Events with fields, kinds, tags and values
//! this version has never seen must be accepted, stored, gossiped, synced and
//! served byte for byte; requests with unknown fields must still be answered;
//! an unknown signature scheme is ignored, never blamed on the sender; and nodes
//! tell each other what they support.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests fail by panicking"
)]
mod common;
use common::*;
use futures_util::{SinkExt, StreamExt};
use sametra_node::event::*;
use sametra_node::pb;
use sametra_node::transport::{BoxIo, Dialer, Message, WebSocketStream};
use std::time::Duration;

const T: Duration = Duration::from_secs(15);

type Ws = WebSocketStream<BoxIo>;

async fn client(n: &TestNode) -> Ws {
    Dialer::new(&[]).unwrap().connect(&n.ws).await.unwrap()
}
async fn send_raw(ws: &mut Ws, bytes: Vec<u8>) {
    ws.send(Message::binary(bytes)).await.unwrap();
}
async fn recv(ws: &mut Ws) -> pb::Frame {
    loop {
        let m = tokio::time::timeout(T, ws.next())
            .await
            .expect("timed out waiting for relay")
            .unwrap()
            .unwrap();
        if let Message::Binary(b) = m {
            return pb::decode(&b).unwrap();
        }
    }
}
fn publish(e: &Event) -> Vec<u8> {
    pb::encode(&pb::Frame {
        type_pb: pb::F_PUBLISH,
        event: Some(e.to_pb()),
        ..Default::default()
    })
}

/// Field 99 of any message, as a later version might add it: a varint.
fn later_field() -> [u8; 3] {
    [0x98, 0x06, 0x2a] // key (99 << 3 | 0) = 792, value 42
}

/// An event a later version writes: a kind, tag names and value sizes this
/// version has never seen, and body fields numbered above the ones it knows.
fn from_the_future(k: &Keys, n: u8) -> Event {
    let mut later = vec![0x48, n]; // field 9, varint n
    later.extend([0xa2, 0x06, 6]); // field 100, 6 bytes
    later.extend(b"future");
    k.sign_event(
        Event {
            id: Id::default(),
            pubkey: k.pubkey,
            created_at: 0,
            kind: 45_001,
            tags: vec![
                vec!["z".into(), Value::Raw(vec![7; 20]), "new".into()],
                vec!["p".into(), Value::Raw(vec![9; 48])],
            ],
            content: vec![0, 1, 2, n],
            content_type: "application/x-protobuf; message=future.Thing".into(),
            sig: H64([0; 64]),
            key_type: 0,
            extra: later,
        },
        now_ms(),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn events_from_later_versions_travel_unchanged() {
    let (a, b) = (spawn(|_| {}).await, spawn(|_| {}).await);
    b.connect(&a).await;
    let k = Keys::generate();
    let future = from_the_future(&k, 1);
    let bytes = pb::encode(&future.to_pb());

    // a client publishes it to A: accepted
    let mut ws = client(&a).await;
    send_raw(&mut ws, publish(&future)).await;
    let r = recv(&mut ws).await;
    assert!(r.ok, "accepted: {}", r.message);

    // B gets it by gossip, and holds exactly the bytes that were signed
    assert!(eventually(T, || b.has(&future.id)).await, "gossiped to B");
    let held = b.node.store.lock().get(&future.id).unwrap().clone();
    assert_eq!(pb::encode(&held.to_pb()), bytes, "B keeps it byte for byte");
    assert!(held.validate().is_ok());
    // and serves the same bytes through the API
    let ev: pb::EventResponse = b.ok("event", &id(&future.id)).await;
    assert_eq!(ev.raw, bytes);

    // a newcomer catching up from B gets it too, unchanged (reconciliation)
    let c = spawn(|_| {}).await;
    c.connect(&b).await;
    assert!(eventually(T, || c.has(&future.id)).await, "synced to C");
    let synced = c.node.store.lock().get(&future.id).unwrap().clone();
    assert_eq!(pb::encode(&synced.to_pb()), bytes);

    // filters still find it by the parts this version knows
    let f = Filter {
        kinds: Some(vec![45_001]),
        tags: vec![("z".into(), vec![Value::Raw(vec![7; 20])])],
        ..Default::default()
    };
    assert_eq!(c.node.store.lock().query(&f, 10).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unknown_signature_scheme_is_ignored_not_blamed() {
    let a = spawn(|_| {}).await;
    let k = Keys::generate();
    let e = k.sign_event(
        Event {
            key_type: 7,
            ..from_the_future(&k, 2)
        },
        now_ms(),
    );
    let mut ws = client(&a).await;
    send_raw(&mut ws, publish(&e)).await;
    let r = recv(&mut ws).await;
    assert!(!r.ok);
    assert!(
        r.message.starts_with("unsupported:"),
        "not the sender's fault: {}",
        r.message
    );
    assert!(!a.has(&e.id), "not kept: this version cannot check it");
    // the connection is still good: the next event goes through
    let fine = k.sign(K_POST, tags(&[&["title", "still here"]]), "x".into());
    send_raw(&mut ws, publish(&fine)).await;
    assert!(recv(&mut ws).await.ok);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn requests_with_unknown_fields_are_answered() {
    let a = spawn(|_| {}).await;
    // the HTTP API: a later client's request, with a field this version lacks
    let mut body = pb::encode(&post("Later client", "with an extra field"));
    body.extend(later_field());
    let r = a
        .post_raw(
            "/api/post",
            &format!("Content-Type: application/x-protobuf\r\n{}", a.auth()),
            &body,
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    let ack: pb::Ack = pb::decode(&r.body).unwrap();
    assert!(a.has(&ack.id));
    // the relay: a later client's frame, likewise
    let mut ws = client(&a).await;
    let e = Keys::generate().sign(K_POST, vec![], "framed".into());
    let mut frame = publish(&e);
    frame.extend(later_field());
    send_raw(&mut ws, frame).await;
    assert!(recv(&mut ws).await.ok);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nodes_tell_each_other_what_they_support() {
    let (a, b) = (spawn(|_| {}).await, spawn(|_| {}).await);
    b.connect(&a).await;
    // catching up on connect is a request: its answer carries A's features
    let p2p = b.node.p2p.get().unwrap().clone();
    let a_id = a.node.p2p.get().unwrap().peer_id;
    assert!(
        eventually(T, || p2p.supports(&a_id, "base/1")).await,
        "B learned what A supports"
    );
    assert!(!p2p.supports(&a_id, "not/a-feature"));
    let peers: pb::PeersResponse = b.ok("peers", &pb::Empty {}).await;
    let pa = &peers.peers[0];
    assert!(pa.features.contains(&"base/1".to_string()), "{pa:?}");
    assert!(
        eventually(T, || {
            b.node
                .peer_list()
                .first()
                .is_some_and(|p| p.agent.starts_with("sametra/"))
        })
        .await,
        "and which software it runs"
    );
}
