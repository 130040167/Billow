//! Rust Sudoku v2 against the Alpha Go listener, including both native
//! datagrams and datagrams carried by one multiplexed TCP session.
use super::*;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use x25519_dalek::{PublicKey, StaticSecret};

fn node(port: u16, user: [u8; 32], options: &str) -> String {
    let private = B64.encode(user);
    let server = B64.encode(PublicKey::from(&StaticSecret::from([7; 32])).as_bytes());
    format!(
        "  - {{name: p0, type: sudoku, server: 127.0.0.1, port: {port}, key: '{private}', server-key: '{server}', conns: 1{options}}}\n"
    )
}

fn client(port: u16, user: [u8; 32], options: &str) -> Running {
    start_kernel(&node(port, user, options)).0
}

fn with_listener(mask: bool, test: impl FnOnce(u16, &std::path::Path)) {
    let Some(bin) = std::env::var_os("MIHOMO_ALPHA") else {
        return skip("tsudoku", "set MIHOMO_ALPHA");
    };
    install_kernel_log();
    let port = free_port();
    let private = B64.encode([7; 32]);
    let mut credential = Sha256::digest([13; 32])[..8].to_vec();
    credential.extend(PublicKey::from(&StaticSecret::from([13; 32])).as_bytes());
    let cred = B64.encode(credential);
    let mask = if mask { ", httpmask: {}" } else { "" };
    let listeners = listener(
        "sudoku", port,
        &format!(", key: '{private}', users: [{{alias: billow, key: '{cred}'}}], padding-rate: 0.31{mask}"));
    let peer = start_mihomo_with_ports(
        bin.into(),
        cert_dir().unwrap(),
        free_port(),
        &listeners,
        "MATCH,DIRECT",
        None,
        &[port],
    )
    .unwrap();
    if let Err(e) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| test(port, &peer.dir)))
    {
        eprintln!("Alpha log\n{}", peer.log());
        std::panic::resume_unwind(e);
    }
}

fn exercise(port: u16, options: &str) {
    eprintln!("Sudoku v2 Rust -> Alpha {options}");
    let client = client(port, [13; 32], options);
    let addr = client.proxy;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let echo = common::spawn_endpoint(common::EchoMode::Echo).await;
            let mut tasks = tokio::task::JoinSet::new();
            for id in 0..3 {
                let port = echo.port;
                tasks.spawn(async move {
                    let mut stream = common::socks5_connect(addr, "127.0.0.1", port)
                        .await
                        .unwrap();
                    for size in [13, 16385, 320000] {
                        let data: Vec<_> = (0..size).map(|x| ((x * 13 + id) % 251) as u8).collect();
                        stream.write_all(&data).await.unwrap();
                        let mut received = vec![0; size];
                        stream.read_exact(&mut received).await.unwrap();
                        assert!(received == data, "stream {id} mismatch with length {size}");
                    }
                    stream.shutdown().await.unwrap();
                });
            }
            tokio::time::timeout(Duration::from_secs(30), async {
                while let Some(result) = tasks.join_next().await {
                    result.unwrap()
                }
            })
            .await
            .expect("multiplexed echo timeout");
        });
    let (_control, relay) = udp_associate(addr);
    let socket = common::bind_loopback_udp();
    let peers = [UdpEcho::start(), UdpEcho::start()];
    for (i, n) in [19, 1400, 4051, 8192].into_iter().enumerate() {
        let target = SocketAddr::from(([127, 0, 0, 1], peers[i % 2].port));
        let bytes = vec![41 + i as u8; n];
        let reply = common::udp_exchange(&socket, relay, target, &bytes, Duration::from_secs(10));
        assert!(
            reply.as_deref() == Some(bytes.as_slice()),
            "UDP {n} failed with {options}"
        );
    }
}

#[test]
#[ignore = "requires a Sudoku v2 Mihomo Alpha via MIHOMO_ALPHA"]
fn tcp_mux_and_udp_over_tcp() {
    with_listener(false, |port, _| {
        for layout in ["prefer_ascii", "prefer_entropy"] {
            exercise(
                port,
                &format!(", udp-mode: 'off', table-type: {layout}, padding-rate: 0.27"),
            );
        }
    })
}

