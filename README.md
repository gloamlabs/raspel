# Raspel

**Raspel is a privacy-native programming language for humans and AI agents.**

[raspel.org](https://raspel.org) · [raspel.dev](https://raspel.dev)

[Compiler](compiler/README.md) · [Runtime](docs/runtime.md) · [Persistent disclosure](docs/persistent.md) · [Adaptive questions](docs/adaptive.md) · [Type and effect calculus](docs/type-effects.md) · [Quickstart](#try-raspel) · [Language guide](docs/checker.md) · [Examples](examples) · [Whitepaper](paper/whitepaper/raspel.pdf) · [Foundations paper](output/pdf/foundations.pdf) · [Read online](paper/foundations.md)

A program can reveal a secret without ever sending it. Two ordinary answers can give it away.

Raspel makes disclosure part of the program. You describe who can learn what, which facts must stay private, and how much information can accumulate across calls. The same rules apply to an agent using tools, a wallet interacting with several apps, or a service sharing records with a partner.

## Two answers, one secret

Facilities needs your building. The scheduler needs your shift. Should either be able to work out which team you belong to?

```text
observer facilities budget 1
  allow building
  preserve team

observer scheduler budget 1
  allow shift
  preserve team

coalition shared facilities scheduler budget 2
  allow building shift
  preserve team
```

In the [example schedule](examples/schedule.rsp), every building has both teams. Every shift has both teams. Only one team works the day shift in the north building.

Raspel accepts each answer in isolation. Once facilities knows the building, the next answer would let the two recipients identify the team. Raspel rejects it, even though the pair fits the two-bit budget.

## Check what accumulates across programs

The [Rust session checker](compiler/README.md#check-multiple-programs-in-one-session) can link programs over the same symbolic inputs. It proves when repeating an answer in different words adds zero information. It can also reject a second program that would reveal too much in combination with the first.

In the [age example](examples/session), two applications ask whether a person is at least 18 and at least 21. Together the answers distinguish three age ranges. A one-bit group budget allows two. Raspel can find a violating triple of ages over all nonnegative integers without reading a person's age.

## Enforce a release locally

The [Rust runtime](compiler/README.md#local-runtime) checks the proposed program against previous disclosures before making its answers available. A trusted host can prepare a question in advance and commit it without invoking the solver again. If another release commits first, the approval expires.

With [`runtime init --backend wasm`](docs/wasm.md), each release runs in an import-free WebAssembly module alongside the Rust evaluator. The host compares every message and omission before committing. Rust retains control of grants, recipients and disclosure history.

The local prototype stores fixed inputs and committed messages in a private plaintext directory. Use synthetic data. [Read the runtime model](docs/runtime.md) for the trust boundary and recovery rules.

## Limit each program’s authority

A merchant may be allowed to learn both payment coverage and loyalty status. A checkout program granted only `coverage` may release the first fact. Even a constant message sent only to members would disclose the second fact through silence.

```text
reveal balance >= price to merchant via coverage;
```

The host supplies the grant separately. The checker applies the channel's rules, its parent budgets and the recipient's overall policy. [Run the example](compiler/README.md#capability-enforcement) or read the [capability design](docs/capabilities.md).

## Compile a program

The [finite compiler](compiler/README.md#finite-reference-compiler) accepts typed inputs, pure functions, local bindings, conditionals and ordered releases. It infers each output over a finite set of cases and checks the resulting history for every declared observer and group.

```text
input north: Bool;
fn depot(n: Bool) -> Text { if n { "A" } else { "B" } }
reveal depot(north) to courier;
reveal north to courier;
```

The depot reveals the zone. Sending the same fact as a Boolean costs zero additional bits. To compile the [full example](examples/programs/dispatch.ras), use Python 3.9+, stable Rust and Cargo.

```sh
cargo fetch --locked --manifest-path compiler/Cargo.toml
out=$(mktemp -d)
python3 raspelc.py build examples/programs/dispatch.rsp examples/programs/dispatch.ras -o "$out/dispatch"
"$out/dispatch" 2
```

The output is a local native simulator. It contains the declared input cases and prints all recipient records for debugging. Use synthetic data. The compiler verifies each native trace before installing the executable.

## Try Raspel

The separate session checker runs on Python 3.9+ with no third-party dependencies. From the repository root, run these commands in a POSIX shell.

```sh
session=$(mktemp -d)
python3 raspel.py init examples/schedule.rsp "$session/demo.sqlite"
python3 raspel.py step "$session/demo.sqlite" building facilities
python3 raspel.py step "$session/demo.sqlite" shift scheduler
```

The last command intentionally exits with status 1. The first observation remains recorded.

```text
shared | step 1.000 | total 2.000/2 bits | delta 1.000 | DENY preserve team failed: at a, support is ruled out
REJECTED | state unchanged
```

## Explore the language

| Question | Runnable example |
| --- | --- |
| Can two recipients infer a fact neither knows alone? | [Shared schedules](examples/schedule.rsp) |
| What can a public reader infer from linked wallet activity? | [Wallet disclosures](examples/wallet.rsp) |
| Can two noisy answers make someone too confident? | [Posterior lift](examples/noisy.rsp) |
| Does repeating a question reveal something new tomorrow? | [Sensor readings](examples/sensor.rsp) |

## What runs today

The reference checker evaluates explicit tables of possible observations. It remembers prior releases in a local database, checks individual and group policies, and explains denials. It simulates releases without sending data. Its guarantees cover the observations and relationships you model.

The [type and effect calculus](docs/type-effects.md) explains why a branch can leak a fact even when neither output contains it. The [Rust compiler](compiler/README.md) checks individual programs and persistent symbolic sessions using Z3. The native examples run locally and do not enforce session histories.

Fetch the locked compiler dependencies once with `cargo fetch --locked --manifest-path compiler/Cargo.toml`. Run `cargo test --locked --offline --manifest-path compiler/Cargo.toml` and `python3 -m unittest discover -s tests -v` to exercise both layers. The symbolic integration tests require Z3 on your PATH or an absolute executable path in `RASPEL_Z3`.

## Papers and design

The [whitepaper](paper/whitepaper/raspel.pdf) sets out the finite 0.3 model with every result labelled by status: established, prior work, the project's own, proved, tested, implemented, proposed or conjecture. Its LaTeX source and figure scripts are in [paper/whitepaper](paper/whitepaper). The [design notes](docs) cover the compiler, runtime and native output that came later.

The visual identity and its sources are described in [DESIGN.md](DESIGN.md). The website lives in [site](site).

## License

Raspel is released under the [MIT License](LICENSE).
