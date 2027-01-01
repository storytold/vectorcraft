//! Fonts panel (Window › Fonts): the fonts of the Craft apps' shared font store and the online sources it installs
//! from, in craft-libs' [`FontsPanel`]. Browsing and searching read the font list on this computer, without a request. A
//! font downloads once the person allows downloads, which the panel asks for at the first Install. Apply sets the font on
//! the text the font menus act on, or makes it the font of type created next when no type is selected. The panel menu
//! opens [Font Sources](sources).
//!
//! The panel samples the selected text. The font list, which takes tens of megabytes, is read off the UI thread when
//! the panel or Font Sources first shows and dropped when both are closed. A panel closed during an install keeps it,
//! and tells how the install ended when it shows again.

use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use craft::font_manager::store::{Installer, NoStore, SuiteStore};
use craft::font_manager::{FaceInfo, FontsPanel, FontsPanelSettings, FontsPanelView, Options};
use craft::font_store::Index;
use craft::keymap::CommandRef;
use craft::ui::runtime::commands::{CommandState, CommandStates};
use egui::Ui;
use serde_json::{Value, json};

use crate::VectorcraftApp;
use crate::panels::{FONTS_ID, Live, PanelRow};

pub(crate) mod sources;

/// Why the font list isn't there: the job that read it ended without an answer.
const LIST_ENDED: &str = "the font list could not be read";

/// The panel's model, which [Font Sources](sources) works on too.
type SharedPanel = Arc<Mutex<FontsPanel>>;

fn lock(panel: &SharedPanel) -> MutexGuard<'_, FontsPanel> {
    panel.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The panel, from the first time it shows until it is dropped.
#[derive(Default)]
enum Model {
    #[default]
    Closed,
    /// The font list is being read.
    Reading {
        installer: Arc<dyn Installer>,
        list: Receiver<Result<Index, String>>,
    },
    Open(Opened),
}

/// The panel over the font list it read.
struct Opened {
    panel: SharedPanel,
    installer: Arc<dyn Installer>,
    /// The panel's font list at the last [`Opened::list_read`], as [`FontsPanel::index_revision`] counts them.
    revision: u64,
    /// The sources were being updated at the last [`Opened::list_read`].
    updating: bool,
    /// The sources the person had added at the last [`Opened::list_changed`], while Font Sources was open.
    added: Option<Vec<String>>,
    /// An update of the sources ended while Font Sources was closed. The panel is kept until Font Sources opens and
    /// shows how it ended: only the panel has the reasons why sources could not be downloaded.
    unseen_update: bool,
}

impl Opened {
    /// Opens a panel over `installer` and its font list, with the `settings` it had when it last closed.
    fn new(installer: Arc<dyn Installer>, index: Result<Index, String>, settings: &FontsPanelSettings) -> Self {
        let panel = panel(installer.clone(), index, settings);
        let revision = panel.index_revision();
        Opened { panel: Arc::new(Mutex::new(panel)), installer, revision, updating: false, added: None, unseen_update: false }
    }

    /// Whether the panel's font list was replaced or an update of the sources ended since the last call. `began` says that
    /// the sources were being updated before the panel last took up the end of its work, and `updating` that they are now.
    /// `revision` is that of the font list it has now. It differs from the last one also when the panel's view or Font
    /// Sources took up the end of a read, which a later look at the running work does not show.
    fn list_read(&mut self, began: bool, updating: bool, revision: u64) -> bool {
        let replaced = std::mem::replace(&mut self.revision, revision) != revision;
        let updated = (std::mem::replace(&mut self.updating, updating) || began) && !updating;
        self.unseen_update |= updated;
        replaced || updated
    }

    /// Whether the panel's font list was replaced, an update of the sources ended, or a source was added or removed, since
    /// the last call, or since the panel's view reported it ([`show`]). `sources` says that Font Sources is open: only
    /// there are sources added and removed. A read or an update that ended while neither the panel nor Font Sources showed
    /// ends here.
    fn list_changed(&mut self, sources: bool) -> bool {
        let (began, updating, revision) = {
            let mut panel = lock(&self.panel);
            let began = panel.fetching_sources();
            panel.poll_sources();
            (began, panel.fetching_sources(), panel.index_revision())
        };
        let read = self.list_read(began, updating, revision);
        self.unseen_update &= !sources;
        let added = sources.then(|| self.installer.user_sources().into_iter().map(|source| source.url).collect::<Vec<_>>());
        let before = std::mem::replace(&mut self.added, added);
        read || before.is_some() && self.added.is_some() && before != self.added
    }
}

