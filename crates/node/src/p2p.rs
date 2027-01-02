//! Node to node networking, on libp2p.
//!
//! - **Transport**: QUIC on UDP, on the same port number as the HTTP/WebSocket
//!   listener (`--listen 0.0.0.0:42424` also listens on `udp/42424`). The libp2p
//!   identity is the node's own secp256k1 key, so its peer id and its npub are the
//!   same key.
//!   Where UDP does not get through, the same over WebSocket on the HTTP port
//!   (`/p2p`, see [`crate::ws`]): for peers given as `https://host`, and in turn
//!   with QUIC for a `host:port` that does not answer.
//! - **Discovery**: Kademlia (`/sametra/kad/1.0.0`) over the peers we know, fed
//!   by identify; the node keeps dialing until it has `max_peers` connections.
//!   Every node also keeps a history of the public nodes it has reached itself
//!   ([`crate::history`]): it checks the address of each once an hour, dials the
//!   reliable ones first, and suggests them to peers that ask (`PeerRequest.peers`,
//!   feature `peers/1`), as this node asks its peers while it wants more.
//! - **Reconnection**: an address book of where peers were reached (`--peer`
//!   addresses, saved ones, and those peers announce), each retried with
//!   exponential backoff: up to 5 minutes for `--peer` addresses, which are never
//!   given up, and an hour for the rest, which are forgotten after 8 failures in a
//!   row. When the last peer drops, the node is *alone*: it retries every address
//!   at once, then backs off to at most a minute. On the first connection after
//!   that it rejoins the DHT (bootstrap), announces what it holds again, and each
//!   new connection reconciles what was missed (see `catch_up`). `info` reports
//!   all of this (`alone_since`, `known_addrs`, `retry_in`, `dial_error`).
//! - **Propagation**: GossipSub. Every event goes to `sametra/1/all` (relay-all
//!   nodes subscribe), small metadata and mentions to `sametra/1/meta` (everyone
//!   subscribes), and posts to `sametra/1/tree/<root>` (nodes that follow or take
//!   part in that tree subscribe). A node republishes what it stores on every
//!   topic the event belongs to, which bridges the topics; GossipSub drops the
//!   repeats (the message id is topic + event id).
//! - **Lookups**: request-response (`/sametra/req/1`): a `PeerRequest` of filters,
//!   answered from the peer's store; searches may be forwarded `hops` further.
//!
//! The WebSocket relay on the HTTP port stays for browsers, agents and other
//! light clients; nodes do not use it to talk to each other (`/p2p` is separate).

use crate::event::*;
use crate::history::{History, is_global};
use crate::node::{Node, ORIGIN_P2P, ORIGIN_SYNC};
use crate::pb;
use crate::store::Ev;
use crate::ws;
use libp2p::futures::{AsyncReadExt, AsyncWriteExt, StreamExt};
use libp2p::gossipsub::{self, IdentTopic, MessageAcceptance, MessageId};
use libp2p::request_response::{self, OutboundRequestId, ProtocolSupport, ResponseChannel};
use libp2p::swarm::behaviour::toggle::Toggle;
use libp2p::swarm::{
    NetworkBehaviour, SwarmEvent,
    dial_opts::{DialOpts, PeerCondition},
};
pub use libp2p::{Multiaddr, PeerId};
use libp2p::{
    StreamProtocol, dcutr, identify, identity, kad, multiaddr::Protocol, noise, ping, relay, yamux,
};
use parking_lot::Mutex;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

pub const META: &str = "sametra/1/meta";
pub const ALL: &str = "sametra/1/all";
pub fn tree_topic(root: &Id) -> String {
    format!("sametra/1/tree/{}", root.hex())
}

/// The DHT key under which nodes announce that they hold posts under `anchor`:
/// a hash of its id, so keys spread evenly (ids themselves start with the time).
pub fn anchor_key(anchor: &Id) -> H32 {
    use sha2::Digest;
    H32(sha2::Sha256::digest([b"sametra/anchor/1\0".as_slice(), &anchor.0].concat()).into())
}

/// Negentropy works on 32-byte ids: an event id, zero-padded.
fn neg_id(id: &Id) -> negentropy::Id {
    let mut b = [0u8; 32];
    b[..16].copy_from_slice(&id.0);
    negentropy::Id::from_byte_array(b)
}

/// What this node supports beyond the protocol 1 baseline, told to every peer it
/// answers (`PeerResponse.features`). Add a name here when adding a feature that
/// changes what a request means; use it only with peers that list it.
pub const FEATURES: &[&str] = &["base/1", PEERS];
/// Suggests peers (`PeerRequest.peers`).
const PEERS: &str = "peers/1";
/// Peers suggested in one answer, and taken from one.
const SUGGEST: usize = 16;
/// Ask the same peer for suggestions at most this often (seconds); a node with
/// fewer than `FEW` connections it made asks at every turn of anti-entropy.
const ASK_AGAIN: u64 = 600;
const FEW: usize = 3;
/// Ticks (5 s) after the start during which such a node asks at each.
const EAGER: u64 = 36;
/// Addresses in the book before suggestions are no longer added.
const MAX_BOOK: usize = 1000;
/// A public node's address is checked this often (seconds).
const CHECK: u64 = 3600;

/// Relays a node without a public address keeps a slot on.
const RELAYS: usize = 2;

/// What a public node relays for nodes that take no inbound connections:
/// generous enough to sync and serve through (libp2p's defaults are for a short
/// hole-punching handshake).
fn relay_config() -> relay::Config {
    relay::Config {
        max_reservations: 512,
        max_reservations_per_peer: 4,
        max_circuits: 64,
        max_circuits_per_peer: 8,
        max_circuit_duration: Duration::from_secs(10 * 60),
        max_circuit_bytes: 32 << 20,
        ..Default::default()
    }
}
impl P2p {
    /// Does `peer` support `feature` (per its answers so far)?
    pub fn supports(&self, peer: &PeerId, feature: &str) -> bool {
        self.state
            .lock()
            .peers
            .get(peer)
            .is_some_and(|p| p.features.iter().any(|f| f == feature))
    }
}

const REQ_PROTOCOL: StreamProtocol = StreamProtocol::new("/sametra/req/1");
const KAD_PROTOCOL: StreamProtocol = StreamProtocol::new("/sametra/kad/1.0.0");
const ID_PROTOCOL: &str = "/sametra/id/1";
/// Largest request a peer may send us, and response we accept.
const MAX_REQUEST: u64 = 1 << 20;
const MAX_RESPONSE: u64 = 32 << 20;
/// Largest gossip message: one event (64 KiB content, plus tags and signature).
const MAX_GOSSIP: usize = 256 << 10;
/// Anchors a node announces at most (the ones it holds most under, and what it follows).
const MAX_PROVIDED: usize = 1000;
/// Words a node announces in the word directory, at most.
const MAX_TERMS: usize = 2000;
/// Peers a targeted search asks directly (those announcing the most query words).
const SEARCH_TARGETS: usize = 6;
/// Largest reconciliation message the asker sends (Negentropy frame size limit).
const NEG_FRAME: u64 = 256 << 10;
/// Round trips of one reconciliation, at most.
const NEG_ROUNDS: usize = 24;

/// `host:port` (QUIC on that UDP port, see also [`ws::fallback`]), `https://host`
/// (libp2p over WebSocket), `/ip4/…/udp/…/quic-v1[/p2p/…]` or any other multiaddr.
pub fn parse_addr(s: &str) -> Result<Multiaddr, String> {
    let s = s.trim();
    if s.starts_with('/') {
        return s.parse().map_err(|e| format!("bad multiaddr '{s}': {e}"));
    }
    if let Some(a) = ws::from_url(s) {
        return a;
    }
    let (base, port) = host_port(s)?;
    Ok(base.with(Protocol::Udp(port)).with(Protocol::QuicV1))
}

/// `host:port` -> the address of the host, and the port.
pub(crate) fn host_port(s: &str) -> Result<(Multiaddr, u16), String> {
    let (host, port) = s
        .rsplit_once(':')
        .filter(|(h, _)| !h.is_empty() && !h.contains('/'))
        .ok_or_else(|| format!("'{s}': expected host:port, https://host or a multiaddr"))?;
    let port: u16 = port.parse().map_err(|_| format!("'{s}': bad port"))?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let base = match host.parse::<std::net::IpAddr>() {
        Ok(ip) => Multiaddr::from(ip),
        Err(_) => Multiaddr::empty().with(Protocol::Dns(host.to_string().into())),
    };
    Ok((base, port))
}

/// The libp2p identity for the node's key.
pub fn identity(keys: &Keys) -> Result<identity::Keypair, String> {
    let sk = identity::secp256k1::SecretKey::try_from_bytes(keys.secret_bytes())
        .map_err(|e| format!("p2p identity: {e}"))?;
    Ok(identity::secp256k1::Keypair::from(sk).into())
}

// ---- wire codec: one protobuf message per stream -----------------------------

#[derive(Clone, Default)]
pub struct Codec;

impl request_response::Codec for Codec {
    type Protocol = StreamProtocol;
    type Request = pb::PeerRequest;
    type Response = pb::PeerResponse;

