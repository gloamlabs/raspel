"""Short-lived inter-runner test. Publish only public pins and control digests."""

import asyncio
import hashlib
import json
import os
import re
import secrets
import shutil
import ssl
import subprocess
import sys
import tempfile
import time
from contextlib import ExitStack
from pathlib import Path

from network import LOCAL, NAME, Local, identities, request
from websockets.asyncio.client import connect
from websockets.asyncio.server import serve
from websockets.exceptions import ConnectionClosed, WebSocketException

FAST = os.environ.get("RASPEL_LAB") == "fast"
FAULTS = FAST or os.environ.get("RASPEL_LAB") == "byzantine"


def steps(slot):
    if FAST:
        import fast

        return fast.steps(slot)
    if FAULTS:
        import byzantine

        return byzantine.steps(slot)
    return ("stop", "start", "stop", "start")


NODES = range(4)


def digest(key):
    return hashlib.sha256(key.encode()).hexdigest()


def prepare(root, slot, endpoint=None):
    out = root / "public"
    out.mkdir()
    for i in NODES if slot == "client" else [int(slot)]:
        server, client = identities(root, i)
        folder = client if slot == "client" else server
        dest = out / str(i)
        dest.mkdir()
        for name in ("ca.der", "cert.der"):
            shutil.copy(folder / name, dest / name)
        if slot == "client":
            keys = [secrets.token_hex(32) for _ in range(len(steps(i)) + 1)]
            (client / "controls").write_text(json.dumps(keys))
            (dest / "digests").write_text(json.dumps([digest(k) for k in keys]))
        else:
            seed = Local(server)
            (dest / "id").write_text(seed.id.hex())
            (dest / "endpoint").write_text(endpoint)


def trust(folder, peer):
    shutil.copy(peer / "ca.der", folder / "ca.der")
    shutil.copy(peer / "cert.der", folder / "peer.der")


def outer_tls(folder, server):
    # Per-slot test CA and leaf. A byte relay cannot issue control commands.
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER if server else ssl.PROTOCOL_TLS_CLIENT)
    ctx.minimum_version = ssl.TLSVersion.TLSv1_3
    ctx.verify_mode = ssl.CERT_REQUIRED
    ctx.load_verify_locations(cadata=(folder / "ca.der").read_bytes())
    pem = folder / "outer.pem"
    pem.write_text(ssl.DER_cert_to_PEM_cert((folder / "cert.der").read_bytes()))
    with tempfile.TemporaryDirectory(dir=folder) as private:
        key = Path(private) / "key.pem"
        subprocess.run(
            [
                "openssl",
                "pkey",
                "-inform",
                "DER",
                "-in",
                folder / "key.der",
                "-out",
                key,
            ],
            check=True,
            timeout=10,
        )
        ctx.load_cert_chain(pem, key)
    return ctx


def download(root, slot):
    name = f"pins-{slot}-{os.environ['GITHUB_RUN_ATTEMPT']}"
    dest = root / f"received-{slot}"
    deadline = time.monotonic() + 300
    while time.monotonic() < deadline:
        with tempfile.TemporaryDirectory(dir=root) as temp:
            r = subprocess.run(
                [
                    "gh",
                    "run",
                    "download",
                    os.environ["GITHUB_RUN_ID"],
                    "-n",
                    name,
                    "-D",
                    temp,
                ],
                check=False,
                timeout=30,
                capture_output=True,
            )
            if r.returncode == 0:
                shutil.copytree(temp, dest)
                return dest
        time.sleep(6)
    raise TimeoutError("No public fixture " + name)


