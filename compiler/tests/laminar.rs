//! Floors over laminar sums of bounded mathematical Ints, decided without a
//! solver, checked against exhaustive enumeration and at the i64 edges.
use raspel::api::{
    Checker, Integers,
    Verdict::{self, Denied, Verified},
};
use std::collections::{BTreeMap, BTreeSet};

fn offline(_: &str) -> Result<String, String> {
    Err("solver unavailable in this test".into())
}

fn decide(policy: &str, program: &str) -> Result<(Verdict, Vec<String>), String> {
    let c = Checker::new(policy, Integers::Mathematical)?;
    let report = c.explain(program, &offline)?;
    Ok((report.verdict, report.lines))
}

fn laminar_line(lines: &[String]) -> bool {
    lines.iter().any(|l| l.contains("laminar sums, no solver"))
}

const BALANCE: &str = "input rest: Int; input pay: Int;\n\
assume rest >= 0 && rest <= 1000000000;\n\
assume pay >= 0 && pay <= 1000000000;\n\
assume rest + pay <= 1000000000;\n\
observer lender budget unlimited;\n\
allow lender rest; allow lender pay;\n";

fn balance(floor_total: u64, floor_pay: u64) -> String {
    format!("{BALANCE}retain lender {floor_total} values of rest + pay;\nretain lender {floor_pay} values of pay;\n")
}

fn reveal(lines: &[&str]) -> String {
    let mut s = String::from("input rest: Int; input pay: Int;\n");
    for l in lines {
        s.push_str(&format!("reveal {l} to lender;\n"));
    }
    s
}

#[test]
fn a_funds_refusal_after_a_receipt_pins_the_payment_and_is_denied() {
    // A receipt "paid at least 30,000" and an answer to "balance at least
    // 33,000" leave a payment still held in [30,000, 33,000): 3,000 values.
    let p = balance(1_000, 5_000);
    let (v, lines) = decide(&p, &reveal(&["pay >= 30000"])).unwrap();
    assert_eq!(v, Verified);
    assert!(laminar_line(&lines));
    let (v, lines) = decide(&p, &reveal(&["pay >= 30000", "rest + pay >= 33000"])).unwrap();
    assert_eq!(v, Denied, "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|l| l.contains("retain 5000 values | support=3000 (policy line 8)")),
        "{lines:?}"
    );
    // A wider gap keeps the payment's floor.
    let (v, _) = decide(&p, &reveal(&["pay >= 30000", "rest + pay >= 35000"])).unwrap();
    assert_eq!(v, Verified);
    // The order of the two questions does not matter.
    let (v, _) = decide(&p, &reveal(&["rest + pay >= 33000", "pay >= 30000"])).unwrap();
    assert_eq!(v, Denied);
}

#[test]
fn every_answer_is_counted_whichever_way_it_goes() {
    // Descending "at least" questions on the total: each one splits a cell
    // whether the answer is yes or no, so the fourth is denied.
    let p = balance(5_000, 1);
    let mut asked = vec![];
    for (threshold, expect) in [
        (60_000, Verified),
        (55_000, Verified),
        (50_000, Verified),
        (47_000, Denied),
    ] {
        asked.push(format!("rest + pay >= {threshold}"));
        let refs: Vec<&str> = asked.iter().map(String::as_str).collect();
        assert_eq!(decide(&p, &reveal(&refs)).unwrap().0, expect, "{threshold}");
    }
}

#[test]
fn sessions_keep_the_accepted_history_after_a_denial() {
    let c = Checker::new(&balance(5_000, 1), Integers::Mathematical).unwrap();
    let mut s = c.session();
    for t in [60_000, 55_000, 50_000] {
        assert_eq!(
            s.admit(&reveal(&[&format!("rest + pay >= {t}")]), &offline),
            Ok(Verified)
        );
    }
    assert_eq!(
        s.admit(&reveal(&["rest + pay >= 47000"]), &offline),
        Ok(Denied)
    );
    // The denial left 60/55/50 in place: 45,000 is far enough below.
    assert_eq!(
        s.admit(&reveal(&["rest + pay >= 45000"]), &offline),
        Ok(Verified)
    );
    assert_eq!(
        s.admit(&reveal(&["rest + pay >= 42000"]), &offline),
        Ok(Denied)
    );
    // Repeating an earlier question adds nothing.
    assert_eq!(
        s.admit(&reveal(&["rest + pay >= 55000"]), &offline),
        Ok(Verified)
    );
}

