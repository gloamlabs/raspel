//! For deterministic fixed inputs, equality of joint transcripts is the
//! intersection of the two equality relations. Each label is local to one
//! scope and one operand. Never compare numeric labels across operands.
mod measured;
mod snapshot;
mod temporal;
use super::{
    cover::{self, Groups, Span},
    Graph, Op, Result, Ty,
};
use crate::probability::{Rules, Tail};
use measured::Model;
pub use snapshot::MAX_SNAPSHOT;
use std::collections::BTreeMap;
pub(crate) use temporal::{PlanBudget, Precision};
pub use temporal::{TemporalSession, TransitionRow, WeightedShift};

const LIMIT: &str = "composition limit";
const MAX_CELLS: usize = 4096;
const MAX_FIELDS: usize = 131072;
const MAX_PAIRS: usize = 4_194_304;

#[derive(Clone)]
struct Rule {
    bits: Option<u32>,
    targets: Vec<(usize, Option<u32>)>,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Cell {
    axes: Vec<Span>,
    labels: Vec<u32>,
    // Baseline class and derived target values per tracked scope. Raw
    // targets always project from the *intersected* box.
    facts: Vec<i64>,
}

/// An opaque summary of independently checked RSPP programs on one fixed
/// input domain. Contains no program, Wasm, certificate, or actual answers.
#[must_use]
pub struct Summary {
    policy: String,
    inputs: usize,
    rules: Vec<Rule>,
    cells: Vec<Cell>,
    model: Option<Model>,
}

fn intern<T: Ord>(map: &mut BTreeMap<T, u32>, key: T) -> u32 {
    let next = map.len() as u32;
    *map.entry(key).or_insert(next)
}

#[derive(Default)]
struct Index {
    scope: usize,
    known: BTreeMap<Vec<i64>, u32>,
    trace: BTreeMap<Vec<i64>, u32>,
}

struct Builder {
    summary: Summary,
    indices: Vec<Index>,
    needed: Vec<usize>,
    dependencies: Vec<u16>,
    work: usize,
    storage: usize,
    cost: usize,
}
impl Builder {
    fn record(
        builder: &mut Option<Self>,
        policy: &str,
        g: &Graph,
        row: &[Span],
        rules: Option<&Rules>,
        tail: Option<&Tail>,
    ) -> Result<()> {
        let current = match builder {
            Some(b) => b,
            None => builder.insert(Self::new(policy, g, rules, false)?),
        };
        current.leaf(g, row, tail)
    }

    fn new(policy: &str, g: &Graph, probability: Option<&Rules>, temporal: bool) -> Result<Self> {
        let mut summary = Summary {
            policy: policy.into(),
            inputs: g.inputs,
            rules: vec![],
            cells: vec![],
            model: None,
        };
        let mut indices = vec![];
        let mut needed = vec![];
        let mut cost = 1 + g.inputs;
        for (scope, s) in g.scopes.iter().enumerate() {
            // Authority composes. A scope needs no other tracking if its
            // budget covers every possible input at a fixed baseline and
            // it has no support or probability requirements. A zero-bit policy is also
            // closed under composition since each trace is fixed by K.
            let free: u32 = (0..g.inputs)
                .filter(|i| !s.known.contains(i))
                .map(|i| if g.code[i].0 == Ty::Int { 64 } else { 1 })
                .sum();
            let measured = probability.is_some_and(|r| r.limits.iter().any(|l| l.scope == scope));
            // Changing inputs can split even a scope whose budget suffices
            // for every possible value in a single epoch.
            if !temporal
                && !measured
                && s.targets.is_empty()
                && s.bits.is_none_or(|b| b == 0 || b >= free)
            {
                continue;
            }
            summary.rules.push(Rule {
                bits: s.bits,
                targets: s.targets.clone(),
            });
            indices.push(Index {
                scope,
                ..Index::default()
            });
            needed.extend_from_slice(&s.known);
            needed.extend_from_slice(&s.trace);
            needed.extend(s.targets.iter().map(|t| t.0).filter(|&i| i >= g.inputs));
            cost += 8 + s.known.len() + s.trace.len() + s.targets.len();
        }
        if let Some(rules) = probability {
            let model = Model::new(g, rules, &indices)?;
            cost += model.extra.len();
            needed.extend_from_slice(&model.extra);
            summary.model = Some(model);
        }
        needed.sort_unstable();
        needed.dedup();
        let mut dependencies = vec![0; g.code.len()];
        for (id, &(_, op)) in g.code.iter().enumerate() {
            dependencies[id] = match op {
                Op::Input => 1u16 << id,
                Op::Literal(_) => 0,
                Op::Not(a) => dependencies[a],
                Op::Binary(_, a, b) => dependencies[a] | dependencies[b],
                Op::Select(t, a, b) => dependencies[t] | dependencies[a] | dependencies[b],
            };
        }
        Ok(Self {
            summary,
            indices,
            needed,
            dependencies,
            work: 4_000_000,
            storage: MAX_FIELDS,
            cost,
        })
    }

