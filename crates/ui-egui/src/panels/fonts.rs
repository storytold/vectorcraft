//! Fonts panel (Window › Fonts): the fonts of the Craft apps' shared font store and the online sources it installs
//! from, in craft-libs' [`FontsPanel`]. Browsing and searching read the font list built into the app. A font downloads
//! once the person allows downloads, which the panel asks for at the first Install. Apply sets the font on the text the
//! font menus act on, or makes it the font of type created next when no type is selected.
//!
//! The panel samples the selected text. The font list, which takes tens of megabytes, is read off the UI thread when
//! the panel first shows and dropped when the panel closes. A panel closed during an install keeps it, and tells how the
//! install ended when it shows again.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use craft::font_manager::store::{Installer, NoStore, SuiteStore};
use craft::font_manager::{FaceInfo, FontsPanel, FontsPanelSettings, FontsPanelView, Options};
use craft::font_store::Index;
use egui::Ui;
use serde_json::json;

use crate::VectorcraftApp;
use crate::panels::{FONTS_ID, Live};

/// Why the font list isn't there: the job that read it ended without an answer.
const LIST_ENDED: &str = "the font list could not be read";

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
    Open(Box<FontsPanel>),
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
            Model::Open(panel) => panel.is_busy(),
            Model::Closed | Model::Reading { .. } => false,
        }
    }

    /// Drops the panel and its font list, unless it [is busy](Self::is_busy): the panel shows how the install or removal
    /// ended when it opens again.
    fn close(&mut self) {
        if !self.is_busy() {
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
fn opened<'a>(app: &'a mut VectorcraftApp, ctx: &egui::Context) -> Option<&'a mut FontsPanel> {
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
        app.fonts_panel.model = Model::Open(Box::new(panel(installer, index, &app.ui.fonts_panel)));
    }
    match &mut app.fonts_panel.model {
        Model::Open(panel) => Some(panel),
        Model::Closed | Model::Reading { .. } => None,
    }
}

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let selected = crate::font_menu::selected_text(app);
    let Some(panel) = opened(app, ui.ctx()) else {
        FontsPanelView::show_loading(ui);
        return;
    };
    panel.set_selected_text(selected.as_deref());
    // The panel stops being busy in the frame that shows how an install ended.
    let before = panel.is_busy();
    let applied = FontsPanelView::new(panel).show(ui).apply;
    let worked = before || panel.is_busy();
    let settings = panel.settings().clone();
    app.fonts_panel.worked |= worked;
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

/// Each frame: a panel that was closed gives its font list back. One behind another tab keeps its search.
pub(crate) fn tick(app: &mut VectorcraftApp) {
    if !matches!(app.fonts_panel.model, Model::Closed) && !crate::panel_docking::open(&app.ui, FONTS_ID) {
        app.fonts_panel.close();
    }
}

#[cfg(test)]
pub(crate) mod tests;
