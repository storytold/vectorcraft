#!/usr/bin/env python3
"""Checks for packaging/freebsd/rustc-wrapper.py with a stand-in compiler; no Rust build."""
import fcntl
import importlib.util
import os
from pathlib import Path
import re
import select
import stat
import subprocess
import sys
import tempfile
import textwrap
import unittest
from unittest.mock import patch

WRAPPER = Path(__file__).resolve().parent / "rustc-wrapper.py"
RUSTC_LOCK = WRAPPER.parents[2] / "xtask" / "src" / "rustc_lock.rs"
QUEUE_NAME = ".rustc-wrapper-queue.lock"
SHARE_NAMES = [f".rustc-wrapper-gib-{number}.lock" for number in range(1, 15)]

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

    def launch(self, *rustc_args, env=None, pass_fds=()):
        """Run the wrapper around the stand-in; returns the process.

        `env` adds to or replaces the environment, which otherwise has no jobserver.
        """
        full_env = {name: value for name, value in os.environ.items() if name not in ("CARGO_MAKEFLAGS", "MAKEFLAGS", "MFLAGS")}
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
        self.addCleanup(self.stop, process)
        return process

    def report(self, process):
        """Wait until the stand-in runs; returns the two values it prints."""
        line = process.stdout.readline().split()
        self.assertEqual(line[:1], ["ready"])
        return line[1], line[2]

    def start(self, *rustc_args, env=None, pass_fds=()):
        """Run the wrapper around the stand-in; returns the process and the stand-in's report once it runs."""
        process = self.launch(*rustc_args, env=env, pass_fds=pass_fds)
        return process, *self.report(process)

    def start_waiting(self, jobserver, *rustc_args):
        """Start a compile that has to wait, and take the token that it returns to the empty `jobserver`."""
        flags, fds = jobserver
        process = self.launch(*rustc_args, env={"CARGO_MAKEFLAGS": flags}, pass_fds=fds)
        # The pipe or the output becomes readable first, also when the wrapper fails.
        readable, _, _ = select.select([fds[0], process.stdout], [], [])
        self.assertEqual(readable, [fds[0]], "the compile started or failed instead of waiting")
        self.assertEqual(os.read(fds[0], 2), b"|")
        return process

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
        """Let the stand-in end, and wait for it."""
        process.stdin.close()
        self.assertEqual(process.wait(), 0)

    def stop(self, process):
        """End a process that a test left running or waiting."""
        if process.poll() is None:
            process.kill()
            process.wait()
        process.stdin.close()
        process.stdout.close()

    def can_lock(self, path):
        fd = os.open(path, os.O_RDONLY)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return True
        except BlockingIOError:
            return False
        finally:
            os.close(fd)

    def reserved(self, folder=None):
        """The GiB that the running compiles hold."""
        return [self.can_lock((folder or self.target) / name) for name in SHARE_NAMES].count(False)

    def test_the_numbers_are_those_of_xtask(self):
        wrapper = load_wrapper()
        source = RUSTC_LOCK.read_text(encoding="utf-8")
        numbers = {name: int(value) for name, value in re.findall(r"^const (LIMIT|DEFAULT|TEST_CRATE): usize = (\d+);$", source, re.M)}
        self.assertEqual(numbers, {"LIMIT": wrapper.LIMIT, "DEFAULT": wrapper.DEFAULT, "TEST_CRATE": wrapper.TEST_CRATE})
        table = re.search(r"^const LARGE: [^=]+= &\[\n(.*?)^\];$", source, re.M | re.S).group(1)
        rows = [re.fullmatch(r'\("(\w+)", Unit::(\w+), (\w+)\),', line.strip()) for line in table.splitlines()]
        self.assertNotIn(None, rows, table)
        large = {(row[1], row[2]): numbers["LIMIT"] if row[3] == "LIMIT" else int(row[3]) for row in rows}
        self.assertEqual(large, wrapper.LARGE)
        rule = re.findall(r'\bn\.(\w+)\("(\w+)"\)', source)
        self.assertEqual(rule, [("contains", "_tests_"), ("ends_with", "_tests")])

    def test_each_compile_reserves_the_memory_of_its_kind(self):
        wrapper = load_wrapper()
        for args, gib in (
            (["--crate-name", "vectorcraft_engine", "--crate-type", "lib"], 6),
            (["--crate-name", "vectorcraft_engine", "--test"], 10),
            (["--test", "--crate-name", "vectorcraft_ui_egui"], 14),
            (["--crate-name", "vectorcraft_doc"], 3),
            (["--crate-name", "vectorcraft_new_tests_area", "--test"], 4),
            (["--crate-name", "vectorcraft_new_tests", "--test"], 4),
            (["--crate-name", "vectorcraft_new_tests_area"], 3),
            (["--crate-name", "vectorcraft_contests", "--test"], 3),
            (["--crate-name", "it", "--test"], 3),
            (["--crate-name", "___", "--print", "cfg"], None),
            (["-vV"], None),
            (["--crate-name"], None),
        ):
            with self.subTest(args=args):
                self.assertEqual(wrapper.weight(args), gib)

    def test_compiles_run_together_while_their_memory_fits(self):
        self.start("--crate-name", "vectorcraft_new_tests_first", "--test")
        self.assertEqual(self.reserved(), 4)
        self.start("--crate-name", "vectorcraft_new_tests_second", "--test")
        self.assertEqual(self.reserved(), 8)
        self.start("--crate-name", "vectorcraft_engine")
        self.assertEqual(self.reserved(), 14)
        self.assertTrue(self.can_lock(self.target / QUEUE_NAME))

    def test_a_compile_waits_until_its_memory_is_free(self):
        jobserver = self.cargo_jobserver(0)
        write_fd = jobserver[1][1]
        first, _, _ = self.start("--crate-name", "vectorcraft_geom")
        large = self.start_waiting(jobserver, "--crate-name", "vectorcraft_ui_egui", "--test")
        self.finish(first)
        # The compile takes one token for itself, and rustc finds the other.
        os.write(write_fd, b"||")
        self.assertEqual(self.report(large), ("/bin/demo", "1"))
        self.assertEqual(self.reserved(), 14)

    def test_a_compile_waits_for_the_queue_also_when_memory_is_free(self):
        self.target.mkdir()
        jobserver = self.cargo_jobserver(0)
        queue = os.open(self.target / QUEUE_NAME, os.O_RDONLY | os.O_CREAT, 0o600)
        try:
            fcntl.flock(queue, fcntl.LOCK_EX)
            waiting = self.start_waiting(jobserver, "--crate-name", "vectorcraft_geom")
            self.assertEqual(self.reserved(), 0)
        finally:
            os.close(queue)
        os.write(jobserver[1][1], b"|")
        self.assertEqual(self.report(waiting), ("/bin/demo", "0"))
        self.assertEqual(self.reserved(), 3)

    def test_a_small_compile_does_not_pass_a_large_one_that_waits(self):
        jobserver = self.cargo_jobserver(0)
        write_fd = jobserver[1][1]
        first, _, _ = self.start("--crate-name", "vectorcraft_geom")
        large = self.start_waiting(jobserver, "--crate-name", "vectorcraft_ui_egui", "--test")
        small = self.start_waiting(jobserver, "--crate-name", "vectorcraft_color")
        self.finish(first)
        os.write(write_fd, b"|")
        self.assertEqual(self.report(large), ("/bin/demo", "0"))
        self.assertEqual(self.reserved(), 14)
        self.finish(large)
        os.write(write_fd, b"|")
        self.assertEqual(self.report(small), ("/bin/demo", "0"))
        self.assertEqual(self.reserved(), 3)

    def test_a_relative_target_dir_uses_the_same_locks_from_different_working_directories(self):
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
            paths.append(wrapper.lock_folder(env)[0])
        self.assertTrue(paths[0].is_absolute())
        self.assertEqual(paths[0], paths[1])

        temp = root / "tmp"
        temp.mkdir()
        env["TMPDIR"] = str(temp)
        os.chdir(first)
        folder = wrapper.lock_folder(env)[0]
        held = wrapper.reserve(env, 6)
        try:
            os.chdir(second)
            self.assertEqual(folder, wrapper.lock_folder(env)[0])
            self.assertEqual(self.reserved(folder), 6)
        finally:
            for fd in held:
                os.close(fd)
        self.assertEqual(self.reserved(folder), 0)

    def test_without_a_target_dir_the_locks_are_in_a_private_folder_in_an_absolute_tmpdir(self):
        temp = Path(self.dir.name) / "tmp"
        temp.mkdir()
        self.start("--crate-name", "vectorcraft_engine", env={"CARGO_TARGET_DIR": "", "TMPDIR": str(temp)})
        folder = temp / f"rustc-wrapper-{os.geteuid()}"
        self.assertEqual(stat.S_IMODE(os.lstat(folder).st_mode), 0o700)
        self.assertEqual(self.reserved(folder), 6)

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

    def test_a_target_dir_that_cannot_be_listed_holds_the_locks(self):
        self.target.mkdir()
        self.addCleanup(self.target.chmod, 0o700)
        self.target.chmod(0o300)
        self.start("--crate-name", "vectorcraft_geom")
        self.assertEqual(self.reserved(), 3)

    def test_the_lock_files_in_the_private_folder_are_created_for_their_owner_only(self):
        temp = Path(self.dir.name) / "tmp"
        temp.mkdir()
        self.start("--crate-name", "vectorcraft_geom", env={"CARGO_TARGET_DIR": "", "TMPDIR": str(temp)})
        files = (temp / f"rustc-wrapper-{os.geteuid()}").iterdir()
        modes = {file.name: stat.S_IMODE(os.lstat(file).st_mode) for file in files}
        self.assertEqual(modes, dict.fromkeys([QUEUE_NAME, *SHARE_NAMES], 0o600))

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
        self.assertEqual(list(elsewhere.iterdir()), [])

    def test_a_private_folder_of_another_user_is_refused(self):
        wrapper = load_wrapper()
        folder = Path(self.dir.name) / "other"
        folder.mkdir(mode=0o700)
        with patch.object(wrapper.os, "geteuid", return_value=os.geteuid() + 1):
            with self.assertRaisesRegex(OSError, "belongs to user"):
                wrapper.open_private_folder(folder)

    def test_a_symbolic_link_in_place_of_a_lock_file_stops_the_compile(self):
        elsewhere = Path(self.dir.name) / "elsewhere"
        self.target.mkdir()
        for name in (QUEUE_NAME, SHARE_NAMES[-1]):
            with self.subTest(name=name):
                lock = self.target / name
                lock.unlink(missing_ok=True)
                lock.symlink_to(elsewhere)
                result = self.run_once("--crate-name", "vectorcraft_geom")
                lock.unlink()
                self.assertEqual(result.returncode, 2)
                self.assertNotIn("compiled", result.stdout)
                self.assertIn("cannot reserve memory", result.stderr)
                self.assertFalse(elsewhere.exists())

    def test_an_invocation_without_a_crate_takes_no_lock(self):
        self.start("-vV")
        self.assertFalse(self.target.exists())

    def test_the_locks_end_with_the_compiler(self):
        process, _, _ = self.start("--crate-name", "vectorcraft_ui_egui")
        self.assertEqual(self.reserved(), 7)
        self.finish(process)
        self.assertEqual(self.reserved(), 0)

    def test_environment_names_with_a_hyphen_reach_the_compiler(self):
        _, value, _ = self.start("--crate-name", "it", "--test")
        self.assertEqual(value, "/bin/demo")

    def test_a_compile_that_does_not_wait_leaves_cargos_tokens_alone(self):
        flags, fds = self.cargo_jobserver(2)
        for crate in ("vectorcraft_geom", "vectorcraft_engine"):
            with self.subTest(crate=crate):
                _, _, tokens = self.start("--crate-name", crate, env={"CARGO_MAKEFLAGS": flags}, pass_fds=fds)
                self.assertEqual(tokens, "2")

    def test_a_fifo_job_server_gives_and_takes_one_token(self):
        wrapper = load_wrapper()
        fifo = Path(self.dir.name) / "fifo"
        os.mkfifo(fifo)
        # The last name counts, and the variable that Cargo sets comes first.
        flags = f"-j --jobserver-auth=1,2 --jobserver-auth=fifo:{fifo}"
        server = wrapper.JobServer.from_environ({"MAKEFLAGS": "", "CARGO_MAKEFLAGS": flags}, os.getppid())
        self.addCleanup(os.close, server.read_fd)
        server.give_back()
        server.give_back()
        os.write(server.write_fd, b"x")
        server.take_again()
        server.take_again()
        self.assertEqual(os.read(server.read_fd, 3), b"x")

    def test_a_compile_waits_for_a_token_in_a_non_blocking_pipe(self):
        wrapper = load_wrapper()
        flags, (read_fd, write_fd) = self.cargo_jobserver(0)
        os.set_blocking(read_fd, False)
        server = wrapper.JobServer.from_environ({"CARGO_MAKEFLAGS": flags}, os.getppid())
        server.returned = True
        # The token arrives after the first read found none.
        with patch.object(wrapper, "time") as time:
            time.sleep.side_effect = lambda _: os.write(write_fd, b"||")
            server.take_again()
        self.assertEqual(time.sleep.call_count, 1)
        self.assertEqual(os.read(read_fd, 3), b"|")

    def test_a_compile_whose_cargo_has_ended_stops_waiting_for_a_token(self):
        wrapper = load_wrapper()
        flags, (_, write_fd) = self.cargo_jobserver(0)
        server = wrapper.JobServer.from_environ({"CARGO_MAKEFLAGS": flags}, cargo=-1)
        server.returned = True
        # Ends the thread that still reads, before the pipe closes.
        self.addCleanup(os.write, write_fd, b"|")
        server.take_again()
        self.assertFalse(server.returned)

    def test_flags_that_name_no_pipe_give_no_job_server(self):
        wrapper = load_wrapper()
        with open(self.stand_in, "rb") as file:
            plain = file.fileno()
            for auth in ("", "3", "a,b", "-2,-2", "1,2,3", f"{2**70},{2**70}", f"{plain},{plain}", f"fifo:{self.stand_in}", "fifo:/missing/fifo"):
                with self.subTest(auth=auth):
                    self.assertIsNone(wrapper.JobServer.from_environ({"CARGO_MAKEFLAGS": f"-j --jobserver-auth={auth}"}, 1))
        self.assertIsNone(wrapper.JobServer.from_environ({}, 1))


if __name__ == "__main__":
    unittest.main()
