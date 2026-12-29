//! Receive side of a mixed UDP association. Each active transport owns its
//! partial read state and reply buffer. An unused protocol costs one pointer.

use std::borrow::Cow;
use std::future::{poll_fn, Future};
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::task::Poll;

use tokio::task::JoinSet;

use super::{poll_udp_packet, DirectUdpSocket, UdpSlot, UdpStreams};
use crate::outbound::{self, udp, Target};
use crate::proxies::Proxy;

pub(super) struct Relay<T> {
    pub proxy: Arc<Proxy>,
    pub transport: T,
    buffer: Vec<u8>,
}

impl<T> Relay<T> {
    pub fn new(proxy: &Arc<Proxy>, transport: T) -> Box<Self> {
        Box::new(Self {
            proxy: proxy.clone(),
            transport,
            buffer: Vec::new(),
        })
    }
}

type Slot<T> = Option<Box<Relay<T>>>;
type DnsAnswer = (Target, Option<Vec<u8>>);

#[derive(Default)]
pub(super) struct Relays {
    // One DIRECT socket per address family and binding policy. Only remote
    // traffic may bind an outbound interface.
    pub direct: [Option<Box<DirectUdpSocket>>; 4],
    next_direct: usize,
    direct_buf: Vec<u8>,
    pub dns_queries: Option<JoinSet<DnsAnswer>>,
    proxies: Option<Box<ProxyRelays>>,
}

#[derive(Default)]
pub(super) struct ProxyRelays {
    pub streams: Option<Box<UdpStreams>>,
    pub socks5: Slot<outbound::socks5::Socks5Udp>,
    pub ss: Slot<outbound::udp::SsUdp>,
    pub ssr: Slot<outbound::udp::SsrUdp>,
    pub vless: Slot<outbound::udp::StreamRelay>,
    pub vmess: Slot<outbound::udp::VmessUdp>,
    pub trojan: Slot<outbound::udp::TrojanUdp>,
    pub gost: Slot<outbound::gost_relay::GostRelayUdp>,
    pub snell: Slot<outbound::snell_v6::SnellUdp>,
    pub sudoku: Slot<outbound::udp::SudokuUdp>,
    pub trusttunnel: Slot<outbound::trusttunnel::TrustTunnelUdp>,
    pub masque: Slot<outbound::masque::MasqueUdpAssociation>,
    pub shadowquic: Slot<outbound::shadowquic::ShadowQuicUdp>,
    pub hysteria: Slot<outbound::udp::HysteriaUdp>,
    pub hysteria2: Slot<outbound::udp::Hysteria2Udp>,
    pub tailscale: Slot<outbound::tailscale::TailscaleUdp>,
    pub tuic: Slot<outbound::tuic::TuicUdp>,
    pub l3: Slot<outbound::l3::L3UdpSocket>,
}

pub(super) enum Reply<'a> {
    Packet {
        slot: Option<UdpSlot>,
        from: Cow<'a, Target>,
        payload: Cow<'a, [u8]>,
        verified: bool,
    },
    UotClosed(udp::UotKey),
    Closed(UdpSlot),
    Error(UdpSlot, io::Error),
    Ignored,
}

impl<'a> Reply<'a> {
    fn owned(slot: Option<UdpSlot>, from: Target, payload: Vec<u8>) -> Self {
        Self::Packet {
            slot,
            from: Cow::Owned(from),
            payload: Cow::Owned(payload),
            verified: true,
        }
    }

    fn buffered(
        slot: UdpSlot,
        result: io::Result<Option<(Target, usize)>>,
        buffer: &'a [u8],
    ) -> Self {
        match result {
            Ok(Some((from, size))) => Self::Packet {
                slot: Some(slot),
                from: Cow::Owned(from),
                payload: Cow::Borrowed(&buffer[..size]),
                verified: true,
            },
            // These adapters skip a single invalid packet. A stream EOF is
            // reported separately; keep receiving after a malformed frame.
            Ok(None)
                if matches!(
                    slot,
                    UdpSlot::Socks5 | UdpSlot::Ss | UdpSlot::Ssr | UdpSlot::Snell
                ) =>
            {
                Self::Ignored
            }
            Ok(None) => Self::Closed(slot),
            Err(error) => Self::Error(slot, error),
        }
    }
}

