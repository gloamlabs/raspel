//! Preserve the observable trace, including slot order and silence.
//! Rewrite roots only. In particular, assumptions always use the original SSA.
use crate::{
    policy::Policy,
    symbolic::{self, Rewrite, Values},
    Inst, Program, Result, Ty,
};

use std::collections::HashMap;

const MAX_QUERIES: usize = 64;
// One disjunction can prove more roots than we can afford to check
// individually. Keep its size bounded separately from solver calls.
const MAX_JOINT_ROOTS: usize = 256;
const MAX_CANDIDATES: usize = 16;

#[derive(Clone, Copy)]
pub(super) struct Slot {
    pub tag: Option<usize>,
    pub value: usize,
    pub remask: bool,
}

pub(super) struct Plan {
    pub slots: Vec<Slot>,
    pub live: Vec<bool>,
    pub before: usize,
    pub rewrites: usize,
    pub queries: usize,
}

fn mark(program: &Program, roots: impl Iterator<Item = usize>) -> Vec<bool> {
    let mut live = vec![false; program.code.len()];
    let mut stack: Vec<_> = roots.collect();
    while let Some(id) = stack.pop() {
        if !live[id] {
            live[id] = true;
            stack.extend_from_slice(&program.code[id].args);
        }
    }
    live
}

fn slice(program: &Program, policy: &Policy, slots: &[Slot]) -> Vec<bool> {
    let guards = policy.assumptions.iter().copied();
    let outputs = slots
        .iter()
        .flat_map(|s| s.tag.into_iter().chain([s.value]));
    mark(program, guards.chain(outputs))
}

fn count(live: &[bool]) -> usize {
    live.iter().filter(|&&x| x).count()
}

// Rank nearby typed subexpressions when many outputs compete for solver
// time. Bound the search even on deeply shared graphs. This is a hint only.
fn nearby(program: &Program, values: &Values, root: usize) -> Vec<usize> {
    let mut stack = program.code[root].args.clone();
    let mut numbers = Vec::new();
    while let Some(id) = stack.pop() {
        if numbers.len() == 32 {
            break;
        }
        let number = values.number(id);
        if !numbers.contains(&number) {
            numbers.push(number);
            stack.extend_from_slice(&program.code[id].args);
        }
    }
    numbers
}

impl Plan {
    // Prove the unmasked values equal for arbitrary inputs. Each slot
    // keeps its own tag and uses its own operand under that same mask.
    fn guarded_choices(
        &mut self,
        program: &Program,
        policy: &Policy,
        values: &Values,
    ) -> Result<bool> {
        let mut proposals = Vec::with_capacity(self.slots.len());
        for slot in &self.slots {
            let mask = &program.code[slot.value];
            let [guard, original, pad] = *mask.args.as_slice() else {
                return Ok(false);
            };
            if slot.tag != Some(guard)
                || mask.op != "select"
                || program.code[pad].op != "const false"
            {
                return Ok(false);
            }
            let Some(replacement) = values.choice_operand(program, original) else {
                return Ok(false);
            };
            proposals.push(Rewrite {
                original,
                replacement,
                when: None,
            });
        }
        let mut slots = self.slots.clone();
        for (slot, pair) in slots.iter_mut().zip(&proposals) {
            slot.value = pair.replacement;
            slot.remask = true;
        }
        let live = slice(program, policy, &slots);
        if count(&live) >= self.before || live.iter().zip(&self.live).any(|(&n, &o)| n && !o) {
            return Ok(false);
        }
        // Require a single common formula before spending a query. A
        // mismatch must never trigger an unbounded concrete disjunction.
        let Some(proved) = symbolic::check_repeated_choices(program, values, &proposals)? else {
            return Ok(false);
        };
        self.queries += 1;
        if !proved {
            return Ok(false);
        }
        self.rewrites = slots.len();
        self.slots = slots;
        self.live = live;
        Ok(true)
    }

