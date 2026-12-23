//! Fixed-history proofs over bounded mathematical Ints whose observations
//! and floors are thresholds on sums of the inputs, where the summed sets
//! are laminar: any two are disjoint or one contains the other. A balance
//! made of a held payment and the rest is the smallest example.
//!
//! Every comparison is constant on a product of intervals, one interval of
//! each summed set. Inside one such product the reachable values of any
//! summed set form a contiguous range: children partition their parent, so
//! propagate ranges up the tree and back down. Cells of equal transcript
//! are unions of products, and a floor counts the union of their ranges.
//! No solver, no sampling: an unsupported shape or too much work returns
//! `None` so the other provers decide.
use super::{Policy, Program, Result};
use crate::Ty;
use std::collections::BTreeMap;

const MAX_INPUTS: usize = 64;
// Products of intervals visited, times summed sets, for all scopes.
const MAX_WORK: usize = 16_000_000;
// Bytes of answers and ranges kept per scope (a rough upper estimate of what
// the maps and lists allocate), so memory stays bounded as well as time.
const MAX_STORED: usize = 256 << 20;
// Estimated bytes for a map entry and a list, besides their contents.
const ENTRY_BYTES: usize = 96;
const LIST_BYTES: usize = 24;
const SPAN_BYTES: usize = std::mem::size_of::<Span>();

/// Coefficients over policy input positions, plus a constant.
#[derive(Clone, Default)]
struct Form {
    constant: i128,
    terms: BTreeMap<usize, i128>,
}

fn form(
    graph: &Program,
    policy: &Policy,
    id: usize,
    memo: &mut Vec<Option<Option<Form>>>,
) -> Option<Form> {
    if let Some(done) = &memo[id] {
        return done.clone();
    }
    let v = &graph.code[id];
    let result = (|| {
        if v.ty != Ty::Int {
            return None;
        }
        match (v.op.as_str(), v.args.as_slice()) {
            (op, []) if op.starts_with("input ") => {
                let position = policy.inputs.iter().position(|&r| r == id)?;
                Some(Form {
                    constant: 0,
                    terms: BTreeMap::from([(position, 1)]),
                })
            }
            (op, []) => Some(Form {
                constant: op.strip_prefix("const ")?.parse().ok()?,
                terms: BTreeMap::new(),
            }),
            (op @ ("+" | "-"), &[a, b]) => {
                let mut sum = form(graph, policy, a, memo)?;
                let rhs = form(graph, policy, b, memo)?;
                let sign = if op == "+" { 1 } else { -1 };
                sum.constant = sum.constant.checked_add(rhs.constant.checked_mul(sign)?)?;
                for (k, c) in rhs.terms {
                    let entry = sum.terms.entry(k).or_insert(0);
                    *entry = entry.checked_add(c.checked_mul(sign)?)?;
                }
                sum.terms.retain(|_, c| *c != 0);
                Some(sum)
            }
            ("*", &[a, b]) => {
                let (x, y) = (form(graph, policy, a, memo)?, form(graph, policy, b, memo)?);
                let (mut f, k) = if x.terms.is_empty() {
                    (y, x.constant)
                } else if y.terms.is_empty() {
                    (x, y.constant)
                } else {
                    return None;
                };
                f.constant = f.constant.checked_mul(k)?;
                for c in f.terms.values_mut() {
                    *c = c.checked_mul(k)?;
                }
                f.terms.retain(|_, c| *c != 0);
                Some(f)
            }
            _ => None,
        }
    })();
    memo[id] = Some(result.clone());
    result
}

/// `sum(set) in [lo, hi]`, either end open as i128::MIN / i128::MAX.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Span(i128, i128);

impl Span {
    const ALL: Span = Span(i128::MIN, i128::MAX);
    fn meet(self, other: Span) -> Span {
        Span(self.0.max(other.0), self.1.min(other.1))
    }
    fn empty(self) -> bool {
        self.0 > self.1
    }
}

