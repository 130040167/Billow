//! UDP forwarding used by the mixed inbound's SOCKS5 `UDP ASSOCIATE`.
//!
//! The client sends datagrams to the relay socket the kernel reports; each
//! datagram starts with a SOCKS5 address header (`RSV RSV FRAG ATYP ADDR PORT`)
//! as RFC 1928 defines it. The relay evaluates the same rule set as TCP, then
//! forwards through:
//!
//! - `DIRECT`: an unconnected UDP socket, so every destination shares one
//!   socket and replies keep their source address;
//! - `ss` with `udp: true`: AEAD-2017 datagrams to the Shadowsocks server
//!   (`salt || sealed(addr || payload)`), one socket per association;
//! - `trojan` with `udp: true`: the server's UDP command framing over the TLS
//!   stream (`addr | length | CRLF | payload`), one stream per association;
//! - `sudoku` with `udp: true`: the KIP `StartUoT` session and the
//!   `u16 addr len | u16 payload len | addr | payload` frames;
//! - `trusttunnel` with `udp: true`: the `_udp2` h2 packet stream;
//! - `hysteria2`: the pinned QUIC datagram session (`session id | packet id |
//!   fragment id/count | varint address | host:port | data`), one association
//!   serving every destination, with `udp-mtu` fragmentation and packet-id
//!   reassembly (see [`Hysteria2Udp`]).
//!
//! A native UDP server or relay can be reached through a packet-capable
//! dialer, including stream-framed protocols such as AnyTLS. Stream-framed
//! exits use the chain's TCP dialer to reach their server.

mod framed;
mod xudp;

use std::future::{poll_fn, Future};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bytes::{Buf, BytesMut};
use framed::Format;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::UdpSocket;

use super::tls::ClientTls;
use super::{connect_tcp, handshake, BoxStream, DialError, SocksAddr, Target};
use crate::config::NetworkKind;
use crate::proxies::{Protocol, Proxy, ShadowsocksCipher, ShadowsocksOutbound, TrojanOutbound};

/// Upper bound for one UDP datagram (the IPv4/IPv6 payload limit).
pub const MAX_DATAGRAM: usize = 65_535;

/// Alternate the first poll when both sides of an association stay busy.
/// A single-direction transfer never needs to yield or wait for the other
/// side. Control, retirement and timeout events are handled by the caller.
#[derive(Default)]
pub(crate) struct DatagramTurns {
    reply_first: bool,
}

pub(crate) enum DatagramEvent<U, D> {
    Upload(U),
    Reply(D),
}

impl DatagramTurns {
    pub(crate) async fn next<U: Future, D: Future>(
        &mut self,
        upload: U,
        reply: D,
    ) -> DatagramEvent<U::Output, D::Output> {
        use DatagramEvent::{Reply, Upload};
        use std::task::Poll;

        let mut upload = std::pin::pin!(upload);
        let mut reply = std::pin::pin!(reply);
        let event = poll_fn(|cx| {
            if self.reply_first {
                if let Poll::Ready(value) = reply.as_mut().poll(cx) {
                    return Poll::Ready(Reply(value));
                }
                upload.as_mut().poll(cx).map(Upload)
            } else {
                if let Poll::Ready(value) = upload.as_mut().poll(cx) {
                    return Poll::Ready(Upload(value));
                }
                reply.as_mut().poll(cx).map(Reply)
            }
        })
        .await;
        self.reply_first = matches!(event, Upload(_));
        event
    }
}

/// Lend a full datagram buffer for one poll. A pending read may not keep
/// references to the scratch or leave partial frame data there.
pub(crate) fn with_udp_read_buffer<T>(read: impl FnOnce(&mut [u8]) -> T) -> T {
    thread_local! {
        static BUFFER: std::cell::RefCell<Vec<u8>> = std::cell::RefCell::new(vec![0; MAX_DATAGRAM]);
    }
    BUFFER.with_borrow_mut(|scratch| read(scratch))
}

/// One SOCKS5 UDP request: the destination and where its payload starts.
pub struct Datagram {
    pub target: Target,
    pub offset: usize,
}

/// Parse the SOCKS5 UDP request header. `None` when the datagram is malformed
/// or fragmented (this kernel does not reassemble fragments).
pub fn parse_datagram(bytes: &[u8]) -> Option<Datagram> {
    if bytes.len() < 4 || bytes[..3] != [0, 0, 0] {
        return None;
    }
    let atyp = bytes[3];
    let mut offset = 4;
    let host = match atyp {
        0x01 => {
            let addr = bytes.get(offset..offset + 4)?;
            offset += 4;
            IpAddr::from(<[u8; 4]>::try_from(addr).ok()?).to_string()
        }
        0x04 => {
            let addr = bytes.get(offset..offset + 16)?;
            offset += 16;
            IpAddr::from(<[u8; 16]>::try_from(addr).ok()?).to_string()
        }
        0x03 => {
            let len = *bytes.get(offset)? as usize;
            offset += 1;
            let name = bytes.get(offset..offset + len)?;
            offset += len;
            String::from_utf8_lossy(name).to_ascii_lowercase()
        }
        _ => return None,
    };
    let port = u16::from_be_bytes([*bytes.get(offset)?, *bytes.get(offset + 1)?]);
    offset += 2;
    if port == 0 || offset > bytes.len() {
        return None;
    }
    Some(Datagram {
        target: Target { host, port },
        offset,
    })
}

/// Header bytes (SOCKS5 form) for a target; the ss and trojan framings carry
/// exactly this form.
pub fn address_header(target: &Target) -> Vec<u8> {
    SocksAddr::encode(target)
}

fn check_host(target: &Target) -> io::Result<()> {
    if target.host.is_empty() || target.host.len() > usize::from(u8::MAX) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid UDP hostname length"));
    }
    Ok(())
}

/// The full SOCKS5 UDP reply header: `RSV(2) FRAG(1)` then the source address.
pub fn reply_header(target: &Target) -> Vec<u8> {
    socks_packet(target, &[])
}

pub(crate) fn socks_packet(target: &Target, payload: &[u8]) -> Vec<u8> {
    let mut packet = Vec::with_capacity(3 + target.host.len() + 20 + payload.len());
    packet.extend_from_slice(&[0, 0, 0]);
    SocksAddr::append(&mut packet, target);
    packet.extend_from_slice(payload);
    packet
}

/// Parse a SOCKS5 address at `bytes[offset..]`; returns the target and the
/// number of bytes it occupied.
pub fn parse_address(bytes: &[u8], offset: usize) -> Option<(Target, usize)> {
    let atyp = *bytes.get(offset)?;
    let mut cursor = offset + 1;
    let host = match atyp {
        0x01 => {
            let addr = bytes.get(cursor..cursor + 4)?;
            cursor += 4;
            IpAddr::from(<[u8; 4]>::try_from(addr).ok()?).to_string()
        }
        0x04 => {
            let addr = bytes.get(cursor..cursor + 16)?;
            cursor += 16;
            IpAddr::from(<[u8; 16]>::try_from(addr).ok()?).to_string()
        }
        0x03 => {
            let len = *bytes.get(cursor)? as usize;
            cursor += 1;
            let name = bytes.get(cursor..cursor + len)?;
            cursor += len;
            String::from_utf8_lossy(name).to_ascii_lowercase()
        }
        _ => return None,
    };
    let port = u16::from_be_bytes([*bytes.get(cursor)?, *bytes.get(cursor + 1)?]);
    Some((Target { host, port }, cursor + 2 - offset))
}

/// Whether a relayed source address is one the proxy server name resolved to.
/// The hop reports an IP, so a non-IP header cannot be validated and is
/// dropped rather than trusted.
fn target_matches(from: &Target, server_addrs: &[SocketAddr]) -> bool {
    match from.host.parse::<IpAddr>() {
        Ok(ip) => server_addrs
            .iter()
            .any(|server| *server == SocketAddr::new(ip, from.port)),
        Err(_) => false,
    }
}

/// Every address a UDP destination (the proxy server of an `ss`/`ssr`
/// association) resolves to. The shared resolver applies the in-scope
/// `ip-version` and `proxy-server-nameserver` (`outbound::with_proxy_dns`), so
/// a proxy server name is never resolved by the OS resolver while DNS is on.
/// `IPv4 first` is only the `dual` default of that shared ordering.
pub async fn resolve_all(target: &Target) -> io::Result<Vec<SocketAddr>> {
    // The shared resolver applies `ip-version` (including for a literal) and
    // `proxy-server-nameserver`; `IPv4 first` is only its `dual` default.
    super::resolve_all(&target.host, target.port)
        .await
        .map(|mut addresses| {
            for address in &mut addresses {
                *address = super::convert_ip4p(*address);
            }
            addresses
        })
        .map_err(dial_to_io)
}

/// Keep the transport error shape: a resolution failure surfaces its source
/// instead of a printed `DialError`.
fn dial_to_io(error: DialError) -> io::Error {
    match error {
        DialError::Resolve { source, .. } => source,
        other => io::Error::other(other.to_string()),
    }
}

/// A standalone packet-addr writer may receive a name. The mixed and TUN
/// paths resolve it through the session first and pass a literal here.
pub async fn resolve(target: &Target) -> io::Result<SocketAddr> {
    if let Ok(ip) = target.host.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, target.port));
    }
    let addrs = tokio::net::lookup_host((target.host.as_str(), target.port)).await?;
    prefer_ipv4(addrs)
}

fn prefer_ipv4(addrs: impl Iterator<Item = SocketAddr>) -> io::Result<SocketAddr> {
    addrs
        .min_by_key(SocketAddr::is_ipv6)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "destination resolved to no address"))
}

#[derive(Debug, thiserror::Error)]
enum UdpDialerClosed {
    #[error("UDP dialer closed")]
    Relay,
    #[error("Smart UDP dialer closed")]
    Smart,
}

pub(super) fn dialer_closed() -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, UdpDialerClosed::Relay)
}

pub(super) fn smart_dialer_closed() -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, UdpDialerClosed::Smart)
}

pub(crate) fn is_smart_dialer_closed(error: &io::Error) -> bool {
    matches!(
        error.get_ref().and_then(|source| source.downcast_ref()),
        Some(UdpDialerClosed::Smart)
    )
}

#[cfg(feature = "device-vpn")]
pub(crate) fn is_dialer_closed(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|source| source.is::<UdpDialerClosed>())
}

/// A UDP transport pinned to a proxy server or a SOCKS5 relay. Both direct
/// sockets and chained associations verify the source of incoming packets.
pub(crate) struct PacketTransport(PacketSocket);

enum PacketSocket {
    Direct {
        socket: UdpSocket,
        server: SocketAddr,
    },
    Via {
        relay: Box<PacketRelay>,
        target: Target,
        server_addrs: Vec<SocketAddr>,
    },
}

impl PacketTransport {
    /// A pending read leaves no partial datagram in the caller's buffer, so
    /// the relay can lend per-thread scratch for a single poll instead of
    /// keeping a full-size buffer per association. A direct socket keeps its
    /// waker on the socket. A stream relay queues whole replies in a channel
    /// and copies one into the buffer only after it is ready.
    pub(crate) fn reads_whole_datagrams(&self) -> bool {
        match &self.0 {
            PacketSocket::Direct { .. } => true,
            PacketSocket::Via { relay, .. } => matches!(relay.as_ref(), PacketRelay::Stream(_)),
        }
    }

    async fn connect(
        target: &Target,
        hops: &[&Proxy],
        timeout: Duration,
        tls: &ClientTls,
    ) -> Result<Self, DialError> {
        let addresses = resolve_all(target)
            .await
            .map_err(|source| DialError::Resolve {
                host: target.host.clone(),
                source,
            })?;
        Self::connect_resolved(addresses, hops, timeout, tls).await
    }

    pub(crate) async fn connect_resolved(
        server_addrs: Vec<SocketAddr>,
        hops: &[&Proxy],
        timeout: Duration,
        tls: &ClientTls,
    ) -> Result<Self, DialError> {
        let server = server_addrs[0];
        let hop = match hops.first() {
            None => return Self::direct(server).await,
            Some(hop) if matches!(hop.protocol, Protocol::Direct) => {
                return super::with_dialer(hop.dialer.clone(), Self::direct(server)).await;
            }
            Some(hop) => hop,
        };
        let target = Target {
            host: server.ip().to_string(),
            port: server.port(),
        };
        let relay = super::with_dialer(
            hop.dialer.clone(),
            PacketRelay::connect(hops, &target, timeout, tls),
        )
        .await?;
        Ok(Self(PacketSocket::Via {
            relay: Box::new(relay),
            target,
            server_addrs,
        }))
    }

    pub(super) async fn direct(server: SocketAddr) -> Result<Self, DialError> {
        let options = super::current_dialer().unwrap_or_default();
        let socket = super::bind_peer_udp(server, &options)
            .await
            .map_err(|source| DialError::Connect {
                addr: server.to_string(),
                source,
            })?;
        Ok(Self(PacketSocket::Direct { socket, server }))
    }

    pub(crate) async fn send(&mut self, payload: &[u8]) -> io::Result<()> {
        match &mut self.0 {
            PacketSocket::Direct { socket, server } => socket.send_to(payload, *server).await.map(|_| ()),
            PacketSocket::Via { relay, target, .. } => Box::pin(relay.send(target, payload)).await,
        }
    }

    /// The peer IP stays fixed when Hysteria2 changes its destination port.
    pub(super) async fn send_to_port(&mut self, port: u16, payload: &[u8]) -> io::Result<()> {
        match &mut self.0 {
            PacketSocket::Direct { socket, server } => {
                let mut destination = *server;
                destination.set_port(port);
                socket.send_to(payload, destination).await.map(|_| ())
            }
            PacketSocket::Via { relay, target, .. } => {
                let original = std::mem::replace(&mut target.port, port);
                let result = Box::pin(relay.send(target, payload)).await;
                target.port = original;
                result
            }
        }
    }

    pub(super) async fn recv_from_peer(
        &mut self,
        buffer: &mut [u8],
        peer: IpAddr,
    ) -> io::Result<(usize, SocketAddr)> {
        loop {
            let (read, from) = self.recv_from(buffer).await?;
            if from.ip() == peer {
                return Ok((read, from));
            }
        }
    }

    /// Realm sends STUN and punch messages to different addresses before the
    /// association is bound to a peer for QUIC.
    pub(super) async fn send_to(&mut self, destination: SocketAddr, payload: &[u8]) -> io::Result<()> {
        match &mut self.0 {
            PacketSocket::Direct { socket, .. } => {
                socket.send_to(payload, destination).await.map(|_| ())
            }
            PacketSocket::Via { relay, .. } => {
                let target = Target {
                    host: destination.ip().to_string(),
                    port: destination.port(),
                };
                Box::pin(relay.send(&target, payload)).await
            }
        }
    }

