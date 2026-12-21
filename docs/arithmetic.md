# Raspel · Sums and differences

**Design note** · [Grammar](../compiler/README.md#grammar) · [Symbolic disclosure](symbolic.md) · [Minimum support](minimum-support.md) · [Example](../examples/symbolic/payroll.rpl)

Most private numbers are sums and differences of other private numbers: a payroll total, an amount minus a fee, a balance after a payment. Private expressions accept linear integer arithmetic so a policy can say what those totals let someone work out.

## Syntax and meaning

```raspel
input base: Int;
input bonus: Int;
let pay = base + bonus;
reveal pay / 1000 to accountant;              # floor division by a positive literal
reveal min(pay, 250000) - base * 2 to auditor; # a literal factor
```

| Form | Meaning |
| --- | --- |
| `a + b`, `a - b` | Integer sum and difference |
| `a * k`, `k * a` | Product with at least one integer literal operand |
| `a / k` | Floor division by a positive integer literal: `-7 / 2` is `-4` |
| `min(a, b)`, `max(a, b)` | Smaller or larger of two Int values |
| `-123` | A negative integer literal (unary minus applies only to literals) |

Arithmetic binds tighter than comparison: `a + b * 2 >= 10` is `(a + (b * 2)) >= 10`. All arithmetic is on Int; Bool and Text operands are type errors.

The linear restriction keeps every disclosure query in linear integer arithmetic, which Z3 decides. A product of two varying values is rejected with a diagnostic. A function such as `fn scale(x: Int, k: Int) -> Int { x * k }` is checked where it is inlined, so `scale(a, 3)` is accepted and `scale(a, b)` is not.

## No overflow, proven

The runtime, the native backends and Wasm all compute with signed 64-bit integers. In the default signed 64-bit mode, every `prove`, `build`, runtime admission and session check first proves that **no arithmetic node can leave the signed 64-bit range on the declared domain**. A node that could overflow is rejected before anything runs, with a witness:

```text
3:1: '+' may overflow 64-bit integers on the declared domain; add assumptions that bound its operands (witness ((a 1) (b 9223372036854775807)))
```

This matters for disclosure as well as correctness. A run-time overflow error would itself be an observation that depends on the secret. Proving the absence of overflow up front leaves no such signal.

**Which assumptions a node may rely on.** Every register is evaluated in every execution, including the assumptions themselves on inputs that turn out to be outside the domain. Split the assumptions into their top-level conjuncts, in declaration order. A node used by conjunct *k* may rely only on conjuncts before *k*; any other node may rely on all of them. So the first false conjunct is always evaluated exactly and the input is rejected, whatever a later conjunct would have computed:

```raspel
assume a >= 0 && a <= 1000000 && b >= 0 && b <= 1000000 && a + b <= 1500000;  # proven
assume a + b <= 1500000; assume a >= 0 && a <= 1000000 && b >= 0 && b <= 1000000;  # rejected: the sum comes first
```

**How it is proven.** Interval reasoning over literal bounds in the assumptions settles most nodes without a solver. The remaining nodes go to Z3 in one batch. An `unknown` answer is a rejection (INCONCLUSIVE), never an approval.

In `--math-int` mode, inputs and results are mathematical integers and there is no machine bound to prove. Native builds and the runtime always use the signed 64-bit mode, so the obligation always applies before code runs.

## Budgets for numbers

A k-bit budget counts distinct transcripts. A revealed Int has up to 2⁶⁴ values in signed 64-bit mode and infinitely many in `--math-int` mode, so an exact total cannot fit a small budget. When the limit on a recipient is what they may work out rather than how many bits they see, declare the scope without a cap:

```raspel
observer accountant budget unlimited;
```

Authority (`allow`), preservation (`preserve`) and minimum support (`retain`) still apply in full. Only the cardinality check is skipped.

## Example: two payroll proofs give away a new hire's pay

```raspel
# examples/symbolic/payroll.rpl
input ada: Int;
input ben: Int;
input new_hire: Int;
observer accountant budget unlimited;
allow accountant ada + ben;
allow accountant ada + ben + new_hire;
retain accountant 2 values of ada;
retain accountant 2 values of ben;
retain accountant 2 values of new_hire;
```

Revealing March's total or April's total alone passes. Revealing both is denied, because April minus March is the new hire's pay:

```console
$ raspelc prove --math-int examples/symbolic/payroll.rpl examples/symbolic/payroll.ras
PASS accountant | retain 2 values | minimum>=2 (policy line 7)
PASS accountant | retain 2 values | minimum>=2 (policy line 8)
DENY accountant | retain 2 values | minimum<2 (policy line 9)
```

Unbounded mathematical integers make `retain 2` mean "this value is not a function of what the accountant has seen". With bounded salaries, every total also pins all salaries in the corner where everyone earns the minimum, so a bounded `retain` floor fails for any total. Both are correct answers to different questions; choose the domain that matches the question.

## Where arithmetic runs

| Component | Support |
| --- | --- |
| Front end, typing, IR | All forms above |
| Symbolic checker (authority, budgets, preserve, retain up to 64, sessions, transitions) | Exact, through Z3 linear integer arithmetic |
| Retain above 64 and the bounded solver-free checker | Their interval fast paths do not cover arithmetic yet; programs fall back to the symbolic checker or report INCONCLUSIVE |
| Rust runtime | Checked operations; an out-of-range result refuses instead of wrapping |
| Native executable, LLVM object, Wasm | Plain 64-bit operations, safe by the overflow proof; floor division corrects the truncating quotient |
| Finite checker (`raspelc.py`) | Exact per world; a world whose evaluation leaves the signed 64-bit range is rejected |
| Solana and EVM chain targets | Not yet: compilation stops with a clear message |

## Deciding without a solver

Two kinds of policy are decided exactly with no Z3 process, which lets the checker run where Z3 can't, such as a browser. Anything outside them goes to the solver as before, with the same verdicts.

**Linear disclosures over mathematical integers.** With `--math-int`, no assumptions, every scope `budget unlimited`, no `preserve`, gates or capabilities, and every revealed value, known fact and retained target a linear form over Int inputs: what an observer group can work out is the span of the forms it knows and has seen. `allow` holds when each revealed form is in the span of the permitted ones, and `retain k values of t` (k ≥ 2) holds exactly when `t` is not in the span of what the group knows and saw, because the inputs are unbounded. Exact rational elimination decides both, and the VERIFIED line then ends with `linear, no solver`.

**Structural authority over a box.** When every scope is `budget unlimited`, each authority question is answered by the shape of the expressions alone, and the assumptions are a conjunction of input-versus-literal comparisons, the input domain is a box: whether it is empty is read off the bounds.

## How it is tested

- `tests/test_arithmetic.py`: precedence, typing and linearity diagnostics, payroll differencing, overflow witnesses, the assumption-order rule, unlimited budgets, chain-target refusal, native object and executable against a Python reference, and the finite checker.
- A Rust differential test compares the Rust runtime and Wasm on 3,000 random arithmetic programs and inputs, and checks that the Rust runtime refuses every out-of-range case.
- An external brute-force oracle compared `prove` with exhaustive enumeration on 6,500 random policies and programs with arithmetic in signed 64-bit mode and 2,500 in `--math-int` mode, with no disagreement; the last 2,000 and 1,000 ran with the solver-free paths above. Of the 522 cases without a verdict, 515 had contradictory assumptions (an empty input domain, which `prove` reports as such) and 7 were fail-closed INCONCLUSIVE answers on policies with Text inputs, where Z3 returns unknown on the String constraints.
