#!/usr/bin/env python3
"""The scalable Linux icon that icons.sh writes: the 512 px render in an SVG, without a path that QtSvg cuts off."""
import base64
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
import xml.etree.ElementTree as ElementTree

ROOT = Path(__file__).resolve().parent.parent
ICONS = Path("assets/app-icon")
NAME = "ai.storyteller.vectorcraft"
SCALABLE = ICONS / f"hicolor/scalable/apps/{NAME}.svg"
RENDER = ICONS / f"hicolor/512x512/apps/{NAME}.png"
SVG = "{http://www.w3.org/2000/svg}"
XLINK = "{http://www.w3.org/1999/xlink}"


class ScalableIcon(unittest.TestCase):
    def test_the_icon_is_the_512_px_render_in_both_link_attributes(self):
        icon = ElementTree.parse(ROOT / SCALABLE).getroot()
        self.assertEqual([child.tag for child in icon], [f"{SVG}image"], "the icon holds one image and no path")
        image = icon[0]
        self.assertEqual((icon.get("viewBox"), image.get("width"), image.get("height")), ("0 0 512 512", "512", "512"))
        link = "data:image/png;base64," + base64.b64encode((ROOT / RENDER).read_bytes()).decode("ascii")
        for attribute in ("href", f"{XLINK}href"):
            self.assertTrue(image.get(attribute) == link, f"{attribute} is not the 512 px PNG; run packaging/icons.sh")

    def test_icons_sh_writes_the_committed_icon(self):
        with tempfile.TemporaryDirectory() as folder:
            base = Path(folder)
            for path in (Path("packaging/icons.sh"), ICONS / "vectorcraft.svg"):
                (base / path).parent.mkdir(parents=True)
                shutil.copy(ROOT / path, base / path)
            tools = base / "tools"
            tools.mkdir()
            # Stand-ins: the 512 px render of the tile is the committed one, any other render is a line of
            # text with its size and source, and no .ico or .icns is written.
            resvg = 'case "$2 $5" in "512 "*/vectorcraft.svg) cp "$RENDER" "$6" ;; *) echo "$2 $5" >"$6" ;; esac'
            for tool, line in (("resvg", resvg), ("cargo", ":"), ("iconutil", ":")):
                (tools / tool).write_text(f"#!/bin/sh\n{line}\n", encoding="utf-8")
                (tools / tool).chmod(0o755)
            env = os.environ | {"PATH": f"{tools}{os.pathsep}{os.environ['PATH']}", "RENDER": str(ROOT / RENDER)}
            subprocess.run(["bash", base / "packaging/icons.sh"], env=env, check=True, stdout=subprocess.DEVNULL)
            written = (base / SCALABLE).read_bytes()
        self.assertTrue(written == (ROOT / SCALABLE).read_bytes(), "the committed icon is out of date; run packaging/icons.sh")


if __name__ == "__main__":
    unittest.main()
