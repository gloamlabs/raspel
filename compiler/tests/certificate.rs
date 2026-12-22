use raspel::api::certify;
use raspel_proof::verify;

const FEES: &str = include_str!("../../examples/fees/fees.rpl");
const FIRST: &str = include_str!("../../examples/fees/first.ras");
const SECOND: &str = include_str!("../../examples/fees/second.ras");

#[test]
fn exact_source_policy_and_all_module_bytes_are_bound() {
    let a = certify(FEES, FIRST).unwrap();
    let b = certify(FEES, SECOND).unwrap();
    assert_eq!(a.proof, certify(FEES, FIRST).unwrap().proof);
    assert_eq!(verify(FEES, FIRST, &a.wasm, &a.proof), Ok(()));
    assert!(verify(FEES, FIRST, &b.wasm, &a.proof).is_err());
    assert!(verify(FEES, FIRST, &a.wasm, &b.proof).is_err());
    assert!(verify(&format!("{FEES} "), FIRST, &a.wasm, &a.proof).is_err());
    assert!(verify(FEES, SECOND, &a.wasm, &a.proof).is_err());
    for i in 0..a.wasm.len() {
        let mut modified = a.wasm.clone();
        modified[i] ^= 1;
        assert!(verify(FEES, FIRST, &modified, &a.proof).is_err());
    }
    // Even a valid extra custom section is outside the closed profile.
    let mut extra = a.wasm.clone();
    extra.extend([0, 2, 1, b'x']);
    assert!(verify(FEES, FIRST, &extra, &a.proof).is_err());
    for i in 0..a.proof.len() {
        assert!(verify(FEES, FIRST, &a.wasm, &a.proof[..i]).is_err());
    }
    let mut extra = a.proof.clone();
    extra.push(0);
    assert!(verify(FEES, FIRST, &a.wasm, &extra).is_err());
}

#[test]
fn certification_fails_on_joint_disclosure_or_unsafe_arithmetic() {
    let joint = format!("{FIRST} reveal balance-101 >= 5000 to shop;");
    assert_eq!(
        certify(FEES, &joint).err().as_deref(),
        Some("support violation")
    );
    let rules = "input x: Int; observer r budget 0;";
    for src in [
        "let v=x+1; reveal 0 to r;",
        "reveal (x*2)/2 to r when false;",
        "reveal x<0 to r;",
    ] {
        assert!(certify(rules, &format!("input x: Int; {src}")).is_err());
    }
    let p="input age: Int; observer a budget 1; allow a age>=18; observer b budget 1; allow b age>=21;
           coalition group a b budget 1; allow group age>=18; allow group age>=21;";
    assert!(certify(
        p,
        "input age: Int; reveal age>=18 to a; reveal age>=21 to b;"
    )
    .is_err());
}

#[test]
fn canonical_wasm_executes_the_checked_floor_and_masking() {
    use wasmi::{Engine, Linker, Module, Store};
    let inputs = "input x: Int; input b: Bool;";
    let p = format!(
        "{inputs} assume x>=-8 && x<=8; observer r budget unlimited; allow r x; allow r b;"
    );
    let src = "input b: Bool; input x: Int; let t=x * -2 + 3;
        reveal t/3 to r when b;
        reveal if !b || (x != 0 && x <= 3) {min(x,0)} else {max(x,1)} to r;";
    let bundle = certify(&p, src).unwrap();
    let engine = Engine::default();
    let module = Module::new(&engine, &bundle.wasm).unwrap();
    assert_eq!(module.imports().count(), 0);
    let mut store = Store::new(&engine, ());
    let instance = Linker::new(&engine)
        .instantiate_and_start(&mut store, &module)
        .unwrap();
    let f = instance
        .get_typed_func::<(i64, i64), (i64, i64, i64, i64, i64)>(&store, "evaluate")
        .unwrap();
    for x in -9i64..=9 {
        for b in -1..=2 {
            let actual = f.call(&mut store, (x, b)).unwrap();
            let expected = if !(-8..=8).contains(&x) || !(0..=1).contains(&b) {
                (0, 0, 0, 0, 0)
            } else {
                (
                    1,
                    b,
                    b * (x * -2 + 3).div_euclid(3),
                    1,
                    if b == 0 || (x != 0 && x <= 3) {
                        x.min(0)
                    } else {
                        x.max(1)
                    },
                )
            };
            assert_eq!(actual, expected);
        }
    }
}

#[test]
fn wide_range_threshold_and_public_constants() {
    for (p, s) in [
        (
            "input x: Int; observer a budget 1; allow a x<0; retain a 4294967295 values of x;",
            "input x: Int; reveal x/3 < 0 to a;",
        ),
        (
            "observer a budget 0;",
            "reveal -9223372036854775808 to a; reveal 9223372036854775807 to a;",
        ),
        (
            "input x: Bool; observer a budget 1; allow a x;",
            "input x: Bool; reveal x to a;",
        ),
    ] {
        let c = certify(p, s).unwrap();
        assert_eq!(verify(p, s, &c.wasm, &c.proof), Ok(()));
        wasmi::Module::new(&wasmi::Engine::default(), &c.wasm).unwrap();
    }
}

#[test]
fn direct_authority_covers_the_full_word_without_enumeration() {
    let source = "input x: Int; reveal x/3 to r;";
    let rules = "input x: Int; observer r budget 64; allow r x;";
    let bundle = certify(rules, source).unwrap();
    assert_eq!(
        bundle.proof.len(),
        raspel_proof::MAGIC.len() + 8 + rules.len() + source.len() + 1
    );
    assert_eq!(verify(rules, source, &bundle.wasm, &bundle.proof), Ok(()));
    assert!(certify(rules, "input x: Int; reveal x+1 to r;").is_err());
    let rules = "input x: Int; observer r budget 1; allow r x; retain r 2 values of x;";
    assert!(certify(rules, "input x: Int; reveal x<0 to r;").is_ok());
    assert!(certify(rules, "input x: Int; reveal x==0 to r;").is_err());
}

#[test]
fn arithmetic_and_support_match_exhaustive_images() {
    for factor in -3..=3 {
        for divisor in 1..=4 {
            for threshold in [-3, 0, 2] {
                let expr = format!("(x*{factor}-1)/{divisor} >= {threshold}");
                let yes = (-5i128..=5)
                    .filter(|x| (x * factor - 1).div_euclid(divisor) >= threshold)
                    .count();
                let support = if yes == 0 || yes == 11 {
                    11
                } else {
                    yes.min(11 - yes)
                };
                for k in [2, 3, 5, 6, 11, 12] {
                    let p=format!("input x: Int; assume x>=-5 && x<=5; observer r budget 1; allow r {expr}; retain r {k} values of x;");
                    let src = format!("input x: Int; reveal {expr} to r;");
                    let result = certify(&p, &src);
                    if support >= k {
                        let c = result.unwrap();
                        verify(&p, &src, &c.wasm, &c.proof).unwrap();
                    } else {
                        assert_eq!(result.err().as_deref(), Some("support violation"), "{p}");
                    }
                }
            }
        }
    }
}
