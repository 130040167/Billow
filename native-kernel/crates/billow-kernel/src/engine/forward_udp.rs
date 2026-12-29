use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch, OwnedSemaphorePermit};
use tokio::task::JoinSet;

use super::{listener_marks, route_udp, ExtraInbound, InboundKind, InboundListeners, InboundSocket, StartError, UdpSource};

#[cfg(any(test, not(any(target_os = "ios", target_os = "android"))))]
use crate::udp_queue::QUEUED_BYTES;
use crate::udp_queue::{PacketBudget, FLOW_PACKETS};

#[derive(Clone)]
pub(super) struct Listener {
    pub socket: Arc<InboundSocket<UdpSocket>>,
    pub entry: Arc<ExtraInbound>,
}

impl Listener {
    fn admits(&self, peer: SocketAddr, runtime: &super::RuntimeSnapshot) -> bool {
        // SOCKS datagrams carry no credentials. A client that needs
        // authentication uses the private relay negotiated on its TCP socket.
        matches!(self.entry.kind, InboundKind::Forward { .. })
            || self.entry.kind.is_transparent()
            || runtime.with_inbound_auth(&self.entry, peer.ip(), |auth| auth.is_none()) == Some(true)
    }
}

struct Received {
    size: usize,
    peer: SocketAddr,
    original_destination: Option<SocketAddr>,
    dscp: Option<u8>,
}

struct Flow {
    id: u64,
    sender: mpsc::Sender<Packet>,
    task: tokio::task::AbortHandle,
    listener: usize,
}

pub(super) struct Packet {
    pub payload: Vec<u8>,
    pub dscp: Option<u8>,
    _capacity: OwnedSemaphorePermit,
}

impl Packet {
    fn reserve(
        capacity: &PacketBudget,
        bytes: &[u8],
        dscp: Option<u8>,
        backlogged: bool,
    ) -> Option<Self> {
        let permit = capacity.reserve(bytes.len(), backlogged)?;
        Some(Self {
            payload: bytes.to_vec(),
            dscp,
            _capacity: permit,
        })
    }
}

fn listener_socket(addr: SocketAddr, routing_mark: u32) -> io::Result<std::net::UdpSocket> {
    let socket = if let Some(socket) = listener_marks::socket(
        addr, socket2::Type::DGRAM, socket2::Protocol::UDP, routing_mark,
    )? {
        socket.bind(&addr.into())?;
        socket.into()
    } else {
        std::net::UdpSocket::bind(addr)?
    };
    socket.set_nonblocking(true)?;
    Ok(socket)
}

/// The private SOCKS relay follows the accepted TCP socket's local IP and
/// listener mark, independently of the interface selected for outbound dials.
pub(super) async fn bind_association(ip: IpAddr, routing_mark: u32) -> io::Result<UdpSocket> {
    let addr = SocketAddr::new(ip, 0);
    crate::udp_queue::bind_socket(addr, move |addr| listener_socket(addr, routing_mark))
        .await
        .map(with_receive_buffer)
}

pub(super) fn bind(addr: SocketAddr, _kind: &InboundKind, routing_mark: u32) -> Result<UdpSocket, StartError> {
    let bind = || {
        #[cfg(target_os = "linux")]
        if _kind.is_transparent() {
            return super::transparent::bind_udp(addr);
        }
        UdpSocket::from_std(listener_socket(addr, routing_mark)?)
    };
    bind().map(with_receive_buffer).map_err(|source| StartError::Bind { addr, source: Arc::new(source) })
}

fn with_receive_buffer(socket: UdpSocket) -> UdpSocket {
    // A shared listener can receive a whole burst before the router runs.
    // Ask for the same headroom as the dispatch queue on desktop, keeping
    // larger system defaults and accepting platforms that cap the request.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let handle = socket2::SockRef::from(&socket);
        if handle.recv_buffer_size().is_ok_and(|bytes| bytes < QUEUED_BYTES) {
            let _ = handle.set_recv_buffer_size(QUEUED_BYTES);
        }
    }
    socket
}

