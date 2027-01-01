//! Windows process attribution with TCP/UDP 4-tuple remote validation,
//! Fail-Closed conflict handling, and rich process metadata collection
//! (`PID`, `CreationTime`, `PPID`, `image_path`, `cmdline`, `cwd`,
//! `msix_package_family`, nested Job membership).

use std::ffi::c_void;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use super::lineage::{redact_cmdline, ProcessMetadata};
use super::{NetworkKind, Owner};

const AF_INET: u32 = 2;
const AF_INET6: u32 = 23;
const TCP_TABLE_OWNER_PID_CONNECTIONS: u32 = 4;
const UDP_TABLE_OWNER_PID: u32 = 1;

const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const PROCESS_VM_READ: u32 = 0x0010;
const JOB_OBJECT_QUERY: u32 = 0x0004;
const ERROR_SUCCESS: i32 = 0;
const ERROR_INSUFFICIENT_BUFFER: i32 = 122;

/// Parsed row from `GetExtendedTcpTable(TCP_TABLE_OWNER_PID_CONNECTIONS)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TcpRow {
    pub local: SocketAddr,
    pub remote: SocketAddr,
    pub state: u32,
    pub pid: u32,
}

/// Parsed row from `GetExtendedUdpTable(UDP_TABLE_OWNER_PID)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UdpRow {
    pub local: SocketAddr,
    pub pid: u32,
}

/// Select the owning PID from Windows TCP rows using full 4-tuple validation
/// and Fail-Closed conflict handling.
///
/// * Accepts active connection states `3..=10` (`SYN_SENT` through `LAST_ACK`),
///   excluding `CLOSED`, `LISTEN`, `TIME_WAIT` and `DELETE_TCB`.
/// * Canonicalizes IPv4-mapped IPv6 addresses (`::ffff:a.b.c.d` -> `a.b.c.d`).
/// * When `peer` is `Some`, requires exact remote `(ip, port)` match.
/// * If two distinct PIDs match the same 4-tuple, fails closed (`None`).
pub(crate) fn select_tcp_pid(
    rows: &[TcpRow],
    source: SocketAddr,
    peer: Option<SocketAddr>,
) -> Option<u32> {
    let source_ip = source.ip().to_canonical();
    let peer = peer.map(|p| SocketAddr::new(p.ip().to_canonical(), p.port()));
    let mut matched: Option<u32> = None;
    for row in rows {
        if !matches!(row.state, 3..=10) {
            continue;
        }
        if row.local.port() != source.port() || row.local.ip().to_canonical() != source_ip {
            continue;
        }
        if let Some(expected_peer) = peer {
            if row.remote.port() != expected_peer.port()
                || row.remote.ip().to_canonical() != expected_peer.ip()
            {
                continue;
            }
        }
        if let Some(prev) = matched {
            if prev != row.pid {
                // Conflict across distinct PIDs: Fail-Closed.
                return None;
            }
        } else {
            matched = Some(row.pid);
        }
    }
    matched
}

/// Select the owning PID from Windows UDP rows with exact-over-wildcard
/// precedence, local-source guard, and Fail-Closed conflict handling.
pub(crate) fn select_udp_pid(
    rows: &[UdpRow],
    source: SocketAddr,
    source_is_local: bool,
) -> Option<u32> {
    let source_ip = source.ip().to_canonical();
    let mut exact: Option<u32> = None;
    let mut exact_ambiguous = false;
    let mut wildcard: Option<u32> = None;
    let mut wildcard_ambiguous = false;

    for row in rows {
        if row.local.port() != source.port() {
            continue;
        }
        let local_ip = row.local.ip().to_canonical();
        if local_ip == source_ip {
            if exact.replace(row.pid).is_some_and(|prev| prev != row.pid) {
                exact_ambiguous = true;
            }
        } else if local_ip.is_unspecified()
            && (local_ip.is_ipv4() == source_ip.is_ipv4() || local_ip.is_ipv6())
        {
            if wildcard.replace(row.pid).is_some_and(|prev| prev != row.pid) {
                wildcard_ambiguous = true;
            }
        }
    }

    if exact.is_some() {
        (!exact_ambiguous).then_some(exact).flatten()
    } else if source_is_local {
        (!wildcard_ambiguous).then_some(wildcard).flatten()
    } else {
        None
    }
}

