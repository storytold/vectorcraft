//! The app's access to its window's dialog host, and the once-per-frame pump that serves every dialog
//! module and every held dialog.

use craft::ui::dialog::DialogId;
use craft::ui::shell::WindowDialogs;
use serde_json::Value;
use vectorcraft_ui_dialogs::host::context_tag;
pub(crate) use vectorcraft_ui_dialogs::host::{PreviewsOn, open_held, open_held_with, window_dialogs};

use crate::VectorcraftApp;

/// The most dialogs waiting for an answer at once.
pub(crate) const MAX_WAITING: usize = 16;

/// What the app told the user for a dialog while it waited, as (dialog key, message) pairs, at most
/// [`MAX_WAITING`] of them.
#[derive(Default)]
pub(crate) struct Told(pub Vec<(String, String)>);

impl VectorcraftApp {
    /// The dialog host of the window, `None` before the first frame gave the app its context.
    pub(crate) fn dialogs(&self) -> Option<WindowDialogs> {
        self.ui_ctx.as_ref().map(window_dialogs)
    }

    /// What dialog `id` shows when the app refuses its OK: the reason `why`, which is in English, in the interface
    /// language. A control request that waits for this OK is answered with `why` itself.
    pub(crate) fn refusal(&mut self, id: DialogId, why: String) -> String {
        let shown = crate::i18n::reason(&why);
        if let Some(open) = self.dialogs().and_then(|host| host.with(|h| h.open_serial(id))) {
            for confirm in self.held_confirms.iter_mut().filter(|confirm| confirm.confirms((id, open))) {
                confirm.refused(&shown, &why);
            }
        }
        shown
    }
}

/// What a held dialog's open adds to [`open_held_with`].
pub(crate) type HeldOptions = vectorcraft_ui_dialogs::host::HeldOptions<VectorcraftApp>;

/// Rolls back what a held dialog did, when it is cancelled.
pub(crate) type Cancel = vectorcraft_ui_dialogs::host::Cancel<VectorcraftApp>;

/// What a held dialog's OK runs with its answer; an `Err` keeps the dialog open with the reason under its rows.
pub(crate) type HeldOk<A> = vectorcraft_ui_dialogs::host::HeldOk<A, VectorcraftApp>;

type Record = vectorcraft_ui_dialogs::host::Record<VectorcraftApp>;

/// The held dialogs of the app: one record each, served by [`pump`].
#[derive(Default)]
pub(crate) struct Held(Vec<Record>);

impl Held {
    pub(super) fn reopened(&self, id: DialogId) -> bool {
        self.0.iter().any(|record| record.id == id)
    }

    pub(super) fn hold(&mut self, record: Record) {
        // A host key can be reopened before the previous result has been pumped.
        self.0.retain(|kept| kept.id != record.id);
        self.0.push(record);
    }
}

/// Cancels the held dialogs opened in another egui context than the app's current one, so every record left is
/// served by the current window's host. Each context has its own host, which numbers its openings from the start: a
/// record of the old host is never answered, and its serial can match an opening of the same key in the new one.
pub(super) fn retire_other_contexts(app: &mut VectorcraftApp) {
    let current = app.ui_ctx.as_ref().map(context_tag);
    let (retired, kept): (Vec<Record>, Vec<Record>) = std::mem::take(&mut app.held.0).into_iter().partition(|record| Some(record.context) != current);
    app.held.0 = kept;
    for mut record in retired {
        if let Some(cancel) = record.cancel.take() {
            cancel(app);
        }
    }
}

/// The canvas of the window that shows the active document, for a dialog that previews on it.
pub(crate) fn preview_canvas(app: &VectorcraftApp) -> Option<egui::Id> {
    crate::doc_windows::current(app).map(crate::canvas::canvas_id)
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
    super::tool_options::sync(app);
    if let Some(can) = crate::prefs_dialog::can_reset_options(app) {
        return can;
    }
    let (Some(host), Some(top)) = (app.dialogs(), reset_target(app)) else { return false };
    host.with(|h| h.can_reset_by_id(top))
}

/// `ui.dialogReset`: resets the options dialog open over Preferences, otherwise the top dialog.
pub(crate) fn reset_top(app: &mut VectorcraftApp) -> Result<Value, String> {
    super::tool_options::sync(app);
    let Some(ctx) = app.ui_ctx.clone() else { return Err("no dialog open".into()) };
    let reset = match crate::prefs_dialog::reset_options(app, &ctx) {
        Some(reset) => reset,
        None => {
            let (Some(host), Some(top)) = (app.dialogs(), reset_target(app)) else { return Err("no dialog open".into()) };
            host.with(|h| h.reset_by_id(&ctx, top))
        }
    };
    if reset { Ok(Value::Null) } else { Err("the dialog has no Reset".into()) }
}

/// Pushes the app's facts into the dialogs that convert against them (Create Object Mosaic against the selected
/// image, Width Point Edit against the selected stroke, Transform Each against the canvas), follow a preference (the
/// tools' dialogs) or check a name against a list (the preset managers), and loads the tool settings of a machine chosen
/// in Cut.
pub(crate) fn sync(app: &mut VectorcraftApp) {
    super::tracing_presets::sync(app);
    super::preset_manager::sync(app);
    super::perspective_presets::sync(app);
    super::object_mosaic::sync(app);
    super::width_point::sync(app);
    super::transform_each::sync(app);
    super::cut::sync(app);
    super::tool_options::sync(app);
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
        // Before the close that waits for a save: the OK of a question starts that save again.
        super::confirm::pump,
        crate::unsaved::pump,
        crate::closed_docs::pump,
        super::safe_mode::pump,
        crate::updates_ui::pump,
        super::profile_mismatch::pump,
        crate::recovery::pump,
        super::missing_links::pump,
        super::find_links::pump,
    );
    crate::kept_fonts::pump(app, ctx);
    super::added_fonts::pump(app, ctx);
    super::missing_fonts::open_next(app);
    super::missing_fonts::follow_notice(app);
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
        super::repeater_options::pump,
        super::print::pump,
        super::javascript_files::pump,
        super::script_check::pump,
        super::object_dialogs::pump,
        super::tool_options::pump,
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
        super::mojikumi_sets::pump,
        super::composite_fonts::pump,
        super::compare_fonts::pump,
        #[cfg(not(target_arch = "wasm32"))]
        crate::panels::fonts::sources::pump,
        crate::font_studio::add_art::pump,
        crate::canvas::font_comparison::pump,
        super::bullets_numbering::pump,
        super::find_replace::pump,
        super::check_spelling::pump,
        super::custom_dictionary::pump,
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
        // After every answer a file's questions wait for.
        crate::closed_docs::forget_canceled,
    );
    // A drain's `ok` may open held dialogs: those join the records that stay.
    let mut kept = Vec::new();
    for mut record in std::mem::take(&mut app.held.0) {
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
    kept.append(&mut app.held.0);
    app.held.0 = kept;
    crate::file_asks::settle_picked(app);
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
}
