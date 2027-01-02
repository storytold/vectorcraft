#!/usr/bin/env python3
"""Start the first build job of windows-tests.yml from the build of an earlier run.

  earlier_build.py find <artifacts.json>   prints `artifact=<id>` and `run=<id>` of the build that fits, or nothing
  earlier_build.py tools                   prints the compilers, the folders and the Windows SDK of a build
  earlier_build.py start <archive>         unpacks that build and deletes the units of this repository's crates

`find` reads the pages of GitHub's list of the artifacts with one name, as a JSON array. `build-output.sh
save` stores the output of `tools` in the archive, and `start` refuses an archive whose text differs from
the output in this job, before it unpacks anything. After `start`, Cargo compiles this repository's crates
again and finds the other crates of an unchanged Cargo.lock fresh. When an archive cannot be used, `start`
prints a warning and deletes the archive and everything that was unpacked, and the job builds from nothing.
Run `tools` and `start` in the root of the checkout, after the windows-cross-build action.
"""
import hashlib
from itertools import zip_longest
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

# The largest archive that is loaded. Units of older dependencies stay in a build that starts from an
# earlier one, so the archives grow until a run starts from nothing.
SIZE_LIMIT = 4_000_000_000
META = Path(".ci-cache-meta")
TARGET = Path("target")
# Cargo keeps a unit in <folder>/<package>/<hash>. The first folder has the programs that run during the
# build, and the second has the crates for Windows.
UNITS = (TARGET / "debug/build", TARGET / "x86_64-pc-windows-msvc/debug/build")
# The variable of the windows-cross-build action that names <root>/bin/clang-cl. The SDK is in <root>/sdk.
COMPILER = "CC_x86_64_pc_windows_msvc"


class BuildError(Exception):
    """The earlier build cannot be used, or the tools of this job cannot be read."""


def fitting_build(pages, environment):
    """The newest artifact in the `pages` of GitHub's answer that this job can load, or None.

    The artifact comes from a branch of this repository: `main`, or the branch that is built. A pull
    request loads only those of `main`.
    """
    branches = {"main"}
    if environment["GITHUB_EVENT_NAME"] != "pull_request":
        branches.add(environment["GITHUB_REF_NAME"])

    def fits(artifact):
        run = artifact["workflow_run"]
        return (
            run is not None
            and not artifact["expired"]
            and artifact["size_in_bytes"] <= SIZE_LIMIT
            and run["repository_id"] is not None
            and run["head_repository_id"] == run["repository_id"]
            and run["head_branch"] in branches
        )

    artifacts = [artifact for page in pages for artifact in page["artifacts"]]
    return max(filter(fits, artifacts), key=lambda artifact: artifact["created_at"], default=None)


def output_of(*command):
    """What a program prints."""
    try:
        return subprocess.run(command, check=True, stdout=subprocess.PIPE, encoding="utf-8", errors="replace").stdout
    except (OSError, subprocess.CalledProcessError) as error:
        raise BuildError(f"{command[0]} failed: {error}") from error


def file_digest(path):
    """The SHA-256 of a file's content."""
    digest = hashlib.sha256()
    with path.open("rb") as file:
        while block := file.read(1 << 20):
            digest.update(block)
    return digest.hexdigest()


def folder_digest(folder):
    """One SHA-256 over the names and contents of the files below `folder`. A symbolic link counts with
    the path it holds, so a link to a missing file is no error."""
    def stop(error):
        raise error

    entries = []
    for parent, folders, files in os.walk(folder, onerror=stop):
        for path in (Path(parent, name) for name in folders + files):
            name = path.relative_to(folder).as_posix()
            if path.is_symlink():
                entries.append((name, "link", os.readlink(path)))
            elif not path.is_dir():
                entries.append((name, "file", file_digest(path)))
    if not entries:
        raise BuildError(f"{folder} has no files")
    return hashlib.sha256(json.dumps(sorted(entries)).encode()).hexdigest()


def cargo_home(environment):
    """The folder with Cargo's downloads."""
    return Path(environment.get("CARGO_HOME") or Path(environment["HOME"], ".cargo"))


