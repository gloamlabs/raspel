# How many possibilities must survive?

[Compiler](../compiler/src/symbolic/minimum.rs) · [Tests](../tests/test_retain.py) · [Reserve](../apps/reserve) · [Synthetic Zcash wallet](../examples/zcash)

A shop asks whether a buyer can spend 500 dollars. The policy permits spending limits of 0 through 500 whole dollars. This question has two answers. One of them identifies the limit exactly.

A bit budget bounds how many different answers are possible. A minimum support rule bounds how few values of a protected fact can remain after **any** answer.

```raspel
input limit: Int;
assume limit >= 0 && limit <= 500;
observer shop budget 1;
allow shop limit >= 450;
retain shop 51 values of limit;
```

The predicate `limit >= 450` divides the domain into 450 and 51 possibilities. It passes. Change the permission and program to use 451 and the upper group shrinks to 50. The program fails for everyone, even if the current buyer would answer no.

## Start with the observer

Fix the set $D$ of legal inputs. For an observer, coalition or capability $q$, write $B_q$ for its initial knowledge and $H_q^t$ for its **own** ordered transcript through time $t$. The transcript includes presence tags and masked payloads. The full view is $V_q^t=(B_q,H_q^t)$. Let $f$ denote the policy expression following `of`.

For an attainable view $v$, define the remaining values of the target and the worst attainable count.

$$
S_{q,f}^t(v)=\{f(x)\mid x\in D,\ V_q^t(x)=v\},\qquad
m_{q,f}^t=\min_{v\in V_q^t(D)} |S_{q,f}^t(v)|.
$$

The meaning of `retain q k values of f;` is $m_{q,f}^t \ge k$. The count is over **distinct target values**. Fifty records with the same balance count as one balance. A hidden input independent of that balance cannot inflate the result. Observers with no new slots must still meet their baseline guarantee.

For finite support, $\log_2 m_{q,f}^t$ is the smallest Hartley entropy over reachable views. It places no bound on the largest posterior probability. A distribution with 51 positive-probability values can still put 99 percent of its mass on one of them. Use a weighted model for a probabilistic claim.

| Rule | Question |
| --- | --- |
| `allow` | Are the observations determined by initial knowledge and permitted facts? |
| `budget b` | Can each baseline class produce at most $2^b$ different joint transcripts? |
| `preserve` | Is every originally possible value of this target still possible? |
| `retain` | Are at least $k$ distinct target values still possible in each final class? |

Every applicable rule must pass. `retain` grants no permission. A baseline that already violates the floor is invalid. `retain` accepts positive integer counts up to 4,294,967,295. The target can be a Bool, Int or Text expression, including a policy-local binding. The finite `.rsp` checker takes a declared view inside the current observer or coalition block, for example `retain 3 values of tier`.

## Composition is intersection before projection

For a concrete view, its cell $C$ is the set of all legal worlds producing it. Appending another observation $E$ replaces that cell with $C\cap E^{-1}(e)$. Projecting to the protected target yields a subset of its old support. Along every attainable history the number of remaining possibilities can only decrease. This proves three useful facts.

1. **Final traces suffice.** A violation at a prefix cannot be repaired by later answers. The same argument covers the empty prefix. Session and runtime initialization reject impossible floors before persisting state.
2. **Recipients compose by pooling evidence.** A coalition intersects its members' world sets before projecting to target values. Intersecting the already projected sets can give the wrong answer. If one member learns a Boolean mask and the other learns whether the mask equals a private bit, either alone leaves both bits possible, yet together they recover the bit. Declare the coalition explicitly.
3. **Proof reuse preserves the floor.** A release determined by the previous view changes no cell. Its minimum is identical, so [persistent specialization](persistent-specialization.md) can reuse the proof. A new distinction requires admission again. Denied proposals never become evidence for the next operation.

There is no additive charge for this rule. Two thresholds at 100 and 120 may each leave at least 100 possible values by themselves while their combination creates a group of just 20. Neither a count of calls nor a sum of the individual minimums captures that interaction.

## How the Rust compiler checks it

### Exact integer intervals

When the relevant expressions contain no arithmetic and the target depends on one signed integer, the compiler isolates each integer literal as a singleton and forms open gaps between adjacent literals. It uses 128-bit endpoints and counts, so a full signed 64-bit domain contains exactly $2^{64}$ values.

