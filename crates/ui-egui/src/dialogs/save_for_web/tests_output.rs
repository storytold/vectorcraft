//! Output Settings over Save for Web: what it opens on, what OK and Cancel leave, and what Save then writes.

use craft::ui::dialog::{DialogId, dialog_id};
use craft::ui::patterns::form_dialogs::{HostedParamDialog, SaveForWebOptions, WebPreset, WebPresetEvent};
use serde_json::{Value, json};

use super::output_settings::KIND;
use super::tests::{app, host, set, settle};
use crate::VectorcraftApp;

include!("../../tests/support/dialogs/save_for_web/tests_output.rs");

/// A preset saved in Save for Web holds the output settings too, for the exports that name it.
#[test]
fn a_saved_preset_holds_the_output_settings() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-output-preset");
    let mut app = opened(&dir, false);
    edit(&mut app, "imagesFolder", json!("art"));
    confirm(&mut app);
    let dialogs = host(&app);
    let saved = WebPresetEvent::Saved(WebPreset::new("Site", SaveForWebOptions::default()));
    super::update_presets(&mut app, &dialogs, vec![saved], false);
    let preset = app.session.prefs.web_export_presets.last().expect("the preset is saved");
    assert_eq!((preset.name.as_str(), preset.settings.output_settings.images_folder.as_str()), ("Site", "art"));
}

/// The panes show the image Save writes: a page's repeated background leaves out a slice that reaches past the art.
#[test]
fn the_panes_follow_the_page_view() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-output-panes");
    let (mut app, _) = app(&dir, false);
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 60, "height": 40})).unwrap();
    // Slices are cut at the 60-point artboard until Clip to Artboard is off.
    app.run("object.slice.clipToArtboard", json!({"on": false})).unwrap();
    app.run("object.slice.create", json!({"x": 0, "y": 0, "width": 200, "height": 40})).unwrap();
    app.run("webExport.settings", json!({"output": "html", "clipToArtboard": false})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    settle(&mut app);
    let width = |app: &VectorcraftApp| app.web_export.render.as_ref().unwrap().1.as_ref().unwrap().width;
    let whole = width(&app);
    set(&mut app, "outputSettingsOpen", json!(true));
    settle(&mut app);
    edit(&mut app, "pageView", json!("background"));
    confirm(&mut app);
    assert!(fields(&app).is_none(), "OK closes Output Settings");
    assert!(width(&app) < whole, "{} of {whole}", width(&app));
}
