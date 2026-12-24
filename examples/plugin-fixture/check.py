"""Check VectorCraft's bundled Desaturate filter in fresh headless sessions."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


def step(command, **params):
    return {"command": command, "params": params}


def run(cli, root, name, steps):
    commands = root / f"{name}.json"
    commands.write_text(json.dumps(steps), encoding="utf-8")
    profile = root / name
    profile.mkdir()
    return subprocess.run(
        [str(cli), "run", "--commands", str(commands)],
        cwd=root,
        env={**os.environ, "VECTORCRAFT_CONFIG_DIR": str(profile)},
        capture_output=True,
        text=True,
        encoding="utf-8",
        timeout=60,
    )


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def fill(node):
    return next(item["paint"]["color"] for item in node["appearance"]["items"] if item["kind"] == "fill")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path, help="path to vectorcraft-cli")
    cli = parser.parse_args().cli.resolve(strict=True)
    module = Path(__file__).resolve().parents[2] / "crates/plugins/tests/fixtures/desaturate.wasm"
    plugin_id = "org.vectorcraft.example.desaturate"
    steps = [
        step("plugin.inspect", path=str(module)),
        step("plugin.install", path=str(module)),
        step("file.new", width=100, height=100),
        step("shape.rectangle", x=10, y=10, width=20, height=10),
        step("paint.setFill", ids=["$3.id"], color="#ff0000"),
        step("select.all"),
        step("document.node", id="$3.id"),
        step("plugin.run", id=plugin_id, params={"amount": 100}),
        step("document.node", id="$3.id"),
        step("edit.undo"),
        step("document.node", id="$3.id"),
    ]
    with tempfile.TemporaryDirectory(prefix="vectorcraft-plugin-fixture-") as directory:
        root = Path(directory)
        result = run(cli, root, "desaturate", steps)
        require(result.returncode == 0, result.stderr or result.stdout)
        rows = [json.loads(line) for line in result.stdout.splitlines()]
        require([row.get("command") for row in rows] == [entry["command"] for entry in steps],
                "Unexpected command output")
        require(rows[0]["result"]["id"] == plugin_id, "Wrong module inspected")
        before, after, undone = (rows[index]["result"] for index in (6, 8, 10))
        rgb = fill(after)
        require(fill(before) != rgb and max(rgb[c] for c in "rgb") - min(rgb[c] for c in "rgb") < 1e-6,
                "Desaturate did not turn the red fill gray")
        require(before["kind"] == after["kind"], "Desaturate changed geometry")
        require(before == undone, "One Undo did not restore the original object")
        refused = run(cli, root, "refusal", [step("plugin.install", path=str(module), grant=["doc.read"])])
        require(refused.returncode != 0 and "--allow-plugin-grants" in refused.stderr,
                f"Expected a refusal for an explicit grant: {refused.stderr}")
    print("PASS: inspection, grayscale output, geometry preservation, Undo, and grant refusal")


if __name__ == "__main__":
    main()
