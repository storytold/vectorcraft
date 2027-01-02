//! `cargo xtask ci changed <commit>`: the tests of the crates that a pull request changes, without the
//! crates that depend on them. `.github/workflows/light-tests.yml` runs it, on each push to a pull
//! request and for a push with `[skip ci]` once it is started by hand (pr-tests.yml). The groups of
//! the full CI (xtask/src/gate_groups.rs) also test every crate the changes reach.
//!
//! A crate is selected when it owns a changed file, or declares a read of one in its Cargo.toml
//! (`[package.metadata.craft] reads`). A file that a crate takes from another one with `include!` or
//! `#[path]` has to be declared there: craft-common-actions' `select-platforms`, which selects the
//! tests of the full CI, fails when it is not.
//!
//! When all tests of these crates take too long together, [`choose`] takes what fits: the small crates,
//! then the tests that the pull request adds or edits in the large ones ([`changed_tests`]), then the
//! other tests of the large ones. The result counts the crates that are left to the full CI. In each
//! run, the tests that the pull request adds or edits come before all others.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::process::Command;

use serde_json::Value;

use crate::gate_groups::{GATE_GROUPS, Selection, compiled};
use crate::shards::{self, Group, Member};
use crate::test_lint::changed_tests::{self, ChangedTests};
use crate::test_report::{self, Report};
use crate::time_limit::{self, Limit, Part, Stop};

/// The profile of .config/nextest.toml for these runs.
const PROFILE: &str = "changed-crates";

/// Names the file that gets the result as one line of text: the commit status of a dispatched run.
const RESULT_ENV: &str = "LIGHT_TESTS_RESULT";

/// The longest build that [`plan`] chooses, in the minutes of [`Minutes`]. A build that reaches the 50
/// minutes of light-tests.yml leaves nothing tested, and the slowest of the measured builds took 10
/// more than their estimate. The engine and the interface are over this limit together: the one run
/// that built the tests of both took 50 minutes for it (52698288134).
const MAX_BUILD: usize = 39;

/// The longest build with its tests that [`plan`] chooses. A run that is slower than its estimate
/// reaches the limit of light-tests.yml in the unchanged tests, which come last.
const MAX_MINUTES: usize = 48;

/// The most minutes that the build and the tests of a small crate take, without its [`Libraries`].
const SMALL: usize = 5;

/// How many changed tests run in a minute. On main, run 53105474895 ran 454 tests of the interface and
/// 546 of the engine in a minute.
const TESTS_A_MINUTE: usize = 400;

/// The minutes that the tests of a crate take on GitHub's runner, without its [`Libraries`].
#[derive(Debug, PartialEq, Eq)]
struct Cost {
    /// The group of ci.yml that tests the crate.
    group: &'static str,
    /// The build of the tests.
    build: usize,
    /// The run of all of them.
    tests: usize,
}

/// What a crate takes that is in none of the groups of [`COSTS`]. In the light tests from 2026-12-30 to
/// 2027-01-01, the tests of such a crate ran for less than a minute.
const OTHER: Cost = Cost { group: "rest", build: 1, tests: 0 };

/// The groups with the crates that take longest. The numbers are from 192 light tests of these days and
/// from main's CI run 53105474895:
///
/// - The tests of the interface ran for 12 to 22 minutes, with 17 as the median, and for 20 on main.
///   Those of the engine ran for 9 to 15, with 11 as the median, and for 15 on main.
/// - The median for vectorcraft-ui-egui-tests-dialogs is 7 minutes, and 4 for the other two test crates
///   of the interface. It is 6 for vectorcraft-engine-tests-files, 2 for the other test crates of the
///   engine, and 1 to 4 for a crate of `formats`.
/// - With [`Cached::Dependencies`], 10 builds with the interface took 31 minutes on average (53057135502,
///   53089842148, 53051646543), and 9 with one of its test crates too took 32 (52986401692, 53025326606).
///   3 builds with the engine took 26 (53052893284, 53078901816), and 14 with one of its test crates and
///   1 to 5 small crates took 22 (52932605529, 52998675781).
const COSTS: [Cost; 5] = [
    Cost { group: "formats", build: 2, tests: 2 },
    Cost { group: "engine-tests", build: 4, tests: 4 },
    Cost { group: "interface-tests", build: 4, tests: 5 },
    Cost { group: "engine", build: 11, tests: 13 },
    Cost { group: "interface", build: 15, tests: 18 },
];

/// The cost of the tests of `krate`.
fn cost(krate: &str) -> &'static Cost {
    let names = |g: &Group| matches!(g, Group::Targets(lists) if lists.iter().any(|(_, crates)| crates.contains(&krate)));
    COSTS.iter().find(|c| GATE_GROUPS.iter().any(|g| g.name == c.group && names(&g.group))).unwrap_or(&OTHER)
}

/// The minutes that the libraries below the tests of a crate take to build on GitHub's runner. A run
/// builds them once for all of its crates.
#[derive(Debug, PartialEq, Eq)]
struct Libraries {
    /// With [`Cached::Libraries`].
    cached: usize,
    /// With [`Cached::Dependencies`].
    rebuilt: usize,
    /// With [`Cached::Nothing`].
    all: usize,
}

/// The libraries for vectorcraft-ui-egui and the crates that use it. The builds of 2 or 3 small crates took
/// 15 or 16 minutes with [`Cached::Libraries`] (52964884069, 52971440952), and 17 to 23 with
/// [`Cached::Dependencies`] (52927836339, 53126931885). With [`Cached::Nothing`], 3 builds with tests of the
/// interface took 42 to 47 minutes (53062063872, 52978976245), and 5 did not end in 50 (53060968520).
const FOR_INTERFACE: Libraries = Libraries { cached: 11, rebuilt: 14, all: 42 };

/// The libraries for vectorcraft-engine and the other crates that use it. The builds of 2 to 4 small crates
/// took 6 to 8 minutes with [`Cached::Libraries`] (53129941849, 53126068457), and 17 on average with
/// [`Cached::Dependencies`] (52917247143, 53136557688). With [`Cached::Nothing`], 6 builds took 31 to 46
/// minutes (53062641974, 52979728776, 52978225338).
const FOR_ENGINE: Libraries = Libraries { cached: 5, rebuilt: 13, all: 33 };

/// The libraries for any other crate. 21 builds took 4 minutes on average with [`Cached::Libraries`]
/// (53002900983, 52925989553), and 35 took 8 with [`Cached::Dependencies`] (53006644555, 52991889864). With
/// [`Cached::Nothing`], 6 builds took 16 to 29 minutes (53067303730, 53034723954).
const FOR_OTHERS: Libraries = Libraries { cached: 1, rebuilt: 5, all: 22 };

impl Libraries {
    fn minutes(&self, cached: Cached) -> usize {
        match cached {
            Cached::Libraries => self.cached,
            Cached::Dependencies => self.rebuilt,
            Cached::Nothing => self.all,
        }
    }
}

