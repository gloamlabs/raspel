# Raspel compiler

[Use cases](../docs/use-cases.md) · [Changing data](../docs/changing-data.md) · [Reserve demo](../apps/reserve) · [Wallet example](../examples/zcash) · [Minimum support](../docs/minimum-support.md) · [Getting started](../docs/alpha.md) · [Native backend](../docs/native.md) · [Symbolic disclosure](../docs/symbolic.md) · [Type and effect calculus](../docs/type-effects.md) · [Source grammar](#grammar) · [Examples](../examples/symbolic)

The Rust compiler checks what each recipient can learn from a program's outputs. A separate policy defines the inputs, legal values, recipients, permitted facts and budgets. The same `.ras` source can also run against the finite reference model.

| Goal | Entry point | Input model | Requirements |
| --- | --- | --- | --- |
| [Produce proof-carrying Wasm](../proof/README.md) | `raspelc certify POLICY PROGRAM -o NEW_DIR` | Complete fixed-input program | Rust and the standalone proof checker |
| [Certify changing inputs](../proof/TEMPORAL.md) | `raspel::api::certify_temporal` | Fixed schedule, weighted translations | Rust and the standalone proof checker |
| [Certify symbolic probability](../proof/PROBABILITY.md) | `raspelc certify --lift POLICY PROGRAM -o NEW_DIR` | Measured machine programs | Rust and the standalone proof checker |
| [Certify unbounded counts](../proof/PROBABILITY.md) | `raspelc certify --analysis POLICY PROGRAM -o NEW_DIR` | Telescoping prior, analysis only | Rust and the standalone proof checker |
| [Prove signed arithmetic locally](../docs/local-machine.md) | `raspelc prove --no-solver` or `Checker::check_machine` | Fixed Bool and signed Int inputs | Rust or the browser SDK |
| [Check private arithmetic](../docs/private-arithmetic.md) | `raspelc prove` or `prove --math-int` | Signed 64-bit execution or mathematical analysis | Z3 for default machine range proofs, Rust alone for supported mathematical fragments |
| Prove a deterministic policy | `raspelc prove` | `.rpl` predicates | Rust toolchain and Z3 |
| Build a native executable for new inputs | `raspelc build` | `.rpl` predicates, signed 64-bit integers | Rust toolchain, native linker and Z3 |
| Emit a C-callable object or inspect LLVM IR | `raspelc object`, `raspelc llvm` | Bool and Int slots | Rust and Z3, plus Clang for objects |
| [Compile a public on-chain check](../docs/chain-targets.md) | `raspelc sbpf`, `raspelc evm` | Public Bool and Int fields, one Bool decision | Built compiler and Z3 |
| [Write a public state transition](../examples/finance/README.md) | `raspelc state eval`, `state build`, `state evm` | Checked U64 inputs and one typed account | Built compiler |
| [Embed the checker](../examples/embedding/README.md) | `raspel::api::Checker` | One program or an in-memory history over fixed symbolic inputs | Rust, plus a trusted SMT solver for general proofs |
| Check programs across runs | `raspelc session` | Saved policy and retained programs | Rust 1.89+ and Z3 |
| Enforce releases locally | `raspelc runtime` | Fixed or changing inputs and recipient mailboxes | Unix, Rust 1.89+ and Z3 for new proofs |
| Inspect typed registers | `raspelc PROGRAM.ras` | Source only | Rust toolchain |
| [Prove symbolic lift](../docs/symbolic-lift.md) | `raspelc lift POLICY.rpl PROGRAM.ras ...` or `SymbolicLiftSession` | Explicit measure over machine inputs or unbounded natural thresholds | Rust |
| [Check weighted release sequences](../docs/robust-lift.md) | `raspelc weighted` or `raspel::api::WeightedSession` | Explicit positive weights in a finite `.rsp` model | Rust |
| Simulate cases or check posterior lift | `python3 raspelc.py` | `.rsp` finite model | Python 3.9+ and Rust toolchain |

## Prove and run a program

From the repository root on macOS or Linux, use stable Rust 1.89+ with Cargo and the [Z3 command-line solver](https://github.com/Z3Prover/z3/releases). Put `z3` on your PATH or set `RASPEL_Z3` to its absolute executable path. Fetch the locked Rust dependencies once before running any offline examples or tests. The generated executable runs without Python or Z3.

```sh
cargo fetch --locked --manifest-path compiler/Cargo.toml
cargo build --offline --locked --manifest-path compiler/Cargo.toml
c=compiler/target/debug/raspelc
"$c" prove --math-int examples/symbolic/limit.rpl examples/symbolic/limit.ras
out=$(mktemp -d)
"$c" build examples/symbolic/limit.rpl examples/symbolic/limit.ras -o "$out/limit"
printf '100\n20\n' | "$out/limit"
printf '19\n20\n' | "$out/limit"
```

The [merchant policy](../examples/symbolic/limit.rpl) permits the merchant to learn whether a balance covers a limit. Both inputs must be nonnegative.

```text
input balance: Int;
input limit: Int;
assume balance >= 0 && limit >= 0;
observer merchant budget 1;
allow merchant balance >= limit;
```

The [program](../examples/symbolic/limit.ras) uses a different expression for the same decision.

```text
input balance: Int;
input limit: Int;
let covered = !(balance < limit);
reveal if covered { "covered" } else { "short" } to merchant;
```

The first proof covers every pair of nonnegative mathematical integers. The build repeats verification on the signed 64-bit domain. The two runs print `merchant` followed by a tab and `"covered"` or `"short"`. Try replacing the last line with `reveal balance to merchant;` to see two inputs with identical permission and different observations.

**Runtime boundary.** Supply one UTF-8 line per policy input, in declaration order, then EOF. Accepted values are `true` or `false`, signed decimal integers and raw text. Invalid inputs fail before any releases. The local executable prints every recipient's records to one console. Use synthetic inputs. The executable has no isolated delivery, cross-run history or timing protection.

## Native objects and optimization

The compiler can lower a checked program directly to LLVM IR. The object target invokes Clang at optimization level 3. Link the result into a trusted host using the [scalar C header](include/raspel.h). Every slot has a presence word and a value word. A rejected input leaves the output buffer untouched.

```sh
d=$(mktemp -d)
p=examples/native/clearance
"$c" llvm "$p.rpl" "$p.ras" -o "$d/auction.ll"
"$c" object "$p.rpl" "$p.ras" -o "$d/auction.o"
clang -std=c11 -O3 -I compiler/include benchmarks/native/driver.c "$d/auction.o" -o "$d/check"
"$d/check"
```

The [native optimizer](../docs/native.md) proves that a simpler authorized predicate preserves the observed values and guards. In this example the resulting function no longer loads the private routing threshold. Compare against `object --no-rewrite` to disable optional substitutions. The standalone `build` path shares the optimizer and still supports Text through Rust. All native artifacts expose every slot to a trusted caller. They do not authorize external effects or enforce cross-run history.

## Local runtime

`raspelc runtime` commits verified answers to local mailboxes. Inputs stay fixed by default. For changing data, initialize with `runtime init --transition EDGE.rpt POLICY.rpl NEW_DIR` and supply each new tuple on stdin to `runtime advance DIR EXPECTED_EPOCH`. Epochs start at zero. A successful advance invalidates outstanding approvals and preserves committed observations and lifetime budgets. The [worked example](../docs/changing-data.md) uses the Rust mailbox backend. The runtime and solver use the same typed register graph and signed 64-bit domain. Use Rust 1.89+, a Unix host with local file locking, and Z3 on your PATH or in `RASPEL_Z3`.

[Bounded-memory checking](../docs/bounded-memory.md) uses multiword masks and exact integer regions without Z3. It accepts up to 512 candidate regions, including one wide integer with Boolean flags under supported transitions. Try `./examples/zcash/temporal.sh` or `python3 examples/solana/demo.py` after a release build. Start with `session init --bounded --transition EDGE POLICY DIR` for analysis or `runtime init --bounded --transition EDGE POLICY DIR` for delivery. Both accept `advance` in their own command family. The standalone session keeps a bounded snapshot. The mailbox retains all previous messages.

On a changing symbolic runtime, `runtime status DIR` reports `retained` and `reused` for committed operations. [Incremental verification](../docs/changing-data.md#reuse-a-proof-across-time) keeps all mailbox records and omits a program from future proofs only if every scope can already determine its observations.

**Use synthetic inputs only.** The private runtime directory stores plaintext inputs, source and messages. The CLI is for the trusted operator. The recipient argument selects a mailbox and provides no authentication.

```sh
cargo build --release --offline --locked --manifest-path compiler/Cargo.toml
c=compiler/target/release/raspelc
d="$(mktemp -d)/wallet"
printf '19\n' | "$c" runtime init examples/symbolic/eligibility.rpl "$d"
"$c" runtime prepare "$d" adult examples/session/adult.ras
"$c" runtime commit "$d" adult
"$c" runtime read "$d" adult app_a
```

The mailbox returns `true`. A second app asks whether the same person is at least 21. This command intentionally exits with status 1 because the two apps together would distinguish three age ranges under a one-bit cap.

```sh
"$c" runtime run "$d" second examples/session/over21.ras
```

Run `"$c" runtime status "$d"` to confirm `committed=1`. Repeating `commit` with the same ID recovers the original status. No message exists for `second`.

| Command | Behavior |
| --- | --- |
| `init [--backend rust\|wasm\|wasm-process] [--require-capabilities] [--socket NAME PATH]... POLICY NEW_DIR` | Read one input per policy declaration from stdin, in order, then EOF. Validate types and assumptions. |
| `prepare DIR ID PROGRAM` | Prove and pin the exact source for the current history. No delivery. |
| `commit DIR ID` | Check freshness, evaluate and commit all recipients together without Z3. |
| `run DIR ID PROGRAM [--specialize-known]` | Check and commit in one command. For a fresh Rust mailbox operation, optionally reuse prior knowledge before passing any `--grant` arguments. |
| `receipt DIR ID` | Inspect a datagram reservation or submission without sending it again. |
| `read DIR ID RECIPIENT` | Read only this individual's committed records. Repeatable. |
| `revoke DIR NAME` | Revoke one capability and block use of its descendants. |
| `status DIR` | Report committed, prepared, stale and blocked operation counts along with the revocation count and backend. |

IDs use 1–128 ASCII letters, digits, dots, underscores or hyphens. Every commit invalidates outstanding approvals. Use a fresh ID to resubmit a stale operation. Only `read` emits payloads on stdout. A datagram may also leave through the bound host socket. An error after reservation can leave a charge. Inspect `receipt` before choosing a new ID. Each line is a Boolean, signed integer, quoted Rust debug string or the literal `absent` for an omitted slot. Diagnostics and counts go to stderr. Exit codes are 0 for success, 1 for policy denial and 2 for errors, stale approvals or inconclusive checks.

[Persistent specialization and example](../docs/persistent-specialization.md) · [Runtime design and recovery](../docs/runtime.md) · [Rust implementation](src/runtime.rs) · [Latency benchmark](../benchmarks/runtime.py)

### WebAssembly backend

Choose `runtime init --backend wasm` to require a fresh, import-free WebAssembly evaluation alongside the Rust reference evaluation for every new delivery. The runtime compares the presence and payload of every slot. A mismatch, trap or exceeded limit prevents publication. The Rust host retains all authority over grants, recipient selection and history.

The backend is fixed at initialization. Existing directories and new ones without a flag use Rust. The experimental backend runs in process and accepts only compiler-generated modules. See the [checkout walkthrough and isolation limits](../docs/wasm.md#try-it).

### Isolated Wasm worker

On macOS, choose `runtime init --backend wasm-process` to run validation and execution inside a fresh sandboxed worker. The parent sends a bounded request only after sandbox checks pass. It requires an exact response, a successful exit and equality with Rust before publishing. Other platforms reject this mode. The macOS adapter uses a deprecated OS interface and is experimental. See [process isolation and the checkout example](../docs/process-isolation.md).

## Capability enforcement

Give a program a specific channel to an individual. The [checkout policy](../examples/capabilities/checkout.rpl) defines two narrower grants under a shared one-bit limit.

```text
capability checkout to merchant budget 1;
allow checkout balance >= price;
allow checkout member;

capability coverage from checkout budget 1;
allow coverage balance >= price;

capability loyalty from checkout budget 1;
allow loyalty member;
```

The [payment program](../examples/capabilities/coverage.ras) requests `coverage` by adding `via coverage` to its release. Run from the repository root with the local runtime prerequisites above.

```sh
cargo build --release --offline --locked --manifest-path compiler/Cargo.toml
c=compiler/target/release/raspelc
a=examples/capabilities
d="$(mktemp -d)/checkout"
printf '100\n20\ntrue\n' | "$c" runtime init --require-capabilities "$a/checkout.rpl" "$d"
"$c" runtime run "$d" order "$a/coverage.ras" --grant coverage
"$c" runtime read "$d" order merchant
```

The result is `"covered"`. Try these denials individually.

```sh
"$c" runtime run "$d" missing "$a/coverage.ras"
"$c" runtime run "$d" extra "$a/loyalty.ras" --grant loyalty
"$c" prove "$a/checkout.rpl" "$a/silence.ras"
```

The first has no host grant. The second exceeds the shared `checkout` budget. The third shows how sending a constant only to members leaks loyalty status through a channel restricted to coverage.

Revocation blocks even a previously prepared operation. The last command intentionally fails.

```sh
"$c" runtime prepare "$d" retry "$a/coverage.ras" --grant coverage
"$c" runtime revoke "$d" checkout
"$c" runtime commit "$d" retry --grant coverage
```

- A policy declaring any capability requires `via NAME` on every reveal and request. Use `--require-capabilities` at initialization to reject policies without grants.
- The trusted host supplies the exact set of required names, one `--grant NAME` per distinct name on `run`, `prepare` and `commit`. Never derive host authorization from untrusted source alone.
- Each child inherits its destination. The checker enforces its own rules, every ancestor, the individual and declared groups. Capabilities accept `allow` and `preserve` but no `knows`. Only the policy author may define grants.
- Revocation is permanent in this runtime. It applies to descendants and leaves existing messages and budget charges intact.
- `prove` and `session` check hypothetical use without delivering anything. Use the Rust runtime for execution. The native simulator and finite IR export do not accept capability programs.

See the [confinement argument and trust boundary](../docs/capabilities.md). The host CLI controls all grants and reads. It must remain separate from untrusted callers.

## External effects

A grant can authorize a single kind of external action. In the [sensor policy](../examples/effects/temperature.rpl), the declaration `capability alarm from sensor budget 1 datagram 2;` allows two attempts with a shared one-bit disclosure limit. A program requests one optional Boolean observation.

```text
input temperature: Int;
emit temperature >= 40 to operator via alarm;
```

Try a real local listener after fetching dependencies and configuring Z3.

```sh
cargo build --release --offline --locked --manifest-path compiler/Cargo.toml
python3 examples/effects/demo.py --backend wasm
```

At initialization the trusted operator supplies `--socket alarm /absolute/private/path.sock` for a listening Unix datagram socket. The monitor requires `--grant alarm`, checks disclosure, records the attempt durably and then sends a single byte. A repeated ID never sends again. The mailbox and charge remain after a failed attempt. See [external effects](../docs/effects.md) for absence encoding, recovery, peer trust and the [benchmark](../benchmarks/effects.py).

## Adaptive questions

A program can choose a follow-up question from earlier answers. The [score example](../examples/adaptive/score.ras) learns one of four bands with two delivered answers.

```text
input score: Int;
let high = score >= 50;
reveal high to coach;
request score >= 75 by coach when high;
request score >= 25 by coach when !high;
```

A `request` must be decidable from the requester's own initial knowledge and earlier observations. A sender may use private facts to control `reveal value to recipient when condition;`. Recipients can distinguish a missing reply from a delivered value. A `stop when condition;` suppresses the remaining messages of this program when the condition holds. Each guard must be Boolean.

```sh
cargo build --offline --locked --manifest-path compiler/Cargo.toml
c=compiler/target/debug/raspelc
a=examples/adaptive
"$c" prove "$a/score.rpl" "$a/score.ras"
s="$(mktemp -d)/coach"
"$c" session init "$a/score.rpl" "$s"
"$c" session step "$s" "$a/first.ras"
"$c" session step --measure "$s" "$a/followup.ras"
```

The follow-up is possible after the first answer. In isolation the same request fails, since the coach cannot yet decide whether to ask it. Run these two expected denials separately.

```sh
"$c" prove "$a/score.rpl" "$a/followup.ras"
"$c" prove "$a/score.rpl" "$a/silence.ras"
```

The second program sends only `"ready"`, but its silence distinguishes scores that should stay indistinguishable. The [adaptive semantics](../docs/adaptive.md) explain why. Both simulators print only delivered records. The proof assumes the recipient can identify each expected slot, including omissions.

## Preview a conversation

Run a proposed sequence without supplying private inputs, creating a directory or sending any messages. From the repo root, try the [Reserve example](../apps/reserve).

```sh
cd apps/reserve
../../compiler/target/release/raspelc preview rules.rpl store.ras partner.ras match.ras
```

The preview starts with an empty history. Each accepted program becomes part of the next proof. A rejected program leaves the prefix unchanged, so the compiler can check a safer alternative in the same invocation. Here the network goes from two possible transcripts to a proposed three. The partner's different price is blocked, then the matching price passes. The command exits 1 if any proposal was blocked, 0 if all passed and 2 on error or an inconclusive check. Input examples in counterexamples come from the solver. The view measurements use the same bounded width calculation as `session step --measure`.

Preview is symbolic analysis only. Runtime grants, revocations, quotas and storage are checked separately at execution.

## Check multiple programs in one session

The Rust session checker compares a proposed program with earlier programs under one fixed policy. Each command below starts a new process. Use stable Rust 1.89 or newer, a local filesystem with file locking, and Z3 as described above.

```sh
cargo build --offline --locked --manifest-path compiler/Cargo.toml
c=compiler/target/debug/raspelc
s="$(mktemp -d)/wallet"
"$c" session init --math-int examples/symbolic/eligibility.rpl "$s"
"$c" session step --measure "$s" examples/session/adult.ras
"$c" session step --measure "$s" examples/session/repeat.ras
"$c" session step --measure "$s" examples/session/over21.ras
```

The last command intentionally exits with status 1. The two recipients could distinguish three age ranges together. Their group budget allows two. Run `"$c" session status "$s"` to recheck the saved history. Expect `accepted=2 retained=1`. Answering the first question in different words adds no distinction, so the checker can discard the second program after proving it redundant.

| Proposal | Prior group width | Largest split | Proposed group width | Result |
| --- | ---: | ---: | ---: | --- |
| At least 18 | 1 | 2 | 2 | Commit |
| Same fact as text | 2 | 1 | 2 | Commit and compact |
| At least 21 | 2 | 2 | 3 | Reject |

Omit `--measure` to skip the extra width searches. Omit `--math-int` at initialization for signed 64-bit inputs. Each policy input denotes one shared value across programs. Model a changing reading with distinct policy inputs and explicit constraints. Each program has its own local definitions.

**Scope.** This is a local analysis of proposed code. The session stores policy and program source. Use a trusted private directory. A fresh directory starts a fresh budget. Neither `build` nor the native executable enforces a session. See [persistent symbolic disclosure](../docs/persistent.md) for the compression proof, query bounds and operational assumptions.

## Writing a symbolic policy

Each declaration ends with a semicolon. Define names before use. Policy expressions can use earlier inputs and policy-local bindings. A policy cannot refer to program variables or functions. The program must match their types and may use a subset of them. Keep this policy under independent review because changing a permission changes the property being proved.

| Declaration | Meaning |
| --- | --- |
| `input x: Int;` | Declare an input to the model. |
| `let adult = x >= 18;` | Name a fact for reuse inside the policy. This alone grants no permission. |
| `assume x >= 0;` | Restrict legal inputs. The compiler rejects an empty domain. |
| `observer a budget 1;` | Permit at most two distinct output histories for a fixed baseline. |
| `knows a x >= 18;` | Treat this fact as already known. |
| `allow a x >= 21;` | Allow distinctions determined by this fact and other permissions. Without permissions, the trace must be determined by the baseline alone. |
| `preserve a x >= 65;` | Keep every previously possible value of this expression possible after any trace. |
| `retain a 51 values of x;` | Require at least 51 distinct values of the expression in every possible view, including initial knowledge. |
| `coalition joint a b budget 1;` | Pool two declared observers' baselines and traces. Give the group its own `allow` and `preserve` rules. |

The declarations in the table illustrate syntax independently. These three complete examples each fail for a different reason. Run them separately.

```sh
"$c" prove examples/symbolic/dispatch.rpl examples/programs/implicit.ras
"$c" prove examples/symbolic/eligibility.rpl examples/programs/eligibility.ras
"$c" prove examples/symbolic/team.rpl examples/symbolic/team.ras
```

1. A branch exposes an unauthorized east/west distinction.
2. Two age tests yield three joint outcomes. The group budget allows two.
3. Building and shift together determine a protected fact, even though each recipient alone can still imagine both values.

Exit status 0 indicates success, 1 a policy counterexample and 2 an error or inconclusive result. Only a successful build installs a new executable. Existing output paths are never overwritten. A solver timeout, unsupported probability rule or unresolved budget above the [17-copy expansion limit](../docs/symbolic.md#3-a-k-bit-budget-is-a-cardinality-assertion) blocks the build.

### Bound what must stay uncertain

Use `retain SCOPE K values of EXPR;` with a positive 32-bit count. The compiler checks every final view of that observer, coalition or capability, including conditional presence and prior answers. It checks the initial view even when the scope receives nothing. The rule grants no authority. Runtime initialization with a retention contract checks the baseline through Z3 before creating a directory.

The [integer interval checker](../docs/minimum-support.md) handles large counts for suitable signed-integer expressions. General quantified checks currently support up to 64 values. Inconclusive proofs fail closed. In a finite `.rsp` model, put `retain 3 values of tier` under the relevant observer or coalition.

Run `./examples/zcash/demo.sh` after a release build to compare two wallet questions with the same transcript budget and very different minimums. All amounts are synthetic.

## Finite reference compiler

The [finite driver](../raspelc.py) turns a typed `.ras` program and a trusted `.rsp` model into a **native simulator for the declared finite worlds**. It infers output tables from expressions. A programmer no longer has to hand-author a table for every proposed release.

The compiler checks one execution starting from the model's declared baseline. There is no network I/O in the source language. The simulator prints the complete trace, including all recipients, to the developer's terminal. Use synthetic inputs. The executable embeds model data and is unsuitable for distribution to observers.

### First finite build

Requirements are Python 3.9+, a current stable Rust toolchain with Cargo, and a native linker. The finite driver uses the Python standard library and invokes the compiler offline. Fetch the locked Rust dependencies as shown above. Run from the repository root on macOS or Linux.

```sh
out=$(mktemp -d)
python3 raspelc.py build examples/programs/dispatch.rsp examples/programs/dispatch.ras --dump-ir -o "$out/dispatch"
"$out/dispatch" 2
```

World 2 is the third column, SW. It prints the following three records, with a tab between the recipient and value.

```text
courier	B
courier	false
courier	ready
```

Use `--all` on the generated executable to simulate all cases in model order. The driver already checks those native traces against its inferred values before installing the file. `build` refuses to overwrite an existing path.

### Dispatch example

```text
input north: Bool;
input east: Bool;

fn depot(n: Bool) -> Text {
    if n { "A" } else { "B" }
}

let code = depot(north);
reveal code to courier;
reveal north to courier;
reveal if east { "ready" } else { "ready" } to courier;
```

In [the model](../examples/programs/dispatch.rsp), the courier may learn north versus south. The depot label costs one bit. Revealing `north` then costs zero. Both branches of the last expression give the same string, so that release also costs zero. Change the last expression to `if east { "van" } else { "bike" }` and the program fails because NW and NE can now be distinguished.

### Three expected finite denials

Run separately. Each command exits with status 1.

```sh
python3 raspelc.py check examples/programs/dispatch.rsp examples/programs/implicit.ras
python3 raspelc.py check examples/programs/eligibility.rsp examples/programs/eligibility.ras
python3 raspelc.py check examples/noisy.rsp examples/programs/occupancy.ras
```

| Source | First failing release | Reason |
| --- | --- | --- |
| `implicit.ras` | line 2 | East and west are distinguished without authority. The one-bit cap alone passes. |
| `eligibility.ras` | line 4 | Two linked age tests yield three answer pairs. The public group is limited to two. |
| `occupancy.ras` | line 5 | Both noisy readings preserve the possibility of presence and absence. The peak posterior lift of the group reaches 9/5, over 3/2. |

Status 0 means success, 1 means disclosure denial and 2 means invalid input or a build error. Check the exit status before using an output path. A failed build does not remove a pre-existing executable.

## Grammar

```text
program    ::= declaration+
declaration::= "input" name ":" type ";"
             | "fn" name "(" parameter ("," parameter)* ")" "->" type "{" binding* expr "}"
             | binding
             | "reveal" expr "to" name ["via" name] ["when" expr] ";"
             | "request" expr "by" name ["via" name] "when" expr ";"
             | "emit" expr "to" name "via" name ["when" expr] ";"
             | "stop" "when" expr ";"
parameter  ::= name ":" type
binding    ::= "let" name "=" expr ";"
type       ::= "Bool" | "Int" | "Text"
expr       ::= literal | name | name "(" expr ("," expr)* ")" | "(" expr ")"
             | "!" expr | expr operator expr
             | "if" expr "{" expr "}" "else" "{" expr "}"
operator   ::= "||" | "&&" | "==" | "!=" | "<" | ">" | "<=" | ">="
```

In [fixed-input private programs](../docs/private-arithmetic.md), signed literals, addition, subtraction, multiplication by a literal, floor division by a positive literal and binary `min` and `max` extend this grammar. The policy may use `budget unlimited` in that mode.

Operators above are grouped from low to high precedence as disjunction, conjunction, equality, ordering, then unary negation. Binary operators associate left. Source literals are `true`, `false`, nonnegative decimal integers within signed 64-bit range and double-quoted printable ASCII text without escapes. Use `#` for a line comment. Identifiers use ASCII letters, digits and underscores, starting with a letter or underscore.

In finite mode an input name must match a view in the model. A Bool input uses `true` or `false`. Int accepts signed 64-bit decimal values with an optional leading minus. Text retains each model token verbatim. Functions take one or more typed arguments, are pure and may call earlier functions. They do not recurse or capture top-level values. A body may introduce sequential local bindings before the final expression. Each binding can use parameters and previous locals. Duplicate names and trailing commas are errors. A program has at least one reveal or request, or exactly one Boolean emit as its sole release. Emit requires a datagram grant and is unavailable in the finite simulator. Potential messages have a fixed order and recipient. Their delivery may depend on earlier answers. There are no loops or arbitrary host calls in this fragment.

### An expression with a name

```raspel
input limit: Int;

fn quote(limit: Int, price: Int) -> Text {
    let fits = price <= limit;
    if fits { "within budget" } else { "over budget" }
}

reveal quote(limit, 180) to store;
```

Only the final line creates an observation. The function is type-checked once, then inlined at each call. A wrong argument such as `quote(limit, true)` gets a diagnostic pointing at `true` and naming the parameter `price`. Plain source compilation, `prove`, native compilation and `preview` show short source lines for errors with numeric locations. The runtime omits source excerpts.

## Finite implementation

1. [Rust front end](src/lib.rs) lexes, resolves names, checks types and lowers to immutable registers. Function bodies are type-checked even when unused. Calls inline their register graphs using a fresh argument mapping.
2. [Driver](../raspelc.py) evaluates each register over feasible rows and produces one column per release. The finite driver calls the Rust executable in register-output mode.
3. [Policy engine](../raspel.py) checks each prefix for individuals and declared groups. [Weighted analysis](../risk.py) uses exact fractions for lift limits.
4. The driver lowers the same registers to Rust expressions and uses `rustc` to produce the host executable. Every finite output is compared before installation. No executable is generated on policy denial.

With n worlds, r inlined registers and e releases, evaluating the pure register graph takes O(nr) scalar operations and memory slots, plus the policy checks for e prefixes. Text length, integer mass arithmetic, code generation and inlining can add substantial costs. A function called many times can expand into a much larger graph.

## Tests

```sh
cargo test --offline --locked --manifest-path compiler/Cargo.toml
python3 -m unittest discover -s tests -v
```

The symbolic integration suite requires Z3 and compares 64 verdicts against the finite checker. It skips when Cargo or Z3 is unavailable. The finite integration tests require Cargo and rustc. Without them, Python reports the compiler tests as skipped. The suite compiles all 16 Boolean functions on the dispatch model's two inputs and compares each inferred result and verdict with the defining truth table.
