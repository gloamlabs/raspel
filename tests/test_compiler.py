"""Cross-check Rust lowering against the policy engine and native traces."""
import itertools
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

from check import check
from raspel import Model, eliminated
from raspelc import check_effects, frontend, lower, typed_model

ROOT = Path(__file__).resolve().parents[1]
PROGRAMS = ROOT / "examples/programs"


class TypedViews(unittest.TestCase):
    table = "worlds a b\nview x 01 1\nview y 0 1\nobserver a budget 1\n"

    def test_typed_standalone_views_and_ambiguous_input(self):
        source = self.table + "knows x\nreveal y"
        with self.assertRaisesRegex(ValueError, "ambiguous labels"):
            check(source)
        self.assertFalse(check(source.replace("x 01", "x:Int 01"))[0])
        self.assertTrue(check(source.replace("x 01", "x:Text 01"))[0])

    def test_permissions_and_retention_use_the_same_typed_values(self):
        ir = "1 Int input x\n1 Int input y\n1 reveal 1 a"
        for spelling in ("01 1", "-0 0", "-01 -1"):
            table = self.table.replace("01 1", spelling)
            model = typed_model(table + "allow x", ir)
            self.assertFalse(check_effects(model, lower(ir, model)[0])[0])
            with self.assertRaisesRegex(ValueError, "baseline"):
                typed_model(table + "retain 2 values of x", ir)
            typed_model(table + "retain 2 values of x", ir.replace("Int input x", "Text input x"))
        with self.assertRaisesRegex(ValueError, "program expects Int"):
            typed_model(self.table.replace("x 01", "x:Text 01"), ir)

    def test_preserve_does_not_pool_equal_history_ids_across_baselines(self):
        self.assertEqual(eliminated((0, 0, 1, 1), (0, 1, 0, 1), ("a", "b", "b", "a")), (0, "b"))


@unittest.skipUnless(shutil.which("cargo") and shutil.which("rustc"), "Rust toolchain required")
class Compiler(unittest.TestCase):
    def setUp(self):
        work = TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.work = Path(work.name)
        self.binary = self.work / "demo"

    def build(self, name, model="dispatch.rsp"):
        return subprocess.run(
            [sys.executable, str(ROOT / "raspelc.py"), "build", str(PROGRAMS / model),
             str(PROGRAMS / name), "-o", str(self.binary)],
            cwd=self.work, capture_output=True, text=True
        )

    def test_typed_knowledge_blocks_spelling_leak_before_native_build(self):
        table = self.work / "labels.rsp"
        source = self.work / "labels.ras"
        table.write_text(TypedViews.table + "knows x")
        source.write_text("input x: Int; input y: Int; reveal y to a;")
        result = self.build(source, table)
        self.assertEqual(result.returncode, 1, result)
        self.assertFalse(self.binary.exists())
        source.write_text("input x: Text; input y: Int; reveal y to a;")
        result = self.build(source, table)
        self.assertEqual(result.returncode, 0, result)

    def test_native_result_and_repeated_release(self):
        result = self.build("dispatch.ras")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.count("step 0.000"), 2)
        self.assertEqual(subprocess.check_output([self.binary, "2"], text=True),
                         "courier\tB\ncourier\tfalse\ncourier\tready\n")
        self.assertNotEqual(subprocess.run([self.binary, "4"], capture_output=True).returncode, 0)
        self.assertEqual(self.build("dispatch.ras").returncode, 2)

    def test_denials_leave_no_artifact(self):
        for name, model, reason in [
                ("implicit.ras", "dispatch.rsp", "NW and NE"),
                ("eligibility.ras", "eligibility.rsp", "1.585"),
                ("occupancy.ras", "../noisy.rsp", "max_lift home exceeds 3/2")]:
            with self.subTest(name=name):
                result = self.build(name, model)
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn(reason, result.stdout)
                self.assertFalse(self.binary.exists())

    def test_reject_malformed_bindings(self):
        for src in ["input east: Int; reveal east to courier;",
                    "input absent: Bool; reveal absent to courier;",
                    "reveal true to ghost;", "reveal false == 1 to courier;"]:
            f = self.work / "bad.ras"
            f.write_text(src)
            result = self.build(f)
            self.assertEqual(result.returncode, 2, result)
            self.assertFalse(self.binary.exists())

    def test_all_boolean_functions_of_two_inputs(self):
        # Enumerate all 16 truth tables via conditionals. A release is safe
        # iff it is constant within each north/south pair.
        m = Model((PROGRAMS / "dispatch.rsp").read_text())
        tables = list(itertools.product(("false", "true"), repeat=4))
        src = "input north: Bool; input east: Bool;\n"
        for nw, ne, sw, se in tables:
            src += ("reveal if north { if east { "+ne+" } else { "+nw+
                    " } } else { if east { "+se+" } else { "+sw+" } } to courier;\n")
        f = self.work / "functions.ras"
        f.write_text(src)
        effects, _ = lower(frontend(f), m)
        self.assertEqual(len(effects), 16)
        for effect, expected in zip(effects, tables):
            self.assertEqual(effect.values, tuple(s == "true" for s in expected))
            safe = expected[0] == expected[1] and expected[2] == expected[3]
            self.assertEqual(check_effects(m, [effect])[0], safe)

    def test_columns_compose_where_partitions_alone_do_not(self):
        f = self.work / "context.ras"
        f.write_text("""input north: Bool;
input east: Bool;
let same = north == east;
reveal if same { north } else { !north } to courier;
""")
        result = self.build(f)
        self.assertEqual(result.returncode, 1)
        self.assertIn("NW and NE", result.stdout)

    def test_adaptive_finite_build_and_strategy_denial(self):
        model = ROOT / "examples/adaptive/score.rsp"
        standalone = self.build("../adaptive/followup.ras", model)
        self.assertEqual(standalone.returncode, 1, standalone.stderr)
        self.assertIn("strategy", standalone.stdout)
        silence = self.build("../adaptive/silence.ras", model)
        self.assertEqual(silence.returncode, 1, silence.stderr)
        self.assertIn("zero and low", silence.stdout)
        accepted = self.build("../adaptive/score.ras", model)
        self.assertEqual(accepted.returncode, 0, accepted.stderr)
        self.assertEqual(subprocess.check_output([self.binary, "--all"], text=True),
                         "coach\tfalse\ncoach\tfalse\n" + "".join(
                             f"coach\t{a}\ncoach\t{b}\n"
                             for a, b in itertools.product(("false", "true"), repeat=2)))

    def test_finite_absence_is_distinct_from_false(self):
        src = self.work / "silence.ras"
        src.write_text("input east: Bool; reveal false to courier when east;")
        result = self.build(src)
        self.assertEqual(result.returncode, 1, result)
        self.assertFalse(self.binary.exists())
        src.write_text("input east: Bool; stop when true; reveal east to courier;")
        result = self.build(src)
        self.assertEqual(result.returncode, 0, result)
        self.assertEqual(subprocess.check_output([self.binary, "--all"]), b"")
