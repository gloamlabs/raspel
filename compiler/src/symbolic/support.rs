//! Construct a matching execution for preservation by combining inputs
//! from two legal worlds. A failed construction still needs the exact query.
use super::{Pair, Problem, Scope, Values};

impl Problem<'_> {
    // Return true for targets that may depend on the observed world's
    // inputs. False proves support for that target within this baseline.
    pub(super) fn needs_support_query(&self, scope: &Scope, values: &Values) -> Vec<bool> {
        let code = &self.program.code;
        let mut observed = vec![false; code.len()];
        let baseline = Pair {
            baseline: &scope.known,
            given: &[],
            observed: &scope.trace,
        };
        if baseline.determined(self.program, values) {
            // The candidate world already has the required transcript.
            return observed;
        }

        // A directly known input agrees in both worlds. Knowing a derived
        // fact does not justify treating its operands as fixed.
        let mut fixed = vec![false; code.len()];
        for &r in &scope.known {
            fixed[r] = code[r].op.starts_with("input ");
        }

        // For every assumption and baseline expression, keep all of its
        // varying inputs on the same side. Add reverse edges only within
        // those dependency graphs. The ordinary operand edges go down.
        let mut required = vec![false; code.len()];
        let mut constrained = vec![false; code.len()];
        for &r in &self.policy.assumptions {
            required[r] = true;
        }
        for &r in &scope.known {
            constrained[r] = true;
        }
        let mut users = vec![Vec::new(); code.len()];
        for (r, inst) in code.iter().enumerate().rev() {
            // Split only conjunctions required to be true. A conjunction
            // used as a value (including a known fact) still couples its
            // operands, even if it also appears as an assumption.
            if required[r] && inst.op == "&&" {
                for &arg in &inst.args {
                    required[arg] = true;
                }
            } else if required[r] {
                constrained[r] = true;
            }
            if constrained[r] {
                for &arg in &inst.args {
                    constrained[arg] = true;
                    users[arg].push(r);
                }
            }
        }

        // Copy the entire trace (including presence) from x. Close over
        // constraints transitively. Take every other input from y.
        let mut pending = scope.trace.clone();
        while let Some(r) = pending.pop() {
            if observed[r] || fixed[r] || code[r].op.starts_with("const ") {
                continue;
            }
            observed[r] = true;
            pending.extend_from_slice(&code[r].args);
            pending.extend_from_slice(&users[r]);
        }

        // The constructed world now agrees on every baseline result.
        // Its exact value may be reused, but never infer its operands.
        for &r in &scope.known {
            fixed[values.number(r)] = true;
        }
        for (r, inst) in code.iter().enumerate() {
            if fixed[values.number(r)] {
                observed[r] = false;
            } else if !inst.args.is_empty() {
                observed[r] = inst.args.iter().any(|&arg| observed[arg]);
            }
        }
        observed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parser, policy::Policy};

    #[test]
    fn every_constructive_proof_has_a_matching_row() {
        let program = parser(
            "input x: Bool; input y: Bool; input z: Bool;
             reveal x to r; reveal y to r; reveal z to r;
             reveal x == y to r; reveal y == z to r; reveal x || z to r;",
        )
        .unwrap()
        .program()
        .unwrap();
        let values = Values::new(&program);
        let ids = |mask: usize| {
            program
                .releases
                .iter()
                .enumerate()
                .filter(|(i, _)| mask & (1 << i) != 0)
                .map(|(_, slot)| slot.reg)
                .collect::<Vec<_>>()
        };
        // Independent truth table. Each row packs all six expressions.
        let rows: Vec<_> = (0usize..8)
            .map(|row| {
                let (x, y, z) = (row & 1, row >> 1 & 1, row >> 2 & 1);
                row | (usize::from(x == y) << 3) | (usize::from(y == z) << 4) | ((x | z) << 5)
            })
            .collect();
        for domain in (0..64).step_by(8) {
            let legal: Vec<_> = rows
                .iter()
                .copied()
                .filter(|row| row & domain == domain)
                .collect();
            let policy = Policy {
                inputs: ids(7),
                assumptions: ids(domain),
                ..Policy::default()
            };
            let problem = Problem {
                program: &program,
                policy: &policy,
                math_int: false,
                verbose: false,
            };
            for base in 0..64 {
                for trace in 0..64 {
                    let mut scope = Scope::default();
                    scope.known = ids(base);
                    scope.trace = ids(trace);
                    let needs = problem.needs_support_query(&scope, &values);
                    for (i, slot) in program.releases.iter().enumerate() {
                        if needs[slot.reg] {
                            continue;
                        }
                        for &x in &legal {
                            for &y in &legal {
                                if (x ^ y) & base == 0 {
                                    assert!(
                                        legal.iter().any(|&z| (x ^ z) & (base | trace) == 0
                                            && (y ^ z) & (1 << i) == 0),
                                        "domain={domain} base={base} trace={trace} target={i}"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
