//! The app's access to its window's dialog host, and the once-per-frame pump that serves every dialog
//! module and every held dialog.

use craft::ui::dialog::{DialogId, DialogResult, HoldsOk};
use craft::ui::patterns::form_dialogs::ParamDialog;
use craft::ui::runtime::env::WindowKey;
use craft::ui::runtime::windows::WindowHost;
use craft::ui::shell::WindowDialogs;
use serde_json::Value;

use crate::VectorcraftApp;
use crate::graphics::context_tag;

/// The most dialogs waiting for an answer at once.
pub(crate) const MAX_WAITING: usize = 16;

/// What the app told the user for a dialog while it waited, as (dialog key, message) pairs, at most
/// [`MAX_WAITING`] of them.
#[derive(Default)]
pub(crate) struct Told(pub Vec<(String, String)>);

/// The main window's dialog host.
pub(crate) fn window_dialogs(ctx: &egui::Context) -> WindowDialogs {
    WindowDialogs::of(ctx, &WindowKey::main())
}

impl VectorcraftApp {
    /// The dialog host of the window, `None` before the first frame gave the app its context.
    pub(crate) fn dialogs(&self) -> Option<WindowDialogs> {
        self.ui_ctx.as_ref().map(window_dialogs)
    }
}

/// What a held dialog's open adds to [`open_held_with`].
#[derive(Default)]
pub(crate) struct HeldOptions {
    /// The dialog this one opens over; it closes with its parent.
    pub parent: Option<DialogId>,
    /// Runs when the dialog is cancelled (a live preview's rollback).
    pub cancel: Option<Cancel>,
}

/// Rolls back what a held dialog did, when it is cancelled.
pub(crate) type Cancel = Box<dyn FnOnce(&mut VectorcraftApp)>;

/// What a held dialog's OK runs with its answer; an `Err` keeps the dialog open with the reason under its rows.
pub(crate) type HeldOk<A> = Box<dyn FnMut(&mut VectorcraftApp, &A) -> Result<(), String>>;

/// Runs one held dialog's pass; `Some(cancelled)` once the dialog is gone.
type Drain = Box<dyn FnMut(&mut VectorcraftApp) -> Option<bool>>;

struct Record {
    id: DialogId,
    /// The egui context whose dialog host shows the dialog ([`context_tag`]).
    context: u64,
    drain: Drain,
    cancel: Option<Cancel>,
}

/// The held dialogs of the app: one record each, served by [`pump`].
#[derive(Default)]
pub(crate) struct Held {
    records: Vec<Record>,
    /// The openings the last pump left on the window's dialog host, scoped to its graphics context,
    /// so the next pump tells which dialogs opened since ([`foreground_new_modal`]).
    seen: Vec<(u64, DialogId, u64)>,
}

impl Held {
    fn reopened(&self, id: DialogId) -> bool {
        self.records.iter().any(|record| record.id == id)
    }
}

/// Cancels the held dialogs opened in another egui context than the app's current one, so every record left is
/// served by the current window's host. Each context has its own host, which numbers its openings from the start: a
/// record of the old host is never answered, and its serial can match an opening of the same key in the new one.
fn retire_other_contexts(app: &mut VectorcraftApp) {
    let current = app.ui_ctx.as_ref().map(context_tag);
    let (retired, kept): (Vec<Record>, Vec<Record>) =
        std::mem::take(&mut app.held.records).into_iter().partition(|record| Some(record.context) != current);
    app.held.records = kept;
    for mut record in retired {
        if let Some(cancel) = record.cancel.take() {
            cancel(app);
        }
    }
}

fn drain<D: HoldsOk>(id: DialogId, serial: u64, mut ok: impl FnMut(&mut VectorcraftApp, &D::Answer) -> Result<(), String> + 'static) -> Drain {
    Box::new(move |app| {
        // Without a window nothing can answer: the dialog counts as cancelled so its rollback runs.
        let Some(host) = app.dialogs() else { return Some(true) };
        match host.with(|h| h.open_serial(id)) {
            None => return host.with(|h| h.take_by_id::<D>(id)).map(|r| matches!(r, DialogResult::Cancel)),
            Some(open) if open != serial => return Some(false),
            Some(_) => {}
        }
        if let Some(answer) = host.with(|h| h.get_mut_by_id::<D>(id).and_then(D::take_ok)) {
            // The host's lock is released while `ok` runs: it may open dialogs.
            let verdict = ok(app, &answer).map_err(Into::into);
            // A callback can reopen the same key. Its old verdict cannot answer that opening.
            if app.held.reopened(id) {
                return Some(false);
            }
            host.with(|h| {
                if h.open_serial(id) == Some(serial)
                    && let Some(d) = h.get_mut_by_id::<D>(id)
                {
                    d.answer_ok(verdict);
                }
            });
        }
        // A replace-by-open can leave the retired opening's Cancel under the same dialog ID.
        // A live opening has no final result for this record yet.
        None
    })
}

