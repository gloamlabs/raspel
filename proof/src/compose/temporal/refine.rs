//! Bounded, verifier-owned suffix replay. Discarding replay metadata never
//! discards an obligation from the active state. See REFINEMENT.md.
use super::{Cell, PlanBudget, Result, Table, TemporalSession, MAX_FIELDS};

const HORIZON: u64 = 64;
pub(super) const LIFT: &str = "lift limit exceeded";

pub(super) struct Window {
    pub(super) base: Vec<Table>,
    pub(super) conservative: bool,
    pub(super) ticks: u64,
    pub(super) exact: u64,
    pub(super) releases: Vec<Box<[Cell]>>,
    space: usize,
    pub(super) selective: bool,
}

impl Window {
    fn new(base: Vec<Table>, conservative: bool, ticks: u64) -> Self {
        Self {
            base,
            conservative,
            ticks,
            exact: 0,
            releases: Vec::new(),
            space: MAX_FIELDS,
            selective: false,
        }
    }

    // Keep verified partitions only. The entire replay window becomes
    // unavailable if we cannot record an intervening release in full.
    pub(super) fn record(&mut self, cells: Vec<Cell>) -> bool {
        let cost = cells
            .iter()
            .map(|c| 8 + c.axes.len() * 2 + c.labels.len() + c.facts.len())
            .sum::<usize>();
        let Some(space) = self.space.checked_sub(cost) else {
            return false;
        };
        self.space = space;
        self.releases.push(cells.into_boxed_slice());
        true
    }

    // A long run uses cycle detection for its prefix, then pins a checkpoint
    // at most HORIZON ticks behind the proposed frontier. Short consecutive
    // runs slide that checkpoint without re-running the distant prefix.
    pub(super) fn advance(
        s: &TemporalSession,
        ticks: u64,
        conservative: &mut bool,
        budget: &mut PlanBudget,
        selective: bool,
    ) -> Result<(Vec<Table>, Self)> {
        let (state, mut window) = if ticks >= HORIZON {
            let base = s.run(
                s.history.clone(),
                ticks - HORIZON,
                true,
                conservative,
                budget,
            )?;
            let prior = *conservative;
            let state = s.run(base.clone(), HORIZON, true, conservative, budget)?;
            // The suffix may be the first place compression happens. Preserve
            // the checkpoint's precision separately from the final precision.
            (state, Self::new(base, prior, HORIZON))
        } else {
            let window = if let Some(old) = s
                .window
                .as_ref()
                .filter(|w| w.selective == selective && w.releases.is_empty())
            {
                let total = old.ticks + ticks;
                let mut prior = old.conservative;
                let base = s.run(
                    old.base.clone(),
                    total.saturating_sub(HORIZON),
                    true,
                    &mut prior,
                    budget,
                )?;
                Self::new(base, prior, total.min(HORIZON))
            } else {
                Self::new(s.history.clone(), s.conservative, ticks)
            };
            let state = s.run(s.history.clone(), ticks, true, conservative, budget)?;
            (state, window)
        };
        window.selective = selective;
        Ok((state, window))
    }

    // Start each attempt from the very same verified base. Only the number
    // of final ticks without new widening changes. A failed attempt never
    // mutates the live session or resets the shared plan budget.
    pub(super) fn retry(
        &self,
        s: &TemporalSession,
        next: &[Cell],
        budget: &mut PlanBudget,
    ) -> Result<(Vec<Table>, bool, u64)> {
        let mut depth = self.exact;
        while depth < self.ticks {
            depth = (2 * depth).max(1).min(self.ticks);
            let mut conservative = self.conservative;
            let prefix = s.run(
                self.base.clone(),
                self.ticks - depth,
                true,
                &mut conservative,
                budget,
            )?;
            let mut state = s.run(prefix, depth, false, &mut conservative, budget)?;
            for cells in &self.releases {
                state = s.release(&state, cells, budget)?;
            }
            // The current marginal includes the transcript. It is exact
            // under both transports and must survive every replay unchanged.
            if state.last() != s.history.last() {
                return Err("adaptive replay diverged");
            }
            match s.release(&state, next, budget) {
                Ok(out) => return Ok((out, conservative, depth)),
                Err(LIFT) if conservative => continue,
                Err(error) => return Err(error),
            }
        }
        Err("adaptive lift bound inconclusive")
    }
}
