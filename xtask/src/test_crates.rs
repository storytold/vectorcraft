//! The features of the crates that hold only tests of another crate (`crates/engine-tests-*`,
//! `crates/ui-egui-tests-*`), part of `cargo xtask layers`.
//!
//! Cargo builds a package, and every crate above it, once more for each set of features. The tests of
//! the engine and those of its test crates are often run apart, so each package that both link has to
//! have the same features in both. The check compares what `cargo tree` resolves for each of them.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use serde_json::Value;

use crate::layers::HARNESS;
use crate::shards::{CI_TARGET, Member, members, select, tree, tree_packages};

/// What stands between the name of a crate and the area in the name of a crate with only tests of it,
/// such as `vectorcraft-engine-tests-draw`.
const INFIX: &str = "-tests-";

/// The targets whose builds are compared. Some packages are built for one of them only, and another
/// dependency can give a package its features on Linux and not on macOS.
const TARGETS: &[&str] = &[CI_TARGET, "aarch64-apple-darwin"];

/// The packages that build with other features for a test crate than for the tests of the crate it
/// tests, in the workspace that `meta` (`cargo metadata --no-deps`) describes.
pub fn check(meta: &Value) -> Result<Vec<String>, String> {
    let members = members(meta)?;
    let mut out = Vec::new();
    for target in TARGETS {
        let mut trees: BTreeMap<&str, String> = BTreeMap::new();
        for (tested, krate) in pairs(&members) {
            for m in [tested, krate] {
                if let Entry::Vacant(place) = trees.entry(m.name.as_str()) {
                    let target = vec!["--target".to_owned(), (*target).to_owned()];
                    place.insert(tree(&[select(std::slice::from_ref(m)), target].concat(), "no-build,no-proc-macro")?);
                }
            }
            let (tested, krate) = (tested.name.as_str(), krate.name.as_str());
            let lines = differences((tested, trees[tested].as_str()), (krate, trees[krate].as_str()));
            out.extend(lines.into_iter().map(|line| format!("{line} (for {target})")));
        }
    }
    Ok(out)
}

/// Each test crate of `members` after the crate it tests.
fn pairs(members: &[Member]) -> Vec<(&Member, &Member)> {
    members
        .iter()
        .filter_map(|krate| {
            let (tested, _) = krate.name.split_once(INFIX)?;
            Some((members.iter().find(|m| m.name == tested)?, krate))
        })
        .collect()
}

/// One line for each package that is in the trees of both crates (each a name and its [`tree`]) with
/// other features. The feature of [`HARNESS`] is left out: a test crate turns it on, and the
/// interface's own tests have what it adds without it.
fn differences((tested, tested_tree): (&str, &str), (krate, krate_tree): (&str, &str)) -> Vec<String> {
    let kept = |(package, features): (&str, String)| {
        let name = package.split(" (").next().unwrap_or(package).to_owned();
        let harness = |f: &str| f == HARNESS.1 && name.split(' ').next() == Some(HARNESS.0);
        let features = features.split(',').filter(|f| !harness(f)).collect::<Vec<_>>().join(",");
        (package.to_owned(), (name, features))
    };
    let own: BTreeMap<_, _> = tree_packages(tested_tree).map(kept).collect();
    let found: BTreeMap<_, _> = tree_packages(krate_tree).map(kept).collect();
    found
        .into_iter()
        .filter_map(|(package, (name, features))| {
            let (_, expected) = own.get(&package).filter(|(_, expected)| *expected != features)?;
            Some(format!(
                "{krate}: {name} builds again, with the features [{features}] and not the [{expected}] it has in the tests of {tested}; \
                 make the dev-dependencies of the two crates turn on the same ones"
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TESTED: &str = "\
vectorcraft-engine v0.1.0 (/w/crates/engine)|default,heif
vectorcraft-import v0.1.0 (/w/crates/import)|heif,test-access
craft-cdr v0.1.0 (https://github.com/x/y?rev=1#1)|synth
toml v1.1.8|parse,std
proptest v1.0.0|std
";

    fn found(krate_tree: &str) -> Vec<String> {
        differences(("vectorcraft-engine", TESTED), ("vectorcraft-engine-tests-draw", krate_tree))
    }

    #[test]
    fn a_package_that_only_one_of_the_crates_gives_a_feature_is_reported() {
        let line = |package: &str, has: &str, expected: &str| {
            format!(
                "vectorcraft-engine-tests-draw: {package} builds again, with the features [{has}] and not the [{expected}] it has in the tests of \
                 vectorcraft-engine; make the dev-dependencies of the two crates turn on the same ones"
            )
        };
        let other = "\
vectorcraft-import v0.1.0 (/w/crates/import)|heif
craft-cdr v0.1.0 (https://github.com/x/y?rev=1#1)|synth,trace
toml v1.1.8|parse,std
";
        assert_eq!(
            found(other),
            [line("craft-cdr v0.1.0", "synth,trace", "synth"), line("vectorcraft-import v0.1.0", "heif", "heif,test-access")],
            "a feature too many and one too few"
        );
        assert_eq!(found("toml v1.1.8|\n"), [line("toml v1.1.8", "", "parse,std")], "a package from the registry");
    }

    #[test]
    fn the_same_features_and_packages_of_one_crate_pass() {
        let same = "\
vectorcraft-engine-tests-draw v0.1.0 (/w/crates/engine-tests-draw)|
vectorcraft-engine v0.1.0 (/w/crates/engine)|heif,default
vectorcraft-engine v0.1.0 (/w/crates/engine)|heif,default (*)
vectorcraft-import v0.1.0 (/w/crates/import)|test-access,heif
toml v0.9.0|
tempfile v3.0.0|default
";
        assert_eq!(found(same), [""; 0]);
    }

    #[test]
    fn only_the_harness_of_the_interface_can_differ() {
        let ui = |features: &str| format!("vectorcraft-ui-egui v0.1.0 (/w/crates/ui-egui)|{features}\n");
        let found = |own: &str, other: &str| differences(("vectorcraft-ui-egui", own), ("vectorcraft-ui-egui-tests-panels", other)).len();
        assert_eq!(found(&ui("default"), &ui("default,testing")), 0);
        assert_eq!(found(&ui("default"), &ui("default,extra,testing")), 1);
        let tools = |features: &str| format!("vectorcraft-tools v0.1.0 (/w/crates/tools)|{features}\n");
        assert_eq!(found(&tools(""), &tools("testing")), 1, "a feature of that name of another crate");
    }

    #[test]
    fn a_test_crate_is_paired_with_the_crate_it_is_named_after() {
        let members = ["vectorcraft-engine", "vectorcraft-engine-test-support", "vectorcraft-engine-tests-draw", "vectorcraft-x-tests-y"]
            .map(|name| Member { name: name.into(), id: name.into(), version: "0.1.0".into(), doctests: true });
        let names: Vec<_> = pairs(&members).into_iter().map(|(tested, krate)| (tested.name.as_str(), krate.name.as_str())).collect();
        assert_eq!(names, [("vectorcraft-engine", "vectorcraft-engine-tests-draw")]);
    }
}
