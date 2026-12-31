#!/usr/bin/env python3
"""The scalable Linux icon that icons.sh writes: the 512 px render in an SVG, without a path that QtSvg cuts off."""
import base64
from pathlib import Path
import unittest
import xml.etree.ElementTree as ElementTree

HICOLOR = Path(__file__).resolve().parent.parent / "assets/app-icon/hicolor"
NAME = "ai.storyteller.vectorcraft"
SVG = "{http://www.w3.org/2000/svg}"
XLINK = "{http://www.w3.org/1999/xlink}"


class ScalableIcon(unittest.TestCase):
    def test_the_icon_is_the_512_px_render_in_both_link_attributes(self):
        icon = ElementTree.parse(HICOLOR / f"scalable/apps/{NAME}.svg").getroot()
        self.assertEqual([child.tag for child in icon], [f"{SVG}image"], "the icon holds one image and no path")
        render = (HICOLOR / f"512x512/apps/{NAME}.png").read_bytes()
        link = "data:image/png;base64," + base64.b64encode(render).decode("ascii")
        for attribute in ("href", f"{XLINK}href"):
            self.assertTrue(icon[0].get(attribute) == link, f"{attribute} is not the 512 px PNG; run packaging/icons.sh")


if __name__ == "__main__":
    unittest.main()
