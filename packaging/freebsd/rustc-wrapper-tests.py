#!/usr/bin/env python3
"""Checks for packaging/freebsd/rustc-wrapper.py with a stand-in compiler; no Rust build."""
import fcntl
import importlib.util
import os
from pathlib import Path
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

    def can_lock(self, mode):
        fd = os.open(self.target / LOCK_NAME, os.O_RDONLY)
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
        spec = importlib.util.spec_from_file_location("rustc_wrapper", WRAPPER)
        wrapper = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(wrapper)

        self.addCleanup(os.chdir, os.getcwd())
        env = {"CARGO_TARGET_DIR": "relative-target", "TMPDIR": "../tmp"}
        for name in ("first", "second"):
            with self.subTest(directory=name):
                root = Path(self.dir.name) / name
                package = root / "package"
                package.mkdir(parents=True)
                (root / "tmp").mkdir()
                os.chdir(package)
                with patch.dict(os.environ, env), patch.object(tempfile, "tempdir", None):
                    self.assertEqual(wrapper.lock_path(env), Path("/tmp/.rustc-wrapper.lock"))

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
