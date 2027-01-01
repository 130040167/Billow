//! Unit tests of the packet data plane that do not need a network peer.
//!
//! The end-to-end cases (TCP/UDP/DNS through a real listener) live in
//! `tests/ios_tunnel.rs`, because they start a kernel and real sockets.

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::outbound::ipstack;

const CONFIG: &str = "mixed-port: 0\nrules:\n  - MATCH,DIRECT\n";

#[test]
fn a_pending_udp_flow_replays_at_capacity_without_borrowing_more_space() {
    let budget = PacketBudget::for_tunnel(256);
    let total = budget.available();
    let packet = || UdpIn {
        src: "198.18.0.2:50000".parse().unwrap(),
        dst: "127.0.0.1:443".parse().unwrap(),
        payload: vec![1; 1200],
        dscp: 0,
        epoch: UdpEpoch { reset: 0, runtime: Weak::new() },
        reservation: None,
    };
    let mut pending = packet().buffer_pending(&budget, 0).unwrap();
    assert_eq!(budget.available(), total - 1200);
    assert!(packet().buffer_pending(&budget, FLOW_PACKETS).is_none());
    let shared = budget.reserve(total - 1200 - 64 * 1024, true).unwrap();
    assert!(packet().buffer_pending(&budget, 1).is_none());
    let spare = budget.reserve(64 * 1024, false).unwrap();
    assert!(packet().buffer_pending(&budget, 0).is_none());
    pending = pending.buffer_pending(&budget, 1).expect("another wait during replay");
    let (tx, rx) = mpsc::channel(FLOW_PACKETS);
    AssocCommand::reserve(&tx, &budget, &mut pending).unwrap()
        .send(crate::outbound::Target { host: "127.0.0.1".into(), port: 443 });
    assert_eq!(budget.available(), 0);
    drop(rx);
    assert_eq!(budget.available(), 1200);
    drop((shared, spare));
    assert_eq!(budget.available(), total);
}

#[test]
fn proxy_udp_queues_bound_bursts_share_spare_room_and_transfer_replay_permits() {
    let budget = PacketBudget::for_tunnel(TunnelOptions::default().datagram_queue);
    let initial = budget.available();
    let (busy, busy_rx) = mpsc::channel(FLOW_PACKETS);
    let (idle, mut idle_rx) = mpsc::channel(FLOW_PACKETS);
    let packet = |len| UdpIn {
        src: "198.18.0.2:50000".parse().unwrap(),
        dst: "127.0.0.1:443".parse().unwrap(),
        payload: vec![1; len],
        dscp: 0,
        epoch: UdpEpoch { reset: 0, runtime: Weak::new() },
        reservation: None,
    };
    let target = || crate::outbound::Target { host: "127.0.0.1".into(), port: 443 };
    for _ in 0..15 {
        AssocCommand::reserve(&busy, &budget, &mut packet(crate::outbound::udp::MAX_DATAGRAM))
            .unwrap()
            .send(target());
    }
    let mut next = packet(1);
    assert!(matches!(
        AssocCommand::reserve(&busy, &budget, &mut next),
        Err(mpsc::error::TrySendError::Full(()))
    ));
    assert_eq!(next.payload, [1]);
    AssocCommand::reserve(&idle, &budget, &mut next).unwrap().send(target());

    // Replay remains admissible at the ordinary queue limit, but it holds
    // the original flow's charge until the association drops the payload.
    let sniffs = udp_sniff::UdpSniffs::default();
    let pending = sniffs.queue_budget();
    let mut held = pending.buffer(packet(64 * 1024)).unwrap();
    let before = budget.available();
    AssocCommand::reserve(&busy, &budget, &mut held).unwrap().send(target());
    assert!(pending.buffer(packet(64 * 1024)).is_none());
    assert_eq!(budget.available(), before);
    drop(busy_rx);
    assert!(pending.buffer(packet(64 * 1024)).is_some());
    let mut retry = packet(3);
    assert!(matches!(
        AssocCommand::reserve(&busy, &budget, &mut retry),
        Err(mpsc::error::TrySendError::Closed(()))
    ));
    assert_eq!(retry.payload, [1; 3]);
    let active = idle_rx.try_recv().unwrap();
    assert_eq!(budget.available(), initial - 256);
    drop(active);
    assert_eq!(budget.available(), initial);
}

/// A private directory with a `config.yaml`, so `reload` reads the same file
/// the tunnel started from.
fn test_dir() -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "billow-tunnel-test-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn test_tunnel(options: TunnelOptions) -> Tunnel {
    let dir = test_dir();
    std::fs::write(dir.join("config.yaml"), CONFIG).expect("config.yaml");
    Tunnel::start(CONFIG, dir, options, None).expect("tunnel starts")
}

#[test]
fn ready_uploads_validate_each_packet_and_flush_before_control_segments() {
    let tunnel = test_tunnel(TunnelOptions::default());
    let key = FlowKey {
        proto: ipstack::IPPROTO_TCP,
        src: "198.18.0.2:51000".parse().unwrap(),
        dst: "192.0.2.42:443".parse().unwrap(),
    };
    let (sender, mut rx) = mpsc::channel(32);
    tunnel.inner.tcp.lock().unwrap().insert(key, TcpFlowEntry { id: 0, sender });
    let packet = |seq, flags| build_tcp_packet(
        key.src.ip(), key.dst.ip(), key.src.port(), key.dst.port(),
        seq, 10, flags, 4096, None, &[42; 1024], HOP_LIMIT,
    ).unwrap();
    let mut batch = IngressBatch::default();
    for seq in [1, 1025] {
        assert_eq!(tunnel.ingest_batch_packet(&packet(seq, FLAG_ACK), None, &mut batch), Ingest::Accepted);
        assert!(rx.is_empty());
    }
    let mut corrupt = packet(2049, FLAG_ACK);
    *corrupt.last_mut().unwrap() ^= 1;
    assert_eq!(
        tunnel.ingest_batch_packet(&corrupt, None, &mut batch),
        Ingest::Dropped("malformed TCP segment")
    );
    assert_eq!(rx.len(), 1);
    rx.try_recv().unwrap();
    tunnel.ingest_batch_packet(&packet(2049, FLAG_ACK), None, &mut batch);
    tunnel.ingest_batch_packet(&packet(3073, FLAG_FIN | FLAG_ACK), None, &mut batch);
    assert_eq!(rx.len(), 2);
    rx.try_recv().unwrap();
    rx.try_recv().unwrap();
    tunnel.ingest_batch_packet(&packet(4097, FLAG_ACK), None, &mut batch);
    assert!(rx.is_empty());
    batch.flush();
    assert_eq!(rx.len(), 1);
    assert_eq!(tunnel.stats().invalid_packets, 1);
    tunnel.stop();
}

#[test]
fn cumulative_pure_acks_coalesce_while_duplicate_acks_stay_distinct() {
    let tunnel = test_tunnel(TunnelOptions::default());
    let key = FlowKey {
        proto: ipstack::IPPROTO_TCP,
        src: "198.18.0.2:51001".parse().unwrap(),
        dst: "192.0.2.42:443".parse().unwrap(),
    };
    let (sender, rx) = mpsc::channel(32);
    tunnel.inner.tcp.lock().unwrap().insert(key, TcpFlowEntry { id: 0, sender });
    let ack = |ack_num| build_tcp_packet(
        key.src.ip(), key.dst.ip(), key.src.port(), key.dst.port(),
        10, ack_num, FLAG_ACK, 8192, None, &[], HOP_LIMIT,
    ).unwrap();
    let mut batch = IngressBatch::default();
    for ack_num in [1000, 2460, 3920, 5380] {
        assert_eq!(tunnel.ingest_batch_packet(&ack(ack_num), None, &mut batch), Ingest::Accepted);
    }
    // Three duplicate ACKs for 5380 must not be collapsed into one.
    for _ in 0..3 {
        assert_eq!(tunnel.ingest_batch_packet(&ack(5380), None, &mut batch), Ingest::Accepted);
    }
    batch.flush();
    assert_eq!(rx.len(), 4);
    tunnel.stop();
}

