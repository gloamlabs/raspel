//! Translate violations of disclosure contracts into satisfiability queries.
//! Registers describe one execution. Only symbolic input values vary per copy.
mod width;
use super::{
    policy::{Policy, Scope},
    Inst, Program, Result, Ty,
};
use std::{
    env,
    fmt::Write as _,
    io::Write,
    process::{Command, Stdio},
};
pub(crate) use width::Values;

const MAX_COPIES: usize = 17;

// Runtime admission never prints solver models to the output channel.
macro_rules! report {
    ($problem:expr, $($arg:tt)*) => {
        if $problem.verbose { println!($($arg)*); }
    };
}

fn sort(ty: Ty) -> &'static str {
    match ty {
        Ty::Bool => "Bool",
        Ty::Int => "Int",
        Ty::Text => "String",
    }
}
fn reg(w: usize, r: usize) -> String {
    format!("w{w}_r{r}")
}
fn term(i: &Inst, w: usize) -> String {
    let a = |n: usize| reg(w, i.args[n]);
    if let Some(s) = i.op.strip_prefix("const ") {
        return s.to_owned(); // Only canonical numbers, booleans and unescaped ASCII strings.
    }
    match i.op.as_str() {
        "select" => format!("(ite {} {} {})", a(0), a(1), a(2)),
        "!" => format!("(not {})", a(0)),
        op => {
            let op = match op {
                "==" => "=",
                "!=" => "distinct",
                "&&" => "and",
                "||" => "or",
                other => other,
            };
            format!("({op} {} {})", a(0), a(1))
        }
    }
}

fn and(xs: Vec<String>) -> String {
    match xs.len() {
        0 => "true".into(),
        1 => xs.into_iter().next().unwrap(),
        _ => format!("(and {})", xs.join(" ")),
    }
}
fn equal(xs: &[usize], a: usize, b: usize) -> String {
    and(xs
        .iter()
        .map(|&x| format!("(= {} {})", reg(a, x), reg(b, x)))
        .collect())
}

// Within one baseline cell, can two worlds agree on the given facts
// (or the retained prefix) but disagree on the requested observations?
fn separation(baseline: &[usize], given: &[usize], observed: &[usize]) -> String {
    format!(
        "(and {} {} (not {}))",
        equal(baseline, 0, 1),
        equal(given, 0, 1),
        equal(observed, 0, 1)
    )
}

