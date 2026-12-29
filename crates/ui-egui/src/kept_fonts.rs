//! Web: the font files of Type › Add Font Files…, kept in the browser between visits.
//!
//! The web app gives the store ([`crate::Services::kept_fonts`], the browser's IndexedDB). [`pump`]
//! asks it for its list after the first frame and then reads and registers one font a frame, so the
//! start does not wait for them. [`add_picked`] registers picked files for this session first and
//! writes them to the store after that: a write that fails leaves the font in use, and the status
//! line says that it was not kept. After each change the list is read again, which also shows what
//! another tab changed.
//!
//! Fonts the page adds with `vectorcraft.addFont` are not kept ([`crate::session_fonts::add`]).

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::rc::Rc;

use serde_json::{Value, json};

use crate::VectorcraftApp;
use crate::session_fonts::{self, Refusal};

/// A font file the browser keeps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptFont {
    /// The SHA-256 of the bytes in hexadecimal: the key of the record, so a file is kept once.
    pub digest: String,
    /// The name of the file as it was picked.
    pub name: String,
    /// The number of bytes.
    pub size: usize,
}

impl KeptFont {
    /// Whether the name has a supported font extension and the size is within the file limit.
    pub fn has_valid_description(&self) -> bool {
        session_fonts::check_file(&self.name, self.size).is_ok()
    }

    /// Whether `bytes` are the whole file this record was written with.
    pub fn is_sound(&self, bytes: &[u8]) -> bool {
        self.size == bytes.len() && self.has_valid_description() && session_fonts::digest(bytes) == self.digest
    }
}

/// Takes the answer of a [`KeptFontStore`] request, or a message for the user.
pub type Answer<T> = Box<dyn FnOnce(Result<T, String>)>;

/// Keeps font files between visits. A request returns at once and calls its [`Answer`] later, or
/// before it returns; the store asks the app for a frame after an answer.
pub trait KeptFontStore {
    /// Every kept font, in the order they were first kept. Of two versions of a face, type that names
    /// no version takes the one registered first, so the next visit registers them in this order.
    /// Records that are incomplete are removed and not listed.
    fn list(&self, done: Answer<Vec<KeptFont>>);
    /// The bytes of `font`, or `None` when it is no longer kept (another tab can remove it).
    /// For a damaged record, return `Some` with bytes that [`KeptFont::is_sound`] rejects, such as
    /// an empty vector. Return `Err` when the browser cannot read the record, which stays in the store.
    fn read(&self, font: &KeptFont, done: Answer<Option<Vec<u8>>>);
    /// Keep `bytes` as `font`, all of it or nothing. An existing record keeps its place in the order
    /// and keeps its name if the name is valid with the new size.
    fn write(&self, font: &KeptFont, bytes: &[u8], done: Answer<()>);
    /// Remove the font with this digest. One that is not kept is no error.
    fn remove(&self, digest: &str, done: Answer<()>);
    /// Remove every font, also those another tab kept since the last list.
    fn clear(&self, done: Answer<()>);
    /// Remove the record of `font` if what it holds now is not sound ([`KeptFont::is_sound`]):
    /// another tab can have kept the file again since it was read.
    fn discard_damaged(&self, font: &KeptFont, done: Answer<()>);
}

/// What the store answered, waiting for [`pump`].
enum Event {
    /// The list asked for as number `asked`; `load` for the one at the start.
    Listed {
        asked: u64,
        load: bool,
        result: Result<Vec<KeptFont>, String>,
    },
    Read(KeptFont, Result<Option<Vec<u8>>, String>),
    /// A file of the batch with this id was written, or could not be.
    Wrote(u64, String, Result<(), String>),
    Removed(Result<(), String>),
    Discarded,
}

/// The files of one pick that are being written.
struct Batch {
    id: u64,
    /// The status message and its revision when the fonts were added.
    text: String,
    status_sets: u64,
    /// The writes without an answer yet.
    left: usize,
    kept: usize,
    /// The files that were not kept: name and reason.
    failed: Vec<(String, String)>,
}

/// The kept fonts as the app knows them.
#[derive(Default)]
pub(crate) struct KeptFonts {
    /// The list at the start was asked for.
    started: bool,
    /// The number of the latest list request; only its answer replaces `fonts`.
    asked: u64,
    /// The latest list, by name; `None` until the store answers.
    pub(crate) fonts: Option<Result<Vec<KeptFont>, String>>,
    events: Rc<RefCell<VecDeque<Event>>>,
    /// The fonts of the start still to read.
    unread: VecDeque<KeptFont>,
    /// The kept fonts that could not be used in this session: name and reason.
    unused: Vec<(String, String)>,
    batches: Vec<Batch>,
    next_batch: u64,
}

impl KeptFonts {
    /// An [`Answer`] that files `event` of its result.
    fn answer<T: 'static>(&self, event: impl FnOnce(Result<T, String>) -> Event + 'static) -> Answer<T> {
        let events = Rc::clone(&self.events);
        Box::new(move |result| events.borrow_mut().push_back(event(result)))
    }
}

