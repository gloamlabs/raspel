# Symbolic robust lift

A shop learns whether a balance is above a threshold. An auditor wants a bound
on how much this can increase the probability of **any exact balance**. A
single comparison can have two answers even when there are $2^{63}$ balances.
That difference is what makes a symbolic calculation useful.

## Run the examples

Build from the repository root. The checker runs locally in Rust without Z3.

```sh
cargo build --locked --manifest-path compiler/Cargo.toml
compiler/target/debug/raspelc lift examples/lift/balance.rpl examples/lift/balance.ras
compiler/target/debug/raspelc lift examples/lift/quadrants.rpl examples/lift/quadrants.ras
compiler/target/debug/raspelc lift examples/lift/tail.rpl examples/lift/tail.ras
```

| Policy | What the proof covers | Expected decision |
| --- | --- | --- |
| [Balance](../examples/lift/balance.rpl) | Every nonnegative signed 64-bit balance | PASS at 4, DENY at 3.99 |
| [Quadrants](../examples/lift/quadrants.rpl) | Two signed words, $2^{128}$ assignments | DENY at 2, PASS at 9/4 |
| [Tail](../examples/lift/tail.rpl) | All nonnegative integers, including the infinite upper tail | DENY at 1,999,999, PASS at 2,000,000 |

The files use the first limit in each row. Write 3.99 as `399/100`.
Exit codes are 0 for acceptance, 1 for denial, and 2 for errors or incomplete
proofs. The command checks each supplied program in order and stops at the
first failure. It never sends an observation.

## Specify the distribution

The trusted policy provides one measure and at least one lift rule. Both
observer and coalition rules take a scope name, an inclusive rational limit
of at least one and a target expression. A robust rule also takes an exact
fraction or decimal for $0 \le \varepsilon < 1$.

```text
input balance: Int;
assume balance >= 0;
measure uniform;
observer shop budget 1;
allow shop balance >= 4611686018427387904;
max_lift shop 2 of balance;
max_lift_robust shop 4 1/2 of balance;
```

* `measure uniform;` gives every legal machine assignment equal mass.
  Inputs are signed 64-bit integers or booleans.
* `measure density EXPR;` assigns each legal machine assignment a positive
  integer weight. A conditional weight can model correlation. The ordinary
  machine arithmetic checks also apply to this expression.
* `measure telescoping;` uses independent nonnegative mathematical integers
  with survival probability $P(X\ge k)=1/(k+1)$ for integer $k\ge0$, and
  independent fair booleans. This is one explicit prior for analysis only.
  Integer uses are restricted to comparisons against signed integer literals.
  Observations and deterministic policy views must be Boolean. A lift target
  can also be an individual integer input.

In every mode, condition on the legal domain defined by `assume` before
applying uncertainty. An empty domain is an error. Select the measure and
uncertainty to match the application. The guarantee depends on these choices.

## What the proof computes

Fix one baseline cell $B$, a cumulative transcript $H$ inside it and a
target value $s$. Write $S=B\cap\{target=s\}$ and $A=H\cap S$. For a
probability measure $P$, the increase in the probability of $s$ is

$$
\frac{P(s\mid H)}{P(s\mid B)} =
\frac{P(B)P(A)}{P(H)P(S)}.
$$

Only four masses enter the ratio. A proof may replace any group of
assignments sharing the relevant labels with its total mass. Any alternative
distribution over assignments induces a distribution over these groups.
Conversely, it can realize any distribution over inhabited groups by placing
each group's mass on one representative. Thus grouping preserves the full
set of possible lifts under contamination.

The [local verifier](../compiler/src/symbolic/local.rs) splits disjoint
rectangles until it proves eligibility, arithmetic safety and constant
observation keys. On a machine rectangle with weight $w$, the mass is
$w\prod_i (hi_i-lo_i+1)$. The
[mass calculation](../compiler/src/symbolic/local/lift.rs) sums disconnected
rectangles with equal keys. It includes guard presence and masked payloads.
A coalition uses its members' pooled baselines and observations.

### Protecting an exact integer

A raw machine integer target can vary inside a rectangle. On its axis,
each value receives the rectangle mass divided by the axis width. Project
the rectangle to that interval, add its contribution at the left edge and
remove it one past the right edge. The [interval sweep](../compiler/src/symbolic/local/lift/axis.rs)
sums overlapping projections separately for each baseline and transcript.
Between consecutive edges every individual value has identical masses
$S,A$. One check therefore covers all those labels. Adding their masses
together as if they were one target value would change the guarantee.