    pub(super) async fn recv_from(&mut self, buffer: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        match &mut self.0 {
            PacketSocket::Direct { socket, .. } => socket.recv_from(buffer).await,
            PacketSocket::Via { relay, .. } => loop {
                let (from, read) = Box::pin(relay.recv(buffer)).await?;
                if let Ok(ip) = from.host.parse::<IpAddr>() {
                    return Ok((read, SocketAddr::new(ip, from.port)));
                }
            },
        }
    }

    pub(super) fn bind_peer(&mut self, peer: SocketAddr) {
        match &mut self.0 {
            PacketSocket::Direct { server, .. } => *server = peer,
            PacketSocket::Via { server_addrs, target, .. } => {
                target.host = peer.ip().to_string();
                target.port = peer.port();
                server_addrs.clear();
                server_addrs.push(peer);
            }
        }
    }

    pub(super) fn can_change_destination(&self) -> bool {
        match &self.0 {
            PacketSocket::Direct { .. } => true,
            PacketSocket::Via { relay, .. } => match relay.as_ref() {
                PacketRelay::GostRelay(_) => false,
                PacketRelay::Stream(stream) => !matches!(
                    stream.writer,
                    StreamWriter::Vmess(VmessUdpWriter { mode: VmessUdpMode::Plain, .. })
                ),
                _ => true,
            },
        }
    }

    pub(crate) async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match &mut self.0 {
            PacketSocket::Direct { socket, server } => loop {
                // Register the waker on the socket so it survives dropping
                // this read when the TUN shares scratch between polls.
                let (read, from) = poll_fn(|cx| {
                    let mut buffer = ReadBuf::new(buffer);
                    socket.poll_recv_from(cx, &mut buffer)
                        .map(|result| result.map(|from| (buffer.filled().len(), from)))
                })
                .await?;
                if from == *server {
                    return Ok(read);
                }
            },
            PacketSocket::Via {
                relay,
                server_addrs,
                ..
            } => loop {
                let (from, read) = Box::pin(relay.recv(buffer)).await?;
                if target_matches(&from, server_addrs) {
                    return Ok(read);
                }
            },
        }
    }
}

pub(super) enum PacketRelay {
    Socks5(super::socks5::Socks5Udp),
    Ss(SsUdp),
    Ssr(SsrUdp),
    Trojan(TrojanUdp),
    Sudoku(SudokuUdp),
    Hysteria(HysteriaUdp),
    Hysteria2(Hysteria2Udp),
    Tuic(super::tuic::TuicUdp),
    Snell(super::snell_v6::SnellUdp),
    TrustTunnel(super::trusttunnel::TrustTunnelUdp),
    GostRelay(super::gost_relay::GostRelayUdp),
    Masque(super::masque::MasqueUdpAssociation),
    ShadowQuic(super::shadowquic::ShadowQuicUdp),
    L3(super::l3::L3UdpSocket),
    Stream(StreamRelay),
}

/// Network required from the next hop for this outbound's server connection.
pub(crate) fn dialer_network(protocol: &Protocol, requested: NetworkKind) -> NetworkKind {
    if let Protocol::Tsudoku(option) = protocol {
        return if option.over_udp(requested == NetworkKind::Udp) {
            NetworkKind::Udp
        } else {
            NetworkKind::Tcp
        };
    }
    if super::uses_quic_relay(protocol)
        || matches!(protocol, Protocol::Tsubasa(_))
        || matches!(protocol, Protocol::Vmess(option)
            if matches!(option.network, crate::proxies::VmessNetwork::Mkcp(_)))
    {
        return NetworkKind::Udp;
    }
    if requested == NetworkKind::Tcp {
        return NetworkKind::Tcp;
    }
    match protocol {
        Protocol::Trojan(_)
        | Protocol::Anytls(_)
        | Protocol::Vless(_)
        | Protocol::TrustTunnel(_)
        | Protocol::Mieru(_)
        | Protocol::Sudoku(_)
        | Protocol::Snell(_)
        | Protocol::GostRelay(_)
        | Protocol::Vmess(_) => NetworkKind::Tcp,
        Protocol::Naive(option)
            if matches!(
                option.protocol,
                crate::proxies::NaiveProtocol::Https | crate::proxies::NaiveProtocol::Http
            ) =>
        {
            NetworkKind::Tcp
        }
        Protocol::Shadowsocks(option) if option.udp_over_tcp => NetworkKind::Tcp,
        _ => NetworkKind::Udp,
    }
}

/// Compatibility with named SOCKS5 dialers that omit the UDP advertisement.
pub(crate) fn supports_packet_relay(proxy: &Proxy) -> bool {
    matches!(proxy.protocol, Protocol::Direct | Protocol::Socks5(_))
        || proxy.udp_enabled()
            && (stream_udp(&proxy.protocol)
                || matches!(
                    proxy.protocol,
                    Protocol::Shadowsocks(_)
                        | Protocol::Ssr(_)
                        | Protocol::Trojan(_)
                        | Protocol::Sudoku(_)
                        | Protocol::Hysteria(_)
                        | Protocol::Hysteria2(_)
                        | Protocol::Tuic(_)
                        | Protocol::Snell(_)
                        | Protocol::TrustTunnel(_)
                        | Protocol::GostRelay(_)
                        | Protocol::Masque(_)
                        | Protocol::ShadowQuic(_)
                        | Protocol::Wireguard(_)
                        | Protocol::OpenVpn(_)
                ))
}

impl PacketRelay {
    fn connect<'a>(
        hops: &'a [&'a Proxy],
        target: &'a Target,
        timeout: Duration,
        tls: &'a ClientTls,
    ) -> Pin<Box<dyn Future<Output = Result<Self, DialError>> + Send + 'a>> {
        // A packet hop may dial another QUIC server through a packet hop.
        Box::pin(async move {
            let hop = hops[0];
            match &hop.protocol {
                // A named SOCKS5 dialer has historically attempted UDP ASSOCIATE
                // even when UDP is not advertised for rule/group selection.
                Protocol::Socks5(option) => {
                    let trace = super::LOCAL_HOP_TRACE.try_with(|trace| {
                        (hops.len() == 1 && trace.proxy == hop.instance_id()).then(|| {
                            // The exit may already have opened its TCP control
                            // stream through this hop. UDP is a separate setup.
                            trace.set(super::LocalHopStage::Dialing);
                            trace.clone()
                        })
                    }).ok().flatten();
                    let result = super::socks5::Socks5Udp::connect_via(option, hops, timeout, tls).await;
                    if let Some(trace) = trace {
                        trace.set(if result.is_ok() {
                            super::LocalHopStage::Ready(None)
                        } else {
                            super::LocalHopStage::Failed
                        });
                    }
                    result.map(Self::Socks5)
                }
                Protocol::Shadowsocks(option) if option.udp && !option.udp_over_tcp => {
                    SsUdp::connect(option, hops, timeout, tls)
                        .await
                        .map(Self::Ss)
                }
                Protocol::Ssr(option) if option.udp => SsrUdp::connect(option, hops, timeout, tls)
                    .await
                    .map(Self::Ssr),
                Protocol::Trojan(option) if option.udp => {
                    TrojanUdp::connect(option, hops, timeout, tls)
                        .await
                        .map(Self::Trojan)
                }
                Protocol::Sudoku(option) if option.udp => {
                    SudokuUdp::connect(option, hops, timeout, tls)
                        .await
                        .map(Self::Sudoku)
                }
                Protocol::Hysteria(option) => HysteriaUdp::connect(option, hops, timeout, tls)
                    .await
                    .map(Self::Hysteria),
                Protocol::Hysteria2(option) => Hysteria2Udp::connect(option, hops, timeout, tls)
                    .await
                    .map(Self::Hysteria2),
                Protocol::Tuic(option) if !option.udp_over_stream => {
                    super::tuic::TuicUdp::connect(option, hops, tls, timeout)
                        .await
                        .map(Self::Tuic)
                }
                Protocol::Snell(option) if option.udp => {
                    super::snell_v6::SnellUdp::connect_via(option, hops, timeout, tls)
                        .await
                        .map(Self::Snell)
                }
                Protocol::TrustTunnel(option) if option.udp => {
                    super::trusttunnel::TrustTunnelUdp::connect(option, hops, timeout, tls)
                        .await
                        .map(Self::TrustTunnel)
                }
                Protocol::GostRelay(option) if option.udp => {
                    super::gost_relay::GostRelayUdp::connect_via(option, target, hops, timeout, tls)
                        .await
                        .map(Self::GostRelay)
                }
                Protocol::Masque(option) if option.udp => {
                    super::masque::MasqueUdpAssociation::connect(option, tls, timeout)
                        .await
                        .map(Self::Masque)
                }
                Protocol::ShadowQuic(option) => {
                    super::shadowquic::ShadowQuicUdp::connect_via(option, &hops[1..], tls, timeout)
                        .await
                        .map(Self::ShadowQuic)
                }
                Protocol::Wireguard(option) if option.udp => {
                    let stack = super::wireguard::connect_stack(option, timeout)
                        .await
                        .map_err(|error| handshake("wireguard UDP", io::Error::other(error)))?;
                    stack
                        .udp_socket()
                        .map(Self::L3)
                        .map_err(|error| handshake("wireguard UDP", error))
                }
                Protocol::OpenVpn(option) => {
                    let stack = super::openvpn::connect_stack(option, timeout)
                        .await
                        .map_err(|error| handshake("openvpn UDP", io::Error::other(error)))?;
                    stack
                        .udp_socket()
                        .map(Self::L3)
                        .map_err(|error| handshake("openvpn UDP", error))
                }
                _ if stream_udp(&hop.protocol) => StreamRelay::connect(hop, target, hops, timeout, tls)
                    .await
                    .map(Self::Stream),
                _ => Err(DialError::Chain(format!(
                    "UDP through {}({}): the hop cannot relay UDP",
                    hop.name,
                    hop.type_name()
                ))),
            }
        })
    }

    async fn send(&mut self, target: &Target, payload: &[u8]) -> io::Result<()> {
        match self {
            Self::Socks5(relay) => relay.send(target, payload).await,
            Self::Ss(relay) => relay.send(target, payload).await,
            Self::Ssr(relay) => relay.send(target, payload).await,
            Self::Trojan(relay) => relay.send(target, payload).await,
            Self::Sudoku(relay) => relay.send(target, payload).await,
            Self::Hysteria(relay) => relay.send(target, payload).await,
            Self::Hysteria2(relay) => relay.send(target, payload).await,
            Self::Tuic(relay) => relay.send(target, payload).await,
            Self::Snell(relay) => relay.send(target, payload).await,
            Self::TrustTunnel(relay) => relay.send(target, payload).await,
            Self::GostRelay(relay) => relay.send(payload).await,
            Self::Masque(relay) => relay.send(target, payload).await,
            Self::ShadowQuic(relay) => relay.send(target, payload).await,
            Self::L3(relay) => {
                let ip = target
                    .host
                    .parse::<IpAddr>()
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
                relay.send(SocketAddr::new(ip, target.port), payload).await
            }
            Self::Stream(relay) => relay.send(target, payload).await,
        }
    }

    async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<(Target, usize)> {
        loop {
            let packet = match self {
                Self::Socks5(relay) => relay.recv(buffer).await?,
                Self::Ss(relay) => relay.recv(buffer).await?,
                Self::Ssr(relay) => relay.recv(buffer).await?,
                Self::Trojan(relay) => relay.recv(buffer).await?,
                Self::Sudoku(relay) => relay.recv(buffer).await?,
                Self::Hysteria(relay) => relay.recv(buffer).await?,
                Self::Hysteria2(relay) => relay.recv(buffer).await?,
                Self::Tuic(relay) => relay.recv(buffer).await?,
                Self::Snell(relay) => relay.recv(buffer).await?,
                Self::TrustTunnel(relay) => relay.recv(buffer).await?,
                Self::GostRelay(relay) => relay
                    .recv(buffer)
                    .await?
                    .map(|read| (relay.target().clone(), read)),
                Self::Masque(relay) => relay.recv(buffer).await?,
                Self::ShadowQuic(relay) => relay.recv(buffer).await?,
                Self::L3(relay) => {
                    let (from, read) = relay.recv(buffer).await?;
                    Some((
                        Target {
                            host: from.ip().to_string(),
                            port: from.port(),
                        },
                        read,
                    ))
                }
                Self::Stream(relay) => relay.recv(buffer).await?,
            };
            if let Some(packet) = packet {
                return Ok(packet);
            }
            if !matches!(self, Self::Socks5(_) | Self::Ss(_) | Self::Ssr(_)) {
                return Err(dialer_closed());
            }
        }
    }
}

/// Shadowsocks datagrams for one association.
pub struct SsUdp {
    transport: PacketTransport,
    codec: SsUdpCodec,
}

enum SsUdpCodec {
    Aead2017(super::shadowsocks::SsDatagram),
    Aead2022(Box<super::shadowsocks::Ss2022Datagram>),
}

impl SsUdp {
    pub(crate) fn shares_read_scratch(&self) -> bool {
        self.transport.reads_whole_datagrams()
    }

    pub async fn connect(
        option: &ShadowsocksOutbound,
        via: &[&crate::proxies::Proxy],
        timeout: std::time::Duration,
        tls: &super::tls::ClientTls,
    ) -> Result<SsUdp, DialError> {
        debug_assert!(option.udp);
        let server = Target {
            host: option.server.clone(),
            port: option.port,
        };
        let transport = PacketTransport::connect(&server, &via[1..], timeout, tls).await?;
        let codec = match option.cipher {
            ShadowsocksCipher::Aead2017(cipher) => SsUdpCodec::Aead2017(super::shadowsocks::SsDatagram {
                cipher,
                password: option.password.expose().to_string(),
            }),
            ShadowsocksCipher::Aead2022(cipher) => SsUdpCodec::Aead2022(Box::new(
                super::shadowsocks::Ss2022Datagram::new(option, cipher)
                    .map_err(|err| handshake("ss udp", err))?,
            )),
        };
        Ok(SsUdp { transport, codec })
    }

    /// Seal `target || payload` into one datagram and send it.
    pub async fn send(&mut self, target: &Target, payload: &[u8]) -> io::Result<()> {
        match &mut self.codec {
            SsUdpCodec::Aead2017(codec) => {
                let mut plain = address_header(target);
                plain.extend_from_slice(payload);
                self.transport.send(&codec.encode(&plain)).await
            }
            SsUdpCodec::Aead2022(codec) => self.transport.send(&codec.encode(target, payload)?).await,
        }
    }

