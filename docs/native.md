# Raspel · Native compilation and disclosure-aware optimization

**Design note 10** · [Optimizer](../compiler/src/native/plan.rs) · [LLVM emitter](../compiler/src/native/llvm.rs) · [C header](../compiler/include/raspel.h) · [Benchmarks](../benchmarks/native.py)

A policy says which distinctions an observer may learn. It can also suggest cheaper ways to compute a program's answers. An optimization must preserve the actual answers, including their order and their absence.

For [private arithmetic](private-arithmetic.md#machine-execution-and-overflow), the compiler checks the range of every eager intermediate before rewriting or generating code. Both the native executable and the LLVM object round division down.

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

The compiler considers up to 16 candidates per root from the recipient's allowed facts, known views and earlier computed roots, plus Boolean constants. It batches at most 64 typed equality queries with a 250 ms solver timeout per optional query, except that a single concrete joint query gets 1,000 ms. An inconclusive joint check consumes one query and falls back without a retry. The budget constrains search, so some profitable rewrites can be missed. No assumptions or intermediate graph definitions are rewritten. Each candidate is checked against the original graph. For ordinary equality checks the solver receives the same legal input domain plus the dependencies of every original value, replacement and presence guard in the batch. This includes candidates defined only in the policy. Unrelated expressions can be omitted because each assignment to the inputs uniquely determines their values.

When a recipient has more than 16 permitted or known expressions, the planner indexes all of them by exact typed value number. It looks up matches among the first 32 distinct subexpressions visited from each root and gives those matches first choice of the 16 places, in policy order. A direct comparison at the end of a long policy can therefore replace a more expensive routing expression. The index is specific to that recipient and supplies no proof of equality.

When the candidates exceed the query budget, the planner visits the first candidate of each root before the second candidates, and so on. A guarded candidate can use two queries. The planner gives priority to typed expressions already present among the first 32 distinct subexpressions visited by a depth-first walk from each root. It reuses the [value numbers](symbolic.md) from the width analysis to recognize those expressions. This order is a search heuristic. Every replacement still needs an equality proof.

For an oversubscribed search with unconditional slots and at least two candidate roots, the planner can try a joint replacement when all the targeted roots are conditional expressions. It first checks the cost of replacing the tuple. For original values $v_i$, candidates $u_i$ and domain $D$, it asks whether

$$
D \land \bigvee_i (v_i \ne u_i)
$$

is satisfiable. An unsatisfiable answer proves every proposed equality at once. The concrete joint proof can cover up to 256 distinct roots in one optional query. This bound limits the size of the disjunction separately from the limit of 64 solver queries. Beyond the first 64 candidate roots the tuple stops at the first non-conditional candidate. Every release still participates in the original policy check and in the final output. The sixteen-output bands program needs just one optional query to eliminate the pivot this way. A satisfiable or unknown answer authorizes none of the tuple. The planner then searches individually with at most 63 queries left. A failed speculation adds solver startup time and can leave a profitable candidate unchecked. Guarded releases keep their separate presence and masking obligations.

**One proof for repeated comparisons.** For [ordered choices](symbolic.md) the planner can prove a stronger statement. Each proposed replacement must match the flag selected by the order rule. For each pair independently, the compiler replaces distinct integer expressions with fresh variables in first-use order. The compiler orients order tests as `>` or `>=` before assigning variables. After assigning variables, the compiler sorts the two encoded operands of each Boolean `&&` or `||`. This lets a choice with reversed operands reuse the proof. Comparison strictness and the order of the conditional branches remain significant. The original expression and candidate share the same variable mapping. Equal operands stay equal, including across the two sides. The compiler uses this path only if every resulting pair has exactly the same formula. A mismatch in an unconditional tuple leaves it on the ordinary joint proof path.

For example, all levels in the bands program instantiate the identity

$$
\operatorname{ite}(x \ge y,\; (y \ge k) \lor (x \ge k),\; (y \ge k) \land (x \ge k)) = (x \ge k).
$$

The solver looks for a counterexample over arbitrary mathematical integers, without domain assumptions. If there is none, substituting the actual operand values proves every matched equality on every legal input. The compiler still checks the original disclosure policy and emits the original input guards. The proof costs one query under the same timeout and fallback rules.

After a universal proof succeeds at the 256-root search limit, the planner checks the remaining unconditional releases for further instances of that exact formula. Each additional candidate comes from an operand of its own original expression. The compiler reconstructs both sides and compares the entire normalized query with the one proved unsatisfiable. A match can only remove dependencies. A mismatch leaves that release untouched. The planner recomputes the final live graph across all slots. An ordinary proof over the deployment domain never extends beyond its submitted pairs.

**Independent release guards.** For 64 or more slots, the planner also looks for a tuple made entirely of masked Boolean choices. Each slot must have the form $(g_i, \operatorname{ite}(g_i, v_i, \mathrm{false}))$ with the same register for the presence tag and the mask. The guards may differ across slots. The planner picks each $u_i$ from that slot’s own choice and checks that the new live graph is strictly smaller and adds no dependencies. It then checks that every unmasked pair has the same normalized formula before issuing a single universal query.

The proof establishes $v_i = u_i$ for every input, even when $g_i$ is false. Consequently $g_i \land v_i = g_i \land u_i$ for each slot. The compiler preserves every presence tag and reapplies its mask to the replacement. A structural mismatch spends no queries. A counterexample or an unknown result spends one and leaves up to 63 for individual proofs. This path never constructs a disjunction over all guarded slots.

Repeated uses of the same typed expression for the same recipient, role (presence or payload) and guard share one candidate search. The planner groups uses by exact value numbers for the expression and guard before applying the query limit. Each equality proof for the first occurrence applies to all group members. This includes expressions recomputed in separate registers. A comparison and its negation remain distinct.

The cost test considers every group member together. Otherwise one remaining use can keep the old computation live. Issuing the auction decision 128 times takes three candidate queries, whether the source uses a shared binding or recomputes the expression each time. All 128 slots remain in order. If the cost test fails, the planner restores each slot’s previous registers and masking rule.

The planner accepts a proven substitution only if it strictly reduces the total number of reachable SSA registers without introducing another live input. It recomputes reachability across all slots and assumptions so it counts shared dependencies once. The metric is a heuristic. It excludes ABI validation, output packaging and back-end instruction selection. Fewer registers can produce identical native code.

The compiler reports `verify_us` for original admission, `plan_us` for slicing and optional proofs, and `codegen_us` for emission, tool invocation and installation. Compiler startup, parsing and linking the source graph contribute to elapsed build time outside those fields.

### Scheduling by first use

After planning, the LLVM emitter assigns a common value number to identical typed expressions within the live graph. This also applies with `--no-rewrite`. It recognizes a comparison written in either direction, such as `x >= k` and `k <= x`. All other operations keep their operand order. Value sharing uses no facts about the input domain. The reported live register counts describe the plan before this step. Sharing the computation leaves every output slot and its masking obligation intact.

The LLVM emitter assigns domain checks to stage zero and each output slot to its own later stage. A reverse pass over the register graph assigns each dependency the earliest stage of any consumer. Within a stage the original register order puts operands before users. The ordinary schedule computes shared expressions once. Independent results can be computed immediately before their stores, reducing the number of values that must remain live at once.

For a run of at least 48 consecutive slots with the same presence, payload and masking rule, the emitter constructs a single two-word LLVM vector after masking. It stores one copy at each slot’s original offset. Shorter runs use scalar stores. The threshold is a tuning choice based on measurements on ARM64. Both paths allow the same buffer alignment and write exactly two words per slot.

At 512 identical slots or more, the emitter uses a counted loop for the complete blocks of 16 slots. For a run starting at slot $s$ of length $n$, iteration $i$ writes slots $s+16i$ through $s+16i+15$. After $\lfloor n/16 \rfloor$ iterations, straight-line stores write the remaining $n \bmod 16$ pairs. All bounds and addresses come from the fixed output layout. Changing a secret input can change a pair’s contents but cannot change the number of iterations.

### Choosing between two words

Suppose `q = if test { a } else { b }`. The expression `if g { q } else { a }` selects $a$ exactly when $\neg g \lor \mathit{test}$ holds. It can use a single final choice between $a$ and $b$. The [LLVM emitter](../compiler/src/native/llvm/choices.rs) applies this identity to chains over the same two value numbers. It also handles the opposite arm order, identical leaves and integer payloads at both signed limits.

Write $s$ for the flag that selects the first word of the inner pair. Orient the outer condition so a hit $h$ returns its immediate leaf. A hit choosing the first word gives $h \lor s$. A hit choosing the second gives $\neg h \land s$. Induction over the scheduled definitions proves that the final flag selects the same word as the original expression. A third distinct value ends the chain. Only exact value numbers can identify the alternatives, so the choice of lowering is independent of runtime inputs.

The reverse scheduling pass counts consumers after value sharing. It reserves words for assumptions, output values, presence tags and threshold loop inputs. Only an intermediate with one use can be replaced by an LLVM `i1` flag. Other consumers keep the original word. The forward pass checks at most two children per choice and emits no new branches. This works with `--no-rewrite` because it needs no optional equality queries. Slot masks, admission and the output ABI are unchanged.

### Outlining wide tuples

When many decisions share input words, keeping every intermediate result live across the entire function can force the machine to spill registers to memory. The [outlining pass](../compiler/src/native/llvm/outline.rs) can trade a bounded amount of recomputation for shorter lifetimes. It emits a private function per slot and asks LLVM to keep those functions separate.

Let $D_i$ be the set of non-input definitions reachable from slot $i$ after exact value sharing. The pass considers 16 to 128 unguarded choices with distinct roots, at most 128 declared inputs and at least 48 distinct inputs used by the outputs. Each $D_i$ must contain 32 to 64 definitions. Let $T=\sum_i |D_i|$ and $U=|\bigcup_i D_i|$. Count a complementary pair such as $x > y$ and $y \ge x$ once in $C$ if the two definitions first occur in different slots. The pass requires

$$
16(T-U+C) \ge T \quad\text{and}\quad 2T \le 3U.
$$

The lower bound estimates whether LLVM could keep at least one in sixteen definitions live across slots. Below that point calls can cost more than they save. Comparison polarity affects this estimate only. Each original comparison still runs with its original operands and strictness. The upper bound limits duplicated work to 50% of the distinct output definitions. These thresholds tune code generation. Programs outside them retain the ordinary schedule.

After the original shape, Boolean and domain checks succeed, the caller snapshots the required input words before writing any output. At most 1,024 bytes are needed for this copy. Each function reads its own inputs from the snapshot, evaluates its dependencies in SSA order and writes its single pair at the original offset. Induction over that order gives the same value at every definition, even if a previous output overwrote the caller's input buffer. The functions have internal linkage and run in slot order. Guarded releases and threshold loops keep their existing lowering.

### Records of signed words

The [record emitter](../compiler/src/native/llvm/records.rs) checks the entire tuple for one of two patterns over 16 to 256 consecutive signed input fields. The first releases every field under the same Boolean input. The second compares every field with the same two signed input bounds.

For a validated flag $g\in\{0,1\}$, the two's complement word $-g$ contains either all zeroes or all ones. The pair $[g,x\mathbin{\&}(-g)]$ preserves the presence bit and returns zero exactly as required when the field is hidden. This applies both to an explicit zero-padded selection and to a payload that the planner must mask again. The bounds pattern evaluates the original outer lower-bound comparison and inner upper-bound comparison in their original priority order, even when the policy permits crossed bounds.

The emitter captures pairs of input words before any output store, uses two-lane LLVM operations and interleaves presence and payload in output order. An odd final field uses a single word load and a single pair store. No additional branch depends on the flag in this IR. This makes no constant-time guarantee about machine code. A different guard, field order or expression falls back to the other lowering paths.

### Specialization by prior knowledge

The opt-in `--specialize-known` mode for `llvm` and `object` can test a common presence flag once for 64 to 256 slots. It requires proof that every declared scope can already determine the flag before execution. The absent path clears the output. The visible path can stream contiguous fields after checking for buffer overlap. The ordinary path remains the default. [Proof, deployment assumptions and benchmark commands](known-guards.md).

### Consecutive thresholds

The scanner groups consecutive comparisons of one typed value with literal bounds. After orienting the literal to the right, the signed comparison operator must agree across the group. The scanner looks for at least two complete blocks in which each lane advances by the same nonzero amount from one block to the next. For instance, alternating steps of 6 and 4 move every lane forward by 160 per block.

For a candidate width $w$, write $a_k$ for the literal at relative slot $k$. The scanner computes $d = a_w-a_0$ with checked signed subtraction. It verifies $a_{k+w}-a_k=d$ for every corresponding pair in the run, rejecting a difference that overflows. By induction, lane $j$ at iteration $i$ compares the source with $a_j+id$ at relative slot $iw+j$. For an unconditional release the loop writes presence 1 and the original comparison result. LLVM accumulates the offset using unflagged additions modulo $2^{64}$. The verified mathematical identity ensures that every final sum represents the original signed literal.

**Guarded thresholds.** A run must have the same presence expression throughout, after exact value numbering. A change of guard or a switch between optional and unconditional slots ends the run. The compiler recognizes an existing mask only when its condition matches the slot tag and its absent arm is constant false. A direct comparison proved equal only on present worlds still requires masking. If the proof covers every legal world, the comparison is already false on absent worlds and applying the mask again preserves it. Both forms can share a loop with the original masked tests, even if the planner reached its query limit partway through the run. In every case, for a canonical Boolean guard $g$ and comparison $p$ the slot contains $(g, g \land p)$. An absent result always has a zero payload, even when the comparison is true.

The scheduler computes the source and guard before the loop. A Boolean input already arrives as a validated word. A lane selects that word when its comparison succeeds and zero otherwise. For a computed guard, the compiler converts the canonical value to one bit before entering the loop. Translated loops and 64-bit tables combine this bit with each comparison using Boolean AND.

**One mask per narrow table.** Every zero-extended 8, 16 or 32-bit cut $k$ satisfies $0 \le k \le 2^{32}-1$. For a computed guard $g$, choose a single comparison input $x' = \operatorname{ite}(g,x,a)$ before the loop. For $>$ and $\ge$, use $a=-1$. For $<$ and $\le$, use $a=2^{63}-1$. In either direction the signed predicate $p(a,k)$ is false for every cut in the table. Hence $p(x',k)=g\land p(x,k)$. Each lane still writes the original presence word and a zero-extended Boolean payload. Only this loop uses $x'$. Scalar tails and later releases retain $x$.

