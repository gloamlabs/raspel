# Raspel · Symbolic disclosure analysis

**Design note 02** · [Compiler commands](../compiler/README.md) · [Typed core](type-effects.md) · [Executable examples](../examples/symbolic)

The finite checker evaluates a table. The symbolic checker asks whether a counterexample exists. Both implement the same deterministic disclosure contract. The symbolic path reads a trusted `.rpl` policy and a typed `.ras` program. The policy supplies predicates on inputs in place of a `worlds` list.

## 1. What is a possible world?

Let $x$ be a tuple of typed inputs. A predicate $D(x)$ describes feasible inputs. Types determine the product domain, and each `assume` conjoins a constraint. For a balance and a spending limit, one possible contract is

```text
input balance: Int;
input limit: Int;
assume balance >= 0 && limit >= 0;
observer merchant budget 1;
allow merchant balance >= limit;
```

With nonnegative signed 64-bit inputs, this admits $2^{126}$ ordered pairs. In mathematical integer mode it admits infinitely many. The compiler rejects an inconsistent domain instead of certifying a program vacuously.

For observer or group $Q$, define three tuples of expressions.

| Symbol | Source | Meaning |
| --- | --- | --- |
| $B_Q(x)$ | `knows` | Baseline information at the beginning of this analysis |
| $A_Q(x)$ | `allow` | Permitted distinctions, in addition to the baseline |
| $T_Q(x)$ | `reveal` | Ordered trace visible to the recipient |

Coalitions pool member baselines and observe the subsequence of all releases to their members. Their permissions and limits are declared independently. Standalone proofs start from the declared baseline. Encode known facts in the policy and include all releases charged to the same cumulative budget.

## 2. Authority is a relation on two executions

A single execution cannot say whether its result reveals more than a permitted view. Hold permitted information fixed and vary everything else. Violation means the following formula is satisfiable, suppressing the index Q.

$$
\exists x,y.\ D(x)\land D(y)\land B(x)=B(y)\land A(x)=A(y)\land T(x)\ne T(y).
$$

A satisfying assignment is a pair of inputs with equal permissions and different observations. Unsatisfiability means T factors through the pair (B,A). To construct that factor, choose a representative input for each feasible pair and return its trace. The absence of a violating pair makes the result independent of the representative.

For example, `if !(balance < limit) { "covered" } else { "short" }` is a function of the allowed predicate. Revealing `balance` itself is not. Neither proof needs to enumerate account balances.

