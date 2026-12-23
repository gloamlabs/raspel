# Raspel · A type and effect calculus for the finite core

**Design note 01** · [Run the compiler](../compiler/README.md) · [Baseline semantics](../paper/foundations.md)

This note develops the unconditional core. [Adaptive disclosure](adaptive.md) extends the effect with guarded messages, stops and recipient decisions.

What is the smallest useful effect of a computation that may disclose information? Consider three expressions.

```text
north
east
if east { "ready" } else { "ready" }
```

In the four-world dispatch model, the first two are both Boolean and each has two possible answers. Only the first is authorized for the courier. The third inspects an unauthorized input but always returns the same value. Its observable answer is constant. We need a value type, a meaning for the returned values and a rule that turns observation into a change of knowledge.

## 1. The two judgments

Fix a trusted model $M$ with nonempty finite world set $\Omega$, input columns, observer declarations and optional positive weights. Let $\Gamma$ map variables to pairs of ordinary types and value columns. $\Phi$ contains earlier pure function definitions. Write

$$
M;\Phi;\Gamma \vdash e : \tau \triangleright v
\qquad v:\Omega\to\llbracket\tau\rrbracket .
$$

This expression judgment computes a column and has no external effect. Ground types are Bool, Int and Text. A column is an exact denotation on the model. It need not be injective. The compiler builds typed operations in Rust and evaluates the columns in the driver.

The statement judgment takes a store $\sigma$ of current individual histories and produces a new store and an ordered sequence of observations.

$$
M;\Phi;\Gamma;\sigma\vdash s\Rightarrow \Phi';\Gamma';\sigma'\;!\;\epsilon .
$$

A release effect is a pair $(o,v)$ of recipient and value column. The empty sequence is the identity. Sequence composition is ordered concatenation. Interpretation of an effect is a **partial state transformer**. It either produces the next histories or reports a denial at a specific prefix. A scalar cost would lose the distinction between two equal releases and two complementary releases.

## 2. Pure expressions

Let $\overline a$ denote the constant column returning $a$ at every world. Variable lookup retrieves the pair in the environment. Each declared input is bound to a converted model column before evaluation.

$$
\frac{a\in\llbracket\tau\rrbracket}{a:\tau\triangleright\overline a}
\qquad
\frac{\Gamma(x)=(\tau,v)}{x:\tau\triangleright v}
$$

We suppress the common context below. Equality requires two arguments of the same type. Ordering compares Int values. Boolean operations take Bool values. Every operator is total on its declared domain.

$$
\frac{e_1:\tau_1\triangleright u\quad e_2:\tau_2\triangleright v\quad
 f:\tau_1\times\tau_2\to\tau}
{f(e_1,e_2):\tau\triangleright(w\mapsto f(u(w),v(w)))}
$$

### A branch is a selection

$$
\frac{g:\mathrm{Bool}\triangleright p\quad a:\tau\triangleright u\quad b:\tau\triangleright v}
{\mathrm{if}\ g\ \{a\}\ \mathrm{else}\ \{b\}:\tau\triangleright(w\mapsto\mathrm{select}(p(w),u(w),v(w)))}
$$

Pointwise selection is crucial. A guard can be the sole source of disclosure when the arms return different literals. Equal arms erase the guard from the result. Neither a rule that ignores the guard nor one that always charges it captures both programs exactly.

Let $P(v)$ be the partition induced by equal labels in column $v$. Selection always satisfies

$$
P(\mathrm{select}(p,u,v))\preceq P(p)\vee P(u)\vee P(v).
$$

Equality need not hold. The right side is a possible conservative summary for a later symbolic compiler. The finite implementation computes the left side.

### Why retain actual values until release?

On two independent Boolean inputs, `north` and `!north` induce the same partition. In the context `x == north` the first always yields true and the second always false, so both are constant. But the context `x && north` separates the two cases: substituting `north` reveals north, while substituting `!north` yields a constant. The missing information is the correspondence between labels. An exact expression summary must preserve it. After an output enters a passive observer's history, only the distinctions are needed for the policies here.

