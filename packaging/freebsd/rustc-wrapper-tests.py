#!/usr/bin/env python3
"""Checks for packaging/freebsd/rustc-wrapper.py with a stand-in compiler; no Rust build."""
import fcntl
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import textwrap
import unittest

WRAPPER = Path(__file__).resolve().parent / "rustc-wrapper.py"
LOCK_NAME = ".rustc-wrapper.lock"

# Prints "ready" and the value of CARGO_BIN_EXE_demo-cli, then exits when its stdin closes.
STAND_IN = textwrap.dedent(
    """
    import os, sys
    print("ready", os.environ.get("CARGO_BIN_EXE_demo-cli", "<unset>"), flush=True)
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

    def start(self, *rustc_args):
        """Run the wrapper around the stand-in; returns once the stand-in is running."""
        env = dict(os.environ, CARGO_TARGET_DIR=str(self.target), **{"CARGO_BIN_EXE_demo-cli": "/bin/demo"})
        process = subprocess.Popen(
            [sys.executable, str(WRAPPER), sys.executable, str(self.stand_in), *rustc_args],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            env=env,
            text=True,
        )
        self.addCleanup(self.finish, process)
        line = process.stdout.readline().split()
        self.assertEqual(line[0], "ready")
        return process, line[1]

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

    def test_other_crates_compile_together_but_not_beside_a_large_one(self):
        self.start("--crate-name", "vectorcraft_geom", "--crate-type", "lib")
        self.assertTrue(self.can_lock(fcntl.LOCK_SH))
        self.assertFalse(self.can_lock(fcntl.LOCK_EX))

    def test_an_invocation_without_a_crate_takes_no_lock(self):
        self.start("-vV")
        self.assertFalse((self.target / LOCK_NAME).exists())

    def test_the_lock_ends_with_the_compiler(self):
        process, _ = self.start("--crate-name", "vectorcraft_ui_egui")
        self.finish(process)
        self.assertEqual(process.returncode, 0)
        self.assertTrue(self.can_lock(fcntl.LOCK_EX))

    def test_environment_names_with_a_hyphen_reach_the_compiler(self):
        _, value = self.start("--crate-name", "it", "--test")
        self.assertEqual(value, "/bin/demo")


if __name__ == "__main__":
    unittest.main()
