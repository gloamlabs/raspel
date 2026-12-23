//! Search for a replayable partition. Unlike the local fast path, start
//! with the entire product, include excluded regions and settle every key.
use super::{bounds, Cover, Policy, Program, Range, Result, LIMIT};
use crate::certificate::emit;

pub(crate) fn generate(graph: &Program, policy: &Policy, proof: &mut Vec<u8>) -> Result<Vec<u8>> {
    generate_profile(graph, policy, proof, vec![], None)
}

pub(super) fn generate_profile(
    graph: &Program,
    policy: &Policy,
    proof: &mut Vec<u8>,
    mut fixed: Vec<usize>,
    last_rank: Option<i64>,
) -> Result<Vec<u8>> {
    if graph.code.len() > 2048
        || graph.releases.len() > 32
        || policy.scopes.len() > 16
        || policy.inputs.len() > 16
        || !policy.inputs.iter().copied().eq(0..policy.inputs.len())
    {
        return Err("certificate profile limit or non-leading policy inputs".into());
    }
    let mut c = Cover::new(graph, policy)?;
    if let Some(last) = last_rank {
        for (&id, axis) in policy.inputs.iter().zip(&mut c.initial) {
            if graph.code[id].ty == crate::Ty::Int {
                *axis = Range(0, last);
            }
        }
    }
    for s in &policy.scopes {
        // Releasing a function of explicitly granted raw inputs needs
        // no enumeration of the permission column. Count only trace words
        // that are not already determined by raw baseline knowledge.
        let raw = |ids: &[usize]| {
            ids.iter()
                .filter(|&&i| i < policy.inputs.len())
                .fold(0u64, |bits, &i| bits | (1 << i))
        };
        let known = raw(&s.known);
        let grants = known | raw(&s.allowed);
        let structural = s.trace.iter().all(|&i| c.deps[i] & !grants == 0);
        let bits: u32 = s
            .trace
            .iter()
            .filter(|&&i| c.deps[i] & !known != 0)
            .map(|&i| {
                if graph.code[i].ty == crate::Ty::Bool {
                    1
                } else {
                    64
                }
            })
            .sum();
        if structural
            && (s.unlimited || bits <= s.budget)
            && s.protected.is_empty()
            && s.minimums.is_empty()
        {
            continue;
        }
        fixed.extend_from_slice(&s.known);
        if !structural {
            fixed.extend_from_slice(&s.allowed);
        }
        fixed.extend_from_slice(&s.trace);
        fixed.extend(
            s.protected
                .iter()
                .map(|&(id, _)| id)
                .chain(s.minimums.iter().map(|m| m.target))
                .filter(|&i| i >= policy.inputs.len()),
        );
    }
    fixed.sort_unstable();
    fixed.dedup();
    let limits: Vec<_> = policy
        .inputs
        .iter()
        .map(|&i| bounds(graph, policy, i))
        .collect();
    let mut stack = vec![c.initial.clone()];
    let mut nodes = 8191usize;
    // RSPP v1 uses simple endpoint evaluation. Keep the compiler's affine
    // shortcuts out of this proof until the independent checker supports them.
    c.forms.clear();
    c.forms.resize(graph.code.len(), None);
    while let Some(mut inputs) = stack.pop() {
        nodes = nodes.checked_sub(1).ok_or(LIMIT)?;
        c.remaining = c
            .remaining
            .checked_sub(c.row.len() + fixed.len() + policy.assumptions.len())
            .ok_or(LIMIT)?;
        c.row[..inputs.len()].copy_from_slice(&inputs);
        let unresolved = if let Some(i) = c.evaluate(true) {
            Some(i)
        } else if policy.assumptions.iter().any(|&i| c.row[i] == Range::ZERO) {
            proof.push(0);
            continue;
        } else if let Some(&i) = policy.assumptions.iter().find(|&&i| c.row[i] != Range::ONE) {
            Some(i)
        } else {
            c.evaluate(false)
                .or_else(|| fixed.iter().copied().find(|&i| c.row[i].width() > 1))
        };
        let Some(root) = unresolved else {
            proof.push(1);
            continue;
        };
        let (axis, &Range(lo, hi)) = inputs
            .iter()
            .enumerate()
            .filter(|(i, r)| c.deps[root] & (1u64 << i) != 0 && r.0 < r.1)
            .max_by_key(|(_, r)| r.width())
            .ok_or("unprovable machine operation")?;
        let (low, high) = limits[axis];
        let midpoint = (i128::from(lo) + i128::from(hi)).div_euclid(2);
        let pivot = if i128::from(lo) < low && low <= i128::from(hi) {
            low - 1
        } else if i128::from(lo) <= high && high < i128::from(hi) {
            high
        } else {
            midpoint
        } as i64;
        proof.extend([2, axis as u8]);
        proof.extend(pivot.to_le_bytes());
        inputs[axis] = Range(pivot + 1, hi);
        stack.push(inputs.clone());
        inputs[axis] = Range(lo, pivot);
        stack.push(inputs);
    }
    if last_rank.is_some() {
        // Infinite input analysis cannot authorize an executable module.
        Ok(Vec::new())
    } else {
        emit(graph, policy, &c.validation)
    }
}
