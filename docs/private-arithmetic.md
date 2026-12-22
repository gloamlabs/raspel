# What two totals reveal

A payroll report shows base pay, overtime and a bonus as a single total. A second report leaves out the bonus. Subtracting the reports gives the exact bonus. The first report can be safe to publish even when adding the second would break a promise to the employee.

[Run the example](../examples/payroll) from the repository root. The compiler needs no solver for these steps.

```sh
cargo build --manifest-path compiler/Cargo.toml --locked
c=compiler/target/debug/raspelc
p=examples/payroll
ledger=$(mktemp -d)/session
"$c" prove --math-int "$p/ledger.rpl" "$p/subtotal.ras"
"$c" session init --math-int "$p/ledger.rpl" "$ledger"
"$c" session step "$ledger" "$p/total.ras"
"$c" session step "$ledger" "$p/subtotal.ras"
```

The independent proof succeeds. In the session the last command prints `DENY finance` and exits with status 1. The saved history still contains the first report. Repeating the first report adds no new distinction. These commands inspect programs without receiving any actual amounts.

## One permission for each report, one floor for their joint effect

```raspel
input base: Int;
input overtime: Int;
input bonus: Int;
observer finance budget unlimited;
allow finance base + overtime + bonus;
allow finance base + overtime;
retain finance 2 values of bonus;
```

An exact total over unrestricted integers has infinitely many possible answers. `budget unlimited` waives only the transcript cardinality cap. Every release must still follow from declared permissions and prior knowledge. The minimum checks what a recipient learns from the **actual releases** and prior knowledge. An unused permission contributes no observation. Coalitions inherit members' prior knowledge and combine their traces.

In mathematical mode the parser accepts signed 64-bit literals and evaluates expressions over unbounded integers. Multiplication requires a literal factor on either side. Division requires a positive literal divisor and rounds down, so `-3 / 2` equals `-2`. Multiplication and division bind more tightly than addition and subtraction. All four bind more tightly than comparisons. Binary `min` and `max` expand to conditional choices. The parser checks functions when defined, so a parameter cannot stand in for a required literal.

Use `prove --math-int`, `session init --math-int` or `Integers::Mathematical` for analysis over unbounded integers. For signed 64-bit execution use ordinary `prove`, `build`, `llvm`, `object`, fixed-input sessions, the fixed-input runtime or `Integers::Machine`. Both modes require explicit authorization for every observation. Temporal transitions, the finite simulator, browser bounded sessions and public chain predicates retain their existing expression subsets.

## Machine execution and overflow

A program that returns a value on most balances and traps on one balance reveals a fact through the trap. Raspel checks whether the program is total on its declared domain **before** evaluating the proposed release. The proof uses the policy and source alone. It receives no actual balances.

The signed machine interval is $I=[-2^{63},2^{63}-1]$. Write $D(x)$ for the trusted policy assumptions, $v_i(x)$ for the exact integer result of arithmetic register $i$, and $A$ for all arithmetic registers needed to evaluate $D$. The default machine checker asks Z3 whether either kind of counterexample exists. The [local machine checker](local-machine.md) proves the same range obligations by covering the input domain with intervals. Use `prove --no-solver` or the browser SDK to select it explicitly.

$$
\begin{aligned}
&\exists x\in I^n,\;\exists i\in A:\quad v_i(x)\notin I \\
&\exists x\in I^n,\;D(x)\land\exists i\notin A:\quad v_i(x)\notin I
\end{aligned}
$$

Here $i$ ranges only over arithmetic registers. Boolean and text inputs retain their normal domains. The first check means that validation itself must be safe on every signed input. An assumption like `x + 1 < 8` fails even if another assumption bounds `x`. Write a direct bound such as `x < 7` instead. The second check covers the rest of the linked graph, including permissions, unused bindings, both arms of a conditional and payloads of disabled releases. This matches eager evaluation and deliberately rejects some programs a lazy evaluator could execute.

The [range checker](../compiler/src/symbolic/machine.rs) encodes the calculations as mathematical integers. A satisfiable query denies the program. A timeout, unavailable solver or invalid reply stops admission. Only after establishing the bounds can the usual checks for a nonempty domain, authority, transcript budget, preservation and minimum support authorize the release. Equality to a previous answer cannot discharge the range obligation.

For example, `(x + 1) - 1` always equals `x` over the integers. A signed implementation could overflow at the first addition. The machine checker rejects it for unrestricted signed inputs, even when the actual input is zero or the observer already knows `x`. Adding `assume x < 9223372036854775807;` makes both intermediates safe.

### Agreement between backends

Proceed in register order. Inputs are validated signed words. Constants fit by construction. If the operand words denote their mathematical values, the range proof makes the low 64 bits of each sum, difference and product their exact signed result. Division has a positive literal divisor. Neither a zero divisor nor the signed minimum divided by minus one can arise.

