// SPDX-License-Identifier: GPL-3.0-only
// Derived from MetaCubeX/mihomo@4629332, transport/sudoku/tsudoku.
// See native-kernel/THIRD_PARTY_NOTICES.md and COPYING.GPL-3.0.
//! Sudoku v2 outbound. A node owns round-robin TCP sessions and one
//! native QUIC session. Both expose TCP streams and addressed datagrams.
mod codec;
mod handshake;
mod httpht;
mod mux;
mod native;
mod packets;

use super::{
    quic::DialRoute, udp, BoxStream, ClientTls, DialError, DialSetup, Dialed, SocksAddr, Target,
};
use crate::proxies::{Proxy, TsudokuOutbound};
use bytes::{Buf, BytesMut};
use std::{
    collections::HashMap,
    fmt, io,
    net::SocketAddr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::io::{AsyncWriteExt, ReadHalf, WriteHalf};

type Key = [u8; 32];
const MAX_PAYLOAD: usize = 16384;
fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}
fn error(err: io::Error) -> DialError {
    super::handshake("sudoku v2", err)
}

enum Transport {
    Mux(Arc<mux::Session>),
    Quic(native::Session),
}
struct Carrier {
    route: DialRoute,
    transport: Transport,
    server: SocketAddr,
}
impl Carrier {
    async fn open(&self, request: &[u8], setup: DialSetup) -> io::Result<Dialed> {
        let stream = match &self.transport {
            Transport::Mux(session) => session.open(request).await?,
            Transport::Quic(session) => session.open(request).await?,
        };
        Ok(Dialed {
            stream,
            server: self.server,
            setup,
        })
    }
}

type Slot = Arc<tokio::sync::Mutex<Option<Carrier>>>;
#[derive(Default)]
pub(crate) struct Pool {
    next: AtomicUsize,
    slots: Mutex<HashMap<Option<usize>, Slot>>,
}

