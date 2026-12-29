//! Merge indexed matches with the remaining rules in configuration order,
//! including the positions where DNS or process lookups are first needed.

mod network;

use std::collections::{hash_map::Entry, HashMap};

use super::{
    process_fold, CompiledMatcher, CompiledRule, ProcessKind, ProcessPattern, ResolveState, Target,
};
use network::NetworkRules;

type Positions = HashMap<Box<str>, usize>;

#[derive(Debug, Default)]
struct ProcessRules {
    names: Positions,
    paths: Positions,
    // Until metadata is available, even a non-matching process rule can
    // request the socket owner. Visit the first such position in order.
    positions: Vec<usize>,
}

#[derive(Debug, Default)]
pub(super) struct RuleIndex {
    exact: Positions,
    suffix: Positions,
    process: Option<Box<ProcessRules>>,
    network: Option<Box<NetworkRules>>,
    // Only duplicates need a list. The key is the first rule position.
    repeats: HashMap<usize, Vec<usize>>,
    other: Vec<usize>,
}

impl RuleIndex {
    pub fn build(rules: &[CompiledRule]) -> Option<Self> {
        use CompiledMatcher::{Domain, DomainSuffix, IpCidr, Port, Process};
        use ProcessPattern::Exact;
        const MIN_INDEXED_RULES: usize = 64;
        if rules
            .iter()
            .filter(|rule| {
                matches!(
                    rule.matcher,
                    Domain(_)
                        | DomainSuffix(_)
                        | IpCidr { .. }
                        | Port { .. }
                        | Process {
                            pattern: Exact(_),
                            ..
                        }
                )
            })
            .take(MIN_INDEXED_RULES)
            .count()
            < MIN_INDEXED_RULES
        {
            return None;
        }

        let mut index = Self::default();
        for (position, rule) in rules.iter().enumerate() {
            let entry = match &rule.matcher {
                Domain(name) => index.exact.entry(name.as_str().into()),
                DomainSuffix(name) => index.suffix.entry(name.as_str().into()),
                IpCidr { .. } | Port { .. } => {
                    if !index
                        .network
                        .get_or_insert_with(Box::default)
                        .insert(rule, position)
                    {
                        index.other.push(position);
                    }
                    continue;
                }
                Process {
                    kind,
                    pattern: Exact(pattern),
                } => {
                    let process = index.process.get_or_insert_with(Box::default);
                    process.positions.push(position);
                    let map = match kind {
                        ProcessKind::Name => &mut process.names,
                        ProcessKind::Path => &mut process.paths,
                    };
                    map.entry(
                        pattern
                            .chars()
                            .map(process_fold)
                            .collect::<String>()
                            .into_boxed_str(),
                    )
                }
                _ => {
                    index.other.push(position);
                    continue;
                }
            };
            match entry {
                Entry::Vacant(entry) => {
                    entry.insert(position);
                }
                Entry::Occupied(entry) => index
                    .repeats
                    .entry(*entry.get())
                    .or_default()
                    .push(position),
            }
        }
        if let Some(network) = &mut index.network {
            network.sort();
        }
        (index.other.len() != rules.len()).then_some(index)
    }

    pub fn candidates<'a>(
        &'a self,
        target: &Target,
        start: usize,
        state: &ResolveState<'_>,
    ) -> impl Iterator<Item = usize> + 'a {
        let first = self.first_match(target, start, state);
        let offset = self.other.partition_point(|&position| position < start);
        self.other[offset..]
            .iter()
            .copied()
            .take_while(move |position| first.is_none_or(|first| *position < first))
            .chain(first)
    }

    fn first_match(
        &self,
        target: &Target,
        start: usize,
        state: &ResolveState<'_>,
    ) -> Option<usize> {
        let next = |&first: &usize| {
            if first >= start {
                return Some(first);
            }
            let positions = self.repeats.get(&first)?;
            positions
                .get(positions.partition_point(|position| *position < start))
                .copied()
        };
        let host = target.rule_host();
        let mut first = self.exact.get(host).and_then(next);
        if !self.suffix.is_empty() && first != Some(start) {
            let suffixes = std::iter::once(host)
                .chain(host.match_indices('.').map(|(dot, _)| &host[dot + 1..]));
            first = first
                .into_iter()
                .chain(suffixes.filter_map(|suffix| self.suffix.get(suffix).and_then(next)))
                .min();
        }
        if let Some(network) = &self.network {
            if first != Some(start) {
                first = first
                    .into_iter()
                    .chain(network.first(target, start, state))
                    .min();
            }
        }
        if let Some(process) = &self.process {
            let offset = process
                .positions
                .partition_point(|position| *position < start);
            if let Some(&position) = process.positions.get(offset) {
                if first.is_none_or(|earlier| position < earlier) {
                    if state.find_process {
                        return Some(position);
                    }
                    let name = process_match(&process.names, target.process_name.as_deref())
                        .and_then(next);
                    let path = process_match(&process.paths, target.process_path.as_deref())
                        .and_then(next);
                    first = first.into_iter().chain(name).chain(path).min();
                }
            }
        }
        first
    }
}

fn process_match<'a>(positions: &'a Positions, value: Option<&str>) -> Option<&'a usize> {
    if positions.is_empty() {
        return None;
    }
    let value = value.unwrap_or_default();
    // Avoid allocating a lowercase copy for a typical executable name.
    let mut scratch = [0u8; 256];
    if value.len() <= scratch.len() && value.is_ascii() {
        let key = &mut scratch[..value.len()];
        key.copy_from_slice(value.as_bytes());
        key.make_ascii_lowercase();
        return positions.get(std::str::from_utf8(key).expect("ASCII process key"));
    }
    let key: String = value.chars().map(process_fold).collect();
    positions.get(key.as_str())
}
