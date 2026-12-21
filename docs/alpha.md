# Raspel developer alpha

Build the Rust compiler, compile a Raspel program and check what two apps can learn across separate executions. Use synthetic inputs on a trusted local machine.

## Build and test from source

Install Rust 1.89+ with Cargo, a system linker and the Z3 command-line solver. On macOS use Xcode Command Line Tools and `brew install z3`. On Ubuntu install `build-essential` and `z3` alongside Rust.

```sh
git clone https://github.com/gloamlabs/raspel.git
cd raspel
./scripts/alpha.sh
```

The first run downloads any missing crates pinned in [Cargo.lock](../compiler/Cargo.lock). The script prints the Rust and solver versions, builds `compiler/target/release/raspelc` and removes its temporary program and runtime directory on exit. A successful run ends with **Alpha smoke passed**. The denial just before that line is expected.

If you already have a checkout, run just `./scripts/alpha.sh` from the repository root. To put the CLI in your Cargo bin directory, run `cargo install --locked --path compiler`. Check the installation with `raspelc --help`.

## What the check demonstrates

1. The compiler verifies [a balance comparison](../examples/symbolic/limit.ras) against [the merchant policy](../examples/symbolic/limit.rpl), builds a native executable and checks both `"covered"` and `"short"`.
2. The Rust runtime fixes age at 19. App A receives `true` for [age ≥ 18](../examples/session/adult.ras). A **fresh operation ID** asks the same question with `--specialize-known` and the solver deliberately unavailable. The script checks the reuse diagnostic and reads the new mailbox.
3. App B asks [age ≥ 21](../examples/session/over21.ras). Together the answers distinguish three ranges, below 18, 18–20 and 21 or older. The [shared one-bit budget](../examples/symbolic/eligibility.rpl) permits only two. The check requires exit 1, no message for B and a byte-identical runtime snapshot.

Next, [walk through a six-operation program](persistent-specialization.md). It changes the source between runs, distinguishes a hidden membership flag from a visible false answer and measures both the successes and the misses.

## Scope and limits

- The alpha targets macOS and Linux hosts with local file locking. Native executables use signed 64-bit integers and print all recipients’ outputs to one console. Persistent history belongs to the [local runtime](runtime.md).
- Persistent specialization is opt-in for the Rust runtime without external effects. The smoke check excludes [Wasm](wasm.md), the [macOS-only isolated worker](process-isolation.md) and [external delivery](effects.md).
- The host can read plaintext inputs, programs and mailboxes. Recipient names select records. There is no recipient authentication, rollback protection or timing guarantee.

## Troubleshooting

- If Z3 is missing, run `RASPEL_Z3=/absolute/path/to/z3 ./scripts/alpha.sh`.
- For an offline run, first run `cargo fetch --locked --manifest-path compiler/Cargo.toml` while connected. Then use `CARGO_NET_OFFLINE=true ./scripts/alpha.sh`.
- For build or permission errors, use a native Rust toolchain, a writable `CARGO_TARGET_DIR` and a local `TMPDIR` that permits execution. Record the failing step, commit, OS and printed versions. Keep runtime snapshots private.

## Tested locally

The macOS arm64 smoke check passed with Rust 1.89.0 and 1.97.1 using Z3 5.5.0. An intermittent failure in earlier isolated worker runs remains unexplained. The default Rust mailbox path does not start a worker.

## Release checklist

- [ ] Run the [alpha workflow](../.github/workflows/alpha.yml) on the candidate commit on both platforms. CI pins Rust 1.97.1 for consistent lint checks. Review formatting, Clippy, Rust tests and runtime integration tests, including platform skips.
- [ ] Repeat the smoke check from a fresh checkout with the minimum Rust toolchain and confirm the expected denial.
- [ ] Record tested versions and known failures with the candidate. Keep the [compiler examples](../compiler/README.md) and platform limits in sync.
