//! Reads the files placed in the front document off the UI thread while Separations Preview is on,
//! so that the inks only they have get their plates as the files are read. The files stay in the
//! cache of read files, where the panel, the canvas and the commands look for them: a read holds no
//! list of its own, so one that ends after another document came to the front changes nothing in
//! that document.

use std::collections::{HashMap, HashSet, hash_map::Entry};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use vectorcraft_color::cms;
use vectorcraft_doc::Document;
use vectorcraft_doc::placed_document::{PlacedScan, reads_revision, unreadable_revision};
use vectorcraft_engine::cancel::{self, CancelToken};
use vectorcraft_engine::file_access::ScopeHandle;
use vectorcraft_render::proof;

use crate::VectorcraftApp;

#[cfg(test)]
mod tests;

/// The reads running and those asked for since Separations Preview was turned on.
#[derive(Default)]
pub(crate) struct PlateReads {
    /// At most one for each document. A canceled one stays until its job ends.
    running: Vec<Reading>,
    /// The files asked for in each open document.
    asked: HashMap<u64, HashMap<u64, Asked>>,
    /// The document last looked at, with its revision and [`files_revision`] then.
    seen: Option<(u64, u64, u64)>,
    /// The front document once its new read requests can be considered.
    front: Option<u64>,
    /// The spot plates shown in the last full pass while the preview was on.
    shown: Option<ShownPlates>,
    /// The last plate lookup.
    last_lookup: Option<PlateLookup>,
    /// Counts redraws for placed-file reads ([`crate::CacheKey::placed_inks`]).
    pub(crate) redraws: u64,
}

struct ShownPlates {
    document: u64,
    revision: u64,
    catalog: Rc<proof::PlacedPlates>,
    names: HashSet<String>,
    /// Whether files were being read for the document then.
    reading: bool,
}

struct PlateLookup {
    document: u64,
    revision: u64,
    catalog: Rc<proof::PlacedPlates>,
}

/// What is known of a file asked for.
#[derive(Default)]
struct Asked {
    /// Whether it has been seen as read in full.
    read: bool,
    /// The files, of it and those placed in it, that have been seen as read.
    found: HashSet<u64>,
    /// When its read left files out because of the limit on nested files: the revision of the document
    /// read, and how many nested files came before it there.
    cut: Option<(u64, usize)>,
}

struct Reading {
    document: u64,
    /// The revision of the document that it reads the files of.
    revision: u64,
    /// The files it reads.
    files: Vec<u64>,
    token: CancelToken,
    /// The number of each file looked in, how its scan ended, and whether the placed-file cache revision
    /// changed.
    brought: Receiver<(u64, PlacedScan, bool)>,
}

impl PlateReads {
    pub(super) fn clear_shown(&mut self) {
        self.shown = None;
        self.last_lookup = None;
    }

    /// Keeps the latest lookup and counts a redraw for newly available file data or changed spot plates
    /// when this poll has yet to count a redraw.
    fn count_newly_read(&mut self, document: u64, revision: u64, catalog: &Rc<proof::PlacedPlates>, counted: bool) -> bool {
        fn spots(catalog: &proof::PlacedPlates) -> impl Iterator<Item = (&str, [f32; 3])> {
            catalog.plates.iter().filter(|plate| plate.spot).map(|plate| (plate.name.as_str(), plate.rgb))
        }

        let redraw = if !counted
            && let Some(last) = &self.last_lookup
            && last.document == document
            && last.revision == revision
            && !Rc::ptr_eq(&last.catalog, catalog)
        {
            spots(&last.catalog).ne(spots(catalog))
                || (last.catalog.unread != catalog.unread && {
                    let unread: HashSet<_> = catalog.unread.iter().collect();
                    last.catalog.unread.iter().any(|file| !unread.contains(file))
                })
                // A file placed in another can be read while one beside it stays missing.
                || (last.catalog.read != catalog.read && {
                    let read: HashSet<_> = last.catalog.read.iter().collect();
                    catalog.read.iter().any(|file| !read.contains(file))
                })
                || last.catalog.read_state().1.into_iter().zip(catalog.read_state().1).any(|(before, after)| !before && after)
        } else {
            false
        };
        self.redraws += u64::from(redraw);
        self.last_lookup = Some(PlateLookup { document, revision, catalog: Rc::clone(catalog) });
        redraw
    }

