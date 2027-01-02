//! The size limit that the linked files share which are read when a document opens or its art is placed.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Weak};

use vectorcraft_doc::source::need_memory;
use vectorcraft_doc::{Document, ImageBlob, MAX_RASTER_ALLOC};

use super::{Found, Group, LinkPlace, ProbeReads, ReadAs, Resolved, anchor_links, link_place, previewing, read_blob};

/// Bytes that the linked files of a document may take in memory together as it is read, a limit of
/// VectorCraft's own. A file past it is read only when the free memory is known and has room for it. The
/// size of a file on disk tells whether it has room, and what is kept of it counts once it is read: the last
/// file read can go past the limit by its preview, or by the plates of a DCS file.
const LINKED_BYTES: u64 = 2 * MAX_RASTER_ALLOC;

/// Most files that the warning names.
const MAX_NAMED: usize = 10;

/// The start of the warning of the files left unread, whose names follow it.
const LEFT_UNREAD: &str = "Some linked files were not read, because the linked files of a document share a size limit: ";

#[cfg(test)]
thread_local! {
    static TEST_LIMIT: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

fn limit() -> u64 {
    #[cfg(test)]
    if let Some(bytes) = TEST_LIMIT.get() {
        return bytes;
    }
    LINKED_BYTES
}

/// What `f` gives on this thread when the linked files share a limit of `bytes` and no memory is free past it.
#[cfg(test)]
pub(crate) fn with_limit<T>(bytes: u64, f: impl FnOnce() -> T) -> T {
    struct Outer(Option<u64>);
    impl Drop for Outer {
        fn drop(&mut self) {
            TEST_LIMIT.set(self.0);
        }
    }
    let _outer = Outer(TEST_LIMIT.replace(Some(bytes)));
    vectorcraft_doc::source::with_free(Some(0), None, f)
}

/// The linked files read for one document so far, and those left unread past the limit.
#[derive(Default)]
pub(super) struct ReadRoom {
    /// The bytes that the files read take in memory.
    held: u64,
    /// Source allocations counted so far. Weak references prevent pointer reuse without keeping bytes alive.
    sources: HashMap<usize, Weak<Vec<u8>>>,
    /// The images read. All links with the same [`ReadAs`] share what was read; a file whose links make its
    /// colors in two ways is read as two images.
    images: BTreeSet<ReadAs>,
    /// The paths of the files left unread.
    left: BTreeSet<String>,
    /// Where the file of each link left unread was found, for the links that name another path.
    found: BTreeMap<LinkPlace, String>,
}

impl ReadRoom {
    /// The room left for the links `groups` of `d`, whose importer can have read some of its linked images.
    pub(super) fn of(d: &Document, groups: &[Group]) -> Self {
        let mut seen = HashSet::new();
        let images = groups.iter().filter(|g| g.document.is_none() && seen.insert(g.key.as_str()));
        let mut room = Self::default();
        for blob in images.filter_map(|g| read_blob(d, &g.key, false)) {
            room.count_blob(blob);
        }
        room
    }

    /// Whether the file `f` of `g` is an image read already or can be read within the limit or the free memory.
    pub(super) fn admits(&self, g: &Group, f: &Found) -> bool {
        let read = g.document.is_none() && self.images.contains(&g.read_as(&f.path));
        if read || self.held.saturating_add(f.size) <= limit() {
            return true;
        }
        // The previous comparison may have kept a file that is not needed for this read.
        // Measure the free memory only after releasing that temporary buffer.
        let cached = ProbeReads::retain_for(f);
        let more = if f.bytes.is_some() || cached { 0 } else { f.size };
        need_memory(more).is_ok()
    }

    /// Counts `blob`, read for `g` from the file at `path`. Placed pages share the source allocation
    /// but each keeps its own preview.
    pub(super) fn count(&mut self, g: &Group, path: &str, blob: &ImageBlob) {
        if g.document.is_some() || self.images.insert(g.read_as(path)) {
            self.count_blob(blob);
        }
    }

    /// Count each source allocation once, and the preview of each counted blob separately.
    fn count_blob(&mut self, blob: &ImageBlob) {
        let address = Arc::as_ptr(&blob.bytes) as usize;
        let source = if self.sources.insert(address, Arc::downgrade(&blob.bytes)).is_none() { blob.bytes.len() as u64 } else { 0 };
        let preview = blob.proxy.as_ref().map_or(0, |proxy| proxy.len() as u64);
        self.held = self.held.saturating_add(source).saturating_add(preview);
    }

    /// Notes that the file `f` of `g` is left unread.
    pub(super) fn leave(&mut self, g: &Group, f: &Found) {
        self.left.insert(f.path.clone());
        let moved = g.links().filter(|link| link.path != f.path);
        self.found.extend(moved.map(|link| (link_place(&link), f.path.clone())));
    }

    /// Points the links left unread of `d` at the files found for them, so that they can be updated once
    /// their art is in another document, and warns of them in `out`.
    pub(super) fn finish(self, d: &mut Document, out: &mut Resolved) {
        if self.left.is_empty() {
            return;
        }
        anchor_links(d, &self.found);
        out.warn(vec![left_note(&self.left)]);
        out.left = self.left;
    }
}

/// Changes the warning in `warnings` of the files `left` unread to name only those that images of `d` still
/// show a preview of, after others took back what an earlier read of their files showed.
pub(crate) fn name_still_left(d: &Document, left: &BTreeSet<String>, warnings: &mut Vec<String>) {
    let mut still = BTreeSet::new();
    d.visit_images(|_, im| {
        let path = im.link.as_ref().map(|link| &link.path).filter(|_| previewing(d, &im.key));
        still.extend(path.filter(|path| left.contains(*path)).cloned());
    });
    if still == *left {
        return;
    }
    let note = left_note(left);
    if still.is_empty() {
        warnings.retain(|w| *w != note);
    } else if let Some(w) = warnings.iter_mut().find(|w| **w == note) {
        *w = left_note(&still);
    }
}

/// The warning of the files `left` unread, which names the first [`MAX_NAMED`] and counts the rest.
fn left_note(left: &BTreeSet<String>) -> String {
    let name = |path: &String| Path::new(path).file_name().map_or_else(|| path.clone(), |name| name.to_string_lossy().into_owned());
    let names = left.iter().take(MAX_NAMED).map(name).collect::<Vec<_>>().join(", ");
    let names = if left.len() > MAX_NAMED { format!("{names} and {} more", left.len() - MAX_NAMED) } else { names };
    format!("{LEFT_UNREAD}{names}. The document keeps what it shows of them until Update Link reads them.")
}

/// Whether `warning` names files left unread, those of a document placed in the one read included.
pub(crate) fn says_left_unread(warning: &str) -> bool {
    warning.starts_with(LEFT_UNREAD)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_warning_names_the_first_files_and_counts_the_rest() {
        let left = |n: usize| (0..n).map(|i| format!("/art/{i:02}.png")).collect::<BTreeSet<_>>();
        let (all, some) = (left_note(&left(MAX_NAMED)), left_note(&left(MAX_NAMED + 2)));
        assert!(all.contains(": 00.png, 01.png, ") && all.contains("09.png. ") && !all.contains("more"), "{all}");
        assert!(some.contains("09.png and 2 more. ") && !some.contains("10.png"), "{some}");
        assert_eq!([&*all, &*some, "art.png: another note"].map(says_left_unread), [true, true, false]);
    }
}
