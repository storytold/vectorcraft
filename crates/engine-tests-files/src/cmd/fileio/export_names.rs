#[cfg(unix)]
use vectorcraft_engine::cmd::fileio::export_destination_key;

#[cfg(unix)]
mod destination_tests {
    use super::export_destination_key;

    #[test]
    fn destination_keys_keep_non_utf8_targets_distinct() {
        use std::os::unix::ffi::OsStringExt;
        let dir = vectorcraft_testkit::TempDir::new("export-target-bytes");
        let key = |name: &str| export_destination_key(dir.join(name).to_str().unwrap());
        for (name, byte) in [("picture.png", 0xff), ("model.obj", 0xfe)] {
            let target = std::ffi::OsString::from_vec(vec![b'x', byte]);
            std::fs::write(dir.join(&target), b"original").unwrap();
            std::os::unix::fs::symlink(&target, dir.join(name)).unwrap();
        }
        assert_ne!(key("picture.png"), key("model.obj"));
        std::os::unix::fs::symlink("picture.png", dir.join("alias.png")).unwrap();
        assert_eq!(key("picture.png"), key("alias.png"));
        std::fs::remove_file(dir.join("picture.png")).unwrap();
        assert_eq!(key("picture.png"), key("alias.png"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn destinations_keep_case_sensitive_parent_identity() {
        let dir = vectorcraft_testkit::TempDir::new("export-parent-case");
        for parent in ["A", "a"] {
            std::fs::create_dir(dir.join(parent)).unwrap();
        }
        std::os::unix::fs::symlink("A/result", dir.join("picture.png")).unwrap();
        std::os::unix::fs::symlink("a/result", dir.join("model.obj")).unwrap();
        let key = |p: &str| export_destination_key(&dir.join(p).to_string_lossy());
        assert_ne!(key("picture.png"), key("model.obj"));
        assert_eq!(key("picture.png"), key("A/RESULT"));
        std::os::unix::fs::symlink("A", dir.join("alias")).unwrap();
        assert_eq!(key("alias/result"), key("A/result"));
        assert_ne!(key("missing/result"), key("A/result"));
    }

    #[test]
    fn destinations_resolve_aliases_above_missing_parents() {
        let dir = vectorcraft_testkit::TempDir::new("export-destination");
        std::os::unix::fs::symlink(".", dir.join("alias")).unwrap();
        let key = |name: &str| export_destination_key(&dir.join(name).to_string_lossy());
        assert_eq!(key("alias/new/nested/picture.png"), key("new/nested/picture.png"));
        assert_ne!(key("alias/new/other.png"), key("new/nested/picture.png"));
        std::os::unix::fs::symlink("missing", dir.join("dangling")).unwrap();
        assert_ne!(key("dangling/picture.png"), key("new/nested/picture.png"));
        std::os::unix::fs::symlink("picture.png", dir.join("linked.png")).unwrap();
        assert_eq!(key("linked.png"), key("picture.png"), "a file link is compared by the file its write creates");
    }
}
