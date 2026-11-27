// Protobuf RPC to the local node: POST /api/<tool>, body = request message.
import { signal } from '@preact/signals';
import * as P from './proto/sametra.ts';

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
  delete: ['IdRequest', 'Ack'],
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
};

export async function call(tool, req = {}) {
  const [rq, rs] = TOOLS[tool];
  let res, buf;
  try {
    res = await fetch('/api/' + tool, {
      method: 'POST',
      headers: { 'Content-Type': 'application/x-protobuf' },
      body: P[rq].encode(P[rq].fromPartial(req)).finish(),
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
  return P[rs].decode(buf);
}
