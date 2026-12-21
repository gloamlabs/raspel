//! Scalar object ABI. Only compiler-generated names and canonical integers
//! enter LLVM IR. The caller owns typed, readable/writable i64 buffers.
mod thresholds;

use super::plan::{Plan, Slot};
use crate::{policy::Policy, Program, Result, Ty};
use std::fmt::Write;

pub(super) fn generate(program: &Program, policy: &Policy, plan: &Plan) -> Result<String> {
    if program.code.iter().any(|i| i.ty == Ty::Text) {
        return Err("native objects support only Bool and Int; use build for Text".into());
    }
    let mut ir = String::from(
        "define i32 @raspel_eval(ptr %inputs, i64 %n, ptr %outputs, i64 %words) {\nentry:\n",
    );
    let n = policy.inputs.len();
    let words = plan.slots.len() * 2;
    writeln!(
        ir,
        "  %arity = icmp eq i64 %n, {n}
  %capacity = icmp eq i64 %words, {words}
  %shape = and i1 %arity, %capacity
  %out_ok = icmp ne ptr %outputs, null
  %size_ok = and i1 %shape, %out_ok"
    )
    .unwrap();
    if n > 0 {
        ir.push_str("  %in_ok = icmp ne ptr %inputs, null\n  %ok = and i1 %size_ok, %in_ok\n  br i1 %ok, label %compute, label %bad\n");
    } else {
        ir.push_str("  br i1 %size_ok, label %compute, label %bad\n");
    }
    ir.push_str("compute:\n");
    let mut valid = "true".to_string();
    for (offset, &r) in policy.inputs.iter().enumerate() {
        let boolean = program.code[r].ty == Ty::Bool;
        // Even a dead Boolean must be checked for canonical encoding.
        if !boolean && !plan.live[r] {
            continue;
        }
        writeln!(
            ir,
            "  %p{r} = getelementptr i64, ptr %inputs, i64 {offset}
  %r{r} = load i64, ptr %p{r}, align 1"
        )
        .unwrap();
        if boolean {
            writeln!(
                ir,
                "  %bool{r} = icmp ule i64 %r{r}, 1
  %valid{r} = and i1 {valid}, %bool{r}"
            )
            .unwrap();
            valid = format!("%valid{r}");
        }
    }
    // Eliminate exact duplicates only within the already approved live
    // slice. Do not let a policy-only expression become an output root.
    let numbers = program.value_numbers(|id| plan.live[id]);
    let runs = thresholds::find(program, &numbers, &plan.slots);
    let schedule = schedule(program, policy, plan, &numbers, &runs);
    emit(&mut ir, program, &numbers, &schedule[0])?;
    for (i, &root) in policy.assumptions.iter().enumerate() {
        let r = numbers[root];
        writeln!(
            ir,
            "  %check{i} = icmp eq i64 %r{r}, 1
  %domain{i} = and i1 {valid}, %check{i}"
        )
        .unwrap();
        valid = format!("%domain{i}");
    }
    writeln!(
        ir,
        "  br i1 {valid}, label %publish, label %bad
bad:
  ret i32 2
publish:"
    )
    .unwrap();
    // Outside threshold loops, only adjacent slots with identical final
    // words can share a store pattern. Stop before the next loop even
    // if its first comparison is identical to the preceding slot.
    let key = |slot: &Slot| {
        (
            slot.tag.map(|r| numbers[r]),
            numbers[slot.value],
            slot.remask,
        )
    };
    let mut index = 0;
    let mut pending = runs.iter().peekable();
    while index < plan.slots.len() {
        emit(&mut ir, program, &numbers, &schedule[index + 1])?;
        if let Some(run) = pending.next_if(|run| run.start == index) {
            run.emit(&mut ir, program);
            index = run.end;
            continue;
        }
        let (tag, value, remask) = key(&plan.slots[index]);
        let mut end = index + 1;
        let limit = pending.peek().map_or(plan.slots.len(), |run| run.start);
        while end < limit && key(&plan.slots[end]) == (tag, value, remask) {
            end += 1;
        }
        debug_assert!(schedule[index + 2..end + 1].iter().all(Vec::is_empty));
        let (presence, payload) = match tag {
            None => ("1".into(), format!("%r{value}")),
            Some(tag) if !remask => (format!("%r{tag}"), format!("%r{value}")),
            Some(tag) => {
                // Re-mask even when a rewrite is only equal on enabled worlds.
                writeln!(
                    ir,
                    "  %present{index} = icmp eq i64 %r{tag}, 1
  %masked{index} = select i1 %present{index}, i64 %r{value}, i64 0"
                )
                .unwrap();
                (format!("%r{tag}"), format!("%masked{index}"))
            }
        };
        store_run(&mut ir, index, end, &presence, &payload);
        index = end;
    }
    ir.push_str("  ret i32 0\n}\n");
    thresholds::definitions(&mut ir, &runs);
    Ok(ir)
}

