use super::{join, lift::Bound, partition, Cells, Scope, WeightedSession};
use crate::Result;
use num_bigint::BigUint;
use std::collections::{HashMap, HashSet};

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn integer(s: &str) -> Option<BigUint> {
    digits(s).then(|| s.parse().ok()).flatten()
}

fn positive(s: &str) -> Option<BigUint> {
    if s.starts_with('0') {
        None
    } else {
        integer(s)
    }
}

pub(crate) fn bound(limit: &str, epsilon: &str) -> Option<Bound> {
    let (n, d) = limit.split_once('/').unwrap_or((limit, "1"));
    let (n, d) = (positive(n)?, positive(d)?);
    let (p, q) = if let Some((a, b)) = epsilon.split_once('/') {
        (integer(a)?, positive(b)?)
    } else if let Some((a, b)) = epsilon.split_once('.') {
        if !digits(a) || !digits(b) {
            return None;
        }
        (
            integer(&format!("{a}{b}"))?,
            BigUint::from(10u8).pow(b.len().try_into().ok()?),
        )
    } else {
        (integer(epsilon)?, BigUint::from(1u8))
    };
    (n >= d && p < q).then_some(Bound {
        limit: (n, d),
        epsilon: (p, q),
    })
}

fn labels(name: &str, values: &[&str]) -> Option<(String, Cells)> {
    let (name, ty) = name.split_once(':').unwrap_or((name, ""));
    if name.is_empty() {
        return None;
    }
    let cells = match ty {
        "Int" => {
            let ints = values
                .iter()
                .map(|s| {
                    if !digits(s.strip_prefix('-').unwrap_or(s)) {
                        return None;
                    }
                    s.parse::<i64>().ok()
                })
                .collect::<Option<Vec<_>>>()?;
            partition(ints.into_iter())
        }
        "Bool" if values.iter().all(|s| matches!(*s, "true" | "false")) => partition(values.iter()),
        "Text" => partition(values.iter()),
        "" => {
            // Preserve untyped labels, rejecting ambiguous integer aliases.
            let mut seen = HashMap::new();
            for &s in values {
                if digits(s.strip_prefix('-').unwrap_or(s)) {
                    let key = s.parse::<num_bigint::BigInt>().ok()?;
                    if seen.insert(key, s).is_some_and(|old| old != s) {
                        return None;
                    }
                }
            }
            partition(values.iter())
        }
        _ => return None,
    };
    Some((name.to_owned(), cells))
}

type Line<'a> = (usize, Vec<&'a str>);