// Carrier identity is runtime-only. Node hashes and Debug output must
// depend on configuration alone.
impl fmt::Debug for Pool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Pool")
    }
}
impl PartialEq for Pool {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Eq for Pool {}
impl Pool {
    pub(crate) fn invalidate(&self) {
        self.slots.lock().unwrap().clear()
    }
    fn slot(&self, native: bool, conns: usize) -> Slot {
        // Allocate lazily, even when a subscription specifies a huge count.
        let index = (!native).then(|| self.next.fetch_add(1, Ordering::Relaxed) % conns);
        self.slots.lock().unwrap().entry(index).or_default().clone()
    }
}

async fn tcp_link(
    option: &TsudokuOutbound,
    via: &[&Proxy],
    limit: Duration,
    tls: &ClientTls,
) -> Result<(BoxStream, SocketAddr), DialError> {
    if via.is_empty() {
        let (stream, peer) = super::connect_hop(&option.server, option.port).await?;
        return Ok((Box::new(stream), peer));
    }
    let dst = Target {
        host: option.server.clone(),
        port: option.port,
    };
    let stream = super::connect_via_hops(via, &dst, limit, tls).await?;
    let peer = SocketAddr::new(
        option.server.parse().unwrap_or_else(|_| [0; 4].into()),
        option.port,
    );
    Ok((stream, peer))
}

async fn open(
    option: &TsudokuOutbound,
    target: Option<&Target>,
    via: &[&Proxy],
    limit: Duration,
    tls: &ClientTls,
) -> Result<Dialed, DialError> {
    let udp = target.is_none();
    let mut request = vec![u8::from(udp)];
    if let Some(target) = target {
        if target.host.len() > 255 {
            return Err(error(invalid("Sudoku v2 destination too long")));
        }
        SocksAddr::append(&mut request, target);
    }
    let native = option.httpmask.is_none() && option.over_udp(udp);
    let slot = option.pool.slot(native, option.conns);
    let mut saved = slot.lock().await;
    let route = DialRoute::current(via, tls);
    if let Some(carrier) = saved.as_ref().filter(|c| c.route.matches(&route)) {
        if let Ok(stream) = carrier.open(&request, DialSetup::Reused).await {
            return Ok(stream);
        }
    }
    *saved = None;
    let (transport, server) = if native {
        let peer = super::resolve(&option.server, option.port).await?;
        let socket = udp::PacketTransport::connect_resolved(vec![peer], via, limit, tls).await?;
        let session = Box::pin(native::Session::start(socket, peer, option, limit))
            .await
            .map_err(error)?;
        (Transport::Quic(session), peer)
    } else {
        let (link, server) = if let Some(mask) = &option.httpmask {
            Box::pin(httpht::connect(option, mask, via, limit, tls)).await?
        } else {
            tcp_link(option, via, limit, tls).await?
        };
        (
            Transport::Mux(mux::Session::start(link, option).map_err(error)?),
            server,
        )
    };
    let carrier = Carrier {
        route,
        transport,
        server,
    };
    let stream = carrier
        .open(&request, DialSetup::Fresh)
        .await
        .map_err(error)?;
    *saved = Some(carrier);
    Ok(stream)
}

pub(super) async fn dial(
    option: &TsudokuOutbound,
    target: &Target,
    via: &[&Proxy],
    limit: Duration,
    tls: &ClientTls,
) -> Result<Dialed, DialError> {
    tokio::time::timeout(limit, open(option, Some(target), via, limit, tls))
        .await
        .map_err(|_| DialError::Timeout(limit))?
}

pub(super) async fn dial_udp(
    option: &TsudokuOutbound,
    via: &[&Proxy],
    limit: Duration,
    tls: &ClientTls,
) -> Result<(DatagramReader, DatagramWriter), DialError> {
    let ret = tokio::time::timeout(limit, open(option, None, via, limit, tls))
        .await
        .map_err(|_| DialError::Timeout(limit))??;
    let (read, write) = tokio::io::split(ret.stream);
    Ok((
        DatagramReader {
            read,
            pending: BytesMut::new(),
        },
        DatagramWriter(write),
    ))
}

pub struct DatagramWriter(WriteHalf<BoxStream>);
impl DatagramWriter {
    pub async fn send(&mut self, target: &Target, payload: &[u8]) -> io::Result<()> {
        if target.host.len() > 255 || payload.len() > MAX_PAYLOAD {
            return Err(invalid("oversized Sudoku v2 datagram"));
        }
        let mut data = vec![0, 0];
        SocksAddr::append(&mut data, target);
        data.extend_from_slice(payload);
        let n = data.len() - 2;
        if n > MAX_PAYLOAD {
            return Err(invalid("oversized Sudoku v2 datagram"));
        }
        data[..2].copy_from_slice(&(n as u16).to_be_bytes());
        self.0.write_all(&data).await
    }
}

pub struct DatagramReader {
    read: ReadHalf<BoxStream>,
    pending: BytesMut,
}
impl DatagramReader {
    pub async fn recv(&mut self) -> io::Result<Option<(Target, Vec<u8>)>> {
        loop {
            if self.pending.len() >= 2 {
                let n = u16::from_be_bytes([self.pending[0], self.pending[1]]) as usize;
                if n > MAX_PAYLOAD {
                    return Err(invalid("oversized Sudoku v2 UDP response"));
                }
                if self.pending.len() >= n + 2 {
                    self.pending.advance(2);
                    let body = self.pending.split_to(n);
                    let (from, offset) = udp::parse_address(&body, 0)
                        .ok_or_else(|| invalid("malformed Sudoku v2 UDP response"))?;
                    return Ok(Some((from, body[offset..].to_vec())));
                }
            }
            if !udp::read_frame_bytes(&mut self.read, &mut self.pending).await? {
                return Ok(None);
            }
        }
    }
}
