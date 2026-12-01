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
    client = matches[0].get("window_rect") or {}
    if client.get("width", 0) <= 0 or client.get("height", 0) <= 0:
        raise RuntimeError(f"Sway did not report client geometry: {client}")
    view = call("ui.inspect")
    width, height = view["window"]
    (out / "sway-tree.json").write_text(json.dumps(tree, indent=2))
    (out / "inspect.json").write_text(json.dumps(view, indent=2))
    def position(x, y):
        return (round(window["x"] + client["x"] + x * client["width"] / width),
                round(window["y"] + client["y"] + y * client["height"] / height))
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
    def seat_snapshot(name):
        seats = json.loads(subprocess.check_output(["swaymsg", "-rt", "get_seats"]))
        (out / f"{name}-seats.json").write_text(json.dumps(seats, indent=2))
        subprocess.run(["grim", "-c", str(out / f"{name}.png")], check=True)
    def drag(panel, x, y, dx, dy):
        sx, sy = position(x, y)
        ex, ey = position(x + dx, y + dy)
        p = subprocess.Popen([str(Path(os.environ["RUNNER_TEMP"]) / "test-pointer"), str(sx), str(sy), "1600", "1000"], stdin=subprocess.PIPE)
        def send(s):
            p.stdin.write((s + "\n").encode()); p.stdin.flush(); time.sleep(0.1)
        time.sleep(0.3)
        seat_snapshot(f"{panel}-pointer-before")
        send("P")
        seat_snapshot(f"{panel}-pressed")
        for n in range(1, 13):
            send(f"M {sx + (ex-sx)*n//12} {sy + (ey-sy)*n//12}")
        seat_snapshot(f"{panel}-drag-held")
        send("R")
        seat_snapshot(f"{panel}-released")
        p.stdin.close()
        if p.wait(timeout=10) != 0:
            raise RuntimeError("virtual pointer failed")
    evidence = {"shell": matches[0]["shell"], "window": window, "client": client, "view_size": [width, height], "panels": {},
                "scope": "physical pointer move; Layers pointer redock; Tools redock untested"}
    failures = []
    for panel in ("layers", "tools"):
        try:
            if panel == "tools":
                # The single-column rail is almost as tall as the viewport and cannot
                # travel vertically. Use the same two-column setting as the UI.
                call("engine.execute", command="window.toolbarColumns", params={"double": True})
                time.sleep(0.5)
            call("engine.execute", command="window.panel.float", params={"panel": panel, "x": 400, "y": 180})
            time.sleep(1)
            before = floating(panel)
            # Stored layout width is not necessarily the rendered width: a stepped Tools rail
            # uses its fitted grid size. Record accessible matches before choosing a point.
            x, y, w, h = before
            nodes = []
            for name in ("Tools" if panel == "tools" else "Layers", "Move panel window"):
                for index in range(8):
                    try:
                        node = call("ui.find", name=name, index=index)
                    except RuntimeError:
                        break
                    nodes.append(node)
            (out / f"{panel}-nodes.json").write_text(json.dumps(nodes, indent=2))
            # Prefer an accessible move-band rectangle on this float when present; otherwise
            # use a point near the leading edge, not the centre of its possibly stale width.
            bands = [n["rect"] for n in nodes if n.get("name") == "Move panel window" and n.get("rect")
                     and abs(n["rect"][0] - x) < 30 and abs(n["rect"][1] - y) < 40]
            grips = [n["rect"] for n in nodes if n.get("name") == "Tools" and n.get("role") == "Button" and n.get("rect")]
            if panel == "tools":
                if len(grips) != 1:
                    raise RuntimeError(f"expected one Tools dock grip, found {grips}")
                gx, gy, gw, gh = grips[0]
                point = (gx + gw / 2, gy + gh / 2)
            elif bands:
                bx, by, bw, bh = bands[0]
                point = (bx + bw / 2, by + bh / 2)
            else:
                point = (x + min(20, w / 2), y + 15)
            evidence["panels"][panel] = {"before": before, "attempt_point": point, "move_bands": bands, "tools_grips": grips}
            (out / "docking.json").write_text(json.dumps(evidence, indent=2))
            seat_snapshot(f"{panel}-before")
            drag(panel, *point, 110, 90)
            time.sleep(1)
            after = floating(panel)
            evidence["panels"][panel]["after"] = after
            (out / "docking.json").write_text(json.dumps(evidence, indent=2))
            if panel == "tools":
                after_nodes = []
                for index in range(8):
                    try:
                        after_nodes.append(call("ui.find", name="Tools", index=index))
                    except RuntimeError:
                        break
                after_grips = [n["rect"] for n in after_nodes if n.get("role") == "Button" and n.get("rect")]
                evidence["panels"][panel]["after_tools_grips"] = after_grips
                (out / "docking.json").write_text(json.dumps(evidence, indent=2))
                if len(after_grips) != 1 or any(abs(after_grips[0][i] - grips[0][i]) < 30 for i in (0, 1)):
                    raise RuntimeError(f"Tools rendered grip did not move on both axes: {grips} -> {after_grips}")
            elif abs(after[0] - before[0]) < 30 or abs(after[1] - before[1]) < 30:
                raise RuntimeError(f"{panel} did not move from title/grip: {before} -> {after}")
            if after[0] < 0 or after[1] < 0 or after[0] + after[2] > width or after[1] + after[3] > height:
                raise RuntimeError(f"{panel} left the app window: {after}")
            subprocess.run(["grim", str(out / f"{panel}.png")], check=True)
            if panel == "tools":
                # The panel command does not permit Tools redocking. The test stops
                # with it floating; this is not a pointer-redock assertion.
                continue
            # The dock registers tab-strip drop spots. Properties remains in the
            # original right-hand group after Layers floats; locate its visible tab
            # rather than assuming dock coordinates or using a redock command.
            targets = []
            for index in range(8):
                try:
                    targets.append(call("ui.find", name="Properties", index=index))
                except RuntimeError:
                    break
            tabs = [n["rect"] for n in targets if n.get("role") == "Tab" and n.get("rect")]
            (out / "layers-redock-targets.json").write_text(json.dumps(targets, indent=2))
            if len(tabs) != 1:
                raise RuntimeError(f"expected one Properties tab drop target: {tabs}")
            tx, ty, tw, th = tabs[0]
            target = (tx + tw / 2, ty + th / 2)
            source = (after[0] + min(20, after[2] / 2), after[1] + 15)
            evidence["panels"][panel]["redock_source"] = source
            evidence["panels"][panel]["redock_target"] = target
            (out / "docking.json").write_text(json.dumps(evidence, indent=2))
            drag("layers-redock", *source, target[0] - source[0], target[1] - source[1])
            time.sleep(0.5)
            state = call("ui.docking")
            (out / "layers-redock-state.json").write_text(json.dumps(state, indent=2))
            layout = state["layout"]
            if any(has_panel(w, panel) for w in layout["floating"]) or not has_panel(layout["root"], panel):
                raise RuntimeError(f"{panel}: pointer drop did not redock into root: {layout}")
            evidence["panels"][panel]["pointer_redocked"] = True
            subprocess.run(["grim", str(out / f"{panel}-redocked.png")], check=True)
            (out / "docking.json").write_text(json.dumps(evidence, indent=2))
        except Exception as error:
            failures.append(f"{panel}: {error}")
            evidence["panels"].setdefault(panel, {})["error"] = str(error)
            (out / "docking.json").write_text(json.dumps(evidence, indent=2))
            try:
                seat_snapshot(f"{panel}-failure")
                if panel != "tools":
                    call("engine.execute", command="window.panel.dock", params={"panel": panel})
            except Exception as cleanup_error:
                failures.append(f"{panel} cleanup: {cleanup_error}")
    (out / "docking.json").write_text(json.dumps(evidence, indent=2))
    print(json.dumps(evidence))

    if failures:
        raise RuntimeError("; ".join(failures))
