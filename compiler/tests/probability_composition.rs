use raspel::api::{certify_analysis, certify_lift};
use raspel_proof::Summary;

const POLICY: &str = include_str!("../../examples/lift/composition/balance.rpl");
const FIRST: &str = include_str!("../../examples/lift/composition/quote-49.ras");
const SECOND: &str = include_str!("../../examples/lift/composition/quote-50.ras");

fn checked(p: &str, src: &str) -> Summary {
    if p.contains("measure telescoping;") {
        let proof = certify_analysis(p, src).unwrap();
        Summary::verify_analysis(p, src, &proof).unwrap()
    } else {
        let cert = certify_lift(p, src).unwrap();
        Summary::verify_lift(p, src, &cert.wasm, &cert.proof).unwrap()
    }
}

#[test]
fn adjacent_quotes_reject_without_mutation_and_duplicates_stay_compact() {
    let mut old = checked(POLICY, FIRST);
    let next = checked(POLICY, SECOND);
    let start = old.snapshot("wallet").unwrap();
    assert_eq!(start.len(), 253);
    assert_eq!(&start[..5], b"RSPH\x02");
    assert_eq!(old.regions(), 2);
    for _ in 0..1000 {
        old = old.compose(&old).unwrap();
    }
    assert_eq!(old.snapshot("wallet").unwrap(), start);
    for result in [
        old.compose(&next),
        next.compose(&old),
        next.after_trusted_snapshot("wallet", &start),
    ] {
        assert_eq!(result.err(), Some("lift limit exceeded"));
    }
    assert_eq!(old.snapshot("wallet").unwrap(), start);
    assert_eq!(
        old.after_trusted_snapshot("wallet", &start)
            .unwrap()
            .snapshot("wallet")
            .unwrap(),
        start
    );
    assert!(old.after_trusted_snapshot("other", &start).is_err());
    for version in [1, 3] {
        let mut bad = start.clone();
        bad[4] = version;
        assert!(old.after_trusted_snapshot("wallet", &bad).is_err());
    }
    assert!(old
        .after_trusted_snapshot("wallet", &start[..start.len() - 1])
        .is_err());
    assert!(old
        .compose(&checked(&format!("{POLICY} "), SECOND))
        .is_err());
}

#[test]
fn coalition_learns_parity_from_silence_even_without_a_bit_budget() {
    let policy = "input a: Bool; input b: Bool; measure uniform;
        observer x budget 1; allow x a; observer y budget 1; allow y b;
        coalition c x y budget unlimited; allow c a; allow c b;
        max_lift c 1 of a == b;";
    let a = checked(policy, "input a: Bool; reveal false to x when a;");
    let b = checked(policy, "input b: Bool; reveal b to y;");
    assert_eq!(a.compose(&b).err(), Some("lift limit exceeded"));
}

#[test]
fn machine_budget_and_support_survive_the_probability_profile() {
    for (policy, error) in [
        (POLICY.replace("budget 2", "budget 1"), "budget exceeded"),
        (
            format!("{POLICY} retain shop 2 values of balance;"),
            "support violation",
        ),
    ] {
        assert_eq!(
            checked(&policy, FIRST)
                .compose(&checked(&policy, SECOND))
                .err(),
            Some(error)
        );
    }
}

#[test]
fn independent_tail_rank_spaces_include_the_infinite_last_interval() {
    // P(n=2) = 1/12. Each release alone has lift <= 4. Each program
    // introduces different literal cuts in addition to the policy's cuts.
    let left = "input n: Int; reveal n <= 1 to r;";
    let right = "input n: Int; reveal n >= 3 && (n < 9 || n >= 9) to r;";
    for limit in [4, 11, 12] {
        let p = format!(
            "input n: Int; measure telescoping; observer r budget 2;
            allow r n < 2; allow r n >= 3; max_lift r {limit} of n;"
        );
        let (a, b) = (checked(&p, left), checked(&p, right));
        let snapshot = a.snapshot("reader").unwrap();
        assert_eq!(&snapshot[..5], b"RSPH\x03");
        for result in [
            a.compose(&b),
            b.compose(&a),
            b.after_trusted_snapshot("reader", &snapshot),
        ] {
            if limit == 12 {
                assert_eq!(result.unwrap().regions(), 3);
            } else {
                assert_eq!(result.err(), Some("lift limit exceeded"));
            }
        }
    }
}

#[test]
fn composing_across_the_signed_boundary_preserves_the_infinite_ray() {
    let p = "input n: Int; measure telescoping; observer r budget 1;
         allow r n > 9223372036854775807;
         max_lift_robust r 18446744073709551618 0.5 of n;";
    let a = checked(p, "input n: Int; reveal n > 9223372036854775807 to r;");
    let b = checked(p, "input n: Int; reveal n >= 0 to r;");
    assert_eq!(
        a.compose(&b).unwrap().snapshot("n").unwrap(),
        a.snapshot("n").unwrap()
    );
}

