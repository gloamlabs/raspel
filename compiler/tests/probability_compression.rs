use raspel::api::{
    certify_lift, certify_temporal,
    TemporalStep::{AdvanceBy, AdvanceCompressed, Release},
};
use raspel_proof::{verify_temporal, TemporalSession, TransitionRow, WeightedShift};

const BIT: &str = "input b: Bool; measure uniform; observer shop budget 1;
    allow shop b; max_lift_robust shop 8/3 1/4 of b;";
const SILENT: &str = "reveal false to shop;";
const SHOW: &str = "input b: Bool; reveal b to shop;";

fn sticky(stay: u32, flip: u32) -> [TransitionRow; 2] {
    [0, 1].map(|x| TransitionRow {
        from: vec![(x, x)],
        branches: vec![
            WeightedShift {
                by: vec![0],
                weight: stay,
            },
            WeightedShift {
                by: vec![1 - 2 * x],
                weight: flip,
            },
        ],
    })
}

fn start(policy: &str, kernel: &[TransitionRow]) -> TemporalSession {
    let c = certify_lift(policy, SILENT).unwrap();
    TemporalSession::start(policy, kernel, SILENT, &c.wasm, &c.proof).unwrap()
}

#[test]
fn decaying_correlations_fit_in_ten_rows_without_rounding() {
    let k = sticky(u32::MAX - 1, 1);
    let mut s = start(BIT, &k);
    s.advance_compressed(0, 1_000_000_000).unwrap();
    assert!(s.is_conservative());
    assert_eq!(
        (s.obligations(), s.regions(), s.epoch()),
        (3, 10, 1_000_000_000)
    );
    let c = certify_lift(BIT, SHOW).unwrap();
    s.admit(s.revision(), SHOW, &c.wasm, &c.proof).unwrap();
    s.advance(s.revision()).unwrap();
    assert!(s.is_conservative());
    assert_eq!(
        s.admit(s.revision(), SHOW, &c.wasm, &c.proof),
        Err("budget exceeded")
    );
}

#[test]
fn v3_pins_compression_mode_and_run_length() {
    let k = sticky(3, 1);
    let steps = [
        Release(SILENT),
        AdvanceCompressed(1_000_000_000),
        AdvanceBy(2),
        Release(SHOW),
    ];
    let plan = certify_temporal(BIT, &k, &steps).unwrap();
    let verify = |p: &[u8]| verify_temporal(BIT, &k, &steps, &plan.modules, p);
    assert_eq!(&plan.proof[..5], b"RSPT\x03");
    let s = verify(&plan.proof).unwrap();
    assert_eq!((s.epoch(), s.revision()), (1_000_000_002, 1_000_000_003));
    assert!(s.is_conservative());
    let mut exact = steps;
    exact[1] = AdvanceBy(1_000_000_000);
    assert!(verify_temporal(BIT, &k, &exact, &plan.modules, &plan.proof).is_err());
    let mut proof = plan.proof;
    proof[4] = 2;
    assert!(verify(&proof).is_err());
    proof[4] = 3;
    let frame = raspel_proof::temporal_header(&k, &steps).unwrap().len();
    let tag =
        frame + 5 + u32::from_le_bytes(proof[frame + 1..frame + 5].try_into().unwrap()) as usize;
    assert_eq!(proof[tag], 3);
    proof[tag] = 2;
    assert!(verify(&proof).is_err());
    proof[tag] = 3;
    proof[tag + 1] ^= 1;
    assert!(verify(&proof).is_err());
    assert!(certify_temporal(BIT, &k, &[Release(SILENT), AdvanceCompressed(0)]).is_err());
}

#[test]
fn no_segment_keeps_the_exact_tables_and_limits_are_atomic() {
    let k = sticky(1, u32::MAX - 1);
    let mut s = start(BIT, &k);
    assert!(s.advance_compressed(0, 0).is_err());
    assert!(s.advance_compressed(1, 2).is_err());
    s.advance_compressed(0, 8).unwrap();
    assert!(!s.is_conservative());
    assert_eq!(s.obligations(), 9);
    let before = (s.revision(), s.epoch(), s.regions());
    assert_eq!(
        s.advance_compressed(8, u64::MAX),
        Err("temporal probability limit")
    );
    assert_eq!(before, (s.revision(), s.epoch(), s.regions()));
}

const SIGNAL: &str = "input signal: Bool; reveal signal to shop;";

