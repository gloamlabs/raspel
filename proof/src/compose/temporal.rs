//! One exact joint marginal per protected epoch, never a list of paths.
//! Each row pairs a historical box with its translated current image.
//! All points in a row have the same per-point weight and transcript.
mod kernel;
use super::{
    intern, intersects, Builder, Cell, Result, Span, Summary, MAX_CELLS, MAX_FIELDS, MAX_PAIRS,
};
use crate::probability::{self, width};
use kernel::{shift, Kernel};
pub use kernel::{TransitionRow, WeightedShift};
use num_bigint::BigUint as Nat;
use std::collections::BTreeMap;

const LIMIT: &str = "temporal probability limit";
const MAX_EPOCHS: usize = 64;

struct Work {
    pairs: usize,
    fields: usize,
    projections: usize,
}
impl Default for Work {
    fn default() -> Self {
        Self {
            pairs: MAX_PAIRS,
            fields: MAX_FIELDS,
            projections: 1_000_000,
        }
    }
}
impl Work {
    fn pair(&mut self) -> Result<()> {
        self.pairs = self.pairs.checked_sub(1).ok_or(LIMIT)?;
        Ok(())
    }
    fn store(&mut self, fields: usize) -> Result<()> {
        self.fields = self.fields.checked_sub(fields).ok_or(LIMIT)?;
        Ok(())
    }
}

fn volume(axes: &[Span]) -> Nat {
    axes.iter().copied().map(width).product()
}

