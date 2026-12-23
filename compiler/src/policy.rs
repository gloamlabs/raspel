//! Trusted policy expressions may depend only on declared input registers.
#[cfg(test)]
use super::parser;
use super::{parser_mode, require, Block, Program, Result, Ty};

#[derive(Clone)]
pub struct Gate {
    pub line: usize,
    pub prefix: usize, // Columns visible before this slot, excluding its own tag.
    pub request: bool,
}

#[derive(Clone)]
pub struct Minimum {
    pub target: usize,
    pub count: u32,
    pub line: usize,
}

#[derive(Clone, Default)]
pub struct Scope {
    pub name: String,
    pub members: Vec<usize>,
    // A capability projects a subset of one observer's trace. It has
    // its own contract and cannot receive messages or join a coalition.
    pub target: Option<usize>,
    parent: Option<usize>,
    pub budget: u32,
    pub unlimited: bool,
    pub datagram_limit: Option<u32>,
    pub known: Vec<usize>,
    pub allowed: Vec<usize>,
    pub protected: Vec<(usize, usize)>, // (target register, policy line)
    pub minimums: Vec<Minimum>,
    pub trace: Vec<usize>,
    pub gates: Vec<Gate>,
}

impl Scope {
    fn record(&mut self, e: &super::Release) {
        if let Some(tag) = e.enabled {
            self.gates.push(Gate {
                line: e.line,
                prefix: self.trace.len(),
                request: e.request,
            });
            self.trace.push(tag);
        }
        self.trace.push(e.reg);
    }

    pub fn individual(&self) -> bool {
        self.target.is_none() && self.members.is_empty()
    }
}

#[derive(Clone, Default)]
pub struct Policy {
    pub inputs: Vec<usize>,
    pub assumptions: Vec<usize>,
    pub scopes: Vec<Scope>,
}

impl Policy {
    pub fn requires_grants(&self) -> bool {
        self.scopes.iter().any(|s| s.target.is_some())
    }

    pub fn has_capability(&self, name: &str) -> bool {
        self.scopes
            .iter()
            .any(|s| s.name == name && s.target.is_some())
    }

    fn index(&self, name: &str) -> Result<usize> {
        self.scopes
            .iter()
            .position(|s| s.name == name)
            .ok_or_else(|| format!("unknown observer, group or capability '{name}'"))
    }

    fn route(&mut self, releases: &[super::Release]) -> Result<()> {
        let restricted = self.requires_grants();
        for e in releases {
            let i = self
                .index(&e.receiver)
                .map_err(|s| format!("release line {}: {s}", e.line))?;
            if !self.scopes[i].individual() {
                return Err(format!(
                    "line {}: recipient must be an individual observer",
                    e.line
                ));
            }
            let cap = match &e.via {
                Some(name) => {
                    let c = self
                        .index(name)
                        .map_err(|e2| format!("line {}: {e2}", e.line))?;
                    if self.scopes[c].target != Some(i) {
                        return Err(format!(
                            "line {}: '{}' is not a capability for '{}'",
                            e.line, name, e.receiver
                        ));
                    }
                    if self.scopes[c].datagram_limit.is_some() != e.emit {
                        return Err(format!(
                            "line {}: emit and datagram capability must be used together",
                            e.line
                        ));
                    }
                    Some(c)
                }
                None if restricted => {
                    return Err(format!(
                        "line {}: expected 'via NAME' on every release under a capability policy",
                        e.line
                    ))
                }
                None => None,
            };
            for (j, s) in self.scopes.iter_mut().enumerate() {
                if j == i || s.members.contains(&i) {
                    s.record(e);
                }
            }
            // Derivation never resets history. Siblings charge one common
            // ancestor even if a recipient already knows the answer.
            let mut next = cap;
            while let Some(c) = next {
                let scope = &mut self.scopes[c];
                scope.record(e);
                next = scope.parent;
            }
        }
        Ok(())
    }

    // Each program has a private namespace. Only policy inputs cross step boundaries.
    pub fn link(&mut self, graph: &mut Program, mut step: Program) -> Result<()> {
        let inputs: std::collections::HashMap<_, _> = self
            .inputs
            .iter()
            .map(|&r| (graph.code[r].op.clone(), r))
            .collect();
        let mut ids = Vec::with_capacity(step.code.len());
        for mut inst in step.code {
            let r = if let Some(name) = inst.op.strip_prefix("input ") {
                let &id = inputs
                    .get(&inst.op)
                    .ok_or_else(|| format!("program input '{name}' missing from trusted policy"))?;
                if graph.code[id].ty != inst.ty {
                    return Err(format!(
                        "line {}: type mismatch for input '{name}'",
                        inst.at
                    ));
                }
                id
            } else {
                for arg in &mut inst.args {
                    *arg = ids[*arg];
                }
                graph.code.push(inst);
                graph.code.len() - 1
            };
            ids.push(r);
        }
        for e in &mut step.releases {
            e.reg = ids[e.reg];
            e.enabled = e.enabled.map(|r| ids[r]);
        }
        self.route(&step.releases)?;
        graph.releases.extend(step.releases);
        Ok(())
    }
}

