use raspel::api::certify_lift;
use raspel_proof::{TemporalSession, TransitionRow, WeightedShift};

const WALLET: &str = include_str!("../../examples/lift/temporal/wallet.rpl");
const TWO: &str = include_str!("../../examples/transitions/at-least-2.ras");
const THREE: &str = include_str!("../../examples/transitions/at-least-3.ras");
const SILENT: &str = "reveal false to shop;";
const DENIED: &str = "lift limit exceeded";

fn row(lo: i64, hi: i64, choices: &[(i64, u32)]) -> TransitionRow {
    TransitionRow {
        from: vec![(lo, hi)],
        branches: choices
            .iter()
            .map(|&(by, weight)| WeightedShift {
                by: vec![by],
                weight,
            })
            .collect(),
    }
}
fn wallet() -> Vec<TransitionRow> {
    vec![row(0, 4, &[(0, 1), (1, 1)]), row(5, 5, &[(0, 2)])]
}
fn start(p: &str, kernel: &[TransitionRow], step: &str) -> Result<TemporalSession, &'static str> {
    let c = certify_lift(p, step).unwrap();
    TemporalSession::start(p, kernel, step, &c.wasm, &c.proof)
}
fn release(s: &mut TemporalSession, p: &str, step: &str) -> Result<(), &'static str> {
    let c = certify_lift(p, step).unwrap();
    s.admit(s.revision(), step, &c.wasm, &c.proof)
}

#[test]
fn two_day_wallet_keeps_prior_answers_and_rejects_tampering_atomically() {
    let mut s = start(WALLET, &wallet(), TWO).unwrap();
    assert!(s.permits_update(&[2], &[3]));
    assert!(s.permits_update(&[5], &[5]));
    assert!(!s.permits_update(&[5], &[6]));
    assert!(!s.permits_update(&[2], &[4]));
    assert!(!s.permits_update(&[], &[]));
    s.advance(0).unwrap();
    let state = (s.epoch(), s.revision(), s.regions());
    assert_eq!(release(&mut s, WALLET, THREE), Err(DENIED));
    let mut c = certify_lift(WALLET, THREE).unwrap();
    assert!(s.admit(0, THREE, &c.wasm, &c.proof).is_err());
    assert!(s.advance(0).is_err());
    assert!(s.admit(1, TWO, &c.wasm, &c.proof).is_err());
    c.wasm[0] ^= 1;
    assert!(s.admit(1, THREE, &c.wasm, &c.proof).is_err());
    c.wasm[0] ^= 1;
    c.proof.pop();
    assert!(s.admit(1, THREE, &c.wasm, &c.proof).is_err());
    assert_eq!(state, (s.epoch(), s.revision(), s.regions()));
    release(&mut s, WALLET, SILENT).unwrap();
    assert_eq!(s.revision(), 2);
    assert_eq!(release(&mut s, WALLET, THREE), Err(DENIED));
    // Same prior and kernel, but no information at epoch zero.
    let mut fresh = start(WALLET, &wallet(), SILENT).unwrap();
    fresh.advance(0).unwrap();
    release(&mut fresh, WALLET, THREE).unwrap();
}

#[test]
fn reject_incomplete_overlapping_and_illegal_kernels() {
    for rows in [
        vec![],
        vec![row(1, 5, &[(0, 1)])],
        vec![row(0, 3, &[(0, 1)]), row(3, 5, &[(0, 1)])],
        vec![row(0, 6, &[(0, 1)])],
        vec![row(0, 5, &[(0, 1), (1, 1)])],
        vec![row(0, 5, &[(0, 0)])],
        vec![row(0, 5, &[])],
        vec![row(0, 5, &[(0, u32::MAX), (0, 1)])],
        vec![row(0, 4, &[(0, 1)]), row(5, 5, &[(0, 2)])],
        vec![row(0, 5, &[(i64::MAX, 1)])],
        vec![TransitionRow {
            from: vec![(0, 5)],
            branches: vec![WeightedShift {
                by: vec![],
                weight: 1,
            }],
        }],
    ] {
        assert!(start(WALLET, &rows, TWO).is_err());
    }
    let p = format!("{WALLET} knows shop balance == 0;");
    assert_eq!(
        start(&p, &wallet(), SILENT).err(),
        Some("transition changes baseline knowledge")
    );
}

