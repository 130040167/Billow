pub mod lineage;

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

use crate::config::NetworkKind;
pub use lineage::{
    CliSession, LineageNode, MatchOrigin, ProcessKey, ProcessLineage, ProcessLineageTracker,
    ProcessMetadata, ProcessTreeNode, ProcessTreeSnapshot,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum FindProcessMode {
    #[default]
    Strict,
    Always,
    Off,
}

impl FindProcessMode {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        [Self::Strict, Self::Always, Self::Off]
            .into_iter()
            .find(|mode| value.eq_ignore_ascii_case(mode.as_str()))
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Always => "always",
            Self::Off => "off",
        }
    }
}

/// Shared by the listener and DNS routing paths of one configuration generation.
pub(crate) struct LiveProcessMode(AtomicU8);

impl LiveProcessMode {
    pub(crate) fn new(mode: FindProcessMode) -> Self {
        Self(AtomicU8::new(mode as u8))
    }

    pub(crate) fn get(&self) -> FindProcessMode {
        match self.0.load(Ordering::Relaxed) {
            n if n == FindProcessMode::Always as u8 => FindProcessMode::Always,
            n if n == FindProcessMode::Off as u8 => FindProcessMode::Off,
            _ => FindProcessMode::Strict,
        }
    }

    pub(crate) fn set(&self, mode: FindProcessMode) {
        self.0.store(mode as u8, Ordering::Relaxed);
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Owner {
    pub name: Option<String>,
    pub path: Option<String>,
    pub uid: Option<u32>,
    #[allow(dead_code)]
    pub pid: Option<u32>,
    #[allow(dead_code)]
    pub metadata: Option<Arc<ProcessMetadata>>,
}

/// A result observed on one UDP flow, including an unsuccessful OS lookup.
pub(crate) struct OwnerObservation {
    at: tokio::time::Instant,
    owner: Owner,
}

impl OwnerObservation {
    pub(crate) fn from_target(target: &crate::rules::Target) -> Option<Self> {
        target.process_checked.then(|| Self {
            at: tokio::time::Instant::now(),
            owner: Owner {
                name: target.process_name.clone(),
                path: target.process_path.clone(),
                uid: target.uid,
                pid: target.process_pid,
                metadata: target.process_metadata.clone(),
            },
        })
    }

    pub(crate) fn recent(&self) -> Option<&Owner> {
        (self.at.elapsed() < std::time::Duration::from_secs(2)).then_some(&self.owner)
    }
}

pub(crate) fn available() -> bool {
    #[cfg(target_os = "android")]
    {
        return android::address().is_some();
    }
    #[cfg(target_os = "macos")]
    {
        return macos::available();
    }
    #[cfg(not(any(target_os = "android", target_os = "macos")))]
    {
        cfg!(any(windows, target_os = "linux"))
    }
}

pub(crate) async fn find(
    network: Option<NetworkKind>,
    ip: Option<IpAddr>,
    port: u16,
    peer: Option<SocketAddr>,
) -> Option<Owner> {
    #[cfg(any(
        windows,
        target_os = "linux",
        target_os = "macos",
        target_os = "android"
    ))]
    {
        let (network, ip) = (network?, ip?.to_canonical());
        if port == 0 || ip.is_unspecified() {
            return None;
        }
        let source = SocketAddr::new(ip, port);
        #[cfg(target_os = "android")]
        let peer = Some(peer?);
        static LOOKUPS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
        let permit = LOOKUPS.acquire().await.ok()?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            find_blocking(network, source, peer)
        })
        .await
        .ok()
        .flatten()
    }
    #[cfg(not(any(
        windows,
        target_os = "linux",
        target_os = "macos",
        target_os = "android"
    )))]
    {
        let _ = (network, ip, port, peer);
        None
    }
}

/// Collect platform process metadata for `pid` (used by lineage parent walking).
pub fn collect_metadata(pid: u32) -> Option<ProcessMetadata> {
    #[cfg(windows)]
    {
        windows::collect_metadata(pid)
    }
    #[cfg(target_os = "linux")]
    {
        linux::collect_metadata(pid)
    }
    #[cfg(target_os = "macos")]
    {
        macos::collect_metadata(pid)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = pid;
        None
    }
}