/// A comparison as a set of inputs and the values of their sum that make it true,
/// possibly negated.
struct Test {
    set: Vec<usize>,
    truth: Span,
    negated: bool,
}

fn comparison(
    graph: &Program,
    policy: &Policy,
    id: usize,
    memo: &mut Vec<Option<Option<Form>>>,
) -> Option<Test> {
    let v = &graph.code[id];
    if v.ty != Ty::Bool {
        return None;
    }
    if v.op == "!" {
        let mut t = comparison(graph, policy, *v.args.first()?, memo)?;
        t.negated = !t.negated;
        return Some(t);
    }
    let [a, b] = *v.args.as_slice() else {
        return None;
    };
    if !matches!(v.op.as_str(), ">=" | ">" | "<=" | "<" | "==" | "!=") {
        return None;
    }
    let (x, y) = (form(graph, policy, a, memo)?, form(graph, policy, b, memo)?);
    // x - y op 0, written as sign * sum(set) op k.
    let mut diff = x;
    diff.constant = diff.constant.checked_sub(y.constant)?;
    for (k, c) in y.terms {
        let entry = diff.terms.entry(k).or_insert(0);
        *entry = entry.checked_sub(c)?;
    }
    diff.terms.retain(|_, c| *c != 0);
    let sign = *diff.terms.values().next()?;
    if sign.abs() != 1 || diff.terms.values().any(|&c| c != sign) {
        return None;
    }
    // sign * S + constant op 0  =>  S op' k
    let k = diff.constant.checked_neg()?.checked_mul(sign)?;
    let op = if sign == 1 {
        v.op.as_str()
    } else {
        match v.op.as_str() {
            ">=" => "<=",
            ">" => "<",
            "<=" => ">=",
            "<" => ">",
            other => other,
        }
    };
    let (truth, negated) = match op {
        ">=" => (Span(k, i128::MAX), false),
        ">" => (Span(k.checked_add(1)?, i128::MAX), false),
        "<=" => (Span(i128::MIN, k), false),
        "<" => (Span(i128::MIN, k.checked_sub(1)?), false),
        "==" => (Span(k, k), false),
        "!=" => (Span(k, k), true),
        _ => return None,
    };
    Some(Test {
        set: diff.terms.keys().copied().collect(),
        truth,
        negated,
    })
}

struct Tree {
    sets: Vec<Vec<usize>>,
    parent: Vec<Option<usize>>,
    children: Vec<Vec<usize>>,
    /// Sets in an order where every child comes before its parent.
    upward: Vec<usize>,
}

impl Tree {
    fn index(&self, set: &[usize]) -> usize {
        self.sets
            .iter()
            .position(|s| s == set)
            .expect("set in family")
    }
}

fn laminar(inputs: usize, mut sets: Vec<Vec<usize>>) -> Option<Tree> {
    for i in 0..inputs {
        sets.push(vec![i]);
    }
    sets.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
    sets.dedup();
    let contains =
        |big: &[usize], small: &[usize]| small.iter().all(|x| big.binary_search(x).is_ok());
    for (i, a) in sets.iter().enumerate() {
        for b in &sets[i + 1..] {
            let overlap = a.iter().any(|x| b.binary_search(x).is_ok());
            if overlap && !contains(b, a) {
                return None;
            }
        }
    }
    // Sorted by size: the first strict superset after a set is its parent.
    let n = sets.len();
    let mut parent = vec![None; n];
    let mut children = vec![Vec::new(); n];
    for i in 0..n {
        if let Some(p) =
            (i + 1..n).find(|&j| sets[j].len() > sets[i].len() && contains(&sets[j], &sets[i]))
        {
            parent[i] = Some(p);
            children[p].push(i);
        }
    }
    Some(Tree {
        sets,
        parent,
        children,
        upward: (0..n).collect(),
    })
}

