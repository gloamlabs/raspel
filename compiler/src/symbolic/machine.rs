//! The symbolic world computes in Z with signed i64 inputs. Before using
//! those terms for a machine proof, rule out an out-of-range intermediate
//! anywhere in the eager SSA graph, including discarded and masked values.
use super::{reg, Policy, Problem, Result};

impl Problem<'_> {
    pub(super) fn machine_safe(&self) -> Result<bool> {
        if !self.program.has_arithmetic() {
            return Ok(true);
        }
        let domain = self.dependencies(std::iter::empty());
        let mut checks = [Vec::new(), Vec::new()];
        for (r, inst) in self.program.code.iter().enumerate() {
            if inst.arithmetic() {
                checks[usize::from(!domain[r])].push(r);
            }
        }
        // A predicate that overflows cannot certify its own domain. Its
        // dependencies have to be total even for inputs we will reject.
        let raw = Policy {
            inputs: self.policy.inputs.clone(),
            ..Policy::default()
        };
        let validator = Problem {
            policy: &raw,
            ..*self
        };
        for (proof, roots, phase) in [
            (&validator, &checks[0], "input validation"),
            (self, &checks[1], "policy or program"),
        ] {
            if roots.is_empty() {
                continue;
            }
            let live = proof.dependencies(roots.iter());
            let mut safe = Vec::with_capacity(roots.len());
            for &r in roots {
                safe.push(format!(
                    "(<= (- 9223372036854775808) {} 9223372036854775807)",
                    reg(0, r)
                ));
            }
            let bad = format!("(not {})", super::and(safe));
            // A single existential counterexample rejects the entire build.
            // No exception, model or output depends on the actual inputs.
            if proof.query(1, vec![bad], false, &live)?.is_some() {
                if let Some(log) = self.output {
                    log(format!("DENY | possible signed 64-bit overflow in {phase}"));
                }
                return Ok(false);
            }
        }
        Ok(true)
    }
}
