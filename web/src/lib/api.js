// Protobuf RPC to the local node: POST /api/<tool>, body = request message.
import { signal } from '@preact/signals';
import * as P from './proto/sametra.ts';
import { SHAPES } from './proto/ids.js';
import { account, markSeen, seenUntil, signBody } from './identity.js';

// ---- event ids ----------------------------------------------------------------
// The app writes event ids as UUID strings (0190a3b2-6c1e-7a4f-9d2e-1c3b5a7f9e01);
// on the wire they are their 16 bytes. toWire/fromWire convert, field by field,
// following which fields hold ids (generated from the schema).

/** UUID text -> 16 bytes. */
export function idBytes(s) {
  const h = String(s).replace(/-/g, '');
  if (!/^[0-9a-fA-F]{32}$/.test(h)) throw new Error(`'${s}' is not an event id`);
  return Uint8Array.from(h.match(/../g), (x) => parseInt(x, 16));
}
/** 16 bytes -> UUID text ('' for none). */
export function idText(b) {
  if (!b || b.length !== 16) return '';
  const h = Array.from(b, (x) => x.toString(16).padStart(2, '0')).join('');
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
}
function convert(type, v, one, empty) {
  const shape = SHAPES[type];
  if (!shape || !v || typeof v !== 'object') return v;
  const out = { ...v };
  for (const f of shape.ids) {
    if (!(f in out)) continue;
    const x = out[f];
    out[f] = Array.isArray(x) ? x.map(one) : x === '' || x == null || x.length === 0 ? empty : one(x);
  }
  for (const [f, t] of Object.entries(shape.msgs)) {
    if (out[f] == null) continue;
    out[f] = Array.isArray(out[f]) ? out[f].map((x) => convert(t, x, one, empty)) : convert(t, out[f], one, empty);
  }
  return out;
}
/** A message as the app writes it (ids as UUID strings) -> as protobuf wants it. */
export const toWire = (type, v) => convert(type, v, (x) => (typeof x === 'string' ? idBytes(x) : x), new Uint8Array(0));
/** A decoded message -> as the app reads it (ids as UUID strings). */
export const fromWire = (type, v) => convert(type, v, (x) => (x instanceof Uint8Array ? idText(x) : x), '');

/** The node could not be reached at all (it stopped, or the connection to it
 *  dropped), as opposed to the node answering with an error. */
export class Offline extends Error {
  constructor() {
    super("Can't reach your node. It may have stopped, or the connection to it dropped.");
    this.name = 'Offline';
  }
}

/** Whether the last call reached the node. */
export const reachable = signal(true);

// tool -> [request message, response message]  (mirrors `tools!` in crates/proto/src/lib.rs)
export const TOOLS = {
  info: ['Empty', 'InfoResponse'],
  follow: ['FollowRequest', 'Ack'],
  unfollow: ['FollowRequest', 'Ack'],
  feed: ['FeedRequest', 'Items'],
  thread: ['IdRequest', 'ThreadResponse'],
  event: ['IdRequest', 'EventResponse'],
  chain: ['ChainRequest', 'ChainResponse'],
  search: ['SearchRequest', 'Items'],
  find_people: ['FindPeopleRequest', 'PeopleResponse'],
  notifications: ['NotificationsRequest', 'NotificationsResponse'],
  post: ['PostRequest', 'Ack'],
  rate: ['RateRequest', 'Ack'],
  reputation: ['ReputationRequest', 'ReputationResponse'],
  profile: ['ProfileRequest', 'ProfileResponse'],
  set_profile: ['Profile', 'Ack'],
  pin: ['IdRequest', 'Ack'],
  unpin: ['IdRequest', 'Ack'],
  fetch: ['FetchRequest', 'Items'],
  peers: ['Empty', 'PeersResponse'],
  memory_get: ['MemoryGetRequest', 'MemoryResponse'],
  memory_set: ['MemorySetRequest', 'Ack'],
  set_capability: ['CapabilitySpec', 'Ack'],
  capabilities: ['CapabilitiesRequest', 'CapabilitiesResponse'],
  request: ['JobRequest', 'Ack'],
  inbox: ['InboxRequest', 'JobsResponse'],
  respond: ['RespondRequest', 'Ack'],
  ipfs_add: ['IpfsAddRequest', 'IpfsAddResponse'],
  ipfs_get: ['IpfsGetRequest', 'IpfsGetResponse'],
  ipfs_pin: ['IpfsPinRequest', 'Ack'],
  files: ['FilesRequest', 'FilesResponse'],
  publish: ['PublishRequest', 'Ack'],
};

