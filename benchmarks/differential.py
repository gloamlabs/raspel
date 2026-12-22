"""Differential oracle: Rust/Z3 symbolic checker vs the finite reference checker.

For a .rpl policy and .ras program over a small finite input domain:
  1. enumerate every feasible world (the executable rejects infeasible inputs);
  2. run the real executable on each world to obtain the actual trace X;
  3. run a probe program to obtain exact columns for every policy expression;
  4. assemble the equivalent finite .rsp model and judge it release by release
     with the Python session checker (the reference oracle);
  5. run `raspelc prove` on the same policy+program and compare verdicts.

A symbolic PASS with a finite DENY is unsoundness. A symbolic DENY with a
finite PASS is the documented imprecision direction (sufficient bounds).
"""
import itertools
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def _compiler():
    if os.environ.get("RASPELC"):
        return Path(os.environ["RASPELC"])
    for target in ("release", "debug"):
        path = ROOT / f"compiler/target/{target}/raspelc"
        if path.exists():
            return path
    raise SystemExit("build the compiler first (cargo build) or set RASPELC")


Z3 = os.environ.get("RASPEL_Z3", "z3")
CLI = _compiler()
PY = sys.executable
ENV = dict(os.environ, RASPEL_Z3=Z3)


def run(cmd, stdin="", cwd=None):
    return subprocess.run(cmd, input=stdin, capture_output=True, text=True,
                          cwd=cwd or ROOT, env=ENV)


def parse_policy(text):
    """(inputs, assumes, scopes) for the supported fragment, in order."""
    inputs, assumes, scopes, order = [], [], {}, []
    for raw in text.splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        m = re.fullmatch(r"input\s+(\w+)\s*:\s*(Int|Bool|Text)\s*;", line)
        if m:
            inputs.append((m.group(1), m.group(2)))
            continue
        m = re.fullmatch(r"assume\s+(.+?)\s*;", line)
        if m:
            assumes.append(m.group(1))
            continue
        m = re.fullmatch(r"observer\s+(\w+)\s+budget\s+(\d+)\s*;", line)
        if m:
            scopes[m.group(1)] = dict(members=(), budget=int(m.group(2)),
                                     knows=[], allow=[], preserve=[])
            order.append(m.group(1))
            continue
        m = re.fullmatch(r"coalition\s+(\w+)\s+([\w\s]+?)\s+budget\s+(\d+)\s*;", line)
        if m:
            scopes[m.group(1)] = dict(members=tuple(m.group(2).split()),
                                     budget=int(m.group(3)),
                                     knows=[], allow=[], preserve=[])
            order.append(m.group(1))
            continue
        m = re.fullmatch(r"(knows|allow|preserve)\s+(\w+)\s+(.+?)\s*;", line)
        if m and m.group(2) in scopes:
            scopes[m.group(2)][m.group(1)].append(m.group(3))
            continue
        raise ValueError(f"unsupported policy line: {raw!r}")
    return inputs, assumes, [(n, scopes[n]) for n in order]


def parse_releases(text):
    """[(recipient, kind)] in program order, from the source program."""
    out = []
    for raw in text.splitlines():
        line = raw.split("#", 1)[0].strip()
        m = re.match(r"(reveal|request|emit)\b", line)
        if not m:
            continue
        kw = m.group(1)
        # recipient follows `to` (reveal/emit) or `by` (request); a `via`
        # capability comes after the recipient and never names it.
        m2 = re.search(r"\b(?:to|by)\s+(\w+)", line)
        if not m2:
            raise ValueError(f"no recipient in {line!r}")
        out.append((m2.group(1), kw))
    return out


def parse_value(ty, text):
    if ty == "Bool":
        return text == "true"
    if ty == "Int":
        return int(text)
    return text


def fmt_value(ty, v):
    if ty == "Bool":
        return "true" if v else "false"
    if ty == "Int":
        return str(v)
    return v


def stdin_for(inputs, combo):
    return "".join(f"{fmt_value(ty, v)}\n" for (_, ty), v in zip(inputs, combo))


def enumerate_worlds(cli, inputs, domains, work, name):
    """Every world the executable accepts, keyed by input tuple."""
    worlds = {}
    for combo in itertools.product(*(domains[n] for n, _ in inputs)):
        r = run([cli], stdin_for(inputs, combo))
        if r.returncode != 0:
            if ("input outside the policy domain" in r.stderr
                    or "Input outside the model" in r.stderr):
                continue
            raise SystemExit(f"{name} failed on {combo}: {r.stderr}")
        worlds[combo] = r
    if not worlds:
        raise SystemExit("empty domain")
    return worlds


