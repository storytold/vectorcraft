//! The add-on dialogs' host side: each is a hosted parameter dialog keyed by its command, whose
//! values reach that command as params. Each previews on the canvas and runs its command at OK as
//! one undo step.

use std::mem;

use craft::ui::dialog::{DialogId, DialogResult, StackDialog};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, ParamDialog};
use egui::Context;
use serde_json::{Value, json};

use crate::VectorcraftApp;
// PLAN: assumed `crate::dialogs::preview::LivePreview` (widgets-w11 owns wg.A20, the module is not given)
use crate::dialogs::preview::LivePreview;

#[cfg(test)]
pub(crate) mod tests;

/// Shows a preview run's answer (or its error) in the dialog.
pub(crate) type Found = fn(&mut HostedParamDialog, Result<&Value, &str>);

/// What one add-on dialog is: the command it answers for and how its values become that command's params.
pub(crate) struct Spec {
    /// The command id: the dialog's key, the command OK or Preview runs, and the `dialog` of the reply.
    pub command: &'static str,
    /// The command's params from the dialog's values.
    pub params: fn(&DialogFields) -> Value,
    /// Receives the answer of each preview run (or its error), to show it in the dialog.
    pub found: Option<Found>,
}

impl Spec {
    fn params(&self, app: &VectorcraftApp, fields: &DialogFields) -> Result<Value, String> {
        let mut params = (self.params)(fields);
        if self.command == "addon.arrange.artboardGuides" {
            super::arrange::resolve_guides_artboard(app, &mut params)?;
        }
        Ok(params)
    }
}

/// The add-on dialog open now and the live preview it drives; one at a time, since a preview owns the document.
#[derive(Default)]
pub(crate) struct AddonDialogs {
    open: Option<Open>,
    preview: LivePreview,
    preview_error: Option<(u64, String)>,
    /// The open Tangent Circle Tool radius dialog.
    pub(crate) tangent_radius: Option<super::pathtools::tangent_circle_radius::Open>,
}

#[derive(Clone, Copy)]
struct Open {
    id: DialogId,
    spec: &'static Spec,
    /// The opening document's uid and revert count: File › Revert keeps the uid but replaces the drawing.
    document: Option<(u64, u64)>,
}

impl Open {
    fn on_document(self, app: &VectorcraftApp) -> bool {
        self.document == active_document(app)
    }

    /// Whether the active document is the opening one, reverted since the dialog opened.
    fn reverted(self, app: &VectorcraftApp) -> bool {
        matches!((self.document, active_document(app)), (Some((uid, reverts)), Some((now, again))) if uid == now && reverts != again)
    }
}

/// The active document's uid and revert count.
fn active_document(app: &VectorcraftApp) -> Option<(u64, u64)> {
    app.session.active().map(|state| (state.uid, state.reverts))
}

/// Closes the open add-on dialog without an answer and rolls its preview back.
pub(crate) fn close_open(app: &mut VectorcraftApp) {
    let Some(open) = app.addon_dialogs.open.take() else { return };
    app.addon_dialogs.preview_error = None;
    let id = open.id;
    if let (Some(host), Some(ctx)) = (app.dialogs(), app.ui_ctx.clone()) {
        host.with(|h| {
            h.cancel_by_id(&ctx, id);
            // The cancel's answer is of no use: the preview is rolled back below.
            let _ = h.take_by_id::<HostedParamDialog>(id);
        });
    }
    let preview = mem::take(&mut app.addon_dialogs.preview);
    if open.on_document(app) {
        preview.cancel(app);
    }
}

/// Opens the dialog `spec` describes over `fields`, built each pass by `build`.
pub(crate) fn open(
    app: &mut VectorcraftApp,
    spec: &'static Spec,
    fields: DialogFields,
    build: impl for<'b> Fn(&'b mut DialogFields) -> ParamDialog<'b> + Send + 'static,
) -> Result<Value, String> {
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let dialog = HostedParamDialog::new(&ctx, spec.command, fields, build);
    let host = app.dialogs().ok_or("no window")?;
    close_open(app);
    let id = dialog.id();
    host.with(|h| h.open(dialog));
    app.addon_dialogs.open = Some(Open { id, spec, document: active_document(app) });
    Ok(json!({ "dialog": spec.command }))
}

