//! Solver-free decisions for linear disclosures over mathematical integers.
//!
//! When every observed, known, permitted and protected value is an integer
//! linear form of unconstrained Int inputs, the questions the symbolic
//! checker asks have exact linear-algebra answers:
//!
//! - Authority: a trace form t is determined by the permitted and known
//!   forms M exactly when t lies in the rational row space of M. If it does
//!   not, some integer kernel vector d of M has t·d != 0, and the worlds 0
//!   and d agree on M but not on t.
//! - Minimum support: within one view (known and trace forms V), a target
//!   s either is constant (s in the row space of V) or changes along an
//!   integer kernel direction d of V, so x + m·d for every integer m gives
//!   infinitely many values. `retain k` therefore holds iff k <= 1 or s is
//!   outside the row space of V.
//!
//! Constants shift a class without changing which worlds share it, so only
//! the coefficients matter. Anything outside this fragment (assumptions,
//! guards, budgets, preserve rules, capabilities, non-linear operators,
//! Bool or Text values) returns `None` and the caller asks Z3 as before.
//! Arithmetic overflow in the elimination also returns `None`.
use super::Result;
use crate::{
    policy::{Policy, Scope},
    Program, Ty,
};
use std::collections::HashMap;

type Form = Vec<i128>;

struct Forms<'a> {
    program: &'a Program,
    index: HashMap<usize, usize>,
    cache: HashMap<usize, Option<Form>>,
}

impl<'a> Forms<'a> {
    fn new(program: &'a Program, policy: &Policy) -> Self {
        let index = policy
            .inputs
            .iter()
            .enumerate()
            .map(|(i, &r)| (r, i))
            .collect();
        Self {
            program,
            index,
            cache: HashMap::new(),
        }
    }

    fn literal(&self, r: usize) -> Option<i128> {
        let raw = self.program.code[r].op.strip_prefix("const ")?;
        raw.parse::<i64>().ok().map(i128::from)
    }

    // Integer coefficients of a register over the inputs, or None outside
    // the linear Int fragment. Definitions come before uses, so recursion
    // depth is bounded by the expression nesting limit.
    fn form(&mut self, r: usize) -> Option<Form> {
        if let Some(known) = self.cache.get(&r) {
            return known.clone();
        }
        let inst = &self.program.code[r];
        let width = self.index.len();
        let form = if inst.ty != Ty::Int {
            None
        } else if inst.op.starts_with("input ") {
            self.index.get(&r).map(|&i| {
                let mut f = vec![0; width];
                f[i] = 1;
                f
            })
        } else if self.literal(r).is_some() {
            Some(vec![0; width])
        } else {
            match (inst.op.as_str(), inst.args.as_slice()) {
                ("+" | "-", &[a, b]) => {
                    let negate = inst.op == "-";
                    match (self.form(a), self.form(b)) {
                        (Some(x), Some(y)) => x
                            .iter()
                            .zip(&y)
                            .map(|(&p, &q)| {
                                if negate {
                                    p.checked_sub(q)
                                } else {
                                    p.checked_add(q)
                                }
                            })
                            .collect(),
                        _ => None,
                    }
                }
                ("*", &[a, b]) => {
                    let (scale, other) = match (self.literal(a), self.literal(b)) {
                        (Some(k), _) => (k, b),
                        (None, Some(k)) => (k, a),
                        (None, None) => return self.remember(r, None),
                    };
                    self.form(other)
                        .and_then(|f| f.iter().map(|&c| c.checked_mul(scale)).collect())
                }
                _ => None,
            }
        };
        self.remember(r, form)
    }

    fn remember(&mut self, r: usize, form: Option<Form>) -> Option<Form> {
        self.cache.insert(r, form.clone());
        form
    }

    fn all(&mut self, regs: &[usize]) -> Option<Vec<Form>> {
        regs.iter().map(|&r| self.form(r)).collect()
    }
}

fn gcd(mut a: i128, mut b: i128) -> i128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.abs()
}

// Row echelon form over the integers with gcd normalisation. None on
// overflow; the caller then falls back to the solver.
struct Echelon {
    rows: Vec<(usize, Form)>,
}

