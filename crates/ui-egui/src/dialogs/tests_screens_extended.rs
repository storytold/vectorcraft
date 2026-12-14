//! The extended options of Export for Screens (the File Handling preference
//! `exportForScreensExtended`), driven through the dialog with the panel harness: hidden while the
//! preference is off, and with it on Export Preset with Save and Delete, Folders, Insert, Start at,
//! the example file name and the format rows' Preset list.

use craft::ui::contract::Role;
use serde_json::{Value, json};

use super::tests_export;
use super::tests_screens::files_under;
use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;

/// The controls only the extended options show.
const EXTENDED: [&str; 7] = ["Export Preset:", "Save Preset…", "Delete Preset", "Folders:", "Insert", "Start at:", "Preset:"];

/// Export for Screens open on a desktop app with two 60×40 pt artboards, an ellipse on the first
/// and the files written before OK returns, with the extended options on or off.
fn panel(extended: bool) -> Panel {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    app.run("file.new", json!({"width": 60, "height": 40, "artboards": 2})).unwrap();
    app.run("shape.ellipse", json!({"x": 5, "y": 4, "width": 30, "height": 20})).unwrap();
    app.run("prefs.set", json!({"values": {"backgroundExport": false, "exportForScreensExtended": extended}})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1400.0, 1100.0));
    panel.app().run("file.exportForScreens", json!({})).unwrap();
    // An export the test does not mean to run stays in a folder of its own.
    tests_export::set(&mut panel.app(), "folder", json!(std::env::temp_dir().join(format!("vc-efs-ext-{}", std::process::id())).to_string_lossy()));
    panel.frame();
    panel
}

fn fields(panel: &Panel) -> Value {
    tests_export::fields(&panel.app())
}

fn set(panel: &Panel, key: &str, value: Value) {
    tests_export::set(&mut panel.app(), key, value);
}

/// Picks `entry` from the list named `list`.
fn choose(panel: &mut Panel, list: &str, entry: &str) {
    panel.click_role(list, Role::COMBO_BOX);
    panel.click(entry);
    panel.frame();
}

/// Replaces the text of the field of `role` named `name` with `text` and leaves it with Tab (Enter would export).
fn type_field(panel: &mut Panel, name: &str, role: Role, text: &str) {
    panel.click_role(name, role);
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text(text);
    panel.key(egui::Key::Tab, egui::Modifiers::NONE);
    panel.frame();
}

/// The example line's text, when the dialog shows one.
fn example(panel: &Panel) -> Option<String> {
    panel.texts().into_iter().map(|(t, _)| t).find(|t| t.starts_with("Example: "))
}

