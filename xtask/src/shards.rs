//! Test shards (`cargo xtask ci shard`, with `GATE_SHARD` of `GATE_SHARDS` set by windows-tests.yml):
//! which workspace crates each shard tests, and the checks that keep the split complete. [`GROUPS`]
//! is the split of windows-tests.yml. The groups of ci.yml's jobs are in xtask/src/gate_groups.rs,
//! with the same types.
//!
//! In windows-tests.yml two jobs in a row first build the libraries that the shards share
//! (`cargo xtask ci libraries`). Then one job for each shard builds its tests and writes them to a
//! nextest archive (`cargo xtask ci archive`), and another job runs the archive on Windows. The jobs that
//! compile run on Linux and build for [`WINDOWS_TARGET`]. The parts of a split
//! run one archive. [`workflow`] compares the jobs with [`GROUPS`].
//! Without an archive a shard builds and runs the tests of its own crates
//! and what they depend on. The `cargo xtask ci` steps that are not tests run in ci.yml's `lint`
//! leg (`cargo xtask ci checks`). [`GROUPS`] names the crates of the first shards; every other
//! workspace member goes to the [`Group::Rest`] shard, so a new crate is tested without a change
//! here. [`check`] fails when a named crate is not a workspace member or
//! is named twice, when a group is empty, and when a crate's features in its shard differ from
//! its features in `cargo test --workspace`. Cargo resolves features over the packages a command
//! selects, so a feature that only another crate's dev-dependencies turn on is off in a shard
//! without that crate, and the tests behind it do not build. The desktop app's
//! dev-dependencies turn on such features of the packages it builds on, so a build that a pull
//! request's test selection narrows to the app and other crates takes those packages from the cached
//! build of the whole workspace. [`check`] names each one that has other features on the gate's
//! target or on Windows, build dependencies and proc macros left out ([`check_narrowed`]).
//!
//! A [`Split`] runs the tests of its crates on several shards in a row ([`Group::Part`]). Each
//! part builds the same tests and runs its share of them: the tests its `pinned` list names, and
//! every other test of the crates by nextest's counted partition (`--partition count:<k>/<n>`
//! with the pinned tests filtered out, so each of them runs once). The i18n report runs on
//! part 1, and so do the doctests when there is no archive. A part runs its counted share and then its pinned tests, each
//! with nextest's default thread count, and runs both even when the first fails.
//!
//! A [`Group::Targets`] shard can run a crate's library and binary tests ([`Targets::Units`]) while
//! another shard runs its integration tests ([`Targets::Integration`]), so a shard that already
//! builds that crate's library takes those tests without building the library's test harness. Each
//! list of a shard is its own cargo command, and its doctests run with its library tests.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

/// What one shard runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    /// Part `k` (1-based) of a split's tests. Parts 1 to n of a split are consecutive shards.
    Part(&'static Split, usize),
    /// The given test targets of each list of workspace crates (package names). A crate whose
    /// [`Targets::Units`] run on one shard has its [`Targets::Integration`] run on another.
    Targets(&'static [(Targets, &'static [&'static str])]),
    /// The tests of every workspace member no other group names.
    Rest,
}

/// The test targets a shard builds and runs for a crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Targets {
    /// The library, binary and integration tests.
    All,
    /// The library and binary tests.
    Units,
    /// The integration tests (`tests/`).
    Integration,
}

impl Targets {
    /// The target selection `cargo test` and `cargo nextest run` take.
    pub fn args(self) -> &'static [&'static str] {
        match self {
            Targets::All => &["--lib", "--bins", "--tests"],
            Targets::Units => &["--lib", "--bins"],
            // `--tests` would also take the library's and binaries' test harnesses (every target with `test = true`).
            Targets::Integration => &["--test", "*"],
        }
    }

    /// [`Targets::args`] as a shell would take them, for messages.
    pub fn shown(self) -> &'static str {
        match self {
            Targets::All => "--lib --bins --tests",
            Targets::Units => "--lib --bins",
            Targets::Integration => "--test '*'",
        }
    }
}

/// Crates whose tests run on several shards, one [`Group::Part`] each.
#[derive(Debug, PartialEq, Eq)]
pub struct Split {
    /// The workspace crates (package names).
    pub crates: &'static [&'static str],
    /// For each part, the full names of the tests it runs outside the counted partition (the
    /// slowest ones, spread so that no part waits on all of them). Its length is the part count.
    pub pinned: &'static [&'static [&'static str]],
}

impl Split {
    /// How many shards the split runs on.
    pub fn parts(&self) -> usize {
        self.pinned.len()
    }
}

/// The tests of vectorcraft-ui-egui, on two shards that run the same archive.
pub static UI_EGUI: Split = Split { crates: &["vectorcraft-ui-egui"], pinned: &[&[], &[]] };

/// The shards in order. `.github/workflows/windows-tests.yml` has a test job for each, and a build job
/// for each except the later parts of a split ([`workflow`]). Each shard makes one run, of every
/// target of its crates.
///
/// The compiler builds the test harness of vectorcraft-ui-egui with nothing beside it
/// (xtask/src/rustc_lock.rs), and that of vectorcraft-engine with one small crate at a time, so each
/// has a build of its own. By the times of the Windows runs of 2027-01-01 on GitHub's faster runners,
/// the tests of shards 1, 2 and 4 add up to about 57 minutes each, of shard 3 to 69, of shard 5 to 52,
/// of shard 6 to 59 and of shard 7 to 53. A runner's four cores run them in about 13 to 18 minutes.
/// The slower runners take about 1.6 times as long for the same tests.
pub const GROUPS: &[Group] = &[
    Group::Part(&UI_EGUI, 1),
    Group::Part(&UI_EGUI, 2),
    Group::Targets(&[(Targets::All, &["vectorcraft-ui-egui-tests-canvas", "vectorcraft-ui-egui-tests-dialogs", "vectorcraft-ui-egui-tests-panels"])]),
    Group::Targets(&[(Targets::All, &["vectorcraft-engine", "vectorcraft-engine-test-support"])]),
    Group::Targets(&[(
        Targets::All,
        &["vectorcraft-engine-tests-draw", "vectorcraft-engine-tests-files", "vectorcraft-engine-tests-paint", "vectorcraft-engine-tests-session"],
    )]),
    Group::Targets(&[(Targets::All, &["vectorcraft-eps", "vectorcraft-eps-read", "vectorcraft-js", "vectorcraft-render"])]),
    Group::Rest,
];

