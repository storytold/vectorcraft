//! Window › Application Frame and Window › Application Bar, on macOS.
//!
//! With the Application Frame off, the main window lies over the desktop and shows only the bars and
//! the docked panels at the edges of the screen. The room between them ([`PointerArea`]) shows what
//! is behind the window and takes no clicks. Every document is in a floating window of its own
//! ([`crate::doc_windows`]), and with none open the desktop stays free to use. The Application Bar
//! can be hidden while the frame is off.
//!
//! The desktop app makes the window transparent, places it over the screen and lets clicks through.
//! It reports how far it is with [`VectorcraftApp::follow_frame`].

use craft::ui::runtime::env::Env;
use craft::ui::runtime::overlay::{self, OpenFilter};
use craft::ui::runtime::windows::WindowHost;
use craft::ui::shell::{EDGE_REVEAL_STRIP, ScreenMode, chrome_state};
use craft::ui::style::StyleCx;
use egui::{Order, Pos2, Rect, Shape, Vec2, vec2};
use serde_json::{Value, json};

use crate::VectorcraftApp;
use crate::menus::opt_bool;

/// Window › Application Frame.
pub(crate) const FRAME: &str = "window.applicationFrame";
/// Window › Application Bar.
pub(crate) const BAR: &str = "window.applicationBar";

/// How far the desktop app is with taking the main window's frame away.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// The main window is an ordinary window that holds the documents.
    #[default]
    Framed,
    /// The main window draws as it does with the frame off, still at its own place.
    Leaving,
    /// The main window lies over the screen, and the documents are in windows of their own.
    Off,
}

/// What the main window keeps while the Application Frame is off. None of it is saved: the choice is
/// [`crate::state::UiState::application_frame`].
#[derive(Default)]
pub(crate) struct FrameState {
    /// The host can take the main window's frame away.
    supported: bool,
    phase: Phase,
    /// The window was asked to leave full screen and has not yet.
    asked_out: bool,
    /// The windows ([`crate::doc_windows`]) that were under the tabs, or opened, while the frame was
    /// off. They go back under the tabs with the frame.
    floated: Vec<(u64, u32)>,
    /// Those windows while a full-screen mode shows their documents in the main window.
    shelved: Vec<crate::doc_windows::Shelved>,
    /// The numbers of the windows that opened while Home covers them and have not had the keys yet.
    under_home: Vec<u32>,
    pointer: PointerArea,
}

impl FrameState {
    /// The windows a full-screen mode keeps for its end.
    pub(crate) fn shelved_windows(&mut self) -> impl Iterator<Item = &mut crate::doc_windows::DocWindow> {
        self.shelved.iter_mut().map(|shelved| &mut shelved.window)
    }
}

/// Where the main window shows something the pointer can reach while the Application Frame is off, in
/// the main window's points, as its last pass drew it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PointerArea {
    /// The room between the bars and the docked panels; `None` while the window fills it (Home).
    hole: Option<Rect>,
    /// What shows over that room: menus, popups, dialogs and panels floating inside the window.
    over: Vec<Rect>,
}

impl PointerArea {
    /// Whether the main window takes the pointer at `at`; elsewhere it goes to what is behind the
    /// window.
    pub fn takes(&self, at: Pos2) -> bool {
        self.hole.is_none_or(|hole| !hole.contains(at)) || self.over.iter().any(|rect| rect.contains(at))
    }

    /// The room between the bars and the docked panels, which shows what is behind the window.
    pub fn middle(&self) -> Option<Rect> {
        self.hole
    }
}

/// A document's OS window, for the host to find among the app's windows.
#[derive(Clone, Debug, PartialEq)]
pub struct DocumentOsWindow {
    /// Its number among the app's document windows, which it keeps through a full-screen mode.
    pub key: u32,
    /// Two documents can have the same title.
    pub title: String,
    /// The window's top left corner, in the main window's points.
    pub at: Pos2,
    /// It shows the current document.
    pub current: bool,
}

/// The part of a document window's title bar that stays between the bars: enough to drag it by.
const TITLE_PART: Vec2 = vec2(crate::doc_windows::MIN_SIZE.x / 2.0, crate::chrome::APP_BAR_HEIGHT);

/// The part of the room between the bars that a window takes after Zoom when its place before is not known.
const PART_OF_ROOM: f32 = 0.75;

