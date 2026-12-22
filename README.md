<p align="center">
  <a href="https://raspel.org">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="brand/logo/raspel-lockup-dark.svg">
      <img alt="Raspel" src="brand/logo/raspel-lockup-light.svg" width="240">
    </picture>
  </a>
</p>

<p align="center"><strong>The privacy-native programming language for humans and AI agents.</strong></p>

<p align="center">
  <a href="https://raspel.org">Website</a>
  &nbsp;·&nbsp;
  <a href="#try-raspel">Quickstart</a>
  &nbsp;·&nbsp;
  <a href="#documentation">Docs</a>
  &nbsp;·&nbsp;
  <a href="paper/whitepaper/raspel.pdf">Whitepaper</a>
  &nbsp;·&nbsp;
  <a href="examples">Examples</a>
</p>

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/home-dark.webp">
  <img alt="The raspel.org home page: a recorded run of the capabilities example, with its code and output" src="assets/readme/home-light.webp">
</picture>

A shopping agent can give away your spending limit without ever sending the number. All a store has to do is keep asking whether you can afford a different price.

Raspel lets you say who can learn which facts, how much they can learn together, and how many values of a secret must remain possible. The compiler checks the answers a program could give. The runtime also accounts for answers recipients already have.

> [!NOTE]
> Raspel is a research preview. The local runtime stores inputs and messages in plaintext. Use synthetic data. [What runs today](#what-runs-today) describes the limits.

## Try Raspel

[Reserve](apps/reserve) lets two shops ask about the same private spending limit. This is the entire [store program](apps/reserve/store.ras).

```raspel
input limit: Int;

fn fits(limit: Int, price: Int) -> Bool {
    price <= limit
}

reveal fits(limit, 180) to store;
```

The buyer's [policy](apps/reserve/rules.rpl) treats the shops as a group called `network`. The group can learn one bit across all requests. A separate [rule](apps/reserve/protect.rpl) requires every possible answer history to leave at least 51 distinct limits.

```raspel
retain network 51 values of limit;
```

With Rust 1.89+, Z3 and Node.js 22+ installed, run the demo locally.

```sh
git clone https://github.com/gloamlabs/raspel.git
cd raspel
cargo build --locked --release --manifest-path compiler/Cargo.toml
node apps/reserve/server.mjs
```

Open the printed local address and try the default buyer with a **\$215** limit. The possible limits start at \$0 and go up to \$500 in whole dollars.

| Action | What the shop receives | What the shops know together |
| --- | --- | --- |
| Store asks about \$180 | Yes | The limit is at least \$180. |
| Partner asks about \$240 | No answer | The same 321 limits remain possible. |
| Partner matches \$180 | Yes | The partner learns the answer. The group learns nothing new. |

Why block \$240? Together the two answers would distinguish three ranges. One bit permits only two. The decision holds for every possible buyer, even one who answered no to the first offer.

Now start over and ask about \$500 first. One bit would allow that question, but a yes would identify the limit exactly. The 51-value rule blocks it. [See how the two checks work](docs/minimum-support.md) or [preview the decision without a buyer](apps/reserve/README.md#write-the-decision-once).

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

## Limit each program’s authority

A merchant may be allowed to learn both payment coverage and loyalty status. A checkout program granted only `coverage` may release the first fact. Even a constant message sent only to members would disclose the second fact through silence.

```text
reveal balance >= price to merchant via coverage;
```

The host supplies the grant separately. The checker applies the channel's rules, its parent budgets and the recipient's overall policy. [Run the example](compiler/README.md#capability-enforcement) or read the [capability design](docs/capabilities.md).

## Check what accumulates across programs

The [Rust session checker](compiler/README.md#check-multiple-programs-in-one-session) can link programs over the same symbolic inputs. It proves when repeating an answer in different words adds zero information. It can also reject a second program that would reveal too much in combination with the first.

In the [age example](examples/session), two applications ask whether a person is at least 18 and at least 21. Together the answers distinguish three age ranges. A one-bit group budget allows two. Raspel can find a violating triple of ages over all nonnegative integers without reading a person's age.

## Enforce a release locally

The [Rust runtime](compiler/README.md#local-runtime) checks the proposed program against previous disclosures before making its answers available. A trusted host can prepare a question in advance and commit it without invoking the solver again. If another release commits first, the approval expires.

With [`runtime init --backend wasm`](docs/wasm.md), each release runs in an import-free WebAssembly module alongside the Rust evaluator. The host compares every message and omission before committing. Rust retains control of grants, recipients and disclosure history.

The local prototype stores fixed inputs and committed messages in a private plaintext directory. Use synthetic data. [Read the runtime model](docs/runtime.md) for the trust boundary and recovery rules.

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

## Public finance benchmarks

Raspel compiles public computations directly to Solana sBPF and EVM bytecode. We ran 14 financial operations with 10,000 accepted calls per operation and implementation in each local simulator. Raspel used less compute on average for each operation than the comparison builds. Individual calls varied.

| Local environment | Implementation | Mean per accepted call | P95 | Program size |
| --- | --- | ---: | ---: | ---: |
| LiteSVM | **Raspel** | **129.41 CU** | **338 CU** | **8,080 B** |
| LiteSVM | Rootbit 3.5 | 139.96 CU | 359 CU | 8,392 B |
| EthereumJS · Cancun | **Raspel** | **32,870.14 gas** | **33,354 gas** | **2,656 B** |
| EthereumJS · Cancun | Solidity | 33,272.23 gas | 33,781 gas | 3,383 B |
| EthereumJS · Cancun | Vyper | 34,231.19 gas | 35,705 gas | 5,781 B |

Sizes measure the Solana ELF or EVM runtime bytecode. EVM deployment execution used 553,853 gas for Raspel, 699,421 for Solidity and 1,179,487 for Vyper. The results cover these public programs and inputs only. Keep private inputs off-chain.

The [Solana report](benchmarks/finance/README.md) and [EVM report](benchmarks/evm/finance/README.md) include source, build settings, rejected calls, a second input set and reproduction commands.

## Documentation

Start with the [online guides](https://raspel.org/docs/) or run a [use case](docs/use-cases.md) from this checkout.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/docs-dark.webp">
  <img alt="A design note on raspel.org with coloured Raspel policy code" src="assets/readme/docs-light.webp">
</picture>

| | Read | What it covers |
| --- | --- | --- |
| Guide | [Getting started](docs/alpha.md) | Build the Rust compiler, compile a program and check what two apps learn across runs. |
| Guide | [Compiler guide](compiler/README.md) | Prove, build, check sessions and run the local runtime with raspelc. |
| Guide | [Private arithmetic](docs/private-arithmetic.md) | Check which amounts two payroll reports reveal together, without a solver. |
| Guide | [Disclosure quorums](continuity/QUORUM.md) | Keep cumulative disclosure checks working across witness outages and conflicting replies. |
| Guide | [Rollback-resistant history](continuity/README.md) | Serialize certified releases across devices using one or two independent witnesses. |
| Guide | [Composing certificates](proof/COMPOSITION.md) | Check cumulative disclosure without replaying prior programs. |
| Guide | [Proof-carrying Wasm](proof/README.md) | Check a compiled module and its disclosure certificate with an independent Rust verifier. |
| Guide | [Solver-free machine proofs](docs/local-machine.md) | Prove signed 64-bit arithmetic safe and check what a sequence of answers reveals. |
| Guide | [Browser SDK](sdk/README.md) | Check bounded policies in WebAssembly and retain disclosure history across tabs and reloads with TypeScript. |
| Guide | [Embed the checker](examples/embedding/README.md) | Check a program or a whole session in Rust or WebAssembly with a host-supplied solver. |
| Guide | [Solana and EVM](docs/chain-targets.md) | Compile public predicates, checked arithmetic and state transitions. See the [Gloam examples](examples/gloam/README.md). |
| Guide | [Minimum support](docs/minimum-support.md) | Keep at least a specified number of secret values possible. |
| Guide | [Changing data](docs/changing-data.md) | Track what earlier answers reveal as the underlying data changes. |
| Guide | [Wallet examples](docs/bounded-memory.md) | Check changing [Solana](examples/solana/README.md) and [Zcash](examples/zcash/README.md) allocations locally. |
| Guide | [Finite checker](docs/checker.md) | The Python reference model: worlds, views, budgets and weighted lift. |
| 01 | [Type and effect calculus](docs/type-effects.md) | How a type system can summarize what a program reveals. |
| 02 | [Symbolic disclosure](docs/symbolic.md) | Z3 checks authority and budgets over every legal input. |
| 03 | [Persistent disclosure](docs/persistent.md) | Histories across runs, and when a step can be safely forgotten. |
| 04 | [Adaptive disclosure](docs/adaptive.md) | Follow-up questions, guards, stopping and silence. |
| 05 | [Runtime enforcement](docs/runtime.md) | Prepare, commit and read verified releases on fixed inputs. |
| | [Persistent specialization](docs/persistent-specialization.md) | Reuse proven disclosure history across runs in the Rust runtime. |
| 06 | [Capabilities](docs/capabilities.md) | Grants, parent budgets, confinement and revocation. |
| 07 | [WebAssembly evaluation](docs/wasm.md) | An import-free Wasm backend cross-checked against Rust. |
| 08 | [Process isolation](docs/process-isolation.md) | Wasm validation and execution in one-shot macOS workers. |
| 09 | [External effects](docs/effects.md) | Disclosure budgets and attempt limits for physical actions. |
| 10 | [Native compilation](docs/native.md) | LLVM objects, and optimizations proved to keep every answer. |
|  | [Known guards](docs/known-guards.md) | Specialize native release paths only when every scope already knows the guard. |

## Whitepaper

[**A Computational Theory of Information Disclosure**](paper/whitepaper/raspel.pdf) · Edition 0.3, revision 2 · 38 pages

The paper derives the disclosure budget, explains what a checker must remember across runs, and shows how pooling observations changes what recipients can infer. Appendix E works through Reserve, including the two checks above and the commands to reproduce the decision.

The proofs cover the finite model. Soundness of the revised type and effect system remains a conjecture. See the [LaTeX source and build instructions](paper/whitepaper), [review notes](paper/whitepaper/MATH-REVIEW.md) and [original foundations paper](paper/foundations.md).

## The website

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/phones-dark.webp">
  <img alt="raspel.org on a phone: the home page, a design note and the whitepaper" src="assets/readme/phones-light.webp">
</picture>

[raspel.org](https://raspel.org) and [raspel.dev](https://raspel.dev) are built from this repository. The website lives in [site](site). The visual identity and its sources are described in [DESIGN.md](DESIGN.md).

## License

Raspel is released under the [MIT License](LICENSE).

<br>

<p align="center"><sub>Built by Duke at <a href="https://github.com/gloamlabs">Gloam Labs</a></sub></p>
