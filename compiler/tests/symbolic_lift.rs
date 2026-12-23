use raspel::api::{
    Checker, Integers, SymbolicLiftSession,
    Verdict::{self, Denied, Verified},
    WeightedSession,
};

const TAIL: &str = include_str!("../../examples/lift/tail.rpl");
const TAIL_STEP: &str = include_str!("../../examples/lift/tail.ras");
const QUADRANTS: &str = include_str!("../../examples/lift/quadrants.rpl");
const SIGN: &str = include_str!("../../examples/lift/quadrants.ras");

fn check(policy: &str, program: &str) -> Result<Verdict, String> {
    SymbolicLiftSession::new(policy)?.admit(program)
}

#[test]
fn weighted_quadrants_have_an_interior_maximum_over_two_full_words() {
    assert_eq!(check(QUADRANTS, SIGN).unwrap(), Denied);
    assert_eq!(
        check(&QUADRANTS.replace("reader 2 1/2", "reader 9/4 1/2"), SIGN).unwrap(),
        Verified
    );
    let nominal = QUADRANTS.replace("reader 2 1/2", "reader 1 0");
    assert_eq!(check(&nominal, SIGN).unwrap(), Verified);
    // Equal sign quadrants under the uniform distribution are independent.
    let uniform = nominal.replace("density if x < 0 { if y < 0 { 1 } else { 2 } }\n                else { if y < 0 { 2 } else { 4 } }","uniform");
    assert_eq!(check(&uniform, SIGN).unwrap(), Verified);
}

#[test]
fn infinite_tail_and_exact_boundary_beyond_machine_range() {
    assert_eq!(check(TAIL, TAIL_STEP).unwrap(), Denied);
    assert_eq!(
        check(&TAIL.replace("1999999", "2000000"), TAIL_STEP).unwrap(),
        Verified
    );
    // Even the ray strictly above i64::MAX remains inhabited. Its probability
    // is 1/(2^63+1). Halving that yields the robust threshold below.
    let rules = "input n: Int; measure telescoping; observer r budget 1;
        allow r n > 9223372036854775807;
        max_lift_robust r 18446744073709551618 0.5 of n > 9223372036854775807;";
    let step = "input n: Int; reveal n > 9223372036854775807 to r;";
    assert_eq!(check(rules, step).unwrap(), Verified);
    assert_eq!(
        check(&rules.replace("51618", "51617"), step).unwrap(),
        Denied
    );
}

#[test]
fn conditioning_recomputes_total_and_pools_disconnected_intervals() {
    // P(n >= 2 | n >= 1) = 2/3. The complementary singleton n=1
    // has mass 1/3. Its worst nominal lift is 3.
    let rules = "input n: Int; measure telescoping; assume n >= 1;
                 observer r budget 1; allow r n == 1; max_lift r 3 of n >= 2;";
    let step = "input n: Int; reveal n == 1 to r;";
    assert_eq!(check(rules, step).unwrap(), Verified);
    assert_eq!(
        check(&rules.replace("r 3 of", "r 2 of"), step).unwrap(),
        Denied
    );
    // Unconditioned, n=1 has mass 1/6 and its complement spans two intervals.
    let rules = rules
        .replace("assume n >= 1;", "")
        .replace("r 3 of n >= 2", "r 6 of n != 1");
    assert_eq!(check(&rules, step).unwrap(), Verified);
    assert_eq!(
        check(&rules.replace("r 6 of", "r 5 of"), step).unwrap(),
        Denied
    );
}

#[test]
fn rare_baseline_receives_global_contamination_and_presence_is_observable() {
    let rules = "input n: Int; assume n >= 0 && n < 100; measure uniform;
                 observer r budget 1; knows r n < 2; allow r n == 0;
                 max_lift_robust r 101 1/2 of n == 0;";
    let step = "input n: Int; reveal false to r when n == 0;";
    assert_eq!(check(rules, step).unwrap(), Denied);
    assert_eq!(check(&rules.replace("101", "102"), step).unwrap(), Verified);
}

