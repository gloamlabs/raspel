//! Small independent grammar for deterministic and measured certificates. A program has its
//! own namespace. The only links to policy values are named typed inputs.
use super::probability::{Measure, Rules};
use super::{Graph, Op, Result, Scope, Ty};
use std::collections::BTreeMap;

struct Tokens<'a> {
    words: Vec<&'a str>,
    names: BTreeMap<&'a str, usize>,
}
const LEVELS: &[&[&str]] = &[
    &["||"],
    &["&&"],
    &["==", "!="],
    &["<", "<=", ">", ">="],
    &["+", "-"],
    &["*", "/"],
];

impl<'a> Tokens<'a> {
    fn new(text: &'a str) -> Result<Self> {
        let mut words = vec![];
        for line in text.lines() {
            let mut rest = line.split('#').next().unwrap_or_default();
            if !rest.is_ascii() {
                return Err("non-ASCII token");
            }
            while let Some(&c) = rest.as_bytes().first() {
                if c.is_ascii_whitespace() {
                    rest = &rest[1..];
                    continue;
                }
                let n = if c.is_ascii_alphabetic() || c == b'_' {
                    rest.bytes()
                        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                        .count()
                } else if c.is_ascii_digit() {
                    rest.bytes().take_while(u8::is_ascii_digit).count()
                } else if matches!(rest.get(..2), Some("==" | "!=" | "<=" | ">=" | "&&" | "||")) {
                    2
                } else if b"():;{}+-*/!<>=,.".contains(&c) {
                    1
                } else {
                    return Err("unsupported token");
                };
                words.push(&rest[..n]);
                rest = &rest[n..];
            }
        }
        words.reverse();
        Ok(Self {
            words,
            names: BTreeMap::new(),
        })
    }
    fn take(&mut self) -> Result<&'a str> {
        self.words.pop().ok_or("unexpected end")
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.words.last() == Some(&s) {
            self.words.pop();
            true
        } else {
            false
        }
    }
    fn need(&mut self, s: &str) -> Result<()> {
        if self.eat(s) {
            Ok(())
        } else {
            Err("unexpected token")
        }
    }
    fn name(&mut self) -> Result<&'a str> {
        let s = self.take()?;
        if !(s.as_bytes()[0].is_ascii_alphabetic() || s.starts_with('_'))
            || matches!(
                s,
                "input"
                    | "let"
                    | "fn"
                    | "reveal"
                    | "to"
                    | "if"
                    | "else"
                    | "true"
                    | "false"
                    | "Int"
                    | "Bool"
                    | "Text"
            )
        {
            return Err("invalid name");
        }
        Ok(s)
    }
    fn bind(&mut self, name: &'a str, id: usize) -> Result<()> {
        if self.names.insert(name, id).is_some() {
            return Err("duplicate binding");
        }
        Ok(())
    }
    fn input(&mut self) -> Result<(&'a str, Ty)> {
        let name = self.name()?;
        self.need(":")?;
        Ok((
            name,
            match self.take()? {
                "Int" => Ty::Int,
                "Bool" => Ty::Bool,
                _ => return Err("unsupported type"),
            },
        ))
    }
    fn ratio(&mut self, decimal: bool) -> Result<(num_bigint::BigUint, num_bigint::BigUint)> {
        let whole = self.take()?;
        let number = |s: &str| {
            if s.len() > 128 || !s.bytes().all(|x| x.is_ascii_digit()) {
                return Err("probability digit limit");
            }
            s.parse::<num_bigint::BigUint>()
                .map_err(|_| "invalid probability")
        };
        let n = number(whole)?;
        if !decimal && whole.starts_with('0') {
            return Err("invalid lift limit");
        }
        if self.eat("/") {
            let denominator = self.take()?;
            if denominator.starts_with('0') {
                return Err("invalid denominator");
            }
            Ok((n, number(denominator)?))
        } else if decimal && self.eat(".") {
            let fraction = self.take()?;
            let f = number(fraction)?;
            let d = num_bigint::BigUint::from(10u8).pow(fraction.len() as u32);
            Ok((n * &d + f, d))
        } else {
            Ok((n, 1u8.into()))
        }
    }

    fn binding(&mut self, g: &mut Graph) -> Result<()> {
        let key = self.name()?;
        self.need("=")?;
        let id = self.expr(g, 0, 0)?;
        self.bind(key, id)
    }
    fn expr(&mut self, g: &mut Graph, min: usize, depth: usize) -> Result<usize> {
        if depth > 64 {
            return Err("expression depth");
        }
        let t = self.take()?;
        let mut lhs = match t {
            "true" | "false" => g.push(Ty::Bool, Op::Literal(i64::from(t == "true")))?,
            "(" => {
                let a = self.expr(g, 0, depth + 1)?;
                self.need(")")?;
                a
            }
            "!" => {
                let a = self.expr(g, 6, depth + 1)?;
                g.require(a, Ty::Bool)?;
                g.push(Ty::Bool, Op::Not(a))?
            }
            "if" => {
                let guard = self.expr(g, 0, depth + 1)?;
                g.require(guard, Ty::Bool)?;
                self.need("{")?;
                let a = self.expr(g, 0, depth + 1)?;
                self.need("}")?;
                self.need("else")?;
                self.need("{")?;
                let b = self.expr(g, 0, depth + 1)?;
                self.need("}")?;
                let ty = g.code[a].0;
                g.require(b, ty)?;
                g.push(ty, Op::Select(guard, a, b))?
            }
            "min" | "max" if self.eat("(") => {
                let a = self.expr(g, 0, depth + 1)?;
                self.need(",")?;
                let b = self.expr(g, 0, depth + 1)?;
                self.need(")")?;
                g.require(a, Ty::Int)?;
                g.require(b, Ty::Int)?;
                let guard = g.push(
                    Ty::Bool,
                    Op::Binary(if t == "min" { "<" } else { ">" }, a, b),
                )?;
                g.push(Ty::Int, Op::Select(guard, a, b))?
            }
            "-" => {
                let n = format!("-{}", self.take()?)
                    .parse()
                    .map_err(|_| "invalid negative literal")?;
                g.push(Ty::Int, Op::Literal(n))?
            }
            _ if t.as_bytes()[0].is_ascii_digit() => g.push(
                Ty::Int,
                Op::Literal(t.parse().map_err(|_| "integer range")?),
            )?,
            _ => *self.names.get(t).ok_or("unknown value")?,
        };
        while let Some(&next) = self.words.last() {
            let Some((level, op)) = LEVELS
                .iter()
                .enumerate()
                .skip(min)
                .find_map(|(i, ops)| ops.iter().find(|&&s| s == next).map(|&s| (i, s)))
            else {
                break;
            };
            self.take()?;
            let rhs = self.expr(g, level + 1, depth + 1)?;
            let ty = match level {
                0 | 1 => Ty::Bool,
                2 => g.code[lhs].0,
                _ => Ty::Int,
            };
            g.require(lhs, ty)?;
            g.require(rhs, ty)?;
            if op == "*"
                && !matches!(g.code[lhs].1, Op::Literal(_))
                && !matches!(g.code[rhs].1, Op::Literal(_))
            {
                return Err("nonlinear multiplication");
            }
            if op == "/" && !matches!(g.code[rhs].1, Op::Literal(n) if n>0) {
                return Err("invalid divisor");
            }
            lhs = g.push(
                if level >= 4 { Ty::Int } else { Ty::Bool },
                Op::Binary(op, lhs, rhs),
            )?;
        }
        Ok(lhs)
    }
}

