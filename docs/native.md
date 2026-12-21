# Raspel · Native compilation and disclosure-aware optimization

**Design note 10** · [Optimizer](../compiler/src/native/plan.rs) · [LLVM emitter](../compiler/src/native/llvm.rs) · [C header](../compiler/include/raspel.h) · [Benchmarks](../benchmarks/native.py)

A policy says which distinctions an observer may learn. It can also suggest cheaper ways to compute a program's answers. An optimization must preserve the actual answers, including their order and their absence.

## 1. From a policy to a native function

The [auction program](../examples/native/clearance.ras) routes a bid through a private threshold.

```text
input bid: Int;
input reserve: Int;
input pivot: Int;

let clears = if bid >= pivot {
    pivot >= reserve || bid >= reserve
} else {
    pivot >= reserve && bid >= reserve
};
reveal clears to auction;
```

The [policy](../examples/native/clearance.rpl) permits the predicate `bid >= reserve`. Can we use it directly? In the upper branch, if the pivot reaches the reserve, the bid does as well. In the lower branch, if the bid reaches the reserve, the pivot must too. Both branches therefore agree with the cheaper predicate.

The compiler first checks the original program's disclosure contract. It then proves the proposed replacement on legal inputs, slices the graph backward from the new output roots and the original assumptions, and emits a scalar [LLVM module](https://llvm.org/docs/LangRef.html). Clang compiles that module to a native object for the host target. The optimized object keeps three input positions but its IR loads only the bid and reserve. The lowered policy still rejects negative bids and reserves.

