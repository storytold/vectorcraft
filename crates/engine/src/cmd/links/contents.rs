//! What the link watch's worker found of the contents of a document's linked files. The desktop panels
//! show it, so that they read no file on the UI thread ([`Scanned`]).

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use vectorcraft_doc::{Document, NodeId};

use super::{Found, Group, LinkBase, Status, compare_contents, find_file, groups_by_file, is_unread};

/// The shortest time that the comparison of a file that the link watch does not hash itself counts while the
/// size and time of the file stay the same.
const KEPT: Duration = Duration::from_secs(30);

/// A comparison counts for this many times as long as it took. The link watch notices no other change while
/// it reads the file.
const KEPT_READS: u32 = 20;

/// What the link watch's worker found, for a reply that reads no file.
#[derive(Clone, Copy)]
pub(crate) struct Scanned<'a> {
    /// The images whose plate files changed.
    pub(crate) plates: &'a BTreeSet<NodeId>,
    /// How the files compared with their links. `None` reads the files now.
    pub(crate) contents: Option<&'a LinkContents>,
}

/// A linked file and what its contents are compared with.
#[derive(Debug, PartialEq, Eq, Hash)]
struct Compared {
    /// Where the file is.
    path: String,
    /// The hash the link keeps.
    hash: Option<String>,
    /// The content shown, for a link that keeps no hash.
    key: Option<String>,
}

impl Compared {
    fn of(g: &Group, path: &str) -> Self {
        let hash = g.link.hash.clone();
        let key = hash.is_none().then(|| g.key.clone());
        Self { path: path.to_owned(), hash, key }
    }
}

/// What the contents of a file told.
#[derive(Clone, Debug)]
struct Comparison {
    status: Status,
    size: u64,
    modified: Option<u64>,
    /// The hash that the link watch had of the file, when it had one.
    hashed: Option<String>,
    at: Instant,
    /// How long it took.
    took: Duration,
}

impl Comparison {
    /// Whether the file `f` has the size and time it had when it was compared.
    fn looks_like(&self, f: &Found) -> bool {
        (self.size, self.modified) == (f.size, f.modified)
    }

    /// Whether this still counts for the file `f` after `age`. A file that could not be read is read again, and so
    /// is one that the link watch has another hash of now, `hashed`.
    fn counts_for(&self, f: &Found, hashed: Option<&str>, age: Duration) -> bool {
        self.status != Status::Missing
            && self.looks_like(f)
            && hashed.is_none_or(|now| self.hashed.as_deref() == Some(now))
            && age < KEPT.max(self.took.saturating_mul(KEPT_READS))
    }
}

/// How the linked files of a document compared with their links, for the files whose size and time do
/// not tell that they are unchanged.
#[derive(Debug, Default)]
pub(crate) struct LinkContents(HashMap<Compared, Comparison>);

impl LinkContents {
    /// Compares the linked files of `doc` (a document looking from `base`). `hashed` gives the hash that
    /// the link watch took of the file at a path while it had the size and time given, and `before` is the
    /// last result.
    pub(crate) fn read(doc: &Document, base: LinkBase, hashed: impl Fn(&str, u64, Option<u64>) -> Option<String>, before: &Self) -> Self {
        let mut out: HashMap<Compared, Comparison> = HashMap::new();
        for g in groups_by_file(doc, None, base, |_| true).iter().filter(|g| g.drawn_ids().next().is_some()) {
            if is_unread(doc, &g.link, &g.key, g.document.is_some()) {
                continue;
            }
            let Some(f) = find_file(g, base) else { continue };
            let of = Compared::of(g, &f.path);
            if f.is_as_linked(&g.link) || out.contains_key(&of) {
                continue;
            }
            let (size, modified) = (f.size, f.modified);
            let now = hashed(&f.path, size, modified);
            let known = g.link.hash.as_ref().zip(now.as_ref()).map(|(kept, now)| if kept == now { Status::Ok } else { Status::Modified });
            let kept = before.0.get(&of).filter(|c| known.is_none() && c.counts_for(&f, now.as_deref(), c.at.elapsed())).cloned();
            let comparison = kept.unwrap_or_else(|| {
                let start = Instant::now();
                let status = known.unwrap_or_else(|| compare_now(g, f));
                Comparison { status, size, modified, hashed: now, at: Instant::now(), took: start.elapsed() }
            });
            out.insert(of, comparison);
        }
        Self(out)
    }

