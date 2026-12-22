//! An offline verifier-side composition demo. Only synthetic fixture files
//! are read. There is no dependency on the compiler or a private balance.
use raspel_proof::{Summary, MAX_ARTIFACT};
use std::{fs, io::Read, path::Path};

fn read(dir: &Path, name: &str) -> std::io::Result<Vec<u8>> {
    let mut bytes = vec![];
    fs::File::open(dir.join(name))?
        .take(MAX_ARTIFACT as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [sources, first_dir, second_dir] = args.as_slice() else {
        return Err("usage: fees TRUSTED_SOURCES FIRST_BUNDLE SECOND_BUNDLE".into());
    };
    let policy = fs::read_to_string(Path::new(sources).join("fees.rpl"))?;
    let load = |name: &str, dir: &str| -> Result<Summary, Box<dyn std::error::Error>> {
        let path = Path::new(dir);
        let source = fs::read_to_string(Path::new(sources).join(name))?;
        let summary = Summary::verify(
            &policy,
            &source,
            &read(path, "program.wasm")?,
            &read(path, "program.rproof")?,
        )?;
        println!("VERIFIED {name} | {} legal regions", summary.regions());
        Ok(summary)
    };
    let first = load("first.ras", first_dir)?;
    let id = "wallet";
    let frame = first.snapshot(id)?;
    let mut repeated = first.compose(&first)?;
    for _ in 1..1000 {
        repeated = repeated.compose(&first)?;
    }
    if repeated.snapshot(id)? != frame {
        return Err("duplicate charge".into());
    }
    println!("1,000 repeats | unchanged {}-byte checkpoint", frame.len());
    drop(first);
    drop(repeated);
    let second = load("second.ras", second_dir)?;
    match second.after_trusted_snapshot(id, &frame) {
        Err("support violation") => println!("DENIED joint release | support violation"),
        Err(e) => return Err(e.into()),
        Ok(_) => return Err("unexpected joint approval".into()),
    }
    Ok(())
}
