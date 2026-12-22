"""Compare the two schedulers only after checking decisions and fixture logs."""

import json
import math
import statistics
import sys
from collections import Counter

from fast import schedule, steps
from placement import check_regions, normalize, placement

EVENTS = [
    "enrollment replay",
    "false acknowledgment",
    "false acknowledgment",
    "enrollment replay",
    "false acknowledgment",
    "false acknowledgment",
    "invalid record",
    "withheld read",
    "withheld prepare after storage",
    "withheld accept after storage",
    "withheld accept after storage",
]


def check_cases(cases):
    expected = [
        (i, fast, label, verdict)
        for i, fast, rows in schedule()
        for label, _, _, _, verdict in rows
    ]
    if len(expected) != 80 or len(cases) != 80:
        raise ValueError("Incomplete trial set")
    for c, (i, fast, label, verdict) in zip(cases, expected, strict=True):
        if (
            c["fast"] is not fast
            or c["faulty"] != i
            or c["case"] != label
            or c["verdict"] != verdict
            or c["expected"] != verdict
        ):
            raise ValueError(f"Unexpected decision or schedule at {label}, slot {i}")
        if not math.isfinite(c["ms"]) or c["ms"] <= 0:
            raise ValueError("Invalid timing")
        if (
            label.startswith("withheld")
            and (not fast or "outage" in label)
            and c["ms"] < 4900
        ):
            raise ValueError("Expected timeout absent")


def check(lines):
    lines = list(normalize(lines))
    fields, cases, _ = placement(lines)
    check_cases(cases)
    for i in range(4):
        prefix = f"slot-{i}\tExercise the distributed quorum\t"
        body = [
            line[len(prefix) :].strip().partition(" ")[2]
            for line in lines
            if line.startswith(prefix)
        ]
        controls = [s for s in body if s.startswith(f"witness {i} ")]
        if controls != [f"witness {i} {cmd} confirmed" for cmd in steps(i)] + [
            f"witness {i} stopped"
        ]:
            raise ValueError(f"Incomplete controls for slot {i}")
        sizes = [s for s in body if s.startswith("Lab ciphertext bytes")]
        if sizes != ["Lab ciphertext bytes 1048596"] * 12:
            raise ValueError(f"Record size or fixture count differs in slot {i}")
        injected = [
            s.removeprefix("injected ") for s in body if s.startswith("injected ")
        ]
        if injected != EVENTS * 2:
            raise ValueError(f"Slot {i} injection mismatch {injected}")
    return fields, cases


def summary(cases):
    check_cases(cases)
    results = []
    for label in dict.fromkeys(c["case"] for c in cases):
        base, fast = [
            statistics.median(
                c["ms"] for c in cases if c["case"] == label and c["fast"] is flag
            )
            for flag in (False, True)
        ]
        results.append(
            {
                "case": label,
                "baseline_median_ms": round(base, 2),
                "fast_median_ms": round(fast, 2),
                "speedup": round(base / fast, 3),
            }
        )
    return results


if __name__ == "__main__":
    fields, cases = check(sys.stdin.readlines())
    print("80 calls and 88 witness events verified")
    for k, v in sorted(fields.items()):
        print(k, v.get("Cloud"), v.get("Region"))
    for flag in (False, True):
        print("fast", flag, Counter(c["verdict"] for c in cases if c["fast"] is flag))
    for row in summary(cases):
        print(json.dumps(row))
    check_regions(fields)