    /// What was found of the file `f` of group `g`, and whether the file still has the size and time it had
    /// then. `None` when it has not been compared yet.
    pub(super) fn status(&self, g: &Group, f: &Found) -> Option<(Status, bool)> {
        self.0.get(&Compared::of(g, &f.path)).map(|c| (c.status, c.looks_like(f)))
    }
}

/// Reads the file `f` found for group `g`. It is held in memory only where its hash can't be taken on disk.
fn compare_now(g: &Group, mut f: Found) -> Status {
    match f.has_contents_of(&g.link) {
        Some(true) => Status::Ok,
        Some(false) => Status::Modified,
        None => compare_contents(g, f, false).0,
    }
}

#[cfg(test)]
mod tests {
    use super::super::found_at;
    use super::*;

    /// A comparison counts for half a minute while the file looks the same, or longer when the file took long
    /// to read, unless the file was unreadable or the link watch has another hash of it.
    #[test]
    fn a_comparison_counts_while_its_file_looks_the_same() {
        let dir = crate::tests_links::Folder::new("link-comparison-age");
        let path = dir.file("photo.bin");
        std::fs::write(&path, b"first").unwrap();
        let mut f = found_at(path).unwrap();
        let (size, modified) = (f.size, f.modified);
        let of = |status| Comparison { status, size, modified, hashed: None, at: Instant::now(), took: Duration::ZERO };
        let (same, unreadable) = (of(Status::Modified), of(Status::Missing));
        let soon = Duration::from_secs(29);
        let counted = [same.counts_for(&f, None, soon), same.counts_for(&f, None, KEPT), unreadable.counts_for(&f, None, soon)];
        assert_eq!(counted, [true, false, false]);
        let slow = Comparison { took: Duration::from_secs(50), ..same.clone() };
        assert_eq!([999, 1000].map(|age| slow.counts_for(&f, None, Duration::from_secs(age))), [true, false], "read for 50 seconds");
        let hashed = Comparison { hashed: Some("first".into()), ..same.clone() };
        let with = [None, Some("first"), Some("other")];
        assert_eq!(with.map(|hash| same.counts_for(&f, hash, soon)), [true, false, false], "compared without a hash");
        assert_eq!(with.map(|hash| hashed.counts_for(&f, hash, soon)), [true, true, false], "compared with one");
        f.modified = f.modified.map(|time| time + 1);
        assert!(!same.counts_for(&f, None, soon), "another time");
        (f.size, f.modified) = (f.size + 1, same.modified);
        assert!(!same.counts_for(&f, None, soon), "another size");
    }

    /// A file that the link watch has no hash of is not read again while its last comparison counts.
    #[test]
    fn the_next_look_keeps_a_comparison_that_counts() {
        use crate::tests_links::{BLUE, Folder, RED, place, png, session, settle, write};
        let dir = Folder::new("link-comparison-kept");
        let path = dir.file("art.png");
        let (linked, mut other) = (png(40, 40, RED), png(40, 40, BLUE));
        other.resize(linked.len(), 0);
        write(&path, &linked);
        settle(&path);
        let mut s = session();
        place(&mut s, &path);
        // Every rewrite has the size of the link and the same time, which is not the one the link keeps.
        let rewrite = |bytes: &[u8]| {
            write(&path, bytes);
            let time = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_100);
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
        };
        let look = |hash: Option<&str>, before: &LinkContents| {
            let st = s.doc().unwrap();
            LinkContents::read(&st.doc, LinkBase::of(st), |_, _, _| hash.map(str::to_owned), before)
        };
        let statuses = |found: &LinkContents| found.0.values().map(|c| c.status).collect::<Vec<_>>();

        rewrite(&linked);
        let mut before = look(None, &LinkContents::default());
        assert_eq!(statuses(&before), [Status::Ok]);
        // As if the file took an hour to read, so that the comparison counts however long this test runs.
        before.0.values_mut().for_each(|c| c.took = Duration::from_secs(3600));

        rewrite(&other);
        assert_eq!(statuses(&look(None, &before)), [Status::Ok], "not read again");
        assert_eq!(statuses(&look(Some("img0000000000000001"), &before)), [Status::Modified], "a hash of the link watch");
        assert_eq!(statuses(&look(None, &LinkContents::default())), [Status::Modified], "read without a comparison before");
    }
}
