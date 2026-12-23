//! Object > Cutting > Export Print and Cut PDFs. Keep layer ids bound to the
//! document revision for the lifetime of the dialog and native folder picker.
use super::{form, host};
use crate::{
    VectorcraftApp,
    file_asks::{self, Owner},
};
use craft::host::{PickKind, PickRequest};
use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::Label;
use serde_json::{Value, json};
use std::path::Path;
pub(crate) use vectorcraft_engine::cmd::paired_pdf::CMD;
use vectorcraft_engine::cmd::paired_pdf::candidates;

fn suggested(ids: &[u64], optional: bool) -> String {
    match ids {
        [one] => one.to_string(),
        [] if optional => "none".to_owned(),
        _ => "choose".to_owned(),
    }
}

pub(crate) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    if !file_asks::can(app, PickKind::Folder) {
        return Err(tl!("Choose a folder in the desktop app.").to_owned());
    }
    let st = app.session.active().ok_or_else(|| tl!("No document").to_owned())?;
    let target = (st.uid, st.revision, st.reverts);
    let doc = st.doc.without_edit_modes();
    let found = candidates(&doc);
    let choices = |optional: bool| {
        let mut items = vec![("choose".to_owned(), Label::from(tl!("Choose a layer")))];
        if optional {
            items.push(("none".to_owned(), Label::from(tl!("None"))));
        }
        for layer in &doc.layers {
            let id = layer.id.0;
            let excluded = if optional { &found.cut } else { &found.marks };
            if excluded.contains(&id) {
                continue;
            }
            let name = layer.name.as_deref().unwrap_or(tl!("Layer"));
            items.push((id.to_string(), Label::from(format!("{name} (#{id})"))));
        }
        ParamKind::choice(items, None)
    };
    let rows = vec![
        Param::new("name", tl!("Job name"), ParamKind::text("")),
        Param::new("cut", tl!("Cut layer"), choices(false)),
        Param::new("marks", tl!("Registration marks layer"), choices(true)),
        Param::new("printSuffix", tl!("Print suffix"), ParamKind::text("_print")),
        Param::new("cutSuffix", tl!("Cut suffix"), ParamKind::text("_cut")),
    ];
    let title = st.title();
    let name = Path::new(&title).file_stem().and_then(|s| s.to_str()).unwrap_or("Job");
    let values = json!({"name":name,"cut":suggested(&found.cut,false),"marks":suggested(&found.marks,true),
        "printSuffix":"_print","cutSuffix":"_cut"});
    let fields = form::fields_of(&rows, values.as_object().unwrap_or(&Default::default()));
    let shown = rows.clone();
    let dialog = HostedParamDialog::command(&ctx, CMD, fields, move |f| {
        ParamDialog::command(CMD, tl!("Export Print and Cut PDFs"), shown.clone()).values(Bind::bound(f))
    });
    let current = move |app: &VectorcraftApp| app.session.active().is_some_and(|s| (s.uid, s.revision, s.reverts) == target);
    let ok = move |app: &mut VectorcraftApp, result: &ParamResult| {
        if !current(app) {
            return Err(tl!("The document changed. Reopen the export dialog.").to_owned());
        }
        let mut p = Value::Object(form::json_of(&rows, &result.fields));
        for key in ["cut", "marks"] {
            p[key] = match p[key].as_str() {
                Some("none") if key == "marks" => Value::Null,
                value => {
                    json!(value.and_then(|id| id.parse::<u64>().ok()).ok_or_else(|| tl!("Confirm the cut and registration layers.").to_owned())?)
                }
            };
        }
        if p["cut"] == p["marks"] {
            return Err(tl!("Choose separate marks and cut layers.").to_owned());
        }
        file_asks::ask(app, PickRequest::folder("export"), Owner::Document, move |app, picked| {
            let Some(folder) = picked.first_path() else { return Ok(Value::Null) };
            if !current(app) {
                return Err(tl!("The document changed. Reopen the export dialog.").to_owned());
            }
            p["folder"] = json!(folder.to_str().ok_or_else(|| tl!("Invalid output path.").to_owned())?);
            let reply = app.run(CMD, p)?;
            if reply["warnings"].as_array().is_none_or(Vec::is_empty) {
                app.status(tl!("Print and cut PDFs saved.").to_owned());
            }
            Ok(reply)
        });
        Ok(())
    };
    host::open_held(app, dialog, ok).ok_or("no window")?;
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_engine::Session;

    #[test]
    fn paired_pdf_menu_follows_file_handling_changes_without_restart() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({})).unwrap();
        let listed = |app: &VectorcraftApp| crate::menus::menu_entries(app).iter().any(|e| e.command.as_deref() == Some(CMD));
        assert!(!listed(&app));
        for enabled in [true, false] {
            app.run("prefs.set", json!({"key":"showPrintAndCut","value":enabled})).unwrap();
            assert_eq!(listed(&app), enabled);
        }
    }
}
