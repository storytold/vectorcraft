use super::*;
use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;
use craft::theme::Srgba;
use craft::ui::contract::Role;
use egui::{Key, Modifiers};
use serde_json::{Value, json};
use std::cell::Cell;
use std::rc::Rc;

include!("../../tests/support/dialogs/screen_formats/tests.rs");

/// A format row's own color model wins over the shared one, and a format some rows write in RGB is not CMYK.
#[test]
fn settings_write_cmyk_when_every_row_of_the_format_does() {
    let check = |shared: Value, rows: Value| {
        let fields = json!({"__settings": "jpg", "settings": {"jpg": shared}, "formats": rows});
        settings_write_cmyk(fields.as_object().unwrap())
    };
    let (cmyk, rgb) = (json!({"colorModel": "CMYK"}), json!({"colorModel": "rgb"}));
    let row = |model: &str| json!({"format": "jpeg", "colorModel": model});
    assert!(check(cmyk.clone(), json!([{"format": "png", "colorModel": "rgb"}])), "no row of the format: the shared model");
    assert!(check(cmyk.clone(), json!([{"format": "jpeg"}])));
    assert!(check(rgb.clone(), json!([row("cmyk")])));
    assert!(!check(cmyk.clone(), json!([row("rgb")])));
    assert!(!check(cmyk.clone(), json!([{"format": "jpeg", "colorModel": null}])), "a null model exports as RGB");
    assert!(!check(cmyk.clone(), json!([row("unknown")])), "an unknown model shows the picked color");
    assert!(!check(cmyk, json!([{"format": "jpeg", "colorModel": 1}])), "a numeric model shows the picked color");
    let png = json!({"__settings": "png", "formats": [{"format": "png", "colorModel": "cmyk"}]});
    assert!(!settings_write_cmyk(png.as_object().unwrap()), "PNG writes RGB");
    assert!(!check(rgb, json!([row("cmyk"), {"format": "jpg"}])), "the rows differ");
    assert!(!check(json!({}), json!([])), "RGB without a color model");
}

/// A color picked for a format that has no settings yet starts them.
#[test]
fn a_picked_color_starts_the_settings_of_a_format_without_any() {
    let color = Srgba::rgb(1.0, 0.0, 0.0);
    for before in [json!({}), json!({"settings": {"png": null}}), json!({"settings": {"jpg": {"quality": 50}}})] {
        let mut fields = before.as_object().unwrap().clone();
        answer_color(&mut fields, "png", "background", color);
        assert_eq!(fields["settings"]["png"], json!({"background": "#ff0000"}));
        assert_eq!(fields["settings"].get("jpg"), before["settings"].get("jpg"), "another format keeps its settings");
    }
}

#[test]
fn print_pdf_choice_explains_its_defaults_and_does_not_describe_custom_marks_as_enabled() {
    let mut panel = export_panel();
    let label = "PDF Print (adds printer's marks when chosen)";
    let row = json!({"format": "pdf", "scale": "1x", "suffix": ""});
    set(&panel, "formats", json!([row]));

    panel.click_role("Format", Role::COMBO_BOX);
    assert!(panel.shows_role("PDF", Role::LIST_BOX_OPTION));
    panel.click_role(label, Role::LIST_BOX_OPTION);
    assert_eq!(fields(&panel)["formats"][0]["marks"], print_marks());
    assert_eq!(fields(&panel)["formats"][0]["suffix"], "-print");

    let custom = json!({
        "format": "pdf", "scale": "1x", "suffix": "-custom",
        "marks": {"trim": false, "registration": false, "colorBars": false, "pageInfo": false},
    });
    set(&panel, "formats", json!([custom.clone()]));
    panel.frame();
    assert_eq!(panel.value_role("Format", Role::COMBO_BOX).as_deref(), Some(label));
    assert_eq!(fields(&panel)["formats"][0], custom, "reading the choice leaves all four marks off");
    panel.click_role("Format", Role::COMBO_BOX);
    panel.click_role("PDF", Role::LIST_BOX_OPTION);
    assert_eq!(fields(&panel)["formats"][0], json!({"format": "pdf", "scale": "1x", "suffix": "-custom"}));
}

