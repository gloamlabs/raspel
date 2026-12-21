//! Arithmetic soundness: every private arithmetic node stays inside the
//! signed 64-bit range on the declared domain, so no evaluator can wrap,
//! trap or abort, and no run-time failure can become an observation.
//! A node that an assumption depends on may only rely on the assumptions
//! declared before that one, because inputs outside the domain still run
//! the assumption test itself.
use super::{solve, sort, term, Result, Ty};
use crate::{is_arithmetic, Inst};
use std::fmt::Write as _;

const MIN: i128 = i64::MIN as i128;
const MAX: i128 = i64::MAX as i128;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Interval {
    lo: i128,
    hi: i128,
}

impl Interval {
    const FULL: Self = Self { lo: MIN, hi: MAX };

    fn fits(self) -> bool {
        MIN <= self.lo && self.hi <= MAX
    }

    fn hull(self, other: Self) -> Self {
        Self {
            lo: self.lo.min(other.lo),
            hi: self.hi.max(other.hi),
        }
    }
}

// Top-level conjuncts of the assumptions, in declaration order. The first
// false conjunct is evaluated exactly, so a later one may rely on it.
fn conjuncts(code: &[Inst], assumptions: &[usize]) -> Vec<usize> {
    fn split(code: &[Inst], r: usize, out: &mut Vec<usize>) {
        if code[r].op == "&&" {
            for &a in &code[r].args {
                split(code, a, out);
            }
        } else {
            out.push(r);
        }
    }
    let mut out = Vec::new();
    for &a in assumptions {
        split(code, a, &mut out);
    }
    out
}

// Index of the first fact whose definition reads each register.
// Registers outside every fact may rely on all of them.
fn assumption_limits(code: &[Inst], assumptions: &[usize]) -> Vec<usize> {
    let mut limit = vec![assumptions.len(); code.len()];
    for (k, &root) in assumptions.iter().enumerate().rev() {
        let mut stack = vec![root];
        while let Some(r) = stack.pop() {
            if limit[r] > k || r == root {
                limit[r] = limit[r].min(k);
                stack.extend_from_slice(&code[r].args);
            }
        }
    }
    limit
}

fn literal(code: &[Inst], id: usize) -> Option<i128> {
    code[id]
        .op
        .strip_prefix("const ")
        .and_then(|raw| raw.parse::<i64>().ok())
        .map(i128::from)
}

// Bounds on one input from top-level conjuncts comparing it with a literal.
fn tighten(code: &[Inst], fact: usize, bounds: &mut [Interval]) {
    let inst = &code[fact];
    if inst.op == "&&" {
        for &arg in &inst.args {
            tighten(code, arg, bounds);
        }
        return;
    }
    let Some((op, [a, b])) = inst.ordered_operands() else {
        if let ("==", &[a, b]) = (inst.op.as_str(), inst.args.as_slice()) {
            for (x, y) in [(a, b), (b, a)] {
                if let (true, Some(k)) = (code[x].op.starts_with("input "), literal(code, y)) {
                    bounds[x] = Interval {
                        lo: bounds[x].lo.max(k),
                        hi: bounds[x].hi.min(k),
                    };
                }
            }
        }
        return;
    };
    // op is ">" or ">=", meaning a > b or a >= b.
    let strict = i128::from(op == ">");
    if let (true, Some(k)) = (code[a].op.starts_with("input "), literal(code, b)) {
        bounds[a].lo = bounds[a].lo.max(k + strict);
    }
    if let (true, Some(k)) = (code[b].op.starts_with("input "), literal(code, a)) {
        bounds[b].hi = bounds[b].hi.min(k - strict);
    }
}

fn floor_div(x: i128, k: i128) -> i128 {
    x.div_euclid(k)
}