/// Platform check for whether `pid` belongs to the named Windows Job Object.
pub fn is_process_in_job(pid: u32, job_id: &str) -> bool {
    #[cfg(windows)]
    {
        windows::is_process_in_job(pid, job_id)
    }
    #[cfg(not(windows))]
    {
        let _ = (pid, job_id);
        false
    }
}

#[cfg(any(
    windows,
    target_os = "linux",
    target_os = "macos",
    target_os = "android"
))]
fn find_blocking(
    network: NetworkKind,
    source: SocketAddr,
    peer: Option<SocketAddr>,
) -> Option<Owner> {
    #[cfg(target_os = "macos")]
    {
        macos::find(network, source, peer)
    }
    #[cfg(target_os = "linux")]
    {
        linux::find(network, source, peer)
    }
    #[cfg(windows)]
    {
        windows::find(network, source, peer)
    }
    #[cfg(target_os = "android")]
    {
        android::query(network, source, peer?)
    }
}

#[cfg(target_os = "android")]
mod android {
    use super::*;
    use std::io::{Read, Write};
    use std::os::android::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr as UnixAddr, UnixStream};
    use std::sync::OnceLock;
    use std::time::Duration;

    pub(super) fn address() -> Option<&'static UnixAddr> {
        static ADDRESS: OnceLock<Option<UnixAddr>> = OnceLock::new();
        ADDRESS
            .get_or_init(|| {
                let name = std::env::var("BILLOW_ANDROID_PROCESS_SOCKET").ok()?;
                UnixAddr::from_abstract_name(name.as_bytes()).ok()
            })
            .as_ref()
    }

    pub(super) fn query(
        network: NetworkKind,
        source: SocketAddr,
        peer: SocketAddr,
    ) -> Option<Owner> {
        let mut socket = UnixStream::connect_addr(address()?).ok()?;
        let timeout = Some(Duration::from_millis(100));
        socket.set_read_timeout(timeout).ok()?;
        socket.set_write_timeout(timeout).ok()?;
        let protocol = if network == NetworkKind::Tcp { 6 } else { 17 };
        writeln!(
            &mut socket,
            "{protocol} {} {} {} {}",
            source.ip(),
            source.port(),
            peer.ip().to_canonical(),
            peer.port()
        )
        .ok()?;
        let mut answer = String::new();
        socket.take(512).read_to_string(&mut answer).ok()?;
        let (uid, package) = answer.strip_suffix('\n')?.split_once('\t')?;
        let uid = uid.parse::<u32>().ok()?;
        Some(Owner {
            name: (!package.is_empty()).then(|| package.to_owned()),
            path: None,
            uid: Some(uid),
            pid: None,
            metadata: None,
        })
    }
}

#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "linux")]
mod linux;

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod transfer_tests {
    use super::*;
    use std::net::{TcpListener, TcpStream, UdpSocket};
    use std::os::fd::OwnedFd;
    use std::path::Path;
    use std::process::{Command, Stdio};

    async fn transfer(network: NetworkKind, fd: OwnedFd, source: SocketAddr, peer: SocketAddr) {
        let identify = || find(Some(network), Some(source.ip()), source.port(), Some(peer));
        let parent = identify().await.unwrap().path.unwrap();
        assert_eq!(
            Path::new(&parent).canonicalize().unwrap(),
            std::env::current_exe().unwrap().canonicalize().unwrap()
        );

        // A helper now owns the same open socket. Both endpoint addresses stay fixed.
        let mut child = Command::new("/bin/cat")
            .stdin(Stdio::from(fd))
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let owner = identify().await;
        let _ = child.kill();
        child.wait().unwrap();
        let actual = owner
            .and_then(|o| o.path)
            .map(|p| std::fs::canonicalize(p).unwrap());
        assert_eq!(actual, Some(Path::new("/bin/cat").canonicalize().unwrap()));
    }

    #[tokio::test]
    async fn identifies_new_holder_of_udp_socket() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let peer = server.local_addr().unwrap();
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client.connect(peer).unwrap();
        let source = client.local_addr().unwrap();
        transfer(NetworkKind::Udp, client.into(), source, peer).await;
    }

    #[tokio::test]
    async fn identifies_new_holder_of_tcp_socket() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = server.local_addr().unwrap();
        let client = TcpStream::connect(peer).unwrap();
        let source = client.local_addr().unwrap();
        transfer(NetworkKind::Tcp, client.into(), source, peer).await;
    }
}
