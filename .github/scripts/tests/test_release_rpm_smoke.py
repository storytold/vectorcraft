"""Exercise failures that an installed-package happy-path check cannot reproduce."""
import importlib.util
import json
from pathlib import Path
import subprocess
import tempfile
import time
import unittest
from unittest.mock import MagicMock, patch

spec = importlib.util.spec_from_file_location("rpm_smoke", Path(__file__).parents[1] / "release-rpm-smoke.py")
smoke = importlib.util.module_from_spec(spec)
spec.loader.exec_module(smoke)


class SmokeLifecycleTests(unittest.TestCase):
    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)
        self.results = Path(self.folder.name)
        (self.results / "rpm-requires.txt").write_text("\n".join([
            "libc.so.6()(64bit)", "libm.so.6(GLIBC_2.35)(64bit)",
            "libgcc_s.so.1()(64bit)", "libxkbcommon.so.0()(64bit)",
            "(libvulkan.so.1()(64bit) or libEGL.so.1()(64bit))",
        ]))
        self.app = MagicMock()
        self.app.poll.return_value = None
        self.channel = MagicMock()
        self.stream = self.channel.makefile.return_value.__enter__.return_value
        self.stream.readline.side_effect = [
            b'{"id":0,"ok":true}\n', self.inspection(1, ["original-smoke.svg"]),
        ]
        self.runtime = self.settings = None

        def launch(*args, **kwargs):
            self.runtime = Path(kwargs["env"]["XDG_RUNTIME_DIR"])
            self.assertTrue(self.runtime.is_dir())
            self.settings = Path(kwargs["env"]["VECTORCRAFT_CONFIG_DIR"])
            self.assertEqual(list(self.settings.iterdir()), [])
            (self.settings / "config.toml").write_text("")
            return self.app

        self.launch = self.start_patch(smoke.subprocess, "Popen", side_effect=launch)
        self.start_patch(smoke.subprocess, "check_output", return_value="vectorcraft-cli 0.25.0\n")
        self.connect = self.start_patch(smoke.socket, "create_connection", return_value=self.channel)
        self.clock = self.start_patch(smoke, "time", **{"monotonic.side_effect": time.monotonic})

    @staticmethod
    def inspection(request_id, titles, opening=()):
        result = {"documents": [{"title": title, "dirty": False} for title in titles], "opening": list(opening)}
        return (json.dumps({"id": request_id, "ok": True, "result": result}) + "\n").encode()

    def start_patch(self, owner, name, **kwargs):
        patcher = patch.object(owner, name, **kwargs)
        result = patcher.start()
        self.addCleanup(patcher.stop)
        return result

    def assert_cleaned_up(self):
        self.app.terminate.assert_called_once()
        self.assertFalse(self.runtime.exists())
        self.assertFalse(self.settings.exists())

    def test_the_app_starts_with_an_empty_settings_folder_of_its_own(self):
        with patch.dict(smoke.os.environ, {"VECTORCRAFT_NO_PREFS": "1", "VECTORCRAFT_CONFIG_DIR": "/home/user/settings"}):
            smoke.run_smoke(self.results)
        self.assertNotIn("VECTORCRAFT_NO_PREFS", self.launch.call_args.kwargs["env"])
        self.assertNotIn(self.settings, (self.runtime, Path("/home/user/settings")))
        self.assert_cleaned_up()

    def test_success_records_inspection_and_removes_private_runtime(self):
        smoke.run_smoke(self.results)
        report = json.loads((self.results / "ui.inspect.json").read_text())
        self.assertEqual(report["result"]["documents"][0]["title"], "original-smoke.svg")
        requests = [json.loads(call.args[0]) for call in self.stream.write.call_args_list]
        self.assertEqual(requests[0]["method"], "auth")
        self.assertEqual(requests[0]["params"]["token"], self.launch.call_args.kwargs["env"]["VECTORCRAFT_CONTROL_TOKEN"])
        self.assert_cleaned_up()

    def test_missing_runtime_dependency_prevents_launch(self):
        (self.results / "rpm-requires.txt").write_text("")
        with self.assertRaisesRegex(RuntimeError, "Missing RPM requirement"):
            smoke.run_smoke(self.results)
        self.launch.assert_not_called()

    def test_child_exit_during_startup_is_a_failure(self):
        self.app.poll.return_value = 1
        self.app.returncode = 1
        with self.assertRaisesRegex(RuntimeError, "exited during startup"):
            smoke.run_smoke(self.results)
        self.assert_cleaned_up()

    def test_connection_is_retried_until_ready(self):
        self.connect.side_effect = [OSError("not ready"), self.channel]
        smoke.run_smoke(self.results)
        self.assertEqual(self.connect.call_count, 2)
        self.assert_cleaned_up()

    def test_startup_timeout_stops_child(self):
        self.connect.side_effect = OSError("not ready")
        self.clock.monotonic.side_effect = [0, 91]
        with self.assertRaisesRegex(RuntimeError, "did not become ready"):
            smoke.run_smoke(self.results)
        self.assert_cleaned_up()

    def test_auth_refusal_prevents_inspection(self):
        self.stream.readline.side_effect = [b'{"id":0,"ok":false}\n']
        with self.assertRaisesRegex(RuntimeError, "request failed: auth"):
            smoke.run_smoke(self.results)
        self.assertFalse((self.results / "ui.inspect.json").exists())
        self.assert_cleaned_up()

    def test_response_for_another_request_is_rejected(self):
        self.stream.readline.side_effect = [b'{"id":0,"ok":true}\n', b'{"id":99,"ok":true}\n']
        with self.assertRaisesRegex(RuntimeError, "request failed: ui.inspect"):
            smoke.run_smoke(self.results)
        self.assert_cleaned_up()

    def test_inspection_is_repeated_while_the_fixture_is_opening(self):
        self.stream.readline.side_effect = [
            b'{"id":0,"ok":true}\n',
            self.inspection(1, [], opening=["/results/original-smoke.svg"]),
            self.inspection(2, ["original-smoke.svg"]),
        ]
        smoke.run_smoke(self.results)
        requests = [json.loads(call.args[0]) for call in self.stream.write.call_args_list]
        self.assertEqual([r["method"] for r in requests], ["auth", "ui.inspect", "ui.inspect"])
        self.assertEqual([r["id"] for r in requests], [0, 1, 2])
        self.assert_cleaned_up()

    def test_fixture_that_never_opens_is_a_failure(self):
        self.stream.readline.side_effect = [b'{"id":0,"ok":true}\n', self.inspection(1, ["Untitled-1"])]
        self.clock.monotonic.side_effect = [0, 0, 91]
        with self.assertRaisesRegex(RuntimeError, "did not open the fixture"):
            smoke.run_smoke(self.results)
        self.assert_cleaned_up()

    def test_malformed_response_still_stops_child(self):
        self.stream.readline.side_effect = [b'not json\n']
        with self.assertRaises(json.JSONDecodeError):
            smoke.run_smoke(self.results)
        self.assert_cleaned_up()

    def test_unresponsive_child_is_killed_after_termination_timeout(self):
        self.app.wait.side_effect = [subprocess.TimeoutExpired("vectorcraft", 10), 0]
        smoke.run_smoke(self.results)
        self.app.kill.assert_called_once()
        self.assert_cleaned_up()


if __name__ == "__main__":
    unittest.main()
