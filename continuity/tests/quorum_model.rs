//! Bounded check of the ordering argument in QUORUM.md. This is an
//! independent abstraction, not an execution of crypto, SQLite or network
//! code. Three ordered ballots race at three correct witnesses. A fourth
//! member can acknowledge everything and replay any minted lower ballot.
use std::collections::HashSet;

const BALLOTS: usize = 3;
const HONEST: usize = 3;

#[derive(Clone, Copy, Default, Hash, PartialEq, Eq)]
struct Attempt {
    // Bits record each correct witness's successful writes, even after
    // that witness has moved on. The highest bit index across *ballots*
    // with a vote from a given witness determines that witness's head.
    prepared: u8,
    accepted: u8,
    // Highest accepted ballot at the successful prepares, 1-based.
    observed: usize,
    // Ancestry as a bit set. Each proposal adds a distinct symbolic fact.
    // Zero means this ballot has not issued a proposal yet.
    history: u8,
}
type State = [Attempt; BALLOTS];

fn explore(required: u32) -> (usize, bool) {
    // The liar can always contribute one vote. Enumerate all remaining
    // successful local transitions in any order, including partial writes.
    let honest_needed = required - 1;
    let mut seen = HashSet::new();
    let mut work = vec![State::default()];
    while let Some(state) = work.pop() {
        if !seen.insert(state) {
            continue;
        }
        for (i, b) in state.iter().enumerate() {
            if b.accepted.count_ones() >= honest_needed {
                // Even a higher *unconfirmed* proposal must carry every
                // fact from any lower ballot that can obtain a quorum.
                for later in &state[i + 1..] {
                    if later.history != 0 && later.history & b.history != b.history {
                        return (seen.len(), false);
                    }
                }
            }
            for w in 0..HONEST {
                let bit = 1 << w;
                // A successful prepare reads the value that it preserves
                // atomically. Failed CAS operations have no local effect.
                if b.history == 0 && state[i..].iter().all(|a| a.prepared & bit == 0) {
                    let mut next = state;
                    next[i].prepared |= bit;
                    if let Some(parent) = state[..i].iter().rposition(|a| a.accepted & bit != 0) {
                        next[i].observed = b.observed.max(parent + 1);
                    }
                    work.push(next);
                }
                // Accept only under the same unbroken promise.
                if b.history != 0
                    && b.prepared & bit != 0
                    && b.accepted & bit == 0
                    && state[i + 1..].iter().all(|a| a.prepared & bit == 0)
                {
                    let mut next = state;
                    next[i].accepted |= bit;
                    work.push(next);
                }
            }
            if b.history == 0 && b.prepared.count_ones() >= honest_needed {
                // A liar can suppress its state, or raise the selected
                // parent to any already minted lower proposal. It cannot
                // invent a history or erase an honest observation.
                for parent in b.observed..=i {
                    let prefix = if parent == 0 {
                        0
                    } else {
                        let h = state[parent - 1].history;
                        if h == 0 {
                            continue;
                        }
                        h
                    };
                    let mut next = state;
                    next[i].history = prefix | (1 << i);
                    work.push(next);
                }
            }
        }
    }
    (seen.len(), true)
}

#[test]
fn three_ballots_preserve_all_lower_quorum_decisions() {
    let (states, safe) = explore(3);
    assert!(safe);
    println!("3 of 4 with one arbitrary voter, {states} distinct states checked");
    // Negative control. Two voters can be the liar plus disjoint honest
    // witnesses, so the same check must detect an incompatible proposal.
    assert!(!explore(2).1);
}
