//! Closed intervals. Boolean false and true are 0 and 1. All transfer
//! functions enclose every concrete result, even for correlated operands.
use crate::{Inst, Ty};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Range(pub i64, pub i64);

impl Range {
    pub const WORD: Self = Self(i64::MIN, i64::MAX);
    pub const BIT: Self = Self(0, 1);
    pub const ZERO: Self = Self(0, 0);
    pub const ONE: Self = Self(1, 1);

    pub fn width(self) -> i128 {
        i128::from(self.1) - i128::from(self.0) + 1
    }

    fn truth(always: bool, never: bool) -> Self {
        if always {
            Self::ONE
        } else if never {
            Self::ZERO
        } else {
            Self::BIT
        }
    }

    // None denotes a possible overflow, never a wrapped interval. Each
    // argument is already an i64 so a single operation always fits i128.
    fn wide(lo: i128, hi: i128) -> Option<Self> {
        Some(Self(i64::try_from(lo).ok()?, i64::try_from(hi).ok()?))
    }

    pub fn literal(inst: &Inst) -> Option<Self> {
        let text = inst.op.strip_prefix("const ")?;
        let n = match inst.ty {
            Ty::Bool => i64::from(text.parse::<bool>().ok()?),
            Ty::Int => text.parse().ok()?,
            Ty::Text => return None,
        };
        Some(Self(n, n))
    }

    pub fn apply(inst: &Inst, row: &[Self], values: &super::Values) -> Option<Self> {
        let a = row[inst.args[0]];
        if inst.op == "!" {
            return Some(Self(1 - a.1, 1 - a.0));
        }
        let b = row[inst.args[1]];
        let same = values.number(inst.args[0]) == values.number(inst.args[1]);
        let disjoint = a.1 < b.0 || b.1 < a.0;
        let equal = same || (a.0 == a.1 && a == b);
        Some(match inst.op.as_str() {
            "+" => {
                return Self::wide(
                    i128::from(a.0) + i128::from(b.0),
                    i128::from(a.1) + i128::from(b.1),
                )
            }
            "-" if same => Self::ZERO,
            "-" => {
                return Self::wide(
                    i128::from(a.0) - i128::from(b.1),
                    i128::from(a.1) - i128::from(b.0),
                )
            }
            "*" => {
                let products =
                    [a.0, a.1].map(|x| [b.0, b.1].map(|y| i128::from(x) * i128::from(y)));
                let all = products.iter().flatten().copied();
                return Self::wide(all.clone().min()?, all.max()?);
            }
            "/" if b.0 == b.1 && b.0 > 0 => Self(a.0.div_euclid(b.0), a.1.div_euclid(b.0)),
            "select" => {
                let c = row[inst.args[2]];
                if a == Self::ONE {
                    b
                } else if a == Self::ZERO {
                    c
                } else {
                    Self(b.0.min(c.0), b.1.max(c.1))
                }
            }
            "&&" => Self(a.0.min(b.0), a.1.min(b.1)),
            "||" => Self(a.0.max(b.0), a.1.max(b.1)),
            "==" => Self::truth(equal, disjoint),
            "!=" => Self::truth(disjoint, equal),
            "<" => Self::truth(a.1 < b.0, same || a.0 >= b.1),
            "<=" => Self::truth(same || a.1 <= b.0, a.0 > b.1),
            ">" => Self::truth(a.0 > b.1, same || a.1 <= b.0),
            ">=" => Self::truth(same || a.0 >= b.1, a.1 < b.0),
            _ => return None,
        })
    }
}

// A box projects to an interval on any one input. Multiple boxes can
// overlap on that axis. Sum the union, never the number of assignments.
pub(super) fn support(pieces: &mut [Range]) -> i128 {
    pieces.sort_unstable();
    let mut end = i128::from(i64::MIN);
    let mut count = 0;
    for &Range(lo, hi) in pieces.iter() {
        let next = i128::from(hi) + 1;
        count += (next - end.max(i128::from(lo))).max(0);
        end = end.max(next);
    }
    count
}
