# Raspel · Isolated evaluation with WebAssembly

**Design note 07** · [Rust host](../compiler/src/runtime.rs) · [Wasm emitter and checks](../compiler/src/eval/wasm.rs) · [Integration tests](../tests/test_runtime.py) · [Run it](#try-it)

A checkout program can know both the balance and the price. It should be able to tell the merchant whether payment is covered. If the program could also choose a destination, write a log or decide how many packets to send, a proof about its answer would cover only part of what the merchant could learn.

Raspel gives the evaluator one job. Compute the values of a fixed list of potential observations. **Only the Rust host can turn those values into a disclosure.** The experimental `wasm` backend requires agreement between two evaluators before publication.

## 1. What must remain true?

Let $P$ be the policy, $H$ the committed disclosure history, $x$ the fixed legal input tuple, $p$ the exact submitted program and $G$ the current host grants. Let $R_p(x)$ be the ordered Rust reference slots, with a presence bit and a typed payload for each slot. A disabled slot has a canonical masked payload. Each recipient and capability is bound to a position in the plan.

For a new Wasm commit the runtime requires

$$
\begin{aligned}
\operatorname{Commit}(p) \implies {}&
\operatorname{Bound}(P,G,p) \land \operatorname{Admit}(P,H,p) \\
&\land \operatorname{Current}(P,H,p) \\
&\land W_p(\operatorname{encode}(x|_{L_p}))
= \operatorname{encode}(R_p(x)).
\end{aligned}
$$

$L_p$ contains the inputs reachable from a slot's presence or payload through the typed register graph. $W_p$ is the generated Wasm function. Equality covers arity, order, presence and every payload, including padding. A trap produces no matching result. The host publishes from $R_p(x)$ only. Here $\operatorname{Current}$ requires that the approval still refers to this source, generation, policy and backend at commit time. The input encoding projects to the live inputs in register order.

The symbolic check quantifies over the policy domain. The equality check covers this invocation. A guest could return the same authorized answer on one input and a different answer on another. Every invocation must pass its own comparison.

**Consequence for a successful commit.** The host chooses exactly the reference records, writes the same charge and advances the same history as the Rust path. By induction, matching successful commits from the same starting history give the same mailbox observations. This statement does not establish equal progress, timing or failure behavior. Both evaluators also share a front end. A mistake in that shared semantics can survive the comparison.

## 2. The execution boundary

```text
trusted policy + proposed source + host grants
                   │
          bind typed slots ─── preflight Wasm shape and fuel
                   │
         prove against history
                   │
      lock, recheck generation and grants
                   │
      ┌────────────┴──────────────────┐
      │                               │
Rust reference on x           fresh Wasmi instance
      │                       live scalar inputs only
      │                               │
      └──────── compare every slot ───┘
                       │
          atomic history + mailboxes
```

- `init --backend wasm` pins the backend in the local snapshot. The default is `rust`. Prior Rust snapshots keep their semantics. No later command can switch the backend.
- `prepare` binds the supplied grants, checks the fuel cost of the selected encoding and validates the module without running it, and proves the proposal against the current history. The runtime pins source and generation. It saves no executable artifact supplied by a caller.
- `commit` checks freshness and rebinds the exact grants, including ancestor revocations. It regenerates Wasm from the pinned source, evaluates both paths, then publishes in one snapshot. A prepared commit needs no solver.
- `run` combines admission and delivery. If the proof context changes while the solver is working, the runtime rechecks under the [runtime rules](runtime.md). A denial, failed preflight, trap or mismatched result publishes no new mail and spends no budget. There is no automatic fallback to Rust.
- `read` uses the existing host mailboxes. Neither evaluator can grant authority or send a message to a destination of its own choosing.

## 3. A scalar interface

The emitter walks backward from each slot through the register graph, retaining both sides of a conditional and its guard. This is a static dependency slice. The choice of arguments is independent of the actual branch taken. Unused inputs and policy-only expressions stay with the host.

```text
evaluate(i64 …) -> (present₀, payload₀, …, presentₙ₋₁, payloadₙ₋₁)
```

| Raspel value | Guest representation | Preserved operations |
| --- | --- | --- |
| `Bool` | 0 or 1 | Boolean logic, equality, selection |
| `Int` | Signed 64-bit integer, optionally order-coded on arithmetic-free graphs | Signed comparisons, equality, selection, checked-domain arithmetic |
| `Text` | Invocation-local integer ID | Equality, selection |
| Absent slot | 0 followed by encoded typed padding | Recipient sees `absent` |

The host interns live text literals first, then live text inputs in register order. Equal strings share an ID and unequal strings have different IDs. The function gets no text bytes or pointers. IDs expose equality to the evaluator and provide no confidentiality against the host.

**Arithmetic.** The [machine proof](private-arithmetic.md#machine-execution-and-overflow) establishes that each arithmetic result fits a signed word. The guest uses `i64.add`, `i64.sub` and `i64.mul` on exact words. A division uses the original numerator twice, so it gets a local. The guest subtracts one from `i64.div_s` exactly when `i64.rem_s` is negative. The divisor is always a positive literal. Any guest disagreement with checked Rust prevents delivery.

**Large integer literals.** When the arithmetic-free module exceeds 8 KiB, the compiler also tries [order codes](../compiler/src/eval/wasm/order.rs). It keeps the shorter module. This optimization applies only to comparisons and selections. Every live integer therefore comes from a literal or an input. Any strictly increasing encoding on those values preserves every decision. For an integer output the host encodes the expected Rust value and requires the guest word to match it exactly. The host also checks the code for zero on an absent integer slot. It writes the original integer to the recipient’s mailbox only when the slot is present.

Let $m$ be the number of live integer inputs. Sort the distinct live literals. Literal $i$, counting from zero, gets code $i(m+1)+m$. An argument equal to a literal uses its code. Any other argument has $i$ literals strictly below it and rank $j$ among the distinct integer inputs, and gets code $i(m+1)+j$. Since $0 \le j < m$, even a gap containing every input has room to preserve signed order and ties. The code calculation uses indices, so it never subtracts signed input values. The module and all literal codes are fixed before the private inputs are read for evaluation.

The worker can learn ordering and equality from these codes. The encoding reduces translation work and offers no confidentiality guarantee. It changes neither the Rust reference comparison nor the fuel limit.

The emitter checks the live register limit before sharing any expressions. Within that slice, it gives identical typed expressions one value number. The key includes input names, literals and operand order. It first orients integer order tests so that `x < y` and `y > x` share a value, while `x <= y` remains distinct. Neither a policy-only expression nor a dead binding can become the representative. The emitter then counts uses of each representative, including edges from every presence flag and payload. Two identical releases still occupy two slots.

Each input is a parameter. A computed register with multiple uses gets a local, assigned once in register order. Small constants with a one-byte signed immediate stay inline. A single-use register is computed on the operand stack when its consumer needs it. The compiler uses an explicit work list so that long chains of bindings do not require recursive calls. Each shared definition and each output expands only its single-use dependencies. This bounds the total work by the live graph and its edges, even when the same expression feeds both operands of many consecutive instructions.

**Choosing Boolean widths.** Wasm comparisons and negation produce 32-bit flags. Inputs, literals, locals, conditional arms and output slots use 64-bit words. Both encodings of a Boolean are exactly zero or one. Narrowing a Boolean word preserves its value, and zero extension restores the original word. This lets AND and OR run at either width. Integer and text comparisons still take full words.

The emitter minimizes the number of width conversions within each single-use tree of AND and OR operations. Let $d$ be the difference in conversion counts between computing a join at 32 bits and computing it at 64 bits, before converting its result for the parent. A child can always supply the other width with one cast. Its contribution to the parent's difference is therefore $\operatorname{sign}(d)$, with a fixed flag contributing $-1$ and a fixed word contributing $+1$. The two contributions add. Shared results are read as words, so a later use cannot change the representation stored for another consumer.

A negative sum favors flags, a positive sum favors words, and a tie uses the width the consumer requests. For example, in a chain starting with a Boolean parameter followed by many comparisons, the emitter can narrow the parameter once and extend the final answer once. A guard going directly to Wasm `select` already needs a flag and can skip the final extension. The choice depends only on the live graph. Minimizing conversions does not guarantee that a module fits the execution fuel limit.

Two Boolean conditionals can use this same width selection. The emitter lowers `if g { x } else { false }` to `g && x` and `if g { true } else { y }` to `g || y`. Each identity follows by checking both values of the guard. Only a Boolean literal disappears. The emitter checks the original live register count before this transformation. The policy checker still sees the original program, and each release keeps its own presence and payload.

When the literal is on the opposite arm and the guard is a single-use comparison, the emitter complements the comparison and exchanges the arms. For example, `if x < y { false } else { b }` becomes `x >= y && b`. This also handles ties and signed limits without shifting either operand. The emitter counts uses after merging equivalent comparisons. If another use needs the original result, including a presence tag, the comparison keeps its original meaning.

**Choosing between two words.** A chain of conditional expressions can return one of two local values many times. The [selector pass](../compiler/src/eval/wasm/selector.rs) recognizes a chain at a result or shared definition. Each step compares two available locals and either returns a local word or continues down the chain. The comparison must be unshared. The pass identifies the two alternatives by local index, so two inputs with the same runtime value still count as distinct locals.

Let $A$ and $B$ denote the two words, with $B$ at the end of the chain. Orient each comparison so that a hit $h$ returns its immediate leaf. Let $s$ mean that the remaining suffix chooses $A$. The empty suffix has $s=0$. Working from the inside out,

- A hit returning $A$ updates the flag to $h \lor s$.
- A hit returning $B$ updates the flag to $\neg h \land s$.

Induction on the suffix shows that one final `select` on this flag returns the original word. The proof also covers equal words, integer order codes and text IDs. A suffix that can only return $B$ needs no comparisons. For $n \ge 2$ choices, two leaf loads replace $n+1$ loads. At most $n-1$ flag operations and one `select` replace $n$ selects. Complementing a comparison costs the same as the original test. This strictly reduces fuel without adding locals, branches or guest instructions outside the allowlist. The input, register and slot limits still apply to the original graph.

For other conditionals, the emitter puts the two alternatives on the stack before the guard, as required by Wasm `select`. All expressions in this fragment are pure and total. Literal IDs are assigned before this traversal, so their order stays independent of emission order.

To see why the lowering should agree, proceed in register order. Inputs and constants have their assigned encodings. Each comparison uses the source type's equality or signed ordering. Boolean operations preserve the two valid encodings. A `select` chooses the encoded value of the same arm as Rust. Thus the claim for each register follows from its operands. Lookup of the final slots preserves their order. This is a design argument for the current fragment. The executable cross-check remains mandatory.

**Why compare labeled values?** Consider a secret Boolean and an observer with no prior knowledge.

```text
input secret: Bool;
reveal if secret { "A" } else { "B" } to r;
```

Each branch alone is constant. Taken together they distinguish two worlds, which requires one bit of capacity. Replacing `"B"` with `"A"` collapses the observation to a single possibility. A zero-bit observer can receive the second program's answer. The [type and effect calculus](type-effects.md) computes this conditional pointwise before taking its partition. A conditional omission can make even a constant payload informative. Both the proof and the execution interface must preserve these distinctions.

## 4. Confinement and limits

The [WebAssembly security model](https://webassembly.org/docs/security/) leaves host interfaces to the embedder. This backend accepts only modules generated in memory from Raspel. It exposes one function, with no imports, WASI, linear memory, tables, globals, start function or persistent guest instance. An instruction allowlist excludes loops, branches, calls and floating point. Wasmi validates the module and executes it with an empty linker, fresh store and [fuel metering](https://docs.rs/wasmi/latest/wasmi/struct.Config.html#method.consume_fuel).

| Per invocation | Limit |
| --- | ---: |
| Live inputs | 128 |
| Live registers including inputs | 4,096 |
| Scheduled slots | 64 |
| Encoded module | 128 KiB |
| Guest fuel | 100,000 units |

**Static fuel accounting.** The emitter generates a single straight-line block. Every allowed operator runs once, including both arms feeding a select. In a fresh Wasmi 2.0.6 engine with lazy translation, let $B$ be the byte length of the function body including its local declarations and closing `End`, $L$ the number of non-parameter locals and $N$ the number of operators before `End`. The default charge is

$$
F = 7B + \lceil L/8 \rceil + 1 + N.
$$

The terms cover translation, local initialization, block entry and execution. The emitter gets the first two costs from the same pinned `wasmi_core` library as the engine. The module header, function length prefix and parameter declarations are outside $B$. The closing `End` costs zero to execute. All other operators in the allowlist cost one unit each. No term depends on the private inputs.

Preflight checks $F$ after choosing between plain integers and order codes. It rejects a proposal above 100,000 before asking the solver for approval. The engine independently meters every real invocation. A successful preflight cannot guarantee worker availability, grant validity or agreement with Rust. A failure at commit leaves the approval unspent and publishes nothing. Changes to the instruction allowlist, engine version or configuration require rechecking the cost model. The boundary tests invoke fresh engines at the predicted cost and one unit below it.

The parser, inliner, solver, host evaluation, text interning, module validation and filesystem operations also consume resources outside that budget. The host still evaluates the full graph in process. Use synthetic inputs. The trusted operator can read the plaintext snapshot. See [capability assumptions](capabilities.md) for grant and recipient authority.

The guarantee concerns committed records. A party who observes rejection, process failure, timing or retries may have a larger trace. If private data chooses between two proposals and only one is admissible, a visible verdict can itself reveal the choice. A deployment must keep these signals private, establish that they are determined by the recipient's prior observations, or account for them explicitly.

The experimental [macOS process backend](process-isolation.md) runs the validator and evaluator in a fresh restricted process for each request. Choose `--backend wasm-process` to require that boundary. The parent retains grants, snapshot access, reference comparison and publication.

## Try it

From the repository root on a Unix host with Rust 1.89+ and Z3 on `PATH` or in `RASPEL_Z3`, run

```sh
cargo fetch --locked --manifest-path compiler/Cargo.toml
cargo build --release --offline --locked --manifest-path compiler/Cargo.toml
c=compiler/target/release/raspelc
a=examples/capabilities
d="$(mktemp -d)/checkout"
printf '100\n20\ntrue\n' | "$c" runtime init --backend wasm --require-capabilities "$a/checkout.rpl" "$d"
"$c" runtime prepare "$d" payment "$a/coverage.ras" --grant coverage
"$c" runtime commit "$d" payment --grant coverage
"$c" runtime read "$d" payment merchant
"$c" runtime status "$d"
```

Expect `"covered"`, `committed=1` and `backend=wasm`. The guest takes two integer arguments. Membership is irrelevant to this release. The shared `checkout` capability now has no capacity for an independent membership answer. The following command should exit with status 1.

```sh
"$c" runtime run "$d" extra "$a/loyalty.ras" --grant loyalty
```

To compare end-to-end CLI latency on the same synthetic workload, run `python3 benchmarks/runtime.py --backend rust` and `python3 benchmarks/runtime.py --backend wasm`. Each command measures 20 fresh operations per stage, including process startup and local storage. The benchmark does not isolate instruction execution.
