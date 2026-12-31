use super::*;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::LazyLock;

static CREDENTIALS: LazyLock<Credentials> =
    LazyLock::new(|| Credentials::new("billow-test").unwrap());
const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

#[test]
fn matches_mihomo_alpha_vectors() {
    // Produced by deriveSession, upgrade, sealOn and encodeRepair at 4629332.
    // Fixed public test inputs isolate the transcript from KEM randomness.
    let client = StaticSecret::from([11; 32]);
    let server = PublicKey::from(&StaticSecret::from([17; 32]));
    let transcript = Transcript {
        private: &client,
        peer: &server,
        encapsulation_key: &[7; 1184],
        ciphertext: &[8; 1088],
        kem_secret: &[9; 32],
        client: true,
    };
    let mut wire = Wire::new(
        CREDENTIALS.clone(),
        42,
        0x1019,
        Transport::Native(Mode::Raw),
        transcript,
    )
    .unwrap();
    assert_eq!(
        hex::encode(wire.seal(3, b"Billow").unwrap()),
        "0000002a830000000000000007da91f1f0d1daab344b0e1d2e1a868fa20c94ba1bcb"
    );
    let symbols = [b"Hello".to_vec(), b"Tsubasa".to_vec(), b"FEC".to_vec()];
    assert_eq!(
        hex::encode(encode_repair(&symbols, repair_seed(11), false)),
        "0064b56b630be1a124"
    );
    assert_eq!(
        hex::encode(encode_repair(&symbols, repair_seed(11), true)),
        "002986a3e0f05c6082"
    );
}

fn exchange(mode: Mode) -> (Wire, Wire) {
    let mut client = ClientHandshake::new(CREDENTIALS.clone(), mode).unwrap();
    let mut server = ServerHandshake::new(CREDENTIALS.clone());
    let mut client_wire = None;
    let mut server_wire = None;
    let mut replies = Vec::new();
    let flight = client.flight();
    // Lose one source in each direction. Duplicates must neither create
    // additional sessions nor cause the responder to amplify the replay.
    for request in flight.iter().skip(1) {
        let (packets, wire) = server.receive(LOCAL, request).unwrap().unwrap();
        assert!(server.receive(LOCAL, request).unwrap().is_none());
        if wire.is_some() {
            assert!(server_wire.is_none());
            server_wire = wire;
        }
        replies.extend(packets);
    }
    for response in replies.iter().skip(1).rev() {
        if let Some(wire) = client.receive(response).unwrap() {
            assert!(client_wire.is_none());
            client_wire = Some(wire);
        }
    }
    assert!(client.flight().is_empty());
    let a = client_wire.unwrap();
    let b = server_wire.unwrap();
    assert_eq!(a.id(), b.id());
    assert!(a.supports_udp() && b.supports_udp());
    (a, b)
}

#[test]
fn hybrid_handshake_and_authenticated_traffic_on_each_path() {
    for mode in [Mode::Raw, Mode::Obfs, Mode::Tls] {
        let (mut a, mut b) = exchange(mode);
        for path in [0, 15, 2] {
            let original = a.seal(path, b"hello").unwrap();
            assert_eq!(original.len(), 5 + a.overhead());
            if mode != Mode::Raw {
                assert_eq!(CREDENTIALS.obfs_id(&original), Some(a.id()));
            }
            if mode == Mode::Tls {
                assert_eq!(&original[..3], &TLS_HEADER);
                assert_eq!(original[3..5], ((original.len() - 5) as u16).to_be_bytes());
            }
            let mut bad = original.clone();
            *bad.last_mut().unwrap() ^= 1;
            assert!(b.open(&bad).is_none());
            // A forged high sequence must not advance the replay window.
            bad = original.clone();
            bad[mode.prefix() + 5] ^= 0x40;
            assert!(b.open(&bad).is_none());
            let second = a.seal(path, b"world").unwrap();
            assert_eq!(b.open(&second), Some((path, 1, b"world".to_vec())));
            assert_eq!(b.open(&original), Some((path, 0, b"hello".to_vec())));
            assert!(b.open(&original).is_none());
            let ack = b.seal(path, b"ack").unwrap();
            assert_eq!(a.open(&ack), Some((path, 0, b"ack".to_vec())));
        }
        assert!(a.seal(16, b"packet").is_err());
        assert!(a.seal(0, &[]).is_err());
        a.seq[0] = LIMIT - 1;
        assert!(a.seal(0, b"last").is_ok());
        assert!(a.seal(0, b"exhausted").is_err());
    }
}

