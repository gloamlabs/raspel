//! These tests must run even when the host has no solver installed.
use raspel::api::{
    machine_snapshot, Checker, Integers,
    Verdict::{self, Denied, Verified},
};

const ANY: &str = "input x: Int; observer r budget 64; allow r x;";
const FEES: &str = include_str!("../../examples/fees/fees.rpl");
const FIRST: &str = include_str!("../../examples/fees/first.ras");
const SECOND: &str = include_str!("../../examples/fees/second.ras");

fn check(policy: &str, source: &str) -> Result<Verdict, String> {
    Checker::new(policy, Integers::Machine)?.check_machine(source)
}

fn query(expr: &str) -> String {
    format!("input x: Int; reveal {expr} to r;")
}

#[test]
fn eager_intermediates_and_validation_are_mandatory() {
    for expr in [
        "x+1",
        "x-1",
        "(x*2)/2",
        "(x+1)-1",
        "x * -1",
        "max(x,x-1)",
        "if x<0 {x+1} else {x}",
        "0-(-9223372036854775808)",
    ] {
        assert_eq!(check(ANY, &query(expr)), Ok(Denied), "{expr}");
    }
    for src in [
        "input x: Int; let unused=x+1; reveal 0 to r;",
        "input x: Int; reveal x+1 to r when false;",
    ] {
        assert_eq!(check(ANY, src), Ok(Denied));
    }
    for extra in [
        "assume x < 4; assume x+1 < 8;",
        "allow r x*2;",
        "let unused=x-1;",
        "knows r x+1;",
    ] {
        assert_eq!(
            check(&format!("{ANY} {extra}"), &query("0")),
            Ok(Denied),
            "{extra}"
        );
    }
    let limited = format!("{ANY} assume x < 9223372036854775807;");
    assert_eq!(check(&limited, &query("(x+1)-1")), Ok(Verified));
    for expr in ["x-x", "x*0", "x/3", "x/2*2", "min(x,-9223372036854775808)"] {
        assert_eq!(check(ANY, &query(expr)), Ok(Verified), "{expr}");
    }
}

#[test]
fn cancellation_and_verifier_precision_do_not_change_machine_semantics() {
    let inputs = "input x: Int; input y: Int;";
    let limit = 1i64 << 60;
    let p = format!(
        "{inputs} assume x>=-{limit} && x<={limit} && y>=-{limit} && y<={limit};
        observer r budget 0;"
    );
    let src = format!("{inputs} reveal (x+y)-x-y to r;");
    assert_eq!(check(&p, &src), Ok(Verified));
    assert_eq!(
        check(&format!("{inputs} observer r budget 0;"), &src),
        Ok(Denied)
    );
    // The coefficient grows beyond i128. Interval fallback still proves zero.
    let expr = "x * 9223372036854775807 * 9223372036854775807 * 9223372036854775807";
    assert_eq!(
        check(&format!("{ANY} assume x==0;"), &query(expr)),
        Ok(Verified)
    );
    assert_eq!(
        check(&format!("{ANY} assume x==1;"), &query(expr)),
        Ok(Denied)
    );
}

#[test]
fn compare_with_exhaustive_concrete_floor_division_and_support() {
    for k in -3..=3 {
        for divisor in 1..=4 {
            for threshold in [-3, 0, 2] {
                let expr = format!("(x * {k} - 1) / {divisor} >= {threshold}");
                let yes = (-5i128..=5)
                    .filter(|x| (x * k - 1).div_euclid(divisor) >= threshold)
                    .count();
                let support = if yes == 0 || yes == 11 {
                    11
                } else {
                    yes.min(11 - yes)
                };
                for floor in [2, 3, 5, 6, 11, 12] {
                    let policy = format!(
                        "input x: Int; assume x>=-5 && x<=5;
                        observer r budget 1; allow r {expr}; retain r {floor} values of x;"
                    );
                    let expected = if support >= floor { Verified } else { Denied };
                    assert_eq!(check(&policy, &query(&expr)), Ok(expected), "{policy}");
                }
            }
        }
    }
}

#[test]
fn projection_counts_distinct_values_and_combines_disconnected_regions() {
    let inputs = "input x: Int; input b: Bool;";
    let p = format!(
        "{inputs} assume x>=0 && x<=3; assume b || !b;
        observer r budget 1; allow r x>=2; allow r b;"
    );
    let half = format!("{inputs} reveal x>=2 to r;");
    let bit = format!("{inputs} reveal b to r;");
    for (rule, answer) in [
        ("retain r 2 values of x;", Verified),
        ("retain r 3 values of x;", Denied),
        ("retain r 3 values of x*2;", Denied),
        ("preserve r x;", Denied),
        ("preserve r x*2;", Denied),
    ] {
        let policy = format!("{p} {rule}");
        assert_eq!(check(&policy, &half), Ok(answer), "{rule}");
        assert_eq!(check(&policy, &bit), Ok(Verified), "{rule}");
    }
    let p = "input x: Int; observer r budget 1; allow r x<0; retain r 4294967295 values of x;";
    assert_eq!(check(p, &query("x<0")), Ok(Verified));
    let p = format!("{ANY} retain r 2 values of x;");
    assert_eq!(check(&p, &query("x")), Ok(Denied));
    assert_eq!(check(&format!("{p} knows r x;"), &query("0")), Ok(Denied));
    assert_eq!(
        machine_snapshot(&format!("{p} assume x==0;"), None),
        Ok(None)
    );
}