async def relay(ws, reader, writer):
    # One ordered, full-duplex stream at a time. Both directions must
    # consume an empty end marker before another RPC may use this carrier.
    async def incoming():
        while True:
            data = await ws.recv()
            if not isinstance(data, bytes):
                raise ConnectionError("Unexpected relay frame")
            if not data:
                if not writer.is_closing():
                    try:
                        writer.write_eof()
                    except OSError:
                        # A timed-out Rust caller can already have reset its
                        # TCP socket. Both end markers still fence this RPC.
                        writer.close()
                return
            if not writer.is_closing():
                try:
                    writer.write(data)
                    await writer.drain()
                except OSError:
                    writer.close()

    async def outgoing():
        try:
            while chunk := await reader.read(65536):
                await ws.send(chunk)
        except OSError:
            pass
        await ws.send(b"")

    pair = [asyncio.create_task(f()) for f in (incoming, outgoing)]
    try:
        await asyncio.gather(*pair)
    finally:
        for task in pair:
            task.cancel()
        await asyncio.gather(*pair, return_exceptions=True)
        writer.close()


async def witness(root, i, public, port, ready=None):
    server = root / f"node{i}" / "server"
    trust(server, public)
    pins = json.loads((public / "digests").read_text())
    # The initial database and its ID were created before exchanging pins.
    wid = bytes.fromhex((root / "public" / str(i) / "id").read_text())
    node = Local(server, existing_id=wid)
    done = asyncio.Event()
    index = 0

    async def accept(ws):
        nonlocal index
        try:
            if ws.request.path != "/lab":
                return
            r, w = await asyncio.open_connection(
                "127.0.0.1", int(node.addr.split(":")[1])
            )
            w.close()
            await w.wait_closed()
            await ws.send("ready")
            async for key in ws:
                if key == "rpc":
                    if node.process.poll() is not None:
                        await ws.send("offline")
                        continue
                    r, w = await asyncio.open_connection(
                        "127.0.0.1", int(node.addr.split(":")[1])
                    )
                    await ws.send("connected")
                    await asyncio.wait_for(relay(ws, r, w), 12)
                    continue
                if not isinstance(key, str) or len(key) != 64:
                    return
                value = digest(key)
                if value == pins[-1]:
                    await ws.send("exit")
                    done.set()
                    return
                if index >= len(steps(i)) or value != pins[index]:
                    return
                action = steps(i)[index]
                index += 1
                if FAULTS:
                    import byzantine

                    byzantine.switch(node, action)
                elif action == "stop":
                    node.stop()
                else:
                    node.start()
                print(f"witness {i} {action} confirmed", flush=True)
                await ws.send(action)
        except (OSError, ConnectionClosed, asyncio.TimeoutError):
            pass

    try:
        node.start()
        async with serve(
            accept,
            "127.0.0.1",
            port,
            ssl=outer_tls(server, True),
            compression=None,
            max_size=65536,
            close_timeout=1,
        ):
            if ready:
                ready.set()
            await asyncio.wait_for(done.wait(), 660 if FAULTS else 420)
    finally:
        node.stop()
        print(f"witness {i} stopped", flush=True)


def socket(url, context):
    return connect(
        url,
        ssl=context,
        server_hostname=NAME,
        open_timeout=12,
        close_timeout=1,
        compression=None,
        max_size=65536,
        proxy=None,
    )


