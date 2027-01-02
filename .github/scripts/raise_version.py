#!/usr/bin/env python3
"""Open a pull request with the version that `cargo xtask version set next` wrote.

release.yml runs this in a checkout of main with GH_TOKEN, REPOSITORY (owner/name) and
GITHUB_STEP_SUMMARY. Without a change to Cargo.toml it ends at once. Otherwise it commits Cargo.toml
and Cargo.lock to the branch BRANCH and opens a pull request against main, or updates the one that is
open. When GitHub refuses that, it writes a warning with the command to run by hand, and ends with
exit code 0.
"""
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import time

BRANCH = "version/next"
# GitHub works out whether a pull request conflicts after it is asked: how often to ask, and the seconds in between.
ASKS, WAIT = 6, 5
FILES = ["Cargo.toml", "Cargo.lock"]
AUTHOR = ["-c", "user.name=github-actions[bot]", "-c", "user.email=41898282+github-actions[bot]@users.noreply.github.com"]
# git asks the GitHub CLI for the token, so the token is in no command line and no file.
LOGIN = ["-c", "credential.helper=", "-c", "credential.helper=!gh auth git-credential"]
BODY = """## What and why

`main` has the version of the next release, with `-dev`. The newest release has a version that is not lower than the one on `main`, so this raises `main` to the version in the title with `cargo xtask version set next`. Only the version of the workspace's own crates changes.

## How it was tested

No checks have run: a pull request that a workflow opens does not start them. Close and reopen it to start them. The workflow writes the branch `version/next` again when a newer version is due, when `Cargo.lock` changes on `main`, or when it conflicts with `main`.
"""


class CommandError(Exception):
    """A command that did not work, with what it wrote."""


def run(*command):
    """The output of `command`."""
    try:
        result = subprocess.run(command, capture_output=True, text=True, timeout=120, check=False)
    except (OSError, subprocess.TimeoutExpired) as error:
        raise CommandError(f"{command[0]} did not answer: {error}") from error
    if result.returncode != 0:
        raise CommandError((result.stderr or result.stdout).strip() or f"{command[0]} ended with exit code {result.returncode}")
    return result.stdout


def workspace_version(manifest):
    """The version in [workspace.package] of the root Cargo.toml."""
    after = re.split(r"^\[workspace\.package\]\s*$", manifest, maxsplit=1, flags=re.MULTILINE)
    section = re.split(r"^\[", after[-1], maxsplit=1, flags=re.MULTILINE)[0]
    version = len(after) == 2 and re.search(r'^version\s*=\s*"([^"]+)"', section, re.MULTILINE)
    if not version:
        raise CommandError("Cargo.toml has no version in [workspace.package]")
    return version[1]


def open_pull(repository):
    """The open pull request from this repository's BRANCH to main, or None."""
    fields = "number,title,mergeable,isCrossRepository"
    answer = run("gh", "pr", "list", "--repo", repository, "--head", BRANCH, "--base", "main", "--state", "open", "--json", fields)
    try:
        # A fork can have a branch with the same name.
        return next((pull for pull in json.loads(answer) if not pull["isCrossRepository"]), None)
    except (ValueError, KeyError, TypeError) as error:
        raise CommandError(f"the list of pull requests cannot be read: {error!r}") from error


def pull_with_state(repository):
    """The open pull request, asked for again while GitHub does not know yet whether it conflicts with main."""
    for asked in range(ASKS):
        if asked:
            time.sleep(WAIT)
        pull = open_pull(repository)
        if not pull or pull["mergeable"] != "UNKNOWN":
            break
    return pull


def push(title):
    """Commits FILES on top of main and makes that commit the branch BRANCH."""
    ref = f"refs/heads/{BRANCH}"
    old = run("git", "ls-remote", "origin", ref).split("\t")[0]
    run("git", *AUTHOR, "commit", "--quiet", "-m", title, "--", *FILES)
    # An empty `old` means that the branch must not exist yet.
    run("git", *LOGIN, "push", "--quiet", f"--force-with-lease={ref}:{old}", "origin", f"HEAD:{ref}")


def branch_is_current(version):
    """Whether BRANCH has `version` and the lock file that main needs for it."""
    run("git", "fetch", "--quiet", "--depth=1", "origin", f"refs/heads/{BRANCH}")
    same_lock = not run("git", "diff", "--name-only", "FETCH_HEAD", "--", "Cargo.lock")
    return same_lock and workspace_version(run("git", "show", "FETCH_HEAD:Cargo.toml")) == version


def publish(repository, version):
    """Brings the pull request for `version` up to date. The result is what was done, and the reason and the command to
    run by hand when GitHub refused it, or None."""
    title = f"Version: main is {version}"
    by_hand = f"cargo xtask version set {version}"
    try:
        pull = pull_with_state(repository)
        # A state that stays unknown can hide a conflict, so the branch is then made again.
        current = pull and pull["mergeable"] == "MERGEABLE" and branch_is_current(version)
        if current and pull["title"] == title:
            return f"Pull request #{pull['number']} already raises main to {version}.", None
        if not current:
            push(title)
        if pull:
            by_hand = shlex.join(["gh", "pr", "edit", str(pull["number"]), "--repo", repository, "--title", title])
            run("gh", "api", "--silent", "-X", "PATCH", f"repos/{repository}/pulls/{pull['number']}", "-f", f"title={title}")
            return f"Pull request #{pull['number']} now raises main to {version}.", None
        by_hand = shlex.join(["gh", "pr", "create", "--repo", repository, "--base", "main", "--head", BRANCH, "--title", title, "--body", ""])
        link = run("gh", "api", "-X", "POST", f"repos/{repository}/pulls", "--jq", ".html_url",
                   "-f", f"title={title}", "-f", f"body={BODY}", "-f", "base=main", "-f", f"head={BRANCH}")
        return f"{link.strip()} raises main to {version}.", None
    except CommandError as error:
        return None, (str(error), by_hand)


def main(environment):
    """Runs the script with the variables in `environment` and returns the exit code: 1 when the checkout cannot be read,
    and 0 otherwise, also when GitHub refused the pull request."""
    try:
        if not run("git", "diff", "--name-only", "HEAD", "--", "Cargo.toml"):
            print("The version of main stays.")
            return 0
        version = workspace_version(Path("Cargo.toml").read_text(encoding="utf-8"))
    except CommandError as error:
        print(f"::error title=Version of main::{annotation(str(error))}")
        return 1
    done, refused = publish(environment["REPOSITORY"], version)
    if refused:
        reason, by_hand = refused
        done = f"The pull request that raises main to {version} was not brought up to date. Run `{by_hand}` by hand."
        print(f"::warning title=Version of main::{annotation(f'{done} {reason}')}")
        done += f"\n\n```text\n{reason}\n```"
    else:
        print(done)
    with open(environment["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
        summary.write(f"### Version of main\n\n{done}\n")
    return 0


def annotation(text):
    """`text` as the message of a workflow command, which takes its line breaks escaped."""
    return text.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")


if __name__ == "__main__":
    sys.exit(main(os.environ))
