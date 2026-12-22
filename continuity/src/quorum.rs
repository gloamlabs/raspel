//! Trusted proposers, potentially Byzantine storage. See QUORUM.md for
//! the intersection argument, partial charges and progress assumptions.
use super::{
    random, successor, Candidate, Committed, Credentials, Error, Head, Record, Result, Witness,
    MAX_SNAPSHOT,
};
use std::time::Duration;
use zeroize::Zeroizing;

mod pool;
use pool::{Op, Pool, Reply};

// Two ordered ballots and one logical checkpoint revision. No change to
// the physical record size, SQL schema or stdio protocol.
const HEADER: usize = 32 + 32 + 8;
pub const MAX_QUORUM_SNAPSHOT: usize = MAX_SNAPSHOT - HEADER;
const MAX_MEMBERS: usize = 16;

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

/// One fixed ordered roster of 3f+1 independent witnesses, f = 1..=5.
/// Only trusted clients possess credentials, construct proposals and have
/// write access. All clients must pin the same roster and input binding.
pub struct QuorumHistory<'a> {
    id: &'a str,
    keys: &'a [Credentials],
    context: Zeroizing<Vec<u8>>,
    pool: Pool,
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
        let mut context = Zeroizing::new(b"raspel/continuity/quorum/v1".to_vec());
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
            pool: Pool::new(keys, witnesses, timeout)?,
            required: 2 * (n / 3) + 1,
            cache: None,
        })
    }

    /// Retain one encrypted record per acknowledging member in RAM.
    /// The next prepare still requires fresh compare-and-set acknowledgments.
    /// Another writer can cause NoQuorum. Retry to read fresh records.
    pub fn with_encrypted_cache(mut self) -> Self {
        self.cache = Some(Vec::new());
        self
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
        let mut slots = Vec::new();
        for (i, reply) in replies {
            match reply {
                Reply::Loaded(None) => slots.push((i, Slot::default())),
                Reply::Loaded(Some(record)) => {
                    let head = record.head;
                    // Reserve space for both writes. A single exhausted
                    // member must not veto the other members' quorum.
                    if head.revision > i64::MAX as u64 - 2 {
                        continue;
                    }
                    let binding = self.binding(i, head.revision);
                    if let Ok(slot) = self.keys[i]
                        .open_bound(record, &binding)
                        .and_then(|data| Slot::decode(head, &data))
                    {
                        slots.push((i, slot));
                    }
                }
                Reply::Stored(_) => return Err(Error::Integrity),
            }
        }
        if slots.len() < self.required {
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
        let mut jobs = Vec::with_capacity(slots.len());
        for (i, s) in slots.iter_mut() {
            let revision = successor(s.head)?;
            let data = encode(ballot, proposal.or(s.accepted.as_ref()));
            let next = self.keys[*i].seal_bound(revision, &data, &self.binding(*i, revision))?;
            jobs.push((*i, Op::Write(s.head.replace(next.head), next)));
        }
        let mut stored = [false; MAX_MEMBERS];
        let mut pending = Vec::new();
        for (i, reply) in self.pool.run(jobs)? {
            if let Reply::Stored(record) = reply {
                stored[i] = true;
                if proposal.is_some() && self.cache.is_some() {
                    pending.push((i, record));
                }
            }
        }
        slots.retain(|(i, _)| stored[*i]);
        if slots.len() < self.required {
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
        let (revision, frame, denied) = match prior {
            None if enrolling => {
                let first = Zeroizing::new(
                    candidate
                        .summary
                        .snapshot(self.id)
                        .map_err(|_| Error::Invalid)?,
                );
                if first.len() > MAX_QUORUM_SNAPSHOT {
                    return Err(Error::Invalid);
                }
                (1, first, false)
            }
            None => return Err(Error::Missing),
            Some(old) => {
                let revision = old.revision.checked_add(1).ok_or(Error::Exhausted)?;
                match candidate.join(self.id, &old.frame) {
                    Ok(frame) if frame.len() <= MAX_QUORUM_SNAPSHOT => (revision, frame, false),
                    _ => (revision, old.frame.clone(), true),
                }
            }
        };

        // Phase two. A higher promise changes the physical head and fences
        // this accept. Denials use the same write path and preserve knowledge.
        let next = Accepted {
            ballot,
            revision,
            frame,
        };
        self.write(&mut slots, ballot, Some(&next))?;
        if denied {
            return Err(Error::Denied);
        }
        Ok(Committed {
            module: candidate.module,
            revision,
        })
    }
}
