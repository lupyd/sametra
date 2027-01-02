//! What this node has seen of other public nodes: since when, how long they were
//! up, how often they answered. Kept across restarts (`NodeState.history`).
//!
//! A node enters the history only once *this* node has dialed an address it
//! announced and found that very node there (its key is checked by the
//! connection's handshake), so what a peer says about itself or others never
//! counts. Every node keeps its own history; it is used to choose whom to dial
//! first, and to suggest peers to nodes that ask (`PeerRequest.peers`).

use crate::pb;
use libp2p::multiaddr::Protocol;
use libp2p::{Multiaddr, PeerId};
use std::collections::HashMap;

/// Nodes remembered at most; the least reliable make room.
const MAX: usize = 500;
/// A node not reached for this long is forgotten.
const FORGET: u64 = 30 * DAY;
/// A node is suggested only if it was reached within this time.
const FRESH: u64 = DAY;
/// The longest time between two sightings that counts as having been up
/// throughout (addresses are checked every hour).
const GAP: u64 = 2 * 3600;
const DAY: u64 = 24 * 3600;
/// Checks remembered: beyond this both counts are halved, so old ones fade.
const CHECKS: u32 = 200;
/// Suggestions from one network (an IPv4 /16, an IPv6 /32, a domain), at most.
const PER_NETWORK: usize = 2;

#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    /// where this node reached it
    pub addr: Multiaddr,
    pub first: u64,
    pub last: u64,
    /// seconds it was known to be up
    pub up: u64,
    /// checks of its address that succeeded and failed
    pub reached: u32,
    pub failed: u32,
    /// failures since the last success
    pub streak: u32,
}

impl Record {
    /// 0 to 1: how often it answered, how long it has been up (half the weight
    /// after one day), and how recently (halved by every week of silence).
    pub fn reliability(&self, now: u64) -> f64 {
        let answered = (f64::from(self.reached) + 1.0)
            / (f64::from(self.reached) + f64::from(self.failed) + 2.0);
        let up = self.up as f64;
        let proven = 0.2 + 0.8 * up / (up + DAY as f64);
        let silent = now.saturating_sub(self.last) as f64 / (7 * DAY) as f64;
        answered * proven * 0.5f64.powf(silent)
    }
}

#[derive(Default)]
pub struct History(HashMap<PeerId, Record>);

impl History {
    pub fn load(saved: &[pb::PeerRecord]) -> Self {
        Self(
            saved
                .iter()
                .filter_map(|r| {
                    Some((
                        r.peer.parse().ok()?,
                        Record {
                            addr: r.addr.parse().ok()?,
                            first: r.first_seen,
                            last: r.last_seen,
                            up: r.uptime,
                            reached: r.reached,
                            failed: r.failed,
                            streak: r.failing,
                        },
                    ))
                })
                .take(MAX)
                .collect(),
        )
    }

    /// Every record, the most reliable first.
    pub fn export(&self, now: u64) -> Vec<pb::PeerRecord> {
        let mut out: Vec<pb::PeerRecord> = self
            .0
            .iter()
            .map(|(p, r)| pb::PeerRecord {
                peer: p.to_string(),
                addr: r.addr.to_string(),
                first_seen: r.first,
                last_seen: r.last,
                uptime: r.up,
                reached: r.reached,
                failed: r.failed,
                failing: r.streak,
                reliability: r.reliability(now),
            })
            .collect();
        out.sort_by(|a, b| b.reliability.total_cmp(&a.reliability));
        out
    }

    pub fn get(&self, p: &PeerId) -> Option<&Record> {
        self.0.get(p)
    }
    pub fn iter(&self) -> impl Iterator<Item = (&PeerId, &Record)> {
        self.0.iter()
    }
    /// 0 for a node with no history.
    pub fn reliability(&self, p: &PeerId, now: u64) -> f64 {
        self.0.get(p).map_or(0.0, |r| r.reliability(now))
    }

    /// This node dialed `addr` and found `p` there.
    pub fn reached(&mut self, p: PeerId, addr: Multiaddr, now: u64) {
        self.seen(&p, now);
        let r = self.0.entry(p).or_insert(Record {
            addr: addr.clone(),
            first: now,
            last: now,
            up: 0,
            reached: 0,
            failed: 0,
            streak: 0,
        });
        (r.addr, r.last, r.streak) = (addr, now, 0);
        r.reached += 1;
        r.fade();
        self.trim(now);
    }

