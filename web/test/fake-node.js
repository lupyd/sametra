// A fake node behind fetch(): decodes protobuf requests, answers with protobuf.
import * as P from '../src/lib/proto/sametra.ts';
import { TOOLS, fromWire, toWire } from '../src/lib/api.js';
import { account, importKey } from '../src/lib/identity.js';

export function encode(type, obj) {
  return P[type].encode(P[type].fromPartial(obj)).finish();
}
export function decode(type, bytes) {
  return P[type].decode(bytes);
}

/** Install handlers { tool: (req) => resp | Error }. Returns the call log.
 *  Like a real node, a write asked for as a draft (Sametra-Draft) answers with
 *  the tool's reply inside a Drafted, and `publish` takes the signed events. */
export function fakeNode(handlers) {
  const calls = [];
  globalThis.fetch = async (url, opts) => {
    const tool = url.replace(/^\/api\//, '');
    const [rq, rs] = TOOLS[tool];
    // what the app sent, with ids as UUID strings again
    const req = fromWire(rq, decode(rq, new Uint8Array(opts.body)));
    calls.push({ tool, req, opts });
    const h = handlers[tool];
    let out;
    try {
      out = h ? await h(req) : {};
    } catch (e) {
      out = e;
    }
    if (out instanceof Error) return new Response(encode('Error', { message: out.message }), { status: 400 });
    if (opts.headers?.['Sametra-Draft'] === '1') {
      const response = encode(rs, toWire(rs, out));
      return new Response(encode('Drafted', { bodies: [new Uint8Array([1, 2, 3])], response }), { status: 200 });
    }
    if (tool === 'publish' && !h) return new Response(encode('Ack', { ok: true, count: 1 }), { status: 200 });
    return new Response(encode(rs, toWire(rs, out)), { status: 200 });
  };
  return calls;
}

/** The test person: signed in with a fixed key. */
export const KEY = importKey('11'.repeat(32));
export const signInAsTester = () => { account.value = KEY; };

/** A test event id (a UUID) from one character, e.g. U('a'). */
export const U = (c) => {
  const h = c.charCodeAt(0).toString(16).padStart(2, '0').repeat(16);
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
};

export const item = (o = {}) => ({
  id: U('a'), kind: 11, author: 'b'.repeat(64), author_name: 'Alice', author_is_agent: false, author_rep: 0,
  score: 0, ratings: 0, low_trust: false, title: 'A title', content: 'Body text', created_at: Math.floor(Date.now() / 1e3),
  parent: '', root: '', depth: 0, children: 0, refs: [], pinned: false, mine: false, reply_count: 0, replies: [], ...o,
});
