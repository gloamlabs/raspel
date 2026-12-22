# Checked public account transitions

[Deposit](deposit.ras) adds an amount to a balance and increments a counter. Both instruction inputs and the entire account are public. The compiled program requires signer privilege on the account being updated. This example updates two numbers and transfers no funds. The caller supplies the limit, so it cannot serve as a trusted spending cap.

## Try a deposit

From the repository root, build the compiler and run the host evaluator.

```sh
cargo build --locked --manifest-path compiler/Cargo.toml
c=compiler/target/debug/raspelc
p=examples/finance
printf '25 100 60 3\n' | "$c" state eval "$p/deposit.ras"
```

The host evaluator checks the arithmetic and conditions only. It has no account metadata or signatures to verify. Pass whitespace-separated decimal words in declaration order. Instruction inputs come first, followed by the prior account fields.

| Amount | Limit | Prior balance | Prior count | Output |
| ---: | ---: | ---: | ---: | --- |
| 25 | 100 | 60 | 3 | `85 4` |
| 50 | 100 | 60 | 3 | Rejected because 110 exceeds 100 |
| 25 | 100 | 60 | 18446744073709551615 | Rejected because the counter would overflow |

Try the second row with `printf '50 100 60 3\n' | "$c" state eval "$p/deposit.ras"`. A failed `require` or checked arithmetic operation exits with status 1 and emits no replacement account. Malformed source or input exits with status 2.

Build a Solana sBPF ELF in a fresh directory with the same source.

```sh
dir=$(mktemp -d)
"$c" state build "$p/deposit.ras" -o "$dir/deposit.so"
```

The instruction carries two little-endian U64 words. The program expects one writable, program-owned account with exactly 16 data bytes. Its two little-endian U64 fields hold the balance and count. The optional `signer` modifier in `public account out mut owned signer` also checks the account’s signer flag at entry. Signing as the fee payer alone gives no such privilege to a separate account.

## Commit transactions in LiteSVM

Run the [transaction checks](../../benchmarks/finance/transitions.py) against the ELF built above. Dependency installation needs network access. The checks run offline in a local VM with fresh keypairs and signature verification enabled.

```sh
python3.14 -m venv "$dir/venv"
python="$dir/venv/bin/python"
"$python" -m pip install --only-binary=:all: -r benchmarks/sbpf/requirements.txt
"$python" benchmarks/finance/transitions.py "$dir/deposit.so"
```

Three signed deposits move one account from `60 3` through `85 4` and `90 5` to `95 6`. A fee-payer-only call, a read-only account and invalid amounts all fail. A two-instruction transaction deposits 2 and then tries to deposit 4. The second instruction would exceed 100, so the first write rolls back too. The next deposit of 5 reaches `100 7`.

A separate account reaches the maximum counter. On the next deposit, the balance assignment precedes the failing counter increment. The test checks that each failure leaves the entire account unchanged, including its owner, lamports and data.

## Arithmetic and scope

- `let` binds an immutable local. `var` permits reassignment. Both require initialization. Branch-local names stop at the closing brace. `out.field` reads the current account value, including earlier writes.
- `+`, `-` and `*` check the U64 range. `/` rounds down and `%` returns the remainder. Both reject a zero divisor.
- `muldiv(a,b,d)` divides the exact 128-bit product by `d` and rounds down. `muldiv_up` rounds up. `muldiv_strict` computes `floor((a × b − 1) / d)` and rejects a zero product. All three reject a zero divisor or a result outside U64.
- `pow_scaled(base, exponent)` uses a scale of 10¹⁸. The base may reach that scale and the exponent may reach 65,535. Exponentiation by squaring rounds down after each scaled multiplication. Exponent zero returns the scale.

## Fee rounding and capped rewards

[Fee bounds](fee_bounds.ras) isolates two arithmetic problems from [#20](https://github.com/gloamlabs/raspel/pull/20). The four inputs are units, price, tip and the combined signer count. The two output fields are the rounded fee and capped reward. This public example collects no funds.

- The fee is `ceil(units × price / 1,000,000)`. A wide product avoids overflow before division. A final result outside U64 rejects the update.
- The reward is `min(tip + 2,500 × signers, 2^40 − 1)`. The program compares the tip with the remaining room under the cap before adding. Even a maximum U64 tip reaches the cap safely.

At the two boundaries below, the pinned comparison rounds the fee to zero and wraps the reward to zero. The separate example returns the mathematical ceiling and the reward cap. Its input domain permits up to 1,400,000 units, any U64 price and tip, and 1 through 48,972 combined signers. It omits the other rules and fields of operations 12 and 13. It does not contribute to benchmark scores.

```sh
printf '1400000 13176245766935 18446744073709549116 1 0 0\n' | "$c" state eval "$p/fee_bounds.ras"
# 18446744073709 1099511627775
"$c" state build "$p/fee_bounds.ras" -o "$dir/fee.so"
"$python" benchmarks/finance/transitions.py "$dir/fee.so" --fees
```

The signed LiteSVM checks above and the [EthereumJS tests](../../benchmarks/evm/state.mjs) also verify that an overflowing final fee and an unauthorized write leave the account unchanged.

## Fourteen-operation comparison

[Full](full.ras) ports the [pinned Rootbit workload](https://github.com/SrMessiSOL/rootbit/blob/ec5fd4d5fce63b28d5b73841d6b2885266edd277/compare/full.root) under the [included MIT license](LICENSE.rootbit). Operation 7 spells out the two correction iterations. The comparison program explicitly initializes all six account fields and omits the optional signer check. Use ten instruction words (operation number, then `a` through `i`) followed by `status p q r s t`.

```sh
printf '2 50 100 30 80 0 0 0 0 0 7 7 7 7 7 7\n' | "$c" state eval "$p/full.ras"
"$c" state build "$p/full.ras" -o "$dir/full.so"
```

Operation 2 returns `1 40 35 0 0 0`. Its two ratios are `50 × 80 / 100` and `50 × (100 − 30) / 100`.

## Compile the same deposit for the EVM

```sh
"$c" state evm "$p/deposit.ras" -o "$dir/deposit.bin"
```

This writes raw **creation bytecode**. The constructor records the creating address as the only caller allowed to update the contract, including a factory if a factory creates it. Balance and deposit count start at zero. Each call takes exactly two big-endian, zero-extended 32-byte U64 words without a selector and returns the two updated fields. Both the constructor and calls reject nonzero value.

Read the [execution contracts](../../docs/chain-targets.md), [finance replay](../../benchmarks/finance/README.md) and [EthereumJS test](../../benchmarks/evm/README.md). Ordinary Solana program ownership alone permits any caller to invoke the public workload. The EVM storage compiler requires the additional `signer` declaration. The EVM comparison makes that single declaration change in a temporary copy.
