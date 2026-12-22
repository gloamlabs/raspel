# Public finance kernels in LiteSVM

This local comparison uses the [Rootbit 3.5 range replay](https://github.com/SrMessiSOL/rootbit/blob/ec5fd4d5fce63b28d5b73841d6b2885266edd277/compare/RANGE35.md) and the [Lean-Rattle oracle](https://github.com/Lean-Client/lean-rattle/blob/d9db05979dbe443e50ad96aaa45c0f5a1b36365a/vectors/oracle.py). The Raspel [program](../../examples/finance/full.ras) ports the Rootbit workload. Each implementation runs inside the same version of LiteSVM using a fresh local instance for each lane. No wallet, RPC endpoint or deployment is involved.

## Local results

Across all 14 operations, Raspel used **7.54% fewer compute units on average** on accepted calls in the published corpus. Replaying the previously published second draw measured **7.53% fewer**. Each operation contributes 10,000 calls per lane. The [challenge](https://github.com/SrMessiSOL/rootbit/blob/ec5fd4d5fce63b28d5b73841d6b2885266edd277/CHALLENGE.md) scores accepted calls by arithmetic mean. Failures have their own table entries.

| Corpus and lane | Raspel mean CU | Rootbit mean CU | Raspel P95 / max | Rootbit P95 / max | Raspel lower / tied / higher |
| --- | ---: | ---: | ---: | ---: | ---: |
| [Published inputs](paired.json), accepted | 129.413 | 139.963 | 338 / 534 | 359 / 616 | 127,203 / 1,588 / 11,209 |
| Published inputs, rejected | 54.865 | 58.247 | 158 / 211 | 171 / 223 | 120,158 / 1,540 / 18,302 |
| [Second draw](holdout.json), accepted | 129.426 | 139.967 | 338 / 488 | 360 / 564 | 127,211 / 1,639 / 11,150 |
| Second draw, rejected | 54.875 | 58.288 | 158 / 212 | 173 / 224 | 120,425 / 1,453 / 18,122 |

Raspel had a lower accepted-call mean on **14 of 14 operations** on both draws. The ELF measured **8,080 bytes** against **8,392** for Rootbit, a reduction of 312 bytes (3.72%). Individual calls vary. On the published inputs Rootbit used less compute on 11,209 accepted calls, and the two tied on 1,588.

| Published accepted calls | Raspel CU | Rootbit CU | Raspel change |
| --- | ---: | ---: | ---: |
| 1. Wallet cap | 54.842 | 56.431 | -2.82% |
| 2. Claim | 116.337 | 119.210 | -2.41% |
| 3. Swap, input fee | 182.958 | 200.635 | -8.81% |
| 4. Swap, output fee | 181.944 | 202.380 | -10.10% |
| 5. Add liquidity | 342.540 | 360.148 | -4.89% |
| 6. Remove liquidity | 159.920 | 190.351 | -15.99% |
| 7. Bonding curve buy | 267.823 | 309.038 | -13.34% |
| 8. Fee schedule | 147.496 | 154.227 | -4.36% |
| 9. Vesting | 50.126 | 51.309 | -2.31% |
| 10. Vault coverage | 49.000 | 50.000 | -2.00% |
| 11. Rent | 58.223 | 59.744 | -2.55% |
| 12. Compute budget | 63.167 | 66.163 | -4.53% |
| 13. Priority | 86.000 | 87.000 | -1.15% |
| 14. Block limits | 51.402 | 52.849 | -2.74% |

### How the comparison works

Both binaries contain every operation. The port checks the inexpensive vault operation first, branches through a selector tree, validates the outer selector bounds in the two extreme leaves, and initializes all six fields on every successful path. A swap checks its denominator through checked addition and division. Each zero-initialization needed only by particular arms stays in those arms. The data inputs are never used to identify test cases. See the [arithmetic and state semantics](../../docs/chain-targets.md) for the compiler optimizations.

This is a local, independently run comparison with Rootbit 3.5 range. Both seeds were available during optimization. The runner records both binary digests before replay. It uses the same distribution and oracle. It is neither a joint challenge submission nor an independent audit. Signed DeFi workloads with token CPIs are outside these results.

### Workload version and arithmetic

Operations 5 and 7 use the bounds on minted liquidity and rounded fees to remove redundant checks. The [source](../../examples/finance/full.ras) records both arguments. The Rootbit, Solidity and Vyper controls are unchanged. Thanks to @DrApkFile for identifying these optimizations in [#19](https://github.com/gloamlabs/raspel/pull/19).

Operations 12 and 13 deliberately reproduce the pinned v3.5 oracle’s unsigned wraparound at the rounding and reward boundaries. At 1,400,000 units and a price of 13,176,245,766,935, operation 12 returns zero instead of the mathematical ceiling of 18,446,744,073,709. Operation 13 adds the signer bonus in one 64-bit word before capping the reward. These are benchmark compatibility rules. Do not use these kernels for live fee calculations. See [#20](https://github.com/gloamlabs/raspel/pull/20) and the [separate checked example](../../examples/finance/README.md#fee-rounding-and-capped-rewards) for the two arithmetic boundaries.

## Reproduce from the repository root

Use a fresh work directory. Git and Python dependencies require network access for preparation. The measured replays run offline.

```sh
set -eu
cargo build --locked --release --manifest-path compiler/Cargo.toml
python3.14 -m venv tmp/finance-env
p=tmp/finance-env/bin/python
"$p" -m pip install --only-binary=:all: -r benchmarks/sbpf/requirements.txt
b=benchmarks/finance
w=tmp/finance-replay
"$p" "$b/prepare.py" "$w"
compiler/target/release/raspelc state build examples/finance/full.ras -o "$w/finance.so"

"$p" "$b/run.py" "$w" "$w/control" --control
"$p" "$b/check_abi.py" "$w" "$w/rootbit.so" > "$w/control/abi.json"
"$p" "$b/run.py" "$w" "$w/candidate"
"$p" "$b/check_abi.py" "$w" "$w/finance.so" > "$w/candidate/abi.json"
"$p" "$b/compare.py" "$w/control" "$w/candidate" > "$w/comparison.json"
"$p" "$b/holdout.py" "$w" "$w/finance.so" "$w/second" --seed 2355215315485389665
```

Use `--elf PATH` for a different candidate and `--sample 10` for a quick check of the first ten cases per selector per lane. The pairing script rejects partial runs. Each output directory contains uncompressed per-case CSVs, a summary with SHA-256 digests, and signed transaction checks. The comparison reports each operation separately as well as aggregate CU. A negative percentage indicates fewer mean compute units for Raspel. P95 is the nearest-rank 95th percentile.

## Checks

* Preparation fetches source files from pinned Git commits, verifies the [freeze file](https://github.com/SrMessiSOL/rootbit/blob/ec5fd4d5fce63b28d5b73841d6b2885266edd277/compare/freeze35.json), checks generator and oracle hashes, and rebuilds the control with `--compact-errors --range-opt`. It verifies the 8,392-byte ELF digest. No upstream compiler executable or benchmark binary is downloaded.
* The accepted seed is 350035 and the rejection seed is 350036. Each lane contains 10,000 cases for each of 14 operations, with the same SHA-256 as the [archived inputs](https://github.com/SrMessiSOL/rootbit/blob/ec5fd4d5fce63b28d5b73841d6b2885266edd277/compare/range35.json). A complete control replay must also reproduce both archived measurement CSVs byte for byte.
* Each simulation uses ten little-endian unsigned 64-bit words, a single writable program-owned account with 48 bytes of `ff`, and a local fee payer. Signature verification is disabled during simulation as in the upstream harness. Every successful output must match the oracle across all six words. Rejections must return exactly `Custom(1)` at instruction zero. The original account is checked after every simulation.
* Separate signed local transactions exercise invalid selectors, account count, writability, account length, instruction length, and four different owner mismatches. A two-instruction transaction writes a valid output and then fails. The original account must be restored. These checks are excluded from the CU statistics.

Omit `--seed` for a new 64-bit draw. Each holdout keeps the build hashes, both input CSVs, raw measurements and its own paired report. Reproducing the saved JSON byte for byte also requires Python 3.14.6 and solders 0.29.0.

### Additional checks

```sh
c=compiler/target/release/raspelc
"$p" -B "$b/arithmetic.py" --samples 20000
"$p" -B "$b/optimizer.py"
"$p" -B "$b/fast_paths.py"
"$c" state build examples/finance/deposit.ras -o "$w/deposit.so"
"$p" -B "$b/transitions.py" "$w/deposit.so"
"$c" state build examples/gloam/quota.ras -o "$w/quota.so"
"$p" -B "$b/transitions.py" --quota "$w/quota.so"
```

The arithmetic run checks 364,137 VM results against Python integers. The optimizer run compares 80 generated programs with the host evaluator over 1,440 calls. The guarded arithmetic run checks 8,960 combinations of paired ratios, branching, saturation and explicit wraparound against Python integers. The two signed transaction suites check repeated updates, account authorization, stale requests and late failures. The [EVM instructions](../evm/finance/README.md) replay this same corpus with the controller constraint enabled.

## Scope

The benchmark measures simulated compute units for a public, fixed-layout workload. It does not measure wall-clock throughput, fees, private disclosure enforcement, or production transaction behavior. Known public seeds and a port of the same workload limit generalization. Agreement on these samples does not prove equivalence on all inputs. This independent run uses Python bindings to LiteSVM and does not constitute a jointly witnessed replay or endorsement.
