#!/usr/bin/env python3
"""Run start-check.py against a stand-in app that serves the control channel and ends at a chosen point."""

import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("start_check", Path(__file__).resolve().with_name("start-check.py"))
start_check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(start_check)
DISPLAY = start_check.display

# The stand-in reads its fault from the file beside it, because start-check.py passes no other variable on.
STAND_IN = r'''#!@PYTHON@
import json, os, pathlib, signal, socket, sys, tomllib
here = pathlib.Path(__file__).parent
fault = (here / "fault").read_text()
settings = pathlib.Path(os.environ["VECTORCRAFT_CONFIG_DIR"]) / "config.toml"
(here / "seen.json").write_text(json.dumps({"pid": os.getpid(), "env": dict(os.environ), "settings": settings.exists(),
                                               "args": sys.argv[1:], "folder": os.getcwd(),
                                               "recent": tomllib.loads(settings.read_text())["ui"]["recent_files"] if settings.exists() else []}))
print("stand-in: " + fault, flush=True)
if fault == "crash-at-start":
    sys.exit(7)
ui = tomllib.loads(settings.read_text()).get("ui", {}) if settings.exists() and fault != "ignore-settings" else {}
server = socket.create_server(("127.0.0.1", int(sys.argv[sys.argv.index("--control") + 1])))
if fault == "restart":
    # A start on another graphics adapter closes the first connection.
    server.accept()[0].close()
stream = server.accept()[0].makefile("rwb")
titles, looks, busy = [], 0, set()
for line in stream:
    request = json.loads(line)
    method, params, reply = request["method"], request["params"], {"id": request["id"], "ok": True}
    if method == "auth" and params["token"] != os.environ["VECTORCRAFT_CONTROL_TOKEN"]:
        reply = {"id": request["id"], "ok": False, "error": "authentication required"}
    elif fault == "busy" and method != "auth" and method not in busy:
        busy.add(method)
        reply = {"id": request["id"], "ok": False, "error": "timeout: not run - no frame picked the request up"}
    elif method == "app.open" and fault == "refuse-document":
        reply = {"id": request["id"], "ok": False, "error": "cannot read the file"}
    elif method == "app.open" and fault != "never-open":
        titles.append(pathlib.Path(params["path"]).name)
    elif method == "ui.inspect":
        looks += bool(titles)
        # The first look with a document finds it open; the fault follows on the third.
        if looks == 3 and fault == "crash-later":
            os.kill(os.getpid(), signal.SIGKILL)
        if looks == 3 and fault == "answer-nonsense":
            stream.write(b"nonsense\n")
        if looks == 3 and fault == "close-document":
            titles.clear()
        reply["result"] = {"ui": ui, "opening": [], "documents": [{"title": t} for t in titles]}
        if looks == 3 and fault == "busy-later":
            reply = {"id": request["id"], "ok": False, "error": "timeout: not run - no frame picked the request up"}
    elif method == "app.quit" and fault == "never-quit":
        stream.close()
        signal.pause()
    elif method == "app.quit":
        separator = "\\" if fault == "backslash" else "/"
        settings.write_text(settings.read_text() if settings.exists() else "recent = " + json.dumps(f"{settings.parent.parent}{separator}{titles[0]}") + "\n")
        sys.exit(9 if fault == "fail-to-quit" else 0)
    stream.write((json.dumps(reply) + "\n").encode())
    stream.flush()
'''


