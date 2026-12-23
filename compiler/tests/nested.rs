use raspel::api::{
    Checker,
    Integers::{Machine, Mathematical},
    Verdict::{self, Denied, Verified},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    process::Command,
};

const POLICY: &str = include_str!("../../examples/receipts/lender.rpl");
const PAYMENT: &str = include_str!("../../examples/receipts/receipt.ras");
const BALANCE: &str = include_str!("../../examples/receipts/balance.ras");
const BOTH: &str = include_str!("../../examples/receipts/both.ras");
const BOUNDARY: &str = include_str!("../../examples/receipts/boundary.ras");
const INPUTS: &str = "input x: Int; input y: Int; input z: Int;";
const DOMAIN: &str = "assume x>=0 && x<=4 && y>=0 && y<=4 && z>=0 && z<=4;";

fn offline(_: &str) -> Result<String, String> {
    panic!("unexpected solver call")
}
fn strict(policy: &str, source: &str) -> Result<Verdict, String> {
    Checker::new(policy, Mathematical)
        .unwrap()
        .check_nested(source)
}
fn check(rules: &str, expr: &str) -> Result<Verdict, String> {
    strict(
        &format!("{INPUTS} {DOMAIN} observer r budget unlimited; {rules}"),
        &format!("{INPUTS} reveal {expr} to r;"),
    )
}

#[test]
fn receipts_check_both_answers_and_both_orders() {
    let c = Checker::new(POLICY, Mathematical).unwrap();
    for (prior, next) in [(PAYMENT, BALANCE), (BALANCE, PAYMENT)] {
        let mut s = c.session();
        assert_eq!(s.admit(prior, &offline), Ok(Verified));
        assert_eq!(s.admit(next, &offline), Ok(Denied));
        assert_eq!(s.admit(prior, &offline), Ok(Verified));
    }
    let why = c.explain(BOTH, &offline).unwrap();
    assert_eq!(why.verdict, Denied);
    assert!(why.lines[0].contains("support=3000 (policy line 9)"));
    let mut s = c.session();
    assert_eq!(s.admit(PAYMENT, &offline), Ok(Verified));
    assert_eq!(s.admit(BOUNDARY, &offline), Ok(Verified));
    assert_eq!(
        strict(POLICY, &BOTH.replace("33000", "35000")),
        Ok(Verified)
    );
    assert_eq!(
        strict(
            &POLICY.replace("5000 values", "5001 values"),
            &BOTH.replace("33000", "35000")
        ),
        Ok(Denied)
    );
}

