#!/usr/bin/env python3
"""Start the packaged desktop app with saved settings, open a document and check that it keeps running.

    python3 packaging/start-check.py <program>
    python3 packaging/start-check.py <program> --save-settings packaging/start-check-config.toml

The app starts in a settings folder of its own that holds start-check-config.toml, the settings a
release saved. A document opens over the control channel, the app has to answer for 10 more seconds, and
then it has to quit without an error. The environment has no VECTORCRAFT_* variable but the settings
folder and the channel's token, and no signing secret. On Linux the window opens on an Xvfb display. A
machine without Xvfb or the window's libraries skips the check; on GitHub Actions that is an error.

--save-settings starts with an empty folder instead and copies the settings the app saved to that file.
package.sh and package.ps1 run the check. A nightly build has no control channel, so it can't run there.
"""

import argparse
import contextlib
import ctypes
import json
import os
from pathlib import Path
import secrets
import select
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

SETTINGS = Path(__file__).resolve().with_name("start-check-config.toml")
# See X11_LIBS in apps/vectorcraft/src/xwayland.rs. The loader also checks their dependencies.
WINDOW_LIBRARIES = ("libX11-xcb.so.1", "libXcursor.so.1", "libXi.so.6", "libxkbcommon-x11.so.0")
DOCUMENT = "start-check.svg"
DRAWING = ('<svg xmlns="http://www.w3.org/2000/svg" width="200" height="140">'
           '<rect x="20" y="20" width="160" height="100" rx="12" fill="#2463eb"/>'
           '<circle cx="100" cy="70" r="30" fill="#ffcc33"/></svg>')
DISPLAY_SECONDS = 60
# Software rendering on a busy machine makes the first frame slow.
START_SECONDS = 180
OPEN_SECONDS = 90
KEEP_OPEN_SECONDS = 10
INSPECT_RETRY_SECONDS = 30
QUIT_SECONDS = 60
# How long an app that closed the channel takes to end.
END_SECONDS = 10
# A reply takes at most 60 seconds: the app then answers with an error.
REPLY_SECONDS = 90
NOT_RUN = "timeout: not run"
# What a program needs from its surroundings. Everything else stays out of the app's environment.
KEPT = {"APPIMAGE_EXTRACT_AND_RUN", "PATH", "HOME", "USER", "LOGNAME", "LANG", "TMPDIR", "TMP", "TEMP", "LD_LIBRARY_PATH", "XDG_DATA_DIRS",
        "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "COMSPEC", "PATHEXT", "USERPROFILE", "USERNAME", "USERDOMAIN",
        "COMPUTERNAME", "HOMEDRIVE", "HOMEPATH", "APPDATA", "LOCALAPPDATA", "PROGRAMDATA", "PROGRAMFILES",
        "PROGRAMFILES(X86)", "COMMONPROGRAMFILES", "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE"}


class Failed(Exception):
    """The app did not start, keep running or quit as it has to."""


class Skipped(Exception):
    """This machine can't show the app's window."""


class Channel:
    """One authenticated connection to the app's control channel."""

    def __init__(self, port, token):
        self.socket = socket.create_connection(("127.0.0.1", port), timeout=5)
        self.socket.settimeout(REPLY_SECONDS)
        self.stream = self.socket.makefile("rwb")
        self.sent = 0
        try:
            self.request("auth", token=token)
        except BaseException:
            self.close()
            raise

    def close(self):
        with contextlib.suppress(OSError):
            self.stream.close()
        self.socket.close()

    def request(self, method, *, retry_seconds=None, **params):
        """The app's result. A request that no frame took is dropped unrun after a moment, so it is sent again."""
        deadline = time.monotonic() + (START_SECONDS if retry_seconds is None else retry_seconds)
        while True:
            reply = self.exchange(method, params)
            if reply.get("ok") is True:
                return reply.get("result")
            error = str(reply.get("error", reply))
            if not error.startswith(NOT_RUN) or time.monotonic() >= deadline:
                raise Failed(f"{method} failed: {error}")
            time.sleep(1)

    def exchange(self, method, params):
        self.sent += 1
        self.stream.write((json.dumps({"id": self.sent, "method": method, "params": params}) + "\n").encode())
        self.stream.flush()
        line = self.stream.readline()
        if not line:
            raise ConnectionError(f"the control channel closed during {method}")
        reply = json.loads(line)
        if not isinstance(reply, dict) or reply.get("id") != self.sent:
            raise Failed(f"{method} got the reply to another request: {reply}")
        return reply


