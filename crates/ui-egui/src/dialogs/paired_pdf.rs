//! Object › Cutting › Export Print and Cut PDFs…: the job name, the cut layer, the registration layer
//! and the two suffixes, then the folder (`cut.exportPdfs`). The layer ids are those of the document as
//! it was when the dialog opened, so an edit of the document before the export asks to open it again.
//! Type laid out again in fonts that arrive meanwhile is no edit.
use craft::host::{PickKind, PickRequest};
use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::Label;
use serde_json::{Value, json};
use vectorcraft_doc::Document;
/// The command the dialog runs after the user picks a folder.
pub(crate) use vectorcraft_engine::cmd::paired_pdf::CMD;
use vectorcraft_engine::cmd::paired_pdf::{Candidates, can_export, candidates};

use super::{form, host};
use crate::VectorcraftApp;
use crate::file_asks::{self, Owner};

/// The choice of no registration layer.
const NO_LAYER: &str = "none";
/// The choice shown while the layer still has to be chosen.
const UNCHOSEN: &str = "choose";

/// The choice a layer list starts on: the only layer of `ids`. With several, one has to be chosen,
/// and with none also, unless the layer is `optional`.
fn suggested(ids: &[u64], optional: bool) -> String {
    match ids {
        [one] => one.to_string(),
        [] if optional => NO_LAYER.to_owned(),
        _ => UNCHOSEN.to_owned(),
    }
}

/// The layers of `doc` that the registration layer (`marks`), or else the cut layer, can be: the
/// choice and the text of each.
fn layer_choices(doc: &Document, found: &Candidates, marks: bool) -> Vec<(String, String)> {
    let fits = |id: u64| if marks { !found.has_lines(id) } else { !found.marks.contains(&id) };
    let layers = doc.layers.iter().filter(|l| can_export(l) && fits(l.id.0));
    layers.map(|l| (l.id.0.to_string(), format!("{} (#{})", l.name.as_deref().unwrap_or(tl!("Layer")), l.id.0))).collect()
}

/// The choices of the registration layer (`marks`) or the cut layer.
fn layer_param(doc: &Document, found: &Candidates, marks: bool) -> ParamKind {
    let mut items = vec![(UNCHOSEN.to_owned(), Label::from(tl!("Choose a layer")))];
    if marks {
        items.push((NO_LAYER.to_owned(), Label::from(tl!("None"))));
    }
    items.extend(layer_choices(doc, found, marks).into_iter().map(|(id, name)| (id, Label::from(name))));
    ParamKind::choice(items, None)
}

/// The layer that the answer `value` of a layer list names, null for none.
fn chosen(value: &Value, marks: bool) -> Result<Value, String> {
    match value.as_str() {
        Some(NO_LAYER) if marks => Ok(Value::Null),
        value => value
            .and_then(|id| id.parse::<u64>().ok())
            .map(|id| json!(id))
            .ok_or_else(|| tl!("Choose the cut layer and the registration marks layer.").to_owned()),
    }
}

