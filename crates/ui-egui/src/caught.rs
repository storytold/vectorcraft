//! What the app does after a panic it caught while it drew the window, so one bug does not take the window away.
//!
//! [`VectorcraftApp::guarded_pass`] draws a pass. When it panics, the open popups close, the keyboard focus and the
//! gestures of the widgets end, and the window is laid out again, in the same frame where egui allows another pass, else
//! in the next frame, which it asks for at once. When the next pass panics too, the part that failed stops: the dialog
//! that was drawing closes as with Cancel, a dock panel or a document's canvas or tiled pane shows the error in its
//! place, and for anything else the window shows only the error. Each has a Try Again button. A panel in an icon
//! column's flyout closes with it, as a popup does, and runs again when its icon opens it. The dialogs over the window
//! still show, so a close asks about unsaved documents.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{BuildHasher as _, BuildHasherDefault, DefaultHasher};
use std::time::Duration;

use craft::behavior::{CancelReason, IconId};
use craft::theme::variant::Tone;
use craft::ui::buttons::IconButton;
use craft::ui::contract::overlay::end_popups;
use craft::ui::contract::{Props as _, Scroll, Show as _, ShowContainer as _};
use craft::ui::dialog::DialogId;
use craft::ui::docking::{DockSizes, GroupAt};
use craft::ui::layout_components::Stack;
use craft::ui::notices::{Notice, NoticeAction, NoticeLayout};
use craft::ui::runtime::env::{WindowKey, WordsOverride, with_env};
use craft::ui::runtime::{drag, edit, focus, frame, overlay};
use craft::ui::shell::AppShell;
use egui::{Context, Ui};
use vectorcraft_engine::guard;

use crate::{VectorcraftApp, application_frame, canvas, chrome, dialogs, doc_windows, file_access, i18n, io, menus, script_palettes};

/// The passes in a row that may panic before the window stops, however many dialogs closed for it.
const MOST_FAILED: u32 = 4;

/// The panics caught while the window drew, and the parts that stopped for them.
#[derive(Default)]
pub(crate) struct Caught {
    /// The hashes of the messages in the log, each of which is there once.
    logged: BTreeSet<u64>,
    /// How many passes panicked with no whole frame between them.
    failed: u32,
    /// The frame of the last of them.
    failed_frame: u64,
    /// The part of the dock whose body runs now: a panel's id. It stays set when that body panics.
    drawing: Option<String>,
    /// The parts of the dock that stopped, by panel id, each with the error it shows.
    parts: BTreeMap<String, String>,
    /// The current document's part while an error shows in place of its canvas, once its tool's work ended for it. None
    /// while that work waits for an edit the tool computes.
    behind: Option<String>,
    /// The scripts' palettes closed because they panicked, by palette id, each with how many times its script had shown
    /// it then: it stays closed until the script shows it anew ([`crate::script_palettes::show`]).
    pub(crate) closed: BTreeMap<u64, u64>,
    /// The error the window shows in place of everything in it, while the whole window is stopped.
    window: Option<String>,
    /// What panics in each pass, and the document window it does so for ([`Self::fail`]).
    #[cfg(test)]
    pub(crate) failing: Option<(&'static str, crate::doc_windows::Win)>,
}

impl Caught {
    /// Whether the body of the dock's part `id` shows its error.
    pub(crate) fn stopped(&self, id: &str) -> bool {
        self.parts.contains_key(id)
    }

