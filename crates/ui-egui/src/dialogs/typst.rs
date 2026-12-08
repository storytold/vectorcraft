//! Type › Typst…: Typst markup typeset into the document (`type.typst.insert`), or, with a Typst
//! object selected, that object's source to change and typeset again (`type.typst.edit`). OK
//! typesets; when Typst reports an error the dialog stays open and shows it under the rows.
//!
//! Nothing is typeset until Enable Typst (Preferences › Type) is on; the dialog has the same
//! switch, which OK sets before typesetting, and says that Typst downloads the packages markup
//! imports.
//!
//! Fields: `source`, `preamble`, `fontSize` (pt) and `enableTypst`. The Typst object edited, if
//! any, is fixed when the dialog opens.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use serde_json::{Value, json};

use super::host;
use crate::VectorcraftApp;

/// The dialog kind of Type › Typst….
pub const KIND: &str = "typst";

/// What the source box starts with when inserting.
const EXAMPLE: &str = "$ sum_(k=1)^n k = (n(n+1))/2 $";

/// The rows: the source, the preamble, the size, then the Enable Typst switch and what it does.
fn params() -> Vec<Param> {
    vec![
        Param::new("source", tl!("Text:"), ParamKind::text("")).multiline(8).mono().full_width(),
        Param::new("preamble", tl!("Preamble:"), ParamKind::text("")).multiline(3).mono().full_width(),
        Param::new("fontSize", tl!("Size:"), ParamKind::number(Some(1.0), Some(1296.0), vectorcraft_engine::cmd::typst::DEFAULT_FONT_SIZE, 1.0, 1))
            .unit_label("pt"),
        Param::new("enableTypst", tl!("Enable Typst"), ParamKind::bool(false)),
        Param::read_only_text("__note", "", tl!("Runs the typst program, which downloads the @preview packages the markup imports.")).full_width(),
    ]
}

/// Open Type › Typst…: on the selected Typst object's source, else to insert.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let selected = vectorcraft_engine::cmd::typst::selected(&app.session).unwrap_or_default();
    let (edited, source, preamble, size) = match selected[..] {
        [] => (None, EXAMPLE.to_string(), String::new(), vectorcraft_engine::cmd::typst::DEFAULT_FONT_SIZE),
        [id] => {
            let i = app.session.execute("type.typst.info", &json!({ "id": id.0 })).map_err(|e| e.to_string())?;
            let text = |k: &str| i[k].as_str().unwrap_or_default().to_string();
            (
                Some(i["id"].clone()),
                text("source"),
                text("preamble"),
                i["fontSize"].as_f64().unwrap_or(vectorcraft_engine::cmd::typst::DEFAULT_FONT_SIZE),
            )
        }
        // Not a new object either: which one to edit is unclear.
        _ => return Err("select one Typst object".into()),
    };
    let mut fields = DialogFields::new();
    fields.set("source", source);
    fields.set("preamble", preamble);
    fields.set("fontSize", size);
    fields.set("enableTypst", app.session.prefs.enable_typst);
    let title = if edited.is_some() { tl!("Edit Typst") } else { tl!("Insert Typst") };
    let rows = params();
    let ok = move |app: &mut VectorcraftApp, result: &ParamResult| confirm(app, edited.as_ref(), &result.fields);
    let opened = app.ui_ctx.clone().and_then(|ctx| {
        let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |f| ParamDialog::new(KIND, title, rows.clone()).values(Bind::bound(f)));
        host::open_held(app, dialog, ok)
    });
    if opened.is_none() {
        return Err(tl!("No window to show the dialog in.").to_string());
    }
    Ok(json!({ "dialog": KIND }))
}

/// OK: Enable Typst as the dialog sets it, then typeset. An error keeps the dialog open showing it.
fn confirm(app: &mut VectorcraftApp, edited: Option<&Value>, f: &DialogFields) -> Result<(), String> {
    let on = f.bool("enableTypst").unwrap_or(false);
    if on != app.session.prefs.enable_typst {
        app.run("prefs.set", json!({ "key": "enableTypst", "value": on }))?;
    }
    let mut p = json!({
        "source": f.text("source").unwrap_or_default(),
        "preamble": f.text("preamble").unwrap_or_default(),
        "fontSize": f.number("fontSize").unwrap_or(vectorcraft_engine::cmd::typst::DEFAULT_FONT_SIZE),
    });
    let cmd = match edited {
        Some(id) => {
            p["id"] = id.clone();
            "type.typst.edit"
        }
        None => "type.typst.insert",
    };
    app.run(cmd, p).map(|_| ())
}

