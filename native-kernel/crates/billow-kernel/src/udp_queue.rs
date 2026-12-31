//! Admission limits for listener, Smart dispatch and device UDP queues.

use std::sync::Arc;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Winsock can spend milliseconds assigning one ephemeral port. DNS,
/// outbound flows and SOCKS5 associations share the same bounded workers.
/// Cancel queued work on drop. An OS call already in progress keeps its
/// slot until it returns.
pub(crate) async fn bind_socket(
    addr: std::net::SocketAddr,
    bind: impl Fn(std::net::SocketAddr) -> std::io::Result<std::net::UdpSocket> + Send + 'static,
) -> std::io::Result<tokio::net::UdpSocket> {
    #[cfg(windows)]
    let socket = {
        use tokio_util::task::AbortOnDropHandle;
        use windows_sys::Win32::Networking::WinSock::WSAENOBUFS;

        static BINDS: Semaphore = Semaphore::const_new(4);
        let mut bind = bind;
        let mut retry = addr.port() == 0;
        loop {
            let slot = BINDS
                .acquire()
                .await
                .expect("UDP bind semaphore stays open");
            let pending = tokio::task::spawn_blocking(move || {
                let _slot = slot;
                (bind(addr), bind)
            });
            let (result, operation) = AbortOnDropHandle::new(pending).await?;
            match result {
                // Winsock can transiently run out of ephemeral ports during
                // a burst. Yield once without holding a worker or bind slot.
                Err(error) if retry && error.raw_os_error() == Some(WSAENOBUFS) => {
                    tracing::debug!(%addr, %error, "retrying UDP port assignment");
                    retry = false;
                    bind = operation;
                    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                }
                result => break result,
            }
        }
    };
    #[cfg(not(windows))]
    let socket = bind(addr);
    tokio::net::UdpSocket::from_std(socket?)
}

/// Darwin caps a single UDP send by SO_SNDBUF (commonly 9216 bytes).
/// Preserve larger defaults and avoid changing the system-wide limit.
#[cfg(target_vendor = "apple")]
pub(crate) fn allow_full_datagram(socket: &socket2::Socket) {
    let size = u16::MAX as usize;
    if socket.send_buffer_size().is_ok_and(|bytes| bytes < size) {
        let _ = socket.set_send_buffer_size(size);
    }
}

pub(crate) const QUEUED_BYTES: usize = 1024 * 1024;
pub(crate) const FLOW_PACKETS: usize = 256;
// A 1 MiB stage admits at most 4096 packets, including empty datagrams.
const MIN_PACKET_CHARGE: usize = 256;
const FIRST_PACKET_RESERVE: usize = 64 * 1024;

/// All flows at one dispatch stage share a byte limit. A separate reserve
/// lets a flow with an empty queue make progress even during a burst.
#[derive(Clone)]
pub(crate) struct PacketBudget {
    shared: Arc<Semaphore>,
    first: Arc<Semaphore>,
}

impl Default for PacketBudget {
    fn default() -> Self {
        Self::new(QUEUED_BYTES)
    }
}

impl PacketBudget {
    fn new(bytes: usize) -> Self {
        Self {
            shared: Arc::new(Semaphore::new(bytes - FIRST_PACKET_RESERVE)),
            first: Arc::new(Semaphore::new(FIRST_PACKET_RESERVE)),
        }
    }

    #[cfg(feature = "device-vpn")]
    pub(crate) fn for_tunnel(datagram_queue: usize) -> Self {
        // Share 1 MiB on iOS, 2 MiB on Android and 8 MiB on desktop with
        // the stock host settings. Custom queue lengths stay bounded too.
        Self::new(datagram_queue.clamp(256, 2048) * 4096)
    }

    pub(crate) fn reserve(&self, bytes: usize, backlogged: bool) -> Option<OwnedSemaphorePermit> {
        let charge = u32::try_from(bytes.max(MIN_PACKET_CHARGE)).ok()?;
        match self.shared.clone().try_acquire_many_owned(charge) {
            Ok(permit) => Some(permit),
            Err(_) if !backlogged => self.first.clone().try_acquire_many_owned(charge).ok(),
            Err(_) => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn available(&self) -> usize {
        self.shared.available_permits() + self.first.available_permits()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::net::{SocketAddr, UdpSocket};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use windows_sys::Win32::Networking::WinSock::{WSAEACCES, WSAEADDRNOTAVAIL, WSAENOBUFS};

    #[test]
    fn a_cancelled_bind_skips_port_assignment_if_still_queued() {
        use futures_util::FutureExt;

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        runtime.block_on(async {
            let (release, wait) = std::sync::mpsc::channel::<()>();
            let occupied = tokio::task::spawn_blocking(move || wait.recv());
            let count = calls.clone();
            let pending = bind_socket(SocketAddr::from(([127, 0, 0, 1], 0)), move |addr| {
                count.fetch_add(1, Ordering::SeqCst);
                UdpSocket::bind(addr)
            });
            // A reset discards the pending future before a worker is free.
            assert!(pending.now_or_never().is_none());
            release.send(()).unwrap();
            occupied.await.unwrap().unwrap();
        });
        drop(runtime);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn only_transient_ephemeral_udp_exhaustion_gets_one_more_attempt() {
        for (port, code, recovers, expected) in [
            (0, WSAENOBUFS, true, 2),
            (0, WSAENOBUFS, false, 2),
            (5353, WSAENOBUFS, false, 1),
            (0, WSAEACCES, false, 1),
            (0, WSAEADDRNOTAVAIL, false, 1),
        ] {
            let calls = Arc::new(AtomicUsize::new(0));
            let count = calls.clone();
            let address = SocketAddr::from(([127, 0, 0, 1], port));
            let result = bind_socket(address, move |addr| {
                assert_eq!(addr, address);
                if count.fetch_add(1, Ordering::SeqCst) == 0 || !recovers {
                    return Err(std::io::Error::from_raw_os_error(code));
                }
                let socket = UdpSocket::bind(addr)?;
                socket.set_nonblocking(true)?;
                Ok(socket)
            })
            .await;
            assert_eq!(calls.load(Ordering::SeqCst), expected);
            if recovers {
                let local = result.unwrap().local_addr().unwrap();
                assert_eq!(local.ip(), address.ip());
                assert_ne!(local.port(), 0);
            } else {
                assert_eq!(result.unwrap_err().raw_os_error(), Some(code));
            }
        }
    }
}
