//! Proof nodes carry split decisions, never trusted facts. The initial box,
//! classification of every leaf and all global obligations are reconstructed.
use super::{Graph, Op, Result, Scope, Ty};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct Span(pub i64, pub i64);
const ZERO: Span = Span(0, 0);
const ONE: Span = Span(1, 1);
const BIT: Span = Span(0, 1);
fn outcome(always: bool, never: bool) -> Span {
    if always {
        ONE
    } else if never {
        ZERO
    } else {
        BIT
    }
}
pub(super) fn transfer(op: Op, row: &[Span]) -> Result<Span> {
    Ok(match op {
        Op::Input => unreachable!(),
        Op::Literal(n) => Span(n, n),
        Op::Not(a) => Span(1 - row[a].1, 1 - row[a].0),
        Op::Select(g, a, b) => match row[g] {
            ONE => row[a],
            ZERO => row[b],
            _ => Span(row[a].0.min(row[b].0), row[a].1.max(row[b].1)),
        },
        Op::Binary(kind, a, b) => {
            let (Span(l, h), Span(u, v)) = (row[a], row[b]);
            let equal = a == b || (l == h && u == v && l == u);
            let apart = h < u || v < l;
            match kind {
                "==" => outcome(equal, apart),
                "!=" => outcome(apart, equal),
                "<" => outcome(h < u, a == b || l >= v),
                ">" => outcome(l > v, a == b || h <= u),
                "<=" => outcome(a == b || h <= u, l > v),
                ">=" => outcome(a == b || l >= v, h < u),
                "&&" => Span(l & u, h & v),
                "||" => Span(l | u, h | v),
                "-" if a == b => ZERO,
                _ => {
                    // Independent checked-word replay. For these operators
                    // the extrema occur among the four pairs of endpoints.
                    let mut range = Span(i64::MAX, i64::MIN);
                    for x in [l, h] {
                        for y in [u, v] {
                            let z = match kind {
                                "+" => x.checked_add(y),
                                "-" => x.checked_sub(y),
                                "*" => x.checked_mul(y),
                                "/" if y > 0 && u == v => x.checked_div_euclid(y),
                                _ => None,
                            }
                            .ok_or("unproved arithmetic")?;
                            range.0 = range.0.min(z);
                            range.1 = range.1.max(z);
                        }
                    }
                    range
                }
            }
        }
    })
}

type Key = Vec<i64>;
#[derive(Default)]
pub(super) struct Group {
    authorized: BTreeMap<Key, Key>,
    traces: BTreeMap<Key, Vec<Vec<Span>>>,
}
pub(super) type Groups = BTreeMap<Key, Group>;

// Independently propagate agreement from explicitly granted input words.
// 0 means no agreement, 1 means authorized, 2 means already known.
enum Check {
    Structural,
    Classes,
    ClassesAndAuthority,
}
fn obligations(g: &Graph, s: &Scope) -> Check {
    let mut agreement = vec![0u8; g.code.len()];
    for &i in &s.allow {
        if i < g.inputs {
            agreement[i] = 1;
        }
    }
    for &i in &s.known {
        if i < g.inputs {
            agreement[i] = 2;
        }
    }
    for (i, &(_, op)) in g.code.iter().enumerate().skip(g.inputs) {
        agreement[i] = match op {
            Op::Literal(_) => 2,
            Op::Input => unreachable!(),
            Op::Not(a) => agreement[a],
            Op::Binary(_, a, b) => agreement[a].min(agreement[b]),
            Op::Select(a, b, c) => agreement[a].min(agreement[b]).min(agreement[c]),
        };
    }
    let mut bits = 0;
    for &i in &s.trace {
        if agreement[i] == 0 {
            return Check::ClassesAndAuthority;
        }
        if agreement[i] == 1 {
            bits += if g.code[i].0 == Ty::Int { 64 } else { 1 };
        }
    }
    if s.targets.is_empty() && s.bits.is_none_or(|b| bits <= b) {
        Check::Structural
    } else {
        Check::Classes
    }
}

fn record(
    s: &Scope,
    groups: &mut Groups,
    row: &[Span],
    inputs: usize,
    check: &Check,
) -> Result<()> {
    if matches!(check, Check::Structural) {
        return Ok(());
    }

    let key = |ids: &[usize]| {
        ids.iter()
            .map(|&i| {
                if row[i].0 == row[i].1 {
                    Ok(row[i].0)
                } else {
                    Err("unresolved observation")
                }
            })
            .collect::<Result<Key>>()
    };
    let group = groups.entry(key(&s.known)?).or_default();
    let trace = key(&s.trace)?;
    if matches!(check, Check::ClassesAndAuthority)
        && group
            .authorized
            .entry(key(&s.allow)?)
            .or_insert_with(|| trace.clone())
            != &trace
    {
        return Err("unauthorized distinction");
    }
    charge(
        group,
        trace,
        s.bits,
        s.targets.iter().map(|&(i, _)| (i, row[i])),
        inputs,
    )
}

