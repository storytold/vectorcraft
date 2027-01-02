//! VectorCraft's egui frontend: menus, tools, panels and dialogs over `vectorcraft-engine`.
//!
//! The UI is thin: every action goes through [`VectorcraftApp::run`], which dispatches UI commands
//! (view/window) here and everything else to the engine. The same entry point serves menus,
//! shortcuts, the command palette ([`palette`], Help › Search Commands…) and the control channel ([`control`]).
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

/// VectorCraft as craft-update knows it, with its 128 px icon and accent colour: the update
/// prompt shows both, and an AppImage's menu entry gets the icon.
#[cfg(not(target_arch = "wasm32"))]
pub const UPDATE_APP: craft::update::app::App = craft::update::app::App {
    icon_png: Some(include_bytes!("../../../assets/app-icon/hicolor/128x128/apps/ai.storyteller.vectorcraft.png")),
    accent: Some([0xe8, 0x57, 0x3f]),
    ..craft::update::suite::VECTORCRAFT
};

/// Translate a UI string literal into the language the UI is drawn in (see [`i18n`]).
#[macro_export]
macro_rules! tl {
    ($s:expr) => {
        $crate::i18n::t($s)
    };
}

/// A UI string literal kept in English here, for code that translates it where it is drawn, as
/// [`i18n::note`] does. The untranslated report lists it with the `tl!` literals.
macro_rules! tl_later {
    ($s:literal) => {
        $s
    };
}

pub mod addons;
/// Agents in the open window, through “Let AI agents use this window” or, with the `AI-MCP` flag,
/// the ArtCraft Launcher's switch (desktop).
#[cfg(not(target_arch = "wasm32"))]
pub mod agents;
/// Apple events from other programs, for the macOS app (AppleScript).
#[cfg(not(target_arch = "wasm32"))]
pub mod apple_events;
pub mod application_frame;
pub mod autosave;
pub mod background;
mod brand;
pub mod canvas;
mod caught;
pub mod chrome;
mod closed_docs;
mod closed_memory;
pub(crate) mod color_fields;
pub mod community;
pub mod control;
pub mod credits;
pub mod cursors;
mod custom_toolbars;
pub mod dialogs;
pub mod display_profile;
pub mod doc_windows;
pub mod dock;
mod edit_toolbar;
mod edits;
pub mod export_progress;
mod field_grid;
mod fields {
    pub use vectorcraft_ui_dialogs::fields::*;

    mod pastes;
    pub(crate) use pastes::is_held;
}
mod file_asks;
pub mod find_font;
/// Downloads into the Craft apps' shared font store (desktop: the web has no store).
#[cfg(not(target_arch = "wasm32"))]
pub mod font_downloads;
pub mod font_library;
pub mod font_menu;
mod font_studio;
mod frame_rate;
mod free_transform;
pub mod graphics;
pub mod hang_beacon;
pub mod i18n;
pub mod icon_data;
pub mod icons;
mod ink_retry;
pub mod io;
pub mod kept_fonts;
pub mod keymap;
pub mod language_packs;
pub mod layout_migration;
pub mod menus;
pub mod opening;
mod original_editor;
pub mod os_window;
pub mod session_fonts;
#[doc(hidden)]
pub use original_editor::Choice as OriginalEditorChoice;
mod page_glyphs;
mod paint_preview {
    #[cfg(test)]
    pub(crate) use vectorcraft_ui_dialogs::paint_preview::testing::*;
    pub use vectorcraft_ui_dialogs::paint_preview::*;

    #[cfg(test)]
    mod tests;
}
pub mod palette;
mod panel_docking;
mod panel_drag;
pub mod panels;
pub mod place;
pub mod placing;
mod plugin_icons;
pub mod plugin_runs;
pub mod prefs_dialog;
mod preset_keys {
    pub use vectorcraft_ui_dialogs::preset_keys::*;
}
pub mod print;
pub mod recovery;
pub mod render_worker;
pub mod retype_runs;
pub mod screen_color;
pub mod script_palettes;
pub mod script_runs;
pub mod scripts_menu;
mod settings;
pub mod shortcut_editor;
pub mod shortcut_sheet;
pub mod shortcuts;
pub mod start_notices;
pub mod state;
pub mod stylus;
pub mod sysclip;
mod tab_picks {
    pub use vectorcraft_ui_dialogs::tab_picks::*;

    #[cfg(test)]
    mod tests;
}
pub mod theme;
pub mod thumb_worker;
pub mod toolbar;
pub mod touch;
pub mod trace_runs;
pub mod troubleshooting;
mod type_editing;
mod ui_fonts;
pub mod unsaved;
pub mod updates_ui;
mod whats_new;
pub mod workspaces;