fn scope(
    header: &Line<'_>,
    rules: &[Line<'_>],
    model: &WeightedSession,
    ids: &HashMap<String, usize>,
) -> Result<Scope> {
    let (line, words) = header;
    let invalid = || format!("line {line}: invalid observer or coalition");
    let [kind, name, others @ .., "budget", budget] = words.as_slice() else {
        return Err(invalid());
    };
    if ids.contains_key(*name) || !digits(budget) {
        return Err(invalid());
    }
    let budget = budget.parse().map_err(|_| invalid())?;
    let mut base = vec![0; model.weights.len()];
    let mut members = HashSet::new();
    match *kind {
        "observer" if others.is_empty() => {
            members.insert(name.to_string());
        }
        "coalition" if others.len() >= 2 => {
            for &other in others {
                if !model.observers.contains(other) || !members.insert(other.to_owned()) {
                    return Err(invalid());
                }
                base = join(&base, &model.scopes[ids[other]].base);
            }
        }
        _ => return Err(invalid()),
    }
    let mut allowed = vec![0; model.weights.len()];
    let mut retain = Vec::new();
    let mut preserve = Vec::new();
    let mut limits = HashMap::new();
    for (line, words) in rules {
        let invalid = || format!("line {line}: invalid weighted policy rule");
        match words.as_slice() {
            [op @ ("knows" | "allow" | "preserve"), names @ ..] if !names.is_empty() => {
                for &name in names {
                    let values = model.views.get(name).ok_or_else(invalid)?;
                    match *op {
                        "knows" if *kind == "observer" => base = join(&base, values),
                        "allow" => allowed = join(&allowed, values),
                        "preserve" => preserve.push(name.to_owned()),
                        _ => return Err(invalid()),
                    }
                }
            }
            ["retain", n, "values", "of", target]
                if digits(n) && model.views.contains_key(*target) =>
            {
                let minimum = n
                    .parse::<u32>()
                    .ok()
                    .filter(|&v| v > 0)
                    .ok_or_else(invalid)?;
                retain.push((minimum as usize, target.to_string()));
            }
            [op, target, limit, tail @ ..] if model.views.contains_key(*target) => {
                let epsilon = match (*op, tail) {
                    ("max_lift", []) => "0",
                    ("max_lift_robust", [eps]) => *eps,
                    _ => return Err(invalid()),
                };
                let key = (target.to_string(), *op == "max_lift_robust");
                if limits
                    .insert(key, bound(limit, epsilon).ok_or_else(invalid)?)
                    .is_some()
                {
                    return Err(invalid());
                }
            }
            _ => return Err(invalid()),
        }
    }
    Ok(Scope {
        members,
        budget,
        allowed: join(&base, &allowed),
        history: base.clone(),
        base,
        retain,
        preserve,
        limits,
    })
}

pub(super) fn model(source: &str) -> Result<WeightedSession> {
    let lines: Vec<Line<'_>> = source
        .lines()
        .enumerate()
        .filter_map(|(i, line)| {
            let words: Vec<_> = line.split('#').next()?.split_whitespace().collect();
            (!words.is_empty()).then_some((i + 1, words))
        })
        .collect();
    let Some((_, first)) = lines.first() else {
        return Err("empty weighted model".into());
    };
    let ["worlds", worlds @ ..] = first.as_slice() else {
        return Err("expected worlds".into());
    };
    if worlds.is_empty() || worlds.iter().collect::<HashSet<_>>().len() != worlds.len() {
        return Err("expected distinct worlds".into());
    }
    let is_header = |(_, w): &Line<'_>| matches!(w[0], "observer" | "coalition");
    let mut rest = &lines[1..];
    let mut views = HashMap::new();
    let mut weights = None;
    while let Some((line, words)) = rest.first().filter(|row| !is_header(row)) {
        let invalid = || format!("line {line}: invalid weighted declaration");
        match words.as_slice() {
            ["weights", w @ ..] if weights.is_none() && w.len() == worlds.len() => {
                weights = Some(
                    w.iter()
                        .map(|v| integer(v).filter(|x| *x != BigUint::ZERO))
                        .collect::<Option<Vec<_>>>()
                        .ok_or_else(invalid)?,
                );
            }
            ["view", name, v @ ..] if v.len() == worlds.len() && !name.ends_with(':') => {
                let (key, values) = labels(name, v).ok_or_else(invalid)?;
                if views.insert(key, values).is_some() {
                    return Err(invalid());
                }
            }
            _ => return Err(invalid()),
        }
        rest = &rest[1..];
    }
    if views.is_empty() || rest.is_empty() {
        return Err("expected views and observers".into());
    }
    let mut model = WeightedSession {
        weights: weights.ok_or("expected explicit weights")?,
        views,
        observers: HashSet::new(),
        scopes: Vec::new(),
    };
    let mut ids = HashMap::new();
    while let Some((header, tail)) = rest.split_first() {
        let end = tail.iter().position(is_header).unwrap_or(tail.len());
        let s = scope(header, &tail[..end], &model, &ids)?;
        if !s.permits(&s.base, &model) {
            return Err("impossible weighted baseline".into());
        }
        let name = header.1[1].to_owned();
        if header.1[0] == "observer" {
            model.observers.insert(name.clone());
        }
        ids.insert(name, model.scopes.len());
        model.scopes.push(s);
        rest = &tail[end..];
    }
    Ok(model)
}
