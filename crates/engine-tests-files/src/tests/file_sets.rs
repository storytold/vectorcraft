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

/// The folders under a folder. They take no new file until this is dropped, also when an assertion fails, so that the
/// test folder can be removed.
#[cfg(unix)]
struct Locked(Vec<PathBuf>);

#[cfg(unix)]
impl Locked {
    fn under(dir: &Path) -> Self {
        let folders = tree(dir).into_iter().filter_map(|(path, held)| held.is_none().then_some(path));
        let locked = Self(folders.chain([dir.to_path_buf()]).collect());
        locked.set_mode(0o555);
        locked
    }

    fn set_mode(&self, mode: u32) {
        use std::os::unix::fs::PermissionsExt as _;
        for folder in &self.0 {
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).unwrap();
        }
    }
}

#[cfg(unix)]
impl Drop for Locked {
    fn drop(&mut self) {
        self.set_mode(0o755);
    }
}

/// The drawings are there already and could be replaced, and their folder takes no new file. An image that they link
/// to has to be there too. Without images, or with them in place, the drawings are replaced.
#[cfg(unix)]
#[test]
fn a_locked_folder_keeps_its_drawings_when_an_image_of_theirs_is_missing() {
    let dir = TempDir::new("file-sets-images");
    let mut s = session(&dir);
    let out = dir.join("out");
    for (linked, there) in [(true, false), (true, true), (false, false)] {
        let state = format!("drawings with images: {linked}, in place: {there}");
        let drawing = |format: &str| json!({"format": format, "includeImages": linked});
        let params = json!({"folder": out, "subfolders": false, "formats": [{"format": "svg"}, drawing("dxf"), drawing("dwg")]});
        clear(&dir);
        let files = exported(&mut s, "document.exportForScreens", &params, &dir);
        let (images, others): (Vec<_>, Vec<_>) = files.into_iter().partition(|file| file.extension().is_some_and(|e| e == "png"));
        assert_eq!((images.is_empty(), others.len()), (!linked, 3), "{state}: {images:?}, {others:?}");
        for file in &others {
            std::fs::write(file, "before").unwrap();
        }
        if !there {
            images.iter().for_each(|image| std::fs::remove_file(image).unwrap());
        }
        // Names that the export may try the folder with, taken by a file and by a folder.
        std::fs::write(out.join("new-0.png"), "another file").unwrap();
        std::fs::create_dir(out.join("new-1.png")).unwrap();
        let _locked = Locked::under(&out);
        if std::fs::write(out.join("probe"), b"").is_ok() {
            return; // An account that may write anyway (root) can write every file.
        }
        if linked && !there {
            let error = refused(&mut s, "document.exportForScreens", &params, &dir, &state);
            assert!(error.contains("ermission denied"), "{state}: {error}");
        } else {
            run(&mut s, "document.exportForScreens", &params);
            for file in &others {
                assert_ne!(std::fs::read(file).unwrap(), b"before", "{state}: {}", file.display());
            }
        }
    }
}

/// One of the files is there already and could be replaced, and the folder takes no new file.
#[cfg(unix)]
#[test]
fn an_export_into_a_locked_folder_replaces_no_file() {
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
