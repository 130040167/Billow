// SPDX-License-Identifier: GPL-3.0-only
// Adapted from MetaCubeX/mihomo@341c0dd. See native-kernel/THIRD_PARTY_NOTICES.md.
//! Tsubasa v2 Streams, following Mihomo Alpha.
use super::{Arc, ConfigError, Entry, IpAddr, Secret, SocketAddr};
use std::time::Duration;

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct TsubasaOutbound {
    pub server: String,
    pub port: u16,
    pub ports: Vec<u16>,
    pub password: Secret,
    pub udp: bool,
    pub mtu: usize,
    pub(crate) windows: Windows,
    pub paths: usize,
    pub keepalive: Duration,
    pub obfs: bool,
    pub tls_prefix: bool,
    pub(crate) packets: Packets,
    pub quic_name: Option<String>,
    pub browser: bool,
    pub also: Vec<SocketAddr>,
    pub servers: Vec<(String, u16)>,
    pub dialer_proxy: Option<String>,
    pub(crate) pool: Arc<crate::outbound::tsubasa::Pool>,
}

pub(crate) fn interval(value: &str) -> Option<Duration> {
    let mut value = value.trim();
    if value == "0" {
        return Some(Duration::ZERO);
    }
    if value.is_empty() {
        return None;
    }
    let mut duration = Duration::ZERO;
    while !value.is_empty() {
        let split = value.find(|c: char| !c.is_ascii_digit() && c != '.')?;
        let n: f64 = value[..split].parse().ok()?;
        let suffix = &value[split..];
        let (unit, seconds) = [
            ("ms", 0.001),
            ("us", 1e-6),
            ("µs", 1e-6),
            ("ns", 1e-9),
            ("s", 1.0),
            ("m", 60.0),
            ("h", 3600.0),
        ]
        .into_iter()
        .find(|(s, _)| suffix.starts_with(s))?;
        duration = duration.checked_add(Duration::try_from_secs_f64(n * seconds).ok()?)?;
        value = &suffix[unit.len()..];
    }
    (duration.as_nanos() <= i64::MAX as u128).then_some(duration)
}

pub(crate) fn look_names(raw: &str) -> impl Iterator<Item = &str> {
    raw.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
}

