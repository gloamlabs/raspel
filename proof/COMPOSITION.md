# Composing verified disclosures

Two certificates may each be valid while their joint disclosure is forbidden. The receiver needs to remember which possible inputs the observer can still distinguish. It can discard the programs, intermediate calculations, answer values and proof trees after verifying them.

For RSPP v2 and RSPA v1 see [composing probability certificates](MEASURED-COMPOSITION.md). This page describes deterministic RSPP v1 programs over the **same policy, subjects and fixed input values**. No actual private values enter the analysis. The independent verifier remains the only Rust dependency of the recipient.

## Reproduce the fee experiment

From the repository root, generate two independent artifacts.

```sh
out=$(mktemp -d)
cargo build --locked --manifest-path compiler/Cargo.toml
for name in first second; do
  compiler/target/debug/raspelc certify examples/fees/fees.rpl \
    "examples/fees/$name.ras" -o "$out/$name"
done
```

The recipient can run the [demo](examples/fees.rs) offline with only the verifier crate, trusted sources and two bundles.

```sh
cargo run --offline --locked --manifest-path proof/Cargo.toml \
  --example fees -- examples/fees "$out/first" "$out/second"
```

```text
VERIFIED first.ras | 2 legal regions
1,000 repeats | unchanged 249-byte checkpoint
VERIFIED second.ras | 2 legal regions
DENIED joint release | support violation
```

On balances 0–10,000 the first quote partitions the inputs at 5,100 cents. The second quote cuts at 5,101. The common refinement contains a singleton at 5,100. The policy requires at least two balances per observable outcome. The receiver rejects the second quote regardless of the actual first answer. The demo drops the in-memory summaries before verifying the second artifact.

## The composition law

Fix a legal input domain $D$. For each observer or declared coalition $s$, let $K_s$ denote prior knowledge and $T_{s,H}$ the observable transcript of history $H$, including conditional presence and padded payloads. An observer cannot distinguish $x$ and $y$ precisely when

$$
x \sim_{s,H} y \quad\Longleftrightarrow\quad
K_s(x)=K_s(y)\ \land\ T_{s,H}(x)=T_{s,H}(y).
$$

Concatenating histories $H$ and $J$ gives

$$
\sim_{s,HJ}\ =\ \sim_{s,H}\ \cap\ \sim_{s,J}.
$$

**Proof.** Two concatenated tuples are equal exactly when both corresponding parts are equal. Both operands use the same baseline. Intersecting their relations therefore gives exactly the equality relation of the joint view. If two histories induce the same relation, intersecting with any future relation preserves equality. This makes a partition sufficient for every future check in this model.

Intersection is associative, commutative and idempotent at the level of distinctions. The host still executes releases in their intended order. Different decompositions into boxes may have different resource costs. A resource limit can stop a computation even when its mathematical result is safe.

### Which proofs carry forward?

| Obligation | Reason |
| --- | --- |
| Arithmetic safety and exact Wasm binding | Each verified module evaluates independently on the same inputs. The composition adds no executable instructions. |
| Authority | If two inputs agree on prior knowledge and permissions, each verified trace agrees, hence so does the joint trace. |
| Bit budget | Recount the distinct joint labels within each prior-knowledge class. Two identical answers can cost the same as one. |
| Minimum support | For each joint class, count distinct possible target values. A small intersection may violate the floor. |
| Preservation | Compare the joint target image with the original baseline image. The joint image is a subset, so equal finite cardinality proves equality. |

The verifier tracks each coalition separately. A coalition can learn more than its members individually. A scope without support rules can skip partition storage when its bit budget is unlimited, covers all input bits left after fixing explicitly known raw inputs, or is zero. In the zero-bit case each independently verified trace is already determined by prior knowledge.

## Rust API

```rust
use raspel_proof::Summary;

let a = Summary::verify(policy, source_a, wasm_a, proof_a)?;
let b = Summary::verify(policy, source_b, wasm_b, proof_b)?;
let joint = a.compose(&b)?;
```

Each call to `Summary::verify` independently checks the policy, expected source, executable and certificate. Both operands are opaque. `compose` takes only those summaries, reads no historical sources and leaves both operands untouched on failure. The result can be composed again, including with another multi-program summary.

For persistent admission, verify the candidate first. Under one serialized transaction read the current checkpoint, check the join, write the replacement and commit. Only then may the host release an answer from the exact verified module.

```rust
// First disclosure only. Insert with create-only semantics.
let first_frame = a.snapshot("wallet")?;

// Subsequent transaction, using the latest frame from trusted storage.
let joint = b.after_trusted_snapshot("wallet", &current_frame)?;
let replacement = joint.snapshot("wallet")?;
```

Never initialize on missing data during admission. Treat all errors as refusals. A failure after commit may charge an unused release. A failure before commit must never authorize execution. The [browser SDK](../sdk/README.md#compose-certified-modules) implements this transaction.

## Representation and costs

1. During verification, collect legal boxes from the new certificate. A structural certificate can leave outputs varying on one box. In that case refine only the new program until the tracked prior-knowledge keys, transcript keys and derived targets are constant. Raw targets retain their exact intervals.
2. Intern equal transcript tuples into local integer labels. One label belongs to one scope in one operand. Equal numbers from different operands have no shared meaning.
3. Intersect each overlapping pair of boxes. Intern the pair of labels for each scope. Retain the new operand's baseline and derived facts, which depend only on the pinned policy and input. Project raw targets from the **intersection**. Merge overlapping projections before counting distinct values.
4. Coalesce adjacent boxes only if every other dimension, label, prior key and derived target fact agrees. Renumber labels by first appearance in spatial order. A repeated question creates no new distinction.

The checkpoint format begins with `RSPH` and version byte 1. A length-prefixed UTF-8 ID and policy precede a box count. Each box stores two signed 64-bit endpoints per input and a 32-bit class label per tracked scope. Counts and lengths are unsigned 32-bit words. All integers are little-endian. The fee checkpoint contains 186 policy bytes, six ID bytes, 17 framing bytes and two 20-byte boxes.

For $m$ saved boxes and $n$ candidate boxes, a single input uses a sorted sweep with $O(m+n)$ overlap discovery. Multiple inputs use bounded pairwise intersection. Sorting, grouping, checking coverage and counting distinct target values have additional costs. Work depends on the representation of cumulative knowledge and the next certificate. The number of historical programs is absent from the algorithm. There is no universal constant-space guarantee.

Limits include 4,096 boxes, a 131,072-field storage budget, 4 million units of candidate refinement work, 4,194,304 multidimensional box pairs, a 1 MiB checkpoint and a 512-byte session ID. Standalone verification can succeed while composition exceeds a limit. Refuse in that case. Never weaken the policy, discard a distinction or start a fresh history.

## Trust boundary

A checkpoint is a **trusted local record**. It is insufficient evidence for a recipient who never verified the prefix. The verifier checks the session ID, policy, framing, class numbering, disjointness and exact domain coverage on recovery. These checks cannot detect all label substitutions, rollback to an older valid state, deliberate forks or a host omitting earlier releases. Protect freshness and integrity separately. Never accept a checkpoint from an untrusted module producer.

The optional [native continuity crate](../continuity/README.md) keeps encrypted checkpoints at independent witnesses. It requires an external source of freshness and blocks execution on disagreement.

The host pins subjects, policy, program and input identity, serializes updates, and controls actual routing. Changing data, secret-dependent program selection, timing, cross-device synchronization and randomized output mechanisms require additional models. This argument concerns modeled deterministic answers only. The implementation has tests and has not been mechanically proved or independently audited.
