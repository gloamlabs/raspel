# Adaptive precision for temporal probability

A shop asks to observe a signal. The policy allows at most a 3.125%
relative increase in the probability of any protected secret value.
A [compressed history](COMPRESSION.md) proves an upper bound of 12.5%.
That leaves two possibilities. The release could be unsafe, or the
verifier could have retained a bound that is too wide.

RSPT v4 gives the verifier a bounded way to resolve this ambiguity. Keep a
checkpoint, start with a cheap conservative check, and spend more precision
on a proposed release only if lift fails. Every attempt uses the original
policy, transition model and transcript. A successful attempt replaces
the active proof. Only one revision is committed.

## Why a tighter check is sound

Let $P$ denote the family of exact joint laws for all protected epochs.
Each law tracks the historical state, current state and observer labels.
Write $P\preceq A$ when every law is covered by the retained tables $A$
under the [fixed historical marginal and support conditions](COMPRESSION.md).
The exact current law is always represented separately.

Let $T$ transport a family through one silent tick. Let $C$ apply the same
transport with certified widening enabled. For any covering state $A$,

$$
P\preceq A \implies T(P)\preceq T(A)
\quad\text{and}\quad T(P)\preceq C(A).
$$

The first relation follows from linear transport of the weights and
identical support. Both operators generate the new protected epoch from
the same exact current law. The second relation follows from the checked
convex combinations in the compression certificate.

Suppose the checkpoint $A_0$ covers $P_0$ and the current window contains
$n$ ticks. A trial at depth $d$ reconstructs

$$
A_d = T^d C^{n-d}(A_0), \qquad 0\le d\le n.
$$

Induction gives $T^n(P_0)\preceq A_d$ for every trial. Substituting exact
transport for one more final widening keeps the result inside the previous
envelope because $T(A)\preceq C(A)$ and the remaining operations are
exact. An inherited bound in $A_0$ can still be loose at $d=n$.

Every previously admitted release in this window is replayed in order.
Each deterministic release refines labels linearly on common support.
The verifier checks the preceding commitments and requires the reconstructed
current table, including observer labels, to equal the live one before
trying the new release. Each trial checks all represented targets, observers
and coalitions. Equality of current tables alone would be insufficient to
justify replacing the past. The verified checkpoint and replay provide
that justification.

For robust lift the argument applies to each allowed contamination on
the common support. The verifier retains the same uncertainty allowance
and the same lift limit throughout. This is a mathematical argument for
the [fixed temporal model](TEMPORAL.md), without a mechanized proof of
the implementation.

## How much work is repeated

The [Rust implementation](src/compose/temporal/refine.rs) retains one
additional checkpoint and at most 64 recent silent ticks as a count. A
billion-tick run can still skip complete verified cycles. The limit of
64 applies to replay depth. Older obligations remain in the checkpoint.

* An ordinary approval needs no retry. Only a lift failure on a verified
  candidate with a conservative state and an adaptive window can retry.
  A stale revision, malformed certificate, unsupported policy, resource
  failure or budget violation cannot be bypassed.
* Try depths 1, 2, 4, 8, 16, 32 and 64, clamping the final attempt to
  the available history. Each attempt rechecks the whole window, with
  only the final $d$ ticks protected from further widening. After a
  successful refinement the next retry begins above that depth.
* Each attempt can evaluate at most 64 ticks. At most 448 additional
  ticks are evaluated for one release. Cycle skips can reduce this.
  All trials share the original live-call or portable-plan work budget.
  Earlier failed lift checks consume work too.
* Consecutive adaptive runs slide the checkpoint until a release is
  admitted. A new run after an admission starts from the committed state.
  A nonadaptive run discards replay metadata. It preserves all active
  obligations, including any inherited bounds.
* At the end of the window the verifier keeps the checked partitions of
  subsequent releases, capped at 131,072 field units combined. On
  exhaustion it drops the replay option as a whole. The active state
  still accounts for every release. No private values, actual answers,
  module bytes or proof files are needed for these partitions.
* The storage budget charges each table key once and counts growth of
  accumulated integer weights. Every generated contribution still counts
  in full toward computational work. Active row counts exclude replay
  data and scratch allocations.
