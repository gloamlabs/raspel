//! Exact support for Boolean observations of nested integer sums.
//! The partition is on public predicates, never on a concrete answer.
mod bounds;
mod model;

use super::{Policy, Program, Result, Scope};
use bounds::{Bounds, Edge, Range};
use model::Model;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound::{Excluded, Included};

type Cuts = BTreeSet<i128>;
type Projections = Vec<Vec<Range>>;
type Cells = BTreeMap<Vec<bool>, BTreeMap<Vec<bool>, Projections>>;
const WORK: usize = 32_000_000;
const STORAGE: usize = 16 << 20;

// Only split a reachable interval. A laminar family has at most 2n-1
// distinct sums, so the stack depth is independent of the number of cuts.
fn visit(
    state: &Bounds,
    axes: &[(Edge, Cuts)],
    work: &mut usize,
    leaf: &mut impl FnMut(&Bounds, &mut usize) -> Option<()>,
) -> Option<()> {
    *work = work.checked_sub(1)?;
    let Some(((edge, cuts), rest)) = axes.split_first() else {
        return leaf(state, work);
    };
    let (lo, hi) = state.range(*edge);
    let mut internal = cuts.range((Excluded(lo), Included(hi))).copied().peekable();
    if internal.peek().is_none() {
        return visit(state, rest, work, leaf);
    }
    let mut start = lo;
    for stop in internal.chain(std::iter::once(hi + 1)) {
        let child = state.restrict(*edge, (start, stop - 1), work)?;
        visit(&child, rest, work, leaf)?;
        start = stop;
    }
    Some(())
}

// Equality and disequality can put disconnected regions in one transcript.
// Count the union, never its hull or the number of extensions of a value.
fn support(mut spans: Vec<Range>) -> u128 {
    spans.sort_unstable();
    let mut total = 0;
    let mut next = i128::MIN;
    for (lo, hi) in spans {
        let start = lo.max(next);
        if start <= hi {
            total += (hi - start + 1) as u128;
            next = hi + 1;
        }
    }
    total
}

struct Partition {
    cells: Cells,
    unauthorized: bool,
}

impl Model {
    fn partition(&self, s: &Scope, history: bool, work: &mut usize) -> Option<Partition> {
        let mut raw = BTreeSet::new();
        let mut grants = Vec::new();
        let mut targets = Vec::new();
        let mut residual = Vec::new();
        if !history {
            for &id in &s.allowed {
                if let Some(&(mask, _)) = self.sums.get(&id) {
                    raw.insert(mask);
                } else {
                    grants.push(id);
                }
            }
            // The maximal granted subsets are disjoint. If they cover a
            // test's sum, equal raw permissions force equal test results.
            for &id in &s.trace {
                *work = work.checked_sub(raw.len())?;
                let mask = self.tests[&id].mask;
                let cover = raw.iter().filter(|&&r| r & mask == r).fold(0, |a, r| a | r);
                if mask != cover {
                    residual.push(id);
                }
            }
            targets.extend(s.minimums.iter().map(|r| self.sums[&r.target].1));
            targets.extend(s.protected.iter().map(|r| self.sums[&r.0].1));
        }
        if residual.is_empty() {
            grants.clear();
        }
        let mut cuts = BTreeMap::<Edge, Cuts>::new();
        for id in s.known.iter().chain(&s.trace).chain(&grants) {
            let t = self.tests[id];
            let (lo, hi) = self.root.range(t.edge);
            for cut in [t.band.0, t.band.1 + 1] {
                if lo < cut && cut <= hi {
                    cuts.entry(t.edge).or_default().insert(cut);
                }
            }
        }
        let axes: Vec<_> = cuts.into_iter().collect();
        let mut cells = Cells::new();
        let mut authority = BTreeMap::new();
        let mut unauthorized = false;
        let mut space = STORAGE;
        let cols = s.known.len() + s.trace.len() + grants.len();
        visit(&self.root, &axes, work, &mut |state, work| {
            *work = work.checked_sub(1 + 2 * cols + targets.len())?;
            // Charge even when an existing transcript absorbs this leaf.
            space = space.checked_sub(1024 + 8 * cols + 256 * targets.len())?;
            let key = |ids: &[usize]| -> Option<Vec<bool>> {
                ids.iter()
                    .map(|id| {
                        let t = self.tests[id];
                        let (lo, hi) = state.range(t.edge);
                        if hi < t.band.0 || lo > t.band.1 {
                            Some(false)
                        } else if lo >= t.band.0 && hi <= t.band.1 {
                            Some(true)
                        } else {
                            // A missing split must never select one representative.
                            None
                        }
                    })
                    .collect()
            };
            let base = key(&s.known)?;
            if !residual.is_empty() {
                let answer = key(&residual)?;
                if *authority
                    .entry((base.clone(), key(&grants)?))
                    .or_insert_with(|| answer.clone())
                    != answer
                {
                    // Raw grants may distinguish the two worlds indirectly.
                    // A failed sufficient test cannot establish a violation.
                    if !raw.is_empty() {
                        return None;
                    }
                    unauthorized = true;
                }
            }
            let cell = cells
                .entry(base)
                .or_default()
                .entry(key(&s.trace)?)
                .or_insert_with(|| vec![Vec::new(); targets.len()]);
            for (spans, &edge) in cell.iter_mut().zip(&targets) {
                spans.push(state.range(edge));
            }
            Some(())
        })?;
        Some(Partition {
            cells,
            unauthorized,
        })
    }
}

