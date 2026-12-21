//! A closed, straight-line scalar Wasm backend. The host emits its own modules.
//! Rust owns input validation, grant binding, target selection and publication.
#[cfg(target_os = "macos")]
pub(crate) mod worker;
#[cfg(not(target_os = "macos"))]
pub(crate) mod worker {
    use super::{Result, Val};
    pub(crate) fn probe() -> Result<()> {
        Err("wasm-process requires the macOS sandbox".into())
    }
    pub(super) fn exchange(_: &[u8], _: &[Val], _: &mut [Val]) -> Result<()> {
        probe()
    }
}

mod order;
mod selector;
use super::{Backend, Program, Result, Ty, Value};
use order::Order;
use std::collections::BTreeMap;
use wasm_encoder::{
    CodeSection, ExportKind, ExportSection, Function, FunctionSection, Instruction as I, Module,
    TypeSection, ValType::I64,
};
use wasmi::{CompilationMode, Config, Engine, Linker, Store, Val};
use wasmi_core::FuelCostsProvider;
use wasmparser::{Operator as Op, Parser, Payload};

const MAX_REGS: usize = 4096;
const MAX_INPUTS: usize = 128;
const MAX_SLOTS: usize = 64;
const MAX_BYTES: usize = 128 * 1024;
const FUEL: u64 = 100_000;
const ORDER_THRESHOLD: usize = 8 * 1024;
const EXPORT: &str = "evaluate";

// Text has only equality and selection. Assign IDs to live literals first,
// then live inputs. No text bytes, addresses or host handles cross the ABI.
#[derive(Default)]
struct Atoms<'a> {
    text: BTreeMap<&'a str, i64>,
    order: Option<Order>,
}

impl<'a> Atoms<'a> {
    fn intern(&mut self, text: &'a str) -> i64 {
        let id = self.text.len() as i64;
        *self.text.entry(text).or_insert(id)
    }
    fn encode(&self, value: Value<'_>) -> Result<i64> {
        match value {
            Value::Int(n) => self.order.as_ref().map_or(Ok(n), |order| order.encode(n)),
            Value::Bool(b) => Ok(i64::from(b)),
            Value::Text(text) => self
                .text
                .get(text)
                .copied()
                .ok_or_else(|| "unknown Wasm text atom".into()),
        }
    }
}

struct Plan<'a> {
    bytes: Vec<u8>,
    fuel: u64,
    args: Vec<usize>,
    atoms: Atoms<'a>,
}

// One audited, straight-line function in a fresh Wasmi 2.0.6 engine.
// The default meter charges one unit per block and one per allowed
// operator except End. Count while encoding so process mode needs no
// guest parser or engine in the supervisor.
struct Body {
    code: Function,
    execution: u64,
}

impl Body {
    fn new(locals: u32) -> Self {
        Self {
            code: Function::new([(locals, I64)]),
            execution: 1 + FuelCostsProvider::default().fuel_for_zeroed_locals(locals),
        }
    }

    fn instruction(&mut self, op: &I<'_>) {
        self.code.instruction(op);
        self.execution += 1;
    }

    fn finish(mut self) -> (Function, u64) {
        self.code.instruction(&I::End);
        // Lazy translation charges the body (including local declarations
        // and End), not the surrounding module or body length prefix.
        let translation =
            FuelCostsProvider::default().fuel_for_translating_bytes(self.code.byte_len() as u64);
        (self.code, translation + self.execution)
    }
}

fn count_uses(program: &Program, number: impl Fn(usize) -> usize) -> Vec<usize> {
    let mut uses = vec![0usize; program.code.len()];
    for slot in &program.releases {
        uses[number(slot.reg)] += 1;
        if let Some(tag) = slot.enabled {
            uses[number(tag)] += 1;
        }
    }
    for (id, inst) in program.code.iter().enumerate().rev() {
        if uses[id] != 0 {
            for &dep in &inst.args {
                uses[number(dep)] += 1;
            }
        }
    }
    uses
}

fn lower(program: &Program) -> Result<Plan<'_>> {
    if program.releases.len() > MAX_SLOTS {
        return Err("Wasm release limit exceeded".into());
    }
    // Slice the graph from observed slots, excluding unrelated policy facts,
    // inputs and unused bindings. All edges refer to earlier registers.
    let original = count_uses(program, |r| r);
    if original.iter().filter(|&&n| n != 0).count() > MAX_REGS {
        return Err("Wasm register limit exceeded".into());
    }
    // Enforce the original register limit first. Recount only edges
    // from representative definitions, but keep every output position.
    let numbers = program.value_numbers(|id| original[id] != 0);
    drop(original);
    let uses = count_uses(program, |r| numbers[r]);
    let plain = module(program, &numbers, &uses, None)?;
    // Large immediates can dominate the fuel for lazy translation.
    // Compare actual module sizes before selecting a representation.
    if plain.bytes.len() > ORDER_THRESHOLD {
        if let Some(order) = Order::from_slice(program, &uses)? {
            let compact = module(program, &numbers, &uses, Some(order))?;
            if compact.bytes.len() < plain.bytes.len() {
                return Ok(compact);
            }
        }
    }
    Ok(plain)
}