### Functions

A definition such as `fn fits(limit: Int, price: Int) -> Bool { price <= limit }` starts with a fresh value environment containing its typed parameters and a function environment containing earlier definitions. Check local `let` bindings in order, extending that environment one name at a time. At a call, check arity and types, substitute the argument columns simultaneously for the parameters and evaluate the body. Arguments may share a column. Locals stay within that call. There is no recursion or ambient capture. The latent external effect is empty. A call can still compute a highly informative value.

$$
\frac{\Phi(f)=(x:A,e:B)\quad d:A\triangleright u\quad [x\mapsto(A,u)]\vdash e:B\triangleright v}
{f(d):B\triangleright v}
$$

## 3. From computed values to effects

An immutable `let` extends the environment and leaves the store unchanged. A `reveal` emits one observation with a fixed individual recipient. Its candidate state is

$$
\sigma^*(i)=
\begin{cases}
\sigma(i)\vee P(v) & i=o,\\
\sigma(i) & i\ne o .
\end{cases}
$$

For a declared group $Q$, derive $H_Q$ by joining all member histories. Its baseline $B_Q$ is the corresponding join of original baselines. Write $\mathrm{OK}_M(\sigma^*)$ when each declared individual and group satisfies every applicable condition below.

| Check | Exact condition |
| --- | --- |
| Authority | Every pair of worlds equal on baseline and allowed views remains equal in the candidate history. |
| Width | Each baseline cell contains at most $2^{k_Q}$ distinct candidate transcripts. |
| Support | Each candidate cell retains every protected value possible in its parent baseline cell. |
| Posterior lift | For each target, no candidate posterior exceeds the declared rational multiple of the corresponding conditional prior. |

$$
\frac{e:\tau\triangleright v\quad o\in\mathrm{Observers}(M)\quad\mathrm{OK}_M(\sigma^*)}
{\sigma\vdash\mathrm{reveal}\ e\ \mathrm{to}\ o\Rightarrow\sigma^*\;!\;[(o,v)]}
$$

Absence of a valid premise causes a diagnostic. A program is rejected at its first failed release. In particular, the code under analysis cannot grant permission to a computed expression by assigning it the same name as an allowed view. Authority belongs to the independently supplied model.

## 4. Sequencing and soundness

Let $\mathcal{T}_\epsilon$ interpret the ordered release list. It is undefined on the first denied prefix. For two lists $a,b$,

$$
\mathcal{T}_{a\mathbin{+\!\!+}b}=\mathcal{T}_b\circ\mathcal{T}_a .
$$

Ordinary function composition is associative, including propagation of failure. Joining fixed views commutes at the partition level, but reordering the emitted records can change the trace and the first diagnostic. No reordering of visible releases is assumed.

**Lemma 1 · Expression adequacy.** For any well-typed expression and declared world, evaluation of the inferred column at that world equals concrete expression evaluation.

**Proof.** The input and constant cases follow by construction. Each primitive is lifted pointwise. The induction hypothesis on the guard selects the same arm, and the selected arm agrees by induction. An inlined call renames registers and substitutes argument registers for their corresponding parameters. Induct on function declaration order and the body structure. Both arms are safe to compute eagerly because all expressions here are pure and total.

**Lemma 2 · Trace adequacy.** The projection of the first j inferred effects to any observer gives exactly the ordered observations made by the source program at each world up to release j.

**Proof.** A binding or definition emits no record. At a release, the receiver is fixed and Lemma 1 supplies the value. Append this record to the previous trace and apply induction. The program cannot branch around a release or select a recipient dynamically.

**Theorem · Modeled prefix safety.** If the driver accepts a program from the declared baseline, every release prefix of its modeled traces satisfies all declared individual and group policies.

