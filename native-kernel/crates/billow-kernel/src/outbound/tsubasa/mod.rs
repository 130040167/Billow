// SPDX-License-Identifier: GPL-3.0-only
// Adapted from MetaCubeX/mihomo@4629332. See native-kernel/THIRD_PARTY_NOTICES.md.
//! Tsubasa v2 Streams over UDP. The dialer uses the same packet transports
//! as the other UDP-based protocols, including named dialers and VPN binds.
//! Protocol references: MetaCubeX/mihomo@4629332 and @341c0dd (GPL-3.0).
mod codec;
mod datagram;
mod flow;
mod path;
mod receive;
mod server;
mod session;
pub(crate) use server::Server;
mod wire;
pub(crate) use wire::valid_look_name;

use super::{handshake, udp, BoxStream, ClientTls, DialError, DialSetup, Dialed, Target};
use crate::proxies::{DialerOptions, Proxy, TsubasaOutbound};
pub use flow::{DatagramReader, DatagramWriter};
use flow::{Input, Tcp};
use path::{Carrier, Link};
use session::Session;
use std::{
    fmt, io,
    net::SocketAddr,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    sync::{mpsc, Mutex, OnceCell},
    time::{timeout, Instant},
};
use wire::{ClientHandshake, Credentials, Mode, Wire};

pub(crate) enum Stream {
    Tcp(BoxStream),
    Udp(DatagramReader, DatagramWriter),
}

pub(crate) struct Accepted {
    pub stream: Stream,
    pub target: Target,
    pub peer: SocketAddr,
    pub user: Option<String>,
}

fn payload_limit(mtu: usize) -> usize {
    // Extended record + outer token + packet and frame varints + optional parity.
    mtu - 144
}

fn error(err: io::Error) -> DialError {
    handshake("tsubasa", err)
}

fn invalid(reason: &'static str) -> DialError {
    error(io::Error::new(io::ErrorKind::InvalidInput, reason))
}

// The cache belongs to a parsed node. A reload or a change of dialer must
// never route new streams through a previous node's carrier.
#[derive(Default)]
pub(crate) struct Pool {
    generation: AtomicU64,
    credentials: OnceCell<Credentials>,
    client: Mutex<Option<Arc<Client>>>,
}

// Runtime state is deliberately absent from configuration comparisons and
// from the Debug representation used for persistent node fingerprints.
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
        self.generation.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut slot) = self.client.try_lock() {
            *slot = None;
        }
    }
}

struct Client {
    generation: u64,
    server: SocketAddr,
    udp: bool,
    datagram_packets: bool,
    dialer: DialerOptions,
    via: Vec<u64>,
    next: AtomicU64,
    send_budget: flow::SendBudget,
    sender: mpsc::Sender<Input>,
}

async fn negotiate(
    socket: &mut udp::PacketTransport,
    credentials: Credentials,
    option: &TsubasaOutbound,
    name: Option<&str>,
) -> io::Result<Wire> {
    let mut hello = if let Some(name) = name {
        ClientHandshake::quic(credentials, name, option.browser)?
    } else {
        let mode = if option.tls_prefix {
            Mode::Tls
        } else if option.obfs {
            Mode::Obfs
        } else {
            Mode::Raw
        };
        ClientHandshake::new(credentials, mode)?
    };
    let mut buf = vec![0; 65536];
    let mut retry = tokio::time::interval(Duration::from_millis(300));
    retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = retry.tick() => {
                for p in hello.flight() {
                    socket.send(&p).await?;
                }
            }
            n = socket.recv(&mut buf) => {
                if let Some(wire) = hello.receive(&buf[..n?])? {
                    for p in hello.take_finish() { socket.send(&p).await?; }
                    return Ok(wire);
                }
            }
        }
    }
}

