"""The results of the test jobs that let ci.yml's `gate` and `earlier-names` checks pass, and those that fail them."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import textwrap
import unittest

CI = Path(__file__).parents[2] / "workflows" / "ci.yml"


def script(step):
    """The shell script of the step called `step`."""
    lines = CI.read_text(encoding="utf-8").split(f"      - name: {step}\n", 1)[1].splitlines()
    lines = lines[lines.index("        run: |") + 1 :]
    end = next((i for i, line in enumerate(lines) if line and not line.startswith(" " * 10)), len(lines))
    return textwrap.dedent("\n".join(lines[:end]))


def needs(**changes):
    """The jobs' results after a run in which everything passed, with `changes` to some of them."""
    built = {
        "result": "success",
        "outputs": {"reached": "true", "parts": "2", "tests": "skipped", "archive": "success", "doctests": "success"},
    }
    jobs = {
        "interface": built,
        "interface-tests": {"result": "success", "outputs": {}},
        "engine": built,
        "engine-tests": {"result": "success", "outputs": {}},
        "rest": {
            "result": "success",
            "outputs": {"reached": "true", "parts": "1", "tests": "success", "archive": "skipped", "doctests": "skipped"},
        },
    }
    for job, change in changes.items():
        jobs[job.replace("_", "-")] = change
    return {job: value for job, value in jobs.items() if value is not None}


UNREACHED = {
    "result": "success",
    "outputs": {"reached": "false", "parts": "2", "tests": "skipped", "archive": "skipped", "doctests": "skipped"},
}


@unittest.skipUnless(shutil.which("bash") and shutil.which("jq"), "the steps need bash and jq")
class GateResultTests(unittest.TestCase):
    def passes(self, step, jobs, **env):
        run = subprocess.run(["bash", "-c", script(step)], env={**os.environ, "NEEDS": json.dumps(jobs), **env}, capture_output=True, text=True)
        self.assertEqual(run.returncode != 0, "::error::" in run.stdout, run.stdout + run.stderr)
        return run.returncode == 0

    def gate(self, jobs, event="push"):
        return self.passes("Every group passed", jobs, EVENT=event)

    def earlier(self, jobs, groups="interface engine rest", tests="true"):
        return self.passes("The groups' result", jobs, GROUP_LIST=groups, WITH_TESTS=tests)

    def test_every_group_passed(self):
        for event in ("push", "pull_request"):
            self.assertTrue(self.gate(needs(), event))
        self.assertTrue(self.earlier(needs()))

    def test_a_part_that_did_not_pass_fails_the_checks(self):
        for result in ("failure", "cancelled", "skipped"):
            for job in ("interface_tests", "engine_tests"):
                jobs = needs(**{job: {"result": result, "outputs": {}}})
                self.assertFalse(self.gate(jobs), (job, result))
                self.assertFalse(self.gate(jobs, "pull_request"), (job, result))
                self.assertFalse(self.earlier(jobs), (job, result))
        # The other groups' checks do not depend on it.
        self.assertTrue(self.earlier(needs(engine_tests={"result": "failure", "outputs": {}}), "interface rest"))

    def test_a_check_that_does_not_wait_for_the_parts_fails(self):
        self.assertFalse(self.gate(needs(engine_tests=None)))
        self.assertFalse(self.earlier(needs(engine_tests=None)))
        self.assertFalse(self.gate(needs(engine=UNREACHED, engine_tests=None), "pull_request"))

    def test_skipped_doctests_fail_the_test_checks(self):
        jobs = needs()
        jobs["engine"] = {"result": "success", "outputs": {**jobs["engine"]["outputs"], "doctests": "skipped"}}
        self.assertFalse(self.gate(jobs))
        self.assertFalse(self.gate(jobs, "pull_request"))
        self.assertFalse(self.earlier(jobs))
        self.assertTrue(self.earlier(jobs, tests="false"))

    def test_a_failed_build_job_or_rest_fails_the_checks(self):
        for group in ("engine", "rest"):
            jobs = needs()
            jobs[group] = {**jobs[group], "result": "failure"}
            self.assertFalse(self.gate(jobs), group)
            self.assertFalse(self.earlier(jobs), group)
            self.assertTrue(self.earlier(jobs, tests="false"), group)

    def test_only_a_pull_request_leaves_a_group_out(self):
        jobs = needs(engine=UNREACHED, engine_tests={"result": "skipped", "outputs": {}})
        self.assertTrue(self.gate(jobs, "pull_request"))
        self.assertFalse(self.gate(jobs))
        self.assertFalse(self.earlier(jobs, tests="false"))


if __name__ == "__main__":
    unittest.main()