/// The dialog the menu item of command `id` opens, with no params; `None` for another command.
pub(crate) fn open_from_menu(app: &mut VectorcraftApp, id: &str) -> Option<Result<Value, String>> {
    use super::{cleanup, color, document, pathtools, select, typetools};
    let open: fn(&mut VectorcraftApp) -> Result<Value, String> = match id {
        cleanup::release::COMMAND => cleanup::release::open,
        document::FLOOD_FILL => document::open_flood_fill,
        pathtools::set_corners::COMMAND => pathtools::set_corners::open,
        pathtools::dashes::COMMAND => pathtools::dashes::open,
        pathtools::COMMON_TANGENTS => pathtools::tangents::open,
        pathtools::tangents::BRIDGE => pathtools::tangents::open_connected,
        pathtools::tangent_circle::COMMAND => pathtools::tangent_circle::open,
        typetools::COMMAND => typetools::open,
        typetools::numbers::COMMAND => typetools::numbers::open,
        color::legend::COMMAND => color::legend::open,
        color::nearest::COMMAND => color::nearest::open,
        color::random_fill::COMMAND => color::random_fill::open,
        select::COMMAND => select::open,
        select::points_only::COMMAND => select::points_only::open,
        _ => return super::arrange::open(app, id),
    };
    Some(open(app))
}

/// Once per frame: runs the preview of the open add-on dialog, commits or cancels it when the dialog has
/// answered, then lets the dialogs that take their own answer do the same. Each takes its dialog by id, never
/// by type: two hosted parameter dialogs would take each other's answers.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &Context) {
    pump_commit(app);
    super::pathtools::tangent_circle_radius::pump(app, ctx);
    super::color::nearest::pump(app, ctx);
    super::select::pump(app, ctx);
    super::select::link_status::pump(app, ctx);
}

fn pump_commit(app: &mut VectorcraftApp) {
    let Some(open) = app.addon_dialogs.open else { return };
    let Some(host) = app.dialogs() else { return };
    let Open { id, spec, .. } = open;
    let on_document = open.on_document(app);
    if !on_document {
        // Switching drawings already ends the old preview. Discard its bookkeeping without touching the other drawing.
        app.addon_dialogs.preview = LivePreview::default();
        app.addon_dialogs.preview_error = None;
    }
    let live = host.with(|h| h.get_mut_by_id::<HostedParamDialog>(id).map(|d| (d.is_previewing(), spec.params(app, d.fields()))));
    if on_document && let Some((previewing, params)) = &live {
        let mut preview = mem::take(&mut app.addon_dialogs.preview);
        let label = vectorcraft_engine::find_command(spec.command).map_or(spec.command, |command| command.label);
        let answer = match params {
            Ok(params) => preview.run(app, *previewing, label, spec.command, params),
            Err(error) => {
                preview.cancel(app);
                preview = LivePreview::default();
                app.status(error.clone());
                Some(Err(error.clone()))
            }
        };
        // Edit Points Only previews a selection, which an outside command (Clear) has to see as shown.
        if spec.command != super::select::points_only::COMMAND {
            preview.keep_outside_edits(app);
        }
        app.addon_dialogs.preview = preview;
        if spec.command == super::select::points_only::COMMAND {
            match &answer {
                Some(Err(_)) => app.addon_dialogs.preview_error = Some((app.ui.status_sets, app.ui.status.clone())),
                Some(Ok(_)) => clear_preview_error(app),
                None => {}
            }
        }
        if let (Some(found), Some(answer)) = (spec.found, answer) {
            host.with(|h| {
                if let Some(d) = h.get_mut_by_id::<HostedParamDialog>(id) {
                    found(d, answer.as_ref().map_err(String::as_str));
                }
            });
        }
    }
    match host.with(|h| h.take_by_id::<HostedParamDialog>(id)).map(DialogResult::ok) {
        Some(Some(result)) => {
            app.addon_dialogs.open = None;
            let preview = mem::take(&mut app.addon_dialogs.preview);
            // The dialog is closed already, so a refusal can only go to the status line.
            if open.reverted(app) {
                app.status("The document was reverted. Reopen this dialog to continue.");
            } else if !on_document {
                app.status("The add-on settings apply only to the drawing where the dialog opened.");
            } else {
                let answer = match spec.params(app, &result.fields) {
                    Ok(params) if spec.command == super::select::points_only::COMMAND => preview.commit_selection(app, spec.command, params),
                    Ok(params) => preview.commit(app, spec.command, params),
                    Err(error) => {
                        preview.cancel(app);
                        Err(error)
                    }
                };
                if let Err(error) = answer {
                    app.status(error);
                } else if spec.command == super::select::points_only::COMMAND {
                    clear_preview_error(app);
                }
            }
            app.addon_dialogs.preview_error = None;
        }
        Some(None) => {
            app.addon_dialogs.open = None;
            app.addon_dialogs.preview_error = None;
            mem::take(&mut app.addon_dialogs.preview).cancel(app);
        }
        None if live.is_none() => {
            app.addon_dialogs.open = None;
            app.addon_dialogs.preview_error = None;
            mem::take(&mut app.addon_dialogs.preview).cancel(app);
        }
        None => {}
    }
}

fn clear_preview_error(app: &mut VectorcraftApp) {
    if let Some((sets, error)) = app.addon_dialogs.preview_error.take()
        && app.ui.status_sets == sets
        && app.ui.status == error
    {
        app.ui.status.clear();
    }
}