For a dividend $a$ and divisor $b>0$, let $q$ and $r$ be the signed quotient and remainder with truncation toward zero. Raspel computes $q-[r<0]$. The adjustment can only take place when $b>1$, so it cannot underflow. Thus `-7 / 3` yields `-3` on every path.

| Execution path | Enforcement |
| --- | --- |
| Rust runtime and generated executable | Checked signed operations and Euclidean division. Evaluation finishes before publication. |
| LLVM object | Plain integer instructions, signed quotient and remainder correction. The ABI rejects invalid inputs before writing any output words. |
| Wasm and the isolated macOS worker | Exact signed words, no order compression for arithmetic. The host compares every result and presence bit against checked Rust before committing mail. |

This argument covers arithmetic in the admitted source graph. It assumes a correct compiler, solver, backend and trusted host. It does not claim constant-time execution, protect against a malicious host or certify arbitrary third-party Wasm. A standalone executable checks one program and prints every recipient's output to its caller. Use a trusted runtime for persistent disclosure control.

### Try a fee change

The [fee example](../examples/fees) models a purchase of 5,000 cents. The shop can ask whether the balance covers the purchase after a 100-cent fee or a 101-cent fee. Either answer alone leaves at least two possible balances. Together a yes and a no identify exactly 5,100 cents. The runtime refuses the second program for every legal balance, regardless of the first answer.

```sh
cargo build --locked --manifest-path compiler/Cargo.toml
c=compiler/target/debug/raspelc
p=examples/fees
wallet=$(mktemp -d)/wallet
printf '5100\n' | "$c" runtime init --backend wasm "$p/fees.rpl" "$wallet"
"$c" runtime run "$wallet" first "$p/first.ras"
"$c" runtime read "$wallet" first shop
"$c" runtime run "$wallet" second "$p/second.ras"
```

The read prints `true`. The final command exits with status 1 and leaves the first commitment intact. The local runtime stores plaintext, so use synthetic values.

## Deciding affine disclosure

For inputs $x$ in $\mathbb Z^n$, an affine expression has the form $a x + c$. Two executions agree on it exactly when $a(x-x')=0$. The offset drops out. Let $K$, $P$ and $T$ collect coefficient rows for known facts, permissions and transcripts.

| Question | Exact check over unrestricted integers |
| --- | --- |
| Authority | Every row of $T$ belongs to the rational row span of $[K;P]$. |
| Any finite bit budget | Every row of $T$ belongs to the span of $K$. Otherwise a single baseline admits infinitely many transcripts. |
| At least $k>1$ values of target $t$ | The target row lies outside the span of $[K;T]$. |
| Does a new trace refine history? | At least one new row lies outside the span of the known facts and previous releases. |

**Why rational elimination suffices.** If a row lies in the span, it is a linear combination of the observed rows and is fixed wherever they are fixed. Otherwise the null space contains a rational direction $d$ along which the target varies. Clear denominators to get an integer direction. For every input $x$, all $x+jd$ with integer $j$ are legal and agree on the observations. They yield infinitely many distinct target values. Adding assumptions can invalidate that last step.

The implementation uses checked fraction-free elimination. Only rows in the elimination basis are rescaled. Program coefficients keep their original scale. The fast path allows up to 512 inputs, 1,048,576 dense storage units and a separate elimination work limit. Overflow or an unsupported graph returns control to the general proof engine. `Checker::check_affine` and the [browser method](../sdk/README.md) instead return an error when this path cannot decide.

## Spending limits and constrained amounts

A separate decision procedure handles one explicitly bounded mathematical integer within signed 64-bit limits, Boolean observations and floors on that input. For example, `limit >= 500` and `limit >= 501` can together identify 500. The checker partitions at literals from both the policy and the proposed program. Each gap has constant comparison results. It sums the widths of all regions sharing a baseline and transcript, including disjoint regions. Small ranges may be enumerated. There is a 512-region limit. The implementation reuses the [bounded checker](bounded-memory.md) and excludes arithmetic from this interval argument.

For general assumptions, division, conditional arithmetic, preservation, gates and capabilities the CLI can still use Z3. Session measurement with `--measure` may also need Z3. An error or unknown result never authorizes publication.

## What a proof leaves open

* The sum of two nonnegative amounts can be zero. That fixes both amounts. Declare the bounds when they are known. An unrestricted proof cannot justify that case.
* If a reader knows one component, add a `knows` declaration. Treat a change in pay as a new input even when the report for that period was withheld.
* Learning `x + 2*y` leaves infinitely many possibilities for `x` but reveals its parity. Use `preserve` for full support. A minimum alone gives no probability or guessing guarantee.
* A proof checks the specified view. The host must account for all visible totals, metadata and prior releases, serialize admission, and save history successfully before sharing.

See [Rust tests](../compiler/tests/affine.rs) for cross-checks with Z3, exhaustive threshold counts, overflow and session rollback. Thanks to DrApkFile for the motivating examples and proposals in [#16](https://github.com/gloamlabs/raspel/pull/16) and [#17](https://github.com/gloamlabs/raspel/pull/17).
