//! One ballot, one frozen prepare quorum, one immutable proposal.
//! A slow position can still finish its earlier phase and supply a spare vote.
use super::*;

impl QuorumHistory<'_> {
    fn fast_slot(&mut self, i: usize, reply: Reply) -> Result<Option<Slot>> {
        let Some(slot) = self.decode_reply(i, reply)? else {
            self.observations.report.invalid |= 1 << i;
            return Ok(None);
        };
        if !self.observations.observe(i, slot.head) {
            return Ok(None);
        }
        self.observations.report.predecessors |= 1 << i;
        Ok(Some(slot))
    }

    fn dispatch(
        &self,
        attempt: &mut pool::Attempt,
        i: usize,
        slot: &Slot,
        ballot: Ballot,
        proposal: Option<&Accepted>,
    ) -> Result<()> {
        // A late read can already contain a higher promise. Never lower it.
        if slot.promised >= ballot {
            return Ok(());
        }
        let revision = successor(slot.head)?;
        let data = encode(ballot, proposal.or(slot.accepted.as_ref()));
        let next = self.keys[i].seal_bound(revision, &data, &self.binding(i, revision))?;
        attempt.send(&self.pool, i, Op::Write(slot.head, next))
    }

    pub(super) fn fast_admit(
        &mut self,
        apply: impl FnOnce(Option<&[u8]>) -> Result<Zeroizing<Vec<u8>>>,
    ) -> Result<u64> {
        let mut slots: [Option<Slot>; MAX_MEMBERS] = std::array::from_fn(|_| None);
        if let Some(cache) = self.cache.as_mut().map(std::mem::take) {
            for (i, record) in cache {
                slots[i] = self.fast_slot(i, Reply::Loaded(Some(record)))?;
            }
        }
        let mut round = self.pool.attempt()?;
        for (i, slot) in slots.iter().enumerate().take(self.keys.len()) {
            if slot.is_none() {
                round.send(&self.pool, i, Op::Read)?;
            }
        }
        while (self.observations.report.predecessors.count_ones() as usize) < self.required {
            let (i, r) = round.next()?;
            slots[i] = self.fast_slot(i, r)?;
        }
        if !slots.iter().flatten().any(|s| s.accepted.is_some()) {
            return Err(Error::Missing);
        }
        let ballot = slots
            .iter()
            .flatten()
            .map(|s| s.promised)
            .max()
            .ok_or(Error::NoQuorum)?
            .next()?;
        round.advance()?;
        for (i, slot) in slots.iter().enumerate() {
            if let Some(s) = slot {
                self.dispatch(&mut round, i, s, ballot, None)?;
            }
        }

        let mut apply = Some(apply);
        let mut frozen: Option<(Accepted, bool)> = None;
        let mut pending_cache = Vec::new();
        loop {
            let (i, reply) = round.next()?;
            let bit = 1u16 << i;
            let record = match reply {
                Reply::Loaded(_) => {
                    if slots[i].is_some() {
                        return Err(Error::Integrity);
                    }
                    if let Some(s) = self.fast_slot(i, reply)? {
                        self.dispatch(&mut round, i, &s, ballot, None)?;
                        slots[i] = Some(s);
                    }
                    continue;
                }
                Reply::Stored(record) => record,
            };
            let slot = slots[i].as_mut().ok_or(Error::Integrity)?;
            if !self.observations.observe(i, Some(record.head)) {
                continue;
            }
            slot.head = Some(record.head);
            let report = &mut self.observations.report;
            if report.prepared & bit == 0 {
                report.prepared |= bit;
                if let Some((next, _)) = &frozen {
                    // A late promise can help deliver the same proposal.
                    // It never participates in a second adoption at this ballot.
                    self.dispatch(&mut round, i, slot, ballot, Some(next))?;
                } else if report.prepared.count_ones() as usize == self.required {
                    let mask = report.prepared;
                    let promises = || {
                        slots
                            .iter()
                            .enumerate()
                            .filter(|(j, _)| mask & (1 << j) != 0)
                            .filter_map(|(j, s)| s.as_ref().map(|s| (j, s)))
                    };
                    let prior = promises()
                        .filter_map(|(_, s)| s.accepted.as_ref())
                        .max_by_key(|a| a.ballot);
                    let (next, denied) =
                        Self::propose(ballot, prior, false, apply.take().ok_or(Error::Integrity)?)?;
                    round.advance()?;
                    for (j, s) in promises() {
                        self.dispatch(&mut round, j, s, ballot, Some(&next))?;
                    }
                    frozen = Some((next, denied));
                }
            } else {
                let (next, denied) = frozen.as_ref().ok_or(Error::Integrity)?;
                if report.accepted & bit != 0 {
                    return Err(Error::Integrity);
                }
                report.accepted |= bit;
                if self.cache.is_some() {
                    pending_cache.push((i, record));
                }
                if report.accepted.count_ones() as usize == self.required {
                    if let Some(cache) = &mut self.cache {
                        *cache = pending_cache;
                    }
                    return if *denied {
                        Err(Error::Denied)
                    } else {
                        Ok(next.revision)
                    };
                }
            }
        }
    }
}
