// SPDX-License-Identifier: GPL-3.0-only
// Derived from MetaCubeX/mihomo@4629332, transport/sudoku/tsudoku.
// See native-kernel/THIRD_PARTY_NOTICES.md and COPYING.GPL-3.0.
//! Mihomo adapter/outbound/sudoku.go selects v2 when server-key is set.
use super::{Arc, ConfigError, Entry, Protocol, Secret};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use x25519_dalek::{PublicKey, StaticSecret};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    On,
    Off,
    Force,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpMask {
    pub host: String,
    pub tls: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsudokuOutbound {
    pub server: String,
    pub port: u16,
    key: Secret,
    pub server_key: [u8; 32],
    pub entropy: bool,
    /// Padding symbols per data symbol in 16.16 fixed point.
    pub rate: u32,
    pub mode: Mode,
    pub conns: usize,
    pub httpmask: Option<HttpMask>,
    pub dialer_proxy: Option<String>,
    pub(crate) pool: Arc<crate::outbound::tsudoku::Pool>,
}

impl TsudokuOutbound {
    pub(crate) fn private_key(&self) -> StaticSecret {
        StaticSecret::from(decode_key(self.key.expose()).expect("validated Sudoku key"))
    }

    pub(crate) fn over_udp(&self, datagrams: bool) -> bool {
        self.mode == Mode::Force || (datagrams && self.httpmask.is_none() && self.mode == Mode::On)
    }
}

fn decode_key(s: &str) -> Option<[u8; 32]> {
    URL_SAFE_NO_PAD.decode(s).ok()?.try_into().ok()
}

pub(super) fn parse(entry: &mut Entry<'_>) -> Result<Protocol, ConfigError> {
    let server_key = entry.string("server-key")?.unwrap_or_default();
    let mode = entry.string("udp-mode")?.unwrap_or_default();
    let conns = entry.int("conns")?.unwrap_or_default();
    if server_key.is_empty() {
        if !mode.is_empty() || conns != 0 {
            return Err(entry.invalid("udp-mode and conns require Sudoku v2 server-key"));
        }
        return super::parse_sudoku(entry).map(Protocol::Sudoku);
    }
    let server = entry.server()?;
    let port = entry.port()?;
    let key = Secret::new(entry.required_string("key")?);
    let bad_key =
        || entry.invalid("Sudoku v2 requires a valid 32-byte base64url server-key and key");
    let server_key = decode_key(&server_key).ok_or_else(bad_key)?;
    let user = StaticSecret::from(decode_key(key.expose()).ok_or_else(bad_key)?);
    if !user
        .diffie_hellman(&PublicKey::from(server_key))
        .was_contributory()
    {
        return Err(bad_key());
    }
    let mode = match mode.as_str() {
        "" | "on" => Mode::On,
        "off" => Mode::Off,
        "force" => Mode::Force,
        _ => return Err(entry.invalid("Sudoku v2 udp-mode must be on, off or force")),
    };
    let conns = if conns <= 0 {
        2
    } else {
        usize::try_from(conns).map_err(|_| entry.invalid("conns too large"))?
    };
    let entropy = match entry
        .string("table-type")?
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "" | "ascii" | "prefer_ascii" => false,
        "entropy" | "prefer_entropy" => true,
        _ => {
            return Err(entry.invalid("Sudoku v2 table-type must be prefer_ascii or prefer_entropy"))
        }
    };
    let rate = entry
        .string("padding-rate")?
        .unwrap_or_else(|| "0".into())
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|n| (0.0..=1.0).contains(n))
        .ok_or_else(|| entry.invalid("Sudoku v2 padding-rate must be in [0, 1]"))?;
    let rate = (rate * 65536.).round() as u32;
    let mut httpmask = None;
    if let Some(mapping) = entry.block("httpmask")? {
        let mut block = Entry {
            mapping,
            index: entry.index,
            name: entry.name.clone(),
            kind: entry.kind.clone(),
            used: Default::default(),
        };
        if !block.bool("disable")?.unwrap_or(false) {
            for key in ["mode", "path-root", "multiplex"] {
                if block.string(key)?.is_some_and(|v| !v.is_empty()) {
                    return Err(
                        entry.invalid("httpmask mode, path-root and multiplex require Sudoku v1")
                    );
                }
            }
            let tls = block.bool("tls")?.unwrap_or(false);
            let host = block.string("host")?.unwrap_or_default();
            if !host.is_empty()
                && (host.contains('@') || host.parse::<http::uri::Authority>().is_err())
            {
                return Err(
                    entry.invalid("Sudoku v2 httpmask host must be a domain or domain:port")
                );
            }
            if mode == Mode::Force && !tls {
                return Err(entry.invalid("Sudoku v2 httpmask with udp-mode force requires tls"));
            }
            httpmask = Some(HttpMask { tls, host });
        }
    }
    let dialer_proxy = entry.string("dialer-proxy")?.filter(|s| !s.is_empty());
    // The adapter always enables datagrams, regardless of the legacy flag.
    let _ = entry.bool("udp")?;
    entry.reject_unknown(&[], false, None)?;
    Ok(Protocol::Tsudoku(TsudokuOutbound {
        server,
        port,
        key,
        server_key,
        entropy,
        rate,
        mode,
        conns,
        httpmask,
        dialer_proxy,
        pool: Arc::default(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxies::{parse_proxies, Proxy};

    fn node(tail: &str) -> Result<Proxy, ConfigError> {
        let yaml = format!("- {{name: s, type: sudoku, server: localhost, port: 9988, {tail}}}");
        Ok(parse_proxies(&serde_yaml::from_str(&yaml).unwrap())?.remove(0))
    }
    fn fields() -> String {
        format!(
            "key: {}, server-key: {}",
            URL_SAFE_NO_PAD.encode([1; 32]),
            URL_SAFE_NO_PAD.encode([2; 32])
        )
    }
    #[test]
    fn server_key_selects_v2_and_udp_defaults() {
        assert!(matches!(
            node("key: legacy").unwrap().protocol,
            Protocol::Sudoku(_)
        ));
        let mut proxy = node(&format!("{}, udp: false", fields())).unwrap();
        assert!(proxy.udp_enabled());
        let Protocol::Tsudoku(p) = &proxy.protocol else {
            panic!("missing Sudoku v2")
        };
        assert_eq!((p.conns, p.rate, p.entropy), (2, 0, false));
        assert!(!p.over_udp(false));
        assert!(p.over_udp(true));
        assert!(!format!("{p:?}").contains(&URL_SAFE_NO_PAD.encode([1; 32])));
        let pool = Arc::clone(&p.pool);
        proxy.isolate_runtime_state();
        let Protocol::Tsudoku(fresh) = &proxy.protocol else {
            unreachable!()
        };
        assert!(!Arc::ptr_eq(&pool, &fresh.pool));
    }
    #[test]
    fn v2_rejects_bad_keys_modes_and_v1_options() {
        for args in [
            "key: legacy, conns: 1",
            "key: legacy, udp-mode: 'on'",
            "key: short, server-key: short",
        ] {
            assert!(node(args).is_err(), "{args}");
        }
        for args in [
            "udp-mode: auto",
            "table-type: up_ascii_down_entropy",
            "padding-rate: 1.1",
            "padding-rate: -.1",
            "padding-rate: NaN",
            "httpmask: {mode: auto}",
            "httpmask: {host: 'bad/name'}",
            "udp-mode: force, httpmask: {}",
        ] {
            assert!(node(&format!("{}, {args}", fields())).is_err(), "{args}");
        }
        let zero = URL_SAFE_NO_PAD.encode([0; 32]);
        assert!(node(&format!("key: {zero}, server-key: {zero}")).is_err());
    }
    #[test]
    fn modes_select_the_correct_dialer_network() {
        for (args, tcp, udp) in [
            ("udp-mode: 'off'", false, false),
            ("udp-mode: force", true, true),
            ("httpmask: {}", false, false),
            ("httpmask: {disable: true}", false, true),
            ("httpmask: {tls: true}, udp-mode: force", true, true),
        ] {
            let proxy = node(&format!(
                "{}, table-type: ' Entropy ', padding-rate: 0.5, {args}",
                fields()
            ))
            .unwrap();
            let Protocol::Tsudoku(p) = &proxy.protocol else {
                panic!()
            };
            assert_eq!((p.entropy, p.rate), (true, 32768));
            assert_eq!((p.over_udp(false), p.over_udp(true)), (tcp, udp));
        }
    }
}
