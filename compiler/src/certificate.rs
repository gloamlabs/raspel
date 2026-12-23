//! Untrusted producer for the canonical execution and analysis profiles. The
//! verifier lives in a separate crate with its own parser.
use crate::{
    parser_mode,
    policy::{self, Policy},
    symbolic, Program, Result, Ty, USAGE,
};
use std::{fs, io::Write, path::Path};
use wasm_encoder::{
    BlockType, CodeSection, ExportKind, ExportSection, Function, FunctionSection, Instruction as I,
    Module, TypeSection, ValType::I64,
};

/// A complete joint program and its replayable proof. The receiver must
/// check both fields against its own policy and expected source.
pub struct Certificate {
    pub wasm: Vec<u8>,
    pub proof: Vec<u8>,
}

fn frame(magic: &[u8], rules: &str, source: &str) -> Result<Vec<u8>> {
    let mut proof = magic.to_vec();
    for text in [rules, source] {
        if text.len() > raspel_proof::MAX_SOURCE {
            return Err("source limit".into());
        }
        proof.extend((text.len() as u32).to_le_bytes());
        proof.extend(text.as_bytes());
    }
    Ok(proof)
}

/// Certify a complete trace under a uniform or positive density measure.
/// The independent checker replays the entire certificate before return.
pub fn certify_lift(rules: &str, source: &str) -> Result<Certificate> {
    let mut proof = frame(raspel_proof::LIFT_MAGIC, rules, source)?;
    let wasm = symbolic::local::lift::generate(rules, source, &mut proof, false)?;
    raspel_proof::verify(rules, source, &wasm, &proof)?;
    Ok(Certificate { wasm, proof })
}

/// Certify an infinite count analysis. No executable bytes are produced.
pub fn certify_analysis(rules: &str, source: &str) -> Result<Vec<u8>> {
    let mut proof = frame(raspel_proof::ANALYSIS_MAGIC, rules, source)?;
    symbolic::local::lift::generate(rules, source, &mut proof, true)?;
    raspel_proof::verify_analysis(rules, source, &proof)?;
    Ok(proof)
}

/// Certify a complete fixed-input trace. No actual secrets are arguments.
/// Returns no artifact if the independent checker cannot verify the result.
pub fn certify(rules: &str, source: &str) -> Result<Certificate> {
    let mut proof = frame(raspel_proof::MAGIC, rules, source)?;
    let (mut program, mut policy) = policy::parse_mode(rules, true)?;
    policy.link(&mut program, parser_mode(source, true)?.program()?)?;
    let wasm = symbolic::local::generate(&program, &policy, &mut proof)?;
    raspel_proof::verify(rules, source, &wasm, &proof)?;
    Ok(Certificate { wasm, proof })
}

pub(crate) fn driver(args: &[String]) -> Result<bool> {
    let (mode, args) = match args {
        [mode, rest @ ..] if matches!(mode.as_str(), "--lift" | "--analysis") => {
            (mode.as_str(), rest)
        }
        _ => ("", args),
    };
    let [policy, src, flag, output] = args else {
        return Err(USAGE.into());
    };
    if flag != "-o" {
        return Err(USAGE.into());
    }
    let (rules, source) = (crate::read(policy)?, crate::read(src)?);
    let (profile, wasm, proof) = if mode == "--analysis" {
        ("RSPA v1", None, certify_analysis(&rules, &source)?)
    } else {
        let (profile, result) = if mode == "--lift" {
            ("RSPP v2", certify_lift(&rules, &source)?)
        } else {
            ("RSPP v1", certify(&rules, &source)?)
        };
        (profile, Some(result.wasm), result.proof)
    };
    let dir = Path::new(output);
    fs::create_dir(dir).map_err(|e| format!("expected a new output directory: {e}"))?;
    let write = |name: &str, bytes: &[u8]| {
        let mut file = fs::File::create_new(dir.join(name)).map_err(|e| e.to_string())?;
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(|e| e.to_string())
    };
    if let Some(bytes) = &wasm {
        write("program.wasm", bytes)?;
    }
    write("program.rproof", &proof)?;
    println!(
        "CERTIFIED | {profile} | Wasm={} bytes | proof={} bytes",
        wasm.as_ref().map_or(0, Vec::len),
        proof.len()
    );
    Ok(true)
}

