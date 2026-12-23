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


def _cells(weights, base, history, target):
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

    return before, after, parents, examples


def measure(weights, base, history, target):
    """Analyze all possible transcripts, conditioning on each baseline cell.

    Every history label must determine its baseline label. Weights are positive
    integer masses, so all comparisons and one-guess probabilities are exact.
    """
    before, after, parents, examples = _cells(weights, base, history, target)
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


def robust_violation(weights, base, history, target, limit, epsilon):
    """Return (world index, violating lift) or None for all contaminations.

    The witness need not maximize lift. We minimize the cross-multiplied
    threshold slack instead, keeping every decision rational. See docs/robust-lift.md.
    """
    if any(type(x) not in (int, Fraction) for x in (limit, epsilon)):
        raise ValueError("expected exact rational parameters")
    if limit < 1 or not 0 <= epsilon < 1:
        raise ValueError("expected limit >= 1 and epsilon in [0, 1)")
    before, after, parents, examples = _cells(weights, base, history, target)
    totals = {b: sum(row.values()) for b, row in before.items()}
    extra = sum(weights) * Fraction(epsilon) / (1 - epsilon)
    for h, row in after.items():
        b = parents[h]
        baseline, transcript = totals[b], sum(row.values())
        for s, joint in row.items():
            secret = before[b][s]
            if baseline - transcript - secret + joint == 0:
                # The two events cover this baseline. Their lift is at most one.
                continue
            # Only mass in both events or neither is needed. Minimize
            # L*(H+x)*(S+x) - (B+extra)*(joint+x) over x in [0, extra].
            total = baseline + extra
            stationary = (total / limit - transcript - secret) / 2
            x = min(extra, max(Fraction(0), stationary))
            numerator = total * (joint + x)
            denominator = (transcript + x) * (secret + x)
            if numerator > limit * denominator:
                return examples[h, s], numerator / denominator
    return None
