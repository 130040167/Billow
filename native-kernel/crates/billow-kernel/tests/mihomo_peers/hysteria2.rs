//! Exercise the authenticated Rust listener with Rust and Mihomo Alpha clients.
use super::*;

const MODES: [&str; 4] = [
    "",
    ", obfs: salamander, obfs-password: test-obfs",
    ", obfs: gecko, obfs-password: test-obfs",
    ", obfs: webrtc, obfs-password: test-obfs",
];

fn server_config(port: u16, mode: &str) -> String {
    let options = format!(", users: {{alice: {HYSTERIA2_PASSWORD}, bob: blocked}}, certificate: cert.pem, private-key: key.pem, udp-mtu: 900{mode}");
    format!(
        "listeners:\n{}rules:\n  - 'AND,((IN-TYPE,HYSTERIA2),(IN-NAME,in-hysteria2),(IN-USER,alice)),DIRECT'\n  - MATCH,REJECT\n",
        listener("hysteria2", port, &options),
    )
}

fn server(port: u16, mode: &str) -> Kernel {
    Kernel::start_from_yaml(&server_config(port, mode), cert_dir(), Limits::default())
        .unwrap()
        .0
}

fn proxy(port: u16, mode: &str, pass: &str) -> String {
    format!("  - {{name: p0, type: hysteria2, server: 127.0.0.1, port: {port}, password: {pass}, skip-cert-verify: true, udp: true{mode}}}\n")
}

fn exchange(addr: SocketAddr) {
    let sink = Sink::start();
    let target = format!("127.0.0.1:{}", sink.port);
    let marker = "rust-hysteria2-inbound";
    let (status, mut response, stream) =
        connect_keep(addr, &target, format!("{marker}\r\n\r\n").as_bytes());
    assert!(status.starts_with("HTTP/1.1 200"), "{status:?}");
    let mut stream = stream.unwrap();
    let ack = b"HTTP/1.1 200 Connection Established\r\n\r\nsink-ack";
    let read = response.len();
    response.resize(ack.len(), 0);
    stream.read_exact(&mut response[read..]).unwrap();
    assert_eq!(response, ack);
    expect_marker("hysteria2-inbound", &sink, marker);

    let (_control, relay) = udp_associate(addr);
    let udp = common::bind_loopback_udp();
    let echo = UdpEcho::start();
    let dest = SocketAddr::from(([127, 0, 0, 1], echo.port));
    for len in [7, 3000, 32] {
        let data: Vec<u8> = (0..len).map(|n| (n % 251) as u8).collect();
        let result = common::udp_exchange(&udp, relay, dest, &data, Duration::from_secs(6));
        assert!(
            result.as_deref() == Some(&data[..]),
            "UDP exchange failed for {len} bytes"
        );
    }
    close_gracefully(stream);
}

#[test]
fn rust_client_matches_named_user_and_transports_fragmented_udp() {
    install_kernel_log();
    for mode in MODES {
        eprintln!("Rust → Rust Hysteria2 {mode}");
        let port = free_port();
        let _server = server(port, mode);
        let (client, _) = start_kernel(&proxy(port, mode, HYSTERIA2_PASSWORD));
        exchange(client.proxy);
    }
}

#[test]
fn rejected_users_and_wrong_password_never_reach_a_destination() {
    install_kernel_log();
    let port = free_port();
    let _server = server(port, MODES[3]);
    let sink = Sink::start();
    let echo = UdpEcho::start();
    for pass in ["wrong", "blocked"] {
        let (client, _) = start_kernel(&proxy(port, MODES[3], pass));
        let target = format!("127.0.0.1:{}", sink.port);
        let (_, data) = connect(client.proxy, &target, b"must not arrive\r\n\r\n");
        assert!(data.is_empty());
        let (_control, relay) = udp_associate(client.proxy);
        let dest = SocketAddr::from(([127, 0, 0, 1], echo.port));
        assert!(udp_datagram_with_budget(
            relay,
            dest,
            b"must not arrive",
            Duration::from_millis(400)
        )
        .is_none());
    }
    assert_eq!(sink.accepted.load(Ordering::Relaxed), 0);
    assert!(echo.received().is_empty());
}

