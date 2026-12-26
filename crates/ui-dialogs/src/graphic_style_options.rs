//! Graphic Style Options: the style's name. Opened on a style it renames it (`graphicStyle.rename`,
//! linked objects stay linked); opened for New Graphic Style it names the style made from the
//! selection (`graphicStyle.new`); opened for Merge Graphic Styles it names the style merged from
//! the selected ones (`graphicStyle.merge`).
//!
//! The one field is `name`. The style being renamed or the styles to merge are held by the dialog's
//! OK, not by a field, so a name another style has refuses the OK and keeps the dialog open.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::host;
use crate::VectorcraftApp;

/// The dialog kind of Graphic Style Options.
pub const KIND: &str = "graphicStyleOptions";
const OPENING: &str = "__opening";

/// What OK does with the name.
#[derive(Deserialize, Serialize)]
enum Target {
    /// Name the style made from the selection.
    New,
    /// Name the style merged from these styles.
    Merge(Vec<String>),
    /// Rename this style.
    Rename(String),
}

impl Target {
    /// Run the command the target stands for; a name another style has comes back as the error.
    fn run(&self, app: &mut VectorcraftApp, name: &str) -> Result<Value, String> {
        match self {
            Target::Merge(names) => app.run("graphicStyle.merge", json!({ "names": names, "name": name })),
            Target::New => app.run("graphicStyle.new", json!({ "name": name })),
            Target::Rename(style) if style == name => Ok(Value::Null),
            Target::Rename(style) => app.run("graphicStyle.rename", json!({ "name": style, "to": name })),
        }
    }
}

/// Open the dialog with `name` in its field; OK runs `target`.
fn open_with(app: &mut VectorcraftApp, name: String, target: Target) -> Result<Value, String> {
    let active = app.session().active().ok_or("no document open")?;
    let mut fields = DialogFields::from_pairs([("name", name.clone())]);
    fields.set(OPENING, FieldValue::Json(json!({"uid": active.uid, "reverts": active.reverts, "target": target})));
    let params = vec![Param::new("name", tl!("Style Name:").to_string(), ParamKind::text(name.clone()))];
    let ctx = app.ui_ctx().ok_or("no window")?;
    let dialog = HostedParamDialog::command(&ctx, KIND, fields, move |fields| {
        ParamDialog::command(KIND, tl!("Graphic Style Options").to_string(), params.clone()).values(Bind::bound(fields))
    });
    // An `Err` (a name another style has) keeps the dialog open with the reason.
    let ok = |app: &mut VectorcraftApp, result: &ParamResult| {
        let Some(FieldValue::Json(opening)) = result.fields.get(OPENING) else { return Err("the graphic style target is missing".into()) };
        let document = opening["uid"].as_u64().ok_or("the graphic style target is missing")?;
        let target = Target::deserialize(&opening["target"]).map_err(|e| e.to_string())?;
        let active = app.session().active();
        if active.is_some_and(|active| active.uid == document && Some(active.reverts) != opening["reverts"].as_u64()) {
            return Err(tl!("The document was reverted. Reopen this dialog to continue.").to_owned());
        }
        if !active.is_some_and(|active| active.uid == document) {
            return Err(tl!("This graphic style belongs to the document that opened the dialog.").to_owned());
        }
        target
            .run(app, result.fields.text("name").unwrap_or_default())
            .map(|_| ())
            .map_err(|reason| crate::i18n::message(crate::i18n::current(), &reason))
    };
    host::open_held(app, dialog, ok).ok_or("no window")?;
    Ok(Value::Null)
}

/// Open Graphic Style Options for style `name`, or (`None`) to name a new style from the selection.
pub fn open(app: &mut VectorcraftApp, name: Option<&str>) -> Result<Value, String> {
    let d = &app.session().active().ok_or("no document open")?.doc;
    match name {
        Some(n) => {
            let style = d.graphic_style(n).ok_or_else(|| format!("no graphic style `{n}`"))?.name.clone();
            open_with(app, style.clone(), Target::Rename(style))
        }
        None => {
            let name = d.new_graphic_style_name();
            open_with(app, name, Target::New)
        }
    }
}

/// Open Graphic Style Options to name the style Merge Graphic Styles makes of `names`.
pub fn open_merge(app: &mut VectorcraftApp, names: Vec<String>) -> Result<Value, String> {
    let d = &app.session().active().ok_or("no document open")?.doc;
    if names.len() < 2 {
        return Err("select two or more graphic styles to merge".into());
    }
    if let Some(n) = names.iter().find(|n| d.graphic_style(n).is_none()) {
        return Err(format!("no graphic style `{n}`"));
    }
    let name = d.new_graphic_style_name();
    open_with(app, name, Target::Merge(names))
}
