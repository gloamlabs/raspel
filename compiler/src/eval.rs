//! The evaluator is pure. It can construct an outbox, but cannot publish it.
use super::{policy::Policy, Inst, Program, Result, Ty};
use std::collections::BTreeMap;
use std::fmt::Write;

mod wasm;
#[cfg(target_os = "macos")]
pub(crate) use wasm::worker::entry as worker_main;

#[derive(Clone, Copy, PartialEq)]
pub enum Backend {
    Rust,
    Wasm,
    WasmProcess,
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Wasm => "wasm",
            Self::WasmProcess => "wasm-process",
        }
    }
    pub fn probe(self) -> Result<()> {
        if self == Self::WasmProcess {
            return wasm::worker::probe();
        }
        Ok(())
    }
    pub fn preflight(self, program: &Program) -> Result<()> {
        match self {
            Self::Rust => Ok(()),
            Self::Wasm | Self::WasmProcess => wasm::preflight(program, self),
        }
    }
}

pub type Mail = BTreeMap<String, String>;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Value<'a> {
    Bool(bool),
    Int(i64),
    Text(&'a str),
}

impl<'a> Value<'a> {
    fn parse(ty: Ty, raw: &'a str) -> Result<Self> {
        match ty {
            Ty::Bool => raw
                .parse()
                .map(Self::Bool)
                .map_err(|_| "expected Bool".into()),
            Ty::Int => raw
                .parse()
                .map(Self::Int)
                .map_err(|_| "expected Int".into()),
            Ty::Text => Ok(Self::Text(raw)),
        }
    }

    fn boolean(self) -> Result<bool> {
        match self {
            Self::Bool(b) => Ok(b),
            _ => Err("expected a Boolean register".into()),
        }
    }
}

