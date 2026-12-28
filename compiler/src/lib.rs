//! Raspel's typed expression core, symbolic verifier and native compiler.
//! Pure non-recursive functions are checked at definition and inlined at calls.
pub mod api;
mod capability;
mod certificate;
mod certificate_temporal;
mod eval;
mod native;
mod policy;
mod runtime;
mod session;
mod storage;
mod symbolic;
mod weighted;

use std::{collections::HashMap, env, fs, process::ExitCode};

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug)]
struct Token {
    text: String,
    line: usize,
    col: usize,
}

impl Token {
    fn error(&self, msg: &str) -> String {
        format!("{}:{}: {msg}", self.line, self.col)
    }
}

fn lex(source: &str) -> Result<Vec<Token>> {
    let mut out = vec![];
    for (row, s) in source.lines().enumerate() {
        let mut i = 0;
        let bytes = s.as_bytes();
        while i < bytes.len() {
            let start = i;
            let ch = bytes[i];
            i += 1;
            let error = |msg: &str| format!("{}:{}: {msg}", row + 1, start + 1);
            match ch {
                b'#' => break,
                c if c.is_ascii_whitespace() => continue,
                b'"' => {
                    while i < bytes.len() && bytes[i] != b'"' {
                        if !(32..=126).contains(&bytes[i]) || bytes[i] == b'\\' {
                            return Err(error("expected printable ASCII without escapes"));
                        }
                        i += 1;
                    }
                    if i == bytes.len() {
                        return Err(error("unclosed text literal"));
                    }
                    i += 1;
                }
                c if c.is_ascii_alphabetic() || c == b'_' => {
                    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_')
                    {
                        i += 1
                    }
                }
                c if c.is_ascii_digit() => {
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1
                    }
                }
                _ if i < bytes.len()
                    && matches!(
                        &bytes[start..=i],
                        b"->" | b"==" | b"!=" | b"<=" | b">=" | b"&&" | b"||"
                    ) =>
                {
                    i += 1
                }
                c if b"{}():;,=<>!.+-*/%".contains(&c) => (),
                _ => return Err(error("unexpected character")),
            }
            out.push(Token {
                text: s[start..i].into(),
                line: row + 1,
                col: start + 1,
            });
        }
    }
    out.push(Token {
        text: "<end>".into(),
        line: source.lines().count() + 1,
        col: 1,
    });
    Ok(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Ty {
    Bool,
    Int,
    Text,
}

#[derive(Clone, Copy)]
struct Reg {
    id: usize,
    ty: Ty,
}

#[derive(Clone)]
struct Inst {
    at: usize,
    ty: Ty,
    op: String,
    args: Vec<usize>,
}

impl Inst {
    fn arithmetic(&self) -> bool {
        matches!(self.op.as_str(), "+" | "-" | "*" | "/")
    }

    // Orient order tests consistently without negating them or shifting
    // a boundary. These identities hold at ties and both integer limits.
    fn ordered_operands(&self) -> Option<(&'static str, [usize; 2])> {
        let [a, b] = *self.args.as_slice() else {
            return None;
        };
        match self.op.as_str() {
            ">" => Some((">", [a, b])),
            "<" => Some((">", [b, a])),
            ">=" => Some((">=", [a, b])),
            "<=" => Some((">=", [b, a])),
            _ => None,
        }
    }
}

#[derive(Default)]
struct Block {
    vars: HashMap<String, Reg>,
    code: Vec<Inst>,
}

impl Block {
    fn conjunction(&mut self, line: usize, prior: Option<Reg>, guard: Reg) -> Reg {
        match prior {
            None => guard,
            Some(prev) => self.emit(line, Ty::Bool, "&&", vec![prev.id, guard.id]),
        }
    }

    fn emit(&mut self, at: usize, ty: Ty, op: &str, args: Vec<usize>) -> Reg {
        let id = self.code.len();
        self.code.push(Inst {
            at,
            ty,
            op: op.into(),
            args,
        });
        Reg { id, ty }
    }
}

struct Function {
    params: Vec<(String, Ty)>,
    code: Vec<Inst>,
    result: Reg,
}

#[derive(Clone, Debug)]
struct Release {
    line: usize,
    reg: usize,
    receiver: String,
    via: Option<String>,
    enabled: Option<usize>,
    request: bool,
    emit: bool,
}

#[derive(Clone, Default)]
struct Program {
    code: Vec<Inst>,
    releases: Vec<Release>,
}

impl Program {
    fn has_arithmetic(&self) -> bool {
        self.code.iter().any(Inst::arithmetic)
    }

    // First register with the same typed expression in a dependency-closed
    // slice. Dead definitions retain their own IDs and cannot become roots.
    fn value_numbers(&self, live: impl Fn(usize) -> bool) -> Vec<usize> {
        let mut classes = HashMap::new();
        let mut representative = Vec::with_capacity(self.code.len());
        for (id, inst) in self.code.iter().enumerate() {
            if !live(id) {
                representative.push(id);
                continue;
            }
            let order = inst.ordered_operands();
            let (op, operands) = match &order {
                Some((op, args)) => (*op, args.as_slice()),
                None => (inst.op.as_str(), inst.args.as_slice()),
            };
            let args: Vec<usize> = operands.iter().map(|&a| representative[a]).collect();
            // The op includes the input name or actual literal. Equal
            // partitions alone are not enough to substitute one value.
            let key = (inst.ty, op, args);
            representative.push(*classes.entry(key).or_insert(id));
        }
        representative
    }

    fn ir(&self) -> String {
        let mut records = vec![];
        for i in &self.code {
            let mut output = format!("{} {:?} {}", i.at, i.ty, i.op);
            for a in &i.args {
                output.push_str(&format!(" {a}"))
            }
            records.push(output);
        }
        for e in &self.releases {
            let op = if e.request { "request" } else { "reveal" };
            let guard = e.enabled.map(|id| format!(" {id}")).unwrap_or_default();
            records.push(format!("{} {op} {} {}{guard}", e.line, e.reg, e.receiver));
        }
        records.join("\n")
    }
}

struct Parser {
    arithmetic: bool,
    tokens: Vec<Token>,
    pos: usize,
    funcs: HashMap<String, Function>,
}

fn require(at: &Token, actual: Ty, expected: Ty) -> Result<()> {
    if actual == expected {
        Ok(())
    } else {
        Err(at.error(&format!("expected {expected:?}, found {actual:?}")))
    }
}

impl Parser {
    fn peek(&self) -> &str {
        &self.tokens[self.pos].text
    }
    fn take(&mut self) -> Token {
        let t = self.tokens[self.pos].clone();
        if t.text != "<end>" {
            self.pos += 1;
        }
        t
    }
    fn expect(&mut self, s: &str) -> Result<()> {
        let t = self.take();
        if t.text == s {
            Ok(())
        } else {
            Err(t.error(&format!("expected '{s}', found '{}'", t.text)))
        }
    }
    fn name(&mut self) -> Result<Token> {
        let t = self.take();
        if !(t.text.as_bytes()[0].is_ascii_alphabetic() || t.text.starts_with('_'))
            || matches!(
                t.text.as_str(),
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
            return Err(t.error("expected an identifier"));
        }
        Ok(t)
    }
    fn ty(&mut self) -> Result<Ty> {
        let t = self.take();
        match t.text.as_str() {
            "Int" => Ok(Ty::Int),
            "Bool" => Ok(Ty::Bool),
            "Text" => Ok(Ty::Text),
            _ => Err(t.error("expected Int, Bool or Text")),
        }
    }
    fn expr(&mut self, b: &mut Block, min: u8, depth: usize) -> Result<Reg> {
        let t = self.take();
        if depth > 128 {
            return Err(t.error("expression nesting exceeds 128"));
        }
        let line = t.line;
        let mut left = match t.text.as_str() {
            "true" | "false" => b.emit(line, Ty::Bool, &format!("const {}", t.text), vec![]),
            "(" => {
                let v = self.expr(b, 0, depth + 1)?;
                self.expect(")")?;
                v
            }
            "!" => {
                let v = self.expr(b, 7, depth + 1)?;
                require(&t, v.ty, Ty::Bool)?;
                b.emit(line, Ty::Bool, "!", vec![v.id])
            }
            "-" if self.arithmetic => {
                let digit = self.take();
                let value = format!("-{}", digit.text)
                    .parse::<i64>()
                    .map_err(|_| digit.error("expected a signed integer literal"))?;
                b.emit(line, Ty::Int, &format!("const {value}"), vec![])
            }
            "if" => {
                let g = self.expr(b, 0, depth + 1)?;
                require(&t, g.ty, Ty::Bool)?;
                self.expect("{")?;
                let a = self.expr(b, 0, depth + 1)?;
                self.expect("}")?;
                self.expect("else")?;
                self.expect("{")?;
                let z = self.expr(b, 0, depth + 1)?;
                self.expect("}")?;
                require(&t, z.ty, a.ty)?;
                b.emit(line, a.ty, "select", vec![g.id, a.id, z.id])
            }
            s if s.starts_with('"') => b.emit(line, Ty::Text, &format!("const {s}"), vec![]),
            s if s.as_bytes()[0].is_ascii_digit() => {
                let n = s
                    .parse::<i64>()
                    .map_err(|_| t.error("integer out of range"))?;
                b.emit(line, Ty::Int, &format!("const {n}"), vec![])
            }
            name if self.peek() == "(" => {
                self.take();
                let mut actual = Vec::new();
                if self.peek() != ")" {
                    loop {
                        let at = self.pos;
                        actual.push((at, self.expr(b, 0, depth + 1)?));
                        if self.peek() != "," {
                            break;
                        }
                        self.take();
                    }
                }
                self.expect(")")?;
                if self.arithmetic
                    && matches!(name, "min" | "max")
                    && !self.funcs.contains_key(name)
                {
                    let [(_, x), (_, y)] = actual.as_slice() else {
                        return Err(t.error("min and max require two integers"));
                    };
                    require(&t, x.ty, Ty::Int)?;
                    require(&t, y.ty, Ty::Int)?;
                    let cmp = if name == "min" { "<" } else { ">" };
                    let guard = b.emit(line, Ty::Bool, cmp, vec![x.id, y.id]);
                    b.emit(line, Ty::Int, "select", vec![guard.id, x.id, y.id])
                } else {
                    let f = self.funcs.get(name).ok_or_else(|| {
                        t.error(&format!(
                            "unknown function '{name}' (forward calls and recursion are unsupported)"
                        ))
                    })?;
                    if f.params.len() != actual.len() {
                        return Err(t.error(&format!(
                            "'{name}' expects {} {}, found {}",
                            f.params.len(),
                            if f.params.len() == 1 {
                                "argument"
                            } else {
                                "arguments"
                            },
                            actual.len()
                        )));
                    }
                    if f.code.len() + b.code.len() > 100_000 {
                        return Err(t.error("inlining exceeds instruction limit"));
                    }
                    // The first registers in a function are its parameters. Keep
                    // actual register IDs in order, including repeated arguments.
                    let mut ids = Vec::with_capacity(f.code.len());
                    for ((position, value), (param, ty)) in actual.iter().zip(&f.params) {
                        if value.ty != *ty {
                            return Err(self.tokens[*position].error(&format!(
                                "expected {ty:?}, found {:?} for '{param}' in '{name}'",
                                value.ty
                            )));
                        }
                        ids.push(value.id);
                    }
                    for inst in &f.code[f.params.len()..] {
                        let args = inst.args.iter().map(|&i| ids[i]).collect();
                        ids.push(b.emit(inst.at, inst.ty, &inst.op, args).id);
                    }
                    Reg {
                        id: ids[f.result.id],
                        ty: f.result.ty,
                    }
                }
            }
            name => *b
                .vars
                .get(name)
                .ok_or_else(|| t.error(&format!("unknown value '{name}'")))?,
        };
        loop {
            let prec = match self.peek() {
                "||" => 1,
                "&&" => 2,
                "==" | "!=" => 3,
                ">=" | "<=" | ">" | "<" => 4,
                "+" | "-" => 5,
                "*" | "/" => 6,
                _ => break,
            };
            if prec < min {
                break;
            }
            let op = self.take();
            if prec >= 5 && !self.arithmetic {
                return Err(
                    op.error("private arithmetic requires a fixed-input policy checker or runtime")
                );
            }
            let right = self.expr(b, prec + 1, depth + 1)?;
            let needed = match prec {
                1 | 2 => Ty::Bool,
                3 => left.ty,
                _ => Ty::Int,
            };
            require(&op, left.ty, needed)?;
            require(&op, right.ty, needed)?;
            // Use the entire block: policy registers can refer to earlier declarations.
            let literal = |r: Reg| b.code[r.id].op.strip_prefix("const ")?.parse::<i64>().ok();
            match op.text.as_str() {
                "*" if literal(left).is_none() && literal(right).is_none() => {
                    return Err(op.error("multiplication needs a literal factor"))
                }
                "/" if !literal(right).is_some_and(|n| n > 0) => {
                    return Err(op.error("division needs a positive literal divisor"))
                }
                _ => {}
            }
            let ty = if prec >= 5 { Ty::Int } else { Ty::Bool };
            left = b.emit(op.line, ty, &op.text, vec![left.id, right.id]);
        }
        Ok(left)
    }

    // Alias an existing register. A local name has no observation or
    // authority of its own and cannot introduce a new host input.
    fn binding(&mut self, block: &mut Block) -> Result<()> {
        let name = self.name()?;
        if block.vars.contains_key(&name.text) {
            return Err(name.error("duplicate definition"));
        }
        self.expect("=")?;
        let value = self.expr(block, 0, 0)?;
        block.vars.insert(name.text, value);
        Ok(())
    }

    fn program(mut self) -> Result<Program> {
        let mut main = Block::default();
        let mut releases = vec![];
        let mut active = None;
        while self.peek() != "<end>" {
            let kind = self.take();
            if kind.text == "stop" {
                self.expect("when")?;
                let test = self.expr(&mut main, 0, 0)?;
                require(&kind, test.ty, Ty::Bool)?;
                self.expect(";")?;
                let continues = main.emit(kind.line, Ty::Bool, "!", vec![test.id]);
                active = Some(main.conjunction(kind.line, active, continues));
                continue;
            }
            if matches!(kind.text.as_str(), "reveal" | "request" | "emit") {
                let emit = kind.text == "emit";
                let request = kind.text == "request";
                let value = self.expr(&mut main, 0, 0)?;
                self.expect(if request { "by" } else { "to" })?;
                let receiver = self.name()?;
                let via = if self.peek() == "via" {
                    self.take();
                    Some(self.name()?.text)
                } else {
                    None
                };
                if emit {
                    require(&kind, value.ty, Ty::Bool)?;
                    if via.is_none() {
                        return Err(kind.error("emit requires an explicit capability"));
                    }
                }
                let enabled = if request || self.peek() == "when" {
                    self.expect("when")?;
                    let guard = self.expr(&mut main, 0, 0)?;
                    require(&kind, guard.ty, Ty::Bool)?;
                    Some(main.conjunction(kind.line, active, guard))
                } else {
                    active
                };
                self.expect(";")?;
                // A public slot is an optional value. The separate tag makes
                // absence distinguishable even from false, zero or empty text.
                let payload = match enabled {
                    None => value,
                    Some(g) => {
                        let empty = match value.ty {
                            Ty::Bool => "const false",
                            Ty::Int => "const 0",
                            Ty::Text => "const \"\"",
                        };
                        let pad = main.emit(kind.line, value.ty, empty, vec![]);
                        main.emit(kind.line, value.ty, "select", vec![g.id, value.id, pad.id])
                    }
                };
                releases.push(Release {
                    line: kind.line,
                    reg: payload.id,
                    receiver: receiver.text,
                    via,
                    enabled: enabled.map(|g| g.id),
                    request,
                    emit,
                });
                continue;
            }
            let name = self.name()?;
            if self.funcs.contains_key(&name.text) || main.vars.contains_key(&name.text) {
                return Err(name.error("duplicate definition"));
            }
            let v = match kind.text.as_str() {
                "input" => {
                    self.expect(":")?;
                    let ty = self.ty()?;
                    main.emit(kind.line, ty, &format!("input {}", name.text), vec![])
                }
                "let" => {
                    self.expect("=")?;
                    self.expr(&mut main, 0, 0)?
                }
                "fn" => {
                    self.expect("(")?;
                    let mut local = Block::default();
                    let mut params = Vec::new();
                    loop {
                        let arg = self.name()?;
                        if local.vars.contains_key(&arg.text) {
                            return Err(arg.error("duplicate parameter"));
                        }
                        self.expect(":")?;
                        let ty = self.ty()?;
                        let reg = local.emit(arg.line, ty, "param", vec![]);
                        local.vars.insert(arg.text.clone(), reg);
                        params.push((arg.text, ty));
                        if self.peek() != "," {
                            break;
                        }
                        self.take();
                    }
                    self.expect(")")?;
                    self.expect("->")?;
                    let ty = self.ty()?;
                    self.expect("{")?;
                    while self.peek() == "let" {
                        self.take();
                        self.binding(&mut local)?;
                        self.expect(";")?;
                    }
                    let result = self.expr(&mut local, 0, 0)?;
                    require(&name, result.ty, ty)?;
                    self.expect("}")?;
                    self.funcs.insert(
                        name.text,
                        Function {
                            params,
                            code: local.code,
                            result,
                        },
                    );
                    continue;
                }
                _ => {
                    return Err(kind.error("expected input, fn, let, reveal, request, emit or stop"))
                }
            };
            self.expect(";")?;
            main.vars.insert(name.text, v);
        }
        if releases.len() > 1 && releases.iter().any(|e| e.emit) {
            return Err("emit must be the only release in this program".into());
        }
        if releases.is_empty() {
            return Err("1:1: program needs at least one reveal, request or emit".into());
        }
        Ok(Program {
            code: main.code,
            releases,
        })
    }
}

fn parser(source: &str) -> Result<Parser> {
    parser_mode(source, false)
}

fn parser_mode(source: &str, arithmetic: bool) -> Result<Parser> {
    Ok(Parser {
        arithmetic,
        tokens: lex(source)?,
        pos: 0,
        funcs: HashMap::new(),
    })
}

fn compile(source: &str) -> Result<String> {
    let program = parser(source)?.program()?;
    if program.releases.iter().any(|e| e.via.is_some()) {
        return Err("capability releases require the Rust policy checker or runtime".into());
    }
    Ok(program.ir())
}

fn read(path: &str) -> Result<String> {
    fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))
}

