// People with their own key: it stays in the browser; the node drafts, the
// browser signs, the node publishes.
import { render } from 'preact';
import { act } from 'preact/test-utils';
import { schnorr } from '@noble/curves/secp256k1.js';
import { sha256 } from '@noble/hashes/sha2.js';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import App from '../src/components/App.jsx';
import { NeedsSignIn, call, signInWanted } from '../src/lib/api.js';
import {
  account, createKey, importKey, markSeen, nsecOf, parseSecret, seenUntil, signBody, signIn, signOut, wordsOf,
} from '../src/lib/identity.js';
import { navigate } from '../src/lib/router.js';
import { info, me, toast } from '../src/lib/state.js';
import { U, decode, encode, item } from './fake-node.js';

const hex = (b) => Buffer.from(b).toString('hex');
const DOMAIN = new TextEncoder().encode('sametra/event/1\0');
const digest = (body) => sha256(new Uint8Array([...DOMAIN, ...body]));

beforeEach(() => {
  localStorage.clear();
  signInWanted.value = false;
  // background refreshes (signing in starts one) never reach a real network
  globalThis.fetch = async () => new Response(encode('Ack', {}), { status: 200 });
});

describe('keys', () => {
  it('a new key saves as nsec and comes back as the same identity', () => {
    const a = createKey();
    expect(a.npub).toMatch(/^npub1/);
    expect(nsecOf(a)).toMatch(/^nsec1/);
    const b = importKey(nsecOf(a));
    expect(b.pubkey).toBe(a.pubkey);
    expect(importKey(hex(a.sk)).pubkey).toBe(a.pubkey); // 64 hex digits work too
  });

  it('the key reads back from its 24 words, however they were written down', () => {
    const a = createKey();
    const w = wordsOf(a);
    expect(w).toHaveLength(24);
    expect(importKey(w.join(' ')).pubkey).toBe(a.pubkey);
    // numbered, on lines, in capitals: as people copy them
    const listed = w.map((x, i) => `${i + 1}. ${x.toUpperCase()}`).join('\n');
    expect(importKey(listed).pubkey).toBe(a.pubkey);
    expect(() => importKey(w.slice(0, 23).join(' '))).toThrow(/24 words; that was 23/);
    expect(() => importKey([...w.slice(0, 23), 'zzzz'].join(' '))).toThrow(/zzzz/);
    // (a swapped pair fails the checksum for this key; with 8 checksum bits, a
    // random key's swap would pass 1 time in 256)
    const fixed = wordsOf(importKey('11'.repeat(32)));
    expect(() => importKey([fixed[1], fixed[0], ...fixed.slice(2)].join(' '))).toThrow(/wrong or out of order/);
  });

  it('says what is wrong with what was pasted', () => {
    expect(() => parseSecret('hello')).toThrow(/nsec1/);
    expect(() => parseSecret(createKey().npub)).toThrow(/public key/);
    expect(() => parseSecret('0'.repeat(64))).toThrow(/valid/);
  });

  it('signs the digest of the drafted body, as the node verifies it', () => {
    const a = createKey();
    const body = new Uint8Array([1, 2, 3, 250]);
    const sig = signBody(a.sk, body);
    expect(sig.length).toBe(64);
    expect(schnorr.verify(sig, digest(body), Buffer.from(a.pubkey, 'hex'))).toBe(true);
    expect(schnorr.verify(sig, digest(new Uint8Array([1, 2, 3])), Buffer.from(a.pubkey, 'hex'))).toBe(false);
  });

  it('signing in keeps the key in this browser; signing out forgets it', () => {
    const a = createKey();
    signIn(a);
    expect(localStorage.getItem('sametra.key')).toBe(nsecOf(a));
    signOut();
    expect(localStorage.getItem('sametra.key')).toBe(null);
    expect(account.value).toBe(null);
  });

  it('read state is per key', () => {
    markSeen('aa', 100);
    markSeen('aa', 50); // never goes back
    expect(seenUntil('aa')).toBe(100);
    expect(seenUntil('bb')).toBe(0);
  });
});

