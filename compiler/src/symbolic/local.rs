//! A strict, solver-free machine proof. Split Cartesian products until
//! membership, totality and all required observations are settled. Failure
//! to complete the cover is an error, never a proof from sampled points.
mod certificate;
pub(crate) use certificate::generate;
pub(crate) mod lift;
mod linear;
mod range;
mod views;
use super::{Pair, Policy, Program, Result, Scope, Ty, Values};
use crate::runtime::bounded::bounds;
use linear::Linear;
use range::Range;
use views::View;

const LIMIT: &str = "inconclusive: local machine proof limit exceeded";
const UNSUPPORTED: &str = "unsupported local machine policy";
const MAX_VISITS: usize = 8_000_000;
const MAX_BOXES: usize = 16_384;

pub(crate) fn check_size(graph: &Program, policy: &Policy) -> Result<()> {
    if graph.code.len() > 16_384
        || policy.inputs.len() > 64
        || policy.scopes.len() > 128
        || graph.releases.len() > 4096
    {
        return Err(LIMIT.into());
    }
    Ok(())
}

struct Cover<'a> {
    graph: &'a Program,
    policy: &'a Policy,
    initial: Vec<Range>,
    validation: Vec<bool>,
    values: Values,
    forms: Vec<Option<Linear>>,
    deps: Vec<u64>,
    row: Vec<Range>,
    remaining: usize,
    boxes: usize,
}

impl<'a> Cover<'a> {
    fn new(graph: &'a Program, policy: &'a Policy) -> Result<Self> {
        let n = graph.code.len();
        check_size(graph, policy)?;
        if policy.requires_grants()
            || graph.releases.iter().any(|e| e.request || e.emit)
            || graph.code.iter().any(|v| v.ty == Ty::Text)
        {
            return Err(UNSUPPORTED.into());
        }
        let mut initial = Vec::new();
        let mut deps = vec![0; n];
        let mut row = vec![Range::ZERO; n];
        for (id, v) in graph.code.iter().enumerate() {
            if v.op.starts_with("input ") {
                if policy.inputs.get(initial.len()) != Some(&id) {
                    return Err(UNSUPPORTED.into());
                }
                deps[id] = 1u64 << initial.len();
                initial.push(if v.ty == Ty::Int {
                    Range::WORD
                } else {
                    Range::BIT
                });
            } else if v.op.starts_with("const ") {
                row[id] = Range::literal(v).ok_or(UNSUPPORTED)?;
            } else {
                if !matches!(
                    v.op.as_str(),
                    "+" | "-"
                        | "*"
                        | "/"
                        | "=="
                        | "!="
                        | ">"
                        | "<"
                        | ">="
                        | "<="
                        | "select"
                        | "!"
                        | "&&"
                        | "||"
                ) {
                    return Err(UNSUPPORTED.into());
                }
                deps[id] = v.args.iter().fold(0, |bits, &r| bits | deps[r]);
            }
        }
        let mut forms = Vec::with_capacity(n);
        for id in 0..n {
            forms.push(Linear::build(graph, id, &forms));
        }
        let mut validation = vec![false; n];
        for &r in &policy.assumptions {
            validation[r] = true;
        }
        for (id, v) in graph.code.iter().enumerate().rev() {
            if validation[id] {
                for &arg in &v.args {
                    validation[arg] = true;
                }
            }
        }
        Ok(Self {
            graph,
            policy,
            initial,
            validation,
            values: Values::new(graph),
            forms,
            deps,
            row,
            remaining: MAX_VISITS,
            boxes: MAX_BOXES,
        })
    }

    fn evaluate(&mut self, validation: bool) -> Option<usize> {
        for (id, v) in self.graph.code.iter().enumerate() {
            if self.validation[id] != validation || v.args.is_empty() {
                continue;
            }
            let Some(range) = self.forms[id]
                .as_ref()
                .and_then(|f| f.image(&self.row))
                .or_else(|| Range::apply(v, &self.row, &self.values))
            else {
                return Some(id);
            };
            self.row[id] = range;
        }
        None
    }

    fn split(&self, mut inputs: Vec<Range>, root: usize, pending: &mut Vec<Vec<Range>>) -> bool {
        let Some((axis, &Range(lo, hi))) = inputs
            .iter()
            .enumerate()
            .filter(|(i, r)| self.deps[root] & (1u64 << i) != 0 && r.0 < r.1)
            .max_by_key(|(_, r)| r.width())
        else {
            // Every input to this expression is fixed. The interval
            // evaluation is now exact, including a possible overflow.
            return false;
        };
        let mid = ((i128::from(lo) + i128::from(hi)).div_euclid(2)) as i64;
        inputs[axis] = Range(mid + 1, hi);
        pending.push(inputs.clone());
        inputs[axis] = Range(lo, mid);
        pending.push(inputs);
        true
    }

