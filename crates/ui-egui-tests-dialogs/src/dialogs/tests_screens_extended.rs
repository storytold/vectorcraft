//! The extended options of Export for Screens (the File Handling preference
//! `exportForScreensExtended`), driven through the dialog with the panel harness: hidden while the
//! preference is off, and with it on Export Preset with Save and Delete, Folders, Insert, Start at,
//! the example file name and the format rows' Preset list.

use craft::behavior::Mixed;
use craft::ui::contract::Role;
use serde_json::{Value, json};

use super::tests_export;
use super::tests_screens::files_under;
use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;

include!("../../../ui-egui/src/tests/support/dialogs/tests_screens_extended.rs");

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

/// Export for Screens open on a document whose layers are, from the front: Hidden (off), Second with a square and the
/// sublayer Inner with another, and Layer 1 with an ellipse → the dialog, and the ids of Second, Inner and Layer 1.
fn layered(extended: bool) -> (Panel, [u64; 3]) {
    let mut panel = panel(extended);
    let ids = {
        let app = &mut *panel.app();
        tests_export::cancel(app);
        let layer = |app: &mut VectorcraftApp, id: &str, name: &str| app.run(id, json!({"name": name})).unwrap()["id"].as_u64().unwrap();
        let square = |app: &mut VectorcraftApp, x: i32| app.run("shape.rectangle", json!({"x": x, "y": 25, "width": 6, "height": 6})).unwrap();
        let first = app.session.active().unwrap().doc.layers[0].id.0;
        let second = layer(app, "layer.new", "Second");
        square(app, 40);
        let inner = layer(app, "layer.newSublayer", "Inner");
        app.run("layer.setCurrent", json!({"id": inner})).unwrap();
        square(app, 50);
        app.run("layer.setCurrent", json!({"id": second})).unwrap();
        let hidden = layer(app, "layer.new", "Hidden");
        square(app, 10);
        app.run("layer.setProps", json!({"id": hidden, "visible": false})).unwrap();
        // A layer of a group whose objects are hidden has nothing to export either.
        let hollow = layer(app, "layer.new", "Hollow");
        let ids = [20, 28].map(|x| square(app, x)["id"].clone());
        app.run("object.group", json!({"ids": ids})).unwrap();
        app.run("object.setProps", json!({"ids": ids, "visible": false})).unwrap();
        let outline = layer(app, "layer.new", "Mask Only");
        let art = square(app, 10)["id"].clone();
        let mask = square(app, 20)["id"].clone();
        let group = app.run("object.clippingMask.make", json!({"ids": [art, mask]})).unwrap()["id"].as_u64().unwrap();
        app.session
            .edit("Leave the clipping path alone", |doc, _| {
                let group = doc.node_mut(vectorcraft_doc::NodeId(group)).unwrap();
                let clip = group.clipping_path().unwrap().id;
                group.children_mut().unwrap().retain(|n| n.id == clip);
                Ok(())
            })
            .unwrap();
        for (id, name) in [(hollow, "Hollow"), (outline, "Mask Only")] {
            let e = app.session.execute("document.exportForScreens", &json!({"layers": [id], "formats": [{"format": "png"}]})).unwrap_err();
            assert!(e.to_string().contains(&format!("layer `{name}` has no art to export")), "{e}");
        }
        app.run("file.exportForScreens", json!({})).unwrap();
        [second, inner, first]
    };
    panel.frame();
    panel.frame();
    (panel, ids)
}

