//! Standalone recipient. Obtain the expected sources from a trusted checkout.
use raspel_proof::{
    verify, verify_temporal,
    TemporalStep::{Advance, Release},
    TransitionRow, WeightedShift, MAX_ARTIFACT, MAX_PLAN, MAX_SOURCE,
};
use std::{error::Error, fs::File, io::Read, path::Path};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
fn read(root: &Path, name: &str, cap: usize) -> Result<Vec<u8>> {
    let mut bytes = vec![];
    File::open(root.join(name))?
        .take(cap as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > cap {
        return Err("size limit".into());
    }
    Ok(bytes)
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [trusted, bundle] = args.as_slice() else {
        return Err("usage: temporal TRUSTED_EXAMPLES BUNDLE".into());
    };
    let source = |name| -> Result<String> {
        Ok(String::from_utf8(read(
            Path::new(trusted),
            name,
            MAX_SOURCE,
        )?)?)
    };
    let artifact = |name| read(Path::new(bundle), name, MAX_ARTIFACT);
    let policy = source("lift/temporal/wallet.rpl")?;
    let two = source("transitions/at-least-2.ras")?;
    let three = source("transitions/at-least-3.ras")?;
    let four = source("lift/temporal/at-least-4.ras")?;
    // Pin the expected kernel locally. The producer cannot change the odds.
    let kernel = [
        TransitionRow {
            from: vec![(0, 4)],
            branches: vec![
                WeightedShift {
                    by: vec![0],
                    weight: 1,
                },
                WeightedShift {
                    by: vec![1],
                    weight: 1,
                },
            ],
        },
        TransitionRow {
            from: vec![(5, 5)],
            branches: vec![WeightedShift {
                by: vec![0],
                weight: 2,
            }],
        },
    ];
    let schedule = [Release(&two), Advance, Release(&four)];
    let modules = [artifact("two.wasm")?, artifact("four.wasm")?];
    let plan = read(Path::new(bundle), "wallet.rproof", MAX_PLAN)?;
    let mut session = verify_temporal(&policy, &kernel, &schedule, &modules, &plan)?;
    println!(
        "VERIFIED | threshold 2, private top-up, threshold 4 | epoch {} revision {}",
        session.epoch(),
        session.revision()
    );
    let wasm = artifact("three.wasm")?;
    let proof = artifact("three.rproof")?;
    verify(&policy, &three, &wasm, &proof)?;
    println!("VERIFIED | threshold 3 in isolation");
    match session.admit(2, &three, &wasm, &proof) {
        Err("lift limit exceeded") => println!(
            "DENIED | threshold 3 with history | revision {}",
            session.revision()
        ),
        Err(e) => return Err(e.into()),
        Ok(()) => return Err("unexpected admission".into()),
    }
    Ok(())
}
