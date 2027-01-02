//! Test files that Cargo builds as a program of their own.
//!
//! Cargo makes a program of each `tests/<name>.rs` of a package and of each `tests/<name>/main.rs`, unless its
//! `Cargo.toml` has `autotests = false`, and of each `[[test]]` there. Every program links the package and all it
//! uses once more, and for the large crates that takes minutes of each build. A test file is therefore a module of
//! `tests/it/main.rs`, or for the engine and the interface a module of one of the crates that hold only their tests.
//!
//! [`check`] finds the programs of all packages and compares them with [`PROGRAMS`], which has a row for each one
//! with the reason that it stands alone. It fails for a program without a row, and for a row without a program.

use std::collections::BTreeSet;
use std::path::Path;

use super::{join_path, loaded};

/// What a problem asks for.
const ADVICE: &str = "make it a module of `tests/it/main.rs`, or for the engine and the interface of one of their test crates \
                      (crates/engine-tests-*, crates/ui-egui-tests-*). A test there that changes state of the whole process starts \
                      itself again with `in_own_process`";

/// The file with [`PROGRAMS`].
const LIST: &str = "xtask/src/test_lint/test_program.rs";

/// The program of a package that holds the modules.
const SHARED: &str = "tests/it/main.rs";

/// A file, and the state of the whole process that its tests change, count or need as it is at the start, or what
/// starts the program by its name or with its own features.
type Program<'a> = (&'a str, &'a str);

const ALLOCATOR: &str = "the allocator, which counts bytes";
const AFFINITY: &str = "the Affinity corpus workflow";
const FUZZING: &str = "a deeper search, which runs it alone";
const TEST262: &str = "`cargo xtask test262`";

/// The programs that stand today. Take a row off when its tests move.
const PROGRAMS: &[Program<'_>] = &[
    ("crates/engine/tests/affinity_artboards.rs", AFFINITY),
    ("crates/engine/tests/affinity_corpus.rs", AFFINITY),
    ("crates/engine/tests/affinity_text.rs", AFFINITY),
    ("crates/engine/tests/command_sweep.rs", "all that a command can change, since it runs every one"),
    ("crates/engine/tests/import_fuzz.rs", FUZZING),
    ("crates/engine/tests/plugin_fuzz.rs", FUZZING),
    ("crates/engine/tests/reader_growth/main.rs", ALLOCATOR),
    ("crates/engine/tests/script_corpus.rs", "`cargo xtask scripts --pass-rate`"),
    ("crates/engine/tests/text_import_fuzz.rs", FUZZING),
    ("crates/js/tests/json2.rs", TEST262),
    ("crates/js/tests/test262.rs", TEST262),
    ("crates/pdf/tests/editing_memory.rs", ALLOCATOR),
    ("crates/text/tests/without_bundled_fonts.rs", "`cargo xtask ci`, without the crate's default features"),
    ("crates/trace/tests/quality/main.rs", "the Image Trace report (docs/image-trace-quality.md)"),
];

/// Fails when a test file is a program and [`PROGRAMS`] does not have it, or has one that is gone. `files` are
/// the files of the repository. The list is about the repository that has it, so the check passes in one without
/// it, such as the repository of a test.
pub(super) fn check(root: &Path, files: &[String]) -> Result<(), String> {
    compare(files, &loaded::manifests(root, files)?)
}

/// [`check`] with the path and the text of each `Cargo.toml`.
fn compare(files: &[String], manifests: &[(String, String)]) -> Result<(), String> {
    if !files.iter().any(|path| path == LIST) {
        return Ok(());
    }
    let problems = problems(files, manifests, PROGRAMS);
    if problems.is_empty() { Ok(()) } else { Err(problems.join("\n")) }
}

