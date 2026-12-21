//! Translate violations of disclosure contracts into satisfiability queries.
//! Registers describe one execution. Only symbolic input values vary per copy.
#[cfg(test)]
mod history_tests;
mod linear;
mod minimum;
mod order;
mod overflow;
pub(crate) use overflow::check_overflow;
mod support;
mod temporal;
pub(crate) use temporal::{check_advance, check_extension};
mod tuple;
mod width;
use super::{
    policy::{Policy, Scope},
    Program, Result, Ty,
};
use std::{
    collections::HashSet,
    env,
    fmt::Write as _,
    io::Write,
    process::{Command, Stdio},
};
use tuple::Tuple;
pub(crate) use width::Values;

const MAX_COPIES: usize = 17;
const INCONCLUSIVE: &str = "INCONCLUSIVE: solver returned unknown or timed out";

thread_local! {
    // Tests compare the solver-free linear decision with the solver path.
    static LINEAR: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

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
fn term(op: &str, a: impl Fn(usize) -> String) -> String {
    if let Some(s) = op.strip_prefix("const ") {
        // Only canonical numbers, booleans and unescaped ASCII strings.
        // SMT-LIB writes a negative integer as a negation.
        return match s.strip_prefix('-') {
            Some(magnitude) if magnitude.bytes().all(|c| c.is_ascii_digit()) => {
                format!("(- {magnitude})")
            }
            _ => s.to_owned(),
        };
    }
    match op {
        "select" => format!("(ite {} {} {})", a(0), a(1), a(2)),
        "!" => format!("(not {})", a(0)),
        "/" => format!("(div {} {})", a(0), a(1)),
        "min" => format!("(ite (<= {0} {1}) {0} {1})", a(0), a(1)),
        "max" => format!("(ite (>= {0} {1}) {0} {1})", a(0), a(1)),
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Answer {
    Sat,
    Unsat,
    Unknown,
}

impl Answer {
    fn parse(line: &str) -> Result<Self> {
        match line {
            "sat" => Ok(Self::Sat),
            "unsat" => Ok(Self::Unsat),
            "unknown" => Ok(Self::Unknown),
            _ => Err("unexpected solver response to paired checks".into()),
        }
    }

    fn decided(self) -> Result<bool> {
        match self {
            Self::Sat => Ok(true),
            Self::Unsat => Ok(false),
            Self::Unknown => Err(INCONCLUSIVE.into()),
        }
    }
}

// An unknown cannot identify a failing scope or supply its witness.
fn first_sat<T: Copy>(checks: &[(T, Answer)]) -> Option<T> {
    checks
        .iter()
        .find_map(|&(tag, a)| (a == Answer::Sat).then_some(tag))
}

// Some(nonempty) when every assumption is a conjunction of comparisons
// between an Int input and a literal (or the literal true), else None.
fn box_domain_nonempty(program: &Program, policy: &Policy, math_int: bool) -> Option<bool> {
    let code = &program.code;
    let literal = |r: usize| -> Option<i128> {
        code[r]
            .op
            .strip_prefix("const ")?
            .parse::<i64>()
            .ok()
            .map(i128::from)
    };
    let (lo0, hi0) = if math_int {
        (i128::MIN, i128::MAX)
    } else {
        (i128::from(i64::MIN), i128::from(i64::MAX))
    };
    let mut bounds: std::collections::HashMap<usize, (i128, i128)> = Default::default();
    let mut pending: Vec<usize> = policy.assumptions.clone();
    while let Some(r) = pending.pop() {
        let inst = &code[r];
        if inst.op == "&&" {
            pending.extend_from_slice(&inst.args);
            continue;
        }
        if inst.op == "const true" {
            continue;
        }
        let [a, b] = *inst.args.as_slice() else {
            return None;
        };
        let (op, input, k) = match (code[a].op.starts_with("input "), literal(b), literal(a)) {
            (true, Some(k), _) if code[a].ty == Ty::Int => (inst.op.as_str(), a, k),
            (false, _, Some(k)) if code[b].op.starts_with("input ") && code[b].ty == Ty::Int => {
                let flipped = match inst.op.as_str() {
                    "<" => ">",
                    ">" => "<",
                    "<=" => ">=",
                    ">=" => "<=",
                    other => other,
                };
                (flipped, b, k)
            }
            _ => return None,
        };
        let entry = bounds.entry(input).or_insert((lo0, hi0));
        match op {
            ">=" => entry.0 = entry.0.max(k),
            ">" => entry.0 = entry.0.max(k + 1),
            "<=" => entry.1 = entry.1.min(k),
            "<" => entry.1 = entry.1.min(k - 1),
            "==" => *entry = (entry.0.max(k), entry.1.min(k)),
            _ => return None,
        }
    }
    Some(bounds.values().all(|(lo, hi)| lo <= hi))
}

struct Pair<'a> {
    baseline: &'a [usize],
    given: &'a [usize],
    observed: &'a [usize],
}

impl Pair<'_> {
    fn determined(&self, program: &Program, values: &Values) -> bool {
        // Agreement propagates forward through pure operations. Walk backward
        // from the observations, stopping at agreed values. An uncovered input
        // requires the exact check, even if another scope knows that input.
        let mut seen: HashSet<_> = self
            .baseline
            .iter()
            .chain(self.given)
            .map(|&r| values.number(r))
            .collect();
        let mut pending = self.observed.to_vec();
        while let Some(r) = pending.pop() {
            let id = values.number(r);
            if !seen.insert(id) {
                continue;
            }
            let inst = &program.code[id];
            if inst.op.starts_with("const ") {
                continue;
            }
            if inst.args.is_empty() {
                return false;
            }
            if let Some(selected) = values.ordered_choice(program, id) {
                pending.push(selected);
            } else {
                pending.extend_from_slice(&inst.args);
            }
        }
        true
    }

    fn condition(&self, program: &Program, values: &Values, live: &mut [bool]) -> Option<String> {
        if self.determined(program, values) {
            return None;
        }
        // Only exact copies of an equality can be removed.
        let unique = |columns: &[usize]| {
            let mut seen = HashSet::new();
            columns
                .iter()
                .map(|&r| values.number(r))
                .filter(|&r| seen.insert(r))
                .collect::<Vec<_>>()
        };
        let baseline = unique(self.baseline);
        let given = unique(self.given);
        let observed = unique(self.observed);
        for &r in baseline.iter().chain(&given).chain(&observed) {
            live[r] = true;
        }
        Some(separation(&baseline, &given, &observed))
    }
}

struct Problem<'a> {
    program: &'a Program,
    policy: &'a Policy,
    math_int: bool,
    verbose: bool,
}

