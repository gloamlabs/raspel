//! Count individual secret labels on a raw integer axis. Project disjoint
//! boxes and accumulate contributions wherever their projections overlap.
use super::{BigUint, Range, Result, Tail, LIMIT};
use crate::weighted::Bound;
use std::collections::BTreeMap;

pub(super) fn permits(
    bound: &Bound,
    weights: &[BigUint],
    base: &[usize],
    history: &[usize],
    ranges: impl Iterator<Item = Range>,
    tail: Option<&Tail>,
    remaining: &mut usize,
) -> Result<bool> {
    let (p, q) = &bound.epsilon;
    let scale = q - p;
    let extra = weights.iter().sum::<BigUint>() * p;
    let mut baselines = vec![BigUint::ZERO; weights.len()];
    let mut transcripts = vec![BigUint::ZERO; weights.len()];
    let mut events = BTreeMap::<_, Vec<_>>::new();
    for (i, range) in ranges.enumerate() {
        let (b, h) = (base[i], history[i]);
        let mass = &weights[i] * &scale;
        baselines[b] += &mass;
        transcripts[h] += &mass;
        // All boxes merged into this row have this same interval and a
        // constant point density. This division must be exact.
        // Remove the measure of this axis, leaving the contribution
        // from all other inputs. For a tail, ranks have unequal mass.
        let width = match tail {
            Some(t) => t.mass(range),
            None => BigUint::from(range.width() as u128),
        };
        let per_value = &mass / &width;
        if &per_value * width != mass {
            return Err("inconsistent projected mass".into());
        }
        events
            .entry((b, i128::from(range.0)))
            .or_default()
            .push((h, true, per_value.clone()));
        events
            .entry((b, i128::from(range.1) + 1))
            .or_default()
            .push((h, false, per_value));
    }

    // Group all changes at a boundary before checking the following span.
    // Each baseline ends with an empty active set, including at MAX + 1.
    let mut joint = BTreeMap::<usize, BigUint>::new();
    let mut secret = BigUint::ZERO;
    let mut events = events.into_iter().peekable();
    while let Some(((b, start_rank), changes)) = events.next() {
        for (h, start, mass) in changes {
            if start {
                secret += &mass;
                *joint.entry(h).or_default() += mass;
            } else {
                secret -= &mass;
                let active = joint.get_mut(&h).ok_or("inconsistent interval boundary")?;
                *active -= mass;
                if *active == BigUint::ZERO {
                    joint.remove(&h);
                }
            }
        }
        if joint.is_empty() {
            continue;
        }
        let ((next_base, end_rank), _) = events.peek().ok_or("missing end boundary")?;
        if *next_base != b {
            return Err("inconsistent baseline boundary".into());
        }
        *remaining = remaining.checked_sub(joint.len()).ok_or(LIMIT)?;
        for (&h, a) in &joint {
            let (baseline, transcript) = (&baselines[b], &transcripts[h]);
            if let Some(t) = tail {
                // On this span S and A are proportional to the point
                // mass w. For every fixed contamination split, threshold
                // slack is affine in w. Check both ends, including the
                // limiting mass zero on an unbounded ray.
                let at = |k: u64| {
                    let denominator = BigUint::from(k + 1) * (k + 2);
                    let scale = &t.survival[0];
                    bound.cell(
                        &(baseline * &denominator),
                        &(transcript * &denominator),
                        &(&secret * scale),
                        &(a * scale),
                        &(&extra * &denominator),
                    )
                };
                let first = t.cuts[start_rank as usize];
                if !at(first) {
                    return Ok(false);
                }
                let last_ok = match t.cuts.get(*end_rank as usize) {
                    Some(&end) => end == first + 1 || at(end - 1),
                    None => {
                        bound.cell(baseline, transcript, &BigUint::ZERO, &BigUint::ZERO, &extra)
                    }
                };
                if !last_ok {
                    return Ok(false);
                }
            } else if !bound.cell(baseline, transcript, &secret, a, &extra) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