* If the retained bound still fails when no deeper replay is possible,
  Rust can return `adaptive lift bound inconclusive`. Both this outcome
  and any other error block admission. Refusal leaves the committed state,
  window, epoch and revision unchanged.

## A case with a closed-form answer

In the [synthetic example](../compiler/examples/refinement/model.rs),
represent Boolean values by signs. Let $X$ be the signal, $S$ the secret
and $M$ a memory bit. Initially $X$ is independent and fair. The secret
and memory are fair with $\Pr[S_0=M_0]=3/4$. At each tick, given the
previous memory $m$, the next triple has law

$$
\Pr[X'=x,S'=s,M'=z\mid M=m] = \frac{4+m(x+2z)}{32}.
$$

The eight positive weights sum to 32. The conditional means of the
signal and memory are $m/4$ and $m/2$. Each fresh secret is independent.
For $n\ge 1$ the correlation of $X_n$ with the initial secret is

$$
\mathbb E[X_n S_0] = \frac14\left(\frac12\right)^{n-1}
                      \frac12 = 2^{-(n+2)}.
$$

The fair binary marginals make the maximum lift $1+2^{-(n+2)}$.
At a limit of $33/32$, two ticks are unsafe and three are safe. An
endpoint retained by conservative compression still has one-tick lift
$9/8$. At tick three the adaptive verifier obtains $17/16$ with one
final exact tick and $33/32$ with two. The second bound passes. The
same two-tick depth suffices after a billion updates, even though the
true lift is then closer to one.

A later question asks if the signal equals memory. This event alone has
probability $1/2$ for either value of the previous memory. Together the
answers identify $(X_n,M_n)$. Given $S_0=s$, the joint probability of
$(x,z)$ is $(4+s\,2^{-n}(x+2z))/16$. Its unconditional probability is
$1/4$, so the maximum joint lift is $1+3\cdot 2^{-(n+2)}$. At tick three
each question passes alone, but the pair would raise the probability by
9.375%. Whichever question comes second is refused. At tick five the
pair passes in either order. After a billion ticks the verifier increases
the accepted depth from two to four for the pair. Replaying the proof
never issues the first answer twice.

## Reproduction and scope

```sh
cargo run --locked --manifest-path compiler/Cargo.toml --example refinement
cargo test --locked --manifest-path compiler/Cargo.toml --test adaptive_probability -- --nocapture
```

The [boundary test](../compiler/tests/adaptive_probability.rs) crosses
ages $n=1,\ldots,8$ with limits $1+2^{-(j+2)}$ for $j=1,\ldots,8$.
The closed form predicts approval exactly when $n\ge j$.

| Mode | Safe admitted | Safe refused | Unsafe blocked | Unsafe admitted |
| --- | ---: | ---: | ---: | ---: |
| Exact | 36 | 0 | 28 | 0 |
| Compressed | 8 | 28 | 28 | 0 |
| Adaptive | 36 | 0 | 28 | 0 |

These counts describe this deliberately selected family. They do not
estimate a workload-wide error rate. Another regression starts adaptive
verification after a lossy two-tick prefix. With only one later tick,
the best bound is $17/16$ and a safe query remains blocked. Replaying
from an empty history would invalidate the guarantee.

## Interfaces

Use `session.advance_adaptive(expected_revision, ticks)` and then
`session.admit(...)` in live Rust. `session.refined_ticks()` reports the
depth retained in the current window. `session.is_conservative()` reports
whether the active proof still relies on widened history.

Portable schedules use `TemporalStep::AdvanceAdaptive(ticks)`. RSPT v4
uses the v2 record count layout and tag 4 with a positive little-endian
u64 count. A schedule with tag 4 and no [selective run](SELECTIVE.md) uses v4.
A selective run selects v5. The verifier pins the mode and count. The producer
cannot choose the replay depth, inject a checkpoint or assert a verdict.

The [browser SDK](../sdk/README.md#check-a-temporal-plan) uses the same
Rust verifier. All adaptive decisions depend on public model data. The
host remains responsible for actual execution, ordering and durability.
