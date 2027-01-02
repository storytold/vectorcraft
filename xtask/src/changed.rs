//! `cargo xtask ci changed <commit>`: the tests of the crates that a pull request changes, without the
//! crates that depend on them. `.github/workflows/light-tests.yml` runs it, on each push to a pull
//! request and for a push with `[skip ci]` once it is started by hand (pr-tests.yml). The groups of
//! the full CI (xtask/src/gate_groups.rs) also test every crate the changes reach.
//!
//! A crate is selected when it owns a changed file, or declares a read of one in its Cargo.toml
//! (`[package.metadata.craft] reads`). A file that a crate takes from another one with `include!` or
//! `#[path]` has to be declared there: craft-common-actions' `select-platforms`, which selects the
//! tests of the full CI, fails when it is not.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::process::Command;

use serde_json::Value;

use crate::gate_groups::{GATE_GROUPS, Selection};
use crate::shards::{self, Group, Member};
use crate::test_report::{self, Report};
use crate::test_times::{self, NewFunction};
use crate::time_limit::{self, Limit, Seen, Stop};

/// The profile of .config/nextest.toml that runs every test.
const PROFILE: &str = "changed-crates";

/// Names the file that gets the result as one line of text: the commit status of a dispatched run.
const RESULT_ENV: &str = "LIGHT_TESTS_RESULT";

/// The longest selection that runs, in the minutes of [`estimate`]. A slower runner has 10 more until
/// the limit of light-tests.yml.
const MAX_MINUTES: usize = 40;

/// The minutes that the crates of a group of ci.yml take on GitHub's runner.
struct Cost {
    group: &'static str,
    /// The build and the tests of one crate, when main's cache entry has the libraries it uses.
    own: usize,
    /// The build of those libraries, once for all crates, when a library of [`below_engine`] changed
    /// and the cache entry's builds of them are of no use.
    libraries: usize,
}

/// The groups with the crates that take longest. The numbers are from the light tests of 2026-12-30,
/// which all restored main's cache entry, and from main's CI run 52689296537:
///
/// - Run 52698288134 changed the libraries of vectorcraft-doc, -engine and -ui-egui. The 23 libraries
///   below the engine took 8 minutes, the engine and the interface with their tests 42 more.
/// - Run 52698291579 took 37 minutes to build 7 crates with the engine and 2 of its test crates, and
///   passed a quarter of their tests in 14.
/// - Run 52702074104 built the interface in 13 minutes, without a changed library below it, and ran
///   its tests in 16.
/// - On main, the engine and its tests took 15 minutes after the libraries, and its tests ran for 23.
///   The tests of its 5 test crates ran for 15 together, and those of the interface's 3 for 12.
const COSTS: [Cost; 4] = [
    Cost { group: "engine", own: 38, libraries: 8 },
    Cost { group: "engine-tests", own: 10, libraries: 8 },
    Cost { group: "interface", own: 30, libraries: 22 },
    Cost { group: "interface-tests", own: 10, libraries: 22 },
];

/// The entry of [`COSTS`] for `krate`; any other crate takes about a minute.
fn cost(krate: &str) -> Option<&'static Cost> {
    let names = |g: &Group| matches!(g, Group::Targets(lists) if lists.iter().any(|(_, crates)| crates.contains(&krate)));
    COSTS.iter().find(|c| GATE_GROUPS.iter().any(|g| g.name == c.group && names(&g.group)))
}

/// About how many minutes the build and the tests of `crates` take together; `rebuilt` when a library
/// of [`below_engine`] changed.
fn estimate(crates: &[&Place], rebuilt: bool) -> usize {
    let costs = || crates.iter().map(|p| cost(&p.member.name));
    let own: usize = costs().map(|c| c.map_or(1, |c| c.own)).sum();
    let libraries = costs().flatten().map(|c| c.libraries).max().unwrap_or(0);
    own + if rebuilt { libraries } else { 0 }
}

/// The names of the workspace crates that the library of vectorcraft-engine is built from, without
/// itself; `meta` is `cargo metadata`'s output.
fn below_engine(meta: &Value) -> HashSet<&str> {
    let packages: HashMap<&str, &Value> = meta["packages"].as_array().into_iter().flatten().filter_map(|p| Some((p["name"].as_str()?, p))).collect();
    let mut found = HashSet::new();
    let mut open = vec!["vectorcraft-engine"];
    while let Some(package) = open.pop().and_then(|name| packages.get(name).copied()) {
        for dependency in package["dependencies"].as_array().into_iter().flatten().filter(|d| d["kind"] != "dev") {
            if let Some(name) = dependency["name"].as_str().filter(|name| packages.contains_key(name))
                && found.insert(name)
            {
                open.push(name);
            }
        }
    }
    found
}