type TableFn = unsafe extern "system" fn(*mut c_void, *mut u32, i32, u32, u32, u32) -> u32;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct FileTime {
    low: u32,
    high: u32,
}

#[repr(C)]
struct ProcessBasicInformation {
    reserved1: *mut c_void,
    peb_base_address: *mut c_void,
    reserved2: [*mut c_void; 2],
    unique_process_id: usize,
    inherited_from_unique_process_id: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    #[cfg(target_pointer_width = "64")]
    _pad: u32,
    buffer: *const u16,
}

#[link(name = "iphlpapi")]
unsafe extern "system" {
    fn GetExtendedTcpTable(
        table: *mut c_void,
        size: *mut u32,
        sort: i32,
        family: u32,
        class: u32,
        reserved: u32,
    ) -> u32;
    fn GetExtendedUdpTable(
        table: *mut c_void,
        size: *mut u32,
        sort: i32,
        family: u32,
        class: u32,
        reserved: u32,
    ) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn QueryFullProcessImageNameW(
        handle: *mut c_void,
        flags: u32,
        path: *mut u16,
        size: *mut u32,
    ) -> i32;
    fn GetProcessTimes(
        handle: *mut c_void,
        creation: *mut FileTime,
        exit: *mut FileTime,
        kernel: *mut FileTime,
        user: *mut FileTime,
    ) -> i32;
    fn ReadProcessMemory(
        handle: *mut c_void,
        base_address: *const c_void,
        buffer: *mut c_void,
        size: usize,
        bytes_read: *mut usize,
    ) -> i32;
    fn GetModuleHandleW(module_name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, proc_name: *const u8) -> *mut c_void;
    fn OpenJobObjectW(desired_access: u32, inherit_handles: i32, name: *const u16) -> *mut c_void;
    fn IsProcessInJob(process: *mut c_void, job: *mut c_void, result: *mut i32) -> i32;
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationProcess(
        process_handle: *mut c_void,
        process_information_class: u32,
        process_information: *mut c_void,
        process_information_length: u32,
        return_length: *mut u32,
    ) -> i32;
}

struct OwnedHandle(*mut c_void);

impl OwnedHandle {
    fn new(raw: *mut c_void) -> Option<Self> {
        (!raw.is_null()).then_some(Self(raw))
    }