/// The libraries for the tests of `krate`; `meta` is `cargo metadata`'s output.
fn libraries(krate: &str, meta: &Value) -> &'static Libraries {
    let built = compiled(meta, &[krate], true);
    if built.contains("vectorcraft-ui-egui") {
        &FOR_INTERFACE
    } else if built.contains(ENGINE) {
        &FOR_ENGINE
    } else {
        &FOR_OTHERS
    }
}

const ENGINE: &str = "vectorcraft-engine";

/// The names of the workspace crates that the library of vectorcraft-engine is built from, without
/// itself; `meta` is `cargo metadata`'s output.
fn below_engine(meta: &Value) -> BTreeSet<&str> {
    let mut found = compiled(meta, &[ENGINE], false);
    found.remove(ENGINE);
    found
}

/// What a build takes from main's cache entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cached {
    /// The crates of other repositories and the libraries of [`below_engine`].
    Libraries,
    /// The crates of other repositories. Cargo builds a library again that differs from the entry's, and
    /// all that use it.
    Dependencies,
    /// Nothing, because the versions of the dependencies or the compiler's settings differ.
    Nothing,
}

/// `file` holds only tests, by its name or its folder, so its change leaves the crate's library as it
/// is in the cache.
fn only_tests(file: &str) -> bool {
    file.split('/').any(|part| {
        let name = part.strip_suffix(".rs").unwrap_or(part);
        name == "tests" || name == "benches" || name.starts_with("tests_") || name.ends_with("_tests")
    })
}

/// What a pull request changes.
struct Change {
    /// The changed files, as paths of the repository.
    files: Vec<String>,
    /// The tests that it adds or edits.
    tests: Vec<ChangedTests>,
    /// The files that differ from the commit that the restored cache entry was built from: none outside
    /// light-tests.yml, and `None` when there is no entry or Git cannot tell, and Cargo builds everything
    /// again.
    since_cache: Option<Vec<String>>,
}

/// What the changes of a pull request need.
#[derive(Debug, PartialEq, Eq)]
enum Plan {
    /// No crate owns or reads a changed file.
    Nothing,
    /// None of it can be tested here, and why.
    FullCi(String),
    /// These tests run.
    Tests(Chosen),
}

/// What is tested here.
#[derive(Debug, Default, PartialEq, Eq)]
struct Chosen {
    crates: Vec<Tested>,
    /// The other crates that own or read a changed file, or that a change of the workspace's Cargo.toml
    /// reaches.
    left: Vec<Member>,
    minutes: Minutes,
}

/// A crate whose tests run.
#[derive(Debug, PartialEq, Eq)]
struct Tested {
    member: Member,
    /// All of its tests run, and not only the changed ones.
    whole: bool,
    /// The names of its tests that the pull request adds or edits.
    changed: Vec<String>,
}

/// About how long a run takes on GitHub's runner.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Minutes {
    build: usize,
    tests: usize,
}

impl Minutes {
    fn fit(self) -> bool {
        self.build <= MAX_BUILD && self.build + self.tests <= MAX_MINUTES
    }

    /// Why the tests of `crates` do not fit.
    fn over(self, crates: &str) -> String {
        if self.build > MAX_BUILD {
            return format!("the build of {crates} takes about {} minutes, over the limit of {MAX_BUILD}", self.build);
        }
        let all = self.build + self.tests;
        format!("the build and the tests of {crates} take about {all} minutes, over the limit of {MAX_MINUTES}")
    }
}

/// A crate whose tests can run.
struct Candidate<'a> {
    member: &'a Member,
    cost: &'static Cost,
    /// The minutes of its [`Libraries`].
    libraries: usize,
    changed: Vec<String>,
}

impl Candidate<'_> {
    fn own_minutes(&self) -> usize {
        self.cost.build + self.cost.tests
    }
}

/// The crates whose tests run, and whether all tests of each do.
#[derive(Clone, Default)]
struct Choice<'a>(Vec<(&'a Candidate<'a>, bool)>);

impl<'a> Choice<'a> {
    fn minutes(&self) -> Minutes {
        let libraries = self.0.iter().map(|(krate, _)| krate.libraries).max().unwrap_or(0);
        let build: usize = self.0.iter().map(|(krate, _)| krate.cost.build).sum();
        let (whole, part): (Vec<_>, Vec<_>) = self.0.iter().partition(|(_, whole)| *whole);
        let changed: usize = part.iter().map(|(krate, _)| krate.changed.len()).sum();
        let tests = whole.iter().map(|(krate, _)| krate.cost.tests).sum::<usize>() + changed.div_ceil(TESTS_A_MINUTE);
        Minutes { build: libraries + build, tests }
    }

    /// Whether all tests of `krate` run, or only the changed ones. `None` when it is not chosen.
    fn whole(&self, krate: &Candidate) -> Option<bool> {
        self.0.iter().find(|(chosen, _)| chosen.member.id == krate.member.id).map(|(_, whole)| *whole)
    }

    /// Adds the tests of `krate`, all of them or only the changed ones, if they fit.
    fn add(&mut self, krate: &'a Candidate<'a>, whole: bool) {
        let mut more = self.clone();
        more.0.retain(|(chosen, _)| chosen.member.id != krate.member.id);
        more.0.push((krate, whole));
        if more.minutes().fit() {
            *self = more;
        }
    }
}

