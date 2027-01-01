"""Which builds a night is compared with, and the growth that fails the check."""
import contextlib
import importlib.util
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch
from urllib.parse import parse_qs, urlsplit

spec = importlib.util.spec_from_file_location("nightly_sizes", Path(__file__).parents[1] / "nightly_sizes.py")
nightly_sizes = importlib.util.module_from_spec(spec)
spec.loader.exec_module(nightly_sizes)

RELEASE_RUN = 10


class NightlySizesTests(unittest.TestCase):
    def check(self, nights, released=({"linux": 100_000_000},), run="", limit="5", failure=None):
        """The exit code, the printed lines and the job summary. `nights` has the sizes of each night, the newest
        last, as runs 101, 102 and so on. `released` has those of each run for the release v1.0.0."""
        files = {100 + n: night for n, night in enumerate(nights, 1)}
        ids = sorted(files, reverse=True)
        built = {RELEASE_RUN + n: sizes for n, sizes in enumerate(released)}

        def listed(path, query):
            if path == "releases/latest":
                return {"tag_name": "v1.0.0"}
            if path == "commits/v1.0.0":
                return {"sha": "c0ffee"}
            if path == "actions/workflows/release.yml/runs":
                of_night = query == {"branch": ["main"], "event": ["schedule"], "status": ["success"], "per_page": ["50"]}
                if not of_night:
                    self.assertEqual(query, {"branch": ["release"], "event": ["push"], "head_sha": ["c0ffee"], "per_page": ["50"]})
                return {"workflow_runs": [{"id": n} for n in (ids if of_night else built)]}
            found = {**files, **built}[int(path.removeprefix("actions/runs/").removesuffix("/artifacts"))]
            artifacts = [{"name": f"release-{name}", "size_in_bytes": size} for name, size in found.items()]
            return {"artifacts": [*artifacts, {"name": "web-site-unoptimized", "size_in_bytes": 900_000_000}]}

        def answer(command, **_):
            if failure:
                return subprocess.CompletedProcess(command, 1, "", failure)
            asked = urlsplit(command[-1].removeprefix("repos/o/app/"))
            return subprocess.CompletedProcess(command, 0, json.dumps(listed(asked.path, parse_qs(asked.query))), "")

        with tempfile.TemporaryDirectory() as folder:
            summary = Path(folder, "summary")
            summary.touch()
            printed = io.StringIO()
            with (
                patch.dict(nightly_sizes.os.environ, {"GITHUB_STEP_SUMMARY": str(summary)}),
                patch.object(nightly_sizes.subprocess, "run", answer),
                contextlib.redirect_stdout(printed),
            ):
                code = nightly_sizes.check("o/app", run, limit)
            return code, printed.getvalue(), summary.read_text(encoding="utf-8")

    def refused(self, reason, *args, **options):
        code, printed, summary = self.check(*args, **options)
        self.assertEqual((code, summary), (1, ""))
        self.assertIn(f"::error title=Download sizes::{reason}", printed)

    def test_growth_fails_once_at_each_multiple_of_the_limit(self):
        nights = [{"linux": size} for size in (104_999_999, 105_000_000, 109_000_000, 110_000_000, 104_000_000, 105_000_001)]
        codes = [self.check(nights[:count])[0] for count in range(1, len(nights) + 1)]
        self.assertEqual(codes, [0, 1, 0, 1, 0, 1])

    def test_the_message_and_the_table_have_the_sizes(self):
        code, printed, summary = self.check([{"linux": 100_000_000, "web": 7_000_000}, {"linux": 112_500_000, "web": 7_070_000, "bsd": 1}])
        self.assertEqual(code, 1)
        grew = "The installers for linux grew from 100,000,000 bytes in v1.0.0 to 112,500,000 bytes (+12.5 %)"
        self.assertEqual(printed.count("::error"), 1, printed)
        self.assertIn(f"::error title=Download sizes::{grew}. This is reported at each further 5 %.", printed)
        self.assertIn("| linux | 112.5 MB | +12.5 % | +12.5 % |\n| web | 7.1 MB | +1.0 % | new |\n", summary)
        self.assertIn("| bsd | 0.0 MB | new | new |", summary)
        self.assertNotIn("web-site", summary)

    def test_a_first_night_past_the_limit_fails(self):
        self.assertEqual(self.check([{"linux": 131_000_000}])[0], 1)

    def test_a_smaller_night_passes(self):
        self.assertEqual(self.check([{"linux": 120_000_000}, {"linux": 90_000_000}])[0], 0)

    def test_a_named_run_is_compared_with_the_night_before_it(self):
        nights = [{"linux": 100_000_000}, {"linux": 106_000_000}, {"linux": 140_000_000}]
        code, printed, summary = self.check(nights, run="102")
        self.assertEqual(code, 1, printed)
        self.assertIn("| linux | 106.0 MB | +6.0 % | +6.0 % |", summary)

    def test_the_release_run_with_the_most_platforms_counts(self):
        released = [{"linux": 50_000_000}, {"linux": 100_000_000, "web": 10_000_000}, {}]
        code, _, summary = self.check([{"linux": 101_000_000, "web": 10_100_000}], released)
        self.assertEqual(code, 0)
        self.assertIn("| linux | 101.0 MB | new | +1.0 % |\n| web | 10.1 MB | new | +1.0 % |\n", summary)

    def test_what_cannot_be_compared_fails(self):
        self.refused("no night has built the installers", [])
        self.refused("the night has no installers to measure", [{}])
        self.refused("no run of release.yml for v1.0.0 has installers to compare with", [{"linux": 1}], ())
        self.refused("GitHub did not answer for actions/workflows/release.yml/runs", [{"linux": 1}], failure="HTTP 502\n")
        for limit in ("", "0", "-5", "five", "9" * 400):
            self.refused("LIMIT_PERCENT is not a number of percent above zero", [{"linux": 1}], limit=limit)


if __name__ == "__main__":
    unittest.main()
