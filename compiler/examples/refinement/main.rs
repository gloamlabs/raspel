//! Produce browser fixtures. Only the run mode and elapsed time change.
mod model;
use model::{kernel, policy, MATCH, SIGNAL, SILENT};
use raspel::api::{
    certify_temporal,
    TemporalStep::{AdvanceAdaptive, AdvanceCompressed, AdvanceSelective, Release},
};
use raspel_proof::{temporal_header, verify_temporal};
use std::{error::Error, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    let dir = std::env::args_os().nth(1).map(PathBuf::from);
    let p = policy("33/32");
    let k = kernel();
    let safe = [Release(SILENT), AdvanceAdaptive(3), Release(SIGNAL)];
    let plan = certify_temporal(&p, &k, &safe)?;
    if let Some(dir) = &dir {
        fs::create_dir(dir)?;
        fs::write(dir.join("policy.rpl"), &p)?;
        for ((name, source), bytes) in [("silent", SILENT), ("signal", SIGNAL)]
            .into_iter()
            .zip(&plan.modules)
        {
            fs::write(dir.join(format!("{name}.ras")), source)?;
            fs::write(dir.join(format!("{name}.wasm")), bytes)?;
        }
    }
    // Build negative fixtures from two independently valid frames. No
    // claimed depth or acceptance flag is trusted by the browser.
    let header = temporal_header(&k, &safe)?.len();
    let tag =
        header + 5 + u32::from_le_bytes(plan.proof[header + 1..header + 5].try_into()?) as usize;
    for (name, ticks, mode, allow) in [
        ("coarse-early", 2, 3, false),
        ("coarse", 3, 3, false),
        ("coarse-long", 1_000_000_000, 3, false),
        ("early", 2, 4, false),
        ("safe", 3, 4, true),
        ("long", 1_000_000_000, 4, true),
        ("selective-early", 2, 5, false),
        ("selective", 3, 5, true),
        ("selective-long", 1_000_000_000, 5, true),
    ] {
        let mut proof = plan.proof.clone();
        proof[4] = mode;
        proof[tag] = mode;
        let step = match mode {
            3 => AdvanceCompressed(ticks),
            4 => AdvanceAdaptive(ticks),
            _ => AdvanceSelective(ticks),
        };
        proof[tag + 1..tag + 9].copy_from_slice(&ticks.to_le_bytes());
        let steps = [Release(SILENT), step, Release(SIGNAL)];
        match verify_temporal(&p, &k, &steps, &plan.modules, &proof) {
            Ok(s) if allow => {
                println!(
                    "{name} | {ticks} ticks | ALLOW | {} refined | {} bytes | {} work units | {} reused",
                    s.refined_ticks(), proof.len(), s.last_admission_work(), s.reused_obligations()
                );
                if let Some(dir) = &dir {
                    fs::write(
                        dir.join(format!("{name}.json")),
                        format!(
                            r#"{{"units":{},"reused":{}}}"#,
                            s.last_admission_work(),
                            s.reused_obligations()
                        ),
                    )?;
                }
            }
            Err("lift limit exceeded") if !allow => println!("{name} | {ticks} ticks | BLOCK"),
            _ => return Err("unexpected refinement decision".into()),
        }
        if let Some(dir) = &dir {
            fs::write(dir.join(format!("{name}.rproof")), proof)?;
        }
    }
    let joint = [
        Release(SILENT),
        AdvanceAdaptive(1_000_000_000),
        Release(SIGNAL),
        Release(MATCH),
    ];
    let plan = certify_temporal(&p, &k, &joint)?;
    let state = verify_temporal(&p, &k, &joint, &plan.modules, &plan.proof)?;
    println!(
        "joint | {} ticks | ALLOW | {} refined",
        state.epoch(),
        state.refined_ticks()
    );
    Ok(())
}
