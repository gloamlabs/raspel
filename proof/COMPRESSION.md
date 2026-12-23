# Certified conservative probability compression

A fair bit keeps its value with probability 3/4 and flips with probability
1/4 at each tick. Its correlation with the bit $k$ ticks ago is $2^{-k}$.
No two finite ages have the same correlation. Exact equality alone keeps
a new historical table at every tick.

RSPT v3 can verify a billion such ticks using **ten weighted rows**.
The verifier retains the exact current law and a segment of possible
historical laws. It proves containment using integer arithmetic. The
tradeoff is that a release safe for the true history can fail for a
retained endpoint. The caller explicitly opts in.

## From probabilities to an admission rule

Under the [temporal model](TEMPORAL.md), one protected epoch has a joint
law on its historical state, the current state and the transcript of each
scope. For one observer or coalition, write $B$ for a fixed baseline
event, $H$ for a cumulative answer class and $S$ for a secret value at
the protected epoch. For any allowed contaminated path law $Q$, set

$$
b=Q(B),\quad h=Q(B\cap H),\quad s=Q(B\cap S),\quad
a=Q(B\cap S\cap H).
$$

On inhabited events the lift condition
$Q(S\mid B,H)\le L\,Q(S\mid B)$ is equivalent to

$$
D(Q)=Lhs-ab\ge 0.
$$

**Why a convex hull alone is insufficient.** Both products can vary
quadratically along a segment. Consider two independent binary variables
with success probabilities 1/4 each in one law and 3/4 each in another.
Each endpoint has lift 1. In an equal mixture the joint success probability
is 5/16, while the marginal probabilities are both 1/2. Lift becomes 5/4.
Even identical positive support does not prevent this failure.

**Sufficient condition.** All endpoints must have the same historical
marginal, including baseline and protected facts. They must have identical
positive row keys, including the observer labels. The first condition
fixes $b$ and $s$ for the nominal laws. The second ensures every supported
contaminating distribution on rows is feasible at every endpoint.
Fix any such distribution $R$ and any permitted contamination fraction
$\varepsilon$. For $P=\sum_j \lambda_j P_j$, define
$Q_j=(1-\varepsilon)P_j+\varepsilon R$. Then $b$ and $s$ are still
common across the $Q_j$. Consequently

$$
D((1-\varepsilon)P+\varepsilon R)=\sum_j \lambda_j D(Q_j).
$$

The endpoint checks quantify over every allowed $R$, so the inequality
holds throughout the segment. This argument applies separately to each
scope, epoch, baseline, observation, protected target and lift rule.
Budget and minimum-support checks depend on the shared support. It is
essential that policy rules inspect one protected epoch at a time.

## What the verifier certifies

The [Rust checker](src/compose/temporal/envelope.rs) first computes the
usual exact transport $N$ of a stored historical table $A$. Write $u$
for a historical cell including facts and labels, $x$ for a current
point, and $C(u)$ for the current points paired with $u$ in $A$.

The candidate endpoint has weights

$$
E(u,x)=A_U(u)\frac{A_X(x)}{\sum_{y\in C(u)} A_X(y)}
\qquad (x\in C(u)).
$$

On full support this is the independent coupling. On sparse support it
respects the allowed partners of each cell. For example, when a baseline
group stays constant it never pairs different groups. This formula only
proposes a table. Its validity as an endpoint is checked separately.

1. Check exact transport mass and normalize the integer weights as usual.
2. Propose a pair of positive integers $p,q$ from the first coordinate
   distinguishing $A$ and $E$. Check matching positive support, point
   geometry and equality of the normalized historical marginals.
3. For **every** row $i$, using $|A|,|E|,|N|$ for integer totals, check

$$
(p+q) N_i |A| |E|
= p A_i |E| |N| + q E_i |A| |N|.
$$

4. Only after this identity passes can $A,E$ replace $N$. Recheck all
   retained endpoints against all policies before committing. Failed
   containment keeps the exact transport. Resource exhaustion or a
   failed policy check blocks the entire operation atomically.

