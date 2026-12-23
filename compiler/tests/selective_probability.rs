#[path = "../examples/refinement/model.rs"]
mod model;
use model::{kernel, policy, MATCH, SIGNAL, SILENT};
use raspel::api::{
    certify_lift, certify_temporal,
    TemporalStep::{AdvanceAdaptive, AdvanceCompressed, AdvanceSelective, Release},
};
use raspel_proof::{verify_temporal, TemporalSession};

const DENIED: &str = "lift limit exceeded";

fn start(p: &str) -> TemporalSession {
    let c = certify_lift(p, SILENT).unwrap();
    TemporalSession::start(p, &kernel(), SILENT, &c.wasm, &c.proof).unwrap()
}

fn release(s: &mut TemporalSession, p: &str, src: &str) -> Result<(), &'static str> {
    let c = certify_lift(p, src).unwrap();
    s.admit(s.revision(), src, &c.wasm, &c.proof)
}

#[test]
fn reuse_passed_groups_across_both_queries_and_sliding_windows() {
    let p = policy("33/32");
    for batches in [vec![1_000_000_000], vec![70], vec![36, 34], vec![1; 70]] {
        let mut v4 = start(&p);
        let mut v5 = start(&p);
        for n in batches {
            v4.advance_adaptive(v4.revision(), n).unwrap();
            v5.advance_selective(v5.revision(), n).unwrap();
        }
        for (source, depth) in [(SIGNAL, 2), (MATCH, 4)] {
            release(&mut v4, &p, source).unwrap();
            release(&mut v5, &p, source).unwrap();
            assert_eq!(v5.refined_ticks(), depth);
            assert_eq!(v5.revision(), v4.revision());
            assert_eq!(v5.epoch(), v4.epoch());
            assert!(v5.reused_obligations() > 0);
            assert!(v5.last_admission_work() < v4.last_admission_work());
        }
        v5.advance_selective(v5.revision(), 1).unwrap();
        assert_eq!(release(&mut v5, &p, SIGNAL), Err("budget exceeded"));
    }
}

#[test]
fn the_first_successful_projection_cannot_override_a_stricter_coalition() {
    let p = format!(
        "{} observer cafe budget 1; allow cafe signal;
        coalition both shop cafe budget 2; allow both signal;
        max_lift both 65/64 of secret;",
        policy("33/32")
    );
    // Coarse 9/8 fails both. At tick three the first rule passes
    // exactly at 33/32. The coalition still fails until tick four.
    let mut s = start(&p);
    s.advance_selective(0, 3).unwrap();
    assert_eq!(release(&mut s, &p, SIGNAL), Err(DENIED));
    assert_eq!(
        (s.revision(), s.refined_ticks(), s.last_admission_work()),
        (3, 0, 0)
    );
    s.advance_selective(3, 1).unwrap();
    release(&mut s, &p, SIGNAL).unwrap();
    assert_eq!((s.epoch(), s.revision()), (4, 5));
}

#[test]
fn paired_answers_block_in_both_orders_and_do_not_consume_a_revision() {
    let p = policy("33/32");
    for (first, second) in [(SIGNAL, MATCH), (MATCH, SIGNAL)] {
        for n in [3, 4, 5] {
            let mut s = start(&p);
            s.advance_selective(0, n).unwrap();
            release(&mut s, &p, first).unwrap();
            let before = (
                s.revision(),
                s.refined_ticks(),
                s.last_admission_work(),
                s.reused_obligations(),
            );
            if n < 5 {
                assert_eq!(release(&mut s, &p, second), Err(DENIED));
                assert_eq!(
                    (
                        s.revision(),
                        s.refined_ticks(),
                        s.last_admission_work(),
                        s.reused_obligations()
                    ),
                    before
                );
                release(&mut s, &p, first).unwrap();
            } else {
                release(&mut s, &p, second).unwrap();
            }
            assert_eq!(s.revision(), n + 2);
        }
    }
}

