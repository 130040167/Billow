//! Tests against a loopback Tsubasa Streams listener. The Alpha binary is
//! never downloaded by the test or substituted for the Rust implementation.
use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const PASSWORD: &str = "local-test-Stream-1234";

fn proxy(port: u16, options: &str) -> String {
    format!("  - {{name: p0, type: tsubasa, server: 127.0.0.1, port: {port}, password: {PASSWORD}, udp: true{options}}}\n")
}

fn exercise(addr: SocketAddr) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let echo = common::spawn_endpoint(common::EchoMode::Echo).await;
        let mut tasks = tokio::task::JoinSet::new();
        for id in 0..4 {
            let port = echo.port;
            tasks.spawn(async move {
                let mut stream = common::socks5_connect(addr, "127.0.0.1", port)
                    .await
                    .unwrap();
                for size in [9, 1024, 16384, 100_000] {
                    let payload: Vec<_> = (0..size).map(|n| ((n * 31 + id) % 251) as u8).collect();
                    stream.write_all(&payload).await.unwrap();
                    let mut data = vec![0; size];
                    stream.read_exact(&mut data).await.unwrap();
                    assert!(data == payload, "stream {id} payload mismatch at {size}");
                }
                stream.shutdown().await.unwrap();
            });
        }
        tokio::time::timeout(Duration::from_secs(30), async {
            while let Some(task) = tasks.join_next().await {
                task.unwrap();
            }
        })
        .await
        .expect("concurrent echo timeout");
    });
    let (_control, relay) = udp_associate(addr);
    let client = common::bind_loopback_udp();
    let echoes = [UdpEcho::start(), UdpEcho::start()];
    for i in 0..4 {
        let data = vec![i as u8; [1000, 3000, 8192, 17][i]];
        let target = SocketAddr::from(([127, 0, 0, 1], echoes[i % 2].port));
        let reply = common::udp_exchange(&client, relay, target, &data, Duration::from_secs(6));
        assert!(
            reply.as_deref() == Some(&data[..]),
            "UDP exchange {i} failed"
        );
    }
}

fn alpha() -> Option<PathBuf> {
    std::env::var_os("MIHOMO_ALPHA").map(PathBuf::from)
}

#[test]
#[ignore = "requires a Tsubasa-enabled Mihomo Alpha via MIHOMO_ALPHA"]
fn rust_outbound_to_alpha_listener() {
    let Some(bin) = alpha() else {
        return skip("tsubasa", "set MIHOMO_ALPHA");
    };
    install_kernel_log();
    let port = free_port();
    let peer = start_mihomo_with_ports(
        bin,
        cert_dir().unwrap(),
        free_port(),
        &listener("tsubasa", port, &format!(", password: {PASSWORD}")),
        "MATCH,DIRECT",
        None,
        &[],
    )
    .unwrap();
    for options in [
        "",
        ", obfs: true",
        ", obfs: true, obfs-prefix: tls, paths: 2, fec: true",
        ", look: quic",
        ", look: quic, look-name: edge.example.com, hello: browser",
    ] {
        eprintln!("Tsubasa Rust -> Alpha {options}");
        let (client, _) = start_kernel(&proxy(port, options));
        let result = std::panic::catch_unwind(|| exercise(client.proxy));
        if let Err(e) = result {
            eprintln!("{}", peer.log());
            std::panic::resume_unwind(e);
        }
    }
}

fn rust_listener(port: u16) -> Kernel {
    let config = format!(
        "listeners:\n{}rules:\n  - 'AND,((IN-TYPE,TSUBASA),(IN-NAME,in-tsubasa),(IN-USER,alice)),DIRECT'\n  - MATCH,REJECT\n",
        listener("tsubasa", port, &format!(", users: {{alice: {PASSWORD}}}")),
    );
    Kernel::start_from_yaml(&config, None, Limits::default())
        .unwrap()
        .0
}

#[test]
fn multiplexes_tcp_and_udp_with_named_user_routing() {
    install_kernel_log();
    let port = free_port();
    let _server = rust_listener(port);
    let (client, _) = start_kernel(&proxy(port, ", obfs: true, paths: 2, fec: true, fec-gen: 4, fec-min: 2, fec-max: 3, fec-flush: 5ms, reorder-depth: 21, reorder-hold: 10ms"));
    exercise(client.proxy);
}

