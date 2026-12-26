//! The groups of the Linux gate: `.github/workflows/ci.yml` calls the shared gate once for each
//! group of [`GATE_GROUPS`], and each call builds the tests of its own crates and runs them, so
//! they wait for no other group's build.
//!
//! A group with several shards builds its tests in one job and runs them on several (`cargo xtask
//! ci archive <group>`, `ci shard <group>` and `ci doctests <group>`). The shared gate uploads its
//! archives under fixed names, so only one group can. Every other group builds and runs its tests
//! in one job (`cargo xtask ci group <group>`). A crate that no group names goes to the group that
//! has [`Group::Rest`].
//!
//! Cargo resolves features over the packages a command selects. Every group therefore also selects
//! the desktop app ([`APP`]), whose dependencies and dev-dependencies turn on the workspace's
//! features, so each group compiles its dependencies as `cargo test --workspace` does and takes
//! them from the one cache entry. A group that does not test the app names its targets one by one,
//! and nothing of the app is built ([`Selection::with_app`]).

use std::collections::BTreeSet;

use serde_json::Value;

use crate::shards::{self, Group, Member, Shard, Targets, UI_EGUI};

/// One gate call of ci.yml.
#[derive(Debug, Clone, Copy)]
pub struct GateGroup {
    /// The name of the call's checks in GitHub, and the argument of the `cargo xtask ci` commands.
    pub name: &'static str,
    /// What the call's test legs run; one entry for a group that builds and tests in one job.
    pub shards: &'static [Group],
}

/// The groups in order. The lines of `shard-members` in ci.yml's `groups` job name their crates in
/// the same order.
pub const GATE_GROUPS: &[GateGroup] = &[
    GateGroup { name: "interface", shards: &[Group::Part(&UI_EGUI, 1), Group::Part(&UI_EGUI, 2)] },
    GateGroup { name: "engine", shards: &[Group::Targets(&[(Targets::All, &["vectorcraft-engine", "vectorcraft-engine-test-support"])])] },
    GateGroup {
        name: "engine-draw",
        shards: &[Group::Targets(&[(Targets::All, &["vectorcraft-engine-tests-draw", "vectorcraft-engine-tests-paint"])])],
    },
    GateGroup {
        name: "engine-files",
        shards: &[Group::Targets(&[(Targets::All, &["vectorcraft-engine-tests-files", "vectorcraft-engine-tests-session"])])],
    },
    GateGroup { name: "rest", shards: &[Group::Rest] },
];

/// The desktop app, which every group selects for its features.
const APP: &str = "vectorcraft";

/// The position and the entry of the group called `name`.
fn find(name: &str) -> Result<(usize, &'static GateGroup), String> {
    GATE_GROUPS.iter().enumerate().find(|(_, g)| g.name == name).ok_or_else(|| {
        let known: Vec<&str> = GATE_GROUPS.iter().map(|g| g.name).collect();
        format!("`{name}` is not a group of the gate; the groups are {} (xtask/src/gate_groups.rs)", known.join(", "))
    })
}

/// The shards of each group of `groups`, after the checks of [`shards::assign`] over all of them:
/// every named crate is a workspace member, and every member is tested by one group.
fn assign(groups: &[GateGroup], members: &[Member]) -> Result<Vec<Vec<Shard>>, String> {
    let all: Vec<Group> = groups.iter().flat_map(|g| g.shards.iter().copied()).collect();
    let mut shards = shards::assign(&all, members)
        .map_err(|e| format!("the shards of xtask/src/gate_groups.rs › GATE_GROUPS, counted over every group: {e}"))?
        .into_iter();
    Ok(groups.iter().map(|g| shards.by_ref().take(g.shards.len()).collect()).collect())
}

/// The shards of the group called `name`. A shard that runs its tests from an archive uses this:
/// the archive's build already ran [`check`].
pub fn assigned(name: &str) -> Result<Vec<Shard>, String> {
    let (at, _) = find(name)?;
    Ok(assign(GATE_GROUPS, &shards::members(&crate::metadata()?)?)?.swap_remove(at))
}