#[cfg(test)]
use testing::control_bar as tests_removeanchors;
#[cfg(test)]
use tests::{
    background as tests_background, folder as tests_folder, labels as tests_labels, picks as tests_picks, svg as tests_svg,
    synthetic as tests_synthetic, sysclip as tests_sysclip,
};
/// What the interface's tests drive it with. It is part of this crate only in its own tests and with the feature
/// `testing`, which only dev-dependencies turn on.
#[cfg(any(test, feature = "testing"))]
#[doc(hidden)]
pub mod testing;
#[cfg(test)]
mod tests;

/// Whether a test runs the interface: one of this crate, or one of the crates that hold its other tests.
#[cfg(test)]
const fn under_test() -> bool {
    true
}

/// [`under_test`] in a build with the feature `testing`, which the app can be in too: a workspace's tests build both.
#[cfg(all(not(test), feature = "testing"))]
fn under_test() -> bool {
    testing::in_test_crate()
}

/// [`under_test`] in every other build: no.
#[cfg(not(any(test, feature = "testing")))]
const fn under_test() -> bool {
    false
}

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

use craft::automation::{ControlChannel, ControlRequest};
use craft::behavior::GestureId;
use craft::host::Host;
use craft::ui::runtime::overlay::{self, OpenFilter};
use vectorcraft_engine::cmd::fileio;
use vectorcraft_engine::file_access::{self, AutomationRoots};
use vectorcraft_engine::{Session, ViewInfo};

pub use settings::{AppSettings, from_app, parse_legacy};
pub use state::{UiState, View};

mod app;
mod caches;
mod services;

pub use app::MAX_RECENT_FONTS;
pub use caches::{CacheKey, CanvasCache, LivePaintGapsCache, MetricGuidesCache, Perf, PlacedKey, PrintTilingCache, SliceCache, SliceKey, SliceReach};
pub use canvas::InvertTriangles;
#[cfg(test)]
pub(crate) use services::browsable_url;
pub use services::{
    DownloadFn, DragOutFn, ExistsFn, Inbox, OpenedFile, ReadFn, SaveStreamFn, SaveWriteFn, ScreenDensity, ScreenPpi, Services, WriteFn,
};
pub use ui_fonts::{configure_ui_fonts, ui_fonts};

