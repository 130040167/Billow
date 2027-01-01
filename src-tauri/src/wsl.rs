//! WSL 2 dedicated mixed proxy channel detection, subnet calculation, and command generation (R5).
//!
//! Windows-only runtime probing detects:
//! - `.wslconfig` `[wsl2] networkingMode` (`nat` vs `mirrored`);
//! - Active `vEthernet (WSL*)` virtual adapter IPv4 address and prefix length via `GetAdaptersAddresses`;
//! - Computed NAT subnet CIDR for scoped Windows Firewall rules (`win_firewall::plan_wsl_inbound_rules`);
//! - Standard one-click Shell proxy export snippet (`http_proxy`, `https_proxy`, `all_proxy=socks5h://...`).

#![allow(dead_code)]

use std::net::Ipv4Addr;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::engine::Engine;
use crate::win_firewall::{self, DesiredFirewallRule};

pub const WSL_INBOUND_NAME: &str = "WSL 代理";
pub const DEFAULT_WSL_PORT: u16 = 7898;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WslNetworkMode {
    Nat,
    Mirrored,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WslProxyConfig {
    /// Disabled by default (R1 / R13).
    pub enabled: bool,
    pub port: u16,
    /// Outbound target kind: `"default" | "group" | "node" | "direct"`.
    pub target_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// Allow host & private/LAN ranges direct bypass.
    pub bypass_lan: bool,
    pub udp: bool,
    /// Fail-closed when the bound target group/node is unavailable.
    pub fail_closed: bool,
}

impl Default for WslProxyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_WSL_PORT,
            target_type: "default".to_string(),
            target: None,
            bypass_lan: true,
            udp: true,
            fail_closed: true,
        }
    }
}

