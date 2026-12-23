//! Package independently verifiable RSPP v2 modules with a public schedule.
use crate::{certificate::certify_lift, Result};
use raspel_proof::{temporal_header, verify_temporal, TemporalStep, TransitionRow, MAX_PLAN};

/// Proposed schedule and its exact Wasm binaries in release order.
pub struct TemporalCertificate {
    pub modules: Vec<Vec<u8>>,
    pub proof: Vec<u8>,
}

/// Compile a fixed sequence of certified programs and silent updates.
/// Every prefix must pass the independent temporal verifier.
pub fn certify_temporal(
    policy: &str,
    kernel: &[TransitionRow],
    schedule: &[TemporalStep<'_>],
) -> Result<TemporalCertificate> {
    let mut proof = temporal_header(kernel, schedule)?;
    let mut modules = Vec::new();
    for step in schedule {
        match step {
            TemporalStep::Advance => proof.push(0),
            TemporalStep::AdvanceBy(n)
            | TemporalStep::AdvanceCompressed(n)
            | TemporalStep::AdvanceSelective(n)
            | TemporalStep::AdvanceAdaptive(n) => {
                proof.push(match step {
                    TemporalStep::AdvanceSelective(_) => 5,
                    TemporalStep::AdvanceAdaptive(_) => 4,
                    TemporalStep::AdvanceCompressed(_) => 3,
                    _ => 2,
                });
                proof.extend(n.to_le_bytes());
            }
            TemporalStep::Release(source) => {
                let certificate = certify_lift(policy, source)?;
                proof.push(1);
                proof.extend((certificate.proof.len() as u32).to_le_bytes());
                proof.extend(certificate.proof);
                modules.push(certificate.wasm);
            }
        }
        if proof.len() > MAX_PLAN {
            return Err("temporal plan limit".into());
        }
    }
    let _ = verify_temporal(policy, kernel, schedule, &modules, &proof)?;
    Ok(TemporalCertificate { modules, proof })
}