def ending(code):
    """An exit code as the system names it: a signal, or a Windows status such as 0xC00000FD."""
    if code < 0:
        with contextlib.suppress(ValueError):
            return signal.Signals(-code).name
    return f"exit code 0x{code:08X}" if code > 0xFFFF else f"exit code {code}"


def still_running(app, when):
    if app.poll() is not None:
        raise Failed(f"the app ended {when} ({ending(app.returncode)})")


def ask(app, channel, method, when, **params):
    """A request to an app that has to keep running."""
    still_running(app, when)
    try:
        return channel.request(method, **params)
    except Failed as error:
        raise Failed(f"{error} ({when})") from error
    except (OSError, ValueError) as error:
        # An app that ends closes the channel first.
        with contextlib.suppress(subprocess.TimeoutExpired):
            app.wait(timeout=END_SECONDS)
        still_running(app, when)
        raise Failed(f"the app stopped answering {when}: {error}") from error


def connect(app, port, token):
    """The channel of a window that has started. Until then the app may start again on another adapter: on
    Unix in the same process, which only closes the channel. On Windows that is another process, and the
    check reports the end of this one."""
    deadline = time.monotonic() + START_SECONDS
    while True:
        still_running(app, "during start")
        channel = None
        try:
            channel = Channel(port, token)
            return channel, channel.request("ui.inspect")
        except (OSError, ValueError) as error:
            if channel:
                channel.close()
            if time.monotonic() >= deadline:
                raise Failed(f"the app did not answer {START_SECONDS} seconds after its start: {error}") from error
            time.sleep(1)


def titles(state):
    return [document.get("title") for document in state.get("documents", [])]


def exercise(app, port, token, document, saved):
    channel, state = connect(app, port, token)
    try:
        # The saved settings name the document of the run that wrote them. A first start has no recent file.
        if saved and not state.get("ui", {}).get("recent_files"):
            raise Failed("the app did not read its saved settings: it lists no recent file")
        ask(app, channel, "app.open", "while a document opened", path=str(document))
        deadline = time.monotonic() + OPEN_SECONDS
        while True:
            state = ask(app, channel, "ui.inspect", "while a document opened")
            if not state.get("opening") and document.name in titles(state):
                break
            if time.monotonic() >= deadline:
                raise Failed(f"{document.name} did not open; open documents: {titles(state)}")
            time.sleep(1)
        for second in range(1, KEEP_OPEN_SECONDS + 1):
            time.sleep(1)
            when = f"{second} s after a document opened"
            if document.name not in titles(ask(app, channel, "ui.inspect", when, retry_seconds=INSPECT_RETRY_SECONDS)):
                raise Failed(f"the document was gone {when}")
        # The reply can be lost when the app ends at once.
        with contextlib.suppress(OSError):
            channel.request("app.quit")
    finally:
        channel.close()
    try:
        code = app.wait(timeout=QUIT_SECONDS)
    except subprocess.TimeoutExpired:
        raise Failed(f"the app did not quit within {QUIT_SECONDS} seconds") from None
    if code != 0:
        raise Failed(f"the app quit with an error ({ending(code)})")


def filtered_environment():
    return {name: value for name, value in os.environ.items() if name.upper() in KEPT or name.startswith("LC_")}


def app_environment(folder, token):
    env = filtered_environment()
    env.update(VECTORCRAFT_CONFIG_DIR=str(folder / "settings"), VECTORCRAFT_CONTROL_TOKEN=token)
    return env


