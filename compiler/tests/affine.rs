use raspel::api::{
    z3, Checker, Integers,
    Verdict::{self, Denied, Verified},
};
use std::process::Command;

const RULES: &str = include_str!("../../examples/payroll/ledger.rpl");
const TOTAL: &str = include_str!("../../examples/payroll/total.ras");
const SUBTOTAL: &str = include_str!("../../examples/payroll/subtotal.ras");
const INPUTS: &str = "input x: Int; input y: Int;";
fn offline(_: &str) -> Result<String, String> {
    panic!("unexpected solver call")
}
fn checker(rules: &str) -> Checker {
    Checker::new(
        &format!("{INPUTS} observer a budget unlimited; {rules}"),
        Integers::Mathematical,
    )
    .unwrap()
}
fn reveal(expr: &str) -> String {
    format!("{INPUTS} reveal {expr} to a;")
}

#[test]
fn cumulative_payroll_and_rollback() {
    let c = Checker::new(RULES, Integers::Mathematical).unwrap();
    assert_eq!(c.check_affine(SUBTOTAL), Ok(Verified));
    let mut s = c.session();
    assert_eq!(s.admit(TOTAL, &offline), Ok(Verified));
    assert_eq!(s.admit(SUBTOTAL, &offline), Ok(Denied));
    assert_eq!(s.admit(TOTAL, &offline), Ok(Verified));
    assert_eq!(s.admit(SUBTOTAL, &offline), Ok(Denied));
}

#[test]
fn span_and_baseline_are_distinct_from_permissions() {
    let c = checker("allow a -2 * x + 4 * y; retain a 4294967295 values of x;");
    assert_eq!(c.check(&reveal("x - y * 2 + 9"), &offline), Ok(Verified));
    assert_eq!(c.check(&reveal("x - y"), &offline), Ok(Denied));
    assert_eq!(c.check(&reveal("x - x"), &offline), Ok(Verified));
    let c = checker("knows a x; allow a x+y; retain a 2 values of y;");
    assert_eq!(c.check(&reveal("y"), &offline), Ok(Denied));
    assert_eq!(c.check(&reveal("x"), &offline), Ok(Verified));
    let c = checker("knows a x; allow a x+y;");
    assert_eq!(c.check(&reveal("y"), &offline), Ok(Verified));
    let c = checker("observer b budget 0; knows b y; retain b 2 values of y;");
    assert_eq!(c.check(&reveal("0"), &offline), Ok(Denied));
}

#[test]
fn earlier_policy_registers_and_function_inlining() {
    let c = checker("let m = 3; let net = x - m * y; allow a net;");
    let src = format!(
        "fn adjust(u: Int, v: Int) -> Int {{ u - 3 * v }} {INPUTS} reveal adjust(x,y) to a;"
    );
    assert_eq!(c.check_affine(&src), Ok(Verified));
    assert_eq!(c.check_affine(&reveal("x - 2 * y")), Ok(Denied));
}

#[test]
fn coalition_joins_traces_and_known_facts() {
    let c = checker(
        "observer b budget unlimited; coalition team a b budget unlimited;
        allow a x+y; allow b x-y; allow team x; allow team y; retain team 2 values of x;",
    );
    assert_eq!(c.check(&reveal("x+y"), &offline), Ok(Verified));
    assert_eq!(
        c.check(&(reveal("x+y") + "reveal x-y to b;"), &offline),
        Ok(Denied)
    );
    let c = checker(
        "observer b budget 0; knows b y; coalition team a b budget unlimited;
        allow a x+y; allow team x; retain team 2 values of x;",
    );
    assert_eq!(c.check(&reveal("x+y"), &offline), Ok(Denied));
}

#[test]
fn every_finite_cap_excludes_new_unbounded_affine_information() {
    let c = Checker::new(
        &format!("{INPUTS} observer a budget 4294967295; knows a x; allow a y;"),
        Integers::Mathematical,
    )
    .unwrap();
    assert_eq!(c.check(&reveal("y*2"), &offline), Ok(Denied));
    assert_eq!(c.check(&reveal("x*2"), &offline), Ok(Verified));
}

#[test]
fn syntax_and_domain_errors_never_reach_a_solver() {
    assert!(Checker::new(RULES, Integers::Machine).is_err());
    let m = Checker::new("input x: Int; observer a budget 2;", Integers::Machine).unwrap();
    assert!(m.check("input x: Int; reveal x+1 to a;", &offline).is_err());
    assert!(m.check_affine("input x: Int; reveal x to a;").is_err());
    for expr in [
        "x*y",
        "x/0",
        "x/-1",
        "x/y",
        "true+x",
        "max(x,true)",
        "min(x)",
        "x%5",
        "x * (y+1)",
    ] {
        assert!(
            checker("").check(&reveal(expr), &offline).is_err(),
            "{expr}"
        );
    }
}

#[test]
fn unsupported_and_overflow_require_fallback() {
    for (rules, expr) in [
        ("preserve a x;", "x+2*y"),
        ("assume x >= 0;", "x+y"),
        ("", "x/2"),
        ("", "min(x,y)"),
        ("", "x * -9223372036854775808 * -9223372036854775808 * -2"),
        ("", "x * -9223372036854775808 * -9223372036854775808 * 2"),
    ] {
        let c = checker(&format!("allow a {expr}; {rules}"));
        let src = reveal(expr);
        assert!(c.check_affine(&src).is_err(), "{expr}");
        assert_eq!(
            c.check(&src, &|_| Err("offline".into())),
            Err("offline".into()),
            "{expr}"
        );
    }
}

