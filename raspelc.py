"""Driver for Raspel's finite compiler. Python 3.9+, cargo and rustc."""
import argparse
from dataclasses import dataclass
import operator
import os
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory
from typing import Optional

from check import split
from raspel import Model

MANIFEST = Path(__file__).resolve().parent / "compiler/Cargo.toml"
OPS = {"==": operator.eq, "!=": operator.ne, ">": operator.gt, "<": operator.lt,
       ">=": operator.ge, "<=": operator.le, "&&": operator.and_, "||": operator.or_}
# Linear integer arithmetic. The front end only admits a literal factor and a
# positive literal divisor; division rounds toward negative infinity.
ARITHMETIC = {"+": operator.add, "-": operator.sub, "*": operator.mul,
              "/": operator.floordiv, "min": min, "max": max}
RUST_ARITHMETIC = {"/": "{a}.div_euclid({b})", "min": "{a}.min({b})",
                   "max": "{a}.max({b})"}
I64 = range(-(2**63), 2**63)


@dataclass
class Effect:
    line: int
    receiver: str
    reg: int
    values: tuple
    guard: Optional[int] = None
    decisions: tuple = ()
    request: bool = False


def frontend(source):
    build = subprocess.run(["cargo", "run", "--quiet", "--offline", "--locked",
                            "--manifest-path", str(MANIFEST), "--", str(source)],
                           capture_output=True, text=True)
    if build.returncode:
        raise ValueError(build.stderr.strip())
    return build.stdout


def convert(ty, value):
    if ty == "Int" and re.fullmatch("-?[0-9]+", value) and -(2**63) <= int(value) < 2**63:
        return int(value)
    if ty == "Bool" and value in ("true", "false"):
        return value == "true"
    if ty == "Text":
        return value
    raise ValueError(f"invalid {ty} input {value!r}")


def literal(x):
    if type(x) is bool:
        return "true" if x else "false"
    if type(x) is int:
        return f"{x}i64"
    # Only ASCII hex escapes enter generated source, including for model labels.
    return '"' + "".join(f"\\u{{{ord(ch):x}}}" for ch in x) + '"'


def lower(ir, model):
    """Compute exact finite denotations and lower the same registers to Rust."""
    registers, effects, rust = [], [], []
    n = len(model.worlds)
    for row in ir.splitlines():
        where, ty, op, operands = row.split(" ", 3)
        if ty in ("reveal", "request"):
            receiver, *extra = operands.split()
            if receiver not in model.initial:
                raise ValueError(f"line {where}: unknown individual recipient {receiver!r}")
            guard = int(extra[0]) if extra else None
            decisions = registers[guard] if guard is not None else (True,) * n
            # None is outside the language's three payload types.
            values = tuple(v if visible else None
                           for v, visible in zip(registers[int(op)], decisions))
            effects.append(Effect(int(where), receiver, int(op), values, guard,
                                  decisions, ty == "request"))
            continue
        if op == "input":
            if operands not in model.views:
                raise ValueError(f"line {where}: missing input view {operands!r}")
            try:
                values = tuple(convert(ty, x) for x in model.views[operands])
            except ValueError as e:
                raise ValueError(f"line {where}: {e}") from e
            expr = "[" + ",".join(map(literal, values)) + "][row]"
        elif op == "const":
            x = operands[1:-1] if ty == "Text" else convert(ty, operands)
            values, expr = (x,) * n, literal(x)
        else:
            ids = list(map(int, operands.split()))
            args = [registers[i] for i in ids]
            names = [f"r{i}" for i in ids]
            if op == "select":
                values = tuple(a if g else b for g, a, b in zip(*args))
                expr = f"if {names[0]} {{ {names[1]} }} else {{ {names[2]} }}"
            elif op == "!":
                values = tuple(not a for a in args[0])
                expr = "!" + names[0]
            elif op in ARITHMETIC:
                values = tuple(ARITHMETIC[op](a, b) for a, b in zip(*args))
                # Every register is computed in every world, so a world that
                # leaves the signed 64-bit range anywhere is outside the model.
                for world, v in zip(model.worlds, values):
                    if v not in I64:
                        raise ValueError(f"line {where}: '{op}' leaves the signed 64-bit "
                                         f"range in world {world}")
                template = RUST_ARITHMETIC.get(op, "{a} " + op + " {b}")
                expr = template.format(a=names[0], b=names[1])
            else:
                values = tuple(OPS[op](a, b) for a, b in zip(*args))
                expr = f"{names[0]} {op} {names[1]}"
        rust.append(f"let r{len(registers)} = {expr};")
        registers.append(values)
    return effects, rust


