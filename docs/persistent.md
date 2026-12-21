# Raspel · Persistent symbolic disclosure

**Design note 03** · [Run the example](../compiler/README.md#check-multiple-programs-in-one-session) · [Single-program semantics](symbolic.md) · [Rust implementation](../compiler/src/session.rs) · [Persistent specialization](persistent-specialization.md)

Suppose a wallet answers an application asking whether its owner is at least 18. Tomorrow a second application asks whether the same person is at least 21. Both answers are Booleans. How much can someone who sees both answers learn?

| Age at a fixed reference date | First app | First app asks again, as text | Second app |
| --- | --- | --- | --- |
| Under 18 | false | "no" | false |
| 18 through 20 | true | "yes" | false |
| 21 and above | true | "yes" | true |

The first answer creates two classes. The text answer creates none. The final answer splits only the adult class. Together the observers can distinguish three possibilities even though each observer sees at most two. A one-bit lifetime budget admits the first two steps and rejects the third.

The compiler can derive this result over all nonnegative integers. It never receives the owner's age.

## 1. Define memory by what can still be confused

Fix a domain $D$ of feasible inputs. A world $x \in D$ assigns a value to every policy input. Use a single assignment across every program in the session. A world can describe a time series by including several coordinates. For example, `assume later >= first;` links two readings of a nondecreasing counter. Reusing `first` refers to the same reading every time.

For an observer $q$, let $B_q$ be its initial knowledge, $A_q$ its authorized facts and $H_q^t$ the ordered outputs visible to it through step $t$. Define an equivalence relation on feasible worlds.

$$
x \sim_q^t y
\iff
B_q(x)=B_q(y) \land H_q^t(x)=H_q^t(y).
$$

The equivalence class of $x$ contains the worlds that the observer could still consider possible after seeing the history at $x$. Initially $H_q^0$ is empty. Write $\ker F$ for the relation of giving equal answers under $F$. If $E_q$ is the tuple of new outputs visible to $q$, then

$$
{\sim_q^{t+1}} = {\sim_q^t} \cap \ker E_q .
$$

This is the memory update. Every new observation can only remove possible pairs. A recipient who receives nothing has a constant empty tuple and keeps the old relation. The compiler stores expressions and reasons about this relation symbolically, without materializing its pairs.

A coalition $C$ can compare the records of all its members. For the fixed public delivery schedule in this fragment,

$$
{\sim_C^t} = \bigcap_{q\in C}{\sim_q^t}.
$$

Intersecting the relations pools all member baselines and traces. Permissions, caps and protected facts for the coalition are independent policy choices. Undeclared coalitions have no checks.

## 2. Measure the new split and the lifetime cost

For a baseline $B$ and a view $V$, define the width

$$
W(V \mid B) = \sup_{b \in B(D)} |\{V(x) : x \in D, B(x)=b\}|.
$$

An unbounded width has cost $+\infty$. Otherwise the cost is $\log_2 W$ bits. These bits describe the maximum number of distinctions within any starting cell. They do not estimate how likely the answers are.

For a fixed scope suppress $q$ and write $H=H_q^t$. The `--measure` option reports three integer counts.

| Output | Quantity | Question |
| --- | --- | --- |
| `before` | $W(H \mid B)$ | How many histories could the observer already distinguish? |
| `step` | $W(E \mid B,H)$ | What is the largest split inside a current cell? |
| `proposed` | $W((H,E) \mid B)$ | How many histories would the observer distinguish in total? |

At a fixed baseline the number of joint histories is the sum, over feasible earlier histories, of the number of extensions of each. Each summand is between one and the maximum split. The largest split is itself contained in a joint history count for some baseline cell. Therefore

$$
\max\{W(H\mid B),W(E\mid B,H)\} \le W((H,E)\mid B) \le W(H\mid B)\,W(E\mid B,H).
$$

Measurement uses both inequalities. A refinement witness already proves a step width of at least two. Without a witness the step width is one. If the previous width is one, the proposed width equals the step width. A replay leaves the proposed width equal to the previous width. For general steps the checker searches only between the maximum and product above. All three counts saturate at the copy limit and display `17+` when that limit is reached.

Measurement happens before admission. The checker may use a structural upper bound on the actual trace, including all presence flags. It cannot assume the proposal satisfies authority, the budget, or the adaptive request rules. The measured widths never replace those checks.

In the age example, the second threshold has a worst-case step cost of $\log_2 2 = 1$ bit. The lifetime cost would rise by $\log_2(3/2) \approx 0.585$ bits. A local cost and the increase in lifetime cost answer different questions.

**A zero increase in maximum width can still leak a fact.** Suppose one baseline cell has two histories and a different cell has one. Splitting the latter into two leaves maximum width at two. The observer learned something within that cell, so the new step must still be remembered. This is why the implementation tests for a new distinguishable pair directly.

## 3. The test for safely forgetting a step

For each affected scope, search for a witness to

$$
\exists x,y\in D.\quad x \sim_q^t y \land E_q(x) \ne E_q(y).
$$

A witness proves that the step refines at least one class. If the formula is unsatisfiable, $E_q$ is a function of $(B_q,H_q^t)$ on the feasible domain. Even a differently named function, a reversed branch, or a change from Boolean to text can give this result.

**Compression theorem.** If the query is unsatisfiable for every affected scope, dropping this program from the stored history preserves every future verdict in the fixed deterministic model, assuming exact solver answers.

**Proof.** For each affected scope the old relation is contained in $\ker E_q$. Intersecting with that kernel leaves the relation unchanged. Other scopes already have unchanged relations. A future step intersects each relation with the same new kernel in the full and compressed histories. Induction gives equal relations after any fixed continuation. Authority is relation inclusion, width counts equivalence classes inside a baseline, and preservation concerns the possible target values in each class. All three are invariant under this replacement. ∎

The Rust implementation retains a complete program if even one scope gains a distinction. Otherwise only the accepted counter advances. It does not attempt to find the smallest equivalent set of programs. An implementation that must reproduce the exact text of previous answers would also need an event log.

## 4. Prove the proposal against the original contract

Use the updated relation $R$ for each scope and the initial baseline $B$ throughout.

1. **Authority.** Require $\ker(B,A) \subseteq R$. Equal starting knowledge and permissions must imply an equal history.
2. **Budget.** Inside each cell of $\ker B$, require at most $2^k$ classes of $R$. An excess has a witness of $2^k+1$ feasible assignments sharing a baseline with pairwise different histories.
3. **Preservation.** For each protected target $S$ and each $x \in D$, require $S([x]_R) = S([x]_{\ker B})$. Equivalently, for any feasible $y$ with the same baseline there must be a feasible $z$ with $x R z$ and $S(z)=S(y)$.

Replacing $B$ with the latest history in the budget rule would reset the allowance on every call. Doing so for the step measurement is precisely what makes a replay cost zero. Keeping both baselines explicit avoids confusing the two operations.

For instance, let `north` and `day` be independent Boolean coordinates, and protect `north == day`. Seeing either coordinate still permits both target values. After seeing both, the target is fixed. Even a group with two bits of allowance and authority for both coordinates fails preservation. The [session tests](../tests/test_symbolic.py) check that this rejection also holds when the two programs run in separate processes.

## 5. From mathematical update to disk

- `init` parses and snapshots the policy, fixes the integer domain and checks that a feasible input exists. An existing directory cannot be reused for initialization.
- Each `step` takes an exclusive file lock, loads the snapshot, parses retained programs in their own namespaces and links input registers by policy name and type. The checker constructs the proposed trace for each observer and group, measures requested widths and checks all obligations.
- A denial, malformed proposal or inconclusive proof leaves the prior snapshot intact. On success the checker writes a new file in the same directory, syncs the file, renames it over the previous snapshot and syncs the directory on Unix. The lock remains on a separate file across replacement. A process that loses its reply around the rename should inspect `status` before retrying.
- `status` reloads and verifies the retained history. The snapshot contains the policy and retained source, including literals and comments. Protect it as source code. No runtime inputs, real answers or solver models are recorded by the session.

The width predicate is monotone in the requested number of witnesses. Measurement uses exponential search followed by binary search, up to 17 copies. `17+` is a lower bound. Budget checking uses integer comparisons and the [static width shortcuts](symbolic.md#3-a-k-bit-budget-is-a-cardinality-assertion) where possible. When it needs more than 17 copies for an exact decision it returns inconclusive. Z3 can also report unknown or time out. Each retained program adds work to subsequent checks. The current implementation reconstructs its solver obligations on each invocation.

## 6. What this result assumes

These commands analyze the information content of a **fixed public sequence of proposed programs**. The session checker never observes real inputs or transmits answers. The separate [local runtime](runtime.md) binds concrete inputs and enforces the same admission predicate before publishing mailbox records. The native `build` command and generated executables do not consult the session. A caller that bypasses the checker can bypass its accounting.

A deployment needs a trusted session identity, binding of runtime values to modeled coordinates, mediated delivery, and durable protection against forks and rollback. The local directory relies on trusted storage and cooperating writers. An operator can copy, delete or replace it. File locking cannot prevent this.

Within each program, [adaptive disclosure](adaptive.md) models bounded follow-up questions and omissions in public slots. A secret-dependent choice of which external program to submit, an unmodeled refusal or an observable clock can still reveal additional information. Fresh random samples also require explicit variables and a probability measure for probabilistic claims. Fixed-input replay reasoning alone cannot answer that question.

For related foundations, see Askarov and Sabelfeld on [knowledge between releases](https://askarov.net/askarov-sabelfeld-sp07.pdf), and Boreale and Pampaloni on [adaptive quantitative information flow](https://arxiv.org/abs/1507.05766). The latter studies a broader model of strategies and randomization than the deterministic session implemented here.
