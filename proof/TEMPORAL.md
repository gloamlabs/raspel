# Proof-carrying temporal probability

A shop asked yesterday if the wallet held at least 2. Overnight the balance
may have changed. Both the old answer and the update model affect what
the shop can learn today. A bound on today's answer alone misses that
connection.

RSPT carries a fixed schedule of independently checked [machine
certificates](PROBABILITY.md) and silent updates. The Rust verifier checks
**every prefix against every epoch in that prefix**. It receives no actual
balances. The host supplies the expected policy, programs, update model
and order independently of the bundle.

## Two days, one wallet

Run the [producer](../compiler/examples/temporal.rs) and the
[standalone recipient](examples/temporal.rs) from the repository root.

```sh
./examples/lift/temporal/demo.sh
```

The [policy](../examples/lift/temporal/wallet.rpl) starts uniformly on
balances 0 through 5. Each balance below 5 stays put or increases by 1,
each with probability 1/2. At 5 it stays put. Multiplying probabilities
by 12 gives these integer weights.

| Yesterday ↓ / today → | 0 | 1 | 2 | 3 | 4 | 5 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 0 | 1 | 1 | | | | |
| 1 | | 1 | 1 | | | |
| 2 | | | 1 | 1 | | |
| 3 | | | | 1 | 1 | |
| 4 | | | | | 1 | 1 |
| 5 | | | | | | 2 |

The policy permits a probability increase of at most $16/3$ for any
exact balance. Up to one quarter of the path prior may be replaced by
an arbitrary distribution over legal paths.

* **Ask about 4 today.** Yes at 2 followed by no at 4 permits $2→2$,
  $2→3$ and $3→3$. This is the smallest answer class, with nominal
  probability $3/12$. Its probability stays at least $3/16$ under
  contamination. Lift is bounded by the reciprocal, $16/3$. Equality
  is attainable for yesterday's balance 2 by moving the extra mass
  outside this class. The inclusive bound passes.
* **Ask about 3 today.** Yes at 2 followed by no at 3 forces $2→2$.
  The posterior for balance 2 is one on both days. Each day's nominal
  marginal for 2 is $1/6$ and can fall to $1/8$. The worst lift is 8.
  The other answer classes have nominal mass at least $1/3$ and lift
  at most 4. The verifier blocks this plan regardless of the actual path.

The native example first verifies the safe plan. It then checks a third
question about 3 against the retained history and refuses it. The browser
lets you compare the two alternatives from the same starting point.

## From prior to paths

Let $D$ be the legal input domain. The policy's positive integer density
$w$ applies at epoch zero. Uniform input gives $w(x)=1$. A public Markov
kernel $K$ specifies the conditional law of the next input. The nominal
law on a path of length $t+1$ is

$$
P_t(x_{0:t}) = \\frac{w(x_0)}{\\sum_{z \\in D} w(z)}
                 \\prod_{j=0}^{t-1} K(x_j,x_{j+1}).
$$

Each kernel row sums to one. Marginalizing the last state therefore
recovers the previous path law. Counting legal extensions uniformly
would bias earlier states toward those with more successors. Reapplying
$w$ after every update would also change the model.

Fix an observer or coalition, its initial knowledge $B$, cumulative
transcript $H_t$ and a protected target $f$. At **each** $i \\le t$ check

$$
\\frac{Q(f(X_i)=v \\mid B,H_t)}{Q(f(X_i)=v \\mid B)} \\le L
$$

for all inhabited values and observations. The comparison uses the
marginal for time $i$, conditioned on baseline knowledge, before any
answers. Each robust rule quantifies over $Q=(1-\\varepsilon)P_t+
\\varepsilon R$ for any distribution $R$ supported on the legal paths.
This is one global allowance on the whole path. Independent per-update
uncertainty or arbitrary drift outside that model requires different bounds.

A silent update introduces a new target. If an old public signal becomes
today's secret, the update itself can fail. Conversely, today's signal
may reveal yesterday's secret even when today's secret is a fresh,
independent value. Both directions have regression tests.

## Sufficient statistics

For each epoch $i$ retain the joint weights of the protected state $X_i$,
current state $X_t$ and transcript labels $h$. Initial knowledge stays
constant along legal edges. For a transition with integer branch weights
$q(x,y)$ summing to $d$, the unnormalized update is

