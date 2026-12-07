#!/usr/bin/env python3
"""Checks for ci-clear-rolling-cache.py with recorded GitHub API answers; no network.

    python3 scripts/ci-clear-rolling-cache-tests.py
"""
import contextlib
from datetime import datetime, timedelta, timezone
import importlib.util
import io
import os
from pathlib import Path
import re
import subprocess
import unittest
from unittest import mock

_spec = importlib.util.spec_from_file_location("clear", Path(__file__).with_name("ci-clear-rolling-cache.py"))
clear = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(clear)

WARM = "gate / build (ubuntu-24.04)"
ME = [{"name": "cold cache clear", "status": "in_progress"}]


def warm_job(status, conclusion=None, steps=(), started_at="2026-11-28T03:40:00Z"):
    return {
        "name": WARM,
        "status": status,
        "conclusion": conclusion,
        "started_at": started_at,
        "steps": [{"name": n, "status": s, "conclusion": c} for n, s, c in steps],
    }


def earlier(conclusion):
    return [{"name": WARM, "conclusion": conclusion}, {"name": "cold cache clear", "conclusion": "failure"}]


def split_job(shard, status, completed_at=None):
    return {"name": f"gate / cache warm {shard}/5 (ubuntu-24.04)", "status": status,
            "conclusion": "success" if status == "completed" else None, "completed_at": completed_at}


class SaveStep(unittest.TestCase):
    def test_the_leg_is_saving_once_its_save_step_starts(self):
        self.assertFalse(clear.saving(warm_job("in_progress", steps=[("Setup", "completed", "success"), ("Gate", "in_progress", None)])))
        self.assertTrue(clear.saving(warm_job("in_progress", steps=[("Gate", "completed", "success"), ("Post Setup", "in_progress", None)])))

    def test_other_post_steps_are_not_the_save(self):
        job = warm_job("in_progress", steps=[("Gate", "completed", "success"), ("Post Harden runner", "in_progress", None)])
        self.assertFalse(clear.saving(job))

    def test_a_leg_canceled_during_its_save_saves_nothing(self):
        job = warm_job("completed", "cancelled", [("Gate", "completed", "success"), ("Post Setup", "completed", "cancelled")])
        self.assertTrue(clear.saving(job))
        self.assertTrue(clear.saves_nothing(job))

    def test_a_leg_that_ended_with_its_save_still_running_saves_nothing(self):
        job = warm_job("completed", "cancelled", [("Gate", "completed", "success"), ("Post Setup", "in_progress", None)])
        self.assertTrue(clear.saves_nothing(job))

    def test_a_running_or_finished_save_counts_as_saved(self):
        running = warm_job("in_progress", steps=[("Gate", "completed", "success"), ("Post Setup", "in_progress", None)])
        done = warm_job("completed", "failure", [("Gate", "completed", "success"), ("Post Setup", "completed", "success"),
                                                  ("Post Harden runner", "completed", "failure")])
        self.assertFalse(clear.saves_nothing(running))
        self.assertFalse(clear.saves_nothing(done))

    def test_a_failed_step_before_the_save_saves_nothing(self):
        job = lambda c: warm_job("in_progress", steps=[("Gate", "completed", c), ("Post Setup", "in_progress", None)])
        self.assertTrue(clear.saves_nothing(job("failure")))
        self.assertTrue(clear.saves_nothing(job("cancelled")))
        self.assertFalse(clear.saves_nothing(job("success")))
        tolerated = warm_job("in_progress", steps=[("Gate", "completed", "success"), ("Trim the cache entry to this build", "completed", "failure"),
                                                   ("Post Setup", "in_progress", None)])
        self.assertFalse(clear.saves_nothing(tolerated))