/// The place of a document's window as the host last left it, in points of the desktop, which stay the same
/// when UI Scaling changes or the main window moves. The host asks [`DocumentPlace::follow`] where the window
/// goes while the Application Frame is off, so that the bars and the docked panels leave its title bar free
/// and Zoom fills the room between them.
#[derive(Clone, Copy, Debug, Default)]
pub struct DocumentPlace {
    at: Option<Rect>,
    /// Where Zoom put the window, and its place before.
    zoomed: Option<(Rect, Rect)>,
    /// UI Scaling at the last look. The smallest size of a document window changes with it.
    scale: f32,
}

impl DocumentPlace {
    /// Where the window at `now` goes, with `middle` open between the bars ([`PointerArea::middle`]) of an
    /// interface drawn at `scale`. `zoomed` says that the OS zoomed it: it then fills the whole screen, under
    /// the bars too.
    pub fn follow(&mut self, now: Rect, zoomed: bool, middle: Rect, scale: f32) -> Rect {
        if !middle.is_positive() {
            return now;
        }
        let last = self.at;
        let smallest = crate::doc_windows::MIN_SIZE * scale;
        let room = Rect::from_min_size(middle.min, middle.size().max(smallest));
        let stood = |place: Rect| last.is_some_and(|last| same_place(last, place));
        let scaled = std::mem::replace(&mut self.scale, scale) != scale;
        let to = match self.zoomed {
            // The bars or the docked panels changed around a zoomed window.
            Some((filled, before)) if same_place(now, filled) || (scaled && !zoomed && stood(filled)) => {
                self.zoomed = Some((room, before));
                room
            }
            // Zoom, chosen again, gives the window its place back.
            Some((filled, before)) if zoomed && stood(filled) => {
                self.zoomed = None;
                within_reach(before, middle, scale)
            }
            _ if zoomed => {
                let part = || Rect::from_center_size(room.center(), (room.size() * PART_OF_ROOM).max(smallest)).round();
                self.zoomed = Some((room, last.unwrap_or_else(part)));
                room
            }
            _ => {
                self.zoomed = None;
                within_reach(now, middle, scale)
            }
        };
        // Moved by less than a point, the window stays where the OS rounded it to.
        let to = if same_place(now, to) { now } else { to };
        self.at = Some(to);
        to
    }
}

/// Whether `a` and `b` are the same but for the OS's rounding.
fn same_place(a: Rect, b: Rect) -> bool {
    (a.min - b.min).abs().max_elem() < 1.0 && (a.max - b.max).abs().max_elem() < 1.0
}

/// `window` moved as little as it takes for [`TITLE_PART`] of its title bar, at `scale`, to be inside `middle`.
/// Its size stays the user's.
fn within_reach(window: Rect, middle: Rect, scale: f32) -> Rect {
    let part = (TITLE_PART * scale).min(middle.size()).min(window.size());
    // Not `clamp`, which panics when rounding puts the two ends of a small room the wrong way round.
    let left = window.left().min(middle.right() - part.x).max(middle.left() + part.x - window.width());
    let top = window.top().min(middle.bottom() - part.y).max(middle.top());
    Rect::from_min_size(Pos2::new(left, top), window.size())
}

impl VectorcraftApp {
    /// Says that the host can take the main window's frame away, so the Window menu lists Application
    /// Frame and Application Bar.
    pub fn support_frame_off(&mut self) {
        self.frame.supported = true;
    }

    /// Whether the host should take the main window's frame away. A full-screen mode and Presentation
    /// Mode show the document in the main window, so the frame comes back until they end.
    pub fn wants_frame_off(&self) -> bool {
        self.frame.supported && !self.ui.application_frame && self.ui.screen_mode() == ScreenMode::Standard
    }

    /// How far taking the frame away is.
    pub fn frame_phase(&self) -> Phase {
        self.frame.phase
    }

    /// Whether a dialog is open in a window of its own, which the bars and panels must not cover:
    /// Preferences, a file dialog, or Keyboard Shortcuts and any other modal dialog that the main window does
    /// not draw. A dialog the main window draws is in front of the documents with it.
    pub fn frame_gives_way(&self) -> bool {
        let modal = self.shortcuts_dialog.is_some() || self.modal_pending();
        let drawn_here = || self.ui_ctx.as_ref().is_some_and(|ctx| overlay::any_open(ctx, OpenFilter::Modal));
        self.file_dialog_open() || crate::prefs_dialog::is_open(self) || (modal && !drawn_here())
    }

