use raspel::api::certify;
use raspel_proof::Summary;

const FEES: &str = include_str!("../../examples/fees/fees.rpl");
const FIRST: &str = include_str!("../../examples/fees/first.ras");
const SECOND: &str = include_str!("../../examples/fees/second.ras");

fn verified(p: &str, src: &str) -> Summary {
    let c = certify(p, src).unwrap();
    Summary::verify(p, src, &c.wasm, &c.proof).unwrap()
}

#[test]
fn fee_history_survives_dropped_artifacts_and_denials() {
    let a = verified(FEES, FIRST);
    let b = verified(FEES, SECOND);
    let frame = a.snapshot("wallet").unwrap();
    assert_eq!(a.regions(), 2);
    assert!(!frame.windows(FIRST.len()).any(|w| w == FIRST.as_bytes()));
    assert_eq!(a.compose(&b).err(), Some("support violation"));
    assert_eq!(b.compose(&a).err(), Some("support violation"));
    assert_eq!(a.snapshot("wallet").unwrap(), frame);
    drop(a);
    assert_eq!(
        b.after_trusted_snapshot("wallet", &frame).err(),
        Some("support violation")
    );
    let repeat = verified(FEES, FIRST);
    let mut current = repeat.after_trusted_snapshot("wallet", &frame).unwrap();
    for _ in 0..1000 {
        current = current.compose(&repeat).unwrap();
    }
    assert_eq!(current.snapshot("wallet").unwrap(), frame);
    assert!(current.compose(&b).is_err());
}

#[test]
fn snapshot_checks_lengths_domain_context_and_policy() {
    let a = verified(FEES, FIRST);
    let frame = a.snapshot("α").unwrap();
    assert!(a.after_trusted_snapshot("β", &frame).is_err());
    let other = verified(&format!("{FEES} "), FIRST);
    assert!(other.after_trusted_snapshot("α", &frame).is_err());
    assert!(a.compose(&other).is_err());
    for n in 0..frame.len() {
        assert!(a.after_trusted_snapshot("α", &frame[..n]).is_err());
    }
    let mut extra = frame.clone();
    extra.push(0);
    assert!(a.after_trusted_snapshot("α", &extra).is_err());
    // The last region starts at 5100. Moving it by one creates either
    // a gap or overlap. Removing a legal region must also fail.
    let start = frame.len() - 20;
    for lo in [5099i64, 5101] {
        let mut invalid = frame.clone();
        invalid[start..start + 8].copy_from_slice(&lo.to_le_bytes());
        assert!(a.after_trusted_snapshot("α", &invalid).is_err());
    }
    let mut missing = frame[..start].to_vec();
    missing[start - 24..start - 20].copy_from_slice(&1u32.to_le_bytes());
    assert!(a.after_trusted_snapshot("α", &missing).is_err());
}

#[test]
fn structural_leaf_needs_local_refinement_and_masked_presence_counts() {
    let inputs = "input x: Bool; input y: Bool;";
    let p = format!("{inputs} observer r budget 1; allow r x; allow r y;");
    let a = verified(&p, &format!("{inputs} reveal x to r;"));
    let b = verified(&p, &format!("{inputs} reveal !y to r;"));
    let inverse = verified(&p, &format!("{inputs} reveal !x to r;"));
    let masked = verified(&p, &format!("{inputs} reveal false to r when y;"));
    assert_eq!(a.regions(), 2);
    assert_eq!(a.compose(&inverse).unwrap().regions(), 2);
    assert_eq!(a.compose(&b).err(), Some("budget exceeded"));
    assert_eq!(a.compose(&masked).err(), Some("budget exceeded"));
    assert!(masked.compose(&b).is_ok());
}

#[test]
fn coalition_and_prior_knowledge_are_scope_local() {
    let inputs = "input x: Bool; input y: Bool; input z: Bool;";
    let p = format!(
        "{inputs} observer a budget 1; allow a x; observer b budget 1; allow b y;
        coalition team a b budget 1; allow team x; allow team y;"
    );
    let a = format!("{inputs} reveal x to a;");
    let b = format!("{inputs} reveal y to b;");
    assert_eq!(
        verified(&p, &a).compose(&verified(&p, &b)).err(),
        Some("budget exceeded")
    );
    let known = format!("{p} knows a y;");
    assert!(verified(&known, &a).compose(&verified(&known, &b)).is_ok());
}

#[test]
fn preservation_and_multiple_derived_targets_survive_intersection() {
    let inputs = "input x: Bool; input y: Bool;";
    let p = format!(
        "{inputs} observer r budget 2; allow r x; allow r y;
        retain r 2 values of x; preserve r x; preserve r x!=y;"
    );
    let a = verified(&p, &format!("{inputs} reveal y to r;"));
    assert!(a.compose(&a).is_ok());
    let p=format!("{inputs} observer r budget 2; allow r x; allow r y; preserve r x!=y; retain r 2 values of x==y;");
    let a = verified(&p, &format!("{inputs} reveal y to r;"));
    let b = verified(&p, &format!("{inputs} reveal x to r;"));
    assert_eq!(a.compose(&b).err(), Some("support violation"));
    assert_eq!(
        b.after_trusted_snapshot("s", &a.snapshot("s").unwrap())
            .err(),
        Some("support violation")
    );
}