pub fn parse(source: &str) -> Result<(Program, Policy)> {
    parse_mode(source, false)
}

pub fn parse_mode(source: &str, arithmetic: bool) -> Result<(Program, Policy)> {
    let mut graph = Program {
        code: vec![],
        releases: vec![],
    };
    let policy = append_mode(source, &mut graph, arithmetic, None)?;
    Ok((graph, policy))
}

// Append one isolated policy namespace, allocating fresh SSA registers.
pub(crate) fn append(source: &str, graph: &mut Program) -> Result<Policy> {
    append_mode(source, graph, false, None)
}

// Only the lift entry point accepts probability declarations. Other backends
// cannot parse a contract and accidentally drop its probabilistic rules.
pub(crate) enum Measure {
    Uniform,
    Density(usize),
    Telescoping,
}

pub(crate) struct Lift {
    pub scope: usize,
    pub target: usize,
    pub bound: crate::weighted::Bound,
}

#[derive(Default)]
struct Probability {
    measure: Option<Measure>,
    limits: Vec<Lift>,
}

pub(crate) fn parse_lift(source: &str) -> Result<(Program, Policy, Measure, Vec<Lift>)> {
    let mut graph = Program {
        code: vec![],
        releases: vec![],
    };
    let mut probability = Probability::default();
    let policy = append_mode(source, &mut graph, true, Some(&mut probability))?;
    let measure = probability
        .measure
        .ok_or("expected a measure for symbolic lift")?;
    if probability.limits.is_empty() {
        return Err("expected max_lift or max_lift_robust".into());
    }
    Ok((graph, policy, measure, probability.limits))
}

fn ratio(p: &mut super::Parser, decimal: bool) -> String {
    let mut value = p.take().text;
    if p.peek() == "/" || (decimal && p.peek() == ".") {
        value.push_str(&p.take().text);
        value.push_str(&p.take().text);
    }
    value
}