#[test]
fn invalid_password_or_mixed_sources_cannot_complete_a_hello() {
    let mut client = ClientHandshake::new(CREDENTIALS.clone(), Mode::Raw).unwrap();
    let mut server = ServerHandshake::new(CREDENTIALS.clone());
    let invalid = Credentials(Arc::new(Keys {
        psk: Zeroizing::new([0; 32]),
        mask: Zeroizing::new([0; 32]),
        quic: quic::DataKeys::new(&[0; 32]),
    }));
    let mut wrong = ServerHandshake::new(invalid);
    let flight = client.flight();
    let first = &flight[0];
    for end in 0..first.len() {
        assert!(server.receive(LOCAL, &first[..end]).unwrap().is_none());
    }
    assert!(server.receive(LOCAL, first).unwrap().unwrap().1.is_none());
    for packet in &flight {
        assert!(wrong.receive(LOCAL, packet).unwrap().is_none());
        assert!(server
            .receive(IpAddr::V6(Ipv6Addr::LOCALHOST), packet)
            .unwrap()
            .is_none());
    }
    let mut wires = Vec::new();
    for packet in client.flight() {
        if let Some((_, Some(wire))) = server.receive(LOCAL, &packet).unwrap() {
            wires.push(wire);
        }
    }
    // Further parity can still finish the original exchange.
    if wires.is_empty() {
        for packet in client.flight() {
            if let Some((_, Some(wire))) = server.receive(LOCAL, &packet).unwrap() {
                wires.push(wire);
            }
        }
    }
    assert_eq!(wires.len(), 1);
}

#[test]
fn replay_bitmap_accepts_late_packets_once_until_the_window_moves() {
    let mut window = Replay::new();
    assert!(window.accept(0));
    assert!(window.accept(WINDOW));
    assert!(!window.accept(0));
    assert!(window.accept(1));
    assert!(!window.accept(1));
    assert!(window.accept(WINDOW - 1));
    assert!(!window.accept(WINDOW));
    assert!(window.accept(WINDOW * 4 + 1));
    assert!(window.accept(WINDOW * 4));
    assert!(!window.accept(WINDOW * 3 + 1));
}

#[test]
fn quic_look_interleaved_initials_and_bidirectional_data() {
    for browser in [false, true] {
        let mut client =
            ClientHandshake::quic(CREDENTIALS.clone(), "edge.example.com", browser).unwrap();
        let mut server = ServerHandshake::new(CREDENTIALS.clone());
        let mut flight = client.flight();
        assert_eq!(flight.len(), 2);
        assert!(flight.iter().all(|packet| packet.len() == 1250));
        let mut bad = flight[0].clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(server.receive(LOCAL, &bad).unwrap().is_none());
        assert!(server
            .receive(LOCAL, &flight.pop().unwrap())
            .unwrap()
            .is_none());
        let retry = client.flight();
        let (mut response, server) = server.receive(LOCAL, &retry[0]).unwrap().unwrap();
        let mut b = server.unwrap();
        let mut last = response.pop().unwrap();
        assert!(client.receive(&last).unwrap().is_none());
        let mut a = client.receive(&response.pop().unwrap()).unwrap().unwrap();
        *last.last_mut().unwrap() ^= 1;
        assert!(client.receive(&last).unwrap().is_none());
        assert_eq!(client.take_finish().len(), 3);
        assert!(client.take_finish().is_empty());
        assert_eq!(a.id(), b.id());
        assert!(a.supports_udp() && b.supports_udp());
        let request = a.seal(0, b"query").unwrap();
        assert_eq!(request.len(), a.overhead() + 5);
        assert_eq!(CREDENTIALS.quic_id(&request), Some(a.id()));
        for offset in [0, 2, 12, 22, request.len() - 1] {
            let mut bad = request.clone();
            bad[offset] ^= 0x80;
            assert!(b.open(&bad).is_none());
        }
        assert_eq!(b.open(&request), Some((0, 0, b"query".to_vec())));
        assert!(b.open(&request).is_none());
        let reply = b.seal(0, b"answer").unwrap();
        assert_eq!(reply.len(), b.overhead() + 6);
        assert_eq!(a.open(&reply), Some((0, 0, b"answer".to_vec())));
    }
}

#[test]
fn quic_look_requires_valid_dns_names() {
    for name in ["localhost", "a.b", "a-b.com"] {
        assert!(valid_look_name(name));
    }
    for name in [
        "",
        "127.0.0.1",
        "::1",
        "-a.test",
        "bad-.test",
        "invalid..test",
        "site.test:53",
        "x/y",
    ] {
        assert!(!valid_look_name(name));
    }
}

