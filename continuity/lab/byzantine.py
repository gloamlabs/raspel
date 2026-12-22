"""Single-fault schedules with fresh stores per handle and a new bridge per trial."""

import asyncio
import json
import os
import secrets
import subprocess

from network import LOCAL, request

CASES = [
    ("lying acknowledgment", "ALLOW"),
    ("one current honest copy", "DENY"),
    ("invalid record plus outage", "BLOCK"),
    ("invalid record", "DENY"),
    ("false absence", "DENY"),
    ("withheld prepare", "ALLOW"),
    ("withheld accept plus outage", "BLOCK"),
    ("changed after incomplete response", "DENY"),
    ("repeat after recovery", "ALLOW"),
]


def schedule(i):
    absent, returning = (i + 1) % 4, (i + 3) % 4
    # Each tuple fixes the local controls immediately before one case.
    return [
        {returning: "stop", i: "stale"},
        {returning: "start", absent: "stop"},
        {i: "corrupt"},
        {absent: "start"},
        {i: "hide"},
        {i: "silence-prepare"},
        {i: "silence-accept", absent: "stop"},
        {i: "start", absent: "start"},
        {},
    ]


def steps(slot):
    return [row[slot] for i in range(4) for row in schedule(i) if slot in row]


def switch(node, action):
    node.stop()
    node.addr = "127.0.0.1:0"
    if action == "stop":
        return
    if action == "start":
        node.start()
        return
    node.process = subprocess.Popen(
        [LOCAL / "raspel-fault-lab", action, node.db, node.folder],
        stdout=subprocess.PIPE,
    )
    node.addr = node.process.stdout.readline().decode().strip()
    if not node.addr.startswith("127.0.0.1:"):
        raise RuntimeError("Fixture did not start")


async def run(root, nodes):
    for i in range(4):
        # Rotate the faulty role only across independent histories. Preserve
        # each pinned DB ID. Never reset credentials during an experiment.
        for n in nodes:
            session = root / str(n.i) / "session.bin"
            session.write_bytes(session.read_bytes()[:32] + secrets.token_bytes(64))
            n.rpcs = 0
        await asyncio.to_thread(
            subprocess.run,
            [LOCAL / "raspel-bridge", "--enroll"],
            env={**os.environ, "RASPEL_ROSTER": str(root)},
            check=True,
            timeout=30,
        )
        if any(n.rpcs != 3 for n in nodes):
            raise RuntimeError("Incomplete enrollment")
        first, fresh, a, b = [secrets.token_hex(32) for _ in range(4)]
        calls = [
            (first, a),
            (first, b),
            (first, a),
            (first, b),
            (first, b),
            (first, a),
            (fresh, a),
            (fresh, b),
            (fresh, a),
        ]
        for row, (label, expected), (subject, question) in zip(
            schedule(i), CASES, calls, strict=True
        ):
            await asyncio.gather(
                *(nodes[j].control(action) for j, action in row.items())
            )
            verdict, ms = await asyncio.to_thread(request, root, subject, question)
            print(
                json.dumps(
                    {
                        "case": label,
                        "faulty": i,
                        "verdict": verdict,
                        "expected": expected,
                        "ms": ms,
                    }
                ),
                flush=True,
            )
            if verdict != expected:
                raise RuntimeError(
                    f"Unexpected decision for {label} with faulty slot {i}"
                )

            if label == "lying acknowledgment":
                # The same live set must first acknowledge and then contradict
                # its promises. The next case still uses a fresh client.
                await asyncio.to_thread(
                    subprocess.run,
                    [LOCAL / "raspel-fault-lab", "probe", root, str(i)],
                    check=True,
                    timeout=50,
                )
