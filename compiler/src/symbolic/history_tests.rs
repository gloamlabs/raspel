//! Independent four-world oracle. Bit i in a column is its value in world i.
//! A guarded release is two columns (presence, masked value).
use crate::{session::Extension, Result};

fn determines(prior: &[u8], new: &[u8]) -> bool {
    (0..4).all(|i| {
        (0..i).all(|j| {
            let agrees = |cols: &[u8]| cols.iter().all(|v| (v >> i) & 1 == (v >> j) & 1);
            !agrees(prior) || agrees(new)
        })
    })
}

#[test]
fn reuse_and_path_proofs_preserve_every_prior_cell() -> Result<()> {
    let inputs = "input x: Bool; input y: Bool;";
    let rules = format!(
        "{inputs}
        observer a budget 2; allow a x; allow a y;
        observer b budget 2; allow b x; allow b y;
        coalition ab a b budget 2; allow ab x; allow ab y;"
    );
    let x = 0b1100;
    let y = 0b1010;
    let observations = [
        ("x", vec![x]),
        ("y", vec![y]),
        ("x && y", vec![x & y]),
        ("x != y", vec![x ^ y]),
    ];
    let expressions = [
        ("x", x),
        ("y", y),
        ("!x", 15 ^ x),
        ("x && y", x & y),
        ("x || y", x | y),
        ("x != y", x ^ y),
        ("x == y", 15 ^ x ^ y),
        ("if x { y } else { false }", x & y),
        ("true", 15),
        ("false", 0),
    ];
    let mut outcomes = [0; 4];
    for (a, first) in &observations {
        for (b, second) in &observations {
            for masked in [false, true] {
                let (suffix, prior) = if masked {
                    (" when x", vec![x, x & first[0]])
                } else {
                    ("", first.clone())
                };
                let history = format!("{inputs} reveal {a} to a{suffix}; reveal {b} to b;");
                let group = [prior.as_slice(), second].concat();
                for (tag, t) in expressions {
                    for (value, v) in expressions {
                        let proposal = format!("{inputs} request {value} by a when {tag};");
                        let plan = Extension::link(
                            &rules,
                            [history.as_str()].into_iter(),
                            Some(&proposal),
                        )?
                        .specialize();
                        let trace = [t, t & v];
                        if plan.redundant {
                            for scope in [&prior, &group] {
                                assert!(determines(scope, &trace), "{history} -> {proposal}");
                            }
                        }
                        if plan.guard.is_some() {
                            for scope in [&prior, second, &group] {
                                assert!(determines(scope, &[t]), "{history} -> {proposal}");
                            }
                        }
                        outcomes[2 * usize::from(plan.redundant)
                            + usize::from(plan.guard.is_some())] += 1;
                    }
                }
            }
        }
    }
    assert!(outcomes.iter().all(|&n| n > 0), "{outcomes:?}");
    Ok(())
}
