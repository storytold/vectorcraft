//! The groups of the Linux gate: `.github/workflows/ci.yml` has one job for each group of
//! [`GATE_GROUPS`]. The job builds the tests of the group's crates (`cargo xtask ci group <group>
//! build`) and runs them (`cargo xtask ci group <group> tests`), so they wait for no other group's
//! build. A crate that no group names goes to the group that has [`Group::Rest`], so a new crate is
//! tested without a change here.
//!
//! Cargo resolves features over the packages a command selects. Every group therefore also selects
//! the desktop app ([`APP`]), whose dependencies and dev-dependencies turn on the workspace's
//! features, so each group compiles its dependencies as `cargo test --workspace` does and takes
//! them from the one cache entry. A group that does not test the app names its targets one by one,
//! and nothing of the app is built ([`Selection::with_app`]).

use std::collections::{BTreeSet, HashMap};

use serde_json::Value;

use crate::shards::{self, Group, Member, Targets};

/// One test job of ci.yml.
#[derive(Debug, Clone, Copy)]
pub struct GateGroup {
    /// The id of the job, and the argument of `cargo xtask ci group`.
    pub name: &'static str,
    /// The crates whose tests the job builds and runs.
    pub group: Group,
}

/// The groups in order. ci.yml's `shard-members` names their crates in the same order.
///
/// In CI run 51994595077 of 2026-12-26 the library of vectorcraft-engine was ready after 10 minutes of
/// the build, and that of vectorcraft-ui-egui 8 minutes later. Every group but `formats` waits for the
/// first when a change reaches it, and `interface`, `interface-tests` and `rest` also for the second.
/// The crates of `formats` take their test helpers from vectorcraft-testkit-core, which does not need
/// the engine. The test executables of vectorcraft-engine's and vectorcraft-ui-egui's own unit tests are
/// the largest, so each of the two crates has a group without its test crates.
pub const GATE_GROUPS: &[GateGroup] = &[
    GateGroup { name: "interface", group: Group::Targets(&[(Targets::All, &["vectorcraft-ui-egui"])]) },
    GateGroup {
        name: "interface-tests",
        group: Group::Targets(&[(
            Targets::All,
            &["vectorcraft-ui-egui-tests-canvas", "vectorcraft-ui-egui-tests-dialogs", "vectorcraft-ui-egui-tests-panels"],
        )]),
    },
    GateGroup { name: "engine", group: Group::Targets(&[(Targets::All, &["vectorcraft-engine"])]) },
    GateGroup {
        name: "engine-tests",
        group: Group::Targets(&[(
            Targets::All,
            &[
                "vectorcraft-engine-test-support",
                "vectorcraft-engine-tests-draw",
                "vectorcraft-engine-tests-files",
                "vectorcraft-engine-tests-paint",
                "vectorcraft-engine-tests-session",
            ],
        )]),
    },
    // Neither these crates nor their tests need vectorcraft-engine or vectorcraft-ui-egui. A test
    // that needs a session is in a vectorcraft-engine-tests crate.
    GateGroup {
        name: "formats",
        group: Group::Targets(&[(
            Targets::All,
            &[
                "vectorcraft-effects",
                "vectorcraft-eps",
                "vectorcraft-eps-read",
                "vectorcraft-js",
                "vectorcraft-pdf",
                "vectorcraft-render",
                "vectorcraft-svg",
                "vectorcraft-three-d",
                "vectorcraft-trace",
            ],
        )]),
    },
    GateGroup { name: "rest", group: Group::Rest },
];

/// The desktop app, which every group selects for its features.
const APP: &str = "vectorcraft";

/// The position of the group called `name`.
fn find(name: &str) -> Result<usize, String> {
    GATE_GROUPS.iter().position(|g| g.name == name).ok_or_else(|| {
        let known: Vec<&str> = GATE_GROUPS.iter().map(|g| g.name).collect();
        format!("`{name}` is not a group of the gate; the groups are {} (xtask/src/gate_groups.rs)", known.join(", "))
    })
}

