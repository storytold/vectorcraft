//! Edit → Tracing Presets: New… and Edit… through the preset editor, Delete, and the import with
//! the question about saved presets of the same names, all through the dialog host.

use craft::host::ScriptedFiles;
use craft::ui::dialog::dialog_id;
use craft::ui::patterns::form_dialogs::{FieldValue, HostedParamDialog};
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::*;

include!("../../tests/support/dialogs/tracing_presets/tests.rs");

/// The selected preset's settings move under the list in a narrow window, where selection and export still work.
#[test]
fn the_settings_show_beside_the_list_and_under_it_in_a_narrow_window() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    for (window, beside) in [(1200.0, true), (420.0, false)] {
        let (mut app, ctx) = windowed(Default::default());
        let files = Arc::new(ScriptedFiles::held());
        let host = app.host.with_files(files.clone());
        host.clone().install(&ctx);
        app.host = Arc::new(host);
        app.run("imageTrace.presets.save", json!({"name": "Ink"})).unwrap();
        let mut panel = Panel::new(app, |app, ui| {
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.run(ui));
            }
            crate::dialogs::host::pump(app, ui.ctx());
        });
        panel.exact_window(egui::vec2(window, 1200.0));
        panel.app().run("ui.tracingPresetsDialog", json!({"selected": "6 Colors"})).unwrap();
        for _ in 0..6 {
            panel.advance(0.1);
            panel.frame();
        }
        let list = panel.rect_role("Presets", Role::LIST);
        let mode = panel.rect_role("Mode:", Role::COMBO_BOX);
        let seen = panel.seen_rect_role("Mode:", Role::COMBO_BOX).unwrap_or(egui::Rect::NOTHING);
        assert!((seen.width() - mode.width()).abs() < 1.0, "a window {window} wide: {seen:?} of {mode:?}");
        assert_eq!(mode.left() >= list.right(), beside, "a window {window} wide: {list:?} {mode:?}");
        assert_eq!(mode.top() >= list.bottom(), !beside, "a window {window} wide: {list:?} {mode:?}");

        if !beside {
            assert!(panel.shows_role("Palette:", Role::COMBO_BOX));
            panel.click("[Default]");
            assert_eq!(selected(&panel.app()).as_deref(), Some("Default"));
            assert!(!panel.shows_role("Palette:", Role::COMBO_BOX));
            assert!(panel.shows_role("Threshold", Role::SLIDER));

            let export_wraps = |panel: &Panel| panel.rect_role("Export…", Role::BUTTON).top() > panel.rect_role("New…", Role::BUTTON).bottom();
            for width in [360.0, 320.0, 280.0] {
                if export_wraps(&panel) {
                    break;
                }
                panel.exact_window(egui::vec2(width, 1200.0));
                panel.frame();
                panel.frame();
            }
            assert!(export_wraps(&panel), "Export is on a wrapped line");
            panel.click_role("Export…", Role::BUTTON);
            let requests = files.requests();
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].kind, craft::host::PickKind::Save);
        }
    }
}

/// Press a manager button, as its click files it.
fn press(app: &mut VectorcraftApp, ctx: &egui::Context, act: Action) {
    assert!(with_manager(app, |m| m.action = Some(act)).is_some(), "the manager is open");
    pass(app, ctx);
}

fn selected(app: &VectorcraftApp) -> Option<String> {
    with_manager(app, |m| m.selected.clone())
}

fn editor_open(app: &VectorcraftApp) -> bool {
    app.dialogs().is_some_and(|d| d.with(|h| h.get_by_id::<HostedParamDialog>(dialog_id(PRESET_KIND)).is_some()))
}

/// A value of the open editor.
fn field(app: &VectorcraftApp, key: &str) -> Value {
    let read = |h: &mut craft::ui::dialog::DialogHost| {
        h.get_by_id::<HostedParamDialog>(dialog_id(PRESET_KIND)).and_then(|d| match d.fields().get(key) {
            Some(FieldValue::Json(v)) => Some(v.clone()),
            Some(FieldValue::Text(t)) => Some(json!(t)),
            _ => None,
        })
    };
    app.dialogs().and_then(|d| d.with(read)).unwrap_or_default()
}

