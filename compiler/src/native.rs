//! Native lowering after symbolic checks. No host calls are available to the DSL.
mod evm;
mod llvm;
mod plan;
mod sbpf;
pub(crate) mod state;
use super::{policy::Policy, Inst, Program, Result, Ty};
use plan::Plan;
use std::{
    fmt::Write as _,
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    time::Instant,
};

fn expr(i: &Inst) -> String {
    if let Some(s) = i.op.strip_prefix("const ") {
        return if i.ty == Ty::Int {
            format!("{s}i64")
        } else {
            s.to_string()
        };
    }
    let arg = |j: usize| format!("r{}", i.args[j]);
    match i.op.as_str() {
        "select" => format!("if {} {{ {} }} else {{ {} }}", arg(0), arg(1), arg(2)),
        "!" => format!("!{}", arg(0)),
        "/" => format!("{}.div_euclid({})", arg(0), arg(1)),
        "min" | "max" => format!("{}.{}({})", arg(0), i.op, arg(1)),
        op => format!("{} {op} {}", arg(0), arg(1)),
    }
}

fn generate(program: &Program, policy: &Policy, plan: &Plan) -> String {
    let mut code = String::from(
        r#"#![allow(unused_variables)]
fn fail()->!{eprintln!("Input outside the model"); std::process::exit(2)}
fn main(){
    let input = std::io::read_to_string(std::io::stdin()).unwrap_or_else(|_|fail());
    let fields: Vec<&str>=input.lines().collect();
"#,
    );
    writeln!(
        code,
        "if fields.len() != {} {{ fail() }}",
        policy.inputs.len()
    )
    .unwrap();
    for (idx, &r) in policy.inputs.iter().enumerate() {
        let suffix = match program.code[r].ty {
            Ty::Bool => ".parse::<bool>().unwrap_or_else(|_|fail())",
            Ty::Int => ".parse::<i64>().unwrap_or_else(|_|fail())",
            Ty::Text => "",
        };
        writeln!(code, "let r{r}=fields[{idx}]{suffix};").unwrap();
    }
    for (id, i) in program.code.iter().enumerate() {
        if plan.live[id] && !i.op.starts_with("input ") {
            writeln!(code, "let r{id}={};", expr(i)).unwrap();
        }
    }
    for r in &policy.assumptions {
        writeln!(code, "if !r{r} {{ fail() }}").unwrap();
    }
    for (e, slot) in program.releases.iter().zip(&plan.slots) {
        if let Some(tag) = slot.tag {
            writeln!(code, "if r{tag} {{").unwrap();
        }
        writeln!(
            code,
            r#"println!("{}\t{{:?}}",r{});"#,
            e.receiver, slot.value
        )
        .unwrap();
        if slot.tag.is_some() {
            code.push('}');
        }
    }
    code.push('}');
    code
}

#[derive(Clone, Copy)]
pub enum Target {
    Executable,
    Object,
    Llvm,
    Sbpf,
    Evm,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Optimization {
    Plain,
    Rewrite,
    SpecializeKnown,
}

// A transaction reveals the payload even if the program immediately fails.
// Validate the original ABI before planning, including every dead input.
// Allowing a predicate about x never makes x itself public.
pub fn check_public_predicate(program: &Program, policy: &Policy) -> Result<()> {
    let [scope] = policy.scopes.as_slice() else {
        return Err("chain targets require a single public observer named chain".into());
    };
    if scope.name != "chain" || !scope.individual() || policy.requires_grants() {
        return Err("chain targets require a single public observer named chain".into());
    }
    for &id in &policy.inputs {
        if !scope.known.contains(&id) {
            return Err(format!(
                "public transaction would expose '{}', missing direct knows chain declaration",
                program.code[id].op
            ));
        }
        if program.code[id].ty == Ty::Text {
            return Err("public transaction inputs must be Bool or Int".into());
        }
    }
    if let Some(inst) = program.code.iter().find(|i| crate::is_arithmetic(&i.op)) {
        return Err(format!(
            "line {}: chain targets do not support arithmetic yet; build it for native or Wasm",
            inst.at
        ));
    }
    if !matches!(program.releases.as_slice(), [r] if r.receiver=="chain" &&
        r.enabled.is_none() && !r.emit && !r.request && r.via.is_none() && program.code[r.reg].ty==Ty::Bool)
    {
        return Err("chain targets require one unconditional Bool reveal to chain".into());
    }
    Ok(())
}

pub fn build(
    program: &mut Program,
    policy: &Policy,
    output: &str,
    target: Target,
    optimize: Optimization,
) -> Result<()> {
    let path = Path::new(output);
    if path.exists() {
        return Err(format!("output already exists: {output}"));
    }
    let start = Instant::now();
    let plan = Plan::make(
        program,
        policy,
        optimize,
        matches!(target, Target::Sbpf | Target::Evm),
    )?;
    let planning = start.elapsed();
    let code = match target {
        Target::Executable => generate(program, policy, &plan).into_bytes(),
        Target::Sbpf => sbpf::generate(program, policy, &plan, optimize == Optimization::Rewrite)?,
        Target::Evm => evm::generate(program, policy, &plan)?,
        Target::Object | Target::Llvm => llvm::generate(program, policy, &plan)?.into_bytes(),
    };
    let dir = path.with_file_name(format!(".raspel-build-{}", std::process::id()));
    fs::create_dir(&dir).map_err(|e| e.to_string())?;
    let temp = dir.join("program");
    let result = (|| -> Result<()> {
        let mut cmd = match target {
            Target::Llvm | Target::Sbpf | Target::Evm => {
                fs::write(&temp, &code).map_err(|e| e.to_string())?;
                return fs::hard_link(&temp, path).map_err(|e| e.to_string());
            }
            Target::Executable => {
                let mut c = Command::new("rustc");
                c.args([
                    "--edition=2021",
                    "-C",
                    "opt-level=3",
                    "--crate-name",
                    "raspel_output",
                    "-",
                    "-o",
                ]);
                c
            }
            Target::Object => {
                let mut c = Command::new("clang");
                c.args(["-x", "ir", "-O3", "-Wno-override-module", "-c", "-", "-o"]);
                c
            }
        };
        let mut child = cmd
            .arg(&temp)
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start {:?}: {e}", cmd.get_program()))?;
        let written = child.stdin.take().unwrap().write_all(&code);
        let status = child.wait().map_err(|e| e.to_string())?;
        written.map_err(|e| e.to_string())?;
        if !status.success() {
            return Err("native compilation failed".into());
        }
        fs::hard_link(&temp, path).map_err(|e| e.to_string())
    })();
    let _ = fs::remove_file(&temp);
    let _ = fs::remove_dir(&dir);
    result?;
    match target {
        Target::Sbpf => println!(
            "SBPF | v3 elf_bytes={} public_words={} accounts=0",
            code.len(),
            policy.inputs.len()
        ),
        Target::Evm => println!(
            "EVM | runtime_bytes={} public_words={} selector=none",
            code.len(),
            policy.inputs.len()
        ),
        _ => {}
    }
    println!("NATIVE | inputs={} slots={} live_before={} live_after={} queries={} rewrites={} plan_us={} codegen_us={}",
        policy.inputs.len(), plan.slots.len(), plan.before, plan.live_count(), plan.queries,
        plan.rewrites, planning.as_micros(), start.elapsed().saturating_sub(planning).as_micros());
    Ok(())
}