pub struct VectorcraftApp {
    pub session: Session,
    pub ui: UiState,
    pub views: Vec<View>,
    /// The document ([`vectorcraft_engine::DocState::uid`]) each of `views` belonged to at the last
    /// [`VectorcraftApp::sync_views`], which puts the views back with their documents after
    /// `document.move` reorders them (#5663).
    pub(crate) view_uids: Vec<u64>,
    /// The thread that checks the system clipboard for `system_paste` ([`Services::clipboard_probe`]).
    /// It is declared before `clipboard` so that it is dropped first: on X11 the last clipboard
    /// handle alive hands what the app copied to the clipboard manager, and that should be the
    /// app's own handle in `clipboard`, dropped on the UI thread before the process exits.
    clipboard_probe: Option<craft::platform::clipboard::ClipboardProbe>,
    /// The system clipboard: the host's backend, or one that keeps copies inside the app.
    pub clipboard: craft::platform::clipboard::Clipboard,
    pub services: Services,
    /// The app's services as the framework reads them (language, catalogs, jobs, files), handed
    /// to every frame in [`Self::frame_input`].
    pub host: Arc<Host>,
    /// What the canvas keeps between frames. Boxed: it is large, and this struct can lie on the stack.
    pub canvas: Box<CanvasCache>,
    /// The main window's display profile, which the canvas is drawn through
    /// ([`display_profile`]); the desktop app reports what it reads into it.
    pub display_profile: display_profile::DisplayProfile,
    pub perf: Perf,
    /// The parts of the main window's last finished frame, which `ui.inspect` reports.
    pub(crate) spans: caches::FrameSpans,
    /// The panics caught while the window drew, and the parts of it that stopped for them.
    pub(crate) caught: caught::Caught,
    /// Docking state that lives for the session only.
    pub(crate) dock_rt: panel_docking::Runtime,
    /// macOS: the room the app bar keeps for the window buttons the host centered on it, in the
    /// interface's points (0 where the host centers none, and the title bar keeps its own room).
    pub titlebar_inset: f32,
    /// Last applied effect (Effect → Apply Last Effect).
    pub last_effect: Option<(String, serde_json::Value)>,
    /// Last successful destructive Pathfinder operation, repeated on the current selection.
    pub last_pathfinder: Option<String>,
    /// The printers listed when `script.startup.run` queued its runs: each queued run lists them
    /// as it starts, without asking the print service again.
    pub(crate) queued_script_printers: Option<vectorcraft_engine::script::printing::Printers>,
    /// The parameters each object filter plug-in last ran with (Object › Plug-ins › Apply Last Filter).
    pub last_filters: dialogs::plugin::LastFilters,
    /// The Character panel field that takes the keyboard focus when the panel next draws it
    /// ([`panels::character::highlight`]).
    pub(crate) character_focus: Option<panels::character::Field>,
    /// Commands run through [`Self::run`] so far: the native menu bar reads its rows again when it
    /// moves ([`menus::native::sync`]).
    run_count: u64,
    /// The control channel's requests and their replies, while the host opened one.
    pub(crate) channel: Option<ControlChannel>,
    /// A control request held for a later frame, such as a `ui.pointer` or `ui.tool.select` held until the synthetic
    /// input sent before it reached the tool ([`VectorcraftApp::run_control`]).
    deferred_control: Option<ControlRequest>,
    /// The dialog that the request [`control::handle`] answered last set with `action: "confirm"`, when that confirm
    /// filed the dialog's held OK: its reply shows it as `dialog` ([`control::HeldConfirm`]).
    pub(crate) held_set: Option<serde_json::Value>,
    /// The libraries hidden before the request [`control::handle`] answered last ran, when its confirm filed a
    /// dialog's held OK: its reply hides them as well as those hidden when it is sent ([`control::HeldConfirm`]).
    pub(crate) held_before: control::Hiding,
    /// The confirms whose replies wait for the app's answer to a dialog's held OK.
    pub(crate) held_confirms: Vec<control::HeldConfirm>,
    /// What the control requests left to the dialog pumps ([`Self::with_dialog_origin`]).
    dialog_work: app::DialogWork,
    /// Where a control-channel Rotate View drag began, kept between its requests.
    pub(crate) control_rotate_press: Option<control::RotateViewPress>,
    /// The `ui.pointer` replies that wait for the edit their gesture started on another thread.
    pub(crate) pointer_waits: Vec<control::PointerWait>,
    /// The egui context the UI's textures were uploaded to (0: none yet; see
    /// [`Self::adopt_context`]).
    context: u64,
    /// The current context (set by [`Self::adopt_context`]): the dialogs, the overlays and the
    /// window host are read through it.
    ui_ctx: Option<egui::Context>,
    /// The native Home screen's previews, kept across paints and rebuilt for a new context.
    #[cfg(not(target_arch = "wasm32"))]
    home_previews: Option<canvas::RecentPreviews>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) updates_rt: updates_ui::Runtime,
    /// The What's New list.
    whats_new: whats_new::Runtime,
    /// The status bar's frame rate ([`frame_rate`]).
    frame_rate: frame_rate::FrameRate,
    /// Hover position in document coordinates.
    pub hover_doc: Option<craft_geom::Point>,
    /// Text to copy to the system clipboard next (`flush_clipboard_out`) and what came with a
    /// paste (a Paste event's text, a picture or file the host read: [`Self::paste_from_host`]).
    clipboard_out: Option<String>,
    /// The text of the latest copy the fallback clipboard took (no host clipboard: tests, the web before its host
    /// sets one); it goes out through egui ([`Self::flush_clipboard_out`]).
    fallback_copy: Arc<Mutex<Option<String>>>,
    pub(crate) clipboard_in: Option<vectorcraft_engine::cmd::clipboard::Flavour>,
    /// The Copy or Cut whose formats go to the system clipboard ([`Self::publish_clipboard`]).
    clipboard_publishing: sysclip::Publishing,
    /// A URL to open through egui in the next frame's tick.
    pending_url: Option<String>,
    /// The environment variable that chose this window's frame, `VECTORCRAFT_TITLEBAR` or
    /// `CRAFT_TITLEBAR`: Preferences › User Interface › Title Bar (System Title Bar on Windows) does
    /// not apply while it is set. `None` unless the host sets it.
    pub titlebar_from_env: Option<&'static str>,
    /// Linux and the BSDs: the desktop draws the window's frame on this session with Preferences ›
    /// User Interface › Title Bar on Automatic, and the note under that choice says so. Set by the
    /// desktop app from the frame decision when it opens the window; `false` elsewhere.
    pub desktop_keeps_frame: bool,
    /// macOS: Window › Application Frame, as far as the host has taken the main window's frame away
    /// ([`Self::set_frame_phase`]).
    pub(crate) frame: application_frame::FrameState,
    /// The graphics adapter the window renders with ("name (backend)"), as the host reports it:
    /// shown in Help › About and `ui.inspect` for GPU bug reports. `None` when unknown.
    pub graphics_adapter: Option<String>,
    /// Where [`Self::run`] marks each command for the desktop app's hang report:
    /// [`hang_beacon::BEACON`], or a test's own.
    pub(crate) beacon: &'static hang_beacon::Beacon,
    /// File → Place: picked files, the place cursor's thumbnails, the Control bar's image details.
    pub place: place::PlaceState,
    /// The Paste commands can paste from the system clipboard alone: it holds something to paste
    /// while the internal clipboard is empty. It enables the Paste menu items.
    pub(crate) system_paste: bool,
    /// When `system_paste` was last checked in line (app time, s; at most once per frame).
    system_paste_at: f64,
    /// File dialogs shown off the UI thread, what runs again with their answers, and the replace
    /// questions.
    pub(crate) file_asks: file_asks::FileAsks,
    /// The saves in progress, one flow per document.
    pub(crate) saves: io::save::Saves,
    pub(crate) original_editor: original_editor::Draft,
    /// The screen colour picker: the pick in progress and where its colour goes.
    pub(crate) screen_pick: craft::color_ui::ui::ScreenPick,
    /// The font catalog's watch for fonts installed or removed while the app runs.
    pub(crate) font_watch: Option<craft::font_catalog::Watch>,
    /// Set by [`Self::font_watch`] when it found fonts installed or removed, and by [`Self::note_document_fonts_changed`],
    /// until the documents' fonts are scanned again for them.
    pub(crate) fonts_changed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// [`session_fonts::changes`] when the documents last took up the fonts added in the browser.
    pub(crate) session_fonts_seen: u64,
    /// Web: the fonts the browser keeps between visits.
    pub(crate) kept_fonts: kept_fonts::KeptFonts,
    /// Web: the line about missing fonts in the status bar, while it is up to date.
    pub(crate) missing_fonts_notice: Option<dialogs::missing_fonts::Notice>,
    /// When to scan the installed fonts again after a first scan that failed.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) scan_retry: app::fonts::ScanRetry,
    /// The font menu whose live preview the canvas shows, while one does.
    pub(crate) font_preview_owner: Option<font_menu::FontPreviewOwner>,
    /// Saves and exports running in the background (Preferences → File Handling).
    pub background: background::Background,
    /// Documents being read off the UI thread ([`opening`]).
    pub opening: opening::Opening,
    /// Heavy plug-in filters running off the UI thread ([`plugin_runs`]).
    pub plugin_runs: plugin_runs::PluginRuns,
    /// Files being read off the UI thread for Place ([`placing`]).
    pub placing: placing::Placing,
    /// Image Traces running off the UI thread ([`trace_runs`]).
    pub trace_runs: trace_runs::TraceRuns,
    /// The Concept to Vector panel's settings and its run off the UI thread ([`panels::concept_vector`]).
    pub concept_runs: panels::concept_vector::ConceptRuns,
    /// Retype's search of the installed fonts, off the UI thread ([`retype_runs`]).
    pub retype_runs: retype_runs::RetypeRuns,
    /// The fonts next to documents being read off the UI thread ([`dialogs::missing_fonts`]).
    pub(crate) document_fonts: Vec<dialogs::missing_fonts::Reading>,
    /// The placed files being read off the UI thread for Separations Preview ([`panels::separations::reads`]).
    pub(crate) plate_reads: panels::separations::reads::PlateReads,
    /// The Retype panel's scan mode on the canvas ([`panels::retype::scan`]).
    pub(crate) retype_scan: panels::retype::scan::Scan,
    /// Language packs: the Preferences page's and the missing-pack bar's state ([`language_packs`]). The web has none.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) language_packs: language_packs::Runtime,
    /// The font list and the font download running ([`font_downloads`]). The web has none.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) font_downloads: font_downloads::Runtime,
    /// The Fonts panel's browser while it is open ([`panels::fonts`]). The web has none.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fonts_panel: panels::fonts::Runtime,
    /// The user's font library, whose marks the font menu filters by ([`font_library`]). The web has none.
    pub(crate) font_library: font_library::Runtime,
    /// The Retype panel's fonts to download that look like the selection ([`panels::retype::similar`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) similar_fonts: panels::retype::similar::Similar,
    /// Save Changes to File Automatically's timer ([`autosave`]).
    pub autosave: autosave::Timer,
    /// Data Recovery's timer and startup question ([`recovery`]).
    pub recovery: recovery::Timer,
    /// The Close, Close All or Quit in progress, which asks about each unsaved document in turn.
    pub(crate) closing: Option<unsaved::Closing>,
    /// The closes put off until files being written in the background are done.
    pub(crate) close_waits: unsaved::Waiting,
    /// What File › Reopen Closed Document needs beside the documents the session keeps.
    pub(crate) closed_docs: closed_docs::ClosedDocs,
    /// What the next frame drops of documents that closed.
    pub(crate) closed_memory: closed_memory::ClosedMemory,
    /// The Preferences window, while it is open.
    pub(crate) prefs: Option<Box<prefs_dialog::PrefsWindow>>,
    /// The preferences the interface last applied, to apply only what changed.
    pub(crate) applied_prefs: Option<prefs_dialog::Applied>,
    /// The menu bar's model and the command states the frame publishes.
    pub(crate) menus: menus::model::Menus,
    /// The Keyboard Shortcuts dialog, while it is open.
    pub(crate) shortcuts_dialog: Option<Box<shortcut_editor::ShortcutsDialogState>>,
    /// The bindings the active shortcut set changes, as the key stage takes them: rebuilt from
    /// [`UiState::shortcut_sets`] when the set changes.
    pub(crate) shortcut_overrides: Arc<craft::keymap::Overrides>,
    /// The set Keyboard Shortcuts last migrated to the newer defaults, so a repaint does not repeat it.
    pub(crate) shortcuts_pinned: Option<String>,
    /// Messages waiting for the dialog that shows them.
    pub(crate) told: dialogs::host::Told,
    /// The Type tool's pending edit, kept even when the dialog closes without a prompt answer.
    pub(crate) missing_font_edit_token: Option<u64>,
    /// The hosted dialogs whose OK the app answers, one record each.
    pub(crate) held: dialogs::host::Held,
    /// The document whose settings the open Document Setup dialog edits.
    pub(crate) document_setup_source: Option<(u64, u64)>,
    /// The undo step each value gesture in progress edits under: a scrub or a slider drag is one
    /// step however many values it sets.
    pub(crate) edit_scopes: HashMap<GestureId, edits::OpenScope>,
    /// What the latest gesture in progress of a corner field has set on its corners.
    pub(crate) corner_edit: Option<panels::CornerEdit>,
    /// The engine interaction each preview gesture in progress opened with its first preview.
    pub(crate) edit_previews: HashMap<GestureId, edits::OpenPreview>,
    /// The next command on the text the Type tool edits is the preview of a field's gesture
    /// ([`panels::character::apply_text_event`]).
    pub(crate) text_preview: bool,
    /// The gestures whose previews or undo scopes another edit ends, ignored until they end or are removed.
    pub(crate) settled_previews: HashSet<GestureId>,
    /// The parameter dialog of a command, while one is open.
    pub(crate) command_dialog: dialogs::command::CommandDialog,
    /// The open dialogs of the Effect menu.
    pub(crate) effect_dialogs: dialogs::effect::EffectDialogs,
    /// The 3D and Materials dialog, while it is open.
    pub(crate) three_d_dialog: Option<dialogs::three_d::Session>,
    /// The 3D and Materials panel's model.
    pub(crate) three_d: panels::three_d::Model,
    /// The Export As run in progress; `None` outside Export As.
    pub(crate) export_as_scope: Option<dialogs::export_as::Scope>,
    /// The open export option dialogs and what runs after each.
    pub(crate) export_dialogs: dialogs::export_host::ExportDialogs,
    /// The open Cut dialog's last preview, while the dialog is open.
    pub(crate) cut_dialog: Option<dialogs::cut::Open>,
    /// A canceled Cut worker may still be releasing its connection after its dialog closes.
    canceled_cut_worker: Option<std::thread::JoinHandle<()>>,
    /// The send that [`Self::canceled_cut_worker`] runs, until its result has been shown.
    left_cut_send: Option<dialogs::cut::Sending>,
    /// The earlier panel write, until its result has been shown.
    left_cut_panel: Option<dialogs::cut::EarlierPanel>,
    /// When Cut was closed on [`Self::canceled_cut_worker`] ([`export_progress::now`]).
    left_cut_since: f64,
    /// The drawing and loaded contents the open Package dialog saves and collects.
    pub(crate) package_document: Option<(u64, u64)>,
    /// Save for Web's renders and colour table.
    pub(crate) web_export: dialogs::save_for_web::WebExport,
    /// The Flattener Preview panel's model.
    pub(crate) flattener_preview: panels::flattener_preview::FlattenerPreviewModel,
    /// The Flatten Transparency dialog's record.
    pub(crate) flatten_dialog: dialogs::flatten::FlattenDialog,
    /// The Print dialogs' records. Boxed: they are large.
    pub(crate) print_dialog: Box<dialogs::print::PrintDialogs>,
    /// The Save PDF dialog's record, while it is open.
    pub(crate) save_pdf: Option<dialogs::save_pdf::SavePdfOpen>,
    /// Summary checks dropped while they were encoding, also by a closed Save PDF dialog: the next one waits for them.
    pub(crate) pdf_checks_settling: dialogs::save_pdf::SettlingChecks,
    /// The open dialogs of the Object menu.
    pub(crate) object_dialogs: dialogs::object_dialogs::ObjectDialogs,
    /// The open dialogs of the colour area.
    pub(crate) color_dialogs: dialogs::color_picker::ColorDialogs,
    /// The plug-in dialog, while one is open.
    pub(crate) plugin_dialog: Option<dialogs::plugin::PluginDialog>,
    /// The add-on panels' session state.
    pub(crate) addon_panels: addons::Panels,
    /// The add-on dialogs' records.
    pub(crate) addon_dialogs: addons::dialogs::AddonDialogs,
    /// Check Spelling's walk through the documents' type, while its dialog is open.
    pub(crate) spelling: Option<dialogs::check_spelling::SpellingWalk>,
    /// The Character Style Options dialog's live preview.
    pub(crate) char_style_preview: dialogs::char_style_options::Preview,
    /// The Paragraph Style Options dialog's live preview.
    pub(crate) para_style_preview: dialogs::char_style_options::Preview,
    /// The Justification dialog, while it is open.
    pub(crate) justification: Option<dialogs::justification::Open>,
    /// The Warichu Settings dialog, while it is open.
    pub(crate) warichu: Option<dialogs::warichu::Open>,
    /// The Bullets and Numbering dialog's live preview.
    pub(crate) bullets_preview: Option<dialogs::bullets_numbering::Preview>,
    /// The paste that waits for the answer to its colour profile question.
    pub(crate) pending_paste: Option<dialogs::profile_mismatch::PasteAsk>,
    /// The missing links' questions, while they are asked.
    pub(crate) link_asks: Option<dialogs::missing_links::LinkAsk>,
    /// The marked text the system IME last sent (`None` once it commits or clears). When the Type
    /// tool stops composing on its own (a click, a tool switch), the IME is told to drop it.
    pub(crate) ime_marked: Option<String>,
    /// Owner/generation/change-cause bookkeeping for the outgoing IME surrounding-text producer
    /// (one tracker serves every viewport).
    pub(crate) ime_context: egui::ime_context::ImeContextTracker,
    /// Preferences were confirmed (see [`Self::take_prefs_changed`]).
    pub(crate) prefs_changed: bool,
    /// Whether the last frame's input reported a touch screen (Preferences › Devices › Touch Workspace).
    pub touch_screen: bool,
    /// The folders control requests, and the input they inject, may read and write
    /// (`--automation-read-root`, `--automation-write-root`); `None`: anywhere. See
    /// [`Self::with_automation_roots`].
    automation_roots: Option<Arc<AutomationRoots>>,
    /// Whether [`Self::automation_roots`] grants any file now, for an agent started without folders.
    outside: app::OutsideFolders,
    /// The files the OS dropped in a pass that carried injected input, while the drag session holds them: every pass
    /// until the session lets them go, the one that delivers them included, is confined to the automation roots as well
    /// ([`Self::ui`]).
    confined_drop: Option<Arc<craft::ui::runtime::drag::OsFiles>>,
    /// The agents link while “Let AI agents use this window” or, with the `AI-MCP` flag, the
    /// ArtCraft Launcher's switch may let agents in ([`Self::with_agents`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) agents: Option<Box<agents::Agents>>,
    /// The Apple events other programs sent and those not answered yet ([`Self::with_apple_events`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) apple_events: apple_events::AppleEvents,
    /// The plug-in install the approval dialog asks about, kept out of the dialog's fields, which
    /// `ui.dialog.set` writes.
    pub(crate) pending_plugin_install: Option<dialogs::plugin::PendingInstall>,
    /// The file File › Open read that waits for the answer to its profile question
    /// ([`dialogs::profile_mismatch`]), kept out of the dialog's fields. Boxed: it holds a whole
    /// document, and this struct can lie on the stack.
    pub(crate) pending_profile_open: Option<Box<dialogs::profile_mismatch::PendingOpen>>,
    /// Files File › Open read while another one's profile question was open, each asking its own
    /// question in turn.
    pub(crate) queued_profile_opens: std::collections::VecDeque<Box<dialogs::profile_mismatch::PendingOpen>>,
    /// The files File › Open asks import options for: the one asked about and those that wait for
    /// its dialog to close. Kept out of [`UiState`], which the preferences saver copies: it holds
    /// whole files.
    pub(crate) import_opens: dialogs::import_opens::ImportOpens,
    /// The pen end the canvas saw last and the tool its eraser end stands in for
    /// ([`stylus::sync_eraser_tool`]).
    pub(crate) pen_end: stylus::PenEnd,
    /// The window pass whose [`Self::tick`] ran last: work started in that pass, before its end, waits for the next.
    pub(crate) ticked_pass: Option<u64>,
    /// The number of font folder warnings reported in this window.
    #[cfg(not(target_arch = "wasm32"))]
    font_folder_warnings_shown: usize,
    /// A test's clock for [`Self::tick`] and the progress window's delay, replacing the monotonic
    /// clock so idle scheduling can be driven one simulated frame at a time (production always
    /// leaves this `None`).
    #[cfg(any(test, feature = "testing"))]
    #[doc(hidden)]
    pub now_override: Option<f64>,
    /// The instant `now_override`'s zero stands for, so [`Self::instant`] reads the same test clock
    /// as an [`craft::ui::runtime::motion::Instant`].
    #[cfg(any(test, feature = "testing"))]
    #[doc(hidden)]
    pub clock_origin: craft::ui::runtime::motion::Instant,
    /// An error the next tool choice returns before the engine sees it ([`Self::try_select_tool`]),
    /// so tests can drive a failed switch (production has no such field).
    #[cfg(any(test, feature = "testing"))]
    #[doc(hidden)]
    pub fail_next_tool_choice: Option<String>,
    /// The single-key tool shortcuts held down, the last held last, and the tool each goes back to
    /// when it is let go ([`shortcuts::HeldTool`]).
    pub(crate) held_tool: Vec<shortcuts::HeldTool>,
    /// The settings that held keys invert, with the value each goes back to ([`shortcuts::switches`]).
    pub(crate) held_switches: shortcuts::switches::HeldSwitches,
}

