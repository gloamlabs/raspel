"""Matched full-size bridge executions. Alternate which scheduler goes first."""

import asyncio
import json
import os
import secrets
import subprocess

from network import LOCAL, request


def schedule():
    for i in range(4):
        a, c = (i + 1) % 4, (i + 3) % 4
        for fast in (bool(i % 2), not bool(i % 2)):
            yield (
                i,
                fast,
                [
                    ("lying acknowledgment", {c: "stop", i: "stale"}, 0, 0, "ALLOW"),
                    ("one current honest copy", {c: "start", a: "stop"}, 0, 1, "DENY"),
                    ("invalid plus outage", {i: "corrupt"}, 0, 0, "BLOCK"),
                    ("healthy repeat", {a: "start", i: "start"}, 0, 0, "ALLOW"),
                    ("withheld read", {i: "silence-read"}, 0, 0, "ALLOW"),
                    ("withheld prepare", {i: "silence-prepare"}, 0, 0, "ALLOW"),
                    ("withheld accept", {i: "silence-accept"}, 0, 1, "DENY"),
                    (
                        "withheld accept plus outage",
                        {i: "silence-accept", a: "stop"},
                        1,
                        0,
                        "BLOCK",
                    ),
                    ("changed after recovery", {i: "start", a: "start"}, 1, 1, "DENY"),
                    ("repeat after recovery", {}, 1, 0, "ALLOW"),
                ],
            )


def steps(slot):
    return [
        cmd[slot] for _, _, rows in schedule() for _, cmd, *_ in rows if slot in cmd
    ]


async def run(root, nodes):
    for i, fast, rows in schedule():
        for n in nodes:
            session = root / str(n.i) / "session.bin"
            session.write_bytes(session.read_bytes()[:32] + secrets.token_bytes(64))
            n.rpcs = 0
        await asyncio.to_thread(
            subprocess.run,
            [LOCAL / "raspel-bridge", "--enroll"],
            env={**os.environ, "RASPEL_ROSTER": str(root), "RASPEL_FAST_QUORUM": "0"},
            check=True,
            timeout=30,
        )
        if any(n.rpcs != 3 for n in nodes):
            raise RuntimeError(
                f"Incomplete enrollment, stream counts {[n.rpcs for n in nodes]}"
            )
        subjects = [secrets.token_hex(32) for _ in range(2)]
        questions = [secrets.token_hex(32) for _ in range(2)]
        for label, cmd, s, q, expected in rows:
            await asyncio.gather(
                *(nodes[j].control(action) for j, action in cmd.items())
            )
            verdict, ms = await asyncio.to_thread(
                request, root, subjects[s], questions[q], fast=fast
            )
            print(
                json.dumps(
                    {
                        "case": label,
                        "faulty": i,
                        "fast": fast,
                        "verdict": verdict,
                        "expected": expected,
                        "ms": ms,
                    }
                ),
                flush=True,
            )
            if verdict != expected:
                raise RuntimeError("Unexpected decision")
            # Outside the measured interval. No new RPC or retry.
            await asyncio.gather(*(node.drain() for node in nodes))
