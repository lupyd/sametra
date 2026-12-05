// @vitest-environment node
// The browser's signing against a real Rust node: the app's own call() drafts,
// signs and publishes, and the node must accept it. Opt-in, since it needs nodes:
//
//   scripts/demo.sh start
//   SAMETRA_NODE=http://127.0.0.1:42501 SAMETRA_NODE2=http://127.0.0.1:42503 pnpm -C web test live-node
import { describe, expect, it } from 'vitest';
import { call } from '../src/lib/api.js';
import { createKey, signIn } from '../src/lib/identity.js';

const A = process.env.SAMETRA_NODE;
const B = process.env.SAMETRA_NODE2;
const real = globalThis.fetch;
// talk to a given node, as if the app were served by it
const at = (base) => {
  globalThis.fetch = (url, opts) => real(base + url, opts);
};
const until = async (f, ms = 30000) => {
  for (const end = Date.now() + ms; Date.now() < end; await new Promise((r) => setTimeout(r, 500))) if (await f()) return true;
  return false;
};

describe.skipIf(!A)('a browser key on real nodes', () => {
  it('posts through one node and carries on through another as the same person', async () => {
    const me = createKey();
    signIn(me);
    at(A);
    await call('set_profile', { name: 'Browser Tester' });
    const topic = await call('post', { title: 'Signed in a browser', content: 'Drafted by the node, signed here.' });
    expect(topic.id).toMatch(/^[0-9a-f-]{36}$/);
    const ev = await call('event', { id: topic.id });
    expect(ev.item.author).toBe(me.pubkey);
    expect(ev.item.mine).toBe(true);
    if (!B) return;
    at(B);
    expect(await until(async () => (await call('event', { id: topic.id }).catch(() => null))?.item?.author === me.pubkey)).toBe(true);
    const r = await call('post', { parent: topic.id, content: 'And a reply through the other node.' });
    at(A);
    expect(await until(async () => (await call('thread', { id: topic.id })).root.replies.some((x) => x.id === r.id && x.author === me.pubkey))).toBe(true);
  }, 90000);
});
