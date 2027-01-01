//! Windows Name Resolution Policy Table (NRPT) split-DNS reader, matcher, and
//! system DNS resolver cache flush (R2).
//!
//! Resolution priority enforced by [`crate::dns::DnsService`]:
//! `Custom nameserver-policy > Windows NRPT > Built-in / fallback / main`.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};

use super::{NameServer, NameServerNet};

/// One active Windows NRPT split-DNS rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NrptRule {
    pub rule_id: String,
    pub namespaces: Vec<String>,
    pub servers: Vec<SocketAddr>,
}

#[derive(Debug, Clone)]
struct CompiledEntry {
    /// Lowercased domain without leading or trailing dot.
    domain: String,
    /// `true` for suffix rules (originally starting with `.`), matching the
    /// apex and any subdomain; `false` for exact-host rules.
    suffix: bool,
    /// Higher score wins when multiple NRPT rules overlap.
    specificity: usize,
    servers: Vec<NameServer>,
}

/// Compiled, immutable lookup table of Windows NRPT rules.
#[derive(Debug, Default, Clone)]
pub struct NrptTable {
    rules: Vec<NrptRule>,
    entries: Vec<CompiledEntry>,
}

impl NrptTable {
    pub fn from_rules(rules: Vec<NrptRule>) -> Self {
        let mut entries = Vec::new();
        for rule in &rules {
            if rule.servers.is_empty() {
                continue;
            }
            let servers: Vec<NameServer> = rule
                .servers
                .iter()
                .map(|addr| NameServer {
                    net: NameServerNet::Udp,
                    host: addr.ip().to_string(),
                    port: addr.port(),
                    path: String::new(),
                    params: BTreeMap::new(),
                    proxy: None,
                    plain_http: false,
                    respect_rules: false,
                    prefer_h3: false,
                })
                .collect();
            for raw_ns in &rule.namespaces {
                let trimmed = raw_ns.trim().trim_end_matches('.');
                if trimmed.is_empty() {
                    continue;
                }
                let (suffix, clean) = if let Some(rest) = trimmed.strip_prefix('.') {
                    (true, rest)
                } else {
                    (false, trimmed)
                };
                if clean.is_empty() {
                    continue;
                }
                let domain = clean.to_ascii_lowercase();
                let specificity = if suffix {
                    domain.len()
                } else {
                    domain.len() + 1024
                };
                entries.push(CompiledEntry {
                    domain,
                    suffix,
                    specificity,
                    servers: servers.clone(),
                });
            }
        }
        entries.sort_by(|a, b| b.specificity.cmp(&a.specificity));
        Self { rules, entries }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn rules(&self) -> &[NrptRule] {
        &self.rules
    }

    pub fn match_servers(&self, host: &str) -> Option<&[NameServer]> {
        let normalized = host.trim().trim_end_matches('.').to_ascii_lowercase();
        if normalized.is_empty() {
            return None;
        }
        for entry in &self.entries {
            if entry.suffix {
                if normalized == entry.domain
                    || (normalized.len() > entry.domain.len()
                        && normalized.ends_with(&entry.domain)
                        && normalized.as_bytes()[normalized.len() - entry.domain.len() - 1]
                            == b'.')
                {
                    return Some(&entry.servers);
                }
            } else if normalized == entry.domain {
                return Some(&entry.servers);
            }
        }
        None
    }
}

/// Parse a Windows NRPT `GenericDNSServers` string (semicolon/comma/space
/// separated IPs or `ip:port` / `[ipv6]:port`, defaulting to port 53).
pub fn parse_nrpt_servers(raw: &str) -> Vec<SocketAddr> {
    let mut out = Vec::new();
    for token in raw.split(|c: char| matches!(c, ';' | ',' | '\0') || c.is_whitespace()) {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        let addr = token
            .parse::<SocketAddr>()
            .ok()
            .or_else(|| token.parse::<IpAddr>().ok().map(|ip| SocketAddr::new(ip, 53)));
        if let Some(addr) = addr {
            if addr.port() != 0 && !addr.ip().is_unspecified() && !out.contains(&addr) {
                out.push(addr);
            }
        }
    }
    out
}

/// Parse null-delimited UTF-16 `REG_MULTI_SZ` or `REG_SZ` strings.
pub fn parse_utf16_multi_sz(units: &[u16]) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0;
    for (idx, &unit) in units.iter().enumerate() {
        if unit == 0 {
            if idx > start {
                let s = String::from_utf16_lossy(&units[start..idx]).trim().to_string();
                if !s.is_empty() {
                    out.push(s);
                }
            }
            start = idx + 1;
        }
    }
    if start < units.len() {
        let s = String::from_utf16_lossy(&units[start..]).trim().to_string();
        if !s.is_empty() {
            out.push(s);
        }
    }
    out
}

