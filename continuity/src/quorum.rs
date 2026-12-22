//! Trusted proposers, potentially Byzantine storage. See QUORUM.md for
//! the intersection argument, partial charges and progress assumptions.
use super::{
    random, successor, Candidate, Committed, Credentials, Error, Head, Record, Result, Witness,
    WitnessId, MAX_SNAPSHOT,
};
use std::{thread, time::Duration};
use zeroize::Zeroizing;

mod fast;
mod pool;
use pool::{Op, Pool, Reply};

// Two ordered ballots and one logical checkpoint revision. No change to
// the physical record size, SQL schema or stdio protocol.
const HEADER: usize = 32 + 32 + 8;
pub const MAX_QUORUM_SNAPSHOT: usize = MAX_SNAPSHOT - HEADER;
const MAX_MEMBERS: usize = 16;

// Keep keys and plaintext inside the client. A single scoped helper
// processes half of a batch while the caller processes the other half.
// No RPC can start until both halves have completed successfully.
fn client_batch<T: Send, U: Send>(
    mut items: Vec<T>,
    transform: impl Fn(T) -> Result<U> + Sync,
) -> Result<Vec<U>> {
    let process = |part: Vec<T>| part.into_iter().map(&transform).collect::<Result<Vec<_>>>();
    if items.len() < 2 || thread::available_parallelism().map_or(true, |n| n.get() < 2) {
        return process(items);
    }
    let right = items.split_off(items.len().div_ceil(2));
    thread::scope(|scope| {
        let helper = thread::Builder::new()
            .name("raspel-checkpoint".into())
            .spawn_scoped(scope, move || process(right))
            .map_err(|_| Error::Unavailable)?;
        let left = process(items);
        let right = helper.join().map_err(|_| Error::Unavailable)??;
        let mut output = left?;
        output.extend(right);
        Ok(output)
    })
}

#[derive(Default, Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
struct Ballot([u8; 32]);
impl Ballot {
    fn counter(self) -> u64 {
        u64::from_be_bytes(self.0[..8].try_into().expect("counter"))
    }
    fn next(self) -> Result<Self> {
        let n = self.counter().checked_add(1).ok_or(Error::Exhausted)?;
        let mut bytes = random::<32>()?;
        bytes[..8].copy_from_slice(&n.to_be_bytes());
        Ok(Self(bytes))
    }
}

struct Accepted {
    ballot: Ballot,
    revision: u64,
    frame: Zeroizing<Vec<u8>>,
}

#[derive(Default)]
struct Slot {
    head: Option<Head>,
    promised: Ballot,
    accepted: Option<Accepted>,
}

fn encode(promised: Ballot, accepted: Option<&Accepted>) -> Zeroizing<Vec<u8>> {
    let len = accepted.map_or(0, |a| a.frame.len());
    let mut data = Zeroizing::new(Vec::with_capacity(HEADER + len));
    data.extend_from_slice(&promised.0);
    if let Some(a) = accepted {
        data.extend_from_slice(&a.ballot.0);
        data.extend_from_slice(&a.revision.to_be_bytes());
        data.extend_from_slice(&a.frame);
    } else {
        data.resize(HEADER, 0);
    }
    data
}

impl Slot {
    fn decode(head: Head, data: &[u8]) -> Result<Self> {
        if !(HEADER..=MAX_SNAPSHOT).contains(&data.len()) {
            return Err(Error::Integrity);
        }
        let promised = Ballot(data[..32].try_into().expect("promise"));
        let ballot = Ballot(data[32..64].try_into().expect("accepted"));
        let revision = u64::from_be_bytes(data[64..HEADER].try_into().expect("revision"));
        if promised.counter() == 0 || ballot > promised {
            return Err(Error::Integrity);
        }
        let accepted = if revision == 0 {
            if ballot != Ballot::default() || data.len() != HEADER {
                return Err(Error::Integrity);
            }
            None
        } else {
            if ballot.counter() == 0 || data.len() == HEADER {
                return Err(Error::Integrity);
            }
            Some(Accepted {
                ballot,
                revision,
                frame: Zeroizing::new(data[HEADER..].to_vec()),
            })
        };
        Ok(Self {
            head: Some(head),
            promised,
            accepted,
        })
    }
}