impl WslProxyConfig {
    pub fn normalized(mut self) -> Self {
        if self.port == 0 {
            self.port = DEFAULT_WSL_PORT;
        }
        let kind = self.target_type.trim().to_ascii_lowercase();
        self.target_type = match kind.as_str() {
            "group" | "node" | "direct" | "default" => kind,
            _ => "default".to_string(),
        };
        self.target = self
            .target
            .map(|t| t.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_string())
            .filter(|t| !t.is_empty());
        if matches!(self.target_type.as_str(), "default" | "direct") {
            self.target = None;
        }
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WslAdapterInfo {
    pub name: String,
    pub ipv4: String,
    pub prefix_len: u8,
    pub subnet_cidr: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WslDetection {
    pub supported: bool,
    pub wsl_installed: bool,
    pub network_mode: WslNetworkMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wslconfig_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<WslAdapterInfo>,
    #[serde(default)]
    pub listen_addresses: Vec<String>,
    #[serde(default)]
    pub firewall_subnets: Vec<String>,
    pub proxy_host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WslStatus {
    pub config: WslProxyConfig,
    pub detection: WslDetection,
    pub inbound_name: String,
    pub shell_export_command: String,
    pub active: bool,
    pub firewall_synced: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WslListenerPlan {
    pub inbound_name: String,
    pub listen: String,
    pub port: u16,
    pub udp: bool,
    pub bypass_lan: bool,
    pub target_type: String,
    pub target: Option<String>,
    pub fail_closed: bool,
}

/// Computes canonical IPv4 subnet CIDR from host IP and prefix length.
/// Example: `172.24.21.1` + `20` -> `Some("172.24.16.0/20")`.
pub fn compute_ipv4_subnet_cidr(ip: Ipv4Addr, prefix_len: u8) -> Option<String> {
    if prefix_len == 0 || prefix_len > 32 {
        return None;
    }
    let mask = u32::MAX << (32 - u32::from(prefix_len));
    let network = Ipv4Addr::from(u32::from(ip) & mask);
    Some(format!("{network}/{prefix_len}"))
}

/// Returns `true` when an adapter friendly name or description matches a
/// Windows WSL 2 Hyper-V virtual Ethernet adapter (e.g. `vEthernet (WSL)` or
/// `vEthernet (WSL (Hyper-V firewall))`).
pub fn is_wsl_adapter_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    if lower == "wsl" || lower.starts_with("wsl ") || lower.starts_with("wsl(") {
        return true;
    }
    lower.contains("wsl")
        && (lower.contains("vethernet")
            || lower.contains("hyper-v")
            || lower.contains("(wsl"))
}

/// Parses `[wsl2]` `networkingMode` from `%USERPROFILE%\.wslconfig`.
pub fn parse_wslconfig_networking_mode(content: &str) -> Option<WslNetworkMode> {
    let cleaned = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut in_wsl2 = false;
    for raw_line in cleaned.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let section = line[1..line.len() - 1].trim();
            in_wsl2 = section.eq_ignore_ascii_case("wsl2");
            continue;
        }
        if !in_wsl2 {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("networkingMode") {
            let mode = val
                .split(&['#', ';'][..])
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            return match mode.as_str() {
                "mirrored" => Some(WslNetworkMode::Mirrored),
                "nat" | "virtioproxy" => Some(WslNetworkMode::Nat),
                "" => None,
                _ => Some(WslNetworkMode::Unknown),
            };
        }
    }
    None
}

/// Builds the one-click Shell command for WSL 2 terminals (`http_proxy`,
/// `https_proxy`, `all_proxy=socks5h://...` plus uppercase variants).
pub fn build_shell_proxy_command(proxy_host: &str, port: u16) -> String {
    let host = if proxy_host.trim().is_empty() {
        "127.0.0.1"
    } else {
        proxy_host.trim()
    };
    let port = if port == 0 { DEFAULT_WSL_PORT } else { port };
    let http = format!("http://{host}:{port}");
    let socks = format!("socks5h://{host}:{port}");
    format!(
        "export http_proxy=\"{http}\" https_proxy=\"{http}\" all_proxy=\"{socks}\" HTTP_PROXY=\"{http}\" HTTPS_PROXY=\"{http}\" ALL_PROXY=\"{socks}\""
    )
}

/// Combines `.wslconfig` mode, WSL installation flag, and detected virtual
/// adapter into a complete `WslDetection` result.
pub fn resolve_detection(
    supported: bool,
    wsl_installed: bool,
    config_mode: Option<WslNetworkMode>,
    wslconfig_path: Option<PathBuf>,
    adapter: Option<WslAdapterInfo>,
) -> WslDetection {
    if !supported {
        return WslDetection {
            supported: false,
            wsl_installed: false,
            network_mode: WslNetworkMode::Unknown,
            wslconfig_path: None,
            adapter: None,
            listen_addresses: Vec::new(),
            firewall_subnets: Vec::new(),
            proxy_host: "127.0.0.1".to_string(),
            detail: Some("WSL 2 代理通道仅支持 Windows 桌面端".to_string()),
        };
    }

    let network_mode = match config_mode {
        Some(WslNetworkMode::Mirrored) => WslNetworkMode::Mirrored,
        Some(WslNetworkMode::Nat) => WslNetworkMode::Nat,
        Some(WslNetworkMode::Unknown) | None => {
            if adapter.is_some() || wsl_installed {
                WslNetworkMode::Nat
            } else {
                WslNetworkMode::Unknown
            }
        }
    };

    let mut listen_addresses = vec!["127.0.0.1".to_string()];
    let mut firewall_subnets = Vec::new();
    let proxy_host;
    let detail;

    match network_mode {
        WslNetworkMode::Mirrored => {
            proxy_host = "127.0.0.1".to_string();
            detail = Some("检测到 WSL 2 Mirrored 模式，直接经 127.0.0.1 回环通信（无需开放外部防火墙规则）".to_string());
        }
        WslNetworkMode::Nat => {
            if let Some(ref info) = adapter {
                if info.ipv4 != "127.0.0.1" {
                    listen_addresses.push(info.ipv4.clone());
                }
                firewall_subnets.push(info.subnet_cidr.clone());
                proxy_host = info.ipv4.clone();
                detail = Some(format!(
                    "检测到 WSL 2 NAT 模式（网卡 {}，宿主机 {}，网段 {}）",
                    info.name, info.ipv4, info.subnet_cidr
                ));
            } else {
                proxy_host = "127.0.0.1".to_string();
                detail = Some(if wsl_installed {
                    "已检测到 WSL 2（NAT 模式），待启动任意 WSL 实例以激活 vEthernet (WSL) 虚拟网卡".to_string()
                } else {
                    "未检测到 WSL 2 或活跃的 vEthernet (WSL) 虚拟网卡".to_string()
                });
            }
        }
        WslNetworkMode::Unknown => {
            proxy_host = "127.0.0.1".to_string();
            detail = Some("未检测到已安装的 WSL 2 环境".to_string());
        }
    }

    WslDetection {
        supported: true,
        wsl_installed: wsl_installed || adapter.is_some(),
        network_mode,
        wslconfig_path,
        adapter,
        listen_addresses,
        firewall_subnets,
        proxy_host,
        detail,
    }
}

/// Produces the concrete listener binding plan(s) for the WSL 2 mixed proxy channel.
pub fn plan_wsl_listeners(
    config: &WslProxyConfig,
    detection: &WslDetection,
) -> Vec<WslListenerPlan> {
    if !config.enabled || !detection.supported {
        return Vec::new();
    }
    let cfg = config.clone().normalized();
    let addrs: Vec<String> = if detection.listen_addresses.is_empty() {
        vec!["127.0.0.1".to_string()]
    } else {
        detection.listen_addresses.clone()
    };
    addrs
        .into_iter()
        .map(|listen| WslListenerPlan {
            inbound_name: WSL_INBOUND_NAME.to_string(),
            listen,
            port: cfg.port,
            udp: cfg.udp,
            bypass_lan: cfg.bypass_lan,
            target_type: cfg.target_type.clone(),
            target: cfg.target.clone(),
            fail_closed: cfg.fail_closed,
        })
        .collect()
}

/// Produces scoped Windows Firewall inbound rules for the WSL 2 channel.
/// Returns empty when disabled or in Mirrored mode (loopback only).
pub fn plan_wsl_firewall_rules(
    edition: Engine,
    config: &WslProxyConfig,
    detection: &WslDetection,
    program: Option<PathBuf>,
) -> Vec<DesiredFirewallRule> {
    if !config.enabled || !detection.supported || detection.firewall_subnets.is_empty() {
        return Vec::new();
    }
    let cfg = config.clone().normalized();
    win_firewall::plan_wsl_inbound_rules(
        edition,
        cfg.port,
        &detection.firewall_subnets,
        cfg.udp,
        program,
    )
}

pub fn build_status(
    config: &WslProxyConfig,
    detection: WslDetection,
    active: bool,
    firewall_synced: bool,
) -> WslStatus {
    let cfg = config.clone().normalized();
    let shell_export_command = build_shell_proxy_command(&detection.proxy_host, cfg.port);
    WslStatus {
        config: cfg,
        detection,
        inbound_name: WSL_INBOUND_NAME.to_string(),
        shell_export_command,
        active,
        firewall_synced,
    }
}

/// Probes the current host for WSL 2 mode and virtual adapter information.
pub fn detect_wsl() -> WslDetection {
    #[cfg(target_os = "windows")]
    {
        platform::detect_wsl()
    }
    #[cfg(not(target_os = "windows"))]
    {
        resolve_detection(false, false, None, None, None)
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use std::ffi::c_void;
    use std::net::Ipv4Addr;
    use std::path::PathBuf;

    use super::{
        WslAdapterInfo, WslDetection, compute_ipv4_subnet_cidr, is_wsl_adapter_name,
        parse_wslconfig_networking_mode, resolve_detection,
    };

    const AF_INET: u32 = 2;
    const GAA_FLAG_INCLUDE_PREFIX: u32 = 0x0010;
    const ERROR_BUFFER_OVERFLOW: u32 = 111;
    const IF_OPER_STATUS_UP: u32 = 1;

    #[repr(C)]
    struct SocketAddress {
        sockaddr: *const c_void,
        sockaddr_len: i32,
    }

    #[repr(C)]
    struct SockAddrIn {
        sin_family: u16,
        sin_port: u16,
        sin_addr: [u8; 4],
        sin_zero: [u8; 8],
    }

    #[repr(C)]
    struct IpAdapterUnicastAddressLh {
        length: u32,
        flags: u32,
        next: *const IpAdapterUnicastAddressLh,
        address: SocketAddress,
        prefix_origin: i32,
        suffix_origin: i32,
        dad_state: i32,
        valid_lifetime: u32,
        preferred_lifetime: u32,
        lease_lifetime: u32,
        on_link_prefix_length: u8,
    }

    #[repr(C)]
    struct IpAdapterAddressesLh {
        length: u32,
        if_index: u32,
        next: *const IpAdapterAddressesLh,
        adapter_name: *const u8,
        first_unicast_address: *const IpAdapterUnicastAddressLh,
        first_anycast_address: *const c_void,
        first_multicast_address: *const c_void,
        first_dns_server_address: *const c_void,
        dns_suffix: *const u16,
        description: *const u16,
        friendly_name: *const u16,
        physical_address: [u8; 8],
        physical_address_length: u32,
        flags: u32,
        mtu: u32,
        if_type: u32,
        oper_status: u32,
    }

    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        fn GetAdaptersAddresses(
            family: u32,
            flags: u32,
            reserved: *mut c_void,
            adapter_addresses: *mut c_void,
            size_pointer: *mut u32,
        ) -> u32;
    }

    unsafe fn read_wide_ptr(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        unsafe {
            let mut len = 0usize;
            while *ptr.add(len) != 0 && len < 1024 {
                len += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
        }
    }

    fn probe_wsl_adapter() -> Option<WslAdapterInfo> {
        let mut size: u32 = 32 * 1024;
        let mut buf: Vec<u8> = vec![0u8; size as usize];
        for _ in 0..3 {
            let ret = unsafe {
                GetAdaptersAddresses(
                    AF_INET,
                    GAA_FLAG_INCLUDE_PREFIX,
                    std::ptr::null_mut(),
                    buf.as_mut_ptr().cast(),
                    &mut size,
                )
            };
            if ret == ERROR_BUFFER_OVERFLOW {
                buf.resize(size as usize, 0);
                continue;
            }
            if ret != 0 {
                return None;
            }
            let mut cur = buf.as_ptr() as *const IpAdapterAddressesLh;
            let mut fallback: Option<WslAdapterInfo> = None;
            while !cur.is_null() {
                let adapter = unsafe { &*cur };
                let friendly = unsafe { read_wide_ptr(adapter.friendly_name) };
                let desc = unsafe { read_wide_ptr(adapter.description) };
                let matched = is_wsl_adapter_name(&friendly) || is_wsl_adapter_name(&desc);
                if matched {
                    let mut u = adapter.first_unicast_address;
                    while !u.is_null() {
                        let unicast = unsafe { &*u };
                        if !unicast.address.sockaddr.is_null()
                            && unicast.address.sockaddr_len as usize
                                >= std::mem::size_of::<SockAddrIn>()
                        {
                            let sin = unsafe { &*(unicast.address.sockaddr as *const SockAddrIn) };
                            if sin.sin_family as u32 == AF_INET {
                                let ip = Ipv4Addr::from(sin.sin_addr);
                                if !ip.is_loopback() && !ip.is_unspecified() {
                                    let prefix_len = if unicast.on_link_prefix_length == 0
                                        || unicast.on_link_prefix_length > 32
                                    {
                                        20
                                    } else {
                                        unicast.on_link_prefix_length
                                    };
                                    if let Some(subnet_cidr) =
                                        compute_ipv4_subnet_cidr(ip, prefix_len)
                                    {
                                        let info = WslAdapterInfo {
                                            name: if friendly.is_empty() {
                                                desc.clone()
                                            } else {
                                                friendly.clone()
                                            },
                                            ipv4: ip.to_string(),
                                            prefix_len,
                                            subnet_cidr,
                                        };
                                        if adapter.oper_status == IF_OPER_STATUS_UP {
                                            return Some(info);
                                        }
                                        if fallback.is_none() {
                                            fallback = Some(info);
                                        }
                                    }
                                }
                            }
                        }
                        u = unicast.next;
                    }
                }
                cur = adapter.next;
            }
            return fallback;
        }
        None
    }

    pub fn detect_wsl() -> WslDetection {
        let wsl_exe = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
            .join("System32")
            .join("wsl.exe");
        let wsl_installed = wsl_exe.is_file();

        let wslconfig_path = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .map(|p| p.join(".wslconfig"))
            .filter(|p| p.is_file());
        let config_mode = wslconfig_path
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|text| parse_wslconfig_networking_mode(&text));

        let adapter = probe_wsl_adapter();
        resolve_detection(true, wsl_installed, config_mode, wslconfig_path, adapter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wslconfig_nat_and_mirrored_modes_case_insensitively() {
        let mirrored = "\u{feff}[wsl2]\n# comment\nnetworkingMode = Mirrored ; inline\n";
        assert_eq!(
            parse_wslconfig_networking_mode(mirrored),
            Some(WslNetworkMode::Mirrored)
        );

        let nat = "[experimental]\nautoMemoryReclaim=gradual\n[WSL2]\nnetworkingMode=nat\n";
        assert_eq!(
            parse_wslconfig_networking_mode(nat),
            Some(WslNetworkMode::Nat)
        );

        let other_section = "[other]\nnetworkingMode=mirrored\n";
        assert_eq!(parse_wslconfig_networking_mode(other_section), None);
    }

    #[test]
    fn computes_ipv4_subnet_cidr_and_matches_wsl_adapter_names() {
        assert_eq!(
            compute_ipv4_subnet_cidr(Ipv4Addr::new(172, 24, 21, 1), 20).as_deref(),
            Some("172.24.16.0/20")
        );
        assert_eq!(
            compute_ipv4_subnet_cidr(Ipv4Addr::new(192, 168, 50, 1), 24).as_deref(),
            Some("192.168.50.0/24")
        );
        assert_eq!(compute_ipv4_subnet_cidr(Ipv4Addr::new(10, 0, 0, 1), 0), None);
        assert_eq!(compute_ipv4_subnet_cidr(Ipv4Addr::new(10, 0, 0, 1), 33), None);

        assert!(is_wsl_adapter_name("vEthernet (WSL)"));
        assert!(is_wsl_adapter_name("vEthernet (WSL (Hyper-V firewall))"));
        assert!(is_wsl_adapter_name("Hyper-V Virtual Ethernet Adapter #2 (WSL)"));
        assert!(!is_wsl_adapter_name("Wi-Fi"));
        assert!(!is_wsl_adapter_name("Tailscale"));
        assert!(!is_wsl_adapter_name("Ethernet"));
    }

    #[test]
    fn nat_and_mirrored_detection_generate_expected_listeners_firewall_and_export_cmd() {
        let adapter = WslAdapterInfo {
            name: "vEthernet (WSL (Hyper-V firewall))".into(),
            ipv4: "172.24.16.1".into(),
            prefix_len: 20,
            subnet_cidr: "172.24.16.0/20".into(),
        };
        let nat = resolve_detection(true, true, Some(WslNetworkMode::Nat), None, Some(adapter.clone()));
        assert_eq!(nat.network_mode, WslNetworkMode::Nat);
        assert_eq!(nat.listen_addresses, vec!["127.0.0.1", "172.24.16.1"]);
        assert_eq!(nat.firewall_subnets, vec!["172.24.16.0/20"]);
        assert_eq!(nat.proxy_host, "172.24.16.1");

        let cfg = WslProxyConfig {
            enabled: true,
            port: 7898,
            target_type: "group".into(),
            target: Some("Japan".into()),
            bypass_lan: true,
            udp: true,
            fail_closed: true,
        };
        let listeners = plan_wsl_listeners(&cfg, &nat);
        assert_eq!(listeners.len(), 2);
        assert_eq!(listeners[0].inbound_name, WSL_INBOUND_NAME);
        assert_eq!(listeners[1].listen, "172.24.16.1");

        let fw_rules = plan_wsl_firewall_rules(Engine::Rust, &cfg, &nat, None);
        assert_eq!(fw_rules.len(), 2);
        assert_eq!(fw_rules[0].remote_addresses, vec!["172.24.16.0/20"]);

        let status = build_status(&cfg, nat, true, true);
        assert!(status.shell_export_command.contains("http_proxy=\"http://172.24.16.1:7898\""));
        assert!(status.shell_export_command.contains("https_proxy=\"http://172.24.16.1:7898\""));
        assert!(status.shell_export_command.contains("all_proxy=\"socks5h://172.24.16.1:7898\""));

        // Mirrored mode listens only on loopback and requires zero external firewall rules.
        let mirrored = resolve_detection(true, true, Some(WslNetworkMode::Mirrored), None, Some(adapter));
        assert_eq!(mirrored.network_mode, WslNetworkMode::Mirrored);
        assert_eq!(mirrored.listen_addresses, vec!["127.0.0.1"]);
        assert!(mirrored.firewall_subnets.is_empty());
        assert_eq!(mirrored.proxy_host, "127.0.0.1");
        assert!(plan_wsl_firewall_rules(Engine::Rust, &cfg, &mirrored, None).is_empty());

        // Disabled config produces zero listeners and zero firewall rules (immediate cleanup).
        let disabled = WslProxyConfig::default();
        assert!(!disabled.enabled);
        let nat_again = resolve_detection(true, true, Some(WslNetworkMode::Nat), None, None);
        assert!(plan_wsl_listeners(&disabled, &nat_again).is_empty());
        assert!(plan_wsl_firewall_rules(Engine::Rust, &disabled, &nat_again, None).is_empty());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_live_wsl_detection_runs_safely() {
        let det = detect_wsl();
        assert!(det.supported);
        assert!(!det.proxy_host.is_empty());
        assert!(!det.listen_addresses.is_empty());
    }
}