async fn connect(
    option: &TsubasaOutbound,
    via: &[&Proxy],
    limit: Duration,
    tls: &ClientTls,
) -> Result<(Arc<Client>, DialSetup), DialError> {
    let dialer = super::current_dialer_options();
    let hops: Vec<_> = via.iter().map(|p| p.instance_id()).collect();
    let pool = &option.pool;
    let mut lock = pool.client.lock().await;
    let generation = pool.generation.load(Ordering::Acquire);
    if let Some(client) = lock.as_ref().filter(|c| {
        c.generation == generation && c.dialer == dialer && c.via == hops && !c.sender.is_closed()
    }) {
        return Ok((client.clone(), DialSetup::Reused));
    }
    let credentials = pool
        .credentials
        .get_or_try_init(|| Credentials::derive(option.password.expose().to_owned()))
        .await
        .map_err(error)?;
    let (socket, server, wire) = select_server(option, via, limit, tls, credentials).await?;
    let mut sockets = vec![(socket, server)];
    for path in 1..option.paths {
        let mut address = option.also.get(path - 1).copied().unwrap_or(server);
        if address.port() == 0 {
            // A bare alternate IP shares the working server port.
            let port = if option.ports.is_empty() || option.ports.contains(&server.port()) {
                server.port()
            } else {
                option.port
            };
            address.set_port(port);
        }
        let socket = udp::PacketTransport::connect_resolved(vec![address], via, limit, tls).await?;
        sockets.push((socket, address));
    }
    let (carrier, incoming) = Carrier::connect(sockets);
    let (sender, commands) = mpsc::channel(256);
    let udp = wire.supports_udp();
    let datagram_packets = wire.datagram_packets();
    let link = Link::new(wire, carrier, server, option.mtu);
    let session = Session::new(
        link,
        None,
        sender.clone(),
        option.keepalive,
        Duration::from_secs(120),
        option.packets,
        option.windows,
    );
    let client = Arc::new(Client {
        generation,
        server,
        udp,
        datagram_packets,
        dialer,
        via: hops,
        next: AtomicU64::new(1),
        send_budget: session.send_budget.clone(),
        sender,
    });
    tokio::spawn(async move {
        if let Err(err) = session.run(commands, incoming).await {
            tracing::debug!(%err, "Tsubasa outbound session closed");
        }
    });
    if pool.generation.load(Ordering::Acquire) == generation {
        *lock = Some(client.clone());
    }
    Ok((client, DialSetup::Fresh))
}

// Match Alpha's client head start (transport/tsubasa/failover.go).
// Poll in the caller's task to retain the active DNS, interface and relay
// scopes. Dropping the losing futures also drops their packet transports.
async fn staggered<T, F>(
    mut attempts: impl Iterator<Item = F>,
    limit: Duration,
) -> Result<T, DialError>
where
    F: std::future::Future<Output = Result<T, DialError>>,
{
    use futures_util::{stream::FuturesUnordered, StreamExt};
    let mut active = FuturesUnordered::new();
    let mut next = attempts.next();
    let mut start = Instant::now();
    let mut failure = DialError::Timeout(limit);
    while next.is_some() || !active.is_empty() {
        if active.is_empty() {
            start = Instant::now();
        }
        tokio::select! {
            biased;
            Some(result) = active.next(), if !active.is_empty() => {
                match result {
                    Ok(connection) => return Ok(connection),
                    Err(err) => failure = err,
                }
            }
            _ = tokio::time::sleep_until(start), if next.is_some() => {
                active.push(next.take().expect("guarded by select"));
                next = attempts.next();
                start = Instant::now() + Duration::from_millis(200);
            }
        }
    }
    Err(failure)
}

// Each port list overrides the single port, including on fallback servers.
// An explicit port on an additional IP belongs to that address alone.
fn candidates<'a>(
    resolved: &'a [SocketAddr],
    additional: &'a [SocketAddr],
    ports: &'a [u16],
    name: Option<&'a str>,
) -> impl Iterator<Item = (SocketAddr, Option<&'a str>)> {
    let mut names = crate::proxies::tsubasa::look_names(name.unwrap_or_default());
    let first = name.map(|_| names.next().unwrap_or_default());
    std::iter::once(first)
        .chain(names.map(Some))
        .flat_map(move |name| {
            ports.iter().enumerate().flat_map(move |(i, &port)| {
                let targets = resolved.iter().copied().map(move |mut addr| {
                    addr.set_port(port);
                    addr
                });
                let others = additional.iter().copied().filter_map(move |mut addr| {
                    if addr.port() == 0 {
                        addr.set_port(port);
                    } else if i > 0 {
                        return None;
                    }
                    Some(addr)
                });
                targets.chain(others).map(move |addr| (addr, name))
            })
        })
}

async fn select_server(
    option: &TsubasaOutbound,
    via: &[&Proxy],
    limit: Duration,
    tls: &ClientTls,
    credentials: &Credentials,
) -> Result<(udp::PacketTransport, SocketAddr, Wire), DialError> {
    let primary = (option.server.clone(), option.port);
    let endpoints = std::iter::once(&primary).chain(&option.servers);
    let attempts = endpoints.enumerate().map(|(i, (host, port))| async move {
        let target = Target {
            host: host.clone(),
            port: *port,
        };
        let addresses = match udp::resolve_all(&target).await {
            Ok(addresses) => addresses,
            Err(_) if i == 0 && !option.also.is_empty() => Vec::new(),
            Err(err) => return Err(error(err)),
        };
        let additional = if i == 0 { option.also.as_slice() } else { &[] };
        let ports = if option.ports.is_empty() {
            std::slice::from_ref(port)
        } else {
            &option.ports
        };
        let targets = candidates(&addresses, additional, ports, option.quic_name.as_deref());
        staggered(
            targets.map(|(server, name)| async move {
                let mut socket =
                    udp::PacketTransport::connect_resolved(vec![server], via, limit, tls).await?;
                let wire = negotiate(&mut socket, credentials.clone(), option, name)
                    .await
                    .map_err(error)?;
                Ok((socket, server, wire))
            }),
            limit,
        )
        .await
    });
    staggered(attempts, limit).await
}