/// An app's Fonts panel.
#[derive(Default)]
pub struct Runtime {
    model: Model,
    /// The scans of the installed fonts the open documents have taken up, as of the last [`Runtime::fonts_scanned`].
    scans: u64,
    /// The panel showed an install or removal, running or just ended, since the last [`Runtime::fonts_scanned`].
    worked: bool,
    /// The store a test installs into, in place of the shared one.
    #[cfg(test)]
    store: Option<Arc<dyn Installer>>,
}

impl Runtime {
    /// The shared font store, or one that installs nothing where this process or this user has none.
    fn installer(&self) -> Arc<dyn Installer> {
        #[cfg(test)]
        if let Some(store) = &self.store {
            return store.clone();
        }
        let shared = crate::font_downloads::uses_font_store().then(|| SuiteStore::for_user(catalog().clone())).flatten();
        shared.map_or_else(|| Arc::new(NoStore) as Arc<dyn Installer>, |store| Arc::new(store))
    }

    /// Whether the installed fonts were scanned again since the last look while the panel installed or removed fonts. It
    /// scans them after each one, and the app's font watch then finds nothing new. Scans made while the panel does
    /// neither are left to whoever made them: the watch, or a command that lays the documents out itself.
    pub(crate) fn fonts_scanned(&mut self) -> bool {
        let worked = std::mem::take(&mut self.worked) || self.is_busy();
        if !worked && matches!(self.model, Model::Closed) {
            return false;
        }
        let scans = catalog().completed_scans();
        let before = std::mem::replace(&mut self.scans, scans);
        // The first scan adds no font to an open document.
        worked && before != 0 && scans != before
    }

    /// Counts the one scan that `text.rescanFonts` made as taken up: the command lays the documents out itself. A scan the
    /// panel made meanwhile stays for the next [`Runtime::fonts_scanned`].
    pub(crate) fn command_scanned(&mut self) {
        self.scans += 1;
    }

    /// Whether an install or removal is running, or has not shown how it ended.
    fn is_busy(&self) -> bool {
        match &self.model {
            Model::Open(open) => lock(&open.panel).is_busy(),
            Model::Closed | Model::Reading { .. } => false,
        }
    }

    /// Drops the panel and its font list, unless it [is busy](Self::is_busy) or Font Sources has not shown how an update
    /// ended: they show how the work ended when they open again.
    fn close(&mut self) {
        let unseen_update = matches!(&self.model, Model::Open(open) if open.unseen_update);
        if !unseen_update && !self.is_busy() {
            self.model = Model::Closed;
        }
    }
}

/// The fonts the font menus list. The store adds what it installs to them.
fn catalog() -> &'static Arc<craft::font_catalog::Catalog> {
    vectorcraft_text::FontDb::global().catalog()
}

/// Starts reading the font list off the UI thread.
fn read_list(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let installer = app.fonts_panel.installer();
    let (send, list) = channel();
    let (reader, ctx) = (installer.clone(), ctx.clone());
    app.jobs().spawn(
        "fonts-list",
        Box::new(move || {
            // The panel may have closed meanwhile.
            let _ = send.send(reader.indexes().map_err(|e| e.to_string()));
            ctx.request_repaint();
        }),
    );
    app.fonts_panel.model = Model::Reading { installer, list };
}

/// A panel over `installer` and its font list, with the `settings` it had when it last closed.
///
/// Only the person's own input installs or removes fonts. Allowing injected input to would also have the panel copy
/// fonts already in the store into the operating system's font folder when it first shows.
fn panel(installer: Arc<dyn Installer>, index: Result<Index, String>, settings: &FontsPanelSettings) -> FontsPanel {
    let mut panel = FontsPanel::new(Options::new(catalog().clone(), installer, index));
    panel.offer_apply(true);
    panel.allow_injected_installs(false);
    panel.set_settings(settings.clone());
    panel
}