    /// The documents' OS windows, as the last pass drew them.
    pub fn document_windows(&self) -> Vec<DocumentOsWindow> {
        let current = crate::doc_windows::current_key(self);
        let drawn = self.ui.floating.iter().filter(|window| !window.title.is_empty());
        let shown = drawn.map(|window| {
            let current = current == Some((window.uid, window.view));
            DocumentOsWindow { key: window.number, title: window.title.clone(), at: window.place.min, current }
        });
        shown.collect()
    }

    /// Whether the document window `key` ([`DocumentOsWindow::key`]) is open, or opens again when a full-screen
    /// mode ends. The window of a document that has closed does not.
    pub fn keeps_document_window(&self, key: u32) -> bool {
        let shelved = self.frame.shelved.iter().map(|shelved| &shelved.window);
        let open = |window: &crate::doc_windows::DocWindow| crate::doc_windows::find(self, (window.uid, window.view)).is_some();
        self.ui.floating.iter().chain(shelved).any(|window| window.number == key && open(window))
    }

    /// Follows the host at the start of the main window's pass: `fullscreen` while the OS shows the
    /// window in full screen, `over_screen` while the host has it over the screen. Returns whether the
    /// host should have it there once this pass is drawn.
    pub fn follow_frame(&mut self, ctx: &egui::Context, fullscreen: bool, over_screen: bool) -> bool {
        // The host moves the main window over the screen and back; the document windows, which are
        // placed from it, stay where they are.
        let moved = crate::doc_windows::main_window_moved(self, ctx);
        let apart = self.frame.phase != Phase::Framed;
        let shown = self.ui.floating.iter_mut().filter(|_| apart);
        for window in shown.chain(self.frame.shelved_windows()) {
            window.place = window.place.translate(-moved);
        }
        let off = self.wants_frame_off();
        // The host moves no window that is in full screen, so one that went there without its frame
        // leaves it too.
        let leaves_full_screen = fullscreen && (off || self.frame.phase != Phase::Framed);
        if leaves_full_screen && !self.frame.asked_out {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Fullscreen(false));
        }
        self.frame.asked_out = leaves_full_screen;
        let phase = match self.frame.phase {
            Phase::Framed if off && !fullscreen => Phase::Leaving,
            Phase::Leaving if off && over_screen => Phase::Off,
            Phase::Leaving | Phase::Off if !off && !over_screen => Phase::Framed,
            same => same,
        };
        self.set_frame_phase(ctx, phase);
        if self.ui.application_frame {
            self.frame.shelved.clear();
        }
        off && phase != Phase::Framed
    }

    /// The documents go into windows of their own once the main window lies over the screen, and back
    /// under the tabs when it is an ordinary window again. Their windows are kept for the end of a
    /// full-screen mode.
    fn set_frame_phase(&mut self, ctx: &egui::Context, phase: Phase) {
        let was = std::mem::replace(&mut self.frame.phase, phase);
        if was == phase {
            return;
        }
        let see_through = phase != Phase::Framed;
        if see_through != (was != Phase::Framed) {
            WindowHost::of(ctx).set_root_over_desktop(see_through);
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Transparent(see_through));
        }
        if !see_through {
            let floated = std::mem::take(&mut self.frame.floated);
            // The windows of an earlier mode still wait when this one began before they were back.
            let shelved = crate::doc_windows::shelve(self, &floated);
            self.frame.shelved.extend(shelved);
            self.frame.pointer = PointerArea::default();
        }
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }

    /// Where the main window takes the pointer while the Application Frame is off.
    pub fn pointer_area(&self) -> &PointerArea {
        &self.frame.pointer
    }
}

/// View `closed` of document `uid` has closed. Its only view left, numbered `only` until then, is
/// number 1 now ([`crate::doc_windows::close_window`]).
pub(crate) fn view_closed(app: &mut VectorcraftApp, uid: u64, closed: u32, only: Option<u32>) {
    let keep = |document: u64, view: &mut u32| {
        let stays = (document, *view) != (uid, closed);
        if document == uid && Some(*view) == only {
            *view = 1;
        }
        stays
    };
    app.frame.floated.retain_mut(|(document, view)| keep(*document, view));
    app.frame.shelved.retain_mut(|shelved| keep(shelved.window.uid, &mut shelved.window.view));
}

/// Whether the main window draws without its frame: its middle shows what is behind it.
pub(crate) fn see_through(app: &VectorcraftApp) -> bool {
    app.frame.phase != Phase::Framed
}

/// Whether the main window draws its app bar.
pub(crate) fn app_bar_shows(app: &VectorcraftApp) -> bool {
    !see_through(app) || app.ui.application_bar
}

