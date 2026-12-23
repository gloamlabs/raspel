# What a balance question reveals about a payment

A lender has a receipt for a payment of at least 30,000 units. The payment is still held in a wallet, along with a nonnegative remainder. Can the lender ask whether the balance is at least 33,000 without narrowing the payment to fewer than 5,000 possible integer amounts?

**No.** If the answer were negative, the lender could conclude

$$
30{,}000 \leq p \leq p+r < 33{,}000.
$$

The range includes 30,000 through 32,999. Every one of those 3,000 values works with $r=0$. This one reachable outcome breaks the promise, even when the actual wallet would answer yes.

| Proposed question | Smallest payment support across all reachable transcripts | Decision |
| --- | ---: | --- |
| Payment at least 30,000 alone | 30,000 | Allow |
| Balance at least 33,000 alone | 33,000 | Allow |
| Receipt then balance at least 33,000 | 3,000 | Deny |
| Receipt then balance at least 35,000 | 5,000 | Allow |

These counts use the [example policy](../examples/receipts/lender.rpl). A floor counts distinct amounts in the chosen unit. It says nothing about which amount is most likely. The assumptions matter too. If the remainder can include 2,000 units of debt, the third row changes to 5,000. If the payment might have been spent, model that change explicitly before using this calculation.

## Run the example

From the repository root, with a Rust toolchain installed, run the following in a shell. The missing solver path makes an accidental solver dependency visible.

```sh
cargo build --locked --manifest-path compiler/Cargo.toml
(
  export RASPEL_Z3=/no/solver/available
  c=compiler/target/debug/raspelc
  p=examples/receipts
  ledger=$(mktemp -d)/session
  "$c" prove --math-int "$p/lender.rpl" "$p/balance.ras" || exit 1
  "$c" session init --math-int "$p/lender.rpl" "$ledger" || exit 1
  "$c" session step "$ledger" "$p/receipt.ras" || exit 1
  status=0
  "$c" session step "$ledger" "$p/balance.ras" || status=$?
  test "$status" -eq 1 || exit 1
  "$c" session step "$ledger" "$p/boundary.ras"
)
```

Look for `support=3000`, then `REJECTED | state unchanged`. The final check succeeds at the inclusive floor. The CLI records the predicate for every admitted question, covering both answers. Neither the input amounts nor a sample answer enter the proof.

An observable negative answer and a policy refusal have different meanings. If the reader can reliably tell failure to meet a threshold from a transport failure, even silence can convey a negative answer. A host must account for that branch **before** it checks the funds. A policy refusal depends only on the public model and the previously admitted questions. This argument assumes the host does not reveal which branch would have occurred through timing, storage failures or other behavior. The checker cannot enforce that integration by itself.

## Derivation

For a legal input $x$, let $B(x)$ be the reader's prior observations, $T(x)$ the full transcript and $f(x)$ the protected amount. The obligation is

$$
\min_{(b,t)\text{ reachable}}
\left|\{ f(x) \mid B(x)=b,\ T(x)=t \}\right| \ge k .
$$

The checker must count distinct amounts. Counting assignments to the rest of the wallet would overstate privacy. Taking only a minimum and maximum would also count amounts that an equality test might exclude.

### 1. Express sums as differences

A family of sums is *laminar* if every pair of input sets is disjoint or one contains the other. Arrange the inputs so each set is contiguous. Stable partitioning by set membership from small sets to large ones preserves every earlier block, because a later set either contains that entire block or misses it. The implementation verifies contiguity after ordering.

Let $P_0=0$ and let $P_j$ be the sum of the first $j$ inputs in this order. A bound $l\le P_j-P_i\le u$ becomes two directed edges with weights $u$ from $i$ to $j$ and $-l$ from $j$ to $i$. This covers bounds on individual inputs, partial sums and the whole balance, including bounds implied by other constraints.

### 2. Project exactly onto one sum