/// Reachable sums of every set, given its own constraint: subtree only, then
/// the whole forest. None if the product is empty.
fn reach(tree: &Tree, own: &[Span]) -> Option<Vec<Span>> {
    let n = tree.sets.len();
    let mut up = vec![Span::ALL; n];
    for &s in &tree.upward {
        let mut span = own[s];
        if !tree.children[s].is_empty() {
            let (lo, hi) = tree.children[s]
                .iter()
                .fold((0i128, 0i128), |(lo, hi), &c| {
                    (lo.saturating_add(up[c].0), hi.saturating_add(up[c].1))
                });
            span = span.meet(Span(lo, hi));
        }
        if span.empty() {
            return None;
        }
        up[s] = span;
    }
    let mut down = up.clone();
    for &s in tree.upward.iter().rev() {
        let Some(p) = tree.parent[s] else { continue };
        let (lo, hi) = tree.children[p]
            .iter()
            .filter(|&&c| c != s)
            .fold((0i128, 0i128), |(lo, hi), &c| {
                (lo.saturating_add(up[c].0), hi.saturating_add(up[c].1))
            });
        down[s] = up[s].meet(Span(
            down[p].0.saturating_sub(hi),
            down[p].1.saturating_sub(lo),
        ));
        if down[s].empty() {
            return None;
        }
    }
    Some(down)
}

struct Model {
    tree: Tree,
    base: Vec<Span>,
    tests: Vec<(usize, Test)>,
    // Per set: interval pieces on which every test of that set is constant.
    pieces: Vec<Vec<Span>>,
}

fn build(graph: &Program, policy: &Policy) -> Result<Option<Model>> {
    Ok(match shape(graph, policy) {
        None => None,
        Some(m) if reach(&m.tree, &m.base).is_none() => {
            return Err("empty input domain: inconsistent assumptions".into())
        }
        Some(m) => Some(m),
    })
}

fn shape(graph: &Program, policy: &Policy) -> Option<Model> {
    let n = policy.inputs.len();
    if n == 0 || n > MAX_INPUTS || policy.requires_grants() {
        return None;
    }
    if policy.inputs.iter().any(|&r| graph.code[r].ty != Ty::Int) {
        return None;
    }
    let mut memo = vec![None; graph.code.len()];
    let mut constraints: Vec<(Vec<usize>, Span)> = Vec::new();
    let mut pending = policy.assumptions.clone();
    while let Some(id) = pending.pop() {
        let v = &graph.code[id];
        if v.op == "&&" {
            pending.extend_from_slice(&v.args);
            continue;
        }
        let t = comparison(graph, policy, id, &mut memo)?;
        if t.negated {
            return None;
        }
        constraints.push((t.set, t.truth));
    }
    let mut observed: Vec<Test> = Vec::new();
    let mut targets: Vec<Vec<usize>> = Vec::new();
    for s in &policy.scopes {
        if !s.gates.is_empty() || !s.protected.is_empty() || s.target.is_some() {
            return None;
        }
        for &r in s.known.iter().chain(&s.trace) {
            observed.push(comparison(graph, policy, r, &mut memo)?);
        }
        for &r in &s.allowed {
            match graph.code[r].ty {
                Ty::Int => {
                    let f = form(graph, policy, r, &mut memo)?;
                    if f.terms.values().any(|&c| c != 1) {
                        return None;
                    }
                    targets.push(f.terms.keys().copied().collect());
                }
                Ty::Bool => observed.push(comparison(graph, policy, r, &mut memo)?),
                Ty::Text => return None,
            }
        }
        for m in &s.minimums {
            let f = form(graph, policy, m.target, &mut memo)?;
            if f.terms.is_empty() || f.terms.values().any(|&c| c != 1) {
                return None;
            }
            targets.push(f.terms.keys().copied().collect());
        }
    }
    let family: Vec<Vec<usize>> = constraints
        .iter()
        .map(|(s, _)| s.clone())
        .chain(observed.iter().map(|t| t.set.clone()))
        .chain(targets)
        .collect();
    let tree = laminar(n, family)?;
    let mut base = vec![Span::ALL; tree.sets.len()];
    for (set, span) in &constraints {
        let i = tree.index(set);
        base[i] = base[i].meet(*span);
    }
    // Every input needs both bounds inside signed 64-bit literals.
    for i in 0..n {
        let b = base[tree.index(&[i])];
        if b.0 < i128::from(i64::MIN) || b.1 > i128::from(i64::MAX) {
            return None;
        }
    }
    let up = reach(&tree, &base).unwrap_or_else(|| base.clone());
    let tests: Vec<(usize, Test)> = observed
        .into_iter()
        .map(|t| (tree.index(&t.set), t))
        .collect();
    let mut pieces = Vec::with_capacity(tree.sets.len());
    for (s, range) in up.iter().enumerate() {
        let mut cuts: Vec<i128> = tests
            .iter()
            .filter(|(set, _)| *set == s)
            .flat_map(|(_, t)| [t.truth.0, t.truth.1.saturating_add(1)])
            .filter(|&c| c > range.0 && c <= range.1)
            .collect();
        cuts.sort_unstable();
        cuts.dedup();
        let mut list = Vec::with_capacity(cuts.len() + 1);
        let mut lo = range.0;
        for c in cuts {
            list.push(Span(lo, c - 1));
            lo = c;
        }
        list.push(Span(lo, range.1));
        pieces.push(list);
    }
    Some(Model {
        tree,
        base,
        tests,
        pieces,
    })
}