const COPY: &str = "input signal: Bool; input secret: Bool; measure uniform;
    observer shop budget 2; allow shop signal; max_lift shop 1 of secret;";
const SIGNAL: &str = "input signal: Bool; reveal signal to shop;";
fn copy_rows(into_secret: bool) -> Vec<TransitionRow> {
    let mut rows = vec![];
    for a in 0..=1 {
        for b in 0..=1 {
            // Copy one old bit and independently refresh the other.
            rows.push(TransitionRow {
                from: vec![(a, a), (b, b)],
                branches: (0..=1)
                    .map(|fresh| {
                        let next = if into_secret { (fresh, a) } else { (b, fresh) };
                        WeightedShift {
                            by: vec![next.0 - a, next.1 - b],
                            weight: 1,
                        }
                    })
                    .collect(),
            });
        }
    }
    rows
}

#[test]
fn update_can_leak_the_new_secret_without_a_release() {
    let mut s = start(COPY, &copy_rows(true), SIGNAL).unwrap();
    assert_eq!(s.advance(0), Err(DENIED));
    assert_eq!((s.epoch(), s.revision()), (0, 0));
    release(&mut s, COPY, SIGNAL).unwrap();
}

#[test]
fn fresh_secret_is_independent_but_yesterdays_is_disclosed() {
    let mut s = start(COPY, &copy_rows(false), SILENT).unwrap();
    s.advance(0).unwrap();
    assert_eq!(release(&mut s, COPY, SIGNAL), Err(DENIED));
    let p = COPY.replace(
        "max_lift shop 1",
        "retain shop 2 values of secret; max_lift shop 2",
    );
    let mut s = start(&p, &copy_rows(false), SILENT).unwrap();
    s.advance(0).unwrap();
    assert_eq!(release(&mut s, &p, SIGNAL), Err("support violation"));
}

#[test]
fn single_epoch_budget_must_still_be_charged_after_refresh() {
    let p="input b: Bool; measure uniform; observer shop budget 1; allow shop b; max_lift shop 2 of b;";
    let step = "input b: Bool; reveal b to shop;";
    let kernel = [row(0, 0, &[(0, 1), (1, 1)]), row(1, 1, &[(-1, 1), (0, 1)])];
    let mut s = start(p, &kernel, step).unwrap();
    s.advance(0).unwrap();
    assert_eq!(release(&mut s, p, step), Err("budget exceeded"));
}

#[test]
fn wide_translations_do_not_enumerate_machine_values() {
    let p = "input n: Int; measure uniform; observer shop budget 2; allow shop n < 0;
        allow shop n == 0; max_lift shop 2 of n;";
    let step = "input n: Int; reveal n < 0 to shop;";
    let kernel = [row(i64::MIN, -1, &[(1, 1)]), row(0, i64::MAX, &[(-1, 1)])];
    let mut s = start(p, &kernel, step).unwrap();
    s.advance(0).unwrap();
    assert!(s.regions() <= 6);
    assert_eq!(release(&mut s, p, step), Err(DENIED));
}

#[test]
fn independent_refresh_preserves_six_rows_across_a_billion_ticks() {
    // Each tick refreshes a fair bit. After 63 ticks there are 2^64 paths,
    // but each old epoch has only four (then, now) combinations.
    let p="input b: Bool; measure uniform; observer shop budget 1; allow shop b; max_lift shop 2 of b;";
    let kernel = [row(0, 0, &[(0, 1), (1, 1)]), row(1, 1, &[(-1, 1), (0, 1)])];
    let mut s = start(p, &kernel, SILENT).unwrap();
    for _ in 0..100 {
        s.advance(s.revision()).unwrap();
    }
    assert_eq!((s.obligations(), s.regions()), (2, 6));
    s.advance_by(100, 999_999_900).unwrap();
    assert_eq!((s.obligations(), s.regions()), (2, 6));
    assert_eq!((s.revision(), s.epoch()), (1_000_000_000, 1_000_000_000));
    release(&mut s, p, "input b: Bool; reveal b to shop;").unwrap();
}

