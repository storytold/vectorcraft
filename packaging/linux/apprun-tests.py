#!/usr/bin/env python3
"""Synthetic AppRun tests: the AppImage starts the bundled CLI for `--cli` or a `vectorcraft-cli`
symlink, and the GUI otherwise.

No build and no AppImage: recorder scripts stand in for `usr/bin/vectorcraft` and
`usr/bin/vectorcraft-cli`, so the argv, environment, streams and exit status AppRun passes are
read directly. ARGV0 is set the way the AppImage runtime sets it.
"""
import subprocess
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
APPRUN = HERE / "AppRun"
NIGHTLY_LAUNCHER = HERE / "nightly-launch.sh"

RECORDER = """#!/bin/sh
printf '%s config=<%s>\\n' "{role}" "${{VECTORCRAFT_CONFIG_DIR-unset}}"
for arg in "$@"; do
  printf '<%s>\\n' "$arg"
done
"""

# The CLI stand-in also relaunches AppRun, echoes stdin, writes to stderr and exits with a chosen status.
CLI_RECORDER = """#!/bin/sh
case "${1:-}" in
  --start-gui)
    shift
    exec "$TEST_APPRUN" "$@"
  ;;
  --echo-stdin)
    IFS= read -r line
    printf '%s\\n' "$line"
    printf 'cli stderr\\n' >&2
    exit 0
    ;;
  --exit-37) exit 37 ;;
esac
""" + RECORDER.split("\n", 1)[1].format(role="cli")


