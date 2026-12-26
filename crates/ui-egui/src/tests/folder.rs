//! A test's temporary folder, removed with everything in it when the test ends.

pub(crate) use crate::testing::folder::*;

use std::path::PathBuf;

#[test]
fn a_folder_is_removed_when_its_test_ends() {
    let folder = Folder::new("ui-folder-ends");
    let path = folder.to_path_buf();
    std::fs::create_dir_all(path.join("nested")).unwrap();
    folder.file("nested/a.txt", b"a");
    assert!(path.join("nested").join("a.txt").is_file());
    drop(folder);
    assert!(!path.exists(), "{} is left", path.display());
}

#[test]
fn a_folder_is_removed_when_its_test_panics() {
    let path = std::sync::Mutex::new(PathBuf::new());
    let r = vectorcraft_testkit::catch_quiet::<()>(|| {
        let folder = Folder::new("ui-folder-panics");
        folder.file("a.txt", b"a");
        *path.lock().unwrap() = folder.to_path_buf();
        panic!("the test fails");
    });
    assert_eq!(r.err().as_deref(), Some("the test fails"));
    let path = path.into_inner().unwrap();
    assert!(path.is_absolute() && !path.exists(), "{} is left", path.display());
}

#[test]
fn two_folders_under_one_name_are_apart() {
    let a = Folder::new("ui-folder-twice");
    let b = Folder::new("ui-folder-twice");
    a.file("a.txt", b"a");
    drop(b);
    assert!(a.join("a.txt").is_file(), "dropping one folder removed the other");
}

#[test]
fn an_adopted_test_kit_folder_is_removed_when_its_test_ends() {
    let folder = Folder::adopt(vectorcraft_testkit::temp_dir("ui-folder-adopted"));
    let path = folder.to_path_buf();
    folder.file("a.txt", b"a");
    drop(folder);
    assert!(!path.exists(), "{} is left", path.display());
}