    /// A known node could not be reached at its address.
    pub fn failed(&mut self, p: &PeerId) {
        if let Some(r) = self.0.get_mut(p) {
            r.failed += 1;
            r.streak += 1;
            r.fade();
        }
    }

    /// A known node is up (it is connected): count the time since the last sighting.
    pub fn seen(&mut self, p: &PeerId, now: u64) {
        if let Some(r) = self.0.get_mut(p)
            && r.streak == 0
        {
            let since = now.saturating_sub(r.last);
            if since <= GAP {
                r.up += since;
            }
            r.last = r.last.max(now);
        }
    }

    fn trim(&mut self, now: u64) {
        self.0.retain(|_, r| now.saturating_sub(r.last) < FORGET);
        while self.0.len() > MAX {
            let worst = self
                .0
                .iter()
                .min_by(|a, b| a.1.reliability(now).total_cmp(&b.1.reliability(now)))
                .map(|(p, _)| *p);
            let Some(p) = worst else { break };
            self.0.remove(&p);
        }
    }

    /// Up to `n` nodes that answer now, for a node looking for peers: three in
    /// four the most reliable, the rest the newest, so a newcomer gets its first
    /// connections; few from any one network, so nobody fills the list by running
    /// many nodes in one place. `ok`: may this one be suggested to the asker?
    pub fn suggest(
        &self,
        n: usize,
        now: u64,
        ok: impl Fn(&PeerId, &Multiaddr) -> bool,
    ) -> Vec<Multiaddr> {
        let mut all: Vec<(&PeerId, &Record)> = self
            .0
            .iter()
            .filter(|(p, r)| r.streak == 0 && now.saturating_sub(r.last) < FRESH && ok(p, &r.addr))
            .collect();
        let mut per: HashMap<String, usize> = HashMap::new();
        let mut out: Vec<PeerId> = vec![];
        let mut take = |from: &[(&PeerId, &Record)], until: usize| {
            for (p, r) in from {
                if out.len() >= until {
                    break;
                }
                if out.contains(p) {
                    continue;
                }
                if let Some(net) = network(&r.addr) {
                    let c = per.entry(net).or_default();
                    if *c >= PER_NETWORK {
                        continue;
                    }
                    *c += 1;
                }
                out.push(**p);
            }
        };
        all.sort_by(|a, b| b.1.reliability(now).total_cmp(&a.1.reliability(now)));
        take(&all, n - n / 4);
        let reliable = all.clone();
        all.sort_by_key(|(_, r)| std::cmp::Reverse(r.first));
        take(&all, n);
        take(&reliable, n);
        out.iter()
            .filter_map(|p| {
                let a = self.0.get(p)?.addr.clone();
                Some(a.with_p2p(*p).unwrap_or_else(|a| a))
            })
            .collect()
    }
}

impl Record {
    fn fade(&mut self) {
        if self.reached + self.failed > CHECKS {
            self.reached /= 2;
            self.failed /= 2;
        }
    }
}

/// Is every IP address in it a public one (or a name)?
pub fn is_global(a: &Multiaddr) -> bool {
    a.iter().all(|p| match p {
        Protocol::Ip4(ip) => {
            !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified())
        }
        Protocol::Ip6(ip) => {
            !(ip.is_loopback()
                || ip.is_unspecified()
                || (ip.segments()[0] & 0xfe00) == 0xfc00
                || (ip.segments()[0] & 0xffc0) == 0xfe80)
        }
        _ => true,
    })
}