Run from the repository root with Rust 1.89+, Z3, and Clang supporting [opaque pointers](https://llvm.org/docs/OpaquePointers.html). Use `RASPEL_Z3` to specify a solver path if needed.

```sh
cargo fetch --locked --manifest-path compiler/Cargo.toml
cargo build --release --locked --offline --manifest-path compiler/Cargo.toml
c=compiler/target/release/raspelc
d=$(mktemp -d)
p=examples/native/clearance
"$c" llvm "$p.rpl" "$p.ras" -o "$d/auction.ll"
"$c" object "$p.rpl" "$p.ras" -o "$d/auction.o"
"$c" object --no-rewrite "$p.rpl" "$p.ras" -o "$d/plain.o"
clang -std=c11 -O3 -I compiler/include benchmarks/native/driver.c "$d/auction.o" -o "$d/check"
"$d/check"
```

The driver checks the ABI and 8,192 synthetic inputs before printing mean nanoseconds per call for one timed batch. `build` continues to emit standalone executables through optimized Rust source and supports Text. All three commands share the proof and planning passes. `--no-rewrite` disables optional equality searches while retaining admission, ordinary graph slicing and machine optimization.

## 2. What is a legal rewrite?

Let $D$ denote the original policy assumptions and machine input types. For an observer $q$ with prior knowledge $B_q$, authorized facts $A_q$ and original trace $T_q$, the [symbolic authority check](symbolic.md) requires

$$
\forall x,y\in D.\quad
(B_q,A_q)(x)=(B_q,A_q)(y) \Rightarrow T_q(x)=T_q(y).
$$

This means the trace factors through the authorized view. It does not say which function computes the trace. For example, `x` and `!x` induce the same Boolean partition but give opposite answers. Substituting one for the other changes the program. Raspel uses the view as a source of candidates and checks the concrete values separately.

A potential release has a presence predicate $g_i$ and a typed payload $v_i$. An unconditional release has $g_i=1$. For candidate roots $g_i',v_i'$, ask the solver whether either violation has a legal witness.

$$
\begin{aligned}
& D(x) \land g_i(x) \ne g_i'(x) \\
& D(x) \land g_i(x) \land v_i(x) \ne v_i'(x).
\end{aligned}
$$

An unsatisfiable query establishes the corresponding equality. A payload proved equal only when visible must be masked again before writing to the caller. The stronger unconditional equality to the original masked register permits direct storage. Only an unsatisfiable query authorizes a replacement. Satisfiable or inconclusive optional queries cannot supply that proof. Errors from the solver stop compilation.

**Trace preservation.** Assumptions and input validation are unchanged. For each legal input the first equality preserves presence. On an enabled slot the second equality preserves the payload. On a disabled slot the original masked value and the emitted value both have the typed zero encoding. Slot order, recipients and request positions stay fixed. Consequently every observer prefix and each declared coalition's projected transcript agree pointwise. The original authority, width, preservation and adaptive-decision checks transfer to these traces. This argument assumes correct translation of the typed operations, solver and toolchain. It is not a formal verification of generated machine code or timing behavior.

## 3. When can we remove a mask?

The [temperature program](../examples/native/temperature.ras) reveals whether a reading is active, then the controller requests a hot flag only when active. In the example, $g=(x\ge l)$ and the replacement payload is $v'=(x>u)$. The policy requires $l\le u$.

$$
x<l\le u \Rightarrow x\le u \Rightarrow v'=0.
$$

The compiler can write $v'$ directly because it already has the correct padding on absent worlds. Remove the assumption and take $x=0,l=1,u=-1$. The slot is absent but $v'=1$. The generated code must then select zero when absent. The [native integration tests](../tests/test_symbolic.py) compile and execute both policies and inspect the different masks.

## 4. Search and cost

The compiler considers up to 16 candidates per root from the recipient's allowed facts, known views and earlier computed roots, plus Boolean constants. It batches at most 64 typed equality queries with a 250 ms solver timeout per optional query. The budget constrains search, so some profitable rewrites can be missed. No assumptions or intermediate graph definitions are rewritten. Each candidate is checked against the original graph. For ordinary equality checks the solver receives the same legal input domain plus the dependencies of every original value, replacement and presence guard in the batch. This includes candidates defined only in the policy. Unrelated expressions can be omitted because each assignment to the inputs uniquely determines their values.

When a recipient has more than 16 permitted or known expressions, the planner indexes all of them by exact typed value number. It looks up matches among the first 32 distinct subexpressions visited from each root and gives those matches first choice of the 16 places, in policy order. A direct comparison at the end of a long policy can therefore replace a more expensive routing expression. The index is specific to that recipient and supplies no proof of equality.

When the candidates exceed the query budget, the planner visits the first candidate of each root before the second candidates, and so on. A guarded candidate can use two queries. The planner gives priority to typed expressions already present among the first 32 distinct subexpressions visited by a depth-first walk from each root. It reuses the [value numbers](symbolic.md) from the width analysis to recognize those expressions. This order is a search heuristic. Every replacement still needs an equality proof.

For an oversubscribed search with unconditional slots and at least two candidate roots, the planner can try a joint replacement when all the targeted roots are conditional expressions. It first checks the cost of replacing the tuple. For original values $v_i$, candidates $u_i$ and domain $D$, it asks whether

$$
D \land \bigvee_i (v_i \ne u_i)
$$

is satisfiable. An unsatisfiable answer proves every proposed equality at once. The concrete joint proof can cover up to 256 distinct roots in one optional query. This bound limits the size of the disjunction separately from the limit of 64 solver queries. Beyond the first 64 candidate roots the tuple stops at the first non-conditional candidate. Every release still participates in the original policy check and in the final output. The sixteen-output bands program needs just one optional query to eliminate the pivot this way. A satisfiable or unknown answer authorizes none of the tuple. The planner then searches individually with at most 63 queries left. A failed speculation adds solver startup time and can leave a profitable candidate unchecked. Guarded releases keep their separate presence and masking obligations.

**One proof for repeated comparisons.** For [ordered choices](symbolic.md) the planner can prove a stronger statement. Each proposed replacement must match the flag selected by the order rule. For each pair independently, the compiler replaces distinct integer expressions with fresh variables in first-use order. The compiler orients order tests as `>` or `>=` before assigning variables. The original expression and candidate share the same variable mapping. Equal operands stay equal, including across the two sides. The compiler uses this path only if every resulting pair has exactly the same formula. A guarded candidate or a mismatch leaves the full tuple on the ordinary path.

For example, all levels in the bands program instantiate the identity

$$
\operatorname{ite}(x \ge y,\; (y \ge k) \lor (x \ge k),\; (y \ge k) \land (x \ge k)) = (x \ge k).
$$

The solver looks for a counterexample over arbitrary mathematical integers, without domain assumptions. If there is none, substituting the actual operand values proves every matched equality on every legal input. The compiler still checks the original disclosure policy and emits the original input guards. The proof costs one query under the same timeout and fallback rules.

After a universal proof succeeds at the 256-root search limit, the planner checks the remaining unconditional releases for further instances of that exact formula. Each additional candidate comes from an operand of its own original expression. The compiler reconstructs both sides and compares the entire normalized query with the one proved unsatisfiable. A match can only remove dependencies. A mismatch leaves that release untouched. The planner recomputes the final live graph across all slots. An ordinary proof over the deployment domain never extends beyond its submitted pairs.

Repeated uses of the same typed expression for the same recipient, role (presence or payload) and guard share one candidate search. The planner groups uses by exact value numbers for the expression and guard before applying the query limit. Each equality proof for the first occurrence applies to all group members. This includes expressions recomputed in separate registers. A comparison and its negation remain distinct.

The cost test considers every group member together. Otherwise one remaining use can keep the old computation live. Issuing the auction decision 128 times takes three candidate queries, whether the source uses a shared binding or recomputes the expression each time. All 128 slots remain in order. If the cost test fails, the planner restores each slot’s previous registers and masking rule.

The planner accepts a proven substitution only if it strictly reduces the total number of reachable SSA registers without introducing another live input. It recomputes reachability across all slots and assumptions so it counts shared dependencies once. The metric is a heuristic. It excludes ABI validation, output packaging and back-end instruction selection. Fewer registers can produce identical native code.

The compiler reports `verify_us` for original admission, `plan_us` for slicing and optional proofs, and `codegen_us` for emission, tool invocation and installation. Compiler startup, parsing and linking the source graph contribute to elapsed build time outside those fields.

### Scheduling by first use

After planning, the LLVM emitter assigns a common value number to identical typed expressions within the live graph. This also applies with `--no-rewrite`. It recognizes a comparison written in either direction, such as `x >= k` and `k <= x`. All other operations keep their operand order. Value sharing uses no facts about the input domain. The reported live register counts describe the plan before this step. Sharing the computation leaves every output slot and its masking obligation intact.

The LLVM emitter assigns domain checks to stage zero and each output slot to its own later stage. A reverse pass over the register graph assigns each dependency the earliest stage of any consumer. Within a stage the original register order puts operands before users. Shared expressions are computed once. Independent results can be computed immediately before their stores, reducing the number of values that must remain live at once.

For a run of at least 48 consecutive slots with the same presence, payload and masking rule, the emitter constructs a single two-word LLVM vector after masking. It stores one copy at each slot’s original offset. Shorter runs use scalar stores. The threshold is a tuning choice based on measurements on ARM64. Both paths allow the same buffer alignment and write exactly two words per slot.

At 512 identical slots or more, the emitter uses a counted loop for the complete blocks of 16 slots. For a run starting at slot $s$ of length $n$, iteration $i$ writes slots $s+16i$ through $s+16i+15$. After $\lfloor n/16 \rfloor$ iterations, straight-line stores write the remaining $n \bmod 16$ pairs. All bounds and addresses come from the fixed output layout. Changing a secret input can change a pair’s contents but cannot change the number of iterations.

### Consecutive thresholds

A run of 64 or more unconditional comparisons can use a separate loop. After orienting the literal to the right, each comparison must use the same typed value and signed ordering operator. For instance, `x > 3`, `4 < x` and `x > 5` can belong to the same run. Successive literals must differ by the same nonzero signed step. For example, thresholds of 100, 95 and 90 give a step of $-5$. The scan uses checked arithmetic at both signed limits. A turn can begin a new run at a slot that the preceding loop did not consume. A different guard, source, operator or step ends the run.

Let $s$ be the first slot, $a$ its literal and $d$ the step. For each complete block of 32, iteration $i$ and position $0 \le j < 32$ write the presence word 1 and the result of comparing the source with $a+d(32i+j)$ at slot $s+32i+j$. These are precisely the original literals and positions. For a non-unit step the emitter computes the offset $32id$ once per block and adds it to each lane’s initial literal. The LLVM arithmetic uses the low 64 bits without overflow flags. Each final sum represents the exact signed literal checked during detection. This loop changes no thresholds and fills no gaps between them. The loop count depends only on the program. The ordinary emitter handles any remaining slots. Other consumers of a comparison, such as a later guard, still receive its original value.

Only the final, checked expressions participate. For example, the 64-output variant of `bands` first needs a proof that removes its routing expressions. An already direct sequence qualifies even with `--no-rewrite`. The block size and LLVM loop hints are tuning choices based on ARM64 measurements.

All required input loads and every domain check precede the first output write. This preserves the original input values even if the caller reuses the same buffer for inputs and outputs. The later stages contain only total scalar operations on validated inputs. Nothing in this scheduling rule authorizes external delivery.

## 5. Scalar ABI and trust boundary

The [header](../compiler/include/raspel.h) declares one C-callable function per object.

```c
int32_t raspel_eval(const int64_t *inputs, uint64_t input_count,
                    int64_t *outputs, uint64_t output_words);
```

- Inputs follow policy declaration order. Supply signed 64-bit integers and canonical Boolean words, 0 or 1. Even unused Booleans are checked. Null input is allowed only with zero declared inputs.
- Supply exactly two output words per scheduled release, in source order. The encoding is `[1, value]` for delivery and `[0, 0]` for absence. The caller must supply valid buffers. The function cannot detect an invalid non-null pointer or an allocation shorter than claimed.
- Status 0 means success. Status 2 rejects invalid shapes, Boolean encodings or policy assumptions before writing any output. A caller must check the status before using the buffer.
- The direct backend accepts Bool and Int programs and policies. Use `build` for Text. Grant-bearing policies, including `emit`, require the [runtime](runtime.md) and cannot be compiled into an unchecked delivery path.
- The trusted caller can see every slot. This function provides no persistent accounting, recipient separation, sandbox or external effects. Incorporating it into a live runtime would require binding the artifact to the checked program and policy, validating its result and retaining host-side authorization and publication.

## 6. Measure execution and compilation separately

```sh
python3 benchmarks/native.py --samples 30 --builds 5 --json "$d/native.json"
```

Four kernels run through six implementations each. Raspel uses the same programs with and without the optional solver pass. The [C and Rust baselines](../benchmarks/native) implement both the source decision and a hand-simplified equivalent. They implement the same shape, domain and slot checks. They do not perform Raspel's compile-time policy proof.

The [bands program](../examples/native/bands.ras) computes sixteen distinct thresholds with a shared routing decision. It writes 32 output words per call. The [symbolic checker](symbolic.md) certifies a five-bit bound because the allowed thresholds produce at most seventeen joint answers. The driver tests each output against the direct mathematical comparison and includes signed extremes and a rejected domain input. This workload also exposes the effect of the optional 64-query search limit. Inspect the recorded rewrite counts before interpreting timing results.

By default the `fanout` workload repeats the clearance decision 128 times under the same policy. Each implementation writes 256 words (2 KiB) per call. The driver checks every presence and payload word before timing. Run `python3 benchmarks/native.py --kernel fanout` to isolate output throughput. The reported nanoseconds cover the entire 128-slot call.

To vary the number of outputs, use `--slots` with a single kernel. The `bands` driver accepts 1 through 1,024 different thresholds. For $n$ thresholds its policy covers $n+1$ possible patterns. The `fanout` driver accepts 1 through 8,192 copies of the same answer. The driver checks every slot for all six implementations. With `--kernel bands`, `--stride d` sets thresholds at $d,2d,\ldots,nd$ and `--descending` reverses their order. The spacing defaults to one and must be positive, with $nd$ within signed 64-bit range. For wider spacing the driver tests each threshold and its predecessor, including the gaps. It checks the count of passed thresholds by integer division, independently of the generated comparisons. The JSON records the slot count, spacing, direction and passes per sample.

```sh
python3 benchmarks/native.py --kernel bands --slots 64 --json "$d/bands64.json"
python3 benchmarks/native.py --kernel bands --slots 256 --stride 5 --descending --passes 96 --json "$d/descending.json"
python3 benchmarks/native.py --kernel fanout --slots 4096 --passes 8 --json "$d/fanout4096.json"
```

Each target is built at optimization level 3. A common separately compiled C driver calls the same exported function without LTO. The driver validates every generated row before timing. By default one sample measures 512 passes over 8,192 rows, or 4,194,304 calls. The reported rate is the batch duration divided by that count. It is a hot-loop throughput measurement. It excludes process startup, the solver, durable state, sandboxing and I/O. Build measurements include compiler startup and object generation, with linking the driver excluded. The harness shuffles the order with a fixed seed, discards one warm-up per variant, and reports the median and nearest-rank p95.

Compare the optional pass first against `--no-rewrite` on the same toolchain. Compare against direct C and Rust to estimate how close the result is to hand-simplified code. These small fixed-width decisions do not establish general language performance. A broader suite needs larger graphs, memory-bound workloads, multiple architectures and application-level measurements.