fn set(app: &VectorcraftApp, ctx: &egui::Context, key: &str, value: Value) {
    let id = dialog_id(PRESET_KIND);
    app.dialogs().expect("a window").with(|h| h.set_json_field(ctx, id, key, value)).unwrap();
}

/// OK or Cancel of the editor; the pump then answers a held OK.
fn finish(app: &mut VectorcraftApp, ctx: &egui::Context, ok: bool) {
    let id = dialog_id(PRESET_KIND);
    app.dialogs().expect("a window").with(|h| if ok { h.confirm_by_id(ctx, id) } else { h.cancel_by_id(ctx, id) });
    pass(app, ctx);
}

/// The texts the dialogs paint, once they have faded in (each frame is a quarter second on).
fn frame_texts(app: &VectorcraftApp, ctx: &egui::Context) -> Vec<String> {
    frame_runs(app, ctx).into_iter().map(|(text, _, _)| text).collect()
}

/// The tracing settings of the preset `name` as `imageTrace.presets` lists them.
fn listed(app: &mut VectorcraftApp, name: &str) -> Value {
    let all = app.session.execute("imageTrace.presets", &json!({})).unwrap();
    all["presets"].as_array().unwrap().iter().find(|p| p["name"] == name).map(|p| p["params"].clone()).unwrap_or_default()
}

#[test]
fn new_and_edit_save_through_the_editor_and_cancel_saves_nothing() {
    let (mut app, ctx) = windowed(Default::default());
    let revision = app.session.trace_presets_revision();
    app.run("ui.tracingPresetsDialog", json!({"selected": "6 Colors"})).unwrap();
    pass(&mut app, &ctx);
    // New… starts from the selected built-in preset; Cancel saves nothing.
    press(&mut app, &ctx, Action::New);
    assert_eq!(field(&app, "name"), json!("Tracing Preset 1"));
    let six = listed(&mut app, "6 Colors");
    assert_eq!(field(&app, "params"), six);
    set(&app, &ctx, "name", json!("Poster"));
    finish(&mut app, &ctx, false);
    assert!(!editor_open(&app));
    assert_eq!(selected(&app).as_deref(), Some("6 Colors"), "back on the manager");
    assert!(app.session.prefs.trace_presets.is_empty());
    assert_eq!(app.session.trace_presets_revision(), revision);
    // OK saves the preset with the editor's settings and selects it.
    press(&mut app, &ctx, Action::New);
    set(&app, &ctx, "name", json!(" Poster "));
    let mut params = field(&app, "params");
    params["noise"] = json!(40);
    set(&app, &ctx, "params", params);
    finish(&mut app, &ctx, true);
    assert!(!editor_open(&app));
    assert_eq!((selected(&app).as_deref(), saved_names(&app)), (Some("Poster"), vec!["Poster"]));
    let poster = listed(&mut app, "Poster");
    assert_eq!((poster["noise"].clone(), poster["colors"].clone()), (json!(40), six["colors"].clone()));
    // Edit… changes the saved preset; Cancel leaves it as it was.
    press(&mut app, &ctx, Action::Edit);
    assert_eq!((field(&app, "name"), field(&app, "params")), (json!("Poster"), poster.clone()));
    let mut params = field(&app, "params");
    params["noise"] = json!(3);
    set(&app, &ctx, "params", params.clone());
    finish(&mut app, &ctx, false);
    assert_eq!(listed(&mut app, "Poster"), poster);
    press(&mut app, &ctx, Action::Edit);
    params["mode"] = json!("grayscale");
    set(&app, &ctx, "params", params);
    set(&app, &ctx, "name", json!("Posters"));
    finish(&mut app, &ctx, true);
    assert_eq!((selected(&app).as_deref(), saved_names(&app)), (Some("Posters"), vec!["Posters"]));
    let edited = listed(&mut app, "Posters");
    assert_eq!((edited["noise"].clone(), edited["mode"].clone()), (json!(3), json!("grayscale")));
    // New… from a saved preset starts from its settings.
    press(&mut app, &ctx, Action::New);
    assert_eq!((field(&app, "name"), field(&app, "params")), (json!("Tracing Preset 1"), edited));
}