#[test]
fn signed_64_bit_edges_are_decided_exactly() {
    let policy = "input a: Int; input b: Int;\n\
        assume a >= -9223372036854775808 && a <= 9223372036854775807;\n\
        assume b >= -9223372036854775808 && b <= 9223372036854775807;\n\
        observer r budget unlimited;\nallow r a; allow r b;\n\
        retain r 3 values of a + b;\nretain r 2 values of a;\n";
    let program = |lines: &[&str]| {
        let mut s = String::from("input a: Int; input b: Int;\n");
        for l in lines {
            s.push_str(&format!("reveal {l} to r;\n"));
        }
        s
    };
    let (v, lines) = decide(policy, &program(&["a >= 9223372036854775807"])).unwrap();
    assert_eq!(v, Denied, "{lines:?}");
    let (v, _) = decide(policy, &program(&["a >= 9223372036854775806"])).unwrap();
    assert_eq!(v, Verified);
    let (v, lines) = decide(policy, &program(&["a <= -9223372036854775807"])).unwrap();
    assert_eq!(v, Verified, "{lines:?}");
    let (v, _) = decide(policy, &program(&["a < -9223372036854775807"])).unwrap();
    assert_eq!(v, Denied);
    // The sum's lowest values: a = b = i64::MIN gives -2^64, a single value.
    let (v, lines) = decide(
        policy,
        &program(&["a + b <= -9223372036854775808 - 9223372036854775807"]),
    )
    .unwrap();
    assert_eq!(v, Denied, "{lines:?}");
    assert!(laminar_line(&lines));
}

#[test]
fn inconsistent_assumptions_are_an_error_not_a_proof() {
    let policy = "input a: Int; input b: Int;\nassume a >= 0 && a <= 5;\nassume b >= 0 && b <= 5;\nassume a + b >= 11;\n\
        observer r budget unlimited;\nallow r a; allow r b;\nretain r 1 values of a + b;\n";
    let err = decide(
        policy,
        "input a: Int; input b: Int;\nreveal a + b >= 3 to r;\n",
    )
    .unwrap_err();
    assert!(err.contains("empty input domain"), "{err}");
}

#[test]
fn overlapping_sums_are_left_to_the_other_provers() {
    // {a, b} and {b, c} overlap without nesting: not laminar.
    let policy = "input a: Int; input b: Int; input c: Int;\n\
        assume a >= 0 && a <= 9;\nassume b >= 0 && b <= 9;\nassume c >= 0 && c <= 9;\n\
        observer r budget unlimited;\nallow r a; allow r b; allow r c;\nretain r 2 values of b;\n";
    let program = "input a: Int; input b: Int; input c: Int;\nreveal a + b >= 5 to r;\nreveal b + c >= 5 to r;\n";
    match decide(policy, program) {
        Ok((v, lines)) => assert!(!laminar_line(&lines), "{v:?} {lines:?}"),
        Err(e) => assert!(
            e.contains("solver unavailable") || e.contains("INCONCLUSIVE"),
            "{e}"
        ),
    }
}

#[test]
fn long_histories_stop_within_a_memory_budget() {
    // Two independent inputs with 1,600 cuts each: about 2.6 million cells, each
    // keyed by a 3,200-answer transcript. Storing them all would take gigabytes;
    // the stored-answer budget hands the check back instead.
    let policy = String::from(
        "input a: Int; input b: Int;\n\
        assume a >= 0 && a <= 1000000;\nassume b >= 0 && b <= 1000000;\n\
        observer r budget unlimited;\nallow r a; allow r b;\n\
        retain r 2 values of a;\nretain r 2 values of b;\n",
    );
    let mut program = String::from("input a: Int; input b: Int;\n");
    for i in 0..1600 {
        program.push_str(&format!("reveal a >= {} to r;\n", 3 + i * 600));
        program.push_str(&format!("reveal b >= {} to r;\n", 7 + i * 600));
    }
    let started = std::time::Instant::now();
    match decide(&policy, &program) {
        Ok((v, lines)) => assert!(!laminar_line(&lines), "{v:?} {lines:?}"),
        Err(e) => assert!(
            e.contains("solver unavailable") || e.contains("INCONCLUSIVE"),
            "{e}"
        ),
    }
    assert!(started.elapsed().as_secs() < 60);
}