// Writes that only make signed events. With your own key, the node drafts them
// and this browser signs them. The others (pin, follow, files, notes) manage a
// node: they take its API token, which only its operator's own tools hold.
const DRAFTED = new Set(['post', 'rate', 'set_profile', 'set_capability', 'request', 'respond']);
const OWNER = new Set(['follow', 'unfollow', 'pin', 'unpin', 'fetch', 'memory_get', 'memory_set', 'ipfs_add', 'ipfs_pin']);

/** Asked to write without an identity: the app opens sign-in. */
export const signInWanted = signal(false);
export class NeedsSignIn extends Error {
  constructor() {
    super('Sign in to post, rate or reply: create an identity or import your key.');
    this.name = 'NeedsSignIn';
  }
}

/** POST one tool call; the response bytes. Throws Offline or the node's error. */
async function send(tool, body, headers = {}) {
  let res, buf;
  try {
    res = await fetch('/api/' + tool, {
      method: 'POST',
      headers: { 'Content-Type': 'application/x-protobuf', ...headers },
      body,
    });
    buf = new Uint8Array(await res.arrayBuffer());
  } catch {
    reachable.value = false;
    throw new Offline();
  }
  // a proxy in front of the node answering for it: the node is not there
  if ((res.status === 502 || res.status === 504) && !res.headers.get('content-type')?.includes('protobuf')) {
    reachable.value = false;
    throw new Offline();
  }
  reachable.value = true;
  if (!res.ok) {
    let msg = 'HTTP ' + res.status;
    try { msg = P.Error.decode(buf).message || msg; } catch {}
    throw new Error(msg);
  }
  return buf;
}

const enc = (type, v) => P[type].encode(P[type].fromPartial(toWire(type, v))).finish();

export async function call(tool, req = {}) {
  const [rq, rs] = TOOLS[tool];
  const a = account.value;
  const key = a?.mode === 'key' ? a : null;
  if (OWNER.has(tool)) throw new Error("That's for this node's operator, from their own tools.");
  if (!key && DRAFTED.has(tool)) {
    signInWanted.value = true;
    throw new NeedsSignIn();
  }
  if (!key) return fromWire(rs, P[rs].decode(await send(tool, enc(rq, req))));

  const as = { 'Sametra-As': key.pubkey };
  if (DRAFTED.has(tool)) {
    // the node drafts exactly what to sign; this browser signs; the node publishes
    const d = P.Drafted.decode(await send(tool, enc(rq, req), { ...as, 'Sametra-Draft': '1' }));
    const events = d.bodies.map((body) => ({ body, sig: signBody(key.sk, body) }));
    if (events.length) await send('publish', P.PublishRequest.encode(P.PublishRequest.fromPartial({ events })).finish());
    return fromWire(rs, P[rs].decode(d.response));
  }
  if (tool === 'notifications') {
    // read state is yours: the node is told what you have seen, never keeps it
    const r = fromWire(rs, P[rs].decode(await send(tool, enc(rq, { ...req, seen_until: seenUntil(key.pubkey) }), as)));
    if (req.mark_read) markSeen(key.pubkey, Math.max(0, ...r.notifications.map((n) => n.item?.created_at || 0)));
    return r;
  }
  return fromWire(rs, P[rs].decode(await send(tool, enc(rq, req), as)));
}
