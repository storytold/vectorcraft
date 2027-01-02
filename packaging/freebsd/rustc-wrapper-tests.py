#!/usr/bin/env python3
"""Checks for packaging/freebsd/rustc-wrapper.py with a stand-in compiler; no Rust build."""
import fcntl
import importlib.util
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import textwrap
import unittest
from unittest.mock import patch

WRAPPER = Path(__file__).resolve().parent / "rustc-wrapper.py"
LOCK_NAME = ".rustc-wrapper.lock"

# Prints "ready", the value of CARGO_BIN_EXE_demo-cli and the number of tokens it can take from the
# jobserver CARGO_MAKEFLAGS names ("<none>" without one), then exits when its stdin closes.
STAND_IN = textwrap.dedent(
    """
    import os, re, sys
    tokens = "<none>"
    auth = re.search(r"--jobserver-auth=(\\d+),(\\d+)", os.environ.get("CARGO_MAKEFLAGS", ""))
    if auth:
        read_fd, write_fd = int(auth.group(1)), int(auth.group(2))
        os.set_blocking(read_fd, False)
        try:
            taken = os.read(read_fd, 4096)
        except BlockingIOError:
            taken = b""
        os.write(write_fd, taken)
        tokens = str(len(taken))
    print("ready", os.environ.get("CARGO_BIN_EXE_demo-cli", "<unset>"), tokens, flush=True)
    sys.stdin.read()
    """
)


def load_wrapper():
    """Import rustc-wrapper.py as a module."""
    spec = importlib.util.spec_from_file_location("rustc_wrapper", WRAPPER)
    wrapper = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(wrapper)
    return wrapper


