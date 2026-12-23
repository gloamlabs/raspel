use raspel::api::{
    Verdict::{Denied, Verified},
    WeightedSession,
};

const MIXED: &str = include_str!("../../examples/robust_lift.rsp");
const NOISY: &str = include_str!("../../examples/noisy.rsp");
const BINARY: &str = "worlds a b
weights 1 1
view bit 0 1
observer r budget 1
allow bit
max_lift_robust bit 7/2 0.5";

#[test]
fn interior_threshold_includes_equality() {
    for (limit, expected) in [
        ("2", Denied),
        ("9/4", Verified),
        ("224999999999999999999/100000000000000000000", Denied),
    ] {
        let policy = MIXED.replace("secret 2 1/2", &format!("secret {limit} 1/2"));
        let mut s = WeightedSession::new(&policy).unwrap();
        assert_eq!(s.admit("signal", &["reader"]).unwrap(), expected);
    }
}

#[test]
fn scale_invariance_and_sub_machine_epsilon() {
    for zeros in [0, 1, 100] {
        let mass = format!("1{}", "0".repeat(zeros));
        let policy = BINARY.replace("weights 1 1", &format!("weights {mass} {mass}"));
        for (params, expected) in [
            ("7/2 1/2", Denied),
            ("4 0.5", Verified),
            ("2 0", Verified),
            ("2 0.0000000000000000000000000000000001", Denied),
        ] {
            let mut s = WeightedSession::new(&policy.replace("7/2 0.5", params)).unwrap();
            assert_eq!(s.admit("bit", &["r"]).unwrap(), expected);
        }
    }
}

#[test]
fn global_contamination_of_rare_baseline() {
    let policy = "worlds a b c
weights 1 1 98
view public 0 0 1
view bit 0 1 1
observer r budget 1
allow bit
knows public
max_lift_robust bit 101 1/2";
    let mut s = WeightedSession::new(policy).unwrap();
    assert_eq!(s.admit("bit", &["r"]).unwrap(), Denied);
    let mut s = WeightedSession::new(&policy.replace("101", "102")).unwrap();
    assert_eq!(s.admit("bit", &["r"]).unwrap(), Verified);
}

#[test]
fn repeated_observations_and_pooled_history() {
    for policy in [
        NOISY.to_owned(),
        NOISY.replace("max_lift home 3/2", "max_lift_robust home 8/5 0.01"),
    ] {
        let mut s = WeightedSession::new(&policy).unwrap();
        assert_eq!(s.admit("first", &["meter"]).unwrap(), Verified);
        assert_eq!(s.admit("first", &["meter"]).unwrap(), Verified);
        assert_eq!(s.admit("second", &["display"]).unwrap(), Denied);
        assert_eq!(s.admit("second", &["display"]).unwrap(), Denied);
        assert_eq!(s.admit("first", &["meter"]).unwrap(), Verified);
        let mut fresh = WeightedSession::new(&policy).unwrap();
        assert_eq!(fresh.admit("second", &["display"]).unwrap(), Verified);
    }
}

#[test]
fn invalid_or_denied_broadcast_is_atomic() {
    let policy = "worlds a b c d
weights 1 1 1 1
view x 0 0 1 1
view y 0 1 0 1
observer a budget 1
allow x y
observer b budget 1
allow x
max_lift_robust x 2 1/2";
    let mut s = WeightedSession::new(policy).unwrap();
    assert!(s.admit("x", &["a", "missing"]).is_err());
    assert!(s.admit("missing", &["a"]).is_err());
    assert!(s.admit("x", &[]).is_err());
    assert_eq!(s.admit("x", &["a", "b"]).unwrap(), Denied);
    assert_eq!(s.admit("y", &["a"]).unwrap(), Verified);
    assert_eq!(s.admit("x", &["a"]).unwrap(), Denied);
}

#[test]
fn deterministic_rules_still_apply() {
    for rule in ["preserve bit", "retain 2 values of bit", "max_lift bit 1"] {
        let policy = BINARY.replace("max_lift_robust bit 7/2 0.5", rule);
        let mut s = WeightedSession::new(&policy).unwrap();
        assert_eq!(s.admit("bit", &["r"]).unwrap(), Denied);
    }
    let policy = BINARY.replace("allow bit", "").replace("7/2", "5");
    let mut s = WeightedSession::new(&policy).unwrap();
    assert_eq!(s.admit("bit", &["r"]).unwrap(), Denied);
}

#[test]
fn reject_invalid_policies_before_admission() {
    for tail in [
        "0 0",
        "1 1",
        "2 -0.1",
        "2 3/2",
        "2 1/0",
        "2 0.",
        "2 1e-8",
        "2 0 0",
        "2 0\nmax_lift_robust bit 3 0",
        "2 0\nunknown rule",
        "2 0\nretain 3 values of bit",
    ] {
        assert!(
            WeightedSession::new(&BINARY.replace("7/2 0.5", tail)).is_err(),
            "{tail}"
        );
    }
    for weights in [
        "",
        "weights 0 1",
        "weights 1",
        "weights -1 2",
        "weights 1 1\nweights 1 1",
    ] {
        assert!(WeightedSession::new(&BINARY.replace("weights 1 1", weights)).is_err());
    }
    assert!(WeightedSession::new(&BINARY.replace("bit 0 1", "bit 0 00")).is_err());
    let mut s = WeightedSession::new(&BINARY.replace("bit 0 1", "bit:Int 0 00")).unwrap();
    assert_eq!(s.admit("bit", &["r"]).unwrap(), Verified);
}

#[test]
fn computed_observations_include_silence_and_require_full_coverage() {
    let mut s = WeightedSession::new(MIXED).unwrap();
    assert!(s.admit_column(&[0, 0, 1], &["reader"]).is_err());
    assert_eq!(
        s.admit_column(&[Some(0), Some(0), None, None], &["reader"])
            .unwrap(),
        Denied
    );
    assert_eq!(s.admit_column(&[0; 4], &["reader"]).unwrap(), Verified);
    let mut s = WeightedSession::new(&MIXED.replace("secret 2 1/2", "secret 9/4 1/2")).unwrap();
    assert_eq!(
        s.admit_column(&["no", "no", "yes", "yes"], &["reader"])
            .unwrap(),
        Verified
    );
    assert_eq!(s.admit("signal", &["reader"]).unwrap(), Verified);
    assert_eq!(s.admit_column(&[1, 2, 1, 2], &["reader"]).unwrap(), Denied);
}
