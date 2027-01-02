"""The report of the test time of each shard."""
import contextlib
import importlib.util
import io
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("shard_times", Path(__file__).parents[1] / "shard_times.py")
shard_times = importlib.util.module_from_spec(spec)
spec.loader.exec_module(shard_times)


class ShardTimesTests(unittest.TestCase):
    def run_report(self, files, shards, whole=True):
        """The lines of the summary and the printed warnings for `files`, the text by shard.

        With `whole`, each text gets the lines around a run.
        """
        with tempfile.TemporaryDirectory() as folder:
            for shard, text in files.items():
                text = f"start\n{text}end\n" if whole else text
                (Path(folder) / f"test-times-{shard}.tsv").write_text(text, encoding="utf-8")
            summary = Path(folder) / "summary"
            summary.write_text("before\n", encoding="utf-8")
            printed = io.StringIO()
            with contextlib.redirect_stdout(printed):
                code = shard_times.main({"TIMES": folder, "GATE_SHARDS": str(shards), "GITHUB_STEP_SUMMARY": str(summary)})
            self.assertEqual(code, 0)
            lines = summary.read_text(encoding="utf-8").splitlines()
            self.assertEqual(lines[0], "before")
            prefix = "::warning title=Test time::"
            return lines[1:], [line.removeprefix(prefix) for line in printed.getvalue().splitlines() if line.startswith(prefix)]

    def test_the_times_of_a_shard_are_added_up(self):
        # The lines of the test in xtask/src/test_times.rs.
        first = "250\tshape a::quick\n61500\tshape::it b::slow\nend\nstart\n0\tshape a::pinned\n"
        lines, warnings = self.run_report({1: first, 2: "60000\ttext a::at_the_limit\n"}, 2)
        self.assertEqual(warnings, [])
        self.assertEqual([line for line in lines if line.startswith("| ")], [
            "| Shard | Tests | Minutes |",
            "| 1 | 3 | 1.0 |",
            "| 2 | 1 | 1.0 |",
            "| Seconds | Shard | Test |",
            "| 61.5 | 1 | `shape::it b::slow` |",
        ])

    def test_the_slowest_test_of_all_shards_comes_first(self):
        lines, _ = self.run_report({1: "70000\ta x\n90000\ta y\n", 2: "80000\tb z\n70000\tb w\n"}, 2)
        self.assertEqual([line for line in lines if "`" in line],
                         ["| 90.0 | 1 | `a y` |", "| 80.0 | 2 | `b z` |", "| 70.0 | 1 | `a x` |", "| 70.0 | 2 | `b w` |"])

    def test_a_shard_far_above_the_others_gives_a_warning(self):
        even = {1: "150000\ta x\n", 2: "100000\ta y\n", 3: "120000\ta z\n"}
        self.assertEqual(self.run_report(even, 3)[1], [])
        lines, warnings = self.run_report({**even, 1: "150001\ta x\n"}, 3)
        self.assertEqual(len(warnings), 1)
        self.assertTrue(warnings[0].startswith("Shard 1 has 2.5 minutes of tests and shard 2 has 1.7, a ratio of 1.51."), warnings)
        self.assertIn(warnings[0], lines)
        warnings = self.run_report({1: "60000\ta x\n", 2: "0\ta y\n"}, 2)[1]
        self.assertTrue(warnings[0].startswith("Shard 1 has 1.0 minutes of tests and shard 2 has 0.0. Move"), warnings)

    def test_a_shard_without_times_is_named_and_not_compared(self):
        run = "start\n60000\ta x\nend\n"
        for text in (None, "", "start\n", "start\nend\n", "start\ncut off", "start\n12x\ta b\nend\n", "start\n-5\ta b\nend\n",
                     f"start\n{'9' * 401}\ta b\nend\n"):
            with self.subTest(text=text):
                files = {1: run, 3: run}
                if text is not None:
                    files[2] = text
                lines, warnings = self.run_report(files, 3, whole=False)
                self.assertIn("| 2 | no times | |", lines)
                self.assertEqual(warnings, ["The comparison leaves out shard 2, whose test times are missing or incomplete."])
                self.assertEqual(lines[-1], "None.")

    def test_a_shard_with_a_run_that_did_not_end_is_not_compared(self):
        files = {1: "start\n90000\ta x\nend\nstart\n", 2: "start\n600000\tb x\nend\n"}
        lines, warnings = self.run_report(files, 2, whole=False)
        self.assertIn("| 1 | 1 | 1.5 (incomplete) |", lines)
        self.assertEqual(warnings, ["The comparison leaves out shard 1, whose test times are missing or incomplete."])
        self.assertIn("| 90.0 | 1 | `a x` |", lines)

    def test_a_run_without_any_times_still_has_a_report(self):
        lines, warnings = self.run_report({}, 2)
        self.assertEqual(len(warnings), 1)
        self.assertEqual([line for line in lines if "no times" in line], ["| 1 | no times | |", "| 2 | no times | |"])


if __name__ == "__main__":
    unittest.main()
