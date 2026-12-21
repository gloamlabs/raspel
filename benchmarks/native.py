"""Four CPU kernels, six implementations per kernel, one checked C driver. No LTO."""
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


def prepare(root, kernel, slots, descending=False, stride=1):
    """Generate matching inputs before the compiler timers start."""
    if kernel not in ("bands", "fanout"):
        return
    source = "clearance" if kernel == "fanout" else kernel
    copyfile(SOURCES / f"{source}.rs", root / f"{source}.rs")
    (root / "slots.rs").write_text(f"{slots}\n")
    if kernel == "bands":
        (root / "stride.rs").write_text(f"{stride}\n")
    if kernel == "fanout":
        clearance = (EXAMPLE / "clearance.ras").read_text()
        (root / "fanout.ras").write_text(clearance + "\n" + "reveal clears to auction;\n" * (slots - 1))
    elif slots != 16 or descending or stride != 1:
        # The default workload uses the checked-in example verbatim.
        prefix = "input reading: Int; input pivot: Int; input ceiling: Int;\n"
        cuts = range(slots * stride, 0, -stride) if descending else range(stride, (slots + 1) * stride, stride)
        (root / "bands.rpl").write_text(
            prefix + f"assume reading <= ceiling; observer panel budget {slots.bit_length()};\n"
            + "".join(f"allow panel reading >= {i};\n" for i in cuts))
        (root / "bands.ras").write_text(
            prefix + "let upper = reading >= pivot;\n" + "".join(
                f"reveal if upper {{ pivot >= {i} || reading >= {i} }} "
                f"else {{ pivot >= {i} && reading >= {i} }} to panel;\n" for i in cuts))


def compile_one(kernel, name, obj, slots, descending=False, stride=1):
    lang, mode = name.split("/")
    source = "clearance" if kernel == "fanout" else kernel
    if lang == "raspel":
        flags = ["--no-rewrite"] if mode == "plain" else []
        custom = kernel == "bands" and (slots != 16 or descending or stride != 1)
        rules = obj.parent if custom else EXAMPLE
        program = (obj.parent if kernel == "fanout" else rules) / f"{kernel}.ras"
        cmd = [COMPILER, "object", *flags, rules / f"{source}.rpl", program]
    elif lang == "c":
        flags = ["-DROUTED"] if mode == "routed" else []
        if kernel in ("bands", "fanout"):
            flags.append(f"-DSLOTS={slots}")
        if kernel == "bands":
            flags.append(f"-DSTRIDE={stride}LL")
        if descending:
            flags.append("-DDESCENDING")
        cmd = ["clang", "-std=c11", "-O3", *flags, "-I", INCLUDES, "-c", SOURCES / f"{source}.c"]
    else:
        flags = ["--cfg", "routed"] if mode == "routed" else []
        if kernel == "bands":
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
    if lang == "raspel":
        stats.update({k: int(v) for k, v in re.findall(r"([a-z_]+)=(\d+)", log)})
        expected = {"clearance": 1, "temperature": 1, "bands": slots, "fanout": slots}
        if stats["slots"] != slots or stats["rewrites"] != (expected[kernel] if mode == "optimized" else 0):
            raise RuntimeError(f"unexpected plan for {name}: {log}")
    return stats


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--samples", type=int, default=30)
    parser.add_argument("--builds", type=int, default=5)
    parser.add_argument("--json", type=Path)
    parser.add_argument("--kernel", choices=KERNELS, help="benchmark only this workload")
    parser.add_argument("--slots", type=int, help="output count for bands (1–1024) or fanout (1–8192)")
    parser.add_argument("--stride", type=int, help="positive spacing between bands (default 1)")
    parser.add_argument("--descending", action="store_true", help="emit bands in descending threshold order")
    parser.add_argument("--passes", type=int, default=512, help="passes over 8192 rows per sample")
    args = parser.parse_args()
    if args.stride is not None and args.kernel != "bands":
        parser.error("--stride requires --kernel bands")
    if args.stride is None:
        args.stride = 1
    if args.descending and args.kernel != "bands":
        parser.error("--descending requires --kernel bands")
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
    kernels = [args.kernel] if args.kernel else KERNELS
    defaults = {"clearance": 1, "temperature": 2, "bands": 16, "fanout": 128}
    sizes = {k: args.slots or defaults[k] for k in kernels}
    if "bands" in sizes and not 1 <= args.stride <= (2**63 - 1) // sizes["bands"]:
        parser.error("--stride must be positive and the largest threshold must fit a signed 64-bit integer")
    data = {k: measure(args, names, k, size) for k, size in sizes.items()}
    if args.json:
        env = {"os": platform.platform(), "rustc": call("rustc", "-Vv"),
               "clang": call("clang", "--version").splitlines()[0],
               "z3": call(os.getenv("RASPEL_Z3", "z3"), "-version"),
               "rows": 8192, "passes": args.passes, "slots": sizes,
               "descending": args.descending, "stride": args.stride,
               "warmups": 1, "shuffle_seed": 1138}
        args.json.write_text(json.dumps({"environment": env, "results": data}, indent=2) + "\n")


def measure(args, names, kernel, slots):
    direction = " descending" if args.descending else ""
    if args.stride != 1:
        direction += f" stride={args.stride}"
    print(f"{kernel}{direction} (slots={slots}, passes={args.passes})")
    data = {name: {"compile": [], "ns_per_call": []} for name in names}
    rng = Random(1138)
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        prepare(root, kernel, slots, args.descending, args.stride)
        driver = root / "driver.o"
        flags = [f"-D{kernel.upper()}", f"-DSLOTS={slots}", f"-DPASSES={args.passes}"]
        if kernel == "bands":
            flags.append(f"-DSTRIDE={args.stride}LL")
        if args.descending:
            flags.append("-DDESCENDING")
        call("clang", "-std=c11", "-O3", *flags, "-I", INCLUDES, "-c", SOURCES / "driver.c", "-o", driver)
        bins = {}
        for rep in range(-1, args.builds):
            for name in rng.sample(names, len(names)):
                binary = root / name.replace("/", "-")
                obj = binary.with_suffix(".o")
                obj.unlink(missing_ok=True)
                stats = compile_one(kernel, name, obj, slots, args.descending, args.stride)
                if rep >= 0:
                    data[name]["compile"].append(stats)
                if rep == args.builds - 1:
                    call("clang", driver, obj, "-o", binary)
                    bins[name] = binary
        for rep in range(-1, args.samples):
            for name in rng.sample(names, len(names)):
                value = float(call(bins[name]))
                if rep >= 0:
                    data[name]["ns_per_call"].append(value)

    print("implementation       median ns/call    p95 ns/call    object build ms")
    for name in names:
        times = sorted(data[name]["ns_per_call"])
        build = median(s["wall_ms"] for s in data[name]["compile"])
        print(f"{name:20} {median(times):14.3f} {times[ceil(.95*len(times))-1]:14.3f} {build:18.2f}")
    return data


if __name__ == "__main__":
    main()
