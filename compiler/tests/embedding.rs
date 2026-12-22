//! External crate tests. Exercise only the API available to embedding hosts.
use raspel::api::{prove, z3, Checker, Integers, Verdict};
use std::cell::Cell;

const RULES: &str = "input age: Int; observer shop budget 1; allow shop age >= 18;";
const ALLOWED: &str = "input age: Int; reveal age >= 18 to shop;";
const FORBIDDEN: &str = "input age: Int; reveal age >= 21 to shop;";

#[test]
fn verdict_only_never_requests_a_model() {
    let checker = Checker::new(RULES, Integers::Machine).unwrap();
    let calls = Cell::new(0);
    let denied = checker.check(FORBIDDEN, &|script| {
        calls.set(calls.get() + 1);
        assert!(!script.contains("(get-value"));
        Ok("sat\nsat\n".into())
    });
    assert_eq!(denied, Ok(Verdict::Denied));
    assert_eq!(calls.get(), 1);
}

#[test]
fn invalid_inputs_and_bad_replies_fail_closed() {
    assert!(Checker::new("observer", Integers::Machine).is_err());
    let checker = Checker::new(RULES, Integers::Machine).unwrap();
    for src in [
        "invalid",
        "reveal true to other;",
        "input age: Bool; reveal age to shop;",
    ] {
        assert!(checker
            .check(src, &|_| panic!("invalid program reached solver"))
            .is_err());
    }
    for answer in [
        "",
        "sat",
        "unsat\nunsat",
        "sat\nunknown",
        "unknown\nunsat",
        "sat\nunsat\nsat",
        "sat\ninvalid",
        "(error \"invalid\")",
    ] {
        assert!(
            checker.check(ALLOWED, &|_| Ok(answer.into())).is_err(),
            "{answer}"
        );
    }
    assert_eq!(
        checker.check(ALLOWED, &|_| Err("offline".into())),
        Err("offline".into())
    );
}

#[test]
fn separate_proofs_do_not_share_callbacks_or_trace_slots() {
    let checker = Checker::new(RULES, Integers::Machine).unwrap();
    let ok = |_: &str| Ok("sat\nunsat".to_owned());
    let outer = checker.check(ALLOWED, &|script| {
        assert_eq!(script.matches("(check-sat)").count(), 2);
        let inner = checker.check(FORBIDDEN, &|_| Ok("sat\nsat".into()))?;
        assert_eq!(inner, Verdict::Denied);
        ok(script)
    });
    assert_eq!(outer, Ok(Verdict::Verified));
    let panicked = std::panic::catch_unwind(|| {
        let _ = checker.explain(ALLOWED, &|_| panic!("adapter failed"));
    });
    assert!(panicked.is_err());
    let report = checker.explain(ALLOWED, &ok).unwrap();
    assert_eq!(report.verdict, Verdict::Verified);
    assert_eq!(report.lines.len(), 2);
    assert!(report.lines[0].contains("releases=1"));
    std::thread::scope(|scope| {
        let a = scope.spawn(|| checker.check(ALLOWED, &ok));
        let b = scope.spawn(|| checker.check(FORBIDDEN, &|_| Ok("sat\nsat".into())));
        assert_eq!(a.join().unwrap(), Ok(Verdict::Verified));
        assert_eq!(b.join().unwrap(), Ok(Verdict::Denied));
    });
}

#[test]
fn witness_and_minimum_queries_use_the_supplied_solver() {
    let checker = Checker::new(RULES, Integers::Machine).unwrap();
    let queries = Cell::new(0);
    let report = checker
        .explain(FORBIDDEN, &|script| {
            queries.set(queries.get() + 1);
            Ok(if script.contains("(get-value") {
                "sat\n((case0_age 18) (case1_age 21))"
            } else {
                "sat\nsat"
            }
            .into())
        })
        .unwrap();
    assert_eq!(queries.get(), 2);
    assert_eq!(report.verdict, Verdict::Denied);
    assert!(report.lines[0].contains("case1_age"));
    let checker = Checker::new(
        "input age: Int; observer shop budget 1; allow shop age >= 18; retain shop 2 values of age;",
        Integers::Mathematical).unwrap();
    let report = checker
        .explain(ALLOWED, &|script| {
            Ok(if script.contains("(forall") {
                "unsat"
            } else {
                "sat\nunsat"
            }
            .into())
        })
        .unwrap();
    assert_eq!(report.verdict, Verdict::Verified);
    assert!(report.lines.iter().any(|l| l.contains("retain 2 values")));
}