// Interval evaluation with saturating i128 endpoints. A result that
// leaves the i64 range is reported by the caller, never clamped.
fn intervals(code: &[Inst], bounds: &[Interval]) -> Vec<Option<Interval>> {
    let mut out: Vec<Option<Interval>> = vec![None; code.len()];
    for (r, inst) in code.iter().enumerate() {
        if inst.ty != Ty::Int {
            continue;
        }
        let arg = |i: usize| out[inst.args[i]];
        out[r] = if let Some(k) = literal(code, r) {
            Some(Interval { lo: k, hi: k })
        } else if inst.op.starts_with("input ") {
            Some(bounds[r])
        } else {
            match inst.op.as_str() {
                "select" => arg(1).zip(arg(2)).map(|(a, b)| a.hull(b)),
                "+" => arg(0).zip(arg(1)).map(|(a, b)| Interval {
                    lo: a.lo.saturating_add(b.lo),
                    hi: a.hi.saturating_add(b.hi),
                }),
                "-" => arg(0).zip(arg(1)).map(|(a, b)| Interval {
                    lo: a.lo.saturating_sub(b.hi),
                    hi: a.hi.saturating_sub(b.lo),
                }),
                "*" => arg(0).zip(arg(1)).map(|(a, b)| {
                    let products = [
                        a.lo.saturating_mul(b.lo),
                        a.lo.saturating_mul(b.hi),
                        a.hi.saturating_mul(b.lo),
                        a.hi.saturating_mul(b.hi),
                    ];
                    Interval {
                        lo: *products.iter().min().unwrap(),
                        hi: *products.iter().max().unwrap(),
                    }
                }),
                "/" => arg(0)
                    .zip(literal(code, inst.args[1]))
                    .map(|(a, k)| Interval {
                        lo: floor_div(a.lo, k),
                        hi: floor_div(a.hi, k),
                    }),
                "min" => arg(0).zip(arg(1)).map(|(a, b)| Interval {
                    lo: a.lo.min(b.lo),
                    hi: a.hi.min(b.hi),
                }),
                "max" => arg(0).zip(arg(1)).map(|(a, b)| Interval {
                    lo: a.lo.max(b.lo),
                    hi: a.hi.max(b.hi),
                }),
                _ => None,
            }
        };
    }
    out
}

fn proven_by_intervals(
    code: &[Inst],
    inputs: &[usize],
    assumptions: &[usize],
    limit: usize,
    target: usize,
) -> bool {
    let mut bounds = vec![Interval::FULL; code.len()];
    for &fact in &assumptions[..limit] {
        tighten(code, fact, &mut bounds);
    }
    if inputs.iter().any(|&r| bounds[r].lo > bounds[r].hi) {
        return false;
    }
    intervals(code, &bounds)[target].is_some_and(Interval::fits)
}

fn reg(r: usize) -> String {
    format!("r{r}")
}

fn definitions(code: &[Inst], live: &[bool]) -> String {
    let mut smt = String::new();
    for (r, inst) in code.iter().enumerate() {
        if !live[r] {
            continue;
        }
        let ty = sort(inst.ty);
        if inst.op.starts_with("input ") {
            writeln!(smt, "(declare-const {} {ty})", reg(r)).unwrap();
            if inst.ty == Ty::Int {
                writeln!(
                    smt,
                    "(assert (<= (- 9223372036854775808) {} 9223372036854775807))",
                    reg(r)
                )
                .unwrap();
            }
        } else {
            let rhs = term(&inst.op, |n| reg(inst.args[n]));
            writeln!(smt, "(define-fun {} () {ty} {rhs})", reg(r)).unwrap();
        }
    }
    smt
}

fn close(code: &[Inst], roots: impl Iterator<Item = usize>) -> Vec<bool> {
    let mut live = vec![false; code.len()];
    for r in roots {
        live[r] = true;
    }
    for r in (0..code.len()).rev() {
        if live[r] {
            for &a in &code[r].args {
                live[a] = true;
            }
        }
    }
    live
}

fn obligation(assumptions: &[usize], limit: usize, target: usize) -> String {
    let facts: Vec<String> = assumptions[..limit].iter().map(|&a| reg(a)).collect();
    format!(
        "(and {} (not (<= (- 9223372036854775808) {} 9223372036854775807)))",
        if facts.is_empty() {
            "true".into()
        } else {
            format!("(and {})", facts.join(" "))
        },
        reg(target)
    )
}

fn describe(code: &[Inst], target: usize, witness: &str) -> String {
    let inst = &code[target];
    format!(
        "{}:1: '{}' may overflow 64-bit integers on the declared domain; add assumptions that bound its operands (witness {})",
        inst.at,
        inst.op,
        witness.split_whitespace().collect::<Vec<_>>().join(" ")
    )
}

