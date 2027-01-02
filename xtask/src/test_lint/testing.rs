//! Helpers for the tests of the lint.

use super::git;

/// A repository whose index has the files of `base` and whose work tree has only the files of `work`, and the
/// tree of `base`.
pub(super) fn changed_repo(base: &[(&str, &str)], work: &[(&str, &str)]) -> (tempfile::TempDir, String) {
    let repo = tempfile::Builder::new().prefix("test-lint-").tempdir().unwrap();
    let root = repo.path();
    let write = |files: &[(&str, &str)]| {
        for (path, text) in files {
            std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
            std::fs::write(root.join(path), text).unwrap();
        }
    };
    git(root, &["init", "--quiet"]).unwrap();
    write(base);
    git(root, &["add", "-A"]).unwrap();
    let tree = git(root, &["write-tree"]).unwrap();
    for (path, _) in base {
        std::fs::remove_file(root.join(path)).unwrap();
    }
    write(work);
    (repo, tree)
}
