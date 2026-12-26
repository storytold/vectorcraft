//! The extended options of Export for Screens (More Options, kept in the preference
//! `exportForScreensExtended`), driven through the dialog with the panel harness: hidden while the
//! preference is off, and with it on Export Preset with Save and Delete, Folders, Insert, Start at,
//! the example file name and the format rows' Preset list.

use std::time::Duration;

use craft::behavior::Mixed;
use craft::ui::{contract::Role, dialog::dialog_id};
use serde_json::{Value, json};

use super::export_for_screens::{ExportForScreensDialog, KIND};
use super::tests_export;
use super::tests_screens::files_under;
use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;

/// The controls only the extended options show.
const EXTENDED: [&str; 7] = ["Export Preset:", "Save Preset…", "Delete Preset", "Folders:", "Insert", "Start at:", "Preset:"];

/// Export for Screens open on a desktop app with two 60×40 pt artboards, an ellipse on the first
/// and the files written before OK returns, with the extended options on or off.
fn panel(extended: bool) -> Panel {
    panel_with(extended, 2, crate::Services::default())
}

fn panel_with(extended: bool, artboards: usize, services: crate::Services) -> Panel {
    panel_drawn(extended, artboards, services, crate::tests::picks::dialogs)
}

fn panel_drawn(extended: bool, artboards: usize, services: crate::Services, draw: fn(&mut VectorcraftApp, &mut egui::Ui)) -> Panel {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), services));
    app.run("file.new", json!({"width": 60, "height": 40, "artboards": artboards})).unwrap();
    app.run("shape.ellipse", json!({"x": 5, "y": 4, "width": 30, "height": 20})).unwrap();
    app.run("prefs.set", json!({"values": {"backgroundExport": false, "exportForScreensExtended": extended}})).unwrap();
    let mut panel = Panel::new(app, draw);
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

/// Whether the latest frame's status text has `text`, alone or joined to the other announcements it still holds.
fn announced(panel: &Panel, text: &str) -> bool {
    panel.statuses().iter().any(|status| status.contains(text))
}

