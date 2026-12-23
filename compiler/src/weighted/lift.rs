//! Exact lift under global epsilon contamination. See docs/robust-lift.md.
use super::Cells;
use num_bigint::BigUint;
use std::collections::HashMap;

pub(crate) struct Bound {
    pub limit: (BigUint, BigUint),
    pub epsilon: (BigUint, BigUint),
}

impl Bound {
    pub fn permits(
        &self,
        weights: &[BigUint],
        base: &Cells,
        history: &Cells,
        target: &Cells,
    ) -> bool {
        // Cell IDs are representative world indices. The transcript always
        // includes the baseline, so each history cell has exactly one parent.
        let (p, q) = &self.epsilon;
        let scale = q - p;
        let extra = weights.iter().sum::<BigUint>() * p;
        let mut baseline = vec![BigUint::ZERO; weights.len()];
        let mut transcript = vec![BigUint::ZERO; weights.len()];
        let mut secret = HashMap::<_, BigUint>::new();
        let mut joint = HashMap::<_, BigUint>::new();
        for (i, w) in weights.iter().enumerate() {
            let (b, h, s) = (base[i], history[i], target[i]);
            let mass = w * &scale;
            baseline[b] += &mass;
            transcript[h] += &mass;
            *secret.entry((b, s)).or_default() += &mass;
            *joint.entry((h, s)).or_default() += mass;
        }
        joint.into_iter().all(|((h, s), a)| {
            let b = base[h];
            self.cell(&baseline[b], &transcript[h], &secret[&(b, s)], &a, &extra)
        })
    }

    pub(crate) fn cell(
        &self,
        b: &BigUint,
        h: &BigUint,
        s: &BigUint,
        a: &BigUint,
        e: &BigUint,
    ) -> bool {
        // If H union S covers B, their lift can never exceed one.
        if b + a == h + s {
            return true;
        }
        // For limit n/d minimize n(H+x)(S+x) - d(B+E)(A+x)
        // over 0 <= x <= E. All masses were scaled by q-p, so E=p*sum(w).
        let (n, d) = &self.limit;
        let factor = d * (b + e);
        let lhs = n * h * s;
        let rhs = &factor * a;
        if lhs < rhs {
            return false; // violation at x=0
        }
        let slope = n * (h + s);
        if factor <= slope || *e == BigUint::ZERO {
            return true; // minimum at x=0
        }
        let descent = &factor - slope;
        if descent >= ((n * e) << 1usize) {
            return n * (h + e) * (s + e) >= factor * (a + e);
        }
        // Interior minimum. Compare 4*n*F(0) with descent^2, without
        // dividing or approximating the minimizing mixture.
        ((n * (lhs - rhs)) << 2usize) >= &descent * &descent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Independent oracle: maximize the ratio directly. With y=A+x, its
    // reciprocal times (B+E) is y + u + v + uv/y where u=H-A, v=S-A.
    // Its minimum occurs at sqrt(uv), clipped to [A,A+E]. Compare by
    // squaring *only* a positive residual to avoid rounding the root.
    fn oracle(a: u32, u: u32, v: u32, b: u32, e: u32, n: u32, d: u32) -> bool {
        if b == a + u + v {
            return true;
        }
        let uv = u * v;
        let y = if uv <= a * a {
            a
        } else if uv >= (a + e) * (a + e) {
            a + e
        } else {
            let residual = (d * (b + e)).saturating_sub(n * (u + v));
            return residual * residual <= 4 * n * n * uv;
        };
        d * (b + e) * y <= n * (y + u) * (y + v)
    }

    #[test]
    fn exact_against_direct_ratio_extrema() {
        for a in 1u32..=3 {
            for u in 0..=4 {
                for v in 0..=4 {
                    for neither in 0..=3 {
                        let b = a + u + v + neither;
                        for e in [0, 1, 3, 7, 13] {
                            for (n, d) in [(1, 1), (4, 3), (3, 2), (2, 1), (9, 4), (3, 1), (7, 1)] {
                                let bound = Bound {
                                    limit: (BigUint::from(n), BigUint::from(d)),
                                    epsilon: (BigUint::ZERO, BigUint::from(1u8)),
                                };
                                assert_eq!(
                                    bound.cell(
                                        &b.into(),
                                        &(a + u).into(),
                                        &(a + v).into(),
                                        &a.into(),
                                        &e.into()
                                    ),
                                    oracle(a, u, v, b, e, n, d),
                                    "a={a} u={u} v={v} b={b} e={e} limit={n}/{d}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