/// `file` holds only tests, by its name or its folder, so its change leaves the crate's library as it
/// is in the cache.
fn only_tests(file: &str) -> bool {
    file.split('/').any(|part| {
        let name = part.strip_suffix(".rs").unwrap_or(part);
        name == "tests" || name == "benches" || name.starts_with("tests_") || name.ends_with("_tests")
    })
}

/// What the changes of a pull request need.
#[derive(Debug, PartialEq, Eq)]
enum Plan {
    /// No crate owns or reads a changed file.
    Nothing,
    /// The change is too large to test here, and why.
    FullCi(String),
    /// The tests of `run`. The crates of `left` only read a changed file, and do not fit beside `run`.
    Crates { run: Vec<Member>, left: Vec<Member> },
}

/// A workspace member and where its files are, as paths of the repository.
struct Place {
    member: Member,
    folder: String,
    reads: Vec<String>,
}

/// `path` is `folder` or is in it.
fn within(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder.trim_end_matches('/')).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The members of `cargo metadata` output `meta` with their folders and declared reads.
fn places(meta: &Value) -> Result<Vec<Place>, String> {
    let clean = |v: &Value| v.as_str().map(|p| p.replace('\\', "/"));
    let root = clean(&meta["workspace_root"]).ok_or("cargo metadata names no `workspace_root`")?;
    shards::members(meta)?
        .into_iter()
        .map(|member| {
            let package = meta["packages"].as_array().into_iter().flatten().find(|p| p["id"].as_str() == Some(&member.id));
            let manifest = package.and_then(|p| clean(&p["manifest_path"]));
            let folder = manifest.as_deref().and_then(|m| m.strip_prefix(&root)?.strip_prefix('/')?.strip_suffix("/Cargo.toml"));
            let folder = folder.ok_or_else(|| format!("cargo metadata: {} is not in a folder of {root}", member.name))?.to_owned();
            let reads = package.and_then(|p| p["metadata"]["craft"]["reads"].as_array());
            let reads = reads.into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
            Ok(Place { member, folder, reads })
        })
        .collect()
}

/// A change of `file` can change the build or the test run of every crate.
fn reaches_every_crate(file: &str) -> bool {
    matches!(file, "Cargo.toml" | "rust-toolchain" | "rust-toolchain.toml") || file.starts_with(".cargo/") || file.starts_with(".config/")
}

/// What a change of `files` (paths of the repository) needs; `meta` is `cargo metadata`'s output.
fn plan(files: &[String], meta: &Value) -> Result<Plan, String> {
    if let Some(file) = files.iter().find(|f| reaches_every_crate(f)) {
        return Ok(Plan::FullCi(format!("{file} reaches every crate")));
    }
    let places = places(meta)?;
    // A member can be in the folder of another one, and a file is then the inner one's.
    let owner = |file: &String| places.iter().filter(|p| within(file, &p.folder)).max_by_key(|p| p.folder.len()).map(|p| &p.member.id);
    let owners: BTreeSet<&String> = files.iter().filter_map(owner).collect();
    let reads = |p: &Place| p.reads.iter().any(|r| files.iter().any(|f| within(f, r)));
    let (mut run, others): (Vec<&Place>, Vec<&Place>) = places.iter().partition(|p| owners.contains(&p.member.id));
    let readers: Vec<&Place> = others.into_iter().filter(|p| reads(p)).collect();
    if run.is_empty() && readers.is_empty() {
        // The versions of the dependencies reach every crate. Beside other changes the lockfile
        // only follows them, so those crates are tested.
        let lockfile = files.iter().any(|f| f == "Cargo.lock");
        return Ok(if lockfile { Plan::FullCi("Cargo.lock reaches every crate".into()) } else { Plan::Nothing });
    }
    let libraries: HashSet<&String> = files.iter().filter(|f| !only_tests(f)).filter_map(owner).collect();
    let below = below_engine(meta);
    let rebuilt = run.iter().any(|p| below.contains(p.member.name.as_str()) && libraries.contains(&p.member.id));
    let total = estimate(&run, rebuilt);
    if total > MAX_MINUTES {
        let crates = counted(run.len(), "changed crate");
        return Ok(Plan::FullCi(format!("the build and the tests of {crates} take about {total} minutes, over the limit of {MAX_MINUTES}")));
    }
    // The crates with a changed file come first, so a support file that many crates include does not
    // keep the tests of the change itself from running.
    let mut left = Vec::new();
    for reader in readers {
        run.push(reader);
        if estimate(&run, rebuilt) > MAX_MINUTES {
            left.extend(run.pop());
        }
    }
    let members = |places: Vec<&Place>| places.into_iter().map(|p| p.member.clone()).collect();
    Ok(Plan::Crates { run: members(run), left: members(left) })
}