#[test]
#[ignore = "requires a Tsubasa-enabled Mihomo Alpha via MIHOMO_ALPHA"]
fn alpha_outbound_to_rust_listener() {
    let Some(bin) = alpha() else {
        return skip("tsubasa", "set MIHOMO_ALPHA");
    };
    install_kernel_log();
    let port = free_port();
    let _server = rust_listener(port);
    for options in [
        "",
        ", obfs: true",
        ", obfs: true, obfs-prefix: tls, paths: 2, fec: true",
        ", look: quic",
        ", look: quic, look-name: edge.example.com, hello: browser",
    ] {
        eprintln!("Tsubasa Alpha -> Rust {options}");
        let mixed = free_port();
        let probe = free_port();
        let proxy = proxy(port, options);
        let config = format!("port: {probe}\nmixed-port: {mixed}\nlog-level: debug\nproxies:\n{proxy}rules: ['IN-PORT,{probe},DIRECT','MATCH,p0']\n");
        let peer = spawn_mihomo(bin.clone(), cert_dir().unwrap(), config, probe, &[mixed]).unwrap();
        let result =
            std::panic::catch_unwind(|| exercise(SocketAddr::from(([127, 0, 0, 1], mixed))));
        if let Err(e) = result {
            eprintln!("{}", peer.log());
            std::panic::resume_unwind(e);
        }
    }
}

#[test]
fn invalid_credentials_transports_and_options_are_rejected_at_load_time() {
    for extra in [
        "password: ''",
        "password: x, keepalive: -1s",
        "password: x, paths: 17",
        "password: x, servers: [localhost]",
        "password: x, servers: ['[::1]:0']",
        "password: x, servers: ['127.0.0.1:65536']",
        "password: x, fec-gen: 1025",
        "password: x, fec-gen: 6, fec-min: 5, fec-max: 3",
        "password: x, fec-flush: 10",
        "password: x, reorder-depth: 65537",
        "password: x, reorder-hold: -1ms",
        "password: x, mtu: 507",
        "password: x, mtu: 65508",
        "password: x, obfs-prefix: tls",
        "password: x, obfs-prefix: none",
        "password: x, also: ['0.0.0.0']",
        "password: x, also: ['ff02::1']",
        "password: x, also: ['[::ffff:0.0.0.0]:53']",
        "password: x, also: ['::ffff:224.0.0.1']",
        "password: x, obfs: true, look: quic",
        "password: x, look: quic, mtu: 1249",
        "password: x, look-name: example.org",
        "password: x, look: quic, look-name: ' ,  '",
        "password: x, look: quic, look-name: 'good.example bad..example'",
        "password: x, look: quic, look-name: 'good.example,127.0.0.1'",
        "password: x, renew-flows: true",
        "password: x, ports: '1-9'",
        "password: x, ports: '123-125,124'",
        "password: x, ports: '123,,456'",
        "password: x, ports: '0,123'",
        "password: x, ports: '65536'",
        "password: x, hello: browser",
        "password: x, also: [example.org]",
        "password: x, also: ['192.0.2.1:0']",
    ] {
        let config = format!(
            "proxies: [{{name: p0, type: tsubasa, server: 127.0.0.1, port: 15300, {extra}}}]\n"
        );
        assert!(
            billow_kernel::load_config(&config, "tsubasa.yaml").is_err(),
            "{extra}"
        );
    }
    for extra in [
        "users: {}",
        "users: {a: p, b: p}",
        "password: p, users: {a: p}",
        "peers: [{username: '', password: p}]",
        "password: p, idle: invalid",
        "password: p, fec-max: 17",
        "password: p, reorder-depth: -1",
        "password: p, fec-flush: wrong",
        "password: p, mtu: 500",
        "password: p, udp: false",
    ] {
        let config = format!("listeners: [{{name: in, type: tsubasa, port: 15300, {extra}}}]\n");
        assert!(
            billow_kernel::load_config(&config, "tsubasa.yaml").is_err(),
            "{extra}"
        );
    }
}

#[test]
fn wrong_password_does_not_reach_a_tcp_target() {
    let port = free_port();
    let _server = rust_listener(port);
    let (client, _) = start_kernel_with_limits(
        &proxy(port, "").replace(PASSWORD, "wrong-password"),
        Limits {
            dial_timeout: Duration::from_secs(4),
            ..Limits::default()
        },
    );
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let sink = common::spawn_endpoint(common::EchoMode::Echo).await;
        let dial = common::socks5_connect(client.proxy, "127.0.0.1", sink.port);
        assert!(tokio::time::timeout(Duration::from_secs(8), dial)
            .await
            .unwrap()
            .is_err());
        assert_eq!(sink.connections.load(Ordering::Relaxed), 0);
    });
}