    fn raw(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

pub(super) fn find(
    network: NetworkKind,
    source: SocketAddr,
    peer: Option<SocketAddr>,
) -> Option<Owner> {
    let pid = match network {
        NetworkKind::Tcp => find_tcp_pid(source, peer)?,
        NetworkKind::Udp => find_udp_pid(source)?,
    };
    let meta = collect_metadata(pid)?;
    super::lineage::global_tracker().observe_live(meta.clone());
    Some(Owner {
        name: meta.name.clone(),
        path: meta.image_path.clone(),
        uid: None,
        pid: Some(pid),
        metadata: Some(Arc::new(meta)),
    })
}

fn find_tcp_pid(source: SocketAddr, peer: Option<SocketAddr>) -> Option<u32> {
    let mut rows = Vec::new();
    let canonical_src = source.ip().to_canonical();
    if canonical_src.is_ipv4() {
        if let Some(raw) = read_table(
            GetExtendedTcpTable as TableFn,
            AF_INET,
            TCP_TABLE_OWNER_PID_CONNECTIONS,
        ) {
            parse_tcp4_rows(&raw, &mut rows);
        }
    }
    // Always scan AF_INET6 too so dual-stack IPv4-mapped sockets are visible.
    if let Some(raw) = read_table(
        GetExtendedTcpTable as TableFn,
        AF_INET6,
        TCP_TABLE_OWNER_PID_CONNECTIONS,
    ) {
        parse_tcp6_rows(&raw, &mut rows);
    }
    select_tcp_pid(&rows, source, peer)
}

fn find_udp_pid(source: SocketAddr) -> Option<u32> {
    let mut rows = Vec::new();
    let canonical_src = source.ip().to_canonical();
    if canonical_src.is_ipv4() {
        if let Some(raw) = read_table(GetExtendedUdpTable as TableFn, AF_INET, UDP_TABLE_OWNER_PID)
        {
            parse_udp4_rows(&raw, &mut rows);
        }
    }
    if let Some(raw) = read_table(GetExtendedUdpTable as TableFn, AF_INET6, UDP_TABLE_OWNER_PID) {
        parse_udp6_rows(&raw, &mut rows);
    }
    let local = is_local_address(canonical_src);
    select_udp_pid(&rows, source, local)
}

fn read_dword(bytes: &[u8]) -> u32 {
    u32::from_ne_bytes(bytes[..4].try_into().expect("DWORD"))
}

fn parse_tcp4_rows(raw: &[u8], out: &mut Vec<TcpRow>) {
    if raw.len() < 4 {
        return;
    }
    let count = read_dword(raw) as usize;
    for row in raw[4..].chunks_exact(24).take(count) {
        let state = read_dword(&row[0..4]);
        let local_ip = IpAddr::V4(Ipv4Addr::new(row[4], row[5], row[6], row[7]));
        let local_port = u16::from_be_bytes([row[8], row[9]]);
        let remote_ip = IpAddr::V4(Ipv4Addr::new(row[12], row[13], row[14], row[15]));
        let remote_port = u16::from_be_bytes([row[16], row[17]]);
        let pid = read_dword(&row[20..24]);
        out.push(TcpRow {
            local: SocketAddr::new(local_ip, local_port),
            remote: SocketAddr::new(remote_ip, remote_port),
            state,
            pid,
        });
    }
}

fn parse_tcp6_rows(raw: &[u8], out: &mut Vec<TcpRow>) {
    if raw.len() < 4 {
        return;
    }
    let count = read_dword(raw) as usize;
    for row in raw[4..].chunks_exact(56).take(count) {
        let local_bytes: [u8; 16] = row[0..16].try_into().expect("IPv6");
        let local_port = u16::from_be_bytes([row[20], row[21]]);
        let remote_bytes: [u8; 16] = row[24..40].try_into().expect("IPv6");
        let remote_port = u16::from_be_bytes([row[44], row[45]]);
        let state = read_dword(&row[48..52]);
        let pid = read_dword(&row[52..56]);
        out.push(TcpRow {
            local: SocketAddr::new(IpAddr::V6(Ipv6Addr::from(local_bytes)), local_port),
            remote: SocketAddr::new(IpAddr::V6(Ipv6Addr::from(remote_bytes)), remote_port),
            state,
            pid,
        });
    }
}

fn parse_udp4_rows(raw: &[u8], out: &mut Vec<UdpRow>) {
    if raw.len() < 4 {
        return;
    }
    let count = read_dword(raw) as usize;
    for row in raw[4..].chunks_exact(12).take(count) {
        let local_ip = IpAddr::V4(Ipv4Addr::new(row[0], row[1], row[2], row[3]));
        let local_port = u16::from_be_bytes([row[4], row[5]]);
        let pid = read_dword(&row[8..12]);
        out.push(UdpRow {
            local: SocketAddr::new(local_ip, local_port),
            pid,
        });
    }
}

fn parse_udp6_rows(raw: &[u8], out: &mut Vec<UdpRow>) {
    if raw.len() < 4 {
        return;
    }
    let count = read_dword(raw) as usize;
    for row in raw[4..].chunks_exact(28).take(count) {
        let local_bytes: [u8; 16] = row[0..16].try_into().expect("IPv6");
        let local_port = u16::from_be_bytes([row[20], row[21]]);
        let pid = read_dword(&row[24..28]);
        out.push(UdpRow {
            local: SocketAddr::new(IpAddr::V6(Ipv6Addr::from(local_bytes)), local_port),
            pid,
        });
    }
}

fn read_table(table: TableFn, family: u32, class: u32) -> Option<Vec<u8>> {
    let mut size = 0;
    let mut data: Vec<u8> = Vec::new();
    for _ in 0..3 {
        let ptr = if data.is_empty() {
            std::ptr::null_mut()
        } else {
            data.as_mut_ptr().cast()
        };
        match unsafe { table(ptr, &mut size, 0, family, class, 0) } {
            0 if data.len() >= 4 => return Some(data),
            122 if (4..=8 * 1024 * 1024).contains(&size) => data.resize(size as usize, 0),
            _ => return None,
        }
    }
    None
}

fn is_local_address(ip: IpAddr) -> bool {
    if ip.is_loopback() {
        return true;
    }
    let mut found = false;
    let _ = crate::dns::interface_addresses::visit_ip_addresses(|local| {
        if local.to_canonical() == ip {
            found = true;
        }
    });
    found
}

/// Collect full Windows process metadata for `pid`.
pub(crate) fn collect_metadata(pid: u32) -> Option<ProcessMetadata> {
    if pid == 0 {
        return None;
    }
    if pid == 4 {
        return Some(ProcessMetadata {
            pid: 4,
            creation_time: 0,
            ppid: Some(0),
            name: Some(":System".into()),
            image_path: Some(":System".into()),
            cmdline: None,
            redacted_cmdline: None,
            cwd: None,
            msix_package_family: None,
            uid: None,
        });
    }
    let (handle, can_read_vm) = match OwnedHandle::new(unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid)
    }) {
        Some(h) => (h, true),
        None => (
            OwnedHandle::new(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })?,
            false,
        ),
    };

    let image_path = query_image_path(handle.raw())?;
    let name = Path::new(&image_path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned());
    let creation_time = query_creation_time(handle.raw()).unwrap_or(0);
    let (ppid, peb_addr) = query_basic_info(handle.raw());
    let (cmdline, cwd) = if can_read_vm {
        peb_addr
            .map(|peb| read_peb_strings(handle.raw(), peb))
            .unwrap_or((None, None))
    } else {
        (None, None)
    };
    let redacted_cmdline = cmdline.as_deref().map(redact_cmdline);
    let msix_package_family = query_msix_package_family(handle.raw());

    Some(ProcessMetadata {
        pid,
        creation_time,
        ppid,
        name,
        image_path: Some(image_path),
        cmdline,
        redacted_cmdline,
        cwd,
        msix_package_family,
        uid: None,
    })
}

