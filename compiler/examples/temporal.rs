//! Produce a safe two-epoch plan and a separate proposed follow-up.
use raspel::api::{
    certify_lift, certify_temporal,
    TemporalStep::{Advance, Release},
    TransitionRow, WeightedShift,
};
use std::{error::Error, fs, path::PathBuf};
fn main() -> Result<(), Box<dyn Error>> {
    let out = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("expected a new output directory")?,
    );
    let policy = include_str!("../../examples/lift/temporal/wallet.rpl");
    let two = include_str!("../../examples/transitions/at-least-2.ras");
    let four = include_str!("../../examples/lift/temporal/at-least-4.ras");
    let three = include_str!("../../examples/transitions/at-least-3.ras");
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
    let plan = certify_temporal(policy, &kernel, &[Release(two), Advance, Release(four)])?;
    let followup = certify_lift(policy, three)?;
    // Negative fixture for the browser walkthrough. Both embedded proofs
    // pass in isolation. No verdict or trusted mass travels in the bundle.
    let mut rejected =
        raspel_proof::temporal_header(&kernel, &[Release(two), Advance, Release(three)])?;
    let first = certify_lift(policy, two)?;
    for (i, cert) in [&first, &followup].iter().enumerate() {
        if i == 1 {
            rejected.push(0);
        }
        rejected.push(1);
        rejected.extend((cert.proof.len() as u32).to_le_bytes());
        rejected.extend(&cert.proof);
    }
    fs::create_dir(&out)?;
    fs::write(out.join("rejected.rproof"), rejected)?;
    fs::write(out.join("four.rproof"), certify_lift(policy, four)?.proof)?;
    fs::write(out.join("wallet.rproof"), &plan.proof)?;
    for (name, module) in ["two.wasm", "four.wasm"].iter().zip(&plan.modules) {
        fs::write(out.join(name), module)?;
    }
    fs::write(out.join("three.wasm"), followup.wasm)?;
    fs::write(out.join("three.rproof"), followup.proof)?;
    println!(
        "RSPT v1 | {} bytes | {} modules",
        plan.proof.len(),
        plan.modules.len()
    );
    Ok(())
}