Compute all-pairs shortest distances $D$. A negative cycle means the assumptions have no solution. Otherwise the possible values of the protected difference are exactly

$$
[-D_{ji}, D_{ij}]\cap\mathbb Z.
$$

Every path gives a necessary bound by addition. To prove sufficiency, take any integer $v$ in the interval and add both edges for $P_j-P_i=v$. A simple cycle using just one new edge cannot have negative weight by the interval inequalities. A simple cycle using both has weight zero. Consequently the augmented graph admits integer potentials given by shortest paths from an auxiliary source with zero-weight edges to every vertex. Subtracting the potential of vertex zero fixes $P_0=0$ and preserves all differences. Adjacent differences recover a legal integer input for $v$.

### 3. Separate observable answers, then reunite identical views

Each predicate cuts its sum into integer intervals. Equality at $c$ uses cuts at $c$ and $c+1$. At each step split only the currently reachable interval. Tightening one edge $a\to b$ to weight $w$ updates distances by

$$
D'_{ij}=\min(D_{ij}, D_{ia}+w+D_{bj}).
$$

A shortest path in a feasible graph needs the new edge at most once. Thus a split costs quadratic work in the number of inputs after the initial cubic closure. The number of reachable combinations can still grow exponentially.

Every leaf fixes all observed Booleans and projects to one interval per target. Union the projected intervals across leaves with identical $(B,T)$, merging overlaps and retaining holes. For example, observing $x+y=4$ and $y\ne2$ for inputs in $[0,4]$ leaves $x\in\{0,1,3,4\}$. A Boolean column and its complement define identical equivalence classes, so the implementation may use either consistently.

### 4. Check each obligation separately

- **Authority** requires equal prior knowledge and permissions to imply equal transcripts. The checker tests the rational span of exact sum permissions. In particular, maximal permitted subsets that cover a laminar sum suffice because they are disjoint. Remaining predicates are checked for determinism given prior knowledge and Boolean permissions. When exact grants might resolve an apparent conflict, this path abstains.
- **Budget** counts distinct transcripts within each prior-knowledge class. Permission values never enter the reader's view just because they were allowed.
- **Retention** checks each target's union cardinality against its floor. **Preservation** compares it to the baseline cardinality. Each transcript support is a finite subset of its baseline, so equality of sizes suffices.
- **History** changes if two transcripts have the same baseline and old prefix but different extensions. Equal prefixes are contiguous in lexicographic order, so it suffices to compare neighboring distinct transcripts.

## Scope and limits

The [Rust implementation](../compiler/src/symbolic/nested.rs) operates on fixed inputs under `--math-int`. Between 1 and 64 integer inputs must be provably bounded within the signed 64-bit range. Sums may go beyond that range. This is mathematical analysis and does not certify machine arithmetic. Simple conjunctions of interval bounds, Boolean comparisons, unit sums with constant offsets and a common sign, and individual and coalition scopes are supported. The broader [overlapping sums checker](overlapping-sums.md) handles some crossing families such as $x+y$ and $y+z$. General nonlinear expressions, conditional releases, capabilities and unsupported assumptions leave this path.

The implementation limits normalized expression size, scope columns, work across scopes and estimated per-scope storage. The general checker can try another proof method. Rust's `Checker::check_nested` and the [browser SDK](../sdk/README.md) method `verifyNested` run only this proof and return an error for unsupported inputs or exhausted limits. Both take the complete proposed transcript. Hosts must withhold output on denial or error. Neither method persists history.

Run `cargo test --locked --manifest-path compiler/Cargo.toml --test nested` for the receipt, session, authority, limit and differential tests. The differential test enumerates every legal assignment in 1,024 generated small policies and compares transcript counts and support decisions.

Kene ([@DrApkFile](https://github.com/DrApkFile)) motivated this work with the receipt example and proposed a tree-based algorithm in [PR #23](https://github.com/gloamlabs/raspel/pull/23). This implementation uses prefix differences and shortest paths.
