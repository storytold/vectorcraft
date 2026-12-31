//! The folder search: where it goes and where it doesn't, its limits, its threads.

use super::*;
use std::path::{Path, PathBuf};

include!("../../../../engine/src/tests/support/cmd/findfiles/tests.rs");

#[test]
fn a_tree_is_removed_when_its_test_ends() {
    let path = {
        let root = tree("removed", &["a/b/one.ttf", "c/"]);
        assert!(root.join("a/b/one.ttf").is_file() && root.join("c").is_dir());
        root.to_path_buf()
    };
    assert!(!path.exists(), "{} is left", path.display());
}

#[test]
fn a_tree_is_removed_when_its_test_panics() {
    let mut path = PathBuf::new();
    let r = vectorcraft_testkit::catch_quiet::<()>(|| {
        let root = tree("unwound", &["a/b/one.ttf"]);
        path = root.to_path_buf();
        panic!("a failed assertion");
    });
    assert_eq!(r.err().as_deref(), Some("a failed assertion"));
    assert!(!path.as_os_str().is_empty() && !path.exists(), "{} is left", path.display());
}

#[cfg(unix)]
#[test]
fn a_tree_is_private_to_this_user() {
    use std::os::unix::fs::PermissionsExt;
    let root = tree("private", &["a/one.ttf"]);
    let mode = std::fs::metadata(&*root).unwrap().permissions().mode();
    assert_eq!(mode & 0o077, 0, "{}: mode {mode:o}", root.display());
}

#[cfg(unix)]
#[test]
fn a_tree_with_a_locked_folder_is_removed_when_its_test_panics() {
    use std::os::unix::fs::PermissionsExt;
    let mut path = PathBuf::new();
    let r = vectorcraft_testkit::catch_quiet::<()>(|| {
        let root = tree("locked", &["a/locked/b/one.ttf"]);
        path = root.to_path_buf();
        std::fs::set_permissions(root.join("a/locked"), std::fs::Permissions::from_mode(0o000)).unwrap();
        panic!("a failed assertion");
    });
    assert_eq!(r.err().as_deref(), Some("a failed assertion"));
    assert!(!path.as_os_str().is_empty() && !path.exists(), "{} is left", path.display());
}

/// Windows compares paths without regard to letter case and allows both separators and removable prefixes.
#[test]
fn same_path_compares_names_as_the_system_does() {
    let same = |a: &str, b: &str| same_path(Path::new(a), Path::new(b));
    for (a, b) in [("/x/a.png", "/x/a.png"), ("/x//a.png", "/x/./a.png"), ("/x/a/", "/x/a")] {
        assert!(same(a, b), "{a} and {b}");
    }
    for (a, b) in [("/x/a.png", "/x/b.png"), ("/x/y/../a.png", "/x/a.png"), ("/x/a.png", "/a.png"), ("", "/")] {
        assert!(!same(a, b), "{a} and {b}");
    }
    for (a, b) in [(r"C:\x\a.png", "C:/x/a.png"), (r"C:\x\a.png", r"c:\X\A.PNG"), (r"\\?\C:\x\a.png", r"C:\x\a.png"), ("/x/É", "/x/é")] {
        assert_eq!(same(a, b), cfg!(windows), "{a} and {b}");
    }
}

#[test]
fn same_path_compares_single_character_uppercase_forms() {
    let same = |a: &str, b: &str| same_path(Path::new(a), Path::new(b));
    assert_eq!(same(r"C:\work\Σ.png", r"C:\work\ς.png"), cfg!(windows));
    for (a, b) in [(r"C:\work\ß.png", r"C:\work\SS.png"), (r"C:\work\ı.png", r"C:\work\I.png"), (r"C:\work\ſ.png", r"C:\work\S.png")] {
        assert!(!same(a, b), "{a} and {b}");
    }
}

#[test]
fn same_path_keeps_a_required_verbatim_prefix() {
    let verbatim = Path::new(r"\\?\C:\work\report.ai.");
    let unprefixed = Path::new(r"C:\work\report.ai.");
    assert!(!same_path(verbatim, unprefixed));
    assert!(!same_path(unprefixed, verbatim));
    assert_eq!(same_path(verbatim, Path::new(r"\\?\c:\WORK\REPORT.AI.")), cfg!(windows));
}

/// An ordinary file loses a removable verbatim prefix; a missing file is an error.
#[test]
fn real_path_has_no_verbatim_prefix() {
    let root = tree("real-path", &["sub/font.ttf"]);
    let real = real_path(root.join("sub").join("..").join("sub").join("font.ttf")).unwrap();
    assert_eq!(real, root.join("sub").join("font.ttf"));
    assert!(!real.to_string_lossy().starts_with(r"\\?\"), "{real:?}");
    assert_eq!(real_path(root.join("none")).unwrap_err().kind(), std::io::ErrorKind::NotFound);
}