/// The crates of each group of `groups`, after the checks of [`shards::assign`]: every named crate
/// is a workspace member, and every member is tested by one group.
fn assign(groups: &[GateGroup], members: &[Member]) -> Result<Vec<Vec<Member>>, String> {
    let all: Vec<Group> = groups.iter().map(|g| g.group).collect();
    let shards =
        shards::assign(&all, members).map_err(|e| format!("xtask/src/gate_groups.rs › GATE_GROUPS, with each group counted as a shard: {e}"))?;
    Ok(shards.into_iter().map(|s| s.runs.into_iter().flat_map(|r| r.crates).collect()).collect())
}

/// The crates of the group called `name`. The job's steps after the build use this, because the
/// build step already ran [`check`].
pub fn assigned(name: &str) -> Result<Vec<Member>, String> {
    let at = find(name)?;
    Ok(assign(GATE_GROUPS, &shards::members(&crate::metadata()?)?)?.swap_remove(at))
}

/// The crates of the group called `name`, after the checks that ci.yml runs every group and that
/// the group builds with the features of `cargo test --workspace`.
pub fn check(name: &str) -> Result<Vec<Member>, String> {
    find(name)?;
    checked(&[name])?;
    assigned(name)
}

/// The part of `cargo xtask shards` about the groups: [`check`] for each, and their crates.
pub fn run() -> Result<(), String> {
    let names: Vec<&str> = GATE_GROUPS.iter().map(|g| g.name).collect();
    checked(&names)?;
    for name in names {
        println!("group {name}: tests of {}", shards::names(&assigned(name)?));
    }
    println!("OK: every workspace member is tested in one group of ci.yml, with the features `cargo test --workspace` gives it.");
    Ok(())
}

/// The checks of [`check`] for the groups called `names`.
fn checked(names: &[&str]) -> Result<(), String> {
    workflow(include_str!("../../.github/workflows/ci.yml"), GATE_GROUPS)?;
    let meta = crate::metadata()?;
    let members = shards::members(&meta)?;
    let mut selections = Vec::new();
    for (group, crates) in GATE_GROUPS.iter().zip(assign(GATE_GROUPS, &members)?) {
        if names.contains(&group.name) {
            selections.push((group.name, Selection::with_app(crates, &meta)?));
        }
    }
    let selections = selections.iter().map(|(name, s)| (format!("group {name}"), s.packages(), s.crates())).collect::<Vec<_>>();
    shards::check_features(None, &members, &selections)
}

/// The names of the workspace crates that a build of the crates `built` compiles, with their own names.
/// With `tests` it is a build of their tests, which also uses their dev-dependencies. `meta` is
/// `cargo metadata`'s output.
pub fn compiled<'a>(meta: &'a Value, built: &[&str], tests: bool) -> BTreeSet<&'a str> {
    let packages = || meta["packages"].as_array().into_iter().flatten();
    let named: HashMap<&str, &Value> = packages().filter_map(|p| Some((p["name"].as_str()?, p))).collect();
    let mut reached = BTreeSet::new();
    let mut open: Vec<&str> = named.keys().copied().filter(|name| built.contains(name)).collect();
    while let Some(name) = open.pop() {
        let Some(package) = named.get(name).filter(|_| reached.insert(name)) else { continue };
        let dev = tests && built.contains(&name);
        let used = package["dependencies"].as_array().into_iter().flatten().filter(|d| dev || d["kind"] != "dev");
        open.extend(used.filter_map(|d| d["name"].as_str()));
    }
    reached
}

/// The workspace member [`APP`]; `meta` is `cargo metadata`'s output.
fn app(meta: &Value) -> Result<Member, String> {
    let app = shards::members(meta)?.into_iter().find(|m| m.name == APP);
    app.ok_or_else(|| format!("no workspace member is named `{APP}` (xtask/src/gate_groups.rs › APP)"))
}

/// The packages and test targets of a cargo command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    crates: Vec<Member>,
    /// The app, selected for its features, when `crates` leaves it out.
    app: Option<Member>,
    targets: Vec<String>,
}