/// The shards of the group called `name`, after the checks that ci.yml calls every group and that
/// the group builds with the features of `cargo test --workspace`.
pub fn check(name: &str) -> Result<Vec<Shard>, String> {
    find(name)?;
    checked(&[name])?;
    assigned(name)
}

/// The part of `cargo xtask shards` about the groups: [`check`] for each, and their crates.
pub fn run() -> Result<(), String> {
    let names: Vec<&str> = GATE_GROUPS.iter().map(|g| g.name).collect();
    checked(&names)?;
    for name in names {
        let shards = assigned(name)?;
        let crates = shards.first().map(|s| shards::describe(&s.runs)).unwrap_or_default();
        println!("group {name}: tests of {crates}, on {} test job(s)", shards.len());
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
    for (group, shards) in GATE_GROUPS.iter().zip(assign(GATE_GROUPS, &members)?) {
        if names.contains(&group.name) {
            selections.push((group.name, Selection::with_app(crates(&shards), &meta)?));
        }
    }
    shards::check_features(&members, &selections.iter().map(|(name, s)| (format!("group {name}"), s.packages(), s.crates())).collect::<Vec<_>>())
}

/// The crates `shards` test, each once.
pub fn crates(shards: &[Shard]) -> Vec<Member> {
    let mut all: Vec<Member> = Vec::new();
    for m in shards.iter().flat_map(|s| &s.runs).flat_map(|r| &r.crates) {
        if !all.contains(m) {
            all.push(m.clone());
        }
    }
    all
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
        let app = shards::members(meta)?.into_iter().find(|m| m.name == APP);
        let app = app.ok_or_else(|| format!("no workspace member is named `{APP}` (xtask/src/gate_groups.rs › APP)"))?;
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

/// The lines of the job `id` in `workflow`, trimmed, without the comments.
fn job<'a>(workflow: &'a str, id: &str) -> Vec<&'a str> {
    let key = format!("  {id}:");
    let jobs = workflow.lines().skip_while(|l| *l != "jobs:");
    let lines = jobs.skip_while(|l| *l != key).skip(1).take_while(|l| l.trim().is_empty() || l.starts_with("   "));
    lines.map(str::trim).filter(|l| !l.starts_with('#')).collect()
}