#[test]
fn coalition_history_survives_refused_steps_and_rank_changes() {
    let rules = "input x: Int; input y: Int; measure telescoping;
        observer a budget 1; observer b budget 1; coalition c a b budget 2;
        allow a x == 0; allow b y == 0; allow c x == 0; allow c y == 0;
        max_lift_robust c 3/2 0.01 of (x == 0) == (y == 0);";
    let mut s = SymbolicLiftSession::new(rules).unwrap();
    let first = "input x: Int; reveal x == 0 to a;";
    let second = "input y: Int; reveal y == 0 to b;";
    assert_eq!(check(rules, second).unwrap(), Verified);
    assert_eq!(s.admit(first).unwrap(), Verified);
    assert_eq!(s.admit(second).unwrap(), Denied);
    assert!(s.admit("input x: Int; reveal x + 1 to a;").is_err());
    assert_eq!(
        s.admit("input x: Int; reveal x < 1 && x < 7777 to a;")
            .unwrap(),
        Verified
    );
    assert_eq!(s.admit(second).unwrap(), Denied);
}

#[test]
fn unsupported_or_missing_measure_cannot_silently_pass() {
    assert!(Checker::new(TAIL, Integers::Machine).is_err());
    for measure in [
        "",
        "measure invalid;",
        "measure uniform; measure uniform;",
        "measure density false;",
        "measure density 0;",
        "measure density -1;",
        "measure density if count == 0 { 0 } else { 1 };",
    ] {
        assert!(
            check(&TAIL.replace("measure telescoping;", measure), TAIL_STEP).is_err(),
            "{measure}"
        );
    }
    for params in ["0 1/2", "2 1", "2 1/0", "2 -0.5", "2 0.4.5"] {
        assert!(check(&TAIL.replace("1999999 1/2", params), TAIL_STEP).is_err());
    }
    for program in [
        "input count: Int; reveal count to reader;",
        "input count: Int; reveal count * 2 > 0 to reader;",
        "input count: Int; input other: Int; reveal count < other to reader;",
    ] {
        let rules = format!("input other: Int; {TAIL}");
        assert!(check(&rules, program).is_err(), "{program}");
    }
    assert!(check(
        &TAIL.replace(
            "measure telescoping;",
            "measure uniform; assume count < 1 && count > 2;"
        ),
        TAIL_STEP
    )
    .is_err());
}

#[test]
fn deterministic_checks_and_machine_overflow_remain_mandatory() {
    let base = "input x: Int; measure uniform; observer reader budget 1;
                allow reader x < 0; max_lift reader 2 of x < 0;";
    assert_eq!(check(base, SIGN).unwrap(), Verified);
    for denied in [
        base.replace("budget 1", "budget 0"),
        base.replace("allow reader x < 0;", ""),
        format!("{base} preserve reader x < 0;"),
        format!("{base} retain reader 2 values of x < 0;"),
    ] {
        assert_eq!(check(&denied, SIGN).unwrap(), Denied);
    }
    assert_eq!(
        check(base, "input x: Int; reveal x + 1 <= 0 to reader;").unwrap(),
        Denied
    );
    // An identity trace over 2^64 distinct labels exceeds the proof budget.
    let identity = "input x: Int; measure uniform; observer reader budget 64;
                    allow reader x; max_lift reader 2 of x < 0;";
    assert!(check(identity, "input x: Int; reveal x to reader;")
        .unwrap_err()
        .contains("limit"));
}

#[test]
fn differential_against_weighted_worlds_on_all_four_point_targets() {
    for mask in 0..16 {
        let target = (0..4).map(|i| (mask >> i) & 1).collect::<Vec<_>>();
        let expr = target
            .iter()
            .enumerate()
            .filter(|&(_, bit)| *bit == 1)
            .fold("false".to_string(), |expr, (i, _)| {
                format!("{expr} || n == {i}")
            });
        for (measure, weights) in [
            ("uniform", "1 1 1 1"),
            ("density if n < 1 { 7 } else { 2 }", "7 2 2 2"),
            ("telescoping", "30 10 5 3"),
        ] {
            for (limit, eps) in [
                ("1", "0"),
                ("3/2", "1/10"),
                ("2", "0.25"),
                ("9/4", "1/2"),
                ("5", "1/2"),
            ] {
                let model = format!("worlds a b c d\nweights {weights}\nview t {} {} {} {}\nview b 1 1 0 0\nobserver o budget 1\nallow b\nmax_lift_robust t {limit} {eps}",target[0],target[1],target[2],target[3]);
                let expected = WeightedSession::new(&model)
                    .unwrap()
                    .admit("b", &["o"])
                    .unwrap();
                let rules = format!("input n: Int; assume n >= 0 && n < 4; measure {measure}; observer o budget 1; allow o n < 2; max_lift_robust o {limit} {eps} of {expr};");
                assert_eq!(
                    check(&rules, "input n: Int; reveal n < 2 to o;").unwrap(),
                    expected,
                    "{rules}"
                );
            }
        }
    }
}