impl VectorcraftApp {
    /// Whether a layer that takes the keys (a modal dialog, a popup) showed in the last pass, or a
    /// modal dialog opened since: a command or a canvas gesture waits while one does. This includes
    /// job progress, which is a modal layer.
    pub(crate) fn any_dialog_open(&self) -> bool {
        self.dialog_open(OpenFilter::Modal, true, false)
    }

    /// Whether a question or popup is open. Applying a job's result can close its progress window. An icon column's
    /// flyout is not counted: it shows a panel, which asks nothing, and a job its panel started (the Image Trace panel's
    /// Trace) is applied while it stays open (#11147).
    pub(crate) fn asking_dialog_open(&self) -> bool {
        self.dialog_open(OpenFilter::Asks, false, false)
    }

    /// Whether the dialogs about the app's own update ([`updates_ui`]) are open and nothing else is that takes the keys:
    /// no other dialog, no popup above or below them, and no window the dialog host does not hold (Preferences, Keyboard
    /// Shortcuts, What's New, the command palette). A script's palettes and an icon column's flyout are not counted.
    pub(crate) fn only_update_notice_open(&self) -> bool {
        updates_ui::alone_on_host(self) && !self.open_beside_host()
    }

    /// Whether Cut is open and nothing else is that takes the keys, as [`Self::only_update_notice_open`] counts it. Quit
    /// closes documents under it, and closes Cut itself once no question is left.
    pub(crate) fn only_cut_open(&self) -> bool {
        dialogs::cut::alone_on_host(self) && !self.open_beside_host()
    }

