# Run a Raspel predicate in EthereumJS

From the repository root, use Rust 1.89+, Z3, Node.js 24 and npm.

```sh
cargo build --release --locked --manifest-path compiler/Cargo.toml
./benchmarks/evm/run.sh
```

The [runner](run.sh) installs `@ethereumjs/evm@10.1.2` with lifecycle scripts disabled in a temporary directory. Package installation needs network access. The [test](check.mjs) compiles a public predicate, executes its runtime bytecode locally with `runCode` and compares each 32-byte result with a JavaScript BigInt calculation. It uses no node endpoint, account or deployment.

The 128 decisions cover both branches, signed 64-bit extremes, ties and false assumptions. Eight calls must revert with empty data. They include a noncanonical Boolean in an unused field and a call carrying value.

The emitted bytes are **runtime code**. Send exactly one 32-byte big-endian word per policy input in declaration order, with no function selector. Integers must be sign-extended from 64 bits and Booleans must be zero or one. The result is one only when every assumption and the predicate hold. All calldata is public. The emitter enforces the [EIP-170 runtime size limit](https://eips.ethereum.org/EIPS/eip-170).

## Checked state

The same runner also runs [state.mjs](state.mjs). It uses EthereumJS `runCall` with synthetic addresses, executes creation bytecode, and checks the return data, storage, controller and zero balance. It exercises deposit, relay quota, wide arithmetic, malformed calls and reverts. The constructor stores CALLER at the first slot after the declared fields. A caller with the same low 32 address bits and a different high part cannot write. These are local message calls without transaction signatures.

The same test compares sequential state changes against the Rust evaluator with 14, 15, 16, 17 and 32 live variables. It exercises nested assignments, spills, paths with different prior field reads, a contract with zero inputs, every malformed input position and checked expressions such as a failing addition multiplied by zero. The caller, return data, controller and rollback checks run independently of the arithmetic oracle.

To run all 280,000 [finance inputs](../finance/README.md), first prepare the corpus. From the repository root run

```sh
FINANCE_CORPUS=tmp/finance-replay FINANCE_SAMPLES=10000 ./benchmarks/evm/run.sh
```

Without the sample setting, a supplied corpus runs 32 inputs per operation in each lane. The test adds `signer` to a temporary copy of [full.ras](../../examples/finance/full.ras) and requires unsigned source to fail compilation. The resulting contract has 2,683 creation bytes and 2,656 runtime bytes. The [three-language finance benchmark](finance/README.md) checks all 280,000 calls per implementation and compares cold execution gas with Solidity and Vyper.
