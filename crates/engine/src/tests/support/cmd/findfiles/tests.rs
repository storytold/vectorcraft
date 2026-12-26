/// A test's folder tree, removed with everything in it when dropped, also when the test panics,
/// and also when the test locked a folder in it. A removal that fails (a walker still holding a
/// file open) is ignored.
struct Tree(PathBuf);

impl std::ops::Deref for Tree {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        if std::fs::remove_dir_all(&self.0).is_err() {
            unlock(&self.0);
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

/// Gives the owner read, write and search permission on `folder` and on every folder in it, so
/// that a tree holding a folder a test locked can be removed. Links are not followed.
#[cfg(unix)]
fn unlock(folder: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::symlink_metadata(folder) else { return };
    if !meta.is_dir() {
        return;
    }
    let mode = meta.permissions().mode() & 0o7777;
    if mode & 0o700 != 0o700 {
        let _ = std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode | 0o700));
    }
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            unlock(&entry.path());
        }
    }
}

/// Folders on other systems are removed as they are.
#[cfg(not(unix))]
fn unlock(_: &Path) {}

/// A fresh folder (canonical, as a search reports it) holding `paths`: files, and folders where
/// they end in `/`. The folder is removed when the returned [`Tree`] is dropped.
fn tree(tag: &str, paths: &[&str]) -> Tree {
    let mut root = Tree(vectorcraft_testkit::temp_dir(&format!("findfiles-{tag}")));
    // Empties what a tree whose removal failed left, keeping the folder as `temp_dir` made it
    // (owner-only on Unix).
    for entry in std::fs::read_dir(&root.0).unwrap().flatten() {
        let path = entry.path();
        let _ = if entry.file_type().is_ok_and(|t| t.is_dir()) { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
    }
    for p in paths {
        let path = root.join(p);
        if p.ends_with('/') {
            std::fs::create_dir_all(&path).unwrap();
        } else {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"font").unwrap();
        }
    }
    root.0 = plain(std::fs::canonicalize(&root.0).unwrap());
    root
}