// The new signal is correlated with the previous secret. All four current
// states stay equiprobable. For k >= 1, K^k = U + (K-U) / 4^(k-1).
fn signal_kernel() -> Vec<TransitionRow> {
    let states = [(0, 0), (0, 1), (1, 0), (1, 1)];
    states
        .map(|(a, b)| TransitionRow {
            from: vec![(a, a), (b, b)],
            branches: states
                .map(|(x, y)| WeightedShift {
                    by: vec![x - a, y - b],
                    weight: (4 + (2 * b - 1) * ((2 * x - 1) + (2 * y - 1))) as u32,
                })
                .into(),
        })
        .into()
}

#[test]
fn an_allowed_signal_still_leaks_a_past_secret_after_compression() {
    let k = signal_kernel();
    for (limit, allowed) in [("1", false), ("1249/1000", false), ("5/4", true)] {
        let policy = format!(
            "input signal: Bool; input secret: Bool; measure uniform;
            observer shop budget 2; allow shop signal; max_lift shop {limit} of secret;"
        );
        let c = certify_lift(&policy, SIGNAL).unwrap();
        let mut s = start(&policy, &k);
        s.advance_compressed(0, 1_000_000_000).unwrap();
        assert!(s.is_conservative());
        let result = s.admit(s.revision(), SIGNAL, &c.wasm, &c.proof);
        assert_eq!(
            result,
            if allowed {
                Ok(())
            } else {
                Err("lift limit exceeded")
            }
        );
        assert_eq!(s.revision(), 1_000_000_000 + u64::from(allowed));
    }
}

// Independent finite-world oracle. The verifier receives only a policy,
// kernel and programs. The oracle enumerates all 4^3 complete paths.
fn enumerate(k: &[TransitionRow], limit: &str, epsilon: &str) -> bool {
    use raspel::api::{Verdict, WeightedSession};
    use std::fmt::Write;
    let mut text = String::from("worlds");
    let mut paths = vec![];
    for a in 0..4 {
        for b in 0..4 {
            for c in 0..4 {
                write!(text, " w{a}{b}{c}").unwrap();
                paths.push([a, b, c]);
            }
        }
    }
    text.push_str("\nweights");
    for &[a, b, c] in &paths {
        write!(
            text,
            " {}",
            k[a].branches[b].weight * k[b].branches[c].weight
        )
        .unwrap();
    }
    text.push_str("\nview trace");
    for p in &paths {
        write!(text, " {}", p[2] / 2).unwrap();
    }
    for i in 0..3 {
        write!(text, "\nview secret{i}").unwrap();
        for p in &paths {
            write!(text, " {}", p[i] % 2).unwrap();
        }
    }
    text.push_str("\nobserver shop budget 1\nallow trace");
    for i in 0..3 {
        write!(text, "\nmax_lift_robust secret{i} {limit} {epsilon}").unwrap();
    }
    WeightedSession::new(&text)
        .unwrap()
        .admit("trace", &["shop"])
        .unwrap()
        == Verdict::Verified
}

