"""Which earlier build the Windows run starts from, and what is left of it before Cargo runs."""
import contextlib
import importlib.util
import io
import itertools
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[3]
SCRIPTS = ROOT / ".github/scripts"
spec = importlib.util.spec_from_file_location("earlier_build", SCRIPTS / "earlier_build.py")
earlier_build = importlib.util.module_from_spec(spec)
spec.loader.exec_module(earlier_build)

# `vectorcraft-x-y` comes from a git repository, and its name begins with that of a package from here.
LOCK = """version = 4

[[package]]
name = "serde"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "vectorcraft-x"
version = "0.1.0"
dependencies = [
 "serde",
]

[[package]]
name = "vectorcraft-x-y"
version = "0.1.0"
source = "git+https://github.com/owner/libs.git?rev=1#1"

[[package]]
name = "xtask"
version = "0.1.0"

[[patch.unused]]
name = "other"
version = "0.1.0"
source = "git+https://github.com/owner/other.git?rev=1#1"
"""
DOWNLOADS = ("registry/index", "registry/cache", "git/db")
VERSIONS = {"clang-cl": "clang 18\n","nasm": "NASM 2.16\n", "rustc": "rustc 1.95\nhost: linux\n"}
WARM = "The build starts from the earlier one. 2 packages of this repository are compiled again."
COLD = "::warning::The build starts from nothing, because the earlier build cannot be used: "


def artifact(run, created="2027-01-01T10:00:00Z", branch="main", head=1, size=1000, expired=False):
    origin = {"id": run, "repository_id": 1, "head_repository_id": head, "head_branch": branch}
    return {"id": 100 + run, "created_at": created, "expired": expired, "size_in_bytes": size, "workflow_run": origin}


def workflow_steps(job, next_job):
    """The text of each named step of a job of windows-tests.yml."""
    workflow = (ROOT / ".github/workflows/windows-tests.yml").read_text(encoding="utf-8")
    text = workflow.split(f"\n  {job}:\n", 1)[1].split(f"\n  {next_job}:\n", 1)[0]
    return dict(step.split("\n", 1) for step in text.split("      - name: ")[1:])


def command_of(step):
    """The shell text that a step runs."""
    first, *lines = step.split("        run: ", 1)[1].splitlines()
    return first if first != "|" else "\n".join(itertools.takewhile(lambda line: line.startswith(" " * 10), lines))


class FindTests(unittest.TestCase):
    def run_for(self, *artifacts, event="workflow_dispatch", ref="topic"):
        """The run of the chosen build, when GitHub's answer has one artifact on each page."""
        pages = [{"artifacts": [artifact]} for artifact in artifacts]
        build = earlier_build.fitting_build(pages, {"GITHUB_EVENT_NAME": event, "GITHUB_REF_NAME": ref})
        return None if build is None else build["workflow_run"]["id"]

    def test_the_newest_build_of_this_repository_is_taken(self):
        early, late = artifact(1), artifact(2, created="2027-01-01T11:00:00Z")
        self.assertEqual(self.run_for(early, late), 2)
        self.assertEqual(self.run_for(late, early), 2)

    def test_a_build_that_does_not_fit_gives_way_to_an_older_one(self):
        newer = "2027-01-01T11:00:00Z"
        refused = {
            "a fork's main": artifact(2, newer, head=2),
            "a deleted fork": artifact(2, newer, head=None),
            "another branch": artifact(2, newer, branch="other"),
            "expired": artifact(2, newer, expired=True),
            "too large": artifact(2, newer, size=earlier_build.SIZE_LIMIT + 1),
            "no run": artifact(2, newer) | {"workflow_run": None},
        }
        for reason, unfit in refused.items():
            with self.subTest(reason):
                self.assertEqual(self.run_for(unfit, artifact(1)), 1)
                self.assertIsNone(self.run_for(unfit))
        self.assertEqual(self.run_for(artifact(2, newer, size=earlier_build.SIZE_LIMIT), artifact(1)), 2)

    def test_a_pull_request_takes_no_build_of_its_own_branch(self):
        own = artifact(1, branch="topic")
        self.assertEqual(self.run_for(own), 1)
        self.assertIsNone(self.run_for(own, event="pull_request"))

    @unittest.skipIf(os.name == "nt", "the job runs on Linux")
    def test_the_step_of_the_workflow_reads_every_page_and_names_the_artifact_and_its_run(self):
        command = command_of(workflow_steps("libraries", "more-libraries")["Find an earlier build"])
        for artifacts, expected in (([artifact(6, branch="other"), artifact(7)], "artifact=107\nrun=7\n"), ([], "")):
            with self.subTest(expected), tempfile.TemporaryDirectory() as folder:
                base = Path(folder)
                pages = [{"total_count": len(artifacts), "artifacts": [artifact]} for artifact in artifacts]
                (base / "pages.json").write_text(json.dumps(pages or [{"total_count": 0, "artifacts": []}]), encoding="utf-8")
                gh = base / "programs/gh"
                gh.parent.mkdir()
                gh.write_text('#!/bin/sh\necho "$*" > "$RUNNER_TEMP/call"\ncat "$RUNNER_TEMP/pages.json"\n', encoding="utf-8")
                gh.chmod(0o755)
                environment = os.environ | {
                    "PATH": f"{gh.parent}{os.pathsep}{os.environ['PATH']}", "RUNNER_TEMP": folder, "GITHUB_REPOSITORY": "o/r",
                    "GITHUB_OUTPUT": str(base / "output"), "GITHUB_EVENT_NAME": "push", "GITHUB_REF_NAME": "main",
                }
                subprocess.run(["bash", "-e", "-c", command], cwd=ROOT, env=environment, capture_output=True, check=True)
                self.assertEqual((base / "output").read_text(encoding="utf-8"), expected)
                self.assertEqual(
                    (base / "call").read_text(encoding="utf-8"),
                    "api --paginate --slurp repos/o/r/actions/artifacts?name=more-libraries&per_page=100\n",
                )


