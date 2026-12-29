//! Addresses and port ranges, ordered by rule position. A wider prefix
//! appearing first takes precedence over a later, more specific match.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::ops::BitAnd;

use crate::config::{ipnet_like::IpNet, PortKind, PortRange};
use crate::rules::{CompiledMatcher, CompiledRule, ResolveState, Target};

/// Only masks used by the profile have a table. For each mask, the pairs
/// are sorted by masked value and then by position, including duplicates
/// needed to resume evaluation after PASS.
#[derive(Debug, Default)]
struct Prefixes<T>(BTreeMap<T, Vec<(T, usize)>>);

impl<T: Copy + Ord + BitAnd<Output = T>> Prefixes<T> {
    fn add(&mut self, value: T, mask: T, position: usize) {
        self.0
            .entry(mask)
            .or_default()
            .push((value & mask, position));
    }

    fn sort(&mut self) {
        for table in self.0.values_mut() {
            table.sort_unstable();
            table.dedup();
        }
    }

    fn first(&self, value: T, start: usize) -> Option<usize> {
        self.0
            .iter()
            .filter_map(|(&mask, table)| {
                let key = value & mask;
                let offset = table.partition_point(|entry| *entry < (key, start));
                let &(found, position) = table.get(offset)?;
                (found == key).then_some(position)
            })
            .min()
    }
}

#[derive(Debug, Default)]
struct Addresses {
    v4: Prefixes<u32>,
    v6: Prefixes<u128>,
}

impl Addresses {
    fn add(&mut self, net: IpNet, position: usize) {
        let bits = u32::from(net.prefix());
        match net.network() {
            IpAddr::V4(ip) => self.v4.add(
                u32::from(ip),
                u32::MAX.checked_shl(32 - bits).unwrap_or(0),
                position,
            ),
            IpAddr::V6(ip) => self.v6.add(
                u128::from(ip),
                u128::MAX.checked_shl(128 - bits).unwrap_or(0),
                position,
            ),
        }
    }

    fn first(&self, ip: IpAddr, start: usize) -> Option<usize> {
        match ip {
            IpAddr::V4(ip) => self.v4.first(u32::from(ip), start),
            IpAddr::V6(ip) => self.v6.first(u128::from(ip), start),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct NetworkRules {
    src: Addresses,
    dst: Addresses,
    resolve: Vec<usize>,
    src_port: Prefixes<u16>,
    dst_port: Prefixes<u16>,
    in_port: Prefixes<u16>,
}

impl NetworkRules {
    pub fn insert(&mut self, rule: &CompiledRule, position: usize) -> bool {
        match &rule.matcher {
            CompiledMatcher::IpCidr { net, source: true } => self.src.add(*net, position),
            CompiledMatcher::IpCidr { net, source: false } => {
                self.dst.add(*net, position);
                if !rule.source.no_resolve {
                    self.resolve.push(position);
                }
            }
            CompiledMatcher::Port { kind, ranges } => {
                let table = match kind {
                    PortKind::Dst => &mut self.dst_port,
                    PortKind::Src => &mut self.src_port,
                    PortKind::In => &mut self.in_port,
                };
                return table.add_ports(ranges, position);
            }
            _ => return false,
        }
        true
    }

    pub fn sort(&mut self) {
        self.src.v4.sort();
        self.src.v6.sort();
        self.dst.v4.sort();
        self.dst.v6.sort();
        self.src_port.sort();
        self.dst_port.sort();
        self.in_port.sort();
    }

    pub fn first(&self, target: &Target, start: usize, state: &ResolveState<'_>) -> Option<usize> {
        // A replayed DNS answer becomes visible at the first rule which
        // would request it. Until then, no-resolve rules must still miss.
        let destination = match target.ip.or(state.ip) {
            Some(ip) => self.dst.first(ip, start),
            None if !target.host.is_empty()
                && (!state.lookup.resolved || state.lookup.ip.is_some()) =>
            {
                let offset = self.resolve.partition_point(|&position| position < start);
                self.resolve.get(offset).copied()
            }
            None => None,
        };
        destination
            .into_iter()
            .chain(target.source_ip.and_then(|ip| self.src.first(ip, start)))
            .chain(self.dst_port.first(target.port, start))
            .chain(self.src_port.first(target.source_port, start))
            .chain(self.in_port.first(target.in_port, start))
            .min()
    }
}

impl Prefixes<u16> {
    fn add_ports(&mut self, ranges: &[PortRange], position: usize) -> bool {
        // Split intervals into aligned blocks, without enumerating ports.
        // Keep unusually fragmented lists sequential to bound index growth.
        let mut blocks = [(0u16, 0u16); 16];
        let mut count = 0;
        if ranges.is_empty() {
            self.add(0, 0, position);
            return true;
        }
        for &(first, last) in ranges {
            let (mut low, high) = (u32::from(first), u32::from(last));
            while low <= high {
                let Some(block) = blocks.get_mut(count) else {
                    return false;
                };
                let bits = low.trailing_zeros().min((high - low + 1).ilog2());
                *block = (low as u16, u16::MAX.checked_shl(bits).unwrap_or(0));
                count += 1;
                low += 1 << bits;
            }
        }
        for &(value, mask) in &blocks[..count] {
            self.add(value, mask, position);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_blocks_match_overlaps_and_boundaries_without_expanding_the_full_space() {
        let ranges: &[&[PortRange]] = &[
            &[(0, 0), (8, 13), (65535, 65535)],
            &[(9, 25), (79, 91), (90, 92)],
            &[(40000, 49999)],
            &[(0, 65535)],
        ];
        let mut table = Prefixes::default();
        for (index, rule) in ranges.iter().enumerate() {
            assert!(table.add_ports(rule, index));
        }
        table.sort();
        assert!(table.0.values().map(Vec::len).sum::<usize>() < 40);
        for port in 0..=u16::MAX {
            let expected = ranges
                .iter()
                .position(|rule| rule.iter().any(|&(a, b)| (a..=b).contains(&port)));
            assert_eq!(table.first(port, 0), expected, "port {port}");
        }
        assert_eq!(table.first(9, 1), Some(1));
        assert_eq!(table.first(9, 2), Some(3));
        assert_eq!(table.first(90, 4), None);
    }

    #[test]
    fn fragmented_port_rule_has_no_partial_index_entries() {
        let mut table = Prefixes::default();
        assert!(!table.add_ports(&[(1, 65534)], 0));
        assert!(table.0.is_empty());
        assert!(table.add_ports(&[], 1));
        assert_eq!(table.first(0, 0), Some(1));
        assert_eq!(table.first(65535, 0), Some(1));
    }
}