class Deadline(unittest.TestCase):
    began = datetime(2026, 11, 28, 3, 37, tzinfo=timezone.utc)

    def test_the_wait_is_timed_from_the_leg_start(self):
        late = warm_job("in_progress", started_at="2026-11-28T04:00:00Z")
        before_limit = clear.parse_time("2026-11-28T04:00:00Z") + timedelta(seconds=clear.GIVE_UP_SECONDS - 60)
        after_limit = clear.parse_time("2026-11-28T04:00:00Z") + timedelta(seconds=clear.GIVE_UP_SECONDS + 60)
        self.assertGreater((before_limit - self.began).total_seconds(), clear.GIVE_UP_SECONDS)
        self.assertFalse(clear.gave_up(late, before_limit))
        self.assertTrue(clear.gave_up(late, after_limit))
        self.assertFalse(clear.start_overdue(late, after_limit, self.began))

    def test_a_leg_that_never_starts_is_timed_from_the_script_start(self):
        queued = warm_job("queued", started_at="2026-11-28T03:38:00Z")
        before_limit = self.began + timedelta(seconds=clear.START_SECONDS - 60)
        after_limit = self.began + timedelta(seconds=clear.START_SECONDS + 60)
        self.assertFalse(clear.start_overdue(None, before_limit, self.began))
        self.assertTrue(clear.start_overdue(None, after_limit, self.began))
        self.assertTrue(clear.start_overdue(queued, after_limit, self.began))
        self.assertFalse(clear.gave_up(queued, after_limit))

    def test_a_leg_that_starts_after_the_start_limit_fails(self):
        at = lambda seconds: warm_job("in_progress", started_at=(self.began + timedelta(seconds=seconds)).isoformat())
        self.assertTrue(clear.started_late(at(clear.START_SECONDS + 5), self.began))
        self.assertFalse(clear.started_late(at(clear.START_SECONDS - 10), self.began))
        self.assertFalse(clear.started_late(warm_job("queued"), self.began))
        self.assertFalse(clear.started_late(None, self.began))

    def test_split_progress_suspends_the_start_deadline(self):
        for status in ("queued", "in_progress"):
            with self.subTest(status=status):
                jobs = [split_job(1, "completed", "2026-11-28T06:00:00Z"), split_job(2, status)]
                ready = clear.start_wait_began(jobs, self.began)
                self.assertIsNone(ready)
                now = self.began + timedelta(seconds=clear.START_SECONDS + 60)
                self.assertFalse(clear.start_overdue(None, now, ready))
                self.assertFalse(clear.started_late(warm_job("in_progress", started_at=now.isoformat()), ready))

    def test_the_last_split_completion_starts_the_wait(self):
        jobs = [split_job(1, "completed", "2026-11-28T08:00:00Z"),
                split_job(2, "completed", "2026-11-28T07:00:00Z")]
        ready = clear.start_wait_began(jobs, self.began)
        self.assertEqual(ready, clear.parse_time("2026-11-28T08:00:00Z"))
        self.assertFalse(clear.start_overdue(None, ready + timedelta(seconds=clear.START_SECONDS), ready))
        self.assertTrue(clear.start_overdue(None, ready + timedelta(seconds=clear.START_SECONDS + 1), ready))
        self.assertFalse(clear.started_late(warm_job("in_progress", started_at="2026-11-28T08:01:00Z"), ready))
        late = warm_job("in_progress", started_at=(ready + timedelta(seconds=clear.START_SECONDS + 1)).isoformat())
        self.assertTrue(clear.started_late(late, ready))

    def test_without_split_legs_the_script_start_starts_the_wait(self):
        self.assertEqual(clear.start_wait_began([], self.began), self.began)
        self.assertEqual(clear.start_wait_began(ME + [warm_job("queued")], self.began), self.began)

    def test_a_split_completion_without_a_timestamp_does_not_start_the_wait(self):
        self.assertIsNone(clear.start_wait_began([split_job(1, "completed")], self.began))


