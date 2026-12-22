"""Raspel 0.3. Check disclosure over finite, optionally weighted worlds."""
import argparse
from contextlib import closing
from dataclasses import dataclass, field
from fractions import Fraction
import json
from math import log2
import re
from pathlib import Path
import sqlite3
import sys

from check import branches, declarations, join, split
from risk import measure, measure_robust


@dataclass
class Scope:
    name: str
    budget: int
    members: tuple = ()
    knows: list = field(default_factory=list)
    allow: list = field(default_factory=list)
    preserve: list = field(default_factory=list)
    limits: dict = field(default_factory=dict)
    robust_limits: dict = field(default_factory=dict)
    retain: list = field(default_factory=list)


def parse_model(source):
    worlds, views, lines, weights = declarations(source, weighted=True)
    scopes = {}
    current = None
    for line, words in lines:
        op, *args = words
        if op in ("observer", "coalition") and len(args) >= 3:
            name, *members, keyword, budget = args
            if (keyword == "budget" and budget.isascii() and budget.isdigit()
                    and name not in scopes and
                    ((op == "observer" and not members) or
                     (op == "coalition" and len(members) >= 2
                      and len(set(members)) == len(members)
                      and all(m in scopes and not scopes[m].members for m in members)))):
                current = Scope(name, int(budget), tuple(members))
                scopes[name] = current
                continue
        if (current and op in ("knows", "allow", "preserve") and args
                and not (current.members and op == "knows")
                and all(v in views for v in args)):
            getattr(current, op).extend(args)
            continue
        if current and op == "retain":
            if (len(args) == 4 and args[1:3] == ["values", "of"] and args[3] in views
                    and args[0].isascii() and args[0].isdigit()):
                digits = args[0].lstrip("0")
                if 1 <= len(digits) <= 10 and int(digits) <= 0xFFFFFFFF:
                    current.retain.append((int(digits), args[3]))
                    continue
            raise ValueError(f"line {line} expected retain <positive u32> values of <view>")
        if current and op == "max_lift" and len(args) == 2:
            target, bound = args
            if weights is None:
                raise ValueError(f"line {line} max_lift requires explicit weights")
            if (target in views and target not in current.limits
                    and re.fullmatch(r"[1-9][0-9]*(?:/[1-9][0-9]*)?", bound)
                    and Fraction(bound) >= 1):
                current.limits[target] = Fraction(bound)
                continue
            raise ValueError(f"line {line} expected a unique target and a ratio >= 1")
        if current and op == "max_lift_robust" and len(args) == 3:
            target, bound, eps = args
            if weights is None:
                raise ValueError(f"line {line} max_lift_robust requires explicit weights")
            try:
                eps_val = float(eps)
            except ValueError:
                eps_val = -1
            if (target in views and target not in getattr(current, 'robust_limits', {})
                    and re.fullmatch(r"[1-9][0-9]*(?:/[1-9][0-9]*)?", bound)
                    and Fraction(bound) >= 1
                    and 0 <= eps_val < 1):
                if not hasattr(current, 'robust_limits'):
                    current.robust_limits = {}
                current.robust_limits[target] = (Fraction(bound), eps_val)
                continue
            raise ValueError(f"line {line} expected a unique target, a ratio >= 1, and epsilon in [0, 1)")
        raise ValueError(f"line {line} invalid scope or view: {' '.join(words)}")
    if not scopes:
        raise ValueError("expected at least one observer")
    return worlds, views, scopes, weights


def pool(initial, views):
    for view in views:
        initial = join(initial, view)
    return initial


def eliminated(base, history, target):
    """Find an initially possible target label eliminated in some history cell."""
    expected, remaining = {}, {}
    for b, h, label in zip(base, history, target):
        expected.setdefault(b, set()).add(label)
        remaining.setdefault(h, set()).add(label)
    for i, (b, h) in enumerate(zip(base, history)):
        if len(expected[b]) != len(remaining[h]):  # history refines base
            return i, min(expected[b] - remaining[h])
    return None