// Render source only for developer commands. The live monitor never
// echoes lines from a submitted program or a private runtime snapshot.
fn diagnostic(path: &str, source: &str, message: String) -> String {
    let headline = format!("{path}:{message}");
    let mut parts = message.splitn(3, ':');
    let Some(line) = parts.next().and_then(|s| s.parse::<usize>().ok()) else {
        return headline;
    };
    let Some(col) = parts.next().and_then(|s| s.parse::<usize>().ok()) else {
        return headline;
    };
    let Some(text) = source.lines().nth(line.saturating_sub(1)) else {
        return headline;
    };
    // The lexer reports ASCII byte columns. Avoid misleading carets for
    // Unicode, long lines, or control characters in untrusted source.
    if text.len() > 160
        || col == 0
        || col > text.len() + 1
        || !text.bytes().all(|c| (32..=126).contains(&c))
    {
        return headline;
    }
    let margin = " ".repeat(line.to_string().len());
    format!(
        "{headline}\n {line} | {text}\n {margin} | {}^",
        " ".repeat(col - 1)
    )
}

const USAGE: &str = "usage: raspelc prove [--math-int | --no-solver] POLICY.rpl PROGRAM.ras
       raspelc lift POLICY.rpl PROGRAM.ras ...
       raspelc weighted POLICY.rsp VIEW OBSERVER [VIEW OBSERVER ...]
       raspelc weighted-trace POLICY.rsp < OBSERVATIONS
       raspelc certify [--lift | --analysis] POLICY.rpl PROGRAM.ras -o NEW_DIR
       raspelc build [--no-rewrite] POLICY.rpl PROGRAM.ras -o OUTPUT
       raspelc object [--no-rewrite | --specialize-known] POLICY.rpl PROGRAM.ras -o OUTPUT.o
       raspelc llvm [--no-rewrite | --specialize-known] POLICY.rpl PROGRAM.ras -o OUTPUT.ll
       raspelc sbpf [--no-rewrite] PUBLIC.rpl PREDICATE.ras -o OUTPUT.so
       raspelc evm [--no-rewrite] PUBLIC.rpl PREDICATE.ras -o RUNTIME.bin
       raspelc state build PUBLIC.ras -o OUTPUT.so
       raspelc state evm SIGNED.ras -o CREATION.bin
       raspelc state eval PUBLIC.ras < INPUT_AND_ACCOUNT_WORDS
       raspelc preview POLICY.rpl PROGRAM.ras ...
       raspelc session init [--math-int] POLICY.rpl NEW_DIR
       raspelc session init --bounded --transition EDGE.rpt POLICY.rpl NEW_DIR
       raspelc session advance DIR
       raspelc session step [--measure] DIR PROGRAM.ras
       raspelc session status DIR
       raspelc runtime init [--backend rust|wasm|wasm-process] [--require-capabilities] [--socket NAME PATH]... POLICY.rpl NEW_DIR < INPUTS
       raspelc runtime init [--bounded] --transition EDGE.rpt [--require-capabilities] POLICY.rpl NEW_DIR < INPUTS
       raspelc runtime advance DIR EXPECTED_EPOCH < INPUTS
       raspelc runtime run DIR ID PROGRAM.ras [--specialize-known] [--grant NAME]...
       raspelc runtime prepare DIR ID PROGRAM.ras [--grant NAME]...
       raspelc runtime commit DIR ID [--grant NAME]...
       raspelc runtime revoke DIR NAME
       raspelc runtime read DIR ID RECIPIENT
       raspelc runtime receipt DIR ID
       raspelc runtime status DIR
       raspelc PROGRAM.ras";

