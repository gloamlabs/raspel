//! Exact tests for unrestricted affine maps on Z^n. For observations A,
//! a row t is fixed iff it belongs to the rational row span of A. Otherwise
//! clear denominators of a separating null vector d. For every input x,
//! x + k*d (all integer k) has the same observations and distinct t values.
//! Offsets cancel in every equality. This does NOT prove full preservation:
//! infinitely many remaining values may still have a fixed residue.
use super::{Policy, Program, Scope, Ty};

type Row = Vec<i128>;

// Bound dense storage and elimination work. None always means use the
// ordinary verifier, including on any failure of checked arithmetic.
struct Forms {
    rows: Vec<Row>,
    remaining: usize,
}

impl Forms {
    fn new(program: &Program, policy: &Policy) -> Option<Self> {
        let n = policy.inputs.len();
        if !policy.assumptions.is_empty()
            || policy.requires_grants()
            || policy
                .scopes
                .iter()
                .any(|s| !s.protected.is_empty() || !s.gates.is_empty())
            || n > 512
            || (n + 1).checked_mul(program.code.len())? > 1_048_576
        {
            return None;
        }
        let mut rows: Vec<Row> = Vec::with_capacity(program.code.len());
        let mut index = 0;
        let literal = |id: usize| {
            program.code[id]
                .op
                .strip_prefix("const ")?
                .parse::<i128>()
                .ok()
        };
        for (id, inst) in program.code.iter().enumerate() {
            if inst.ty != Ty::Int {
                return None;
            }
            let mut row = vec![0; n];
            match (inst.op.as_str(), inst.args.as_slice()) {
                (op, []) if op.starts_with("input ") => {
                    if policy.inputs.get(index) != Some(&id) {
                        return None;
                    }
                    row[index] = 1;
                    index += 1;
                }
                (_, []) if literal(id).is_some() => {}
                (op @ ("+" | "-"), &[a, b]) => {
                    for (j, v) in row.iter_mut().enumerate() {
                        *v = if op == "+" {
                            rows[a][j].checked_add(rows[b][j])?
                        } else {
                            rows[a][j].checked_sub(rows[b][j])?
                        };
                    }
                }
                ("*", &[a, b]) => {
                    let (factor, operand) = if let Some(k) = literal(a) {
                        (k, b)
                    } else {
                        (literal(b)?, a)
                    };
                    for (v, &x) in row.iter_mut().zip(&rows[operand]) {
                        *v = x.checked_mul(factor)?;
                    }
                }
                _ => return None,
            }
            rows.push(row);
        }
        Some(Self {
            rows,
            remaining: 16_000_000,
        })
    }

    fn span(&mut self, ids: &[usize]) -> Option<Basis> {
        let mut basis = Basis::default();
        for &id in ids {
            basis.insert(&self.rows[id], &mut self.remaining)?;
        }
        Some(basis)
    }

    fn adds(&mut self, basis: &Basis, ids: &[usize]) -> Option<bool> {
        for &id in ids {
            if !basis.contains(&self.rows[id], &mut self.remaining)? {
                return Some(true);
            }
        }
        Some(false)
    }

    fn violation(&mut self, s: &Scope) -> Option<Option<String>> {
        let mut view = self.span(&s.known)?;
        let mut grants = view.clone();
        for &id in &s.allowed {
            grants.insert(&self.rows[id], &mut self.remaining)?;
        }
        if self.adds(&grants, &s.trace)? {
            return Some(Some("authority".into()));
        }
        if !s.unlimited && self.adds(&view, &s.trace)? {
            return Some(Some(format!(
                "budget {} bits: infinitely many transcripts",
                s.budget
            )));
        }
        for &id in &s.trace {
            view.insert(&self.rows[id], &mut self.remaining)?;
        }
        for rule in &s.minimums {
            if rule.count > 1 && view.contains(&self.rows[rule.target], &mut self.remaining)? {
                return Some(Some(format!(
                    "retain {} values | minimum=1 (policy line {})",
                    rule.count, rule.line
                )));
            }
        }
        Some(None)
    }
}