    async fn read_request<T>(
        &mut self,
        _: &StreamProtocol,
        io: &mut T,
    ) -> std::io::Result<pb::PeerRequest>
    where
        T: libp2p::futures::AsyncRead + Unpin + Send,
    {
        let mut b = Vec::new();
        io.take(MAX_REQUEST).read_to_end(&mut b).await?;
        pb::decode(&b).map_err(std::io::Error::other)
    }
    async fn read_response<T>(
        &mut self,
        _: &StreamProtocol,
        io: &mut T,
    ) -> std::io::Result<pb::PeerResponse>
    where
        T: libp2p::futures::AsyncRead + Unpin + Send,
    {
        let mut b = Vec::new();
        io.take(MAX_RESPONSE).read_to_end(&mut b).await?;
        pb::decode(&b).map_err(std::io::Error::other)
    }
    async fn write_request<T>(
        &mut self,
        _: &StreamProtocol,
        io: &mut T,
        r: pb::PeerRequest,
    ) -> std::io::Result<()>
    where
        T: libp2p::futures::AsyncWrite + Unpin + Send,
    {
        io.write_all(&pb::encode(&r)).await
    }
    async fn write_response<T>(
        &mut self,
        _: &StreamProtocol,
        io: &mut T,
        r: pb::PeerResponse,
    ) -> std::io::Result<()>
    where
        T: libp2p::futures::AsyncWrite + Unpin + Send,
    {
        io.write_all(&pb::encode(&r)).await
    }
}

use behaviour::{Behaviour, BehaviourEvent};
mod behaviour {
    // The derive matches on every sub-behaviour's events, and some can't happen
    // (their event type is uninhabited), which newer compilers call unreachable
    // code. Attributes on the struct don't reach the generated impl, so the
    // derive lives in this module, with nothing else in it.
    #![allow(
        unreachable_code,
        reason = "inside the NetworkBehaviour derive's expansion"
    )]
    use super::*;

    #[derive(NetworkBehaviour)]
    pub(super) struct Behaviour {
        /// reaching nodes that take no inbound connections: public nodes relay for
        /// them (server), every node can be reached through a relay (client), and a
        /// relayed link becomes direct where hole punching works (dcutr)
        pub(super) relay: Toggle<relay::Behaviour>,
        pub(super) relay_client: relay::client::Behaviour,
        pub(super) dcutr: dcutr::Behaviour,
        pub(super) identify: identify::Behaviour,
        pub(super) ping: ping::Behaviour,
        pub(super) kad: kad::Behaviour<kad::store::MemoryStore>,
        pub(super) gossip: gossipsub::Behaviour,
        pub(super) req: request_response::Behaviour<Codec>,
    }
}

// ---- the handle the rest of the node uses ------------------------------------

/// A connected peer.
#[derive(Clone, Debug)]
pub struct PeerInfo {
    pub addr: Multiaddr,
    pub outbound: bool,
    pub since: u64,
    /// gossip topics it subscribes to
    pub topics: HashSet<String>,
    /// what it supports beyond the protocol 1 baseline, from its answers
    pub features: Vec<String>,
    /// its software, from identify
    pub agent: String,
}

#[derive(Default)]
pub struct State {
    pub peers: HashMap<PeerId, PeerInfo>,
    /// where this node listens (with /p2p/<id>)
    pub listen: Vec<Multiaddr>,
    /// topics this node subscribes to
    pub topics: BTreeSet<String>,
    /// keys this node announces in the DHT: anchors it holds posts under, and
    /// the word directory (words in the titles of the topics it holds)
    pub provided: BTreeSet<H32>,
    /// since when this node has had no peers (unix seconds; 0 while connected)
    pub alone_since: u64,
    /// addresses in the address book
    pub known_addrs: usize,
    /// when the next connection attempt is due (unix seconds; 0: none planned)
    pub retry_at: u64,
    /// why the last connection attempt failed
    pub dial_error: String,
    /// when each peer was last asked for suggestions
    asked: HashMap<PeerId, u64>,
}

/// The network side of `info`.
#[derive(Default)]
pub struct NetState {
    pub alone_since: u64,
    pub known_addrs: usize,
    pub retry_at: u64,
    pub dial_error: String,
}

/// An address in the book: how often it failed in a row, when to try it again,
/// and whether the operator gave it (`--peer`: never forgotten).
#[derive(Clone, Copy, Debug, Default)]
struct Entry {
    fails: u32,
    next: u64,
    configured: bool,
    /// who answered there: no need to dial it while they are connected
    peer: Option<PeerId>,
}

/// Where to try an address that failed `fails` times in a row: a QUIC address and
/// the same node over WebSocket take turns, so blocked UDP costs one attempt.
fn attempt(a: &Multiaddr, fails: u32) -> Multiaddr {
    ws::fallback(a)
        .filter(|_| fails % 2 == 1)
        .unwrap_or_else(|| a.clone())
}

/// The public addresses of a node, to check that it can be reached there.
struct Check {
    addrs: Vec<Multiaddr>,
    next: u64,
    fails: u32,
}

/// Dial one public node whose check is due, on a connection of its own (from a new
/// port, so a hole our connection made in its NAT does not help it answer).
fn check(
    swarm: &mut libp2p::Swarm<Behaviour>,
    checks: &mut HashMap<PeerId, Check>,
    checking: &mut HashMap<libp2p::swarm::ConnectionId, PeerId>,
) {
    let t = now();
    let due = checks
        .iter_mut()
        .filter(|(_, c)| c.next <= t)
        .min_by_key(|(_, c)| c.next);
    let Some((p, c)) = due else { return };
    // not again until this one has had its chance
    c.next = t + 60;
    let both = c
        .addrs
        .iter()
        .flat_map(|a| [Some(a.clone()), ws::fallback(a)]);
    let opts = DialOpts::peer_id(*p)
        .condition(PeerCondition::Always)
        .addresses(both.flatten().collect())
        .allocate_new_port()
        .build();
    checking.insert(opts.connection_id(), *p);
    if let Err(e) = swarm.dial(opts) {
        tracing::debug!(peer = %p, error = %e, "check failed");
    }
}

/// An address without its `/p2p/<id>` ending.
fn bare(a: &Multiaddr) -> Multiaddr {
    a.iter()
        .filter(|p| !matches!(p, Protocol::P2p(_)))
        .collect()
}
/// Through a relay (where a relayed peer dialed us, its address is its id alone)?
fn is_relayed(a: &Multiaddr) -> bool {
    a.iter().any(|p| matches!(p, Protocol::P2pCircuit))
        || matches!(a.iter().next(), None | Some(Protocol::P2p(_)))
}

/// Wait before retrying an address that failed `fails` times in a row: 4 s,
/// doubling, at most a minute while alone, else 5 minutes for `--peer`
/// addresses and an hour for the rest.
fn backoff(fails: u32, configured: bool, alone: bool) -> u64 {
    let cap = if alone {
        60
    } else if configured {
        300
    } else {
        3600
    };
    (2u64 << fails.min(16)).min(cap)
}

/// Addresses worth remembering from those a peer announces: public ones, or any
/// when we reached that peer on a private network ourselves (a LAN, tests).
fn worth_dialing(addr: &Multiaddr, via: &Multiaddr) -> bool {
    let unspecified = addr.iter().any(|p| {
        matches!(p, Protocol::Ip4(ip) if ip.is_unspecified())
            || matches!(p, Protocol::Ip6(ip) if ip.is_unspecified())
    });
    // over WebSocket, `via` may be a proxy in front of us: it says nothing about the peer
    !unspecified && (is_global(addr) || !(is_global(via) || ws::is_ws(via)))
}

enum Cmd {
    Dial(Multiaddr),
    /// addresses a peer suggested
    Learn(PeerId, Vec<Multiaddr>),
    Publish(Vec<String>, Vec<u8>),
    Subscribe(String),
    Unsubscribe(String),
    Request(
        PeerId,
        pb::PeerRequest,
        oneshot::Sender<Result<pb::PeerResponse, String>>,
    ),
    Respond(ResponseChannel<pb::PeerResponse>, pb::PeerResponse),
    /// who announced they hold posts under this anchor
    FindProviders(H32, mpsc::UnboundedSender<PeerId>),
    /// announce exactly these anchors
    SetProvided(BTreeSet<H32>),
    /// close every connection and stop; the sender is dropped once stopped
    Stop(#[allow(dead_code)] oneshot::Sender<()>),
}

pub struct P2p {
    pub peer_id: PeerId,
    cmd: mpsc::UnboundedSender<Cmd>,
    /// for WebSocket connections from the HTTP port; none on an outbound-only node
    pub door: Option<ws::Door>,
    pub state: Mutex<State>,
}

impl P2p {
    pub fn dial(&self, addr: Multiaddr) {
        let _ = self.cmd.send(Cmd::Dial(addr));
    }
    pub fn publish(&self, topics: Vec<String>, data: Vec<u8>) {
        let _ = self.cmd.send(Cmd::Publish(topics, data));
    }
    /// Subscribe to exactly these topics.
    pub fn set_topics(&self, want: BTreeSet<String>) {
        let mut st = self.state.lock();
        for t in st.topics.difference(&want) {
            let _ = self.cmd.send(Cmd::Unsubscribe(t.clone()));
        }
        for t in want.difference(&st.topics) {
            let _ = self.cmd.send(Cmd::Subscribe(t.clone()));
        }
        st.topics = want;
    }
    pub async fn request(
        &self,
        peer: PeerId,
        req: pb::PeerRequest,
    ) -> Result<pb::PeerResponse, String> {
        // a peer just found (e.g. a provider) may still be connecting: give it a moment
        let end = tokio::time::Instant::now() + Duration::from_secs(5);
        while !self.state.lock().peers.contains_key(&peer) && tokio::time::Instant::now() < end {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let (tx, rx) = oneshot::channel();
        self.cmd
            .send(Cmd::Request(peer, req, tx))
            .map_err(|_| "network stopped".to_string())?;
        rx.await.map_err(|_| "network stopped".to_string())?
    }
    /// Peers that announced they hold posts under `anchor` (Kademlia provider
    /// records), at most a handful; they are being dialed when this returns.
    pub async fn find_providers(&self, anchor: H32) -> Vec<PeerId> {
        let (tx, mut rx) = mpsc::unbounded_channel();
        if self.cmd.send(Cmd::FindProviders(anchor, tx)).is_err() {
            return vec![];
        }
        // the first one may take a DHT walk; others found soon after are welcome too
        let mut found = vec![];
        let mut until = tokio::time::Instant::now() + Duration::from_secs(6);
        while let Ok(Some(p)) = tokio::time::timeout_at(until, rx.recv()).await {
            if found.is_empty() {
                until = until.min(tokio::time::Instant::now() + Duration::from_millis(400));
            }
            found.push(p);
        }
        found
    }
    fn set_provided(&self, anchors: BTreeSet<H32>) {
        let _ = self.cmd.send(Cmd::SetProvided(anchors));
    }
    pub fn peers(&self) -> Vec<(PeerId, PeerInfo)> {
        self.state
            .lock()
            .peers
            .iter()
            .map(|(p, i)| (*p, i.clone()))
            .collect()
    }
    pub fn peer_count(&self) -> usize {
        self.state.lock().peers.len()
    }
    pub fn listen_addrs(&self) -> Vec<Multiaddr> {
        self.state.lock().listen.clone()
    }
    /// Close every connection (peers are told, so they notice at once) and stop
    /// networking; returns once done, or after 3 s. The node keeps serving its API.
    pub async fn stop(&self) {
        let (tx, rx) = oneshot::channel();
        if self.cmd.send(Cmd::Stop(tx)).is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(3), rx).await;
        }
    }
}