    /// Panics when a test asked `what` to for the document window `win`.
    #[cfg(test)]
    pub(crate) fn fail(&self, what: &'static str, win: crate::doc_windows::Win) {
        assert!(self.failing != Some((what, win)), "the document failed");
    }
}

/// The error the status bar and a stopped part show for the panic `msg`, in English.
fn error_text(msg: &str) -> String {
    format!("Internal error: {msg} (please report this bug)")
}

impl VectorcraftApp {
    /// One pass of the window with `draw`, or with its error while the window is stopped. The guard confines a pass that
    /// carries injected input to the automation roots, and a panic becomes an error message.
    pub(crate) fn guarded_pass(&mut self, ui: &mut Ui, draw: impl FnOnce(&mut Self, &mut Ui)) {
        let ctx = ui.ctx().clone();
        self.caught.drawing = None;
        let confined = self.automation_scope(&ctx);
        let pass = || match self.caught.window.clone() {
            Some(error) => stopped_window(self, ui, &error),
            None => draw(self, ui),
        };
        match file_access::confine(confined.as_ref(), || guard::catch_panic_unlogged(pass)) {
            // What only a frame's first pass runs panics again in the next frame, however whole this frame's next pass is.
            // A pass that egui discards is followed by another in its frame, which may still panic.
            Ok(()) => {
                if self.caught.failed_frame != ctx.cumulative_frame_nr() && !ctx.will_discard() {
                    self.caught.failed = 0;
                }
                self.end_work_behind_an_error(&ctx);
            }
            Err(msg) => self.recover_pass(&ctx, &msg),
        }
    }

    /// Ends the tool's work once when the current document comes to a part that stopped before it, such as a floating
    /// window that docks again, or when an edit that held the work up is applied. What a client then does on the
    /// document with one call stays for its next call.
    fn end_work_behind_an_error(&mut self, ctx: &Context) {
        let behind = self.part_behind_an_error();
        if behind.is_some() {
            // The error shows in place of the canvas's bars too: none has a place again until the canvas draws.
            self.canvas.bars = Default::default();
        }
        if behind == self.caught.behind {
            return;
        }
        if behind.is_some() && self.session.tool_editing() {
            // No canvas checks on the edit the tool computes on another thread, or makes the input held for it.
            ctx.request_repaint_after(Duration::from_millis(16));
            let polled = guard::catch_panic_unlogged(|| {
                let r = self.session.tool_poll(self.view_info(), false);
                canvas::apply_requests(self, r);
            });
            if let Err(msg) = &polled {
                self.caught_panic(msg);
            }
            if self.session.tool_editing() {
                // An edit whose check panicked is not checked on again: it would panic in each pass.
                if polled.is_err() {
                    self.caught.behind = behind;
                }
                return;
            }
        }
        let ends = behind.is_some() && (canvas::busy_tool(self) || self.session.tool_holds_loaded_text() || self.session.pointer_held());
        self.caught.behind = behind;
        if ends {
            self.end_canvas_work();
            // A save that waited for the work, and other views of the document, go on in the next frame.
            ctx.request_repaint();
        }
    }

    /// The current document's part, while the window or a part that stopped shows its error in place of the document's
    /// canvas.
    fn part_behind_an_error(&self) -> Option<String> {
        if (self.caught.parts.is_empty() && !self.window_stopped()) || !doc_windows::current_stopped(self) {
            return None;
        }
        doc_windows::current(self).map(|w| doc_windows::window_part(self, w))
    }

    /// Whether the window is stopped: it shows the error in place of the document and the panels.
    pub(crate) fn window_stopped(&self) -> bool {
        self.caught.window.is_some()
    }

    /// Stops the window, as errors in a row do.
    #[cfg(test)]
    pub(crate) fn stop_window(&mut self, msg: &str) {
        self.caught.window = Some(error_text(msg));
    }

    /// Shows the caught panic `msg` in the status bar, and logs it the first time. In this crate's tests it fails a test
    /// that does not expect it.
    pub(crate) fn caught_panic(&mut self, msg: &str) {
        self.session.set_replaying(false);
        self.status(error_text(msg));
        if self.caught.logged.insert(BuildHasherDefault::<DefaultHasher>::default().hash_one(msg)) {
            guard::log_caught(msg);
        }
        #[cfg(any(test, feature = "testing"))]
        if crate::under_test() {
            crate::testing::note_caught_panic(msg);
        }
    }