fn module<'a>(
    program: &'a Program,
    numbers: &[usize],
    uses: &[usize],
    order: Option<Order>,
) -> Result<Plan<'a>> {
    let mut locals = vec![None; uses.len()];
    let mut args = vec![];
    let mut shared = vec![];
    let mut atoms = Atoms {
        order,
        ..Atoms::default()
    };
    // Floor division, min and max read an operand twice, so it must sit in
    // a local unless it is an immediate that can be pushed again.
    let reread: std::collections::BTreeSet<usize> = program
        .code
        .iter()
        .enumerate()
        .filter(|&(id, _)| uses[id] != 0)
        .flat_map(|(_, inst)| match inst.op.as_str() {
            "/" => vec![numbers[inst.args[0]]],
            "min" | "max" => inst.args.iter().map(|&a| numbers[a]).collect(),
            _ => vec![],
        })
        .collect();
    for (id, inst) in program.code.iter().enumerate() {
        if uses[id] == 0 {
            continue;
        }
        if inst.op.starts_with("input ") {
            locals[id] = Some(args.len() as u32);
            args.push(id);
            continue;
        }
        // Intern live text in original order, even when select emits its
        // guard last. One-byte immediates are as cheap as a local.get.
        let small = inst
            .op
            .strip_prefix("const ")
            .is_some_and(|raw| match inst.ty {
                Ty::Bool => true,
                Ty::Text => atoms.intern(&raw[1..raw.len() - 1]) < 64,
                Ty::Int => raw.parse::<i64>().is_ok_and(|n| (-64..64).contains(&n)),
            });
        if (uses[id] > 1 || reread.contains(&id)) && !small {
            shared.push(id);
        }
    }
    if args.len() > MAX_INPUTS {
        return Err("Wasm input limit exceeded".into());
    }
    let mut types = TypeSection::new();
    types
        .ty()
        .function(vec![I64; args.len()], vec![I64; program.releases.len() * 2]);
    let mut funcs = FunctionSection::new();
    funcs.function(0);
    let mut exports = ExportSection::new();
    exports.export(EXPORT, ExportKind::Func, 0);
    let mut body = Body::new(shared.len() as u32);
    // Each shared definition is emitted once before its users. Single-use
    // definitions are emitted directly on the operand stack at their use.
    let mut stack = Emission::new(program, numbers, uses);
    for (index, id) in shared.into_iter().enumerate() {
        emit(&mut body, program, numbers, &locals, &atoms, &mut stack, id)?;
        let local = (args.len() + index) as u32;
        body.instruction(&I::LocalSet(local));
        locals[id] = Some(local);
    }
    for slot in &program.releases {
        if let Some(tag) = slot.enabled {
            emit(
                &mut body, program, numbers, &locals, &atoms, &mut stack, tag,
            )?;
        } else {
            body.instruction(&I::I64Const(1));
        }
        emit(
            &mut body, program, numbers, &locals, &atoms, &mut stack, slot.reg,
        )?;
    }
    let (body, fuel) = body.finish();
    let mut code = CodeSection::new();
    code.function(&body);
    let mut m = Module::new();
    m.section(&types)
        .section(&funcs)
        .section(&exports)
        .section(&code);
    let bytes = m.finish();
    if bytes.len() > MAX_BYTES {
        return Err("Wasm byte limit exceeded".into());
    }
    Ok(Plan {
        bytes,
        fuel,
        args,
        atoms,
    })
}

// Boolean values are canonical 0 or 1 at either width. Locals, select
// arms and the ABI use words. Comparisons and select guards use flags.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Width {
    Word,
    Flag,
}

struct Emission {
    // For a Boolean join, casts required with i32 operands minus casts
    // required with i64 operands. A fixed-width producer contributes
    // -1 for a flag and +1 for a word.
    delta: Vec<i8>,
    // Only single-use comparison registers may change polarity.
    reversed: BTreeMap<usize, &'static str>,
    work: Vec<(usize, bool, Width)>,
}

enum Join {
    And,
    Or,
}

// select(g, a, b) = select(!g, b, a). Complementing a comparison
// exposes the opposite literal arms without an extra instruction.
// Count uses after sharing, including presence tags and releases.
fn reversed_guard(
    program: &Program,
    id: usize,
    numbers: &[usize],
    uses: &[usize],
) -> Option<(usize, &'static str)> {
    let inst = &program.code[id];
    let ("select", Ty::Bool, &[g, a, b]) = (inst.op.as_str(), inst.ty, inst.args.as_slice()) else {
        return None;
    };
    let guard = numbers[g];
    if uses[guard] != 1
        || (program.code[a].op != "const false" && program.code[b].op != "const true")
    {
        return None;
    }
    Some((guard, complement(&program.code[guard].op)?))
}

