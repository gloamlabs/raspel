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
fn run() -> Result<(), &'static str> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [rules, src, wasm, proof] = args.as_slice() else {
        return Err("usage: raspel-proof POLICY PROGRAM MODULE.wasm FILE.rproof");
    };
    let text = |path| String::from_utf8(read(path, MAX_SOURCE)?).map_err(|_| "bad UTF-8");
    verify(
        &text(rules)?,
        &text(src)?,
        &read(wasm, MAX_ARTIFACT)?,
        &read(proof, MAX_ARTIFACT)?,
    )
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => {
            println!("VERIFIED | RSPP v1 | exact Wasm and complete trace");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("REJECTED | {e}");
            ExitCode::FAILURE
        }
    }
}