// Deliberately lose, duplicate and reorder independent records in both
// directions without touching the authenticated bytes or local target.
async fn impair(socket: tokio::net::UdpSocket, server: SocketAddr) {
    let mut client = None;
    let mut buffer = vec![0; 65536];
    let mut seen = [0usize; 2];
    let mut held = [None, None];
    while let Ok((n, peer)) = socket.recv_from(&mut buffer).await {
        let direction = usize::from(peer == server);
        let to = if peer == server {
            let Some(addr) = client else { continue };
            addr
        } else {
            client = Some(peer);
            server
        };
        let bytes = &buffer[..n];
        if n > 800 {
            seen[direction] += 1;
            match seen[direction] % 25 {
                1 => continue,
                5 => {
                    held[direction] = Some(bytes.to_vec());
                    continue;
                }
                9 => {
                    socket.send_to(bytes, to).await.unwrap();
                }
                _ => {}
            }
        }
        socket.send_to(bytes, to).await.unwrap();
        if let Some(data) = held[direction].take() {
            socket.send_to(&data, to).await.unwrap();
        }
    }
}

#[test]
fn loss_and_reordering_preserve_stream_bytes_and_half_close() {
    install_kernel_log();
    let port = free_port();
    let config = format!(
        "listeners:\n{}rules: ['MATCH,DIRECT']\n",
        listener(
            "tsubasa",
            port,
            &format!(", password: {PASSWORD}, fec: true")
        )
    );
    let _server = Kernel::start_from_yaml(
        &config,
        None,
        Limits {
            max_sessions: 1,
            ..Limits::default()
        },
    )
    .unwrap()
    .0;
    let bridge = common::bind_loopback_udp();
    let (client, _) = start_kernel(&proxy(bridge.local_addr().unwrap().port(), ", fec: true"));
    bridge.set_nonblocking(true).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        tokio::spawn(impair(
            tokio::net::UdpSocket::from_std(bridge).unwrap(),
            SocketAddr::from(([127, 0, 0, 1], port)),
        ));
        let echo = common::spawn_endpoint(common::EchoMode::Echo).await;
        tokio::time::timeout(Duration::from_secs(25), async {
            let mut stream = common::socks5_connect(client.proxy, "127.0.0.1", echo.port)
                .await
                .unwrap();
            let payload: Vec<_> = (0..256 * 1024).map(|i| (i % 251) as u8).collect();
            stream.write_all(&payload).await.unwrap();
            stream.shutdown().await.unwrap();
            let mut response = Vec::new();
            stream.read_to_end(&mut response).await.unwrap();
            assert_eq!(response.len(), payload.len());
            assert!(response == payload);
        })
        .await
        .expect("loss recovery or half-close stalled");
    });
}

#[test]
fn small_reads_return_connection_credit_across_live_streams() {
    let port = free_port();
    let options = format!(", password: {PASSWORD}, conn-window: 256K, stream-window: 256K");
    let config = format!(
        "listeners:\n{}rules: ['MATCH,DIRECT']\n",
        listener("tsubasa", port, &options)
    );
    let _server = Kernel::start_from_yaml(&config, None, Limits::default())
        .unwrap()
        .0;
    let (client, _) = start_kernel(&proxy(port, ", stream-send-buffer: 2K"));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let echo = common::spawn_endpoint(common::EchoMode::Echo).await;
        tokio::time::timeout(Duration::from_secs(10), async {
            // Each stream consumes less than one 32 KiB credit update.
            // Together they exceed the connection window before any FIN.
            let mut live = Vec::new();
            for id in 0..16 {
                let mut stream = common::socks5_connect(client.proxy, "127.0.0.1", echo.port)
                    .await
                    .unwrap();
                let payload = vec![id; 24 * 1024];
                stream.write_all(&payload).await.unwrap();
                let mut response = vec![0; payload.len()];
                stream.read_exact(&mut response).await.unwrap();
                assert!(response == payload);
                live.push(stream);
            }
        })
        .await
        .expect("connection credit stalled between small reads");
    });
}

#[test]
fn rate_limited_stream_progresses_across_small_windows() {
    let port = free_port();
    let _server = rust_listener(port);
    let (client, _) = start_kernel(&proxy(
        port,
        ", conn-window: 256K, stream-window: 16K, max-rate: 2M",
    ));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let echo = common::spawn_endpoint(common::EchoMode::Echo).await;
        let mut stream = common::socks5_connect(client.proxy, "127.0.0.1", echo.port)
            .await
            .unwrap();
        let start = std::time::Instant::now();
        tokio::time::timeout(Duration::from_secs(12), async {
            let payload = vec![0x72; 384 * 1024];
            stream.write_all(&payload).await.unwrap();
            let mut reply = vec![0; payload.len()];
            stream.read_exact(&mut reply).await.unwrap();
            assert!(reply == payload);
        })
        .await
        .expect("rate limiter stalled stream");
        assert!(start.elapsed() >= Duration::from_millis(1400));
    });
}