    /// Receive and open one datagram; returns the sender and the payload.
    pub async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<Option<(Target, usize)>> {
        let read = self.transport.recv(buffer).await?;
        let plain = match &mut self.codec {
            SsUdpCodec::Aead2017(codec) => match codec.decode(&buffer[..read]) {
                Ok(plain) => plain,
                // Drop datagrams that fail authentication.
                Err(_) => return Ok(None),
            },
            SsUdpCodec::Aead2022(codec) => return Ok(codec.decode(&mut buffer[..read])),
        };
        let Some((target, header)) = parse_address(&plain, 0) else {
            return Ok(None);
        };
        let payload = &plain[header..];
        buffer[..payload.len()].copy_from_slice(payload);
        Ok(Some((target, payload.len())))
    }
}

/// Sudoku UDP-over-TCP: the pinned `ListenPacketContext` opens a normal Sudoku
/// stream, sends the KIP `StartUoT` control message and then carries
/// `u16 address length | u16 payload length | SOCKS5 address | payload`
/// frames. One association serves every destination (each frame names its
/// own), exactly like `transport/sudoku/uot.go`.
pub struct SudokuUdp {
    stream: BoxStream,
    read_buf: BytesMut,
}

impl SudokuUdp {
    pub async fn connect(
        option: &crate::proxies::SudokuOutbound,
        via: &[&crate::proxies::Proxy],
        timeout: std::time::Duration,
        tls: &ClientTls,
    ) -> Result<SudokuUdp, DialError> {
        debug_assert!(option.udp);
        if via.len() <= 1 {
            let (stream, _) =
                super::sudoku::connect(option, super::sudoku::Handshake::StartUot, None).await?;
            return Ok(Self {
                stream,
                read_buf: BytesMut::new(),
            });
        }
        let stream = server_stream(&option.server, option.port, via, timeout, tls).await?;
        let (stream, _) = super::sudoku::connect_stream(
            option,
            super::sudoku::Handshake::StartUot,
            None,
            stream,
            super::peer_of(via[0]),
        )
        .await?;
        Ok(SudokuUdp {
            stream,
            read_buf: BytesMut::new(),
        })
    }

    pub async fn send(&mut self, target: &Target, payload: &[u8]) -> io::Result<()> {
        if payload.len() > u16::MAX as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "sudoku UDP payload exceeds the u16 frame length",
            ));
        }
        check_host(target)?;
        let mut frame = Vec::with_capacity(4 + target.host.len() + 20 + payload.len());
        frame.extend_from_slice(&[0, 0]);
        frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        SocksAddr::append(&mut frame, target);
        let address_len = (frame.len() - 4) as u16;
        frame[..2].copy_from_slice(&address_len.to_be_bytes());
        frame.extend_from_slice(payload);
        self.stream.write_all(&frame).await?;
        self.stream.flush().await
    }

    pub async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<Option<(Target, usize)>> {
        Format::Sudoku.recv(&mut self.stream, &mut self.read_buf, buffer).await
    }

    pub(crate) async fn recv_vec(&mut self, buffer: &mut Vec<u8>) -> io::Result<Option<(Target, usize)>> {
        Format::Sudoku.recv(&mut self.stream, &mut self.read_buf, buffer).await
    }
}

/// ShadowsocksR datagrams for one association (`ssr.cipher.PacketConn` then
/// `ssr.protocol.PacketConn` in the pinned outbound): each datagram is
/// `IV || cipher(protocol packet)` and the protocol packet carries the SOCKS5
/// address plus the payload. The obfs layer is not used on the UDP path.
pub struct SsrUdp {
    transport: PacketTransport,
    cipher: crate::proxies::SsrCipher,
    key: Vec<u8>,
    protocol: Box<dyn super::ssr::protocol::Protocol>,
}

impl SsrUdp {
    pub(crate) fn shares_read_scratch(&self) -> bool {
        self.transport.reads_whole_datagrams()
    }

    pub async fn connect(
        option: &crate::proxies::SsrOutbound,
        via: &[&crate::proxies::Proxy],
        timeout: std::time::Duration,
        tls: &super::tls::ClientTls,
    ) -> Result<SsrUdp, DialError> {
        debug_assert!(option.udp);
        let server = Target {
            host: option.server.clone(),
            port: option.port,
        };
        let transport = PacketTransport::connect(&server, &via[1..], timeout, tls).await?;
        let key = crate::keys::evp_bytes_to_key(
            option.password.expose().as_bytes(),
            option.cipher.key_len(),
        );
        let overhead = option.obfs.overhead() + option.protocol.overhead();
        let protocol = super::ssr::protocol::build(option, key.clone(), Vec::new(), overhead);
        Ok(SsrUdp {
            transport,
            cipher: option.cipher,
            key,
            protocol,
        })
    }

    pub async fn send(&mut self, target: &Target, payload: &[u8]) -> io::Result<()> {
        let mut plain = address_header(target);
        plain.extend_from_slice(payload);
        let mut packet = Vec::new();
        self.protocol.encode_packet(&plain, &mut packet)?;
        let datagram = super::ssr::pack_datagram(self.cipher, &self.key, &packet);
        self.transport.send(&datagram).await
    }

    pub async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<Option<(Target, usize)>> {
        let read = self.transport.recv(buffer).await?;
        let packet = match super::ssr::unpack_datagram(self.cipher, &self.key, &buffer[..read]) {
            Ok(packet) => packet,
            Err(_) => return Ok(None),
        };
        let plain = match self.protocol.decode_packet(&packet) {
            Ok(plain) => plain,
            Err(_) => return Ok(None),
        };
        let Some((target, header)) = parse_address(&plain, 0) else {
            return Ok(None);
        };
        let payload = &plain[header..];
        if payload.len() > buffer.len() {
            return Ok(None);
        }
        buffer[..payload.len()].copy_from_slice(payload);
        Ok(Some((target, payload.len())))
    }
}

/// Trojan UDP association: one TLS stream carrying `cmd = 3` and frames of
/// `addr | length(2) | CRLF | payload` in both directions.
pub struct TrojanUdp {
    stream: BoxStream,
    read_buf: BytesMut,
    frame: Vec<u8>,
}

impl TrojanUdp {
    pub async fn connect(
        option: &TrojanOutbound,
        via: &[&crate::proxies::Proxy],
        timeout: std::time::Duration,
        tls: &ClientTls,
    ) -> Result<TrojanUdp, DialError> {
        // The request includes a dummy address; the UDP frames carry the
        // actual destinations.
        let dummy = Target { host: "0.0.0.0".into(), port: 0 };
        let stream = if let crate::proxies::TrojanNetwork::Grpc(settings) = &option.network {
            let hops = via.get(1..).unwrap_or_default();
            super::trojan::dial_grpc(option, settings, &dummy, 3, hops, timeout, tls)
                .await?
                .stream
        } else {
            let stream = server_stream(&option.server, option.port, via, timeout, tls).await?;
            super::trojan::start(stream, option, &dummy, 3, tls).await?
        };
        Ok(TrojanUdp {
            stream,
            read_buf: BytesMut::new(),
            frame: Vec::new(),
        })
    }

    pub async fn send(&mut self, target: &Target, payload: &[u8]) -> io::Result<()> {
        check_host(target)?;
        let length = u16::try_from(payload.len()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "Trojan UDP datagram too long")
        })?;
        let frame = &mut self.frame;
        frame.clear();
        frame.reserve(target.host.len() + 24 + payload.len());
        SocksAddr::append(frame, target);
        frame.extend_from_slice(&length.to_be_bytes());
        frame.extend_from_slice(b"\r\n");
        frame.extend_from_slice(payload);
        self.stream.write_all(frame).await?;
        self.stream.flush().await
    }

    pub async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<Option<(Target, usize)>> {
        Format::Trojan.recv(&mut self.stream, &mut self.read_buf, buffer).await
    }

    pub(crate) async fn recv_vec(&mut self, buffer: &mut Vec<u8>) -> io::Result<Option<(Target, usize)>> {
        Format::Trojan.recv(&mut self.stream, &mut self.read_buf, buffer).await
    }
}

/// Open the server's TCP transport through the configured stream dialers.
pub(crate) async fn server_stream(
    server: &str,
    port: u16,
    via: &[&Proxy],
    timeout: Duration,
    tls: &ClientTls,
) -> Result<BoxStream, DialError> {
    if via.len() <= 1 {
        return Ok(Box::new(connect_tcp(server, port).await?));
    }
    let target = Target {
        host: server.to_string(),
        port,
    };
    super::connect_via_hops(&via[1..], &target, timeout, tls).await
}

/// VLESS UDP association. The pinned outbound never uses the bare UDP command:
/// `packet-encoding: packetaddr|packet` selects packet-addr, and the default
/// (no packet-addr) selects XUDP, so the kernel speaks exactly those two
/// framings. XUDP frames are the mux frames (`len | sid | status | option |
/// network | address | u16 len | data`); packet-addr frames are the 2-byte
/// length records of the vless `PacketConn` with the destination inside the
/// payload.
pub struct VlessUdp(VlessUdpReader, VlessUdpWriter);

pub(crate) struct VlessUdpWriter {
    stream: tokio::io::WriteHalf<BoxStream>,
    mode: VlessUdpMode,
    bound: Arc<OnceLock<Target>>,
    frame: Vec<u8>,
}

pub(crate) struct VlessUdpReader {
    stream: tokio::io::ReadHalf<BoxStream>,
    frames: VlessFrames,
    bound: Arc<OnceLock<Target>>,
}

enum VlessFrames {
    Xudp(xudp::Reader),
    PacketAddr(BytesMut),
}

#[derive(Clone, Copy)]
enum VlessUdpMode {
    Xudp,
    PacketAddr,
}

impl VlessUdp {
    pub async fn connect(
        option: &crate::proxies::VlessOutbound,
        via: &[&crate::proxies::Proxy],
        timeout: std::time::Duration,
        tls: &ClientTls,
    ) -> Result<VlessUdp, DialError> {
        debug_assert!(option.udp);
        let (mode, command, target) = if option.xudp {
            (VlessUdpMode::Xudp, super::vless::CMD_MUX, None)
        } else {
            let target = Target { host: PACKETADDR_MAGIC.into(), port: 443 };
            (VlessUdpMode::PacketAddr, super::vless::CMD_UDP, Some(target))
        };
        let vision = option.flow.as_deref() == Some(super::vless::VISION_FLOW);
        if matches!(option.network, crate::proxies::VlessNetwork::Tcp)
            && (vision || option.reality.is_some())
        {
            let stream = server_stream(&option.server, option.port, via, timeout, tls).await?;
            if vision && !option.xudp {
                return Err(handshake("vless vision UDP", io::Error::new(io::ErrorKind::Unsupported, "Vision UDP requires XUDP")));
            }
            let stream = super::vless::protected_client(stream, option, target.as_ref(), command, tls).await?;
            return Ok(Self::from_stream(stream, mode));
        }
        let header = super::vless::request_header_command(&option.uuid, target.as_ref(), command);
        let stream = if let crate::proxies::VlessNetwork::Grpc(settings) = &option.network {
            let (stream, _, _) = super::vless::dial_grpc(option, settings, via.get(1..).unwrap_or_default(), timeout, tls, &header).await?;
            stream
        } else if matches!(&option.network, crate::proxies::VlessNetwork::Xhttp(settings) if settings.needs_transport_dial()) {
            let (stream, _, _) = Box::pin(super::vless::dial_xhttp(
                option, via.get(1..).unwrap_or_default(), timeout, tls, &header,
            )).await?;
            stream
        } else {
            let stream = server_stream(&option.server, option.port, via, timeout, tls).await?;
            super::vless::open_transport(stream, option, tls, &header).await?
        };
        Ok(Self::from_stream(super::vless::strip_response(stream), mode))
    }

    fn from_stream(stream: BoxStream, mode: VlessUdpMode) -> Self {
        let (read, write) = tokio::io::split(stream);
        // Replies without an address refer to the original destination even
        // if a different destination answered first.
        let bound = Arc::new(OnceLock::new());
        Self(
            VlessUdpReader {
                stream: read,
                bound: bound.clone(),
                frames: match mode {
                    VlessUdpMode::Xudp => VlessFrames::Xudp(xudp::Reader::default()),
                    VlessUdpMode::PacketAddr => VlessFrames::PacketAddr(BytesMut::new()),
                },
            },
            VlessUdpWriter { stream: write, mode, bound, frame: Vec::new() },
        )
    }

    pub(crate) fn into_halves(self) -> (VlessUdpReader, VlessUdpWriter) {
        (self.0, self.1)
    }

    pub async fn send(&mut self, target: &Target, payload: &[u8]) -> io::Result<()> {
        self.1.send(target, payload).await
    }

    pub async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<Option<(Target, usize)>> {
        self.0.recv(buffer).await
    }
}

impl VlessUdpWriter {
    pub(crate) async fn send(&mut self, target: &Target, payload: &[u8]) -> io::Result<()> {
        let frame = &mut self.frame;
        match self.mode {
            VlessUdpMode::Xudp => {
                let first = self.bound.get().is_none();
                xudp::encode(frame, first, target, payload)?;
                if first {
                    let _ = self.bound.set(target.clone());
                }
                self.stream.write_all(frame).await?;
                self.stream.flush().await
            }
            VlessUdpMode::PacketAddr => {
                let addr = resolve(target).await?;
                frame.clear();
                frame.extend_from_slice(&[0, 0]);
                push_packet_address(frame, addr);
                let length = u16::try_from(frame.len() - 2 + payload.len()).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "VLESS packet-addr datagram too long")
                })?;
                frame[..2].copy_from_slice(&length.to_be_bytes());
                frame.extend_from_slice(payload);
                self.stream.write_all(frame).await?;
                self.stream.flush().await
            }
        }
    }
}

/// Public receive calls use fixed slices. Relay workers can also take
/// ownership of an already decoded record and pass it straight to a queue.
pub(crate) trait DatagramBuffer {
    /// Only raw socket reads need space for a full datagram before polling.
    fn socket_buffer(&mut self) -> &mut [u8];

    fn put_payload(&mut self, payload: &[u8]) -> io::Result<()>;

    /// Some adapters deliberately truncate a datagram to the caller's slice.
    fn put_truncated(&mut self, payload: &[u8]) -> usize;

    fn put_record(&mut self, record: Vec<u8>) -> io::Result<()> {
        self.put_payload(&record)
    }
}

impl DatagramBuffer for [u8] {
    fn socket_buffer(&mut self) -> &mut [u8] {
        self
    }

    fn put_truncated(&mut self, payload: &[u8]) -> usize {
        let len = self.len().min(payload.len());
        self[..len].copy_from_slice(&payload[..len]);
        len
    }

    fn put_payload(&mut self, payload: &[u8]) -> io::Result<()> {
        let dst = self.get_mut(..payload.len()).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "UDP frame exceeds receive buffer")
        })?;
        dst.copy_from_slice(payload);
        Ok(())
    }
}

impl DatagramBuffer for Vec<u8> {
    fn socket_buffer(&mut self) -> &mut [u8] {
        self.resize(MAX_DATAGRAM, 0);
        self
    }

