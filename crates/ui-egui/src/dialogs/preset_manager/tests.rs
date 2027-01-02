use serde_json::{Value, json};
use vectorcraft_engine::cmd::flatten::PRESET_FORMAT;

use super::*;
use crate::VectorcraftApp;
use crate::dialogs::flattener_presets;

/// The managers that take `{selected?}`: the command that opens each one, its dialog's key, the command that saves a
/// preset and the one that deletes it.
const MANAGERS: [(&str, &str, &str, &str); 4] = [
    ("ui.printPresetsDialog", "printPresets", "print.presets.save", "print.presets.delete"),
    ("ui.pdfPresetsDialog", "pdfPresets", "pdf.preset.save", "pdf.preset.delete"),
    ("ui.flattenerPresetsDialog", "flattenerPresets", "flattener.presets.save", "flattener.presets.delete"),
    ("ui.perspectivePresetsDialog", "perspectiveGridPresets", "perspective.presets.save", "perspective.presets.delete"),
];

/// An app with a window and a document.
fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app
}

/// The `selected` of the open manager `key`; `None` while no dialog is open.
fn selected(app: &VectorcraftApp, key: &str) -> Option<Value> {
    let dialog = app.dialogs().expect("a window").with(|h| h.open_dialogs().pop())?;
    assert_eq!(dialog.key.as_deref(), Some(key));
    dialog.fields.and_then(|fields| fields.get("selected").cloned())
}

/// A refused batch queues no Rename, so the saved preset keeps its name and nothing is saved.
#[test]
fn a_refused_batch_queues_nothing() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    app.run("flattener.presets.save", json!({"name": "Mine"})).unwrap();
    flattener_presets::open(&mut app, Some("Mine")).unwrap();
    crate::dialogs::batch::refused_in::<PresetManager>(&app, &[("name", json!("Renamed")), ("noSuchField", json!(1))]);
    let (name, events) = app.dialogs().unwrap().with(|h| h.get_mut::<PresetManager>().map(|m| (m.name.clone(), m.take_events()))).unwrap();
    assert_eq!(name.as_deref(), Some("Mine"));
    assert!(events.is_empty(), "{events:?}");
}

/// A `selected` that names no preset opens nothing. A saved preset's name opens the manager on it, in any case, and a
/// name left out or null opens it on a built-in preset.
#[test]
fn the_managers_refuse_a_name_that_no_preset_has() {
    for (open, key, save, _) in MANAGERS {
        let mut app = app();
        app.run(save, json!({"name": "Mine"})).unwrap();
        assert_eq!(app.run(open, json!({"selected": "Missing"})), Err(no_preset("Missing")), "{open}");
        assert_eq!(app.run(open, json!({"selected": 6})), Err("`selected` must be a string".to_owned()), "{open}");
        assert_eq!(selected(&app, key), None, "{open} opened nothing");

        app.run(open, json!({"selected": " mine "})).unwrap();
        assert_eq!(selected(&app, key), Some(json!("Mine")), "{open}");
        for default in [json!({}), json!({"selected": null})] {
            app.run(open, default).unwrap();
            let shown = selected(&app, key).expect("the manager is open");
            assert!(shown.as_str().is_some_and(|name| !name.is_empty() && name != "Mine"), "{open}: {shown}");
        }
    }
}

/// Without a window the commands are errors.
#[test]
fn the_managers_need_a_window() {
    for (open, ..) in MANAGERS {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        assert!(app.dialogs().is_none());
        assert_eq!(app.run(open, json!({})), Err("no window".to_owned()), "{open}");
    }
}

