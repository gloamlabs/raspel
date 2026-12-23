//! Independent integration of the checked leaves. The producer supplies
//! cuts only, never probabilities, transcripts, mass totals or verdicts.
mod tail;
use super::{
    cover::{self, Span},
    frame, source, wasm, Graph, Result, ANALYSIS_MAGIC, LIFT_MAGIC,
};
use num_bigint::BigUint as Nat;
use std::collections::{BTreeMap, BTreeSet};
pub(super) use tail::Tail;

#[derive(Clone, Copy)]
pub(super) enum Measure {
    Uniform,
    Density(usize),
    Telescoping,
}

#[derive(Default)]
pub(super) struct Rules {
    pub measure: Option<Measure>,
    pub(super) limits: Vec<Limit>,
}

type Ratio = (Nat, Nat);

impl Rules {
    pub fn add(&mut self, scope: usize, target: usize, limit: Ratio, epsilon: Ratio) -> Result<()> {
        if self.limits.len() >= 32 || limit.0 < limit.1 || epsilon.0 >= epsilon.1 {
            return Err("invalid or excessive lift limits");
        }
        self.limits.push(Limit {
            scope,
            target,
            limit,
            epsilon,
            groups: BTreeMap::new(),
        });
        Ok(())
    }
}

pub(super) struct Limit {
    pub(super) scope: usize,
    pub(super) target: usize,
    pub(super) limit: Ratio,
    pub(super) epsilon: Ratio,
    groups: BTreeMap<Vec<i64>, Group>,
}

#[derive(Default)]
struct Group {
    total: Nat,
    labels: BTreeMap<Vec<i64>, usize>,
    transcripts: Vec<Nat>,
    parts: Vec<Part>,
    edges: BTreeSet<i128>,
}

struct Part {
    span: Span,
    transcript: usize,
    contribution: Nat,
}

fn constant(Span(lo, hi): Span) -> Result<i64> {
    if lo != hi {
        return Err("unresolved probability key");
    }
    Ok(lo)
}

pub(super) fn width(Span(lo, hi): Span) -> Nat {
    Nat::from((i128::from(hi) - i128::from(lo) + 1) as u128)
}

const LIMIT: &str = "probability replay limit";

impl Limit {
    fn record(
        &mut self,
        g: &Graph,
        row: &[Span],
        mass: &Nat,
        tail: Option<&Tail>,
        space: &mut usize,
    ) -> Result<()> {
        let scope = &g.scopes[self.scope];
        let key = |ids: &[usize]| {
            ids.iter()
                .map(|&id| constant(row[id]))
                .collect::<Result<Vec<_>>>()
        };
        let span = row[self.target];
        if self.target >= g.inputs {
            constant(span)?;
        }
        self.add_part(
            key(&scope.known)?,
            key(&scope.trace)?,
            span,
            mass,
            tail,
            space,
        )
    }

    pub(super) fn add_part(
        &mut self,
        known: Vec<i64>,
        trace: Vec<i64>,
        span: Span,
        mass: &Nat,
        tail: Option<&Tail>,
        space: &mut usize,
    ) -> Result<()> {
        *space = space
            .checked_sub(32 + known.len() + trace.len() + mass.bits().div_ceil(64) as usize)
            .ok_or(LIMIT)?;
        let group = self.groups.entry(known).or_default();
        let index = group.labels.len();
        let id = *group.labels.entry(trace).or_insert(index);
        if id == index {
            group.transcripts.push(Nat::ZERO);
        }
        let divisor = match tail {
            Some(t) => t.mass(span)?,
            None => width(span),
        };
        let scaled = mass * (&self.epsilon.1 - &self.epsilon.0);
        let contribution = &scaled / &divisor;
        if &contribution * divisor != scaled {
            return Err("nonintegral projection");
        }
        group.total += &scaled;
        group.transcripts[id] += scaled;
        group.edges.insert(i128::from(span.0));
        group.edges.insert(i128::from(span.1) + 1);
        group.parts.push(Part {
            span,
            transcript: id,
            contribution,
        });
        Ok(())
    }

    // Directly maximize (B+E)*y / ((u+y)(v+y)), where u=H-A, v=S-A
    // and y ranges from A to A+E. Its derivative changes sign at sqrt(uv).
    // This uses a different calculation from the compiler's slack minimum.
    fn cell(&self, b: &Nat, h: &Nat, s: &Nat, a: &Nat, e: &Nat) -> Result<()> {
        if a > s || a > h || b + a < h + s {
            return Err("inconsistent mass");
        }
        if b + a == h + s {
            return Ok(());
        }
        let (n, d) = &self.limit;
        let u = h - a;
        let v = s - a;
        let uv = &u * &v;
        let total = (b + e) * d;
        let high = a + e;
        let ok = if *s == Nat::ZERO {
            // Limit of point weights on an infinite ray. For positive
            // contamination x the reduced ratio is (B+E)/(H+x).
            *e == Nat::ZERO || total <= n * h
        } else if uv <= a * a {
            total * a <= n * h * s
        } else if uv >= &high * &high {
            total * high <= n * (h + e) * (s + e)
        } else {
            let linear = n * (&u + &v);
            if total <= linear {
                true
            } else {
                let residual = total - linear;
                &residual * &residual <= ((n * n * uv) << 2usize)
            }
        };
        if ok {
            Ok(())
        } else {
            Err("lift limit exceeded")
        }
    }