fn target(address: SocketAddr) -> Target {
    Target {
        host: address.ip().to_string(),
        port: address.port(),
    }
}

impl Relays {
    pub fn proxies_mut(&mut self) -> &mut ProxyRelays {
        self.proxies.get_or_insert_with(Default::default)
    }

    pub fn retire(&mut self, slot: UdpSlot) {
        if let UdpSlot::Direct(index) = slot {
            self.direct[index] = None;
            if self.direct.iter().all(Option::is_none) {
                self.direct_buf = Vec::new();
            }
        } else if let Some(proxies) = &mut self.proxies {
            proxies.retire(slot);
        }
    }

    pub async fn recv(&mut self) -> Reply<'_> {
        // A DIRECT-only association has no proxy readers or futures to poll.
        // An empty receive side stays pending until the caller gets an upload.
        let dns_active = self
            .dns_queries
            .as_ref()
            .is_some_and(|queries| !queries.is_empty());
        let direct_active = self.direct.iter().any(Option::is_some);
        let direct = recv_direct(
            &mut self.direct,
            &mut self.next_direct,
            &mut self.direct_buf,
        );
        if !dns_active && self.proxies.is_none() {
            return direct.await;
        }
        if !dns_active && !direct_active {
            return self
                .proxies
                .as_mut()
                .expect("only proxy readers")
                .recv()
                .await;
        }
        tokio::select! {
            reply = direct, if direct_active => reply,
            reply = async { self.proxies.as_mut().unwrap().recv().await }, if self.proxies.is_some() => reply,
            answer = async { self.dns_queries.as_mut().unwrap().join_next().await }, if dns_active => {
                match answer {
                    Some(Ok((from, Some(payload)))) => Reply::owned(None, from, payload),
                    _ => Reply::Ignored,
                }
            }
        }
    }
}

async fn recv_direct<'a>(
    sockets: &mut [Option<Box<DirectUdpSocket>>; 4],
    next: &mut usize,
    buffer: &'a mut Vec<u8>,
) -> Reply<'a> {
    let (index, result) = poll_fn(|cx| {
        for offset in 0..sockets.len() {
            let index = (*next + offset) % sockets.len();
            let Some(route) = &sockets[index] else {
                continue;
            };
            if let Poll::Ready(received) = poll_udp_packet(&route.socket, buffer, cx) {
                *next = (index + 1) % sockets.len();
                return Poll::Ready((index, received));
            }
        }
        Poll::Pending
    })
    .await;
    let slot = UdpSlot::Direct(index);
    match result {
        Ok(from) => Reply::Packet {
            slot: Some(slot),
            from: Cow::Owned(target(from)),
            payload: Cow::Borrowed(buffer),
            verified: sockets[index]
                .as_mut()
                .is_some_and(|route| route.knows(from)),
        },
        Err(error) => Reply::Error(slot, error),
    }
}

impl ProxyRelays {
    fn retire(&mut self, slot: UdpSlot) {
        match slot {
            UdpSlot::Direct(_) => unreachable!("direct sockets are managed separately"),
            UdpSlot::Uot(id) => {
                if let Some(table) = &mut self.streams {
                    table.retire(id);
                }
            }
            UdpSlot::Socks5 => self.socks5 = None,
            UdpSlot::Ss => self.ss = None,
            UdpSlot::Ssr => self.ssr = None,
            UdpSlot::Vless => self.vless = None,
            UdpSlot::Vmess => self.vmess = None,
            UdpSlot::Trojan => self.trojan = None,
            UdpSlot::Gost => self.gost = None,
            UdpSlot::Snell => self.snell = None,
            UdpSlot::Sudoku => self.sudoku = None,
            UdpSlot::TrustTunnel => self.trusttunnel = None,
            UdpSlot::Masque => self.masque = None,
            UdpSlot::ShadowQuic => self.shadowquic = None,
            UdpSlot::Hysteria => self.hysteria = None,
            UdpSlot::Hysteria2 => self.hysteria2 = None,
            UdpSlot::Tailscale => self.tailscale = None,
            UdpSlot::Tuic => self.tuic = None,
            UdpSlot::L3 => self.l3 = None,
        }
    }

