//! Naive routing is checked against a local Rust listener by default. The two
//! opt-in tests replace one end at a time with the actual Mihomo binary.
use super::*;

const USERS: &str = "users: [{username: alice, password: secret}]";
const AUTH: &str = "Proxy-Authorization: Basic YWxpY2U6c2VjcmV0\r\n";

fn rust_listener(tls: Option<&Identity>) -> Kernel {
    let dir = tls.map(|identity| identity.0.clone());
    let tls = tls.map_or("", |_| {
        ", network: [tcp, udp], certificate: cert.pem, private-key: key.pem, congestion-controller: bbr, bbr-profile: standard, cwnd: 32"
    });
    let config = format!(
        "listeners:\n{}rules:\n  - 'AND,((IN-TYPE,NAIVE),(IN-NAME,in-naive),(IN-USER,alice)),DIRECT'\n  - MATCH,REJECT\n",
        listener("naive", 0, &format!(", {USERS}{tls}")),
    );
    Kernel::start_from_yaml(&config, dir, Limits::default())
        .unwrap()
        .0
}

fn accept_peer(sink: &std::net::TcpListener) -> TcpStream {
    sink.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        match sink.accept() {
            Ok((peer, _)) => {
                peer.set_nonblocking(false).unwrap();
                return peer;
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("no inbound connection reached the target: {error}"),
        }
    }
}

fn connect_h1(
    addr: SocketAddr,
    method: &str,
    target: &str,
    headers: &str,
    first: &[u8],
) -> (TcpStream, String) {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut wire =
        format!("{method} {target} HTTP/1.1\r\nHost: {target}\r\n{headers}\r\n").into_bytes();
    wire.extend_from_slice(first);
    stream.write_all(&wire).unwrap();
    let mut response = Vec::new();
    while !response.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        response.push(byte[0]);
        assert!(response.len() < 4096);
    }
    (
        stream,
        String::from_utf8(response).unwrap().to_ascii_lowercase(),
    )
}

#[test]
fn listener_requires_a_unique_nonempty_user_and_tls_for_quic() {
    for extra in [
        "users: []",
        "users: [{username: '', password: p}]",
        "users: [{username: 'a:b', password: p}]",
        "users: [{username: a, password: p}, {username: a, password: p}]",
        "users: [{username: a, password: p}], network: [udp]",
        "users: [{username: a, password: p}], network: [bogus]",
        "users: [{username: a, password: p}], client-auth-type: bogus",
        "users: [{username: a, password: p}], certificate: missing",
        "users: [{username: a, password: p}], congestion-controller: bogus",
        "users: [{username: a, password: p}], cwnd: -3",
        "users: [{username: a, password: p}], bbr-profile: invalid",
    ] {
        let config = format!(
            "listeners:\n{}",
            listener("naive", 0, &format!(", {extra}"))
        );
        assert!(
            billow_kernel::load_config(&config, "naive.yaml").is_err(),
            "{extra}"
        );
    }
    assert!(
        billow_kernel::load_config("listeners: [{name: n, type: naive}]", "naive.yaml").is_err()
    );
}