fn append_mode(
    source: &str,
    graph: &mut Program,
    arithmetic: bool,
    mut probability: Option<&mut Probability>,
) -> Result<Policy> {
    let mut p = parser_mode(source, arithmetic)?;
    let mut policy = Policy::default();
    let mut b = Block {
        code: std::mem::take(&mut graph.code),
        ..Block::default()
    };
    while p.peek() != "<end>" {
        let op = p.take();
        match op.text.as_str() {
            "input" => {
                let name = p.name()?;
                if b.vars.contains_key(&name.text) {
                    return Err(name.error("duplicate policy input"));
                }
                p.expect(":")?;
                let ty = p.ty()?;
                let r = b.emit(op.line, ty, &format!("input {}", name.text), vec![]);
                b.vars.insert(name.text, r);
                policy.inputs.push(r.id);
            }
            "let" => p.binding(&mut b)?,
            "assume" => {
                let r = p.expr(&mut b, 0, 0)?;
                require(&op, r.ty, Ty::Bool)?;
                policy.assumptions.push(r.id);
            }
            "observer" | "coalition" | "capability" => {
                let name = p.name()?;
                if policy.index(&name.text).is_ok() {
                    return Err(name.error("duplicate scope"));
                }
                // Parents must exist already. This keeps the chain acyclic.
                let parent = if op.text == "capability" && p.peek() == "from" {
                    p.take();
                    let key = p.name()?;
                    let idx = policy.index(&key.text).map_err(|e| key.error(&e))?;
                    if policy.scopes[idx].target.is_none() {
                        return Err(key.error("expected a parent capability"));
                    }
                    if policy.scopes[idx].datagram_limit.is_some() {
                        return Err(key.error("a datagram capability must be a leaf"));
                    }
                    Some(idx)
                } else {
                    None
                };
                let target = if let Some(idx) = parent {
                    policy.scopes[idx].target
                } else if op.text == "capability" {
                    p.expect("to")?;
                    let receiver = p.name()?;
                    let i = policy
                        .index(&receiver.text)
                        .map_err(|e| receiver.error(&e))?;
                    if !policy.scopes[i].individual() {
                        return Err(
                            receiver.error("a capability must target an individual observer")
                        );
                    }
                    Some(i)
                } else {
                    None
                };
                let mut members = vec![];
                if op.text == "coalition" {
                    while p.peek() != "budget" {
                        let member = p.name()?;
                        let i = policy.index(&member.text).map_err(|e| member.error(&e))?;
                        if !policy.scopes[i].individual() || members.contains(&i) {
                            return Err(member.error("expected distinct individual observers"));
                        }
                        members.push(i);
                    }
                    if members.len() < 2 {
                        return Err(name.error("coalition requires at least two members"));
                    }
                }
                p.expect("budget")?;
                let k = p.take();
                let unlimited = arithmetic && k.text == "unlimited";
                let budget = if unlimited {
                    0
                } else {
                    k.text
                        .parse::<u32>()
                        .map_err(|_| k.error("expected a nonnegative integer budget"))?
                };
                let datagram_limit = if op.text == "capability" && p.peek() == "datagram" {
                    p.take();
                    let n = p.take();
                    Some(
                        n.text
                            .parse::<u32>()
                            .ok()
                            .filter(|&x| x > 0)
                            .ok_or_else(|| n.error("expected a positive datagram limit"))?,
                    )
                } else {
                    None
                };
                policy.scopes.push(Scope {
                    datagram_limit,
                    name: name.text,
                    members,
                    target,
                    parent,
                    budget,
                    unlimited,
                    ..Scope::default()
                });
            }
            "retain" => {
                let who = p.name()?;
                let i = policy.index(&who.text).map_err(|e| who.error(&e))?;
                let n = p.take();
                let count = n
                    .text
                    .parse::<u32>()
                    .ok()
                    .filter(|&k| k > 0)
                    .ok_or_else(|| n.error("expected a positive minimum up to 4294967295"))?;
                p.expect("values")?;
                p.expect("of")?;
                let target = p.expr(&mut b, 0, 0)?.id;
                policy.scopes[i].minimums.push(Minimum {
                    target,
                    count,
                    line: op.line,
                });
            }
            "allow" | "knows" | "preserve" => {
                let who = p.name()?;
                let i = policy.index(&who.text).map_err(|e| who.error(&e))?;
                let r = p.expr(&mut b, 0, 0)?;
                let s = &mut policy.scopes[i];
                match op.text.as_str() {
                    "allow" => s.allowed.push(r.id),
                    "preserve" => s.protected.push((r.id, op.line)),
                    _ if s.individual() => s.known.push(r.id),
                    _ if s.target.is_some() => {
                        return Err(op.error("capabilities have no implicit baseline"))
                    }
                    _ => return Err(op.error("coalitions inherit member baselines")),
                }
            }
            "measure" => {
                let prob = probability
                    .as_deref_mut()
                    .ok_or_else(|| op.error("measure requires raspelc lift"))?;
                if prob.measure.is_some() {
                    return Err(op.error("duplicate measure"));
                }
                prob.measure = Some(match p.take().text.as_str() {
                    "uniform" => Measure::Uniform,
                    "density" => {
                        let weight = p.expr(&mut b, 0, 0)?;
                        require(&op, weight.ty, Ty::Int)?;
                        Measure::Density(weight.id)
                    }
                    "telescoping" => Measure::Telescoping,
                    _ => return Err(op.error("expected uniform, density or telescoping")),
                });
            }
            "max_lift" | "max_lift_robust" => {
                let prob = probability.as_deref_mut().ok_or_else(|| {
                    op.error("probability requires a measure; use the weighted finite checker or raspelc lift")
                })?;
                let who = p.name()?;
                let scope = policy.index(&who.text).map_err(|e| who.error(&e))?;
                let limit = ratio(&mut p, false);
                let epsilon = if op.text == "max_lift_robust" {
                    ratio(&mut p, true)
                } else {
                    "0".into()
                };
                let bound = crate::weighted::bound(&limit, &epsilon)
                    .ok_or_else(|| op.error("expected limit >= 1 and epsilon in [0, 1)"))?;
                p.expect("of")?;
                let target = p.expr(&mut b, 0, 0)?.id;
                prob.limits.push(Lift {
                    scope,
                    target,
                    bound,
                });
            }
            "weights" => {
                return Err(
                    op.error("probability requires a measure; use the weighted finite checker")
                )
            }
            _ => return Err(op.error("unknown symbolic policy declaration")),
        }
        p.expect(";")?;
    }
    if policy.scopes.is_empty() {
        return Err("policy requires at least one observer".into());
    }
    for i in 0..policy.scopes.len() {
        for m in policy.scopes[i].members.clone() {
            let known = policy.scopes[m].known.clone();
            policy.scopes[i].known.extend(known);
        }
    }
    graph.code = b.code;
    Ok(policy)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_policy_inputs_cross_step_boundaries() {
        let (mut g, mut p) = parse(
            "input y: Bool; input x: Bool; observer a budget 1; observer b budget 1; coalition c a b budget 1;"
        ).unwrap();
        for src in [
            "input x: Bool; let r = !x; reveal r to a;",
            "input x: Bool; input y: Bool; let r = x == y; reveal r to b;",
        ] {
            p.link(&mut g, parser(src).unwrap().program().unwrap())
                .unwrap();
        }
        assert_eq!(g.code.len(), 4);
        assert_eq!(g.code[2].args, [1]);
        assert_eq!(g.code[3].args, [1, 0]);
        assert_eq!(p.scopes[0].trace, [2]);
        assert_eq!(p.scopes[1].trace, [3]);
        assert_eq!(p.scopes[2].trace, [2, 3]);
        assert!(parser("reveal r to a;").unwrap().program().is_err());
    }
}
