//! One exact joint marginal per distinct obligation, plus a designated current table.
//! Each row pairs a historical box with its translated current image.
//! All points in a row have the same per-point weight and transcript.
mod envelope;
mod kernel;
mod refine;
mod selective;
use super::{
    intern, intersects, Builder, Cell, Result, Span, Summary, MAX_CELLS, MAX_FIELDS, MAX_PAIRS,
};
use crate::probability::{self, width};
use kernel::{shift, Kernel};
pub use kernel::{TransitionRow, WeightedShift};
use num_bigint::BigUint as Nat;
use refine::Window;
use std::collections::{btree_map::Entry, BTreeMap};

const LIMIT: &str = "temporal probability limit";

#[derive(Clone, Copy)]
pub(crate) enum Precision {
    Exact,
    Compressed,
    Adaptive,
    Selective,
}

const MAX_WORK: usize = 64_000_000;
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
            work: MAX_WORK,
        }
    }
}

impl PlanBudget {
    fn charge(&mut self, work: Work) -> Result<()> {
        let cost = (MAX_PAIRS - work.pairs) + work.generated + (MAX_PROJECTIONS - work.projections);
        self.work = self.work.checked_sub(cost).ok_or(LIMIT)?;
        Ok(())
    }
}

struct Work {
    pairs: usize,
    fields: usize,
    generated: usize,
    projections: usize,
}
impl Default for Work {
    fn default() -> Self {
        Self {
            pairs: MAX_PAIRS,
            fields: MAX_FIELDS,
            generated: 0,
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
        self.account(fields, fields)
    }

    fn account(&mut self, stored: usize, generated: usize) -> Result<()> {
        self.fields = self.fields.checked_sub(stored).ok_or(LIMIT)?;
        self.generated = self.generated.checked_add(generated).ok_or(LIMIT)?;
        if self.generated > MAX_WORK {
            return Err(LIMIT);
        }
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
    let cost = fields(&now, &then, &weight);
    match table.entry(Pair { now, then }) {
        Entry::Vacant(row) => {
            work.store(cost)?;
            row.insert(weight);
        }
        Entry::Occupied(mut row) => {
            // Only new limbs consume additional table space. Every generated
            // contribution still counts in full against the work budget.
            let before = row.get().bits().div_ceil(64);
            *row.get_mut() += weight;
            let after = row.get().bits().div_ceil(64);
            work.account((after - before) as usize, cost)?;
        }
    }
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
    window: Option<Window>,
    epoch: u64,
    revision: u64,
    last_work: usize,
    reused: usize,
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
            window: None,
            epoch: 0,
            revision: 0,
            last_work: 0,
            reused: 0,
        })
    }

    /// True while the active proof relies on compression. Further checks may
    /// conservatively reject releases that would pass with the exact past.
    pub fn is_conservative(&self) -> bool {
        self.conservative
    }

    /// Metered temporal work of the last successful admission, excluding
    /// the independent machine certificate. Zero before the first admit.
    pub fn last_admission_work(&self) -> usize {
        self.last_work
    }

    /// Historical candidate tables carried through the last successful
    /// admission without replay. Zero if the admission needed no selection.
    pub fn reused_obligations(&self) -> usize {
        self.reused
    }

    /// Ticks replayed without new widening in the most recently refined group.
    /// A zero value means no successful refinement is retained.
    pub fn refined_ticks(&self) -> u64 {
        self.window.as_ref().map_or(0, |w| w.exact)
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
    /// Active weighted rows, excluding optional replay storage.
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
        let before = budget.work;
        let mut reused = 0;
        let (history, conservative, depth) = if let Some(window) = self
            .window
            .as_ref()
            .filter(|w| w.selective && self.conservative)
        {
            window.select(self, &next.cells, budget, &mut reused)?
        } else {
            match self.release(&self.history, &next.cells, budget) {
                Ok(history) => (history, self.conservative, self.refined_ticks()),
                Err(refine::LIFT) if self.conservative => {
                    let Some(window) = self.window.as_ref() else {
                        return Err(refine::LIFT);
                    };
                    window.retry(self, &next.cells, budget)?
                }
                Err(error) => return Err(error),
            }
        };
        self.last_work = before - budget.work;
        self.reused = reused;
        if let Some(window) = &mut self.window {
            window.exact = depth;
            if !window.record(next.cells) {
                self.window = None;
            }
        }
        self.conservative = conservative;
        self.history = history;
        self.revision = revision;
        Ok(())
    }

    fn release(
        &self,
        previous: &[Table],
        cells: &[Cell],
        budget: &mut PlanBudget,
    ) -> Result<Vec<Table>> {
        let mut work = Work::default();
        let history = self.partition(previous, cells, &mut work)?;
        let verdict = self.validate(&history, &mut work);
        // A failed lift check can trigger a retry. Charge its work too.
        budget.charge(work)?;
        verdict?;
        Ok(history)
    }

    // Produce candidate tables only. No caller may commit before validation.
    fn partition(&self, previous: &[Table], cells: &[Cell], work: &mut Work) -> Result<Vec<Table>> {
        let mut history = Vec::new();
        for old in previous {
            let mut out = Table::new();
            let mut labels: Vec<_> = self
                .template
                .rules
                .iter()
                .map(|_| BTreeMap::new())
                .collect();
            for (pair, weight) in old {
                for cell in cells {
                    work.pair()?;
                    let Some(cut) = intersection(&pair.now, &cell.axes) else {
                        continue;
                    };
                    let mut then = pair.restrict(&cut)?;
                    for (i, label) in then.labels.iter_mut().enumerate() {
                        *label = intern(&mut labels[i], (*label, cell.labels[i]));
                    }
                    accumulate(&mut out, cut, then, weight.clone(), work)?;
                }
            }
            normalize(&mut out, mass(old))?;
            history.push(out);
        }
        compact(&mut history)?;
        Ok(history)
    }

    /// Check a silent public tick before committing it. Even without a
    /// release, an earlier answer may already determine a new secret.
    pub fn advance(&mut self, expected: u64) -> Result<()> {
        self.advance_by(expected, 1)
    }

    /// Atomically check a nonempty run of silent ticks. Skip only cycles
    /// witnessed by structural equality of the entire normalized state.
    pub fn advance_by(&mut self, expected: u64, ticks: u64) -> Result<()> {
        self.advance_metered(
            expected,
            ticks,
            Precision::Exact,
            &mut PlanBudget::default(),
        )
    }

    /// Allow verified conservative compression of past obligations during
    /// this run. The current marginal is always propagated exactly.
    pub fn advance_compressed(&mut self, expected: u64, ticks: u64) -> Result<()> {
        self.advance_metered(
            expected,
            ticks,
            Precision::Compressed,
            &mut PlanBudget::default(),
        )
    }

    /// Opt in to bounded refinement on a subsequent lift refusal.
    pub fn advance_adaptive(&mut self, expected: u64, ticks: u64) -> Result<()> {
        self.advance_metered(
            expected,
            ticks,
            Precision::Adaptive,
            &mut PlanBudget::default(),
        )
    }

    /// Replay only groups implicated by a later conservative lift failure.
    pub fn advance_selective(&mut self, expected: u64, ticks: u64) -> Result<()> {
        self.advance_metered(
            expected,
            ticks,
            Precision::Selective,
            &mut PlanBudget::default(),
        )
    }

    pub(crate) fn advance_metered(
        &mut self,
        expected: u64,
        ticks: u64,
        precision: Precision,
        budget: &mut PlanBudget,
    ) -> Result<()> {
        self.check_revision(expected)?;
        if ticks == 0 {
            return Err("empty temporal run");
        }
        let revision = expected.checked_add(ticks).ok_or(LIMIT)?;
        let epoch = self.epoch.checked_add(ticks).ok_or(LIMIT)?;
        let mut conservative = self.conservative;
        let (history, window) = match precision {
            Precision::Adaptive | Precision::Selective => {
                let (state, replay) = Window::advance(
                    self,
                    ticks,
                    &mut conservative,
                    budget,
                    matches!(precision, Precision::Selective),
                )?;
                (state, Some(replay))
            }
            _ => (
                self.run(
                    self.history.clone(),
                    ticks,
                    matches!(precision, Precision::Compressed),
                    &mut conservative,
                    budget,
                )?,
                None,
            ),
        };
        self.history = history;
        self.window = window;
        self.conservative = conservative;
        self.epoch = epoch;
        self.revision = revision;
        Ok(())
    }

    fn run(
        &self,
        state: Vec<Table>,
        remaining: u64,
        compress: bool,
        conservative: &mut bool,
        budget: &mut PlanBudget,
    ) -> Result<Vec<Table>> {
        self.run_selected(state, remaining, compress, conservative, budget, None)
    }

    fn run_selected(
        &self,
        mut state: Vec<Table>,
        mut remaining: u64,
        compress: bool,
        conservative: &mut bool,
        budget: &mut PlanBudget,
        focus: Option<&selective::Focus>,
    ) -> Result<Vec<Table>> {
        if remaining == 0 {
            return Ok(state);
        }
        // Brent's cycle detector needs one anchor regardless of elapsed time.
        // Each step to a repeated state has already passed all policy checks.
        let mut anchor = state.clone();
        let mut power = 1u64;
        let mut period = 0;
        while remaining > 0 {
            budget.ticks = budget.ticks.checked_sub(1).ok_or(LIMIT)?;
            state = self.tick(&state, budget, compress, conservative, focus)?;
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
        Ok(state)
    }

    fn tick(
        &self,
        previous: &[Table],
        budget: &mut PlanBudget,
        compress: bool,
        conservative: &mut bool,
        focus: Option<&selective::Focus>,
    ) -> Result<Vec<Table>> {
        let mut work = Work::default();
        let mut history = Vec::new();
        let mut fresh = Table::new();
        for (i, old) in previous.iter().enumerate() {
            // Always generate the next current law. Its predecessor only
            // joins the replay as history if its protected prior is selected.
            let retain = match focus {
                Some(f) if i + 1 == previous.len() => f.contains(old, &mut work)?,
                _ => true,
            };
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
                    if retain {
                        accumulate(&mut out, image, pair.restrict(&cut)?, mass, &mut work)?;
                    }
                }
            }
            let expected = mass(old) * self.kernel.scale;
            if i + 1 == previous.len() {
                normalize(&mut fresh, expected.clone())?;
            }
            if !retain {
                continue;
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
        for table in history {
            if self.failed_rule(table, work, None)?.is_some() {
                return Err(refine::LIFT);
            }
        }
        Ok(())
    }

    fn failed_rule(
        &self,
        table: &Table,
        work: &mut Work,
        only: Option<usize>,
    ) -> Result<Option<usize>> {
        let model = self
            .template
            .model
            .as_ref()
            .ok_or("missing temporal measure")?;
        let mut cells = Vec::with_capacity(table.len());
        let mut weights = Vec::with_capacity(table.len());
        for (pair, weight) in table {
            cells.push(pair.then.clone());
            weights.push(weight.clone());
        }
        self.template.check_classes(&cells)?;
        model.check_weighted(&cells, Some(&weights), &mut work.projections, only)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_rows_charge_every_contribution_and_only_retained_limbs() {
        let mut work = Work::default();
        let mut table = Table::new();
        let cell = Cell {
            axes: vec![Span(0, 0)],
            labels: vec![0],
            facts: vec![0],
        };
        let cost = fields(&cell.axes, &cell, &Nat::from(1u32));
        for w in [u64::MAX, 1, 1] {
            accumulate(
                &mut table,
                cell.axes.clone(),
                cell.clone(),
                Nat::from(w),
                &mut work,
            )
            .unwrap();
        }
        assert_eq!(table.len(), 1);
        assert_eq!(work.generated, 3 * cost);
        assert_eq!(MAX_FIELDS - work.fields, cost + 1);
        let mut budget = PlanBudget {
            ticks: 1,
            work: 3 * cost - 1,
        };
        assert_eq!(budget.charge(work), Err(LIMIT));
    }
}