#[test]
fn dialer_proxy_carries_tcp_and_udp_on_a_socks_association() {
    let port = free_port();
    let _server = rust_listener(port);
    let relay_port = free_port();
    let config = format!("mixed-port: {relay_port}\nrules: ['MATCH,DIRECT']\n");
    let _hop = Kernel::start_from_yaml(&config, None, Limits::default())
        .unwrap()
        .0;
    let relay = format!(
        "  - {{name: hop, type: socks5, server: 127.0.0.1, port: {relay_port}, udp: true}}\n"
    );
    let (client, _) = start_kernel(&(proxy(port, ", dialer-proxy: hop") + &relay));
    exercise(client.proxy);
}

#[test]
fn idle_stream_survives_keepalives_and_outbound_reload() {
    let port = free_port();
    let opts = format!(", password: {PASSWORD}, idle: 2s");
    let config = format!(
        "listeners:\n{}rules: ['MATCH,DIRECT']\n",
        listener("tsubasa", port, &opts)
    );
    let _server = Kernel::start_from_yaml(&config, None, Limits::default())
        .unwrap()
        .0;
    // Use the same configured port across reloads. start_kernel() uses
    // an ephemeral port override which is not part of its source YAML.
    let yaml = format!(
        "mixed-port: {}\nproxies:\n{}rules: ['MATCH,p0']\n",
        free_port(),
        proxy(port, ", keepalive: 300ms")
    );
    let kernel = Kernel::start_from_yaml(&yaml, None, Limits::default())
        .unwrap()
        .0;
    let client = Running {
        proxy: kernel.listen_addr(),
        kernel: Some(kernel),
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let echo = rt.block_on(common::spawn_endpoint(common::EchoMode::Echo));
    let mut stream = rt
        .block_on(common::socks5_connect(client.proxy, "127.0.0.1", echo.port))
        .unwrap();
    let check = |stream: &mut tokio::net::TcpStream, id| {
        rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(8), async {
                let payload = vec![id; 16384];
                stream.write_all(&payload).await.unwrap();
                let mut response = vec![0; payload.len()];
                stream.read_exact(&mut response).await.unwrap();
                assert!(response == payload);
            })
            .await
            .expect("active stream stalled after reload");
        });
    };
    check(&mut stream, 0);
    let rounds = std::env::var("BILLOW_TSUBASA_SOAK_ROUNDS")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(1);
    for n in 0..rounds {
        let next = if n % 2 == 0 {
            yaml.replace("300ms", "400ms, obfs: true")
        } else {
            yaml.clone()
        };
        client.kernel().reload(&next).unwrap();
        let mut fresh = rt
            .block_on(common::socks5_connect(client.proxy, "127.0.0.1", echo.port))
            .unwrap();
        check(&mut fresh, 1);
        std::thread::sleep(Duration::from_millis(2300));
        check(&mut stream, n as u8);
        check(&mut fresh, 2);
    }
}

#[test]
fn fallback_server_replaces_an_unresponsive_primary() {
    let blackhole = common::bind_loopback_udp();
    let port = free_port();
    let _server = rust_listener(port);
    let primary = blackhole.local_addr().unwrap().port();
    let (client, _) = start_kernel_with_limits(
        &proxy(primary, &format!(", servers: ['127.0.0.1:{port}']")),
        Limits {
            dial_timeout: Duration::from_secs(6),
            ..Limits::default()
        },
    );
    exercise(client.proxy);
    blackhole.set_nonblocking(true).unwrap();
    assert!(blackhole.recv(&mut [0; 4096]).is_ok(), "skipped primary");
}