#[test]
fn rejects_stale_malformed_and_incompatible_authenticated_hellos() {
    let hello = |timestamp: u64, versions: [u8; 2], caps: u64| {
        let mut bytes = timestamp.to_be_bytes().to_vec();
        bytes.extend([1, 2, versions[0], versions[1], 2, 8]);
        bytes.extend(caps.to_le_bytes());
        bytes
    };
    let now = handshake::now_seconds();
    let versions = [2, 2];
    let valid = hello(now, versions, CAPS);
    assert_eq!(handshake::fields(&valid, false).unwrap().caps, CAPS);
    for malformed in [
        hello(now - 121, versions, CAPS),
        hello(now + 3600, versions, CAPS),
        hello(now, [1, 1], CAPS),
        hello(now, [3, 4], CAPS),
        hello(now, versions, CAPS & !CAP_STREAM),
        hello(now, versions, CAPS & !CAP_PQ),
        [valid.as_slice(), &[5, 20, 0]].concat(),
        [valid.as_slice(), &[5, 0, 5, 0]].concat(),
        [valid.as_slice(), &[3, 1, 1]].concat(),
    ] {
        assert!(handshake::fields(&malformed, false).is_err());
    }
    for end in 0..valid.len() {
        assert!(handshake::fields(&valid[..end], false).is_err());
    }
}

#[test]
fn rejects_quic_handshake_with_another_password_or_modified_reply() {
    let mut client = ClientHandshake::quic(CREDENTIALS.clone(), "", false).unwrap();
    let mut server = ServerHandshake::new(CREDENTIALS.clone());
    let mut wrong = ServerHandshake::new(Credentials(Arc::new(Keys {
        psk: Zeroizing::new([9; 32]),
        mask: Zeroizing::new([8; 32]),
        quic: quic::DataKeys::new(&[9; 32]),
    })));
    let mut response = Vec::new();
    for packet in client.flight() {
        assert!(wrong.receive(LOCAL, &packet).unwrap().is_none());
        if let Some((packets, _)) = server.receive(LOCAL, &packet).unwrap() {
            response = packets;
        }
    }
    assert_eq!(response.len(), 2);
    assert!(client.receive(&response[0]).unwrap().is_none());
    let mut bad = response[1].clone();
    bad[500] ^= 1;
    assert!(client.receive(&bad).unwrap().is_none());
    assert!(client.take_finish().is_empty());
    assert!(client.receive(&response[1]).unwrap().is_some());
}

#[test]
fn unnegotiated_udp_is_unavailable() {
    let a = StaticSecret::from([15; 32]);
    let b = PublicKey::from(&StaticSecret::from([33; 32]));
    let transcript = Transcript {
        private: &a,
        peer: &b,
        encapsulation_key: &[9; 1184],
        ciphertext: &[7; 1088],
        kem_secret: &[1; 32],
        client: true,
    };
    let wire = Wire::new(
        CREDENTIALS.clone(),
        23,
        CAPS & !CAP_DATAGRAM,
        Transport::Native(Mode::Raw),
        transcript,
    )
    .unwrap();
    assert!(!wire.supports_udp());
}

#[test]
fn full_listener_allows_repairs_for_an_established_session_only() {
    let mut server = ServerHandshake::new(CREDENTIALS.clone());
    let mut a = ClientHandshake::new(CREDENTIALS.clone(), Mode::Raw).unwrap();
    let mut b = ClientHandshake::new(CREDENTIALS.clone(), Mode::Raw).unwrap();
    let mut count = 0;
    let mut recovery = 0;
    for packet in a.flight() {
        let Some((packets, wire)) = server.receive_limited(LOCAL, &packet, count == 0).unwrap()
        else {
            continue;
        };
        if wire.is_some() {
            count += 1;
        } else if count > 0 {
            recovery += packets.len();
        }
    }
    assert_eq!(count, 1);
    assert!(recovery > 0);
    let flight = b.flight();
    assert!(server.receive(LOCAL, &flight[0]).unwrap().is_some());
    for packet in &flight[1..] {
        assert!(server
            .receive_limited(LOCAL, packet, false)
            .unwrap()
            .is_none());
    }
    // No pieces of a second handshake were consumed while at capacity.
    assert!(flight[1..].iter().any(|p| server
        .receive(LOCAL, p)
        .unwrap()
        .is_some_and(|(_, w)| w.is_some())));
}
