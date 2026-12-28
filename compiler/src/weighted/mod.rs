//! Fixed-world, weighted disclosure. No solver or actual secret is needed.
mod lift;
mod parse;
pub(crate) use {lift::Bound, parse::bound};

use crate::{api::Verdict, Result};
use num_bigint::BigUint;
use std::collections::{HashMap, HashSet};

type Cells = Vec<usize>;
type Pending = Vec<(usize, Cells)>;

// Canonical labels let us compare partitions and index their parent cells.
pub(crate) fn partition<T: Eq + std::hash::Hash>(labels: impl Iterator<Item = T>) -> Cells {
    let mut first = HashMap::new();
    labels
        .enumerate()
        .map(|(i, key)| *first.entry(key).or_insert(i))
        .collect()
}

fn join<T: Eq + std::hash::Hash>(left: &[usize], right: &[T]) -> Cells {
    partition(left.iter().zip(right))
}

struct Scope {
    // Includes self for an individual, only individuals for a coalition.
    members: HashSet<String>,
    budget: usize,
    base: Cells,
    allowed: Cells,
    history: Cells,
    retain: Vec<(usize, String)>,
    preserve: Vec<String>,
    limits: HashMap<(String, bool), lift::Bound>,
}

fn counts(group: &Cells, values: &Cells) -> Vec<usize> {
    let mut seen = HashSet::new();
    let mut result = vec![0; group.len()];
    for (&g, &v) in group.iter().zip(values) {
        if seen.insert((g, v)) {
            result[g] += 1;
        }
    }
    result
}

impl Scope {
    fn permits(&self, next: &Cells, model: &WeightedSession) -> bool {
        // Authority and width are relative to the initial baseline.
        if (0..next.len()).any(|i| next[self.allowed[i]] != next[i]) {
            return false;
        }
        if self.budget < usize::BITS as usize
            && counts(&self.base, next)
                .iter()
                .any(|&c| c > (1usize << self.budget))
        {
            return false;
        }
        for (minimum, name) in &self.retain {
            let labels = counts(next, &model.views[name]);
            if next.iter().any(|&h| labels[h] < *minimum) {
                return false;
            }
        }
        for name in &self.preserve {
            let target = &model.views[name];
            let before = counts(&self.base, target);
            let after = counts(next, target);
            if (0..next.len()).any(|i| before[self.base[i]] != after[next[i]]) {
                return false;
            }
        }
        self.limits.iter().all(|((name, _), bound)| {
            bound.permits(&model.weights, &self.base, next, &model.views[name])
        })
    }
}

/// An in-memory session over a trusted, explicitly weighted finite model.
/// Keep one session across releases. Restarting it forgets all accepted history.
/// This checks proposed disclosures only. The host must gate actual delivery.
///
/// ```
/// use raspel::api::{WeightedSession, Verdict};
/// # fn main() -> Result<(), String> {
/// let mut session = WeightedSession::new(include_str!("../../../examples/robust_lift.rsp"))?;
/// assert_eq!(session.admit("signal", &["reader"])?, Verdict::Denied);
/// # Ok(())
/// # }
/// ```
pub struct WeightedSession {
    weights: Vec<BigUint>,
    views: HashMap<String, Cells>,
    observers: HashSet<String>,
    scopes: Vec<Scope>,
}

impl WeightedSession {
    /// Parse an explicit-weight .rsp table, rejecting unsupported rules.
    pub fn new(policy: &str) -> Result<Self> {
        parse::model(policy)
    }

    /// Check a single release to all listed observers and every affected
    /// coalition. Errors and denials leave every partition unchanged.
    pub fn admit(&mut self, view: &str, recipients: &[&str]) -> Result<Verdict> {
        let values = self.views.get(view).ok_or("expected a declared view")?;
        let pending = self.propose(values, recipients)?;
        Ok(self.commit(pending))
    }

    /// Check a computed output column in the declared world order. The trusted
    /// host supplies one label per world, with equal labels exactly when the
    /// receiver cannot distinguish the observations. Include silence explicitly.
    /// No label for the actual world is singled out.
    pub fn admit_column<T: Eq + std::hash::Hash>(
        &mut self,
        values: &[T],
        recipients: &[&str],
    ) -> Result<Verdict> {
        if values.len() != self.weights.len() {
            return Err("expected one label per world".into());
        }
        let pending = self.propose(values, recipients)?;
        Ok(self.commit(pending))
    }

    fn propose<T: Eq + std::hash::Hash>(
        &self,
        values: &[T],
        recipients: &[&str],
    ) -> Result<Option<Pending>> {
        if recipients.is_empty() || recipients.iter().any(|r| !self.observers.contains(*r)) {
            return Err("expected individual recipients".into());
        }
        let mut pending = Vec::new();
        for (i, scope) in self.scopes.iter().enumerate() {
            if recipients.iter().any(|r| scope.members.contains(*r)) {
                let next = join(&scope.history, values);
                if next != scope.history {
                    if !scope.permits(&next, self) {
                        return Ok(None);
                    }
                    pending.push((i, next));
                }
            }
        }
        Ok(Some(pending))
    }

    fn commit(&mut self, pending: Option<Pending>) -> Verdict {
        let Some(pending) = pending else {
            return Verdict::Denied;
        };
        for (i, next) in pending {
            self.scopes[i].history = next;
        }
        Verdict::Verified
    }
}

pub(crate) fn driver(args: &[String]) -> Result<bool> {
    let [path, events @ ..] = args else {
        return Err(crate::USAGE.into());
    };
    if events.is_empty() || events.len() % 2 != 0 {
        return Err(crate::USAGE.into());
    }
    let mut session = WeightedSession::new(&crate::read(path)?)?;
    for (i, event) in events.chunks_exact(2).enumerate() {
        if session.admit(&event[0], &[&event[1]])? == Verdict::Denied {
            println!("DENY step {}", i + 1);
            return Ok(false);
        }
        println!("PASS step {}", i + 1);
    }
    Ok(true)
}

/// Replay externally computed observation columns in one session. Each line
/// contains the observer followed by one opaque label per declared world.
/// Never print labels, including in diagnostics.
pub(crate) fn trace(policy: &str, input: impl std::io::BufRead) -> Result<bool> {
    let mut session = WeightedSession::new(policy)?;
    let mut seen = false;
    for (index, line) in input.lines().enumerate() {
        let step = index + 1;
        let error = || format!("invalid observation at step {step}");
        let line = line.map_err(|_| error())?;
        let mut fields = line.split_whitespace();
        let observer = fields.next().ok_or_else(error)?;
        let labels: Vec<_> = fields.collect();
        let verdict = session
            .admit_column(&labels, &[observer])
            .map_err(|_| error())?;
        if verdict == Verdict::Denied {
            println!("DENY step {step}");
            return Ok(false);
        }
        println!("PASS step {step}");
        seen = true;
    }
    if !seen {
        return Err("expected at least one observation".into());
    }
    Ok(true)
}