class Checkout(unittest.TestCase):
    """Each test of a subclass runs in the root of a small checkout, with a Windows SDK and a Cargo home beside it."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.base = Path(folder.name).resolve()
        self.checkout = self.base / "checkout"
        self.home = self.base / "cargo"
        self.archive = self.base / "build.tar.zst"
        self.write(self.checkout / "Cargo.lock", LOCK)
        self.write(self.base / "windows/sdk/include/windows.h", "header")
        self.environment = {
            "CARGO_HOME": str(self.home),
            earlier_build.COMPILER: str(self.base / "windows/bin/clang-cl"),
        }
        self.addCleanup(os.chdir, Path.cwd())
        os.chdir(self.checkout)

    @staticmethod
    def write(path, text):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def write_build(self):
        """The files that an archive holds."""
        for folder in earlier_build.UNITS:
            for package in ("serde", "vectorcraft-x", "vectorcraft-x-y", "xtask"):
                self.write(self.checkout / folder / package / "0123456789abcdef/unit", package)
        self.write(self.checkout / ".ci-cache-meta/commit", "1\n")
        for name in DOWNLOADS:
            self.write(self.home / name / "file", name)

    def assert_only_other_crates(self):
        for folder in earlier_build.UNITS:
            self.assertEqual(sorted(os.listdir(folder)), ["serde", "vectorcraft-x-y"])
            self.assertEqual(Path(folder, "serde/0123456789abcdef/unit").read_text(encoding="utf-8"), "serde")
        self.assertEqual(Path(".ci-cache-meta/commit").read_text(encoding="utf-8"), "1\n")
        self.assertEqual(sorted(str(path.parent.relative_to(self.home)) for path in self.home.rglob("file")), sorted(DOWNLOADS))

    def assert_nothing_left(self):
        self.assertEqual([name for name in os.listdir(self.checkout) if name in ("target", ".ci-cache-meta")], [])
        self.assertEqual([path for path in self.home.rglob("*") if path.is_file()], [])
        self.assertFalse(self.archive.exists())


class StartTests(Checkout):
    def tools(self):
        return earlier_build.tools(self.environment, lambda program, _: VERSIONS[Path(program).name])

    def start(self, damage=lambda: None, versions=VERSIONS, marker=None):
        """The lines that `start` prints for an archive with the build of `write_build` after `damage`.
        `marker` gives the tools that the archive names."""
        before = self.tools()

        def script(mode, archive):
            if mode == "tools":
                return before if marker is None else marker()
            self.write_build()
            damage()
            archive.unlink()
            return ""

        printed = io.StringIO()
        with contextlib.redirect_stdout(printed):
            earlier_build.start(self.archive, self.environment, script, lambda program, _: versions[Path(program).name])
        return printed.getvalue().splitlines()

    def test_the_crates_of_this_repository_are_deleted_and_the_others_stay(self):
        self.archive.touch()
        self.assertEqual(self.start(), [WARM])
        self.assert_only_other_crates()

    def test_an_archive_that_is_refused_before_it_is_unpacked_changes_no_other_file(self):
        def no_marker():
            raise earlier_build.BuildError("tar failed")

        kept = [self.checkout / "target/kept", self.checkout / ".ci-cache-meta/kept", *(self.home / name / "kept" for name in DOWNLOADS)]
        for path in kept:
            self.write(path, "kept")
        newer = VERSIONS | {"clang-cl": "clang 19\n"}
        cases = (
            (False, VERSIONS, None, "the archive is missing"),
            (True, VERSIONS, no_marker, "it does not say which tools it was built with: tar failed"),
            (True, newer, None, "it was built with other tools (clang-cl: clang 18; now clang-cl: clang 19)"),
        )
        for there, versions, marker, reason in cases:
            with self.subTest(reason):
                if there:
                    self.archive.touch()
                self.assertEqual(self.start(versions=versions, marker=marker), [COLD + reason])
                files = [path for folder in (self.checkout, self.home) for path in folder.rglob("*") if path.is_file()]
                self.assertEqual(sorted(files), sorted([self.checkout / "Cargo.lock", *kept]))
                self.assertFalse(self.archive.exists())

    def test_a_build_that_cannot_be_used_leaves_nothing(self):
        def half_unpacked():
            raise earlier_build.BuildError("the archive\nis cut off")

        host, windows = earlier_build.UNITS
        cases = (
            (half_unpacked, "the archive%0Ais cut off"),
            (lambda: shutil.rmtree(host / "xtask"), f"the units of xtask are not in {host}"),
            (lambda: shutil.rmtree(windows / "xtask"), f"the units of xtask are not in {windows}"),
        )
        for damage, reason in cases:
            with self.subTest(reason):
                self.archive.touch()
                self.assertEqual(self.start(damage), [COLD + reason])
                self.assert_nothing_left()

    def test_tools_tell_builds_apart(self):
        before = self.tools()
        self.assertEqual(before, self.tools())
        self.assertEqual(before.splitlines()[:2], [f"checkout: {self.checkout}", f"cargo home: {self.home}"])
        self.assertEqual(before.splitlines()[3:], ["clang-cl: clang 18","nasm: NASM 2.16", "rustc: rustc 1.95", "rustc: host: linux"])
        header = self.base / "windows/sdk/include/windows.h"
        seen = {before}
        header.write_text("another", encoding="utf-8")
        seen.add(self.tools())
        header.rename(header.with_name("Windows.h.old"))
        seen.add(self.tools())
        self.assertEqual(len(seen), 3)

    @unittest.skipIf(os.name == "nt", "Windows makes symbolic links only for some users")
    def test_the_target_text_of_a_link_counts_and_the_file_may_be_missing(self):
        link = self.base / "windows/sdk/include/Windows.h"
        seen = {self.tools()}
        for target in ("missing.h", "other.h"):
            link.unlink(missing_ok=True)
            link.symlink_to(target)
            seen.add(self.tools())
        self.assertEqual(len(seen), 3)

    def test_tools_need_the_compiler_variable_and_the_sdk(self):
        header = self.base / "windows/sdk/include/windows.h"
        header.unlink()
        with self.assertRaisesRegex(earlier_build.BuildError, "has no files"):
            self.tools()
        shutil.rmtree(self.base / "windows")
        with self.assertRaisesRegex(earlier_build.BuildError, "the Windows SDK is not in"):
            self.tools()
        for compiler in ("", "/bin/clang-cl", "/usr/bin/clang"):
            self.environment[earlier_build.COMPILER] = compiler
            with self.assertRaisesRegex(earlier_build.BuildError, "does not name <root>/bin/clang-cl"):
                self.tools()


def has_gnu_tar_and_zstd():
    programs = [shutil.which(name) for name in ("bash", "tar", "zstd")]
    return None not in programs and "GNU tar" in subprocess.run(["tar", "--version"], capture_output=True, text=True, check=False).stdout


# The workflows run on a system that has both, so a test that is skipped there would hide a fault.
@unittest.skipUnless(has_gnu_tar_and_zstd() or "GITHUB_ACTIONS" in os.environ, "build-output.sh needs GNU tar and zstd")
class ArchiveTests(Checkout):
    """`save` and `start` as the workflow runs them, with programs that only print a version."""

    def setUp(self):
        super().setUp()
        for name in ("build-output.sh", "earlier_build.py"):
            self.write(self.checkout / ".github/scripts" / name, (SCRIPTS / name).read_text(encoding="utf-8"))
        programs = self.base / "programs"
        for name, version in VERSIONS.items():
            self.program(programs / name, version)
        # The compiler of the build is the one that the variable names. This is another one.
        self.program(programs / "clang", "clang 17\n")
        self.program(Path(self.environment[earlier_build.COMPILER]), VERSIONS["clang-cl"])
        path = f"{programs}{os.pathsep}{os.environ['PATH']}"
        self.environment = os.environ | self.environment | {"PATH": path, "RUNNER_TEMP": str(self.base)}

    def program(self, path, version):
        self.write(path, f"#!/bin/sh\nprintf '%s' '{version}'\n")
        path.chmod(0o755)

    def run_step(self, step):
        """Run the command of a step of the workflow in the current folder."""
        command = ["bash", "-e", "-c", command_of(step)]
        return subprocess.run(command, env=self.environment, capture_output=True, text=True, check=True)

    def save(self):
        """Pack the build of `write_build`, and delete the unpacked files."""
        self.write_build()
        result = self.run_step(workflow_steps("more-libraries", "build")["Pack the build"])
        for path in (self.checkout / "target", self.checkout / ".ci-cache-meta", self.home):
            shutil.rmtree(path)
        return result.stderr

    def start(self):
        return self.run_step(workflow_steps("libraries", "more-libraries")["Start from the earlier build"]).stdout.splitlines()

    def assert_refused(self, reason):
        lines = self.start()
        self.assertEqual([line.startswith(COLD + reason) for line in lines], [True], lines)
        self.assert_nothing_left()

    def test_a_saved_build_is_started_from(self):
        self.save()
        self.assertEqual(self.start(), [WARM])
        self.assert_only_other_crates()
        self.assertFalse(self.archive.exists())

    def test_a_cut_off_archive_leaves_nothing(self):
        self.save()
        packed = self.archive.read_bytes()
        self.archive.write_bytes(packed[: len(packed) // 2])
        self.assert_refused("")

    def test_a_build_by_another_compiler_is_refused(self):
        self.save()
        self.program(Path(self.environment[earlier_build.COMPILER]), "clang 19\n")
        self.assert_refused("it was built with other tools (clang-cl: clang 18; now clang-cl: clang 19)")

    def test_a_build_of_another_checkout_is_not_unpacked(self):
        self.save()
        moved = self.checkout.rename(self.base / "moved")
        os.chdir(moved)
        self.assertEqual([line.startswith(COLD) for line in self.start()], [True])
        self.assertFalse(self.checkout.exists())
        self.assertFalse((moved / "target").exists())
        self.assertFalse(self.home.exists())

    def test_a_build_whose_tools_cannot_be_read_still_serves_the_next_job(self):
        sdk = self.base / "windows/sdk"
        sdk.rename(sdk.with_name("away"))
        self.assertIn("::warning::Later runs cannot start from this build", self.save())
        sdk.with_name("away").rename(sdk)
        packed = self.archive.read_bytes()
        self.assert_refused("it does not say which tools it was built with")
        self.archive.write_bytes(packed)
        self.run_step(workflow_steps("more-libraries", "build")["Unpack the build"])
        self.assertEqual(Path(".ci-cache-meta/commit").read_text(encoding="utf-8"), "1\n")
        self.assertTrue((earlier_build.UNITS[1] / "xtask/0123456789abcdef/unit").is_file())


class WorkflowTests(unittest.TestCase):
    def test_the_first_build_job_looks_for_a_build_before_it_compiles(self):
        steps = workflow_steps("libraries", "more-libraries")
        wanted = ["Set up the build for Windows", "Find an earlier build", "Download the earlier build",
                  "Start from the earlier build", "Restore the file times", "Add swap", "Build"]
        self.assertEqual([name for name in steps if name in wanted], wanted)
        self.assertIn("        if: github.event_name != 'schedule'\n", steps["Find an earlier build"])
        for name in wanted[2:5]:
            self.assertIn("        if: steps.earlier.outputs.run != ''\n", steps[name])
        # The download takes the artifact that `find` chose to the folder where `start` looks for it.
        for line in ("artifact-ids: ${{ steps.earlier.outputs.artifact }}", "run-id: ${{ steps.earlier.outputs.run }}", "path: ${{ runner.temp }}"):
            self.assertIn(f"          {line}\n", steps["Download the earlier build"])