#[test]
fn authentication_padding_preamble_and_invalid_authorities_precede_dialing() {
    let server = rust_listener(None);
    let sink = common::bind_loopback();
    sink.set_nonblocking(true).unwrap();
    let addr = server.listen_addr();
    let target = sink.local_addr().unwrap().to_string();
    for (header, expected) in [
        ("".to_owned(), 407),
        ("Authorization: Basic YWxpY2U6c2VjcmV0\r\n".into(), 407),
        ("Proxy-Authorization: Basic YWxpY2U6YmFk\r\n".into(), 407),
        (format!("{AUTH}{AUTH}"), 407),
        (format!("{AUTH}Padding-Type-Request: 2, 1\r\n"), 400),
        (format!("{AUTH}Content-Length: 1\r\n"), 400),
        (format!("{AUTH}Transfer-Encoding: chunked\r\n"), 400),
    ] {
        let (_, response) = connect_h1(addr, "CONNECT", &target, &header, &[]);
        assert!(
            response.starts_with(&format!("http/1.1 {expected}")),
            "{response}"
        );
        if expected == 407 {
            assert!(response.contains("proxy-authenticate: basic realm=\"naive\""));
        }
    }
    for bad in [
        "user@foo:80",
        "http://foo:80",
        "[foo]:90",
        "foo:0",
        "foo:65536",
        "a:80/path",
    ] {
        let (_, response) = connect_h1(addr, "CONNECT", bad, AUTH, &[]);
        assert!(response.starts_with("http/1.1 400"), "{response}");
    }
    let (_, home) = connect_h1(addr, "GET", "/", "", &[]);
    assert!(home.starts_with("http/1.1 404"));
    let (_, preamble) = connect_h1(
        addr,
        "CONNECT",
        "preamble:0",
        &format!("{AUTH}Padding-Type-Request: 1, 0\r\n"),
        &[],
    );
    assert!(preamble.starts_with("http/1.1 200"));
    assert!(preamble.contains("padding-type-reply: 1\r\n"));
    assert!(preamble.contains("padding: "));
    assert!(preamble.contains("content-length: 0"));
    assert_eq!(
        sink.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn fast_open_preserves_legacy_padding_and_explicit_raw_mode() {
    let server = rust_listener(None);
    let addr = server.listen_addr();
    for legacy in [true, false] {
        let sink = common::bind_loopback();
        let target = sink.local_addr().unwrap().to_string();
        let wire: &[u8] = if legacy { b"\0\x03\x02abc\0\0" } else { b"abc" };
        let mode = if legacy {
            ""
        } else {
            "Padding-Type-Request: 0, 1\r\n"
        };
        let (mut stream, response) = connect_h1(
            addr,
            "CONNECT",
            &target,
            &format!("{AUTH}Padding: old\r\n{mode}"),
            wire,
        );
        assert!(response.starts_with("http/1.1 200"), "{response}");
        assert_eq!(response.contains("padding: "), legacy);
        assert_eq!(response.contains("padding-type-reply: 0"), !legacy);
        let mut peer = accept_peer(&sink);
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut buf = [0; 3];
        peer.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"abc");
        peer.write_all(b"xyz").unwrap();
        if legacy {
            stream.read_exact(&mut buf).unwrap();
            assert_eq!(&buf[..2], &[0, 3]);
        }
        stream.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"xyz");
    }
}

struct Identity(PathBuf);

