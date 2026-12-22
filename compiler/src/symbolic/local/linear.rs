//! Keep repeated uses of the same input correlated. The offset is essential
//! for machine bounds. No form can discharge an earlier instruction's check.
use super::{Program, Range, Ty};

#[derive(Clone, Default)]
pub(super) struct Linear {
    offset: i128,
    terms: Vec<(usize, i128)>,
}

impl Linear {
    // Losing precision in the verifier is safe. If a coefficient, offset or
    // intermediate bound is too large, fall back to the interval transfer.
    pub fn build(graph: &Program, id: usize, forms: &[Option<Self>]) -> Option<Self> {
        let v = &graph.code[id];
        if v.ty != Ty::Int {
            return None;
        }
        let get = |i: usize| forms[i].as_ref();
        match (v.op.as_str(), v.args.as_slice()) {
            (op, []) if op.starts_with("input ") => Some(Self {
                offset: 0,
                terms: vec![(id, 1)],
            }),
            (op, []) => Some(Self {
                offset: op.strip_prefix("const ")?.parse().ok()?,
                terms: vec![],
            }),
            (op @ ("+" | "-"), &[a, b]) => {
                let mut sum = get(a)?.clone();
                let rhs = get(b)?;
                let sign = if op == "+" { 1 } else { -1 };
                sum.offset = sum.offset.checked_add(rhs.offset.checked_mul(sign)?)?;
                for &(source, k) in &rhs.terms {
                    let change = k.checked_mul(sign)?;
                    if let Some((_, coefficient)) = sum.terms.iter_mut().find(|t| t.0 == source) {
                        *coefficient = coefficient.checked_add(change)?;
                    } else {
                        sum.terms.push((source, change));
                    }
                }
                sum.terms.retain(|t| t.1 != 0);
                (sum.terms.len() <= 8).then_some(sum)
            }
            ("*", &[a, b]) => {
                let (mut result, factor) = if get(a)?.terms.is_empty() {
                    (get(b)?.clone(), get(a)?.offset)
                } else if get(b)?.terms.is_empty() {
                    (get(a)?.clone(), get(b)?.offset)
                } else {
                    return None;
                };
                if factor == 0 {
                    return Some(Self::default());
                }
                result.offset = result.offset.checked_mul(factor)?;
                for (_, k) in &mut result.terms {
                    *k = k.checked_mul(factor)?;
                }
                Some(result)
            }
            _ => None,
        }
    }

    // An affine image k*x+c with k != 0 has the same support cardinality
    // as x on every subset. Its interval hull can contain unreachable gaps.
    pub fn injective_axis(&self) -> Option<usize> {
        match self.terms.as_slice() {
            &[(id, k)] if k != 0 => Some(id),
            _ => None,
        }
    }

    pub fn image(&self, row: &[Range]) -> Option<Range> {
        let (mut lo, mut hi) = (self.offset, self.offset);
        for &(source, k) in &self.terms {
            let Range(a, b) = row[source];
            let left = k.checked_mul(i128::from(a))?;
            let right = k.checked_mul(i128::from(b))?;
            lo = lo.checked_add(left.min(right))?;
            hi = hi.checked_add(left.max(right))?;
        }
        Some(Range(lo.try_into().ok()?, hi.try_into().ok()?))
    }
}
