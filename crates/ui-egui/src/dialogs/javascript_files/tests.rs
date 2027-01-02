use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use craft::host::{AppInfo, Host, ScriptedFiles};
use craft::ui::testing::Fixture;
use egui::{Key, Modifiers};
use vectorcraft_engine::Session;

use super::*;
use crate::VectorcraftApp;
use crate::panels::svg_interactivity::caption;
use crate::tests::panel_harness::Panel;
use craft::host::Picked;
use craft::ui::dialog::{StackDialog, dialog_id};
use egui::Ui;
use serde_json::{Value, json};

/// The window's dialog host and the pump, as a frame of the app runs them.
fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| host.run(ui));
    }
    pump(app, ui.ctx());
}

fn set_field(panel: &Panel, field: &str, value: &str) {
    let dialogs = panel.app().dialogs().unwrap();
    dialogs.with(|host| host.set_json_field(panel.ctx(), dialog_id(KEY), field, json!(value))).unwrap();
}

fn json_selected(panel: &Panel) -> Value {
    let dialogs = panel.app().dialogs().unwrap();
    dialogs.with(|host| host.get::<JavaScriptFiles>().and_then(StackDialog::json_fields)).unwrap()["selected"].clone()
}

/// A refused batch keeps the selected file as the document links it, not as the list shows it.
#[test]
fn a_refused_batch_keeps_the_selected_file_as_linked() {
    let linked = "file:///files/menu.js";
    let mut dialog = JavaScriptFiles::new(vec![(linked.into(), "menu.js".into())]);
    dialog.form.selected = linked.into();
    crate::dialogs::batch::refused(&mut dialog, &[("file", json!("b.js")), ("selected", json!(5))]);
    assert_eq!((dialog.form.file.as_str(), dialog.form.selected.as_str()), ("", linked));
}

#[test]
fn opens_on_the_documents_linked_files() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    assert!(open(&mut app).is_err(), "no document");
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    app.session.execute("svgInteractivity.addFile", &json!({"file": "scripts/menu.js"})).unwrap();
    let mut panel = Panel::new(app, draw);
    panel.app().run("ui.javascriptFilesDialog", json!({})).unwrap();
    panel.frame();
    panel.frame();
    assert!(panel.shows("scripts/menu.js"), "the list names the linked file");
    set_field(&panel, "file", "https://example.com/b.js");
    panel.frame();
    assert_eq!(panel.value(caption("File or URL:")).as_deref(), Some("https://example.com/b.js"), "the field shows `file`");
    // Add acts at once and selects what it linked.
    panel.click(tl!("Add"));
    panel.frame();
    let linked = panel.app().session.active().map(|st| st.doc.svg_scripts.clone()).unwrap_or_default();
    assert!(linked.iter().any(|f| f == "https://example.com/b.js"), "{linked:?}");
    assert_eq!(json_selected(&panel), json!("https://example.com/b.js"));
}

#[test]
fn arrow_navigation_changes_which_javascript_file_remove_unlinks() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    for file in ["scripts/first.js", "scripts/second.js"] {
        app.run("svgInteractivity.addFile", json!({"file": file})).unwrap();
    }
    let mut panel = Panel::new(app, draw);
    panel.app().run("ui.javascriptFilesDialog", json!({})).unwrap();
    panel.frame();
    panel.frame();

    panel.click("scripts/first.js");
    assert_eq!(json_selected(&panel), "scripts/first.js");
    panel.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(json_selected(&panel), "scripts/second.js");
    // A selection changed outside the list gives the next arrow its new starting row.
    set_field(&panel, "selected", "scripts/first.js");
    panel.frame();
    panel.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(json_selected(&panel), "scripts/second.js");
    panel.click(tl!("Remove"));
    assert_eq!(panel.app().session.active().unwrap().doc.svg_scripts, ["scripts/first.js"]);
}

/// Once no document is open, automation still gets the selected file by its file name alone when it may not read it, and
/// a web link whole.
#[test]
fn the_selected_file_is_named_without_its_folder_when_no_document_is_open() {
    let app = VectorcraftApp::new(Session::new(), Default::default());
    let none = vectorcraft_engine::file_access::AutomationRoots::none();
    for (selected, shown) in [("/clients/private/menu.js", "menu.js"), ("https://example.com/lib/menu.js", "https://example.com/lib/menu.js")] {
        let mut dialogs = json!([{"id": dialog_id(KEY).value().to_string(), "fields": {"selected": selected}}]);
        vectorcraft_engine::file_access::confine(Some(&none), || show_selected(&app, &mut dialogs));
        assert_eq!(dialogs[0]["fields"]["selected"], shown);
    }
}