#[test]
fn changing_weights_change_the_admission_even_with_identical_support() {
    let p="input b: Bool; measure uniform; observer shop budget 1; allow shop b; max_lift shop 3 of b;";
    for (a, b, expected) in [(2, 2, Ok(())), (3, 1, Err(DENIED))] {
        let kernel = [row(0, 0, &[(0, a), (1, b)]), row(1, 1, &[(-1, a), (0, b)])];
        let mut s = start(p, &kernel, SILENT).unwrap();
        s.advance(0).unwrap();
        assert_eq!(
            release(&mut s, p, "input b: Bool; reveal b to shop;"),
            expected
        );
    }
}

#[test]
fn pooled_transcript_includes_silence_over_epochs() {
    let p = "input a: Bool; input b: Bool; measure uniform;
        observer x budget 1; allow x a; observer y budget 1; allow y b;
        coalition c x y budget 2; allow c a; allow c b;
        max_lift c 1 of a == b;";
    let kernel = [TransitionRow {
        from: vec![(0, 1), (0, 1)],
        branches: vec![WeightedShift {
            by: vec![0, 0],
            weight: 1,
        }],
    }];
    let mut s = start(p, &kernel, "input a: Bool; reveal false to x when a;").unwrap();
    s.advance(0).unwrap();
    assert_eq!(
        release(&mut s, p, "input b: Bool; reveal b to y;"),
        Err(DENIED)
    );
}

// Independent finite reference. Every complete trajectory becomes a world.
// The weighted checker uses a different quadratic calculation of robust lift.
fn reference(days: usize, top_up: u32, cut: i32, limit: u32, eps: &str, derived: bool) -> bool {
    use raspel::api::{Verdict, WeightedSession};
    let mut paths: Vec<_> = (0..4)
        .map(|n| (vec![n], if n < 2 { 2u32 } else { 1 }))
        .collect();
    for _ in 0..days {
        paths = paths
            .into_iter()
            .flat_map(|(path, w)| {
                let last = *path.last().unwrap();
                [(last, 4 - top_up), ((last + 1).min(3), top_up)].map(|(next, q)| {
                    let mut p = path.clone();
                    p.push(next);
                    (p, w * q)
                })
            })
            .collect();
    }
    let mut text = String::from("worlds");
    for i in 0..paths.len() {
        text.push_str(&format!(" w{i}"));
    }
    text.push_str("\nweights");
    for (_, w) in &paths {
        text.push_str(&format!(" {w}"));
    }
    text.push_str("\nview trace");
    for (p, _) in &paths {
        text.push_str(&format!(
            " {}{}",
            u8::from(p[0] >= 2),
            u8::from(p[days] >= cut)
        ));
    }
    for d in 0..=days {
        text.push_str(&format!("\nview value{d}"));
        for (p, _) in &paths {
            let value = if derived { i32::from(p[d] == 2) } else { p[d] };
            text.push_str(&format!(" {value}"));
        }
    }
    text.push_str("\nobserver shop budget 2\nallow trace");
    for d in 0..=days {
        text.push_str(&format!("\nmax_lift_robust value{d} {limit} {eps}"));
    }
    WeightedSession::new(&text)
        .unwrap()
        .admit("trace", &["shop"])
        .unwrap()
        == Verdict::Verified
}

