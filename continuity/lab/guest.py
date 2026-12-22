"""One Linux kernel, private ramdisk and point-to-point network per guest."""

import os
import re
import select
import shutil
import subprocess
import time
from pathlib import Path


def admin(*cmd):
    subprocess.run(["sudo", "-n", *cmd], check=True, timeout=15)


class Guest:
    def __init__(self, image, i, folder, binary, db, prefix):
        self.image = image
        self.tap = f"{prefix}{i}"
        self.host = f"192.0.2.{4 * i + 1}"
        self.ip = f"192.0.2.{4 * i + 2}"
        self.addr = f"{self.ip}:7443"
        self.vm = None
        self.created = False
        self.ramdisk = folder.parent / "initrd"
        root = folder.parent / "guest"
        root.mkdir()
        for sub in ["dev", "proc", "sys", "state", "tmp"]:
            (root / sub).mkdir()
        shutil.copytree(folder, root / "identity")
        shutil.copy(db, root / "state/store.db")
        shutil.copytree(image / "modules", root / "modules")
        shutil.copy("/bin/busybox", root / "busybox")
        shutil.copy(binary, root / "raspel-witness")
        # Include just this server's dynamic libraries and interpreter.
        for lib in subprocess.check_output(["ldd", binary], text=True).split():
            if lib.startswith("/"):
                dest = root / lib.lstrip("/")
                dest.parent.mkdir(exist_ok=True, parents=True)
                shutil.copy(lib, dest)
        init = root / "init"
        init.write_text(
            Path(__file__).with_name("init").read_text().replace("GUEST_IP", self.ip)
        )
        init.chmod(0o700)
        files = b"".join(
            os.fsencode(p.relative_to(root)) + b"\0" for p in root.rglob("*")
        )
        with self.ramdisk.open("wb") as output:
            subprocess.run(
                ["cpio", "--null", "-o", "-H", "newc", "--owner=0:0"],
                cwd=root,
                input=files,
                stdout=output,
                check=True,
            )

    def wait_for(self, marker):
        deadline = time.monotonic() + 90
        while time.monotonic() < deadline:
            if select.select([self.vm.stdout], [], [], 1)[0]:
                chunk = os.read(self.vm.stdout.fileno(), 4096)
                if not chunk:
                    break
                self.output += chunk
                while b"\n" in self.output:
                    raw, self.output = self.output.split(b"\n", 1)
                    line = raw.decode(errors="replace").strip()
                    if line:
                        print(self.tap, line, flush=True)
                    if line == marker:
                        return
                    if "Kernel panic" in line:
                        raise RuntimeError("Guest boot failed")
        raise RuntimeError(f"{self.tap} did not reach {marker}")

    def start(self):
        if self.vm is None:
            if not self.created:
                admin(
                    "ip",
                    "tuntap",
                    "add",
                    "dev",
                    self.tap,
                    "mode",
                    "tap",
                    "user",
                    str(os.getuid()),
                )
                self.created = True
                admin("ip", "addr", "add", self.host + "/30", "dev", self.tap)
                admin("ip", "link", "set", self.tap, "up")
            self.output = b""
            self.vm = subprocess.Popen(
                [
                    "qemu-system-x86_64",
                    "-nodefaults",
                    "-no-reboot",
                    "-display",
                    "none",
                    "-serial",
                    "stdio",
                    "-monitor",
                    "none",
                    "-m",
                    "384",
                    "-accel",
                    "tcg",
                    "-cpu",
                    "max",
                    "-kernel",
                    self.image / "kernel",
                    "-initrd",
                    self.ramdisk,
                    "-append",
                    "console=ttyS0 quiet panic=1 net.ifnames=0",
                    "-netdev",
                    f"tap,id=wire,ifname={self.tap},script=no,downscript=no",
                    "-device",
                    "virtio-net-pci,netdev=wire",
                    "-device",
                    "virtio-rng-pci",
                ],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                bufsize=0,
            )
        else:
            self.vm.stdin.write(b"start\n")
        self.wait_for(self.addr)

    def stop(self):
        self.vm.stdin.write(b"stop\n")
        self.wait_for("stopped")

    def poweroff(self):
        if self.vm:
            self.vm.terminate()
            try:
                self.vm.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.vm.kill()
                self.vm.wait()
            self.vm = None

    def rollback(self):
        self.poweroff()
        self.start()

    def shape(self, *args):
        admin("tc", "qdisc", "replace", "dev", self.tap, "root", "netem", *args)

    def reset(self):
        admin("tc", "qdisc", "del", "dev", self.tap, "root")

    def drops(self):
        stats = subprocess.check_output(
            ["tc", "-s", "qdisc", "show", "dev", self.tap], text=True
        )
        match = re.search(r"dropped (\d+)", stats)
        if not match:
            raise RuntimeError("Missing packet counters")
        return int(match[1])

    def close(self):
        try:
            self.poweroff()
        finally:
            if self.created:
                admin("ip", "tuntap", "del", "dev", self.tap, "mode", "tap")
                if (Path("/sys/class/net") / self.tap).exists():
                    raise RuntimeError("Tap remains after teardown")
                print(self.tap, "removed")