    pub async fn recv(&mut self) -> Reply<'_> {
        // Direct datagram readers store the waker on the socket. Keep only
        // completed data. A nested packet dialer can need its own buffer
        // across pending reads.
        macro_rules! datagram {
            ($name:ident, $kind:ident) => {
                async {
                    let relay = self.$name.as_mut().expect("active UDP relay");
                    let transport = &mut relay.transport;
                    let buffer = &mut relay.buffer;
                    let result = if transport.shares_read_scratch() {
                        poll_fn(|cx| {
                            udp::with_udp_read_buffer(|scratch| {
                                let packet = std::task::ready!(std::pin::pin!(
                                    transport.recv(scratch)
                                )
                                .poll(cx))?;
                                if let Some((_, len)) = packet {
                                    buffer.clear();
                                    buffer.extend_from_slice(&scratch[..len]);
                                }
                                Poll::Ready(Ok(packet))
                            })
                        })
                        .await
                    } else {
                        buffer.resize(udp::MAX_DATAGRAM, 0);
                        transport.recv(buffer).await
                    };
                    Reply::buffered(UdpSlot::$kind, result, buffer)
                }
            };
        }
        macro_rules! buffered {
            ($name:ident, $kind:ident, $read:ident) => {
                async {
                    let relay = self.$name.as_mut().expect("active UDP relay");
                    let result = relay.transport.$read(&mut relay.buffer).await;
                    Reply::buffered(UdpSlot::$kind, result, &relay.buffer)
                }
            };
        }