#[test]
fn compressed_robust_decisions_match_complete_path_enumeration() {
    let (mut yes, mut no) = (0, 0);
    for epsilon in ["0", "1/10", "1/4", "1/2"] {
        for limit in ["1", "9/8", "5/4", "3/2", "5/3", "2", "3", "4"] {
            let p=format!("input signal: Bool; input secret: Bool; measure uniform;
                observer shop budget 1; allow shop signal; max_lift_robust shop {limit} {epsilon} of secret;");
            // As for ordinary temporal plans, the release must first have
            // a valid independent certificate under the initial policy.
            let Ok(c) = certify_lift(&p, SIGNAL) else {
                continue;
            };
            for signal in [-3, -1, 1, 2, 3] {
                for retention in [1, 3] {
                    let mut k = signal_kernel();
                    for row in &mut k {
                        let sign = 2 * row.from[1].0 - 1;
                        for (index, branch) in row.branches.iter_mut().enumerate() {
                            let x = index as i64 / 2;
                            let y = index as i64 % 2;
                            branch.weight = (8 + sign
                                * (signal * (2 * x - 1) + retention * (2 * y - 1)))
                                as u32;
                        }
                    }
                    let expected = if enumerate(&k, limit, epsilon) {
                        yes += 1;
                        Ok(())
                    } else {
                        no += 1;
                        Err("lift limit exceeded")
                    };
                    let mut exact = start(&p, &k);
                    exact.advance_by(0, 2).unwrap();
                    assert_eq!(exact.admit(2, SIGNAL, &c.wasm, &c.proof), expected);
                    let mut adaptive = start(&p, &k);
                    adaptive.advance_adaptive(0, 2).unwrap();
                    assert_eq!(adaptive.admit(2, SIGNAL, &c.wasm, &c.proof), expected);
                    let mut selective = start(&p, &k);
                    selective.advance_selective(0, 2).unwrap();
                    assert_eq!(selective.admit(2, SIGNAL, &c.wasm, &c.proof), expected);
                    let mut compressed = start(&p, &k);
                    compressed.advance_compressed(0, 2).unwrap();
                    assert!(compressed.is_conservative());
                    assert_eq!(
                        compressed.admit(2, SIGNAL, &c.wasm, &c.proof),
                        expected,
                        "{p} signal {signal} retention {retention}"
                    );
                }
            }
        }
    }
    eprintln!("oracle approvals {yes}, denials {no}");
    assert_eq!((yes, no), (170, 60));
}

#[test]
fn conservative_history_can_refuse_a_safe_query() {
    // The active flag gates the correlation. It is true with probability
    // 3/4 initially and 1/2 after either update. At t=2 the strongest real
    // lift is 9/8 (t=1), while the retained t=0 endpoint permits 19/16.
    let policy = "input signal: Bool; input secret: Bool; input active: Bool;
        measure density if active { 3 } else { 1 };
        observer shop budget 1; allow shop signal; max_lift shop 9/8 of secret;";
    let states = (0..8)
        .map(|i| (i / 4, (i / 2) % 2, i % 2))
        .collect::<Vec<_>>();
    let k = states
        .iter()
        .map(|&(a, b, c)| TransitionRow {
            from: vec![(a, a), (b, b), (c, c)],
            branches: states
                .iter()
                .map(|&(x, y, z)| WeightedShift {
                    by: vec![x - a, y - b, z - c],
                    weight: (4 + c * (2 * b - 1) * ((2 * x - 1) + (2 * y - 1))) as u32,
                })
                .collect(),
        })
        .collect::<Vec<_>>();
    let cert = certify_lift(policy, SIGNAL).unwrap();
    let mut exact = start(policy, &k);
    exact.advance_by(0, 2).unwrap();
    exact.admit(2, SIGNAL, &cert.wasm, &cert.proof).unwrap();
    let mut adaptive = start(policy, &k);
    adaptive.advance_adaptive(0, 2).unwrap();
    assert!(adaptive.is_conservative());
    adaptive.admit(2, SIGNAL, &cert.wasm, &cert.proof).unwrap();
    assert_eq!(
        (
            adaptive.refined_ticks(),
            adaptive.epoch(),
            adaptive.revision()
        ),
        (1, 2, 3)
    );
    assert!(!adaptive.is_conservative());
    let mut s = start(policy, &k);
    s.advance_compressed(0, 2).unwrap();
    assert!(s.is_conservative());
    assert_eq!(
        s.admit(2, SIGNAL, &cert.wasm, &cert.proof),
        Err("lift limit exceeded")
    );
    assert_eq!(s.revision(), 2);
}

#[test]
fn sparse_support_preserves_unequal_baseline_classes() {
    let policy = "input group: Bool; input b: Bool;
        measure density if group { 3 } else { 1 };
        observer shop budget 1; knows shop group; allow shop b; max_lift shop 2 of b;";
    let mut k = vec![];
    for group in 0..=1 {
        for b in 0..=1 {
            k.push(TransitionRow {
                from: vec![(group, group), (b, b)],
                branches: vec![
                    WeightedShift {
                        by: vec![0, 0],
                        weight: 3,
                    },
                    WeightedShift {
                        by: vec![0, 1 - 2 * b],
                        weight: 1,
                    },
                ],
            });
        }
    }
    let mut s = start(policy, &k);
    s.advance_compressed(0, 1_000_000_000).unwrap();
    assert!(s.is_conservative());
    assert_eq!((s.obligations(), s.regions()), (3, 20));
    assert!(!s.permits_update(&[1, 0], &[0, 0]));
    let c = certify_lift(policy, SHOW).unwrap();
    s.admit(s.revision(), SHOW, &c.wasm, &c.proof).unwrap();
}
