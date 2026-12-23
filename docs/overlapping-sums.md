# When two reports share an amount

A reviewer can ask whether base pay plus a bonus reaches 30,000 and whether base pay plus fees reaches 23,000. Neither report contains the other. Both mention base pay.

Assume the bonus is between 0 and 10,000. Base pay and fees each range from 0 through 1 billion integer units. The [contract](../examples/overlap/reports.rpl) requires at least 5,000 possible values of base pay after every observable transcript.

| Answers | Consequence |
| --- | --- |
| Yes to the first question | Base pay is at least 20,000. |
| No to the second question | Base pay is at most 22,999. |
| Both together | Exactly 3,000 possible amounts remain. The second question is refused. |
| Ask about 25,000 instead | At least 5,000 amounts remain in every reachable transcript. The boundary passes. |

Every amount in the narrow interval is possible by setting the bonus to 10,000 and fees to zero. The verifier checks all reachable combinations before either answer can escape. The example assumes fixed amounts throughout the history.

## Try the policy

```sh
cargo build --locked --manifest-path compiler/Cargo.toml
(
  export RASPEL_Z3=/no/solver/available
  c=compiler/target/debug/raspelc
  p=examples/overlap
  d=$(mktemp -d)/ledger
  "$c" prove --math-int "$p/reports.rpl" "$p/second.ras" || exit 1
  "$c" session init --math-int "$p/reports.rpl" "$d" || exit 1
  "$c" session step "$d" "$p/first.ras" || exit 1
  status=0
  "$c" session step "$d" "$p/second.ras" || status=$?
  test "$status" -eq 1 || exit 1
  "$c" session step "$d" "$p/boundary.ras"
)
```

The independent proof succeeds. After the first question, the second reports `support=3000` and leaves history unchanged. The boundary question then commits. [The complete two-question program](../examples/overlap/both.ras) also gives a one-shot check.

## The mathematics

For each legal input $x$ let $B(x)$ denote prior knowledge, $T(x)$ all observations so far and $f(x)$ the amount to protect. For each reachable view $v=(b,t)$ compute

$$
S_v = \{f(x) \mid (B(x), T(x)) = v\}.
$$

The minimum-support rule holds exactly when $|S_v|\ge k$ for every such view. The solver-free path uses two ways to compute these sets.

### Consecutive inputs

Treat every distinct sum as a row of zeros and ones over the input columns. The example admits the order bonus, base, fees, even though the source declares the inputs in a different order. Both sums occupy consecutive columns. A running total $P_i$ makes each sum a difference $P_j-P_i$. The [prefix proof](nested-sums.md) gives its exact interval of integer values under any feasible system of interval constraints.

The [ordering search](../compiler/src/symbolic/nested/layout.rs) grows a prefix of columns. Whenever a row has some columns already placed and some still to come, the next column must belong to that row. Otherwise the row would contain a gap. The intersection of all those rows gives the candidate columns. Exhaustively trying candidates is complete within the search budget because every valid ordering satisfies this rule at each prefix. Earlier choices matter only through the remaining column set. Failed sets can therefore be memoized. Every successful order is independently checked for contiguity. Existing laminar families still take their fast ordering path first.

### A cycle of three sums

No ordering puts all three pairs $x+y$, $y+z$, $x+z$ next to each other. If one input has a small certified domain, the checker may fix it to each possible integer in turn. Removing that column must leave a valid consecutive ordering. For each fixed $x=c$, subtract $c$ from every applicable bound and threshold and add it back to projected sums containing $x$.

Each legal input belongs to exactly one such case. For each view the support is

$$
S_v=\bigcup_{c} S_{v,c}.
$$

The internal choice of $c$ remains hidden. Combining cases by union counts a shared value once and keeps gaps. The checker shares the authority comparisons, prior-knowledge classes, transcript counts, history checks and resource budgets across all cases.

Take $x,y,z\in\{0,1,2\}$. Two true answers to $x+y=2$ and $y+z=2$ imply $x=z$. The exact support of $x+z$ is $\{0,2,4\}$. Filling the gaps would incorrectly satisfy a four-value floor. Checking each fixed input separately would incorrectly refuse a three-value floor.

### Permission to know two sums

Knowing $x+y$ and $y+z$ does not determine $x+y+z$. Inputs $(0,1,0)$ and $(1,0,1)$ give the same pair totals and different grand totals. A simple union of permitted columns would authorize too much.

Raspel checks whether the tested sum's coefficient vector is in the rational row span of exact grants on the **original** inputs. If so, equal grants imply equal values of the sum. For example, knowing $y$ too permits subtracting it once. Having all three pair totals instead permits dividing their sum by two.

This is a sufficient test under bounded assumptions. For the remaining comparisons the checker tests whether the prior observations and permitted Booleans determine the answers. If exact grants could still matter and authority remains unresolved, the strict checker abstains. Permission alone never contributes to prior knowledge.

## Using the checker

- The general CLI and Rust checker try this path under mathematical integers. If the path abstains, they may try a more general prover.
- Rust's `Checker::check_sums` and the browser's [`verifySums`](../sdk/README.md) use only the local proof. Pass the complete transcript each time. They return an error on unsupported cases. Withhold output on error or denial.
- `check_nested` and `verifyNested` keep their original laminar-only scope. Machine arithmetic and changing inputs require separate proofs.

The checker supports up to 64 bounded integer inputs and at most 128 distinct axes needing cuts per scope and case. It can condition on one input with at most 256 directly bounded values. Limits also apply to ordering search, normalization, closure work, stored matrices and reachable transcript partitions. Large cycles and dense families can exceed these limits. Execution cost depends on the public policy and proposed trace. No actual salary or wallet amount is required.

Run `cargo test --locked --manifest-path compiler/Cargo.toml --test overlap` for policy tests and `cargo test --locked --manifest-path compiler/Cargo.toml --lib all_four_column_families` for the ordering oracle.
