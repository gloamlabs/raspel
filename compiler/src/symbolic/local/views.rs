//! Once an observation is constant on each legal box, collect exact
//! observation classes. Equal transcripts in disconnected boxes must meet.
use super::{
    range::{support, Range},
    Cover, Pair, Scope,
};
use std::collections::BTreeMap;

type Key = Vec<i64>;
type Projections = Vec<Vec<Range>>;

#[derive(Default)]
struct Baseline {
    authorized: BTreeMap<Key, Key>,
    transcripts: BTreeMap<Key, Projections>,
}

pub(super) struct View<'a> {
    scope: &'a Scope,
    check_authority: bool,
    pub pinned: bool,
    targets: Vec<(usize, Option<u32>)>,
    cells: BTreeMap<Key, Baseline>,
}

impl<'a> View<'a> {
    pub fn new(cover: &Cover<'_>, s: &'a Scope, fixed: &mut Vec<usize>) -> Option<Self> {
        let graph = cover.graph;
        let values = &cover.values;
        let known = Pair {
            baseline: &s.known,
            given: &s.allowed,
            observed: &s.trace,
        }
        .determined(graph, values);
        // A sufficient structural bound avoids enumerating e.g. every
        // possible value of an authorized 64-bit result.
        let fits =
            s.unlimited || values.bits(graph, &s.known, &s.trace, false) <= u64::from(s.budget);
        let project = |id: usize| {
            cover.forms[id]
                .as_ref()
                .and_then(|f| f.injective_axis())
                .unwrap_or(id)
        };
        // If no constraint, known fact or answer touches a target's
        // inputs, they remain free in every transcript. A single shared
        // dependency disables this shortcut, including indirect constraints.
        let used = cover
            .policy
            .assumptions
            .iter()
            .chain(&s.known)
            .chain(&s.trace)
            .fold(0, |bits, &id| bits | cover.deps[id]);
        let targets: Vec<_> = s
            .minimums
            .iter()
            .filter(|m| m.count > 1)
            .map(|m| (project(m.target), Some(m.count)))
            .chain(
                s.protected
                    .iter()
                    .filter(|&&(id, _)| !s.trace.is_empty() && cover.deps[id] & used != 0)
                    .map(|&(id, _)| (project(id), None)),
            )
            .collect();
        if known && fits && targets.is_empty() {
            return None;
        }
        fixed.extend(&s.known);
        fixed.extend(&s.trace);
        if !known {
            fixed.extend(&s.allowed);
        }
        // A raw input ranges over its full interval on a legal box. A
        // remaining derived expression could skip values, so require a singleton.
        for &(id, _) in &targets {
            if !graph.code[id].op.starts_with("input ") {
                fixed.push(id);
            }
        }
        // If a nontrivial minimum target is itself known or released,
        // every inhabited observation class has exactly one possible value.
        let observed: std::collections::HashSet<_> = s
            .known
            .iter()
            .chain(&s.trace)
            .map(|&id| values.number(project(id)))
            .collect();
        let pinned = targets
            .iter()
            .any(|&(id, floor)| floor.is_some() && observed.contains(&values.number(id)));
        Some(Self {
            pinned,
            scope: s,
            check_authority: !known,
            targets,
            cells: BTreeMap::new(),
        })
    }

    pub fn include(&mut self, row: &[Range]) -> bool {
        let key = |ids: &[usize]| ids.iter().map(|&id| row[id].0).collect::<Key>();
        let s = self.scope;
        let base = self.cells.entry(key(&s.known)).or_default();
        let trace = key(&s.trace);
        if self.check_authority {
            let prior = base
                .authorized
                .entry(key(&s.allowed))
                .or_insert_with(|| trace.clone());
            if *prior != trace {
                return false;
            }
        }
        let sets = base
            .transcripts
            .entry(trace)
            .or_insert_with(|| vec![Vec::new(); self.targets.len()]);
        for (set, &(id, _)) in sets.iter_mut().zip(&self.targets) {
            set.push(row[id]);
        }
        s.unlimited || base.transcripts.len() <= 1usize.checked_shl(s.budget).unwrap_or(usize::MAX)
    }

    pub fn complete(self) -> bool {
        for mut base in self.cells.into_values() {
            for (index, (_, floor)) in self.targets.iter().enumerate() {
                let required = match floor {
                    Some(n) => i128::from(*n),
                    None => {
                        // Every transcript's image is a subset of its baseline
                        // image, so equal finite cardinality proves preservation.
                        let mut all: Vec<_> = base
                            .transcripts
                            .values()
                            .flat_map(|sets| sets[index].iter().copied())
                            .collect();
                        support(&mut all)
                    }
                };
                if base
                    .transcripts
                    .values_mut()
                    .any(|sets| support(&mut sets[index]) < required)
                {
                    return false;
                }
            }
        }
        true
    }
}