class Model:
    def __init__(self, source):
        self.worlds, self.views, self.scopes, self.weights = parse_model(source)
        self.initial = {
            s.name: pool((0,) * len(self.worlds), (self.views[v] for v in s.knows))
            for s in self.scopes.values() if not s.members
        }
        # An impossible baseline cannot be repaired by a later disclosure.
        # Reject it before any persistent session is created.
        for scope in self.scopes.values():
            if scope.retain:
                base = self.pooled(scope, self.initial)
                for error in self._retention_errors(scope, base, base):
                    raise ValueError(f"{scope.name} baseline: {error}")

    def pooled(self, scope, state):
        if not scope.members:
            return state[scope.name]
        return pool((0,) * len(self.worlds), (state[m] for m in scope.members))

    def _retention_errors(self, scope, base, history):
        if not scope.retain:
            return
        cells = join(base, history)
        for minimum, target in scope.retain:
            # A label contributes once per reachable cell, regardless of how
            # many worlds or how much probability mass carry it.
            labels = {}
            for cell, value in zip(cells, self.views[target]):
                labels.setdefault(cell, set()).add(value)
            for i, cell in enumerate(cells):
                count = len(labels[cell])
                if count < minimum:
                    yield (f"retain {minimum} values of {target} failed: "
                           f"at {self.worlds[i]}, distinct values remaining: {count}")
                    break

    def evaluate(self, state, event=None):
        """Return the proposed partition map or the original on any denial."""
        if event is None:
            return self._judge(state, state)
        view, recipients = event
        if view not in self.views:
            raise ValueError("expected a declared view")
        return self.observe(state, self.views[view], recipients)

    def observe(self, state, values, recipients):
        """Check an inferred output without granting it authority by name."""
        if not recipients or not set(recipients) <= state.keys():
            raise ValueError("expected individual recipient(s)")
        after = state.copy()
        for name in recipients:
            after[name] = join(state[name], values)
        return self._judge(state, after)

    def _judge(self, state, after):
        lines, ok = [], True
        for scope in self.scopes.values():
            base = self.pooled(scope, self.initial)
            old = self.pooled(scope, state)
            new = self.pooled(scope, after)
            allowed = pool(base, (self.views[v] for v in scope.allow))
            count = len(branches(base, new))
            previous = len(branches(base, old))
            step = len(branches(old, new))
            errors = []
            pair = split(allowed, new)
            if pair:
                i, j = pair
                errors.append(f"policy forbids separating {self.worlds[i]} and {self.worlds[j]}")
            if (count - 1).bit_length() > scope.budget:
                errors.append(f"budget exceeded ({count} transcripts)")
            errors.extend(self._retention_errors(scope, base, new))
            for v in scope.preserve:
                loss = eliminated(base, new, self.views[v])
                if loss:
                    i, label = loss
                    errors.append(f"preserve {v} failed: at {self.worlds[i]}, "
                                  f"{label} is ruled out")
            details = []
            for v, limit in scope.limits.items():
                risk = measure(self.weights, base, new, self.views[v])
                if risk.lift > limit:
                    errors.append(f"max_lift {v} exceeds {limit} at {self.worlds[risk.witness]}")
                details.append(f"  {v} | max lift {risk.lift} | {risk.value}: "
                               f"{risk.prior} -> {risk.posterior} | "
                               f"information {risk.information:.6f} bits | "
                               f"guess {risk.guess_before} -> {risk.guess_after}")
            for v, (limit, eps) in scope.robust_limits.items():
                robust = measure_robust(self.weights, base, new, self.views[v], eps)
                if robust.lift > limit:
                    errors.append(f"max_lift_robust {v} exceeds {limit} at {self.worlds[robust.witness]} (eps={eps}, contaminant={robust.contaminant})")
                details.append(f"  {v} | robust max lift {robust.lift} (eps={eps}) | {robust.value}: "
                               f"{robust.prior} -> {robust.posterior} | contaminant={robust.contaminant}")
            decision = "DENY " + " | ".join(errors) if errors else "PASS"
            lines.append(f"{scope.name} | step {log2(step):.3f} | "
                         f"total {log2(count):.3f}/{scope.budget} bits | "
                         f"delta {log2(count / previous):.3f} | {decision}")
            lines.extend(details)
            ok = ok and not errors
        return (after if ok else state), ok, "\n".join(lines)


def initialize(path, source):
    model = Model(source)
    # Exclusive creation prevents accidentally resetting an existing history.
    with path.open("xb"):
        pass
    with closing(sqlite3.connect(path)) as db, db:
        db.execute("CREATE TABLE session (id INTEGER PRIMARY KEY CHECK(id=1), "
                   "model TEXT NOT NULL, histories TEXT NOT NULL)")
        db.execute("INSERT INTO session VALUES (1, ?, ?)", (source, json.dumps(model.initial)))


def run(path, event=None):
    # Serialize the read, coalition check and write, including across processes.
    with closing(sqlite3.connect(path.resolve().as_uri() + "?mode=rw", uri=True)) as db, db:
        db.execute("BEGIN IMMEDIATE")
        row = db.execute("SELECT model, histories FROM session WHERE id=1").fetchone()
        if row is None:
            raise ValueError("missing session")
        model = Model(row[0])
        saved = json.loads(row[1])
        if not isinstance(saved, dict) or saved.keys() != model.initial.keys():
            raise ValueError("invalid observers in saved state")
        state = {}
        for name, base in model.initial.items():
            history = saved[name]
            if (not isinstance(history, list) or len(history) != len(base)
                    or any(type(v) is not int for v in history)
                    or tuple(history) != join(base, history)):
                raise ValueError(f"invalid saved partition for {name}")
            state[name] = tuple(history)
        after, ok, report = model.evaluate(state, event)
        if ok and event is not None and after != state:
            db.execute("UPDATE session SET histories=? WHERE id=1", (json.dumps(after),))
        return ok, report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    create = sub.add_parser("init", help="create a session from a model")
    create.add_argument("model", type=Path)
    create.add_argument("database", type=Path)
    status = sub.add_parser("status", help="show the committed disclosure costs")
    status.add_argument("database", type=Path)
    step = sub.add_parser("step", help="simulate an observation and commit only if allowed")
    step.add_argument("database", type=Path)
    step.add_argument("view")
    step.add_argument("recipients", nargs="+")
    args = parser.parse_args()
    try:
        if args.command == "init":
            initialize(args.database, args.model.read_text(encoding="utf-8"))
            print(f"Created {args.database}")
            return 0
        event = (args.view, args.recipients) if args.command == "step" else None
        ok, report = run(args.database, event)
        print(report)
        if event is not None:
            print("ACCEPTED" if ok else "REJECTED | state unchanged")
        return int(not ok)
    except (ValueError, OSError, sqlite3.Error) as error:
        print(f"raspel: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