/// A workspace member, as `cargo metadata` gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub name: String,
    /// The package id, which `-p` takes where the name would be ambiguous: craft-libs builds
    /// against this repo's geom and pathops by git, so the graph holds a second copy of each.
    pub id: String,
    pub version: String,
    /// Whether `cargo test --doc` can select this package without a warning: it has no library
    /// target, or one of `lib`, `rlib` or `proc-macro` kind. Cargo warns for a selected package
    /// whose library is only a `cdylib`, `dylib` or `staticlib`.
    pub doctests: bool,
}

/// What one shard runs, with its crates resolved; a shard of a [`Split`] carries its part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shard {
    pub runs: Vec<Run>,
    pub part: Option<Part>,
}

/// One test run of a shard: the given targets of these crates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub targets: Targets,
    pub crates: Vec<Member>,
}

impl Run {
    /// A run of every test target of `crates`.
    pub fn all(crates: Vec<Member>) -> Run {
        Run { targets: Targets::All, crates }
    }
}

/// The crates of `runs` whose library is tested there, which run their doctests on that shard.
pub fn unit_crates(runs: &[Run]) -> Vec<Member> {
    runs.iter().filter(|r| r.targets != Targets::Integration).flat_map(|r| r.crates.iter().cloned()).collect()
}

/// Part `index` (1-based) of `split`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    pub split: &'static Split,
    pub index: usize,
}

impl Part {
    /// The arguments `cargo nextest run` takes after the package and target selection, once for
    /// each run this part makes: the counted share (`--partition count:<k>/<n>`, with every
    /// pinned test filtered out when the split pins any), then the tests this part pins.
    /// The counted run passes `--no-tests=pass`. The pinned run keeps nextest's default and
    /// fails when no tests match.
    pub fn runs(&self) -> Vec<Vec<String>> {
        let all: Vec<&str> = self.split.pinned.iter().flat_map(|p| p.iter().copied()).collect();
        let mut counted = vec!["--partition".to_owned(), format!("count:{}/{}", self.index, self.split.parts()), "--no-tests=pass".to_owned()];
        if !all.is_empty() {
            counted.extend(["-E".to_owned(), format!("not ({})", exact(&all))]);
        }
        let mut runs = vec![counted];
        let own = self.split.pinned[self.index - 1];
        if !own.is_empty() {
            runs.push(vec!["-E".to_owned(), exact(own)]);
        }
        runs
    }

    /// The tests this part pins whose full names are absent from
    /// `cargo nextest list --message-format json` output. Invalid listings return an error.
    pub fn missing_pins(&self, list: &str) -> Result<Vec<&'static str>, String> {
        let list: Value = serde_json::from_str(list).map_err(|e| format!("invalid JSON listing: {e}"))?;
        let suites = list.get("rust-suites").and_then(Value::as_object).ok_or("JSON listing has no `rust-suites` map")?;
        let mut listed = BTreeSet::new();
        for (binary, suite) in suites {
            let tests =
                suite.get("testcases").and_then(Value::as_object).ok_or_else(|| format!("JSON listing has no `testcases` map for `{binary}`"))?;
            listed.extend(tests.keys().map(String::as_str));
        }
        Ok(self.split.pinned[self.index - 1].iter().copied().filter(|p| !listed.contains(p)).collect())
    }

    /// Whether this part runs the doctests and the i18n report.
    pub fn is_first(&self) -> bool {
        self.index == 1
    }
}

/// A filterset that matches each of `names` exactly.
fn exact(names: &[&str]) -> String {
    names.iter().map(|n| format!("test(={n})")).collect::<Vec<_>>().join(" | ")
}

