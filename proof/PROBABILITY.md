# Proof-carrying symbolic probability

Suppose a shop learns which half of the range contains a balance.
Under a uniform prior, the probability of each remaining value doubles.
If half the prior can be replaced by an arbitrary distribution over legal
balances, the observed half may have probability as low as one quarter.
The worst lift for an exact balance is then four. A recipient can check
this bound for all $2^{63}$ nonnegative signed balances without seeing
the actual balance or trusting the producer's calculations.

## Run the browser demo

Use stable Rust with the Wasm target, Node and npm, and Python 3.
From the repository root run

```sh
rustup target add wasm32-unknown-unknown
(cd sdk && npm ci --ignore-scripts)
out=$(mktemp -d)/demo
./examples/lift/browser/build.sh "$out"
python3 -m http.server 8765 --bind 127.0.0.1 --directory "$out"
```

Open [the local demo](http://127.0.0.1:8765). Verify both examples.
Try the stricter policy. The demo edits the trusted limit and the matching
certificate header together, so a byte comparison alone would accept it.
The arithmetic check rejects it. Truncating the tree also fails. Select **Two quotes** for the
[compositional probability experiment](MEASURED-COMPOSITION.md).

| Profile | Input model | Example artifact | What success gives the caller |
| --- | --- | --- | --- |
| RSPP v2 | Signed machine integers and booleans, uniform or positive integer density | 346-byte proof and 121-byte Wasm for the balance | An exact checked module |
| RSPA v1 | Nonnegative mathematical counts with the telescoping prior and fair booleans | 338-byte proof for the threshold at 999,999 | An analysis result only |

These sizes include the expected policy and program in the proof. The reusable
verifier is a separate download. The demo raises the deliberately failing
[tail limit](../examples/lift/tail.rpl) from 1,999,999 to its inclusive bound
of 2,000,000. The example executes only a synthetic balance.

## Produce and verify

```sh
p=examples/lift
out=$(mktemp -d)
cargo run --locked --manifest-path compiler/Cargo.toml -- \
  certify --lift "$p/balance.rpl" "$p/balance.ras" -o "$out/balance"
cargo run --locked --manifest-path proof/Cargo.toml -- \
  "$p/balance.rpl" "$p/balance.ras" "$out/balance/program.wasm" "$out/balance/program.rproof"

sed 's/1999999/2000000/' "$p/tail.rpl" > "$out/tail.rpl"
cargo run --locked --manifest-path compiler/Cargo.toml -- \
  certify --analysis "$out/tail.rpl" "$p/tail.ras" -o "$out/count"
cargo run --locked --manifest-path proof/Cargo.toml -- \
  --analysis "$out/tail.rpl" "$p/tail.ras" "$out/count/program.rproof"
```

In Rust, producers call `raspel::api::certify_lift` or `certify_analysis`.
Recipients call `raspel_proof::verify` or `verify_analysis`.
In a [browser host](../sdk/README.md#verify-symbolic-probability), select the
profile using the application's expected policy. Use the two paths separately.

```ts
import { verifiedModule, verifyLiftAnalysis } from "@raspel/browser/proof"

// Machine program. Instantiate only the returned module.
const checked = await verifiedModule(balancePolicy, balanceSource, wasm, balanceProof)
const instance = await WebAssembly.instantiate(checked)

// Independent analysis. No module, execution or private input.
await verifyLiftAnalysis(countPolicy, countSource, countProof)
```

## What the recipient proves

The certificate carries a version, length-prefixed policy and source bytes,
and a [binary split tree](README.md). Each internal node partitions a box
into two disjoint children that exhaust it. A leaf must establish exclusion
or resolve all relevant facts. The checker starts from the whole domain,
rejects missing children and trailing data, and rechecks arithmetic,
authority, budgets and support. For executable proofs it reconstructs
canonical Wasm and compares every byte. A successful worker compiles the
same byte snapshot it checked.

The [independent verifier](src/probability.rs) derives all probabilities.
It groups legal leaves by baseline knowledge and complete transcript,
including pooled observations and silence. A raw integer target can span
many values. The verifier splits its projection at all leaf boundaries
and adds contributions of overlapping projections before checking any
individual value. Counting each leaf as a distinct secret would be wrong.

For a fixed baseline and possible target value, let $B$ be baseline mass,
$H$ the mass in a particular transcript within that baseline, $S$ the mass
of that target in the baseline, and $A$ their intersection. Nominal lift
is $BA/(HS)$. For the [contamination model](../docs/symbolic-lift.md)
the total legal mass $T$ permits extra mass
$E=T\\varepsilon/(1-\\varepsilon)$. This budget is global even when the
baseline is rare.

If $H$ and $S$ cover the baseline, lift is at most one under any reweighting.
Otherwise extra mass can be placed in the intersection or outside both
events within the baseline. Moving any extra mass from just one event to
the latter region cannot decrease lift. For a nonempty intersection the
maximum therefore equals

$$
\\max_{A\\le y\\le A+E}
\\frac{(B+E)y}{(H-A+y)(S-A+y)}.
$$

Put $u=H-A$ and $v=S-A$. The derivative has the sign of $uv-y^2$.
Check the nearest endpoint if the turning point is outside the interval.
Inside, the maximum is $(B+E)/(u+v+2\\sqrt{uv})$. For a bound $n/d$,
accept if $r=d(B+E)-n(u+v)\\le0$ or $r^2\\le4n^2uv$.
This avoids rounding or taking a numerical square root. The producer
uses a separate quadratic slack calculation.

For [unbounded counts](src/probability/tail.rs) the verifier reconstructs
intervals at literal thresholds and their successors. The mass of $[l,h)$
is $1/(l+1)-1/(h+1)$, with zero survival at infinity. Only comparisons
against literals are supported for counts. Observations are Boolean.
For a raw count target the point mass is $1/((k+1)(k+2))$. For each fixed
extra intersection mass, the cross-multiplied bound is affine in this
point mass because both $S$ and $A$ scale with it. Checking both extremes
suffices, including the limiting value zero on the last interval.
The infinite tail is never discarded.

## Trust and limits

* Pin the verifier, worker, policy and expected source independently of the
  artifact. The demo serves them together for convenience. The verifier
  uses Rust and locked bigint dependencies. It needs no solver or compiler.
* A proof covers **one complete program**. Two separately valid disclosures
  can violate a joint limit. Include all related disclosures in one trace
  or [compose verified probability summaries](MEASURED-COMPOSITION.md) from
  the first release.
* The trusted host must protect inputs and route only permitted outputs.
  A proof exposes its policy and source. It provides no publisher identity,
  proof of remote execution, side-channel guarantee or evidence that the
  chosen prior matches reality.
* Source files are limited to 32 KiB each and artifacts to 128 KiB each.
  The checker caps tree size, probability storage, arithmetic scale and
  projection work. Unsupported syntax, exhausted budgets, worker timeout
  and malformed input must block release. Rejection can mean incomplete
  verification. Never use unchecked Wasm as a fallback.
