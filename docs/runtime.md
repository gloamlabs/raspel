# Raspel · Enforcing disclosure at runtime

**Design note 05** · [Run the example](../compiler/README.md#local-runtime) · [Runtime](../compiler/src/runtime.rs) · [Evaluator](../compiler/src/eval.rs) · [Integration tests](../tests/test_runtime.py) · [Persistent specialization](persistent-specialization.md)

**Every answer available to a recipient must already be charged to the same history that authorized it.** That is the central invariant of the local runtime.

Suppose two applications can each ask one age question. A linked group has a lifetime allowance of one bit. Each question is legal on its own. If both check the empty history, both will pass. The runtime must prevent those two approvals from turning into two deliveries.

This implementation uses a Rust interpreter, a symbolic admission check and local recipient mailboxes. The host owns the runtime directory and the CLI. A Raspel program can propose a release. It has no primitive for writing to a file, starting another process, or sending a network message directly.

> Use synthetic data. The runtime stores its policy, immutable inputs, approved source and committed mailbox records in plaintext in a private directory. The host can read every record. The prototype has no recipient authentication, encrypted storage, confirmed remote delivery or rollback protection.

The [capability extension](capabilities.md) adds a host grant check before admission and again before publication. The runtime records revocations alongside the state below. Revoking a grant blocks pending uses even when the disclosure generation is unchanged.

The optional [WebAssembly backend](wasm.md) adds a second evaluator. The backend is fixed for the lifetime of a directory. In Wasm mode, the host must also match every guest result against the Rust reference slots before committing.

The [process isolation extension](process-isolation.md) optionally places Wasm validation and execution inside a fresh macOS worker. A failed worker exchange cannot consume an approval or publish a message.

The [external effects extension](effects.md) adds a host-bound Unix datagram. It charges history and a separate attempt quota before contacting the socket. A failed send can leave a committed charge.

## 1. The state and the observation boundary

Let $P$ be the trusted policy, $D_P$ its domain and $x \in D_P$ one input tuple bound at initialization. A program $p$ defines a deterministic function $E_{p,q}$ for each individual observer or declared group $q$. An observation includes the presence or absence of each scheduled answer.

The runtime state is

$$
S = (P,x,n,H,A,M).
$$

| Component | Meaning |
| --- | --- |
| $n$ | Number of committed operations |
| $H$ | Ordered symbolic history of committed programs, modulo provably redundant steps |
| $A$ | Pending approvals, each bound to exact source, an operation ID and generation |
| $M$ | Committed messages indexed by operation ID and individual recipient |

An operation commits when its records and history become available together in the authoritative snapshot. A person may read later or never read. The model conservatively charges at availability. An adaptive strategy can rely on previous records being available to the modeled recipient. A deployment where delivery can fail independently needs a separate model of acknowledgments.

The trusted host chooses operation IDs and programs independently of private inputs, or explicitly models that selection as a visible event. A secret-dependent choice of which command to execute would introduce another channel.

## 2. Decide before evaluating the private answer

Write $B_q$ for initial knowledge and $F_q$ for authorized facts. Let $T_q$ be the symbolic trace obtained by extending the committed trace with the entire proposed program. Admission requires all of the following for every declared scope.

- **Authority.** Equal $(B_q,F_q)$ on two feasible worlds implies equal $T_q$.
- **Capacity.** Within each initial knowledge class, the number of distinct possible traces is at most $2^{k_q}$.
- **Preservation.** Within each refined class the originally feasible values of every protected fact remain possible.
- **Strategy.** Each request decision is a function of that individual's baseline and strictly earlier observations.

These are properties of the functions on $D_P$. A policy decision based only on the concrete answer at $x$ could disclose information through acceptance itself. Here the [shared admission predicate](../compiler/src/session.rs) receives the policy, earlier source and candidate source. Concrete input fields and mailbox values are excluded from the solver formula. Inputs are used for local validation and evaluation. Constants written directly in the policy or program are visible to the solver.

An inconsistent input, a solver error, an inconclusive query or a denial cannot create a committed message. The runtime uses the signed 64-bit semantics of the actual evaluator. It never reuses a proof over an unbounded integer domain.

## 3. Separate the proof from the deadline

For an operation $i$ and source $p$, `prepare` establishes

$$
\operatorname{Safe}(P,H_n,p) \Rightarrow
A[i] \gets (n,p,\operatorname{keep}).
$$

The keep flag records whether any scope gains a new distinction. Preparing creates no message and spends no budget. The approval is a trusted local record. It cannot be supplied by the program or exported to another runtime.

For a fresh operation the monitor briefly locks the directory, copies the policy and symbolic proof context, then releases the lock while Z3 runs. It reacquires the lock and compares the policy, generation and ordered retained sources. If they changed, the monitor discards the earlier success and tries again, up to three proof attempts. A slow query therefore does not hold the publication lock.

At `commit` the runtime requires the prepared generation to equal the current generation. While still holding the lock, it evaluates the pinned source on the fixed input, prepares every recipient's records in memory, and publishes one replacement snapshot.

$$
(n,H,A,M) \longrightarrow
(n+1,\ H \mathbin{\|} p,\ A \setminus \{i\},\
M[i \mapsto E_p(x)]).
$$

Here $H \mathbin{\|} p$ keeps the old representative when the [compression theorem](persistent.md#3-the-test-for-safely-forgetting-a-step) applies. The actual operation and its mail are retained even then. Every commit invalidates all older outstanding approvals, including after a redundant answer. Stale entries reserve their IDs. Submit a new ID to request a fresh proof.

`run` performs admission and publication in one command or consumes an existing matching approval. `commit` needs no solver. Retrying a committed ID returns its prior status. An attempt to bind the same ID to different source bytes fails. Editing a file after preparation cannot change what `commit` evaluates.

### Why two simultaneous approvals cannot overspend

Take two approvals at generation $n$. The first successful publisher takes the lock and installs $n+1$. The second can only acquire the lock afterward. It must either observe a stale prepared approval or check the new context before using a fresh proof. In the age example, the new group history would have three possibilities, so the recheck fails.

Induct over successful publications. The empty history satisfies the policy on a validated domain. The next successful operation uses a proof for exactly the preceding history, and its concrete output is one evaluation of that approved program. Publication advances history and makes the output available in the same step. Replays, preparation and reads do not add releases. Under the stated assumptions every committed prefix obeys the modeled policy.

## 4. Crashes and recovery

The [storage layer](../compiler/src/storage.rs) uses an exclusive lock on a stable file. It writes the complete replacement to a new file in the same directory, syncs the file, renames it over the snapshot, and syncs the directory. Readers acquire the same lock and sync the directory before emitting records. See the Linux documentation on [atomic replacement](https://man7.org/linux/man-pages/man2/rename.2.html) and [directory synchronization](https://man7.org/linux/man-pages/man2/fsync.2.html). The runtime assumes a local filesystem honoring these operations.

| Interruption | What a later command can do |
| --- | --- |
| Before replacement | Load the previous snapshot. Ignore any abandoned temporary file. |
| After replacement, before the host receives a reply | Retry the same ID. If it committed, read the original mailbox records. |
| While reading a mailbox | Repeat the read. The approved records are immutable and already charged. |
| Malformed or truncated snapshot | Stop with an error. Never silently initialize an empty budget. |

The tests terminate child processes on both sides of replacement and inject a failed write. They do not simulate power loss or hostile filesystem changes. A failure reported after rename has an uncertain outcome until the operation is inspected or retried. Repeated reads can deliver duplicate messages to an external consumer. A downstream adapter needs its own deduplication contract.

## 5. Timing and limits

Build the release compiler and run `python3 benchmarks/runtime.py` from the repository root. The [benchmark](../benchmarks/runtime.py) runs 20 trials per command on fresh synthetic age sessions. It includes process startup and local storage. It excludes initialization from the reported measurements. Python is only the measurement harness.

A prepared commit avoids SMT queries. It still parses and evaluates the stored program, waits for the local lock, and rewrites the snapshot. Time and space grow with stored history and message size. The runtime provides no hard latency deadline. The solver has a timeout per query. The [symbolic query limits](symbolic.md) continue to apply.

The prototype trusts the host, policy, solver, evaluator and storage. The recipient argument to `read` is a routing selection made by the trusted host. Giving a recipient the CLI or directory would give them access to other recipients' records. The ordinary native simulator remains independent and must not be used as a protected delivery path. Different runtime directories have independent budgets. A host that copies or rolls back a directory can defeat accounting. Timing, log access, external observers and side channels require separate controls.

The next boundary for a deployed service is an authenticated adapter that fixes the recipient from the caller's identity, confines the inputs, and binds each subject to one authoritative history across devices.
