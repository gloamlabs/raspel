//! One exact joint marginal per distinct obligation, plus a designated current table.
//! Each row pairs a historical box with its translated current image.
//! All points in a row have the same per-point weight and transcript.
mod envelope;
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
const MAX_WEIGHT_BITS: u64 = 4096;
const MAX_PROJECTIONS: usize = 1_000_000;
// Charge evaluated ticks (including a cycle tail) and release refinements.
// Share these limits across all records in a single portable proof.
pub(crate) struct PlanBudget {
    ticks: usize,
    work: usize,
}

impl Default for PlanBudget {
    fn default() -> Self {
        Self {
            ticks: 4096,
            work: 64_000_000,
        }
    }
}

impl PlanBudget {
    fn charge(&mut self, work: Work) -> Result<()> {
        let cost = (MAX_PAIRS - work.pairs)
            + (MAX_FIELDS - work.fields)
            + (MAX_PROJECTIONS - work.projections);
        self.work = self.work.checked_sub(cost).ok_or(LIMIT)?;
        Ok(())
    }
}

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
            projections: MAX_PROJECTIONS,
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

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Pair {
    now: Vec<Span>,
    then: Cell,
}
type Table = BTreeMap<Pair, Nat>;

fn mass(table: &Table) -> Nat {
    table
        .iter()
        .map(|(pair, w)| volume(&pair.then.axes) * w)
        .sum()
}

// Every comparison is invariant to a common positive scale *within* a
// marginal. Check the raw transport before dividing all weights by their GCD.
fn normalize(table: &mut Table, expected: Nat) -> Result<()> {
    if expected == Nat::ZERO || mass(table) != expected {
        return Err("temporal probability mass changed");
    }
    let mut divisor = Nat::ZERO;
    for w in table.values() {
        let mut rhs = w.clone();
        while rhs != Nat::ZERO {
            let remainder = divisor % &rhs;
            divisor = rhs;
            rhs = remainder;
        }
        if divisor.bits() == 1 {
            break;
        }
    }
    for w in table.values_mut() {
        if divisor.bits() > 1 {
            *w /= &divisor;
        }
        if w.bits() > MAX_WEIGHT_BITS {
            return Err(LIMIT);
        }
    }
    Ok(())
}

// A single representative suffices for identical future obligations.
// Never move the current table out of its distinguished final position.
fn compact(history: &mut Vec<Table>) -> Result<()> {
    let current = history.pop().ok_or("empty temporal history")?;
    history.retain(|table| table != &current);
    history.sort_unstable();
    history.dedup();
    history.push(current);
    Ok(())
}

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

fn fields(now: &[Span], then: &Cell, weight: &Nat) -> usize {
    8 + 4 * now.len() + then.facts.len() + then.labels.len() + weight.bits().div_ceil(64) as usize
}

