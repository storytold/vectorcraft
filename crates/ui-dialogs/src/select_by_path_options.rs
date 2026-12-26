//! Select by Path Tool Options (double-click the Select by Path tool, Enter, or `tool.options`):
//! Ignore Fill Areas (`ignoreFillAreas`) restricts drags and clicks to outlines and painted
//! strokes instead of filled interiors. OK sets it with
//! `tool.setOption {tool: "selectByPath", values: {ignoreFillAreas}}`; it lasts across tool
//! switches and is saved with the preferences.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult, ParamRows};
use serde_json::{Value, json};
use vectorcraft_tools::select_by_path::{ID as TOOL, IGNORE_FILL_AREAS};

use super::{form, host, tool_options};
use crate::VectorcraftApp;

/// The dialog kind of Select by Path Tool Options.
pub const KIND: &str = "selectByPathOptions";

fn params() -> Vec<Param> {
    vec![Param::new(IGNORE_FILL_AREAS, tl!("Ignore Fill Areas"), ParamKind::bool(false))]
}

/// Draw the dialog's option row inline and save changes through the same command.
pub fn properties(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    let params = params();
    let options = app.session().tool_options_of(TOOL);
    let mut fields = options.as_object().map(|m| form::fields_of(&params, m)).unwrap_or_default();
    let shown = ParamRows::new(tool_options::title(TOOL), &params, Bind::bound(&mut fields)).show(ui);
    if shown.changed
        && let Err(error) = tool_options::set_options(app, TOOL, form::json_of(&params, &fields))
    {
        app.status(error);
    }
}

/// Open the tool's options with their current values; an error when there is no window to show them in.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let params = params();
    let options = app.session().tool_options_of(TOOL);
    let fields = options.as_object().map(|m| form::fields_of(&params, m)).unwrap_or_default();
    let (title, shown) = (tool_options::title(TOOL), params.clone());
    let ok = move |app: &mut VectorcraftApp, result: &ParamResult| tool_options::set_options(app, TOOL, form::json_of(&params, &result.fields));
    let opened = app.ui_ctx().and_then(|ctx| {
        let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |f| ParamDialog::new(KIND, title.clone(), shown.clone()).values(Bind::bound(f)));
        host::open_held(app, dialog, ok)
    });
    if opened.is_none() {
        let message = tl!("No window to show the dialog in.").to_string();
        app.status(message.clone());
        return Err(message);
    }
    Ok(json!({ "dialog": KIND }))
}
