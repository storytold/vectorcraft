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
5.4 GB (ui-egui) and 4.1 GB (engine), and no other compile more than 3.5 GB. The FreeBSD VM has
20 GB.

When CARGO_BUILD_JOBS is set, a large compile also gets its own jobserver with that many tokens, so
its codegen units build on every job slot. Through Cargo's jobserver it would get one token: the
other job slots are held by compiles waiting for the lock. The wrapper reads only the environment
variable, not `-j` or `build.jobs`; without the variable, a large compile keeps Cargo's jobserver.
A negative value counts back from the number of CPUs, as in Cargo.

The wrapper uses `.rustc-wrapper.lock` in CARGO_TARGET_DIR when it is an absolute path.
It uses `/tmp/.rustc-wrapper.lock` when CARGO_TARGET_DIR is unset, empty, or relative.
Do not rewrite the wrapper as a /bin/sh script: dash drops environment variables
whose names are not shell names, such as CARGO_BIN_EXE_vectorcraft-cli, and the integration tests
that read them then fail to compile.
"""
import fcntl
import os
from pathlib import Path
import sys

LARGE_CRATES = frozenset({"vectorcraft_engine", "vectorcraft_ui_egui"})
LOCK_NAME = ".rustc-wrapper.lock"


def crate_name(args):
    """The value of rustc's --crate-name, or None when the invocation compiles no crate."""
    for flag, value in zip(args, args[1:]):
        if flag == "--crate-name":
            return value
    return None


def lock_path(environ):
    directory = Path(environ.get("CARGO_TARGET_DIR", ""))
    if not directory.is_absolute():
        directory = Path("/tmp")
    return directory / LOCK_NAME


def take_lock(path, exclusive):
    """Open and lock `path`; the descriptor stays open across exec, so rustc holds the lock."""
    path.parent.mkdir(parents=True, exist_ok=True)
    fd = os.open(path, os.O_RDONLY | os.O_CREAT, 0o666)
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
        take_lock(lock_path(environ), large)
        if jobs is not None:
            env = own_jobserver(environ, jobs)
    os.execvpe(command[0], command, env)
    return 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv, os.environ))