impl Identity {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("billow-naive-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let identity = Self(dir);
        let status = Command::new("openssl")
            .current_dir(&identity.0)
            .args([
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-days",
                "1",
                "-subj",
                "/CN=localhost",
                "-addext",
                "subjectAltName=DNS:localhost,DNS:naive.invalid,IP:127.0.0.1",
                "-addext",
                "basicConstraints=critical,CA:FALSE",
                "-out",
                "cert.pem",
                "-keyout",
                "key.pem",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        identity
    }
}

impl Drop for Identity {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn proxy(port: u16, protocol: &str, version: u8, identity: Option<&Identity>) -> String {
    let ca = identity
        .map(|identity| {
            let pem = std::fs::read_to_string(identity.0.join("cert.pem")).unwrap();
            format!(
                ", ca: {}, sni: localhost",
                serde_json::to_string(&pem).unwrap()
            )
        })
        .unwrap_or_default();
    format!("  - {{name: p0, type: naive, server: 127.0.0.1, port: {port}, protocol: {protocol}, username: alice, password: secret, udp: true, udp-over-tcp: true, udp-over-tcp-version: {version}{ca}}}\n")
}

fn exercise(tcp: SocketAddr, socks: SocketAddr) {
    let sink = common::bind_loopback();
    let target = sink.local_addr().unwrap();
    let (mut stream, response) = connect_h1(tcp, "CONNECT", &target.to_string(), "", b"probe");
    assert!(response.starts_with("http/1.1 200"), "{response}");
    let mut peer = accept_peer(&sink);
    peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut first = [0; 5];
    peer.read_exact(&mut first).unwrap();
    assert_eq!(&first, b"probe");
    for i in 0..12 {
        let mut buf = [0; 512];
        stream.write_all(&[i; 512]).unwrap();
        peer.read_exact(&mut buf).unwrap();
        assert_eq!(buf, [i; 512]);
        peer.write_all(&[i + 1; 512]).unwrap();
        stream.read_exact(&mut buf).unwrap();
        assert_eq!(buf, [i + 1; 512]);
    }
    exercise_uot(socks);
}

fn exercise_uot(socks: SocketAddr) {
    let echo = UdpEcho::start();
    let target = SocketAddr::from(([127, 0, 0, 1], echo.port));
    let (_control, relay) = udp_associate(socks);
    let payload = b"naive-uot";
    let response = udp_datagram_with_budget(relay, target, payload, Duration::from_secs(6));
    assert_eq!(response.as_deref(), Some(payload.as_slice()));
    assert_eq!(echo.received(), [payload.to_vec()]);
}

#[test]
fn rust_http1_http2_http3_and_both_uot_versions_pass_the_same_rules() {
    let identity = Identity::new();
    for protocol in ["http", "https", "quic"] {
        let tls = (protocol != "http").then_some(&identity);
        let mut server = rust_listener(tls);
        for version in [1, 2] {
            eprintln!("Naive {protocol} UoT {version}");
            let (client, _) =
                start_kernel(&proxy(server.listen_addr().port(), protocol, version, tls));
            exercise(client.proxy, client.proxy);
        }
        server.stop().unwrap();
    }
}

#[test]
#[ignore = "needs Mihomo v1.19.36+ via KC_MIHOMO_BIN"]
fn rust_outbound_to_mihomo_listener() {
    let Some(bin) = mihomo_bin() else {
        return skip("naive", "set KC_MIHOMO_BIN");
    };
    let identity = Identity::new();
    for protocol in ["http", "https", "quic"] {
        let port = free_port();
        let tls = (protocol != "http").then_some(&identity);
        let settings = if tls.is_some() {
            ", network: [tcp, udp], certificate: CERT, private-key: KEY"
        } else {
            ""
        };
        let listener = listener("naive", port, &format!(", {USERS}{settings}"));
        let _peer = start_mihomo(
            bin.clone(),
            identity.0.clone(),
            free_port(),
            &listener,
            "MATCH,DIRECT",
            None,
        )
        .unwrap();
        for version in [1, 2] {
            eprintln!("Rust → Mihomo {protocol} UoT {version}");
            let (client, _) = start_kernel(&proxy(port, protocol, version, tls));
            exercise(client.proxy, client.proxy);
        }
    }
}

#[test]
#[ignore = "needs a Naive-enabled Mihomo via KC_MIHOMO_BIN"]
fn mihomo_outbound_to_rust_listener() {
    let Some(bin) = mihomo_bin() else {
        return skip("naive", "set KC_MIHOMO_BIN");
    };
    let identity = Identity::new();
    for protocol in ["http", "https", "quic"] {
        let tls = (protocol != "http").then_some(&identity);
        let server = rust_listener(tls);
        for version in [1, 2] {
            eprintln!("Mihomo → Rust {protocol} UoT {version}");
            let probe = free_port();
            let mixed = free_port();
            let proxy = proxy(server.listen_addr().port(), protocol, version, tls);
            let config = format!("port: {probe}\nmixed-port: {mixed}\nlog-level: debug\nproxies:\n{proxy}rules: ['IN-PORT,{probe},DIRECT','MATCH,p0']\n");
            let _peer =
                spawn_mihomo(bin.clone(), identity.0.clone(), config, probe, &[mixed]).unwrap();
            let client = SocketAddr::from(([127, 0, 0, 1], mixed));
            exercise(client, client);
        }
    }
}

#[test]
fn uot_v2_connected_mode_uses_one_target_and_length_only_frames() {
    let server = rust_listener(None);
    let echo = UdpEcho::start();
    let mut request = vec![1, 1, 127, 0, 0, 1];
    request.extend_from_slice(&echo.port.to_be_bytes());
    request.extend_from_slice(b"\x00\x04ping");
    let (mut stream, response) = connect_h1(
        server.listen_addr(),
        "CONNECT",
        "sp.v2.udp-over-tcp.arpa:0",
        AUTH,
        &request,
    );
    assert!(response.starts_with("http/1.1 200"));
    let mut buf = [0; 6];
    stream.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"\0\x04ping");
    stream.write_all(b"\x00\x04pong").unwrap();
    stream.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"\0\x04pong");
    assert_eq!(echo.received(), [b"ping", b"pong"]);
}

#[tokio::test]
async fn http2_authenticates_each_connect_and_preserves_the_read_half_after_fin() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::timeout;
    let identity = Identity::new();
    let server = rust_listener(Some(&identity));
    let mut roots = rustls::RootCertStore::empty();
    let pem = std::fs::read(identity.0.join("cert.pem")).unwrap();
    let cert = rustls_pemfile::certs(&mut pem.as_slice())
        .next()
        .unwrap()
        .unwrap();
    roots.add(cert).unwrap();
    let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    tls.alpn_protocols = vec![b"h2".to_vec()];
    let connector = tokio_rustls::TlsConnector::from(Arc::new(tls));
    let tcp = tokio::net::TcpStream::connect(server.listen_addr())
        .await
        .unwrap();
    let stream = connector
        .connect("localhost".try_into().unwrap(), tcp)
        .await
        .unwrap();
    assert_eq!(stream.get_ref().1.alpn_protocol(), Some(b"h2".as_slice()));
    let (mut sender, connection) = h2::client::handshake(stream).await.unwrap();
    let driver = tokio::spawn(connection);
    let sink = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target = sink.local_addr().unwrap();
    timeout(Duration::from_secs(8), async {
        let request = |good: bool| {
            let mut builder = http::Request::builder()
                .method("CONNECT")
                .uri(target.to_string());
            if good {
                builder = builder.header("proxy-authorization", "Basic YWxpY2U6c2VjcmV0");
            }
            builder.body(()).unwrap()
        };
        let (response, mut write) = sender.send_request(request(true), false).unwrap();
        let response = response.await.unwrap();
        assert_eq!(response.status(), 200);
        let (mut origin, _) = sink.accept().await.unwrap();
        let (denied, _) = sender.send_request(request(false), true).unwrap();
        assert_eq!(denied.await.unwrap().status(), 407);
        write.send_data("upload".into(), true).unwrap();
        let mut upload = Vec::new();
        origin.read_to_end(&mut upload).await.unwrap();
        assert_eq!(&upload, b"upload");
        origin.write_all(b"after-fin").await.unwrap();
        origin.shutdown().await.unwrap();
        let mut body = response.into_body();
        let mut bytes = Vec::new();
        while let Some(data) = body.data().await {
            bytes.extend_from_slice(&data.unwrap());
        }
        assert_eq!(&bytes, b"after-fin");
        server.reload("rules: ['MATCH,REJECT']\n").unwrap();
        let _ = driver.await.unwrap();
    })
    .await
    .expect("HTTP/2 stream or shutdown stalled");
}

