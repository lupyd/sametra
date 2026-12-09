//! Threads at scale: a topic can hold thousands of threads, so a client reads a
//! thread a page at a time in the order it was written, and watches only the
//! threads it shows (`parents`: direct children only, never whole subtrees).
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

type Ws = WebSocketStream<BoxIo>;

/// The next frame, or None if nothing arrives within `wait`.
async fn next(ws: &mut Ws, wait: Duration) -> Option<pb::Frame> {
    loop {
        match tokio::time::timeout(wait, ws.next()).await {
            Err(_) => return None,
            Ok(Some(Ok(Message::Binary(b)))) => return Some(pb::decode(&b).unwrap()),
            Ok(Some(Ok(_))) => continue,
            _ => return None,
        }
    }
}

fn ids(items: &pb::Items) -> Vec<Vec<u8>> {
    items.items.iter().map(|i| i.id.clone()).collect()
}

#[tokio::test]
async fn a_thread_reads_in_order_a_page_at_a_time() {
    let n = spawn(|_| {}).await;
    let topic: pb::Ack = n.ok("post", &post("A busy topic", "go")).await;
    // 25 messages in one thread, one after another
    let mut sent = vec![];
    for i in 0..25 {
        let a: pb::Ack = n
            .ok("post", &reply(&topic.id, &format!("message {i}")))
            .await;
        sent.push(a.id);
    }
    let page = |after: &[u8], before: &[u8]| pb::FeedRequest {
        parent: topic.id.clone(),
        sort: "old".into(),
        limit: 10,
        after: after.to_vec(),
        before: before.to_vec(),
        ..Default::default()
    };
    let p1: pb::Items = n.ok("feed", &page(&[], &[])).await;
    assert_eq!(ids(&p1), sent[..10], "oldest first, as written");
    assert_eq!(p1.more, 15);
    let p2: pb::Items = n.ok("feed", &page(&sent[9], &[])).await;
    assert_eq!(ids(&p2), sent[10..20]);
    assert_eq!(p2.more, 5);
    let p3: pb::Items = n.ok("feed", &page(&sent[19], &[])).await;
    assert_eq!(ids(&p3), sent[20..]);
    assert_eq!(p3.more, 0, "the tail: nothing after it");
    // and back: the page before a post, still in order, with how many precede it
    let back: pb::Items = n.ok("feed", &page(&[], &sent[20])).await;
    assert_eq!(ids(&back), sent[10..20]);
    assert_eq!(back.more, 10);
    // newest first, continuing after the last one held
    let new: pb::Items = n
        .ok(
            "feed",
            &pb::FeedRequest {
                parent: topic.id.clone(),
                sort: "new".into(),
                limit: 3,
                ..Default::default()
            },
        )
        .await;
    assert_eq!(
        ids(&new),
        [sent[24].clone(), sent[23].clone(), sent[22].clone()]
    );
    // a shallow thread: the post and its count, not its 25 replies
    let t: pb::ThreadResponse = n
        .ok(
            "thread",
            &pb::IdRequest {
                id: topic.id.clone(),
                shallow: true,
                ..Default::default()
            },
        )
        .await;
    let root = t.root.unwrap();
    assert!(root.replies.is_empty());
    assert_eq!(root.reply_count, 25);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_hears_only_the_threads_it_watches() {
    let n = spawn(|_| {}).await;
    let a: pb::Ack = n.ok("post", &post("Topic A", "a")).await;
    let b: pb::Ack = n.ok("post", &post("Topic B", "b")).await;
    let first: pb::Ack = n.ok("post", &reply(&a.id, "first in A")).await;

    let mut ws = Dialer::new(&[]).unwrap().connect(&n.ws).await.unwrap();
    let watch = pb::Frame {
        type_pb: pb::F_REQ,
        sub_id: "view".into(),
        filters: vec![pb::Filter {
            kinds: vec![K_POST],
            parents: vec![a.id.clone()],
            since: now(),
            ..Default::default()
        }],
        ..Default::default()
    };
    ws.send(Message::binary(pb::encode(&watch))).await.unwrap();
    // stored matches, then the end of them
    while let Some(f) = next(&mut ws, Duration::from_secs(5)).await {
        if f.type_pb == pb::F_EOSE {
            break;
        }
    }

    // posts elsewhere: another topic, and a branch deeper inside A
    let _: pb::Ack = n.ok("post", &reply(&b.id, "in B")).await;
    let _: pb::Ack = n
        .ok("post", &reply(&first.id, "a branch under the first"))
        .await;
    // and one more message in A's own thread
    let more: pb::Ack = n.ok("post", &reply(&a.id, "second in A")).await;

    let mut heard = vec![];
    while let Some(f) = next(&mut ws, Duration::from_secs(2)).await {
        if f.type_pb == pb::F_EVENT {
            heard.push(Event::from_pb(f.event.unwrap()).unwrap().id);
        }
    }
    assert_eq!(
        heard,
        [Id(more.id.try_into().unwrap())],
        "only A's own thread: not B, not the branch under A's first message"
    );

    // watching top-level topics (the all-zero id): new topics only
    let topics = pb::Frame {
        type_pb: pb::F_REQ,
        sub_id: "topics".into(),
        filters: vec![pb::Filter {
            kinds: vec![K_POST],
            parents: vec![vec![0; 16]],
            since: now(),
            ..Default::default()
        }],
        ..Default::default()
    };
    ws.send(Message::binary(pb::encode(&topics))).await.unwrap();
    while let Some(f) = next(&mut ws, Duration::from_secs(5)).await {
        if f.type_pb == pb::F_EOSE {
            break;
        }
    }
    let c: pb::Ack = n.ok("post", &post("Topic C", "c")).await;
    let _: pb::Ack = n.ok("post", &reply(&c.id, "not a topic")).await;
    let mut topics_heard = vec![];
    while let Some(f) = next(&mut ws, Duration::from_secs(2)).await {
        if f.type_pb == pb::F_EVENT && f.sub_id == "topics" {
            topics_heard.push(Event::from_pb(f.event.unwrap()).unwrap().id);
        }
    }
    assert_eq!(topics_heard, [Id(c.id.try_into().unwrap())]);
}
