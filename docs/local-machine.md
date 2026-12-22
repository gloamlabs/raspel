# Signed arithmetic proofs in the browser

The browser can check a proposed disclosure without knowing the balance, salary or sensor reading. The Rust checker runs inside a WebAssembly worker with no host imports. Its inputs are the trusted policy, the candidate program and, for a session, the accepted programs. It never contacts a solver.

## Try two fee quotes

```sh
cargo build --locked --manifest-path compiler/Cargo.toml
c=compiler/target/debug/raspelc
p=examples/fees
"$c" prove --no-solver "$p/fees.rpl" "$p/first.ras"
"$c" prove --no-solver "$p/fees.rpl" "$p/second.ras"
```

Both independent proofs succeed. The [policy](../examples/fees/fees.rpl) requires at least two possible balances after every observation. For a purchase of 5,000 cents, a shop asks whether the customer can also afford a fee of 100 cents, then a fee of 101 cents.

| Balance in cents | Fee 100 | Fee 101 | Distinct balances |
| --- | --- | --- | ---: |
| 0–5,099 | No | No | 5,100 |
| 5,100 | Yes | No | 1 |
| 5,101–10,000 | Yes | Yes | 4,900 |

The middle row breaks the guarantee. A [browser session](../sdk/README.md#signed-arithmetic-on-fixed-inputs) refuses the second program for **every** balance, even if the first answer was no. The verifier never sees either actual answer. This prevents approval itself from revealing which row contains the customer.

## What does approval prove?

Let $I=[-2^{63},2^{63}-1]$, let $U$ be the product of all declared machine input domains, and let $D$ be the legal subset selected by the policy. Evaluate every arithmetic instruction $i$ over exact integers to define $v_i$. Let $A$ include every arithmetic dependency of every assumption. Approval requires a nonempty $D$ and

$$
(\forall x\in U,\ \forall i\in A,\ v_i(x)\in I)
\quad\land\quad
(\forall x\in D,\ \forall i\notin A,\ v_i(x)\in I).
$$

The second quantifier over instructions ranges over the remaining arithmetic instructions. The first obligation prevents circular reasoning. Even if the policy also says `x < 4`, evaluating `assume x + 1 < 8;` on the largest signed input could overflow during validation. The second obligation covers unused instructions, permissions, both branches of a selection and masked payloads. For instance, `(x + 1) - 1` cannot be approved on the full signed range.

### A complete cover

1. Start with closed input intervals. A Boolean ranges over zero and one. Check assumption arithmetic on the unrestricted product. Only then use required comparisons with literals to narrow individual axes.
2. Propagate enclosures in instruction order. For example, $[a,b]-[c,d]$ lies in $[a-d,b-c]$. Products use the four endpoint products. Division by a positive literal is monotone with floor rounding, including for negative operands. A selection with an unknown guard takes the hull of both arms.
3. Keep repeated inputs correlated. For $c+\sum a_j x_j$, minimize each term at the lower endpoint when $a_j\ge0$ and at the upper endpoint otherwise. Reverse those choices for the maximum. Offsets matter. Every earlier instruction still needs its own check. The implementation keeps up to eight nonzero terms. If checked 128-bit coefficient or endpoint arithmetic fails, the checker falls back to ordinary interval propagation. One sum, difference or product of signed 64-bit operands always fits in signed 128 bits.
4. Discard a box only if some assumption is definitely false. Split on an unresolved assumption, possible overflow or observation that needs more precision. Bisect a relevant nonsingleton axis at the floor midpoint. At fixed operands the transfer is exact, so a real overflow denies the program. An unfinished cover can never authorize release.

**Why the proof works.** Induction in instruction order shows that each computed interval encloses all concrete results on that box. A split partitions the same box into disjoint children, without dropping endpoints. Induction over the splits therefore covers every legal input. On a completed cover all eager arithmetic fits, so the signed results agree with [the integer semantics](private-arithmetic.md#agreement-between-backends). The checker can establish a fact over an enormous range without evaluating each value separately.

### Privacy is a second obligation

For each observer and declared coalition, use $K$ for prior knowledge, $P$ for authorized facts and $T$ for the entire observable transcript, including presence bits and masked payloads.

| Rule | Obligation over legal inputs |
| --- | --- |
| Authority | Equal $(K,P)$ implies equal $T$. |
| Budget $b$ | Each $K$ admits at most $2^b$ distinct transcripts. |
| `retain k` | Every inhabited $(K,T)$ admits at least $k$ distinct target values. |
| `preserve` | The target image under each $(K,T)$ equals its image under $K$. |

The checker first tries sufficient structural proofs. A deterministic function of authorized facts is authorized. An upper bound on transcript count can establish the budget. A protected value depending only on inputs absent from assumptions, knowledge and outputs keeps its whole image. These shortcuts never waive machine arithmetic checks.

Remaining obligations require exact observation classes. Refine the boxes until every required key is constant. Combine boxes with the same keys, including disconnected regions. A raw input contributes its whole interval on each legal box. Merge overlapping projections before counting. For $a x+c$ with $a\ne0$, the map is injective, so counting distinct $x$ is exact. The convex hull of $2x$ would incorrectly include odd values. For other derived targets, refine until their value is constant on each box. For preservation, equality of finite cardinalities suffices because each transcript image is already a subset of its baseline image.

## Scope and failure behavior

- Use `Checker::check_machine`, `Session::admit_machine`, or `raspelc prove --no-solver`. The ordinary machine proof and execution paths keep their existing Z3 checks. `verifyAffine` concerns unbounded integers and cannot establish machine safety.
- This path accepts fixed Bool and signed Int inputs, linear arithmetic with literal multipliers, positive literal floor division, comparisons, conditionals and ordinary reveals including `when`. Text, capabilities, external effects and adaptive requests are unsupported. Use the separate bounded session API for supported transitions.
- Limits include 64 input axes, 16,384 instructions, 4,096 releases, 128 scopes, 16,384 visited boxes, a work budget of 8 million register and policy terms, and a separate observation storage budget. These are proof limits. A safe program can exceed them. The CLI exits 0 on approval, 1 on denial and 2 on error or inconclusive analysis.
- The SDK accepts up to 64 KiB per source field. Persistent machine sessions store the exact policy and up to 64 accepted source programs in a 64 KiB length-framed history. Repeated approvals count. The worker rechecks the complete trace inside one IndexedDB transaction and returns success only after commit. Denial, unsupported syntax, missing history, timeout or storage failure must all block release.
- This checks source under a trusted compiler and browser. The host must bind the program to the operation it executes, enforce input assumptions, use matching signed semantics and release only approved outputs. Keep secrets out of source, identifiers and control flow used to choose requests. Same-origin scripts can read or alter storage. Clearing, rolling back or forking history can defeat continuity. The SDK supplies no cross-device coordination, remote attestation or constant-time guarantee.

See the [cover algorithm](../compiler/src/symbolic/local.rs), [observation classes](../compiler/src/symbolic/local/views.rs), [Rust tests](../compiler/tests/local_machine.rs) and [Wasm and browser tests](../sdk/test/browser.test.mjs).
