//! Golden events: signed bytes made by protocol 1 nodes, checked into the
//! repository. Every later version must read them, verify them and write them
//! back byte for byte (see /docs/compatibility). Never change these vectors; add
//! new ones.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests"
)]
use sametra_proto::event::*;
use sametra_proto::pb;

/// A fixed key, so the vectors can be made again (their signatures differ each
/// time: BIP-340 mixes in randomness; any valid one will do).
fn key() -> Keys {
    Keys::from_secret(&[0x11; 32]).unwrap()
}

/// 2026-01-01T00:00:00.123Z
const MS: u64 = 1_767_225_600_123;

fn make() -> Vec<(&'static str, Event)> {
    let k = key();
    let root = Id::from_hex("019b77a0-0000-7000-8000-000000000001").unwrap();
    let post = k.sign_event(
        Event {
            id: Id::default(),
            pubkey: k.pubkey,
            created_at: 0,
            kind: K_POST,
            tags: parse_tags(vec![
                vec!["e".into(), root.hex(), "".into(), "root".into()],
                vec!["e".into(), root.hex(), "".into(), "reply".into()],
                vec!["p".into(), "ab".repeat(32)],
                vec!["title".into(), "Primes".into()],
            ]),
            content: "Every group of prime order is *cyclic*.".into(),
            content_type: String::new(),
            sig: H64([0; 64]),
            key_type: 0,
            extra: vec![],
        },
        MS,
    );
    let mut later = vec![0x48, 0x07]; // field 9, varint 7
    later.extend([0xa2, 0x06, 6]); // field 100, 6 bytes
    later.extend(b"future");
    let future = k.sign_event(
        Event {
            id: Id::default(),
            pubkey: k.pubkey,
            created_at: 0,
            kind: 45_001,
            tags: vec![
                vec!["z".into(), Value::Raw(vec![7; 20]), "new".into()],
                vec!["p".into(), Value::Raw(vec![9; 48])],
            ],
            content: vec![0, 1, 2, 3],
            content_type: "application/x-protobuf; message=future.Thing".into(),
            sig: H64([0; 64]),
            key_type: 0,
            extra: later,
        },
        MS + 1,
    );
    let other_scheme = k.sign_event(
        Event {
            key_type: 7,
            ..post.clone()
        },
        MS + 2,
    );
    vec![
        ("post", post),
        ("future", future),
        ("key_type 7", other_scheme),
    ]
}

/// (name, encoded Event, id)
const GOLDEN: &[(&str, &str, &str)] = &[
    (
        "post",
        "0ae0010a204f355bdcb7cc0af728ef3cceb9615d90684bb5b2ca5f859ab0f0b704075871aa1080f2d6ca06180b22230a030a01650a121210019b77a00000700080000000000000010a000a060a04726f6f7422240a030a01650a121210019b77a00000700080000000000000010a000a070a057265706c7922290a030a01700a221220abababababababababababababababababababababababababababababababab22130a070a057469746c650a080a065072696d65732a2745766572792067726f7570206f66207072696d65206f72646572206973202a6379636c69632a2e387b12408567ada13093b4f8b7719d7e06884f01df7700c9712059aef95adc1889f24b853d74c95bdd621cbf15d24aeb3023a9fa7f884df804efeb57131eec65570b6416",
        "019b76da-a87b-7c57-849c-89afabcb63bf",
    ),
    (
        "future",
        "0ace010a204f355bdcb7cc0af728ef3cceb9615d90684bb5b2ca5f859ab0f0b704075871aa1080f2d6ca0618c9df0222240a030a017a0a16121407070707070707070707070707070707070707070a050a036e657722390a030a01700a3212300909090909090909090909090909090909090909090909090909090909090909090909090909090909090909090909092a0400010203322c6170706c69636174696f6e2f782d70726f746f6275663b206d6573736167653d6675747572652e5468696e67387c4807a2060666757475726512403da02d84a7931f59a906c8fa719e163438896d5620cef25897bdd23a5baf6374a4c8e8d2ad2f000da372bcd24425bdac14f5e058fe303372cb7110ac17ff0bab",
        "019b76da-a87c-70f2-a0f7-d21d9458c054",
    ),
    (
        "key_type 7",
        "0ae2010a204f355bdcb7cc0af728ef3cceb9615d90684bb5b2ca5f859ab0f0b704075871aa1080f2d6ca06180b22230a030a01650a121210019b77a00000700080000000000000010a000a060a04726f6f7422240a030a01650a121210019b77a00000700080000000000000010a000a070a057265706c7922290a030a01700a221220abababababababababababababababababababababababababababababababab22130a070a057469746c650a080a065072696d65732a2745766572792067726f7570206f66207072696d65206f72646572206973202a6379636c69632a2e387d400712404f862bf61661d00b5119a947c72903f19417fb966f6d7994175c0d2db2243c46d86e7b9769d4b45146863d900c89f50ccbc0abcc8b4b3aa8be2f7a3d28e57a11",
        "019b76da-a87d-7bb2-8753-09091a7315ad",
    ),
];

#[test]
#[ignore = "prints the vectors; run once when adding one"]
fn print_golden_vectors() {
    for (name, e) in make() {
        println!(
            "(\"{name}\", \"{}\", \"{}\"),",
            hex::encode(pb::encode(&e.to_pb())),
            e.id.hex()
        );
    }
}

#[test]
fn golden_events_read_verify_and_write_back_unchanged() {
    assert!(!GOLDEN.is_empty());
    for (name, bytes, id) in GOLDEN {
        let bytes = hex::decode(bytes).unwrap();
        let e =
            Event::from_pb(pb::decode(&bytes).unwrap()).unwrap_or_else(|| panic!("{name}: reads"));
        assert_eq!(e.id.hex(), *id, "{name}: id");
        assert_eq!(
            pb::encode(&e.to_pb()),
            bytes,
            "{name}: written back unchanged"
        );
        match *name {
            "key_type 7" => assert_eq!(e.validate(), Err("unsupported: key type")),
            _ => assert_eq!(e.validate(), Ok(()), "{name}: verifies"),
        }
    }
    let by = |n: &str| {
        let (_, b, _) = GOLDEN.iter().find(|(x, _, _)| *x == n).unwrap();
        Event::from_pb(pb::decode(&hex::decode(b).unwrap()).unwrap()).unwrap()
    };
    let post = by("post");
    assert_eq!(post.kind, K_POST);
    assert_eq!(post.created_at, MS / 1000);
    assert_eq!(post.id.ms(), MS);
    assert_eq!(post.tag("title"), Some("Primes"));
    assert_eq!(post.keys("p").next(), Some(H32([0xab; 32])));
    assert_eq!(post.parent(), post.root());
    assert_eq!(post.text(), "Every group of prime order is *cyclic*.");
    // a later version's event: what this version doesn't know is kept, not lost
    let future = by("future");
    assert_eq!(future.kind, 45_001);
    assert_eq!(future.values("z").next(), Some(&Value::Raw(vec![7; 20])));
    assert_eq!(future.values("p").next(), Some(&Value::Raw(vec![9; 48])));
    assert_eq!(
        future.keys("p").next(),
        None,
        "not a key this version knows"
    );
    assert!(future.extra.ends_with(b"future"));
}