#[test]
fn exact_temporal_decisions_match_full_path_enumeration() {
    let (mut passed, mut refused) = (0, 0);
    for derived in [false, true] {
        for limit in [3, 4, 6, 8, 12, 24] {
            for eps in ["0", "1/4", "1/2"] {
                let target = if derived { "balance == 2" } else { "balance" };
                let p = format!(
                    "input balance: Int; assume balance >= 0 && balance < 4;
                    measure density if balance < 2 {{ 2 }} else {{ 1 }};
                    observer shop budget 2; allow shop balance >= 2; allow shop balance >= 3;
                    max_lift_robust shop {limit} {eps} of {target};"
                );
                let (Ok(first), Ok(next)) = (certify_lift(&p, TWO), certify_lift(&p, THREE)) else {
                    continue;
                };
                for days in [1, 2, 3] {
                    for top_up in 1..4 {
                        let kernel = [
                            row(0, 2, &[(0, 4 - top_up), (1, top_up)]),
                            row(3, 3, &[(0, 4)]),
                        ];
                        for (cut, step, cert) in [(2, TWO, &first), (3, THREE, &next)] {
                            let mut s =
                                TemporalSession::start(&p, &kernel, TWO, &first.wasm, &first.proof)
                                    .unwrap();
                            let mut batched =
                                TemporalSession::start(&p, &kernel, TWO, &first.wasm, &first.proof)
                                    .unwrap();
                            batched.advance_by(0, days as u64).unwrap();
                            for _ in 0..days {
                                s.advance(s.revision()).unwrap();
                            }
                            let expected = if reference(days, top_up, cut, limit, eps, derived) {
                                passed += 1;
                                Ok(())
                            } else {
                                refused += 1;
                                Err(DENIED)
                            };
                            assert_eq!(
                                batched.admit(batched.revision(), step, &cert.wasm, &cert.proof),
                                expected,
                                "batch days={days} top_up={top_up} cut={cut} {p}"
                            );
                            assert_eq!(
                                s.admit(s.revision(), step, &cert.wasm, &cert.proof),
                                expected,
                                "days={days} top_up={top_up} cut={cut} {p}"
                            );
                        }
                    }
                }
            }
        }
    }
    eprintln!("reference checks: {passed} approvals and {refused} refusals");
    assert_eq!((passed, refused), (356, 76));
}

#[test]
fn portable_plan_pins_kernel_schedule_and_modules_and_checks_every_prefix() {
    use raspel::api::{
        certify_temporal,
        TemporalStep::{Advance, Release},
    };
    use raspel_proof::verify_temporal;
    let kernel = wallet();
    let schedule = [Release(SILENT), Advance, Release(THREE)];
    let bundle = certify_temporal(WALLET, &kernel, &schedule).unwrap();
    let verify = |p: &[u8]| verify_temporal(WALLET, &kernel, &schedule, &bundle.modules, p);
    let mut session = verify(&bundle.proof).unwrap();
    assert_eq!((session.revision(), session.epoch()), (2, 1));
    release(&mut session, WALLET, THREE).unwrap();
    let changed = [row(0, 4, &[(0, 3), (1, 1)]), row(5, 5, &[(0, 4)])];
    assert!(verify_temporal(WALLET, &changed, &schedule, &bundle.modules, &bundle.proof).is_err());
    assert!(verify_temporal(
        WALLET,
        &kernel,
        &[Release(SILENT), Release(THREE), Advance],
        &bundle.modules,
        &bundle.proof
    )
    .is_err());
    assert!(verify_temporal(
        WALLET,
        &kernel,
        &schedule,
        &bundle.modules[..1],
        &bundle.proof
    )
    .is_err());
    let mut wrong = bundle.modules.clone();
    wrong.swap(0, 1);
    assert!(verify_temporal(WALLET, &kernel, &schedule, &wrong, &bundle.proof).is_err());
    let mut extra = bundle.proof.clone();
    extra.push(0);
    assert!(verify(&extra).is_err());
    for i in 0..bundle.proof.len() {
        assert!(verify(&bundle.proof[..i]).is_err());
    }
    assert!(certify_temporal(WALLET, &kernel, &[Advance]).is_err());
    assert!(certify_temporal(
        WALLET,
        &kernel,
        &[Release(SILENT); raspel_proof::MAX_RECORDS + 1]
    )
    .is_err());
    assert_eq!(
        certify_temporal(WALLET, &kernel, &[Release(TWO), Advance, Release(THREE)])
            .err()
            .as_deref(),
        Some(DENIED)
    );

    // Forge the same unsafe plan entirely from valid independent proofs.
    let unsafe_plan = [Release(TWO), Advance, Release(THREE)];
    let mut mixed = raspel_proof::temporal_header(&kernel, &unsafe_plan).unwrap();
    let mut modules = vec![];
    for step in unsafe_plan {
        match step {
            Advance => mixed.push(0),
            raspel_proof::TemporalStep::AdvanceBy(_)
            | raspel_proof::TemporalStep::AdvanceSelective(_)
            | raspel_proof::TemporalStep::AdvanceAdaptive(_)
            | raspel_proof::TemporalStep::AdvanceCompressed(_) => unreachable!(),
            Release(source) => {
                let c = certify_lift(WALLET, source).unwrap();
                mixed.push(1);
                mixed.extend((c.proof.len() as u32).to_le_bytes());
                mixed.extend(c.proof);
                modules.push(c.wasm);
            }
        }
    }
    assert_eq!(
        verify_temporal(WALLET, &kernel, &unsafe_plan, &modules, &mixed).err(),
        Some(DENIED)
    );
}