/// `n` with separators for the thousands.
pub fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut text = String::new();
    for (at, digit) in digits.char_indices() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// `n` things called `noun`.
fn counted(n: usize, noun: &str) -> String {
    format!("{} {noun}{}", grouped(n), if n == 1 { "" } else { "s" })
}

/// The files that differ between the working tree of the repository `root` and the commit it left
/// `base` at: what a pull request changes, when HEAD is its merge with `base` or its own head. Files
/// that git does not track are not among them.
fn changed_files(root: &Path, base: &str) -> Result<Vec<String>, String> {
    let out = git_diff(root, base, &["--name-only", "-z"], &[])?;
    Ok(out.split(|b| *b == 0).filter(|p| !p.is_empty()).map(|p| String::from_utf8_lossy(p).into_owned()).collect())
}

/// What `git diff` prints with `options` for the changes of `paths`, or of every file without them,
/// since the commit where the working tree of `root` left `base`.
fn git_diff(root: &Path, base: &str, options: &[&str], paths: &[&str]) -> Result<Vec<u8>, String> {
    let what = format!("git diff --merge-base {base}");
    let mut c = Command::new("git");
    c.current_dir(root).args(["-c", "core.quotePath=false", "diff", "--no-renames"]).args(options);
    c.args(["--merge-base", "--end-of-options", base, "--"]).args(paths);
    let out = c.output().map_err(|e| format!("{what}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{what}: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(out.stdout)
}

/// The functions that the changes of [`changed_files`] add to Rust files, with the packages of `meta`,
/// `cargo metadata`'s output, that own or read the file.
fn new_functions(root: &Path, base: &str, meta: &Value) -> Result<Vec<NewFunction>, String> {
    let options = ["--unified=0", "--no-color", "--no-ext-diff", "--no-textconv", "--src-prefix=a/", "--dst-prefix=b/"];
    let diff = git_diff(root, base, &options, &["*.rs"])?;
    let places = places(meta)?;
    let packages = |file: &str| {
        let uses = |p: &&Place| within(file, &p.folder) || p.reads.iter().any(|r| within(file, r));
        places.iter().filter(uses).map(|p| p.member.name.clone()).collect()
    };
    let diff = String::from_utf8_lossy(&diff);
    let added = test_times::added_functions(&diff).into_iter();
    Ok(added.map(|(file, name)| NewFunction { name: name.to_owned(), file: file.to_owned(), packages: packages(file) }).collect())
}

/// The result of the tests of `crates` crates in a few words, with the number `left` of those that
/// did not fit. The failures come first, because a commit status holds 140 characters.
fn result_text(tests: &Report, tests_ok: bool, doctests_ok: bool, crates: usize, left: usize) -> String {
    let passed = format!("{} passed in {}", grouped(tests.ran.saturating_sub(tests.failed.len())), counted(crates, "crate"));
    let mut parts = Vec::new();
    if !tests.failed.is_empty() {
        parts.push(format!("{} failed: {}", grouped(tests.failed.len()), tests.failed.join(", ")));
    } else if !tests_ok {
        parts.push("The test run failed; its log says why".to_owned());
    }
    if !doctests_ok {
        parts.push("A documentation test failed".to_owned());
    }
    parts.push(passed);
    parts.extend(early_text(tests.early_tests()));
    if left > 0 {
        parts.push(format!("the full CI tests {} more", grouped(left)));
    }
    parts.join("; ")
}

/// The words for the `count` tests that ended early, when there is one.
fn early_text(count: usize) -> Option<String> {
    (count > 0).then(|| format!("{} ended early", counted(count, "test")))
}

/// The words for the tests of `new` that took long in the run of `tests`, when there is one.
fn long_text(tests: &Report, new: &[NewFunction]) -> Option<String> {
    let long = test_times::long_new_tests(&tests.times, new);
    let named: Vec<String> = long.iter().map(|t| format!("{} ({:.1} s)", t.name(), t.taken.as_secs_f64())).collect();
    let take = if long.len() == 1 { "takes" } else { "take" };
    let limit = test_times::LONG.as_secs();
    (!long.is_empty()).then(|| format!("{} {take} over {limit} seconds: {}", counted(long.len(), "new test"), named.join(", ")))
}

/// The result `text` with the parts `more` behind it.
fn joined(text: String, more: impl IntoIterator<Item = String>) -> String {
    std::iter::once(text).chain(more).collect::<Vec<_>>().join("; ")
}

/// Prints the result `text`, and writes it to the file that [`RESULT_ENV`] names.
fn tell(text: &str) -> Result<(), String> {
    eprintln!("ci changed: {text}");
    match std::env::var_os(RESULT_ENV).filter(|f| !f.is_empty()) {
        Some(file) => std::fs::write(&file, format!("{text}\n")).map_err(|e| format!("{}: {e}", Path::new(&file).display())),
        None => Ok(()),
    }
}

/// `cargo xtask ci changed <commit> [list]`; `list` only prints the crates.
pub fn run(args: &[&str]) -> Result<(), String> {
    let (base, list) = match *args {
        [base] => (base, false),
        [base, "list"] => (base, true),
        _ => return Err(format!("`ci changed {}` is not a command: it takes the commit to compare with, then `list` or nothing", args.join(" "))),
    };
    let limit = Limit::from_env()?;
    let meta = crate::metadata()?;
    let files = changed_files(&crate::root(), base)?;
    let (crates, left) = match plan(&files, &meta)? {
        Plan::Nothing => return tell(&format!("No tests to run: none of the {} is in a crate", counted(files.len(), "changed file"))),
        Plan::FullCi(why) => return tell(&format!("Not run here, the full CI tests it: {why}")),
        Plan::Crates { run, left } => (run, left),
    };
    eprintln!("ci changed: the tests of {}", shards::names(&crates));
    if !left.is_empty() {
        eprintln!("ci changed: left to the full CI, because they only read a changed file and do not fit: {}", shards::names(&left));
    }
    if list {
        return Ok(());
    }
    let new = new_functions(&crate::root(), base, &meta)?;
    test(crates, left.len(), &new, &meta, limit)
}

/// Tells the result of a build or a test run that reached `limit`, `seen` in its output. It fails
/// only when something failed before, or when `more`, the result of [`more_of_stopped`], did.
fn stopped(seen: &Seen, limit: Limit, more: Result<Vec<String>, String>) -> Result<(), String> {
    let result = stopped_result(seen.result(limit.minutes), more);
    let (Ok(text) | Err(text)) = &result;
    tell(text)?;
    result.map(|_| ())
}

/// The `result` of [`Seen::result`] with the parts `more` behind it.
fn stopped_result(result: Result<String, String>, more: Result<Vec<String>, String>) -> Result<String, String> {
    Ok(joined(result?, more?))
}

/// What `report`, the report of a test run that reached the limit, adds to its result: the number of
/// tests that ended early, which it lists, and those of `new` that took long. nextest writes the report
/// when it ends within the time it has left then.
fn more_of_stopped(report: Result<Option<Report>, String>, new: &[NewFunction]) -> Result<Vec<String>, String> {
    let why = match report {
        Ok(Some(tests)) => {
            tests.tell_early()?;
            return Ok(early_text(tests.early_tests()).into_iter().chain(long_text(&tests, new)).collect());
        }
        Ok(None) => "nextest wrote no report".to_owned(),
        Err(e) => e,
    };
    eprintln!("ci changed: the tests that skip something or take long are not known, because the run was stopped: {why}");
    Ok(Vec::new())
}

/// Builds and runs the tests and the doctests of `crates`, as the groups of the full CI do. The
/// build and the tests end at `limit`; the doctests take seconds. The result, which also has the
/// number `left` of crates that did not fit and the tests of `new` that took long, is written before
/// each step too, for a step that is stopped from outside.
fn test(crates: Vec<Member>, left: usize, new: &[NewFunction], meta: &Value, limit: Option<Limit>) -> Result<(), String> {
    if !crate::has_nextest() {
        return Err("ci changed: cargo-nextest is not installed".into());
    }
    let count = crates.len();
    let selection = Selection::with_app(crates, meta)?;
    tell(&format!("The build of the tests in {} did not finish; its log says why", counted(count, "crate")))?;
    let lock = crate::rustc_lock::lock_folder()?;
    let built = crate::group_build(&selection, lock.path()).and_then(|(c, what)| time_limit::run(c, &what, limit, Stop::Group));
    drop(lock);
    if let (Some(seen), Some(limit)) = (built?, limit) {
        return stopped(&seen, limit, Ok(Vec::new()));
    }
    tell(&format!("The tests in {} did not finish; their log says why", counted(count, "crate")))?;
    let report = test_report::File::new()?;
    let mut nextest = nextest(&selection);
    nextest.args(report.args());
    let ran = time_limit::run(nextest, &format!("cargo nextest run {}", selection.shown()), limit, Stop::Command);
    if let (Ok(Some(seen)), Some(limit)) = (&ran, limit) {
        return stopped(seen, limit, more_of_stopped(report.read(), new));
    }
    // The crates can have no test.
    let tests = report.read()?.unwrap_or_default();
    let ran = ran.map(|_| ()).and(tests.tell_early());
    let doctests = crate::group_doctests(&selection, &crate::members_without_library(meta)).map_or(Ok(()), |(c, what)| crate::run(c, &what));
    tell(&joined(result_text(&tests, ran.is_ok(), doctests.is_ok(), count, left), long_text(&tests, new)))?;
    ran.and(doctests)
}

/// The run of every test of `selection`, to the end; a crate without tests passes.
fn nextest(selection: &Selection) -> Command {
    let mut c = crate::group_nextest("run", selection);
    c.args(["--profile", PROFILE, "--no-tests", "pass"]);
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_report::{Early, Time};
    use serde_json::json;

    /// A `cargo metadata` output whose packages are `(name, folder, reads)`.
    fn workspace(packages: &[(&str, &str, &[&str])]) -> Value {
        let id = |name: &str| format!("path+file:///w/{name}#0.1.0");
        let package = |(name, folder, reads): &(&str, &str, &[&str])| {
            json!({
                "name": name, "id": id(name), "version": "0.1.0", "manifest_path": format!("C:\\w\\{}\\Cargo.toml", folder.replace('/', "\\")),
                "targets": [{"name": name, "kind": ["lib"]}], "metadata": {"craft": {"reads": reads}},
            })
        };
        json!({
            "workspace_root": "C:\\w", "workspace_members": packages.iter().map(|p| id(p.0)).collect::<Vec<_>>(),
            "packages": packages.iter().map(package).collect::<Vec<_>>(),
        })
    }

    fn planned(files: &[&str], meta: &Value) -> Plan {
        plan(&files.iter().map(|f| (*f).to_owned()).collect::<Vec<_>>(), meta).unwrap()
    }

    /// The names of the crates whose tests a change of `files` runs, and of those that do not fit,
    /// both sorted.
    fn split(files: &[&str], meta: &Value) -> (Vec<String>, Vec<String>) {
        let names = |crates: Vec<Member>| {
            let mut names: Vec<String> = crates.into_iter().map(|m| m.name).collect();
            names.sort_unstable();
            names
        };
        match planned(files, meta) {
            Plan::Crates { run, left } => (names(run), names(left)),
            other => panic!("{files:?}: {other:?}"),
        }
    }

    /// The crates of [`split`] that run, when all fit.
    fn chosen(files: &[&str], meta: &Value) -> Vec<String> {
        let (run, left) = split(files, meta);
        assert_eq!(left, [""; 0], "{files:?}");
        run
    }

    #[test]
    fn a_change_selects_the_crates_that_own_or_read_its_files() {
        let ws = workspace(&[
            ("shape", "crates/shape", &[]),
            ("shape-tests", "crates/shape-tests", &["crates/shape/src/support", "docs/guide.md"]),
            ("inner", "crates/shape/inner", &[]),
        ]);
        assert_eq!(chosen(&["crates/shape/src/lib.rs"], &ws), ["shape"]);
        assert_eq!(chosen(&["crates/shape/Cargo.toml", "Cargo.lock"], &ws), ["shape"]);
        assert_eq!(chosen(&["crates/shape/src/support/mod.rs"], &ws), ["shape", "shape-tests"]);
        assert_eq!(chosen(&["crates/shape/inner/src/lib.rs", "docs/guide.md"], &ws), ["inner", "shape-tests"]);
        // The folder of a crate, or of a read, is no prefix of another name.
        assert_eq!(chosen(&["crates/shape-tests/a.rs", "crates/shape/src/support.rs"], &ws), ["shape", "shape-tests"]);
        assert_eq!(planned(&["crates/shapes/a.rs", "docs/guide.md.txt"], &ws), Plan::Nothing);
    }

    #[test]
    fn docs_workflows_and_assets_run_nothing_and_the_build_setup_is_for_the_full_ci() {
        let ws = workspace(&[("shape", "crates/shape", &[])]);
        assert_eq!(planned(&["docs/development.md", ".github/workflows/ci.yml", "assets/logo.png"], &ws), Plan::Nothing);
        assert_eq!(planned(&[], &ws), Plan::Nothing);
        let files = ["Cargo.toml", "rust-toolchain.toml", "rust-toolchain", ".cargo/config.toml", ".config/nextest.toml"];
        for file in files {
            assert_eq!(planned(&["crates/shape/src/lib.rs", file], &ws), Plan::FullCi(format!("{file} reaches every crate")));
        }
        assert_eq!(planned(&["Cargo.lock", "docs/a.md"], &ws), Plan::FullCi("Cargo.lock reaches every crate".into()));
    }

    #[test]
    fn a_change_in_more_crates_than_fit_is_for_the_full_ci() {
        let names: Vec<(String, String)> = (0..=MAX_MINUTES).map(|n| (format!("small{n}"), format!("crates/small{n}"))).collect();
        let packages: Vec<(&str, &str, &[&str])> = names.iter().map(|(name, folder)| (name.as_str(), folder.as_str(), [].as_slice())).collect();
        let ws = workspace(&packages);
        let files: Vec<String> = names.iter().map(|(_, folder)| format!("{folder}/src/lib.rs")).collect();
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        assert_eq!(chosen(&files[1..], &ws).len(), MAX_MINUTES);
        assert_eq!(planned(&files, &ws), too_long(41, 41));
        let large = ["vectorcraft-engine", "vectorcraft-engine-tests-draw", "vectorcraft-ui-egui", "vectorcraft-ui-egui-tests-canvas"];
        assert_eq!(large.map(|krate| cost(krate).unwrap().own), [38, 10, 30, 10]);
        assert_eq!(["vectorcraft-graph", "vectorcraft-pdf"].map(|krate| cost(krate).is_none()), [true, true]);
    }

    /// The plan for a change of `crates` crates that takes about `minutes` minutes.
    fn too_long(crates: usize, minutes: usize) -> Plan {
        Plan::FullCi(format!("the build and the tests of {crates} changed crates take about {minutes} minutes, over the limit of 40"))
    }

    /// The changes of three pull requests: the light tests of the first two did not end in 52 minutes,
    /// and those of the third took 29.
    #[test]
    fn the_estimate_agrees_with_three_measured_runs() {
        let meta = crate::metadata().unwrap();
        let formats = [
            "crates/doc/src/graph.rs",
            "crates/engine/src/cmd/graph.rs",
            "crates/engine-tests-draw/src/cmd/graph/tests.rs",
            "crates/engine-tests-session/src/tests/variables.rs",
            "crates/eps/src/ai_editing/writer.rs",
            "crates/eps-read/src/lib.rs",
            "crates/graph/src/columns.rs",
        ];
        assert_eq!(planned(&formats, &meta), too_long(7, 70));
        let panel = ["crates/doc/src/action_studio.rs", "crates/engine/src/lib.rs", "crates/ui-egui/src/lib.rs", "crates/mcp/src/lib.rs"];
        assert_eq!(planned(&panel, &meta), too_long(4, 92));
        let device = ["crates/cut/src/device/tests.rs", "crates/ui-egui/src/lib.rs", "xtask/src/test_lint.rs"];
        assert_eq!(chosen(&device, &meta), ["vectorcraft-cut", "vectorcraft-ui-egui", "xtask"]);
    }

    /// A changed library below the engine is built again with all that use it; a changed test is not.
    #[test]
    fn a_library_below_the_engine_adds_the_build_of_those_above_it() {
        let meta = crate::metadata().unwrap();
        assert_eq!(planned(&["crates/cut/src/lib.rs", "crates/ui-egui/src/lib.rs"], &meta), too_long(2, 53));
        assert_eq!(planned(&["crates/doc/src/lib.rs", "crates/engine/src/lib.rs"], &meta), too_long(2, 47));
        assert_eq!(chosen(&["crates/doc/src/tests.rs", "crates/engine/src/lib.rs"], &meta), ["vectorcraft-doc", "vectorcraft-engine"]);
        let draw = ["crates/doc/src/lib.rs", "crates/engine-tests-draw/src/lib.rs"];
        assert_eq!(chosen(&draw, &meta), ["vectorcraft-doc", "vectorcraft-engine-tests-draw"]);
        // The engine's library does not use the interface, its own test helpers or this crate.
        let below = below_engine(&meta);
        let names = ["vectorcraft-doc", "vectorcraft-color", "vectorcraft-engine", "vectorcraft-testkit", "vectorcraft-ui-egui", "xtask"];
        assert_eq!(names.map(|name| below.contains(name)), [true, true, false, false, false, false]);
    }

    #[test]
    fn a_file_of_tests_is_known_by_its_name_or_folder() {
        let tests = ["crates/a/tests/b.rs", "crates/a/src/b/tests.rs", "crates/a/src/tests_b.rs", "crates/a/src/b_tests.rs", "crates/a/benches/b.rs"];
        assert_eq!(tests.map(only_tests), [true; 5]);
        assert_eq!(["crates/a/src/b.rs", "crates/a/src/contests.rs", "crates/a/Cargo.toml"].map(only_tests), [false; 3]);
    }

    #[test]
    fn a_new_test_runs_with_its_own_crate_and_not_with_the_crates_that_do_not_fit() {
        let meta = crate::metadata().unwrap();
        assert_eq!(chosen(&["crates/engine-tests-draw/src/lib.rs"], &meta), ["vectorcraft-engine-tests-draw"]);
        // The test crates of the interface include its support files. The one with a changed file runs,
        // and the other two do not fit beside it.
        let (run, left) = split(&["crates/ui-egui/src/tests/support/mod.rs", "crates/ui-egui-tests-canvas/src/lib.rs"], &meta);
        assert_eq!(run, ["vectorcraft-ui-egui", "vectorcraft-ui-egui-tests-canvas"]);
        assert_eq!(left, ["vectorcraft-ui-egui-tests-dialogs", "vectorcraft-ui-egui-tests-panels"]);
        // None of the engine's four fits beside the engine.
        let (run, left) = split(&["crates/engine/src/tests/support/cmd/graph.rs"], &meta);
        assert_eq!(run, ["vectorcraft-engine"]);
        let tests =
            ["vectorcraft-engine-tests-draw", "vectorcraft-engine-tests-files", "vectorcraft-engine-tests-paint", "vectorcraft-engine-tests-session"];
        assert_eq!(left, tests);
    }

    #[test]
    fn the_result_names_the_failed_tests_and_counts_the_others() {
        let failed = Report { ran: 1206, failed: vec!["a::fails".into(), "b::stops".into()], ..Report::default() };
        assert_eq!(result_text(&failed, false, true, 3, 0), "2 failed: a::fails, b::stops; 1,204 passed in 3 crates");
        let passed = Report { ran: 7, ..Report::default() };
        assert_eq!(result_text(&passed, true, true, 1, 2), "7 passed in 1 crate; the full CI tests 2 more");
        assert_eq!(result_text(&passed, true, false, 1, 0), "A documentation test failed; 7 passed in 1 crate");
        assert_eq!(result_text(&Report::default(), false, true, 1, 0), "The test run failed; its log says why; 0 passed in 1 crate");
        // A test that skips two things is one test.
        let early = ["a", "a", "b"].map(|test| Early { test: test.into(), why: "SKIPPED: x".into() });
        let some = Report { early: early.into(), ..passed };
        assert_eq!(result_text(&some, true, true, 1, 2), "7 passed in 1 crate; 2 tests ended early; the full CI tests 2 more");
    }

    /// The function `name` that a change adds to the crate `shape`.
    fn new_function(name: &str) -> NewFunction {
        NewFunction { name: name.into(), file: "crates/shape/src/a.rs".into(), packages: vec!["shape".into()] }
    }

    #[test]
    fn the_result_names_the_new_tests_that_take_long() {
        let times = [("shape a::draws", 5001), ("shape a::old", 90_000), ("shape a::reads", 61_500), ("shape a::quick", 10)];
        let times = times.map(|(test, millis)| Time::of(test, millis)).into();
        let tests = Report { ran: 4, times, ..Report::default() };
        let text = |names: &[&str]| long_text(&tests, &names.iter().map(|name| new_function(name)).collect::<Vec<_>>());
        assert_eq!(text(&["draws", "reads", "quick"]).unwrap(), "2 new tests take over 5 seconds: a::reads (61.5 s), a::draws (5.0 s)");
        assert_eq!(text(&["draws"]).unwrap(), "1 new test takes over 5 seconds: a::draws (5.0 s)");
        assert_eq!(text(&["quick"]), None);
    }

    #[test]
    fn large_numbers_have_separators() {
        assert_eq!([0, 999, 1000, 1_234_567].map(grouped), ["0", "999", "1,000", "1,234,567"]);
    }

    /// What the base changed after the branch left it is not the branch's change, and a moved file
    /// changes both of its folders.
    #[test]
    fn the_changes_are_those_since_the_branch_left_the_base() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            let mut c = Command::new("git");
            c.current_dir(root).args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"]).args(args);
            let out = c.output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        let write = |file: &str, text: &str| std::fs::write(root.join(file), text).unwrap();
        git(&["init", "--quiet", "--initial-branch=base"]);
        for file in ["edited", "moved", "theirs", "kept"] {
            write(file, file);
        }
        git(&["add", "."]);
        git(&["commit", "--quiet", "-m", "start"]);
        git(&["checkout", "--quiet", "-b", "branch"]);
        git(&["mv", "moved", "new name"]);
        git(&["commit", "--quiet", "-m", "move"]);
        git(&["checkout", "--quiet", "base"]);
        write("theirs", "changed");
        git(&["commit", "--quiet", "-am", "theirs"]);
        git(&["checkout", "--quiet", "branch"]);
        write("edited", "not committed");
        write("untracked", "");
        assert_eq!(changed_files(root, "base").unwrap(), ["edited", "moved", "new name"]);
        git(&["commit", "--quiet", "-am", "edit"]);
        git(&["merge", "--quiet", "--no-edit", "base"]);
        assert_eq!(changed_files(root, "base").unwrap(), ["edited", "moved", "new name"]);
        assert!(changed_files(root, "--output=x").unwrap_err().starts_with("git diff --merge-base --output=x: "));
        assert!(!root.join("x").exists());
        // A function in a new file, in a crate that another one reads. Only Rust files count.
        std::fs::create_dir_all(root.join("crates/shape/src")).unwrap();
        write("crates/shape/src/a.rs", "#[test]\nfn draws() {\n}\n");
        write("crates/shape/notes.md", "fn in_a_page() {\n");
        git(&["add", "."]);
        git(&["commit", "--quiet", "-m", "test"]);
        let shape: (&str, &str, &[&str]) = ("shape", "crates/shape", &[]);
        let ws = workspace(&[shape, ("reader", "crates/reader", &["crates/shape/src"]), ("other", "crates/other", &[])]);
        let packages = vec!["shape".into(), "reader".into()];
        assert_eq!(new_functions(root, "base", &ws).unwrap(), [NewFunction { packages, ..new_function("draws") }]);
    }

    #[test]
    fn other_words_are_refused() {
        let cases: [&[&str]; 3] = [&[], &["main", "tests"], &["main", "list", "x"]];
        for args in cases {
            assert!(run(args).unwrap_err().contains("is not a command"), "{args:?}");
        }
    }

    #[test]
    fn a_stopped_run_does_not_fail_because_its_report_is_missing() {
        let text = "Not finished in 45 minutes: 3 of 4 tests passed, none failed; the full CI tests it";
        let tests = Report { ran: 3, ..Report::default() };
        for report in [Ok(Some(tests)), Ok(None), Err("the report is cut".to_owned())] {
            assert_eq!(stopped_result(Ok(text.to_owned()), more_of_stopped(report, &[])), Ok(text.to_owned()));
        }
        let early = ["a", "a", "b"].map(|test| Early { test: test.into(), why: "SKIPPED: x".into() });
        let tests = Report { ran: 3, early: early.into(), times: vec![Time::of("shape a::draws", 7240)], ..Report::default() };
        let more = more_of_stopped(Ok(Some(tests)), &[new_function("draws")]);
        let expected = format!("{text}; 2 tests ended early; 1 new test takes over 5 seconds: a::draws (7.2 s)");
        assert_eq!(stopped_result(Ok(text.to_owned()), more), Ok(expected));
        let error = "The build misses a font".to_owned();
        assert_eq!(stopped_result(Ok(text.to_owned()), Err(error.clone())), Err(error));
    }

    #[test]
    fn the_nextest_profile_runs_every_test() {
        let config = include_str!("../../.config/nextest.toml").replace("\r\n", "\n");
        assert_eq!(config.matches("\n[profile.changed-crates]\nfail-fast = false\n").count(), 1);
        let meta = crate::metadata().unwrap();
        let graph = shards::members(&meta).unwrap().into_iter().filter(|m| m.name == "vectorcraft-graph").collect();
        let command = nextest(&Selection::with_app(graph, &meta).unwrap());
        let args: Vec<_> = command.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args[args.len() - 4..], ["--profile", PROFILE, "--no-tests", "pass"]);
    }

    /// The lines of the step called `name` in `job`, without its conditions.
    fn step<'a>(job: &[&'a str], name: &str) -> Vec<&'a str> {
        let start = format!("- name: {name}");
        let lines = job.iter().skip_while(|l| l.trim() != start).enumerate();
        lines.take_while(|(at, l)| *at == 0 || !l.starts_with("      - ")).map(|(_, l)| *l).filter(|l| !l.starts_with("        if: ")).collect()
    }

    /// The light tests find what the group jobs find in the cache: the same setup and the same
    /// CARGO_ variables, but they save nothing.
    #[test]
    fn the_light_tests_have_the_setup_of_the_groups() {
        let ci = include_str!("../../.github/workflows/ci.yml").replace("\r\n", "\n");
        let light = include_str!("../../.github/workflows/light-tests.yml").replace("\r\n", "\n");
        let (group, light) = (crate::gate_groups::job(&ci, "rest").unwrap(), crate::gate_groups::job(&light, "tests").unwrap());
        let env = |job: &[&str]| {
            job.iter().filter(|l| l.starts_with("      CARGO_") || l.starts_with("      RUST")).map(|l| (*l).to_owned()).collect::<Vec<_>>()
        };
        assert_eq!(env(&light), env(&group));
        assert_eq!(env(&light).len(), 4);
        let saves = ["          cache-save: ", "          writes: ", "          cold-build: "];
        let shared = |job: &[&str]| -> Vec<String> {
            step(job, "Setup").into_iter().filter(|l| !saves.iter().any(|s| l.starts_with(s))).map(str::to_owned).collect()
        };
        assert_eq!(shared(&light), shared(&group));
        let own: Vec<&str> = step(&light, "Setup").into_iter().filter(|l| saves.iter().any(|s| l.starts_with(s))).collect();
        assert_eq!(own, ["          cache-save: \"false\"", "          writes: \"false\""]);
        assert_eq!(step(&light, "Add swap"), step(&group, "Add swap"));
    }
}