/// Dial addresses from the book that are due, up to `want`, then peers Kademlia
/// knows about. Returns how many dials started.
fn fill(
    swarm: &mut libp2p::Swarm<Behaviour>,
    book: &mut HashMap<Multiaddr, Entry>,
    dialing: &mut HashMap<libp2p::swarm::ConnectionId, Multiaddr>,
    history: &Mutex<History>,
    me: PeerId,
    mut want: usize,
) -> usize {
    let connected: HashSet<PeerId> = swarm.connected_peers().copied().collect();
    let t = now();
    let mut due: Vec<(Multiaddr, Entry)> = book
        .iter()
        .filter(|(a, e)| e.next <= t && !dialing.values().any(|d| d == *a) && !e.peer.is_some_and(|p| connected.contains(&p))
            && !matches!(a.iter().last(), Some(Protocol::P2p(p)) if connected.contains(&p) || p == me))
        .map(|(a, e)| (a.clone(), *e))
        .collect();
    // the operator's addresses first, then those that failed least, and of these
    // the nodes that were the most reliable
    {
        let h = history.lock();
        let rank = |a: &Multiaddr, e: &Entry| {
            let id = e.peer.or_else(|| match a.iter().last() {
                Some(Protocol::P2p(p)) => Some(p),
                _ => None,
            });
            id.map_or(0.0, |p| h.reliability(&p, t))
        };
        due.sort_by_cached_key(|(a, e)| {
            let r = (rank(a, e) * 1e6) as u32;
            (!e.configured, e.fails, std::cmp::Reverse(r))
        });
    }
    let mut started = 0;
    for (a, e) in due.into_iter().take(want) {
        let opts = DialOpts::unknown_peer_id()
            .address(attempt(&a, e.fails))
            .build();
        dialing.insert(opts.connection_id(), a.clone());
        // not again until this attempt has had its chance
        book.entry(a.clone()).or_default().next = t + 30;
        if let Err(e) = swarm.dial(opts) {
            tracing::debug!(addr = %a, error = %e, "dial failed");
        }
        want = want.saturating_sub(1);
        started += 1;
    }
    let found: Vec<PeerId> = swarm
        .behaviour_mut()
        .kad
        .kbuckets()
        .flat_map(|b| b.iter().map(|e| *e.node.key.preimage()).collect::<Vec<_>>())
        .filter(|p| !connected.contains(p) && *p != me)
        .take(want)
        .collect();
    for p in found {
        let _ = swarm.dial(DialOpts::peer_id(p).build());
        started += 1;
    }
    started
}

/// Mirror the address book into `State` for `info`.
fn report(
    book: &HashMap<Multiaddr, Entry>,
    dialing: &HashMap<libp2p::swarm::ConnectionId, Multiaddr>,
    p2p: &P2p,
) {
    let retry_at = book
        .iter()
        .filter(|(a, _)| !dialing.values().any(|d| d == *a))
        .map(|(_, e)| e.next)
        .min()
        .unwrap_or(0);
    let mut st = p2p.state.lock();
    st.known_addrs = book.len();
    st.retry_at = retry_at;
}

/// Start the swarm for `node`, listening on `listen` (the node's `host:port`).
pub fn start(node: &Arc<Node>) -> Result<Arc<P2p>, String> {
    let key = identity(&node.keys)?;
    let peer_id = key.public().to_peer_id();
    let (transport, door) = ws::transport(&key)?;
    let mut swarm = libp2p::SwarmBuilder::with_existing_identity(key)
        .with_tokio()
        .with_other_transport(|_| transport)
        .map_err(|e| format!("p2p transport: {e}"))?
        .with_relay_client(noise::Config::new, yamux::Config::default)
        .map_err(|e| format!("p2p relay: {e}"))?
        .with_behaviour(|key, relay_client| {
            let gossip_cfg = gossipsub::ConfigBuilder::default()
                .max_transmit_size(MAX_GOSSIP)
                .validation_mode(gossipsub::ValidationMode::Anonymous)
                .validate_messages()
                // the same event on the same topic is the same message, whoever publishes it
                .message_id_fn(|m: &gossipsub::Message| {
                    let id = pb::decode::<pb::Event>(&m.data)
                        .ok()
                        .and_then(Event::from_pb)
                        .map(|e| e.id.0.to_vec())
                        .unwrap_or_default();
                    MessageId::from([m.topic.as_str().as_bytes(), b"\0", &id].concat())
                })
                .build()
                .map_err(|e| e.to_string())?;
            let gossip =
                gossipsub::Behaviour::new(gossipsub::MessageAuthenticity::Anonymous, gossip_cfg)?;
            let mut kcfg = kad::Config::new(KAD_PROTOCOL);
            kcfg.set_query_timeout(Duration::from_secs(30));
            kcfg.set_provider_publication_interval(Some(Duration::from_secs(6 * 3600)));
            kcfg.set_provider_record_ttl(Some(Duration::from_secs(24 * 3600)));
            let kad = kad::Behaviour::with_config(
                key.public().to_peer_id(),
                kad::store::MemoryStore::new(key.public().to_peer_id()),
                kcfg,
            );
            let req = request_response::Behaviour::with_codec(
                Codec,
                [(REQ_PROTOCOL, ProtocolSupport::Full)],
                request_response::Config::default()
                    .with_request_timeout(Duration::from_secs(20))
                    .with_max_concurrent_streams(64),
            );
            let public = node.cfg.public_addr.is_some();
            Ok(Behaviour {
                relay: Toggle::from(
                    public
                        .then(|| relay::Behaviour::new(key.public().to_peer_id(), relay_config())),
                ),
                relay_client,
                dcutr: dcutr::Behaviour::new(key.public().to_peer_id()),
                identify: identify::Behaviour::new(
                    identify::Config::new(ID_PROTOCOL.into(), key.public())
                        .with_agent_version(format!("sametra/{}", env!("CARGO_PKG_VERSION"))),
                ),
                ping: ping::Behaviour::default(),
                kad,
                gossip,
                req,
            })
        })
        .map_err(|e| format!("p2p: {e}"))?
        .with_swarm_config(|c| c.with_idle_connection_timeout(Duration::from_secs(120)))
        .build();

    let listen = listen_addr(&node.cfg.listen)?;
    // an outbound-only node never listens: it is reached through relays only
    if !node.cfg.outbound_only {
        swarm
            .listen_on(listen.clone())
            .map_err(|e| format!("p2p listen {listen}: {e}"))?;
        // and over WebSocket, through the HTTP port
        if let Some(a) = ws::fallback(&listen) {
            swarm
                .listen_on(a.clone())
                .map_err(|e| format!("p2p listen {a}: {e}"))?;
        }
    }
    if let Some(p) = &node.cfg.public_addr {
        let a = parse_addr(p)?;
        swarm.add_external_address(a);
        swarm.behaviour_mut().kad.set_mode(Some(kad::Mode::Server));
    }
    let (tx, rx) = mpsc::unbounded_channel();
    let p2p = Arc::new(P2p {
        peer_id,
        cmd: tx,
        door: (!node.cfg.outbound_only).then_some(door),
        state: Mutex::default(),
    });
    tokio::spawn(run(swarm, rx, Arc::downgrade(node), p2p.clone()));
    Ok(p2p)
}

/// QUIC on the UDP port with the same number as the node's TCP listener.
fn listen_addr(listen: &str) -> Result<Multiaddr, String> {
    let sa: std::net::SocketAddr = listen
        .parse()
        .map_err(|_| format!("--listen '{listen}': expected ip:port"))?;
    let ip = match sa.ip() {
        std::net::IpAddr::V4(ip) => Protocol::Ip4(ip),
        std::net::IpAddr::V6(ip) => Protocol::Ip6(ip),
    };
    Ok(Multiaddr::empty()
        .with(ip)
        .with(Protocol::Udp(sa.port()))
        .with(Protocol::QuicV1))
}

/// Nanoseconds since the epoch: an id of last resort when the OS has no randomness.
pub(crate) fn nanos() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