class Workflow(unittest.TestCase):
    ci = (Path(__file__).resolve().parent.parent / ".github" / "workflows" / "ci.yml").read_text()

    def timeout_minutes(self, job):
        """The first `timeout-minutes` under `job` in ci.yml."""
        lines = self.ci.splitlines()
        start = lines.index(f"  {job}:") + 1
        for line in lines[start:]:
            if re.match(r"  \S", line):
                break
            match = re.match(r"\s+timeout-minutes: (\d+)$", line)
            if match:
                return int(match.group(1))
        self.fail(f"no timeout-minutes under {job}")

    def test_the_job_outlasts_the_start_wait_and_the_save_wait(self):
        # Without split legs, five minutes remain for setup and deletion.
        spare = self.timeout_minutes("cold-cache-clear") * 60 - clear.START_SECONDS - clear.GIVE_UP_SECONDS
        self.assertGreaterEqual(spare, 5 * 60)

    def test_the_job_allows_both_warm_builds_within_the_hosted_job_limit(self):
        # Runner waits and the full start allowance may exceed the 360-minute job limit.
        timeout = self.timeout_minutes("cold-cache-clear")
        spare = timeout * 60 - self.timeout_minutes("gate") * 60 - clear.GIVE_UP_SECONDS
        self.assertGreaterEqual(spare, 5 * 60)
        self.assertEqual(timeout, 360)

    def test_the_save_wait_outlasts_the_gate(self):
        self.assertGreater(clear.GIVE_UP_SECONDS, self.timeout_minutes("gate") * 60)


class Jobs(unittest.TestCase):
    def test_only_the_warm_leg_counts(self):
        jobs = [{"name": "gate / test 1/5 (ubuntu-24.04)"}, {"name": "gate / build (${{ matrix.os }})"},
                {"name": "gate / cache warm (ubuntu-24.04)"}, {"name": WARM}]
        self.assertEqual(clear.warm_job(jobs), jobs[3])
        self.assertIsNone(clear.warm_job(jobs[:3]))

    def test_a_rerun_of_failed_jobs_skips_a_leg_that_succeeded(self):
        grace = clear.RERUN_GRACE_SECONDS
        failed_shard = [{"name": "gate / test 3/6 (ubuntu-24.04)", "status": "in_progress"}]
        self.assertTrue(clear.not_in_attempt(ME, {1: earlier("success")}, grace))
        self.assertTrue(clear.not_in_attempt(ME + failed_shard, {1: earlier("success")}, grace))
        self.assertTrue(clear.not_in_attempt(ME, {1: earlier("success"), 2: [{"name": "cold cache clear"}]}, grace))
        self.assertTrue(clear.not_in_attempt(ME, {1: earlier("failure"), 2: [{"name": "cold cache clear"}], 3: earlier("success")}, grace))

    def test_an_attempt_is_watched_for_the_grace_period_first(self):
        self.assertFalse(clear.not_in_attempt(ME, {1: earlier("success")}, clear.RERUN_GRACE_SECONDS - 1))

    def test_a_leg_that_did_not_succeed_is_waited_for(self):
        grace = clear.RERUN_GRACE_SECONDS
        self.assertFalse(clear.not_in_attempt(ME, {1: earlier("cancelled")}, grace))
        self.assertFalse(clear.not_in_attempt(ME, {}, grace))
        self.assertFalse(clear.not_in_attempt(ME, {1: earlier("success"), 2: earlier("failure")}, grace))

    def test_a_rerun_of_all_jobs_is_waited_for(self):
        select = [{"name": "gate / select legs", "status": "queued"}]
        self.assertFalse(clear.not_in_attempt(ME + select, {1: earlier("success")}, clear.GIVE_UP_SECONDS))

    def test_a_failed_select_or_build_stops_the_wait(self):
        done = lambda n, c: {"name": n, "status": "completed", "conclusion": c}
        self.assertTrue(clear.legs_stopped([done("gate / select legs", "failure")]))
        self.assertTrue(clear.legs_stopped([done("gate / select legs", "success"), done("gate / build (ubuntu-24.04)", "cancelled")]))
        self.assertFalse(clear.legs_stopped([done("gate / select legs", "success"), done("gate / build (${{ matrix.os }})", "skipped")]))
        self.assertFalse(clear.legs_stopped([done("gate / test 1/5 (ubuntu-24.04)", "failure")]))
        # With warm-split, the saving `cache warm (<os>)` leg also needs every `cache warm <k>/<N>` leg.
        self.assertTrue(clear.legs_stopped([done("gate / cache warm 2/5 (ubuntu-24.04)", "failure")]))
        self.assertFalse(clear.legs_stopped([done("gate / cache warm 2/5 (ubuntu-24.04)", "success")]))