/// How many times the dialog computed its example.
fn example_computations(panel: &Panel) -> usize {
    let dialogs = panel.app().dialogs().unwrap();
    dialogs.with(|host| host.get_mut_by_id::<ExportForScreensDialog>(dialog_id(KIND)).unwrap().example_computations)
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

/// Item folders and a counter start stay in use when More Options closes their controls, and the dialog says so. A
/// counter start is not in use without a counter in the filename pattern.
#[test]
fn a_closed_more_options_names_the_choices_still_in_use() {
    let mut panel = panel(true);
    let line = |panel: &Panel| panel.texts().into_iter().map(|(text, _)| text).find(|text| text.starts_with("In use from More Options"));
    set(&panel, "folders", json!("item"));
    set(&panel, "counterStart", json!(50));
    set(&panel, "name", json!("<name>-##"));
    panel.frame();
    assert_eq!(line(&panel), None, "the controls show the choices");
    panel.click("More Options");
    panel.frame();
    let shown = line(&panel).expect("a line for the closed controls");
    assert!(shown.contains("By Artboard or Item") && shown.contains("50"), "{shown}");
    assert!(panel.take_said().iter().any(|said| said.contains(&shown)), "the choices are announced as the controls close");
    set(&panel, "name", json!("<name>"));
    panel.frame();
    let shown = line(&panel).expect("a line for the folders");
    assert!(shown.contains("By Artboard or Item") && !shown.contains("50"), "{shown}");
    set(&panel, "folders", json!("format"));
    panel.frame();
    assert_eq!(line(&panel), None, "the standard controls show every choice");
}

/// Format Settings show in place of the options that More Options opens, so the button is dimmed there.
#[test]
fn more_options_is_dimmed_while_format_settings_show() {
    let mut panel = panel(false);
    for (settings, enabled) in [("", true), ("png", false), ("", true)] {
        set(&panel, "__settings", json!(settings));
        panel.frame();
        assert_eq!(panel.enabled("More Options"), enabled, "{settings:?}");
    }
}

/// With More Options closed, item folders select neither Scale nor Format, and a click on either one replaces them.
#[test]
fn scale_and_format_replace_item_folders_with_more_options_closed() {
    let on = Some(Mixed::Same(true));
    for (before, name, after) in [("item", "Scale", "rows"), ("item", "Format", "format"), ("itemFormat", "Scale", "rows")] {
        let mut panel = panel(false);
        set(&panel, "folders", json!(before));
        panel.frame();
        for radio in ["Scale", "Format"] {
            assert_eq!(panel.toggled_role(radio, Role::RADIO_BUTTON), Some(Mixed::Same(false)), "{before}: {radio}");
        }
        assert_eq!(fields(&panel)["folders"], before, "showing the controls keeps the folders");
        panel.click_role(name, Role::RADIO_BUTTON);
        panel.frame();
        assert_eq!(fields(&panel)["folders"], after, "{before}: {name}");
        assert_eq!(panel.toggled_role(name, Role::RADIO_BUTTON), on, "{before}: {name}");
        assert!(!panel.texts().iter().any(|(text, _)| text.starts_with("In use from More Options")), "{before}: {name}");
    }
}

/// More Options opens and closes the extended options, with a click and with Space, keeps the choices made in the
/// dialog, and the dialog opens the next time as it was left.
#[test]
fn more_options_opens_and_closes_the_extended_options_and_is_remembered() {
    const MORE: &str = "More Options";
    let mut panel = panel(false);
    assert_eq!(panel.toggled(MORE), Some(Mixed::Same(false)));
    set(&panel, "name", json!("<name>-kept"));
    panel.click(MORE);
    panel.frame();
    for name in EXTENDED {
        assert!(panel.shows(name), "{name} shows after a click on More Options");
    }
    assert_eq!(panel.toggled(MORE), Some(Mixed::Same(true)));
    assert_eq!(fields(&panel)["name"], "<name>-kept");
    assert!(panel.app().session.prefs.export_for_screens_extended);
    assert!(panel.app().take_prefs_changed(), "the host saves the preference now");

    panel.key(egui::Key::Escape, egui::Modifiers::NONE);
    panel.frame();
    assert!(!panel.shows(MORE), "Escape closes the dialog");
    panel.app().run("file.exportForScreens", json!({})).unwrap();
    panel.frame();
    assert!(panel.shows("Folders:"), "the dialog opens with the options it was left with");

    panel.focus(MORE);
    panel.key(egui::Key::Space, egui::Modifiers::NONE);
    panel.frame();
    assert!(!panel.shows("Folders:") && panel.shows("Create Sub-folders"));
    assert_eq!(panel.toggled(MORE), Some(Mixed::Same(false)));
    assert!(!panel.app().session.prefs.export_for_screens_extended);
}

/// A press of More Options sets the preference, and has it saved, when the dialog closes in the pass of the press.
#[test]
fn more_options_is_remembered_when_the_dialog_closes_in_the_same_pass() {
    /// Draws the dialogs as the window does, and cancels Export for Screens in the pass that clicks in it.
    fn closing_on_a_click(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        app.dialogs().unwrap().with(|host| {
            host.run(ui);
            if ui.input(|input| input.pointer.primary_clicked()) {
                assert!(host.cancel_by_id(ui.ctx(), dialog_id(KIND)), "the click finds the dialog open");
            }
        });
        super::host::pump(app, ui.ctx());
    }
    for before in [false, true] {
        let mut panel = panel_drawn(before, 2, crate::Services::default(), closing_on_a_click);
        // The setup sets the preference too.
        panel.app().take_prefs_changed();
        panel.click("More Options");
        assert!(!panel.shows("More Options"), "{before}: the dialog closed");
        assert_eq!(panel.app().session.prefs.export_for_screens_extended, !before, "{before}: the press is kept");
        assert!(panel.app().take_prefs_changed(), "{before}: the host saves the preference now");
    }
}

#[test]
fn save_preset_button_focuses_the_name_field() {
    let mut panel = panel(true);
    panel.click("Save Preset…");
    panel.frame();
    panel.frame();
    panel.type_text("Digital");
    panel.key(egui::Key::Tab, egui::Modifiers::NONE);
    assert_eq!(fields(&panel)["__savePreset"], "Digital");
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

/// The standard dialog's Format Presets menu: Custom, and the checked preset picked again, turn the preset off and
/// keep the rows, later changes included.
#[test]
fn the_format_presets_menu_turns_a_preset_off() {
    let mut panel = panel(false);
    let checked = |panel: &Panel, name: &str| panel.toggled(name) == Some(craft::behavior::Mixed::Same(true));
    let builtin = vectorcraft_engine::cmd::fileio::screen_export_builtin_presets().remove(0).name;
    let rows = json!([{"format": "png", "scale": "3x", "suffix": ""}]);
    for off in ["Custom", &builtin] {
        panel.click("Format Presets");
        assert!(checked(&panel, "Custom") && !checked(&panel, &builtin), "no preset is applied");
        panel.click(&builtin);
        panel.frame();
        assert_eq!(fields(&panel)["exportPreset"], builtin.as_str());
        assert_ne!(fields(&panel)["formats"], rows, "the preset sets its rows");
        set(&panel, "formats", rows.clone());

        panel.click("Format Presets");
        assert!(checked(&panel, &builtin) && !checked(&panel, "Custom"), "the applied preset is checked");
        panel.click(off);
        panel.frame();
        assert_eq!(fields(&panel)["exportPreset"], "", "{off} turns the preset off");
        assert_eq!(fields(&panel)["formats"], rows, "{off} keeps the rows");
    }
}

/// A preset deleted by a command while the dialog has it applied is turned off there and the rows stay, also when the
/// same batch saves another preset under its name.
#[test]
fn a_preset_deleted_by_a_command_is_turned_off_in_the_dialog() {
    let mut panel = panel(false);
    let pack = json!({"name": "Pack", "settings": {"formats": [{"format": "svg"}]}});
    let save = json!({"command": "document.exportPresets.save", "params": pack});
    let delete = json!({"command": "document.exportPresets.delete", "params": {"name": "Pack"}});
    for steps in [json!([delete]), json!([delete, save])] {
        panel.app().run("document.exportPresets.save", pack.clone()).unwrap();
        panel.frame();
        set(&panel, "exportPreset", json!("Pack"));
        assert_eq!(fields(&panel)["exportPreset"], "Pack");
        let rows = fields(&panel)["formats"].clone();
        panel.app().run("command.batch", json!({ "commands": steps })).unwrap();
        assert_eq!(fields(&panel)["exportPreset"], "", "{steps} turns the preset off");
        assert_eq!(fields(&panel)["formats"], rows, "{steps} keeps the rows");
    }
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
    assert!(announced(&panel, "Example: Cover0007.png"), "a changed example is announced");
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
    assert!(announced(&panel, "Example: Brochure.png"), "the new file name is announced");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_web_example_keeps_folders_only_with_a_zip() {
    let services = crate::Services { download: Some(Box::new(|_, _| Ok(()))), ..Default::default() };
    let mut panel = panel_with(true, 1, services);
    assert_eq!(example(&panel).as_deref(), Some("Example: Artboard-1.png"));

    set(&panel, "formats", json!([{"format": "png", "scale": "1x", "suffix": ""}, {"format": "png", "scale": "2x", "suffix": "@2x"}]));
    panel.frame();
    panel.frame();
    assert_eq!(example(&panel).as_deref(), Some("Example: 1x/Artboard-1.png"));
}

#[test]
fn the_example_reuses_its_result_until_the_settings_change() {
    // Keep other tests' plug-in and profile changes out of the computation count.
    if !crate::testing::in_own_process("dialogs::tests_screens_extended::the_example_reuses_its_result_until_the_settings_change") {
        return;
    }
    let mut panel = panel(true);
    set(&panel, "name", json!("<filename>-####"));
    panel.frame();
    panel.frame();
    let before = example(&panel).unwrap();
    let computed = example_computations(&panel);

    panel.frame();
    panel.frame();
    assert_eq!(example_computations(&panel), computed, "unchanged inputs reuse the example");

    set(&panel, "prefix", json!("Proof-"));
    panel.frame();
    panel.frame();
    assert_ne!(example(&panel).unwrap(), before);
    assert!(example_computations(&panel) > computed, "changed settings refresh the example");
}

#[test]
fn the_idle_example_wakes_for_installed_profiles_and_filename_time() {
    let panel = panel(true);
    set(&panel, "name", json!("<filename>-####"));
    let ctx = panel.ctx();
    let (repaint, repaints) = std::sync::mpsc::channel();
    ctx.set_repaint_observer(move |request| {
        if !request.delay.is_zero() {
            let _ = repaint.send(request.delay);
        }
    });
    // Pump the dialog without drawing widgets, whose own repaint requests are unrelated to the example.
    let frame = || {
        ctx.run_ui(egui::RawInput::default(), |ui| super::export_for_screens::pump(&mut panel.app(), ui.ctx())).textures_delta.clear();
        repaints.try_iter().min()
    };

    set(&panel, "formats", json!([{"format": "pdf", "scale": "1x", "suffix": ""}]));
    let _ = frame();
    let delay = frame();
    assert!(delay.is_some_and(|delay| delay <= Duration::from_secs(1)), "the PDF example wakes an idle window: {delay:?}");

    set(&panel, "formats", json!([{"format": "png", "scale": "1x", "suffix": ""}]));
    let _ = frame();
    assert_eq!(frame(), None, "the PNG example leaves the window idle");

    set(&panel, "name", json!("<filename>-<time>"));
    let _ = frame();
    let delay = frame();
    assert!(delay.is_some_and(|delay| delay <= Duration::from_secs(1)), "the time pattern wakes an idle window: {delay:?}");
}

#[test]
fn the_example_refreshes_when_its_cache_expires() {
    // Keep other tests' plug-in and profile changes out of the computation count.
    if !crate::testing::in_own_process("dialogs::tests_screens_extended::the_example_refreshes_when_its_cache_expires") {
        return;
    }
    let mut panel = panel(true);
    panel.frame();
    let before = example(&panel).unwrap();
    let computed = example_computations(&panel);

    panel.advance(0.5);
    panel.frame();
    assert_eq!(example_computations(&panel), computed, "a fresh example is reused");

    panel.advance(0.75);
    panel.frame();
    assert_eq!(example_computations(&panel), computed + 1, "expiry refreshes the example with the same inputs");
    assert!(!announced(&panel, &before), "expiry alone is silent");

    panel.advance(0.5);
    panel.frame();
    assert_eq!(example_computations(&panel), computed + 1, "the refreshed example is reused");
    assert_eq!(example(&panel).as_deref(), Some(before.as_str()));
    assert!(!announced(&panel, &before), "an unchanged example is silent after a refresh");
}

#[test]
fn a_clock_tick_announces_only_when_the_edit_changes_the_example_name() {
    if !crate::testing::in_own_process_without_env(
        "dialogs::tests_screens_extended::a_clock_tick_announces_only_when_the_edit_changes_the_example_name",
        &["SOURCE_DATE_EPOCH"],
    ) {
        return;
    }
    let mut panel = panel(true);
    let clock = std::sync::Arc::new(vectorcraft_engine::cmd::recovery::MemoryStore::without_locks());
    let time = 1_023_235_201;
    clock.set_now(time);
    panel.app().session.recovery.set_store(clock.clone());
    set(&panel, "name", json!("<artboard>-<time>"));
    set(&panel, "subfolders", json!(false));
    panel.frame();
    panel.frame();
    let before = example(&panel).unwrap();

    panel.app().run("shape.ellipse", json!({"x": 10, "y": 8, "width": 5, "height": 5})).unwrap();
    clock.set_now(time + 1);
    panel.frame();
    if example(&panel).as_deref() == Some(before.as_str()) {
        panel.frame();
    }
    let ticked = example(&panel).unwrap();
    assert_ne!(ticked, before, "the example shows the new time");
    assert!(!announced(&panel, &ticked), "an artwork edit and a clock tick are silent when only the time changes the name");

    panel.app().run("artboard.rename", json!({"index": 0, "name": "Cover"})).unwrap();
    clock.set_now(time + 2);
    panel.frame();
    if example(&panel).as_deref() == Some(ticked.as_str()) {
        panel.frame();
    }
    let renamed = example(&panel).unwrap();
    assert!(renamed.starts_with("Example: Cover-"));
    assert!(announced(&panel, &renamed), "a rename on a clock tick still announces the new example");

    let proof_time = 1_023_267_909; // 09:05:09 UTC
    clock.set_now(proof_time);
    set(&panel, "name", json!("Proof-<hh>"));
    panel.frame();
    panel.frame();
    assert_eq!(example(&panel).as_deref(), Some("Example: Proof-09.png"));

    set(&panel, "name", json!("Proof-<ss>"));
    clock.set_now(proof_time + 1);
    let seconds = "Example: Proof-10.png";
    panel.frame();
    if example(&panel).as_deref() != Some(seconds) {
        panel.frame();
    }
    assert_eq!(example(&panel).as_deref(), Some(seconds));
    assert!(announced(&panel, seconds), "the new pattern changes the name at the current reading");

    set(&panel, "includeBleed", json!(true));
    clock.set_now(proof_time + 2);
    let ticked = "Example: Proof-11.png";
    panel.frame();
    if example(&panel).as_deref() != Some(ticked) {
        panel.frame();
    }
    assert_eq!(example(&panel).as_deref(), Some(ticked));
    assert!(!announced(&panel, ticked), "a bleed setting edit is silent when only the time changes the name");
}

#[test]
fn renaming_the_first_artboard_announces_the_new_example() {
    let mut panel = panel(true);
    set(&panel, "name", json!("<artboard>"));
    set(&panel, "subfolders", json!(false));
    panel.frame();
    panel.frame();
    assert_eq!(example(&panel).as_deref(), Some("Example: Artboard 1.png"));

    panel.app().run("artboard.rename", json!({"index": 0, "name": "Cover"})).unwrap();
    let renamed = "Example: Cover.png";
    panel.frame();
    if example(&panel).as_deref() != Some(renamed) {
        panel.frame();
    }
    assert_eq!(example(&panel).as_deref(), Some(renamed));
    assert!(announced(&panel, renamed), "the frame showing the renamed artboard's example announces it");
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

#[test]
fn deleting_a_saved_pdf_preset_clears_the_example() {
    let mut panel = panel(true);
    panel.app().session.execute("pdf.preset.save", &json!({"name": "Proof"})).unwrap();
    set(&panel, "formats", json!([{"format": "pdf", "scale": "1x", "suffix": "", "preset": "Proof"}]));
    panel.frame();
    panel.frame();
    assert!(example(&panel).is_some_and(|line| line.ends_with(".pdf")));

    panel.app().session.execute("pdf.preset.delete", &json!({"name": "Proof"})).unwrap();
    panel.frame();
    panel.frame();
    assert_eq!(example(&panel), None, "the PDF row's preset no longer exists");
}

#[test]
fn replacing_a_saved_pdf_preset_with_incompatible_settings_clears_the_example() {
    let mut panel = panel(true);
    panel.app().session.execute("pdf.preset.save", &json!({"name": "Proof", "compatibility": "1.7"})).unwrap();
    set(&panel, "formats", json!([{"format": "pdf", "scale": "1x", "suffix": "", "preset": "Proof", "createLayers": true}]));
    panel.frame();
    panel.frame();
    assert!(example(&panel).is_some_and(|line| line.ends_with(".pdf")));

    panel.app().session.execute("pdf.preset.save", &json!({"name": "Proof", "preset": "PDF/X-1a:2001"})).unwrap();
    panel.frame();
    panel.frame();
    assert_eq!(example(&panel), None, "PDF/X-1a refuses the row's createLayers option");
}

#[test]
fn removing_a_pdf_preset_destination_clears_the_example() {
    if !crate::testing::in_own_process("dialogs::tests_screens_extended::removing_a_pdf_preset_destination_clears_the_example") {
        return;
    }
    let name = "Screens Proof CMYK";
    let dir = vectorcraft_testkit::TempDir::new("screens-example-profile");
    let path = dir.join("proof.icc");
    std::fs::write(&path, crate::testing::named_cmyk_profile(name)).unwrap();
    let mut panel = panel(true);
    assert_eq!(panel.app().run("color.loadProfile", json!({"path": path.to_str().unwrap()})).unwrap()["name"], name);
    let preset = json!({"name": "Proof", "output": {"conversion": "destination", "destination": name}});
    panel.app().session.execute("pdf.preset.save", &preset).unwrap();
    set(&panel, "formats", json!([{"format": "pdf", "scale": "1x", "suffix": "", "preset": "Proof"}]));
    panel.frame();
    panel.frame();
    assert!(example(&panel).is_some_and(|line| line.ends_with(".pdf")));

    let revision = panel.app().session.active().unwrap().revision;
    panel.app().run("color.removeProfile", json!({"name": name})).unwrap();
    assert_eq!(panel.app().session.active().unwrap().revision, revision, "the profile is used only by the preset");
    panel.frame();
    panel.frame();
    assert_eq!(example(&panel), None, "the PDF row's destination profile no longer exists");
}

#[test]
fn removing_an_exporter_plugin_clears_the_example() {
    use vectorcraft_plugins::wat as tpl;

    let mut panel = panel(true);
    let id = "test.ui.screens.example";
    let wasm = wat::parse_str(tpl::returning(&tpl::exporter(id, r#"["tse"]"#, "{}"), r#"{"dataBase64":"SGk="}"#)).unwrap();
    panel.app().run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm)})).unwrap();
    set(&panel, "formats", json!([{"format": format!("plugin.{id}"), "scale": "1x", "suffix": ""}]));
    panel.frame();
    panel.frame();
    let installed = example(&panel);

    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
    panel.frame();
    panel.frame();
    assert!(installed.is_some_and(|line| line.ends_with(".tse")));
    assert_eq!(example(&panel), None, "the row's exporter is no longer registered");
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
fn counter_start_accepts_only_whole_numbers_in_range() {
    let panel = panel(true);
    for (input, expected) in [(2.0, 2), (0.0, 0), (999_999.0, 999_999)] {
        tests_export::set(&mut panel.app(), "counterStart", json!(input));
        assert_eq!(fields(&panel)["counterStart"].as_u64(), Some(expected));
    }
    tests_export::set(&mut panel.app(), "counterStart", json!(12));
    for bad in [json!(-1), json!(1_000_000), json!(-1.0), json!(1_000_000.0), json!(2.5), json!("2"), Value::Null] {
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