impl Echelon {
    fn new(forms: &[Form]) -> Option<Self> {
        let mut basis = Self { rows: Vec::new() };
        for f in forms {
            basis.insert(f.clone())?;
        }
        Some(basis)
    }

    // Reduce v against the basis; returns the residue.
    fn reduce(&self, mut v: Form) -> Option<Form> {
        for (pivot, row) in &self.rows {
            let (a, b) = (row[*pivot], v[*pivot]);
            if b == 0 {
                continue;
            }
            let g = gcd(a, b);
            let (ra, rb) = (a / g, b / g);
            for (x, &y) in v.iter_mut().zip(row) {
                *x = x.checked_mul(ra)?.checked_sub(y.checked_mul(rb)?)?;
            }
            let g = v.iter().fold(0, |acc, &x| gcd(acc, x));
            if g > 1 {
                v.iter_mut().for_each(|x| *x /= g);
            }
        }
        Some(v)
    }

    fn insert(&mut self, v: Form) -> Option<()> {
        let residue = self.reduce(v)?;
        if let Some(pivot) = residue.iter().position(|&c| c != 0) {
            self.rows.push((pivot, residue));
        }
        Some(())
    }

    // Some(None) when v is in the row space, else Some(Some(d)) with an
    // integer vector d in the kernel of the basis and v·d != 0.
    fn separating(&self, v: &Form) -> Option<Option<Form>> {
        let residue = self.reduce(v.clone())?;
        if residue.iter().all(|&c| c == 0) {
            return Some(None);
        }
        Some(Some(self.kernel_witness(&residue)?))
    }

    // Find integer d with every basis row ⊥ d and residue·d != 0. Free
    // coordinates are the non-pivot columns; back-substitute the pivots.
    fn kernel_witness(&self, residue: &Form) -> Option<Form> {
        let n = residue.len();
        let pivots: Vec<usize> = self.rows.iter().map(|(p, _)| *p).collect();
        let free: Vec<usize> = (0..n).filter(|c| !pivots.contains(c)).collect();
        for &f in &free {
            if let Some(d) = self.kernel_vector(f, n) {
                let dot = residue
                    .iter()
                    .zip(&d)
                    .try_fold(0i128, |acc, (&a, &b)| acc.checked_add(a.checked_mul(b)?))?;
                if dot != 0 {
                    return Some(d);
                }
            }
        }
        None
    }

    // Kernel vector with free coordinate `f` set to a common multiple and
    // other free coordinates zero, solved in reverse pivot order.
    fn kernel_vector(&self, f: usize, n: usize) -> Option<Form> {
        let mut num: Vec<i128> = vec![0; n];
        num[f] = 1;
        for (pivot, row) in self.rows.iter().rev() {
            let mut sum: i128 = 0;
            for (c, &coef) in row.iter().enumerate() {
                if c != *pivot && coef != 0 {
                    sum = sum.checked_add(coef.checked_mul(num[c])?)?;
                }
            }
            let a = row[*pivot];
            let g = gcd(a, sum).max(1);
            let scale = a.abs() / g;
            if scale > 1 {
                num.iter_mut().try_for_each(|x| {
                    *x = x.checked_mul(scale)?;
                    Some(())
                })?;
                sum = sum.checked_mul(scale)?;
            }
            num[*pivot] = (-sum).checked_div(a)?;
        }
        Some(num)
    }
}

fn describe(policy: &Policy, program: &Program, d: &Form) -> String {
    let names: Vec<String> = policy
        .inputs
        .iter()
        .zip(d)
        .map(|(&r, &c)| {
            let name = program.code[r].op.strip_prefix("input ").unwrap_or("?");
            format!("({name} {c})")
        })
        .collect();
    format!("(worlds differ by {})", names.join(" "))
}

fn supported(policy: &Policy, scope: &Scope) -> bool {
    scope.unlimited
        && scope.protected.is_empty()
        && scope.gates.is_empty()
        && scope.target.is_none()
        && policy.assumptions.is_empty()
}