#[test]
fn all_machine_secret_values_without_expansion() {
    let balance = include_str!("../../examples/lift/balance.rpl");
    let step = include_str!("../../examples/lift/balance.ras");
    assert_eq!(check(balance, step).unwrap(), Verified);
    assert_eq!(
        check(&balance.replace("shop 4", "shop 399/100"), step).unwrap(),
        Denied
    );
    let full = "input x: Int; measure uniform; observer reader budget 1; allow reader x < 0;
                max_lift_robust reader 4 1/2 of x;";
    assert_eq!(check(full, SIGN).unwrap(), Verified);
    assert_eq!(
        check(&full.replace("reader 4", "reader 3"), SIGN).unwrap(),
        Denied
    );
}

#[test]
fn overlapping_secret_intervals_match_explicit_individual_labels() {
    for limit in ["1", "4/3", "3/2", "2", "9/4", "3", "7/2", "4", "5", "10"] {
        for epsilon in ["0", "1/10", "1/2"] {
            let rules = format!(
                "input x: Int; input b: Bool; assume x >= 0 && x < 4;
                measure density if b {{ 2 }} else {{ 1 }};
                observer r budget 1; allow r if b {{ x < 3 }} else {{ x < 1 }};
                max_lift_robust r {limit} {epsilon} of x;"
            );
            let step = "input x: Int; input b: Bool; reveal if b { x < 3 } else { x < 1 } to r;";
            let table = format!("worlds a b c d e f g h\nweights 2 2 2 2 1 1 1 1\nview x 0 1 2 3 0 1 2 3\nview bit 1 1 1 0 1 0 0 0\nobserver r budget 1\nallow bit\nmax_lift_robust x {limit} {epsilon}");
            let expected = WeightedSession::new(&table)
                .unwrap()
                .admit("bit", &["r"])
                .unwrap();
            assert_eq!(check(&rules, step).unwrap(), expected, "{rules}");
        }
    }
}

#[test]
fn unbounded_individual_secret_uses_limiting_mass() {
    // The released fair bit is independent under the prior. Any positive
    // contamination can concentrate a tiny fraction on a very rare count
    // in one half, with the rest in the other half. The supremum is 4.
    let rules = "input n: Int; input b: Bool; measure telescoping;
                 observer r budget 1; allow r b; max_lift_robust r 4 1/2 of n;";
    let release = "input b: Bool; reveal b to r;";
    assert_eq!(check(rules, release).unwrap(), Verified);
    assert_eq!(
        check(&rules.replace("4 1/2", "399999/100000 1/2"), release).unwrap(),
        Denied
    );
    assert_eq!(
        check(&rules.replace("4 1/2", "1 0"), release).unwrap(),
        Verified
    );
    // With only n=0,1,2,3 inhabited the least point mass is positive.
    for limit in ["1", "3/2", "2", "5/2", "3", "7/2", "399/100", "4"] {
        let table = format!("worlds a b c d e f g h\nweights 30 10 5 3 30 10 5 3\nview n 0 1 2 3 0 1 2 3\nview bit 0 0 0 0 1 1 1 1\nobserver r budget 1\nallow bit\nmax_lift_robust n {limit} 1/2");
        let expected = WeightedSession::new(&table)
            .unwrap()
            .admit("bit", &["r"])
            .unwrap();
        let restricted = format!(
            "{} assume n < 4;",
            rules.replace("4 1/2", &format!("{limit} 1/2"))
        );
        assert_eq!(
            check(&restricted, release).unwrap(),
            expected,
            "{restricted}"
        );
    }
}
