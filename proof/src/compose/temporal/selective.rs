//! Select on an invariant of the protected prior. Every endpoint of one
//! obligation must travel together, including endpoints that passed.
//! See SELECTIVE.md for the containment argument.
use super::{
    compact, fields, mass, refine::LIFT, Cell, Nat, PlanBudget, Result, Table, TemporalSession,
    Window, Work,
};
use std::collections::{BTreeMap, BTreeSet};

const DIVERGED: &str = "selective replay diverged";

// Least supported historical point and its reduced probability. A collision
// merely selects extra work. Never use this key to deduplicate tables.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Prior(Vec<i64>, Nat, Nat);

fn prior(table: &Table, work: &mut Work) -> Result<Prior> {
    let mut point = None;
    let mut weight = Nat::ZERO;
    for (row, w) in table {
        work.pair()?;
        let lower = row.then.axes.iter().map(|s| s.0);
        match &point {
            None => {
                point = Some(lower.collect::<Vec<i64>>());
                weight = w.clone();
            }
            Some(x) => match lower.clone().cmp(x.iter().copied()) {
                std::cmp::Ordering::Less => {
                    point = Some(lower.collect());
                    weight = w.clone();
                }
                std::cmp::Ordering::Equal => weight += w,
                std::cmp::Ordering::Greater => {}
            },
        }
    }
    let point = point.ok_or(DIVERGED)?;
    let total = mass(table);
    let (mut gcd, mut r) = (total.clone(), weight.clone());
    while r != Nat::ZERO {
        (gcd, r) = (r.clone(), gcd % r);
    }
    if weight == Nat::ZERO || total == Nat::ZERO {
        return Err(DIVERGED);
    }
    work.account(
        0,
        point.len() + ((total.bits() + weight.bits()).div_ceil(64) as usize),
    )?;
    Ok(Prior(point, weight / &gcd, total / gcd))
}

// Remember the first failing projection in each group for quick rejection.
// A projection index is local to this session's fixed policy.
#[derive(Default)]
pub(super) struct Focus(BTreeMap<Prior, usize>);

impl Focus {
    pub(super) fn contains(&self, t: &Table, work: &mut Work) -> Result<bool> {
        Ok(self.0.contains_key(&prior(t, work)?))
    }
}

