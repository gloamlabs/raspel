//! Local certificates for conservative transport. We keep two endpoints and
//! prove that the transported table is a convex combination of them.
//! Historical state and support are fixed across the segment. See COMPRESSION.md.
use super::{accumulate, mass, normalize, Cell, Result, Span, Table, Work};
use num_bigint::BigUint as Nat;
use std::collections::BTreeMap;

// Limit speculative work. Larger tables keep the ordinary exact transport.
const MAX_ROWS: usize = 256;
const MAX_BITS: u64 = 512;
const MAX_SCALE_BITS: u64 = 1024;

struct Segment {
    // The candidate is (left * a + right * b) / (a + b), in probability units.
    a: Nat,
    b: Nat,
}

impl Segment {
    // Derive a possible coefficient from a single coordinate. The caller
    // checks the full vector independently, including all zero differences.
    fn propose(left: &Table, right: &Table, next: &Table) -> Option<Self> {
        let (l, r, n) = (mass(left), mass(right), mass(next));
        for (key, value) in left {
            let x = value * &r * &n;
            let y = right.get(key)? * &l * &n;
            if x != y {
                let z = next.get(key)? * &l * &r;
                if x < z && z < y {
                    return Some(Self {
                        a: y - &z,
                        b: z - x,
                    });
                }
                if y < z && z < x {
                    return Some(Self {
                        a: &z - y,
                        b: x - z,
                    });
                }
                return None;
            }
        }
        None
    }

    fn covers(&self, left: &Table, right: &Table, next: &Table) -> bool {
        if self.a == Nat::ZERO
            || self.b == Nat::ZERO
            || left.is_empty()
            || left.keys().ne(right.keys())
            || left.keys().ne(next.keys())
        {
            return false;
        }
        let (l, r, n) = (mass(left), mass(right), mass(next));
        let x = &self.a * &r * &n;
        let y = &self.b * &l * &n;
        let z = (&self.a + &self.b) * &l * &r;
        let mut totals = BTreeMap::<&Cell, (Nat, Nat)>::new();
        for (((key, u), v), w) in left.iter().zip(right.values()).zip(next.values()) {
            // On points each per-point weight is also its row mass.
            if key.then.axes.iter().chain(&key.now).any(|s| s.0 != s.1)
                || *u == Nat::ZERO
                || *v == Nat::ZERO
                || *w == Nat::ZERO
                || u * &x + v * &y != w * &z
            {
                return false;
            }
            let (old, bound) = totals.entry(&key.then).or_default();
            *old += u;
            *bound += v;
        }
        // Fix the entire historical marginal, including derived facts and
        // baseline knowledge. This is what makes robust lift slack affine.
        totals.values().all(|(a, b)| a * &r == b * &l)
    }
}

// Propose independence on a full rectangle, or restrict the current law
// to each past cell's legal partners on sparse support. The latter covers
// immutable baseline classes without inventing cross-class transitions.
// Only the checked segment identity authorizes replacement.
pub(super) fn certify(old: &Table, next: &Table, work: &mut Work) -> Result<Option<Table>> {
    if old.len() > MAX_ROWS || old.len() != next.len() {
        return Ok(None);
    }
    let mut past = BTreeMap::<&Cell, Nat>::new();
    let mut now = BTreeMap::<&[Span], Nat>::new();
    for ((key, u), (dest, v)) in old.iter().zip(next) {
        work.pair()?;
        if key != dest
            || u.bits() > MAX_BITS
            || v.bits() > MAX_BITS
            || key.now.iter().chain(&key.then.axes).any(|s| s.0 != s.1)
        {
            return Ok(None);
        }
        *past.entry(&key.then).or_default() += u;
        *now.entry(&key.now).or_default() += u;
    }
    if past.len() < 2 || now.len() < 2 || old == next {
        return Ok(None);
    }
    let mut compatible = BTreeMap::<&Cell, Nat>::new();
    for key in old.keys() {
        *compatible.entry(&key.then).or_default() += &now[key.now.as_slice()];
    }
    // A common multiple gives integer per-point weights. Stop proposing
    // if heterogeneous support would require too large an intermediate.
    let mut scale = Nat::from(1u32);
    for denominator in compatible.values() {
        if &scale % denominator != Nat::ZERO {
            scale *= denominator;
            if scale.bits() > MAX_SCALE_BITS {
                return Ok(None);
            }
        }
    }
    for (cell, weight) in &mut past {
        *weight *= &scale / &compatible[cell];
    }
    let mut endpoint = Table::new();
    for key in old.keys() {
        let weight = &past[&key.then] * &now[key.now.as_slice()];
        accumulate(
            &mut endpoint,
            key.now.clone(),
            key.then.clone(),
            weight,
            work,
        )?;
    }
    normalize(&mut endpoint, mass(old) * scale)?;
    let Some(witness) = Segment::propose(old, &endpoint, next) else {
        return Ok(None);
    };
    if !witness.covers(old, &endpoint, next) {
        return Ok(None);
    }
    // The endpoint and the retained old table are both live. Charge the
    // extra copy before cloning, in addition to the exact transport.
    for (key, weight) in old {
        work.store(super::fields(&key.now, &key.then, weight))?;
    }
    Ok(Some(endpoint))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::{temporal::Pair, Span};

    fn table(weights: [u32; 4]) -> Table {
        weights
            .into_iter()
            .enumerate()
            .map(|(i, w)| {
                let x = (i / 2) as i64;
                let y = (i % 2) as i64;
                (
                    Pair {
                        then: Cell {
                            axes: vec![Span(x, x)],
                            labels: vec![0],
                            facts: vec![0],
                        },
                        now: vec![Span(y, y)],
                    },
                    Nat::from(w),
                )
            })
            .collect()
    }

    #[test]
    fn one_ratio_must_work_for_every_row_with_exact_support() {
        let l = table([3, 1, 1, 3]);
        let r = table([1; 4]);
        let m = table([5, 3, 3, 5]);
        let mut witness = Segment::propose(&l, &r, &m).unwrap();
        assert!(witness.covers(&l, &r, &m));
        assert!(witness.covers(&l, &r, &table([15, 9, 9, 15])));
        assert!(!witness.covers(&l, &r, &table([5, 3, 2, 6])));
        assert!(!witness.covers(&l, &r, &table([7, 1, 1, 7])));
        let mut other = m.clone();
        other.pop_last();
        assert!(!witness.covers(&l, &r, &other));
        let mut other = m.clone();
        let (mut key, weight) = other.pop_last().unwrap();
        key.then.labels[0] = 1;
        other.insert(key, weight);
        assert!(!witness.covers(&l, &r, &other));
        witness.a += 1u32;
        assert!(!witness.covers(&l, &r, &m));
        witness.a = Nat::ZERO;
        witness.b = Nat::ZERO;
        assert!(!witness.covers(&l, &r, &m));
    }

    #[test]
    fn exact_midpoint_alone_does_not_fix_historical_mass() {
        let l = table([3, 1, 1, 3]);
        let r = table([4, 1, 1, 2]);
        let m = table([7, 2, 2, 5]);
        let witness = Segment::propose(&l, &r, &m).unwrap();
        assert!(!witness.covers(&l, &r, &m));
    }
}
