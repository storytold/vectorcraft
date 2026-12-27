use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

include!("../../tests/support/dialogs/raster_effects/tests.rs");

/// `ui.rasterEffectsSettingsDialog` opens the dialog whose `key` its params text names, as `ui.inspect` lists it.
#[test]
fn settings_dialog_params_text_names_the_dialog_key_ui_inspect_lists() {
    const COMMAND: &str = "ui.rasterEffectsSettingsDialog";
    let doc = crate::menus::UI_COMMANDS.iter().find(|c| c.0 == COMMAND).expect("registered").3;
    let mut app = app();
    app.run(COMMAND, json!({})).unwrap();
    let ctx = app.ui_ctx.clone().unwrap();
    let ui = crate::control::inspect(&app, &ctx);
    let key = ui["dialogs"].as_array().and_then(|d| d.last()).and_then(|d| d["key"].as_str()).expect("a dialog with a key");
    assert_eq!(key, super::CMD);
    assert!(doc.contains(&format!("dialog `{key}`")), "{COMMAND} opens `{key}`, which its params text does not name");
}