pub(crate) fn eval<'a>(inst: &'a Inst, regs: &[Value<'a>]) -> Result<Value<'a>> {
    use Value::*;
    if let Some(raw) = inst.op.strip_prefix("const ") {
        return Value::parse(
            inst.ty,
            if inst.ty == Ty::Text {
                &raw[1..raw.len() - 1]
            } else {
                raw
            },
        );
    }
    let arg = |i: usize| regs[inst.args[i]];
    Ok(match inst.op.as_str() {
        "select" => {
            if arg(0).boolean()? {
                arg(1)
            } else {
                arg(2)
            }
        }
        "+" | "-" | "*" | "/" => {
            let (Int(a), Int(b)) = (arg(0), arg(1)) else {
                return Err("expected integer operands".into());
            };
            let value = match inst.op.as_str() {
                "+" => a.checked_add(b),
                "-" => a.checked_sub(b),
                "*" => a.checked_mul(b),
                _ => a.checked_div_euclid(b),
            };
            Int(value.ok_or("input outside the policy domain")?)
        }
        "!" => Bool(!arg(0).boolean()?),
        "&&" => Bool(arg(0).boolean()? && arg(1).boolean()?),
        "||" => Bool(arg(0).boolean()? || arg(1).boolean()?),
        "==" => Bool(arg(0) == arg(1)),
        "!=" => Bool(arg(0) != arg(1)),
        op => {
            let (Int(a), Int(b)) = (arg(0), arg(1)) else {
                return Err("expected integer comparison".into());
            };
            Bool(match op {
                "<" => a < b,
                "<=" => a <= b,
                ">" => a > b,
                ">=" => a >= b,
                _ => return Err("unknown runtime instruction".into()),
            })
        }
    })
}

// Input validation at initialization cannot publish messages.
pub fn validate(graph: &Program, contract: &Policy, inputs: &str) -> Result<()> {
    if !graph.releases.is_empty() {
        return Err("initialization cannot release values".into());
    }
    execute(graph, contract, inputs, Backend::Rust).map(|_| ())
}

pub fn deliver(
    bound: super::capability::BoundProgram,
    inputs: &str,
    backend: Backend,
    guard: Option<super::symbolic::SharedGuard>,
) -> Result<Mail> {
    let (graph, contract) = bound.into_parts();
    if let Some(proof) = guard {
        if backend != Backend::Rust || graph.releases.iter().any(|r| r.emit) {
            return Err("invalid specialized backend or effect".into());
        }
        return evaluate(&graph, &contract, inputs.lines(), backend, Some(proof));
    }
    execute(&graph, &contract, inputs, backend)
}

fn execute(program: &Program, policy: &Policy, inputs: &str, backend: Backend) -> Result<Mail> {
    evaluate(program, policy, inputs.lines(), backend, None)
}

pub(crate) fn validate_pair(graph: &Program, policy: &Policy, old: &str, new: &str) -> Result<()> {
    if !graph.releases.is_empty() {
        return Err("transition cannot release values".into());
    }
    evaluate(
        graph,
        policy,
        old.lines().chain(new.lines()),
        Backend::Rust,
        None,
    )
    .map(|_| ())
}

fn evaluate<'a>(
    program: &Program,
    policy: &Policy,
    mut fields: impl Iterator<Item = &'a str>,
    backend: Backend,
    guard: Option<super::symbolic::SharedGuard>,
) -> Result<Mail> {
    // Rebind by slot position. Linked history and the fresh evaluator do
    // not share register IDs. All policy inputs precede program code.
    let tag = guard
        .map(|_| {
            program
                .releases
                .first()
                .and_then(|e| e.enabled)
                .ok_or("missing shared guard")
        })
        .transpose()?;
    let cut = tag.map_or(program.code.len(), |g| {
        policy
            .inputs
            .iter()
            .chain(&policy.assumptions)
            .copied()
            .fold(g, usize::max)
            + 1
    });
    let mut regs = Vec::with_capacity(cut);
    for (idx, inst) in program.code[..cut].iter().enumerate() {
        let value = if inst.op.starts_with("input ") {
            let field = fields.next().ok_or("missing runtime input")?;
            Value::parse(inst.ty, field).map_err(|e| format!("input at register {idx}: {e}"))?
        } else {
            eval(inst, &regs)?
        };
        regs.push(value);
    }
    if fields.next().is_some() {
        return Err("extra runtime input".into());
    }
    for &i in &policy.assumptions {
        if !regs[i].boolean()? {
            return Err("input outside the policy domain".into());
        }
    }
    if let Some(g) = tag {
        if !regs[g].boolean()? {
            let mut mail = Mail::new();
            for event in &program.releases {
                mail.entry(event.receiver.clone())
                    .or_default()
                    .push_str("absent\n");
            }
            return Ok(mail);
        }
        regs.reserve(program.code.len() - cut);
        for inst in &program.code[cut..] {
            regs.push(eval(inst, &regs)?);
        }
    }
    if backend != Backend::Rust {
        // Require exact slot equality before constructing anything deliverable.
        wasm::check(program, &regs, backend)?;
    }
    let mut mail = Mail::new();
    for event in &program.releases {
        let out = mail.entry(event.receiver.clone()).or_default();
        if let Some(tag) = event.enabled {
            if !regs[tag].boolean()? {
                out.push_str("absent\n");
                continue;
            }
        }
        // Typed, one-line records. Even a literal "absent" remains quoted.
        match regs[event.reg] {
            Value::Bool(b) => writeln!(out, "{b}"),
            Value::Int(n) => writeln!(out, "{n}"),
            Value::Text(s) => writeln!(out, "{s:?}"),
        }
        .unwrap();
    }
    Ok(mail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parser, policy};

    fn run(rules: &str, src: &str, input: &str) -> Result<Mail> {
        let (mut graph, mut contract) = policy::parse(rules)?;
        contract.link(&mut graph, parser(src)?.program()?)?;
        execute(&graph, &contract, input, Backend::Wasm)
    }

    #[test]
    fn policy_input_order_and_tagged_values() {
        let rules = "input text: Text; input x: Int; assume x >= 0; input flag: Bool; observer a budget 1; observer b budget 1;";
        let src = r#"
            input flag: Bool;
            input x: Int;
            input text: Text;
            fn invert(t: Bool) -> Bool { !t }
            reveal text to a;
            reveal x to a;
            reveal false to a when flag;
            reveal if x == 0 { "absent" } else { "" } to b;
            stop when invert(flag);
            reveal 1 to b;
        "#;
        let mail = run(rules, src, "hello\t🌍\n0\nfalse\n").unwrap();
        assert_eq!(mail["a"], "\"hello\\t🌍\"\n0\nabsent\n");
        assert_eq!(mail["b"], "\"absent\"\nabsent\n");
        for bad in [
            "hello\n-1\ntrue\n",
            "hello\n0\n",
            "hello\n0\ntrue\nmore",
            "hello\n0\n1",
        ] {
            assert!(run(rules, src, bad).is_err());
        }
    }

    #[test]
    fn specialized_guard_keeps_domain_checks_and_every_absence() -> Result<()> {
        let rules = "input g: Bool; observer a budget 2; allow a g;
            input n: Int; assume n >= 0; allow a n == 0;
            observer b budget 1; allow b g;";
        let seed = "input g: Bool; reveal g to a; reveal g to b;";
        let src = r#"input n: Int; input g: Bool; reveal n == 0 to a when g;
            reveal "absent" to b when g; reveal 0 to a when g;"#;
        let history = crate::session::Extension::link(rules, [seed].into_iter(), Some(src))?;
        let (mut graph, mut policy) = policy::parse(rules)?;
        policy.link(&mut graph, parser(src)?.program()?)?;
        let fast = |inputs: &str| {
            let proof = history.specialize().guard.expect("known to both");
            evaluate(&graph, &policy, inputs.lines(), Backend::Rust, Some(proof))
        };
        for inputs in ["false\n1\n", "true\n0\n", "true\n1\n"] {
            assert_eq!(
                fast(inputs)?,
                execute(&graph, &policy, inputs, Backend::Rust)?
            );
        }
        for bad in [
            "false\n-1\n",
            "false\n",
            "false\nbad\n",
            "false\n0\nextra\n",
        ] {
            assert!(fast(bad).is_err());
        }
        Ok(())
    }

    #[test]
    fn machine_integer_and_boolean_semantics() {
        let inputs = "input a: Int; input b: Int;";
        let policy = format!("{inputs} observer r budget 1;");
        let src = format!(
            "{inputs}
            reveal a < b && b > a to r;
            reveal a >= b || b <= a to r;
            reveal a != b to r;
            reveal if a == b {{ b }} else {{ a }} to r;"
        );
        for a in [i64::MIN, -1, 0, 1, i64::MAX] {
            for b in [i64::MIN, 0, i64::MAX] {
                let values = run(&policy, &src, &format!("{a}\n{b}\n")).unwrap();
                assert_eq!(
                    values["r"],
                    format!("{}\n{}\n{}\n{a}\n", a < b, a >= b, a != b)
                );
            }
        }
    }
}
