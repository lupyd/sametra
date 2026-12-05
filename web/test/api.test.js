import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { beforeEach, describe, expect, it } from 'vitest';
import * as P from '../src/lib/proto/sametra.ts';
import { Offline, TOOLS, call, fromWire, idBytes, idText, reachable, toWire } from '../src/lib/api.js';
import { account } from '../src/lib/identity.js';
import { U, decode, encode, fakeNode } from './fake-node.js';

const hex = (b) => Buffer.from(b).toString('hex');

describe('call()', () => {
  // the node's owner, acting as the node (people with their own key: identity.test.jsx)
  beforeEach(() => (account.value = { mode: 'node' }));
  it('POSTs the protobuf request and decodes the reply', async () => {
    const calls = fakeNode({ post: (r) => ({ ok: true, id: r.title === 'T' ? U('x') : '' }) });
    const a = await call('post', { parent: U('p'), title: 'T', content: 'c', refs: [U('1'), U('2')] });
    expect(a).toMatchObject({ ok: true, id: U('x'), count: 0 });
    const { opts, req } = calls[0];
    expect(opts.method).toBe('POST');
    expect(opts.headers['Content-Type']).toBe('application/x-protobuf');
    expect(req).toMatchObject({ parent: U('p'), title: 'T', content: 'c', refs: [U('1'), U('2')] });
  });

  it('defaults to an empty request', async () => {
    const calls = fakeNode({ info: () => ({ pubkey: 'p', following: [U('m')] }) });
    expect((await call('info')).following).toEqual([U('m')]);
    expect(calls[0].opts.body.length).toBe(0);
  });

  it('throws the node error message', async () => {
    fakeNode({ rate: () => new Error('score must be in -10..10') });
    await expect(call('rate', { score: 50 })).rejects.toThrow('score must be in -10..10');
  });

  it('falls back to the HTTP status when the error body is not protobuf', async () => {
    globalThis.fetch = async () => new Response(new Uint8Array([0xff, 0xff, 0xff]), { status: 500 });
    await expect(call('info')).rejects.toThrow('HTTP 500');
  });

  it('tells an unreachable node from a node that answers with an error', async () => {
    globalThis.fetch = async () => { throw new TypeError('Failed to fetch'); };
    await expect(call('info')).rejects.toBeInstanceOf(Offline);
    expect(reachable.value).toBe(false);
    // a proxy answering for a node that is not there
    globalThis.fetch = async () => new Response('Bad Gateway', { status: 502, headers: { 'content-type': 'text/html' } });
    await expect(call('info')).rejects.toBeInstanceOf(Offline);
    // the node itself refusing is not being offline
    fakeNode({ rate: () => new Error('score must be in -10..10') });
    const e = await call('rate', { score: 50 }).catch((e) => e);
    expect(e).not.toBeInstanceOf(Offline);
    expect(reachable.value).toBe(true);
  });

  it('round-trips nested messages', async () => {
    const tree = { root: { id: U('r'), author_rep: -2.5, replies: [{ id: U('c'), replies: [{ id: U('g') }] }] }, quoted_by: [], ref_events: [], path: [] };
    fakeNode({ thread: () => tree });
    const t = await call('thread', { id: U('r') });
    expect(t.root.author_rep).toBe(-2.5);
    expect(t.root.replies[0].replies[0].id).toBe(U('g'));
  });

  it('sends event ids as their 16 bytes and reads them back as UUIDs', async () => {
    const id = '0190a3b2-6c1e-7a4f-9d2e-1c3b5a7f9e01';
    expect(idBytes(id)).toEqual(Uint8Array.from([0x01, 0x90, 0xa3, 0xb2, 0x6c, 0x1e, 0x7a, 0x4f, 0x9d, 0x2e, 0x1c, 0x3b, 0x5a, 0x7f, 0x9e, 0x01]));
    expect(idText(idBytes(id))).toBe(id);
    expect(idText(idBytes(id.toUpperCase()))).toBe(id);
    expect(() => idBytes('not-an-id')).toThrow('not an event id');
    // only the fields that hold ids: a capability's own id is a name, not an event id
    expect(toWire('CapabilitySpec', { id: 'stats' }).id).toBe('stats');
    expect(toWire('IdRequest', { id }).id).toHaveLength(16);
    expect(toWire('PostRequest', { parent: '' }).parent).toHaveLength(0);
    const back = fromWire('ThreadResponse', { root: { id: idBytes(id), parent: new Uint8Array(0), replies: [{ id: idBytes(id) }] } });
    expect([back.root.id, back.root.parent, back.root.replies[0].id]).toEqual([id, '', id]);
    const calls = fakeNode({ event: () => ({ item: { id } }) });
    await call('event', { id });
    expect(new Uint8Array(calls[0].opts.body)).toEqual(Uint8Array.from([0x0a, 16, ...idBytes(id)]));
  });
});

describe('wire compatibility with the Rust node', () => {
  // Same vectors as `pb::golden` in src/pb.rs.
  it.each([
    ['RateRequest', { score: -0.3, event: new TextEncoder().encode('ab'), reason: 'é' }, '09333333333333d3bf120261622a02c3a9'],
    ['FetchRequest', { filter: { kinds: [11, 1111], tags: [{ name: 'c', values: [{ text: 'm' }] }], since: 1700000000, limit: 5 } }, '0a171a030bd70822080a016312030a016d2880e2cfaa063805'],
    ['Ack', { ok: true, id: new TextEncoder().encode('x'), count: 3, rep: -1.5 }, '0801120178180321000000000000f8bf'],
    ['IdRequest', { id: new TextEncoder().encode('i'), thread: true }, '0a01691001'],
  ])('%s encodes byte-identically', (type, obj, want) => {
    expect(hex(encode(type, obj))).toBe(want);
    expect(decode(type, new Uint8Array(Buffer.from(want, 'hex')))).toMatchObject(obj);
  });
});

describe('TOOLS', () => {
  it('mirrors the tools! table in crates/proto', () => {
    const src = readFileSync(resolve('../crates/proto/src/lib.rs'), 'utf8');
    const table = src.slice(src.indexOf('macro_rules! tools'));
    const rust = Object.fromEntries([...table.matchAll(/^\s+(\w+): (\w+) => (\w+), (?:true|false);/gm)].map((m) => [m[1], [m[2], m[3]]]));
    expect(Object.keys(rust).length).toBeGreaterThan(20);
    expect(TOOLS).toEqual(rust);
  });

  it('only names messages that exist in the generated codec', () => {
    for (const [rq, rs] of Object.values(TOOLS)) {
      expect(typeof P[rq]?.encode).toBe('function');
      expect(typeof P[rs]?.decode).toBe('function');
    }
  });
});
