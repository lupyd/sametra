//! libp2p over WebSocket, for where UDP does not get through: networks that
//! block it, and hosts and proxies that carry only web traffic.
//!
//! Nothing extra listens. A WebSocket request for `/p2p` on the node's HTTP port
//! is handed over here ([`Door::enter`]) and comes out as an incoming libp2p
//! connection, with the same Noise handshake (so the same peer ids) as any other.
//! Dialing out goes over TCP, with TLS for `wss`.

use libp2p::core::muxing::StreamMuxerBox;
use libp2p::core::transport::{Boxed, DialOpts, ListenerId, TransportError, TransportEvent};
use libp2p::core::upgrade::Version;
use libp2p::futures::future::{Ready, ready};
use libp2p::multiaddr::Protocol;
use libp2p::{Multiaddr, PeerId, Transport, dns, identity, noise, quic, tcp, websocket, yamux};
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, DuplexStream};
use tokio::sync::mpsc;
use tokio_util::compat::{Compat, TokioAsyncReadCompatExt};

/// The path on the HTTP port that speaks libp2p.
pub const PATH: &str = "/p2p";
/// Largest WebSocket message accepted: each carries one Noise frame (64 KiB at most).
const MAX_MESSAGE: usize = 1 << 20;
/// Time to connect and complete the handshakes.
const TIMEOUT: Duration = Duration::from_secs(10);

/// Where the HTTP server hands over connections meant for libp2p.
#[derive(Clone)]
pub struct Door(mpsc::Sender<(DuplexStream, SocketAddr)>);

impl Door {
    /// Pass a WebSocket request (its `Sec-WebSocket-Key`, and what the client sent
    /// after the headers) to libp2p, and carry bytes both ways until either side ends.
    pub async fn enter<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        sock: &mut S,
        key: &str,
        rest: &[u8],
        peer: SocketAddr,
    ) -> io::Result<()> {
        // room for a Noise frame each way
        let (mut ours, theirs) = tokio::io::duplex(128 << 10);
        self.0
            .try_send((theirs, peer))
            .map_err(|_| io::Error::from(io::ErrorKind::ConnectionRefused))?;
        // a request of our own: proxies add more headers than the handshake reads
        let head = format!(
            "GET {PATH} HTTP/1.1\r\nHost: node\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n\r\n"
        );
        ours.write_all(head.as_bytes()).await?;
        ours.write_all(rest).await?;
        tokio::io::copy_bidirectional(sock, &mut ours).await?;
        Ok(())
    }
}

/// The listening half: a transport whose connections come through the [`Door`].
/// It announces no address, since it cannot know the one others reach it at.
struct Inbound {
    rx: mpsc::Receiver<(DuplexStream, SocketAddr)>,
    on: Option<(ListenerId, Multiaddr)>,
}

fn tcp_addr(a: SocketAddr) -> Multiaddr {
    Multiaddr::from(a.ip()).with(Protocol::Tcp(a.port()))
}

impl Transport for Inbound {
    type Output = Compat<DuplexStream>;
    type Error = io::Error;
    type ListenerUpgrade = Ready<Result<Self::Output, io::Error>>;
    type Dial = Ready<Result<Self::Output, io::Error>>;