#[test]
fn composition_agrees_with_one_joint_program() {
    let mut accepted = 0;
    let mut denied = 0;
    for measure in ["uniform", "density if b { 3 } else { 1 }", "telescoping"] {
        for target in ["n", "b", "n == 2", "b == (n < 3)"] {
            for limit in ["2", "3", "4", "5", "10", "20", "100"] {
                for eps in ["0", "1/4", "1/2"] {
                    let p = format!(
                        "input n: Int; input b: Bool; measure {measure};
                        assume n >= 0 && n < 6; observer r budget 2;
                        knows r n == 0; allow r n < 3; allow r b;
                        max_lift_robust r {limit} {eps} of {target};"
                    );
                    let left = "input n: Int; reveal n < 3 to r;";
                    let right = "input b: Bool; reveal b to r;";
                    let both = "input n: Int; input b: Bool; reveal n < 3 to r; reveal b to r;";
                    let certify = |src| {
                        if measure == "telescoping" {
                            certify_analysis(&p, src).map(|_| ())
                        } else {
                            certify_lift(&p, src).map(|_| ())
                        }
                    };
                    let standalone = [certify(left), certify(right)];
                    for error in standalone.iter().filter_map(|result| result.as_ref().err()) {
                        assert_eq!(error, "lift limit exceeded", "{p}");
                    }
                    if standalone.iter().any(Result::is_err) {
                        continue;
                    }
                    let expected = certify(both).map_err(|e| {
                        assert_eq!(e, "lift limit exceeded");
                        "lift limit exceeded"
                    });
                    let (a, b) = (checked(&p, left), checked(&p, right));
                    let frame = a.snapshot("s").unwrap();
                    for joint in [
                        a.compose(&b),
                        b.compose(&a),
                        b.after_trusted_snapshot("s", &frame),
                    ] {
                        assert_eq!(joint.map(|_| ()), expected, "{p}");
                    }
                    if expected.is_ok() {
                        accepted += 1
                    } else {
                        denied += 1
                    }
                }
            }
        }
    }
    eprintln!("compared {accepted} passing and {denied} denied pairs");
    assert_eq!((accepted, denied), (152, 1));
}

#[test]
fn every_pair_is_safe_but_three_answers_determine_parity() {
    let policy = "input a: Bool; input b: Bool; input c: Bool; measure uniform;
        observer r budget 3; allow r a; allow r b; allow r c;
        max_lift r 1 of (a == b) == c;";
    let [a, b, c] = ["a", "b", "c"]
        .map(|name| checked(policy, &format!("input {name}: Bool; reveal {name} to r;")));
    let ab = a.compose(&b).unwrap();
    let bc = b.compose(&c).unwrap();
    let ac = a.compose(&c).unwrap();
    let saved = ab.snapshot("s").unwrap();
    assert_eq!(b.compose(&a).unwrap().snapshot("s").unwrap(), saved);
    assert_eq!(a.compose(&ab).unwrap().snapshot("s").unwrap(), saved);
    for result in [
        ab.compose(&c),
        a.compose(&bc),
        ac.compose(&b),
        c.after_trusted_snapshot("s", &saved),
    ] {
        assert_eq!(result.err(), Some("lift limit exceeded"));
    }
}

#[test]
fn exact_thresholds_match_an_independent_mass_oracle() {
    // For a raw integer and threshold transcript, worst lift is total
    // divided by the smallest output mass and by (1 - epsilon).
    let mut passing = 0;
    let mut denied = 0;
    for (measure, weights) in [
        ("uniform", [1, 1, 1, 1, 1, 1]),
        ("density if n < 3 { 2 } else { 1 }", [2, 2, 2, 1, 1, 1]),
        ("telescoping", [210, 70, 35, 21, 14, 10]),
    ] {
        let total: i32 = weights.iter().sum();
        for a in 1..5 {
            for b in a + 1..6 {
                let x: i32 = weights[..a].iter().sum();
                let y: i32 = weights[a..b].iter().sum();
                let z = total - x - y;
                let single = x.min(y + z).min(x + y).min(z);
                let joint = x.min(y).min(z);
                for (eps, scale) in [("0", 1), ("1/2", 2)] {
                    for numerator in [total * scale - 1, total * scale] {
                        if numerator * single < total * scale * joint {
                            continue;
                        }
                        let p = format!(
                            "input n: Int; measure {measure}; assume n >= 0 && n < 6;
                            observer r budget 2; allow r n < {a}; allow r n < {b};
                            max_lift_robust r {numerator}/{joint} {eps} of n;"
                        );
                        let [left, right] = [a, b]
                            .map(|k| checked(&p, &format!("input n: Int; reveal n < {k} to r;")));
                        let expected = if numerator < total * scale {
                            denied += 1;
                            Some("lift limit exceeded")
                        } else {
                            passing += 1;
                            None
                        };
                        let snapshot = left.snapshot("s").unwrap();
                        for joint in [
                            left.compose(&right),
                            right.compose(&left),
                            right.after_trusted_snapshot("s", &snapshot),
                        ] {
                            assert_eq!(joint.err(), expected, "{p}");
                        }
                    }
                }
            }
        }
    }
    eprintln!("oracle compared {passing} passing and {denied} denied pairs");
    assert_eq!(passing, 60);
    assert_eq!(denied, 14);
}
