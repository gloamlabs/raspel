//! A pinned Markov kernel. Validate every input and branch once, then
//! keep the exact intersections with policy cells for subsequent steps.
use super::{intersection, volume, Result, Span, Summary, Work, LIMIT};
use crate::compose::intersects;
use num_bigint::BigUint as Nat;

/// Inclusive input box in policy declaration order. Booleans use 0 and 1.
/// All rows share a positive weight sum so propagation uses exact integers.
pub struct TransitionRow {
    pub from: Vec<(i64, i64)>,
    pub branches: Vec<WeightedShift>,
}

/// Given the current row, translate each axis by its signed offset.
/// Duplicate outcomes add their weights. Branch selection is private.
pub struct WeightedShift {
    pub by: Vec<i64>,
    pub weight: u32,
}

pub(super) struct Edge {
    pub from: Vec<Span>,
    pub by: Vec<i64>,
    pub weight: u32,
    pub destination: usize,
}

pub(super) struct Kernel {
    pub edges: Vec<Edge>,
    pub scale: u32,
}

pub(super) fn shift(axes: &[Span], by: &[i64], reverse: bool) -> Result<Vec<Span>> {
    let add = |v: i64, d: i64| {
        if reverse {
            v.checked_sub(d)
        } else {
            v.checked_add(d)
        }
        .ok_or("temporal translation overflow")
    };
    axes.iter()
        .zip(by)
        .map(|(&Span(lo, hi), &d)| Ok(Span(add(lo, d)?, add(hi, d)?)))
        .collect()
}

impl Kernel {
    pub fn validate(template: &Summary, rows: &[TransitionRow]) -> Result<Self> {
        if rows.is_empty() || rows.len() > 1024 {
            return Err("invalid transition row count");
        }
        let mut edges = vec![];
        let mut scale = None;
        let mut boxes: Vec<Vec<Span>> = vec![];
        let mut covered = Nat::ZERO;
        let mut work = Work::default();
        let mut branch_budget = 4096usize;
        for row in rows {
            if row.from.len() != template.inputs || row.from.iter().any(|(l, h)| l > h) {
                return Err("invalid transition box");
            }
            let axes: Vec<_> = row.from.iter().map(|&(l, h)| Span(l, h)).collect();
            if boxes.iter().any(|b| intersects(b, &axes)) {
                return Err("overlapping transition rows");
            }
            branch_budget = branch_budget.checked_sub(row.branches.len()).ok_or(LIMIT)?;
            let mut sum = 0u32;
            for branch in &row.branches {
                if branch.by.len() != template.inputs || branch.weight == 0 {
                    return Err("invalid transition branch");
                }
                sum = sum
                    .checked_add(branch.weight)
                    .ok_or("transition weight overflow")?;
            }
            if sum == 0 || scale.is_some_and(|s| s != sum) {
                return Err("inconsistent transition weights");
            }
            scale = Some(sum);
            let mut source_mass = Nat::ZERO;
            for source in &template.cells {
                work.pair()?;
                let Some(from) = intersection(&axes, &source.axes) else {
                    continue;
                };
                let size = volume(&from);
                source_mass += &size;
                for branch in &row.branches {
                    let image = shift(&from, &branch.by, false)?;
                    let mut valid = Nat::ZERO;
                    for (destination, target) in template.cells.iter().enumerate() {
                        work.pair()?;
                        let Some(to) = intersection(&image, &target.axes) else {
                            continue;
                        };
                        // The same template interns both baseline labels.
                        // A new 'knows' fact cannot quietly become public.
                        let mut index = 0;
                        for rule in &template.rules {
                            if source.facts[index] != target.facts[index] {
                                return Err("transition changes baseline knowledge");
                            }
                            index += 1 + rule
                                .targets
                                .iter()
                                .filter(|t| t.0 >= template.inputs)
                                .count();
                        }
                        valid += volume(&to);
                        work.store(2 * template.inputs + 2)?;
                        edges.push(Edge {
                            from: shift(&to, &branch.by, true)?,
                            by: branch.by.clone(),
                            weight: branch.weight,
                            destination,
                        });
                    }
                    if valid != size {
                        return Err("transition leaves legal domain");
                    }
                }
            }
            if source_mass != volume(&axes) {
                return Err("illegal transition source");
            }
            covered += source_mass;
            boxes.push(axes);
        }
        let domain: Nat = template.cells.iter().map(|c| volume(&c.axes)).sum();
        if covered != domain {
            return Err("incomplete transition kernel");
        }
        Ok(Self {
            edges,
            scale: scale.ok_or("empty transition kernel")?,
        })
    }
}
