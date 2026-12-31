// Who you are here. Your identity is a key that lives in this browser: the node
// you use never holds it. Writes are drafted by the node, signed here, and
// published back (see call() in api.js), so the same key works on every node.
//
// account: null until you choose (you can read meanwhile), then one of
//   { mode: 'key', sk, pubkey, npub }  your own key, kept in this browser
//   { mode: 'guest' }                   reading only, and don't remind me
// Nobody uses a node's own key from the web: that takes the node's API token,
// which only its operator's tools on its machine hold.
import { signal } from '@preact/signals';
import { schnorr } from '@noble/curves/secp256k1.js';
import { sha256 } from '@noble/hashes/sha2.js';
import { bech32 } from '@scure/base';
import { entropyToMnemonic, mnemonicToEntropy } from '@scure/bip39';
import { wordlist } from '@scure/bip39/wordlists/english.js';

const KEY = 'sametra.key'; // nsec
const MODE = 'sametra.account'; // 'key' | 'guest'
const FOLLOW = 'sametra.follow.'; // + pubkey (or 'guest'): topics you follow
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

/** A secret key from what someone typed or pasted: its 24 words, an nsec, or
 *  64 hex digits. */
export function parseSecret(text) {
  const s = String(text || '').trim();
  let sk;
  const words = s.toLowerCase().split(/[\s,.;]+|\d+[.)]?/).filter(Boolean);
  const isHex = /^[0-9a-fA-F]{64}$/.test(s);
  const isBech = /^(nsec|npub)1/i.test(s);
  if (!isHex && !isBech && words.length > 1) {
    if (words.length !== 24) throw new Error(`Your key is 24 words; that was ${words.length}.`);
    const unknown = words.find((w) => !wordlist.includes(w));
    if (unknown) throw new Error(`“${unknown}” isn't one of the key words. Check its spelling.`);
    try { sk = mnemonicToEntropy(words.join(' '), wordlist); } catch { throw new Error('Those words don\'t make a key: one may be wrong or out of order.'); }
  } else if (isHex) {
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
/** The same secret key as 24 words (BIP-39 English), easier to write down and
 *  to read back. They are the key itself, not a wallet seed. */
export const wordsOf = (a) => entropyToMnemonic(a.sk, wordlist).split(' ');

/** A new identity (not kept until you sign in with it). */
export const createKey = () => fromSecret(schnorr.utils.randomSecretKey());

/** An identity from a pasted key. */
export const importKey = (text) => fromSecret(parseSecret(text));

function load() {
  const m = get(MODE);
  if (m === 'key') {
    try { return fromSecret(parseSecret(get(KEY))); } catch { return null; }
  }
  if (m === 'guest') return { mode: m };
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
  put('sametra.me', null);
  account.value = null;
}

export const browse = () => signIn({ mode: 'guest' });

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
  const words = wordsOf(a).map((w, i) => `${String(i + 1).padStart(2)}. ${w}`);
  const rows = Array.from({ length: 6 }, (_, r) => words.slice(r * 4, r * 4 + 4).map((w) => w.padEnd(16)).join('').trimEnd());
  const text = `Your Sametra key. Keep it secret and safe: it is your identity, and nobody can recover it for you.\n\nSecret key, as 24 words (never share them):\n\n${rows.join('\n')}\n\nThe same secret key as text: ${nsecOf(a)}\nPublic key (share it): ${a.npub}\n\nSign in on any Sametra node with the 24 words or the nsec.\n`;
  const url = URL.createObjectURL(new Blob([text], { type: 'text/plain' }));
  const link = Object.assign(document.createElement('a'), { href: url, download: `sametra-key-${a.npub.slice(5, 13)}.txt` });
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/** Topics you follow: kept in this browser, for your key (or as a guest). */
export const following = signal([]);
const followKey = () => FOLLOW + (account.value?.pubkey || 'guest');
const loadFollowing = () => {
  try { following.value = JSON.parse(get(followKey()) || '[]'); } catch { following.value = []; }
};
loadFollowing();
account.subscribe(loadFollowing);
export function toggleFollow(id) {
  const now = following.value.includes(id) ? following.value.filter((x) => x !== id) : [...following.value, id];
  following.value = now;
  put(followKey(), JSON.stringify(now));
  return now.includes(id);
}