#[test]
fn https_partitions_reuse_rotate_and_keep_existing_streams_live() {
    let identity = Identity::new();
    let sink = common::bind_loopback();
    let target = sink.local_addr().unwrap().to_string();
    for count in [1, 2] {
        let server = rust_listener(Some(&identity));
        let config = proxy(server.listen_addr().port(), "https", 2, Some(&identity)).replace(
            "type: naive",
            &format!("type: naive, insecure-concurrency: {count}, tunnel-timeout: 2"),
        );
        let (client, _) = start_kernel(&config);
        let open = || {
            let (stream, response) = connect_h1(client.proxy, "CONNECT", &target, "", b"x");
            assert!(response.starts_with("http/1.1 200"), "{response}");
            let mut peer = accept_peer(&sink);
            peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut got = [0];
            peer.read_exact(&mut got).unwrap();
            assert_eq!(&got, b"x");
            (stream, peer)
        };
        let mut streams: Vec<_> = (0..4).map(|_| open()).collect();
        assert_eq!(server.stats().accepted, count);
        if count == 1 {
            std::thread::sleep(Duration::from_millis(2100));
            streams.push(open());
            assert_eq!(server.stats().accepted, 2);
        }
        for (i, (stream, peer)) in streams.iter_mut().enumerate() {
            peer.write_all(&[i as u8]).unwrap();
            let mut got = [0];
            stream.read_exact(&mut got).unwrap();
            assert_eq!(got, [i as u8]);
        }
    }
}

