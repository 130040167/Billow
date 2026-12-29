//! The controller and open connections use the same rule names and payloads.
//! Configuration syntax differs from the API for logical rules and options.

use std::borrow::Cow::{self, Borrowed, Owned};
use std::collections::BTreeMap;
use std::fmt::Write;

use super::{Config, Matcher, PortKind, PortRange, ProcessKind};

/// Top-level rules use the empty list name. Named sub-rule lists are nonempty.
/// Avoid retaining a second copy of every domain or provider name.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct RulePayloads(BTreeMap<Box<str>, BTreeMap<usize, Box<str>>>);

impl RulePayloads {
    pub(super) fn remember(&mut self, list: &str, index: usize, original: String) {
        self.0
            .entry(list.into())
            .or_default()
            .insert(index, original.into());
    }
}

impl Config {
    pub(crate) fn rule_fields<'a>(
        &'a self,
        matcher: &'a Matcher,
        index: usize,
        list: Option<&str>,
    ) -> (&'static str, Cow<'a, str>) {
        let original = match matcher {
            Matcher::SubRule { .. }
            | Matcher::Port { .. }
            | Matcher::IpSuffix { .. }
            | Matcher::And(_)
            | Matcher::Or(_)
            | Matcher::Not(_) => self
                .rule_payloads
                .0
                .get(list.unwrap_or_default())
                .and_then(|rows| rows.get(&index))
                .map(Box::as_ref),
            _ => None,
        };
        matcher.api_fields(original)
    }
}

pub(super) fn ports(ranges: &[PortRange]) -> String {
    let mut result = String::new();
    for &(first, last) in ranges {
        if !result.is_empty() {
            result.push('/');
        }
        write!(result, "{first}").unwrap();
        if first != last {
            write!(result, "-{last}").unwrap();
        }
    }
    result
}

impl Matcher {
    pub(super) fn logical_payload(&self, originals: &[Option<String>]) -> String {
        let (rules, op) = match self {
            Self::And(rules) => (rules, " && "),
            Self::Or(rules) => (rules, " || "),
            Self::Not(rule) => {
                let original = originals.first().and_then(Option::as_deref);
                let (kind, payload) = rule.matcher.api_fields(original);
                return format!("(!({kind},{payload}))");
            }
            _ => unreachable!("only logical rules have subexpressions"),
        };
        let mut result = String::from("(");
        for (index, rule) in rules.iter().enumerate() {
            if index != 0 {
                result.push_str(op);
            }
            let original = originals.get(index).and_then(Option::as_deref);
            let (kind, payload) = rule.matcher.api_fields(original);
            write!(result, "({kind},{payload})").unwrap();
        }
        result.push(')');
        result
    }

    pub(super) fn api_fields<'a>(
        &'a self,
        original: Option<&'a str>,
    ) -> (&'static str, Cow<'a, str>) {
        use Matcher::*;
        match self {
            Domain(v) => ("Domain", Borrowed(v)),
            DomainSuffix(v) => ("DomainSuffix", Borrowed(v)),
            DomainKeyword(v) => ("DomainKeyword", Borrowed(v)),
            DomainRegex(v) => ("DomainRegex", Borrowed(v)),
            DomainWildcard(v) => ("DomainWildcard", Borrowed(v)),
            GeoSite(v) => ("GeoSite", Borrowed(v)),
            GeoIp {
                source, country, ..
            } => (
                if *source { "SrcGeoIP" } else { "GeoIP" },
                Borrowed(country),
            ),
            IpAsn { source, asn, .. } => {
                (if *source { "SrcIPASN" } else { "IPASN" }, Borrowed(asn))
            }
            IpCidr { source, net, .. } => (
                if *source { "SrcIPCIDR" } else { "IPCIDR" },
                Owned(net.to_string()),
            ),
            IpSuffix { source, net, .. } => (
                if *source { "SrcIPSuffix" } else { "IPSuffix" },
                original.map_or_else(|| Owned(net.to_string()), Borrowed),
            ),
            Port { kind, ranges } => {
                let kind = match kind {
                    PortKind::Src => "SrcPort",
                    PortKind::Dst => "DstPort",
                    PortKind::In => "InPort",
                };
                (
                    kind,
                    original.map_or_else(|| Owned(ports(ranges)), Borrowed),
                )
            }
            Dscp { payload, .. } => ("DSCP", Borrowed(payload)),
            Uid { payload, .. } => ("Uid", Borrowed(payload)),
            Network(kind) => ("Network", Borrowed(kind.as_str())),
            InType(types) => (
                "InType",
                Owned(
                    types
                        .iter()
                        .map(|t| t.as_str())
                        .collect::<Vec<_>>()
                        .join("/"),
                ),
            ),
            InName(v) => ("InName", Borrowed(v)),
            InUser(v) => ("InUser", Borrowed(v)),
            RematchName(v) => ("RematchName", Borrowed(v)),
            Process {
                kind,
                pattern,
                regex,
            } => {
                let kind = match (kind, regex) {
                    (ProcessKind::Name, false) => "ProcessName",
                    (ProcessKind::Path, false) => "ProcessPath",
                    (ProcessKind::Name, true) => "ProcessNameRegex",
                    (ProcessKind::Path, true) => "ProcessPathRegex",
                };
                (kind, Borrowed(pattern))
            }
            ProcessWildcard { kind, pattern } => (
                match kind {
                    ProcessKind::Name => "ProcessNameWildcard",
                    ProcessKind::Path => "ProcessPathWildcard",
                },
                Borrowed(pattern),
            ),
            RuleSet { name, .. } => ("RuleSet", Borrowed(name)),
            SubRule { gate, .. } => (
                "SubRules",
                original.map_or_else(|| Owned(format!("({})", gate.matcher)), Borrowed),
            ),
            And(_) => (
                "AND",
                original.map_or_else(|| Owned(self.logical_payload(&[])), Borrowed),
            ),
            Or(_) => (
                "OR",
                original.map_or_else(|| Owned(self.logical_payload(&[])), Borrowed),
            ),
            Not(_) => (
                "NOT",
                original.map_or_else(|| Owned(self.logical_payload(&[])), Borrowed),
            ),
            Match => ("Match", Borrowed("")),
        }
    }
}
