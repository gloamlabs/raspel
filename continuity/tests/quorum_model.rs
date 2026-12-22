//! Bounded check of the ordering argument in QUORUM.md. This is an
//! independent abstraction, not an execution of crypto, SQLite or network
//! code. Three ordered ballots race. All faulty members can acknowledge
//! everything and replay any minted lower ballot.
use std::collections::HashSet;

const BALLOTS: usize = 3;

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

// A witness is identified by its entire vector of votes (one ternary
// digit per ballot). Permute whole columns only. Sorting individual ballot
// masks would erase the intersections that the model needs to check.
fn columns<const H: usize>(state: &State) -> [u8; H] {
    std::array::from_fn(|w| {
        state.iter().fold(0, |code, b| {
            let vote = ((b.prepared >> w) & 1) + ((b.accepted >> w) & 1);
            3 * code + vote
        })
    })
}

// H! permutations, divided by the multiplicities of indistinguishable
// columns. The same permutation applies across every ballot.
fn orbit_size(witnesses: &[u8]) -> usize {
    let factorial = |n: usize| (1..=n).product::<usize>();
    factorial(witnesses.len())
        / witnesses
            .chunk_by(|a, b| a == b)
            .map(|group| factorial(group.len()))
            .product::<usize>()
}

// Return (explored classes, represented labeled states) or None on a fork.
fn explore<const H: usize>(prepare: u32, accept: u32, symmetric: bool) -> Option<(usize, usize)> {
    search::<H, false>(prepare, accept, symmetric)
}

fn search<const H: usize, const LATE: bool>(
    prepare: u32,
    accept: u32,
    symmetric: bool,
) -> Option<(usize, usize)> {
    // Each arbitrary member can always vote in both phases. The two
    // arguments are the remaining required votes from correct witnesses.
    // H is bounded by the u8 masks. Three ternary digits fit in a byte.
    assert!(H <= 8 && BALLOTS == 3);
    let mut seen = HashSet::new();
    let mut work = vec![State::default()];
    while let Some(state) = work.pop() {
        let mut witnesses = columns::<H>(&state);
        if symmetric {
            witnesses.sort_unstable();
        }
        let proposal_data = state.map(|b| (b.observed as u8, b.history));
        if !seen.insert((witnesses, proposal_data)) {
            continue;
        }
        for (i, b) in state.iter().enumerate() {
            if b.accepted.count_ones() >= accept {
                // Even a higher *unconfirmed* proposal must carry every
                // fact from any lower ballot that can obtain a quorum.
                for later in &state[i + 1..] {
                    if later.history != 0 && later.history & b.history != b.history {
                        return None;
                    }
                }
            }
            for w in 0..H {
                let bit = 1 << w;
                // A successful prepare reads the value that it preserves
                // atomically. Failed CAS operations have no local effect.
                // A spare may promise after the first quorum froze the proposal.
                // In that case its predecessor cannot influence adoption again.
                if (LATE || b.history == 0) && state[i..].iter().all(|a| a.prepared & bit == 0) {
                    let mut next = state;
                    next[i].prepared |= bit;
                    if let Some(parent) = state[..i].iter().rposition(|a| a.accepted & bit != 0) {
                        if b.history == 0 {
                            next[i].observed = b.observed.max(parent + 1);
                        }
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
            if b.history == 0 && b.prepared.count_ones() >= prepare {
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
    let labeled = if symmetric {
        seen.iter().map(|(columns, _)| orbit_size(columns)).sum()
    } else {
        seen.len()
    };
    Some((seen.len(), labeled))
}

#[test]
fn three_ballots_preserve_all_lower_quorum_decisions() {
    // 3 of 4 with one arbitrary member. Keep the full labeled search
    // as an independent cross-check on the state reduction.
    let (_, labeled) = explore::<3>(2, 2, false).expect("fork with three votes");
    assert_eq!(labeled, 31_308);
    assert_eq!(explore::<3>(2, 2, true), Some((5_965, labeled)));
    println!("3 of 4, 5965 classes representing {labeled} labeled states");
    assert!(explore::<3>(1, 2, true).is_none());
    assert!(explore::<3>(2, 1, true).is_none());
}

#[test]
fn two_arbitrary_voters_require_five_votes_in_each_phase() {
    // 5 of 7 with two arbitrary members. Each phase needs three correct
    // votes. Lowering either threshold to four destroys intersection.
    let (classes, labeled) = explore::<5>(3, 3, true).expect("fork with five votes");
    assert_eq!((classes, labeled), (182_881, 14_828_160));
    println!("5 of 7, {classes} classes representing {labeled} labeled states");
    assert!(explore::<5>(2, 3, true).is_none());
    assert!(explore::<5>(3, 2, true).is_none());
}

#[test]
fn fast_frozen_proposals_survive_late_promises_and_different_accept_sets() {
    let (_, raw) = search::<3, true>(2, 2, false).expect("fork with a late promise");
    let (classes, labeled) = search::<3, true>(2, 2, true).unwrap();
    assert_eq!(raw, labeled);
    assert_eq!((classes, labeled), (8_485, 45_420));
    println!("3 of 4 with late promises, {classes} classes representing {labeled} labeled states");
    assert!(search::<3, true>(1, 2, true).is_none());
    assert!(search::<3, true>(2, 1, true).is_none());
    let (classes, labeled) =
        search::<5, true>(3, 3, true).expect("fork with two arbitrary members");
    assert_eq!((classes, labeled), (352_577, 29_688_320));
    println!("5 of 7 with late promises, {classes} classes representing {labeled} labeled states");
    assert!(search::<5, true>(2, 3, true).is_none());
    assert!(search::<5, true>(3, 2, true).is_none());
}