class StartCheck(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.program = self.folder / "app"
        self.program.write_text(STAND_IN.replace("@PYTHON@", sys.executable))
        self.program.chmod(0o755)
        # The stand-in opens no window.
        for owner, name, value in (
            (start_check, "display", lambda folder, env: contextlib.nullcontext()),
            (start_check, "time", SimpleNamespace(sleep=lambda seconds: None, monotonic=time.monotonic)),
        ):
            patcher = patch.object(owner, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)

    def check(self, fault="none", **options):
        (self.folder / "fault").write_text(fault)
        start_check.check(self.program, **options)

    def failure(self, fault):
        with self.assertRaises(start_check.Failed) as raised:
            self.check(fault)
        self.assertIn(f"stand-in: {fault}", str(raised.exception), "the message ends with the app's output")
        return str(raised.exception)

    def test_an_app_that_keeps_running_passes_with_the_saved_settings(self):
        with patch.dict(os.environ, {"VECTORCRAFT_NO_PREFS": "1", "VECTORCRAFT_CONTROL_PORT": "1", "APPLE_PASSWORD": "secret"}):
            self.check()
        seen = json.loads((self.folder / "seen.json").read_text())
        self.assertTrue(seen["settings"])
        ours = {name for name in seen["env"] if name.startswith("VECTORCRAFT_")}
        self.assertEqual(ours, {"VECTORCRAFT_CONFIG_DIR", "VECTORCRAFT_CONTROL_TOKEN"})
        self.assertNotIn("APPLE_PASSWORD", seen["env"])
        self.assertEqual(seen["args"][2:], ["--automation-read-root", seen["folder"], "--automation-write-root", seen["folder"]])
        self.assertEqual(seen["recent"], [f"{seen['folder']}/start-check.svg"], "the app may name its recent file")
        self.assertFalse(Path(seen["env"]["VECTORCRAFT_CONFIG_DIR"]).exists(), "the settings folder is removed")

    def test_a_connection_that_closes_during_start_is_tried_again(self):
        self.check("restart")

    def test_a_request_that_no_frame_took_is_sent_again(self):
        self.check("busy")

    def test_a_request_after_opening_has_a_shorter_retry_limit(self):
        with patch.object(start_check, "INSPECT_RETRY_SECONDS", 0):
            self.assertRegex(self.failure("busy-later"), r"ui\.inspect failed: timeout: not run.* \(2 s after a document opened\)")

    def test_an_app_that_ends_is_reported_with_the_moment_and_the_code(self):
        self.assertIn("the app ended during start (exit code 7)", self.failure("crash-at-start"))
        self.assertIn("the app ended 2 s after a document opened (SIGKILL)", self.failure("crash-later"))
        self.assertIn("the app quit with an error (exit code 9)", self.failure("fail-to-quit"))
        self.assertEqual(start_check.ending(0xC00000FD), "exit code 0xC00000FD")

    def test_an_app_that_runs_without_its_settings_or_document_is_reported(self):
        self.assertIn("did not read its saved settings", self.failure("ignore-settings"))
        self.assertIn("app.open failed: cannot read the file", self.failure("refuse-document"))
        self.assertIn("the document was gone 2 s after a document opened", self.failure("close-document"))
        with patch.object(start_check, "OPEN_SECONDS", 0):
            self.assertIn("did not open; open documents: []", self.failure("never-open"))

    def test_an_app_that_never_answers_is_reported(self):
        with patch.object(start_check, "START_SECONDS", 0), \
                patch.object(start_check, "Channel", side_effect=ConnectionRefusedError("refused")), \
                self.assertRaisesRegex(start_check.Failed, "did not answer 0 seconds after its start: refused"):
            self.check()

    def test_an_app_that_hangs_is_reported_and_stopped(self):
        with patch.object(start_check, "END_SECONDS", 0), patch.object(start_check, "QUIT_SECONDS", 0):
            for fault, message in (
                ("answer-nonsense", "the app stopped answering 2 s after a document opened"),
                ("never-quit", "the app did not quit within 0 seconds"),
            ):
                with self.subTest(fault=fault):
                    self.assertIn(message, self.failure(fault))
                    with self.assertRaises(ProcessLookupError):
                        os.kill(json.loads((self.folder / "seen.json").read_text())["pid"], 0)

    def test_a_linux_display_leads_the_app_to_xvfb_until_the_check_ends(self):
        xvfb = self.folder / "Xvfb"
        env = {"VECTORCRAFT_CONFIG_DIR": str(self.folder / "settings"), "VECTORCRAFT_CONTROL_TOKEN": "token"}
        with patch.object(start_check.sys, "platform", "linux"), patch.object(start_check.ctypes, "CDLL"), \
                patch.dict(os.environ, {**env, "PATH": f"{self.folder}{os.pathsep}{os.environ['PATH']}", "APPLE_PASSWORD": "secret"}):
            xvfb.write_text(
                '#!/bin/sh\n'
                'test -z "${APPLE_PASSWORD+x}${VECTORCRAFT_CONTROL_TOKEN+x}${VECTORCRAFT_CONFIG_DIR+x}" || '
                '{ echo "unexpected environment variable" >&2; exit 1; }\n'
                f'echo $$ > "{self.folder}/pid"\neval "echo 7 >&$2"\nexec sleep 600\n')
            xvfb.chmod(0o755)
            expected = dict(env, DISPLAY=":7", XDG_RUNTIME_DIR=str(self.folder / "runtime"), TMPDIR=str(self.folder), LIBGL_ALWAYS_SOFTWARE="1")
            with DISPLAY(self.folder, env):
                self.assertEqual(env, expected)
                pid = int((self.folder / "pid").read_text())
            with self.assertRaises(ProcessLookupError):
                os.kill(pid, 0)
            (self.folder / "runtime").rmdir()
            xvfb.write_text("#!/bin/sh\necho no screens >&2\n")
            with self.assertRaisesRegex(start_check.Failed, "Xvfb did not start:\nno screens"), DISPLAY(self.folder, env):
                self.fail("no display")

    def test_the_message_holds_the_end_of_a_long_log(self):
        log = self.folder / "log"
        log.write_text("first\n" + "x" * 100_000 + "\nlast\n")
        self.assertEqual(start_check.tail(log), "x" * (16384 - len("\nlast\n")) + "\nlast")

    def test_save_settings_starts_without_settings_and_writes_the_new_ones(self):
        saved = self.folder / "saved.toml"
        for fault in ("none", "backslash"):
            self.check(fault, save_settings=saved)
            self.assertFalse(json.loads((self.folder / "seen.json").read_text())["settings"])
            self.assertEqual(saved.read_text(), 'recent = "/start-check/start-check.svg"\n', "without the temporary folder")

    def test_a_linux_machine_that_cannot_show_the_window_skips_the_check_but_fails_on_github_actions(self):
        with patch.object(start_check, "display", DISPLAY), patch.object(start_check.sys, "platform", "linux"), \
                patch.object(start_check.shutil, "which", return_value=None), \
                patch.object(start_check.ctypes, "CDLL", side_effect=OSError("no such library")) as load, \
                patch.object(start_check.sys, "argv", ["start-check.py", str(self.program)]), \
                patch.dict(os.environ), \
                contextlib.redirect_stdout(io.StringIO()) as output:
            os.environ.pop("GITHUB_ACTIONS", None)
            start_check.main()
            self.assertRegex(output.getvalue(), "^warning: skipped the start check of .*Xvfb and libX11-xcb")
            os.environ["GITHUB_ACTIONS"] = "true"
            with self.assertRaisesRegex(SystemExit, "^error: .*the start check can't run: Xvfb and libX11-xcb"):
                start_check.main()
            start_check.shutil.which.return_value = "/usr/bin/Xvfb"
            load.side_effect = [OSError("no such library") if name == "libXi.so.6" else None for name in start_check.WINDOW_LIBRARIES]
            with self.assertRaisesRegex(SystemExit, r"the start check can't run: libXi\.so\.6 not found$"):
                start_check.main()
            start_check.shutil.which.return_value = load.side_effect = None
            start_check.sys.argv += ["--save-settings", str(self.folder / "saved.toml")]
            with self.assertRaisesRegex(SystemExit, "no settings saved: Xvfb"):
                start_check.main()
        self.assertFalse((self.folder / "seen.json").exists(), "the app did not start")


if __name__ == "__main__":
    unittest.main()