    fn put_truncated(&mut self, payload: &[u8]) -> usize {
        self.clear();
        self.extend_from_slice(payload);
        self.len()
    }

    fn put_payload(&mut self, payload: &[u8]) -> io::Result<()> {
        self.put_truncated(payload);
        Ok(())
    }

    fn put_record(&mut self, record: Vec<u8>) -> io::Result<()> {
        *self = record;
        Ok(())
    }
}

/// Keep partial bytes in the association across cancelled reads. The
/// protocol must validate the declared frame size before requesting more.
pub(super) async fn read_frame_bytes<R: AsyncRead + Unpin + ?Sized>(
    stream: &mut R,
    pending: &mut BytesMut,
) -> io::Result<bool> {
    pending.reserve(2048);
    if stream.read_buf(pending).await? > 0 {
        return Ok(true);
    }
    if !pending.is_empty() {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "incomplete UDP frame"));
    }
    Ok(false)
}

pub(super) fn consume_frame(pending: &mut BytesMut, consumed: usize) {
    if consumed == pending.len() {
        pending.clear();
    } else {
        pending.advance(consumed);
    }
}

impl VlessUdpReader {
    pub(crate) async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<Option<(Target, usize)>> {
        self.read_frame(buffer).await
    }

    async fn read_frame<B: DatagramBuffer + ?Sized>(&mut self, buffer: &mut B) -> io::Result<Option<(Target, usize)>> {
        match &mut self.frames {
            VlessFrames::PacketAddr(pending) => {
                Format::PacketAddr.recv(&mut self.stream, pending, buffer).await
            }
            VlessFrames::Xudp(reader) => loop {
                match reader.next(self.bound.get(), buffer)? {
                    xudp::Frame::Datagram(target, len) => return Ok(Some((target, len))),
                    xudp::Frame::End => return Ok(None),
                    xudp::Frame::Incomplete => {}
                }
                let pending = reader.pending();
                pending.reserve(2048);
                if self.stream.read_buf(pending).await? == 0 {
                    return reader.eof();
                }
            },
        }
    }
}
const PACKETADDR_MAGIC: &str = "sp.packet-addr.v2fly.arpa";

/// UoT `AddrParser` (`sing/common/uot`): family byte 0 IPv4, 1 IPv6, 2 FQDN,
/// then the address and the port (different from SOCKS5's 1/4/3).
pub(super) fn push_uot_address(out: &mut Vec<u8>, target: &Target) {
    let start = out.len();
    SocksAddr::append(out, target);
    out[start] = match out[start] {
        1 => 0,
        4 => 1,
        3 => 2,
        _ => unreachable!("SOCKS5 address type"),
    };
}

/// The v2 unconnected request uses a SOCKS address for the initial target.
/// Datagram frames use the UoT address families above.
pub(super) fn uot_v2_request(target: &Target) -> Result<Vec<u8>, DialError> {
    check_host(target).map_err(|error| handshake("UoT", error))?;
    let mut request = Vec::with_capacity(target.host.len() + 21);
    request.push(0);
    SocksAddr::append(&mut request, target);
    Ok(request)
}

/// Packet-addr carries ATYP 1 for IPv4 or 2 for IPv6, then the address
/// and port. No domain form exists, so the caller resolves.
fn push_packet_address(out: &mut Vec<u8>, addr: SocketAddr) {
    match addr.ip() {
        IpAddr::V4(v4) => {
            out.push(1);
            out.extend_from_slice(&v4.octets());
        }
        IpAddr::V6(v6) => {
            out.push(2);
            out.extend_from_slice(&v6.octets());
        }
    }
    out.extend_from_slice(&addr.port().to_be_bytes());
}

fn parse_packet_address(bytes: &[u8], offset: usize) -> Option<(Target, usize)> {
    let atyp = *bytes.get(offset)?;
    let mut cursor = offset + 1;
    let host = match atyp {
        1 => {
            let octets = bytes.get(cursor..cursor + 4)?;
            cursor += 4;
            std::net::Ipv4Addr::new(octets[0], octets[1], octets[2], octets[3]).to_string()
        }
        2 => {
            let octets = bytes.get(cursor..cursor + 16)?;
            cursor += 16;
            std::net::Ipv6Addr::from(<[u8; 16]>::try_from(octets).ok()?).to_string()
        }
        _ => return None,
    };
    let port = u16::from_be_bytes([*bytes.get(cursor)?, *bytes.get(cursor + 1)?]);
    Some((Target { host, port }, cursor + 2 - offset))
}

/// One AnyTLS UoT v2 stream carrying datagrams for multiple destinations.
pub struct AnytlsUot {
    stream: super::anytls::AnyUotStream,
}

pub type AnyUotReader = AddressedUotReader<super::anytls::AnyUotStream>;
pub type AnyUotWriter = AddressedUotWriter<super::anytls::AnyUotStream>;

impl AnytlsUot {
    pub async fn connect(
        option: &crate::proxies::AnytlsOutbound,
        target: &Target,
        via: &[&crate::proxies::Proxy],
        timeout: Duration,
        tls: &ClientTls,
    ) -> Result<Self, DialError> {
        debug_assert!(option.udp);
        let (stream, _server) = super::anytls::dial_uot(option, target, via, timeout, tls).await?;
        Ok(Self { stream })
    }

    pub fn into_halves(self) -> (AnyUotReader, AnyUotWriter) {
        split_addressed_uot(self.stream)
    }
}

/// VMess UDP association: XUDP (mux frames), packet-addr (magic destination
/// plus the ip:port inside the record) or plain `command 2` bound to one
/// destination, matching the pinned `NewVmess` resolution.
pub struct VmessUdp(VmessUdpReader, VmessUdpWriter);

pub(crate) struct VmessUdpWriter {
    packet: super::vmess::VmessPacketWriter,
    mode: VmessUdpMode,
    bound: Target,
    first: bool,
    frame: Vec<u8>,
}

pub(crate) struct VmessUdpReader {
    packet: super::vmess::VmessPacketReader,
    mode: VmessUdpMode,
    bound: Target,
    xudp: xudp::Reader,
}

#[derive(Clone, Copy)]
enum VmessUdpMode {
    Xudp,
    PacketAddr,
    Plain,
}

impl VmessUdp {
    pub async fn connect(
        option: &crate::proxies::VmessOutbound,
        target: &Target,
        via: &[&crate::proxies::Proxy],
        timeout: std::time::Duration,
        tls: &ClientTls,
    ) -> Result<VmessUdp, DialError> {
        debug_assert!(option.udp);
        let mode = if option.xudp {
            VmessUdpMode::Xudp
        } else if option.packet_addr {
            VmessUdpMode::PacketAddr
        } else {
            VmessUdpMode::Plain
        };
        let packet = match mode {
            VmessUdpMode::Xudp => {
                // The mux command carries no destination in the request.
                let ignored = Target {
                    host: "0.0.0.0".to_string(),
                    port: 0,
                };
                super::vmess::dial_mux(option, &ignored, via, timeout, tls).await?
            }
            VmessUdpMode::PacketAddr => {
                let magic = Target {
                    host: PACKETADDR_MAGIC.to_string(),
                    port: 443,
                };
                super::vmess::dial_packet(option, &magic, via, timeout, tls).await?
            }
            VmessUdpMode::Plain => {
                super::vmess::dial_packet(option, target, via, timeout, tls).await?
            }
        };
        let (read, write) = packet.into_halves();
        Ok(VmessUdp(
            VmessUdpReader { packet: read, mode, bound: target.clone(), xudp: xudp::Reader::default() },
            VmessUdpWriter { packet: write, mode, bound: target.clone(), first: true, frame: Vec::new() },
        ))
    }

    /// Split a plain (`command 2`) association into independent halves, one
    /// per destination in the engine's map.
    pub fn into_plain_halves(self) -> (super::vmess::VmessPacketReader, super::vmess::VmessPacketWriter) {
        debug_assert!(matches!(self.0.mode, VmessUdpMode::Plain));
        (self.0.packet, self.1.packet)
    }

    pub(crate) fn into_halves(self) -> (VmessUdpReader, VmessUdpWriter) {
        (self.0, self.1)
    }

    pub async fn send(&mut self, target: &Target, payload: &[u8]) -> io::Result<()> {
        self.1.send(target, payload).await
    }

    pub async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<Option<(Target, usize)>> {
        self.0.recv(buffer).await
    }

    pub(crate) async fn recv_vec(&mut self, buffer: &mut Vec<u8>) -> io::Result<Option<(Target, usize)>> {
        self.0.read_frame(buffer).await
    }
}

impl VmessUdpWriter {
    pub(crate) async fn send(&mut self, target: &Target, payload: &[u8]) -> io::Result<()> {
        match self.mode {
            VmessUdpMode::Xudp => {
                xudp::encode(&mut self.frame, self.first, target, payload)?;
                self.packet.send(&self.frame).await?;
                self.first = false;
                Ok(())
            }
            VmessUdpMode::PacketAddr => {
                let addr = resolve(target).await?;
                self.frame.clear();
                push_packet_address(&mut self.frame, addr);
                self.frame.extend_from_slice(payload);
                self.packet.send(&self.frame).await
            }
            VmessUdpMode::Plain => {
                if target != &self.bound {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "vmess plain UDP is bound to its first destination",
                    ));
                }
                self.packet.send(payload).await
            }
        }
    }
}

impl VmessUdpReader {
    pub(crate) async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<Option<(Target, usize)>> {
        self.read_frame(buffer).await
    }

    async fn read_frame<B: DatagramBuffer + ?Sized>(
        &mut self,
        buffer: &mut B,
    ) -> io::Result<Option<(Target, usize)>> {
        loop {
            if matches!(self.mode, VmessUdpMode::Xudp) {
                match self.xudp.next(Some(&self.bound), buffer)? {
                    xudp::Frame::Datagram(target, len) => return Ok(Some((target, len))),
                    xudp::Frame::End => return Ok(None),
                    xudp::Frame::Incomplete => {}
                }
            }
            let Some(record) = self.packet.recv_record().await? else {
                return self.xudp.eof();
            };
            let (target, offset) = match self.mode {
                VmessUdpMode::Plain => (self.bound.clone(), 0),
                VmessUdpMode::PacketAddr => parse_packet_address(&record, 0).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "invalid VMess packet-addr reply")
                })?,
                VmessUdpMode::Xudp => {
                    self.xudp.push_record(record);
                    continue;
                }
            };
            let len = record.len() - offset;
            if offset == 0 {
                buffer.put_record(record)?;
            } else {
                buffer.put_payload(&record[offset..])?;
            }
            return Ok(Some((target, len)));
        }
    }
}
/// One Shadowsocks UoT stream carrying datagrams for multiple destinations.
pub struct SsUot {
    stream: BoxStream,
}

impl SsUot {
    pub async fn connect(
        option: &crate::proxies::ShadowsocksOutbound,
        target: &Target,
        via: &[&crate::proxies::Proxy],
        timeout: std::time::Duration,
        tls: &ClientTls,
    ) -> Result<SsUot, DialError> {
        debug_assert!(option.udp_over_tcp);
        let server = server_stream(&option.server, option.port, via, timeout, tls).await?;
        let magic = Target {
            host: if option.udp_over_tcp_version == 1 {
                "sp.udp-over-tcp.arpa".to_string()
            } else {
                "sp.v2.udp-over-tcp.arpa".to_string()
            },
            port: 0,
        };
        let mut stream = super::shadowsocks::connect_outbound(server, option, &magic, tls)
        .await
        .map_err(|e| handshake("ss-uot", e))?;
        if option.udp_over_tcp_version != 1 {
            // Mihomo sends a v2 request with isConnect=0 and the initial
            // destination. Both versions carry the address in each frame.
            stream
                .write_all(&uot_v2_request(target)?)
                .await
                .map_err(|e| handshake("ss-uot", e))?;
            stream.flush().await.map_err(|e| handshake("ss-uot", e))?;
        }
        Ok(Self { stream })
    }

    /// Split into independent read/write halves for interleaved datagrams.
    pub fn into_halves(self) -> (SsUotReader, SsUotWriter) {
        split_addressed_uot(self.stream)
    }
}

pub type SsUotReader = AddressedUotReader<BoxStream>;
pub type SsUotWriter = AddressedUotWriter<BoxStream>;

pub(crate) fn split_addressed_uot<S: AsyncRead + AsyncWrite>(
    stream: S,
) -> (AddressedUotReader<S>, AddressedUotWriter<S>) {
    let (read, write) = tokio::io::split(stream);
    (
        AddressedUotReader { read, pending: BytesMut::new() },
        AddressedUotWriter { write, frame: Vec::new() },
    )
}

/// Read half of a UoT stream that carries the source address in every reply.
pub struct AddressedUotReader<S> {
    read: tokio::io::ReadHalf<S>,
    pending: BytesMut,
}

impl<S: AsyncRead + Unpin> AddressedUotReader<S> {
    pub async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<Option<(Target, usize)>> {
        self.read_frame(buffer).await
    }

    async fn read_frame<B: DatagramBuffer + ?Sized>(&mut self, buffer: &mut B) -> io::Result<Option<(Target, usize)>> {
        Format::Uot.recv(&mut self.read, &mut self.pending, buffer).await
    }
}

/// Write half of a UoT stream that carries the destination in every request.
pub struct AddressedUotWriter<S> {
    write: tokio::io::WriteHalf<S>,
    frame: Vec<u8>,
}

impl<S: AsyncWrite + Unpin> AddressedUotWriter<S> {
    pub async fn send(&mut self, target: &Target, payload: &[u8]) -> io::Result<()> {
        let length = u16::try_from(payload.len()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "UDP payload exceeds the UoT frame size")
        })?;
        self.frame.clear();
        check_host(target)?;
        self.frame.reserve(payload.len() + target.host.len().max(19) + 6);
        push_uot_address(&mut self.frame, target);
        self.frame.extend_from_slice(&length.to_be_bytes());
        self.frame.extend_from_slice(payload);
        self.write.write_all(&self.frame).await?;
        self.write.flush().await
    }
}

/// Identity of a UDP association inside one inbound relay. A destination is
/// present when the transport is bound to it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UotKey {
    pub proxy: String,
    pub target: Option<Target>,
}

/// One TUIC Connect stream carrying addressed UoT datagrams.
pub struct TuicUot {
    stream: super::tuic::TuicStream,
}

pub type TuicUotReader = AddressedUotReader<super::tuic::TuicStream>;
pub type TuicUotWriter = AddressedUotWriter<super::tuic::TuicStream>;

impl TuicUot {
    pub async fn connect(
        option: &crate::proxies::TuicOutbound,
        target: &Target,
        via: &[&crate::proxies::Proxy],
        timeout: Duration,
        tls: &ClientTls,
    ) -> Result<Self, DialError> {
        debug_assert!(option.udp_over_stream);
        let (stream, _server, _version) = super::tuic::dial_uot_via(
            option,
            target,
            via.get(1..).unwrap_or_default(),
            tls,
            timeout,
        )
        .await?;
        Ok(Self { stream })
    }