class AppRun(unittest.TestCase):
    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory()
        self.addCleanup(self.scratch.cleanup)
        self.root = Path(self.scratch.name).resolve()
        self.home = self.root / "home with space"
        self.home.mkdir()
        self.env = {"HOME": str(self.home), "PATH": "/usr/bin:/bin"}
        self.nightly_profile = f"{self.home}/.local/share/vectorcraft-nightly"

    def appdir(self, nightly=False, cli=True):
        """A synthetic AppDir laid out as package.sh lays it out."""
        appdir = self.root / ("Nightly.AppDir" if nightly else "VectorCraft test.AppDir")
        bin_dir = appdir / "usr/bin"
        bin_dir.mkdir(parents=True)
        (appdir / "AppRun").write_bytes(APPRUN.read_bytes())
        if nightly:
            (bin_dir / "vectorcraft").write_bytes(NIGHTLY_LAUNCHER.read_bytes())
            (bin_dir / "vectorcraft-bin").write_text(RECORDER.format(role="gui"), encoding="utf-8")
        else:
            (bin_dir / "vectorcraft").write_text(RECORDER.format(role="gui"), encoding="utf-8")
        if cli:
            (bin_dir / "vectorcraft-cli").write_text(CLI_RECORDER, encoding="utf-8")
        for program in [appdir / "AppRun", *bin_dir.iterdir()]:
            program.chmod(0o755)
        return appdir / "AppRun"

    def run_apprun(self, apprun, *args, env=None, stdin=None):
        return subprocess.run(
            [str(apprun), *args],
            cwd=str(self.root),
            env=self.env if env is None else env,
            input=stdin,
            capture_output=True,
            text=True,
            timeout=30,
        )

    def lines(self, apprun, *args, env=None):
        result = self.run_apprun(apprun, *args, env=env)
        self.assertEqual(result.returncode, 0, f"{list(args)}: {result.stderr}")
        return result.stdout.splitlines()

    def test_a_leading_cli_starts_the_cli_with_the_rest_of_the_arguments(self):
        apprun = self.appdir()
        (self.root / "a.pdf").touch()
        self.assertEqual(
            self.lines(apprun, "--cli", "run", "--in", "drawing with spaces.vectorcraft", "", "*.pdf"),
            ["cli config=<unset>", "<run>", "<--in>", "<drawing with spaces.vectorcraft>", "<>", "<*.pdf>"],
        )
        self.assertEqual(self.lines(apprun, "--cli"), ["cli config=<unset>"])
        # Only the first --cli is the selector; a second one is the CLI's own argument.
        self.assertEqual(self.lines(apprun, "--cli", "--cli"), ["cli config=<unset>", "<--cli>"])

    def test_without_the_selector_the_gui_gets_every_argument(self):
        apprun = self.appdir()
        self.assertEqual(self.lines(apprun), ["gui config=<unset>"])
        self.assertEqual(
            self.lines(apprun, "drawing with spaces.svg", "--cli"),
            ["gui config=<unset>", "<drawing with spaces.svg>", "<--cli>"],
        )
        self.assertEqual(self.lines(apprun, "--version"), ["gui config=<unset>", "<--version>"])

    def test_a_vectorcraft_cli_symlink_starts_the_cli(self):
        apprun = self.appdir()
        for argv0 in ("vectorcraft-cli", "./vectorcraft-cli", f"{self.root}/bin with space/vectorcraft-cli"):
            with self.subTest(argv0=argv0):
                self.assertEqual(
                    self.lines(apprun, "mcp", env=dict(self.env, ARGV0=argv0)),
                    ["cli config=<unset>", "<mcp>"],
                )
        # The selector is still removed when the symlink already chose the CLI.
        self.assertEqual(
            self.lines(apprun, "--cli", "--version", env=dict(self.env, ARGV0="vectorcraft-cli")),
            ["cli config=<unset>", "<--version>"],
        )

    def test_other_names_start_the_gui(self):
        apprun = self.appdir()
        for argv0 in ("vectorcraft-1.0-linux-x86_64.AppImage", "my-vectorcraft-cli", "vectorcraft-cli.AppImage"):
            with self.subTest(argv0=argv0):
                self.assertEqual(
                    self.lines(apprun, "mcp", env=dict(self.env, ARGV0=argv0)),
                    ["gui config=<unset>", "<mcp>"],
                )

    def test_the_cli_keeps_stdin_stdout_stderr_and_its_exit_status(self):
        apprun = self.appdir()
        request = '{"jsonrpc":"2.0","id":1,"method":"initialize"}'
        result = self.run_apprun(apprun, "--cli", "--echo-stdin", stdin=request + "\n")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, request + "\n")
        self.assertEqual(result.stderr, "cli stderr\n")
        self.assertEqual(self.run_apprun(apprun, "--cli", "--exit-37").returncode, 37)
        self.assertEqual(
            self.run_apprun(apprun, "--exit-37", env=dict(self.env, ARGV0="vectorcraft-cli")).returncode, 37
        )

    def test_a_missing_or_non_executable_cli_fails_rather_than_starting_the_gui(self):
        apprun = self.appdir(cli=False)
        cli = apprun.parent / "usr/bin/vectorcraft-cli"
        for mode in (None, 0o644):
            if mode is not None:
                cli.write_text(CLI_RECORDER, encoding="utf-8")
                cli.chmod(mode)
            for args, env in (
                (("--cli", "--version"), self.env),
                (("--version",), dict(self.env, ARGV0="vectorcraft-cli")),
            ):
                with self.subTest(mode=mode, args=args):
                    result = self.run_apprun(apprun, *args, env=env)
                    self.assertEqual(result.returncode, 2)
                    self.assertEqual(result.stdout, "")
                    self.assertIn("command-line tool is missing", result.stderr)

    def test_a_nightly_cli_uses_the_nightly_profile_folder(self):
        apprun = self.appdir(nightly=True)
        self.assertEqual(self.lines(apprun, "--cli", "mcp"), [f"cli config=<{self.nightly_profile}>", "<mcp>"])
        self.assertEqual(
            self.lines(apprun, "mcp", env=dict(self.env, ARGV0="vectorcraft-cli")),
            [f"cli config=<{self.nightly_profile}>", "<mcp>"],
        )
        self.assertEqual(
            self.lines(apprun, "--cli", "info", env=dict(self.env, XDG_DATA_HOME="")),
            [f"cli config=<{self.nightly_profile}>", "<info>"],
        )
        xdg = f"{self.root}/xdg with space"
        chosen = f"{self.root}/chosen config"
        without_home = dict(self.env)
        del without_home["HOME"]
        for env in (self.env, without_home):
            with self.subTest(home_present="HOME" in env):
                self.assertEqual(
                    self.lines(apprun, "--cli", "info", env=dict(env, XDG_DATA_HOME=xdg)),
                    [f"cli config=<{xdg}/vectorcraft-nightly>", "<info>"],
                )
                # A folder the caller chose wins, even an empty one.
                self.assertEqual(
                    self.lines(apprun, "--cli", env=dict(env, VECTORCRAFT_CONFIG_DIR=chosen)),
                    [f"cli config=<{chosen}>"],
                )
                self.assertEqual(self.lines(apprun, "--cli", env=dict(env, VECTORCRAFT_CONFIG_DIR="")), ["cli config=<>"])
        self.assertFalse(Path(self.nightly_profile).exists(), "AppRun creates no folder of its own")

    def test_a_nightly_cli_uses_the_nightly_profile_even_if_the_gui_is_non_executable(self):
        apprun = self.appdir(nightly=True)
        (apprun.parent / "usr/bin/vectorcraft-bin").chmod(0o644)
        self.assertEqual(self.lines(apprun, "--cli"), [f"cli config=<{self.nightly_profile}>"])

    def test_a_nightly_cli_without_a_home_is_refused_rather_than_using_the_stable_folder(self):
        apprun = self.appdir(nightly=True)
        result = subprocess.run([str(apprun), "--cli", "mcp"], cwd=str(self.root), env={"PATH": "/usr/bin:/bin"},
                                capture_output=True, text=True, timeout=30)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")
        self.assertIn("HOME", result.stderr)
        # The stable CLI has no Nightly folder to work out, so it starts.
        result = subprocess.run([str(self.appdir()), "--cli", "mcp"], cwd=str(self.root), env={"PATH": "/usr/bin:/bin"},
                                capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines(), ["cli config=<unset>", "<mcp>"])

    def test_apprun_finds_the_appdir_without_tools_from_path(self):
        apprun = self.appdir()
        for args in ((), ("--cli", "info")):
            with self.subTest(args=args):
                result = subprocess.run(["/bin/sh", "-c", 'PATH=; exec "$0" "$@"', str(apprun), *args],
                                        cwd=str(self.root), env=self.env, capture_output=True, text=True, timeout=30)
                self.assertEqual(result.returncode, 0, result.stderr)
                role = "cli" if args else "gui"
                self.assertEqual(result.stdout.splitlines(), [f"{role} config=<unset>", *[f"<{a}>" for a in args[1:]]])

    def test_apprun_started_from_path_looks_beside_itself(self):
        apprun = self.appdir()
        environment = dict(self.env, PATH=f"{apprun.parent}:/usr/bin:/bin")
        # bash looks a script operand up on PATH and passes the bare name as $0 (dash does not look).
        result = subprocess.run(["bash", "AppRun", "--cli", "info"], cwd=str(self.home), env=environment,
                                capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines(), ["cli config=<unset>", "<info>"])

    def test_a_nightly_gui_still_starts_through_the_nightly_launcher(self):
        apprun = self.appdir(nightly=True)
        self.assertEqual(
            self.lines(apprun, "drawing.svg"),
            ["gui config=<unset>", "<--launch-profile>", "<nightly-v1>", "<--profile-root>",
             f"<{self.nightly_profile}>", "<-->", "<drawing.svg>"],
        )
        self.assertEqual(self.lines(apprun, "--version"), ["gui config=<unset>", "<--version>"])

    def test_a_nightly_cli_can_start_the_gui_without_leaking_its_profile_override(self):
        apprun = self.appdir(nightly=True)
        env = dict(self.env, TEST_APPRUN=str(apprun))
        self.assertEqual(
            self.lines(apprun, "--cli", "--start-gui", "drawing.svg", env=env),
            ["gui config=<unset>", "<--launch-profile>", "<nightly-v1>", "<--profile-root>",
             f"<{self.nightly_profile}>", "<-->", "<drawing.svg>"],
        )

    def test_a_nightly_cli_preserves_the_callers_override_when_starting_the_gui(self):
        apprun = self.appdir(nightly=True)
        chosen = f"{self.root}/chosen config"
        env = dict(self.env, TEST_APPRUN=str(apprun), VECTORCRAFT_CONFIG_DIR=chosen)
        self.assertEqual(
            self.lines(apprun, "--cli", "--start-gui", "--version", env=env),
            [f"gui config=<{chosen}>", "<--version>"],
        )

    def test_a_stable_cli_preserves_the_config_environment_when_starting_the_gui(self):
        apprun = self.appdir()
        env = dict(self.env, TEST_APPRUN=str(apprun))
        chosen = f"{self.root}/chosen config"
        self.assertEqual(
            self.lines(apprun, "--cli", "--start-gui", "drawing.svg", env=env),
            ["gui config=<unset>", "<drawing.svg>"],
        )
        self.assertEqual(
            self.lines(apprun, "--cli", "--start-gui", "drawing.svg", env=dict(env, VECTORCRAFT_CONFIG_DIR=chosen)),
            [f"gui config=<{chosen}>", "<drawing.svg>"],
        )


if __name__ == "__main__":
    unittest.main(verbosity=2)
