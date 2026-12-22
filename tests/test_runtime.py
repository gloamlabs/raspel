"""End-to-end checks of the Rust local runtime across separate OS processes."""
from contextlib import contextmanager
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
from tempfile import TemporaryDirectory
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
Z3 = shutil.which(os.environ.get("RASPEL_Z3", "z3"))
EFFECTS = ROOT / "examples/effects"
PROGRAMS = ROOT / "examples/session"
ADULT = PROGRAMS / "adult.ras"
OVER21 = PROGRAMS / "over21.ras"
WALLET = ROOT / "examples/symbolic/eligibility.rpl"


@unittest.skipUnless(os.name == "posix" and Z3 and shutil.which("cargo"),
                     "requires Unix, Cargo and Z3")
class Runtime(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        build = TemporaryDirectory()
        cls.addClassCleanup(build.cleanup)
        subprocess.run(["cargo", "build", "--quiet", "--locked", "--offline",
                        "--target-dir", build.name, "--manifest-path",
                        ROOT / "compiler/Cargo.toml"], check=True)
        cls.cli = [Path(build.name) / "debug/raspelc", "runtime"]

    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.d = self.root / "runtime"
        self.snapshot = self.d / "state.rruntime"
        self.offline = dict(os.environ, RASPEL_Z3=str(self.root / "missing"))

    def call(self, cmd, *args, code=0, data=None, env=None, timeout=30):
        paths = args if cmd == "init" else (self.d, *args)
        result = subprocess.run([*self.cli, cmd, *paths], input=data, text=True,
                                capture_output=True, timeout=timeout, env=env)
        self.assertEqual(result.returncode, code, (args, result))
        if cmd != "read" or code:
            self.assertEqual(result.stdout, "")
        return result.stdout if cmd == "read" else result.stderr

    def init(self, policy=WALLET, inputs="19\n"):
        self.call("init", policy, self.d, data=inputs)

    def test_concurrent_init_has_only_one_publisher(self):
        self.d.mkdir(mode=0o700)
        (self.d / "session.lock").touch(mode=0o600)
        pending = self.d / ".pending-1234"
        pending.write_bytes(b"unfinished")
        args = [*self.cli, "init", WALLET, self.d]
        jobs = []
        for age in ("19", "25"):
            with self.source(age, age + "\n").open() as inputs:
                jobs.append(subprocess.Popen(args, stdin=inputs, stdout=subprocess.PIPE,
                                             stderr=subprocess.PIPE))
        results = [job.communicate(timeout=30) for job in jobs]
        codes = [job.returncode for job in jobs]
        self.assertEqual(sorted(codes), [0, 2], results)
        self.assertFalse(pending.exists())
        self.call("run", "second", OVER21)
        expected = "false\n" if codes[0] == 0 else "true\n"
        self.assertEqual(self.call("read", "second", "app_b"), expected)

    def source(self, name, body):
        path = self.root / name
        path.write_text(body)
        return path

    def test_idempotent_delivery_and_group_budget(self):
        self.init()
        self.call("run", "first", ADULT)
        before = self.snapshot.read_bytes()
        self.assertEqual(self.call("read", "first", "app_a"), "true\n")
        self.call("read", "first", "app_b", code=2)
        self.call("read", "first", "public", code=2)
        self.call("run", "second", OVER21, code=1)
        self.call("read", "second", "app_b", code=2)
        self.assertIn("ALREADY COMMITTED", self.call("run", "first", ADULT, env=self.offline))
        self.call("run", "first", OVER21, code=2)
        self.assertEqual(before, self.snapshot.read_bytes())
        self.call("run", "repeat", PROGRAMS / "repeat.ras")
        self.assertEqual(self.call("read", "repeat", "app_a"), '"yes"\n')

    def test_persistent_specialization_matches_every_snapshot_and_mailbox(self):
        inputs = "input g: Bool; input v: Bool;"
        policy = self.source("rules.rpl", inputs + "observer r budget 2; allow r g; allow r v;")
        seed = self.source("seed.ras", inputs + "reveal g to r;")
        novel = self.source("novel.ras", inputs + 'request v by r when g; reveal "ok" to r when g;')
        derived = self.source("derived.ras", inputs + 'reveal if g { "yes" } else { "no" } to r;')
        for guard in ("true", "false"):
            payload = 'false\n"ok"\n' if guard == "true" else "absent\nabsent\n"
            label = '"yes"\n' if guard == "true" else '"no"\n'
            steps = [
                ("seed", seed, "reused=0 guard=0", guard + "\n", None),
                ("novel", novel, "reused=0 guard=1", payload, None),
                ("repeat", novel, "reused=1 guard=1", payload, self.offline),
                ("derived", derived, "reused=1 guard=0", label, self.offline),
            ]
            ordinary = self.root / f"ordinary-{guard}"
            specialized = self.root / f"specialized-{guard}"
            for directory in (ordinary, specialized):
                self.call("init", policy, directory, data=guard + "\nfalse\n")
            for key, source, plan, expected, env in steps:
                with self.subTest(guard=guard, key=key):
                    self.d = ordinary
                    self.call("run", key, source)
                    self.assertEqual(self.call("read", key, "r"), expected)
                    self.d = specialized
                    state = specialized / "state.rruntime"
                    # Novel values require proof even when the actual guard is false.
                    if key == "novel":
                        before = state.read_bytes()
                        self.call("run", key, source, "--specialize-known", code=2, env=self.offline)
                        self.assertEqual(state.read_bytes(), before)
                    log = self.call("run", key, source, "--specialize-known", env=env)
                    self.assertIn("PERSISTENT | " + plan, log)
                    self.assertEqual(self.call("read", key, "r"), expected)
                    self.assertEqual(state.read_bytes(), (ordinary / "state.rruntime").read_bytes())

    def test_persistent_idle_observer_blocks_guard_but_not_recipient_reuse(self):
        policy = self.source("rules.rpl", "input g: Bool; observer r budget 1; allow r g;"
                             "observer idle budget 0; coalition both r idle budget 1; allow both g;")
        self.init(policy, "false\n")
        self.call("run", "seed", self.source("seed.ras", "input g: Bool; reveal g to r;"))
        derived = self.source("derived.ras", "input g: Bool; request !g by r when g;")
        log = self.call("run", "derived", derived, "--specialize-known", env=self.offline)
        self.assertIn("PERSISTENT | reused=1 guard=0", log)
        self.assertEqual(self.call("read", "derived", "r"), "absent\n")
        before = self.snapshot.read_bytes()
        leak = self.source("leak.ras", "input g: Bool; reveal g to idle;")
        self.call("run", "leak", leak, "--specialize-known", code=1)
        self.assertEqual(self.snapshot.read_bytes(), before)

    def test_persistent_masked_payload_and_later_slots_cannot_authorize_request(self):
        inputs = "input g: Bool; input v: Bool;"
        policy = self.source("rules.rpl", inputs + "observer r budget 2; allow r g; allow r v;")
        self.init(policy, "true\ntrue\n")
        self.call("run", "seed", self.source("seed.ras", inputs + "reveal v to r when g;"))
        self.assertEqual(self.call("read", "seed", "r"), "true\n")
        # The actual mail contains v, but the g=false worlds still hide it.
        before = self.snapshot.read_bytes()
        for tail in ("", "reveal v to r;"):
            src = self.source("bad.ras", inputs + "request true by r when v;" + tail)
            self.call("run", "bad", src, "--specialize-known", code=1)
            self.assertEqual(self.snapshot.read_bytes(), before)
        mixed = self.source("mixed.ras", inputs + "reveal !g to r when g; reveal g to r when !g;")
        log = self.call("run", "mixed", mixed, "--specialize-known", env=self.offline)
        self.assertIn("PERSISTENT | reused=1 guard=0", log)
        self.assertEqual(self.call("read", "mixed", "r"), "false\nabsent\n")

    def test_persistent_reuse_requires_live_grants_and_advances_generation(self):
        coverage, loyalty = self.checkout()
        grant = ("--grant", "coverage")
        flag = "--specialize-known"
        self.call("prepare", "pending", coverage, *grant)
        before = self.snapshot.read_bytes()
        self.call("run", "pending", coverage, flag, *grant, code=2)
        self.call("run", "seed", coverage, flag, *grant, code=2, env=self.offline)
        self.assertEqual(self.snapshot.read_bytes(), before)
        self.call("commit", "pending", *grant, env=self.offline)

        self.call("prepare", "prepared", coverage, *grant)
        before = self.snapshot.read_bytes()
        self.call("run", "again", coverage, flag, code=1, env=self.offline)
        self.call("run", "again", coverage, flag, "--grant", "loyalty", code=1, env=self.offline)
        self.assertEqual(self.snapshot.read_bytes(), before)
        log = self.call("run", "again", coverage, flag, *grant, env=self.offline)
        self.assertIn("PERSISTENT | reused=1 guard=0", log)
        self.assertIn("stale", self.call("commit", "prepared", *grant, code=2, env=self.offline))
        before = self.snapshot.read_bytes()
        self.assertIn("ALREADY COMMITTED", self.call("run", "again", coverage, flag, *grant))
        self.call("run", "loyal", loyalty, flag, "--grant", "loyalty", code=1)
        # The merchant and parent know this exact answer, but the sibling does not.
        swapped = self.source("swapped.ras", coverage.read_text().replace("via coverage", "via loyalty"))
        self.call("run", "swapped", swapped, flag, "--grant", "loyalty", code=1)
        self.assertEqual(self.snapshot.read_bytes(), before)

        self.call("revoke", "checkout")
        before = self.snapshot.read_bytes()
        self.call("run", "revoked", coverage, flag, *grant, code=1, env=self.offline)
        self.assertEqual(self.snapshot.read_bytes(), before)

    def test_persistent_warm_proof_rechecks_concurrent_budget_spend(self):
        inputs = "input g: Bool; input x: Bool; input y: Bool;"
        policy = self.source("rules.rpl", inputs + "observer r budget 2;"
                             "allow r g; allow r x; allow r y;")
        self.init(policy, "true\ntrue\nfalse\n")
        self.call("run", "seed", self.source("seed.ras", inputs + "reveal g to r;"))
        self.call("prepare", "spend", self.source("spend.ras", inputs + "reveal x to r;"))
        novel = self.source("novel.ras", inputs + "request y by r when g;")
        with self.paused_submission("novel", novel, "--specialize-known"):
            self.call("commit", "spend", env=self.offline, timeout=4)
            spent = self.snapshot.read_bytes()
        self.assertEqual(self.snapshot.read_bytes(), spent)
        self.call("read", "novel", "r", code=2)

    def test_persistent_specialization_rejects_wasm_and_external_effects(self):
        self.call("init", "--backend", "wasm", WALLET, self.d, data="19\n")
        self.call("run", "seed", ADULT)
        before = self.snapshot.read_bytes()
        self.call("run", "repeat", ADULT, "--specialize-known", code=2)
        self.assertEqual(self.snapshot.read_bytes(), before)

        self.d = self.root / "effects"
        peer, _ = self.effect_init()
        state = self.d / "state.rruntime"
        before = state.read_bytes()
        self.call("run", "notify", EFFECTS / "alarm.ras", "--specialize-known",
                  "--grant", "alarm", code=2)
        self.assertEqual(state.read_bytes(), before)
        with self.assertRaises(BlockingIOError):
            peer.recv(256)

    def test_prepared_source_pinned_and_generation_checked_without_solver(self):
        self.init()
        source = self.source("action.ras", ADULT.read_text())
        self.call("prepare", "a", source)
        self.call("prepare", "b", OVER21)
        self.call("read", "a", "app_a", code=2)
        source.write_text("input age: Int; reveal age to app_a;")
        self.call("run", "a", source, code=2)
        self.call("commit", "a", env=self.offline)
        self.assertEqual(self.call("read", "a", "app_a", env=self.offline), "true\n")
        self.assertIn("stale", self.call("commit", "b", code=2, env=self.offline))
        self.assertIn("committed=1 prepared=0 stale=1", self.call("status"))
        self.call("run", "retry", OVER21, code=1)

    def test_no_partial_multi_recipient_delivery(self):
        self.init(ROOT / "examples/symbolic/team.rpl", "true\nfalse\n")
        before = self.snapshot.read_bytes()
        self.call("run", "both", ROOT / "examples/symbolic/team.ras", code=1)
        for r in ("facilities", "scheduler"):
            self.call("read", "both", r, code=2)
        self.assertEqual(before, self.snapshot.read_bytes())

    def test_outbox_separation_and_absent_tag(self):
        rules = self.source("p.rpl", "input x: Bool; observer a budget 1; allow a x;"
                            "observer b budget 0;")
        source = self.source("p.ras", 'input x: Bool; reveal "absent" to a;'
                             'reveal false to a when x; reveal "public" to b;')
        self.init(rules, "false\n")
        self.call("run", "op", source)
        self.assertEqual(self.call("read", "op", "a"), '"absent"\nabsent\n')
        self.assertEqual(self.call("read", "op", "b"), '"public"\n')

    def test_adaptive_history_and_snapshot_binding(self):
        examples = ROOT / "examples/adaptive"
        policy = self.source("p.rpl", (examples / "score.rpl").read_text())
        self.init(policy, "60\n")
        policy.unlink()
        self.call("run", "q", examples / "followup.ras", code=1)
        self.call("run", "first", examples / "first.ras")
        self.call("run", "second", examples / "followup.ras")
        self.assertEqual(self.call("read", "first", "coach"), "true\n")
        self.assertEqual(self.call("read", "second", "coach"), "false\n")
        self.call("run", "silence", examples / "silence.ras", code=1)

    def test_fail_closed_on_bad_input_solver_or_storage(self):
        for bad in ("-1\n", "1\n2\n", "text\n", "", "9223372036854775808\n"):
            self.call("init", WALLET, self.d, data=bad, code=2)
            self.assertFalse(self.d.exists())
        self.init()
        self.assertEqual(self.d.stat().st_mode & 0o077, 0)
        self.assertEqual(self.snapshot.stat().st_mode & 0o077, 0)
        before = self.snapshot.read_bytes()
        self.call("init", WALLET, self.d, data="88\n", code=2)
        self.call("run", "a", ADULT, env=self.offline, code=2)
        self.call("run", "bad/id", ADULT, code=2)
        self.assertEqual(before, self.snapshot.read_bytes())
        self.snapshot.chmod(0o644)
        self.call("run", "a", ADULT, code=2)
        self.snapshot.chmod(0o600)
        self.snapshot.write_bytes(before[:-1])
        self.call("status", code=2)
        self.call("run", "a", ADULT, code=2)
        self.assertEqual(self.snapshot.read_bytes(), before[:-1])

    def test_concurrent_spend_and_retry(self):
        self.init()
        jobs = [subprocess.Popen([*self.cli, "run", self.d, key, source],
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                for key, source in (("a", ADULT), ("b", OVER21), ("a", ADULT))]
        results = [p.communicate(timeout=30) for p in jobs]
        codes = [p.returncode for p in jobs]
        self.assertIn(codes, ([0, 1, 0], [1, 0, 1]), (codes, results))
        self.assertTrue(all(not out for out, _ in results))
        self.assertIn("committed=1", self.call("status"))

    @contextmanager
    def paused_submission(self, *args):
        marker, resume = self.root / "started", self.root / "resume"
        pause = self.source("paused-z3", '#!/bin/sh\ntouch "$STARTED"\n'
                            'while [ ! -e "$RESUME" ]; do sleep 0.02; done\n'
                            'exec "$SOLVER" "$@"\n')
        pause.chmod(0o700)
        env = dict(os.environ, RASPEL_Z3=str(pause), SOLVER=str(Z3),
                   STARTED=str(marker), RESUME=str(resume))
        child = subprocess.Popen([*self.cli, "run", self.d, *args],
                                 env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            for _ in range(250):
                if marker.exists():
                    break
                time.sleep(0.02)
            self.assertTrue(marker.exists())
            yield
        finally:
            resume.touch()
            out, err = child.communicate(timeout=30)
        self.assertEqual(child.returncode, 1, err)
        self.assertEqual(out, b"")

    def test_slow_proof_cannot_block_commit_or_publish_stale_result(self):
        self.init()
        self.call("prepare", "first", ADULT)
        with self.paused_submission("second", OVER21):
            self.call("commit", "first", env=self.offline, timeout=4)
            self.assertEqual(self.call("read", "first", "app_a", timeout=4), "true\n")
        self.call("read", "second", "app_b", code=2)
        self.assertIn("committed=1", self.call("status"))

    def checkout(self):
        examples = ROOT / "examples/capabilities"
        self.call("init", "--require-capabilities", examples / "checkout.rpl", self.d,
                  data="100\n20\ntrue\n")
        return examples / "coverage.ras", examples / "loyalty.ras"

    def test_required_grants_and_shared_parent_budget(self):
        coverage, loyalty = self.checkout()
        initial = self.snapshot.read_bytes()
        for args in ([], ["--grant", "loyalty"], ["--grant", "checkout"],
                     ["--grant", "coverage", "--grant", "loyalty"]):
            self.call("run", "buy", coverage, *args, code=1)
        self.call("prepare", "buy", coverage, "--grant", "coverage", "--grant", "coverage", code=2)
        self.call("run", "buy", coverage.with_name("silence.ras"), "--grant", "coverage", code=1)
        self.assertEqual(initial, self.snapshot.read_bytes())
        self.call("prepare", "buy", coverage, "--grant", "coverage")
        self.call("commit", "buy", code=1)
        self.call("commit", "buy", "--grant", "checkout", code=1)
        self.call("commit", "buy", "--grant", "coverage", env=self.offline)
        self.assertEqual(self.call("read", "buy", "merchant"), '"covered"\n')
        self.call("read", "buy", "coverage", code=2)
        before = self.snapshot.read_bytes()
        self.call("run", "loyal", loyalty, "--grant", "loyalty", code=1)
        self.assertEqual(before, self.snapshot.read_bytes())

    def test_revocation_survives_restart_and_blocks_prepared_operations(self):
        coverage, loyalty = self.checkout()
        self.call("prepare", "buy", coverage, "--grant", "coverage")
        self.call("prepare", "loyal", loyalty, "--grant", "loyalty")
        self.call("revoke", "merchant", code=2)
        self.call("revoke", "coverage")
        self.assertIn("prepared=1 stale=0 blocked=1", self.call("status"))
        self.call("commit", "buy", "--grant", "coverage", code=1, env=self.offline)
        self.call("revoke", "checkout")
        self.call("revoke", "checkout")
        self.assertIn("blocked=2 revoked=2", self.call("status"))
        self.call("commit", "loyal", "--grant", "loyalty", code=1, env=self.offline)
        self.call("run", "again", loyalty, "--grant", "loyalty", code=1)

    def test_revoking_a_child_does_not_refund_parent_history(self):
        coverage, loyalty = self.checkout()
        self.call("run", "buy", coverage, "--grant", "coverage")
        self.call("revoke", "coverage")
        self.assertEqual(self.call("read", "buy", "merchant"), '"covered"\n')
        self.call("run", "loyal", loyalty, "--grant", "loyalty", code=1)
        self.assertIn("committed=1", self.call("status"))

    def test_sibling_grants_cannot_be_swapped_or_union_their_permissions(self):
        self.init(self.source("scope.rpl",
            "input x: Bool; input y: Bool; observer a budget 2; allow a x; allow a y;"
            "capability left to a budget 1; allow left x;"
            "capability right to a budget 1; allow right y;"), "true\nfalse\n")
        grants = ["--grant", "left", "--grant", "right"]
        prefix = "input x: Bool; input y: Bool; "
        ok = "reveal x to a via left; reveal y to a via right;"
        swapped = "reveal y to a via left; reveal x to a via right;"
        source = self.source("pair.ras", prefix + ok)
        self.call("run", "pair", source, "--grant", "right", code=1)
        self.call("run", "pair", source, *grants)
        self.assertEqual(self.call("read", "pair", "a"), "true\nfalse\n")
        self.call("run", "swap", self.source("swap.ras", prefix + swapped), *grants, code=1)
        self.call("read", "swap", "a", code=2)

    def test_revocation_during_proof_is_rechecked_under_publication_lock(self):
        coverage, _ = self.checkout()
        with self.paused_submission("race", coverage, "--grant", "coverage"):
            self.call("revoke", "checkout", timeout=4)
        self.assertIn("committed=0", self.call("status"))
        self.call("read", "race", "merchant", code=2)

    def test_legacy_snapshot_upgrade_preserves_history(self):
        self.init()
        self.call("run", "first", ADULT)
        data = self.snapshot.read_bytes()
        self.snapshot.write_bytes(data.replace(b"raspel-runtime-v2", b"raspel-runtime-v1", 1)
                                  .replace(b"19\n0\n1\nfirst\n", b"19\n1\nfirst\n", 1))
        self.call("run", "second", OVER21, code=1)
        self.call("run", "duplicate", PROGRAMS / "repeat.ras")
        self.assertTrue(self.snapshot.read_bytes().startswith(b"raspel-runtime-v2\n"))
        self.assertEqual(self.call("read", "first", "app_a"), "true\n")

    def test_strict_init_refuses_legacy_policy(self):
        self.call("init", "--require-capabilities", WALLET, self.d, data="19\n", code=2)
        self.assertFalse(self.d.exists())

    def test_wasm_capability_history_is_pinned_across_processes(self):
        examples = ROOT / "examples/capabilities"
        self.call("init", "--backend", "wasm", "--require-capabilities",
                  examples / "checkout.rpl", self.d, data="100\n20\ntrue\n")
        coverage = examples / "coverage.ras"
        self.call("prepare", "buy", coverage, code=1)
        self.call("prepare", "buy", coverage, "--grant", "coverage")
        self.call("commit", "buy", "--grant", "coverage", env=self.offline)
        self.assertEqual(self.call("read", "buy", "merchant"), '"covered"\n')
        self.assertIn("backend=wasm", self.call("status"))
        before = self.snapshot.read_bytes()
        self.call("run", "loyal", examples / "loyalty.ras", "--grant", "loyalty", code=1)
        self.assertEqual(self.snapshot.read_bytes(), before)
        self.call("prepare", "repeat", coverage, "--grant", "coverage")
        self.call("revoke", "checkout")
        self.call("commit", "repeat", "--grant", "coverage", code=1, env=self.offline)
        self.call("read", "repeat", "merchant", code=2)
        self.assertIn("committed=1", self.call("status"))

    def test_machine_ranges_match_arbitrary_precision_oracle(self):
        import itertools
        import random
        rng = random.Random(5844)
        lo, hi = -(1 << 63), (1 << 63) - 1
        points = [lo, lo+1, -101, -8, -1, 0, 1, 7, 9, 101, hi-1, hi]
        inputs = "input x: Int; input y: Int;"
        for _ in range(256):
            x, y = rng.choice(points), rng.choice(points)
            xs = range(max(lo, x-1), min(hi, x+1)+1)
            ys = range(max(lo, y-1), min(hi, y+1)+1)
            k = rng.choice([lo, -3, -1, 0, 1, 2, hi])
            d = rng.choice([1, 2, 5, hi])
            # Exhaust all legal tuples using Python integers, including
            # intermediate results that later operations can cancel.
            safe = True
            for a, b in itertools.product(xs, ys):
                delta = a - b
                product = delta * k
                quotient = product // d
                safe &= all(lo <= v <= hi for v in (delta, product, quotient, quotient + b))
            rules = self.source("domain.rpl", inputs +
                f" assume x >= {xs.start} && x <= {xs.stop-1} && y >= {ys.start} && y <= {ys.stop-1};"
                " observer a budget unlimited; allow a x; allow a y;")
            source = self.source("delta.ras", inputs + f" reveal (x-y)*{k}/{d} + y to a;")
            result = subprocess.run([self.cli[0], "prove", rules, source], text=True,
                                    capture_output=True, timeout=30)
            self.assertEqual(result.returncode, 0 if safe else 1, (x, y, k, d, result))
            local = subprocess.run([self.cli[0], "prove", "--no-solver", rules, source],
                                   env=self.offline, text=True, capture_output=True, timeout=30)
            self.assertEqual(local.returncode, 0 if safe else 1, (x, y, k, d, local))
            if not safe:
                self.assertIn("overflow", result.stdout)

    def test_machine_arithmetic_boundaries_on_all_backends(self):
        import ctypes
        limits = (-(1 << 63), (1 << 63) - 1)
        policy = self.source("words.rpl", "input x: Int; observer r budget 64; allow r x;")
        src = self.source("words.ras", """
            input x: Int;
            let half = x / 2;
            reveal half * 2 to r;
            reveal x - half * 2 to r;
            reveal x / 3 to r;
            reveal (x / 3 + 7) / 5 to r;
            reveal min(x, -1) to r;
            reveal max(x, 1) to r;
            reveal -9223372036854775808 / 3 to r;
            reveal x / 9223372036854775807 to r;
        """)
        exe = self.root / "native"
        obj = self.root / "arithmetic.o"
        lib = self.root / "arithmetic.so"
        for cmd, out in [("build", exe), ("object", obj)]:
            subprocess.run([self.cli[0], cmd, policy, src, "-o", out],
                           capture_output=True, check=True)
        subprocess.run(["clang", "-shared", obj, "-o", lib], check=True)
        evaluate = ctypes.CDLL(str(lib)).raspel_eval
        word = ctypes.c_int64
        evaluate.argtypes = [ctypes.POINTER(word), word, ctypes.POINTER(word), word]
        evaluate.restype = ctypes.c_int32
        backends = ["rust", "wasm"] + (["wasm-process"] if sys.platform == "darwin" else [])
        for x in [limits[0], limits[0]+1, -7, -1, 0, 7, limits[1]]:
            # Independent arbitrary-precision floor division oracle.
            want = [x//2*2, x%2, x//3, (x//3+7)//5, min(x, -1), max(x, 1),
                    limits[0]//3, x//limits[1]]
            out = (word * (2*len(want)))()
            self.assertEqual(evaluate(ctypes.byref(word(x)), 1, out, len(out)), 0)
            self.assertEqual(list(out), [w for v in want for w in (1, v)])
            text = subprocess.check_output([exe], input=f"{x}\n", text=True)
            self.assertEqual(text, "".join(f"r\t{v}\n" for v in want))
            for backend in backends:
                self.d = self.root / f"{backend}-{x}"
                self.call("init", "--backend", backend, policy, self.d, data=f"{x}\n")
                self.call("prepare", "calc", src)
                self.call("commit", "calc", env=self.offline)
                self.assertEqual(self.call("read", "calc", "r"), "".join(f"{v}\n" for v in want))

        # A caller outside the signed policy domain gets no partial output,
        # even when the last expression would overflow at that input.
        limited = self.source("limited.rpl", "input x: Int; assume x<9223372036854775807; "
                              "observer r budget 64; allow r x;")
        expr = self.source("limited.ras", "input x: Int; reveal x to r; reveal x+1 to r;")
        for target, name in [("object", "limited.o"), ("build", "limited")]:
            subprocess.run([self.cli[0], target, limited, expr, "-o", self.root / name],
                           check=True, capture_output=True)
        so = self.root / "limited.so"
        subprocess.run(["clang", "-shared", self.root / "limited.o", "-o", so], check=True)
        guarded = ctypes.CDLL(str(so)).raspel_eval
        guarded.argtypes = evaluate.argtypes
        guarded.restype = evaluate.restype
        out = (word * 4)(7, 7, 7, 7)
        self.assertEqual(guarded(ctypes.byref(word(limits[1])), 1, out, 4), 2)
        self.assertEqual(list(out), [7]*4)
        run = subprocess.run([self.root / "limited"], input=f"{limits[1]}\n",
                             capture_output=True, text=True)
        self.assertEqual((run.returncode, run.stdout), (2, ""))

    def test_overflow_denial_is_independent_of_private_inputs_and_replay(self):
        policy = self.source("safe.rpl", "input x: Int; observer r budget 64; allow r x;")
        seed = self.source("seed.ras", "input x: Int; reveal x to r;")
        bad = self.source("bad.ras", "input x: Int; reveal (x + 1) - 1 to r;")
        for target in ["build", "llvm", "object"]:
            artifact = self.root / target
            run = subprocess.run([self.cli[0], target, policy, bad, "-o", artifact],
                                 text=True, capture_output=True)
            self.assertEqual(run.returncode, 1, run)
            self.assertIn("overflow", run.stdout)
            self.assertFalse(artifact.exists())
        for backend in ["rust", "wasm"]:
            denials = []
            for actual in (0, (1 << 63) - 1):
                self.d = self.root / f"{backend}-{actual}"
                self.call("init", "--backend", backend, policy, self.d, data=f"{actual}\n")
                self.call("run", "seed", seed)
                state = self.d / "state.rruntime"
                before = state.read_bytes()
                denials.append(self.call("prepare", "bad", bad, code=1))
                extra = ["--specialize-known"] if backend == "rust" else []
                self.call("run", "another", bad, *extra, code=1)
                self.call("read", "bad", "r", code=2)
                self.assertEqual(state.read_bytes(), before)
            self.assertEqual(denials[0], denials[1])
        bad_policy = self.source("circular.rpl",
            "input x: Int; assume x+1 < 100; observer r budget 0;")
        self.d = self.root / "invalid"
        self.call("init", bad_policy, self.d, data="1\n", code=1)
        self.assertFalse(self.d.exists())

    def test_arithmetic_aggregate_history_stays_private(self):
        example = ROOT / "examples/fees"
        for backend in ["rust", "wasm"]:
            self.d = self.root / backend
            self.call("init", "--backend", backend, example / "fees.rpl", self.d, data="5100\n")
            self.call("run", "first", example / "first.ras")
            self.assertEqual(self.call("read", "first", "shop"), "true\n")
            snapshot = self.d / "state.rruntime"
            before = snapshot.read_bytes()
            self.call("run", "second", example / "second.ras", code=1)
            self.assertEqual(snapshot.read_bytes(), before)

    def test_wasm_branch_constants_are_observable(self):
        # Each branch has a constant payload. Their labels still differ.
        policy = self.source("branches.rpl", "input secret: Bool; observer r budget 0;")
        self.call("init", "--backend", "wasm", policy, self.d, data="false\n")
        src = 'input secret: Bool; reveal if secret { "A" } else { "B" } to r;'
        self.call("run", "leak", self.source("leak.ras", src), code=1)
        self.call("read", "leak", "r", code=2)
        self.call("run", "ok", self.source("ok.ras", src.replace('"B"', '"A"')))
        self.assertEqual(self.call("read", "ok", "r"), '"A"\n')

    def test_wasm_adaptive_slots_match_rust_including_silence(self):
        example = ROOT / "examples/adaptive"
        for score in (0, 25, 50, 75):
            backends = ["wasm", "rust"]
            if sys.platform == "darwin":
                backends.append("wasm-process")
            for backend in backends:
                self.d = self.root / f"{backend}-{score}"
                self.call("init", "--backend", backend, example / "score.rpl",
                          self.d, data=f"{score}\n")
                self.call("run", "bands", example / "score.ras")
                expected = ("false\nabsent\n" + str(score >= 25) + "\n" if score < 50
                            else "true\n" + str(score >= 75) + "\nabsent\n")
                self.assertEqual(self.call("read", "bands", "coach"), expected.lower())

    def test_wasm_large_prepared_program_fits_the_existing_fuel_budget(self):
        policy = self.source("levels.rpl", "input t: Int; input b: Bool; "
                             "observer r budget 64; allow r t; allow r b;")
        # The previous emitter needed 171,717 fuel for translation alone.
        # Include both true and false answers and all 64 output positions.
        source = "input t: Int; input b: Bool; reveal t >= 40 to r; " + "".join(
            "reveal b" + "".join(f" && t >= {15*i+j}" for j in range(15)) + " to r; "
            for i in range(63))
        program = self.source("levels.ras", source)
        inputs = "450\ntrue\n"
        expected = "true\n" + "".join(
            "true\n" if 15*i+14 <= 450 else "false\n" for i in range(63))
        backends = ["wasm", "wasm-process"] if sys.platform == "darwin" else ["wasm"]
        for backend in backends:
            self.d = self.root / backend
            self.call("init", "--backend", backend, policy, self.d, data=inputs)
            self.call("prepare", "levels", program)
            self.call("commit", "levels", env=self.offline)
            self.assertEqual(self.call("read", "levels", "r"), expected)

    def test_wasm_comparison_trees_fit_fuel_at_full_input_and_slot_counts(self):
        # 128 inputs + 64 * (31 comparisons + 30 joins) = 4,032 live registers.
        # Extending each flag separately used to exhaust fuel after prepare.
        prefix = "".join(f"input x{i}: Int; " for i in range(128))
        rules = prefix + "observer r budget 64; " + "".join(f"allow r x{i}; " for i in range(128))
        policy = self.source("trees.rpl", rules)
        rows = []
        for i in range(64):
            terms = []
            for j in range(31):
                left = 2 * i + j % 2
                terms.append(f"x{left} >= x{(left + j + 1) % 128}")
            rows.append((" || " if i % 2 else " && ").join(terms))
        program = self.source("trees.ras", prefix + "".join(f"reveal {row} to r; " for row in rows))
        # Both left inputs in a row agree. The first comparison is a tie,
        # so all disjunctions hold. Low conjunctions also see a higher pair.
        data = "".join(f"{(i // 4) % 2}\n" for i in range(128))
        backends = ["wasm", "wasm-process"] if sys.platform == "darwin" else ["wasm"]
        for backend in backends:
            self.d = self.root / backend
            self.call("init", "--backend", backend, policy, self.d, data=data)
            self.call("prepare", "trees", program)
            self.call("commit", "trees", env=self.offline)
            self.assertEqual(self.call("read", "trees", "r"), "false\ntrue\ntrue\ntrue\n" * 16)

    def test_wasm_mixed_boolean_chains_fit_fuel_at_register_limit(self):
        # 128 inputs + 64 * (31 comparisons + 31 joins) = 4,096 registers.
        # A leading Boolean parameter used to force every join to use i64.
        names = [f"x{i}" for i in range(127)]
        prefix = "input flag: Bool; " + "".join(f"input {x}: Int; " for x in names)
        rules = prefix + "observer r budget 64; allow r flag; " + "".join(
            f"allow r {x}; " for x in names)
        policy = self.source("mixed.rpl", rules)
        rows = []
        for i in range(64):
            terms = ["flag"]
            for j in range(31):
                left = (2 * i + j % 2) % len(names)
                terms.append(f"x{left} >= x{(left + j + 1) % len(names)}")
            rows.append((" || " if i % 2 else " && ").join(terms))
        program = self.source("mixed.ras", prefix + "".join(f"reveal {row} to r; " for row in rows))
        # Odd rows start with true. On even rows, only the higher pair
        # dominates all the inputs it is compared with.
        data = "true\n" + "".join(f"{(i // 4) % 2}\n" for i in range(len(names)))
        backends = ["wasm", "wasm-process"] if sys.platform == "darwin" else ["wasm"]
        for backend in backends:
            self.d = self.root / backend
            self.call("init", "--backend", backend, policy, self.d, data=data)
            self.call("prepare", "mixed", program)
            self.call("commit", "mixed", env=self.offline)
            self.assertEqual(self.call("read", "mixed", "r"), "false\ntrue\ntrue\ntrue\n" * 16)

    def test_wasm_nested_boolean_choices_fit_existing_fuel(self):
        # Shared literals keep the graph below 4,096 live registers, but
        # emitting both arms at every step used to exhaust translation fuel.
        names = [f"x{i}" for i in range(127)]
        prefix = "input flag: Bool; " + "".join(f"input {x}: Int; " for x in names)
        rules = prefix + "observer r budget 64; allow r flag; " + "".join(
            f"allow r {x}; " for x in names)
        policy = self.source("choices.rpl", rules)
        data = "true\n" + "".join(f"{(i // 4) % 2}\n" for i in range(len(names)))
        backends = ["wasm", "wasm-process"] if sys.platform == "darwin" else ["wasm"]
        for op, swap in ((">=", False), ("<", True)):
            # Swapping the branches and complementing each comparison
            # preserves the answers and must also fit the same fuel limit.
            src = prefix + "let yes = true; let no = false; "
            for i in range(64):
                expr = "flag"
                for j in reversed(range(30)):
                    left = (2 * i + j % 2) % len(names)
                    cond = f"x{left} {op} x{(left + j + 1) % len(names)}"
                    a, b = ("yes", expr) if i % 2 else (expr, "no")
                    if swap:
                        a, b = b, a
                    expr = f"if {cond} {{ {a} }} else {{ {b} }}"
                src += f"reveal {expr} to r; "
            program = self.source("choices.ras", src)
            for backend in backends:
                with self.subTest(backend=backend, op=op):
                    self.d = self.root / f"{backend}-{swap}"
                    self.call("init", "--backend", backend, policy, self.d, data=data)
                    self.call("prepare", "choices", program)
                    self.call("commit", "choices", env=self.offline)
                    self.assertEqual(self.call("read", "choices", "r"), "false\ntrue\ntrue\ntrue\n" * 16)

    def test_wasm_repeated_large_integer_tests_share_translation_work(self):
        # 3,777 live registers before sharing. Each row has its own answer,
        # but many of the individual comparisons occur in several rows.
        prefix = "input x: Int; "
        policy = self.source("wide.rpl", prefix + "observer r budget 64; allow r x;")
        rows = [" || ".join(f"x == {2**63 - 1 - i*j}" for j in range(1, 21))
                for i in range(1, 65)]
        program = self.source("wide.ras", prefix + "".join(f"reveal {row} to r;" for row in rows))
        backends = ["wasm", "wasm-process"] if sys.platform == "darwin" else ["wasm"]
        for backend in backends:
            self.d = self.root / backend
            self.call("init", "--backend", backend, policy, self.d, data=f"{2**63 - 2}\n")
            self.call("prepare", "wide", program)
            self.call("commit", "wide", env=self.offline)
            self.assertEqual(self.call("read", "wide", "r"), "true\n" + "false\n" * 63)

    @staticmethod
    def large_integer_rows():
        maximum = 2**63 - 1
        rows = [[maximum - (20*i + 1)*j for j in range(1, 21)] for i in range(60)]
        body = "".join("reveal " + " || ".join(f"x == {n}" for n in row) + " to r;"
                       for row in rows)
        return rows, body

    def test_wasm_large_distinct_literals_and_input_order_fit_existing_fuel(self):
        prefix = "input x: Int; input y: Int; "
        policy = self.source("order.rpl", prefix + "observer r budget 65; allow r x; allow r y;")
        maximum = 2**63 - 1
        # Almost all constants differ. Sharing identical predicates alone
        # leaves a module too large for the pinned engine's translation fuel.
        rows, body = self.large_integer_rows()
        program = self.source("order.ras", prefix + body + """
            reveal x < y to r;
            reveal y == x to r;
            reveal (if y < x { y } else { x }) >= 9223372036854775806 to r;
            reveal y != 9223372036854775807 to r when x <= y;
        """)
        backends = ["wasm", "wasm-process"] if sys.platform == "darwin" else ["wasm"]
        for backend in backends:
            for i, (x, y) in enumerate([(maximum-1, maximum), (0, -1), (-2**63, -2**63)]):
                self.d = self.root / f"{backend}-{i}"
                self.call("init", "--backend", backend, policy, self.d, data=f"{x}\n{y}\n")
                self.call("prepare", "order", program)
                self.call("commit", "order", env=self.offline)
                expected = [x in row for row in rows] + [
                    x < y, x == y, min(x, y) >= maximum-1, y != maximum if x <= y else "absent"]
                self.assertEqual(self.call("read", "order", "r").splitlines(),
                                 [str(v).lower() for v in expected])

    def test_wasm_compact_integer_results_publish_the_original_host_values(self):
        prefix = "input x: Int; input y: Int; "
        policy = self.source("mixed.rpl", prefix + "observer r budget 128; allow r x; allow r y;")
        maximum = 2**63 - 1
        # An integer result used to disable the smaller encoding for all
        # 1,200 comparisons, exhausting fuel only after successful prepare.
        rows, body = self.large_integer_rows()
        program = self.source("mixed.ras", prefix + body + """
            reveal if x <= y { x } else { y } to r;
            reveal 9223372036854775806 to r;
            reveal x to r when x > y;
            reveal y to r;
        """)
        backends = ["wasm", "wasm-process"] if sys.platform == "darwin" else ["wasm"]
        for backend in backends:
            for i, (x, y) in enumerate([(-2**63, maximum), (maximum, maximum-1), (0, 0)]):
                self.d = self.root / f"{backend}-{i}"
                self.call("init", "--backend", backend, policy, self.d, data=f"{x}\n{y}\n")
                self.call("prepare", "mixed", program)
                self.call("commit", "mixed", env=self.offline)
                expected = [str(x in row).lower() for row in rows] + [
                    str(min(x, y)), str(maximum-1), str(x) if x > y else "absent", str(y)]
                self.assertEqual(self.call("read", "mixed", "r").splitlines(), expected)

    def test_wasm_preflight_counts_execution_as_well_as_translation(self):
        names = [f"x{i}" for i in range(125)]
        prefix = "input a: Bool; input b: Bool; input c: Bool; " + "".join(
            f"input {x}: Int; " for x in names)
        rules = prefix + "observer r budget 64; allow r a; allow r b; allow r c; " + "".join(
            f"allow r {x}; " for x in names)
        policy = self.source("fuel.rpl", rules)
        values = [(i // 4) % 2 for i in range(len(names))]
        data = "true\nfalse\ntrue\n" + "".join(f"{x}\n" for x in values)

        def choices(depth, leaves):
            src, expected = prefix, []
            for i in range(64):
                expr, answer = "a", True
                for j in reversed(range(depth)):
                    left = (2 * i + j % 2) % len(names)
                    right = (left + j + 1) % len(names)
                    other = leaves[j % len(leaves)]
                    expr = f"if x{left} >= x{right} {{ {expr} }} else {{ {other} }}"
                    if values[left] < values[right]:
                        answer = other != "b"
                src += f"reveal {expr} to r; "
                expected.append(str(answer).lower())
            return self.source(f"fuel{depth}-{leaves}.ras", src), expected

        # Three distinct leaves prevent the two-word optimization, even
        # when a and c happen to hold the same value. At depth 26 only
        # translation fits. At 28 even translation exceeds the limit.
        too_large = [choices(depth, "abc")[0] for depth in (26, 28)]
        # With two leaves the selector fits even at depth 31.
        accepted = [choices(25, "abc"), choices(31, "ab")]
        backends = ["wasm", "wasm-process"] if sys.platform == "darwin" else ["wasm"]
        for backend in backends:
            self.d = self.root / backend
            self.call("init", "--backend", backend, policy, self.d, data=data)
            snapshot = self.d / "state.rruntime"
            before = snapshot.read_bytes()
            for program in too_large:
                for mode in ("prepare", "run"):
                    msg = self.call(mode, "op", program, env=self.offline, code=2)
                    self.assertIn("Wasm fuel limit exceeded during preflight", msg)
                    self.assertEqual(snapshot.read_bytes(), before)
            self.call("commit", "op", code=2)
            self.call("read", "op", "r", code=2)
            # Each accepted program has its own 64-bit disclosure budget.
            for i, (fits, expected) in enumerate(accepted):
                if i:
                    self.d = self.root / f"{backend}-pair"
                    self.call("init", "--backend", backend, policy, self.d, data=data)
                self.call("prepare", "op", fits)
                self.call("commit", "op", env=self.offline)
                self.assertEqual(self.call("read", "op", "r").splitlines(), expected)

    def test_wasm_resource_failure_cannot_commit_or_downgrade(self):
        policy = self.source("slots.rpl", "observer r budget 0;")
        for bad in (["--backend", "other"], ["--backend", "wasm", "--backend", "rust"]):
            self.call("init", *bad, policy, self.d, code=2, data="")
        self.call("init", "--backend", "wasm", policy, self.d, data="")
        before = self.snapshot.read_bytes()
        program = self.source("limit.ras", "reveal 0 to r;\n" * 65)
        for mode in ("run", "prepare"):
            msg = self.call(mode, "too_many", program, env=self.offline, code=2)
            self.assertIn("Wasm release limit", msg)
            self.assertEqual(before, self.snapshot.read_bytes())
        self.call("commit", "too_many", code=2)
        self.call("read", "too_many", "r", code=2)
        program.write_text("reveal 0 to r;\n" * 64)
        self.call("run", "boundary", program)
        self.assertEqual(self.call("read", "boundary", "r"), "0\n" * 64)

    @unittest.skipUnless(sys.platform == "darwin", "macOS Seatbelt")
    def test_process_grants_history_and_revocation(self):
        examples = ROOT / "examples/capabilities"
        self.call("init", "--backend", "wasm-process", "--require-capabilities",
                  examples / "checkout.rpl", self.d, data="100\n20\ntrue\n")
        coverage = examples / "coverage.ras"
        self.call("prepare", "a", coverage, code=1)
        self.call("prepare", "a", coverage, "--grant", "coverage")
        self.call("commit", "a", "--grant", "coverage", env=self.offline)
        self.assertIn("backend=wasm-process", self.call("status"))
        self.assertEqual(self.call("read", "a", "merchant"), '"covered"\n')
        self.call("run", "b", examples / "loyalty.ras", "--grant", "loyalty", code=1)
        self.call("prepare", "c", coverage, "--grant", "coverage")
        self.call("revoke", "checkout")
        before = self.snapshot.read_bytes()
        self.call("commit", "c", "--grant", "coverage", code=1, env=self.offline)
        self.assertEqual(before, self.snapshot.read_bytes())

    @unittest.skipUnless(sys.platform == "darwin" and Path("/usr/bin/sandbox-exec").exists(),
                         "needs a macOS sandbox for the outer process")
    def test_process_spawn_failure_preserves_approval(self):
        self.call("init", "--backend", "wasm-process", WALLET, self.d, data="19\n")
        self.call("prepare", "first", ADULT)
        before = self.snapshot.read_bytes()
        result = subprocess.run([
            "/usr/bin/sandbox-exec", "-p", "(version 1)(allow default)(deny process-fork (with no-log))",
            *self.cli, "commit", self.d, "first"
        ], capture_output=True, timeout=10, env=self.offline)
        self.assertEqual(result.returncode, 2, result)
        self.assertIn(b"Wasm worker", result.stderr)
        self.assertEqual(result.stdout, b"")
        self.assertEqual(self.snapshot.read_bytes(), before)
        self.call("read", "first", "app_a", code=2)
        self.call("commit", "first", env=self.offline)
        self.assertEqual(self.call("read", "first", "app_a"), "true\n")

    @unittest.skipUnless(sys.platform == "darwin", "macOS Seatbelt")
    def test_process_worker_closes_inherited_socket_before_request(self):
        import select

        peer, inherited = socket.socketpair()
        with peer, inherited, subprocess.Popen(
            [self.cli[0], "__raspel_worker_v1"], env={}, pass_fds=(inherited.fileno(),),
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        ) as child:
            try:
                inherited.close()
                self.assertTrue(select.select([child.stdout], [], [], 5)[0])
                self.assertEqual(os.read(child.stdout.fileno(), 4), b"RDY1")
                # No request has been sent. EOF must be visible while the
                # worker is still alive, before it can see the input frame.
                peer.setblocking(False)
                self.assertEqual(peer.recv(1), b"")
                self.assertIsNone(child.poll())
                out, err = child.communicate(b"RWP1" + bytes(8), timeout=5)
                self.assertEqual((child.returncode, out, err), (0, b"OK01", b""))
            finally:
                if child.poll() is None:
                    child.kill()

    @unittest.skipUnless(sys.platform == "darwin", "macOS Seatbelt")
    def test_process_worker_rejects_full_descriptor_list_before_ready(self):
        from contextlib import ExitStack
        import resource

        # Three standard descriptors plus 253 fill the kernel query buffer.
        # Leave headroom for the test process and its subprocess pipes.
        soft, _ = resource.getrlimit(resource.RLIMIT_NOFILE)
        if soft != resource.RLIM_INFINITY and soft < 320:
            self.skipTest("insufficient descriptor limit for the full-list case")
        with ExitStack() as stack:
            fds = tuple(stack.enter_context(open(os.devnull, "rb")).fileno() for _ in range(253))
            result = subprocess.run([self.cli[0], "__raspel_worker_v1"], env={}, pass_fds=fds,
                                    input=b"RWP1" + bytes(8), capture_output=True, timeout=5)
        self.assertEqual((result.returncode, result.stdout, result.stderr), (2, b"", b""))

    @unittest.skipUnless(sys.platform == "darwin", "macOS Seatbelt")
    def test_process_worker_checks_confinement_and_rejects_bad_frames(self):
        def worker(data, env=None, descriptors=()):
            return subprocess.run([self.cli[0], "__raspel_worker_v1"], input=data, env=env or {},
                                  pass_fds=descriptors, capture_output=True, timeout=5)
        probe = b"RWP1" + bytes(8)
        # Ready is emitted only after inspecting descriptors and testing
        # that file opens and a loopback listener are denied by the sandbox.
        with (self.root / "inherit").open("wb") as f:
            ready = worker(probe, descriptors=(f.fileno(),))
        self.assertEqual((ready.returncode, ready.stdout), (0, b"RDY1OK01"))
        dirty = worker(probe, env={"PRIVATE_EXAMPLE": "must not reach a guest"})
        self.assertEqual((dirty.returncode, dirty.stdout), (2, b""))
        for data in [b"", probe[:-1], probe + b"x", b"BAD1" + bytes(8),
                     b"RWP1" + bytes(6) + b"\x01\x00",
                     b"RWP1" + (4).to_bytes(4, "little") + bytes(4) + b"oops",
                     b"RWP1" + (131073).to_bytes(4, "little") + bytes(4) + bytes(131073)]:
            result = worker(data)
            self.assertEqual((result.returncode, result.stdout, result.stderr), (2, b"RDY1", b""))

    @unittest.skipUnless(sys.platform == "darwin", "macOS Seatbelt")
    def test_process_maximum_reply_and_signed_words(self):
        policy = self.source("wide.rpl", "input x: Int; observer r budget 0; knows r x;")
        self.call("init", "--backend", "wasm-process", policy, self.d, data=f"{-2**63}\n")
        source = self.source("wide.ras", "input x: Int;\n" + "reveal x to r;\n" * 64)
        self.call("run", "wide", source)
        self.assertEqual(self.call("read", "wide", "r"), f"{-2**63}\n" * 64)

    @unittest.skipIf(sys.platform == "darwin", "only for unsupported hosts")
    def test_process_unavailable_fails_closed(self):
        self.call("init", "--backend", "wasm-process", WALLET, self.d, data="19\n", code=2)
        self.assertFalse(self.d.exists())

    def effect_peer(self, filename="alarm.sock"):
        path = str(self.root / filename)
        peer = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
        self.addCleanup(peer.close)
        peer.bind(path)
        peer.setblocking(False)
        return peer, path

    def effect_init(self, backend="rust", data="45\ntrue\n"):
        peer, path = self.effect_peer()
        self.call("init", "--backend", backend, "--socket", "alarm", path,
                  EFFECTS / "temperature.rpl", self.d, data=data)
        return peer, path

    @unittest.skipUnless(sys.platform == "darwin" and Path("/usr/bin/sandbox-exec").exists(),
                         "requires macOS sandbox-exec")
    def test_effect_worker_failure_before_run_and_commit_never_sends_or_charges(self):
        peer, _ = self.effect_init("wasm-process")
        grant = ("--grant", "alarm")
        src = EFFECTS / "alarm.ras"
        for command in ("run", "commit"):
            if command == "commit":
                self.call("prepare", "first", src, *grant)
            before = self.snapshot.read_bytes()
            args = [command, self.d, "first"]
            if command == "run":
                args.append(src)
            result = subprocess.run([
                "/usr/bin/sandbox-exec", "-p", "(version 1)(allow default)(deny process-fork (with no-log))",
                *self.cli, *args, *grant
            ], capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 2, result)
            self.assertIn(b"Wasm worker unavailable, failed or timed out", result.stderr)
            self.assertEqual(result.stdout, b"")
            self.assertEqual(self.snapshot.read_bytes(), before)
            self.assertIn("charged=0 limit=2", self.call("status"))
            with self.assertRaises(BlockingIOError):
                peer.recv(32)
        self.call("commit", "first", *grant, env=self.offline)
        self.call("commit", "first", *grant, env=self.offline)
        self.assertEqual(peer.recv(32), b"\x02")
        with self.assertRaises(BlockingIOError):
            peer.recv(32)
        self.assertIn("charged=1 limit=2", self.call("status"))

    def test_effect_replay_compaction_quota_and_shared_history(self):
        peer, _ = self.effect_init("wasm-process" if sys.platform == "darwin" else "wasm")
        src = EFFECTS / "alarm.ras"
        grant = ("--grant", "alarm")
        self.call("prepare", "first", src, *grant)
        self.call("receipt", "first", code=2)
        self.call("commit", "first", code=1)
        with self.assertRaises(BlockingIOError):
            peer.recv(32)
        self.call("commit", "first", *grant, env=self.offline)
        self.assertEqual(peer.recv(32), b"\x02")
        self.assertEqual(self.call("read", "first", "operator"), "true\n")
        self.assertIn("status=submitted", self.call("receipt", "first"))
        self.call("run", "first", src, *grant, env=self.offline)
        self.call("commit", "first", *grant, env=self.offline)
        self.call("run", "other", EFFECTS / "attendance.ras", "--grant", "attendance", code=1)
        changed = self.source("different.ras", src.read_text() + "# changed source\n")
        self.call("run", "repeat", changed, *grant, env=self.offline, code=2)
        self.call("run", "repeat", src, code=1)
        self.call("run", "repeat", src, *grant, env=self.offline)
        self.assertEqual(peer.recv(32), b"\x02")
        before = self.snapshot.read_bytes()
        for cmd in ("run", "prepare"):
            self.assertIn("limit exhausted", self.call(cmd, "extra", src, *grant, code=1, env=self.offline))
        self.assertIn("charged=2 limit=2", self.call("status"))
        self.assertEqual(before, self.snapshot.read_bytes())
        with self.assertRaises(BlockingIOError):
            peer.recv(32)

    def test_effect_no_contact_on_denial_or_revocation(self):
        peer, _ = self.effect_init()
        grant = ("--grant", "alarm")
        before = self.snapshot.read_bytes()
        self.call("run", "x", EFFECTS / "alarm.ras", code=1)
        self.call("run", "x", EFFECTS / "leak.ras", *grant, code=1)
        self.call("run", "x", EFFECTS / "alarm.ras", "--grant", "sensor", code=1)
        self.call("run", "x", EFFECTS / "alarm.ras", *grant, env=self.offline, code=2)
        for invalid in [
            "emit true to operator;",
            "emit 10 to operator via alarm;",
            "emit true to operator via sensor;",
            "emit true to operator via alarm; reveal false to operator via alarm;",
            "reveal true to operator via alarm;",
            "request true by operator via alarm when true;",
        ]:
            self.call("run", "x", self.source("bad.ras", invalid), *grant, code=2)
        self.assertEqual(before, self.snapshot.read_bytes())
        self.call("prepare", "x", EFFECTS / "alarm.ras", *grant)
        self.call("revoke", "sensor")
        self.call("commit", "x", *grant, code=1)
        self.assertIn("charged=0 limit=2", self.call("status"))
        with self.assertRaises(BlockingIOError):
            peer.recv(32)

    def test_effect_false_and_silence_have_distinct_fixed_frames(self):
        peer, _ = self.effect_init("wasm", "10\ntrue\n")
        self.call("run", "low", EFFECTS / "alarm.ras", "--grant", "alarm")
        self.assertEqual(peer.recv(32), b"\x01")
        source = self.source("quiet.ras", "stop when true; emit true to operator via alarm;")
        self.call("run", "quiet", source, "--grant", "alarm")
        self.assertEqual(peer.recv(32), b"\x00")
        self.assertEqual(self.call("read", "quiet", "operator"), "absent\n")

    def test_effect_routes_are_fixed_by_host(self):
        peer, path = self.effect_peer()
        opts = ("--socket", "alarm", path)
        for flags in [(), opts + opts, ("--socket", "sensor", path),
                      ("--socket", "alarm", "relative"), ("--socket", "alarm", WALLET)]:
            self.call("init", *flags, EFFECTS / "temperature.rpl", self.d, data="45\ntrue\n", code=2)
            self.assertFalse(self.d.exists())
        for extra in ["capability child from alarm budget 1;", "capability bad to operator budget 1 datagram 0;"]:
            bad = self.source("bad.rpl", (EFFECTS / "temperature.rpl").read_text() + extra)
            self.call("init", *opts, bad, self.d, data="45\ntrue\n", code=2)
        self.call("init", *opts, EFFECTS / "temperature.rpl", self.d, data="45\ntrue\n")
        os.rename(path, path + ".old")
        other, _ = self.effect_peer()
        self.call("run", "gone", EFFECTS / "alarm.ras", "--grant", "alarm", code=2)
        self.assertIn("status=failed", self.call("receipt", "gone"))
        os.unlink(path)
        os.rename(path + ".old", path)
        self.call("commit", "gone", "--grant", "alarm", code=2)
        self.assertIn("charged=1 limit=2", self.call("status"))
        self.call("run", "other", EFFECTS / "attendance.ras", "--grant", "attendance", code=1)
        for listener in (peer, other):
            with self.assertRaises(BlockingIOError):
                listener.recv(32)

    def test_effect_concurrent_commit_attempts_send_once(self):
        peer, _ = self.effect_init()
        self.call("prepare", "first", EFFECTS / "alarm.ras", "--grant", "alarm")
        procs = [subprocess.Popen([*self.cli, "commit", self.d, "first", "--grant", "alarm"],
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=self.offline)
                 for _ in range(6)]
        for proc in procs:
            out, err = proc.communicate(timeout=15)
            self.assertEqual((proc.returncode, out), (0, b""), err)
        self.assertEqual(peer.recv(32), b"\x02")
        with self.assertRaises(BlockingIOError):
            peer.recv(32)
        self.assertIn("charged=1 limit=2", self.call("status"))
