//! Print presets in the UI: the Print dialog's preset list and Save Preset…, and Edit → Print
//! Presets (New…, Edit…, Delete, Import…, Export…) with its preset editor, and `file.print` with
//! a preset's name.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::printpresets::DEFAULT_PRESET;

use super::preset_manager::{ManagerAction, ManagerEvent, PresetManager};
use super::tests_print::{call, confirm, fields, is_open, pump, set, try_set};
use crate::{Services, VectorcraftApp};

/// A manager button, as the manager files it; the pump carries it out.
fn press(app: &mut VectorcraftApp, act: ManagerAction) {
    let dialogs = app.dialogs().expect("the test app has a window");
    dialogs.with(|h| h.get_mut::<PresetManager>().expect("the manager is open").queue(ManagerEvent::Action(act)));
    pump(app);
}

fn new_app(services: Services) -> VectorcraftApp {
    crate::testing::windowed(VectorcraftApp::new(Session::new(), services))
}

/// How docs/control-protocol.md says the Print dialog saves a preset.
const CONTROL_PRINT_PRESET: &str = "New… on the preset row asks for a name in the dialog: typing it (`ui.text`) and Enter (`ui.key`) save the \
     dialog's settings as that preset and select it, and the dialog stays open without printing.";

/// Sends the requests docs/control-protocol.md gives for saving a print preset.
#[test]
fn the_print_dialog_saves_and_loads_presets() {
    crate::testing::assert_documented("docs/control-protocol.md", include_str!("../../../../docs/control-protocol.md"), &[CONTROL_PRINT_PRESET]);
    let mut app = new_app(Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    assert_eq!(fields(&app)["preset"], DEFAULT_PRESET, "never set up: [Default]");
    // Save Preset (the preset row's New…, as the framework names it) asks for a name; Enter then saves the preset,
    // not printing.
    set(&mut app, "copies", json!(4));
    set(&mut app, "media", json!("a4"));
    super::tests_print::press(&mut app, "New…");
    // The name field takes the keyboard in the frame after the press.
    pump(&mut app);
    call(&mut app, "ui.text", json!({"text": "Proofs"}));
    call(&mut app, "ui.key", json!({"key": "Enter"}));
    pump(&mut app);
    assert!(is_open(&app), "the Print dialog stays open");
    assert_eq!(fields(&app)["preset"], "Proofs");
    let saved = &app.session.prefs.print_presets[0].settings;
    assert_eq!((saved.copies, saved.media), (4, vectorcraft_pdf::Media::A4));
    // Applying a preset (the list, or an agent) loads its settings.
    set(&mut app, "preset", json!(DEFAULT_PRESET));
    pump(&mut app);
    assert_eq!((fields(&app)["copies"].clone(), fields(&app)["media"].clone()), (json!(1), json!("letter")));
    set(&mut app, "preset", json!("proofs"));
    pump(&mut app);
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    let setup = app.session.active().unwrap().doc.print_setup.clone().unwrap();
    assert_eq!((setup["copies"].clone(), setup["media"].clone()), (json!(4), json!("a4")), "Done kept the preset's settings");
    // The next Print knows the preset its settings are.
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    assert_eq!(fields(&app)["preset"], "Proofs");
    // An unknown preset is refused.
    assert!(try_set(&mut app, "preset", json!("Nope")).is_err());
    assert_eq!(app.session.prefs.print_presets.len(), 1);
}

#[test]
fn file_print_with_params_prints_a_preset_by_name() {
    let written: Rc<RefCell<Vec<Vec<u8>>>> = Rc::default();
    let w = written.clone();
    let write = move |_: &str, b: &[u8]| {
        w.borrow_mut().push(b.to_vec());
        Ok(())
    };
    let mut app = VectorcraftApp::new(Session::new(), Services { write: Some(Box::new(write)), ..Default::default() });
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 4})).unwrap();
    app.run("print.presets.save", json!({"name": "Sheet", "settings": {"artboards": "range", "range": "4"}})).unwrap();
    let r = app.run("file.print", json!({"path": "/tmp/sheet.pdf", "preset": "Sheet"})).unwrap();
    assert_eq!(r["pages"], 1, "{r}");
    assert_eq!(vectorcraft_pdf::info(&written.borrow()[0], None).unwrap().pages.len(), 1);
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
fn print_presets_difference_caption_uses_the_visible_default_name() {
    use egui::accesskit::{Node, NodeId, Role};
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};

    fn modal_nodes(out: &[(NodeId, Node)]) -> Vec<&Node> {
        let modal = out.iter().find(|(_, node)| node.role() == Role::Dialog).expect("Print Presets dialog").0;
        let by_id: std::collections::HashMap<_, _> = out.iter().map(|(id, node)| (*id, node)).collect();
        let mut pending = vec![modal];
        let mut nodes = Vec::new();
        while let Some(id) = pending.pop() {
            let Some(node) = by_id.get(&id) else { continue };
            nodes.push(*node);
            pending.extend_from_slice(node.children());
        }
        nodes
    }

    let mut failures = Vec::new();
    let name = "Épreuve — Δοκιμή";
    for lang in ["en", "fr", "el"] {
        for height in [500.0, 800.0] {
            let mut app = new_app(Default::default());
            app.session.prefs.interface_language = lang.into();
            app.run("print.presets.save", json!({"name": name, "settings": {"copies": 2}})).unwrap();
            let ctx = app.ui_ctx.clone().unwrap();
            ctx.enable_accesskit();
            let screen = Rect::from_min_size(Pos2::ZERO, vec2(800.0, height));
            let mut time = 0.0;
            let mut draw = |app: &mut VectorcraftApp, events| {
                time += 0.25;
                crate::testing::app_frame(app, &ctx, RawInput { events, time: Some(time), screen_rect: Some(screen), ..Default::default() })
            };
            draw(&mut app, vec![]);
            app.run("ui.printPresetsDialog", json!({})).unwrap();
            for _ in 0..6 {
                draw(&mut app, vec![]);
            }
            let default_label = crate::i18n::t(DEFAULT_PRESET);
            if lang != "en" {
                assert_ne!(default_label, DEFAULT_PRESET, "the tested locale has its own Default name");
            }
            let expected = crate::i18n::fmt(crate::i18n::t("Differences from {preset}:"), &[("preset", default_label)]);
            let stock = crate::i18n::fmt(crate::i18n::t("Differences from {preset}:"), &[("preset", DEFAULT_PRESET)]);
            let frame = draw(&mut app, vec![]).platform_output.accesskit_update.unwrap().nodes;
            let nodes = modal_nodes(&frame);
            let row = |label| {
                nodes
                    .iter()
                    .find(|node| matches!(node.role(), Role::ListItem | Role::ListBoxOption) && node.label() == Some(label))
                    .unwrap_or_else(|| panic!("{lang} at 800 by {height}: missing preset row {label:?}"))
            };
            assert_eq!(row(default_label).is_selected(), Some(true));
            let bounds = row(name).bounds().unwrap();
            let click = pos2(((bounds.x0 + bounds.x1) * 0.5) as f32, ((bounds.y0 + bounds.y1) * 0.5) as f32);
            assert!(screen.contains(click));
            if !nodes.iter().any(|node| node.label() == Some(expected.as_str())) {
                failures.push(format!(
                    "{lang} at 800 by {height}, Default: expected {expected:?}, English name present: {}",
                    nodes.iter().any(|node| node.label() == Some(stock.as_str()))
                ));
            }
            draw(&mut app, vec![Event::PointerMoved(click)]);
            for pressed in [true, false] {
                draw(&mut app, vec![Event::PointerButton { pos: click, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
            }
            draw(&mut app, vec![]);
            assert_eq!(fields(&app)["selected"], name);
            let frame = draw(&mut app, vec![]).platform_output.accesskit_update.unwrap().nodes;
            let nodes = modal_nodes(&frame);
            if !nodes.iter().any(|node| node.label() == Some(expected.as_str())) {
                failures.push(format!(
                    "{lang} at 800 by {height}, saved preset: expected {expected:?}, English name present: {}",
                    nodes.iter().any(|node| node.label() == Some(stock.as_str()))
                ));
            }
            crate::i18n::set_current(crate::i18n::Lang::EN);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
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
    let lines: Vec<String> = (super::print_presets::SOURCE.detail)(&app, "Proof")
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
