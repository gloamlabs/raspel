"""Disposable, synthetic Raspel network experiment. Defaults to loopback."""

import argparse
import asyncio
import json
import os
import secrets
import struct
import subprocess
import tempfile
import time
from contextlib import ExitStack
from pathlib import Path

ROOT = Path(__file__).resolve().parent
LOCAL = ROOT.parent / "target/release"
NAME = "witness.test"


def command(*args, cwd=None, data=None, timeout=45):
    return subprocess.run(
        list(map(str, args)),
        cwd=cwd,
        input=data,
        stdout=subprocess.PIPE,
        check=True,
        timeout=timeout,
    ).stdout


def identities(root, i):
    # Keep CA keys and client files local. Send only the server's own identity.
    base = root / f"node{i}"
    base.mkdir()
    server, client = base / "server", root / str(i)
    server.mkdir()
    client.mkdir()

    def ssl(folder, *args):
        subprocess.run(
            ["openssl", *args],
            cwd=folder,
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            timeout=15,
        )

    curve = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes"]
    ssl(
        base,
        "req",
        "-x509",
        *curve,
        "-keyout",
        "ca.key",
        "-out",
        "ca.pem",
        "-days",
        "2",
        "-subj",
        f"/CN=fixture{i}",
        "-addext",
        "basicConstraints=critical,CA:TRUE",
    )
    for folder, name, role, peer in [
        (server, NAME, "serverAuth", client),
        (client, "client.test", "clientAuth", server),
    ]:
        ssl(
            folder,
            "x509",
            "-in",
            "../ca.pem" if folder == server else f"../node{i}/ca.pem",
            "-outform",
            "der",
            "-out",
            "ca.der",
        )
        ssl(
            base,
            "req",
            "-new",
            *curve,
            "-keyout",
            "leaf.key",
            "-out",
            "leaf.csr",
            "-subj",
            "/CN=" + name,
        )
        (base / "ext").write_text(
            f"subjectAltName=DNS:{name}\nbasicConstraints=CA:FALSE\nextendedKeyUsage={role}\n"
        )
        ssl(
            base,
            "x509",
            "-req",
            "-in",
            "leaf.csr",
            "-CA",
            "ca.pem",
            "-CAkey",
            "ca.key",
            "-CAcreateserial",
            "-days",
            "1",
            "-extfile",
            "ext",
            "-outform",
            "der",
            "-out",
            str(folder / "cert.der"),
        )
        ssl(
            base,
            "pkcs8",
            "-topk8",
            "-nocrypt",
            "-in",
            "leaf.key",
            "-outform",
            "der",
            "-out",
            str(folder / "key.der"),
        )
        (peer / "peer.der").write_bytes((folder / "cert.der").read_bytes())
    return server, client


def terminate(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=4)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


class Local:
    def __init__(self, folder, *, existing_id=None):
        self.folder = folder
        self.binary = LOCAL / "raspel-witness"
        self.db = folder.parent / "store.db"
        self.id = (
            existing_id
            if existing_id is not None
            else bytes.fromhex(command(self.binary, "init", self.db).decode().strip())
        )
        self.blank = self.db.read_bytes()
        self.addr = "127.0.0.1:0"
        self.process = None

    def start(self):
        self.process = subprocess.Popen(
            [self.binary, "serve-tls", self.db, self.addr, self.folder],
            stdout=subprocess.PIPE,
        )
        self.addr = self.process.stdout.readline().decode().strip()
        if not self.addr.startswith("127.0.0.1:"):
            raise RuntimeError("local witness unavailable")

    def stop(self):
        if self.process:
            terminate(self.process)

    def rollback(self):
        self.stop()
        self.db.write_bytes(self.blank)
        self.start()

    close = stop


