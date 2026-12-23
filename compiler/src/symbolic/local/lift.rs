//! Integrate a trusted measure over the disjoint legal boxes of the local
//! proof. Only complete observations can be grouped. A limit is never a pass.
mod axis;
use super::{verify_cover, Cover, Policy, Program, Range, Result, Ty, LIMIT};
use crate::{
    api::Verdict,
    parser_mode,
    policy::{parse_lift, Lift, Measure},
    weighted::partition,
};
use num_bigint::BigUint;
use std::collections::BTreeMap;

/// A fixed-input, solver-free probability checker. The policy must declare
/// its measure explicitly. Each admission checks the cumulative program,
/// including deterministic rules. This in-memory session does not deliver
/// outputs or persist across restarts.
pub struct SymbolicLiftSession {
    graph: Program,
    policy: Policy,
    measure: Measure,
    limits: Vec<Lift>,
}

impl SymbolicLiftSession {
    /// Parse a trusted measured policy. Domain and measure validity are
    /// checked on admission, after linking the candidate program.
    pub fn new(rules: &str) -> Result<Self> {
        let (graph, policy, measure, limits) = parse_lift(rules)?;
        super::check_size(&graph, &policy)?;
        if limits.len() > 128 {
            return Err(LIMIT.into());
        }
        Ok(Self {
            graph,
            policy,
            measure,
            limits,
        })
    }

    /// Approve only on Verified. An unsupported expression, exhausted
    /// proof budget or denial leaves all accepted statements unchanged.
    pub fn admit(&mut self, source: &str) -> Result<Verdict> {
        let mut graph = self.graph.clone();
        let mut policy = self.policy.clone();
        policy.link(&mut graph, parser_mode(source, true)?.program()?)?;
        super::check_size(&graph, &policy)?;
        if !verify(&graph, &policy, &self.measure, &self.limits)? {
            return Ok(Verdict::Denied);
        }
        self.graph = graph;
        self.policy = policy;
        Ok(Verdict::Verified)
    }
}

pub(crate) fn driver(args: &[String]) -> Result<bool> {
    let [rules, programs @ ..] = args else {
        return Err(crate::USAGE.into());
    };
    if programs.is_empty() {
        return Err(crate::USAGE.into());
    }
    let mut session = SymbolicLiftSession::new(&crate::read(rules)?)?;
    for (i, path) in programs.iter().enumerate() {
        if session.admit(&crate::read(path)?)? == Verdict::Denied {
            println!("DENY step {}", i + 1);
            return Ok(false);
        }
        println!("PASS step {}", i + 1);
    }
    Ok(true)
}

pub(crate) fn generate(
    rules: &str,
    source: &str,
    proof: &mut Vec<u8>,
    analysis: bool,
) -> Result<Vec<u8>> {
    let (mut graph, mut policy, measure, limits) = parse_lift(rules)?;
    policy.link(&mut graph, parser_mode(source, true)?.program()?)?;
    super::check_size(&graph, &policy)?;
    if matches!(measure, Measure::Telescoping) != analysis {
        return Err("use --analysis for telescoping and --lift for machine measures".into());
    }
    let mut fixed = vec![];
    if let Measure::Density(id) = measure {
        fixed.push(id);
    }
    for limit in &limits {
        let scope = &policy.scopes[limit.scope];
        fixed.extend_from_slice(&scope.known);
        fixed.extend_from_slice(&scope.trace);
        if !policy.inputs.contains(&limit.target) || graph.code[limit.target].ty != Ty::Int {
            fixed.push(limit.target);
        }
    }
    if analysis {
        let (ranked, tail) = telescope(&graph, &policy, &limits)?;
        super::certificate::generate_profile(
            &ranked,
            &policy,
            proof,
            fixed,
            Some(tail.cuts.len() as i64 - 1),
        )
    } else {
        super::certificate::generate_profile(&graph, &policy, proof, fixed, None)
    }
}

