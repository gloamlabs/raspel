# Privacy over changing data

A shop asks whether a wallet covers 2 units. Tomorrow, after a possible top-up, it asks whether the wallet covers 3. Both questions are safe by themselves. Together, a **yes followed by a no** tells the shop that the wallet held exactly 2 units on both days.

The Rust runtime can check that inference before it sends the second answer. It binds each message to the state that produced it. An update changes the inputs while every recipient keeps the same history and budget.

[Bounded-memory checking](bounded-memory.md) runs this wallet and supported wide-integer examples without a solver. Use `./examples/transitions/demo.sh` after building the compiler. The following walkthrough uses the default symbolic backend.

For exact probability bounds under a weighted transition model, see [proof-carrying temporal probability](../proof/TEMPORAL.md). The Rust API checks a pinned Markov kernel separately from the relation-based runtime below.

## Try the two-day wallet

Use synthetic inputs on a trusted Unix host with [Rust and Z3](alpha.md). The [policy](../examples/transitions/wallet.rpl) requires at least two possible balances for **each day** after every answer.

```raspel
input balance: Int;
assume balance >= 0 && balance <= 5;

observer shop budget 2;
allow shop balance >= 2;
allow shop balance >= 3;
retain shop 2 values of balance;
```

The host pins a separate [transition file](../examples/transitions/top-up.rpt) when the runtime starts. This model permits the balance to stay the same or increase. The shop knows that rule. It sees neither the amount added nor whether a top-up occurred.

```raspel
assume next_balance >= prev_balance;
```

Run from the repository root. The first state has epoch 0. The argument to `advance` is the epoch the caller expects to replace.

```sh
cargo build --release --locked --manifest-path compiler/Cargo.toml
c=compiler/target/release/raspelc
p=examples/transitions
d="$(mktemp -d)/wallet"
printf '1\n' | "$c" runtime init --transition "$p/top-up.rpt" "$p/wallet.rpl" "$d"
"$c" runtime run "$d" yesterday "$p/at-least-2.ras"
printf '4\n' | "$c" runtime advance "$d" 0
```

Check the new threshold in isolation, then submit it against the saved history.

```sh
"$c" prove "$p/wallet.rpl" "$p/at-least-3.ras"
"$c" runtime run "$d" risky "$p/at-least-3.ras"
```

The proof succeeds in isolation. The runtime denies the request with exit status 1 and creates no message. The actual balances were 1 and 4, far from the revealing pair. A decision based on the actual pair could itself reveal information. Admission checks all 21 legal paths.

Now ask about 2 again using a fresh operation ID.

```sh
"$c" runtime run "$d" today "$p/at-least-2.ras"
"$c" runtime read "$d" yesterday shop
"$c" runtime read "$d" today shop
"$c" runtime status "$d"
```

The two reads print `false` and `true`. Status shows `committed=2` and `epoch=1`. The same source produced two different messages. Here are all possible joint observations for that accepted pair of questions.

| Yesterday, today | Possible yesterday | Possible today |
| --- | --- | --- |
| No, no | 0–1 | 0–1 |
| No, yes | 0–1 | 2–5 |
| Yes, yes | 2–5 | 2–5 |

Two bits permit up to four transcripts. Both proposals fit that budget. Only the second proposal meets the [minimum support](minimum-support.md) rule.

## A world is a path

Let $D$ be the policy domain and $R$ the host's fixed relation between consecutive states. At epoch $t$ the legal worlds are

$$
W_t = \{(x_0,\ldots,x_t) \in D^{t+1} \mid
\forall i < t,\ R(x_i,x_{i+1})\}.
$$

For scope $q$, start with its original knowledge $B_q(x_0)$. Each committed program $p_j$ contributes its observations at its recorded epoch $e_j$. Keep the order of messages, including presence tags and masked payloads.

$$
V_q(w) = \left(B_q(x_0),\, (E_{q,p_j}(x_{e_j}))_j\right).
$$

The programs and update schedule are public and fixed for this analysis. Each individual, coalition and capability sees its own projection. For a reachable view $v$, the possible paths form a cell $C_q(v) = \{w\in W_t\mid V_q(w)=v\}$. A new answer intersects this cell with the paths that would produce that answer.

For a protected expression $f$ and a historical epoch $i$, project the surviving **paths** onto that day's value.

$$
S_{q,f,i}(v)=\{ f(x_i) \mid w\in C_q(v) \}.
$$

The meaning of `retain q k values of f;` is