The construction is an instance of [self-composition](https://www-sop.inria.fr/everest/Tamara.Rezk/publication/Barthe-DArgenio-Rezk.pdf), a standard way to express relational information flow through multiple executions of the same program.

## 3. A k-bit budget is a cardinality assertion

For every baseline value b, at most $2^k$ distinct traces may occur. Write $N=2^k+1$. Violation requires N feasible inputs with equal baselines and pairwise distinct outputs.

$$
\exists x_1,\ldots,x_N.\quad
\bigwedge_i D(x_i)\ \land\
\bigwedge_{i>1} B(x_i)=B(x_1)\ \land\
\bigwedge_{i<j} T(x_i)\ne T(x_j).
$$

**Equivalence.** Each satisfying assignment supplies N distinct labels in one baseline cell. Conversely, if a cell is too wide, select one representative for each of any N distinct labels. This proof holds even on an infinite input domain. The witness size depends on the permitted *output* count.

**Removing permutation symmetry.** A witness is a set of executions. When the trace has a total solver order, the checker can require
$T(x_1) <_{\mathrm{lex}} \cdots <_{\mathrm{lex}} T(x_N)$
instead of every pairwise disequality. Any witness can be sorted because all its worlds obey the same domain and agree on the baseline. Conversely, a strict chain has distinct entries by transitivity. Sorting the worlds leaves the order of slots inside each trace intact.

For $N>2$ the checker compares consecutive traces using false before true, ordinary integer order and the internal identifiers for closed text labels. On equal fields it proceeds to the next field. The full tuple includes presence flags and masked payloads. For two worlds or when a trace contains unrestricted Text it retains pairwise disequality. The ordering is solely a proof device and adds no ordering operation to the language.

In the wallet example, `age >= 18` and `age >= 21` yield exactly three possible pairs at a fixed date. A one-bit cap therefore fails. One possible witness consists of the ages 0, 18 and 21. No actual wallet data enters the analysis.

**Shortcut.** The checker computes two upper bounds inside each baseline cell. The first bounds the observed tuple. The second bounds the allowed facts, which determine the trace once authority has been proved. It uses the smaller result.

The [structural width pass](../compiler/src/symbolic/width.rs) gives each exact typed expression one value number. Its key includes the operation, type and ordered operand numbers. For order tests, `a < b` uses the key of `b > a`, and `a <= b` uses the key of `b >= a`. Strictness stays fixed and neither operand changes value. Inputs include their names and constants include their literal values. Sharing a number guarantees equal values. Equal partitions alone would be insufficient.

For each scope and tuple, mark its baseline values known, then walk the expression graph in dependency order. Constants and deterministic operations on already known operands become known for free. For a requested value that remains unknown, normally charge one bit for a Boolean or 64 bits for a machine integer and mark its value known. A remaining unbounded value gives no finite shortcut. Learning the result of a comparison never makes either operand known.

**Conditional labels.** Fix the baseline and the earlier charged answers. A known value has one possible label. If the two arms of a Text or Int conditional have at most $m$ and $n$ labels, their union has at most $m+n$. If the guard is fixed, only one arm can run in that cell and $\max(m,n)$ suffices. The maximum also suffices for identical value numbers. Apply this recursively and use a factor of $k$ for an observed result bounded by $k$ labels. Unknown or overflowing counts fall back to the type bound or an exact query.

For example, returning one of three labels such as `"low"`, `"mid"` and `"high"` from an unbounded integer costs at most two bits. Returning the integer itself on any branch can invalidate that bound. The actual label still matters. Two different constants selected by a secret guard may reveal one bit even though each arm alone is constant.

**Literal comparisons.** Group paid tests of the same value number against fixed literals. For integers, normalize $x<k$ and $x\ge k$ to the cut at $k$. The predicates $x>k$ and $x\le k$ split at $k+1$. Reversing the operands reverses the comparison. Compute the boundary in a wider integer type so even the successor of the largest machine integer has a representation. Equality and inequality against a given literal both isolate the same point. These identities apply to counting only. Each result keeps its own truth value.

For an integer source, the cuts partition its domain into intervals $I$. Let $P$ be the set of distinct integers singled out by equality or inequality. Each member of $P$ has its own pattern. All other integers in an interval share a pattern, and a cut separates any two different intervals. The resulting factor is

$$
|P| + \sum_I \mathbf{1}\{ |I| > |I \cap P| \}.
$$

For example, cuts at 0 and 2 put 0 and 1 in the same interval. Testing both points distinguishes them but adds only one new pattern. There is no third integer left in that interval. The compiler counts the points in each half-open interval with a sorted sweep. It clips intervals to the signed domain in machine mode. Since every literal fits in a signed word, one extra representative beyond each machine endpoint covers the infinite tails in mathematical mode. The count is exact for an unrestricted source. Assumptions or a restricted source expression can make it an upper bound.

Boolean tests have at most two patterns. Testing a string against 31 labels and their complements gives 62 answers but at most 32 patterns, including the case of no match. Comparisons between variable values do not qualify.

The [level indicator](../examples/native/bands.ras) emits sixteen flags. The [policy](../examples/native/bands.rpl) allows sixteen ordered thresholds. Only seventeen bands are possible, so the allowed tuple fits in five bits. The authority proof connects this bound to the routed program. An exact budget query alone would need 33 executions, beyond the solver copy limit.

The same bound applies to the observed flags when the policy allows the full reading instead of enumerating thresholds. For a recognized ordered choice, the selected comparison has exactly the same truth value in every world. When that comparison uses a literal, the width calculation counts its cut alongside direct comparisons of the same source. This applies both to bare flags and to the tests inside masked releases. Presence still has its own accounting. Authority checks and exact witness queries retain the original observations.

**Comparisons behind a shared guard.** A conditional release of a Boolean test produces a presence flag $g$ and a payload that equals the test when $g$ is true and a fixed constant otherwise. Group paid payloads with the same guard value number. For each source $s$ in a group, let $P_s$ count its possible literal comparison patterns as above. The group, including its presence flag, has at most

$$
1 + \prod_s P_s
$$

outcomes. When the guard is false the entire vector is fixed. When true each source contributes at most $P_s$ patterns, even if the guard depends on the source. The bound also works for a projection that omits the guard. It never treats a hidden test as known. A separate release of that test still needs accounting. Different guards that can vary within a baseline cell contribute separate factors.

For example, fourteen increasing thresholds of the same unrestricted integer have fifteen present patterns. One shared guard adds at most one absent pattern. Four bits suffice. With a fifteenth threshold and an independent guard there are seventeen possible transcripts, so four bits fail. An all-false present vector differs from absence.

**Guards determined by the baseline.** Fix a baseline value $b$. If $g$ is a function of the baseline, all worlds in this cell agree on $g$. The group is either always absent or always present. Its width in this cell is bounded by

$$
\max\left(1,\prod_s P_s\right)=\prod_s P_s.
$$

For instance, 31 ordered comparisons can produce 32 present patterns. If the observer already knows the guard, five bits suffice. If an independent guard is unknown, the same comparisons can produce 33 transcripts and exceed five bits.

For several such groups, form the union of their underlying tests and any unguarded tests of the same sources. Given $b$ and this joint pattern, every mask and output is determined. Grouping these tests together avoids charging the same distinction twice. This is an upper bound on the range. It gives the observer no right to read hidden values. Conversely, if the tests are determined by $b$ but the guard can vary, the two choices of guard still count even when no varying test remains.

The checker starts with the current scope's baseline and constants and follows deterministic expressions forward. Knowing both operands fixes their conjunction. Knowing only the conjunction does not in general fix either operand. This calculation excludes any values learned by charging the current tuple. A previous history can enter the baseline for a conditional step measurement, while the lifetime bound still uses the initial baseline.

The checker also counts the same tuple without grouping masked results and uses the tighter bound. This matters when the guard is already known or several guard expressions share a source. If the enabled product has already been rounded to $f \cdot 2^s$, adding one unit to $f$ covers the extra outcome since $2^s \ge 1$.

**Joint width.** Multiply the factors before converting the result to a whole number of bits. Consider three integer readings. Testing each reading against 0 and 1 distinguishes three cases per reading (negative, zero, positive). The six flags have at most $3^3 = 27$ joint patterns, so five bits suffice. Rounding each reading separately would charge six. If every combination is feasible, a four-bit cap fails with 17 distinct witnesses.

The compiler stores the product as $f \cdot 2^s$ with a 64-bit factor. If a multiplication overflows that factor, it shifts the product right and rounds **up**, increasing $s$ by the same shift. This may weaken the bound but can never discard a possible answer. The budget check uses $s + \lceil\log_2 f\rceil$. History measurement uses the trace cardinality directly to cap the exact search, even before authority has been established.

**Why this is safe.** Fix a baseline value. First enumerate the patterns of each literal comparison group and each shared guard group. Each group has a fixed bound across all inputs. For each combination, enumerate the remaining paid values in dependency order. At each step the conditional label bound holds given the baseline and earlier answers. Multiplying these branching bounds needs no independence assumption. Each requested column can be reconstructed from the paid values by induction on the graph.

The order here is for counting possible complete tuples only. The actual trace retains every slot in program order, and adaptive decisions still require their own prefix proofs. Each observer, coalition and capability starts with its own baseline. The bound never waives an external attempt charge.

For example, six releases of the same threshold predicate have a static upper bound of one bit. A five-bit cap would otherwise need 33 symbolic copies when the permission is a full integer. If the recipient already knows that integer, any deterministic function of it adds zero bits. These are sufficient bounds, not measurements of actual leakage.

**Limits.** The exact query uses $N-1$ ordered comparisons or $N(N-1)/2$ pairwise disequalities. This implementation limits that expansion to 17 copies, covering budgets up to four bits when the shortcut does not apply. Larger unresolved queries are inconclusive, never successful. This construction is related to [bounded quantitative information-flow problems](https://arxiv.org/abs/1112.4237).

### How releases compose

Let $W(T\mid B)$ be the supremum over feasible baselines $b$ of the number of possible traces $T$ in that cell. Use $+\infty$ for unbounded width. Define the worst-case disclosure cost as $L(T\mid B)=\log_2 W(T\mid B)$. This is a range bound. It gives no likelihood to a trace. The source language currently accepts integer caps on this real-valued quantity.

For two successive observations $T,U$, count the leaves of the observation tree at a fixed baseline. Each first answer $t$ branches into the set of second answers still possible after seeing $t$.

$$
|\{(T(x),U(x)): D(x), B(x)=b\}| =
\sum_{t \text{ feasible at } b}
|\{U(x): D(x), B(x)=b,T(x)=t\}|.
$$

Taking the largest branch width as an upper bound on each summand and then taking logarithms gives

$$
L((T,U)\mid B) \le L(T\mid B) + L(U\mid B,T).
$$

A repeated deterministic answer costs zero conditional bits. Two age thresholds give an example of strict inequality. Below age 18 only one second answer is possible. At age 18 or higher both second answers remain possible. The joint cost is $\log_2(1+2)\approx1.585$ bits, while the sum of the two worst-case bounds is two bits. Counting full traces recovers that difference.

For persistent use, the prior trace $H$ becomes part of the next baseline when calculating *additional* distinctions. A lifetime cap still applies to $(H,T)$ relative to the original baseline. Resetting that cap after every call would let a sequence of yes/no questions disclose an entire value. The [persistent session checker](persistent.md) links policy inputs across programs, checks lifetime obligations and compacts redundant steps. Standalone `prove` and `build` commands still analyze one program each.

## 4. Preservation needs a matching execution

A protected expression S must keep every initially feasible value possible after any observed trace. Let x specify the observed record and y a world with the same background and a candidate protected value. Preservation asks for a third world z that realizes both.

$$
\forall x,y\in D.\quad B(x)=B(y)\Rightarrow
\exists z\in D.\quad B(z)=B(x)\land T(z)=T(x)\land S(z)=S(y).
$$

**Constructing a match.** If the baseline determines the entire trace, take $z=y$. Otherwise the [support pass](../compiler/src/symbolic/support.rs) tries to build $z$ one input at a time. An input listed directly in the baseline agrees in both executions. Knowing a derived fact such as `x == y` does not fix either operand.

A required conjunction `assume p && q` is equivalent to two separate assumptions. The checker recursively splits these conjunctions. It keeps a conjunction under negation, inside a disjunction or in a baseline expression intact. Knowing that a conjunction is false leaves its individual operands uncertain.

Start with the varying inputs of the full trace, including presence flags and masked answers. Whenever an assumption or baseline expression uses a marked input, mark its other varying inputs too. Repeat to closure. Take the marked inputs from $x$ and the rest from $y$. The proof follows from three properties.

1. Every trace input comes from $x$ or agrees across both worlds. The whole trace therefore matches $T(x)$.
2. Each assumption and each baseline expression takes all its varying inputs from one legal world. Hence all assumptions hold, and the baseline matches because $B(x)=B(y)$. Both worlds also respect the same input types and integer bounds.
3. Once baseline agreement is established, the checker may reuse the exact values of known expressions. If a protected expression needs only those values and unmarked inputs, it evaluates to $S(y)$. The construction proves preservation for that expression. Each additional protected expression gets its own check.

For example, consider public mode `g` and assumptions `x >= 0 || g` and `secret == "red" || g`. With `g` already known, the checker can combine the observed reading `x` with any initially feasible `secret`. In contrast, a chain `x == y`, `y == z` connects the reading to `z`. The construction cannot justify preserving `z` after releasing `x`.

**Exact fallback.** If the construction cannot prove preservation, the compiler asks Z3 for the negation. A violation gives x and y for which no z exists. The third execution is universally quantified in that query, including its register equations under the domain guard. This alternation is more difficult for the solver than the two-execution authority check. A timeout or unknown answer is inconclusive.

**Example.** Let the team predicate be `north == day`. Seeing only the building still permits either team by varying the shift. Seeing only the shift has the symmetric property. Pooling the two fixes the predicate. The coalition can pass the authority and numeric budget tests while failing preservation.

### Minimum remaining support

The [retain rule](minimum-support.md) requires a lower bound on the number of distinct target values per reachable view. A prefix cell contains all the worlds of each of its refinements, so a lower bound on the final support holds on every prefix too. A constant baseline need not be assumed. The checker includes observer knowledge when forming cells.

## 5. Why one final trace suffices

Earlier traces are projections of the final trace in this fragment. If the final trace is a function of permitted data, every prefix is too. Projection can only merge output classes, so no prefix has larger width. Any z matching a final trace also matches each prefix. Thus final acceptance implies acceptance at every prefix, provided permissions, worlds, baselines and recipient identities are fixed.

For [adaptive questions](adaptive.md), the final trace includes presence tags. Each request decision additionally requires a proof using only its strict prefix.

This equivalence need not survive an observable change of policy, dynamic recipients or externally visible denials. The finite checker reports the first failing prefix. The symbolic checker reports a failing scope and obligation on the whole trace.

## 6. From registers to solver obligations

The Rust front end expands pure calls into a typed immutable register graph. For each symbolic execution it creates fresh inputs. In existential worlds it defines each live computed register directly in dependency order. The universally quantified preservation world instead binds its registers and includes their defining equations in the domain guard. Equality, comparisons, Boolean connectives and conditionals lower directly to solver operations. In particular, the result of `if g { a } else { b }` becomes `ite(g,a,b)`. A condition with identical branches leaks nothing through that result.

**Adequacy argument.** Fix a feasible input. The input registers are determined. If every earlier register agrees with concrete evaluation, the next constraint determines the same value by the corresponding total operation. Induct over the acyclic graph. The trace extracted from release registers agrees with the source trace. Together with the reductions above, unsatisfiability of the violation formulas suffices for the modeled contract. The argument assumes the translation, solver and backend are correct. It is not a mechanized compiler proof.

The compiler uses the [SMT-LIB interface to Z3](https://microsoft.github.io/z3guide/docs/logic/basiccommands/). Each query has a five-second solver timeout. Model printing repeats a satisfiable query to extract witnesses. Failure to obtain a conclusive solver result prevents binary generation. `VERIFIED` is a solver verdict under the model, not a portable proof certificate.

### Sharing the legal input domain

Authority checks in one verification share one fresh solver process. The compiler first checks the domain on two independent copies, or just one if there are no active scopes. Two copies can be identical, so this succeeds exactly when the original domain is nonempty. For each scope with observations the compiler then pushes its violation formula, checks satisfiability and pops the formula. Only the domain and register definitions remain for the next scope. A contradiction in one scope cannot hide a violation in the next.

**Order and Boolean choices.** A [dependency rule](../compiler/src/symbolic/order.rs) uses the Boolean order $0 < 1$. Suppose that $p$ and $q$ compare two integers against the same bound with the same direction and strictness. If a guard implies $p \ge q$ and its negation implies $p \le q$, then `if guard { p || q } else { p && q }` always returns $p$. The first arm takes the maximum and the second takes the minimum. Swapping the arms returns $q$. For instance, in the [level indicator](../examples/native/bands.ras), ordering the reading and pivot orders their flags at each threshold, even on a tie. This proves a dependency on the reading flag alone. It does not grant access to the reading. Native code generation still proves every proposed substitution separately against the original expressions.

Each pair starts with agreement on its own baseline and given facts. If every observation is a deterministic expression of those values and constants, the violation reduces to false. The compiler still submits that check and verifies that the domain is nonempty. Otherwise it compares the full tuples, using one equality per distinct typed value within each tuple. Both worlds include all inputs and assumptions and the transitive dependencies of the remaining checks. Unused definitions can be dropped because every legal input extends uniquely to all pure SSA definitions. This transformation affects only the proof, leaving every actual observation in place.

A separate batch tests history refinement. It uses each scope’s own baseline, retained prefix and proposed observations. The compiler keeps a proposal whenever any scope gains a distinction. Each individual observer with requests gets a separate strategy batch. Start with equality on that observer’s baseline. Before each request, assert equality on the additional observations strictly before its decision, including earlier presence flags and masked answers. Push the condition that the decision differs, check it and pop it. Only the prefix equalities persist. A request cannot justify itself with its own answer, a later release or another observer’s knowledge.

Paired checks with a `Text` input use ordinary `check-sat` with Z3’s `combined_solver.ignore_solver1` option. The batch shares a domain and keeps the exact request prefix for each check. Diagnostic witness replays for these inputs use the same option. A timeout while retrieving a witness is inconclusive. The five-second timeout per check and integer-only solver settings are unchanged.

Each batch requires a conclusive domain check and exactly one response per submitted check. Missing, malformed or extra answers stop the operation. A proven authority or request violation can deny a release even if another check returns `unknown`. Only a proven violation can identify a failing scope. A history split alone shows a new distinction and requires further checks. Unresolved checks never authorize a release. Exact width, preservation and diagnostic witness queries retain their separate obligations. No solver process or answers survive the operation.

**Projecting complete tuples.** For exact width and preservation, the compiler retains a subset of the baseline columns, then a subset of observations given that baseline. It walks exact typed values in dependency order. Constants and pure operations of values already fixed within the cell need no column. For any other requested value it retains the first occurrence and marks the value known. A result never makes its operands known. A later release of the full temperature can determine earlier flags in this proof, even though the flags could not determine the temperature.

Agreement on the retained columns implies agreement on every omitted column by induction over the register graph. The converse holds by projection. Thus both baseline equality and joint equality of baseline and transcript are unchanged. This also preserves the matching-world condition for every protected expression. The construction uses actual observations, including presence, without relying on authority or on numeric width bounds. It leaves stored slots, delivery and adaptive prefix checks intact.

**Regularly spaced integer thresholds.** The [tuple encoder](../compiler/src/symbolic/tuple.rs) groups comparisons of the same integer expression with literal bounds. Reversing operands or complementing a flag can change its value while preserving which pairs of executions agree on it. Sort the distinct cuts and consider a run $a, a+d, \ldots, b$ with verified spacing $d > 0$. Write $L=a-1$ and $v=\min(b,\max(L,x))$. The number of cuts passed by $x$ is

$$K(x) = \left\lfloor\frac{v-L+d-1}{d}\right\rfloor.$$

Below $a$ the label is zero. At each cut it increases by one and stays constant until the next cut. Thus two labels differ exactly when some observed cut separates the two inputs. For unit spacing the encoder uses $v$ directly since it differs from the count by a constant. A change in spacing ends the run. The encoder never inserts a missing cut and keeps isolated comparisons as individual flags.

The encoder treats the baseline and trace separately and retains other columns such as presence and masked payloads. Bounds use widened arithmetic, including the cut one beyond the maximum signed integer. The solver can order the resulting keys to count distinct traces. The program still emits the original values in source order.

**Irregular integer thresholds.** If a source needs more than eight columns or would take the tuple past two divisions, the encoder keeps the sorted distinct cuts for that source. These limits control solver work. Both encodings induce the same equality relation.

For cuts $k_1 < \ldots < k_n$, the equivalence classes are

$$(-\infty,k_1),\ [k_1,k_2),\ \ldots,\ [k_n,+\infty).$$

Two inputs agree on every flag exactly when they lie in the same interval. For width, the solver tests agreement at every cut. A tie defers to the next column. Otherwise the order of the two source values is the order of their disjoint intervals. This gives a strict order on classes even when a class contains many integers.

For preservation, let $x$ supply the transcript, $y$ the protected value and $z$ a possible match. Before quantifying over $z$, the solver chooses adjacent endpoints enclosing the source value in $x$. Each tail has a special endpoint that disables the corresponding bound. The interval is unique, so this choice cannot exclude a valid match. For baseline cuts, $y$ must also lie in the chosen interval. For trace cuts, $y$ remains unrestricted. The solver then asks whether every legal $z$ fails to match the intervals, the remaining columns or the protected value. Each interval costs at most two comparisons against the source in $z$, regardless of how many cuts are in the program. Endpoint choices remain linear in the number of distinct cuts.

Queries for distinct transcripts use the dependencies of the projected baseline and observation tuples, along with every input and assumption. All copies use the same slice so literal labels agree and witnesses still report even unused inputs. For quantified preservation the roots are the two projected tuples and the original protected value. All three worlds use the same dependency slice, including the universally quantified world. Dropping an unused definition preserves the support question because every legal assignment of the inputs has a unique extension to the omitted registers.

On a verbose authority denial, the compiler checks message presence separately from payloads. Under equal baseline and permissions, each distinct presence expression gets an independent check in source order. The diagnostic reports the first tag that can differ. If all tags agree it reports a difference in the complete tuple. The witness includes every declared input in both worlds. Runtime admission skips this diagnostic batch.

## 7. Mathematical integers and real execution

[Private arithmetic](private-arithmetic.md) explains the solver-free affine and threshold checks, the extra syntax in mathematical mode and the obligations for general solver queries.

Default proofs and builds restrict Int inputs to the signed 64-bit range. `prove --math-int` removes these input bounds. Literals still use the source language's range. The native backend always repeats its own machine-domain analysis. For example, `x > 9223372036854775807` is constant for machine integers and informative over mathematical integers.

Restricting a domain cannot create a new violating authority pair or a new budget witness. Preservation is subtler. Restriction may remove the third world needed to preserve a fact. Rechecking the actual deployment domain is consequently essential.

For example, take two Booleans x and y and an integer n. Assume `!x || y || n > 9223372036854775807`. Release x and require that y keep both possible values. With mathematical integers, the combination x=true and y=false is feasible by choosing n large enough. On a signed 64-bit machine that combination disappears. Observing x=true then forces y=true. The [build regression test](../tests/test_symbolic.py) exercises this distinction.

Text admits equality, inequality and selection. With no Text inputs, each possible result comes from a literal. Assign each distinct literal an integer identifier in first-occurrence order, using the same table in every world. Literal encoding is injective, selection returns the chosen identifier and equality of identifiers is equivalent to equality of the original labels. This includes the third world used for preservation. These identifiers are internal to the solver. The source type checker still separates Int and Text, and the native executable returns the original labels.

When any input has type Text, the solver uses strings so it can represent values different from every literal. Native inputs are UTF-8 lines and text literals are printable ASCII without escapes. Equality patterns on finitely many values and literals can be represented in either domain by assigning distinct fresh strings to the other classes. This argument would require revision for length, indexing or ordering operations.

The generated executable validates input count, types and assumptions before printing any release. It emits all recipients' records to one developer console, with quoted Text values. Only run it as a demonstration with synthetic data. Separate delivery, input-error observability, timing, side channels and rollback-resistant history are outside this claim.

## 8. A predicate is not a probability measure

A domain predicate determines feasibility. It does not determine relative frequency. Even a countably infinite collection of integers has no uniform distribution giving equal mass to every member. A valid posterior calculation needs a measure and a model of correlations.

The symbolic parser rejects `weights` and `max_lift`. Use the [weighted finite checker](checker.md#weighted-observations) for those contracts. A future symbolic probability backend must integrate or bound the mass of each observation class. It cannot safely replace a probability bound with satisfiability alone.

## 9. Differential validation

[The integration tests](../tests/test_symbolic.py) compare all sixteen two-input Boolean functions under four policy families to the independent finite checker, including baseline-relative and support constraints. Other tests exercise quantified group checks, native input guards, inconsistent assumptions, exact integer boundaries, unsupported policies and missing solver behavior. A 256-input test compares a conjunction with its De Morgan dual. It has $2^{256}$ possible assignments, but the authority obligation requires only two symbolic executions. This test illustrates the representation advantage on a structured formula. It gives no general polynomial-time guarantee.