#[test]
fn cli_retains_only_distinctions_and_denial_never_commits() {
    let dir = std::env::temp_dir().join(format!("raspel-nested-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for (name, data) in [
        ("policy", POLICY),
        ("payment", PAYMENT),
        ("balance", BALANCE),
        ("boundary", BOUNDARY),
        (
            "repeat",
            &PAYMENT.replace("payment >= 30000", "30000 > payment"),
        ),
    ] {
        fs::write(dir.join(name), data).unwrap();
    }
    let run = |args: &[&str], code: i32| {
        let out = Command::new(env!("CARGO_BIN_EXE_raspelc"))
            .current_dir(&dir)
            .env("RASPEL_Z3", dir.join("missing"))
            .arg("session")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    run(&["init", "--math-int", "policy", "ledger"], 0);
    assert!(run(&["step", "ledger", "payment"], 0).contains("REFINES"));
    let snapshot = || fs::read(dir.join("ledger/history.rsession")).unwrap();
    let original = snapshot();
    assert!(run(&["step", "ledger", "balance"], 1).contains("support=3000"));
    assert_eq!(snapshot(), original);
    assert!(run(&["step", "ledger", "repeat"], 0).contains("retained=1"));
    assert!(run(&["step", "ledger", "boundary"], 0).contains("retained=2"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn disconnected_projections_do_not_fill_holes_or_double_count() {
    // x+y == 4 has five possible x; the complementary cell projects
    // several intervals onto the same five values, never more.
    for (k, want) in [(5, Verified), (6, Denied)] {
        assert_eq!(
            check(
                &format!("allow r x+y; retain r {k} values of x;"),
                "x+y != 4"
            ),
            Ok(want)
        );
    }
    // Each of the two baseline classes must pass even for an idle reader.
    // The non-equal class has four values, the equal class has one.
    let p =
        format!("{INPUTS} {DOMAIN} observer r budget 0; knows r x != 2; retain r 2 values of x; observer other budget 1; allow other z;");
    assert_eq!(
        strict(&p, &format!("{INPUTS} reveal z>=2 to other;")),
        Ok(Denied)
    );
    assert_eq!(
        check("allow r x+y; preserve r x;", "x+y == 4"),
        Ok(Verified)
    );
    assert_eq!(check("allow r x+y; preserve r x;", "x+y == 3"), Ok(Denied));
    // On x+y == 4 and y != 2 the observer excludes x == 2.
    let p = format!(
        "{INPUTS} {DOMAIN} observer r budget unlimited; allow r x; allow r y; retain r 5 values of x;"
    );
    assert_eq!(
        strict(
            &p,
            &format!("{INPUTS} reveal x+y == 4 to r; reveal y != 2 to r;")
        ),
        Ok(Denied)
    );
}

#[test]
fn authority_is_separate_from_knowledge_and_trace_width() {
    assert_eq!(check("allow r x+y >= 4;", "x+y >= 3"), Ok(Denied));
    assert_eq!(check("allow r x+y >= 4;", "4 > x+y"), Ok(Verified));
    assert_eq!(check("knows r x+y >= 4;", "4 > x+y"), Ok(Verified));
    assert_eq!(
        check("allow r x+z; allow r y;", "9-x-z-y < 6"),
        Ok(Verified)
    );
    assert!(check("allow r x+y;", "x >= 3").is_err());
    for (budget, want) in [(1, Denied), (2, Verified)] {
        let p = format!("{INPUTS} {DOMAIN} observer r budget {budget}; allow r x; allow r y;");
        assert_eq!(
            strict(
                &p,
                &format!("{INPUTS} reveal x >= 2 to r; reveal x+y >= 4 to r;")
            ),
            Ok(want)
        );
    }
    assert_eq!(
        check(
            "allow r x+y >= 2; allow r x+y >= 3; retain r 3 values of x+y;",
            "x+y >= 3"
        ),
        Ok(Verified)
    );
}

#[test]
fn coalition_uses_joint_knowledge() {
    let p = format!(
        "{INPUTS} {DOMAIN} observer a budget 1; observer b budget 1; allow a x>=2; allow b x+y>=3;
       coalition both a b budget 2; allow both x; allow both y; retain both 2 values of x;"
    );
    let q = format!("{INPUTS} reveal x>=2 to a; reveal x+y>=3 to b;");
    assert_eq!(strict(&p, &q), Ok(Denied));
}

#[test]
fn bounded_inputs_can_have_a_sum_beyond_i64() {
    let p="input x: Int; input y: Int; assume x >= -9223372036854775808 && x <= 9223372036854775807;
           assume y >= 0 && y <= 9223372036854775807; observer r budget 1; allow r x+y; retain r 4294967295 values of x+y;";
    let q = "input x: Int; input y: Int; reveal x+y > 9223372036854775807 to r;";
    assert_eq!(strict(p, q), Ok(Verified));
    assert!(Checker::new(p, Machine).unwrap().check_nested(q).is_err());
    assert!(check("assume x+y > 8; allow r x;", "x >= 1")
        .unwrap_err()
        .contains("empty input domain"));
}

#[test]
fn unsupported_inputs_do_not_silently_pass() {
    assert!(check("allow r x+y; allow r y+z;", "x+y >= 2").is_err());
    assert!(check("allow r x;", "2*x >= 2").is_err());
    // The first coefficient is exactly i128::MIN. The second exceeds
    // i128::MAX. Both must abstain even with overflow checks enabled.
    for factor in [-2, 2] {
        let expr = format!("x * -9223372036854775808 * -9223372036854775808 * {factor} >= 0");
        assert!(check("allow r x;", &expr).unwrap_err().contains("fragment"));
    }
    assert!(check("allow r x;", "x*y >= 2").is_err());
    assert!(check("allow r x; assume x != 2;", "x >= 2").is_err());
    assert!(strict(
        &POLICY.replace(" && payment + rest <= 1000000000", ""),
        BOTH
    )
    .is_err());
    let p =
        format!("{INPUTS} {DOMAIN} observer r budget 1; allow r x+y; allow r y+z; assume x != 1;");
    assert_eq!(
        Checker::new(&p, Mathematical)
            .unwrap()
            .check(&format!("{INPUTS} reveal x+y >= 2 to r;"), &|_| Err(
                "fallback".into()
            )),
        Err("fallback".into())
    );
}

#[test]
fn exhausted_partition_does_not_authorize() {
    let mut p = String::new();
    let mut q = String::new();
    for i in 0..18 {
        p += &format!("input a{i}: Int;");
    }
    q += &p;
    p += "observer r budget unlimited;";
    for i in 0..18 {
        p += &format!("assume a{i}>=0 && a{i}<=1; allow r a{i};");
        q += &format!("reveal a{i}==1 to r;");
    }
    assert!(strict(&p, &q).unwrap_err().contains("limits"));
}

#[test]
fn differential_signed_domains_with_conditioned_sums() {
    let terms = ["x", "y", "z", "x+z", "x+y+z"];
    let ops = [">=", ">", "<=", "<", "==", "!="];
    let mut seed = 0x231254_u32;
    let mut pick = |n| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed as usize >> 8) % n
    };
    let mut passes = 0;
    for _ in 0..1024 {
        let mut test = || (pick(5), pick(6), pick(11) as i32 - 5);
        let [base, a, b] = [test(), test(), test()];
        let target = pick(5);
        let k = 1 + pick(7);
        let bits = pick(3);
        let expr = |(i, j, v): (usize, usize, i32)| format!("{} {} {v}", terms[i], ops[j]);
        let p = format!(
            "{INPUTS} assume x>=-2 && x<=2 && y>=-2 && y<=2 && z>=-2 && z<=2;
          assume x+z>=-3 && x+y+z<=4; observer r budget {bits}; knows r {};
          allow r x; allow r y; allow r z; retain r {k} values of {};",
            expr(base),
            terms[target]
        );
        let q = format!("{INPUTS} reveal {} to r; reveal {} to r;", expr(a), expr(b));
        let mut cells = BTreeMap::new();
        for x in -2..=2 {
            for y in -2..=2 {
                for z in -2..=2 {
                    if x + z < -3 || x + y + z > 4 {
                        continue;
                    }
                    let vals = [x, y, z, x + z, x + y + z];
                    let holds = |(i, j, v): (usize, usize, i32)| {
                        let n = vals[i];
                        [n >= v, n > v, n <= v, n < v, n == v, n != v][j]
                    };
                    cells
                        .entry(holds(base))
                        .or_insert_with(BTreeMap::new)
                        .entry((holds(a), holds(b)))
                        .or_insert_with(BTreeSet::new)
                        .insert(vals[target]);
                }
            }
        }
        let ok = cells.values().all(|answers| {
            answers.len() <= 1 << bits && answers.values().all(|set| set.len() >= k)
        });
        passes += usize::from(ok);
        assert_eq!(
            strict(&p, &q),
            Ok(if ok { Verified } else { Denied }),
            "{p}\n{q}"
        );
    }
    assert!((100..900).contains(&passes), "{passes}");
}

#[test]
fn failed_funds_answers_also_split_the_total() {
    let p = format!(
        "{INPUTS} assume x>=0 && y>=0 && z>=0 && x+y+z<=100000;
        observer r budget unlimited; allow r x+y+z; retain r 5000 values of x+y+z;"
    );
    let mut session = Checker::new(&p, Mathematical).unwrap().session();
    for (k, want) in [
        (20000, Verified),
        (15000, Verified),
        (10000, Verified),
        (12000, Denied),
        (5000, Verified),
    ] {
        let src = format!("{INPUTS} reveal x+y+z >= {k} to r;");
        assert_eq!(session.admit(&src, &offline), Ok(want));
    }
}

#[test]
fn negative_components_change_the_inference() {
    // With an offsetting debt, a low total no longer bounds the payment by 32,999.
    let policy = POLICY.replace("rest >= 0", "rest >= -2000");
    assert_eq!(strict(&policy, BOTH), Ok(Verified));
    assert_eq!(
        strict(&POLICY.replace("rest >= 0", "rest >= -1999"), BOTH),
        Ok(Denied)
    );
}

#[test]
fn derived_bounds_and_reordered_inputs_at_the_mask_limit() {
    let mut p = String::new();
    let mut q = String::new();
    for i in 0..64 {
        p += &format!("input a{i}: Int;");
        q += &format!("input a{}: Int;", 63 - i);
    }
    for i in 0..64 {
        p += &format!("assume a{i} >= 0 && a{i} <= 5000;");
    }
    p += "observer r budget 2; allow r a0; allow r a63; retain r 10 values of a63;";
    q += "reveal a63 >= 100 to r; reveal a0+a63 >= 109 to r;";
    assert_eq!(strict(&p, &q), Ok(Denied));
    assert_eq!(strict(&p, &q.replace("109", "110")), Ok(Verified));
}