    pub fn into_halves(self) -> (TuicUotReader, TuicUotWriter) {
        split_addressed_uot(self.stream)
    }
}

pub(crate) enum StreamReader {
    Bound(UotReader),
    Vless(VlessUdpReader),
    Vmess(VmessUdpReader),
}

impl StreamReader {
    pub(crate) async fn recv(&mut self, buffer: &mut Vec<u8>) -> io::Result<Option<(Target, usize)>> {
        match self {
            Self::Bound(reader) => reader.read_frame(buffer).await,
            Self::Vless(reader) => reader.read_frame(buffer).await,
            Self::Vmess(reader) => reader.read_frame(buffer).await,
        }
    }
}

pub(crate) enum StreamWriter {
    Bound(UotWriter),
    Vless(VlessUdpWriter),
    Vmess(VmessUdpWriter),
}

impl StreamWriter {
    pub(crate) async fn send(&mut self, target: &Target, payload: &[u8]) -> io::Result<()> {
        match self {
            Self::Bound(writer) => writer.send(target, payload).await,
            Self::Vless(writer) => writer.send(target, payload).await,
            Self::Vmess(writer) => writer.send(target, payload).await,
        }
    }
}

/// These UDP transports cannot carry a hostname in the destination field.
/// Resolve it in the session before opening the association or framing data.
pub(crate) fn requires_ip_destination(protocol: &Protocol) -> bool {
    match protocol {
        Protocol::Vless(option) => option.udp && option.packet_addr && !option.xudp,
        Protocol::Vmess(option) => option.udp && option.packet_addr && !option.xudp,
        Protocol::Mieru(option) => option.udp,
        Protocol::TrustTunnel(option) => option.udp,
        _ => false,
    }
}

/// Both userspace VPNs expose the same UDP socket interface. Preserve the
/// original connection error kind for Smart's remote failure accounting.
pub(crate) async fn connect_l3_udp(
    proxy: &Proxy,
    timeout: Duration,
) -> Result<super::l3::L3UdpSocket, DialError> {
    let family = proxy.type_name();
    let stack = match &proxy.protocol {
        Protocol::Wireguard(option) => super::wireguard::connect_stack(option, timeout)
            .await
            .map_err(|error| match error {
                super::wireguard::WireguardError::Connect { source, .. } => source,
                other => io::Error::other(other),
            }),
        Protocol::OpenVpn(option) => super::openvpn::connect_stack(option, timeout)
            .await
            .map_err(|error| match error {
                super::openvpn::OpenVpnError::Connect(_, source) => source,
                other => io::Error::other(other),
            }),
        _ => unreachable!("only WireGuard and OpenVPN use an L3 UDP socket"),
    }
    .map_err(|source| handshake(family, source))?;
    stack.udp_socket().map_err(|source| handshake(family, source))
}

pub(crate) fn addressed_uot(protocol: &Protocol) -> bool {
    match protocol {
        Protocol::Anytls(option) => option.udp,
        Protocol::Shadowsocks(option) => option.udp && option.udp_over_tcp,
        Protocol::Tuic(option) => option.udp_over_stream,
        Protocol::Mieru(option) => option.udp,
        Protocol::Naive(option) => option.udp && option.udp_over_tcp,
        Protocol::Tsubasa(option) => option.udp,
        Protocol::Tsudoku(_) => true,
        _ => false,
    }
}

pub(crate) async fn connect_addressed_uot(
    proxy: &Proxy,
    target: &Target,
    hops: &[&Proxy],
    timeout: Duration,
    tls: &ClientTls,
) -> Result<(UotReader, UotWriter), DialError> {
    match &proxy.protocol {
        Protocol::Anytls(option) => {
            let (reader, writer) = AnytlsUot::connect(option, target, hops, timeout, tls)
                .await?
                .into_halves();
            Ok((UotReader::Anytls(reader), UotWriter::Anytls(writer)))
        }
        Protocol::Shadowsocks(option) => {
            let (reader, writer) = SsUot::connect(option, target, hops, timeout, tls)
                .await?
                .into_halves();
            Ok((UotReader::SsUot(reader), UotWriter::SsUot(writer)))
        }
        Protocol::Tuic(option) => {
            let (reader, writer) = TuicUot::connect(option, target, hops, timeout, tls)
                .await?
                .into_halves();
            Ok((UotReader::Tuic(reader), UotWriter::Tuic(writer)))
        }
        Protocol::Tsudoku(option) => {
            let (reader, writer) = super::tsudoku::dial_udp(
                option, hops.get(1..).unwrap_or_default(), timeout, tls,
            ).await?;
            Ok((UotReader::Tsudoku(reader), UotWriter::Tsudoku(writer)))
        }
        Protocol::Tsubasa(option) => {
            let (reader, writer) = super::tsubasa::dial_udp(
                option, target, hops.get(1..).unwrap_or_default(), timeout, tls,
            ).await?;
            Ok((UotReader::Tsubasa(reader), UotWriter::Tsubasa(writer)))
        }
        Protocol::Naive(option) => {
            let stream = super::naive::dial_uot(
                option,
                target,
                hops.get(1..).unwrap_or_default(),
                timeout,
                tls,
            )
            .await?;
            let (reader, writer) = split_addressed_uot(stream);
            Ok((UotReader::SsUot(reader), UotWriter::SsUot(writer)))
        }
        Protocol::Mieru(option) => {
            super::refuse_chain(hops.get(1..).unwrap_or_default(), "mieru")?;
            let stream = tokio::time::timeout(timeout, super::mieru::dial_udp(option, target))
                .await
                .map_err(|_| DialError::Timeout(timeout))??;
            let (read, write) = tokio::io::split(stream);
            Ok((
                UotReader::Mieru(MieruUdpReader {
                    read,
                    pending: BytesMut::new(),
                }),
                UotWriter::Mieru(MieruUdpWriter {
                    write,
                    packet: Vec::new(),
                }),
            ))
        }
        _ => unreachable!("addressed_uot checked before dispatch"),
    }
}

pub(crate) fn stream_udp(protocol: &Protocol) -> bool {
    match protocol {
        Protocol::Vless(option) => option.udp,
        Protocol::Vmess(option) => option.udp,
        _ => addressed_uot(protocol),
    }
}

pub(crate) async fn connect_stream_udp(
    proxy: &Proxy,
    target: &Target,
    hops: &[&Proxy],
    timeout: Duration,
    tls: &ClientTls,
) -> Result<(StreamReader, StreamWriter), DialError> {
    let pair = match &proxy.protocol {
        protocol if addressed_uot(protocol) => {
            let (reader, writer) = connect_addressed_uot(proxy, target, hops, timeout, tls).await?;
            (StreamReader::Bound(reader), StreamWriter::Bound(writer))
        }
        Protocol::Vless(option) => {
            let (reader, writer) = VlessUdp::connect(option, hops, timeout, tls)
                .await?
                .into_halves();
            (StreamReader::Vless(reader), StreamWriter::Vless(writer))
        }
        Protocol::Vmess(option) => {
            let (reader, writer) = VmessUdp::connect(option, target, hops, timeout, tls)
                .await?
                .into_halves();
            (StreamReader::Vmess(reader), StreamWriter::Vmess(writer))
        }
        _ => unreachable!("stream_udp checked before dispatch"),
    };
    Ok(pair)
}

/// The dedicated reader owns partial frames across sends on the shared writer.
pub(crate) struct StreamRelay {
    writer: StreamWriter,
    replies: tokio::sync::mpsc::Receiver<io::Result<(Target, Vec<u8>)>>,
    reader: tokio::task::JoinHandle<()>,
}

impl StreamRelay {
    async fn connect(
        hop: &Proxy,
        target: &Target,
        hops: &[&Proxy],
        timeout: Duration,
        tls: &ClientTls,
    ) -> Result<Self, DialError> {
        let (reader, writer) = connect_stream_udp(hop, target, hops, timeout, tls).await?;
        Ok(Self::from_halves(reader, writer))
    }

    pub(crate) fn from_halves(mut read: StreamReader, writer: StreamWriter) -> Self {
        let (tx, replies) = tokio::sync::mpsc::channel(16);
        let reader = tokio::spawn(async move {
            let mut buffer = Vec::new();
            loop {
                match read.recv(&mut buffer).await {
                    Ok(Some((from, len))) => match tx.try_reserve() {
                        Ok(slot) => {
                            debug_assert_eq!(buffer.len(), len);
                            slot.send(Ok((from, std::mem::take(&mut buffer))));
                        }
                        Err(tokio::sync::mpsc::error::TrySendError::Full(())) => {}
                        Err(tokio::sync::mpsc::error::TrySendError::Closed(())) => break,
                    },
                    Ok(None) => break,
                    Err(error) => {
                        let _ = tx.send(Err(error)).await;
                        break;
                    }
                }
            }
        });
        Self {
            writer,
            replies,
            reader,
        }
    }

    pub(crate) async fn send(&mut self, target: &Target, payload: &[u8]) -> io::Result<()> {
        self.writer.send(target, payload).await
    }

    pub(crate) async fn recv_owned(&mut self) -> io::Result<Option<(Target, Vec<u8>)>> {
        self.replies.recv().await.transpose()
    }

    pub(crate) async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<Option<(Target, usize)>> {
        let Some((from, payload)) = self.recv_owned().await? else {
            return Ok(None);
        };
        if payload.len() > buffer.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "UDP reply exceeds the receive buffer",
            ));
        }
        buffer[..payload.len()].copy_from_slice(&payload);
        Ok(Some((from, payload.len())))
    }
}

impl Drop for StreamRelay {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

/// Events from an association reader task back to the relay.
pub enum UotEvent {
    Datagram { from: Target, payload: Vec<u8> },
    Closed { key: UotKey, id: u64 },
}

/// Write half of a UDP association carried over a stream.
pub enum UotWriter {
    Anytls(AnyUotWriter),
    SsUot(SsUotWriter),
    Tuic(TuicUotWriter),
    Mieru(MieruUdpWriter),
    Tsubasa(super::tsubasa::DatagramWriter),
    Tsudoku(super::tsudoku::DatagramWriter),
    Vmess(super::vmess::VmessPacketWriter),
}

impl UotWriter {
    pub async fn send(&mut self, target: &Target, payload: &[u8]) -> io::Result<()> {
        match self {
            UotWriter::Anytls(writer) => writer.send(target, payload).await,
            UotWriter::SsUot(writer) => writer.send(target, payload).await,
            UotWriter::Tuic(writer) => writer.send(target, payload).await,
            UotWriter::Tsubasa(writer) => writer.send(target, payload).await,
            UotWriter::Tsudoku(writer) => writer.send(target, payload).await,
            UotWriter::Mieru(writer) => writer.send(target, payload).await,
            UotWriter::Vmess(writer) => writer.send(payload).await,
        }
    }
}

/// Read half of a UDP association carried over a stream.
pub enum UotReader {
    Anytls(AnyUotReader),
    SsUot(SsUotReader),
    Tuic(TuicUotReader),
    Mieru(MieruUdpReader),
    Tsubasa(super::tsubasa::DatagramReader),
    Tsudoku(super::tsudoku::DatagramReader),
    Vmess {
        reader: super::vmess::VmessPacketReader,
        /// Plain `command 2` carries no source address on replies; the pinned
        /// packet conn is bound to its destination, so the engine reports that
        /// destination.
        bound: Target,
    },
}

impl UotReader {
    pub async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<Option<(Target, usize)>> {
        self.read_frame(buffer).await
    }

    async fn read_frame<B: DatagramBuffer + ?Sized>(&mut self, buffer: &mut B) -> io::Result<Option<(Target, usize)>> {
        match self {
            UotReader::Anytls(reader) => reader.read_frame(buffer).await,
            UotReader::SsUot(reader) => reader.read_frame(buffer).await,
            UotReader::Tuic(reader) => reader.read_frame(buffer).await,
            UotReader::Tsubasa(reader) => {
                let Some((from, payload)) = reader.recv().await? else { return Ok(None) };
                let len = payload.len();
                buffer.put_record(payload)?;
                Ok(Some((from, len)))
            }
            UotReader::Tsudoku(reader) => {
                let Some((from, payload)) = reader.recv().await? else { return Ok(None) };
                let len = payload.len();
                buffer.put_record(payload)?;
                Ok(Some((from, len)))
            }
            UotReader::Mieru(reader) => reader.read_frame(buffer).await,
            UotReader::Vmess { reader, bound } => {
                let Some(record) = reader.recv_record().await? else {
                    return Ok(None);
                };
                let length = record.len();
                buffer.put_record(record)?;
                Ok(Some((bound.clone(), length)))
            }
        }
    }
}

/// Mieru v3 packet-over-stream carries the RFC 1928 UDP header inside a
/// marked, length-prefixed frame. One association serves several destinations.
pub struct MieruUdpWriter {
    write: tokio::io::WriteHalf<BoxStream>,
    packet: Vec<u8>,
}

impl MieruUdpWriter {
    async fn send(&mut self, target: &Target, payload: &[u8]) -> io::Result<()> {
        check_host(target)?;
        self.packet.clear();
        self.packet.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        SocksAddr::append(&mut self.packet, target);
        let length = u16::try_from(self.packet.len() - 3 + payload.len()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "UDP packet exceeds the Mieru frame size")
        })?;
        self.packet[1..3].copy_from_slice(&length.to_be_bytes());
        self.packet.extend_from_slice(payload);
        self.packet.push(0xff);
        self.write.write_all(&self.packet).await?;
        self.write.flush().await
    }
}

pub struct MieruUdpReader {
    read: tokio::io::ReadHalf<BoxStream>,
    pending: BytesMut,
}

impl MieruUdpReader {
    async fn read_frame<B: DatagramBuffer + ?Sized>(
        &mut self,
        buffer: &mut B,
    ) -> io::Result<Option<(Target, usize)>> {
        Format::Mieru.recv(&mut self.read, &mut self.pending, buffer).await
    }
}

/// Spawn a reader task for an association. Replies are forwarded
/// to the relay through `events`; a closed stream sends `Closed` so the engine
/// can retire the writer instead of silently losing datagrams.
pub fn spawn_uot_reader(
    reader: UotReader,
    key: UotKey,
    id: u64,
    events: tokio::sync::mpsc::Sender<UotEvent>,
) -> tokio::task::AbortHandle {
    spawn_uot_reader_with(reader, key, id, events, std::convert::identity)
}