/// Local diagnostics for the last transition attempt. Bit i denotes the
/// pinned position i. These masks are neither receipts nor authorization.
/// Keep them on the trusted host, away from the disclosure recipient.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuorumReport {
    /// Usable predecessors, including authenticated cache predictions.
    pub predecessors: u16,
    /// Successful conditional promise writes.
    pub prepared: u16,
    /// Successful conditional accept writes.
    pub accepted: u16,
    /// Unusable record (failed authentication, decoding or revision bounds).
    pub invalid: u16,
    /// Missing, older or conflicting head after an authenticated observation.
    pub regressed: u16,
}

// Physical heads are comparable only within a single pinned position.
// Observations survive failed attempts and transport replacement. Neither
// a transport failure nor an invalid ciphertext can advance the floor.
#[derive(Default)]
struct Observations {
    heads: [Option<Head>; MAX_MEMBERS],
    report: QuorumReport,
}

impl Observations {
    fn observe(&mut self, i: usize, next: Option<Head>) -> bool {
        if let Some(old) = self.heads[i] {
            if !next.is_some_and(|h| h == old || h.revision > old.revision) {
                self.report.regressed |= 1 << i;
                return false;
            }
        }
        self.heads[i] = next;
        true
    }
}

/// One fixed ordered roster of 3f+1 independent witnesses, f = 1..=5.
/// Only trusted clients possess credentials, construct proposals and have
/// write access. All clients must pin the same roster and input binding.
pub struct QuorumHistory<'a> {
    id: &'a str,
    keys: &'a [Credentials],
    context: Zeroizing<Vec<u8>>,
    pool: Pool,
    fast: bool,
    observations: Observations,
    required: usize,
    // Successful accept writes only. These are candidate predecessors,
    // never votes. Each entry is consumed by the very next attempt.
    cache: Option<Vec<(usize, Record)>>,
}

impl<'a> QuorumHistory<'a> {
    /// Each connection belongs to the credential at the same position.
    /// Give each RPC a transport deadline as well as this per-round limit.
    pub fn new(
        keys: &'a [Credentials],
        id: &'a str,
        witnesses: Vec<Box<dyn Witness + Send>>,
        timeout: Duration,
    ) -> Result<Self> {
        let n = keys.len();
        if !(4..=MAX_MEMBERS).contains(&n)
            || n % 3 != 1
            || witnesses.len() != n
            || id.is_empty()
            || id.len() > 512
        {
            return Err(Error::Invalid);
        }
        let domain: &[u8] = if super::SMALL_FIXTURE {
            b"raspel/continuity/quorum/lab-4k/v1"
        } else {
            b"raspel/continuity/quorum/v1"
        };
        let mut context = Zeroizing::new(domain.to_vec());
        context.push(n as u8);
        for (i, key) in keys.iter().enumerate() {
            if keys[..i].iter().any(|k| {
                k.db() == key.db() || k.handle() == key.handle() || k.0[64..] == key.0[64..]
            }) {
                return Err(Error::Invalid);
            }
            context.extend_from_slice(&key.0[..64]);
        }
        context.extend_from_slice(id.as_bytes());
        Ok(Self {
            id,
            keys,
            context,
            fast: false,
            pool: Pool::new(keys, witnesses, timeout)?,
            observations: Observations::default(),
            required: 2 * (n / 3) + 1,
            cache: None,
        })
    }

    /// Pipeline admission after a validated quorum at each phase. Enrollment
    /// still visits the full roster. An operation may outlive the caller.
    pub fn with_fast_quorums(mut self) -> Self {
        self.fast = true;
        self
    }

    /// Retain one encrypted record per acknowledging member in RAM.
    /// The next prepare still requires fresh compare-and-set acknowledgments.
    /// Another writer can cause NoQuorum. Retry to read fresh records.
    pub fn with_encrypted_cache(mut self) -> Self {
        self.cache = Some(Vec::new());
        self
    }

    /// Attach a fresh transport for an existing member. The host must
    /// authenticate the same server before calling. No RPC or vote occurs
    /// here. The next attempt reads this member before issuing a promise.
    pub fn reconnect(&mut self, id: WitnessId, node: Box<dyn Witness + Send>) -> Result<()> {
        let i = self
            .keys
            .iter()
            .position(|key| key.db() == id)
            .ok_or(Error::Invalid)?;
        self.pool.reconnect(i, &self.keys[i], node)?;
        if let Some(cache) = &mut self.cache {
            cache.retain(|(member, _)| *member != i);
        }
        Ok(())
    }

