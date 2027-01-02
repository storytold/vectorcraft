"""The tests of the scripts replace a script's own `time`, never a function of the module that Python uses too."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[3]
# The module behind a script's name `time` with the name of a function, or that function by its full name.
WHOLE_PROCESS = re.compile(r"\w\.time,\s*[\"']\w+[\"']|\(\s*[\"']time\.\w+[\"']")


class ReplacedClockTests(unittest.TestCase):
    def test_a_test_replaces_the_time_of_its_script_alone(self):
        tests = {*(ROOT / ".github/scripts/tests").glob("*.py"), *(ROOT / "packaging").rglob("*-tests.py")}
        tests.remove(Path(__file__).resolve())
        found = []
        for path in sorted(tests):
            text = path.read_text(encoding="utf-8")
            found += [f"{path.relative_to(ROOT)}:{text.count(chr(10), 0, hit.start()) + 1}" for hit in WHOLE_PROCESS.finditer(text)]
        # subprocess sleeps while it waits for a program with a time limit, and it would use the replacement too.
        self.assertEqual(found, [], 'give the script a time of its own: patch.object(script, "time", ...)')

    def test_every_way_to_name_the_function_is_found(self):
        for call in ('patch.object(script.time, "sleep")', "patch.object(\n    script.time,\n    'sleep')",
                     '(script.time, "sleep", None)', 'mock.patch("time.monotonic")', 'patch(\n    "time.sleep")'):
            self.assertRegex(call, WHOLE_PROCESS)
        for call in ('patch.object(script, "time", clock)', 'patch.dict(sys.modules, time=clock)'):
            self.assertNotRegex(call, WHOLE_PROCESS)