fn ipv4(src: [u8; 4], dst: [u8; 4], protocol: u8, payload: &[u8]) -> Vec<u8> {
    ipstack::build_packet(IpAddr::from(src), IpAddr::from(dst), protocol, payload, 64)
        .expect("packet builds")
}

/// An IPv4 header with a non-zero fragment offset (the stack refuses it).
fn fragment() -> Vec<u8> {
    let mut packet = ipv4(
        [198, 18, 0, 2],
        [93, 184, 216, 34],
        ipstack::IPPROTO_UDP,
        &[0u8; 8],
    );
    packet[6] = 0x20; // fragment offset 4 (non-zero) -> refused
    packet
}

#[test]
fn unsupported_ipv4_protocol_is_answered_with_icmp_protocol_unreachable() {
    let tunnel = test_tunnel(TunnelOptions::default());
    // Protocol 47 (GRE) has no handler in this stack.
    let packet = ipv4([198, 18, 0, 2], [93, 184, 216, 34], 47, &[0u8; 8]);
    assert_eq!(
        tunnel.ingest(&packet),
        Ingest::Dropped("unsupported IP protocol")
    );
    assert_eq!(tunnel.stats().unsupported_protocols, 1);
    let mut out = vec![0u8; 4096];
    let count = tunnel.drain_into(&mut out, 8);
    assert_eq!(count, 1, "one ICMP error is owed");
    let length = u32::from_be_bytes([out[0], out[1], out[2], out[3]]) as usize;
    let reply = &out[4..4 + length];
    let parsed = ipstack::parse_ip_packet(reply).expect("ICMP packet");
    assert_eq!(parsed.protocol, 1);
    assert_eq!(
        (parsed.src, parsed.dst),
        (
            IpAddr::from([93, 184, 216, 34]),
            IpAddr::from([198, 18, 0, 2])
        )
    );
    assert_eq!(parsed.payload[0], 3, "ICMP destination unreachable");
    assert_eq!(parsed.payload[1], 2, "protocol unreachable");
    tunnel.stop();
}

#[test]
fn udp_link_broadcast_is_discarded_before_fake_ip_mapping() {
    let yaml = "mixed-port: 0\ndns: {enable: true, enhanced-mode: fake-ip, nameserver: ['rcode://name_error']}\nrules: ['MATCH,REJECT']\n";
    let options = TunnelOptions {
        ipv4_broadcast: Some("198.18.0.3".parse().unwrap()),
        ..TunnelOptions::default()
    };
    let tunnel = Tunnel::start(yaml, test_dir(), options, None).unwrap();
    let source = "198.18.0.1".parse().unwrap();
    for dst in ["198.18.0.3", "255.255.255.255"] {
        let packet =
            ipstack::build_udp_packet(source, dst.parse().unwrap(), 137, 137, b"discovery", 64)
                .unwrap();
        assert_eq!(
            tunnel.ingest(&packet),
            Ingest::Dropped("UDP link broadcast")
        );
    }
    assert_eq!(tunnel.stats().dropped_inbound, 2);
    assert_eq!(tunnel.stats().udp_flows, 0);
    let unicast = ipstack::build_udp_packet(
        source,
        "198.18.0.4".parse().unwrap(),
        137,
        137,
        b"unicast",
        64,
    )
    .unwrap();
    assert_eq!(tunnel.ingest(&unicast), Ingest::Accepted);
    tunnel.stop();
}

#[test]
fn udp_multicast_is_discarded_instead_of_relayed() {
    // GEOIP,LAN sends multicast DIRECT; a relayed copy would loop into the TUN.
    let yaml = "mixed-port: 0\nrules: ['GEOIP,LAN,DIRECT', 'MATCH,DIRECT']\n";
    let tunnel = Tunnel::start(yaml, test_dir(), TunnelOptions::default(), None).unwrap();
    let cases = [
        ("fdfe:dcba:9876::1", "ff02::fb", 5353),
        ("fdfe:dcba:9876::1", "ff02::1:3", 5355),
        ("198.18.0.1", "224.0.0.251", 5353),
        ("198.18.0.1", "239.255.255.250", 1900),
    ];
    for (source, destination, port) in cases {
        let packet = ipstack::build_udp_packet(
            source.parse().unwrap(),
            destination.parse().unwrap(),
            50000,
            port,
            b"discovery",
            64,
        )
        .unwrap();
        assert_eq!(tunnel.ingest(&packet), Ingest::Dropped("UDP multicast"), "{destination}");
    }
    let stats = tunnel.stats();
    assert_eq!(stats.dropped_inbound, cases.len() as u64);
    assert_eq!(stats.udp_flows, 0);
    assert_eq!(stats.udp_datagrams, 0);
    tunnel.stop();
}

#[test]
fn fragments_are_refused_by_name_and_counted() {
    let tunnel = test_tunnel(TunnelOptions::default());
    assert_eq!(
        tunnel.ingest(&fragment()),
        Ingest::Dropped("unsupported or malformed IP packet")
    );
    let stats = tunnel.stats();
    assert_eq!(stats.fragments, 1);
    assert_eq!(stats.invalid_packets, 0);
    assert_eq!(tunnel.queued(), 0);
    tunnel.stop();
}

#[test]
fn icmp_is_counted_and_dropped() {
    let tunnel = test_tunnel(TunnelOptions::default());
    let packet = ipv4(
        [198, 18, 0, 2],
        [198, 18, 0, 1],
        1,
        &[8, 0, 0, 0, 0, 0, 0, 0],
    );
    assert_eq!(tunnel.ingest(&packet), Ingest::Dropped("ICMP"));
    assert_eq!(tunnel.stats().icmp_dropped, 1);
    tunnel.stop();
}

#[test]
fn malformed_packet_is_counted_and_dropped() {
    let tunnel = test_tunnel(TunnelOptions::default());
    assert_eq!(
        tunnel.ingest(&[0x45, 0x00, 0x00]),
        Ingest::Dropped("unsupported or malformed IP packet")
    );
    assert_eq!(tunnel.stats().invalid_packets, 1);
    tunnel.stop();
}

#[test]
fn stray_tcp_segment_gets_a_reset() {
    let tunnel = test_tunnel(TunnelOptions::default());
    let segment = build_segment(
        IpAddr::from([198, 18, 0, 2]),
        IpAddr::from([93, 184, 216, 34]),
        51_000,
        443,
        100,
        0,
        FLAG_ACK,
        65_535,
        None,
        b"stray",
    );
    let packet = ipv4(
        [198, 18, 0, 2],
        [93, 184, 216, 34],
        ipstack::IPPROTO_TCP,
        &segment,
    );
    assert_eq!(tunnel.ingest(&packet), Ingest::Dropped("no such TCP flow"));
    let mut out = vec![0u8; 4096];
    assert_eq!(tunnel.drain_into(&mut out, 8), 1, "one RST is owed");
    let length = u32::from_be_bytes([out[0], out[1], out[2], out[3]]) as usize;
    let parsed = ipstack::parse_ip_packet(&out[4..4 + length]).expect("RST packet");
    let segment = crate::outbound::tcp::parse_segment(&out[4..4 + length]).expect("RST segment");
    assert_eq!(segment.flags & FLAG_RST, FLAG_RST);
    assert_eq!(
        (parsed.src, parsed.dst),
        (
            IpAddr::from([93, 184, 216, 34]),
            IpAddr::from([198, 18, 0, 2])
        )
    );
    assert_eq!(tunnel.stats().tcp_rejected, 1);
    tunnel.stop();
}