    /// Whether a popup, or a window the dialog host does not hold, is open. An icon column's flyout is not counted.
    fn open_beside_host(&self) -> bool {
        let flyouts = panel_docking::panel_layers(self);
        let popup = |ctx| overlay::open_popups(ctx).iter().any(|(id, _, _)| !flyouts.contains(id));
        let other_window = self.shortcuts_dialog.is_some() || prefs_dialog::is_open(self) || whats_new::is_open(self) || self.ui.palette_open;
        other_window || self.ui_ctx.as_ref().is_some_and(popup)
    }

    /// [`Self::asking_dialog_open`] for a command that automation sends. The dialogs about the app's own update ask nothing
    /// about a document, so they do not stop it while nothing else is open ([`Self::only_update_notice_open`]).
    pub(crate) fn dialog_stops_automation(&self) -> bool {
        self.asking_dialog_open() && !self.only_update_notice_open()
    }

    /// Whether automation acts now and only the dialogs about the app's own update are open, which do not stop it.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn automation_passes_update_notice(&self) -> bool {
        self.automation_is_acting() && self.only_update_notice_open()
    }

    /// Whether a modal layer (job progress included), a popup or a pending app modal has the keys. An icon column's
    /// flyout is not counted: the panel it shows leaves the window's shortcuts to the window, as a docked panel does.
    /// The questions a file asks as it opens (its profile question, its Missing Fonts dialog, a text file's Text Import
    /// Options, the import options of a file that waits for another one's) wait their turn while this is true, so they
    /// open while a panel shows in a flyout (#11411). The startup
    /// recovery offer, a restored document's link questions, a script's dialogs, an action's stop message, a checked
    /// plug-in install and the linked-file checks behind Ask When Modified wait while it is true too. A package written
    /// in the background does not ask to show its folder while it is true, and a Type tool press on type set in fonts
    /// that aren't available starts no edit. A save of another document whose file comparison has answered waits while
    /// it is true.
    pub(crate) fn dialog_has_keys(&self) -> bool {
        self.dialog_open(OpenFilter::Modal, false, false)
    }

    /// A delivered menu-bar command may run before the menu's popup leaves the last-pass overlay stack.
    /// Actual modal layers, pending app modals and other popups still have the keys.
    pub(crate) fn dialog_has_keys_for_menu_pick(&self) -> bool {
        self.dialog_open(OpenFilter::Modal, false, true)
    }

    /// Whether a layer matching the filter, a popup or a pending app modal is open. Without `flyouts`, a popup that a
    /// panel body shows in (an icon column's flyout) is left out. `menu_pick` leaves out the menu bar's own popup family.
    fn dialog_open(&self, filter: OpenFilter, flyouts: bool, menu_pick: bool) -> bool {
        let left_out: &[egui::Id] = if flyouts { &[] } else { panel_docking::panel_layers(self) };
        self.ui_ctx.as_ref().is_some_and(|ctx| layer_open_for(ctx, filter, left_out, menu_pick)) || self.modal_pending()
    }

    /// Whether the dialog host has a modal dialog open, drawn yet or not.
    pub(crate) fn modal_pending(&self) -> bool {
        self.dialogs().is_some_and(|d| d.with(|h| h.shows_modal()))
    }

    /// The background job service: the one the window's host installed, the app's own host (the one
    /// it gives the window) until the window has installed it, or, before the app has a window (unit
    /// tests, the CLI), the platform's default: a worker thread per job, in line on the web.
    pub(crate) fn jobs(&self) -> Arc<dyn craft::host::Jobs> {
        match (&self.ui_ctx, self.ui_ctx.as_ref().and_then(Host::try_of_ctx)) {
            (_, Some(host)) => host.jobs_shared().clone(),
            (Some(_), None) => self.host.jobs_shared().clone(),
            (None, None) => craft::host::default_jobs(),
        }
    }

    /// The host whose file service picks and saves: the one the window's context installed (the
    /// web shell installs its browser file service there only), else the app's own host.
    pub(crate) fn files_host(&self) -> Arc<Host> {
        self.ui_ctx.as_ref().and_then(Host::try_of_ctx).unwrap_or_else(|| self.host.clone())
    }
}

/// Whether the last pass showed a layer matching the filter, or a popup that is not one of `left_out` on top.
pub(crate) fn layer_open(ctx: &egui::Context, filter: OpenFilter, left_out: &[egui::Id]) -> bool {
    layer_open_for(ctx, filter, left_out, false)
}

fn layer_open_for(ctx: &egui::Context, filter: OpenFilter, left_out: &[egui::Id], menu_pick: bool) -> bool {
    // A delivered menu command leaves out the entire menu family, but other popups still own keys.
    if menu_pick {
        return overlay::any_open(ctx, filter)
            || overlay::open_popups(ctx).iter().any(|(id, _, _)| !left_out.contains(id) && !craft::ui::menu::bar::owns_popup(ctx, *id));
    }
    // A modeless layer with a focus scope (the canvas's task bar) takes keys too, and blocks nothing.
    let popup =
        || overlay::top(ctx).and_then(|id| overlay::entry(ctx, id)).is_some_and(|e| e.rank == overlay::Rank::Popup && !left_out.contains(&e.id));
    overlay::any_open(ctx, filter) || popup()
}