#[test]
fn signed_machine_checks_are_unchanged() {
    // Only mathematical-integer analysis takes this path.
    // Signed validation must be safe on every machine input, so an assumed
    // sum is refused there; this path never turns that into a proof.
    let c = Checker::new(&balance(1_000, 5_000), Integers::Machine).unwrap();
    let r = c.check_machine(&reveal(&["pay >= 30000", "rest + pay >= 35000"]));
    assert_ne!(r, Ok(Verified), "{r:?}");
}

// ---------- exhaustive comparison ----------

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + self.below((hi - lo + 1) as u64) as i64
    }
}

fn split(rng: &mut Rng, set: Vec<usize>, out: &mut Vec<Vec<usize>>) {
    if set.len() > 1 {
        out.push(set.clone());
        let parts = 2 + rng.below(2.min(set.len() as u64 - 1)) as usize;
        let mut groups = vec![Vec::new(); parts];
        for (i, &x) in set.iter().enumerate() {
            let g = if i < parts {
                i
            } else {
                rng.below(parts as u64) as usize
            };
            groups[g].push(x);
        }
        for g in groups {
            split(rng, g, out);
        }
    } else {
        out.push(set);
    }
}

fn name(i: usize) -> String {
    format!("x{i}")
}

fn sum(set: &[usize]) -> String {
    set.iter().map(|&i| name(i)).collect::<Vec<_>>().join(" + ")
}

#[derive(Clone)]
struct Cmp {
    set: Vec<usize>,
    op: &'static str,
    k: i64,
    negate: bool,
}

impl Cmp {
    fn text(&self) -> String {
        let core = format!("{} {} {}", sum(&self.set), self.op, self.k);
        if self.negate {
            format!("!({core})")
        } else {
            core
        }
    }
    fn holds(&self, x: &[i64]) -> bool {
        let s: i64 = self.set.iter().map(|&i| x[i]).sum();
        let r = match self.op {
            ">=" => s >= self.k,
            ">" => s > self.k,
            "<=" => s <= self.k,
            "<" => s < self.k,
            "==" => s == self.k,
            "!=" => s != self.k,
            _ => unreachable!(),
        };
        r != self.negate
    }
}

fn random_cmp(rng: &mut Rng, sets: &[Vec<usize>], bounds: &[(i64, i64)]) -> Cmp {
    let set = sets[rng.below(sets.len() as u64) as usize].clone();
    let lo: i64 = set.iter().map(|&i| bounds[i].0).sum();
    let hi: i64 = set.iter().map(|&i| bounds[i].1).sum();
    let ops = [">=", ">", "<=", "<", "==", "!="];
    Cmp {
        set,
        op: ops[rng.below(6) as usize],
        k: rng.range(lo - 1, hi + 1),
        negate: rng.below(5) == 0,
    }
}

type Cells = BTreeMap<(Vec<bool>, Vec<bool>), Vec<BTreeSet<i64>>>;

