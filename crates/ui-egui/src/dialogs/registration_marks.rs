//! Configure cut.marks without changing the existing default system.
use super::{form, host};
use crate::VectorcraftApp;
use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind};
use craft::ui::runtime::env::Label;
use serde_json::Value;

pub(crate) const CMD: &str = "cut.marks";

fn rows(fields: &DialogFields) -> Vec<Param> {
    let paired = fields.text("system") == Some("paired");
    let manual = fields.bool("manual").unwrap_or(false);
    let choice = |items: &[(&str, &'static str)], default: &str| {
        ParamKind::choice(items.iter().map(|(key, label)| (key.to_string(), Label::from(*label))).collect(), Some(default.to_owned()))
    };
    let mm = |lo, hi, value| ParamKind::number(Some(lo), Some(hi), value, 1., 2);
    vec![
        Param::new(
            "system",
            tl!("Mark system"),
            choice(
                &[
                    ("silhouette", tl!("Square and two corners")),
                    ("silhouette-4", tl!("Four corners")),
                    ("roland-3", tl!("Three circles")),
                    ("roland-4", tl!("Four circles")),
                    ("paired", tl!("Paired squares around selection")),
                ],
                "silhouette",
            ),
        ),
        Param::new("margin", tl!("Page margin (mm)"), mm(0.25, 100., 10.)).shown(!paired),
        Param::new("size", tl!("Square size (mm)"), mm(1., 20., 3.)).shown(paired),
        Param::new("clearance", tl!("Artwork clearance (mm)"), mm(9., 100., 12.)).shown(paired),
        Param::new(
            "side",
            tl!("Feed edge"),
            choice(&[("bottom", tl!("Bottom")), ("top", tl!("Top")), ("left", tl!("Left")), ("right", tl!("Right"))], "bottom"),
        )
        .shown(paired),
        Param::new("manual", tl!("Set number of pairs"), ParamKind::bool(false)).shown(paired),
        Param::new("pitch", tl!("Maximum spacing (mm)"), mm(50., 400., 200.)).shown(paired && !manual),
        Param::new("pairs", tl!("Number of pairs"), ParamKind::int(Some(2), Some(491), 3)).shown(paired && manual),
        Param::new("bar", tl!("Add leading bar"), ParamKind::bool(false)).shown(paired),
    ]
}

fn params(fields: &DialogFields) -> Value {
    let mut p = form::json_of(&rows(fields), fields);
    let paired = fields.text("system") == Some("paired");
    let manual = fields.bool("manual").unwrap_or(false);
    p.retain(|key, _| match key.as_str() {
        "system" => true,
        "margin" => !paired,
        "manual" => false,
        "pitch" => paired && !manual,
        "pairs" => paired && manual,
        _ => paired,
    });
    Value::Object(p)
}

pub(crate) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let st = app.session.active().ok_or_else(|| tl!("No document").to_owned())?;
    let target = (st.uid, st.revision, st.reverts);
    let mut fields = DialogFields::new();
    for row in rows(&fields) {
        if let Some(value) = row.kind.default_value() {
            fields.set(row.key.as_str(), value);
        }
    }
    let dialog = HostedParamDialog::command(&ctx, CMD, fields, |fields| {
        ParamDialog::command(CMD, tl!("Add Registration Marks"), rows(fields)).values(Bind::bound(fields))
    });
    host::open_held(app, dialog, move |app, result| {
        if !app.session.active().is_some_and(|s| (s.uid, s.revision, s.reverts) == target) {
            return Err(tl!("The document changed. Reopen the dialog.").to_owned());
        }
        app.run(CMD, params(&result.fields)).map(|_| ())
    })
    .ok_or("no window")?;
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft::ui::dialog::dialog_id;
    use serde_json::json;
    use vectorcraft_engine::Session;

    #[test]
    fn paired_marks_dialog_uses_the_active_spacing_mode() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width":640,"height":460})).unwrap();
        app.run("shape.rectangle", json!({"x":67,"y":67,"width":506,"height":326})).unwrap();
        let ctx = app.ui_ctx().clone().unwrap();
        let frame = |app: &mut VectorcraftApp| crate::testing::app_frame(app, &ctx, egui::RawInput::default());
        let dialogs = app.dialogs().unwrap();
        let id = dialog_id(CMD);
        for manual in [true, false] {
            crate::menus::invoke(&mut app, CMD, json!({}));
            frame(&mut app);
            for (key, value) in
                [("system", json!("paired")), ("bar", json!(true)), ("manual", json!(true)), ("pairs", json!(5)), ("manual", json!(manual))]
            {
                dialogs.with(|h| h.set_json_field(&ctx, id, key, value)).unwrap();
                frame(&mut app);
            }
            dialogs.with(|h| h.confirm_by_id(&ctx, id));
            frame(&mut app);
            frame(&mut app);
            let doc = &app.session.active().unwrap().doc;
            let layer = doc.layers.iter().find(|l| l.name.as_deref() == Some("Regmark")).unwrap();
            let pairs = if manual { 5 } else { 2 };
            assert_eq!(layer.children().unwrap().len(), 2 * pairs + 1);
        }
    }
}
