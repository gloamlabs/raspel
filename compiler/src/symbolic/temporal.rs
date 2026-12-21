//! Inductive checks over a previously admitted, nonempty path prefix.
//! These entry points are only sound for the trusted transition runtime.
use super::{Answer, Pair, Problem, Values};
use crate::{policy::Policy, Program, Result};

fn admitted<'a>(program: &'a Program, policy: &'a Policy) -> Problem<'a> {
    Problem {
        program,
        policy,
        math_int: false,
        verbose: false,
    }
}

// A silent total transition changes neither old views nor their old target
// supports. The caller supplies just the new, unproved target obligations,
// but with the complete baseline and retained transcript of each scope.
pub(crate) fn check_advance(program: &Program, policy: &Policy) -> Result<bool> {
    super::check_overflow(&program.code, &policy.inputs, &policy.assumptions, 0)?;
    let problem = admitted(program, policy);
    let values = Values::new(program);
    for s in &policy.scopes {
        if !problem.targets(s, &values, &Default::default())? {
            return Ok(false);
        }
    }
    Ok(true)
}

// Return (admit, retain in the proof history). The runtime still delivers
// and durably records every admitted operation, even if no cell splits.
pub(crate) fn check_extension(
    program: &Program,
    policy: &Policy,
    prior: &[usize],
) -> Result<(bool, bool)> {
    if prior.len() != policy.scopes.len() {
        return Err("scope history length mismatch".into());
    }
    super::check_overflow(&program.code, &policy.inputs, &policy.assumptions, 0)?;
    let problem = admitted(program, policy);
    let values = Values::new(program);
    let mut checks = Vec::new();
    for (i, (s, &cut)) in policy.scopes.iter().zip(prior).enumerate() {
        let (history, next) = s.trace.split_at(cut);
        let split = Pair {
            baseline: &s.known,
            given: history,
            observed: next,
        };
        if next.is_empty() || split.determined(program, &values) {
            continue;
        }
        // Share the exact domain and solver invocation. Old authority is
        // inductive, so test only the extension against all allowed facts.
        checks.push(((i, false), split));
        checks.push((
            (i, true),
            Pair {
                baseline: &s.known,
                given: &s.allowed,
                observed: next,
            },
        ));
    }
    if checks.is_empty() {
        return Ok((true, false));
    }
    let answers = problem.pairs(&values, checks.into_iter())?;
    // A split alone only requires further checks. Only an authority
    // counterexample can settle this batch in the presence of unknowns.
    if answers
        .iter()
        .any(|((_, authority), a)| *authority && *a == Answer::Sat)
    {
        return Ok((false, false));
    }
    let mut changed = Vec::new();
    for ((i, _), witness) in answers {
        if witness.decided()? {
            changed.push(i);
        }
    }
    for &i in &changed {
        // A genuine split can expose any earlier target. Use every
        // retained column for budgets and every epoch for target checks.
        if !problem.verify(&policy.scopes[i], &values, false, prior[i])? {
            return Ok((false, false));
        }
    }
    Ok((true, !changed.is_empty()))
}