def tools(environment, output=output_of):
    """The parts of a build that Cargo does not compare, or that make all of its units useless when they
    change, as lines of text."""
    compiler = environment.get(COMPILER, "")
    root = compiler.removesuffix("/bin/clang-cl")
    if root in ("", compiler):
        raise BuildError(f"{COMPILER} does not name <root>/bin/clang-cl: {compiler!r}")
    sdk = Path(root, "sdk")
    if not sdk.is_dir():
        raise BuildError(f"the Windows SDK is not in {sdk}")
    lines = [f"checkout: {Path.cwd()}", f"cargo home: {cargo_home(environment)}", f"sdk: {folder_digest(sdk)}"]
    for command in ((compiler, "--version"), ("nasm", "-v"), ("rustc", "-vV")):
        lines += [f"{Path(command[0]).name}: {line}" for line in output(*command).splitlines()]
    return "".join(f"{line}\n" for line in lines)


def own_packages(lock):
    """The names of the packages in the text of a Cargo.lock that come from this repository. Those of
    crates.io and of git repositories have a `source` line."""
    packages, package = [], {}
    for line in lock.splitlines():
        if line.startswith("["):
            package = {}
            if line == "[[package]]":
                packages.append(package)
        elif " = " in line:
            key, value = line.split(" = ", 1)
            package[key] = value.strip('"')
    return {package["name"] for package in packages if "source" not in package}


def build_output(mode, archive):
    """What build-output.sh prints when it does `mode` with an archive."""
    return output_of("bash", ".github/scripts/build-output.sh", mode, str(archive))


def check_tools(archive, now, script):
    """Refuse an archive whose build was made with other tools than `now`, the output of `tools`."""
    if not archive.is_file():
        raise BuildError("the archive is missing")
    try:
        before = script("tools", archive)
    except BuildError as error:
        raise BuildError(f"it does not say which tools it was built with: {error}") from error
    if before != now:
        pairs = zip_longest(before.splitlines(), now.splitlines(), fillvalue="nothing")
        old, new = next((pair for pair in pairs if pair[0] != pair[1]), ("other line endings", "these"))
        raise BuildError(f"it was built with other tools ({old}; now {new})")


def delete_own_units():
    """Delete the units of this repository's crates, and return the number of packages that had any."""
    names = own_packages(Path("Cargo.lock").read_text(encoding="utf-8"))
    for folder in UNITS:
        # Every complete build has xtask in both folders. Without it, Cargo keeps its units elsewhere.
        if "xtask" not in names or not (folder / "xtask").is_dir():
            raise BuildError(f"the units of xtask are not in {folder}")
    found = [folder / name for folder in UNITS for name in sorted(names) if (folder / name).is_dir()]
    for path in found:
        shutil.rmtree(path)
    return len({path.name for path in found})


def delete(path):
    """Delete a file, a link or a folder, if there is one."""
    if path.is_dir() and not path.is_symlink():
        shutil.rmtree(path)
    else:
        path.unlink(missing_ok=True)


def warning(text):
    """A warning of GitHub Actions on one line."""
    return "::warning::" + text.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")


def start(archive, environment, script=build_output, output=output_of):
    """Put the build in `archive` in place without this repository's crates, or leave nothing of it.
    Files that were there before stay when the archive is refused before it is unpacked. An error while
    the unusable build is deleted is not caught."""
    unpacked = ()
    try:
        check_tools(archive, tools(environment, output), script)
        downloads = (cargo_home(environment) / name for name in ("registry/index", "registry/cache", "git/db"))
        unpacked = (TARGET, META, *downloads)
        script("restore", archive)
        count = delete_own_units()
    except (BuildError, OSError) as error:
        print(warning(f"The build starts from nothing, because the earlier build cannot be used: {error}"))
        for path in (archive, *unpacked):
            delete(path)
    else:
        print(f"The build starts from the earlier one. {count} packages of this repository are compiled again.")


def main(arguments, environment):
    match arguments:
        case ["find", file]:
            build = fitting_build(json.loads(Path(file).read_text(encoding="utf-8")), environment)
            if build is None:
                print("no earlier build fits", file=sys.stderr)
            else:
                run = int(build["workflow_run"]["id"])
                print(f"the build of run {run} fits", file=sys.stderr)
                print(f"artifact={int(build['id'])}\nrun={run}")
        case ["tools"]:
            try:
                sys.stdout.write(tools(environment))
            except (BuildError, OSError) as error:
                sys.exit(warning(f"Later runs cannot start from this build, because its tools cannot be read: {error}"))
        case ["start", archive]:
            start(Path(archive), environment)
        case _:
            sys.exit(__doc__)


if __name__ == "__main__":
    main(sys.argv[1:], os.environ)