// Emit a counted loop for complete blocks of identical, already masked
// slots. Its trip count and every address depend only on the public layout.
// Return the first slot left over for straight-line stores.
fn store_blocks(ir: &mut String, start: usize, end: usize) -> usize {
    const BLOCK: usize = 16;
    const LOOP_AT: usize = 512;
    let len = end - start;
    if len < LOOP_AT {
        return start;
    }
    let tail = end - len % BLOCK;
    let first = 2 * start;
    let limit = 2 * tail;
    let stride = 2 * BLOCK;
    // Give each loop its own incoming block, even after another loop.
    writeln!(
        ir,
        "  br label %begin{start}
begin{start}:
  br label %fill{start}
fill{start}:
  %pos{start} = phi i64 [ {first}, %begin{start} ], [ %next{start}, %fill{start} ]
  %base{start} = getelementptr i64, ptr %outputs, i64 %pos{start}"
    )
    .unwrap();
    for offset in (0..stride).step_by(2) {
        writeln!(
            ir,
            "  %dst{start}_{offset} = getelementptr i64, ptr %base{start}, i64 {offset}
  store <2 x i64> %slot{start}, ptr %dst{start}_{offset}, align 1"
        )
        .unwrap();
    }
    writeln!(
        ir,
        "  %next{start} = add i64 %pos{start}, {stride}
  %done{start} = icmp eq i64 %next{start}, {limit}
  br i1 %done{start}, label %tail{start}, label %fill{start}
tail{start}:"
    )
    .unwrap();
    tail
}

// Both the store emitter and the threshold scanner use this cutoff.
const PACK_AT: usize = 48;

// Packing pays off for long runs on the measured ARM64 host. Keep the
// scalar ABI, exact output length and conservative alignment in both paths.
fn store_run(ir: &mut String, start: usize, end: usize, presence: &str, payload: &str) {
    if end - start >= PACK_AT {
        writeln!(
            ir,
            "  %tag{start} = insertelement <2 x i64> zeroinitializer, i64 {presence}, i32 0
  %slot{start} = insertelement <2 x i64> %tag{start}, i64 {payload}, i32 1"
        )
        .unwrap();
        let tail = store_blocks(ir, start, end);
        for pos in (2 * tail..2 * end).step_by(2) {
            writeln!(
                ir,
                "  %out{pos} = getelementptr i64, ptr %outputs, i64 {pos}
  store <2 x i64> %slot{start}, ptr %out{pos}, align 1"
            )
            .unwrap();
        }
    } else {
        for index in start..end {
            for (j, value) in [presence, payload].iter().enumerate() {
                let pos = index * 2 + j;
                writeln!(
                    ir,
                    "  %out{pos} = getelementptr i64, ptr %outputs, i64 {pos}
  store i64 {value}, ptr %out{pos}, align 1"
                )
                .unwrap();
            }
        }
    }
}

