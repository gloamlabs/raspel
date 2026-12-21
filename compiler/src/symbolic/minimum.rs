//! Lower bound the number of distinct target values in every reachable
//! (baseline, transcript) cell. Different assignments can have the same target.
use super::{and, equal, reg, sort, Problem, Result, Scope, Ty};
use crate::{
    eval::{eval, Value},
    policy::Minimum,
};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
struct Support<'a> {
    labels: HashSet<Value<'a>>,
    varying: u128,
}

impl Problem<'_> {
    pub(super) fn retain(&self, scope: &Scope, rule: &Minimum) -> Result<bool> {
        let view: Vec<_> = scope.known.iter().chain(&scope.trace).copied().collect();
        let required = rule.count;
        let target = rule.target;
        let exact = self.interval_min(&view, target)?;
        let allowed = match exact {
            Some(n) => n >= u128::from(required),
            None if required == 1 => true,
            None if self.program.code[target].ty == Ty::Bool && required > 2 => false,
            None => !self.cover_exists(&view, target, required)?,
        };
        if self.verbose {
            let verdict = if allowed { "PASS" } else { "DENY" };
            let detail = match exact {
                Some(n) => format!("minimum={n}"),
                None if allowed => format!("minimum>={required}"),
                None => format!("minimum<{required}"),
            };
            super::say(format!(
                "{verdict} {} | retain {required} values | {detail} (policy line {})",
                scope.name, rule.line
            ));
        }
        Ok(allowed)
    }

    // The language has no arithmetic. Between consecutive integer literals,
    // every expression is constant or the original input x. Comparisons are
    // constant on each open gap. Isolate each literal as its own singleton.
    // Two endpoints therefore identify both kinds without enumerating x.
    fn interval_min(&self, view: &[usize], target: usize) -> Result<Option<u128>> {
        let code = &self.program.code;
        if self.math_int {
            return Ok(None);
        }
        // Separate independent inputs when neither a domain constraint
        // nor a view column joins them to the protected input. The domain
        // was already proved nonempty. Every independent tuple of views
        // therefore admits the same set of protected values.
        let mut needed = vec![false; code.len()];
        needed[target] = true;
        for (i, inst) in code.iter().enumerate().rev() {
            if needed[i] {
                for &arg in &inst.args {
                    needed[arg] = true;
                }
            }
        }
        let mut inputs = self.policy.inputs.iter().copied().filter(|&r| needed[r]);
        let Some(input) = inputs.next() else {
            return Ok(Some(1));
        };
        if inputs.next().is_some() || code[input].ty != Ty::Int {
            return Ok(None);
        }
        let mut deps = vec![0u8; code.len()];
        for (i, inst) in code.iter().enumerate() {
            if inst.op.starts_with("input ") {
                deps[i] = if i == input { 1 } else { 2 };
            } else {
                deps[i] = inst.args.iter().fold(0, |acc, &r| acc | deps[r]);
            }
        }
        if view
            .iter()
            .chain(&self.policy.assumptions)
            .any(|&r| deps[r] == 3)
        {
            return Ok(None);
        }
        let view: Vec<_> = view.iter().copied().filter(|&r| deps[r] == 1).collect();
        let assumptions: Vec<_> = self
            .policy
            .assumptions
            .iter()
            .copied()
            .filter(|&r| deps[r] == 1)
            .collect();
        for &r in view.iter().chain(&assumptions) {
            needed[r] = true;
        }
        let mut cuts = vec![i128::from(i64::MIN), i128::from(i64::MAX) + 1];
        for (i, inst) in code.iter().enumerate().rev() {
            if !needed[i] {
                continue;
            }
            // New language operators must establish the interval lemma
            // before they can use this fast path.
            if i != input
                && !inst.op.starts_with("const ")
                && !matches!(
                    inst.op.as_str(),
                    "select" | "!" | "&&" | "||" | "==" | "!=" | "<" | "<=" | ">" | ">="
                )
            {
                return Ok(None);
            }
            for &arg in &inst.args {
                needed[arg] = true;
            }
            if inst.ty == Ty::Int {
                if let Some(raw) = inst.op.strip_prefix("const ") {
                    let x = raw
                        .parse::<i64>()
                        .map(i128::from)
                        .map_err(|_| "invalid integer literal")?;
                    cuts.extend([x, x + 1]);
                }
            }
        }
        cuts.sort_unstable();
        cuts.dedup();
        // Bound the cost of this optional decision procedure. Fall back to
        // the quantified query on large graphs, never to sampling.
        if cuts.len().saturating_mul(code.len() + view.len()) > 2_000_000 {
            return Ok(None);
        }
        let row = |x| -> Result<_> {
            let mut regs = Vec::with_capacity(code.len());
            for (id, inst) in code.iter().enumerate() {
                // Preserve register positions outside the closed slice.
                regs.push(if !needed[id] {
                    Value::Bool(false)
                } else if id == input {
                    Value::Int(x)
                } else {
                    eval(inst, &regs)?
                });
            }
            if assumptions.iter().any(|&id| regs[id] != Value::Bool(true)) {
                return Ok(None);
            }
            let key: Vec<_> = view.iter().map(|&i| regs[i]).collect();
            Ok(Some((key, regs[target])))
        };
        let mut cells: HashMap<_, Support<'_>> = HashMap::new();
        for pair in cuts.windows(2) {
            let Some((key, left)) = row(pair[0] as i64)? else {
                continue;
            };
            let Some((end, right)) = row((pair[1] - 1) as i64)? else {
                return Err("inconsistent interval domain".into());
            };
            if key != end {
                // An observed column equals x on this gap. No other input
                // can yield that nonliteral value in the same column.
                return Ok(Some(1));
            }
            let cell = cells.entry(key).or_default();
            if left == right {
                cell.labels.insert(left);
            } else {
                // Disjoint open gaps contain no literal and no singleton.
                cell.varying += (pair[1] - pair[0]) as u128;
            }
        }
        cells
            .values()
            .map(|cell| cell.varying + cell.labels.len() as u128)
            .min()
            .map(Some)
            .ok_or_else(|| "empty input domain".into())
    }

    // A bad cell has a representative x and a cover by k-1 labels. Fix
    // the first label to target(x). The others may repeat or be unused.
    // Every legal y matching x's view must have a label in the cover.
    fn cover_exists(&self, view: &[usize], target: usize, k: u32) -> Result<bool> {
        if k > 64 {
            return Err(
                "INCONCLUSIVE: retain above 64 requires a separable signed-Int interval proof"
                    .into(),
            );
        }
        let live = self.dependencies(view.iter().chain([&target]));
        let (vars, mut constraints) = self.world(1, true, &live);
        constraints.push(equal(view, 0, 1));
        let ty = self.program.code[target].ty;
        let sort = if ty == Ty::Text && self.closed_text() {
            "Int"
        } else {
            sort(ty)
        };
        let mut labels = vec![reg(0, target)];
        let mut binders = String::new();
        for i in 2..k {
            binders.push_str(&format!("(label{i} {sort}) "));
            labels.push(format!("label{i}"));
        }
        let matches = labels
            .iter()
            .map(|label| format!("(= {} {label})", reg(1, target)))
            .collect::<Vec<_>>()
            .join(" ");
        let mut cover = format!("(forall ({vars}) (=> {} (or {matches})))", and(constraints));
        if !binders.is_empty() {
            cover = format!("(exists ({binders}) {cover})");
        }
        Ok(self.query(1, vec![cover], false, &live)?.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parser, policy};

    #[test]
    fn exact_minimum_matches_duplicate_targets_across_gaps_and_masked_slots() -> Result<()> {
        // The direct oracle knows nothing about SSA, cuts or the solver.
        for pivot in 0..=10 {
            for price in 0..=10 {
                for guard in 0..=10 {
                    let rules = format!(
                        "input x: Int; input other: Bool;
                        assume x >= 0 && x < 10 && x != 4;
                        observer a budget 4; knows a other; knows a x < 8;
                        let label = if x < {pivot} {{ 7 }} else {{ x }};
                        retain a 2 values of label;"
                    );
                    let src = format!("input x: Int; reveal x >= {price} to a when x >= {guard};");
                    let (mut graph, mut policy) = policy::parse(&rules)?;
                    policy.link(&mut graph, parser(&src)?.program()?)?;
                    let problem = Problem {
                        program: &graph,
                        policy: &policy,
                        math_int: false,
                        verbose: false,
                    };
                    let scope = &policy.scopes[0];
                    let cols: Vec<_> = scope.known.iter().chain(&scope.trace).copied().collect();
                    let actual = problem.interval_min(&cols, scope.minimums[0].target)?;
                    let mut groups = HashMap::new();
                    for x in (0..10).filter(|&x| x != 4) {
                        for other in [false, true] {
                            let observed = (other, x < 8, (x >= guard).then_some(x >= price));
                            groups
                                .entry(observed)
                                .or_insert_with(HashSet::new)
                                .insert(if x < pivot { 7 } else { x });
                        }
                    }
                    let expected = groups.values().map(|v| v.len() as u128).min();
                    assert_eq!(actual, expected, "{rules} {src}");
                }
            }
        }
        Ok(())
    }
}