fn complement(op: &str) -> Option<&'static str> {
    Some(match op {
        "==" => "!=",
        "!=" => "==",
        "<" => ">=",
        "<=" => ">",
        ">" => "<=",
        ">=" => "<",
        _ => return None,
    })
}

fn comparison(op: &str) -> Result<I<'static>> {
    Ok(match op {
        "==" => I::I64Eq,
        "!=" => I::I64Ne,
        "<" => I::I64LtS,
        "<=" => I::I64LeS,
        ">" => I::I64GtS,
        ">=" => I::I64GeS,
        _ => return Err("unsupported Wasm instruction".into()),
    })
}

// For canonical Boolean values, select(g, x, false) = g AND x
// and select(g, true, y) = g OR y. Only a literal can disappear.
// Apply the same operand choice when costing and emitting the tree.
fn boolean_join(
    program: &Program,
    id: usize,
    numbers: &[usize],
    reversed: &BTreeMap<usize, &'static str>,
) -> Option<(Join, [usize; 2])> {
    let inst = &program.code[id];
    match (inst.op.as_str(), inst.args.as_slice()) {
        ("&&", &[a, b]) => Some((Join::And, [a, b])),
        ("||", &[a, b]) => Some((Join::Or, [a, b])),
        ("select", &[g, a, b]) if inst.ty == Ty::Bool => {
            let (a, b) = if reversed.contains_key(&numbers[g]) {
                (b, a)
            } else {
                (a, b)
            };
            if program.code[b].op == "const false" {
                Some((Join::And, [g, a]))
            } else if program.code[a].op == "const true" {
                Some((Join::Or, [g, b]))
            } else {
                None
            }
        }
        _ => None,
    }
}

impl Emission {
    fn new(program: &Program, numbers: &[usize], uses: &[usize]) -> Self {
        let mut delta = vec![1i8; program.code.len()];
        let mut reversed = BTreeMap::new();
        for (id, inst) in program.code.iter().enumerate() {
            if uses[id] == 0 {
                continue;
            }
            if let Some((guard, op)) = reversed_guard(program, id, numbers, uses) {
                reversed.insert(guard, op);
            }
            delta[id] = if let Some((_, [a, b])) = boolean_join(program, id, numbers, &reversed) {
                // Each edge can convert the cheaper result for one
                // cast, so a child's contribution is in -1..=1.
                // A shared child is already stored as a word.
                let cost = |arg: usize| {
                    let child = numbers[arg];
                    if uses[child] == 1 {
                        delta[child].signum()
                    } else {
                        1
                    }
                };
                cost(a) + cost(b)
            } else if matches!(
                inst.op.as_str(),
                "!" | "==" | "!=" | "<" | "<=" | ">" | ">="
            ) {
                -1
            } else {
                1
            };
        }
        Self {
            delta,
            reversed,
            work: Vec::new(),
        }
    }
}

// Iterative postorder keeps long chains of let bindings off the host call
// stack. Each root leaves one i64 above any earlier arguments or outputs.
fn emit(
    body: &mut Body,
    program: &Program,
    numbers: &[usize],
    locals: &[Option<u32>],
    atoms: &Atoms<'_>,
    stack: &mut Emission,
    root: usize,
) -> Result<()> {
    use Width::{Flag, Word};
    if let Some(selector) = selector::plan(program, numbers, locals, root) {
        return selector.emit(body);
    }
    let Emission {
        delta,
        reversed,
        work,
    } = stack;
    work.push((root, false, Word));
    while let Some((id, ready, wanted)) = work.pop() {
        let id = numbers[id];
        let inst = &program.code[id];
        // A tie lets the consumer choose without paying an extra cast.
        let width = if locals[id].is_some() || delta[id] > 0 {
            Word
        } else if delta[id] < 0 {
            Flag
        } else {
            wanted
        };
        if let Some(local) = locals[id] {
            body.instruction(&I::LocalGet(local));
        } else if let Some(raw) = inst.op.strip_prefix("const ") {
            let literal = match inst.ty {
                Ty::Bool => i64::from(raw == "true"),
                Ty::Int => atoms.encode(Value::Int(
                    raw.parse().map_err(|_| "invalid integer literal")?,
                ))?,
                Ty::Text => atoms.encode(Value::Text(&raw[1..raw.len() - 1]))?,
            };
            body.instruction(&I::I64Const(literal));
        } else if matches!(inst.op.as_str(), "/" | "min" | "max") {
            let operand = |arg: usize| -> Result<I<'static>> {
                let arg = numbers[arg];
                if let Some(local) = locals[arg] {
                    return Ok(I::LocalGet(local));
                }
                let raw = program.code[arg]
                    .op
                    .strip_prefix("const ")
                    .ok_or("arithmetic operand must be a local or literal")?;
                Ok(I::I64Const(
                    raw.parse().map_err(|_| "invalid integer literal")?,
                ))
            };
            let (a, b) = (operand(inst.args[0])?, operand(inst.args[1])?);
            let sequence = if inst.op == "/" {
                // Truncating quotient minus one when the remainder is negative.
                vec![
                    a.clone(),
                    b.clone(),
                    I::I64DivS,
                    a,
                    b,
                    I::I64RemS,
                    I::I64Const(0),
                    I::I64LtS,
                    I::I64ExtendI32U,
                    I::I64Sub,
                ]
            } else {
                let test = if inst.op == "min" {
                    I::I64LtS
                } else {
                    I::I64GtS
                };
                vec![a.clone(), b.clone(), a, b, test, I::Select]
            };
            for op in &sequence {
                body.instruction(op);
            }
        } else if !ready {
            work.push((id, true, wanted));
            if let Some((_, [a, b])) = boolean_join(program, id, numbers, reversed) {
                work.push((b, false, width));
                work.push((a, false, width));
            } else if inst.op == "select" {
                // Wasm consumes the two alternatives followed by the guard.
                work.push((inst.args[0], false, Flag));
                work.push((inst.args[2], false, Word));
                work.push((inst.args[1], false, Word));
            } else {
                work.extend(inst.args.iter().rev().map(|&arg| (arg, false, Word)));
            }
            continue;
        } else if let Some((op, _)) = boolean_join(program, id, numbers, reversed) {
            body.instruction(&match (op, width) {
                (Join::And, Flag) => I::I32And,
                (Join::Or, Flag) => I::I32Or,
                (Join::And, Word) => I::I64And,
                (Join::Or, Word) => I::I64Or,
            });
        } else if inst.op == "select" {
            body.instruction(&I::Select);
        } else {
            let op = match reversed.get(&id).copied().unwrap_or(&inst.op) {
                "!" => I::I64Eqz,
                "+" => I::I64Add,
                "-" => I::I64Sub,
                "*" => I::I64Mul,
                op => comparison(op)?,
            };
            body.instruction(&op);
        }
        match (width, wanted) {
            (Word, Flag) => body.instruction(&I::I32WrapI64),
            (Flag, Word) => body.instruction(&I::I64ExtendI32U),
            _ => continue,
        };
    }
    Ok(())
}

