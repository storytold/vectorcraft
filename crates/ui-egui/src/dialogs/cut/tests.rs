//! Tests for File › Cut…: opened from the menu, driven through the dialog host by field key.

use craft::ui::dialog::DialogHost;
use vectorcraft_engine::Session;

use super::*;

fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app
}

/// One app frame: the pumps run and the dialogs draw.
fn frame(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap();
    crate::testing::app_frame(app, &ctx, egui::RawInput::default());
}

fn with<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().unwrap().with(f)
}

fn fields(app: &VectorcraftApp) -> DialogFields {
    fields_of(app).expect("Cut is open")
}

fn set(app: &mut VectorcraftApp, key: &str, value: Value) {
    put(app, key, value);
    frame(app);
}

/// Sets `key` without a frame, so the pump has not seen it.
fn put(app: &mut VectorcraftApp, key: &str, value: Value) {
    let ctx = app.ui_ctx.clone().unwrap();
    with(app, |h| h.set_json_field(&ctx, dialog_id(KIND), key, value)).unwrap();
}

fn confirm(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap();
    with(app, |h| h.confirm_by_id(&ctx, dialog_id(KIND)));
    frame(app);
    frame(app);
}

fn reply(app: &VectorcraftApp, key: &str) -> Value {
    match fields(app).get(key) {
        Some(FieldValue::Json(v)) => v.clone(),
        other => panic!("{key} is {other:?}"),
    }
}

/// A document with a 72 pt (25.4 mm) square selected, and Cut opened from the File menu.
fn opened() -> VectorcraftApp {
    let mut app = app();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 72, "height": 72})).unwrap();
    crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
    frame(&mut app);
    app
}

#[test]
fn the_preview_follows_the_fields_and_the_selection() {
    let mut app = opened();
    assert!(is_open(&app));
    let first = reply(&app, PREVIEW);
    assert_eq!(first["pathCount"], 1);
    // More copies: more paths cut, further along the media.
    set(&mut app, "copies", json!(3));
    let copies = reply(&app, PREVIEW);
    assert_eq!(copies["pathCount"], 3);
    assert!(copies["bounds"][2].as_f64().unwrap() > first["bounds"][2].as_f64().unwrap(), "{copies}");
    // A new object, selected in place of the square: the preview cuts it alone.
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 36, "height": 36})).unwrap();
    frame(&mut app);
    assert_eq!(reply(&app, PREVIEW)["pathCount"], 3);
    // A change of the selection alone makes the preview again.
    app.run("select.all", json!({})).unwrap();
    frame(&mut app);
    assert_eq!(reply(&app, PREVIEW)["pathCount"], 6);
}

#[test]
fn a_refused_setting_shows_why_and_ok_keeps_the_dialog_open() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-refused");
    let file = dir.join("never.plt");
    set(&mut app, PATH, json!(file.to_string_lossy()));
    // Left of the media's corner.
    set(&mut app, "positionX", json!(-50.0));
    assert!(fields(&app).text(ERROR).is_some_and(|e| e.contains("left of")), "{:?}", fields(&app).text(ERROR));
    assert!(fields(&app).get(PREVIEW).is_none());
    confirm(&mut app);
    assert!(is_open(&app));
    assert!(!file.exists());
    // Back on the media, the reason goes and the preview returns.
    set(&mut app, "positionX", json!(5.0));
    assert!(fields(&app).text(ERROR).is_none());
    assert_eq!(reply(&app, PREVIEW)["pathCount"], 1);
}

#[test]
fn ok_writes_the_cut_file_and_remembers_the_settings() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-export");
    let file = dir.join("square.gpgl");
    set(&mut app, "machine", json!("generic-gpgl"));
    set(&mut app, "toolSpeed", json!(4));
    set(&mut app, "copies", json!(2));
    set(&mut app, PATH, json!(file.to_string_lossy()));
    confirm(&mut app);
    assert!(!is_open(&app));
    let written = std::fs::read(&file).unwrap();
    // GP-GL with the speed set, two copies of the square.
    assert!(written.starts_with(b"!4\x03"), "{:?}", String::from_utf8_lossy(&written));
    assert_eq!(written.iter().filter(|&&b| b == b'M').count(), 3, "two squares and the park");
    // Opened again: the machine, its speed and the copies are back.
    crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
    frame(&mut app);
    let f = fields(&app);
    assert_eq!(f.text("machine"), Some("generic-gpgl"));
    assert_eq!(f.int("toolSpeed"), Some(4));
    assert_eq!(f.int("copies"), Some(2));
    assert!(f.get(PATH).is_none());
}