#[cfg(test)]
mod tests {
    use craft::ui::dialog::{DialogHost, HeldOk, StackDialog as _, dialog_id};
    use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog};
    use serde_json::json;

    use super::{EXAMPLE, KIND};
    use crate::VectorcraftApp;

    fn have_typst() -> bool {
        std::process::Command::new("typst").arg("--version").output().is_ok_and(|o| o.status.success())
    }

    fn app() -> VectorcraftApp {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
        app.session.prefs.enable_typst = true;
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app
    }

    fn host<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
        app.dialogs().expect("a window").with(f)
    }

    fn fields(app: &VectorcraftApp) -> Option<DialogFields> {
        host(app, |h| h.get_by_id::<HostedParamDialog>(dialog_id(KIND)).map(|d| d.fields().clone()))
    }

    fn set(app: &VectorcraftApp, field: &str, value: serde_json::Value) {
        let ctx = app.ui_ctx.clone().unwrap();
        host(app, |h| h.set_json_field(&ctx, dialog_id(KIND), field, value)).unwrap();
    }

    /// OK as a click: the pump runs the command and answers.
    fn press_ok(app: &mut VectorcraftApp) -> Option<HeldOk> {
        let ctx = app.ui_ctx.clone().unwrap();
        host(app, |h| h.confirm_by_id(&ctx, dialog_id(KIND)));
        crate::dialogs::host::pump(app, &ctx);
        host(app, |h| h.get_by_id::<HostedParamDialog>(dialog_id(KIND)).and_then(|d| d.held_state()))
    }

    fn close(app: &VectorcraftApp) {
        let ctx = app.ui_ctx.clone().unwrap();
        host(app, |h| h.cancel_by_id(&ctx, dialog_id(KIND)));
    }

    #[test]
    fn inserts_then_reopens_on_the_selection_to_edit_and_keeps_errors_open() {
        let mut app = app();
        super::open(&mut app).unwrap();
        let f = fields(&app).expect("the Typst dialog");
        assert_eq!(f.text("source"), Some(EXAMPLE));
        if !have_typst() {
            eprintln!("typst isn't installed: the rest is skipped");
            return;
        }
        assert!(matches!(press_ok(&mut app), Some(HeldOk::Accepted)));
        close(&app);
        let ids = vectorcraft_engine::cmd::typst::selected(&app.session).unwrap();
        assert_eq!(ids.len(), 1, "the new Typst object is selected");
        // Open again on the new object: OK edits it rather than adding another.
        super::open(&mut app).unwrap();
        set(&app, "source", json!("$ x^2 $"));
        assert!(matches!(press_ok(&mut app), Some(HeldOk::Accepted)));
        close(&app);
        // The edit replaces the object (it gets a new id) and keeps it the only one, selected.
        let edited = vectorcraft_engine::cmd::typst::selected(&app.session).unwrap();
        assert_eq!(edited.len(), 1, "edited in place, not added");
        let info = app.session.execute("type.typst.info", &json!({ "id": edited[0].0 })).unwrap();
        assert_eq!(info["source"], "$ x^2 $");
        // An error keeps the dialog open.
        super::open(&mut app).unwrap();
        set(&app, "source", json!("#nope"));
        assert!(matches!(press_ok(&mut app), Some(HeldOk::Refused(_))));
        assert!(fields(&app).is_some(), "the dialog stays open to fix the source");
    }

    #[test]
    fn two_typst_objects_selected_open_nothing() {
        if !have_typst() {
            return;
        }
        let mut app = app();
        app.run("type.typst.insert", json!({"source": "a", "at": [100, 100]})).unwrap();
        app.run("type.typst.insert", json!({"source": "b", "at": [300, 100]})).unwrap();
        app.run("select.all", json!({})).unwrap();
        assert_eq!(super::open(&mut app).unwrap_err(), "select one Typst object");
        assert!(fields(&app).is_none());
    }
}