fn problems(files: &[String], manifests: &[(String, String)], rows: &[Program<'_>]) -> Vec<String> {
    let mut programs: BTreeSet<String> = BTreeSet::new();
    for (path, manifest) in manifests {
        let package = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        let shared = join_path(package, SHARED);
        programs.extend(loaded::test_programs(package, manifest, files).into_iter().filter(|file| *file != shared));
    }
    let found: BTreeSet<&str> = programs.iter().map(String::as_str).collect();
    let listed: BTreeSet<&str> = rows.iter().map(|(path, _)| *path).collect();
    let new = found.difference(&listed).map(|path| {
        format!("{path}: a test program of its own, which links the crate once more: {ADVICE}. Or give its reason in `PROGRAMS` in {LIST}")
    });
    let gone = listed.difference(&found).map(|path| format!("{path}: no test program: take it off `PROGRAMS` in {LIST}"));
    new.chain(gone).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACKAGE: &str = "[package]\nname = \"x\"\n";

    /// The manifest `text` of the package in `crates/x`.
    fn manifest(text: &str) -> [(String, String); 1] {
        [("crates/x/Cargo.toml".to_owned(), text.to_owned())]
    }

    /// The paths that the problems for `files` name, where `crates/x` has the manifest `text` and the table `rows`.
    fn reported_with(text: &str, files: &[&str], rows: &[Program<'_>]) -> Vec<String> {
        let files: Vec<String> = files.iter().map(|path| (*path).to_owned()).collect();
        problems(&files, &manifest(text), rows).iter().map(|problem| problem.split(": ").next().unwrap().to_owned()).collect()
    }

    fn reported(files: &[&str], rows: &[Program<'_>]) -> Vec<String> {
        reported_with(PACKAGE, files, rows)
    }

    #[test]
    fn a_file_that_cargo_makes_a_program_of_is_found() {
        for path in ["crates/x/tests/fonts.rs", "crates/x/tests/growth/main.rs"] {
            assert_eq!(reported(&[path], &[]), [path]);
            assert_eq!(reported(&[path], &[(path, ALLOCATOR)]), [""; 0], "{path} has a row");
        }
    }

    #[test]
    fn modules_and_other_files_are_no_programs() {
        for path in [
            "crates/x/tests/it/main.rs",
            "crates/x/tests/it/fonts.rs",
            "crates/x/tests/common/mod.rs",
            "crates/x/tests/growth/cases.rs",
            "crates/x/tests/fixtures/page.svg",
            "crates/x/src/tests/fonts.rs",
            "crates/x/src/fonts/tests/main.rs",
            "crates/y/tests/fonts.rs",
        ] {
            assert_eq!(reported(&[path], &[]), [""; 0], "{path}");
        }
    }

    #[test]
    fn the_manifest_says_which_files_are_programs() {
        let files = ["crates/x/tests/it/main.rs", "crates/x/tests/helper.rs", "crates/x/checks/extra.rs"];
        let shared = format!("{PACKAGE}autotests = false\n\n[[test]]\nname = \"x_it\"\npath = \"tests/it/main.rs\"\n");
        assert_eq!(reported_with(&shared, &files, &[]), [""; 0], "the shared program loads the helper");
        let by_name = format!("{shared}\n[[test]]\nname = \"helper\"\n");
        assert_eq!(reported_with(&by_name, &files, &[]), ["crates/x/tests/helper.rs"]);
        let by_path = format!("{shared}\n[[test]]\nname = \"extra\"\npath = \"checks/extra.rs\"\n");
        assert_eq!(reported_with(&by_path, &files, &[]), ["crates/x/checks/extra.rs"]);
    }

    #[test]
    fn a_row_goes_with_its_program() {
        let row = ("crates/x/tests/fonts.rs", ALLOCATOR);
        let files = ["crates/x/tests/it/fonts.rs".to_owned()];
        assert_eq!(problems(&files, &manifest(PACKAGE), &[row]), [format!("{}: no test program: take it off `PROGRAMS` in {LIST}", row.0)]);
    }

    #[test]
    fn the_list_applies_only_to_the_repository_that_has_it() {
        let new = "crates/x/tests/fonts.rs".to_owned();
        assert_eq!(compare(std::slice::from_ref(&new), &manifest(PACKAGE)), Ok(()));
        let error = compare(&[new.clone(), LIST.to_owned()], &manifest(PACKAGE)).unwrap_err();
        assert!(error.contains(&format!("{new}: a test program of its own")) && error.contains(ADVICE), "{error}");
    }

    #[test]
    fn a_program_has_one_row() {
        let paths: BTreeSet<&str> = PROGRAMS.iter().map(|(path, _)| *path).collect();
        assert_eq!(paths.len(), PROGRAMS.len());
    }
}