#[test]
fn drain_frames_records_and_leaves_the_rest_queued() {
    let tunnel = test_tunnel(TunnelOptions::default());
    for protocol in [47u8, 48u8, 50u8] {
        let packet = ipv4([198, 18, 0, 2], [93, 184, 216, 34], protocol, &[0u8; 8]);
        assert_eq!(
            tunnel.ingest(&packet),
            Ingest::Dropped("unsupported IP protocol")
        );
    }
    let mut out = vec![0u8; 4096];
    assert_eq!(tunnel.drain_into(&mut out, 2), 2);
    assert_eq!(tunnel.queued(), 1);
    assert_eq!(tunnel.drain_into(&mut out, 8), 1);
    assert_eq!(tunnel.queued(), 0);
    // A buffer that cannot hold the record leaves it queued.
    let packet = ipv4([198, 18, 0, 2], [93, 184, 216, 34], 47, &[0u8; 8]);
    let _ = tunnel.ingest(&packet);
    let mut tiny = [0u8; 8];
    assert_eq!(tunnel.drain_into(&mut tiny, 8), 0);
    assert_eq!(tunnel.queued(), 1);
    tunnel.stop();
}

#[test]
fn egress_queue_is_bounded() {
    let options = TunnelOptions {
        packet_queue: 2,
        ..TunnelOptions::default()
    };
    let tunnel = test_tunnel(options);
    for protocol in [47u8, 48u8, 50u8] {
        let packet = ipv4([198, 18, 0, 2], [93, 184, 216, 34], protocol, &[0u8; 8]);
        let _ = tunnel.ingest(&packet);
    }
    let stats = tunnel.stats();
    assert_eq!(stats.queued_packets, 2);
    assert_eq!(stats.dropped_egress, 1);
    tunnel.stop();
}

#[test]
fn downloaded_udp_bytes_include_replies_dropped_at_the_device_queue() {
    // No sink is installed, so the one-packet host queue is the device queue.
    let tunnel = test_tunnel(TunnelOptions { packet_queue: 1, ..TunnelOptions::default() });
    let inner = &tunnel.inner;
    let session = inner.session().unwrap();
    let key: UdpFlowKey = ("198.18.0.2:51000".parse().unwrap(), "127.0.0.1:53000".parse().unwrap());
    let mut state = UdpState::new(inner, mpsc::channel(1).0);
    let target = crate::rules::Target::new("", Some(key.1.ip()));
    let (_, id) = state.touch(inner, key, &target, tokio::time::Instant::now()).unwrap();
    let sender = udp::ReplySender {
        inner: inner.clone(), flow: key, id, smart: None,
        fixed: None,
        counters: session.counters.clone(),
        epoch: inner.udp_epoch().unwrap(),
    };
    let source = udp::ReplySource::verified(key.1);
    // Replies reach the device straight from the reader, without a
    // per-tunnel reply channel in between.
    assert!(sender.send(source, b"sent"));
    assert!(sender.send(source, b"dropped"));
    assert_eq!(tunnel.stats().udp_replies, 2);
    assert_eq!(tunnel.stats().queued_packets, 1);
    assert_eq!(tunnel.stats().dropped_egress, 1);
    assert_eq!(session.counters.bytes_down.load(Ordering::Relaxed), 11);
    assert_eq!(session.counters.unattributed_traffic().download, 11);

    struct CheckReplyCount(std::sync::Weak<Inner>);
    impl PacketSink for CheckReplyCount {
        fn emit(&self, _packet: &[u8]) -> bool {
            let inner = self.0.upgrade().unwrap();
            assert_eq!(inner.stats.udp_replies.load(Ordering::Relaxed), 3);
            false
        }
    }
    tunnel.set_sink(Arc::new(CheckReplyCount(Arc::downgrade(inner))));
    assert!(sender.send(source, b"sink full"));
    assert_eq!(tunnel.stats().dropped_egress, 2);
    tunnel.stop();
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn a_delayed_owner_lookup_does_not_stall_unrelated_literal_udp_flows() {
    let tunnel = Tunnel::start(
        "mixed-port: 0\nfind-process-mode: strict\nrules:\n  - DST-PORT,53001,REJECT\n  - PROCESS-NAME,unused,REJECT\n  - MATCH,REJECT\n",
        test_dir(), TunnelOptions::default(), None,
    ).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all().max_blocking_threads(1).build().unwrap();
    runtime.block_on(async {
        let inner = &tunnel.inner;
        let session = inner.session().unwrap();
        let (tx, mut ready) = mpsc::channel(1);
        let mut state = UdpState::new(inner, tx);
        // Hold this runtime's only blocking thread so the OS lookup cannot
        // finish, regardless of the host's socket table or scheduler.
        let (release, held) = std::sync::mpsc::channel::<()>();
        let blocker = tokio::task::spawn_blocking(move || held.recv());
        let packet = |port| UdpIn {
            src: "198.18.0.2:51000".parse().unwrap(),
            dst: SocketAddr::from(([127, 0, 0, 1], port)),
            dscp: 0, payload: vec![1], epoch: inner.udp_epoch().unwrap(), reservation: None,
        };
        let key = packet(53000).key();
        for port in [53000, 53000, 53001] {
            assert!(handle_datagram(inner, &session, packet(port), &mut state).now_or_never().is_some(),
                "the device queue waited for the socket owner on port {port}");
        }
        assert_eq!(state.pending_associations[&key].datagrams.len(), 2);
        assert_eq!(tunnel.stats().dropped_inbound, 1, "port rule should already have run");
        release.send(()).unwrap();
        blocker.await.unwrap().unwrap();
        let result = tokio::time::timeout(Duration::from_secs(5), ready.recv()).await.unwrap().unwrap();
        finish_association(inner, &session, result, &mut state).await;
        assert!(state.pending_associations.is_empty());
        assert_eq!(tunnel.stats().dropped_inbound, 3);
        assert_eq!(tunnel.stats().udp_flows, 0, "no packet in the batch was admitted");
    });
    tunnel.stop();
}

#[cfg(windows)]
#[test]
fn pending_windows_udp_bind_does_not_block_the_device_queue() {
    let sink = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    socket2::SockRef::from(&sink).set_recv_buffer_size(1024 * 1024).unwrap();
    let dst = sink.local_addr().unwrap();
    sink.set_nonblocking(true).unwrap();
    let yaml = format!(
        "mixed-port: 0\nfind-process-mode: off\nproxies: [{{name: other, type: direct}}]\n\
         rules: ['DSCP,46,other', 'DSCP,45,REJECT', 'DST-PORT,{},DIRECT', 'MATCH,REJECT']\n",
        dst.port(),
    );
    let tunnel = Tunnel::start(&yaml, test_dir(), TunnelOptions::default(), None).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    runtime.block_on(async {
        let sink = tokio::net::UdpSocket::from_std(sink).unwrap();
        let inner = &tunnel.inner;
        let session = inner.session().unwrap();
        let (tx, mut ready) = mpsc::channel(1);
        let mut state = UdpState::new(inner, tx);
        let (release, held) = std::sync::mpsc::channel::<()>();
        let blocker = tokio::task::spawn_blocking(move || held.recv());
        let packet = |dst, seq| UdpIn {
            src: "198.18.0.2:51000".parse().unwrap(),
            dst,
            dscp: 0,
            payload: vec![seq; 1200],
            epoch: inner.udp_epoch().unwrap(),
            reservation: None,
        };
        let other = SocketAddr::new(dst.ip(), dst.port().saturating_sub(1));
        let available = inner.udp_backlog.available();
        for datagram in (0..128).map(|seq| packet(dst, seq)).chain([packet(other, 0)]) {
            assert!(
                handle_datagram(inner, &session, datagram, &mut state).now_or_never().is_some(),
                "a pending bind blocked the tunnel"
            );
        }
        assert_eq!(state.pending_associations[&packet(dst, 0).key()].datagrams.len(), 128);
        assert_eq!(tunnel.stats().dropped_inbound, 1, "unrelated REJECT already ran");
        release.send(()).unwrap();
        blocker.await.unwrap().unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            finish_association(inner, &session, ready.recv().await.unwrap(), &mut state).await;
            let mut data = [0; 1200];
            let mut first = None;
            for seq in 0..128 {
                let (len, from) = sink.recv_from(&mut data).await.unwrap();
                assert_eq!(from, *first.get_or_insert(from));
                assert_eq!(&data[..len], &[seq; 1200]);
            }
            assert_eq!(inner.udp_backlog.available(), available);
            // Neither a denied packet nor an out-of-budget attempt to
            // change routes should tear down the current NAT binding.
            let full: Vec<_> = (0..16)
                .map(|_| inner.udp_backlog.reserve(64 * 1024, false).unwrap())
                .collect();
            for dscp in [45, 46] {
                let marked = UdpIn { dscp, ..packet(dst, 129) };
                handle_datagram(inner, &session, marked, &mut state).await;
                assert_eq!(tunnel.stats().udp_flows, 1, "DSCP {dscp} retired the NAT binding");
            }
            assert_eq!(tunnel.stats().dropped_inbound, 3);
            assert!(state.pending_associations.is_empty());
            handle_datagram(inner, &session, packet(dst, 130), &mut state).await;
            let (len, from) = sink.recv_from(&mut data).await.unwrap();
            assert_eq!(Some(from), first);
            assert_eq!(&data[..len], &[130; 1200]);
            drop(full);
            assert_eq!(inner.udp_backlog.available(), available);
        })
        .await
        .unwrap();
    });
    tunnel.stop();
}

