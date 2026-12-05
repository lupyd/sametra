// Who you are here. Your identity is a key that lives in this browser: the node
// you use never holds it. Writes are drafted by the node, signed here, and
// published back (see call() in api.js), so the same key works on every node.
//
// account: null until you choose (first visit), then one of
//   { mode: 'key', sk, pubkey, npub }  your own key, kept in this browser
//   { mode: 'node' }                    this node's own identity (its owner, on
//                                       the machine it runs on)
//   { mode: 'guest' }                   reading only
import { signal } from '@preact/signals';
import { schnorr } from '@noble/curves/secp256k1.js';
import { sha256 } from '@noble/hashes/sha2.js';
import { bech32 } from '@scure/base';

const KEY = 'sametra.key'; // nsec
const MODE = 'sametra.account'; // 'key' | 'node' | 'guest'
const SEEN = 'sametra.seen.'; // + pubkey: newest notification time seen
const DOMAIN = new TextEncoder().encode('sametra/event/1\0');

// Storage can be off (private windows, blocked site data): then the key lasts
// only as long as the page, and the app says so.
function get(k) {
  try { return localStorage.getItem(k); } catch { return null; }
}
function put(k, v) {
  try {
    if (v == null) localStorage.removeItem(k);
    else localStorage.setItem(k, v);
    return true;
  } catch {
    return false;
  }
}

const hex = (b) => Array.from(b, (x) => x.toString(16).padStart(2, '0')).join('');
const unhex = (s) => Uint8Array.from(s.match(/../g), (x) => parseInt(x, 16));
const encode = (hrp, bytes) => bech32.encode(hrp, bech32.toWords(bytes), 1000);

/** A secret key from what someone pasted: an nsec, or 64 hex digits. */
export function parseSecret(text) {
  const s = String(text || '').trim();
  let sk;
  if (/^[0-9a-fA-F]{64}$/.test(s)) {
    sk = unhex(s);
  } else {
    let d;
    try { d = bech32.decode(s.toLowerCase(), 1000); } catch { throw new Error("That isn't a key. Paste your secret key: it starts with nsec1."); }
    if (d.prefix === 'npub') throw new Error('That is a public key (npub). Signing in needs your secret key, which starts with nsec1.');
    if (d.prefix !== 'nsec') throw new Error("That isn't a secret key. It should start with nsec1.");
    sk = Uint8Array.from(bech32.fromWords(d.words));
  }
  try { schnorr.getPublicKey(sk); } catch { throw new Error("That key isn't valid. Check you copied all of it."); }
  return sk;
}

function fromSecret(sk) {
  const pk = schnorr.getPublicKey(sk);
  return { mode: 'key', sk, pubkey: hex(pk), npub: encode('npub', pk) };
}

/** The secret key as text, to save. */
export const nsecOf = (a) => encode('nsec', a.sk);

/** A new identity (not kept until you sign in with it). */
export const createKey = () => fromSecret(schnorr.utils.randomSecretKey());

/** An identity from a pasted key. */
export const importKey = (text) => fromSecret(parseSecret(text));

function load() {
  // `?identity=node` on the machine the node runs on picks its own identity
  // (links from scripts; it grants nothing: that machine can already write as it)
  try {
    if (nodeIsLocal() && new URLSearchParams(location.search).get('identity') === 'node') {
      put(MODE, 'node');
      return { mode: 'node' };
    }
  } catch { /* no location (build time) */ }
  const m = get(MODE);
  if (m === 'key') {
    try { return fromSecret(parseSecret(get(KEY))); } catch { return null; }
  }
  if (m === 'node' || m === 'guest') return { mode: m };
  return null;
}

export const account = signal(load());
/** Whether the key could be stored (false: it lasts only while the page is open). */
export const stored = signal(true);

export function signIn(a) {
  const ok = a.mode !== 'key' || put(KEY, nsecOf(a));
  put(MODE, a.mode);
  stored.value = ok;
  account.value = a;
}

/** Forget the key in this browser. It still works anywhere you import it. */
export function signOut() {
  put(KEY, null);
  put(MODE, null);
  account.value = null;
}

export const browse = () => signIn({ mode: 'guest' });

/** This page is served by a node on this machine: its owner may act as the node. */
export function nodeIsLocal() {
  return ['localhost', '127.0.0.1', '[::1]'].includes(location.hostname);
}

/** The signature over a body the node drafted: sha256(domain, body), BIP-340. */
export const signBody = (sk, body) => {
  const msg = new Uint8Array(DOMAIN.length + body.length);
  msg.set(DOMAIN);
  msg.set(body, DOMAIN.length);
  return schnorr.sign(sha256(msg), sk);
};

/** Newest notification time you have seen (your read state lives with you). */
export const seenUntil = (pk) => Number(get(SEEN + pk)) || 0;
export const markSeen = (pk, t) => t > seenUntil(pk) && put(SEEN + pk, String(t));

/** A file with your key in it, to keep. */
export function downloadKey(a) {
  const text = `Your Sametra key. Keep it secret and safe: it is your identity, and nobody can recover it for you.\n\nPublic (share it): ${a.npub}\nSecret (never share): ${nsecOf(a)}\n\nSign in on any Sametra node by pasting the secret key.\n`;
  const url = URL.createObjectURL(new Blob([text], { type: 'text/plain' }));
  const link = Object.assign(document.createElement('a'), { href: url, download: `sametra-key-${a.npub.slice(5, 13)}.txt` });
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/** Whether you may manage this node (follow, pin, attach files, its notes): its
 *  own identity, or anyone using it from the machine it runs on. On someone
 *  else's node these are theirs. */
export const ownsNode = () => account.value?.mode === 'node' || (account.value?.mode === 'key' && nodeIsLocal());
/** Attaching files signs their metadata with the node's key: owners only. */
export const canAttach = () => account.value?.mode === 'node';