#[test]
fn wide_injective_images_and_conditional_independence() {
    let p = "input x: Int; assume x>=-10000000000 && x<=10000000000;
        observer r budget 1; allow r x<0; retain r 4294967295 values of x * -3 + 5;";
    assert_eq!(check(p, &query("x<0")), Ok(Verified));
    let p = "input x: Int; input y: Int; observer r budget 64; allow r x; preserve r y;";
    let src = "input x: Int; input y: Int; reveal x to r;";
    assert_eq!(check(p, src), Ok(Verified));
    let small = format!("{p} assume x>=0 && x<=1 && y>=0 && y<=1;");
    for link in ["assume x==y;", "knows r x+y;"] {
        assert_eq!(check(&format!("{small} {link}"), src), Ok(Denied));
    }
}

#[test]
fn authority_budget_presence_and_coalition_are_independent() {
    let none = "input x: Int; observer r budget 1;";
    assert_eq!(check(none, &query("x / 2")), Ok(Denied));
    assert_eq!(
        check(none, "input x: Int; reveal false to r when x<0;"),
        Ok(Denied)
    );
    assert_eq!(
        check(none, "input x: Int; reveal x to r when false;"),
        Ok(Verified)
    );
    let p = "input x: Int; observer r budget 0; allow r x;";
    assert_eq!(check(p, &query("x / 2")), Ok(Denied));
    let p = format!("{p} knows r x>=0;");
    assert_eq!(check(&p, &query("x / 3 >= 0")), Ok(Verified));
    let policy = include_str!("../../examples/symbolic/eligibility.rpl");
    let mut s = Checker::new(policy, Integers::Machine).unwrap().session();
    assert_eq!(
        s.admit_machine(include_str!("../../examples/session/adult.ras")),
        Ok(Verified)
    );
    assert_eq!(
        s.admit_machine(include_str!("../../examples/session/over21.ras")),
        Ok(Denied)
    );
}

#[test]
fn session_and_browser_frames_reprove_the_joint_trace() {
    let c = Checker::new(FEES, Integers::Machine).unwrap();
    let mut s = c.session();
    assert_eq!(c.check_machine(SECOND), Ok(Verified));
    assert_eq!(s.admit_machine(FIRST), Ok(Verified));
    assert!(s.admit_machine("broken").is_err());
    assert_eq!(s.admit_machine(SECOND), Ok(Denied));
    assert_eq!(s.admit_machine(FIRST), Ok(Verified));
    let initial = machine_snapshot(FEES, None).unwrap().unwrap();
    let saved = machine_snapshot(FEES, Some((&initial, FIRST)))
        .unwrap()
        .unwrap();
    assert_eq!(machine_snapshot(FEES, Some((&saved, SECOND))), Ok(None));
    assert!(machine_snapshot(&format!("{FEES} "), Some((&saved, FIRST))).is_err());
    for broken in [
        &saved[1..],
        &saved[..saved.len() - 1],
        &format!("{saved}x"),
        &saved.replace("\ni64\n", "\nmath\n"),
    ] {
        assert!(machine_snapshot(FEES, Some((broken, FIRST))).is_err());
    }
    let mut ledger = saved;
    for _ in 1..64 {
        ledger = machine_snapshot(FEES, Some((&ledger, FIRST)))
            .unwrap()
            .unwrap();
    }
    assert!(machine_snapshot(FEES, Some((&ledger, FIRST))).is_err());
    assert!(machine_snapshot(FEES, Some((&initial, &" ".repeat(65536)))).is_err());
}

#[test]
fn no_fallback_or_vacuous_success() {
    for expr in ["x*x", "x/0", "x/-1", "9223372036854775808"] {
        assert!(check(ANY, &query(expr)).is_err());
    }
    assert!(check(
        "input x: Text; observer r budget 1;",
        &query("0").replace("Int", "Text")
    )
    .is_err());
    assert!(check(ANY, "input x: Int; request x by r when true;").is_err());
    assert!(check(&format!("{ANY} assume x>3 && x<4;"), &query("0")).is_err());
    assert!(Checker::new(ANY, Integers::Mathematical)
        .unwrap()
        .check_machine(&query("0"))
        .is_err());
    let inputs: String = (0..65).map(|i| format!("input x{i}: Int;")).collect();
    assert!(check(
        &format!("{inputs} observer r budget 0;"),
        &format!("{inputs} reveal 0 to r;")
    )
    .unwrap_err()
    .contains("limit"));
    // A proof that needs more cells than the local budget must never
    // generalize from the cells it managed to visit.
    let p =
        "input x: Int; input y: Int; observer r budget 64; allow r x; retain r 2 values of x / 2;";
    assert!(check(p, "input x: Int; input y: Int; reveal x to r;")
        .unwrap_err()
        .contains("limit"));
}