/// Decide the whole policy without a solver, or return None to defer.
pub(super) fn decide(program: &Program, policy: &Policy, verbose: bool) -> Result<Option<bool>> {
    if policy.scopes.is_empty() || !policy.scopes.iter().all(|s| supported(policy, s)) {
        return Ok(None);
    }
    if program
        .releases
        .iter()
        .any(|e| e.enabled.is_some() || e.request || e.emit)
    {
        return Ok(None);
    }
    let mut forms = Forms::new(program, policy);
    struct Plan {
        view: Vec<Form>,
        permission: Vec<Form>,
        trace: Vec<Form>,
        minimums: Vec<(Form, u32, usize)>,
    }
    let mut plans = Vec::with_capacity(policy.scopes.len());
    for s in &policy.scopes {
        let (Some(known), Some(allowed), Some(trace)) = (
            forms.all(&s.known),
            forms.all(&s.allowed),
            forms.all(&s.trace),
        ) else {
            return Ok(None);
        };
        let mut minimums = Vec::new();
        for m in &s.minimums {
            let Some(f) = forms.form(m.target) else {
                return Ok(None);
            };
            minimums.push((f, m.count, m.line));
        }
        let mut permission = known.clone();
        permission.extend(allowed);
        let mut view = known;
        view.extend(trace.iter().cloned());
        plans.push(Plan {
            view,
            permission,
            trace,
            minimums,
        });
    }
    let say = |line: String| {
        if verbose {
            println!("{line}");
        }
    };
    // Same order as the solver path: scopes with a trace, then idle scopes.
    let order = policy
        .scopes
        .iter()
        .zip(&plans)
        .filter(|(s, _)| !s.trace.is_empty())
        .chain(
            policy
                .scopes
                .iter()
                .zip(&plans)
                .filter(|(s, _)| s.trace.is_empty()),
        );
    for (s, plan) in order {
        if !s.trace.is_empty() {
            let Some(permitted) = Echelon::new(&plan.permission) else {
                return Ok(None);
            };
            for t in &plan.trace {
                match permitted.separating(t) {
                    None => return Ok(None),
                    Some(None) => {}
                    Some(Some(d)) => {
                        say(format!(
                            "DENY {} | authority: same baseline and permission, different outputs\n{}",
                            s.name,
                            describe(policy, program, &d)
                        ));
                        return Ok(Some(false));
                    }
                }
            }
        }
        let Some(view) = Echelon::new(&plan.view) else {
            return Ok(None);
        };
        for (target, count, line) in &plan.minimums {
            let varies = match view.separating(target) {
                None => return Ok(None),
                Some(witness) => witness.is_some(),
            };
            let allowed = *count <= 1 || varies;
            let detail = if varies {
                format!("minimum>={count}")
            } else {
                format!("minimum<{count}")
            };
            say(format!(
                "{} {} | retain {count} values | {detail} (policy line {line})",
                if allowed { "PASS" } else { "DENY" },
                s.name
            ));
            if !allowed {
                return Ok(Some(false));
            }
        }
        if !s.trace.is_empty() {
            say(format!(
                "PASS {} | releases={} | no budget cap | protected=0",
                s.name,
                s.trace.len()
            ));
        }
    }
    say(format!(
        "VERIFIED | {} inputs | mathematical integers | all declared scopes | linear, no solver",
        policy.inputs.len()
    ));
    Ok(Some(true))
}

