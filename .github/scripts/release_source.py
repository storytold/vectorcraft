#!/usr/bin/env python3
"""Commit the version that `cargo xtask version set` wrote, for the tag of the release.

release.yml runs this in a checkout of the release branch with GH_TOKEN, REPOSITORY (owner/name),
GITHUB_OUTPUT and GITHUB_STEP_SUMMARY. The new commit is on top of the one that is built and changes
Cargo.toml and Cargo.lock. GitHub makes it from the files, so nothing is pushed to the release branch.
A branch of its own, version/v<version>-<start of the SHA>, keeps the commit until the draft is
published; release.yml then deletes the branches of that version. The output `commit` has the SHA, and is
not written when the files did not change.
"""
import json
import os
from pathlib import Path
import sys
import tempfile

from raise_version import FILES, CommandError, annotation, run, workspace_version


def create(path, body, answer=".sha"):
    """The field `answer` of what GitHub makes from `body`."""
    with tempfile.TemporaryDirectory() as folder:
        file = Path(folder) / "body.json"
        file.write_text(json.dumps(body), encoding="utf-8")
        return run("gh", "api", "-X", "POST", path, "--input", str(file), "--jq", answer).strip()


def commit_version(repository, version):
    """Makes the commit on top of HEAD and returns its SHA."""
    tree = create(f"repos/{repository}/git/trees", {
        "base_tree": run("git", "rev-parse", "HEAD^{tree}").strip(),
        # Read as bytes, so that the line endings stay.
        "tree": [{"path": name, "mode": "100644", "type": "blob", "content": Path(name).read_bytes().decode("utf-8")} for name in FILES],
    })
    return create(f"repos/{repository}/git/commits", {
        "message": f"Release: VectorCraft v{version}",
        "tree": tree,
        "parents": [run("git", "rev-parse", "HEAD").strip()],
    })


def main(environment):
    """Runs the script with the variables in `environment` and returns the exit code: 1 when the commit could not be
    made, and 0 otherwise, also when none is needed or GitHub refused the branch."""
    repository = environment["REPOSITORY"]
    try:
        changed = run("git", "diff", "--name-only", "HEAD").splitlines()
        if not changed:
            print("The release branch has the version of the release.")
            return 0
        if not set(changed) <= set(FILES):
            raise CommandError(f"setting the version changed {', '.join(changed)}, and not only {' and '.join(FILES)}")
        version = workspace_version(Path("Cargo.toml").read_text(encoding="utf-8"))
        commit = commit_version(repository, version)
    except CommandError as error:
        print(f"::error title=Source of the release::{annotation(str(error))}")
        return 1
    with open(environment["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
        output.write(f"commit={commit}\n")
    done = f"Publishing v{version} tags {commit}, which sets the version on top of the commit that is built."
    print(done)
    branch = f"version/v{version}-{commit[:9]}"
    try:
        create(f"repos/{repository}/git/refs", {"ref": f"refs/heads/{branch}", "sha": commit}, ".ref")
    except CommandError as error:
        refused = f"The branch {branch} was not made. Create a branch at {commit} by hand, which keeps the commit until v{version} is published."
        print(f"::warning title=Source of the release::{annotation(f'{refused} {error}')}")
        done += f"\n\n{refused}\n\n```text\n{error}\n```"
    with open(environment["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
        summary.write(f"### Source of the release\n\n{done}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(os.environ))