#[test]
fn session_only_commits_verified_candidates() {
    let checker = Checker::new(RULES, Integers::Machine).unwrap();
    let mut session = checker.session();
    let ok = |_: &str| Ok("sat\nunsat".into());
    assert_eq!(session.admit(ALLOWED, &ok), Ok(Verdict::Verified));
    let mut expected = None;
    for reply in ["sat\nsat", "sat\nunknown", "sat", ""] {
        let script = std::cell::OnceCell::new();
        let result = session.admit(FORBIDDEN, &|query| {
            script.set(query.to_owned()).unwrap();
            Ok(reply.into())
        });
        if reply == "sat\nsat" {
            assert_eq!(result, Ok(Verdict::Denied));
            expected = script.into_inner();
        } else {
            assert!(result.is_err());
            assert_eq!(script.into_inner(), expected);
        }
    }
    assert!(session.admit("reveal true to ghost;", &ok).is_err());
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = session.admit(ALLOWED, &|_| panic!("adapter failed"));
    }));
    assert!(panicked.is_err());
    assert_eq!(
        session.admit(FORBIDDEN, &|query| {
            assert_eq!(Some(query), expected.as_deref());
            Ok("sat\nsat".into())
        }),
        Ok(Verdict::Denied)
    );
}

#[test]
fn native_adapter_matches_cli_for_a_coalition_and_integer_domains() {
    if std::process::Command::new(std::env::var_os("RASPEL_Z3").unwrap_or_else(|| "z3".into()))
        .arg("-version")
        .output()
        .is_err()
    {
        return;
    }
    let rules = include_str!("../../examples/symbolic/eligibility.rpl");
    let one = include_str!("../../examples/session/adult.ras");
    let both = "input age: Int; reveal age >= 18 to app_a; reveal age >= 21 to app_b;";
    let checker = Checker::new(rules, Integers::Machine).unwrap();
    assert_eq!(checker.check(one, &z3), Ok(Verdict::Verified));
    let two = include_str!("../../examples/session/over21.ras");
    let mut session = checker.session();
    assert_eq!(session.admit(one, &z3), Ok(Verdict::Verified));
    assert_eq!(session.admit(two, &z3), Ok(Verdict::Denied));
    assert_eq!(session.admit(one, &z3), Ok(Verdict::Verified));
    assert_eq!(checker.session().admit(two, &z3), Ok(Verdict::Verified));
    let report = prove(rules, both, Integers::Machine).unwrap();
    assert_eq!(report.verdict, Verdict::Denied);
    assert!(report
        .lines
        .iter()
        .any(|l| l.contains("DENY public | budget")));
    let boundary = "input age: Int; reveal age > 9223372036854775807 to shop;";
    assert_eq!(
        prove(RULES, boundary, Integers::Machine).unwrap().verdict,
        Verdict::Verified
    );
    assert_eq!(
        prove(RULES, boundary, Integers::Mathematical)
            .unwrap()
            .verdict,
        Verdict::Denied
    );
}

#[test]
fn bounded_snapshot_checks_binding_and_preserves_past_floors() {
    use raspel::api::BoundedSession;
    let rules = include_str!("../../examples/transitions/wallet.rpl");
    let edge = include_str!("../../examples/transitions/top-up.rpt");
    let two = include_str!("../../examples/transitions/at-least-2.ras");
    let three = include_str!("../../examples/transitions/at-least-3.ras");
    let mut state = BoundedSession::new(rules, edge).unwrap().unwrap();
    assert_eq!(state.admit(two), Ok(Verdict::Verified));
    assert_eq!(state.advance(), Ok(Verdict::Verified));
    let frame = state.snapshot();
    assert!(BoundedSession::restore(rules, "assume true;", &frame).is_err());
    assert!(BoundedSession::restore(rules, edge, &frame[..frame.len() - 1]).is_err());
    let mut restored = BoundedSession::restore(rules, edge, &frame).unwrap();
    assert_eq!(restored.admit(three), Ok(Verdict::Denied));
    assert_eq!(restored.snapshot(), frame);
    assert_eq!(restored.admit(two), Ok(Verdict::Verified));
}
