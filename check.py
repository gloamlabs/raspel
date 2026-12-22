"""Exact disclosure checks for finite, deterministic observations. Python 3.9+."""
from dataclasses import dataclass, field
from math import log2
from pathlib import Path
import re
import sys


def join(left, right):
    """Give two worlds the same ID iff both views agree on them."""
    if not left or len(left) != len(right):
        raise ValueError("views must share a nonempty domain")
    ids = {}
    return tuple(ids.setdefault(pair, len(ids)) for pair in zip(left, right))


def branches(history, view):
    """Count children inside each old cell and keep a maximizing cell."""
    cells = {}
    for i, (old, new) in enumerate(zip(history, view)):
        cells.setdefault(old, {}).setdefault(new, i)
    return tuple(max(cells.values(), key=len).values())


def meet(left, right):
    """Connect worlds equal under either view, then label components."""
    if not left or len(left) != len(right):
        raise ValueError("views must share a nonempty domain")
    parent = list(range(len(left)))

    def root(i):
        while parent[i] != i:
            parent[i] = parent[parent[i]]
            i = parent[i]
        return i

    for view in (left, right):
        first = {}
        for i, value in enumerate(view):
            parent[root(i)] = root(first.setdefault(value, i))
    return join((0,) * len(left), tuple(map(root, range(len(left)))))


def split(allowed, observed):
    """Return a pair indistinguishable under policy but separated in fact."""
    first = {}
    for i, label in enumerate(allowed):
        j = first.setdefault(label, i)
        if observed[i] != observed[j]:
            return j, i
    return None


@dataclass
class Observer:
    name: str
    budget: int
    knows: list = field(default_factory=list)
    allow: list = field(default_factory=list)
    reveal: list = field(default_factory=list)


def finite_value(ty, label):
    """Decode one finite input with the same rules used by native lowering."""
    if ty == "Text":
        return label
    if ty == "Bool" and label in ("true", "false"):
        return label == "true"
    if ty == "Int" and re.fullmatch(r"-?[0-9]+", label):
        value = int(label)
        if -(2**63) <= value < 2**63:
            return value
    raise ValueError(f"invalid {ty} input {label!r}")


def view_labels(name, labels, ty):
    if ty is not None:
        # Keep labels printable for diagnostics and probability reports.
        values = tuple(finite_value(ty, label) for label in labels)
        return tuple(map(str, values)) if ty == "Int" else tuple(labels)
    # A standalone table has no program to settle whether 01 is an ID
    # or a number. Never silently change an existing session's partition.
    seen = {}
    for label in labels:
        if re.fullmatch(r"-?[0-9]+", label):
            key = int(label)
            if seen.setdefault(key, label) != label:
                raise ValueError(f"ambiguous labels in {name}, specify {name}:Int or {name}:Text")
    return tuple(labels)


def declarations(source, *, weighted=False, input_types=None):
    """Read a common finite domain, then return the policy lines."""
    worlds, views, policies = (), {}, []
    weights = None
    for line, raw in enumerate(source.splitlines(), 1):
        words = raw.partition("#")[0].split()
        if not words:
            continue
        op, *args = words
        if policies:
            policies.append((line, words))
            continue
        if op == "worlds" and not worlds and args and len(set(args)) == len(args):
            worlds = tuple(args)
        elif (weighted and op == "weights" and worlds and weights is None
              and len(args) == len(worlds)
              and all(v.isascii() and v.isdigit() and int(v) > 0 for v in args)):
            weights = tuple(map(int, args))
        elif op == "view" and worlds and len(args) == len(worlds)+1:
            name, _, declared = args[0].partition(":")
            if not name or name in views or (":" in args[0] and declared not in ("Int", "Bool", "Text")):
                raise ValueError(f"line {line} invalid or duplicate view {args[0]}")
            ty = (input_types or {}).get(name)
            if declared and ty and declared != ty:
                raise ValueError(f"line {line} view {name} is {declared}, program expects {ty}")
            views[name] = view_labels(name, args[1:], ty or declared or None)
        elif op in ("observer", "coalition") and views:
            policies.append((line, words))
        else:
            raise ValueError(f"line {line} invalid domain declaration: {raw.strip()}")
    return worlds, views, policies, weights


def parse(source):
    worlds, views, policies, _ = declarations(source)
    observers = {}
    for line, words in policies:
        op, *args = words
        if (op == "observer" and len(args) == 3 and args[1] == "budget"
              and args[2].isascii() and args[2].isdigit() and args[0] not in observers):
            current = Observer(args[0], int(args[2]))
            observers[current.name] = current
        elif (op in {"knows", "allow", "reveal"} and observers and args
              and all(a in views for a in args) and (op == "reveal" or not current.reveal)):
            getattr(current, op).extend(args)
        else:
            raise ValueError(f"line {line} invalid declaration or reference: {' '.join(words)}")
    if not observers or any(not o.reveal for o in observers.values()):
        raise ValueError("expected observers with at least one reveal each")
    return worlds, views, list(observers.values())


def check(source):
    worlds, views, observers = parse(source)
    report = []
    passed = True
    for o in observers:
        base = (0,) * len(worlds)
        for name in o.knows:
            base = join(base, views[name])
        history = allowed = base
        for name in o.allow:
            allowed = join(allowed, views[name])
        report.append(f"{o.name} | budget {o.budget} bits")
        for name in o.reveal:
            new = join(history, views[name])
            step = len(branches(history, new))
            representatives = branches(base, new)
            total = len(representatives)
            report.append(f"  {name} | step {log2(step):.3f} bits | "
                          f"joint {log2(total):.3f} bits ({total} {'branch' if total == 1 else 'branches'})")
            pair = split(allowed, new)
            over = (total - 1).bit_length() > o.budget
            if pair:
                i, j = pair
                report.append(f"  DENY policy | {worlds[i]} and {worlds[j]} agree "
                              f"on known and allowed views, but {name} gives "
                              f"{views[name][i]} and {views[name][j]}")
                safe = meet(allowed, new)
                if (len(branches(base, safe)) - 1).bit_length() <= o.budget:
                    labels = " ".join(map(str, safe))
                    report.append(f"  SUGGEST policy-safe classes in world order | {labels}")
            if over:
                sample = ", ".join(worlds[i] for i in representatives[:6])
                report.append(f"  DENY budget | {total} distinct transcripts "
                              f"in one initial cell, e.g. {sample}")
            if pair or over:
                passed = False
                break
            history = new
        else:
            report.append("  PASS")
    return passed, "\n".join(report)


def main(paths):
    if not paths:
        print("usage: python3 check.py FILE.flow ...", file=sys.stderr)
        return 2
    status = 0
    for path in paths:
        try:
            passed, report = check(Path(path).read_text(encoding="utf-8"))
            print(path, report, sep="\n")
            status = max(status, int(not passed))
        except (OSError, ValueError) as error:
            print(f"{path}: {error}", file=sys.stderr)
            status = 2
    return status


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