fn driver(args: &[String]) -> Result<bool> {
    if let [cmd, rest @ ..] = args {
        if cmd == "lift" {
            return symbolic::local::lift::driver(rest);
        }
        if cmd == "weighted-trace" {
            let [path] = rest else {
                return Err(USAGE.into());
            };
            return weighted::trace(&read(path)?, std::io::stdin().lock());
        }
        if cmd == "weighted" {
            return weighted::driver(rest);
        }
        if cmd == "certify" {
            return certificate::driver(rest);
        }
        if cmd == "state" {
            return native::state::driver(rest);
        }
        if cmd == "preview" {
            return session::preview(rest);
        }
        if cmd == "runtime" {
            return runtime::driver(rest);
        }
        if cmd == "session" {
            return session::driver(rest);
        }
    }
    if let [path] = args {
        if matches!(path.as_str(), "--help" | "-h") {
            println!("{USAGE}");
            return Ok(true);
        }
        let source = read(path)?;
        println!(
            "{}",
            compile(&source).map_err(|e| diagnostic(path, &source, e))?
        );
        return Ok(true);
    }
    let local = matches!(args,[cmd,flag,_,_] if cmd=="prove" && flag=="--no-solver");
    let (policy, src, output, unbounded) = match args {
        [_, _, p, s] if local => (p, s, None, false),
        [cmd, p, s] if cmd == "prove" => (p, s, None, false),
        [cmd, flag, p, s] if cmd == "prove" && flag == "--math-int" => (p, s, None, true),
        [cmd, rest @ ..]
            if matches!(cmd.as_str(), "build" | "object" | "llvm" | "sbpf" | "evm") =>
        {
            use native::Optimization;
            let (optimize, files) = match rest {
                [flag, files @ ..] if flag == "--no-rewrite" => (Optimization::Plain, files),
                [flag, files @ ..]
                    if flag == "--specialize-known"
                        && matches!(cmd.as_str(), "object" | "llvm") =>
                {
                    (Optimization::SpecializeKnown, files)
                }
                _ => (Optimization::Rewrite, rest),
            };
            let [p, s, flag, o] = files else {
                return Err(USAGE.into());
            };
            if flag != "-o" {
                return Err(USAGE.into());
            }
            let target = match cmd.as_str() {
                "build" => native::Target::Executable,
                "object" => native::Target::Object,
                "sbpf" => native::Target::Sbpf,
                "evm" => native::Target::Evm,
                _ => native::Target::Llvm,
            };
            (p, s, Some((o, target, optimize)), false)
        }
        _ => return Err(USAGE.into()),
    };
    let source = read(src)?;
    let arithmetic = !matches!(
        output,
        Some((_, native::Target::Sbpf | native::Target::Evm, _))
    );
    let step = parser_mode(&source, arithmetic)
        .and_then(Parser::program)
        .map_err(|e| diagnostic(src, &source, e))?;
    let rules = read(policy)?;
    let (mut program, mut contract) =
        policy::parse_mode(&rules, arithmetic).map_err(|e| diagnostic(policy, &rules, e))?;
    contract
        .link(&mut program, step)
        .map_err(|e| format!("{src}:{e}"))?;
    if output.is_some() && contract.requires_grants() {
        return Err("capability policies require runtime execution, use prove for analysis".into());
    }
    if let Some((_, native::Target::Sbpf | native::Target::Evm, _)) = output {
        native::check_public_predicate(&program, &contract)?;
    }
    if local {
        let accepted = symbolic::local::verify(&program, &contract)?;
        let verdict = if accepted { "VERIFIED" } else { "DENY" };
        println!("{verdict} | signed 64-bit integers | local machine proof, no solver");
        return Ok(accepted);
    }
    let proof_start = std::time::Instant::now();
    if !symbolic::prove(&program, &contract, unbounded)? {
        return Ok(false);
    }
    if let Some((out, target, optimize)) = output {
        println!("PROOF | verify_us={}", proof_start.elapsed().as_micros());
        native::build(&mut program, &contract, out, target, optimize)?;
        println!("BUILT {out}");
    }
    Ok(true)
}

