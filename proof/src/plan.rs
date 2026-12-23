//! RSPT v1 through v5. The recipient supplies the entire expected schedule and kernel.
//! An untrusted byte stream never selects an update, a policy or a program.
use crate::{
    compose::{PlanBudget, Precision},
    Result, TemporalSession, TransitionRow, MAX_ARTIFACT,
};

pub const MAX_PLAN: usize = 1_048_576;
pub const MAX_RECORDS: usize = 4096;
const INVALID: &str = "invalid temporal plan";

#[derive(Clone, Copy)]
pub enum TemporalStep<'a> {
    Release(&'a str),
    Advance,
    /// Two or more consecutive silent ticks under the fixed kernel.
    AdvanceBy(u64),
    /// One or more silent ticks allowing certified conservative compression.
    AdvanceCompressed(u64),
    /// Allow bounded replay when a later release fails the lift check.
    AdvanceAdaptive(u64),
    /// Replay only the protected-prior groups implicated in lift failures.
    AdvanceSelective(u64),
}

/// Canonical public header for producers. Validation of the kernel against
/// the policy domain still occurs in the independent verifier.
pub fn temporal_header(kernel: &[TransitionRow], schedule: &[TemporalStep<'_>]) -> Result<Vec<u8>> {
    if !(1..=MAX_RECORDS).contains(&schedule.len())
        || !matches!(schedule[0], TemporalStep::Release(_))
        || !(1..=1024).contains(&kernel.len())
    {
        return Err(INVALID);
    }
    let mut version = if schedule.len() > 64 { 2 } else { 1 };
    let mut revision = 0u64;
    for step in &schedule[1..] {
        let ticks = match *step {
            TemporalStep::AdvanceBy(0 | 1) => return Err(INVALID),
            TemporalStep::AdvanceBy(n) => {
                version = version.max(2);
                n
            }
            TemporalStep::AdvanceCompressed(0)
            | TemporalStep::AdvanceAdaptive(0)
            | TemporalStep::AdvanceSelective(0) => return Err(INVALID),
            TemporalStep::AdvanceCompressed(n) => {
                version = version.max(3);
                n
            }
            TemporalStep::AdvanceAdaptive(n) => {
                version = version.max(4);
                n
            }
            TemporalStep::AdvanceSelective(n) => {
                version = 5;
                n
            }
            _ => 1,
        };
        revision = revision.checked_add(ticks).ok_or(INVALID)?;
    }
    let mut out = b"RSPT".to_vec();
    out.push(version);
    out.extend((kernel.len() as u32).to_le_bytes());
    let mut remaining = 4096usize;
    for row in kernel {
        if row.from.len() > 16 {
            return Err(INVALID);
        }
        remaining = remaining.checked_sub(row.branches.len()).ok_or(INVALID)?;
        out.push(row.from.len() as u8);
        for &(lo, hi) in &row.from {
            out.extend(lo.to_le_bytes());
            out.extend(hi.to_le_bytes());
        }
        out.extend((row.branches.len() as u32).to_le_bytes());
        for branch in &row.branches {
            if branch.by.len() != row.from.len() {
                return Err(INVALID);
            }
            out.extend(branch.weight.to_le_bytes());
            for d in &branch.by {
                out.extend(d.to_le_bytes());
            }
        }
    }
    if version >= 2 {
        out.extend((schedule.len() as u32).to_le_bytes());
    } else {
        out.push(schedule.len() as u8);
    }
    Ok(out)
}

/// Verify a fixed schedule from epoch zero and return its final state.
/// This checks a proposed schedule. It cannot prove the host executed it.
/// Modules are in release order, one exact binary per release.
pub fn verify_temporal(
    policy: &str,
    kernel: &[TransitionRow],
    schedule: &[TemporalStep<'_>],
    modules: &[Vec<u8>],
    proof: &[u8],
) -> Result<TemporalSession> {
    if proof.len() > MAX_PLAN || modules.len() > schedule.len() {
        return Err(INVALID);
    }
    let header = temporal_header(kernel, schedule)?;
    let mut data = proof.strip_prefix(header.as_slice()).ok_or(INVALID)?;
    let mut modules = modules.iter();
    let mut session: Option<TemporalSession> = None;
    let mut budget = PlanBudget::default();
    for step in schedule {
        match step {
            TemporalStep::Advance => {
                data = data.strip_prefix(&[0]).ok_or(INVALID)?;
                let current = session.as_mut().ok_or(INVALID)?;
                current.advance_metered(current.revision(), 1, Precision::Exact, &mut budget)?;
            }
            TemporalStep::AdvanceBy(n)
            | TemporalStep::AdvanceCompressed(n)
            | TemporalStep::AdvanceSelective(n)
            | TemporalStep::AdvanceAdaptive(n) => {
                let (tag, precision) = match step {
                    TemporalStep::AdvanceSelective(_) => (5, Precision::Selective),
                    TemporalStep::AdvanceAdaptive(_) => (4, Precision::Adaptive),
                    TemporalStep::AdvanceCompressed(_) => (3, Precision::Compressed),
                    _ => (2, Precision::Exact),
                };
                data = data
                    .strip_prefix(&[tag])
                    .and_then(|d| d.strip_prefix(&n.to_le_bytes()))
                    .ok_or(INVALID)?;
                let current = session.as_mut().ok_or(INVALID)?;
                current.advance_metered(current.revision(), *n, precision, &mut budget)?;
            }
            TemporalStep::Release(program) => {
                let rest = data.strip_prefix(&[1]).ok_or(INVALID)?;
                let (size, rest) = rest.split_at_checked(4).ok_or(INVALID)?;
                let size = u32::from_le_bytes(size.try_into().map_err(|_| INVALID)?) as usize;
                if size > MAX_ARTIFACT {
                    return Err(INVALID);
                }
                let (cert, rest) = rest.split_at_checked(size).ok_or(INVALID)?;
                let wasm = modules.next().ok_or(INVALID)?;
                match &mut session {
                    None => {
                        session = Some(TemporalSession::start(policy, kernel, program, wasm, cert)?)
                    }
                    Some(current) => current.admit_metered(
                        current.revision(),
                        program,
                        wasm,
                        cert,
                        &mut budget,
                    )?,
                }
                data = rest;
            }
        }
    }
    if !data.is_empty() || modules.next().is_some() {
        return Err(INVALID);
    }
    session.ok_or(INVALID)
}