/// Opening a manager accepts built-in aliases. The open manager's field uses preset names.
#[test]
fn the_open_commands_accept_builtin_aliases() {
    for (open, key, alias, name) in [
        ("ui.printPresetsDialog", "printPresets", "default", "[Default]"),
        ("ui.pdfPresetsDialog", "pdfPresets", "default", "VectorCraft Default"),
        ("ui.flattenerPresetsDialog", "flattenerPresets", "high", "High Resolution"),
        ("ui.flattenerPresetsDialog", "flattenerPresets", " MeDiUm ", "Medium Resolution"),
        ("ui.flattenerPresetsDialog", "flattenerPresets", "low", "Low Resolution"),
    ] {
        let mut app = app();
        app.run(open, json!({"selected": alias})).unwrap();
        assert_eq!(selected(&app, key), Some(json!(name)));
        let set = |app: &mut VectorcraftApp, value: &str| {
            crate::testing::control_reply(app, "ui.dialog.set", json!({"dialog": "top", "field": "selected", "value": value}))["ok"].clone()
        };
        assert_eq!(set(&mut app, alias), json!(false));
        assert_eq!(set(&mut app, name), json!(true));
    }
}

/// The open manager takes a preset that a command saved since the last frame, refuses an unknown one, and shows the
/// preset it opened on once a command deleted the selected one.
#[test]
fn the_managers_follow_presets_that_commands_save_and_delete() {
    for (open, key, save, delete) in MANAGERS {
        let mut app = app();
        app.run(open, json!({})).unwrap();
        let first = selected(&app, key);
        app.run(save, json!({"name": "Mine"})).unwrap();
        let set = |app: &mut VectorcraftApp, name: &str| {
            crate::testing::control_reply(app, "ui.dialog.set", json!({"dialog": "top", "field": "selected", "value": name}))["ok"].clone()
        };
        assert_eq!(set(&mut app, "Mine"), json!(true), "{open}");
        assert_eq!(set(&mut app, "Missing"), json!(false), "{open}");
        assert_eq!(selected(&app, key), Some(json!("Mine")), "{open}");
        app.run(delete, json!({"name": "Mine"})).unwrap();
        crate::dialogs::host::sync(&mut app);
        assert_eq!(selected(&app, key), first, "{open}");
    }
}

/// Options set on one preset change that preset, also when another preset is selected between them, all before the
/// next frame.
#[test]
fn an_edit_keeps_its_preset_when_another_is_selected_before_the_next_frame() {
    let mut app = app();
    app.run("flattener.presets.save", json!({"name": "A", "balance": 70})).unwrap();
    app.run("flattener.presets.save", json!({"name": "B", "balance": 60, "lineArtPpi": 600})).unwrap();
    let mut expected_b = app.session.prefs.flattener_presets[1].clone();
    expected_b.options.balance = 10.0;
    flattener_presets::open(&mut app, Some("A")).unwrap();
    let ctx = app.ui_ctx.clone().expect("a window");
    let id = craft::ui::dialog::dialog_id("flattenerPresets");
    let edits = [("balance", json!(20)), ("selected", json!("B")), ("selected", json!("A")), ("lineArtPpi", json!(900))];
    for (field, value) in edits {
        crate::dialogs::host::sync(&mut app);
        app.dialogs().expect("a window").with(|h| h.set_json_field(&ctx, id, field, value)).unwrap();
    }
    let fields = [("selected".into(), json!("B")), ("balance".into(), json!(10))];
    app.dialogs().expect("a window").with(|h| h.set_json_fields(&ctx, id, &fields)).unwrap();
    pump(&mut app, &ctx);
    let [a, b] = app.session.prefs.flattener_presets.as_slice() else { panic!("two saved presets") };
    assert_eq!((a.name.as_str(), a.options.balance, a.options.line_art_ppi), ("A", 20.0, 900.0));
    assert_eq!(*b, expected_b);
    assert_eq!(selected(&app, "flattenerPresets"), Some(json!("B")));
}