#[tokio::test]
async fn a_full_tunnel_queue_never_starts_an_empty_proxy_association() {
    for route in ["hop", "adaptive"] {
        verify_full_proxy_queue(route).await;
    }
}

#[tokio::test]
async fn the_last_tunnel_udp_slot_is_reusable_before_a_retired_worker_is_polled() {
    let peer = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = peer.local_addr().unwrap().port();
    let yaml = format!(
        "mixed-port: 0\nfind-process-mode: off\nproxies: [{{name: hop, type: socks5, server: 127.0.0.1, port: {port}, udp: true}}]\nrules: ['MATCH,hop']\n"
    );
    let options = TunnelOptions { max_udp_flows: 1, ..TunnelOptions::default() };
    let tunnel = Tunnel::start(&yaml, test_dir(), options, None).unwrap();
    let inner = &tunnel.inner;
    let session = inner.session().unwrap();
    let mut state = UdpState::new(inner, mpsc::channel(1).0);
    let packet = |port| UdpIn {
        src: SocketAddr::from(([198, 18, 0, 2], port)),
        dst: "198.51.100.17:443".parse().unwrap(),
        payload: vec![1],
        dscp: 0,
        epoch: inner.udp_epoch().unwrap(),
        reservation: None,
    };
    // Keep the single-threaded executor on this task between transitions.
    // Aborting an association schedules its future for destruction later.
    for port in 51000..51003 {
        let key = packet(port).key();
        let before = tunnel.stats().dropped_inbound;
        handle_datagram(inner, &session, packet(port), &mut state).await;
        assert!(state.relays[&key].proxy.is_some(), "first packet on port {port}");
        assert_eq!(tunnel.stats().dropped_inbound, before);
        handle_datagram(inner, &session, packet(52000), &mut state).await;
        assert_eq!(tunnel.stats().dropped_inbound, before + 1);
        assert_eq!(state.relays.len(), 1);
        assert_eq!(tunnel.stats().udp_flows, 1);
        match port {
            51000 => state.reset(inner),
            51001 => state.expire(inner, tokio::time::Instant::now() + inner.udp_idle()),
            _ => {
                let connection = state.flows.lock().unwrap()[&key].connection.upgrade().unwrap();
                // Drive the close event here. Waking the tunnel's background
                // dispatcher would give two dispatchers the same flow table
                // but only this one owns the relay being tested.
                connection.entry.close_requested.store(true, Ordering::Release);
                state.close_requested(inner);
            }
        }
        assert!(state.relays.is_empty(), "relay on port {port} was not retired");
        assert_eq!(tunnel.stats().udp_flows, 0);
    }
    drop(state);
    tunnel.stop();
}

async fn verify_full_proxy_queue(route: &str) {
    let peer = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = peer.local_addr().unwrap().port();
    let config = format!(
        "mixed-port: 0\nfind-process-mode: off\nproxies: [{{name: hop, type: socks5, server: 127.0.0.1, port: {port}, udp: true}}]\nproxy-groups: [{{name: adaptive, type: smart, proxies: [hop]}}]\nrules: ['MATCH,{route}']\n"
    );
    let tunnel = Tunnel::start(&config, test_dir(), TunnelOptions::default(), None).unwrap();
    let inner = &tunnel.inner;
    let session = inner.session().unwrap();
    let mut state = UdpState::new(inner, mpsc::channel(1).0);
    let blocked: Vec<_> = (0..16)
        .map(|_| inner.udp_backlog.reserve(crate::outbound::udp::MAX_DATAGRAM, false).unwrap())
        .collect();
    let packet = || UdpIn {
        src: "198.18.0.2:51000".parse().unwrap(),
        dst: "198.51.100.17:443".parse().unwrap(),
        payload: vec![1],
        dscp: 0,
        epoch: inner.udp_epoch().unwrap(),
        reservation: None,
    };
    let key = packet().key();
    handle_datagram(inner, &session, packet(), &mut state).await;
    assert_eq!(tunnel.stats().dropped_inbound, 1);
    assert!(!state.relays.contains_key(&key));
    assert_eq!(tunnel.stats().udp_flows, 0);
    assert_eq!(session.connections.len(), 0);
    drop(blocked);
    handle_datagram(inner, &session, packet(), &mut state).await;
    assert_eq!(tunnel.stats().dropped_inbound, 1);
    assert!(state.relays[&key].proxy.is_some());
    assert_eq!(session.connections.len(), 1);
    drop(state);
    tunnel.stop();
}

