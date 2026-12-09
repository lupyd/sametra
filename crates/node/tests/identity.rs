//! People who use a node from their browser, with their own key: the node drafts
//! what to sign, the browser signs it, the node checks and relays it. The key,
//! not the node, is who they are, so they can use any node.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests fail by panicking"
)]
mod common;
use common::*;
use sametra_node::event::*;
use sametra_node::pb;
use std::time::Duration;

const T: Duration = Duration::from_secs(30);

/// A request as a browser elsewhere sends it: the Host header names a public
/// site, so the node treats it as remote (no localhost trust).
fn remote(tool: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    [
        format!(
            "POST /api/{tool} HTTP/1.1\r\nHost: sametra.example\r\n\
             Content-Type: application/x-protobuf\r\n{headers}Content-Length: {}\r\n\r\n",
            body.len()
        )
        .as_bytes(),
        body,
    ]
    .concat()
}

fn as_(k: &Keys) -> String {
    format!("Sametra-As: {}\r\n", k.npub())
}

/// Draft a write as `k`, sign it as the browser would, publish it. The ack.
async fn write_as(n: &TestNode, k: &Keys, tool: &str, req: &[u8]) -> pb::Ack {
    let r = n
        .raw(&remote(
            tool,
            &format!("{}Sametra-Draft: 1\r\n", as_(k)),
            req,
        ))
        .await;
    assert_eq!(r.status, 200, "draft {tool}: {}", r.text());
    let d: pb::Drafted = pb::decode(&r.body).unwrap();
    assert_eq!(d.bodies.len(), 1);
    let events = d
        .bodies
        .iter()
        .map(|b| pb::Event {
            body: b.clone(),
            sig: k.sign_body(b).to_vec(),
        })
        .collect();
    let r = n
        .raw(&remote(
            "publish",
            "",
            &pb::encode(&pb::PublishRequest { events }),
        ))
        .await;
    assert_eq!(r.status, 200, "publish: {}", r.text());
    let ack: pb::Ack = pb::decode(&r.body).unwrap();
    let drafted: pb::Ack = pb::decode(&d.response).unwrap();
    assert_eq!(
        ack.id, drafted.id,
        "the draft's id is the published event's id"
    );
    ack
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_browser_key_writes_through_any_node() {
    let a = spawn(|_| {}).await;
    let b = spawn(|_| {}).await;
    a.connect(&b).await;
    let me = Keys::generate();

    // a profile and a topic, through A
    write_as(
        &a,
        &me,
        "set_profile",
        &pb::encode(&pb::Profile {
            name: "Rosalind".into(),
            ..Default::default()
        }),
    )
    .await;
    let topic = write_as(
        &a,
        &me,
        "post",
        &pb::encode(&post("X-ray of DNA", "Photo 51.")),
    )
    .await;
    let id = Id(topic.id.clone().try_into().unwrap());
    let e = a.node.store.lock().get(&id).unwrap();
    assert_eq!(e.pubkey, me.pubkey, "signed by the person, not the node");
    assert_ne!(e.pubkey, a.node.keys.pubkey);

    // it reaches B, and the same person carries on there with the same key
    assert!(eventually(T, || b.has(&id)).await, "B has the post");
    let r = write_as(
        &b,
        &me,
        "post",
        &pb::encode(&reply(&id, "Follow-up from B.")),
    )
    .await;
    let rid = Id(r.id.try_into().unwrap());
    assert!(
        eventually(T, || a.has(&rid)).await,
        "A has the reply made through B"
    );
    assert_eq!(a.node.store.lock().get(&rid).unwrap().pubkey, me.pubkey);

    // A's owner answers; the person sees it in their notifications on B, with
    // their own read state; B's own read state is untouched
    let _: pb::Ack = a.ok("post", &reply(&id, "Nice result!")).await;
    let notes = |seen: u64| {
        remote(
            "notifications",
            &as_(&me),
            &pb::encode(&pb::NotificationsRequest {
                limit: 10,
                mark_read: true,
                seen_until: seen,
                ..Default::default()
            }),
        )
    };
    let mut got = pb::NotificationsResponse::default();
    for _ in 0..60 {
        let r = b.raw(&notes(0)).await;
        assert_eq!(r.status, 200, "{}", r.text());
        got = pb::decode(&r.body).unwrap();
        if got.unread > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(got.unread, 1, "the reply under their post");
    let later: pb::NotificationsResponse =
        pb::decode(&b.raw(&notes(now() + 10)).await.body).unwrap();
    assert_eq!(later.unread, 0, "seen_until is theirs");
    assert_eq!(
        b.node
            .notifications_read
            .load(std::sync::atomic::Ordering::Relaxed),
        0,
        "the node's own read state is not theirs to mark"
    );

    // reads answer for them: their post is "mine" for them, not for the node
    let feed = remote("feed", &as_(&me), &pb::encode(&pb::FeedRequest::default()));
    let items: pb::Items = pb::decode(&a.raw(&feed).await.body).unwrap();
    let it = items.items.iter().find(|i| i.id == topic.id).unwrap();
    assert!(it.mine && it.author_name == "Rosalind");
}

#[tokio::test]
async fn what_a_browser_key_cannot_do() {
    let n = spawn(|_| {}).await;
    let me = Keys::generate();
    let body = pb::encode(&post("t", "c"));

    // without a key to act for, a remote write is refused, as before
    assert_eq!(n.raw(&remote("post", "", &body)).await.status, 403);
    // acting for a key without asking for a draft: the node never signs for it
    assert_eq!(n.raw(&remote("post", &as_(&me), &body)).await.status, 403);
    // node-private tools stay with the node's owner, key or not
    let pin = pb::encode(&pb::IdRequest {
        id: vec![1; 16],
        ..Default::default()
    });
    let draft = format!("{}Sametra-Draft: 1\r\n", as_(&me));
    assert_eq!(n.raw(&remote("pin", &draft, &pin)).await.status, 403);
    assert_eq!(
        n.raw(&remote("memory_get", &as_(&me), &[])).await.status,
        403
    );
    // a malformed key
    assert_eq!(
        n.raw(&remote("feed", "Sametra-As: nope\r\n", &[]))
            .await
            .status,
        400
    );

    // a signature that doesn't match is refused, and nothing is kept
    let r = n.raw(&remote("post", &draft, &body)).await;
    let d: pb::Drafted = pb::decode(&r.body).unwrap();
    let other = Keys::generate();
    let forged = pb::PublishRequest {
        events: vec![pb::Event {
            body: d.bodies[0].clone(),
            sig: other.sign_body(&d.bodies[0]).to_vec(),
        }],
    };
    let r = n.raw(&remote("publish", "", &pb::encode(&forged))).await;
    assert_eq!(r.status, 400);
    assert!(r.text().contains("invalid"), "{}", r.text());
    let id: pb::Ack = pb::decode(&d.response).unwrap();
    assert!(!n.has(&Id(id.id.try_into().unwrap())));
}
