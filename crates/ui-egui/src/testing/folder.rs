//! A test's temporary folder, removed with everything in it when the test ends.

use std::path::PathBuf;

/// A test's folder, removed with everything in it when dropped, also when the test panics, as
/// the engine's find-files tests remove their trees. A removal that fails (a file still held open)
/// is ignored.
pub struct Folder(PathBuf);

impl Folder {
    /// A new empty folder `vectorcraft-<name>-<process id>-<n>` in the system temporary folder,
    /// `n` counting this process's folders so two tests running at once under one name don't
    /// remove each other's. One left there by an earlier process with the same id is removed first.
    pub fn new(name: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("vectorcraft-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    /// The folder at `dir`, made by the caller, removed when dropped.
    pub fn adopt(dir: PathBuf) -> Self {
        Self(dir)
    }

    /// `bytes` written to a file `name` in the folder → its path.
    pub fn file(&self, name: &str, bytes: &[u8]) -> String {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path.to_string_lossy().into_owned()
    }
}

impl std::ops::Deref for Folder {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Give the file at `path` an old modification time, which a link to it keeps. A link read within
/// 2 s of its file's time keeps none, so two documents that read a new file one after the other can
/// differ in it.
pub fn settle(path: impl AsRef<std::path::Path>) {
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(old).unwrap();
}

/// The modification time each link of `doc` keeps.
pub fn link_times(doc: &vectorcraft_doc::Document) -> Vec<Option<u64>> {
    let mut times = vec![];
    doc.clone().update_links(|link| times.push(link.modified));
    times
}
