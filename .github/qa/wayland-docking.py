import json
import os
from pathlib import Path
import socket
import subprocess
import time

out = Path(os.environ["RUNNER_TEMP"]) / "wayland-docking-evidence"
for _ in range(120):
    try:
        connection = socket.create_connection(("127.0.0.1", 48572), timeout=2)
        break
    except OSError:
        time.sleep(0.5)
else:
    raise RuntimeError("control endpoint did not start")

with connection, connection.makefile("rwb") as stream:
    connection.settimeout(30)
    def call(method, **params):
        stream.write((json.dumps(dict(id=1, method=method, params=params)) + "\n").encode())
        stream.flush()
        reply = json.loads(stream.readline())
        if not reply.get("ok"):
            raise RuntimeError(f"{method}: request failed" if method == "auth" else f"{method}: {reply}")
        return reply["result"]

    call("auth", token=os.environ["VECTORCRAFT_CONTROL_TOKEN"])
    call("engine.execute", command="file.new", params={"width": 500, "height": 400})
    time.sleep(1)
    tree = json.loads(subprocess.check_output(["swaymsg", "-rt", "get_tree"]))
    def windows(node):
        if node.get("app_id"):
            yield node
        for child in node.get("nodes", []) + node.get("floating_nodes", []):
            yield from windows(child)
    matches = [w for w in windows(tree) if "vectorcraft" in w["app_id"].lower()]
    if len(matches) != 1 or not matches[0].get("focused") or matches[0].get("shell") != "xdg_shell":
        raise RuntimeError("expected one focused native Wayland xdg_shell window")
    window = matches[0]["rect"]
    view = call("ui.inspect")
    width, height = view["window"]
    def position(x, y):
        return (round(window["x"] + x * window["width"] / width), round(window["y"] + y * window["height"] / height))
    def has_panel(value, panel):
        if isinstance(value, dict):
            return value.get("panel") == panel or panel in value.get("panels", []) or any(has_panel(v, panel) for v in value.values())
        if isinstance(value, list):
            return any(has_panel(v, panel) for v in value)
        return False
    def floating(panel):
        state = call("ui.docking")
        found = [w for w in state["layout"]["floating"] if has_panel(w, panel)]
        if len(found) != 1 or found[0].get("native") is not None:
            raise RuntimeError(f"{panel}: expected one embedded float: {found}")
        return found[0]["rect"]
    def drag(x, y, dx, dy):
        sx, sy = position(x, y)
        ex, ey = position(x + dx, y + dy)
        p = subprocess.Popen([str(Path(os.environ["RUNNER_TEMP"]) / "test-pointer"), str(sx), str(sy), "1600", "1000"], stdin=subprocess.PIPE)
        def send(s):
            p.stdin.write((s + "\n").encode()); p.stdin.flush(); time.sleep(0.1)
        time.sleep(0.3)
        send("P")
        for n in range(1, 13):
            send(f"M {sx + (ex-sx)*n//12} {sy + (ey-sy)*n//12}")
        send("R")
        p.stdin.close()
        if p.wait(timeout=10) != 0:
            raise RuntimeError("virtual pointer failed")
    evidence = {"shell": matches[0]["shell"], "window": window, "panels": {},
                "scope": "physical pointer move; redock by command, not pointer"}
    for panel in ("tools", "layers"):
        call("engine.execute", command="window.panel.float", params={"panel": panel, "x": 400, "y": 180})
        time.sleep(1)
        before = floating(panel)
        # The embedded float has a top resize band followed by its title/grip row.
        x, y, w, h = before
        drag(x + w * 0.5, y + 15, 110, 90)
        time.sleep(1)
        after = floating(panel)
        if abs(after[0] - before[0]) < 30 or abs(after[1] - before[1]) < 30:
            raise RuntimeError(f"{panel} did not move from title/grip: {before} -> {after}")
        if after[0] < 0 or after[1] < 0 or after[0] + after[2] > width or after[1] + after[3] > height:
            raise RuntimeError(f"{panel} left the app window: {after}")
        evidence["panels"][panel] = {"before": before, "after": after}
        subprocess.run(["grim", str(out / f"{panel}.png")], check=True)
        # No stable drop target geometry is exposed by this candidate. This verifies the
        # command redock state; it is not evidence that a pointer drop redocks.
        call("engine.execute", command="window.panel.dock", params={"panel": panel})
        time.sleep(0.5)
        state = call("ui.docking")
        layout = state["layout"]
        if any(has_panel(w, panel) for w in layout["floating"]) or not has_panel(layout["root"], panel):
            raise RuntimeError(f"{panel}: command did not redock into root: {layout}")
        evidence["panels"][panel]["command_redocked"] = True
        subprocess.run(["grim", str(out / f"{panel}-redocked.png")], check=True)
        (out / "docking.json").write_text(json.dumps(evidence, indent=2))
    (out / "docking.json").write_text(json.dumps(evidence, indent=2))
    print(json.dumps(evidence))
