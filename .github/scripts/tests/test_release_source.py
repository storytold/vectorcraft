"""The commit with the version of a release, with a real git remote and a stand-in for GitHub."""
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPTS = Path(__file__).parents[1]
with patch.object(sys, "path", [str(SCRIPTS), *sys.path]):
    spec = importlib.util.spec_from_file_location("release_source", SCRIPTS / "release_source.py")
    release_source = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(release_source)

AUTHOR = ["-c", "user.name=Test", "-c", "user.email=test@example.com"]


class ReleaseSourceTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.remote, self.checkout = Path(folder.name) / "remote", Path(folder.name) / "checkout"
        # The settings of the person who runs the tests stay out of them.
        self.start_patch(patch.dict(os.environ, {"GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}))
        subprocess.run(["git", "init", "--quiet", "--bare", self.remote], check=True)
        subprocess.run(["git", "init", "--quiet", "-b", "release", self.checkout], check=True)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.checkout)
        self.git("remote", "add", "origin", str(self.remote))
        Path("main.rs").write_text("fn main() {}\n", encoding="utf-8")
        self.write("0.28.0-dev")
        self.git("add", ".")
        self.git(*AUTHOR, "commit", "--quiet", "-m", "Start")
        self.git("push", "--quiet", "origin", "release")
        self.built = self.git("rev-parse", "HEAD")
        # `refuses` is the part of the path of a request that GitHub refuses.
        self.refuses, self.requests = None, []
        self.start_patch(patch.object(release_source, "run", self.stand_in(release_source.run)))

    def start_patch(self, patcher):
        patcher.start()
        self.addCleanup(patcher.stop)

    def git(self, *arguments, **options):
        return subprocess.run(["git", *arguments], check=True, capture_output=True, text=True, **options).stdout.strip()

    def write(self, version):
        Path("Cargo.toml").write_bytes(f'[workspace.package]\r\nversion = "{version}"\r\n'.encode())
        Path("Cargo.lock").write_bytes(f'name = "é"\nversion = "{version}"\n'.encode())

    def stand_in(self, real):
        """`run` with GitHub's part done in the remote's own objects and branches; git runs for real."""
        def run(*command):
            if command[0] != "gh":
                return real(*command)
            self.assertEqual(command[1:4], ("api", "-X", "POST"))
            path = command[4].removeprefix("repos/owner/app/git/")
            self.requests.append(path)
            if self.refuses and self.refuses in path:
                raise release_source.CommandError("Resource not accessible\nby integration")
            body = json.loads(Path(command[command.index("--input") + 1]).read_text(encoding="utf-8"))
            return self.answer(path, body) + "\n"
        return run

    def answer(self, path, body):
        """What GitHub does for the `body` of a request."""
        remote = {"cwd": self.remote, "env": {**os.environ, "GIT_INDEX_FILE": str(self.remote / "test-index")}}
        if path == "trees":
            self.git("read-tree", body["base_tree"], **remote)
            for entry in body["tree"]:
                blob = subprocess.run(["git", "hash-object", "-w", "--stdin"], input=entry["content"].encode(), check=True, capture_output=True, **remote)
                self.git("update-index", "--add", "--cacheinfo", f"{entry['mode']},{blob.stdout.decode().strip()},{entry['path']}", **remote)
            return self.git("write-tree", **remote)
        if path == "commits":
            parents = [word for parent in body["parents"] for word in ("-p", parent)]
            return self.git(*AUTHOR, "commit-tree", body["tree"], *parents, "-m", body["message"], **remote)
        self.assertEqual(path, "refs")
        # The zeros mean that the branch must not exist yet.
        self.git("update-ref", body["ref"], body["sha"], "0" * 40, **remote)
        return body["ref"]

    def run_script(self):
        """The exit code, what the script printed, its output `commit` and its summary."""
        output, summary = self.remote.parent / "output", self.remote.parent / "summary"
        for file in (output, summary):
            file.write_text("", encoding="utf-8")
        printed = io.StringIO()
        with contextlib.redirect_stdout(printed):
            code = release_source.main({"REPOSITORY": "owner/app", "GITHUB_OUTPUT": str(output), "GITHUB_STEP_SUMMARY": str(summary)})
        return code, printed.getvalue(), output.read_text(encoding="utf-8").removeprefix("commit=").strip(), summary.read_text(encoding="utf-8")

    def in_remote(self, *arguments):
        return self.git("--git-dir", str(self.remote), *arguments)

    def test_the_commit_only_sets_the_version_on_top_of_the_built_commit(self):
        self.write("0.28.0")
        code, _, commit, summary = self.run_script()
        self.assertEqual(code, 0)
        self.assertEqual(self.in_remote("rev-parse", f"{commit}^@"), self.built)
        self.assertEqual(self.in_remote("diff", "--name-only", self.built, commit).splitlines(), ["Cargo.lock", "Cargo.toml"])
        for name in release_source.FILES:
            self.assertEqual(self.in_remote("rev-parse", f"{commit}:{name}"), self.git("hash-object", "--no-filters", name), name)
        self.assertEqual(self.in_remote("log", "-1", "--format=%B", commit), "Release: VectorCraft v0.28.0")
        self.assertEqual(self.in_remote("rev-parse", f"refs/heads/version/v0.28.0-{commit[:9]}"), commit)
        self.assertEqual(self.in_remote("rev-parse", "release"), self.built, "the release branch stays")
        self.assertIn(commit, summary)

    def test_the_commit_of_an_earlier_draft_keeps_its_branch(self):
        commits = []
        for version in ("0.28.0-rc.1", "0.28.0"):
            self.write(version)
            commits.append(self.run_script()[2])
        kept = self.in_remote("for-each-ref", "--format=%(objectname)", "refs/heads/version/").splitlines()
        self.assertEqual(len(set(commits)), 2)
        self.assertCountEqual(kept, commits)

    def test_a_version_that_the_branch_has_needs_no_commit(self):
        code, _, commit, _ = self.run_script()
        self.assertEqual((code, commit, self.requests), (0, "", []))

    def test_a_refused_branch_is_a_warning(self):
        self.write("0.28.0")
        self.refuses = "refs"
        code, printed, commit, summary = self.run_script()
        self.assertEqual(code, 0)
        self.assertEqual(self.in_remote("rev-parse", f"{commit}^@"), self.built)
        self.assertIn("::warning title=Source of the release::", printed)
        self.assertIn("Resource not accessible%0Aby integration", printed)
        self.assertIn(f"The branch version/v0.28.0-{commit[:9]} was not made.", summary)

    def test_a_refused_commit_and_another_changed_file_are_errors(self):
        self.write("0.28.0")
        self.refuses = "commits"
        code, printed, commit, _ = self.run_script()
        self.assertEqual((code, commit), (1, ""))
        self.assertIn("::error title=Source of the release::Resource not accessible%0Aby integration", printed)
        self.refuses, self.requests = None, []
        Path("main.rs").write_text("", encoding="utf-8")
        code, printed, commit, _ = self.run_script()
        self.assertEqual((code, commit, self.requests), (1, "", []))
        self.assertIn("main.rs", printed)


if __name__ == "__main__":
    unittest.main()