/** A fake node that drafts: returns the request it got and lets a test answer. */
function draftingNode() {
  const log = [];
  globalThis.fetch = async (url, opts) => {
    const tool = url.replace(/^\/api\//, '');
    log.push({ tool, headers: opts.headers, body: new Uint8Array(opts.body) });
    if (opts.headers['Sametra-Draft'] === '1') {
      const response = encode('Ack', { ok: true, id: new Uint8Array(16).fill(7) });
      return new Response(encode('Drafted', { bodies: [new Uint8Array([9, 9, 9])], response }), { status: 200 });
    }
    if (tool === 'publish') return new Response(encode('Ack', { ok: true, count: 1 }), { status: 200 });
    if (tool === 'notifications') {
      return new Response(encode('NotificationsResponse', { unread: 0, notifications: [{ reason: 'reply', item: { created_at: 1234 } }] }), { status: 200 });
    }
    return new Response(encode('Items', {}), { status: 200 });
  };
  return log;
}

describe('call() with your own key', () => {
  afterEach(() => (account.value = null));

  it('writes are drafted by the node, signed here, then published', async () => {
    const a = createKey();
    signIn(a);
    const log = draftingNode();
    const ack = await call('post', { title: 'T', content: 'c' });
    expect(ack.ok).toBe(true);
    const writes = log.filter((l) => l.tool === 'post' || l.tool === 'publish');
    expect(writes.map((l) => l.tool)).toEqual(['post', 'publish']);
    expect(writes[0].headers['Sametra-As']).toBe(a.pubkey);
    const pub = decode('PublishRequest', writes[1].body);
    expect(pub.events).toHaveLength(1);
    expect([...pub.events[0].body]).toEqual([9, 9, 9]);
    expect(schnorr.verify(pub.events[0].sig, digest(new Uint8Array([9, 9, 9])), Buffer.from(a.pubkey, 'hex'))).toBe(true);
    expect(writes[1].headers['Sametra-As']).toBeUndefined(); // the signature speaks for itself
  });

  it('reads say who is asking; notifications carry your read state', async () => {
    const a = createKey();
    signIn(a);
    const log = draftingNode();
    // (signing in also refreshes the app in the background: pick our calls out)
    const mine = () => log.filter((l) => l.tool === 'notifications').map((l) => decode('NotificationsRequest', l.body)).filter((r) => r.limit === 10);
    await call('feed', {});
    expect(log.find((l) => l.tool === 'feed').headers['Sametra-As']).toBe(a.pubkey);
    await call('notifications', { limit: 10, mark_read: true });
    expect(mine()[0].seen_until).toBe(0);
    expect(seenUntil(a.pubkey)).toBe(1234);
    await call('notifications', { limit: 10 });
    expect(mine()[1].seen_until).toBe(1234);
  });

  it('without an identity, a write asks you to sign in and sends nothing', async () => {
    account.value = { mode: 'guest' };
    const log = draftingNode();
    await expect(call('post', { content: 'x' })).rejects.toBeInstanceOf(NeedsSignIn);
    expect(signInWanted.value).toBe(true);
    expect(log).toHaveLength(0);
    await call('feed', {}); // reading is fine
    expect(log).toHaveLength(1);
  });
});

describe('the app', () => {
  let root;
  const settle = async () => { for (let k = 0; k < 2; k++) await act(async () => { for (let i = 0; i < 8; i++) await new Promise((r) => setTimeout(r, 0)); }); };
  const button = (text, scope = root) => [...scope.querySelectorAll('button')].find((b) => b.textContent.trim() === text);
  const sheet = () => root.querySelector('.sheet');
  const click = async (el) => { await act(() => el.dispatchEvent(new MouseEvent('click', { bubbles: true }))); await settle(); };
  async function mount(path) {
    globalThis.fetch = async (url) => {
      const tool = url.replace(/^\/api\//, '');
      const out = {
        info: () => encode('InfoResponse', { pubkey: 'e'.repeat(64), npub: 'npub1node', name: 'Node', peers: 1 }),
        feed: () => encode('Items', { items: [] }),
        profile: () => encode('ProfileResponse', { profile: { name: '' } }),
        notifications: () => encode('NotificationsResponse', { unread: 0 }),
      }[tool];
      return new Response(out ? out() : encode('Ack', {}), { status: 200 });
    };
    navigate(path, true);
    root = document.createElement('div');
    document.body.appendChild(root);
    await act(() => render(<App />, root));
    await settle();
  }
  afterEach(() => {
    render(null, root);
    root.remove();
    account.value = null;
    info.value = null;
    me.value = null;
    toast.value = '';
  });

  it('a first visit goes straight to reading: the guest tab opens only when asked', async () => {
    account.value = null;
    await mount('/');
    expect(root.querySelector('.veil')).toBe(null);
    expect(document.body.style.overflow).toBe('');
    expect(root.querySelector('.guest section')).toBe(null);
    const tab = button('Reading as a guest');
    expect(tab.getAttribute('aria-expanded')).toBe('false');
    await click(tab);
    expect(root.querySelector('.guest section').textContent).toContain('Read as much as you like');
    expect(root.querySelector('.veil')).toBe(null); // still not in the way
    await act(() => { root.querySelector('.guest section').dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })); });
    expect(root.querySelector('.guest section')).toBe(null);
    // hiding it is remembered, and signing in stays possible
    await click(button('Reading as a guest'));
    await click(button("Don't show this again"));
    expect(root.querySelector('.guest')).toBe(null);
    expect(localStorage.getItem('sametra.account')).toBe('guest');
    expect(button('Sign in')).toBeTruthy();
  });

  it('a new identity must be saved before use', async () => {
    account.value = null;
    await mount('/');
    await click(button('Reading as a guest'));
    await click(button('Create an identity'));
    expect(root.textContent).toContain('Save your key');
    expect(root.querySelectorAll('ol.words.hidden li')).toHaveLength(24); // hidden until shown
    expect(root.textContent).not.toMatch(/nsec1/);
    let copied = '';
    Object.defineProperty(navigator, 'clipboard', { value: { writeText: async (t) => { copied = t; } }, configurable: true });
    await click(button('Copy words'));
    expect(copied.split(' ')).toHaveLength(24);
    const done = [...root.querySelectorAll('.keybox button')].find((b) => b.textContent.includes('Words copied'));
    expect(done.className).toContain('done'); // it shows that it copied
    await click(button('Show words'));
    const shown = [...root.querySelectorAll('ol.words li')].map((li) => li.textContent.replace(/^\d+/, ''));
    expect(shown).toHaveLength(24);
    expect(importKey(shown.join(' ')).pubkey).toBeTruthy(); // the words are the key
    expect(button('Continue').disabled).toBe(true);
    const box = root.querySelector('label.check input');
    await act(() => { box.checked = true; box.dispatchEvent(new Event('change', { bubbles: true })); });
    await click(button('Continue'));
    expect(account.value.mode).toBe('key');
    expect(localStorage.getItem('sametra.key')).toMatch(/^nsec1/);
    expect(root.querySelector('.veil')).toBe(null);
  });

  it('the dialog keeps focus and scrolling to itself, and Escape closes it', async () => {
    account.value = null;
    await mount('/');
    await click(button('Sign in'));
    expect(document.body.style.overflow).toBe('hidden'); // the page behind doesn't scroll
    const sheet = root.querySelector('.sheet');
    expect(sheet.contains(document.activeElement)).toBe(true);
    const tab = (shiftKey = false) => act(() => { document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Tab', shiftKey, bubbles: true, cancelable: true })); });
    const buttons = [...sheet.querySelectorAll('button')];
    buttons[buttons.length - 1].focus();
    await tab();
    expect(document.activeElement).toBe(buttons[0]); // Tab wraps to the first
    await tab(true);
    expect(document.activeElement).toBe(buttons[buttons.length - 1]); // and back
    await act(() => { document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })); });
    await settle();
    expect(root.querySelector('.sheet')).toBe(null);
    expect(account.value).toBe(null); // closing it decides nothing
    expect(document.body.style.overflow).toBe('');
  });

  it('importing a key signs you in; a wrong one says why', async () => {
    account.value = null;
    await mount('/');
    await click(button('Reading as a guest'));
    await click(button('I have a key'));
    const ta = root.querySelector('textarea');
    await act(() => { ta.value = 'npub1abc'; ta.dispatchEvent(new Event('input', { bubbles: true })); });
    await click(button('Sign in', sheet()));
    expect(root.querySelector('[role=alert]').textContent).toMatch(/nsec1/);
    const a = createKey();
    await act(() => { ta.value = nsecOf(a); ta.dispatchEvent(new Event('input', { bubbles: true })); });
    await click(button('Sign in', sheet()));
    expect(account.value.pubkey).toBe(a.pubkey);
  });

  it('the header offers sign-in, and you can go back to reading', async () => {
    account.value = null;
    await mount('/');
    await click(button('Sign in'));
    await click(button('Just read for now'));
    expect(root.querySelector('.veil')).toBe(null);
    expect(button('Sign in')).toBeTruthy();
  });

  it('signing out asks whether the key is saved first', async () => {
    const a = createKey();
    signIn(a);
    await mount('/me');
    // your identity is on your profile: the public key, never the secret
    expect(root.textContent).toContain(a.npub);
    expect(root.textContent).not.toContain(nsecOf(a));
    expect(root.textContent).not.toContain(wordsOf(a).slice(0, 4).join(' '));
    expect(root.querySelector('.keybox')).toBeNull();
    expect(button('Show words')).toBeUndefined();
    await click(button('Sign out'));
    expect(root.textContent).toContain('Have you saved your 24 words?');
    expect(account.value.mode).toBe('key');
    const buttons = [...root.querySelectorAll('button')].filter((b) => b.textContent.trim() === 'Sign out');
    await click(buttons[buttons.length - 1]);
    expect(account.value).toBe(null);
    expect(localStorage.getItem('sametra.key')).toBe(null);
  });

  it('the old account address leads to your profile', async () => {
    signIn(createKey());
    await mount('/account');
    expect(location.pathname).toBe('/me');
    expect(root.querySelector('a.me').getAttribute('href')).toBe('/me');
  });
});

void U; void item;