#[tokio::test]
async fn replacing_a_udp_transport_retires_its_reply_path_and_close_signal() {
    let tunnel = test_tunnel(TunnelOptions::default());
    let inner = &tunnel.inner;
    let session = inner.session().unwrap();
    let key: UdpFlowKey = ("198.18.0.2:51000".parse().unwrap(), "127.0.0.1:53000".parse().unwrap());
    let mut target = route::device_target(&session, key.1, key.0, NetworkKind::Udp, 0, "", Some(key.1.ip()));
    let (plan, rule) = route::decide_udp(session.rule_policy(), &mut target, None, false).await
        .unwrap_or_else(|err| panic!("{}", err.reason));
    let mut state = UdpState::new(inner, mpsc::channel(1).0);
    let (_, id) = state.touch(inner, key, &target, tokio::time::Instant::now()).unwrap();
    let open = || {
        let connection = inner.udp_flows.lock().unwrap().get_mut(&key).unwrap()
            .register(inner, &session, &target, rule, &plan.primary, None);
        udp::ReplySender {
            inner: inner.clone(), flow: key, id, smart: None, fixed: Some(connection),
            counters: session.counters.clone(), epoch: inner.udp_epoch().unwrap(),
        }
    };
    let previous = open();
    let current = open();
    let source = udp::ReplySource::verified(key.1);
    // Both readers refer to the same flow serial. Only the new socket can
    // publish replies or close the current device flow.
    assert!(previous.send(source, b"old"));
    assert_eq!(tunnel.queued(), 0);
    let old = &previous.fixed.as_ref().unwrap().entry;
    assert_eq!(old.download.load(Ordering::Relaxed), 3);
    old.request_close();
    state.close_requested(inner);
    assert!(current.send(source, b"live"));
    assert_eq!(tunnel.queued(), 1);
    assert_eq!(current.fixed.as_ref().unwrap().entry.download.load(Ordering::Relaxed), 4);
    drop(previous);
    drop(current);
    assert_eq!(session.connections.len(), 0);
    let (history, extra) = session.connections.traffic_by_chain();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].download, 7);
    assert_eq!(extra.download, 0);
    tunnel.stop();
}

#[test]
fn reload_keeps_the_engine_running_and_resets_flows() {
    let tunnel = test_tunnel(TunnelOptions::default());
    let warnings = tunnel.reload().expect("reload from the same file");
    assert!(warnings.is_empty(), "{warnings:?}");
    let stats = tunnel.stats();
    assert_eq!(stats.reloads, 1);
    assert_eq!(stats.generation, 1);
    assert_eq!(stats.tcp_flows, 0);
    assert_eq!(stats.udp_flows, 0);
    // The tunnel still answers after the reload.
    let packet = ipv4([198, 18, 0, 2], [93, 184, 216, 34], 47, &[0u8; 8]);
    assert_eq!(
        tunnel.ingest(&packet),
        Ingest::Dropped("unsupported IP protocol")
    );
    tunnel.stop();
}

