"""Check the ordering lemmas and demand witnesses for each weakened rule."""
from pathlib import Path
import subprocess

source = Path(__file__).with_name("ordering.smt2").read_text(encoding="utf-8")


def check(name, model, expected):
    result = subprocess.run(
        ["z3", "-in", "-smt2"], input=model, text=True, capture_output=True,
        timeout=20, check=True,
    )
    if result.stdout.strip() != expected or result.stderr:
        raise SystemExit(f"{name} expected {expected}, got {result.stdout} {result.stderr}")
    print(name, expected)


check("ordering", source, "unsat")
for mutation, old, new in [
    ("short prepare quorum", "(prepare f)", "(* 2 f)"),
    ("short accept quorum", "(accept f)", "(* 2 f)"),
    ("forget acceptance on promise", "k a seen", "k 0 seen"),
    ("allow stale adoption", "(>= d prior)", "true"),
    ("drop inherited fact", "(or retained added)", "added"),
]:
    if source.count(old) != 1:
        raise SystemExit(f"ambiguous mutation {mutation}")
    check(mutation, source.replace(old, new), "sat")