    /// Records the list `catalog` of `doc` and returns its new spot names in the displayed order. After an
    /// edit there are none, unless files were being read, as a read can end in the frame that shows the
    /// edit: then the names that only placed files have count, whether the read or the edit added them.
    pub(super) fn added(&mut self, document: u64, revision: u64, doc: &Document, catalog: &Rc<proof::PlacedPlates>) -> Vec<String> {
        let reading = self.running.iter().any(|reading| reading.document == document);
        if let Some(shown) = self.shown.as_mut()
            && shown.document == document
            && shown.revision == revision
            && Rc::ptr_eq(&shown.catalog, catalog)
        {
            shown.reading = reading;
            return Vec::new();
        }
        let previous = self.shown.take().filter(|shown| shown.document == document);
        let spots = || catalog.plates.iter().filter(|plate| plate.spot).map(|plate| &plate.name);
        let added = match &previous {
            Some(shown) if shown.revision == revision => spots().filter(|name| !shown.names.contains(*name)).cloned().collect(),
            Some(shown) if shown.reading || reading => {
                let own: HashSet<&str> = proof::plate_names(doc).collect();
                spots().filter(|name| !shown.names.contains(*name) && !own.contains(name.as_str())).cloned().collect()
            }
            _ => Vec::new(),
        };
        let names = spots().cloned().collect();
        self.shown = Some(ShownPlates { document, revision, catalog: Rc::clone(catalog), names, reading });
        added
    }

    /// Whether files are being read for `document`.
    pub(crate) fn reads(&self, document: u64) -> bool {
        self.running.iter().any(|reading| reading.document == document && !reading.token.is_cancelled())
    }

    /// Records how the files were read, counts redraws, and removes readings that have ended.
    /// Returns whether it counted a redraw.
    fn collect(&mut self) -> bool {
        let before = self.running.len();
        let mut redraws = 0;
        self.running.retain(|reading| {
            let mut brought = false;
            let keep = loop {
                match reading.brought.try_recv() {
                    Ok((file, scan, changed)) => {
                        if let Some(asked) = self.asked.get_mut(&reading.document).and_then(|asked| asked.get_mut(&file)) {
                            asked.read |= scan.complete;
                            asked.found.extend(scan.found);
                            asked.cut = scan.limited.then_some((reading.revision, scan.after));
                        }
                        brought |= changed;
                    }
                    Err(TryRecvError::Empty) => break true,
                    Err(TryRecvError::Disconnected) => break false,
                }
            };
            redraws += u64::from(brought);
            keep
        });
        self.redraws += redraws;
        if self.running.len() < before {
            // A file that waited for the read to end can be asked for now.
            self.seen = None;
        }
        redraws != 0
    }

    /// Stops the reads of the documents that `keep` leaves out, and forgets what was asked for them.
    fn keep(&mut self, keep: impl Fn(u64) -> bool) {
        for reading in self.running.iter().filter(|reading| !keep(reading.document)) {
            reading.token.cancel();
        }
        self.asked.retain(|document, _| keep(*document));
        self.seen = self.seen.filter(|(document, ..)| keep(*document));
        self.front = self.front.filter(|document| keep(*document));
    }

    /// Forgets the unread files of `plates`, the list of `document`, that reading again can bring more of,
    /// so that [`Self::ask`] asks for them again: those that the limit on nested files cut short, once an
    /// edit leaves them more of it, and, when the document returns to the front, those of which a file had
    /// been read that is not known now.
    fn forget_readable(&mut self, document: u64, revision: u64, plates: &proof::PlacedPlates, shown_again: bool) {
        let Some(asked) = self.asked.get_mut(&document) else { return };
        for (file, scan) in plates.unread.iter().zip(&plates.unread_scans) {
            let Some(known) = asked.get_mut(file) else { continue };
            let freed = known.cut.is_some_and(|(read_at, after)| read_at != revision && scan.after < after);
            let found: HashSet<u64> = scan.found.iter().copied().collect();
            let lost = shown_again && !known.found.is_subset(&found);
            known.found.extend(found);
            if freed || lost {
                asked.remove(file);
            }
        }
    }

