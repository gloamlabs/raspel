# Selective precision for temporal probability

An observer asks a question about the current state. A past secret may
still be correlated with the answer. In the [signal example](REFINEMENT.md),
only the initial secret needs a tighter bound. Every later secret is
independent of the signal. Recomputing those later correlations spends
time on a part of the proof that already works.

RSPT v5 lets the verifier reuse historical tables that pass the new
question. It first checks the proposed answer partition against every
table. On a conservative lift failure, it identifies the affected groups
of tables and a failing policy rule in each. Only those groups need a
new transport calculation. **The final verdict checks the entire history.**

## What constitutes an independent obligation?

Write a historical table as a normalized law on the protected state $U$,
current state $X$ and transcript labels $H$. The [compression proof](COMPRESSION.md)
covers each exact law by a convex combination of retained tables with the
same historical marginal and the same positive row support. A single
endpoint can fail even if the true mixture passes. Dropping that endpoint
by itself would invalidate the proof.

A useful grouping function must be constant across all the endpoints
needed for one obligation. It must also remain unchanged when transporting
the current state or refining the transcript. The marginal

$$
m_A(u) = \sum_{x,h} A(u,x,h)
$$

has both properties. Transport sums over a stochastic kernel of total
mass one. A release only subdivides the labels. The certified compression
step even preserves the marginal on historical cells including their
labels.

The implementation uses a cheaper statistic of this marginal. Let
$u_*$ be the lexicographically least supported historical point. Define

$$
k(A) = (u_*, m_A(u_*)).
$$

For a symbolic row its stored weight is per point. Sum the weights of
**all** rows containing $u_*$ and divide by total mass, which includes
box volumes. A box containing the least supported point necessarily has
that point as its lower corner. The verifier scans lower corners and
reduces the resulting rational number exactly. No private input or actual
answer is needed.

Two different prior laws may share this key. A collision selects both
for replay. Only structural equality of the full normalized tables can
remove a duplicate. The key is a scheduling aid and never a proof of
equivalence. A stationary prior can put the entire history in one group.

## Why selective replay covers the past

Let $F$ be the keys of every historical table whose candidate release
fails a lift rule. The verifier independently authenticates the program
against its expected source and Wasm and checks the exact current table.
A failure of that table ends admission immediately. For the remaining
obligations there are two cases.

1. **Outside $F$.** Every endpoint for the obligation passed the new
   release. Retain the candidate tables including their updated transcript
   labels. The original containment argument still applies.
2. **Inside $F$.** Take every matching checkpoint table, including the
   endpoints that passed. Replay the same fixed kernel and all accepted
   release partitions in order. With $n$ ticks and depth $d$, replay uses
   $n-d$ compressed transports followed by $d$ exact transports. Always
   advance the distinguished current law. Each time it becomes historical,
   retain it in the replay precisely when its key belongs to $F$.

The invariant on $k$ means no transition can move a covered historical
law between these cases. The current table is the only source of fresh
obligations. Its exact evolution generates the same new priors in both
runs. Induction over the window therefore covers every selected law,
including laws created after the checkpoint. If compaction represents a
historical law by the current table, that table participates in selection
when it becomes historical again.

Before and after the proposed release, the reconstructed current table
must match the corresponding live and candidate tables, including labels.
The verifier also checks that every selected key is represented. These
checks detect divergence. The coverage argument comes from the invariant
and replay, since equality of the current law alone says nothing about
past correlations.

Within a trial the first failed rule for a group can reject an insufficient
depth early. That rule identifies a scope, baseline, protected target,
limit and contamination allowance. On a successful screen the verifier
reassembles the candidate, checks the combined storage limit and verifies
**all** scopes, coalitions, support floors, budgets and lift rules. One
passing projection cannot authorize the release. A failed check never
commits a revision, a partial transcript or a new diagnostic counter.

The proof is a mathematical argument under the [temporal model](TEMPORAL.md).
It assumes each protected obligation refers to a single epoch. A policy
about a joint function of two different epochs would need a joint law.
The host must account for every observable answer, including a negative
answer when it can be observed. A local refusal that is independent of
the secret and a publicly visible data-dependent answer have different
observation models.

## Interfaces and bounds

* Live Rust uses `session.advance_selective(expected_revision, ticks)`
  followed by `session.admit(...)`. The most recent successful admission
  exposes `last_admission_work()` and `reused_obligations()`. The latter
  counts historical candidate tables kept without replay. It does not
  count epochs. `refined_ticks()` reports the retained trial depth.
  Reusing a table conservatively preserves the uncertainty flag.
* Portable Rust pins `TemporalStep::AdvanceSelective(ticks)`. RSPT v5
  uses the u32 record count layout and tag 5 with a positive little-endian
  u64 count. Mixed schedules use the highest required version. The proof
  supplies no group keys, rule indices, checkpoints or acceptance flags.
  Older schedules retain their original encoding.
* The [browser SDK](../sdk/README.md#check-a-temporal-plan) uses
  `{ kind: "advanceSelective", ticks: 3n }` with the same Rust verifier.
  The public schedule fixes the mode and elapsed time.
* The [adaptive limits](REFINEMENT.md) still apply. Switching replay
  modes or advancing after an admission starts a new window from the
  committed history. A trial starts at depth one or the deepest successful
  depth in the window, then doubles up to the available 64 ticks. All
  attempts share the same work budget. An already imprecise checkpoint
  can still cause a safe release to be withheld. Selection adds work if
  most groups need replay, and resource caps can affect which proofs fit.

## Measurements and reproduction

Run from the repository root.

```sh
cargo test --locked --manifest-path compiler/Cargo.toml --test selective_probability --test adaptive_probability --test probability_compression -- --nocapture
cargo test --locked --manifest-path proof/Cargo.toml selective
cargo run --locked --release --manifest-path compiler/Cargo.toml --example selective_bench
```

The [benchmark](../compiler/examples/selective_bench.rs) alternates v4
and v5, warms up for two pairs and takes the median of 40 pairs. One
local Apple M5 Pro run used Rust 1.97.1 with identical machine modules.
Admission measures the final live call, including its machine check.
Full verification measures the entire portable schedule from epoch zero.
The model allows verified cycle skipping, so a billion ticks do not mean
a billion individually evaluated transitions.

| Question | Ticks | Admission v4 → v5 (ms) | Full verification v4 → v5 (ms) | Proof bytes each |
| --- | ---: | ---: | ---: | ---: |
| Signal | 3 | 1.258 → 0.932 | 1.910 → 1.564 | 2,929 |
| Signal | 1,000,000,000 | 3.085 → 1.547 | 4.683 → 3.176 | 2,929 |
| Signal then equality | 1,000,000,000 | 3.982 → 2.540 | 8.802 → 6.052 | 3,337 |

In the long single-question case the final admission used 411,232
temporal work units with v4 and 207,736 with v5. Two historical tables
were reused. These units count pair checks, generated fields and
projection work. They exclude the standalone machine certificate and
are distinct from elapsed time. Proof sizes exclude the trusted request
and Wasm modules.

Both modes agreed with the closed form at 64 selected boundaries and
with the finite path oracle in 230 cases. A further 36 comparisons with
exact transport exercised a later robust rule on a derived target.
Tests also cover colliding keys, box splits, a stricter coalition,
reversed release order, stale inputs and a lossy checkpoint. These are
synthetic cases and do not establish a universal speedup or completeness.