#[test]
fn an_encoding_warning_reaches_the_status_line() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-warning");
    let file = dir.join("far.plt");
    // HP-GL measures y up from the bottom of 1,000 mm of media: past what older devices read.
    set(&mut app, "mediaLength", json!(1000.0));
    set(&mut app, PATH, json!(file.to_string_lossy()));
    confirm(&mut app);
    assert!(file.exists());
    assert!(app.ui.status.contains("older HP-GL devices"), "{}", app.ui.status);
}

#[test]
fn choosing_a_machine_loads_its_tool_settings() {
    let mut app = opened();
    set(&mut app, "machine", json!("silhouette-cameo-4"));
    let f = fields(&app);
    // The machine's own language and first tool.
    assert_eq!(f.text("language"), Some("silhouetteCameo4"));
    assert_eq!(f.text("tool"), Some("autoblade"));
    set(&mut app, "toolForce", json!(12));
    let dry = app.run("ui.cutDryRun", json!({})).unwrap();
    assert!(dry["transcript"].as_array().unwrap().iter().any(|l| l == "FX12,1"), "{dry}");
    assert_eq!(reply(&app, TRANSCRIPT)["lines"], dry["lines"]);
    // Another machine brings its own settings; the force it does not take goes.
    set(&mut app, "machine", json!("generic-hpgl"));
    let f = fields(&app);
    assert_eq!(f.text("language"), Some("hpgl"));
    assert!(f.get("toolForce").is_none());
    assert!(f.get(TRANSCRIPT).is_none(), "the program shown was for the other settings");
    // Back on the first machine, the force its Dry Run remembered returns.
    set(&mut app, "machine", json!("silhouette-cameo-4"));
    assert_eq!(fields(&app).int("toolForce"), Some(12));
    // A program made for another selection is not shown.
    app.run("ui.cutDryRun", json!({})).unwrap();
    frame(&mut app);
    assert!(fields(&app).get(TRANSCRIPT).is_some());
    app.run("select.none", json!({})).unwrap();
    frame(&mut app);
    assert!(fields(&app).get(TRANSCRIPT).is_none());
}

#[test]
fn the_blade_depth_goes_out_only_for_a_blade_the_machine_adjusts() {
    let mut app = opened();
    set(&mut app, "machine", json!("silhouette-cameo-4"));
    set(&mut app, "toolDepth", json!(6));
    let sends_depth = |app: &mut VectorcraftApp| {
        let dry = app.run("ui.cutDryRun", json!({})).unwrap();
        dry["transcript"].as_array().unwrap().iter().any(|l| l.as_str().is_some_and(|l| l.starts_with("TF")))
    };
    let dry = app.run("ui.cutDryRun", json!({})).unwrap();
    assert!(dry["transcript"].as_array().unwrap().iter().any(|l| l == "TF6,1"), "{dry}");
    // A ratchet blade is set by hand: the depth the field still holds is not sent.
    set(&mut app, "tool", json!("ratchet"));
    assert!(!sends_depth(&mut app));
    assert!(fields(&app).text(ERROR).is_none());
    // The older dialect sets no depth either.
    set(&mut app, "machine", json!("silhouette-cameo-2"));
    assert!(!sends_depth(&mut app));
}

#[test]
fn a_machine_with_no_program_shows_why() {
    let mut app = opened();
    set(&mut app, "machine", json!("silhouette-curio-2"));
    assert!(
        fields(&app).text(ERROR).is_some_and(|e| e.contains("no program is written for the Silhouette Curio 2")),
        "{:?}",
        fields(&app).text(ERROR)
    );
    assert!(fields(&app).get(PREVIEW).is_none());
}

