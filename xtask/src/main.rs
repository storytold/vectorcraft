//! Workspace tooling: `cargo xtask <command>`.
//!
//! Pure Rust (std + serde_json). External tools (`cargo`, `curl`, `tar`) are
//! invoked through `std::process::Command`.

mod affinity_corpus;
mod assets;
mod brands;
mod bundle;
mod cache_units;
mod changed;
mod cursors;
mod doc_tests;
mod font_folder;
mod gate_groups;
mod grant_sites;
mod ico;
mod layers;
mod pdf_deps;
mod pngsuite;
mod reader_growth;
mod rustc_lock;
mod script_corpus;
mod sha256;
mod shards;
mod stats;
mod test262;
mod test_crates;
mod test_lint;
mod test_report;
mod test_seed;
mod test_times;
mod time_limit;
mod ui_commands;
mod version;
mod web_fonts;
mod whats_new;

use std::io::{BufRead, BufReader, IsTerminal};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use gate_groups::Selection;

const USAGE: &str = "\
usage: cargo xtask <command>

commands:
  assets          check that every icon/image/font/asset is attributed in ASSETS.md
  brands          check that user-visible text (labels, params docs, MCP, docs, packaging) names no other vendor's products
  cursors         warn about Cursor values with no entry in crates/tools/src/cursors.toml (never fails)
  grant-sites     check that only the listed shipped code makes a plug-in grant token or records a grant
  test-lint [--base <rev>] [--all]
                  weak tests in the lines changed since the base: fail on self-compares, reasonless
                  #[ignore], sleeps, reads of Rust source and tests no CI target runs; list only
                  is_ok/is_some checks, unguarded .all(), no assertion, early returns, unset env
                  gates, constant echoes, exact pixels... (xtask/src/test_lint.rs); --all lists every hit
                  by crate and never fails
  command-params  check the params texts of the engine's commands: fail on a parameter that a command's
                  code reads, or a test gives it, and its text does not list, on a parameter that a
                  command needs and a test leaves out, on an id that a test runs and no command has,
                  and on a params text that cannot be read
  catalog-rows    check the language catalogs for the rows that tests need: fail on a string in a list such as
                  UI_STRINGS that a catalog has no row for (xtask/src/test_lint/catalog_rows.rs), and on a message
                  that a test expects of a crate and no string there gives (xtask/src/test_lint/listed_messages.rs)
  icons           check the icons of the command buttons a toolbar can hold, the panels, the effects and the option
                  buttons: fail on a button without one, on an icon that is missing, unused or shared, and on a
                  drawing in assets/icons that is too small or larger than its box (xtask/src/test_lint/icons.rs)
  script-tests    the tests of the Python scripts in .github/scripts; needs Python 3.10 or newer, and ci leaves the
                  step out on a computer without it
  i18n-report     list the strings each language's catalog lacks, shown in English (fails only on a
                  broken scan; ci runs it too)
  ui-commands     regenerate crates/mcp/src/ui_catalog.rs from desktop UI_COMMANDS; --check fails on drift
  pdf-deps        verify immutable shared PDF writer, patched Krilla, usvg and jxl-oxide sources
  layers         enforce the crate dependency layering (plan/architecture.md §3), and that the engine's and the
                  interface's test crates build their dependencies with the features the two crates' own tests do
  wasm            cargo clippy --target wasm32-unknown-unknown for the wasm-safe crates, the web app and its plug-in worker;
                  a lint warning in a workspace crate fails it. Before that it checks that the web app, the worker
                  and the web panels select the browser's random source, and that the engine without its default
                  features does not
  test            the workspace tests (cargo nextest when installed, else cargo test), then the doctests
  ci              fmt --check, clippy -D warnings, test, doctests, no-bundled-fonts, no-bundled-fonts-tests, font-folder-tests, pdf-deps, assets, brands, grant-sites, cursors (warnings only), test-lint, command-params, catalog-rows, icons, script-tests, ui-commands --check, layers, wasm (stops at first failure)
  ci group <group> [build | tests | clean]
                  build and run the tests and the doctests of one group of xtask/src/gate_groups.rs,
                  as ci.yml's job for it does, with the features `cargo test --workspace` gives them;
                  `build` only builds the tests, and `tests` runs them after that; with
                  CRAFT_CACHE_UNITS set, appends Cargo's JSON messages for the build to that file,
                  and `clean` deletes the integration test executables the cache does not keep
  ci changed <commit> [list]
                  build and run the tests and the doctests of the crates that own a file changed since
                  the branch left <commit>, or that declare a read of one, without the crates that
                  depend on them (xtask/src/changed.rs); a change too large for that runs nothing and
                  says so; `list` only prints the crates
  ci shard        shard $GATE_SHARD of $GATE_SHARDS of ci's tests (xtask/src/shards.rs): from the
                  nextest archive in $NEXTEST_ARCHIVE_FILE when set, otherwise it builds them and
                  also runs the doctests of its crates. Adds the times that nextest reports for its
                  tests, without those of the doctests, to the file $GATE_TEST_TIMES when set
  ci archive      build the tests of shard $GATE_SHARD of $GATE_SHARDS for x86_64-pc-windows-msvc and
                  write them to the nextest archive $NEXTEST_ARCHIVE_FILE, with the features
                  `cargo test --workspace` gives them. The compiler and the linker for that target
                  must be set up
  ci libraries <minutes>
                  build the desktop app's tests for x86_64-pc-windows-msvc, as `ci archive` does, and
                  with them the libraries that the shards share. After <minutes> no further compile
                  of a crate starts (build scripts still run). The command succeeds with what is
                  built, and the same command in a later job builds the rest
  ci font-tests   the tests built without the bundled fonts (no-bundled-fonts-tests) and the text
                  library, CLI and PDF tests for the font folder (font-folder-tests); skips both
                  when $GATE_TESTS is none, or is some and the pull request touches no fonts code
  ci checks       the ci steps other than the tests, the doctests, the i18n report,
                  no-bundled-fonts-tests and font-folder-tests
  shards          list the crates each shard and each group tests; fails when a member is in no
                  shard or group or in two, or builds with other features there than in the whole
                  workspace, and when ci.yml does not run every group
  corpus [--download | --affinity | --scripts]
                  show where test corpora live; --download fetches PngSuite into corpus/pngsuite,
                  --affinity the pinned public Affinity documents into corpus/affinity, --scripts
                  the pinned public scripts of xtask/script-corpus.txt into corpus/scripts
  bundle          build dist/VectorCraft.app (macOS) with assets/app-icon/vectorcraft.icns
  font-folder [--packaged] <dest> [<program>...]
                  write the font folder desktop packages install beside the program into <dest>:
                  the assets/fonts faces other than Source Sans 3 Regular, and the faces of the
                  CRAFT_FONTS_DIR checkout with their licenses. It fails before moving any
                  file into <dest> when a <program> was built for a different font folder.
                  --packaged requires at least one <program>. Each must be built with
                  VECTORCRAFT_PACKAGED=1 or with VECTORCRAFT_PACKAGED unset and a nonempty
                  VECTORCRAFT_BUILD_SHA
  ico <out.ico> <png>...
                  pack PNGs into a Windows .ico (used by packaging/icons.sh)
  reader-growth [<words in a case's name>]
                  read files of repeated parts with every file reader in release mode, each at two
                  sizes, one with four times the parts of the other; fails when the larger file
                  takes more than 8 times as long or asks for more than 8 times the memory, what
                  a file of one part takes left out. It also fails if the larger file holds more
                  than its case allows or is refused for a reason the case doesn't name.
                  A larger file that takes under 100 ms is too quick to compare times
                  (not part of ci: it compares times)
  scripts --pass-rate [--report <path>]
                  run each script in corpus/scripts headless in a process of its own and report how
                  many pass, as JSON (default target/script-corpus/report-<time>-<pid>.json, a new
                  file); script failures never fail it, and without the corpus it skips
  stats [--exact] count tests and lines per crate (--exact: ask the test harness via `-- --list`)
  test262 [--update]
                  fetch the pinned ECMAScript conformance suite into corpus/test262 (sha256
                  verified), parse its ES5 subset with vectorcraft-js and run the ES5 language
                  and built-in tests its interpreter supports and the String, Number, RegExp
                  and Date built-ins tests, printing the counts, and fail when other numbers of
                  runs fail than xtask/test262-failures.txt has (--update writes that file); then
                  fetch json2.js into corpus/json2 (sha256 verified) and run it
  web-fonts       copy the craft-fonts faces in crates/text/web-fonts.txt into the web site, each
                  at fonts/<sha16>/<file> with its license (the Trunk post_build hook; a no-op
                  without CRAFT_FONTS_DIR)
  version [set X.Y.Z[-pre]]
                  print the workspace version, or write it to Cargo.toml and Cargo.lock
  version release <file> [X.Y.Z[-pre]]
                  print the version a release gets: the one given, a workspace version without -dev as
                  it is, and otherwise the minor version after the newest release. Fail when it is
                  published. <file> has a line for each release: the tag, whether it is a draft and
                  whether it is a pre-release (true or false), with tabs between them
  version next <file>
                  print the version main has after the newest release: the next minor version with
                  -dev. <file> has the tag of one published release a line
  version set next <file>
                  set that version, unless the workspace has it or a higher one
  version check <file>
                  fail unless the version is higher than the newest release in <file>
  whats-new [--dry-run | --version X.Y.Z[-pre]]
                  fail when the entries of What's New are not for the release of the workspace
                  version (0.4.0 for 0.4.0-dev), or of --version, when there are none, or when one has
                  no picture. --dry-run takes entries for a release before a -dev version
  whats-new uncovered <file>
                  list the pull requests in <file>, one [number, \"title\"] a line, that no entry
                  covers, as Markdown
";

fn main() -> ExitCode {
    if let Some(lock) = std::env::var_os(rustc_lock::LOCK_ENV).filter(|l| !l.is_empty()) {
        return rustc_lock::wrap(Path::new(&lock), &std::env::args_os().skip(1).collect::<Vec<_>>());
    }
    if let Err(e) = check_manifest_dir(&manifest_dir()) {
        eprintln!("error: {e}");
        return ExitCode::FAILURE;
    }
    let args: Vec<String> = match std::env::args_os().skip(1).map(std::ffi::OsString::into_string).collect() {
        Ok(args) => args,
        Err(arg) => {
            eprintln!("error: the argument {} is not Unicode", arg.display());
            return ExitCode::FAILURE;
        }
    };
    let rest: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
    let result = match args.first().map(String::as_str) {
        Some("assets") => assets::run(&root()),
        Some("brands") => brands::run(&root()),
        Some("cursors") => cursors::run(&root()),
        Some("grant-sites") => grant_sites::run(&root()),
        Some("test-lint") => test_lint::run(&root(), &rest),
        Some("command-params") => test_lint::command_reads::run(&root()),
        Some("catalog-rows") => test_lint::catalog_rows::run(&root()),
        Some("icons") => test_lint::icons::run(&root()),
        Some("script-tests") => cmd_script_tests(),
        Some("i18n-report") => cmd_i18n_report(),
        Some("ui-commands") => ui_commands::run(&root(), rest.contains(&"--check")),
        Some("layers") => cmd_layers(),
        Some("pdf-deps") => pdf_deps::run(&root()),
        Some("wasm") => cmd_wasm(),
        Some("test") => cmd_test().and_then(|()| cmd_doctests()),
        Some("ci") => ci_subcommand(&rest),
        Some("shards") => shards::run(Some(shards::WINDOWS_TARGET)).and_then(|_| gate_groups::run()),
        Some("corpus") => cmd_corpus_args(&rest),
        Some("reader-growth") => reader_growth::run(&rest),
        Some("scripts") => script_corpus::scripts(&rest),
        Some("bundle") => bundle::run(&root()),
        Some("font-folder") => font_folder::run(&root(), &rest),
        Some("ico") => ico::run(&rest),
        Some("version") => version::run(&root(), &rest),
        Some("whats-new") => whats_new::run(&root(), &rest),
        Some("stats") => stats::run(&root(), rest.contains(&"--exact")),
        Some("test262") => test262::run_suite(&rest),
        Some("web-fonts") => web_fonts::run(&root()),
        Some("-h" | "--help" | "help") | None => {
            print!("{USAGE}");
            Ok(())
        }
        Some(other) => Err(format!("unknown command `{other}`\n\n{USAGE}")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Workspace root (parent of the xtask crate). `cargo xtask`, nextest and the test jobs of
/// windows-tests.yml name xtask's folder in `CARGO_MANIFEST_DIR`. Without the variable it is the folder
/// xtask was compiled in, which is on another machine for those test jobs.
pub fn root() -> PathBuf {
    root_of(manifest_dir())
}

/// xtask's own folder, as [`root`] takes it from the environment.
fn manifest_dir() -> PathBuf {
    std::env::var_os("CARGO_MANIFEST_DIR").map_or_else(|| env!("CARGO_MANIFEST_DIR").into(), PathBuf::from)
}

/// Fails unless `manifest` is the full path of a folder named `xtask` that holds a Cargo.toml.
fn check_manifest_dir(manifest: &Path) -> Result<(), String> {
    if manifest.is_absolute() && manifest.ends_with("xtask") && manifest.join("Cargo.toml").is_file() {
        Ok(())
    } else {
        Err(format!("CARGO_MANIFEST_DIR must be the full path of a checkout's xtask folder, not {manifest:?}"))
    }
}

/// Removes the final component from the path to xtask's folder.
fn root_of(mut manifest: PathBuf) -> PathBuf {
    manifest.pop();
    manifest
}

/// Tracked and untracked (not ignored) files that exist, relative to `root`.
pub fn repo_files(root: &Path) -> Result<Vec<String>, String> {
    let out = Command::new("git")
        .current_dir(root)
        .args(["ls-files", "-z", "--cached", "--others", "--exclude-standard"])
        .output()
        .map_err(|e| format!("git ls-files: {e}"))?;
    if !out.status.success() {
        return Err(format!("git ls-files failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).split('\0').filter(|l| !l.is_empty() && root.join(l).exists()).map(str::to_owned).collect())
}

/// A `cargo` command (the one running xtask, else `cargo` on the PATH) run in the workspace root,
/// with the property tests' seed of a scheduled run ([`test_seed::set`]).
pub fn cargo() -> Command {
    let mut c = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    c.current_dir(root());
    test_seed::set(&mut c);
    c
}

/// Prints `what`, with the seed `cmd` has, and runs `cmd`, which must exit successfully.
fn run(mut cmd: Command, what: &str) -> Result<(), String> {
    let what = test_seed::shown(&cmd, what);
    eprintln!("$ {what}");
    let status = cmd.status().map_err(|e| format!("{what}: failed to spawn: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("{what}: exited with {status}")) }
}

/// [`run`] for a lint command, which also fails when Cargo prints a warning of its own
/// ([`cargo_warning`]). `-D warnings` is for rustc and Clippy: Cargo still exits successfully.
fn run_lint(mut cmd: Command, what: &str) -> Result<(), String> {
    eprintln!("$ {what}");
    if std::io::stderr().is_terminal() {
        cmd.env("CARGO_TERM_COLOR", "always");
    }
    let failed = |e: std::io::Error| format!("{what}: {e}");
    let mut child = cmd.stderr(Stdio::piped()).spawn().map_err(|e| format!("{what}: failed to spawn: {e}"))?;
    let workspace = root();
    let workspace = workspace.to_string_lossy();
    let mut warnings = Vec::new();
    let copied = child.stderr.take().map_or(Ok(()), |from| {
        BufReader::new(from).split(b'\n').try_for_each(|line| {
            let line = String::from_utf8_lossy(&line?).into_owned();
            eprintln!("{line}");
            warnings.extend(cargo_warning(&line, &workspace));
            Ok(())
        })
    });
    let status = child.wait().map_err(failed)?;
    copied.map_err(failed)?;
    if !status.success() {
        return Err(format!("{what}: exited with {status}"));
    }
    if warnings.is_empty() { Ok(()) } else { Err(format!("{what}: Cargo warned about the workspace:\n  {}", warnings.join("\n  "))) }
}

/// The text of `line`, printed by a command that denies the warnings of rustc and Clippy, when Cargo
/// warns in it about the workspace, whose folder is `workspace`: for example about a key in a manifest
/// that it does not read, or a `[patch]` entry that nothing uses. These are not about the workspace: a
/// configuration file in another folder, a download that Cargo repeats, a file that it `failed to` write
/// in its cache or in the target folder, code of a dependency that a later Rust will reject, and what a
/// build script prints (`package@version: …`).
fn cargo_warning(line: &str, workspace: &str) -> Option<String> {
    let line = time_limit::plain(line);
    let text = line.strip_prefix("warning: ")?;
    if let Some(file) = config_file(text) {
        return Path::new(&file.replace('\\', "/")).starts_with(workspace.replace('\\', "/")).then(|| text.to_owned());
    }
    let from_build_script = text.split_once(": ").and_then(|(package, _)| package.split_once('@')).is_some_and(|(name, version)| {
        name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) && version.starts_with(|c: char| c.is_ascii_digit())
    });
    let other = from_build_script
        || ["spurious network error", "failed to "].iter().any(|start| text.starts_with(start))
        || text.contains("will be rejected by a future version of Rust");
    (!other).then(|| text.to_owned())
}

/// The configuration file (`.cargo/config.toml`) that Cargo's warning `text` names, when it is about one.
fn config_file(text: &str) -> Option<&str> {
    let before = if text.starts_with("unused config key ") {
        "` in `"
    } else if text.starts_with("both `") || text.contains("` is deprecated in favor of `config.toml`") {
        "`"
    } else {
        return None;
    };
    Some(text.split_once(before)?.1.split_once('`')?.0)
}

/// `vectorcraft-ui-egui` and `vectorcraft-mcp` without their default features leave
/// vectorcraft-text's bundled fonts out: no crate they depend on turns them on (docs/development.md
/// › Leaving out the bundled fonts). The same tree with the default features must show them, so a
/// change in cargo tree's output can't make the check pass by finding nothing.
fn libraries_without_bundled_fonts() -> Result<(), String> {
    ["vectorcraft-ui-egui", "vectorcraft-mcp"].into_iter().try_for_each(without_bundled_fonts)
}

/// `package` shows vectorcraft-text's `bundled-fonts` in its feature tree with its default features
/// and nowhere without them, for any target.
fn without_bundled_fonts(package: &str) -> Result<(), String> {
    const FEATURE: &str = "vectorcraft-text feature \"bundled-fonts\"";
    let tree = |defaults: bool| -> Result<String, String> {
        let mut args = vec!["tree", "-p", package, "--target", "all", "-e", "features,normal", "-i", "vectorcraft-text"];
        if !defaults {
            args.insert(3, "--no-default-features");
        }
        let what = format!("cargo {}", args.join(" "));
        eprintln!("$ {what}");
        let out = cargo().args(&args).output().map_err(|e| format!("{what}: failed to spawn: {e}"))?;
        if !out.status.success() {
            return Err(format!("{what}: exited with {}:\n{}", out.status, String::from_utf8_lossy(&out.stderr)));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let with = tree(true)?;
    if !with.contains(FEATURE) {
        return Err(format!("{package} with its default features shows no {FEATURE} (has cargo tree's output changed?):\n{with}"));
    }
    let without = tree(false)?;
    if without.contains(FEATURE) {
        return Err(format!("{package} without default features still bundles the fonts:\n{without}"));
    }
    Ok(())
}

/// `cargo metadata --no-deps` for the workspace, as JSON.
pub fn metadata() -> Result<serde_json::Value, String> {
    let out = cargo().args(["metadata", "--format-version", "1", "--no-deps"]).output().map_err(|e| format!("cargo metadata: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo metadata failed:\n{}", String::from_utf8_lossy(&out.stderr)));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("cargo metadata: bad JSON: {e}"))
}

fn cmd_layers() -> Result<(), String> {
    let meta = metadata()?;
    let crates = layers::from_metadata(&meta)?;
    println!("Dependency layering (plan/architecture.md §3)\n");
    println!("{:<28} {:<14} workspace deps", "crate", "layer");
    for c in &crates {
        let ws: Vec<String> = c
            .deps
            .iter()
            .filter(|d| d.workspace)
            .map(|d| {
                let k = match d.kind {
                    layers::DepKind::Normal => "",
                    layers::DepKind::Dev => " (dev)",
                    layers::DepKind::Build => " (build)",
                };
                format!("{}{k}", layers::short_name(&d.name))
            })
            .collect();
        println!("{:<28} {:<14} {}", c.name, layers::describe(layers::classify(&c.name)), ws.join(", "));
    }
    let mut violations: Vec<String> = layers::check(&crates).iter().map(ToString::to_string).collect();
    violations.extend(layers::harness_in_a_product(&meta)?);
    violations.extend(test_crates::check(&meta)?);
    violations.extend(doc_tests::check(&meta)?);
    println!();
    if violations.is_empty() {
        println!("OK: {} crates, no layering violations, and every library's doc tests deny unsafe code.", crates.len());
        Ok(())
    } else {
        println!("{} violation(s):", violations.len());
        for v in &violations {
            println!("  - {v}");
        }
        Err(format!("{} violation(s)", violations.len()))
    }
}

/// Workspace packages that must build for wasm32: all L0–L5 crates, the egui
/// shell and its dialogs, and the web app and its plug-in worker (their wasm-only code is compiled by nothing
/// else). Each comes with its
/// package id, which `-p` takes where the name would be ambiguous: craft-libs builds against this
/// repo's geom and pathops by git, so the graph can hold a second, older copy of a workspace crate.
fn wasm_set() -> Result<Vec<(String, String)>, String> {
    let meta = metadata()?;
    let ids: std::collections::HashMap<&str, &str> =
        meta["packages"].as_array().into_iter().flatten().filter_map(|p| Some((p["name"].as_str()?, p["id"].as_str()?))).collect();
    layers::from_metadata(&meta)?
        .into_iter()
        .filter(|c| match layers::classify(&c.name) {
            Some(layers::Class::Layer(l)) => l <= 5 || matches!(layers::short_name(&c.name), "ui-egui" | "ui-dialogs"),
            Some(layers::Class::Standalone) => true,
            _ => matches!(layers::short_name(&c.name), "web" | "plugin-worker"),
        })
        .map(|c| {
            let id = ids.get(c.name.as_str()).ok_or_else(|| format!("cargo metadata: no package id for {}", c.name))?.to_string();
            Ok((c.name, id))
        })
        .collect()
}

/// One `cargo clippy` over the whole wasm set: the crates share one build, and `--keep-going`
/// reports every crate that fails rather than only the first. Clippy compiles what `cargo check`
/// does, and also lints the code that only the wasm build has. Cargo's `build.warnings` setting
/// makes a lint warning in a workspace crate fail the step, as `-D warnings` does in the `clippy` step.
/// It leaves the rustflags alone, so `RUSTFLAGS` and the wasm flags in `.cargo/config.toml` still
/// apply. Before it, [`wasm_randomness`] checks the random sources.
fn cmd_wasm() -> Result<(), String> {
    wasm_randomness()?;
    let set = wasm_set()?;
    let c = wasm_command(&set);
    let names: Vec<&str> = set.iter().map(|(name, _)| name.as_str()).collect();
    let [args @ .., config] = WASM_CLIPPY;
    cache_units::run(c, &format!("cargo {} '{config}' ({} crates: {})", args.join(" "), set.len(), names.join(", ")))
}

/// The `cargo clippy` of [`cmd_wasm`] over the packages of `set`, each a name and a package id.
fn wasm_command(set: &[(String, String)]) -> Command {
    let mut c = cargo();
    c.args(WASM_CLIPPY);
    for (_, id) in set {
        c.args(["-p", id]);
    }
    c
}

/// The target of the web build.
const WASM_TARGET: &str = "wasm32-unknown-unknown";

/// The arguments of [`wasm_command`], before its `-p` list.
const WASM_CLIPPY: [&str; 6] = ["clippy", "--target", WASM_TARGET, "--keep-going", "--config", "build.warnings=\"deny\""];

/// The packages of [`wasm_randomness`], and whether each one selects the browser's random source.
/// The engine leaves the choice to the program that embeds it.
const WASM_RANDOM_SOURCES: [(&str, bool); 4] =
    [("vectorcraft-engine", false), ("vectorcraft-ui-egui", true), ("vectorcraft-web", true), ("vectorcraft-plugin-worker", true)];

/// Checks the random source of each of [`WASM_RANDOM_SOURCES`] in a `cargo tree` of its own. In one
/// tree for all of them, Cargo would join their features, and a package without a source would show
/// that of another. The error names every package that fails.
fn wasm_randomness() -> Result<(), String> {
    let check = |(package, browser): (&str, bool)| -> Result<(), String> {
        let tree = shards::tree(&random_source_selection(package, browser), "normal")?;
        check_random_source(package, browser, &tree)
    };
    let errors: Vec<String> = WASM_RANDOM_SOURCES.into_iter().filter_map(|source| check(source).err()).collect();
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    println!(
        "OK: the web panels, the web app and its plug-in worker select the browser's random source, and the engine without its default features does not."
    );
    Ok(())
}

/// The `cargo tree` arguments that select `package` for the web build. One that selects no random
/// source is built without its default features, as a program that embeds it can build it.
fn random_source_selection(package: &str, browser: bool) -> Vec<String> {
    let defaults: &[&str] = if browser { &[] } else { &["--no-default-features"] };
    ["--locked", "-p", package, "--target", WASM_TARGET].iter().chain(defaults).map(|a| (*a).to_owned()).collect()
}

/// Fails unless `tree`, the [`shards::tree`] of `package`, holds getrandom 0.4 and each copy of it has the
/// feature `wasm_js` exactly when `browser` is set.
fn check_random_source(package: &str, browser: bool, tree: &str) -> Result<(), String> {
    let sources: Vec<_> = shards::tree_packages(tree).filter(|(name, _)| name.starts_with("getrandom v0.4.")).collect();
    if sources.is_empty() {
        return Err(format!(
            "{package} has no getrandom 0.4 on {WASM_TARGET} (update `check_random_source` in xtask/src/main.rs for another version)"
        ));
    }
    let wrong = sources.iter().find(|(_, features)| features.split(',').any(|f| f == "wasm_js") != browser);
    wrong.map_or(Ok(()), |(name, features)| {
        let expected = if browser { "with" } else { "without" };
        Err(format!("{package} builds {name} with the features [{features}] on {WASM_TARGET}, expected {expected} `wasm_js`"))
    })
}

/// Whether `cargo nextest` is installed.
fn has_nextest() -> bool {
    cargo().args(["nextest", "--version"]).output().is_ok_and(|o| o.status.success())
}

/// The workspace's unit and integration tests, without examples (clippy still checks those).
/// nextest runs each test in its own process, in parallel across all test binaries.
fn cmd_test() -> Result<(), String> {
    test_packages(&["--workspace".to_owned()], "--workspace", shards::Targets::All, None)
}

/// [`cmd_test`] for the `targets` of the packages `select` picks (`--workspace` or `-p` ids),
/// shown as `shown`; with `part`, only that part's share of their tests (xtask/src/shards.rs),
/// which needs nextest. A part runs its counted share, then its pinned tests, each with
/// nextest's default thread count. Every run finishes before the first error is returned.
fn test_packages(select: &[String], shown: &str, targets: shards::Targets, part: Option<shards::Part>) -> Result<(), String> {
    let (listed, args) = (targets.shown(), targets.args());
    if part.is_none() && !has_nextest() {
        eprintln!("note: cargo-nextest is not installed; running cargo test (cargo install cargo-nextest for faster runs)");
        let mut c = cargo();
        c.arg("test").args(select).args(args);
        return run(c, &format!("cargo test {shown} {listed}"));
    }
    let nextest = |sub: &str| {
        let mut c = cargo();
        c.args(["nextest", sub]).args(select).args(args);
        c
    };
    nextest_tests(&nextest, &format!("{shown} {listed}"), part)
}

/// The tests of the nextest archive `file`, which `cargo xtask ci archive` wrote for one shard;
/// with `part`, that part's share of them, as [`test_packages`] runs it.
fn archive_tests(file: &Path, part: Option<shards::Part>) -> Result<(), String> {
    let nextest = |sub: &str| {
        let mut c = cargo();
        c.args(["nextest", sub, "--archive-file"]).arg(file).arg("--workspace-remap").arg(root());
        c
    };
    if let Some(repeat) = test_seed::repeat_one(&nextest("run")) {
        eprintln!("{repeat}");
    }
    nextest_tests(&nextest, &format!("--archive-file {}", file.display()), part)
}

/// The tests `nextest(sub)` selects for `cargo nextest <sub>`, shown after the subcommand as
/// `shown`; with `part`, only that part's share of them (see [`test_packages`]).
fn nextest_tests(nextest: &dyn Fn(&str) -> Command, shown: &str, part: Option<shards::Part>) -> Result<(), String> {
    if !has_nextest() {
        return Err(format!("cargo nextest run {shown}: a shard that runs part of a crate's tests, or runs an archive, needs cargo-nextest"));
    }
    let Some(part) = part else {
        return nextest_run(nextest("run"), &format!("cargo nextest run {shown}"));
    };
    let mut c = nextest("list");
    c.args(["--color", "never", "--message-format", "json"]);
    let out = c.stderr(Stdio::inherit()).output().map_err(|e| format!("cargo nextest list {shown}: failed to spawn: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo nextest list {shown}: exited with {}", out.status));
    }
    let missing = part.missing_pins(&String::from_utf8_lossy(&out.stdout)).map_err(|e| format!("cargo nextest list {shown}: {e}"))?;
    if !missing.is_empty() {
        return Err(format!(
            "cargo nextest list {shown}: no test has the full name of pinned test(s) {} (update `pinned` in xtask/src/shards.rs)",
            missing.join(", ")
        ));
    }
    let mut result = Ok(());
    for args in part.runs() {
        let mut c = nextest("run");
        c.args(&args);
        let quoted = args.iter().map(|a| if a.contains(' ') { format!("'{a}'") } else { a.clone() }).collect::<Vec<_>>().join(" ");
        result = result.and(nextest_run(c, &format!("cargo nextest run {shown} {quoted}")));
    }
    result
}

/// Runs `cmd`, a `cargo nextest run` shown as `what`, lists the tests that ended early
/// (xtask/src/test_report.rs) and saves the time of each test (xtask/src/test_times.rs).
fn nextest_run(mut cmd: Command, what: &str) -> Result<(), String> {
    test_times::start();
    let report = test_report::File::new()?;
    let may_be_empty = cmd.get_args().any(|arg| arg == "--no-tests=pass");
    cmd.args(report.args());
    let ran = run(cmd, what);
    let told = match report.read() {
        Ok(Some(tests)) => {
            test_times::save(&tests);
            tests.tell_early()
        }
        Ok(None) if ran.is_ok() && !may_be_empty => Err(format!("{what}: nextest wrote no report")),
        Ok(None) => {
            if ran.is_ok() {
                test_times::save(&test_report::Report::default());
            }
            Ok(())
        }
        Err(e) => Err(e),
    };
    ran.and(told)
}

/// The doctests, which nextest doesn't run.
fn cmd_doctests() -> Result<(), String> {
    doctest_packages(&shards::members(&metadata()?)?)
}

/// [`cmd_doctests`] for the crates of `crates` that have doc tests.
fn doctest_packages(crates: &[shards::Member]) -> Result<(), String> {
    let crates = shards::with_doctests(crates);
    if crates.is_empty() {
        return Ok(());
    }
    let shown = crates.iter().map(|m| format!("-p {}", m.name)).collect::<Vec<_>>().join(" ");
    let mut c = cargo();
    c.arg("test").args(shards::select(&crates)).arg("--doc");
    run(c, &format!("cargo test {shown} --doc"))
}

/// One `cargo xtask ci` step: its name and what it runs.
type Step = (&'static str, Box<dyn Fn() -> Result<(), String>>);

/// The `ci` steps that build and run tests of the whole workspace; `ci shard` runs them per shard,
/// and `ci checks` runs the other steps.
const TEST_STEPS: [&str; 3] = ["test", "doctests", "i18n-report"];

/// `cargo xtask ci <args>`: the subcommand that `args` names, or all of `ci` without one.
fn ci_subcommand(args: &[&str]) -> Result<(), String> {
    match args {
        ["group", rest @ ..] => cmd_ci_group(rest),
        ["changed", rest @ ..] => changed::run(rest),
        ["shard", ..] => cmd_ci_shard(),
        ["archive", ..] => cmd_ci_archive(),
        ["libraries", rest @ ..] => cmd_ci_libraries(rest),
        ["font-tests", ..] => cmd_ci_font_tests(),
        ["checks", ..] => cmd_ci_checks(),
        [other, ..] => Err(format!("unknown ci subcommand `{other}`\n\n{USAGE}")),
        [] => cmd_ci(),
    }
}

/// `cargo xtask ci`: each step in turn, stopping at the first that fails; the summary names the
/// steps that passed and, after a failure, the one that failed and those skipped.
fn cmd_ci() -> Result<(), String> {
    run_steps(&ci_steps())
}

/// `GATE_SHARD` and `GATE_SHARDS` for `ci <what>`: the shard (1-based) and the shard count, which must
/// equal the number of shards in xtask/src/shards.rs.
fn gate_shard(what: &str) -> Result<(usize, usize), String> {
    let count = gate_number(what, "GATE_SHARDS")?;
    if count != shards::GROUPS.len() {
        return Err(format!(
            "ci {what}: GATE_SHARDS is {count}, and xtask/src/shards.rs has {} shards (GATE_SHARDS in .github/workflows/windows-tests.yml)",
            shards::GROUPS.len()
        ));
    }
    let shard = gate_number(what, "GATE_SHARD")?;
    if !(1..=count).contains(&shard) {
        return Err(format!("ci {what}: GATE_SHARD is {shard}, not 1 to {count}"));
    }
    Ok((shard, count))
}

/// The number in the environment variable `key`, which the workflow sets.
fn gate_number(what: &str, key: &str) -> Result<usize, String> {
    let value = std::env::var(key).map_err(|_| format!("ci {what}: {key} is not set (the workflow sets it)"))?;
    value.trim().parse().map_err(|_| format!("ci {what}: {key} is `{value}`, not a number"))
}

/// `NEXTEST_ARCHIVE_FILE`, the nextest archive of the shard.
fn archive_file() -> Option<PathBuf> {
    std::env::var_os("NEXTEST_ARCHIVE_FILE").filter(|f| !f.is_empty()).map(PathBuf::from)
}

/// `cargo xtask ci shard`: shard `GATE_SHARD` of `GATE_SHARDS` (1-based). A shard runs the tests of
/// its crates, and the i18n report where it tests vectorcraft-ui-egui; a part of a split runs its
/// share of the tests, and only part 1 the report.
///
/// With `NEXTEST_ARCHIVE_FILE` set (the test jobs of windows-tests.yml), it runs the tests of that
/// archive, which `ci archive` built for this shard after the shard checks, and no doctests: those run
/// in ci.yml. Otherwise it runs the shard checks, builds the tests, and runs the doctests of its crates
/// on part 1 too.
fn cmd_ci_shard() -> Result<(), String> {
    let (shard, count) = gate_shard("shard")?;
    let archive = archive_file();
    let shards::Shard { runs, part } = if archive.is_some() { shards::assigned()? } else { shards::run(None)? }.swap_remove(shard - 1);
    let share = part.map(|p| format!(" (part {} of {})", p.index, p.split.parts())).unwrap_or_default();
    eprintln!("ci shard {shard}/{count}: the tests of {}{share}", shards::describe(&runs));
    let first = part.is_none_or(|p| p.is_first());
    let report =
        runs.iter().find(|r| r.targets == shards::Targets::All && r.crates.iter().any(|m| m.name == "vectorcraft-ui-egui")).filter(|_| first);
    let mut steps: Vec<Step> = Vec::new();
    if let Some(file) = archive {
        let tests = file.clone();
        steps.push(("test", Box::new(move || archive_tests(&tests, part))));
        if report.is_some() {
            steps.push(("i18n-report", Box::new(move || i18n_report_archive(&file))));
        }
        return run_steps(&steps);
    }
    let shown = |crates: &[shards::Member]| crates.iter().map(|m| format!("-p {}", m.name)).collect::<Vec<_>>().join(" ");
    let report = report.map(|r| (shards::select(&r.crates), shown(&r.crates)));
    let tests: Vec<(Vec<String>, String, shards::Targets)> = runs.iter().map(|r| (shards::select(&r.crates), shown(&r.crates), r.targets)).collect();
    // Each run finishes before the first error is returned.
    steps.push((
        "test",
        Box::new(move || {
            let mut result = Ok(());
            for (s, w, t) in &tests {
                result = result.and(test_packages(s, w, *t, part));
            }
            result
        }),
    ));
    // The doctests and the i18n report run once, on a split's first part.
    if first {
        let c = shards::unit_crates(&runs);
        steps.push(("doctests", Box::new(move || doctest_packages(&c))));
    }
    if let Some((select, shown)) = report {
        steps.push(("i18n-report", Box::new(move || i18n_report_packages(&select, &shown))));
    }
    run_steps(&steps)
}

/// `cargo xtask ci archive`: a build job of windows-tests.yml. After the shard checks it builds the
/// tests of shard `GATE_SHARD` ([`archive_selection`]) and writes them to the nextest archive
/// `NEXTEST_ARCHIVE_FILE` ([`archive_command`]). The later parts of a split run the archive of part 1.
///
/// The tests are Windows programs whatever system builds them ([`for_windows`]).
///
/// The build runs its compiles through [`rustc_lock`], which starts one only while its memory fits
/// beside the compiles already running, so the build fits in the 16 GB hosted runner.
fn cmd_ci_archive() -> Result<(), String> {
    let (shard, count) = gate_shard("archive")?;
    let file = archive_file().ok_or("ci archive: NEXTEST_ARCHIVE_FILE is not set (the workflow sets it)")?;
    if !has_nextest() {
        return Err("ci archive: cargo-nextest is not installed".into());
    }
    let selection = archive_selection(shards::run(Some(shards::WINDOWS_TARGET))?, shard, &metadata()?)?;
    eprintln!("ci archive {shard}/{count}: the tests of {}", shards::names(selection.crates()));
    let lock = rustc_lock::lock_folder()?;
    let (build, what) = windows_build(&selection, lock.path())?;
    run(build, &what)?;
    drop(lock);
    let (archive, what) = archive_command(&selection, &file);
    run(archive, &what)
}

/// What `ci archive` builds for `shard` (1-based) of `shards`: every test target of its crates, with
/// the desktop app selected beside them for its features ([`Selection::with_app`]). `meta` is
/// `cargo metadata`'s output.
fn archive_selection(mut shards: Vec<shards::Shard>, shard: usize, meta: &serde_json::Value) -> Result<Selection, String> {
    let shards::Shard { mut runs, part } = shards.swap_remove(shard - 1);
    if let Some(p) = part.filter(|p| !p.is_first()) {
        return Err(format!("ci archive: shard {shard} is part {} of a split and runs the archive of shard {}", p.index, shard + 1 - p.index));
    }
    match runs.pop().filter(|r| runs.is_empty() && r.targets == shards::Targets::All) {
        Some(run) => Selection::with_app(run.crates, meta),
        None => Err(format!("ci archive: shard {shard} does not make one run of every test target of its crates (xtask/src/shards.rs › GROUPS)")),
    }
}

/// The `cargo nextest archive` command that writes the tests [`group_build`] built for `selection` and
/// for Windows to `file`, and its description.
fn archive_command(selection: &Selection, file: &Path) -> (Command, String) {
    let mut c = group_nextest("archive", selection);
    c.arg("--archive-file").arg(file);
    for_windows((c, format!("cargo nextest archive {} --archive-file {}", selection.shown(), file.display())))
}

/// The [`group_build`] of `selection` for Windows, of `ci archive` and `ci libraries`.
fn windows_build(selection: &Selection, lock: &Path) -> Result<(Command, String), String> {
    group_build(selection, lock).map(for_windows)
}

/// `cmd`, a cargo command and its description, with the target of windows-tests.yml. Its build jobs run
/// on Linux, and its test jobs run the programs on Windows.
fn for_windows((mut cmd, what): (Command, String)) -> (Command, String) {
    let target = ["--target", shards::WINDOWS_TARGET];
    cmd.args(target);
    (cmd, format!("{what} {}", target.join(" ")))
}

/// `cargo xtask ci libraries <minutes>`: builds the tests of the desktop app, and with them the
/// libraries that the shards of windows-tests.yml share. The features and the target ([`for_windows`])
/// are those of the shards' own builds ([`archive_selection`]), so those find the libraries fresh.
///
/// After `minutes` no further compile starts ([`rustc_lock::stop_after`]). Cargo then ends when the
/// running ones have ended, and the command succeeds: the jobs after it build what is left. A compile
/// that fails still fails the command, and a build script that fails after that time fails again in
/// the next job, because Cargo runs it again.
fn cmd_ci_libraries(args: &[&str]) -> Result<(), String> {
    let minutes = match *args {
        [minutes] => minutes.parse::<u32>().ok().filter(|m| *m > 0),
        _ => None,
    };
    let minutes = minutes.ok_or_else(|| format!("`ci libraries {}` is not a command: it takes a number of minutes above 0", args.join(" ")))?;
    let meta = metadata()?;
    let selection = Selection::app(&meta)?;
    let lock = rustc_lock::lock_folder()?;
    let (mut build, what) = windows_build(&selection, lock.path())?;
    rustc_lock::stop_after(&mut build, Duration::from_secs(60 * u64::from(minutes)))?;
    match run(build, &what) {
        Err(_) if rustc_lock::stopped(lock.path()) => {
            eprintln!("ci libraries: {minutes} minutes are over; the next job builds the rest");
            Ok(())
        }
        result => result,
    }
}

/// `cargo xtask ci group <group> [build | tests | clean]`: a test job of ci.yml, for one group of
/// xtask/src/gate_groups.rs. `build` runs the checks of [`gate_groups::check`] and builds the group's
/// tests ([`group_build`]), with its units recorded for the cache (xtask/src/cache_units.rs), xtask's
/// own build included, except the integration tests' executables. `tests` runs what
/// was built, the i18n report for the interface, and the doctests, each even when the one before it
/// fails. They select the packages and targets of the build, so they find every unit fresh. Without
/// a word the command does both. `clean` deletes the integration test executables that `build` left
/// out of the record, for the job that saves the cache; it is a command of its own, so that it also
/// runs after a timeout has stopped `tests`.
fn cmd_ci_group(args: &[&str]) -> Result<(), String> {
    let (group, build, tests) = match *args {
        [group] => (group, true, true),
        [group, "build"] => (group, true, false),
        [group, "tests"] => (group, false, true),
        [group, "clean"] => {
            gate_groups::assigned(group)?;
            cache_units::drop_kept_units();
            return Ok(());
        }
        _ => return Err(format!("`ci group {}` is not a command: it takes a group, then `build`, `tests` or `clean`", args.join(" "))),
    };
    let what = format!("ci group {group}");
    if !has_nextest() {
        return Err(format!("{what}: cargo-nextest is not installed"));
    }
    let crates = if build { gate_groups::check(group)? } else { gate_groups::assigned(group)? };
    let meta = metadata()?;
    let selection = group_selection(crates, &selection_skip(), &meta, &what)?;
    eprintln!("{what}: the tests of {}", shards::names(selection.crates()));
    if build {
        cache_units::record_xtask()?;
        let lock = rustc_lock::lock_folder()?;
        let built = group_build(&selection, lock.path()).and_then(|(c, what)| cache_units::run_split(c, &what));
        drop(lock);
        cache_units::keep_units(&built?)?;
    }
    if !tests {
        return Ok(());
    }
    let ran = nextest_tests(&|sub: &str| group_nextest(sub, &selection), &selection.shown(), None);
    let report = group_i18n_report(&selection).map_or(Ok(()), |(c, what)| run(c, &what));
    let doctests = group_doctests(&selection, &members_without_library(&meta)).map_or(Ok(()), |(c, what)| run(c, &what));
    ran.and(report).and(doctests)
}

/// What `ci group` builds and runs of a group's `crates`: those that are not in `skip` ([`selected`]),
/// with the desktop app selected beside them ([`Selection::with_app`]). `skip` can also name crates of
/// other groups, which are left out of the comparison; `meta` is `cargo metadata`'s output.
fn group_selection(crates: Vec<shards::Member>, skip: &[String], meta: &serde_json::Value, what: &str) -> Result<Selection, String> {
    let members = shards::members(meta)?;
    let elsewhere = |s: &String| members.iter().any(|m| &m.name == s) && !crates.iter().any(|m| &m.name == s);
    let own: Vec<String> = skip.iter().filter(|s| !elsewhere(s)).cloned().collect();
    Selection::with_app(selected(crates, &own, what), meta)
}

/// The `cargo test --no-run` command that builds the tests of `selection`, with its compiles going
/// through [`rustc_lock`] and its lock files in the folder `lock`; and its description.
fn group_build(selection: &Selection, lock: &Path) -> Result<(Command, String), String> {
    let mut c = archive_cargo();
    c.arg("test").args(selection.packages()).args(selection.targets()).arg("--no-run");
    rustc_lock::locked(&mut c, lock)?;
    Ok((c, format!("cargo test --no-run {}", selection.shown())))
}

/// `cargo nextest <sub>` over what [`group_build`] built for `selection`.
fn group_nextest(sub: &str, selection: &Selection) -> Command {
    let mut c = archive_cargo();
    c.args(["nextest", sub]).args(selection.packages()).args(selection.targets());
    c
}

/// The command that prints the i18n report ([`cmd_i18n_report`]) from the build of `selection`, and
/// its description; `None` when `selection` does not test vectorcraft-ui-egui.
fn group_i18n_report(selection: &Selection) -> Option<(Command, String)> {
    const REPORT: [&str; 3] = ["--no-capture", "-E", "package(=vectorcraft-ui-egui) & test(=i18n::tests::untranslated_report)"];
    if !selection.crates().iter().any(|m| m.name == "vectorcraft-ui-egui") {
        return None;
    }
    let mut c = group_nextest("run", selection);
    c.args(REPORT);
    Some((c, format!("cargo nextest run {} {} {} '{}'", selection.shown(), REPORT[0], REPORT[1], REPORT[2])))
}

/// The `cargo test --doc` command over the packages of `selection`, and its description. Cargo passes
/// over a crate without a library beside one that has one (with a warning for a `cdylib`), but fails
/// when none has: `None` when `without_library` ([`members_without_library`]) holds every crate.
fn group_doctests(selection: &Selection, without_library: &[String]) -> Option<(Command, String)> {
    let crates = selection.crates();
    if crates.iter().all(|m| without_library.contains(&m.id)) {
        return None;
    }
    let mut c = archive_cargo();
    c.arg("test").args(selection.packages()).arg("--doc");
    Some((c, format!("cargo test --doc ({} crates: {})", crates.len(), shards::names(crates))))
}

/// The workspace members whose tests a pull request's test selection leaves out: the gate's
/// `GATE_TEST_SKIP` (craft-common-actions gate.yml, `select-tests`), read only when `GATE_TESTS` is
/// `some`. Otherwise it is empty and the build stays whole: pushes to main, the nightly run and the
/// `full-ci` label leave the variables unset, a selection of every test sets `all`, and a value
/// this does not know is no selection to narrow by.
fn selection_skip() -> Vec<String> {
    skip_from(std::env::var("GATE_TESTS").ok().as_deref(), std::env::var("GATE_TEST_SKIP").ok().as_deref())
}

/// [`selection_skip`] from the values of `GATE_TESTS` and `GATE_TEST_SKIP`.
fn skip_from(tests: Option<&str>, skip: Option<&str>) -> Vec<String> {
    match tests.map(str::trim) {
        Some("some") => skip.unwrap_or_default().split_whitespace().map(String::from).collect(),
        _ => Vec::new(),
    }
}

/// `crates` without the members in `skip`. It keeps every crate, and says why, when `skip` names a
/// crate that is not one of them (the selection and the shards then disagree about the workspace)
/// or when it would leave none (the gate runs no build for a selection of no test).
fn selected(crates: Vec<shards::Member>, skip: &[String], what: &str) -> Vec<shards::Member> {
    if skip.is_empty() {
        return crates;
    }
    if let Some(unknown) = skip.iter().find(|s| !crates.iter().any(|m| &m.name == *s)) {
        eprintln!("{what}: GATE_TEST_SKIP names {unknown}, which no shard tests; keeping every crate");
        return crates;
    }
    let kept: Vec<shards::Member> = crates.iter().filter(|m| !skip.contains(&m.name)).cloned().collect();
    if kept.is_empty() {
        eprintln!("{what}: GATE_TEST_SKIP leaves out every crate; keeping every crate");
        return crates;
    }
    eprintln!("{what}: the pull request's test selection leaves out {} of {} crates: {}", crates.len() - kept.len(), crates.len(), skip.join(", "));
    kept
}

/// The ids of the members in `cargo metadata` output `meta` that have no library target.
fn members_without_library(meta: &serde_json::Value) -> Vec<String> {
    let library =
        |t: &serde_json::Value| t["kind"].as_array().into_iter().flatten().any(|k| matches!(k.as_str(), Some("lib" | "rlib" | "proc-macro")));
    meta["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| !p["targets"].as_array().into_iter().flatten().any(library))
        .filter_map(|p| p["id"].as_str().map(str::to_owned))
        .collect()
}

/// The `cargo` command of the builds of `ci group`, `ci archive` and `ci libraries`, and of what runs
/// from them. The archives run on other machines than the one that built them, where the build's font
/// folder is missing, so their tests compile every font in (`VECTORCRAFT_EMBED_FONTS`).
fn archive_cargo() -> Command {
    let mut c = cargo();
    c.env(font_folder::EMBED_VAR, "1");
    c
}

/// The `ci` steps that `ci font-tests` runs. They build the workspace crates without the bundled
/// fonts or without `VECTORCRAFT_EMBED_FONTS`, so they share no build with the test archives, and
/// `ci checks` leaves them out.
const FONT_TEST_STEPS: [&str; 2] = ["no-bundled-fonts-tests", "font-folder-tests"];

/// `cargo xtask ci font-tests`: the [`FONT_TEST_STEPS`], for ci.yml's `font-tests` job.
fn cmd_ci_font_tests() -> Result<(), String> {
    if let Some(why) = fonts_tests_skip_reason() {
        eprintln!("ci: {} skipped: {why}", FONT_TEST_STEPS.join(" and "));
        return Ok(());
    }
    run_steps(&font_tests_steps())
}

/// The steps of [`cmd_ci_font_tests`].
fn font_tests_steps() -> Vec<Step> {
    ci_steps().into_iter().filter(|(name, _)| FONT_TEST_STEPS.contains(name)).collect()
}

/// Why a pull request's `font-tests` job may leave out `no-bundled-fonts-tests` and
/// `font-folder-tests`, or `None` to run them.
///
/// `no-bundled-fonts-tests` builds vectorcraft-text a second time without its default features and
/// runs the one test that only fonts code can fail (`without_bundled_fonts`); the lint leg's
/// `no-bundled-fonts` step already compiles and lints that crate and vectorcraft-ui-egui without
/// the fonts on every run. `font-folder-tests` runs vectorcraft-text's library tests, the CLI's
/// missing-folder test and the PDF craft-fonts test in builds that use a font folder. So a pull request whose test selection is
/// `some` (GATE_TESTS) and whose changes touch no fonts code skips them, and so does one whose
/// selection is `none`, for which the gate runs no test at all. Every doubt runs them:
/// pushes to main, the nightly run and `full-ci` (no selection), a selection of every test, a change
/// list git cannot give, or any change that [`touches_fonts`].
fn fonts_tests_skip_reason() -> Option<String> {
    fonts_tests_skip(std::env::var("GATE_TESTS").ok().as_deref(), pull_request_changes)
}

/// [`fonts_tests_skip_reason`] for a given GATE_TESTS value and a way to read the pull request's
/// changes (a file list and changed lines), which is only called for a selection of `some`.
fn fonts_tests_skip(selection: Option<&str>, changes: impl FnOnce() -> Result<(Vec<String>, Vec<String>), String>) -> Option<String> {
    match selection.map(str::trim) {
        Some("some") => {}
        Some("none") => return Some("the pull request's changes reach no crate's tests".to_owned()),
        _ => return None,
    }
    match changes() {
        Ok((files, lines)) if !touches_fonts(&files, &lines) => {
            Some(format!("none of the pull request's {} changed files touches fonts code", files.len()))
        }
        Ok(_) => None,
        Err(e) => {
            eprintln!("ci: running no-bundled-fonts-tests and font-folder-tests, the pull request's changes are unknown: {e}");
            None
        }
    }
}

/// The files a pull request changes and its changed lines in `.rs` files: the checkout is the
/// merge of the pull request into its base (`actions/checkout` on `pull_request`), so this fetches
/// that commit's parents and compares the merge with the base. An error when HEAD is no merge.
fn pull_request_changes() -> Result<(Vec<String>, Vec<String>), String> {
    let git_bytes = |args: &[&str]| -> Result<Vec<u8>, String> {
        let out = Command::new("git").args(args).current_dir(root()).output().map_err(|e| format!("git {}: {e}", args.join(" ")))?;
        if !out.status.success() {
            return Err(format!("git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(out.stdout)
    };
    let git = |args: &[&str]| -> Result<String, String> { Ok(String::from_utf8_lossy(&git_bytes(args)?).into_owned()) };
    let head = git(&["rev-parse", "HEAD"])?.trim().to_owned();
    git(&["fetch", "--no-tags", "--quiet", "--depth=2", "origin", &head])?;
    let parents = git(&["rev-list", "--parents", "-n", "1", "HEAD"])?;
    if parents.split_whitespace().count() != 3 {
        return Err(format!("HEAD {head} is not the merge of a pull request into its base"));
    }
    // -z gives NUL-delimited, never quoted paths, so a path with non-ASCII characters or a double
    // quote still matches the crates/text/ prefix check.
    let files: Vec<String> = git_bytes(&["diff", "--name-only", "-z", "--no-renames", "HEAD^1", "HEAD"])?
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect();
    // --text shows the changed lines of a Rust file that .gitattributes marks as binary.
    let patch = git(&["diff", "-U0", "--text", "--no-renames", "HEAD^1", "HEAD", "--", "*.rs"])?;
    let lines: Vec<String> = patch
        .lines()
        .filter(|l| (l.starts_with('+') || l.starts_with('-')) && !l.starts_with("+++") && !l.starts_with("---"))
        .map(String::from)
        .collect();
    Ok((files, lines))
}

/// Whether changes may change what `no-bundled-fonts-tests` and `font-folder-tests` check: vectorcraft-text and
/// vectorcraft-doc (its only workspace dependency), a manifest, the lockfile, the toolchain, cargo's configuration, the workflows, xtask, any path that names
/// fonts, or a changed Rust line that mentions fonts, bundling or a feature gate.
fn touches_fonts(files: &[String], lines: &[String]) -> bool {
    let file = |f: &str| {
        f.starts_with("crates/text/")
            || f.starts_with("crates/doc/")
            || f.starts_with(".github/")
            || f.starts_with("xtask/")
            || f.starts_with(".cargo/")
            || f.ends_with("Cargo.toml")
            || f.ends_with("Cargo.lock")
            || f.starts_with("rust-toolchain")
            || f.to_ascii_lowercase().contains("font")
    };
    let line = |l: &str| {
        let l = l.to_ascii_lowercase();
        // A feature gate may put cfg and feature on separate lines, so either word alone counts.
        l.contains("font") || l.contains("bundled") || l.contains("cfg") || l.contains("feature")
    };
    files.iter().any(|f| file(f)) || lines.iter().any(|l| line(l))
}

/// `cargo xtask ci checks`: every `ci` step other than [`TEST_STEPS`] and [`FONT_TEST_STEPS`], for
/// ci.yml's `lint` job.
fn cmd_ci_checks() -> Result<(), String> {
    run_steps(&checks_steps())
}

/// The steps of [`cmd_ci_checks`].
fn checks_steps() -> Vec<Step> {
    ci_steps().into_iter().filter(|(name, _)| !TEST_STEPS.contains(name) && !FONT_TEST_STEPS.contains(name)).collect()
}

/// Runs `steps` in turn, stopping at the first that fails; the summary names the steps that passed,
/// those that this computer can't run ([`skip_reason`]) and, after a failure, the one that failed and
/// those after it.
fn run_steps(steps: &[Step]) -> Result<(), String> {
    let (mut done, mut skipped) = (Vec::new(), Vec::new());
    for (at, (name, f)) in steps.iter().enumerate() {
        if let Some(why) = skip_reason(name) {
            eprintln!("\n=== ci: {name} skipped: {why} ===");
            skipped.push(*name);
            continue;
        }
        eprintln!("\n=== ci: {name} ===");
        if let Err(e) = f() {
            println!("\nCI summary:");
            for d in &done {
                println!("  ok    {d}");
            }
            println!("  FAIL  {name}: {e}");
            for n in skipped.iter().chain(steps.iter().skip(at + 1).map(|(n, _)| n)) {
                println!("  skip  {n}");
            }
            return Err(format!("ci failed at `{name}`"));
        }
        done.push(*name);
    }
    let (count, passed) = (done.len(), done.join(", "));
    if skipped.is_empty() {
        println!("\nCI summary: all {count} steps passed ({passed})");
    } else {
        println!("\nCI summary: {count} steps passed ({passed}), not run: {}", skipped.join(", "));
    }
    Ok(())
}

/// Why `ci` leaves out the step `name` on this computer: the script tests need Python. A GitHub runner has it,
/// so the step runs there, and fails without it.
fn skip_reason(name: &str) -> Option<String> {
    let needs_python = name == "script-tests" && std::env::var_os("GITHUB_ACTIONS").is_none();
    (needs_python && scripts_python().is_none()).then(|| NO_PYTHON.to_owned())
}

/// The crates and test targets of `font-folder-tests`. Only vectorcraft-cli has a test target
/// named `it`.
const FONT_FOLDER_TARGETS: [&str; 9] = ["-p", "vectorcraft-text", "-p", "vectorcraft-cli", "-p", "vectorcraft-pdf", "--lib", "--test", "it"];

/// The tests of [`FONT_FOLDER_TARGETS`] that `font-folder-tests` runs. The text library tests read
/// the build's font folder, the CLI test checks the missing-folder warning in JSON and on stderr,
/// and the PDF test writes type in the folder's craft-fonts faces.
const FONT_FOLDER_TESTS: &str = "package(=vectorcraft-text) \
    | (package(=vectorcraft-cli) & test(=cli::a_missing_font_folder_is_reported)) \
    | (package(=vectorcraft-pdf) & test(=tests::realtext::japanese_and_arabic_type_is_written_in_the_craft_fonts_faces))";

/// The `font-folder-tests` commands, run without `VECTORCRAFT_EMBED_FONTS` (the archives' tests
/// compile the fonts in, [`archive_cargo`]): the build, then its [`FONT_FOLDER_TESTS`]. One command
/// builds the three crates, so Cargo picks one set of features and compiles vectorcraft-engine,
/// which the CLI and the PDF tests both use, once. Only nextest can choose tests per crate, so
/// without it each crate has a command of its own.
fn font_folder_tests_commands(nextest: bool) -> Vec<(Command, String)> {
    let commands: &[&[&str]] = if nextest {
        &[&["test", "--no-run"], &["nextest", "run", "-E", FONT_FOLDER_TESTS]]
    } else {
        &[
            &["test", "-p", "vectorcraft-text", "--lib"],
            &["test", "-p", "vectorcraft-cli", "--test", "it", "cli::a_missing_font_folder_is_reported"],
            &["test", "-p", "vectorcraft-pdf", "--lib", "tests::realtext::japanese_and_arabic_type_is_written_in_the_craft_fonts_faces"],
        ]
    };
    let targets: &[&str] = if nextest { &FONT_FOLDER_TARGETS } else { &[] };
    let command = |args: &&[&str]| {
        let mut c = cargo();
        c.args(*args).args(targets).env_remove(font_folder::EMBED_VAR);
        let shown: Vec<String> = args.iter().chain(targets).map(|a| if a.contains(' ') { format!("'{a}'") } else { (*a).to_owned() }).collect();
        (c, format!("cargo {}", shown.join(" ")))
    };
    commands.iter().map(command).collect()
}

/// Every `cargo xtask ci` step, in order.
fn ci_steps() -> Vec<Step> {
    vec![
        (
            "fmt",
            Box::new(|| {
                let mut c = cargo();
                c.args(["fmt", "--all", "--", "--check"]);
                run(c, "cargo fmt --all -- --check")
            }),
        ),
        (
            "clippy",
            Box::new(|| {
                let mut c = cargo();
                c.args(["clippy", "--workspace", "--all-targets", "--keep-going", "--", "-D", "warnings"]);
                run_lint(c, "cargo clippy --workspace --all-targets --keep-going -- -D warnings")
            }),
        ),
        ("test", Box::new(cmd_test)),
        ("doctests", Box::new(cmd_doctests)),
        (
            "no-bundled-fonts",
            Box::new(|| {
                // The egui panels and the MCP server as an embedder that brings its own fonts
                // builds them: nothing turns the fonts back on.
                libraries_without_bundled_fonts()?;
                // The panels without their interface faces lint clean.
                let mut c = cargo();
                c.args(["clippy", "-p", "vectorcraft-ui-egui", "--no-default-features", "--all-targets", "--", "-D", "warnings"]);
                run_lint(c, "cargo clippy -p vectorcraft-ui-egui --no-default-features --all-targets -- -D warnings")
            }),
        ),
        (
            "no-bundled-fonts-tests",
            Box::new(|| {
                // vectorcraft-text as an embedder that brings its own fonts builds it. Only this
                // crate is tested here: vectorcraft-ui-egui's dev-dependency vectorcraft-testkit
                // turns the fonts back on, so its tests (install_fonts too) build the default
                // configuration, which the shards already run. The `no-bundled-fonts` step lints
                // the panels without their fonts.
                let mut c = cargo();
                c.args(["test", "-p", "vectorcraft-text", "--no-default-features", "--test", "without_bundled_fonts"]);
                run(c, "cargo test -p vectorcraft-text --no-default-features --test without_bundled_fonts")
            }),
        ),
        (
            "font-folder-tests",
            Box::new(|| {
                let nextest = has_nextest();
                let mut commands = font_folder_tests_commands(nextest);
                // The last command of the two for nextest runs the tests.
                let tests = if nextest { commands.pop() } else { None };
                commands.into_iter().try_for_each(|(command, what)| run(command, &what))?;
                tests.map_or(Ok(()), |(command, what)| nextest_run(command, &what))
            }),
        ),
        ("pdf-deps", Box::new(|| pdf_deps::run(&root()))),
        ("assets", Box::new(|| assets::run(&root()))),
        ("brands", Box::new(|| brands::run(&root()))),
        ("grant-sites", Box::new(|| grant_sites::run(&root()))),
        ("cursors", Box::new(|| cursors::run(&root()))),
        ("test-lint", Box::new(|| test_lint::run(&root(), &[]))),
        ("command-params", Box::new(|| test_lint::command_reads::run(&root()))),
        ("catalog-rows", Box::new(|| test_lint::catalog_rows::run(&root()))),
        ("icons", Box::new(|| test_lint::icons::run(&root()))),
        ("script-tests", Box::new(cmd_script_tests)),
        ("i18n-report", Box::new(cmd_ci_i18n_report)),
        ("ui-commands", Box::new(|| ui_commands::run(&root(), true))),
        ("layers", Box::new(cmd_layers)),
        ("wasm", Box::new(cmd_wasm)),
    ]
}

const NO_PYTHON: &str = "the scripts in .github/scripts need Python 3.10 or newer as `python3` or `python`";

/// The Python that can run the scripts in .github/scripts.
fn scripts_python() -> Option<&'static str> {
    let is_new_enough = |program: &str| {
        let version = Command::new(program).args(["-c", "import sys; sys.exit(sys.version_info < (3, 10))"]).output();
        version.is_ok_and(|o| o.status.success())
    };
    ["python3", "python"].into_iter().find(|program| is_new_enough(program))
}

/// `cargo xtask script-tests`: the tests of the Python scripts in .github/scripts, which the workflows run.
fn cmd_script_tests() -> Result<(), String> {
    let python = scripts_python().ok_or(NO_PYTHON)?;
    let mut c = Command::new(python);
    c.arg(".github/scripts/tests/all.py").current_dir(root());
    run(c, &format!("{python} .github/scripts/tests/all.py"))
}

/// `cargo xtask corpus` with at most one of its flags.
fn cmd_corpus_args(rest: &[&str]) -> Result<(), String> {
    match rest {
        [] => cmd_corpus(false),
        ["--download"] => cmd_corpus(true),
        ["--affinity"] => affinity_corpus::fetch(),
        ["--scripts"] => script_corpus::fetch(),
        _ => Err(format!("`corpus` takes at most one of --download, --affinity and --scripts, got `{}`\n\n{USAGE}", rest.join(" "))),
    }
}

fn cmd_corpus(download: bool) -> Result<(), String> {
    let corpus = root().join("corpus");
    println!(
        "Test corpora live under {} (git-ignored, never committed).
Tests that use a corpus skip cleanly when it is absent.

  corpus/pngsuite/   Original PngSuite PNGs (redistribution permitted), pinned and SHA-256
                     verified. Fetch: cargo xtask corpus --download
  corpus/psd/        PSD samples from MIT/BSD projects (ag-psd, psd-tools test data).
                     Copy files in manually; licences must be MIT/BSD/CC0.
  corpus/tiff/       libtiff pics (optional)
  corpus/exr/        OpenEXR sample images (optional)
  corpus/raw/        raw.pixls.us samples, CC0 (optional)
  corpus/affinity/   public Affinity documents (CC0/MIT/Apache-2.0) at pinned commits, sha256
                     verified: oracles for the Affinity reader. Fetch: cargo xtask corpus --affinity
  corpus/test262/    the ECMAScript conformance suite (BSD-3-Clause) at a pinned commit, sha256
                     verified: the JavaScript parser's and interpreter's ES5 subsets. Fetch and run:
                     cargo xtask test262
  corpus/json2/      json2.js, the public-domain JSON polyfill, at a pinned commit, sha256 verified:
                     compared with vectorcraft-js's JSON. Fetch and run: cargo xtask test262
  corpus/scripts/    public scripts from MIT and Apache-2.0 repositories at pinned commits, each
                     with its repository's license file, sha256 verified (xtask/script-corpus.txt):
                     the script host's headless pass rate. Fetch: cargo xtask corpus --scripts;
                     run: cargo xtask scripts --pass-rate
",
        corpus.display()
    );
    if !download {
        return Ok(());
    }
    pngsuite::fetch()
}

/// Prints the strings each language's catalog has no row for (`i18n::tests::untranslated_report`).
/// The interface shows them in English, so a gap never fails it; only a scan that finds nothing does.
fn cmd_i18n_report() -> Result<(), String> {
    let mut c = cargo();
    c.args(["test", "-p", "vectorcraft-ui-egui", "--lib", "--", "i18n::tests::untranslated_report", "--exact", "--nocapture"]);
    run(c, "cargo test -p vectorcraft-ui-egui --lib -- i18n::tests::untranslated_report --exact --nocapture")
}

/// [`cmd_i18n_report`] in `ci`, selecting the packages and targets the test stage did so it
/// reuses that build: with `-p vectorcraft-ui-egui --lib` alone cargo resolves features
/// differently and recompiled for about 3.5 minutes. Every other test binary runs with no test
/// matching the filter.
fn cmd_ci_i18n_report() -> Result<(), String> {
    i18n_report_packages(&["--workspace".to_owned()], "--workspace")
}

/// [`cmd_ci_i18n_report`] for the packages `select` picks (a `ci shard`'s), shown as `shown`.
fn i18n_report_packages(select: &[String], shown: &str) -> Result<(), String> {
    let mut c = cargo();
    c.arg("test").args(select).args(["--lib", "--bins", "--tests", "--", "i18n::tests::untranslated_report", "--exact", "--nocapture"]);
    run(c, &format!("cargo test {shown} --lib --bins --tests -- i18n::tests::untranslated_report --exact --nocapture"))
}

/// [`cmd_ci_i18n_report`] from the nextest archive `file` of a `ci shard` that tests
/// vectorcraft-ui-egui. The archive of a pull request that changes only a vectorcraft-ui-egui-tests
/// crate leaves vectorcraft-ui-egui out, and then there is no report to run.
fn i18n_report_archive(file: &Path) -> Result<(), String> {
    let nextest = |sub: &str| {
        let mut c = cargo();
        c.args(["nextest", sub, "--archive-file"]).arg(file).arg("--workspace-remap").arg(root());
        c
    };
    let shown = format!("--archive-file {}", file.display());
    let mut c = nextest("list");
    c.args(["--color", "never", "--list-type", "binaries-only", "--message-format", "json"]);
    let out = c.stderr(Stdio::inherit()).output().map_err(|e| format!("cargo nextest list {shown}: failed to spawn: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo nextest list {shown}: exited with {}", out.status));
    }
    if !lists_binary(&String::from_utf8_lossy(&out.stdout), "vectorcraft-ui-egui").map_err(|e| format!("cargo nextest list {shown}: {e}"))? {
        eprintln!("i18n-report: skipped, the archive has no tests of vectorcraft-ui-egui");
        return Ok(());
    }
    let mut c = nextest("run");
    c.args(["--no-capture", "-E", "test(=i18n::tests::untranslated_report)"]);
    run(c, &format!("cargo nextest run {shown} --no-capture -E 'test(=i18n::tests::untranslated_report)'"))
}

/// Whether `list`, the output of `cargo nextest list --list-type binaries-only --message-format json`, has the test binary
/// `id`. The library tests of a package have the package's name.
fn lists_binary(list: &str, id: &str) -> Result<bool, String> {
    let list: serde_json::Value = serde_json::from_str(list).map_err(|e| format!("invalid JSON listing: {e}"))?;
    let binaries = list.get("rust-binaries").and_then(serde_json::Value::as_object).ok_or("JSON listing has no `rust-binaries` map")?;
    Ok(binaries.contains_key(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use shards::{Group, Targets};

    /// The `clippy` step skips the code that only the web build has, so the `wasm` step lints it.
    #[test]
    fn the_wasm_step_lints_the_browser_crates_and_denies_warnings() {
        let set = wasm_set().unwrap();
        let args: Vec<String> = wasm_command(&set).get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args.first().map(String::as_str), Some("clippy"));
        assert!(args.windows(2).any(|w| w == ["--target", "wasm32-unknown-unknown"]), "{args:?}");
        assert!(args.windows(2).any(|w| w == ["--config", "build.warnings=\"deny\""]), "{args:?}");
        for name in ["vectorcraft-web", "vectorcraft-plugin-worker", "vectorcraft-ui-egui"] {
            let (_, id) = set.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("{name} is not in the wasm set"));
            assert!(args.windows(2).any(|w| w == ["-p", id.as_str()]), "{name}: {args:?}");
        }
    }

    #[test]
    fn a_lint_step_reports_what_cargo_itself_warns_about() {
        let own = [
            "warning: /w/Cargo.toml: unused manifest key: workspace.lint",
            r"warning: D:\work@2\Cargo.toml: unused manifest key: workspace.lint",
            "\u{1b}[1m\u{1b}[33mwarning\u{1b}[0m\u{1b}[1m:\u{1b}[0m patch `kurbo v0.13.1 (/w/kurbo)` was not used in the crate graph\r",
            "warning: `/w/.cargo/config` is deprecated in favor of `config.toml`",
            "warning: unused config key `build.jobz` in `/w/.cargo/config.toml`",
        ];
        let texts = [
            "/w/Cargo.toml: unused manifest key: workspace.lint",
            r"D:\work@2\Cargo.toml: unused manifest key: workspace.lint",
            "patch `kurbo v0.13.1 (/w/kurbo)` was not used in the crate graph",
            "`/w/.cargo/config` is deprecated in favor of `config.toml`",
            "unused config key `build.jobz` in `/w/.cargo/config.toml`",
        ];
        assert_eq!(own.map(|line| cargo_warning(line, "/w")), texts.map(|text| Some(text.to_owned())));
        let others = [
            "warning: spurious network error (3 tries remaining): [28] Timeout was reached",
            "warning: failed to save last-use data",
            "warning: failed to auto-clean cache data",
            "warning: the following packages contain code that will be rejected by a future version of Rust: old v1.0.0",
            "warning: vectorcraft@0.28.0-dev: vectorcraft.exe built without icon/version resources: not found",
            "    Checking vectorcraft-doc v0.28.0-dev (/w/crates/doc)",
            "note: warning: x",
            "warning: `/home/u/.cargo/config` is deprecated in favor of `config.toml`",
            "warning: unused config key `build.jobz` in `/home/u/.cargo/config.toml`",
            "warning: unused config key `build.jobz` in `/w2/.cargo/config.toml`",
            "warning: unused config key `build.jobz` in `environment variable `CARGO_BUILD_JOBZ``",
            "warning: both `/home/u/.cargo/config` and `/home/u/.cargo/config.toml` exist. Using `/home/u/.cargo/config`",
        ];
        for line in others {
            assert_eq!(cargo_warning(line, "/w"), None, "{line}");
        }
        let text = r"unused config key `build.jobz` in `D:\w\.cargo\config.toml`";
        let line = format!("warning: {text}");
        assert_eq!(cargo_warning(&line, r"D:\w"), Some(text.to_owned()));
        assert_eq!(cargo_warning(&line, r"D:\work"), None);
    }

    #[test]
    fn the_i18n_report_looks_for_the_interfaces_own_tests_in_the_archive() {
        let ui = "vectorcraft-ui-egui";
        let whole = r#"{"rust-binaries":{"vectorcraft-ui-egui":{},"vectorcraft-ui-egui-tests-panels":{}}}"#;
        assert_eq!(lists_binary(whole, ui), Ok(true));
        assert_eq!(lists_binary(r#"{"rust-binaries":{"vectorcraft-ui-egui-tests-panels":{},"vectorcraft-ui-egui::safe_mode":{}}}"#, ui), Ok(false));
        assert!(lists_binary("{}", ui).is_err());
        assert!(lists_binary("invalid JSON", ui).is_err());
    }

    /// Each package has a selection of its own, so that Cargo joins the features of no two of them.
    #[test]
    fn wasm_randomness_is_selected_per_target() {
        let selections = WASM_RANDOM_SOURCES.map(|(package, browser)| random_source_selection(package, browser).join(" "));
        assert_eq!(
            selections,
            [
                "--locked -p vectorcraft-engine --target wasm32-unknown-unknown --no-default-features",
                "--locked -p vectorcraft-ui-egui --target wasm32-unknown-unknown",
                "--locked -p vectorcraft-web --target wasm32-unknown-unknown",
                "--locked -p vectorcraft-plugin-worker --target wasm32-unknown-unknown",
            ]
        );
    }

    #[test]
    fn a_package_with_a_wrong_or_missing_random_source_is_reported() {
        let none = "app has no getrandom 0.4 on wasm32-unknown-unknown (update `check_random_source` in xtask/src/main.rs for another version)";
        let without = "app builds getrandom v0.4.3 with the features [std] on wasm32-unknown-unknown, expected with `wasm_js`";
        let with = "app builds getrandom v0.4.3 with the features [std,wasm_js] on wasm32-unknown-unknown, expected without `wasm_js`";
        let other_feature = "app builds getrandom v0.4.3 with the features [wasm_js_shim] on wasm32-unknown-unknown, expected with `wasm_js`";
        let cases = [
            (true, "app v0.1.0 (/w/app)|\ngetrandom v0.4.3|wasm_js,std\ngetrandom v0.4.3|wasm_js,std (*)\n", Ok(())),
            (false, "app v0.1.0 (/w/app)|\ngetrandom v0.4.3|std\ngetrandom v0.4.3| (*)\n", Ok(())),
            // Another version has features of its own.
            (true, "getrandom v0.3.4|std\ngetrandom v0.4.3|wasm_js\n", Ok(())),
            (true, "getrandom v0.3.4|wasm_js\nmy-getrandom v0.4.3|wasm_js\n", Err(none)),
            (false, "app v0.1.0 (/w/app)|\n", Err(none)),
            (true, "", Err(none)),
            (true, "getrandom v0.4.3|std (*)\n", Err(without)),
            // One right copy does not hide a wrong one.
            (true, "getrandom v0.4.4|wasm_js\ngetrandom v0.4.3|std\n", Err(without)),
            (false, "getrandom v0.4.4|std\ngetrandom v0.4.3|wasm_js,std (*)\n", Err(with)),
            (true, "getrandom v0.4.3|wasm_js_shim\n", Err(other_feature)),
        ];
        for (browser, tree, expected) in cases {
            assert_eq!(check_random_source("app", browser, tree), expected.map_err(str::to_owned), "{browser}: {tree}");
        }
    }

    #[test]
    fn the_archives_hold_every_crate_s_tests_and_each_selects_what_its_build_built() {
        let meta = metadata().unwrap();
        let lock = Path::new("/tmp/rustc-locks");
        let file = Path::new("/archives/a.tar.zst");
        let args = |c: &Command| c.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let embeds = |c: &Command| c.get_envs().any(|(k, v)| k == font_folder::EMBED_VAR && v == Some(std::ffi::OsStr::new("1")));
        let mut archived = Vec::new();
        for shard in 1..=shards::GROUPS.len() {
            let first = shards::archive_of(shards::GROUPS, shard);
            if first != shard {
                let later = archive_selection(shards::assigned().unwrap(), shard, &meta).unwrap_err();
                assert!(later.contains(&format!("shard {shard} is part")) && later.ends_with(&format!("of shard {first}")), "{later}");
                continue;
            }
            let selection = archive_selection(shards::assigned().unwrap(), shard, &meta).unwrap();
            let (build, built) = windows_build(&selection, lock).unwrap();
            let (archive, written) = archive_command(&selection, file);
            // The archives run where the build's font folder is missing, so their tests compile the fonts in.
            assert!(embeds(&build) && embeds(&archive));
            let (build, archive) = (args(&build), args(&archive));
            // Both are for Windows, on whatever system they run, and their descriptions tell it.
            let target = ["--target", "x86_64-pc-windows-msvc"];
            let (build, for_build) = build.split_at(build.len() - 2);
            let (archive, for_archive) = archive.split_at(archive.len() - 2);
            assert_eq!([for_build, for_archive], [target; 2]);
            assert!([built, written].iter().all(|what| what.ends_with(&target.join(" "))));
            // The archive's own cargo build selects what the build built, so it finds it fresh.
            let chosen = &build[1..build.len() - 1];
            assert_eq!(archive[..2], ["nextest", "archive"]);
            assert_eq!(&archive[2..archive.len() - 2], chosen);
            assert_eq!(archive[archive.len() - 2..], ["--archive-file".to_owned(), file.display().to_string()]);
            archived.extend(selection.crates().iter().map(|m| m.name.clone()));
        }
        archived.sort_unstable();
        let mut all: Vec<String> = shards::members(&meta).unwrap().into_iter().map(|m| m.name).collect();
        all.sort_unstable();
        assert_eq!(archived, all);
    }

    #[test]
    fn the_root_is_the_folder_around_xtask_s_own() {
        assert_eq!(root_of(Path::new("checkout").join("xtask")), Path::new("checkout"));
        assert!(root().join("xtask").join("Cargo.toml").is_file(), "{}", root().display());
    }

    #[test]
    fn only_an_absolute_xtask_manifest_folder_is_valid() {
        let checkout = root();
        for (path, valid) in
            [(checkout.join("xtask"), true), (PathBuf::new(), false), (PathBuf::from("xtask"), false), (checkout.join("crates/text"), false)]
        {
            let expected =
                if valid { Ok(()) } else { Err(format!("CARGO_MANIFEST_DIR must be the full path of a checkout's xtask folder, not {path:?}")) };
            assert_eq!(check_manifest_dir(&path), expected, "{path:?}");
        }
    }

    #[test]
    fn ci_doctests_is_refused() {
        let error = ci_subcommand(&["doctests"]).unwrap_err();
        assert!(error.contains("unknown ci subcommand `doctests`"));
        assert!(error.contains(USAGE));
    }

    #[test]
    fn the_library_build_takes_a_number_of_minutes() {
        let cases: [&[&str]; 4] = [&[], &["0"], &["soon"], &["35", "40"]];
        for args in cases {
            assert!(cmd_ci_libraries(args).unwrap_err().contains("is not a command"), "{args:?}");
        }
    }

    #[test]
    fn only_changes_that_touch_fonts_code_run_the_tests_without_bundled_fonts() {
        let v = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let ui = v(&["crates/ui-egui/src/panels/layers.rs"]);
        assert!(!touches_fonts(&ui, &v(&["+    let row = ui.horizontal(|ui| ui.label(name));"])));
        for line in ["+    ui.style_mut().override_font_id = Some(FontId::monospace(11.0));", r#"-#[cfg(not(feature = "web"))]"#, "+ bundled faces"] {
            assert!(touches_fonts(&ui, &v(&[line])), "{line}");
        }
        for file in [
            "crates/text/src/shape.rs",
            "crates/doc/src/lib.rs",
            "Cargo.lock",
            "crates/ui-egui/Cargo.toml",
            ".github/workflows/ci.yml",
            "xtask/src/main.rs",
            "assets/fonts/OFL.txt",
            "crates/ui-egui/src/theme/Fonts.rs",
        ] {
            assert!(touches_fonts(&v(&[file]), &[]), "{file}");
        }
    }

    #[test]
    fn only_a_pull_requests_selection_of_some_tests_narrows_the_build() {
        let m =
            |name: &str| shards::Member { name: name.into(), id: format!("path+file:///w/{name}#0.1.0"), version: "0.1.0".into(), doctests: true };
        let crates = vec![m("a"), m("b"), m("c")];
        let names = |kept: Vec<shards::Member>| kept.into_iter().map(|m| m.name).collect::<Vec<_>>();
        // Pushes, the nightly run and full-ci set nothing; a selection of every test or of none, or
        // a value from a newer gate, keeps the whole build.
        for tests in [None, Some("all"), Some("none"), Some(""), Some("most")] {
            assert!(skip_from(tests, Some("a b")).is_empty(), "{tests:?}");
        }
        let skip = skip_from(
            Some("some"),
            Some(
                " a  c
",
            ),
        );
        assert_eq!(names(selected(crates.clone(), &skip, "test")), ["b"]);
        // A skip the shards do not know, or one that leaves nothing, fails open to every crate.
        assert_eq!(names(selected(crates.clone(), &skip_from(Some("some"), Some("a renamed")), "test")).len(), 3);
        assert_eq!(names(selected(crates.clone(), &skip_from(Some("some"), Some("a b c")), "test")).len(), 3);
        assert_eq!(names(selected(crates, &skip_from(Some("some"), None), "test")).len(), 3);
    }

    #[test]
    fn the_members_without_a_library_are_found() {
        let without = members_without_library(&metadata().unwrap());
        assert!(without.iter().any(|id| id.contains("/xtask")), "{without:?}");
        assert!(!without.iter().any(|id| id.contains("/crates/engine")), "{without:?}");
    }

    /// Creates a workspace of path-only crates and returns it with its `cargo metadata`.
    /// The binary-only `app` depends on `lib`, and both depend on `shared`. Only `app` enables
    /// `shared`'s `extra` feature, as VectorCraft's apps do for the crates they share with the libraries.
    /// Only the `cdylib` crate `plugin` enables `shared`'s `plug` feature. Omitting either `app` or
    /// `plugin` from the doctest command changes `shared`'s features and forces a rebuild.
    fn doctest_workspace() -> (tempfile::TempDir, serde_json::Value) {
        workspace(
            &[
                ("shared", "[features]\nextra = []\nplug = []\n"),
                ("lib", "[dependencies]\nshared = { path = \"../shared\" }\n"),
                ("app", "[dependencies]\nlib = { path = \"../lib\" }\nshared = { path = \"../shared\", features = [\"extra\"] }\n"),
                ("plugin", "[lib]\ncrate-type = [\"cdylib\"]\n[dependencies]\nshared = { path = \"../shared\", features = [\"plug\"] }\n"),
            ],
            &[
                ("shared/src/lib.rs", ""),
                ("lib/src/lib.rs", "/// ```\n/// assert_eq!(lib::two(), 2);\n/// ```\npub fn two() -> u8 {\n    2\n}\n"),
                ("app/src/main.rs", "fn main() {}\n"),
                ("plugin/src/lib.rs", ""),
            ],
        )
    }

    /// A workspace of the crates `packages` (a name and the rest of its manifest) with the source
    /// `files`, and its `cargo metadata`.
    pub(super) fn workspace(packages: &[(&str, &str)], files: &[(&str, &str)]) -> (tempfile::TempDir, serde_json::Value) {
        let dir = tempfile::Builder::new().prefix("xtask-ci-workspace-").tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let file = dir.path().join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        let names: Vec<&str> = packages.iter().map(|(name, _)| *name).collect();
        write("Cargo.toml", &format!("[workspace]\nresolver = \"3\"\nmembers = {names:?}\n"));
        for (name, rest) in packages {
            write(&format!("{name}/Cargo.toml"), &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{rest}"));
        }
        for (path, text) in files {
            write(path, text);
        }
        let args = ["metadata", "--no-deps", "--format-version", "1"].map(String::from);
        let meta = serde_json::from_str(&cargo_stdout(dir.path(), &args)).unwrap();
        (dir, meta)
    }

    /// What `cargo <args>`, which must succeed, prints on stdout in the workspace `dir`, with a
    /// target directory of its own there.
    fn cargo_stdout(dir: &Path, args: &[String]) -> String {
        let target = dir.join("target");
        let mut c = cargo();
        c.current_dir(dir).env("CARGO_TARGET_DIR", &target).env("CARGO_BUILD_BUILD_DIR", &target);
        let out = c.args(args).args(["--offline", "--color", "never"]).output().unwrap();
        assert!(out.status.success(), "cargo {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    }

    /// The target names in the Cargo messages of `stdout`: those the build compiled, then those it
    /// found fresh.
    fn compiled_and_fresh(stdout: &str) -> (Vec<String>, Vec<String>) {
        let (fresh, compiled): (Vec<_>, Vec<_>) = stdout
            .lines()
            .filter(|l| l.starts_with('{'))
            .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
            .filter(|m| m["reason"] == "compiler-artifact")
            .partition(|m| m["fresh"] == true);
        let names = |ms: Vec<serde_json::Value>| ms.iter().map(|m| m["target"]["name"].as_str().unwrap().to_owned()).collect();
        (names(compiled), names(fresh))
    }

    /// The gate's cache entry holds a build with the whole workspace's features. A group's build and
    /// its doctests find it fresh, and build nothing of the app that the group selects for them.
    #[test]
    fn a_group_reuses_the_whole_workspace_s_build_and_does_not_build_the_app() {
        let (dir, meta) = workspace(
            &[
                ("shared", "[features]\nextra = []\n"),
                ("lib", "[dependencies]\nshared = { path = \"../shared\" }\n"),
                // The real app also turns the features on in its dev-dependencies.
                (
                    "vectorcraft",
                    "[dependencies]\nlib = { path = \"../lib\" }\n[dev-dependencies]\nshared = { path = \"../shared\", features = [\"extra\"] }\n",
                ),
            ],
            &[
                ("shared/src/lib.rs", ""),
                ("lib/src/lib.rs", "/// ```\n/// assert_eq!(lib::two(), 2);\n/// ```\npub fn two() -> u8 {\n    2\n}\n"),
                ("lib/tests/it.rs", ""),
                ("vectorcraft/src/main.rs", "fn main() {}\n"),
                ("vectorcraft/tests/app_it.rs", ""),
            ],
        );
        let members = shards::members(&meta).unwrap();
        // The arguments alone: the build's rustc wrapper is xtask itself, not this test binary.
        let cargo_run = |c: &Command| {
            let args = c.get_args().map(|a| a.to_string_lossy().into_owned()).chain(["--message-format".into(), "json".into()]).collect::<Vec<_>>();
            cargo_stdout(dir.path(), &args)
        };
        let build = |selection: &Selection| {
            let (c, _) = group_build(selection, Path::new("/tmp/rustc-locks")).unwrap();
            compiled_and_fresh(&cargo_run(&c))
        };
        let (compiled, _) = build(&Selection::of(members.clone(), Targets::All.args()));
        assert!(compiled.iter().any(|t| t == "app_it"), "{compiled:?}");
        // The app is tested elsewhere, and a pull request's selection can name it.
        let crates: Vec<_> = members.into_iter().filter(|m| m.name != "vectorcraft").collect();
        let group = group_selection(crates.clone(), &["vectorcraft".into(), "shared".into()], &meta, "test").unwrap();
        assert_eq!(shards::names(group.crates()), "lib");
        let (compiled, fresh) = build(&group);
        assert!(compiled.is_empty(), "{compiled:?}");
        assert!(fresh.iter().any(|t| t == "it") && !fresh.iter().any(|t| t == "vectorcraft" || t == "app_it"), "{fresh:?}");
        let (doctests, _) = group_doctests(&group, &members_without_library(&meta)).unwrap();
        let ran = cargo_run(&doctests);
        assert!(compiled_and_fresh(&ran).0.is_empty() && ran.contains("test result: ok. 1 passed"), "{ran}");
        // The same crate alone builds `shared` without the app's feature.
        let (compiled, _) = build(&Selection::of(group.crates().to_vec(), Targets::All.args()));
        assert!(compiled.iter().any(|t| t == "shared"), "{compiled:?}");
        // A name that no member has leaves the whole group in.
        let open = group_selection(crates, &["renamed".into(), "shared".into()], &meta, "test").unwrap();
        assert_eq!(shards::names(open.crates()), "shared, lib");
    }

    #[test]
    fn a_group_s_commands_select_what_its_build_built() {
        let meta = metadata().unwrap();
        let selection = |group: &str| group_selection(gate_groups::assigned(group).unwrap(), &[], &meta, "test").unwrap();
        let args = |c: &Command| c.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let interface = selection("interface");
        let lock = Path::new("/tmp/rustc-locks");
        let (build, _) = group_build(&interface, lock).unwrap();
        // Its compiles go through xtask, which keeps the memory they need together within the runner's.
        let env = |key: &str| build.get_envs().find(|(k, _)| *k == key).and_then(|(_, v)| v);
        assert_eq!(env(rustc_lock::LOCK_ENV), Some(lock.as_os_str()));
        let built = args(&build);
        let chosen = &built[1..built.len() - 1];
        assert_eq!((built[0].as_str(), built[built.len() - 1].as_str()), ("test", "--no-run"));
        let tests = group_nextest("run", &interface);
        assert_eq!(&args(&tests)[2..], chosen);
        let (report, _) = group_i18n_report(&interface).unwrap();
        assert_eq!(&args(&report)[2..2 + chosen.len()], chosen);
        let (doctests, _) = group_doctests(&interface, &members_without_library(&meta)).unwrap();
        assert_eq!(args(&doctests)[1..], [interface.packages(), vec!["--doc".to_owned()]].concat());
        // Another font setting would build the text crate, and everything above it, again.
        let embeds = |c: &Command| c.get_envs().any(|(k, v)| k == font_folder::EMBED_VAR && v == Some(std::ffi::OsStr::new("1")));
        assert!([&build, &tests, &report, &doctests].into_iter().all(embeds));
        assert!(group_i18n_report(&selection("engine")).is_none());
    }

    #[test]
    fn a_group_command_with_other_words_is_refused() {
        let cases: [&[&str]; 3] = [&[], &["engine", "test"], &["engine", "build", "tests"]];
        for args in cases {
            assert!(cmd_ci_group(args).unwrap_err().contains("is not a command"), "{args:?}");
        }
    }

    #[test]
    fn a_selection_without_a_library_has_no_doctest_command() {
        let (_dir, meta) = doctest_workspace();
        let (members, without) = (shards::members(&meta).unwrap(), members_without_library(&meta));
        let pick = |names: &[&str]| {
            let crates = members.iter().filter(|m| names.contains(&m.name.as_str())).cloned().collect::<Vec<_>>();
            Selection::of(crates, Targets::All.args())
        };
        // `cargo test --doc` fails with "no library targets found" for these.
        for names in [&["app"][..], &["plugin"], &["app", "plugin"]] {
            assert!(group_doctests(&pick(names), &without).is_none(), "{names:?}");
        }
        let (_, what) = group_doctests(&pick(&["lib", "plugin"]), &without).unwrap();
        assert_eq!(what, "cargo test --doc (2 crates: lib, plugin)");
    }

    #[test]
    fn the_decision_to_skip_the_tests_without_bundled_fonts() {
        let v = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let clean = || Ok((v(&["crates/ui-egui/src/panels/layers.rs"]), v(&["+    let row = ui.horizontal(|ui| ui.label(name));"])));
        let fonts = || Ok((v(&["crates/text/src/shape.rs"]), Vec::new()));
        // Only a selection of some tests, with changes that touch no fonts code, skips the step.
        let why = fonts_tests_skip(Some("some"), clean).expect("a clean change list skips");
        assert!(why.contains("1 changed files"), "{why}");
        assert!(fonts_tests_skip(Some(" some "), clean).is_some());
        // Every doubt runs it: a fonts-touching change list, an error, and any other selection,
        // for which the changes are not even read.
        assert_eq!(fonts_tests_skip(Some("some"), fonts), None);
        assert_eq!(fonts_tests_skip(Some("some"), || Err("not a merge".to_owned())), None);
        let unread = || -> Result<(Vec<String>, Vec<String>), String> { panic!("the changes are read only for a selection of some tests") };
        for selection in [None, Some("all"), Some(""), Some("something")] {
            assert_eq!(fonts_tests_skip(selection, unread), None, "{selection:?}");
        }
        // The gate runs no test for a selection of none, and neither does this job.
        let why = fonts_tests_skip(Some("none"), unread).expect("a selection of no test skips");
        assert!(why.contains("no crate's tests"), "{why}");
    }

    #[test]
    fn a_split_feature_gate_or_a_non_ascii_text_path_runs_the_tests_without_bundled_fonts() {
        let v = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let ui = v(&["crates/ui-egui/src/panels/layers.rs"]);
        // A feature gate whose cfg and feature sit on separate lines.
        assert!(touches_fonts(&ui, &v(&["+#[cfg(", r#"+    feature = "default""#, "+)]"])));
        assert!(touches_fonts(&v(&["crates/text/\u{fc}n\u{ef}.rs"]), &[]));
    }

    #[test]
    fn a_shard_with_two_runs_has_no_single_archive() {
        let m =
            |name: &str| shards::Member { name: name.into(), id: format!("path+file:///w/{name}#0.1.0"), version: "0.1.0".into(), doctests: true };
        let groups =
            [Group::Targets(&[(Targets::Units, &["b"])]), Group::Targets(&[(Targets::All, &["c"]), (Targets::Integration, &["b"])]), Group::Rest];
        let shards = shards::assign(&groups, &[m("b"), m("c"), m("d")]).unwrap();
        let meta = serde_json::Value::Null;
        for shard in [1, 2] {
            let refused = archive_selection(shards.clone(), shard, &meta).unwrap_err();
            assert!(refused.contains(&format!("shard {shard} does not make one run of every test target")), "{refused}");
        }
    }

    #[test]
    fn every_ci_step_runs_in_one_job() {
        let names = |steps: Vec<Step>| steps.into_iter().map(|(name, _)| name).collect::<Vec<_>>();
        let (checks, fonts) = (names(checks_steps()), names(font_tests_steps()));
        assert_eq!(fonts, ["no-bundled-fonts-tests", "font-folder-tests"]);
        assert!(checks.contains(&"no-bundled-fonts"), "{checks:?}");
        // The groups' tests and doctests, the lint job and the font tests hold every step once.
        let mut split: Vec<&str> = TEST_STEPS.into_iter().chain(checks).chain(fonts).collect();
        let mut all = names(ci_steps());
        split.sort_unstable();
        all.sort_unstable();
        assert_eq!(split, all);
    }

    #[test]
    fn the_font_tests_run_in_a_job_beside_the_gate() {
        let lf = include_str!("../../.github/workflows/ci.yml").replace("\r\n", "\n");
        // A checkout with core.autocrlf has CRLF line endings.
        let crlf = lf.replace('\n', "\r\n");
        for workflow in [lf, crlf] {
            let lines: Vec<&str> = workflow.lines().collect();
            let at = lines.iter().position(|l| *l == "  font-tests:").expect("ci.yml's font-tests job");
            let (gate, font_tests) = lines.split_at(at);
            let count = |job: &[&str], line: &str| job.iter().filter(|l| l.trim() == line).count();
            assert_eq!((count(gate, "command: cargo xtask ci checks"), count(font_tests, "command: cargo xtask ci font-tests")), (1, 1));
            // Every job that runs `cargo xtask ci` waits for the one `turn` job: the groups, `lint` and
            // the font tests, whose own turn could be canceled after the others had started. All but
            // `lint` also wait for `start`, which holds back a pull request's tests.
            assert_eq!((count(gate, "needs: turn"), count(gate, "needs: [turn, start]")), (1, gate_groups::GATE_GROUPS.len()));
            assert_eq!((count(font_tests, "needs: [turn, start]"), count(font_tests, "main-ci-interval-minutes: 0")), (1, 1));
            // Each group's job, the lint job and the font tests.
            let mut fonts: Vec<&str> = lines.iter().filter_map(|l| l.trim().strip_prefix("craft-fonts-ref: ")).collect();
            assert_eq!(fonts.len(), gate_groups::GATE_GROUPS.len() + 2);
            fonts.dedup();
            assert_eq!(fonts.len(), 1, "every job reads the same craft-fonts commit: {fonts:?}");
        }
    }

    #[test]
    fn the_font_folder_tests_run_the_text_library_cli_and_pdf_tests_without_the_embed_setting() {
        let args = |c: &Command| c.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let cli = "cli::a_missing_font_folder_is_reported";
        let pdf = "tests::realtext::japanese_and_arabic_type_is_written_in_the_craft_fonts_faces";
        let (one, each) = (font_folder_tests_commands(true), font_folder_tests_commands(false));
        // With nextest, the run selects what the build built, so it compiles nothing.
        let [(build, _), (run, shown)] = &one[..] else { panic!("a build and a run: {one:?}") };
        let targets = ["-p", "vectorcraft-text", "-p", "vectorcraft-cli", "-p", "vectorcraft-pdf", "--lib", "--test", "it"];
        assert_eq!(args(build)[..2], ["test", "--no-run"]);
        assert_eq!(args(build)[2..], targets);
        assert_eq!(args(run)[..3], ["nextest", "run", "-E"]);
        assert_eq!(args(run)[4..], targets);
        assert_eq!(
            args(run)[3],
            format!("package(=vectorcraft-text) | (package(=vectorcraft-cli) & test(={cli})) | (package(=vectorcraft-pdf) & test(={pdf}))")
        );
        assert!(shown.starts_with("cargo nextest run -E 'package(=vectorcraft-text) | "), "{shown}");
        assert_eq!(
            each.iter().map(|(c, _)| args(c)).collect::<Vec<_>>(),
            [
                vec!["test", "-p", "vectorcraft-text", "--lib"],
                vec!["test", "-p", "vectorcraft-cli", "--test", "it", cli],
                vec!["test", "-p", "vectorcraft-pdf", "--lib", pdf],
            ]
        );
        for (command, shown) in one.iter().chain(&each) {
            assert!(command.get_envs().any(|(key, value)| key == font_folder::EMBED_VAR && value.is_none()), "{shown}");
        }
    }
}
