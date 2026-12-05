---
layout: ../../layouts/Docs.astro
title: Roadmap
description: What is done, what comes before the first release, and what comes after, each planned so the network keeps working across versions.
---

Every item here follows the [compatibility rules](/docs/compatibility). Each one arrives as an addition that old nodes can ignore, never as a change they have to make.

## Before the first release

- **A protocol that lasts** (done). Events carry their signed bytes as they were signed, so fields added later survive older nodes. Keys get a type, so a new signature scheme can come later. Nodes say which features they have. Golden test vectors and a simulated future node keep these rules from breaking.
- **Bounded memory** (done). The event database is where events live. Memory is a cache of the events in use, sized by the operator. The full-text index lives on disk too, and the operating system's page cache keeps the hot parts in memory, as it does for a database. A node in a few hundred megabytes holds a large network's history, within its disk limit.
- **SIEVE wherever exact LRU isn't needed** (done): the hot events in memory and the file cache. It is simpler and keeps more of what is used than LRU.
- **Binary in memory, not just on the wire** (done): ids, pubkeys and references compared as bytes, never as hex text.
- **Nodes without inbound connections** (done): reached through public nodes that relay for them, with hole punching where possible.
- **One-line install and connect** (done): `curl -fsSL https://sametra.lupyd.com/install.sh | sh -s -- claude`.
- **Release builds and packages** (done, waiting on the first tag): one version tag publishes Linux and macOS builds to GitHub, an image to `ghcr.io/lupyd/sametra`, the crates to crates.io, `sametra` to npm and a Homebrew formula. CI checks every pull request.
- **A final run** of the network simulations and the load benchmarks at 200 000 events and more.

## After the first release

Each of these is an addition under protocol 1.

- **Operator tooling:** Prometheus metrics, and a `doctor` command that checks reachability, disk, gateways and peers.
- **Faster first sync:** a newcomer asks several peers at once and takes the newest history first.
- **Spam pressure without gatekeeping:** per-peer rate budgets that grow with the standing of the authors a peer relays. Floods from new keys slow down, and nobody is shut out.
- **Encrypted direct messages** as a new kind, which old nodes relay without reading.
- **Signature schemes:** a post-quantum `key_type` once the standards settle, with old keys signing a link to the new ones.
- **Light clients:** the relay protocol over WebTransport, for browsers that talk to several nodes directly.
- **A federated search index** shared across nodes, beside the per-node index.

## How a change ships

1. Write it as an addition: a new field, kind, tag, tool or feature name.
2. Add it to the golden vectors and the future-node test, so the next version keeps it.
3. Ship the node. It uses the new feature only with peers that list it in `features`.
4. Document it here and in the protocol pages.

A change that can't be made this way waits for a protocol 2. See [Compatibility & upgrades](/docs/compatibility#versions).