$$
\forall i\le t,\quad \forall v\in V_q(W_t),\quad
|S_{q,f,i}(v)|\ge k.
$$

Count distinct values at each epoch. A hundred paths with the same old balance still supply just one old balance. Keeping several values for each day also leaves open the possibility that the difference between days is known. This implementation has no direct cross-epoch target syntax.

## Why a silent update needs a check

A silent step extends a cell to all legal continuations

$$
C^+ = \{(w,y) \mid w\in C,\ y\in D,\ R(x_t,y)\}.
$$

Raspel requires **totality**. For every $x\in D$ there must be at least one $y\in D$ with $R(x,y)$. Projecting $C^+$ back onto the old coordinates therefore gives exactly $C$. Every extension has an old prefix in the cell, and every old prefix has an extension. Under the stated schedule assumption, merely advancing preserves all earlier possibilities. A rule requiring a strict increase on a bounded balance fails this test because the maximum has no successor.

The new coordinate has its own obligations. Suppose yesterday's public signal must become today's secret. Every old state has a successor, yet anyone who saw the signal already knows the new secret. A two-value floor on that secret blocks the **advance itself**. Conversely, if today's signal copies yesterday's secret, the advance can pass while a later release of the signal fails. Both directions appear in the [integration tests](../tests/test_transitions.py).

Totality does not guarantee that all future advances will be admitted. The guarantee covers each accepted prefix. A host that needs uninterrupted progress must also establish that its update policy can keep meeting the floor.

## Reuse a proof across time

Suppose a sensor alternates between two channels on a public schedule. An app already learned the starting channel. Tomorrow's answer flips, yet the app can predict it perfectly. Now suppose the sensor can pick either channel independently each day. Even if the actual channel happens to stay the same, a second answer can be a second bit.

The question for proof reuse is **which histories can this recipient still tell apart?**

For each scope $q$, let $K_q$ be the equivalence relation on legal paths that agree on the initial knowledge and all committed observations. Let $E_q$ be the proposed tuple for this scope, including request decisions, presence tags and masked values. At a fixed epoch the new relation is

$$
K'_q = K_q \cap \ker E_q.
$$

Here $\ker E_q$ pairs paths with the same proposed observation. If $K_q \subseteq \ker E_q$, the new relation is exactly the old one. Equivalently, no two paths satisfy

$$
V_q(w)=V_q(w') \quad\land\quad E_q(w)\ne E_q(w').
$$

Raspel first checks whether the old observations and baseline determine the extension by ordinary evaluation of pure expressions. Direct field equalities required by the transition can identify the same input across epochs. An equality inside an optional branch cannot. When the structural check cannot decide, the [incremental checker](../compiler/src/symbolic/temporal.rs) asks Z3 for such a pair of paths and checks the extension's authority in the same solver invocation.

### Why a redundant answer can leave the proof history

Assume the retained history and the full mailbox history induce identical relations for every scope. This holds at initialization. A new answer that splits no cell preserves this equality. A later observation intersects both relations with the same kernel. A silent update pulls both relations back along the same map that drops the last state. Each operation therefore preserves equality by induction, for any fixed continuation of the public schedule.

The equivalence classes determine the following facts.

- **Authority.** A new answer determined by a previously authorized view is itself determined by the permitted facts and initial knowledge.
- **Lifetime budget.** The number of classes inside each baseline cell is unchanged, even when the new answer differs from the old answer.
- **Historical support.** Identical cells project to identical sets of target values at every epoch.
- **Request strategy.** A new decision already determined by the prior view is determined before that decision occurs. On a genuine split each new request must still follow from its own strict prefix.

If **any** affected observer, coalition or capability gains a distinction, Raspel retains the whole admitted program. Each scope that gained information must satisfy its lifetime budget and all its historical target rules again. An observer's knowledge cannot justify treating a separate grant as informed. Failed or inconclusive checks publish nothing.

### Which proofs transfer on a silent update?

Totality preserves old cells under projection. The new state's targets need separate justification. The runtime uses two sufficient conditions.

1. **Stable target.** All input fields used by the target must stay equal to their previous values. The target therefore has exactly its previous support in every extended cell.
2. **Independent target.** All its input fields are absent from both domain assumptions and transition constraints on the new row. Any legal extension can vary these fields freely without affecting an old view. Its target range includes every value available at initialization, so the original floor still holds and the full new baseline support survives.

Constants qualify for both rules. A mixture of stable and independent fields, an indirect constraint or an unrecognized dependency falls back to checking the outstanding targets over the legal paths. A stable secret can still be exposed by a later **message**. Transfer only applies to the silent step.

