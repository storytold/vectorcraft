//! Selection Tool Settings (`tool.settings` for the Selection tool, or a right click on its button): the choices of the
//! Control bar's Selection Options menu ([`OPTIONS`]), then Angle Ticks While Rotating and Angle Tick Step, which the
//! Rotate tool's dialog shares ([`RotationGuides`]). All of them are preferences: OK saves the ones that changed, with
//! no undo step, and Cancel leaves them.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use serde_json::{Map, Value, json};
use vectorcraft_engine::Prefs;
use vectorcraft_ui_dialogs::rotation_guides::RotationGuides;

use super::{form, host, tool_options};
use crate::VectorcraftApp;
use crate::menus::selection_options::{BOX_RULE, OPTIONS, SECTIONS, SelectionOption};

/// The dialog kind of Selection Tool Settings.
pub const KIND: &str = "selectionToolSettings";

/// The tool whose settings these are.
const TOOL: &str = "selection";

/// The choices as `prefs` has them, by preference: the selection box's rule and each switch.
fn choices(prefs: &Prefs) -> Map<String, Value> {
    let value = |option: &SelectionOption| match option.rule() {
        Some(rule) => option.is_on(prefs).then(|| json!(rule)),
        None => Some(json!(option.is_on(prefs))),
    };
    OPTIONS.iter().filter_map(|option| Some((option.key().to_owned(), value(option)?))).collect()
}

/// The rows of the choices, in the menu's sections: the selection box's rules as radio buttons that each say what the
/// rule does, and the switches as check boxes.
fn choice_rows() -> Vec<Param> {
    let mut rows = Vec::new();
    for (section, heading) in SECTIONS {
        let options = OPTIONS.iter().filter(|option| option.section == section);
        let rules: Vec<_> = options
            .clone()
            .filter_map(|option| Some((option.rule()?.to_owned(), tl!(option.label).into(), option.tip().map_or("", |tip| tl!(tip)).into())))
            .collect();
        if !rules.is_empty() {
            rows.push(Param::new(BOX_RULE, form::label(heading.map_or("", |heading| tl!(heading))), ParamKind::radio_with_details(rules, None)));
            continue;
        }
        rows.push(heading.map_or_else(|| Param::separator("doubleClick"), |heading| Param::section(tl!(heading))));
        rows.extend(options.map(|option| {
            let row = Param::new(option.key(), tl!(option.label), ParamKind::bool(false));
            match option.tip() {
                Some(tip) => row.tooltip(tl!(tip)),
                None => row,
            }
        }));
    }
    rows
}

/// The choices that `fields` changed from `opened`.
fn changed(opened: &Map<String, Value>, fields: &DialogFields) -> Map<String, Value> {
    let now = |key: &str| fields.bool(key).map(Value::from).or_else(|| fields.text(key).map(Value::from));
    opened.iter().filter_map(|(key, was)| Some((key.clone(), now(key).filter(|now| now != was)?))).collect()
}

/// Opens the dialog with the preferences in use.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let opened = choices(&app.session.prefs);
    let guides = RotationGuides::of(&app.session.prefs);
    let mut rows = choice_rows();
    let mut fields = form::fields_of(&rows, &opened);
    rows.push(Param::section(tl!("Rotation")));
    rows.extend(guides.rows(app.ui.view.smart_guides));
    guides.fill(&mut fields);
    let title = tool_options::settings_title(TOOL);
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |f| ParamDialog::new(KIND, title.clone(), rows.clone()).values(Bind::bound(f)));
    let ok = move |app: &mut VectorcraftApp, result: &ParamResult| {
        let mut values = changed(&opened, &result.fields);
        values.extend(guides.changed(&result.fields));
        crate::prefs_dialog::save(app, values)
    };
    host::open_held(app, dialog, ok).ok_or("no window")?;
    Ok(json!({ "dialog": KIND }))
}

#[cfg(test)]
mod tests;
