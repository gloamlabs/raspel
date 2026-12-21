# When yesterday's answer saves work today

[Run the alpha](alpha.md) · [Executable examples](../examples/persistent) · [Rust planner](../compiler/src/symbolic.rs) · [Paired benchmark](../benchmarks/persistent.py)

Yesterday an app learned whether someone was at least 18. Today it asks for a text label, `"yes"` or `"no"`, with the same meaning. A compiler can answer a useful question before seeing anyone's age. **Can today's program distinguish any two people that yesterday's answers left indistinguishable?**

If the answer is no for every relevant observer, the runtime can reuse the previous admission proof. If the program also takes a path that every observer could already predict, the evaluator can skip work along that path. These are separate decisions.

## Run six operations

Use synthetic data. Each invocation below starts a new process on the same trusted local runtime. Build the CLI with [the alpha script](alpha.md) first.

```sh
c=compiler/target/release/raspelc
p=examples/persistent
d="$(mktemp -d)/demo"
printf '17\ntrue\n' | "$c" runtime init "$p/eligibility.rpl" "$d"
for id in adult label gated repeat unmasked; do
    "$c" runtime run "$d" "$id" "$p/$id.ras" --specialize-known || break
    "$c" runtime read "$d" "$id" app
done
# Expected denial, exit 1. The snapshot stays unchanged.
"$c" runtime run "$d" forbidden "$p/forbidden.ras" --specialize-known
```

| Operation | Mail at age 17 | `reused` | `guard` | Reason |
| --- | --- | --- | --- | --- |
| `adult` | `false` | 0 | 0 | First release establishes the age partition. |
| `label` | `"no"` | 1 | 0 | Reversing the comparison and formatting the same answer add no distinction. |
| `gated` | `absent` | 0 | 1 | Everyone knows the age test. Membership is new for qualifying adults. |
| `repeat` | `absent` | 1 | 1 | Prior observations already determine the tag and masked membership. |
| `unmasked` | `true` | 0 | 0 | Membership still distinguishes people under 18. |
| `forbidden` | No mailbox | — | — | A threshold of 16 splits the under-18 class beyond the permitted facts. |

Change the input to `18\nfalse\n` in a new directory. The two gated answers become `false`. The proof decisions stay the same. An absent answer and a present Boolean false are different observations.

## The admission rule

Let $D$ be the legal inputs to one immutable runtime. For scope $q$ and generation $t$, let $K_q^t(x)=(B_q(x),H_q^t(x))$ contain its baseline and projected committed observations. Each conditional slot contributes a presence bit and a value masked to a fixed default when absent. Let $E_q$ be the complete projection of the candidate.

For a deterministic observation $F$, define the extra worst-case width in bits by

$$
\Delta(F\mid K) = \log_2 \max_{k\in K(D)} |\{F(x) \mid x\in D,\ K(x)=k\}|.
$$

A live runtime has a legal input, so the domain is nonempty. Zero extra width means exactly

$$
\forall x,y\in D,\quad K(x)=K(y) \Rightarrow F(x)=F(y).
$$

In other words, $F$ is a function of $K$ on the domain. For any distribution on these inputs, $I(X;F(X)\mid K(X))=0$. No probability estimate is required. The runtime uses this zero test. It never sums per-operation maxima to decide the lifetime budget.

**Why reuse is sound in this model.** Suppose the committed prefix passed admission and $\Delta(E_q\mid K_q^t)=0$ for each affected scope. The extended view $(K_q^t,E_q)$ induces exactly the old equivalence classes. Appending a component cannot merge classes, and functional dependence prevents it from splitting them. This preserves four properties.

- Two inputs agreeing on the baseline and permitted facts still have the same transcript.
- The number of distinct transcripts within each baseline cell stays fixed.
- The possible values of every protected target in each cell stay fixed.
- Each new request bit is itself determined by the requester's pre-operation view. That suffices even for the first request. No candidate answer supplies evidence for its own admission.