#[test]
fn no_pairwise_shortcut_for_three_way_leaks() {
    let inputs = "input x: Bool; input y: Bool; input z: Bool;";
    let p = format!(
        "{inputs} observer r budget 3; allow r x; allow r y; allow r z; preserve r (x!=y)!=z;"
    );
    let step = |name| verified(&p, &format!("{inputs} reveal {name} to r;"));
    let (a, b, c) = (step("x"), step("y"), step("z"));
    assert!(a.compose(&c).is_ok());
    let ab = a.compose(&b).unwrap();
    let bc = b.compose(&c).unwrap();
    assert_eq!(ab.compose(&c).err(), Some("support violation"));
    assert_eq!(a.compose(&bc).err(), Some("support violation"));
    assert!(c
        .after_trusted_snapshot("id", &ab.snapshot("id").unwrap())
        .is_err());
}

#[test]
fn every_pair_of_two_input_predicates_matches_direct_joint_proof() {
    let inputs = "input x: Bool; input y: Bool;";
    let formulas: Vec<_> = (0..16)
        .map(|mask| {
            let terms: Vec<_> = [
                ("!x && !y", 1),
                ("!x && y", 2),
                ("x && !y", 4),
                ("x && y", 8),
            ]
            .into_iter()
            .filter_map(|(term, bit)| (mask & bit != 0).then_some(term))
            .collect();
            if terms.is_empty() {
                "false".to_string()
            } else {
                terms.join(" || ")
            }
        })
        .collect();
    let p = format!("{inputs} observer r budget 1; allow r x; allow r y;");
    let singles: Vec<_> = formulas
        .iter()
        .map(|f| verified(&p, &format!("{inputs} reveal {f} to r;")))
        .collect();
    for (i, a) in singles.iter().enumerate() {
        let checkpoint = a.snapshot("s").unwrap();
        for (j, b) in singles.iter().enumerate() {
            let src = format!(
                "{inputs} reveal {} to r; reveal {} to r;",
                formulas[i], formulas[j]
            );
            let expected = (0..4)
                .map(|k| ((i >> k) & 1, (j >> k) & 1))
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                <= 2;
            assert_eq!(certify(&p, &src).is_ok(), expected);
            assert_eq!(a.compose(b).is_ok(), expected, "predicate {i} then {j}");
            assert_eq!(b.after_trusted_snapshot("s", &checkpoint).is_ok(), expected);
        }
    }
}

#[test]
fn join_is_associative_and_has_no_order_dependent_charges() {
    let inputs = "input x: Int;";
    let p = format!(
        "{inputs} assume x>=0 && x<=100; observer r budget 2; allow r x; retain r 2 values of x;"
    );
    let step = |n| verified(&p, &format!("{inputs} reveal x>={n} to r;"));
    let (a, b, c) = (step(20), step(50), step(70));
    let ab = a.compose(&b).unwrap();
    let abc = ab.compose(&c).unwrap();
    let alt = a.compose(&c.compose(&b).unwrap()).unwrap();
    assert_eq!(abc.regions(), 4);
    assert_eq!(abc.snapshot("s").unwrap(), alt.snapshot("s").unwrap());
    assert_eq!(abc.compose(&step(90)).err(), Some("budget exceeded"));
    assert_eq!(
        abc.compose(&ab).unwrap().snapshot("s").unwrap(),
        abc.snapshot("s").unwrap()
    );
}

#[test]
fn thousands_of_intervals_compose_without_a_cross_product() {
    let policy = "input x: Int; assume x>=0 && x<=3000; observer r budget 12; allow r x;";
    // A standalone structural proof still needs exact classes for the join.
    let a = verified(policy, "input x: Int; reveal x to r;");
    let b = verified(policy, "input x: Int; reveal -1*x to r;");
    assert_eq!(a.regions(), 3001);
    let frame = a.snapshot("s").unwrap();
    assert_eq!(a.compose(&b).unwrap().snapshot("s").unwrap(), frame);
    assert_eq!(
        b.after_trusted_snapshot("s", &frame)
            .unwrap()
            .snapshot("s")
            .unwrap(),
        frame
    );
}

#[test]
fn composition_limit_cannot_fall_back_to_standalone_approval() {
    let p = "input x: Int; input y: Int; observer r budget 64; allow r x; allow r y;";
    let src = "input x: Int; reveal x to r;";
    let c = certify(p, src).unwrap();
    assert!(raspel_proof::verify(p, src, &c.wasm, &c.proof).is_ok());
    assert_eq!(
        Summary::verify(p, src, &c.wasm, &c.proof).err(),
        Some("composition limit")
    );
}

#[test]
fn differing_cuts_and_disconnected_domains_keep_exact_support() {
    let p = "input x: Int; input y: Bool; assume x>=-6 && x<=6 && x!=0; observer r budget 3;
        allow r x; allow r y; retain r 3 values of x;";
    let question = |q| verified(p, &format!("input x: Int; input y: Bool; reveal {q} to r;"));
    let a = question("x<0");
    let b = question("x<2");
    let bit = question("y");
    let saved = a.compose(&bit).unwrap().snapshot("s").unwrap();
    assert_eq!(
        b.after_trusted_snapshot("s", &saved).err(),
        Some("support violation")
    );
    let c = question("x<4");
    assert!(c.after_trusted_snapshot("s", &saved).is_ok());
}