/// The screen mode the main window's shell gets: Standard until the frame is back, since a window over
/// the desktop goes to no full screen.
pub(crate) fn shell_mode(app: &VectorcraftApp) -> ScreenMode {
    if see_through(app) { ScreenMode::Standard } else { app.ui.screen_mode() }
}

/// Where in the main window its shell's body starts, as the shell's last pass left it. The top is below the app bar, or at
/// the top of the window while the shell shows the body only and its bars lie over the body: in Full Screen Mode, and after
/// Tab in Full Screen Mode with Menu Bar. The left edge is the window's, or past the strip at which the panels that
/// Shift+Tab hid show again where the interface runs from right to left.
pub(crate) fn body_start(app: &VectorcraftApp, ui: &egui::Ui) -> Vec2 {
    let (mode, chrome) = (shell_mode(app), chrome_state(ui.ctx(), egui::ViewportId::ROOT));
    let past_strip = mode == ScreenMode::Standard && chrome.panels_hidden && app.ui_direction().is_rtl();
    let below_bar = app_bar_shows(app) && !mode.body_only() && !chrome.hidden;
    vec2(if past_strip { EDGE_REVEAL_STRIP } else { 0.0 }, if below_bar { Env::of(ui).tokens.size.bar.title } else { 0.0 })
}

/// Whether the Window menu lists the two items.
pub(crate) fn listed(app: &VectorcraftApp) -> bool {
    app.frame.supported
}

/// What the Window menu's rows read of the frame.
pub(crate) fn menu_key(app: &VectorcraftApp) -> impl std::hash::Hash {
    (app.frame.supported, documents_apart(app), app.ui.application_frame, app.ui.application_bar)
}

/// Whether the documents are in windows of their own because the frame is off, or about to be.
fn documents_apart(app: &VectorcraftApp) -> bool {
    app.wants_frame_off() || see_through(app)
}

/// Why command `id` can't run because of the Application Frame.
pub(crate) fn off_reason(app: &VectorcraftApp, id: &str) -> Option<&'static str> {
    match id {
        FRAME | BAR if !app.frame.supported => Some("the Application Frame can't be turned off here"),
        BAR if app.ui.application_frame => Some("turn off Application Frame first"),
        "window.arrange.tile" | "window.arrange.consolidateAllWindows" if documents_apart(app) => {
            Some("each document has its own window while Application Frame is off")
        }
        _ => None,
    }
}

/// `window.applicationFrame {on?}` and `window.applicationBar {on?}`: returns the saved setting, which a
/// full-screen mode does not follow. Without `on` they toggle.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, p: &Value) -> Result<Value, String> {
    let on = opt_bool(p, "on")?;
    let shown = if id == FRAME { &mut app.ui.application_frame } else { &mut app.ui.application_bar };
    *shown = on.unwrap_or(!*shown);
    Ok(json!(*shown))
}

/// The document area while the frame is off: no tabs and no canvas.
pub(crate) fn empty_middle(app: &mut VectorcraftApp, ui: &egui::Ui) {
    app.frame.pointer.hole = Some(ui.available_rect_before_wrap());
    app.canvas.panes.drops = None;
    crate::canvas::panes::no_panes(app, ui.ctx());
    crate::canvas::end_released_trace_hold(app, ui.ctx());
    if app.session.active().is_none() {
        crate::canvas::release_document_marks(app, ui);
        crate::type_editing::keep_marked_text(app);
    }
}

/// Moves the documents under the tabs into windows of their own once the main window lies over the screen, so
/// that they open inside the room `ui` has between the bars. Home stays open over them.
pub(crate) fn float_documents(app: &mut VectorcraftApp, ui: &egui::Ui) {
    if app.frame.phase != Phase::Off || app.ui.presenting() {
        return;
    }
    app.canvas.windows.area = Some(ui.available_rect_before_wrap());
    let home = app.ui.home;
    let shelved = std::mem::take(&mut app.frame.shelved);
    let back = crate::doc_windows::unshelve(app, shelved);
    let moved = crate::doc_windows::float_docked(app);
    let opened: Vec<_> = back.into_iter().chain(moved).collect();
    app.ui.home = home;
    if home_covers(app) {
        let windows = app.ui.floating.iter().filter(|window| opened.contains(&(window.uid, window.view)));
        app.frame.under_home.extend(windows.map(|window| window.number));
    } else {
        app.frame.under_home.clear();
    }
    app.frame.floated.extend(opened);
}

