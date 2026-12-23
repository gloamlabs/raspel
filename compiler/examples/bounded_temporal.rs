//! Check independent bit refresh without expanding a billion silent updates.
use raspel::api::{
    certify_temporal,
    TemporalStep::{Advance, AdvanceBy, Release},
    TransitionRow, WeightedShift,
};
use raspel_proof::verify_temporal;
use std::{error::Error, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    let policy = "input b: Bool; measure uniform; observer shop budget 1; allow shop b; max_lift shop 2 of b;";
    let source = "reveal false to shop;";
    let kernel = [0, 1].map(|x| TransitionRow {
        from: vec![(x, x)],
        branches: [0, 1]
            .map(|y| WeightedShift {
                by: vec![y - x],
                weight: 1,
            })
            .into(),
    });
    let steps = [Release(source), AdvanceBy(1_000_000_000)];
    let plan = certify_temporal(policy, &kernel, &steps)?;
    let state = verify_temporal(policy, &kernel, &steps, &plan.modules, &plan.proof)?;
    println!(
        "RSPT v2 | {} proof bytes | {} ticks | {} obligations | {} rows",
        plan.proof.len(),
        state.epoch(),
        state.obligations(),
        state.regions()
    );
    if let Some(dir) = std::env::args_os().nth(1).map(PathBuf::from) {
        fs::create_dir(&dir)?;
        rotations(&dir)?;
        fs::write(dir.join("policy.rpl"), policy)?;
        fs::write(dir.join("silent.ras"), source)?;
        fs::write(dir.join("silent.wasm"), &plan.modules[0])?;
        fs::write(dir.join("run.rproof"), plan.proof)?;
        let mut expanded = [Advance; 66];
        expanded[0] = Release(source);
        fs::write(
            dir.join("steps.rproof"),
            certify_temporal(policy, &kernel, &expanded)?.proof,
        )?;
    }
    Ok(())
}

// Build both safe and deliberately unsafe proposals for the browser.
// Each contains two genuine proofs. Only the elapsed time changes.
fn rotations(dir: &std::path::Path) -> Result<(), Box<dyn Error>> {
    let policy = include_str!("../../examples/lift/temporal/wallet.rpl");
    let source = include_str!("../../examples/transitions/at-least-2.ras");
    let kernel = [(0, 4, 1), (5, 5, -5)].map(|(a, b, by)| TransitionRow {
        from: vec![(a, b)],
        branches: vec![WeightedShift {
            by: vec![by],
            weight: 3,
        }],
    });
    let cert = raspel::api::certify_lift(policy, source)?;
    fs::write(dir.join("threshold.wasm"), &cert.wasm)?;
    let modules = [cert.wasm.clone(), cert.wasm];
    let mut frame = vec![1];
    frame.extend((cert.proof.len() as u32).to_le_bytes());
    frame.extend(cert.proof);
    for offset in 0..6 {
        let ticks = 6_000_000_000 + offset;
        let steps = [Release(source), AdvanceBy(ticks), Release(source)];
        let mut proposal = raspel_proof::temporal_header(&kernel, &steps)?;
        proposal.extend(&frame);
        proposal.push(2);
        proposal.extend(ticks.to_le_bytes());
        proposal.extend(&frame);
        let result = verify_temporal(policy, &kernel, &steps, &modules, &proposal);
        let expected = matches!(offset, 1 | 5).then_some("lift limit exceeded");
        if result.err() != expected {
            return Err("unexpected rotation result".into());
        }
        fs::write(dir.join(format!("rotation-{offset}.rproof")), proposal)?;
    }
    Ok(())
}
