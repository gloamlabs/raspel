"""Analyze matched calls from incomplete fault schedules. Keep check_fast.py strict."""

import json
import statistics
import sys
from pathlib import Path

from check_fast import check_cases
from fast import schedule, steps
from placement import check_regions, normalize, placement


def evidence(lines):
    lines = list(normalize(lines))
    fields, cases, _ = placement(lines)
    check_cases(cases)
    check_regions(fields)
    missing = []
    count = 0
    for slot in range(4):
        prefix = f"slot-{slot}\tExercise the distributed quorum\t"
        body = [
            line[len(prefix) :].strip().partition(" ")[2]
            for line in lines
            if line.startswith(prefix)
        ]
        controls = [
            (j, s) for j, s in enumerate(body) if s.startswith(f"witness {slot} ")
        ]
        expected = [f"witness {slot} {cmd} confirmed" for cmd in steps(slot)] + [
            f"witness {slot} stopped"
        ]
        if [s for _, s in controls] != expected:
            raise ValueError("Control sequence differs")
        sizes = [s for s in body if s.startswith("Lab ciphertext bytes")]
        if sizes != ["Lab ciphertext bytes 1048596"] * 12:
            raise ValueError("Record profile differs")

        def events(rows):
            return [
                s.removeprefix("injected ") for s in rows if s.startswith("injected ")
            ]

        if events(body[: controls[0][0]]) or events(body[controls[-1][0] :]):
            raise ValueError("Out-of-window event")
        pos = 0
        for i, fast, rows in schedule():
            for label, cmd, *_ in rows:
                if slot not in cmd:
                    continue
                start = controls[pos][0]
                pos += 1
                observed = events(body[start + 1 : controls[pos][0]])
                want = {
                    "stale": [
                        "enrollment replay",
                        "false acknowledgment",
                        "false acknowledgment",
                    ]
                    * 2,
                    "corrupt": ["invalid record"],
                    "silence-read": ["withheld read"],
                    "silence-prepare": ["withheld prepare after storage"],
                    "silence-accept": ["withheld accept after storage"],
                }.get(cmd[slot], [])
                if observed == want:
                    count += len(observed)
                elif (
                    fast
                    and slot == i
                    and not observed
                    and label in ("withheld prepare", "withheld accept")
                ):
                    missing.append({"faulty": slot, "case": label})
                else:
                    raise ValueError(f"Unmatched events at {slot}, {label}, {observed}")
    if count + len(missing) != 88:
        raise ValueError("Event count mismatch")
    return {
        "locations": {k: [v["Cloud"], v["Region"]] for k, v in sorted(fields.items())},
        "observed_events": count,
        "expected_events": 88,
        "excluded_pairs": missing,
        "decisions": cases,
    }


def summarize(runs):
    result = []
    for case in dict.fromkeys(row["case"] for row in runs[0]["decisions"]):
        pairs = []
        for run in runs:
            for i in range(4):
                if {"case": case, "faulty": i} in run["excluded_pairs"]:
                    continue
                times = {
                    r["fast"]: r["ms"]
                    for r in run["decisions"]
                    if r["case"] == case and r["faulty"] == i
                }
                pairs.append((i, times[False], times[True]))
        if {i for i, _, _ in pairs} != set(range(4)):
            raise ValueError(f"Missing a matched witness position for {case}")
        b = statistics.median(x for _, x, _ in pairs)
        f = statistics.median(x for _, _, x in pairs)
        result.append(
            {
                "case": case,
                "pairs": len(pairs),
                "baseline_median_ms": round(b, 2),
                "fast_median_ms": round(f, 2),
                "ratio_of_medians": round(b / f, 3),
            }
        )
    return result


if __name__ == "__main__":
    trials = [
        evidence(Path(path).read_text().splitlines(True)) for path in sys.argv[1:]
    ]
    if not trials:
        raise SystemExit("Provide the complete logs of each run as paths")
    for t in trials:
        print(t["locations"], t["observed_events"], t["excluded_pairs"])
    print(json.dumps(summarize(trials), indent=2))