    pub(super) fn finish(&self, total: &Nat, tail: Option<&Tail>, work: &mut usize) -> Result<()> {
        let extra = total * &self.epsilon.0;
        for group in self.groups.values() {
            let edges: Vec<_> = group.edges.iter().copied().collect();
            // Recompute each span independently. Overlapping projections
            // contribute to the same individual label, including across leaves.
            for span in edges.windows(2) {
                *work = work.checked_sub(group.parts.len()).ok_or(LIMIT)?;
                let mut secret = Nat::ZERO;
                let mut joint = BTreeMap::<usize, Nat>::new();
                for part in &group.parts {
                    if (i128::from(part.span.0)..=i128::from(part.span.1)).contains(&span[0]) {
                        secret += &part.contribution;
                        *joint.entry(part.transcript).or_default() += &part.contribution;
                    }
                }
                for (id, a) in joint {
                    let h = &group.transcripts[id];
                    if let Some(t) = tail {
                        // For a fixed contamination split the threshold slack
                        // is affine in the point mass, so both extremes suffice.
                        for (num, den) in t.extremes(span[0], span[1])? {
                            self.cell(
                                &(&group.total * &den),
                                &(h * &den),
                                &(&secret * &num),
                                &(&a * &num),
                                &(&extra * &den),
                            )?;
                        }
                    } else {
                        self.cell(&group.total, h, &secret, &a, &extra)?;
                    }
                }
            }
        }
        Ok(())
    }
}

pub(super) fn verify(
    policy: &str,
    program: &str,
    module: Option<&[u8]>,
    proof: &[u8],
) -> Result<()> {
    inspect(policy, program, module, proof, |_, _, _, _| Ok(()))
}

pub(super) fn inspect(
    policy: &str,
    program: &str,
    module: Option<&[u8]>,
    proof: &[u8],
    mut leaf: impl FnMut(&Graph, &[Span], &Rules, Option<&Tail>) -> Result<()>,
) -> Result<()> {
    let magic = if module.is_some() {
        LIFT_MAGIC
    } else {
        ANALYSIS_MAGIC
    };
    let tree = frame(magic, policy, program, module.unwrap_or_default(), proof)?;
    let mut rules = Rules::default();
    let mut g = source::read(policy, program, Some(&mut rules))?;
    if rules.limits.is_empty() {
        return Err("missing lift rule");
    }
    let (density, tail) = match (rules.measure, module) {
        (Some(Measure::Uniform), Some(_)) => (None, None),
        (Some(Measure::Density(id)), Some(_)) => (Some(id), None),
        (Some(Measure::Telescoping), None) => (None, Some(Tail::rank(&mut g, &rules.limits)?)),
        _ => return Err("wrong probability profile"),
    };
    let validation = g.validation();
    if let Some(bytes) = module {
        if bytes != wasm::expected(&g, &validation) {
            return Err("Wasm mismatch");
        }
    }
    let mut total = Nat::ZERO;
    let mut space = 131_072usize;
    let is_count = |id: usize| id < g.inputs && g.code[id].0 == super::Ty::Int;
    let axis = |id| tail.as_ref().filter(|_| is_count(id));
    cover::check(
        &g,
        &validation,
        tree,
        tail.as_ref().map(Tail::last),
        |graph, row| {
            leaf(graph, row, &rules, tail.as_ref())?;
            let mut mass = match density {
                Some(id) => {
                    let w = constant(row[id])?;
                    if w <= 0 {
                        return Err("nonpositive density");
                    }
                    Nat::from(w as u64)
                }
                None => Nat::from(1u8),
            };
            for (i, &range) in row[..graph.inputs].iter().enumerate() {
                mass *= match axis(i) {
                    Some(t) => t.mass(range)?,
                    None => width(range),
                };
            }
            total += &mass;
            for rule in &mut rules.limits {
                rule.record(graph, row, &mass, axis(rule.target), &mut space)?;
            }
            Ok(())
        },
    )?;
    rules.finish(&total, tail.as_ref(), is_count, &mut 1_000_000)
}

impl Rules {
    pub(super) fn finish(
        self,
        total: &Nat,
        tail: Option<&Tail>,
        is_count: impl Fn(usize) -> bool,
        work: &mut usize,
    ) -> Result<()> {
        for rule in self.limits {
            rule.finish(total, tail.filter(|_| is_count(rule.target)), work)?;
        }
        Ok(())
    }
}