/// The values of the open manager, as automation reads them.
fn manager_fields(app: &VectorcraftApp) -> Option<Value> {
    with_manager(app, |m| m.json_fields()).flatten()
}

/// A `selected` that names no preset is refused by the command, which opens nothing, and by the field, which keeps the
/// selection. One left out opens Default.
#[test]
fn an_unknown_preset_name_is_refused() {
    let (mut app, ctx) = windowed(Default::default());
    assert_eq!(app.run("ui.tracingPresetsDialog", json!({"selected": "Missing"})).unwrap_err(), no_preset("Missing"));
    assert!(app.run("ui.tracingPresetsDialog", json!({"selected": 6})).is_err());
    assert_eq!(manager_fields(&app), None, "nothing opened");

    app.run("ui.tracingPresetsDialog", json!({})).unwrap();
    assert_eq!(manager_fields(&app), Some(json!({"selected": DEFAULT})));
    let set = |value: Value| app.dialogs().expect("a window").with(|h| h.set_json_field(&ctx, dialog_id(KIND), "selected", value));
    set(json!("[6 colors]")).unwrap();
    for bad in [json!("Missing"), json!(6), json!(null)] {
        assert_eq!(set(bad.clone()), Err(FieldRefusal::Rejects(&bad).message("selected")));
        assert_eq!(manager_fields(&app), Some(json!({"selected": "[6 colors]"})));
    }
}

/// Without a window the command is an error.
#[test]
fn the_manager_needs_a_window() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    assert!(app.dialogs().is_none());
    assert!(app.run("ui.tracingPresetsDialog", json!({})).is_err());
}

/// The open manager takes a preset saved by a command since the last frame, and shows Default as selected once a
/// command deleted the selected one.
#[test]
fn the_manager_follows_presets_that_commands_save_and_delete() {
    let (mut app, ctx) = windowed(Default::default());
    app.run("ui.tracingPresetsDialog", json!({})).unwrap();
    app.run("imageTrace.presets.save", json!({"name": "Ink"})).unwrap();
    let reply = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"dialog": "top", "field": "selected", "value": "Ink"}));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(manager_fields(&app), Some(json!({"selected": "Ink"})));
    app.run("imageTrace.presets.delete", json!({"name": "Ink"})).unwrap();
    pass(&mut app, &ctx);
    assert_eq!(manager_fields(&app), Some(json!({"selected": DEFAULT})));
}

#[test]
fn the_editor_shows_document_library_s_library_and_colors() {
    let (mut app, ctx) = windowed(Default::default());
    app.run("ui.tracingPresetsDialog", json!({})).unwrap();
    pass(&mut app, &ctx);
    press(&mut app, &ctx, Action::New);
    let mut params = field(&app, "params");
    params["mode"] = json!("color");
    params["palette"] = json!("documentLibrary");
    params["colorGroup"] = json!("Brand Colors");
    set(&app, &ctx, "params", params.clone());
    let texts = frame_texts(&app, &ctx);
    for t in ["Library:", "Colors:", "Brand Colors"] {
        assert!(texts.iter().any(|s| s == t), "{t}: {texts:?}");
    }
    // Another library's colors are all its swatches: no Colors menu.
    params["library"] = json!("lib:Other");
    params["colorGroup"] = Value::Null;
    set(&app, &ctx, "params", params.clone());
    let texts = frame_texts(&app, &ctx);
    assert!(texts.iter().any(|s| s == "Library:") && !texts.iter().any(|s| s == "Colors:"), "{texts:?}");
    // Other palettes show neither.
    params["palette"] = json!("limited");
    set(&app, &ctx, "params", params);
    let texts = frame_texts(&app, &ctx);
    assert!(!texts.iter().any(|s| s == "Library:" || s == "Colors:"), "{texts:?}");
}

