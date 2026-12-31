//! Hysteria2 has a username-to-password map and accepts QUIC only.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_yaml::Value;

use super::ConfigError;
use crate::keys::Secret;
use crate::outbound::quic::{BbrProfile, Gecko, Obfs, Salamander};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listener {
    pub users: Vec<(String, Secret)>,
    pub alpn: Vec<Vec<u8>>,
    pub idle: Duration,
    pub udp_mtu: usize,
    pub initial_window: u64,
    pub stream_window: u32,
    pub connection_window: u32,
    pub ignore_client_bandwidth: bool,
    obfs: String,
    password: Secret,
    min: usize,
    max: usize,
}

impl Listener {
    pub fn obfs(&self) -> Option<Obfs> {
        let password = || self.password.expose().as_bytes().to_vec();
        match self.obfs.as_str() {
            "webrtc" => Some(Obfs::WebRtc(self.password.clone())),
            "gecko" => Some(Obfs::Gecko(Gecko::new(password(), self.min, self.max))),
            "salamander" => Some(Obfs::Salamander(Salamander {
                password: password(),
            })),
            _ => None,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct Options {
    users: BTreeMap<String, String>,
    alpn: Vec<String>,
    obfs: String,
    obfs_password: String,
    obfs_min_packet_size: usize,
    obfs_max_packet_size: usize,
    max_idle_time: u32,
    udp_mtu: u16,
    bbr_profile: String,
    cwnd: u32,
    initial_stream_receive_window: u32,
    max_stream_receive_window: u32,
    initial_connection_receive_window: u32,
    max_connection_receive_window: u32,
    ignore_client_bandwidth: bool,
}

pub(super) fn extract(value: &mut Value, at: &str) -> Result<Option<Arc<Listener>>, ConfigError> {
    if value.get("type").and_then(Value::as_str) != Some("hysteria2") {
        return Ok(None);
    }
    let invalid = |message: &str| ConfigError::InvalidValue(format!("{at}: hysteria2: {message}"));
    let map = value
        .as_mapping_mut()
        .ok_or_else(|| invalid("expected listener"))?;
    let mut fields = serde_yaml::Mapping::new();
    for key in [
        "users",
        "alpn",
        "obfs",
        "obfs-password",
        "obfs-min-packet-size",
        "obfs-max-packet-size",
        "max-idle-time",
        "udp-mtu",
        "bbr-profile",
        "cwnd",
        "initial-stream-receive-window",
        "max-stream-receive-window",
        "initial-connection-receive-window",
        "max-connection-receive-window",
        "ignore-client-bandwidth",
    ] {
        if let Some(v) = map.remove(key) {
            fields.insert(Value::String(key.to_owned()), v);
        }
    }
    let opts: Options = serde_yaml::from_value(Value::Mapping(fields))
        .map_err(|_| invalid("invalid users or transport options"))?;
    if opts.users.is_empty() {
        return Err(invalid("users must contain at least one credential"));
    }
    let mut passwords = BTreeSet::new();
    for (name, password) in &opts.users {
        if name.trim().is_empty()
            || name.chars().any(char::is_control)
            || password.trim().is_empty()
            || password.trim() != password
            || http::HeaderValue::from_str(password).is_err()
            || !passwords.insert(password)
        {
            return Err(invalid(
                "invalid username, invalid password or duplicate password",
            ));
        }
    }
    if !matches!(opts.obfs.as_str(), "" | "salamander" | "gecko" | "webrtc") {
        return Err(invalid("unknown obfs"));
    }
    if opts.obfs.is_empty() != opts.obfs_password.is_empty() {
        return Err(invalid("obfs and obfs-password must be set together"));
    }
    let min = if opts.obfs_min_packet_size == 0 {
        512
    } else {
        opts.obfs_min_packet_size
    };
    let max = if opts.obfs_max_packet_size == 0 {
        1200
    } else {
        opts.obfs_max_packet_size
    };
    if opts.obfs == "gecko" && (min > max || max > 2048) {
        return Err(invalid("invalid gecko packet size range"));
    }
    if opts.alpn.iter().any(|v| v.is_empty() || v.len() > 255) {
        return Err(invalid("invalid alpn"));
    }
    if matches!(opts.udp_mtu, 1..=63) {
        return Err(invalid("udp-mtu must be at least 64"));
    }
    let initial_window = match opts.bbr_profile.as_str() {
        "" => u64::from(if opts.cwnd == 0 { 32 } else { opts.cwnd }) * 1200,
        value => BbrProfile::parse(value)
            .ok_or_else(|| invalid("invalid bbr-profile"))?
            .initial_window(),
    };
    // As on the outbound, Quinn has one flow-control window. A nonzero
    // maximum takes precedence over the initial window.
    let window = |max, initial, default| match (max, initial) {
        (0, 0) => default,
        (0, n) => n,
        (n, _) => n,
    };
    Ok(Some(Arc::new(Listener {
        initial_window,
        stream_window: window(
            opts.max_stream_receive_window,
            opts.initial_stream_receive_window,
            8 << 20,
        ),
        connection_window: window(
            opts.max_connection_receive_window,
            opts.initial_connection_receive_window,
            20 << 20,
        ),
        users: opts
            .users
            .into_iter()
            .map(|(name, password)| (name, Secret::new(password)))
            .collect(),
        alpn: if opts.alpn.is_empty() {
            vec![b"h3".to_vec()]
        } else {
            opts.alpn.into_iter().map(String::into_bytes).collect()
        },
        idle: Duration::from_secs(if opts.max_idle_time == 0 {
            30
        } else {
            u64::from(opts.max_idle_time)
        }),
        udp_mtu: if opts.udp_mtu == 0 {
            1197
        } else {
            usize::from(opts.udp_mtu)
        },
        ignore_client_bandwidth: opts.ignore_client_bandwidth,
        obfs: opts.obfs,
        password: Secret::new(opts.obfs_password),
        min,
        max,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_before_tls_and_keeps_credential_values_private() {
        for option in [
            "users: {alice: secret, bob: secret}",
            "users: {alice: ' '}",
            "users: {alice: \"a\\nb\"}",
            "users: {alice: secret}, obfs: webrtc",
            "users: {alice: secret}, obfs-password: obfs-key",
            "users: {alice: secret}, obfs: invalid, obfs-password: obfs-key",
            "users: {alice: secret}, bbr-profile: invalid",
            "users: {alice: secret}, cwnd: -1",
            "users: {alice: secret}, udp-mtu: 1",
            "users: {alice: secret}, alpn: ['']",
        ] {
            let mut raw: Value =
                serde_yaml::from_str(&format!("{{type: hysteria2, {option}}}")).unwrap();
            let err = extract(&mut raw, "listener").unwrap_err().to_string();
            assert!(!err.contains("secret") && !err.contains("obfs-key"));
        }
    }

    #[test]
    fn window_overrides_and_redaction_apply_to_webrtc_listeners() {
        let mut raw:Value = serde_yaml::from_str("type: hysteria2\nusers: {alice: secret-value}\nobfs: webrtc\nobfs-password: obfs-key\ncwnd: 37\nbbr-profile: aggressive\ninitial-stream-receive-window: 20000\nmax-stream-receive-window: 30000\ninitial-connection-receive-window: 50000\n").unwrap();
        let opts = extract(&mut raw, "listener").unwrap().unwrap();
        assert_eq!(opts.initial_window, BbrProfile::Aggressive.initial_window());
        assert_eq!(opts.stream_window, 30000);
        assert_eq!(opts.connection_window, 50000);
        let debug = format!("{opts:?} {:?}", opts.obfs());
        assert!(!debug.contains("secret-value") && !debug.contains("obfs-key"));
    }
}
