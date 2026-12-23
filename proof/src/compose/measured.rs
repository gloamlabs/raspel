//! Joint lift is evaluated on the common refinement. Reweight each
//! intersection using policy facts from the fresh verified operand.
use super::{Builder, Cell, Graph, Index, Result, Span, Summary, Ty};
use crate::probability::{self, Measure, Rules, Tail};
use num_bigint::BigUint as Nat;

#[derive(Clone)]
struct Projection {
    label: usize,
    baseline: usize,
    target: usize,
    derived: Option<usize>,
    bound: (Nat, Nat),
    epsilon: (Nat, Nat),
}

#[derive(Clone)]
pub(super) struct Model {
    analysis: bool,
    pub(super) counts: Vec<usize>,
    pub(super) extra: Vec<usize>,
    density: Option<usize>,
    projections: Vec<Projection>,
}

impl Model {
    pub(super) fn new(g: &Graph, rules: &Rules, indices: &[Index]) -> Result<Self> {
        let analysis = matches!(rules.measure, Some(Measure::Telescoping));
        let counts = (0..g.inputs)
            .filter(|&i| analysis && g.code[i].0 == Ty::Int)
            .collect();
        // Facts contain baseline and support values first. Append only the
        // density and derived lift targets. Raw targets follow the new axes.
        let mut offsets = vec![None; g.scopes.len()];
        let mut start = 0;
        for (label, index) in indices.iter().enumerate() {
            offsets[index.scope] = Some((label, start));
            start += 1 + g.scopes[index.scope]
                .targets
                .iter()
                .filter(|t| t.0 >= g.inputs)
                .count();
        }
        let mut extra = vec![];
        let mut fact = |id| {
            let offset = start + extra.len();
            extra.push(id);
            offset
        };
        let density = match rules.measure {
            Some(Measure::Density(id)) => Some(fact(id)),
            _ => None,
        };
        let projections = rules
            .limits
            .iter()
            .map(|rule| {
                // The builder always retains every scope with a lift obligation.
                let (label, baseline) = offsets[rule.scope].ok_or("untracked lift scope")?;
                Ok(Projection {
                    label,
                    baseline,
                    target: rule.target,
                    derived: (rule.target >= g.inputs).then(|| fact(rule.target)),
                    bound: rule.limit.clone(),
                    epsilon: rule.epsilon.clone(),
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            analysis,
            counts,
            extra,
            density,
            projections,
        })
    }

    pub(super) fn density(&self, cell: &Cell) -> Result<Nat> {
        let weight = self.density.map_or(1, |i| cell.facts[i]);
        if weight <= 0 {
            return Err("invalid density");
        }
        Ok(Nat::from(weight as u64))
    }

    pub(super) fn check(&self, cells: &[Cell]) -> Result<()> {
        match self.check_weighted(cells, None, &mut 1_000_000, None)? {
            None => Ok(()),
            Some(_) => Err("lift limit exceeded"),
        }
    }

    // Temporal weights are transported mass per point at the protected
    // epoch. Never reapply the initial density after a transition.
    pub(super) fn check_weighted(
        &self,
        cells: &[Cell],
        weights: Option<&[Nat]>,
        work: &mut usize,
        only: Option<usize>,
    ) -> Result<Option<usize>> {
        // An index identifies one complete lift rule (scope, target,
        // baseline, contamination and limit). Only speculative screens
        // may request a subset. Full validation always passes None.
        let projections = match only {
            Some(i) => std::slice::from_ref(self.projections.get(i).ok_or("invalid projection")?),
            None => &self.projections[..],
        };
        if weights.is_some_and(|w| self.analysis || w.len() != cells.len()) {
            return Err("invalid temporal measure");
        }
        if cells.is_empty() {
            return Err("empty common refinement");
        }
        let tail = if self.analysis {
            Some(Tail::common(
                self.counts.len(),
                cells
                    .iter()
                    .flat_map(|c| self.counts.iter().map(move |&i| c.axes[i])),
            )?)
        } else {
            None
        };
        let is_count = |i: usize| self.counts.contains(&i);
        let axis = |i| tail.as_ref().filter(|_| is_count(i));
        let mut rules = Rules::default();
        for p in projections {
            rules.add(p.label, p.target, p.bound.clone(), p.epsilon.clone())?;
        }
        let mut total = Nat::ZERO;
        let mut space = 131_072usize;
        for (index, cell) in cells.iter().enumerate() {
            let mut mass = match weights {
                Some(w) => w[index].clone(),
                None => self.density(cell)?,
            };
            let mut axes = cell.axes.clone();
            for (i, span) in axes.iter_mut().enumerate() {
                mass *= if let Some(t) = axis(i) {
                    *span = t.ranks(*span)?;
                    t.mass(*span)?
                } else {
                    probability::width(*span)
                };
            }
            total += &mass;
            for (rule, p) in rules.limits.iter_mut().zip(projections) {
                let span = match p.derived {
                    Some(i) => Span(cell.facts[i], cell.facts[i]),
                    None => axes[p.target],
                };
                rule.add_part(
                    vec![cell.facts[p.baseline]],
                    vec![i64::from(cell.labels[p.label])],
                    span,
                    &mass,
                    axis(p.target),
                    &mut space,
                )?;
            }
        }
        for (i, rule) in rules.limits.into_iter().enumerate() {
            match rule.finish(&total, axis(rule.target), work) {
                Err("lift limit exceeded") => return Ok(Some(only.unwrap_or(i))),
                result => result?,
            }
        }
        Ok(None)
    }
}

impl Summary {
    /// Check a complete RSPP v2 artifact, retaining an exact probability partition.
    pub fn verify_lift(policy: &str, program: &str, module: &[u8], proof: &[u8]) -> Result<Self> {
        Self::measured(policy, program, Some(module), proof)
    }

    /// Check a telescoping RSPA v1 analysis. This path never authorizes execution.
    pub fn verify_analysis(policy: &str, program: &str, proof: &[u8]) -> Result<Self> {
        Self::measured(policy, program, None, proof)
    }

    fn measured(policy: &str, program: &str, module: Option<&[u8]>, proof: &[u8]) -> Result<Self> {
        let mut builder = None;
        probability::inspect(policy, program, module, proof, |g, row, rules, tail| {
            Builder::record(&mut builder, policy, g, row, Some(rules), tail)
        })?;
        let mut result = builder.ok_or("empty domain")?.summary;
        result.compact();
        Ok(result)
    }

    pub(super) fn version(&self) -> u8 {
        match &self.model {
            None => 1,
            Some(m) if m.analysis => 3,
            Some(_) => 2,
        }
    }
}
