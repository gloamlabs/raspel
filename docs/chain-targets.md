# Compiling to Solana and the EVM

A wallet can privately answer “can I afford this?” Sending the balance to a public program to compute that answer would already give away the balance. Raspel separates **private decisions on a trusted host** from **checks over public transaction fields**.

The Rust compiler emits [Solana sBPF v3](https://solana.com/docs/core/programs/program-execution) and [EVM bytecode](https://ethereum.org/en/developers/docs/evm/opcodes/) directly. Choose `state` to update a typed public account, or use a policy and Z3 to compile a public Boolean check. Neither path needs an on-chain Raspel runtime.

## Write a stateful contract

A successful transition produces a complete new public state. If an operation fails, the application state stays unchanged. The failure, its timing and any transaction fees can still be observable. State transitions use the separate `state` entry point. Every input and account declaration must be explicitly public.

The [relay quota](../examples/gloam/quota.ras) accepts public requests, checks a sequence number and consumes up to ten credits. With no previous requests, sending sequence 0 and four credits advances the sequence to 1 and usage to 4. Replaying the request fails.

```raspel
public input expectedSequence: U64;
public input credits: U64;
public account out mut owned signer {
    sequence: U64;
    used: U64;
}
require expectedSequence == out.sequence;
require credits > 0;
require credits <= 10;
let next = out.used + credits;
require next <= 1000;
out.sequence = out.sequence + 1;
out.used = next;
```

```sh
cargo build --release --locked --manifest-path compiler/Cargo.toml
c=compiler/target/release/raspelc
p=examples/gloam/quota.ras
dir=$(mktemp -d)
printf '0 4 0 0\n' | "$c" state eval "$p"
"$c" state build "$p" -o "$dir/quota.so"
"$c" state evm "$p" -o "$dir/quota.bin"
```

The host evaluator reads inputs followed by existing state. It does no signature or account checks. Both backends compile the same resolved expressions and field offsets. Identity and serialization differ.

| Property | Solana program | EVM contract |
| --- | --- | --- |
| Artifact | sBPF v3 ELF | Creation bytecode including a nonpayable constructor |
| Input | Exactly 8 little-endian bytes per U64 | Exactly 32 big-endian bytes per U64, high 24 bytes zero, no selector |
| State | One pre-existing writable account of the exact declared length, owned by this program | Zero-initialized slots in field order followed by the controller slot |
| Authority | `signer` checks the account's signer privilege. Omitting it allows unsigned invocation | `signer` required. Only the creating address can write, including a factory if used |
| Success | Updated account and return code 0 | Committed fields and a 32-byte return word per field |
| Application failure | Custom error 1 and transaction rollback | Empty revert and unchanged contract storage |

The Solana entry checks account count, writable privilege, the optional signer privilege, account and instruction lengths and all 32 owner bytes. This validates a structural layout. It does not distinguish different equal-size schemas, select a unique account address or prove user identity. The [Solana transaction model](https://solana.com/docs/core/transactions) supplies rollback. The EVM backend stages changes in memory, validates every stored and supplied word and rejects attached value. Neither target supports external calls, token transfers, proof verification or a private store.

### What checked arithmetic means

Let M be 2⁶⁴ − 1. An operation either produces a word between 0 and M or rejects the transition. Each ordinary operation checks its own result. For example, `M * 2 / 2` rejects on multiplication, while `muldiv(M, 2, 2)` keeps the full product and returns M. All division and remainder operations reject a zero divisor.

For a positive divisor d, write the mathematical product as xy = qd + r, with 0 ≤ r < d. Floor returns q. Ceiling returns q plus one exactly when r is positive. Strict division rejects xy = 0 and otherwise returns q minus one exactly when r = 0. The range check applies **after** this adjustment. The [finance examples](../examples/finance/README.md) also define the precise rounding order for scaled powers.

The [Rust lowering](../compiler/src/native/state/lower.rs) propagates conservative integer intervals. A successful guard narrows its branch. At a join, the smallest interval containing both branch intervals becomes the new bound. For addition, if the two maxima sum to at most M, no overflow test is necessary. Otherwise the emitted code tests for overflow. A comparison implied by the bounds can disappear only when evaluating it cannot itself fail.

For example, when 0 ≤ a ≤ d and d > 0, floor(ay/d) ≤ y. For k = floor(M/d), scaling a and d by k preserves the ratio and both fit in a word. The scaled divisor is at least 2⁶³. The compiler can now divide using the [normalized wide arithmetic routine](../compiler/src/native/state/wide.rs). For smaller denominators, [a separate split](../compiler/src/native/state/bounded.rs) computes the same quotient with 21-bit pieces. The compiler uses only public operands and proven bounds. These derivations justify specific optimizations. Differential tests check the emitters, which have no end-to-end correctness proof.

When two adjacent assignments share an immutable fraction a/d with these bounds, the sBPF backend can reuse its normalization. The [register optimizer](../compiler/src/native/state/opt.rs) keeps aliases only when incoming paths agree. The state entry relies on the VM initializing r0 to zero, so paths that preserve this register already carry the success code. See the [sBPF VM initialization](https://github.com/anza-xyz/sbpf/blob/main/src/vm.rs).

The [EVM emitter](../compiler/src/native/state/evm.rs) tests high bits of a group of words with one right shift of their bitwise OR. A high bit in any word survives the OR. Every prior field is validated, even when every path overwrites it before any read. In that case the compiler can omit the copy to temporary memory.

### How the EVM backend reduces cost

The [interval analysis](../compiler/src/native/state/evm_facts.rs) tracks each public input, local and field. For example, after a guard proves that a fee is at most 10,000, multiplying it by 300 needs no overflow check. After a conditional update, the joined interval must include the values from both arms. A comparison can be folded only for simple operands. If the source computes `(a + 1) * 0`, the addition must still reject when a is the maximum U64.

A second pass plans which locals are reachable by the EVM's [DUP and SWAP instructions](https://ethereum.org/en/developers/docs/evm/opcodes/). It counts pending expression operands and nested bindings at every use. A binding deeper than 16 words at any use lives in separate scratch memory throughout its lifetime. Other locals stay on the stack. At a branch join, both incoming paths restore the same outer bindings. Terminal paths may jump directly to the common commit sequence, which reads only the staged fields.

All failures share one empty revert block. Because the state fragment has no external calls or contract creation, [RETURNDATASIZE](https://eips.ethereum.org/EIPS/eip-211) remains zero throughout each invocation. The emitter uses that one-byte instruction to materialize zero. Adding call-like instructions would require revisiting this invariant.

### Where privacy applies

All inputs, state, branch effects and outcomes here should be treated as public. Marking a secret `public` publishes it. This language fragment has no private input or cross-execution disclosure ledger. The [Gloam preflight example](../examples/gloam/README.md) checks a private quote-derived field on the host. Its policy and the public relay quota solve separate problems. No amount or proof witness needs to enter the quota.

## Build a public price check

A market publishes an offer and two price thresholds. The premium threshold must be at least the ordinary floor. All three values are public.

```raspel
input offer: Int;
input floor: Int;
input premium: Int;
assume floor >= 0 && floor <= premium;
observer chain budget 0;
knows chain offer;
knows chain floor;
knows chain premium;
```

The [program](../examples/chain/quote.ras) asks whether the offer clears both thresholds.

```raspel
input offer: Int;
input floor: Int;
input premium: Int;
reveal offer >= floor && offer >= premium to chain;
```

From the repository root, install [Rust and Z3](alpha.md), then run the following commands.

```sh
cargo build --locked --release --manifest-path compiler/Cargo.toml
c=compiler/target/release/raspelc
p=examples/chain
out=$(mktemp -d)
"$c" sbpf "$p/quote.rpl" "$p/quote.ras" -o "$out/quote.so"
"$c" evm "$p/quote.rpl" "$p/quote.ras" -o "$out/quote.bin"
wc -c "$out/quote.so" "$out/quote.bin"
```

The [planner](../compiler/src/native/plan.rs) asks whether the declared assumptions imply that testing only the premium price gives the same result. Here they do. Both backends keep the assumption checks in the emitted code. With public inputs `(12, 7, 10)` the predicate succeeds. With `(12, 15, 10)` it fails even though the offer exceeds the premium threshold. Use `--no-rewrite` after the target name to compile the baseline.

## What the chain learns

Let $K(x)$ be the chain's declared initial knowledge and $D(x)$ the transaction payload. To add zero information, the payload itself must obey

$$
K(x)=K(y) \implies D(x)=D(y).
$$

Encoding the full input tuple is injective. If two private balances have the same authorized answer but different encodings, a one-bit answer policy cannot authorize the transaction. Even a failed call exposes its input. The [compiler](../compiler/src/native.rs) therefore requires a direct `knows chain` declaration for **every** input, including unused fields. A threshold on an amount is insufficient. The zero-bit budget refers to additional information under this baseline. It does not make transaction data confidential.

Try the [private policy](../examples/chain/private.rpl) with the same compiler. The first command verifies that the Boolean answer is authorized. The second exits 2 before creating an ELF. The EVM target rejects it too.

```sh
"$c" prove "$p/private.rpl" "$p/private.ras"
"$c" sbpf "$p/private.rpl" "$p/private.ras" -o "$out/private.so"
```

The trust assumption is important. A policy author could falsely declare a balance public. The compiler cannot discover what the world actually knows. Treat program constants and code as public too. The check does not cover who sends a transaction, when it is sent, transaction absence, fees, log correlation or independent side information. A local decision that triggers a transaction can itself disclose information. Neither backend currently mediates publication.

## Stateless predicate interfaces

The two predicate targets require one observer named `chain` and one unconditional Boolean release. Inputs are in policy declaration order. The supported scalar operations include signed comparisons, Boolean logic and conditional selection. Neither target accepts capabilities, multiple recipients, conditional delivery or text inputs.

| Property | Solana | EVM |
| --- | --- | --- |
| Artifact | [sBPF v3 ELF](../compiler/src/native/sbpf.rs) | [Raw runtime bytecode](../compiler/src/native/evm.rs) |
| Payload | Zero accounts, up to 128 little-endian 8-byte words | No function selector, one big-endian 32-byte word per field |
| Integers | Signed 64-bit | Signed 64-bit with canonical sign extension |
| Boolean | 0 or 1 | 0 or 1 |
| True | Program success, status 0 | Return the word 1 |
| False or violated assumption | Custom error 1 | Return the word 0 |
| Malformed input | Custom error 1 | Revert with empty data, including nonzero call value |

The Solana generator checks the loader's account count and payload size before reading fields. It emits direct comparisons, forward branches, register reuse and frame spills. It makes no syscalls. Transaction envelope size and runtime version can impose further limits. The EVM generator checks calldata and uses temporary memory. The artifact is runtime code only. It contains no deployment constructor, storage writes or external calls. A caller must check the returned Boolean. Successful EVM execution alone does not mean approval.

## Measurements and next steps

We ran [five matched public predicates](../benchmarks/sbpf/README.md) in LiteSVM against a pinned Rootbit 3.5.0 checkout. The successful-call means, weighted equally across predicates, were **11.2 CU for Raspel and 17.2 CU for Rootbit**. This measures five account-free checks selected and tuned here. The [results](../benchmarks/sbpf/paired.json) include ELF hashes and separate failure measurements.

In a separate [14-operation finance replay](../benchmarks/finance/README.md), Raspel averaged **129.413 CU** against **139.963 CU** for Rootbit 3.5 range on 140,000 accepted calls. Raspel used less compute on average for all 14 operations on both the published inputs and a [second draw](../benchmarks/finance/holdout.json). The binaries measured 8,080 and 8,392 bytes respectively.

The [EVM comparison](../benchmarks/evm/finance/README.md) uses the same published inputs and a controller check. Mean cold execution gas was **32,870** for Raspel, **33,272** for Solidity and **34,231** for Vyper. Raspel used less mean gas on all 14 operations. P95 gas was 33,354, 33,781 and 35,705 respectively. The deployed runtimes were 2,656, 3,383 and 5,781 bytes. These local simulations measure public state transitions only.

Run the [LiteSVM harness](../benchmarks/sbpf/README.md) and [EthereumJS test](../benchmarks/evm/README.md) to execute the artifacts locally. The [admission tests](../tests/test_chain.py) check rejection before code generation. The proof covers the typed model and substitutions. The emitters have execution tests and no end-to-end machine-code proof.

For private amounts, use the [Solana wallet adapter](../examples/solana/README.md) or the [Zcash shielded pool adapter](../examples/zcash/README.md) with synthetic fixtures. Both pass amounts to the local Rust mailbox. Neither deploys code, signs a payment or submits a transaction. Zcash integration here reads shielded pool results and has no Zcash bytecode target.