/// In a frame drawn with read roots in force, the list names a linked file outside them by its
/// file name alone, and that name unlinks it; the person sees the whole path.
#[test]
fn automation_javascript_files_dialog_hides_outside_root_paths() {
    let base = std::env::temp_dir().join(format!("vc-js-dialog-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("in")).unwrap();
    let outside = base.join("outside").join("menu.js").to_string_lossy().into_owned();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    app.session.execute("svgInteractivity.addFile", &json!({ "file": outside })).unwrap();
    let mut panel = Panel::new(app, draw);
    panel.app().run("ui.javascriptFilesDialog", json!({})).unwrap();
    set_field(&panel, "selected", &outside);
    panel.frame();
    panel.frame();
    assert!(panel.shows(&outside), "the person's list");
    assert_eq!(json_selected(&panel), json!(outside), "the person's");
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&base.join("in")], &[]).unwrap();
    // The pump pushes the list after the shell pass (wg.A18): the second frame under the roots draws what the first
    // one pushed.
    vectorcraft_engine::file_access::confine(roots.as_ref(), || {
        panel.frame();
        panel.frame();
    });
    assert!(panel.shows("menu.js") && !panel.shows(&outside), "the list names the file alone");
    assert_eq!(json_selected(&panel), json!("menu.js"), "`selected` as the request may name it");
    // A row keeps the file as linked, so a click selects it by its whole path, which stays
    // selected in the person's list; a name a request gives selects it too.
    let app = panel.app();
    let rows = vectorcraft_engine::file_access::confine(roots.as_ref(), || listed(&*app));
    assert_eq!(rows, [(outside.clone(), "menu.js".to_string())]);
    assert_eq!((selected_row(&rows, &outside), selected_row(&rows, "menu.js")), (Some(0), Some(0)));
    // A name two rows show selects neither.
    let twins = [rows[0].clone(), ("/elsewhere/menu.js".to_string(), "menu.js".to_string())];
    assert_eq!((selected_row(&twins, "menu.js"), selected_row(&twins, "/elsewhere/menu.js")), (None, Some(1)));
    assert_eq!(listed(&*app), [(outside.clone(), outside.clone())], "the person's");
    drop(app);
    // Remove sends the selected name.
    let removed =
        vectorcraft_engine::file_access::confine(roots.as_ref(), || panel.app().run("svgInteractivity.removeFile", json!({"file": "menu.js"})));
    assert!(removed.is_ok(), "{removed:?}");
    assert!(panel.app().session.active().is_some_and(|st| st.doc.svg_scripts.is_empty()));
    let _ = std::fs::remove_dir_all(base);
}

/// Choose… puts the picked file in File or URL as a `file:///` URL, with no `\` and with
/// spaces percent-encoded.
#[test]
fn choose_puts_the_picked_file_in_as_a_file_url() {
    let files = Arc::new(ScriptedFiles::held());
    let form = Rc::new(RefCell::new(Form::default()));
    let shown = Rc::clone(&form);
    let mut fixture = Fixture::new(move |ui| body(ui, &[], &mut shown.borrow_mut()));
    fixture.host(Arc::new(Host::builder(AppInfo { id: "test", name: "Test", version: "1.0" }).files(files.clone()).build()));
    fixture.settle();
    let choose = fixture.by_label(tl!("Choose…")).expect("the Choose button");
    fixture.click(&choose);
    fixture.settle();
    let picked = std::env::temp_dir().join("my menu.js");
    assert!(files.answer(Picked::Paths(vec![picked])).is_some(), "Choose… filed a pick");
    fixture.idle(3);
    let file = form.borrow().file.clone();
    assert!(file.starts_with("file:///") && file.ends_with("/my%20menu.js") && !file.contains('\\'), "{file}");
}

#[test]
fn browser_can_link_a_url_without_offering_a_local_file_picker() {
    let files = Arc::new(ScriptedFiles::held().in_browser());
    let form = Rc::new(RefCell::new(Form { file: "https://example.test/menu.js".into(), ..Default::default() }));
    let shown = Rc::clone(&form);
    let mut fixture = Fixture::new(move |ui| body(ui, &[], &mut shown.borrow_mut()));
    fixture.host(Arc::new(Host::builder(AppInfo { id: "test", name: "Test", version: "1.0" }).files(files.clone()).build()));
    fixture.settle();
    let choose = fixture.by_label(tl!("Choose…")).expect("the Choose button");
    assert!(fixture.tree().is_disabled_key(choose.node));
    fixture.click(&choose);
    fixture.settle();
    assert!(files.requests().is_empty());
    assert_eq!(form.borrow().file, "https://example.test/menu.js");
    let add = fixture.by_label(tl!("Add")).expect("the Add button");
    fixture.click(&add);
    assert_eq!(form.borrow().pending, Some(Pending::Add));
}

/// `ui.javascriptFilesDialog` opens the dialog whose `key` its params text names, as `ui.inspect` lists it.
#[test]
fn params_text_names_the_dialog_key_ui_inspect_lists() {
    const COMMAND: &str = "ui.javascriptFilesDialog";
    let doc = crate::menus::UI_COMMANDS.iter().find(|c| c.0 == COMMAND).expect("registered").3;
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run(COMMAND, json!({})).unwrap();
    let ctx = app.ui_ctx.clone().unwrap();
    let ui = crate::control::inspect(&app, &ctx);
    let key = ui["dialogs"].as_array().and_then(|d| d.last()).and_then(|d| d["key"].as_str()).expect("a dialog with a key");
    assert_eq!(key, KEY);
    assert!(doc.contains(&format!("dialog `{key}`")), "{COMMAND} opens `{key}`, which its params text does not name");
}