class Link:
    """Forward opaque bytes only. No TLS termination or data capture."""

    def __init__(self, node):
        self.node = node
        self.delay = 0
        self.block = False
        self.cut = False
        self.connections = 0

    async def start(self):
        self.server = await asyncio.start_server(self.forward, "127.0.0.1", 0)
        return self.server.sockets[0].getsockname()[1]

    async def forward(self, reader, writer):
        self.connections += 1

        async def pipe(src, dst):
            while data := await src.read(65536):
                dst.write(data)
                await dst.drain()

        remote = None
        tasks = []
        try:
            if self.cut:
                return
            if self.block:
                await asyncio.sleep(7)
                return
            if self.delay:
                await asyncio.sleep(self.delay)
            host, port = self.node.addr.split(":")
            src, remote = await asyncio.open_connection(host, int(port))
            tasks = [
                asyncio.create_task(pipe(reader, remote)),
                asyncio.create_task(pipe(src, writer)),
            ]
            await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
        except OSError:
            pass
        finally:
            for task in tasks:
                task.cancel()
            if tasks:
                await asyncio.gather(*tasks, return_exceptions=True)
            writer.close()
            if remote:
                remote.close()


def request(root, subject, question, *, fast=False):
    nonce = secrets.token_hex(32)
    payload = json.dumps(
        {"version": 1, "nonce": nonce, "subjects": [subject], "predicate": question}
    ).encode()
    start = time.monotonic()
    result = subprocess.run(
        [LOCAL / "raspel-bridge"],
        check=False,
        input=struct.pack("=I", len(payload)) + payload,
        env={
            **os.environ,
            "RASPEL_ROSTER": str(root),
            "RASPEL_FAST_QUORUM": "1" if fast else "0",
        },
        capture_output=True,
        timeout=25,
    )
    elapsed = round((time.monotonic() - start) * 1000, 1)
    if result.returncode:
        if (
            result.returncode != 1
            or result.stdout
            or result.stderr.strip() != b"Raspel disclosure unavailable"
        ):
            raise RuntimeError("unexpected native failure")
        return "BLOCK", elapsed
    if (
        len(result.stdout) < 4
        or struct.unpack("=I", result.stdout[:4])[0] != len(result.stdout) - 4
    ):
        raise RuntimeError("invalid response length")
    out = json.loads(result.stdout[4:])
    if (
        out.get("version") != 1
        or out.get("nonce") != nonce
        or type(out.get("allowed")) is not bool
    ):
        raise RuntimeError("unbound response")
    return ("ALLOW" if out["allowed"] else "DENY"), elapsed