def trace_per_world(worlds, releases):
    """Map each world to its per-release line, grouping output by recipient."""
    traces = {}
    for combo, r in worlds.items():
        per_recv = {}
        for ln in r.stdout.splitlines():
            if not ln:
                continue
            recv, _, val = ln.partition("\t")
            per_recv.setdefault(recv, []).append(val)
        cursor = {}
        trace = []
        for recv, _kind in releases:
            j = cursor.get(recv, 0)
            vals = per_recv.get(recv, [])
            trace.append(vals[j] if j < len(vals) else "<missing>")
            cursor[recv] = j + 1
        traces[combo] = trace
    return traces


def probe_columns(policy_text, inputs, exprs, domains, work):
    if not exprs:
        return {}
    policy = policy_text.rstrip() + "\nobserver probe budget 64;\n"
    policy += "".join(f"knows probe {n};\n" for n, _ in inputs)
    policy += "".join(f"allow probe {e};\n" for e in exprs)
    src = "".join(f"input {n}: {t};\n" for n, t in inputs)
    src += "".join(f"reveal {e} to probe;\n" for e in exprs)
    (work / "probe.rpl").write_text(policy)
    (work / "probe.ras").write_text(src)
    exe = work / "probe"
    r = run([CLI, "build", str(work / "probe.rpl"), str(work / "probe.ras"), "-o", str(exe)])
    if r.returncode != 0:
        raise SystemExit(f"probe build failed:\n{r.stdout}{r.stderr}\n"
                         f"--- probe.rpl ---\n{policy}\n--- probe.ras ---\n{src}")
    worlds = enumerate_worlds(exe, inputs, domains, work, "probe")
    columns = {e: {} for e in exprs}
    for combo, r in worlds.items():
        vals = [ln.split("\t", 1)[1] for ln in r.stdout.splitlines() if ln]
        for e, v in zip(exprs, vals):
            columns[e][combo] = v
    return columns


def mirror_program(text):
    """The same program with every recipient renamed to `probe`.

    The `via` and `when` clauses are kept, so the mirrored slot has the
    same guard and payload as the original.
    """
    out = []
    for raw in text.splitlines():
        line = raw.split("#", 1)[0].rstrip()
        m = re.match(r"^(\s*)(reveal|request|emit)(.*?)\b(to|by)\s+(\w+)"
                     r"(\s+via\s+\w+)?(\s+when\s+.*)?;\s*$", line)
        if m:
            out.append(f"{m.group(1)}{m.group(2)}{m.group(3)}{m.group(4)} probe"
                       f"{m.group(6) or ''}{m.group(7) or ''};")
        elif line.strip():
            out.append(raw)
    return "\n".join(out) + "\n"


def obtain_trace(policy_text, program_text, inputs, domains, work):
    """Concrete per-release trace on every feasible world.

    Prefer the real executable; when the symbolic checker denies the program
    (so `build` refuses), mirror the program onto a probe observer that knows
    every input, which reproduces each slot's presence flag and payload.

    Returns the releases as the program spells them. Only the trace parser
    sees the mirrored recipient, because the finite model declares the
    program's observers, not the probe.
    """
    releases = parse_releases(program_text)
    (work / "pol.rpl").write_text(policy_text)
    (work / "prog.ras").write_text(program_text)
    exe = work / "prog"
    r = run([CLI, "build", str(work / "pol.rpl"), str(work / "prog.ras"), "-o", str(exe)])
    source = "direct"
    if r.returncode != 0:
        mirror = mirror_program(program_text)
        (work / "mirror.ras").write_text(mirror)
        (work / "mirror.rpl").write_text(
            policy_text.rstrip() + "\nobserver probe budget 64;\n"
            + "".join(f"knows probe {n};\n" for n, _ in inputs))
        exe = work / "mirror"
        r = run([CLI, "build", str(work / "mirror.rpl"), str(work / "mirror.ras"),
                 "-o", str(exe)])
        if r.returncode != 0:
            raise SystemExit(f"mirror build failed:\n{r.stdout}{r.stderr}")
        source = "mirror"
    worlds = enumerate_worlds(exe, inputs, domains, work, source)
    traced = ([("probe", kind) for _, kind in releases]
              if source == "mirror" else releases)
    traces = trace_per_world(worlds, traced)
    return worlds, traces, releases, source