The range condition matters. With a full-width cut of $2^{63}-1$, the upper-bound test $a \le k$ would succeed even on an absent row. The compiler keeps the per-lane mask in that case. Neither mask strategy branches on the guard in the emitted LLVM loop. This makes no guarantee about machine-level timing.

**Choosing a block width.** For a group of at least 64 slots, the scanner first looks for a translation of the entire sequence. It tries width 32 first, then the remaining widths from 8 through 64 in ascending order. Every cut must match, including those in the partial last block. The compiler emits a translated loop if fewer than 32 scalar slots remain. Groups of at least 48 identical cuts stay available for packed stores.

For example, a 129-slot sequence with period 41 can contain a local 32-lane match covering only 64 slots. Testing the whole group first finds three complete blocks of 41 and six remaining comparisons. A longer tail can make a single translated loop expensive.

For a full translation with a period of 48 through 64 and at least 32 leftover slots, the compiler considers a literal table before splitting the group. This requires at least 128 slots and every cut, including the tail, in the range 0 through 65,535. For $n$ slots it chooses the width $w$ from 16 through 32 that minimizes $n \bmod w$, preferring the widest in a tie. For example, a 191-slot group with period 48 would leave 47 scalar comparisons. A table with ten blocks of 19 leaves just one. This choice trades literal storage for fewer instructions.