**Induction over future actions.** Initially the represented law is exact.
A silent tick applies one fixed stochastic kernel to the current axis.
A release deterministically refines transcript labels. Both operations
preserve convex combinations of normalized laws. Equal positive row
supports produce equal successor supports and the same local label
assignment. The old state and its baseline facts stay fixed. Refining
labels can change their joint law with the secret, which is why the
verifier checks them again. Replacing an endpoint by a certified segment
just multiplies the mixture weights. Removing duplicate endpoints leaves
the convex hull unchanged.

The distinguished current table always advances exactly and supplies
the next epoch's prior. The [cycle detector](TEMPORAL.md#bounded-memory-across-long-histories)
compares complete retained states. Identical endpoints can recur while
the actual mixture coefficients continue to change. Since the checked
transition covers **every** represented mixture, repeating a whole
verified period preserves the invariant. The verifier never compares a
rounded probability or assumes that a small correlation is zero.

## Reproduce the result

Run from the repository root.

```sh
cargo run --locked --manifest-path compiler/Cargo.toml --example bounded_temporal
cargo test --locked --manifest-path compiler/Cargo.toml --test probability_compression
cargo test --locked --manifest-path proof/Cargo.toml envelope
```

For the bit above, the one-step joint law is $(3,1,1,3)/8$. The independent
endpoint is $(1,1,1,1)/4$. The two-step law $(5,3,3,5)/16$ is exactly
their midpoint. The kernel fixes the independent endpoint. Every further
tick sends the segment inside itself, and every new one-step history
starts at the same endpoint. Hence four rows at each endpoint and two
diagonal rows for the current state suffice.

| Constant transcript, uniform bit | Silent ticks | Tables | Rows | Proof bytes |
| --- | ---: | ---: | ---: | ---: |
| Independent refresh, RSPT v2 | 1,000,000,000 | 2 | 6 | 254 |
| Flip probability 1/4, RSPT v3 | 1,000,000,000 | 3 | 10 | 254 |

The [example](../compiler/examples/bounded_temporal.rs) measures the
proof payload separately from the Wasm binary and trusted request.
The verifier reconstructs each local certificate. No trusted endpoints,
coefficients, period lengths or verdicts travel in the bundle.

## Opting in and limits

* Live Rust uses `session.advance_compressed(expected_revision, ticks)`.
  The opt-in applies to that run. `session.is_conservative()` remains
  true once an envelope has been committed. A later `advance_by` can
  transport those endpoints exactly but cannot recover discarded weights.
* Portable Rust uses `TemporalStep::AdvanceCompressed(ticks)`. A schedule
  with this record and no adaptive run uses RSPT v3, the v2 header layout and record tag 3
  followed by a positive little-endian u64. The recipient pins the
  mode and count. Existing v1 and v2 schedules retain their encodings.
  The [browser](../sdk/README.md#check-a-temporal-plan) uses the same
  verifier with `{ kind: "advanceCompressed", ticks: 1_000_000_000n }`.
* The first proposal strategy considers at most 256 singleton rows
  per table, 512-bit input weights and a 1,024-bit common denominator.
  Wide symbolic boxes and ineligible tables use ordinary transport.
  Proposals consume the same work and storage budgets as other
  refinements. Arbitrary kernels, changing current marginals and new
  transcripts can still cause growth or rejection.
* **Conservative refusal is observable.** The
  [three-bit regression](../compiler/tests/probability_compression.rs)
  has true maximum lift 9/8 after two updates. An endpoint reaches
  19/16. At a 9/8 limit exact verification accepts and compression
  refuses. [Adaptive precision](REFINEMENT.md) recovers this approval
  with one final tick of exact transport. Never restart from an empty history after a refusal.
* The [finite oracle tests](../compiler/tests/probability_compression.rs)
  enumerate 64 paths per model across 230 cases, including contamination.
  Exact and compressed checks agree in that family on 170 approvals and
  60 refusals. These tests exercise the argument above. They do not
  establish completeness or provide a machine-checked soundness proof.