#[test]
fn a_queued_option_edit_reports_a_deleted_preset() {
    let mut app = app();
    let name = "Mine";
    app.run("flattener.presets.save", json!({"name": name})).unwrap();
    flattener_presets::open(&mut app, Some(name)).unwrap();
    let ctx = app.ui_ctx.clone().expect("a window");
    let id = craft::ui::dialog::dialog_id(flattener_presets::KEY);
    app.dialogs().expect("a window").with(|h| h.set_json_field(&ctx, id, "balance", json!(20))).unwrap();
    app.run("flattener.presets.delete", json!({"name": name})).unwrap();
    pump(&mut app, &ctx);
    assert_eq!(app.ui.status, no_preset(name));
    assert!(app.session.prefs.flattener_presets.is_empty());
}

#[test]
fn an_import_selects_its_preset_while_a_queued_edit_updates_the_original() {
    let mut app = app();
    let picker = crate::tests_picks::scripted(&mut app);
    let name = "Mine";
    let edited_balance = 20.0;
    app.run("flattener.presets.save", json!({"name": name, "balance": 70})).unwrap();
    let exported = app.run("flattener.presets.export", json!({"names": [name]})).unwrap();
    let bytes = exported["data"].as_str().unwrap().as_bytes();
    let mut expected_import = app.session.prefs.flattener_presets[0].clone();
    let mut expected_original = expected_import.clone();
    expected_original.options.balance = edited_balance;
    expected_import.name = format!("{name} 2");

    flattener_presets::open(&mut app, Some(name)).unwrap();
    let ctx = app.ui_ctx.clone().expect("a window");
    let id = craft::ui::dialog::dialog_id(flattener_presets::KEY);
    let dialogs = app.dialogs().expect("a window");
    dialogs.with(|h| h.get_mut_by_id::<PresetManager>(id).unwrap().queue(ManagerEvent::Action(ManagerAction::Import)));
    pump(&mut app, &ctx);
    assert_eq!(picker.requests().len(), 1, "Import requested a file");
    dialogs.with(|h| h.set_json_field(&ctx, id, "balance", json!(edited_balance))).unwrap();
    picker.answer_contents(&[(&format!("mine.{PRESET_FORMAT}"), bytes)]);
    crate::tests_picks::poll(&mut app, &ctx);
    pump(&mut app, &ctx);

    assert_eq!(selected(&app, flattener_presets::KEY), Some(json!(expected_import.name)));
    assert_eq!(app.session.prefs.flattener_presets, [expected_original, expected_import]);
}

/// Import… of a file with an option that no preset has shows the option in the status bar.
#[test]
fn an_import_shows_the_unknown_options_of_the_file() {
    let mut app = app();
    let picker = crate::tests_picks::scripted(&mut app);
    flattener_presets::open(&mut app, None).unwrap();
    let ctx = app.ui_ctx.clone().expect("a window");
    let id = craft::ui::dialog::dialog_id(flattener_presets::KEY);
    let dialogs = app.dialogs().expect("a window");
    dialogs.with(|h| h.get_mut_by_id::<PresetManager>(id).unwrap().queue(ManagerEvent::Action(ManagerAction::Import)));
    pump(&mut app, &ctx);
    let file = json!({"format": PRESET_FORMAT, "presets": [{"name": "Press", "options": {"balance": 40, "overprintMode": 1}}]}).to_string();
    picker.answer_contents(&[(&format!("press.{PRESET_FORMAT}"), file.as_bytes())]);
    crate::tests_picks::poll(&mut app, &ctx);
    pump(&mut app, &ctx);

    assert_eq!(selected(&app, flattener_presets::KEY), Some(json!("Press")));
    // Each part is translated by itself.
    let parts = app.status_parts();
    let [added, unknown] = parts.as_slice() else { panic!("the imported presets and one warning: {parts:?}") };
    assert!(added.contains("Press") && !added.contains("overprintMode"), "{added}");
    assert!(unknown.contains("`overprintMode`"), "{unknown}");
}