/// Opens `dialog` holding its OK: OK runs `ok`, and an `Err` keeps the dialog open with the reason under its
/// rows. `None` without a window.
pub(crate) fn open_held<D: HoldsOk>(
    app: &mut VectorcraftApp,
    dialog: D,
    ok: impl FnMut(&mut VectorcraftApp, &D::Answer) -> Result<(), String> + 'static,
) -> Option<DialogId> {
    open_held_with(app, dialog, ok, HeldOptions::default())
}

/// [`open_held`] with a parent and a cancel hook.
pub(crate) fn open_held_with<D: HoldsOk>(
    app: &mut VectorcraftApp,
    dialog: D,
    ok: impl FnMut(&mut VectorcraftApp, &D::Answer) -> Result<(), String> + 'static,
    options: HeldOptions,
) -> Option<DialogId> {
    retire_other_contexts(app);
    let ctx = app.ui_ctx.clone()?;
    let host = window_dialogs(&ctx);
    let dialog = dialog.held_ok();
    let (id, serial) = host.with(|h| {
        let id = match options.parent {
            Some(parent) => h.open_child(dialog, parent),
            None => h.open(dialog),
        };
        h.open_serial(id).map(|serial| (id, serial))
    })?;
    // A host key can be reopened before the previous result has been pumped.
    app.held.records.retain(|record| record.id != id);
    app.held.records.push(Record { id, context: context_tag(&ctx), drain: drain::<D>(id, serial, ok), cancel: options.cancel });
    Some(id)
}

/// The canvas of the window that shows the active document, for a dialog that previews on it.
pub(crate) fn preview_canvas(app: &VectorcraftApp) -> Option<egui::Id> {
    crate::doc_windows::current(app).map(crate::canvas::canvas_id)
}

/// A parameter dialog's Preview box over a document canvas.
pub(crate) trait PreviewsOn {
    /// Shows the Preview box when `on`, and then registers `canvas` (from [`preview_canvas`]): the modal layer leaves
    /// that canvas open to the wheel, which still moves the view.
    fn previews_on(self, on: bool, canvas: Option<egui::Id>) -> Self;
}

impl PreviewsOn for ParamDialog<'_> {
    fn previews_on(self, on: bool, canvas: Option<egui::Id>) -> Self {
        let dialog = self.previews(on);
        match canvas.filter(|_| on) {
            Some(canvas) => dialog.canvas(canvas),
            None => dialog,
        }
    }
}

/// The dialog on top of the stack.
pub(crate) fn top_dialog(app: &VectorcraftApp) -> Option<DialogId> {
    // `open_dialogs` lists in opening order, the top one last.
    app.dialogs()?.with(|h| h.open_dialogs().last().map(|d| d.id))
}

/// The top dialog Reset acts on: the top one that is still open to automation, past a dialog whose held OK the app
/// accepted, which closes at the next pass.
fn reset_target(app: &VectorcraftApp) -> Option<DialogId> {
    app.dialogs()?.with(|h| craft::automation::dialogs::open_ids(h).last().copied())
}

/// Whether the top dialog has a Reset to run.
pub(crate) fn can_reset_top(app: &VectorcraftApp) -> bool {
    let (Some(host), Some(top)) = (app.dialogs(), reset_target(app)) else { return false };
    host.with(|h| h.can_reset_by_id(top))
}

/// `ui.dialogReset`: resets the top dialog.
pub(crate) fn reset_top(app: &mut VectorcraftApp) -> Result<Value, String> {
    let (Some(host), Some(ctx), Some(top)) = (app.dialogs(), app.ui_ctx.clone(), reset_target(app)) else {
        return Err("no dialog open".into());
    };
    if host.with(|h| h.reset_by_id(&ctx, top)) { Ok(Value::Null) } else { Err("the dialog has no Reset".into()) }
}

