# Raspel · Process isolation for the Wasm evaluator

**Design note 08** · [Worker](../compiler/src/eval/wasm/worker.rs) · [macOS restrictions](../compiler/src/eval/wasm/worker/macos.rs) · [Pipe supervisor](../compiler/src/eval/wasm/worker/transport.rs) · [Try it](#try-it)

A Wasm module can have no imports and still run inside a host process that holds a balance, an address book and a complete disclosure history. What happens if its execution engine crashes or computes the wrong result?

The experimental `wasm-process` backend moves Wasm auditing, validation, compilation and execution into a new macOS process. **The worker can propose a result or fail. The parent alone can authorize and publish a release.** The existing `rust` and in-process `wasm` backends retain their behavior.

## 1. Separate knowledge, authority and failure

A fresh address space separates ordinary memory. A child running with the operator's identity could still open the runtime directory, inherit an open descriptor or contact an external service. Isolation also needs operating-system restrictions and a narrow protocol.

| Resource | Trusted parent | One-shot worker |
| --- | --- | --- |
| Policy, source, grants and revocations | Checks and retains | No such fields in the request |
| Runtime directory, lock, history and mailbox | Owns and updates | No path or open descriptor supplied |
| Input tuple | Validates and evaluates in Rust | Receives only live scalar arguments on execution |
| Typed graph and text map | Lowers graph, interns text | Receives module bytes and integer IDs |
| Wasm engine | No engine invocation in this mode | Audits, validates and runs with fuel |
| Candidate result | Checks every word against Rust | May return one bounded reply |
| Commit | Rechecks authority and serializes publication | No operation for publication |

A worker can see secret integers or their [order codes](wasm.md#3-a-scalar-interface), Boolean values, text equality, literal IDs and program structure. A program can depend on every input. Slicing reduces what crosses the boundary and does not guarantee secrecy from the evaluator.

```text
Trusted host                                    Fresh child
────────────                                    ───────────
spawn same trusted executable ────────────────► close inherited descriptors
                                                set limits, enter sandbox
                                                check file and socket denial
                              ◄───────── RDY1
generated module + scalar arguments ──────────► audit, validate, evaluate once
close request pipe                              write reply and exit
                              ◄───────── OK01 + fixed-width words + EOF
check exit and compare every word
commit reference records and history together
```

`init` probes the sandbox before reading the input tuple. `prepare` checks the [static fuel cost](wasm.md) while generating the module. If the plan fits, the parent sends it to the worker without private arguments for validation before proving. `commit` rebinds the grants and checks the generation under the runtime lock, then evaluates the pinned source with a fresh child and the Rust reference. A fresh `run` normally starts two workers, one for preflight and one for evaluation. A prepared commit needs no Z3 process. No worker survives to handle the next operation.

## 2. What can a faulty reply change?

Fix the current state $S$, approved program $p$ and legal input $x$. Write $R_p(x)$ for the ordered reference observations, $C(S,p)$ for a successful reference commit and $r$ for any worker response, including failure. Let $D$ represent a completed exchange with the expected framing, EOF and successful process exit.

Under the [runtime assumptions](runtime.md), the worker-dependent transition is

$$
T(S,p,r) =
\begin{cases}
C(S,p) & D(r) \land \operatorname{words}(r)=\operatorname{encode}(R_p(x)),\\
S & \text{otherwise}.
\end{cases}
$$

Here $S$ denotes committed history and mailboxes immediately before the attempted publication. A failed prepared commit also retains its pending approval. This assumes the child cannot alter host state outside the protocol and the trusted host and storage operate correctly.

**Argument.** The host fixes the recipient, ordering, output size and types from the approved graph. Each pair consists of a presence word and a payload word. The parent compares both, including padding for an absent message. For a compact integer module it computes the expected code from its own reference value and the same input and literal ordering. It never uses a worker-supplied word as an index into the host’s integer table. It constructs mail from its own reference registers only after agreement. A wrong response therefore cannot select a new message, destination or charge. Induction gives the same records as Rust for the same sequence of successful commits.

**The gap is availability.** Even an exact match cannot prove the child honestly ran the module. A hostile worker could choose whether to return a correct answer as a function of a secret. If an observer sees success, failure or latency, that choice can reveal information. For example, a worker that exits only for members reveals membership to anyone who sees that exit. The theorem covers the content of successful publications. A stronger system must model observable failure, scheduling, retries and timing as additional events or hide them under a separate trusted protocol.

## 3. Restrict before accepting input

The parent launches its own executable with a fixed internal argument, a cleared environment, working directory `/`, two anonymous pipes and discarded stderr. The executable, its installation path and the OS loader must be trusted. There is no configurable worker path or shell command.

Before reading stdin, the child checks for an empty environment and asks the kernel for its live descriptors. A query that fills the 256-entry buffer may have omitted other descriptors, so the worker exits without sending readiness. The count includes stdin, stdout and stderr. The worker closes descriptors above 2 and checks again that only the three standard descriptors remain. This check occurs before the parent transmits any part of the request.

The child disables core dumps and regular file growth and caps CPU time at two seconds. It installs a fixed Seatbelt policy with default denial. It requires the OS to deny both opening `/bin/sh` and binding a loopback TCP listener. Only then does it send `RDY1`. These are local sanity checks. They cannot attest the binary or prove every possible system operation is contained.

macOS exposes this low-level interface through the deprecated `sandbox_init` API. The profile language is platform-specific. See [Chromium's Seatbelt design](https://chromium.googlesource.com/chromium/src/+/HEAD/sandbox/mac/seatbelt_sandbox_design.md) and its [compatibility notes](https://chromium.googlesource.com/chromium/src/+/lkgr/sandbox/mac/seatbelt.cc). This adapter may stop working across OS releases. Unsupported systems and sandbox failures reject new process-backed evaluations. The snapshot pins the backend. There is no fallback.

## 4. A bounded protocol

Integers use little-endian encoding. The host sends one request after readiness and closes the pipe.

| Offset | Request field | Constraint |
| ---: | --- | --- |
| 0 | Four-byte magic | `RWP1` |
| 4 | Module length, u32 | At most 131,072 bytes |
| 8 | Argument count, u16 | At most 128 |
| 10 | Result word count, u16 | Even, at most 128 |
| 12 | Module, then i64 arguments | Exact length, no trailing data |

Zero result words require zero arguments. With an empty module this is the startup probe. With a module this validates without executing. Normal requests use two result words for every scheduled slot, up to 64 slots. The reply is `OK01` followed by exactly the host-selected number of i64 words, at most 1,028 bytes in total. The worker never tells the host how much space to allocate.

The supervisor uses nonblocking pipes and one three-second deadline after spawn for readiness, transfer, EOF and exit. It kills and reaps a stalled child. A malformed response, trap, missing reply, extra byte, failed exit, timeout or disagreement prevents that publication. Child diagnostics are never forwarded. The [Wasm limits](wasm.md#4-confinement-and-limits) still apply, including 100,000 units of guest fuel.

The deadline does not bound process creation, kernel cleanup, host compilation, proof search or total command latency. The worker has no hard resident-memory quota. Guest linear memory is forbidden, but the engine still allocates native memory. There is no protection here against a malicious operator, OS compromise, rollback, privileged inspection or physical side channels. Inputs and mailboxes remain plaintext.

## Try it

On macOS with Rust 1.89+ and Z3 available via `PATH` or `RASPEL_Z3`, use synthetic inputs from the repository root.

```sh
cargo fetch --locked --manifest-path compiler/Cargo.toml
cargo build --release --offline --locked --manifest-path compiler/Cargo.toml
c=compiler/target/release/raspelc
a=examples/capabilities
d="$(mktemp -d)/checkout"
printf '100\n20\ntrue\n' | "$c" runtime init --backend wasm-process --require-capabilities "$a/checkout.rpl" "$d"
"$c" runtime prepare "$d" payment "$a/coverage.ras" --grant coverage
"$c" runtime commit "$d" payment --grant coverage
"$c" runtime read "$d" payment merchant
"$c" runtime status "$d"
```

Expect `"covered"` and `committed=1` with `backend=wasm-process`. The following independent membership request should exit with status 1 because it exceeds the common grant's one-bit budget.

```sh
"$c" runtime run "$d" extra "$a/loyalty.ras" --grant loyalty
```

Use `python3 benchmarks/runtime.py --backend wasm-process` to measure the same fresh-session workload as the other backends. The [integration tests](../tests/test_runtime.py) also deny child creation after preparation and verify that the unchanged snapshot can be committed once worker creation is available again.