/// The mixed listener tags both replies and close events with their owning
/// reader. Dropping a writer cannot retract replies already in the queue.
pub(crate) fn spawn_uot_reader_with<T: Send + 'static>(
    reader: UotReader,
    key: UotKey,
    id: u64,
    events: tokio::sync::mpsc::Sender<T>,
    wrap: impl Fn(UotEvent) -> T + Send + 'static,
) -> tokio::task::AbortHandle {
    let handle = tokio::spawn(async move {
        let mut reader = reader;
        let mut buffer = Vec::new();
        while let Ok(Some((from, length))) = reader.read_frame(&mut buffer).await {
            debug_assert_eq!(buffer.len(), length);
            let payload = std::mem::take(&mut buffer);
            if events.send(wrap(UotEvent::Datagram { from, payload })).await.is_err() {
                break;
            }
        }
        let _ = events.send(wrap(UotEvent::Closed { key, id })).await;
    });
    handle.abort_handle()
}

/// Hysteria v1 UDP association (`transport/hysteria/core/client.go`). The
/// pinned `DialUDP` opens one bidirectional stream with `udp=1`, reads the
/// server-assigned session id, and carries every datagram on the QUIC
/// connection:
///
/// ```text
/// session id (u32 BE) | host length (u16 BE) | host | port (u16 BE) |
/// msg id (u16 BE) | fragment id (u8) | fragment count (u8) |
/// data length (u16 BE) | data
/// ```
///
/// One association serves every destination; the server keys sessions by the
/// id and destinations by the address in each datagram. A message larger than
/// the QUIC payload limit is split by `msg id` (never 0 when fragmented).
pub struct HysteriaUdp {
    session: super::hysteria::HysteriaUdpSession,
    msg_id: u16,
    fragments: HysteriaDefragger,
}

impl HysteriaUdp {
    pub async fn connect(
        option: &crate::proxies::HysteriaOutbound,
        via: &[&crate::proxies::Proxy],
        timeout: std::time::Duration,
        tls: &ClientTls,
    ) -> Result<HysteriaUdp, DialError> {
        let session =
            super::hysteria::dial_udp_via(option, via.get(1..).unwrap_or_default(), tls, timeout)
                .await?;
        Ok(HysteriaUdp {
            session,
            msg_id: 0,
            fragments: HysteriaDefragger::default(),
        })
    }

    pub async fn send(&mut self, target: &Target, payload: &[u8]) -> io::Result<()> {
        if payload.len() > u16::MAX as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "hysteria: UDP payload exceeds the u16 data-length field",
            ));
        }
        let Some(max) = self.session.connection.max_datagram_size() else {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "hysteria: the QUIC peer disabled datagrams",
            ));
        };
        let header = 14 + target.host.len();
        if max <= header {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "hysteria: the QUIC datagram limit {max} cannot carry the {header}-byte header of a {}:{} message",
                    target.host, target.port
                ),
            ));
        }
        let chunk = max - header;
        let total = payload.len().div_ceil(chunk).max(1);
        let total = u8::try_from(total).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "hysteria: a datagram needs more than 255 fragments",
            )
        })?;
        if total <= 1 {
            return self.send_message(0, 0, 1, target, payload).await;
        }
        self.msg_id = self.msg_id.wrapping_add(1);
        if self.msg_id == 0 {
            self.msg_id = 1;
        }
        let msg_id = self.msg_id;
        for (index, part) in payload.chunks(chunk).enumerate() {
            self.send_message(msg_id, index as u8, total, target, part)
                .await?;
        }
        Ok(())
    }

    async fn send_message(
        &self,
        msg_id: u16,
        fragment: u8,
        total: u8,
        target: &Target,
        payload: &[u8],
    ) -> io::Result<()> {
        let mut message = Vec::with_capacity(14 + target.host.len() + payload.len());
        message.extend_from_slice(&self.session.session_id.to_be_bytes());
        message.extend_from_slice(&(target.host.len() as u16).to_be_bytes());
        message.extend_from_slice(target.host.as_bytes());
        message.extend_from_slice(&target.port.to_be_bytes());
        message.extend_from_slice(&msg_id.to_be_bytes());
        message.push(fragment);
        message.push(total);
        message.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        message.extend_from_slice(payload);
        self.session
            .connection
            .send_datagram(bytes::Bytes::from(message))
            .map_err(|error| {
                io::Error::new(io::ErrorKind::Other, format!("hysteria: send UDP datagram: {error}"))
            })
    }

    /// Receive one reassembled datagram. `Ok(None)` when the association ends.
    pub async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<Option<(Target, usize)>> {
        self.recv_into(buffer).await
    }

    pub(crate) async fn recv_into<B: DatagramBuffer + ?Sized>(
        &mut self,
        buffer: &mut B,
    ) -> io::Result<Option<(Target, usize)>> {
        loop {
            let Some(datagram) = self.session.recv_datagram().await else {
                return Ok(None);
            };
            let Some(message) = decode_hysteria_message(&datagram) else {
                continue;
            };
            let Some((target, payload)) = self.fragments.feed(message) else {
                continue;
            };
            let len = payload.len();
            let stored = match payload {
                std::borrow::Cow::Borrowed(data) => buffer.put_payload(data),
                std::borrow::Cow::Owned(data) => buffer.put_record(data),
            };
            if stored.is_ok() {
                return Ok(Some((target, len)));
            }
        }
    }
}

/// One decoded Hysteria v1 UDP datagram.
struct HysteriaMessage<'a> {
    host: &'a str,
    port: u16,
    msg_id: u16,
    fragment: u8,
    total: u8,
    data: &'a [u8],
}

fn decode_hysteria_message(datagram: &[u8]) -> Option<HysteriaMessage<'_>> {
    // The carrier already used the first four bytes to route this frame.
    let mut cursor = 4;
    let host_len = u16::from_be_bytes(datagram.get(cursor..cursor + 2)?.try_into().ok()?) as usize;
    cursor += 2;
    let host = std::str::from_utf8(datagram.get(cursor..cursor + host_len)?).ok()?;
    cursor += host_len;
    let port = u16::from_be_bytes(datagram.get(cursor..cursor + 2)?.try_into().ok()?);
    cursor += 2;
    let msg_id = u16::from_be_bytes(datagram.get(cursor..cursor + 2)?.try_into().ok()?);
    cursor += 2;
    let fragment = *datagram.get(cursor)?;
    cursor += 1;
    let total = *datagram.get(cursor)?;
    cursor += 1;
    let data_len = u16::from_be_bytes(datagram.get(cursor..cursor + 2)?.try_into().ok()?) as usize;
    cursor += 2;
    let data = datagram.get(cursor..cursor + data_len)?;
    if cursor + data_len != datagram.len() {
        return None;
    }
    Some(HysteriaMessage {
        host,
        port,
        msg_id,
        fragment,
        total,
        data,
    })
}

/// Reassembles fragmented Hysteria v1 datagrams by `msg id` (the pinned
/// `defragger` resets when a new message id arrives).
#[derive(Default)]
struct HysteriaDefragger {
    msg_id: u16,
    host: String,
    port: u16,
    frags: Vec<Option<Vec<u8>>>,
    count: u8,
    size: usize,
}

impl HysteriaDefragger {
    fn feed<'a>(
        &mut self,
        message: HysteriaMessage<'a>,
    ) -> Option<(Target, std::borrow::Cow<'a, [u8]>)> {
        if message.total <= 1 {
            return Some((
                Target {
                    host: message.host.to_owned(),
                    port: message.port,
                },
                message.data.into(),
            ));
        }
        if message.fragment >= message.total {
            return None;
        }
        if message.msg_id != self.msg_id {
            self.msg_id = message.msg_id;
            self.host.clear();
            self.host.push_str(message.host);
            self.port = message.port;
            self.frags = vec![None; message.total as usize];
            self.count = 0;
            self.size = 0;
        } else if self.frags.len() != message.total as usize {
            return None;
        }
        match self.frags.get_mut(message.fragment as usize) {
            Some(slot @ None) => {
                if message.data.len() > MAX_DATAGRAM - self.size {
                    self.frags.clear();
                    return None;
                }
                self.size += message.data.len();
                *slot = Some(message.data.to_vec());
                self.count += 1;
            }
            _ => return None,
        }
        if self.count as usize != self.frags.len() {
            return None;
        }
        let mut payload = Vec::with_capacity(self.size);
        for fragment in self.frags.drain(..).flatten() {
            payload.extend_from_slice(&fragment);
        }
        self.count = 0;
        Some((
            Target {
                host: std::mem::take(&mut self.host),
                port: self.port,
            },
            payload.into(),
        ))
    }
}

/// Largest UDP payload the Hysteria2 session carries (`protocol.MaxUDPSize`).
const HYSTERIA2_MAX_UDP: usize = 4096;

/// Hysteria2 UDP association over QUIC datagrams (`sing-quic/hysteria2`).
///
/// The pinned client does not use the legacy `0x403` stream-based session: a
/// `ListenPacket` allocates one session id per QUIC connection and every
/// datagram is
///
/// ```text
/// session id (u32 BE) | packet id (u16 BE) | fragment id (u8) |
/// fragment count (u8) | address length (QUIC varint) | address |
/// data...
/// ```
///
/// where `address` is the textual target (`host:port`, `[v6]:port`). The server
/// creates one packet conn per session id on the first message and routes each
/// message by its own destination, so one association serves every target.
/// Payloads larger than `udp-mtu` (pinned default 1197) are split into
/// `fragment count` datagrams that the peer reassembles by `packet id`.
pub struct Hysteria2Udp {
    session: super::hysteria_pool::PacketSession,
    observe_carrier: bool,
    packet_id: u16,
    udp_mtu: usize,
    fragments: Hysteria2Fragments,
}

impl Hysteria2Udp {
    pub async fn connect(
        option: &crate::proxies::Hysteria2Outbound,
        via: &[&crate::proxies::Proxy],
        timeout: std::time::Duration,
        tls: &ClientTls,
    ) -> Result<Hysteria2Udp, DialError> {
        let session =
            super::hysteria2::dial_udp(option, via.get(1..).unwrap_or_default(), tls, timeout)
                .await?;
        let udp_mtu = super::hysteria2::udp_session_mtu(option);
        let observe_carrier = session.lease.carrier.path.is_some()
            && matches!(via, [_, hop] if crate::smart_udp::DIALER_FEEDBACK
                .try_with(|feedback| feedback.matches(hop)).unwrap_or(false));
        Ok(Hysteria2Udp {
            session,
            observe_carrier,
            packet_id: 0,
            udp_mtu,
            fragments: Hysteria2Fragments::default(),
        })
    }

    /// Split `target || payload` into datagrams and send them.
    pub async fn send(&mut self, target: &Target, payload: &[u8]) -> io::Result<()> {
        send_hysteria2_datagram(
            self.session.lease.connection(),
            self.session.id,
            &mut self.packet_id,
            self.udp_mtu,
            target,
            payload,
            || {
                if self.observe_carrier {
                    if let Some(path) = &self.session.lease.carrier.path {
                        path.submitted();
                    }
                }
            },
        )
    }

    /// Receive one reassembled datagram. `Ok(None)` when the QUIC connection
    /// ended.
    pub async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<Option<(Target, usize)>> {
        self.recv_into(buffer).await
    }

    pub(crate) async fn recv_into<B: DatagramBuffer + ?Sized>(
        &mut self,
        buffer: &mut B,
    ) -> io::Result<Option<(Target, usize)>> {
        while let Some(datagram) = self.session.incoming.recv().await {
            let Some(message) = decode_hysteria2_datagram(&datagram) else {
                continue;
            };
            if message.session != self.session.id {
                continue;
            }
            let (target, len, stored) = if message.total <= 1 {
                let Some(target) = parse_authority(message.address) else { continue };
                (target, message.data.len(), buffer.put_payload(message.data))
            } else {
                let Some((address, payload)) = self.fragments.feed(
                    message.packet,
                    message.fragment,
                    message.total,
                    message.address,
                    message.data,
                ) else {
                    continue;
                };
                let Some(target) = parse_authority(&address) else { continue };
                (target, payload.len(), buffer.put_record(payload))
            };
            if stored.is_ok() {
                return Ok(Some((target, len)));
            }
        }
        Ok(None)
    }
}

/// Shared Hysteria2 UDP wire format and MTU handling for both directions.
pub(crate) fn send_hysteria2_datagram(
    connection: &quinn::Connection,
    session: u32,
    packet_id: &mut u16,
    udp_mtu: usize,
    target: &Target,
    payload: &[u8],
    mut submitted: impl FnMut(),
) -> io::Result<()> {
    if payload.len() > HYSTERIA2_MAX_UDP {
        return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "hysteria2: UDP payload of {} bytes exceeds the session maximum of {HYSTERIA2_MAX_UDP} bytes",
                    payload.len()
                ),
            ));
    }
    let address = target.authority();
    let header = hysteria2_header_size(&address);
    // The configured `udp-mtu` bounds the message; the QUIC path MTU can be
    // smaller, so the effective limit is the smaller of the two.
    let path_limit = connection.max_datagram_size().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "hysteria2: QUIC peer disabled datagrams",
        )
    })?;
    let limit = udp_mtu.min(path_limit);
    if limit <= header {
        return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "hysteria2: udp-mtu {limit} cannot carry the {header}-byte header of a {address} datagram"
                ),
            ));
    }
    let chunk = limit - header;
    *packet_id = packet_id.wrapping_add(1);
    let packet_id = *packet_id;
    let total = payload.len().div_ceil(chunk);
    if total > 255 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "hysteria2: a datagram needs more than 255 fragments",
        ));
    }
    let mut send_fragment = |fragment_id: u8, payload: &[u8]| {
        let fragment_total = total.max(1) as u8;
        let mut message = Vec::with_capacity(8 + address.len() + 3 + payload.len());
        message.extend_from_slice(&session.to_be_bytes());
        message.extend_from_slice(&packet_id.to_be_bytes());
        message.push(fragment_id);
        message.push(fragment_total);
        super::h3::encode_varint(address.len() as u64, &mut message);
        message.extend_from_slice(address.as_bytes());
        message.extend_from_slice(payload);
        connection
            .send_datagram(bytes::Bytes::from(message))
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::Other,
                    format!("hysteria2: send UDP datagram: {error}"),
                )
            })?;
        submitted();
        Ok(())
    };
    if total <= 1 {
        send_fragment(0, payload)
    } else {
        for (index, part) in payload.chunks(chunk).enumerate() {
            send_fragment(index as u8, part)?;
        }
        Ok(())
    }
}

/// One decoded Hysteria2 UDP datagram.
pub(crate) struct Hysteria2Message<'a> {
    pub(crate) session: u32,
    pub(crate) packet: u16,
    pub(crate) fragment: u8,
    pub(crate) total: u8,
    pub(crate) address: &'a str,
    pub(crate) data: &'a [u8],
}

/// Header bytes before the payload: session, packet, two fragment bytes and
/// the varint-prefixed address.
fn hysteria2_header_size(address: &str) -> usize {
    8 + hysteria2_varint_len(address.len() as u64) + address.len()
}

