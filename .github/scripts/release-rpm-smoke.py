"""Check a real installed release RPM and exercise the GUI control channel."""

import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import time
import tempfile


def run_smoke(results):
    requirements = (results / "rpm-requires.txt").read_text()
    for capability in (
        "libc.so.6()(64bit)",
        "libm.so.6(GLIBC_2.35)(64bit)",
        "libgcc_s.so.1()(64bit)",
        "libxkbcommon.so.0()(64bit)",
        "(libvulkan.so.1()(64bit) or libEGL.so.1()(64bit))",
    ):
        if capability not in requirements.splitlines():
            raise RuntimeError(f"Missing RPM requirement: {capability}")

    version = subprocess.check_output(["vectorcraft-cli", "--version"], text=True)
    (results / "cli-version.txt").write_text(version)
    # Original fixture authored for this package smoke test; no external artwork.
    fixture = results / "original-smoke.svg"
    fixture.write_text('<svg xmlns="http://www.w3.org/2000/svg" width="200" height="140">'
                       '<rect x="20" y="20" width="160" height="100" rx="12" fill="#2463eb"/>'
                       '<circle cx="100" cy="70" r="30" fill="#ffcc33"/></svg>')
    token = secrets.token_hex(32)
    # The app starts as it does for a new user: the settings folder is empty and the app writes to it.
    with tempfile.TemporaryDirectory(prefix="vectorcraft-runtime-") as runtime, \
            tempfile.TemporaryDirectory(prefix="vectorcraft-settings-", ignore_cleanup_errors=True) as settings, \
            (results / "gui.log").open("w") as log:
        env = dict(os.environ, VECTORCRAFT_CONFIG_DIR=settings, XDG_RUNTIME_DIR=runtime,
                   VECTORCRAFT_CONTROL_TOKEN=token)
        env.pop("VECTORCRAFT_NO_PREFS", None)
        app = subprocess.Popen([
            "vectorcraft", "--control", "32180", "--automation-read-root", str(results),
            "--automation-write-root", str(results), str(fixture),
        ], stdout=log, stderr=subprocess.STDOUT, env=env)
        try:
            deadline = time.monotonic() + 90
            while True:
                if app.poll() is not None:
                    raise RuntimeError(f"GUI exited during startup: {app.returncode}")
                try:
                    channel = socket.create_connection(("127.0.0.1", 32180), timeout=5)
                    break
                except OSError:
                    if time.monotonic() >= deadline:
                        raise RuntimeError("GUI control channel did not become ready") from None
                    time.sleep(1)
            channel.settimeout(30)
            with channel, channel.makefile("rwb") as stream:
                def request(request_id, method, params):
                    stream.write((json.dumps(dict(id=request_id, method=method, params=params)) + "\n").encode())
                    stream.flush()
                    response = json.loads(stream.readline())
                    (results / f"{method}.json").write_text(json.dumps(response, indent=2))
                    if response.get("id") != request_id or response.get("ok") is not True:
                        raise RuntimeError(f"GUI request failed: {method}")
                    return response.get("result") or {}

                request(0, "auth", {"token": token})
                # The fixture opens off the UI thread: inspect until it is listed as an open document.
                deadline = time.monotonic() + 90
                request_id = 1
                while True:
                    state = request(request_id, "ui.inspect", {})
                    titles = [d.get("title", "") for d in state.get("documents", [])]
                    if not state.get("opening") and fixture.name in titles:
                        break
                    if time.monotonic() >= deadline:
                        raise RuntimeError(f"GUI did not open the fixture; open documents: {titles}")
                    request_id += 1
                    time.sleep(1)
        finally:
            app.terminate()
            try:
                app.wait(timeout=10)
            except subprocess.TimeoutExpired:
                app.kill()
                app.wait()


if __name__ == "__main__":
    run_smoke(Path("/results"))
