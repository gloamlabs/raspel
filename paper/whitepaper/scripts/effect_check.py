"""Exhaustive validation of the type-and-effect disclosure rules.

Model: Bool, Int and Text inputs over twenty-four worlds (2 * 2 * 3 * 2).
Expressions are typed views. Programs are sends, sequences and conditionals
with effectful branches, and conditionals whose condition is itself a program.
Traces are position-indexed by default (one slot per syntactic send to the
observer, `none` when the position does not execute), matching the
implementation, which prints `absent` for a guarded slot; FLAT keeps only
executed events.

For every generated program and observer it checks
  * effect soundness: trace_o is below delta(o) joined with any baseline;
  * recipient coverage: o not in R implies the trace is all `none`;
and it runs the same search against deliberately weaker IF rules, each of which
must be refuted by a concrete program before the silence on the revised rule is
evidence.
"""
import random
import sys

FLAT = False

WORLDS = [(b0, b1, x, t) for b0 in (0, 1) for b1 in (0, 1)
          for x in (0, 1, 2) for t in ("A", "B")]
N = len(WORLDS)
B0 = tuple(w[0] for w in WORLDS)
B1 = tuple(w[1] for w in WORLDS)
X = tuple(w[2] for w in WORLDS)
T = tuple(w[3] for w in WORLDS)

EXPRS = {
    "b0": B0,
    "b1": B1,
    "true": (1,) * N,
    "false": (0,) * N,
    "!b0": tuple(1 - v for v in B0),
    "!b1": tuple(1 - v for v in B1),
    "x>=1": tuple(int(v >= 1) for v in X),
    "x>=2": tuple(int(v >= 2) for v in X),
    "x==0": tuple(int(v == 0) for v in X),
    "b0&&b1": tuple(a & b for a, b in zip(B0, B1)),
    "b0||x>=2": tuple(a | b for a, b in zip(B0, (int(v >= 2) for v in X))),
    "b0==b1": tuple(int(a == b) for a, b in zip(B0, B1)),
    't=="A"': tuple(int(v == "A") for v in T),
    "if b0 { b1 } else { !b1 }": tuple(
        B1[w] if B0[w] else 1 - B1[w] for w in range(N)),
    "x": X,
    "t": T,
}
TYPES = {name: ("Int" if name == "x" else "Text" if name == "t" else "Bool")
         for name in EXPRS}
BOOLS = [name for name, ty in TYPES.items() if ty == "Bool"]
OBSERVERS = ("a", "b")
TALLY = {}


def below(p, q):
    """p is below q: q makes every distinction p makes."""
    cells = {}
    for i, label in enumerate(q):
        if cells.setdefault(label, p[i]) != p[i]:
            return False
    return True


def join(p, q):
    return tuple(zip(p, q))


def const(v):
    return tuple(v for _ in range(N))


def partition(view):
    ids, out = {}, []
    for label in view:
        out.append(ids.setdefault(label, len(ids)))
    return tuple(out)


class Send:
    def __init__(self, o, e):
        self.o, self.e = o, e

    def positions(self, o):
        return 1 if o == self.o else 0

    def trace(self, o, w):
        if o != self.o:
            return ()
        return (("some", EXPRS[self.e][w]),)

    def value(self, w):
        return None

    def effect(self, d, r, rule):
        d = dict(d)
        d[self.o] = join(d.get(self.o, const(())), EXPRS[self.e])
        return d, r | {self.o}

    def text(self):
        return f"send {self.o} {self.e}"


class Pure:
    """A pure expression as a program: a value and no events."""

    def __init__(self, e):
        self.e = e

    def positions(self, o):
        return 0

    def trace(self, o, w):
        return ()

    def value(self, w):
        return EXPRS[self.e][w]

    def effect(self, d, r, rule):
        return d, r

    def text(self):
        return self.e


class Seq:
    def __init__(self, p, q):
        self.p, self.q = p, q

    def positions(self, o):
        return self.p.positions(o) + self.q.positions(o)

    def trace(self, o, w):
        return self.p.trace(o, w) + self.q.trace(o, w)

    def value(self, w):
        return self.q.value(w)

    def effect(self, d, r, rule):
        d1, r1 = self.p.effect(d, r, rule)
        return self.q.effect(d1, r1, rule)

    def text(self):
        return f"({self.p.text()}; {self.q.text()})"


