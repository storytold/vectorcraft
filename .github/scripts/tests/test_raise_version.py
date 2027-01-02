"""The pull request that raises the version of main, with a real git remote and a stand-in for GitHub."""
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("raise_version", Path(__file__).parents[1] / "raise_version.py")
raise_version = importlib.util.module_from_spec(spec)
spec.loader.exec_module(raise_version)

REF = f"refs/heads/{raise_version.BRANCH}"


def manifest(version):
    return f'[workspace]\nmembers = []\n\n[workspace.package]\nedition = "2024"\nversion = "{version}"\n\n[workspace.dependencies]\nfoo = {{ version = "1" }}\n'


class RaiseVersionTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.remote, self.checkout = Path(folder.name) / "remote", Path(folder.name) / "checkout"
        # The settings of the person who runs the tests stay out of them.
        settings = {"GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
        self.start_patch(patch.dict(os.environ, settings))
        subprocess.run(["git", "init", "--quiet", "--bare", "-b", "main", self.remote], check=True)
        subprocess.run(["git", "init", "--quiet", "-b", "main", self.checkout], check=True)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.checkout)
        self.git("remote", "add", "origin", str(self.remote))
        self.write("0.27.0")
        self.git("add", ".")
        self.git(*raise_version.AUTHOR, "commit", "--quiet", "-m", "Start")
        self.git("push", "--quiet", "origin", "main")
        self.start = self.git("rev-parse", "HEAD")
        # `answer` replaces the list of pull requests.
        self.pulls, self.calls, self.refuses, self.answer = [], [], False, None
        self.start_patch(patch.object(raise_version, "run", self.stand_in(raise_version.run)))
        # What GitHub has found out about the pull requests after a wait, and the number of waits. Only the
        # script gets the stand-in: `subprocess` calls `time.sleep` too while it waits for git to end.
        self.found, self.waits = "MERGEABLE", 0
        self.start_patch(patch.object(raise_version, "time", SimpleNamespace(sleep=self.wait)))

    def wait(self, _):
        self.waits += 1
        for pull in self.pulls:
            if pull["mergeable"] == "UNKNOWN":
                pull["mergeable"] = self.found

    def start_patch(self, patcher):
        patcher.start()
        self.addCleanup(patcher.stop)

    def git(self, *arguments):
        return subprocess.run(["git", *arguments], check=True, capture_output=True, text=True).stdout.strip()

    def write(self, version):
        Path("Cargo.toml").write_text(manifest(version), encoding="utf-8")
        Path("Cargo.lock").write_text(f'name = "a"\nversion = "{version}"\n', encoding="utf-8")

    def stand_in(self, real):
        """`run` with GitHub's answers from `self.pulls`; git runs for real."""
        def run(*command):
            if command[0] != "gh":
                return real(*command)
            self.calls.append(command)
            if command[1:3] == ("pr", "list"):
                return self.answer or json.dumps(self.pulls)
            if self.refuses:
                raise raise_version.CommandError("GitHub Actions is not permitted to create\nor approve pull requests")
            title = next(value.removeprefix("title=") for value in command if value.startswith("title="))
            if "POST" in command:
                self.pulls.append({"number": 7, "title": title, "mergeable": "UNKNOWN", "isCrossRepository": False})
                return "https://github.com/owner/app/pull/7\n"
            self.pulls[0]["title"] = title
            return ""
        return run

    def raise_to(self, version):
        """The exit code, the printed text and the job summary after a run that set `version` on main."""
        self.git("reset", "--quiet", "--hard", self.start)
        self.write(version)
        self.calls.clear()
        summary, printed = self.checkout.parent / "summary", io.StringIO()
        summary.write_text("", encoding="utf-8")
        with contextlib.redirect_stdout(printed):
            code = raise_version.main({"REPOSITORY": "owner/app", "GITHUB_STEP_SUMMARY": str(summary)})
        return code, printed.getvalue(), summary.read_text(encoding="utf-8")

    def writes(self):
        """The method of each call that changes a pull request."""
        return [call[call.index("-X") + 1] for call in self.calls if "-X" in call]

    def branch(self):
        """The commit of the branch on the remote, or an empty text."""
        return self.git("ls-remote", "origin", REF).split("\t")[0]

    def branch_file(self, name):
        return self.git("--git-dir", str(self.remote), "show", f"{REF}:{name}")

    def test_the_same_version_opens_nothing(self):
        code, printed, summary = self.raise_to("0.27.0")
        self.assertEqual((code, printed, summary, self.calls, self.branch()), (0, "The version of main stays.\n", "", [], ""))

    def test_a_new_version_opens_one_pull_request(self):
        code, _, summary = self.raise_to("0.28.0-dev")
        self.assertEqual((code, self.writes()), (0, ["POST"]))
        self.assertIn("title=Version: main is 0.28.0-dev", self.calls[-1])
        self.assertIn("pull/7 raises main to 0.28.0-dev.", summary)
        self.assertIn('version = "0.28.0-dev"', self.branch_file("Cargo.toml"))
        self.assertIn('version = "0.28.0-dev"', self.branch_file("Cargo.lock"))
        self.assertEqual(self.git("rev-parse", f"{self.branch()}^"), self.start)

        # The second event of the same release.
        head = self.branch()
        code, printed, _ = self.raise_to("0.28.0-dev")
        self.assertEqual((code, self.writes(), self.branch()), (0, [], head))
        self.assertIn("#7 already raises main", printed)

    def test_the_open_pull_request_gets_the_version_of_a_later_release(self):
        self.raise_to("0.28.0-dev")
        code, _, _ = self.raise_to("0.29.0-dev")
        self.assertEqual((code, self.writes(), len(self.pulls)), (0, ["PATCH"], 1))
        self.assertIn("title=Version: main is 0.29.0-dev", self.calls[-1])
        self.assertIn('version = "0.29.0-dev"', self.branch_file("Cargo.toml"))

    def test_a_title_that_was_not_updated_is_updated_by_the_next_run(self):
        self.raise_to("0.28.0-dev")
        self.refuses = True
        summary = self.raise_to("0.29.0-dev")[2]
        self.assertIn("`gh pr edit 7 --repo owner/app --title 'Version: main is 0.29.0-dev'`", summary)
        self.refuses, head = False, self.branch()
        self.raise_to("0.29.0-dev")
        self.assertEqual((self.writes(), self.branch()), (["PATCH"], head))
        self.assertEqual(self.pulls[0]["title"], "Version: main is 0.29.0-dev")

    def move_main(self):
        """A commit on main that does not touch the version."""
        self.git("reset", "--quiet", "--hard", self.start)
        Path("other").write_text(self.start, encoding="utf-8")
        self.git("add", "other")
        self.git(*raise_version.AUTHOR, "commit", "--quiet", "-m", "Main moves")
        self.start = self.git("rev-parse", "HEAD")

    def test_a_pull_request_in_conflict_is_made_again_on_main(self):
        self.raise_to("0.28.0-dev")
        self.move_main()
        head = self.branch()
        self.raise_to("0.28.0-dev")
        self.assertEqual(self.branch(), head, "without a conflict it stays")
        self.pulls[0]["mergeable"] = "CONFLICTING"
        self.assertEqual(self.raise_to("0.28.0-dev")[0], 0)
        self.assertEqual(self.git("rev-parse", f"{self.branch()}^"), self.start)

    def test_an_unknown_state_is_asked_for_again_and_does_not_hide_a_conflict(self):
        for found, waits in (("CONFLICTING", 1), ("UNKNOWN", raise_version.ASKS - 1)):
            with self.subTest(found):
                self.pulls.clear()
                self.raise_to("0.28.0-dev")
                self.move_main()
                self.found, self.waits = found, 0
                code, printed, _ = self.raise_to("0.28.0-dev")
                self.assertEqual((code, self.waits), (0, waits))
                self.assertIn("#7 now raises main", printed)
                self.assertEqual(self.git("rev-parse", f"{self.branch()}^"), self.start)

    def test_another_lock_file_on_main_makes_the_branch_again(self):
        self.raise_to("0.28.0-dev")
        self.move_main()
        write = self.write

        def write_with_a_new_crate(version):
            write(version)
            with open("Cargo.lock", "a", encoding="utf-8") as lock:
                lock.write(f'name = "b"\nversion = "{version}"\n')

        with patch.object(self, "write", write_with_a_new_crate):
            self.raise_to("0.28.0-dev")
        self.assertEqual(self.git("rev-parse", f"{self.branch()}^"), self.start)
        self.assertIn('name = "b"\nversion = "0.28.0-dev"', self.branch_file("Cargo.lock"))

    def test_a_branch_left_from_a_merged_pull_request_is_replaced(self):
        self.raise_to("0.28.0-dev")
        self.pulls.clear()
        self.raise_to("0.29.0-dev")
        self.assertEqual(self.writes(), ["POST"])
        self.assertIn('version = "0.29.0-dev"', self.branch_file("Cargo.toml"))

    def test_a_pull_request_from_a_fork_is_not_the_one(self):
        self.pulls.append({"number": 5, "mergeable": "MERGEABLE", "isCrossRepository": True})
        self.raise_to("0.28.0-dev")
        self.assertEqual(self.writes(), ["POST"])

    def test_a_refusal_is_a_warning_with_the_command(self):
        self.refuses = True
        code, printed, summary = self.raise_to("0.28.0-dev")
        self.assertEqual(code, 0)
        command = "gh pr create --repo owner/app --base main --head version/next --title 'Version: main is 0.28.0-dev' --body ''"
        self.assertIn(f"`{command}`", summary)
        self.assertTrue(printed.startswith("::warning title=Version of main::") and command in printed, printed)
        self.assertEqual(printed.count("\n"), 1, "an annotation is one line")
        self.assertIn('version = "0.28.0-dev"', self.branch_file("Cargo.toml"))

    def test_a_refused_push_names_the_command_that_sets_the_version(self):
        hook = self.remote / "hooks" / "pre-receive"
        hook.parent.mkdir(exist_ok=True)
        hook.write_text("#!/bin/sh\nexit 1\n", encoding="utf-8")
        hook.chmod(0o755)
        code, _, summary = self.raise_to("0.28.0-dev")
        self.assertEqual((code, self.writes(), self.branch()), (0, [], ""))
        self.assertIn("`cargo xtask version set 0.28.0-dev`", summary)

    def test_an_unreadable_list_of_pull_requests_changes_nothing(self):
        for self.answer in ("<html>", '[{"number": 7}]'):
            code, printed, summary = self.raise_to("0.28.0-dev")
            self.assertEqual((code, self.writes(), self.branch()), (0, [], ""))
            self.assertIn("the list of pull requests cannot be read", printed)
            self.assertIn("`cargo xtask version set 0.28.0-dev`", summary)

    def test_a_manifest_without_a_version_is_an_error(self):
        with patch.object(self, "write", lambda _: Path("Cargo.toml").write_text("[workspace]\n", encoding="utf-8")):
            code, printed, summary = self.raise_to("")
        self.assertEqual((code, summary, self.calls, self.branch()), (1, "", [], ""))
        self.assertTrue(printed.startswith("::error title=Version of main::"), printed)

    def test_only_the_workspace_version_is_read(self):
        self.assertEqual(raise_version.workspace_version('[package]\nversion = "1.0.0"\n' + manifest("0.28.0-dev")), "0.28.0-dev")
        self.assertEqual(raise_version.workspace_version('[workspace.package]\nversion = "0.28.0-dev"'), "0.28.0-dev")
        for without in ('[workspace.package]\nedition = "2024"\n\n[package]\nversion = "1.0.0"\n', '[package]\nversion = "1.0.0"\n', ""):
            with self.subTest(without), self.assertRaises(raise_version.CommandError):
                raise_version.workspace_version(without)


if __name__ == "__main__":
    unittest.main()
