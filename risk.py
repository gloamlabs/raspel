"""Target-specific disclosure in a finite joint distribution."""
from collections import Counter, defaultdict
from dataclasses import dataclass
from fractions import Fraction
from math import fsum, log2


@dataclass(frozen=True)
class Risk:
    information: float  # I(target; history | baseline), in bits
    guess_before: Fraction
    guess_after: Fraction
    lift: Fraction
    prior: Fraction       # for the maximizing target value and initial cell
    posterior: Fraction   # for the same value in a maximizing transcript
    value: str
    witness: int          # a representative world for that transcript


@dataclass(frozen=True)
class RobustRisk:
    """Robust lift over an epsilon-contamination credal set."""
    lift: Fraction        # worst-case lift across the credal set
    prior: Fraction       # prior at the worst-case distribution
    posterior: Fraction   # posterior at the worst-case distribution
    value: str
    witness: int          # a representative world for that transcript
    contaminant: int      # world index of the worst-case contaminant (-1 for p₀)


def measure(weights, base, history, target):
    """Analyze all possible transcripts, conditioning on each baseline cell.

    Every history label must determine its baseline label. Weights are positive
    integer masses, so all comparisons and one-guess probabilities are exact.
    """
    if not weights or not (len(weights) == len(base) == len(history) == len(target)):
        raise ValueError("expected one entry per world")
    before, after = defaultdict(Counter), defaultdict(Counter)
    parents, examples = {}, {}
    for i, (w, b, h, s) in enumerate(zip(weights, base, history, target)):
        if type(w) is not int or w <= 0:
            raise ValueError("weights must be positive integers")
        if parents.setdefault(h, b) != b:
            raise ValueError("history must refine baseline")
        before[b][s] += w
        after[h][s] += w
        examples.setdefault((h, s), i)

    total = sum(weights)
    initial = {b: sum(row.values()) for b, row in before.items()}
    terms = []
    peak = Fraction(0)
    for h, row in after.items():
        b = parents[h]
        mass = sum(row.values())
        for s, joint in row.items():
            prior = Fraction(before[b][s], initial[b])
            posterior = Fraction(joint, mass)
            ratio = posterior / prior
            # Only the reported information uses floating point.
            bits = log2(ratio.numerator) - log2(ratio.denominator)
            terms.append((joint / total) * bits)
            if ratio > peak:
                peak = ratio
                witness = prior, posterior, s, examples[h, s]

    def guess(rows):
        return Fraction(sum(max(row.values()) for row in rows.values()), total)

    return Risk(max(0.0, fsum(terms)), guess(before), guess(after), peak, *witness)


def measure_robust(weights, base, history, target, epsilon):
    """Robust lift over epsilon-contamination credal set.

    The credal set is { p = (1-eps)*p₀ + eps*q : q ∈ Δ(Ω) } where p₀ is the
    declared distribution (weights/total). The worst-case posterior/prior ratio
    for each (history cell, target value) is computed by evaluating the n+1
    extreme points: p₀ and point masses on each world.

    Returns a RobustRisk with the worst-case lift and the contaminant world
    that achieves it (-1 for the original distribution p₀).
    """
    if not (0 <= epsilon < 1):
        raise ValueError("epsilon must be in [0, 1)")
    if not weights or not (len(weights) == len(base) == len(history) == len(target)):
        raise ValueError("expected one entry per world")
    before, after = defaultdict(Counter), defaultdict(Counter)
    parents, examples = {}, {}
    for i, (w, b, h, s) in enumerate(zip(weights, base, history, target)):
        if type(w) is not int or w <= 0:
            raise ValueError("weights must be positive integers")
        if parents.setdefault(h, b) != b:
            raise ValueError("history must refine baseline")
        before[b][s] += w
        after[h][s] += w
        examples.setdefault((h, s), i)

    total = sum(weights)
    initial = {b: sum(row.values()) for b, row in before.items()}

    # Precompute original weights-based counts
    orig_sh = defaultdict(lambda: defaultdict(int))
    orig_h = defaultdict(int)
    orig_sb = defaultdict(lambda: defaultdict(int))
    orig_b = defaultdict(int)
    for i, (w, b, h, s) in enumerate(zip(weights, base, history, target)):
        orig_sh[h][s] += w
        orig_h[h] += w
        orig_sb[b][s] += w
        orig_b[b] += w

    peak = Fraction(0)
    worst = None
    for h, row in after.items():
        b = parents[h]
        mass = sum(row.values())
        for s, joint in row.items():
            # Original prior and posterior
            prior0 = Fraction(before[b][s], initial[b])
            posterior0 = Fraction(joint, mass)
            ratio0 = posterior0 / prior0
            if ratio0 > peak:
                peak = ratio0
                worst = RobustRisk(ratio0, prior0, posterior0, s, examples[h, s], -1)

            # Check each world as contaminant
            for w_idx, (w_w, b_w, h_w, s_w) in enumerate(zip(weights, base, history, target)):
                eps = Fraction(epsilon).limit_denominator(1000000)
                one_minus_eps = Fraction(1) - eps

                W_sh = one_minus_eps * orig_sh[h][s] + eps * (1 if (h_w == h and s_w == s) else 0)
                W_h = one_minus_eps * orig_h[h] + eps * (1 if h_w == h else 0)
                W_sb = one_minus_eps * orig_sb[b][s] + eps * (1 if (b_w == b and s_w == s) else 0)
                W_b = one_minus_eps * orig_b[b] + eps * (1 if b_w == b else 0)

                if W_sh == 0 or W_h == 0 or W_sb == 0 or W_b == 0:
                    continue

                prior_c = Fraction(W_sb, W_b)
                posterior_c = Fraction(W_sh, W_h)
                ratio_c = posterior_c / prior_c
                if ratio_c > peak:
                    peak = ratio_c
                    worst = RobustRisk(ratio_c, prior_c, posterior_c, s, examples[h, s], w_idx)

    # Information and guess remain under p₀ (they're expectations, not worst-case)
    terms = []
    for h, row in after.items():
        b = parents[h]
        mass = sum(row.values())
        for s, joint in row.items():
            prior = Fraction(before[b][s], initial[b])
            posterior = Fraction(joint, mass)
            ratio = posterior / prior
            bits = log2(ratio.numerator) - log2(ratio.denominator)
            terms.append((joint / total) * bits)

    def guess(rows):
        return Fraction(sum(max(row.values()) for row in rows.values()), total)

    return RobustRisk(
        lift=peak,
        prior=worst.prior if worst else Fraction(0),
        posterior=worst.posterior if worst else Fraction(0),
        value=worst.value if worst else "",
        witness=worst.witness if worst else -1,
        contaminant=worst.contaminant if worst else -1,
    )
