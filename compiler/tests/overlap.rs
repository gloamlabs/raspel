use raspel::api::{
    Checker,
    Integers::{Machine, Mathematical},
    Verdict::{self, Denied, Verified},
};
use std::collections::{BTreeMap, BTreeSet};

const POLICY: &str = include_str!("../../examples/overlap/reports.rpl");
const FIRST: &str = include_str!("../../examples/overlap/first.ras");
const SECOND: &str = include_str!("../../examples/overlap/second.ras");
const BOTH: &str = include_str!("../../examples/overlap/both.ras");
const SAFE: &str = include_str!("../../examples/overlap/boundary.ras");
const INPUTS: &str = "input x: Int; input y: Int; input z: Int;";
const DOMAIN: &str = "assume x>=0 && x<=2 && y>=0 && y<=2 && z>=0 && z<=2;";
const PAIRS: &str = "allow r x+y; allow r y+z;";
fn offline(_: &str) -> Result<String, String> {
    panic!("unexpected solver call")
}
fn prove(extra: &str, trace: &str) -> Result<Verdict, String> {
    let p = format!("{INPUTS} {DOMAIN} observer r budget unlimited; {extra}");
    Checker::new(&p, Mathematical)
        .unwrap()
        .check_sums(&format!("{INPUTS} {trace}"))
}

#[test]
fn large_crossing_sums_project_onto_the_shared_amount() {
    let c = Checker::new(POLICY, Mathematical).unwrap();
    assert!(c.check_nested(BOTH).is_err());
    assert_eq!(c.check_sums(FIRST), Ok(Verified));
    assert_eq!(c.check_sums(SECOND), Ok(Verified));
    let why = c.explain(BOTH, &offline).unwrap();
    assert_eq!(why.verdict, Denied);
    assert!(why.lines[0].contains("support=3000 (policy line 12) | overlapping sums, no solver"));
    assert_eq!(c.check_sums(&BOTH.replace("23000", "25000")), Ok(Verified));
    assert!(Checker::new(POLICY, Machine)
        .unwrap()
        .check_sums(BOTH)
        .is_err());
    let mut session = c.session();
    assert_eq!(session.admit(FIRST, &offline), Ok(Verified));
    assert_eq!(session.admit(SECOND, &offline), Ok(Denied));
    assert_eq!(session.admit(SAFE, &offline), Ok(Verified));
}

#[test]
fn overlap_is_not_a_disjoint_permission_cover() {
    let query = "reveal x+y+z >= 2 to r;";
    // (0,1,0) and (1,0,1) have identical pair sums and different answers.
    // The strict API abstains when raw grants might still suffice.
    assert!(prove(PAIRS, query).is_err());
    assert_eq!(prove(&format!("{PAIRS} allow r y;"), query), Ok(Verified));
    // A third pair also determines the total, by halving their sum.
    assert_eq!(prove(&format!("{PAIRS} allow r z+x;"), query), Ok(Verified));
    assert_eq!(
        prove("allow r x+y >= 1; allow r y+z >= 1;", query),
        Ok(Denied)
    );
}

#[test]
fn holes_survive_projection_and_slice_union() {
    // x+y=2 and y+z=2 imply x=z. The support of x+z is {0,2,4}.
    // The other views also have at least three values.
    let q = "reveal x+y==2 to r; reveal y+z==2 to r;";
    for (k, want) in [(3, Verified), (4, Denied)] {
        assert_eq!(
            prove(&format!("{PAIRS} retain r {k} values of x+z;"), q),
            Ok(want)
        );
    }
    // Constraining both pair sums gives a single view with the same holes.
    let rules = format!("{PAIRS} assume x+y==2 && y+z==2; retain r 4 values of x+z;");
    assert_eq!(prove(&rules, q), Ok(Denied));
    assert_eq!(
        prove(&rules.replace("4 values", "3 values"), q),
        Ok(Verified)
    );
}

#[test]
fn private_slices_do_not_become_knowledge_or_new_authority() {
    // Three pair tests force a triangular layout even though these tests
    // are constant. The internal slice is x. Nothing permits revealing x.
    let known = "knows r x+y>=0; knows r y+z>=0; knows r x+z>=0;";
    let q = "reveal x==1 to r;";
    assert_eq!(prove(known, q), Ok(Denied));
    assert_eq!(
        prove(&format!("{known} allow r x; preserve r x;"), q),
        Ok(Denied)
    );
    let p = format!("{INPUTS} {DOMAIN} observer r budget 0; {known} allow r x;");
    let c = Checker::new(&p, Mathematical).unwrap();
    assert_eq!(c.check_sums(&format!("{INPUTS}{q}")), Ok(Denied));
    assert_eq!(
        prove(
            &format!("{known} retain r 3 values of x;"),
            "reveal y+z>=0 to r;"
        ),
        Ok(Verified)
    );
    assert_eq!(
        prove(
            &format!("{known} retain r 4 values of z;"),
            "reveal y+z>=0 to r;"
        ),
        Ok(Denied)
    );
}