/// The workspace members of `cargo metadata --no-deps` output, in its order.
pub fn members(meta: &Value) -> Result<Vec<Member>, String> {
    let ids: BTreeSet<&str> = meta["workspace_members"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let members: Vec<Member> = meta["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["id"].as_str().is_some_and(|id| ids.contains(id)))
        .map(|p| {
            let field = |key: &str| p[key].as_str().map(str::to_owned).ok_or_else(|| format!("cargo metadata: a workspace package has no `{key}`"));
            Ok(Member { name: field("name")?, id: field("id")?, version: field("version")?, doctests: has_doctests(p) })
        })
        .collect::<Result<_, String>>()?;
    if members.is_empty() {
        return Err("cargo metadata lists no workspace members".into());
    }
    Ok(members)
}

/// [`Member::doctests`] for the `cargo metadata` package `p`.
fn has_doctests(p: &Value) -> bool {
    let kinds = |t: &Value| t["kind"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>();
    let libraries: Vec<Vec<String>> = p["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .map(kinds)
        .filter(|k| k.iter().any(|k| matches!(k.as_str(), "lib" | "rlib" | "dylib" | "cdylib" | "staticlib" | "proc-macro")))
        .collect();
    libraries.is_empty() || libraries.iter().flatten().any(|k| matches!(k.as_str(), "lib" | "rlib" | "proc-macro"))
}

/// The crates of `crates` that `cargo test --doc` can select (see [`Member::doctests`]).
pub fn with_doctests(crates: &[Member]) -> Vec<Member> {
    crates.iter().filter(|m| m.doctests).cloned().collect()
}

/// Each group of `groups` with its crates: a named crate must be a workspace member and named
/// once, or with its [`Targets::Units`] on one shard and its [`Targets::Integration`] on another;
/// there must be exactly one [`Group::Rest`], and no test shard may be empty. A split's parts 1
/// to n must be consecutive shards, with at least two parts, and no test pinned twice.
pub fn assign(groups: &[Group], members: &[Member]) -> Result<Vec<Shard>, String> {
    const WHERE: &str = "xtask/src/shards.rs › GROUPS";
    let mut named: BTreeMap<&str, Vec<(usize, Targets)>> = BTreeMap::new();
    for (i, g) in groups.iter().enumerate() {
        let lists: Vec<(Targets, &[&str])> = match g {
            Group::Targets(lists) => lists.to_vec(),
            Group::Part(split, k) => {
                let n = split.parts();
                if n < 2 {
                    return Err(format!("shard {} is a part of a split with {n} part(s), not 2 or more ({WHERE})", i + 1));
                }
                // Part 1 of the split is shard `first` (0-based) when this shard is part k.
                let in_order = (1..=n).contains(k)
                    && (i + 1).checked_sub(*k).is_some_and(|first| {
                        (1..=n).all(|p| matches!(groups.get(first + p - 1), Some(Group::Part(s, q)) if *s == *split && *q == p))
                    });
                if !in_order {
                    return Err(format!("shard {} is part {k} of a split whose {n} parts are not shards 1 to {n} in a row ({WHERE})", i + 1));
                }
                if *k > 1 {
                    continue;
                }
                let mut pinned = BTreeSet::new();
                for name in split.pinned.iter().flat_map(|p| p.iter()) {
                    if !pinned.insert(*name) {
                        return Err(format!("`{name}` is pinned to two parts of shard {}'s split ({WHERE})", i + 1));
                    }
                }
                vec![(Targets::All, split.crates)]
            }
            Group::Rest => continue,
        };
        if lists.iter().all(|(_, names)| names.is_empty()) {
            return Err(format!("shard {} names no crates ({WHERE})", i + 1));
        }
        for (targets, names) in lists {
            for name in names {
                if !members.iter().any(|m| m.name == *name) {
                    return Err(format!("shard {} names `{name}`, which is not a workspace member ({WHERE})", i + 1));
                }
                let entries = named.entry(name).or_default();
                // The one allowed second entry: the other half of a crate split into units and integration tests.
                let halves =
                    |a: Targets, b: Targets| matches!((a, b), (Targets::Units, Targets::Integration) | (Targets::Integration, Targets::Units));
                match entries.as_slice() {
                    [] => {}
                    [(first, t)] if halves(*t, targets) && *first != i => {}
                    [(first, _), ..] => return Err(format!("`{name}` is in shard {} and shard {} ({WHERE})", first + 1, i + 1)),
                }
                entries.push((i, targets));
            }
        }
    }
    for (name, entries) in &named {
        if let [(i, t)] = entries.as_slice()
            && *t != Targets::All
        {
            let other = if *t == Targets::Units { "integration" } else { "library and binary" };
            return Err(format!("shard {} runs part of `{name}`'s tests, and no shard runs its {other} tests ({WHERE})", i + 1));
        }
    }
    let rests = groups.iter().filter(|g| **g == Group::Rest).count();
    if rests != 1 {
        return Err(format!("{rests} shards take the remaining crates, not 1 ({WHERE})"));
    }
    let pick = |f: &dyn Fn(&Member) -> bool| members.iter().filter(|m| f(m)).cloned().collect::<Vec<_>>();
    groups
        .iter()
        .enumerate()
        .map(|(i, g)| match g {
            Group::Targets(lists) => Ok(Shard {
                runs: lists
                    .iter()
                    .filter(|(_, names)| !names.is_empty())
                    .map(|(targets, names)| Run { targets: *targets, crates: pick(&|m| names.contains(&m.name.as_str())) })
                    .collect(),
                part: None,
            }),
            Group::Part(split, index) => {
                Ok(Shard { runs: vec![Run::all(pick(&|m| split.crates.contains(&m.name.as_str())))], part: Some(Part { split, index: *index }) })
            }
            Group::Rest => {
                let rest = pick(&|m| !named.contains_key(m.name.as_str()));
                if rest.is_empty() {
                    return Err(format!("shard {} takes the remaining crates, and there are none ({WHERE})", i + 1));
                }
                Ok(Shard { runs: vec![Run::all(rest)], part: None })
            }
        })
        .collect()
}

/// The features `cargo tree -e normal,dev,build --prefix none -f '{p}|{f}'` shows for each of
/// `members`, by name; a crate the tree holds twice (once for the host, say) has two entries.
/// Other copies of a member's name (craft-libs' git copies of geom and pathops) are not members.
pub fn tree_features(tree: &str, members: &[Member]) -> BTreeMap<String, BTreeSet<String>> {
    let mut found: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (package, features) in tree_packages(tree) {
        let Some(m) =
            members.iter().find(|m| package.strip_prefix(&format!("{} v{} (", m.name, m.version)).is_some_and(|source| !source.contains("://")))
        else {
            continue;
        };
        found.entry(m.name.clone()).or_default().insert(features);
    }
    found
}

/// Each package line of `cargo tree -f '{p}|{f}'`: the package as `{p}` shows it, and its features,
/// sorted and joined with commas.
pub fn tree_packages(tree: &str) -> impl Iterator<Item = (&str, String)> {
    tree.lines().filter_map(|line| {
        let line = line.trim_end();
        let (package, features) = line.strip_suffix(" (*)").unwrap_or(line).split_once('|')?;
        let mut features: Vec<&str> = features.split(',').map(str::trim).filter(|f| !f.is_empty()).collect();
        features.sort_unstable();
        Some((package, features.join(",")))
    })
}

/// The crate [`narrowed_differences`] is checked with: the desktop app, which builds on nearly
/// every library of the workspace. A larger selection can only add features to the packages a
/// build of this crate alone uses, so when those have all their features here, they have them in
/// every selection that holds it, as one for a change to the engine or the panels does. A selection
/// without it (the MCP server and the CLI, the web app, the thumbnail handler or xtask alone) is
/// not checked, and Cargo can build shared packages again for it: the CLI, say, does not turn on the
/// features the panels' own dependencies do.
const NARROWEST: &str = "vectorcraft";

/// The target the gate builds for. [`narrowed_differences`] compares its trees, so the check gives the
/// same answer on every developer's machine: some packages are built for one platform only.
pub const CI_TARGET: &str = "x86_64-unknown-linux-gnu";

/// The target windows-tests.yml builds for, on Linux. Its library jobs build the desktop app's tests, so a
/// package that a shard needs with other features is built again there.
pub const WINDOWS_TARGET: &str = "x86_64-pc-windows-msvc";

/// One line for each package whose features in `alone`, the [`tree`] of a narrowed selection, differ
/// from its features in `workspace`, the whole workspace's tree. A pull request's test selection
/// narrows the gate's build to some crates. A feature difference can make Cargo rebuild the package
/// and its dependents. Both trees exclude build dependencies and proc macros because `cargo tree`
/// does not distinguish host packages from target packages.
fn narrowed_differences(workspace: &str, alone: &str) -> Vec<String> {
    let whole: BTreeMap<_, _> = tree_packages(workspace).collect();
    tree_packages(alone)
        .collect::<BTreeMap<_, _>>()
        .into_iter()
        .filter_map(|(package, features)| {
            let expected = whole.get(package).filter(|expected| **expected != features)?;
            let name = package.split(" (").next().unwrap_or(package);
            Some(format!("{name}: features [{features}], [{expected}] with the whole workspace"))
        })
        .collect()
}

/// Fails with the [`narrowed_differences`] of `alone`, the tree of [`NARROWEST`] for `target`.
fn check_narrowed(target: &str, workspace: &str, alone: &str) -> Result<(), String> {
    let narrowed = narrowed_differences(workspace, alone);
    if narrowed.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{} package(s) build with other features for `cargo test -p {NARROWEST}` than in `cargo test --workspace` on {target}, so CI compiles \
         them and every crate above them again when a pull request's test selection narrows the build (turn the features on in \
         the dev-dependencies of apps/vectorcraft/Cargo.toml too):\n  {}",
        narrowed.len(),
        narrowed.join("\n  ")
    ))
}

/// One line for each of `crates` whose features in `alone` (the tree of the selection that `shard`
/// names) differ from `workspace` (the whole workspace's tree). The feature of
/// [`HARNESS`](crate::layers::HARNESS) is left out: it adds to the interface only what its own tests
/// have without it.
pub fn feature_differences(
    shard: &str,
    crates: &[Member],
    workspace: &BTreeMap<String, BTreeSet<String>>,
    alone: &BTreeMap<String, BTreeSet<String>>,
) -> Vec<String> {
    let show = |set: Option<&BTreeSet<String>>| match set {
        None => "absent".to_owned(),
        Some(set) => set.iter().map(|f| format!("[{f}]")).collect::<Vec<_>>().join(" "),
    };
    let tested = |name: &str, tree: &BTreeMap<String, BTreeSet<String>>| {
        let (krate, harness) = crate::layers::HARNESS;
        let kept = |features: &String| features.split(',').filter(|f| name != krate || *f != harness).collect::<Vec<_>>().join(",");
        tree.get(name).map(|sets| sets.iter().map(kept).collect::<BTreeSet<_>>())
    };
    crates
        .iter()
        .filter(|m| tested(&m.name, workspace) != tested(&m.name, alone))
        .map(|m| format!("{}: features {} in {shard}, {} with the whole workspace", m.name, show(alone.get(&m.name)), show(workspace.get(&m.name))))
        .collect()
}

/// The [`tree`] of `selection` on `target`, or on this system without one.
fn tree_on(target: Option<&str>, selection: &[String], edge_kinds: &str) -> Result<String, String> {
    let target: Vec<String> = target.into_iter().flat_map(|t| ["--target".to_owned(), t.to_owned()]).collect();
    tree(&[selection, &target].concat(), edge_kinds)
}

/// Package features from `cargo tree` for the given selection and edge kinds.
pub fn tree(select: &[String], edge_kinds: &str) -> Result<String, String> {
    let mut c = crate::cargo();
    // Without `--color never`, CARGO_TERM_COLOR=always (as the gate sets it) colors the ` (*)` marks.
    c.args(["tree", "--color", "never", "-e", edge_kinds, "--prefix", "none", "-f", "{p}|{f}"]).args(select);
    let out = c.output().map_err(|e| format!("cargo tree: failed to spawn: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo tree {}: exited with {}:\n{}", select.join(" "), out.status, String::from_utf8_lossy(&out.stderr)));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `-p <id>` for each crate.
pub fn select(crates: &[Member]) -> Vec<String> {
    crates.iter().flat_map(|m| ["-p".to_owned(), m.id.clone()]).collect()
}

/// The shard (1-based) whose archive shard `shard` of `groups` runs: its own, or that of part 1.
pub fn archive_of(groups: &[Group], shard: usize) -> usize {
    match groups.get(shard - 1) {
        Some(Group::Part(_, part)) => shard + 1 - part,
        _ => shard,
    }
}

/// Checks that windows-tests.yml's `workflow` builds each archive of `groups` in one leg of its
/// `build` job and runs each shard, from its archive, in one leg of its `test` job, and that both
/// jobs pass the number of shards and the shard from the matrix. Its `times` job, which reports the
/// test time of each shard, has to have the number of shards too.
pub fn workflow(workflow: &str, groups: &[Group]) -> Result<(), String> {
    const WHERE: &str = ".github/workflows/windows-tests.yml does not match xtask/src/shards.rs › GROUPS";
    let shards = || (1..=groups.len()).map(|shard| (shard, archive_of(groups, shard)));
    let built: Vec<String> = shards().filter(|(shard, archive)| shard == archive).map(|(shard, _)| shard.to_string()).collect();
    let run: Vec<String> = shards().map(|(shard, archive)| format!("- {{ shard: {shard}, archive: {archive} }}")).collect();
    let count = || ("GATE_SHARDS:", vec![format!("GATE_SHARDS: {}", groups.len())]);
    let shard = || ("GATE_SHARD:", vec!["GATE_SHARD: ${{ matrix.shard }}".to_string()]);
    for (id, checks) in [
        ("build", vec![("shard: [", vec![format!("shard: [{}]", built.join(", "))]), count(), shard()]),
        ("test", vec![("- { shard:", run), count(), shard()]),
        ("times", vec![count()]),
    ] {
        let job = crate::gate_groups::job(workflow, id).ok_or_else(|| format!("{WHERE}: missing `{id}` job"))?;
        for (key, expected) in checks {
            let found = job.iter().map(|l| l.trim()).filter(|l| l.starts_with(key)).collect::<Vec<_>>();
            if found != expected {
                return Err(format!("{WHERE}: in the `{id}` job\n  found:    {found:?}\n  expected: {expected:?}"));
            }
        }
    }
    Ok(())
}

/// The package names of `crates`, for messages.
pub fn names(crates: &[Member]) -> String {
    crates.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(", ")
}

/// The crates of `runs` for messages, each run's targets after its crates unless it runs all of them.
pub fn describe(runs: &[Run]) -> String {
    runs.iter()
        .map(|r| match r.targets {
            Targets::All => names(&r.crates),
            t => format!("{} ({})", names(&r.crates), t.shown()),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The shards of this workspace after the checks in [`assign`] alone. A shard that runs its tests
/// from an archive uses it: the archive's build already ran [`check`], and `cargo tree` would
/// first download every dependency.
pub fn assigned() -> Result<Vec<Shard>, String> {
    assign(GROUPS, &members(&crate::metadata()?)?)
}

/// The shards of this workspace, after the checks in [`workflow`], [`assign`] and [`check_features`],
/// the last for builds on `target` (without one, for this system).
pub fn check(target: Option<&str>) -> Result<Vec<Shard>, String> {
    let members = members(&crate::metadata()?)?;
    let shards = assign(GROUPS, &members)?;
    workflow(include_str!("../../.github/workflows/windows-tests.yml"), GROUPS)?;
    // Each run is its own cargo command, so cargo resolves features over that run's crates.
    let runs =
        shards.iter().enumerate().flat_map(|(i, s)| s.runs.iter().map(move |r| (format!("shard {}", i + 1), select(&r.crates), &r.crates[..])));
    check_features(target, &members, &runs.collect::<Vec<_>>())?;
    Ok(shards)
}

/// Checks the features of each cargo command in `selections` (its name for messages, its `-p`
/// arguments and the crates it tests) with [`feature_differences`] on `target`, the one the commands
/// build for (without one, this system), and those of the desktop app alone with [`check_narrowed`].
/// `members` are the workspace's.
pub fn check_features(target: Option<&str>, members: &[Member], selections: &[(String, Vec<String>, &[Member])]) -> Result<(), String> {
    let workspace = tree_features(&tree_on(target, &["--workspace".to_owned()], "normal,dev,build")?, members);
    let mut differences = Vec::new();
    for (name, packages, crates) in selections {
        let alone = tree_features(&tree_on(target, packages, "normal,dev,build")?, members);
        differences.extend(feature_differences(name, crates, &workspace, &alone));
    }
    if !differences.is_empty() {
        return Err(format!(
            "{} crate(s) build with other features in their shard or group than in `cargo test --workspace`, so some of their \
             tests would build differently or not at all (turn the feature on in the crate's own dev-dependencies, or move the \
             crate to the shard or group of the crate that turns it on):\n  {}",
            differences.len(),
            differences.join("\n  ")
        ));
    }
    let narrowest = members
        .iter()
        .find(|m| m.name == NARROWEST)
        .ok_or_else(|| format!("no workspace member is named `{NARROWEST}` (xtask/src/shards.rs › NARROWEST)"))?;
    for target in [CI_TARGET, WINDOWS_TARGET] {
        let built = |selection: &[String]| tree_on(Some(target), selection, "no-build,no-proc-macro");
        check_narrowed(target, &built(&["--workspace".to_owned()])?, &built(&select(std::slice::from_ref(narrowest)))?)?;
    }
    Ok(())
}

/// The lines of the first `shard-members: |` block in `workflow`, each with one space between its
/// words. Blank lines are left out, as the gate that reads the block leaves them out.
pub fn shard_members(workflow: &str) -> Vec<String> {
    let mut lines = workflow.lines().skip_while(|l| l.trim() != "shard-members: |");
    let Some(key) = lines.next() else { return Vec::new() };
    let indent = |l: &str| l.len() - l.trim_start().len();
    lines
        .filter(|l| !l.trim().is_empty())
        .take_while(|l| indent(l) > indent(key))
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

/// The line of a `shard-members` block for the crates of `group`.
pub fn members_line(group: &Group) -> String {
    match group {
        Group::Part(split, _) => split.crates.join(" "),
        Group::Targets(lists) => lists.iter().flat_map(|(_, c)| c.iter().copied()).collect::<Vec<_>>().join(" "),
        Group::Rest => "(rest)".to_owned(),
    }
}

/// Prints each shard's crates after [`check`] for `target`, and returns the shards.
pub fn run(target: Option<&str>) -> Result<Vec<Shard>, String> {
    let shards = check(target)?;
    for (i, shard) in shards.iter().enumerate() {
        let share = shard.part.map(|p| format!(", part {} of {}", p.index, p.split.parts())).unwrap_or_default();
        println!("shard {}/{}: tests of {}{share}", i + 1, shards.len(), describe(&shard.runs))
    }
    println!("OK: every workspace member is tested on one shard, with the features `cargo test --workspace` gives it.");
    Ok(shards)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(name: &str) -> Member {
        Member { name: name.into(), id: format!("path+file:///w/{name}#0.1.0"), version: "0.1.0".into(), doctests: true }
    }

    /// The workspace has only crates of its own, because `cargo tree` downloads every dependency that it
    /// shows, and the computer that runs the tests of an archive has none of them.
    #[test]
    fn tree_on_uses_the_requested_target() {
        let app = "[target.'cfg(windows)'.dependencies]\non-windows = { path = \"../on-windows\" }\n\
                   [target.'cfg(unix)'.dependencies]\non-unix = { path = \"../on-unix\" }\n";
        let files = ["app", "on-windows", "on-unix"].map(|name| format!("{name}/src/lib.rs"));
        let (dir, _) =
            crate::tests::workspace(&[("app", app), ("on-windows", ""), ("on-unix", "")], &files.each_ref().map(|file| (file.as_str(), "")));
        let manifest = dir.path().join("Cargo.toml");
        let selection = ["--offline", "--manifest-path", manifest.to_str().unwrap(), "-p", "app"].map(str::to_owned);
        let edges = "no-build,no-proc-macro";
        let shown = |target| {
            let output = tree_on(Some(target), &selection, edges).unwrap();
            tree_packages(&output).map(|(package, _)| package.split(' ').next().unwrap().to_owned()).collect::<Vec<_>>()
        };
        assert_eq!(shown(WINDOWS_TARGET), ["app", "on-windows"]);
        assert_eq!(shown(CI_TARGET), ["app", "on-unix"]);
        assert_eq!(tree_on(None, &selection, edges).unwrap(), tree(&selection, edges).unwrap());
    }

    #[test]
    fn the_doc_tests_leave_out_only_packages_whose_library_cargo_cannot_doc_test() {
        let package = |kinds: &[&str]| serde_json::json!({ "targets": [{ "kind": kinds }, { "kind": ["bin"] }] });
        assert!(has_doctests(&package(&["lib"])));
        assert!(has_doctests(&package(&["rlib"])));
        assert!(has_doctests(&package(&["proc-macro"])));
        assert!(has_doctests(&package(&["cdylib", "rlib"])));
        assert!(has_doctests(&package(&["bin"])));
        assert!(has_doctests(&serde_json::json!({ "targets": [] })));
        assert!(!has_doctests(&package(&["cdylib"])));
        assert!(!has_doctests(&package(&["dylib"])));
        assert!(!has_doctests(&package(&["staticlib"])));
        let mut cdylib = m("cdylib");
        cdylib.doctests = false;
        assert_eq!(with_doctests(&[m("a"), cdylib, m("b")]).iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    }

    fn crates(shard: &Shard) -> Vec<&str> {
        shard.runs.iter().flat_map(|r| r.crates.iter().map(|m| m.name.as_str())).collect()
    }

    /// Each crate a shard tests from the start, with the targets it runs: a part after the first
    /// runs a share of the same tests, so it is counted with part 1.
    fn owners(shard: &Shard) -> Vec<(&str, Targets)> {
        if shard.part.is_some_and(|p| !p.is_first()) {
            return Vec::new();
        }
        shard.runs.iter().flat_map(|r| r.crates.iter().map(|m| (m.name.as_str(), r.targets))).collect()
    }

    /// The tests (binary ids and full names, in the order nextest lists them) that one `cargo nextest run` with
    /// `args` from [`Part::runs`] runs, as nextest selects them: the `-E` filterset (`test(=…)`
    /// terms joined by `|`, or `not (…)` of them) first, then `--partition count:<k>/<n>`, which
    /// keeps the i-th (0-based) test the filter left in each binary when `i % n` is `k - 1`.
    fn selected<'a>(args: &[String], tests: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
        let value = |flag: &str| args.iter().position(|a| a == flag).map(|i| args[i + 1].as_str());
        let filtered: Vec<(&str, &str)> = match value("-E") {
            None => tests.to_vec(),
            Some(expr) => {
                let (negated, body) = expr.strip_prefix("not (").and_then(|e| e.strip_suffix(')')).map_or((false, expr), |b| (true, b));
                let names: Vec<&str> = body.split(" | ").map(|t| t.strip_prefix("test(=").and_then(|t| t.strip_suffix(')')).unwrap()).collect();
                tests.iter().copied().filter(|(_, t)| names.contains(t) != negated).collect()
            }
        };
        match value("--partition") {
            None => filtered,
            Some(p) => {
                let (k, n) = p.strip_prefix("count:").and_then(|p| p.split_once('/')).unwrap();
                let (k, n): (usize, usize) = (k.parse().unwrap(), n.parse().unwrap());
                let mut counts = BTreeMap::new();
                filtered
                    .into_iter()
                    .filter(|(binary, _)| {
                        let count = counts.entry(*binary).or_insert(0);
                        let selected = *count % n == k - 1;
                        *count += 1;
                        selected
                    })
                    .collect()
            }
        }
    }

    /// The tests each part of `split` runs, over all of its runs.
    fn share<'a>(split: &'static Split, tests: &[(&'a str, &'a str)]) -> Vec<Vec<(&'a str, &'a str)>> {
        (1..=split.parts()).map(|index| Part { split, index }.runs().iter().flat_map(|args| selected(args, tests)).collect()).collect()
    }

    static SPLIT: Split = Split { crates: &["a"], pinned: &[&["a::slow1", "a::slow3"], &["a::slow2"]] };

    #[test]
    fn a_split_runs_on_its_parts_in_a_row() {
        let ws = [m("a"), m("b")];
        let shards = assign(&[Group::Part(&SPLIT, 1), Group::Part(&SPLIT, 2), Group::Rest], &ws).unwrap();
        assert_eq!(shards.iter().map(crates).collect::<Vec<_>>(), [vec!["a"], vec!["a"], vec!["b"]]);
        assert_eq!(shards[1], Shard { runs: vec![Run::all(vec![m("a")])], part: Some(Part { split: &SPLIT, index: 2 }) });
        let apart = assign(&[Group::Part(&SPLIT, 1), Group::Rest, Group::Part(&SPLIT, 2)], &ws).unwrap_err();
        assert!(apart.contains("not shards 1 to 2 in a row"), "{apart}");
        let missing = assign(&[Group::Part(&SPLIT, 2), Group::Rest], &ws).unwrap_err();
        assert!(missing.contains("shard 1 is part 2"), "{missing}");
        let twice = assign(&[Group::Part(&SPLIT, 1), Group::Part(&SPLIT, 2), ALL_A, Group::Rest], &ws).unwrap_err();
        assert!(twice.contains("`a` is in shard 1 and shard 3"), "{twice}");
        const ONE: Split = Split { crates: &["a"], pinned: &[&[]] };
        assert!(assign(&[Group::Part(&ONE, 1), Group::Rest], &ws).unwrap_err().contains("not 2 or more"));
        const DOUBLE: Split = Split { crates: &["a"], pinned: &[&["a::t"], &["a::t"]] };
        assert!(assign(&[Group::Part(&DOUBLE, 1), Group::Part(&DOUBLE, 2), Group::Rest], &ws).unwrap_err().contains("pinned to two parts"));
    }

    #[test]
    fn every_test_of_a_split_runs_on_exactly_one_part() {
        let tests = [
            ("a::lib", "a::t1"),
            ("a::lib", "a::slow1"),
            ("a::lib", "a::t2"),
            ("a::lib", "a::t3"),
            ("a::bin/a", "a::slow2"),
            ("a::bin/a", "a::t4"),
            ("a::bin/a", "a::t5"),
            ("a::bin/a", "a::slow3"),
        ];
        let parts = share(&SPLIT, &tests);
        assert_eq!(
            parts,
            [
                vec![("a::lib", "a::t1"), ("a::lib", "a::t3"), ("a::bin/a", "a::t4"), ("a::lib", "a::slow1"), ("a::bin/a", "a::slow3")],
                vec![("a::lib", "a::t2"), ("a::bin/a", "a::t5"), ("a::bin/a", "a::slow2")],
            ]
        );
        let mut all = parts.concat();
        all.sort_unstable();
        let mut want = tests.to_vec();
        want.sort_unstable();
        assert_eq!(all, want);
        let (one, two) = (Part { split: &SPLIT, index: 1 }, Part { split: &SPLIT, index: 2 });
        assert_eq!(
            one.runs(),
            [
                vec![
                    "--partition".to_owned(),
                    "count:1/2".to_owned(),
                    "--no-tests=pass".to_owned(),
                    "-E".to_owned(),
                    "not (test(=a::slow1) | test(=a::slow3) | test(=a::slow2))".to_owned(),
                ],
                vec!["-E".to_owned(), "test(=a::slow1) | test(=a::slow3)".to_owned()],
            ]
        );
        assert!(one.is_first() && !two.is_first());
        let list = r#"{"rust-suites":{"a::lib":{"testcases":{"a::t1":{},"a::slow1":{}}},"a::bin/a":{"testcases":{"a::slow2":{}}}}}"#;
        assert_eq!(one.missing_pins(list).unwrap(), ["a::slow3"]);
        assert!(two.missing_pins(list).unwrap().is_empty());
        assert!(one.missing_pins("invalid JSON").is_err());
        assert!(one.missing_pins("{}").is_err());
        assert!(one.missing_pins(r#"{"rust-suites":{"a::lib":{}}}"#).is_err());
        // A split that pins nothing passes no filterset, which nextest would reject as `not ()`.
        static BARE: Split = Split { crates: &["a"], pinned: &[&[], &[]] };
        assert_eq!(Part { split: &BARE, index: 2 }.runs(), [vec!["--partition".to_owned(), "count:2/2".to_owned(), "--no-tests=pass".to_owned()]]);
        assert_eq!(share(&BARE, &tests).concat().len(), tests.len());
    }

    #[test]
    fn the_rest_shard_takes_every_crate_no_group_names() {
        let ws = [m("a"), m("b"), m("c"), m("d")];
        let shards = assign(&[Group::Targets(&[(Targets::All, &["c"])]), Group::Rest], &ws).unwrap();
        assert_eq!(shards.iter().map(crates).collect::<Vec<_>>(), [vec!["c"], vec!["a", "b", "d"]]);
    }

    /// Every test target of `a`.
    const ALL_A: Group = Group::Targets(&[(Targets::All, &["a"])]);
    const UNITS: (Targets, &[&str]) = (Targets::Units, &["a"]);
    const INTEGRATION: (Targets, &[&str]) = (Targets::Integration, &["a"]);

    #[test]
    fn a_crate_s_units_and_integration_tests_run_on_two_shards() {
        let ws = [m("a"), m("b"), m("c")];
        let shards = assign(&[Group::Targets(&[UNITS]), Group::Targets(&[(Targets::All, &["b"]), INTEGRATION]), Group::Rest], &ws).unwrap();
        assert_eq!(shards[0], Shard { runs: vec![Run { targets: Targets::Units, crates: vec![m("a")] }], part: None });
        assert_eq!(shards[1], Shard { runs: vec![Run::all(vec![m("b")]), Run { targets: Targets::Integration, crates: vec![m("a")] }], part: None });
        assert_eq!(crates(&shards[2]), ["c"]);
        assert_eq!(unit_crates(&shards[1].runs), [m("b")]);
        let half = assign(&[Group::Targets(&[UNITS]), Group::Rest], &ws).unwrap_err();
        assert!(half.contains("no shard runs its integration tests"), "{half}");
        let other_half = assign(&[Group::Targets(&[INTEGRATION]), Group::Rest], &ws).unwrap_err();
        assert!(other_half.contains("no shard runs its library and binary tests"), "{other_half}");
        let with_all = assign(&[ALL_A, Group::Targets(&[INTEGRATION]), Group::Rest], &ws).unwrap_err();
        assert!(with_all.contains("`a` is in shard 1 and shard 2"), "{with_all}");
        let same_shard = assign(&[Group::Targets(&[UNITS, INTEGRATION]), Group::Rest], &ws).unwrap_err();
        assert!(same_shard.contains("`a` is in shard 1 and shard 1"), "{same_shard}");
        let units_twice = assign(&[Group::Targets(&[UNITS]), Group::Targets(&[UNITS]), Group::Rest], &ws).unwrap_err();
        assert!(units_twice.contains("`a` is in shard 1 and shard 2"), "{units_twice}");
        let third =
            assign(&[Group::Targets(&[UNITS]), Group::Targets(&[INTEGRATION]), Group::Targets(&[INTEGRATION]), Group::Rest], &ws).unwrap_err();
        assert!(third.contains("`a` is in shard 1 and shard 3"), "{third}");
    }

    #[test]
    fn a_crate_named_twice_or_unknown_fails() {
        let ws = [m("a"), m("b")];
        let twice = assign(&[ALL_A, ALL_A, Group::Rest], &ws).unwrap_err();
        assert!(twice.contains("`a` is in shard 1 and shard 2"), "{twice}");
        let unknown = assign(&[Group::Targets(&[(Targets::All, &["z"])]), Group::Rest], &ws).unwrap_err();
        assert!(unknown.contains("`z`, which is not a workspace member"), "{unknown}");
    }

    #[test]
    fn empty_groups_and_a_missing_or_second_rest_fail() {
        let ws = [m("a"), m("b")];
        assert!(assign(&[Group::Targets(&[(Targets::All, &[])]), Group::Rest], &ws).unwrap_err().contains("names no crates"));
        assert!(assign(&[Group::Targets(&[(Targets::All, &["a", "b"])]), Group::Rest], &ws).unwrap_err().contains("there are none"));
        assert!(assign(&[ALL_A], &ws).unwrap_err().contains("0 shards take the remaining crates"));
        assert!(assign(&[Group::Rest, Group::Rest], &ws).unwrap_err().contains("2 shards take the remaining crates"));
    }

    #[test]
    fn every_workspace_member_is_tested_on_exactly_one_shard() {
        let ws = members(&crate::metadata().unwrap()).unwrap();
        let shards = assign(GROUPS, &ws).unwrap();
        let mut tested: BTreeMap<&str, Vec<Targets>> = BTreeMap::new();
        for (name, targets) in shards.iter().flat_map(owners) {
            tested.entry(name).or_default().push(targets);
        }
        for targets in tested.values_mut() {
            targets.sort_unstable();
        }
        let mut all: Vec<&str> = ws.iter().map(|m| m.name.as_str()).collect();
        all.sort_unstable();
        assert_eq!(tested.keys().copied().collect::<Vec<_>>(), all);
        for (name, targets) in &tested {
            assert!(
                *targets == [Targets::All] || *targets == [Targets::Units, Targets::Integration],
                "`{name}` runs {targets:?}, not each test target once"
            );
        }
    }

    #[test]
    fn a_later_part_runs_the_archive_of_part_1() {
        let groups = [ALL_A, Group::Part(&SPLIT, 1), Group::Part(&SPLIT, 2), Group::Rest];
        assert_eq!([1, 2, 3, 4].map(|shard| archive_of(&groups, shard)), [1, 2, 2, 4]);
    }

    #[test]
    fn the_windows_workflow_builds_each_archive_and_runs_each_shard() {
        // A checkout with core.autocrlf has CRLF line endings.
        let lf = include_str!("../../.github/workflows/windows-tests.yml").replace("\r\n", "\n");
        assert_eq!(workflow(&lf, GROUPS), Ok(()));
        assert_eq!(workflow(&lf.replace('\n', "\r\n"), GROUPS), Ok(()));
        for (id, from, to) in [
            ("build", "shard: [1, 3, ", "shard: [1, "),
            ("build", "GATE_SHARDS: ", "GATE_SHARDS: 1"),
            ("build", "GATE_SHARD: ${{ matrix.shard }}", "GATE_SHARD: 1"),
            ("test", "- { shard: 2, archive: 1 }", "- { shard: 2, archive: 2 }"),
            ("test", "- { shard: 3, archive: 3 }", ""),
            ("test", "GATE_SHARDS: ", "GATE_SHARDS: 1"),
            ("test", "GATE_SHARD: ${{ matrix.shard }}", "GATE_SHARD: 1"),
            ("times", "GATE_SHARDS: ", "GATE_SHARDS: 1"),
        ] {
            let at = lf.find(&format!("\n  {id}:\n")).unwrap();
            let changed = format!("{}{}", &lf[..at], lf[at..].replacen(from, to, 1));
            assert_ne!(changed, lf, "{from}");
            let e = workflow(&changed, GROUPS).unwrap_err();
            assert!(e.contains(&format!("in the `{id}` job")), "{from}: {e}");
        }
        assert!(workflow(&lf.replace("\n  test:\n", "\n  tests:\n"), GROUPS).unwrap_err().contains("missing `test` job"));
    }

    #[test]
    fn the_workspace_doc_tests_skip_the_cdylib_thumbnail_handler() {
        let ws = members(&crate::metadata().unwrap()).unwrap();
        let doctests = |name: &str| ws.iter().find(|m| m.name == name).map(|m| m.doctests);
        assert_eq!(doctests("vectorcraft-thumbnail-handler"), Some(false));
        assert_eq!(doctests("vectorcraft-color"), Some(true));
        assert_eq!(doctests("vectorcraft-cli"), Some(true));
    }

    #[test]
    fn a_feature_only_another_shard_turns_on_is_a_difference() {
        let ws = [m("lib"), m("geom")];
        let workspace = "\
lib v0.1.0 (/w/lib)|default,synth
geom v0.1.0 (/w/geom)|
geom v0.18.0 (https://github.com/x/y?rev=1#1)|old
lib v0.1.0 (/w/lib)|default,synth (*)
";
        let alone = "\
lib v0.1.0 (/w/lib)|default
geom v0.1.0 (/w/geom)|
";
        let workspace = tree_features(workspace, &ws);
        assert_eq!(workspace["lib"], BTreeSet::from(["default,synth".to_owned()]));
        assert_eq!(workspace["geom"], BTreeSet::from([String::new()]));
        let alone = tree_features(alone, &ws);
        let differences = feature_differences("shard 4", &ws, &workspace, &alone);
        assert_eq!(differences, ["lib: features [default] in shard 4, [default,synth] with the whole workspace"]);
        assert!(feature_differences("shard 4", &ws, &workspace, &workspace).is_empty());
        assert_eq!(
            feature_differences("shard 4", &[m("lib")], &workspace, &BTreeMap::new()),
            ["lib: features absent in shard 4, [default,synth] with the whole workspace"]
        );
    }

    #[test]
    fn the_harness_of_the_interface_is_no_difference_and_its_other_features_are() {
        let sets = |krate: &str, features: &str| BTreeMap::from([(krate.to_owned(), BTreeSet::from([features.to_owned()]))]);
        let ui = "vectorcraft-ui-egui";
        let differs = |krate: &str, workspace: &str, alone: &str| {
            !feature_differences("shard 1", &[m(krate)], &sets(krate, workspace), &sets(krate, alone)).is_empty()
        };
        assert!(!differs(ui, "default,testing", "default"));
        assert!(differs(ui, "default,interface-fonts,testing", "default"));
        assert!(differs("vectorcraft-tools", "default,testing", "default"), "the feature of another crate");
        assert!(!feature_differences("shard 1", &[m(ui)], &sets(ui, "testing"), &BTreeMap::new()).is_empty(), "a crate the shard does not build");
    }

    #[test]
    fn a_feature_a_narrowed_build_loses_is_a_difference() {
        let workspace = "\
app v0.1.0 (/w/app)|
lib v0.1.0 (/w/lib)|default,count
shared v0.1.0 (https://github.com/x/y?rev=1#1)|synth,tree
random v1.0.0|std
other v0.1.0 (/w/other)|more
";
        let alone = "\
app v0.1.0 (/w/app)|
lib v0.1.0 (/w/lib)|default
lib v0.1.0 (/w/lib)|default (*)
shared v0.1.0 (https://github.com/x/y?rev=1#1)|tree
random v1.0.0|
";
        assert_eq!(
            narrowed_differences(workspace, alone),
            [
                "lib v0.1.0: features [default], [count,default] with the whole workspace",
                "random v1.0.0: features [], [std] with the whole workspace",
                "shared v0.1.0: features [tree], [synth,tree] with the whole workspace",
            ]
        );
        // The order in which `cargo tree` lists packages and features does not count.
        let same = "\
shared v0.1.0 (https://github.com/x/y?rev=1#1)|tree,synth
lib v0.1.0 (/w/lib)|count,default
";
        assert_eq!(check_narrowed(WINDOWS_TARGET, workspace, same), Ok(()));
        let refused = check_narrowed(WINDOWS_TARGET, workspace, alone).unwrap_err();
        assert!(refused.starts_with("3 package(s)") && refused.contains("\n  random v1.0.0: features []"), "{refused}");
        assert!(refused.contains(WINDOWS_TARGET), "{refused}");
    }

    #[test]
    fn a_shard_members_block_has_one_line_for_each_group() {
        let lines: Vec<String> =
            [Group::Part(&SPLIT, 1), Group::Targets(&[(Targets::All, &["b", "c"])]), Group::Rest].iter().map(members_line).collect();
        assert_eq!(lines, ["a", "b c", "(rest)"]);
        assert_eq!(shard_members("    shard-members: |\n      a b\n      (rest)\n    next: 1\n"), ["a b", "(rest)"]);
        assert_eq!(shard_members("    shard-members: |\n      a   b\n\n      (rest)\n\n    next: 1\n"), ["a b", "(rest)"]);
        assert!(shard_members("test-shards: 6\n").is_empty());
    }
}
