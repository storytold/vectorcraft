#!/usr/bin/env python3
"""Cargo rustc wrapper for the FreeBSD CI build: a compile starts only while its memory is free.

Usage: cargo build --config 'build.rustc-wrapper="packaging/freebsd/rustc-wrapper.py"'

Cargo runs `rustc-wrapper.py <rustc> <args...>`. Each compile reserves a share of LIMIT GiB: what
LARGE gives for it, TEST_CRATE for the test harness of a crate that is made only of tests, and
DEFAULT otherwise. A compile whose share is not free waits until others end. Invocations that
compile no crate (`rustc -vV`, `--print`) reserve nothing. The Linux runner that builds for FreeBSD
has 16 GB of memory.

xtask/src/rustc_lock.rs reserves memory for the other CI builds in the same way. It has the same
numbers and says how they were measured; rustc-wrapper-tests.py compares the two files.

The reservation is one locked file per GiB. rustc inherits the locks, so they end with it, however
it ends. Only the holder of the lock on the queue file takes shares, so small compiles do not pass a
large one that waits.

Cargo gives each compile one job token, and rustc builds codegen units on several threads only with
further tokens. A compile that waits returns its token to Cargo's job server and takes one again
before it starts, so the running compiles can use the job slots of the waiting ones.

The lock files are `.rustc-wrapper-queue.lock` and `.rustc-wrapper-gib-<number>.lock`. They are in
CARGO_TARGET_DIR when it is an absolute path. When CARGO_TARGET_DIR is unset, empty, or relative,
they are in the folder `rustc-wrapper-<uid>` inside TMPDIR when that is an absolute path to a folder
the user can write to, and inside /tmp otherwise. The wrapper creates the folder with mode 0700 less
the umask. It stops with an error if the path is a symbolic link, the path does not name a folder,
another user owns the folder, or the folder has any group or other permission bits. The wrapper
creates the lock files there with mode 0600. In CARGO_TARGET_DIR they are created with mode 0666
less the umask, so other accounts that build in the same folder can take the locks. The wrapper
opens the lock files with O_NOFOLLOW in both places. Builds that use different lock files do not
wait for each other: two builds with different absolute CARGO_TARGET_DIR values, or with different
TMPDIR values and no absolute CARGO_TARGET_DIR, can together use more memory than LIMIT.
Do not rewrite the wrapper as a /bin/sh script: dash drops environment variables
whose names are not shell names, such as CARGO_BIN_EXE_vectorcraft-cli, and the integration tests
that read them then fail to compile.
"""
import errno
import fcntl
import os
from pathlib import Path
import re
import stat
import sys
import threading
import time

# The memory in GiB that the running compiles reserve together at most.
LIMIT = 14
# What a compile that LARGE does not name reserves.
DEFAULT = 3
# What the test harness of a crate with `_tests_` in its name or `_tests` at its end reserves.
TEST_CRATE = 4
# The compiles that reserve more: rustc's --crate-name, "Library" or "Tests" (--test), and the GiB.
LARGE = {
    ("vectorcraft_doc", "Tests"): 4,
    ("vectorcraft_engine", "Library"): 6,
    ("vectorcraft_engine", "Tests"): 10,
    ("vectorcraft_eps", "Tests"): 4,
    ("vectorcraft_ui_egui", "Library"): 7,
    ("vectorcraft_ui_egui", "Tests"): LIMIT,
}
# The file whose lock a compile holds while it reserves its memory.
QUEUE_NAME = ".rustc-wrapper-queue.lock"
# The files whose locks are the reserved memory, one per GiB.
SHARE_NAMES = tuple(f".rustc-wrapper-gib-{number}.lock" for number in range(1, LIMIT + 1))


def crate_name(args):
    """The value of rustc's --crate-name, or None when the invocation compiles no crate.

    Cargo asks rustc for the target's file names and settings with a crate name of its own, `___`.
    """
    for flag, value in zip(args, args[1:]):
        if flag == "--crate-name":
            return None if value == "___" else value
    return None


def weight(args):
    """The GiB that the rustc invocation `args` reserves, or None when it compiles no crate."""
    name = crate_name(args)
    if name is None:
        return None
    unit = "Tests" if "--test" in args else "Library"
    test_crate = unit == "Tests" and ("_tests_" in name or name.endswith("_tests"))
    return LARGE.get((name, unit), TEST_CRATE if test_crate else DEFAULT)


def private_folder(environ):
    """The folder `rustc-wrapper-<uid>` in a usable absolute TMPDIR, or in /tmp otherwise."""
    temp = Path(environ.get("TMPDIR", ""))
    try:
        usable = temp.is_absolute() and temp.is_dir() and os.access(temp, os.W_OK | os.X_OK)
    except OSError:
        usable = False
    if not usable:
        temp = Path("/tmp")
    return temp / f"rustc-wrapper-{os.geteuid()}"


def lock_folder(environ):
    """The folder of the lock files, and whether it is the private folder.

    The folder is CARGO_TARGET_DIR when that is an absolute path, and the private folder otherwise.
    """
    directory = Path(environ.get("CARGO_TARGET_DIR", ""))
    if directory.is_absolute():
        return directory, False
    return private_folder(environ), True


