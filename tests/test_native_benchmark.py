"""Input generation and bounds for the cross-language native benchmark."""
from contextlib import redirect_stdout
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "benchmarks/native.py"


class BandInputs(unittest.TestCase):
    def test_repeating_offsets_reverse_the_whole_sequence(self):
        prepare = runpy.run_path(str(SCRIPT))["prepare"]
        with TemporaryDirectory() as directory:
            root = Path(directory)
            for period, expected in ((1, [5, 10, 15, 20, 25]),
                                     (2, [5, 11, 15, 21, 25]),
                                     (3, [5, 11, 17, 20, 26])):
                for descending in (False, True):
                    cuts = expected[::-1] if descending else expected
                    prepare(root, "bands", 5, descending, 5, period)
                    rules = (root / "bands.rpl").read_text()
                    source = (root / "bands.ras").read_text()
                    self.assertEqual([int(n) for n in re.findall(r"reading >= (\d+)", rules)], cuts)
                    self.assertEqual([int(n) for n in re.findall(r"pivot >= (\d+)", source)],
                                     [n for n in cuts for _ in range(2)])
                    self.assertEqual(int((root / "period.rs").read_text()), period)

    def test_invalid_periods_rejected_before_building(self):
        # Seven divides INT64_MAX. The unshifted last cut fits, but
        # adding its offset of two would overflow a signed i64.
        maximum = (1 << 63) - 1
        for kernel, stride, period, reason in (
            ("fanout", None, 2, "--period requires --kernel bands"),
            ("bands", 5, 0, "--period"),
            ("bands", 2, 3, "--period"),
            ("bands", 10, 8, "--period"),
            ("bands", maximum // 7, 4, "64-bit"),
        ):
            args = ["--kernel", kernel, "--period", str(period), "--slots", "7"]
            if stride is not None:
                args.extend(["--stride", str(stride)])
            result = subprocess.run(
                [sys.executable, str(SCRIPT), *args],
                capture_output=True, text=True, timeout=10)
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertIn(reason, result.stderr)

    def test_precomputed_tables_preserve_output_order_and_unsigned_width(self):
        prepare = runpy.run_path(str(SCRIPT))["prepare"]
        with TemporaryDirectory() as directory:
            root = Path(directory)
            for largest, bits in ((255, 8), (256, 16), (65535, 16), (65536, 32),
                                  (2**32 - 1, 32), (2**32, 64), (2**63 - 1, 64)):
                self.assertEqual(prepare(root, "bands", 1, False, largest, 1, True), bits)
                self.assertEqual((root / "cuts.h").read_text().strip(),
                                 f"static const uint{bits}_t CUTS[SLOTS] = {{{largest}}};")
                self.assertEqual((root / "cuts.rs").read_text().strip(),
                                 f"static CUTS: [u{bits}; SLOTS] = [{largest}];")
            # The maximum can be first. Reversing the odd-length
            # pattern must also reverse its periodic offsets.
            self.assertEqual(prepare(root, "bands", 5, True, 51, 3, True), 16)
            for path in ("cuts.h", "cuts.rs"):
                self.assertIn("256, 204, 155, 103, 51", (root / path).read_text())

    def test_guarded_bands_charge_one_absence_and_keep_cut_order(self):
        prepare = runpy.run_path(str(SCRIPT))["prepare"]
        with TemporaryDirectory() as directory:
            root = Path(directory)
            for n, budget in ((1, 2), (14, 4), (15, 5), (16, 5), (1024, 11)):
                prepare(root, "bands", n, descending=True, guarded=True)
                self.assertIn(f"budget {budget};", (root / "bands.rpl").read_text())
                source = (root / "bands.ras").read_text()
                self.assertIn("let active = reading >= pivot;", source)
                self.assertEqual(re.findall(r"reading >= (\d+) to panel when active;", source),
                                 [str(k) for k in range(n, 0, -1)])

    def test_routed_and_direct_sources_share_the_known_guard_policy(self):
        prepare = runpy.run_path(str(SCRIPT))["prepare"]
        with TemporaryDirectory() as directory:
            root = Path(directory)
            for n, budget in ((16, 5), (63, 6), (64, 7), (1023, 10)):
                prepare(root, "bands", n, descending=True, stride=5, period=3,
                        guarded=True, guarded_routed=True)
                policy = (root / "bands.rpl").read_text()
                self.assertIn(f"budget {budget};", policy)
                self.assertIn("knows panel reading >= pivot; allow panel reading;", policy)
                self.assertNotIn("allow panel pivot;", policy)
                direct = (root / "direct.ras").read_text()
                routed = (root / "bands.ras").read_text()
                cuts = [str(5 * (i + 1) + i % 3) for i in reversed(range(n))]
                self.assertEqual(re.findall(r"reading >= (\d+) to panel when active;", direct), cuts)
                self.assertEqual(routed.count("to panel when upper;"), n)
                self.assertEqual(re.findall(r"pivot >= (\d+)", routed),
                                 [k for k in cuts for _ in range(2)])

    def test_guard_policies_are_mutually_exclusive(self):
        result = subprocess.run([sys.executable, str(SCRIPT), "--kernel", "bands",
                                 "--guarded", "--guarded-routed"],
                                capture_output=True, text=True, timeout=10)
        self.assertEqual(result.returncode, 2)
        self.assertIn("not allowed with argument", result.stderr)

    def test_guard_percent_requires_a_guard_and_valid_percentage(self):
        for flags, value, reason in (
            ([], "0", "requires --guarded or --guarded-routed"),
            (["--guarded"], "-1", "between 0 and 100"),
            (["--guarded-routed"], "101", "between 0 and 100"),
        ):
            result = subprocess.run([sys.executable, str(SCRIPT), "--kernel", "bands",
                                     *flags, "--guard-percent", value],
                                    capture_output=True, text=True, timeout=10)
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertIn(reason, result.stderr)

    @unittest.skipUnless(shutil.which("clang"), "requires clang")
    def test_guard_percent_checks_exact_counts_including_signed_maximum(self):
        measure = runpy.run_path(str(SCRIPT))["measure"]
        # The last threshold equals INT64_MAX. A false guard is impossible
        # at that reading, even if the pivot is also the signed maximum.
        for percent, expected in ((0, 0), (33, 2703), (67, 5489), (100, 8192)):
            args = SimpleNamespace(guarded=True, guarded_routed=True, descending=True,
                                   tables=False, passes=1, samples=1, builds=1,
                                   stride=((1 << 63) - 1) // 7, period=1, guard_percent=percent)
            with self.subTest(percent=percent), redirect_stdout(None):
                results = measure(args, ["c/direct", "c/routed"], "bands", 7)
                for name in ("c/direct", "c/routed"):
                    self.assertEqual(results[name]["present_rows"], expected)

    def test_translation_width_repeats_offsets_without_overrunning_slots(self):
        width = runpy.run_path(str(SCRIPT))["block_width"]
        for n in (1, 7, 16, 31, 32, 65, 129, 1024):
            for period in range(1, n + 1):
                w = width(n, period)
                self.assertTrue(0 < w <= n)
                if w < n:
                    self.assertEqual(w % period, 0)
        self.assertEqual(width(1024, 17), 17)
        self.assertEqual(width(1024, 3), 9)
        self.assertEqual(width(1024, 2), 32)

    def test_table_width_minimizes_tail_then_prefers_more_lanes(self):
        width = runpy.run_path(str(SCRIPT))["table_block_width"]
        for n in range(1, 1025):
            w = width(n)
            self.assertTrue(min(n, 16) <= w <= min(n, 32))
            for other in range(16, min(32, n) + 1):
                self.assertLessEqual((n % w, -w), (n % other, -other))
        self.assertEqual(width(128), 32)
        self.assertEqual(width(191), 19)

    @unittest.skipUnless(shutil.which("rustc") and shutil.which("clang"), "requires rustc and clang")
    def test_blocked_tables_use_output_order_for_every_lane_and_tail(self):
        bench = runpy.run_path(str(SCRIPT))
        names = ["rust/table-blocked", "c/table-blocked", "c/table-hinted"]
        # The block width need not divide the period. In particular 191
        # cuts use ten blocks of 19 followed by one scalar comparison.
        for n, stride, period, descending, guarded, width, bits in (
            (7, 5, 3, True, False, 7, 8),
            (128, 512, 3, False, True, 32, 32),
            (191, 48, 48, True, True, 19, 16),
            (191, ((1 << 63) - 48) // 191, 48, False, False, 19, 64),
        ):
            args = SimpleNamespace(guarded=guarded, guarded_routed=guarded and descending,
                                   descending=descending, tables=True, passes=1, samples=1,
                                   builds=1, period=period, stride=stride)
            with self.subTest(n=n, descending=descending), redirect_stdout(None):
                results = bench["measure"](args, names, "bands", n)
                for name in names:
                    if guarded:
                        self.assertTrue(0 < results[name]["present_rows"] < 8192)
                    else:
                        self.assertNotIn("present_rows", results[name])
                    stats = results[name]["compile"][0]
                    self.assertEqual((stats["block_width"], stats["table_bits"]), (width, bits))

    @unittest.skipUnless(shutil.which("rustc") and shutil.which("clang"), "requires rustc and clang")
    def test_translated_and_table_kernels_pass_the_shared_driver(self):
        bench = runpy.run_path(str(SCRIPT))
        # Leave a scalar tail and put the largest threshold near INT64_MAX.
        n = 129
        for guarded, descending in ((True, True), (False, False)):
            args = SimpleNamespace(guarded=guarded, guarded_routed=guarded, descending=descending,
                                   tables=True, passes=1, samples=1, builds=1, period=17,
                                   stride=((1 << 63) - 1 - 16) // n)
            names = [f"{lang}/{mode}" for lang in ("rust", "c")
                     for mode in ("translated", "table-direct")]
            names.append("c/hinted")
            if guarded:
                names.extend(["rust/routed", "c/routed", "rust/table-routed", "c/table-routed"])
            with redirect_stdout(None):
                result = bench["measure"](args, names, "bands", n)
            self.assertEqual(result["c/hinted"]["compile"][0]["block_width"], 17)
            for lang in ("rust", "c"):
                self.assertEqual(result[f"{lang}/translated"]["compile"][0]["block_width"], 17)
                self.assertEqual(result[f"{lang}/table-direct"]["compile"][0]["table_bits"], 64)

    def test_band_options_are_specific_to_bands(self):
        for option in ("--tables", "--guarded", "--guarded-routed", "--translated"):
            for args in ([], ["--kernel", "fanout"]):
                result = subprocess.run([sys.executable, str(SCRIPT), option, *args],
                                        capture_output=True, text=True, timeout=10)
                self.assertEqual(result.returncode, 2)
                self.assertIn(f"{option} requires --kernel bands", result.stderr)
