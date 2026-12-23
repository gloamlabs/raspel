# Composing probability certificates

A shop asks whether a wallet can cover 49. Then it asks about 50.
With 100 possible integer balances from 0 to 99, a yes to the first
question leaves 51 possibilities. A no to the second leaves 50.
Hearing both identifies 49 exactly. The verifier must see that risk
before it learns which answer the wallet would give.

The [policy](../examples/lift/composition/balance.rpl) sets a lift limit
of 3 and allows up to one quarter of the uniform prior to be replaced by
an arbitrary distribution on legal balances. For an exact balance in
an answer class of size $k$, the posterior-to-prior ratio is the reciprocal
of the class probability. Its maximum is $100/(0.75k)$ since the extra
mass can be placed entirely outside the class.

| Release | Smallest class | Worst lift | Decision |
| --- | ---: | ---: | --- |
| At least 49 | 49 | 400/147 | Allow |
| At least 50 | 50 | 8/3 | Allow |
| At least 49 twice | 49 | 400/147 | Allow |
| Both thresholds | 1 | 400/3 | Deny |

## Run the experiment

Use the [browser demo](PROBABILITY.md#run-the-browser-demo) and select
**Two quotes**. Each run creates a new synthetic subject. In a real
application the subject ID must stay fixed across all related releases.

For a native demonstration, run these commands from the repository root.

```sh
p=examples/lift/composition
out=$(mktemp -d)
cargo build --locked --manifest-path compiler/Cargo.toml
for k in 49 50; do
  compiler/target/debug/raspelc certify --lift "$p/balance.rpl" \
    "$p/quote-$k.ras" -o "$out/quote-$k"
done
cargo run --locked --manifest-path proof/Cargo.toml --example quotes -- "$p" "$out"
```

The [recipient](examples/quotes.rs) verifies the first bundle, repeats it
1,000 times, then drops that summary before reading the second bundle.
The 253-byte checkpoint is unchanged through all repetitions. Joining
the second quote fails with `lift limit exceeded`. The policy and expected
programs come from the trusted source directory. The bundles can come
from an untrusted compiler.

## What information must survive?

For fixed legal inputs $D$, a deterministic disclosure history $H$ induces
a partition for each observer or coalition $s$. Two inputs belong to the
same class when the observer sees the same transcript, including silent
releases. Baseline knowledge $K_s$ is supplied by the fixed policy.

Write $L_{s,H}$ for an arbitrary numbering of the transcript classes.
The joint label of a prior history and a new verified disclosure $Q$ is

$$
L_{s,HQ}(x) = \\operatorname{intern}(L_{s,H}(x), L_{s,Q}(x)).
$$

Equality of pairs holds exactly when the two histories agree separately.
Induction gives the same equivalence relation as recording every answer.
Consequently the operation is associative, commutative and idempotent
**up to equivalence of partitions** for fixed, nonadaptive programs.
Representations and resource use can differ. Admission still happens in
order and the host must commit each accepted step before release.

An answer histogram alone loses alignment. Two fair bits repeated twice
and two independent fair bits have identical one-step histograms. The first
history has two outcomes and the second has four. Keeping the input regions
that generate each class distinguishes these cases.

## Recovering exact probability

1. Verify each candidate once. Check the complete cover, source, policy,
   authority and all standalone bounds. RSPP v2 also checks the exact
   executable bytes. RSPA v1 carries only a count analysis.
2. Intersect old and new legal boxes. Intern paired labels separately
   per scope. Recover baseline classes, derived target values and density
   from the fresh verified candidate. A raw target projects from the
   intersection itself. Merge adjacent regions only when their other axes,
   labels and required facts agree.
3. Compute each resulting mass from the pinned prior. Uniform boxes use
   the product of axis widths. Positive density multiplies this by the
   common per-assignment weight. Counts use exact differences of survival
   probabilities. Never multiply two marginal probabilities of observations
   on the same inputs.
4. Recheck budgets and support, then group by baseline, joint transcript
   and target. For masses $B,H,S,A$ of the baseline, transcript, target
   and intersection, nominal lift is $BA/(HS)$. Use the
   [same exact worst-case calculation](PROBABILITY.md#what-the-recipient-proves)
   with one global contamination allowance for each rule. A repeat creates
   no new distinction and consumes no additional uncertainty allowance.

This is sufficient because each refined region has the correct transcript
class and the fresh policy determines all remaining facts. Adding its mass
to the corresponding events recovers the same four masses as checking one
combined trace. Raw target projections from different boxes can overlap.
The verifier sums every contribution to each individual target value.

### Infinite counts

Local threshold ranks can differ between programs. Before joining, convert
every count axis to an absolute interval. A finite boundary $k$ is stored
as $k-2^{63}$, so even the first count above the machine range has a
coordinate. The upper endpoint `i64::MAX` denotes infinity. After merging,
rebuild a common scale from the surviving boundaries. All count mass,
including the infinite final interval, participates in the check.

## API and trust boundary

```rust
let a = Summary::verify_lift(policy, source_a, wasm_a, proof_a)?;
let b = Summary::verify_lift(policy, source_b, wasm_b, proof_b)?;
let joint = a.compose(&b)?;

// Equivalently, recover the verified prefix from protected local state.
let frame = a.snapshot("wallet")?;
let recovered = b.after_trusted_snapshot("wallet", &frame)?;
```

Use `Summary::verify_analysis(policy, source, proof)` for count analyses
in Rust. The [browser session API](../sdk/README.md#compose-certified-modules)
supports executable certificates. Its unbounded-count API remains stateless.

The checkpoint uses the [same geometry and limits](COMPOSITION.md) with
a distinct version byte. Version 1 covers deterministic certificates,
2 measured machine programs and 3 unbounded analyses. It stores the ID,
policy, regions and labels. It omits the old programs and private values.
It is a **trusted checkpoint**. An independent party receiving only that
checkpoint cannot verify the history behind it. The host must protect
integrity, freshness and subject identity. IndexedDB serializes local
transactions but cannot stop an administrator from restoring an earlier copy.

The check assumes unchanged input values, a byte-identical policy, fixed
program selection and the modeled observations. It excludes timing,
cross-device coordination and side channels. Resource limits can reject
otherwise safe compositions. Any error blocks release and leaves the
previous summary intact. The [tests](../compiler/tests/probability_composition.rs)
cover exact boundaries, pair and triple disclosures, coalitions, overlapping
projections, infinite tails and checkpoint recovery.