#[test]
fn a_taken_or_protected_name_keeps_the_editor_open() {
    let (mut app, ctx) = windowed(Default::default());
    app.run("imageTrace.presets.save", json!({"name": "Ink", "params": {"threshold": 90}})).unwrap();
    app.run("imageTrace.presets.save", json!({"name": "Poster", "params": {"noise": 40}})).unwrap();
    let saved = app.session.prefs.trace_presets.clone();
    app.run("ui.tracingPresetsDialog", json!({"selected": "Ink"})).unwrap();
    pass(&mut app, &ctx);
    press(&mut app, &ctx, Action::New);
    for name in ["Default", "[6 Colors]", "custom", "poster"] {
        set(&app, &ctx, "name", json!(name));
        finish(&mut app, &ctx, true);
        assert!(editor_open(&app), "{name}: stays open");
        assert_eq!(field(&app, "name"), json!(name));
    }
    finish(&mut app, &ctx, false);
    press(&mut app, &ctx, Action::Edit);
    for name in ["Poster", "Default", "Custom"] {
        set(&app, &ctx, "name", json!(name));
        finish(&mut app, &ctx, true);
        assert!(editor_open(&app), "{name}: stays open");
    }
    assert_eq!(app.session.prefs.trace_presets, saved, "nothing changed");
}

#[test]
fn delete_selects_the_next_saved_preset_then_default() {
    let (mut app, ctx) = windowed(Default::default());
    for name in ["A", "B", "C"] {
        app.run("imageTrace.presets.save", json!({ "name": name })).unwrap();
    }
    app.run("ui.tracingPresetsDialog", json!({"selected": "B"})).unwrap();
    pass(&mut app, &ctx);
    press(&mut app, &ctx, Action::Delete);
    assert_eq!((saved_names(&app), selected(&app).as_deref()), (vec!["A", "C"], Some("C")));
    press(&mut app, &ctx, Action::Delete);
    assert_eq!((saved_names(&app), selected(&app).as_deref()), (vec!["A"], Some("A")));
    press(&mut app, &ctx, Action::Delete);
    assert!(app.session.prefs.trace_presets.is_empty());
    assert_eq!(selected(&app).as_deref(), Some("Default"));
}

#[test]
fn import_asks_before_replacing_saved_presets() {
    let dir = std::env::temp_dir().join(format!("vc-tracing-presets-ui-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mine.vctracepresets").to_string_lossy().to_string();
    let services = crate::Services {
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let (mut app, ctx) = windowed(services);
    app.run("imageTrace.presets.save", json!({"name": "Poster", "params": {"noise": 40}})).unwrap();
    app.run("imageTrace.presets.save", json!({"name": "Ink", "params": {"threshold": 90}})).unwrap();
    app.run("imageTrace.presets.export", json!({"path": file})).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    // Saved presets of the same names stay unless the question's Replace is pressed.
    app.run("imageTrace.presets.save", json!({"name": "Poster", "params": {"noise": 7}})).unwrap();
    app.run("imageTrace.presets.delete", json!({"name": "Ink"})).unwrap();
    app.run("ui.tracingPresetsDialog", json!({})).unwrap();
    pass(&mut app, &ctx);
    let replace = dialog_id(REPLACE_KIND);
    let asking = |app: &VectorcraftApp| app.dialogs().is_some_and(|d| d.with(|h| h.is_open::<ReplacePresets>()));
    open_path(&mut app, &file).unwrap();
    pass(&mut app, &ctx);
    assert!(asking(&app));
    assert_eq!(saved_names(&app), ["Poster", "Ink"], "Ink came in");
    assert_eq!(selected(&app).as_deref(), Some("Ink"));
    // Cancel keeps the saved one.
    app.dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, replace));
    pass(&mut app, &ctx);
    assert!(!asking(&app));
    assert_eq!(app.session.trace_preset("Poster").unwrap().params.noise, 7);
    // Replace acts on the contents the question was asked about, though the file changed since.
    open_path(&mut app, &file).unwrap();
    let changed =
        r#"{"format": "vctracepresets", "version": 1, "presets": [{"name": "Poster", "params": {"noise": 3}}, {"name": "Extra", "params": {}}]}"#;
    std::fs::write(&file, changed).unwrap();
    pass(&mut app, &ctx);
    app.dialogs().unwrap().with(|h| {
        h.set_json_field(&ctx, replace, "choice", json!("proceed")).unwrap();
        h.confirm_by_id(&ctx, replace)
    });
    pass(&mut app, &ctx);
    std::fs::write(&file, &text).unwrap();
    assert_eq!(selected(&app).as_deref(), Some("Poster"));
    assert_eq!(app.session.trace_preset("Poster").unwrap().params.noise, 40);
    assert_eq!(saved_names(&app), ["Poster", "Ink"]);
    // Opening the file with no manager open asks the same question, over nothing.
    app.dialogs().unwrap().with(|h| h.cancel::<Manager>(&ctx));
    app.run("imageTrace.presets.save", json!({"name": "Poster", "params": {"noise": 7}})).unwrap();
    let bytes = std::fs::read(&file).unwrap();
    crate::io::open_bytes(&mut app, &file, &bytes, Some(file.clone())).unwrap();
    assert!(app.ui.status.contains("tracing presets"), "{}", app.ui.status);
    pass(&mut app, &ctx);
    assert!(asking(&app));
    let _ = std::fs::remove_dir_all(dir);
}

