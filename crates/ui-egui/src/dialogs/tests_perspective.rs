//! Perspective Grid dialogs: Define Grid, the presets manager and the tool options.

use craft::ui::dialog::{DialogHost, HeldOk, dialog_id};
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_tools::distort::perspective::PerspectiveGrid;

use super::perspective_grid::GridDialog;
use crate::VectorcraftApp;

include!("../tests/support/dialogs/tests_perspective.rs");

#[test]
fn define_grid_applies_only_to_the_document_where_it_opened() {
    let mut app = app();
    app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
    let destination = app.session.active().unwrap();
    let destination_uid = destination.uid;
    let destination_undo = destination.history.undo.len();
    let destination_grid = grid(&app);
    app.run("document.activate", json!({"index": 0})).unwrap();
    let source_uid = app.session.active().unwrap().uid;
    app.run("ui.perspectiveGridDialog", json!({})).unwrap();
    set(&mut app, "rightColor", json!("#112233")).unwrap();
    let ctx = window(&app);
    let id = dialog_id(super::perspective_grid::KIND);
    host(&app, |h| {
        assert!(!h.confirm_by_id(&ctx, id));
        assert_eq!(h.held_state(id), Some(HeldOk::Waiting));
    });

    app.run("document.activate", json!({"index": 1})).unwrap();
    super::perspective_grid::pump(&mut app, &ctx);
    assert_eq!(app.session.active().unwrap().uid, destination_uid);
    assert_eq!(grid(&app), destination_grid, "the first document's draft leaves the active grid alone");
    assert_eq!(app.session.active().unwrap().history.undo.len(), destination_undo);
    assert!(matches!(host(&app, |h| h.held_state(id)), Some(HeldOk::Refused(_))));

    app.run("document.activate", json!({"index": 0})).unwrap();
    assert_eq!(app.session.active().unwrap().uid, source_uid);
    ok(&mut app);
    assert_eq!(kind(&app), None);
    assert_eq!(grid(&app).right_color.hex(), "#112233");
}

#[test]
fn define_grid_loads_and_saves_presets() {
    let mut app = app();
    app.run("ui.perspectiveGridDialog", json!({})).unwrap();
    frame(&mut app);
    assert_eq!(field(&app, "name"), json!("[2P-Normal View]"));
    // Choosing a preset keeps its name while the fields are its; a changed field makes the fields [Custom].
    set(&mut app, "angle", json!(20)).unwrap();
    frame(&mut app);
    assert_eq!(field(&app, "name"), json!(""));
    // Save Preset… asks for a name; OK saves the fields and comes back to Define Grid on it.
    let id = dialog_id(super::perspective_grid::KIND);
    host(&app, |h| h.get_mut_by_id::<GridDialog>(id).expect("Define Grid is open").start_save());
    set(&mut app, "name", json!("Shallow")).unwrap();
    frame(&mut app);
    ok(&mut app);
    assert_eq!(kind(&app).as_deref(), Some(super::perspective_grid::KIND));
    assert_eq!(field(&app, "name"), json!("Shallow"));
    assert_eq!(app.session.prefs.perspective_presets[0].angle, 20.0);
    assert_eq!(host(&app, |h| h.held_state(id)), None, "back in Define Grid, nothing is held");
    // The fields are the saved preset's, and OK now names the grid.
    frame(&mut app);
    assert_eq!(field(&app, "name"), json!("Shallow"), "the fields are the saved preset's");
    ok(&mut app);
    assert_eq!(grid(&app).name, "Shallow");
    assert_eq!(app.session.prefs.perspective_presets.len(), 1, "Define Grid saves no preset");
    // View › Perspective Grid › Save Grid as Preset…: the grid under a new name.
    app.run("ui.savePerspectivePreset", json!({})).unwrap();
    assert_eq!(field(&app, "name"), json!("Perspective Preset 1"));
    frame(&mut app);
    ok(&mut app);
    assert_eq!(kind(&app), None);
    assert_eq!(app.session.prefs.perspective_presets.len(), 2);
    // A name the presets cannot take is refused: the dialog stays, and says why.
    app.run("ui.savePerspectivePreset", json!({})).unwrap();
    set(&mut app, "name", json!("[2P-Normal View]")).unwrap();
    let id = dialog_id(super::perspective_grid::KIND);
    ok(&mut app);
    assert_eq!(kind(&app).as_deref(), Some(super::perspective_grid::KIND));
    assert!(matches!(host(&app, |h| h.held_state(id)), Some(HeldOk::Refused(_))));
    assert_eq!(app.session.prefs.perspective_presets.len(), 2);
}

