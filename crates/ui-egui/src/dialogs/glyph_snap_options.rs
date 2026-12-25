//! Snap to Glyph Options (View › Snapping, the Control and status bars' Snapping menu and Preferences ›
//! Smart Guides › Snapping): which guides View › Snap to Glyph gives, the options the Character panel's
//! Show Snap to Glyph Options block shows. OK runs `view.snapToGlyph.options` (the options live in the
//! preferences); Cancel leaves them as they were.
//!
//! Fields: `baseline`, `xHeight`, `bounds`, `proximity`, `angular` and `anchors` (bool). While Snap
//! to Glyph is off at open, the options stay editable and a note says they take effect once it is on.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use serde_json::Value;

use super::{form, host};
use crate::VectorcraftApp;

/// The dialog kind of Snap to Glyph Options.
pub const KIND: &str = "glyphSnapOptions";

/// Open the dialog with the current options; an error without a window.
pub fn open(app: &mut VectorcraftApp) -> Result<(), String> {
    let opened = app.ui_ctx.clone().and_then(|ctx| {
        let (dialog, ok) = dialog(app, &ctx);
        host::open_held(app, dialog, ok)
    });
    opened.map(|_| ()).ok_or_else(|| tl!("No window to show the dialog in.").to_string())
}

/// The dialog with the current options, and what its OK runs.
pub(crate) fn dialog(app: &VectorcraftApp, ctx: &egui::Context) -> (HostedParamDialog, host::HeldOk<ParamResult>) {
    let mut params: Vec<Param> = [
        ("baseline", "Baseline"),
        ("xHeight", "x-height"),
        ("bounds", "Glyph Bounds"),
        ("proximity", "Proximity Guides"),
        ("angular", "Angular Guides"),
        ("anchors", "Anchor Point"),
    ]
    .into_iter()
    .map(|(key, label)| Param::new(key, tl!(label), ParamKind::bool(true)))
    .collect();
    if !app.ui.view.snap_to_glyph {
        params.push(Param::read_only_text("note", "", tl!("These options take effect when View › Snap to Glyph is on.")).full_width());
    }
    let options = serde_json::json!(app.session.prefs.glyph_snap);
    let fields = options.as_object().map(|m| form::fields_of(&params, m)).unwrap_or_default();
    let shown = params.clone();
    let ok = move |app: &mut VectorcraftApp, result: &ParamResult| {
        app.run("view.snapToGlyph.options", Value::Object(form::json_of(&params, &result.fields))).map(|_| ())
    };
    let dialog = HostedParamDialog::new(ctx, KIND, fields, move |f| {
        ParamDialog::new(KIND, tl!("Snap to Glyph Options"), shown.clone()).values(Bind::bound(f))
    });
    (dialog, Box::new(ok))
}