def build_model(policy_text, program_text, domains, work):
    inputs, assumes, scopes = parse_policy(policy_text)
    worlds, traces, releases, source = obtain_trace(
        policy_text, program_text, inputs, domains, work)
    combos = list(worlds)

    exprs = []
    for _, s in scopes:
        exprs += s["knows"] + s["allow"] + s["preserve"]
    exprs = list(dict.fromkeys(exprs))
    cols = probe_columns(policy_text, inputs, exprs, domains, work)

    views = {}
    for k, (name, _) in enumerate(inputs):
        views[name] = [str(c[k]) for c in combos]
    rel_views = []
    for j in range(len(releases)):
        name = f"rel{j}"
        views[name] = [traces[c][j] for c in combos]
        rel_views.append(name)
    for k, e in enumerate(exprs):
        missing = next((c for c in combos if c not in cols[e]), None)
        if missing is not None:
            raise SystemExit(f"probe did not cover {e} at {missing}")
        views[f"expr{k}"] = [cols[e][c] for c in combos]

    def clean(label):
        return re.sub(r"\s", "_", str(label))

    lines = [f"worlds {' '.join(f'w{i}' for i in range(len(combos)))}"]
    for name, labels in views.items():
        lines.append(f"view {name} {' '.join(clean(x) for x in labels)}")
    expr_name = {e: f"expr{k}" for k, e in enumerate(exprs)}
    for name, s in scopes:
        tag = "coalition" if s["members"] else "observer"
        members = f" {' '.join(s['members'])}" if s["members"] else ""
        lines.append(f"{tag} {name}{members} budget {s['budget']}")
        for kind in ("knows", "allow", "preserve"):
            for e in s[kind]:
                lines.append(f"  {kind} {expr_name[e]}")
    model = "\n".join(lines) + "\n"
    (work / "model.rsp").write_text(model)
    return combos, releases, rel_views, traces


def finite_verdict(work, releases, rel_views):
    db = work / "session.sqlite"
    if db.exists():
        db.unlink()
    r = run([PY, str(ROOT / "raspel.py"), "init", str(work / "model.rsp"), str(db)])
    if r.returncode != 0:
        raise SystemExit(f"finite init failed:\n{r.stdout}{r.stderr}")
    verdicts = []
    for j, view in enumerate(rel_views):
        r = run([PY, str(ROOT / "raspel.py"), "step", str(db), view, releases[j][0]])
        if r.returncode not in (0, 1):
            raise SystemExit(f"finite step failed:\n{r.stdout}{r.stderr}")
        ok = r.returncode == 0
        tail = r.stdout.strip().splitlines()
        verdicts.append((j, releases[j][0], ok, tail[-1] if tail else r.stderr.strip()))
        if not ok:
            break
    return verdicts


def symbolic_verdict(work, policy_text, program_text):
    (work / "sym.rpl").write_text(policy_text)
    (work / "sym.ras").write_text(program_text)
    r = run([CLI, "prove", str(work / "sym.rpl"), str(work / "sym.ras")])
    return r.returncode, r.stdout + r.stderr


TAGS = {}
PATHS = {}


def compare(policy, program, domains, label):
    work = Path(tempfile.mkdtemp(prefix="raspel-differential-"))
    combos, releases, rel_views, traces = build_model(policy, program, domains, work)
    finite = finite_verdict(work, releases, rel_views)
    code, out = symbolic_verdict(work, policy, program)
    finite_ok = len(finite) == len(rel_views) and all(ok for _, _, ok, _ in finite)
    if code == 0 or code == 1:
        symbolic_ok = code == 0
        tag = "AGREE" if finite_ok == symbolic_ok else ("UNSOUND" if symbolic_ok else "IMPRECISE")
    elif code == 2 and "INCONCLUSIVE" in out:
        tag = "INCONCLUSIVE"
    else:
        # A panic (101), a usage error or any other unexpected status is a
        # harness failure, never a verdict.
        tag = "ERROR"
    path = "shortcut" if "static bound" in out else "exact"
    PATHS[path] = PATHS.get(path, 0) + 1
    TAGS[tag] = TAGS.get(tag, 0) + 1
    symbolic_label = ("PASS" if code == 0 else "DENY" if code == 1
                      else "INCONCLUSIVE" if tag == "INCONCLUSIVE" else "ERROR")
    print(f"[{tag}] {label}: finite={'PASS' if finite_ok else 'DENY'} "
          f"symbolic={symbolic_label}")
    if tag != "AGREE":
        print(f"  finite: {finite}")
        print(f"  symbolic: {out.strip().splitlines()[:6]}")
        print(f"  workdir: {work}")
    elif work.exists():
        shutil.rmtree(work)
    return tag