#[test]
fn matches_exhaustive_enumeration_on_random_laminar_policies() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let (mut agreed, mut verified, mut denied, mut empty, mut by_sums) = (0, 0, 0, 0, 0);
    for case in 0..5000 {
        let n = 1 + rng.below(4) as usize;
        let bounds: Vec<(i64, i64)> = (0..n)
            .map(|_| {
                let lo = rng.range(-4, 4);
                (lo, lo + rng.range(0, 6))
            })
            .collect();
        let mut sets = Vec::new();
        split(&mut rng, (0..n).collect(), &mut sets);
        // Sometimes drop the root so there are several independent trees.
        if sets.len() > 1 && rng.below(3) == 0 {
            sets.remove(0);
        }
        let assumptions: Vec<Cmp> = (0..rng.below(4).saturating_sub(2))
            .map(|_| {
                let mut c = random_cmp(&mut rng, &sets, &bounds);
                c.negate = false;
                if c.op == "!=" {
                    c.op = ">=";
                }
                c
            })
            .collect();
        let known: Vec<Cmp> = (0..rng.below(2))
            .map(|_| random_cmp(&mut rng, &sets, &bounds))
            .collect();
        let trace: Vec<Cmp> = (0..1 + rng.below(4))
            .map(|_| random_cmp(&mut rng, &sets, &bounds))
            .collect();
        let targets: Vec<(Vec<usize>, u64)> = (0..1 + rng.below(2))
            .map(|_| {
                (
                    sets[rng.below(sets.len() as u64) as usize].clone(),
                    1 + rng.below(5),
                )
            })
            .collect();
        let budget = if rng.below(4) == 0 {
            Some(rng.below(3))
        } else {
            None
        };

        let mut policy = String::new();
        for i in 0..n {
            policy.push_str(&format!("input {}: Int;\n", name(i)));
        }
        for (i, &(lo, hi)) in bounds.iter().enumerate() {
            policy.push_str(&format!(
                "assume {} >= {lo} && {} <= {hi};\n",
                name(i),
                name(i)
            ));
        }
        for a in &assumptions {
            policy.push_str(&format!("assume {};\n", a.text()));
        }
        match budget {
            Some(b) => policy.push_str(&format!("observer r budget {b};\n")),
            None => policy.push_str("observer r budget unlimited;\n"),
        }
        for i in 0..n {
            policy.push_str(&format!("allow r {};\n", name(i)));
        }
        for k in &known {
            policy.push_str(&format!("knows r {};\n", k.text()));
        }
        for (set, count) in &targets {
            policy.push_str(&format!("retain r {count} values of {};\n", sum(set)));
        }
        let mut program = String::new();
        for i in 0..n {
            program.push_str(&format!("input {}: Int;\n", name(i)));
        }
        for t in &trace {
            program.push_str(&format!("reveal {} to r;\n", t.text()));
        }

        // Exhaustive: every legal tuple, its transcript, each target's values.
        let mut cells: Cells = BTreeMap::new();
        let mut x: Vec<i64> = bounds.iter().map(|b| b.0).collect();
        let mut legal = false;
        'outer: loop {
            if assumptions.iter().all(|a| a.holds(&x)) {
                legal = true;
                let key = (
                    known.iter().map(|k| k.holds(&x)).collect(),
                    trace.iter().map(|t| t.holds(&x)).collect(),
                );
                let entry = cells
                    .entry(key)
                    .or_insert_with(|| vec![BTreeSet::new(); targets.len()]);
                for (i, (set, _)) in targets.iter().enumerate() {
                    entry[i].insert(set.iter().map(|&j| x[j]).sum());
                }
            }
            for i in 0..n {
                if x[i] < bounds[i].1 {
                    x[i] += 1;
                    continue 'outer;
                }
                x[i] = bounds[i].0;
            }
            break;
        }
        let result = decide(&policy, &program);
        if !legal {
            assert!(
                result.as_ref().is_err_and(|e| e.contains("empty")),
                "case {case}: {result:?}\n{policy}{program}"
            );
            empty += 1;
            continue;
        }
        let floors = cells.values().all(|v| {
            v.iter()
                .zip(&targets)
                .all(|(s, (_, c))| s.len() as u64 >= *c)
        });
        let width = budget.is_none_or(|b| {
            let mut per: BTreeMap<&Vec<bool>, usize> = BTreeMap::new();
            for (k, _) in cells.keys() {
                *per.entry(k).or_default() += 1;
            }
            per.values().all(|&w| w <= 1usize << b)
        });
        let expect = if floors && width { Verified } else { Denied };
        let (v, lines) = result.unwrap_or_else(|e| panic!("case {case}: {e}\n{policy}{program}"));
        assert_eq!(v, expect, "case {case}: {lines:?}\n{policy}{program}");
        assert!(
            lines.iter().any(|l| l.contains("no solver")),
            "case {case}: {lines:?}"
        );
        agreed += 1;
        if laminar_line(&lines) {
            by_sums += 1;
        }
        if v == Verified {
            verified += 1;
        } else {
            denied += 1;
        }
    }
    println!("laminar: {agreed} agreed ({verified} verified, {denied} denied, {by_sums} by this path), {empty} empty domains");
    assert!(verified > 300 && denied > 300 && by_sums > 1000);
}