If neither strategy covers the group, the scanner looks for local translations of width 32.

Within the remaining spans, the scanner reserves groups of at least 48 consecutive equal cuts for packed stores. For each span of at least 64 slots left on either side it tries widths 8 through 31 in ascending order. The first width that fits the entire span wins. For instance, a pattern repeating every 17 slots can use 17 lanes. This second search checks even the partial last block. It makes at most 24 passes over each disjoint span. All loops emit only complete blocks. The ordinary emitter handles short tails, and other consumers such as later guards retain access to the original comparisons.

If no width fits, spans shorter than 128 slots use scalar stores. For longer spans the compiler stores the complete 32-slot blocks in a private, read-only LLVM array in output order. Short ties retain a separate entry for every slot, including across block boundaries. Each table uses the smallest of 8, 16, 32 or 64 bits that holds all its unsigned literals. A negative literal requires 64 bits. Narrow loads are zero-extended before the original signed comparison.

With either table strategy the index for lane $j$ on iteration $i$ is $wi+j$, where $w$ is the chosen table width. The last lane of the last complete block reads the final element of the array. Any remaining comparisons use scalar code. All iteration counts and addresses depend only on the program layout. A private LLVM symbol controls linkage only. Anyone with access to the object can read its literals.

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

By default four kernels run through six implementations each. Raspel uses the same programs with and without the optional solver pass. The [C and Rust baselines](../benchmarks/native) implement both the source decision and a hand-simplified equivalent. They implement the same shape, domain and slot checks. They do not perform Raspel's compile-time policy proof.