#[cfg(test)]
mod tests {
    use super::super::{verify, LINEAR};
    use crate::{parser, policy};

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> usize {
            (self.next() % n) as usize
        }
    }

    fn form(g: &mut Rng, inputs: &[&str]) -> String {
        let mut terms: Vec<String> = Vec::new();
        for name in inputs {
            let c = g.below(7) as i64 - 3;
            if c != 0 && g.below(3) != 0 {
                terms.push(format!("{name} * {c}"));
            }
        }
        terms.push(format!("{}", g.below(9) as i64 - 4));
        terms.join(" + ")
    }

    fn verdict(rules: &str, source: &str, linear: bool) -> Result<bool, String> {
        let (mut graph, mut contract) = policy::parse(rules)?;
        contract.link(&mut graph, parser(source)?.program()?)?;
        LINEAR.with(|l| l.set(linear));
        let result = verify(&graph, &contract, true, false);
        LINEAR.with(|l| l.set(true));
        result
    }

    #[test]
    fn linear_decisions_match_the_solver_on_random_policies() {
        let mut g = Rng(0x1ea7_2026);
        let mut decided = [0usize; 2];
        let mut solver_unknown = 0;
        for case in 0..600 {
            let all = ["a", "b", "c", "d", "e"];
            let inputs = &all[..2 + g.below(4)];
            let decl: String = inputs.iter().map(|n| format!("input {n}: Int; ")).collect();
            let mut rules = decl.clone();
            let observers = ["o", "p"];
            let count = 1 + g.below(2);
            for o in &observers[..count] {
                rules.push_str(&format!("observer {o} budget unlimited; "));
            }
            if count == 2 && g.below(2) == 0 {
                rules.push_str("coalition both o p budget unlimited; ");
            }
            let scopes: Vec<&str> = if rules.contains("coalition") {
                vec!["o", "p", "both"]
            } else {
                observers[..count].to_vec()
            };
            let mut permitted: Vec<(String, String)> = Vec::new();
            for s in &scopes {
                if g.below(4) == 0 && *s != "both" {
                    rules.push_str(&format!("knows {s} {}; ", form(&mut g, inputs)));
                }
                for _ in 0..g.below(3) {
                    let f = form(&mut g, inputs);
                    rules.push_str(&format!("allow {s} {f}; "));
                    permitted.push((s.to_string(), f));
                }
                for _ in 0..g.below(3) {
                    let target = inputs[g.below(inputs.len() as u64)];
                    rules.push_str(&format!(
                        "retain {s} {} values of {target}; ",
                        1 + g.below(4)
                    ));
                }
            }
            let mut source = decl;
            for _ in 0..1 + g.below(4) {
                let o = observers[g.below(count as u64)];
                let own: Vec<&String> = permitted
                    .iter()
                    .filter(|(s, _)| s == o)
                    .map(|(_, f)| f)
                    .collect();
                let value = if !own.is_empty() && g.below(3) != 0 {
                    format!("({}) * 2 + 1", own[g.below(own.len() as u64)])
                } else {
                    form(&mut g, inputs)
                };
                source.push_str(&format!("reveal {value} to {o}; "));
            }
            let fast = verdict(&rules, &source, true);
            let slow = verdict(&rules, &source, false);
            match &slow {
                // The quantified retain query can time out where the
                // linear decision is exact; it must still decide.
                Err(e) if e.starts_with("INCONCLUSIVE") => {
                    assert!(fast.is_ok(), "case {case}\n{rules}\n{source}");
                    solver_unknown += 1;
                }
                _ => assert_eq!(fast, slow, "case {case}\n{rules}\n{source}"),
            }
            decided[usize::from(fast == Ok(true))] += 1;
        }
        assert!(decided[0] > 100 && decided[1] > 100, "{decided:?}");
        assert!(solver_unknown < 60, "{solver_unknown} solver timeouts");
    }

    #[test]
    fn non_linear_or_constrained_policies_defer_to_the_solver() {
        let program = |rules: &str, src: &str| {
            let (mut graph, mut contract) = policy::parse(rules).unwrap();
            contract
                .link(&mut graph, parser(src).unwrap().program().unwrap())
                .unwrap();
            super::decide(&graph, &contract, false).unwrap()
        };
        let base = "input a: Int; input b: Int; observer o budget unlimited; allow o a + b;";
        let src = "input a: Int; input b: Int; reveal a + b to o;";
        assert_eq!(program(base, src), Some(true));
        assert_eq!(program(&format!("{base} assume a >= 0;"), src), None);
        assert_eq!(program(&base.replace("unlimited", "64"), src), None);
        assert_eq!(program(&format!("{base} preserve o a;"), src), None);
        assert_eq!(
            program(base, "input a: Int; input b: Int; reveal min(a, b) to o;"),
            None
        );
        assert_eq!(
            program(
                base,
                "input a: Int; input b: Int; reveal a + b to o when a > 0;"
            ),
            None
        );
    }
}