#[test]
fn old_loss_and_unverified_inputs_never_authorize_a_release() {
    let p = policy("33/32");
    let mut s = start(&p);
    s.advance_compressed(0, 2).unwrap();
    s.advance_selective(2, 1).unwrap();
    assert_eq!(
        release(&mut s, &p, SIGNAL),
        Err("adaptive lift bound inconclusive")
    );
    let c = certify_lift(&p, SIGNAL).unwrap();
    assert_eq!(
        s.admit(2, SIGNAL, &c.wasm, &c.proof),
        Err("stale temporal revision")
    );
    assert!(s.admit(3, SIGNAL, &c.wasm, &c.proof[1..]).is_err());
    assert!(s.advance_selective(3, u64::MAX).is_err());
    assert!(s.advance_selective(3, 0).is_err());
    assert_eq!(s.revision(), 3);
    s.advance_selective(3, 1).unwrap();
    release(&mut s, &p, SIGNAL).unwrap();
}

#[test]
fn v5_pins_mode_count_version_and_older_modes_in_mixed_schedules() {
    let p = policy("33/32");
    let k = kernel();
    let steps = [Release(SILENT), AdvanceSelective(3), Release(SIGNAL)];
    let b = certify_temporal(&p, &k, &steps).unwrap();
    let verify = |bytes: &[u8]| verify_temporal(&p, &k, &steps, &b.modules, bytes);
    assert_eq!(verify(&b.proof).unwrap().refined_ticks(), 2);
    assert_eq!(&b.proof[..5], b"RSPT\x05");
    let i = raspel_proof::temporal_header(&k, &steps).unwrap().len();
    let tag = i + 5 + u32::from_le_bytes(b.proof[i + 1..i + 5].try_into().unwrap()) as usize;
    for at in [4, tag, tag + 1] {
        let mut bytes = b.proof.clone();
        bytes[at] ^= 1;
        assert!(verify(&bytes).is_err());
    }
    for step in [
        AdvanceAdaptive(3),
        AdvanceCompressed(3),
        AdvanceSelective(4),
    ] {
        assert!(verify_temporal(
            &p,
            &k,
            &[Release(SILENT), step, Release(SIGNAL)],
            &b.modules,
            &b.proof
        )
        .is_err());
    }
    assert!(certify_temporal(&p, &k, &[Release(SILENT), AdvanceSelective(0)]).is_err());
    let mixed = [
        Release(SILENT),
        AdvanceSelective(3),
        AdvanceAdaptive(1),
        AdvanceCompressed(1),
    ];
    assert_eq!(certify_temporal(&p, &k, &mixed).unwrap().proof[4], 5);
}

#[test]
fn a_later_robust_rule_and_a_derived_target_match_exact_history() {
    let mut outcomes = [0; 3];
    for eps in ["1/200", "1/100", "1/50"] {
        for limit in ["33/32", "17/16", "9/8"] {
            let p = format!(
                "{} max_lift_robust shop {limit} {eps} of secret == false;",
                policy("2")
            );
            let c = certify_lift(&p, SIGNAL).unwrap();
            for n in [2, 3, 4, 6] {
                let mut exact = start(&p);
                let mut selected = start(&p);
                exact.advance_by(0, n).unwrap();
                selected.advance_selective(0, n).unwrap();
                let expect = exact.admit(n, SIGNAL, &c.wasm, &c.proof);
                let result = selected.admit(n, SIGNAL, &c.wasm, &c.proof);
                assert_eq!(result, expect, "{p}, n={n}");
                outcomes[match result {
                    Ok(()) if selected.reused_obligations() > 0 => 0,
                    Ok(()) => 1,
                    Err(DENIED) => 2,
                    Err(e) => panic!("unexpected error {e}"),
                }] += 1;
            }
        }
    }
    eprintln!("robust second rule [refined, direct, denied] {outcomes:?}");
    assert_eq!(outcomes, [26, 0, 10]);
}