    /// When a document returns to the front, ask again for previously read files that are now unread.
    /// Cancel and forget a running read if none of its files is unread. Wait for it to end before asking for more files.
    fn ask(&mut self, document: u64, unread: &[u64], shown_again: bool) -> Vec<u64> {
        let asked = self.asked.entry(document).or_default();
        let unread_files: HashSet<_> = unread.iter().copied().collect();
        for (file, known) in asked.iter_mut() {
            known.read |= !unread_files.contains(file);
        }
        if let Some(reading) = self.running.iter().find(|reading| reading.document == document) {
            if !reading.files.iter().any(|file| unread_files.contains(file)) {
                reading.token.cancel();
                for file in &reading.files {
                    asked.remove(file);
                }
            }
            return Vec::new();
        }
        // Keep a return pending while a read is running so its evicted files can be retried when the read ends.
        self.front = Some(document);
        if shown_again {
            asked.retain(|_, known| !known.read);
        }
        unread
            .iter()
            .copied()
            .filter(|file| {
                let Entry::Vacant(entry) = asked.entry(*file) else { return false };
                entry.insert(Asked::default());
                true
            })
            .collect()
    }
}

/// Changes when a placed file is read or let go of, and when one cannot be read again: each count only
/// goes up.
fn files_revision() -> u64 {
    reads_revision().wrapping_add(unreadable_revision())
}

/// Reads the front document's placed files on a worker while Separations Preview is on and one of
/// them has not been read, and takes the reads that ended. Turning the preview off, or closing a
/// document, stops its read after the file being read.
pub(crate) fn poll(app: &mut VectorcraftApp) {
    let counted = app.plate_reads.collect();
    if proof::view().separations.is_none() {
        app.plate_reads.clear_shown();
        app.plate_reads.keep(|_| false);
        return;
    }
    let open: Vec<u64> = app.session.documents().iter().map(|st| st.uid).collect();
    app.plate_reads.keep(|document| open.contains(&document));
    if crate::canvas::edit_in_progress(app) {
        return;
    }
    let Some((document, revision, doc)) = app.session.active().map(|st| (st.uid, st.revision, st.doc.clone())) else { return };
    let state = Some((document, revision, files_revision()));
    if app.plate_reads.seen == state {
        return;
    }
    // The files of other documents that lose their inks here are asked for when those return to the front.
    doc.trim_placed_scans();
    let plates = super::panel_plates(app, &doc, revision, true);
    if app.plate_reads.count_newly_read(document, revision, &plates, counted)
        && let Some(ctx) = &app.ui_ctx
    {
        ctx.request_repaint();
    }
    app.plate_reads.seen = state;
    let shown_again = app.plate_reads.front != Some(document);
    if shown_again {
        // A switch away counts even when the new front document already has a read running.
        app.plate_reads.front = None;
    }
    app.plate_reads.forget_readable(document, revision, &plates, shown_again);
    let files = app.plate_reads.ask(document, &plates.unread, shown_again);
    if files.is_empty() {
        return;
    }
    let (tx, brought) = channel();
    let token = CancelToken::new();
    app.plate_reads.running.push(Reading { document, revision, files: files.clone(), token: token.clone(), brought });
    let scope = ScopeHandle::capture();
    let color = cms::active();
    let ctx = app.ui_ctx.clone();
    app.jobs().spawn(
        "vectorcraft-plate-inks",
        Box::new(move || {
            let _ = vectorcraft_engine::guard::catch_panic(|| {
                let mut previous = reads_revision();
                let mut each = |id, scan: PlacedScan| {
                    let revision = reads_revision();
                    let changed = revision != previous;
                    previous = revision;
                    let _ = tx.send((id, scan, changed));
                    if changed && let Some(ctx) = &ctx {
                        ctx.request_repaint();
                    }
                };
                scope.run(|| cancel::scope(&token, None, || cms::with_active(color, || proof::read_placed_files(&doc, &files, &mut each))))
            });
            drop(tx);
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        }),
    );
}