/// With More Options, the Layers tab lists the visible layers with art, and OK writes a file of each checked one at the
/// size of its artboard.
#[test]
fn the_layers_tab_writes_a_file_of_each_checked_layer() {
    let (mut panel, [second, inner, first]) = layered(true);
    let checked = |fields: Value| [second, inner, first].map(|id| fields["layers"].as_array().unwrap().contains(&json!(id)));
    assert_eq!(checked(fields(&panel)), [true, false, true], "the layers that are not sublayers are checked");
    panel.click_role("Layers", Role::TAB);
    panel.frame();
    assert_eq!(fields(&panel)["tab"], "layers");
    for name in ["Second", "Second / Inner", "Layer 1", "Use Artboard Size"] {
        assert!(panel.shows(name), "{name} shows");
    }
    for name in ["Hidden", "Hollow", "Mask Only"] {
        assert!(!panel.shows(name), "{name} writes no file");
    }
    assert!(!panel.shows("Select:"), "Select chooses artboards");
    let dir = folder("layers");
    set(&panel, "folder", json!(dir.to_string_lossy()));
    set(&panel, "folders", json!("none"));
    set(&panel, "layers", json!([inner, first]));
    panel.click_role("Use Artboard Size", Role::CHECK_BOX);
    panel.frame();
    assert_eq!(fields(&panel)["artboardSize"], true);
    panel.click("Export Layer");
    panel.frame();
    assert_eq!(files_under(&dir), ["Inner.png", "Layer-1.png"]);
    for name in ["Inner.png", "Layer-1.png"] {
        let png = std::fs::read(dir.join(name)).unwrap();
        let decoded = craft_image_codecs::decode(&png).unwrap();
        assert_eq!(decoded.dimensions(), (60, 40), "{name} has the size of the artboard");
    }
    let _ = std::fs::remove_dir_all(&dir);
    // The next window opens on the tab and the setting, with the layers checked anew.
    panel.app().run("file.exportForScreens", json!({})).unwrap();
    let opened = fields(&panel);
    assert_eq!([&opened["tab"], &opened["artboardSize"]], [&json!("layers"), &json!(true)]);
    assert_eq!(checked(opened), [true, false, true]);
    // The checked layers without art are left out, so the others export.
    let dir = folder("layers-anew");
    set(&panel, "folder", json!(dir.to_string_lossy()));
    set(&panel, "folders", json!("none"));
    panel.frame();
    panel.click("Export Layer");
    panel.frame();
    assert_eq!(files_under(&dir), ["Layer-1.png", "Second.png"]);
    let _ = std::fs::remove_dir_all(&dir);
    panel.app().run("file.exportForScreens", json!({})).unwrap();
    // Without More Options there is no Layers tab to open on.
    tests_export::cancel(&mut panel.app());
    panel.app().run("prefs.set", json!({"key": "exportForScreensExtended", "value": false})).unwrap();
    panel.app().run("file.exportForScreens", json!({})).unwrap();
    assert_eq!(fields(&panel)["tab"], "artboards");
}

/// Repainting the Layers tab uses its measured rows until the document changes.
#[test]
fn the_layers_tab_measures_again_only_after_the_document_changes() {
    let (mut panel, [second, _, _]) = layered(true);
    set(&panel, "tab", json!("layers"));
    set(&panel, "layers", json!([second]));
    for _ in 0..4 {
        panel.frame();
    }
    let before = vectorcraft_doc::visual_boxes_measured();
    panel.frame();
    panel.frame();
    assert_eq!(vectorcraft_doc::visual_boxes_measured(), before, "a repaint uses the cached layer crops");

    panel.app().run("layer.setProps", json!({"id": second, "visible": false})).unwrap();
    panel.frame();
    panel.frame();
    assert!(!panel.shows("Second"));
    assert!(!panel.enabled("Export Layer"), "the checked layer became hidden");
}

/// Clear Selection unchecks the layers, and Export Layer is then off.
#[test]
fn clear_selection_unchecks_the_layers() {
    let (mut panel, _) = layered(true);
    set(&panel, "tab", json!("layers"));
    panel.frame();
    assert!(panel.enabled("Export Layer"));
    panel.click("Clear Selection");
    panel.frame();
    assert_eq!(fields(&panel)["layers"], json!([]));
    assert!(!panel.enabled("Export Layer"), "nothing is checked");
}

/// All Layers shows whether every layer, some or none are checked, and a click checks the listed layers or unchecks them
/// without changing the checked assets.
#[test]
fn all_layers_checks_every_layer_or_none() {
    let (mut panel, [second, inner, first]) = layered(true);
    assert!(!panel.shows("All Layers"), "the Artboards tab has Select");
    set(&panel, "tab", json!("layers"));
    panel.frame();
    let assets = fields(&panel)["assets"].clone();
    assert_eq!(panel.toggled_role("All Layers", Role::CHECK_BOX), Some(Mixed::Mixed), "the sublayer starts unchecked");
    for (checked, shown) in [(json!([second, inner, first]), true), (json!([]), false)] {
        panel.click_role("All Layers", Role::CHECK_BOX);
        panel.frame();
        assert_eq!(fields(&panel)["layers"], checked);
        assert_eq!(panel.toggled_role("All Layers", Role::CHECK_BOX), Some(Mixed::Same(shown)));
        assert_eq!(panel.enabled("Export Layer"), shown);
    }
    assert_eq!(fields(&panel)["assets"], assets);
}