// Stage zero must complete before publishing anything. Later stages compute
// values just before the first slot that needs them. Reverse SSA order
// propagates the earliest deadline to every dependency in one pass.
fn schedule(
    program: &Program,
    policy: &Policy,
    plan: &Plan,
    numbers: &[usize],
    runs: &[thresholds::Run],
) -> Vec<Vec<usize>> {
    let mut first = vec![usize::MAX; program.code.len()];
    for &root in &policy.assumptions {
        first[numbers[root]] = 0;
    }
    // The loop needs its source and any presence guard. Reused comparisons and constants
    // are still scheduled wherever other consumers first need them.
    let mut pending = runs.iter().peekable();
    let mut i = 0;
    while i < plan.slots.len() {
        if let Some(run) = pending.next_if(|run| run.start == i) {
            for root in run.key.guard.into_iter().chain([run.key.source]) {
                first[root] = first[root].min(i + 1);
            }
            i = run.end;
        } else {
            let slot = plan.slots[i];
            for root in slot.tag.into_iter().chain([slot.value]) {
                let r = numbers[root];
                first[r] = first[r].min(i + 1);
            }
            i += 1;
        }
    }
    for (id, inst) in program.code.iter().enumerate().rev() {
        for &arg in &inst.args {
            let r = numbers[arg];
            first[r] = first[r].min(first[id]);
        }
    }
    let mut stages = vec![Vec::new(); plan.slots.len() + 1];
    for (id, stage) in first.into_iter().enumerate() {
        if stage != usize::MAX {
            debug_assert!(plan.live[id] && numbers[id] == id);
        } else {
            debug_assert!(!runs.is_empty() || !plan.live[id] || numbers[id] != id);
        }
        // Load all inputs before any stores, even for overlapping buffers.
        if stage != usize::MAX && !program.code[id].op.starts_with("input ") {
            stages[stage].push(id);
        }
    }
    stages
}

fn signed_predicate(op: &str) -> Option<&'static str> {
    match op {
        "<" => Some("slt"),
        ">" => Some("sgt"),
        "<=" => Some("sle"),
        ">=" => Some("sge"),
        _ => None,
    }
}

fn emit(ir: &mut String, program: &Program, numbers: &[usize], stage: &[usize]) -> Result<()> {
    for &r in stage {
        let inst = &program.code[r];
        if let Some(literal) = inst.op.strip_prefix("const ") {
            let value = match literal {
                "true" => 1,
                "false" => 0,
                _ => literal
                    .parse::<i64>()
                    .map_err(|_| "invalid native constant")?,
            };
            writeln!(ir, "  %r{r} = add i64 0, {value}").unwrap();
            continue;
        }
        let arg = |i: usize| numbers[inst.args[i]];
        let a = arg(0);
        match inst.op.as_str() {
            "!" => writeln!(ir, "  %r{r} = xor i64 %r{a}, 1").unwrap(),
            "&&" | "||" => {
                let op = if inst.op == "&&" { "and" } else { "or" };
                writeln!(ir, "  %r{r} = {op} i64 %r{a}, %r{}", arg(1)).unwrap();
            }
            "select" => writeln!(
                ir,
                "  %test{r} = icmp ne i64 %r{a}, 0
  %r{r} = select i1 %test{r}, i64 %r{}, i64 %r{}",
                arg(1),
                arg(2)
            )
            .unwrap(),
            op => {
                let pred = match op {
                    "==" => "eq",
                    "!=" => "ne",
                    _ => signed_predicate(op).ok_or("unsupported LLVM operation")?,
                };
                writeln!(
                    ir,
                    "  %cmp{r} = icmp {pred} i64 %r{a}, %r{}
  %r{r} = zext i1 %cmp{r} to i64",
                    arg(1)
                )
                .unwrap();
            }
        }
    }
    Ok(())
}