#[test]
#[ignore = "requires MIHOMO_ALPHA"]
fn alpha_client_matches_named_user_and_transports_fragmented_udp() {
    let Some(bin) = std::env::var_os("MIHOMO_ALPHA") else {
        return skip("hysteria2-inbound", "set MIHOMO_ALPHA");
    };
    install_kernel_log();
    // The 4629332 CLI starts the QUIC reader before WebRTC has finished
    // reading its handshake. The separate Go fixture exercises that mode.
    for &mode in &MODES[..3] {
        eprintln!("Alpha → Rust Hysteria2 {mode}");
        let port = free_port();
        let _server = server(port, mode);
        let probe = free_port();
        let mixed = free_port();
        let node = proxy(port, mode, HYSTERIA2_PASSWORD);
        let config = format!("port: {probe}\nmixed-port: {mixed}\nlog-level: debug\nproxies:\n{node}rules: ['IN-PORT,{probe},DIRECT','MATCH,p0']\n");
        let peer = spawn_mihomo(
            bin.clone().into(),
            cert_dir().unwrap(),
            config,
            probe,
            &[mixed],
        )
        .unwrap();
        let result =
            std::panic::catch_unwind(|| exchange(SocketAddr::from(([127, 0, 0, 1], mixed))));
        if let Err(error) = result {
            eprintln!("{}", peer.log());
            std::panic::resume_unwind(error);
        }
    }
}

#[test]
#[ignore = "requires Go and a Mihomo Alpha checkout via MIHOMO_ALPHA_SOURCE"]
fn alpha_webrtc_transport_authenticates_and_relays_tcp_and_fragmented_udp() {
    let Some(dir) = std::env::var_os("MIHOMO_ALPHA_SOURCE") else {
        return skip("hysteria2-webrtc-inbound", "set MIHOMO_ALPHA_SOURCE");
    };
    install_kernel_log();
    let port = free_port();
    let _server = server(port, MODES[3]);
    let sink = Sink::start();
    let echo = UdpEcho::start();
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/mihomo_peers/hysteria2_webrtc.go");
    let status = Command::new("go")
        .current_dir(dir)
        .arg("run")
        .arg("-mod=readonly")
        .arg(fixture)
        .args([
            port.to_string(),
            sink.port.to_string(),
            echo.port.to_string(),
        ])
        .status()
        .expect("run Mihomo WebRTC peer");
    assert!(status.success());
    expect_marker("hysteria2-webrtc-inbound", &sink, "go-webrtc-tcp");
    assert_eq!(
        echo.received(),
        [(0..3000).map(|n| (n % 251) as u8).collect::<Vec<_>>()]
    );
}

#[test]
fn listener_rejects_missing_tls_and_invalid_transport_options() {
    for opts in [
        "users: {alice: secret-value}",
        "users: {alice: secret-value}, certificate: cert.pem",
        "users: {alice: secret-value}, client-auth-type: invalid",
        "users: {alice: secret-value}, udp: false",
        "users: {alice: secret-value}, network: [tcp]",
    ] {
        let config = format!(
            "listeners:\n{}",
            listener("hysteria2", 0, &format!(", {opts}"))
        );
        let err = billow_kernel::load_config(&config, "hy2.yaml")
            .expect_err("invalid listener")
            .to_string();
        assert!(!err.contains("secret-value"), "credential leaked");
    }
}

#[test]
fn client_certificate_is_required_before_user_authentication() {
    let port = free_port();
    let _server = server(port, ", client-auth-type: require-any");
    let (unauthenticated, _) = start_kernel(&proxy(port, "", HYSTERIA2_PASSWORD));
    let sink = Sink::start();
    let target = format!("127.0.0.1:{}", sink.port);
    let (status, _) = connect(unauthenticated.proxy, &target, b"must not arrive\r\n\r\n");
    assert_eq!(status, "HTTP/1.1 502 Bad Gateway");
    assert_eq!(sink.accepted.load(Ordering::Relaxed), 0);
    let certs = cert_dir().unwrap();
    let identity = format!(
        ", certificate: '{}', private-key: '{}'",
        certs.join("cert.pem").display(),
        certs.join("key.pem").display()
    );
    let (client, _) = start_kernel(&proxy(port, &identity, HYSTERIA2_PASSWORD));
    exchange(client.proxy);
}