### Two-value choices

Run this kernel separately to measure how efficiently the compiler turns a chain of decisions into a single final selection.

```sh
python3 benchmarks/native.py --kernel choices --samples 24 --builds 3 --json "$d/choices.json"
```

Each call reads two Boolean words $a,b$ and 126 signed integers. Each of 64 slots examines a different window of 32 integers. Window $i$ starts at $5i$ modulo 126. At depth $j$ from 0 through 29, compare window element $j \bmod 2$ with element $2+j$. If the first is smaller, return $a$ at even depths or $b$ at odd depths. Otherwise continue, returning $a$ if all comparisons pass. The policy allows all inputs and budgets 64 bits for the 64 Boolean results.

The direct programs choose a word at each step. The selector programs compute one Boolean indicating whether $a$ wins and select a word once. The harness builds both forms in C and Rust. It also runs a `helpers` version in each language with the same selector expressions, a snapshot of the validated inputs and one non-inlined function per slot. Include these versions when comparing the fastest implementations.

Raspel runs the direct form with the optional solver pass enabled (`optimized`) and disabled (`plain`), plus the explicit `selector` with the pass disabled. LLVM choice factoring and outlining apply in both compiler modes. Comparing `plain` with `optimized` measures the optional pass only. To measure changes to LLVM lowering, use the same harness and inputs with both compiler revisions.