impl Problem<'_> {
    fn closed_text(&self) -> bool {
        !self
            .policy
            .inputs
            .iter()
            .any(|&r| self.program.code[r].ty == Ty::Text)
    }

    // Exists a legal execution by default. In the support query, a third
    // execution is universally bound, including its SSA definitions.
    fn world(&self, w: usize, universal: bool, live: &[bool]) -> (String, Vec<String>) {
        let mut pre = String::new();
        let mut constraints = vec![];
        // Without Text inputs every possible string originates at a literal.
        // Assign IDs in register order, identically in every world (including
        // the universal preservation copy). Only equality and select use Text.
        let closed_text = self.closed_text();
        let mut labels = std::collections::HashMap::new();
        for (r, i) in self.program.code.iter().enumerate() {
            if !live[r] {
                continue;
            }
            let name = reg(w, r);
            let atom = closed_text && i.ty == Ty::Text;
            let ty = if atom { "Int" } else { sort(i.ty) };
            let input = i.op.starts_with("input ");
            if universal {
                write!(pre, "({name} {ty}) ").unwrap()
            } else if input {
                writeln!(pre, "(declare-const {name} {ty})").unwrap()
            }
            if input {
                if !self.math_int && i.ty == Ty::Int {
                    constraints.push(format!(
                        "(<= (- 9223372036854775808) {name} 9223372036854775807)"
                    ));
                }
                continue;
            }
            let rhs = if atom && i.op.starts_with("const ") {
                let next = labels.len();
                labels.entry(i.op.as_str()).or_insert(next).to_string()
            } else {
                term(&i.op, |n| reg(w, i.args[n]))
            };
            if universal {
                constraints.push(format!("(= {name} {rhs})"));
            } else {
                // Every derived register is total and SSA order guarantees
                // its arguments have already been defined in this world.
                writeln!(pre, "(define-fun {name} () {ty} {rhs})").unwrap();
            }
        }
        constraints.extend(self.policy.assumptions.iter().map(|&idx| reg(w, idx)));
        (pre, constraints)
    }

    // Definitions are topologically ordered, so one reverse pass closes
    // the supplied query roots and all assumptions over their operands.
    fn include_domain_and_dependencies(&self, live: &mut [bool]) {
        for &r in self.policy.inputs.iter().chain(&self.policy.assumptions) {
            live[r] = true;
        }
        for (r, inst) in self.program.code.iter().enumerate().rev() {
            if live[r] {
                for &arg in &inst.args {
                    live[arg] = true;
                }
            }
        }
    }

    fn dependencies<'a>(&self, roots: impl Iterator<Item = &'a usize>) -> Vec<bool> {
        let mut live = vec![false; self.program.code.len()];
        for &id in roots {
            live[id] = true;
        }
        self.include_domain_and_dependencies(&mut live);
        live
    }

    // Some Z3 versions time out on incremental String checks that the
    // default tactic decides immediately in isolation. Run that tactic
    // on the current assertion stack, preserving the domain and prefixes.
    fn paired_check(&self) -> &'static str {
        if self.closed_text() {
            "(check-sat)"
        } else {
            "(check-sat-using default)"
        }
    }

    // A proof uses one fresh solver for the common domain and all of
    // its independent two-world checks. The tag travels with the exact
    // assertion that generated each answer, including for sparse scopes.
    fn pairs<'a, T>(
        &self,
        values: &Values,
        cases: impl Iterator<Item = (T, Pair<'a>)>,
    ) -> Result<Vec<(T, Answer)>> {
        let mut live = vec![false; self.program.code.len()];
        let mut checks = String::new();
        let mut tags = Vec::new();
        let check = self.paired_check();
        let mut structural = true;
        for (tag, pair) in cases {
            let condition = pair.condition(self.program, values, &mut live);
            structural &= condition.is_none();
            let condition = condition.unwrap_or_else(|| "false".into());
            writeln!(checks, "(push 1)\n(assert {condition})\n{check}\n(pop 1)").unwrap();
            tags.push(tag);
        }
        // Every pair was settled from the register graph. If the domain is
        // a box of literal bounds, its emptiness needs no solver either.
        // Limited to policies whose scopes all have unlimited budgets, so
        // existing policies keep their exact solver interaction.
        if structural && self.policy.scopes.iter().all(|s| s.unlimited) {
            if let Some(nonempty) = box_domain_nonempty(self.program, self.policy, self.math_int) {
                if !nonempty {
                    return Err("empty input domain: inconsistent assumptions".into());
                }
                return Ok(tags.into_iter().map(|tag| (tag, Answer::Unsat)).collect());
            }
        }
        self.batch(tags, &checks, live)
    }

    fn batch<T>(
        &self,
        tags: Vec<T>,
        checks: &str,
        mut live: Vec<bool>,
    ) -> Result<Vec<(T, Answer)>> {
        // Keep the full legal input domain, even when every pair reduces
        // to false. Both worlds use the same dependency-closed slice.
        self.include_domain_and_dependencies(&mut live);
        let copies = if tags.is_empty() { 1 } else { 2 };
        let mut smt = String::from("(set-option :timeout 5000)\n");
        for w in 0..copies {
            let (defs, domain) = self.world(w, false, &live);
            smt.push_str(&defs);
            writeln!(smt, "(assert {})", and(domain)).unwrap();
        }
        // The two copies may be identical. Their joint domain is nonempty
        // exactly when one legal input exists.
        smt.push_str("(check-sat)\n");
        smt.push_str(checks);
        let response = solve(&smt)?;
        let mut answers = response.lines();
        if answers.clone().count() != tags.len() + 1 {
            return Err("incomplete or extra solver answers".into());
        }
        if !Answer::parse(answers.next().unwrap())?.decided()? {
            return Err("empty input domain: inconsistent assumptions".into());
        }
        tags.into_iter()
            .zip(answers)
            .map(|(tag, answer)| Ok((tag, Answer::parse(answer)?)))
            .collect()
    }

    fn query_script(
        &self,
        copies: usize,
        conditions: Vec<String>,
        live: &[bool],
    ) -> (String, Vec<String>) {
        let mut smt = String::from("(set-option :timeout 5000)\n");
        let mut names = vec![];
        for w in 0..copies {
            let (defs, domain) = self.world(w, false, live);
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
        live: &[bool],
    ) -> Result<Option<String>> {
        let (smt, names) = self.query_script(copies, conditions, live);
        match solve(&smt)?.as_str() {
            "unsat" => Ok(None),
            "sat" if witness => self.witness(smt, names).map(Some),
            "sat" => Ok(Some(String::new())),
            "unknown" => Err(INCONCLUSIVE.into()),
            other => Err(format!("unexpected solver response: {other}")),
        }
    }

    // At least n distinct traces within a single cell of the given baseline.
    fn distinct_traces(
        &self,
        base: &Tuple,
        trace: &Tuple,
        n: usize,
        witness: bool,
    ) -> Result<Option<String>> {
        let mut clauses = Vec::new();
        // All copies share the same domain and agree on the baseline. Any
        // witness can be permuted into strict order without losing a slot.
        let ordered = n > 2
            && (self.closed_text() || trace.roots().all(|&r| self.program.code[r].ty != Ty::Text));
        for w in 1..n {
            clauses.push(base.equal(0, w));
            if ordered {
                clauses.push(trace.ordered(self.program, w - 1, w));
            } else {
                for v in 0..w {
                    clauses.push(format!("(not {})", trace.equal(v, w)));
                }
            }
        }
        // All witness copies need the same literal numbering and input
        // names. The only additional roots are the two compared tuples.
        let live = self.dependencies(base.roots().chain(trace.roots()));
        self.query(n, clauses, witness, &live)
    }

    // Return min(actual width, MAX_COPIES). The caller supplies established
    // lower and upper bounds on this capped value, never a policy allowance.
    fn width(
        &self,
        base: &[usize],
        trace: &[usize],
        mut lo: usize,
        upper: usize,
        values: &Values,
    ) -> Result<usize> {
        if lo == upper || trace.is_empty() {
            return Ok(lo);
        }
        // Measurement precedes admission. Only the actual trace can supply
        // this bound, with every tag included and no reliance on authority.
        let limit = values
            .bound(self.program, base, trace, self.math_int)
            .capped(upper);
        if lo > limit {
            return Err("inconsistent width bounds".into());
        }
        if lo == limit {
            return Ok(lo);
        }
        let (base, trace) = values.tuples(self.program, base, trace);
        // Grow the feasible lower bound, then bisect below the first
        // impossible size. Never submit a query beyond the proven cap.
        while lo < limit {
            let mut hi = (2 * lo).min(limit);
            if self.distinct_traces(&base, &trace, hi, false)?.is_some() {
                lo = hi;
                continue;
            }
            while hi - lo > 1 {
                let mid = lo + (hi - lo) / 2;
                if self.distinct_traces(&base, &trace, mid, false)?.is_some() {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            break;
        }
        Ok(lo)
    }

    fn report_refinement(
        &self,
        scope: &Scope,
        prior: usize,
        split: bool,
        measure: Option<&Values>,
    ) -> Result<()> {
        let (history, next) = scope.trace.split_at(prior);
        let kind = if split { "REFINES" } else { "UNCHANGED" };
        if let Some(values) = measure {
            let mut current = scope.known.clone();
            current.extend_from_slice(history);
            let before = self.width(&scope.known, history, 1, MAX_COPIES, values)?;
            let step = if split {
                // The refinement witness already proves two distinct answers.
                self.width(&current, next, 2, MAX_COPIES, values)?
            } else {
                1
            };
            // Every old class has at least one continuation and at most
            // step of them. One class attains the maximum step width.
            let total = self.width(
                &scope.known,
                &scope.trace,
                before.max(step),
                (before * step).min(MAX_COPIES),
                values,
            )?;
            let [before, step, total] = [before, step, total].map(|width| {
                if width == MAX_COPIES {
                    format!("{width}+")
                } else {
                    width.to_string()
                }
            });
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

    // One fresh batch per requester. Equality on the strict prefix grows
    // monotonically. The current tag, payload and all later observations
    // must remain unconstrained when we ask if this decision can differ.
    fn strategy(&self, s: &Scope, prior: usize) -> Result<bool> {
        let gates: Vec<_> = s
            .gates
            .iter()
            .filter(|g| g.request && g.prefix >= prior)
            .collect();
        let Some(last) = gates.last() else {
            return Ok(true);
        };
        let mut live = vec![false; self.program.code.len()];
        for &id in s.known.iter().chain(&s.trace[..=last.prefix]) {
            live[id] = true;
        }
        let mut checks = format!("(assert {})\n", equal(&s.known, 0, 1));
        let check = self.paired_check();
        let mut start = 0;
        for gate in &gates {
            let prefix = equal(&s.trace[start..gate.prefix], 0, 1);
            let decision = equal(&s.trace[gate.prefix..=gate.prefix], 0, 1);
            writeln!(
                checks,
                "(assert {prefix})\n(push 1)\n(assert (not {decision}))\n{check}\n(pop 1)"
            )
            .unwrap();
            // The next prefix includes this tag as well as its masked answer.
            start = gate.prefix;
        }
        let answers = self.batch(gates, &checks, live)?;
        if let Some(gate) = first_sat(&answers) {
            if self.verbose {
                let mut prior = s.known.clone();
                prior.extend_from_slice(&s.trace[..gate.prefix]);
                let decision = &s.trace[gate.prefix..=gate.prefix];
                let w = self
                    .distinct_traces(&Tuple::raw(&prior), &Tuple::raw(decision), 2, true)?
                    .ok_or("inconsistent request strategy witness")?;
                report!(self,
                    "DENY {} | strategy at line {}: identical prior knowledge, different request decisions\n{w}",
                    s.name, gate.line
                );
            }
            return Ok(false);
        }
        if answers.iter().any(|(_, a)| *a == Answer::Unknown) {
            return Err(INCONCLUSIVE.into());
        }
        Ok(true)
    }

    // Once authority has failed, find the first gate whose presence alone
    // distinguishes worlds. Separate push/pop checks keep gates independent.
    fn authority_witness(&self, s: &Scope, values: &Values) -> Result<()> {
        let mut live = vec![false; self.program.code.len()];
        for &r in s.known.iter().chain(&s.allowed) {
            live[r] = true;
        }
        let mut gates = Vec::new();
        let mut seen = HashSet::new();
        let mut checks = format!(
            "(assert {})\n(assert {})\n",
            equal(&s.known, 0, 1),
            equal(&s.allowed, 0, 1)
        );
        let check = self.paired_check();
        for gate in &s.gates {
            let tag = s.trace[gate.prefix];
            if seen.insert(values.number(tag)) {
                gates.push(gate);
                live[tag] = true;
                let same = equal(&[tag], 0, 1);
                writeln!(checks, "(push 1)\n(assert (not {same}))\n{check}\n(pop 1)").unwrap();
            }
        }
        let first = if gates.is_empty() {
            None
        } else {
            // If no individual gate is proven to differ, use the
            // counterexample for the full trace below.
            first_sat(&self.batch(gates, &checks, live)?)
        };
        // Regenerate the exact failing condition, including every input
        // name even when an input plays no role in this observation.
        let observed = first.map_or(s.trace.as_slice(), |g| &s.trace[g.prefix..=g.prefix]);
        let live = self.dependencies(s.known.iter().chain(&s.allowed).chain(observed));
        let bad = separation(&s.known, &s.allowed, observed);
        let (smt, names) = self.query_script(2, vec![bad], &live);
        let w = self.witness(smt, names)?;
        if let Some(gate) = first {
            report!(self,
                "DENY {} | authority at line {}: presence versus silence reveals a forbidden distinction\n{w}",
                s.name, gate.line
            );
        } else {
            report!(
                self,
                "DENY {} | authority: same baseline and permission, different outputs\n{w}",
                s.name
            );
        }
        Ok(())
    }

    fn verify(&self, s: &Scope, values: &Values, unauthorized: bool, prior: usize) -> Result<bool> {
        // Only individual observers can choose a question. Neither a
        // coalition nor a capability can supply missing knowledge.
        if s.individual() && !self.strategy(s, prior)? {
            return Ok(false);
        }
        if unauthorized {
            if self.verbose {
                self.authority_witness(s, values)?;
            }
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
        // Only whole-tuple equalities can share this projection. Authority
        // and adaptive prefix checks above still see every original slot.
        let projected = std::cell::OnceCell::new();
        let projection =
            || projected.get_or_init(|| values.tuples(self.program, &s.known, &s.trace));
        let method = if s.unlimited {
            "no budget cap".to_string()
        } else if bound <= s.budget.into() {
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
            let (base, trace) = projection();
            if let Some(values) = self.distinct_traces(base, trace, copies, true)? {
                report!(self,
                    "DENY {} | budget {} bits: {copies} distinct transcripts in one baseline cell\n{values}",
                    s.name, s.budget
                );
                return Ok(false);
            }
            format!("{copies}-copy budget proof")
        };
        if !self.targets(s, values, &projected)? {
            return Ok(false);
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
    // Reuse the equality projection if a width proof already built it.
    fn targets(
        &self,
        s: &Scope,
        values: &Values,
        projected: &std::cell::OnceCell<(Tuple, Tuple)>,
    ) -> Result<bool> {
        let projection =
            || projected.get_or_init(|| values.tuples(self.program, &s.known, &s.trace));
        let needs_query = if s.protected.is_empty() {
            Vec::new()
        } else {
            self.needs_support_query(s, values)
        };
        for &(target, policy_line) in &s.protected {
            if !needs_query[target] {
                continue;
            }
            // x and y agree at baseline, but no z with x's transcript
            // in that cell can realize y's target value.
            // Use the same roots in all three worlds. In particular, the
            // quantified copy must agree on the encoding of Text labels.
            let (base, trace) = projection();
            let live = self.dependencies(base.roots().chain(trace.roots()).chain([&target]));
            let (vars, mut constraints) = self.world(2, true, &live);
            constraints.push(equal(&[target], 1, 2));
            let missing = base.missing_support(trace, &vars, constraints);
            if let Some(w) = self.query(2, vec![missing], true, &live)? {
                report!(self,
                    "DENY {} | preserve: case0's transcript excludes case1's target (policy line {policy_line})\n{w}",
                    s.name
                );
                return Ok(false);
            }
        }
        for rule in &s.minimums {
            if !self.retain(s, rule)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

pub fn prove(program: &Program, policy: &Policy, math_int: bool) -> Result<bool> {
    verify(program, policy, math_int, true)
}

// Is there a legal initial tuple with no legal extension? The first
// row of the two-state graph has the same register IDs as the base.
pub(crate) fn total_transition(
    base: (&Program, &Policy),
    pair: (&Program, &Policy),
) -> Result<bool> {
    for (program, policy) in [base, pair] {
        check_overflow(&program.code, &policy.inputs, &policy.assumptions, 0)?;
    }
    let initial = Problem {
        program: base.0,
        policy: base.1,
        math_int: false,
        verbose: false,
    };
    let step = Problem {
        program: pair.0,
        policy: pair.1,
        math_int: false,
        verbose: false,
    };
    let (vars, mut legal) = step.world(1, true, &step.dependencies(std::iter::empty()));
    legal.push(equal(&base.1.inputs, 0, 1));
    let dead_end = format!("(forall ({vars}) (not {}))", and(legal));
    Ok(initial
        .query(
            1,
            vec![dead_end],
            false,
            &initial.dependencies(std::iter::empty()),
        )?
        .is_none())
}

pub fn verify(program: &Program, policy: &Policy, math_int: bool, verbose: bool) -> Result<bool> {
    if !math_int {
        check_overflow(&program.code, &policy.inputs, &policy.assumptions, 0)?;
    } else if LINEAR.with(|l| l.get()) {
        if let Some(verdict) = linear::decide(program, policy, verbose)? {
            return Ok(verdict);
        }
    }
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
        .map(|s| {
            (
                s,
                Pair {
                    baseline: &s.known,
                    given: &s.allowed,
                    observed: &s.trace,
                },
            )
        });
    let values = Values::new(program);
    let answers = problem.pairs(&values, checks)?;
    if answers.iter().any(|(_, a)| *a == Answer::Unknown) {
        let scope = first_sat(&answers).ok_or(INCONCLUSIVE)?;
        if verbose {
            problem.authority_witness(scope, &values)?;
        }
        return Ok(false);
    }
    for (scope, unauthorized) in answers {
        if !problem.verify(scope, &values, unauthorized.decided()?, 0)? {
            return Ok(false);
        }
    }
    // A nontrivial floor can fail even at baseline, including for an
    // idle observer whose view contains no release in this program.
    for scope in policy.scopes.iter().filter(|s| s.trace.is_empty()) {
        for rule in &scope.minimums {
            if !problem.retain(scope, rule)? {
                return Ok(false);
            }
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

/// Evidence for the first release's guard, never a register number from
/// the linked graph. The runtime rebinds the same source in a fresh graph.
pub(crate) struct SharedGuard(());

#[derive(Default)]
pub(crate) struct HistoryPlan {
    pub redundant: bool,
    pub guard: Option<SharedGuard>,
}

/// A structural sufficient condition. Each scope can reconstruct its own
/// extension from its own original baseline and strictly committed prefix.
/// A common execution path has the stronger obligation over *all* scopes.
pub(crate) fn history_plan(
    program: &Program,
    policy: &Policy,
    prior: &[usize],
    start: usize,
) -> HistoryPlan {
    if start == 0 || start >= program.releases.len() || prior.len() != policy.scopes.len() {
        return HistoryPlan::default();
    }
    let values = Values::new(program);
    let next = &program.releases[start..];
    let mut guard = next[0].enabled.filter(|&g| {
        next.iter().all(|e| {
            e.enabled
                .is_some_and(|r| values.number(r) == values.number(g))
        })
    });
    let mut redundant = true;
    for (scope, &cut) in policy.scopes.iter().zip(prior) {
        let (history, extension) = scope.trace.split_at(cut);
        let known = |observed: &[usize]| {
            Pair {
                baseline: &scope.known,
                given: history,
                observed,
            }
            .determined(program, &values)
        };
        if redundant && !extension.is_empty() && !known(extension) {
            redundant = false;
        }
        guard = guard.filter(|&g| known(&[g]));
        if !redundant && guard.is_none() {
            break;
        }
    }
    HistoryPlan {
        redundant,
        guard: guard.map(|_| SharedGuard(())),
    }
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
    if !math_int {
        check_overflow(&program.code, &policy.inputs, &policy.assumptions, 0)?;
    }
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
        (!next.is_empty()).then_some((
            (s, len),
            Pair {
                baseline: &s.known,
                given: history,
                observed: next,
            },
        ))
    });
    let values = Values::new(program);
    let mut changed = false;
    for ((scope, len), split) in problem.pairs(&values, checks)? {
        let split = split.decided()?;
        if verbose {
            problem.report_refinement(scope, len, split, measure.then_some(&values))?;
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

const REWRITE_OPTIONS: &str = "(set-option :timeout 250)\n";

pub(crate) struct KnowledgeCheck {
    pub known: bool,
    pub queries: usize,
}

/// Only baseline knowledge is available before the first release. Neither
/// authorization nor a later presence bit can justify early control flow.
pub(crate) fn known_by_all(
    program: &Program,
    policy: &Policy,
    guard: usize,
) -> Result<KnowledgeCheck> {
    if policy.scopes.is_empty() || program.code[guard].ty != Ty::Bool {
        return Ok(KnowledgeCheck {
            known: false,
            queries: 0,
        });
    }
    let values = Values::new(program);
    let mut live = vec![false; program.code.len()];
    let mut splits = Vec::new();
    for scope in &policy.scopes {
        // Check every scope independently, including nonrecipients. Pooling
        // their knowledge would prove only the much weaker coalition claim.
        let condition = Pair {
            baseline: &scope.known,
            given: &[],
            observed: &[guard],
        }
        .condition(program, &values, &mut live);
        if let Some(condition) = condition {
            splits.push(condition);
        }
    }
    if splits.is_empty() {
        return Ok(KnowledgeCheck {
            known: true,
            queries: 0,
        });
    }
    // One counterexample in any scope suffices. Only UNSAT can certify
    // the optional path. The ordinary admission check has already run.
    let problem = Problem {
        program,
        policy,
        math_int: false,
        verbose: false,
    };
    problem.include_domain_and_dependencies(&mut live);
    let mut query = String::from(REWRITE_OPTIONS);
    for w in 0..2 {
        let (defs, domain) = problem.world(w, false, &live);
        query.push_str(&defs);
        writeln!(query, "(assert {})", and(domain)).unwrap();
    }
    writeln!(query, "(assert (or {}))\n(check-sat)", splits.join(" ")).unwrap();
    Ok(KnowledgeCheck {
        known: proves_joint_query(&query)?,
        queries: 1,
    })
}

fn rewrite_domain(program: &Program, policy: &Policy, proposals: &[Rewrite]) -> String {
    let problem = Problem {
        program,
        policy,
        math_int: false,
        verbose: false,
    };
    // A candidate can be a policy-only expression. The old output slice
    // alone does not necessarily include its definition or the guard.
    let mut live = vec![false; program.code.len()];
    for p in proposals {
        live[p.original] = true;
        live[p.replacement] = true;
        if let Some(guard) = p.when {
            live[guard] = true;
        }
    }
    problem.include_domain_and_dependencies(&mut live);
    let (defs, domain) = problem.world(0, false, &live);
    format!("{REWRITE_OPTIONS}{defs}(assert {})\n", and(domain))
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

// A successful ordinary proof covers only the submitted pairs. A
// universal one may also be instantiated by the matching rule below.
pub(crate) struct JointProof {
    universal: Option<String>,
}

fn proves_joint_query(query: &str) -> Result<bool> {
    match solve(query)?.as_str() {
        "unsat" => Ok(true),
        "sat" | "unknown" => Ok(false),
        _ => Err("unexpected joint rewrite result".into()),
    }
}

// None means the formulas differ and no query was sent. Only a
// universal equality can cover an arbitrary number of guarded slots.
pub(crate) fn check_repeated_choices(
    program: &Program,
    values: &Values,
    proposals: &[Rewrite],
) -> Result<Option<bool>> {
    values
        .choice_query(program, proposals)
        .as_deref()
        .map(proves_joint_query)
        .transpose()
}

// One legal input falsifying any pair invalidates the entire proposed tuple.
// Never infer which individual pairs hold from a satisfiable disjunction.
pub(crate) fn check_joint_rewrite(
    program: &Program,
    policy: &Policy,
    values: &Values,
    proposals: &[Rewrite],
) -> Result<Option<JointProof>> {
    let universal = values.choice_query(program, proposals);
    let proved = if let Some(query) = &universal {
        proves_joint_query(query)?
    } else {
        let mut smt = rewrite_domain(program, policy, proposals);
        smt.push_str("(assert (or");
        for p in proposals {
            write!(smt, " {}", difference(program, p)?).unwrap();
        }
        smt.push_str("))\n(check-sat)\n");
        proves_joint_query(&smt)?
    };
    Ok(proved.then_some(JointProof { universal }))
}

pub(crate) fn check_rewrites(
    program: &Program,
    policy: &Policy,
    proposals: &[Rewrite],
) -> Result<Vec<bool>> {
    if proposals.is_empty() {
        return Ok(vec![]);
    }
    let mut smt = rewrite_domain(program, policy, proposals);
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