    /// Diagnostic metadata only. Never authorize execution from a mask.
    pub fn last_report(&self) -> QuorumReport {
        self.observations.report
    }

    pub fn threshold(&self) -> usize {
        self.required
    }

    fn binding(&self, i: usize, revision: u64) -> Zeroizing<Vec<u8>> {
        let mut bytes = self.context.clone();
        bytes.push(i as u8);
        bytes.extend_from_slice(&revision.to_be_bytes());
        bytes
    }

    fn decode_reply(&self, i: usize, reply: Reply) -> Result<Option<Slot>> {
        Ok(match reply {
            Reply::Loaded(None) => Some(Slot::default()),
            Reply::Loaded(Some(record)) => {
                let head = record.head;
                // Reserve space for both writes before accepting a vote.
                if head.revision > i64::MAX as u64 - 2 {
                    None
                } else {
                    self.keys[i]
                        .open_bound(record, &self.binding(i, head.revision))
                        .and_then(|data| Slot::decode(head, &data))
                        .ok()
                }
            }
            Reply::Stored(_) => return Err(Error::Integrity),
        })
    }

    fn read(&mut self, enrolling: bool) -> Result<Vec<(usize, Slot)>> {
        let mut replies = Vec::new();
        let mut cached = [false; MAX_MEMBERS];
        if let Some(cache) = &mut self.cache {
            for (i, record) in cache.drain(..) {
                if !enrolling {
                    cached[i] = true;
                    replies.push((i, Reply::Loaded(Some(record))));
                }
            }
        }
        let jobs = (0..self.keys.len())
            .filter(|i| !cached[*i])
            .map(|i| (i, Op::Read))
            .collect();
        replies.extend(self.pool.run(jobs)?);
        let decoded = client_batch(replies, |(i, reply)| {
            let slot = self.decode_reply(i, reply)?;
            Ok((i, slot))
        })?;
        let mut slots = Vec::with_capacity(decoded.len());
        for (i, slot) in decoded {
            let Some(slot) = slot else {
                self.observations.report.invalid |= 1 << i;
                continue;
            };
            if self.observations.observe(i, slot.head) {
                self.observations.report.predecessors |= 1 << i;
                slots.push((i, slot));
            }
        }
        if (self.observations.report.predecessors.count_ones() as usize) < self.required {
            return Err(Error::NoQuorum);
        }
        Ok(slots)
    }

    // Every phase sends at most one job per roster position. A successful
    // CAS ties that member's earlier read to the acknowledged transition.
    fn write(
        &mut self,
        slots: &mut Vec<(usize, Slot)>,
        ballot: Ballot,
        proposal: Option<&Accepted>,
    ) -> Result<()> {
        let jobs = client_batch(slots.iter_mut().collect(), |(i, s)| {
            let revision = successor(s.head)?;
            let data = encode(ballot, proposal.or(s.accepted.as_ref()));
            let next = self.keys[*i].seal_bound(revision, &data, &self.binding(*i, revision))?;
            Ok((*i, Op::Write(s.head.replace(next.head), next)))
        })?;
        let mut stored = 0u16;
        let mut pending = Vec::new();
        for (i, reply) in self.pool.run(jobs)? {
            if let Reply::Stored(record) = reply {
                // The worker returns our exact outgoing record on success.
                // Preserve evidence even if the phase never reaches quorum.
                if !self.observations.observe(i, Some(record.head)) {
                    continue;
                }
                stored |= 1 << i;
                if proposal.is_some() && self.cache.is_some() {
                    pending.push((i, record));
                }
            }
        }
        if proposal.is_some() {
            self.observations.report.accepted = stored;
        } else {
            self.observations.report.prepared = stored;
        }
        slots.retain(|(i, _)| stored & (1 << *i) != 0);
        if (stored.count_ones() as usize) < self.required {
            return Err(Error::NoQuorum);
        }
        // Keep ciphertexts only after a complete accept quorum. A failed
        // phase leaves the cache empty, forcing a fresh read on retry.
        if let (Some(cache), Some(_)) = (&mut self.cache, proposal) {
            *cache = pending;
        }
        Ok(())
    }

