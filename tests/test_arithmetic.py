"""Private integer arithmetic: parsing, typing, disclosure, overflow and backends."""
import os
from pathlib import Path
import random
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

import test_symbolic

ROOT = Path(__file__).resolve().parents[1]
TOOLS = shutil.which("cargo") and shutil.which(os.environ.get("RASPEL_Z3", "z3"))
I64 = range(-(2**63), 2**63)

PAYROLL = """input ada: Int; input ben: Int; input new_hire: Int;
observer accountant budget unlimited;
allow accountant ada + ben;
allow accountant ada + ben + new_hire;
retain accountant 2 values of ada;
retain accountant 2 values of ben;
retain accountant 2 values of new_hire;
"""
STAFF = "input ada: Int; input ben: Int; input new_hire: Int; "


def floor_div(a, k):
    return a // k


@unittest.skipUnless(TOOLS, "requires Cargo and Z3 (PATH or RASPEL_Z3)")
class Arithmetic(unittest.TestCase):
    native_artifact = test_symbolic.Symbolic.native_artifact
    kernel = test_symbolic.Symbolic.kernel

    @classmethod
    def setUpClass(cls):
        cls.tmp = TemporaryDirectory()
        cls.addClassCleanup(cls.tmp.cleanup)
        cls.root = Path(cls.tmp.name)
        subprocess.run(["cargo", "build", "--offline", "--locked", "--quiet",
                        "--target-dir", str(cls.root), "--manifest-path",
                        str(ROOT / "compiler/Cargo.toml")], check=True)
        cls.compiler = cls.root / "debug/raspelc"

    def prove(self, policy, source, status=0, math=False, env=None):
        (self.root / "in.rpl").write_text(policy)
        (self.root / "in.ras").write_text(source)
        args = ["prove"] + (["--math-int"] if math else []) + ["in.rpl", "in.ras"]
        r = subprocess.run([self.compiler, *args], cwd=self.root, capture_output=True,
                           text=True, env=env, timeout=60)
        self.assertEqual(r.returncode, status, (policy, source, r.stdout, r.stderr))
        return r.stdout + r.stderr

    def ir(self, source, status=0):
        (self.root / "ir.ras").write_text(source)
        r = subprocess.run([self.compiler, self.root / "ir.ras"], capture_output=True,
                           text=True, timeout=30)
        self.assertEqual(r.returncode, status, (source, r.stdout, r.stderr))
        return r.stdout + r.stderr

    def test_precedence_is_multiplicative_then_additive_then_comparison(self):
        ir = self.ir("input a: Int; input b: Int; reveal a + b * 2 - 3 >= -1 && a / 2 == min(a, b) to r;")
        ops = [line.split()[2] for line in ir.splitlines() if " Int " in line or " Bool " in line]
        self.assertEqual(ops, ["input", "input", "const", "*", "+", "const", "-", "const",
                               ">=", "const", "/", "min", "==", "&&"])
        self.assertIn("Int const -1", ir)
        # Subtraction is left-associative: (a - b) - 1.
        ir = self.ir("input a: Int; input b: Int; reveal a - b - 1 to r;")
        self.assertIn("Int - 0 1", ir)

    def test_rejects_products_of_two_varying_values_and_non_literal_divisors(self):
        self.assertIn("'*' needs a literal operand",
                      self.ir("input a: Int; input b: Int; reveal a * b to r;", 2))
        for divisor in ("b", "0", "0 - 2"):
            self.assertIn("'/' needs a positive integer literal divisor",
                          self.ir(f"input a: Int; input b: Int; reveal a / ({divisor}) to r;", 2))
        # A function body is checked where it is inlined, against actual arguments.
        fn = "fn scale(x: Int, k: Int) -> Int { x * k } "
        self.ir("input a: Int; " + fn + "reveal scale(a, 3) to r;")
        self.assertIn("'*' needs a literal operand",
                      self.ir("input a: Int; input b: Int; " + fn + "reveal scale(a, b) to r;", 2))

    def test_arithmetic_is_typed_and_unary_minus_only_negates_literals(self):
        self.assertIn("expected Int, found Bool",
                      self.ir("input a: Int; input g: Bool; reveal a + g to r;", 2))
        self.assertIn("expected Int, found Text",
                      self.ir('input t: Text; reveal min(t, "x") to r;', 2))
        self.assertIn("unary minus applies only to integer literals",
                      self.ir("input a: Int; reveal -a to r;", 2))
        self.assertIn("Int const -9223372036854775808",
                      self.ir("input a: Int; reveal a + -9223372036854775808 < 0 to r;"))
        self.assertIn("integer out of range",
                      self.ir("input a: Int; reveal a + -9223372036854775809 < 0 to r;", 2))
        # A user function named like a builtin keeps its own meaning.
        self.ir("fn min(x: Bool, y: Bool) -> Bool { x && y } input g: Bool; reveal min(g, g) to r;")

    def test_payroll_differencing_is_denied_and_unchanged_or_mixed_totals_pass(self):
        march = "reveal ada + ben to accountant;"
        april = "reveal ada + ben + new_hire to accountant;"
        self.prove(PAYROLL, STAFF + march, math=True)
        self.prove(PAYROLL, STAFF + april, math=True)
        result = self.prove(PAYROLL, STAFF + march + april, 1, math=True)
        self.assertIn("DENY accountant | retain 2 values", result)
        self.assertIn("policy line 7", result)
        # Two totals that share one salary pin the other salary too.
        policy = PAYROLL.replace("allow accountant ada + ben;", "allow accountant ben + new_hire;")
        self.assertIn("DENY accountant | retain", self.prove(
            policy, STAFF + "reveal ben + new_hire to accountant;" + april, 1, math=True))

    def test_overflow_is_rejected_with_a_witness_and_bounded_domains_are_proven(self):
        open_domain = "input a: Int; input b: Int; observer r budget unlimited; allow r a; allow r b;"
        result = self.prove(open_domain, "input a: Int; input b: Int; reveal a + b to r;", 2)
        self.assertIn("'+' may overflow 64-bit integers", result)
        self.assertIn("(a ", result)
        bounded = open_domain + " assume a >= 0 && a <= 1000000000; assume b >= -5 && b <= 5;"
        self.prove(bounded, "input a: Int; input b: Int; reveal a * 3 - b / 2 to r;")
        # Mathematical integers carry no machine bound to prove.
        self.prove(open_domain, "input a: Int; input b: Int; reveal a + b to r;", math=True)
        # A conjunct may rely on the conjuncts before it, and the solver sees
        # the relational bound that intervals miss: a and b are large, a + b is not.
        relational = open_domain + (" assume a >= 0 && b >= 0 && a <= 4500000000000000000"
                                    " && b <= 4500000000000000000 && a + b <= 5000000000000000000;")
        self.prove(relational, "input a: Int; input b: Int; reveal a + b + 4000000000000000000 to r;")
        self.assertIn("'+' may overflow", self.prove(
            relational, "input a: Int; input b: Int; reveal a + b + 4300000000000000000 to r;", 2))

    def test_an_assumption_may_rely_only_on_assumptions_declared_before_it(self):
        bounds = "assume a >= 0 && a <= 10 && b >= 0 && b <= 10;"
        tail = "observer r budget unlimited; allow r a; allow r b;"
        src = "input a: Int; input b: Int; reveal a >= 1 to r;"
        early = f"input a: Int; input b: Int; {bounds} assume a + b <= 15; {tail}"
        self.prove(early, src)
        late = f"input a: Int; input b: Int; assume a + b <= 15; {bounds} {tail}"
        self.assertIn("'+' may overflow", self.prove(late, src, 2))

    def test_unlimited_budget_still_checks_authority(self):
        policy = "input a: Int; input b: Int; observer r budget unlimited; allow r a;"
        self.assertIn("DENY r | authority",
                      self.prove(policy, "input a: Int; input b: Int; reveal a + b to r;", 1, math=True))
        self.assertIn("PASS r | releases=1 | no budget cap",
                      self.prove(policy, "input a: Int; input b: Int; reveal a * 2 + 1 to r;", math=True))

    def test_chain_targets_refuse_arithmetic_with_a_clear_message(self):
        policy = ("input a: Int; assume a >= 0 && a <= 100; observer chain budget 1; "
                  "knows chain a; allow chain a + 1 > 50;")
        (self.root / "chain.rpl").write_text(policy)
        (self.root / "chain.ras").write_text("input a: Int; reveal a + 1 > 50 to chain;")
        for target in ("sbpf", "evm"):
            r = subprocess.run([self.compiler, target, self.root / "chain.rpl",
                                self.root / "chain.ras", "-o", self.root / f"chain.{target}"],
                               capture_output=True, text=True, timeout=60)
            self.assertEqual(r.returncode, 2, r.stdout)
            self.assertIn("chain targets do not support arithmetic yet", r.stderr)

    def test_native_object_and_executable_match_floor_semantics(self):
        decl = "input a: Int; input b: Int; "
        policy = (decl + "assume a >= -1000000000 && a <= 1000000000; "
                  "assume b >= -1000000000 && b <= 1000000000; "
                  "observer r budget unlimited; allow r a; allow r b;")
        exprs = ["(a - b) / 7", "min(a * -3, b + 4)", "max(a, b) - 2", "a / 1 + b / 3",
                 "if a > b { a - b } else { b - a }"]
        source = decl + "".join(f"reveal {e} to r; " for e in exprs)

        def reference(a, b):
            return [floor_div(a - b, 7), min(a * -3, b + 4), max(a, b) - 2,
                    floor_div(a, 1) + floor_div(b, 3), a - b if a > b else b - a]

        execute, _ = self.kernel(policy, source, "arith")
        executable, _ = self.native_artifact(policy, source, "arith-bin", mode="build")
        rng = random.Random(20261221)
        cases = [(0, 0), (-7, 0), (-1, 1), (10**9, -10**9), (-10**9, -10**9), (-8, 3)]
        cases += [(rng.randint(-10**9, 10**9), rng.randint(-10**9, 10**9)) for _ in range(200)]
        for a, b in cases:
            expected = reference(a, b)
            words = execute([a, b], len(exprs))
            self.assertEqual(words[1::2], expected, (a, b))
            out = subprocess.run([executable], input=f"{a}\n{b}\n", capture_output=True,
                                 text=True, check=True).stdout
            self.assertEqual([int(line.split("\t")[1]) for line in out.splitlines()], expected)

    def test_finite_checker_evaluates_arithmetic_and_rejects_out_of_range_worlds(self):
        sys.path.insert(0, str(ROOT))
        from raspel import Model
        from raspelc import lower
        model = Model("worlds w1 w2 w3\nview a 1 5 -7\nview b 2 2 3\nobserver r budget 2\nallow a b\n")
        ir = "1 Int input a\n1 Int input b\n2 Int const 3\n2 Int * 0 2\n2 Int / 3 2\n2 Int min 4 1\n2 reveal 5 r"
        effects, rust = lower(ir, model)
        self.assertEqual(effects[0].values, (1, 2, -7))
        self.assertIn("let r4 = r3.div_euclid(r2);", rust)
        big = Model(f"worlds w1\nview a {2**62}\nview b 0\nobserver r budget 2\nallow a b\n")
        with self.assertRaisesRegex(ValueError, "leaves the signed 64-bit range"):
            lower("1 Int input a\n1 Int input b\n2 Int const 2\n2 Int * 0 2\n2 reveal 3 r", big)