The driver walks each decision forward and checks every output, including with the input and output buffers aliased. Before timing, it also forces the first failure at every depth of every slot, checks signed extremes and ties, and verifies that malformed inputs leave the output untouched. This kernel defaults to eight passes over 8,192 rows per sample.

### Record workloads

```sh
python3 benchmarks/native.py --kernel clip --slots 65 --samples 24 --builds 3 --json "$d/clip.json"
python3 benchmarks/native.py --kernel redact --slots 64 --guard-percent 50 --samples 24 --builds 3 --json "$d/redact.json"
```

Both kernels take 1 to 256 fields and default to 64 fields and 32 passes per sample. Each call writes two words per field. The driver tests signed limits, invalid input, sentinel words, exact aliasing and partial overlap in both directions before timing. The C and Rust controls copy the input fields before writing results.

`clip` limits each signed reading to a common inclusive interval. The policy rejects crossed bounds. `redact` conditionally releases every signed field. Its policy budgets $64n+1$ bits for at most $2^{64n}$ visible tuples and one absent tuple. The driver checks every missing payload is zero. Compare the direct C and Rust versions with their explicit mask versions. Use `--guard-percent 0`, `50` and `100` to distinguish costs when the permission flag is always false, mixed or always true. These are synthetic evaluator measurements with a trusted caller.

### Thresholds and repeated releases

