//! Simulate dishonest producers directly. These tests do not link raspelc.
use super::*;

fn split(axis: u8, pivot: i64, left: &[u8], right: &[u8]) -> Vec<u8> {
    let mut out = vec![2, axis];
    out.extend(pivot.to_le_bytes());
    out.extend(left);
    out.extend(right);
    out
}

fn replay(policy: &str, source: &str, tree: &[u8]) -> Result<()> {
    let graph = source::parse(policy, source)?;
    let module = wasm::expected(&graph, &graph.validation());
    let mut proof = MAGIC.to_vec();
    for field in [policy, source] {
        proof.extend((field.len() as u32).to_le_bytes());
        proof.extend(field.as_bytes());
    }
    proof.extend(tree);
    verify(policy, source, &module, &proof)
}

#[test]
fn no_missing_point_or_false_exclusion() {
    let policy = "input x: Int; assume x<9223372036854775807; observer r budget 0;";
    let src = "input x: Int; let unused=x+1; reveal 0 to r;";
    let complete = split(0, i64::MAX - 1, &[1], &[0]);
    assert_eq!(replay(policy, src, &complete), Ok(()));
    for cut in 0..complete.len() {
        assert!(replay(policy, src, &complete[..cut]).is_err());
    }
    for bad in [
        vec![1],
        vec![0],
        vec![3],
        split(1, 0, &[1], &[0]),
        split(0, i64::MAX, &[1], &[0]),
        split(0, i64::MAX - 2, &[1], &[0]),
        split(0, i64::MAX - 1, &[1], &[1]),
        split(0, i64::MAX - 1, &[1], &[0, 1]),
    ] {
        assert!(replay(policy, src, &bad).is_err());
    }
    let unrestricted = "input x: Int; observer r budget 0;";
    assert!(replay(unrestricted, src, &complete).is_err());
    assert_eq!(replay(unrestricted, src, &[1]), Err("unproved arithmetic"));
}

#[test]
fn validation_on_excluded_inputs_and_hidden_overflow() {
    let policy = "input x: Int; assume x<0; assume x+1 <= 0; observer r budget 0;";
    let src = "input x: Int; reveal 0 to r;";
    assert_eq!(
        replay(policy, src, &split(0, -1, &[1], &[0])),
        Err("unproved arithmetic")
    );
    for code in [
        "reveal x-1 to r when false;",
        "let z=x*2; reveal 0 to r;",
        "reveal if true {0} else {x+1} to r;",
    ] {
        assert_eq!(
            replay(
                "input x: Int; observer r budget 0;",
                &format!("input x: Int; {code}"),
                &[1]
            ),
            Err("unproved arithmetic")
        );
    }
    assert!(replay(
        "input x: Int; assume false; observer r budget 0;",
        src,
        &[0]
    )
    .is_err());
}

#[test]
fn no_per_leaf_authorization_or_budget_reset() {
    let src = "input b: Bool; reveal false to r when b;";
    let both = split(0, 0, &[1], &[1]);
    for (rule, error) in [
        ("observer r budget 1;", "unauthorized distinction"),
        ("observer r budget 0; allow r b;", "budget exceeded"),
        ("observer r budget 1; allow r b; preserve r b;", "support violation"),
        ("observer r budget 1; allow r b; retain r 2 values of b;", "support violation"),
        ("observer r budget 1; allow r b; observer idle budget 1; knows idle b; retain idle 2 values of b;", "support violation"),
    ] {
        assert_eq!(replay(&format!("input b: Bool; {rule}"), src, &both), Err(error));
    }
    assert!(replay(
        "input b: Bool; observer r budget 1; allow r b; preserve r b;",
        src,
        &[1]
    )
    .is_err());
    assert_eq!(
        replay("input b: Bool; observer r budget 0; knows r b;", src, &both),
        Ok(())
    );
}

#[test]
fn projections_are_distinct_and_coalitions_compose() {
    let both = split(1, 0, &[1], &[1]);
    let tree = split(0, 0, &both, &both);
    let src = "input x: Bool; input b: Bool; reveal b to r;";
    let p = "input x: Bool; input b: Bool; observer r budget 1; allow r b;";
    assert_eq!(
        replay(
            &format!("{p} retain r 2 values of x; preserve r x;"),
            src,
            &tree
        ),
        Ok(())
    );
    assert_eq!(
        replay(&format!("{p} retain r 2 values of b;"), src, &tree),
        Err("support violation")
    );
    let p=format!("{p} observer q budget 1; allow q x; coalition group r q budget 1; allow group x; allow group b;");
    assert_eq!(
        replay(&p, &format!("{src} reveal x to q;"), &tree),
        Err("budget exceeded")
    );
}

#[test]
fn large_support_and_negative_floor_division() {
    let p = "input x: Int; observer r budget 1; allow r x<0; retain r 4294967295 values of x;";
    let src = "input x: Int; reveal x / 3 < 0 to r;";
    assert_eq!(replay(p, src, &split(0, -1, &[1], &[1])), Ok(()));
    for expr in ["x*x", "x/0", "x/-1", "x+true", "x + 9223372036854775808"] {
        assert!(replay(p, &format!("input x: Int; reveal {expr} to r;"), &[1]).is_err());
    }
}
