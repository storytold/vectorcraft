//! Exports that write several files, where one of the files can't be written: the others stay as they were.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use vectorcraft_testkit::TempDir;

use crate::*;

include!("../../../engine/src/tests/support/file_sets.rs");

/// Runs the export `id`, which has to fail and to leave `dir/out` as it was. Gives its error.
#[track_caller]
fn refused(s: &mut Session, id: &str, params: &Value, dir: &Path, state: &str) -> String {
    let out = dir.join("out");
    let before = tree(&out);
    let result = s.execute(id, params);
    let after = tree(&out);
    assert!(after == before, "{id}, {state}: {:?} are {:?} after {result:?}", before.keys(), after.keys());
    result.expect_err(state).to_string()
}

/// A folder is where one of the files goes, and the other files are new.
#[test]
fn an_export_with_a_folder_in_the_place_of_a_file_writes_nothing() {
    let dir = TempDir::new("file-sets-folder");
    let mut s = session(&dir);
    for (id, params) in exports(&dir) {
        for file in exported(&mut s, id, &params, &dir) {
            clear(&dir);
            std::fs::create_dir_all(&file).unwrap();
            let error = refused(&mut s, id, &params, &dir, &format!("a folder at {}", file.display()));
            assert!(error.ends_with(": not a file"), "{id}: {error}");
        }
        clear(&dir);
    }
}

/// One of the files is there already and could be replaced, and the folder takes no new file.
#[cfg(unix)]
#[test]
fn an_export_into_a_locked_folder_replaces_no_file() {
    use std::os::unix::fs::PermissionsExt as _;

    /// The folders under a folder. They take no new file until this is dropped, also when an assertion fails, so
    /// that the test folder can be removed.
    struct Locked(Vec<PathBuf>);

    impl Locked {
        fn under(dir: &Path) -> Self {
            let folders = tree(dir).into_iter().filter_map(|(path, held)| held.is_none().then_some(path));
            let locked = Self(folders.chain([dir.to_path_buf()]).collect());
            locked.set_mode(0o555);
            locked
        }

        fn set_mode(&self, mode: u32) {
            for folder in &self.0 {
                std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).unwrap();
            }
        }
    }

    impl Drop for Locked {
        fn drop(&mut self) {
            self.set_mode(0o755);
        }
    }

    let dir = TempDir::new("file-sets-locked");
    let mut s = session(&dir);
    for (id, params) in exports(&dir) {
        let files = exported(&mut s, id, &params, &dir);
        for there in &files {
            clear(&dir);
            for file in &files {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            }
            std::fs::write(there, "before").unwrap();
            let _locked = Locked::under(&dir.join("out"));
            if std::fs::write(dir.join("out").join("probe"), b"").is_ok() {
                return; // An account that may write anyway (root) can write every file.
            }
            let error = refused(&mut s, id, &params, &dir, &format!("only {} is there", there.display()));
            assert!(error.contains("ermission denied"), "{id}: {error}");
        }
        clear(&dir);
    }
}