impl Graph {
    fn push(&mut self, ty: Ty, op: Op) -> Result<usize> {
        let id = self.code.len();
        if id >= 2048 {
            return Err("instruction limit");
        }
        self.code.push((ty, op));
        Ok(id)
    }
    fn require(&self, id: usize, ty: Ty) -> Result<()> {
        if self.code[id].0 == ty {
            Ok(())
        } else {
            Err("type mismatch")
        }
    }
}

pub(super) fn parse(policy: &str, program: &str) -> Result<Graph> {
    read(policy, program, None)
}

pub(super) fn read(
    policy: &str,
    program: &str,
    mut probability: Option<&mut Rules>,
) -> Result<Graph> {
    let mut g = Graph::default();
    let mut p = Tokens::new(policy)?;
    let mut inputs = BTreeMap::new();
    let mut roles = BTreeMap::new();
    while let Some(cmd) = p.words.pop() {
        match cmd {
            "input" => {
                if g.code.len() != g.inputs || g.inputs >= 16 {
                    return Err("expected at most 16 leading inputs");
                }
                let (name, ty) = p.input()?;
                let id = g.push(ty, Op::Input)?;
                p.bind(name, id)?;
                inputs.insert(name, id);
                g.inputs += 1;
            }
            "let" => p.binding(&mut g)?,
            "assume" => {
                let id = p.expr(&mut g, 0, 0)?;
                g.require(id, Ty::Bool)?;
                g.assumptions.push(id);
            }
            "observer" | "coalition" => {
                let name = p.name()?;
                if g.scopes.len() >= 16 || roles.contains_key(name) {
                    return Err("invalid scope");
                }
                let mut s = Scope::default();
                if cmd == "coalition" {
                    while p.words.last() != Some(&"budget") {
                        let i: usize = *roles.get(p.name()?).ok_or("unknown member")?;
                        if !g.scopes[i].members.is_empty() || s.members.contains(&i) {
                            return Err("invalid member");
                        }
                        s.members.push(i);
                    }
                    if s.members.len() < 2 {
                        return Err("invalid coalition");
                    }
                }
                p.need("budget")?;
                if !p.eat("unlimited") {
                    s.bits = Some(p.take()?.parse().map_err(|_| "budget")?);
                }
                roles.insert(name, g.scopes.len());
                g.scopes.push(s);
            }
            "allow" | "knows" | "retain" | "preserve" => {
                let i = *roles.get(p.name()?).ok_or("unknown scope")?;
                let count = if cmd == "retain" {
                    let n: u32 = p.take()?.parse().map_err(|_| "count")?;
                    if n == 0 {
                        return Err("zero minimum");
                    }
                    p.need("values")?;
                    p.need("of")?;
                    Some(n)
                } else {
                    None
                };
                let id = p.expr(&mut g, 0, 0)?;
                let s = &mut g.scopes[i];
                match cmd {
                    "allow" => s.allow.push(id),
                    "knows" if s.members.is_empty() => s.known.push(id),
                    "knows" => return Err("coalition inherits knowledge"),
                    _ => s.targets.push((id, count)),
                }
            }
            "measure" => {
                let rules = probability.as_deref_mut().ok_or("unsupported policy")?;
                if rules.measure.is_some() {
                    return Err("duplicate measure");
                }
                rules.measure = Some(match p.take()? {
                    "uniform" => Measure::Uniform,
                    "density" => {
                        let id = p.expr(&mut g, 0, 0)?;
                        g.require(id, Ty::Int)?;
                        Measure::Density(id)
                    }
                    "telescoping" => Measure::Telescoping,
                    _ => return Err("unsupported measure"),
                });
            }
            "max_lift" | "max_lift_robust" => {
                let rules = probability.as_deref_mut().ok_or("unsupported policy")?;
                let who = *roles.get(p.name()?).ok_or("unknown scope")?;
                let limit = p.ratio(false)?;
                let epsilon = if cmd == "max_lift" {
                    (0u8.into(), 1u8.into())
                } else {
                    p.ratio(true)?
                };
                p.need("of")?;
                let target = p.expr(&mut g, 0, 0)?;
                rules.add(who, target, limit, epsilon)?;
            }
            _ => return Err("unsupported policy"),
        }
        p.need(";")?;
    }
    for i in 0..g.scopes.len() {
        for j in g.scopes[i].members.clone() {
            let known = g.scopes[j].known.clone();
            g.scopes[i].known.extend(known);
        }
    }
    let mut p = Tokens::new(program)?;
    while let Some(cmd) = p.words.pop() {
        match cmd {
            "input" => {
                let (name, ty) = p.input()?;
                let id = *inputs.get(name).ok_or("unexpected input")?;
                g.require(id, ty)?;
                p.bind(name, id)?;
            }
            "let" => p.binding(&mut g)?,
            "reveal" => {
                if g.slots.len() >= 32 {
                    return Err("slot limit");
                }
                let mut id = p.expr(&mut g, 0, 0)?;
                p.need("to")?;
                let who = *roles.get(p.name()?).ok_or("unknown receiver")?;
                if !g.scopes[who].members.is_empty() {
                    return Err("invalid receiver");
                }
                let guard = if p.eat("when") {
                    let guard = p.expr(&mut g, 0, 0)?;
                    g.require(guard, Ty::Bool)?;
                    let ty = g.code[id].0;
                    let zero = g.push(ty, Op::Literal(0))?;
                    id = g.push(ty, Op::Select(guard, id, zero))?;
                    Some(guard)
                } else {
                    None
                };
                g.slots.push((guard, id));
                for (i, s) in g.scopes.iter_mut().enumerate() {
                    if i == who || s.members.contains(&who) {
                        s.trace.extend(guard);
                        s.trace.push(id);
                    }
                }
            }
            _ => return Err("unsupported program"),
        }
        p.need(";")?;
    }
    if g.slots.is_empty() {
        return Err("empty trace");
    }
    Ok(g)
}
