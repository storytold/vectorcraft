#!/usr/bin/env python3
"""The font licenses in the packages: the web package from a stand-in site, and the nightly notices."""
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest
import zipfile

ROOT = Path(__file__).resolve().parent.parent


class FontLicenses(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.base = Path(folder.name).resolve()
        self.repo = self.base / "repo"
        shutil.copytree(ROOT / "packaging", self.repo / "packaging")
        shutil.copytree(ROOT / "assets/fonts", self.repo / "assets/fonts")
        for name in ("README.md", "LICENSE-MIT", "LICENSE-APACHE", "NOTICE", "ATTRIBUTION.md"):
            shutil.copy(ROOT / name, self.repo)
        # craft-fonts has an `inter` family too: OFL-inter.txt and OFL-Inter.txt are one file on some systems.
        self.craft = self.base / "craft-fonts"
        self.write(self.craft / "fonts/inter/Inter-Regular.ttf", "face")
        self.write(self.craft / "fonts/inter/OFL.txt", "the craft-fonts license of Inter")
        self.site = self.repo / "dist/web"
        self.write(self.site / "index.html", "<html></html>")
        self.write(self.site / "fonts/0123456789abcdef/Face-Regular.ttf", "face")
        self.write(self.site / "fonts/0123456789abcdef/OFL.txt", "license")

    def write(self, path, text):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def run_bash(self, *arguments):
        own = ("VECTORCRAFT_", "CARGO_", "CRAFT_")
        env = {name: value for name, value in os.environ.items() if not name.startswith(own)}
        env |= {"VECTORCRAFT_VERSION": "1.2.3", "CARGO_TARGET_DIR": str(self.base / "target"), "DIST": str(self.base / "dist"),
                "CRAFT_FONTS_DIR": str(self.craft)}
        return subprocess.run(["bash", *arguments], cwd=self.repo, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)

    def web_package(self):
        return self.run_bash("packaging/web/package.sh", "--skip-build")

    def assert_refused(self, message):
        done = self.web_package()
        self.assertNotEqual(done.returncode, 0, done.stdout)
        self.assertIn(message, done.stdout)
        self.assertEqual(list((self.base / "dist").glob("*.zip")), [])

    def test_the_web_package_holds_the_font_licenses_that_notice_names(self):
        named = set(re.findall(r"assets/fonts/OFL-\w+\.txt", (ROOT / "NOTICE").read_text(encoding="utf-8")))
        families = {path.name.split("-")[0] for path in (ROOT / "assets/fonts").glob("*.ttf")}
        self.assertEqual(named, {f"assets/fonts/OFL-{family}.txt" for family in families})
        done = self.web_package()
        self.assertEqual(done.returncode, 0, done.stdout)
        with zipfile.ZipFile(self.base / "dist/vectorcraft-web-1.2.3.zip") as archive:
            top = "vectorcraft-web-1.2.3/"
            for path in named:
                self.assertEqual(archive.read(top + path), (ROOT / path).read_bytes(), path)
            self.assertEqual(archive.read(top + "OFL-inter.txt"), b"the craft-fonts license of Inter")

    def test_a_built_in_font_without_a_license_fails_the_package(self):
        (self.repo / "assets/fonts/OFL-JetBrainsMono.txt").unlink()
        self.assert_refused("JetBrainsMono-Regular.ttf has no license")

    def test_a_craft_font_without_a_license_fails_the_package(self):
        (self.craft / "fonts/inter/OFL.txt").unlink()
        self.assert_refused("fonts/inter has no license")

    def test_a_font_file_of_the_site_without_a_license_fails_the_package(self):
        (self.site / "fonts/0123456789abcdef/OFL.txt").write_text("")
        self.assert_refused("Face-Regular.ttf has no license")

    def test_nightly_notices_hold_the_licenses_under_names_of_their_own(self):
        stage = self.base / "stage"
        stage.mkdir()
        done = self.run_bash("-euc", 'ROOT="$PWD"; . packaging/env.sh; . packaging/nightly-common.sh; nightly_copy_notices "$1"', "bash", str(stage))
        self.assertEqual(done.returncode, 0, done.stdout)
        for license in (ROOT / "assets/fonts").glob("OFL-*.txt"):
            copied = stage / license.name.replace("OFL-", "OFL-bundled-")
            self.assertEqual(copied.read_bytes(), license.read_bytes(), copied.name)
        self.assertEqual((stage / "OFL-inter.txt").read_text(), "the craft-fonts license of Inter")
        names = [path.name.casefold() for path in stage.iterdir()]
        self.assertEqual(len(names), len(set(names)), "unique names, ignoring case")


if __name__ == "__main__":
    unittest.main()