fn hysteria2_varint_len(value: u64) -> usize {
    match value {
        0..=63 => 1,
        64..=16383 => 2,
        16384..=1_073_741_823 => 4,
        _ => 8,
    }
}

pub(crate) fn decode_hysteria2_datagram(bytes: &[u8]) -> Option<Hysteria2Message<'_>> {
    if bytes.len() < 8 {
        return None;
    }
    let session = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let packet = u16::from_be_bytes([bytes[4], bytes[5]]);
    let fragment = bytes[6];
    let total = bytes[7];
    let (length, prefix) = read_quic_varint(bytes, 8)?;
    let start = 8 + prefix;
    let end = start.checked_add(usize::try_from(length).ok()?)?;
    if end > bytes.len() {
        return None;
    }
    let address = std::str::from_utf8(&bytes[start..end]).ok()?;
    Some(Hysteria2Message {
        session,
        packet,
        fragment,
        total,
        address,
        data: &bytes[end..],
    })
}

/// Read one QUIC varint (RFC 9000 §16) at `offset`.
fn read_quic_varint(bytes: &[u8], offset: usize) -> Option<(u64, usize)> {
    let first = *bytes.get(offset)?;
    let (length, mask) = match first >> 6 {
        0 => (1, 0x3f),
        1 => (2, 0x3f),
        2 => (4, 0x3f),
        _ => (8, 0x3f),
    };
    let slice = bytes.get(offset..offset + length)?;
    let mut value = u64::from(slice[0] & mask);
    for byte in &slice[1..] {
        value = (value << 8) | u64::from(*byte);
    }
    Some((value, length))
}

/// `host:port` / `[v6]:port` as the Hysteria2 address field carries it.
fn parse_authority(authority: &str) -> Option<Target> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, port) = rest.split_once("]:")?;
        return Some(Target {
            host: host.to_string(),
            port: port.parse().ok()?,
        });
    }
    let (host, port) = authority.rsplit_once(':')?;
    if host.is_empty() {
        return None;
    }
    Some(Target {
        host: host.to_string(),
        port: port.parse().ok()?,
    })
}

/// Reassembly buffers for fragmented datagrams, bounded so a peer cannot grow
/// memory without limit.
type Hysteria2Fragments = Hysteria2Reassembly<u16, MAX_DATAGRAM>;
pub(crate) type Hysteria2ListenerFragments = Hysteria2Reassembly<(u32, u16), HYSTERIA2_MAX_UDP>;

pub(crate) struct Hysteria2Reassembly<K: std::hash::Hash + Eq, const LIMIT: usize> {
    pending: lru::LruCache<K, Hysteria2Pending>,
}

impl<K: std::hash::Hash + Eq + Copy, const LIMIT: usize> Default for Hysteria2Reassembly<K, LIMIT> {
    fn default() -> Self {
        Self {
            pending: lru::LruCache::sparse(std::num::NonZeroUsize::new(Self::MAX_PENDING).unwrap()),
        }
    }
}

struct Hysteria2Pending {
    address: String,
    parts: Vec<Option<Vec<u8>>>,
    received: u8,
    size: usize,
    last_seen: std::time::Instant,
}

impl Hysteria2Pending {
    fn new(total: u8, now: std::time::Instant) -> Self {
        Self {
            address: String::new(),
            parts: vec![None; usize::from(total)],
            received: 0,
            size: 0,
            last_seen: now,
        }
    }
}

impl<K: std::hash::Hash + Eq + Copy, const LIMIT: usize> Hysteria2Reassembly<K, LIMIT> {
    const MAX_PENDING: usize = 64;
    const MAX_AGE: Duration = Duration::from_secs(10);

    pub(crate) fn feed(
        &mut self,
        packet: K,
        fragment: u8,
        total: u8,
        address: &str,
        data: &[u8],
    ) -> Option<(String, Vec<u8>)> {
        self.feed_at(std::time::Instant::now(), packet, fragment, total, address, data)
    }

    fn feed_at(
        &mut self,
        now: std::time::Instant,
        packet: K,
        fragment: u8,
        total: u8,
        address: &str,
        data: &[u8],
    ) -> Option<(String, Vec<u8>)> {
        if total <= 1 {
            return (data.len() <= LIMIT).then(|| (address.to_owned(), data.to_vec()));
        }
        if fragment >= total {
            return None;
        }
        self.expire(now);
        let entry = self.pending.get_or_insert_mut(packet, || Hysteria2Pending::new(total, now));
        if entry.parts.len() != usize::from(total) {
            *entry = Hysteria2Pending::new(total, now);
        }
        entry.last_seen = now;
        let slot = &mut entry.parts[usize::from(fragment)];
        if slot.is_some() {
            return None;
        }
        // Bound the complete reply before copying any more fragments.
        if data.len() > LIMIT - entry.size {
            self.pending.pop(&packet);
            return None;
        }
        // The source belongs to fragment zero, which may arrive last.
        if fragment == 0 {
            entry.address.push_str(address);
        }
        *slot = Some(data.to_vec());
        entry.size += data.len();
        entry.received += 1;
        if entry.received != total {
            return None;
        }
        let entry = self.pending.pop(&packet)?;
        let mut payload = Vec::with_capacity(entry.size);
        for part in entry.parts {
            payload.extend_from_slice(&part?);
        }
        Some((entry.address, payload))
    }