/// A temporary export folder for `tag`, empty.
fn folder(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("vc-efs-ext-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn the_extended_options_show_only_with_the_preference_on() {
    let off = panel(false);
    for name in EXTENDED {
        assert!(!off.shows(name), "{name} is hidden with the preference off");
    }
    assert_eq!(example(&off), None);
    assert!(off.shows("Filename Pattern"), "the standard controls stay");
    assert!(off.shows("Create Sub-folders"));

    let on = panel(true);
    for name in EXTENDED {
        assert!(on.shows(name), "{name} shows with the preference on");
    }
    assert!(on.shows("Filename Pattern"), "the filename pattern stays beside the extended options");
    assert!(!on.shows("Create Sub-folders"), "Folders takes the place of Create Sub-folders, so one control says where files go");
    assert_eq!(example(&on).as_deref(), Some("Example: 1x/Artboard-1.png"));
}

/// Turning the preference on while the dialog is open shows the extended options from the next frame.
#[test]
fn the_preference_applies_to_an_open_dialog() {
    let mut panel = panel(false);
    assert!(!panel.shows("Folders:"));
    panel.app().run("prefs.set", json!({"key": "exportForScreensExtended", "value": true})).unwrap();
    panel.frame();
    panel.frame();
    assert!(panel.shows("Folders:"));
}

/// Digital and Print saved with the Save button round-trip: picking one in Export Preset sets its rows again, and
/// Delete removes the saved preset applied last.
#[test]
fn saved_presets_round_trip_through_export_preset() {
    let mut panel = panel(true);
    assert!(!panel.enabled("Delete Preset"), "Delete waits for a saved preset");
    let digital = json!([{"format": "png", "scale": "1x", "suffix": ""}, {"format": "png", "scale": "2x", "suffix": "@2x"}]);
    let print = json!([{"format": "pdf", "scale": "1x", "suffix": "-print"}]);
    for (name, rows) in [("Digital", &digital), ("Print", &print)] {
        set(&panel, "formats", rows.clone());
        panel.click("Save Preset…");
        panel.click_role("Name:", Role::TEXT_INPUT);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(name);
        panel.click("Save");
        panel.frame();
        assert_eq!(fields(&panel)["exportPreset"], name);
    }
    let saved: Vec<String> = panel.app().session.prefs.screen_export_presets.iter().map(|p| p.name.clone()).collect();
    assert_eq!(saved, ["Digital", "Print"]);

    choose(&mut panel, "Export Preset:", "Digital");
    assert_eq!(fields(&panel)["formats"], digital, "Digital's rows come back");
    assert_eq!(fields(&panel)["exportPreset"], "Digital");
    choose(&mut panel, "Export Preset:", "Print");
    assert_eq!(fields(&panel)["formats"], print, "Print's rows come back");

    choose(&mut panel, "Export Preset:", "Custom");
    assert_eq!(fields(&panel)["exportPreset"], "", "Custom applies nothing");
    assert_eq!(fields(&panel)["formats"], print, "Custom keeps the rows");
    assert!(!panel.enabled("Delete Preset"));

    choose(&mut panel, "Export Preset:", "Print");
    assert!(panel.enabled("Delete Preset"));
    panel.click("Delete Preset");
    panel.frame();
    let saved: Vec<String> = panel.app().session.prefs.screen_export_presets.iter().map(|p| p.name.clone()).collect();
    assert_eq!(saved, ["Digital"]);
    assert_eq!(fields(&panel)["exportPreset"], "");
}

/// A built-in preset can be applied but not deleted.
#[test]
fn a_built_in_preset_is_not_deleted() {
    let mut panel = panel(true);
    let builtin = vectorcraft_engine::cmd::fileio::screen_export_builtin_presets().remove(0).name;
    choose(&mut panel, "Export Preset:", &builtin);
    assert_eq!(fields(&panel)["exportPreset"], builtin.as_str());
    assert!(!panel.enabled("Delete Preset"));
}

/// `ui.dialog.set` accepts each Folders mode and leaves the fields alone when it refuses a value.
#[test]
fn folders_accepts_only_known_modes() {
    let panel = panel(true);
    for mode in ["none", "rows", "format", "item", "itemFormat"] {
        tests_export::try_set(&mut panel.app(), "folders", json!(mode)).expect("the folder mode is set");
        assert_eq!(fields(&panel)["folders"], mode);
    }
    let before = fields(&panel);
    for bad in [json!("rows2"), json!(3), Value::Null] {
        assert!(tests_export::try_set(&mut panel.app(), "folders", bad.clone()).is_err(), "{bad} is refused");
        assert_eq!(fields(&panel), before, "{bad} leaves the fields unchanged");
    }
}

/// Each Folders mode writes the files into the folders it names.
#[test]
fn each_folders_mode_writes_its_folders() {
    let cases: [(&str, &[&str]); 5] = [
        ("All in One Folder", &["Artboard-1.png", "Artboard-1.svg", "Artboard-2.png", "Artboard-2.svg"]),
        ("By Size or Row", &["1x/Artboard-1.png", "1x/Artboard-2.png"]),
        ("By Format", &["png/Artboard-1.png", "png/Artboard-2.png", "svg/Artboard-1.svg", "svg/Artboard-2.svg"]),
        (
            "By Artboard or Item",
            &["Artboard-1/Artboard-1.png", "Artboard-1/Artboard-1.svg", "Artboard-2/Artboard-2.png", "Artboard-2/Artboard-2.svg"],
        ),
        (
            "By Item, Then Format",
            &["Artboard-1/png/Artboard-1.png", "Artboard-1/svg/Artboard-1.svg", "Artboard-2/png/Artboard-2.png", "Artboard-2/svg/Artboard-2.svg"],
        ),
    ];
    for (i, (mode, expected)) in cases.into_iter().enumerate() {
        let mut panel = panel(true);
        let dir = folder(&format!("folders-{i}"));
        set(&panel, "folder", json!(dir.to_string_lossy()));
        set(&panel, "formats", json!([{"format": "png", "scale": "1x", "suffix": ""}, {"format": "svg", "scale": "1x", "suffix": ""}]));
        choose(&mut panel, "Folders:", mode);
        panel.click("Export Artboard");
        panel.frame();
        let written = files_under(&dir);
        for file in expected {
            assert!(written.iter().any(|w| w == file), "{mode}: {file} in {written:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Insert adds its tokens to the end of the pattern, Start at sets the counter's first value, and the example names
/// the first file as the export then writes it.
#[test]
fn insert_and_start_at_name_the_files() {
    let mut panel = panel(true);
    for (index, name) in ["Cover", "Inside"].into_iter().enumerate() {
        panel.app().run("artboard.rename", json!({"index": index, "name": name})).unwrap();
    }
    let dir = folder("naming");
    set(&panel, "folder", json!(dir.to_string_lossy()));
    choose(&mut panel, "Folders:", "All in One Folder");
    for token in ["Artboard or Item Name", "Number (####)"] {
        panel.click("Insert");
        panel.click_menu_item(token);
    }
    assert_eq!(fields(&panel)["name"], "<name>####");
    type_field(&mut panel, "Start at:", Role::SPIN_BUTTON, "7");
    assert_eq!(fields(&panel)["counterStart"], 7);
    panel.frame();
    assert_eq!(example(&panel).as_deref(), Some("Example: Cover0007.png"));
    assert!(panel.announces("Example: Cover0007.png"), "a changed example is announced");
    panel.click("Export Artboard");
    panel.frame();
    assert_eq!(files_under(&dir), ["Cover0007.png", "Inside0008.png"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A Save As to a new name updates and announces a `<filename>` example without an edit to the export settings.
#[test]
fn the_example_follows_the_document_file_name() {
    let mut panel = panel(true);
    let dir = folder("saved");
    std::fs::create_dir_all(&dir).unwrap();
    set(&panel, "name", json!("<filename>"));
    set(&panel, "subfolders", json!(false));
    panel.frame();
    let path = dir.join("Brochure.vectorcraft");
    panel.app().session.execute("document.save", &json!({ "path": path.to_string_lossy() })).unwrap();
    panel.frame();
    if example(&panel).as_deref() != Some("Example: Brochure.png") {
        panel.frame();
    }
    assert_eq!(example(&panel).as_deref(), Some("Example: Brochure.png"));
    assert!(panel.announces("Example: Brochure.png"), "the new file name is announced");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A single-file PDF of both artboards is named after the document in the example, as the export names it.
#[test]
fn the_example_names_a_single_file_pdf_after_the_document() {
    let mut panel = panel(true);
    let title = panel.app().session.active().unwrap().doc.title.clone();
    set(&panel, "formats", json!([{"format": "pdf", "scale": "1x", "suffix": ""}]));
    set(&panel, "subfolders", json!(false));
    set(&panel, "pdfs", json!("single"));
    panel.frame();
    panel.frame();
    assert_eq!(example(&panel), Some(format!("Example: {title}.pdf")));
}

/// Start at takes whole numbers from 0 to 999,999; a larger number is held to the largest.
#[test]
fn start_at_keeps_to_its_range() {
    let mut panel = panel(true);
    type_field(&mut panel, "Start at:", Role::SPIN_BUTTON, "0");
    assert_eq!(fields(&panel)["counterStart"], 0);
    type_field(&mut panel, "Start at:", Role::SPIN_BUTTON, "5000000");
    assert_eq!(fields(&panel)["counterStart"], 999_999);
}

/// `ui.dialog.set` of `counterStart` takes a whole number from 0 to 999,999 and refuses anything else, leaving the
/// value as it was.
#[test]
fn counter_start_refuses_values_outside_its_range() {
    let panel = panel(true);
    tests_export::set(&mut panel.app(), "counterStart", json!(12));
    for bad in [json!(-1), json!(1_000_000), json!(2.5), json!("7"), Value::Null] {
        assert!(tests_export::try_set(&mut panel.app(), "counterStart", bad.clone()).is_err(), "{bad} is refused");
        assert_eq!(fields(&panel)["counterStart"], 12, "{bad} leaves the value");
    }
}

/// The Preset list sets the mobile or density rows as the iOS and Android buttons do; Custom keeps the rows.
#[test]
fn the_preset_list_sets_the_platform_rows() {
    let mut panel = panel(true);
    choose(&mut panel, "Preset:", "Mobile 1x/2x/3x");
    let f = fields(&panel);
    assert_eq!((&f["preset"], f["formats"].as_array().map(Vec::len)), (&json!("mobile"), Some(3)));
    assert_eq!((&f["subfolders"], &f["subfolderBy"]), (&json!(true), &json!("scale")));
    choose(&mut panel, "Preset:", "Custom");
    assert_eq!(fields(&panel)["preset"], "");
    assert_eq!(fields(&panel)["formats"], f["formats"], "Custom keeps the rows");
}