/// Opens the form. The command runs after the user confirms and picks a folder.
pub(crate) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    if !file_asks::can(app, PickKind::Folder) {
        return Err(tl!("Choose a folder in the desktop app.").to_owned());
    }
    let st = app.session.active().ok_or_else(|| tl!("No document").to_owned())?;
    let target = st.content_stamp();
    let doc = st.doc.without_edit_modes();
    let found = candidates(&doc);
    let rows = vec![
        Param::new("name", tl!("Job name"), ParamKind::text("")),
        Param::new("cut", tl!("Cut layer"), layer_param(&doc, &found, false)),
        Param::new("marks", tl!("Registration marks layer"), layer_param(&doc, &found, true)),
        Param::new("printSuffix", tl!("Print suffix"), ParamKind::text("_print")),
        Param::new("cutSuffix", tl!("Cut suffix"), ParamKind::text("_cut")),
    ];
    let values = json!({
        "name": st.written_stem(),
        "cut": suggested(&found.suggested_cut(), false),
        "marks": suggested(&found.marks, true),
        "printSuffix": "_print",
        "cutSuffix": "_cut",
    });
    let fields = form::fields_of(&rows, values.as_object().unwrap_or(&Default::default()));
    let shown = rows.clone();
    let dialog = HostedParamDialog::command(&ctx, CMD, fields, move |f| {
        ParamDialog::command(CMD, tl!("Export Print and Cut PDFs"), shown.clone()).values(Bind::bound(f))
    });
    let ok = move |app: &mut VectorcraftApp, result: &ParamResult| {
        if !app.session.active_has_content(Some(&target)) {
            return Err(tl!("The document changed. Reopen the export dialog.").to_owned());
        }
        let mut p = Value::Object(form::json_of(&rows, &result.fields));
        p["cut"] = chosen(&p["cut"], false)?;
        p["marks"] = chosen(&p["marks"], true)?;
        if p["cut"] == p["marks"] {
            return Err(tl!("Choose separate marks and cut layers.").to_owned());
        }
        let target = target.clone();
        file_asks::ask(app, PickRequest::folder("export"), Owner::Document, move |app, picked| {
            let Some(folder) = picked.first_path() else { return Ok(Value::Null) };
            if !app.session.active_has_content(Some(&target)) {
                return Err(tl!("The document changed. Reopen the export dialog.").to_owned());
            }
            p["folder"] = json!(folder.to_str().ok_or_else(|| tl!("Invalid output path.").to_owned())?);
            let reply = app.run(CMD, p)?;
            if reply["warnings"].as_array().is_none_or(Vec::is_empty) {
                app.status("Print and cut PDFs saved.");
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
    fn paired_pdf_menu_is_listed_under_object_cutting_by_default() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({})).unwrap();
        let entries = crate::menus::menu_entries(&app);
        let row = entries.iter().find(|e| e.command.as_deref() == Some(CMD)).expect("paired PDF menu entry");
        assert_eq!(row.path, ["Object", "Cutting"]);
        assert_eq!(row.enabled, !cfg!(target_arch = "wasm32"));
    }

    /// A canceled folder pick writes nothing, and neither does one that ends after an edit of the document.
    /// An edit while the form is open keeps it open with a message. Font layout alone allows the export.
    #[test]
    fn the_folder_pick_exports_the_document_the_dialog_showed() {
        use crate::testing::{lay_type_out_again, picks};
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({})).unwrap();
        crate::testing::add_stand_in_type(&mut app, 20.0, 300.0);
        app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 50, "height": 50})).unwrap();
        app.run("layer.new", json!({"name": "Knife", "top": true})).unwrap();
        let line = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap()["id"].clone();
        app.run("addon.packaging.setRole", json!({"ids": [line], "role": "cut"})).unwrap();
        let picker = picks::scripted(&mut app);
        let ctx = app.ui_ctx.clone().unwrap();
        let dir = vectorcraft_testkit::TempDir::new("paired-pdf-pick");
        let mut files = |meanwhile: fn(&mut VectorcraftApp), folder: Option<&str>| {
            open(&mut app).unwrap();
            let id = picks::open_dialogs(&app).last().unwrap().id;
            lay_type_out_again(&mut app);
            picks::answer_dialog(&mut app, id, &[("name", json!("Panel"))], true);
            assert_eq!(picker.requests().last().map(|r| r.kind), Some(PickKind::Folder));
            meanwhile(&mut app);
            match folder {
                Some(folder) => picker.answer(&[folder]),
                None => picker.cancel(),
            }
            picks::poll(&mut app, &ctx);
            std::fs::read_dir(dir.as_path()).unwrap().count()
        };
        let folder = dir.to_string_lossy();
        let edit = |app: &mut VectorcraftApp| drop(app.run("layer.new", json!({"name": "Notes"})).unwrap());
        assert_eq!(files(|_| {}, None), 0, "canceled");
        assert_eq!(files(edit, Some(&folder)), 0, "the document changed");
        assert_eq!(files(lay_type_out_again, Some(&folder)), 2, "both files are written");
        assert!(dir.join("Panel_print.pdf").is_file() && dir.join("Panel_cut.pdf").is_file());
        // The job name starts as the name Save As suggests for the document, made a valid file name.
        for (title, stem) in [("project.v2", "project.v2"), ("Poster.svg", "Poster"), ("project.v3?", "project.v3-")] {
            std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc).title = title.into();
            open(&mut app).unwrap();
            let id = picks::open_dialogs(&app).last().unwrap().id;
            picks::answer_dialog(&mut app, id, &[], true);
            picker.answer(&[&folder]);
            picks::poll(&mut app, &ctx);
            assert!(dir.join(format!("{stem}_print.pdf")).is_file(), "{title}");
        }

        open(&mut app).unwrap();
        let id = picks::open_dialogs(&app).last().unwrap().id;
        let requests = picker.requests().len();
        edit(&mut app);
        picks::answer_dialog(&mut app, id, &[], true);
        assert_eq!(picker.requests().len(), requests, "no folder is requested");
        assert_eq!(picks::open_dialogs(&app).last().unwrap().id, id);
        let state = app.dialogs().unwrap().with(|host| host.held_state(id));
        assert!(matches!(
            state,
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str() == "The document changed. Reopen the export dialog."
        ));
    }

    #[test]
    fn each_layer_list_leaves_out_templates_and_the_layers_of_the_other_kind() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("layer.new", &json!({"name": "Sketch", "template": true})).unwrap();
        s.execute("layer.new", &json!({"name": "Knife"})).unwrap();
        let line = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap()["id"].clone();
        s.execute("addon.packaging.setRole", &json!({"ids": [line], "role": "crease"})).unwrap();
        let marks = s.execute("cut.marks", &json!({})).unwrap()["layer"].to_string();
        let doc = &s.active().unwrap().doc;
        let found = candidates(doc);
        let knife = suggested(&found.suggested_cut(), false);
        let ids = |marks: bool| layer_choices(doc, &found, marks).into_iter().map(|(id, _)| id).collect::<Vec<_>>();
        let art = doc.layers[0].id.0.to_string();
        assert_eq!(ids(false), [art.clone(), knife]);
        assert_eq!(ids(true), [art, marks.clone()]);
        assert_eq!(suggested(&found.marks, true), marks);
    }
}