#[test]
fn a_direct_dry_run_loads_a_newly_chosen_machine_first() {
    let mut app = opened();
    set(&mut app, "machine", json!("silhouette-cameo-4"));
    set(&mut app, "toolForce", json!(12));
    app.run("ui.cutDryRun", json!({})).unwrap();
    set(&mut app, "machine", json!("silhouette-cameo-4-plus"));
    set(&mut app, "toolForce", json!(3));
    app.run("ui.cutDryRun", json!({})).unwrap();
    set(&mut app, "machine", json!("silhouette-cameo-4"));
    assert_eq!(fields(&app).int("toolForce"), Some(12));
    // Another machine chosen and Dry Run before the next frame: the program and the remembered force are that machine's.
    put(&mut app, "machine", json!("silhouette-cameo-4-plus"));
    let dry = app.run("ui.cutDryRun", json!({})).unwrap();
    assert!(dry["transcript"].as_array().unwrap().iter().any(|l| l == "FX3,1"), "{dry}");
    assert_eq!(app.ui.cut["presets"]["silhouette-cameo-4-plus"]["toolForce"], 3);
    assert_eq!(app.ui.cut["presets"]["silhouette-cameo-4"]["toolForce"], 12);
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
fn closing_the_last_document_clears_the_preview_and_the_dry_run() {
    let mut app = opened();
    app.run("ui.cutDryRun", json!({})).unwrap();
    frame(&mut app);
    assert!(fields(&app).get(PREVIEW).is_some());
    assert!(fields(&app).get(TRANSCRIPT).is_some());
    assert!(app.session.close_document(0));
    frame(&mut app);
    assert!(fields(&app).get(PREVIEW).is_none());
    assert!(fields(&app).get(TRANSCRIPT).is_none());
}

#[test]
fn a_dry_run_for_settings_changed_back_is_not_shown_beside_the_preview() {
    let mut app = opened();
    assert_eq!(reply(&app, PREVIEW)["pathCount"], 1);
    // Dry Run for two copies, then one copy again before the next frame: the preview shown is still
    // the current one, and the two-copy program goes.
    put(&mut app, "copies", json!(2));
    app.run("ui.cutDryRun", json!({})).unwrap();
    assert!(fields(&app).get(TRANSCRIPT).is_some());
    put(&mut app, "copies", json!(1));
    frame(&mut app);
    assert_eq!(reply(&app, PREVIEW)["pathCount"], 1);
    assert!(fields(&app).get(TRANSCRIPT).is_none());
}

#[test]
fn ok_does_not_write_over_the_file_a_lossy_open_read() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-lossy");
    let file = dir.join("source.plt");
    std::fs::write(&file, b"original").unwrap();
    let path = file.to_string_lossy().to_string();
    // As if reading the file had left out text it can't read yet.
    let st = app.session.doc_mut().unwrap();
    st.imported_from = Some(path.clone());
    st.import_losses = vec!["hidden type".into()];
    set(&mut app, PATH, json!(path));
    confirm(&mut app);
    assert!(is_open(&app));
    assert_eq!(std::fs::read(&file).unwrap(), b"original");
    // Another file is written.
    let other = dir.join("copy.plt");
    set(&mut app, PATH, json!(other.to_string_lossy()));
    confirm(&mut app);
    assert!(!is_open(&app));
    assert!(other.exists());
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

#[test]
fn the_cut_order_is_listed_as_text_by_start_point() {
    assert_eq!(cut_order(&json!({"mediaPaths": []})), None);
    let two = json!({"mediaPaths": [[[5.0, 0.4], [9.0, 0.4]], [[0.0, 12.5], [3.0, 12.5]]]});
    assert_eq!(cut_order(&two).as_deref(), Some("Cut order, by start point in mm: 1 (5, 0.4); 2 (0, 12.5)."));
    let many: Vec<Value> = (0..ORDER_SHOWN + 3).map(|i| json!([[i, 0], [i, 1]])).collect();
    let text = cut_order(&json!({ "mediaPaths": many })).unwrap();
    assert!(text.contains(&format!("; {ORDER_SHOWN} ({}, 0).", ORDER_SHOWN - 1)), "{text}");
    assert!(text.ends_with(" 3 more paths follow."), "{text}");
}

#[test]
fn a_dry_run_refusal_stays_when_the_preview_is_made_again_in_the_same_frame() {
    use craft::ui::testing::Fixture;
    use std::cell::RefCell;
    use std::rc::Rc;

    let app = Rc::new(RefCell::new(app()));
    let shown = Rc::clone(&app);
    let mut fixture = Fixture::new(move |ui| {
        let mut app = shown.borrow_mut();
        let dialogs = app.dialogs().unwrap();
        dialogs.with(|host| host.run(ui));
        pump(&mut app, ui.ctx());
    });
    fixture.room(egui::vec2(1000.0, 900.0));
    let ctx = fixture.ctx().clone();
    {
        let mut app = app.borrow_mut();
        app.ui_ctx = Some(ctx.clone());
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 72, "height": 72})).unwrap();
        crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
    }
    fixture.settle();
    let set = |key: &str, value: Value| with(&app.borrow(), |h| h.set_json_field(&ctx, dialog_id(KIND), key, value)).unwrap();
    // The 25.4 mm square ends 25.42 mm across, on the media's edge: HP-GL writes 1,017 units (25.425 mm), past it.
    set("mediaWidth", json!(25.42));
    set("positionX", json!(0.02));
    fixture.settle();
    assert!(fields(&app.borrow()).text(ERROR).is_none(), "{:?}", fields(&app.borrow()).text(ERROR));
    assert!(fields(&app.borrow()).get(PREVIEW).is_some());
    // A changed field and Dry Run in one frame: the preview is made again, and the refusal stays.
    let at = fixture.by_label("Dry Run").expect("the Dry Run button").center();
    let button = |pressed: bool| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    fixture.frame(vec![egui::Event::PointerMoved(at)]).frame(vec![button(true)]);
    set("passes", json!(2));
    fixture.frame(vec![button(false)]).settle();
    let error = fields(&app.borrow()).text(ERROR).map(str::to_string);
    assert!(error.as_deref().is_some_and(|e| e.contains("past the media's width")), "{error:?}");
    assert!(fields(&app.borrow()).get(TRANSCRIPT).is_none());
}