fn intersection(a: &[Span], b: &[Span]) -> Option<Vec<Span>> {
    intersects(a, b).then(|| {
        a.iter()
            .zip(b)
            .map(|(x, y)| Span(x.0.max(y.0), x.1.min(y.1)))
            .collect()
    })
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Pair {
    now: Vec<Span>,
    then: Cell,
}
type Table = BTreeMap<Pair, Nat>;

impl Pair {
    // Restrict both boxes by exactly the same offsets. The cumulative
    // translation may exceed i64 even though both endpoints are legal.
    fn restrict(&self, axes: &[Span]) -> Result<Cell> {
        let mut cell = self.then.clone();
        for ((old, current), cut) in cell.axes.iter_mut().zip(&self.now).zip(axes) {
            let delta = i128::from(old.0) - i128::from(current.0);
            let map = |x| {
                i64::try_from(i128::from(x) + delta).map_err(|_| "invalid historical projection")
            };
            *old = Span(map(cut.0)?, map(cut.1)?);
        }
        Ok(cell)
    }
}

fn accumulate(
    table: &mut Table,
    now: Vec<Span>,
    then: Cell,
    weight: Nat,
    work: &mut Work,
) -> Result<()> {
    work.store(
        8 + 4 * now.len()
            + then.facts.len()
            + then.labels.len()
            + weight.bits().div_ceil(64) as usize,
    )?;
    *table.entry(Pair { now, then }).or_default() += weight;
    if table.len() > MAX_CELLS {
        return Err(LIMIT);
    }
    Ok(())
}

// Retain even scopes with a full single-epoch bit budget. A stochastic
// update can give one input many different lifetime transcripts.
fn candidate(policy: &str, program: &str, module: &[u8], proof: &[u8]) -> Result<Summary> {
    let mut builder = None;
    probability::inspect(policy, program, Some(module), proof, |g, row, rules, _| {
        let b = match &mut builder {
            Some(b) => b,
            None => builder.insert(Builder::new(policy, g, Some(rules), true)?),
        };
        b.leaf(g, row, None)
    })?;
    let mut result = builder.ok_or("empty domain")?.summary;
    result.compact();
    Ok(result)
}

/// Trusted in-memory session for a fixed subject, policy and Markov kernel.
/// Serialize calls and persist the accepted history before releasing results.
/// Only run the exact checked bytes, and only in the committed epoch.
#[must_use]
pub struct TemporalSession {
    template: Summary,
    kernel: Kernel,
    history: Vec<Table>,
    total: Nat,
    revision: u64,
}

impl TemporalSession {
    /// Verify the first machine certificate and the entire pinned transition
    /// model. The policy measure is the prior at epoch zero only.
    pub fn start(
        policy: &str,
        kernel: &[TransitionRow],
        program: &str,
        module: &[u8],
        proof: &[u8],
    ) -> Result<Self> {
        let mut template = candidate(policy, program, module, proof)?;
        let model = template.model.as_ref().ok_or("missing temporal measure")?;
        let mut work = Work::default();
        let mut initial = Table::new();
        let mut total = Nat::ZERO;
        for cell in &mut template.cells {
            let weight = model.density(cell)?;
            total += volume(&cell.axes) * &weight;
            accumulate(
                &mut initial,
                cell.axes.clone(),
                cell.clone(),
                weight,
                &mut work,
            )?;
            cell.labels.fill(0);
        }
        template.compact();
        let kernel = Kernel::validate(&template, kernel)?;
        Ok(Self {
            template,
            kernel,
            history: vec![initial],
            total,
            revision: 0,
        })
    }

    pub fn epoch(&self) -> usize {
        self.history.len() - 1
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    /// Total number of weighted symbolic rows across all epoch marginals.
    pub fn regions(&self) -> usize {
        self.history.iter().map(Table::len).sum()
    }

    fn check_revision(&self, expected: u64) -> Result<()> {
        if self.revision != expected {
            return Err("stale temporal revision");
        }
        Ok(())
    }

    /// Optional host-side test of an actual transition. This checks support
    /// only. It cannot establish that the host sampled the declared weights.
    pub fn permits_update(&self, before: &[i64], after: &[i64]) -> bool {
        before.len() == self.template.inputs
            && after.len() == before.len()
            && self.kernel.edges.iter().any(|edge| {
                edge.from.iter().enumerate().all(|(i, span)| {
                    (span.0..=span.1).contains(&before[i])
                        && before[i].checked_add(edge.by[i]) == Some(after[i])
                })
            })
    }

    /// Admit another independently certified program at the current epoch.
    /// Every past target is rechecked against the refined transcript.
    pub fn admit(
        &mut self,
        expected: u64,
        program: &str,
        module: &[u8],
        proof: &[u8],
    ) -> Result<()> {
        self.check_revision(expected)?;
        let next = candidate(&self.template.policy, program, module, proof)?;
        let mut work = Work::default();
        let mut history = Vec::new();
        for old in &self.history {
            let mut out = Table::new();
            let mut labels: Vec<_> = self
                .template
                .rules
                .iter()
                .map(|_| BTreeMap::new())
                .collect();
            for (pair, weight) in old {
                for cell in &next.cells {
                    work.pair()?;
                    let Some(cut) = intersection(&pair.now, &cell.axes) else {
                        continue;
                    };
                    let mut then = pair.restrict(&cut)?;
                    for (i, label) in then.labels.iter_mut().enumerate() {
                        *label = intern(&mut labels[i], (*label, cell.labels[i]));
                    }
                    accumulate(&mut out, cut, then, weight.clone(), &mut work)?;
                }
            }
            history.push(out);
        }
        self.commit(history, self.total.clone(), work)
    }

    /// Check a silent public tick before committing it. Even without a
    /// release, an earlier answer may already determine a new secret.
    pub fn advance(&mut self, expected: u64) -> Result<()> {
        self.check_revision(expected)?;
        if self.history.len() >= MAX_EPOCHS {
            return Err(LIMIT);
        }
        let mut work = Work::default();
        let mut history = Vec::new();
        let mut fresh = Table::new();
        for (i, old) in self.history.iter().enumerate() {
            let mut out = Table::new();
            for (pair, weight) in old {
                for edge in &self.kernel.edges {
                    work.pair()?;
                    let Some(cut) = intersection(&pair.now, &edge.from) else {
                        continue;
                    };
                    let image = shift(&cut, &edge.by, false)?;
                    let mass = weight * edge.weight;
                    if i == self.epoch() {
                        let current = Cell {
                            axes: image.clone(),
                            labels: pair.then.labels.clone(),
                            facts: self.template.cells[edge.destination].facts.clone(),
                        };
                        accumulate(&mut fresh, image.clone(), current, mass.clone(), &mut work)?;
                    }
                    accumulate(&mut out, image, pair.restrict(&cut)?, mass, &mut work)?;
                }
            }
            history.push(out);
        }
        history.push(fresh);
        self.commit(history, &self.total * self.kernel.scale, work)
    }

    fn commit(&mut self, history: Vec<Table>, total: Nat, mut work: Work) -> Result<()> {
        let model = self
            .template
            .model
            .as_ref()
            .ok_or("missing temporal measure")?;
        for table in &history {
            let mut observed = Nat::ZERO;
            let mut cells = Vec::with_capacity(table.len());
            let mut weights = Vec::with_capacity(table.len());
            for (pair, weight) in table {
                observed += volume(&pair.then.axes) * weight;
                cells.push(pair.then.clone());
                weights.push(weight.clone());
            }
            if observed != total {
                return Err("temporal probability mass changed");
            }
            self.template.check_classes(&cells)?;
            model.check_weighted(&cells, Some(&weights), &mut work.projections)?;
        }
        let revision = self.revision.checked_add(1).ok_or(LIMIT)?;
        self.history = history;
        self.total = total;
        self.revision = revision;
        Ok(())
    }
}