if __name__ == "__main__":
    unittest.main()


@unittest.skipUnless(shutil.which("cargo"), "requires Cargo")
class WithoutSolver(unittest.TestCase):
    """Policies the checker settles from the register graph alone."""

    @classmethod
    def setUpClass(cls):
        cls.tmp = TemporaryDirectory()
        cls.addClassCleanup(cls.tmp.cleanup)
        cls.root = Path(cls.tmp.name)
        subprocess.run(["cargo", "build", "--offline", "--locked", "--quiet",
                        "--target-dir", str(cls.root), "--manifest-path",
                        str(ROOT / "compiler/Cargo.toml")], check=True)
        cls.compiler = cls.root / "debug/raspelc"

    def prove(self, policy, source, status, math=False):
        (self.root / "in.rpl").write_text(policy)
        (self.root / "in.ras").write_text(source)
        args = ["prove"] + (["--math-int"] if math else []) + ["in.rpl", "in.ras"]
        env = dict(os.environ, RASPEL_Z3=str(self.root / "no-solver-here"))
        r = subprocess.run([self.compiler, *args], cwd=self.root, capture_output=True,
                           text=True, env=env, timeout=60)
        self.assertEqual(r.returncode, status, (r.stdout, r.stderr))
        return r.stdout + r.stderr

    def test_thresholds_on_a_box_domain_need_no_solver(self):
        policy = ("input cap: Int; assume cap >= 0 && cap <= 1000; observer shop budget unlimited; "
                  "allow shop cap; retain shop 250 values of cap;")
        quotes = "input cap: Int; reveal cap >= 500 to shop; reveal cap >= 250 to shop;"
        self.assertIn("VERIFIED", self.prove(policy, quotes, 0))
        self.assertIn("DENY shop | retain 250 values | minimum=125", self.prove(
            policy, quotes + "reveal cap >= 375 to shop;", 1))
        self.assertIn("empty input domain", self.prove(
            policy.replace("cap <= 1000", "cap <= -1"), quotes, 2))

    def test_linear_payroll_needs_no_solver(self):
        source = STAFF + "reveal ada + ben to accountant; reveal ada + ben + new_hire to accountant;"
        result = self.prove(PAYROLL, source, 1, math=True)
        self.assertIn("DENY accountant | retain 2 values | minimum<2 (policy line 7)", result)
        result = self.prove(PAYROLL, STAFF + "reveal ada + ben + new_hire to accountant;", 0, math=True)
        self.assertIn("linear, no solver", result)

    def test_anything_else_still_asks_the_solver(self):
        policy = "input x: Int; input y: Int; assume x + y <= 10; observer r budget 4; allow r x >= 1;"
        self.assertIn("cannot start Z3", self.prove(
            policy, "input x: Int; input y: Int; reveal x >= 1 to r;", 2))