impl Window {
    pub(super) fn select(
        &self,
        s: &TemporalSession,
        next: &[Cell],
        budget: &mut PlanBudget,
        reused: &mut usize,
    ) -> Result<(Vec<Table>, bool, u64)> {
        let mut work = Work::default();
        let mut coarse = s.partition(&s.history, next, &mut work)?;
        let (current, past) = coarse.split_last().ok_or(DIVERGED)?;
        // The current law is exact. Replaying history cannot repair it.
        s.validate(std::slice::from_ref(current), &mut work)?;
        let mut focus = Focus::default();
        for t in past {
            if let Some(rule) = s.failed_rule(t, &mut work, None)? {
                focus.0.entry(prior(t, &mut work)?).or_insert(rule);
            }
        }
        if focus.0.is_empty() {
            budget.charge(work)?;
            return Ok((coarse, s.conservative, self.exact));
        }
        let expected = coarse.pop().ok_or(DIVERGED)?;
        let mut keep = Vec::new();
        for t in coarse {
            if !focus.contains(&t, &mut work)? {
                keep.push(t);
            }
        }
        // Include every selected checkpoint table, plus the designated
        // current table needed to generate new epochs inside the window.
        let (live, older) = self.base.split_last().ok_or(DIVERGED)?;
        let mut base = Vec::new();
        for t in older {
            if focus.contains(t, &mut work)? {
                base.push(t.clone());
            }
        }
        base.push(live.clone());
        budget.charge(work)?;

        // Earlier releases can have required a higher depth. Start at
        // least there, even if this failure belongs to another group.
        let mut depth = self.exact.max(1);
        loop {
            let mut conservative = self.conservative;
            let prefix = s.run_selected(
                base.clone(),
                self.ticks - depth,
                true,
                &mut conservative,
                budget,
                Some(&focus),
            )?;
            let mut state = s.run_selected(
                prefix,
                depth,
                false,
                &mut conservative,
                budget,
                Some(&focus),
            )?;
            for cells in &self.releases {
                state = s.release(&state, cells, budget)?;
            }
            if state.last() != s.history.last() {
                return Err(DIVERGED);
            }

            let mut work = Work::default();
            let mut trial = s.partition(&state, next, &mut work)?;
            let (live, past) = trial.split_last().ok_or(DIVERGED)?;
            if live != &expected {
                return Err(DIVERGED);
            }
            let mut blocked = false;
            // Compaction can coalesce a replayed table with the current
            // table. Count a matching current key towards coverage too.
            let mut seen = BTreeSet::new();
            if let Some((key, _)) = focus.0.get_key_value(&prior(live, &mut work)?) {
                seen.insert(key);
            }
            for t in past {
                let (key, &rule) = focus
                    .0
                    .get_key_value(&prior(t, &mut work)?)
                    .ok_or(DIVERGED)?;
                seen.insert(key);
                if s.failed_rule(t, &mut work, Some(rule))?.is_some() {
                    blocked = true;
                    break;
                }
            }
            budget.charge(work)?;
            if !blocked {
                if seen.len() != focus.0.len() {
                    return Err(DIVERGED);
                }
                // No local result authorizes a release. Reassemble the
                // complete candidate, enforce the combined storage cap and
                // check every scope, support rule and robust lift again.
                let live = trial.pop().ok_or(DIVERGED)?;
                trial.extend(keep.iter().cloned());
                trial.push(live);
                compact(&mut trial)?;
                let mut work = Work::default();
                for (pair, weight) in trial.iter().flat_map(|t| t.iter()) {
                    work.store(fields(&pair.now, &pair.then, weight))?;
                }
                let result = s.validate(&trial, &mut work);
                budget.charge(work)?;
                match result {
                    Ok(()) => {
                        *reused = keep.len();
                        return Ok((trial, conservative || !keep.is_empty(), depth));
                    }
                    Err(LIFT) => {}
                    Err(e) => return Err(e),
                }
            }
            if !conservative {
                return Err(LIFT);
            }
            if depth == self.ticks {
                return Err("adaptive lift bound inconclusive");
            }
            depth = (depth * 2).min(self.ticks);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Pair, Span};
    use super::*;

    fn make(rows: &[(i64, i64, i64, u32, u32)]) -> Table {
        rows.iter()
            .map(|&(lo, hi, now, label, weight)| {
                (
                    Pair {
                        then: Cell {
                            axes: vec![Span(lo, hi)],
                            labels: vec![label],
                            facts: vec![],
                        },
                        now: vec![Span(now, now + (hi - lo))],
                    },
                    Nat::from(weight),
                )
            })
            .collect()
    }

    #[test]
    fn selection_survives_box_cuts_label_splits_and_rescaling() {
        let mut work = Work::default();
        let wide = make(&[(-2, 1, 7, 0, 1)]);
        // Equal marginal on -2..1. Traversal by current position visits
        // -1 before -2. Two transcript labels divide the mass at -2.
        let split = make(&[(-1, 1, 0, 3, 5), (-2, -2, 9, 1, 2), (-2, -2, 10, 2, 3)]);
        let key = prior(&wide, &mut work).unwrap();
        assert!(key == prior(&split, &mut work).unwrap());
        assert_eq!(
            (key.0, key.1, key.2),
            (vec![-2], Nat::from(1u32), Nat::from(4u32))
        );
    }

    #[test]
    fn colliding_priors_select_together_without_deduplicating() {
        let a = make(&[(0, 0, 0, 0, 1), (1, 1, 1, 0, 1), (2, 2, 2, 0, 2)]);
        let b = make(&[(0, 0, 0, 0, 1), (1, 1, 1, 0, 2), (2, 2, 2, 0, 1)]);
        let c = make(&[(0, 0, 0, 0, 2), (1, 1, 1, 0, 1), (2, 2, 2, 0, 1)]);
        let mut work = Work::default();
        let mut f = Focus::default();
        f.0.insert(prior(&a, &mut work).unwrap(), 0);
        assert!(f.contains(&b, &mut work).unwrap());
        assert!(!f.contains(&c, &mut work).unwrap());
        let mut history = vec![a, b, c];
        compact(&mut history).unwrap();
        assert_eq!(history.len(), 3);
    }
}
