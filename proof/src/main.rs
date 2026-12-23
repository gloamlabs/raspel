use raspel_proof::{verify, MAX_ARTIFACT, MAX_SOURCE};
use std::{io::Read, process::ExitCode};
fn read(path: &str, max: usize) -> Result<Vec<u8>, &'static str> {
    let mut bytes = vec![];
    std::fs::File::open(path)
        .map_err(|_| "open failure")?
        .take((max + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "read failure")?;
    if bytes.len() > max {
        return Err("size limit");
    }
    Ok(bytes)
}
const USAGE: &str = concat!(
    "usage: raspel-proof POLICY PROGRAM MODULE.wasm FILE.rproof",
    " | --analysis POLICY PROGRAM FILE.rproof"
);

fn run() -> Result<&'static str, &'static str> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let text = |path| String::from_utf8(read(path, MAX_SOURCE)?).map_err(|_| "bad UTF-8");
    match args.as_slice() {
        [flag, rules, src, proof] if flag == "--analysis" => {
            let proof = read(proof, MAX_ARTIFACT)?;
            raspel_proof::verify_analysis(&text(rules)?, &text(src)?, &proof)?;
            Ok("RSPA v1 | analysis only")
        }
        [rules, src, wasm, proof] => {
            let proof = read(proof, MAX_ARTIFACT)?;
            verify(
                &text(rules)?,
                &text(src)?,
                &read(wasm, MAX_ARTIFACT)?,
                &proof,
            )?;
            Ok(if proof.starts_with(raspel_proof::LIFT_MAGIC) {
                "RSPP v2 | exact Wasm, complete trace and lift"
            } else {
                "RSPP v1 | exact Wasm and complete trace"
            })
        }
        _ => Err(USAGE),
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(profile) => {
            println!("VERIFIED | {profile}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("REJECTED | {e}");
            ExitCode::FAILURE
        }
    }
}
