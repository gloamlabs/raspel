"""Compare the Rust weighted CLI with the Python reference on cumulative histories."""
import os
from pathlib import Path
import random
import subprocess
from tempfile import TemporaryDirectory
from unittest import TestCase

from raspel import Model

ROOT = Path(__file__).resolve().parents[1]


class WeightedCLI(TestCase):
    @classmethod
    def setUpClass(cls):
        cls.compiler = os.environ.get("RASPELC")
        if not cls.compiler:
            subprocess.run(["cargo", "build", "--offline", "--locked", "--manifest-path",
                            ROOT / "compiler/Cargo.toml", "--target-dir", ROOT / "compiler/target"],
                           check=True)
            cls.compiler = ROOT / "compiler/target/debug/raspelc"
        tmp = TemporaryDirectory()
        cls.addClassCleanup(tmp.cleanup)
        cls.path = Path(tmp.name) / "policy.rsp"

    def check_sequence(self, source, steps):
        self.path.write_text(source)
        model = Model(source)
        history = model.initial
        expected = []
        for i, (view, observer) in enumerate(steps, 1):
            history, allowed, _ = model.evaluate(history, (view, [observer]))
            expected.append(f"{'PASS' if allowed else 'DENY'} step {i}")
            if not allowed:
                break
        result = subprocess.run([self.compiler, "weighted", self.path,
                                 *(word for step in steps for word in step)],
                                text=True, capture_output=True, timeout=10,
                                env=dict(os.environ, RASPEL_Z3="/no-solver"))
        self.assertEqual(result.returncode, int(not allowed), (source, steps, result.stderr))
        self.assertEqual(result.stdout.splitlines(), expected, (source, steps))
        return expected[-1].split()[0], len(expected)

    def test_composed_releases(self):
        rng = random.Random(22)
        outcomes = set()
        for _ in range(128):
            count = rng.choice([4, 6, 10, 19])
            weights = [rng.randint(1, 20) for _ in range(count)]
            source = ["worlds " + " ".join(map(str, range(count))),
                      "weights " + " ".join(map(str, weights))]
            for name in ("known", "secret", "x", "y"):
                source.append(f"view {name} " + " ".join(str(rng.randrange(2)) for _ in weights))
            limit = rng.choice(["1", "3/2", "2", "9/4", "4", "8", "30"])
            epsilon = rng.choice(["0", "1/7", "0.01", "1/2", "0.000000000000000001"])
            source.extend(["observer a budget 1", "knows known", "allow x",
                           "observer b budget 1", "allow y",
                           "coalition pair a b budget 2", "allow x y",
                           f"max_lift_robust secret {limit} {epsilon}"])
            steps = [("x", "a"), ("x", "a"), ("y", "b")]
            outcomes.add(self.check_sequence("\n".join(source), steps))
        self.assertEqual(outcomes, {("PASS", 3), ("DENY", 1), ("DENY", 3)})

    def test_trace_composes_metadata_across_recipients(self):
        self.path.write_text("""worlds a b c d
weights 1 1 1 1
view secret 0 1 1 0
view full a b c d
observer left budget 2
allow full
observer right budget 2
allow full
coalition both left right budget 2
allow full
max_lift secret 1
""")
        first = "left small small large large\n"
        second = "right small large small large\n"
        for trace, code, output in [
            (first + first, 0, "PASS step 1\nPASS step 2\n"),
            (second, 0, "PASS step 1\n"),
            (first + second, 1, "PASS step 1\nDENY step 2\n"),
            ("", 2, ""),
            ("left small large\n", 2, ""),
            ("unknown small small large large\n", 2, ""),
            (first + "\n", 2, "PASS step 1\n"),
        ]:
            result = subprocess.run([self.compiler, "weighted-trace", self.path],
                                    text=True, capture_output=True, input=trace, timeout=10)
            self.assertEqual(result.returncode, code, result.stderr)
            self.assertEqual(result.stdout, output)
            self.assertNotIn("small", result.stderr)
