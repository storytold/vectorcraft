"""The tests of the scripts replace a script's own `time`, never a function of the module that Python uses too."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[3]
# The module behind a script's name `time`, followed by the name of a function to replace.
WHOLE_PROCESS = re.compile(r"\w\.time, *[\"']\w+[\"']")


class ReplacedClockTests(unittest.TestCase):
    def test_a_test_replaces_the_time_of_its_script_alone(self):
        tests = [*(ROOT / ".github/scripts/tests").glob("*.py"), *(ROOT / "packaging").rglob("*-tests.py")]
        self.assertIn(Path(__file__).resolve(), tests)
        found = [f"{path.relative_to(ROOT)}:{number}"
                 for path in tests
                 for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1)
                 if WHOLE_PROCESS.search(line)]
        # subprocess sleeps while it waits for a program with a time limit, and it would use the replacement too.
        self.assertEqual(found, [], 'give the script a time of its own: patch.object(script, "time", ...)')