/// Asks the store for its list; `load` registers the fonts on it too.
fn ask_list(app: &mut VectorcraftApp, load: bool) {
    let Some(store) = app.services.kept_fonts.clone() else { return };
    app.kept_fonts.asked += 1;
    let asked = app.kept_fonts.asked;
    store.list(app.kept_fonts.answer(move |result| Event::Listed { asked, load, result }));
}

/// Reads the list again, for the Added Fonts dialog.
pub(crate) fn refresh(app: &mut VectorcraftApp) {
    ask_list(app, false);
}

/// Once per frame: asks for the kept fonts the first time, and acts on what the store answered.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    if !app.kept_fonts.started {
        app.kept_fonts.started = true;
        ask_list(app, true);
    }
    // The answers to what these ask for wait for the next frame, so a frame registers one font.
    let events = std::mem::take(&mut *app.kept_fonts.events.borrow_mut());
    for event in events {
        settle(app, ctx, event);
    }
    if !app.kept_fonts.events.borrow().is_empty() {
        ctx.request_repaint();
    }
}

fn settle(app: &mut VectorcraftApp, ctx: &egui::Context, event: Event) {
    match event {
        Event::Listed { asked, load, result } => {
            if load && let Ok(fonts) = &result {
                app.kept_fonts.unread = fonts.iter().cloned().collect();
                read_next(app);
            }
            if let Err(e) = &result {
                log::warn!("kept fonts: {e}");
            }
            if asked == app.kept_fonts.asked {
                app.kept_fonts.fonts = Some(result.map(|mut fonts| {
                    fonts.sort_by_cached_key(|font| font.name.to_lowercase());
                    fonts
                }));
                ctx.request_repaint();
            }
        }
        Event::Read(font, result) => {
            register(app, ctx, &font, result);
            read_next(app);
        }
        Event::Wrote(batch, name, result) => wrote(app, batch, name, result),
        Event::Removed(result) => {
            let line = match result {
                Ok(()) => tl_later!("Fonts removed from this browser.").into(),
                Err(e) => crate::i18n::fmt(tl_later!("The fonts were not removed from this browser: {e}"), &[("e", &e)]),
            };
            app.status(line);
            refresh(app);
        }
        Event::Discarded => refresh(app),
    }
}

/// Reads the next font of the start, or tells which ones could not be used after the last.
fn read_next(app: &mut VectorcraftApp) {
    let Some(store) = app.services.kept_fonts.clone() else { return };
    while let Some(font) = app.kept_fonts.unread.pop_front() {
        if session_fonts::is_added(&font.digest) {
            continue;
        }
        if let Err(e) = session_fonts::check(&font.name, font.size) {
            if !font.has_valid_description() {
                store.discard_damaged(&font, app.kept_fonts.answer(discarded));
            } else {
                app.kept_fonts.unused.push((font.name, e));
            }
            continue;
        }
        let done = app.kept_fonts.answer({
            let font = font.clone();
            move |result| Event::Read(font, result)
        });
        store.read(&font, done);
        return;
    }
    let unused = std::mem::take(&mut app.kept_fonts.unused);
    if let Some((name, e)) = unused.first() {
        let count = unused.len().to_string();
        app.status(crate::i18n::fmt(tl_later!("Kept fonts not loaded: {count}. {name}: {e}"), &[("count", &count), ("name", name), ("e", e)]));
    }
}

/// Logs why a damaged record could not be removed; it is skipped again at the next start.
fn discarded(result: Result<(), String>) -> Event {
    if let Err(e) = result {
        log::warn!("kept fonts: a damaged record stays: {e}");
    }
    Event::Discarded
}

/// Registers a font the store read, and removes its record when that is damaged.
fn register(app: &mut VectorcraftApp, ctx: &egui::Context, font: &KeptFont, result: Result<Option<Vec<u8>>, String>) {
    let bytes = match result {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return,
        Err(e) => {
            app.kept_fonts.unused.push((font.name.clone(), e));
            return;
        }
    };
    if !font.is_sound(&bytes) {
        log::warn!("kept fonts: {} is damaged", font.name);
        if let Some(store) = app.services.kept_fonts.clone() {
            store.discard_damaged(font, app.kept_fonts.answer(discarded));
        }
        return;
    }
    match session_fonts::add_file(&font.name, bytes, &font.digest) {
        // The next frame lays the open documents out in it (`VectorcraftApp::follow_fonts`).
        Ok(_) => ctx.request_repaint(),
        // The page or the user added its faces already.
        Err(Refusal::Repeated | Refusal::NoNewFaces) => {}
        Err(Refusal::Other(e)) => app.kept_fonts.unused.push((font.name.clone(), e)),
    }
}