Induction allows the proof representation to omit this step. The runtime still evaluates the new source, records all mail, advances the generation and invalidates outstanding approvals. No budget is refunded. A coalition's knowledge cannot stand in for a member's, and a parent capability's observations cannot stand in for a sibling's.

## The path rule

A shared branch can be observable before any answer. Let $G$ be its Boolean guard. Require $\Delta(G\mid K_q^t)=0$ for **every declared scope**, including idle observers and capabilities. If a second observer knows nothing about age, the first app may still get its derived label using proof reuse. The evaluator cannot take a shared shortcut based on age.

The [evaluator](../compiler/src/eval.rs) uses this rule only when every candidate slot has the same typed guard. It evaluates the instruction prefix through the first guard, every policy input and every assumption. A false guard produces one `absent` per slot in recipient order and skips the remaining pure instructions. A true guard finishes ordinary evaluation. Computations before the cut still run. A known guard alone never authorizes its payload.

## What survives a restart

The [runtime](../compiler/src/runtime.rs) retains the existing source history and mailboxes. It writes no new cache of input values, branch outcomes or specialized binaries. The [linker](../compiler/src/session.rs) records each scope's boundary before it links the proposed source. The planner reconstructs typed expressions from that scope's known columns, constants and pure operations. This sufficient check can miss valid equivalences. When it cannot establish redundancy, normal symbolic admission runs and required solver failures prevent publication.

The host drops the lock for analysis and then rechecks the operation ID, grants, revocations, generation, policy, backend, routes and retained history before publishing. A changed proof context requires another attempt. The two diagnostic bits describe proof choices on the trusted host. They report neither input values nor guard results.

Use `--specialize-known` on a fresh Rust mailbox `run` before any `--grant` arguments. Existing committed IDs remain idempotent. Use ordinary `commit` for prepared IDs. Offline sessions still recheck the history. [Standalone native code](known-guards.md) can rely only on baseline knowledge. Wasm and runtimes with external routes reject the flag. A charge for a failed external send cannot establish that someone learned a fact.

**Trust boundary.** This argument assumes a trusted, intact local store, fixed inputs, public program choices and availability of the committed transcript to the corresponding observer. It covers modeled observations and the additional branch decision. It gives no bound for arbitrary timing, resource usage, traffic analysis, an observer outside the policy, or a caller choosing programs based on secrets. The host stores plaintext. Use synthetic records.

## Measuring the gain

```sh
python3 benchmarks/persistent.py --samples 16 --json /tmp/raspel-pairs.json
```

The benchmark alternates execution order across four inputs, checks the exact mail and compares snapshots after every operation. A separate control disables Z3 for a known label and for a novel request. The [four-world Rust oracle](../compiler/src/symbolic/history_tests.rs) checks both implications across 3,200 combinations. [Process tests](../tests/test_runtime.py) cover concurrent changes, capabilities and denied operations.

On one Apple M5 Pro running macOS 26.6, Rust 1.97.1 and Z3 5.5.0, 16 pairs after one warm-up gave the following results. Times include CLI startup, checking, evaluation and commit or denial. Initialization and reads are outside the timer.

| Phase | Ordinary median | Specialized median | Median paired speedup |
| --- | ---: | ---: | ---: |
| First disclosure | 23.89 ms | 23.85 ms | 0.99× |
| Derived label | 23.58 ms | 10.19 ms | 2.31× |
| New gated payload | 30.50 ms | 30.23 ms | 1.00× |
| Repeated gated answer | 30.40 ms | 10.54 ms | 2.94× |
| Unmasked membership | 29.99 ms | 30.14 ms | 0.99× |
| Denial | 22.09 ms | 22.21 ms | 0.99× |

Most of the measured gain here comes from avoiding solver work. The guard-only case stays near parity in this small example. These figures compare two modes of the same Rust runtime. They say nothing about standalone throughput versus C or Rust.
