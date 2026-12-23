//! Translate checked SSA into unit sums and threshold tests without
//! evaluating a private input. Unsupported arithmetic declines this path.
use super::bounds::{Bounds, Edge, Range, INF};
use super::layout::Plan;
use crate::{policy::Policy, Program, Ty};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
struct Linear {
    coeff: Vec<i128>,
    offset: i128,
}

impl Linear {
    fn combine(&self, k: i128, rhs: &Self) -> Option<Self> {
        let mut out = self.clone();
        for (a, b) in out.coeff.iter_mut().zip(&rhs.coeff) {
            *a = a.checked_add(k.checked_mul(*b)?)?;
        }
        out.offset = out.offset.checked_add(k.checked_mul(rhs.offset)?)?;
        Some(out)
    }

    fn sum(&self) -> Option<(u64, i128)> {
        let mut mask = 0;
        let mut sign = 0;
        for (i, &c) in self.coeff.iter().enumerate() {
            if c == 0 {
                continue;
            }
            if !matches!(c, 1 | -1) || (sign != 0 && c != sign) {
                return None;
            }
            sign = c;
            mask |= 1u64 << i;
        }
        (mask != 0).then_some((mask, sign))
    }
}

#[derive(Clone, Copy)]
struct Predicate {
    mask: u64,
    band: Range,
    invert: bool,
}

impl Predicate {
    fn compare(diff: Linear, op: &str) -> Option<Self> {
        let (mask, sign) = diff.sum()?;
        let k = diff.offset.checked_mul(-sign)?;
        if k.unsigned_abs() >= 1 << 85 {
            return None;
        }
        let band = match (op, sign) {
            ("<", 1) | (">", -1) => (-INF, k - 1),
            ("<=", 1) | (">=", -1) => (-INF, k),
            (">", 1) | ("<", -1) => (k + 1, INF),
            (">=", 1) | ("<=", -1) => (k, INF),
            ("==" | "!=", _) => (k, k),
            _ => return None,
        };
        Some(Self {
            mask,
            band,
            invert: op == "!=",
        })
    }