@contextlib.contextmanager
def display(folder, env):
    """On Linux, a display for the app and the variables that lead to it. Elsewhere the session's own."""
    if not sys.platform.startswith("linux"):
        yield
        return
    lacking = [] if shutil.which("Xvfb") else ["Xvfb"]
    for library in WINDOW_LIBRARIES:
        try:
            ctypes.CDLL(library)
        except OSError:
            lacking.append(library)
    if lacking:
        raise Skipped(f"{' and '.join(lacking)} not found")
    runtime = folder / "runtime"
    runtime.mkdir(mode=0o700)
    read, write = os.pipe()
    with (folder / "xvfb.log").open("wb") as log:
        server = subprocess.Popen(["Xvfb", "-displayfd", str(write), "-screen", "0", "1440x900x24", "-nolisten", "tcp"],
                                  stdout=log, stderr=log, pass_fds=[write], env=filtered_environment())
    os.close(write)
    try:
        with os.fdopen(read) as numbers:
            ready, _, _ = select.select([numbers], [], [], DISPLAY_SECONDS)
            number = numbers.readline().strip() if ready else ""
        if not number:
            raise Failed("Xvfb did not start:\n" + tail(folder / "xvfb.log"))
        # An AppImage that is extracted to run leaves its files in TMPDIR.
        env.update(DISPLAY=f":{number}", XDG_RUNTIME_DIR=str(runtime), TMPDIR=str(folder), LIBGL_ALWAYS_SOFTWARE="1")
        yield
    finally:
        stop(server)


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def tail(path):
    """The last lines of a log, from its last 16 KiB."""
    try:
        with path.open("rb") as log:
            log.seek(max(0, path.stat().st_size - 16384))
            return "\n".join(log.read().decode(errors="replace").splitlines()[-40:])
    except OSError as error:
        return f"({error})"


def free_port():
    with socket.create_server(("127.0.0.1", 0)) as server:
        return server.getsockname()[1]


def check(program, save_settings=None):
    """Start `program`, an absolute path, in a folder that is removed afterward, and raise Failed or Skipped."""
    # The user's temporary folder is private on every system: the token and the settings are in it.
    folder = Path(tempfile.mkdtemp(prefix="vectorcraft-start-")).resolve()
    try:
        settings = folder / "settings"
        settings.mkdir()
        if save_settings is None:
            # The app answers only with paths inside its folders, so the recent file is one in this folder.
            name = json.dumps(folder.as_posix(), ensure_ascii=False)[1:-1]
            text = SETTINGS.read_text(encoding="utf-8").replace("/start-check/", f"{name}/")
            (settings / "config.toml").write_bytes(text.encode())
        document = folder / DOCUMENT
        document.write_text(DRAWING, encoding="utf-8")
        port, token = free_port(), secrets.token_hex(32)
        env = app_environment(folder, token)
        with display(folder, env):
            with (folder / "output.log").open("wb") as log:
                command = [str(program), "--control", str(port), "--automation-read-root", str(folder), "--automation-write-root", str(folder)]
                app = subprocess.Popen(command, stdout=log, stderr=log, env=env, cwd=folder)
            try:
                exercise(app, port, token, document, saved=save_settings is None)
            except Failed as error:
                raise Failed(f"{error}\nThe end of what the app wrote:\n{tail(folder / 'output.log')}") from error
            finally:
                stop(app)
        if save_settings is not None:
            # The recent file is named without this machine's temporary folder, which can hold the user's name.
            text = (settings / "config.toml").read_text(encoding="utf-8")
            for name in (json.dumps(str(folder), ensure_ascii=False)[1:-1], str(folder)):
                # A Windows path goes on with `\`, which a TOML string can hold as `\\`.
                for separator in ("\\\\", "\\", ""):
                    text = text.replace(name + separator, "/start-check" + ("/" if separator else ""))
            save_settings.write_bytes(text.encode())
    finally:
        shutil.rmtree(folder, ignore_errors=True)


def main():
    parser = argparse.ArgumentParser(description="Start the packaged app with saved settings and open a document.")
    parser.add_argument("program", type=Path)
    parser.add_argument("--save-settings", type=Path, metavar="FILE", help="write the settings of a first start to FILE")
    args = parser.parse_args()
    try:
        check(args.program.resolve(strict=True), args.save_settings)
    except Skipped as reason:
        if args.save_settings is not None:
            sys.exit(f"error: no settings saved: {reason}")
        if os.environ.get("GITHUB_ACTIONS"):
            sys.exit(f"error: {args.program}: the start check can't run: {reason}")
        print(f"warning: skipped the start check of {args.program}: {reason}")
        return
    except (Failed, OSError) as error:
        sys.exit(f"error: {args.program}: {error}")
    print(f"ok {args.program}: started, opened a document, ran for {KEEP_OPEN_SECONDS} s and quit")


if __name__ == "__main__":
    main()