pub(super) fn charge(
    group: &mut Group,
    trace: Key,
    bits: Option<u32>,
    targets: impl ExactSizeIterator<Item = (usize, Span)>,
    inputs: usize,
) -> Result<()> {
    let sets = group
        .traces
        .entry(trace)
        .or_insert_with(|| vec![vec![]; targets.len()]);
    for (pieces, (target, span)) in sets.iter_mut().zip(targets) {
        if target >= inputs && span.0 != span.1 {
            return Err("unresolved target");
        }
        pieces.push(span);
    }
    if bits.is_some_and(|b| group.traces.len() > 1usize.checked_shl(b).unwrap_or(usize::MAX)) {
        return Err("budget exceeded");
    }
    Ok(())
}

// The raw target's projection is exact on a wholly legal Cartesian box.
// A derived target must be constant. Count overlapping projections only once.
fn support(pieces: &mut [Span]) -> u128 {
    pieces.sort_unstable();
    let mut end = i128::from(i64::MIN) - 1;
    let mut n = 0;
    for &Span(l, h) in pieces.iter() {
        let hi = i128::from(h);
        if hi > end {
            n += (hi - end.max(i128::from(l) - 1)) as u128;
            end = hi;
        }
    }
    n
}
pub(super) fn finish(targets: &[(usize, Option<u32>)], groups: Groups) -> Result<()> {
    for mut g in groups.into_values() {
        for (i, &(_, minimum)) in targets.iter().enumerate() {
            let required = match minimum {
                Some(n) => u128::from(n),
                None => {
                    let mut union: Vec<_> = g
                        .traces
                        .values()
                        .flat_map(|v| v[i].iter().copied())
                        .collect();
                    support(&mut union)
                }
            };
            if g.traces.values_mut().any(|v| support(&mut v[i]) < required) {
                return Err("support violation");
            }
        }
    }
    Ok(())
}

pub(super) fn check(
    g: &Graph,
    validation: &[bool],
    mut data: &[u8],
    last_rank: Option<i64>,
    mut leaf: impl FnMut(&Graph, &[Span]) -> Result<()>,
) -> Result<()> {
    let mut pending = vec![g.code[..g.inputs]
        .iter()
        .map(|(ty, _)| {
            if *ty == Ty::Bool {
                BIT
            } else if let Some(last) = last_rank {
                Span(0, last)
            } else {
                Span(i64::MIN, i64::MAX)
            }
        })
        .collect::<Vec<_>>()];
    let checks: Vec<_> = g.scopes.iter().map(|s| obligations(g, s)).collect();
    let mut groups: Vec<_> = g.scopes.iter().map(|_| Groups::default()).collect();
    let mut row = vec![ZERO; g.code.len()];
    let weight: usize = g
        .scopes
        .iter()
        .map(|s| 16 + s.known.len() + s.allow.len() + s.trace.len() + s.targets.len())
        .sum();
    let (mut nodes, mut work, mut storage) = (8191usize, 4_000_000usize, 131_072usize);
    let mut inhabited = false;
    while let Some(mut inputs) = pending.pop() {
        nodes = nodes.checked_sub(1).ok_or("node limit")?;
        let (&tag, tail) = data.split_first().ok_or("incomplete cover")?;
        data = tail;
        if tag == 2 {
            let (split, rest) = data.split_at_checked(9).ok_or("short split")?;
            data = rest;
            let axis = usize::from(split[0]);
            let pivot = i64::from_le_bytes(split[1..].try_into().map_err(|_| "pivot")?);
            let &Span(lo, hi) = inputs.get(axis).ok_or("bad axis")?;
            if !(lo..hi).contains(&pivot) {
                return Err("empty child");
            }
            inputs[axis] = Span(pivot + 1, hi);
            pending.push(inputs.clone());
            inputs[axis] = Span(lo, pivot);
            pending.push(inputs);
            continue;
        }
        work = work.checked_sub(row.len() + weight).ok_or("work limit")?;
        row[..inputs.len()].copy_from_slice(&inputs);
        for phase in [true, false] {
            for (id, &(_, op)) in g.code.iter().enumerate().skip(g.inputs) {
                if validation[id] == phase {
                    row[id] = transfer(op, &row)?;
                }
            }
            if phase {
                if tag == 0 && g.assumptions.iter().any(|&i| row[i] == ZERO) {
                    break;
                }
                if tag != 1 || !g.assumptions.iter().all(|&i| row[i] == ONE) {
                    return Err("invalid classification");
                }
            } else {
                inhabited = true;
                storage = storage.checked_sub(weight).ok_or("storage limit")?;
                for ((s, cells), check) in g.scopes.iter().zip(&mut groups).zip(&checks) {
                    record(s, cells, &row, g.inputs, check)?;
                }
                leaf(g, &row)?;
            }
        }
    }
    if !data.is_empty() || !inhabited {
        return Err("trailing proof or empty domain");
    }
    for (s, cells) in g.scopes.iter().zip(groups) {
        finish(&s.targets, cells)?;
    }
    Ok(())
}
