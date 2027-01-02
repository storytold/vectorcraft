//! The saved font lists of test programs ([`TEST_FONT_LISTS_VAR`]).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::{TEST_FONT_LISTS_VAR, list_dir_in_tests};
use crate::FontDb;

/// The folder that the program sets comes first, and two test programs get two folders.
#[test]
fn each_test_program_has_a_list_folder_unless_it_sets_one() {
    // An absolute path on every system.
    let lists = std::env::temp_dir();
    let (app, one, two) = (lists.join("app"), lists.join("one-1a2b"), lists.join("two-1a2b.exe"));
    let dir = |set: Option<&PathBuf>, variable: Option<&OsStr>, program: Option<&str>| {
        let program = program.map(|name| Path::new("target").join("deps").join(name));
        list_dir_in_tests(set.cloned(), variable.map(OsStr::to_owned), program)
    };
    let lists = Some(lists.as_os_str());
    assert_eq!(dir(Some(&app), lists, Some("one-1a2b")), Some(app.clone()));
    assert_eq!(dir(Some(&app), None, Some("one-1a2b")), Some(app.clone()));
    assert_eq!(dir(None, lists, Some("one-1a2b")), Some(one));
    assert_eq!(dir(None, lists, Some("two-1a2b.exe")), Some(two));
    assert_eq!(dir(None, lists, None), None, "the program has no name");
    for variable in [None, Some(OsStr::new("")), Some(OsStr::new("font-lists"))] {
        assert_eq!(dir(None, variable, Some("one-1a2b")), None, "{variable:?}");
    }
}

/// A process of a test program saves the list of the process-wide database in the program's folder.
#[test]
fn a_test_program_saves_its_font_list_in_the_folder_of_the_variable() {
    const CHILD: &str = "VECTORCRAFT_TEST_SAVED_FONT_LIST";
    const TEST: &str = "fontdb::dirs::saved_list_tests::a_test_program_saves_its_font_list_in_the_folder_of_the_variable";
    if std::env::var_os(CHILD).is_some() {
        let _ = FontDb::global().families();
        return;
    }
    let lists = tempfile::tempdir().unwrap();
    let program = std::env::current_exe().unwrap();
    let run = std::process::Command::new(&program)
        .args(["--exact", TEST, "--nocapture"])
        .env(CHILD, "1")
        .env(TEST_FONT_LISTS_VAR, lists.path())
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success() && out.contains("1 passed"), "{out}\n{}", String::from_utf8_lossy(&run.stderr));
    let saved = lists.path().join(program.file_name().unwrap());
    assert!(std::fs::read_dir(&saved).is_ok_and(|mut files| files.next().is_some()), "no list in {}", saved.display());
}