// With no persisted child, a failed or inconclusive solver can never approve a build.
fn solve(script: &str) -> Result<String> {
    let exe = env::var_os("RASPEL_Z3").unwrap_or_else(|| "z3".into());
    let mut child = Command::new(exe)
        .args(["-in", "-smt2"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start Z3 ({e}). Install z3 or set RASPEL_Z3"))?;
    let mut stdin = child.stdin.take().unwrap();
    // Drain solver output concurrently even if a malformed query produces many errors.
    let input = script.as_bytes().to_vec();
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    writer
        .join()
        .map_err(|_| "solver input thread failed")?
        .map_err(|e| e.to_string())?;
    let answer = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() || !output.stderr.is_empty() || answer.contains("(error ") {
        return Err(format!(
            "solver failure: {} {}",
            answer.trim(),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(answer.trim().to_string())
}

struct Problem<'a> {
    program: &'a Program,
    policy: &'a Policy,
    math_int: bool,
    verbose: bool,
}

impl Problem<'_> {
    // Exists a legal execution by default. In the support query, a third
    // execution is universally bound, including its SSA definitions.
    fn world(&self, w: usize, universal: bool) -> (String, Vec<String>) {
        let mut pre = String::new();
        let mut constraints = vec![];
        // Without Text inputs every possible string originates at a literal.
        // Assign IDs in register order, identically in every world (including
        // the universal preservation copy). Only equality and select use Text.
        let closed_text = !self
            .policy
            .inputs
            .iter()
            .any(|&r| self.program.code[r].ty == Ty::Text);
        let mut labels = std::collections::HashMap::new();
        for (r, i) in self.program.code.iter().enumerate() {
            let name = reg(w, r);
            let atom = closed_text && i.ty == Ty::Text;
            let ty = if atom { "Int" } else { sort(i.ty) };
            if universal {
                write!(pre, "({name} {ty}) ").unwrap()
            } else {
                writeln!(pre, "(declare-const {name} {ty})").unwrap()
            }
            if i.op.starts_with("input ") {
                if !self.math_int && i.ty == Ty::Int {
                    constraints.push(format!(
                        "(<= (- 9223372036854775808) {name} 9223372036854775807)"
                    ));
                }
            } else if atom && i.op.starts_with("const ") {
                let next = labels.len();
                let id = labels.entry(i.op.as_str()).or_insert(next);
                constraints.push(format!("(= {name} {id})"));
            } else {
                constraints.push(format!("(= {name} {})", term(i, w)));
            }
        }
        constraints.extend(self.policy.assumptions.iter().map(|&idx| reg(w, idx)));
        (pre, constraints)
    }

    // A proof uses one fresh solver for the common domain and all of
    // its independent two-world checks. The tag travels with the exact
    // assertion that generated each answer, including for sparse scopes.
    fn pairs<T>(&self, cases: impl Iterator<Item = (T, String)>) -> Result<Vec<(T, bool)>> {
        let mut cases = cases.peekable();
        let copies = if cases.peek().is_some() { 2 } else { 1 };
        let mut smt = String::from("(set-option :timeout 5000)\n");
        for w in 0..copies {
            let (defs, domain) = self.world(w, false);
            smt.push_str(&defs);
            writeln!(smt, "(assert {})", and(domain)).unwrap();
        }
        // The two copies may be identical. Their joint domain is nonempty
        // exactly when one legal input exists.
        smt.push_str("(check-sat)\n");
        let mut tags = Vec::new();
        for (tag, condition) in cases {
            writeln!(smt, "(push 1)\n(assert {condition})\n(check-sat)\n(pop 1)").unwrap();
            tags.push(tag);
        }
        let response = solve(&smt)?;
        let mut answers = response.lines();
        if answers.clone().count() != tags.len() + 1 {
            return Err("incomplete or extra solver answers".into());
        }
        let parse = |answer: &str| -> Result<bool> {
            match answer {
                "sat" => Ok(true),
                "unsat" => Ok(false),
                "unknown" => Err("INCONCLUSIVE: solver returned unknown or timed out".into()),
                _ => Err("unexpected solver response to paired checks".into()),
            }
        };
        if !parse(answers.next().unwrap())? {
            return Err("empty input domain: inconsistent assumptions".into());
        }
        tags.into_iter()
            .zip(answers)
            .map(|(tag, answer)| Ok((tag, parse(answer)?)))
            .collect()
    }

    fn query_script(&self, copies: usize, conditions: Vec<String>) -> (String, Vec<String>) {
        let mut smt = String::from("(set-option :timeout 5000)\n");
        let mut names = vec![];
        for w in 0..copies {
            let (defs, domain) = self.world(w, false);
            smt.push_str(&defs);
            writeln!(smt, "(assert {})", and(domain)).unwrap();
            for &r in &self.policy.inputs {
                let var = self.program.code[r].op.strip_prefix("input ").unwrap();
                let key = format!("case{w}_{var}");
                writeln!(
                    smt,
                    "(define-fun {key} () {} {})",
                    sort(self.program.code[r].ty),
                    reg(w, r)
                )
                .unwrap();
                names.push(key);
            }
        }
        writeln!(smt, "(assert {})\n(check-sat)", and(conditions)).unwrap();
        (smt, names)
    }

    fn witness(&self, mut smt: String, names: Vec<String>) -> Result<String> {
        if !self.verbose || names.is_empty() {
            return Ok(String::new());
        }
        writeln!(smt, "(get-value ({}))", names.join(" ")).unwrap();
        let response = solve(&smt)?;
        let values = response
            .strip_prefix("sat\n")
            .ok_or("could not extract a witness")?;
        Ok(values.to_owned())
    }

    fn query(
        &self,
        copies: usize,
        conditions: Vec<String>,
        witness: bool,
    ) -> Result<Option<String>> {
        let (smt, names) = self.query_script(copies, conditions);
        match solve(&smt)?.as_str() {
            "unsat" => Ok(None),
            "sat" if witness => self.witness(smt, names).map(Some),
            "sat" => Ok(Some(String::new())),
            "unknown" => Err("INCONCLUSIVE: solver returned unknown or timed out".into()),
            other => Err(format!("unexpected solver response: {other}")),
        }
    }

    // At least n distinct traces within a single cell of the given baseline.
    fn distinct_traces(
        &self,
        base: &[usize],
        trace: &[usize],
        n: usize,
        witness: bool,
    ) -> Result<Option<String>> {
        let mut clauses = Vec::new();
        for w in 1..n {
            clauses.push(equal(base, 0, w));
            for v in 0..w {
                clauses.push(format!("(not {})", equal(trace, v, w)));
            }
        }
        self.query(n, clauses, witness)
    }

    // Search for the first impossible width. Never report an exact cardinality
    // when the last query merely gives a lower bound.
    fn width(&self, base: &[usize], trace: &[usize]) -> Result<String> {
        if trace.is_empty() {
            return Ok("1".into());
        }
        let (mut lo, mut hi) = (1, 2);
        while self.distinct_traces(base, trace, hi, false)?.is_some() {
            if hi == MAX_COPIES {
                return Ok(format!("{MAX_COPIES}+"));
            }
            lo = hi;
            hi = (2 * hi).min(MAX_COPIES);
        }
        while hi - lo > 1 {
            let mid = lo + (hi - lo) / 2;
            if self.distinct_traces(base, trace, mid, false)?.is_some() {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Ok(lo.to_string())
    }

    fn report_refinement(
        &self,
        scope: &Scope,
        prior: usize,
        split: bool,
        measure: bool,
    ) -> Result<()> {
        let (history, next) = scope.trace.split_at(prior);
        let kind = if split { "REFINES" } else { "UNCHANGED" };
        if measure {
            let mut current = scope.known.clone();
            current.extend_from_slice(history);
            let before = self.width(&scope.known, history)?;
            let step = if split {
                self.width(&current, next)?
            } else {
                "1".into()
            };
            let total = if split {
                self.width(&scope.known, &scope.trace)?
            } else {
                before.clone()
            };
            report!(
                self,
                "{kind} {} | widths before={before} step={step} proposed={total}",
                scope.name
            );
        } else {
            report!(self, "{kind} {}", scope.name);
        }
        Ok(())
    }

    fn verify(&self, s: &Scope, values: &Values, unauthorized: bool) -> Result<bool> {
        let baseline = equal(&s.known, 0, 1);
        // A requester can only choose a question from its own earlier
        // observations. Even an authorized answer cannot justify asking itself.
        // Groups follow all their members in policy order. A group may
        // observe a request but may never make the choice for a member.
        for gate in s.gates.iter().filter(|g| g.request && s.individual()) {
            let mut prior = s.known.clone();
            prior.extend_from_slice(&s.trace[..gate.prefix]);
            let decision = &s.trace[gate.prefix..=gate.prefix];
            if let Some(w) = self.distinct_traces(&prior, decision, 2, true)? {
                report!(self,
                    "DENY {} | strategy at line {}: identical prior knowledge, different request decisions\n{w}",
                    s.name, gate.line
                );
                return Ok(false);
            }
        }
        if unauthorized {
            // A missing message alone can be the witness, even if every
            // transmitted payload is a constant.
            if !self.verbose {
                return Ok(false);
            }
            for gate in &s.gates {
                let tag = s.trace[gate.prefix];
                let presence = vec![
                    baseline.clone(),
                    equal(&s.allowed, 0, 1),
                    format!("(not {})", equal(&[tag], 0, 1)),
                ];
                if let Some(pair) = self.query(2, presence, true)? {
                    report!(self,
                        "DENY {} | authority at line {}: presence versus silence reveals a forbidden distinction\n{pair}",
                        s.name, gate.line
                    );
                    return Ok(false);
                }
            }
            let bad = separation(&s.known, &s.allowed, &s.trace);
            let (smt, names) = self.query_script(2, vec![bad]);
            let w = self.witness(smt, names)?;
            report!(
                self,
                "DENY {} | authority: same baseline and permission, different outputs\n{w}",
                s.name
            );
            return Ok(false);
        }
        // Once authority holds, either the permission or the transcript
        // can give a sufficient upper bound on the number of outcomes.
        let width = |cols: &[usize]| values.bits(self.program, &s.known, cols, self.math_int);
        // For fixed baseline, earlier columns uniquely determine each
        // validated request tag. A coalition can reconstruct its member's
        // prefix too. Remove just those positions from the static bound,
        // keeping the tags in every exact query and in stored histories.
        let mut charged = Vec::with_capacity(s.trace.len());
        let mut start = 0;
        // A capability sees only its own slots. Other grants may have
        // supplied the knowledge behind a decision, so count its tag here.
        for gate in s.gates.iter().filter(|g| g.request && s.target.is_none()) {
            charged.extend_from_slice(&s.trace[start..gate.prefix]);
            start = gate.prefix + 1;
        }
        charged.extend_from_slice(&s.trace[start..]);
        let bound = width(&charged).min(width(&s.allowed));
        let method = if bound <= s.budget.into() {
            format!("static bound <= {bound} bits")
        } else {
            let Some(copies) = 1usize
                .checked_shl(s.budget)
                .and_then(|n| n.checked_add(1))
                .filter(|&n| n <= MAX_COPIES)
            else {
                return Err(format!(
                    "INCONCLUSIVE: {} needs more than {MAX_COPIES} symbolic copies for an exact budget check",
                    s.name
                ));
            };
            if let Some(values) = self.distinct_traces(&s.known, &s.trace, copies, true)? {
                report!(self,
                    "DENY {} | budget {} bits: {copies} distinct transcripts in one baseline cell\n{values}",
                    s.name, s.budget
                );
                return Ok(false);
            }
            format!("{copies}-copy budget proof")
        };
        for &(target, policy_line) in &s.protected {
            // x and y agree at baseline, but no z with x's transcript
            // in that cell can realize y's target value.
            let (vars, mut constraints) = self.world(2, true);
            constraints.extend([
                equal(&s.known, 0, 2),
                equal(&s.trace, 0, 2),
                equal(&[target], 1, 2),
            ]);
            let missing = format!("(forall ({vars}) (not {}))", and(constraints));
            if let Some(w) = self.query(2, vec![baseline.clone(), missing], true)? {
                report!(self,
                    "DENY {} | preserve: case0's transcript excludes case1's target (policy line {policy_line})\n{w}",
                    s.name
                );
                return Ok(false);
            }
        }
        report!(
            self,
            "PASS {} | releases={} | {} | protected={}",
            s.name,
            s.trace.len() - s.gates.len(),
            method,
            s.protected.len()
        );
        Ok(true)
    }
}

pub fn prove(program: &Program, policy: &Policy, math_int: bool) -> Result<bool> {
    verify(program, policy, math_int, true)
}

pub fn verify(program: &Program, policy: &Policy, math_int: bool, verbose: bool) -> Result<bool> {
    let problem = Problem {
        verbose,
        program,
        policy,
        math_int,
    };
    let checks = policy
        .scopes
        .iter()
        .filter(|s| !s.trace.is_empty())
        .map(|s| (s, separation(&s.known, &s.allowed, &s.trace)));
    let answers = problem.pairs(checks)?;
    let values = Values::new(program);
    for (scope, unauthorized) in answers {
        if !problem.verify(scope, &values, unauthorized)? {
            return Ok(false);
        }
    }
    report!(
        problem,
        "VERIFIED | {} inputs | {} | all declared scopes",
        policy.inputs.len(),
        if math_int {
            "mathematical integers"
        } else {
            "signed 64-bit integers"
        }
    );
    Ok(true)
}

/// A proposal can be forgotten only when every observer and coalition
/// can already determine it from their own baseline and history.
pub fn refines_history(
    program: &Program,
    policy: &Policy,
    math_int: bool,
    prior: &[usize],
    measure: bool,
    verbose: bool,
) -> Result<bool> {
    let problem = Problem {
        verbose,
        program,
        policy,
        math_int,
    };
    if prior.len() != policy.scopes.len() {
        return Err("scope history length mismatch".into());
    }
    let checks = policy.scopes.iter().zip(prior).filter_map(|(s, &len)| {
        let (history, next) = s.trace.split_at(len);
        (!next.is_empty()).then(|| ((s, len), separation(&s.known, history, next)))
    });
    let mut changed = false;
    for ((scope, len), split) in problem.pairs(checks)? {
        if verbose {
            problem.report_refinement(scope, len, split, measure)?;
        }
        changed |= split;
    }
    Ok(changed)
}

/// Each proposal refers to the original, immutable SSA graph. For a payload
/// only the worlds in which its slot is present need to agree. A presence
/// rewrite always has an unconditional equality obligation.
pub(crate) struct Rewrite {
    pub original: usize,
    pub replacement: usize,
    pub when: Option<usize>,
}

fn rewrite_domain(program: &Program, policy: &Policy) -> String {
    let problem = Problem {
        program,
        policy,
        math_int: false,
        verbose: false,
    };
    let (defs, domain) = problem.world(0, false);
    format!(
        "(set-option :timeout 250)\n{defs}(assert {})\n",
        and(domain)
    )
}

fn difference(program: &Program, p: &Rewrite) -> Result<String> {
    if program.code[p.original].ty != program.code[p.replacement].ty {
        return Err("native rewrite type mismatch".into());
    }
    let guard = p.when.map(|id| reg(0, id)).unwrap_or_else(|| "true".into());
    Ok(format!(
        "(and {guard} (distinct {} {}))",
        reg(0, p.original),
        reg(0, p.replacement)
    ))
}

// One legal input falsifying any pair invalidates the entire proposed tuple.
// Never infer which individual pairs hold from a satisfiable disjunction.
pub(crate) fn check_joint_rewrite(
    program: &Program,
    policy: &Policy,
    proposals: &[Rewrite],
) -> Result<bool> {
    let mut smt = rewrite_domain(program, policy);
    smt.push_str("(assert (or");
    for p in proposals {
        write!(smt, " {}", difference(program, p)?).unwrap();
    }
    smt.push_str("))\n(check-sat)\n");
    match solve(&smt)?.as_str() {
        "unsat" => Ok(true),
        "sat" | "unknown" => Ok(false),
        _ => Err("unexpected joint rewrite result".into()),
    }
}

pub(crate) fn check_rewrites(
    program: &Program,
    policy: &Policy,
    proposals: &[Rewrite],
) -> Result<Vec<bool>> {
    if proposals.is_empty() {
        return Ok(vec![]);
    }
    let mut smt = rewrite_domain(program, policy);
    for p in proposals {
        writeln!(
            smt,
            "(push 1)\n(assert {})\n(check-sat)\n(pop 1)",
            difference(program, p)?
        )
        .unwrap();
    }
    let answers = solve(&smt)?;
    if answers.lines().count() != proposals.len() {
        return Err("incomplete native rewrite check".into());
    }
    answers
        .lines()
        .map(|answer| match answer {
            "unsat" => Ok(true),
            "sat" | "unknown" => Ok(false),
            _ => Err("unexpected native rewrite result".into()),
        })
        .collect()
}