def charge(rule, o, r1, r2, d1, d2, view):
    """The decision to charge the condition, per rule variant."""
    if rule == "revised":
        return o in (r1 | r2)
    if rule == "original":
        return partition(d1) != partition(d2)
    if rule == "intersection":
        return o in (r1 & r2)
    if rule == "first":
        return o in r1
    if rule == "differ-raw":
        return d1 != d2
    if rule == "semantic":
        return None  # decided by the caller, which has the branch traces
    raise ValueError(rule)


class If:
    def __init__(self, c, p, q):
        self.c, self.p, self.q = c, p, q

    def positions(self, o):
        return self.p.positions(o) + self.q.positions(o)

    def trace(self, o, w):
        b = EXPRS[self.c][w]
        if FLAT:
            return self.p.trace(o, w) if b else self.q.trace(o, w)
        none_p = (("none",),) * self.p.positions(o)
        none_q = (("none",),) * self.q.positions(o)
        return (self.p.trace(o, w) + none_q) if b else (none_p + self.q.trace(o, w))

    def value(self, w):
        return self.p.value(w) if EXPRS[self.c][w] else self.q.value(w)

    def effect(self, d, r, rule):
        d1, r1 = self.p.effect(d, r, rule)
        d2, r2 = self.q.effect(d, r, rule)
        out = {}
        for o in OBSERVERS:
            v1, v2 = d1.get(o, const(())), d2.get(o, const(()))
            base = join(join(d.get(o, const(())), v1), v2)
            decision = charge(rule, o, r1, r2, v1, v2, EXPRS[self.c])
            if decision is None:
                decision = (tuple(self.p.trace(o, w) for w in range(N))
                            != tuple(self.q.trace(o, w) for w in range(N)))
            if decision:
                base = join(base, EXPRS[self.c])
            if rule == "revised":
                tp = tuple(self.p.trace(o, w) + (("none",),) * self.q.positions(o)
                           for w in range(N))
                tq = tuple((("none",),) * self.p.positions(o) + self.q.trace(o, w)
                           for w in range(N))
                key = (FLAT, o in (r1 | r2), tp != tq)
                TALLY[key] = TALLY.get(key, 0) + 1
            out[o] = base
        return out, r1 | r2

    def text(self):
        return f"if {self.c} {{ {self.p.text()} }} else {{ {self.q.text()} }}"


class IfP:
    """A conditional whose condition is a program with its own effect."""

    def __init__(self, c, p, q):
        self.c, self.p, self.q = c, p, q

    def positions(self, o):
        return (self.c.positions(o) + self.p.positions(o)
                + self.q.positions(o))

    def value(self, w):
        return self.p.value(w) if self.c.value(w) else self.q.value(w)

    def trace(self, o, w):
        b = self.c.value(w)
        tc = self.c.trace(o, w)
        if FLAT:
            return tc + (self.p.trace(o, w) if b else self.q.trace(o, w))
        none_p = (("none",),) * self.p.positions(o)
        none_q = (("none",),) * self.q.positions(o)
        return tc + ((self.p.trace(o, w) + none_q) if b
                     else (none_p + self.q.trace(o, w)))

    def effect(self, d, r, rule):
        d0, r0 = self.c.effect(d, r, rule)
        d1, r1 = self.p.effect(d, r, rule)
        d2, r2 = self.q.effect(d, r, rule)
        out = {}
        for o in OBSERVERS:
            v1, v2 = d1.get(o, const(())), d2.get(o, const(()))
            base = join(join(d0.get(o, const(())), v1), v2)
            decision = charge(rule, o, r1, r2, v1, v2, None)
            if decision is None:
                decision = (tuple(self.p.trace(o, w) for w in range(N))
                            != tuple(self.q.trace(o, w) for w in range(N)))
            if decision:
                base = join(base, tuple(self.c.value(w) for w in range(N)))
            out[o] = base
        return out, r0 | r1 | r2

    def text(self):
        return f"if {self.c.text()} {{ {self.p.text()} }} else {{ {self.q.text()} }}"


def programs(depth, exprs=None):
    exprs = exprs or EXPRS
    bools = [e for e in exprs if TYPES[e] == "Bool"]
    if depth == 0:
        for o in OBSERVERS:
            for e in exprs:
                yield Send(o, e)
        return
    for p in programs(depth - 1, exprs):
        for o in OBSERVERS:
            for e in exprs:
                yield Seq(p, Send(o, e))
        for c in bools:
            for q in programs(depth - 1, exprs):
                yield If(c, p, q)


