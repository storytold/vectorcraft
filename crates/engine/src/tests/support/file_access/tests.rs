/// A fresh folder holding `in` (read root), `out` (write root) and `outside`.
fn folders(name: &str) -> (PathBuf, Arc<AutomationRoots>) {
    let base = std::env::temp_dir().join(format!("vc-file-access-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for d in ["in/sub", "out", "outside", "in2"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    std::fs::write(base.join("in/a.svg"), "<svg/>").unwrap();
    std::fs::write(base.join("outside/secret.svg"), "<svg/>").unwrap();
    let roots = AutomationRoots::new(&[&base.join("in")], &[&base.join("out")]).unwrap().unwrap();
    (base, roots)
}

fn s(p: PathBuf) -> String {
    p.to_string_lossy().into_owned()
}

/// Makes `file` writable again and removes `folder` when the test ends, a failed assertion
/// included: Windows does not delete a read-only file.
struct ReadOnlyFixture {
    file: PathBuf,
    folder: PathBuf,
}

impl Drop for ReadOnlyFixture {
    fn drop(&mut self) {
        if let Ok(meta) = std::fs::metadata(&self.file) {
            let mut perms = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(&self.file, perms);
        }
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}
