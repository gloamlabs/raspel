//! Find a consecutive-ones ordering or a bounded input whose removal
//! makes one possible. The witness is always rechecked before use.
use super::bounds::{edge, layout, Edge, Range, INF};
use std::collections::BTreeSet;

pub(super) struct Plan {
    positions: Vec<usize>,
    pub pivot: u64,
    pub domain: Range,
    pub label: &'static str,
}

impl Plan {
    pub fn edge(&self, mask: u64) -> Option<Edge> {
        // The pivot's own slot stays in the matrix fixed at zero, so a
        // predicate on just that input still has an ordinary edge.
        edge(
            if mask == self.pivot {
                mask
            } else {
                mask & !self.pivot
            },
            &self.positions,
        )
    }

    pub fn find(
        n: usize,
        family: &BTreeSet<u64>,
        constraints: &[(u64, Range)],
        overlap: bool,
    ) -> Option<Self> {
        if let Some(positions) = layout(n, family) {
            return Some(Self {
                positions,
                pivot: 0,
                domain: (0, 0),
                label: "nested sums",
            });
        }
        if !overlap || family.len() > n * (n + 1) {
            return None;
        }
        let mut budget = 4_000_000usize;
        if let Some(positions) = ordering(n, family, 0, &mut budget) {
            return Some(Self {
                positions,
                pivot: 0,
                domain: (0, 0),
                label: "overlapping sums",
            });
        }
        let mut bounds = vec![(-INF, INF); n];
        for &(mask, (lo, hi)) in constraints {
            if mask.is_power_of_two() {
                let b = &mut bounds[mask.trailing_zeros() as usize];
                b.0 = b.0.max(lo);
                b.1 = b.1.min(hi);
            }
        }
        // Slice only certified, small input domains. No private input
        // selects a slice and the value never becomes part of a view.
        let active = family
            .iter()
            .filter(|m| !m.is_power_of_two())
            .fold(0u64, |a, m| a | m);
        let mut candidates: Vec<_> = bounds
            .into_iter()
            .enumerate()
            .filter(|(i, (lo, hi))| {
                (active >> i) & 1 != 0
                    && *lo >= i128::from(i64::MIN)
                    && *hi <= i128::from(i64::MAX)
                    && *lo <= *hi
                    && hi - lo < 256
            })
            .collect();
        candidates.sort_by_key(|(_, (l, h))| h - l);
        for (i, domain) in candidates {
            let pivot = 1u64 << i;
            if let Some(positions) = ordering(n, family, pivot, &mut budget) {
                return Some(Self {
                    positions,
                    pivot,
                    domain,
                    label: "overlapping sums (sliced)",
                });
            }
        }
        None
    }
}

fn ordering(
    n: usize,
    family: &BTreeSet<u64>,
    pivot: u64,
    budget: &mut usize,
) -> Option<Vec<usize>> {
    *budget = budget.checked_sub(family.len())?;
    let rows: BTreeSet<_> = family
        .iter()
        .map(|m| m & !pivot)
        .filter(|&m| m != 0)
        .collect();
    let width = n - usize::from(pivot != 0);
    if rows.len() > width * (width + 1) / 2 {
        return None;
    }
    let rows: Vec<_> = rows.into_iter().filter(|m| !m.is_power_of_two()).collect();
    // Singleton-only columns impose no ordering constraint. Leaving them
    // in the search could spend the entire budget permuting unrelated
    // fields before reaching a small cycle.
    let active = rows.iter().fold(0u64, |a, m| a | m);
    let mut order = Vec::with_capacity(n);
    let mut failed = BTreeSet::new();
    let mut work = (*budget).min(500_000);
    let start = work;
    let found = extend(active, &rows, &mut order, &mut failed, &mut work);
    *budget -= start - work;
    if !found? {
        return None;
    }
    order.extend((0..n).filter(|i| (active >> i) & 1 == 0));
    let mut positions = vec![0; n];
    for (i, v) in order.into_iter().enumerate() {
        positions[v] = i;
    }
    for row in rows {
        edge(row, &positions)?;
    }
    Some(positions)
}

// In a valid prefix every partially placed row is open. The next column
// must belong to all open rows. Thus the remaining set fully determines
// possible continuations. Exhaustion yields no certificate.
fn extend(
    left: u64,
    rows: &[u64],
    order: &mut Vec<usize>,
    failed: &mut BTreeSet<u64>,
    work: &mut usize,
) -> Option<bool> {
    if left == 0 {
        return Some(true);
    }
    *work = work.checked_sub(rows.len() + 1)?;
    if failed.contains(&left) {
        return Some(false);
    }
    let mut options = left;
    for &row in rows {
        let rest = row & left;
        if rest != 0 && rest != row {
            options &= rest;
        }
    }
    // Endpoints typically start fewer new rows than interior columns.
    let mut choices = Vec::new();
    while options != 0 {
        *work = work.checked_sub(rows.len() + 1)?;
        let bit = options & options.wrapping_neg();
        options &= options - 1;
        choices.push((rows.iter().filter(|&&s| s & bit != 0).count(), bit));
    }
    choices.sort_unstable();
    for (_, bit) in choices {
        order.push(bit.trailing_zeros() as usize);
        if extend(left ^ bit, rows, order, failed, work)? {
            return Some(true);
        }
        order.pop();
    }
    failed.insert(left);
    Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_four_column_families_match_permutation_oracle() {
        let groups: Vec<_> = (1u64..16).filter(|m| !m.is_power_of_two()).collect();
        let mut layouts = Vec::new();
        for x in 0..256usize {
            let positions: Vec<_> = (0..4).map(|i| (x >> (2 * i)) & 3).collect();
            if positions.iter().copied().collect::<BTreeSet<_>>().len() == 4 {
                layouts.push(positions);
            }
        }
        assert_eq!(layouts.len(), 24);
        for subset in 0..1usize << groups.len() {
            let rows: BTreeSet<_> = groups
                .iter()
                .enumerate()
                .filter_map(|(i, &m)| (subset >> i & 1 == 1).then_some(m))
                .collect();
            let exists = layouts.iter().any(|order| {
                rows.iter().all(|&mask| {
                    let span: Vec<_> = order.iter().map(|i| mask >> i & 1).collect();
                    let i = span.iter().position(|&x| x == 1).unwrap();
                    span[i..].iter().take_while(|&&x| x == 1).count() == mask.count_ones() as usize
                })
            });
            let mut budget = 4_000_000;
            assert_eq!(
                ordering(4, &rows, 0, &mut budget).is_some(),
                exists,
                "{rows:?}"
            );
        }
    }
}