/// The same union of ranges, as sorted disjoint ranges.
fn merged(mut spans: Vec<Span>) -> Vec<Span> {
    spans.sort_unstable_by_key(|s| s.0);
    let mut out: Vec<Span> = Vec::with_capacity(spans.len());
    for s in spans {
        match out.last_mut() {
            Some(last) if s.0 <= last.1.saturating_add(1) => last.1 = last.1.max(s.1),
            _ => out.push(s),
        }
    }
    out
}

/// One cell's values of a target: the union of disjoint-or-overlapping ranges.
fn count(mut spans: Vec<Span>) -> u128 {
    spans.sort_unstable_by_key(|s| s.0);
    let mut total = 0u128;
    let mut end = i128::MIN;
    for Span(lo, hi) in spans {
        let lo = lo.max(end.saturating_add(1));
        if lo <= hi {
            total += (hi - lo) as u128 + 1;
            end = hi;
        }
        end = end.max(hi);
    }
    total
}

type Key = Vec<bool>;

/// Visit every nonempty product of pieces. `visit` gets the reachable spans.
fn products(
    model: &Model,
    work: &mut usize,
    mut visit: impl FnMut(&[usize], &[Span]) -> bool,
) -> Option<()> {
    let tested: Vec<usize> = (0..model.tree.sets.len())
        .filter(|&s| model.pieces[s].len() > 1)
        .collect();
    let mut choice = vec![0usize; model.tree.sets.len()];
    let mut own = model.base.clone();
    fn go(
        model: &Model,
        tested: &[usize],
        depth: usize,
        choice: &mut Vec<usize>,
        own: &mut Vec<Span>,
        work: &mut usize,
        visit: &mut dyn FnMut(&[usize], &[Span]) -> bool,
    ) -> Option<()> {
        *work = work.checked_sub(model.tree.sets.len())?;
        // Prune with the constraints chosen so far.
        let spans = reach(&model.tree, own);
        let Some(spans) = spans else { return Some(()) };
        if depth == tested.len() {
            return visit(choice, &spans).then_some(());
        }
        let s = tested[depth];
        let saved = own[s];
        for (i, piece) in model.pieces[s].iter().enumerate() {
            choice[s] = i;
            own[s] = saved.meet(*piece);
            if !own[s].empty() {
                go(model, tested, depth + 1, choice, own, work, visit)?;
            }
        }
        own[s] = saved;
        choice[s] = 0;
        Some(())
    }
    go(model, &tested, 0, &mut choice, &mut own, work, &mut visit)
}