/// Replace imports only the presets the question listed: a preset the first import added, then
/// changed or deleted while the question was open, stays as it is.
#[test]
fn replace_touches_only_the_presets_the_question_lists() {
    let (mut app, ctx) = windowed(Default::default());
    app.run("imageTrace.presets.save", json!({"name": "Poster", "params": {"noise": 40}})).unwrap();
    app.run("ui.tracingPresetsDialog", json!({})).unwrap();
    pass(&mut app, &ctx);
    let contents = br#"{"format": "vctracepresets", "version": 1, "presets": [{"name": "Poster", "params": {"noise": 7}}, {"name": "Ink", "params": {"noise": 8}}, {"name": "Fresh", "params": {}}]}"#;
    open_file(&mut app, contents).unwrap();
    pass(&mut app, &ctx);
    assert_eq!(saved_names(&app), ["Poster", "Ink", "Fresh"]);
    // While the question is open, Ink changes and Fresh is deleted.
    app.run("imageTrace.presets.save", json!({"name": "Ink", "params": {"noise": 50}})).unwrap();
    app.run("imageTrace.presets.delete", json!({"name": "Fresh"})).unwrap();
    let replace = dialog_id(REPLACE_KIND);
    app.dialogs().unwrap().with(|h| {
        h.set_json_field(&ctx, replace, "choice", json!("proceed")).unwrap();
        assert!(h.confirm_by_id(&ctx, replace));
    });
    pass(&mut app, &ctx);
    assert_eq!(app.session.trace_preset("Poster").unwrap().params.noise, 7, "the listed preset is replaced");
    assert_eq!(app.session.trace_preset("Ink").unwrap().params.noise, 50, "Ink keeps the change made while the question was open");
    assert_eq!(saved_names(&app), ["Poster", "Ink"], "Fresh stays deleted");
    assert_eq!(selected(&app).as_deref(), Some("Poster"));
}