#[test]
fn port_list_fails_over_without_contacting_the_overridden_ports() {
    let silent = common::bind_loopback_udp();
    let excluded = common::bind_loopback_udp();
    let first = silent.local_addr().unwrap().port();
    let ignored = excluded.local_addr().unwrap().port();
    let port = free_port();
    let _server = rust_listener(port);
    let opts = format!(", ports: '{first}/{port}', servers: ['127.0.0.1:{ignored}']");
    let node = proxy(ignored, &opts).replace("server: 127.0.0.1", "server: '::1'");
    let (client, _) = start_kernel(&node);
    exercise(client.proxy);
    for sock in [&silent, &excluded] {
        sock.set_nonblocking(true).unwrap();
    }
    assert!(
        silent.recv(&mut [0; 4096]).is_ok(),
        "skipped first fallback port"
    );
    assert_eq!(
        excluded.recv(&mut [0; 4096]).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn quic_name_list_tries_another_handshake_on_the_same_endpoint() {
    let port = free_port();
    let _server = rust_listener(port);
    let bridge = common::bind_loopback_udp();
    let (client, _) = start_kernel(&proxy(
        bridge.local_addr().unwrap().port(),
        ", look: quic, look-name: 'first.example second.example'",
    ));
    bridge.set_nonblocking(true).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let server = SocketAddr::from(([127, 0, 0, 1], port));
        let bridge = tokio::net::UdpSocket::from_std(bridge).unwrap();
        let relay = tokio::spawn(async move {
            let mut buf = vec![0; 65536];
            let (_, first) = bridge.recv_from(&mut buf).await.unwrap();
            let mut selected = None;
            while let Ok((n, src)) = bridge.recv_from(&mut buf).await {
                if src == first {
                    continue;
                }
                let dest = if src == server {
                    selected.expect("no client for server response")
                } else {
                    selected = Some(src);
                    server
                };
                bridge.send_to(&buf[..n], dest).await.unwrap();
            }
        });
        let echo = common::spawn_endpoint(common::EchoMode::Echo).await;
        tokio::time::timeout(Duration::from_secs(10), async {
            let mut stream = common::socks5_connect(client.proxy, "127.0.0.1", echo.port)
                .await
                .unwrap();
            stream.write_all(b"second name").await.unwrap();
            let mut response = [0; 11];
            stream.read_exact(&mut response).await.unwrap();
            assert_eq!(&response, b"second name");
        })
        .await
        .unwrap();
        relay.abort();
    });
}

#[test]
#[ignore = "requires a Tsubasa-enabled Mihomo Alpha via MIHOMO_ALPHA"]
fn ports_only_with_quic_names_reaches_alpha_after_a_silent_first_port() {
    let Some(bin) = alpha() else {
        return skip("tsubasa", "set MIHOMO_ALPHA");
    };
    let silent = common::bind_loopback_udp();
    let first = silent.local_addr().unwrap().port();
    let port = free_port();
    let _server = start_mihomo_with_ports(
        bin,
        cert_dir().unwrap(),
        free_port(),
        &listener("tsubasa", port, &format!(", password: {PASSWORD}")),
        "MATCH,DIRECT",
        None,
        &[],
    )
    .unwrap();
    let opts = format!(", ports: '{first},{port}', look: quic, look-name: 'a.example, b.example', renew-flows: false");
    let node = proxy(0, &opts).replace("port: 0, ", "");
    let (client, _) = start_kernel(&node);
    exercise(client.proxy);
    silent.set_nonblocking(true).unwrap();
    assert!(silent.recv(&mut [0; 4096]).is_ok());
}

#[test]
fn listener_rate_is_shared_across_independent_clients() {
    let port = free_port();
    let options = format!(", password: {PASSWORD}, max-rate: 2M");
    let config = format!(
        "listeners:\n{}rules: ['MATCH,DIRECT']\n",
        listener("tsubasa", port, &options)
    );
    let _server = Kernel::start_from_yaml(&config, None, Limits::default())
        .unwrap()
        .0;
    let (first, _) = start_kernel(&proxy(port, ""));
    let (second, _) = start_kernel(&proxy(port, ""));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let echo = common::spawn_endpoint(common::EchoMode::Echo).await;
        let (a, b) = tokio::join!(
            common::socks5_connect(first.proxy, "127.0.0.1", echo.port),
            common::socks5_connect(second.proxy, "127.0.0.1", echo.port)
        );
        let exchange = |mut stream: tokio::net::TcpStream| async move {
            let data = vec![23; 256 * 1024];
            stream.write_all(&data).await.unwrap();
            let mut response = vec![0; data.len()];
            stream.read_exact(&mut response).await.unwrap();
            assert!(response == data);
        };
        let start = std::time::Instant::now();
        tokio::time::timeout(Duration::from_secs(15), async {
            tokio::join!(exchange(a.unwrap()), exchange(b.unwrap()));
        })
        .await
        .expect("shared rate stopped a client");
        assert!(start.elapsed() >= Duration::from_millis(1950));
    });
}