/// The panel once its font list was read, or `None` while it is being read.
fn opened(app: &mut VectorcraftApp, ctx: &egui::Context) -> Option<SharedPanel> {
    if matches!(app.fonts_panel.model, Model::Closed) {
        read_list(app, ctx);
    }
    let answer = match &app.fonts_panel.model {
        Model::Reading { installer, list } => match list.try_recv() {
            Ok(index) => Some((installer.clone(), index)),
            Err(TryRecvError::Disconnected) => Some((installer.clone(), Err(LIST_ENDED.to_string()))),
            Err(TryRecvError::Empty) => None,
        },
        Model::Closed | Model::Open(_) => None,
    };
    if let Some((installer, index)) = answer {
        app.fonts_panel.model = Model::Open(Opened::new(installer, index, &app.ui.fonts_panel));
    }
    match &app.fonts_panel.model {
        Model::Open(open) => Some(open.panel.clone()),
        Model::Closed | Model::Reading { .. } => None,
    }
}

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let selected = crate::font_menu::selected_text(app);
    let Some(panel) = opened(app, ui.ctx()) else {
        FontsPanelView::show_loading(ui);
        return;
    };
    let mut panel = lock(&panel);
    panel.set_selected_text(selected.as_deref());
    // The panel stops being busy in the frame that shows how an install ended.
    let (before, began) = (panel.is_busy(), panel.fetching_sources());
    let applied = FontsPanelView::new(&mut panel).show(ui).apply;
    let busy = panel.is_busy();
    let (updating, revision) = (panel.fetching_sources(), panel.index_revision());
    let settings = panel.settings().clone();
    drop(panel);
    app.fonts_panel.worked |= before || busy;
    if let Model::Open(open) = &mut app.fonts_panel.model
        && open.list_read(began, updating, revision)
    {
        app.font_downloads.list_changed();
        ui.ctx().request_repaint();
    }
    if app.ui.fonts_panel != settings {
        app.ui.fonts_panel = settings;
    }
    if let Some(face) = applied {
        apply(app, &face);
    }
}

/// Sets `face` on the text the font menus act on, as one undo step. With no type selected, the Type tools give it to the
/// type they make next in the document.
fn apply(app: &mut VectorcraftApp, face: &FaceInfo) {
    if !super::character::sets_new_type(app) {
        crate::font_menu::apply_font(app, &face.family, Some(&face.style), Live::Released);
        return;
    }
    match app.run("text.newTypeStyle", json!({"font": face.family, "style": face.style})) {
        // A warning about the font is in the status bar already.
        Ok(answer) if super::command_warnings(&answer).is_some() => {}
        Ok(_) => app.status(format!("New type starts in {} {}", face.family, face.style)),
        Err(e) => app.status(e),
    }
}

/// The panel menu's row, Font Sources….
pub(crate) fn menu_rows(_app: &VectorcraftApp) -> Vec<PanelRow> {
    vec![PanelRow::Command(CommandRef::new(sources::CMD))]
}

/// The title of the panel menu's row.
pub(crate) fn menu_states(_app: &VectorcraftApp, states: &mut CommandStates) {
    states.set(CommandRef::new(sources::CMD), CommandState::new().title(tl!("Font Sources…")));
}

/// Runs the panel menu's command `ui.fonts.sources`, which opens [Font Sources](sources).
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, _: &Value) -> Option<Result<Value, String>> {
    (id == sources::CMD).then(|| sources::open(app))
}

/// Each frame: a panel that was closed gives its font list back, unless Font Sources is open. One behind another tab
/// keeps its search. Font downloads read the list again once the panel or Font Sources changed it.
pub(crate) fn tick(app: &mut VectorcraftApp) {
    if matches!(app.fonts_panel.model, Model::Closed) {
        return;
    }
    let sources = sources::is_open(app);
    if let Model::Open(open) = &mut app.fonts_panel.model
        && open.list_changed(sources)
    {
        app.font_downloads.list_changed();
        if let Some(ctx) = &app.ui_ctx {
            ctx.request_repaint();
        }
    }
    if !sources && !crate::panel_docking::open(&app.ui, FONTS_ID) {
        app.fonts_panel.close();
    }
}

#[cfg(test)]
pub(crate) mod tests;