pub(super) async fn serve(
    mut updates: watch::Receiver<Option<Arc<InboundListeners>>>,
    mut stop: watch::Receiver<bool>,
) {
    let mut buffer = Vec::new();
    let capacity = PacketBudget::default();
    loop {
        let Some(listeners) = updates.borrow_and_update().clone() else {
            return;
        };
        let mut network_reset = listeners.context.connections.subscribe_network_reset();
        let max_flows = listeners.context.limits.max_sessions.min(512);
        let mut tasks = JoinSet::new();
        let mut flows: HashMap<(SocketAddr, SocketAddr, Option<SocketAddr>), Flow> = HashMap::new();
        let mut generation = 0u64;
        let mut next_listener = 0;
        if !listeners.udp.is_empty() {
            buffer.resize(crate::outbound::udp::MAX_DATAGRAM, 0);
        }
        loop {
            let received = tokio::select! {
                biased;
                _ = stop.changed() => return,
                _ = network_reset.changed() => break,
                changed = updates.changed() => {
                    if changed.is_err() { return }
                    let same = updates.borrow_and_update().as_ref().is_some_and(|active| Arc::ptr_eq(active, &listeners));
                    if !same { break }
                    // A live admission change keeps the runtime. Retain the
                    // transport of each peer that still meets admission.
                    flows.retain(|(_, peer, _), flow| {
                        let keep = listeners.udp[flow.listener].admits(*peer, &listeners.context.runtime);
                        if !keep { flow.task.abort(); }
                        keep
                    });
                    continue;
                }
                done = tasks.join_next(), if !tasks.is_empty() => {
                    if let Some(Ok((key, id, retiring))) = done {
                        if flows.get(&key).is_some_and(|flow| flow.id == id) {
                            flows.remove(&key);
                        }
                        drop(retiring);
                    }
                    continue;
                }
                incoming = receive(&listeners.udp, &mut next_listener, &mut buffer), if !listeners.udp.is_empty() => incoming,
            };
            let Ok((index, Received { size, peer, original_destination, dscp })) = received else {
                continue;
            };
            let listener = &listeners.udp[index];
            let Ok(local) = listener.socket.local_addr() else {
                continue;
            };
            let key = (local, peer, original_destination);
            let session = &listeners.context;
            if !listener.admits(peer, &session.runtime) {
                continue;
            }
            let bytes = &buffer[..size];
            if let Some(flow) = flows.get(&key).filter(|flow| !flow.sender.is_closed()) {
                let backlogged = flow.sender.capacity() < FLOW_PACKETS;
                if let Ok(permit) = flow.sender.try_reserve() {
                    if let Some(packet) = Packet::reserve(&capacity, bytes, dscp, backlogged) {
                        permit.send(packet);
                    }
                }
                continue;
            }
            if tasks.len() >= max_flows {
                continue;
            }
            let fixed_target = match &listener.entry.kind {
                InboundKind::Forward { host, port } => Some(crate::outbound::Target {
                    host: host.clone(),
                    port: *port,
                }),
                InboundKind::Mixed | InboundKind::Socks => {
                    // A new client needs a valid header before it occupies a flow slot.
                    if crate::outbound::udp::parse_datagram(bytes).is_none() {
                        continue;
                    }
                    None
                }
                InboundKind::Redir | InboundKind::Tproxy => {
                    let Some(destination) = original_destination else { continue };
                    Some(crate::outbound::Target {
                        host: destination.ip().to_string(),
                        port: destination.port(),
                    })
                }
                InboundKind::Http => continue,
            };
            let Some(packet) = Packet::reserve(&capacity, bytes, dscp, false) else { continue };
            let (sender, queue) = mpsc::channel(FLOW_PACKETS);
            let _ = sender.try_send(packet);
            generation = generation.wrapping_add(1);
            let id = generation;
            let mut source = UdpSource::Listener {
                relay: listener.socket.clone(),
                peer,
                fixed_target,
                original_destination,
                dscp,
                queue,
            };
            let config = &session.runtime.config;
            let hosts = session.runtime.hosts.clone();
            let active = session.clone();
            let entry = listener.entry.clone();
            let route = async move {
                let mut client_state = super::UdpClientState::new(active.limits.udp_idle_timeout);
                let _ = route_udp(
                    None,
                    &mut source,
                    id,
                    &active,
                    local.port(),
                    Some(&entry),
                    &mut client_state,
                    None,
                )
                .await;
                (key, id, client_state.retiring)
            };
            let task = tasks.spawn(session.runtime.groups.egress.scope(crate::outbound::with_tcp_keepalive(
                config.tcp_keepalive,
                crate::outbound::with_dial_ipv6(
                    session.runtime.groups.ipv6.clone(),
                    crate::outbound::with_direct_hosts(hosts, route),
                ),
            )));
            flows.insert(
                key,
                Flow {
                    id,
                    sender,
                    task,
                    listener: index,
                },
            );
        }
        tasks.shutdown().await;
    }
}

