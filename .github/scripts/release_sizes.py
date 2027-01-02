#!/usr/bin/env python3
"""Compare the size of a release's downloads with those of the release before it.

release.yml runs this once the draft release has its files, with GH_TOKEN, REPOSITORY (owner/name),
VERSION (without a leading v), LIMIT_PERCENT and GITHUB_STEP_SUMMARY. It adds a table to the job
summary, and ends with exit code 1 when a download grew by more than the limit since the release before
it, which can be a release candidate and a draft. Growth past the limit since the last published
release that is not a pre-release is a warning. The order of releases is that of their versions.
"""
import json
import math
import os
import re
import subprocess
import sys

# The report leaves out checksums, signatures and other files below this size.
SMALLEST = 1_000_000
NUMBER = "(?:0|[1-9][0-9]*)"
VERSION = re.compile(rf"v({NUMBER})\.({NUMBER})\.({NUMBER})(?:-([0-9A-Za-z.-]+))?")


class CheckError(Exception):
    """The sizes could not be compared."""


def read_releases(repository):
    """Every release of `repository`, drafts included when the token may write to it."""
    releases = []
    page = 1
    while True:
        path = f"repos/{repository}/releases?per_page=50&page={page}"
        answer = subprocess.run(["gh", "api", path], check=False, capture_output=True, text=True)
        if answer.returncode != 0:
            raise CheckError(f"GitHub did not list the releases: {' '.join(answer.stderr.split())}")
        rows = json.loads(answer.stdout)
        releases += rows
        if len(rows) < 50:
            return releases
        page += 1


def downloads(release):
    """The size of each file by its name, with `*` in place of the version."""
    version = release["tag_name"].removeprefix("v")
    return {asset["name"].replace(version, "*"): asset["size"] for asset in release["assets"]}


def order(tag):
    """A key that sorts release tags as Semantic Versioning does. None for a nightly build, for a version
    with build metadata (`+...`) and for a tag that is no version."""
    match = VERSION.fullmatch(tag)
    if match is None:
        return None
    parts = match[4].split(".") if match[4] else []
    if parts[:1] == ["nightly"] or any(not part or (part.isdigit() and part != str(int(part))) for part in parts):
        return None
    stage = [(0, int(part), "") if part.isdigit() else (1, 0, part) for part in parts]
    return [int(match[n]) for n in (1, 2, 3)], not parts, stage


def pick(releases, version):
    """The release of `version`, the one before it, and the last published one before it that is no
    pre-release."""
    tag = f"v{version}"
    this = next((release for release in releases if release["tag_name"] == tag), None)
    earlier = [
        release
        for release in releases
        if order(release["tag_name"])
        and order(release["tag_name"]) < order(tag)
        and any(size >= SMALLEST for size in downloads(release).values())
    ]
    earlier.sort(key=lambda release: order(release["tag_name"]), reverse=True)
    before = next(iter(earlier), None)
    stable = next((release for release in earlier if not release["draft"] and not release["prerelease"]), None)
    return this, before, stable


def growth(size, name, release):
    """How much larger `size` is than the file `name` of `release`, in percent. None when `release` has
    no such file."""
    old = downloads(release).get(name) if release else None
    return (size - old) * 100 / old if old else None


def shown(change, release):
    """A growth as the table shows it: `new` for a file `release` does not have, and a dash without a release."""
    if release is None:
        return "-"
    return "new" if change is None else f"{change:+.1f} %"


def over(name, size, release, limit):
    """The message for a growth past `limit` percent, as a list with one entry or none."""
    change = growth(size, name, release)
    if change is None or change <= limit:
        return []
    old = downloads(release)[name]
    grew = f"{name} grew from {old:,} bytes in {release['tag_name']} to {size:,} bytes ({change:+.1f} %)"
    return [f"{grew}. The limit is {limit:g} %."]


def compare(this, before, stable, limit):
    """The report's lines, the messages for downloads that grew by more than `limit` percent since
    `before`, and those for the same growth since `stable`."""
    titles = [f"Since {release['tag_name']}" if release else "Since the last release" for release in (before, stable)]
    lines = ["## Download sizes", "", f"| Download | Size | {titles[0]} | {titles[1]} |", "|---|---:|---:|---:|"]
    errors, warnings = [], []
    for name, size in sorted(downloads(this).items()):
        if size < SMALLEST:
            continue
        change, whole = growth(size, name, before), growth(size, name, stable)
        lines.append(f"| {name} | {size / 1e6:.1f} MB | {shown(change, before)} | {shown(whole, stable)} |")
        errors += over(name, size, before, limit)
        if stable is not before:
            warnings += over(name, size, stable, limit)
    return lines, errors, warnings


def check(repository, version, limit):
    """Writes the report on the release of `version`. Returns the exit code."""
    try:
        limit = float(limit) if re.fullmatch(r"[0-9]+(\.[0-9]+)?", limit) else math.inf
        if math.isinf(limit):
            raise CheckError("LIMIT_PERCENT is not a number of percent")
        if order(f"v{version}") is None:
            raise CheckError(f"{version!r} is not a version such as 1.2.0 or 1.2.0-rc.1")
        this, before, stable = pick(read_releases(repository), version)
        if this is None:
            raise CheckError(f"{repository} has no release v{version} that this token can read")
        lines, errors, warnings = compare(this, before, stable, limit)
        if len(lines) == 4:
            raise CheckError(f"v{version} has no downloads to measure")
    except CheckError as error:
        print(f"::error title=Download sizes::{error}")
        return 1
    report = "\n".join(lines) + "\n"
    print(report)
    for message in warnings:
        print(f"::warning title=Download sizes::{message}")
    for message in errors:
        print(f"::error title=Download sizes::{message}")
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
        summary.write(report)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(check(os.environ["REPOSITORY"], os.environ["VERSION"].removeprefix("v"), os.environ["LIMIT_PERCENT"]))