// Keep a triangular basis in insertion order. Each row is zero at every
// earlier pivot. Scaling a basis row by a nonzero rational is harmless;
// never rescale a program register before all its arithmetic uses.
#[derive(Clone, Default)]
pub(super) struct Basis(Vec<(usize, Row)>);

fn primitive(row: &mut Row) -> Option<()> {
    let mut g = 0u128;
    for x in row.iter() {
        let mut a = x.unsigned_abs();
        while a != 0 {
            (g, a) = (a, g % a);
        }
        if g == 1 {
            return Some(());
        }
    }
    if g > 1 {
        let divisor = i128::try_from(g).ok()?;
        for x in row {
            *x = x.checked_div(divisor)?;
        }
    }
    Some(())
}

impl Basis {
    fn reduce(&self, input: &[i128], work: &mut usize) -> Option<Row> {
        *work = work.checked_sub(input.len() + self.0.len() + 1)?;
        let mut row = input.to_vec();
        for (p, b) in &self.0 {
            let factor = row[*p];
            if factor == 0 {
                continue;
            }
            *work = work.checked_sub(row.len())?;
            for (v, &x) in row.iter_mut().zip(b) {
                *v = v.checked_mul(b[*p])?.checked_sub(x.checked_mul(factor)?)?;
            }
            primitive(&mut row)?;
        }
        Some(row)
    }

    pub(super) fn contains(&self, input: &[i128], work: &mut usize) -> Option<bool> {
        Some(self.reduce(input, work)?.iter().all(|&x| x == 0))
    }

    pub(super) fn insert(&mut self, input: &[i128], work: &mut usize) -> Option<()> {
        let mut row = self.reduce(input, work)?;
        if let Some(p) = row.iter().position(|&x| x != 0) {
            primitive(&mut row)?;
            self.0.push((p, row));
        }
        Some(())
    }
}

pub(crate) fn verify(
    program: &Program,
    policy: &Policy,
    output: Option<&dyn Fn(String)>,
) -> Option<bool> {
    let mut forms = Forms::new(program, policy)?;
    for s in &policy.scopes {
        if let Some(reason) = forms.violation(s)? {
            if let Some(emit) = output {
                emit(format!("DENY {} | {reason} | affine, no solver", s.name));
            }
            return Some(false);
        }
    }
    if let Some(emit) = output {
        for s in &policy.scopes {
            for rule in &s.minimums {
                emit(format!(
                    "PASS {} | retain {} values | minimum>={} (policy line {})",
                    s.name, rule.count, rule.count, rule.line
                ));
            }
            if !s.trace.is_empty() {
                // Every successful finite-cap proof showed the entire transcript
                // was already determined by the baseline.
                let bound = if s.unlimited {
                    "no budget cap"
                } else {
                    "static bound <= 0 bits"
                };
                emit(format!(
                    "PASS {} | releases={} | {bound} | protected=0",
                    s.name,
                    s.trace.len()
                ));
            }
        }
        emit(format!("VERIFIED | {} inputs | mathematical integers | all declared scopes | affine, no solver", policy.inputs.len()));
    }
    Some(true)
}

pub(super) fn refines(
    program: &Program,
    policy: &Policy,
    prior: &[usize],
    verbose: bool,
) -> Option<bool> {
    let mut forms = Forms::new(program, policy)?;
    let mut changes = Vec::new();
    for (s, &cut) in policy.scopes.iter().zip(prior) {
        let (past, next) = s.trace.split_at(cut);
        if next.is_empty() {
            continue;
        }
        let mut view = forms.span(&s.known)?;
        for &id in past {
            view.insert(&forms.rows[id], &mut forms.remaining)?;
        }
        changes.push((&s.name, forms.adds(&view, next)?));
    }
    if verbose {
        for (name, split) in &changes {
            let label = if *split { "REFINES" } else { "UNCHANGED" };
            println!("{label} {name} | affine, no solver");
        }
    }
    Some(changes.iter().any(|(_, split)| *split))
}