class Remote:
    def __init__(self, root, i, public, local):
        self.i = i
        folder = root / str(i)
        trust(folder, public)
        self.context = outer_tls(folder, False)
        self.keys = json.loads((folder / "controls").read_text())
        self.step = 0
        self.url = (public / "endpoint").read_text().strip()
        if not local and not re.fullmatch(
            r"wss://(?:[a-z0-9-]+[.])+pinggy-free[.]link:[0-9]{1,5}", self.url
        ):
            raise ValueError("Invalid endpoint")
        wid = bytes.fromhex((public / "id").read_text())
        if len(wid) != 32:
            raise ValueError("Invalid witness ID")
        (folder / "session.bin").write_bytes(wid + secrets.token_bytes(64))
        self.rpcs = 0
        self.retired = False

        self.ws = None
        self.lock = asyncio.Lock()

    async def forward(self, reader, writer):
        try:
            async with self.lock:
                if self.ws is None or self.retired:
                    return
                try:
                    await self.ws.send("rpc")
                    state = await asyncio.wait_for(self.ws.recv(), 4)
                    if state == "offline":
                        return
                    if state != "connected":
                        raise ConnectionError("Bad relay state")
                    self.rpcs += 1
                    if self.rpcs <= 3:
                        print(
                            f"slot {self.i} opened enrollment RPC {self.rpcs}",
                            flush=True,
                        )
                    await asyncio.wait_for(relay(self.ws, reader, writer), 12)
                except (OSError, WebSocketException, asyncio.TimeoutError) as exc:
                    print(
                        "Discarding incomplete carrier",
                        self.i,
                        type(exc).__name__,
                        flush=True,
                    )
                    await self.ws.close()
        finally:
            writer.close()

    async def drain(self):
        # A fast bridge may exit before its fourth RPC has even received
        # "connected". Let this adapter finish that stream and consume its
        # end markers before changing the fixture or resetting counters.
        async with self.lock:
            if self.ws is None:
                raise RuntimeError("No live carrier")
            pong = await self.ws.ping()
            await asyncio.wait_for(pong, 8)

    async def control(self, action):
        if action != "exit" and action != steps(self.i)[self.step]:
            raise ValueError("Unexpected control")
        key = self.keys[-1 if action == "exit" else self.step]
        async with self.lock:
            if self.ws is None:
                raise RuntimeError("No live carrier")
            await self.ws.send(key)
            if await asyncio.wait_for(self.ws.recv(), 8) != action:
                raise RuntimeError("Unconfirmed control")
            if action == "exit":
                await self.ws.close()
            else:
                self.step += 1


def confirm_teardown(slot):
    run = os.environ["GITHUB_RUN_ID"]
    repo = os.environ["GITHUB_REPOSITORY"]
    deadline = time.monotonic() + 80
    while time.monotonic() < deadline:
        jobs = json.loads(
            subprocess.check_output(
                ["gh", "api", f"repos/{repo}/actions/runs/{run}/jobs"], timeout=15
            )
        )["jobs"]
        for job in jobs:
            if job["name"] == f"slot-{slot}" and job["status"] == "completed":
                if job["conclusion"] != "success" or not any(
                    step["name"] == "Remove relay and test identities"
                    and step["conclusion"] == "success"
                    for step in job["steps"]
                ):
                    raise RuntimeError("Witness teardown failed")
                print(
                    f"Confirmed completed job {job['id']} for slot {slot}", flush=True
                )
                return
        time.sleep(4)
    raise TimeoutError(f"Job {slot} still active")