#[test]
fn every_slice_must_be_considered() {
    let p = format!(
        "{INPUTS} {DOMAIN} observer r budget 3; {PAIRS} allow r x+z; retain r 2 values of x;"
    );
    let q = format!("{INPUTS} reveal x+y==2 to r; reveal y+z==2 to r; reveal z+x==2 to r;");
    let c = Checker::new(&p, Mathematical).unwrap();
    let why = c.explain(&q, &offline).unwrap();
    assert_eq!(why.verdict, Denied);
    assert!(why.lines[0].contains("support=1"));
    assert!(why.lines[0].contains("overlapping sums (sliced)"));
    // Inconsistent parity in all slices must never yield vacuous success.
    let impossible = format!("{p} assume x+y==1 && y+z==1 && z+x==1;");
    let empty = Checker::new(&impossible, Mathematical).unwrap();
    assert!(empty
        .check_sums(&q)
        .unwrap_err()
        .contains("empty input domain"));
    let wide = Checker::new(&p.replace("<=2", "<=256"), Mathematical).unwrap();
    assert!(wide.check_sums(&q).is_err());
    assert_eq!(
        wide.check(&q, &|_| Err("general prover".into())),
        Err("general prover".into())
    );
}

#[test]
fn joint_views_of_two_report_recipients() {
    let rules = format!(
        "{INPUTS} {DOMAIN} observer a budget 1; observer b budget 1;
        allow a x+y>=3; allow b y+z>=2; coalition readers a b budget 2;
        allow readers x+y; allow readers y+z; retain readers 2 values of y;"
    );
    let c = Checker::new(&rules, Mathematical).unwrap();
    let mut s = c.session();
    assert_eq!(
        s.admit(&format!("{INPUTS} reveal x+y>=3 to a;"), &offline),
        Ok(Verified)
    );
    assert_eq!(
        s.admit(&format!("{INPUTS} reveal y+z>=2 to b;"), &offline),
        Ok(Denied)
    );
}

#[test]
fn differential_overlapping_views_on_signed_inputs() {
    // Always include x+y and y+z. Every other case also uses x+z,
    // so half require slicing. Conditional bounds discard some slices.
    let terms = ["x", "y", "z", "x+y", "y+z", "x+y+z", "x+z"];
    let mut seed = 57921_u32;
    let mut draw = |n| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as usize % n
    };
    let mut passed = [0; 2];
    for i in 0..1024 {
        let cycle = i % 2;
        let target = draw(6 + cycle);
        let prior = draw(6 + cycle);
        let k = draw(6) + 1;
        let bits = draw(3);
        let a = draw(9) as i32 - 4;
        let b = draw(9) as i32 - 4;
        let cap = draw(5) as i32 - 2;
        let extra = if cycle == 1 { "allow r x+z;" } else { "" };
        let policy = format!(
            "{INPUTS} assume x>=-2 && x<=2 && y>=-2 && y<=2 && z>=-2 && z<=2;
          assume x+y<={cap} && y+z>=-3; observer r budget {bits}; {PAIRS} {extra}
          knows r {} != 0; retain r {k} values of {};",
            terms[prior], terms[target]
        );
        let q = format!("{INPUTS} reveal x+y >= {a} to r; reveal {b} == y+z to r;");
        let mut cells = BTreeMap::new();
        for x in -2..=2 {
            for y in -2..=2 {
                for z in -2..=2 {
                    if x + y > cap || y + z < -3 {
                        continue;
                    }
                    let values = [x, y, z, x + y, y + z, x + y + z, x + z];
                    cells
                        .entry(values[prior] != 0)
                        .or_insert_with(BTreeMap::new)
                        .entry((x + y >= a, y + z == b))
                        .or_insert_with(BTreeSet::new)
                        .insert(values[target]);
                }
            }
        }
        let ok = cells
            .values()
            .all(|group| group.len() <= 1 << bits && group.values().all(|set| set.len() >= k));
        let c = Checker::new(&policy, Mathematical).unwrap();
        assert_eq!(
            c.check_sums(&q),
            Ok(if ok { Verified } else { Denied }),
            "{policy}\n{q}"
        );
        passed[cycle] += usize::from(ok);
    }
    for count in passed {
        assert!((50..450).contains(&count), "{count}");
    }
}

#[test]
fn history_distinguishes_different_slices_and_rollback_preserves_the_prefix() {
    use std::{fs, process::Command};
    let p = format!(
        "{INPUTS} {} observer r budget 2; allow r x;
        knows r x+y>=0; knows r y+z>=0; knows r x+z>=0; retain r 2 values of x;",
        DOMAIN.replace("<=2", "<=5")
    );
    let dir = std::env::temp_dir().join(format!("raspel-overlap-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("rules"), p).unwrap();
    for (name, test) in [("first", "x>=3"), ("repeat", "x<3"), ("second", "x>=4")] {
        fs::write(dir.join(name), format!("{INPUTS} reveal {test} to r;")).unwrap();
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
    run(&["init", "--math-int", "rules", "ledger"], 0);
    assert!(run(&["step", "ledger", "first"], 0).contains("REFINES r | overlapping sums (sliced)"));
    assert!(run(&["step", "ledger", "repeat"], 0).contains("retained=1"));
    let snapshot = || fs::read(dir.join("ledger/history.rsession")).unwrap();
    let old = snapshot();
    assert!(run(&["step", "ledger", "second"], 1).contains("support=1"));
    assert_eq!(old, snapshot());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unrelated_columns_do_not_mask_a_small_cycle() {
    let spare = (0..61)
        .map(|i| format!("input spare{i}: Int; assume spare{i}==0;"))
        .collect::<String>();
    let p =
        format!("{spare} {INPUTS} {DOMAIN} observer r budget 2; {PAIRS} retain r 3 values of x+z;");
    let c = Checker::new(&p, Mathematical).unwrap();
    assert_eq!(
        c.check_sums(&format!("{INPUTS} reveal x+y==2 to r; reveal y+z==2 to r;")),
        Ok(Verified)
    );
}
