# Raspel examples

Start with the [use-case guide](../docs/use-cases.md) for build commands, sample inputs and expected answers. See [Getting started](../docs/alpha.md) for installation. All examples use synthetic data.

| Try this | What to watch |
| --- | --- |
| [Calendar, sensor and wallet](use-cases) | Compile three small programs and change the sample input to flip each decision. |
| [Reserve](../apps/reserve/README.md) | Ask two shops for prices in a local browser. Watch the range of possible limits change. |
| [Checked finance](finance/README.md) | Run a deposit and compile 14 financial operations into one Solana program. |
| [Wallet preflight and relay quota](gloam/README.md) | Check a public trade minimum, then compile a public quota to Solana and the EVM. |
| [Public predicates](../docs/chain-targets.md) | Compile a price check to Solana sBPF and EVM bytecode. See why a private input fails admission. |
| [Solana wallet](solana/README.md) | Read synthetic getBalance replies, keep a private reserve and check a follow-up price across a top-up. |
| [Zcash wallet](zcash/README.md) | Run four off-chain requests against a synthetic allocation. No keys or network required. |
| [Overlapping reports](../docs/overlapping-sums.md) | Protect base pay when one report includes a bonus and the other includes fees. |
| [Receipt and balance](../docs/nested-sums.md) | Check how two individually safe questions narrow a payment to 3,000 values. |
| [Changing balances](../docs/bounded-memory.md) | Advance a [two-day wallet](transitions) and see a release blocked because of yesterday's answer. |
| [Linked apps](session) | Compare age thresholds under a shared [policy](symbolic/eligibility.rpl). |
| [Checkout](capabilities) | Give a program authority to check coverage and see why it cannot reveal loyalty. |
| [Adaptive questions](adaptive) | A coach chooses a follow-up from a previous answer. Silence can carry information too. |
| [Local alarm](effects) | Charge both a disclosure and an attempted Unix datagram. |
| [Repeated checks](persistent) | Reuse an eligibility decision while keeping a membership flag private. |
| [Native code](native) | Inspect auction and sensor programs with the [native backend](../docs/native.md). |
| [Finite models](../docs/checker.md) | Explore dispatch, shared schedules, noisy readings, rare badges and [compiled programs](programs). |

Use `.rpl` policies and `.ras` programs with the Rust compiler. A `.rpt` file relates adjacent input tuples in the Rust mailbox runtime. The Python checker reads `.rsp` and `.flow` models.
