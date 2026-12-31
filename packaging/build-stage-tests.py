#!/usr/bin/env python3
"""The --stage argument of the packaging scripts, run with cargo on a small workspace.

The workspace has the packages and profiles the scripts name (vectorcraft, vectorcraft-cli and the
thumbnail handler's DLL) and one library crate, so a stage takes seconds. The scripts are copies of
this repository's.
"""
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent
VERSION = "1.2.3"
DATE = "2026-11-24"

FILES = {
    # The packaging scripts run Python helpers from the checkout, which must stay clean.
    ".gitignore": "__pycache__/\n",
    "Cargo.toml": """
[workspace]
resolver = "2"
members = ["core", "app", "cli", "handler"]

[workspace.package]
version = "1.2.3"

[profile.release]
lto = "thin"

[profile.nightly]
inherits = "release"
""",
    "core/Cargo.toml": '[package]\nname = "fixture-core"\nversion = "0.1.0"\nedition = "2021"\n\n[features]\ncli = []\n',
    "core/src/lib.rs": "pub fn word() -> &'static str { \"fixture\" }\n",
    "app/Cargo.toml": '[package]\nname = "vectorcraft"\nversion = "1.2.3"\nedition = "2021"\n\n[dependencies]\nfixture-core = { path = "../core" }\n',
    "app/build.rs": "fn main() { println!(\"cargo:rerun-if-changed=build.rs\"); }\n",
    "app/src/main.rs": """
fn main() {
    let version = option_env!("VECTORCRAFT_OVERRIDE_VERSION").unwrap_or("none");
    if fixture_core::word() == "fixture" { println!("VectorCraft {version} (nightly-v1)"); }
}
""",
    # The CLI turns on a feature of the library, so the library's features depend on the packages named with -p.
    "cli/Cargo.toml": '[package]\nname = "vectorcraft-cli"\nversion = "1.2.3"\nedition = "2021"\n\n[dependencies]\n'
    'fixture-core = { path = "../core", features = ["cli"] }\n',
    "cli/src/main.rs": """
fn main() {
    let version = option_env!("VECTORCRAFT_OVERRIDE_VERSION").unwrap_or(fixture_core::word());
    println!("vectorcraft-cli {version}");
}
""",
    "handler/Cargo.toml": '[package]\nname = "vectorcraft-thumbnail-handler"\nversion = "1.2.3"\nedition = "2021"\n\n[lib]\ncrate-type = ["cdylib"]\n\n'
    '[dependencies]\nfixture-core = { path = "../core" }\n',
    "handler/src/lib.rs": '#[no_mangle]\npub extern "C" fn length() -> usize { fixture_core::word().len() }\n',
}
NOTICES = ("README.md", "LICENSE-MIT", "LICENSE-APACHE", "NOTICE", "ATTRIBUTION.md", "ASSETS.md",
           "licenses/example/LICENSE", "assets/icons/LICENSE-lucide.txt", "docs/brand/LICENSE-brand.txt")
PACKAGES = ("-p", "vectorcraft", "-p", "vectorcraft-cli", "-p", "vectorcraft-thumbnail-handler")
# A packaging script reduced to its build: driver.sh <stage> <cargo arguments...>
DRIVER = """
set -euo pipefail
. packaging/env.sh
. packaging/build-stage.sh
stage_select "$1"; shift
STAGE_PROGRAMS=("$CARGO_TARGET_DIR/release/vectorcraft")
stage_build fixture "$@"
if stage_ends_before_packaging; then exit 0; fi
echo packaged
"""


