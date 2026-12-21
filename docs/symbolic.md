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

In the wallet example, `age >= 18` and `age >= 21` yield exactly three possible pairs at a fixed date. A one-bit cap therefore fails. One possible witness consists of the ages 0, 18 and 21. No actual wallet data enters the analysis.

**Shortcut.** The checker computes two upper bounds inside each baseline cell. The first bounds the observed tuple. The second bounds the allowed facts, which determine the trace once authority has been proved. It uses the smaller result.

The [structural width pass](../compiler/src/symbolic/width.rs) gives each exact typed expression one value number. Its key includes the operation, type and ordered operand numbers. Inputs include their names and constants include their literal values. Sharing a number guarantees equal values. Equal partitions alone would be insufficient.

For each scope and tuple, mark its baseline values known, then walk the expression graph in dependency order. Constants and deterministic operations on already known operands become known for free. For a requested value that remains unknown, normally charge one bit for a Boolean or 64 bits for a machine integer and mark its value known. A remaining unbounded value gives no finite shortcut. Learning the result of a comparison never makes either operand known.

**Conditional labels.** Fix the baseline and the earlier charged answers. A known value has one possible label. If the two arms of a Text or Int conditional have at most $m$ and $n$ labels, their union has at most $m+n$. If the guard is fixed, only one arm can run in that cell and $\max(m,n)$ suffices. The maximum also suffices for identical value numbers. Apply this recursively and charge $\lceil\log_2 k\rceil$ bits for an observed result bounded by $k$ labels. Unknown or overflowing counts fall back to the type bound or an exact query.

For example, returning one of three labels such as `"low"`, `"mid"` and `"high"` from an unbounded integer costs at most two bits. Returning the integer itself on any branch can invalidate that bound. The actual label still matters. Two different constants selected by a secret guard may reveal one bit even though each arm alone is constant.

**Ordered thresholds.** Group paid comparisons of the same integer value number against integer literals using $<,\le,>,\ge$ in either orientation. Each Boolean changes at most once as that integer increases. Thus $m$ comparisons have at most $m+1$ joint answers, even with mixed directions and inclusive endpoints. Charge $\lceil\log_2(m+1)\rceil$ bits for the group. Each additional comparison increases the charge by one exactly when the new count is a power of two. Equality tests and comparisons between two variable values stay outside this rule.

The [level indicator](../examples/native/bands.ras) emits sixteen flags. The [policy](../examples/native/bands.rpl) allows sixteen ordered thresholds. Only seventeen bands are possible, so the allowed tuple fits in five bits. The authority proof connects this bound to the routed program. An exact budget query alone would need 33 executions, beyond the solver copy limit.

**Why this is safe.** Fix a baseline value. Each requested column can be reconstructed from the tuple of paid values by induction on the graph. Thus the number of possible observation tuples is at most the product of the individual and grouped cardinality bounds. The order here is for counting possible complete tuples only. The actual trace retains every slot in program order, and adaptive decisions still require their own prefix proofs. Each observer, coalition and capability starts with its own baseline. The bound never waives an external attempt charge.

For example, six releases of the same threshold predicate have a static upper bound of one bit. A five-bit cap would otherwise need 33 symbolic copies when the permission is a full integer. If the recipient already knows that integer, any deterministic function of it adds zero bits. These are sufficient bounds, not measurements of actual leakage.

**Limits.** The exact query contains $N(N-1)/2$ trace comparisons. This implementation limits that expansion to 17 copies, covering budgets up to four bits when the shortcut does not apply. Larger unresolved queries are inconclusive, never successful. This construction is related to [bounded quantitative information-flow problems](https://arxiv.org/abs/1112.4237).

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

The compiler asks Z3 for the negation. A violation gives x and y for which no z exists. The third execution is universally quantified in that query, including its register equations under the domain guard. This alternation is more difficult for the solver than the two-execution authority check. A timeout or unknown answer is inconclusive.

**Example.** Let the team predicate be `north == day`. Seeing only the building still permits either team by varying the shift. Seeing only the shift has the symmetric property. Pooling the two fixes the predicate. The coalition can pass the authority and numeric budget tests while failing preservation.

## 5. Why one final trace suffices

Earlier traces are projections of the final trace in this fragment. If the final trace is a function of permitted data, every prefix is too. Projection can only merge output classes, so no prefix has larger width. Any z matching a final trace also matches each prefix. Thus final acceptance implies acceptance at every prefix, provided permissions, worlds, baselines and recipient identities are fixed.

For [adaptive questions](adaptive.md), the final trace includes presence tags. Each request decision additionally requires a proof using only its strict prefix.

This equivalence need not survive an observable change of policy, dynamic recipients or externally visible denials. The finite checker reports the first failing prefix. The symbolic checker reports a failing scope and obligation on the whole trace.

## 6. From registers to solver obligations

The Rust front end expands pure calls into a typed immutable register graph. For each symbolic execution it creates fresh input variables and adds one defining equation for every computed register. Equality, comparisons, Boolean connectives and conditionals lower directly to solver operations. In particular, the result of `if g { a } else { b }` becomes `ite(g,a,b)`. A condition with identical branches leaks nothing through that result.

**Adequacy argument.** Fix a feasible input. The input registers are determined. If every earlier register agrees with concrete evaluation, the next constraint determines the same value by the corresponding total operation. Induct over the acyclic graph. The trace extracted from release registers agrees with the source trace. Together with the reductions above, unsatisfiability of the violation formulas suffices for the modeled contract. The argument assumes the translation, solver and backend are correct. It is not a mechanized compiler proof.

The compiler uses the [SMT-LIB interface to Z3](https://microsoft.github.io/z3guide/docs/logic/basiccommands/). Each query has a five-second solver timeout. Model printing repeats a satisfiable query to extract witnesses. Failure to obtain a conclusive solver result prevents binary generation. `VERIFIED` is a solver verdict under the model, not a portable proof certificate.

### Sharing the legal input domain

Authority checks in one verification share one fresh solver process. The compiler first checks the domain on two independent copies, or just one if there are no active scopes. Two copies can be identical, so this succeeds exactly when the original domain is nonempty. For each scope with observations the compiler then pushes its violation formula, checks satisfiability and pops the formula. Only the domain and register definitions remain for the next scope. A contradiction in one scope cannot hide a violation in the next.

A separate batch tests history refinement. It uses each scope’s own baseline, retained prefix and proposed observations. The compiler keeps a proposal whenever any scope gains a distinction. Both batches require exactly one conclusive response for the domain and one per submitted scope. Missing, unexpected, extra or unknown responses stop the operation. Request strategy, exact width, preservation and diagnostic witness queries retain their separate obligations. No solver process or answers survive the operation.

## 7. Mathematical integers and real execution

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