/// Read active Windows NRPT split-DNS rules from both Group Policy and local
/// `DnsPolicyConfig` registry hives. Returns empty on non-Windows platforms.
pub fn read_windows_nrpt_rules() -> Vec<NrptRule> {
    #[cfg(windows)]
    {
        windows_impl::read_registry_nrpt()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Flush the operating system DNS resolver cache (`DnsFlushResolverCache` on
/// Windows). Returns `true` when the OS flush succeeded.
pub fn flush_system_dns_cache() -> bool {
    #[cfg(windows)]
    {
        windows_impl::flush_resolver_cache()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use std::ffi::c_void;
    use std::sync::OnceLock;

    const HKEY_LOCAL_MACHINE: isize = -2147483646; // 0x80000002
    const KEY_READ: u32 = 0x20019;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_NO_MORE_ITEMS: i32 = 259;
    const REG_SZ: u32 = 1;
    const REG_DWORD: u32 = 4;
    const REG_MULTI_SZ: u32 = 7;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegOpenKeyExW(
            hkey: isize,
            sub_key: *const u16,
            options: u32,
            sam_desired: u32,
            result: *mut isize,
        ) -> i32;
        fn RegEnumKeyExW(
            hkey: isize,
            index: u32,
            name: *mut u16,
            name_len: *mut u32,
            reserved: *mut u32,
            class: *mut u16,
            class_len: *mut u32,
            last_write: *mut c_void,
        ) -> i32;
        fn RegQueryValueExW(
            hkey: isize,
            value_name: *const u16,
            reserved: *mut u32,
            kind: *mut u32,
            data: *mut u8,
            data_len: *mut u32,
        ) -> i32;
        fn RegCloseKey(hkey: isize) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(file_name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, proc_name: *const u8) -> *mut c_void;
    }

    struct OwnedKey(isize);

    impl OwnedKey {
        fn open(root: isize, subkey: &str) -> Option<Self> {
            let mut wide: Vec<u16> = subkey.encode_utf16().collect();
            wide.push(0);
            let mut handle: isize = 0;
            let status = unsafe { RegOpenKeyExW(root, wide.as_ptr(), 0, KEY_READ, &mut handle) };
            (status == ERROR_SUCCESS && handle != 0).then_some(Self(handle))
        }
    }

    impl Drop for OwnedKey {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe {
                    RegCloseKey(self.0);
                }
            }
        }
    }

    fn query_strings(key: isize, name: &str) -> Vec<String> {
        let mut wide_name: Vec<u16> = name.encode_utf16().collect();
        wide_name.push(0);
        let mut kind = 0u32;
        let mut bytes = 0u32;
        let status = unsafe {
            RegQueryValueExW(
                key,
                wide_name.as_ptr(),
                std::ptr::null_mut(),
                &mut kind,
                std::ptr::null_mut(),
                &mut bytes,
            )
        };
        if status != ERROR_SUCCESS || bytes == 0 || bytes > 64 * 1024 {
            return Vec::new();
        }
        if kind != REG_SZ && kind != REG_MULTI_SZ {
            return Vec::new();
        }
        let mut buf = vec![0u8; bytes as usize];
        let status = unsafe {
            RegQueryValueExW(
                key,
                wide_name.as_ptr(),
                std::ptr::null_mut(),
                &mut kind,
                buf.as_mut_ptr(),
                &mut bytes,
            )
        };
        if status != ERROR_SUCCESS {
            return Vec::new();
        }
        let units: Vec<u16> = buf[..bytes as usize]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        parse_utf16_multi_sz(&units)
    }

    fn query_dword(key: isize, name: &str) -> Option<u32> {
        let mut wide_name: Vec<u16> = name.encode_utf16().collect();
        wide_name.push(0);
        let mut kind = 0u32;
        let mut value = 0u32;
        let mut bytes = 4u32;
        let status = unsafe {
            RegQueryValueExW(
                key,
                wide_name.as_ptr(),
                std::ptr::null_mut(),
                &mut kind,
                (&mut value as *mut u32).cast(),
                &mut bytes,
            )
        };
        (status == ERROR_SUCCESS && kind == REG_DWORD && bytes == 4).then_some(value)
    }

    pub(super) fn read_registry_nrpt() -> Vec<NrptRule> {
        const PATHS: [&str; 2] = [
            r"SOFTWARE\Policies\Microsoft\Windows NT\DNSClient\DnsPolicyConfig",
            r"SYSTEM\CurrentControlSet\Services\Dnscache\Parameters\DnsPolicyConfig",
        ];
        let mut rules = Vec::new();
        for base in PATHS {
            let Some(root) = OwnedKey::open(HKEY_LOCAL_MACHINE, base) else {
                continue;
            };
            let mut idx = 0u32;
            loop {
                let mut name_buf = [0u16; 256];
                let mut name_len = name_buf.len() as u32;
                let status = unsafe {
                    RegEnumKeyExW(
                        root.0,
                        idx,
                        name_buf.as_mut_ptr(),
                        &mut name_len,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    )
                };
                if status == ERROR_NO_MORE_ITEMS {
                    break;
                }
                idx += 1;
                if status != ERROR_SUCCESS || name_len == 0 {
                    continue;
                }
                let sub_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
                let Some(sub_key) = OwnedKey::open(root.0, &sub_name) else {
                    continue;
                };
                // ConfigOptions bit 0x8 enables GenericDNSServers when set.
                // If ConfigOptions is explicitly 0, the rule is disabled.
                if let Some(opts) = query_dword(sub_key.0, "ConfigOptions") {
                    if opts == 0 {
                        continue;
                    }
                }
                let namespaces = query_strings(sub_key.0, "Name");
                if namespaces.is_empty() {
                    continue;
                }
                let server_strings = query_strings(sub_key.0, "GenericDNSServers");
                let servers = parse_nrpt_servers(&server_strings.join(";"));
                if servers.is_empty() {
                    continue;
                }
                rules.push(NrptRule {
                    rule_id: sub_name,
                    namespaces,
                    servers,
                });
            }
        }
        rules
    }

    type DnsFlushFn = unsafe extern "system" fn() -> i32;

    pub(super) fn flush_resolver_cache() -> bool {
        static FN: OnceLock<Option<DnsFlushFn>> = OnceLock::new();
        let Some(func) = *FN.get_or_init(|| {
            let dll: Vec<u16> = "dnsapi.dll\0".encode_utf16().collect();
            let module = unsafe { LoadLibraryW(dll.as_ptr()) };
            if module.is_null() {
                return None;
            }
            let ptr = unsafe { GetProcAddress(module, b"DnsFlushResolverCache\0".as_ptr()) };
            (!ptr.is_null())
                .then(|| unsafe { std::mem::transmute::<*mut c_void, DnsFlushFn>(ptr) })
        }) else {
            return false;
        };
        unsafe { func() != 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nrpt_servers_and_matches_most_specific_namespace() {
        let servers = parse_nrpt_servers("100.100.100.100; 10.0.0.53:5353, [fd7a:115c:a1e0::53]:53; 0.0.0.0");
        assert_eq!(
            servers,
            vec![
                "100.100.100.100:53".parse::<SocketAddr>().unwrap(),
                "10.0.0.53:5353".parse::<SocketAddr>().unwrap(),
                "[fd7a:115c:a1e0::53]:53".parse::<SocketAddr>().unwrap(),
            ]
        );

        let table = NrptTable::from_rules(vec![
            NrptRule {
                rule_id: "broad".into(),
                namespaces: vec![".corp.internal".into()],
                servers: vec!["10.0.0.1:53".parse().unwrap()],
            },
            NrptRule {
                rule_id: "narrow".into(),
                namespaces: vec![".dev.corp.internal".into()],
                servers: vec!["10.0.0.2:53".parse().unwrap()],
            },
            NrptRule {
                rule_id: "exact".into(),
                namespaces: vec!["git.corp.internal".into()],
                servers: vec!["10.0.0.3:53".parse().unwrap()],
            },
        ]);

        assert_eq!(
            table.match_servers("api.corp.internal").unwrap()[0].host,
            "10.0.0.1"
        );
        assert_eq!(
            table.match_servers("corp.internal").unwrap()[0].host,
            "10.0.0.1"
        );
        assert_eq!(
            table.match_servers("ci.dev.corp.internal").unwrap()[0].host,
            "10.0.0.2"
        );
        assert_eq!(
            table.match_servers("git.corp.internal").unwrap()[0].host,
            "10.0.0.3"
        );
        assert!(table.match_servers("notcorp.internal").is_none());
        assert!(table.match_servers("example.com").is_none());
    }

    #[test]
    fn parses_utf16_multi_sz_entries() {
        let mut units: Vec<u16> = ".ts.net\0.corp.local\0\0".encode_utf16().collect();
        assert_eq!(parse_utf16_multi_sz(&units), vec![".ts.net", ".corp.local"]);
        units.pop();
        assert_eq!(parse_utf16_multi_sz(&units), vec![".ts.net", ".corp.local"]);
    }
}