/// Selecting the same preset while a rename is queued keeps later edits on the renamed preset.
#[test]
fn reselecting_the_same_preset_keeps_edits_after_a_rename() {
    let mut app = app();
    app.run("flattener.presets.save", json!({"name": "Mine", "balance": 70})).unwrap();
    flattener_presets::open(&mut app, Some("Mine")).unwrap();
    let ctx = app.ui_ctx.clone().expect("a window");
    let id = craft::ui::dialog::dialog_id("flattenerPresets");
    let fields = [("name".into(), json!("Renamed")), ("selected".into(), json!(" mine ")), ("balance".into(), json!(20))];
    app.dialogs().expect("a window").with(|h| h.set_json_fields(&ctx, id, &fields)).unwrap();
    pump(&mut app, &ctx);
    let [preset] = app.session.prefs.flattener_presets.as_slice() else { panic!("one saved preset") };
    assert_eq!((preset.name.as_str(), preset.options.balance), ("Renamed", 20.0));
    assert_eq!(selected(&app, "flattenerPresets"), Some(json!("Renamed")));
}

/// A refused batch takes back its selection and its option, and the next frame changes no preset.
#[test]
fn a_refused_batch_takes_back_a_selection_and_an_option() {
    let mut app = app();
    app.run("flattener.presets.save", json!({"name": "A", "balance": 70})).unwrap();
    app.run("flattener.presets.save", json!({"name": "B", "balance": 60})).unwrap();
    let saved = app.session.prefs.flattener_presets.clone();
    flattener_presets::open(&mut app, Some("A")).unwrap();
    let batch = [("balance", json!(20)), ("selected", json!("B")), ("balance", json!(10)), ("noSuchField", json!(1))];
    crate::dialogs::batch::refused_in::<PresetManager>(&app, &batch);
    let ctx = app.ui_ctx.clone().expect("a window");
    pump(&mut app, &ctx);
    assert_eq!(selected(&app, flattener_presets::KEY), Some(json!("A")));
    assert_eq!(app.session.prefs.flattener_presets, saved);
}

/// The preset editors open nothing for a new preset that starts from a preset that does not exist.
#[test]
fn the_preset_editors_refuse_an_unknown_base() {
    let mut app = app();
    for command in ["ui.printPresetDialog", "ui.pdfPresetDialog"] {
        let refusal = app.run(command, json!({"preset": "Missing"})).unwrap_err();
        assert!(refusal.contains("Missing"), "{command}: {refusal}");
        assert_eq!(app.dialogs().expect("a window").with(|h| h.open_dialogs().len()), 0, "{command}");
    }
}

/// The dialogs beside the managers refuse a name of the wrong type too, and open nothing.
#[test]
fn dialogs_refuse_a_name_that_is_not_a_string() {
    let mut app = app();
    for (command, param) in [
        ("ui.brushOptions", "name"),
        ("ui.graphicStyleOptions", "name"),
        ("ui.symbolOptions", "name"),
        ("ui.newSwatch", "group"),
        ("ui.printPresetDialog", "name"),
        ("ui.printPresetDialog", "preset"),
        ("ui.pdfPresetDialog", "name"),
        ("ui.pdfPresetDialog", "preset"),
    ] {
        assert_eq!(app.run(command, json!({param: 42})), Err(format!("`{param}` must be a string")), "{command}");
        assert_eq!(app.dialogs().expect("a window").with(|h| h.open_dialogs().len()), 0, "{command}");
    }
}

/// New Color Group refuses `swatches` that is not an array of names, and opens nothing.
#[test]
fn a_new_color_group_requires_an_array_of_swatch_names() {
    let mut app = app();
    for swatches in [json!(42), json!(["Red", 42])] {
        assert_eq!(app.run("ui.newColorGroup", json!({"swatches": swatches})), Err("`swatches` must be an array of strings".to_owned()));
        assert!(app.dialogs().expect("a window").with(|h| h.open_dialogs().is_empty()));
    }
}
