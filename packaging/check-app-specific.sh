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
PYEOF

# The AppImage entry point: POSIX sh, and its CLI and GUI dispatch against stand-in binaries.
shellcheck -s sh packaging/linux/AppRun
python3 packaging/linux/apprun-tests.py
