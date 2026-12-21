# Specializing a disclosure with a known guard

[Planner](../compiler/src/native/plan.rs) · [Knowledge check](../compiler/src/symbolic.rs) · [LLVM lowering](../compiler/src/native/llvm/known.rs) · [Benchmark](../benchmarks/native.py) · [Persistent specialization](persistent-specialization.md)

Suppose a sensor releases a record of 256 readings when a maintenance window is open. The published schedule already tells every observer whether the window is open. The readings remain private while it is closed. Can an evaluator skip the readings entirely on that path?

There are two obligations. First, the decision to skip must disclose zero additional information at the point when it becomes observable. Second, the evaluator must implement the exact original program, including every absent slot. The first obligation concerns the observer's knowledge. The second concerns the program's values.

## Treat the execution path as an observation

Let $D$ contain the legal machine inputs satisfying all policy assumptions. For each declared scope $q$, let $B_q(x)$ be its initial knowledge and $T_{q,<t}(x)$ its transcript before an event at time $t$. Set $K_{q,t}=(B_q,T_{q,<t})$. Two legal inputs are indistinguishable to $q$ at $t$ when they agree on $K_{q,t}$.

For a deterministic path choice $P$, define its worst additional disclosure at that instant by

$$
\Delta_q(P\mid K_{q,t}) =
\log_2 \max_{k\in K_{q,t}(D)}
\left|\{P(x):x\in D,\ K_{q,t}(x)=k\}\right|.
$$

This counts distinctions inside an existing knowledge cell. It is a local measure. The compiler still verifies the original program's entire transcript and budget.

**Zero-disclosure criterion.** For nonempty $D$, the following are equivalent.

1. $\Delta_q(P\mid K_{q,t})=0$.
2. For all $x,y\in D$, agreement on $K_{q,t}$ implies $P(x)=P(y)$.
3. There is a function $f_q$ on the reachable knowledge values with $P=f_q\circ K_{q,t}$.

*Proof.* Zero bits means that every nonempty cell has exactly one path value. This is precisely the implication in statement 2. Assign that unique value to $f_q(k)$ in each cell. This gives statement 3. Such a function makes the set of paths in each cell a singleton. $\square$

Consequently, for every prior on the legal inputs, $H(P\mid K_{q,t})=0$ and $I(X;P\mid K_{q,t})=0$. Conditioning on the path leaves the posterior distribution over inputs unchanged given the current view. This also preserves the support and best single-guess success probability in each cell. A profile in which the flag is almost always false does not establish any of these facts.

**Composition.** Suppose each additional path event factors through the view already held at its own position and all original observations remain pointwise equal. Induction over the events shows that the augmented prefix can be reconstructed from the original prefix. Deleting the new events gives the reverse map. The two prefixes therefore induce identical partitions for each scope. This statement is conditional on observing only the modeled events. It also applies to a sequence of calls where the stated baselines really are available at each call.

## Timing changes the proof obligation

The new branch runs **before the first release**. Its knowledge argument is $B_q$ alone. The presence bit in a future slot, an `allow` declaration, the eventual transcript and the caller's private inputs cannot supply this proof.

| Legal inputs | Observer's baseline | Release | Early branch | Extra path bits |
|---|---|---|---|---:|
| Both values of `g` | Empty | May reveal `g` | `g` | 1 |
| Both values of `g` | `!g` | May reveal `g` | `g` | 0 |
| `x == y` | `y >= 0` | May reveal `x >= 0` | `x >= 0` | 0 |
| Independent `x` and `y` | `y >= 0` | May reveal `x >= 0` | `x >= 0` | 1 |

A coalition may know a path while one member cannot determine it. For example, if Alice knows `g` and Bob knows nothing, their combined view determines `g`. A shared clock could still give Bob one bit. The compiler checks every scope individually, including observers who receive no slots.

## How the Rust compiler decides

The optional `--specialize-known` mode applies to `object` and `llvm`. Ordinary proof and admission run first. The planner considers 64 through 256 guarded Boolean or integer slots. Each must have the same guard by exact typed value numbering and the front end's original zero-padded selection. The size bounds are empirical. Small records can take longer with the additional branch.