        // Compete only with other replies here. The caller alternates the
        // entire receive side with the client, regardless of how many
        // transports a single client has opened.
        tokio::select! {
            (slot, event) = async { self.streams.as_mut().unwrap().recv().await }, if self.streams.is_some() => {
                match event {
                    udp::UotEvent::Datagram { from, payload } => Reply::owned(Some(slot), from, payload),
                    udp::UotEvent::Closed { key, .. } => Reply::UotClosed(key),
                }
            }
            reply = datagram!(socks5, Socks5), if self.socks5.is_some() => reply,
            reply = datagram!(ss, Ss), if self.ss.is_some() => reply,
            reply = datagram!(ssr, Ssr), if self.ssr.is_some() => reply,
            reply = buffered!(vmess, Vmess, recv_vec), if self.vmess.is_some() => reply,
            reply = buffered!(trojan, Trojan, recv_vec), if self.trojan.is_some() => reply,
            reply = buffered!(snell, Snell, recv_vec), if self.snell.is_some() => reply,
            reply = buffered!(sudoku, Sudoku, recv_vec), if self.sudoku.is_some() => reply,
            reply = buffered!(trusttunnel, TrustTunnel, recv_vec), if self.trusttunnel.is_some() => reply,
            reply = buffered!(masque, Masque, recv_into), if self.masque.is_some() => reply,
            reply = buffered!(shadowquic, ShadowQuic, recv_into), if self.shadowquic.is_some() => reply,
            reply = buffered!(hysteria, Hysteria, recv_into), if self.hysteria.is_some() => reply,
            reply = buffered!(hysteria2, Hysteria2, recv_into), if self.hysteria2.is_some() => reply,
            reply = buffered!(tailscale, Tailscale, recv_into), if self.tailscale.is_some() => reply,
            reply = buffered!(tuic, Tuic, recv_into), if self.tuic.is_some() => reply,
            result = async { self.vless.as_mut().unwrap().transport.recv_owned().await }, if self.vless.is_some() => {
                match result {
                    Ok(Some((from, payload))) => Reply::owned(Some(UdpSlot::Vless), from, payload),
                    Ok(None) => Reply::Closed(UdpSlot::Vless),
                    Err(error) => Reply::Error(UdpSlot::Vless, error),
                }
            }
            result = async {
                let relay = self.gost.as_mut().unwrap();
                relay.transport.recv_vec(&mut relay.buffer).await
            }, if self.gost.is_some() => {
                let relay = self.gost.as_ref().unwrap();
                match result {
                    Ok(Some(len)) => Reply::Packet {
                        slot: Some(UdpSlot::Gost),
                        from: Cow::Borrowed(relay.transport.target()),
                        payload: Cow::Borrowed(&relay.buffer[..len]),
                        verified: true,
                    },
                    Ok(None) => Reply::Closed(UdpSlot::Gost),
                    Err(error) => Reply::Error(UdpSlot::Gost, error),
                }
            }
            result = async {
                let relay = self.l3.as_mut().unwrap();
                relay.transport.recv_into(&mut relay.buffer).await
            }, if self.l3.is_some() => {
                Reply::buffered(
                    UdpSlot::L3,
                    result.map(|(from, len)| Some((target(from), len))),
                    &self.l3.as_ref().unwrap().buffer,
                )
            }
            else => std::future::pending().await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_direct_relay_can_also_drain_dns_and_retire_all_readers() {
        let mut relays = Relays::default();
        let peer = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let local = socket.local_addr().unwrap();
        let remote = peer.local_addr().unwrap();
        relays.direct[1] = Some(Box::new(DirectUdpSocket {
            socket,
            proxy: None,
            peer: Some(remote),
            recent: None,
        }));
        let limit = std::time::Duration::from_secs(2);
        for mixed in [false, true] {
            if mixed {
                // Simulate a proxy that already closed and a pending DNS reply.
                relays.proxies_mut();
                relays
                    .dns_queries
                    .get_or_insert_with(JoinSet::new)
                    .spawn(async move { (target(remote), Some(b"dns".to_vec())) });
            }
            peer.send_to(b"direct", local).await.unwrap();
            let mut direct = 0;
            let mut dns = 0;
            for _ in 0..=usize::from(mixed) {
                let reply = tokio::time::timeout(limit, relays.recv()).await.unwrap();
                match reply {
                    Reply::Packet {
                        slot: Some(UdpSlot::Direct(1)),
                        from,
                        payload,
                        verified: true,
                    } => {
                        assert_eq!(from.as_ref(), &target(remote));
                        assert_eq!(payload.as_ref(), b"direct");
                        direct += 1;
                    }
                    Reply::Packet {
                        slot: None,
                        payload,
                        ..
                    } => {
                        assert_eq!(payload.as_ref(), b"dns");
                        dns += 1;
                    }
                    _ => panic!("unexpected UDP reply"),
                }
            }
            assert_eq!((direct, dns), (1, usize::from(mixed)));
        }
        relays.retire(UdpSlot::Direct(1));
        assert_eq!(relays.direct_buf.capacity(), 0);
        tokio::select! {
            biased;
            _ = relays.recv() => panic!("empty readers must stay pending"),
            _ = std::future::ready(()) => {}
        }
    }

    #[test]
    fn malformed_datagrams_are_distinct_from_stream_eof() {
        for slot in [UdpSlot::Socks5, UdpSlot::Ss, UdpSlot::Ssr, UdpSlot::Snell] {
            assert!(matches!(
                Reply::buffered(slot, Ok(None), &[]),
                Reply::Ignored
            ));
            let result = Err(io::ErrorKind::ConnectionReset.into());
            assert!(
                matches!(Reply::buffered(slot, result, &[]), Reply::Error(id, _) if id == slot)
            );
        }
        for slot in [UdpSlot::Vmess, UdpSlot::Trojan, UdpSlot::Hysteria2] {
            assert!(
                matches!(Reply::buffered(slot, Ok(None), &[]), Reply::Closed(id) if id == slot)
            );
            let from = target("127.0.0.1:53".parse().unwrap());
            let reply = Reply::buffered(slot, Ok(Some((from, 0))), b"old bytes");
            assert!(matches!(reply, Reply::Packet { payload, .. } if payload.is_empty()));
        }
    }
}
