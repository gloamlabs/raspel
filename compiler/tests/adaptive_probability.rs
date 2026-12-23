#[path = "../examples/refinement/model.rs"]
mod model;
use model::{kernel, policy, MATCH, SIGNAL, SILENT};
use raspel::api::{
    certify_lift, certify_temporal,
    TemporalStep::{AdvanceAdaptive, AdvanceCompressed, Release},
};
use raspel_proof::{verify_temporal, TemporalSession};
const DENIED: &str = "lift limit exceeded";

fn start(p: &str) -> TemporalSession {
    let c = certify_lift(p, SILENT).unwrap();
    TemporalSession::start(p, &kernel(), SILENT, &c.wasm, &c.proof).unwrap()
}

fn release(s: &mut TemporalSession, p: &str, source: &str) -> Result<(), &'static str> {
    let c = certify_lift(p, source).unwrap();
    s.admit(s.revision(), source, &c.wasm, &c.proof)
}

#[test]
fn adapt_only_as_far_as_the_actual_release_needs() {
    let p = policy("33/32");
    let mut s = start(&p);
    s.advance_adaptive(0, 1_000_000_000).unwrap();
    assert!(s.is_conservative());
    release(&mut s, &p, SILENT).unwrap();
    assert_eq!(s.refined_ticks(), 0);
    release(&mut s, &p, SIGNAL).unwrap();
    assert_eq!(s.refined_ticks(), 2);
    assert!(s.is_conservative());
    // The joint answer is more revealing. Replay must include the first
    // successful answer and keep the revision independent of retry count.
    release(&mut s, &p, MATCH).unwrap();
    assert_eq!(s.refined_ticks(), 4);
    assert_eq!((s.epoch(), s.revision()), (1_000_000_000, 1_000_000_003));
    s.advance(1_000_000_003).unwrap();
    assert_eq!(s.refined_ticks(), 0);
    assert_eq!(release(&mut s, &p, SIGNAL), Err("budget exceeded"));
}

#[test]
fn refusal_keeps_history_and_another_tick_can_make_the_same_query_safe() {
    let p = policy("33/32");
    let mut s = start(&p);
    s.advance_adaptive(0, 2).unwrap();
    let before = (
        s.revision(),
        s.regions(),
        s.is_conservative(),
        s.refined_ticks(),
    );
    assert_eq!(release(&mut s, &p, SIGNAL), Err(DENIED));
    let mut c = certify_lift(&p, SIGNAL).unwrap();
    assert_eq!(
        s.admit(1, SIGNAL, &c.wasm, &c.proof),
        Err("stale temporal revision")
    );
    c.proof.pop();
    assert!(s.admit(2, SIGNAL, &c.wasm, &c.proof).is_err());
    assert!(s.advance_adaptive(2, 0).is_err());
    assert!(s.advance_adaptive(2, u64::MAX).is_err());
    assert_eq!(
        before,
        (
            s.revision(),
            s.regions(),
            s.is_conservative(),
            s.refined_ticks()
        )
    );
    s.advance_adaptive(2, 1).unwrap();
    release(&mut s, &p, SIGNAL).unwrap();
    assert_eq!((s.refined_ticks(), s.revision(), s.epoch()), (2, 4, 3));
    assert!(!s.is_conservative());
}

#[test]
fn pinned_v4_rejects_changed_precision_count_and_tag() {
    let p = policy("33/32");
    let k = kernel();
    let steps = [Release(SILENT), AdvanceAdaptive(3), Release(SIGNAL)];
    let b = certify_temporal(&p, &k, &steps).unwrap();
    let verify = |proof: &[u8]| verify_temporal(&p, &k, &steps, &b.modules, proof);
    assert_eq!(verify(&b.proof).unwrap().refined_ticks(), 2);
    assert_eq!(&b.proof[..5], b"RSPT\x04");
    let v3 = [Release(SILENT), AdvanceCompressed(3), Release(SIGNAL)];
    assert!(certify_temporal(&p, &k, &v3).is_err());
    assert!(verify_temporal(&p, &k, &v3, &b.modules, &b.proof).is_err());
    let i = raspel_proof::temporal_header(&k, &steps).unwrap().len();
    let tag = i + 5 + u32::from_le_bytes(b.proof[i + 1..i + 5].try_into().unwrap()) as usize;
    assert_eq!(b.proof[tag], 4);
    for pos in [4, tag, tag + 1] {
        let mut tampered = b.proof.clone();
        tampered[pos] ^= 1;
        assert!(verify(&tampered).is_err());
    }
    assert!(certify_temporal(&p, &k, &[Release(SILENT), AdvanceAdaptive(0)]).is_err());
}

