//! Print presets in the UI: the Print dialog's preset list and Save Preset…, and Edit → Print
//! Presets (New…, Edit…, Delete, Import…, Export…) with its preset editor, and `file.print` with
//! a preset's name.

use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::printpresets::DEFAULT_PRESET;

use super::preset_manager::{ManagerAction, ManagerEvent, PresetManager};
use super::tests_print::{confirm, fields, is_open, pump, set};
use crate::{Services, VectorcraftApp};

include!("../tests/support/dialogs/tests_print_presets.rs");

/// A manager button, as the manager files it; the pump carries it out.
fn press(app: &mut VectorcraftApp, act: ManagerAction) {
    let dialogs = app.dialogs().expect("the test app has a window");
    dialogs.with(|h| h.get_mut::<PresetManager>().expect("the manager is open").queue(ManagerEvent::Action(act)));
    pump(app);
}

/// The manager compares a saved preset with [Default], which is on A4 in a region that prints on A4: one on Letter
/// differs in Size alone, since Width and Height print only with custom paper.
#[test]
fn the_manager_lists_a_letter_preset_as_changed_in_an_a4_region() {
    use super::preset_manager::Detail;

    let mut app = new_app(Default::default());
    app.session.use_print_region(&craft::i18n::Region::from_tag("de-DE"));
    for (name, settings) in [("European", json!({})), ("American", json!({"media": "letter", "width": 612, "height": 792}))] {
        app.run("print.presets.save", json!({"name": name, "settings": settings})).unwrap();
    }
    let lines = |name: &str| -> Vec<String> {
        let details = super::print_presets::detail(&app, name);
        details.into_iter().filter_map(|d| if let Detail::Text(line) = d { Some(line) } else { None }).collect()
    };
    assert_eq!(lines("European"), Vec::<String>::new());
    let american = lines("American");
    assert_eq!(american.len(), 1, "{american:?}");
    assert!(american[0].ends_with(" Letter"), "{american:?}");
}

#[test]
fn the_manager_adds_edits_and_deletes_presets_through_the_editor() {
    // Edit → Print Presets works without a document too.
    let mut app = new_app(Default::default());
    assert!(crate::menus::menu_entries(&app).iter().any(|e| e.command.as_deref() == Some("ui.printPresetsDialog") && e.enabled));
    app.run("ui.printPresetsDialog", json!({})).unwrap();
    pump(&mut app);
    assert_eq!(fields(&app)["selected"], DEFAULT_PRESET);
    // [Default] can't be edited: New… starts a copy.
    assert!(app.run("ui.printPresetDialog", json!({"name": DEFAULT_PRESET})).is_err());
    app.run("ui.printPresetDialog", json!({"preset": DEFAULT_PRESET})).unwrap();
    pump(&mut app);
    assert_eq!(fields(&app)["name"], "Print Preset 1");
    set(&mut app, "name", json!("Tiled"));
    set(&mut app, "scaling", json!("tileFull"));
    confirm(&mut app);
    assert_eq!(fields(&app)["selected"], "Tiled", "back to the manager");
    // A new preset can't take a name in use; Edit… renames.
    app.run("ui.printPresetDialog", json!({"preset": "Tiled"})).unwrap();
    pump(&mut app);
    assert_eq!(fields(&app)["scaling"], "tileFull", "New… starts from the selected preset");
    set(&mut app, "name", json!("tiled"));
    confirm(&mut app);
    assert!(fields(&app).get("name").is_some(), "stays open on a taken name");
    app.run("ui.printPresetDialog", json!({"name": "Tiled"})).unwrap();
    pump(&mut app);
    set(&mut app, "name", json!("Posters"));
    set(&mut app, "overlap", json!(9));
    confirm(&mut app);
    let p = &app.session.prefs.print_presets;
    assert_eq!((p.len(), p[0].name.as_str(), p[0].settings.overlap), (1, "Posters", 9.0));
    // Delete selects the one above ([Default]).
    press(&mut app, ManagerAction::Delete);
    assert!(app.session.prefs.print_presets.is_empty());
    assert_eq!(fields(&app)["selected"], DEFAULT_PRESET);
    confirm(&mut app);
    assert!(!is_open(&app), "Close");
}

#[test]
fn presets_files_import_and_export() {
    let dir = std::env::temp_dir().join(format!("vc-printpresets-ui-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mine.vcprintpresets").to_string_lossy().to_string();
    let mut app = new_app(Default::default());
    let picker = crate::tests_picks::scripted(&mut app);
    app.services.write = Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
    app.run("print.presets.save", json!({"name": "Mine", "settings": {"copies": 2}})).unwrap();
    app.run("ui.printPresetsDialog", json!({"selected": "Mine"})).unwrap();
    pump(&mut app);
    press(&mut app, ManagerAction::Export);
    // The save panel suggests the preset's name.
    assert!(picker.requests().last().and_then(|r| r.file_name.as_deref()).is_some_and(|name| crate::io::has_dated_settings_filename(
        name,
        "Mine",
        "vcprintpresets"
    )));
    picker.answer_saved(&file, None);
    let ctx = app.ui_ctx.clone().expect("the test app has a window");
    crate::tests_picks::poll(&mut app, &ctx);
    // Opening the file imports it (also how the web's picked file arrives).
    let bytes = std::fs::read(&file).unwrap();
    crate::io::open_bytes(&mut app, &file, &bytes, Some(file.clone())).unwrap();
    let names: Vec<&str> = app.session.prefs.print_presets.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Mine", "Mine 2"]);
    assert_eq!(app.session.prefs.print_presets[1].settings.copies, 2);
    assert!(app.ui.status.contains("print presets"), "{}", app.ui.status);
    // The built-in preset's file is named without its brackets.
    app.run("ui.printPresetsDialog", json!({"selected": DEFAULT_PRESET})).unwrap();
    pump(&mut app);
    press(&mut app, ManagerAction::Export);
    assert!(picker.requests().last().and_then(|r| r.file_name.as_deref()).is_some_and(|name| crate::io::has_dated_settings_filename(
        name,
        "Default",
        "vcprintpresets"
    )));
    picker.cancel();
    let _ = std::fs::remove_dir_all(dir);
}

/// The manager lists a preset's changed choices by the names the Print dialog shows, not by their
/// ids.
#[test]
fn preset_differences_name_their_choices() {
    let mut app = new_app(Default::default());
    app.run("print.presets.save", json!({"name": "Proof", "settings": {"scaling": "tileFull", "color": {"intent": "perceptual"}}})).unwrap();
    let lines: Vec<String> = (vectorcraft_ui_dialogs::print_presets::SOURCE.detail)(&app, "Proof")
        .into_iter()
        .filter_map(|d| match d {
            super::preset_manager::Detail::Text(line) => Some(line),
            _ => None,
        })
        .collect();
    for (name, id) in [("Tile Full Pages", "tileFull"), ("Perceptual", "perceptual")] {
        assert!(lines.iter().any(|l| l.ends_with(name)), "{name:?} is not in {lines:?}");
        assert!(!lines.iter().any(|l| l.ends_with(id)), "{id:?} is in {lines:?}");
    }
}
