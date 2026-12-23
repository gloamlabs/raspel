//! Compare v4 and v5 on identical inputs. Report final admission and
//! end-to-end verification separately. The clock is never used by the proof.
#[path = "refinement/model.rs"]
mod model;
use model::{kernel, policy, MATCH, SIGNAL, SILENT};
use raspel::api::{certify_lift, certify_temporal, TemporalStep::*};
use raspel_proof::{verify_temporal, TemporalSession};
use std::{error::Error, time::Instant};

const PAIRS: usize = 40;

#[derive(Default)]
struct Samples {
    admission: Vec<u128>,
    complete: Vec<u128>,
    work: usize,
    reused: usize,
}

fn median(v: &mut [u128]) -> f64 {
    v.sort_unstable();
    (v[PAIRS / 2 - 1] + v[PAIRS / 2]) as f64 / 2000.
}

fn main() -> Result<(), Box<dyn Error>> {
    let p = policy("33/32");
    let k = kernel();
    let init = certify_lift(&p, SILENT)?;
    let ask = certify_lift(&p, SIGNAL)?;
    let second = certify_lift(&p, MATCH)?;
    println!(
        "ticks,query,mode,work_units,reused,admit_median_us,verify_median_us,proof_bytes,pairs"
    );
    for (n, joint) in [(3, false), (1_000_000_000, false), (1_000_000_000, true)] {
        let plans = [AdvanceAdaptive(n), AdvanceSelective(n)].map(|step| {
            let mut plan = vec![Release(SILENT), step, Release(SIGNAL)];
            if joint {
                plan.push(Release(MATCH));
            }
            plan
        });
        let certs = [
            certify_temporal(&p, &k, &plans[0])?,
            certify_temporal(&p, &k, &plans[1])?,
        ];
        assert_eq!(certs[0].modules, certs[1].modules);
        let mut data = [Samples::default(), Samples::default()];
        // Two warmup pairs and a balanced alternating order.
        for pair in 0..PAIRS + 2 {
            for i in [pair % 2, 1 - pair % 2] {
                let mut s = TemporalSession::start(&p, &k, SILENT, &init.wasm, &init.proof)?;
                if i == 0 {
                    s.advance_adaptive(0, n)?;
                } else {
                    s.advance_selective(0, n)?;
                }
                let (src, c) = if joint {
                    s.admit(n, SIGNAL, &ask.wasm, &ask.proof)?;
                    (MATCH, &second)
                } else {
                    (SIGNAL, &ask)
                };
                let start = Instant::now();
                s.admit(s.revision(), src, &c.wasm, &c.proof)?;
                let admission = start.elapsed().as_nanos();
                let start = Instant::now();
                let full = verify_temporal(&p, &k, &plans[i], &certs[i].modules, &certs[i].proof)?;
                let complete = start.elapsed().as_nanos();
                assert_eq!(full.revision(), s.revision());
                assert_eq!(full.refined_ticks(), if joint { 4 } else { 2 });
                assert_eq!(full.last_admission_work(), s.last_admission_work());
                if pair >= 2 {
                    let d = &mut data[i];
                    d.admission.push(admission);
                    d.complete.push(complete);
                    d.work = s.last_admission_work();
                    d.reused = s.reused_obligations();
                }
            }
        }
        for (i, d) in data.iter_mut().enumerate() {
            println!(
                "{n},{},{},{},{},{:.2},{:.2},{},{PAIRS}",
                if joint { "joint" } else { "signal" },
                ["adaptive", "selective"][i],
                d.work,
                d.reused,
                median(&mut d.admission),
                median(&mut d.complete),
                certs[i].proof.len()
            );
        }
    }
    Ok(())
}
