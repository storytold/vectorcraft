//! Workspace tooling: `cargo xtask <command>`.
//!
//! Pure Rust (std + serde_json). External tools (`cargo`, `curl`, `tar`) are
//! invoked through `std::process::Command`.

mod affinity_corpus;
mod assets;
mod brands;
mod bundle;
mod cache_units;
mod cursors;
mod ico;
mod layers;
mod pdf_deps;
mod pngsuite;
mod script_corpus;
mod sha256;
mod shards;
mod stats;
mod test262;
mod test_lint;
mod ui_commands;
mod version;
mod web_fonts;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

const USAGE: &str = "\
usage: cargo xtask <command>

commands:
  assets          check that every icon/image/font/asset is attributed in ASSETS.md
  brands          check that user-visible text (labels, params docs, MCP, docs, packaging) names no other vendor's products
  cursors         warn about Cursor values with no entry in crates/tools/src/cursors.toml (never fails)
  test-lint [--base <rev>] [--all]
                  weak tests in the lines changed since the base: fail on self-compares, reasonless
                  #[ignore] and sleeps; list only is_ok/is_some checks, unguarded .all(), no assertion,
                  early returns, unset env gates... (xtask/src/test_lint.rs); --all lists every hit
                  by crate and never fails
  i18n-report     list the strings each language's catalog lacks, shown in English (fails only on a
                  broken scan; ci runs it too)
  ui-commands     regenerate crates/mcp/src/ui_catalog.rs from desktop UI_COMMANDS; --check fails on drift
  pdf-deps        verify immutable shared PDF writer and patched Krilla sources
  layers          enforce the crate dependency layering (plan/architecture.md §3)
  wasm            cargo check --target wasm32-unknown-unknown for the wasm-safe crates, the web app and its plug-in worker
  test            the workspace tests (cargo nextest when installed, else cargo test), then the doctests
  ci              fmt --check, clippy -D warnings, test, doctests, no-bundled-fonts, pdf-deps, assets, brands, cursors (warnings only), test-lint, ui-commands --check, layers, wasm (stops at first failure)
  ci shard        shard $GATE_SHARD of $GATE_SHARDS of ci (xtask/src/shards.rs): a test shard runs
                  the tests of its crates (from $NEXTEST_ARCHIVE_FILE when set, else builds them,
                  plus doctests when no archive is used)
  ci archive      build every test shard's nextest archive into $NEXTEST_ARCHIVE_DIR/<k>/$NEXTEST_ARCHIVE_NAME
  ci doctests     run the workspace doctests (for gate.yml's after-archive-command)
  ci checks       run the non-test ci steps (for gate.yml's lint-command)
  ci warm         build what every shard builds, without running it (fills the gate's cache); with
                  CRAFT_CACHE_UNITS set, appends Cargo's JSON messages for each build to that file
  shards          list the crates each shard tests; fails when a member is in no shard or in two,
                  or builds with other features in its shard than in the whole workspace
  corpus [--download | --affinity | --scripts]
                  show where test corpora live; --download fetches PngSuite into corpus/pngsuite,
                  --affinity the pinned public Affinity documents into corpus/affinity, --scripts
                  the pinned public scripts of xtask/script-corpus.txt into corpus/scripts
  bundle          build dist/VectorCraft.app (macOS) with assets/app-icon/vectorcraft.icns
  ico <out.ico> <png>...
                  pack PNGs into a Windows .ico (used by packaging/icons.sh)
  scripts --pass-rate [--report <path>]
                  run each script in corpus/scripts headless in a process of its own and report how
                  many pass, as JSON (default target/script-corpus/report-<time>-<pid>.json, a new
                  file); script failures never fail it, and without the corpus it skips
  stats [--exact] count tests and lines per crate (--exact: ask the test harness via `-- --list`)
  test262         fetch the pinned ECMAScript conformance suite into corpus/test262 (sha256
                  verified), parse its ES5 subset with vectorcraft-js and run the ES5 language
                  and built-in tests its interpreter supports and the String, Number, RegExp
                  and Date built-ins tests, printing the counts; then fetch json2.js into
                  corpus/json2 (sha256 verified) and run it
  web-fonts       copy the craft-fonts faces in crates/text/web-fonts.txt into the web site (the Trunk
                  post_build hook; a no-op without CRAFT_FONTS_DIR)
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
    let result = match args.first().map(String::as_str) {
        Some("assets") => assets::run(&root()),
        Some("brands") => brands::run(&root()),
        Some("cursors") => cursors::run(&root()),
        Some("test-lint") => test_lint::run(&root(), &rest),
        Some("i18n-report") => cmd_i18n_report(),
        Some("ui-commands") => ui_commands::run(&root(), rest.contains(&"--check")),
        Some("layers") => cmd_layers(),
        Some("pdf-deps") => pdf_deps::run(&root()),
        Some("wasm") => cmd_wasm(),
        Some("test") => cmd_test().and_then(|()| cmd_doctests()),
        Some("ci") if rest.first() == Some(&"shard") => cmd_ci_shard(),
        Some("ci") if rest.first() == Some(&"archive") => cmd_ci_archive(),
        Some("ci") if rest.first() == Some(&"doctests") => cmd_doctests(),
        Some("ci") if rest.first() == Some(&"checks") => cmd_ci_checks(),
        Some("ci") if rest.first() == Some(&"warm") => cmd_ci_warm(),
        Some("ci") => cmd_ci(),
        Some("shards") => shards::run().map(drop),
        Some("corpus") => cmd_corpus_args(&rest),
        Some("scripts") => script_corpus::scripts(&rest),
        Some("bundle") => bundle::run(&root()),
        Some("ico") => ico::run(&rest),
        Some("version") => version::run(&root(), &rest),
        Some("stats") => stats::run(&root(), rest.contains(&"--exact")),
        Some("test262") => test262::run_suite(),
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

/// Workspace root (parent of the xtask crate).
pub fn root() -> PathBuf {
    // The repository root, as a clean path (`join("..")` would print as `…/xtask/..`).
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest.parent().unwrap_or(manifest).to_path_buf()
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

/// A `cargo` command (the one running xtask, else `cargo` on the PATH) run in the workspace root.
pub fn cargo() -> Command {
    let mut c = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    c.current_dir(root());
    c
}

/// Prints `what` and runs `cmd`, which must exit successfully.
fn run(mut cmd: Command, what: &str) -> Result<(), String> {
    eprintln!("$ {what}");
    let status = cmd.status().map_err(|e| format!("{what}: failed to spawn: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("{what}: exited with {status}")) }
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
    let crates = layers::from_metadata(&metadata()?)?;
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
    let violations = layers::check(&crates);
    println!();
    if violations.is_empty() {
        println!("OK: {} crates, no layering violations.", crates.len());
        Ok(())
    } else {
        println!("{} violation(s):", violations.len());
        for v in &violations {
            println!("  - {v}");
        }
        Err(format!("{} layering violation(s)", violations.len()))
    }
}

/// Workspace packages that must build for wasm32: all L0–L5 crates, the egui
/// shell, and the web app and its plug-in worker (their wasm-only code is compiled by nothing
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
            Some(layers::Class::Layer(l)) => l <= 5 || layers::short_name(&c.name) == "ui-egui",
            Some(layers::Class::Standalone) => true,
            _ => matches!(layers::short_name(&c.name), "web" | "plugin-worker"),
        })
        .map(|c| {
            let id = ids.get(c.name.as_str()).ok_or_else(|| format!("cargo metadata: no package id for {}", c.name))?.to_string();
            Ok((c.name, id))
        })
        .collect()
}

/// One `cargo check` over the whole wasm set: the crates share one build, and `--keep-going`
/// reports every crate that fails rather than only the first.
fn cmd_wasm() -> Result<(), String> {
    let set = wasm_set()?;
    let mut c = cargo();
    c.args(["check", "--target", "wasm32-unknown-unknown", "--keep-going"]);
    for (_, id) in &set {
        c.args(["-p", id]);
    }
    let names: Vec<&str> = set.iter().map(|(name, _)| name.as_str()).collect();
    cache_units::run(c, &format!("cargo check --target wasm32-unknown-unknown --keep-going ({} crates: {})", set.len(), names.join(", ")))
}

/// Whether `cargo nextest` is installed.
fn has_nextest() -> bool {
    cargo().args(["nextest", "--version"]).output().is_ok_and(|o| o.status.success())
}

/// The workspace's unit and integration tests, without examples (clippy still checks those).
/// nextest runs each test in its own process, in parallel across all test binaries.
fn cmd_test() -> Result<(), String> {
    test_packages(&["--workspace".to_owned()], "--workspace", None)
}

/// The test targets that [`test_packages`] runs and `ci warm` builds.
const TARGETS: [&str; 3] = ["--lib", "--bins", "--tests"];

/// The archive path when `gate.yml` passes a prebuilt nextest archive to a shard leg.
fn nextest_archive_file() -> Option<PathBuf> {
    std::env::var_os("NEXTEST_ARCHIVE_FILE").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Builds the `cargo nextest` subcommand arguments for `sub` (`list` or `run`): from `archive`
/// when prebuilt (`--archive-file <archive> --workspace-remap .`), else selecting `select` and
/// [`TARGETS`].
fn nextest_args(sub: &str, archive: Option<&Path>, select: &[String]) -> Vec<String> {
    let mut args = vec!["nextest".to_owned(), sub.to_owned()];
    if let Some(archive) = archive {
        args.push("--archive-file".to_owned());
        args.push(archive.to_string_lossy().into_owned());
        args.push("--workspace-remap".to_owned());
        args.push(".".to_owned());
    } else {
        args.extend(select.iter().cloned());
        args.extend(TARGETS.iter().map(|s| (*s).to_owned()));
    }
    args
}

/// [`cmd_test`] for the packages `select` picks (`--workspace` or `-p` ids), shown as `shown`;
/// with `part`, only that part's share of their tests (xtask/src/shards.rs), which needs nextest.
/// When `NEXTEST_ARCHIVE_FILE` is set, tests run from that prebuilt archive without compiling.
/// A part runs its counted share, then its pinned tests, each with nextest's default thread count.
/// Every run finishes before the first error is returned.
fn test_packages(select: &[String], shown: &str, part: Option<shards::Part>) -> Result<(), String> {
    let archive = nextest_archive_file();
    let source = if archive.is_some() { "--archive-file" } else { shown };
    if let Some(part) = part {
        if !has_nextest() {
            return Err(format!("cargo nextest run {source}: a shard that runs part of a crate's tests needs cargo-nextest"));
        }
        let mut c = cargo();
        c.args(nextest_args("list", archive.as_deref(), select)).args(["--color", "never", "--message-format", "json"]);
        let out = c.stderr(Stdio::inherit()).output().map_err(|e| format!("cargo nextest list {source}: failed to spawn: {e}"))?;
        if !out.status.success() {
            return Err(format!("cargo nextest list {source}: exited with {}", out.status));
        }
        let missing = part.missing_pins(&String::from_utf8_lossy(&out.stdout)).map_err(|e| format!("cargo nextest list {source}: {e}"))?;
        if !missing.is_empty() {
            return Err(format!(
                "cargo nextest list {source}: no test has the full name of pinned test(s) {} (update `pinned` in xtask/src/shards.rs)",
                missing.join(", ")
            ));
        }
        let command = |args: Vec<String>| {
            let mut c = cargo();
            c.args(nextest_args("run", archive.as_deref(), select)).args(&args);
            let quoted = args.iter().map(|a| if a.contains(' ') { format!("'{a}'") } else { a.clone() }).collect::<Vec<_>>().join(" ");
            let label = if archive.is_some() {
                format!("cargo nextest run --archive-file {quoted}")
            } else {
                format!("cargo nextest run {shown} --lib --bins --tests {quoted}")
            };
            (c, label)
        };
        let mut result = Ok(());
        for args in part.runs() {
            let (c, what) = command(args);
            result = result.and(run(c, &what));
        }
        return result;
    }
    let mut c = cargo();
    if archive.is_some() || has_nextest() {
        if archive.is_some() && !has_nextest() {
            return Err("cargo nextest run --archive-file: cargo-nextest is required when NEXTEST_ARCHIVE_FILE is set".into());
        }
        c.args(nextest_args("run", archive.as_deref(), select));
        let label =
            if archive.is_some() { "cargo nextest run --archive-file".to_owned() } else { format!("cargo nextest run {shown} --lib --bins --tests") };
        run(c, &label)
    } else {
        eprintln!("note: cargo-nextest is not installed; running cargo test (cargo install cargo-nextest for faster runs)");
        c.arg("test").args(select).args(TARGETS);
        run(c, &format!("cargo test {shown} --lib --bins --tests"))
    }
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

/// The `ci` steps that build and run tests of the whole workspace; `ci shard` runs them per shard.
const TEST_STEPS: [&str; 3] = ["test", "doctests", "i18n-report"];

/// `cargo xtask ci`: each step in turn, stopping at the first that fails; the summary names the
/// steps that passed and, after a failure, the one that failed and those skipped.
fn cmd_ci() -> Result<(), String> {
    run_steps(&ci_steps())
}

/// `cargo xtask ci shard`: shard `GATE_SHARD` of `GATE_SHARDS` (1-based, as the shared gate
/// workflow sets them). A test shard runs the shard checks, then the tests and doctests of its
/// crates, and the i18n report where it tests vectorcraft-ui-egui; a part of a split runs its
/// share of the tests, and only part 1 the doctests and the report. The checks shard runs every
/// other `ci` step and the shard checks.
fn cmd_ci_shard() -> Result<(), String> {
    let number = |key: &str| -> Result<usize, String> {
        let value = std::env::var(key).map_err(|_| format!("ci shard: {key} is not set (the gate workflow sets it)"))?;
        value.trim().parse().map_err(|_| format!("ci shard: {key} is `{value}`, not a number"))
    };
    let (shard, count) = (number("GATE_SHARD")?, number("GATE_SHARDS")?);
    if count != shards::GROUPS.len() {
        return Err(format!(
            "ci shard: GATE_SHARDS is {count}, and xtask/src/shards.rs has {} shards (test-shards in .github/workflows/ci.yml)",
            shards::GROUPS.len()
        ));
    }
    if !(1..=count).contains(&shard) {
        return Err(format!("ci shard: GATE_SHARD is {shard}, not 1 to {count}"));
    }
    let archive = nextest_archive_file();
    let checked = shard_plan(archive.is_some(), shards::assigned, shards::run)?;
    let mut steps: Vec<Step> = Vec::new();
    match &checked[shard - 1] {
        shards::Shard::Tests(crates, part) => {
            let names = shards::names(crates);
            let share = part.map(|p| format!(" (part {} of {})", p.index, p.split.parts())).unwrap_or_default();
            eprintln!("ci shard {shard}/{count}: the tests of {names}{share}");
            let select = shards::select(crates);
            let shown = crates.iter().map(|m| format!("-p {}", m.name)).collect::<Vec<_>>().join(" ");
            let part = *part;
            let (s, w) = (select.clone(), shown.clone());
            steps.push(("test", Box::new(move || test_packages(&s, &w, part))));
            // The doctests and the i18n report run once, on a split's first part. When running from
            // a prebuilt archive, doctests run in the build job (`ci doctests`), where `target/` is warm.
            let first = part.is_none_or(|p| p.is_first());
            if first && archive.is_none() {
                let c = crates.clone();
                steps.push(("doctests", Box::new(move || doctest_packages(&c))));
            }
            if first && crates.iter().any(|m| m.name == "vectorcraft-ui-egui") {
                steps.push(("i18n-report", Box::new(move || i18n_report_packages(&select, &shown))));
            }
        }
        shards::Shard::Checks => {
            eprintln!("ci shard {shard}/{count}: the ci steps other than the tests");
            steps.extend(ci_steps().into_iter().filter(|(name, _)| !TEST_STEPS.contains(name)));
        }
    }
    run_steps(&steps)
}

/// Loads shard assignments without `cargo tree` feature validation when `archive_backed` is true.
fn shard_plan<F1, F2>(archive_backed: bool, load_assigned: F1, run_checked: F2) -> Result<Vec<shards::Shard>, String>
where
    F1: FnOnce() -> Result<Vec<shards::Shard>, String>,
    F2: FnOnce() -> Result<Vec<shards::Shard>, String>,
{
    if archive_backed { load_assigned() } else { run_checked() }
}

/// `cargo xtask ci checks`: the non-test `ci` steps and shard-split validation, for `gate.yml`'s
/// `lint-command`.
fn cmd_ci_checks() -> Result<(), String> {
    shards::run()?;
    let steps: Vec<Step> = ci_steps().into_iter().filter(|(name, _)| !TEST_STEPS.contains(name)).collect();
    run_steps(&steps)
}

/// `cargo xtask ci archive`: builds every test shard once and writes one nextest archive per shard
/// to `$NEXTEST_ARCHIVE_DIR/<k>/$NEXTEST_ARCHIVE_NAME` (`gate.yml` with `shard-archives: true`).
fn cmd_ci_archive() -> Result<(), String> {
    let dir = std::env::var("NEXTEST_ARCHIVE_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .ok_or("ci archive: NEXTEST_ARCHIVE_DIR is not set (the gate workflow sets it)")?;
    let name = std::env::var("NEXTEST_ARCHIVE_NAME")
        .ok()
        .filter(|v| !v.is_empty())
        .ok_or("ci archive: NEXTEST_ARCHIVE_NAME is not set (the gate workflow sets it)")?;
    let count: usize = std::env::var("GATE_SHARDS")
        .map_err(|_| "ci archive: GATE_SHARDS is not set (the gate workflow sets it)".to_owned())?
        .trim()
        .parse()
        .map_err(|_| "ci archive: GATE_SHARDS is not a number".to_owned())?;
    if count != shards::GROUPS.len() {
        return Err(format!(
            "ci archive: GATE_SHARDS is {count}, and xtask/src/shards.rs has {} shards (test-shards in .github/workflows/ci.yml)",
            shards::GROUPS.len()
        ));
    }
    if !has_nextest() {
        return Err("ci archive: cargo-nextest is required".into());
    }
    cache_units::record_xtask()?;
    let checked = shards::run()?;
    let dir = PathBuf::from(dir);
    for (idx, shard) in checked.iter().enumerate() {
        let k = idx + 1;
        let dest = dir.join(k.to_string()).join(&name);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("ci archive: create {}: {e}", parent.display()))?;
        }
        match shard {
            shards::Shard::Tests(crates, part) => {
                if let Some(p) = part.filter(|p| !p.is_first()) {
                    // Later parts of a split run the exact same binaries as part 1.
                    let first_k = k - (p.index - 1);
                    let src = dir.join(first_k.to_string()).join(&name);
                    if std::fs::hard_link(&src, &dest).is_err() {
                        std::fs::copy(&src, &dest).map_err(|e| format!("ci archive: copy {} -> {}: {e}", src.display(), dest.display()))?;
                    }
                    eprintln!("ci archive shard {k}/{count}: linked from shard {first_k} ({})", dest.display());
                    continue;
                }
                let (c, what) = warm_tests(crates);
                cache_units::run(c, &what)?;
                let select = shards::select(crates);
                let shown = shards::names(crates);
                let mut archive_cmd = cargo();
                archive_cmd.args(["nextest", "archive"]).args(&select).args(TARGETS).arg("--archive-file").arg(&dest);
                run(archive_cmd, &format!("cargo nextest archive --lib --bins --tests ({shown}) -> {}", dest.display()))?;
            }
            shards::Shard::Checks => return Err(format!("ci archive: shard {k} is Checks, expected only test shards")),
        }
    }
    Ok(())
}

/// `cargo xtask ci warm`: for each test shard, builds its crates' library, binary and integration
/// tests without running them, then builds what the checks shard builds, so one dependency-cache
/// entry holds the dependencies of every shard with the features that shard builds them with (cargo
/// resolves features over the packages each command selects). The test builds select the same
/// targets as the test shards ([`TARGETS`]), so the cache also holds the test executables the
/// shards run, and cargo does not warn (`cargo::unused_dependencies`) about a dev-dependency that
/// only an integration test uses.
///
/// In a leg that saves the cache, every build records its units in `CRAFT_CACHE_UNITS`
/// (xtask/src/cache_units.rs), xtask's own build included.
fn cmd_ci_warm() -> Result<(), String> {
    cache_units::record_xtask()?;
    let checked = shards::run()?;
    let mut steps: Vec<Step> = Vec::new();
    for shard in checked {
        // A split's later parts build the same tests as its first.
        if let shards::Shard::Tests(crates, part) = shard {
            if part.is_some_and(|p| !p.is_first()) {
                continue;
            }
            steps.push((
                "build tests",
                Box::new(move || {
                    let (c, what) = warm_tests(&crates);
                    cache_units::run(c, &what)
                }),
            ));
        }
    }
    steps.push((
        "clippy",
        Box::new(|| {
            let mut c = cargo();
            c.args(["clippy", "--workspace", "--all-targets", "--keep-going"]);
            cache_units::run(c, "cargo clippy --workspace --all-targets --keep-going")
        }),
    ));
    steps.push((
        "no-bundled-fonts",
        Box::new(|| {
            let mut c = cargo();
            c.args(["test", "-p", "vectorcraft-text", "--no-default-features", "--test", "without_bundled_fonts", "--no-run"]);
            cache_units::run(c, "cargo test -p vectorcraft-text --no-default-features --test without_bundled_fonts --no-run")?;
            let mut c = cargo();
            c.args(["clippy", "-p", "vectorcraft-ui-egui", "--no-default-features", "--all-targets"]);
            cache_units::run(c, "cargo clippy -p vectorcraft-ui-egui --no-default-features --all-targets")?;
            let mut c = cargo();
            c.args(["test", "-p", "vectorcraft-ui-egui", "--no-default-features", "--test", "install_fonts", "--no-run"]);
            cache_units::run(c, "cargo test -p vectorcraft-ui-egui --no-default-features --test install_fonts --no-run")
        }),
    ));
    steps.push(("wasm", Box::new(cmd_wasm)));
    run_steps(&steps)
}

/// The command `ci warm` builds one test shard's tests with, and its description.
fn warm_tests(crates: &[shards::Member]) -> (Command, String) {
    let mut c = cargo();
    c.arg("test").args(shards::select(crates)).args(TARGETS).arg("--no-run");
    (c, format!("cargo test {} --no-run ({})", TARGETS.join(" "), shards::names(crates)))
}

/// Runs `steps` in turn, stopping at the first that fails; the summary names the steps that passed
/// and, after a failure, the one that failed and those skipped.
fn run_steps(steps: &[Step]) -> Result<(), String> {
    let mut done = Vec::new();
    for (name, f) in steps {
        eprintln!("\n=== ci: {name} ===");
        if let Err(e) = f() {
            println!("\nCI summary:");
            for d in &done {
                println!("  ok    {d}");
            }
            println!("  FAIL  {name}: {e}");
            for (n, _) in steps.iter().skip(done.len() + 1) {
                println!("  skip  {n}");
            }
            return Err(format!("ci failed at `{name}`"));
        }
        done.push(*name);
    }
    println!("\nCI summary: all {} steps passed ({})", done.len(), done.join(", "));
    Ok(())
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
                run(c, "cargo clippy --workspace --all-targets --keep-going -- -D warnings")
            }),
        ),
        ("test", Box::new(cmd_test)),
        ("doctests", Box::new(cmd_doctests)),
        (
            "no-bundled-fonts",
            Box::new(|| {
                // vectorcraft-text as embedders that bring their own fonts build it.
                let mut c = cargo();
                c.args(["test", "-p", "vectorcraft-text", "--no-default-features", "--test", "without_bundled_fonts"]);
                run(c, "cargo test -p vectorcraft-text --no-default-features --test without_bundled_fonts")?;
                // The egui panels and the MCP server as such an embedder builds them: nothing turns
                // the fonts back on.
                libraries_without_bundled_fonts()?;
                // The panels without their interface faces lint clean and still bind every family
                // they draw in.
                let mut c = cargo();
                c.args(["clippy", "-p", "vectorcraft-ui-egui", "--no-default-features", "--all-targets", "--", "-D", "warnings"]);
                run(c, "cargo clippy -p vectorcraft-ui-egui --no-default-features --all-targets -- -D warnings")?;
                let mut c = cargo();
                c.args(["test", "-p", "vectorcraft-ui-egui", "--no-default-features", "--test", "install_fonts"]);
                run(c, "cargo test -p vectorcraft-ui-egui --no-default-features --test install_fonts")
            }),
        ),
        ("pdf-deps", Box::new(|| pdf_deps::run(&root()))),
        ("assets", Box::new(|| assets::run(&root()))),
        ("brands", Box::new(|| brands::run(&root()))),
        ("cursors", Box::new(|| cursors::run(&root()))),
        ("test-lint", Box::new(|| test_lint::run(&root(), &[]))),
        ("i18n-report", Box::new(cmd_ci_i18n_report)),
        ("ui-commands", Box::new(|| ui_commands::run(&root(), true))),
        ("layers", Box::new(cmd_layers)),
        ("wasm", Box::new(cmd_wasm)),
    ]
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
    if let Some(archive) = nextest_archive_file() {
        let mut c = cargo();
        c.args(nextest_args("run", Some(&archive), select)).args(["--no-capture", "-E", "test(=i18n::tests::untranslated_report)"]);
        return run(c, "cargo nextest run --archive-file --no-capture -E 'test(=i18n::tests::untranslated_report)'");
    }
    let mut c = cargo();
    c.arg("test").args(select).args(["--lib", "--bins", "--tests", "--", "i18n::tests::untranslated_report", "--exact", "--nocapture"]);
    run(c, &format!("cargo test {shown} --lib --bins --tests -- i18n::tests::untranslated_report --exact --nocapture"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warm_builds_the_test_targets_the_shards_run() {
        let crates = [shards::Member { name: "a".into(), id: "path+file:///w/a#0.1.0".into(), version: "0.1.0".into(), doctests: true }];
        let (c, what) = warm_tests(&crates);
        let args: Vec<String> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["test", "-p", "path+file:///w/a#0.1.0", "--lib", "--bins", "--tests", "--no-run"]);
        for target in TARGETS {
            assert!(args.iter().any(|a| a == target), "ci warm does not build {target}");
        }
        assert_eq!(what, "cargo test --lib --bins --tests --no-run (a)");
    }

    #[test]
    fn nextest_args_uses_archive_when_present() {
        let select = vec!["-p".to_owned(), "a".to_owned()];
        assert_eq!(
            nextest_args("run", Some(Path::new("/tmp/a.tar.zst")), &select),
            ["nextest", "run", "--archive-file", "/tmp/a.tar.zst", "--workspace-remap", "."]
        );
        assert_eq!(nextest_args("list", None, &select), ["nextest", "list", "-p", "a", "--lib", "--bins", "--tests"]);
    }

    #[test]
    fn archive_backed_ci_shard_skips_full_shard_tree_validation() {
        let m = shards::Member { name: "a".into(), id: "path+file:///w/a#0.1.0".into(), version: "0.1.0".into(), doctests: true };
        let assigned = shard_plan(
            true,
            || Ok(vec![shards::Shard::Tests(vec![m.clone()], None)]),
            || panic!("shards::run must not be called when NEXTEST_ARCHIVE_FILE is set"),
        )
        .unwrap();
        assert_eq!(assigned, [shards::Shard::Tests(vec![m.clone()], None)]);

        let checked = shard_plan(
            false,
            || panic!("shards::assigned must not be called without NEXTEST_ARCHIVE_FILE"),
            || Ok(vec![shards::Shard::Tests(vec![m.clone()], None)]),
        )
        .unwrap();
        assert_eq!(checked, [shards::Shard::Tests(vec![m], None)]);
    }
}