fn verify(graph: &Program, policy: &Policy, measure: &Measure, limits: &[Lift]) -> Result<bool> {
    // The rank representation is local to this proof. New releases can
    // introduce new cut points, so never link against the ranked graph.
    let ranked;
    let (graph, tail) = if matches!(measure, Measure::Telescoping) {
        let (mapped, tail) = telescope(graph, policy, limits)?;
        ranked = mapped;
        (&ranked, Some(tail))
    } else {
        (graph, None)
    };
    let mut cover = Cover::new(graph, policy)?;
    let mut axes = vec![];
    if let Some(tail) = &tail {
        for (axis, &id) in policy.inputs.iter().enumerate() {
            if graph.code[id].ty == Ty::Int {
                cover.initial[axis] = Range(0, tail.cuts.len() as i64 - 1);
                axes.push(axis);
            }
        }
    }
    let density = match measure {
        Measure::Density(id) => Some(*id),
        _ => None,
    };
    let mut keys = vec![];
    for rule in limits {
        let s = &policy.scopes[rule.scope];
        keys.extend_from_slice(&s.known);
        keys.extend_from_slice(&s.trace);
        if !policy.inputs.contains(&rule.target) || graph.code[rule.target].ty != Ty::Int {
            keys.push(rule.target);
        }
    }
    // A raw integer target can use per-label mass within each interval.
    // If it is also known or released, the observation still has to be fixed.
    keys.sort_unstable();
    keys.dedup();
    let mut fixed = keys.clone();
    fixed.extend(density);
    keys.extend(limits.iter().map(|r| r.target));
    keys.sort_unstable();
    keys.dedup();
    let mut mass = Mass {
        keys,
        fixed,
        density,
        axes,
        tail,
        cells: BTreeMap::new(),
        storage: 262_144,
    };
    if !verify_cover(cover, Some(&mut mass))? {
        return Ok(false);
    }
    mass.check(policy, limits)
}

struct Tail {
    cuts: Vec<u64>,
    survival: Vec<BigUint>,
}

impl Tail {
    fn mass(&self, range: Range) -> BigUint {
        &self.survival[range.0 as usize] - &self.survival[range.1 as usize + 1]
    }
}

pub(super) struct Mass {
    keys: Vec<usize>,
    fixed: Vec<usize>,
    density: Option<usize>,
    axes: Vec<usize>,
    tail: Option<Tail>,
    cells: BTreeMap<Vec<Range>, BigUint>,
    storage: usize,
}

impl Mass {
    pub fn require_constants(&self, fixed: &mut Vec<usize>) {
        fixed.extend_from_slice(&self.fixed);
    }

    pub fn cost(&self) -> usize {
        self.keys.len() + self.axes.len() + 1
    }

    pub fn record(&mut self, inputs: &[Range], row: &[Range]) -> Result<()> {
        let mut weight = BigUint::from(1u8);
        let mut axes = self.axes.iter().copied().peekable();
        for (i, &range) in inputs.iter().enumerate() {
            if axes.next_if_eq(&i).is_some() {
                // The final boundary represents infinity and has survival zero.
                weight *= self.tail.as_ref().ok_or(LIMIT)?.mass(range);
            } else {
                weight *= BigUint::from(range.width() as u128);
            }
        }
        if let Some(id) = self.density {
            let Range(lo, hi) = row[id];
            if lo <= 0 || lo != hi {
                return Err("density must be positive on every legal input".into());
            }
            weight *= lo as u64;
        }
        let key = self.keys.iter().map(|&id| row[id]).collect::<Vec<_>>();
        self.storage = self
            .storage
            .checked_sub(2 * key.len() + weight.bits().div_ceil(64) as usize + 1)
            .ok_or(LIMIT)?;
        *self.cells.entry(key).or_default() += weight;
        Ok(())
    }