class RustcWrapperTests(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        self.target = Path(self.dir.name) / "target"
        self.stand_in = Path(self.dir.name) / "stand_in.py"
        self.stand_in.write_text(STAND_IN)

    def start(self, *rustc_args, env=None, pass_fds=()):
        """Run the wrapper around the stand-in; returns the process and the stand-in's report once it runs.

        `env` adds to or replaces the environment, which otherwise has no jobserver and no
        CARGO_BUILD_JOBS.
        """
        full_env = {name: value for name, value in os.environ.items() if name not in ("CARGO_MAKEFLAGS", "MAKEFLAGS", "MFLAGS", "CARGO_BUILD_JOBS")}
        full_env.update({"CARGO_TARGET_DIR": str(self.target), "CARGO_BIN_EXE_demo-cli": "/bin/demo"})
        full_env.update(env or {})
        process = subprocess.Popen(
            [sys.executable, str(WRAPPER), sys.executable, str(self.stand_in), *rustc_args],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            env=full_env,
            pass_fds=pass_fds,
            text=True,
        )
        self.addCleanup(self.finish, process)
        line = process.stdout.readline().split()
        self.assertEqual(line[0], "ready")
        return process, line[1], line[2]

    def run_once(self, *rustc_args, env=None):
        """Run the wrapper around a compiler that prints "compiled"; returns the finished process."""
        full_env = dict(os.environ, CARGO_TARGET_DIR=str(self.target))
        full_env.update(env or {})
        return subprocess.run(
            [sys.executable, str(WRAPPER), sys.executable, "-c", "print('compiled')", *rustc_args],
            env=full_env,
            capture_output=True,
            text=True,
        )

    def cargo_jobserver(self, tokens):
        """A jobserver pipe holding `tokens` tokens, and the CARGO_MAKEFLAGS that names it."""
        read_fd, write_fd = os.pipe()
        self.addCleanup(os.close, read_fd)
        self.addCleanup(os.close, write_fd)
        os.write(write_fd, b"|" * tokens)
        flags = f"-j --jobserver-fds={read_fd},{write_fd} --jobserver-auth={read_fd},{write_fd}"
        return flags, (read_fd, write_fd)

    def finish(self, process):
        if process.poll() is None:
            process.stdin.close()
            process.wait()
        process.stdout.close()

    def can_lock(self, mode, path=None):
        fd = os.open(path or self.target / LOCK_NAME, os.O_RDONLY)
        try:
            fcntl.flock(fd, mode | fcntl.LOCK_NB)
            return True
        except BlockingIOError:
            return False
        finally:
            os.close(fd)

    def test_a_large_crate_compiles_alone(self):
        self.start("--crate-name", "vectorcraft_engine", "--test")
        self.assertFalse(self.can_lock(fcntl.LOCK_SH))

    def test_a_relative_target_dir_uses_the_same_lock_from_different_working_directories(self):
        wrapper = load_wrapper()
        self.addCleanup(os.chdir, os.getcwd())
        root = Path(self.dir.name).resolve()
        first = root / "first" / "package"
        second = root / "second" / "package"
        env = {"CARGO_TARGET_DIR": "relative-target", "TMPDIR": "../tmp"}
        paths = []
        for package in (first, second):
            package.mkdir(parents=True)
            (package.parent / "tmp").mkdir()
            os.chdir(package)
            paths.append(wrapper.lock_path(env))
        self.assertTrue(paths[0].is_absolute())
        self.assertEqual(paths[0], paths[1])

        temp = root / "tmp"
        temp.mkdir()
        env["TMPDIR"] = str(temp)
        os.chdir(first)
        path = wrapper.lock_path(env)
        fd = wrapper.take_lock(env, True)
        try:
            os.chdir(second)
            self.assertEqual(path, wrapper.lock_path(env))
            self.assertFalse(self.can_lock(fcntl.LOCK_SH, path))
        finally:
            os.close(fd)
        self.assertTrue(self.can_lock(fcntl.LOCK_SH, path))

    def test_without_a_target_dir_the_lock_is_in_a_private_folder_in_an_absolute_tmpdir(self):
        temp = Path(self.dir.name) / "tmp"
        temp.mkdir()
        self.start("--crate-name", "vectorcraft_engine", env={"CARGO_TARGET_DIR": "", "TMPDIR": str(temp)})
        folder = temp / f"rustc-wrapper-{os.geteuid()}"
        self.assertEqual(stat.S_IMODE(os.lstat(folder).st_mode), 0o700)
        self.assertFalse(self.can_lock(fcntl.LOCK_SH, folder / LOCK_NAME))

    def test_a_tmpdir_that_cannot_be_inspected_falls_back_to_tmp(self):
        wrapper = load_wrapper()
        with patch.object(wrapper.Path, "is_dir", side_effect=PermissionError):
            folder = wrapper.private_folder({"TMPDIR": "/inaccessible/tmp"})
        self.assertEqual(folder, Path("/tmp") / f"rustc-wrapper-{os.geteuid()}")

    def test_a_tmpdir_without_write_or_search_access_falls_back_to_tmp(self):
        wrapper = load_wrapper()
        temp = Path(self.dir.name).resolve() / "tmp"
        temp.mkdir()
        with patch.object(wrapper.os, "access", return_value=False):
            folder = wrapper.private_folder({"TMPDIR": str(temp)})
        self.assertEqual(folder, Path("/tmp") / f"rustc-wrapper-{os.geteuid()}")

    def test_an_absolute_target_dir_keeps_its_mode_where_the_private_folder_would_be(self):
        temp = Path(self.dir.name) / "tmp"
        target = temp / f"rustc-wrapper-{os.geteuid()}"
        target.mkdir(parents=True)
        target.chmod(0o755)
        self.start("--crate-name", "vectorcraft_geom", env={"CARGO_TARGET_DIR": str(target), "TMPDIR": str(temp)})
        self.assertEqual(stat.S_IMODE(os.lstat(target).st_mode), 0o755)

    def test_the_lock_file_in_the_private_folder_is_created_for_its_owner_only(self):
        temp = Path(self.dir.name) / "tmp"
        temp.mkdir()
        self.start("--crate-name", "vectorcraft_geom", env={"CARGO_TARGET_DIR": "", "TMPDIR": str(temp)})
        lock = temp / f"rustc-wrapper-{os.geteuid()}" / LOCK_NAME
        self.assertEqual(stat.S_IMODE(os.lstat(lock).st_mode), 0o600)

    def test_a_private_folder_with_group_or_other_permissions_stops_the_compile(self):
        temp = Path(self.dir.name).resolve() / "tmp"
        folder = temp / f"rustc-wrapper-{os.geteuid()}"
        folder.mkdir(parents=True)
        folder.chmod(0o755)
        result = self.run_once("--crate-name", "vectorcraft_geom", env={"CARGO_TARGET_DIR": "", "TMPDIR": str(temp)})
        self.assertEqual(result.returncode, 2)
        self.assertNotIn("compiled", result.stdout)
        self.assertIn(f"{folder} has mode 0755", result.stderr)
        self.assertEqual(stat.S_IMODE(os.lstat(folder).st_mode), 0o755)

    def test_a_symbolic_link_in_place_of_the_private_folder_stops_the_compile(self):
        temp = Path(self.dir.name) / "tmp"
        elsewhere = Path(self.dir.name) / "elsewhere"
        temp.mkdir()
        elsewhere.mkdir()
        (temp / f"rustc-wrapper-{os.geteuid()}").symlink_to(elsewhere)
        result = self.run_once("--crate-name", "vectorcraft_geom", env={"CARGO_TARGET_DIR": "", "TMPDIR": str(temp)})
        self.assertEqual(result.returncode, 2)
        self.assertNotIn("compiled", result.stdout)
        self.assertFalse((elsewhere / LOCK_NAME).exists())

    def test_a_private_folder_of_another_user_is_refused(self):
        wrapper = load_wrapper()
        folder = Path(self.dir.name) / "other"
        folder.mkdir(mode=0o700)
        with patch.object(wrapper.os, "geteuid", return_value=os.geteuid() + 1):
            with self.assertRaisesRegex(OSError, "belongs to user"):
                wrapper.open_private_folder(folder)

    def test_a_symbolic_link_in_place_of_the_lock_file_stops_the_compile(self):
        elsewhere = Path(self.dir.name) / "elsewhere"
        self.target.mkdir()
        (self.target / LOCK_NAME).symlink_to(elsewhere)
        result = self.run_once("--crate-name", "vectorcraft_geom")
        self.assertEqual(result.returncode, 2)
        self.assertNotIn("compiled", result.stdout)
        self.assertFalse(elsewhere.exists())

    def test_other_crates_compile_together_but_not_beside_a_large_one(self):
        self.start("--crate-name", "vectorcraft_geom", "--crate-type", "lib")
        self.assertTrue(self.can_lock(fcntl.LOCK_SH))
        self.assertFalse(self.can_lock(fcntl.LOCK_EX))

    def test_an_invocation_without_a_crate_takes_no_lock(self):
        self.start("-vV")
        self.assertFalse((self.target / LOCK_NAME).exists())

    def test_the_lock_ends_with_the_compiler(self):
        process, _, _ = self.start("--crate-name", "vectorcraft_ui_egui")
        self.finish(process)
        self.assertEqual(process.returncode, 0)
        self.assertTrue(self.can_lock(fcntl.LOCK_EX))

    def test_environment_names_with_a_hyphen_reach_the_compiler(self):
        _, value, _ = self.start("--crate-name", "it", "--test")
        self.assertEqual(value, "/bin/demo")

    def test_a_large_crate_gets_a_token_for_every_job_but_its_own(self):
        # Cargo's own jobserver has no free token, as when the other job slots wait for the lock.
        flags, fds = self.cargo_jobserver(0)
        _, _, tokens = self.start("--crate-name", "vectorcraft_engine", env={"CARGO_BUILD_JOBS": "4", "CARGO_MAKEFLAGS": flags}, pass_fds=fds)
        self.assertEqual(tokens, "3")

    def test_a_negative_job_count_counts_back_from_the_cpus(self):
        cpus = os.cpu_count() or 1
        _, _, tokens = self.start("--crate-name", "vectorcraft_ui_egui", "--test", env={"CARGO_BUILD_JOBS": "-1"})
        self.assertEqual(tokens, str(max(1, cpus - 1) - 1))

    def test_a_large_crate_keeps_cargos_jobserver_without_a_job_count(self):
        flags, fds = self.cargo_jobserver(1)
        _, _, tokens = self.start("--crate-name", "vectorcraft_engine", env={"CARGO_MAKEFLAGS": flags}, pass_fds=fds)
        self.assertEqual(tokens, "1")

    def test_other_crates_keep_cargos_jobserver(self):
        flags, fds = self.cargo_jobserver(2)
        _, _, tokens = self.start("--crate-name", "vectorcraft_geom", env={"CARGO_BUILD_JOBS": "4", "CARGO_MAKEFLAGS": flags}, pass_fds=fds)
        self.assertEqual(tokens, "2")

    def test_a_bad_job_count_stops_a_large_compile(self):
        for value in ("0", "four"):
            with self.subTest(value=value):
                result = subprocess.run(
                    [sys.executable, str(WRAPPER), sys.executable, "-c", "print('compiled')", "--crate-name", "vectorcraft_engine"],
                    env=dict(os.environ, CARGO_TARGET_DIR=str(self.target), CARGO_BUILD_JOBS=value),
                    capture_output=True,
                    text=True,
                )
                self.assertEqual(result.returncode, 2)
                self.assertNotIn("compiled", result.stdout)
                self.assertIn("CARGO_BUILD_JOBS", result.stderr)


if __name__ == "__main__":
    unittest.main()
