// SPDX-License-Identifier: GPL-3.0-only
// Adapted from MetaCubeX/mihomo@4629332. See native-kernel/THIRD_PARTY_NOTICES.md.
//! Tsubasa listeners admit a shared password and/or named credentials.
//! Keep these fields separate from the HTTP/SOCKS user list.
use super::ConfigError;
use crate::keys::Secret;
use serde::Deserialize;
use serde_yaml::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listener {
    pub credentials: Vec<(Option<String>, Secret)>,
    pub mtu: usize,
    pub windows: crate::proxies::tsubasa::Windows,
    pub idle: Duration,
    pub packets: crate::proxies::tsubasa::Packets,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Options {
    password: String,
    users: BTreeMap<String, String>,
    peers: Vec<Peer>,
    mtu: Option<usize>,
    conn_window: String,
    stream_window: String,
    stream_send_buffer: String,
    max_rate: String,
    idle: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Peer {
    username: String,
    password: String,
}

pub(super) fn extract(value: &mut Value, at: &str) -> Result<Option<Arc<Listener>>, ConfigError> {
    if value.get("type").and_then(Value::as_str) != Some("tsubasa") {
        return Ok(None);
    }
    let invalid = |message: &str| ConfigError::InvalidValue(format!("{at}: tsubasa: {message}"));
    let mapping = value
        .as_mapping_mut()
        .ok_or_else(|| invalid("expected listener"))?;
    let mut fields = serde_yaml::Mapping::new();
    for name in [
        "password",
        "users",
        "peers",
        "mtu",
        "idle",
        "conn-window",
        "stream-window",
        "stream-send-buffer",
        "max-rate",
    ] {
        if let Some(v) = mapping.remove(name) {
            fields.insert(Value::String(name.to_owned()), v);
        }
    }
    let mut datagrams = serde_yaml::Mapping::new();
    for name in [
        "fec",
        "fec-gen",
        "fec-min",
        "fec-max",
        "fec-flush",
        "reorder",
        "reorder-depth",
        "reorder-hold",
        "tail-repair",
    ] {
        if let Some(v) = mapping.remove(name) {
            datagrams.insert(Value::String(name.to_owned()), v);
        }
    }
    let packets =
        serde_yaml::from_value::<crate::proxies::tsubasa::PacketOptions>(Value::Mapping(datagrams))
            .map_err(|_| invalid("invalid packet options"))?
            .validate()
            .map_err(invalid)?;
    let opts: Options = serde_yaml::from_value(Value::Mapping(fields))
        .map_err(|_| invalid("invalid credentials, mtu, idle or fec"))?;
    if opts.users.len() + opts.peers.len() > 64 {
        return Err(invalid("at most 64 named credentials"));
    }
    let mut credentials = Vec::new();
    let mut seen = BTreeSet::new();
    if !opts.password.is_empty() {
        seen.insert(opts.password.clone());
        credentials.push((None, Secret::new(opts.password)));
    }
    for (name, password) in opts
        .users
        .into_iter()
        .chain(opts.peers.into_iter().map(|p| (p.username, p.password)))
    {
        if name.is_empty() || password.is_empty() || !seen.insert(password.clone()) {
            return Err(invalid("empty user, empty password or duplicate password"));
        }
        credentials.push((Some(name), Secret::new(password)));
    }
    if credentials.is_empty() {
        return Err(invalid("missing password or users"));
    }
    let mtu = opts.mtu.unwrap_or(1452);
    if !(508..=65507).contains(&mtu) {
        return Err(invalid("mtu must be between 508 and 65507"));
    }
    let idle = match opts.idle.as_deref() {
        None | Some("") => Duration::from_secs(120),
        Some(v) => crate::proxies::tsubasa::interval(v)
            .filter(|d| !d.is_zero())
            .ok_or_else(|| invalid("invalid idle interval"))?,
    };
    let windows = crate::proxies::tsubasa::Windows::parse(
        &opts.conn_window,
        &opts.stream_window,
        &opts.stream_send_buffer,
        &opts.max_rate,
        true,
    )
    .map_err(invalid)?;
    Ok(Some(Arc::new(Listener {
        windows,
        credentials,
        mtu,
        idle,
        packets,
    })))
}