On any one gap, each expression in this fragment is constant or equals the input itself. Prove this by induction. A literal is constant. Comparing the input to any literal is constant on the gap. Boolean combinations are therefore constant, and a conditional picks a fixed branch. A new operator must satisfy this lemma before the interval path accepts it.

The compiler can thus classify a whole gap from its endpoints. It skips illegal intervals, groups the remaining ones by identical views and counts the target values in each group. Constant labels are deduplicated across disjoint intervals. A varying target contributes the whole gap once. Those values cannot overlap any literal or another gap. A varying view exposes a nonliteral input value uniquely, so the minimum is one.

Independent inputs can be factored out if neither assumptions nor observed columns couple them to the protected integer. The compiler proves the whole domain nonempty before using that factorization. It falls back when the product of the cut count and per-row work exceeds two million. It never estimates the minimum from random samples.

### Sums of bounded parts

A floor on a total and on one of its parts needs two inputs: `retain lender 1000 values of rest + pay;` with `rest` and `pay` each bounded. The interval path above needs one input, and the quantified path stops at 64. The [laminar checker](../compiler/src/runtime/bounded/laminar.rs) decides this shape over mathematical integers without a solver, for any count.

It applies when every input is an `Int` with both bounds inside signed 64-bit literals, every assumption, prior fact, permission and observation is a comparison of a sum of inputs (each coefficient 1, or each -1) with a literal, possibly negated, and every floor targets such a sum. The summed sets must be *laminar*: any two are disjoint or one contains the other. A balance with some named parts, or parts of parts, qualifies. Two overlapping sums such as `a + b` and `b + c` do not, and go to the other paths.

Children in the laminar tree partition their parent. Each comparison is constant on one interval of its own sum, so the checker cuts every sum at its literals and visits each product of intervals. Inside a product the reachable values of each sum are a contiguous range: propagate ranges from the parts up to each total, then back down, subtracting the siblings' ranges. A view is a union of products with the same answers, and the floor counts the union of their ranges. A product with an empty range is unreachable and skipped, which also proves the whole domain nonempty. Authority is accepted when an observation equals a permitted or known comparison, or its sum is exactly a disjoint union of permitted sums. Anything else is left to the other paths, as is work above 16 million set visits.

Run `cargo test --manifest-path compiler/Cargo.toml --locked --test laminar` to compare against exhaustive enumeration on 5,000 random policies, the signed 64-bit edges and a session that keeps its history after a denial. The [receipt example](../examples/receipts) shows the motivating case.

### General symbolic check

For $k\ge2$ a violation exists exactly when one reachable cell can be covered by at most $k-1$ target labels. Choose some legal representative $x$ and make its own target value the first label. The solver searches for

$$
\exists x\in D,\ell_2,\ldots,\ell_{k-1}.\quad
\forall y\in D,\quad V(y)=V(x)\Rightarrow
f(y)\in\{f(x),\ell_2,\ldots,\ell_{k-1}\}.
$$

Labels may repeat. A cell with fewer than $k$ distinct values supplies such a cover. Conversely any cover proves a violation, even if some labels are unused. This formulation needs only two symbolic executions. It handles coupled inputs, text and mathematical integers. A satisfiable violation denies release. An unsatisfiable violation establishes the requested lower bound.

The quantified path currently supports $k\le64$. An unsupported larger request, timeout, malformed solver reply or unknown result stops verification. A full interval proof can handle much larger counts. Developer commands report `minimum=N` for exact counts or an inequality for a threshold-only decision. Live runtime diagnostics omit model values and report only the admission outcome.

## Where the claim ends

The domain, prior knowledge, units and identity of the observers are part of the contract. Changing from whole coins to their smallest units can multiply the apparent count without helping anyone. A minimum count does not ensure contiguous support, equal probabilities, different people, or protection against unmodeled side information. Multiple targets checked separately do not guarantee uncertainty about a relationship between them. Declare that relationship explicitly when it matters.

The default runtime binds a fixed input tuple. For updates within one runtime, [declare a transition](changing-data.md) to check the floor for every earlier state as well as the current one. Separate installations, restored snapshots and changed observer identities still need an explicit shared history. Starting over does not undo what someone already learned.
