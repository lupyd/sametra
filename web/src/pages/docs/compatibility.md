---
layout: ../../layouts/Docs.astro
title: Compatibility & upgrades
description: The rules that keep Sametra's protocol stable for years. Old and new nodes share one network, and an upgrade never needs a flag day.
---

A Sametra network is never upgraded all at once. Some nodes will run versions years apart, and every one of them has to keep working with the rest. These rules make that possible. They bind every version of protocol 1, and they change only by adding to them.

## The promise

- **An event signed today verifies forever.** Every node will accept it, store it and pass it on, byte for byte, whatever version it runs.
- **Old nodes carry what new nodes write.** An event with fields, kinds or tags a node has never heard of is still checked, kept and relayed. The node just doesn't interpret what it doesn't know.
- **New nodes deploy one at a time.** A new feature is used with a peer only once that peer says it has the feature. Until then the new node speaks the old way.
- **Nothing is removed.** Field numbers, kinds, tag names, tools and protocol names are never reused for something else. Retired ones stay reserved.

## Events

```protobuf
message Event {
  bytes body = 1;  // an EventBody, exactly as signed
  bytes sig = 2;   // 64 bytes: BIP-340 over sha256("sametra/event/1\0" || body)
}
message EventBody {
  bytes pubkey = 1;  uint64 created_at = 2;  uint32 kind = 3;  repeated Tag tags = 4;
  bytes content = 5; string content_type = 6; uint32 millis = 7; uint32 key_type = 8;
  // fields 9 and up: added by later versions, in increasing order
}
```

**The signed bytes travel as they are.** The signature covers the body's bytes, not a re-encoding of the fields a node understands. A body is canonical: known fields in field-number order, unset ones left out, then any later fields, also in order. A node reads the fields it knows and keeps the rest as raw bytes. When it checks the signature, stores the event or passes it on, it writes the same bytes back. So a field added in 2030 survives a node built in 2026.

**Adding to an event** means adding a field to `EventBody` with the next free number. The new field must not change what the old fields mean to a node that ignores it. A change that would mislead old nodes is a new kind instead.

**The id** is a UUIDv7 made of the time and the digest ([Events](/docs/protocol#events)). Any change to the body, unknown fields included, changes the id and breaks the signature.

**Keys and signatures.** `key_type` 0, the default, is a 32-byte x-only secp256k1 key with BIP-340 signatures. A future scheme, such as a post-quantum one, gets a new `key_type`. A node that doesn't support a key type ignores the event without blaming the peer that sent it. Identities move to a new scheme by signing a link from the old key, never by changing what old keys mean.

**Kinds** are numbers and are never reused:

| range | meaning | storage |
|---|---|---|
| 0–9 999 | regular events (except 0 and 3, which are replaceable, as in Nostr) | kept |
| 10 000–19 999 | replaceable: one per author and kind | the newest kept |
| 20 000–29 999 | ephemeral | relayed, never stored |
| 30 000–39 999 | parameterized replaceable: one per author, kind and `d` tag | the newest kept |
| 40 000–49 999 | experimental, for applications | kept like regular events |

Kind 5 (a Nostr deletion request) is the one exception: it is refused, since everything on the network stays public. A node stores and relays every valid event whatever its kind, within its own retention rules. The range alone says how to keep it, so a kind invented later is handled correctly by nodes that predate it.

**Tags** are lists of values. Their first value is the name. A node ignores tag names it doesn't know but keeps them in the event. A tag name never changes meaning.

**Limits every node accepts**, at least: 64 KiB of content, 256 tags, 200-byte media types, and events dated up to 10 minutes ahead. A node may accept more. The protocol may raise these floors but never lower them.

## Between nodes

| piece | name | versioned by |
|---|---|---|
| requests (lookups, catch-up, search) | `/sametra/req/1` | protocol name; new fields within it |
| peer discovery | `/sametra/kad/1.0.0` | protocol name |
| gossip topics | `sametra/1/all`, `sametra/1/meta`, `sametra/1/t/<root>` | the `1` in the name |
| identify | agent `sametra/<version>` | node version, for operators |

- **Within a protocol, messages only grow.** New fields in `PeerRequest` and `PeerResponse` get new numbers. A node ignores fields it doesn't know.
- **Features.** Every `PeerResponse` lists the features the answering node supports (`features`). A node uses a feature that adds meaning to a request only with peers that listed it. An empty list means the protocol 1 baseline, which every node supports. Today's nodes list `base/1`. `peers` shows what each peer listed, and its software version.
- **A breaking change gets a new protocol name** (`/sametra/req/2`). Nodes offer both names side by side, and libp2p picks the newest one both ends know. The old name stays supported for at least two years after the new one ships.
- **New gossip topics** run beside the old ones. Nodes subscribe to both and pass events from one to the other until old nodes are gone.

**Accept, ignore, reject.** A node accepts what it can check and keep. It *ignores* what it can't handle: an unknown key type, something over its own limits, something outside what it follows. It never penalizes the peer for those. It *rejects* only what is provably wrong: a bad signature or a mismatched id. Only rejections count against a peer. So a newer node is never punished for being newer.

## For clients

- **The HTTP API** (`POST /api/<tool>`) and the relay's `Frame`s follow the same rules. Messages only gain fields, unknown fields are ignored, and tool names are never removed. A retired tool keeps answering for at least two years, or answers with an error that names its replacement.
- **The web app** ships inside the node, so it always matches the node that serves it.
- **Field numbers** of removed fields are marked `reserved` in `sametra.proto` and never reused.

## On disk

- **The event database and the file cache** are caches of what the network holds. A layout change rebuilds them (from the network and from use), never migrates them.
- **Identity** (`identity.key`) never changes format. Node state (`state.pb`) is protobuf and only gains fields. A newer node reads an older node's directory, and an older node reads a newer one's, ignoring what it doesn't know.

## Versions

The **node** has a version (`sametra --version`) and follows semantic versioning. The **protocol** is 1 and stays 1 for as long as these rules hold. Every change since protocol 1 began has been an addition. A protocol 2 would mean a rule above had to break. That would be announced at least a year ahead, and nodes would speak both protocols for at least two more.

The tests hold the promise down:
- **Golden events:** signed bytes checked into the repository have to verify, read and re-encode identically on every version.
- **A future node:** a simulated newer version sends events with unknown fields, kinds and tags, and requests with unknown fields. Today's nodes have to accept, store and relay them unchanged.