async fn run(
    mut swarm: libp2p::Swarm<Behaviour>,
    mut rx: mpsc::UnboundedReceiver<Cmd>,
    node: Weak<Node>,
    p2p: Arc<P2p>,
) {
    let mut pending: HashMap<OutboundRequestId, oneshot::Sender<Result<pb::PeerResponse, String>>> =
        HashMap::new();
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    // the address book: where peers were reached, and when to try again
    let mut book: HashMap<Multiaddr, Entry> = HashMap::new();
    let mut dialing: HashMap<libp2p::swarm::ConnectionId, Multiaddr> = HashMap::new();
    let hello = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut finding: HashMap<kad::QueryId, (mpsc::UnboundedSender<PeerId>, Vec<PeerId>)> =
        HashMap::new();
    let mut routed = false;
    // relays holding a slot for us: peer -> the listener on its circuit address
    let mut relays: HashMap<PeerId, libp2p::core::transport::ListenerId> = HashMap::new();
    let mut ticks = 0u64;
    // public nodes whose addresses this node checks, for its history
    let mut checks: HashMap<PeerId, Check> = HashMap::new();
    let mut checking: HashMap<libp2p::swarm::ConnectionId, PeerId> = HashMap::new();
    if let Some(n) = node.upgrade() {
        let configured: Vec<&String> = n.cfg.peers.iter().collect();
        // this node's own address is no peer: the first node of a network (the
        // default peer itself) would otherwise dial itself
        let me = n
            .cfg
            .public_addr
            .as_deref()
            .and_then(|p| parse_addr(p).ok());
        for a in n.cfg.peers.iter().chain(n.saved_peers().iter()) {
            match parse_addr(a) {
                Ok(m) if Some(&m) == me.as_ref() => {
                    tracing::debug!(peer = %a, "skipping peer address: it is this node's own");
                }
                Ok(m) => {
                    book.entry(m).or_default().configured |= configured.contains(&a);
                }
                Err(e) => tracing::warn!(peer = %a, error = %e, "skipping peer address"),
            }
        }
        for (p, r) in n.history.lock().iter() {
            let a = r.addr.clone();
            checks.insert(
                *p,
                Check {
                    addrs: vec![a.clone()],
                    next: r.last + CHECK,
                    fails: 0,
                },
            );
            if r.streak < 8 {
                book.entry(a.with_p2p(*p).unwrap_or_else(|a| a))
                    .or_default();
            }
        }
        if book.is_empty() {
            if n.cfg.public_addr.is_some() {
                tracing::info!(
                    "no other peers to connect to: others join the network through this node"
                );
            } else {
                tracing::warn!(
                    "no peers to connect to: this node is on its own until one dials it (start it with --peer host:port to join a network)"
                );
            }
        }
    }
    p2p.state.lock().alone_since = now();
    loop {
        tokio::select! {
            cmd = rx.recv() => {
                let Some(cmd) = cmd else { break };
                let b = swarm.behaviour_mut();
                match cmd {
                    Cmd::Stop(_done) => {
                        // say goodbye, so peers notice at once rather than by timeout
                        let peers: Vec<PeerId> = swarm.connected_peers().copied().collect();
                        for p in peers {
                            let _ = swarm.disconnect_peer_id(p);
                        }
                        let until = tokio::time::Instant::now() + Duration::from_secs(2);
                        while swarm.connected_peers().next().is_some() {
                            tokio::select! {
                                _ = swarm.select_next_some() => {}
                                _ = tokio::time::sleep_until(until) => break,
                            }
                        }
                        break;
                    }
                    Cmd::Dial(a) => {
                        book.entry(a.clone()).or_default();
                        let opts = DialOpts::unknown_peer_id().address(a.clone()).build();
                        let id = opts.connection_id();
                        dialing.insert(id, a.clone());
                        if let Err(e) = swarm.dial(opts) {
                            tracing::debug!(addr = %a, error = %e, "dial failed");
                        }
                    }
                    Cmd::Learn(from, addrs) => {
                        let mut new = 0;
                        for a in addrs {
                            // one we are connected to, but only through a relay: try it directly
                            if let Some(Protocol::P2p(p)) = a.iter().last()
                                && p2p.state.lock().peers.get(&p).is_some_and(|i| is_relayed(&i.addr))
                                && !checks.contains_key(&p)
                            {
                                checks.insert(p, Check { addrs: vec![bare(&a)], next: 0, fails: 0 });
                            }
                            if book.len() < MAX_BOOK && !book.contains_key(&a) {
                                book.insert(a, Entry::default());
                                new += 1;
                            }
                        }
                        if new > 0 {
                            tracing::info!(%from, new, "a peer suggested nodes to connect to");
                            if let Some(n) = node.upgrade() {
                                let outbound = p2p.state.lock().peers.values().filter(|p| p.outbound).count();
                                fill(&mut swarm, &mut book, &mut dialing, &n.history, p2p.peer_id, n.cfg.max_peers.saturating_sub(outbound));
                            }
                        }
                    }
                    Cmd::Publish(topics, data) => {
                        for t in topics {
                            match b.gossip.publish(IdentTopic::new(&t), data.clone()) {
                                Ok(_) | Err(gossipsub::PublishError::Duplicate) => {}
                                Err(gossipsub::PublishError::NoPeersSubscribedToTopic) => tracing::trace!(topic = %t, "nobody listens on this topic yet"),
                                Err(e) => tracing::debug!(topic = %t, error = %e, "publish failed"),
                            }
                        }
                    }
                    Cmd::Subscribe(t) => { let _ = b.gossip.subscribe(&IdentTopic::new(t)); }
                    Cmd::Unsubscribe(t) => { b.gossip.unsubscribe(&IdentTopic::new(t)); }
                    Cmd::Request(peer, r, back) => {
                        let id = b.req.send_request(&peer, r);
                        pending.insert(id, back);
                    }
                    Cmd::Respond(ch, r) => { let _ = b.req.send_response(ch, r); }
                    Cmd::FindProviders(anchor, back) => {
                        let id = b.kad.get_providers(kad::RecordKey::new(&anchor.0));
                        finding.insert(id, (back, vec![]));
                    }
                    Cmd::SetProvided(want) => {
                        let mut st = p2p.state.lock();
                        for a in st.provided.difference(&want) {
                            b.kad.stop_providing(&kad::RecordKey::new(&a.0));
                        }
                        for a in want.difference(&st.provided) {
                            let _ = b.kad.start_providing(kad::RecordKey::new(&a.0));
                        }
                        if !want.is_empty() && want != st.provided {
                            tracing::debug!(anchors = want.len(), "announcing anchors");
                        }
                        st.provided = want;
                    }
                }
            }
            ev = swarm.select_next_some() => {
                let Some(n) = node.upgrade() else { break };
                match ev {
                    SwarmEvent::NewListenAddr { address, .. } => {
                        tracing::info!(addr = %address, "p2p listening");
                        // reachable through a relay: tell the DHT, so our provider
                        // records carry this address
                        if address.iter().any(|p| matches!(p, Protocol::P2pCircuit)) {
                            swarm.add_external_address(address.clone());
                        }
                        p2p.state.lock().listen.push(address.with_p2p(p2p.peer_id).unwrap_or_else(|a| a));
                    }
                    SwarmEvent::ConnectionEstablished { peer_id, endpoint, num_established, connection_id, .. } => {
                        let outbound = endpoint.is_dialer();
                        let addr = endpoint.get_remote_address().clone();
                        if let Some(a) = dialing.remove(&connection_id) {
                            let e = book.entry(a).or_default();
                            (e.fails, e.next, e.peer) = (0, 0, Some(peer_id));
                        }
                        if let Some(p) = checking.remove(&connection_id)
                            && let Some(c) = checks.get_mut(&p)
                        {
                            // the address as it was announced, whichever way got through
                            let got = bare(&addr);
                            let at = c.addrs.iter().find(|a| **a == got || ws::fallback(a).is_some_and(|f| bare(&f) == got));
                            if let Some(a) = at {
                                n.history.lock().reached(p, a.clone(), now());
                                (c.fails, c.next) = (0, now() + CHECK);
                                tracing::debug!(peer = %p, addr = %a, "a public node: reached at its address");
                            }
                            // one connection is enough, unless the other is through a
                            // relay: then this is the better one
                            if let Some(i) = p2p.state.lock().peers.get_mut(&p) {
                                if is_relayed(&i.addr) {
                                    tracing::info!(peer = %p, %addr, "connected directly, no longer through a relay");
                                    (i.addr, i.outbound) = (addr.clone(), true);
                                } else {
                                    swarm.close_connection(connection_id);
                                }
                            }
                        }
                        let was_alone = std::mem::take(&mut p2p.state.lock().alone_since);
                        if was_alone > 0 {
                            // back on the network: rejoin the DHT and announce what we hold
                            // again (on the first route); `catch_up` below fetches what we missed
                            tracing::info!(peer = %peer_id, alone_for = now().saturating_sub(was_alone), "connected to the network");
                            routed = false;
                            p2p.state.lock().dial_error.clear();
                        }
                        if num_established.get() == 1 {
                            tracing::info!(peer = %peer_id, %addr, outbound, "peer connected");
                            p2p.state.lock().peers.insert(peer_id, PeerInfo { addr: addr.clone(), outbound, since: now(), topics: HashSet::new(), features: vec![], agent: String::new() });
                            if outbound {
                                swarm.behaviour_mut().kad.add_address(&peer_id, addr);
                            }
                            if was_alone > 0 && swarm.behaviour_mut().kad.kbuckets().any(|b| b.num_entries() > 0) {
                                let _ = swarm.behaviour_mut().kad.bootstrap();
                            }
                            let (n, p) = (n.clone(), p2p.clone());
                            tokio::spawn(async move { catch_up(&n, &p, peer_id).await });
                        }
                    }
                    SwarmEvent::ListenerClosed { listener_id, addresses, .. } => {
                        // a relay slot ended (the relay left, or the reservation ran
                        // out): take another when a relaying peer is next identified
                        relays.retain(|_, l| *l != listener_id);
                        for a in addresses {
                            swarm.remove_external_address(&a);
                        }
                    }
                    SwarmEvent::ConnectionClosed { peer_id, num_established: 0, cause, .. } => {
                        if let Some(l) = relays.remove(&peer_id) {
                            swarm.remove_listener(l);
                        }
                        let alone = {
                            let mut st = p2p.state.lock();
                            st.peers.remove(&peer_id);
                            st.peers.is_empty() && st.alone_since == 0
                        };
                        tracing::info!(peer = %peer_id, cause = ?cause.map(|c| c.to_string()), "peer disconnected");
                        if alone {
                            // the last one: look for the network again, every address at once
                            tracing::warn!(known = book.len(), "lost every peer; reconnecting");
                            p2p.state.lock().alone_since = now();
                            for e in book.values_mut() {
                                (e.fails, e.next) = (0, 0);
                            }
                            fill(&mut swarm, &mut book, &mut dialing, &n.history, p2p.peer_id, n.cfg.max_peers);
                            report(&book, &dialing, &p2p);
                        }
                    }
                    SwarmEvent::OutgoingConnectionError { connection_id, error, .. } => {
                        // the address leads back to this node (its own name, or an
                        // address that reaches it): never a peer, so not again
                        if matches!(error, libp2p::swarm::DialError::LocalPeerId { .. }) {
                            if let Some(a) = dialing.remove(&connection_id) {
                                tracing::info!(addr = %a, "that address is this node itself; not dialing it again");
                                book.remove(&a);
                                report(&book, &dialing, &p2p);
                            }
                            continue;
                        }
                        if let Some(p) = checking.remove(&connection_id) {
                            // with no peers at all, the trouble is likely on our side
                            let alone = p2p.state.lock().alone_since > 0;
                            if let Some(c) = checks.get_mut(&p) {
                                if !alone {
                                    c.fails += 1;
                                    n.history.lock().failed(&p);
                                }
                                c.next = now() + (300u64 << c.fails.min(4)).min(CHECK);
                                tracing::debug!(peer = %p, %error, fails = c.fails, "not reached at its address");
                                // one that never answered is not worth checking for long
                                if c.fails >= 8 && n.history.lock().get(&p).is_none() {
                                    checks.remove(&p);
                                }
                            }
                            continue;
                        }
                        if let Some(a) = dialing.remove(&connection_id) {
                            let alone = p2p.state.lock().alone_since > 0;
                            let e = book.entry(a.clone()).or_default();
                            e.fails += 1;
                            let wait = backoff(e.fails, e.configured, alone);
                            e.next = now() + wait;
                            let (fails, configured) = (e.fails, e.configured);
                            let tried = attempt(&a, fails - 1);
                            if fails == 1 {
                                tracing::warn!(addr = %tried, %error, retry_in = wait, "dial failed");
                            } else {
                                tracing::debug!(addr = %tried, %error, fails, retry_in = wait, "dial failed again");
                            }
                            // addresses peers announced are forgotten after 8 failures in a row
                            if !configured && fails >= 8 {
                                book.remove(&a);
                            }
                            p2p.state.lock().dial_error = format!("{tried}: {error}");
                            report(&book, &dialing, &p2p);
                        }
                    }
                    SwarmEvent::Behaviour(BehaviourEvent::Identify(identify::Event::Received { peer_id, info, .. })) => {
                        if let Some(p) = p2p.state.lock().peers.get_mut(&peer_id) {
                            p.agent = info.agent_version.chars().take(100).collect();
                        }
                        // a node with no public address keeps a reservation on up to
                        // RELAYS relaying peers, so others can reach it through them
                        if n.cfg.public_addr.is_none()
                            && info.protocols.contains(&relay::HOP_PROTOCOL_NAME)
                            && relays.len() < RELAYS
                            && !relays.contains_key(&peer_id)
                            && let Some(via) = p2p.state.lock().peers.get(&peer_id).map(|p| p.addr.clone())
                            && !via.iter().any(|p| matches!(p, Protocol::P2pCircuit))
                        {
                            let circuit = via.with_p2p(peer_id).unwrap_or_else(|a| a).with(Protocol::P2pCircuit);
                            match swarm.listen_on(circuit.clone()) {
                                Ok(l) => {
                                    tracing::info!(relay = %peer_id, "reserving a slot on a relay");
                                    relays.insert(peer_id, l);
                                }
                                Err(e) => tracing::debug!(relay = %peer_id, error = %e, "could not reserve a relay slot"),
                            }
                        }
                        if info.protocols.contains(&KAD_PROTOCOL) {
                            // a peer that serves the DHT: remember where it can be dialed,
                            // so it can be found again if we lose touch
                            let via = p2p.state.lock().peers.get(&peer_id).map(|p| p.addr.clone());
                            // and check that it is a public node, for the history
                            let direct: Vec<Multiaddr> = info.listen_addrs.iter()
                                .filter(|a| !is_relayed(a) && via.as_ref().is_some_and(|v| worth_dialing(a, v)))
                                .map(bare)
                                .take(4)
                                .collect();
                            if !direct.is_empty() && (checks.contains_key(&peer_id) || checks.len() < MAX_BOOK) {
                                let c = checks.entry(peer_id).or_insert(Check { addrs: vec![], next: 0, fails: 0 });
                                if c.addrs.iter().any(|a| !direct.contains(a)) || c.addrs.is_empty() {
                                    c.next = 0;
                                }
                                c.addrs = direct;
                            }
                            for a in info.listen_addrs {
                                if via.as_ref().is_some_and(|v| worth_dialing(&a, v)) {
                                    let full = if matches!(a.iter().last(), Some(Protocol::P2p(_))) { a.clone() } else { a.clone().with(Protocol::P2p(peer_id)) };
                                    book.entry(full).or_default();
                                }
                                swarm.behaviour_mut().kad.add_address(&peer_id, a);
                            }
                            if !routed {
                                routed = true;
                                let provided = p2p.state.lock().provided.clone();
                                for a in provided {
                                    let _ = swarm.behaviour_mut().kad.start_providing(kad::RecordKey::new(&a.0));
                                }
                            }
                        }
                    }
                    SwarmEvent::Behaviour(BehaviourEvent::Kad(ev)) => match ev {
                        kad::Event::OutboundQueryProgressed { id, result: kad::QueryResult::GetProviders(r), step, .. } => {
                            let mut done = step.last;
                            match r {
                                Ok(kad::GetProvidersOk::FoundProviders { providers, .. }) => {
                                    if let Some((back, found)) = finding.get_mut(&id) {
                                        for p in providers {
                                            if p == p2p.peer_id || found.contains(&p) {
                                                continue;
                                            }
                                            // dial now, while the query still knows their addresses
                                            if !swarm.is_connected(&p) {
                                                let _ = swarm.dial(DialOpts::peer_id(p).build());
                                            }
                                            found.push(p);
                                            let _ = back.send(p);
                                        }
                                        if found.len() >= 8 {
                                            done = true;
                                            if let Some(mut q) = swarm.behaviour_mut().kad.query_mut(&id) {
                                                q.finish();
                                            }
                                        }
                                    }
                                }
                                Ok(kad::GetProvidersOk::FinishedWithNoAdditionalRecord { .. }) | Err(_) => done = true,
                            }
                            if done {
                                finding.remove(&id); // closes the channel: no more to come
                            }
                        }
                        kad::Event::RoutingUpdated { .. } if !routed => {
                            // the first route: announce what we hold now that someone can store it
                            routed = true;
                            let provided = p2p.state.lock().provided.clone();
                            for a in provided {
                                let _ = swarm.behaviour_mut().kad.start_providing(kad::RecordKey::new(&a.0));
                            }
                        }
                        _ => {}
                    },
                    SwarmEvent::Behaviour(BehaviourEvent::Gossip(ev)) => match ev {
                        gossipsub::Event::Message { propagation_source, message_id, message } => {
                            let acc = match pb::decode::<pb::Event>(&message.data).ok().and_then(Event::from_pb) {
                                None => MessageAcceptance::Reject,
                                Some(e) => match n.ingest(e, ORIGIN_P2P, false) {
                                    Ok((e, new)) => {
                                        // bridge: new to us, so pass it on to its other topics
                                        if new {
                                            n.gossip(&e, Some(message.topic.as_str()));
                                        }
                                        MessageAcceptance::Accept
                                    }
                                    Err(m) if m.starts_with("invalid") => MessageAcceptance::Reject,
                                    Err(_) => MessageAcceptance::Ignore,
                                },
                            };
                            swarm.behaviour_mut().gossip.report_message_validation_result(&message_id, &propagation_source, acc);
                        }
                        gossipsub::Event::Subscribed { peer_id, topic } => {
                            let topic = topic.into_string();
                            // a new listener for metadata: introduce ourselves (presence, IPFS peer)
                            // (peers joining together get one heartbeat, a moment later)
                            if topic == META && !hello.swap(true, std::sync::atomic::Ordering::Relaxed) {
                                let (n, hello) = (n.clone(), hello.clone());
                                tokio::spawn(async move {
                                    tokio::time::sleep(Duration::from_millis(300)).await;
                                    hello.store(false, std::sync::atomic::Ordering::Relaxed);
                                    n.heartbeat();
                                });
                            }
                            if let Some(p) = p2p.state.lock().peers.get_mut(&peer_id) {
                                p.topics.insert(topic);
                            }
                        }
                        gossipsub::Event::Unsubscribed { peer_id, topic } => {
                            if let Some(p) = p2p.state.lock().peers.get_mut(&peer_id) {
                                p.topics.remove(&topic.into_string());
                            }
                        }
                        _ => {}
                    },
                    SwarmEvent::Behaviour(BehaviourEvent::Req(ev)) => match ev {
                        request_response::Event::Message { peer, message: request_response::Message::Request { request, channel, .. }, .. } => {
                            let (n, tx) = (n.clone(), p2p.cmd.clone());
                            tokio::spawn(async move {
                                let mut r = answer(&n, peer, request).await;
                                r.features = FEATURES.iter().map(|f| f.to_string()).collect();
                                let _ = tx.send(Cmd::Respond(channel, r));
                            });
                        }
                        request_response::Event::Message { peer, message: request_response::Message::Response { request_id, response }, .. } => {
                            if let Some(p) = p2p.state.lock().peers.get_mut(&peer) {
                                p.features = response.features.iter().take(64).map(|f| f.chars().take(64).collect()).collect();
                            }
                            if let Some(back) = pending.remove(&request_id) {
                                let _ = back.send(Ok(response));
                            }
                        }
                        request_response::Event::OutboundFailure { request_id, error, .. } => {
                            if let Some(back) = pending.remove(&request_id) {
                                let _ = back.send(Err(error.to_string()));
                            }
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            _ = tick.tick() => {
                let Some(n) = node.upgrade() else { break };
                // keep up to max_peers outbound connections: the address book first,
                // then peers Kademlia knows about
                let outbound = p2p.state.lock().peers.values().filter(|p| p.outbound).count();
                if outbound < n.cfg.max_peers {
                    fill(&mut swarm, &mut book, &mut dialing, &n.history, p2p.peer_id, n.cfg.max_peers - outbound);
                }
                check(&mut swarm, &mut checks, &mut checking);
                {
                    let (t, mut h) = (now(), n.history.lock());
                    for p in swarm.connected_peers() {
                        h.seen(p, t);
                    }
                    // checks follow what the history and the connections still hold
                    checks.retain(|p, _| h.get(p).is_some() || swarm.is_connected(p));
                }
                report(&book, &dialing, &p2p);
                // refresh the DHT routing table every 30 s
                if ticks.is_multiple_of(6) && swarm.behaviour_mut().kad.kbuckets().any(|b| b.num_entries() > 0) {
                    let _ = swarm.behaviour_mut().kad.bootstrap();
                }
                n.remember_peers(book.iter().filter(|(_, e)| e.fails < 8).map(|(a, _)| a.to_string()).collect());
                // anti-entropy: every 20 s reconcile with one peer, taking turns, so
                // what a peer fetched by catching up (old news to gossip) still reaches
                // everyone, e.g. both sides' history after a split network heals
                if ticks % 4 == 3 {
                    let mut peers: Vec<PeerId> = p2p.state.lock().peers.keys().copied().collect();
                    peers.sort();
                    if let Some(peer) = peers.get((ticks / 4) as usize % peers.len().max(1)).copied() {
                        let (n, p) = (n.clone(), p2p.clone());
                        tokio::spawn(async move { catch_up(&n, &p, peer).await });
                    }
                }
                // soon after start, with few connections: ask again at every tick, as
                // nodes that joined around the same time become known one by one
                // (later, every catch-up asks)
                if ticks < EAGER && outbound < FEW {
                    let peers: Vec<PeerId> = p2p.state.lock().peers.keys().copied().collect();
                    if let Some(peer) = peers.get(ticks as usize % peers.len().max(1)).copied() {
                        let (n, p) = (n.clone(), p2p.clone());
                        tokio::spawn(async move { ask_for_peers(&n, &p, peer).await });
                    }
                }
                // every minute (and soon after start): announce the anchors we hold posts under
                if ticks % 12 == 1 {
                    let (n, p) = (n.clone(), p2p.clone());
                    tokio::task::spawn_blocking(move || p.set_provided(n.to_provide()));
                }
                ticks += 1;
            }
        }
    }
    tracing::debug!("p2p loop stopped");
}

/// Pull what we missed from a peer that just connected: reconcile everything we
/// keep (or, on a scoped node, what it follows and needs) and fetch the difference.
async fn catch_up(node: &Arc<Node>, p2p: &P2p, peer: PeerId) {
    let filters: Vec<Filter> = node
        .sync_filters(0)
        .into_iter()
        .map(|f| Filter {
            since: None,
            limit: None,
            ..f
        })
        .collect();
    match node.reconcile(peer, filters, false, CATCH_UP_MAX).await {
        Ok((fetched, they_lack)) => tracing::debug!(peer = %peer, fetched, they_lack, "caught up"),
        Err(e) => tracing::debug!(peer = %peer, error = %e, "catch-up failed"),
    }
    ask_for_peers(node, p2p, peer).await;
}

/// While this node wants more connections, ask `peer` whom to connect to (once its
/// answers have shown that it can tell). They go in the address book: this node
/// dials them itself before it counts or passes on any.
async fn ask_for_peers(node: &Node, p2p: &P2p, peer: PeerId) {
    if !p2p.supports(&peer, PEERS) {
        return;
    }
    let via = {
        let mut st = p2p.state.lock();
        let t = now();
        st.asked.retain(|_, at| *at + ASK_AGAIN > t);
        let outbound = st.peers.values().filter(|p| p.outbound).count();
        if outbound >= node.cfg.max_peers || (outbound >= FEW && st.asked.contains_key(&peer)) {
            return;
        }
        let Some(via) = st.peers.get(&peer).map(|p| p.addr.clone()) else {
            return;
        };
        st.asked.insert(peer, t);
        via
    };
    let req = pb::PeerRequest {
        peers: true,
        ..Default::default()
    };
    if let Ok(r) = p2p.request(peer, req).await {
        let good = r
            .peers
            .iter()
            .take(SUGGEST)
            .filter_map(|a| a.parse::<Multiaddr>().ok())
            .filter(|a| {
                matches!(a.iter().last(), Some(Protocol::P2p(p)) if p != p2p.peer_id)
                    && !is_relayed(a)
                    && worth_dialing(a, &via)
            })
            .collect::<Vec<_>>();
        tracing::debug!(from = %peer, suggested = r.peers.len(), usable = good.len(), "asked whom to connect to");
        let _ = p2p.cmd.send(Cmd::Learn(peer, good));
    }
}

/// The nodes to suggest to `peer`, by this node's own history.
fn suggest(node: &Node, peer: PeerId) -> Vec<String> {
    let via = node
        .p2p
        .get()
        .and_then(|p| p.state.lock().peers.get(&peer).map(|i| i.addr.clone()));
    let Some(via) = via else { return vec![] };
    node.history
        .lock()
        .suggest(SUGGEST, now(), |p, a| *p != peer && worth_dialing(a, &via))
        .iter()
        .map(|a| a.to_string())
        .collect()
}
/// Events fetched in one catch-up, at most (the newest first is not guaranteed;
/// later catch-ups and gossip fill the rest).
const CATCH_UP_MAX: usize = 20_000;

/// The (time, id) set of what we hold that matches `filters`, for Negentropy.
fn neg_storage(
    node: &Node,
    filters: &[Filter],
) -> Result<negentropy::NegentropyStorageVector, String> {
    let mut s = negentropy::NegentropyStorageVector::new();
    let mut seen = HashSet::new();
    let st = node.store.lock();
    // times and ids only: the events themselves are not read
    for f in filters {
        for (t, id) in st.times_ids(f, 1_000_000) {
            if seen.insert(id) {
                s.insert(t, neg_id(&id)).map_err(|e| e.to_string())?;
            }
        }
    }
    s.seal().map_err(|e| e.to_string())?;
    Ok(s)
}

/// Answer a peer's request from our store; forward searches that may travel on.
async fn answer(node: &Arc<Node>, peer: PeerId, r: pb::PeerRequest) -> pb::PeerResponse {
    if r.peers {
        return pb::PeerResponse {
            peers: suggest(node, peer),
            ..Default::default()
        };
    }
    let filters: Vec<Filter> = r.filters.iter().take(16).map(Filter::from_pb).collect();
    if !r.negentropy.is_empty() {
        // one reconciliation round: answer with the next message, no events
        let out = neg_storage(node, &filters)
            .and_then(|s| negentropy::Negentropy::owned(s, 0).map_err(|e| e.to_string()))
            .and_then(|mut n| n.reconcile(&r.negentropy).map_err(|e| e.to_string()));
        return match out {
            Ok(m) => pb::PeerResponse {
                negentropy: m,
                ..Default::default()
            },
            Err(e) => pb::PeerResponse {
                error: format!("reconcile: {e}"),
                ..Default::default()
            },
        };
    }
    let search = filters.iter().any(|f| f.search.is_some());
    let hops = r.hops.min(crate::node::MAX_HOPS);
    let mut hits: Vec<Ev> = {
        let st = node.store.lock();
        filters
            .iter()
            .flat_map(|f| st.query(f, if search { 200 } else { 5000 }))
            .collect()
    };
    let mut seen = HashSet::new();
    hits.retain(|e| seen.insert(e.id));
    // by meaning too, when asked and when this node can
    if r.semantic
        && let Some(q) = filters.iter().find_map(|f| f.search.clone())
    {
        let close = node.semantic_hits(&q, 50).await;
        let rest: Vec<Filter> = filters
            .iter()
            .map(|f| Filter {
                search: None,
                limit: None,
                ..f.clone()
            })
            .collect();
        let st = node.store.lock();
        for (id, _) in close {
            if let Some(e) = st.get(&id)
                && rest.iter().any(|f| f.matches(&e))
                && seen.insert(e.id)
            {
                hits.push(e);
            }
        }
    }
    {
        // popularity: found by a search, or fetched by id
        let by_id = filters.iter().any(|f| f.ids.is_some());
        let mut st = node.store.lock();
        for e in hits.iter().take(200) {
            if search {
                st.bump(&e.id, 0.2)
            } else if by_id {
                st.bump(&e.id, 1.0)
            }
        }
    }
    // forward a search further only while few are in flight (shared with clients' searches)
    let slot = (search
        && hops > 0
        && !r.search_id.is_empty()
        && r.search_id.len() <= 64
        && node.fresh_search(&r.search_id))
    .then(|| node.search_slots.clone().try_acquire_owned().ok())
    .flatten();
    if let Some(_slot) = slot {
        let near = node.near_peers(Some(peer));
        let more = node
            .ask_with(
                &near,
                filters,
                crate::node::search_timeout(hops - 1),
                hops - 1,
                Some(r.search_id),
                r.semantic,
            )
            .await;
        for e in more {
            if seen.insert(e.id) {
                hits.push(e);
            }
        }
    }
    pb::PeerResponse {
        events: hits.iter().map(|e| e.to_pb()).collect(),
        ..Default::default()
    }
}

/// Which gossip topics an event goes to.
pub fn topics_for(e: &Event) -> Vec<String> {
    let mut t = vec![ALL.to_string()];
    if crate::node::GLOBAL_KINDS.contains(&e.kind)
        || e.kind == K_HEARTBEAT
        || crate::node::is_mention(e)
    {
        t.push(META.into());
    }
    if e.kind == K_POST {
        t.push(tree_topic(&e.root().unwrap_or(e.id)));
    }
    t
}

impl Node {
    /// The topics this node listens on: everything if it relays everything; the
    /// trees it follows or takes part in otherwise; metadata always.
    pub fn wanted_topics(&self) -> BTreeSet<String> {
        let mut t = BTreeSet::from([META.to_string()]);
        if self.cfg.relay_all {
            t.insert(ALL.into());
            return t;
        }
        let st = self.store.lock();
        for f in self.following.lock().iter() {
            let root = st.get(f).and_then(|e| e.root()).unwrap_or(*f);
            t.insert(tree_topic(&root));
        }
        let mine = st.query(
            &Filter {
                kinds: Some(vec![K_POST]),
                authors: Some(vec![self.keys.pubkey]),
                ..Default::default()
            },
            2000,
        );
        for e in mine {
            t.insert(tree_topic(&e.root().unwrap_or(e.id)));
        }
        t
    }
    /// Re-subscribe after what we follow or take part in changed.
    pub fn update_topics(&self) {
        if let Some(p) = self.p2p.get() {
            p.set_topics(self.wanted_topics());
        }
    }
    /// Spread an event we just stored to the topics it belongs to (except the
    /// one it arrived on: GossipSub already carries it there).
    pub(crate) fn gossip(&self, e: &Event, arrived_on: Option<&str>) {
        if let Some(p) = self.p2p.get() {
            let topics: Vec<String> = topics_for(e)
                .into_iter()
                .filter(|t| Some(t.as_str()) != arrived_on)
                .collect();
            if !topics.is_empty() {
                p.publish(topics, pb::encode(&e.to_pb()));
            }
        }
    }
    /// Connected peers, for `peers` and `info`.
    pub fn peer_list(&self) -> Vec<pb::Peer> {
        let Some(p) = self.p2p.get() else {
            return vec![];
        };
        p.peers()
            .into_iter()
            .map(|(id, i)| pb::Peer {
                addr: i.addr.with_p2p(id).unwrap_or_else(|a| a).to_string(),
                outbound: i.outbound,
                since: i.since,
                features: i.features,
                agent: i.agent,
            })
            .collect()
    }
    pub fn peer_count(&self) -> usize {
        self.p2p.get().map(|p| p.peer_count()).unwrap_or(0)
    }

    /// Send `filters` to up to FANOUT peers (except `exclude`) and collect what
    /// they return until all answered or `timeout` passed. What comes back is
    /// stored (it was asked for).
    pub async fn ask_peers(
        &self,
        filters: Vec<Filter>,
        timeout: Duration,
        hops: u32,
        exclude: Option<PeerId>,
        sid: Option<String>,
    ) -> Vec<Ev> {
        let peers = self.near_peers(exclude);
        self.ask_with(&peers, filters, timeout, hops, sid, false)
            .await
    }

    /// Up to FANOUT connected peers (except `exclude`).
    pub fn near_peers(&self, exclude: Option<PeerId>) -> Vec<PeerId> {
        let Some(p2p) = self.p2p.get() else {
            return vec![];
        };
        p2p.peers()
            .into_iter()
            .map(|x| x.0)
            .filter(|p| Some(*p) != exclude)
            .take(crate::node::FANOUT)
            .collect()
    }

    /// Send `filters` to these peers (connecting if needed) and collect, store
    /// and return what they answer within `timeout`. `semantic`: a search that
    /// peers may also run by meaning.
    pub async fn ask_with(
        &self,
        peers: &[PeerId],
        filters: Vec<Filter>,
        timeout: Duration,
        hops: u32,
        sid: Option<String>,
        semantic: bool,
    ) -> Vec<Ev> {
        let Some(p2p) = self.p2p.get().cloned() else {
            return vec![];
        };
        let req = pb::PeerRequest {
            filters: filters.iter().map(Filter::to_pb).collect(),
            hops,
            search_id: sid.unwrap_or_default(),
            semantic,
            ..Default::default()
        };
        let started = tokio::time::Instant::now();
        let asks = peers.iter().map(|p| {
            let (p2p, req) = (p2p.clone(), req.clone());
            let p = *p;
            async move { tokio::time::timeout(timeout, p2p.request(p, req)).await }
        });
        let answers = libp2p::futures::future::join_all(asks).await;
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut unanswered = 0;
        for a in answers {
            match a {
                Ok(Ok(r)) => {
                    for e in r.events.into_iter().filter_map(Event::from_pb) {
                        if seen.insert(e.id)
                            && let Ok((e, _)) = self.ingest(e, ORIGIN_SYNC, true)
                        {
                            out.push(e);
                        }
                    }
                }
                _ => unanswered += 1,
            }
        }
        tracing::debug!(
            hops,
            asked = peers.len(),
            unanswered,
            found = out.len(),
            ms = started.elapsed().as_millis() as u64,
            "asked peers"
        );
        out
    }

    /// Reconcile the events matching `filters` with `peer` (Negentropy) and fetch
    /// what we lack, up to `max`. `force` keeps them even outside our interests
    /// (they were asked for). Returns (fetched, how many we have that they lack).
    pub async fn reconcile(
        &self,
        peer: PeerId,
        filters: Vec<Filter>,
        force: bool,
        max: usize,
    ) -> Result<(usize, usize), String> {
        let p2p = self.p2p.get().cloned().ok_or("no network")?;
        let storage = neg_storage(self, &filters)?;
        let mut neg =
            negentropy::Negentropy::owned(storage, NEG_FRAME).map_err(|e| e.to_string())?;
        let mut msg = neg.initiate().map_err(|e| e.to_string())?;
        let pf: Vec<pb::Filter> = filters.iter().map(Filter::to_pb).collect();
        let (mut have, mut need) = (Vec::new(), Vec::new());
        for round in 0.. {
            if round == NEG_ROUNDS {
                return Err("reconciliation did not converge".into());
            }
            let r = p2p
                .request(
                    peer,
                    pb::PeerRequest {
                        filters: pf.clone(),
                        negentropy: msg,
                        ..Default::default()
                    },
                )
                .await?;
            if !r.error.is_empty() {
                return Err(r.error);
            }
            match neg
                .reconcile_with_ids(&r.negentropy, &mut have, &mut need)
                .map_err(|e| e.to_string())?
            {
                Some(next) => msg = next,
                None => break,
            }
        }
        // fetch what we lack, in batches
        let mut fetched = 0;
        for chunk in need.chunks(200).take(max.div_ceil(200)) {
            let ids: Vec<Id> = chunk
                .iter()
                .filter_map(|i| Id::from_bytes(&i.as_bytes()[..16]))
                .collect();
            let req = pb::PeerRequest {
                filters: vec![
                    Filter {
                        ids: Some(ids),
                        ..Default::default()
                    }
                    .to_pb(),
                ],
                ..Default::default()
            };
            let r = p2p.request(peer, req).await?;
            for e in r.events.into_iter().filter_map(Event::from_pb) {
                if matches!(self.ingest(e, ORIGIN_SYNC, force), Ok((_, true))) {
                    fetched += 1;
                }
            }
        }
        Ok((fetched, have.len()))
    }

    /// Bring a post and everything under it here, from whoever holds parts of it:
    /// the peers that announced its nearest anchor (Kademlia provider records),
    /// plus connected peers; each is reconciled with (Negentropy), so only what
    /// is missing moves. Returns how many events arrived.
    pub async fn fetch_subtree(&self, id: Id, budget: Duration) -> usize {
        let Some(p2p) = self.p2p.get().cloned() else {
            return 0;
        };
        let work = async {
            // where to look: the post's nearest anchor (itself if we do not hold it yet)
            let known = self.store.lock().get(&id);
            let mut fetched = 0;
            let known = match known {
                Some(e) => Some(e),
                None => {
                    let got = self
                        .remote_fetch(
                            vec![Filter {
                                ids: Some(vec![id]),
                                ..Default::default()
                            }],
                            Duration::from_millis(1500),
                        )
                        .await;
                    fetched += got.len();
                    got.into_iter().find(|e| e.id == id)
                }
            };
            let anchor = known
                .as_ref()
                .and_then(|e| e.anchors().last().copied())
                .unwrap_or(id);
            let mut peers = p2p.find_providers(anchor_key(&anchor)).await;
            for (p, _) in p2p.peers() {
                if !peers.contains(&p) {
                    peers.push(p);
                }
            }
            peers.truncate(4);
            let filters = vec![
                Filter {
                    ids: Some(vec![id]),
                    ..Default::default()
                },
                Filter {
                    tags: vec![("e".into(), vec![id.into()])],
                    ..Default::default()
                },
            ];
            let results = libp2p::futures::future::join_all(
                peers
                    .iter()
                    .map(|p| self.reconcile(*p, filters.clone(), true, 5000)),
            )
            .await;
            for (p, r) in peers.iter().zip(results) {
                match r {
                    Ok((n, _)) => fetched += n,
                    Err(e) => tracing::debug!(peer = %p, error = %e, "subtree reconcile failed"),
                }
            }
            tracing::debug!(id = %id.hex(), anchor = %anchor.hex(), peers = peers.len(), fetched, "fetched subtree");
            fetched
        };
        tokio::time::timeout(budget, work).await.unwrap_or(0)
    }

    /// Announce the anchors we hold posts under now (also done every minute).
    pub fn announce_anchors(self: &Arc<Self>) {
        let Some(p) = self.p2p.get().cloned() else {
            return;
        };
        let n = self.clone();
        tokio::task::spawn_blocking(move || p.set_provided(n.to_provide()));
    }

    /// What to announce in the DHT: the anchors we hold posts under, and the
    /// word directory: for the words in the titles of those anchors (and in the
    /// names and topics of our capabilities), `term_key(word)`.
    pub fn to_provide(&self) -> BTreeSet<H32> {
        let anchors = self.anchors_held(MAX_PROVIDED);
        let mut words: Vec<String> = Vec::new();
        {
            let st = self.store.lock();
            let titled = anchors
                .iter()
                .filter_map(|a| st.get(a))
                .filter_map(|e| e.tag("title").map(String::from));
            let mine = st.query(
                &Filter {
                    kinds: Some(vec![K_CAPABILITY]),
                    authors: Some(vec![self.keys.pubkey]),
                    ..Default::default()
                },
                100,
            );
            let caps = mine.iter().map(|e| e.searchable_text());
            for text in titled.chain(caps) {
                for w in crate::index::analyze(&text) {
                    if words.len() >= MAX_TERMS {
                        break;
                    }
                    if !words.contains(&w) {
                        words.push(w);
                    }
                }
            }
        }
        // the meaning of the topics held: LSH buckets of their vectors (only
        // nodes with the same embedding model share these keys)
        let mut semantic = BTreeSet::new();
        {
            let vs = self.vectors.read();
            if !vs.model.is_empty() {
                for v in anchors.iter().filter_map(|a| vs.get(a)) {
                    if semantic.len() >= MAX_TERMS {
                        break;
                    }
                    semantic.extend(crate::embed::lsh_keys(&vs.model, v));
                }
            }
        }
        let mut out: BTreeSet<H32> = anchors.iter().map(anchor_key).collect();
        out.extend(words.iter().map(|w| crate::index::term_key(w)));
        out.extend(semantic);
        out
    }

    /// The anchors to announce: what we follow, then those we hold the most
    /// posts under (see Event::anchors), at most `max`.
    pub fn anchors_held(&self, max: usize) -> BTreeSet<Id> {
        let mut counts: HashMap<Id, usize> = HashMap::new();
        {
            let st = self.store.lock();
            for e in st.query(
                &Filter {
                    kinds: Some(vec![K_POST]),
                    ..Default::default()
                },
                usize::MAX,
            ) {
                for a in e.anchors() {
                    *counts.entry(a).or_default() += 1;
                }
            }
        }
        let mut out: BTreeSet<Id> = self.following.lock().iter().copied().take(max).collect();
        let mut by: Vec<(Id, usize)> = counts.into_iter().collect();
        by.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        for (a, _) in by {
            if out.len() >= max {
                break;
            }
            out.insert(a);
        }
        out
    }

    /// Ask peers for events matching `filters`.
    pub async fn remote_fetch(&self, filters: Vec<Filter>, timeout: Duration) -> Vec<Ev> {
        self.ask_peers(filters, timeout, 0, None, None).await
    }

    /// Search the network: peers answer from their index and forward the query
    /// up to `hops` more hops. Lossy by design: whatever arrives in time.
    ///
    /// Two ways at once: **targeted**, to the peers that announced the query's
    /// words in the word directory (or, for a search within a subtree, its
    /// nearest anchor), which answer from their index; and **around**, to the
    /// connected peers, which may forward it `hops` further.
    pub async fn remote_search(&self, filters: Vec<Filter>, hops: u32) -> Vec<Ev> {
        let hops = hops.min(crate::node::MAX_HOPS);
        let mut rnd = [0u8; 8];
        if getrandom::getrandom(&mut rnd).is_err() {
            rnd = nanos().to_le_bytes();
        }
        let sid = format!("q-{}", hex::encode(rnd));
        self.fresh_search(&sid);
        let targeted = async {
            let targets = self.search_targets(&filters).await;
            if targets.is_empty() {
                return vec![];
            }
            self.ask_with(
                &targets,
                filters.clone(),
                crate::node::search_timeout(0) + Duration::from_secs(2),
                0,
                None,
                true,
            )
            .await
        };
        let near = self.near_peers(None);
        let around = self.ask_with(
            &near,
            filters.clone(),
            crate::node::search_timeout(hops),
            hops,
            Some(sid),
            true,
        );
        let (a, b) = libp2p::futures::future::join(targeted, around).await;
        let mut seen = HashSet::new();
        a.into_iter()
            .chain(b)
            .filter(|e| seen.insert(e.id))
            .collect()
    }

    /// Who to ask about a search: the peers that announced the most of its words
    /// (Minerva-style peer selection over the word directory), or that hold the
    /// subtree it is limited to.
    pub async fn search_targets(&self, filters: &[Filter]) -> Vec<PeerId> {
        let Some(p2p) = self.p2p.get().cloned() else {
            return vec![];
        };
        let Some(q) = filters.iter().find_map(|f| f.search.clone()) else {
            return vec![];
        };
        let within = filters
            .iter()
            .flat_map(|f| f.tags.iter())
            .find(|(n, _)| n == "e")
            .and_then(|(_, v)| v.first())
            .and_then(Value::id);
        let keys: Vec<H32> = match within {
            Some(w) => {
                let anchor = self
                    .store
                    .lock()
                    .get(&w)
                    .and_then(|e| e.anchors().last().copied())
                    .unwrap_or(w);
                vec![anchor_key(&anchor)]
            }
            None => {
                // its words, and (with an embeddings service) its meaning's buckets
                let mut k: Vec<H32> = crate::index::analyze(&q)
                    .iter()
                    .take(5)
                    .map(|w| crate::index::term_key(w))
                    .collect();
                k.extend(self.semantic_keys(&q).await);
                k
            }
        };
        let lists = tokio::time::timeout(
            Duration::from_secs(4),
            libp2p::futures::future::join_all(keys.iter().map(|k| p2p.find_providers(*k))),
        )
        .await
        .unwrap_or_default();
        let mut count: HashMap<PeerId, usize> = HashMap::new();
        for l in lists {
            for p in l {
                *count.entry(p).or_default() += 1;
            }
        }
        let mut by: Vec<(PeerId, usize)> = count.into_iter().collect();
        by.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        by.into_iter().take(SEARCH_TARGETS).map(|x| x.0).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(
            parse_addr("10.0.0.1:42424").unwrap().to_string(),
            "/ip4/10.0.0.1/udp/42424/quic-v1"
        );
        assert_eq!(
            parse_addr("[::1]:5").unwrap().to_string(),
            "/ip6/::1/udp/5/quic-v1"
        );
        assert_eq!(
            parse_addr("node.example:42424").unwrap().to_string(),
            "/dns/node.example/udp/42424/quic-v1"
        );
        assert!(parse_addr("/ip4/1.2.3.4/udp/1/quic-v1").is_ok());
        assert_eq!(
            parse_addr("https://node.example").unwrap().to_string(),
            "/dns/node.example/tcp/443/x-parity-wss/%2Fp2p"
        );
        assert!(parse_addr("ftp://x:1").is_err());
        assert!(parse_addr("nope").is_err());
        assert_eq!(
            listen_addr("0.0.0.0:42424").unwrap().to_string(),
            "/ip4/0.0.0.0/udp/42424/quic-v1"
        );
    }

    #[test]
    fn the_peer_id_is_the_node_key() {
        let k = Keys::generate();
        let id = identity(&k).unwrap();
        let pk = id.public().try_into_secp256k1().unwrap().to_bytes();
        assert_eq!(
            &pk[1..],
            &k.pubkey.0,
            "compressed key: parity byte, then the x coordinate"
        );
    }

    #[test]
    fn topics() {
        let k = Keys::generate();
        let root = k.sign(K_POST, vec![], "q".into());
        let reply = k.sign(K_POST, ancestry_tags(&root.id, &[]), "a".into());
        assert_eq!(
            topics_for(&root),
            vec![ALL.to_string(), tree_topic(&root.id)]
        );
        assert_eq!(
            topics_for(&reply),
            vec![ALL.to_string(), tree_topic(&root.id)],
            "a reply goes to its root's tree"
        );
        let rating = k.sign(K_RATING, vec![], String::new());
        assert_eq!(topics_for(&rating), vec![ALL.to_string(), META.to_string()]);
    }
}