impl Selection {
    /// `targets` (as `cargo test` takes them) of `crates`.
    pub fn of(crates: Vec<Member>, targets: &[&str]) -> Selection {
        Selection { crates, app: None, targets: targets.iter().map(|t| (*t).to_owned()).collect() }
    }

    /// Every test target of the app; `meta` is `cargo metadata`'s output.
    pub fn app(meta: &Value) -> Result<Selection, String> {
        Selection::with_app(vec![app(meta)?], meta)
    }

    /// The library, binary and integration tests of `crates`, with the app selected beside them for
    /// its features; `meta` is `cargo metadata`'s output.
    ///
    /// `--bins` and `--tests` would also build the app's, so without the app in `crates` each
    /// binary and integration test is named. Cargo then builds the named target of every selected
    /// package that has one, so a target with the name of one of the app's is an error.
    pub fn with_app(crates: Vec<Member>, meta: &Value) -> Result<Selection, String> {
        let targets_of = |id: &str| {
            let package = meta["packages"].as_array().into_iter().flatten().find(|p| p["id"].as_str() == Some(id));
            package.and_then(|p| p["targets"].as_array()).into_iter().flatten().filter_map(selector).collect::<Vec<_>>()
        };
        let mut targets: Vec<String> = Vec::new();
        for selector in crates.iter().flat_map(|m| targets_of(&m.id)) {
            if !targets.contains(&selector) {
                targets.push(selector);
            }
        }
        if crates.iter().any(|m| m.name == APP) {
            let library = targets.iter().any(|t| t == LIBRARY).then_some(LIBRARY);
            return Ok(Selection::of(crates, &library.into_iter().chain(["--bins", "--tests"]).collect::<Vec<_>>()));
        }
        if targets.is_empty() {
            return Err(format!("{} have no library, binary or integration test to build", shards::names(&crates)));
        }
        let app = app(meta)?;
        let own: BTreeSet<String> = targets_of(&app.id).into_iter().collect();
        if let Some(shared) = targets.iter().find(|t| own.contains(*t)) {
            return Err(format!(
                "`{shared}` is a target of `{APP}` and of one of {}, so their build would build the app's too (rename one of them)",
                shards::names(&crates)
            ));
        }
        Ok(Selection { crates, app: Some(app), targets })
    }

    /// The crates whose tests the command builds.
    pub fn crates(&self) -> &[Member] {
        &self.crates
    }

    /// The `-p` arguments.
    pub fn packages(&self) -> Vec<String> {
        let mut args = shards::select(&self.crates);
        args.extend(shards::select(self.app.as_slice()));
        args
    }

    /// The target arguments.
    pub fn targets(&self) -> Vec<String> {
        self.targets.iter().flat_map(|t| t.split(' ')).map(str::to_owned).collect()
    }

    /// The selection for messages.
    pub fn shown(&self) -> String {
        let app = if self.app.is_some() { format!(", with {APP}'s features") } else { String::new() };
        format!("{} ({} crates{app})", self.targets.join(" "), self.crates.len())
    }
}

/// The [`selector`] of a library.
const LIBRARY: &str = "--lib";

/// The argument, as a shell would take it, that selects the `cargo metadata` target `t` for a test
/// build: `None` for an example, a benchmark or a build script.
fn selector(t: &Value) -> Option<String> {
    let name = t["name"].as_str()?;
    t["kind"].as_array()?.iter().filter_map(Value::as_str).find_map(|kind| match kind {
        "lib" | "rlib" | "dylib" | "cdylib" | "staticlib" | "proc-macro" => Some(LIBRARY.to_owned()),
        "bin" => Some(format!("--bin {name}")),
        "test" => Some(format!("--test {name}")),
        _ => None,
    })
}

/// The lines of the job `id` in `workflow`, without blank lines or comment lines.
pub fn job<'a>(workflow: &'a str, id: &str) -> Option<Vec<&'a str>> {
    let key = format!("  {id}:");
    let mut jobs = workflow.lines().skip_while(|l| *l != "jobs:").skip(1);
    jobs.find(|l| *l == key)?;
    Some(jobs.filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')).take_while(|l| l.starts_with("   ")).collect())
}