#[test]
#[ignore = "requires a Sudoku v2 Mihomo Alpha via MIHOMO_ALPHA"]
fn default_and_force_native_quic() {
    with_listener(false, |port, _| {
        exercise(port, "");
        exercise(
            port,
            ", udp-mode: force, table-type: entropy, padding-rate: 1",
        );
    })
}

#[test]
#[ignore = "requires a Sudoku v2 Mihomo Alpha via MIHOMO_ALPHA"]
fn incorrect_user_never_opens_a_destination() {
    with_listener(false, |port, _| {
        let sink = Sink::start();
        let client = client(port, [18; 32], "");
        // A TCP OPEN is sent with the first flight. Assert at the destination
        // since the local CONNECT can already have returned success.
        let _ = connect(
            client.proxy,
            &format!("127.0.0.1:{}", sink.port),
            b"wrong-user",
        );
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(sink.accepted.load(Ordering::Relaxed), 0);
        let (_control, relay) = udp_associate(client.proxy);
        let socket = common::bind_loopback_udp();
        let peer = UdpEcho::start();
        let target = SocketAddr::from(([127, 0, 0, 1], peer.port));
        assert!(common::udp_exchange(
            &socket,
            relay,
            target,
            b"wrong-user",
            Duration::from_secs(1)
        )
        .is_none());
        assert!(peer.seen.lock().unwrap().is_empty());
    });
}

#[test]
#[ignore = "requires a Sudoku v2 Mihomo Alpha via MIHOMO_ALPHA"]
fn httpmask_with_host_override() {
    with_listener(true, |port, _| {
        exercise(
            port,
            ", httpmask: {host: test.example.com}, table-type: entropy",
        );
    });
}

#[test]
#[ignore = "requires a Sudoku v2 Mihomo Alpha via MIHOMO_ALPHA"]
fn provider_refresh_replaces_the_mux_and_uses_the_new_dialer() {
    with_listener(false, |port, dir| {
        let first = Socks5Hop::start();
        let second = Socks5Hop::start();
        let publish = |hop: &str| {
            let proxy = node(
                port,
                [13; 32],
                &format!(", udp-mode: 'off', dialer-proxy: {hop}"),
            );
            std::fs::write(dir.join("nodes.yaml"), format!("proxies:\n{proxy}")).unwrap();
        };
        publish("first");
        let yaml = format!(
            "proxies:
  - {{name: first, type: socks5, server: 127.0.0.1, port: {}}}
  - {{name: second, type: socks5, server: 127.0.0.1, port: {}}}
proxy-providers:
  nodes: {{type: file, path: nodes.yaml}}
proxy-groups:
  - {{name: choice, type: select, use: [nodes]}}
rules: ['MATCH,choice']\n",
            first.port, second.port
        );
        let mut loaded = billow_kernel::load_profile_config(&yaml, "refresh.yaml").unwrap();
        loaded.config.override_mixed_port(0);
        let (kernel, _) =
            Kernel::start_with_dir(&loaded, None, dir.to_owned(), Limits::default()).unwrap();
        let running = Running {
            proxy: kernel.listen_addr(),
            kernel: Some(kernel),
        };
        let (_control, relay) = udp_associate(running.proxy);
        let socket = common::bind_loopback_udp();
        let peer = UdpEcho::start();
        let target = SocketAddr::from(([127, 0, 0, 1], peer.port));
        let exchange = |payload: &[u8]| {
            let reply =
                common::udp_exchange(&socket, relay, target, payload, Duration::from_secs(6));
            assert_eq!(reply.as_deref(), Some(payload));
        };
        exchange(b"before");
        assert_eq!(first.targets(), [format!("127.0.0.1:{port}")]);
        assert!(second.targets().is_empty());
        publish("second");
        running.kernel().update_proxy_provider("nodes").unwrap();
        exchange(b"after");
        exchange(b"reuse");
        assert_eq!(first.targets().len(), 1);
        assert_eq!(second.targets(), [format!("127.0.0.1:{port}")]);
    });
}
