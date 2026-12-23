# Proof-carrying private computation

A recipient can check an exact WebAssembly module against an expected Raspel policy and the complete program before running it. The recipient builds this small Rust verifier independently. Exact probability arithmetic uses the locked `num-bigint` dependency. No Raspel compiler, solver, private input, signature or remote service participates in verification.

For [symbolic probability](PROBABILITY.md), use RSPP v2 for measured machine programs or RSPA v1 for analysis of unbounded counts. Both check one complete program. [Compose measured summaries](MEASURED-COMPOSITION.md) to check multiple programs over the same inputs. The rest of this document describes deterministic RSPP v1.

For multiple deterministic executions, [compose verified summaries](COMPOSITION.md) to check the cumulative disclosure without reopening old programs.

For changing machine inputs, see [proof-carrying temporal probability](TEMPORAL.md). RSPT checks every protected epoch. [Bounded history](TEMPORAL.md#bounded-memory-across-long-histories) shares equivalent obligations and verifies long runs of silent updates in v2 while retaining support for v1. [Certified conservative compression](COMPRESSION.md) adds opt-in v3 checks for changing correlations. [Adaptive precision](REFINEMENT.md) in v4 rechecks a bounded portion of the history when compression gives an overly broad lift bound. [Selective precision](SELECTIVE.md) in v5 replays groups implicated by a failed lift check and verifies the complete result before admission.

## Verify a fee quote

Run these commands from the repository root. The producer can run on a separate machine.

```sh
p=examples/fees
out=$(mktemp -d)/quote
cargo run --locked --manifest-path compiler/Cargo.toml -- \
  certify "$p/fees.rpl" "$p/first.ras" -o "$out"
```

The output directory must be new. Give the recipient `program.wasm` and `program.rproof`. The recipient supplies its own expected policy and source. Fetch the locked dependencies once. Subsequent builds can run offline from the `proof` directory alone.

```sh
cargo fetch --locked --manifest-path proof/Cargo.toml
cargo run --offline --locked --manifest-path proof/Cargo.toml -- \
  "$p/fees.rpl" "$p/first.ras" "$out/program.wasm" "$out/program.rproof"
```

Expect `VERIFIED | RSPP v1 | exact Wasm and complete trace` and exit status 0. Try substituting `second.ras` in the verification command. The same pair fails. Any mismatch, unsupported feature, error or incomplete check blocks execution.

For embedded use, pin the expected policy and source independently. Call `raspel_proof::verify(policy, source, &wasm, &proof)?` and instantiate the same immutable bytes. A CLI verdict applies only to the bytes that were read. Reopening a mutable file later can execute different bytes. The [browser integration](../sdk/README.md#verify-a-compiled-module) returns a compiled module from the checked snapshot.

### Why two individually verified modules can still leak

The [fee policy](../examples/fees/fees.rpl) requires two possible balances after each observation. With a fee of 100 cents the threshold is 5,100 cents. Raising the fee by one cent raises the threshold to 5,101. Either question alone is safe under this policy. The joint transcript yes then no identifies exactly 5,100. Try certifying the combined program.

```sh
cat > "$out/both.ras" <<'END'
input balance: Int;
reveal balance - 100 >= 5000 to shop;
reveal balance - 101 >= 5000 to shop;
END
cargo run --locked --manifest-path compiler/Cargo.toml -- \
  certify "$p/fees.rpl" "$out/both.ras" -o "$out/both"
```

Certification fails with a support violation. A certificate covers one complete fixed-input program. **Two separate certificates do not establish a joint guarantee.** Use [summary composition](COMPOSITION.md) or include all related disclosures in the expected trace. The verifier cannot detect a history that the host omits.

## What the verifier establishes

Let $P$ be a trusted policy, $S$ the expected program, $M$ the supplied module, and $C$ the untrusted certificate. The intended guarantee of `verify(P,S,M,C)` returning success is that the input domain is inhabited, all validation arithmetic is total on the raw typed inputs, all remaining arithmetic is total on legal inputs, the modeled observations satisfy $P$, and $M$ implements that exact source in the canonical execution profile.

This is a soundness argument for the design. The checker implementation has tests, without a mechanized correctness proof or independent audit.

### 1. Reconstruct the obligations

[The verifier parser](src/source.rs) independently lexes, type checks and links the policy and program. Program inputs bind by name and type to policy inputs. Each observer sees an ordered sequence of slots. A conditional release contributes its presence and a payload padded with zero when absent. Coalitions inherit member knowledge and see the joint sequence in source order. Even an idle observer can have a minimum support obligation.

All trusted facts come from the expected source and policy. A certificate cannot select which recipients, instructions or assumptions to check. The verifier uses no serialized compiler intermediate representation.

### 2. Cover all inputs

[The producer](../compiler/src/symbolic/local/certificate.rs) searches for a partition. The [checker](src/cover.rs) starts with the entire product of signed word and Boolean domains. Every split of an interval $[l,h]$ at $m$ must satisfy $l\le m<h$. The checker creates both children $[l,m]$ and $[m+1,h]$. They are disjoint and exhaust the parent. By induction every input occurs in exactly one leaf. Both a missing child and trailing evidence fail.

The checker computes the dependencies of validation independently. On **every** leaf, including excluded ones, it evaluates validation arithmetic using checked signed operations. An excluded leaf needs a definitely false assumption. An included leaf needs all assumptions definitely true. Partial classifications require further splits. On included leaves every remaining instruction must fit the signed range, including unused bindings and both arms of a selection.

Inputs are enclosed by the leaf intervals. For addition, subtraction, multiplication and division by a positive constant, the four endpoint pairs enclose the mathematical image. A possible overflow at an endpoint rejects that leaf. Comparisons and Boolean operations enclose all possible truth values. A selection with an uncertain guard takes the hull of both arms. Instruction induction therefore gives a range for every intermediate. Overapproximation can force a finer partition or rejection. It cannot justify a missing input.

### 3. Reassemble observations across leaves

For a scope, let $K$ denote prior knowledge, $A$ its permitted facts and $T$ its transcript. Use $D$ for the legal inputs. The obligations are

| Rule | Required property |
| --- | --- |
| Authority | For all $x,y\in D$, agreement on $(K,A)$ implies agreement on $T$. |
| Budget | For every realized $k$, the number of distinct $T$ at $K=k$ is at most $2^b$. |
| Minimum | For each realized $(k,t)$, at least the required number of distinct target values remains possible. |
| Preservation | The target image at $(k,t)$ equals the image at $k$. |

An exact raw input in the known or permitted set propagates agreement forward through pure operators. If this proves authority, no permission keys are needed. For a scope without support rules, a sufficient bound of one bit for each remaining Boolean and 64 for each remaining signed word can also discharge the budget. An unlimited budget waives only the counting rule.

Otherwise every required key must be constant on each included leaf. The checker groups **all** leaves by prior knowledge, maps each authorized key to a unique transcript when needed, and counts distinct transcripts. For a raw target the whole interval is possible because the leaf is a legal Cartesian product. Derived targets must be constant on each leaf. Overlapping projections are merged before counting. A transcript image is a subset of its prior image, so equal finite cardinality proves preservation. Checking release permissions one leaf at a time would miss cross-leaf violations.

### 4. Bind the proof to the executable

The compiler emits Wasm with `wasm-encoder`. [The independent verifier](src/wasm.rs) reconstructs the only accepted byte sequence using its own instruction and integer encodings. Exact byte equality binds the parameter order, computation, guard, slot order and exports. Additional code, imports, memory, custom sections or alternate encodings are rejected. There is one function and no external effects.

The canonical lowering assigns a local to each non-input register. It first validates Boolean parameters, then evaluates assumptions, then the remaining instructions. Arithmetic fits by the leaf proof. For positive literal divisors the quotient is the truncating quotient minus one exactly when the signed remainder is negative. This recovers floor division without underflow. Boolean results are extended to canonical words. Following local assignments in order establishes agreement between the verified expressions and returned slots.

`evaluate` takes i64 words in policy input order. A Boolean is 0 or 1. The results are an i64 validity word followed by one pair of i64 words per release in program order, each containing presence and payload. On invalid input every word is zero. On valid input validity is one and absent payloads are zero. The host must keep the validation result and raw output tuple private and route each slot according to the trusted source.

## Certificate format, version 1

All integers in the certificate are little-endian. Input axes are zero-based.

| Field | Encoding |
| --- | --- |
| Magic and version | ASCII `RSPP` followed by byte `01` |
| Policy | u32 byte count and exact UTF-8 bytes |
| Program | u32 byte count and exact UTF-8 bytes |
| Partition | One preorder tree, with no trailing data |
| Excluded leaf | Byte `00` |
| Legal leaf | Byte `01` |
| Split | Byte `02`, u8 axis, i64 pivot, lower subtree, upper subtree |

Evidence carries the partition choices. Multiple valid partitions can establish the same property. Replay checks their meaning independently. It does not require a canonical proof or trust producer assertions, test samples or a claimed verdict.

## Trust and limits

- Provision the verifier, expected policy and source independently of the producer. Trust the verifier implementation, its Rust toolchain, the Wasm engine and the host that selects inputs, maintains history and routes outputs. The untrusted compiler and certificate generator must receive **no private inputs**. Both source texts are present in plaintext. Keep secrets out of literals, comments and the choice of which program to request.
- This is a checkable program-safety certificate. It provides neither zero knowledge about the source nor authentication of a publisher, remote execution evidence, protection against rollback or a constant-time guarantee. A hostile host can ignore the verdict or disclose the raw result.
- Version 1 accepts leading policy inputs, Bool and signed Int expressions, bindings, conditionals, min/max, literal scaling, positive literal floor division, ordinary reveals with optional `when`, knowledge, permissions, budgets, coalitions, preservation and minimum support. Functions, Text, adaptive requests, capabilities, external effects, transitions, arbitrary optimized modules and native binaries are outside this profile.
- Maximums are 16 inputs, 16 scopes, 32 releases, 2,048 registers, parser depth 64, 32 KiB per text and 128 KiB per binary field. Replay permits 8,191 tree nodes and has separate work and observation storage limits. Valid programs can exceed these limits. No evidence is accepted on exhaustion.