    /// Explicit enrollment only. A partial first proposal may already count.
    pub fn start<'m>(&mut self, candidate: &Candidate<'m>) -> Result<Committed<'m>> {
        self.advance(candidate, true)
    }

    /// Every attempt requires a fresh ballot and two live write quorums.
    pub fn admit<'m>(&mut self, candidate: &Candidate<'m>) -> Result<Committed<'m>> {
        self.advance(candidate, false)
    }

    fn advance<'m>(&mut self, candidate: &Candidate<'m>, enrolling: bool) -> Result<Committed<'m>> {
        let id = self.id;
        let revision = self.transition(enrolling, |prior| match prior {
            None => candidate
                .summary
                .snapshot(id)
                .map(Zeroizing::new)
                .map_err(|_| Error::Invalid),
            Some(frame) => candidate.join(id, frame),
        })?;
        Ok(Committed {
            module: candidate.module,
            revision,
        })
    }

    // Only crate-owned, monotone transitions may construct an accepted frame.
    pub(super) fn transition(
        &mut self,
        enrolling: bool,
        apply: impl FnOnce(Option<&[u8]>) -> Result<Zeroizing<Vec<u8>>>,
    ) -> Result<u64> {
        self.observations.report = QuorumReport::default();
        if self.fast && !enrolling {
            return self.fast_admit(apply);
        }
        let mut slots = self.read(enrolling)?;
        let exists = slots.iter().any(|(_, s)| s.accepted.is_some());
        if enrolling && exists {
            return Err(Error::Conflict);
        }
        if !enrolling && !exists {
            return Err(Error::Missing);
        }
        let ballot = slots
            .iter()
            .map(|(_, s)| s.promised)
            .max()
            .ok_or(Error::NoQuorum)?
            .next()?;

        // Phase one. Promise this ballot and retain each member's previous
        // accepted value. Never mint an accepted record before this quorum.
        self.write(&mut slots, ballot, None)?;
        let prior = slots
            .iter()
            .filter_map(|(_, s)| s.accepted.as_ref())
            .max_by_key(|a| a.ballot);
        let (next, denied) = Self::propose(ballot, prior, enrolling, apply)?;
        // Phase two. A higher promise changes the physical head and fences
        // this accept. Denials use the same write path and preserve knowledge.
        self.write(&mut slots, ballot, Some(&next))?;
        if denied {
            return Err(Error::Denied);
        }
        Ok(next.revision)
    }

    fn propose(
        ballot: Ballot,
        prior: Option<&Accepted>,
        enrolling: bool,
        apply: impl FnOnce(Option<&[u8]>) -> Result<Zeroizing<Vec<u8>>>,
    ) -> Result<(Accepted, bool)> {
        let (revision, frame, denied) = match prior {
            None if enrolling => {
                let first = apply(None)?;
                if first.len() > MAX_QUORUM_SNAPSHOT {
                    return Err(Error::Invalid);
                }
                (1, first, false)
            }
            None => return Err(Error::Missing),
            Some(old) => {
                let revision = old.revision.checked_add(1).ok_or(Error::Exhausted)?;
                match apply(Some(&old.frame)) {
                    Ok(frame) if frame.len() <= MAX_QUORUM_SNAPSHOT => (revision, frame, false),
                    _ => (revision, old.frame.clone(), true),
                }
            }
        };

        Ok((
            Accepted {
                ballot,
                revision,
                frame,
            },
            denied,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_preserves_every_roster_position_including_odd_splits() {
        for size in 0..=MAX_MEMBERS {
            let positions: Vec<_> = (0..size).collect();
            let output = client_batch(positions.clone(), Ok).unwrap();
            assert_eq!(output, positions);
        }
    }

    #[test]
    fn failure_in_either_half_never_returns_a_partial_batch() {
        for bad in 0..7 {
            let result = client_batch((0..7).collect(), |index| {
                if index == bad {
                    Err(Error::Unavailable)
                } else {
                    Ok(index)
                }
            });
            assert_eq!(result, Err(Error::Unavailable));
        }
    }
}