#[test]
fn sliding_checkpoint_and_one_batch_keep_the_same_prior() {
    let p = policy("257/256");
    for batches in [vec![70], vec![64, 6], vec![35, 35], vec![1; 70]] {
        let mut s = start(&p);
        for ticks in batches {
            s.advance_adaptive(s.revision(), ticks).unwrap();
        }
        release(&mut s, &p, SIGNAL).unwrap();
        assert_eq!((s.refined_ticks(), s.epoch(), s.revision()), (8, 70, 71));
    }
}

// The initial secret is correlated with memory by 1/2. After n ticks
// the signal has correlation (1/2)*(1/2)^(n-1)*(1/4) with that secret.
// Every other secret is independent. This gives a closed-form oracle.
#[test]
fn compare_modes_against_analytic_lift_at_64_boundaries() {
    let mut outcomes = [[0; 4]; 4];
    for threshold in 1..=8 {
        let denominator = 1u32 << (threshold + 2);
        let p = policy(&format!("{}/{}", denominator + 1, denominator));
        for n in 1..=8 {
            let safe = n >= threshold;
            for (mode, counts) in outcomes.iter_mut().enumerate() {
                let mut s = start(&p);
                match mode {
                    0 => s.advance_by(0, n),
                    1 => s.advance_compressed(0, n),
                    2 => s.advance_adaptive(0, n),
                    _ => s.advance_selective(0, n),
                }
                .unwrap();
                let verdict = release(&mut s, &p, SIGNAL);
                let index = match (safe, verdict) {
                    (true, Ok(())) => 0,
                    (true, Err(DENIED)) => 1,
                    (false, Err(DENIED)) => 2,
                    (false, Ok(())) => 3,
                    (_, Err(e)) => panic!("unexpected verifier error {e}"),
                };
                counts[index] += 1;
            }
        }
    }
    eprintln!("[safe, false refusal, unsafe blocked, unsafe allowed] {outcomes:?}");
    assert_eq!(
        outcomes,
        [
            [36, 0, 28, 0],
            [8, 28, 28, 0],
            [36, 0, 28, 0],
            [36, 0, 28, 0]
        ]
    );
}

#[test]
fn a_release_before_an_adaptive_run_is_never_forgotten() {
    let p = "input b: Bool; measure uniform; observer shop budget 1;
        allow shop b; max_lift shop 2 of b;";
    let src = "input b: Bool; reveal b to shop;";
    let k = [0, 1].map(|x| raspel_proof::TransitionRow {
        from: vec![(x, x)],
        branches: [0, 1]
            .map(|y| raspel_proof::WeightedShift {
                by: vec![y - x],
                weight: 1,
            })
            .into(),
    });
    let c = certify_lift(p, src).unwrap();
    let mut s = TemporalSession::start(p, &k, src, &c.wasm, &c.proof).unwrap();
    s.advance_adaptive(0, 1_000_000_000).unwrap();
    let before = (s.revision(), s.epoch(), s.regions());
    assert_eq!(release(&mut s, p, src), Err("budget exceeded"));
    assert_eq!(before, (s.revision(), s.epoch(), s.regions()));
    assert_eq!(s.refined_ticks(), 0);
}

#[test]
fn a_checkpoint_that_was_already_lossy_can_remain_inconclusive() {
    let p = policy("33/32");
    let mut s = start(&p);
    s.advance_compressed(0, 2).unwrap();
    s.advance_adaptive(2, 1).unwrap();
    // The first call discarded precision before there was a replay window.
    // One exact tick from that checkpoint can only prove 17/16.
    assert_eq!(
        release(&mut s, &p, SIGNAL),
        Err("adaptive lift bound inconclusive")
    );
    assert_eq!((s.revision(), s.epoch(), s.refined_ticks()), (3, 3, 0));
    s.advance_adaptive(3, 1).unwrap();
    release(&mut s, &p, SIGNAL).unwrap();
    assert_eq!((s.refined_ticks(), s.revision()), (2, 5));
    assert!(s.is_conservative());
}

#[test]
fn individually_safe_answers_can_still_be_unsafe_together_on_replay() {
    let p = policy("33/32");
    // MATCH alone is independent of the initial secret. With SIGNAL it
    // determines both X and M. Their joint lift is 1 + 3 / 2^(n+2).
    for (first, second) in [(SIGNAL, MATCH), (MATCH, SIGNAL)] {
        for n in [3, 4, 5] {
            let mut s = start(&p);
            s.advance_adaptive(0, n).unwrap();
            release(&mut s, &p, first).unwrap();
            let before = (s.revision(), s.regions(), s.refined_ticks());
            if n < 5 {
                assert_eq!(release(&mut s, &p, second), Err(DENIED));
                assert_eq!((s.revision(), s.regions(), s.refined_ticks()), before);
                // A failed retry cannot consume the remaining disclosure budget.
                release(&mut s, &p, first).unwrap();
            } else {
                release(&mut s, &p, second).unwrap();
            }
            assert_eq!(s.revision(), n + 2);
        }
    }
}
