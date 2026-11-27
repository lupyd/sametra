// Protobuf RPC to the local node: POST /api/<tool>, body = request message.
import * as P from './proto/sametra.ts';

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
  const res = await fetch('/api/' + tool, {
    method: 'POST',
    headers: { 'Content-Type': 'application/x-protobuf' },
    body: P[rq].encode(P[rq].fromPartial(req)).finish(),
  });
  const buf = new Uint8Array(await res.arrayBuffer());
  if (!res.ok) {
    let msg = 'HTTP ' + res.status;
    try { msg = P.Error.decode(buf).message || msg; } catch {}
    throw new Error(msg);
  }
  return P[rs].decode(buf);
}