#[test]
fn wallet_exact_robust_boundaries_hold_on_both_days() {
    let four = include_str!("../../examples/lift/temporal/at-least-4.ras");
    for (step, bound, expected) in [
        (four, "16/3", Ok(())),
        (four, "5333/1000", Err(DENIED)),
        (THREE, "8", Ok(())),
        (THREE, "799/100", Err(DENIED)),
    ] {
        let p = WALLET.replace("16/3", bound);
        let mut s = start(&p, &wallet(), TWO).unwrap();
        s.advance(0).unwrap();
        assert_eq!(release(&mut s, &p, step), expected);
    }
}

const BIT: &str = "input b: Bool; measure uniform; observer shop budget 1;
    allow shop b; max_lift shop 2 of b;";
const BIT_RELEASE: &str = "input b: Bool; reveal b to shop;";

#[test]
fn only_epoch_zero_can_block_this_release_a_billion_ticks_later() {
    // (signal, secret) -> (signal OR secret, false). All subsequent secrets
    // are constant, yet a false signal identifies the original secret.
    let mut kernel = copy_rows(false);
    for row in &mut kernel {
        let a = row.from[0].0;
        let b = row.from[1].0;
        row.branches = vec![WeightedShift {
            by: vec![(a | b) - a, -b],
            weight: 1,
        }];
    }
    let mut s = start(COPY, &kernel, SILENT).unwrap();
    s.advance_by(0, 1_000_000_000).unwrap();
    assert_eq!(s.obligations(), 2);
    assert_eq!(release(&mut s, COPY, SIGNAL), Err(DENIED));
    assert_eq!(s.revision(), 1_000_000_000);
    release(&mut s, COPY, SILENT).unwrap();
    assert_eq!(release(&mut s, COPY, SIGNAL), Err(DENIED));
}

#[test]
fn periodic_history_and_checked_counters_survive_long_runs() {
    let flip = [row(0, 0, &[(1, 7)]), row(1, 1, &[(-1, 7)])];
    let mut s = start(BIT, &flip, BIT_RELEASE).unwrap();
    assert!(s.advance_by(0, 0).is_err());
    assert!(s.advance_by(1, 6).is_err());
    s.advance_by(0, u64::MAX - 1).unwrap();
    assert_eq!((s.obligations(), s.regions()), (2, 4));
    assert!(s.advance_by(u64::MAX - 1, 2).is_err());
    assert_eq!(s.epoch(), u64::MAX - 1);
    s.advance(s.revision()).unwrap();
    assert!(s.advance(u64::MAX).is_err());
    assert!(release(&mut s, BIT, BIT_RELEASE).is_err());
    assert_eq!((s.epoch(), s.revision()), (u64::MAX, u64::MAX));
}

#[test]
fn long_run_cannot_cross_an_unsafe_prefix_or_reset_the_budget() {
    let mut s = start(COPY, &copy_rows(true), SIGNAL).unwrap();
    assert_eq!(s.advance_by(0, 1_000_000_000), Err(DENIED));
    assert_eq!((s.epoch(), s.revision()), (0, 0));
    let refresh = [row(0, 0, &[(0, 1), (1, 1)]), row(1, 1, &[(-1, 1), (0, 1)])];
    let mut s = start(BIT, &refresh, BIT_RELEASE).unwrap();
    s.advance_by(0, 1_000_000_000).unwrap();
    assert_eq!(release(&mut s, BIT, BIT_RELEASE), Err("budget exceeded"));
}