class Fixture(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        # The nightly helpers refuse a path through a symbolic link, such as macOS's /tmp.
        self.base = Path(folder.name).resolve()
        self.repo = self.base / "repo"
        shutil.copytree(ROOT / "packaging", self.repo / "packaging")
        shutil.copytree(ROOT / "assets/app-icon", self.repo / "assets/app-icon")
        for name, text in FILES.items():
            path = self.repo / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
        for name in NOTICES:
            (self.repo / name).parent.mkdir(parents=True, exist_ok=True)
            (self.repo / name).write_text("notice\n")
        self.dist = self.base / "dist"
        self.target = self.base / "target"
        own = ("VECTORCRAFT_", "CARGO_", "RUSTC", "CRAFT_")
        inherited = {name: value for name, value in os.environ.items() if name == "CARGO_HOME" or not name.startswith(own)}
        self.env = inherited | {"CARGO_TARGET_DIR": str(self.target), "DIST": str(self.dist), "VECTORCRAFT_BUILD_DATE": DATE}
        self.run_ok("cargo", "generate-lockfile", "--offline")
        self.run_ok("git", "init", "-q")
        self.commit()

    def commit(self, *, allow_empty=False):
        self.run_ok("git", "add", "-A")
        options = ("--allow-empty",) if allow_empty else ()
        self.run_ok("git", "-c", "user.name=fixture", "-c", "user.email=fixture@invalid", "-c", "commit.gpgsign=false",
                    "commit", "-q", "-m", "fixture", *options)

    def run_command(self, *command):
        return subprocess.run(command, cwd=self.repo, env=self.env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, check=False)

    def run_ok(self, *command):
        done = self.run_command(*command)
        self.assertEqual(done.returncode, 0, f"{command}\n{done.stdout}")
        return done.stdout

    def run_refused(self, message, *command):
        done = self.run_command(*command)
        self.assertNotEqual(done.returncode, 0, f"{command}\n{done.stdout}")
        self.assertIn(message, done.stdout)


class StageBuild(Fixture):
    def driver(self, stage, *arguments):
        return ("bash", "-c", DRIVER, "driver.sh", stage, "--release", "--locked", *(arguments or PACKAGES))

    def programs(self):
        """The programs in the release folder, without the platform's prefix and suffix."""
        built = {path.stem.removeprefix("lib") for path in (self.target / "release").iterdir() if path.suffix in ("", ".so", ".dylib") and path.is_file()}
        return built & {"vectorcraft", "vectorcraft-cli", "vectorcraft_thumbnail_handler"}

    def test_the_stages_build_what_one_run_builds(self):
        self.assertNotIn("packaged", self.run_ok(*self.driver("libraries")))
        self.assertEqual(self.programs(), set())
        self.assertEqual(len(list((self.target / "release").rglob("libfixture_core-*.rlib"))), 1)
        self.assertNotIn("packaged", self.run_ok(*self.driver("link")))
        self.assertEqual(self.programs(), {"vectorcraft", "vectorcraft-cli", "vectorcraft_thumbnail_handler"})
        self.assertEqual(self.run_ok(str(self.target / "release/vectorcraft-cli")), "vectorcraft-cli fixture\n")
        self.assertIn("packaged", self.run_ok(*self.driver("package")))
        self.assertIn("packaged", self.run_ok(*self.driver("link-package")))

    def test_the_stages_replace_the_program_of_an_earlier_build(self):
        self.run_ok(*self.driver("all"))
        source = self.repo / "app/src/main.rs"
        source.write_text('fn main() { println!("edited {}", fixture_core::word()); }\n')
        later = source.stat().st_mtime + 10
        os.utime(source, (later, later))
        self.run_ok(*self.driver("libraries"))
        self.run_ok(*self.driver("link"))
        self.assertEqual(self.run_ok(str(self.target / "release/vectorcraft")), "edited fixture\n")

    def test_the_default_runs_plain_cargo_and_records_no_stage(self):
        self.assertIn("packaged", self.run_ok(*self.driver("all")))
        self.assertEqual(self.programs(), {"vectorcraft", "vectorcraft-cli", "vectorcraft_thumbnail_handler"})
        self.assertFalse((self.target / "packaging-stages").exists())

    def test_a_stage_in_the_wrong_order_is_refused(self):
        self.run_refused("--stage needs all", *self.driver("compile"))
        self.run_refused("--stage link needs a finished --stage libraries", *self.driver("link"))
        self.run_refused("--stage link-package needs a finished --stage libraries", *self.driver("link-package"))
        self.run_ok(*self.driver("libraries"))
        self.run_refused("--stage package needs a finished --stage link", *self.driver("package"))
        self.run_refused("ran for another commit", *self.driver("link", "-p", "vectorcraft"))
        self.run_ok(*self.driver("link"))
        # New library crates need new programs.
        self.run_ok(*self.driver("libraries"))
        self.run_refused("--stage package needs a finished --stage link", *self.driver("package"))

    def test_the_link_stage_refuses_libraries_from_another_commit(self):
        self.run_ok(*self.driver("libraries"))
        self.commit(allow_empty=True)
        self.run_refused("ran for another commit", *self.driver("link"))

    def test_the_package_stage_requires_the_same_fonts_folder(self):
        fonts = self.base / "fonts"
        fonts.mkdir()
        self.env["CRAFT_FONTS_DIR"] = str(fonts)
        self.run_ok(*self.driver("libraries"))
        self.run_ok(*self.driver("link"))
        del self.env["CRAFT_FONTS_DIR"]
        self.run_refused("ran for another commit", *self.driver("package"))
        self.env["CRAFT_FONTS_DIR"] = str(fonts)
        self.assertIn("packaged", self.run_ok(*self.driver("package")))

    def test_the_package_stage_refuses_programs_of_another_build(self):
        self.run_ok(*self.driver("libraries"))
        self.run_ok(*self.driver("link"))
        app = self.target / "release/vectorcraft"
        app.write_bytes(app.read_bytes() + b"other")
        self.run_refused("the programs changed after --stage link", *self.driver("package"))
        app.chmod(0o644)
        self.run_refused("missing or not executable", *self.driver("package"))
        app.unlink()
        self.run_refused("missing or not executable", *self.driver("package"))

    def test_the_link_stage_refuses_to_compile_a_library_again(self):
        self.run_ok(*self.driver("libraries"))
        self.run_ok(*self.driver("link"))
        library = self.repo / "core/src/lib.rs"
        library.write_text(library.read_text() + "// changed\n")
        later = library.stat().st_mtime + 10
        os.utime(library, (later, later))
        self.run_refused("would compile the crate fixture_core again", *self.driver("link"))
        self.run_refused("--stage package needs a finished --stage link", *self.driver("package"))

    def test_a_failed_library_stage_is_not_finished(self):
        (self.repo / "core/src/lib.rs").write_text("pub fn word() {\n")
        self.run_refused("unclosed delimiter", *self.driver("libraries"))
        self.run_refused("--stage link needs a finished --stage libraries", *self.driver("link"))

    def test_an_earlier_rustc_wrapper_still_runs(self):
        log = self.base / "wrapped"
        wrapper = self.base / "wrapper.sh"
        wrapper.write_text(f'#!/bin/sh\necho "$*" >>"{log}"\nexec "$@"\n')
        wrapper.chmod(0o755)
        for variable in ("RUSTC_WRAPPER", "CARGO_BUILD_RUSTC_WRAPPER"):
            with self.subTest(variable=variable):
                self.env[variable] = str(wrapper)
                self.run_ok(*self.driver("libraries"))
                self.assertIn("--crate-name fixture_core", log.read_text())
                self.assertNotIn("--crate-name vectorcraft ", log.read_text())
                self.run_ok(*self.driver("link"))
                self.assertIn("--crate-name vectorcraft ", log.read_text())
                del self.env[variable]
                log.unlink()
                shutil.rmtree(self.target)

    def test_a_stage_without_a_commit_or_an_absolute_target_folder_is_refused(self):
        self.env["CARGO_TARGET_DIR"] = "target"
        self.run_refused("needs an absolute CARGO_TARGET_DIR", *self.driver("libraries"))
        self.env["CARGO_TARGET_DIR"] = str(self.target)
        shutil.rmtree(self.repo / ".git")
        self.run_refused("cannot read the checked-out commit", *self.driver("libraries"))
        self.assertFalse((self.target / "packaging-stages").exists())

    def test_the_wrapper_reads_an_argument_file(self):
        """Cargo passes a long command line as `@file`, with one argument per line."""
        wrapper, compiled = self.base / "stage-rustc", self.base / "compiled"
        self.run_ok("rustc", "--edition", "2024", "-o", str(wrapper), "packaging/stage-rustc.rs")
        rustc = self.base / "rustc.sh"
        rustc.write_text(f'#!/bin/sh\necho "$*" >"{compiled}"\n')
        rustc.chmod(0o755)
        self.env |= {"VECTORCRAFT_STAGE": "libraries", "CARGO_CRATE_NAME": "vectorcraft", "CARGO_PRIMARY_PACKAGE": "1"}
        arguments = self.base / "arguments"
        self.run_refused("cannot read the argument file", str(wrapper), str(rustc), f"@{arguments}")
        arguments.write_text("--crate-name\nvectorcraft\n--crate-type\nbin\n")
        self.run_ok(str(wrapper), str(rustc), f"@{arguments}")
        self.assertFalse(compiled.exists(), "the libraries stage compiled a program")
        arguments.write_text("--crate-name\nvectorcraft\n--crate-type\nlib\n")
        self.run_ok(str(wrapper), str(rustc), f"@{arguments}")
        self.assertEqual(compiled.read_text(), f"@{arguments}\n")
        compiled.unlink()
        self.env["VECTORCRAFT_STAGE"] = "other"
        self.run_refused("VECTORCRAFT_STAGE must be libraries or link", str(wrapper), str(rustc), f"@{arguments}")
        self.assertFalse(compiled.exists())
        self.env["VECTORCRAFT_STAGE"] = "libraries"
        self.run_refused("cannot run", str(wrapper), str(self.base / "missing"), f"@{arguments}")
        self.run_refused("cargo passed no rustc", str(wrapper))


class PackagingScripts(Fixture):
    def nightly(self):
        """The environment of a prepared nightly run of the fixture's commit."""
        commit = self.run_ok("git", "rev-parse", "HEAD").strip()
        version = f"{VERSION}-nightly.{DATE.replace('-', '')}.17.1.g{commit[:12]}"
        self.env |= {"VECTORCRAFT_BUILD_CHANNEL": "nightly-v1", "VECTORCRAFT_VERSION": version, "VECTORCRAFT_BUILD_SHA": commit}

    def outputs(self):
        return sorted(path.name for path in self.dist.iterdir()) if self.dist.exists() else []

    def test_nightly_archive(self):
        machine = platform.machine()
        if platform.system() == "Darwin":
            script, arch = "packaging/macos/nightly.sh", {"arm64": "aarch64"}.get(machine, machine)
        elif (platform.system(), machine) == ("Linux", "x86_64"):
            script, arch = "packaging/linux/nightly.sh", machine
        else:
            self.skipTest("no nightly archive for this machine")
        self.nightly()
        for stage in ("other", ""):
            self.run_refused("--stage needs all", "bash", script, "--arch", arch, "--stage", stage)
        self.run_refused("--stage package needs a finished --stage link", "bash", script, "--arch", arch, "--stage", "package")
        for stage in ("libraries", "link"):
            self.run_ok("bash", script, "--arch", arch, "--stage", stage)
            self.assertEqual(self.outputs(), [])
        for arguments in (("--stage", "package"), ("--stage", "link-package"), ()):
            with self.subTest(arguments=arguments):
                self.run_ok("bash", script, "--arch", arch, *arguments)
                self.assertEqual(len(self.outputs()), 1)
                shutil.rmtree(self.dist)

    def test_skip_build_and_stage_are_refused_together(self):
        for script in ("packaging/linux/package.sh", "packaging/macos/package.sh"):
            with self.subTest(script=script):
                self.run_refused("cannot be used together", "bash", script, "--skip-build", "--stage", "package")
                self.run_refused("--stage needs all", "bash", script, "--stage")

    def test_linux_package(self):
        if platform.system() != "Linux":
            self.skipTest("package.sh for Linux needs GNU tools")
        self.nightly()
        script = ("bash", "packaging/linux/package.sh", "--formats", "tar")
        for stage in ("libraries", "link"):
            self.run_ok(*script, "--stage", stage)
            self.assertEqual(self.outputs(), [])
        for arguments in (("--stage", "package"), ("--stage", "link-package"), ()):
            with self.subTest(arguments=arguments):
                self.run_ok(*script, *arguments)
                self.assertEqual(len(self.outputs()), 1)
                with tarfile.open(self.dist / self.outputs()[0]) as archive:
                    programs = {Path(name).name for name in archive.getnames() if Path(name).parent.name == "bin"}
                self.assertEqual(programs, {"vectorcraft", "vectorcraft-bin", "vectorcraft-cli"})
                shutil.rmtree(self.dist)

    def test_linux_packages_ask_for_the_libraries_the_app_loads(self):
        if platform.system() != "Linux":
            self.skipTest("package.sh for Linux needs GNU tools")
        self.nightly()
        # A stand-in for nfpm: the package is the configuration it was given.
        tools = self.base / "tools"
        tools.mkdir()
        (tools / "nfpm").write_text(
            '#!/bin/sh\nset -eu\nwhile [ $# -gt 0 ]; do\n  case "$1" in -f) config=$2 ;; -t) target=$2 ;; esac\n  shift\ndone\ncp "$config" "$target"\n'
        )
        (tools / "nfpm").chmod(0o755)
        self.env["PATH"] = f"{tools}{os.pathsep}{self.env['PATH']}"
        script = ("bash", "packaging/linux/package.sh", "--formats", "deb rpm")
        cases = (
            ("x86_64", None, "2.35"),
            ("aarch64", None, "2.35"),
            ("riscv64", None, "2.39"),
            ("x86_64", "2.39", "2.39"),
        )
        for arch, floor, asked in cases:
            with self.subTest(arch=arch, floor=floor):
                self.env["CROSS_ARCH"] = arch
                if floor is None:
                    self.env.pop("GLIBC_FLOOR", None)
                else:
                    self.env["GLIBC_FLOOR"] = floor
                self.run_ok(*script)
                needs = {
                    ".deb": (f"libc6 (>= {asked})", "libxkbcommon-x11-0"),
                    ".rpm": (f"libc.so.6(GLIBC_{asked})(64bit)", "libm.so.6(GLIBC_2.35)(64bit)", "libxkbcommon-x11.so.0()(64bit)"),
                }
                self.assertEqual([Path(name).suffix for name in self.outputs()], sorted(needs))
                for name in self.outputs():
                    kind = Path(name).suffix
                    configuration = (self.dist / name).read_text()
                    self.assertNotIn("${GLIBC_FLOOR}", configuration)
                    own = configuration.partition(f"\n  {kind[1:]}:\n")[2]
                    depends = own.partition("    depends:\n")[2].partition("    recommends:\n")[0].splitlines()
                    for need in needs[kind]:
                        self.assertIn(f"      - {need}", depends)
                shutil.rmtree(self.dist)
        for arch, floor, accepted in (
            ("x86_64", "2.37", "2.35 or 2.39"),
            ("x86_64", "", "2.35 or 2.39"),
            ("riscv64", "2.35", "2.39"),
        ):
            with self.subTest(arch=arch, floor=floor):
                self.env["CROSS_ARCH"] = arch
                self.env["GLIBC_FLOOR"] = floor
                done = self.run_command(*script)
                self.assertEqual(done.returncode, 2, done.stdout)
                self.assertIn(f"GLIBC_FLOOR must be {accepted} for {arch}", done.stdout)

    def test_the_freebsd_archive_holds_the_files_of_the_desktop(self):
        # The font folder is xtask's work, which this stand-in leaves out.
        xtask = self.repo / "xtask"
        (xtask / "src").mkdir(parents=True)
        (xtask / "Cargo.toml").write_text('[package]\nname = "xtask"\nversion = "1.2.3"\nedition = "2021"\n')
        (xtask / "src/main.rs").write_text("fn main() {}\n")
        manifest = self.repo / "Cargo.toml"
        manifest.write_text(manifest.read_text().replace('"handler"]', '"handler", "xtask"]'))
        self.run_ok("cargo", "generate-lockfile", "--offline")
        release = self.target / "release"
        release.mkdir(parents=True)
        for name in ("vectorcraft", "vectorcraft-cli"):
            (release / name).write_text("#!/bin/sh\n")
            (release / name).chmod(0o755)
        self.run_ok("bash", "packaging/freebsd/package.sh", "--skip-build")
        self.assertEqual(len(self.outputs()), 1)
        with tarfile.open(self.dist / self.outputs()[0]) as archive:
            files = {name.partition("/")[2]: archive.extractfile(name).read() for name in archive.getnames() if archive.getmember(name).isfile()}
        app = "ai.storyteller.vectorcraft"
        for path in (f"share/applications/{app}.desktop", f"share/mime/packages/{app}.xml", f"share/metainfo/{app}.metainfo.xml"):
            self.assertIn(path, files)
        entry = (ROOT / f"packaging/linux/{app}.thumbnailer").read_bytes()
        self.assertEqual(files.get(f"share/thumbnailers/{app}.thumbnailer"), entry)

    def test_macos_package_builds_in_stages(self):
        if platform.system() != "Darwin":
            self.skipTest("package.sh for macOS needs macOS")
        ql = self.repo / "ql"
        (ql / "src/bin").mkdir(parents=True)
        (ql / "Cargo.toml").write_text(
            '[package]\nname = "vectorcraft-ql"\nversion = "1.2.3"\nedition = "2021"\n\n'
            '[[bin]]\nname = "vectorcraft-ql-thumbnail"\npath = "src/bin/thumbnail.rs"\n\n[[bin]]\nname = "vectorcraft-ql-preview"\npath = "src/bin/preview.rs"\n'
        )
        (ql / "src/lib.rs").write_text("")
        for name in ("thumbnail", "preview"):
            (ql / f"src/bin/{name}.rs").write_text("fn main() {}\n")
        manifest = self.repo / "Cargo.toml"
        manifest.write_text(manifest.read_text().replace('"handler"]', '"handler", "ql"]'))
        self.run_ok("cargo", "generate-lockfile", "--offline")
        self.commit()
        arch = {"arm64": "aarch64"}.get(platform.machine(), platform.machine())
        script = ("bash", "packaging/macos/package.sh", "--arch", arch)
        release = self.target / f"{arch}-apple-darwin/release"
        self.run_ok(*script, "--stage", "libraries")
        self.assertFalse((release / "vectorcraft-ql-preview").exists())
        self.run_ok(*script, "--stage", "link")
        for name in ("vectorcraft", "vectorcraft-cli", "vectorcraft-ql-thumbnail", "vectorcraft-ql-preview"):
            self.assertTrue((release / name).is_file(), name)
        self.assertEqual(self.outputs(), [])


if __name__ == "__main__":
    unittest.main()