#[test]
fn quic_only_listener_reloads_credentials_on_the_same_port() {
    let identity = Identity::new();
    let port = std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let extra = format!(", {USERS}, network: [udp], congestion-controller: new_reno, certificate: cert.pem, private-key: key.pem");
    let config = format!(
        "listeners:\n{}rules: ['MATCH,DIRECT']\n",
        listener("naive", port, &extra)
    );
    let (server, _) =
        Kernel::start_from_yaml(&config, Some(identity.0.clone()), Limits::default()).unwrap();
    let node = proxy(port, "quic", 2, Some(&identity));
    let (first, _) = start_kernel(&node);
    exercise(first.proxy, first.proxy);
    server.reload(&config.replace("secret", "rotated")).unwrap();
    let sink = common::bind_loopback();
    sink.set_nonblocking(true).unwrap();
    let (stale, _) = start_kernel(&node);
    let (response, _) = connect(
        stale.proxy,
        &sink.local_addr().unwrap().to_string(),
        b"must not pass",
    );
    assert!(response.starts_with("HTTP/1.1 502"), "{response}");
    assert_eq!(
        sink.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    let (next, _) = start_kernel(&node.replace("password: secret", "password: rotated"));
    exercise(next.proxy, next.proxy);
}

#[test]
fn chained_quic_uses_socks5_udp_for_connect_and_uot() {
    let identity = Identity::new();
    let server = rust_listener(Some(&identity));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    for (version, via) in [(1, "hop"), (2, "via")] {
        // A guarded, unused advertised address can only reach the listener
        // through the SOCKS5 UDP relay, never through direct QUIC.
        let hop = runtime.block_on(common::UdpHop::start(server.listen_addr()));
        let node = proxy(hop.advertised.port(), "quic", version, Some(&identity))
            .replace("type: naive", &format!("type: naive, dialer-proxy: {via}"))
            .replace("sni: localhost", "sni: naive.invalid");
        let config = format!(
            "{node}  - {{name: hop, type: socks5, server: 127.0.0.1, port: {}, udp: true}}\nproxy-groups:\n  - {{name: via, type: select, proxies: [hop]}}\n",
            hop.address.port(),
        );
        if via == "via" {
            let disabled = config.replace("type: select", "type: select, disable-udp: true");
            let (client, _) = start_kernel(&disabled);
            let (response, _) = connect(client.proxy, "127.0.0.1:80", b"blocked");
            assert!(response.starts_with("HTTP/1.1 502"), "{response}");
            assert_eq!(hop.associations.load(Ordering::Relaxed), 0);
        }
        let (client, _) = start_kernel(&config);
        if version == 2 {
            exercise_uot(client.proxy);
        }
        exercise(client.proxy, client.proxy);
        assert_eq!(hop.associations.load(Ordering::Relaxed), 1);
        hop.assert_no_direct_datagrams();
    }
}

#[test]
fn chained_https_reuses_connect_and_uot_only_on_the_selected_socks5_route() {
    let identity = Identity::new();
    let server = rust_listener(Some(&identity));
    let node = proxy(server.listen_addr().port(), "https", 2, Some(&identity))
        .replace("type: naive", "type: naive, dialer-proxy: via");
    let first = Socks5Hop::start();
    let second = Socks5Hop::start();
    let config = format!(
        "{node}  - {{name: first, type: socks5, server: 127.0.0.1, port: {}}}\n  - {{name: second, type: socks5, server: 127.0.0.1, port: {}}}\nproxy-groups:\n  - {{name: via, type: select, proxies: [first, second]}}\n",
        first.port, second.port,
    );
    let (client, _) = start_kernel(&config);
    exercise(client.proxy, client.proxy);
    exercise(client.proxy, client.proxy);
    let expected = [server.listen_addr().to_string()];
    assert_eq!(first.targets(), expected);
    assert!(second.targets().is_empty());
    assert!(client.kernel().select_group("via", "second").unwrap());
    exercise(client.proxy, client.proxy);
    assert_eq!(first.targets(), expected);
    assert_eq!(second.targets(), expected);
    assert_eq!(server.stats().accepted, 2);
}

#[test]
fn chained_quic_keeps_the_exit_ca_separate_from_the_socks5_tls_ca() {
    let identity = Identity::new();
    let hop_identity = Identity::new();
    let server = rust_listener(Some(&identity));
    let config = format!(
        "listeners:\n{}rules: ['MATCH,DIRECT']\n",
        listener(
            "socks",
            0,
            ", udp: true, certificate: cert.pem, private-key: key.pem"
        )
    );
    let (hop, _) =
        Kernel::start_from_yaml(&config, Some(hop_identity.0.clone()), Limits::default()).unwrap();
    let node = proxy(server.listen_addr().port(), "quic", 2, Some(&identity))
        .replace("type: naive", "type: naive, dialer-proxy: hop");
    let hop_ca = std::fs::read_to_string(hop_identity.0.join("cert.pem")).unwrap();
    let config = format!(
        "{node}  - {{name: hop, type: socks5, server: 127.0.0.1, port: {}, udp: true, tls: true, sni: localhost}}\ntls:\n  custom-cert: [{}]\n",
        hop.listen_addr().port(), serde_json::to_string(&hop_ca).unwrap(),
    );
    let (client, _) = start_kernel(&config);
    exercise(client.proxy, client.proxy);
    assert_eq!(hop.stats().accepted, 1);
}

#[test]
fn chained_http_uses_tcp_only_socks5_for_both_connect_and_uot() {
    let server = rust_listener(None);
    let hop = Socks5Hop::start();
    let node = proxy(server.listen_addr().port(), "http", 1, None)
        .replace("type: naive", "type: naive, dialer-proxy: via");
    let config = format!(
        "{node}  - {{name: hop, type: socks5, server: 127.0.0.1, port: {}}}\nproxy-groups:\n  - {{name: via, type: select, proxies: [hop], disable-udp: true}}\n",
        hop.port,
    );
    let (client, _) = start_kernel(&config);
    exercise(client.proxy, client.proxy);
    assert_eq!(hop.targets(), vec![server.listen_addr().to_string(); 2]);
}

#[test]
fn chained_quic_can_also_be_an_intermediate_hop_for_tcp() {
    let identity = Identity::new();
    let server = rust_listener(Some(&identity));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let hop = runtime.block_on(common::UdpHop::start(server.listen_addr()));
    let middle = proxy(hop.advertised.port(), "quic", 2, Some(&identity))
        .replace("name: p0", "name: middle, dialer-proxy: hop");
    let exit = Socks5Hop::start();
    let config = format!(
        "  - {{name: p0, type: socks5, server: 127.0.0.1, port: {}, dialer-proxy: middle}}\n{middle}  - {{name: hop, type: socks5, server: 127.0.0.1, port: {}, udp: true}}\n",
        exit.port, hop.address.port(),
    );
    let (client, _) = start_kernel(&config);
    let sink = common::bind_loopback();
    let target = sink.local_addr().unwrap().to_string();
    let (mut stream, response) = connect_h1(client.proxy, "CONNECT", &target, "", b"probe");
    assert!(response.starts_with("http/1.1 200"), "{response}");
    let mut peer = accept_peer(&sink);
    peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut buf = [0; 5];
    peer.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"probe");
    peer.write_all(b"reply").unwrap();
    stream.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"reply");
    assert_eq!(exit.targets(), [target]);
    assert_eq!(hop.associations.load(Ordering::Relaxed), 1);
    hop.assert_no_direct_datagrams();
}