#[test]
fn delayed_import_keeps_the_reopened_tracing_preset_managers_selection() {
    let (mut app, ctx) = windowed(Default::default());
    let files = Arc::new(ScriptedFiles::held());
    let host = app.host.with_files(files.clone());
    host.clone().install(&ctx);
    app.host = Arc::new(host);
    app.run("imageTrace.presets.save", json!({"name": "Poster", "params": {"noise": 7}})).unwrap();
    app.run("ui.tracingPresetsDialog", json!({})).unwrap();
    press(&mut app, &ctx, Action::Import);
    assert_eq!(files.open(), 1);

    let dialogs = app.dialogs().unwrap();
    assert!(dialogs.with(|host| host.cancel::<Manager>(&ctx)));
    app.run("ui.tracingPresetsDialog", json!({"selected": "6 Colors"})).unwrap();
    let contents =
        br#"{"format": "vctracepresets", "version": 1, "presets": [{"name": "Poster", "params": {"noise": 40}}, {"name": "Ink", "params": {}}]}"#;
    assert!(files.answer(Picked::Contents(vec![("picked.vctracepresets".into(), contents.to_vec())])).is_some());
    crate::file_asks::poll(&mut app);
    pass(&mut app, &ctx);
    assert_eq!(saved_names(&app), ["Poster", "Ink"], "the requested import still adds new presets");
    assert_eq!(selected(&app).as_deref(), Some("6 Colors"), "the reopened manager keeps its own selection");
    let replace = dialog_id(REPLACE_KIND);
    dialogs.with(|host| {
        assert!(host.is_open::<ReplacePresets>());
        assert_eq!(host.stack().parent(replace), None, "the duplicate question does not belong to the reopened manager");
        host.set_json_field(&ctx, replace, "choice", json!("proceed")).unwrap();
        assert!(host.confirm_by_id(&ctx, replace));
    });
    pass(&mut app, &ctx);
    assert_eq!(app.session.trace_preset("Poster").unwrap().params.noise, 40, "Replace still updates the saved preset");
    assert_eq!(selected(&app).as_deref(), Some("6 Colors"), "Replace leaves the reopened manager's selection alone");

    press(&mut app, &ctx, Action::Import);
    let current_pick = br#"{"format": "vctracepresets", "version": 1, "presets": [{"name": "Graphite", "params": {}}]}"#;
    assert!(files.answer(Picked::Contents(vec![("current.vctracepresets".into(), current_pick.to_vec())])).is_some());
    crate::file_asks::poll(&mut app);
    pass(&mut app, &ctx);
    assert_eq!(selected(&app).as_deref(), Some("Graphite"), "the current manager selects the preset it imported");
}

#[test]
fn a_file_with_a_fault_changes_nothing() {
    let dir = std::env::temp_dir().join(format!("vc-tracing-presets-bad-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("bad.vctracepresets");
    std::fs::write(
        &file,
        r#"{"format": "vctracepresets", "version": 1, "presets": [{"name": "Fine", "params": {}}, {"name": "Default", "params": {}}]}"#,
    )
    .unwrap();
    // The file is read no further than one byte past the limit.
    let read_head = |p: &str, max: usize| {
        use std::io::Read as _;
        assert_eq!(max, TRACE_PRESET_MAX_BYTES + 1);
        let mut bytes = vec![];
        std::fs::File::open(p).and_then(|f| f.take(max as u64).read_to_end(&mut bytes)).map_err(|e| e.to_string())?;
        Ok(bytes)
    };
    let (mut app, ctx) = windowed(crate::Services { read_head: Some(Box::new(read_head)), ..Default::default() });
    app.run("ui.tracingPresetsDialog", json!({})).unwrap();
    pass(&mut app, &ctx);
    let e = open_path(&mut app, &file.to_string_lossy()).unwrap_err();
    assert!(e.contains("built-in preset"), "{e}");
    pass(&mut app, &ctx);
    assert!(app.dialogs().is_some_and(|d| d.with(|h| h.is_open::<Manager>() && !h.is_open::<ReplacePresets>())), "no question");
    assert!(app.session.prefs.trace_presets.is_empty());
    // An opened file over the size limit is refused before its bytes are encoded for the import.
    let big = vec![b' '; TRACE_PRESET_MAX_BYTES + 1];
    let e = open_file(&mut app, &big).unwrap_err();
    assert!(e.contains("tracing presets file is larger than 4 MiB"), "{e}");
    let big_file = dir.join("big.vctracepresets");
    std::fs::write(&big_file, &big).unwrap();
    let e = open_path(&mut app, &big_file.to_string_lossy()).unwrap_err();
    assert!(e.contains("tracing presets file is larger than 4 MiB"), "{e}");
    assert!(app.session.prefs.trace_presets.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}
