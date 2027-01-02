#!/usr/bin/env python3
"""Report how long the tests of each shard of windows-tests.yml take.

The workflow runs this after the shards, with GATE_SHARDS (their number), TIMES (the folder with the file
`test-times-<shard>.tsv` of each shard) and GITHUB_STEP_SUMMARY. A file has the line `start` before each run
of nextest, and after it a line for each test, which is its milliseconds, a tab and its name, and the line
`end` (xtask/src/test_times.rs). The report has the minutes of test time of each shard, a warning when the
largest is over 1.5 times the smallest, and every test over 60 seconds. It compares the sum of the times of
the tests, and not the time on the clock. A shard whose times are missing or incomplete is not compared.
Neither warning fails the run.
"""
import math
import os
from pathlib import Path
import re
import sys

MAX_RATIO = 1.5
SLOW_SECONDS = 60
MARKS = ("start", "end")
TIME = re.compile(r"([0-9]{1,15})\t(.+)")


def read_times(file):
    """The (milliseconds, test) of each test in `file`, and whether every run that started has ended.

    None when there is no such file, when it has no test, or when a line is none of a shard's.
    """
    try:
        lines = file.read_text(encoding="utf-8").split("\n")
    except (OSError, ValueError):
        return None
    tests = [TIME.fullmatch(line) for line in lines if line and line not in MARKS]
    if not tests or not all(tests):
        return None
    starts, ends = (lines.count(mark) for mark in MARKS)
    return [(int(test[1]), test[2]) for test in tests], 0 < starts == ends


def minutes(milliseconds):
    return f"{milliseconds / 60_000:.1f}"


def imbalance(sums):
    """The warning for `sums`, the milliseconds by shard, or None when they are close enough."""
    if len(sums) < 2:
        return None
    large, small = max(sums, key=sums.get), min(sums, key=sums.get)
    if sums[large] <= MAX_RATIO * sums[small]:
        return None
    # Rounded up, so that it is above the limit. Tests can take 0 milliseconds, which gives no ratio.
    ratio = f", a ratio of {math.ceil(100 * sums[large] / sums[small]) / 100:.2f}" if sums[small] else ""
    return (f"Shard {large} has {minutes(sums[large])} minutes of tests and shard {small} has {minutes(sums[small])}{ratio}. "
            f"Move crates between them in xtask/src/shards.rs, so that the ratio is at most {MAX_RATIO}.")


def report(shards):
    """The lines of the summary and the warnings for `shards`, the result of `read_times` by the shard's number."""
    lines = ["### Test time of each shard", "", "| Shard | Tests | Minutes |", "|---:|---:|---:|"]
    sums, slow, left_out = {}, [], []
    for shard, found in shards.items():
        times, complete = found or ([], False)
        total = sum(time for time, _ in times)
        if complete:
            sums[shard] = total
        else:
            left_out.append(str(shard))
        note = "" if complete else " (incomplete)"
        lines.append(f"| {shard} | {len(times):,} | {minutes(total)}{note} |" if times else f"| {shard} | no times | |")
        slow += [(time, shard, test) for time, test in times if time > SLOW_SECONDS * 1000]
    warnings = []
    if left_out:
        warnings.append(f"The comparison leaves out shard {', '.join(left_out)}, whose test times are missing or incomplete.")
    uneven = imbalance(sums)
    if uneven:
        warnings.append(uneven)
    for warning in warnings:
        lines += ["", warning]
    lines += ["", f"### Tests over {SLOW_SECONDS} seconds", ""]
    if slow:
        lines += ["| Seconds | Shard | Test |", "|---:|---:|---|"]
        lines += [f"| {time / 1000:.1f} | {shard} | `{test}` |" for time, shard, test in sorted(slow, key=lambda row: (-row[0], row[2]))]
    else:
        lines.append("None.")
    return lines, warnings


def main(environment):
    """Writes the report and returns the exit code."""
    folder = Path(environment["TIMES"])
    shards = {shard: read_times(folder / f"test-times-{shard}.tsv") for shard in range(1, int(environment["GATE_SHARDS"]) + 1)}
    lines, warnings = report(shards)
    print("\n".join(lines))
    for warning in warnings:
        print(f"::warning title=Test time::{warning}")
    with open(environment["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
        summary.write("\n".join(lines) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(os.environ))