/// Readies the documents' windows to open again after passes that drew none of them ([`crate::caught`]): the
/// current one comes to the front, and Home stays open over them.
pub(crate) fn reopen_documents(app: &mut VectorcraftApp) {
    crate::doc_windows::raise_current(app);
    if home_covers(app) {
        app.frame.under_home = app.ui.floating.iter().map(|window| window.number).collect();
    }
}

/// Whether Home covers the document windows, as it does while the frame is off.
pub(crate) fn home_covers(app: &VectorcraftApp) -> bool {
    see_through(app) && crate::menus::home_showing(app)
}

/// Whether document window `number`, which has the keys now, opened under Home and gets them for the first time.
pub(crate) fn opened_under_home(app: &mut VectorcraftApp, number: u32) -> bool {
    let known = app.frame.under_home.len();
    app.frame.under_home.retain(|under| *under != number);
    app.frame.under_home.len() != known
}

/// A place under the docks for [`paint_around`]'s fill, while the frame is off.
pub(crate) fn reserve_around(app: &mut VectorcraftApp, ui: &egui::Ui) -> Option<egui::layers::ShapeIdx> {
    app.frame.pointer.hole = None;
    see_through(app).then(|| ui.painter().add(Shape::Noop))
}

/// Fills `body` except the open middle with the window's background, at the place [`reserve_around`]
/// kept: the gaps between the docks show it, as they do in a window.
pub(crate) fn paint_around(app: &VectorcraftApp, ui: &egui::Ui, body: Rect, at: egui::layers::ShapeIdx) {
    let env = Env::of(ui);
    let fill = StyleCx::of_env(ui.ctx(), &env).color(env.tokens.color.surface.background).egui();
    let parts = around(body, app.frame.pointer.hole).into_iter().map(|part| Shape::rect_filled(part, 0.0, fill));
    ui.painter().set(at, Shape::Vec(parts.collect()));
}

/// Fills the window's body `ui` and takes the pointer in all of it, for a pass that draws neither docks nor
/// document windows ([`crate::caught`]), so no document has an OS window after it.
pub(crate) fn fill_window(app: &mut VectorcraftApp, ui: &egui::Ui) {
    for window in &mut app.ui.floating {
        window.title.clear();
    }
    if let Some(at) = reserve_around(app, ui) {
        paint_around(app, ui, ui.max_rect(), at);
    }
}

/// `body` without `hole`, as rectangles that do not overlap.
fn around(body: Rect, hole: Option<Rect>) -> Vec<Rect> {
    let Some(hole) = hole.map(|hole| hole.intersect(body)).filter(Rect::is_positive) else { return vec![body] };
    let part = |x: egui::Rangef, y: egui::Rangef| Rect::from_x_y_ranges(x, y);
    [
        part(body.x_range(), egui::Rangef::new(body.top(), hole.top())),
        part(body.x_range(), egui::Rangef::new(hole.bottom(), body.bottom())),
        part(egui::Rangef::new(body.left(), hole.left()), hole.y_range()),
        part(egui::Rangef::new(hole.right(), body.right()), hole.y_range()),
    ]
    .into_iter()
    .filter(Rect::is_positive)
    .collect()
}

/// Notes what the pass drew over the open middle, after everything in the main window drew.
pub(crate) fn note_layers(app: &mut VectorcraftApp, ctx: &egui::Context) {
    if !see_through(app) {
        return;
    }
    let shown: Vec<egui::LayerId> = ctx.memory(|memory| memory.areas().visible_layer_ids().into_iter().collect());
    let mut over: Vec<Rect> = shown
        .into_iter()
        .filter(|layer| layer.order != Order::Background)
        .filter_map(|layer| {
            let state = egui::AreaState::load(ctx, layer.id).filter(|state| state.interactable)?;
            let rect = state.rect();
            Some(ctx.layer_transform_to_global(layer).map_or(rect, |to_global| to_global * rect))
        })
        .collect();
    // The pointer at a side of the screen shows the panels that Tab or Shift+Tab hid.
    let chrome = chrome_state(ctx, egui::ViewportId::ROOT);
    if chrome.chrome_hidden || chrome.panels_hidden {
        let window = ctx.content_rect();
        over.push(window.with_max_x(window.left() + EDGE_REVEAL_STRIP));
        over.push(window.with_min_x(window.right() - EDGE_REVEAL_STRIP));
    }
    app.frame.pointer.over = over;
}

#[cfg(test)]
mod tests;
