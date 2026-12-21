//! Exact keys for equality of a complete tuple. These are solver terms
//! only. They must never replace the values in a delivered transcript.
use super::{and, reg, Program, Ty, Values};
use std::fmt::Write;

enum Column {
    Register(usize),
    Band {
        source: usize,
        low: i128,
        high: i128,
        step: i128,
    },
}

impl Column {
    fn root(&self) -> &usize {
        match self {
            Self::Register(r) | Self::Band { source: r, .. } => r,
        }
    }

    fn term(&self, world: usize) -> String {
        let x = reg(world, *self.root());
        match self {
            Self::Register(_) => x,
            Self::Band {
                low, high, step, ..
            } => {
                // Clamp to [first - 1, last]. For unit spacing this is
                // already one label per band. Otherwise ceil((v-low)/step)
                // counts the passed cuts. Both arguments to div are
                // nonnegative SMT integers and the divisor is positive.
                let v = format!("(ite (< {x} {low}) {low} (ite (> {x} {high}) {high} {x}))");
                if *step == 1 {
                    v
                } else {
                    let pad = step - 1;
                    format!("(div (+ (- {v} {low}) {pad}) {step})")
                }
            }
        }
    }
}

pub(super) struct Tuple(Vec<Column>);

impl Tuple {
    pub(super) fn raw(columns: &[usize]) -> Self {
        Self(columns.iter().copied().map(Column::Register).collect())
    }

    fn new(program: &Program, values: &Values, columns: Vec<usize>) -> Self {
        let mut key = Vec::new();
        let mut cuts = Vec::new();
        for r in columns {
            if let Some((source, k)) = values.cut(program, r) {
                cuts.push((source, k, r));
            } else {
                key.push(Column::Register(r));
            }
        }
        cuts.sort_unstable();
        // Complements and reversed comparisons at one cut induce the
        // same equality. Only combine distinct cuts at verified spacing.
        cuts.dedup_by_key(|&mut (source, k, _)| (source, k));
        let start = key.len();
        let mut divisions = 0;
        for mut group in cuts.chunk_by(|a, b| a.0 == b.0) {
            while let Some(&(source, first, r)) = group.first() {
                let step = group.get(1).map_or(1, |next| next.1 - first);
                let count = 1 + group
                    .windows(2)
                    .take_while(|pair| pair[1].1 - pair[0].1 == step)
                    .count();
                if count == 1 || (step > 1 && count == 2) {
                    // Keep isolated cuts and let the next cut start a run.
                    key.push(Column::Register(r));
                    group = &group[1..];
                } else {
                    if step > 1 {
                        divisions += 1;
                    }
                    key.push(Column::Band {
                        source,
                        low: first - 1,
                        high: group[count - 1].1,
                        step,
                    });
                    group = &group[count..];
                }
            }
        }
        // Many divisions can make quantified preservation much harder.
        // Retain the division-free encoding for fragmented tuples.
        if divisions > 2 {
            key.truncate(start);
            for run in cuts.chunk_by(|(x, a, _), (y, b, _)| x == y && *b == a + 1) {
                let (source, first, r) = run[0];
                key.push(if run.len() == 1 {
                    Column::Register(r)
                } else {
                    Column::Band {
                        source,
                        low: first - 1,
                        high: run[run.len() - 1].1,
                        step: 1,
                    }
                });
            }
        }
        Self(key)
    }

    pub(super) fn roots(&self) -> impl Iterator<Item = &usize> {
        self.0.iter().map(Column::root)
    }

    pub(super) fn equal(&self, a: usize, b: usize) -> String {
        and(self
            .0
            .iter()
            .map(|c| format!("(= {} {})", c.term(a), c.term(b)))
            .collect())
    }

    // Any strict total order on the keys suffices to break permutation
    // symmetry between copies. Equal columns defer to the next column.
    pub(super) fn ordered(&self, program: &Program, a: usize, b: usize) -> String {
        let mut expr = String::new();
        for col in &self.0 {
            write!(expr, "(ite (= {} {}) ", col.term(a), col.term(b)).unwrap();
        }
        expr.push_str("false");
        for col in self.0.iter().rev() {
            let (left, right) = (col.term(a), col.term(b));
            match program.code[*col.root()].ty {
                Ty::Bool => write!(expr, " (and (not {left}) {right}))"),
                Ty::Int | Ty::Text => write!(expr, " (< {left} {right}))"),
            }
            .unwrap();
        }
        expr
    }
}

impl Values {
    pub(super) fn tuples(
        &self,
        program: &Program,
        base: &[usize],
        trace: &[usize],
    ) -> (Tuple, Tuple) {
        let (base, trace) = self.projection(program, base, trace);
        (
            Tuple::new(program, self, base),
            Tuple::new(program, self, trace),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser;

    #[test]
    fn keys_induce_the_same_partition_for_every_subset_of_cuts() {
        let program = parser(
            "input x: Int;
            reveal 3 <= x to r; reveal x < 1 to r; reveal x > 2 to r;
            reveal 2 > x to r; reveal x <= 4 to r; reveal 0 <= x to r;
            reveal x >= 6 to r; reveal 6 < x to r;",
        )
        .unwrap()
        .program()
        .unwrap();
        let values = Values::new(&program);
        let answers = |x: i128| [3 <= x, x < 1, x > 2, 2 > x, x <= 4, 0 <= x, x >= 6, 6 < x];
        let ids: Vec<_> = program.releases.iter().map(|slot| slot.reg).collect();
        for mask in 0..(1 << ids.len()) {
            let selected = |i: usize| mask & (1 << i) != 0;
            let columns = (0..ids.len())
                .filter(|&i| selected(i))
                .map(|i| ids[i])
                .collect();
            let tuple = Tuple::new(&program, &values, columns);
            for x in -2..=9 {
                for y in -2..=9 {
                    let same = (0..ids.len())
                        .filter(|&i| selected(i))
                        .all(|i| answers(x)[i] == answers(y)[i]);
                    let keyed = tuple.0.iter().all(|col| match *col {
                        Column::Register(r) => {
                            let i = ids.iter().position(|&id| id == r).unwrap();
                            answers(x)[i] == answers(y)[i]
                        }
                        Column::Band {
                            low, high, step, ..
                        } => {
                            let label = |v: i128| (v.clamp(low, high) - low + step - 1) / step;
                            label(x) == label(y)
                        }
                    });
                    assert_eq!(same, keyed, "mask={mask} x={x} y={y}");
                }
            }
        }
    }
}