// One parameter or local per register. This backend deliberately does no
// reordering or optimization beyond scheduling validation ahead of the body.
pub(crate) fn emit(graph: &Program, policy: &Policy, validation: &[bool]) -> Result<Vec<u8>> {
    let inputs = policy.inputs.len();
    let results = 1 + 2 * graph.releases.len();
    let mut types = TypeSection::new();
    types.ty().function(vec![I64; inputs], vec![I64; results]);
    let mut functions = FunctionSection::new();
    functions.function(0);
    let mut exports = ExportSection::new();
    exports.export("evaluate", ExportKind::Func, 0);
    let mut f = Function::new([((graph.code.len() - inputs) as u32, I64)]);
    let get = |id: usize| I::LocalGet(id as u32);
    let reject_invalid = |f: &mut Function| {
        f.instruction(&I::I32Eqz)
            .instruction(&I::If(BlockType::Empty));
        for _ in 0..results {
            f.instruction(&I::I64Const(0));
        }
        f.instruction(&I::Return).instruction(&I::End);
    };
    // Only canonical Boolean words may reach the validation expressions.
    if policy.inputs.iter().any(|&i| graph.code[i].ty == Ty::Bool) {
        f.instruction(&I::I32Const(1));
        for &id in &policy.inputs {
            if graph.code[id].ty == Ty::Bool {
                f.instruction(&get(id))
                    .instruction(&I::I64Const(1))
                    .instruction(&I::I64LeU)
                    .instruction(&I::I32And);
            }
        }
        reject_invalid(&mut f);
    }
    for phase in [true, false] {
        for (id, v) in graph.code.iter().enumerate().skip(inputs) {
            if validation[id] != phase {
                continue;
            }
            match (v.op.as_str(), v.args.as_slice()) {
                (op, []) => {
                    let text = op.strip_prefix("const ").ok_or("literal")?;
                    let n = match v.ty {
                        Ty::Int => text.parse().map_err(|_| "integer")?,
                        Ty::Bool => i64::from(text == "true"),
                        Ty::Text => return Err("unsupported type".into()),
                    };
                    f.instruction(&I::I64Const(n));
                }
                ("!", &[a]) => {
                    f.instruction(&get(a))
                        .instruction(&I::I64Eqz)
                        .instruction(&I::I64ExtendI32U);
                }
                ("select", &[g, a, b]) => {
                    f.instruction(&get(a))
                        .instruction(&get(b))
                        .instruction(&get(g))
                        .instruction(&I::I32WrapI64)
                        .instruction(&I::Select);
                }
                (op, &[a, b]) => {
                    f.instruction(&get(a)).instruction(&get(b));
                    let inst = match op {
                        "+" => I::I64Add,
                        "-" => I::I64Sub,
                        "*" => I::I64Mul,
                        "/" => I::I64DivS,
                        "&&" => I::I64And,
                        "||" => I::I64Or,
                        "==" => I::I64Eq,
                        "!=" => I::I64Ne,
                        "<" => I::I64LtS,
                        "<=" => I::I64LeS,
                        ">" => I::I64GtS,
                        ">=" => I::I64GeS,
                        _ => return Err("unsupported operator".into()),
                    };
                    f.instruction(&inst);
                    if op == "/" {
                        f.instruction(&get(a))
                            .instruction(&get(b))
                            .instruction(&I::I64RemS)
                            .instruction(&I::I64Const(0))
                            .instruction(&I::I64LtS)
                            .instruction(&I::I64ExtendI32U)
                            .instruction(&I::I64Sub);
                    } else if v.ty == Ty::Bool && !matches!(op, "&&" | "||") {
                        f.instruction(&I::I64ExtendI32U);
                    }
                }
                _ => return Err("unsupported instruction".into()),
            }
            f.instruction(&I::LocalSet(id as u32));
        }
        if phase {
            f.instruction(&I::I32Const(1));
            for &a in &policy.assumptions {
                f.instruction(&get(a))
                    .instruction(&I::I32WrapI64)
                    .instruction(&I::I32And);
            }
            reject_invalid(&mut f);
        }
    }
    f.instruction(&I::I64Const(1));
    for slot in &graph.releases {
        f.instruction(&slot.enabled.map(get).unwrap_or(I::I64Const(1)))
            .instruction(&get(slot.reg));
    }
    f.instruction(&I::End);
    let mut code = CodeSection::new();
    code.function(&f);
    let mut m = Module::new();
    m.section(&types)
        .section(&functions)
        .section(&exports)
        .section(&code);
    Ok(m.finish())
}