def check(prog, rule):
    d, r = prog.effect({}, set(), rule)
    for o in OBSERVERS:
        tr = tuple(prog.trace(o, w) for w in range(N))
        if o not in r and any(any(ev != ("none",) for ev in t) for t in tr):
            return f"coverage {o}"
        if not below(tr, d.get(o, const(()))):
            return f"soundness {o}"
    return None


def exhaustive_depth1():
    """Every program of depth at most one over the full alphabet: the
    leaf sends, then the sequences and conditionals built over them."""
    yield from programs(0)
    yield from programs(1)


def campaign(rule, flat, exhaustive, samples=5000, seed=7):
    """Run one campaign. Returns True when the rule behaved as expected:
    the revised rule stayed sound, or a weakened variant was refuted."""
    global FLAT
    FLAT = flat
    mode = "flat" if flat else "position-indexed"
    if rule == "revised" and exhaustive:
        count = 0
        for prog in exhaustive_depth1():
            count += 1
            why = check(prog, rule)
            if why:
                print(f"{rule} ({mode}): REFUTED by {prog.text()} :: {why}")
                return False
        rng = random.Random(seed)

        def random_program(depth):
            if depth == 0 or rng.random() < 0.4:
                return Send(rng.choice(OBSERVERS), rng.choice(list(EXPRS)))
            if rng.random() < 0.5:
                return Seq(random_program(depth - 1), random_program(depth - 1))
            return If(rng.choice(BOOLS), random_program(depth - 1),
                      random_program(depth - 1))

        for _ in range(samples):
            why = check(random_program(4), rule)
            if why:
                print(f"{rule} ({mode}): REFUTED by random {why}")
                return False
        print(f"{rule} ({mode}): {count} exhaustive (depth <= 1) + "
              f"{samples} random (depth 4) programs sound")
        return True
    for prog in exhaustive_depth1():
        why = check(prog, rule)
        if why:
            print(f"{rule} ({mode}): refuted by {prog.text()} :: {why}")
            return True
    print(f"{rule} ({mode}): NOT refuted (unexpected)")
    return False


def deep_exhaustive():
    """Depth 2 over a reduced alphabet, both trace conventions."""
    global FLAT
    small = {e: EXPRS[e] for e in ("b0", "b1", "x>=1")}
    for flat in (False, True):
        FLAT = flat
        count = 0
        for prog in programs(2, small):
            count += 1
            why = check(prog, "revised")
            if why:
                print(f"revised (depth 2, {'flat' if flat else 'indexed'}): "
                      f"REFUTED by {prog.text()} :: {why}")
                return False
        print(f"revised (depth 2, {'flat' if flat else 'indexed'}): "
              f"{count} programs sound")
    return True


def campaign_effectful_conditions():
    """Conditionals whose condition releases first, in both conventions."""
    global FLAT
    bodies = [Send(o, e) for o in OBSERVERS for e in ("b0", "b1", "x>=1", "t")]
    for flat in (False, True):
        FLAT = flat
        mode = "flat" if flat else "position-indexed"
        count = 0
        for o in OBSERVERS:
            for e in BOOLS:
                for e2 in BOOLS:
                    cond = Seq(Send(o, e), Pure(e2))
                    for p in bodies:
                        for q in bodies:
                            count += 1
                            why = check(IfP(cond, p, q), "revised")
                            if why:
                                print(f"revised (effectful conditions, {mode}): "
                                      f"REFUTED by {IfP(cond, p, q).text()} :: {why}")
                                return False
        print(f"revised (effectful conditions, {mode}): {count} programs sound")
    return True


if __name__ == "__main__":
    ok = True
    for flat in (False, True):
        if not campaign("revised", flat, exhaustive=True):
            ok = False
    for rule in ("original", "intersection", "first", "differ-raw", "semantic"):
        if not campaign(rule, flat=False, exhaustive=False):
            ok = False
    if not deep_exhaustive():
        ok = False
    if not campaign_effectful_conditions():
        ok = False
    agree = sum(v for (_, charged, differ), v in TALLY.items() if charged == differ)
    extra = sum(v for (_, charged, differ), v in TALLY.items() if charged and not differ)
    print(f"tightness tally: {agree} decisions where the syntactic charge equals "
          f"the interleaved-trace criterion, {extra} strictly stronger")
    for (flat, charged, differ), v in sorted(TALLY.items()):
        print(f"  flat={flat} charged={charged} traces_differ={differ}: {v}")
    # The script is a gate: a refuted rule or a surviving mutant fails it.
    sys.exit(0 if ok else 1)