    /// After a pass that panicked with `msg`: nothing it left open or held reaches the next pass, which draws the whole
    /// window. From the second such pass the part that failed stops.
    fn recover_pass(&mut self, ctx: &Context, msg: &str) {
        self.caught_panic(msg);
        if self.window_stopped() && !self.cancel_failing_dialog(ctx) {
            // The window that shows only the error has nothing left to stop, and another pass would panic as this one did.
            return;
        }
        self.caught.failed += 1;
        self.caught.failed_frame = ctx.cumulative_frame_nr();
        let drawing = self.caught.drawing.take();
        end_popups(ctx);
        // An icon column opens the flyout of its panel again while this still names it.
        self.ui.open_panel = None;
        self.ui.palette_open = false;
        self.ui.tools_drawer = false;
        focus::release_keyboard(ctx);
        edit::cancel_all(ctx, CancelReason::Removed);
        drag::cancel(ctx, CancelReason::Removed);
        if self.caught.failed > 1 && !self.window_stopped() {
            self.stop_failing_part(ctx, drawing, msg);
        }
        frame::discard_pass(ctx, "a caught panic");
        ctx.request_repaint();
    }

    /// Stops what panicked with `msg`: the dialog that was drawing, else `drawing`, the dock's part that was, else the
    /// whole window.
    fn stop_failing_part(&mut self, ctx: &Context, drawing: Option<String>, msg: &str) {
        if self.caught.failed <= MOST_FAILED && self.cancel_failing_dialog(ctx) {
            return;
        }
        let error = error_text(msg);
        match drawing.filter(|id| !self.caught.stopped(id)) {
            Some(id) => {
                self.caught.parts.insert(id, error);
            }
            None => self.caught.window = Some(error),
        }
        self.end_canvas_work();
        self.caught.failed = 0;
    }

    /// Closes the dialog that was drawing when the pass panicked, as its Cancel does: whether there was one.
    fn cancel_failing_dialog(&mut self, ctx: &Context) -> bool {
        overlay::running_dialog(ctx).is_some_and(|id| self.close_failed_dialog(ctx, id))
    }

    /// Closes the open dialog `id`, which panicked, as its Cancel does: whether it was open. A script's palette stays
    /// closed until its script shows it anew.
    pub(crate) fn close_failed_dialog(&mut self, ctx: &Context, id: DialogId) -> bool {
        let Some(dialogs) = self.dialogs() else { return false };
        let palette = dialogs.with(|host| script_palettes::drawn(host, id));
        // A dialog's own cancel can panic as well.
        let closed = guard::catch_panic(|| dialogs.with(|host| host.cancel_by_id(ctx, id))) == Ok(true);
        if closed {
            self.caught.closed.extend(palette);
        }
        closed
    }

    /// Runs the dialogs' pumps. One that panics shows its error and leaves the window as it is. The pumps of the saves
    /// and of the close question run before those of the other dialogs, so a panic in one of those holds up neither.
    pub(crate) fn pump_dialogs(&mut self, ctx: &Context) {
        if let Err(msg) = guard::catch_panic_unlogged(|| dialogs::host::pump(self, ctx)) {
            self.caught_panic(&msg);
        }
    }