    fn leaf(&mut self, g: &Graph, initial: &[Span], tail: Option<&Tail>) -> Result<()> {
        // A structural proof can cover a varying output with a single
        // leaf. Split locally until every tracked key is exact. Only the
        // new program is available here. Children inherit legality.
        let mut pending = vec![];
        let mut scratch = initial.to_vec();
        loop {
            self.work = self
                .work
                .checked_sub(g.code.len() + self.cost)
                .ok_or(LIMIT)?;
            if let Some(&root) = self.needed.iter().find(|&&i| scratch[i].0 != scratch[i].1) {
                let mut axes = scratch[..g.inputs].to_vec();
                let (axis, &Span(lo, hi)) = axes
                    .iter()
                    .enumerate()
                    .filter(|(i, r)| self.dependencies[root] & (1 << i) != 0 && r.0 < r.1)
                    .max_by_key(|(_, r)| i128::from(r.1) - i128::from(r.0))
                    .ok_or("unresolved summary")?;
                let mid = (i128::from(lo) + i128::from(hi)).div_euclid(2) as i64;
                axes[axis] = Span(mid + 1, hi);
                pending.push(axes.clone());
                axes[axis] = Span(lo, mid);
                pending.push(axes);
            } else {
                if self.summary.cells.len() >= MAX_CELLS {
                    return Err(LIMIT);
                }
                self.storage = self.storage.checked_sub(self.cost).ok_or(LIMIT)?;
                let mut cell = Cell {
                    axes: scratch[..g.inputs].to_vec(),
                    labels: vec![],
                    facts: vec![],
                };
                let key = |ids: &[usize]| ids.iter().map(|&i| scratch[i].0).collect::<Vec<_>>();
                for index in &mut self.indices {
                    let s = &g.scopes[index.scope];
                    cell.labels.push(intern(&mut index.trace, key(&s.trace)));
                    cell.facts
                        .push(i64::from(intern(&mut index.known, key(&s.known))));
                    cell.facts.extend(
                        s.targets
                            .iter()
                            .filter(|t| t.0 >= g.inputs)
                            .map(|t| scratch[t.0].0),
                    );
                }
                if let Some(model) = &self.summary.model {
                    cell.facts.extend(key(&model.extra));
                    if let Some(tail) = tail {
                        for &i in &model.counts {
                            cell.axes[i] = tail.absolute(cell.axes[i])?;
                        }
                    }
                }
                self.summary.cells.push(cell);
            }
            let Some(axes) = pending.pop() else {
                return Ok(());
            };
            scratch[..g.inputs].copy_from_slice(&axes);
            for (i, &(_, op)) in g.code.iter().enumerate().skip(g.inputs) {
                scratch[i] = cover::transfer(op, &scratch)?;
            }
        }
    }
}

impl Summary {
    /// Check an independent artifact once, saving only its exact partition.
    /// A valid standalone proof may require too much space to compose.
    pub fn verify(policy: &str, program: &str, module: &[u8], proof: &[u8]) -> Result<Self> {
        let mut builder = None;
        super::inspect(policy, program, module, proof, |g, row| {
            Builder::record(&mut builder, policy, g, row, None, None)
        })?;
        let mut result = builder.ok_or("empty domain")?.summary;
        result.compact();
        Ok(result)
    }

    /// Number of legal boxes after coalescing adjacent equivalent boxes.
    pub fn regions(&self) -> usize {
        self.cells.len()
    }

    /// Combine already verified histories without reading either program.
    /// The caller binds both operands to the same subjects and fixed values.
    /// On error neither operand changes. Publish only after committing success.
    pub fn compose(&self, next: &Self) -> Result<Self> {
        if self.policy != next.policy || self.version() != next.version() {
            return Err("policy mismatch");
        }
        next.refine(&self.cells)
    }