#[test]
fn distinct_correlations_are_kept_and_precision_exhaustion_is_atomic() {
    // Uniform current marginal every time. The correlation with each old
    // bit decays but stays distinct, even though every pair has full support.
    let k = u32::MAX - 1;
    let sticky = [row(0, 0, &[(0, k), (1, 1)]), row(1, 1, &[(-1, 1), (0, k)])];
    let mut s = start(BIT, &sticky, SILENT).unwrap();
    s.advance_by(0, 70).unwrap();
    assert_eq!(s.obligations(), 71);
    let state = (s.epoch(), s.revision(), s.regions());
    assert_eq!(s.advance_by(70, 150), Err("temporal probability limit"));
    assert_eq!(state, (s.epoch(), s.revision(), s.regions()));
    s.advance(70).unwrap();
    assert_eq!(s.obligations(), 72);
}

#[test]
fn compact_wire_pins_exact_unsigned_count_and_preserves_legacy_plans() {
    use raspel::api::{
        certify_temporal,
        TemporalStep::{Advance, AdvanceBy, Release},
    };
    use raspel_proof::verify_temporal;
    let kernel = [row(0, 1, &[(0, 1)])];
    let schedule = [Release(SILENT), AdvanceBy(u64::MAX)];
    let bundle = certify_temporal(BIT, &kernel, &schedule).unwrap();
    let verify = |proof: &[u8]| verify_temporal(BIT, &kernel, &schedule, &bundle.modules, proof);
    assert_eq!(verify(&bundle.proof).unwrap().epoch(), u64::MAX);
    let mut proof = bundle.proof;
    assert_eq!(&proof[..5], b"RSPT\x02");
    proof[4] = 1;
    assert!(verify(&proof).is_err());
    proof[4] = 2;
    *proof.last_mut().unwrap() ^= 1;
    assert!(verify(&proof).is_err());
    proof.pop();
    assert!(verify(&proof).is_err());
    for count in [0, 1] {
        assert!(certify_temporal(BIT, &kernel, &[Release(SILENT), AdvanceBy(count)]).is_err());
    }
    assert!(certify_temporal(
        BIT,
        &kernel,
        &[Release(SILENT), AdvanceBy(u64::MAX), Advance]
    )
    .is_err());
    for len in [64, 65, 257] {
        let mut steps = vec![Advance; len];
        steps[0] = Release(SILENT);
        let b = certify_temporal(BIT, &kernel, &steps).unwrap();
        assert_eq!(b.proof[4], if len == 64 { 1 } else { 2 });
        assert_eq!(
            verify_temporal(BIT, &kernel, &steps, &b.modules, &b.proof)
                .unwrap()
                .epoch(),
            (len - 1) as u64
        );
    }
}

#[test]
fn cycle_tail_changes_the_robust_release_decision() {
    // Rotate six equally likely balances. Repeating the threshold after a
    // multiple of six ticks is redundant. One extra tick splits off a singleton.
    let rotate = [row(0, 4, &[(1, 3)]), row(5, 5, &[(-5, 3)])];
    for offset in 0..6 {
        let mut short = start(WALLET, &rotate, TWO).unwrap();
        for _ in 0..(6 + offset) {
            short.advance(short.revision()).unwrap();
        }
        let expected = release(&mut short, WALLET, TWO);
        assert_eq!(
            expected,
            if matches!(offset, 1 | 5) {
                Err(DENIED)
            } else {
                Ok(())
            }
        );
        let mut long = start(WALLET, &rotate, TWO).unwrap();
        long.advance_by(0, 6_000_000_000 + offset).unwrap();
        assert_eq!(release(&mut long, WALLET, TWO), expected);
    }
}

#[test]
fn compact_records_share_the_plan_evaluation_budget() {
    use raspel::api::{
        certify_temporal,
        TemporalStep::{AdvanceBy, Release},
    };
    // A period-two signal needs both ticks evaluated in every separate run.
    let flip = [row(0, 0, &[(1, 1)]), row(1, 1, &[(-1, 1)])];
    let mut steps = vec![AdvanceBy(2); 2049];
    steps[0] = Release(BIT_RELEASE);
    assert!(certify_temporal(BIT, &flip, &steps).is_ok());
    steps.push(AdvanceBy(2));
    assert_eq!(
        certify_temporal(BIT, &flip, &steps)
            .err()
            .unwrap()
            .to_string(),
        "temporal probability limit"
    );
}
