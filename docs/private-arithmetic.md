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

Use `prove --math-int`, `session init --math-int` or `Integers::Mathematical` for these extensions. They are analysis features. Machine execution, the finite simulator and chain code generation do not accept this extension. A machine backend must first establish its own bounds and overflow semantics.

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
