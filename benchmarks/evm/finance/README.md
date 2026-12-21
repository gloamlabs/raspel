# Public finance contracts on the EVM

We ran the same [14 operations](../../finance/README.md) with three single-contract implementations on EthereumJS EVM 10.1.2, Cancun. Each contract processed 140,000 accepted calls and 140,000 rejected calls. The [report](summary.json) includes per-operation results, input and output hashes, and code sizes. These are local measurements of these implementations.

Raspel used less mean gas than both controls for **all 14 operations**. Against Solidity, accepted calls used **1.21% less mean gas** and **1.26% less P95 gas**. Raspel's runtime was **21.49% smaller** and used **20.81% less deployment execution gas**. Against Vyper, accepted calls used **3.98% less mean gas**.

On the [second input set](holdout.json), mean accepted gas was 32,872.81 for Raspel, 33,274.94 for Solidity and 34,233.97 for Vyper. Raspel used less gas on every measured accepted and rejected call against each control on both sets. Each set has 140,000 calls per lane per build. Both sets use the same distribution and were already available during development. Generalization to other workloads remains untested.

| Measurement | Raspel | Solidity | Vyper |
| --- | ---: | ---: | ---: |
| Accepted, mean gas | 32,870.14 | 33,272.23 | 34,231.19 |
| Accepted, P95 gas | 33,354 | 33,781 | 35,705 |
| Accepted, max gas | 34,991 | 35,865 | 37,625 |
| Rejected, mean gas | 15,191.76 | 15,518.19 | 16,064.06 |
| Rejected, P95 gas | 15,373 | 15,753 | 16,386 |
| Rejected, max gas | 15,848 | 16,200 | 17,707 |
| Creation bytes | 2,683 | 3,413 | 5,811 |
| Runtime bytes | 2,656 | 3,383 | 5,781 |
| Deployment execution gas | 553,853 | 699,421 | 1,179,487 |

| Mean gas on accepted calls | Raspel | Solidity | Vyper |
| --- | ---: | ---: | ---: |
| 1. Wallet cap | 32,756.78 | 33,046.26 | 33,576.51 |
| 2. Claim | 32,748.00 | 33,097.00 | 33,698.00 |
| 3. Swap, input fee | 33,343.58 | 33,613.63 | 35,246.57 |
| 4. Swap, output fee | 33,330.15 | 33,597.30 | 35,219.16 |
| 5. Add liquidity | 32,964.58 | 33,549.41 | 34,491.27 |
| 6. Remove liquidity | 32,775.00 | 33,176.00 | 33,787.00 |
| 7. Bonding curve buy | 33,258.68 | 33,730.54 | 35,510.88 |
| 8. Fee schedule | 33,448.68 | 33,860.09 | 35,061.42 |
| 9. Vesting | 32,708.88 | 33,036.18 | 33,617.67 |
| 10. Vault coverage | 32,659.00 | 33,047.00 | 33,712.00 |
| 11. Rent | 32,798.00 | 33,247.13 | 33,946.73 |
| 12. Compute budget | 31,540.64 | 32,007.87 | 32,650.82 |
| 13. Priority | 33,077.00 | 33,572.50 | 34,817.00 |
| 14. Block limits | 32,772.98 | 33,230.30 | 33,901.65 |

## What is held constant

* The [build script](build.mjs) adds the required signer constraint to [full.ras](../../../examples/finance/full.ras). It compiles [Solidity](Finance.sol) with solc 0.9.0 via IR, optimizer enabled at 200 runs, and [Vyper](Finance.vy) with 0.4.3 in gas mode. Both target Cancun with optional bytecode metadata off. These are hand-written ports. Changing source, optimizer settings, ABI or call mix could reverse a narrow lead.
* The constructor stores the deployer in slot 6. Each message from that caller carries no value and exactly ten big-endian U64 words padded to 32 bytes each, without a function selector. Each success returns and stores six words. Each measured call starts at six nonzero U64 maxima with cold slots. The harness restores a checkpoint between calls and clears access and original-storage caches.
* The [runner](compare.mjs) checks each return and all seven storage slots against the oracle and controller. Every rejection must revert with empty data and preserve state. Before measurement it runs three sequential updates from constructor state and 24 failure probes, including malformed prior words, unauthorized calls, noncanonical inputs and attached value.
* Each operation contributes 10,000 calls per lane. P95 uses nearest rank. Gas is raw runCall execution gas before refund deductions. Deployment is measured separately. Transaction intrinsic gas, calldata charges, fees, private execution, external calls and wall time are outside the comparison. A first write to empty storage or a warm repeat can give very different costs.

## Reproduce

Build the release compiler and run the [corpus preparation](../../finance/README.md) through the prepare.py step. Then run the following from the repository root with Node 24 (measured on 24.11.1) and Python with venv support. Use fresh output directories.

```sh
set -eu
b=benchmarks/evm/finance
w=tmp/finance-replay
python3.12 -m venv "$w/vyper-env"
"$w/vyper-env/bin/python" -m pip install 'vyper==0.4.3'
mkdir "$w/js"
cp "$b"/*.mjs "$b"/package*.json "$w/js/"
npm ci --prefix "$w/js" --ignore-scripts --no-audit --no-fund
VYPER="$w/vyper-env/bin/vyper" node "$w/js/build.mjs" "$w/builds"
EVM_WORKERS=8 node "$w/js/compare.mjs" "$w" "$w/builds" "$w/results"
python3 "$b/pairs.py" "$w/results"
```

Append 50 to the compare.mjs command for a smoke run with 50 cases per operation per lane. The output directory contains accepted.csv, rejected.csv and summary.json. Compare the full run's raw SHA-256 digests and bytecode digests with the checked-in report.

For the second set, complete the [Solana reproduction](../../finance/README.md) including its pinned second draw. Use those exact inputs and the same creation bytecode.

```sh
FINANCE_DATASET=second EVM_WORKERS=8 node "$w/js/compare.mjs" "$w/second" "$w/builds" "$w/second-results"
python3 "$b/pairs.py" "$w/results" "$w/second-results"
```

The [pair checker](pairs.py) independently recomputes every per-operation and aggregate gas statistic, verifies row alignment and raw digests, and counts lower, equal and higher costs. Check artifact hashes against the published reports separately.