    fn prove(
        &mut self,
        raw: bool,
        fixed: &[usize],
        views: &mut [View<'_>],
        terms: usize,
        mut mass: Option<&mut lift::Mass>,
    ) -> Result<bool> {
        let mut start = self.initial.clone();
        if !raw {
            // These direct conjuncts only narrow the search after validation
            // was proved safe over every machine input.
            for (&id, r) in self.policy.inputs.iter().zip(&mut start) {
                if self.graph.code[id].ty == Ty::Int {
                    let (lo, hi) = bounds(self.graph, self.policy, id);
                    let (lo, hi) = (lo.max(i128::from(r.0)), hi.min(i128::from(r.1)));
                    if lo > hi {
                        return Err("empty input domain".into());
                    }
                    *r = Range(lo as i64, hi as i64);
                }
            }
        }
        let mut pending = vec![start];
        let mut inhabited = false;
        // Bound retained observation keys and projection lists separately
        // from register visits, including overhead for many tiny maps.
        let mut storage = 262_144usize;
        while let Some(inputs) = pending.pop() {
            self.boxes = self.boxes.checked_sub(1).ok_or(LIMIT)?;
            self.remaining = self
                .remaining
                .checked_sub(self.row.len() + terms)
                .ok_or(LIMIT)?;
            for (&id, &r) in self.policy.inputs.iter().zip(&inputs) {
                self.row[id] = r;
            }
            if let Some(id) = self.evaluate(true) {
                if !self.split(inputs, id, &mut pending) {
                    return Ok(false);
                }
                continue;
            }
            if raw {
                continue;
            }
            let assumptions = &self.policy.assumptions;
            if assumptions.iter().any(|&id| self.row[id] == Range::ZERO) {
                continue;
            }
            if let Some(&id) = assumptions.iter().find(|&&r| self.row[r] != Range::ONE) {
                if !self.split(inputs, id, &mut pending) {
                    return Err(UNSUPPORTED.into());
                }
                continue;
            }
            inhabited = true;
            if let Some(id) = self.evaluate(false) {
                if !self.split(inputs, id, &mut pending) {
                    return Ok(false);
                }
                continue;
            }
            if views.iter().any(|v| v.pinned) {
                return Ok(false);
            }
            if let Some(&id) = fixed.iter().find(|&&r| self.row[r].width() > 1) {
                if !self.split(inputs, id, &mut pending) {
                    return Err(UNSUPPORTED.into());
                }
                continue;
            }
            if let Some(m) = mass.as_deref_mut() {
                m.record(&inputs, &self.row)?;
            }
            if !views.is_empty() {
                storage = storage.checked_sub(terms + 16 * views.len()).ok_or(LIMIT)?;
            }
            if views.iter_mut().any(|v| !v.include(&self.row)) {
                return Ok(false);
            }
        }
        if !raw && !inhabited {
            return Err("empty input domain".into());
        }
        Ok(true)
    }
}

pub(crate) fn verify(graph: &Program, policy: &Policy) -> Result<bool> {
    verify_cover(Cover::new(graph, policy)?, None)
}

fn verify_cover(mut cover: Cover<'_>, mass: Option<&mut lift::Mass>) -> Result<bool> {
    let graph = cover.graph;
    let policy = cover.policy;
    if graph
        .code
        .iter()
        .enumerate()
        .any(|(i, v)| cover.validation[i] && v.arithmetic())
        && !cover.prove(true, &[], &mut [], 0, None)?
    {
        return Ok(false);
    }
    let mut fixed = vec![];
    let mut views: Vec<_> = policy
        .scopes
        .iter()
        .filter_map(|s| View::new(&cover, s, &mut fixed))
        .collect();
    if let Some(m) = mass.as_ref() {
        m.require_constants(&mut fixed);
    }
    let terms = policy
        .scopes
        .iter()
        .map(|s| {
            1 + s.known.len()
                + s.allowed.len()
                + s.trace.len()
                + s.protected.len()
                + s.minimums.len()
        })
        .sum::<usize>()
        + mass.as_ref().map_or(0, |m| m.cost());
    fixed.sort_unstable();
    fixed.dedup();
    Ok(cover.prove(false, &fixed, &mut views, terms, mass)?
        && views.into_iter().all(View::complete))
}