    fn required(self) -> Option<Range> {
        match (self.band, self.invert) {
            (r, false) => Some(r),
            ((l, h), true) if l == -INF => Some((h + 1, INF)),
            ((l, h), true) if h == INF => Some((-INF, l - 1)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Test {
    pub edge: Edge,
    pub band: Range,
    pub mask: u64,
}

pub(super) struct Model {
    pub roots: Vec<(i128, Bounds)>,
    pub pivot: u64,
    pub label: &'static str,
    pub inputs: usize,
    pub tests: BTreeMap<usize, Test>,
    pub sums: BTreeMap<usize, (u64, Edge)>,
}

impl Model {
    pub fn build(g: &Program, p: &Policy, overlap: bool) -> Option<Self> {
        let n = p.inputs.len();
        if !(1..=64).contains(&n)
            || p.requires_grants()
            || g.code.len().checked_mul(n + 1)? > 524_288
            || p.inputs.iter().any(|&id| g.code[id].ty != Ty::Int)
        {
            return None;
        }
        let zero = Linear {
            coeff: vec![0; n],
            offset: 0,
        };
        let mut ints: BTreeMap<usize, Linear> = BTreeMap::new();
        let mut flags: BTreeMap<usize, Predicate> = BTreeMap::new();
        for (id, v) in g.code.iter().enumerate() {
            let op = v.op.as_str();
            if v.ty == Ty::Int {
                let f = match v.args.as_slice() {
                    [] if op.starts_with("input ") => {
                        let mut f = zero.clone();
                        f.coeff[p.inputs.iter().position(|&r| r == id)?] = 1;
                        f
                    }
                    [] => Linear {
                        offset: op.strip_prefix("const ")?.parse().ok()?,
                        ..zero.clone()
                    },
                    &[a, b] if matches!(op, "+" | "-") => ints
                        .get(&a)?
                        .combine(if op == "+" { 1 } else { -1 }, ints.get(&b)?)?,
                    &[a, b] if op == "*" => {
                        let (x, y) = (ints.get(&a)?, ints.get(&b)?);
                        if x.coeff == zero.coeff {
                            zero.combine(x.offset, y)?
                        } else if y.coeff == zero.coeff {
                            zero.combine(y.offset, x)?
                        } else {
                            return None;
                        }
                    }
                    _ => return None,
                };
                ints.insert(id, f);
            } else if let ("!", &[a]) = (op, v.args.as_slice()) {
                let mut t = *flags.get(&a)?;
                t.invert = !t.invert;
                flags.insert(id, t);
            } else if let [a, b] = v.args.as_slice() {
                if g.code[*a].ty == Ty::Int {
                    flags.insert(
                        id,
                        Predicate::compare(ints.get(a)?.combine(-1, ints.get(b)?)?, op)?,
                    );
                }
            }
        }

        let mut family: BTreeSet<u64> = (0..n).map(|i| 1 << i).collect();
        let mut constraints = Vec::new();
        let mut todo = p.assumptions.clone();
        let mut seen = BTreeSet::new();
        while let Some(id) = todo.pop() {
            if !seen.insert(id) {
                continue;
            }
            if g.code[id].op == "&&" {
                todo.extend_from_slice(&g.code[id].args);
                continue;
            }
            let t = flags.get(&id)?;
            family.insert(t.mask);
            constraints.push((t.mask, t.required()?));
        }
        let mut observations = BTreeSet::new();
        let mut amounts = BTreeMap::new();
        let mut remaining = 65_536usize;
        for s in &p.scopes {
            if !s.gates.is_empty() {
                return None;
            }
            remaining = remaining.checked_sub(
                1 + s.known.len()
                    + s.allowed.len()
                    + s.trace.len()
                    + s.minimums.len()
                    + s.protected.len(),
            )?;
            observations.extend(s.known.iter().chain(&s.trace).copied());
            observations.extend(
                s.allowed
                    .iter()
                    .copied()
                    .filter(|&i| g.code[i].ty == Ty::Bool),
            );
            for id in s
                .allowed
                .iter()
                .copied()
                .filter(|&i| g.code[i].ty != Ty::Bool)
                .chain(s.minimums.iter().map(|r| r.target))
                .chain(s.protected.iter().map(|r| r.0))
            {
                // Translation and sign preserve exact equality and cardinality.
                let mask = ints.get(&id)?.sum()?.0;
                amounts.insert(id, mask);
                family.insert(mask);
            }
        }
        for id in &observations {
            family.insert(flags.get(id)?.mask);
        }
        let plan = Plan::find(n, &family, &constraints, overlap)?;
        let copies = (plan.domain.1 - plan.domain.0 + 1) as usize;
        if copies.checked_mul((n + 1).pow(3) + constraints.len())? > 32_000_000
            || copies * (n + 1).pow(2) * size_of::<i128>() > 8 << 20
        {
            return None;
        }
        let mut roots = Vec::new();
        for value in plan.domain.0..=plan.domain.1 {
            let mut root = Bounds::new(n);
            if plan.pivot != 0 {
                root.require(plan.edge(plan.pivot)?, (0, 0));
            }
            for &(mask, (lo, hi)) in &constraints {
                let offset = if mask & plan.pivot != 0 { value } else { 0 };
                root.require(
                    plan.edge(mask)?,
                    (
                        if lo == -INF { -INF } else { lo - offset },
                        if hi == INF { INF } else { hi - offset },
                    ),
                );
            }
            if !root.close() {
                continue;
            }
            if (0..n).any(|i| {
                let (lo, hi) = root.range((i, i + 1));
                lo < i128::from(i64::MIN) || hi > i128::from(i64::MAX)
            }) {
                return None;
            }
            roots.push((value, root));
        }
        let mut tests = BTreeMap::new();
        for id in observations {
            // Complementing one Boolean column preserves transcript equality.
            let t = flags[&id];
            tests.insert(
                id,
                Test {
                    edge: plan.edge(t.mask)?,
                    band: t.band,
                    mask: t.mask,
                },
            );
        }
        let mut sums = BTreeMap::new();
        for (id, mask) in amounts {
            sums.insert(id, (mask, plan.edge(mask)?));
        }
        Some(Self {
            roots,
            pivot: plan.pivot,
            label: plan.label,
            inputs: n,
            tests,
            sums,
        })
    }
}
