// Live updates, scoped to what is on screen. A topic can hold thousands of
// threads; the app subscribes (on the node's relay, a WebSocket on the same
// port) only to the threads whose newest messages you can see, and to posts
// that concern you. When one of them gains a message, the view showing that
// thread fetches it; nothing else is sent. Threads scrolled out of view are
// dropped from the subscription and caught up when they come back.
import * as P from './proto/sametra.ts';
import { idBytes, idText } from './api.js';
import { account } from './identity.js';
import { refreshNode } from './state.js';

const REQ = 2;
const CLOSE = 3;
const SUB_EVENT = 4;
const POST = 11;
/** Stands for "no parent": watching it means watching for new topics. */
export const TOPICS = '00000000-0000-0000-0000-000000000000';

const watchers = new Map(); // parent id -> Set of callbacks
let ws = null;
let open = false;
let sent = ''; // the subscription the node has, to skip resending it
let me = ''; // whose mentions and replies we hear about
let timer = 0;
let backoff = 1000;
let started = false;

/** Call `onNew` whenever the thread under `parent` gains a message (TOPICS:
 *  whenever there is a new topic). Returns a function that stops watching. */
export function watchThread(parent, onNew) {
  if (!watchers.has(parent)) watchers.set(parent, new Set());
  watchers.get(parent).add(onNew);
  update();
  return () => {
    const s = watchers.get(parent);
    if (!s) return;
    s.delete(onNew);
    if (!s.size) watchers.delete(parent);
    update();
  };
}

/** Signal everyone watching `parent` that it may have gained a message. A
 *  signal is a prompt to look, not a count: watchers fetch what is there (on
 *  connecting, every watcher gets one to catch up). Tests use it to simulate. */
export function notify(parent) {
  for (const cb of [...(watchers.get(parent) || [])]) cb();
}

/** What we currently watch (for tests, and the dev console: sametra.watching()). */
export const watching = () => [...watchers.keys()];
if (typeof window !== 'undefined') window.sametra = { ...window.sametra, watching, sent: () => sent };

// subscriptions change as you scroll: send the new set once things settle
let pending = 0;
function update() {
  clearTimeout(pending);
  pending = setTimeout(send, 150);
}

function frame(f) {
  return P.Frame.encode(P.Frame.fromPartial(f)).finish();
}

function send() {
  if (!open) return;
  const since = Math.floor(Date.now() / 1000) - 5;
  const parents = [...watchers.keys()].sort();
  const key = parents.join(',');
  if (key !== sent) {
    sent = key;
    ws.send(parents.length
      ? frame({ type: REQ, sub_id: 'view', filters: [{ kinds: [POST], parents: parents.map(idBytes), since }] })
      : frame({ type: CLOSE, sub_id: 'view' }));
  }
  const pk = account.value?.mode === 'key' ? account.value.pubkey : '';
  if (pk !== me) {
    me = pk;
    ws.send(pk
      ? frame({ type: REQ, sub_id: 'me', filters: [{ tags: [{ name: 'p', values: [{ raw: Uint8Array.from(pk.match(/../g), (x) => parseInt(x, 16)) }] }], since }] })
      : frame({ type: CLOSE, sub_id: 'me' }));
  }
}

/** The parent a post names (its `e` tag marked "reply"); TOPICS for a topic. */
function parentOf(body) {
  try {
    const b = P.EventBody.decode(body);
    for (const t of b.tags) {
      if (t.v.length >= 4 && t.v[0].text === 'e' && t.v[3].text === 'reply') return idText(t.v[1].raw);
    }
  } catch { /* not a post we can read */ }
  return TOPICS;
}

function heard(f) {
  if (f.type !== SUB_EVENT || !f.event) return;
  if (f.sub_id === 'me') { refreshNode(); return; }
  if (f.sub_id !== 'view') return;
  const parent = parentOf(f.event.body);
  // an older node may send more than asked: only threads someone watches
  notify(parent);
}

function connect() {
  if (typeof WebSocket === 'undefined') return;
  try {
    ws = new WebSocket((location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + '/');
  } catch {
    return later();
  }
  ws.binaryType = 'arraybuffer';
  ws.onopen = () => {
    open = true;
    backoff = 1000;
    sent = '';
    me = '';
    send();
    // anything that arrived while we were away: every watcher catches up
    for (const p of watchers.keys()) notify(p);
  };
  ws.onmessage = (m) => {
    try { heard(P.Frame.decode(new Uint8Array(m.data))); } catch { /* ignore */ }
  };
  ws.onclose = () => { open = false; later(); };
}

function later() {
  clearTimeout(timer);
  timer = setTimeout(connect, backoff);
  backoff = Math.min(backoff * 2, 30000);
}

/** Connect once (the app does, outside tests). */
export function startLive() {
  if (started) return () => {};
  started = true;
  connect();
  account.subscribe(() => update());
  return () => {};
}
