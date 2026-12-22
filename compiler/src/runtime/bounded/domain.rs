//! A fixed partition determined only by the trusted policy and transition.
//! Small Cartesian products keep their original enumeration order. For a
//! wide integer use order types relative to every trusted literal.
use super::Mask;
use crate::{
    eval::{eval, Value},
    policy::Policy,
    Program, Result, Ty,
};

const MAX_REGIONS: usize = 512;
// Bound whole-graph evaluations under the publication lock. This does
// not include parsing, storage or the cost of individual text operations.
const MAX_REGISTER_VISITS: usize = 32_000_000;
fn check_work(graph: &Program, rows: usize) -> Result<()> {
    if graph.code.len().saturating_mul(rows) > MAX_REGISTER_VISITS {
        return Err("bounded evaluation exceeds register visit limit".into());
    }
    Ok(())
}

type Input = Vec<Value<'static>>;

fn choices(graph: &Program, policy: &Policy, field: usize) -> Result<Option<Input>> {
    match graph.code[field].ty {
        Ty::Bool => return Ok(Some(vec![Value::Bool(false), Value::Bool(true)])),
        Ty::Text => return Err("bounded analysis requires Bool or bounded Int inputs".into()),
        Ty::Int => {}
    }
    let (lo, hi) = bounds(graph, policy, field);
    let (lo, hi) = (lo.max(i128::from(i64::MIN)), hi.min(i128::from(i64::MAX)));
    if lo > hi {
        return Err("empty bounded domain".into());
    }
    if hi - lo >= MAX_REGIONS as i128 {
        return Ok(None);
    }
    Ok(Some((lo..=hi).map(|i| Value::Int(i as i64)).collect()))
}

// Use only required conjuncts. Unbounded ends stay outside i64 until
// the caller has established which integer semantics apply.
pub(crate) fn bounds(graph: &Program, policy: &Policy, field: usize) -> (i128, i128) {
    let (mut lo, mut hi) = (i128::MIN, i128::MAX);
    let mut required = policy.assumptions.clone();
    let mut visited = vec![false; graph.code.len()];
    while let Some(root) = required.pop() {
        if std::mem::replace(&mut visited[root], true) {
            continue;
        }
        let op = &graph.code[root];
        if op.op == "&&" {
            required.extend_from_slice(&op.args);
            continue;
        }
        let [a, b] = op.args.as_slice() else { continue };
        let literal = if *a == field {
            *b
        } else if *b == field {
            *a
        } else {
            continue;
        };
        let Some(n) = graph.code[literal]
            .op
            .strip_prefix("const ")
            .and_then(|s| s.parse::<i128>().ok())
        else {
            continue;
        };
        match (op.op.as_str(), *a == field) {
            ("==", _) => {
                lo = lo.max(n);
                hi = hi.min(n);
            }
            (">=", true) | ("<=", false) => lo = lo.max(n),
            ("<=", true) | (">=", false) => hi = hi.min(n),
            (">", true) | ("<", false) => lo = lo.max(n + 1),
            ("<", true) | (">", false) => hi = hi.min(n - 1),
            _ => {}
        }
    }
    (lo, hi)
}

fn evaluate<'a>(
    graph: &'a Program,
    policy: &Policy,
    mut fields: impl Iterator<Item = Value<'static>>,
) -> Result<Option<Vec<Value<'a>>>> {
    let mut row = Vec::with_capacity(graph.code.len());
    for inst in &graph.code {
        let val = if inst.op.starts_with("input ") {
            fields.next().ok_or("bounded input mismatch")?
        } else {
            eval(inst, &row)?
        };
        row.push(val);
    }
    if fields.next().is_some() {
        return Err("bounded input mismatch".into());
    }
    Ok(policy
        .assumptions
        .iter()
        .all(|&id| row[id] == Value::Bool(true))
        .then_some(row))
}