#[test]
fn a_marked_preview_is_drawn_and_listed_where_it_lies_on_the_paper() {
    // A cut 50 mm across and 60 mm down the paper, measured from the first mark 10 mm in from its corner; the
    // Silhouette travel starts at the mark.
    let preview = json!({
        "mediaPaths": [[[40.0, 50.0], [50.0, 50.0]]],
        "mediaTravel": [[[0.0, 0.0], [40.0, 50.0]]],
        "bounds": [40.0, 50.0, 50.0, 60.0],
        "mediaWidth": 300.0,
        "mediaLength": 1000.0,
        "registration": {"system": "silhouette", "origin": [10.0, 10.0], "width": 190.0, "length": 200.0},
    });
    let (paths, travel) = on_paper(&preview);
    assert_eq!(paths[0][0], (50.0, 60.0));
    assert_eq!(travel[0], [(10.0, 10.0), (50.0, 60.0)]);
    // The paper reaches past the cut's bottom edge on the paper.
    let (_, length) = media_extent_mm(&preview, &travel);
    assert!(length > 70.0, "{length}");
    assert_eq!(cut_order(&preview).as_deref(), Some("Cut order, by start point in mm: 1 (50, 60)."));
    // Without marks the reply already measures from the paper's corner.
    let plain = json!({"mediaPaths": [[[40.0, 50.0], [50.0, 50.0]]], "mediaTravel": [], "bounds": [40.0, 50.0, 50.0, 60.0]});
    assert_eq!(on_paper(&plain).0[0][0], (40.0, 50.0));
}

#[test]
fn the_preview_media_reaches_the_travel_from_hp_gl_s_origin() {
    // A 25 mm cut near the top of 1,000 mm media: HP-GL's travel starts at the media's bottom.
    let preview = json!({"bounds": [0.0, 0.0, 25.0, 25.0], "mediaWidth": 300.0, "mediaLength": 1000.0});
    let travel = [[(0.0, 1000.0), (0.0, 0.0)]];
    assert_eq!(media_extent_mm(&preview, &travel), (300.0, 1000.0));
    // Without travel past the cut, the media ends a margin below it.
    let (_, length) = media_extent_mm(&preview, &[]);
    assert!((length - 27.5).abs() < 1e-9, "{length}");
}