class Caches(unittest.TestCase):
    def test_every_page_is_read(self):
        entries = [{"id": n, "key": f"v2-rust-a013-gate-crates-Linux-x64-{n}"} for n in range(2 * clear.PAGE_SIZE + 3)]
        pages = []

        def fetch(page):
            pages.append(page)
            start = (page - 1) * clear.PAGE_SIZE
            return {"actions_caches": entries[start:start + clear.PAGE_SIZE]}

        self.assertEqual(clear.all_caches(fetch), entries)
        self.assertEqual(pages, [1, 2, 3])

    def test_only_rolling_crates_entries_are_deleted(self):
        caches = [
            {"key": "v2-rust-a013-gate-crates-Linux-x64-46055934-01d60c35"},
            {"key": "v2-rust-a013-gate-Linux-x64-46055934-01d60c35"},
            {"key": "v1-affinity-rust-a013-gate-Linux-x64-b541f517-01d60c35"},
            {"key": "v0-rust-build-Linux-x64-1fd829d9-01d60c35"},
        ]
        self.assertEqual(clear.rolling_entries(caches), caches[:1])

    def test_entries_created_after_the_run_started_are_kept(self):
        rolling = lambda created: {"key": "v2-rust-ab-gate-crates-Linux-x64-1", "created_at": created}
        old, same_minute_push = rolling("2026-11-27T03:00:00.5Z"), rolling("2026-11-28T03:40:00Z")
        self.assertEqual(clear.created_before([old, same_minute_push], "2026-11-28T03:37:10Z"), [old])


class Clock(datetime):
    @classmethod
    def now(cls, tz=None):
        return datetime(2026, 11, 28, 4, 0, tzinfo=timezone.utc)


class BeforeSaving(unittest.TestCase):
    def run_main(self, polls):
        began = Clock.now()
        current = began
        remaining = iter(polls)

        class PollClock(datetime):
            @classmethod
            def now(cls, tz=None):
                return current

        def gh(url):
            nonlocal current
            if "/jobs?" in url:
                minutes, jobs = next(remaining)
                current = began + timedelta(minutes=minutes)
                return {"jobs": ME + jobs}
            if "/caches?" in url:
                return {"actions_caches": []}
            return {"run_started_at": began.isoformat()}

        env = {"GITHUB_REPOSITORY": "storytold/vectorcraft", "GITHUB_RUN_ID": "1", "GITHUB_RUN_ATTEMPT": "1"}
        with mock.patch.object(clear, "gh", gh), mock.patch.object(clear.time, "sleep"), \
                mock.patch.object(clear, "datetime", PollClock), mock.patch.dict(os.environ, env), \
                mock.patch.object(clear.subprocess, "run") as delete, contextlib.redirect_stdout(io.StringIO()):
            status = clear.main()
        delete.assert_not_called()
        return status

    def test_queued_and_running_split_legs_can_outlast_the_original_start_deadline(self):
        done = split_job(1, "completed", "2026-11-28T07:40:00Z")
        saved = warm_job("completed", "success", [("Post Setup", "completed", "success")],
                         started_at="2026-11-28T07:50:00Z")
        self.assertFalse(self.run_main([
            (181, [split_job(1, "queued")]),
            (201, [split_job(1, "in_progress"), warm_job("queued")]),
            (220, [done, warm_job("queued")]),
            (230, [done, saved]),
        ]))

    def test_a_saving_leg_that_never_starts_expires_after_the_last_split_completion(self):
        done = split_job(1, "completed", "2026-11-28T07:40:00Z")
        self.assertEqual(self.run_main([
            (220, [done, warm_job("queued")]),
            (401, [done, warm_job("queued")]),
        ]), 1)

    def test_a_late_start_after_split_completion_is_rejected_even_if_already_saving(self):
        done = split_job(1, "completed", "2026-11-28T07:40:00Z")
        late = warm_job("in_progress", steps=[("Post Setup", "in_progress", None)],
                        started_at="2026-11-28T10:40:01Z")
        self.assertEqual(self.run_main([(401, [done, late])]), 1)


