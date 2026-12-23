# Lift under uncertainty about the weights

The finite Python checker accepts `max_lift_robust <target> <limit> <epsilon>`
in an observer or coalition with explicit positive world weights. Use an integer
or fraction at least one for the limit. Epsilon is in [0, 1) and accepts decimal
or fractional notation. Both comparisons are exact. The Rust symbolic checker
does not support weighted policies.

For example, run the [independent bits example](../examples/robust_lift.rsp).

```sh
session=$(mktemp -d)
python3 raspel.py init examples/robust_lift.rsp "$session/demo.sqlite"
python3 raspel.py step "$session/demo.sqlite" signal reader
```

The declared lift is 1. The robust check denies the step. With epsilon 1/2,
a contaminant placing 1/9 on a and 8/9 on d changes the weights from
(1,2,2,4) to proportional weights (2,2,2,12). Seeing signal 0 raises the
probability of secret 0 from 2/9 to 1/2, a lift of 9/4. Every single-world
contaminant gives a maximum of only 2. A denial reports a violating lift.
It need not be the maximum.

## Exact threshold decision

Let P be the normalized weights and Q any probability distribution over the
declared worlds. Check every distribution (1−ε)P + εQ. With total weight T,
this is equivalent to adding mass E = Tε/(1−ε) in any proportions before
normalizing. E is global, even when an observer knows the baseline.

Fix a baseline cell of mass B. Within it let H be the mass of one cumulative
transcript, S the mass of one target value and A their joint mass. Only
nonempty intersections can violate the limit. If the events cover the cell,
then HS − BA = (H−A)(S−A) ≥ 0 under every reweighting, so lift is at most 1.

Otherwise, transfer any added mass outside the baseline into the part of the
cell in neither event. This increases B alone. Transfer any added mass in
H alone to the intersection. H stays fixed and A/S can only increase.
The symmetric move works for S alone. Thus it suffices to place x in the
intersection and E−x in neither. These moves are feasible on the declared
support, and each pair can be checked separately since one violation suffices.

For a limit L the decision reduces to testing whether

    L(H+x)(S+x) − (B+E)(A+x) ≥ 0

throughout [0,E]. The quadratic is convex. Its minimum occurs at
((B+E)/L − H − S)/2 clipped to this interval. Equality passes. This gives
one rational test per occupied pair, including possible interior violations.
At ε = 0 the decision agrees with ordinary lift. The bound concerns cumulative
observations of the modeled worlds. It does not cover unmodeled worlds.

Thanks to [Cyril](https://github.com/gloamlabs/raspel/pull/22) for proposing
the policy and contamination model.
