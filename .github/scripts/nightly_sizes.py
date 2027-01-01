#!/usr/bin/env python3
"""Compare the installers that a night built from main with those of the last release.

download-sizes.yml runs this after each scheduled run of release.yml, with GH_TOKEN, REPOSITORY (owner/name),
RUN_ID (empty for the newest night), LIMIT_PERCENT and GITHUB_STEP_SUMMARY. A scheduled run makes no release, so
the sizes are those of the run's artifacts, one for each platform. It adds a table to the job summary, and ends
with exit code 1 when an artifact's growth since the last published release passed a multiple of the limit that it
had not passed the night before.
"""
import json
import math
import os
import re
import subprocess
import sys

PREFIX = "release-"
RUNS = "actions/workflows/release.yml/runs"


class CheckError(Exception):
    """The sizes could not be compared."""


def read(repository, path):
    """GitHub's answer for `path` of `repository`."""
    answer = subprocess.run(["gh", "api", f"repos/{repository}/{path}"], check=False, capture_output=True, text=True)
    if answer.returncode != 0:
        raise CheckError(f"GitHub did not answer for {path}: {' '.join(answer.stderr.split())}")
    return json.loads(answer.stdout)


def sizes(repository, run):
    """The size of each platform's installers in `run`, which GitHub also gives for artifacts that expired."""
    artifacts = read(repository, f"actions/runs/{run}/artifacts?per_page=100")["artifacts"]
    return {a["name"].removeprefix(PREFIX): a["size_in_bytes"] for a in artifacts if a["name"].startswith(PREFIX)}


def nights(repository, run):
    """The sizes of `run`, or of the newest night when it is empty, and those of the night before it."""
    found = read(repository, f"{RUNS}?branch=main&event=schedule&status=success&per_page=50")["workflow_runs"]
    ids = sorted((night["id"] for night in found), reverse=True)
    if not run and not ids:
        raise CheckError("no night has built the installers")
    this = int(run or ids[0])
    before = next((night for night in ids if night < this), None)
    return sizes(repository, this), sizes(repository, before) if before else {}


def last_release(repository):
    """The tag of the last published release, and the sizes of the installers that were built for it."""
    tag = read(repository, "releases/latest")["tag_name"]
    commit = read(repository, f"commits/{tag}")["sha"]
    runs = read(repository, f"{RUNS}?branch=release&event=push&head_sha={commit}&per_page=50")["workflow_runs"]
    # A run that failed can lack some platforms.
    built = max((sizes(repository, run["id"]) for run in runs), key=len, default={})
    if not built:
        raise CheckError(f"no run of release.yml for {tag} has installers to compare with")
    return tag, built


def growth(size, old):
    """How much larger `size` is than `old`, in percent. None without an old size."""
    return (size - old) * 100 / old if size and old else None


def shown(change):
    return "new" if change is None else f"{change:+.1f} %"


def passed(change, limit):
    """How many times `change` holds the limit."""
    return math.floor(max(change or 0, 0) / limit)


def compare(now, before, tag, released, limit):
    """The report's lines, and the messages for what passed another multiple of `limit` percent this night."""
    lines = ["## Download sizes", "", f"| Installers for | Size | Since the night before | Since {tag} |", "|---|---:|---:|---:|"]
    errors = []
    for name, size in sorted(now.items()):
        old = released.get(name)
        change = growth(size, old)
        lines.append(f"| {name} | {size / 1e6:.1f} MB | {shown(growth(size, before.get(name)))} | {shown(change)} |")
        if passed(change, limit) > passed(growth(before.get(name), old), limit):
            grew = f"The installers for {name} grew from {old:,} bytes in {tag} to {size:,} bytes ({change:+.1f} %)"
            errors.append(f"{grew}. This is reported at each further {limit:g} %.")
    return lines, errors


def check(repository, run, limit):
    """Writes the report on the night of `run`. Returns the exit code."""
    try:
        limit = float(limit) if re.fullmatch(r"[0-9]+(\.[0-9]+)?", limit) else 0
        if not 0 < limit < math.inf:
            raise CheckError("LIMIT_PERCENT is not a number of percent above zero")
        now, before = nights(repository, run)
        if not now:
            raise CheckError("the night has no installers to measure")
        lines, errors = compare(now, before, *last_release(repository), limit)
    except CheckError as error:
        print(f"::error title=Download sizes::{error}")
        return 1
    report = "\n".join(lines) + "\n"
    print(report)
    for message in errors:
        print(f"::error title=Download sizes::{message}")
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
        summary.write(report)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(check(os.environ["REPOSITORY"], os.environ["RUN_ID"], os.environ["LIMIT_PERCENT"]))