// Defense against accidental expansion of the emitter. Wasmi separately
// validates the complete module, function types and operand stack.
fn audit(bytes: &[u8]) -> Result<()> {
    if bytes.len() > MAX_BYTES {
        return Err("Wasm byte limit exceeded".into());
    }
    let invalid = |_| "invalid Wasm module";
    let mut bodies = 0;
    for item in Parser::new(0).parse_all(bytes) {
        match item.map_err(invalid)? {
            Payload::Version {
                encoding: wasmparser::Encoding::Module,
                ..
            }
            | Payload::End(_) => {}
            Payload::TypeSection(s) if s.count() == 1 => {}
            Payload::FunctionSection(s) if s.count() == 1 => {}
            Payload::ExportSection(s) if s.count() == 1 => {
                let e = s
                    .into_iter()
                    .next()
                    .ok_or("missing Wasm export")?
                    .map_err(invalid)?;
                if e.name != EXPORT || e.kind != wasmparser::ExternalKind::Func || e.index != 0 {
                    return Err("unexpected Wasm export".into());
                }
            }
            Payload::CodeSectionStart { count: 1, .. } => {}
            Payload::CodeSectionEntry(body) => {
                bodies += 1;
                for local in body.get_locals_reader().map_err(invalid)? {
                    let (n, ty) = local.map_err(invalid)?;
                    if n as usize > MAX_REGS || ty != wasmparser::ValType::I64 {
                        return Err("invalid Wasm local".into());
                    }
                }
                for opcode in body.get_operators_reader().map_err(invalid)? {
                    match opcode.map_err(invalid)? {
                        Op::LocalGet { .. }
                        | Op::LocalSet { .. }
                        | Op::I64Const { .. }
                        | Op::Select
                        | Op::I32WrapI64
                        | Op::I64ExtendI32U
                        | Op::I64Eqz
                        | Op::I64Eq
                        | Op::I64Ne
                        | Op::I64LtS
                        | Op::I64LeS
                        | Op::I64GtS
                        | Op::I64GeS
                        | Op::I32And
                        | Op::I32Or
                        | Op::I64And
                        | Op::I64Or
                        | Op::I64Add
                        | Op::I64Sub
                        | Op::I64Mul
                        | Op::I64DivS
                        | Op::I64RemS
                        | Op::End => {}
                        _ => return Err("forbidden Wasm instruction".into()),
                    }
                }
            }
            _ => return Err("forbidden Wasm section".into()),
        }
    }
    if bodies != 1 {
        return Err("expected one Wasm function".into());
    }
    Ok(())
}

fn compile(bytes: &[u8]) -> Result<(Engine, wasmi::Module)> {
    audit(bytes)?;
    let mut config = Config::default();
    config
        .compilation_mode(CompilationMode::LazyTranslation)
        .consume_fuel(true);
    let engine = Engine::new(&config);
    let module = wasmi::Module::new(&engine, bytes).map_err(|_| "Wasm validation failed")?;
    if module.imports().next().is_some() {
        return Err("forbidden Wasm import".into());
    }
    Ok((engine, module))
}

