//! A lock file that stays locked while it is held.

/// A lock file this process locked, unlocked when it is dropped. A child process that any thread
/// starts holds a copy of the file's handle until it runs its program, and the lock is only freed
/// by closing every copy or by unlocking.
pub struct LockedFile(pub std::fs::File);

impl LockedFile {
    /// `file`, which the caller has locked.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(file: std::fs::File) -> Self {
        LockedFile(file)
    }

    /// The locked file.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn file(&self) -> &std::fs::File {
        &self.0
    }
}

impl Drop for LockedFile {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}
