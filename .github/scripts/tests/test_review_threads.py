"""The answers that let a pull request's tests start, and those that stop them."""
import contextlib
import importlib.util
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("review_threads", Path(__file__).parents[1] / "review_threads.py")
review_threads = importlib.util.module_from_spec(spec)
spec.loader.exec_module(review_threads)


def thread(link, resolved=False, outdated=False):
    comments = [{"url": link}] if link else []
    return {"isResolved": resolved, "isOutdated": outdated, "comments": {"nodes": comments}}


def page(*threads, after=None):
    info = {"hasNextPage": after is not None, "endCursor": after}
    return {"data": {"repository": {"pullRequest": {"reviewThreads": {"pageInfo": info, "nodes": list(threads)}}}}}


class ReviewThreadsTests(unittest.TestCase):
    def check(self, pages):
        """The exit code, the printed lines and the job output for `pages`, by the cursor they follow."""
        def read_page(repository, number, cursor):
            self.assertEqual((repository, number), ("owner/app", "7"))
            answer = pages[cursor]
            if isinstance(answer, Exception):
                raise answer
            return answer

        with tempfile.TemporaryDirectory() as folder:
            output = Path(folder) / "output"
            output.touch()
            environment = {"REPOSITORY": "owner/app", "PULL_REQUEST": "7", "LABEL": "run-ci", "GITHUB_OUTPUT": str(output)}
            printed = io.StringIO()
            with contextlib.redirect_stdout(printed):
                code = review_threads.main(environment, read_page)
            return code, printed.getvalue().splitlines(), output.read_text()

    def test_the_tests_start_when_no_thread_is_open(self):
        for threads in ([], [thread("a", resolved=True), thread("b", resolved=True, outdated=True)]):
            code, _, output = self.check({None: page(*threads)})
            self.assertEqual((code, output), (0, "run=true\n"))

    def test_an_open_thread_stops_them_and_is_linked(self):
        code, lines, output = self.check({None: page(thread("a", resolved=True), thread("b"))})
        self.assertEqual((code, output, lines[1:]), (1, "", ["b"]))
        self.assertEqual(lines[0], "::error::" + review_threads.blocked_message(["b"], "run-ci"))

    def test_an_outdated_thread_counts_until_it_is_resolved(self):
        code, lines, output = self.check({None: page(thread("a", outdated=True))})
        self.assertEqual((code, output, lines[1:]), (1, "", ["a"]))

    def test_every_page_is_read(self):
        pages = {None: page(thread("a", resolved=True), after="1"), "1": page(thread("b"), after="2"), "2": page(thread("c"))}
        code, lines, _ = self.check(pages)
        self.assertEqual((code, lines[1:]), (1, ["b", "c"]))

    def test_a_thread_without_a_comment_still_counts(self):
        code, lines, output = self.check({None: page(thread(None))})
        self.assertEqual((code, output, len(lines)), (1, "", 2))

    def test_a_failed_read_is_never_no_threads(self):
        ended = page()
        no_cursor = page(after="")
        unknown = page({"isResolved": None, "comments": {"nodes": []}})
        no_list = page()
        no_list["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"] = {}
        for name, pages in {
            "an error": {None: review_threads.ReadError("HTTP 502\nbad gateway")},
            "an error on the second page": {None: page(after="1"), "1": review_threads.ReadError("HTTP 502")},
            "no pull request": {None: {"data": {"repository": {"pullRequest": None}}}},
            "no page information": {None: {"data": {"repository": {"pullRequest": {"reviewThreads": {"nodes": []}}}}}},
            "no cursor for the next page": {None: no_cursor},
            "the same page again": {None: page(after="1"), "1": page(after="1")},
            "a thread with no state": {None: unknown},
            "threads that are no list": {None: no_list},
            "a cursor that is no text": {None: page(after=1)},
        }.items():
            with self.subTest(name):
                code, lines, output = self.check(pages)
                self.assertEqual((code, output, len(lines)), (1, "", 1))
                self.assertTrue(lines[0].startswith("::error::"), lines)
        self.assertEqual(self.check({None: ended})[0], 0)

    def test_the_cli_answer_is_read_and_its_failures_are_errors(self):
        def run(**result):
            return patch.object(review_threads.subprocess, "run", **result)

        def ended(code, stdout="", stderr=""):
            return subprocess.CompletedProcess([], code, stdout, stderr)

        with run(return_value=ended(0, json.dumps(page()))) as gh:
            self.assertEqual(review_threads.github_page("owner/app", "7", None), page())
            self.assertFalse([word for word in gh.call_args.args[0] if word.startswith("cursor=")])
            review_threads.github_page("owner/app", "7", "abc")
            self.assertIn("cursor=abc", gh.call_args.args[0])
        for result in (
            {"return_value": ended(1, json.dumps(page()), "Bad credentials")},
            {"return_value": ended(0, "<html>")},
            {"side_effect": subprocess.TimeoutExpired("gh", 60)},
            {"side_effect": FileNotFoundError("gh")},
        ):
            with self.subTest(result), run(**result), self.assertRaises(review_threads.ReadError):
                review_threads.github_page("owner/app", "7", None)
        with run(return_value=ended(4)), self.assertRaisesRegex(review_threads.ReadError, "exit code 4"):
            review_threads.github_page("owner/app", "7", None)


if __name__ == "__main__":
    unittest.main()
