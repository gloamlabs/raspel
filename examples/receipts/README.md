# A receipt and a balance question

A payee keeps a payment of `pay` in its own note, next to the rest of its balance. It shows a lender a receipt that the payment was **at least** 30,000. Later the lender asks whether the balance is at least 33,000. A no means the payment lies in [30,000, 33,000): 3,000 values. Either question alone leaves billions.

```sh
cargo build --manifest-path compiler/Cargo.toml --locked
c=compiler/target/debug/raspelc
p=examples/receipts
ledger=$(mktemp -d)/session
"$c" session init --math-int "$p/lender.rpl" "$ledger"
"$c" session step "$ledger" "$p/receipt.ras"
"$c" session step "$ledger" "$p/close.ras"   # DENY: support=3000 for pay
"$c" session step "$ledger" "$p/apart.ras"   # accepted: 6,000 values remain
```

The second step is refused for every legal balance, whichever way the lender's question would be answered. No solver runs. See [minimum support over sums of parts](../../docs/minimum-support.md#sums-of-bounded-parts).
