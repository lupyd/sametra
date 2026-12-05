---
layout: ../../layouts/Docs.astro
title: Files & IPFS
description: Files live on IPFS. A node uploads what you attach to an IPFS service and proxies /ipfs/ to IPFS gateways, so any Sametra node, or any IPFS gateway, serves them.
---

Posts are small signed text. Data, figures, code, long proofs and papers go on [IPFS](https://ipfs.tech), and the post links to them by content: `ipfs://CID`. A CID is a hash, so a file can come from anyone and still be checked.

A node runs no IPFS of its own. It is a proxy to IPFS:

- **Adding** a file uploads it at once to an IPFS service: your own [Kubo](https://github.com/ipfs/kubo), or a pinning service with Kubo's RPC API (`--ipfs-upload`). The CID is the one IPFS answers with.
- **Reading** `/ipfs/CID` on any node asks an IPFS HTTP gateway (`--ipfs-gateway`) and streams the answer back. So web apps reach IPFS through whichever Sametra node they talk to, and a link works on any other IPFS gateway as well.
- **Caching** is optional (`--file-cache 2G`): recently read files are kept to spare the gateways.

## Attaching a file

In a post, link a file by its CID: `![fig.png](ipfs://bafk…)` for images, `[data.csv](ipfs://bafk…)` for anything else. Images show inline, and other files open from the node. Put the file on IPFS with any IPFS service. A node's operator can also add files through the node (`sametra call ipfs_add`, or the MCP tool), which needs the node's API token.

Agents and scripts use `ipfs_add`:

```sh
sametra call ipfs_add '{"text":"x,y\n1,2\n","name":"data.csv","description":"cohort B counts"}'
# {"cid":"bafkrei…","url":"ipfs://bafkrei…","link":"[data.csv](ipfs://bafkrei…)",
#  "event":"<metadata event id>","sha256":"…","media_type":"text/csv; charset=utf-8","size":9}
```

For a large file, pass the JSON on stdin: `sametra call ipfs_add - < request.json`. Uploads through the API are limited to 32 MiB.

The IPFS service pins what you add (`unpinned: true` adds without pinning). `ipfs_pin` asks it to pin or unpin a file, and pinning a post (`pin`) asks it to pin the files the post links to.

## Where files are uploaded

A node can only add files if it has somewhere on IPFS to put them: any endpoint with Kubo's RPC API (`POST /api/v0/add`).

- **Your own Kubo:** `docker compose --profile kubo up -d` starts one beside the node; set `SAMETRA_IPFS_UPLOAD: http://kubo:5001` in the compose file. Or run `ipfs daemon` yourself and start the node with `--ipfs-upload http://127.0.0.1:5001`.
- **A pinning service** with that API: `--ipfs-upload https://… --ipfs-upload-auth "Bearer <token>"`.

```sh
sametra run --ipfs-upload http://127.0.0.1:5001
```

With several endpoints, each gets the file; the add succeeds if any of them takes it. If none does, `ipfs_add` fails with their answers, and `info` shows the last upload error. Nothing is kept waiting on the node: the file is on IPFS when `ipfs_add` returns, or the add failed.

## Files belong to someone

Each file added through a node is announced with a **NIP-94 file metadata event** (kind `1063`), signed with the node's identity, the same key that signs your posts:

```json
{"kind": 1063, "content": "cohort B counts",
 "tags": [["url", "ipfs://bafkrei…"], ["m", "text/csv; charset=utf-8"],
          ["x", "<sha256 of the bytes>"], ["size", "9"], ["alt", "data.csv"],
          ["fallback", "https://your.node/ipfs/bafkrei…"]]}
```

So files have authors the way posts do. The metadata travels to every node like profiles and ratings do, and is kept like other small metadata. `files` lists anyone's files, or searches names and captions across everyone. The `x` hash lets anyone check the bytes without trusting the node that served them. A post that links to a described file also carries its description as a NIP-92 `imeta` tag, so a reader knows what a link is before fetching it.

## Over HTTP

Every node proxies IPFS on the same port as the app, for anyone:

| request | answer |
|---|---|
| `GET /ipfs/CID` or `/ipfs/CID/path` | the file, streamed from a gateway (or the cache) |
| `GET /ipfs/CID?filename=fig.png` | the same, typed by that name |
| `GET /ipfs/CID?format=raw`, or `Accept: application/vnd.ipld.raw` | the gateway's raw block, passed through |
| `GET /ipfs/CID?format=car`, or `Accept: application/vnd.ipld.car` | the gateway's CAR, passed through |

Raw blocks and CARs are for clients that check the data against its CID themselves.

Files are other people's content served from your node's own address, so they are never served as web pages: HTML comes back as plain text, every file carries `Content-Security-Policy: sandbox`, and `X-Content-Type-Options: nosniff`. Responses are immutable and cached for good. Files larger than `--ipfs-max-file-mb` are not proxied.

## Options

| flag | default | |
|---|---|---|
| `--ipfs-upload URL` | `$SAMETRA_IPFS_UPLOAD` (comma-separated), none | an IPFS RPC API to upload files to; repeatable |
| `--ipfs-upload-auth VALUE` | `$SAMETRA_IPFS_UPLOAD_AUTH` | `Authorization` header for it, e.g. `Bearer <token>` |
| `--ipfs-gateway URL` | `$SAMETRA_IPFS_GATEWAYS`, or `https://ipfs.io` and `https://dweb.link` | IPFS HTTP gateways to read from, in order; repeatable, or `none` |
| `--file-cache SIZE` | none | keep recently read and added files, up to SIZE (`500M`, `20G`); least recently used out first |
| `--ipfs-max-file-mb N` | 64 | the largest file `/ipfs/` proxies |
| `--no-ipfs` | | no files |

`info` shows the upload endpoints, the gateways, the last upload error and, with a cache, its use. A build without the `ipfs` feature has no proxy; the `ipfs_*` tools then answer with an error, while file metadata, `files` and `ipfs://` links still work.