#[doc(hidden)]
pub fn run_cli() -> ExitCode {
    #[cfg(target_os = "macos")]
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("__raspel_worker_v1")) {
        return eval::worker_main();
    }
    match driver(&env::args().skip(1).collect::<Vec<_>>()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_inlines_with_new_registers() {
        let ir = compile(
            "fn is_adult(x: Int) -> Bool { x >= 18 }\ninput n: Int;\nreveal is_adult(n) to o;",
        )
        .unwrap();
        assert_eq!(
            ir,
            "2 Int input n\n1 Int const 18\n1 Bool >= 0 1\n3 reveal 2 o"
        );
    }

    #[test]
    fn order_numbers_identify_only_equal_comparisons_inside_the_slice() {
        let graph = parser(
            "input x: Int; input y: Int;
            reveal x > y to r; reveal y < x to r;
            reveal x >= y to r; reveal y <= x to r;
            reveal x < y to r; reveal y > x to r;
            reveal x <= y to r; reveal y >= x to r;
            reveal !(x > y) to r; reveal !(y < x) to r;",
        )
        .unwrap()
        .program()
        .unwrap();
        let ids: Vec<_> = graph.releases.iter().map(|r| r.reg).collect();
        let numbers = graph.value_numbers(|_| true);
        for (i, &x) in ids.iter().enumerate() {
            for (j, &y) in ids.iter().enumerate() {
                assert_eq!(numbers[x] == numbers[y], i / 2 == j / 2);
            }
        }
        let live = graph.value_numbers(|id| id != ids[0]);
        assert_eq!(live[ids[1]], ids[1]);
    }

    #[test]
    fn parsing_and_precedence() {
        let ir = compile("reveal !false || false && 2 < 3 to o;").unwrap();
        assert!(ir.ends_with("1 Bool < 3 4\n1 Bool && 2 5\n1 Bool || 1 6\n1 reveal 7 o"));
    }

    #[test]
    fn nested_functions_and_select() {
        let ir = compile(
            r#"fn id(b: Bool) -> Bool { b }
            fn f(t: Bool) -> Text { if id(t) { "yes" } else { "no" } }
            reveal f(true) to a;
            reveal f(false) to b;"#,
        )
        .unwrap();
        assert_eq!(ir.matches("select").count(), 2);
        assert!(ir.ends_with("3 reveal 3 a\n4 reveal 7 b"));
    }

    #[test]
    fn untrusted_syntax_is_never_a_function_body() {
        for s in [
            "input p: Bool; fn bad(x: Int) -> Bool { p } reveal true to x;",
            "fn bad(x: Bool) -> Bool { bad(x) } reveal true to o;",
            "fn bad(x: Bool) -> Int { x } reveal true to o;",
            "fn bad(x: Bool) -> Bool { reveal x to o; } reveal true to o;",
            "fn f(x: Int) -> Int { x } reveal f(true) to o;",
            "input x: Bool; let x = 2; reveal x to o;",
            "reveal 1 == false to o;",
            "reveal if true { true } else { 5 } to o;",
            "reveal if 1 { true } else { false } to o;",
            "reveal true to unknown",
            "reveal 9223372036854775808 to o;",
            "reveal \"never to o;",
            "let x = true;",
        ] {
            assert!(compile(s).is_err(), "accepted {s}");
        }
    }

    #[test]
    fn guarded_ir_has_an_explicit_tag_and_typed_padding() {
        let ir = compile("input g: Bool; request 5 by q when g;").unwrap();
        assert_eq!(
            ir,
            "1 Bool input g\n1 Int const 5\n1 Int const 0\n1 Int select 0 1 2\n1 request 3 q 0"
        );
        assert!(compile("stop when 5; reveal true to r;").is_err());
        assert!(compile("request true by r;").is_err());
    }

    #[test]
    fn location_and_text() {
        assert!(compile("input n: Int;\nreveal !n to o;")
            .unwrap_err()
            .starts_with("2:8: expected Bool"));
        assert!(compile("reveal \"a # b\" to o; # comment")
            .unwrap()
            .contains("a # b"));
    }
}
