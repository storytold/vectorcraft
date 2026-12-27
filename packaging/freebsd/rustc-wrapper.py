#!/usr/bin/env python3
"""Cargo rustc wrapper for the FreeBSD CI build: the largest compiles run one at a time, alone.

Usage: cargo build --config 'build.rustc-wrapper="packaging/freebsd/rustc-wrapper.py"'

Cargo runs `rustc-wrapper.py <rustc> <args...>`. A compile of a crate in LARGE_CRATES (its library
and its unit tests) takes an exclusive lock and every other compile takes a shared one, so a large
compile starts only when no other compile is running and nothing else starts until it ends. The
other compiles still run in parallel up to Cargo's job count. Invocations without --crate-name
(`rustc -vV`, `--print`) run without a lock.

Peak memory of one rustc, measured on Linux at -j 4 with the CI profile (opt-level 1, no debug info):
vectorcraft-engine's unit tests 13.8 GB, vectorcraft-ui-egui's unit tests 11.4 GB, the libraries
5.4 GB (ui-egui) and 4.1 GB (engine), and no other compile more than 3.5 GB. The Linux runner that
builds for FreeBSD has 16 GB.

When CARGO_BUILD_JOBS is set, a large compile also gets its own jobserver with that many tokens, so
its codegen units build on every job slot. Through Cargo's jobserver it would get one token: the
other job slots are held by compiles waiting for the lock. The wrapper reads only the environment
variable, not `-j` or `build.jobs`; without the variable, a large compile keeps Cargo's jobserver.
A negative value counts back from the number of CPUs, as in Cargo.

The wrapper uses `.rustc-wrapper.lock` in CARGO_TARGET_DIR when it is an absolute path.
When CARGO_TARGET_DIR is unset, empty, or relative, it uses `.rustc-wrapper.lock` in the folder
`rustc-wrapper-<uid>` inside TMPDIR when that is an absolute path to a folder the user can write
to, and inside /tmp otherwise. The wrapper creates the folder with mode 0700 less the umask. It
stops with an error if the path is a symbolic link, the path does not name a folder, another user
owns the folder, or the folder has any group or other permission bits. The wrapper creates the
lock file there with mode 0600. In CARGO_TARGET_DIR the lock file is created with mode 0666 less the umask, so
other accounts that build in the same folder can take the lock. The wrapper opens the lock file
with O_NOFOLLOW in both places. Builds that use different lock files do not wait for each other:
two builds with different absolute CARGO_TARGET_DIR values, or with different TMPDIR values and no
absolute CARGO_TARGET_DIR, can run large compiles at the same time.
Do not rewrite the wrapper as a /bin/sh script: dash drops environment variables
whose names are not shell names, such as CARGO_BIN_EXE_vectorcraft-cli, and the integration tests
that read them then fail to compile.
"""
import errno
import fcntl
import os
from pathlib import Path
import stat
import sys

LARGE_CRATES = frozenset({
    "vectorcraft_engine",
    "vectorcraft_engine_tests_draw",
    "vectorcraft_engine_tests_paint",
    "vectorcraft_engine_tests_files",
    "vectorcraft_engine_tests_session",
    "vectorcraft_ui_egui",
    "vectorcraft_ui_egui_tests_canvas",
    "vectorcraft_ui_egui_tests_dialogs",
    "vectorcraft_ui_egui_tests_panels",
})
LOCK_NAME = ".rustc-wrapper.lock"


def crate_name(args):
    """The value of rustc's --crate-name, or None when the invocation compiles no crate."""
    for flag, value in zip(args, args[1:]):
        if flag == "--crate-name":
            return value
    return None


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
    """The folder of the lock file, and whether it is the private folder.

    The folder is CARGO_TARGET_DIR when that is an absolute path, and the private folder otherwise.
    """
    directory = Path(environ.get("CARGO_TARGET_DIR", ""))
    if directory.is_absolute():
        return directory, False
    return private_folder(environ), True


def lock_path(environ):
    """The lock file in CARGO_TARGET_DIR when that is absolute, else in the private folder."""
    return lock_folder(environ)[0] / LOCK_NAME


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


def take_lock(environ, exclusive):
    """Open and lock the lock file; the descriptor stays open across exec, so rustc holds the lock."""
    folder, private = lock_folder(environ)
    flags = os.O_RDONLY | os.O_CREAT | os.O_NOFOLLOW | os.O_CLOEXEC
    if private:
        folder_fd = open_private_folder(folder)
        try:
            fd = os.open(LOCK_NAME, flags, 0o600, dir_fd=folder_fd)
        finally:
            os.close(folder_fd)
    else:
        folder.mkdir(parents=True, exist_ok=True)
        fd = os.open(folder / LOCK_NAME, flags, 0o666)
    fcntl.flock(fd, fcntl.LOCK_EX if exclusive else fcntl.LOCK_SH)
    os.set_inheritable(fd, True)
    return fd


def job_count(environ):
    """Cargo's job count from CARGO_BUILD_JOBS, or None when it is unset.

    "default" is the number of CPUs, and a negative value is the number of CPUs less that many,
    at least 1. 0 and other values are an error, as in Cargo.
    """
    value = environ.get("CARGO_BUILD_JOBS", "")
    if value == "":
        return None
    cpus = os.cpu_count() or 1
    if value == "default":
        return cpus
    try:
        jobs = int(value)
    except ValueError:
        jobs = 0
    if jobs == 0:
        raise ValueError(f"CARGO_BUILD_JOBS must be a non-zero integer or \"default\", not {value!r}")
    return jobs if jobs > 0 else max(1, cpus + jobs)


def own_jobserver(environ, jobs):
    """The environment for a compile with its own jobserver of `jobs` tokens.

    rustc holds one token without asking, so the pipe carries the other `jobs - 1`. The pipe's
    descriptors stay open across exec, and CARGO_MAKEFLAGS names them; rustc reads it before
    MAKEFLAGS and MFLAGS.
    """
    read_fd, write_fd = os.pipe()
    os.write(write_fd, b"|" * (jobs - 1))
    os.set_inheritable(read_fd, True)
    os.set_inheritable(write_fd, True)
    env = {name: value for name, value in environ.items() if name not in ("CARGO_MAKEFLAGS", "MAKEFLAGS", "MFLAGS")}
    env["CARGO_MAKEFLAGS"] = f"-j --jobserver-fds={read_fd},{write_fd} --jobserver-auth={read_fd},{write_fd}"
    return env


def main(argv, environ):
    if len(argv) < 2:
        print("usage: rustc-wrapper.py <rustc> [args...]", file=sys.stderr)
        return 2
    command = argv[1:]
    crate = crate_name(command[1:])
    env = environ
    if crate is not None:
        large = crate in LARGE_CRATES
        try:
            jobs = job_count(environ) if large else None
        except ValueError as error:
            print(f"rustc-wrapper.py: {error}", file=sys.stderr)
            return 2
        try:
            take_lock(environ, large)
        except OSError as error:
            print(f"rustc-wrapper.py: cannot take the lock: {error}", file=sys.stderr)
            return 2
        if jobs is not None:
            env = own_jobserver(environ, jobs)
    os.execvpe(command[0], command, env)
    return 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv, os.environ))