def open_private_folder(path):
    """Create `path` with mode 0700 less the umask when missing and return an open descriptor.

    Raise OSError if the path is a symbolic link or does not name a folder.
    Check the open folder's owner and reject any group or other permission bits.
    """
    try:
        os.mkdir(path, 0o700)
    except FileExistsError:
        pass
    try:
        fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)
    except OSError as error:
        if error.errno in (errno.ELOOP, errno.EMLINK, errno.ENOTDIR):
            raise OSError(f"{path} is a symbolic link or not a folder") from error
        raise
    info = os.fstat(fd)
    if info.st_uid != os.geteuid():
        os.close(fd)
        raise OSError(f"{path} belongs to user {info.st_uid}, not {os.geteuid()}")
    mode = stat.S_IMODE(info.st_mode)
    if mode & 0o077:
        os.close(fd)
        raise OSError(f"{path} has mode {mode:04o}, which grants group or other permissions")
    return fd


def open_lock_files(environ):
    """Open the queue file and the share files, and create the missing ones."""
    folder, private = lock_folder(environ)
    flags = os.O_RDONLY | os.O_CREAT | os.O_NOFOLLOW | os.O_CLOEXEC
    names = (QUEUE_NAME, *SHARE_NAMES)
    if private:
        folder_fd = open_private_folder(folder)
        try:
            queue, *shares = [os.open(name, flags, 0o600, dir_fd=folder_fd) for name in names]
        finally:
            os.close(folder_fd)
    else:
        folder.mkdir(parents=True, exist_ok=True)
        # By path: a folder that the user can write to but not list cannot be opened itself. All files
        # are in the same folder, also when a symbolic link in the path changes meanwhile.
        folder = folder.resolve()
        queue, *shares = [os.open(folder / name, flags, 0o666) for name in names]
    return queue, shares


def try_lock(fd):
    """Lock the open file; False when another process holds its lock."""
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        return False
    return True


class JobServer:
    """Cargo's job server: a pipe with one byte for each job token that is free.

    Each process that Cargo starts also has one token that it does not read from the pipe.
    """

    def __init__(self, read_fd, write_fd, cargo):
        """`cargo` is the id of the process that started this one."""
        self.read_fd = read_fd
        self.write_fd = write_fd
        self.cargo = cargo
        self.returned = False

    @classmethod
    def from_environ(cls, environ, cargo):
        """The job server rustc finds in the environment; None when no open pipe is named there.

        The last `--jobserver-auth=` names it: `fifo:<path>`, or the numbers of two descriptors that
        this process inherited.
        """
        flags = next((environ[name] for name in ("CARGO_MAKEFLAGS", "MAKEFLAGS", "MFLAGS") if name in environ), "")
        auth = re.findall(r"(?:^|\s)--jobserver-auth=(\S+)", flags)
        if not auth:
            return None
        try:
            if auth[-1].startswith("fifo:"):
                # Opening a fifo only to read or only to write waits for the other side.
                read_fd = write_fd = os.open(auth[-1].removeprefix("fifo:"), os.O_RDWR | os.O_CLOEXEC)
            else:
                read_fd, write_fd = (int(fd) for fd in auth[-1].split(","))
            if not all(stat.S_ISFIFO(os.fstat(fd).st_mode) for fd in (read_fd, write_fd)):
                return None
        except (OSError, OverflowError, ValueError):
            return None
        return cls(read_fd, write_fd, cargo)

    def give_back(self):
        """Return this process's token to the pipe, once."""
        if self.returned:
            return
        try:
            self.returned = os.write(self.write_fd, b"|") == 1
        except OSError:
            pass

    def take_again(self):
        """Wait for a token when this process returned its own.

        The compile goes on without one when the pipe fails or has ended, and when Cargo has ended:
        the tokens that it held are then lost, and this process keeps the pipe open.
        """
        if not self.returned:
            return
        self.returned = False
        # The read has no time limit, so a thread waits in it. Starting rustc ends the thread.
        reader = threading.Thread(target=self.read_token, daemon=True)
        reader.start()
        while reader.is_alive() and os.getppid() == self.cargo:
            reader.join(0.2)

    def read_token(self):
        """Read one token from the pipe."""
        while True:
            try:
                os.read(self.read_fd, 1)
                return
            except BlockingIOError:
                # A process that shares the pipe has set it to non-blocking mode.
                time.sleep(0.05)
            except OSError:
                return


def reserve(environ, gib, server=None):
    """Reserve `gib` GiB, at most LIMIT, and wait until they are free.

    Return the locked descriptors. They stay open across exec, so rustc holds the locks. While this
    process waits, its job token is back with `server`.
    """
    gib = min(gib, LIMIT)
    try:
        queue, shares = open_lock_files(environ)
        if not try_lock(queue):
            if server:
                server.give_back()
            fcntl.flock(queue, fcntl.LOCK_EX)
        held = []
        while True:
            for fd in [fd for fd in shares if fd not in held]:
                if len(held) < gib and try_lock(fd):
                    held.append(fd)
            if len(held) == gib:
                break
            if server:
                server.give_back()
            # No call waits for whichever of several locks is free first.
            time.sleep(0.05)
        for fd in held:
            os.set_inheritable(fd, True)
        for fd in shares:
            if fd not in held:
                os.close(fd)
        os.close(queue)
        return held
    finally:
        if server:
            server.take_again()


def main(argv, environ):
    cargo = os.getppid()
    if len(argv) < 2:
        print("usage: rustc-wrapper.py <rustc> [args...]", file=sys.stderr)
        return 2
    command = argv[1:]
    gib = weight(command[1:])
    if gib is not None:
        try:
            reserve(environ, gib, JobServer.from_environ(environ, cargo))
        except OSError as error:
            print(f"rustc-wrapper.py: cannot reserve memory: {error}", file=sys.stderr)
            return 2
    os.execvpe(command[0], command, environ)
    return 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv, os.environ))
