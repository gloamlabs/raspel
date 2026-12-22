"""Validate client decisions against independent fixture logs in a completed CI run."""

import argparse
import math
import sys

from byzantine import CASES, steps
from placement import check_regions, placement

# Each bad slot receives the initial two writes without saving them.
# During rotation it must still return the enrollment record. On the
# false-absence attempt it also acknowledges both writes without saving.
EVENTS = [
    "enrollment replay",
    "false acknowledgment",
    "false acknowledgment",
    "enrollment replay",
    "false acknowledgment",
    "false acknowledgment",
    "invalid record",
    "invalid record",
    "false absence",
    "false acknowledgment",
    "false acknowledgment",
    "withheld prepare after storage",
    "withheld accept after storage",
]


PROBE_EVENTS = (
    EVENTS[:3]
    + [
        "enrollment replay",
        "false acknowledgment",
        "false acknowledgment",
        "enrollment replay",
    ]
    + EVENTS[3:]
)


def check(lines, *, bridge_only=False):
    fields, cases, _ = placement(lines)
    expected = [(i, label, decision) for i in range(4) for label, decision in CASES]
    actual = [(row["faulty"], row["case"], row["verdict"]) for row in cases]
    if actual != expected or any(c["expected"] != c["verdict"] for c in cases):
        raise ValueError("Incomplete or inconsistent client decisions")
    if not all(math.isfinite(c["ms"]) and c["ms"] > 0 for c in cases):
        raise ValueError("Invalid measurement")
    if any(c["ms"] < 4900 for c in cases if c["case"].startswith("withheld")):
        raise ValueError("Response deadline not observed")
    confirmations = [
        line.split("confirmed regression at ")[1].strip()
        for line in lines
        if line.startswith("slot-client\tExercise the distributed quorum\t")
        and "confirmed regression at " in line
    ]
    if not bridge_only and confirmations != [
        f"slot {i} with zero writes" for i in range(4)
    ]:
        raise ValueError("Long-lived client checks missing")
    for i in range(4):
        prefix = f"slot-{i}\tExercise the distributed quorum\t"
        entries = [
            line[len(prefix) :].strip().partition(" ")[2]
            for line in lines
            if line.startswith(prefix)
        ]
        injected = [
            entry.removeprefix("injected ")
            for entry in entries
            if entry.startswith("injected ")
        ]
        controls = [entry for entry in entries if entry.startswith(f"witness {i} ")]
        if injected != (EVENTS if bridge_only else PROBE_EVENTS):
            raise ValueError(f"Slot {i} injection log differs: {injected}")
        if controls != [f"witness {i} {step} confirmed" for step in steps(i)] + [
            f"witness {i} stopped"
        ]:
            raise ValueError(f"Slot {i} schedule or final stop unconfirmed")
    return fields, cases


def check_profile(lines, expected_bytes):
    """Require matching ciphertext sizes on every test executable invocation."""
    for role, count in [("client", 4), *[(str(i), 5) for i in range(4)]]:
        sizes = [
            line.split("Lab ciphertext bytes ")[1].strip()
            for line in lines
            if line.startswith(f"slot-{role}\tExercise the distributed quorum\t")
            and "Lab ciphertext bytes " in line
        ]
        if sizes != [str(expected_bytes)] * count:
            raise ValueError(f"Missing or incorrect record size for slot {role}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--bridge-only",
        action="store_true",
        help="verify the initial run before the long-lived client was added",
    )
    parser.add_argument("--profile", choices=("compact", "default"))
    args = parser.parse_args()
    lines = sys.stdin.readlines()
    fields, cases = check(lines, bridge_only=args.bridge_only)
    if args.profile:
        check_profile(lines, 4116 if args.profile == "compact" else 1048596)
    events = EVENTS if args.bridge_only else PROBE_EVENTS
    print(f"{len(cases)} decisions and {len(events) * 4} fixture events verified")
    for name, record in sorted(fields.items()):
        print(name, record.get("Cloud", "unknown"), record.get("Region", "unknown"))
    check_regions(fields)


if __name__ == "__main__":
    main()
