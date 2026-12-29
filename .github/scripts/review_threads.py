#!/usr/bin/env python3
"""Stop a pull request's tests while one of its review threads is unresolved.

start-ci.yml runs this with GH_TOKEN, REPOSITORY (owner/name), PULL_REQUEST (the number) and LABEL
(the label that started the run). It writes `run=true` to GITHUB_OUTPUT when every thread is
resolved. An unresolved thread and a failed read both end it with exit code 1.
"""
import json
import os
import subprocess
import sys

# One page of a pull request's review threads, with the link of each thread's first comment.
QUERY = """
query($owner: String!, $name: String!, $number: Int!, $cursor: String) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      reviewThreads(first: 100, after: $cursor) {
        pageInfo { hasNextPage endCursor }
        nodes { isResolved comments(first: 1) { nodes { url } } }
      }
    }
  }
}
"""


class ReadError(Exception):
    """GitHub's answer does not say which review threads are unresolved."""


def github_page(repository, number, cursor):
    """The answer for one page of review threads, from the GitHub CLI."""
    owner, name = repository.split("/")
    command = ["gh", "api", "graphql", "-f", f"query={QUERY}", "-f", f"owner={owner}", "-f", f"name={name}", "-F", f"number={number}"]
    if cursor is not None:
        command += ["-f", f"cursor={cursor}"]
    try:
        result = subprocess.run(command, capture_output=True, text=True, timeout=60, check=False)
    except (OSError, subprocess.TimeoutExpired) as error:
        raise ReadError(f"gh did not answer: {error}") from error
    if result.returncode != 0:
        raise ReadError(result.stderr.strip() or f"gh ended with exit code {result.returncode}")
    try:
        return json.loads(result.stdout)
    except ValueError as error:
        raise ReadError(f"the answer is not JSON: {error}") from error


def unresolved_threads(read_page):
    """The link of each unresolved thread, outdated ones included. `read_page(cursor)` gives the
    answer for the page after `cursor`, which is None for the first page. A thread without a comment
    has an empty link."""
    links, cursor, seen = [], None, set()
    while True:
        answer = read_page(cursor)
        try:
            threads = answer["data"]["repository"]["pullRequest"]["reviewThreads"]
            nodes = threads["nodes"]
            if not isinstance(nodes, list):
                raise ReadError(f"the review threads are not a list: {nodes!r}")
            for thread in nodes:
                resolved = thread["isResolved"]
                if not isinstance(resolved, bool):
                    raise ReadError(f"a thread is neither resolved nor unresolved: {resolved!r}")
                if not resolved:
                    comments = thread["comments"]["nodes"]
                    links.append(comments[0]["url"] if comments else "")
            more, cursor = threads["pageInfo"]["hasNextPage"], threads["pageInfo"]["endCursor"]
        except (KeyError, TypeError) as error:
            raise ReadError(f"the answer has no review threads: {error!r}") from error
        if more is False:
            return links
        if more is not True or not isinstance(cursor, str) or not cursor or cursor in seen:
            raise ReadError("the answer does not say where the next page starts")
        seen.add(cursor)


def blocked_message(links, label):
    """What the run says when the threads at `links` are unresolved."""
    count = "1 review thread is" if len(links) == 1 else f"{len(links)} review threads are"
    return f"{count} unresolved, so the tests did not start. Resolve every thread, then remove the label {label} and add it again."


def main(environment, read_page=github_page):
    """Runs the check and returns the exit code."""
    repository, number, label = (environment[key] for key in ("REPOSITORY", "PULL_REQUEST", "LABEL"))
    try:
        links = unresolved_threads(lambda cursor: read_page(repository, number, cursor))
    except ReadError as error:
        # A workflow command ends at the line end.
        reason = " ".join(str(error).split())
        print(f"::error::The review threads could not be read, so the tests did not start. {reason}")
        return 1
    if links:
        print(f"::error::{blocked_message(links, label)}")
        for link in links:
            print(link or "(a thread without a comment)")
        return 1
    print("Every review thread is resolved.")
    with open(environment["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
        output.write("run=true\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(os.environ))
