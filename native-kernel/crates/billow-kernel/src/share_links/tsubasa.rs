// SPDX-License-Identifier: GPL-3.0-only
// Adapted from MetaCubeX/mihomo@341c0dd. See native-kernel/THIRD_PARTY_NOTICES.md.
//! Tsubasa links use the complete decoded userinfo as one password.
use super::{
    format_host_port, format_standard_uri, map_get, opt_bool, opt_trimmed_str, opt_u64,
    percent_decode, percent_encode, query_get, reject_unknown_keys, req_port, req_raw_str,
    req_server, set_bool, set_str, set_u64, split_standard_uri, Mapping, QueryBuilder, Value,
};

/// YAML accepts ranges. The share format only accepts comma-separated port
/// numbers. Bound expansion before allocating storage for an entire range.
pub(crate) fn client_ports(raw: &str) -> Result<Vec<u16>, &'static str> {
    fn number(s: &str) -> Result<u16, &'static str> {
        let s = s.trim().trim_matches(['[', ']', ' ']);
        if s.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(n @ 1..) = s.parse::<u16>() {
                return Ok(n);
            }
        }
        Err("ports must contain ports in 1..=65535")
    }
    let mut ports = Vec::new();
    if raw.is_empty() {
        return Ok(ports);
    }
    for item in raw.split([',', '/']) {
        let (from, to) = item.split_once('-').unwrap_or((item, item));
        let (from, to) = (number(from)?, number(to)?);
        for port in from.min(to)..=from.max(to) {
            if ports.len() == 8 || ports.contains(&port) {
                return Err("ports accepts at most 8 distinct ports without duplicates");
            }
            ports.push(port);
        }
    }
    Ok(ports)
}

fn address(value: &str) -> Result<Value, String> {
    let ip = value.parse::<std::net::IpAddr>().ok().or_else(|| {
        value
            .parse::<std::net::SocketAddr>()
            .ok()
            .filter(|a| a.port() != 0)
            .map(|a| a.ip())
    });
    if ip.is_some_and(|ip| {
        let ip = ip.to_canonical();
        !ip.is_unspecified() && !ip.is_multicast()
    }) {
        Ok(Value::String(value.to_owned()))
    } else {
        Err("Tsubasa 的 also 地址无效".into())
    }
}

pub(super) fn parse(rest: &str) -> Result<Mapping, String> {
    let parts = split_standard_uri(rest, None)?;
    let password = parts
        .userinfo
        .as_deref()
        .map(percent_decode)
        .filter(|s| !s.is_empty())
        .ok_or("Tsubasa 缺少密码")?;
    let get = |name: &str| query_get(&parts.query, &[name]).unwrap_or("");
    if !get("via").is_empty() {
        return Err("Tsubasa 暂不支持 via".into());
    }
    let mut look = get("look").to_ascii_lowercase();
    match get("transport").to_ascii_lowercase().as_str() {
        "" | "udp" | "faketcp-auto" => {}
        "tcp" => {
            if look == "tls" {
                look = "quic".into();
            }
        }
        _ => return Err("Tsubasa 不支持此 transport".into()),
    }
    let mut node = Mapping::new();
    let name = parts
        .fragment
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| format_host_port(&parts.host, parts.port));
    set_str(&mut node, "name", &name);
    set_str(&mut node, "type", "tsubasa");
    set_str(&mut node, "server", &parts.host);
    set_u64(&mut node, "port", u64::from(parts.port));
    let ports = get("ports");
    if !ports.is_empty() {
        if ports.contains(['-', '/', '[', ']']) || client_ports(ports).is_err() {
            return Err("Tsubasa 分享链接的 ports 需要 1 到 8 个互不重复的端口，用逗号分隔".into());
        }
        set_str(&mut node, "ports", ports);
    }
    set_str(&mut node, "password", &password);
    set_bool(&mut node, "udp", true);
    match get("obfs").to_ascii_lowercase().as_str() {
        "" | "none" => {}
        "tls" if look.is_empty() => set_bool(&mut node, "obfs", true),
        _ => return Err("Tsubasa 的 obfs 与 look 配置无效".into()),
    }
    if !look.is_empty() {
        if look != "quic" {
            return Err("Tsubasa 仅支持 look=quic".into());
        }
        set_str(&mut node, "look", "quic");
        if !get("sni").is_empty() {
            set_str(&mut node, "look-name", get("sni"));
        }
        if get("hello").eq_ignore_ascii_case("browser") {
            set_str(&mut node, "hello", "browser");
        }
    }
    if !get("also").is_empty() {
        let values = get("also")
            .split(',')
            .map(address)
            .collect::<Result<Vec<_>, _>>()?;
        node.insert("also".into(), Value::Sequence(values));
    }
    Ok(node)
}