#[test]
fn sniffer_filters_read_the_latest_rule_provider_snapshot() {
    let dir = test_dir();
    let force_path = dir.join("force.txt");
    let skip_path = dir.join("skip.txt");
    let source_path = dir.join("source.txt");
    std::fs::write(&force_path, "original.test\n").unwrap();
    std::fs::write(&skip_path, "DOMAIN,blocked.test\nIP-CIDR,198.51.100.2/32,no-resolve\n").unwrap();
    std::fs::write(&source_path, "198.18.0.3/32\n").unwrap();
    let yaml = r#"
rule-providers:
  Force: {type: file, behavior: domain, format: text, path: force.txt}
  Skip: {type: file, behavior: classical, format: text, path: skip.txt}
  Source: {type: file, behavior: ipcidr, format: text, path: source.txt}
sniffer:
  enable: true
  sniff: {HTTP: {ports: [80], override-destination: true}, QUIC: {ports: [443]}}
  force-domain: ['rule-set:Force', '+.manual.test']
  skip-domain: ['rule-set:Skip', '*.literal.test']
  skip-src-address: ['192.0.2.0/24', 'rule-set:Source']
  skip-dst-address: ['rule-set:Skip', 'GeoIP:LAN']
"#;
    let tunnel = Tunnel::start(yaml, dir.clone(), TunnelOptions::default(), None).unwrap();
    let session = tunnel.inner.session().unwrap();
    let sniffer = &session.runtime.config.sniffer;
    let rules = &session.runtime.rules;
    let source = "198.18.0.2".parse().unwrap();
    let destination = "198.51.100.1".parse().unwrap();
    let blocked_source = "198.18.0.3".parse().unwrap();
    let blocked_destination = "198.51.100.2".parse().unwrap();
    let wants = |host| sniffer.wants_tcp(host, source, Some(destination), 80, false, rules);
    let wants_quic = |source, destination| sniffer.wants_quic("", source, Some(destination), 443, rules);
    let inspect = |host: &str| {
        let request = format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n");
        sniffer.inspect_tcp(request.as_bytes(), 80, rules)
    };
    assert!(wants("original.test"));
    assert!(!wants("updated.test"));
    assert!(wants("sub.manual.test"));
    assert!(wants_quic(source, destination));
    assert!(!wants_quic(blocked_source, destination));
    assert!(!wants_quic(source, blocked_destination));
    assert!(!wants_quic("192.0.2.123".parse().unwrap(), destination));
    for address in ["127.0.0.1", "224.0.0.1", "0.0.0.0", "::1", "fe80::1"] {
        assert!(!wants_quic(source, address.parse().unwrap()), "GEOIP,LAN should match {address}");
    }
    assert!(!sniffer.wants_tcp("original.test", blocked_source, Some(destination), 80, false, rules));
    assert_eq!(inspect("blocked.test"), crate::sniff::Inspection::Skipped);
    assert_eq!(inspect("one.literal.test"), crate::sniff::Inspection::Skipped);
    assert_eq!(inspect("allowed.test"), crate::sniff::Inspection::Host("allowed.test".into(), true));

    std::fs::write(&force_path, "updated.test\n").unwrap();
    std::fs::write(&skip_path, "DOMAIN,allowed.test\nIP-CIDR,198.51.100.1/32\n").unwrap();
    std::fs::write(&source_path, "198.18.0.2/32\n").unwrap();
    session.runtime.providers.update_rule_provider("Force").unwrap();
    session.runtime.providers.update_rule_provider("Skip").unwrap();
    session.runtime.providers.update_rule_provider("Source").unwrap();
    assert!(!sniffer.wants_tcp("original.test", blocked_source, Some(blocked_destination), 80, false, rules));
    assert!(sniffer.wants_tcp("updated.test", blocked_source, Some(blocked_destination), 80, false, rules));
    assert!(wants_quic(blocked_source, blocked_destination));
    assert!(!wants_quic(source, blocked_destination));
    assert!(!wants_quic(blocked_source, destination));
    assert_eq!(inspect("blocked.test"), crate::sniff::Inspection::Host("blocked.test".into(), true));
    assert_eq!(inspect("allowed.test"), crate::sniff::Inspection::Skipped);
    tunnel.stop();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sniffer_filters_accept_empty_geosite_attribute_matches() {
    let dir = test_dir();
    std::fs::write(
        dir.join("known.yaml"),
        "key: known\ntags:\n  - name: existing\n    rules:\n      - domain: [known.test]\n",
    ).unwrap();
    let config = |filter| format!(
        r#"
mixed-port: 0
sniffer:
  enable: true
  sniff: {{HTTP: {{ports: [80]}}}}
  force-domain: ['geosite:{filter}']
  skip-domain: ['geosite:{filter}']
"#,
    );
    let source = "198.18.0.2".parse().unwrap();
    let destination = "127.0.0.1".parse().unwrap();
    let request = b"GET / HTTP/1.1\r\nHost: known.test\r\n\r\n";
    for (filter, negated) in [("known@missing", false), ("!known@missing", true)] {
        let tunnel = Tunnel::start(&config(filter), dir.clone(), TunnelOptions::default(), None).unwrap();
        let session = tunnel.inner.session().unwrap();
        let sniffer = &session.runtime.config.sniffer;
        let rules = &session.runtime.rules;
        assert_eq!(sniffer.wants_tcp("known.test", source, Some(destination), 80, false, rules), negated);
        let expected = if negated {
            crate::sniff::Inspection::Skipped
        } else {
            crate::sniff::Inspection::Host("known.test".into(), true)
        };
        assert_eq!(sniffer.inspect_tcp(request, 80, rules), expected);
        let (domains, inverted) = session.runtime.providers.geodata().geosite_matcher(filter).unwrap();
        assert!(domains.is_empty());
        assert_eq!(inverted, negated);
        tunnel.stop();
    }
    // Use a readable local bundle to exercise the missing-category error offline.
    std::fs::write(
        dir.join("GeoSite.dat"),
        b"\x0a\x1b\x0a\x07fixture\x12\x10\x08\x03\x12\x0cfixture.test",
    )
    .unwrap();
    for filter in ["unknown@missing", "known/unknown@missing"] {
        let result = Tunnel::start(&config(filter), dir.clone(), TunnelOptions::default(), None);
        let error = result.err().expect("a missing GEOSITE category or tag rejects startup");
        assert!(error.contains(filter), "{error}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sniffer_filters_preserve_explicit_no_destination_override() {
    let dir = test_dir();
    for settings in [
        "override-destination: false\n  sniff: {HTTP: {ports: [80]}}",
        "sniff: {HTTP: {ports: [80], override-destination: false}}",
        "sniff: {HTTP: {override-destination: false}}",
        "override-destination: false\n  sniff: {}\n  sniffing: [HTTP]",
    ] {
        let yaml = format!("sniffer:\n  enable: true\n  {settings}\n");
        let tunnel = Tunnel::start(&yaml, dir.clone(), TunnelOptions::default(), None).unwrap();
        let session = tunnel.inner.session().unwrap();
        let request = b"GET / HTTP/1.1\r\nHost: known.test\r\n\r\n";
        assert_eq!(
            session.runtime.config.sniffer.inspect_tcp(request, 80, &session.runtime.rules),
            crate::sniff::Inspection::Host("known.test".into(), false),
        );
        assert_eq!(
            session.runtime.config.sniffer.inspect_tcp(request, 8080, &session.runtime.rules),
            crate::sniff::Inspection::NoHost,
        );
        tunnel.stop();
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stats_are_serialisable_and_count_the_basics() {
    let tunnel = test_tunnel(TunnelOptions::default());
    let packet = ipv4([198, 18, 0, 2], [93, 184, 216, 34], 47, &[0u8; 8]);
    let _ = tunnel.ingest(&packet);
    let stats = tunnel.stats();
    assert_eq!(stats.in_packets, 1);
    assert_eq!(stats.in_bytes, packet.len() as u64);
    assert_eq!(stats.out_packets, 1);
    assert!(stats.queue_high >= 1);
    tunnel.stop();
}

#[test]
fn tcp_mss_follows_the_tunnel_mtu() {
    let tunnel = test_tunnel(TunnelOptions {
        mtu: 1400,
        ..TunnelOptions::default()
    });
    assert_eq!(tunnel.inner.mss(IpAddr::from([1, 2, 3, 4])), 1360);
    assert_eq!(
        tunnel.inner.mss(IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)),
        1340
    );
    tunnel.stop();
}

#[test]
fn udp_flow_limit_drops_new_flows() {
    let options = TunnelOptions {
        max_udp_flows: 0,
        ..TunnelOptions::default()
    };
    let tunnel = test_tunnel(options);
    let datagram = ipstack::build_udp_packet(
        IpAddr::from([198, 18, 0, 2]),
        IpAddr::from([93, 184, 216, 34]),
        51_000,
        53,
        b"query",
        64,
    )
    .expect("datagram builds");
    // DNS hijack is off here (`dns.enable` is false), so it reaches the UDP
    // task and is refused by the flow limit.
    assert_eq!(tunnel.ingest(&datagram), Ingest::Accepted);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let stats = tunnel.stats();
        if stats.dropped_inbound >= 1 || std::time::Instant::now() > deadline {
            assert!(stats.dropped_inbound >= 1, "{stats:?}");
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    tunnel.stop();
}

#[test]
fn egress_flush_groups_only_ready_packets_in_order() {
    for (count, sizes) in [(0u8, vec![]), (1, vec![1]), (65, vec![32, 32, 1])] {
        let mut calls = Vec::new();
        let mut next = 0;
        emit_ready((0..count).map(|n| vec![n]), |packets| {
            calls.push(packets.len());
            for packet in packets {
                assert_eq!(packet.as_slice(), &[next]);
                next += 1;
            }
        });
        assert_eq!(calls, sizes);
    }
}

#[test]
fn egress_callback_receives_packets() {
    struct Collector(Mutex<Vec<Vec<u8>>>);
    impl PacketSink for Collector {
        fn emit(&self, packet: &[u8]) -> bool {
            self.0.lock().unwrap().push(packet.to_vec());
            true
        }
    }
    let sink = Arc::new(Collector(Mutex::new(Vec::new())));
    let tunnel = Tunnel::start(
        CONFIG,
        PathBuf::from("."),
        TunnelOptions::default(),
        Some(sink.clone()),
    )
    .expect("tunnel starts");
    let packet = ipv4([198, 18, 0, 2], [93, 184, 216, 34], 47, &[0u8; 8]);
    let _ = tunnel.ingest(&packet);
    assert_eq!(sink.0.lock().unwrap().len(), 1);
    assert_eq!(tunnel.queued(), 0, "the callback path does not queue");
    assert_eq!(tunnel.stats().out_packets, 1);
    tunnel.stop();
    tunnel.inner.emit(vec![0x45; 20]);
    assert_eq!(sink.0.lock().unwrap().len(), 1, "the stopped callback is detached");
}

#[test]
fn device_source_addresses_are_kept() {
    // A closed-port RST echoes the device 4-tuple, not a placeholder.
    let tunnel = test_tunnel(TunnelOptions::default());
    let segment = build_segment(
        IpAddr::from([198, 18, 0, 9]),
        IpAddr::from([93, 184, 216, 34]),
        12_345,
        8080,
        7,
        0,
        FLAG_ACK,
        65_535,
        None,
        b"",
    );
    let packet = ipv4(
        [198, 18, 0, 9],
        [93, 184, 216, 34],
        ipstack::IPPROTO_TCP,
        &segment,
    );
    let _ = tunnel.ingest(&packet);
    let mut out = vec![0u8; 4096];
    assert_eq!(tunnel.drain_into(&mut out, 8), 1);
    let length = u32::from_be_bytes([out[0], out[1], out[2], out[3]]) as usize;
    let segment = crate::outbound::tcp::parse_segment(&out[4..4 + length]).expect("RST segment");
    assert_eq!(segment.src, IpAddr::from([93, 184, 216, 34]));
    assert_eq!(segment.src_port, 8080);
    assert_eq!(segment.dst, IpAddr::from([198, 18, 0, 9]));
    assert_eq!(segment.dst_port, 12_345);
    let _ = SocketAddr::from(([198, 18, 0, 9], 12_345));
    tunnel.stop();
}

#[test]
fn blocks_dot_tcp_853_doq_udp_853_and_strict_dns_fail_closed() {
    let tunnel = test_tunnel(TunnelOptions {
        block_dot_doq_853: true,
        dns_fail_closed: true,
        never_direct_dns_ports: true,
        ..TunnelOptions::default()
    });

    // 1) TCP/853 (DoT) is intercepted immediately with RST.
    let syn_853 = build_segment(
        IpAddr::from([198, 18, 0, 2]),
        IpAddr::from([1, 1, 1, 1]),
        40_001,
        853,
        100,
        0,
        FLAG_SYN,
        65_535,
        None,
        b"",
    );
    let tcp_pkt = ipv4([198, 18, 0, 2], [1, 1, 1, 1], ipstack::IPPROTO_TCP, &syn_853);
    assert_eq!(tunnel.ingest(&tcp_pkt), Ingest::Dropped("DoT 853 blocked"));
    let mut out = vec![0u8; 4096];
    assert_eq!(tunnel.drain_into(&mut out, 8), 1);
    let len = u32::from_be_bytes([out[0], out[1], out[2], out[3]]) as usize;
    let rst = crate::outbound::tcp::parse_segment(&out[4..4 + len]).expect("RST for DoT 853");
    assert_ne!(rst.flags & FLAG_RST, 0);

    // 2) UDP/853 (DoQ) is dropped immediately.
    let udp_853 = ipstack::build_udp_packet(
        IpAddr::from([198, 18, 0, 2]),
        IpAddr::from([8, 8, 8, 8]),
        40_002,
        853,
        b"quic-doq",
        64,
    )
    .unwrap();
    assert_eq!(tunnel.ingest(&udp_853), Ingest::Dropped("DoQ 853 blocked"));
    assert_eq!(tunnel.stats().dns_bypass_blocked, 2);

    // 3) UDP/53 with internal DNS disabled (CONFIG has no `dns.enable: true`)
    // must fail closed instead of falling through to direct UDP forwarding.
    let udp_53 = ipstack::build_udp_packet(
        IpAddr::from([198, 18, 0, 2]),
        IpAddr::from([8, 8, 8, 8]),
        40_003,
        53,
        b"\x12\x34\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00",
        64,
    )
    .unwrap();
    assert_eq!(tunnel.ingest(&udp_53), Ingest::Dropped("DNS fail-closed"));
    assert_eq!(tunnel.stats().dns_failures, 1);

    tunnel.stop();
}

#[test]
fn desktop_ipv6_blocking_drops_v6_and_emits_icmpv6_no_route() {
    let tunnel = test_tunnel(TunnelOptions {
        block_ipv6: true,
        ..TunnelOptions::default()
    });
    let udp_v6 = ipstack::build_udp_packet(
        IpAddr::V6("fd00::2".parse().unwrap()),
        IpAddr::V6("2606:4700:4700::1111".parse().unwrap()),
        50_000,
        443,
        b"hello-v6",
        64,
    )
    .unwrap();
    assert_eq!(tunnel.ingest(&udp_v6), Ingest::Dropped("IPv6 disabled"));
    assert_eq!(tunnel.stats().ipv6_blocked, 1);

    let mut out = vec![0u8; 4096];
    assert_eq!(tunnel.drain_into(&mut out, 8), 1);
    let len = u32::from_be_bytes([out[0], out[1], out[2], out[3]]) as usize;
    let reply = ipstack::parse_ip_packet(&out[4..4 + len]).expect("ICMPv6 reply");
    assert_eq!(reply.protocol, ipstack::IPPROTO_ICMPV6);
    assert_eq!(reply.payload[0], 1); // Destination Unreachable
    assert_eq!(reply.payload[1], 0); // No route to destination

    tunnel.stop();
}

#[tokio::test]
async fn never_direct_dns_ports_refuses_direct_53_and_853() {
    let tunnel = test_tunnel(TunnelOptions {
        never_direct_dns_ports: true,
        ..TunnelOptions::default()
    });
    let session = tunnel.inner.session().unwrap();
    for port in [53u16, 853u16] {
        let mut target = route::device_target(
            &session,
            SocketAddr::from(([8, 8, 8, 8], port)),
            SocketAddr::from(([198, 18, 0, 2], 51_000)),
            NetworkKind::Udp,
            0,
            "",
            Some(IpAddr::from([8, 8, 8, 8])),
        );
        let err = route::decide_udp(session.rule_policy(), &mut target, None, true)
            .await
            .err()
            .expect("DIRECT on 53/853 must be refused");
        assert!(err.reason.contains("direct bypass forbidden"), "{}", err.reason);
    }
    tunnel.stop();
}

#[tokio::test]
async fn quic_443_default_drop_and_per_rule_allow_hook() {
    let dir = std::env::temp_dir().join(format!("billow-quic-policy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let yaml = concat!(
        "mixed-port: 0\n",
        "proxies:\n",
        "  - {name: p, type: socks5, server: 127.0.0.1, port: 1, udp: true}\n",
        "rules:\n",
        "  - MATCH,p\n",
    );
    let tunnel = Tunnel::start(
        yaml,
        dir.clone(),
        TunnelOptions {
            drop_quic_by_default: true,
            ..TunnelOptions::default()
        },
        None,
    )
    .expect("tunnel starts");

    // Proxied UDP/443 is dropped by default -> quic_dropped increments.
    let quic_pkt = ipstack::build_udp_packet(
        IpAddr::from([198, 18, 0, 2]),
        IpAddr::from([93, 184, 216, 34]),
        52_000,
        443,
        b"quic-datagram",
        64,
    )
    .unwrap();
    assert_eq!(tunnel.ingest(&quic_pkt), Ingest::Accepted);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tunnel.stats().quic_dropped == 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(tunnel.stats().quic_dropped, 1);

    // Per-rule hook explicitly allowing QUIC overrides default drop.
    tunnel.set_quic_policy_hook(Some(Arc::new(|target, is_proxied| {
        (is_proxied && target.port == 443).then_some(true)
    })));
    let quic_pkt2 = ipstack::build_udp_packet(
        IpAddr::from([198, 18, 0, 2]),
        IpAddr::from([93, 184, 216, 35]),
        52_001,
        443,
        b"quic-allowed",
        64,
    )
    .unwrap();
    assert_eq!(tunnel.ingest(&quic_pkt2), Ingest::Accepted);
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(tunnel.stats().quic_dropped, 1, "allowed QUIC flow must not be dropped");

    tunnel.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn never_direct_dns_ports_strips_direct_backup_candidate() {
    let dir = std::env::temp_dir().join(format!("billow-dns-backup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let yaml = concat!(
        "mixed-port: 0\n",
        "proxies:\n",
        "  - {name: p1, type: socks5, server: 127.0.0.1, port: 1, udp: true}\n",
        "  - {name: p2, type: socks5, server: 127.0.0.1, port: 2, udp: true}\n",
        "  - {name: p-direct, type: direct}\n",
        "proxy-groups:\n",
        "  - name: SmartMix\n",
        "    type: smart\n",
        "    proxies: [p1, DIRECT]\n",
        "rules:\n",
        "  - DST-PORT,5301,p1\n",
        "  - DST-PORT,5302,p2\n",
        "  - DST-PORT,5303,DIRECT\n",
        "  - DST-PORT,5304,p-direct\n",
        "  - MATCH,SmartMix\n",
    );
    let tunnel = Tunnel::start(
        yaml,
        dir.clone(),
        TunnelOptions {
            never_direct_dns_ports: true,
            ..TunnelOptions::default()
        },
        None,
    )
    .expect("tunnel starts");
    let session = tunnel.inner.session().unwrap();

    let candidate_for_port = |port: u16| {
        let session = session.clone();
        async move {
            let mut target = route::device_target(
                &session,
                SocketAddr::from(([8, 8, 8, 8], port)),
                SocketAddr::from(([198, 18, 0, 2], 53_000)),
                NetworkKind::Udp,
                0,
                "",
                Some(IpAddr::from([8, 8, 8, 8])),
            );
            route::decide_udp(session.rule_policy(), &mut target, None, false)
                .await
                .ok()
                .expect("plan resolves")
                .0
                .primary
        }
    };

    let c_p1 = candidate_for_port(5301).await;
    let c_p2 = candidate_for_port(5302).await;
    let c_direct = candidate_for_port(5303).await;
    let c_proto_direct = candidate_for_port(5304).await;

    // 1) Unit check on enforce_dns_port_policy: proxy primary + DIRECT / Protocol::Direct backup.
    for port in [53u16, 853u16] {
        let mut plan_direct_backup = crate::groups::DialPlan {
            primary: c_p1.clone(),
            backup: Some(c_direct.clone()),
        };
        assert!(route::enforce_dns_port_policy(&mut plan_direct_backup, port, true).is_ok());
        assert!(
            plan_direct_backup.backup.is_none(),
            "DIRECT backup must be stripped on protected DNS port {port}"
        );

        let mut plan_proto_direct_backup = crate::groups::DialPlan {
            primary: c_p1.clone(),
            backup: Some(c_proto_direct.clone()),
        };
        assert!(route::enforce_dns_port_policy(&mut plan_proto_direct_backup, port, true).is_ok());
        assert!(
            plan_proto_direct_backup.backup.is_none(),
            "Protocol::Direct proxy backup must be stripped on protected DNS port {port}"
        );

        // Non-DIRECT proxy backup must be preserved.
        let mut proxy_backup_plan = crate::groups::DialPlan {
            primary: c_p1.clone(),
            backup: Some(c_p2.clone()),
        };
        assert!(route::enforce_dns_port_policy(&mut proxy_backup_plan, port, true).is_ok());
        assert!(proxy_backup_plan.backup.is_some());
    }

    // Non-DNS port keeps DIRECT backup intact.
    let mut https_plan = crate::groups::DialPlan {
        primary: c_p1.clone(),
        backup: Some(c_direct.clone()),
    };
    assert!(route::enforce_dns_port_policy(&mut https_plan, 443, true).is_ok());
    assert!(https_plan.backup.is_some());

    // 2) End-to-end Smart group decide_udp on port 53/853 never exposes DIRECT
    // in either primary or backup.
    for port in [53u16, 853u16] {
        let mut target = route::device_target(
            &session,
            SocketAddr::from(([8, 8, 8, 8], port)),
            SocketAddr::from(([198, 18, 0, 2], 53_000)),
            NetworkKind::Udp,
            0,
            "",
            Some(IpAddr::from([8, 8, 8, 8])),
        );
        if let Ok((plan, _)) = route::decide_udp(session.rule_policy(), &mut target, None, true).await {
            assert!(!matches!(plan.primary.selected, crate::groups::Selected::Direct));
            assert!(
                !plan
                    .backup
                    .as_ref()
                    .is_some_and(|b| matches!(b.selected, crate::groups::Selected::Direct)),
                "decide_udp must never return a DIRECT backup for port {port}"
            );
        }
    }

    tunnel.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn quic_443_drops_when_upstream_proxy_does_not_support_udp() {
    let dir = std::env::temp_dir().join(format!("billow-quic-noudp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let yaml = concat!(
        "mixed-port: 0\n",
        "proxies:\n",
        "  - {name: zt, type: zerotier, network: 8056c2e21c000001, udp: true}\n",
        "  - {name: socks-udp, type: socks5, server: 127.0.0.1, port: 1, udp: true}\n",
        "  - {name: socks-tcp, type: socks5, server: 127.0.0.1, port: 2, udp: false}\n",
        "  - {name: http-p, type: http, server: 127.0.0.1, port: 3}\n",
        "proxy-groups:\n",
        "  - name: SmartTcpOnly\n",
        "    type: smart\n",
        "    proxies: [socks-tcp]\n",
        "rules:\n",
        "  - DST-PORT,443,zt\n",
        "  - MATCH,SmartTcpOnly\n",
    );
    let tunnel = Tunnel::start(
        yaml,
        dir.clone(),
        TunnelOptions {
            // Even when QUIC is allowed by policy, an upstream without tunnel UDP
            // transport must hit QuicDecision::DropUdpUnsupported and record both
            // quic_dropped and unsupported_protocols counters.
            drop_quic_by_default: false,
            ..TunnelOptions::default()
        },
        None,
    )
    .expect("tunnel starts");

    // 1) Direct unit check on protocol_supports_udp helper.
    let session = tunnel.inner.session().unwrap();
    for (name, expected) in [
        ("socks-udp", true),
        ("socks-tcp", false),
        ("http-p", false),
        ("zt", false),
    ] {
        let proxy = session
            .runtime
            .config
            .proxies
            .iter()
            .find(|p| p.name == name)
            .expect(name);
        assert_eq!(
            udp::protocol_supports_udp(&proxy.protocol),
            expected,
            "protocol_supports_udp mismatch for {name}"
        );
    }

    // 2) End-to-end forward_routed_udp path: ZeroTier advertises udp_enabled=true
    // at config/group level so it reaches forward_routed_udp, where
    // protocol_supports_udp returns false -> QuicDecision::DropUdpUnsupported.
    let quic_pkt = ipstack::build_udp_packet(
        IpAddr::from([198, 18, 0, 2]),
        IpAddr::from([93, 184, 216, 34]),
        52_100,
        443,
        b"quic-over-non-udp-tunnel-proxy",
        64,
    )
    .unwrap();
    assert_eq!(tunnel.ingest(&quic_pkt), Ingest::Accepted);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tunnel.stats().quic_dropped == 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let stats = tunnel.stats();
    assert_eq!(stats.quic_dropped, 1);
    assert_eq!(stats.unsupported_protocols, 1);

    tunnel.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn quic_443_drops_when_group_disables_udp() {
    let dir = std::env::temp_dir().join(format!("billow-quic-noudp-grp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let yaml = concat!(
        "mixed-port: 0\n",
        "proxies:\n",
        "  - {name: socks-udp, type: socks5, server: 127.0.0.1, port: 1, udp: true}\n",
        "proxy-groups:\n",
        "  - name: NoUdpGroup\n",
        "    type: smart\n",
        "    disable-udp: true\n",
        "    proxies: [socks-udp]\n",
        "rules:\n",
        "  - MATCH,NoUdpGroup\n",
    );
    let tunnel = Tunnel::start(
        yaml,
        dir.clone(),
        TunnelOptions {
            drop_quic_by_default: false,
            ..TunnelOptions::default()
        },
        None,
    )
    .expect("tunnel starts");

    let quic_pkt = ipstack::build_udp_packet(
        IpAddr::from([198, 18, 0, 2]),
        IpAddr::from([93, 184, 216, 36]),
        52_101,
        443,
        b"quic-over-disable-udp-group",
        64,
    )
    .unwrap();
    assert_eq!(tunnel.ingest(&quic_pkt), Ingest::Accepted);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tunnel.stats().quic_dropped == 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let stats = tunnel.stats();
    assert_eq!(stats.quic_dropped, 1);
    assert_eq!(stats.unsupported_protocols, 1);

    tunnel.stop();
    let _ = std::fs::remove_dir_all(&dir);
}