fn accumulate(
    table: &mut Table,
    now: Vec<Span>,
    then: Cell,
    weight: Nat,
    work: &mut Work,
) -> Result<()> {
    work.store(fields(&now, &then, &weight))?;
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
    conservative: bool,
    epoch: u64,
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
        normalize(&mut initial, total)?;
        template.compact();
        let kernel = Kernel::validate(&template, kernel)?;
        Ok(Self {
            template,
            kernel,
            history: vec![initial],
            conservative: false,
            epoch: 0,
            revision: 0,
        })
    }

    /// True once a certified envelope was committed. Further checks may
    /// conservatively reject releases that would pass with the exact past.
    pub fn is_conservative(&self) -> bool {
        self.conservative
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    /// Distinct obligations retained, including the current epoch.
    pub fn obligations(&self) -> usize {
        self.history.len()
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
        self.admit_metered(expected, program, module, proof, &mut PlanBudget::default())
    }

    pub(crate) fn admit_metered(
        &mut self,
        expected: u64,
        program: &str,
        module: &[u8],
        proof: &[u8],
        budget: &mut PlanBudget,
    ) -> Result<()> {
        self.check_revision(expected)?;
        let revision = expected.checked_add(1).ok_or(LIMIT)?;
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
            normalize(&mut out, mass(old))?;
            history.push(out);
        }
        compact(&mut history)?;
        self.validate(&history, &mut work)?;
        budget.charge(work)?;
        self.revision = revision;
        self.history = history;
        Ok(())
    }

    /// Check a silent public tick before committing it. Even without a
    /// release, an earlier answer may already determine a new secret.
    pub fn advance(&mut self, expected: u64) -> Result<()> {
        self.advance_by(expected, 1)
    }

    /// Atomically check a nonempty run of silent ticks. Skip only cycles
    /// witnessed by structural equality of the entire normalized state.
    pub fn advance_by(&mut self, expected: u64, ticks: u64) -> Result<()> {
        self.advance_metered(expected, ticks, false, &mut PlanBudget::default())
    }

    /// Allow verified conservative compression of past obligations during
    /// this run. The current marginal is always propagated exactly.
    pub fn advance_compressed(&mut self, expected: u64, ticks: u64) -> Result<()> {
        self.advance_metered(expected, ticks, true, &mut PlanBudget::default())
    }

    pub(crate) fn advance_metered(
        &mut self,
        expected: u64,
        ticks: u64,
        compress: bool,
        budget: &mut PlanBudget,
    ) -> Result<()> {
        self.check_revision(expected)?;
        if ticks == 0 {
            return Err("empty temporal run");
        }
        let revision = expected.checked_add(ticks).ok_or(LIMIT)?;
        let epoch = self.epoch.checked_add(ticks).ok_or(LIMIT)?;
        let mut remaining = ticks;
        let mut conservative = self.conservative;
        let mut state = self.history.clone();
        // Brent's cycle detector needs one anchor regardless of elapsed time.
        // Each step to a repeated state has already passed all policy checks.
        let mut anchor = state.clone();
        let mut power = 1u64;
        let mut period = 0;
        while remaining > 0 {
            budget.ticks = budget.ticks.checked_sub(1).ok_or(LIMIT)?;
            state = self.tick(&state, budget, compress, &mut conservative)?;
            remaining -= 1;
            period += 1;
            if state == anchor {
                remaining %= period;
            } else if period == power {
                anchor.clone_from(&state);
                power = power.saturating_mul(2);
                period = 0;
            }
        }
        self.history = state;
        self.conservative = conservative;
        self.epoch = epoch;
        self.revision = revision;
        Ok(())
    }

    fn tick(
        &self,
        previous: &[Table],
        budget: &mut PlanBudget,
        compress: bool,
        conservative: &mut bool,
    ) -> Result<Vec<Table>> {
        let mut work = Work::default();
        let mut history = Vec::new();
        let mut fresh = Table::new();
        for (i, old) in previous.iter().enumerate() {
            let mut out = Table::new();
            for (pair, weight) in old {
                for edge in &self.kernel.edges {
                    work.pair()?;
                    let Some(cut) = intersection(&pair.now, &edge.from) else {
                        continue;
                    };
                    let image = shift(&cut, &edge.by, false)?;
                    let mass = weight * edge.weight;
                    if i + 1 == previous.len() {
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
            let expected = mass(old) * self.kernel.scale;
            if i + 1 == previous.len() {
                normalize(&mut fresh, expected.clone())?;
            }
            normalize(&mut out, expected)?;
            // Only historical tables can be replaced. The current table
            // generates the next exact prior and is always retained.
            if compress && i + 1 < previous.len() {
                if let Some(endpoint) = envelope::certify(old, &out, &mut work)? {
                    *conservative = true;
                    history.push(old.clone());
                    history.push(endpoint);
                    continue;
                }
            }
            history.push(out);
        }
        history.push(fresh);
        compact(&mut history)?;
        self.validate(&history, &mut work)?;
        budget.charge(work)?;
        Ok(history)
    }

    fn validate(&self, history: &[Table], work: &mut Work) -> Result<()> {
        let model = self
            .template
            .model
            .as_ref()
            .ok_or("missing temporal measure")?;
        for table in history {
            let mut cells = Vec::with_capacity(table.len());
            let mut weights = Vec::with_capacity(table.len());
            for (pair, weight) in table {
                cells.push(pair.then.clone());
                weights.push(weight.clone());
            }
            self.template.check_classes(&cells)?;
            model.check_weighted(&cells, Some(&weights), &mut work.projections)?;
        }
        Ok(())
    }
}