/// All Layers, Clear Selection and Select announce how many items are then selected and how many files the export writes.
#[test]
fn a_bulk_pick_announces_the_new_counts() {
    let (mut panel, _) = layered(false);
    set(&panel, "tab", json!("layers"));
    panel.frame();
    let counts = |panel: &mut Panel| {
        panel.frame();
        panel.frame();
        panel.take_said().into_iter().filter(|line| line.contains("Selected: ")).collect::<Vec<_>>()
    };
    for (role, name, said) in [
        (Role::CHECK_BOX, "All Layers", "Selected: 3, Total number of files to export: 3"),
        (Role::BUTTON, "Clear Selection", "Selected: 0, Total number of files to export: 0"),
    ] {
        panel.focus_role(name, role);
        panel.key(egui::Key::Space, egui::Modifiers::NONE);
        assert_eq!(counts(&mut panel), [said], "{name}");
        assert!(panel.focused_role(name, role), "{name} keeps the focus");
    }
    // Select's All does the same for the artboards.
    set(&panel, "tab", json!("artboards"));
    panel.click("Clear Selection");
    assert_eq!(counts(&mut panel), ["Selected: 0, Total number of files to export: 0"]);
    panel.click_role("All", Role::RADIO_BUTTON);
    assert_eq!(counts(&mut panel), ["Selected: 2, Total number of files to export: 2"]);
}

/// With every layer hidden while the dialog is open, All Layers is unchecked and disabled, although the hidden layers
/// were checked.
#[test]
fn all_layers_is_off_without_layers_to_list() {
    let (mut panel, [second, inner, first]) = layered(true);
    set(&panel, "tab", json!("layers"));
    set(&panel, "layers", json!([second, inner, first]));
    panel.frame();
    assert!(panel.enabled_role("All Layers", Role::CHECK_BOX));
    for id in [second, first] {
        panel.app().run("layer.setProps", json!({"id": id, "visible": false})).unwrap();
    }
    panel.frame();
    panel.frame();
    assert_eq!(panel.toggled_role("All Layers", Role::CHECK_BOX), Some(Mixed::Same(false)));
    assert!(!panel.enabled_role("All Layers", Role::CHECK_BOX), "there is nothing to check");
}

/// A drag from All Layers over Use Artboard Size, or back, changes neither.
#[test]
fn a_drag_does_not_set_all_layers_with_use_artboard_size() {
    for extended in [true, false] {
        let (mut panel, _) = layered(extended);
        set(&panel, "tab", json!("layers"));
        set(&panel, "layers", json!([]));
        panel.frame();
        panel.frame();
        let [all, size] = ["All Layers", "Use Artboard Size"].map(|name| panel.rect_role(name, Role::CHECK_BOX));
        // Each drag ends past the second check box.
        for (from, to) in [(all.center(), size.center_bottom()), (size.center(), all.center_top())] {
            let past = (to - from).normalized() * 4.0;
            panel.drag_hold_between(from, to + past);
            panel.release();
            panel.frame();
            let now = fields(&panel);
            assert_eq!([&now["layers"], &now["artboardSize"]], [&json!([]), &json!(false)], "more options {extended}: {from:?} to {to:?}");
        }
    }
}

