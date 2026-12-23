//! Integer prefix potentials. Entry (i,j) bounds P[j] - P[i] from above.
//! Every family member occupies consecutive positions in the chosen order.
use std::collections::BTreeSet;

pub(super) type Edge = (usize, usize);
pub(super) type Range = (i128, i128);
pub(super) const INF: i128 = 1 << 110;

// Stable partition from inner to outer. An outer set can move a smaller
// block, but cannot split it. Explicitly verify every resulting interval.
pub(super) fn layout(n: usize, sets: &BTreeSet<u64>) -> Option<Vec<usize>> {
    if sets.len() > 2 * n - 1 {
        return None;
    }
    let mut order: Vec<_> = (0..n).collect();
    let mut sorted: Vec<_> = sets.iter().copied().collect();
    sorted.sort_by_key(|s| s.count_ones());
    for (i, &s) in sorted.iter().enumerate() {
        if sorted[..i].iter().any(|&t| t & s != 0 && t & s != t) {
            return None;
        }
        order.sort_by_key(|&j| (s >> j) & 1);
    }
    let mut positions = vec![0; n];
    for (i, j) in order.into_iter().enumerate() {
        positions[j] = i;
    }
    Some(positions)
}

pub(super) fn edge(mut mask: u64, positions: &[usize]) -> Option<Edge> {
    let count = mask.count_ones() as usize;
    let (mut i, mut j) = (positions.len(), 0);
    while mask != 0 {
        let p = positions[mask.trailing_zeros() as usize];
        i = i.min(p);
        j = j.max(p + 1);
        mask &= mask - 1;
    }
    (count > 0 && i + count == j).then_some((i, j))
}

#[derive(Clone)]
pub(super) struct Bounds {
    n: usize,
    matrix: Vec<i128>,
}

impl Bounds {
    pub(super) fn new(inputs: usize) -> Self {
        let n = inputs + 1;
        let mut matrix = vec![INF; n * n];
        for i in 0..n {
            matrix[i * n + i] = 0;
        }
        Self { n, matrix }
    }

    // Only normalized constraints with magnitude below 2^86 reach here.
    // With at most 65 vertices a finite shortest simple path fits in i128.
    pub(super) fn require(&mut self, (i, j): Edge, (lo, hi): Range) {
        self.matrix[i * self.n + j] = self.matrix[i * self.n + j].min(hi);
        self.matrix[j * self.n + i] = self.matrix[j * self.n + i].min(-lo);
    }

    pub(super) fn close(&mut self) -> bool {
        let n = self.n;
        let m = &mut self.matrix;
        for k in 0..n {
            for i in 0..n {
                if m[i * n + k] == INF {
                    continue;
                }
                for j in 0..n {
                    if m[k * n + j] == INF {
                        continue;
                    }
                    let via = m[i * n + k] + m[k * n + j];
                    if i == j && via < 0 {
                        return false;
                    }
                    m[i * n + j] = m[i * n + j].min(via);
                }
            }
        }
        true
    }

    pub(super) fn range(&self, (i, j): Edge) -> Range {
        (-self.matrix[j * self.n + i], self.matrix[i * self.n + j])
    }

    // A shortest path either avoids the new edge or uses it once. Its
    // incoming column and outgoing row cannot improve in a feasible graph.
    fn tighten(&mut self, a: usize, b: usize, limit: i128) -> Option<()> {
        let n = self.n;
        let m = &mut self.matrix;
        if m[a * n + b] <= limit {
            return Some(());
        }
        if m[b * n + a] + limit < 0 {
            return None;
        }
        for i in 0..n {
            let via = m[i * n + a] + limit;
            for j in 0..n {
                m[i * n + j] = m[i * n + j].min(via + m[b * n + j]);
            }
        }
        Some(())
    }

    pub(super) fn restrict(&self, (i, j): Edge, (lo, hi): Range, work: &mut usize) -> Option<Self> {
        *work = work.checked_sub(3 * self.matrix.len())?;
        let mut child = self.clone();
        child.tighten(i, j, hi)?;
        child.tighten(j, i, -lo)?;
        Some(child)
    }
}
