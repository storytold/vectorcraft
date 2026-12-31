"""Which releases are compared, and the growth that fails the check."""
import contextlib
import importlib.util
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("release_sizes", Path(__file__).parents[1] / "release_sizes.py")
release_sizes = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release_sizes)


def release(version, size, draft=True, extra=()):
    assets = [{"name": f"app-{version}-linux.deb", "size": size}, {"name": "SHA256SUMS.txt", "size": 900}, *extra]
    return {"tag_name": f"v{version}", "draft": draft, "prerelease": "-" in version, "assets": assets}


STABLE = release("1.0.0", 100_000_000, draft=False)
CANDIDATE = release("1.1.0-rc.1", 130_000_000)
NIGHTLY = release("1.1.0-nightly.20260203.1.gabc", 10_000_000, draft=False)


class ReleaseSizesTests(unittest.TestCase):
    def check(self, releases, version="1.1.0", limit="10", failure=None):
        """The exit code, the printed lines and the job summary for `releases`, 50 to a page."""
        def answer(command, **_):
            if failure:
                return subprocess.CompletedProcess(command, 1, "", failure)
            page = int(command[-1].rsplit("page=", 1)[1])
            return subprocess.CompletedProcess(command, 0, json.dumps(releases[(page - 1) * 50:page * 50]), "")

        with tempfile.TemporaryDirectory() as folder:
            summary = Path(folder, "summary")
            summary.touch()
            printed = io.StringIO()
            with (
                patch.dict(release_sizes.os.environ, {"GITHUB_STEP_SUMMARY": str(summary)}),
                patch.object(release_sizes.subprocess, "run", answer),
                contextlib.redirect_stdout(printed),
            ):
                code = release_sizes.check("o/app", version, limit)
            return code, printed.getvalue(), summary.read_text(encoding="utf-8")

    def refused(self, reason, *args, **options):
        code, printed, summary = self.check(*args, **options)
        self.assertEqual((code, summary), (1, ""))
        self.assertIn("::error title=Download sizes::", printed)
        self.assertIn(reason, printed)

    def test_growth_past_the_limit_fails_and_names_the_download(self):
        code, printed, summary = self.check([release("1.1.0", 143_000_001), CANDIDATE, STABLE])
        self.assertEqual(code, 1)
        grew = "app-*-linux.deb grew from 130,000,000 bytes in v1.1.0-rc.1 to 143,000,001 bytes (+10.0 %)"
        self.assertIn(f"::error title=Download sizes::{grew}. The limit is 10 %.", printed)
        self.assertIn("| app-*-linux.deb | 143.0 MB | +10.0 % | +43.0 % |", summary)

    def test_growth_up_to_the_limit_passes(self):
        code, printed, summary = self.check([release("1.1.0", 143_000_000), CANDIDATE, STABLE])
        self.assertEqual(code, 0)
        self.assertNotIn("::error", printed)
        grew = "app-*-linux.deb grew from 100,000,000 bytes in v1.0.0 to 143,000,000 bytes (+43.0 %)"
        self.assertIn(f"::warning title=Download sizes::{grew}. The limit is 10 %.", printed)
        self.assertNotIn("SHA256SUMS", summary)

    def test_a_nightly_build_and_a_draft_without_downloads_are_not_compared(self):
        code, printed, summary = self.check([release("1.1.0", 109_000_000), release("1.1.0-rc.2", 0), NIGHTLY, STABLE])
        self.assertEqual(code, 0)
        self.assertNotIn("::", printed)
        self.assertIn("| Since v1.0.0 | Since v1.0.0 |", summary)

    def test_a_release_is_compared_with_the_version_before_it(self):
        later = [release("1.1.0-rc.10", 200_000_000), release("1.1.0", 200_000_000, draft=False), release("1.2.0", 1_500_000)]
        code, _, summary = self.check([*later, release("1.1.0-rc.9", 150_000_000), CANDIDATE, STABLE], version="1.1.0-rc.9")
        self.assertEqual(code, 1)
        self.assertIn("| Since v1.1.0-rc.1 | Since v1.0.0 |", summary)
        code, _, summary = self.check([*later, release("1.1.0-rc.9", 199_000_000), CANDIDATE, STABLE], version="1.1.0-rc.10")
        self.assertEqual(code, 0)
        self.assertIn("| Since v1.1.0-rc.9 | Since v1.0.0 |", summary)

    def test_versions_sort_as_semantic_versions(self):
        tags = ["v0.9.0", "v0.10.0-1", "v0.10.0-rc.1", "v0.10.0-rc.1.1", "v0.10.0-rc.2", "v0.10.0-rc-1.2", "v0.10.0-rc-1.10", "v0.10.0", "v1.0.0"]
        self.assertEqual(sorted(reversed(tags), key=release_sizes.order), tags)
        for tag in ("v1.02.0", "v1.2.0-rc.01", "v1.2.0-", "v1.2.0-rc..1", "v1.2.0+build.1", "v1.2", "1.2.0", "v1.2.0-nightly.3"):
            self.assertIsNone(release_sizes.order(tag), tag)

    def test_a_draft_and_a_release_candidate_are_not_the_last_release(self):
        for before in (release("1.0.1", 100_000_000), release("1.0.1-rc.1", 100_000_000, draft=False)):
            code, _, summary = self.check([release("1.1.0", 100_000_000), before, STABLE])
            self.assertEqual(code, 0)
            self.assertIn(f"| Since {before['tag_name']} | Since v1.0.0 |", summary)

    def test_a_new_download_has_no_growth(self):
        extra = [{"name": "app-1.1.0-windows.msi", "size": 90_000_000}]
        code, _, summary = self.check([release("1.1.0", 100_000_000, extra=extra), STABLE])
        self.assertEqual(code, 0)
        self.assertIn("| app-*-windows.msi | 90.0 MB | new | new |", summary)

    def test_a_small_file_that_became_large_has_grown(self):
        small = [{"name": "app-1.0.0-tool.zip", "size": 900_000}]
        large = [{"name": "app-1.1.0-tool.zip", "size": 1_800_000}]
        code, _, summary = self.check([release("1.1.0", 100_000_000, extra=large), release("1.0.0", 100_000_000, draft=False, extra=small)])
        self.assertEqual(code, 1)
        self.assertIn("| app-*-tool.zip | 1.8 MB | +100.0 % | +100.0 % |", summary)

    def test_a_release_on_a_later_page_is_found(self):
        others = [release(f"0.{n}.0", 100_000_000, draft=False) for n in range(50)]
        code, printed, summary = self.check([*others, STABLE, release("1.1.0", 200_000_000)])
        self.assertEqual(code, 1)
        self.assertNotIn("::warning", printed, "one message for one earlier release")
        self.assertIn("| +100.0 % | +100.0 % |", summary)

    def test_a_table_without_an_earlier_release_has_the_sizes(self):
        code, _, summary = self.check([release("1.1.0", 100_000_000)])
        self.assertEqual(code, 0)
        self.assertIn("| app-*-linux.deb | 100.0 MB | - | - |", summary)
        code, _, summary = self.check([release("1.1.0", 130_000_000), CANDIDATE])
        self.assertEqual(code, 0)
        self.assertIn("| app-*-linux.deb | 130.0 MB | +0.0 % | - |", summary)

    def test_what_cannot_be_compared_fails(self):
        self.refused("has no release v1.1.0", [STABLE])
        self.refused("no downloads", [release("1.1.0", 0), STABLE])
        self.refused("'1.1' is not a version", [STABLE], version="1.1")
        self.refused("HTTP 403: rate limit", [], failure="gh: HTTP 403:\nrate limit\n")
        for limit in ("", "ten", "-5", "nan", "9" * 400):
            self.refused("LIMIT_PERCENT", [release("1.1.0", 100_000_000), STABLE], limit=limit)


if __name__ == "__main__":
    unittest.main()