pub(super) fn serialize(map: &Mapping) -> Result<String, String> {
    reject_unknown_keys(
        map,
        &[
            "type",
            "server",
            "name",
            "port",
            "ports",
            "password",
            "udp",
            "obfs",
            "look",
            "look-name",
            "hello",
            "also",
        ],
        None,
    )?;
    let password = req_raw_str(map, "password", "Tsubasa")?;
    if opt_bool(map, "udp")? != Some(true) {
        return Err("Tsubasa 分享链接会启用 UDP，无法无损导出此节点".into());
    }
    let mut query = QueryBuilder::new();
    let ports = match map_get(map, "ports") {
        Some(Value::Number(n)) => n.to_string(),
        _ => opt_trimmed_str(map, "ports")?
            .unwrap_or_default()
            .to_owned(),
    };
    let ports = client_ports(&ports).map_err(|_| "Tsubasa 端口列表无效")?;
    if !ports.is_empty() {
        query.push(
            "ports",
            ports
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    let port = match (opt_u64(map, "port")?, ports.first()) {
        (None | Some(0), Some(&first)) => first,
        _ => req_port(map)?,
    };
    let look = opt_trimmed_str(map, "look")?;
    if opt_bool(map, "obfs")?.unwrap_or_default() {
        if look.is_some() {
            return Err("Tsubasa 的 obfs 和 look 不能同时开启".into());
        }
        query.push("obfs", "tls");
    }
    if let Some(mode) = look {
        if mode != "quic" {
            return Err("Tsubasa 仅支持 look=quic".into());
        }
        query.push("look", mode);
    }
    for (field, key) in [("look-name", "sni"), ("hello", "hello")] {
        if let Some(value) = opt_trimmed_str(map, field)? {
            if look.is_none() || field == "hello" && value != "browser" {
                return Err(format!("Tsubasa 的 {field} 无效"));
            }
            query.push(key, value);
        }
    }
    if let Some(values) = map_get(map, "also") {
        let mut addresses = Vec::new();
        for entry in values.as_sequence().ok_or("Tsubasa 的 also 需要地址列表")? {
            let text = entry.as_str().ok_or("Tsubasa 的 also 地址无效")?;
            address(text)?;
            addresses.push(text);
        }
        if !addresses.is_empty() {
            query.push("also", addresses.join(","));
        }
    }
    Ok(format_standard_uri(
        "tsubasa",
        Some(&percent_encode(password)),
        req_server(map)?,
        port,
        &query,
        opt_trimmed_str(map, "name")?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tsubasa_links_preserve_credentials_ipv6_and_transport() {
        for rest in [
            "a%3Ab%40c@example.org:9999?ports=443%2C8443&look=quic&sni=a.example%2Cb.example",
            "a%3Ab%40c@[2001:db8::1]:15300?look=quic&sni=example.org&hello=browser&also=192.0.2.1,192.0.2.2:15301#test",
            "a:b%40c@example.org:15300?transport=faketcp-auto&obfs=tls",
            "a%3Ab%40c@example.org:15300?transport=tcp&look=tls",
        ] {
            let node = parse(rest).unwrap();
            assert_eq!(node["password"], "a:b@c");
            let link = serialize(&node).unwrap();
            assert_eq!(super::super::parse_uri(&link).unwrap(), node);
        }
        for rest in [
            "pass@host:1?obfs=tls&look=quic",
            "host:15300",
            "p@host:1?via=proxy",
            "pass@host:1?also=host",
            "pass@host:1?ports=123-125",
            "pass@host:1?ports=123/125",
            "pass@host:1?ports=123,123",
            "pass@host:1?ports=123,0",
            "pass@host:1?ports=123,",
            "pass@host:1?ports=123,65536",
            "pass@host:1?ports=1,2,3,4,5,6,7,8,9",
        ] {
            assert!(parse(rest).is_err());
        }
    }

    #[test]
    fn tsubasa_ports_expand_within_the_link_limit_and_supply_the_authority() {
        let mut node = parse("p@host:1#test").unwrap();
        node.remove("port");
        for (value, expected) in [
            ("443/8443-8445", "443,8443,8444,8445"),
            ("65535-65534", "65534,65535"),
            ("1-8", "1,2,3,4,5,6,7,8"),
        ] {
            set_str(&mut node, "ports", value);
            let link = serialize(&node).unwrap();
            let decoded = super::super::parse_uri(&link).unwrap();
            assert_eq!(decoded["ports"], expected);
            assert_eq!(decoded["port"], u64::from(client_ports(value).unwrap()[0]));
        }
        for invalid in ["0", "1-65535", "1-7,7", "1, /2", "1,2/", "-1", "x", "*"] {
            set_str(&mut node, "ports", invalid);
            assert!(serialize(&node).is_err(), "{invalid}");
        }
    }

    #[test]
    fn additional_addresses_reject_unspecified_and_multicast_ips() {
        for addr in [
            "0.0.0.0",
            "ff02::1",
            "::ffff:224.0.0.1",
            "[::]:55",
            "127.0.0.1:0",
        ] {
            assert!(address(addr).is_err(), "{addr}");
        }
    }
}