async def client(root, publics, local=False):
    nodes = [Remote(root, i, p, local) for i, p in enumerate(publics)]
    servers = []
    try:
        for n in nodes:
            servers.append(await asyncio.start_server(n.forward, "127.0.0.1", 0))
        (root / "members").write_text(
            "".join(
                f"127.0.0.1:{s.sockets[0].getsockname()[1]} {NAME}\n" for s in servers
            )
        )

        # Wait for each relay to accept traffic before enrollment. Never retry a write.
        async def ready(n):
            for attempt in range(75):
                try:
                    n.ws = await socket(n.url + "/lab", n.context)
                    if await asyncio.wait_for(n.ws.recv(), 8) == "ready":
                        print(f"Witness {n.i} reachable", flush=True)
                        return
                except (OSError, WebSocketException, asyncio.TimeoutError) as error:
                    if attempt % 5 == 0:
                        print(
                            "Preflight",
                            n.i,
                            type(error).__name__,
                            getattr(
                                getattr(error, "response", None), "status_code", ""
                            ),
                            flush=True,
                        )
                if n.ws is not None:
                    await n.ws.close()
                    n.ws = None
                await asyncio.sleep(2)
            raise RuntimeError(f"Witness {n.i} unreachable")

        await asyncio.gather(*(ready(n) for n in nodes))
        if FAST:
            import fast

            await fast.run(root, nodes)
            return
        if FAULTS:
            import byzantine

            await byzantine.run(root, nodes)
            return
        await asyncio.to_thread(
            subprocess.run,
            [LOCAL / "raspel-bridge", "--enroll"],
            env={**os.environ, "RASPEL_ROSTER": str(root)},
            check=True,
            timeout=30,
        )
        if any(n.rpcs != 3 for n in nodes):
            raise RuntimeError("Incomplete enrollment")
        subject, a, b = [secrets.token_hex(32) for _ in range(3)]

        async def trial(label, q, expected):
            verdict, ms = await asyncio.to_thread(request, root, subject, q)
            print(
                json.dumps(
                    {"case": label, "verdict": verdict, "expected": expected, "ms": ms}
                ),
                flush=True,
            )
            if verdict != expected:
                raise RuntimeError("Unexpected decision")

        await trial("initial", a, "ALLOW")
        await trial("changed", b, "DENY")
        for i, node in enumerate(nodes):
            await node.control("stop")
            await trial(f"{i} down, repeat", a, "ALLOW")
            await trial(f"{i} down, changed", b, "DENY")
            await node.control("start")
        for i in (0, 1):
            await nodes[i].control("stop")
        await trial("0 and 1 down", a, "BLOCK")
        await nodes[0].control("start")
        await trial("0 restored, changed", b, "DENY")
        await nodes[1].control("start")
        await trial("all restored, repeat", a, "ALLOW")
        await trial("all restored, changed", b, "DENY")

        # Keep the original transport and roster. Exercise the failed paths
        # even after the corresponding runner and relay are gone.
        async def retire(i):
            await nodes[i].control("exit")
            nodes[i].retired = True
            if not local:
                await asyncio.to_thread(confirm_teardown, i)

        await retire(2)
        await trial("2 gone, original history", b, "DENY")
        subject = secrets.token_hex(32)
        await trial("2 gone, fresh subject", a, "ALLOW")
        await trial("2 gone, changed", b, "DENY")
        await retire(3)
        await trial("2 and 3 gone, repeat", a, "BLOCK")
        subject = secrets.token_hex(32)
        await trial("2 and 3 gone, fresh subject", a, "BLOCK")
    finally:
        for s in servers:
            s.close()
        results = await asyncio.gather(
            *(n.control("exit") for n in nodes if not n.retired), return_exceptions=True
        )
        if any(results):
            raise RuntimeError("Check witness job cleanup")


async def local_test():
    with ExitStack() as stack:

        def fresh():
            return Path(stack.enter_context(tempfile.TemporaryDirectory())).resolve()

        root = fresh()
        prepare(root, "client")
        tasks = []
        publics = []
        for i in NODES:
            node = fresh()
            port = 18070 + i
            prepare(node, str(i), f"wss://127.0.0.1:{port}")
            publics.append(node / "public" / str(i))
            ready = asyncio.Event()
            tasks.append(
                asyncio.create_task(
                    witness(node, i, root / "public" / str(i), port, ready)
                )
            )
            await asyncio.wait_for(ready.wait(), 5)
        await client(root, publics, True)
        await asyncio.gather(*tasks)


async def main():
    os.umask(0o077)
    if sys.argv[1] == "local":
        return await local_test()
    root = Path(os.environ["RUNNER_TEMP"]) / "raspel-lab"
    slot = os.environ["SLOT"]
    if sys.argv[1] == "prepare":
        root.mkdir()
        prepare(root, slot, os.getenv("ENDPOINT"))
    elif slot == "client":
        pins = await asyncio.gather(
            *(asyncio.to_thread(download, root, i) for i in NODES)
        )
        await client(root, [p / str(i) for i, p in enumerate(pins)])
    else:
        await witness(root, int(slot), download(root, "client") / slot, 18070)


if __name__ == "__main__":
    asyncio.run(main())