pub(super) fn parse(entry: &mut Entry<'_>) -> Result<TsubasaOutbound, ConfigError> {
    let server = entry.server()?;
    let ports =
        crate::share_links::tsubasa::client_ports(&entry.string("ports")?.unwrap_or_default())
            .map_err(|e| entry.invalid(format!("tsubasa: {e}")))?;
    let port = if let Some(&first) = ports.first() {
        if let Some(value) = entry.int("port")? {
            if !(0..=65535).contains(&value) {
                return Err(entry.invalid("tsubasa: invalid port"));
            }
        }
        first
    } else {
        entry.port()?
    };
    let password = Secret::new(entry.required_string("password")?);
    let udp = entry.bool("udp")?.unwrap_or(false);
    let paths = entry.int("paths")?.unwrap_or(1);
    if !(1..=16).contains(&paths) {
        return Err(entry.invalid("tsubasa: paths must be between 1 and 16"));
    }
    let mtu = entry.int("mtu")?.unwrap_or(1452);
    if !(508..=65507).contains(&mtu) {
        return Err(entry.invalid("tsubasa: mtu must be between 508 and 65507"));
    }
    let obfs = entry.bool("obfs")?.unwrap_or(false);
    let tls_prefix = match entry.string("obfs-prefix")?.as_deref() {
        None | Some("") => false,
        Some("none") if obfs => false,
        Some("tls") if obfs => true,
        _ => return Err(entry.invalid("tsubasa: invalid obfs-prefix (tls requires obfs)")),
    };
    let name = entry.string("look-name")?.unwrap_or_default();
    let quic_name = match entry.string("look")?.as_deref() {
        None | Some("") if name.is_empty() => None,
        Some("quic") if !obfs && mtu >= 1250 && paths == 1 => {
            if !name.is_empty()
                && (look_names(&name).next().is_none()
                    || !look_names(&name).all(crate::outbound::tsubasa::valid_look_name))
            {
                return Err(entry.invalid("tsubasa: invalid look-name"));
            }
            Some(name)
        }
        Some("quic") => {
            return Err(
                entry.invalid("tsubasa: look quic requires mtu >= 1250, paths 1 and no obfs")
            )
        }
        _ => return Err(entry.invalid("tsubasa: invalid look or look-name")),
    };
    if entry.bool("renew-flows")? == Some(true) {
        return Err(entry
            .invalid("tsubasa: renew-flows requires QUIC flow migration, which is not supported"));
    }
    let browser = match entry.string("hello")?.as_deref() {
        None | Some("") => false,
        Some("browser") if quic_name.is_some() => true,
        _ => return Err(entry.invalid("tsubasa: hello must be browser with look quic")),
    };
    let mut keepalive = match entry.string("keepalive")?.as_deref() {
        None | Some("") => Duration::from_secs(15),
        Some(s) => {
            interval(s).ok_or_else(|| entry.invalid("tsubasa: invalid keepalive interval"))?
        }
    };
    if quic_name.is_some() && keepalive >= Duration::from_secs(15) {
        keepalive = Duration::from_secs(27);
    }
    let servers = entry
        .string_list("servers")?
        .into_iter()
        .map(|value| {
            crate::inbound::parse_authority(&value)
                .map(|(host, fallback)| (host, ports.first().copied().unwrap_or(fallback)))
                .map_err(|_| entry.invalid("tsubasa: invalid fallback server, expected host:port"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut also = Vec::new();
    for value in entry.string_list("also")? {
        // Port zero is internal only. A bare IP follows the selected port,
        // whereas an explicit forwarding address always keeps its own port.
        let addr = if let Ok(ip) = value.parse::<IpAddr>() {
            SocketAddr::new(ip, 0)
        } else {
            value
                .parse::<SocketAddr>()
                .ok()
                .filter(|a| a.port() != 0)
                .ok_or_else(|| entry.invalid("tsubasa: invalid additional IP address"))?
        };
        let ip = addr.ip().to_canonical();
        if ip.is_unspecified() || ip.is_multicast() {
            return Err(entry.invalid("tsubasa: invalid additional address"));
        }
        also.push(SocketAddr::new(ip, addr.port()));
    }
    let windows = Windows::parse(
        &entry.string("conn-window")?.unwrap_or_default(),
        &entry.string("stream-window")?.unwrap_or_default(),
        &entry.string("stream-send-buffer")?.unwrap_or_default(),
        &entry.string("max-rate")?.unwrap_or_default(),
        false,
    )
    .map_err(|reason| entry.invalid(format!("tsubasa: {reason}")))?;
    let mut packets = PacketOptions {
        fec: entry.bool("fec")?.unwrap_or(false),
        fec_gen: entry.int("fec-gen")?.unwrap_or_default(),
        fec_min: entry.int("fec-min")?.unwrap_or_default(),
        fec_max: entry.int("fec-max")?.unwrap_or_default(),
        fec_flush: entry.string("fec-flush")?.unwrap_or_default(),
        reorder: entry.bool("reorder")?,
        reorder_depth: entry.int("reorder-depth")?.unwrap_or_default(),
        reorder_hold: entry.string("reorder-hold")?.unwrap_or_default(),
        tail_repair: entry.bool("tail-repair")?,
    }
    .validate()
    .map_err(|reason| entry.invalid(format!("tsubasa: {reason}")))?;
    packets.reorder |= paths > 1;
    let dialer_proxy = entry.string("dialer-proxy")?.filter(|s| !s.is_empty());
    entry.reject_unknown(
        &[
            "servers",
            "ports",
            "renew-flows",
            "hello",
            "window",
            "policy",
            "conn-window",
            "stream-window",
            "stream-send-buffer",
            "max-rate",
            "tail-repair",
            "reorder",
            "reorder-hold",
            "reorder-depth",
            "fec-gen",
            "fec-min",
            "fec-max",
            "fec-flush",
            "fec-adapt",
            "fec-target",
            "calibrate",
            "calibrate-sizes",
            "calibrate-min",
            "calibrate-max",
            "calibrate-repeat",
            "calibrate-timeout",
            "calibrate-interval",
            "pmtu",
            "harq",
            "cc",
            "autotune",
            "look",
            "look-name",
            "rests",
            "hop",
            "transport",
        ],
        false,
        None,
    )?;
    Ok(TsubasaOutbound {
        windows,
        server,
        port,
        ports,
        password,
        udp,
        mtu: mtu as usize,
        paths: paths as usize,
        keepalive,
        obfs,
        tls_prefix,
        quic_name,
        browser,
        packets,
        also,
        servers,
        dialer_proxy,
        pool: Arc::default(),
    })
}

/// Stream credit values are byte counts. The rate suffix, in contrast,
/// scales decimal bits per second (transport/tsubasa/options.go).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Windows {
    pub connection: u64,
    pub stream: u64,
    pub send_buffer: usize,
    pub rate: u64,
}

fn size(v: &str) -> Option<u64> {
    let v = v.trim();
    if matches!(v, "" | "0") {
        return Some(0);
    }
    let shift = match v.as_bytes().last()?.to_ascii_lowercase() {
        b'k' => 10,
        b'm' => 20,
        b'g' => 30,
        _ => return None,
    };
    let n = v[..v.len() - 1].parse::<u64>().ok()?;
    (1..=1u64 << (40 - shift)).contains(&n).then(|| n << shift)
}

fn rate(v: &str) -> Option<u64> {
    let v = v.trim();
    if matches!(v, "" | "0" | "none") {
        return Some(0);
    }
    let unit = match v.as_bytes().last()?.to_ascii_lowercase() {
        b'k' => 1e3,
        b'm' => 1e6,
        b'g' => 1e9,
        _ => return None,
    };
    let n = v[..v.len() - 1].parse::<f64>().ok()? * unit;
    (1.0..=(i64::MAX / 2) as f64)
        .contains(&n)
        .then_some(n as u64)
}

impl Windows {
    pub(crate) fn parse(
        conn: &str,
        stream: &str,
        buffer: &str,
        max_rate: &str,
        server: bool,
    ) -> Result<Self, &'static str> {
        let mut connection = size(conn).ok_or("invalid conn-window")?;
        if connection == 0 {
            connection = if server { 64 << 20 } else { 32 << 20 };
        } else if connection < 256 << 10 {
            return Err("conn-window must be at least 256K");
        }
        let stream = match size(stream).ok_or("invalid stream-window")? {
            0 => connection / 4,
            n => n,
        };
        // A zero budget is shared by the session's active TCP writers.
        let send_buffer = size(buffer)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("invalid stream-send-buffer")?;
        let rate = rate(max_rate).ok_or("invalid max-rate")?;
        Ok(Self {
            connection,
            stream,
            send_buffer,
            rate,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tsubasa_windows_use_binary_sizes_and_decimal_rates() {
        let opts = Windows::parse("1M", "256k", "64K", "1.5M", false).unwrap();
        assert_eq!(opts.connection, 1048576);
        assert_eq!(opts.stream, 262144);
        assert_eq!(opts.send_buffer, 65536);
        assert_eq!(opts.rate, 1500000);
        assert_eq!(
            Windows::parse("", "", "", "", true).unwrap().stream,
            16 << 20
        );
        for invalid in ["12K", "1MB", "-1G", "1025G", "1.2M", "10大", "50000"] {
            assert!(Windows::parse(invalid, "", "", "", false).is_err());
        }
        for invalid in ["1MB", "1", "0k", "-2M", "NaNk", "10大"] {
            assert!(Windows::parse("", "", "", invalid, true).is_err());
        }
        assert_eq!(interval("1m1.5s"), Some(Duration::from_millis(61500)));
    }
}

/// Applied in both directions, independently of stream flow control.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Packets {
    pub fec: bool,
    pub group: usize,
    pub repairs: usize,
    pub flush: Duration,
    pub reorder: bool,
    pub depth: usize,
    pub hold: Duration,
    pub tail_repair: bool,
}

impl Default for Packets {
    fn default() -> Self {
        Self {
            fec: false,
            group: 16,
            repairs: 1,
            flush: Duration::from_millis(25),
            reorder: true,
            depth: 256,
            hold: Duration::from_millis(40),
            tail_repair: true,
        }
    }
}

#[derive(Default, serde::Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct PacketOptions {
    pub fec: bool,
    pub fec_gen: i64,
    pub fec_min: i64,
    pub fec_max: i64,
    pub fec_flush: String,
    pub reorder: Option<bool>,
    pub reorder_depth: i64,
    pub reorder_hold: String,
    pub tail_repair: Option<bool>,
}

impl PacketOptions {
    pub fn validate(self) -> Result<Packets, &'static str> {
        let mut packets = Packets::default();
        if !(0..=65536).contains(&self.reorder_depth) {
            return Err("invalid reorder-depth");
        }
        if self.reorder_depth > 0 {
            packets.depth = (self.reorder_depth as usize).next_power_of_two();
        }
        if !(0..=1024).contains(&self.fec_gen) {
            return Err("invalid fec-gen");
        }
        if self.fec_gen > 0 {
            packets.group = self.fec_gen as usize;
        }
        let max = if self.fec_max == 0 {
            packets.group as i64
        } else {
            self.fec_max
        };
        if !(1..=packets.group as i64).contains(&max) || !(0..=max).contains(&self.fec_min) {
            return Err("expected 0 <= fec-min <= fec-max <= fec-gen");
        }
        if self.fec_min > 64 {
            return Err("at most 64 repairs per group supported");
        }
        packets.repairs = self.fec_min.max(1) as usize;
        for (value, field, error) in [
            (self.fec_flush, &mut packets.flush, "invalid fec-flush"),
            (self.reorder_hold, &mut packets.hold, "invalid reorder-hold"),
        ] {
            if !value.is_empty() {
                let duration = interval(&value).ok_or(error)?;
                if !duration.is_zero() {
                    *field = duration;
                }
            }
        }
        packets.fec = self.fec;
        packets.reorder = self.reorder.unwrap_or(true);
        packets.tail_repair = self.tail_repair.unwrap_or(true);
        Ok(packets)
    }
}
