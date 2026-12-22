//! Machine arithmetic is proved total on the legal domain before disclosure.
use raspel::api::{
    z3, Checker, Integers,
    Verdict::{Denied, Verified},
};
use std::cell::Cell;

const ANY: &str = "input x: Int; observer r budget 64; allow r x;";
fn has_solver() -> bool {
    std::process::Command::new(std::env::var_os("RASPEL_Z3").unwrap_or_else(|| "z3".into()))
        .arg("-version")
        .output()
        .is_ok()
}
fn reveal(expr: &str) -> String {
    format!("input x: Int; reveal {expr} to r;")
}

#[test]
fn overflow_query_is_mandatory_and_never_requests_a_model() {
    let c = Checker::new(ANY, Integers::Machine).unwrap();
    let calls = Cell::new(0);
    let p = reveal("(x+1)-1");
    let report = c
        .explain(&p, &|script| {
            calls.set(calls.get() + 1);
            assert!(script.contains("(+ ") && script.contains("(- "));
            assert!(script.contains("9223372036854775807"));
            assert!(!script.contains("get-value"));
            Ok("sat".into())
        })
        .unwrap();
    assert_eq!(report.verdict, Denied);
    assert!(report.lines[0].contains("overflow"));
    assert_eq!(calls.get(), 1);
    for bad in ["unknown", "unsat\nsat", "", "(error \"bad arithmetic\")"] {
        assert!(c.check(&p, &|_| Ok(bad.into())).is_err());
    }
    assert!(c.check(&p, &|_| Err("offline".into())).is_err());
}

#[test]
fn check_intermediates_before_cancellation_or_masking() {
    if !has_solver() {
        return;
    }
    let c = Checker::new(ANY, Integers::Machine).unwrap();
    for expr in [
        "x+1",
        "x-1",
        "-1*x",
        "x * -9223372036854775808",
        "(x+1)-1",
        "(x*2)/2",
        "if x<0 {x+1} else {x}",
        "max(x, x-1)",
    ] {
        assert_eq!(c.check(&reveal(expr), &z3), Ok(Denied), "{expr}");
    }
    for src in [
        "input x: Int; let dead=x+1; reveal 0 to r;",
        "input x: Int; reveal x+1 to r when false;",
    ] {
        assert_eq!(c.check(src, &z3), Ok(Denied));
    }
    for expr in [
        "x-x",
        "x/1",
        "x/3",
        "x*0",
        "x + (1-1)",
        "min(x, -9223372036854775808)",
    ] {
        assert_eq!(c.check(&reveal(expr), &z3), Ok(Verified), "{expr}");
    }
    let math = Checker::new(
        "input x: Int; observer r budget unlimited; allow r x;",
        Integers::Mathematical,
    )
    .unwrap();
    assert_eq!(math.check(&reveal("x+1"), &z3), Ok(Verified));
}

#[test]
fn assumptions_cannot_hide_their_own_overflow() {
    if !has_solver() {
        return;
    }
    for clause in [
        "assume x+1 < 8;",
        "let t=x-1;",
        "allow r x*2;",
        "knows r x+1;",
    ] {
        let c = Checker::new(&format!("{ANY} {clause}"), Integers::Machine).unwrap();
        assert_eq!(c.check(&reveal("0"), &z3), Ok(Denied), "{clause}");
    }
    let c = Checker::new(
        &format!("{ANY} assume x<9223372036854775807;"),
        Integers::Machine,
    )
    .unwrap();
    assert_eq!(c.check(&reveal("x+1"), &z3), Ok(Verified));
    let c = Checker::new(
        &format!("{ANY} assume x > -9223372036854775808;"),
        Integers::Machine,
    )
    .unwrap();
    assert_eq!(c.check(&reveal("-1*x"), &z3), Ok(Verified));
}

#[test]
fn range_proof_never_grants_permission_or_resets_history() {
    if !has_solver() {
        return;
    }
    let c = Checker::new(
        include_str!("../../examples/fees/fees.rpl"),
        Integers::Machine,
    )
    .unwrap();
    let first = include_str!("../../examples/fees/first.ras");
    let next = include_str!("../../examples/fees/second.ras");
    let mut s = c.session();
    assert_eq!(c.check(next, &z3), Ok(Verified));
    assert_eq!(s.admit(first, &z3), Ok(Verified));
    assert_eq!(s.admit(next, &z3), Ok(Denied));
    assert_eq!(s.admit(first, &z3), Ok(Verified));
    let c = Checker::new(
        "input x: Int; observer r budget unlimited;",
        Integers::Machine,
    )
    .unwrap();
    assert_eq!(c.check(&reveal("x/2"), &z3), Ok(Denied));
    let c = Checker::new(
        "input x: Int; observer r budget 0; allow r x;",
        Integers::Machine,
    )
    .unwrap();
    assert_eq!(c.check(&reveal("x/2"), &z3), Ok(Denied));
}