/// Registers the files picked in Type › Add Font Files… and keeps them, says in the status line how
/// many faces were added, and returns `{added, skipped}`.
pub(crate) fn add_picked(app: &mut VectorcraftApp, files: Vec<(String, Vec<u8>)>) -> Value {
    let store = app.services.kept_fonts.clone();
    let id = app.kept_fonts.next_batch;
    app.kept_fonts.next_batch += 1;
    let (mut added, mut left) = (0, 0);
    let mut skipped = Vec::new();
    let mut written = HashSet::new();
    for (name, bytes) in files {
        let font = KeptFont { digest: session_fonts::digest(&bytes), size: bytes.len(), name };
        // The catalog takes the bytes, and only a font it took is kept.
        let copy = store.is_some().then(|| bytes.clone());
        match session_fonts::add_file(&font.name, bytes, &font.digest) {
            Ok(count) => added += count,
            // In use since earlier in this visit. Whether it is still kept is the store's to say: it
            // can have been removed, also in another tab, added by the page, or not written the
            // last time.
            Err(Refusal::Repeated) if store.is_some() => {}
            Err(refusal) => {
                skipped.push((font.name, refusal.message()));
                continue;
            }
        }
        // The same file picked twice at once, under two names, is one record: written and counted once.
        if let (Some(store), Some(bytes)) = (&store, copy)
            && written.insert(font.digest.clone())
        {
            left += 1;
            let name = font.name.clone();
            store.write(&font, &bytes, app.kept_fonts.answer(move |result| Event::Wrote(id, name, result)));
        }
    }
    let text = added_status(added, &skipped, store.is_some());
    app.status(text.clone());
    // The next frame lays the open documents out in the new fonts.
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
    if left > 0 {
        app.kept_fonts.batches.push(Batch { id, text, status_sets: app.ui.status_sets, left, kept: 0, failed: Vec::new() });
    }
    let skipped: Vec<_> = skipped.into_iter().map(|(name, reason)| format!("{name}: {reason}")).collect();
    json!({"added": added, "skipped": skipped})
}

/// The status line after a pick: `added` faces, and the files that were `skipped` with why.
/// Without a store the fonts are for this session.
fn added_status(added: usize, skipped: &[(String, String)], store: bool) -> String {
    let n = added as u64;
    let Some((name, reason)) = skipped.first() else {
        return if store {
            crate::i18n::msg_n(n, "{n} font face added", "{n} font faces added", &[])
        } else {
            crate::i18n::msg_n(n, "{n} font face added for this session", "{n} font faces added for this session", &[])
        };
    };
    let count = skipped.len().to_string();
    let args = [("count", count.as_str()), ("name", name), ("e", reason)];
    if store {
        crate::i18n::msg_n(
            n,
            "{n} font face added. Files skipped: {count}. {name}: {e}",
            "{n} font faces added. Files skipped: {count}. {name}: {e}",
            &args,
        )
    } else {
        crate::i18n::msg_n(
            n,
            "{n} font face added for this session. Files skipped: {count}. {name}: {e}",
            "{n} font faces added for this session. Files skipped: {count}. {name}: {e}",
            &args,
        )
    }
}

/// Counts a finished write; after the last of its pick, the status line says what was kept.
fn wrote(app: &mut VectorcraftApp, id: u64, name: String, result: Result<(), String>) {
    let batches = &mut app.kept_fonts.batches;
    let Some(at) = batches.iter().position(|batch| batch.id == id) else { return };
    let batch = &mut batches[at];
    batch.left -= 1;
    match result {
        Ok(()) => batch.kept += 1,
        Err(e) => batch.failed.push((name, e)),
    }
    if batch.left > 0 {
        return;
    }
    let batch = batches.remove(at);
    refresh(app);
    // Some command errors change the text directly without updating the revision.
    let showing = app.ui.status_sets == batch.status_sets && app.ui.status == batch.text;
    let line = match batch.failed.first() {
        Some((name, e)) => crate::i18n::fmt(
            tl_later!("Fonts not kept for the next visit: {count}. {name}: {e}"),
            &[("count", &batch.failed.len().to_string()), ("name", name), ("e", e)],
        ),
        // Nothing went wrong, so a later message stays.
        None if !showing => return,
        None => crate::i18n::fmt(tl_later!("Font files kept in this browser: {count}"), &[("count", &batch.kept.to_string())]),
    };
    if showing {
        app.status_with_command_warnings(&[&batch.text, &line]);
    } else {
        app.status(line);
    }
}

/// Removes the kept font `digest`. It stays in use until the page reloads.
pub(crate) fn remove(app: &mut VectorcraftApp, digest: &str) {
    if let Some(store) = app.services.kept_fonts.clone() {
        app.status(tl_later!("Removing fonts from this browser…"));
        store.remove(digest, app.kept_fonts.answer(Event::Removed));
    }
}

/// Removes every kept font, as [`remove`] does one.
pub(crate) fn remove_all(app: &mut VectorcraftApp) {
    if let Some(store) = app.services.kept_fonts.clone() {
        app.status(tl_later!("Removing fonts from this browser…"));
        store.clear(app.kept_fonts.answer(Event::Removed));
    }
}

#[cfg(test)]
mod tests;