$$
M_{i,t+1}(u,y,h) = \\sum_x M_{i,t}(u,x,h) q(x,y).
$$

Create the new current table by marginalizing over the old coordinate
and pairing $y$ with itself. For a release $g$, replace each scope's
label $h$ with the pair $(h,g(x))$, including presence and masked payload.
The two operations preserve the joint marginals by induction. Future
updates depend only on the current state, and each policy question uses
one epoch at a time. These are precisely the assumptions allowing paths
with identical remaining facts to be summed.

The [Rust implementation](src/compose/temporal.rs) stores weighted pairs
of translated boxes. An intersection with a current box cuts the
historical box at the same offsets. Counting each box independently as a
secret would lose overlapping projections. The verifier integrates the
per-point weights over the historical axes and reuses the
[exact robust calculation](PROBABILITY.md#what-the-recipient-proves).
It checks mass conservation, lifetime budgets, support and all lift rules
before changing the revision. Rejection leaves the old tables intact.

## Bounded memory across long histories

An epoch creates an obligation to protect a past value against every
future transcript. Two epochs can share storage when answering all
those questions will stay equivalent. This lets a session retain a
**set of distinct joint tables** and mark one as current. Age alone
never permits removal.

For an integer table $M$ let $N(M)$ divide its weights by their greatest
common divisor. Keys include the current box, historical box, baseline
and derived facts, and all scope labels. Equality is exact, including
the weights. Two tables with the same support can have different lift.

**Why sharing works.** Positive rescaling preserves the normalized
joint law, legal support, budgets and every robust lift comparison.
The contaminating distribution may place its mass on the same supported
events before and after rescaling. Both transport and release refinement
are homogeneous. If $M'=cM$ for $c>0$, then for either operation $T$,

$$
N(T(M')) = N(cT(M)) = N(T(M)).
$$

Local label assignment depends only on the ordered keys and the next
release. Hence equal representatives stay equal under any allowed
continuation, by induction. Each rule checks a single epoch at a time,
so duplicate checks contribute the same Boolean result. The distinguished
current representative also generates the next current table, even if
some historical epochs share it. The verifier checks each table's mass
against its own predecessor **before** removing a common factor.

**Skipping silent cycles.** Let $F$ be one checked tick on the sorted
set and its current representative. Suppose $F^a(S)=F^{a+p}(S)$ for
$p>0$ and all intervening ticks passed. Under the pinned kernel and rules,
the next $p$ checks repeat. The verifier uses Brent's cycle detection
with one saved state, skips complete verified periods and evaluates the
remaining tail. No prover supplies a period. Equality compares the full
state, including correlations with the past. A release ends the run.
Logical epoch and revision advance by the requested count with checked
u64 arithmetic. A rejected run leaves both counters and all tables intact.

### Reproduce the long run

```sh
cargo run --locked --manifest-path compiler/Cargo.toml --example bounded_temporal
```

With an independently refreshed fair bit and a constant transcript, the
[example](../compiler/examples/bounded_temporal.rs) verifies one billion
ticks in a 254-byte RSPT v2 proof, excluding the Wasm module and trusted
request. Every past bit has the same four equally likely pairs with the
current bit. The current table has two diagonal pairs. Six rows suffice
even at tick one billion. The old representation used 254 rows at tick 63.

In the [interactive rotation demo](../sdk/README.md#check-a-temporal-plan),
a private counter cycles through six values. Two identical threshold
releases six billion ticks apart fit the policy. One extra tick makes
two negative answers identify the initial value 0. This exercises the
remainder after a cycle skip.

A different [regression test](../compiler/tests/temporal_probability.rs)
starts with independent bits $(a,b)$ and repeatedly applies
$(a,b) \\mapsto (a \\lor b,0)$. Only the original $b$ is uncertain.
The signal $a$ at tick one billion can still expose it. The verifier
rejects that release even though every later secret is constant.

**Where the optimization stops.** A bit with a small positive flip
probability $q<1/2$ has correlation $(1-2q)^k$ with its value $k$ ticks
ago under the uniform stationary law. These joint tables are all distinct.
This method keeps each one until a resource limit blocks the operation.
There is no rounding, sliding window or general constant-size exact
representation promised for arbitrary kernels.

[Certified conservative compression](COMPRESSION.md) extends the exact
method to some nonrepeating histories. It keeps a segment of possible
joint laws and checks both endpoints. An opt-in release can be refused
even when the exact distribution would pass. [Adaptive precision](REFINEMENT.md)
can tighten that bound while preserving all earlier obligations.

## Contract and wire format

* Pin disjoint inclusive source boxes covering the legal domain exactly.
  Use policy input order, with Booleans represented by 0 and 1. Each
  branch adds a signed 64-bit offset per input. All branch weights are
  positive and all rows share one positive 32-bit sum. Duplicate images
  add mass. The [kernel checker](src/compose/temporal/kernel.rs) rejects
  overflow, holes, overlaps, illegal destinations and changes to any
  declared baseline fact.
* The producer calls `raspel::api::certify_temporal`. The recipient calls
  `raspel_proof::verify_temporal` with its own expected inputs, the exact
  Wasm modules in release order and the proof. Every standalone RSPP v2
  proof must also pass under the initial policy. This can conservatively
  reject a release that would pass only under a later distribution.
* The [wire format](src/plan.rs) starts with ASCII `RSPT` and a version byte.
  Integers are little-endian. A u32 row count precedes each row's u8 axis
  count, i64 endpoint pairs, u32 branch count and branches of u32 weight
  followed by one i64 offset per axis. Version 1 retains the u8 record
  count for up to 64 ordinary records. Version 2 covers longer schedules
  or `AdvanceBy` runs. `AdvanceCompressed` selects at least version 3.
  `AdvanceAdaptive` selects at least version 4. `AdvanceSelective` selects
  version 5. Versions 2 through 5 use a u32 record count. Record 5 carries
  a positive u64 tick count and enables [selective replay](SELECTIVE.md).
  Record 4 carries a positive u64 tick count and enables bounded adaptive
  refinement. Record 3 carries a positive u64 tick
  count and permits certified conservative compression during that run.
  Record 0 advances once. Record 2 carries a u64 count of at least two
  silent ticks. Record 1 carries a u32 length and an RSPP v2 proof binding
  the policy, program and exact module. The verifier rejects trailing
  data, missing modules and a schedule that starts with an update.
* The returned Rust session represents the proposed final prefix.
  Alternatively use `TemporalSession::start`, then `advance`, `advance_by` or
  `admit` with the expected revision. Each checks the revision before
  mutating the in-memory session. `permits_update` can check a concrete
  old/new pair locally. It establishes membership only. The caller must
  implement the declared sampling process and keep outcomes private.
* The [browser API](../sdk/README.md#check-a-temporal-plan) is a stateless
  preflight. The worker never executes the plan or returns a module.
  Rechecking a bundle starts at epoch zero. An external verifier must
  have the entire expected prefix. Live Rust admission reuses its tables.

## Limits

The model covers a fixed, public, nonadaptive schedule and a single
time-homogeneous kernel over machine inputs. Independent claims about
each epoch do not bound a function across epochs such as a balance delta.
Unbounded-count certificates, externally observed branches, hidden
history-dependent transitions and timing channels are outside this profile.
A real event that has already happened cannot be undone by a refusal.
Check modeled updates before committing them and block further disclosure
if the actual state leaves the model.

A plan allows 4,096 records and a 1 MiB proof. Kernel limits include
1,024 rows and 4,096 branches. A live call or a whole portable plan may
evaluate up to 4,096 actual ticks. Tick and release refinements share
64 million units for pair checks, generated fields and projections. Skipped periods
cost no evaluated ticks. Each transition also caps rows per table at
4,096, normalized weights at 4,096 bits and table storage at 131,072
field units including integer limbs. Duplicate row contributions charge
additional limb storage and the full work of generating each contribution. These limits measure work and storage units.
Process memory also includes allocation and temporary state. A session
can continue across calls while its representation fits and its counters
have room. Failure blocks admission.

A verified plan establishes model safety only. Execution, freshness and
honest sampling remain host responsibilities. The host must enforce module
identity, epoch binding, transcript routing and durable, rollback-resistant
ordering. This in-memory implementation has no automatic recovery or
witness integration.

[Tests](../compiler/tests/temporal_probability.rs) compare symbolic
admission with weighted enumeration of small complete path spaces and
exercise tampered plans, pooling, silence, signed arithmetic and limits.