/// The lines of a job field, including its key.
fn field<'a, 'b>(job: &'a [&'b str], key: &str) -> &'a [&'b str] {
    let key = format!("    {key}:");
    let Some(start) = job.iter().position(|l| l.starts_with(&key)) else { return &[] };
    let end = job[start + 1..].iter().position(|l| !l.starts_with("     ")).map_or(job.len(), |n| start + 1 + n);
    &job[start..end]
}

/// Checks that ci.yml's `workflow` runs every group of `groups`. Each group has a job with its name
/// as the id. Every job repeats the first job's env, outputs and steps. The steps list the groups'
/// crates and names in order and use the job id to build and test its group.
/// The `gate` job waits for every group, and so does the `earlier-names` job while there is one.
fn workflow(workflow: &str, groups: &[GateGroup]) -> Result<(), String> {
    const WHERE: &str = ".github/workflows/ci.yml does not match xtask/src/gate_groups.rs › GATE_GROUPS";
    let names: Vec<&str> = groups.iter().map(|g| g.name).collect();
    let group_job = |id: &str| job(workflow, id).ok_or_else(|| format!("{WHERE}: missing `{id}` job"));
    if let Some((first, others)) = names.split_first() {
        let reference = group_job(first)?;
        let steps = field(&reference, "steps");
        let step_source = steps.join("\n");
        let expected: Vec<String> = groups.iter().map(|g| shards::members_line(&g.group)).collect();
        let found = shards::shard_members(&step_source);
        if found != expected {
            return Err(format!("{WHERE}: the `{first}` job's shard-members\n  found:    {found:?}\n  expected: {expected:?}"));
        }
        let groups_line = format!("groups=({})", names.join(" "));
        for text in [
            groups_line.as_str(),
            "command: cargo xtask ci group ${{ github.job }} build",
            "command: ${{ (github.event_name != 'pull_request' || startsWith(github.head_ref, 'group/')) && 'NEXTEST_PROFILE=all-failures ' || '' }}cargo xtask ci group ${{ github.job }} tests",
        ] {
            if !steps.iter().any(|l| l.trim() == text) {
                return Err(format!("{WHERE}: the `{first}` job has no `{text}`"));
            }
        }
        for name in others {
            let copy = group_job(name)?;
            for key in ["env", "outputs", "steps"] {
                let expected = field(&reference, key);
                let found = field(&copy, key);
                for index in 0..expected.len().max(found.len()) {
                    if expected.get(index) != found.get(index) {
                        let expected = expected.get(index).copied().unwrap_or("<end of field>");
                        let found = found.get(index).copied().unwrap_or("<end of field>");
                        return Err(format!(
                            "{WHERE}: the `{name}` job differs from `{first}` in `{key}`\n  found:    {found:?}\n  expected: {expected:?}"
                        ));
                    }
                }
            }
        }
    }
    let has = |id: &str, job: &[&str], text: &str| {
        if job.iter().any(|l| l.trim() == text) { Ok(()) } else { Err(format!("{WHERE}: the `{id}` job has no `{text}`")) }
    };
    let gate = job(workflow, "gate").unwrap_or_default();
    has("gate", &gate, &format!("needs: [turn, start, {}]", names.join(", ")))?;
    has("gate", &gate, &format!("for group in {}; do", names.join(" ")))?;
    // This job goes away when the signing policy no longer names its checks. It never runs on a pull
    // request, so it does not need `start`.
    if let Some(earlier) = job(workflow, "earlier-names") {
        has("earlier-names", &earlier, &format!("needs: [turn, {}]", names.join(", ")))?;
        // The row of the check that stands for every group.
        let row =
            earlier.iter().position(|l| l.trim() == "- check: gate / select legs").map_or(&[][..], |at| &earlier[at..earlier.len().min(at + 2)]);
        has("earlier-names", row, &format!("groups: {}", names.join(" ")))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CI: &str = include_str!("../../.github/workflows/ci.yml");

    fn real() -> (Value, Vec<Member>) {
        let meta = crate::metadata().unwrap();
        let members = shards::members(&meta).unwrap();
        (meta, members)
    }

    /// A `cargo metadata` output whose packages are `(name, [(kind, target)])`.
    fn meta(packages: &[(&str, &[(&str, &str)])]) -> Value {
        let id = |name: &str| format!("path+file:///w/{name}#0.1.0");
        let packages: Vec<Value> = packages
            .iter()
            .map(|(name, targets)| {
                let targets: Vec<Value> = targets.iter().map(|(kind, t)| serde_json::json!({ "kind": [kind], "name": t })).collect();
                serde_json::json!({ "name": name, "id": id(name), "version": "0.1.0", "targets": targets })
            })
            .collect();
        let ids: Vec<Value> = packages.iter().map(|p| p["id"].clone()).collect();
        serde_json::json!({ "packages": packages, "workspace_members": ids })
    }

    fn pick(meta: &Value, names: &[&str]) -> Vec<Member> {
        shards::members(meta).unwrap().into_iter().filter(|m| names.contains(&m.name.as_str())).collect()
    }

    #[test]
    fn a_name_that_is_no_group_is_refused() {
        for name in ["", "engines", "Engine", "gate"] {
            let e = assigned(name).unwrap_err();
            assert!(e.contains(&format!("`{name}` is not a group")) && e.contains("the groups are interface, interface-tests, engine,"), "{e}");
        }
    }

    /// The jobs' build times depend on this: the unit tests of the two large crates build apart from
    /// their test crates, three of the groups do not wait for the library of vectorcraft-ui-egui, and
    /// one of the three does not wait for the library of vectorcraft-engine either.
    #[test]
    fn the_large_crates_have_groups_of_their_own_and_other_groups_do_not_compile_them() {
        let (meta, _) = real();
        let names = |group: &str| assigned(group).unwrap().into_iter().map(|m| m.name).collect::<Vec<_>>();
        let compiled = |group: &str| compiled(&meta, &names(group).iter().map(String::as_str).collect::<Vec<_>>(), true);
        assert_eq!((names("engine"), names("interface")), (vec!["vectorcraft-engine".to_owned()], vec!["vectorcraft-ui-egui".to_owned()]));
        assert!(compiled("interface-tests").contains("vectorcraft-ui-egui"));
        for group in ["engine", "engine-tests", "formats"] {
            let compiled = compiled(group);
            assert!(compiled.contains("vectorcraft-doc") && !compiled.contains("vectorcraft-ui-egui"), "{group}: {compiled:?}");
            assert_eq!(compiled.contains("vectorcraft-engine"), group != "formats", "{group}: {compiled:?}");
        }
    }

    /// For engine source changes, selection follows reverse dependencies of any kind. A
    /// dev-dependency on the engine in a crate that vectorcraft-testkit-core uses would select
    /// `formats` again.
    #[test]
    fn a_change_to_engine_source_files_does_not_reach_the_formats_group() {
        let (meta, _) = real();
        let packages = meta["packages"].as_array().unwrap();
        let mut reached = BTreeSet::from(["vectorcraft-engine"]);
        loop {
            let uses = |p: &Value| p["dependencies"].as_array().unwrap().iter().any(|d| reached.contains(d["name"].as_str().unwrap()));
            let more: Vec<&str> = packages.iter().filter(|p| uses(p)).filter_map(|p| p["name"].as_str()).collect();
            let before = reached.len();
            reached.extend(more);
            if reached.len() == before {
                break;
            }
        }
        assert!(reached.contains("vectorcraft-engine-tests-files"), "{reached:?}");
        let formats = assigned("formats").unwrap();
        let selected: Vec<&str> = formats.iter().map(|m| m.name.as_str()).filter(|name| reached.contains(name)).collect();
        assert_eq!(selected, Vec::<&str>::new());
    }

    #[test]
    fn every_workspace_member_is_tested_in_one_group() {
        let (_, members) = real();
        let groups = assign(GATE_GROUPS, &members).unwrap();
        let mut tested: Vec<String> = groups.into_iter().flatten().map(|m| m.name).collect();
        tested.sort_unstable();
        let mut all: Vec<String> = members.into_iter().map(|m| m.name).collect();
        all.sort_unstable();
        assert_eq!(tested, all);
        // A group's job builds every test target of its crates, and no split's part.
        let whole = |g: &Group| match g {
            Group::Targets(lists) => lists.iter().all(|(t, _)| *t == Targets::All),
            Group::Rest => true,
            Group::Part(..) => false,
        };
        assert!(GATE_GROUPS.iter().all(|g| whole(&g.group)));
    }

    #[test]
    fn a_new_crate_goes_to_the_rest_and_a_renamed_one_fails() {
        const NAMED: GateGroup = GateGroup { name: "named", group: Group::Targets(&[(Targets::All, &["b"])]) };
        const REST: GateGroup = GateGroup { name: "rest", group: Group::Rest };
        let names = |groups: Vec<Vec<Member>>| groups.iter().map(|g| shards::names(g)).collect::<Vec<_>>();
        let with = |packages: &[&str]| {
            let targets: &[(&str, &str)] = &[("lib", "l")];
            shards::members(&meta(&packages.iter().map(|p| (*p, targets)).collect::<Vec<_>>())).unwrap()
        };
        assert_eq!(names(assign(&[NAMED, REST], &with(&["a", "b", "new"])).unwrap()), ["b", "a, new"]);
        let renamed = assign(&[NAMED, REST], &with(&["a", "b2"])).unwrap_err();
        assert!(renamed.contains("GATE_GROUPS") && renamed.contains("`b`, which is not a workspace member"), "{renamed}");
        assert!(assign(&[NAMED, NAMED, REST], &with(&["a", "b"])).unwrap_err().contains("`b` is in shard 1 and shard 2"));
    }

    #[test]
    fn a_group_without_the_app_names_its_targets_and_selects_the_app_for_its_features() {
        let app: (&str, &[(&str, &str)]) = ("vectorcraft", &[("bin", "vectorcraft"), ("test", "app_it"), ("custom-build", "build-script-build")]);
        let ws = meta(&[
            app,
            ("engine", &[("lib", "engine"), ("test", "it"), ("test", "text"), ("example", "bench")]),
            ("cli", &[("bin", "cli"), ("test", "it")]),
            ("clash", &[("lib", "clash"), ("test", "app_it")]),
            ("bare", &[("example", "e")]),
        ]);
        let both = Selection::with_app(pick(&ws, &["engine", "cli"]), &ws).unwrap();
        assert_eq!(both.targets(), ["--lib", "--test", "it", "--test", "text", "--bin", "cli"]);
        let id = |name: &str| format!("path+file:///w/{name}#0.1.0");
        assert_eq!(both.packages(), ["-p".to_owned(), id("engine"), "-p".into(), id("cli"), "-p".into(), id("vectorcraft")]);
        assert_eq!(both.shown(), "--lib --test it --test text --bin cli (2 crates, with vectorcraft's features)");
        // Without a library in the group Cargo would fail on `--lib`.
        assert_eq!(Selection::with_app(pick(&ws, &["cli"]), &ws).unwrap().targets(), ["--bin", "cli", "--test", "it"]);
        // A group that tests the app takes every target, and selects it once.
        let rest = Selection::with_app(pick(&ws, &["vectorcraft", "engine"]), &ws).unwrap();
        assert_eq!((rest.targets(), rest.packages().len()), (["--lib", "--bins", "--tests"].map(String::from).to_vec(), 4));
        assert_eq!(Selection::with_app(pick(&ws, &["vectorcraft"]), &ws).unwrap().targets(), ["--bins", "--tests"]);
        let clash = Selection::with_app(pick(&ws, &["clash"]), &ws).unwrap_err();
        assert!(clash.contains("`--test app_it` is a target of `vectorcraft`"), "{clash}");
        assert!(Selection::with_app(pick(&ws, &["bare"]), &ws).unwrap_err().contains("no library, binary or integration test"));
    }

    /// Each crate a pull request's selection can leave in a group, alone: none has a test target
    /// with the name of one of the app's.
    #[test]
    fn no_crate_of_the_workspace_shares_a_test_target_name_with_the_app() {
        let (meta, members) = real();
        for m in members {
            let name = m.name.clone();
            let selection = Selection::with_app(vec![m], &meta).unwrap();
            assert_eq!(selection.app.is_none(), name == APP, "{name}");
        }
    }

    #[test]
    fn ci_runs_every_group_and_waits_for_each() {
        // A checkout with core.autocrlf has CRLF line endings.
        let lf = CI.replace("\r\n", "\n");
        assert_eq!(workflow(&lf, GATE_GROUPS), Ok(()));
        assert_eq!(workflow(&lf.replace('\n', "\r\n"), GATE_GROUPS), Ok(()));
        for (id, from, to, why) in [
            ("interface", " vectorcraft-engine-tests-session\n", "\n", "the `interface` job's shard-members"),
            ("interface", " formats rest)\n", " rest formats)\n", "the `interface` job has no `groups=(interface"),
            ("interface", " formats rest)\n", " formats)\n", "the `interface` job has no `groups=(interface"),
            (
                "interface",
                "ci group ${{ github.job }} build\n",
                "ci group engine build\n",
                "the `interface` job has no `command: cargo xtask ci group",
            ),
            (
                "interface",
                "ci group ${{ github.job }} tests\n",
                "ci group ${{ github.job }}\n",
                "the `interface` job has no `command: ${{ (github.event_name",
            ),
            ("interface", "}}cargo xtask ci group", "}}echo cargo xtask ci group", "the `interface` job has no `command: ${{ (github.event_name"),
            ("engine", "\n  engine:\n", "\n  motor:\n", "missing `engine` job"),
            (
                "engine",
                "fetch-depth: 2",
                "fetch-depth: 1",
                "the `engine` job differs from `interface` in `steps`\n  found:    \"          fetch-depth: 1\"",
            ),
            ("rest", "            (rest)\n", "            (other)\n", "the `rest` job differs from `interface` in `steps`"),
            ("gate", " formats rest; do", " rest; do", "the `gate` job has no `for group in"),
            ("gate", " formats, rest]\n", " formats]\n", "the `gate` job has no `needs:"),
            ("gate", "[turn, start, ", "[turn, ", "the `gate` job has no `needs:"),
            ("earlier-names", " formats, rest]\n", " formats]\n", "the `earlier-names` job has no `needs:"),
            ("earlier-names", " formats rest\n", " formats\n", "the `earlier-names` job has no `groups: interface"),
        ] {
            let at = lf.find(&format!("\n  {id}:\n")).unwrap();
            let changed = format!("{}{}", &lf[..at], lf[at..].replacen(from, to, 1));
            assert_ne!(changed, lf, "{from}");
            let e = workflow(&changed, GATE_GROUPS).unwrap_err();
            assert!(e.contains(why), "{why}: {e}");
        }
        // The full list under another check does not stand for the row of `gate / select legs`.
        let every = GATE_GROUPS.iter().map(|g| g.name).collect::<Vec<_>>().join(" ");
        let (rows, moved) = (format!("groups: {every}\n"), "groups: engine engine-tests formats rest\n");
        assert_eq!((lf.matches(&rows).count(), lf.matches(moved).count()), (1, 1));
        let swapped = lf.replace(&rows, "groups: rest\n").replace(moved, &rows);
        assert!(workflow(&swapped, GATE_GROUPS).unwrap_err().contains("the `earlier-names` job has no `groups: interface"));
        // Without the job nothing asks for it.
        assert_eq!(workflow(&lf.replace("\n  earlier-names:\n", "\n  later-names:\n"), GATE_GROUPS), Ok(()));
    }
}