fn invoke(bytes: &[u8], args: &[Val], outputs: &mut [Val], fuel: u64) -> Result<()> {
    let (engine, module) = compile(bytes)?;
    let mut store = Store::new(&engine, ());
    store
        .set_fuel(fuel)
        .map_err(|_| "Wasm fuel configuration failed")?;
    let instance = Linker::<()>::new(&engine)
        .instantiate_and_start(&mut store, &module)
        .map_err(|_| "Wasm instantiation failed")?;
    let evaluate = instance
        .get_func(&store, EXPORT)
        .ok_or("missing Wasm function")?;
    evaluate
        .call(&mut store, args, outputs)
        .map_err(|_| "Wasm execution failed or exhausted fuel".into())
}

pub(super) fn preflight(program: &Program, backend: Backend) -> Result<()> {
    let plan = lower(program)?;
    // Check only the selected encoding. Large literals may have made
    // the discarded plain module too expensive. Keep the runtime meter.
    if plan.fuel > FUEL {
        return Err("Wasm fuel limit exceeded during preflight".into());
    }
    if backend == Backend::WasmProcess {
        return worker::exchange(&plan.bytes, &[], &mut []);
    }
    compile(&plan.bytes).map(|_| ())
}

pub(super) fn check<'a>(program: &'a Program, regs: &[Value<'a>], backend: Backend) -> Result<()> {
    let mut plan = lower(program)?;
    if let Some(order) = &mut plan.atoms.order {
        order.bind(&plan.args, regs)?;
    }
    let mut args = Vec::with_capacity(plan.args.len());
    for &id in &plan.args {
        if let Value::Text(s) = regs[id] {
            plan.atoms.intern(s);
        }
        args.push(Val::I64(plan.atoms.encode(regs[id])?));
    }
    let mut results = vec![Val::I64(0); 2 * program.releases.len()];
    if backend == Backend::WasmProcess {
        worker::exchange(&plan.bytes, &args, &mut results)?;
    } else {
        invoke(&plan.bytes, &args, &mut results, FUEL)?;
    }
    compare(program, regs, &plan.atoms, &results)
}