    /// Ends the press the canvas gave the tool, and when the current document's canvas stopped, a client's press and what
    /// the tool started between presses: the canvas may not draw again, a save waits for what the tool has open in its
    /// document, and the shortcuts wait for a busy tool. While the tool computes an edit, the work behind an error waits
    /// for it, and a later pass ends it ([`Self::end_work_behind_an_error`]).
    pub(crate) fn end_canvas_work(&mut self) {
        let part = self.part_behind_an_error();
        let ends = part.is_some() && !self.session.tool_editing();
        self.caught.behind = part.filter(|_| ends);
        let ended = guard::catch_panic_unlogged(|| {
            // A client's press sets no grab. It is dropped, since the Pen's Escape keeps the anchor being placed.
            if self.canvas.grab.is_some() || (ends && self.session.pointer_held()) {
                canvas::drop_press(self);
            }
            if ends && (canvas::busy_tool(self) || self.session.tool_holds_loaded_text()) {
                canvas::end_picks(self);
            }
        });
        if let Err(msg) = ended {
            self.caught_panic(&msg);
        }
    }
}

/// The tool rail `id`, measured or shown at `at`: the height `draw` gives, or a button that runs it again while it is
/// stopped, with the error as its tooltip.
pub(crate) fn rail_part(app: &mut VectorcraftApp, ui: &mut Ui, id: &str, at: GroupAt, draw: impl FnOnce(&mut VectorcraftApp, &mut Ui) -> f32) -> f32 {
    let Some(error) = app.caught.parts.get(id).cloned() else {
        let outer = app.caught.drawing.replace(id.to_owned());
        let height = draw(app, ui);
        app.caught.drawing = outer;
        return height;
    };
    match at {
        GroupAt::Measure(_) => {
            let sizes = DockSizes::of_scope(ui);
            sizes.strip + sizes.least
        }
        GroupAt::Show(rect) => {
            let tip = i18n::message(i18n::current(), &error);
            if IconButton::new(IconId::new("warning")).label(tl!("Try Again")).tooltip(tip).show(ui).clicks > 0 {
                app.caught.parts.remove(id);
                ui.ctx().request_repaint();
            }
            rect.height()
        }
    }
}

/// The body of the part `id` of the window, a panel, the canvas or a floating document window: what `draw` shows, or
/// its error while the part is stopped.
pub(crate) fn dock_part(app: &mut VectorcraftApp, ui: &mut Ui, id: &str, draw: impl FnOnce(&mut VectorcraftApp, &mut Ui)) {
    let outer = app.caught.drawing.replace(id.to_owned());
    match app.caught.parts.get(id).cloned() {
        Some(error) => {
            if error_notice(ui, &error, tl!("This part of the window has stopped")) {
                app.caught.parts.remove(id);
                ui.ctx().request_repaint();
            }
        }
        None => draw(app, ui),
    }
    app.caught.drawing = outer;
}

/// More of the part `id`, over its body ([`dock_part`]): what `draw` shows, or nothing while the part is stopped.
pub(crate) fn over_part(app: &mut VectorcraftApp, ui: &mut Ui, id: &str, draw: impl FnOnce(&mut VectorcraftApp, &mut Ui)) {
    if app.caught.stopped(id) {
        return;
    }
    let outer = app.caught.drawing.replace(id.to_owned());
    draw(app, ui);
    app.caught.drawing = outer;
}

/// The window while it is stopped: the title bar with the window's buttons, the status message when it says something
/// newer, the error, and the dialogs over them.
fn stopped_window(app: &mut VectorcraftApp, ui: &mut Ui, error: &str) {
    let ctx = ui.ctx().clone();
    let status = (!app.ui.status.is_empty() && app.ui.status != error).then(|| chrome::status_message(app));
    let title = chrome::window_title(app);
    let words = dialogs::shell_words(app).map(WordsOverride::Overlay);
    let mut again = false;
    menus::native::run(app, &ctx);
    with_env(
        ui,
        |env| env.words = words,
        |ui| {
            AppShell::new(WindowKey::main())
                .title_bar_if(true, |_| None, |ui, _, _| chrome::plain_bar(ui))
                .window_title(title)
                .body(|ui, _, app| {
                    application_frame::fill_window(app, ui);
                    if let Some(status) = &status {
                        Notice::new(Tone::Info, status.clone()).layout(NoticeLayout::Bar).show(ui);
                    }
                    again |= error_notice(ui, error, tl!("The window has stopped. Your documents are still open."));
                })
                .show(ui, app);
        },
    );
    if again {
        app.caught.window = None;
        application_frame::reopen_documents(app);
        ctx.request_repaint();
    }
    app.pump_dialogs(&ctx);
    app.poll_held();
    io::save::after_ui(app, &ctx);
    if !ctx.will_discard() {
        app.issue_captures(&ctx);
    }
}

/// `error` under `title`, with a Try Again button, scrolling where the room is short: whether the button was pressed.
fn error_notice(ui: &mut Ui, error: &str, title: &'static str) -> bool {
    let mut again = false;
    Stack::new().id_salt("caught-error").fill().scroll(Scroll::vertical()).show(ui, |ui, _| {
        let shown = Notice::new(Tone::Bad, i18n::message(i18n::current(), error))
            .title(title)
            .layout(NoticeLayout::Centred)
            .action(NoticeAction::new(tl!("Try Again")))
            .show(ui);
        again |= shown.action.is_some();
    });
    again
}

#[cfg(test)]
mod tests;