**Proof.** The starting partitions equal their baselines. For the induction step, Lemma 2 identifies the next actual observation with the inferred column. Joining that column yields precisely the partition of the extended transcript. Group joins give the partition of the pooled trace. The release rule requires every candidate constraint before advancement. Induct over the finite program.

The proof concerns the mathematical fragment. It assumes the model covers all relevant inputs and observations. A differential check also runs the generated executable for every declared world and compares its records with the predicted traces. This tests the implementation on the supplied model. It is not a machine-checked proof of the compiler or the Rust toolchain.

## 5. Limits and the next rule

The finite compiler driver analyzes one invocation from the model baseline. The Rust [symbolic session checker](persistent.md) can check a sequence of typed programs against one fixed policy. The persistent `raspel.py` session checker remains a separate tool. A repeated external call cannot safely assume the original budget has reset. Native simulation prints every recipient's record to its developer and embeds input cases. It does not enforce isolation, erase secret state or model timing and resource consumption.

A future conditional statement with effects needs a stronger rule. For example, an absent message can disclose a branch when a recipient knows an answer was due. Such a rule needs an explicit observation alphabet for silence, order and timing, plus a trace for each branch. The present grammar excludes conditional statements with effects rather than treating an absent record as free.

A future effectful function can be represented by a map from argument columns to a result column and an ordered list of releases. Check that list in the caller’s incoming store. A fixed number of bits on the function type cannot encode whether the caller has already observed the same answer.

## 6. A branch rule for total programs with fixed slots

This section studies an extension of the finite grammar, following
[Cyril's proposal in #21](https://github.com/gloamlabs/raspel/pull/21).
Consider pure total expressions, sends to fixed recipients, sequencing,
and conditionals. Every subexpression has a labelled result column over
the original worlds. Sequence evaluates left to right and returns the
second result. A conditional returns the selected arm's value. A send
returns unit. There is no mutable store, early exit, failure or recursion.

Give each syntactic send a distinct slot in evaluation order, placing
the then slots before the else slots. Each recipient observes its own
slots, with a distinct absent symbol for skipped sends. A single constant
termination marker follows the whole trace. Neither durations nor host
actions are observations in this model.

Write R for the possible recipients of sends and D(o) for an observer's
summary view. A missing view is constant. The rules are as follows.

* Pure expressions contribute no recipients or disclosures.
* A send includes the effects of evaluating its argument, adds its recipient
  even for a constant message and joins the argument's labelled value into
  that recipient's summary.
* Sequence takes the union of recipients and joins summaries pointwise.
* A conditional includes the guard and both arms' effects in the same way.
  It also joins the guard value into the summary for every recipient in
  either arm. Retain the pointwise selected result for subsequent uses.

**Claim.** For each observer, agreement on D(o) implies identical slot
traces. Every observer with a slot belongs to R.

**Proof.** Induct on expressions, proving both statements together.
A pure expression has no slots. A send preserves the argument's slots
by induction and adds exactly the declared recipient. Agreement on the
payload column makes the new slot equal. In a sequence, agreement on the
join implies agreement on both summaries, so concatenation preserves
equality and the union covers the slots.

For a conditional, the guard's own slots agree by induction. An observer
outside the union of the arms' recipient sets sees no arm slots by coverage.
For every other observer the summaries include the guard, so the same arm
runs in both worlds. Its slots agree by induction and the opposite arm's
slots are absent in both. The union covers all slots. The final marker
is constant. Joining a baseline or pooling member summaries preserves
the implication by componentwise agreement.

Two different constant payloads induce identical partitions in isolation.
Retaining their labels until selection is essential for a later send.
Likewise a conditional send of a constant can reveal its guard by silence.
The [symbolic regression test](../tests/test_symbolic.py) enumerates all
16 two-input guards with two choices of payload and checks pooled transcript
counts independently. The argument does not establish soundness for
variable termination, foreign callers or observations outside this model.
