//! Exact keys for equality of a complete tuple. These are solver terms
//! only. They must never replace the values in a delivered transcript.
use super::{and, reg, Program, Ty, Values};
use std::fmt::Write;

enum Column {
    Register(usize),
    Cuts {
        source: usize,
        cuts: Vec<i128>,
    },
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
            Self::Register(r) | Self::Band { source: r, .. } | Self::Cuts { source: r, .. } => r,
        }
    }

    fn order_term(&self, world: usize) -> String {
        let x = reg(world, *self.root());
        match self {
            // For separated intervals the source itself orders them.
            // Equality must use the observed cuts, never the raw source.
            Self::Register(_) | Self::Cuts { .. } => x,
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

    fn equal(&self, a: usize, b: usize) -> String {
        let (x, y) = (self.order_term(a), self.order_term(b));
        if let Self::Cuts { cuts, .. } = self {
            and(cuts
                .iter()
                .map(|k| format!("(= (< {x} {k}) (< {y} {k}))"))
                .collect())
        } else {
            format!("(= {x} {y})")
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
        // Prefer a few compact arithmetic labels. A large number of
        // divisions or separate flags makes quantified checking slow.
        let mut divisions_left = 2;
        for all in cuts.chunk_by(|a, b| a.0 == b.0) {
            let start = key.len();
            let mut divisions = 0;
            let mut group = all;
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
                    divisions += usize::from(step > 1);
                    key.push(Column::Band {
                        source,
                        low: first - 1,
                        high: group[count - 1].1,
                        step,
                    });
                    group = &group[count..];
                }
                if divisions > divisions_left || key.len() - start > 8 {
                    key.truncate(start);
                    key.push(Column::Cuts {
                        source,
                        cuts: all.iter().map(|&(_, k, _)| k).collect(),
                    });
                    divisions = 0;
                    break;
                }
            }
            divisions_left -= divisions;
        }
        Self(key)
    }

    pub(super) fn roots(&self) -> impl Iterator<Item = &usize> {
        self.0.iter().map(Column::root)
    }

    // World 0 supplies the observations, world 1 supplies the target.
    // World 2 ranges over matches, with domain and target equality
    // already in candidate. Only the baseline constrains world 1.
    pub(super) fn missing_support(
        &self,
        trace: &Self,
        vars: &str,
        mut candidate: Vec<String>,
    ) -> String {
        let mut bounds = String::new();
        let mut outer = Vec::new();
        for (i, column) in self.0.iter().chain(&trace.0).enumerate() {
            let baseline = i < self.0.len();
            if let Column::Cuts { source, cuts } = column {
                // Choose the interval containing world 0 outside the
                // universal quantifier. Adjacent endpoints prevent
                // selecting a strict subinterval or spanning a real cut.
                let lo = format!("lo{i}");
                let hi = format!("hi{i}");
                write!(bounds, "({lo} Int) ({hi} Int) ").unwrap();
                // The sentinels mark open tails, even for unbounded
                // integers. They are never used as finite input bounds.
                let bottom = cuts[0] - 1;
                let top = cuts[cuts.len() - 1] + 1;
                let mut choices = String::from("(or");
                let mut prev = bottom;
                for k in cuts.iter().copied().chain([top]) {
                    write!(choices, " (and (= {lo} {prev}) (= {hi} {k}))").unwrap();
                    prev = k;
                }
                choices.push(')');
                outer.push(choices);
                let inside = |world| {
                    let x = reg(world, *source);
                    format!("(and (or (= {lo} {bottom}) (<= {lo} {x})) (or (= {hi} {top}) (< {x} {hi})))")
                };
                outer.push(inside(0));
                if baseline {
                    outer.push(inside(1));
                }
                candidate.push(inside(2));
            } else {
                if baseline {
                    outer.push(column.equal(0, 1));
                }
                candidate.push(column.equal(0, 2));
            }
        }
        outer.push(format!("(forall ({vars}) (not {}))", and(candidate)));
        let body = and(outer);
        if bounds.is_empty() {
            body
        } else {
            format!("(exists ({bounds}) {body})")
        }
    }

    pub(super) fn equal(&self, a: usize, b: usize) -> String {
        and(self.0.iter().map(|c| c.equal(a, b)).collect())
    }

    // Any strict total order on the keys suffices to break permutation
    // symmetry between copies. Equal columns defer to the next column.
    pub(super) fn ordered(&self, program: &Program, a: usize, b: usize) -> String {
        let mut expr = String::new();
        for col in &self.0 {
            write!(expr, "(ite {} ", col.equal(a, b)).unwrap();
        }
        expr.push_str("false");
        for col in self.0.iter().rev() {
            let (left, right) = (col.order_term(a), col.order_term(b));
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
                        Column::Cuts { ref cuts, .. } => {
                            cuts.partition_point(|&k| k <= x) == cuts.partition_point(|&k| k <= y)
                        }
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