    fn listen_on(
        &mut self,
        id: ListenerId,
        addr: Multiaddr,
    ) -> Result<(), TransportError<io::Error>> {
        self.on = Some((id, addr));
        Ok(())
    }
    fn remove_listener(&mut self, id: ListenerId) -> bool {
        self.on.take_if(|(l, _)| *l == id).is_some()
    }
    fn dial(
        &mut self,
        addr: Multiaddr,
        _: DialOpts,
    ) -> Result<Self::Dial, TransportError<io::Error>> {
        Err(TransportError::MultiaddrNotSupported(addr))
    }
    fn poll(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<TransportEvent<Self::ListenerUpgrade, io::Error>> {
        while let Poll::Ready(Some((stream, peer))) = self.rx.poll_recv(cx) {
            // not listening: dropping the stream hangs up
            if let Some((listener_id, local_addr)) = self.on.clone() {
                return Poll::Ready(TransportEvent::Incoming {
                    listener_id,
                    upgrade: ready(Ok(stream.compat())),
                    local_addr,
                    send_back_addr: tcp_addr(peer),
                });
            }
        }
        Poll::Pending
    }
}

/// Everything a node connects over: QUIC, and WebSocket where QUIC does not reach.
/// (WebSocket resolves names itself: TLS and the proxy in front need the name.)
pub fn transport(
    key: &identity::Keypair,
) -> Result<(Boxed<(PeerId, StreamMuxerBox)>, Door), String> {
    let (tx, rx) = mpsc::channel(64);
    let dns_err = |e| format!("p2p dns: {e}");
    let out = dns::tokio::Transport::system(tcp::tokio::Transport::new(
        tcp::Config::default().nodelay(true),
    ))
    .map_err(dns_err)?;
    let mut ws = websocket::Config::new(Inbound { rx, on: None }.or_transport(out));
    ws.set_max_data_size(MAX_MESSAGE);
    let ws = ws
        .upgrade(Version::V1Lazy)
        .authenticate(noise::Config::new(key).map_err(|e| format!("p2p noise: {e}"))?)
        .multiplex(yamux::Config::default())
        .timeout(TIMEOUT)
        .map(|(p, c), _| (p, StreamMuxerBox::new(c)));
    let quic = dns::tokio::Transport::system(quic::tokio::Transport::new(quic::Config::new(key)))
        .map_err(dns_err)?
        .map(|(p, c), _| (p, StreamMuxerBox::new(c)));
    let both = ws.or_transport(quic).map(|e, _| e.into_inner()).boxed();
    Ok((both, Door(tx)))
}

/// Is this an address reached over WebSocket?
pub fn is_ws(a: &Multiaddr) -> bool {
    a.iter()
        .any(|p| matches!(p, Protocol::Ws(_) | Protocol::Wss(_)))
}

/// `https://host[:port]` or `http://…` (also `wss://`, `ws://`), a node's web
/// address, as the libp2p address of the same node.
pub fn from_url(url: &str) -> Option<Result<Multiaddr, String>> {
    let (scheme, rest) = url.split_once("://")?;
    let tls = match scheme {
        "https" | "wss" => true,
        "http" | "ws" => false,
        _ => return None,
    };
    let host = rest.trim_end_matches('/');
    if host.is_empty() || host.contains(['/', '?', '#', '@']) {
        return Some(Err(format!("'{url}': expected {scheme}://host[:port]")));
    }
    let has_port = host
        .rsplit_once(':')
        .is_some_and(|(h, _)| !h.contains(':') || h.ends_with(']'));
    let full = if has_port {
        host.to_string()
    } else {
        format!("{host}:{}", if tls { 443 } else { 80 })
    };
    Some(crate::p2p::host_port(&full).map(|(base, port)| {
        let path = PATH.into();
        base.with(Protocol::Tcp(port)).with(if tls {
            Protocol::Wss(path)
        } else {
            Protocol::Ws(path)
        })
    }))
}

/// For a QUIC address, the same node over WebSocket: its HTTP port has the same number.
pub fn fallback(a: &Multiaddr) -> Option<Multiaddr> {
    let mut quic = false;
    let mut out = Multiaddr::empty();
    for p in a {
        match p {
            Protocol::P2pCircuit => return None,
            Protocol::Udp(port) => out.push(Protocol::Tcp(port)),
            Protocol::QuicV1 => {
                quic = true;
                out.push(Protocol::Ws(PATH.into()));
            }
            p => out.push(p),
        }
    }
    quic.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_addresses() {
        let t = |s: &str| from_url(s).unwrap().map(|a| a.to_string());
        assert_eq!(
            t("https://node.example").unwrap(),
            "/dns/node.example/tcp/443/x-parity-wss/%2Fp2p"
        );
        assert_eq!(t("wss://node.example/"), t("https://node.example:443"));
        assert_eq!(
            t("http://10.0.0.1:42424").unwrap(),
            "/ip4/10.0.0.1/tcp/42424/x-parity-ws/%2Fp2p"
        );
        assert_eq!(
            t("http://[::1]").unwrap(),
            "/ip6/::1/tcp/80/x-parity-ws/%2Fp2p"
        );
        assert!(t("https://node.example/some/path").is_err());
        assert!(t("https://").is_err());
        assert!(from_url("node.example:42424").is_none());
        // what is saved and announced reads back the same
        let a = from_url("https://node.example").unwrap().unwrap();
        assert_eq!(a.to_string().parse::<Multiaddr>().unwrap(), a);
    }

    #[test]
    fn a_quic_address_has_a_fallback() {
        let f = |s: &str| fallback(&s.parse().unwrap()).map(|a| a.to_string());
        assert_eq!(
            f("/dns/node.example/udp/42424/quic-v1").unwrap(),
            "/dns/node.example/tcp/42424/x-parity-ws/%2Fp2p"
        );
        let id = PeerId::random();
        assert_eq!(
            f(&format!("/ip4/1.2.3.4/udp/5/quic-v1/p2p/{id}")).unwrap(),
            format!("/ip4/1.2.3.4/tcp/5/x-parity-ws/%2Fp2p/p2p/{id}")
        );
        assert_eq!(f("/dns/node.example/tcp/443/wss"), None);
        assert_eq!(
            f(&format!("/ip4/1.2.3.4/udp/5/quic-v1/p2p/{id}/p2p-circuit")),
            None
        );
    }
}
