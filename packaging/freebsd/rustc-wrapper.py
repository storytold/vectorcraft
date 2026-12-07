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

The lock file is `.rustc-wrapper.lock` in CARGO_TARGET_DIR, or in the temporary directory when
that is unset. Do not rewrite the wrapper as a /bin/sh script: dash drops environment variables
whose names are not shell names, such as CARGO_BIN_EXE_vectorcraft-cli, and the integration tests
that read them then fail to compile.
"""
import fcntl
import os
from pathlib import Path
import sys
import tempfile

LARGE_CRATES = frozenset({"vectorcraft_engine", "vectorcraft_ui_egui"})
LOCK_NAME = ".rustc-wrapper.lock"


def crate_name(args):
    """The value of rustc's --crate-name, or None when the invocation compiles no crate."""
    for flag, value in zip(args, args[1:]):
        if flag == "--crate-name":
            return value
    return None


def lock_path(environ):
    directory = environ.get("CARGO_TARGET_DIR") or tempfile.gettempdir()
    return Path(directory) / LOCK_NAME


def take_lock(path, exclusive):
    """Open and lock `path`; the descriptor stays open across exec, so rustc holds the lock."""
    path.parent.mkdir(parents=True, exist_ok=True)
    fd = os.open(path, os.O_RDONLY | os.O_CREAT, 0o666)
    fcntl.flock(fd, fcntl.LOCK_EX if exclusive else fcntl.LOCK_SH)
    os.set_inheritable(fd, True)
    return fd


def main(argv, environ):
    if len(argv) < 2:
        print("usage: rustc-wrapper.py <rustc> [args...]", file=sys.stderr)
        return 2
    command = argv[1:]
    crate = crate_name(command[1:])
    if crate is not None:
        take_lock(lock_path(environ), crate in LARGE_CRATES)
    os.execvp(command[0], command)
    return 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv, os.environ))