fn compare(
    program: &Program,
    regs: &[Value<'_>],
    atoms: &Atoms<'_>,
    results: &[Val],
) -> Result<()> {
    if results.len() != 2 * program.releases.len() {
        return Err("invalid Wasm result arity".into());
    }
    let (pairs, _) = results.as_chunks::<2>();
    for (slot, [present, value]) in program.releases.iter().zip(pairs) {
        let tag = match slot.enabled {
            Some(r) => i64::from(regs[r].boolean()?),
            None => 1,
        };
        // The same injective encoding covers every literal and bound
        // input, including the integer zero used for absent padding.
        // Compare the expected code directly. Mail always uses host values.
        let payload = atoms.encode(regs[slot.reg])?;
        if present.i64() != Some(tag) || value.i64() != Some(payload) {
            return Err("Wasm result disagrees with reference execution".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parser, policy};

    #[test]
    fn closed_module_uses_only_live_inputs_and_no_text_bytes() {
        let (mut program, mut p) = policy::parse(
            "input unrelated: Int; input s: Text; assume unrelated > 3; observer r budget 1;",
        )
        .unwrap();
        p.link(
            &mut program,
            parser(r#"input s: Text; reveal s == "private-label" to r;"#)
                .unwrap()
                .program()
                .unwrap(),
        )
        .unwrap();
        let plan = lower(&program).unwrap();
        assert_eq!(plan.args, [p.inputs[1]]);
        assert_eq!(&plan.bytes[..4], b"\0asm");
        assert!(!plan.bytes.windows(13).any(|w| w == b"private-label"));
        let (_, module) = compile(&plan.bytes).unwrap();
        assert_eq!(module.imports().count(), 0);
        assert_eq!(module.exports().count(), 1);
        let mut out = vec![Val::I64(0); 2];
        assert!(invoke(&plan.bytes, &[Val::I64(0)], &mut out, 0).is_err());
        invoke(&plan.bytes, &[Val::I64(0)], &mut out, FUEL).unwrap();
        assert_eq!(out[1].i64(), Some(1));
    }

    #[test]
    fn predicted_fuel_matches_a_fresh_engine_at_the_exact_boundary() {
        // Cross the local-zeroing charge boundary and the one-byte
        // function-length boundary. Include shared guards and select.
        for count in [0, 1, 8, 9, 30] {
            let mut src = String::from(
                "input x: Int; input y: Int; input b: Bool;
                 reveal if b { x } else { y } to r;
                 reveal (!b || x < y) && x != 9223372036854775807 to r;",
            );
            for k in 0..count {
                src.push_str(&format!("reveal x >= {k} to r; reveal x >= {k} to r;"));
            }
            let program = parser(&src).unwrap().program().unwrap();
            let plan = lower(&program).unwrap();
            let mut out = vec![Val::I64(0); 2 * program.releases.len()];
            for b in [0, 1] {
                let args = [Val::I64(i64::MIN), Val::I64(i64::MAX), Val::I64(b)];
                invoke(&plan.bytes, &args, &mut out, plan.fuel).unwrap();
                assert!(invoke(&plan.bytes, &args, &mut out, plan.fuel - 1).is_err());
            }
        }
    }

    #[test]
    fn boolean_flags_widen_at_shared_values_and_select_boundaries() {
        let src = "input x: Int; input y: Int; input b: Bool;
                   let q = (x < y && x >= 0) || !b;
                   reveal q to r;
                   reveal if q { x == 1 && y != 2 } else { b } to r;
                   reveal q && b to r when q;";
        let program = parser(src).unwrap().program().unwrap();
        let plan = lower(&program).unwrap();
        for x in [-1, 0, 1, 2] {
            for y in [0, 1, 2, 3] {
                for b in [false, true] {
                    let args = [Val::I64(x), Val::I64(y), Val::I64(i64::from(b))];
                    let mut results = vec![Val::I64(0); 6];
                    invoke(&plan.bytes, &args, &mut results, FUEL).unwrap();
                    let q = (x < y && x >= 0) || !b;
                    let branch = if q { x == 1 && y != 2 } else { b };
                    let expected = [true, q, true, branch, q, q && b];
                    for (actual, bit) in results.iter().zip(expected) {
                        assert_eq!(actual.i64(), Some(i64::from(bit)));
                    }
                }
            }
        }
    }

    #[test]
    fn boolean_selects_with_one_literal_match_direct_joins() {
        let prefix = "input g: Bool; input b: Bool; ";
        let src = format!(
            "{prefix}reveal if g {{ b }} else {{ false }} to r;
                         reveal if g {{ true }} else {{ b }} to r;"
        );
        let direct = format!("{prefix}reveal g && b to r; reveal g || b to r;");
        let a = parser(&src).unwrap().program().unwrap();
        let b = parser(&direct).unwrap().program().unwrap();
        let plan = lower(&a).unwrap();
        assert_eq!(plan.bytes, lower(&b).unwrap().bytes);
        for g in [0, 1] {
            for bit in [0, 1] {
                let mut out = vec![Val::I64(0); 4];
                invoke(&plan.bytes, &[Val::I64(g), Val::I64(bit)], &mut out, FUEL).unwrap();
                let words: Vec<_> = out.iter().map(|v| v.i64().unwrap()).collect();
                assert_eq!(words, [1, g & bit, 1, g | bit]);
            }
        }
    }

    #[test]
    fn reversed_literal_arms_use_the_complementary_comparison() {
        let prefix = "input x: Int; input y: Int; input b: Bool;";
        for (op, inverse) in [
            ("==", "!="),
            ("!=", "=="),
            ("<", ">="),
            ("<=", ">"),
            (">", "<="),
            (">=", "<"),
        ] {
            for (a, b, join) in [("false", "b", "&&"), ("b", "true", "||")] {
                let src = format!("{prefix} reveal if x {op} y {{ {a} }} else {{ {b} }} to r;");
                let direct = format!("{prefix} reveal x {inverse} y {join} b to r;");
                let program = parser(&src).unwrap().program().unwrap();
                let reference = parser(&direct).unwrap().program().unwrap();
                assert_eq!(
                    lower(&program).unwrap().bytes,
                    lower(&reference).unwrap().bytes
                );
            }
        }
    }

    #[test]
    fn a_mirrored_presence_guard_cannot_be_reversed_for_one_use() {
        let program = parser(
            "input x: Int; input y: Int; input b: Bool;
             reveal if x >= y { false } else { b } to r;
             reveal b to r when y <= x;",
        )
        .unwrap()
        .program()
        .unwrap();
        let plan = lower(&program).unwrap();
        for x in [i64::MIN, 0, i64::MAX] {
            for y in [i64::MIN, 0, i64::MAX] {
                for b in [0, 1] {
                    let args = [Val::I64(x), Val::I64(y), Val::I64(b)];
                    let mut out = vec![Val::I64(0); 4];
                    invoke(&plan.bytes, &args, &mut out, FUEL).unwrap();
                    let words: Vec<_> = out.iter().map(|v| v.i64().unwrap()).collect();
                    let g = i64::from(x >= y);
                    assert_eq!(words, [1, (1 - g) & b, g, g & b]);
                }
            }
        }
    }

    #[test]
    fn mixed_flags_reach_select_without_a_word_round_trip() {
        let src = "input x: Int; input y: Int; input b: Bool;
                   let q = x < y;
                   reveal q to r;
                   reveal if (q && x != 1) || y == 0 { q } else { b } to r;
                   reveal if (b || x <= 2) && y > 0 { x } else { y } to r;
                   reveal if true && x >= 3 { false } else { q } to r;";
        let program = parser(src).unwrap().program().unwrap();
        let plan = lower(&program).unwrap();
        // Only q needs to be extended, for its shared word local.
        let mut extensions = 0;
        for item in Parser::new(0).parse_all(&plan.bytes) {
            if let Payload::CodeSectionEntry(body) = item.unwrap() {
                for op in body.get_operators_reader().unwrap() {
                    if matches!(op.unwrap(), Op::I64ExtendI32U) {
                        extensions += 1;
                    }
                }
            }
        }
        assert_eq!(extensions, 1);
        for x in [i64::MIN, 1, 2, 3, i64::MAX] {
            for y in [-1, 0, 2, i64::MAX] {
                for b in [false, true] {
                    let args = [Val::I64(x), Val::I64(y), Val::I64(i64::from(b))];
                    let mut out = vec![Val::I64(0); 8];
                    invoke(&plan.bytes, &args, &mut out, FUEL).unwrap();
                    let values: Vec<_> = out.iter().map(|v| v.i64().unwrap()).collect();
                    let q = x < y;
                    let a = if (q && x != 1) || y == 0 { q } else { b };
                    let n = if (b || x <= 2) && y > 0 { x } else { y };
                    assert_eq!(
                        values,
                        [1, q as i64, 1, a as i64, 1, n, 1, (q && x < 3) as i64]
                    );
                }
            }
        }
    }

    #[test]
    fn shared_nodes_are_materialized_once_even_with_two_uses_in_one_parent() {
        // Expanding both edges would double work at each level. The guard
        // and both alternatives must also use the original text numbering.
        let mut src = String::from("input b: Bool; let q0 = !b;");
        for n in 1..=48 {
            src.push_str(&format!("let q{n} = q{} && q{};", n - 1, n - 1));
        }
        src.push_str(
            r#"let label = if q48 { "first" } else { "second" };
            reveal "earlier" to r; reveal label to r; reveal q48 to r when q48;"#,
        );
        let program = parser(&src).unwrap().program().unwrap();
        let plan = lower(&program).unwrap();
        assert!(plan.bytes.len() < 1024);
        assert_eq!(plan.atoms.encode(Value::Text("first")).unwrap(), 0);
        assert_eq!(plan.atoms.encode(Value::Text("earlier")).unwrap(), 2);
        for b in [0, 1] {
            let mut results = vec![Val::I64(0); 6];
            invoke(&plan.bytes, &[Val::I64(b)], &mut results, FUEL).unwrap();
            let outputs: Vec<_> = results.iter().map(|v| v.i64().unwrap()).collect();
            assert_eq!(outputs, [1, 2, 1, b, 1 - b, 1 - b]);
        }
    }

    #[test]
    fn sharing_preserves_live_literal_order_typed_operands_and_slot_count() {
        let source = r#"input x: Int; input y: Int;
            let dead = if x < y { "B" } else { "A" };
            reveal if x < y { "A" } else { "B" } to r;
            reveal if x < y { "A" } else { "B" } to r;
            reveal if y < x { "A" } else { "B" } to r;
            reveal x < y to r when x < y;
            reveal y < x to r when y < x;"#;
        let program = parser(source).unwrap().program().unwrap();
        let plan = lower(&program).unwrap();
        assert_eq!(plan.atoms.encode(Value::Text("A")).unwrap(), 0);
        assert_eq!(plan.atoms.encode(Value::Text("B")).unwrap(), 1);
        for (x, y) in [(1, 2), (2, 1), (1, 1)] {
            let mut results = vec![Val::I64(0); 10];
            invoke(&plan.bytes, &[Val::I64(x), Val::I64(y)], &mut results, FUEL).unwrap();
            let words: Vec<_> = results.iter().map(|v| v.i64().unwrap()).collect();
            let (a, b) = (i64::from(x < y), i64::from(y < x));
            assert_eq!(words, [1, 1 - a, 1, 1 - a, 1, 1 - b, a, a, b, b]);
        }
    }

    #[test]
    fn mirrored_order_tests_share_code_without_losing_ties_or_presence() {
        let source = "input x: Int; input y: Int;
            reveal x >= y to r; reveal y <= x to r;
            reveal y < x to r when x >= y; reveal x > y to r when y <= x;";
        let program = parser(source).unwrap().program().unwrap();
        let plan = lower(&program).unwrap();
        // Keep the first live spelling for each comparison. Only the
        // later, equivalent uses should disappear from the code.
        let direct = source.replace("y <= x", "x >= y").replace("x > y", "y < x");
        let reference = parser(&direct).unwrap().program().unwrap();
        assert_eq!(plan.bytes, lower(&reference).unwrap().bytes);
        for x in [i64::MIN, 0, i64::MAX] {
            for y in [i64::MIN, 0, i64::MAX] {
                let mut results = vec![Val::I64(0); 8];
                invoke(&plan.bytes, &[Val::I64(x), Val::I64(y)], &mut results, FUEL).unwrap();
                let words: Vec<_> = results.iter().map(|v| v.i64().unwrap()).collect();
                let (a, b) = (i64::from(x >= y), i64::from(x > y));
                assert_eq!(words, [1, a, 1, a, a, b, a, b]);
            }
        }
    }

    #[test]
    fn ordered_integer_payloads_require_exact_codes_even_when_absent() {
        let mut source = String::from("input t: Int; let a0 = true;");
        for n in 1..=800 {
            source.push_str(&format!("let a{n} = a{} && t < {};", n - 1, i64::MAX - n));
        }
        source.push_str("reveal a800 to r; reveal t to r; reveal t to r when !a800;");
        let program = parser(&source).unwrap().program().unwrap();
        let mut plan = lower(&program).unwrap();
        let mut regs = vec![Value::Int(i64::MIN)];
        for inst in &program.code[1..] {
            regs.push(super::super::eval(inst, &regs).unwrap());
        }
        let order = plan.atoms.order.as_mut().unwrap();
        order.bind(&plan.args, &regs).unwrap();
        let min = order.encode(i64::MIN).unwrap();
        let padding = order.encode(0).unwrap();
        assert_ne!(min, padding);
        let mut out = vec![Val::I64(0); 6];
        invoke(&plan.bytes, &[Val::I64(min)], &mut out, FUEL).unwrap();
        assert_eq!(out[3].i64(), Some(min));
        assert_eq!(out[4].i64(), Some(0));
        assert_eq!(out[5].i64(), Some(padding));
        compare(&program, &regs, &plan.atoms, &out).unwrap();
        for (index, wrong) in [(3, i64::MIN), (3, padding), (5, min), (5, i64::MAX)] {
            let mut corrupt = out.clone();
            corrupt[index] = Val::I64(wrong);
            assert!(compare(&program, &regs, &plan.atoms, &corrupt).is_err());
        }
    }

    #[test]
    fn stack_emission_still_enforces_original_live_register_limit() {
        let mut src = String::from("input x0: Bool;");
        for n in 1..MAX_REGS {
            src.push_str(&format!("let x{n} = !x{};", n - 1));
        }
        let root = MAX_REGS - 1;
        let source = format!("{src} reveal x{root} to r;");
        let program = parser(&source).unwrap().program().unwrap();
        let plan = lower(&program).unwrap();
        let mut results = vec![Val::I64(0); 2];
        invoke(&plan.bytes, &[Val::I64(0)], &mut results, FUEL).unwrap();
        assert_eq!(results[1].i64(), Some(1));
        let source = format!("{src} reveal !x{root} to r;");
        let graph = parser(&source).unwrap().program().unwrap();
        assert_eq!(lower(&graph).err().unwrap(), "Wasm register limit exceeded");
    }

    #[test]
    fn compare_rejects_changed_tag_value_type_or_arity() {
        let program = parser("reveal true to a;").unwrap().program().unwrap();
        let atoms = Atoms::default();
        for values in [
            vec![Val::I64(0), Val::I64(1)],
            vec![Val::I64(1), Val::I64(0)],
            vec![Val::I64(1), Val::I32(1)],
            vec![],
        ] {
            assert!(compare(&program, &[Value::Bool(true)], &atoms, &values).is_err());
        }
    }

    #[test]
    fn audit_rejects_new_sections_and_unexpected_operations() {
        // Valid core sections outside Raspel's ABI must fail before linking.
        for section in [2u8, 4, 5, 6, 8, 9, 11] {
            let mut bytes = b"\0asm\x01\0\0\0".to_vec();
            bytes.extend([section, 1, 0]);
            assert_eq!(audit(&bytes).unwrap_err(), "forbidden Wasm section");
        }
        let mut f = Function::new([]);
        f.instruction(&I::Nop).instruction(&I::End);
        let mut code = CodeSection::new();
        code.function(&f);
        let mut module = Module::new();
        module.section(&code);
        assert_eq!(
            audit(&module.finish()).unwrap_err(),
            "forbidden Wasm instruction"
        );
        assert!(audit(&vec![0; MAX_BYTES + 1]).is_err());
    }

    #[test]
    fn text_ids_preserve_aliases_and_literal_equality() {
        let rules = "input a: Text; input b: Text; observer o budget 3;";
        let source = r#"input b: Text; input a: Text;
            reveal a == b to o;
            reveal a != "cat" to o;
            reveal if a == b { "same" } else { b } to o;"#;
        for (inputs, expected) in [
            ("cat\ncat\n", "true\nfalse\n\"same\"\n"),
            ("一\n一\n", "true\ntrue\n\"same\"\n"),
            ("cat\n一\n", "false\nfalse\n\"一\"\n"),
            ("\ncat\n", "false\ntrue\n\"cat\"\n"),
        ] {
            let (mut program, mut p) = policy::parse(rules).unwrap();
            p.link(&mut program, parser(source).unwrap().program().unwrap())
                .unwrap();
            let mail =
                super::super::execute(&program, &p, inputs, super::super::Backend::Wasm).unwrap();
            assert_eq!(mail["o"], expected);
        }
    }
}