The [bands program](../examples/native/bands.ras) computes sixteen distinct thresholds with a shared routing decision. It writes 32 output words per call. The [symbolic checker](symbolic.md) certifies a five-bit bound because the allowed thresholds produce at most seventeen joint answers. The driver tests each output against the direct mathematical comparison and includes signed extremes and a rejected domain input. This workload also exposes the effect of the optional 64-query search limit. Inspect the recorded rewrite counts before interpreting timing results.

By default the `fanout` workload repeats the clearance decision 128 times under the same policy. Each implementation writes 256 words (2 KiB) per call. The driver checks every presence and payload word before timing. Run `python3 benchmarks/native.py --kernel fanout` to isolate output throughput. The reported nanoseconds cover the entire 128-slot call.

To vary the number of outputs, use `--slots` with a single kernel. The `bands` driver accepts 1 through 1,024 different thresholds. For $n$ unconditional thresholds its policy covers $n+1$ possible patterns. The `fanout` driver accepts 1 through 8,192 copies of the same answer. The driver checks every slot for all six implementations.

For `--kernel bands`, `--stride d` sets the base spacing. With `--period p`, the threshold at zero-based index $i$ is $(i+1)d + (i \bmod p)$. Both parameters default to one. For example, stride 5 and period 2 produce 5, 11, 15, 21 and 25. The gaps alternate between 6 and 4. A period of 3 produces 5, 11, 17, 20 and 26. Use `--descending` to reverse the complete sequence.

The driver requires $1 \le p \le \min(n,d)$, which makes the sequence strictly increasing, and checks that the largest cut fits a signed 64-bit integer. For wider spacing the driver exercises every threshold and its predecessor. It counts passed cuts independently by dividing the reading by the stride and testing the remainder against the offset of the current cut. The JSON records the slot count, stride, period, direction and passes per sample.

With `--guarded`, the program directly compares the reading with each cut and releases every result only when `reading >= pivot`. The policy permits the reading and pivot and budgets for at most $n+2$ patterns, including absence. The driver checks both words of every slot, including the zero payload when a true comparison is hidden. It also tests each cut and its predecessor with the guard enabled. This mode uses direct baselines.

Use `--guarded-routed` instead of `--guarded` to exercise the ordered choice proof with the same output contract. The observer already knows the Boolean `reading >= pivot` and has permission to see the reading. Within each baseline cell the entire tuple is absent or has at most $n+1$ possible present patterns. The budget is $\lceil\log_2(n+1)\rceil$ bits. This policy differs from the one used by `--guarded`.

Under `--guarded-routed`, `raspel/optimized` and `raspel/plain` compile the same routed program with and without optional rewrites. The harness checks that at 64 or more slots the optimized build uses one optional query and replaces all $n$ choices. It also builds `raspel/direct` under the identical policy, with one direct comparison per slot. The Rust and C baselines each include the routed expression and its simplified equivalent. The JSON records `guarded` for the presence condition and `guarded_routed` for this particular workload.

**Controlling guard frequency.** With either guarded mode, `--guard-percent N` sets how often the guard is true in the timed input. Choose an integer from 0 through 100. The driver rounds $8192N/100$ to the nearest row and shuffles the labels deterministically with seed 1138. It sets the pivot equal to the reading for present rows and one greater for absent rows. Since no pivot exceeds the signed maximum, every controlled run reduces readings at that maximum by one, including at 100%. This keeps the readings identical across percentage settings.

Before applying the requested mix, every implementation must pass the original domain, buffer, signed boundary and per-threshold checks. The driver then checks every output on the new rows before starting the clock. Omitting the option preserves the original input distribution. The JSON records the requested `guard_percent` in the environment and the observed `present_rows` per pass for each guarded implementation. Compare the same distribution across languages. A kernel that handles all absent rows with a separate branch can have different costs as guard frequency changes.

Use `--tables` with `--kernel bands` to include four more baselines for unconditional or guarded routed releases, or two for direct guarded releases. Each applicable C and Rust kernel then runs both with its original threshold formula and with precomputed arrays. This matters for periods such as 17, where evaluating a remainder in the hot loop can dominate the comparison. A compiler can also optimize a formula or a table away. Measure both versions and include the faster one when comparing languages.