pub(super) fn cuts(graph: &Program) -> Result<Vec<i128>> {
    let mut points = vec![i64::MIN as i128, i64::MAX as i128 + 1];
    for inst in &graph.code {
        if let Some(raw) = inst.op.strip_prefix("const ") {
            if inst.ty == Ty::Int {
                let n = raw.parse::<i64>().map_err(|_| "invalid integer cut")? as i128;
                points.extend([n, n + 1]);
            }
        } else if !inst.op.starts_with("input ")
            && !matches!(
                inst.op.as_str(),
                "select" | "!" | "&&" | "||" | "==" | "!=" | "<" | "<=" | ">" | ">="
            )
        {
            return Err("unsupported instruction in symbolic regions".into());
        }
    }
    points.sort_unstable();
    points.dedup();
    Ok(points)
}

pub(super) struct Domain<'a> {
    inputs: Vec<Input>,
    rows: Vec<Vec<Value<'a>>>,
    // None denotes concrete enumeration. Each interval includes both ends.
    axis: Option<usize>,
    intervals: Vec<(i64, i64)>,
    varying: Vec<Vec<usize>>,
}

impl<'a> Domain<'a> {
    pub fn new(graph: &'a Program, policy: &Policy, pair: &Program) -> Result<Self> {
        if policy.inputs.is_empty() {
            return Err("bounded analysis requires policy inputs".into());
        }
        let ints = policy
            .inputs
            .iter()
            .filter(|&&id| graph.code[id].ty == Ty::Int)
            .count();
        let mut tuples = vec![vec![]];
        let mut axis = None;
        let mut intervals = vec![(0, 0)];
        let limit = "bounded proof exceeds 512 candidate regions";
        for (i, &field) in policy.inputs.iter().enumerate() {
            let values = choices(graph, policy, field)?.filter(|v| {
                // Even a small range may overflow the product with flags.
                graph.code[field].ty != Ty::Int
                    || ints != 1
                    || v.len()
                        <= MAX_REGIONS
                            .checked_shr((policy.inputs.len() - 1) as u32)
                            .unwrap_or(0)
            });
            let values = if let Some(v) = values {
                v
            } else {
                if ints != 1 {
                    return Err("symbolic regions support one wide Int with Bool inputs".into());
                }
                axis = Some(i);
                let points = cuts(pair)?;
                intervals = points
                    .windows(2)
                    .map(|w| (w[0] as i64, (w[1] - 1) as i64))
                    .collect();
                intervals.iter().map(|&(lo, _)| Value::Int(lo)).collect()
            };
            if values.len() > MAX_REGIONS / tuples.len() {
                return Err(limit.into());
            }
            tuples = tuples
                .into_iter()
                .flat_map(|prefix| {
                    values.iter().map(move |v| {
                        let mut t = prefix.clone();
                        t.push(*v);
                        t
                    })
                })
                .collect();
        }
        check_work(graph, tuples.len() * 2)?;
        let mut domain = Self {
            inputs: vec![],
            rows: vec![],
            axis,
            intervals: vec![],
            varying: vec![],
        };
        for mut fields in tuples {
            let Some(row) = evaluate(graph, policy, fields.iter().copied())? else {
                continue;
            };
            let mut bounds = (0, 0);
            let mut varying = vec![];
            if let Some(i) = axis {
                let Value::Int(lo) = fields[i] else {
                    unreachable!()
                };
                bounds = intervals[intervals.binary_search_by_key(&lo, |v| v.0).unwrap()];
                if bounds.0 != bounds.1 {
                    fields[i] = Value::Int(bounds.1);
                    let high = evaluate(graph, policy, fields.iter().copied())?
                        .ok_or("inconsistent region")?;
                    fields[i] = Value::Int(lo);
                    // Within a trusted interval each policy expression is a
                    // constant or the input itself. Only targets may vary.
                    for s in &policy.scopes {
                        if s.known.iter().chain(&s.allowed).any(|&r| row[r] != high[r]) {
                            return Err("symbolic knows and allow facts must be constant within each region".into());
                        }
                        varying.extend(
                            s.protected
                                .iter()
                                .map(|&(r, _)| r)
                                .chain(s.minimums.iter().map(|m| m.target))
                                .filter(|&r| row[r] != high[r]),
                        );
                    }
                }
            }
            domain.inputs.push(fields);
            domain.rows.push(row);
            domain.intervals.push(bounds);
            domain.varying.push(varying);
        }
        if domain.rows.is_empty() {
            return Err("empty bounded domain".into());
        }
        Ok(domain)
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }
    fn width(&self, i: usize) -> u128 {
        let (lo, hi) = self.intervals[i];
        (hi as i128 - lo as i128 + 1) as u128
    }
    pub fn cardinality(&self) -> u128 {
        (0..self.len()).map(|i| self.width(i)).sum()
    }
    pub fn all(&self) -> Mask {
        let mut set = Mask::default();
        for i in 0..self.len() {
            set.insert(i);
        }
        set
    }