/// Checks that ci.yml's `workflow` runs every group of `groups`. The `groups` job lists their
/// crates, one group on a line, and their names in the same order, from which it makes the matrix
/// of the `tests` job. A group with several shards has a job of its own with its shard count and
/// its commands, and the `gate` job waits for that job and for `tests`.
fn workflow(workflow: &str, groups: &[GateGroup]) -> Result<(), String> {
    const WHERE: &str = ".github/workflows/ci.yml does not match xtask/src/gate_groups.rs › GATE_GROUPS";
    let expected: Vec<String> = groups.iter().filter_map(|g| g.shards.first()).map(shards::members_line).collect();
    let found = shards::shard_members(workflow);
    if found != expected {
        return Err(format!("{WHERE}: shard-members\n  found:    {found:?}\n  expected: {expected:?}"));
    }
    let names: Vec<&str> = groups.iter().map(|g| g.name).collect();
    let archived: Vec<&GateGroup> = groups.iter().filter(|g| g.shards.len() > 1).collect();
    let jobs: Vec<&str> = archived.iter().map(|g| g.name).chain(["tests"]).collect();
    let mut wanted = vec![
        ("groups", format!("names=({})", names.join(" "))),
        ("tests", "cargo xtask ci group ${{ matrix.group }}".to_owned()),
        ("gate", format!("needs: [turn, groups, {}]", jobs.join(", "))),
    ];
    for group in archived {
        wanted.push((group.name, format!("test-shards: {}", group.shards.len())));
        wanted.extend(["archive", "shard", "doctests"].map(|c| (group.name, format!("cargo xtask ci {c} {}", group.name))));
    }
    // Each is the end of its line, so nothing after it goes unread.
    match wanted.iter().find(|(id, text)| !job(workflow, id).iter().any(|l| l.ends_with(text.as_str()))) {
        Some((id, text)) => Err(format!("{WHERE}: the `{id}` job has no `{text}`")),
        None => Ok(()),
    }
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
            assert!(e.contains(&format!("`{name}` is not a group")) && e.contains("interface, engine, engine-draw, engine-files, rest"), "{e}");
        }
    }

    #[test]
    fn every_workspace_member_is_tested_in_one_group() {
        let (_, members) = real();
        let groups = assign(GATE_GROUPS, &members).unwrap();
        let mut tested: Vec<String> = groups.iter().flat_map(|g| crates(g)).map(|m| m.name).collect();
        tested.sort_unstable();
        let mut all: Vec<String> = members.into_iter().map(|m| m.name).collect();
        all.sort_unstable();
        assert_eq!(tested, all);
        for (group, shards) in GATE_GROUPS.iter().zip(&groups) {
            assert_eq!(shards.len(), group.shards.len(), "{}", group.name);
            // A group's build takes every test target of its crates, and so does its `shard-members` line.
            assert!(shards.iter().flat_map(|s| &s.runs).all(|r| r.targets == Targets::All), "{}", group.name);
        }
    }

    #[test]
    fn a_new_crate_goes_to_the_rest_and_a_renamed_one_fails() {
        const NAMED: GateGroup = GateGroup { name: "named", shards: &[Group::Targets(&[(Targets::All, &["b"])])] };
        const REST: GateGroup = GateGroup { name: "rest", shards: &[Group::Rest] };
        let names = |groups: Vec<Vec<Shard>>| groups.iter().map(|g| shards::names(&crates(g))).collect::<Vec<_>>();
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
    fn the_group_with_archives_is_the_interface() {
        let archived: Vec<&str> = GATE_GROUPS.iter().filter(|g| g.shards.len() > 1).map(|g| g.name).collect();
        assert_eq!(archived, ["interface"], "the shared gate gives the archives of every call the same names");
        // `ci shard` prints the i18n report, and `ci group` does not.
        assert_eq!(shards::names(&crates(&assigned("interface").unwrap())), "vectorcraft-ui-egui");
    }

    #[test]
    fn ci_calls_every_group_and_waits_for_each() {
        // A checkout with core.autocrlf has CRLF line endings.
        let lf = CI.replace("\r\n", "\n");
        assert_eq!(workflow(&lf, GATE_GROUPS), Ok(()));
        assert_eq!(workflow(&lf.replace('\n', "\r\n"), GATE_GROUPS), Ok(()));
        // Each change below leaves a group untested, tested for another group's changes, or unread.
        for (from, to, why) in [
            ("vectorcraft-engine-tests-draw vectorcraft-engine-tests-paint", "vectorcraft-engine-tests-draw", "shard-members"),
            ("engine engine-draw engine-files rest)", "engine engine-files engine-draw rest)", "the `groups` job has no `names=(interface"),
            ("engine-files rest)", "engine-files)", "the `groups` job has no `names=(interface"),
            ("ci group ${{ matrix.group }}\n", "ci group engine\n", "the `tests` job has no `cargo xtask ci group"),
            ("      command: ${{ github", "      # command: ${{ github", "the `tests` job has no `cargo xtask ci group"),
            ("cargo xtask ci archive interface\n", "cargo xtask ci archive\n", "the `interface` job has no `cargo xtask ci archive interface`"),
            ("test-shards: 2\n", "test-shards: 3\n", "the `interface` job has no `test-shards: 2`"),
            ("groups, interface, tests]", "groups, interface]", "the `gate` job has no `needs:"),
        ] {
            let changed = lf.replace(from, to);
            assert_ne!(changed, lf, "{from}");
            let e = workflow(&changed, GATE_GROUPS).unwrap_err();
            assert!(e.contains(why), "{why}: {e}");
        }
    }
}
