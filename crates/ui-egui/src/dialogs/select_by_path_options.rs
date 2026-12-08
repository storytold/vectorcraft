//! Select by Path Tool Options (double-click the Select by Path tool, Enter, or `tool.options`):
//! Ignore fill areas when making selection (`ignoreFillAreas`) restricts drags and clicks to
//! outlines and painted strokes instead of filled interiors. OK sets it with
//! `tool.setOption {tool: "selectByPath", values: {ignoreFillAreas}}`; it lasts across tool
//! switches and is saved with the preferences.

use craft::ui::contract::{Bind, Show as _, ShowContainer as _};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::Stack;
use craft::ui::patterns::form_dialogs::{HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use serde_json::{Value, json};
use vectorcraft_tools::select_by_path::{ID as TOOL, IGNORE_FILL_AREAS};

use super::{form, host, tool_options};
use crate::VectorcraftApp;

/// The dialog kind of Select by Path Tool Options.
pub const KIND: &str = "selectByPathOptions";

/// Open the tool's options with their current values; an error when there is no window to show them in.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let params = vec![
        Param::new(IGNORE_FILL_AREAS, tl!("Ignore fill areas when making selection"), ParamKind::bool(false)),
        Param::custom("__hints", "", |ui, _, _| {
            Stack::new()
                .show(ui, |ui, _| {
                    for line in [
                        tl!("Press shift to toggle selection."),
                        tl!("Press alt to only remove from selection."),
                        tl!("Press alt+shift to only add to selection."),
                    ] {
                        Text::new(line).shade(Shade::Muted).show(ui);
                    }
                })
                .output
        }),
    ];
    let options = app.session.tool_options_of(TOOL);
    let fields = options.as_object().map(|m| form::fields_of(&params, m)).unwrap_or_default();
    let (title, shown) = (tool_options::title(TOOL), params.clone());
    let ok = move |app: &mut VectorcraftApp, result: &ParamResult| tool_options::set_options(app, TOOL, form::json_of(&params, &result.fields));
    let opened = app.ui_ctx.clone().and_then(|ctx| {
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