    pub fn partition(&self, cols: &[usize]) -> Vec<Mask> {
        let mut groups: Vec<(usize, Mask)> = Vec::new();
        for (i, row) in self.rows.iter().enumerate() {
            if let Some((_, mask)) = groups
                .iter_mut()
                .find(|(j, _)| cols.iter().all(|&r| row[r] == self.rows[*j][r]))
            {
                mask.insert(i);
            } else {
                let mut mask = Mask::default();
                mask.insert(i);
                groups.push((i, mask));
            }
        }
        groups.into_iter().map(|(_, m)| m).collect()
    }

    // Every literal is a singleton. Thus an identity interval can share
    // a representative only with the same interval under other Bool flags.
    pub fn labels(&self, target: usize) -> Vec<(Mask, u128)> {
        self.partition(&[target])
            .into_iter()
            .map(|m| {
                let i = m.members().next().unwrap();
                let weight = if self.varying[i].contains(&target) {
                    self.width(i)
                } else {
                    1
                };
                (m, weight)
            })
            .collect()
    }

    // Guest literals can split a trusted interval. Check BOTH ends of
    // EVERY subinterval. A nonconstant output violates authority, since
    // the same abstract path can realize either concrete endpoint.
    pub fn uniform_traces(
        &self,
        graph: &Program,
        policy: &Policy,
        reachable: &Mask,
    ) -> Result<bool> {
        let Some(axis) = self.axis else {
            return Ok(true);
        };
        let points = cuts(graph)?;
        let flags = 1usize << (policy.inputs.len() - 1);
        check_work(
            graph,
            (points.len() * 2)
                .saturating_mul(flags)
                .saturating_add(self.len()),
        )?;
        for (i, &(lo, hi)) in self.intervals.iter().enumerate() {
            if lo == hi || !reachable.contains(i) {
                continue;
            }
            let mut input = self.inputs[i].clone();
            for x in points.iter().flat_map(|&p| [p - 1, p]).chain([hi as i128]) {
                if x <= lo as i128 || x > hi as i128 {
                    continue;
                }
                input[axis] = Value::Int(x as i64);
                let row = evaluate(graph, policy, input.iter().copied())?
                    .ok_or("inconsistent trace region")?;
                if policy
                    .scopes
                    .iter()
                    .flat_map(|s| &s.trace)
                    .any(|&r| row[r] != self.rows[i][r])
                {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    pub fn successors(&self, pair: &Program, contract: &Policy) -> Result<Vec<Mask>> {
        check_work(
            pair,
            self.len() * self.len() * if self.axis.is_some() { 3 } else { 1 },
        )?;
        let legal = |x: &Input, y: &Input| -> Result<bool> {
            Ok(evaluate(pair, contract, x.iter().chain(y).copied())?.is_some())
        };
        let mut edges = vec![];
        for (i, x) in self.inputs.iter().enumerate() {
            let mut image = Mask::default();
            for (j, y) in self.inputs.iter().enumerate() {
                if legal(x, y)? {
                    image.insert(j);
                } else if let Some(axis) = self.axis {
                    // For equal wide intervals, <, = and > are the only
                    // order types. A nonempty edge must admit equality.
                    // Otherwise a path might consume distinct values.
                    if self.intervals[i] == self.intervals[j] && self.width(i) > 1 {
                        let mut a = x.clone();
                        let mut b = y.clone();
                        a[axis] = Value::Int(self.intervals[i].1);
                        b[axis] = a[axis];
                        if legal(&a, y)? || legal(x, &b)? {
                            return Err("symbolic transition inside a region must admit equality or be empty".into());
                        }
                    }
                }
            }
            if image.empty() {
                return Err("transition is not total over the policy domain".into());
            }
            edges.push(image);
        }
        Ok(edges)
    }
}