Each array stores the thresholds in output order using the narrowest unsigned 8, 16, 32 or 64-bit element type that fits the largest value. The harness generates these arrays alongside the Raspel source before starting the compiler timers. The compiler still reads and emits the constants during the timed build. The JSON identifies the additional variants as `table-direct` and `table-routed` and records `table_bits` on each build. The same independent driver checks every variant before timing.

Use `--translated` to add `rust/translated`, `c/translated` and `c/hinted`. Each C and Rust loop computes a block of comparisons by shifting the first block's thresholds. If the period divides 32, the block width is 32. Otherwise it is the smallest multiple of the period at least eight. The width is capped at the slot count and recorded as `block_width`. These baselines know the period up front. The Raspel compiler infers translations from the verified program and can choose a different strategy.

The two C variants use the same source. For `c/hinted`, Clang receives instructions to keep the outer loop intact, disable vectorization and interleaving there, and fully unroll the inner block. This approximates the loop structure Raspel emits explicitly. Compilers may ignore hints. Include both C results when reporting the effect of loop selection.

For a full block starting at offset $b$, the cut in lane $k$ is the first block's cut in lane $k$ plus $bd$ in ascending order and minus $bd$ in descending order. Each nonzero $b$ is divisible by the period, so the periodic offsets match. Each kernel evaluates the remaining tail with the original formula.

Combining `--tables` and `--translated` adds three more direct controls, `rust/table-blocked`, `c/table-blocked` and `c/table-hinted`. The last uses the same Clang hints as `c/hinted`. These kernels read each cut in output order from the precomputed array, including any tail. For example, with 191 descending cuts and period 48, ten blocks of 19 read entries 0 through 189. The final comparison reads entry 190. Shifting the first 19 cuts would give the wrong thresholds because the offsets repeat every 48 entries.

The blocked table controls use the same minimum-tail rule as the compiler's long-period table path, even on workloads where Raspel chooses a different lowering. Below 16 slots a single block covers the whole array. Each build records both `block_width` and `table_bits`. Compare against the fastest checked variant for each language.

```sh
python3 benchmarks/native.py --kernel bands --slots 64 --json "$d/bands64.json"
python3 benchmarks/native.py --kernel bands --slots 256 --stride 5 --descending --passes 96 --json "$d/descending.json"
python3 benchmarks/native.py --kernel bands --slots 1024 --stride 5 --period 2 --passes 24 --json "$d/alternating.json"
python3 benchmarks/native.py --kernel bands --slots 1024 --stride 20 --period 17 --tables --passes 24 --json "$d/tables.json"
python3 benchmarks/native.py --kernel bands --slots 1024 --stride 41 --period 17 --guarded --tables --translated --passes 24 --json "$d/guarded.json"
python3 benchmarks/native.py --kernel bands --slots 119 --stride 41 --period 17 --guarded-routed --tables --translated --passes 24 --json "$d/routed.json"
python3 benchmarks/native.py --kernel bands --slots 191 --stride 48 --period 48 --descending --guarded-routed --tables --translated --passes 16 --json "$d/blocked.json"
python3 benchmarks/native.py --kernel bands --slots 191 --stride 48 --period 48 --descending --guarded-routed --guard-percent 50 --tables --translated --passes 16 --json "$d/half.json"
python3 benchmarks/native.py --kernel fanout --slots 4096 --passes 8 --json "$d/fanout4096.json"
```

### Reading the results

Each target is built at optimization level 3. A common separately compiled C driver calls the same exported function without LTO. The driver validates every generated row before timing. For the four default kernels one sample measures 512 passes over 8,192 rows, or 4,194,304 calls. The reported rate is the batch duration divided by that count. It is a hot-loop throughput measurement. It excludes process startup, the solver, durable state, sandboxing and I/O. Build measurements include compiler startup and object generation, with linking the driver excluded. The harness shuffles the order with a fixed seed, discards one warm-up per variant, and reports the median and nearest-rank p95.

Compare the optional pass first against `--no-rewrite` on the same toolchain. Compare against direct C and Rust to estimate how close the result is to hand-simplified code. These small fixed-width decisions do not establish general language performance. A broader suite needs larger graphs, memory-bound workloads, multiple architectures and application-level measurements.
