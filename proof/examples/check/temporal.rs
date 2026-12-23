// Trusted request fields are separate from the untrusted RSPT proof.
// Parse bounded little-endian fields and reject any trailing bytes.
use raspel_proof::{
    verify_temporal, TemporalStep, TransitionRow, WeightedShift, MAX_ARTIFACT, MAX_RECORDS,
    MAX_SOURCE,
};

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }
    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn bytes(&mut self, limit: usize) -> Option<&'a [u8]> {
        let n = self.u32()? as usize;
        if n > limit {
            return None;
        }
        self.take(n)
    }
}

pub(super) fn check(data: &[u8], policy: usize, request: usize) -> Option<()> {
    let (rules, rest) = data.split_at_checked(policy)?;
    let policy = std::str::from_utf8(rules).ok()?;
    let (expected, proof) = rest.split_at_checked(request)?;
    let mut r = Reader(expected);
    let rows = r.u32()?;
    if !(1..=1024).contains(&rows) {
        return None;
    }
    let mut kernel = Vec::new();
    let mut branches_left = 4096u32;
    for _ in 0..rows {
        let axes = r.byte()?;
        if axes > 16 {
            return None;
        }
        let mut from = vec![];
        for _ in 0..axes {
            from.push((r.i64()?, r.i64()?));
        }
        let n = r.u32()?;
        branches_left = branches_left.checked_sub(n)?;
        let mut branches = vec![];
        for _ in 0..n {
            let weight = r.u32()?;
            let mut by = vec![];
            for _ in 0..axes {
                by.push(r.i64()?);
            }
            branches.push(WeightedShift { by, weight });
        }
        kernel.push(TransitionRow { from, branches });
    }
    let count = match r.byte()? {
        0 => {
            let count = r.u32()? as usize;
            if !(65..=MAX_RECORDS).contains(&count) {
                return None;
            }
            count
        }
        n @ 1..=64 => usize::from(n),
        _ => return None,
    };
    let mut steps = vec![];
    let mut modules = vec![];
    for _ in 0..count {
        match r.byte()? {
            0 => steps.push(TemporalStep::Advance),
            5 => steps.push(TemporalStep::AdvanceSelective(u64::from_le_bytes(
                r.take(8)?.try_into().ok()?,
            ))),
            4 => steps.push(TemporalStep::AdvanceAdaptive(u64::from_le_bytes(
                r.take(8)?.try_into().ok()?,
            ))),
            3 => steps.push(TemporalStep::AdvanceCompressed(u64::from_le_bytes(
                r.take(8)?.try_into().ok()?,
            ))),
            2 => steps.push(TemporalStep::AdvanceBy(u64::from_le_bytes(
                r.take(8)?.try_into().ok()?,
            ))),
            1 => {
                steps.push(TemporalStep::Release(
                    std::str::from_utf8(r.bytes(MAX_SOURCE)?).ok()?,
                ));
                modules.push(r.bytes(MAX_ARTIFACT)?.to_vec());
            }
            _ => return None,
        }
    }
    if !r.0.is_empty() {
        return None;
    }
    verify_temporal(policy, &kernel, &steps, &modules, proof)
        .ok()
        .map(|_| ())
}