/// Check if `pid` belongs to the named Windows Job Object `job_id`.
pub(crate) fn is_process_in_job(pid: u32, job_id: &str) -> bool {
    if pid == 0 || job_id.is_empty() {
        return false;
    }
    let Some(process) =
        OwnedHandle::new(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })
    else {
        return false;
    };
    let mut wide: Vec<u16> = job_id.encode_utf16().collect();
    wide.push(0);
    let Some(job) = OwnedHandle::new(unsafe { OpenJobObjectW(JOB_OBJECT_QUERY, 0, wide.as_ptr()) })
    else {
        return false;
    };
    let mut inside: i32 = 0;
    unsafe { IsProcessInJob(process.raw(), job.raw(), &mut inside) != 0 && inside != 0 }
}

fn query_image_path(handle: *mut c_void) -> Option<String> {
    let mut path = vec![0u16; 512];
    let mut length = path.len() as u32;
    let mut ok = unsafe { QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut length) };
    if ok == 0 && std::io::Error::last_os_error().raw_os_error() == Some(ERROR_INSUFFICIENT_BUFFER)
    {
        path.resize(32_768, 0);
        length = path.len() as u32;
        ok = unsafe { QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut length) };
    }
    (ok != 0).then(|| String::from_utf16_lossy(&path[..length as usize]))
}

