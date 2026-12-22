"""Read completed GitHub job logs. Never infer geography from a runner label."""

import argparse
import json
import re
import sys


def normalize(lines):
    # gh sometimes returns the whole job under UNKNOWN STEP. Use only the
    # runner provisioning group and the exact lab command, never another step.
    phase = {}
    for line in lines:
        parts = line.split("\t", 2)
        if len(parts) == 3 and parts[1] == "UNKNOWN STEP":
            job, _, body = parts
            if "##[group]" in body:
                group = body.split("##[group]", 1)[1].strip()
                phase[job] = {
                    "Runner Image Provisioner": "Set up job",
                    'Run "$RUNNER_TEMP/venv/bin/python" -u continuity/lab/regions.py run': "Exercise the distributed quorum",
                }.get(group)
            if phase.get(job):
                line = f"{job}\t{phase[job]}\t{body}"
        yield line


def placement(lines):
    fields = {}
    cases = []
    finished = {}
    for line in lines:
        parts = line.split("\t", 2)
        if len(parts) != 3:
            continue
        job, step, body = parts
        if not re.fullmatch("slot-([0-3]|client)", job):
            continue
        if step == "Set up job":
            m = re.search(
                r" (Region|Cloud|Worker ID|Azure Region): (.+)$", body.strip()
            )
            if m:
                fields.setdefault(job, {})[m[1].removeprefix("Azure ")] = m[2].strip()
        if job == "slot-client" and step == "Exercise the distributed quorum":
            match = re.search(
                r"Confirmed completed job [0-9]+ for slot ([23])$", body.strip()
            )
            if match:
                finished[match[1]] = len(cases)
        if (
            job == "slot-client"
            and step == "Exercise the distributed quorum"
            and '{"case":' in body
        ):
            cases.append(json.loads(body[body.index('{"case":') :]))
    return fields, cases, finished


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--service-only",
        action="store_true",
        help="check the earlier 14-case service test",
    )
    args = parser.parse_args()
    fields, cases, finished = placement(sys.stdin)
    for name, record in sorted(fields.items()):
        print(name, record.get("Cloud", "unknown"), record.get("Region", "unknown"))
    print(len(cases), "observations")
    expected = [("initial", "ALLOW"), ("changed", "DENY")]
    for i in range(4):
        expected.extend(
            [(f"{i} down, repeat", "ALLOW"), (f"{i} down, changed", "DENY")]
        )
    expected.extend(
        [
            ("0 and 1 down", "BLOCK"),
            ("0 restored, changed", "DENY"),
            ("all restored, repeat", "ALLOW"),
            ("all restored, changed", "DENY"),
        ]
    )
    if not args.service_only:
        expected.extend(
            [
                ("2 gone, original history", "DENY"),
                ("2 gone, fresh subject", "ALLOW"),
                ("2 gone, changed", "DENY"),
                ("2 and 3 gone, repeat", "BLOCK"),
                ("2 and 3 gone, fresh subject", "BLOCK"),
            ]
        )
    if [(c["case"], c["verdict"]) for c in cases] != expected or any(
        c["verdict"] != c["expected"] for c in cases
    ):
        raise SystemExit("Incomplete or unexpected results")
    if not args.service_only and finished != {"2": 14, "3": 17}:
        raise SystemExit("Missing or out-of-order job completion confirmations")
    check_regions(fields)


def check_regions(fields):
    workers = [fields.get("slot-" + str(i), {}) for i in range(4)]
    ids = {w.get("Worker ID") for w in workers}
    if None in ids or len(ids) != 4:
        raise SystemExit("Separate worker IDs were not verified")
    regions = {w.get("Region") for w in workers}
    if None in regions or len(regions) != 4:
        raise SystemExit("Four separate region labels were not verified")
    print(
        "Check the four region names against physical locations before claiming geographic diversity."
    )


if __name__ == "__main__":
    main()
