//! The image files of a payload while its objects are written. The payload's own table takes files
//! but gives none back, and the files of a fallback that is dropped have to leave.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use craft_objects::model::Asset;

/// Files in the order they were added, each distinct one once, as
/// [`craft_objects::model::Assets::add`] keeps them.
#[derive(Default)]
pub(super) struct ImageFiles {
    /// Each file with its [`content_hash`].
    files: Vec<(u64, Asset)>,
    /// The places in `files` of the files with a hash, first to last.
    by_hash: HashMap<u64, Vec<usize>>,
}

impl ImageFiles {
    /// How many files there are.
    pub(super) fn len(&self) -> usize {
        self.files.len()
    }

    /// The place of the file with these bytes, stored when no equal one is, and whether it is new.
    pub(super) fn add(&mut self, mime: String, bytes: Vec<u8>) -> (usize, bool) {
        let hash = content_hash(&mime, &bytes);
        if let Some(at) = self.find(hash, &mime, &bytes) {
            return (at, false);
        }
        let at = self.files.len();
        self.files.push((hash, Asset { mime, bytes }));
        self.by_hash.entry(hash).or_default().push(at);
        (at, true)
    }

    /// Whether a file with these bytes is stored.
    pub(super) fn contains(&self, mime: &str, bytes: &[u8]) -> bool {
        self.find(content_hash(mime, bytes), mime, bytes).is_some()
    }

    fn find(&self, hash: u64, mime: &str, bytes: &[u8]) -> Option<usize> {
        let same = |at: &usize| self.files.get(*at).is_some_and(|(_, file)| file.mime == mime && file.bytes == bytes);
        self.by_hash.get(&hash)?.iter().copied().find(same)
    }

    /// Drop the files added since there were `len`.
    pub(super) fn truncate(&mut self, len: usize) {
        while self.files.len() > len
            && let Some((hash, _)) = self.files.pop()
        {
            // The last file is the last one with its hash.
            if let Some(places) = self.by_hash.get_mut(&hash) {
                places.pop();
                if places.is_empty() {
                    self.by_hash.remove(&hash);
                }
            }
        }
    }

    /// The files, in the order they were added.
    pub(super) fn into_files(self) -> impl Iterator<Item = Asset> {
        self.files.into_iter().map(|(_, file)| file)
    }
}

fn content_hash(mime: &str, bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    mime.hash(&mut hasher);
    bytes.hash(&mut hasher);
    hasher.finish()
}