    fn expire(&mut self, now: std::time::Instant) {
        // Access refreshes both the timestamp and LRU position. Only the
        // oldest consecutive entries can have expired.
        while self.pending.peek_lru().is_some_and(|(_, entry)| {
            now.saturating_duration_since(entry.last_seen) >= Self::MAX_AGE
        }) {
            self.pending.pop_lru();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn udp_turns_follow_the_last_ready_direction_even_across_cancelled_waits() {
        use std::future::{pending, ready};
        use DatagramEvent::{Reply, Upload};

        let mut turns = DatagramTurns::default();
        for _ in 0..4 {
            assert!(matches!(turns.next(ready(1), ready(2)).await, Upload(1)));
            cancel_pending(turns.next(pending::<()>(), pending::<()>())).await;
            assert!(matches!(turns.next(ready(1), ready(2)).await, Reply(2)));
        }
        for _ in 0..4 {
            assert!(matches!(turns.next(pending::<()>(), ready(3)).await, Reply(3)));
        }
        assert!(matches!(turns.next(ready(4), ready(5)).await, Upload(4)));
        for _ in 0..4 {
            assert!(matches!(turns.next(ready(6), pending::<()>()).await, Upload(6)));
        }
        assert!(matches!(turns.next(ready(7), ready(8)).await, Reply(8)));
    }

    #[test]
    fn packet_address_resolution_keeps_the_first_ipv6_fallback() {
        let v6 = "[2001:db8::1]:53".parse().unwrap();
        let next_v6 = "[2001:db8::2]:53".parse().unwrap();
        let v4 = "192.0.2.4:53".parse().unwrap();
        assert_eq!(prefer_ipv4([v6, next_v6].into_iter()).unwrap(), v6);
        assert_eq!(prefer_ipv4([v6, v4, next_v6].into_iter()).unwrap(), v4);
        assert_eq!(prefer_ipv4(std::iter::empty()).unwrap_err().kind(), io::ErrorKind::NotFound);
    }

    async fn cancel_pending(future: impl Future) {
        let mut read = std::pin::pin!(future);
        poll_fn(|cx| {
            assert!(read.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        }).await;
    }

    #[tokio::test]
    async fn packet_addr_reassembles_a_cancelled_read_into_a_payload_sized_buffer() {
        let wire = b"\0\x0a\x01\x7f\0\0\x01\0\x35abc";
        for split in 1..wire.len() {
            let (stream, mut peer) = tokio::io::duplex(128);
            let mut udp = VlessUdp::from_stream(Box::new(stream), VlessUdpMode::PacketAddr);
            peer.write_all(&wire[..split]).await.unwrap();
            let mut out = [0; 3];
            cancel_pending(udp.recv(&mut out)).await;
            peer.write_all(&wire[split..]).await.unwrap();
            peer.shutdown().await.unwrap();
            let from = Target { host: "127.0.0.1".into(), port: 53 };
            assert_eq!(udp.recv(&mut out).await.unwrap(), Some((from, 3)), "split {split}");
            assert_eq!(&out, b"abc");
            assert!(udp.recv(&mut out).await.unwrap().is_none());
        }
    }

    #[tokio::test]
    async fn addressed_uot_resumes_partial_reads_and_maintains_frame_boundaries() {
        let wire = b"\x02\x09echo.test\0\x35\0\x03abc";
        for split in 1..wire.len() {
            let (stream, mut peer) = tokio::io::duplex(128);
            let (mut reader, _) = split_addressed_uot(stream);
            peer.write_all(&wire[..split]).await.unwrap();
            cancel_pending(reader.recv(&mut [0; 3])).await;
            peer.write_all(&wire[split..]).await.unwrap();
            peer.write_all(wire).await.unwrap();
            peer.shutdown().await.unwrap();
            let mut out = [0; 3];
            for _ in 0..2 {
                let from = Target { host: "echo.test".into(), port: 53 };
                assert_eq!(reader.recv(&mut out).await.unwrap(), Some((from, 3)), "split {split}");
                assert_eq!(&out, b"abc");
                out.fill(0);
            }
            assert!(reader.recv(&mut out).await.unwrap().is_none());
        }
    }

    fn trojan_stream(stream: tokio::io::DuplexStream) -> TrojanUdp {
        TrojanUdp { stream: Box::new(stream), read_buf: BytesMut::new(), frame: Vec::new() }
    }

    #[tokio::test]
    async fn trojan_rejects_invalid_delimiters_and_incomplete_frames() {
        let wire = b"\x01\x7f\0\0\x01\0\x35\0\x03\r\nabc";
        for (input, kind) in [
            (&wire[..wire.len() - 1], io::ErrorKind::UnexpectedEof),
            (&b"\x01\x7f\0\0\x01\0\x35\0\x03\r abc"[..], io::ErrorKind::InvalidData),
            (&[0xff], io::ErrorKind::InvalidData),
        ] {
            let (stream, mut peer) = tokio::io::duplex(128);
            let mut udp = trojan_stream(stream);
            peer.write_all(input).await.unwrap();
            peer.shutdown().await.unwrap();
            let mut out = [0; 3];
            assert_eq!(udp.recv(&mut out).await.unwrap_err().kind(), kind);
            assert_eq!(out, [0; 3]);
        }
    }

    #[tokio::test]
    async fn trojan_small_buffer_drops_only_one_frame_without_partial_output() {
        let wire = b"\x01\x7f\0\0\x01\0\x35\0\x03\r\nabc";
        let (stream, mut peer) = tokio::io::duplex(128);
        let mut udp = trojan_stream(stream);
        peer.write_all(wire).await.unwrap();
        peer.write_all(wire).await.unwrap();
        peer.shutdown().await.unwrap();
        let mut out = [0; 3];
        assert_eq!(udp.recv(&mut out[..2]).await.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(out, [0; 3]);
        let from = Target { host: "127.0.0.1".into(), port: 53 };
        assert_eq!(udp.recv(&mut out).await.unwrap(), Some((from, 3)));
        assert_eq!(&out, b"abc");
    }

    #[tokio::test]
    async fn stream_writers_reject_oversized_payloads_and_hostnames_before_writing() {
        let (stream, mut peer) = tokio::io::duplex(131072);
        let mut udp = trojan_stream(stream);
        let valid = Target { host: "echo.test".into(), port: 53 };
        let long = Target { host: "a".repeat(256), port: 53 };
        let too_much = vec![0; MAX_DATAGRAM + 1];
        assert_eq!(udp.send(&valid, &too_much).await.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(udp.send(&long, b"x").await.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        let (_, mut writer) = split_addressed_uot(udp.stream);
        assert_eq!(writer.send(&long, b"x").await.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        drop(writer);
        assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn xudp_preserves_partial_reads_and_the_original_destination() {
        use std::task::Poll;
        let (stream, mut peer) = tokio::io::duplex(512);
        let mut udp = VlessUdp::from_stream(Box::new(stream), VlessUdpMode::Xudp);
        let first = Target { host: "first.test".into(), port: 53 };
        let second = Target { host: "2001:db8::2".into(), port: 443 };
        udp.send(&first, b"one").await.unwrap();
        udp.send(&second, b"two").await.unwrap();
        let mut reply = Vec::new();
        xudp::encode(&mut reply, false, &second, b"two").unwrap();
        peer.write_all(&reply[..5]).await.unwrap();
        let mut out = [0; 16];
        // The caller can select another branch after receiving part of a
        // header. A subsequent receive must continue at the same byte.
        poll_fn(|cx| {
            assert!(std::pin::pin!(udp.recv(&mut out)).poll(cx).is_pending());
            Poll::Ready(())
        }).await;
        peer.write_all(&reply[5..]).await.unwrap();
        peer.write_all(&[0, 4, 0, 1, 2, 1, 0, 3, b'o', b'n', b'e']).await.unwrap();
        peer.shutdown().await.unwrap();
        assert_eq!(udp.recv(&mut out).await.unwrap(), Some((second, 3)));
        assert_eq!(&out[..3], b"two");
        assert_eq!(udp.recv(&mut out).await.unwrap(), Some((first, 3)));
        assert_eq!(&out[..3], b"one");
        assert_eq!(udp.recv(&mut out).await.unwrap(), None);
    }

    #[tokio::test]
    async fn stream_scratch_grows_with_the_datagram_and_accepts_the_full_u16_range() {
        let (stream, mut peer) = tokio::io::duplex(1024);
        let (read, _) = split_addressed_uot(Box::new(stream) as BoxStream);
        let mut reader = StreamReader::Bound(UotReader::SsUot(read));
        let mut scratch = Vec::new();
        for (host, port, len) in [("127.0.0.1", 53, 0), ("::1", 853, 128), ("echo.test", 443, u16::MAX)] {
            let from = Target { host: host.into(), port };
            let data = vec![0xa5; usize::from(len)];
            let mut address = Vec::new();
            push_uot_address(&mut address, &from);
            let send = async {
                peer.write_all(&address).await.unwrap();
                peer.write_u16(len).await.unwrap();
                peer.write_all(&data).await.unwrap();
            };
            let (_, result) = tokio::join!(send, reader.recv(&mut scratch));
            assert_eq!(result.unwrap().unwrap(), (from, usize::from(len)));
            assert_eq!(&scratch[..usize::from(len)], data);
            if len < 1024 { assert!(scratch.capacity() < 1024); }
        }
    }

    #[tokio::test]
    async fn a_stream_relay_read_can_release_its_buffer_while_pending() {
        use std::future::{poll_fn, Future};
        use std::pin::pin;
        use std::task::{ready, Poll};

        let (stream, mut peer) = tokio::io::duplex(1024);
        let (read, write) = split_addressed_uot(Box::new(stream) as BoxStream);
        let relay = StreamRelay::from_halves(
            StreamReader::Bound(UotReader::SsUot(read)),
            StreamWriter::Bound(UotWriter::SsUot(write)),
        );
        let server = Target { host: "127.0.0.1".into(), port: 8388 };
        let mut transport = PacketTransport(PacketSocket::Via {
            relay: Box::new(PacketRelay::Stream(relay)),
            target: server.clone(),
            server_addrs: vec![addr("127.0.0.1", 8388)],
        });
        // The TUN lends a per-thread buffer for one poll and drops the read
        // when it is pending; the next poll must still receive the reply.
        assert!(transport.reads_whole_datagrams());
        let mut polls = 0;
        let receive = poll_fn(|cx| {
            polls += 1;
            let mut scratch = vec![0u8; MAX_DATAGRAM];
            let read = ready!(pin!(transport.recv(&mut scratch)).poll(cx));
            Poll::Ready(read.map(|read| scratch[..read].to_vec()))
        });
        let reply = async {
            tokio::task::yield_now().await;
            let mut frame = Vec::new();
            push_uot_address(&mut frame, &server);
            peer.write_all(&frame).await.unwrap();
            peer.write_u16(5).await.unwrap();
            peer.write_all(b"reply").await.unwrap();
        };
        let (received, ()) = tokio::join!(
            tokio::time::timeout(Duration::from_secs(5), receive),
            reply,
        );
        assert_eq!(received.expect("reply wakes the reader").unwrap(), b"reply");
        assert!(polls >= 2, "the first read was pending");
    }

    fn addr(host: &str, port: u16) -> SocketAddr {
        SocketAddr::new(host.parse().expect("ip"), port)
    }

    #[test]
    fn a_reply_is_accepted_from_any_resolved_address_only() {
        // A multi-A server name resolves to several addresses; the hop reports
        // whichever one it dialled, so all of them are accepted.
        let resolved = vec![addr("127.0.0.1", 443), addr("::1", 443)];
        let from_v4 = Target {
            host: "127.0.0.1".into(),
            port: 443,
        };
        let from_v6 = Target {
            host: "::1".into(),
            port: 443,
        };
        assert!(target_matches(&from_v4, &resolved));
        assert!(target_matches(&from_v6, &resolved));
        // Another address on the same port, another port, and a name are all
        // dropped: an association never accepts an arbitrary sender.
        assert!(!target_matches(
            &Target {
                host: "203.0.113.9".into(),
                port: 443,
            },
            &resolved
        ));
        assert!(!target_matches(
            &Target {
                host: "127.0.0.1".into(),
                port: 444,
            },
            &resolved
        ));
        assert!(!target_matches(
            &Target {
                host: "example.org".into(),
                port: 443,
            },
            &resolved
        ));
    }

    #[test]
    fn resolve_all_keeps_a_literal_address_as_a_single_entry() {
        let target = Target {
            host: "127.0.0.1".into(),
            port: 53,
        };
        let addrs = futures_block_on(resolve_all(&target)).expect("literal resolves");
        assert_eq!(addrs, vec![addr("127.0.0.1", 53)]);
    }

    #[test]
    fn sudoku_uot_frame_round_trips_over_a_stream() {
        // Pinned `uot.go`: `u16 address length | u16 payload length | address
        // | payload`; the client writes and reads the same frame layout.
        let (a, b) = tokio::io::duplex(4096);
        let mut client = SudokuUdp {
            stream: Box::new(a),
            read_buf: BytesMut::new(),
        };
        let mut server = SudokuUdp {
            stream: Box::new(b),
            read_buf: BytesMut::new(),
        };
        let target = Target {
            host: "example.org".into(),
            port: 5353,
        };
        futures_block_on(async {
            client.send(&target, b"query").await.expect("send");
            let mut buffer = [0u8; 64];
            let (from, read) = server.recv(&mut buffer).await.expect("recv").expect("frame");
            assert_eq!(from, target);
            assert_eq!(&buffer[..read], b"query");
        });
    }

    #[test]
    fn resolve_all_applies_the_scoped_ip_version_to_a_literal() {
        // `ip-version` is a BasicOption filter, not only a resolver hint: the
        // pinned dialer refuses an address of the other family.
        let target = Target {
            host: "::1".into(),
            port: 53,
        };
        let options = crate::proxies::DialerOptions {
            ip_version: crate::proxies::IpVersion::V4Only,
            ..Default::default()
        };
        let result = futures_block_on(super::super::with_dialer(options, resolve_all(&target)));
        assert!(result.is_err(), "ipv4 must reject an IPv6 literal");
        let options = crate::proxies::DialerOptions {
            ip_version: crate::proxies::IpVersion::V6Only,
            ..Default::default()
        };
        let result = futures_block_on(super::super::with_dialer(options, resolve_all(&target)));
        assert_eq!(result.expect("ipv6 accepts ::1"), vec![addr("::1", 53)]);
    }

    #[test]
    fn hysteria2_datagram_layout_matches_the_pinned_udpmessage() {
        // session 0x01020304, packet 0x0506, fragment 1/3, "1.2.3.4:53", "hi":
        // the pinned `UDPMessage.Serialize` writes 4+2+1+1 big-endian bytes, a
        // QUIC varint address length and the address text.
        let address = "1.2.3.4:53";
        let header = hysteria2_header_size(address);
        assert_eq!(header, 8 + 1 + address.len());
        let mut message = Vec::new();
        message.extend_from_slice(&0x0102_0304u32.to_be_bytes());
        message.extend_from_slice(&0x0506u16.to_be_bytes());
        message.push(1);
        message.push(3);
        super::super::h3::encode_varint(address.len() as u64, &mut message);
        message.extend_from_slice(address.as_bytes());
        message.extend_from_slice(b"hi");
        let decoded = decode_hysteria2_datagram(&message).expect("decode");
        assert_eq!(decoded.session, 0x0102_0304);
        assert_eq!(decoded.packet, 0x0506);
        assert_eq!(decoded.fragment, 1);
        assert_eq!(decoded.total, 3);
        assert_eq!(decoded.address, address);
        assert_eq!(decoded.data, b"hi");
    }

    #[test]
    fn hysteria2_fragments_reassemble_by_packet_id() {
        let mut fragments = Hysteria2Fragments::default();
        // Out of order: fragment 1 arrives before fragment 0.
        assert!(fragments
            .feed(7, 1, 2, "1.2.3.4:53", b"world")
            .is_none());
        let (address, payload) = fragments
            .feed(7, 0, 2, "1.2.3.4:53", b"hello ")
            .expect("complete");
        assert_eq!(address, "1.2.3.4:53");
        assert_eq!(payload, b"hello world");
        // A duplicate after completion cannot replay the previous payload.
        assert!(fragments
            .feed(7, 0, 2, "1.2.3.4:53", b"hello ")
            .is_none());
    }

    #[test]
    fn hysteria2_out_of_order_replies_use_the_address_of_fragment_zero() {
        let mut fragments = Hysteria2Fragments::default();
        assert!(fragments.feed(42, 1, 2, "", b"b").is_none());
        let (address, data) = fragments.feed(42, 0, 2, "192.0.2.7:53", b"a").unwrap();
        assert_eq!(address, "192.0.2.7:53");
        assert_eq!(data, b"ab");
    }

    #[test]
    fn hysteria2_reassembly_evicts_the_least_recently_used_partial_message() {
        let mut fragments = Hysteria2Fragments::default();
        let max = Hysteria2Fragments::MAX_PENDING as u16;
        let mut feed = |id, index| fragments.feed(id, index, 3, "127.0.0.1:53", &[index]);
        for id in 0..max {
            assert!(feed(id, 0).is_none());
        }
        assert!(feed(0, 1).is_none());
        assert!(feed(max, 0).is_none());
        assert_eq!(feed(0, 2).unwrap().1, [0, 1, 2]);
        assert!(feed(1, 1).is_none());
        assert!(feed(1, 2).is_none(), "older partial packet should have been evicted");
    }

    #[test]
    fn hysteria2_reassembly_drops_oversize_packets_and_releases_the_slot() {
        let mut fragments = Hysteria2Fragments::default();
        let address = "192.0.2.4:443";
        assert!(fragments.feed(1, 0, 3, address, &vec![0; MAX_DATAGRAM]).is_none());
        assert!(fragments.feed(1, 1, 3, address, &[1]).is_none());
        assert!(fragments.pending.is_empty(), "an incomplete packet cannot shrink back into the UDP limit");
        assert!(fragments.feed(1, 0, 2, address, &vec![2; MAX_DATAGRAM - 1]).is_none());
        let (_, data) = fragments.feed(1, 1, 2, address, &[3]).unwrap();
        assert_eq!(data.len(), MAX_DATAGRAM);
        assert_eq!(data.last(), Some(&3));
    }

    #[test]
    fn hysteria_reassembly_rejects_packets_larger_than_one_datagram() {
        let mut fragments = HysteriaDefragger::default();
        let packet = |index, data| HysteriaMessage {
            host: "127.0.0.1", port: 53, msg_id: 1, fragment: index, total: 2, data,
        };
        let start = vec![0; MAX_DATAGRAM];
        assert!(fragments.feed(packet(0, &start)).is_none());
        assert!(fragments.feed(packet(1, b"x")).is_none());
        assert!(fragments.frags.is_empty());
    }

    #[test]
    fn hysteria2_authority_round_trips_ipv4_and_ipv6() {
        let v4 = parse_authority("1.2.3.4:53").expect("v4");
        assert_eq!(v4.host, "1.2.3.4");
        assert_eq!(v4.port, 53);
        let v6 = Target {
            host: "::1".into(),
            port: 5353,
        };
        let parsed = parse_authority(&v6.authority()).expect("v6");
        assert_eq!(parsed, v6);
        let name = parse_authority("example.org:443").expect("name");
        assert_eq!(name.host, "example.org");
        assert_eq!(name.port, 443);
        assert!(parse_authority("no-port").is_none());
    }

    #[test]
    fn hysteria2_fragments_expire_incomplete_messages_like_the_pinned_lru() {
        let mut fragments = Hysteria2Fragments::default();
        let start = std::time::Instant::now();
        assert!(fragments
            .feed_at(start, 9, 0, 2, "1.2.3.4:53", b"hello ")
            .is_none());
        // A fragment within the 10 s age completes the message.
        let (_, payload) = fragments
            .feed_at(
                start + std::time::Duration::from_secs(9),
                9,
                1,
                2,
                "1.2.3.4:53",
                b"world",
            )
            .expect("completes inside the age");
        assert_eq!(payload, b"hello world");
        // An abandoned message is dropped after 10 s: the late fragment must
        // start a new message instead of completing the old one.
        assert!(fragments
            .feed_at(start, 10, 0, 2, "1.2.3.4:53", b"first")
            .is_none());
        fragments.expire(start + Hysteria2Fragments::MAX_AGE + std::time::Duration::from_secs(1));
        assert!(fragments.pending.is_empty(), "the expired entry was reaped");
        assert!(fragments
            .feed_at(
                start + Hysteria2Fragments::MAX_AGE + std::time::Duration::from_secs(1),
                10,
                1,
                2,
                "1.2.3.4:53",
                b"second",
            )
            .is_none());
        assert_eq!(
            fragments.pending.get(&10).map(|pending| pending.received),
            Some(1),
            "the stale fragment did not complete the expired message"
        );
    }

    #[test]
    fn quic_tcp_exits_require_a_packet_capable_dialer() {
        for options in [
            "type: hysteria, up: 50 Mbps, down: 50 Mbps, auth-str: p",
            "type: hysteria2, password: p",
            "type: tuic, uuid: 9d0cb9d0-964f-4ef6-897d-6c6b3ccf9e68, password: p",
            "type: shadowquic, username: u, password: p",
        ] {
            let yaml = format!(
                "proxies:\n  - {{name: q, {options}, server: 127.0.0.1, port: 443, dialer-proxy: hop}}\n  - {{name: hop, type: http, server: 127.0.0.1, port: 2}}\n"
            );
            let yaml: serde_yaml::Value = serde_yaml::from_str(&yaml).expect("yaml");
            let proxies = crate::proxies::parse_proxies(&yaml["proxies"]).expect("chain loads");
            let chain: Vec<_> = proxies.iter().collect();
            let target = Target { host: "example.org".into(), port: 443 };
            let error = match futures_block_on(crate::outbound::dial_chain(
                &chain,
                &target,
                Duration::from_secs(1),
                &ClientTls::new(&[]),
            )) {
                Ok(_) => panic!("QUIC cannot use a TCP-only HTTP hop"),
                Err(error) => error,
            };
            let DialError::Chain(message) = error else { panic!("{error:?}") };
            assert_eq!(message, "UDP through hop(http): the hop cannot relay UDP");
        }
    }

    #[test]
    fn hysteria_udp_fragments_reassemble_by_message_id() {
        let encode = |msg_id: u16, fragment: u8, total: u8, data: &[u8]| {
            let mut message = Vec::new();
            message.extend_from_slice(&7u32.to_be_bytes());
            message.extend_from_slice(&9u16.to_be_bytes());
            message.extend_from_slice(b"127.0.0.1");
            message.extend_from_slice(&53u16.to_be_bytes());
            message.extend_from_slice(&msg_id.to_be_bytes());
            message.push(fragment);
            message.push(total);
            message.extend_from_slice(&(data.len() as u16).to_be_bytes());
            message.extend_from_slice(data);
            message
        };
        let mut defragger = HysteriaDefragger::default();
        let second_frame = encode(9, 1, 2, b"world");
        let second = decode_hysteria_message(&second_frame).expect("decode");
        assert!(defragger.feed(second).is_none(), "the first half is missing");
        let first_frame = encode(9, 0, 2, b"hello ");
        let first = decode_hysteria_message(&first_frame).expect("decode");
        let (target, payload) = defragger.feed(first).expect("both halves now");
        assert_eq!(target.host, "127.0.0.1");
        assert_eq!(target.port, 53);
        assert_eq!(payload.as_ref(), b"hello world");
        // A new message id discards an incomplete one instead of joining it.
        let stale_frame = encode(10, 1, 2, b"b");
        let stale = decode_hysteria_message(&stale_frame).expect("decode");
        assert!(defragger.feed(stale).is_none());
        let fresh_frame = encode(11, 0, 2, b"a");
        let fresh = decode_hysteria_message(&fresh_frame).expect("decode");
        assert!(defragger.feed(fresh).is_none());
        let other_half_frame = encode(11, 1, 2, b"c");
        let other_half = decode_hysteria_message(&other_half_frame).expect("decode");
        let (_, payload) = defragger.feed(other_half).expect("fresh message completes");
        assert_eq!(payload.as_ref(), b"ac");
    }

    /// A tiny block_on so the unit tests do not need a tokio test runtime.
    fn futures_block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(future)
    }
}
