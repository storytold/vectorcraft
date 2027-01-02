"""Which builds a night is compared with, and the growth that fails the check."""
import contextlib
import importlib.util
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
from urllib.parse import parse_qs, urlsplit

SCRIPTS = Path(__file__).parents[1]
with patch.object(sys, "path", [str(SCRIPTS), *sys.path]):
    spec = importlib.util.spec_from_file_location("nightly_sizes", SCRIPTS / "nightly_sizes.py")
    nightly_sizes = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(nightly_sizes)

RELEASE_RUN = 10
WARNING = "::warning title=Download sizes::GitHub no longer lists the installers built for v1.0.0, so the growth counts from the night before."


class NightlySizesTests(unittest.TestCase):
    def check(
        self, nights, released=({"linux": 100_000_000},), run="", limit="5", failure=None,
        built="c0ffee", parents=("f00d",), changed=("Cargo.lock", "Cargo.toml"), releases=(("v1.0.0", ""),),
    ):
        """The exit code, the printed lines and the job summary. `nights` has the sizes of each night, the newest
        last, as runs 101, 102 and so on. `releases` has the tag of each release, the newest first, and `draft` or
        `prerelease` for one that is that. `released` has the sizes of each run on the branch `release` for the commit
        `built`. Each tag is at the commit c0ffee, which has `parents` and `changed` those files. `self.asked` gets the
        commits whose runs were looked for."""
        files = {100 + n: night for n, night in enumerate(nights, 1)}
        ids = sorted(files, reverse=True)
        runs = {RELEASE_RUN + n: sizes for n, sizes in enumerate(released)}
        self.asked = []

        def listed(path, query):
            if path == "releases":
                self.assertEqual(query, {"per_page": ["50"], "page": ["1"]})
                return [{"tag_name": tag, "draft": kind == "draft", "prerelease": kind == "prerelease"} for tag, kind in releases]
            if path.startswith("commits/"):
                return {"sha": "c0ffee", "parents": [{"sha": sha} for sha in parents], "files": [{"filename": name} for name in changed]}
            if path == "actions/workflows/release.yml/runs":
                if query == {"branch": ["main"], "event": ["schedule"], "status": ["success"], "per_page": ["50"]}:
                    return {"workflow_runs": [{"id": n} for n in ids]}
                self.asked += query.pop("head_sha")
                self.assertEqual(query, {"branch": ["release"], "per_page": ["50"]})
                return {"workflow_runs": [{"id": n} for n in runs if self.asked[-1] == built]}
            found = {**files, **runs}[int(path.removeprefix("actions/runs/").removesuffix("/artifacts"))]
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
        warnings = [
            "GitHub lists no installers for web built for v1.0.0, so their growth counts from the night before.",
            "There is no earlier size for bsd, so this night's growth was not checked there.",
        ]
        self.assertEqual(
            [line for line in printed.splitlines() if "::warning" in line],
            [f"::warning title=Download sizes::{warning}" for warning in warnings],
        )
        self.assertIn(f"::error title=Download sizes::{grew}. This is reported at each further 5 %.", printed)
        self.assertIn("| Installers for | Size | Since the night before | Since v1.0.0 |\n|---|---:|---:|---:|\n| bsd | 0.0 MB | new | new |\n", summary)
        self.assertIn("| linux | 112.5 MB | +12.5 % | +12.5 % |\n| web | 7.1 MB | +1.0 % | new |\n", summary)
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

    def test_a_platform_that_one_release_run_lacks_is_taken_from_another(self):
        nights = [{"bsd": 20_000_000, "linux": 100_000_000, "web": 10_000_000}] * 2
        code, printed, summary = self.check(nights, [{"bsd": 10_000_000}, {"linux": 100_000_000, "web": 10_000_000}])
        self.assertEqual(code, 0, printed)
        self.assertNotIn("::", printed)
        self.assertIn("| bsd | 20.0 MB | +0.0 % | +100.0 % |\n| linux | 100.0 MB | +0.0 % | +0.0 % |\n", summary)

    def test_the_first_listed_of_release_runs_with_equally_many_platforms_counts(self):
        released = [{"linux": 100_000_000, "web": 10_000_000}, {"linux": 99_950_000, "bsd": 10_000_000}]
        code, printed, summary = self.check([{"linux": 104_980_000}], released)
        self.assertEqual(code, 0, printed)
        self.assertIn("| linux | 105.0 MB | new | +5.0 % |\n", summary)

    def test_a_platform_that_the_release_lacks_is_compared_with_the_night_before(self):
        before = {"linux": 100_000_000, "web": 10_000_000}
        warning = "::warning title=Download sizes::GitHub lists no installers for web built for v1.0.0, so their growth counts from the night before."
        grew = "The installers for web grew from 10,000,000 bytes in the night before to 10,500,000 bytes (+5.0 %)"
        error = f"::error title=Download sizes::{grew}. This is reported at each further 5 %."
        for size, messages in ((10_499_999, [warning]), (10_500_000, [warning, error])):
            with self.subTest(size=size):
                code, printed, summary = self.check([before, {"linux": 100_000_000, "web": size}])
                self.assertEqual(code, len(messages) - 1)
                self.assertEqual([line for line in printed.splitlines() if line.startswith("::")], messages)
                self.assertIn("| linux | 100.0 MB | +0.0 % | +0.0 % |\n| web | 10.5 MB | +5.0 % | new |\n", summary)

    def test_the_last_release_is_the_published_one_with_the_highest_version(self):
        others = [("v0.9.3", ""), ("v1.2.0", "draft"), ("v1.1.0-rc.1", "prerelease"), ("v1.1.0-nightly.3", "prerelease"), ("preview", "")]
        code, printed, summary = self.check([{"linux": 104_000_000}], releases=[*others, ("v1.0.0", ""), ("v0.10.0", "")])
        self.assertEqual(code, 0, printed)
        self.assertIn("| Installers for | Size | Since the night before | Since v1.0.0 |\n", summary)

    def test_the_build_for_a_commit_that_only_sets_the_version_is_the_one_of_its_parent(self):
        for built, asked in (("c0ffee", ["c0ffee"]), ("f00d", ["c0ffee", "f00d"])):
            with self.subTest(built=built):
                code, printed, summary = self.check([{"linux": 104_000_000}], built=built)
                self.assertEqual((code, self.asked), (0, asked), printed)
                self.assertIn("| linux | 104.0 MB | new | +4.0 % |", summary)

    def test_the_parent_of_any_other_commit_is_not_taken_for_the_release(self):
        for other in ({"parents": ("f00d", "beef")}, {"changed": ("Cargo.toml", "crates/app/src/main.rs")}, {"parents": ()}):
            with self.subTest(**other):
                code, printed, _ = self.check([{"linux": 900_000_000}], built="f00d", **other)
                self.assertEqual((code, self.asked), (0, ["c0ffee"]))
                self.assertIn(WARNING, printed)

    def test_without_the_sizes_of_the_release_the_growth_counts_from_the_night_before(self):
        before, smaller, larger = ({"linux": size} for size in (200_000_000, 209_999_999, 210_000_000))
        grew = "The installers for linux grew from 200,000,000 bytes in the night before to 210,000,000 bytes (+5.0 %)"
        for released in ((), ({},), ({}, {})):
            with self.subTest(released=released):
                code, printed, summary = self.check([before, smaller], released)
                self.assertEqual(code, 0, printed)
                self.assertIn(WARNING, printed)
                self.assertIn("| Installers for | Size | Since the night before |\n|---|---:|---:|\n| linux | 210.0 MB | +5.0 % |\n", summary)
                code, printed, _ = self.check([before, larger], released)
                self.assertEqual(code, 1)
                self.assertIn(f"::error title=Download sizes::{grew}. This is reported at each further 5 %.", printed)
                self.assertEqual(self.check([larger], released)[0], 0, "the first night of all")

    def test_what_cannot_be_compared_fails(self):
        self.refused("no night has built the installers", [])
        self.refused("the night has no installers to measure", [{}])
        for releases in ((), (("v1.0.0", "draft"), ("v1.0.0-rc.1", "prerelease"), ("preview", ""))):
            self.refused("no published release has a version that is not a pre-release",[{"linux": 1}], releases=releases)
        self.refused("GitHub did not answer for actions/workflows/release.yml/runs", [{"linux": 1}], failure="HTTP 502\n")
        for limit in ("", "0", "-5", "five", "9" * 400):
            self.refused("LIMIT_PERCENT is not a number of percent above zero", [{"linux": 1}], limit=limit)


if __name__ == "__main__":
    unittest.main()