async def run(root, nodes, guests):
    links = [Link(n) for n in nodes]
    ports = [await link.start() for link in links]
    (root / "members").write_text(
        "".join(f"127.0.0.1:{port} {NAME}\n" for port in ports)
    )
    env = {**os.environ, "RASPEL_ROSTER": str(root)}
    start = time.monotonic()

    def enroll():
        subprocess.run(
            [LOCAL / "raspel-bridge", "--enroll"], env=env, check=True, timeout=25
        )

    await asyncio.to_thread(enroll)
    if any(link.connections != 3 for link in links):
        raise RuntimeError("all four positions must take part at enrollment")
    a, b, subject = [secrets.token_hex(32) for _ in range(3)]

    def record(case, verdict, elapsed, expected):
        ok = verdict in expected
        row = {
            "case": case,
            "verdict": verdict,
            "ms": elapsed,
            "passed": ok,
            "mode": "qemu" if guests else "loopback",
        }
        print(json.dumps(row), flush=True)
        if not ok:
            raise RuntimeError(f"unexpected decision for {case}")

    async def trial(case, question, *expected):
        if time.monotonic() - start > 900:
            raise TimeoutError("experiment budget")
        verdict, elapsed = await asyncio.to_thread(request, root, subject, question)
        record(case, verdict, elapsed, expected)

    await trial("first", a, "ALLOW")
    await trial("changed", b, "DENY")
    await trial("repeat", a, "ALLOW")
    await asyncio.to_thread(nodes[0].stop)
    await trial("one service stopped", a, "ALLOW")
    await trial("changed with three live", b, "DENY")
    await asyncio.to_thread(nodes[1].stop)
    await trial("two services stopped", a, "BLOCK")
    await asyncio.to_thread(nodes[0].start)
    await trial("rotated quorum", b, "DENY")
    await asyncio.to_thread(nodes[1].start)
    if guests:
        for i in (0, 1):
            nodes[i].shape("loss", "100%")
            await trial(f"blackhole {i + 1} link(s)", a, "ALLOW" if i == 0 else "BLOCK")
            if not nodes[i].drops():
                raise RuntimeError("blackhole did not drop packets")
        for n in nodes[:2]:
            n.reset()
    else:
        links[0].block = True
        await trial("one silent TCP peer", a, "ALLOW")
        links[1].block = True
        await trial("two silent TCP peers", a, "BLOCK")
        links[0].block = links[1].block = False
    # Two trusted clients pin the same identities but reach disjoint pairs.
    right = root / "second-client"
    right.mkdir()
    opposite = [Link(n) for n in nodes]
    right_ports = [await link.start() for link in opposite]
    for i in range(4):
        (right / str(i)).symlink_to(root / str(i), target_is_directory=True)
        links[i].cut = i >= 2
        opposite[i].cut = i < 2
    (right / "members").write_text(
        "".join(f"127.0.0.1:{port} {NAME}\n" for port in right_ports)
    )
    both = await asyncio.gather(
        *(asyncio.to_thread(request, client, subject, a) for client in [root, right])
    )
    for i, (v, t) in enumerate(both):
        record("2-2 partition client " + str(i), v, t, ("BLOCK",))
    for link in links + opposite:
        link.cut = False
    for link in opposite:
        link.server.close()
        await link.server.wait_closed()
    await trial("healed partition", b, "DENY")
    if guests:
        node = nodes[2]
        node.shape("delay", "100ms")
        await trial("100ms outbound delay", b, "DENY")
        node.reset()
        node.shape("loss", "10%")
        for i in range(3):
            await trial("10 percent packet loss " + str(i), b, "DENY")
        dropped = node.drops()
        print("Packets dropped during partial loss:", dropped)
        if not dropped:
            raise RuntimeError("no actual partial packet loss")
        node.reset()
    else:
        links[2].delay = 0.5
        await trial("500ms extra per connection", b, "DENY")
        links[2].delay = 0
    await asyncio.to_thread(nodes[3].rollback)
    await asyncio.to_thread(nodes[2].stop)
    await trial("one stale database plus one offline", b, "DENY")
    await asyncio.to_thread(nodes[2].start)
    await trial("recovered repeat", a, "ALLOW")

    other = secrets.token_hex(32)
    pair = await asyncio.gather(
        *(asyncio.to_thread(request, root, other, q) for q in (a, b))
    )
    for i, (v, t) in enumerate(pair):
        record("race " + str(i), v, t, ("ALLOW", "BLOCK", "DENY"))
    if sum(v == "ALLOW" for v, t in pair) > 1:
        raise RuntimeError("incompatible approvals")
    # Resolve contention by resubmitting each candidate from a new client.
    finals = []
    for i, q in enumerate((a, b)):
        v, t = await asyncio.to_thread(request, root, other, q)
        finals.append(v)
        record("race recovery " + str(i), v, t, ("ALLOW", "DENY"))
    if sorted(finals) != ["ALLOW", "DENY"] or any(
        v == "ALLOW" and finals[i] != "ALLOW" for i, (v, _) in enumerate(pair)
    ):
        raise RuntimeError("race result did not persist")
    for link in links:
        link.server.close()
        await link.server.wait_closed()
    print(
        "Verified history under outages, restart, rollback and contention.", flush=True
    )


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--guests", type=Path, help="Ubuntu kernel directory for four disposable guests"
    )
    args = parser.parse_args()
    os.umask(0o077)
    prefix = "rpl" + secrets.token_hex(4)
    with (
        tempfile.TemporaryDirectory(prefix="raspel-lab-") as work,
        ExitStack() as cleanup,
    ):
        root = Path(work).resolve()
        nodes = []
        for i in range(4):
            server, client = identities(root, i)
            seed = Local(server)
            (client / "session.bin").write_bytes(seed.id + secrets.token_bytes(64))
            if args.guests:
                from guest import Guest

                n = Guest(args.guests, i, server, seed.binary, seed.db, prefix)
            else:
                n = seed
            cleanup.callback(n.close)
            n.start()
            nodes.append(n)
        asyncio.run(run(root, nodes, bool(args.guests)))
    if root.exists():
        raise RuntimeError("guest state leaked")
    print("All witnesses stopped and temporary state removed.")


if __name__ == "__main__":
    main()