fn answer(model: &Model, choice: &[usize], set: usize, t: &Test) -> bool {
    let piece = model.pieces[set][choice[set]];
    let inside = piece.0 >= t.truth.0 && piece.1 <= t.truth.1;
    inside != t.negated
}

pub(crate) fn verify(
    graph: &Program,
    policy: &Policy,
    emit: Option<&dyn Fn(String)>,
) -> Result<Option<bool>> {
    let Some(model) = build(graph, policy)? else {
        return Ok(None);
    };
    let mut work = MAX_WORK;
    let mut memo = vec![None; graph.code.len()];
    for s in &policy.scopes {
        let deny = |why: &str| {
            if let Some(log) = emit {
                log(format!("DENY {} | {why} | laminar sums, no solver", s.name));
            }
            Ok(Some(false))
        };
        // Resolve this scope's registers to tests and sets.
        let mut resolve = |ids: &[usize]| -> Option<Vec<usize>> {
            ids.iter()
                .map(|&r| {
                    let t = comparison(graph, policy, r, &mut memo)?;
                    model.tests.iter().position(|(set, u)| {
                        model.tree.sets[*set] == t.set
                            && u.truth == t.truth
                            && u.negated == t.negated
                    })
                })
                .collect()
        };
        let Some(known) = resolve(&s.known) else {
            return Ok(None);
        };
        let Some(trace) = resolve(&s.trace) else {
            return Ok(None);
        };
        let bool_grants: Vec<usize> = s
            .allowed
            .iter()
            .filter(|&&r| graph.code[r].ty == Ty::Bool)
            .copied()
            .collect();
        let Some(grants) = resolve(&bool_grants) else {
            return Ok(None);
        };
        let mut int_grants: Vec<usize> = Vec::new();
        for &r in s.allowed.iter().filter(|&&r| graph.code[r].ty == Ty::Int) {
            let Some(f) = form(graph, policy, r, &mut memo) else {
                return Ok(None);
            };
            int_grants.push(
                model
                    .tree
                    .index(&f.terms.keys().copied().collect::<Vec<_>>()),
            );
        }
        // Authority: a released comparison is the same as a permitted one or a
        // known one, or its set is a disjoint union of sets permitted exactly.
        for &k in &trace {
            let (set, _) = &model.tests[k];
            if grants.contains(&k) || known.contains(&k) {
                continue;
            }
            let members = &model.tree.sets[*set];
            let mut covered: Vec<usize> = Vec::new();
            for &g in &int_grants {
                let gs = &model.tree.sets[g];
                if gs.iter().all(|x| members.binary_search(x).is_ok())
                    && !gs.iter().any(|x| covered.contains(x))
                {
                    covered.extend_from_slice(gs);
                }
            }
            covered.sort_unstable();
            if covered != *members {
                // Not settled here; another prover may still authorize it.
                return Ok(None);
            }
        }
        let targets: Vec<(usize, u128, usize)> = {
            let mut list = Vec::new();
            for m in &s.minimums {
                let Some(f) = form(graph, policy, m.target, &mut memo) else {
                    return Ok(None);
                };
                list.push((
                    model
                        .tree
                        .index(&f.terms.keys().copied().collect::<Vec<_>>()),
                    u128::from(m.count),
                    m.line,
                ));
            }
            list
        };
        let mut cells: BTreeMap<(Key, Key), Vec<Vec<Span>>> = BTreeMap::new();
        let mut stored = MAX_STORED;
        // A new cell: its entry, two keys, and a list per target with room
        // for four ranges. A range added later may double its list.
        let new_cell = ENTRY_BYTES
            + 2 * LIST_BYTES
            + known.len()
            + trace.len()
            + LIST_BYTES
            + targets.len() * (LIST_BYTES + 4 * SPAN_BYTES);
        let added = targets.len() * 2 * SPAN_BYTES;
        let done = products(&model, &mut work, |choice, spans| {
            let key = |ids: &[usize]| -> Key {
                ids.iter()
                    .map(|&k| {
                        let (set, t) = &model.tests[k];
                        answer(&model, choice, *set, t)
                    })
                    .collect()
            };
            let id = (key(&known), key(&trace));
            let cost = if cells.contains_key(&id) {
                added
            } else {
                new_cell
            };
            let Some(left) = stored.checked_sub(cost) else {
                return false;
            };
            stored = left;
            let entry = cells
                .entry(id)
                .or_insert_with(|| vec![Vec::new(); targets.len()]);
            for (i, &(set, _, _)) in targets.iter().enumerate() {
                entry[i].push(spans[set]);
                if entry[i].len() > 256 {
                    entry[i] = merged(std::mem::take(&mut entry[i]));
                }
            }
            true
        });
        if done.is_none() {
            return Ok(None);
        }
        for spans in cells.values() {
            for (i, &(_, need, line)) in targets.iter().enumerate() {
                let support = count(spans[i].clone());
                if support < need {
                    return deny(&format!(
                        "retain {need} values | support={support} (policy line {line})"
                    ));
                }
            }
        }
        if !s.unlimited {
            let mut widths: BTreeMap<&Key, usize> = BTreeMap::new();
            for (base, _) in cells.keys() {
                *widths.entry(base).or_default() += 1;
            }
            let cap = 1usize.checked_shl(s.budget).unwrap_or(usize::MAX);
            if widths.values().any(|&w| w > cap) {
                return deny(&format!("budget {} bits", s.budget));
            }
        }
    }
    if let Some(log) = emit {
        log(format!(
            "VERIFIED | {} inputs | mathematical integers | all declared scopes | laminar sums, no solver",
            policy.inputs.len()
        ));
    }
    Ok(Some(true))
}

