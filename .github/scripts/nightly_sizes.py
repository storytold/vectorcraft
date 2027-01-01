#!/usr/bin/env python3
"""Compare the installers that a night built from main with those of the last release.

download-sizes.yml runs this after each scheduled run of release.yml, with GH_TOKEN, REPOSITORY (owner/name),
RUN_ID (empty for the newest night), LIMIT_PERCENT and GITHUB_STEP_SUMMARY. A scheduled run makes no release, so
the sizes are those of the run's artifacts, one for each platform. It adds a table to the job summary, and ends
with exit code 1 when an artifact's growth since the last published release passed a multiple of the limit that it
had not passed the night before. The last release is the one with the highest version. When GitHub lists no artifact
of the release's build for a platform, it warns, and the growth of that platform since the night before counts.
"""
import json
import math
import os
import re
import subprocess
import sys

from raise_version import FILES
from release_sizes import CheckError, order, read_releases

PREFIX = "release-"
RUNS = "actions/workflows/release.yml/runs"
NIGHT_BEFORE = "the night before"


def read(repository, path):
    """GitHub's answer for `path` of `repository`."""
    answer = subprocess.run(["gh", "api", f"repos/{repository}/{path}"], check=False, capture_output=True, text=True)
    if answer.returncode != 0:
        raise CheckError(f"GitHub did not answer for {path}: {' '.join(answer.stderr.split())}")
    return json.loads(answer.stdout)


def sizes(repository, run):
    """The size of each platform's installers in `run`."""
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


def last_tag(repository):
    """The tag of the published release with the highest version. Pre-releases do not count."""
    tags = [release["tag_name"] for release in read_releases(repository) if not release["draft"] and not release["prerelease"]]
    last = max(filter(order, tags), key=order, default=None)
    if last is None:
        raise CheckError("no published release has a version that is not a pre-release")
    return last


def last_release(repository):
    """The tag of the last published release, and the sizes of the installers that were built for it, by a push or by
    hand. A platform is missing when GitHub lists no installers for it."""
    def builds(commit):
        return read(repository, f"{RUNS}?branch=release&head_sha={commit['sha']}&per_page=50")["workflow_runs"]

    tag = last_tag(repository)
    commit = read(repository, f"commits/{tag}")
    runs = builds(commit)
    only_version = {file["filename"] for file in commit["files"]} <= set(FILES)
    if not runs and only_version and len(commit["parents"]) == 1:
        # release_source.py tags a commit of its own, which sets the version. The build ran for its parent.
        runs = builds(commit["parents"][0])
    # A run that failed can lack some platforms, which another run can have. Builds of one commit differ by 0.1 % at most,
    # whatever version they have. The run with the most platforms counts first, and the newest of those with equally many.
    built = {}
    for found in sorted((sizes(repository, run["id"]) for run in reversed(runs)), key=len):
        built |= found
    return tag, built


def growth(size, old):
    """How much larger `size` is than `old`, in percent. None without an old size."""
    return (size - old) * 100 / old if size and old else None


def shown(change):
    return "new" if change is None else f"{change:+.1f} %"


def passed(change, limit):
    """How many times `change` holds the limit."""
    return math.floor(max(change or 0, 0) / limit)


def compare(now, before, since, first, limit):
    """The report's lines, the messages for what passed another multiple of `limit` percent this night, the platforms
    whose growth counts from `before`, and those that have no earlier size. The growth of the others counts from
    `first`, which has the sizes of the build named `since`."""
    columns = {NIGHT_BEFORE: before, since: first}
    lines = ["## Download sizes", "", "| Installers for | Size |" + "".join(f" Since {name} |" for name in columns)]
    lines.append("|---|---:|" + "---:|" * len(columns))
    errors, unlisted, unknown = [], [], []
    for name, size in sorted(now.items()):
        build, old = since, first.get(name)
        if not old and before.get(name):
            build, old = NIGHT_BEFORE, before[name]
            unlisted.append(name)
        elif not old:
            unknown.append(name)
        change = growth(size, old)
        lines.append(f"| {name} | {size / 1e6:.1f} MB |" + "".join(f" {shown(growth(size, olds.get(name)))} |" for olds in columns.values()))
        if passed(change, limit) > passed(growth(before.get(name), old), limit):
            grew = f"The installers for {name} grew from {old:,} bytes in {build} to {size:,} bytes ({change:+.1f} %)"
            errors.append(f"{grew}. This is reported at each further {limit:g} %.")
    return lines, errors, unlisted, unknown


def check(repository, run, limit):
    """Writes the report on the night of `run`. Returns the exit code."""
    try:
        limit = float(limit) if re.fullmatch(r"[0-9]+(\.[0-9]+)?", limit) else 0
        if not 0 < limit < math.inf:
            raise CheckError("LIMIT_PERCENT is not a number of percent above zero")
        now, before = nights(repository, run)
        if not now:
            raise CheckError("the night has no installers to measure")
        since, first = last_release(repository)
        if not first:
            print(f"::warning title=Download sizes::GitHub no longer lists the installers built for {since}, so the growth counts from {NIGHT_BEFORE}.")
            since, first = NIGHT_BEFORE, before
        lines, errors, unlisted, unknown = compare(now, before, since, first, limit)
    except CheckError as error:
        print(f"::error title=Download sizes::{error}")
        return 1
    report = "\n".join(lines) + "\n"
    print(report)
    if unlisted:
        print(f"::warning title=Download sizes::GitHub lists no installers for {', '.join(unlisted)} built for {since}, so their growth counts from {NIGHT_BEFORE}.")
    if unknown:
        print(f"::warning title=Download sizes::There is no earlier size for {', '.join(unknown)}, so this night's growth was not checked there.")
    for message in errors:
        print(f"::error title=Download sizes::{message}")
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
        summary.write(report)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(check(os.environ["REPOSITORY"], os.environ["RUN_ID"], os.environ["LIMIT_PERCENT"]))
