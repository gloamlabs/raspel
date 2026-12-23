use raspel::api::{certify, certify_analysis, certify_lift, SymbolicLiftSession, Verdict};
use raspel_proof::{verify, verify_analysis, Summary};

const BALANCE: &str = include_str!("../../examples/lift/balance.rpl");
const SIGN: &str = include_str!("../../examples/lift/balance.ras");
const Q: &str = include_str!("../../examples/lift/quadrants.rpl");
const Q_STEP: &str = include_str!("../../examples/lift/quadrants.ras");
const TAIL: &str = include_str!("../../examples/lift/tail.rpl");
const TAIL_STEP: &str = include_str!("../../examples/lift/tail.ras");

#[test]
fn profiles_bind_exact_inputs_and_never_downgrade() {
    let c = certify_lift(BALANCE, SIGN).unwrap();
    assert_eq!(verify(BALANCE, SIGN, &c.wasm, &c.proof), Ok(()));
    assert!(Summary::verify(BALANCE, SIGN, &c.wasm, &c.proof).is_err());
    assert!(certify(BALANCE, SIGN).is_err());
    assert!(certify_analysis(BALANCE, SIGN).is_err());
    assert!(verify_analysis(BALANCE, SIGN, &c.proof).is_err());
    let mut downgraded = c.proof.clone();
    downgraded[4] = 1;
    assert!(verify(BALANCE, SIGN, &c.wasm, &downgraded).is_err());
    assert!(verify(BALANCE, &format!("{SIGN} "), &c.wasm, &c.proof).is_err());
    for i in 0..c.wasm.len() {
        let mut altered = c.wasm.clone();
        altered[i] ^= 1;
        assert!(verify(BALANCE, SIGN, &altered, &c.proof).is_err());
    }
    assert!(certify_lift(Q, Q_STEP).is_err());
    let q = Q.replace("reader 2 1/2", "reader 9/4 1/2");
    let c = certify_lift(&q, Q_STEP).unwrap();
    assert_eq!(verify(&q, Q_STEP, &c.wasm, &c.proof), Ok(()));
    let t = TAIL.replace("1999999", "2000000");
    assert!(certify_lift(&t, TAIL_STEP).is_err());
    assert!(certify_analysis(TAIL, TAIL_STEP).is_err());
    let proof = certify_analysis(&t, TAIL_STEP).unwrap();
    assert_eq!(verify_analysis(&t, TAIL_STEP, &proof), Ok(()));
    assert!(verify_analysis(TAIL, TAIL_STEP, &proof).is_err());
    assert!(verify(&t, TAIL_STEP, &c.wasm, &proof).is_err());
}

#[test]
fn one_joint_trace_includes_the_coalition_and_silence() {
    let rules = "input a: Bool; input b: Bool; measure uniform;
        observer x budget 1; allow x a; observer y budget 1; allow y b;
        coalition c x y budget 2; allow c a; allow c b;
        max_lift_robust c 3/2 0.01 of a == b;";
    let first = "input a: Bool; reveal false to x when a;";
    let second = "input b: Bool; reveal b to y;";
    assert!(certify_lift(rules, first).is_ok());
    assert!(certify_lift(rules, second).is_ok());
    let both = "input a: Bool; input b: Bool; reveal false to x when a; reveal b to y;";
    assert_eq!(
        certify_lift(rules, both).err().as_deref(),
        Some("lift limit exceeded")
    );
}

#[test]
fn independent_replay_agrees_across_overlapping_projections_and_tails() {
    let step = "input n: Int; input b: Bool; reveal if b { n < 3 } else { n < 1 } to r;";
    for measure in ["uniform", "density if b { 2 } else { 1 }", "telescoping"] {
        for target in ["n", "b", "n == 0", "n <= 2 || n >= 4"] {
            for limit in ["1", "3/2", "2", "5/2", "3", "4", "10"] {
                for epsilon in ["0", "1/100", "1/2"] {
                    let p = format!(
                        "input n: Int; input b: Bool; measure {measure}; assume n >= 0 && n < 5;
                        observer r budget 1; allow r if b {{ n < 3 }} else {{ n < 1 }};
                        max_lift_robust r {limit} {epsilon} of {target};"
                    );
                    let expected = SymbolicLiftSession::new(&p).unwrap().admit(step).unwrap();
                    let result = if measure == "telescoping" {
                        certify_analysis(&p, step).map(|_| ())
                    } else {
                        certify_lift(&p, step).map(|_| ())
                    };
                    match expected {
                        Verdict::Verified => assert_eq!(result, Ok(()), "{p}"),
                        Verdict::Denied => {
                            assert_eq!(result.err().as_deref(), Some("lift limit exceeded"), "{p}")
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn infinite_rare_baseline_uses_the_global_contamination_budget() {
    // The reader already knows whether n >= 9. In that baseline B=1/10
    // and H=1/20 for each answer. The nominal bit is independent of n.
    // Under 1/2 contamination E=1 globally. As n grows the supremum
    // approaches (B+E)/H = 22, even though no individual n attains it.
    let policy = "input n: Int; input b: Bool; measure telescoping;
                  observer r budget 1; knows r n >= 9; allow r b;
                  max_lift r 1 of n; max_lift_robust r 22 1/2 of n;";
    let source = "input b: Bool; reveal b to r;";
    let certificate = certify_analysis(policy, source).unwrap();
    assert_eq!(verify_analysis(policy, source, &certificate), Ok(()));
    let strict = policy.replace("22 1/2", "21 1/2");
    let mut forged = certificate;
    // Replace the bound in both the expected policy and the embedded text.
    forged[9..9 + strict.len()].copy_from_slice(strict.as_bytes());
    assert_eq!(
        verify_analysis(&strict, source, &forged),
        Err("lift limit exceeded")
    );
}
