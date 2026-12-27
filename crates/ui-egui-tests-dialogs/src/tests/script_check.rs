//! File › Scripts › Check Script… (`ui.checkScript`): the report on a script written for the reference
//! app, read without running it. File › Open and the script picker show the same report.

use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use super::picks::{poll, scripted, scripted_browser};
use crate::{VectorcraftApp, menus};

include!("../../../ui-egui/src/tests/support/tests/script_check.rs");

#[test]
fn the_browser_script_picker_reports_oversized_files() {
    let mut app = app();
    let picker = scripted_browser(&mut app);
    let ctx = window(&app);
    let ask = |app: &mut VectorcraftApp| {
        assert_eq!(menus::run_ui_command(app, "ui.checkScript", &json!({})).unwrap().unwrap()["pending"], "fileDialog");
    };
    ask(&mut app);
    picker.answer_contents(&[]);
    poll(&mut app, &ctx);
    assert!(app.dialogs().unwrap().with(|h| h.open_dialogs().is_empty()));

    ask(&mut app);
    picker.answer_contents(&[("normal.js", b"var x = 1;")]);
    poll(&mut app, &ctx);
    assert_eq!(name(&app), "normal.js");
    assert!(fields(&app)["groups"].to_string().contains("Needs nothing beyond plain JavaScript"));
    close_all(&app);

    ask(&mut app);
    let oversized = vec![b' '; (8 << 20) + 512];
    picker.answer_contents(&[("large.mjs", &oversized)]);
    poll(&mut app, &ctx);
    assert_eq!(name(&app), "large.mjs");
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0))), ..Default::default() };
    let host = app.dialogs().unwrap();
    ctx.run_ui(raw.clone(), |ui| host.with(|h| h.run(ui))).textures_delta.clear();
    let mut out = ctx.run_ui(raw, |ui| host.with(|h| h.run(ui)));
    out.textures_delta.clear();
    assert!(crate::tests_labels::text_shapes(&out).iter().any(|(t, _)| t.galley.text() == "Too large to check"));
}

/// Check Script… asks for its script through the picker, and acts on no document: the answer shows the
/// report even when the document that was active closed meanwhile.
#[test]
fn check_script_asks_off_the_ui_thread_and_needs_no_document() {
    let dir = std::env::temp_dir().join(format!("vc-ui-script-pick-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("picked.jsx");
    std::fs::write(&path, "alert('picked');\n").unwrap();
    let mut app = VectorcraftApp::new(Session::new(), crate::Services::default());
    let picker = scripted(&mut app);
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    let pending = menus::run_ui_command(&mut app, "ui.checkScript", &json!({})).unwrap().unwrap();
    assert_eq!(pending["pending"], "fileDialog");
    let requests = picker.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].filters.first().map(|f| f.name.as_str()), Some("Scripts"));
    app.run("file.close", json!({})).unwrap();
    picker.answer(&[&path.to_string_lossy()]);
    let ctx = window(&app);
    poll(&mut app, &ctx);
    assert_eq!(name(&app), "picked.jsx", "{}", app.ui.status);
    let _ = std::fs::remove_dir_all(dir);
}

/// `ui.checkScript` with a script opens the report that `ui.inspect` lists with key null and the fields its params text
/// names.
#[test]
fn params_text_matches_what_ui_inspect_lists() {
    const COMMAND: &str = "ui.checkScript";
    let doc = menus::UI_COMMANDS.iter().find(|c| c.0 == COMMAND).expect("registered").3;
    let mut app = app();
    menus::run_ui_command(&mut app, COMMAND, &json!({"data": "var a = 1;", "name": "Clean.jsx"})).unwrap().unwrap();
    let ui = crate::control::inspect(&app, &window(&app));
    let entry = ui["dialogs"].as_array().and_then(|d| d.last()).cloned().expect("a dialog");
    assert!(entry["key"].is_null(), "{COMMAND}: {entry}");
    assert!(doc.contains("with key null"), "{COMMAND} opens a dialog with key null, which its params text does not say");
    for field in ["lines", "notes", "groups"] {
        assert!(entry["fields"].get(field).is_some(), "{COMMAND}: ui.inspect does not list `{field}`");
        assert!(doc.contains(&format!("`{field}`")), "{COMMAND}: its params text does not name `{field}`");
    }
}
