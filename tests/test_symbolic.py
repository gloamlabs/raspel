"""Differential oracle for the Rust-only compiler. No Python in its execution path."""
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
import unittest

from raspel import Model

ROOT = Path(__file__).resolve().parents[1]
TOOLS = shutil.which("cargo") and shutil.which(os.environ.get("RASPEL_Z3", "z3"))


@unittest.skipUnless(TOOLS, "requires Cargo and Z3 (PATH or RASPEL_Z3)")
class Symbolic(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = TemporaryDirectory()
        cls.addClassCleanup(cls.tmp.cleanup)
        cls.root = Path(cls.tmp.name)
        subprocess.run(["cargo", "build", "--offline", "--locked", "--quiet",
                        "--target-dir", str(cls.root), "--manifest-path",
                        str(ROOT / "compiler/Cargo.toml")], check=True)
        cls.compiler = cls.root / "debug/raspelc"

    def invoke(self, policy, source, status=0, output=None, math=False, env=None):
        (self.root / "in.rpl").write_text(policy)
        (self.root / "in.ras").write_text(source)
        args = ["build" if output else "prove"]
        if math:
            args.append("--math-int")
        args += ["in.rpl", "in.ras"]
        if output:
            args += ["-o", output]
        r = subprocess.run([self.compiler, *args], cwd=self.root,
                           capture_output=True, text=True, env=env, timeout=30)
        self.assertEqual(r.returncode, status, (policy, source, r.stdout, r.stderr))
        return r.stdout + r.stderr

    def test_boolean_truth_tables_against_finite_oracle(self):
        # Every Boolean function of two inputs, under four distinct contracts.
        prefix = "input x: Bool; input y: Bool; "
        table = "worlds a b c d\nview x 0 0 1 1\nview y 0 1 0 1\n"
        policies = [
            ("observer r budget 1; allow r x;", "observer r budget 1\nallow x"),
            ("observer r budget 0; knows r y; allow r x;",
             "observer r budget 0\nknows y\nallow x"),
            ("observer r budget 1; allow r x; allow r y; preserve r x;",
             "observer r budget 1\nallow x y\npreserve x"),
            ("observer r budget 0;", "observer r budget 0"),
        ]
        for bits in range(16):
            vals = tuple(bool(bits & (1 << i)) for i in range(4))
            a, b, c, d = [str(x).lower() for x in vals]
            program = (prefix + f"reveal if x {{ if y {{ {d} }} else {{ {c} }} }} "
                       f"else {{ if y {{ {b} }} else {{ {a} }} }} to r;")
            for rules, finite in policies:
                oracle = Model(table + finite)
                _, ok, _ = oracle.observe(oracle.initial, vals, ["r"])
                self.invoke(prefix + rules, program, status=0 if ok else 1)

    def test_int_boundary_and_unbounded_mode(self):
        p = "input x: Int; observer o budget 0;"
        s = "input x: Int; reveal x > 9223372036854775807 to o;"
        self.invoke(p, s)
        self.assertIn("DENY o | authority", self.invoke(p, s, 1, math=True))

    def test_preservation_must_be_rechecked_on_machine_domain(self):
        # The large integer supplies the only matching world for x=true, y=false.
        p = ("input x: Bool; input y: Bool; input n: Int;\n"
             "assume !x || y || n > 9223372036854775807;\n"
             "observer o budget 1; allow o x;\n"
             "preserve o y;")
        s = "input x: Bool; reveal x to o;"
        self.invoke(p, s, math=True)
        path = self.root / "blocked"
        self.assertIn("policy line 4", self.invoke(p, s, 1, output=path))
        self.assertFalse(path.exists())

    def test_nontrivial_scale(self):
        inputs = " ".join(f"input b{i}: Bool;" for i in range(256))
        predicate = " && ".join(f"b{i}" for i in range(256))
        p = inputs + f" observer o budget 1; allow o {predicate};"
        # All 256 flags affect the answer. Prove equivalence via De Morgan.
        negative = " || ".join(f"!b{i}" for i in range(256))
        s = inputs + f" reveal !({negative}) to o;"
        self.assertIn("256 inputs", self.invoke(p, s))

    def test_same_case_must_satisfy_all_assumptions(self):
        src = "input x: Int; reveal x to o;"
        rules = "input x: Int; observer o budget 1; allow o x;"
        self.assertIn("3-copy", self.invoke(rules + " assume x >= 1 && x <= 2;", src))
        self.assertIn("distinct transcripts", self.invoke(rules + " assume x >= 1 && x <= 3;", src, 1))
        self.assertIn("empty input domain", self.invoke(rules + " assume x > x;", src, 2))

    def test_groups_combine_histories_and_baselines(self):
        s = (ROOT / "examples/symbolic/team.ras").read_text()
        p = (ROOT / "examples/symbolic/team.rpl").read_text()
        self.assertIn("DENY shared | preserve", self.invoke(p, s, 1))
        self.invoke(p.replace("preserve shared north == day;", "knows scheduler day; "
                              "knows facilities north;").replace("shared facilities scheduler budget 2",
                                                                  "shared facilities scheduler budget 0"), s)
        self.assertIn("DENY public | budget", self.invoke(
            (ROOT / "examples/symbolic/eligibility.rpl").read_text(),
            (ROOT / "examples/programs/eligibility.ras").read_text(), 1))

    def test_type_and_policy_fail_closed(self):
        for policy, src in [
            ("observer r budget 0;", "input x: Int; reveal x to r;"),
            ("input x: Int; observer r budget 0;", "input x: Bool; reveal x to r;"),
            ("observer r budget 0; allow r secret;", "let secret = true; reveal secret to r;"),
            ("observer r budget 1; max_lift r x 2;", "reveal true to r;"),
            ("observer r budget 0; assume 1;", "reveal true to r;"),
            ("observer r budget 0;", "reveal true to other;"),
            ("observer r budget 0; coalition g r r budget 0;", "reveal true to r;"),
        ]:
            self.invoke(policy, src, 2)
        self.assertIn("INCONCLUSIVE", self.invoke(
            "input x: Int; observer o budget 5; allow o x;", "input x: Int; reveal x to o;", 2))
        self.assertIn("cannot start Z3", self.invoke(
            "observer o budget 0;", "reveal true to o;", 2,
            env=dict(os.environ, RASPEL_Z3=str(self.root / "missing"))))

    def test_native_inputs_and_domain_guard(self):
        path = self.root / "limit"
        self.invoke((ROOT / "examples/symbolic/limit.rpl").read_text(),
                    (ROOT / "examples/symbolic/limit.ras").read_text(), output=path)
        for data, expected in [("100\n20\n", '"covered"'), ("19\n20\n", '"short"'),
                               ("0\n0\n", '"covered"'), ("9223372036854775807\n1\n", '"covered"'),
                               ("-1\n5\n", None), ("2\n", None), ("a\nb\n", None)]:
            r = subprocess.run([path], input=data, capture_output=True, text=True)
            self.assertEqual(r.returncode, 0 if expected else 2)
            self.assertEqual(r.stdout, f"merchant\t{expected}\n" if expected else "")

    def test_text_and_denied_build(self):
        path = self.root / "text"
        policy = 'input x: Text; observer r budget 1; allow r x == "north";'
        self.invoke(policy, "input x: Text; reveal x to r;", 1, output=path)
        self.assertFalse(path.exists())
        self.invoke(policy, 'input x: Text; reveal x != "north" to r;', output=path)
        for value in ("north", "a very long text", "", "界"):
            r = subprocess.check_output([path], input=value+"\n", text=True)
            self.assertEqual(r, "r\t"+str(value != "north").lower()+"\n")

    def session(self, *args, status=0, env=None):
        result = subprocess.run([self.compiler, "session", *args], cwd=self.root,
                                text=True, capture_output=True, timeout=30, env=env)
        self.assertEqual(result.returncode, status, (args, result.stdout, result.stderr))
        return result.stdout + result.stderr

    def new_session(self, policy, math=False):
        folder = self.root / self._testMethodName
        folder.mkdir()
        self.state = folder / "session"
        self.snapshot = self.state / "history.rsession"
        self.rules = folder / "policy.rpl"
        self.rules.write_text(policy)
        flags = ["--math-int"] if math else []
        self.session("init", *flags, self.rules, self.state)

    def propose(self, src, status=0, measure=False, env=None):
        path = self.state.parent / "step.ras"
        path.write_text(src)
        saved = self.snapshot.read_bytes()
        flags = ["--measure"] if measure else []
        result = self.session("step", *flags, self.state, path, status=status, env=env)
        if status:
            self.assertEqual(self.snapshot.read_bytes(), saved)
        return result

    def test_paired_checks_isolate_nonempty_scopes_and_preserve_witnesses(self):
        prefix = "input x: Bool; input y: Bool; "
        rules = prefix + ("observer a budget 1; allow a x; observer idle budget 0; "
                          "observer b budget 1; allow b y; coalition both a b budget 2; "
                          "allow both x; allow both y;")
        # The first violation is impossible. Its constraints must be popped
        # before b's check or they would mask the second violation.
        src = prefix + "reveal x to a; reveal x to b;"
        result = self.invoke(rules, src, 1)
        self.assertIn("PASS a", result)
        self.assertNotIn("PASS idle", result)
        self.assertIn("DENY b | authority", result)
        self.assertIn("case0_x", result)
        self.assertIn("case1_x", result)
        # A later coalition can fail even though both members passed.
        src = prefix + "reveal x to a; reveal y to b;"
        denial = self.invoke(rules.replace("allow both y;", ""), src, 1)
        self.assertIn("DENY both | authority", denial)
        self.assertIn("empty input domain", self.invoke(rules + " assume x && !x;", src, 2))

    def test_paired_history_uses_each_scopes_own_prefix(self):
        prefix = "input x: Bool; input y: Bool; "
        self.new_session(prefix + "observer a budget 1; allow a x; observer idle budget 0; "
                         "observer b budget 1; allow b y; coalition both a b budget 2; "
                         "allow both x; allow both y;")
        self.propose(prefix + "reveal x to a;")
        step = prefix + "reveal !x to a; reveal y to b;"
        result = self.propose(step)
        self.assertIn("UNCHANGED a", result)
        self.assertIn("REFINES b", result)
        self.assertIn("REFINES both", result)
        self.assertIn("accepted=2 retained=2", result)
        self.assertIn("accepted=3 retained=2", self.propose(step))
        self.assertIn("DENY b | authority", self.propose(prefix + "reveal x to b;", 1))

    @unittest.skipUnless(os.name == "posix", "requires a shell wrapper")
    def test_paired_solver_requires_exactly_one_conclusive_answer_per_check(self):
        prefix = "input x: Bool; "
        policy = prefix + "observer a budget 1; allow a x; observer b budget 1; allow b x;"
        src = prefix + "reveal x to a; reveal x to b;"
        self.new_session(policy)
        wrapper = self.state.parent / "answers"
        wrapper.write_text('#!/bin/sh\ncat >/dev/null\nprintf "%s" "$REPLIES"\n')
        wrapper.chmod(0o700)
        artifact = self.state.parent / "unchecked"
        for reply in ["sat\nunsat", "sat\nunsat\nunsat\nsat", "sat\nunknown\nunsat",
                      "unknown\nunsat\nunsat", "sat\nunsat\nbroken"]:
            env = dict(os.environ, RASPEL_Z3=str(wrapper), REPLIES=reply)
            with self.subTest(reply=reply):
                self.invoke(policy, src, 2, output=artifact, env=env)
                self.assertFalse(artifact.exists())
                self.propose(src, 2, env=env)

    @unittest.skipUnless(os.name == "posix", "requires a shell wrapper")
    def test_solver_starts_once_for_domain_and_all_authority_pairs(self):
        counter = self.root / "solver-starts"
        wrapper = self.root / "count-z3"
        wrapper.write_text('#!/bin/sh\necho start >> "$COUNTER"\nexec "$SOLVER" "$@"\n')
        wrapper.chmod(0o700)
        env = dict(os.environ, RASPEL_Z3=str(wrapper), COUNTER=str(counter),
                   SOLVER=shutil.which(os.environ.get("RASPEL_Z3", "z3")))
        base = ROOT / "examples/capabilities"
        proof = self.invoke((base / "checkout.rpl").read_text(),
                            "input balance: Int; input price: Int; "
                            "reveal balance >= price to merchant via coverage;", env=env)
        for scope in ("merchant", "coverage", "checkout"):
            self.assertIn("PASS " + scope, proof)
        self.assertEqual(counter.read_text().splitlines(), ["start"])

    def test_session_repeat_and_lifetime_width(self):
        self.new_session((ROOT / "examples/symbolic/eligibility.rpl").read_text(), math=True)
        files = ROOT / "examples/session"
        self.propose((files / "adult.ras").read_text())
        self.rules.unlink()  # Subsequent processes rely only on the committed snapshot.
        repeat = self.propose((files / "repeat.ras").read_text(), measure=True)
        self.assertIn("UNCHANGED public | widths before=2 step=1 proposed=2", repeat)
        self.assertIn("accepted=2 retained=1", repeat)
        denial = self.propose((files / "over21.ras").read_text(), 1, measure=True)
        self.assertIn("REFINES public | widths before=2 step=2 proposed=3", denial)
        self.assertIn("DENY public | budget", denial)
        status = self.session("status", self.state)
        self.assertIn("mathematical integers", status)
        self.assertIn("accepted=2 retained=1", status)

    def test_session_atomic_group_preservation(self):
        self.new_session((ROOT / "examples/symbolic/team.rpl").read_text())
        a = "input north: Bool; reveal north to facilities;"
        b = "input day: Bool; reveal day to scheduler;"
        self.assertIn("DENY shared | preserve", self.propose(a + b, 1))
        self.assertIn("accepted=0", self.session("status", self.state))
        self.propose(b)
        self.assertIn("DENY shared | preserve", self.propose(a, 1))

    def test_session_correlations_baseline_and_recipient_specific_replay(self):
        self.new_session("input first: Int; input later: Int; assume later >= first;"
                         "observer a budget 0; knows a first >= 1;"
                         "observer b budget 1; allow b first >= 1; allow b later >= 1;"
                         "coalition both a b budget 1; allow both later >= 1;")
        no_change = self.propose("input first: Int; reveal first >= 1 to a;")
        self.assertIn("accepted=1 retained=0", no_change)
        changed = self.propose("input first: Int; reveal first >= 1 to b;")
        self.assertIn("UNCHANGED both", changed)
        self.assertIn("REFINES b", changed)
        self.assertIn("accepted=2 retained=1", changed)
        new = self.propose("input later: Int; reveal later >= 1 to b;", 1, measure=True)
        self.assertIn("REFINES b | widths before=2 step=2 proposed=3", new)

    def test_session_pins_policy_and_rejects_corruption(self):
        self.new_session("input x: Int; observer a budget 0;")
        self.rules.write_text("input x: Int; observer a budget 64; allow a x;")
        self.session("init", self.rules, self.state, status=2)
        self.assertIn("authority", self.propose("input x: Int; reveal x to a;", 1))
        self.propose("input x: Bool; reveal x to a;", 2)
        self.propose("input y: Bool; reveal y to a;", 2)
        self.propose("reveal true to a;", 2, env=dict(os.environ, RASPEL_Z3="/missing-z3"))
        self.snapshot.write_bytes(self.snapshot.read_bytes()[:-1])
        self.assertIn("incomplete", self.propose("reveal true to a;", 2))

    def test_session_inconclusive_does_not_commit(self):
        self.new_session("input x: Int; observer a budget 5; allow a x;")
        result = self.propose("input x: Int; reveal x to a;", 2, measure=True)
        self.assertIn("proposed=17+", result)
        self.assertIn("INCONCLUSIVE", result)

    def test_session_concurrent_proposals(self):
        self.new_session((ROOT / "examples/symbolic/eligibility.rpl").read_text())
        jobs = [subprocess.Popen([self.compiler, "session", "step", self.state,
                                  ROOT / "examples/session" / name],
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
                for name in ["adult.ras", "over21.ras"]]
        results = [job.communicate(timeout=30) for job in jobs]
        self.assertEqual(sorted(job.returncode for job in jobs), [0, 1], results)
        self.assertIn("accepted=1 retained=1", self.session("status", self.state))

    def test_session_matches_finite_oracle_across_restarts(self):
        oracle = Model((ROOT / "examples/schedule.rsp").read_text())
        state = oracle.initial
        self.new_session((ROOT / "examples/symbolic/team.rpl").read_text())
        for view, recipient, name in [
            ("building", "facilities", "north"), ("shift", "scheduler", "day"),
            ("building", "facilities", "north"), ("shift", "scheduler", "day")
        ]:
            state, ok, _ = oracle.evaluate(state, (view, [recipient]))
            self.propose(f"input {name}: Bool; reveal {name} to {recipient};", 0 if ok else 1)
        self.assertIn("accepted=2 retained=1", self.session("status", self.state))

    def test_session_split_without_growth_in_maximum_width(self):
        prefix = "input b: Bool; input x: Bool; "
        self.new_session(prefix + "observer a budget 1; knows a b; allow a x;")
        self.propose(prefix + "reveal b && x to a;")
        split = self.propose(prefix + "reveal !b && x to a;", measure=True)
        self.assertIn("REFINES a | widths before=2 step=2 proposed=2", split)
        self.assertIn("accepted=2 retained=2", split)
        replay = self.propose(prefix + "reveal x to a;", measure=True)
        self.assertIn("UNCHANGED a | widths before=2 step=1 proposed=2", replay)
        self.assertIn("accepted=3 retained=2", replay)

    def test_adaptive_native_score_bands(self):
        src = ROOT / "examples/adaptive"
        path = self.root / "adaptive"
        rules = (src / "score.rpl").read_text()
        program = (src / "score.ras").read_text()
        self.invoke(rules, program, output=path)
        for n in (0, 24, 25, 49, 50, 74, 75, 100):
            output = subprocess.check_output([path], input=f"{n}\n", text=True)
            first = n >= 50
            next_answer = n >= (75 if first else 25)
            self.assertEqual(output, f"coach\t{first}\ncoach\t{next_answer}\n".lower())
        self.assertIn("budget 1", self.invoke(rules.replace("budget 2", "budget 1"), program, 1))
        self.assertIn("presence versus silence", self.invoke(
            rules, (src / "silence.ras").read_text(), 1))

    def test_request_uses_prefix_and_individual_knowledge(self):
        p = ("input flag: Bool; observer a budget 1; allow a flag; "
             "observer b budget 1; knows b flag; coalition both a b budget 0;")
        start = "input flag: Bool; "
        question = "request true by a when flag;"
        for code in (question, "reveal flag to b; " + question, question + " reveal flag to a;"):
            self.assertIn("DENY a | strategy", self.invoke(p, start + code, 1))
        self.invoke(p, start + "reveal !flag to a; " + question)
        self.invoke(p, start + "request true by b when flag;")
        self.invoke(p, start + "reveal true to a when flag;")
        self.invoke(p, start + "stop when true; " + question)

    def test_session_adaptive_prefix_survives_restart_and_compaction(self):
        demo = ROOT / "examples/adaptive"
        self.new_session((demo / "score.rpl").read_text())
        first = (demo / "first.ras").read_text()
        followup = (demo / "followup.ras").read_text()
        self.assertIn("strategy", self.propose(followup, 1))
        self.propose(first)
        self.assertIn("before=2 step=2 proposed=3", self.propose(followup, measure=True))
        self.assertIn("accepted=3 retained=2", self.propose(followup))
        hidden = "input score: Int; request true by coach when score >= 25;"
        self.assertIn("strategy", self.propose(hidden, 1))
        program = (demo / "score.ras").read_text()
        self.assertIn("before=3 step=2 proposed=4", self.propose(program, measure=True))
        self.assertIn("accepted=5 retained=3", self.propose(hidden))
        self.assertIn("accepted=5 retained=3", self.session("status", self.state))

    def test_silence_and_typed_defaults_are_distinct(self):
        prefix = "input x: Bool; "
        rules = prefix + "observer r budget 1;"
        for constant in ("false", "0", '""'):
            self.assertIn("presence versus silence", self.invoke(
                rules, prefix + f"reveal {constant} to r when x;", 1))
        self.invoke(rules, prefix + "reveal x to r when false;")
        self.invoke(rules, prefix + "stop when x; stop when !x; reveal x to r;")
        # Same value delivered in a different slot is visible in the slot model.
        self.invoke(rules, prefix + "reveal 0 to r when x; reveal 0 to r when !x;", 1)
        # Changes on only the absent branch must have no effect.
        p = "input x: Bool; input data: Text; observer r budget 1; allow r x;"
        s = ('input x: Bool; input data: Text; '
             'reveal if x { "ok" } else { data } to r when x;')
        out = self.root / "masked"
        self.invoke(p, s, output=out)
        for flag, expected in (("true", 'r\t"ok"\n'), ("false", "")):
            self.assertEqual(subprocess.check_output(
                [out], input=flag + "\nprivate\n", text=True), expected)

    def test_session_silence_combines_across_observers(self):
        self.new_session((ROOT / "examples/symbolic/team.rpl").read_text())
        self.propose('input north: Bool; reveal "ok" to facilities when north;')
        self.assertIn("DENY shared | preserve", self.propose(
            'input day: Bool; stop when day; reveal "ok" to scheduler;', 1))

    def test_guard_typing_and_request_syntax(self):
        for s in ("reveal 0 to r when 1;", "request false by r;",
                  "stop when 1; reveal true to r;", "request 0 by r when unknown;",
                  "request 0 to r when true;", "reveal true to r when ;"):
            self.invoke("observer r budget 1;", s, 2)

    def test_adaptive_differential_all_boolean_guards(self):
        # The oracle builds visible events independently of the compiler's mask.
        oracle = Model("worlds a b c d\nview x 0 0 1 1\nview y 0 1 0 1\n"
                       "observer r budget 1\nallow x y\n")
        prefix = "input x: Bool; input y: Bool; "
        policy = prefix + "observer r budget 1; allow r x; allow r y;"
        for bits in range(16):
            visible = [bool(bits & (1 << i)) for i in range(4)]
            values = tuple((True, i % 2) if g else (False, None)
                           for i, g in enumerate(visible))
            _, ok, _ = oracle.observe(oracle.initial, values, ["r"])
            a, b, c, d = map(lambda v: str(v).lower(), visible)
            guard = f"if x {{ if y {{ {d} }} else {{ {c} }} }} else {{ if y {{ {b} }} else {{ {a} }} }}"
            self.invoke(policy, prefix + f"reveal y to r when {guard};", 0 if ok else 1)

    def test_valid_request_decisions_add_no_width_even_for_coalitions(self):
        # Static bound 6 avoids a 65-copy query. The wide permission alone
        # supplies no useful bound on mathematical integers.
        policy = ("input n: Int; observer a budget 6; allow a n; observer b budget 0; "
                  "coalition ab a b budget 6; allow ab n;")
        source = "input n: Int; reveal n >= 1 to a; " + " ".join(
            f"request n >= {i+1} by a when n >= {i};" for i in range(1, 6))
        result = self.invoke(policy, source, math=True)
        self.assertEqual(result.count("static bound <= 6 bits"), 2)
        self.assertIn("DENY a | strategy", self.invoke(
            policy, source.replace("when n >= 1;", "when n >= 8;"), 1, math=True))
        # A sender's guard is a separate decision that can distinguish
        # absence, a true payload and a false payload.
        self.assertIn("budget 1", self.invoke(
            "input a: Bool; input b: Bool; observer r budget 1; allow r a; allow r b;",
            "input a: Bool; input b: Bool; reveal b to r when a;", 1))

    def test_capabilities_preserve_authority_and_aggregate_budgets(self):
        prefix = "input x: Bool; input y: Bool; "
        policy = prefix + ("observer r budget 2; allow r x; allow r y;"
                           "capability root to r budget 1; allow root x; allow root y;"
                           "capability left from root budget 1; allow left x;"
                           "capability right from root budget 1; allow right y;")
        left, right = "reveal x to r via left;", "reveal y to r via right;"
        self.invoke(policy, prefix + left)
        self.invoke(policy, prefix + right)
        self.assertIn("DENY root | budget", self.invoke(policy, prefix + left + right, 1))
        self.assertIn("DENY left | authority", self.invoke(policy, prefix + "reveal y to r via left;", 1))
        wide = policy.replace("allow root y;", "").replace("budget 1;", "budget 2;")
        self.assertIn("DENY root | authority", self.invoke(wide, prefix + right, 1))
        self.assertIn("DENY r | budget", self.invoke(
            policy.replace("r budget 2", "r budget 1").replace("to r budget 1", "to r budget 2"),
            prefix + left + right, 1))
        self.assertIn("DENY left | preserve", self.invoke(
            policy + "preserve left x;", prefix + left, 1))

    def test_capability_history_survives_observer_redundancy(self):
        prefix = "input x: Bool; input y: Bool; "
        self.new_session(prefix + "observer r budget 0; knows r x; knows r y; "
                         "capability q to r budget 1; allow q x; allow q y;")
        self.assertIn("retained=1", self.propose(prefix + "reveal x to r via q;"))
        self.assertIn("DENY q | budget", self.propose(prefix + "reveal y to r via q;", 1))

    def test_request_decisions_are_checked_inside_each_capability(self):
        prefix = "input x: Bool; "
        policy = prefix + ("observer r budget 1; allow r x; capability first to r budget 1; "
                           "allow first x; capability next to r budget 1;")
        question = "request true by r via next when x;"
        self.assertIn("strategy", self.invoke(policy, prefix + question, 1))
        src = prefix + "reveal x to r via first;" + question
        self.assertIn("DENY next | authority", self.invoke(policy, src, 1))
        self.invoke(policy + "allow next x;", src)

    def test_capability_routes_have_no_unchecked_backend(self):
        rules = "observer a budget 0; capability c to a budget 0;"
        src = "reveal false to a via c;"
        path = self.root / "forbidden-build"
        self.invoke(rules, src, 2, output=path)
        self.assertFalse(path.exists())
        raw = subprocess.run([self.compiler, self.root / "in.ras"], capture_output=True)
        self.assertEqual(raw.returncode, 2)
        self.assertEqual(raw.stdout, b"")

    def test_grants_cannot_bypass_coalition_preservation(self):
        examples = ROOT / "examples/symbolic"
        rules = ((examples / "team.rpl").read_text() +
                 "capability a to facilities budget 1; allow a north;"
                 "capability b to scheduler budget 1; allow b day;")
        src = ((examples / "team.ras").read_text()
               .replace("to facilities;", "to facilities via a;")
               .replace("to scheduler;", "to scheduler via b;"))
        self.assertIn("DENY shared | preserve", self.invoke(rules, src, 1))

    def test_coverage_does_not_preserve_every_possible_balance(self):
        policy = ("input balance: Int; assume balance >= 0; observer merchant budget 1; "
                  "allow merchant balance >= 20; capability pay to merchant budget 1; "
                  "allow pay balance >= 20; preserve pay balance;")
        source = "input balance: Int; reveal balance >= 20 to merchant via pay;"
        self.assertIn("DENY pay | preserve", self.invoke(policy, source, 1))

    def native_artifact(self, policy, source, name, mode="object", rewrite=True, status=0):
        path = self.root / name
        rules = self.root / "native.rpl"
        code = self.root / "native.ras"
        rules.write_text(policy)
        code.write_text(source)
        flags = [] if rewrite else ["--no-rewrite"]
        result = subprocess.run([self.compiler, mode, *flags, rules, code, "-o", path],
                                capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, status, (result.stdout, result.stderr))
        if status:
            self.assertFalse(path.exists())
        return path, result.stdout

    def kernel(self, policy, source, name, rewrite=True):
        import ctypes as c
        import sys
        path, log = self.native_artifact(policy, source, name + ".o", rewrite=rewrite)
        lib = self.root / (name + ".so")
        flag = "-dynamiclib" if sys.platform == "darwin" else "-shared"
        subprocess.run(["clang", flag, path, "-o", lib], check=True, timeout=30)
        fn = c.CDLL(str(lib)).raspel_eval
        ptr = c.POINTER(c.c_int64)
        fn.argtypes = [ptr, c.c_uint64, ptr, c.c_uint64]
        fn.restype = c.c_int32

        def execute(inputs, slots, code=0, arity=None, capacity=None, no_out=False, alias=False):
            n = len(inputs) if inputs is not None else 0
            fields = None if inputs is None else (c.c_int64 * n)(*inputs)
            words = slots * 2
            values = (c.c_int64 * words)(*([-77] * words))
            if alias:
                self.assertLessEqual(n, words)
                values[:n] = inputs
                fields = values
            before = list(values)
            rc = fn(fields, n if arity is None else arity, None if no_out else values,
                    words if capacity is None else capacity)
            self.assertEqual(rc, code)
            if code:
                self.assertEqual(list(values), before)
            return list(values)
        return execute, log

    def test_native_policy_predicate_substitution_and_slicing(self):
        example = ROOT / "examples/native"
        policy = (example / "clearance.rpl").read_text()
        src = (example / "clearance.ras").read_text()
        ir, summary = self.native_artifact(policy, src, "auction.ll", mode="llvm")
        raw, _ = self.native_artifact(policy, src, "raw.ll", mode="llvm", rewrite=False)
        self.assertIn("rewrites=1", summary)
        self.assertIn("live_before=16 live_after=8", summary)
        self.assertIn("%r2 = load", raw.read_text())
        self.assertNotIn("%r2 = load", ir.read_text())
        self.assertIn("icmp sge", ir.read_text())
        saved = ir.read_bytes()
        failed = subprocess.run([self.compiler, "llvm", self.root / "native.rpl",
                                 self.root / "native.ras", "-o", ir], capture_output=True)
        self.assertEqual(failed.returncode, 2)
        self.assertEqual(ir.read_bytes(), saved)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_shared_decision_rewrites_every_use_together(self):
        example = ROOT / "examples/native"
        policy = (example / "clearance.rpl").read_text()
        src = (example / "clearance.ras").read_text()
        repeated = src + "reveal clears to auction; " * 63
        ir, summary = self.native_artifact(policy, repeated, "shared.ll", mode="llvm")
        self.assertIn("live_before=16 live_after=8 queries=3 rewrites=64", summary)
        self.assertNotIn("%r2 = load", ir.read_text())
        for opt in (True, False):
            f, _ = self.kernel(policy, repeated, "shared" + str(opt), opt)
            for bid, reserve in [(0, 1), (4, 4), (10, 1)]:
                for pivot in [-(1 << 63), 5, (1 << 63) - 1]:
                    self.assertEqual(f([bid, reserve, pivot], 64), [1, bid >= reserve] * 64)
            f([-1, 1, 0], 64, code=2)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_shared_presence_preserves_distinct_payloads(self):
        prefix = "input x: Bool; input y: Bool; "
        rules = prefix + "observer r budget 2; allow r x; allow r y;"
        # The original masked payloads still depend on g. A proposed tag
        # substitution may be rolled back without reverting other fields.
        src = prefix + ("let g = !!x; reveal y to r when g; reveal !y to r when g; "
                        "reveal g to r; reveal g to r;")
        for opt in (True, False):
            f, _ = self.kernel(rules, src, "presence" + str(opt), opt)
            for x in (0, 1):
                for y in (0, 1):
                    self.assertEqual(f([x, y], 4), [x, x*y, x, x*(1-y), 1, x, 1, x])

    def test_native_policy_checks_precede_any_artifact(self):
        for mode in ("llvm", "object", "build"):
            self.native_artifact("input x: Bool; observer r budget 0;",
                                 "input x: Bool; reveal x to r;", mode + "_deny", mode, status=1)
            self.native_artifact("observer r budget 0; capability c to r budget 0 datagram 1;",
                                 "emit true to r via c;", mode + "_cap", mode, status=2)
        for mode in ("llvm", "object"):
            self.native_artifact("observer r budget 0;", 'reveal "A" to r;',
                                 mode + "_text", mode, status=2)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_presence_masking_and_polarity(self):
        # A value only equal while its slot is enabled must be masked again.
        # x and !x induce the same partition but opposite observable values.
        inputs = "input x: Bool; input y: Bool; input unused: Bool; "
        policy = inputs + "observer r budget 2; allow r x; allow r y;"
        source = inputs + ("reveal !x to r; reveal y to r when x; "
                           "stop when y; reveal x to r;")
        for opt in (True, False):
            f, log = self.kernel(policy, source, "mask" + str(opt), opt)
            if opt:
                self.assertNotIn("rewrites=0", log)
            for x in (0, 1):
                for y in (0, 1):
                    self.assertEqual(f([x, y, 0], 3), [1, 1-x, x, x*y, 1-y, x*(1-y)])
            for invalid in (-1, 2, 1 << 62):
                f([1, 0, invalid], 3, code=2)
            f([0, 0, 0], 3, code=2, arity=2)
            f([0, 0, 0], 3, code=2, capacity=5)
            f(None, 3, code=2, arity=3)
            f([1, 0, 0], 3, code=2, no_out=True)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_domain_rewrite_preserves_rejection_and_signed_values(self):
        prefix = "input a: Int; input b: Int; "
        # The first answer is constant only on the assumed domain.
        policy = prefix + ("assume a <= b; observer r budget 0; knows r a; knows r b;")
        src = prefix + ("reveal !(b < a) to r; reveal a to r; reveal b to r when b != a; "
                        "reveal a == b to r; reveal b > a && a <= b to r;")
        f, summary = self.kernel(policy, src, "signed")
        self.assertNotIn("rewrites=0", summary)
        for a in (-2**63, -1, 0, 1, 2**63-1):
            for b in (-2**63, -1, 0, 1, 2**63-1):
                if a > b:
                    f([a, b], 5, code=2)
                else:
                    self.assertEqual(f([a, b], 5), [1, 1, 1, a, b != a, b if b != a else 0,
                                                     1, a == b, 1, b > a])
        empty, _ = self.kernel("observer r budget 0;", "reveal false to r;", "empty")
        self.assertEqual(empty(None, 1), [1, 0])

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_all_boolean_functions_with_adaptive_slots(self):
        prefix = "input x: Bool; input y: Bool; "
        policy = prefix + "observer o budget 2; allow o x; allow o y;"
        src = prefix + "reveal x to o; request y by o when x;"
        for mask in range(16):
            a, b, c, d = [str(bool(mask & (1 << bit))).lower() for bit in range(4)]
            src += (f"reveal if x {{ if y {{ {d} }} else {{ {c} }} }} "
                    f"else {{ if y {{ {b} }} else {{ {a} }} }} to o;")
        for opt in (True, False):
            f, _ = self.kernel(policy, src, "truth" + str(opt), opt)
            for x in (0, 1):
                for y in (0, 1):
                    expected = [1, x, x, x*y]
                    for mask in range(16):
                        expected.extend([1, (mask >> (2*x+y)) & 1])
                    self.assertEqual(f([x, y], 18), expected)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_mask_removal_depends_on_the_domain(self):
        example = ROOT / "examples/native"
        src = (example / "temperature.ras").read_text()
        rules = (example / "temperature.rpl").read_text()
        for ordered in (True, False):
            policy = rules if ordered else rules.replace("assume lower <= upper;", "")
            ir, _ = self.native_artifact(policy, src, f"bounds{ordered}.ll", mode="llvm")
            self.assertEqual("%masked1 =" in ir.read_text(), not ordered)
            f, _ = self.kernel(policy, src, f"bounds{ordered}")
            for x in (-2**63, -1, 0, 1, 2**63-1):
                for lo, hi in [(-1, 1), (1, -1), (0, 0)]:
                    if ordered and lo > hi:
                        f([x, lo, hi], 2, code=2)
                    else:
                        on = x >= lo
                        self.assertEqual(f([x, lo, hi], 2), [1, on, on, on and x > hi])

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_first_use_order_preserves_inputs_and_domain(self):
        prefix = "input x: Int; input y: Int; "
        rules = prefix + "assume x <= y; observer r budget 2; allow r x; allow r y;"
        # Both stores in the first slot overwrite input words. The second
        # comparison must still read the original input. A rejected domain
        # must leave this same buffer completely untouched.
        src = prefix + ("let later = y > 5; reveal x > 0 to r; "
                        "reveal later to r; reveal !later to r;")
        for opt in (True, False):
            f, _ = self.kernel(rules, src, "schedule" + str(opt), opt)
            self.assertEqual(f([0, 9], 3, alias=True), [1, 0, 1, 1, 1, 0])
            self.assertEqual(f([1, 3], 3, alias=True), [1, 1, 1, 0, 1, 1])
            f([2, 1], 3, code=2, alias=True)
        ir, _ = self.native_artifact(rules, src, "schedule.ll", mode="llvm", rewrite=False)
        text = ir.read_text()
        self.assertLess(text.rindex("load i64"), text.index("store i64"))
        self.assertLess(text.index("store i64"), text.index("add i64 0, 5"))
        self.assertEqual(text.count("add i64 0, 5"), 1)

    def test_native_search_reaches_late_thresholds_in_either_policy_order(self):
        example = ROOT / "examples/native"
        policy = (example / "bands.rpl").read_text()
        src = (example / "bands.ras").read_text()
        prefix, cuts = policy.split("allow ", 1)
        reversed_policy = prefix + "\n".join(reversed(("allow " + cuts).splitlines()))
        for index, rules in enumerate((policy, reversed_policy)):
            ir, summary = self.native_artifact(rules, src, f"bands{index}.ll", mode="llvm")
            self.assertIn("live_before=181 live_after=35 queries=1 rewrites=16", summary)
            text = ir.read_text()
            self.assertNotIn("%r1 = load", text)
            self.assertEqual(text.count("store i64"), 32)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_search_never_substitutes_an_opposite_predicate(self):
        # The only nearby permitted comparison has the opposite truth
        # value. Its presence is a search hint and cannot prove equality.
        prefix = "input x: Int; "
        policy = prefix + "observer r budget 5; " + "".join(
            f"allow r x >= {i}; " for i in range(1, 17))
        src = prefix + "".join(f"reveal !(x >= {i}) to r; " for i in range(1, 17))
        f, log = self.kernel(policy, src, "opposite")
        self.assertIn("queries=64 rewrites=0", log)
        for x in range(18):
            self.assertEqual(f([x], 16), [v for i in range(1, 17) for v in (1, x < i)])

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_joint_search_falls_back_after_one_false_equality(self):
        example = ROOT / "examples/native"
        policy = (example / "bands.rpl").read_text()
        src = (example / "bands.ras").read_text().splitlines()
        # One incorrect leading candidate invalidates the entire tuple.
        # The fallback still has room for the other fifteen correct proofs.
        src[-1] = ("reveal if upper { !(reading >= 16) } "
                   "else { !(reading >= 16) } to panel;")
        f, summary = self.kernel(policy, "\n".join(src), "mixed")
        self.assertIn("queries=64 rewrites=15", summary)
        for reading in range(18):
            expected = [v for i in range(1, 16) for v in (1, reading >= i)]
            for pivot in (-1, 20):
                self.assertEqual(f([reading, pivot, 20], 16), expected + [1, reading < 16])
        f([21, 0, 20], 16, code=2)

    def test_closed_text_labels_have_exact_width_and_preservation(self):
        # Seven transcript classes over eight rows. Encoding the labels
        # as SMT strings exhausted the timeout on a five-copy query.
        prefix = "input x: Bool; input y: Bool; input z: Bool; "
        rules = prefix + "observer r budget 2; allow r x; allow r y; allow r z;"
        src = prefix + """
            reveal if z { if z { if y { "green" } else { "blue" } }
                          else { if x { "white" } else { "white" } } }
                   else { if x { if x { "white" } else { "green" } }
                          else { if y { "green" } else { "white" } } } to r;
            reveal if y { if y { if z { "green" } else { "blue" } } else { "green" } }
                   else { if x { if z { "blue" } else { "blue" } }
                          else { if y { "green" } else { "green" } } } to r;
            reveal if y { if x { if z { "red" } else { "white" } } else { "green" } }
                   else { if y { "green" } else { if y { "blue" } else { "white" } } } to r;
        """
        self.assertIn("5 distinct transcripts", self.invoke(rules, src, 1, math=True))
        self.invoke(rules.replace("budget 2", "budget 3"), src)
        protect = rules + ' preserve r if x { "alpha" } else { "beta" };'
        self.invoke(protect, prefix + 'reveal if y { "alpha" } else { "beta" } to r;')
        self.assertIn("DENY r | preserve", self.invoke(
            protect, prefix + 'reveal if x { "beta" } else { "alpha" } to r;', 1))

    def test_free_text_can_differ_from_all_literals(self):
        prefix = "input t: Text; "
        rules = prefix + 'assume t != "A" && t != "B"; observer r budget 0;'
        self.invoke(rules, prefix + 'reveal t == "A" to r;')
        self.assertIn("DENY r | authority", self.invoke(rules, prefix + "reveal t to r;", 1))

    def test_finite_branch_results_over_unbounded_inputs(self):
        prefix = "input x: Int; "
        rules = prefix + "observer r budget 5; allow r x;"
        for labels in [('1', '2', '3'), ('"low"', '"mid"', '"high"')]:
            a, b, c = labels
            src = prefix + (f"reveal if x < 10 {{ {a} }} else {{ "
                            f"if x < 20 {{ {b} }} else {{ {c} }} }} to r;")
            for math in (True, False):
                self.assertIn("static bound <= 2 bits", self.invoke(rules, src, math=math))
            self.assertIn("DENY r | budget", self.invoke(rules.replace("budget 5", "budget 1"),
                                                         src, 1))
        # Two constant labels still communicate the guard. The actual
        # integer in even one branch prevents the three-label shortcut.
        zero = rules.replace("budget 5", "budget 0")
        src = prefix + 'reveal if x < 0 { "yes" } else { "no" } to r;'
        self.assertIn("DENY r | budget", self.invoke(zero, src, 1))
        self.assertIn("static bound <= 0 bits", self.invoke(zero, src.replace('"no"', '"yes"')))
        raw = prefix + "reveal if x < 0 { 0 } else { x } to r;"
        self.assertIn("INCONCLUSIVE", self.invoke(rules, raw, 2, math=True))
        self.assertIn("DENY r | authority", self.invoke(prefix + "observer r budget 5;", src, 1))

    def test_threshold_width_respects_sources_and_literal_cut_points(self):
        example = ROOT / "examples/native"
        policy = (example / "bands.rpl").read_text()
        src = (example / "bands.ras").read_text()
        for unbounded in (False, True):
            self.assertIn("releases=16 | static bound <= 5 bits",
                          self.invoke(policy, src, math=unbounded))
        prefix = "input x: Int; input y: Int; "
        rules = prefix + "observer r budget 5; allow r x; allow r y;"
        # Each integer determines eight bands, yielding 64 joint answers.
        separate = "".join(f"reveal {v} >= {i} to r; " for v in "xy" for i in range(7))
        self.assertIn("INCONCLUSIVE", self.invoke(rules, prefix + separate, 2))
        # Comparisons against arbitrary private inputs can vary independently.
        inputs = "input x: Int; " + "".join(f"input v{i}: Int; " for i in range(6))
        rules = inputs + "observer r budget 5; allow r x; " + "".join(
            f"allow r v{i}; " for i in range(6))
        variable = "".join(f"reveal x >= v{i} to r; " for i in range(6))
        self.assertIn("INCONCLUSIVE", self.invoke(rules, inputs + variable, 2))
        # Three distinct cut points have four answers, exceeding one bit.
        denied = self.invoke("input x: Int; observer r budget 1; allow r x;",
                             "input x: Int; reveal x > 0 to r; reveal 2 > x to r; "
                             "reveal x <= 2 to r;", 1)
        self.assertIn("DENY r | budget", denied)

    def test_structural_width_reuses_answers_and_observer_baselines(self):
        prefix = "input x: Int; "
        rules = prefix + "observer r budget 5; allow r x;"
        # A naive count of six answers asks for 33 copies and exceeds
        # the exact solver limit. Only one independent answer is needed.
        repeat = prefix + "reveal x >= 10 to r; " * 6
        for unbounded in (False, True):
            result = self.invoke(rules, repeat, math=unbounded)
            self.assertIn("releases=6 | static bound <= 1 bits", result)
            known = self.invoke(rules + "knows r x;", prefix + "reveal x to r;", math=unbounded)
            self.assertIn("static bound <= 0 bits", known)
        # A coarser fact never makes the underlying integer known.
        self.assertIn("INCONCLUSIVE", self.invoke(
            rules + "knows r x >= 10;", prefix + "reveal x to r;", 2))
        out = self.root / "repeat-native"
        self.invoke(rules, repeat, output=out)
        self.assertEqual(subprocess.check_output([out], input="10\n", text=True), "r\ttrue\n" * 6)

    def test_structural_width_keeps_scopes_and_attempts_separate(self):
        prefix = "input x: Int; input y: Int; "
        rules = prefix + ("observer r budget 0; knows r x; allow r x; "
                          "observer b budget 1; allow b y; "
                          "coalition pool r b budget 1; allow pool y;")
        source = prefix + "reveal x to r; " + "reveal y >= 1 to b; " * 6
        result = self.invoke(rules, source)
        self.assertIn("PASS r | releases=1 | static bound <= 0 bits", result)
        self.assertIn("PASS pool | releases=7 | static bound <= 1 bits", result)
        self.assertIn("DENY b | budget", self.invoke(rules, source + "reveal y >= 2 to b;", 1))
        # Grants never inherit their recipient's baseline.
        grant = prefix + "observer r budget 0; knows r x; capability c to r budget 0; allow c x;"
        self.assertIn("DENY c | budget", self.invoke(grant, prefix + "reveal x to r via c;", 1))

    def test_structural_width_does_not_relax_request_or_preserve_checks(self):
        prefix = "input x: Bool; "
        rules = prefix + "observer r budget 5; allow r x;"
        src = prefix + "request x by r when x; " + "reveal x to r; " * 6
        self.assertIn("DENY r | strategy", self.invoke(rules, src, 1))
        self.assertIn("DENY r | preserve", self.invoke(
            rules + "preserve r x;", prefix + "reveal x to r; " * 6, 1))
