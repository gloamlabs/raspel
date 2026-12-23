//! Independently verify two measured programs, discarding the first
//! program, certificate and module before loading the second.
use raspel_proof::{Summary, MAX_ARTIFACT, MAX_SOURCE};
use std::{error::Error, fs::File, io::Read, path::Path};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn read(dir: &Path, name: &str, cap: usize) -> Result<Vec<u8>> {
    let mut buf = vec![];
    File::open(dir.join(name))?
        .take(cap as u64 + 1)
        .read_to_end(&mut buf)?;
    Ok(buf)
}

fn load(trusted: &Path, root: &Path, name: &str) -> Result<Summary> {
    let dir = &root.join(name);
    let policy = String::from_utf8(read(trusted, "balance.rpl", MAX_SOURCE)?)?;
    let program = String::from_utf8(read(trusted, &format!("{name}.ras"), MAX_SOURCE)?)?;
    let result = Summary::verify_lift(
        &policy,
        &program,
        &read(dir, "program.wasm", MAX_ARTIFACT)?,
        &read(dir, "program.rproof", MAX_ARTIFACT)?,
    )?;
    println!(
        "Verified {} with {} regions",
        dir.display(),
        result.regions()
    );
    Ok(result)
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [trusted, root] = args.as_slice() else {
        return Err("usage: quotes TRUSTED_SOURCES BUNDLES".into());
    };
    let (trusted, root) = (Path::new(trusted), Path::new(root));
    let id = "wallet";
    let frame = {
        let first = load(trusted, root, "quote-49")?;
        let frame = first.snapshot(id)?;
        let mut current = frame.clone();
        for _ in 0..1000 {
            current = first.after_trusted_snapshot(id, &current)?.snapshot(id)?;
        }
        if frame != current {
            return Err("duplicate charge".into());
        }
        println!(
            "1,000 repeated admissions left the {}-byte checkpoint unchanged",
            frame.len()
        );
        frame
    };
    let next = load(trusted, root, "quote-50")?;
    match next.after_trusted_snapshot(id, &frame) {
        Err("lift limit exceeded") => {
            println!("Blocked the second quote because the joint lift exceeds 3")
        }
        Err(reason) => return Err(reason.into()),
        Ok(_) => return Err("unexpected admission".into()),
    }
    Ok(())
}