    pub fn make(program: &mut Program, policy: &Policy, optimize: bool) -> Result<Self> {
        let slots: Vec<_> = program
            .releases
            .iter()
            .map(|s| Slot {
                tag: s.enabled,
                value: s.reg,
                remask: false, // Front end already masks each original payload.
            })
            .collect();
        let live = slice(program, policy, &slots);
        let mut plan = Self {
            before: count(&live),
            live,
            slots,
            rewrites: 0,
            queries: 0,
        };
        if !optimize {
            return Ok(plan);
        }
        let literals = program.code.len();
        for op in ["const false", "const true"] {
            program.code.push(Inst {
                at: 0,
                ty: Ty::Bool,
                op: op.into(),
                args: vec![],
            });
        }
        plan.live.resize(program.code.len(), false);
        let values = Values::new(program);
        if plan.slots.len() >= MAX_QUERIES && plan.guarded_choices(program, policy, &values)? {
            return Ok(plan);
        }
        let mut proposals = vec![];
        let mut targets = vec![];
        let mut earlier = vec![];
        // Visit shared roots in first-use order. Collect every use before
        // applying the query cap, or a late slot can keep the old slice live.
        let mut groups = Vec::new();
        let mut indices = HashMap::new();
        for (idx, release) in program.releases.iter().enumerate() {
            for (original, is_tag, when) in release
                .enabled
                .into_iter()
                .map(|id| (id, true, None))
                .chain([(release.reg, false, release.enabled)])
            {
                // Exact typed value numbers establish equality of both the
                // original expression and its guard in every execution.
                // Keep the first actual use as the solver obligation.
                let receiver = release.receiver.as_str();
                let key = (
                    receiver,
                    values.number(original),
                    is_tag,
                    when.map(|r| values.number(r)),
                );
                let group = *indices.entry(key).or_insert_with(|| {
                    groups.push(((receiver, original, is_tag, when), Vec::new()));
                    groups.len() - 1
                });
                groups[group].1.push(idx);
            }
        }
        let mut fact_indexes = HashMap::new();
        let mut joint_possible = plan.slots.iter().all(|s| s.tag.is_none());
        let mut searches = Vec::new();
        let mut needed = 0;
        for (key, members) in &groups {
            let (receiver, original, is_tag, when) = *key;
            let scope = policy
                .scopes
                .iter()
                .find(|s| s.name == receiver)
                .ok_or("unbound native recipient")?;
            let inst = &program.code[original];
            if inst.args.is_empty() {
                continue;
            }
            // A useful permission can occur anywhere in a wide policy.
            // Index each recipient once, then look up bounded local matches
            // before truncating. The solver still checks every substitution.
            let facts = scope.allowed.iter().chain(&scope.known).copied();
            let mut preferred = Vec::new();
            if scope.allowed.len() + scope.known.len() > MAX_CANDIDATES {
                let index = fact_indexes.entry(receiver).or_insert_with(|| {
                    let mut index = HashMap::new();
                    for (rank, id) in facts.clone().enumerate() {
                        index.entry(values.number(id)).or_insert((rank, id));
                    }
                    index
                });
                for number in nearby(program, &values, original) {
                    if let Some(&(rank, id)) = index.get(&number) {
                        if inst.ty == program.code[id].ty {
                            preferred.push((rank, id));
                        }
                    }
                }
                preferred.sort_unstable();
            }
            let fallback = facts
                .chain(earlier.iter().rev().copied())
                .take(MAX_CANDIDATES);
            let candidates = preferred
                .iter()
                .map(|&(_, id)| id)
                .chain(fallback.filter(|&id| !preferred.iter().any(|&(_, p)| p == id)))
                .take(MAX_CANDIDATES)
                .chain(literals..literals + 2)
                .filter(|&id| original != id && inst.ty == program.code[id].ty)
                .collect::<Vec<_>>();
            earlier.push(original);
            if !candidates.is_empty() {
                // Beyond the individual budget, extend only an existing
                // tuple of unconditional selects. A later non-select must
                // not prevent the earlier tuple from being checked.
                if searches.len() >= MAX_QUERIES && inst.op != "select" {
                    break;
                }
                joint_possible &= inst.op == "select";
                needed += candidates.len() * if when.is_some() { 2 } else { 1 };
                searches.push((original, is_tag, when, members, candidates));
                if searches.len() == MAX_JOINT_ROOTS
                    || (!joint_possible && searches.len() == MAX_QUERIES)
                {
                    break;
                }
            }
        }
        // Under pressure give each root a turn before trying its next
        // candidate. Preserve the original search order on small graphs.
        let mut order = Vec::new();
        let oversubscribed = needed > MAX_QUERIES;
        for (original, is_tag, when, members, mut candidates) in searches {
            if oversubscribed {
                let local = nearby(program, &values, original);
                candidates.sort_by_key(|&id| !local.contains(&values.number(id)));
            }
            for (rank, replacement) in candidates.into_iter().enumerate() {
                order.push((rank, original, is_tag, when, members, replacement));
            }
        }
        if oversubscribed {
            order.sort_by_key(|item| item.0);
        }
        // Try the leading candidates together on wide, unconditional
        // tuples. A failed attempt consumes one query from the same cap.
        // Limit speculation to routing decisions. A negated predicate, for
        // example, often contains the best candidate with opposite polarity.
        if oversubscribed && joint_possible {
            let mut slots = plan.slots.clone();
            let mut joint = Vec::new();
            for &(rank, original, is_tag, when, members, replacement) in &order {
                if rank != 0 || is_tag || when.is_some() {
                    break;
                }
                joint.push(Rewrite {
                    original,
                    replacement,
                    when: None,
                });
                for &index in members {
                    slots[index].value = replacement;
                }
            }
            if joint.len() >= 2 {
                let live = slice(program, policy, &slots);
                if count(&live) < plan.before
                    && policy.inputs.iter().all(|&id| !live[id] || plan.live[id])
                {
                    plan.queries += 1;
                    if let Some(proof) =
                        symbolic::check_joint_rewrite(program, policy, &values, &joint)?
                    {
                        // The query cap bounds speculation, not the number
                        // of exact instances of a proven universal formula.
                        let mut extended = false;
                        if joint.len() == MAX_JOINT_ROOTS {
                            for (key, members) in &groups {
                                let (_, original, is_tag, when) = *key;
                                if is_tag || when.is_some() || slots[members[0]].value != original {
                                    continue;
                                }
                                if let Some(value) = proof.instantiate(program, &values, original) {
                                    for &index in members {
                                        slots[index].value = value;
                                    }
                                    extended = true;
                                }
                            }
                        }
                        plan.live = if extended {
                            slice(program, policy, &slots)
                        } else {
                            live
                        };
                        plan.slots = slots;
                        plan.rewrites = plan
                            .slots
                            .iter()
                            .zip(&program.releases)
                            .filter(|(new, old)| new.value != old.reg)
                            .count();
                        return Ok(plan);
                    }
                }
            }
        }
        let remaining = MAX_QUERIES - plan.queries;
        for (_, original, is_tag, when, members, replacement) in order {
            if proposals.len() == remaining {
                break;
            }
            let check = proposals.len();
            proposals.push(Rewrite {
                original,
                replacement,
                when,
            });
            // An unconditional equality also proves that the candidate
            // is zero on absent worlds, even if that follows only from
            // domain assumptions. Otherwise we must reapply the mask.
            let full = if when.is_some() && proposals.len() < remaining {
                proposals.push(Rewrite {
                    original,
                    replacement,
                    when: None,
                });
                Some(check + 1)
            } else {
                None
            };
            targets.push((members, is_tag, check, full));
        }

        plan.queries += proposals.len();
        let proved = symbolic::check_rewrites(program, policy, &proposals)?;
        let mut cost = plan.before;
        // Recompute the whole slice for each proven alternative to account
        // for shared work. Never introduce a previously unused input.
        for (members, is_tag, check, full) in targets {
            let proposal = &proposals[check];
            let exact = full.is_some_and(|i| proved[i]);
            if !proved[check] && !exact {
                continue;
            }
            // Only the targeted field is shared. A shared presence bit
            // can guard different payloads, each with its own mask.
            // Equal expressions can have different register IDs. Restore
            // each complete slot if the trial fails the cost test.
            let old: Vec<_> = members.iter().map(|&idx| plan.slots[idx]).collect();
            for &idx in members {
                if is_tag {
                    plan.slots[idx].tag = Some(proposal.replacement);
                } else {
                    plan.slots[idx].value = proposal.replacement;
                    plan.slots[idx].remask = proposal.when.is_some() && !exact;
                }
            }
            let next = slice(program, policy, &plan.slots);
            let new_cost = count(&next);
            if new_cost < cost && policy.inputs.iter().all(|&id| !next[id] || plan.live[id]) {
                plan.live = next;
                cost = new_cost;
            } else {
                for (&idx, previous) in members.iter().zip(old) {
                    plan.slots[idx] = previous;
                }
            }
        }
        plan.rewrites = plan
            .slots
            .iter()
            .zip(&program.releases)
            .map(|(new, old)| {
                usize::from(new.tag != old.enabled) + usize::from(new.value != old.reg)
            })
            .sum();
        Ok(plan)
    }

    pub fn live_count(&self) -> usize {
        count(&self.live)
    }
}