fn has_z3() -> bool {
    Command::new(std::env::var_os("RASPEL_Z3").unwrap_or_else(|| "z3".into()))
        .arg("-version")
        .output()
        .is_ok()
}

#[test]
fn compare_independent_solver_queries() {
    if !has_z3() {
        return;
    }
    for expr in ["x", "y", "x+y", "x-y", "2*x+2*y+1", "0", "y-x*3"] {
        for rules in [
            "allow a x+y;",
            "allow a x; allow a y; retain a 2 values of x;",
            "knows a y; allow a x-y; retain a 2 values of x+y;",
        ] {
            let src = reveal(expr);
            let fast = checker(rules).check(&src, &offline).unwrap();
            // A tautology keeps the domain but forces the general verifier.
            let slow = checker(&format!("{rules} assume x==x;"))
                .check(&src, &z3)
                .unwrap();
            assert_eq!(fast, slow, "{rules} {expr}");
        }
    }
}

#[test]
fn floor_division_piecewise_and_constrained_domains() {
    if !has_z3() {
        return;
    }
    for (rules, expr, want) in [
        ("assume x == -3;", "x/2 == -2", Verified),
        ("assume x == -3;", "if x/2 == -2 { y } else { 0 }", Denied),
        ("allow a x; allow a y;", "min(x,max(x,y))", Verified),
        (
            "allow a x+y; assume x>=0 && y>=0; retain a 2 values of x;",
            "x+y",
            Denied,
        ),
        ("allow a x+2*y; preserve a x;", "x+2*y", Denied),
    ] {
        let verdict: Verdict = checker(rules).check(&reveal(expr), &z3).unwrap();
        assert_eq!(verdict, want, "{rules} {expr}");
    }
}

#[test]
fn thresholds_count_every_value_and_include_program_cuts() {
    let rules = "input x: Int; assume 0 <= x && x <= 1000000000; observer a budget 2;
        allow a x >= 500; allow a x >= 501; retain a 5 values of x;";
    let c = Checker::new(rules, Integers::Mathematical).unwrap();
    let mut s = c.session();
    let one = "input x: Int; reveal x>=500 to a;";
    let two = "input x: Int; reveal x>=501 to a;";
    assert_eq!(c.check(two, &offline), Ok(Verified));
    assert_eq!(s.admit(one, &offline), Ok(Verified));
    assert_eq!(s.admit(two, &offline), Ok(Denied));
    assert_eq!(s.admit(one, &offline), Ok(Verified));
    assert_eq!(
        c.check("input x: Int; reveal x>=1234 to a;", &offline),
        Ok(Denied)
    );
    let empty = Checker::new(&rules.replace("1000000000", "-1"), Integers::Mathematical).unwrap();
    assert!(empty
        .check(one, &offline)
        .unwrap_err()
        .contains("empty input domain"));
    let unbounded = Checker::new(
        &rules.replace(" && x <= 1000000000", ""),
        Integers::Mathematical,
    )
    .unwrap();
    assert_eq!(
        unbounded.check(one, &|_| Err("fallback".into())),
        Err("fallback".into())
    );
}

#[test]
fn interval_decisions_match_exhaustive_counts() {
    for n in [12, 520, 1000] {
        for k in [1, 2, 4, 7] {
            let rules = format!(
                "input x: Int; assume x>=-1 && x<={n}; observer a budget 2;
              allow a x>=4; allow a x>=9; retain a {k} values of x;"
            );
            let c = Checker::new(&rules, Integers::Mathematical).unwrap();
            for cut in [4, 9] {
                let mut counts = [0; 4];
                for i in -1..=n {
                    counts[usize::from(i >= 4) * 2 + usize::from(i >= cut)] += 1;
                }
                let ok = counts.iter().all(|&v| v == 0 || v >= k);
                let p = format!("input x: Int; reveal x>=4 to a; reveal x>={cut} to a;");
                assert_eq!(
                    c.check(&p, &offline),
                    Ok(if ok { Verified } else { Denied })
                );
            }
        }
    }
}

#[test]
fn persistent_cli_reuses_equivalent_rows_and_refuses_a_joint_leak() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!(
        "raspel-ledger-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("rules"), RULES).unwrap();
    fs::write(dir.join("total"), TOTAL).unwrap();
    fs::write(dir.join("subtotal"), SUBTOTAL).unwrap();
    fs::write(
        dir.join("repeat"),
        TOTAL.replace(
            "base + overtime + bonus",
            "2 * (base + overtime + bonus) + 3",
        ),
    )
    .unwrap();
    let run = |args: &[&str], code: i32| {
        let result = Command::new(env!("CARGO_BIN_EXE_raspelc"))
            .current_dir(&dir)
            .env("RASPEL_Z3", dir.join("missing"))
            .arg("session")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(code), "{result:?}");
        String::from_utf8(result.stdout).unwrap()
    };
    run(&["init", "--math-int", "rules", "ledger"], 0);
    run(&["step", "ledger", "total"], 0);
    assert!(run(&["step", "ledger", "repeat"], 0).contains("UNCHANGED"));
    let snapshot = || fs::read(dir.join("ledger/history.rsession")).unwrap();
    let old = snapshot();
    assert!(run(&["step", "ledger", "subtotal"], 1).contains("DENY finance"));
    assert_eq!(snapshot(), old);
    fs::remove_dir_all(dir).unwrap();
}