/// Whether each scope's new observations split a cell of what it held before.
pub(crate) fn refines(
    graph: &Program,
    policy: &Policy,
    prior: &[usize],
    verbose: bool,
) -> Result<Option<bool>> {
    let Some(model) = build(graph, policy)? else {
        return Ok(None);
    };
    let mut work = MAX_WORK;
    let mut memo = vec![None; graph.code.len()];
    let mut changed = false;
    for (s, &cut) in policy.scopes.iter().zip(prior) {
        let (past, next) = s.trace.split_at(cut);
        if next.is_empty() {
            continue;
        }
        let mut resolve = |ids: &[usize]| -> Option<Vec<usize>> {
            ids.iter()
                .map(|&r| {
                    let t = comparison(graph, policy, r, &mut memo)?;
                    model.tests.iter().position(|(set, u)| {
                        model.tree.sets[*set] == t.set
                            && u.truth == t.truth
                            && u.negated == t.negated
                    })
                })
                .collect()
        };
        let Some(before) = resolve(&[s.known.as_slice(), past].concat()) else {
            return Ok(None);
        };
        let Some(after) = resolve(next) else {
            return Ok(None);
        };
        let mut seen: BTreeMap<Key, Key> = BTreeMap::new();
        let mut adds = false;
        let mut stored = MAX_STORED;
        let new_entry = ENTRY_BYTES + 2 * LIST_BYTES + before.len() + after.len();
        let done = products(&model, &mut work, |choice, _| {
            let key = |ids: &[usize]| -> Key {
                ids.iter()
                    .map(|&k| {
                        let (set, t) = &model.tests[k];
                        answer(&model, choice, *set, t)
                    })
                    .collect()
            };
            let (b, a) = (key(&before), key(&after));
            match seen.get(&b) {
                Some(old) if *old != a => adds = true,
                Some(_) => {}
                None => {
                    let Some(left) = stored.checked_sub(new_entry) else {
                        return false;
                    };
                    stored = left;
                    seen.insert(b, a);
                }
            }
            true
        });
        if done.is_none() {
            return Ok(None);
        }
        if verbose {
            let label = if adds { "REFINES" } else { "UNCHANGED" };
            println!("{label} {} | laminar sums, no solver", s.name);
        }
        changed |= adds;
    }
    Ok(Some(changed))
}
