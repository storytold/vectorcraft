#!/usr/bin/env python3
"""The font licenses and the license files that NOTICE names in the packages: the web package from a stand-in site, and the nightly notices."""
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest
import zipfile

ROOT = Path(__file__).resolve().parent.parent
NOTICE = (ROOT / "NOTICE").read_text(encoding="utf-8")


def license_files():
    """The repository paths of the license files that NOTICE names; a named folder stands for its files."""
    named = re.findall(r"(?<![\w./:-])(?:licenses/[\w./-]+|(?:[\w.-]+/)+(?:LICENSE|OFL)-[\w.-]+)", NOTICE)
    files = set()
    for path in (name.rstrip(".") for name in named):
        inside = [file.relative_to(ROOT).as_posix() for file in (ROOT / path).rglob("*") if file.is_file()]
        files.update(inside or [path])
    return files


class FontLicenses(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.base = Path(folder.name).resolve()
        self.repo = self.base / "repo"
        shutil.copytree(ROOT / "packaging", self.repo / "packaging")
        for folder in ("assets/fonts", "licenses", "docs/brand"):
            shutil.copytree(ROOT / folder, self.repo / folder)
        (self.repo / "assets/icons").mkdir()
        shutil.copy(ROOT / "assets/icons/LICENSE-lucide.txt", self.repo / "assets/icons")
        for name in ("README.md", "LICENSE-MIT", "LICENSE-APACHE", "NOTICE", "ATTRIBUTION.md"):
            shutil.copy(ROOT / name, self.repo)
        # craft-fonts has an `inter` family too: OFL-inter.txt and OFL-Inter.txt are one file on some systems.
        self.craft = self.base / "craft-fonts [local]"
        self.write(self.craft / "fonts/inter/Inter-Regular.ttf", "face")
        self.write(self.craft / "fonts/inter/OFL.txt", "the craft-fonts license of Inter")
        self.write(self.craft / "fonts/no-faces/README.md", "a folder without a font needs no license")
        self.site = self.repo / "dist/web"
        self.write(self.site / "index.html", "<html></html>")
        self.write(self.site / "fonts/0123456789abcdef/Face-Regular.ttf", "face")
        self.write(self.site / "fonts/0123456789abcdef/OFL.txt", "license")
        self.write(self.site / "fonts/fedcba9876543210/Other-Regular.ttf", "face")
        self.write(self.site / "fonts/fedcba9876543210/LICENSE.txt", "license")

    def write(self, path, text):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def run_bash(self, *arguments):
        """Run bash in the copied repository, without the packaging variables of the caller."""
        own = ("VECTORCRAFT_", "CARGO_", "CRAFT_")
        env = {name: value for name, value in os.environ.items() if not name.startswith(own)}
        env |= {"VECTORCRAFT_VERSION": "1.2.3", "CARGO_TARGET_DIR": str(self.base / "target"), "DIST": str(self.base / "dist"),
                "CRAFT_FONTS_DIR": str(self.craft)}
        return subprocess.run(["bash", *arguments], cwd=self.repo, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)

    def web_package(self):
        return self.run_bash("packaging/web/package.sh", "--skip-build")

    def assert_refused(self, message):
        """The web package stops with `message` and writes no zip."""
        done = self.web_package()
        self.assertNotEqual(done.returncode, 0, done.stdout)
        self.assertIn(message, done.stdout)
        self.assertEqual(list((self.base / "dist").glob("*.zip")), [])

    def test_the_web_package_holds_the_font_licenses_that_notice_names(self):
        named = set(re.findall(r"assets/fonts/OFL-\w+\.txt", NOTICE))
        families = {path.name.split("-")[0] for path in (ROOT / "assets/fonts").glob("*.ttf")}
        self.assertEqual(named, {f"assets/fonts/OFL-{family}.txt" for family in families})
        done = self.web_package()
        self.assertEqual(done.returncode, 0, done.stdout)
        with zipfile.ZipFile(self.base / "dist/vectorcraft-web-1.2.3.zip") as archive:
            top = "vectorcraft-web-1.2.3/"
            for path in named:
                self.assertEqual(archive.read(top + path), (ROOT / path).read_bytes(), path)
            self.assertEqual(archive.read(top + "OFL-inter.txt"), b"the craft-fonts license of Inter")

    def test_the_web_package_holds_every_license_file_that_notice_names(self):
        named = license_files()
        self.assertLessEqual({"assets/icons/LICENSE-lucide.txt", "docs/brand/LICENSE-brand.txt", "licenses/craft-cdr/LICENSE-kaitai.txt",
                              "licenses/acadrust-0.6.6/LICENSE"}, named)
        self.assertEqual([path for path in sorted(named) if not (ROOT / path).is_file()], [], "NOTICE names files that the repository has")
        done = self.web_package()
        self.assertEqual(done.returncode, 0, done.stdout)
        with zipfile.ZipFile(self.base / "dist/vectorcraft-web-1.2.3.zip") as archive:
            packaged = set(archive.namelist())
            for path in sorted(named):
                with self.subTest(path=path):
                    self.assertIn("vectorcraft-web-1.2.3/" + path, packaged)
                    self.assertEqual(archive.read("vectorcraft-web-1.2.3/" + path), (ROOT / path).read_bytes())

    def test_a_missing_license_file_fails_the_package(self):
        license = self.repo / "assets/icons/LICENSE-lucide.txt"
        license.write_text("")
        self.assert_refused("assets/icons/LICENSE-lucide.txt is missing or empty")
        license.unlink()
        self.assert_refused("assets/icons/LICENSE-lucide.txt is missing or empty")
        shutil.rmtree(self.repo / "licenses")
        self.assert_refused("could not list")
        (self.repo / "licenses").mkdir()
        self.assert_refused("licenses has no files")

    def test_a_built_in_font_without_a_license_fails_the_package(self):
        (self.repo / "assets/fonts/OFL-JetBrainsMono.txt").unlink()
        self.assert_refused("JetBrainsMono-Regular.ttf has no license")
        (self.repo / "assets/fonts/OFL-JetBrainsMono.txt").write_text("")
        self.assert_refused("JetBrainsMono-Regular.ttf has no license")

    def test_a_craft_font_without_a_license_fails_the_package(self):
        (self.craft / "fonts/inter/OFL.txt").unlink()
        self.assert_refused("fonts/inter has no license")
        (self.craft / "fonts/inter/OFL.txt").write_text("")
        self.assert_refused("fonts/inter has no license")

    def test_the_fonts_of_a_family_can_be_in_a_folder_of_their_own(self):
        self.write(self.craft / "fonts/nested/static/Nested-Regular.otf", "face")
        self.assert_refused("fonts/nested has no license")
        self.write(self.craft / "fonts/nested/OFL.txt", "the license of Nested")
        done = self.web_package()
        self.assertEqual(done.returncode, 0, done.stdout)
        with zipfile.ZipFile(self.base / "dist/vectorcraft-web-1.2.3.zip") as archive:
            self.assertEqual(archive.read("vectorcraft-web-1.2.3/OFL-nested.txt"), b"the license of Nested")

    def test_a_craft_fonts_folder_without_fonts_fails_the_package(self):
        shutil.rmtree(self.craft / "fonts")
        self.assert_refused("CRAFT_FONTS_DIR has no fonts folder")

    def test_a_craft_fonts_folder_without_family_folders_packages_quietly(self):
        fonts = self.craft / "fonts"
        shutil.rmtree(fonts)
        fonts.mkdir()
        done = self.web_package()
        self.assertEqual(done.returncode, 0, done.stdout)
        self.assertNotIn("No such file or directory", done.stdout)

    def test_a_font_file_of_the_site_without_a_license_fails_the_package(self):
        family = self.site / "fonts/0123456789abcdef"
        (family / "OFL.txt").write_text("")
        self.assert_refused("Face-Regular.ttf has no license")
        self.write(family / "README.txt", "about the font")
        self.assert_refused("Face-Regular.ttf has no license")
        self.write(family / "UFL.txt", "license")
        done = self.web_package()
        self.assertEqual(done.returncode, 0, done.stdout)

    def test_the_nix_and_flatpak_packages_stop_without_a_built_in_license(self):
        flatpak = (ROOT / "packaging/linux/flatpak/ai.storyteller.vectorcraft.yml").read_text(encoding="utf-8")
        nix = (ROOT / "nix/package.nix").read_text(encoding="utf-8")
        steps = {
            "flatpak": re.search(r"^ +- (.*copy_bundled_font_licences.*)$", flatpak, re.M)[1].replace("/app/", "$1/"),
            "nix": 'doc="$1"/share/doc/vectorcraft; ' + re.search(r"^ +(.*copy_bundled_font_licences.*)$", nix, re.M)[1],
        }
        documents = re.search(r"^ +- install -Dm644 -t /app/share/doc/vectorcraft (.+)$", flatpak, re.M)[1].split()
        self.assertLessEqual({"NOTICE", "ASSETS.md", "LICENSE-MIT", "LICENSE-APACHE"}, set(documents))
        # The Flatpak step is in single quotes, so its own shell gets the folder from the environment.
        steps["flatpak"] = 'export OUT="$1"; ' + steps["flatpak"].replace("$1/", '"$OUT"/')
        license = self.repo / "assets/fonts/OFL-Inter.txt"
        whole = license.read_bytes()
        for name, step in steps.items():
            with self.subTest(package=name):
                out = self.base / name
                license.write_bytes(whole)
                done = self.run_bash("-ec", step, "bash", str(out))
                self.assertEqual(done.returncode, 0, done.stdout)
                self.assertEqual((out / "share/doc/vectorcraft/assets/fonts/OFL-Inter.txt").read_bytes(), whole)
                for path in license_files():
                    self.assertEqual((out / "share/doc/vectorcraft" / path).read_bytes(), (ROOT / path).read_bytes(), path)
                license.write_bytes(b"")
                done = self.run_bash("-ec", step, "bash", str(out))
                self.assertNotEqual(done.returncode, 0, done.stdout)
                self.assertRegex(done.stdout, r"Inter-\w+\.ttf has no license")

    def test_nightly_notices_hold_the_licenses_under_names_of_their_own(self):
        stage = self.base / "stage"
        stage.mkdir()
        done = self.run_bash("-euc", 'ROOT="$PWD"; . packaging/env.sh; . packaging/nightly-common.sh; nightly_copy_notices "$1"', "bash", str(stage))
        self.assertEqual(done.returncode, 0, done.stdout)
        for license in (ROOT / "assets/fonts").glob("OFL-*.txt"):
            copied = stage / license.name.replace("OFL-", "OFL-bundled-")
            self.assertEqual(copied.read_bytes(), license.read_bytes(), copied.name)
        self.assertEqual((stage / "OFL-inter.txt").read_text(), "the craft-fonts license of Inter")
        notice = (stage / "NOTICE").read_text(encoding="utf-8")
        self.assertTrue(notice.startswith(NOTICE), "the repository's text comes first")
        for path in sorted(license_files()):
            if not path.startswith("assets/fonts/"):
                self.assertIn(f"\n===== {path} =====\n\n{(ROOT / path).read_text(encoding='utf-8')}", notice)
        names = [path.name.casefold() for path in stage.iterdir()]
        self.assertEqual(len(names), len(set(names)), "unique names, ignoring case")


if __name__ == "__main__":
    unittest.main()
