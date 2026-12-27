//! The `shared-test` rule: a test in a folder whose files two crates `include!`.
//!
//! `crates/engine/src/tests/support` and `crates/ui-egui/src/tests/support` hold the helpers that the
//! crate's own tests share with a crate that holds only tests of it (`crates/engine-tests-*`,
//! `crates/ui-egui-tests-*`). Both crates compile such a file, so a `#[test]` in it runs in each of
//! them.
//!
//! The rule reads the path of the file, and not which crates include it. It leaves out
//! `crates/engine/src/tests/support/shared`: the other crate with those files,
//! `crates/engine-test-support`, builds no tests.

use super::{File, Hit, Rule};

/// The folders whose files a crate shares with the crates that hold its tests.
const SHARED: &[&str] = &["crates/engine/src/tests/support/", "crates/ui-egui/src/tests/support/"];

/// The folder in one of them whose files only one crate runs the tests of.
const RUNS_ONCE: &str = "crates/engine/src/tests/support/shared/";

pub(super) fn hits(file: &File) -> Vec<Hit> {
    if !SHARED.iter().any(|folder| file.path.starts_with(folder)) || file.path.starts_with(RUNS_ONCE) {
        return vec![];
    }
    let hit = |t: &super::TestFn| {
        let mut hit = file.hit(t.fn_at, Rule::SharedTest, &t.name, "runs in each crate that includes this file".to_owned());
        (hit.first, hit.last) = (file.lines.of(t.attr), file.lines.of(t.close));
        hit
    };
    file.tests.iter().map(hit).collect()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, Hit, finish, lint_file, touches};

    fn hits(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "shared-test").collect()
    }

    const SHARED: &str = "crates/engine/src/tests/support/cmd/tests_eps.rs";
    const SRC: &str = "fn page() -> u8 {\n    1\n}\n\n#[test]\nfn t() {\n    assert_eq!(read(), page());\n}\n";

    #[test]
    fn a_test_in_a_shared_file_is_found_and_one_beside_it_passes() {
        for path in [SHARED, "crates/ui-egui/src/tests/support/dock/tests.rs"] {
            assert_eq!(hits(path, SRC).iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(6, "t")], "{path}");
        }
        for path in [
            "crates/engine/src/cmd/tests_eps.rs",
            "crates/engine/src/tests/support/shared/tests.rs",
            "crates/engine-tests-files/src/cmd/tests_eps.rs",
            "crates/x/src/tests/support/a.rs",
        ] {
            assert_eq!(hits(path, SRC), [], "{path}");
        }
        let helpers = SRC.replace("#[test]\n", "/// `#[test]` functions call it.\n");
        assert_eq!(hits(SHARED, &helpers), [], "helpers");
        let generated = format!("proptest! {{\n    {}}}\n", SRC.split_once("\n\n").unwrap().1.replace("t()", "t(n in 0..9)"));
        assert_eq!(hits(SHARED, &generated).len(), 1, "{generated}");
    }

    #[test]
    fn a_change_of_the_test_reports_it_and_a_reason_allows_it() {
        let found = hits(SHARED, SRC);
        assert!(touches(&found[0], Some(&[5].into())) && touches(&found[0], Some(&[7].into())), "the attribute and the body");
        assert!(!touches(&found[0], Some(&[2].into())), "a helper of the file");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("shared-test") && failed.contains("engine-tests-*"), "{failed}");
        let allowed = SRC.replace("#[test]", "// test-lint: allow shared-test the two builds differ\n#[test]");
        assert_eq!(hits(SHARED, &allowed), []);
    }
}
