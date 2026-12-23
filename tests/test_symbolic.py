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

    def test_text_input_coalition_has_a_presence_witness(self):
        # Regression input from @DrApkFile (#13). Keep the redundant
        # comparisons that affect Z3's incremental search.
        policy = """
            input x0: Int;
            input x1: Int;
            input t0: Text;
            assume ((x0 >= 0) && (4 >= x0));
            assume ((x1 >= 0) && (4 >= x1));
            assume ((t0 == "a") || ((t0 == "b") || (t0 == "c")));
            observer o budget 1;
            observer p budget 2;
            coalition c o p budget 2;
            allow p (if ((x1 <= 2) || (x0 >= 1)) { (if (x1 < 3) { (x0 >= 1) } else { (x1 > 4) }) } else { (x1 < 1) });
            allow p (if ((x0 < 0) && (x1 <= 2)) { (if (x1 < 3) { x0 } else { x0 }) } else { x1 });
            allow p (if (x0 > x1) { "a" } else { t0 });
            allow c (((x1 > 2) || (x1 < 4)) || ("c" == t0));
            allow c (if (if (x1 <= 3) { (x1 <= 0) } else { (x1 >= 2) }) { "b" } else { (if (x1 > 2) { t0 } else { "b" }) });
        """
        source = """
            input x0: Int;
            input x1: Int;
            input t0: Text;
            stop when !((x1 >= 4));
            reveal (if (x0 > x1) { "a" } else { t0 }) to p;
        """
        log = self.invoke(policy, source, 1)
        self.assertIn("PASS p", log)
        self.assertIn("DENY c | authority", log)
        self.assertIn("case0_t0", log)
        self.assertIn("case1_t0", log)

    def test_text_strategy_witness(self):
        # @DrApkFile's #15 regression. The decision depends on a hidden
        # integer, even when two executions agree on the known text.
        rules = """
            input x0: Int;
            input x1: Int;
            input t0: Text;
            assume ((x0 >= 0) && (4 >= x0));
            assume ((x1 >= 0) && (4 >= x1));
            assume ((t0 == "a") || ((t0 == "b") || (t0 == "c")));
            observer o budget 1;
            observer p budget 0;
            coalition c o p budget 2;
            knows o t0;
            allow o x0;
            allow c (if ((x0 <= 1) || (x1 < 4)) { (if (x1 < 2) { t0 } else { t0 }) } else { (if (x0 < 2) { t0 } else { "a" }) });
        """
        src = """
            input x0: Int;
            input t0: Text;
            request ("a" != t0) by o when (t0 != (if (x0 > 2) { "b" } else { t0 }));
            request x0 by o when (t0 != (if (x0 > 2) { "b" } else { t0 }));
            reveal (if (x0 < 3) { x0 } else { x0 }) to o;
        """
        log = self.invoke(rules, src, 1)
        self.assertIn("DENY o | strategy at line 4", log)
        self.assertIn("case0_t0", log)
        self.assertIn("case1_x0", log)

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

    def test_joint_width_rounds_once_across_threshold_groups(self):
        for count in (3, 41, 200):
            prefix = "".join(f"input x{i}: Int; " for i in range(count))
            allowed = "".join(f"allow r x{i}; " for i in range(count))
            source = prefix + "".join(
                f"reveal x{i} >= 0 to r; reveal x{i} >= 1 to r; " for i in range(count))
            bits = (3 ** count - 1).bit_length()
            rules = prefix + f"observer r budget {bits}; " + allowed
            self.assertIn(f"static bound <= {bits} bits", self.invoke(rules, source, math=True))
            tighter = prefix + f"observer r budget {bits - 1}; " + allowed
            if count == 3:
                self.assertIn("17 distinct transcripts", self.invoke(tighter, source, 1, math=True))
            else:
                self.assertIn("INCONCLUSIVE", self.invoke(tighter, source, 2, math=True))

    def test_guarded_budget_counts_absence_once(self):
        prefix = "input x: Int; input g: Bool; "
        rules = prefix + "observer r budget 5; allow r x; allow r g;"
        src = prefix + "".join(f"reveal x >= {i} to r when g; " for i in range(14))
        for math in (False, True):
            for budget in (4, 5):
                result = self.invoke(rules.replace("budget 5", f"budget {budget}"), src, math=math)
                self.assertIn("static bound <= 4 bits", result)
            extra = src + "reveal x >= 14 to r when g;"
            self.assertIn("17 distinct transcripts", self.invoke(
                rules.replace("budget 5", "budget 4"), extra, 1, math=math))
            self.assertIn("static bound <= 5 bits", self.invoke(rules, extra, math=math))
            self.assertIn("DENY r | authority", self.invoke(
                rules.replace("allow r g;", ""), extra, 1, math=math))
        wide = prefix + "".join(f"reveal x >= {i} to r when g; " for i in range(1024))
        self.assertIn("static bound <= 11 bits",
                      self.invoke(rules.replace("budget 5", "budget 11"), wide))

    def test_fixed_guard_requires_baseline_knowledge(self):
        prefix = "input x: Int; input g: Bool; input h: Bool; "
        permissions = "allow r x; allow r g; allow r h; "
        known = "knows r g; knows r h;"
        for n in (15, 31, 1023):
            bits = n.bit_length()
            rules = prefix + f"observer r budget {bits}; " + permissions
            src = prefix + "".join(f"reveal x >= {i} to r when g && h; " for i in range(n))
            for math in (False, True):
                for base in (known, "knows r g && h;"):
                    self.assertIn(f"static bound <= {bits} bits",
                                  self.invoke(rules + base, src, math=math))
                # In the g=true cell h still controls absence.
                status = 1 if n == 15 else 2
                marker = "17 distinct transcripts" if n == 15 else "INCONCLUSIVE"
                self.assertIn(marker, self.invoke(rules + "knows r g;", src, status, math=math))
        # Knowing a compound guard does not determine its operands.
        src = prefix + "".join(f"reveal x >= {i} to r when g; " for i in range(15))
        rules = prefix + "observer r budget 4; " + permissions + "knows r g && h;"
        self.assertIn("17 distinct transcripts", self.invoke(rules, src, 1))

    def test_fixed_guards_share_cuts_with_unconditional_tests(self):
        prefix = "input x: Int; input g: Bool; input h: Bool; "
        rules = prefix + "observer r budget 5; allow r x; knows r g; knows r h;"
        src = prefix + "".join(f"reveal x >= {i} to r when g; " for i in range(12))
        src += "".join(f"reveal {i} <= x to r when h; " for i in range(10, 24))
        src += "".join(f"reveal x < {i} to r; " for i in range(20, 31))
        self.assertIn("static bound <= 5 bits", self.invoke(rules, src))

    def test_routed_cuts_share_width_without_granting_the_pivot(self):
        prefix = "input x: Int; input p: Int; input g: Bool; "
        rules = prefix + "observer r budget 6; allow r x; knows r g;"
        parts = [f"reveal if x >= p {{ {i} <= p || x >= {i} }} "
                 f"else {{ x >= {i} && p >= {i} }} to r" for i in range(63)]
        bare = prefix + "".join(part + "; " for part in parts)
        masked = prefix + "".join(part + (" when g; " if i < 32 else " when !g; ")
                                  for i, part in enumerate(parts))
        for math in (False, True):
            for src in (bare, masked):
                self.assertIn("static bound <= 6 bits", self.invoke(rules, src, math=math))
            # One additional independent flag can double the width.
            both = rules.replace("budget 6", "budget 4") + " allow r p;"
            extra = prefix + "".join(part + "; " for part in parts[:15]) + "reveal p >= 0 to r;"
            self.assertIn("17 distinct transcripts", self.invoke(both, extra, 1, math=math))
            self.assertIn("DENY r | authority", self.invoke(rules, extra, 1, math=math))
            unknown = both.replace("knows r g;", "allow r g;")
            guarded = prefix + "".join(part + " when g; " for part in parts[:15])
            self.assertIn("17 distinct transcripts", self.invoke(unknown, guarded, 1, math=math))

    def test_fixed_guard_accounting_keeps_unknown_presence(self):
        prefix = "input x: Int; input g: Bool; input h: Bool; "
        # An extra permission prevents the permission tuple alone from
        # proving this bound. The guard chooses between two fixed vectors.
        rules = prefix + "observer r budget 1; knows r x; allow r g; allow r h;"
        src = prefix + "".join(
            f"reveal if g {{ x >= {i} }} else {{ false }} to r; " for i in range(31))
        self.assertIn("static bound <= 1 bits", self.invoke(rules, src))
        self.assertIn("2 distinct transcripts", self.invoke(rules.replace("budget 1", "budget 0"), src, 1))
        self.assertIn("DENY r | authority", self.invoke(rules.replace("allow r g;", ""), src, 1))

    def test_fixed_guard_is_local_to_each_history(self):
        prefix = "input x: Int; input g: Bool; "
        self.new_session(prefix + "observer a budget 2; allow a x; knows a g; "
                         "observer b budget 2; allow b x; allow b g;")
        cuts = "".join(f"reveal x >= {i} to a when g; " for i in range(3))
        self.assertIn("REFINES a | widths before=1 step=4 proposed=4",
                      self.propose(prefix + cuts, measure=True))
        denied = self.propose(prefix + cuts.replace("to a", "to b"), 1, measure=True)
        self.assertIn("REFINES b | widths before=1 step=5 proposed=5", denied)
        self.assertIn("DENY b | budget", denied)
        # Replaying the same guard supplies no new information.
        self.assertIn("UNCHANGED a | widths before=4 step=1 proposed=4",
                      self.propose(prefix + cuts, measure=True))

    def test_shared_guard_multiplies_sources_before_counting_absence(self):
        prefix = "input x: Int; input t: Text; input g: Bool; input h: Bool; "
        rules = prefix + "observer r budget 4; allow r x; allow r t; allow r g; allow r h;"
        # Four integer patterns and three string patterns plus absence.
        cuts = "".join(f"reveal {i} <= x to r when g; " for i in range(3))
        labels = 'reveal t == "A" to r when g; reveal t != "B" to r when g;'
        self.assertIn("static bound <= 4 bits", self.invoke(rules, prefix + cuts + labels))
        # With independent guards there are (4+1)*(3+1) possibilities.
        split = prefix + cuts + labels.replace("when g", "when h")
        self.assertIn("17 distinct transcripts", self.invoke(rules, split, 1))
        self.assertIn("static bound <= 5 bits",
                      self.invoke(rules.replace("budget 4", "budget 5"), split))

    def test_guarded_budget_across_scopes_and_history(self):
        prefix = "input x: Int; input g: Bool; "
        self.new_session(prefix + "observer a budget 2; allow a x; allow a g; "
                         "observer b budget 2; allow b x; allow b g; "
                         "coalition both a b budget 2; allow both x; allow both g;")
        self.propose(prefix + "reveal x >= 1 to a when g;")
        result = self.propose(prefix + "reveal x >= 2 to b when g;", measure=True)
        self.assertIn("REFINES both | widths before=3 step=2 proposed=4", result)
        denied = self.propose(prefix + "reveal x >= 3 to a when g;", 1, measure=True)
        self.assertIn("REFINES both | widths before=4 step=2 proposed=5", denied)
        self.assertIn("DENY both | budget", denied)

    def test_joint_width_combines_labels_and_thresholds(self):
        prefix = "input x: Int; input y: Int; input z: Int; "
        rules = prefix + "observer r budget 5; allow r x; allow r y; allow r z;"
        source = prefix + (
            'reveal x >= 0 to r; reveal x >= 1 to r; '
            'reveal if y < 0 { "low" } else { if y == 0 { "mid" } else { "high" } } to r; '
            'reveal if z < 0 { 0 } else { if z == 0 { 1 } else { 2 } } to r;')
        for math in (False, True):
            self.assertIn("static bound <= 5 bits", self.invoke(rules, source, math=math))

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

    def capture_last_query(self):
        capture = self.root / "last.smt2"
        wrapper = self.root / "capture-z3"
        wrapper.write_text('#!/bin/sh\ncat > "$CAPTURE"\nexec "$SOLVER" "$@" < "$CAPTURE"\n')
        wrapper.chmod(0o700)
        env = dict(os.environ, RASPEL_Z3=str(wrapper), CAPTURE=str(capture),
                   SOLVER=shutil.which(os.environ.get("RASPEL_Z3", "z3")))
        return capture, env

    @unittest.skipUnless(os.name == "posix", "requires a shell wrapper")
    def test_pair_slicing_keeps_assumptions_and_only_live_dependencies(self):
        capture, env = self.capture_last_query()
        prefix = "input x: Int; input y: Int; input z: Int; "
        rules = prefix + ("assume x == y; observer r budget 1; allow r x >= 3; "
                          "observer a budget 1; knows a z; allow a x; "
                          "observer idle budget 1; allow idle z > 777;")
        # a is determined locally. r needs the assumption linking two inputs.
        src = prefix + "let unused = z > 999; reveal x >= z to a; "
        release = "reveal y >= 3 to r; "
        self.invoke(rules, src + release, env=env)
        script = capture.read_text()
        self.assertIn("(assert false)", script)
        self.assertNotIn("777", script)
        self.assertNotIn("999", script)
        proof = self.invoke(rules, src + release * 80, env=env)
        self.assertIn("PASS r | releases=80", proof)
        repeated = capture.read_text()
        # Only input registers are solver variables. Derived names are
        # definitions in dependency order in each of the two worlds.
        self.assertEqual(script.count("(declare-const "), 6)
        self.assertIn("(define-fun w0_", script)
        self.assertIn("(define-fun w1_", script)
        for token in ("(declare-const ", "(define-fun ", "(= ", "(check-sat)"):
            self.assertEqual(script.count(token), repeated.count(token))
        denial = self.invoke(rules, src + release + "reveal y > 3 to r;", 1)
        self.assertIn("DENY r | authority", denial)
        self.assertIn("case0_y", denial)
        self.assertIn("empty input domain", self.invoke(rules + " assume x != y;", src, 2))

    @unittest.skipUnless(os.name == "posix", "requires a shell wrapper")
    def test_authority_diagnostics_keep_first_bad_gate_and_all_input_names(self):
        capture, env = self.capture_last_query()
        prefix = "input x: Bool; input y: Bool; input z: Int; "
        rules = prefix + "observer r budget 3; allow r x;"
        start = prefix + "let unused = z > 9876;\n" + "reveal false to r when x;\n" * 8
        denied = start + "reveal true to r when y;\n" * 2 + "reveal true to r when z < 0;"
        result = self.invoke(rules, denied, 1, env=env)
        self.assertIn("authority at line 10: presence versus silence", result)
        self.assertIn("case1_z", result)
        self.assertNotIn("9876", capture.read_text())
        payload = self.invoke(rules, start + "reveal y to r when x;", 1, env=env)
        self.assertIn("authority: same baseline and permission", payload)
        self.assertIn("case0_z", payload)
        self.assertNotIn("9876", capture.read_text())

    @unittest.skipUnless(os.name == "posix", "requires a shell wrapper")
    def test_preservation_can_mix_inputs_with_shared_baseline(self):
        capture, env = self.capture_last_query()
        prefix = "input x: Int; input g: Bool; input secret: Text; "
        rules = prefix + ('assume secret == "red" || g; assume x >= 0 || g; '
                          'observer r budget 11; knows r g; allow r x; preserve r secret;')
        source = prefix + "".join(f"reveal x >= {i} to r; " for i in range(1024))
        # g is fixed within a baseline cell. The two assumptions may take
        # their remaining inputs from different legal executions.
        for math in (False, True):
            result = self.invoke(rules, source, math=math, env=env)
            self.assertIn("protected=1", result)
            self.assertNotIn("(forall ", capture.read_text())
        # The shortcut cannot make an empty domain pass.
        self.assertIn("empty input domain", self.invoke(rules + " assume !g && g;", source, 2))

    @unittest.skipUnless(os.name == "posix", "requires a shell wrapper")
    def test_support_splits_only_required_conjunctions(self):
        capture, env = self.capture_last_query()
        prefix = "input x: Int; input z: Bool; input g: Bool; "
        rules = prefix + "observer r budget 11; knows r g; allow r x; "
        source = prefix + "".join(f"reveal x >= {i} to r; " for i in range(1, 1025))
        for extra in ("assume (x >= 0 || g) && ((z || g) && x >= 0); preserve r z;",
                      "knows r x >= 42; preserve r !(x >= 42);"):
            self.invoke(rules + extra, source, env=env)
            self.assertNotIn("(forall ", capture.read_text())

        # In the false cell of the conjunction, a positive x forces z=false.
        for condition in ("assume !(x >= 1 && z);", "knows r x >= 1 && z;"):
            denied = self.invoke(rules + condition + " preserve r z;",
                                 prefix + "reveal x >= 1 to r;", 1)
            self.assertIn("DENY r | preserve", denied)

    def test_preservation_keeps_transitive_constraints_and_each_target(self):
        prefix = "input x: Bool; input y: Bool; input z: Bool; input spare: Bool; "
        observer = "observer r budget 1; allow r x; preserve r spare; preserve r z;"
        src = prefix + "reveal x to r;"
        self.invoke(prefix + observer, src)
        # The first protected value is independent. The second is coupled
        # indirectly, through assumptions or through known composite facts.
        for link in ("assume x == y; assume y == z;",
                     "knows r x == y; knows r y == z;",
                     "assume x == y; knows r y == z;"):
            self.assertIn("DENY r | preserve", self.invoke(prefix + observer + link, src, 1))
        # A constant payload can still reveal the target through presence.
        guard = prefix + "reveal false to r when z;"
        self.assertIn("DENY r | preserve", self.invoke(
            prefix + observer + " allow r z;", guard, 1))

    @unittest.skipUnless(os.name == "posix", "requires a shell wrapper")
    def test_preservation_slices_all_worlds_with_one_literal_order(self):
        capture, env = self.capture_last_query()
        prefix = "input x: Bool; input y: Bool; input z: Bool; input spare: Int; "
        rules = prefix + ('assume x == z; observer r budget 1; allow r x; allow r y; '
                          'allow r if x { "unused" } else { "blue" }; '
                          'preserve r if y { "red" } else { "blue" };')
        src = prefix + ('let unused = spare > 9876; '
                        'reveal if x != y { "blue" } else { "red" } to r;')
        # The parity alone leaves both labels possible. Knowing z determines
        # x under the assumption, so the same release then determines y.
        self.invoke(rules, src, env=env)
        script = capture.read_text()
        self.assertIn("(forall ", script)
        self.assertIn("(define-fun w0_", script)
        self.assertIn("(define-fun w1_", script)
        self.assertNotIn("(define-fun w2_", script)
        self.assertIn("(= w2_", script)
        self.assertNotIn("9876", script)
        denial = self.invoke(rules + " knows r z;", src, 1, env=env)
        self.assertIn("DENY r | preserve", denial)
        self.assertIn("case1_spare", denial)
        self.assertNotIn("9876", capture.read_text())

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
                      "unknown\nunsat\nunsat", "sat\nunsat\nbroken",
                      "unknown\nsat\nsat", "sat\nsat\nbroken", "sat\nsat\nunknown\nunsat"]:
            env = dict(os.environ, RASPEL_Z3=str(wrapper), REPLIES=reply)
            with self.subTest(reply=reply):
                self.invoke(policy, src, 2, output=artifact, env=env)
                self.assertFalse(artifact.exists())
                self.propose(src, 2, env=env)

    @unittest.skipUnless(os.name == "posix", "requires a shell wrapper")
    def test_mixed_batch_reports_only_the_proven_authority_failure(self):
        wrapper = self.root / "mixed-answers"
        wrapper.write_text('#!/bin/sh\ncat > "$CAPTURE"\n'
                           'if grep -q "(push 1)" "$CAPTURE"; then\n'
                           '  printf "%s" "$REPLIES"\n'
                           'else\n  exec "$SOLVER" "$@" < "$CAPTURE"\nfi\n')
        wrapper.chmod(0o700)
        prefix = "input x: Bool; "
        src = prefix + "reveal x to a; reveal x to b;"
        rules = prefix + "observer a budget 1; observer b budget 1;"
        for replies, denied, other in [("sat\nunknown\nsat", "b", "a"),
                                       ("sat\nsat\nunknown", "a", "b")]:
            env = dict(os.environ, RASPEL_Z3=str(wrapper), REPLIES=replies,
                       CAPTURE=str(self.root / "mixed.smt2"),
                       SOLVER=shutil.which(os.environ.get("RASPEL_Z3", "z3")))
            log = self.invoke(rules + f" allow {other} x;", src, 1, env=env)
            self.assertIn(f"DENY {denied} | authority", log)
            self.assertIn("case1_x", log)
            self.assertNotIn(f"DENY {other}", log)
            self.assertNotIn("VERIFIED", log)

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

    @unittest.skipUnless(os.name == "posix", "requires a shell wrapper")
    def test_exact_width_slice_preserves_baseline_and_complete_witness_inputs(self):
        capture, env = self.capture_last_query()
        prefix = "input x: Int; input y: Int; input z: Int; "
        rules = prefix + ("assume x >= 0 && x < 6; observer r budget 2; "
                          "knows r x >= 3; allow r x;")
        src = prefix + "let unused = z > 999; reveal x to r;"
        self.assertIn("5-copy budget proof", self.invoke(rules, src, env=env))
        script = capture.read_text()
        self.assertIn("case4_z", script)
        self.assertNotIn(" 999)", script)
        denial = self.invoke(rules.replace("knows r x >= 3;", ""), src, 1, env=env)
        self.assertIn("5 distinct transcripts", denial)
        for name in ("x", "y", "z"):
            self.assertIn("case4_" + name, denial)
        self.assertNotIn(" 999)", capture.read_text())

    @unittest.skipUnless(os.name == "posix", "requires a shell wrapper")
    def test_exact_queries_project_complete_tuples_in_dependency_order(self):
        capture, env = self.capture_last_query()
        prefix = "input x: Int; input spare: Int; input g: Bool; "
        rules = prefix + ("assume x >= 0 && x < 16; observer r budget 4; "
                          "knows r g; knows r !g; allow r x;")
        # The last answer and the baseline determine all earlier slots.
        src = prefix + ("reveal x >= 999 to r; reveal g to r; " * 64) + "reveal x to r;"
        proof = self.invoke(rules, src, env=env)
        self.assertIn("releases=129 | 17-copy budget proof", proof)
        self.assertNotIn(" 999)", capture.read_text())
        self.assertIn("case16_spare", capture.read_text())
        denial = self.invoke(rules + " preserve r x >= 1;", src, 1, env=env)
        self.assertIn("DENY r | preserve", denial)
        self.assertNotIn(" 999)", capture.read_text())
        self.new_session(rules)
        self.assertIn("widths before=1 step=16 proposed=16", self.propose(src, measure=True))

    def test_preservation_of_large_threshold_trace_depends_on_first_band(self):
        prefix = "input x: Int; input secret: Bool; "
        rules = prefix + "observer r budget 11; allow r x; preserve r secret;"
        src = prefix + "".join(f"reveal x >= {k} to r; " for k in range(1, 1025))
        # x=0 allows either value of secret in the bottom band. Moving
        # the assumption by one rules out secret=false throughout it.
        for math in (False, True):
            self.invoke(rules + " assume x >= 0 || secret;", src, math=math)
            denied = self.invoke(rules + " assume x >= 1 || secret;", src, 1, math=math)
            self.assertIn("DENY r | preserve", denied)
            self.assertIn("case1_secret", denied)

    def test_regular_cuts_preserve_every_point_in_a_band(self):
        prefix = "input x: Int; input secret: Bool; "
        rules = prefix + "observer r budget 11; allow r x; preserve r secret;"
        src = prefix + "".join(f"reveal {5*k} <= x to r; " for k in range(1024, 0, -1))
        # Only x=4 admits secret=false in the first band. Moving the
        # assumption to the first cut removes this last possibility.
        for math in (False, True):
            self.invoke(rules + " assume x >= 4 || secret;", src, math=math)
            denied = self.invoke(rules + " assume x >= 5 || secret;", src, 1, math=math)
            self.assertIn("DENY r | preserve", denied)
            self.assertIn("case1_secret", denied)

    def test_fragmented_runs_keep_preservation_tractable(self):
        prefix = "input x: Int; input secret: Bool; "
        rules = prefix + ("assume x >= 4 || secret; observer r budget 8; "
                          "allow r x; preserve r secret;")
        cuts = [5 + 18 * i + offset for i in range(64) for offset in (0, 5, 10)]
        src = prefix + "".join(f"reveal x >= {k} to r; " for k in cuts)
        self.invoke(rules, src)

    def test_irregular_intervals_check_the_last_matching_point(self):
        prefix = "input x: Int; input secret: Bool; "
        rules = prefix + "observer r budget 10; allow r x; preserve r secret;"
        cuts = [5 + 5*i + i % 2 for i in range(768)]
        src = prefix + "".join(f"reveal {k} <= x to r; " for k in reversed(cuts))
        low, high = cuts[384:386]
        # Only the last point in this interior interval admits false.
        # Removing that point must yield a witness for the entire interval.
        for math in (False, True):
            permitted = f" assume x < {low} || x >= {high-1} || secret;"
            excluded = f" assume x < {low} || x >= {high} || secret;"
            self.invoke(rules + permitted, src, math=math)
            denial = self.invoke(rules + excluded, src, 1, math=math)
            self.assertIn("DENY r | preserve", denial)
            self.assertIn("case1_secret", denial)

    def test_irregular_intervals_keep_baseline_and_trace_separate(self):
        prefix = "input x: Int; input secret: Bool; "
        rules = prefix + ("assume x >= 1 || secret; observer r budget 6; "
                          "allow r x; preserve r secret;")
        rules += "".join(f" knows r x >= {7*i + i%2};" for i in range(1, 25))
        src = prefix + "reveal x >= 1 to r; " + "".join(
            f"reveal x < {5*i + i%2} to r; " for i in range(1, 25))
        # The first baseline already forces secret below 1. Moving
        # that boundary to 2 lets the first observation split the cell.
        self.invoke(rules + " knows r x >= 1;", src)
        denial = self.invoke(rules + " knows r x >= 2;", src, 1)
        self.assertIn("DENY r | preserve", denial)

    def test_irregular_intervals_have_unbounded_tails(self):
        prefix = "input x: Int; input secret: Bool; "
        rules = prefix + "observer r budget 5; allow r x; preserve r secret;"
        limit = (1 << 63) - 1
        cuts = [1 + 5*i + i % 2 for i in range(24)] + [limit]
        src = prefix + "".join(f"reveal x >= {k} to r; " for k in cuts)
        # A match below 0 exists even on the machine. A match above
        # the maximum signed input exists only over mathematical Int.
        policy = rules + f" assume secret || x < 0 || (x >= 1 && x < {limit}) || x > {limit};"
        self.invoke(policy, src, math=True)
        self.assertIn("DENY r | preserve", self.invoke(policy, src, 1))

    def test_irregular_width_orders_intervals_and_keeps_ties(self):
        prefix = "input x: Int; input y: Int; "
        rules = prefix + ("assume x >= 0 && x < 40; observer r budget 4; "
                          "allow r x; allow r y;")
        src = prefix + "".join(f"reveal x >= {5*i + i%2} to r; " for i in range(24))
        self.new_session(rules)
        # Eight reachable intervals. Break ties with the flag on y.
        both = src + "reveal y >= 1 to r;"
        self.assertIn("step=16 proposed=16", self.propose(both, measure=True))
        self.assertIn("17 distinct transcripts", self.invoke(
            rules.replace("x < 40", "x <= 40"), both, 1))

    def test_regular_cuts_count_bands_across_duplicates_and_complements(self):
        prefix = "input x: Int; "
        rules = prefix + "assume x >= 0 && x < 80; observer r budget 4; allow r x;"
        src = prefix + "".join(
            f"reveal x >= {k} to r; reveal {k} > x to r; " for k in range(315, -1, -5))
        self.new_session(rules)
        self.assertIn("step=16 proposed=16", self.propose(src, measure=True))

    def test_regular_cuts_can_extend_one_beyond_machine_range(self):
        prefix = "input x: Int; "
        rules = prefix + "observer r budget 2; allow r x;"
        limit = (1 << 63) - 1
        src = prefix + "".join(f"reveal x > {limit - k} to r; " for k in (15, 10, 5, 0))
        self.invoke(rules, src)
        self.assertIn("5 distinct transcripts", self.invoke(rules, src, 1, math=True))

    def test_exact_bands_keep_gaps_separate_sources_and_baselines(self):
        prefix = "input x: Int; input y: Int; "
        rules = prefix + ("assume x >= 0 && x <= 6 && y >= 0 && y <= 2; "
                          "observer r budget 4; allow r x; allow r y;")
        # Cuts 1, 2, 5 and 6 leave 2..4 indistinguishable. Two cuts
        # on y yield three independent classes, for 5 * 3 = 15.
        src = prefix + ("reveal x < 5 to r; reveal 1 <= x to r; reveal y < 1 to r; "
                        "reveal x > 1 to r; reveal 5 < x to r; reveal y >= 2 to r;")
        self.new_session(rules)
        self.assertIn("step=15 proposed=15", self.propose(src, measure=True))
        # Presence splits one class within the gap for each y. When y's
        # band is already known there are six answers per baseline cell.
        more = src + " reveal false to r when x == 3;"
        self.assertIn("17 distinct transcripts", self.invoke(rules, more, 1))
        known = rules.replace("budget 4", "budget 3") + " knows r y >= 1; knows r 1 < y;"
        self.assertIn("9-copy budget proof", self.invoke(known, more))
        self.assertIn("5 distinct transcripts", self.invoke(
            known.replace("budget 3", "budget 2"), more, 1))

    def test_projection_keeps_silence_and_does_not_invert_a_comparison(self):
        prefix = "input x: Int; input g: Bool; "
        rules = prefix + ("assume x >= 0 && x < 2; observer r budget 1; "
                          "knows r x >= 0; allow r x; allow r g;")
        # The guarded zero has the same payload on both paths, but its
        # presence varies independently of x. The comparison fixes no x.
        src = prefix + "reveal 0 to r when g; reveal x to r; reveal x to r;"
        self.assertIn("3 distinct transcripts", self.invoke(rules, src, 1))

    def test_ordered_exact_width_at_copy_limit(self):
        prefix = "input x: Int; "
        rules = prefix + "observer r budget 4; allow r x;"
        src = prefix + "reveal x to r;"
        for math in (True, False):
            bounded = rules + "assume x >= 0 && x < 16;"
            self.assertIn("17-copy budget proof", self.invoke(bounded, src, math=math))
            # A witness necessarily includes negative values.
            wide = rules + "assume x <= 1;"
            result = self.invoke(wide, src, 1, math=math)
            self.assertIn("17 distinct transcripts", result)
            self.assertIn("case16_x", result)
        self.new_session(rules + "assume x >= 0 && x < 16;")
        self.assertIn("widths before=1 step=16 proposed=16", self.propose(src, measure=True))

    def test_ordered_exact_width_preserves_ties_tags_and_baselines(self):
        prefix = "input x: Int; input group: Bool; "
        rules = prefix + ("assume x >= 0 && x <= 8; observer r budget 4; "
                          "knows r group; allow r x;")
        # The absent answer and the present zero have equal padding. The
        # leading fields tie for several rows and the baseline must be fixed.
        src = prefix + ('reveal group to r; reveal if x < 4 { "z" } else { "a" } to r; '
                        'reveal x >= 6 to r; reveal x to r when x != 2;')
        self.new_session(rules)
        self.assertIn("widths before=1 step=9 proposed=9", self.propose(src, measure=True))
        self.assertIn("9 distinct transcripts", self.invoke(
            rules.replace("budget 4", "budget 3"), src, 1))
        # Two tied prefixes can describe different sets of possible outputs.
        # A four-bit observer can learn 16 classes per group, 32 in total.
        rules = prefix + "assume x >= 0 && x < 16; observer r budget 4; knows r group; allow r x;"
        self.invoke(rules, prefix + "reveal group to r; reveal x to r;")

    def test_unrestricted_text_keeps_pairwise_distinctness(self):
        rules = "input t: Text; observer r budget 1; allow r t;"
        src = 'input t: Text; reveal t == "a" to r; reveal t to r;'
        self.assertIn("3 distinct transcripts", self.invoke(rules, src, 1))
        self.invoke(rules + ' assume t == "a" || t == "b";', src)

    @unittest.skipUnless(os.name == "posix", "requires a shell wrapper")
    def test_measure_reuses_split_witness_and_structural_limit(self):
        self.new_session("input x: Bool; observer r budget 1; allow r x;")
        counter = self.state.parent / "starts"
        wrapper = self.state.parent / "count-z3"
        wrapper.write_text('#!/bin/sh\necho start >> "$COUNTER"\nexec "$SOLVER" "$@"\n')
        wrapper.chmod(0o700)
        env = dict(os.environ, RASPEL_Z3=str(wrapper), COUNTER=str(counter),
                   SOLVER=shutil.which(os.environ.get("RASPEL_Z3", "z3")))
        result = self.propose("input x: Bool; reveal x to r;", measure=True, env=env)
        self.assertIn("widths before=1 step=2 proposed=2", result)
        # Exactly one refinement batch and one admission batch.
        self.assertEqual(counter.read_text().splitlines(), ["start", "start"])

    def test_measure_capped_product_and_unchanged_step(self):
        self.new_session("input x: Int; input b: Bool; observer r budget 65; "
                         "allow r x; allow r b;")
        result = self.propose("input x: Int; reveal x to r;", measure=True)
        self.assertIn("widths before=1 step=17+ proposed=17+", result)
        result = self.propose("input b: Bool; reveal b to r;", measure=True)
        self.assertIn("widths before=17+ step=2 proposed=17+", result)
        result = self.propose("input b: Bool; reveal !b to r;", measure=True)
        self.assertIn("widths before=17+ step=1 proposed=17+", result)

    def test_pre_admission_measure_counts_unauthorized_presence(self):
        self.new_session("input g: Bool; observer r budget 0;")
        # Using the empty permission as an upper bound here would erase
        # the difference between a zero payload and no message at all.
        result = self.propose("input g: Bool; reveal 0 to r when g;", 1, measure=True)
        self.assertIn("widths before=1 step=2 proposed=2", result)
        self.assertIn("DENY r | authority", result)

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

    @unittest.skipUnless(os.name == "posix", "requires a shell wrapper")
    def test_strategy_batch_uses_only_the_strict_prefix_at_each_request(self):
        prefix = "input x: Bool; input y: Bool; input z: Bool; "
        rules = prefix + "observer a budget 2; knows a x; allow a y; allow a z;"
        start = prefix + "request y by a when x;\nrequest true by a when x && y;\n"
        last = "request z by a when z;\n"
        # The first answer is absent when x is false. Even when the first
        # two requests pass, the third cannot rely on its own or later data.
        denied = self.invoke(rules, start + last + "reveal z to a;", 1)
        self.assertIn("strategy at line 3", denied)
        self.assertIn("case1_z", denied)
        masked = self.invoke(rules, start + "request true by a when y;", 1)
        self.assertIn("strategy at line 3", masked)
        capture, env = self.capture_last_query()
        proof = self.invoke(rules, start + "reveal false to a when z; " + last, env=env)
        self.assertIn("PASS a", proof)
        script = capture.read_text()
        self.assertEqual(script.count("(check-sat)"), 4)
        self.assertEqual(script.count("(pop 1)"), 3)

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

    def test_coalition_sees_guarded_omissions_and_conditional_labels(self):
        # Independent truth tables over all four worlds. A learns x. B gets
        # one of two distinct constants or silence. Each alone fits its
        # budget, so only the combined transcript can cause a denial.
        prefix = "input x: Bool; input y: Bool; "
        policy = prefix + ("observer a budget 1; allow a x; "
                           "observer b budget 2; allow b x; allow b y; "
                           "coalition both a b budget 1; allow both x; allow both y;")
        for mask in range(16):
            visible = [(mask >> i) & 1 for i in range(4)]
            a, b, c, d = ("true" if bit else "false" for bit in visible)
            guard = (f"if x {{ if y {{ {d} }} else {{ {c} }} }} "
                     f"else {{ if y {{ {b} }} else {{ {a} }} }}")
            for index, name in enumerate(("x", "y")):
                transcripts = set()
                for i, present in enumerate(visible):
                    world = (i // 2, i % 2)
                    payload = (11 if world[index] else 22) if present else None
                    transcripts.add((world[0], payload))
                source = prefix + ("reveal x to a; "
                                   f"reveal if {name} {{ 11 }} else {{ 22 }} to b when {guard};")
                denied = len(transcripts) > 2
                result = self.invoke(policy, source, int(denied))
                self.assertIn("DENY both" if denied else "PASS both", result)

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

    def native_artifact(self, policy, source, name, mode="object", rewrite=True, status=0, env=None,
                        specialize=False):
        path = self.root / name
        rules = self.root / "native.rpl"
        code = self.root / "native.ras"
        rules.write_text(policy)
        code.write_text(source)
        flags = [] if rewrite else ["--no-rewrite"]
        if specialize:
            flags.append("--specialize-known")
        result = subprocess.run([self.compiler, mode, *flags, rules, code, "-o", path],
                                capture_output=True, text=True, timeout=30, env=env)
        self.assertEqual(result.returncode, status, (result.stdout, result.stderr))
        if status:
            self.assertFalse(path.exists())
        return path, result.stdout

    def kernel(self, policy, source, name, rewrite=True, specialize=False):
        import ctypes as c
        import sys
        path, log = self.native_artifact(policy, source, name + ".o", rewrite=rewrite, specialize=specialize)
        lib = self.root / (name + ".so")
        flag = "-dynamiclib" if sys.platform == "darwin" else "-shared"
        subprocess.run(["clang", flag, path, "-o", lib], check=True, timeout=30)
        fn = c.CDLL(str(lib)).raspel_eval
        ptr = c.POINTER(c.c_int64)
        fn.argtypes = [ptr, c.c_uint64, ptr, c.c_uint64]
        fn.restype = c.c_int32

        def execute(inputs, slots, code=0, arity=None, capacity=None, no_out=False,
                    alias=False, offset=0):
            n = len(inputs) if inputs is not None else 0
            fields = None if inputs is None else (c.c_int64 * n)(*inputs)
            words = slots * 2
            # Keep a sentinel on both sides. The output need only be
            # aligned for i64, including when a slot uses a vector store.
            buffer = (c.c_int64 * (words + 2))(*([-77] * (words + 2)))
            values = (c.c_int64 * words).from_buffer(buffer, c.sizeof(c.c_int64))
            if alias:
                self.assertLessEqual(n + offset, words)
                values[offset:offset+n] = inputs
                fields = c.cast(c.byref(values, offset * c.sizeof(c.c_int64)), ptr)
            before = list(values)
            rc = fn(fields, n if arity is None else arity, None if no_out else values,
                    words if capacity is None else capacity)
            self.assertEqual(rc, code)
            self.assertEqual((buffer[0], buffer[-1]), (-77, -77))
            if code:
                self.assertEqual(list(values), before)
            return list(values)
        return execute, log

    @unittest.skipUnless(os.name == "posix", "requires a shell wrapper")
    def test_native_rewrite_solver_slices_guarded_and_joint_queries(self):
        capture, env = self.capture_last_query()
        prefix = "input x: Int; input y: Int; "
        rules = prefix + "assume x >= 12; observer r budget 2; allow r x >= 41; allow r y > 50;"
        src = prefix + "let unused = x > 999; reveal !(x <= 40) to r when y > 50;"
        self.native_artifact(rules, src, "guard.ll", mode="llvm", env=env)
        script = capture.read_text()
        self.assertIn("(distinct ", script)
        # Domain, original comparison, policy-only candidate and guard.
        for value in (12, 40, 41, 50):
            self.assertIn(f" {value})", script)
        self.assertNotIn(" 999)", script)
        example = ROOT / "examples/native"
        rules = (example / "bands.rpl").read_text()
        src = (example / "bands.ras").read_text() + "let unused = pivot > 999;"
        # Vary the strictness of the final guard to keep this exercise
        # on the ordinary joint path, including its dependency slice.
        src = src.replace("if upper { pivot >= 16", "if reading > pivot { pivot >= 16")
        _, summary = self.native_artifact(rules, src, "joint.ll", mode="llvm", env=env)
        self.assertIn("queries=1 rewrites=16", summary)
        script = capture.read_text()
        self.assertEqual(script.count("(distinct "), 16)
        self.assertNotIn(" 999)", script)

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
    def test_native_recomputed_decisions_share_search_beyond_query_cap(self):
        rules = (ROOT / "examples/native/clearance.rpl").read_text()
        prefix = "input bid: Int; input reserve: Int; input pivot: Int; "
        decision = ("if bid >= pivot { pivot >= reserve || bid >= reserve } "
                    "else { pivot >= reserve && bid >= reserve }")
        src = prefix + f"reveal {decision} to auction; " * 128
        path, summary = self.native_artifact(rules, src, "copies.ll", mode="llvm")
        self.assertIn("live_after=8 queries=3 rewrites=128", summary)
        self.assertNotIn("%r2 = load", path.read_text())
        self.assertEqual(path.read_text().count("store <2 x i64>"), 128)
        self.assertNotIn("store i64", path.read_text())
        f, _ = self.kernel(rules, src, "copies")
        for bid, reserve in [(0, 1), (1, 1), (9, 2)]:
            self.assertEqual(f([bid, reserve, -1], 128), [1, bid >= reserve] * 128)
        # A costlier equivalent candidate must restore each distinct ID.
        rules = "input x: Bool; observer r budget 1; allow r !!!!!x;"
        src = "input x: Bool; reveal !x to r; reveal !x to r;"
        _, summary = self.native_artifact(rules, src, "rollback.ll", mode="llvm")
        self.assertIn("live_before=3 live_after=3 queries=3 rewrites=0", summary)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_packed_stores_respect_run_boundaries_masks_and_overlap(self):
        prefix = "input x: Bool; input y: Bool; input spare: Bool; "
        rules = prefix + "observer r budget 2; allow r x; allow r y;"
        src = (prefix + "reveal y to r when x; " * 48 + "reveal y to r; " +
               "reveal y to r when !x; " * 49 + "reveal !y to r when x; " * 47)
        for opt in (True, False):
            path, _ = self.native_artifact(rules, src, f"runs{opt}.ll", mode="llvm", rewrite=opt)
            text = path.read_text()
            self.assertEqual(text.count("store <2 x i64>"), 48 + 49)
            self.assertEqual(text.count("store i64"), 2 * (1 + 47))
            f, _ = self.kernel(rules, src, f"runs{opt}", opt)
            for x in (0, 1):
                for y in (0, 1):
                    expected = ([x, x*y] * 48 + [1, y] + [1-x, (1-x)*y] * 49 +
                                [x, x*(1-y)] * 47)
                    self.assertEqual(f([x, y, 0], 145, alias=True, offset=1), expected)
            f([1, 0, 2], 145, code=2, alias=True, offset=1)
            f([1, 0, 0], 145, code=2, capacity=289)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_store_loops_preserve_exact_tails_and_later_inputs(self):
        prefix = "input x: Int; input y: Int; input b: Bool; "
        rules = prefix + "assume x >= 0; observer r budget 129; allow r x; allow r y; allow r b;"
        src = (prefix + "reveal x to r when b; " * 512 + "reveal y to r when !b; " * 527 +
               "reveal x == y to r; " + "reveal y to r; " * 513 + "reveal b to r; " * 511)
        count = 512 + 527 + 1 + 513 + 511
        for opt in (True, False):
            path, _ = self.native_artifact(rules, src, f"blocks{opt}.ll", mode="llvm", rewrite=opt)
            text = path.read_text()
            self.assertEqual(text.count("phi i64"), 3)
            # Three 16-slot loop bodies, tails of 0, 15 and 1, one shorter run.
            self.assertEqual(text.count("store <2 x i64>"), 3*16 + 15 + 1 + 511)
            f, _ = self.kernel(rules, src, f"blocks{opt}", opt)
            for x, y in [(0, -2**63), (2**63-1, 2**63-1), (7, 4)]:
                for b in (0, 1):
                    expected = ([b, x*b] * 512 + [1-b, y*(1-b)] * 527 +
                                [1, x == y] + [1, y] * 513 + [1, b] * 511)
                    self.assertEqual(f([x, y, b], count, alias=True, offset=3), expected)
            f([-1, 8, 1], count, code=2, alias=True)
            f([0, 8, 2], count, code=2, alias=True)
            f([0, 8, 1], count, code=2, capacity=2*count-1)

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

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_exact_sharing_schedules_guards_and_domain_before_first_use(self):
        prefix = "input x: Int; input y: Int; "
        rules = prefix + ("assume x >= 0; assume x >= 0; observer r budget 2; "
                          "allow r x; allow r y;")
        src = prefix + ("let later = x < y; reveal x >= 0 to r; "
                        "reveal x < y to r; reveal later to r; "
                        "reveal y < x to r when x < y; reveal y < x to r;")
        ir, _ = self.native_artifact(rules, src, "common.ll", mode="llvm", rewrite=False)
        text = ir.read_text()
        self.assertEqual(text.count("icmp sge i64"), 1)
        self.assertEqual(text.count("icmp slt i64"), 2)
        self.assertEqual(text.count("store i64"), 10)
        self.assertLess(text.index("icmp sge i64"), text.index("br i1 %domain"))
        self.assertLess(text.index("store i64"), text.index("icmp slt i64"))
        for opt in (True, False):
            f, _ = self.kernel(rules, src, "common" + str(opt), opt)
            for x, y in [(1, 3), (3, 1), (1, 1)]:
                a, b = x < y, y < x
                self.assertEqual(f([x, y], 5, alias=True), [1, 1, 1, a, 1, a, a, 0, 1, b])
            f([-1, 8], 5, code=2, alias=True)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_two_word_choices_keep_arm_order_and_signed_ties(self):
        prefix = "input x: Int; input y: Int; input a: Int; input b: Int; input g: Bool; "
        rules = prefix + "observer r budget 257; allow r x; allow r y; allow r a; allow r b; allow r g;"
        cases = [("<", True, "a"), (">", True, "b"), ("<=", False, "a"), (">=", False, "b")]
        src = prefix
        for op, hit_on_true, leaf in cases:
            inner = f"if x {op} y {{ a }} else {{ b }}"
            yes, no = (leaf, inner) if hit_on_true else (inner, leaf)
            src += f"reveal if g {{ {yes} }} else {{ {no} }} to r; "
        ir, _ = self.native_artifact(rules, src, "choices.ll", mode="llvm", rewrite=False)
        text = ir.read_text()
        self.assertEqual(text.count(" = select i1 "), 4)
        self.assertEqual(text.count(" = or i1 %gate"), 2)
        self.assertEqual(text.count(" = and i1 %gate"), 2)
        lo, hi = -(1 << 63), (1 << 63) - 1
        for rewrite in (False, True):
            f, _ = self.kernel(rules, src, f"choices{rewrite}", rewrite=rewrite)
            for x in (lo, 0, hi):
                for g in (0, 1):
                    for a, b in ((lo, hi), (hi, lo), (41, 41)):
                        values = [a if g or x < 0 else b, a if not g and x > 0 else b,
                                  a if not g or x <= 0 else b, a if g and x >= 0 else b]
                        self.assertEqual(f([x, 0, a, b, g], 4, alias=True, offset=1),
                                         [w for v in values for w in (1, v)])
            f([lo, hi, 1, 2, 3], 4, alias=True, code=2)
            f([lo, hi, 1, 2, 1], 4, alias=True, code=2, capacity=7)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_choice_flags_do_not_replace_shared_words_or_presence(self):
        prefix = "input g: Bool; input h: Bool; input k: Bool; input x: Int; input y: Int; "
        rules = prefix + """assume if g { h } else { k }; observer r budget 131;
            allow r g; allow r h; allow r k; allow r x; allow r y;"""
        src = prefix + """
            let checked = if g { h } else { k };
            let show = if h { g } else { k };
            let shared = if k { x } else { y };
            reveal if h { checked } else { k } to r;
            reveal if g { show } else { k } to r;
            reveal shared to r when show;
            reveal if g { shared } else { x } to r;
            reveal if h { if g { x } else { y } } else { 17 } to r;
            reveal if k { x } else { y } to r;
        """
        f, _ = self.kernel(rules, src, "shared-choice", rewrite=False)
        for g in (0, 1):
            for h in (0, 1):
                for k in (0, 1):
                    inputs = [g, h, k, -9, 33]
                    checked = h if g else k
                    if not checked:
                        f(inputs, 6, code=2, alias=True)
                        continue
                    show = g if h else k
                    shared = -9 if k else 33
                    self.assertEqual(f(inputs, 6, alias=True), [
                        1, checked if h else k, 1, show if g else k, show, shared if show else 0,
                        1, shared if g else -9, 1, (-9 if g else 33) if h else 17, 1, shared])

    def test_specialization_needs_prior_knowledge_in_every_scope(self):
        prefix = "input show: Bool; input x: Int; "
        src = prefix + "reveal x to sink when show; " * 64
        rules = prefix + "observer sink budget 4097; allow sink show; allow sink x; "
        known = rules + "knows sink show; "
        other = "observer idle budget 0; coalition both sink idle budget 4097; allow both x; "
        # Permission, the future tag and the coalition's pooled knowledge
        # cannot replace the prior knowledge of an idle observer.
        for i, policy in enumerate((rules, known + other)):
            ordinary, _ = self.native_artifact(policy, src, f"specialize-base{i}.ll", mode="llvm")
            fallback, log = self.native_artifact(policy, src, f"specialize-fallback{i}.ll",
                                                 mode="llvm", specialize=True)
            self.assertIn("specialized=0", log)
            self.assertEqual(ordinary.read_bytes(), fallback.read_bytes())
        all_known = known + other + "knows idle !show;"
        path, log = self.native_artifact(all_known, src, "specialize-all.ll", mode="llvm", specialize=True)
        self.assertIn("specialized=1 scopes=3 guard_queries=1", log)
        self.assertIn("br i1 %known", path.read_text())
        # Knowing both g and !g does not make them interchangeable slot tags.
        mixed = src.replace("when show", "when !show", 1)
        path, log = self.native_artifact(all_known, mixed, "specialize-mixed.ll", mode="llvm", specialize=True)
        self.assertIn("specialized=0", log)
        self.assertNotIn("%known", path.read_text())
        self.native_artifact(known.replace("allow sink x;", ""), src, "specialize-denied.ll",
                             mode="llvm", status=1, specialize=True)
        self.native_artifact(known, src, "specialize-bad-build", mode="build", status=2, specialize=True)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_specialization_validates_before_skipping_and_streams_overlapping_records(self):
        import runpy
        prepare = runpy.run_path(str(ROOT / "benchmarks/native.py"))["prepare"]
        for n in (16, 63, 64, 65, 256):
            prepare(self.root, "redact", n, known_guard=True)
            rules = (self.root / "redact.rpl").read_text()
            src = (self.root / "redact.ras").read_text()
            ir, log = self.native_artifact(rules, src, f"stream{n}.ll", mode="llvm", specialize=True)
            self.assertIn(f"specialized={int(n >= 64)}", log)
            if n < 64:
                continue
            self.assertIn("guard_queries=0", log)
            self.assertIn(f"queries=0 rewrites={n}", log)
            text = ir.read_text()
            self.assertNotIn("%p1 =", text.split("visible:")[0])
            self.assertIn("br i1 %disjoint", text)
            f, _ = self.kernel(rules, src, f"stream{n}", specialize=True)
            fields = [-(1 << 63)] + list(range(n - 2)) + [(1 << 63)-1]
            for show in (0, 1):
                expected = [word for value in fields for word in (show, value if show else 0)]
                self.assertEqual(f([show, *fields], n), expected)
                for offset in (0, 1, n-1):
                    self.assertEqual(f([show, *fields], n, alias=True, offset=offset), expected)
            for flag in (2, -1):
                f([flag, *fields], n, alias=True, code=2)
            f([0, *fields], n, capacity=2*n-1, code=2)
            f([0, *fields], n, no_out=True, code=2)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_specialization_uses_domain_for_derived_guard_and_validates_dead_inputs(self):
        prefix = "input x: Int; input y: Int; input v: Int; input unused: Bool; "
        rules = prefix + ("assume x == y; observer sink budget 64; knows sink y >= 0; "
                          "allow sink v; allow sink x >= 0;")
        src = prefix + "let go = x >= 0; " + "".join(
            f"reveal v >= {i} to sink when go; " for i in range(64))
        f, log = self.kernel(rules, src, "specialize-derived", specialize=True)
        self.assertIn("specialized=1", log)
        for x in (-1, 0, 1):
            for v in (-1, 7, 16):
                expected = [w for i in range(64) for w in (int(x >= 0), int(x >= 0 and v >= i))]
                self.assertEqual(f([x, x, v, 1], 64, alias=True), expected)
        f([-1, 0, 7, 0], 64, code=2)
        f([-1, -1, 7, 2], 64, code=2)
        _, log = self.native_artifact(rules.replace("assume x == y;", ""), src,
                                      "specialize-free.ll", mode="llvm", specialize=True)
        self.assertIn("specialized=0", log)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_specialization_with_mixed_payloads_and_equivalent_guard_syntax(self):
        prefix = "input g: Bool; input x: Int; input y: Int; "
        rules = prefix + ("observer r budget 4096; knows r g; knows r y; "
                          "allow r x; allow r y;")
        src = prefix + "".join(
            f"reveal {value} to r when g && ({test}); "
            for _ in range(32)
            for value, test in (("if x > y { x } else { y }", "y >= 0"), ("x == y", "0 <= y")))
        f, log = self.kernel(rules, src, "mixed-payload", specialize=True)
        self.assertIn("specialized=1", log)
        for g in (0, 1):
            for x in (-(1 << 63), 0, 3, (1 << 63)-1):
                for y in (-1, 0, 3):
                    row = [1, max(x, y), 1, int(x == y)] if g and y >= 0 else [0]*4
                    self.assertEqual(f([g, x, y], 64, alias=True), row * 32)

    @unittest.skipUnless(os.name == "posix", "requires a shell wrapper")
    def test_specialization_unknown_falls_back_and_malformed_answer_stops_build(self):
        prefix = "input show: Bool; input x: Int; "
        rules = prefix + "observer r budget 4097; knows r !show; allow r x; allow r show;"
        src = prefix + "reveal x to r when show; " * 64
        plain, _ = self.native_artifact(rules, src, "specialize-ordinary.ll", mode="llvm")
        capture, env = self.capture_last_query()
        wrapper = Path(env["RASPEL_Z3"])
        wrapper.write_text('#!/bin/sh\ncat > "$CAPTURE"\n'
                           'if grep -q "timeout 250" "$CAPTURE" && grep -q w1_ "$CAPTURE"; then\n'
                           '  cp "$CAPTURE" "$CAPTURE.guard"\n  printf "%s" "$RESULT"\nelse\n  exec "$SOLVER" "$@" < "$CAPTURE"\nfi\n')
        path, log = self.native_artifact(rules, src, "specialize-unknown.ll", mode="llvm", specialize=True,
                                         env=dict(env, RESULT="unknown"))
        self.assertIn("specialized=0", log)
        self.assertIn("w1_", Path(str(capture) + ".guard").read_text())
        self.assertEqual(plain.read_bytes(), path.read_bytes())
        self.native_artifact(rules, src, "specialize-extra.ll", mode="llvm", specialize=True, status=2,
                             env=dict(env, RESULT="unsat\nsat"))

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_record_pairs_cover_tail_masks_crossed_bounds_and_overlap(self):
        import runpy
        prepare = runpy.run_path(str(ROOT / "benchmarks/native.py"))["prepare"]
        lo, hi = -(1 << 63), (1 << 63) - 1
        # 33 crosses the optional rewrite cutoff and leaves a singleton.
        fields = [lo, hi, -10, 10, 0, 8, -20, 15] * 4 + [lo]
        for name in ("redact", "clip"):
            prepare(self.root, name, 33)
            rules = (self.root / f"{name}.rpl").read_text()
            src = (self.root / f"{name}.ras").read_text()
            for opt in (False, True):
                stem = f"records-{name}-{opt}"
                path, _ = self.native_artifact(rules, src, stem + ".ll", mode="llvm", rewrite=opt)
                text = path.read_text()
                self.assertEqual(text.count(" = load <2 x i64>"), 16)
                self.assertLess(text.rindex(" = load <2 x i64>"), text.index("store <4 x i64>"))
                f, _ = self.kernel(rules, src, stem, rewrite=opt)
                for offset in (0, 3, 31):
                    if name == "redact":
                        for show in (0, 1):
                            self.assertEqual(f([show, *fields], 33, alias=True, offset=offset),
                                             [w for x in fields for w in (show, x if show else 0)])
                        f([2, *fields], 33, alias=True, offset=offset, code=2)
                    else:
                        for a, b in ((-10, 10), (lo, hi), (hi, hi), (lo, lo)):
                            self.assertEqual(f([a, b, *fields], 33, alias=True, offset=offset),
                                             [w for x in fields for w in (1, min(b, max(a, x)))])
                        f([10, -10, *fields], 33, alias=True, offset=offset, code=2)
            if name == "clip":
                unrestricted = rules.replace("assume lo <= hi;", "")
                f, _ = self.kernel(unrestricted, src, "crossed-bounds", rewrite=False)
                self.assertEqual(f([10, -10, *fields], 33), [w for x in fields for w in (1, 10 if x < 10 else -10)])
                changed = src.replace("x32 > hi", "x32 < hi")
            else:
                changed = src.replace("x32 to sink when show", "x32 to sink when !show")
            path, _ = self.native_artifact(rules, changed, name + "-mixed.ll", mode="llvm", rewrite=False)
            self.assertNotIn("%packed", path.read_text())

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_outlined_choices_validate_before_snapshot_and_preserve_overlap(self):
        xs = [f"x{i}" for i in range(49)]
        inputs = "".join(f"input {x}: Int; " for x in ["a", "b", *xs])
        # The unused Boolean is still checked. The limit is used only
        # for admission. Neither belongs to the output snapshot.
        rules = ("input spare: Bool; input limit: Int; " + inputs
                 + "assume x0 <= limit; observer r budget 3200; "
                 + "".join(f"allow r {x}; " for x in ["a", "b", *xs]))

        def chain(i, independent=False):
            value = "a"
            for j in reversed(range(16)):
                leaf = "b" if j % 2 else "a"
                left = i if independent else i + j % 2
                value = f"if x{left} >= x{i+j+2} {{ {value} }} else {{ {leaf} }}"
            return value

        src = inputs + "".join(f"reveal {chain(i)} to r; " for i in range(32))
        ir, _ = self.native_artifact(rules, src, "outline.ll", mode="llvm", rewrite=False)
        text = ir.read_text()
        self.assertEqual(text.count("define internal fastcc void @choice"), 32)
        self.assertLess(text.index("br i1 %domain"), text.index("%snapshot = alloca i64, i64 51,"))
        self.assertEqual(text.count(" = load i64, ptr %saved"), 32 * 20)
        f, _ = self.kernel(rules, src, "outline", rewrite=False)
        lo, hi = -(1 << 63), (1 << 63) - 1
        for values in ([lo, hi, 0, -1] * 12 + [hi], [0] * 49, list(range(49, 0, -1))):
            expected = []
            for i in range(32):
                first = next((j for j in range(16) if values[i+j%2] < values[i+j+2]), 16)
                expected.extend([1, hi if first % 2 else lo])
            for offset in (0, 1, 11):
                self.assertEqual(f([1, hi, lo, hi, *values], 32, alias=True, offset=offset), expected)
        for spare, limit in ((2, hi), (1, -1)):
            f([spare, limit, lo, hi] + [0] * 49, 32, alias=True, code=2)

        # Keep the ordinary schedule for guards and both extremes of sharing.
        guarded = src.rstrip()[:-1] + " when x0 >= x1;"
        shared = inputs + f"let common = {chain(0)}; " + "".join(
            f"reveal if x0 < x{i} {{ common }} else {{ b }} to r; " for i in range(16, 48))
        independent = inputs + "".join(f"reveal {chain(i, True)} to r; " for i in range(32))
        for name, program in (("guarded", guarded), ("shared", shared), ("independent", independent)):
            path, _ = self.native_artifact(rules, program, f"outline-{name}.ll", mode="llvm", rewrite=False)
            self.assertNotIn("%snapshot", path.read_text())

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_choice_benchmark_can_decide_at_every_depth(self):
        import runpy
        bench = runpy.run_path(str(ROOT / "benchmarks/native.py"))
        bench["prepare"](self.root, "choices", 64)
        rules = (self.root / "choices.rpl").read_text()
        for mode in ("direct", "selector"):
            source = (self.root / f"choices_{mode}.ras").read_text()
            ir, _ = self.native_artifact(rules, source, f"choices-{mode}.ll", mode="llvm", rewrite=False)
            self.assertEqual(ir.read_text().count("define internal fastcc void @choice"), 64)
            f, _ = self.kernel(rules, source, f"choices-{mode}", rewrite=False)
            for slot in range(64):
                # Make every comparison fail, then turn the first
                # failures into ties one at a time. Each step flips
                # the result until a wins by default at depth 30.
                xs = [1] * 126
                start = 5 * slot
                xs[start % 126] = xs[(start + 1) % 126] = 0
                for depth in range(31):
                    result = f([0, 1, *xs], 64, alias=True)
                    self.assertEqual(result[2*slot:2*slot+2], [1, depth % 2], (mode, slot, depth))
                    if depth < 30:
                        xs[(start + 2 + depth) % 126] = 0

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_long_choice_chain_feeds_threshold_loop_and_later_output(self):
        prefix = "input x: Int; input y: Int; input g: Bool; "
        rules = prefix + "observer r budget 129; allow r x; allow r y; allow r g;"
        src = prefix + "let v0 = if g { x } else { x }; "
        for i in range(1, 513):
            leaf = "y" if i % 2 else "x"
            src += f"let v{i} = if x >= {i} {{ {leaf} }} else {{ v{i-1} }}; "
        src += "".join(f"reveal v512 >= {i} to r; " for i in range(64))
        src += "reveal if g { v512 } else { x } to r;"
        ir, _ = self.native_artifact(rules, src, "choice-loop.ll", mode="llvm", rewrite=False)
        text = ir.read_text()
        self.assertIn("bands0:", text)
        self.assertEqual(text.count(" = select i1 "), 3)
        f, _ = self.kernel(rules, src, "choice-loop", rewrite=False)
        for x in [-1, 0, 17, 63, 511, 512, (1 << 63) - 1]:
            for g in (0, 1):
                selected = x
                for i in range(1, 513):
                    if x >= i:
                        selected = 7 if i % 2 else x
                expected = [w for i in range(64) for w in (1, selected >= i)]
                self.assertEqual(f([x, 7, g], 65, alias=True), expected + [1, selected if g else x])

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_threshold_loops_reuse_values_and_preserve_boundaries(self):
        prefix = "input x: Int; input y: Int; input b: Bool; "
        policy = prefix + ("assume x <= y; observer r budget 129; "
                           "allow r x; allow r y; allow r b;")
        top = (1 << 63) - 1
        src = prefix + "let v = if b { x } else { y }; reveal b to r; "
        src += "".join(f"reveal v >= {i} to r; " for i in range(65))
        # Reuse a comparison from the loop as a guard and repeat an
        # identical slot enough times to require the separate store loop.
        src += "reveal x to r when v >= 13; " + "reveal b to r; " * 512
        src += "".join(f"reveal y < {i} to r; " for i in range(top - 63, top + 1))
        src += "reveal !(v >= 13) to r; reveal y < 9223372036854775807 to r;"
        for opt in (False, True):
            ir, _ = self.native_artifact(policy, src, f"sweep{opt}.ll", mode="llvm", rewrite=opt)
            text = ir.read_text()
            self.assertEqual(text.count("!llvm.loop !"), 2)
            self.assertIn("fill67:", text)
            kernel, _ = self.kernel(policy, src, f"sweep{opt}", opt)
            for x, y in [(-(1 << 63), 0), (0, 12), (13, 64), (63, top - 63),
                         (64, top - 1), (top, top)]:
                for b in (0, 1):
                    v = x if b else y
                    expected = [1, b] + [w for i in range(65) for w in (1, v >= i)]
                    expected += [v >= 13, x if v >= 13 else 0] + [1, b] * 512
                    expected += [w for i in range(top - 63, top + 1) for w in (1, y < i)]
                    expected += [1, v < 13, 1, y < top]
                    self.assertEqual(kernel([x, y, b], 645, alias=True, offset=3), expected)
            kernel([3, 2, 0], 645, code=2, alias=True)
            kernel([1, 2, 2], 645, code=2)
            kernel([1, 2, 1], 645, code=2, capacity=1289)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_identical_store_run_stops_before_a_threshold_loop(self):
        prefix = "input x: Int; "
        rules = prefix + "observer r budget 64; allow r x;"
        # The last repeated slot has the same typed value as the first
        # comparison. Its store must not consume part of the following loop.
        src = prefix + "reveal x > 1 to r; " * 48
        src += "".join(f"reveal x > {i} to r; " for i in range(1, 65))
        src += "".join(f"reveal x <= {i} to r; " for i in range(1, 97))
        f, _ = self.kernel(rules, src, "adjacent", rewrite=False)
        for x in (0, 1, 2, 32, 33, 64, 96, 97):
            expected = [1, x > 1] * 48
            expected += [v for i in range(1, 65) for v in (1, x > i)]
            expected += [v for i in range(1, 97) for v in (1, x <= i)]
            self.assertEqual(f([x], 208, alias=True), expected)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_mirrored_thresholds_preserve_strictness_ties_and_limits(self):
        prefix = "input x: Int; "
        rules = prefix + "observer r budget 64; allow r x;"
        top = (1 << 63) - 1
        cuts = range(top - 64, top + 1)
        pairs = [(">", "<"), (">=", "<="), ("<", ">"), ("<=", ">=")]
        parts = []
        for op, reverse in pairs:
            for k in cuts:
                test = f"x {op} {k}" if k % 2 else f"{k} {reverse} x"
                parts.append(f"reveal {test} to r; ")
        src = prefix + "".join(parts)
        ir, _ = self.native_artifact(rules, src, "mirrors.ll", mode="llvm", rewrite=False)
        self.assertEqual(ir.read_text().count("!llvm.loop !"), 4)
        f, _ = self.kernel(rules, src, "mirrors", rewrite=False)
        for x in (-(1 << 63), 0, top - 65, top - 64, top - 32, top - 1, top):
            answers = [v for op in (int.__gt__, int.__ge__, int.__lt__, int.__le__)
                       for k in cuts for v in (1, op(x, k))]
            self.assertEqual(f([x], 260, alias=True), answers)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_mirrored_permissions_and_choices_share_one_proof_across_search_limit(self):
        prefix = "input x: Int; input p: Int; "
        rules = prefix + "observer r budget 9; "
        src = prefix
        for k in range(1, 258):
            fact = f"x >= {k}" if k % 2 else f"{k} <= x"
            a = f"{k} <= x" if k % 2 else f"x >= {k}"
            rules += f"allow r {fact}; "
            src += f"reveal if x >= p {{ p >= {k} || {a} }} else {{ x >= {k} && {k} <= p }} to r; "
        f, log = self.kernel(rules, src, "mirrored-permissions")
        self.assertIn("queries=1 rewrites=257", log)
        for x in (-1, 0, 1, 63, 64, 255, 256, 257, 1 << 62):
            for pivot in (0, x, 300):
                expected = [w for k in range(1, 258) for w in (1, x >= k)]
                self.assertEqual(f([x, pivot], 257, alias=True), expected)
        # The last permission can distinguish x=256 from x=257. Earlier
        # permissions already contain the cut at 256, so moving the last
        # cut down one must invalidate authority.
        changed = rules.replace("allow r x >= 257;", "allow r 256 <= x;")
        self.assertIn("DENY r | authority", self.invoke(changed, src, 1))

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_threshold_loops_descend_without_crossing_a_turn_or_mask(self):
        prefix = "input x: Int; input y: Int; "
        policy = prefix + "observer r budget 128; allow r x; allow r y;"
        top = (1 << 63) - 1
        # The first three cuts turn around at 64. The descending loop
        # starts there, leaves a scalar tail at 0 and reuses a flag later.
        a = [62, 63] + list(range(64, -1, -1))
        b = list(range(top, top - 96, -1))
        source = prefix + "".join(f"reveal {k} < x to r; " for k in a)
        source += "reveal y to r when x > 33; "
        source += "".join(f"reveal y <= {k} to r; " for k in b)
        ir, _ = self.native_artifact(policy, source, "descending.ll", mode="llvm", rewrite=False)
        self.assertEqual(ir.read_text().count("!llvm.loop !"), 2)
        self.assertIn("bands2:", ir.read_text())
        f, _ = self.kernel(policy, source, "descending", rewrite=False)
        for x in (-(1 << 63), 0, 1, 31, 33, 34, 63, 64, 65, top):
            for y in (0, top - 96, top - 64, top - 1, top):
                words = [w for k in a for w in (1, x > k)]
                words += [x > 33, y if x > 33 else 0]
                words += [w for k in b for w in (1, y <= k)]
                self.assertEqual(f([x, y], len(a) + len(b) + 1, alias=True), words)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_strided_native_runs_keep_gaps_tails_and_signed_boundaries(self):
        prefix = "input x: Int; input y: Int; "
        rules = prefix + "observer r budget 128; allow r x; allow r y;"
        top = (1 << 63) - 1
        # Step changes from three to five at 6. The final rising cut is
        # scalar. The descending block starts at MAX and ends near zero.
        rising = [0, 3] + [6 + 5 * i for i in range(65)]
        falling = [top - (top // 64) * i for i in range(65)]
        src = prefix + "".join(f"reveal {k} <= x to r; " for k in rising)
        src += "reveal y to r when x >= 166; "
        src += "".join(f"reveal y < {k} to r; " for k in falling)
        ir, _ = self.native_artifact(rules, src, "strides.ll", mode="llvm", rewrite=False)
        self.assertEqual(ir.read_text().count("!llvm.loop !"), 2)
        self.assertIn("bands2:", ir.read_text())
        for optimized in (False, True):
            f, _ = self.kernel(rules, src, f"strides{optimized}", rewrite=optimized)
            for i in range(65):
                for delta in (-1, 0, 1):
                    x = rising[2 + i] + delta
                    y = min(top, falling[i] + delta)
                    words = [w for k in rising for w in (1, x >= k)]
                    words += [x >= 166, y if x >= 166 else 0]
                    words += [w for k in falling for w in (1, y < k)]
                    self.assertEqual(f([x, y], 133, alias=True), words)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_translated_blocks_verify_each_lane(self):
        prefix = "input x: Int; "
        rules = prefix + "observer r budget 8; allow r x;"
        # Unsorted lanes and repeated cuts. The third block differs
        # only in its final lane, so the loop must stop after two.
        first = [(i % 7) * 11 + i % 2 for i in range(32)]
        cuts = [k + offset for offset in (400, 200, 0) for k in first]
        cuts[-1] += 1
        src = prefix + "".join(f"reveal x >= {k} to r; " for k in cuts)
        ir, _ = self.native_artifact(rules, src, "translated.ll", mode="llvm", rewrite=False)
        self.assertIn("bands0:", ir.read_text())
        self.assertIn("icmp eq i64 %next0, 64", ir.read_text())
        for optimized in (False, True):
            f, _ = self.kernel(rules, src, f"translated{optimized}", rewrite=optimized)
            for x in {k + d for k in cuts for d in (-1, 0)}:
                expected = [w for k in cuts for w in (1, x >= k)]
                self.assertEqual(f([x], len(cuts), alias=True), expected)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_irregular_tables_keep_cut_values_and_masked_reuse(self):
        prefix = "input x: Int; input ok: Bool; "
        rules = prefix + "assume ok; observer r budget 64; allow r x;"
        top = (1 << 63) - 1
        limits = [255, 256, 65535, 65536, (1 << 32) - 1, 1 << 32, top]
        groups = [[(i * 97) % 251 for i in range(127)] + [k] for k in limits]
        # One outlying literal in the last lane determines each table's
        # width. The last comparison is also needed as a later guard.
        src = prefix
        for cuts in groups:
            src += "".join(f"reveal {k} <= x to r; " for k in cuts)
            src += f"reveal x to r when x >= {cuts[-1]}; "
        ir, _ = self.native_artifact(rules, src, "tables.ll", mode="llvm", rewrite=False)
        text = ir.read_text()
        for i, bits in enumerate((8, 16, 16, 32, 32, 64, 64)):
            self.assertIn(f"@cuts{129*i} = private unnamed_addr constant [128 x i{bits}]", text)
        for optimized in (False, True):
            f, _ = self.kernel(rules, src, f"tables{optimized}", rewrite=optimized)
            n = 129 * len(groups)
            f([top, 0], n, code=2, alias=True)
            for x in [-(1 << 63), -1, 0, 97, 250, *limits, *(k - 1 for k in limits)]:
                words = []
                for cuts in groups:
                    words.extend(w for k in cuts for w in (1, x >= k))
                    words.extend((x >= cuts[-1], x if x >= cuts[-1] else 0))
                self.assertEqual(f([x, 1], n, alias=True), words)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_tables_preserve_short_ties_and_skip_packed_stores(self):
        prefix = "input x: Int; "
        policy = prefix + "observer r budget 64; allow r x;"
        left = [i * 20 + i % 17 for i in range(131)]
        right = [5000 + i * 20 + i % 17 for i in range(129)]
        # A pair across a block boundary and 47 equal entries within
        # the same table. Only the following 48 copies merit packing.
        left[32] = left[31]
        left[52:99] = [left[52]] * 47
        right[127] = right[126]
        cuts = left + [4000] * 48 + right
        src = prefix + "".join(f"reveal x >= {k} to r; " for k in cuts)
        ir, _ = self.native_artifact(policy, src, "ties.ll", mode="llvm", rewrite=False)
        text = ir.read_text()
        self.assertIn("@cuts0 = private unnamed_addr constant [128 x i16]", text)
        self.assertIn("%slot131 = insertelement", text)
        self.assertIn("@cuts179 = private unnamed_addr constant [128 x i16]", text)
        for rewrite in (False, True):
            f, _ = self.kernel(policy, src, f"ties{rewrite}", rewrite=rewrite)
            for x in {k + d for k in cuts for d in (-1, 0)}:
                expected = [word for k in cuts for word in (1, x >= k)]
                self.assertEqual(f([x], len(cuts), alias=True), expected)

    def test_native_repeated_cuts_do_not_consume_following_tables(self):
        prefix = "input x: Int; "
        policy = prefix + "observer r budget 64; allow r x;"
        # A counted store loop precedes a table whose last two cuts tie.
        cuts = [1] * 512 + [5*i + i % 3 for i in range(127)]
        cuts.append(cuts[-1])
        src = prefix + "".join(f"reveal x < {k} to r; " for k in cuts)
        ir, _ = self.native_artifact(policy, src, "long-tie.ll", mode="llvm", rewrite=False)
        self.assertIn("fill0:", ir.read_text())
        self.assertIn("@cuts512 = private unnamed_addr constant [128 x i16]", ir.read_text())

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_guarded_loop_spans_exact_and_conditional_rewrite_boundaries(self):
        prefix = "input x: Int; input b: Bool; "
        cuts = [41 * (i + 1) + i % 17 for i in range(128)]
        permissions = "".join(f"allow r x >= {k}; " for k in cuts)
        src = prefix + "".join(f"reveal x >= {k} to r when b; " for k in cuts)
        for exact in (False, True):
            # With the assumption, each direct test is already false on
            # absent worlds. Without it, every substitution needs a mask.
            assumption = "assume b || x < 0; " if exact else ""
            rules = prefix + assumption + "observer r budget 8; " + permissions + "allow r b;"
            ir, log = self.native_artifact(rules, src, f"proof{exact}.ll", mode="llvm")
            self.assertIn("queries=64 rewrites=32", log)
            self.assertIn("bands0:", ir.read_text())
            self.assertEqual(ir.read_text().count("!llvm.loop !"), 1)
            f, _ = self.kernel(rules, src, f"proof{exact}")
            for k in cuts + [-1, 0, (1 << 63) - 1]:
                for x in (k - 1, k):
                    self.assertEqual(f([x, 1], 128, alias=True),
                                     [w for cut in cuts for w in (1, x >= cut)])
                    if exact and x >= 0:
                        f([x, 0], 128, code=2, alias=True)
                    else:
                        self.assertEqual(f([x, 0], 128, alias=True), [0] * 256)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_guarded_threshold_loops_preserve_tags_and_zero_absent_words(self):
        prefix = "input x: Int; input y: Int; input b: Bool; "
        policy = prefix + "assume x <= y; observer r budget 129; allow r x; allow r y; allow r b;"
        a = [41 * i + i % 17 for i in range(171)]
        c = [(i * 71) % 239 for i in range(129)]
        src = prefix + "let g = b && y >= 1; let z = if b { x } else { y }; "
        src += "".join(f"reveal {k} <= z to r when g; " for k in a)
        src += "".join(f"reveal z >= {k} to r when !g; " for k in c)
        src += "reveal x to r when z >= 0; reveal z >= 0 to r;"
        ir, _ = self.native_artifact(policy, src, "tags.ll", mode="llvm", rewrite=False)
        text = ir.read_text()
        self.assertIn("bands0:", text)
        self.assertIn("bands171:", text)
        self.assertIn("@cuts171 = private", text)
        for start in (0, 171):
            self.assertEqual(text.count(f"%active{start} = trunc i64"), 1)
        self.assertIn("%enabled0 = and i1 %flag0, %active0", text)
        self.assertIn("%val0 = zext i1 %enabled0 to i64", text)
        self.assertIn("%guarded171 = select i1 %active171", text)
        self.assertIn("%val171 = zext i1 %flag171 to i64", text)
        for rewrite in (False, True):
            f, _ = self.kernel(policy, src, f"tags{rewrite}", rewrite=rewrite)
            for k in a + c + [-(1 << 63), -1, (1 << 63) - 1]:
                for b in (0, 1):
                    x, y = max(-(1 << 63), k - 1), k
                    g, z = b and y >= 1, x if b else y
                    words = [w for cut in a for w in (g, g and z >= cut)]
                    words.extend(w for cut in c for w in (not g, not g and z >= cut))
                    words.extend((z >= 0, x if z >= 0 else 0, 1, z >= 0))
                    self.assertEqual(f([x, y, b], 302, alias=True, offset=1), words)
            f([3, 2, 1], 302, code=2, alias=True)
            f([2, 3, 2], 302, code=2, alias=True)
            f([2, 3, 1], 302, code=2, capacity=603, alias=True)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_guarded_tables_mask_only_the_local_comparison_input(self):
        prefix = "input x: Int; input b: Bool; "
        policy = prefix + "observer r budget 65; allow r x; allow r b;"
        top = (1 << 63) - 1
        # The last cut of each complete table determines its width.
        # A full-width scalar tail and the final release reuse the original x.
        cases = [
            (">=", int.__ge__, 8, 255, -1),
            ("<", int.__lt__, 16, 65535, top),
            (">", int.__gt__, 32, (1 << 32) - 1, -1),
            ("<=", int.__le__, 8, 255, top),
            (">=", int.__ge__, 64, 1 << 32, None),
            ("<=", int.__le__, 64, top, None),
        ]
        groups = [[i * 97 % 251 for i in range(127)] + [limit, top]
                  for _, _, _, limit, _ in cases]
        src = prefix + "".join(f"reveal x {op} {k} to r when !b; "
                               for (op, *_), cuts in zip(cases, groups) for k in cuts)
        src += "reveal x to r;"
        ir, _ = self.native_artifact(policy, src, "masked-tables.ll", mode="llvm", rewrite=False)
        text = ir.read_text()
        for i, (_, _, bits, _, absent) in enumerate(cases):
            start = 129 * i
            self.assertIn(f"@cuts{start} = private unnamed_addr constant [128 x i{bits}]", text)
            if absent is None:
                self.assertNotIn(f"%guarded{start} =", text)
                self.assertIn(f"%enabled{start} = and i1 %flag{start}, %active{start}", text)
            else:
                select = f"%guarded{start} = select i1 %active{start}, i64 %r0, i64 {absent}"
                self.assertLess(text.index(select), text.index(f"\nbands{start}:"))
                self.assertEqual(text.count(f"i64 %guarded{start}, %cut"), 32)
        slots = 129 * len(groups) + 1
        f, _ = self.kernel(policy, src, "masked-tables", rewrite=False)
        for x in [-(1 << 63), -1, 0, 1, 97, 254, 255, 256, 65535,
                  (1 << 32) - 1, 1 << 32, top - 1, top]:
            for b in (0, 1):
                words = [w for (_, compare, *_), cuts in zip(cases, groups)
                         for k in cuts for w in (not b, not b and compare(x, k))]
                self.assertEqual(f([x, b], slots, alias=True, offset=1), words + [1, x])
        f([0, 2], slots, code=2, alias=True)
        f([0, 1], slots, code=2, capacity=2 * slots - 1, alias=True)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_periodic_runs_keep_direction_ties_and_scalar_tails(self):
        prefix = "input x: Int; input y: Int; "
        policy = prefix + "observer r budget 128; allow r x; allow r y;"
        top = (1 << 63) - 1
        # Both spans have a partial last block. The first has a tie
        # in each period. The second starts at the signed maximum.
        a = [17 * (i // 17) + max(0, i % 17 - 1) for i in range(171)]
        b = [top - 41*i - i%31 for i in range(158)]
        src = prefix + "".join(f"reveal {k} <= x to r; " for k in a)
        src += f"reveal y to r when x >= {a[-1]}; "
        src += "".join(f"reveal y < {k} to r; " for k in b)
        ir, _ = self.native_artifact(policy, src, "periodic.ll", mode="llvm", rewrite=False)
        text = ir.read_text()
        self.assertNotIn("@cuts", text)
        for start, width, length in ((0, 17, 170), (172, 31, 155)):
            self.assertIn(f"%next{start} = add i64 %i{start}, {width}", text)
            self.assertIn(f"icmp eq i64 %next{start}, {length}", text)
        for rewrite in (False, True):
            f, _ = self.kernel(policy, src, f"periodic{rewrite}", rewrite=rewrite)
            for i in range(len(a)):
                for d in (-1, 0, 1):
                    x, y = a[i] + d, min(top, b[i % len(b)] + d)
                    words = [w for k in a for w in (1, x >= k)]
                    words.extend((x >= a[-1], y if x >= a[-1] else 0))
                    words.extend(w for k in b for w in (1, y < k))
                    self.assertEqual(f([x, y], 330, alias=True), words)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_short_periodic_spans_use_loops_without_short_literal_tables(self):
        prefix = "input x: Int; input b: Bool; "
        rules = prefix + "observer r budget 65; allow r x; allow r b;"
        cuts = [41 * i + i % 17 for i in range(127)]
        # The first span leaves a scalar tail. The second has a
        # different guard and exactly seven blocks in reverse order.
        a, b = cuts[:64], cuts[118::-1]
        src = prefix + "".join(f"reveal x >= {k} to r when b; " for k in a)
        src += "".join(f"reveal x >= {k} to r when !b; " for k in b)
        ir, _ = self.native_artifact(rules, src, "short.ll", mode="llvm", rewrite=False)
        text = ir.read_text()
        self.assertNotIn("@cuts", text)
        self.assertIn("%val0 = select i1 %flag0, i64 %r1, i64 0", text)
        self.assertNotIn("%active0 = trunc", text)
        self.assertIn("%enabled64 = and i1 %flag64, %active64", text)
        for start, length in ((0, 51), (64, 119)):
            self.assertIn(f"%next{start} = add i64 %i{start}, 17", text)
            self.assertIn(f"icmp eq i64 %next{start}, {length}", text)
        f, _ = self.kernel(rules, src, "short", rewrite=False)
        for k in cuts:
            for x in (k - 1, k):
                for tag in (0, 1):
                    words = [v for n in a for v in (tag, tag and x >= n)]
                    words.extend(v for n in b for v in (not tag, not tag and x >= n))
                    self.assertEqual(f([x, tag], len(a) + len(b), alias=True), words)

        # A changed final cut breaks the translation even in the tail.
        for span in (cuts[:63], cuts[:-1] + [cuts[-1] + 1]):
            src = prefix + "".join(f"reveal x >= {k} to r; " for k in span)
            ir, _ = self.native_artifact(rules, src, f"scalar{len(span)}.ll",
                                         mode="llvm", rewrite=False)
            self.assertNotIn("!llvm.loop", ir.read_text())
            self.assertNotIn("@cuts", ir.read_text())

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_native_long_period_tables_keep_masks_tails_and_later_uses(self):
        prefix = "input x: Int; input b: Bool; "
        policy = prefix + "observer r budget 65; allow r x; allow r b;"
        # Period 48 would leave 47 and 32 scalar comparisons respectively.
        # The first table leaves a single tail slot before the guard changes.
        a = [65535 - 69 * i - i % 48 for i in range(191)]
        b = [255 - i - i % 48 for i in range(176)]
        src = prefix + "".join(f"reveal {k} <= x to r when b; " for k in a)
        src += "".join(f"reveal x < {k} to r when !b; " for k in b)
        src += f"reveal x to r when x >= {a[189]}; "
        ir, _ = self.native_artifact(policy, src, "long-table.ll", mode="llvm", rewrite=False)
        text = ir.read_text()
        for start, width, length, bits in ((0, 19, 190, 16), (191, 22, 176, 8)):
            self.assertIn(f"@cuts{start} = private unnamed_addr constant [{length} x i{bits}]", text)
            self.assertIn(f"%next{start} = add i64 %i{start}, {width}", text)
            self.assertIn(f"icmp eq i64 %next{start}, {length}", text)
        slots = len(a) + len(b) + 1
        f, _ = self.kernel(policy, src, "long-table", rewrite=False)
        for x in {k + d for k in a + b for d in (-1, 0)} | {-(1 << 63), (1 << 63) - 1}:
            for g in (0, 1):
                words = [w for k in a for w in (g, g and x >= k)]
                words.extend(w for k in b for w in (1 - g, not g and x < k))
                words.extend((x >= a[189], x if x >= a[189] else 0))
                self.assertEqual(f([x, g], slots, alias=True, offset=1), words)
        f([0, 2], slots, alias=True, code=2)
        f([0, 1], slots, capacity=2 * slots - 1, code=2, alias=True)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_full_period_precedes_local_threshold_fragments(self):
        prefix = "input x: Int; input pivot: Int; "
        policy = prefix + "observer r budget 128; allow r x; allow r pivot;"
        # A local 32-lane loop fits part of the first span. One loop of
        # width 41 covers three full periods and leaves six scalar slots.
        top = (1 << 63) - 1
        a = [top - i * 41 - i % 41 for i in range(129)]
        b = [i * 64 + i % 64 for i in range(128)]
        src = prefix + "".join(f"reveal {k} <= x to r when x >= pivot; " for k in a)
        src += "".join(f"reveal x < {k} to r; " for k in b)
        ir, _ = self.native_artifact(policy, src, "full-period.ll", mode="llvm", rewrite=False)
        text = ir.read_text()
        self.assertEqual(text.count("!llvm.loop !"), 2)
        for start, width, length in ((0, 41, 123), (129, 64, 128)):
            self.assertIn(f"%next{start} = add i64 %i{start}, {width}", text)
            self.assertIn(f"icmp eq i64 %next{start}, {length}", text)
        f, _ = self.kernel(policy, src, "full-period", rewrite=False)
        for k in a + b:
            for x in (k - 1, k):
                for pivot in (x, top):
                    g = x >= pivot
                    expected = [word for n in a for word in (g, g and x >= n)]
                    expected.extend(word for n in b for word in (1, x < n))
                    self.assertEqual(f([x, pivot], 257, alias=True, offset=1), expected)
        # Even a mismatch in the final partial block invalidates the full match.
        changed = src.replace(f"{a[-1]} <= x", f"{a[-1] - 1} <= x")
        ir, _ = self.native_artifact(policy, changed, "broken-period.ll", mode="llvm", rewrite=False)
        self.assertNotIn("%next0 = add i64 %i0, 41", ir.read_text())

    def test_native_irregular_tables_share_a_source_with_translated_blocks(self):
        prefix = "input x: Int; "
        policy = prefix + "observer r budget 10; allow r x;"
        a = [i * 7 + i % 3 for i in range(129)]
        b = list(range(2000, 2064))
        c = [3000 + i * 7 + i % 5 for i in range(131)]

        def program(cuts):
            return prefix + "".join(f"reveal x < {k} to r; " for k in cuts)

        # Periods 3 and 5 both qualify for narrower translated loops.
        ir, _ = self.native_artifact(policy, program(a + b + c), "regular.ll",
                                     mode="llvm", rewrite=False)
        self.assertNotIn("@cuts", ir.read_text())
        self.assertEqual(ir.read_text().count("!llvm.loop !"), 3)
        # Break the final complete block on one side and the scalar
        # tail on the other. Both must fall back to their exact tables.
        a[125] += 1
        c[-1] += 1
        ir, _ = self.native_artifact(policy, program(a + b + c), "mixed.ll",
                                     mode="llvm", rewrite=False)
        text = ir.read_text()
        self.assertIn("@cuts0 = private", text)
        self.assertIn("bands129:", text)
        self.assertIn("@cuts193 = private", text)
        self.assertEqual(text.count("!llvm.loop !"), 3)

    def test_threshold_run_does_not_infer_a_missing_cut(self):
        prefix = "input x: Int; "
        rules = prefix + "observer r budget 7; allow r x;"
        # A single off-grid value splits the sequence into two short
        # fragments. The symbolic policy must also keep gaps intact.
        cuts = list(range(0, 480, 5))
        cuts[47] += 1
        src = prefix + "".join(f"reveal x >= {k} to r; " for k in cuts)
        ir, _ = self.native_artifact(rules, src, "off-grid.ll", mode="llvm", rewrite=False)
        self.assertNotIn("!llvm.loop", ir.read_text())
        gap = rules + " assume x >= 235 && x < 240; preserve r x >= 236;"
        self.assertIn("DENY r | preserve", self.invoke(gap, src, 1))
        self.invoke(gap, src.replace("x >= 236", "x >= 235"))

    def test_native_threshold_loops_stop_at_changes_in_semantics(self):
        prefix = "input x: Int; input y: Int; input b: Bool; "
        rules = prefix + "observer r budget 129; allow r x; allow r y; allow r b;"
        parts = [f"reveal x > {i} to r; " for i in range(64)]
        for n, middle in enumerate(("x > 33 to r", "x >= 32 to r", "y > 32 to r",
                                    "x > 32 to r when b", "x > y to r")):
            src = prefix + "".join(parts[:32] + [f"reveal {middle}; "] + parts[33:])
            ir, _ = self.native_artifact(rules, src, f"break{n}.ll", mode="llvm", rewrite=False)
            self.assertNotIn("!llvm.loop", ir.read_text())

    @unittest.skipUnless(os.name == "posix", "requires a shell wrapper")
    def test_ordered_choice_checks_bound_strictness_direction_and_both_arms(self):
        capture, env = self.capture_last_query()
        prefix = "input x: Int; input y: Int; input k: Int; input z: Int; "
        policy = prefix + "observer r budget 1; allow r x >= k;"
        expr = "if x >= y { k <= y || x >= k } else { x >= k && k <= y }"
        for math in (False, True):
            self.invoke(policy, prefix + f"reveal {expr} to r;", env=env, math=math)
            self.assertIn("(assert false)", capture.read_text())
            bad = [expr.replace("k <= y", "k < y").replace("x >= y", "x > y"),
                   expr.replace("k <= y", "z <= y"),
                   expr.replace("x >= y", "x <= y"),
                   expr.replace("&& k <= y", "&& k <= z"),
                   expr.replace("x >= y", "x >= z")]
            for other in bad:
                result = self.invoke(policy, prefix + f"reveal {other} to r;", 1, math=math)
                self.assertIn("DENY r | authority", result)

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
    def test_native_search_prioritizes_matching_facts_before_truncating(self):
        prefix = "input x: Int; input pivot: Int; "
        rules = prefix + "observer r budget 6; "
        facts = [f"allow r x >= {i}; " for i in range(1, 33)]
        src = prefix + "".join(
            f"reveal if x >= pivot {{ pivot >= {i} || x >= {i} }} "
            f"else {{ pivot >= {i} && x >= {i} }} to r; " for i in range(1, 33))
        for index, order in enumerate((facts, reversed(facts))):
            policy = rules + "".join(order)
            ir, log = self.native_artifact(policy, src, f"wide{index}.ll", mode="llvm")
            self.assertIn("queries=1 rewrites=32", log)
            self.assertNotIn("%r1 = load", ir.read_text())
            f, _ = self.kernel(policy, src, f"wide{index}")
            for x in range(34):
                expected = [v for i in range(1, 33) for v in (1, x >= i)]
                for pivot in (0, x, 34):
                    self.assertEqual(f([x, pivot], 32, alias=True), expected)

        # A late local permission is still only a candidate. These answers
        # have opposite polarity, even though they partition inputs alike.
        reverse = prefix + "reveal !(x >= 32) to r;"
        f, log = self.kernel(rules + "".join(facts), reverse, "late-opposite")
        self.assertIn("rewrites=0", log)
        for x in (31, 32):
            self.assertEqual(f([x, 0], 1), [1, x < 32])

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_guarded_choice_proof_preserves_independent_masks(self):
        prefix = "input x: Int; input p: Int; input b: Bool; "
        rules = prefix + "observer r budget 129; allow r x; allow r p; allow r b;"
        parts = [f"reveal if x >= p {{ p >= {i} || x >= {i} }} "
                 f"else {{ p >= {i} && x >= {i} }} to r when " +
                 ("b; " if i < 128 else "!b; ") for i in range(260)]
        src = prefix + "".join(parts)
        capture, env = self.capture_last_query()
        ir, log = self.native_artifact(rules, src, "guarded-order.ll", mode="llvm", env=env)
        self.assertIn("queries=1 rewrites=260", log)
        self.assertEqual(capture.read_text().count("(distinct "), 1)
        self.assertNotIn("%r1 = load", ir.read_text())
        self.assertIn("bands0:", ir.read_text())
        self.assertIn("bands128:", ir.read_text())
        f, _ = self.kernel(rules, src, "guarded-order")
        for x in (-(1 << 63), -1, 0, 127, 128, 129, 259, (1 << 63) - 1):
            for p in (-1, x, 300):
                for b in (0, 1):
                    expected = [w for i in range(260) for g in [b if i < 128 else not b]
                                for w in (g, g and x >= i)]
                    self.assertEqual(f([x, p, b], 260, alias=True), expected)
        f([1, 2, 3], 260, code=2, alias=True)

        # A nonmatching final slot must keep its own polarity and tag.
        mixed = prefix + "".join(parts[:-1]) + "reveal !(x >= 259) to r when !b;"
        other, detail = self.kernel(rules, mixed, "guarded-mixed")
        self.assertIn("queries=64", detail)
        for x in (258, 259):
            for b in (0, 1):
                self.assertEqual(other([x, 0, b], 260)[-2:], [not b, not b and x < 259])

        _, plain = self.native_artifact(rules, src, "plain-inner.ll", mode="llvm", rewrite=False)
        self.assertIn("queries=0 rewrites=0", plain)

        # The final slot can reverse either commutative arm independently.
        swapped = prefix + "".join(parts[:-1]) + parts[-1].replace(
            "p >= 259 || x >= 259", "x >= 259 || p >= 259")
        _, log = self.native_artifact(rules, swapped, "guarded-swap.ll", mode="llvm", env=env)
        self.assertIn("queries=1 rewrites=260", log)
        self.assertEqual(capture.read_text().count("(distinct "), 1)

        # A different guard comparison still leaves all queries available.
        different = prefix + "".join(parts[:-1]) + parts[-1].replace("x >= p", "x > p")
        _, log = self.native_artifact(rules, different, "guarded-shape.ll", mode="llvm", env=env)
        self.assertIn("queries=64", log)
        self.assertEqual(capture.read_text().count("(check-sat)"), 64)

        # An unknown result cannot authorize the whole tuple.
        wrapper = self.root / "unknown-inner"
        wrapper.write_text('#!/bin/sh\ncat > "$CAPTURE"\n'
                           'if grep -q "(declare-const k0 Int)" "$CAPTURE"; then\n'
                           '  echo unknown\nelse\n  exec "$SOLVER" "$@" < "$CAPTURE"\nfi\n')
        wrapper.chmod(0o700)
        env["RASPEL_Z3"] = str(wrapper)
        _, fallback = self.native_artifact(rules, src, "unknown-inner.ll", mode="llvm", env=env)
        self.assertIn("queries=64", fallback)
        self.assertNotIn("rewrites=260", fallback)
        self.assertEqual(capture.read_text().count("(check-sat)"), 63)

    @unittest.skipUnless(os.name == "posix", "requires a shell wrapper")
    def test_joint_proof_generalizes_only_matching_unconditional_choices(self):
        prefix = "input x: Int; input p: Int; "
        policy = prefix + "observer r budget 7; " + "".join(
            f"allow r x >= {k}; " for k in range(65))
        choices = prefix + "".join(
            f"reveal if x >= p {{ p >= {k} || x >= {k} }} "
            f"else {{ p >= {k} && x >= {k} }} to r; " for k in range(65))
        capture, env = self.capture_last_query()
        _, log = self.native_artifact(policy, choices, "abstract.ll", mode="llvm", env=env)
        self.assertIn("queries=1 rewrites=65", log)
        query = capture.read_text()
        self.assertEqual(query.count("(declare-const k"), 3)
        self.assertEqual(query.count("(distinct "), 1)
        # With x >= p assumed, only the first arm can be reached. Dropping
        # this assumption would lose a valid joint rewrite beyond slot 63.
        restricted = policy + " assume x >= p;"
        routed = prefix + "".join(
            f"reveal if x >= p {{ x >= {k} }} else {{ p >= {k} }} to r; " for k in range(65))
        _, log = self.native_artifact(restricted, routed, "domain.ll", mode="llvm", env=env)
        self.assertIn("queries=1 rewrites=65", log)
        self.assertEqual(capture.read_text().count("(distinct "), 65)
        self.assertIn("(set-option :timeout 1000)", capture.read_text())

        # A structural match is insufficient when the independent query
        # returns unknown. Only the individual fallback may rewrite slots.
        wrapper = self.root / "unknown-template"
        wrapper.write_text('#!/bin/sh\ncat > "$CAPTURE"\n'
                           'if grep -q "(declare-const k0 Int)" "$CAPTURE"; then\n'
                           '  echo unknown\nelse\n  exec "$SOLVER" "$@" < "$CAPTURE"\nfi\n')
        wrapper.chmod(0o700)
        env["RASPEL_Z3"] = str(wrapper)
        _, log = self.native_artifact(policy, choices, "unknown-template.ll", mode="llvm", env=env)
        self.assertIn("queries=64 rewrites=63", log)

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_joint_proof_can_exceed_the_individual_search_limit(self):
        prefix = "input x: Int; input pivot: Int; "
        policy = prefix + "observer r budget 7; " + "".join(
            f"allow r x >= {i}; " for i in range(1, 66))
        parts = [f"reveal if x >= pivot {{ pivot >= {i} || x >= {i} }} "
                 f"else {{ pivot >= {i} && x >= {i} }} to r; " for i in range(1, 66)]
        src = prefix + "".join(parts)
        ir, log = self.native_artifact(policy, src, "joint65.ll", mode="llvm")
        self.assertIn("queries=1 rewrites=65", log)
        self.assertNotIn("%r1 = load", ir.read_text())
        # An unrelated non-select after the tuple need not block the proof.
        _, log = self.native_artifact(policy, src + "reveal !(x >= 65) to r;",
                                      "joint66.ll", mode="llvm")
        self.assertIn("queries=1 rewrites=65", log)

        # A bad final equality invalidates the whole speculation. Only 63
        # individual proofs remain, and the last result must retain polarity.
        mixed = prefix + "".join(parts[:-1]) + (
            "reveal if x >= pivot { !(x >= 65) } else { !(x >= 65) } to r;")
        f, log = self.kernel(policy, mixed, "joint-fallback")
        self.assertIn("queries=64 rewrites=63", log)
        for x in range(67):
            expected = [v for i in range(1, 65) for v in (1, x >= i)]
            for pivot in (-1, 70):
                self.assertEqual(f([x, pivot], 65), expected + [1, x < 65])

    @unittest.skipUnless(shutil.which("clang") and os.name == "posix", "requires clang")
    def test_universal_rewrite_covers_only_matching_late_slots(self):
        prefix = "input x: Int; input p: Int; "
        rules = prefix + "observer r budget 9; " + "".join(
            f"allow r x >= {i}; " for i in range(1, 261))

        def choice(i):
            return (f"reveal if x >= p {{ p >= {i} || x >= {i} }} "
                    f"else {{ p >= {i} && x >= {i} }} to r; ")

        start = prefix + "".join(choice(i) for i in range(1, 257))
        # A different truth value, a commuted instance, then two
        # uses of a matching root. Only the first must stay intact.
        tail = ("reveal if x >= p { !(x >= 257) } else { !(x >= 257) } to r; "
                + choice(258).replace("p >= 258 || x >= 258", "x >= 258 || p >= 258")
                + choice(259) * 2)
        f, log = self.kernel(rules, start + tail, "late-choice")
        self.assertIn("queries=1 rewrites=259", log)
        for x in (-(1 << 63), 0, 1, 127, 255, 256, 257, 258, 259, (1 << 63) - 1):
            answers = [x >= i for i in range(1, 257)] + [x < 257, x >= 258, x >= 259, x >= 259]
            for pivot in (0, x, 300):
                self.assertEqual(f([x, pivot], 260, alias=True),
                                 [word for answer in answers for word in (1, answer)])

        # One change in the initial tuple forces the concrete joint path.
        # Its proof cannot be reused on any additional slot.
        concrete = start.replace("x >= p { p >= 256", "x > p { p >= 256")
        _, log = self.native_artifact(rules, concrete + choice(259), "concrete.ll", mode="llvm")
        self.assertIn("queries=1 rewrites=256", log)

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

    def test_point_comparisons_share_width_across_polarities(self):
        for ty in ("Text", "Int"):
            prefix = f"input x: {ty}; "
            rules = prefix + "observer r budget 5; allow r x;"
            src = prefix
            for i in range(31):
                literal = str(i) if ty == "Int" else f'"id{i}"'
                src += f"reveal x == {literal} to r; reveal {literal} != x to r; "
            result = self.invoke(rules, src, math=True)
            self.assertIn("releases=62 | static bound <= 5 bits", result)
            extra = "31" if ty == "Int" else '"id31"'
            self.assertIn("INCONCLUSIVE", self.invoke(
                rules, src + f"reveal x == {extra} to r;", 2, math=True))
            self.assertIn("DENY r | budget", self.invoke(
                rules.replace("budget 5", "budget 1"),
                prefix + f"reveal x == {literal} to r; reveal x != {extra} to r;", 1))

    def test_normalized_integer_cuts_preserve_label_and_boundary_semantics(self):
        prefix = "input x: Int; "
        rules = prefix + "observer r budget 1; allow r x;"
        comparisons = ("x >= 4", "4 <= x", "x < 4", "4 > x",
                       "x > 3", "3 < x", "x <= 3", "3 >= x")
        src = prefix + "".join(f"reveal {expr} to r; " for expr in comparisons)
        self.assertIn("static bound <= 1 bits", self.invoke(rules, src))
        out = self.root / "opposite-cuts"
        self.invoke(rules, src, output=out)
        for x in (3, 4):
            expected = [x >= 4, x >= 4, x < 4, x < 4, x > 3, x > 3, x <= 3, x <= 3]
            actual = subprocess.check_output([out], input=f"{x}\n", text=True)
            self.assertEqual(actual, "".join(f"r\t{str(v).lower()}\n" for v in expected))
        # An equality test inside a cut can still split a class.
        self.assertIn("DENY r | budget", self.invoke(rules, src + "reveal x == 4 to r;", 1))
        limit = prefix + ("reveal x > 9223372036854775807 to r; "
                          "reveal x >= 9223372036854775807 to r;")
        self.invoke(rules, limit)
        self.assertIn("DENY r | budget", self.invoke(rules, limit, 1, math=True))

    def test_integer_points_do_not_split_exhausted_intervals(self):
        prefix = "input x: Int; "
        rules = prefix + "observer r budget 5; allow r x;"
        cuts = "".join(f"reveal x >= {i} to r; " for i in range(31))
        points = "".join(f"reveal {i} != x to r; " for i in range(30))
        source = prefix + cuts + points
        for math in (False, True):
            self.assertIn("releases=61 | static bound <= 5 bits",
                          self.invoke(rules, source, math=math))
            self.assertIn("17 distinct transcripts", self.invoke(
                rules.replace("budget 5", "budget 4"), source, 1, math=math))
            # The last band still has room for a new pattern.
            self.assertIn("INCONCLUSIVE", self.invoke(
                rules, source + "reveal x == 30 to r;", 2, math=math))

        # In signed mode the final band at MAX contains a single integer.
        limit = 2 ** 63 - 1
        source = prefix + f"reveal x >= {limit} to r; reveal x == {limit} to r;"
        rules = rules.replace("budget 5", "budget 1")
        self.assertIn("static bound <= 1 bits", self.invoke(rules, source))
        self.assertIn("3 distinct transcripts", self.invoke(rules, source, 1, math=True))

    def test_boolean_literal_tests_share_two_patterns(self):
        prefix = "input x: Bool; "
        rules = prefix + "observer r budget 1; allow r x;"
        source = prefix + "reveal x == true to r; reveal x == false to r;"
        self.assertIn("static bound <= 1 bits", self.invoke(rules, source))
        self.assertIn("DENY r | budget", self.invoke(rules.replace("budget 1", "budget 0"), source, 1))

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
