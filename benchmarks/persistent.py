"""Measure ordinary and specialized Rust mailbox runs with identical histories.

Every operation has a fresh ID and starts a new CLI process. Timings include
startup, admission, evaluation and durable commit (or denial). Initialization,
reads and byte comparisons are outside the timer. Only synthetic inputs are used.
"""
from argparse import ArgumentParser
import json
import os
from pathlib import Path
import platform
from statistics import median
from subprocess import run
from tempfile import TemporaryDirectory
from time import perf_counter_ns

ROOT = Path(__file__).resolve().parents[1]
EXAMPLES = ROOT / "examples/persistent"
DEFAULT = ROOT / "compiler/target/release/raspelc"
MODES = {"ordinary": (), "specialized": ("--specialize-known",)}
# Expected structural proof and guard reuse, independent of concrete inputs.
PLANS = {"adult": (0, 0), "label": (1, 0), "gated": (0, 1),
         "repeat": (1, 1), "unmasked": (0, 0), "forbidden": None}


def invoke(cli, *args, data=b"", code=0, output=b"", env=None):
    start = perf_counter_ns()
    result = run([cli, "runtime", *args], input=data, capture_output=True, timeout=20, env=env)
    ms = (perf_counter_ns() - start) / 1_000_000
    if result.returncode != code or result.stdout != output:
        raise RuntimeError((result, code, output))
    return ms, result.stderr.decode().splitlines()


def initialize(cli, state, data):
    invoke(cli, "init", "--backend", "rust", EXAMPLES / "eligibility.rpl", state, data=data)


def snapshot(state):
    return (state / "state.rruntime").read_bytes()


def solver_control(cli):
    """Check a structural hit and a novel payload with Z3 unavailable."""
    with TemporaryDirectory() as tmp:
        state = Path(tmp) / "state"
        initialize(cli, state, b"17\ntrue\n")
        invoke(cli, "run", state, "first", EXAMPLES / "adult.ras")
        offline = dict(os.environ, RASPEL_Z3=str(Path(tmp) / "missing"))
        invoke(cli, "run", state, "derived", EXAMPLES / "label.ras",
               "--specialize-known", env=offline)
        invoke(cli, "read", state, "derived", "app", output=b'"no"\n')
        before = snapshot(state)
        _, errors = invoke(cli, "run", state, "novel", EXAMPLES / "gated.ras",
                           "--specialize-known", code=2, env=offline)
        if "cannot start Z3" not in "\n".join(errors) or snapshot(state) != before:
            raise RuntimeError("novel payload must fail closed without a solver")


def trial(cli, index):
    # Each of the four combinations runs in both orders every eight trials.
    age, premium = (17, 18)[index % 2], (b"false", b"true")[index // 2 % 2]
    data = f"{age}\n".encode() + premium + b"\n"
    gated = premium if age >= 18 else b"absent"
    expected = {"adult": b"true" if age >= 18 else b"false",
                "label": b'"yes"' if age >= 18 else b'"no"',
                "gated": gated, "repeat": gated, "unmasked": premium, "forbidden": None}
    order = list(MODES)
    if (index + index // 4) % 2:
        order.reverse()
    times = {mode: {} for mode in order}
    with TemporaryDirectory() as tmp:
        states = {mode: Path(tmp) / mode for mode in order}
        for state in states.values():
            initialize(cli, state, data)
        for phase, plan in PLANS.items():
            record = expected[phase]
            denied = record is None
            for mode, state in states.items():
                before = snapshot(state)
                ms, lines = invoke(cli, "run", state, phase, EXAMPLES / f"{phase}.ras",
                                   *MODES[mode], code=int(denied))
                times[mode][phase] = ms
                markers = ["DENIED | no release committed" if denied else f"COMMITTED {phase}"]
                if mode == "specialized" and plan is not None:
                    markers.insert(0, f"PERSISTENT | reused={plan[0]} guard={plan[1]}")
                if lines != markers:
                    raise RuntimeError((mode, phase, lines, markers))
                if denied and snapshot(state) != before:
                    raise RuntimeError(f"{mode} mutated state on denial")
                invoke(cli, "read", state, phase, "app", code=2 if denied else 0,
                       output=b"" if denied else record + b"\n")
            if snapshot(states["ordinary"]) != snapshot(states["specialized"]):
                raise RuntimeError(f"runtime snapshots differ after {phase}")
    return {"age": age, "premium": premium == b"true", "order": order, "ms": times}


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, default=DEFAULT)
    parser.add_argument("--samples", type=int, default=16, help="paired trials, ideally a multiple of 8")
    parser.add_argument("--json", type=Path, help="write metadata, summary and raw pairs")
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("--samples must be positive")
    cli = args.cli.resolve()
    solver_control(cli)
    trial(cli, -1)
    samples = [trial(cli, i) for i in range(args.samples)]
    print(f"Rust mailbox, {len(samples)} pairs, 1 warm-up pair, fresh CLI per operation")
    print("phase      ordinary_ms  specialized_ms  median_paired_speedup")
    summary = {}
    for phase in PLANS:
        pairs = [(s["ms"]["ordinary"][phase], s["ms"]["specialized"][phase]) for s in samples]
        ordinary, specialized = (median(column) for column in zip(*pairs))
        speedup = median(a / b for a, b in pairs)
        summary[phase] = {"ordinary_ms": ordinary, "specialized_ms": specialized,
                          "median_paired_speedup": speedup}
        print(f"{phase:10} {ordinary:11.3f} {specialized:15.3f} {speedup:21.2f}x")
    if args.json:
        solver = run([os.getenv("RASPEL_Z3", "z3"), "-version"],
                     capture_output=True, text=True, check=True).stdout.strip()
        report = {"method": __doc__, "os": platform.platform(), "python": platform.python_version(),
                  "z3": solver, "warmup_pairs": 1, "summary": summary, "samples": samples}
        args.json.write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
