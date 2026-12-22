//! Fixed-history proofs over one explicitly bounded mathematical Int.
//! The policy and the complete candidate trace both contribute cuts. Thus
//! every Boolean observation is constant on each region. Count region
//! widths, not representatives, when checking a floor on the input.
use super::{domain, split, Domain, Policy, Program, Result};
use crate::Ty;

fn regions<'a>(graph: &'a Program, policy: &Policy) -> Result<Option<Domain<'a>>> {
    let [input] = policy.inputs.as_slice() else {
        return Ok(None);
    };
    if graph.code[*input].ty != Ty::Int
        || policy.requires_grants()
        || policy.scopes.iter().any(|s| {
            !s.gates.is_empty()
                || !s.protected.is_empty()
                || s.minimums.iter().any(|m| m.target != *input)
                || s.known
                    .iter()
                    .chain(&s.allowed)
                    .chain(&s.trace)
                    .any(|&i| graph.code[i].ty != Ty::Bool)
        })
        || domain::cuts(graph).is_err()
    {
        return Ok(None);
    }
    let (lo, hi) = domain::bounds(graph, policy, *input);
    if lo > hi {
        return Err("empty input domain: inconsistent assumptions".into());
    }
    if lo < i128::from(i64::MIN) || hi > i128::from(i64::MAX) {
        return Ok(None);
    }
    // No mathematical value outside the machine interval can now be legal.
    // Decline excessive work and let the ordinary solver handle it.
    let Ok(domain) = Domain::new(graph, policy, graph) else {
        return Ok(None);
    };
    let terms = policy.scopes.iter().fold(0usize, |n, s| {
        n.saturating_add(1 + s.known.len() + s.allowed.len() + s.trace.len() + s.minimums.len())
    });
    if terms.saturating_mul(domain.len().pow(2)) > 16_000_000 {
        return Ok(None);
    }
    Ok(Some(domain))
}

pub(crate) fn verify(
    graph: &Program,
    policy: &Policy,
    emit: Option<&dyn Fn(String)>,
) -> Result<Option<bool>> {
    let Some(d) = regions(graph, policy)? else {
        return Ok(None);
    };
    let weights = d.labels(policy.inputs[0]);
    for s in &policy.scopes {
        let deny = |why: &str| {
            if let Some(log) = emit {
                log(format!("DENY {} | {why} | intervals, no solver", s.name));
            }
            Ok(Some(false))
        };
        let grants = d.partition(&s.allowed);
        let answers = d.partition(&s.trace);
        for base in d.partition(&s.known) {
            if split(&base, &grants).any(|grant| split(&grant, &answers).nth(1).is_some()) {
                return deny("authority");
            }
            let mut width = 0usize;
            for cell in split(&base, &answers) {
                width += 1;
                let count: u128 = weights
                    .iter()
                    .filter(|(m, _)| !m.intersect(&cell).empty())
                    .map(|(_, n)| n)
                    .sum();
                for rule in &s.minimums {
                    if count < u128::from(rule.count) {
                        return deny(&format!(
                            "retain {} values | support={count} (policy line {})",
                            rule.count, rule.line
                        ));
                    }
                }
            }
            if !s.unlimited && width > 1usize.checked_shl(s.budget).unwrap_or(usize::MAX) {
                return deny(&format!("budget {} bits", s.budget));
            }
        }
    }
    if let Some(log) = emit {
        log("VERIFIED | 1 input | mathematical integers | all declared scopes | intervals, no solver".into());
    }
    Ok(Some(true))
}

pub(crate) fn refines(
    graph: &Program,
    policy: &Policy,
    prior: &[usize],
    verbose: bool,
) -> Result<Option<bool>> {
    let Some(d) = regions(graph, policy)? else {
        return Ok(None);
    };
    let mut changed = false;
    for (s, &cut) in policy.scopes.iter().zip(prior) {
        let (past, next) = s.trace.split_at(cut);
        if next.is_empty() {
            continue;
        }
        let before = d.partition(&[s.known.as_slice(), past].concat());
        let after = d.partition(next);
        let adds = before.iter().any(|m| split(m, &after).nth(1).is_some());
        if verbose {
            let label = if adds { "REFINES" } else { "UNCHANGED" };
            println!("{label} {} | intervals, no solver", s.name);
        }
        changed |= adds;
    }
    Ok(Some(changed))
}