fn query_creation_time(handle: *mut c_void) -> Option<u64> {
    let mut creation = FileTime::default();
    let mut exit = FileTime::default();
    let mut kernel = FileTime::default();
    let mut user = FileTime::default();
    let ok = unsafe {
        GetProcessTimes(
            handle,
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    (ok != 0).then_some(((creation.high as u64) << 32) | (creation.low as u64))
}

fn query_basic_info(handle: *mut c_void) -> (Option<u32>, Option<*mut c_void>) {
    let mut info = ProcessBasicInformation {
        reserved1: std::ptr::null_mut(),
        peb_base_address: std::ptr::null_mut(),
        reserved2: [std::ptr::null_mut(); 2],
        unique_process_id: 0,
        inherited_from_unique_process_id: 0,
    };
    let mut ret_len = 0u32;
    let status = unsafe {
        NtQueryInformationProcess(
            handle,
            0, // ProcessBasicInformation
            (&mut info as *mut ProcessBasicInformation).cast(),
            std::mem::size_of::<ProcessBasicInformation>() as u32,
            &mut ret_len,
        )
    };
    if status < 0 {
        return (None, None);
    }
    let ppid = u32::try_from(info.inherited_from_unique_process_id)
        .ok()
        .filter(|&p| p != 0);
    let peb = (!info.peb_base_address.is_null()).then_some(info.peb_base_address);
    (ppid, peb)
}

fn read_peb_strings(handle: *mut c_void, peb_addr: *mut c_void) -> (Option<String>, Option<String>) {
    #[cfg(target_pointer_width = "64")]
    const PEB_PARAMS_OFFSET: usize = 0x20;
    #[cfg(target_pointer_width = "64")]
    const PARAMS_CWD_OFFSET: usize = 0x38;
    #[cfg(target_pointer_width = "64")]
    const PARAMS_CMDLINE_OFFSET: usize = 0x70;

    #[cfg(target_pointer_width = "32")]
    const PEB_PARAMS_OFFSET: usize = 0x10;
    #[cfg(target_pointer_width = "32")]
    const PARAMS_CWD_OFFSET: usize = 0x24;
    #[cfg(target_pointer_width = "32")]
    const PARAMS_CMDLINE_OFFSET: usize = 0x40;

    let mut params_ptr: usize = 0;
    if !read_remote(
        handle,
        (peb_addr as usize).wrapping_add(PEB_PARAMS_OFFSET) as *const c_void,
        (&mut params_ptr as *mut usize).cast(),
        std::mem::size_of::<usize>(),
    ) || params_ptr == 0
    {
        return (None, None);
    }

    let read_us = |offset: usize| -> Option<String> {
        let mut us = UnicodeString::default();
        if !read_remote(
            handle,
            params_ptr.wrapping_add(offset) as *const c_void,
            (&mut us as *mut UnicodeString).cast(),
            std::mem::size_of::<UnicodeString>(),
        ) {
            return None;
        }
        if us.buffer.is_null() || us.length == 0 {
            return None;
        }
        // Cap remote string reads at 32 KiB (16,384 UTF-16 code units).
        let units = ((us.length as usize) / 2).min(16_384);
        let mut buf = vec![0u16; units];
        if !read_remote(
            handle,
            us.buffer.cast(),
            buf.as_mut_ptr().cast(),
            units * 2,
        ) {
            return None;
        }
        let text = String::from_utf16_lossy(&buf)
            .trim_end_matches('\0')
            .to_string();
        (!text.is_empty()).then_some(text)
    };

    let cmdline = read_us(PARAMS_CMDLINE_OFFSET);
    let cwd = read_us(PARAMS_CWD_OFFSET);
    (cmdline, cwd)
}

fn read_remote(handle: *mut c_void, addr: *const c_void, out: *mut c_void, size: usize) -> bool {
    let mut read = 0usize;
    unsafe { ReadProcessMemory(handle, addr, out, size, &mut read) != 0 && read == size }
}

type GetPackageFamilyNameFn = unsafe extern "system" fn(*mut c_void, *mut u32, *mut u16) -> i32;

fn query_msix_package_family(handle: *mut c_void) -> Option<String> {
    static FN: OnceLock<Option<GetPackageFamilyNameFn>> = OnceLock::new();
    let func = (*FN.get_or_init(|| {
        let module_name: Vec<u16> = "kernel32.dll\0".encode_utf16().collect();
        let module = unsafe { GetModuleHandleW(module_name.as_ptr()) };
        if module.is_null() {
            return None;
        }
        let ptr = unsafe { GetProcAddress(module, b"GetPackageFamilyName\0".as_ptr()) };
        (!ptr.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, GetPackageFamilyNameFn>(ptr) })
    }))?;

    let mut len: u32 = 0;
    let status = unsafe { func(handle, &mut len, std::ptr::null_mut()) };
    if status != ERROR_INSUFFICIENT_BUFFER || len == 0 || len > 512 {
        return None;
    }
    let mut buf = vec![0u16; len as usize];
    let status = unsafe { func(handle, &mut len, buf.as_mut_ptr()) };
    if status != ERROR_SUCCESS || len == 0 {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    (end > 0).then(|| String::from_utf16_lossy(&buf[..end]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream, UdpSocket};

    #[test]
    fn tcp_4tuple_validates_remote_and_fails_closed_on_conflict() {
        let src: SocketAddr = "127.0.0.1:50000".parse().unwrap();
        let peer_a: SocketAddr = "127.0.0.1:8080".parse().unwrap();
        let peer_b: SocketAddr = "127.0.0.1:9090".parse().unwrap();

        let rows = vec![
            TcpRow { local: src, remote: peer_a, state: 5, pid: 1001 },
            TcpRow { local: src, remote: peer_b, state: 5, pid: 2002 },
        ];
        // Exact 4-tuple selects the right PID.
        assert_eq!(select_tcp_pid(&rows, src, Some(peer_a)), Some(1001));
        assert_eq!(select_tcp_pid(&rows, src, Some(peer_b)), Some(2002));
        // Wrong remote peer fails closed.
        assert_eq!(
            select_tcp_pid(&rows, src, Some("127.0.0.1:1".parse().unwrap())),
            None
        );
        // Without remote peer, conflicting PIDs fail closed.
        assert_eq!(select_tcp_pid(&rows, src, None), None);

        // Two distinct PIDs claiming the exact same 4-tuple fail closed.
        let conflict = vec![
            TcpRow { local: src, remote: peer_a, state: 5, pid: 1001 },
            TcpRow { local: src, remote: peer_a, state: 5, pid: 3003 },
        ];
        assert_eq!(select_tcp_pid(&conflict, src, Some(peer_a)), None);

        // IPv4-mapped IPv6 row matches canonical IPv4 query.
        let mapped = vec![TcpRow {
            local: "[::ffff:127.0.0.1]:50000".parse().unwrap(),
            remote: "[::ffff:127.0.0.1]:8080".parse().unwrap(),
            state: 5,
            pid: 4004,
        }];
        assert_eq!(select_tcp_pid(&mapped, src, Some(peer_a)), Some(4004));
    }

    #[test]
    fn udp_selection_prefers_exact_guards_non_local_and_fails_closed() {
        let src: SocketAddr = "127.0.0.1:53000".parse().unwrap();
        let rows = vec![
            UdpRow { local: "0.0.0.0:53000".parse().unwrap(), pid: 10 },
            UdpRow { local: src, pid: 20 },
        ];
        assert_eq!(select_udp_pid(&rows, src, true), Some(20));

        // Wildcard only matches when source IP is local.
        let wild_only = vec![UdpRow { local: "0.0.0.0:53000".parse().unwrap(), pid: 10 }];
        assert_eq!(select_udp_pid(&wild_only, src, true), Some(10));
        assert_eq!(select_udp_pid(&wild_only, src, false), None);

        // Conflicting wildcard PIDs fail closed.
        let conflict = vec![
            UdpRow { local: "0.0.0.0:53000".parse().unwrap(), pid: 10 },
            UdpRow { local: "[::]:53000".parse().unwrap(), pid: 11 },
        ];
        assert_eq!(select_udp_pid(&conflict, src, true), None);
    }

    #[test]
    fn live_windows_socket_and_current_process_metadata() {
        let pid = std::process::id();
        let meta = collect_metadata(pid).expect("current process metadata");
        assert_eq!(meta.pid, pid);
        assert!(meta.creation_time > 0);
        assert!(meta.ppid.is_some());
        assert!(meta.image_path.is_some());
        assert!(meta.cmdline.is_some());
        assert!(meta.cwd.is_some());

        // Live TCP 4-tuple lookup + mismatched remote fails closed.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = listener.local_addr().unwrap();
        let client = TcpStream::connect(peer).unwrap();
        let source = client.local_addr().unwrap();
        let owner = find(NetworkKind::Tcp, source, Some(peer)).expect("TCP owner");
        assert_eq!(owner.pid, Some(pid));
        assert!(find(NetworkKind::Tcp, source, Some("127.0.0.1:1".parse().unwrap())).is_none());

        // Live UDP lookup.
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let udp_src = udp.local_addr().unwrap();
        let udp_owner = find(NetworkKind::Udp, udp_src, Some(peer)).expect("UDP owner");
        assert_eq!(udp_owner.pid, Some(pid));
    }
}