/// Prove that arithmetic nodes from `from` onward never leave the i64
/// range. Interval reasoning settles most nodes without a solver; the
/// rest go to Z3. Unknown or a counterexample rejects the program.
pub(crate) fn check_overflow(
    code: &[Inst],
    inputs: &[usize],
    assumptions: &[usize],
    from: usize,
) -> Result<()> {
    let targets: Vec<usize> = (from..code.len())
        .filter(|&r| is_arithmetic(&code[r].op))
        .collect();
    if targets.is_empty() {
        return Ok(());
    }
    let facts = conjuncts(code, assumptions);
    let assumptions = facts.as_slice();
    let limits = assumption_limits(code, assumptions);
    let pending: Vec<usize> = targets
        .into_iter()
        .filter(|&t| !proven_by_intervals(code, inputs, assumptions, limits[t], t))
        .collect();
    if pending.is_empty() {
        return Ok(());
    }
    let live = close(
        code,
        pending.iter().copied().chain(assumptions.iter().copied()),
    );
    let mut smt = String::from("(set-option :timeout 5000)\n");
    smt.push_str(&definitions(code, &live));
    for &t in &pending {
        writeln!(
            smt,
            "(push 1)\n(assert {})\n(check-sat)\n(pop 1)",
            obligation(assumptions, limits[t], t)
        )
        .unwrap();
    }
    let response = solve(&smt)?;
    let answers: Vec<&str> = response.lines().collect();
    if answers.len() != pending.len() {
        return Err("incomplete or extra solver answers in the overflow check".into());
    }
    for (&t, answer) in pending.iter().zip(&answers) {
        match *answer {
            "unsat" => {}
            "sat" => {
                let names: Vec<String> = inputs
                    .iter()
                    .filter(|&&r| live[r] && code[r].ty == Ty::Int)
                    .map(|&r| reg(r))
                    .collect();
                let mut query = String::from("(set-option :timeout 5000)\n");
                query.push_str(&definitions(code, &live));
                writeln!(
                    query,
                    "(assert {})\n(check-sat)",
                    obligation(assumptions, limits[t], t)
                )
                .unwrap();
                if !names.is_empty() {
                    writeln!(query, "(get-value ({}))", names.join(" ")).unwrap();
                }
                let model = solve(&query).unwrap_or_default();
                let mut witness = model.lines().skip(1).collect::<Vec<_>>().join(" ");
                for &r in inputs {
                    if let Some(name) = code[r].op.strip_prefix("input ") {
                        witness = witness.replace(&format!("({} ", reg(r)), &format!("({name} "));
                    }
                }
                return Err(describe(code, t, &witness));
            }
            "unknown" => {
                return Err(format!(
                    "{}:1: INCONCLUSIVE: could not prove '{}' stays within 64-bit integers",
                    code[t].at, code[t].op
                ))
            }
            _ => return Err("unexpected solver response in the overflow check".into()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code_of(policy: &str) -> (Vec<Inst>, Vec<usize>, Vec<usize>) {
        let (program, policy) = crate::policy::parse(policy).unwrap_or_else(|e| panic!("{e}"));
        (program.code, policy.inputs, policy.assumptions)
    }

    #[test]
    fn bounded_sums_are_proven_without_a_solver() {
        let (code, inputs, assumptions) =
            code_of("input a: Int; input b: Int; assume a >= 0 && a <= 1000000; assume 0 <= b && b <= 1000000; observer r budget 64; allow r a + b;");
        let limits = assumption_limits(&code, &assumptions);
        let sum = code.iter().position(|i| i.op == "+").unwrap();
        assert!(proven_by_intervals(
            &code,
            &inputs,
            &assumptions,
            limits[sum],
            sum
        ));
    }

    #[test]
    fn an_assumption_cannot_rely_on_itself_or_later_assumptions() {
        let (code, _, assumptions) =
            code_of("input a: Int; input b: Int; assume a + b <= 10; assume a >= 0 && a <= 5 && b >= 0 && b <= 5; observer r budget 1; allow r a >= 1;");
        let facts = conjuncts(&code, &assumptions);
        assert_eq!(facts.len(), 5);
        let limits = assumption_limits(&code, &facts);
        let sum = code.iter().position(|i| i.op == "+").unwrap();
        assert_eq!(limits[sum], 0);
    }

    #[test]
    fn floor_division_rounds_toward_negative_infinity() {
        assert_eq!(floor_div(-7, 2), -4);
        assert_eq!(floor_div(7, 2), 3);
        assert_eq!(floor_div(-8, 2), -4);
    }
}