impl Partition {
    fn violation(self, s: &Scope) -> Option<String> {
        if self.unauthorized {
            return Some("authority".into());
        }
        for traces in self.cells.into_values() {
            if !s.unlimited && traces.len() > 1usize.checked_shl(s.budget).unwrap_or(usize::MAX) {
                return Some(format!("budget {} bits", s.budget));
            }
            // Each transcript projects to a subset of its baseline. For
            // finite sets, equal cardinality proves full preservation.
            let baseline: Vec<_> = (0..s.protected.len())
                .map(|j| {
                    support(
                        traces
                            .values()
                            .flat_map(|v| v[s.minimums.len() + j].iter().copied())
                            .collect(),
                    )
                })
                .collect();
            for values in traces.into_values() {
                let mut counts = values.into_iter().map(support);
                for (rule, count) in s.minimums.iter().zip(&mut counts) {
                    if count < u128::from(rule.count) {
                        return Some(format!(
                            "retain {} values | support={count} (policy line {})",
                            rule.count, rule.line
                        ));
                    }
                }
                for ((&(_, line), base), count) in s.protected.iter().zip(&baseline).zip(counts) {
                    if count != *base {
                        return Some(format!("preserve (policy line {line})"));
                    }
                }
            }
        }
        None
    }

    fn refines(&self, cut: usize) -> bool {
        // Lexicographic neighbors suffice: equal prefixes are contiguous.
        self.cells.values().any(|traces| {
            let keys = traces.keys();
            keys.clone()
                .zip(keys.skip(1))
                .any(|(a, b)| a[..cut] == b[..cut])
        })
    }
}

fn build(g: &Program, p: &Policy) -> Result<Option<Model>> {
    let model = Model::build(g, p);
    if model.as_ref().is_some_and(|m| !m.valid) {
        return Err("empty input domain: inconsistent assumptions".into());
    }
    Ok(model)
}

pub(crate) fn verify(
    g: &Program,
    p: &Policy,
    emit: Option<&dyn Fn(String)>,
) -> Result<Option<bool>> {
    let Some(model) = build(g, p)? else {
        return Ok(None);
    };
    let mut work = WORK;
    for s in &p.scopes {
        let Some(partition) = model.partition(s, false, &mut work) else {
            return Ok(None);
        };
        if let Some(reason) = partition.violation(s) {
            if let Some(log) = emit {
                log(format!(
                    "DENY {} | {reason} | nested sums, no solver",
                    s.name
                ));
            }
            return Ok(Some(false));
        }
    }
    if let Some(log) = emit {
        log(format!(
            "VERIFIED | {} inputs | mathematical integers | all declared scopes | nested sums, no solver",
            p.inputs.len()
        ));
    }
    Ok(Some(true))
}

pub(super) fn refines(
    g: &Program,
    p: &Policy,
    prior: &[usize],
    verbose: bool,
) -> Result<Option<bool>> {
    let Some(model) = build(g, p)? else {
        return Ok(None);
    };
    let mut work = WORK;
    let mut decisions = Vec::new();
    for (s, &cut) in p.scopes.iter().zip(prior) {
        if cut == s.trace.len() {
            continue;
        }
        let Some(partition) = model.partition(s, true, &mut work) else {
            return Ok(None);
        };
        decisions.push((s, partition.refines(cut)));
    }
    if verbose {
        for (s, split) in &decisions {
            let label = if *split { "REFINES" } else { "UNCHANGED" };
            println!("{label} {} | nested sums, no solver", s.name);
        }
    }
    Ok(Some(decisions.iter().any(|(_, split)| *split)))
}

#[test]
fn support_merges_repeats_and_preserves_holes() {
    assert_eq!(support(vec![(3, 4), (-2, 0), (-1, 1), (4, 4)]), 6);
}
