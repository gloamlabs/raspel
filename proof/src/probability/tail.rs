//! Analysis only. Independently reconstruct the order quotient and the
//! probability of each interval, including the infinite last interval.
use super::{Graph, Limit, Nat, Ratio, Result, Span, LIMIT};
use crate::{Op, Ty};
use std::collections::BTreeSet;

pub(crate) struct Tail {
    cuts: Vec<u64>,
    survival: Vec<Nat>,
}

impl Tail {
    pub fn rank(g: &mut Graph, limits: &[Limit]) -> Result<Self> {
        let mut starts = BTreeSet::from([0u64]);
        for &(ty, op) in &g.code {
            match (ty, op) {
                (Ty::Int, Op::Literal(n)) if n >= 0 => {
                    starts.insert(n as u64);
                    starts.insert(n as u64 + 1);
                }
                (Ty::Int, Op::Input | Op::Literal(_)) => (),
                (Ty::Int, _) => return Err("unsupported count expression"),
                (Ty::Bool, Op::Binary(_, a, b))
                    if g.code[a].0 == Ty::Int && a < g.inputs && b < g.inputs =>
                {
                    return Err("comparison between counts")
                }
                _ => (),
            }
        }
        for s in &g.scopes {
            if s.known
                .iter()
                .chain(&s.allow)
                .chain(&s.trace)
                .copied()
                .chain(s.targets.iter().map(|x| x.0))
                .any(|id| g.code[id].0 != Ty::Bool)
            {
                return Err("unbounded observation");
            }
        }
        if limits
            .iter()
            .any(|r| r.target >= g.inputs && g.code[r.target].0 != Ty::Bool)
        {
            return Err("invalid count target");
        }
        let cuts: Vec<_> = starts.into_iter().collect();
        for (ty, op) in &mut g.code {
            if let (Ty::Int, Op::Literal(n)) = (*ty, op) {
                if *n >= 0 {
                    *n = cuts.partition_point(|&x| x < *n as u64) as i64;
                }
            }
        }
        let axes = g.code[..g.inputs].iter().filter(|v| v.0 == Ty::Int).count();
        Self::from_cuts(cuts, axes)
    }

    fn from_cuts(cuts: Vec<u64>, axes: usize) -> Result<Self> {
        let mut denominator = Nat::from(1u8);
        for k in &cuts {
            denominator *= k + 1;
            if denominator.bits() * axes.max(1) as u64 > 8192 {
                return Err(LIMIT);
            }
        }
        let mut survival: Vec<_> = cuts.iter().map(|k| &denominator / (k + 1)).collect();
        survival.push(Nat::ZERO);
        Ok(Self { cuts, survival })
    }

    // Different programs may have different literal cuts. Map local ranks
    // to ordered absolute coordinates before intersecting their partitions.
    // Zero maps to MIN, 2^63 maps to zero, MAX marks the infinite endpoint.
    pub fn absolute(&self, Span(lo, hi): Span) -> Result<Span> {
        let point = |k: u64| (i128::from(k) + i128::from(i64::MIN)) as i64;
        let first = *self.cuts.get(lo as usize).ok_or("bad count rank")?;
        let last = self
            .cuts
            .get(hi as usize + 1)
            .map_or(i64::MAX, |&k| point(k) - 1);
        Ok(Span(point(first), last))
    }

    fn bounds(Span(lo, hi): Span) -> Result<(u64, Option<u64>)> {
        if lo > 0 || (hi >= 0 && hi != i64::MAX) || lo > hi {
            return Err("bad count interval");
        }
        let index = |x: i64| (i128::from(x) - i128::from(i64::MIN)) as u64;
        Ok((index(lo), (hi != i64::MAX).then(|| index(hi + 1))))
    }

    pub fn common(axes: usize, spans: impl Iterator<Item = Span>) -> Result<Self> {
        let mut starts = BTreeSet::from([0]);
        for span in spans {
            let (lo, end) = Self::bounds(span)?;
            starts.insert(lo);
            starts.extend(end);
        }
        Self::from_cuts(starts.into_iter().collect(), axes)
    }

    pub fn ranks(&self, span: Span) -> Result<Span> {
        let (lo, end) = Self::bounds(span)?;
        let rank = |k| {
            self.cuts
                .binary_search(&k)
                .map(|i| i as i64)
                .map_err(|_| "missing count cut")
        };
        Ok(Span(
            rank(lo)?,
            match end {
                Some(k) => rank(k)? - 1,
                None => self.last(),
            },
        ))
    }

    pub fn last(&self) -> i64 {
        self.cuts.len() as i64 - 1
    }

    pub fn mass(&self, Span(lo, hi): Span) -> Result<Nat> {
        if lo < 0 || lo > hi || hi > self.last() {
            return Err("bad count span");
        }
        Ok(&self.survival[lo as usize] - &self.survival[hi as usize + 1])
    }

    pub fn extremes(&self, first: i128, end: i128) -> Result<[Ratio; 2]> {
        let at = |k: u64| (self.survival[0].clone(), Nat::from(k + 1) * (k + 2));
        let start = *self.cuts.get(first as usize).ok_or("bad rank")?;
        let last = match self.cuts.get(end as usize) {
            Some(&n) if n > start => at(n - 1),
            None if end == self.cuts.len() as i128 => (Nat::ZERO, 1u8.into()),
            _ => return Err("bad final rank"),
        };
        Ok([at(start), last])
    }
}
