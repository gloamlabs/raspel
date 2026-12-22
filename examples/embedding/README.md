# Embed the Raspel checker

A host can check a program before it runs. The checker takes the policy and program as source strings. It needs no concrete values for the symbolic inputs.

In this example, [app A](../session/adult.ras) asks whether someone is at least 18. [App B](../session/over21.ras) asks whether they are at least 21. Each question fits the [policy](../symbolic/eligibility.rpl) alone. Taken together the answers can distinguish three groups, under 18, 18 through 20, and 21 or older. The coalition has one bit of budget, enough for only two outcomes.

## Try it

From the repository root with Rust and Z3 installed, run the [native example](../../compiler/examples/embed.rs).

```sh
cargo run --manifest-path compiler/Cargo.toml --locked --example embed
# App A Verified | App B Verified | Together Denied
```

To use the same code from another Rust project, add the checkout as a path dependency. Adjust the path to the compiler directory.

```toml
[dependencies]
raspel = { package = "raspelc", path = "../raspel/compiler" }
```

```rust
use raspel::api::{Checker, Integers, Verdict, z3};

fn check_apps(policy: &str, a: &str, b: &str) -> Result<(), String> {
    let checker = Checker::new(policy, Integers::Machine)?;
    assert_eq!(checker.check(b, &z3)?, Verdict::Verified);

    let mut history = checker.session();
    assert_eq!(history.admit(a, &z3)?, Verdict::Verified);
    assert_eq!(history.admit(b, &z3)?, Verdict::Denied);
    assert_eq!(history.admit(a, &z3)?, Verdict::Verified);
    Ok(())
}
```

`Checker::check` starts from the original policy every time. Use one `Session` across apps that share a disclosure history. Each `admit` checks the complete proposed history over the same fixed inputs. Only a verified candidate is added. A denial, link failure or solver error leaves the last accepted history intact.

The session keeps all admitted programs in memory and rechecks them on each call. Dropping it loses the history. These proofs do not execute programs, bind actual secrets, grant capabilities or deliver answers. Use the [runtime](../../compiler/README.md#local-runtime) for durable enforcement and [transitions](../../docs/changing-data.md) when inputs change.

## Run the same checker in WebAssembly

With Node.js installed, run the [host example](wasm.mjs).

```sh
rustup target add wasm32-unknown-unknown
cargo build --manifest-path compiler/Cargo.toml --locked --release --target wasm32-unknown-unknown --example embed
node examples/embedding/wasm.mjs
```

The demo compiles the example policy and programs into Wasm. Its only import is `host.solve`. The Node host invokes local Z3 for each query. The test also checks that a missing solver and an unknown answer both stop admission. This is a sample host interface with a 1 KiB reply buffer. For browser verification without a solver, use the [bounded TypeScript SDK](../../sdk/README.md).

## Host responsibilities

- Proceed only on `Ok(Verdict::Verified)`. A denial or an error must block the release. A successful proof applies only to the policy, program, input domain and history checked.
- Use `Integers::Machine` for signed 64-bit inputs. `Integers::Mathematical` uses unbounded integers for analysis.
- Supply a trusted synchronous solver per call. The native `z3` adapter uses `RASPEL_Z3` or `z3` on PATH. A custom callback takes a complete SMT-LIB script, runs it in a fresh context and returns stdout or an error. Enforce time and memory limits at the host boundary. A dishonest solver can invalidate the result.
- Keep solver queries private. They can contain policy facts, constants and names. The ordinary verdict path avoids requesting witnesses. `Checker::explain` and the one-shot native `prove` return detailed records that can include counterexamples. Keep those records out of recipient responses and public logs.