/// Pushes the app's facts into the dialogs that convert against them (Create Object Mosaic against the selected
/// image, Width Point Edit against the selected stroke, Transform Each against the canvas), and loads the tool settings
/// of a machine chosen in Cut.
pub(crate) fn sync(app: &mut VectorcraftApp) {
    super::object_mosaic::sync(app);
    super::width_point::sync(app);
    super::transform_each::sync(app);
    super::cut::sync(app);
}

macro_rules! pumps {
    ($app:ident, $ctx:ident; $($(#[$attr:meta])* $path:path),+ $(,)?) => { $( $(#[$attr])* $path($app, $ctx); )+ };
}

/// Runs once per frame after the shell pass: every dialog module's pump, then the held dialogs. The work of a dialog
/// that a control request answered runs as that request ([`VectorcraftApp::with_dialog_origin`]).
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    app.with_dialog_origin(|app| pump_dialogs(app, ctx));
}

fn pump_dialogs(app: &mut VectorcraftApp, ctx: &egui::Context) {
    // The dialog modules see the rollbacks of the dialogs a replaced graphics context took with it.
    retire_other_contexts(app);
    sync(app);
    pumps!(app, ctx;
        crate::file_asks::pump,
        crate::io::save::pump,
        crate::unsaved::pump,
        super::safe_mode::pump,
        crate::updates_ui::pump,
        super::profile_mismatch::pump,
        crate::recovery::pump,
        super::missing_links::pump,
        super::find_links::pump,
    );
    super::missing_fonts::open_next(app);
    super::import_opens::open_next(app);
    pumps!(app, ctx;
        super::dxf_import::pump,
        super::import_pdf::pump,
        crate::place::pump,
        super::new_document::pump,
        super::document_setup::pump,
        super::file_info::pump,
        super::package::pump,
        super::layer_options::pump,
        super::artboard_options::pump,
        super::rearrange_artboards::pump,
        super::navigator_panel_options::pump,
        super::effect::pump,
        super::halftone::pump,
        super::envelope::pump,
        super::effect_gallery::pump,
        super::three_d::pump,
        super::svg_filter::pump,
        super::export_host::pump,
        super::cut::pump,
        super::export_for_screens::pump,
        super::save_for_web::pump,
        super::save_pdf::pump,
        super::flatten::pump,
        super::preset_manager::pump,
        super::repeater_style::pump,
        super::print::pump,
        super::javascript_files::pump,
        super::script_check::pump,
        super::object_dialogs::pump,
        super::tracing_presets::pump,
        super::plugin::pump,
        #[cfg(not(target_arch = "wasm32"))]
        super::plugin_archive::pump,
        crate::addons::dialogs::pump,
        super::char_style_options::pump,
        super::para_style_options::pump,
        super::new_text_style::pump,
        super::justification::pump,
        super::warichu::pump,
        super::kinsoku_sets::pump,
        super::composite_fonts::pump,
        super::compare_fonts::pump,
        crate::canvas::font_comparison::pump,
        super::bullets_numbering::pump,
        super::find_replace::pump,
        super::check_spelling::pump,
        super::custom_dictionary::pump,
        super::confirm::pump,
        super::confirm::pump_missing_font,
        super::actions::pump,
        super::script_run::pump,
        super::color_picker::pump,
        super::proof_setup::pump,
        super::recolor::pump,
        super::saturate::pump,
        super::color_balance::pump,
        super::gradient_stop::pump,
        super::swatch_options::pump,
        super::new_swatch::pump,
        super::brush_options::pump,
        super::brush_delete::pump,
        super::failed_plugins::pump,
        super::brush_replace_art::pump,
        super::symbol_delete::pump,
        crate::find_font::pump,
        crate::workspaces::pump,
        crate::custom_toolbars::pump,
        super::command::pump,
    );
    // A drain's `ok` may open held dialogs: those join the records that stay.
    let mut kept = Vec::new();
    for mut record in std::mem::take(&mut app.held.records) {
        if app.held.reopened(record.id) {
            continue;
        }
        match (record.drain)(app) {
            None => kept.push(record),
            Some(true) => {
                if let Some(cancel) = record.cancel.take() {
                    cancel(app);
                }
            }
            Some(false) => {}
        }
    }
    kept.retain(|record| !app.held.reopened(record.id));
    kept.append(&mut app.held.records);
    app.held.records = kept;
    foreground_new_modal(app, ctx);
}

/// Sends the main window to the foreground when a modal dialog opened since the last pump while
/// another OS window has the keys (#14021): dialogs show in the main window, so one opened from
/// a floating panel or document window would sit unseen behind it. Only the pump that first sees
/// the opening sends: a dialog that stays open sends nothing more, and one opened from the main
/// window, or with no window focused, needs nothing.
fn foreground_new_modal(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let open: Vec<(u64, DialogId, u64)> = app.ui_ctx.as_ref().map_or_else(Vec::new, |host_ctx| {
        let context = context_tag(host_ctx);
        window_dialogs(host_ctx).with(|h| h.openings().into_iter().map(|opening| (context, opening.id, opening.serial)).collect())
    });
    let fresh = open.iter().any(|opening| !app.held.seen.contains(opening));
    app.held.seen = open;
    if !fresh || !app.dialogs().is_some_and(|host| host.with(|h| h.shows_modal())) {
        return;
    }
    let windows = WindowHost::of(ctx);
    if windows.viewports_available() && windows.key_window() != egui::ViewportId::ROOT {
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
    }
}

#[cfg(test)]
mod opening_tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use craft::ui::dialog::HeldOk;
    use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, ParamDialog};
    use vectorcraft_engine::Session;

    use super::*;

    const KEY: &str = "testHeldOpening";

    fn app() -> (VectorcraftApp, egui::Context) {
        let app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        let ctx = app.ui_ctx.clone().unwrap();
        (app, ctx)
    }

    fn dialog(ctx: &egui::Context) -> HostedParamDialog {
        HostedParamDialog::new(ctx, KEY, DialogFields::new(), |_| ParamDialog::new(KEY, "Test dialog", vec![]))
    }

    #[test]
    fn held_ok_uses_the_replacement_openings_callback() {
        let (mut app, ctx) = app();
        let host = app.dialogs().unwrap();
        let retired = Rc::new(RefCell::new(Vec::new()));
        let before = retired.clone();
        let first = open_held(&mut app, dialog(&ctx), move |_, _| {
            before.borrow_mut().push("old");
            Ok(())
        })
        .unwrap();
        assert!(host.with(|h| h.cancel_by_id(&ctx, first)));

        let answers = retired.clone();
        let fresh = open_held(&mut app, dialog(&ctx), move |_, _| {
            answers.borrow_mut().push("new");
            Ok(())
        })
        .unwrap();
        assert_eq!(first, fresh);
        assert!(!host.with(|h| h.confirm_by_id(&ctx, fresh)));
        assert_eq!(host.with(|h| h.held_state(fresh)), Some(HeldOk::Waiting));
        pump(&mut app, &ctx);
        assert_eq!(*retired.borrow(), ["new"]);
        assert_eq!(host.with(|h| h.held_state(fresh)), Some(HeldOk::Accepted));
    }

    #[test]
    fn pumping_a_replacement_before_ok_keeps_its_callback() {
        let (mut app, ctx) = app();
        let host = app.dialogs().unwrap();
        open_held(&mut app, dialog(&ctx), |_, _| panic!("the retired opening cannot answer")).unwrap();

        let accepted = Rc::new(RefCell::new(Vec::new()));
        let seen = accepted.clone();
        let fresh = open_held(&mut app, dialog(&ctx), move |_, _| {
            seen.borrow_mut().push("new");
            Ok(())
        })
        .unwrap();

        pump(&mut app, &ctx);
        assert!(!host.with(|h| h.confirm_by_id(&ctx, fresh)));
        pump(&mut app, &ctx);
        assert_eq!(*accepted.borrow(), ["new"]);
        assert_eq!(host.with(|h| h.held_state(fresh)), Some(HeldOk::Accepted));
    }

    #[test]
    fn cancelling_a_replacement_runs_only_its_cancel_callback() {
        let (mut app, ctx) = app();
        let host = app.dialogs().unwrap();
        let cancelled = Rc::new(RefCell::new(Vec::new()));
        for flag in ["old", "new"] {
            let log = cancelled.clone();
            open_held_with(
                &mut app,
                dialog(&ctx),
                |_, _| Ok(()),
                HeldOptions { parent: None, cancel: Some(Box::new(move |_| log.borrow_mut().push(flag))) },
            )
            .unwrap();
        }
        assert!(host.with(|h| h.cancel_by_id(&ctx, craft::ui::dialog::dialog_id(KEY))));
        pump(&mut app, &ctx);
        assert_eq!(*cancelled.borrow(), ["new"]);
    }

    #[test]
    fn an_old_verdict_does_not_answer_a_replacement_opened_by_its_callback() {
        let (mut app, ctx) = app();
        let host = app.dialogs().unwrap();
        let replacement_ctx = ctx.clone();
        let id = open_held(&mut app, dialog(&ctx), move |app, _| {
            let id = open_held(app, dialog(&replacement_ctx), |_, _| Ok(())).unwrap();
            let host = app.dialogs().unwrap();
            assert!(!host.with(|h| h.confirm_by_id(&replacement_ctx, id)));
            assert_eq!(host.with(|h| h.held_state(id)), Some(HeldOk::Waiting));
            Err("old verdict".into())
        })
        .unwrap();
        assert!(!host.with(|h| h.confirm_by_id(&ctx, id)));
        pump(&mut app, &ctx);
        assert_eq!(host.with(|h| h.held_state(id)), Some(HeldOk::Waiting));
        pump(&mut app, &ctx);
        assert_eq!(host.with(|h| h.held_state(id)), Some(HeldOk::Accepted));
    }

    /// Opens the test dialog with an OK and a Cancel that write `name` to `log`.
    fn open_logged(app: &mut VectorcraftApp, ctx: &egui::Context, log: &Rc<RefCell<Vec<String>>>, name: &'static str) -> DialogId {
        let (answered, cancelled) = (log.clone(), log.clone());
        open_held_with(
            app,
            dialog(ctx),
            move |_, _| {
                answered.borrow_mut().push(format!("{name} ok"));
                Ok(())
            },
            HeldOptions { parent: None, cancel: Some(Box::new(move |_| cancelled.borrow_mut().push(format!("{name} cancel")))) },
        )
        .unwrap()
    }

    #[test]
    fn a_new_graphics_context_cancels_the_old_contexts_opening() {
        let (mut app, ctx) = app();
        let log = Rc::new(RefCell::new(Vec::new()));
        let first = open_logged(&mut app, &ctx, &log, "old");
        let old_serial = app.dialogs().unwrap().with(|h| h.open_serial(first));

        let fresh = crate::testing::ui_context();
        app.adopt_context(&fresh);
        // The new context's host numbers its openings from the start: the same key gets the old opening's serial.
        let host = app.dialogs().unwrap();
        let id = host.with(|h| h.open(dialog(&fresh).held_ok()));
        assert_eq!((id, host.with(|h| h.open_serial(id))), (first, old_serial));
        assert!(!host.with(|h| h.confirm_by_id(&fresh, id)));
        pump(&mut app, &fresh);
        assert_eq!(*log.borrow(), ["old cancel"], "the old opening's OK answered the new context's dialog");
        pump(&mut app, &fresh);
        assert_eq!(*log.borrow(), ["old cancel"]);
    }

    #[test]
    fn reopening_a_key_in_a_new_graphics_context_cancels_the_old_opening_first() {
        let (mut app, ctx) = app();
        let log = Rc::new(RefCell::new(Vec::new()));
        open_logged(&mut app, &ctx, &log, "old");

        let fresh = crate::testing::ui_context();
        app.adopt_context(&fresh);
        let id = open_logged(&mut app, &fresh, &log, "new");
        assert_eq!(*log.borrow(), ["old cancel"], "the old opening's rollback was dropped");
        let host = app.dialogs().unwrap();
        assert!(!host.with(|h| h.confirm_by_id(&fresh, id)));
        pump(&mut app, &fresh);
        assert_eq!(*log.borrow(), ["old cancel", "new ok"]);
        assert_eq!(host.with(|h| h.held_state(id)), Some(HeldOk::Accepted));
    }

    #[test]
    fn a_replacement_graphics_context_treats_reused_id_and_serial_as_fresh() {
        let (mut app, ctx) = app();
        let first = open_held(&mut app, dialog(&ctx), |_, _| Ok(())).unwrap();
        let old_serial = app.dialogs().unwrap().with(|h| h.open_serial(first)).unwrap();
        pump(&mut app, &ctx);
        assert_eq!(app.held.seen, [(context_tag(&ctx), first, old_serial)]);

        let fresh = crate::testing::ui_context();
        app.adopt_context(&fresh);
        let host = app.dialogs().unwrap();
        let id = host.with(|h| h.open(dialog(&fresh).held_ok()));
        assert_eq!((id, host.with(|h| h.open_serial(id))), (first, Some(old_serial)));
        let opening = (context_tag(&fresh), id, old_serial);
        assert!(!app.held.seen.contains(&opening));
        pump(&mut app, &fresh);
        assert_eq!(app.held.seen, [opening]);
    }
}