#[test]
fn listener_reload_replaces_webrtc_sessions_and_credentials_on_the_same_port() {
    let port = free_port();
    let server = server(port, MODES[3]);
    let (before, _) = start_kernel(&proxy(port, MODES[3], HYSTERIA2_PASSWORD));
    exchange(before.proxy);
    let config = server_config(port, MODES[3]).replace(HYSTERIA2_PASSWORD, "replacement");
    server.reload(&config).unwrap();
    let (after, _) = start_kernel(&proxy(port, MODES[3], "replacement"));
    exchange(after.proxy);
    let (stale, _) = start_kernel(&proxy(port, MODES[3], HYSTERIA2_PASSWORD));
    let sink = Sink::start();
    let target = format!("127.0.0.1:{}", sink.port);
    let (status, _) = connect(stale.proxy, &target, b"must not arrive\r\n\r\n");
    assert_eq!(status, "HTTP/1.1 502 Bad Gateway");
    assert_eq!(sink.accepted.load(Ordering::Relaxed), 0);
}

// Exercise the real QUIC teardown path with a single permitted carrier.
// wait_idle ensures the authenticated close reaches the server before reuse.
fn authenticate_from(target: SocketAddr, source: std::net::UdpSocket, password: &str) -> u16 {
    use billow_kernel::{
        keys::Secret,
        outbound::{h3, quic, tls::ClientTls},
        proxies::TlsSettings,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let deadline = Duration::from_secs(4);
        tokio::time::timeout(deadline, async {
            let mut options = quic::QuicOptions::new(vec!["h3".into()]);
            options.obfs = Some(quic::Obfs::WebRtc(Secret::new("test-obfs")));
            options.datagrams = true;
            let tls = TlsSettings {
                skip_cert_verify: true,
                ..Default::default()
            };
            let (connection, endpoint) = quic::connect_over_socket(
                source,
                target,
                "localhost",
                &tls,
                &ClientTls::new(&[]),
                &options,
                deadline,
            )
            .await
            .unwrap();
            let session = h3::Session::open(connection.clone(), endpoint.clone())
                .await
                .unwrap();
            let response = session
                .request(&[
                    (":method", "POST"),
                    (":scheme", "https"),
                    (":authority", "hysteria"),
                    (":path", "/auth"),
                    ("hysteria-auth", password),
                ])
                .await
                .unwrap();
            connection.close(0u32.into(), b"done");
            endpoint.wait_idle().await;
            response.status
        })
        .await
        .expect("WebRTC carrier did not complete")
    })
}

fn single_carrier_server() -> (Kernel, SocketAddr) {
    let port = free_port();
    let server = Kernel::start_from_yaml(
        &server_config(port, MODES[3]),
        cert_dir(),
        Limits {
            max_sessions: 1,
            ..Limits::default()
        },
    )
    .unwrap()
    .0;
    (server, SocketAddr::from(([127, 0, 0, 1], port)))
}

#[test]
fn webrtc_short_connections_release_their_source_port_after_auth_failure() {
    let (_server, target) = single_carrier_server();
    // More than max_sessions + 8 distinct ports must not exhaust the table.
    for _ in 0..10 {
        assert_eq!(
            authenticate_from(target, common::bind_loopback_udp(), "wrong"),
            404
        );
    }
    assert_eq!(
        authenticate_from(target, common::bind_loopback_udp(), HYSTERIA2_PASSWORD),
        233
    );
}

#[test]
fn webrtc_short_connections_can_reconnect_on_the_same_and_fresh_ports() {
    let (_server, target) = single_carrier_server();
    let source = common::bind_loopback_udp();
    for _ in 0..3 {
        assert_eq!(
            authenticate_from(target, source.try_clone().unwrap(), HYSTERIA2_PASSWORD),
            233
        );
    }
    for _ in 0..10 {
        assert_eq!(
            authenticate_from(target, common::bind_loopback_udp(), HYSTERIA2_PASSWORD),
            233
        );
    }
}
