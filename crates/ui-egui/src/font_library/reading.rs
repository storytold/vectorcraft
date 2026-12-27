//! Reads the font library on a thread of its own, one look at a time.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use craft::font_catalog::Catalog;
use craft::font_marks::{FaceId, FaceIndex, LibraryData, LibraryReader, LibraryState, MarkId};
use craft::ui::runtime::overlay;
use vectorcraft_text::FontDb;

use super::{CHECK_EVERY, LibraryFonts, Mark, Runtime};
use crate::VectorcraftApp;

/// Set by [`use_font_library`].
static USE_FONT_LIBRARY: AtomicBool = AtomicBool::new(false);

/// Have the apps this process opens show the user's font library in the font menu (the desktop app calls it at
/// startup). Without it, no library is read.
pub fn use_font_library() {
    USE_FONT_LIBRARY.store(true, Ordering::Relaxed);
}

/// Where the library is.
#[derive(Clone, Debug)]
enum Place {
    /// The user's own library.
    User,
    /// The library in this folder.
    #[cfg(test)]
    Folder(std::path::PathBuf),
}

/// What reads the library: kept from one look to the next, so an unchanged file is not read again and a font file is
/// identified once.
pub(super) struct Reader {
    place: Place,
    library: Option<LibraryReader>,
    index: FaceIndex,
}

impl Reader {
    fn new(place: Place) -> Self {
        Reader { place, library: None, index: FaceIndex::new() }
    }

    /// Looks at the library and at the fonts of `catalog`; `None` when neither changed since the last look, and while
    /// the library's file can't be opened.
    fn read(&mut self, catalog: &Catalog) -> Option<LibraryFonts> {
        let mut changed = self.library.is_none();
        let place = &self.place;
        let library = self.library.get_or_insert_with(|| match place {
            Place::User => LibraryReader::open(),
            #[cfg(test)]
            Place::Folder(folder) => LibraryReader::open_at(folder),
        });
        changed |= library.refresh();
        // Another program can hold the file for a moment: the next look tries it again.
        if matches!(library.library().state, LibraryState::Unreadable(_)) {
            return None;
        }
        let data = &library.library().data;
        // The index reads every installed font, which only a library that names faces needs. A file that is blank
        // while another program writes it has nothing either, so an empty library does not count as whole.
        if data.favourites.is_empty() && data.collections.is_empty() && data.tags.is_empty() {
            return changed.then(LibraryFonts::default);
        }
        let whole = library.library().state == LibraryState::Loaded;
        changed |= self.index.update(catalog);
        changed.then(|| shown(data, whole, &self.index, &catalog.listed_families()))
    }

    /// How often the library's file was read.
    #[cfg(test)]
    pub(super) fn reads(&self) -> u64 {
        self.library.as_ref().map_or(0, LibraryReader::reads)
    }
}

/// What the font menu shows of `data`, with the members `index` finds installed. A family that is not among the
/// `listed` ones, such as one the user turned off in the system, is left out: the font list does not show it. Of a
/// library that is not `whole`, a mark without members may have lost them, so it does not count as empty.
fn shown(data: &LibraryData, whole: bool, index: &FaceIndex, listed: &[String]) -> LibraryFonts {
    let listed: HashSet<String> = listed.iter().map(|family| family.to_ascii_lowercase()).collect();
    let families = |members: &[FaceId]| {
        let found = index.resolve(members);
        found.families().into_iter().filter(|family| listed.contains(&family.to_ascii_lowercase())).map(str::to_owned).collect::<Vec<_>>()
    };
    let mark = |kind: &str, id: MarkId, name: &str, color: u8, members: &[FaceId]| Mark {
        key: format!("library-{kind}:{id}"),
        // One line, whatever the file holds.
        name: name.split_whitespace().collect::<Vec<_>>().join(" ").into(),
        color,
        empty: whole && members.is_empty(),
        families: families(members),
    };
    // A file edited by hand can repeat an id: the first entry has it.
    let mut seen = HashSet::new();
    let collections =
        data.collections.iter().filter(|c| seen.insert(c.id)).map(|c| mark("collection", c.id, &c.name, c.colour, &c.members)).collect();
    let mut seen = HashSet::new();
    let tags = data.tags.iter().filter(|t| seen.insert(t.id)).map(|t| mark("tag", t.id, &t.name, t.colour, &t.members)).collect();
    let favorites = (!data.favourites.is_empty()).then(|| families(&data.favourites));
    LibraryFonts { favorites, collections, tags, whole }
}

/// What a look leaves: the reader, and the library when it changed.
type Looked = (Box<Reader>, Option<LibraryFonts>);

/// Where the reader is.
enum State {
    /// There is no library to read, or the reader ended.
    Off,
    /// Waiting for the next look.
    Idle(Box<Reader>),
    /// Looking, on its thread.
    Looking(Receiver<Looked>),
}

/// The reading of the library.
pub(super) struct Reading {
    state: State,
    /// Whether a font picker asked for the library.
    asked: bool,
    /// The app's clock at the last look.
    looked_at: Option<f64>,
    /// Whether the app was the active one in the last frame.
    focused: bool,
}

impl Default for Reading {
    fn default() -> Self {
        let state = if USE_FONT_LIBRARY.load(Ordering::Relaxed) { State::Idle(Box::new(Reader::new(Place::User))) } else { State::Off };
        Reading { state, asked: false, looked_at: None, focused: false }
    }
}