1. Follow pure dependencies from the guard, stopping at each scope's own known values and constants. Reuse the existing symbolic determination check. No solver call is needed if all scopes succeed structurally.
2. For the remaining scopes $U$, build two legal copies of the inputs and ask whether any scope can distinguish them by the path alone.

$$
D(x)\land D(y)\land
\bigvee_{q\in U}\left(B_q(x)=B_q(y)\land g(x)\ne g(y)\right).
$$

3. A single `unsat` result establishes the implication for every remaining scope. A witness or `unknown` keeps the ordinary plan. Solver failures and malformed replies stop the build. A rejected program never reaches this optional pass.
4. For an accepted guard, remove the outer selections together, retain their visible operands, and rebuild the live slice from those operands, the common guard and the original assumptions. This replaces the ordinary speculative search on that tuple. An expensive visible expression could therefore benefit more from the default optimizer.

The compiler prints `specialized=1` when it selects the path, otherwise `specialized=0`. The `guard_queries` count is separate from `queries` for optional value rewrites. Neither count includes mandatory policy verification.

## Exact output and memory behavior

The original slot at position $i$ is $(g,\operatorname{ite}(g,v_i,0))$. For $g=0$, the complete output is $2n$ zero words. For $g=1$, it is the ordered concatenation of $(1,v_i)$. The two cases exhaust canonical Boolean inputs. In particular, $(1,0)$ remains distinguishable from $(0,0)$. Recipients, order, and every projected prefix are unchanged.

The generated function validates buffer shape, every Boolean encoding and every assumption before selecting the path. Rejection returns 2 without writing output. The absent path zeroes exactly $16n$ bytes. Payload-only integer loads are deferred in the IR. Inputs needed for validation or the guard still have to be read. The caller must supply valid buffers on both paths.

For contiguous signed fields the visible path reads and interleaves pairs directly when the source fields and output ranges are disjoint. If they intersect, the evaluator copies the fields to private scratch space before the first store. At 256 fields this costs at most 2,048 bytes of explicit scratch space. A final unpaired field uses one scalar load. Other eligible tuples use the ordinary visible computation with the common guard fixed true. The host linker may resolve LLVM copy and zero-fill intrinsics to system routines.

## Deployment boundary

This argument covers the new path choice and the original output transcript. It assumes a trusted native caller, public buffer layout and overlap, and truthful `knows` declarations for every party that can observe the choice. If an external observer can measure execution and has no corresponding policy view, leave the option off. Adding `knows` changes the model. It must describe a real preexisting fact.

The proof does not bound wall-clock time, cache or speculative behavior, faults, compiler-introduced machine branches, library implementations, or a malicious host. Neither mode promises constant-time execution. The native function has no persistent ledger or delivery authority. Capability policies still require the runtime. This optimization does not alter Wasm, isolated workers or the runtime.

## Reproduce

From the repository root with Clang, Rust and Z3 available, build the compiler and compare the same policy and data across variants.

```sh
cargo build --release --locked --manifest-path compiler/Cargo.toml
d=$(mktemp -d)
for p in 0 50 100
do
  python3 benchmarks/native.py --kernel redact --known-guard --slots 256 \
    --guard-percent "$p" --samples 24 --builds 3 --json "$d/known-$p.json"
done
```

Here `--known-guard` deliberately generates a synthetic policy where the sole observer knows the input flag. All Raspel builds consume that same policy. The benchmark checks that specialization actually happened for eligible widths. The Rust and C controls include direct selection, explicit masking, streaming with overlap handling and fully unrolled streaming. The last variant writes every field explicitly in generated C and Rust sources. The checked C driver exercises both flag values even for single-valued timing distributions.

Use the flag on your own existing policy with `raspelc llvm --specialize-known policy.rpl program.ras -o program.ll`. Inspect the diagnostic, then look for the `visible` and `absent` blocks. If the proof fails, inspect the real observer baselines before considering any policy change.