/// Use Artboard Size takes the place of Select on the Assets tab, also without More Options, and a saved preset keeps it.
#[test]
fn the_assets_tab_has_use_artboard_size_and_presets_keep_it() {
    let (mut panel, _) = layered(false);
    assert!(!panel.shows("Use Artboard Size"), "the Artboards tab has Select");
    panel
        .app()
        .run("document.exportPresets.save", json!({"name": "Framed", "settings": {"formats": [{"format": "png"}], "artboardSize": true}}))
        .unwrap();
    set(&panel, "tab", json!("assets"));
    panel.frame();
    assert!(panel.shows_role("Use Artboard Size", Role::CHECK_BOX));
    assert_eq!(fields(&panel)["artboardSize"], false);
    set(&panel, "exportPreset", json!("Framed"));
    panel.frame();
    assert_eq!(fields(&panel)["artboardSize"], true, "the preset turns it on");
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

/// The labels of the options pane share one column, so the controls after them start at one edge, in Format Settings too.
#[test]
fn the_controls_of_the_options_pane_start_at_one_edge() {
    let mut panel = panel(true);
    set(&panel, "__savePreset", json!("Digital"));
    let mut lefts = |settings: &str, controls: &[(&str, Role)]| -> Vec<f32> {
        set(&panel, "__settings", json!(settings));
        for _ in 0..4 {
            panel.frame();
        }
        controls.iter().map(|(name, role)| panel.rect_role(name, *role).left()).collect()
    };
    let options = [("Export Preset:", Role::COMBO_BOX), ("Folders:", Role::COMBO_BOX), ("Preset:", Role::COMBO_BOX), ("Name:", Role::TEXT_INPUT)];
    let pdf = [("Format:", Role::COMBO_BOX), ("PDF Preset:", Role::COMBO_BOX)];
    let png = [("Format:", Role::COMBO_BOX), ("Anti-aliasing", Role::COMBO_BOX)];
    for (settings, controls) in [("", &options[..]), ("pdf", &pdf[..]), ("png", &png[..])] {
        let lefts = lefts(settings, controls);
        let first = lefts[0];
        for left in &lefts[1..] {
            assert!((left - first).abs() <= 0.5, "{settings:?}: {controls:?} start at {lefts:?}");
        }
    }
}

/// The options stand beside the items in a wide window and under them, inside the window, in a narrow one.
#[test]
fn the_options_go_under_the_items_in_a_narrow_window() {
    let widths = [(1100.0, true), (480.0, false), (420.0, false)];
    for (extended, (width, beside)) in [true, false].into_iter().flat_map(|extended| widths.map(|at| (extended, at))) {
        let mut panel = panel(extended);
        panel.exact_window(egui::vec2(width, 1000.0));
        for _ in 0..10 {
            panel.frame();
        }
        let items = panel.rect_role("Filename Pattern", Role::TEXT_INPUT);
        let (name, role) = if extended { ("Export Preset:", Role::COMBO_BOX) } else { ("Export to:", Role::TEXT_INPUT) };
        let options = panel.rect_role(name, role);
        assert!(options.left() >= 0.0 && options.right() <= width, "{options:?} is inside the {width} pt window");
        assert_eq!(options.left() >= items.right(), beside, "{options:?} beside {items:?} at {width} pt");
        assert_eq!(options.top() >= items.bottom(), !beside, "{options:?} under {items:?} at {width} pt");
        let clear = panel.painted_runs("Clear Selection");
        assert!(clear.iter().any(|(rect, clip, elided)| !elided && clip.contains_rect(*rect)), "Clear Selection is whole at {width} pt: {clear:?}");
        assert!(is_whole(&panel, "Prefix:", Role::TEXT_INPUT), "the Prefix field is whole at {width} pt");
        let [bleed, fill] = ["Include Bleed", "Include Artboard Fill"].map(|caption| panel.painted(caption)[0].height());
        assert!((fill - bleed).abs() < 1.0, "Include Artboard Fill is on one line at {width} pt: {fill} and {bleed}");
    }
}

/// Whether the control of `role` named `name` shows with no part cut.
fn is_whole(panel: &Panel, name: &str, role: Role) -> bool {
    let whole = panel.rect_role(name, role);
    panel.seen_rect_role(name, role).is_some_and(|seen| (seen.size() - whole.size()).length() < 1.0)
}

/// In a small window the dialog scrolls down to the last of the options, the Save button of a new preset.
#[test]
fn a_small_window_scrolls_to_the_last_option() {
    for extended in [true, false] {
        let mut panel = panel(extended);
        set(&panel, "__savePreset", json!("Digital"));
        panel.exact_window(egui::vec2(420.0, 360.0));
        for _ in 0..10 {
            panel.frame();
        }
        assert!(!is_whole(&panel, "Save", Role::BUTTON), "Save is below the window, more options {extended}");
        panel.reveal("Save");
        for _ in 0..10 {
            panel.frame();
        }
        assert!(is_whole(&panel, "Save", Role::BUTTON), "the dialog scrolls to Save, more options {extended}");
    }
}