def check_effects(model, effects):
    """Start from the declared baseline and validate every prefix."""
    state, log = model.initial, []
    for event in effects:
        if event.request:
            pair = split(state[event.receiver], event.decisions)
            if pair:
                a, b = (model.worlds[i] for i in pair)
                log.append(f"line {event.line}: DENY {event.receiver} | strategy: "
                           f"cannot distinguish {a} and {b} before the request")
                return False, "\n".join(log)
        state, ok, report = model.observe(state, event.values, [event.receiver])
        kind = "request" if event.request else "reveal"
        log.append(f"line {event.line}: {kind} r{event.reg} to {event.receiver}\n{report}")
        if not ok:
            return False, "\n".join(log)
    return True, "\n".join(log)


def build_native(path, model, effects, rust):
    """Build a local simulator and compare all native traces before installation."""
    if path.exists() or path.is_symlink():
        raise ValueError(f"output already exists: {path}")
    n = len(model.worlds)
    lines = ["#![allow(unused_variables)]", "fn simulate(row: usize) {", *rust]
    for e in effects:
        if e.guard is not None:
            lines.append(f"if r{e.guard} {{")
        lines.append(f'println!("{e.receiver}\\t{{}}", r{e.reg});')
        if e.guard is not None:
            lines.append("}")
    lines += ["}", "fn main() {",
              "let arg = std::env::args().nth(1).unwrap_or_default();",
              f'if arg == "--all" {{ for i in 0..{n} {{simulate(i)}} return; }}',
              f'if let Some(i) = arg.parse::<usize>().ok().filter(|i| *i < {n}) {{',
              "simulate(i);", "} else {",
              f'eprintln!("expected a world index 0..{n-1} or --all");',
              "std::process::exit(2);", "}", "}"]
    with TemporaryDirectory(dir=path.parent) as tmp:
        binary = Path(tmp).resolve() / "simulator"
        subprocess.run(["rustc", "--edition=2021", "--crate-name", "raspel_program",
                        "-", "-o", str(binary)], input="\n".join(lines), text=True, check=True)
        trace = subprocess.check_output([str(binary), "--all"])
        expected = "".join(
            f"{e.receiver}\t{str(e.values[i]).lower() if type(e.values[i]) is bool else e.values[i]}\n"
            for i in range(n) for e in effects if e.values[i] is not None)
        if trace != expected.encode("utf-8"):
            raise ValueError("native trace mismatch, refusing to install output")
        os.link(binary, path)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("action", choices=["check", "build"])
    p.add_argument("model", type=Path)
    p.add_argument("source", type=Path)
    p.add_argument("--dump-ir", action="store_true")
    p.add_argument("-o", "--output", type=Path)
    args = p.parse_args()
    if (args.action == "build") != (args.output is not None):
        p.error("specify -o OUTPUT only and always for build")
    try:
        model = Model(args.model.read_text(encoding="utf-8"))
        ir = frontend(args.source)
        if args.dump_ir:
            print(ir, end="")
        effects, rust = lower(ir, model)
        ok, report = check_effects(model, effects)
        print(report)
        if not ok:
            print("REJECTED")
            return 1
        if args.output:
            build_native(args.output, model, effects, rust)
            print(f"BUILT {args.output} | verified {len(model.worlds)} native traces")
        else:
            print("ACCEPTED")
        return 0
    except (OSError, ValueError, subprocess.CalledProcessError) as e:
        print(f"raspelc: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