/// The network an address belongs to; none for private ones (a LAN is one network).
fn network(a: &Multiaddr) -> Option<String> {
    if !is_global(a) {
        return None;
    }
    a.iter().find_map(|p| match p {
        Protocol::Ip4(ip) => Some(format!("{}.{}", ip.octets()[0], ip.octets()[1])),
        Protocol::Ip6(ip) => Some(format!("{:x}:{:x}", ip.segments()[0], ip.segments()[1])),
        Protocol::Dns(h) | Protocol::Dns4(h) | Protocol::Dns6(h) => {
            let h = h.to_lowercase();
            let mut labels: Vec<&str> = h.rsplit('.').take(2).collect();
            labels.reverse();
            Some(labels.join("."))
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: u64 = 1_800_000_000;
    fn at(ip: &str) -> Multiaddr {
        format!("/ip4/{ip}/udp/42424/quic-v1").parse().unwrap()
    }
    fn any(_: &PeerId, _: &Multiaddr) -> bool {
        true
    }
    /// A node checked every hour for `hours`, answering when `up` says so.
    fn watch(h: &mut History, ip: &str, hours: u64, up: impl Fn(u64) -> bool) -> PeerId {
        let p = PeerId::random();
        for i in 0..=hours {
            if up(i) {
                h.reached(p, at(ip), T - (hours - i) * 3600);
            } else {
                h.failed(&p);
            }
        }
        p
    }

    #[test]
    fn steady_nodes_rank_above_flaky_and_new_ones() {
        let mut h = History::default();
        let steady = watch(&mut h, "1.1.0.1", 24 * 30, |_| true);
        let flaky = watch(&mut h, "2.2.0.1", 24 * 30, |i| i % 3 == 0);
        let new = watch(&mut h, "3.3.0.1", 0, |_| true);
        let r = |p| h.reliability(p, T);
        assert!(r(&steady) > 0.9, "{}", r(&steady));
        assert!(r(&steady) > 2.0 * r(&flaky), "{} {}", r(&steady), r(&flaky));
        assert!(r(&flaky) > 0.0 && r(&new) > 0.0);
        assert!(r(&steady) > 2.0 * r(&new));
        assert_eq!(h.get(&steady).unwrap().up, 24 * 30 * 3600);
        // silence wears it down
        assert!(h.reliability(&steady, T + 14 * DAY) < 0.3);
    }

    #[test]
    fn only_nodes_this_one_reached_have_a_history() {
        let mut h = History::default();
        let p = PeerId::random();
        h.seen(&p, T);
        h.failed(&p);
        assert!(h.get(&p).is_none());
        h.reached(p, at("1.1.1.1"), T);
        h.seen(&p, T + 60);
        assert_eq!(h.get(&p).unwrap().up, 60);
        // not counted as up across a long silence, nor while it fails
        h.seen(&p, T + DAY);
        assert_eq!(h.get(&p).unwrap().up, 60);
        h.failed(&p);
        assert!(
            h.suggest(8, T + DAY, any).is_empty(),
            "failing: not suggested"
        );
        h.seen(&p, T + DAY + 60);
        assert_eq!(h.get(&p).unwrap().up, 60);
    }

    #[test]
    fn suggestions_mix_reliable_and_new_nodes_from_many_networks() {
        let mut h = History::default();
        let old: Vec<PeerId> = (1..=20)
            .map(|i| watch(&mut h, &format!("{i}.1.0.1"), 200, |_| true))
            .collect();
        // one place runs a hundred nodes, older than anyone
        for i in 1..=100 {
            watch(&mut h, &format!("99.9.0.{i}"), 300, |_| true);
        }
        let new = watch(&mut h, "50.1.0.1", 0, |_| true);
        let s = h.suggest(16, T, any);
        assert_eq!(s.len(), 16);
        let from = |net: &str| s.iter().filter(|a| a.to_string().contains(net)).count();
        assert_eq!(from("/99.9."), PER_NETWORK);
        let has = |p: &PeerId| s.iter().any(|a| a.to_string().ends_with(&p.to_string()));
        assert!(has(&new), "the newcomer gets a place");
        assert!(old.iter().filter(|p| has(p)).count() >= 10);
        // the asker is left out; stale ones too
        assert!(
            !h.suggest(16, T, |p, _| *p != new)
                .iter()
                .any(|a| a.to_string().ends_with(&new.to_string()))
        );
        assert!(h.suggest(16, T + 2 * DAY, any).is_empty());
    }

    #[test]
    fn bounded_and_saved() {
        let mut h = History::default();
        let good = watch(&mut h, "1.1.0.1", 100, |_| true);
        for _ in 0..MAX + 50 {
            h.reached(PeerId::random(), at("2.2.2.2"), T);
        }
        assert_eq!(h.0.len(), MAX);
        assert!(h.get(&good).is_some(), "the reliable one stays");
        let saved = h.export(T);
        assert_eq!(saved[0].peer, good.to_string(), "most reliable first");
        assert_eq!(History::load(&saved).0, h.0);
        h.reached(PeerId::random(), at("2.2.2.2"), T + FORGET);
        assert_eq!(h.0.len(), 1, "the rest were not seen for a month");
    }

    #[test]
    fn networks() {
        let n = |a: &str| network(&a.parse().unwrap());
        assert_eq!(
            n("/dns/a.example.org/tcp/443").as_deref(),
            Some("example.org")
        );
        assert_eq!(n("/ip4/8.9.1.1/udp/1/quic-v1").as_deref(), Some("8.9"));
        assert_eq!(n("/ip4/192.168.1.1/udp/1/quic-v1"), None);
    }
}