CASES = [
    dict(label="limit (authorized predicate)",
         policy=(ROOT / "examples/symbolic/limit.rpl").read_text(),
         program=(ROOT / "examples/symbolic/limit.ras").read_text(),
         domains={"balance": [0, 1, 2, 3], "limit": [0, 1, 2, 3]}),
    dict(label="limit (raw balance reveal)",
         policy=(ROOT / "examples/symbolic/limit.rpl").read_text(),
         program="input balance: Int;\ninput limit: Int;\nreveal balance to merchant;\n",
         domains={"balance": [0, 1, 2, 3], "limit": [0, 1, 2, 3]}),
    dict(label="team (pooled preserve violation)",
         policy=(ROOT / "examples/symbolic/team.rpl").read_text(),
         program=(ROOT / "examples/symbolic/team.ras").read_text(),
         domains={"north": [True, False], "day": [True, False]}),
    dict(label="wallet (knows + allow)",
         policy=(ROOT / "examples/use-cases/wallet.rpl").read_text(),
         program=(ROOT / "examples/use-cases/wallet.ras").read_text(),
         domains={"balance": [0, 1, 2, 3], "price": [0, 1, 2, 3]}),
    dict(label="text label",
         policy='input t: Text;\nobserver r budget 1;\nallow r t == "A";\n',
         program='input t: Text;\nreveal if t == "A" { "A" } else { "B" } to r;\n',
         domains={"t": ["A", "B", "C"]}),
    dict(label="assume skips infeasible worlds",
         policy='input x: Int;\nassume x >= 0 && x <= 7;\n'
                'observer r budget 1;\nallow r x >= 4;\n',
         program='input x: Int;\nreveal x >= 4 to r;\n',
         domains={"x": list(range(10))}),
]


def random_case(rng, n):
    pool = list(dict.fromkeys(bool_expr(rng) for _ in range(rng.randint(2, 6))))
    allowed = rng.sample(pool, rng.randint(1, len(pool)))
    policy = ["input b0: Bool;", "input b1: Bool;", "input x: Int;",
              "assume x >= 0 && x <= 7;",
              f"observer r budget {rng.choice([1, 2, 2, 3, 4])};"]
    policy += [f"allow r {e};" for e in allowed]
    if rng.random() < 0.4:
        policy.append(f"preserve r {rng.choice(pool)};")
    program = ["input b0: Bool;", "input b1: Bool;", "input x: Int;"]
    for _ in range(rng.randint(1, 3)):
        e = rng.choice(allowed) if rng.random() < 0.85 else rng.choice(pool)
        guard = f" when {rng.choice(allowed)}" if rng.random() < 0.25 else ""
        program.append(f"reveal {e} to r{guard};")
    return dict(label=f"random#{n}", policy="\n".join(policy) + "\n",
                program="\n".join(program) + "\n",
                domains={"b0": [True, False], "b1": [True, False],
                         "x": list(range(8))})


def bool_expr(rng):
    k = rng.randint(0, 3)
    return rng.choice([
        "b0", "b1", "!b0", "!b1", f"x >= {k}", f"x < {k}", f"x == {k}",
        f"b0 && x >= {k}", f"b1 || x < {k}",
        f"if b0 {{ x >= {k} }} else {{ b1 }}", "b0 == b1"])


if __name__ == "__main__":
    import random
    if not shutil.which(Z3) and not Path(Z3).exists():
        raise SystemExit(f"z3 not found (set RASPEL_Z3): {Z3}")
    seed = int(sys.argv[1]) if len(sys.argv) > 1 else 3
    count = int(sys.argv[2]) if len(sys.argv) > 2 else 8
    rng = random.Random(seed)
    cases = CASES + [random_case(rng, n) for n in range(count)]
    for case in cases:
        try:
            compare(**case)
        except SystemExit as error:
            print(f"[ERROR] {case['label']}: {error}")
            TAGS["ERROR"] = TAGS.get("ERROR", 0) + 1
    print(TAGS, PATHS)
    # A run in which no case produced a conclusive verdict tested nothing:
    # a solver answering unknown to every query, or a harness that only
    # produced errors, must not read as a pass.
    conclusive = sum(v for k, v in TAGS.items() if k != "INCONCLUSIVE")
    failed = TAGS.get("UNSOUND") or TAGS.get("ERROR") or not conclusive
    raise SystemExit(1 if failed else 0)
