#!/usr/bin/env bash
# App-specific package assertions retained alongside shared packaging lint.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

python3 - <<'PYEOF'
import yaml
manifests = []
for name in ("ai.storyteller.vectorcraft.yml", "ai.storyteller.vectorcraft.bundle.yml"):
    with open("packaging/linux/flatpak/" + name) as source:
        manifest = yaml.safe_load(source)
    assert manifest["id"] == "ai.storyteller.vectorcraft" and manifest["command"] == "vectorcraft", name
    manifests.append(manifest)
for key in ("runtime", "runtime-version", "sdk", "finish-args"):
    assert manifests[0][key] == manifests[1][key], f"Flatpak manifests disagree on {key}"
# `vectorcraft-cli mcp` opens the closed app through the host, then reaches its loopback port from its own sandbox.
for permission in ("--talk-name=org.freedesktop.Flatpak", "--share=network"):
    assert permission in manifests[0]["finish-args"], f"Flatpak manifests lack {permission}"
print("VectorCraft package identity ok")

# The macOS bundle's AppleScript dictionary. scripting.sh checks it in the bundle against the system's DTD.
import plistlib
import xml.etree.ElementTree
with open("packaging/macos/Info.plist.in", "rb") as source:
    plist = plistlib.load(source)
assert plist.get("NSAppleScriptEnabled") is True, "Info.plist.in does not turn AppleScript on"
dictionary = plist["OSAScriptingDefinition"]
root = xml.etree.ElementTree.parse("crates/ui-egui/src/apple_events/" + dictionary).getroot()
assert root.tag == "dictionary" and root.find("suite/command") is not None, f"{dictionary} has no commands"
print("VectorCraft scripting dictionary ok")

# A pull request's tests start only through start-ci.yml, which waits for the review threads. A new workflow either
# uses it or, when it is a check of a minute or two that builds no part of the app, goes on this list.
from pathlib import Path
AUTOMATIC = {"advisories.yml", "house-rules.yml", "nightly-check.yml", "nix.yml", "packaging-lint.yml", "release-rpm-smoke.yml"}
STARTED = "(github.event_name != 'pull_request' || needs.start.outputs.run == 'true')"
# The jobs of ci.yml that a push to a pull request starts.
CI_JOBS = {"turn", "lint", "light-tests"}
PUSH = "${{ !cancelled() && github.event_name != 'pull_request' && "

def never_on_pull_requests(condition):
    """Whether no pull request meets the whole condition of a job: with an `||` outside parentheses, one can."""
    if condition == "github.event_name == 'schedule'":
        return True
    depth, outside = 0, ""
    # Without the texts in quotes.
    for char in "".join(condition.split("'")[::2]):
        depth += (char == "(") - (char == ")")
        outside += char if depth == 0 else ""
    return condition.startswith(PUSH) and "||" not in outside

for condition, never in (
    ("github.event_name == 'schedule'", True),
    ("github.event_name == 'schedule' || github.event_name == 'pull_request'", False),
    (PUSH + "github.ref_name == 'main' }}", True),
    (PUSH + "(needs.rest.result == 'success' || needs.rest.result == 'failure') }}", True),
    (PUSH + "github.ref_name == 'main' || github.event_name == 'pull_request' }}", False),
    (PUSH + "(a || b) || c }}", False),
    (PUSH + "a != '(' || b != ')' }}", False),
    (PUSH + "a != '||' }}", True),
):
    assert never_on_pull_requests(condition) is never, f"the check reads this condition wrongly: {condition}"
found = 0
for path in sorted(Path(".github/workflows").glob("*.y*ml")):
    workflow = yaml.safe_load(path.read_text())
    # YAML 1.1 reads the key `on` as true.
    triggers = workflow[True]
    assert "pull_request_target" not in triggers, f"{path} runs with a token that can write on a pull request"
    if "pull_request" not in triggers or path.name in AUTOMATIC:
        continue
    found += 1
    jobs = workflow["jobs"]
    if path.name != "ci.yml":
        # A push cancels the older commit's run and starts no tests.
        assert (triggers["pull_request"] or {}).get("types") == ["synchronize", "labeled"], f"{path} does not run for a push and a label only"
    assert jobs.get("start", {}).get("uses") == "./.github/workflows/start-ci.yml", f"{path} has no `start` job that calls start-ci.yml"
    for name, job in jobs.items():
        condition = " ".join(str(job.get("if", "")).split())
        if name == "start" or path.name == "ci.yml" and (name in CI_JOBS or never_on_pull_requests(condition)):
            continue
        needs = job.get("needs", [])
        others, joined, _ = condition.partition(" && " + STARTED + " }}")
        waits = "start" in ([needs] if isinstance(needs, str) else needs) and joined and "||" not in others
        assert waits, f"{path}: `{name}` does not wait for `start`"
assert found, "no workflow waits for start-ci.yml"
# A pull request from a branch `group/…` runs every test on Windows, and another one only those of windows-paths.yml.
every, some = (yaml.safe_load(Path(".github/workflows", name).read_text())["jobs"] for name in ("windows-tests.yml", "windows-paths.yml"))
GROUP = "startsWith(github.head_ref, 'group/')"
assert every["start"].get("if") == GROUP, "windows-tests.yml does not start for a branch `group/…`, or starts for the other pull requests"
for name in ("engine", "tests", "gate"):
    assert f" && !{GROUP} && " in some[name]["if"], f"windows-paths.yml: `{name}` tests a branch `group/…`, which windows-tests.yml tests"
# The light tests are the same for a push to a pull request and for pr-tests.yml, and never stand in for the full tests.
ci, by_hand = (yaml.safe_load(Path(".github/workflows", name).read_text())["jobs"] for name in ("ci.yml", "pr-tests.yml"))
light = ci["light-tests"]
assert light["uses"] == by_hand["tests"]["uses"] == "./.github/workflows/light-tests.yml", "the two ways to start the light tests differ"
condition = " ".join(light["if"].split())
shown = " ".join(light["name"].split())
runs = condition.removeprefix("${{ !cancelled() && ").removesuffix(" }}")
assert runs.startswith("github.event_name == 'pull_request' && ") and runs.endswith(" && needs.start.outputs.run != 'true'"), \
    "ci.yml: `light-tests` runs outside pull requests or beside the full tests"
assert shown == "${{ " + runs + " && 'light tests' || 'light tests (not started)' }}", "ci.yml: a skipped `light-tests` has the name of one that ran"
assert "light-tests" not in ci["gate"]["needs"], "ci.yml: `gate` counts the light tests"
print("Pull request tests wait for start-ci.yml")
PYEOF

# The scripts the workflows run.
python3 .github/scripts/tests/all.py

# The check that starts the packaged app, against a stand-in app.
python3 packaging/start-check-tests.py

# The scalable Linux icon holds the 512 px render.
python3 packaging/icons-tests.py

# The AppImage entry point: POSIX sh, and its CLI and GUI dispatch against stand-in binaries.
shellcheck -s sh packaging/linux/AppRun
python3 packaging/linux/apprun-tests.py
