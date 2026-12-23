#!/usr/bin/env python3
"""Compare floors over laminar sums with exhaustive enumeration and, when
given, a compiler without the laminar path (which falls back to Z3).

Seeded and synthetic. Each case is a random laminar policy over 1 to 3
bounded Ints with floors of at most 64, so the solver path can also answer.

    python3 benchmarks/laminar.py --cases 200 [--base OTHER_RASPELC] [--json OUT]
"""
import argparse, itertools, json, os, random, subprocess, sys, tempfile, time

HERE = os.path.dirname(os.path.abspath(__file__))
DEFAULT = os.path.join(HERE, "..", "compiler", "target", "release", "raspelc")
OPS = [">=", ">", "<=", "<", "==", "!="]


def split(rng, items, out):
    out.append(tuple(items))
    if len(items) > 1:
        parts = rng.randint(2, min(3, len(items)))
        groups = [[] for _ in range(parts)]
        for i, x in enumerate(items):
            groups[i if i < parts else rng.randrange(parts)].append(x)
        for g in groups:
            split(rng, g, out)


def holds(op, s, k):
    return {">=": s >= k, ">": s > k, "<=": s <= k, "<": s < k, "==": s == k, "!=": s != k}[op]


def case(rng):
    n = rng.randint(1, 3)
    bounds = []
    for _ in range(n):
        lo = rng.randint(-10, 10)
        bounds.append((lo, lo + rng.randint(2, 14)))
    sets = []
    split(rng, list(range(n)), sets)
    sets = sorted(set(sets))

    def cmp():
        s = rng.choice(sets)
        lo = sum(bounds[i][0] for i in s)
        hi = sum(bounds[i][1] for i in s)
        return (s, rng.choice(OPS), rng.randint(lo - 1, hi + 1))

    trace = [cmp() for _ in range(rng.randint(1, 4))]
    targets = [(rng.choice(sets), rng.randint(1, 12)) for _ in range(rng.randint(1, 2))]
    name = lambda i: f"x{i}"
    total = lambda s: " + ".join(name(i) for i in s)
    head = "".join(f"input {name(i)}: Int;\n" for i in range(n))
    policy = head + "".join(f"assume {name(i)} >= {lo} && {name(i)} <= {hi};\n" for i, (lo, hi) in enumerate(bounds))
    policy += "observer r budget unlimited;\n" + "".join(f"allow r {name(i)};\n" for i in range(n))
    policy += "".join(f"retain r {k} values of {total(s)};\n" for s, k in targets)
    program = head + "".join(f"reveal {total(s)} {op} {k} to r;\n" for s, op, k in trace)
    cells = {}
    for x in itertools.product(*[range(lo, hi + 1) for lo, hi in bounds]):
        key = tuple(holds(op, sum(x[i] for i in s), k) for s, op, k in trace)
        vals = cells.setdefault(key, [set() for _ in targets])
        for j, (s, _) in enumerate(targets):
            vals[j].add(sum(x[i] for i in s))
    ok = all(len(v[j]) >= k for v in cells.values() for j, (_, k) in enumerate(targets))
    return policy, program, "VERIFIED" if ok else "DENY"


def run(cli, policy, program):
    with tempfile.TemporaryDirectory() as d:
        p, q = os.path.join(d, "p.rpl"), os.path.join(d, "q.ras")
        open(p, "w").write(policy)
        open(q, "w").write(program)
        t = time.perf_counter()
        r = subprocess.run([cli, "prove", "--math-int", p, q], capture_output=True, text=True, timeout=120)
        elapsed = time.perf_counter() - t
    out = r.stdout + r.stderr
    if "INCONCLUSIVE" in out or (r.returncode not in (0, 1)):
        return "INCONCLUSIVE", elapsed
    return ("VERIFIED" if r.returncode == 0 and "VERIFIED" in out else "DENY"), elapsed


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--cases", type=int, default=200)
    ap.add_argument("--seed", type=int, default=20261223)
    ap.add_argument("--cli", default=DEFAULT)
    ap.add_argument("--base")
    ap.add_argument("--json")
    a = ap.parse_args()
    rng = random.Random(a.seed)
    rows = []
    for i in range(a.cases):
        policy, program, truth = case(rng)
        got, t = run(a.cli, policy, program)
        row = {"case": i, "truth": truth, "laminar": got, "laminar_s": round(t, 6)}
        if a.base:
            b, tb = run(a.base, policy, program)
            row.update(base=b, base_s=round(tb, 6))
        rows.append(row)
    summary = {
        "seed": a.seed, "cases": a.cases,
        "laminar_agrees": sum(r["laminar"] == r["truth"] for r in rows),
        "laminar_median_s": sorted(r["laminar_s"] for r in rows)[len(rows) // 2],
        "deny": sum(r["truth"] == "DENY" for r in rows),
    }
    if a.base:
        decided = [r for r in rows if r["base"] != "INCONCLUSIVE"]
        summary.update(
            base_decided=len(decided),
            base_agrees=sum(r["base"] == r["truth"] for r in decided),
            base_inconclusive=a.cases - len(decided),
            base_median_s=sorted(r["base_s"] for r in rows)[len(rows) // 2],
            base_total_s=round(sum(r["base_s"] for r in rows), 3),
            laminar_total_s=round(sum(r["laminar_s"] for r in rows), 3),
        )
    print(json.dumps(summary, indent=2))
    if a.json:
        json.dump({"summary": summary, "rows": rows}, open(a.json, "w"), indent=1)
    sys.exit(0 if summary["laminar_agrees"] == a.cases else 1)


if __name__ == "__main__":
    main()