/// What fits of the tests of `crates`, which do not all fit: first the small crates, then the changed tests
/// of the others, then all tests of the others. The cheapest crate is the first of each, and the one with
/// the most changed tests where only those run.
fn choose<'a>(crates: &'a [Candidate<'a>]) -> Choice<'a> {
    let mut choice = Choice::default();
    let mut cheapest: Vec<&Candidate> = crates.iter().collect();
    cheapest.sort_by_key(|c| (c.libraries, c.own_minutes()));
    for krate in cheapest.iter().filter(|c| c.own_minutes() <= SMALL) {
        choice.add(krate, true);
    }
    let mut most_changed: Vec<&Candidate> = cheapest.iter().copied().filter(|c| !c.changed.is_empty() && choice.whole(c).is_none()).collect();
    most_changed.sort_by_key(|c| Reverse(c.changed.len()));
    for krate in most_changed {
        choice.add(krate, false);
    }
    for krate in cheapest {
        if choice.whole(krate) != Some(true) {
            choice.add(krate, true);
        }
    }
    choice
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

/// The workspace's manifest, with the versions of the dependencies and the settings of the build.
const MANIFEST: &str = "Cargo.toml";
const LOCKFILE: &str = "Cargo.lock";

/// A change of `file` can change the build or the test run of every crate.
fn reaches_every_crate(file: &str) -> bool {
    matches!(file, MANIFEST | "rust-toolchain" | "rust-toolchain.toml") || file.starts_with(".cargo/") || file.starts_with(".config/")
}

impl Change {
    /// What the build takes from the cache entry, when Cargo builds the libraries again for a file that
    /// `is_library` accepts.
    fn cached(&self, is_library: impl Fn(&str) -> bool) -> Cached {
        let Some(since_cache) = &self.since_cache else { return Cached::Nothing };
        let files = || since_cache.iter().chain(&self.files).map(String::as_str);
        if files().any(|f| reaches_every_crate(f) && !f.starts_with(".config/")) {
            Cached::Nothing
        } else if files().any(is_library) {
            Cached::Dependencies
        } else {
            Cached::Libraries
        }
    }
}

/// What `change` needs; `meta` is `cargo metadata`'s output.
fn plan(change: &Change, meta: &Value) -> Result<Plan, String> {
    let files = &change.files;
    let for_full_ci = |file: &str| Plan::FullCi(format!("{file} reaches every crate"));
    // With the manifest, Cargo builds everything again, and the small crates still fit.
    if let Some(file) = files.iter().find(|f| reaches_every_crate(f) && *f != MANIFEST) {
        return Ok(for_full_ci(file));
    }
    let places = places(meta)?;
    // A member can be in the folder of another one, and a file is then the inner one's.
    let owner = |file: &str| places.iter().filter(|p| within(file, &p.folder)).max_by_key(|p| p.folder.len()).map(|p| &p.member);
    let owners: HashSet<&str> = files.iter().filter_map(|f| owner(f)).map(|m| m.id.as_str()).collect();
    let reads = |p: &Place| p.reads.iter().any(|r| files.iter().any(|f| within(f, r)));
    let (changed, others): (Vec<&Place>, Vec<&Place>) = places.iter().partition(|p| owners.contains(p.member.id.as_str()));
    let readers: Vec<&Place> = others.into_iter().filter(|p| reads(p)).collect();
    let has = |name: &str| files.iter().any(|f| f == name);
    if changed.is_empty() && (readers.is_empty() || has(MANIFEST)) {
        // Beside other changes the lockfile only follows them, so those crates are tested.
        return Ok([MANIFEST, LOCKFILE].into_iter().find(|name| has(name)).map_or(Plan::Nothing, for_full_ci));
    }
    let below = below_engine(meta);
    let cached = change.cached(|f| f == LOCKFILE || !only_tests(f) && owner(f).is_some_and(|m| below.contains(m.name.as_str())));
    let [changed, readers] = [changed, readers].map(|places| {
        let candidates = places.into_iter().map(|place| {
            let member = &place.member;
            // A file that the crate reads can be a module of its tests.
            let uses = |file: &str| owner(file).is_some_and(|m| m.id == member.id) || place.reads.iter().any(|r| within(file, r));
            let own = change.tests.iter().filter(|t| uses(&t.file));
            // Two files of a crate can have tests of one name, and the filter finds both by it.
            let names: BTreeSet<&String> = own.flat_map(|t| &t.names).collect();
            let libraries = libraries(&member.name, meta).minutes(cached);
            Candidate { member, cost: cost(&member.name), libraries, changed: names.into_iter().cloned().collect() }
        });
        candidates.collect::<Vec<_>>()
    });
    let mut choice = Choice::default();
    for krate in &changed {
        choice.add(krate, true);
    }
    if choice.0.len() < changed.len() {
        choice = choose(&changed);
    }
    // The crates with a changed file come first, so a support file that many crates include does not
    // keep the tests of the change itself from running.
    for krate in &readers {
        choice.add(krate, true);
    }
    if choice.0.is_empty() {
        let (crates, noun) = if changed.is_empty() { (&readers, "crate") } else { (&changed, "changed crate") };
        let all = Choice(crates.iter().map(|krate| (krate, true)).collect()).minutes();
        return Ok(if has(MANIFEST) { for_full_ci(MANIFEST) } else { Plan::FullCi(all.over(&counted(crates.len(), noun))) });
    }
    let mut chosen = Chosen { minutes: choice.minutes(), ..Chosen::default() };
    for krate in changed.iter().chain(&readers) {
        match choice.whole(krate) {
            Some(whole) => chosen.crates.push(Tested { member: krate.member.clone(), whole, changed: krate.changed.clone() }),
            None => chosen.left.push(krate.member.clone()),
        }
    }
    if has(MANIFEST) {
        let runs = |m: &Member| chosen.crates.iter().any(|c| c.member.id == m.id);
        chosen.left = places.iter().map(|p| &p.member).filter(|m| !runs(m)).cloned().collect();
    }
    Ok(Plan::Tests(chosen))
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
pub fn counted(n: usize, noun: &str) -> String {
    format!("{} {noun}{}", grouped(n), if n == 1 { "" } else { "s" })
}

/// The files that differ between the two sides of `git diff` with `options` and `commits` in the
/// repository `root`.
fn differing(root: &Path, options: &[&str], commits: &[&str]) -> Result<Vec<String>, String> {
    let what = format!("git diff {}", [options, commits].concat().join(" "));
    let mut c = Command::new("git");
    c.current_dir(root).args(["diff", "--name-only", "-z", "--no-renames"]).args(options).arg("--end-of-options").args(commits).arg("--");
    let out = c.output().map_err(|e| format!("{what}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{what}: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(out.stdout.split(|b| *b == 0).filter(|p| !p.is_empty()).map(|p| String::from_utf8_lossy(p).into_owned()).collect())
}

/// The files that differ between the working tree of the repository `root` and the commit it left
/// `base` at: what a pull request changes, when HEAD is its merge with `base` or its own head. Files
/// that git does not track are not among them.
fn changed_files(root: &Path, base: &str) -> Result<Vec<String>, String> {
    differing(root, &["--merge-base"], &[base])
}

/// The file in which craft-common-actions' `restore-mtimes` keeps the commit that the restored cache
/// entry was built from.
const CACHE_COMMIT: &str = ".ci-cache-meta/commit";

/// The [`Change::since_cache`] of the repository `root`. `in_job` is for a run of light-tests.yml, which
/// without this file builds everything again.
fn since_cache(root: &Path, in_job: bool) -> Option<Vec<String>> {
    let file = root.join(CACHE_COMMIT);
    let Ok(about) = std::fs::metadata(&file) else { return (!in_job).then(Vec::new) };
    let commit = (about.len() <= 100).then(|| std::fs::read_to_string(&file).ok()).flatten()?;
    differing(root, &[], &[commit.trim(), "HEAD"]).map_err(|e| eprintln!("ci changed: {e}")).ok()
}

impl Change {
    /// What the repository `root` changes since it left `base`, as for [`changed_files`]. `in_job` is as for
    /// [`since_cache`].
    fn since(root: &Path, base: &str, in_job: bool) -> Result<Self, String> {
        Ok(Self { files: changed_files(root, base)?, tests: changed_tests::since(root, base)?, since_cache: since_cache(root, in_job) })
    }
}

/// The failures of `tests` with their names, when there is one.
fn failures(tests: &Report) -> Option<String> {
    (!tests.failed.is_empty()).then(|| format!("{} failed: {}", grouped(tests.failed.len()), tests.failed.join(", ")))
}

/// The result of the tests of `chosen` in a few words. The failures come first, because a commit status
/// holds 140 characters.
fn result_text(tests: &Report, tests_ok: bool, doctests_ok: bool, chosen: &Chosen) -> String {
    let (whole, part): (Vec<&Tested>, Vec<&Tested>) = chosen.crates.iter().partition(|c| c.whole);
    if whole.is_empty() && tests.ran == 0 && tests_ok {
        return "Not run here, the full CI tests it: the build does not have the changed tests".to_owned();
    }
    let passed = |crates: &[&Tested]| crates.iter().filter_map(|c| tests.passed.get(&c.member.name)).sum::<usize>();
    let mut parts: Vec<String> = failures(tests).into_iter().collect();
    if parts.is_empty() && !tests_ok {
        parts.push("The test run failed; its log says why".to_owned());
    }
    if !doctests_ok {
        parts.push("A documentation test failed".to_owned());
    }
    if !whole.is_empty() {
        parts.push(format!("{} passed in {}", grouped(passed(&whole)), counted(whole.len(), "crate")));
    }
    if !part.is_empty() {
        parts.push(format!("{} passed in {}", counted(passed(&part), "changed test"), counted(part.len(), "large crate")));
    }
    parts.extend(early_text(tests.early_tests()));
    let rest = (!part.is_empty()).then(|| "the rest".to_owned());
    let left = (!chosen.left.is_empty()).then(|| format!("{} more", grouped(chosen.left.len())));
    let others: Vec<String> = [rest, left].into_iter().flatten().collect();
    if !others.is_empty() {
        parts.push(format!("the full CI tests {}", others.join(" and ")));
    }
    parts.join("; ")
}

/// The words for the `count` tests that ended early, when there is one.
fn early_text(count: usize) -> Option<String> {
    (count > 0).then(|| format!("{} ended early", counted(count, "test")))
}

/// Prints the result `text`, and writes it to the file that [`RESULT_ENV`] names.
fn tell(text: &str) -> Result<(), String> {
    eprintln!("ci changed: {text}");
    match std::env::var_os(RESULT_ENV).filter(|f| !f.is_empty()) {
        Some(file) => std::fs::write(&file, format!("{text}\n")).map_err(|e| format!("{}: {e}", Path::new(&file).display())),
        None => Ok(()),
    }
}

impl Chosen {
    /// What runs and what does not, for the log.
    fn lines(&self) -> Vec<String> {
        let (whole, part): (Vec<&Tested>, Vec<&Tested>) = self.crates.iter().partition(|c| c.whole);
        let mut lines = Vec::new();
        if !whole.is_empty() {
            lines.push(format!("all tests of {}", whole.iter().map(|c| c.member.name.as_str()).collect::<Vec<_>>().join(", ")));
        }
        if !part.is_empty() {
            let crates: Vec<String> = part.iter().map(|c| format!("{} ({})", c.member.name, grouped(c.changed.len()))).collect();
            lines.push(format!("only the changed tests of {}", crates.join(", ")));
        }
        if !self.left.is_empty() {
            lines.push(format!("left to the full CI: {}", shards::names(&self.left)));
        }
        let changed: usize = self.crates.iter().map(|c| c.changed.len()).sum();
        let (build, tests) = (counted(self.minutes.build, "minute"), counted(self.minutes.tests, "minute"));
        lines.push(format!("{} first; the build takes about {build}, and the tests {tests}", counted(changed, "changed test")));
        lines
    }
}

/// `cargo xtask ci changed <commit> [list]`; `list` only prints the crates and the estimate.
pub fn run(args: &[&str]) -> Result<(), String> {
    let (base, list) = match *args {
        [base] => (base, false),
        [base, "list"] => (base, true),
        _ => return Err(format!("`ci changed {}` is not a command: it takes the commit to compare with, then `list` or nothing", args.join(" "))),
    };
    let limit = Limit::from_env()?;
    let meta = crate::metadata()?;
    let change = Change::since(&crate::root(), base, limit.is_some())?;
    let chosen = match plan(&change, &meta)? {
        Plan::Nothing => return tell(&format!("No tests to run: none of the {} is in a crate", counted(change.files.len(), "changed file"))),
        Plan::FullCi(why) => return tell(&format!("Not run here, the full CI tests it: {why}")),
        Plan::Tests(chosen) => chosen,
    };
    for line in chosen.lines() {
        eprintln!("ci changed: {line}");
    }
    if list { Ok(()) } else { test(&chosen, &meta, limit) }
}

/// Tells the `result` of [`time_limit::Seen::result`] for a build or a test run that reached the limit. It
/// fails only when something failed before, or when `early`, the result of [`early_of_stopped`], did.
fn stopped(result: Result<String, String>, early: Result<usize, String>) -> Result<(), String> {
    let result = stopped_result(result, early);
    let (Ok(text) | Err(text)) = &result;
    tell(text)?;
    result.map(|_| ())
}

/// The `result` of [`time_limit::Seen::result`] with the number of tests that ended early behind it.
fn stopped_result(result: Result<String, String>, early: Result<usize, String>) -> Result<String, String> {
    let mut text = result?;
    if let Some(early) = early_text(early?) {
        text.push_str("; ");
        text.push_str(&early);
    }
    Ok(text)
}

/// Lists the tests that ended early in `tests`, the runs before, and in `report`, the report of a test run
/// that reached the limit. nextest writes it when it ends within the time it has left then.
fn early_of_stopped(mut tests: Report, report: Result<Option<Report>, String>) -> Result<usize, String> {
    let unknown = |why: &str| eprintln!("ci changed: the tests that skip something are not known, because the run was stopped: {why}");
    match report {
        Ok(Some(report)) => tests.add(report),
        Ok(None) => unknown("nextest wrote no report"),
        Err(e) => unknown(&e),
    }
    tests.tell_early().map(|()| tests.early_tests())
}

/// The most characters of test names in a filter. Windows takes 32,767 for a command line, which also has
/// the ids of the crates.
const MAX_NAMES: usize = 16_000;

/// The nextest filters of the two runs: the changed tests of `crates`, then the other tests of those whose
/// tests all run. `None` for a run without tests.
fn filters(crates: &[Tested]) -> [Option<String>; 2] {
    let (whole, part): (Vec<&Tested>, Vec<&Tested>) = crates.iter().partition(|c| c.whole);
    let mut room = MAX_NAMES;
    let mut changed = Vec::new();
    // In a crate whose tests all run, a changed test without room in the first run is in the second.
    for krate in part.iter().chain(&whole) {
        let mut names = krate.changed.clone();
        names.retain(|name| {
            let fits = name.len() < room;
            room -= if fits { name.len() + 1 } else { 0 };
            fits
        });
        if !krate.whole && names.len() < krate.changed.len() {
            let left = counted(krate.changed.len() - names.len(), "changed test");
            eprintln!("ci changed: left to the full CI, because their names are too long together: {left} of {}", krate.member.name);
        }
        if !names.is_empty() {
            changed.push(format!("(package(={}) & test(/(^|::)({})$/))", krate.member.name, names.join("|")));
        }
    }
    let changed = (!changed.is_empty()).then(|| changed.join(" | "));
    let others = whole.iter().map(|c| format!("package(={})", c.member.name)).collect::<Vec<_>>().join(" | ");
    let others = match &changed {
        Some(changed) => format!("({others}) - ({changed})"),
        None => others,
    };
    [changed, (!whole.is_empty()).then_some(others)]
}

/// Builds and runs the tests of `chosen`, and the doctests of the crates whose tests all run, as the groups
/// of the full CI do. The changed tests run first, and the others also when one of them fails. The build and
/// the tests end at `limit`; the doctests take seconds. The result is written before each step too, for a
/// step that is stopped from outside.
fn test(chosen: &Chosen, meta: &Value, limit: Option<Limit>) -> Result<(), String> {
    if !crate::has_nextest() {
        return Err("ci changed: cargo-nextest is not installed".into());
    }
    let crates = counted(chosen.crates.len(), "crate");
    let selection = Selection::with_app(chosen.crates.iter().map(|c| c.member.clone()).collect(), meta)?;
    tell(&format!("The build of the tests in {crates} did not finish; its log says why"))?;
    let lock = crate::rustc_lock::lock_folder()?;
    let built = crate::group_build(&selection, lock.path()).and_then(|(c, what)| time_limit::run(c, &what, limit, Stop::Group));
    drop(lock);
    if let (Some(seen), Some(limit)) = (built?, limit) {
        return stopped(seen.result(limit.minutes, Part::All), Ok(0));
    }
    let [changed, others] = filters(&chosen.crates);
    let before = changed.is_some();
    let mut tests = Report::default();
    let mut ran = Ok(());
    for (filter, is_changed) in [(changed, true), (others, false)] {
        let Some(filter) = filter else { continue };
        let text = format!("The tests in {crates} did not finish; their log says why");
        tell(&failures(&tests).into_iter().chain([text]).collect::<Vec<_>>().join("; "))?;
        let report = test_report::File::new()?;
        let mut nextest = nextest(&selection, &filter);
        nextest.args(report.args());
        let which = if is_changed { "the changed tests" } else { "the other tests" };
        let ended = time_limit::run(nextest, &format!("cargo nextest run {}, {which}", selection.shown()), limit, Stop::Command);
        if let (Ok(Some(seen)), Some(limit)) = (&ended, limit) {
            let part = match (is_changed, before) {
                (true, _) => Part::Changed,
                (false, true) => Part::Others(&tests),
                (false, false) => Part::All,
            };
            let result = seen.result(limit.minutes, part);
            return stopped(result, early_of_stopped(tests, report.read()));
        }
        // The crates can have no test.
        tests.add(report.read()?.unwrap_or_default());
        ran = ran.and(ended.map(|_| ()));
        if ran.is_err() && tests.failed.is_empty() {
            // No test failed, but nextest did.
            break;
        }
    }
    let ran = ran.and(tests.tell_early());
    let doctests = doctests(chosen, meta);
    tell(&result_text(&tests, ran.is_ok(), doctests.is_ok(), chosen))?;
    ran.and(doctests)
}

/// Runs the doctests of the crates of `chosen` whose tests all run.
fn doctests(chosen: &Chosen, meta: &Value) -> Result<(), String> {
    let whole: Vec<Member> = chosen.crates.iter().filter(|c| c.whole).map(|c| c.member.clone()).collect();
    if whole.is_empty() {
        return Ok(());
    }
    let command = crate::group_doctests(&Selection::with_app(whole, meta)?, &crate::members_without_library(meta));
    command.map_or(Ok(()), |(c, what)| crate::run(c, &what))
}

/// The run of the tests of `selection` that `filter` names, to the end; a crate without tests passes.
fn nextest(selection: &Selection, filter: &str) -> Command {
    let mut c = crate::group_nextest("run", selection);
    c.args(["--profile", PROFILE, "--no-tests", "pass", "-E", filter]);
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_report::Early;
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

    /// A [`workspace`] of the engine and the interface, each with a test crate, and of small crates. The
    /// engine uses `shape`, and no crate uses `edge`.
    fn layers() -> Value {
        let uses: [(&str, &[&str]); 7] = [
            ("shape", &[]),
            ("edge", &[]),
            ("vectorcraft-pdf", &["shape"]),
            ("vectorcraft-engine", &["shape"]),
            ("vectorcraft-engine-tests-files", &["vectorcraft-engine"]),
            ("vectorcraft-ui-egui", &["vectorcraft-engine"]),
            ("vectorcraft-ui-egui-tests-canvas", &["vectorcraft-ui-egui"]),
        ];
        let folders = uses.map(|(name, _)| format!("crates/{name}"));
        let packages: Vec<(&str, &str, &[&str])> =
            uses.iter().zip(&folders).map(|((name, _), folder)| (*name, folder.as_str(), [].as_slice())).collect();
        let mut meta = workspace(&packages);
        for (package, (_, uses)) in meta["packages"].as_array_mut().unwrap().iter_mut().zip(uses) {
            package["dependencies"] = uses.iter().map(|name| json!({"name": name, "kind": null})).collect();
        }
        meta
    }

    /// A change of `files` that adds or edits `tests`, each a file and how many of its tests. The cache
    /// entry was built from the commit before the change.
    fn change(files: &[&str], tests: &[(&str, usize)]) -> Change {
        let names = |count: &usize| (0..*count).map(|n| format!("test_{n}")).collect();
        let tests = tests.iter().map(|(file, count)| ChangedTests { file: (*file).to_owned(), names: names(count) });
        Change { files: files.iter().map(|f| (*f).to_owned()).collect(), tests: tests.collect(), since_cache: Some(Vec::new()) }
    }

    fn planned(files: &[&str], meta: &Value) -> Plan {
        plan(&change(files, &[]), meta).unwrap()
    }

    /// The tests that `change` runs.
    fn tested(change: &Change, meta: &Value) -> Chosen {
        match plan(change, meta).unwrap() {
            Plan::Tests(chosen) => chosen,
            other => panic!("{:?}: {other:?}", change.files),
        }
    }

    /// The names of the crates of `chosen` whose tests all run, of those with only their changed tests, and
    /// of those that are left, each sorted.
    fn split(chosen: &Chosen) -> [Vec<&str>; 3] {
        let of = |whole: bool| chosen.crates.iter().filter(|c| c.whole == whole).map(|c| c.member.name.as_str()).collect();
        let mut names = [of(true), of(false), chosen.left.iter().map(|m| m.name.as_str()).collect::<Vec<_>>()];
        names.iter_mut().for_each(|names| names.sort_unstable());
        names
    }

    /// The crates whose tests a change of `files` runs, when all tests of all crates fit.
    fn chosen(files: &[&str], meta: &Value) -> Vec<String> {
        let chosen = tested(&change(files, &[]), meta);
        let [whole, part, left] = split(&chosen);
        assert_eq!([part, left], [[""; 0]; 2], "{files:?}");
        whole.into_iter().map(str::to_owned).collect()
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
        // The tests in a file that two crates use run first in both.
        let support = "crates/shape/src/support/mod.rs";
        let both = tested(&change(&[support, "crates/shape/inner/src/lib.rs"], &[(support, 1)]), &ws);
        let changed: Vec<(&str, usize)> = both.crates.iter().map(|c| (c.member.name.as_str(), c.changed.len())).collect();
        assert_eq!(changed, [("shape", 1), ("inner", 0), ("shape-tests", 1)]);
    }

    #[test]
    fn docs_workflows_and_assets_run_nothing_and_the_build_setup_is_for_the_full_ci() {
        let ws = workspace(&[("shape", "crates/shape", &[])]);
        assert_eq!(planned(&["docs/development.md", ".github/workflows/ci.yml", "assets/logo.png"], &ws), Plan::Nothing);
        assert_eq!(planned(&[], &ws), Plan::Nothing);
        let files = ["rust-toolchain.toml", "rust-toolchain", ".cargo/config.toml", ".config/nextest.toml"];
        for file in files {
            assert_eq!(planned(&["crates/shape/src/lib.rs", file], &ws), Plan::FullCi(format!("{file} reaches every crate")));
        }
        for file in [MANIFEST, LOCKFILE] {
            assert_eq!(planned(&[file, "docs/a.md"], &ws), Plan::FullCi(format!("{file} reaches every crate")));
        }
    }

    /// Cargo builds everything again after a change of the workspace's manifest. The small crates below the
    /// engine fit with that, and no crate of the workspace is as it was.
    #[test]
    fn a_change_of_the_manifest_and_of_code_tests_the_small_crates() {
        let ws = layers();
        let files = [MANIFEST, LOCKFILE, "crates/shape/src/lib.rs", "crates/vectorcraft-pdf/src/lib.rs", "crates/vectorcraft-engine/src/lib.rs"];
        let chosen = tested(&change(&files, &[("crates/vectorcraft-engine/src/lib.rs", 3)]), &ws);
        let others =
            ["edge", "vectorcraft-engine", "vectorcraft-engine-tests-files", "vectorcraft-ui-egui", "vectorcraft-ui-egui-tests-canvas"].to_vec();
        assert_eq!(split(&chosen), [vec!["shape", "vectorcraft-pdf"], vec![], others]);
        assert_eq!(planned(&[MANIFEST, "crates/vectorcraft-engine/src/lib.rs"], &ws), Plan::FullCi("Cargo.toml reaches every crate".into()));
    }

    /// The crates, the changed tests and the files of a pull request, and what runs of it.
    #[test]
    fn what_runs_when_not_all_tests_fit() {
        let ws = layers();
        let [shape, pdf] = ["crates/shape/src/lib.rs", "crates/vectorcraft-pdf/src/lib.rs"];
        let [engine, files] = ["crates/vectorcraft-engine/src/lib.rs", "crates/vectorcraft-engine-tests-files/src/lib.rs"];
        let [interface, canvas] = ["crates/vectorcraft-ui-egui/src/lib.rs", "crates/vectorcraft-ui-egui-tests-canvas/src/lib.rs"];
        let check = |changed: &[&str], tests: &[(&str, usize)], expected: [&[&str]; 3]| {
            let chosen = tested(&change(changed, tests), &ws);
            assert_eq!(split(&chosen), expected, "{changed:?} {tests:?}");
            assert!(chosen.minutes.fit(), "{changed:?} {tests:?}: {:?}", chosen.minutes);
        };
        let all = [shape, pdf, engine, interface];
        // All tests of the small crates and of the cheapest large one.
        check(&all, &[], [&["shape", "vectorcraft-engine", "vectorcraft-pdf"], &[], &["vectorcraft-ui-egui"]]);
        // The large crate with the most changed tests is built, and runs all of its tests when they fit.
        check(&all, &[(engine, 2), (interface, 30)], [&["shape", "vectorcraft-pdf"], &["vectorcraft-ui-egui"], &["vectorcraft-engine"]]);
        check(&all, &[(engine, 30), (interface, 2)], [&["shape", "vectorcraft-engine", "vectorcraft-pdf"], &[], &["vectorcraft-ui-egui"]]);
        // The changed tests of each large crate come before all tests of one.
        let tests = [(interface, 5), (canvas, 1)];
        let test_crates = ["vectorcraft-engine-tests-files", "vectorcraft-ui-egui-tests-canvas"];
        check(&[interface, canvas], &tests, [&test_crates[1..], &["vectorcraft-ui-egui"], &[]]);
        check(&[files, interface, canvas], &tests, [&test_crates, &["vectorcraft-ui-egui"], &[]]);
        // Alone, each of them fits with all of its tests.
        for (file, name) in [(engine, "vectorcraft-engine"), (interface, "vectorcraft-ui-egui")] {
            check(&[shape, file], &[(file, 1)], [&["shape", name], &[], &[]]);
        }
    }

    #[test]
    fn the_crates_that_do_not_fit_are_left_to_the_full_ci() {
        let names: Vec<(String, String)> = (0..=MAX_BUILD).map(|n| (format!("small{n}"), format!("crates/small{n}"))).collect();
        let packages: Vec<(&str, &str, &[&str])> = names.iter().map(|(name, folder)| (name.as_str(), folder.as_str(), [].as_slice())).collect();
        let ws = workspace(&packages);
        let files: Vec<String> = names.iter().map(|(_, folder)| format!("{folder}/src/lib.rs")).collect();
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        // The libraries take one of the minutes.
        assert_eq!(chosen(&files[2..], &ws).len(), MAX_BUILD - 1);
        let more = tested(&change(&files, &[]), &ws);
        assert_eq!((more.crates.len(), more.left.len(), more.minutes), (MAX_BUILD - 1, 2, Minutes { build: MAX_BUILD, tests: 0 }));
        // When not even one fits, the result says why.
        let unknown = Change { since_cache: None, ..change(&["crates/vectorcraft-ui-egui/src/lib.rs"], &[]) };
        let why = "the build of 1 changed crate takes about 57 minutes, over the limit of 39";
        assert_eq!(plan(&unknown, &layers()).unwrap(), Plan::FullCi(why.into()));
        let mut ws = layers();
        ws["packages"][5]["metadata"]["craft"]["reads"] = json!(["assets/logo.png"]);
        let reads = Change { since_cache: None, ..change(&["assets/logo.png"], &[]) };
        assert_eq!(plan(&reads, &ws).unwrap(), Plan::FullCi(why.replace("changed ", "")));
        let long = Minutes { build: 30, tests: 21 }.over("2 changed crates");
        assert_eq!(long, "the build and the tests of 2 changed crates take about 51 minutes, over the limit of 48");
    }

    /// A build is longer when libraries differ from those in the cache entry, also when the pull request
    /// does not change them.
    #[test]
    fn the_estimate_follows_what_the_cache_entry_has() {
        let ws = layers();
        let build = |since_cache: Option<&[&str]>| {
            let since_cache = since_cache.map(|files| files.iter().map(|f| (*f).to_owned()).collect());
            let change = Change { since_cache, ..change(&["crates/vectorcraft-engine-tests-files/src/lib.rs"], &[]) };
            tested(&change, &ws).minutes.build
        };
        let cached = build(Some(&[]));
        // No library below the engine has these files.
        let others = ["crates/shape/src/tests.rs", "crates/edge/src/lib.rs", "crates/vectorcraft-engine/src/lib.rs", ".config/nextest.toml"];
        for file in others {
            assert_eq!(build(Some(&[file])), cached, "{file}");
        }
        let rebuilt = build(Some(&["docs/a.md", "crates/shape/src/lib.rs"]));
        assert!(cached < rebuilt, "{cached} {rebuilt}");
        assert_eq!(build(Some(&[LOCKFILE])), rebuilt);
        let all = build(None);
        assert!(rebuilt < all, "{rebuilt} {all}");
        for settings in [MANIFEST, ".cargo/config.toml", "rust-toolchain.toml"] {
            assert_eq!(build(Some(&["crates/shape/src/lib.rs", settings])), all, "{settings}");
        }
    }

    /// The crates that four pull requests changed, and the minutes that their light tests took on GitHub's
    /// runner with the cache entry of an older commit. Runs 53052893284 and 53089842148 ended in time. Runs
    /// 52698291579 and 52698288134, with all tests of their crates, did not.
    #[test]
    fn the_estimate_agrees_with_measured_runs() {
        let meta = crate::metadata().unwrap();
        let run = |crates: &[&str]| {
            let files: Vec<String> = crates.iter().map(|name| format!("crates/{name}/src/lib.rs")).collect();
            let files: Vec<&str> = files.iter().map(String::as_str).collect();
            let change = Change { since_cache: Some(vec!["crates/doc/src/lib.rs".into()]), ..change(&files, &[]) };
            tested(&change, &meta)
        };
        for (krate, build, tests) in [("engine", 22, 11), ("ui-egui", 27, 17)] {
            let Chosen { left, minutes, .. } = run(&[krate]);
            assert_eq!(left, [], "{krate}");
            assert!(minutes.build.abs_diff(build) <= 3 && minutes.tests.abs_diff(tests) <= 3, "{krate}: {minutes:?}");
        }
        let formats = ["doc", "graph", "engine", "eps", "eps-read", "engine-tests-draw", "engine-tests-session"];
        for crates in [formats.as_slice(), &["doc", "engine", "ui-egui", "mcp"]] {
            assert_ne!(run(crates).left, [], "{crates:?}");
        }
    }

    /// The two large crates and their test crates have a cost of their own.
    #[test]
    fn the_large_crates_are_the_ones_of_the_groups() {
        let meta = crate::metadata().unwrap();
        let group = |krate: &str| cost(&format!("vectorcraft-{krate}")).group;
        let crates = ["engine", "engine-tests-draw", "ui-egui", "ui-egui-tests-canvas", "pdf", "graph", "engine-base"];
        assert_eq!(crates.map(group), ["engine", "engine-tests", "interface", "interface-tests", "formats", "rest", "rest"]);
        for (krate, expected) in [("ui-egui-tests-canvas", &FOR_INTERFACE), ("web", &FOR_INTERFACE), ("cli", &FOR_ENGINE), ("doc", &FOR_OTHERS)] {
            assert_eq!(libraries(&format!("vectorcraft-{krate}"), &meta), expected, "{krate}");
        }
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
        // The test crates of the interface include its support files. Beside the changed tests, the one with a
        // changed file comes first, and one of the other two fits.
        let support = ["crates/ui-egui/src/tests/support/mod.rs", "crates/ui-egui-tests-canvas/src/lib.rs"];
        let canvas = tested(&change(&support, &[(support[0], 1)]), &meta);
        let whole = vec!["vectorcraft-ui-egui-tests-canvas", "vectorcraft-ui-egui-tests-dialogs"];
        assert_eq!(split(&canvas), [whole, vec!["vectorcraft-ui-egui"], vec!["vectorcraft-ui-egui-tests-panels"]]);
        // Two of the engine's four test crates fit beside the engine.
        let engine = tested(&change(&["crates/engine/src/tests/support/cmd/graph.rs"], &[]), &meta);
        let [whole, part, left] = split(&engine);
        assert_eq!((whole.len(), whole[0], part.len(), left.len()), (3, "vectorcraft-engine", 0, 2), "{whole:?} {left:?}");
        assert!(whole[1..].iter().chain(&left).all(|name| name.starts_with("vectorcraft-engine-tests-")), "{whole:?} {left:?}");
    }

    /// What runs of the crates `whole`, with all of their tests, and of `part`, with one changed test, when
    /// `left` other crates do not fit.
    fn chosen_crates(whole: &[&str], part: &[&str], left: usize) -> Chosen {
        let member = |name: &str| Member { name: name.into(), id: name.into(), version: "0.1.0".into(), doctests: true };
        let whole_crates = whole.iter().map(|name| Tested { member: member(name), whole: true, changed: Vec::new() });
        let part_crates = part.iter().map(|name| Tested { member: member(name), whole: false, changed: vec!["a_test".into()] });
        Chosen { crates: whole_crates.chain(part_crates).collect(), left: vec![member("left"); left], ..Chosen::default() }
    }

    #[test]
    fn the_result_names_the_failed_tests_and_counts_the_others() {
        let crates = chosen_crates(&["a", "b", "c"], &[], 0);
        let failed = vec!["a::fails".into(), "b::stops".into()];
        let failed = Report { ran: 1206, passed: [("a".into(), 1200), ("b".into(), 4)].into(), failed, ..Report::default() };
        assert_eq!(result_text(&failed, false, true, &crates), "2 failed: a::fails, b::stops; 1,204 passed in 3 crates");
        let (one, two_left) = (chosen_crates(&["a"], &[], 0), chosen_crates(&["a"], &[], 2));
        let seven = Report { ran: 7, passed: [("a".into(), 7)].into(), ..Report::default() };
        assert_eq!(result_text(&seven, true, true, &two_left), "7 passed in 1 crate; the full CI tests 2 more");
        assert_eq!(result_text(&seven, true, false, &one), "A documentation test failed; 7 passed in 1 crate");
        assert_eq!(result_text(&Report::default(), false, true, &one), "The test run failed; its log says why; 0 passed in 1 crate");
        // A test that skips two things is one test.
        let early = ["a", "a", "b"].map(|test| Early { test: test.into(), why: "SKIPPED: x".into() });
        let some = Report { early: early.into(), ..seven };
        assert_eq!(result_text(&some, true, true, &two_left), "7 passed in 1 crate; 2 tests ended early; the full CI tests 2 more");
    }

    /// The tests of a crate with only its changed ones are counted apart. Without any test, the result does
    /// not read as one of tests that passed.
    #[test]
    fn the_result_tells_the_changed_tests_of_large_crates_from_whole_crates() {
        let report = |part: usize| Report { ran: 7 + part, passed: [("a".into(), 7), ("large".into(), part)].into(), ..Report::default() };
        let text = |part: usize, whole: &[&str], left: usize| result_text(&report(part), true, true, &chosen_crates(whole, &["large"], left));
        assert_eq!(text(12, &["a"], 2), "7 passed in 1 crate; 12 changed tests passed in 1 large crate; the full CI tests the rest and 2 more");
        assert_eq!(text(1, &[], 0), "1 changed test passed in 1 large crate; the full CI tests the rest");
        let none = result_text(&Report::default(), true, true, &chosen_crates(&[], &["large"], 1));
        assert_eq!(none, "Not run here, the full CI tests it: the build does not have the changed tests");
        let failed = result_text(&Report::default(), false, true, &chosen_crates(&[], &["large"], 0));
        assert!(failed.starts_with("The test run failed; its log says why; 0 changed tests passed"), "{failed}");
        // A commit status holds 140 characters.
        let names: Vec<String> = (0..MAX_BUILD).map(|n| format!("small{n}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let early = (0..15).map(|n| Early { test: n.to_string(), why: "SKIPPED: x".into() }).collect();
        let many = Report { ran: 17_584, passed: [("small1".into(), 17_472), ("x".into(), 112)].into(), early, ..Report::default() };
        let longest = result_text(&many, true, true, &chosen_crates(&names, &["x", "y", "z"], 42));
        assert!(longest.contains("17,472 passed in 39 crates; 112 changed tests passed in 3 large crates; 15 tests"), "{longest}");
        assert!(longest.len() <= 140, "{}: {longest}", longest.len());
    }

    /// The changed tests of every crate run first, and the second run has the others of the whole crates.
    #[test]
    fn the_changed_tests_run_before_the_others() {
        let names = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        let mut crates = chosen_crates(&["shape", "edge"], &["large"], 0).crates;
        crates[0].changed = names(&["a_fill_is_kept", "b"]);
        crates[2].changed = names(&["c"]);
        let first = "(package(=large) & test(/(^|::)(c)$/)) | (package(=shape) & test(/(^|::)(a_fill_is_kept|b)$/))";
        assert_eq!(filters(&crates), [Some(first.to_owned()), Some(format!("(package(=shape) | package(=edge)) - ({first})"))]);
        assert_eq!(filters(&crates[2..]), [Some("(package(=large) & test(/(^|::)(c)$/))".to_owned()), None]);
        assert_eq!(filters(&crates[1..2]), [None, Some("package(=edge)".to_owned())]);
        // The names have a limit. A crate that runs only its changed tests gets the room first.
        let long = |letter: &str| (0..250).map(|n| format!("{}_{n}", letter.repeat(50))).collect::<Vec<_>>();
        (crates[0].changed, crates[2].changed) = (long("w"), long("p"));
        let [first, _] = filters(&crates).map(Option::unwrap);
        assert!(first.len() < MAX_NAMES + 200, "{}", first.len());
        assert_eq!(first.matches("pp_").count(), 250);
        assert!((1..250).contains(&first.matches("ww_").count()));
    }

    #[test]
    fn the_log_says_what_runs_and_what_is_left() {
        let chosen = Chosen { minutes: Minutes { build: 30, tests: 1 }, ..chosen_crates(&["a", "b"], &["large"], 1) };
        let lines = [
            "all tests of a, b",
            "only the changed tests of large (1)",
            "left to the full CI: left",
            "1 changed test first; the build takes about 30 minutes, and the tests 1 minute",
        ];
        assert_eq!(chosen.lines(), lines);
        assert_eq!(chosen_crates(&["a"], &[], 0).lines().len(), 2);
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
        // The cache entry is from an older commit, so what the base changed is different in it too.
        assert_eq!([false, true].map(|in_job| since_cache(root, in_job)), [Some(vec![]), None]);
        std::fs::create_dir(root.join(".ci-cache-meta")).unwrap();
        let first = Command::new("git").current_dir(root).args(["rev-list", "--max-parents=0", "HEAD"]).output().unwrap();
        std::fs::write(root.join(CACHE_COMMIT), &first.stdout).unwrap();
        assert_eq!(since_cache(root, true).unwrap(), ["edited", "moved", "new name", "theirs"]);
        for unknown in ["0123456789012345678901234567890123456789\n".to_owned(), "--output=x".into(), "HEAD".repeat(99)] {
            write(CACHE_COMMIT, &unknown);
            assert_eq!(since_cache(root, false), None, "{unknown}");
        }
        assert!(!root.join("x").exists());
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
            assert_eq!(stopped_result(Ok(text.to_owned()), early_of_stopped(Report::default(), report)), Ok(text.to_owned()));
        }
        let early = |tests: &[&str]| tests.iter().map(|test| Early { test: (*test).into(), why: "SKIPPED: x".into() }).collect();
        let tests = Report { ran: 3, early: early(&["a", "a", "b"]), ..Report::default() };
        let ended_early = |before, report| stopped_result(Ok(text.to_owned()), early_of_stopped(before, report));
        assert_eq!(ended_early(Report::default(), Ok(Some(tests))), Ok(format!("{text}; 2 tests ended early")));
        // The changed tests, which ran before, are also counted without the report of the others.
        let before = Report { ran: 1, early: early(&["c"]), ..Report::default() };
        assert_eq!(ended_early(before, Ok(None)), Ok(format!("{text}; 1 test ended early")));
        let error = "The build misses a font".to_owned();
        assert_eq!(stopped_result(Ok(text.to_owned()), Err(error.clone())), Err(error));
    }

    #[test]
    fn the_nextest_profile_runs_every_test() {
        let config = include_str!("../../.config/nextest.toml").replace("\r\n", "\n");
        assert_eq!(config.matches("\n[profile.changed-crates]\nfail-fast = false\n").count(), 1);
        let meta = crate::metadata().unwrap();
        let graph = shards::members(&meta).unwrap().into_iter().filter(|m| m.name == "vectorcraft-graph").collect();
        let command = nextest(&Selection::with_app(graph, &meta).unwrap(), "package(=vectorcraft-graph)");
        let args: Vec<_> = command.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args[args.len() - 6..], ["--profile", PROFILE, "--no-tests", "pass", "-E", "package(=vectorcraft-graph)"]);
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