class AfterDeletion(unittest.TestCase):
    SAVING = [("Gate", "completed", "success"), ("Post Setup", "in_progress", None)]

    def run_main(self, after):
        """Runs main() with the warm leg's save starting at the first poll and `after` at every later poll."""
        polls = [warm_job("in_progress", steps=self.SAVING), after]
        deleted = []

        def gh(url):
            if "/jobs?" in url:
                return {"jobs": ME + [polls.pop(0) if len(polls) > 1 else polls[0]]}
            if "/caches?" in url:
                old = {"id": 7, "key": "v2-rust-ab-gate-crates-Linux-x64-1", "created_at": "2026-11-27T03:40:00Z", "size_in_bytes": 4.6e9}
                return {"actions_caches": [old]}
            return {"run_started_at": "2026-11-28T03:37:10Z"}

        def run(args, **kwargs):
            deleted.append(args[-1])
            return subprocess.CompletedProcess(args, 0, "", "")

        env = {"GITHUB_REPOSITORY": "storytold/vectorcraft", "GITHUB_RUN_ID": "1", "GITHUB_RUN_ATTEMPT": "1"}
        with mock.patch.object(clear, "gh", gh), mock.patch.object(clear.subprocess, "run", run), mock.patch.object(clear.time, "sleep"), \
                mock.patch.object(clear, "datetime", Clock), mock.patch.dict(os.environ, env), contextlib.redirect_stdout(io.StringIO()):
            status = clear.main()
        self.assertEqual(deleted, ["repos/storytold/vectorcraft/actions/caches/7"])
        return status

    def test_a_save_that_succeeds_after_the_deletion_exits_0(self):
        saved = warm_job("completed", "success", [("Gate", "completed", "success"), ("Post Setup", "completed", "success")])
        later_post_failure = warm_job("completed", "failure", [("Gate", "completed", "success"), ("Post Setup", "completed", "success"),
                                                                ("Post Harden runner", "completed", "failure")])
        self.assertFalse(self.run_main(saved))
        self.assertFalse(self.run_main(later_post_failure))

    def test_a_save_canceled_after_the_deletion_exits_1(self):
        canceled = warm_job("completed", "cancelled", [("Gate", "completed", "success"), ("Post Setup", "completed", "cancelled")])
        self.assertEqual(self.run_main(canceled), 1)

    def test_a_saving_leg_skipped_after_a_failed_split_warm_leg_fails_this_job(self):
        skipped = warm_job("completed", conclusion="skipped")
        failed = {"name": "gate / cache warm 2/5 (ubuntu-24.04)", "status": "completed", "conclusion": "failure"}
        env = {"GITHUB_REPOSITORY": "storytold/vectorcraft", "GITHUB_RUN_ID": "1", "GITHUB_RUN_ATTEMPT": "1"}
        with mock.patch.object(clear, "gh", lambda url: {"jobs": ME + [failed, skipped]}), mock.patch.object(clear.time, "sleep"), \
                mock.patch.object(clear, "datetime", Clock), mock.patch.dict(os.environ, env), contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(clear.main(), 1)

    def test_a_leg_that_starts_late_and_saves_deletes_nothing(self):
        # Clock.now() is 04:00, so the leg starts 180 minutes 5 seconds after the script.
        late = warm_job("in_progress", steps=self.SAVING, started_at="2026-11-28T07:00:05Z")
        deleted = []

        def run(args, **kwargs):
            deleted.append(args[-1])
            return subprocess.CompletedProcess(args, 0, "", "")

        env = {"GITHUB_REPOSITORY": "storytold/vectorcraft", "GITHUB_RUN_ID": "1", "GITHUB_RUN_ATTEMPT": "1"}
        with mock.patch.object(clear, "gh", lambda url: {"jobs": ME + [late]}), mock.patch.object(clear.subprocess, "run", run), \
                mock.patch.object(clear.time, "sleep"), mock.patch.object(clear, "datetime", Clock), mock.patch.dict(os.environ, env), \
                contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(clear.main(), 1)
        self.assertEqual(deleted, [])

    def test_a_save_that_fails_after_the_deletion_exits_1(self):
        failed = warm_job("completed", "failure", [("Gate", "completed", "success"), ("Post Setup", "completed", "failure")])
        self.assertEqual(self.run_main(failed), 1)


if __name__ == "__main__":
    unittest.main(verbosity=2)