async fn receive(
    listeners: &[Listener],
    next: &mut usize,
    bytes: &mut [u8],
) -> io::Result<(usize, Received)> {
    std::future::poll_fn(|cx| {
        for offset in 0..listeners.len() {
            let index = (*next + offset) % listeners.len();
            let listener = &listeners[index];
            #[cfg(target_os = "linux")]
            if listener.entry.kind.is_transparent() {
                if let std::task::Poll::Ready(result) = super::transparent::poll_udp(&listener.socket, cx, bytes) {
                    *next = index + 1;
                    return std::task::Poll::Ready(result.map(|packet| (index, Received {
                        size: packet.size,
                        peer: packet.peer,
                        original_destination: Some(packet.target),
                        dscp: packet.dscp,
                    })));
                }
                continue;
            }
            let mut buffer = tokio::io::ReadBuf::new(bytes);
            if let std::task::Poll::Ready(result) = listener.socket.poll_recv_from(cx, &mut buffer)
            {
                *next = index + 1;
                return std::task::Poll::Ready(
                    result.map(|peer| (index, Received {
                        size: buffer.filled().len(),
                        peer,
                        original_destination: None,
                        dscp: None,
                    })),
                );
            }
        }
        std::task::Poll::Pending
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::sync::Semaphore;

    #[cfg(windows)]
    #[test]
    fn private_udp_relay_yields_during_port_assignment_and_binds_the_control_address() {
        use futures_util::FutureExt;

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        runtime.block_on(async {
            let (release, wait) = std::sync::mpsc::channel::<()>();
            let occupied = tokio::task::spawn_blocking(move || wait.recv());
            let loopback = IpAddr::from([127, 0, 0, 1]);
            let bind = bind_association(loopback, 0);
            tokio::pin!(bind);
            assert!(bind.as_mut().now_or_never().is_none(), "port assignment blocked the runtime");
            release.send(()).unwrap();
            occupied.await.unwrap().unwrap();
            let relay = bind.await.unwrap();
            let address = relay.local_addr().unwrap();
            assert_eq!(address.ip(), loopback);
            assert_ne!(address.port(), 0);
            let client = UdpSocket::bind((loopback, 0)).await.unwrap();
            client.send_to(b"relay", address).await.unwrap();
            let mut data = [0; 8];
            let (size, source) = tokio::time::timeout(Duration::from_secs(1), relay.recv_from(&mut data))
                .await.unwrap().unwrap();
            assert_eq!(source, client.local_addr().unwrap());
            assert_eq!(&data[..size], b"relay");
        });
    }

    #[test]
    fn burst_budget_limits_tiny_packets_and_leaves_room_for_an_idle_client() {
        let capacity = PacketBudget::default();
        let tiny: Vec<_> = (0..4096)
            .map(|_| Packet::reserve(&capacity, &[], None, false).unwrap())
            .collect();
        assert!(Packet::reserve(&capacity, &[1], None, false).is_none());
        drop(tiny);
        assert_eq!(capacity.available(), QUEUED_BYTES);

        let full = vec![3; crate::outbound::udp::MAX_DATAGRAM];
        let held: Vec<_> = (0..15)
            .map(|_| Packet::reserve(&capacity, &full, None, true).unwrap())
            .collect();
        assert!(Packet::reserve(&capacity, &[1], None, true).is_none());
        let first = Packet::reserve(&capacity, &full, Some(42), false).unwrap();
        assert_eq!(first.payload, full);
        assert_eq!(first.dscp, Some(42));
        assert!(Packet::reserve(&capacity, &[], None, false).is_none());
        drop((first, held));
        assert_eq!(capacity.available(), QUEUED_BYTES);
    }

    #[tokio::test]
    async fn last_udp_row_stays_visible_until_the_listener_reclaims_the_slot() {
        use super::super::{Kernel, Limits, UdpClientState};
        for action in ["DIRECT", "Local"] {
            let yaml = format!(
                "mixed-port: 0\nfind-process-mode: off\nproxy-groups: [{{name: Local, type: smart, proxies: [DIRECT]}}]\nrules: ['MATCH,{action}']\n"
            );
            let (mut kernel, _) = Kernel::start_from_yaml(&yaml, None, Limits::default()).unwrap();
            let session = kernel.control.test_session();
            let remote = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let relay = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let port = relay.local_addr().unwrap().port();
            let (sender, queue) = mpsc::channel(1);
            let mut source = UdpSource::Listener {
                relay: Arc::new(InboundSocket::new(relay)),
                peer: "127.0.0.1:12345".parse().unwrap(),
                fixed_target: Some(crate::outbound::Target {
                    host: "127.0.0.1".into(),
                    port: remote.local_addr().unwrap().port(),
                }),
                original_destination: None,
                dscp: None,
                queue,
            };
            let packet = Packet::reserve(&PacketBudget::default(), b"hello", None, false).unwrap();
            sender.try_send(packet).unwrap();
            let mut state = UdpClientState::new(session.limits.udp_idle_timeout);
            tokio::time::timeout(Duration::from_secs(3), async {
                let service = route_udp(None, &mut source, 1, &session, port, None, &mut state, None);
                let close = async {
                    let mut buf = [0; 32];
                    let (size, _) = remote.recv_from(&mut buf).await.unwrap();
                    assert_eq!(&buf[..size], b"hello");
                    assert_eq!(session.connections.close_all(), 1);
                };
                let _ = tokio::join!(service, close);
            }).await.unwrap();
            // The relay has returned but the listener hasn't joined it yet.
            assert_eq!(session.connections.len(), 1, "{action}");
            drop(state.retiring.take().unwrap());
            assert_eq!(session.connections.len(), 0, "{action}");
            kernel.stop().unwrap();
        }
    }

    #[tokio::test]
    async fn a_ready_reply_gets_a_turn_before_the_listener_backlog_drains() {
        use super::super::{Kernel, Limits, UdpClientState};
        let (mut kernel, _) = Kernel::start_from_yaml(
            "mixed-port: 0\nfind-process-mode: off\nrules: ['MATCH,DIRECT']\n",
            None,
            Limits::default(),
        ).unwrap();
        let session = kernel.control.test_session();
        let remote = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let relay = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let local = relay.local_addr().unwrap();
        let (sender, queue) = mpsc::channel(8);
        let mut source = UdpSource::Listener {
            relay: Arc::new(InboundSocket::new(relay)),
            peer: client.local_addr().unwrap(),
            fixed_target: Some(crate::outbound::Target {
                host: "127.0.0.1".into(),
                port: remote.local_addr().unwrap().port(),
            }),
            original_destination: None,
            dscp: None,
            queue,
        };
        let budget = Arc::new(Semaphore::new(8));
        let packet = |seq| Packet {
            payload: vec![seq],
            dscp: None,
            _capacity: budget.clone().try_acquire_owned().unwrap(),
        };
        let mut state = UdpClientState::new(session.limits.udp_idle_timeout);
        let service = route_udp(None, &mut source, 1, &session, local.port(), None, &mut state, None);
        tokio::pin!(service);
        let mut buf = [0; 32];
        sender.try_send(packet(0)).unwrap();
        let (_, peer) = tokio::select! {
            _ = &mut service => panic!("relay exited early"),
            result = tokio::time::timeout(Duration::from_secs(2), remote.recv_from(&mut buf)) => result.unwrap().unwrap(),
        };

        // Pause the relay while both directions become ready. Closing the
        // queue after the burst makes starvation observable without a timer
        // threshold: reading to EOF first would discard the pending reply.
        remote.send_to(b"reply", peer).await.unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
        for seq in 1..=8 {
            sender.try_send(packet(seq)).unwrap();
        }
        drop(sender);
        let _ = tokio::time::timeout(Duration::from_secs(2), &mut service).await.unwrap();
        let (size, from) = tokio::time::timeout(Duration::from_secs(1), client.recv_from(&mut buf))
            .await.expect("relay discarded a ready reply").unwrap();
        assert_eq!(from, local);
        assert_eq!(&buf[..size], b"reply");
        assert_eq!(budget.available_permits(), 8);
        kernel.stop().unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn udp_listener_can_queue_a_burst_while_the_reader_is_busy() {
        let relay = bind("127.0.0.1:0".parse().unwrap(), &InboundKind::Mixed, 0).unwrap();
        let sender = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = relay.local_addr().unwrap();
        // The Windows default receive queue is often only 64 KiB. Finish
        // the whole burst before allowing the listener to drain any of it.
        for seq in 0..8 {
            sender.send_to(&[seq; 16 * 1024], addr).unwrap();
        }
        let mut seen = [false; 8];
        let mut payload = [0u8; 16 * 1024];
        for _ in 0..seen.len() {
            let (size, peer) = tokio::time::timeout(Duration::from_secs(1), relay.recv_from(&mut payload))
                .await
                .expect("queued datagram was lost")
                .unwrap();
            assert_eq!(peer, sender.local_addr().unwrap());
            assert_eq!(size, payload.len());
            seen[payload[0] as usize] = true;
        }
        assert!(seen.into_iter().all(|received| received));
    }
}