    fn check(self, policy: &Policy, limits: &[Lift]) -> Result<bool> {
        let (rows, weights): (Vec<_>, Vec<_>) = self.cells.into_iter().unzip();
        if rows.is_empty() {
            return Err("empty input domain".into());
        }
        let mut remaining = super::MAX_VISITS;
        let column = |id| self.keys.binary_search(&id).expect("collected lift key");
        for rule in limits {
            let s = &policy.scopes[rule.scope];
            let work = 1 + s.known.len() + s.trace.len();
            remaining = remaining
                .checked_sub(rows.len().saturating_mul(work))
                .ok_or(LIMIT)?;
            let known: Vec<_> = s.known.iter().copied().map(column).collect();
            let trace: Vec<_> = s.trace.iter().copied().map(column).collect();
            let target = column(rule.target);
            let base = partition(
                rows.iter()
                    .map(|r| known.iter().map(|&i| r[i].0).collect::<Vec<_>>()),
            );
            // The transcript always refines the baseline, including when
            // equal observations occur in disconnected regions.
            let history = partition(
                rows.iter()
                    .zip(&base)
                    .map(|(r, b)| (b, trace.iter().map(|&i| r[i].0).collect::<Vec<_>>())),
            );
            let tail = self
                .tail
                .as_ref()
                .filter(|_| self.axes.iter().any(|&i| policy.inputs[i] == rule.target));
            if tail.is_some() || rows.iter().any(|r| r[target].width() > 1) {
                let ranges = rows.iter().map(|r| r[target]);
                if !axis::permits(
                    &rule.bound,
                    &weights,
                    &base,
                    &history,
                    ranges,
                    tail,
                    &mut remaining,
                )? {
                    return Ok(false);
                }
                continue;
            }
            let secret = partition(rows.iter().map(|r| r[target].0));
            if !rule.bound.permits(&weights, &base, &history, &secret) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

// An independent natural-number input has P(X >= k) = 1/(k+1).
// Represent each interval of indistinguishable integers by its rank, with
// a final unbounded ray. No integer arithmetic, raw observations or ordering
// between two inputs can be reduced this way.
fn telescope(graph: &Program, policy: &Policy, limits: &[Lift]) -> Result<(Program, Tail)> {
    const ERROR: &str =
        "telescoping requires Boolean observations and integer comparisons against literals";
    let boolean = |id: usize| graph.code[id].ty == Ty::Bool;
    for s in &policy.scopes {
        if !s
            .known
            .iter()
            .chain(&s.allowed)
            .chain(&s.trace)
            .all(|&id| boolean(id))
            || s.minimums.iter().any(|m| !boolean(m.target))
            || s.protected.iter().any(|&(id, _)| !boolean(id))
        {
            return Err(ERROR.into());
        }
    }
    if limits
        .iter()
        .any(|r| !boolean(r.target) && !policy.inputs.contains(&r.target))
    {
        return Err(ERROR.into());
    }
    let mut cuts = vec![0u64];
    let mut constants = vec![];
    for (id, inst) in graph.code.iter().enumerate() {
        if inst.ty == Ty::Int && !inst.op.starts_with("input ") {
            let Range(n, _) = Range::literal(inst).ok_or(ERROR)?;
            if let Ok(n) = u64::try_from(n) {
                cuts.extend([n, n + 1]);
                constants.push((id, n));
            }
        }
        if let [a, b] = inst.args.as_slice() {
            if graph.code[*a].ty == Ty::Int
                && graph.code[*a].op.starts_with("input ")
                && graph.code[*b].op.starts_with("input ")
            {
                return Err(ERROR.into());
            }
        }
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut mapped = graph.clone();
    for (id, n) in constants {
        mapped.code[id].op = format!("const {}", cuts.binary_search(&n).expect("literal cut"));
    }
    // Clear all denominators with one shared factor per integer axis.
    // Bound the precision of the product before allocating its table.
    let axes = policy.inputs.iter().filter(|&&id| !boolean(id)).count();
    let mut scale = BigUint::from(1u8);
    for &cut in &cuts {
        scale *= cut + 1;
        if scale.bits() * axes.max(1) as u64 > 8192 {
            return Err(LIMIT.into());
        }
    }
    let mut survival: Vec<_> = cuts.iter().map(|&cut| &scale / (cut + 1)).collect();
    survival.push(BigUint::ZERO);
    Ok((mapped, Tail { cuts, survival }))
}