#[test]
fn asset_export_offers_the_same_explanation_in_its_format_picker() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let rect = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    app.run("assets.add", json!({"ids": [rect["id"]]})).unwrap();
    // A populated panel places settings above the footer. The picker reveals the current PDF
    // row on open, where plain PDF and PDF Print are next to each other.
    app.run("assets.settings.set", json!({"formats": [{"format": "pdf", "scale": "1x", "suffix": ""}]})).unwrap();
    let mut panel = Panel::new(app, crate::panels::asset_export::show);
    panel.room(egui::vec2(420.0, 1000.0));
    panel.frame();
    assert_eq!(panel.value_role("Format", Role::COMBO_BOX).as_deref(), Some("PDF"));

    let print = "PDF Print (adds printer's marks when chosen)";
    panel.click_role("Format", Role::COMBO_BOX);
    assert!(panel.shows_role("PDF", Role::LIST_BOX_OPTION), "the format picker opens on the plain PDF row");
    panel.click_role(print, Role::LIST_BOX_OPTION);
    let settings = panel.app().run("document.exportSettings", json!({})).unwrap();
    assert_eq!(settings["settings"]["formats"][0]["marks"], print_marks());
}

#[test]
fn cancelled_format_choices_preserve_the_complete_row_and_preset() {
    for row in [
        json!({"format": "pdf", "marks": print_marks(), "scale": "1x", "suffix": "-print"}),
        json!({"format": "jpg", "quality": 100, "scale": "1x", "suffix": ""}),
    ] {
        let mut panel = export_panel();
        set(&panel, "formats", json!([row]));
        set(&panel, "preset", json!("mobile"));
        let before = fields(&panel);
        let document = panel.app().session.active().unwrap().doc.clone();
        let undo = panel.app().session.active().unwrap().history.undo.len();
        panel.click_role("Format", Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.key(Key::Escape, Modifiers::NONE);
        assert_eq!(fields(&panel), before, "Escape retains quality, marks, suffix and the applied platform preset");
        panel.click_role("Format", Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.key(Key::Enter, Modifiers::NONE);
        let after = fields(&panel);
        assert_eq!(after["preset"], "");
        assert_eq!(after["formats"][0]["suffix"], before["formats"][0]["suffix"]);
        if before["formats"][0]["format"] == "pdf" {
            assert_eq!(after["formats"][0]["format"], "eps");
            assert!(after["formats"][0].get("marks").is_none());
        } else {
            assert_eq!(after["formats"][0]["format"], "jpg");
            assert_eq!(after["formats"][0]["quality"], 80);
        }
        assert_eq!(panel.app().session.active().unwrap().doc, document);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
    }
}

#[test]
fn the_browser_preset_picker_routes_by_content_without_opening_drawings() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.services.download = Some(Box::new(|_, _| Ok(())));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("document.exportPresets.save", json!({"name": "Fleet", "settings": {"formats": [{"format": "png"}]}})).unwrap();
    let export = app.run("document.exportPresets.export", json!({"names": ["Fleet"]})).unwrap();
    let bytes = export["data"].as_str().unwrap().as_bytes();
    app.run("document.exportPresets.delete", json!({"name": "Fleet"})).unwrap();
    let document = app.session.active().unwrap().uid;
    let picker = crate::tests::picks::scripted(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    let picked = |app: &mut VectorcraftApp, name: &str, bytes: &[u8]| {
        let answer = Rc::new(Cell::new(None));
        let report = Rc::clone(&answer);
        import_presets(app, move |_, result| report.set(Some(result)));
        picker.answer_contents(&[(name, bytes)]);
        crate::tests::picks::poll(app, &ctx);
        answer.take().unwrap()
    };

    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="20"><rect width="10" height="10"/></svg>"#;
    let error = picked(&mut app, "drawing.svg", svg);
    assert_eq!(app.session.documents().len(), 1, "Import Preset must not open a drawing");
    assert!(error.unwrap_err().contains("not an export presets file"));

    assert_eq!(picked(&mut app, "different-extension.svg", bytes), Ok(vec!["Fleet".to_string()]));
    assert_eq!(app.ui.status, "Imported export presets: Fleet");
    assert_eq!(app.session.active().unwrap().uid, document);
}

/// With the framework's comfortable gaps between items on a line and between stacked rows, the options column keeps
/// the room its rows need: the Save Preset name field stands above the dialog's file count, and a click in it
/// takes the typed name.
#[test]
fn the_preset_name_field_stays_reachable_with_the_comfortable_gaps() {
    crate::theme::with_comfortable_gaps(|| {
        let mut panel = export_panel();
        set(&panel, "__savePreset", json!(""));
        panel.frame();
        let name = panel.rect_role("Name:", Role::TEXT_INPUT);
        let count = panel.rect("Selected: 1, Total number of files to export: 1");
        assert!(name.bottom() <= count.top(), "the name field {name:?} stands above the file count {count:?}");
        panel.click_role("Name:", Role::TEXT_INPUT);
        panel.type_text("Fleet");
        assert!(panel.enabled("Save"), "a click in the name field takes the typed name");
        panel.click("Save");
        panel.frame();
        assert_eq!(fields(&panel)["exportPreset"], "Fleet");
    });
}
