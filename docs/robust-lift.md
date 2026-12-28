# Lift under uncertainty about the weights

The Rust and Python finite checkers accept `max_lift_robust <target> <limit> <epsilon>`
in an observer or coalition with explicit positive world weights. Use an integer
or fraction at least one for the limit. Epsilon is in [0, 1) and accepts decimal
or fractional notation. Both comparisons are exact. For a distribution over input expressions, use the
[Rust symbolic lift checker](symbolic-lift.md).

For example, run the [independent bits example](../examples/robust_lift.rsp).

```sh
session=$(mktemp -d)
python3 raspel.py init examples/robust_lift.rsp "$session/demo.sqlite"
python3 raspel.py step "$session/demo.sqlite" signal reader
```

The declared lift is 1. The robust check denies the step. With epsilon 1/2,
a contaminant placing 1/9 on a and 8/9 on d changes the weights from
(1,2,2,4) to proportional weights (2,2,2,12). Seeing signal 0 raises the
probability of secret 0 from 2/9 to 1/2, a lift of 9/4. Every single-world
contaminant gives a maximum of only 2. The Python checker reports a violating lift.
It need not be the maximum.

## Running a weighted session in Rust

From the repository root, build the CLI and try these two sequences. Each
command ends in a deliberate denial with exit code 1.

```sh
cargo build --locked --manifest-path compiler/Cargo.toml
compiler/target/debug/raspelc weighted examples/robust_lift.rsp signal reader
compiler/target/debug/raspelc weighted examples/noisy.rsp first meter first meter second display
```

Each pair names a declared view and an individual recipient. The first
command denies step 1. The second passes steps 1 and 2 because repetition
adds no distinction. The pooled history of meter and display violates the
coalition's ordinary lift limit on step 3. Invalid input returns code 2.
The CLI reports step decisions without printing witness worlds or labels.

The [Rust API](../compiler/src/weighted/mod.rs) also accepts multiple
recipients in a single atomic proposal. Keep one session for the full
lifetime of the modeled history and release only on `Ok(Verdict::Verified)`.

```rust
use raspel::api::{Verdict, WeightedSession};

let mut history = WeightedSession::new(&policy_text)?;
let decision = history.admit("signal", &["reader"])?;
assert_eq!(decision, Verdict::Denied);
```

A trusted host can also call `history.admit_column(&labels, &["reader"])`.
Supply one computed observation per world in declaration order. For example,
`[Some(0), Some(0), None, None]` reveals exactly the same partition as
`signal` in the four-world example. The constant message can still disclose
a fact through silence. The host must model the entire observable result
and enforce delivery. The checker cannot detect omitted observations.

Each scope retains its original baseline and one current partition. For a
coalition, refine its partition once whenever any member receives the view.
Every changed partition must pass authority, budget, preservation, retention
and all declared lift rules before committing any update. The number of
stored partition entries depends on worlds and scopes, independent of the
number of steps.

A new process or session starts from the baseline. This mode checks columns
over a trusted fixed table. It has no durable storage, symbolic
probability inference or delivery mechanism. Use the Python SQLite checker
for history across invocations. Only include outcomes represented in the
table and model any observable absence as a distinct label.

## Exact threshold decision

Let P be the normalized weights and Q any probability distribution over the
declared worlds. Check every distribution (1−ε)P + εQ. With total weight T,
this is equivalent to adding mass E = Tε/(1−ε) in any proportions before
normalizing. E is global, even when an observer knows the baseline.

Fix a baseline cell of mass B. Within it let H be the mass of one cumulative
transcript, S the mass of one target value and A their joint mass. Only
nonempty intersections can violate the limit. If the events cover the cell,
then HS − BA = (H−A)(S−A) ≥ 0 under every reweighting, so lift is at most 1.

Otherwise, transfer any added mass outside the baseline into the part of the
cell in neither event. This increases B alone. Transfer any added mass in
H alone to the intersection. H stays fixed and A/S can only increase.
The symmetric move works for S alone. Thus it suffices to place x in the
intersection and E−x in neither. These moves are feasible on the declared
support, and each pair can be checked separately since one violation suffices.

For a limit L the decision reduces to testing whether

    L(H+x)(S+x) − (B+E)(A+x) ≥ 0

throughout [0,E]. The quadratic is convex. Its minimum occurs at
((B+E)/L − H − S)/2 clipped to this interval. Equality passes. This gives
one rational test per occupied pair, including possible interior violations.
At ε = 0 the decision agrees with ordinary lift. The bound concerns cumulative
observations of the modeled worlds. It does not cover unmodeled worlds.

## Integer implementation

For ε = p/q, multiply the original masses by q−p and set E = pT, where T
is the original total. This preserves all probability ratios. For a limit
n/d, define F(x) = n(H+x)(S+x) − d(B+E)(A+x) using these scaled masses.
Let D = d(B+E) − n(H+S). Then F(x) = F(0) − Dx + nx².

* If D ≤ 0, the minimum is at zero.
* If D ≥ 2nE, the minimum is at E.
* Otherwise the minimum is at D/(2n). Check 4nF(0) ≥ D² exactly.

The [Rust kernel](../compiler/src/weighted/lift.rs) uses arbitrary-precision
integers throughout. It groups occupied cells in one pass per target and
checks each pair once. A separate test maximizes the ratio directly and
compares the two decisions on 10,500 small cell configurations.
[Sequence tests](../tests/test_weighted.py) compare Rust and Python over
128 seeded models with known baselines, repeated observations and coalitions.

Thanks to [Cyril](https://github.com/gloamlabs/raspel/pull/22) for proposing
the policy and contamination model.

## Checking measured metadata across releases

Use `weighted-trace` when a host computes observable labels, such as a
request length paired with a response length. Each input line has one
individual observer followed by exactly one whitespace-free label per
world, in declaration order. Model silence explicitly with a distinct
label. Keep equal labels exactly where the observations are indistinguishable
to the observer. The checker uses one in-memory weighted session for the
whole stream, including affected coalitions.

For example, consider four equally likely worlds with two visits. The
sensitive fact is whether the request size changes.

```sh
tmp=$(mktemp -d)
cat >"$tmp/size.rsp" <<'POLICY'
worlds       ss sl ls ll
weights      1  1  1  1
view change  0  1  1  0
view sizes   a  b  c  d
observer server budget 2
  allow sizes
  max_lift change 1
POLICY
printf '%s\n' 'server S S L L' 'server S L S L' |
  compiler/target/release/raspelc weighted-trace "$tmp/size.rsp"
```

Either visit alone leaves the probability of change at one half. Together
the two sizes determine it, so the second step is denied. Two constant
columns pass. This checks only the modeled observations and weights.
Include timing, retries or other distinguishable events in the labels
when they matter. Do not supply observations from just one actual user.

The command prints step decisions without the labels. It exits with 0
on success, 1 at the first denial and 2 on invalid input. A new invocation
starts a new history. To gate a running application, keep a live
`WeightedSession` and check proposed metadata before sending it.
