"""Four CPU kernels with a shared checked C driver and optional table and block baselines. No LTO."""
from argparse import ArgumentParser
import json
from math import ceil
import os
from pathlib import Path
import platform
from random import Random
import re
from shutil import copyfile
from statistics import median
from subprocess import run
from tempfile import TemporaryDirectory
from time import perf_counter_ns

ROOT = Path(__file__).resolve().parents[1]
SOURCES = ROOT / "benchmarks/native"
EXAMPLE = ROOT / "examples/native"
INCLUDES = ROOT / "compiler/include"
COMPILER = ROOT / "compiler/target/release/raspelc"
KERNELS = ("clearance", "temperature", "bands", "fanout")


def call(*args):
    return run(args, check=True, capture_output=True, text=True, timeout=90).stdout.strip()


def write_tables(root, cuts):
    """Store exact thresholds in output order, using the narrowest unsigned type."""
    largest = max(cuts)
    bits = next(width for width in (8, 16, 32, 64) if largest < 1 << width)
    values = ", ".join(map(str, cuts))
    (root / "cuts.h").write_text(f"static const uint{bits}_t CUTS[SLOTS] = {{{values}}};\n")
    (root / "cuts.rs").write_text(f"static CUTS: [u{bits}; SLOTS] = [{values}];\n")
    (root / "table_width.rs").write_text(f"{table_block_width(len(cuts))}\n")
    return bits