impl Reading {
    /// Asks for the library. True for the first call when there is one to read.
    pub(super) fn ask(&mut self) -> bool {
        !std::mem::replace(&mut self.asked, true) && !matches!(self.state, State::Off)
    }

    /// Whether [`Self::advance`] has anything to do.
    fn active(&self) -> bool {
        self.asked && !matches!(self.state, State::Off)
    }

    /// How long after `now` the next look is due; `None` when it is due already, before the first look, and once the
    /// clock went back before the last one.
    pub(super) fn wait(&self, now: f64) -> Option<Duration> {
        let waited = now - self.looked_at?;
        (0.0..CHECK_EVERY).contains(&waited).then(|| Duration::from_secs_f64(CHECK_EVERY - waited))
    }
}

/// Once a frame: takes in a look that ended, and starts the next one when it is due by the app's clock `now` or the
/// app became the active one. While a menu is open in the main window, asks for a frame at the time the next look is due.
pub(crate) fn poll(app: &mut VectorcraftApp, ctx: &egui::Context, now: f64) {
    if !app.font_library.reading.active() {
        return;
    }
    app.font_library.advance(ctx, now, app_focused(ctx), FontDb::global().catalog());
}

/// Whether the main window or another window of the app, such as a floating panel's, is the active one.
pub(super) fn app_focused(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.focused || i.raw.viewports.values().any(|window| window.focused == Some(true)))
}

/// Has the main window draw a frame for the next look while a menu is open in the window `ctx` draws: [`poll`] sees
/// only the menus of the main window, not those of a panel or a document in a window of its own.
pub(crate) fn follow_menu(app: &VectorcraftApp, ctx: &egui::Context) {
    if app.font_library.reading.active() && !overlay::open_popups(ctx).is_empty() {
        ctx.request_repaint_after_for(Duration::from_secs_f64(CHECK_EVERY), egui::ViewportId::ROOT);
    }
}

impl Runtime {
    /// [`poll`] over the fonts of `catalog`, in an app that is the active one when `focused`.
    pub(super) fn advance(&mut self, ctx: &egui::Context, now: f64, focused: bool, catalog: &Arc<Catalog>) {
        if let State::Looking(done) = &self.reading.state {
            match done.try_recv() {
                Ok(looked) => self.take(looked),
                Err(TryRecvError::Empty) => {}
                // The look panicked: the filters stay as they were.
                Err(TryRecvError::Disconnected) => self.reading.state = State::Off,
            }
        }
        // The change of focus, not its event: a frame that draws nothing still has the last drawn frame's events.
        let activated = focused && !self.reading.focused;
        self.reading.focused = focused;
        if activated || self.reading.wait(now).is_none() {
            self.look(ctx, now, catalog);
        }
        if self.reading.active() && !overlay::open_popups(ctx).is_empty() {
            // A look that takes longer than the time between two is waited for once more.
            ctx.request_repaint_after(self.reading.wait(now).unwrap_or(Duration::from_secs_f64(CHECK_EVERY)));
        }
    }

    /// Starts a look at the library, unless one is under way.
    fn look(&mut self, ctx: &egui::Context, now: f64, catalog: &Arc<Catalog>) {
        if !matches!(self.reading.state, State::Idle(_)) {
            return;
        }
        let State::Idle(mut reader) = std::mem::replace(&mut self.reading.state, State::Off) else { return };
        let place = reader.place.clone();
        self.reading.looked_at = Some(now);
        let (tx, done) = channel();
        let (ctx, catalog) = (ctx.clone(), Arc::clone(catalog));
        let thread = std::thread::Builder::new().name("vectorcraft-font-library".into()).spawn(move || {
            let found = reader.read(&catalog);
            let changed = found.is_some();
            // The window may have closed meanwhile: nothing to hand it to.
            let _ = tx.send((reader, found));
            // An unchanged library waits for the next frame there is.
            if changed {
                ctx.request_repaint();
            }
        });
        self.reading.state = match thread {
            Ok(_) => State::Looking(done),
            // Without a thread the library stays as last read, and the next look tries again with a new reader.
            Err(_) => State::Idle(Box::new(Reader::new(place))),
        };
    }

    /// Takes in what a look left. An equal library keeps the one shown, so nothing that follows it draws again.
    fn take(&mut self, (reader, found): Looked) {
        if let Some(found) = found.filter(|found| *found != *self.fonts) {
            self.fonts = Arc::new(found);
        }
        self.reading.state = State::Idle(reader);
    }

    /// Reads the library in `folder`.
    #[cfg(test)]
    pub(super) fn read_folder(&mut self, folder: &std::path::Path) {
        self.reading = Reading { state: State::Idle(Box::new(Reader::new(Place::Folder(folder.to_owned())))), ..Reading::default() };
    }

    /// Waits for the look under way and takes it in; how often the file was read so far.
    #[cfg(test)]
    pub(super) fn finish(&mut self) -> u64 {
        if let State::Looking(done) = &self.reading.state {
            let looked = done.recv().expect("the look ends");
            self.take(looked);
        }
        match &self.reading.state {
            State::Idle(reader) => reader.reads(),
            _ => 0,
        }
    }
}