In the balance example, either answer halves the possibilities, doubling
the probability of each remaining balance. At $\varepsilon=1/2$, an
alternative distribution can put all its mass in the opposite half.
The observed half then has probability $1/4$, so the lift for a balance
inside it is exactly 4. No such half can have less mass under this model.

### Integrating an infinite tail

A uniform probability measure on all nonnegative integers is impossible.
For the telescoping measure,

$$
P(l \le X < u)=\frac{1}{l+1}-\frac{1}{u+1},\qquad
P(X\ge l)=\frac{1}{l+1}.
$$

Split at zero and at each nonnegative comparison literal and its successor.
Each comparison is constant on each piece. The compiler orders these
pieces and replaces literals with their ranks on a private copy of the
program. The last piece keeps its entire tail probability. New programs
can introduce new cuts, so the original graph is retained. Products of
the interval masses are exact after clearing common denominators.

In the tail example the rare answer has probability $1/1{,}000{,}000$.
With half the distribution uncertain it can have probability as low as
$1/2{,}000{,}000$. The checker evaluates the entire ray above the cut,
including values larger than the largest machine integer.

### Protecting the exact unbounded count

For a raw count target, the rank alone is insufficient. Individual values in
a rank interval have different prior probabilities. Let $w_k=1/((k+1)(k+2))$.
Between consecutive projection boundaries the other inputs contribute fixed
coefficients $a,s$, so the joint and target masses for count $k$ are $a w_k$
and $s w_k$. The baseline and transcript masses stay fixed.

For fixed added mass $E$, each candidate split $x$ of that mass gives the
threshold inequality

$$
L(H+x)(s w_k+x) - (B+E)(a w_k+x) \ge 0.
$$

For every $x$ this is affine in $w_k$. Checking the entire range of $x$ at
the largest and smallest point masses therefore covers each intermediate
value. On an infinite ray, the lower endpoint is the limit zero. A strict
violation there persists for sufficiently large finite counts by continuity.
The checker never divides by a zero-probability label. If the transcript
covers the whole baseline its lift is one. Otherwise, on a span containing
multiple counts, any mass outside the transcript cannot be confined to a
single one of those counts because the same coefficients apply throughout
the span. Singleton spans use the ordinary cell test.

### Checking all alternatives

The robust rule quantifies over $(1-\varepsilon)P+\varepsilon Q$ for every
distribution $Q$ on the legal inputs. The [shared threshold calculation](robust-lift.md#exact-threshold-decision)
tests both endpoint and interior possibilities by minimizing a quadratic.
The uncertainty budget is global, even for a rare baseline. The quadrants
example demonstrates why checking only single-point alternatives can miss
a violation.

## Embedding and limits

```rust
use raspel::api::{SymbolicLiftSession, Verdict};

let mut session = SymbolicLiftSession::new(&policy_text)?;
let decision = session.admit(&program_text)?;
if decision == Verdict::Verified {
    // The trusted host can now deliver the modeled observation.
}
```

The session rechecks accepted programs and the new candidate together.
A denial or error leaves history unchanged. Sessions are in memory and
are intended for fixed inputs. They do not provide durable enforcement.
Use [proof-carrying symbolic probability](../proof/PROBABILITY.md) to
independently check a complete program in Rust or in a browser. The
`certify --lift` mode binds machine programs to exact Wasm. The
`certify --analysis` mode covers the telescoping model only. The ordinary
runtime and deterministic certificate mode still reject measured policies.
This analysis cannot account for unmodeled side channels.

The [local proof limits](../compiler/src/symbolic/local.rs) still apply,
including 64 input variables and 16,384 visited boxes. These bounds count
dimensions and proof work. They do not bound the number of assignments in
an interval. The implementation also caps lift rules, stored mass entries,
projection work and the precision of the common scale for infinite axes.
A complex diagonal comparison or a release of every integer as a distinct
transcript may exhaust the proof budget. Unsupported cases return errors.
Only an explicit verified decision authorizes a step.

[Tests](../compiler/tests/symbolic_lift.rs) cover threshold equality, repeated
admissions, pooled observations, silence, overflows, unsupported formulas,
overlapping projections and a tail starting beyond the signed machine range.
