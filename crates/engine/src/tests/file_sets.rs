//! Exports that write several files and fail at a later one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use vectorcraft_testkit::TempDir;

use crate::cmd::fileio::{Left, WRITES_LEAVE};
use crate::*;

include!("support/file_sets.rs");

/// The error of the export `id`, whose second write fails and leaves `left`.
fn failed(s: &mut Session, id: &str, params: &Value, left: Left) -> String {
    WRITES_LEAVE.with(|w| w.borrow_mut().extend([None, Some(left)]));
    let result = s.execute(id, params);
    let unused = WRITES_LEAVE.with(|w| std::mem::take(&mut *w.borrow_mut()));
    assert!(unused.is_empty(), "{id}: {unused:?} were not made");
    result.unwrap_err().to_string()
}

/// The write that fails can leave its own file whole.
#[test]
fn an_export_that_fails_leaves_no_new_file_and_no_new_folder() {
    let dir = TempDir::new("file-sets-undone");
    let mut s = session(&dir);
    for (id, params) in exports(&dir) {
        for left in [Left::Unchanged, Left::Written] {
            let error = failed(&mut s, id, &params, left);
            assert!(error.ends_with(&format!("the write left {left:?}")), "{id}: {error}");
            let there = tree(&dir.join("out"));
            assert!(there.is_empty(), "{id}, {left:?}: {:?}", there.keys());
        }
    }
}

/// The file at which the export fails counts too when the write changed it.
#[test]
fn an_export_that_fails_names_the_files_it_replaced() {
    let dir = TempDir::new("file-sets-replaced");
    let mut s = session(&dir);
    for (id, params) in exports(&dir) {
        let files = exported(&mut s, id, &params, &dir);
        for (left, count) in [(Left::Unchanged, 1), (Left::Damaged, 2)] {
            for file in &files {
                std::fs::write(file, "before").unwrap();
            }
            let error = failed(&mut s, id, &params, left).replace('\\', "/");
            let named = error.split_once(". These files were already replaced: ").map(|(_, named)| named.split(", ").count());
            let replaced: Vec<_> = files.iter().filter(|file| std::fs::read(file).unwrap() != b"before").collect();
            assert_eq!((replaced.len(), named), (count, Some(count)), "{id}, {left:?}: {error}");
            for file in replaced {
                assert!(error.contains(&file.to_string_lossy().replace('\\', "/")), "{id}, {left:?}: {} in {error}", file.display());
            }
        }
        clear(&dir);
    }
}
