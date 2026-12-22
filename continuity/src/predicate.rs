//! One exact Boolean question per subject, shared by all readers.
//! The fixed set of subjects forms part of the question. A partial
//! overlap denies the whole request, including previously unseen subjects.
use super::{Credentials, Error, QuorumHistory, Result, Witness};
use std::time::Duration;
use zeroize::Zeroizing;

const HEADER: &[u8] = b"RSPQ\x01";
const WIDTH: usize = 32;
type Digest = [u8; WIDTH];

pub struct PredicateHistory<'a>(QuorumHistory<'a>);

impl<'a> PredicateHistory<'a> {
    /// Use dedicated credentials, kept fixed across clients and restarts.
    pub fn new(
        keys: &'a [Credentials],
        witnesses: Vec<Box<dyn Witness + Send>>,
        timeout: Duration,
    ) -> Result<Self> {
        Ok(Self(QuorumHistory::new(
            keys,
            "raspel/predicate/v1",
            witnesses,
            timeout,
        )?))
    }

    /// Opt into pipelined admission with the same roster and vote thresholds.
    pub fn with_fast_quorums(self) -> Self {
        Self(self.0.with_fast_quorums())
    }

    /// Last attempted quorum transition. Local argument validation does
    /// not invoke a transition. Keep diagnostics inside the trusted host.
    pub fn last_report(&self) -> super::QuorumReport {
        self.0.last_report()
    }

    /// Provision an empty table exactly once, before the first question.
    pub fn enroll(&mut self) -> Result<u64> {
        self.0.transition(true, |previous| {
            if previous.is_some() {
                return Err(Error::Conflict);
            }
            Ok(Zeroizing::new(HEADER.to_vec()))
        })
    }

    /// Submit only canonical digests of fixed subjects and the exact question.
    /// Returns a committed revision. No error authorizes a disclosure.
    pub fn admit(&mut self, subjects: &[Digest], predicate: Digest) -> Result<u64> {
        if !(1..=32).contains(&subjects.len()) {
            return Err(Error::Invalid);
        }
        let mut sorted = Zeroizing::new(subjects.to_vec());
        sorted.sort_unstable();
        if sorted.windows(2).any(|w| w[0] == w[1]) {
            return Err(Error::Invalid);
        }
        self.0.transition(false, |frame| {
            extend(frame.ok_or(Error::Missing)?, &sorted, &predicate)
        })
    }
}

// Store each disjoint group once, as count || predicate || sorted subjects.
// A full table refuses new groups. No eviction or replacement is allowed.
fn extend(frame: &[u8], subjects: &[Digest], predicate: &Digest) -> Result<Zeroizing<Vec<u8>>> {
    let mut rest = frame.strip_prefix(HEADER).ok_or(Error::Invalid)?;
    let mut repeat = false;
    while let Some((&count, body)) = rest.split_first() {
        if !(1..=32).contains(&count) {
            return Err(Error::Invalid);
        }
        let (group, tail) = body
            .split_at_checked(WIDTH * (1 + count as usize))
            .ok_or(Error::Invalid)?;
        let (question, members) = group.split_at(WIDTH);
        if members
            .chunks_exact(WIDTH)
            .any(|s| subjects.binary_search_by(|x| x.as_slice().cmp(s)).is_ok())
        {
            if repeat || question != predicate || members != subjects.as_flattened() {
                return Err(Error::Denied);
            }
            repeat = true;
        }
        rest = tail;
    }
    let mut next = Zeroizing::new(Vec::with_capacity(
        frame.len() + 1 + WIDTH * (1 + subjects.len()),
    ));
    next.extend_from_slice(frame);
    if !repeat {
        next.push(subjects.len() as u8);
        next.extend_from_slice(predicate);
        next.extend_from_slice(subjects.as_flattened());
    }
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_repeats_only_and_malformed_tables_fail_closed() {
        let group = [[1; 32], [2; 32]];
        let frame = extend(HEADER, &group, &[0; 32]).unwrap();
        assert_eq!(extend(&frame, &group, &[0; 32]).unwrap(), frame);
        assert!(extend(&frame, &group, &[1; 32]).is_err());
        assert!(extend(&frame, &group[..1], &[0; 32]).is_err());
        assert!(extend(&frame, &[[2; 32], [3; 32]], &[0; 32]).is_err());
        assert!(extend(&frame, &[[3; 32]], &[0; 32]).is_ok());
        for n in 0..frame.len() {
            if n != HEADER.len() {
                assert!(extend(&frame[..n], &group, &[0; 32]).is_err());
            }
        }
    }
}