#[test]
fn the_presets_manager_creates_edits_and_deletes_presets() {
    use super::perspective_presets::{self, Action};
    let mut app = app();
    app.run("ui.perspectivePresetsDialog", json!({"selected": "[3P-Normal View]"})).unwrap();
    frame(&mut app);
    let press = |app: &mut VectorcraftApp, act: Action, current: &str| {
        perspective_presets::run(app, act, current).unwrap();
        frame(app);
    };
    // New… opens the editor on a copy of the selected preset; its OK comes back here.
    press(&mut app, Action::New, "[3P-Normal View]");
    assert_eq!((kind(&app).as_deref(), field(&app, "kind")), (Some(super::perspective_grid::KIND), json!(3)));
    set(&mut app, "name", json!("Canyon")).unwrap();
    set(&mut app, "opacity", json!(90)).unwrap();
    ok(&mut app);
    assert_eq!((kind(&app).as_deref(), field(&app, "selected")), (Some(perspective_presets::KIND), json!("Canyon")));
    // Edit… renames it.
    press(&mut app, Action::Edit, "Canyon");
    set(&mut app, "name", json!("Gorge")).unwrap();
    ok(&mut app);
    assert_eq!(field(&app, "selected"), json!("Gorge"));
    assert_eq!(app.session.prefs.perspective_presets.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Gorge"]);
    assert_eq!(app.session.prefs.perspective_presets[0].opacity, 90.0);
    // Its type's menu lists it in a slot, which applies it.
    assert_eq!(crate::menus::dynamic_label(&app, "ui.perspectiveUserPreset3.1", ""), "Gorge");
    assert!(
        ["ui.perspectiveUserPreset3.2", "ui.perspectiveUserPreset2.1"]
            .iter()
            .all(|id| crate::menus::shown_state(&app, id, &serde_json::Value::Null).is_none())
    );
    app.run("ui.perspectiveUserPreset3.1", json!({})).unwrap();
    assert_eq!(grid(&app).name, "Gorge");
    // Delete selects the one above it.
    press(&mut app, Action::Delete, "Gorge");
    assert!(app.session.prefs.perspective_presets.is_empty());
    assert_eq!(field(&app, "selected"), json!("[3P-Low View]"));
    assert!(app.run("ui.perspectiveUserPreset3.1", json!({})).is_err());
}

/// The Save Grid as Preset and preset editor requests in docs/control-protocol.md that the test sends.
const CONTROL_PRESETS: [&str; 3] = [
    "Define Grid, Save Grid as Preset and the preset editor list the same fields in `ui.inspect`, which does not say which one is open; a client knows from the request that opened the dialog.",
    "(`ui.savePerspectivePreset`) opens the same dialog with `name` a new preset name; OK saves and closes",
    "open the preset editor (`perspectiveGrid` with `name` the preset's name; Edit… renames the preset when `name` changes)",
];

/// Save Grid as Preset and the preset editor as docs/control-protocol.md describes them, answered with requests
/// sent as an agent sends them: both list the grid's fields and no mode, `name` names the saved preset, and in the
/// editor a new `name` renames it.
#[test]
fn the_documented_perspective_preset_requests_save_and_rename_presets() {
    use super::perspective_presets::{self, Action};
    crate::testing::assert_documented("docs/control-protocol.md", include_str!("../../../../docs/control-protocol.md"), &CONTROL_PRESETS);
    let send = |app: &mut VectorcraftApp, method: &str, params: Value| {
        let r = crate::testing::control_reply(app, method, params.clone());
        assert_eq!(r["ok"], true, "{method} {params} is refused: {r}");
    };
    let listed = |app: &VectorcraftApp| {
        let ctx = window(app);
        crate::control::inspect(app, &ctx)["dialogs"].as_array().and_then(|d| d.last().cloned()).expect("a dialog is listed")
    };
    let mut app = app();
    app.run("ui.savePerspectivePreset", json!({})).unwrap();
    frame(&mut app);
    let save = listed(&app);
    assert_eq!(save["key"], json!(super::perspective_grid::KIND), "{save}");
    let name = save["fields"]["name"].as_str().expect("the suggested preset name is a string");
    assert!(!name.is_empty(), "{save}");
    assert!(app.session.perspective_presets().iter().all(|preset| preset.name != name), "{save}");
    for mode in ["__mode", "__from", "__original"] {
        assert!(save["fields"].get(mode).is_none(), "Save Grid as Preset lists no `{mode}`: {save}");
    }
    send(&mut app, "ui.dialog.set", json!({"field": "name", "value": "Deep"}));
    send(&mut app, "ui.dialog.confirm", json!({}));
    assert_eq!(kind(&app), None, "OK saves and closes");
    assert_eq!(app.session.prefs.perspective_presets.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Deep"]);
    // Edit… in the presets manager opens the editor on the preset; a new `name` renames it.
    app.run("ui.perspectivePresetsDialog", json!({"selected": "Deep"})).unwrap();
    frame(&mut app);
    perspective_presets::run(&mut app, Action::Edit, "Deep").unwrap();
    frame(&mut app);
    let edit = listed(&app);
    assert_eq!((edit["key"].clone(), edit["fields"]["name"].clone()), (json!(super::perspective_grid::KIND), json!("Deep")), "{edit}");
    assert_eq!(
        edit["fields"].as_object().map(|f| f.keys().cloned().collect::<Vec<_>>()),
        save["fields"].as_object().map(|f| f.keys().cloned().collect::<Vec<_>>()),
        "the editor lists the same fields as Save Grid as Preset"
    );
    send(&mut app, "ui.dialog.set", json!({"field": "name", "value": "Deeper"}));
    send(&mut app, "ui.dialog.confirm", json!({}));
    assert_eq!(kind(&app).as_deref(), Some(perspective_presets::KIND), "the editor's OK returns to the presets");
    assert_eq!(app.session.prefs.perspective_presets.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Deeper"]);
}

/// Export… suggests the selected preset's name as the file name, a built-in one's without its brackets.
#[test]
fn the_presets_manager_exports_to_a_file_named_after_the_preset() {
    use super::perspective_presets::{self, Action};
    let mut app = app();
    let picker = crate::tests_picks::scripted(&mut app);
    app.run("perspective.presets.save", json!({"name": "Street"})).unwrap();
    app.run("ui.perspectivePresetsDialog", json!({"selected": "Street"})).unwrap();
    frame(&mut app);
    for (preset, stem) in [("Street", "Street"), ("[2P-High View]", "2P-High View")] {
        perspective_presets::run(&mut app, Action::Export, preset).unwrap();
        assert!(
            picker.requests().last().and_then(|r| r.file_name.as_deref()).is_some_and(|name| crate::io::has_dated_settings_filename(
                name,
                stem,
                "vcperspective"
            )),
            "{preset}"
        );
        picker.cancel();
        frame(&mut app);
    }
}

#[test]
fn the_presets_manager_imports_browser_contents_and_desktop_paths() {
    use super::perspective_presets::{self, Action};
    use vectorcraft_engine::cmd::perspgrid::PRESET_FORMAT;

    let mut app = app();
    let picker = crate::tests_picks::scripted(&mut app);
    let ctx = window(&app);
    let fixture = |name: &str| json!({"format": PRESET_FORMAT, "presets": [{"name": name}]}).to_string();
    app.run("ui.perspectivePresetsDialog", json!({})).unwrap();
    let default = "[1P-Normal View]";

    perspective_presets::run(&mut app, Action::Import, default).unwrap();
    picker.answer_contents(&[("Browser.vcperspective", fixture("Browser").as_bytes())]);
    crate::tests_picks::poll(&mut app, &ctx);
    assert!(app.session.perspective_preset("Browser").is_some(), "the selected browser file adds its preset");
    assert_eq!(field(&app, "selected"), json!("Browser"));

    let dir = vectorcraft_testkit::TempDir::new("perspective-presets-picker");
    let file = dir.join("Desktop.vcperspective");
    std::fs::write(&file, fixture("Desktop")).unwrap();
    perspective_presets::run(&mut app, Action::Import, "Browser").unwrap();
    picker.answer(&[file.to_str().unwrap()]);
    crate::tests_picks::poll(&mut app, &ctx);
    assert!(app.session.perspective_preset("Desktop").is_some(), "the selected desktop file adds its preset");
    assert_eq!(field(&app, "selected"), json!("Desktop"));

    perspective_presets::run(&mut app, Action::Import, "Desktop").unwrap();
    picker.cancel();
    crate::tests_picks::poll(&mut app, &ctx);
    assert_eq!(app.session.prefs.perspective_presets.len(), 2);
    assert_eq!(field(&app, "selected"), json!("Desktop"));
}

#[test]
fn a_late_perspective_import_leaves_the_reopened_managers_selection_alone() {
    use super::perspective_presets::{self, Action, KIND};
    use vectorcraft_engine::cmd::perspgrid::PRESET_FORMAT;

    let mut app = app();
    let picker = crate::tests_picks::scripted(&mut app);
    let ctx = window(&app);
    let preset = |name: &str| json!({"format": PRESET_FORMAT, "presets": [{"name": name}]}).to_string();
    app.run("ui.perspectivePresetsDialog", json!({})).unwrap();
    perspective_presets::run(&mut app, Action::Import, "[1P-Normal View]").unwrap();
    assert_eq!(picker.requests().len(), 1);
    assert!(host(&app, |h| h.cancel_by_id(&ctx, dialog_id(KIND))));
    let selected = "[2P-Normal View]";
    app.run("ui.perspectivePresetsDialog", json!({"selected": selected})).unwrap();
    picker.answer_contents(&[("First.vcperspective", preset("First").as_bytes())]);
    crate::tests_picks::poll(&mut app, &ctx);
    assert!(app.session.perspective_preset("First").is_some(), "the file still imports into saved presets");
    assert_eq!(field(&app, "selected"), json!(selected), "the reopened manager keeps its choice");

    perspective_presets::run(&mut app, Action::Import, selected).unwrap();
    picker.answer_contents(&[("Second.vcperspective", preset("Second").as_bytes())]);
    crate::tests_picks::poll(&mut app, &ctx);
    assert!(app.session.perspective_preset("Second").is_some());
    assert_eq!(field(&app, "selected"), json!("Second"), "the current manager selects its own import");
}