### Inspect reuse yourself

This example uses an alternating channel and an independent occupancy flag. The host runs the same program twice on different states.

```sh
c=compiler/target/release/raspelc
work=$(mktemp -d)
r="$work/state"
cat > "$work/sensor.rpl" <<'POLICY'
input channel: Bool;
input occupied: Bool;
observer app budget 1;
allow app channel;
retain app 2 values of occupied;
POLICY
echo 'assume next_channel != prev_channel;' > "$work/alternate.rpt"
echo 'input channel: Bool; reveal channel to app;' > "$work/read.ras"
printf 'false\ntrue\n' | "$c" runtime init --transition "$work/alternate.rpt" "$work/sensor.rpl" "$r"
"$c" runtime run "$r" first "$work/read.ras"
printf 'true\nfalse\n' | "$c" runtime advance "$r" 0
"$c" runtime run "$r" second "$work/read.ras"
"$c" runtime read "$r" first app
"$c" runtime read "$r" second app
"$c" runtime status "$r"
```

The app gets `false` then `true`. Status shows `committed=2` and `epoch=1 retained=1 reused=1`. Both IDs remain readable. Only one program is needed to represent what the app can distinguish. The counters count committed operations, not bits or solver calls. Pending approvals and rejected proposals contribute neither count.

Run `python3 benchmarks/temporal.py --epochs 16 --samples 3` from the repository root to compare stable, alternating and freely changing signals. With `--reference /path/to/old/raspelc`, the [benchmark](../benchmarks/temporal.py) also runs the full-replay compiler from [69ba809](https://github.com/gloamlabs/raspel/commit/69ba80911cfcc08ae1a859d7af0aadfb642c56a4). It validates mailbox results and denial behavior before reporting timings. The fresh signal exhausts the one-bit budget after the first answer.

## What the Rust runtime enforces

- Write one or more Boolean `assume` clauses in the transition file. Combine them by conjunction. Use `prev_NAME` and `next_NAME` for declared inputs. Unconstrained fields may change freely. Use equality to pin a field. The same policy domain applies at each epoch.
- `knows` applies at epoch zero. Each epoch contributes its own `allow` expressions. `budget` counts lifetime transcripts per initial baseline. `preserve` protects the full baseline support of each epoch's target over legal paths. `retain` enforces an absolute floor even for idle observers.
- Supply a complete tuple on stdin in policy input order. The host validates the actual pair locally. The [path builder](../compiler/src/runtime/transition.rs) creates distinct symbolic registers for each epoch and links retained observations to their recorded epochs. For fields proved equal across every step, the symbolic expression can use the initial register. Concrete evaluation always reads the current tuple. The [solver](../compiler/src/symbolic.rs) checks those paths without receiving the actual balances.
- Proofs run outside the publication lock. The runtime checks the proof context again before atomically replacing the snapshot. An advance invalidates pending approvals, including when no message was committed. Committed IDs still recover their original results. Revocations persist.
- A policy denial exits 1. Invalid inputs, stale epochs and inconclusive proofs exit 2. These failures leave the snapshot unchanged. After an I/O error inspect status before retrying, as described in [runtime recovery](runtime.md).

## Limits of the prototype

Use the Rust mailbox backend. Wasm, datagrams and `--specialize-known` remain available for fixed inputs. The general quantified solver has a limit of 64 for coupled balance floors. The [bounded backend](bounded-memory.md) separately handles the 50-million-value floor in the [Zcash top-up](../examples/zcash/README.md) and [Solana](../examples/solana/README.md) examples using weighted integer regions. Larger unsupported proofs and solver timeouts fail closed.

Only the trusted runtime reuses previously admitted proofs. It still builds a finite symbolic path for releases and unresolved updates. Time and storage can grow with epochs, retained programs and mailbox size. The snapshot contains the current tuple, policy, relation, epochs, operation sources, revocations and mail in plaintext. It keeps no separate log of past input tuples. Old mail can still contain sensitive data. The host must protect the directory against reads, rollback and forks.

Model real relationships and side information carefully. A known deposit amount, a visible failed update, secret-dependent timing or a narrower real update rule can remove paths the proof counted as possible. Keep validation errors private to the trusted host. This model gives no probability bound, secure deletion, recipient authentication or enforcement across independently created histories.

[More use cases](use-cases.md) · [Persistent disclosure](persistent.md) · [Runtime enforcement](runtime.md)
