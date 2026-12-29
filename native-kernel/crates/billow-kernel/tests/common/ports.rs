//! Loopback port reservations shared by the listener and tunnel tests.
use std::collections::BTreeSet;
use std::net::{SocketAddr, TcpListener, UdpSocket};
use std::sync::Mutex;

/// Keep previously released ports unique within a parallel test process.
/// Reusing one can cause a kernel to dial a different test's endpoint.
pub fn reserve_port(port: u16) -> bool {
    static PORTS: Mutex<BTreeSet<u16>> = Mutex::new(BTreeSet::new());
    PORTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(port)
}

/// Mixed, SOCKS and DNS listeners need both transports. On Windows the
/// TCP allocator can hand out a whole consecutive range excluded for UDP.
pub fn bind_tcp_udp() -> (TcpListener, UdpSocket, SocketAddr) {
    for _ in 0..512 {
        let udp = UdpSocket::bind("127.0.0.1:0").expect("bind ephemeral UDP port");
        let addr = udp.local_addr().expect("local UDP address");
        match TcpListener::bind(addr) {
            Ok(tcp) if reserve_port(addr.port()) => return (tcp, udp, addr),
            Ok(_) => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::AddrInUse | std::io::ErrorKind::PermissionDenied
                ) =>
            {
                continue
            }
            Err(e) => panic!("cannot bind TCP at {addr}: {e}"),
        }
    }
    panic!("no unused TCP and UDP loopback port in 512 attempts");
}

pub fn free_port() -> u16 {
    bind_tcp_udp().2.port()
}