def block_width(slots, period):
    """Match the compiler's preferred widths when the period fits."""
    width = 32 if 32 % period == 0 else period * ((8 + period - 1) // period)
    return min(slots, width)


def table_block_width(slots):
    """Minimize the tail, breaking ties in favor of the widest table loop."""
    if slots < 16:
        return slots
    return min(range(32, 15, -1), key=lambda width: slots % width)


def prepare(root, kernel, slots, descending=False, stride=1, period=1, tables=False, guarded=False,
            guarded_routed=False):
    """Generate matching inputs before the compiler timers start."""
    guarded = guarded or guarded_routed
    if kernel not in ("bands", "fanout"):
        return
    source = "clearance" if kernel == "fanout" else kernel
    copyfile(SOURCES / f"{source}.rs", root / f"{source}.rs")
    (root / "slots.rs").write_text(f"{slots}\n")
    if kernel == "bands":
        (root / "width.rs").write_text(f"{block_width(slots, period)}\n")
        (root / "period.rs").write_text(f"{period}\n")
        (root / "stride.rs").write_text(f"{stride}\n")
    if kernel == "fanout":
        clearance = (EXAMPLE / "clearance.ras").read_text()
        (root / "fanout.ras").write_text(clearance + "\n" + "reveal clears to auction;\n" * (slots - 1))
        return
    cuts = [stride * (i + 1) + i % period for i in range(slots)]
    if descending:
        cuts.reverse()
    prefix = "input reading: Int; input pivot: Int; input ceiling: Int;\n"
    if guarded:
        (root / ("direct.ras" if guarded_routed else "bands.ras")).write_text(
            prefix + "let active = reading >= pivot;\n" + "".join(
                f"reveal reading >= {i} to panel when active;\n" for i in cuts))
    if guarded and not guarded_routed:
        # n + 1 possible present patterns and one absent vector.
        (root / "bands.rpl").write_text(
            prefix + f"assume reading <= ceiling; observer panel budget {(slots + 1).bit_length()};\n"
            + "allow panel reading; allow panel pivot;\n")
    elif guarded_routed or slots != 16 or descending or stride != 1:
        # With a known guard, each baseline cell contains either a
        # constant absence or at most slots + 1 threshold patterns.
        permissions = ("knows panel reading >= pivot; allow panel reading;\n" if guarded_routed else
                       "".join(f"allow panel reading >= {i};\n" for i in cuts))
        suffix = " when upper" if guarded_routed else ""
        (root / "bands.rpl").write_text(
            prefix + f"assume reading <= ceiling; observer panel budget {slots.bit_length()};\n"
            + permissions)
        (root / "bands.ras").write_text(
            prefix + "let upper = reading >= pivot;\n" + "".join(
                f"reveal if upper {{ pivot >= {i} || reading >= {i} }} "
                f"else {{ pivot >= {i} && reading >= {i} }} to panel{suffix};\n" for i in cuts))
    if tables:
        return write_tables(root, cuts)


def compile_one(kernel, name, obj, slots, descending=False, stride=1, period=1, guarded=False,
                guarded_routed=False):
    guarded = guarded or guarded_routed
    lang, mode = name.split("/")
    table = mode.startswith("table-")
    mode = mode.removeprefix("table-")
    width = None
    if mode in ("translated", "blocked", "hinted"):
        width = table_block_width(slots) if table else block_width(slots, period)
    source = "clearance" if kernel == "fanout" else kernel
    if lang == "raspel":
        flags = ["--no-rewrite"] if mode == "plain" else []
        custom = kernel == "bands" and (guarded or slots != 16 or descending or stride != 1)
        rules = obj.parent if custom else EXAMPLE
        program = (obj.parent if kernel == "fanout" else rules) / f"{kernel}.ras"
        if mode == "direct":
            program = obj.parent / "direct.ras"
        cmd = [COMPILER, "object", *flags, rules / f"{source}.rpl", program]
    elif lang == "c":
        flags = ["-DROUTED"] if mode == "routed" else []
        if kernel in ("bands", "fanout"):
            flags.append(f"-DSLOTS={slots}")
        if kernel == "bands":
            flags.extend([f"-DSTRIDE={stride}LL", f"-DPERIOD={period}"])
        if guarded:
            flags.append("-DGUARDED")
        if width is not None:
            flags.append(f"-DBLOCK={width}")
        if mode == "hinted":
            flags.append("-DLOOP_HINTS")
        if table:
            flags.extend(["-DTABLE", "-I", obj.parent])
        elif descending:
            flags.append("-DDESCENDING")
        cmd = ["clang", "-std=c11", "-O3", *flags, "-I", INCLUDES, "-c", SOURCES / f"{source}.c"]
    else:
        flags = ["--cfg", "routed"] if mode == "routed" else []
        if guarded:
            flags.extend(["--cfg", "guarded"])
        if width is not None:
            flags.extend(["--cfg", "table_blocked" if table else "translated"])
        if table:
            flags.extend(["--cfg", "table"])
        elif kernel == "bands":
            flags.extend(["--cfg", "custom_stride"])
        if descending:
            flags.extend(["--cfg", "descending"])
        rust = SOURCES
        if kernel in ("bands", "fanout"):
            flags.extend(["--cfg", "custom_slots"])
            rust = obj.parent
        cmd = ["rustc", "--edition=2021", "--crate-type=lib", "-C", "opt-level=3",
               "-C", "panic=abort", *flags, "--emit=obj", rust / f"{source}.rs"]
    start = perf_counter_ns()
    log = call(*cmd, "-o", obj)
    elapsed = (perf_counter_ns() - start) / 1_000_000
    stats = {"wall_ms": elapsed, "bytes": obj.stat().st_size}
    if width is not None:
        stats["block_width"] = width
    if lang == "raspel":
        stats.update({k: int(v) for k, v in re.findall(r"([a-z_]+)=(\d+)", log)})
        # Direct guarded tests require no substitutions. Masked choices
        # become eligible for the shared proof at 64 slots.
        bands = slots if not guarded or (guarded_routed and slots >= 64) else 0
        expected = {"clearance": 1, "temperature": 1, "bands": bands, "fanout": slots}
        rewrites = expected[kernel] if mode == "optimized" else 0
        shared = guarded_routed and rewrites > 0
        if (stats["slots"] != slots or stats["rewrites"] != rewrites
                or (shared and stats["queries"] != 1)):
            raise RuntimeError(f"unexpected plan for {name}: {log}")
    return stats


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--samples", type=int, default=30)
    parser.add_argument("--builds", type=int, default=5)
    parser.add_argument("--json", type=Path)
    parser.add_argument("--kernel", choices=KERNELS, help="benchmark only this workload")
    parser.add_argument("--slots", type=int, help="output count for bands (1–1024) or fanout (1–8192)")
    parser.add_argument("--stride", type=int, help="base spacing between bands (default 1)")
    parser.add_argument("--period", type=int, help="add repeating offsets 0 through period-1 to bands")
    parser.add_argument("--tables", action="store_true", help="also time Rust and C with precomputed bands")
    guards = parser.add_mutually_exclusive_group()
    guards.add_argument("--guarded", action="store_true", help="release bands only when reading >= pivot")
    guards.add_argument("--guarded-routed", action="store_true",
                        help="route bands through a pivot when the observer knows the guard")
    parser.add_argument("--guard-percent", type=int, metavar="N",
                        help="target percent of timed rows with a true guard (0–100)")
    parser.add_argument("--translated", action="store_true",
                        help="add Rust and C block loops and a hinted C loop, also for --tables")
    parser.add_argument("--descending", action="store_true", help="emit bands in descending threshold order")
    parser.add_argument("--passes", type=int, default=512, help="passes over 8192 rows per sample")
    args = parser.parse_args()
    if args.stride is not None and args.kernel != "bands":
        parser.error("--stride requires --kernel bands")
    if args.stride is None:
        args.stride = 1
    if args.period is not None and args.kernel != "bands":
        parser.error("--period requires --kernel bands")
    if args.period is None:
        args.period = 1
    for option in ("guarded", "guarded-routed", "translated", "tables", "descending"):
        if getattr(args, option.replace("-", "_")) and args.kernel != "bands":
            parser.error(f"--{option} requires --kernel bands")
    args.guarded = args.guarded or args.guarded_routed
    if args.guard_percent is not None:
        if not args.guarded:
            parser.error("--guard-percent requires --guarded or --guarded-routed")
        if not 0 <= args.guard_percent <= 100:
            parser.error("--guard-percent must be between 0 and 100")
    if args.slots is not None:
        limit = {"bands": 1024, "fanout": 8192}.get(args.kernel)
        if limit is None:
            parser.error("--slots requires --kernel bands or --kernel fanout")
        if not 1 <= args.slots <= limit:
            parser.error(f"{args.kernel} requires between 1 and {limit} slots")
    if not 1 <= args.passes <= 262143:
        parser.error("passes must be positive and total calls must fit a signed 32-bit integer")
    if min(args.samples, args.builds) < 1:
        parser.error("sample and build counts must be positive")
    names = ["raspel/optimized", "raspel/plain", "rust/direct", "rust/routed", "c/direct", "c/routed"]
    if args.tables:
        names.extend(["rust/table-direct", "rust/table-routed", "c/table-direct", "c/table-routed"])
    if args.guarded_routed:
        names.append("raspel/direct")
    elif args.guarded:
        names = [name for name in names if not name.endswith("routed")]
    if args.translated:
        names.extend(["rust/translated", "c/translated", "c/hinted"])
        if args.tables:
            names.extend(["rust/table-blocked", "c/table-blocked", "c/table-hinted"])
    kernels = [args.kernel] if args.kernel else KERNELS
    defaults = {"clearance": 1, "temperature": 2, "bands": 16, "fanout": 128}
    sizes = {k: args.slots or defaults[k] for k in kernels}
    if "bands" in sizes:
        n = sizes["bands"]
        if args.stride < 1:
            parser.error("--stride must be positive")
        if not 1 <= args.period <= min(n, args.stride):
            parser.error("--period must be positive and at most both --slots and --stride")
        if n * args.stride + (n - 1) % args.period > 2**63 - 1:
            parser.error("--stride and --period must keep all thresholds in signed 64-bit range")
    data = {k: measure(args, names, k, size) for k, size in sizes.items()}
    if args.json:
        env = {"os": platform.platform(), "rustc": call("rustc", "-Vv"),
               "clang": call("clang", "--version").splitlines()[0],
               "z3": call(os.getenv("RASPEL_Z3", "z3"), "-version"),
               "rows": 8192, "passes": args.passes, "slots": sizes,
               "descending": args.descending, "stride": args.stride, "period": args.period,
               "tables": args.tables, "guarded": args.guarded, "guarded_routed": args.guarded_routed,
               "guard_percent": args.guard_percent, "translated": args.translated,
               "warmups": 1, "shuffle_seed": 1138}
        args.json.write_text(json.dumps({"environment": env, "results": data}, indent=2) + "\n")


def measure(args, names, kernel, slots):
    guard_percent = getattr(args, "guard_percent", None)
    direction = " descending" if args.descending else ""
    if args.stride != 1:
        direction += f" stride={args.stride}"
    if args.period != 1:
        direction += f" period={args.period}"
    if args.guarded:
        direction += " guarded-routed" if args.guarded_routed else " guarded"
        if guard_percent is not None:
            direction += f" guard-percent={guard_percent}"
    print(f"{kernel}{direction} (slots={slots}, passes={args.passes})")
    data = {name: {"compile": [], "ns_per_call": []} for name in names}
    rng = Random(1138)
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        bits = prepare(root, kernel, slots, args.descending, args.stride, args.period,
                       args.tables, args.guarded, args.guarded_routed)
        driver = root / "driver.o"
        flags = [f"-D{kernel.upper()}", f"-DSLOTS={slots}", f"-DPASSES={args.passes}"]
        if kernel == "bands":
            flags.extend([f"-DSTRIDE={args.stride}LL", f"-DPERIOD={args.period}"])
        if args.guarded:
            flags.extend(["-DGUARDED", "-DREPORT_GUARD"])
            if guard_percent is not None:
                flags.append(f"-DGUARD_PERCENT={guard_percent}")
        if args.descending:
            flags.append("-DDESCENDING")
        call("clang", "-std=c11", "-O3", *flags, "-I", INCLUDES, "-c", SOURCES / "driver.c", "-o", driver)
        bins = {}
        for rep in range(-1, args.builds):
            for name in rng.sample(names, len(names)):
                binary = root / name.replace("/", "-")
                obj = binary.with_suffix(".o")
                obj.unlink(missing_ok=True)
                stats = compile_one(kernel, name, obj, slots, args.descending,
                                    args.stride, args.period, args.guarded, args.guarded_routed)
                if "/table-" in name:
                    stats["table_bits"] = bits
                if rep >= 0:
                    data[name]["compile"].append(stats)
                if rep == args.builds - 1:
                    call("clang", driver, obj, "-o", binary)
                    bins[name] = binary
        present_rows = None
        for rep in range(-1, args.samples):
            for name in rng.sample(names, len(names)):
                result = call(bins[name])
                if args.guarded:
                    count, result = result.split()
                    if present_rows is not None and int(count) != present_rows:
                        raise RuntimeError(f"inconsistent guard counts for {name}")
                    present_rows = int(count)
                    data[name]["present_rows"] = present_rows
                value = float(result)
                if rep >= 0:
                    data[name]["ns_per_call"].append(value)

    if args.guarded:
        print(f"Guard true on {present_rows} of 8192 timed rows per pass")
    print("implementation       median ns/call    p95 ns/call    object build ms")
    for name in names:
        times = sorted(data[name]["ns_per_call"])
        build = median(s["wall_ms"] for s in data[name]["compile"])
        print(f"{name:20} {median(times):14.3f} {times[ceil(.95*len(times))-1]:14.3f} {build:18.2f}")
    return data


if __name__ == "__main__":
    main()
