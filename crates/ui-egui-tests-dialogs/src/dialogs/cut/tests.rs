//! Tests for File › Cut…: opened from the menu, driven through the dialog host by field key.

use craft::ui::dialog::DialogHost;
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use super::*;

include!("../../../../ui-egui/src/tests/support/dialogs/cut/tests.rs");

#[test]
fn a_graphtec_gpgl_job_sends_its_tool_condition_and_acceleration() {
    let mut app = opened();
    set(&mut app, "machine", json!("graphtec-ce8000-60"));
    set(&mut app, "language", json!("gpgl"));
    for (key, value) in [("toolCondition", 4), ("toolSpeed", 25), ("toolForce", 15), ("toolAcceleration", 2)] {
        set(&mut app, key, json!(value));
    }
    let dry = app.run("ui.cutDryRun", json!({})).unwrap();
    assert_eq!(dry["transcript"].as_array().unwrap()[..3], [json!("J4"), json!("!125,4"), json!("*2,15,4")], "{dry}");
    assert_eq!(app.ui.cut["presets"]["graphtec-ce8000-60"]["toolCondition"], 4);
    // HP-GL leaves the GP-GL condition and acceleration out of its job.
    set(&mut app, "language", json!("hpgl"));
    let dry = app.run("ui.cutDryRun", json!({})).unwrap();
    assert_eq!(dry["transcript"][0], "IN;", "{dry}");
    for command in ["VS25;", "FS15;"] {
        assert!(dry["transcript"].as_array().unwrap().contains(&json!(command)), "{dry}");
    }
    assert!(!dry["transcript"].as_array().unwrap().iter().any(|line| line.as_str().is_some_and(|line| line.starts_with("AS"))), "{dry}");
}

#[test]
fn a_machine_chosen_before_the_first_frame_loads_its_own_settings() {
    let mut app = app();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 72, "height": 72})).unwrap();
    app.ui.cut = json!({"machine": "silhouette-cameo-4", "presets": {
        "silhouette-cameo-4": {"toolForce": 12},
        "silhouette-cameo-4-plus": {"toolForce": 3},
    }});
    crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
    // Cut opened on the CAMEO 4 with force 12; the Plus is chosen before any frame.
    put(&mut app, "machine", json!("silhouette-cameo-4-plus"));
    let dry = app.run("ui.cutDryRun", json!({})).unwrap();
    assert!(dry["transcript"].as_array().unwrap().iter().any(|l| l == "FX3,1"), "{dry}");
    assert_eq!(app.ui.cut["presets"]["silhouette-cameo-4-plus"]["toolForce"], 3);
}

#[test]
fn ok_asks_before_the_save_panel_s_pick_writes_over_the_file_a_lossy_open_read() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-lossy-pick");
    let file = dir.join("source.plt");
    std::fs::write(&file, b"original").unwrap();
    let path = file.to_string_lossy().to_string();
    let st = app.session.doc_mut().unwrap();
    st.imported_from = Some(path.clone());
    st.import_losses = vec!["hidden type".into()];
    let picked = path.clone();
    super::super::tests_export::save_panel(&mut app, move |_| Some(picked.clone()));
    confirm(&mut app);
    super::super::tests_export::answer_saves(&mut app);
    frame(&mut app);
    assert_eq!(std::fs::read(&file).unwrap(), b"original");
    let open = with(&app, |h| h.open_dialogs());
    assert!(open.iter().any(|d| d.key.as_deref() == Some(crate::dialogs::confirm::KIND)), "the replace question is asked");
}

#[test]
fn an_encoding_warning_reaches_the_status_line_when_the_replace_question_allows_the_write() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-lossy-warning");
    let file = dir.join("source.plt");
    std::fs::write(&file, b"original").unwrap();
    let path = file.to_string_lossy().to_string();
    let st = app.session.doc_mut().unwrap();
    st.imported_from = Some(path.clone());
    st.import_losses = vec!["hidden type".into()];
    // HP-GL measures y up from the bottom of 1,000 mm of media: past what older devices read.
    set(&mut app, "mediaLength", json!(1000.0));
    super::super::tests_export::save_panel(&mut app, move |_| Some(path.clone()));
    confirm(&mut app);
    super::super::tests_export::answer_saves(&mut app);
    frame(&mut app);
    let question = with(&app, |h| h.open_dialogs())
        .into_iter()
        .find(|d| d.key.as_deref() == Some(crate::dialogs::confirm::KIND))
        .expect("the replace question is asked")
        .id;
    app.ui.status.clear();
    crate::tests_picks::answer_dialog(&mut app, question, &[], true);
    assert_ne!(std::fs::read(&file).unwrap(), b"original", "OK wrote the cut file");
    assert!(app.ui.status.contains("older HP-GL devices"), "{}", app.ui.status);
}

#[test]
fn cut_saves_summa_files_with_the_extension_the_cutter_lists() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-summa");
    let picked = dir.join("job").to_string_lossy().to_string();
    super::super::tests_export::save_panel(&mut app, move |_| Some(picked.clone()));
    set(&mut app, "machine", json!("summa-s2-75"));
    confirm(&mut app);
    super::super::tests_export::answer_saves(&mut app);
    frame(&mut app);

    assert!(!dir.join("job.dmpl").exists(), "the Cut Save panel used the generic .dmpl extension");
    let bytes = std::fs::read(dir.join("job.dmp")).unwrap();
    assert!(bytes.starts_with(b";:\nEC1\nA\n"));
}

#[test]
fn ok_does_not_write_over_a_lossy_source_picked_in_the_save_panel() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-lossy-picked");
    let file = dir.join("source.plt");
    std::fs::write(&file, b"original").unwrap();
    let st = app.session.doc_mut().unwrap();
    st.imported_from = Some(file.to_string_lossy().to_string());
    st.import_losses = vec!["hidden type".into()];
    let files = std::sync::Arc::new(craft::host::ScriptedFiles::answering([craft::host::Picked::Saved { path: file.clone(), file_type: None }]));
    crate::tests_picks::install_files(&mut app, files);
    // No path: OK asks for one in the save panel, which picks the file the document was read from.
    confirm(&mut app);
    frame(&mut app);
    assert_eq!(std::fs::read(&file).unwrap(), b"original");
}
