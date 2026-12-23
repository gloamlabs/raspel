//! Independent replay of Raspel proof-carrying Wasm. No compiler, solver,
//! optimizer, host callbacks or private input values enter this checker.
#![forbid(unsafe_code)]
mod compose;
pub use compose::{Summary, TemporalSession, TransitionRow, WeightedShift, MAX_SNAPSHOT};
mod cover;
mod plan;
pub use plan::{temporal_header, verify_temporal, TemporalStep, MAX_PLAN, MAX_RECORDS};
mod probability;
mod source;
mod wasm;

type Result<T> = std::result::Result<T, &'static str>;
pub const MAX_SOURCE: usize = 32768;
pub const MAX_ARTIFACT: usize = 131072;
pub const LIFT_MAGIC: &[u8] = b"RSPP\x02";
pub const ANALYSIS_MAGIC: &[u8] = b"RSPA\x01";
pub const MAGIC: &[u8] = b"RSPP\x01";

#[derive(Clone, Copy, PartialEq)]
enum Ty {
    Int,
    Bool,
}
#[derive(Clone, Copy)]
enum Op {
    Input,
    Literal(i64),
    Not(usize),
    Binary(&'static str, usize, usize),
    Select(usize, usize, usize),
}

#[derive(Default)]
struct Scope {
    members: Vec<usize>,
    known: Vec<usize>,
    allow: Vec<usize>,
    trace: Vec<usize>,
    bits: Option<u32>,
    // None requires full preservation.
    targets: Vec<(usize, Option<u32>)>,
}

#[derive(Default)]
struct Graph {
    code: Vec<(Ty, Op)>,
    inputs: usize,
    assumptions: Vec<usize>,
    scopes: Vec<Scope>,
    slots: Vec<(Option<usize>, usize)>,
}
impl Graph {
    fn validation(&self) -> Vec<bool> {
        let mut live = vec![false; self.code.len()];
        for &i in &self.assumptions {
            live[i] = true;
        }
        for (i, &(_, op)) in self.code.iter().enumerate().rev() {
            if !live[i] {
                continue;
            }
            match op {
                Op::Not(a) => live[a] = true,
                Op::Binary(_, a, b) => {
                    live[a] = true;
                    live[b] = true;
                }
                Op::Select(g, a, b) => {
                    live[g] = true;
                    live[a] = true;
                    live[b] = true;
                }
                _ => {}
            }
        }
        live
    }
}

/// Verify these exact bytes under the caller's expected policy and complete
/// program. The host must only execute the same verified bytes, deliver slots
/// to their declared recipients, and account for prior disclosures.
pub fn verify(policy: &str, program: &str, module: &[u8], proof: &[u8]) -> Result<()> {
    if proof.starts_with(LIFT_MAGIC) {
        return probability::verify(policy, program, Some(module), proof);
    }
    inspect(policy, program, module, proof, |_, _| Ok(()))
}

/// Check an analysis of unbounded natural inputs. This never authorizes Wasm.
pub fn verify_analysis(policy: &str, program: &str, proof: &[u8]) -> Result<()> {
    probability::verify(policy, program, None, proof)
}

fn frame<'a>(
    magic: &[u8],
    policy: &str,
    program: &str,
    module: &[u8],
    proof: &'a [u8],
) -> Result<&'a [u8]> {
    if policy.len() > MAX_SOURCE
        || program.len() > MAX_SOURCE
        || module.len() > MAX_ARTIFACT
        || proof.len() > MAX_ARTIFACT
    {
        return Err("artifact limit");
    }
    let mut tree = proof.strip_prefix(magic).ok_or("proof version")?;
    for text in [policy, program] {
        tree = tree
            .strip_prefix(&(text.len() as u32).to_le_bytes()[..])
            .and_then(|t| t.strip_prefix(text.as_bytes()))
            .ok_or("source mismatch")?;
    }
    Ok(tree)
}

fn inspect(
    policy: &str,
    program: &str,
    module: &[u8],
    proof: &[u8],
    leaf: impl FnMut(&Graph, &[cover::Span]) -> Result<()>,
) -> Result<()> {
    // Deterministic replay accepts only v1. Measured replay has a separate entry point.
    let tree = frame(MAGIC, policy, program, module, proof)?;
    let graph = source::parse(policy, program)?;
    let validation = graph.validation();
    if module != wasm::expected(&graph, &validation) {
        return Err("Wasm mismatch");
    }
    cover::check(&graph, &validation, tree, None, leaf)
}

#[cfg(test)]
mod tests;