    fn refine(&self, old: &[Cell]) -> Result<Self> {
        if self.inputs != 1 && old.len() * self.cells.len() > MAX_PAIRS {
            return Err(LIMIT);
        }
        let cost = 1
            + self.model.as_ref().map_or(0, |m| m.extra.len())
            + self.inputs
            + self
                .rules
                .iter()
                .map(|s| 8 + s.targets.len())
                .sum::<usize>();
        let mut cells = Vec::new();
        let mut maps: Vec<_> = self.rules.iter().map(|_| BTreeMap::new()).collect();
        // With one input, both covers are sorted disjoint intervals.
        // Sweep them in linear time even when both have thousands of cuts.
        let mut start = 0;
        for current in &self.cells {
            if self.inputs == 1 {
                while start < old.len() && old[start].axes[0].1 < current.axes[0].0 {
                    start += 1;
                }
            }
            for previous in &old[start..] {
                if self.inputs == 1 && previous.axes[0].0 > current.axes[0].1 {
                    break;
                }
                if !intersects(&current.axes, &previous.axes) {
                    continue;
                }
                if cells.len() >= MAX_CELLS || (cells.len() + 1) * cost > MAX_FIELDS {
                    return Err(LIMIT);
                }
                let axes = current
                    .axes
                    .iter()
                    .zip(&previous.axes)
                    .map(|(a, b)| Span(a.0.max(b.0), a.1.min(b.1)))
                    .collect();
                let labels = maps
                    .iter_mut()
                    .enumerate()
                    .map(|(i, map)| intern(map, (previous.labels[i], current.labels[i])))
                    .collect();
                cells.push(Cell {
                    axes,
                    labels,
                    facts: current.facts.clone(),
                });
            }
        }
        let mut result = Self {
            policy: self.policy.clone(),
            inputs: self.inputs,
            rules: self.rules.clone(),
            model: self.model.clone(),
            cells,
        };
        result.compact();
        result.check_classes(&result.cells)?;
        if let Some(model) = &result.model {
            model.check(&result.cells)?;
        }
        Ok(result)
    }

    fn check_classes(&self, cells: &[Cell]) -> Result<()> {
        let mut offset = 0;
        for (i, rule) in self.rules.iter().enumerate() {
            let mut groups = Groups::new();
            for cell in cells {
                let group = groups.entry(vec![cell.facts[offset]]).or_default();
                let mut pos = offset;
                let targets = rule.targets.iter().map(|&(r, _)| {
                    let span = if r < self.inputs {
                        cell.axes[r]
                    } else {
                        pos += 1;
                        let value = cell.facts[pos];
                        Span(value, value)
                    };
                    (r, span)
                });
                cover::charge(
                    group,
                    vec![i64::from(cell.labels[i])],
                    rule.bits,
                    targets,
                    self.inputs,
                )?;
            }
            cover::finish(&rule.targets, groups)?;
            offset += 1 + rule.targets.iter().filter(|t| t.0 >= self.inputs).count();
        }
        Ok(())
    }

    // Adjacent boxes coalesce only if all other dimensions, every scope's
    // class, the baseline keys and all derived target facts coincide.
    fn compact(&mut self) {
        for axis in 0..self.inputs {
            let same = |a: &Cell, b: &Cell| {
                a.labels
                    .cmp(&b.labels)
                    .then_with(|| a.facts.cmp(&b.facts))
                    .then_with(|| a.axes[..axis].cmp(&b.axes[..axis]))
                    .then_with(|| a.axes[axis + 1..].cmp(&b.axes[axis + 1..]))
            };
            self.cells
                .sort_unstable_by(|a, b| same(a, b).then(a.axes[axis].cmp(&b.axes[axis])));
            self.cells.dedup_by(|right, left| {
                if same(left, right).is_eq()
                    && left.axes[axis].1.checked_add(1) == Some(right.axes[axis].0)
                {
                    left.axes[axis].1 = right.axes[axis].1;
                    true
                } else {
                    false
                }
            });
        }
        self.cells.sort_unstable_by(|a, b| a.axes.cmp(&b.axes));
        // Normalize the labels by first occurrence in spatial order.
        for i in 0..self.rules.len() {
            let mut ids = BTreeMap::new();
            for cell in &mut self.cells {
                cell.labels[i] = intern(&mut ids, cell.labels[i]);
            }
        }
    }
}

fn intersects(a: &[Span], b: &[Span]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.0 <= y.1 && y.0 <= x.1)
}