async fn open(
    option: &TsubasaOutbound,
    target: &Target,
    via: &[&Proxy],
    limit: Duration,
    tls: &ClientTls,
    udp: bool,
) -> Result<(Stream, SocketAddr, DialSetup), DialError> {
    let mut address = target.authority();
    if udp {
        address.insert_str(0, "udp:");
    }
    if address.len() > 255 || target.port == 0 {
        return Err(invalid("invalid tsubasa target"));
    }
    let (client, setup) = connect(option, via, limit, tls).await?;
    let id = client.next.fetch_add(2, Ordering::Relaxed);
    let max = payload_limit(option.mtu);
    let (stream, pipe) = if udp {
        if !option.udp || !client.udp {
            return Err(invalid("tsubasa datagrams disabled or not negotiated"));
        }
        let limit = if client.datagram_packets {
            datagram::MAX_DATAGRAM
        } else {
            max
        };
        let (rx, tx, pipe) = flow::datagrams(id, target.clone(), client.sender.clone(), limit);
        (Stream::Udp(rx, tx), pipe)
    } else {
        let (stream, pipe) = Tcp::pair(id, client.sender.clone(), max, &client.send_budget);
        (Stream::Tcp(Box::new(stream)), pipe)
    };
    client
        .sender
        .send(Input::Open(id, address, pipe))
        .await
        .map_err(|_| error(io::Error::other("tsubasa session closed")))?;
    Ok((stream, client.server, setup))
}

pub(super) async fn dial(
    option: &TsubasaOutbound,
    target: &Target,
    via: &[&Proxy],
    limit: Duration,
    tls: &ClientTls,
) -> Result<Dialed, DialError> {
    let (stream, server, setup) = timeout(limit, open(option, target, via, limit, tls, false))
        .await
        .map_err(|_| DialError::Timeout(limit))??;
    let Stream::Tcp(stream) = stream else {
        unreachable!()
    };
    Ok(Dialed {
        stream,
        server,
        setup,
    })
}

pub(super) async fn dial_udp(
    option: &TsubasaOutbound,
    target: &Target,
    via: &[&Proxy],
    limit: Duration,
    tls: &ClientTls,
) -> Result<(DatagramReader, DatagramWriter), DialError> {
    let (stream, _, _) = timeout(limit, open(option, target, via, limit, tls, true))
        .await
        .map_err(|_| DialError::Timeout(limit))??;
    let Stream::Udp(rx, tx) = stream else {
        unreachable!()
    };
    Ok((rx, tx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_ports_replace_the_endpoint_port_except_for_explicit_forwarders() {
        let resolved = ["127.0.0.1:8000".parse().unwrap()];
        let more = [
            "[::1]:0".parse().unwrap(),
            "192.0.2.33:456".parse().unwrap(),
        ];
        let attempts: Vec<_> = candidates(
            &resolved,
            &more,
            &[443, 8443],
            Some("a.test, b.test  c.test"),
        )
        .collect();
        assert_eq!(attempts.len(), 15);
        for (batch, name) in attempts.chunks(5).zip(["a.test", "b.test", "c.test"]) {
            assert!(batch.iter().all(|(_, n)| *n == Some(name)));
            assert_eq!(
                batch.iter().map(|(a, _)| a.to_string()).collect::<Vec<_>>(),
                [
                    "127.0.0.1:443",
                    "[::1]:443",
                    "192.0.2.33:456",
                    "127.0.0.1:8443",
                    "[::1]:8443"
                ]
            );
        }
        for name in [None, Some("")] {
            assert_eq!(
                candidates(&resolved, &[], &[8000], name).collect::<Vec<_>>(),
                [(resolved[0], name)]
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn fallback_overlaps_silent_dials_and_drops_the_loser() {
        let started = Instant::now();
        let guard = Arc::new(());
        let attempts = [true, false].into_iter().map(|silent| {
            let lease = guard.clone();
            async move {
                if silent {
                    std::future::pending::<()>().await;
                }
                assert_eq!(Arc::strong_count(&lease), 3);
                Ok(42)
            }
        });
        assert_eq!(
            staggered(attempts, Duration::from_secs(10)).await.unwrap(),
            42
        );
        assert!(started.elapsed() >= Duration::from_millis(200));
        assert!(started.elapsed() <= Duration::from_millis(210));
        assert_eq!(Arc::strong_count(&guard), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn immediate_errors_start_next_dial_without_a_head_start() {
        let started = Instant::now();
        let attempts = (0..3).map(|i| async move {
            if i == 2 {
                Ok(i)
            } else {
                Err(invalid("failed attempt"))
            }
        });
        assert_eq!(
            staggered(attempts, Duration::from_secs(10)).await.unwrap(),
            2
        );
        assert!(started.elapsed() < Duration::from_millis(10));
    }
}
