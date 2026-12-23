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

// Assemble evidence here without the compiler so these tests exercise
// rejection even when the normal producer refuses to issue the bundle.
fn frame_for(tag: &[u8], policy: &str, source: &str, tree: &[u8]) -> Vec<u8> {
    let mut proof = tag.to_vec();
    for text in [policy, source] {
        proof.extend((text.len() as u32).to_le_bytes());
        proof.extend(text.as_bytes());
    }
    proof.extend(tree);
    proof
}

fn measured(policy: &str, source: &str, tree: &[u8]) -> Result<()> {
    let mut rules = probability::Rules::default();
    let graph = source::read(policy, source, Some(&mut rules))?;
    let wasm = wasm::expected(&graph, &graph.validation());
    verify(
        policy,
        source,
        &wasm,
        &frame_for(LIFT_MAGIC, policy, source, tree),
    )
}

#[test]
fn measured_cover_requires_observations_even_when_authority_is_structural() {
    let policy = "input x: Int; measure uniform; observer r budget 1; allow r x;
                  max_lift_robust r 4 1/2 of x;";
    let source = "input x: Int; reveal x < 0 to r;";
    let tree = split(0, -1, &[1], &[1]);
    assert_eq!(measured(policy, source, &tree), Ok(()));
    assert_eq!(
        measured(policy, source, &[1]),
        Err("unresolved probability key")
    );
    assert!(measured(policy, source, &split(0, -1, &[1], &[0])).is_err());
    assert!(measured(policy, source, &[tree.clone(), vec![1]].concat()).is_err());
    for end in 0..tree.len() {
        assert!(measured(policy, source, &tree[..end]).is_err());
    }
    let stricter = policy.replace("4 1/2", "399/100 1/2");
    assert_eq!(
        measured(&stricter, source, &tree),
        Err("lift limit exceeded")
    );
    for measure in [
        "density 0",
        "density -1",
        "density x",
        "telescoping",
        "uniform; measure uniform",
    ] {
        assert!(measured(&policy.replace("uniform", measure), source, &tree).is_err());
    }
    for params in ["0 1/2", "1/0 0", "2 1", "2 1/0", "2 1.01", "2 -1", "2 0."] {
        assert!(measured(&policy.replace("4 1/2", params), source, &tree).is_err());
    }
}

#[test]
fn measured_cannot_hide_an_interior_mixture_or_unresolved_density() {
    let policy = "input x: Bool; input y: Bool;
        measure density if x { if y { 1 } else { 2 } } else { if y { 2 } else { 4 } };
        observer r budget 1; allow r x; max_lift_robust r 2 1/2 of y;";
    let src = "input x: Bool; reveal x to r;";
    let halves = split(1, 0, &[1], &[1]);
    let tree = split(0, 0, &halves, &halves);
    assert_eq!(measured(policy, src, &tree), Err("lift limit exceeded"));
    assert_eq!(
        measured(&policy.replace("2 1/2", "9/4 0.5"), src, &tree),
        Ok(())
    );
    assert!(measured(policy, src, &split(0, 0, &[1], &[1])).is_err());
}

#[test]
fn analysis_only_checks_every_count_even_beyond_i64() {
    let rules = "input n: Int; measure telescoping; observer r budget 1;
         allow r n > 9223372036854775807;
         max_lift_robust r 18446744073709551618 0.5 of n;";
    let source = "input n: Int; reveal n > 9223372036854775807 to r;";
    // Rank 2 is the full infinite ray starting at 2^63.
    let tree = split(0, 1, &[1], &[1]);
    let check =
        |p: &str, t: &[u8]| verify_analysis(p, source, &frame_for(ANALYSIS_MAGIC, p, source, t));
    assert_eq!(check(rules, &tree), Ok(()));
    assert_eq!(
        check(&rules.replace("51618", "51617"), &tree),
        Err("lift limit exceeded")
    );
    assert!(check(rules, &split(0, 1, &[1], &[0])).is_err());
    assert!(check(rules, &split(0, 2, &[1], &[1])).is_err());
    assert!(check(rules, &[1]).is_err());
    assert!(check(&rules.replace("telescoping", "uniform"), &tree).is_err());
    assert!(verify(
        rules,
        source,
        &[],
        &frame_for(ANALYSIS_MAGIC, rules, source, &tree)
    )
    .is_err());
}
