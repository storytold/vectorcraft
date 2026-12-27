use super::*;
use crate::VectorcraftApp;
use crate::dialogs::save_pdf::SavePdfJob;
use crate::tests::panel_harness::Panel;
use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::{HostedParamDialog, HostedPdfExport};
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::{FlattenOptions, bristle_strokes};

/// A frame of the whole app: the shell pass runs the dialog host, then the pump.
fn frame(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap();
    crate::testing::app_frame(app, &ctx, egui::RawInput::default());
}

/// A document with a half-transparent red square over a blue one, both selected.
fn scene() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    for (x, color) in [(10, "#0000ff"), (60, "#ff0000")] {
        let id = app.run("shape.rectangle", json!({"x": x, "y": x, "width": 100, "height": 100})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"color": color, "ids": [id]})).unwrap();
        app.run("paint.setStroke", json!({"none": true, "ids": [id]})).unwrap();
    }
    app.run("transparency.set", json!({"opacity": 50})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app
}

fn open_dialog(app: &mut VectorcraftApp) -> DialogId {
    app.run("ui.flattenTransparencyDialog", json!({})).unwrap();
    frame(app);
    app.flatten_dialog.open.as_ref().unwrap().id
}

fn open_scene() -> (VectorcraftApp, DialogId) {
    let mut app = scene();
    let id = open_dialog(&mut app);
    (app, id)
}

fn transparent_left(app: &VectorcraftApp) -> bool {
    let mut any = false;
    for l in &app.session.doc().unwrap().doc.layers {
        l.walk(&mut |n| any |= n.opacity < 1.0 && !n.is_container());
    }
    any
}

fn set(app: &VectorcraftApp, id: DialogId, field: &str, value: Value) {
    let ctx = app.ui_ctx.clone().unwrap();
    app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, id, field, value)).unwrap();
}

fn number(app: &VectorcraftApp, id: DialogId, key: &str) -> f64 {
    app.dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(id).and_then(|d| d.fields().number(key))).unwrap()
}

fn confirm(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap();
    // A held OK answers in the frames after the press.
    app.dialogs().unwrap().with(|h| h.confirm::<HostedParamDialog>(&ctx));
    frame(app);
    frame(app);
}

#[test]
fn cancel_rolls_the_preview_back_and_ok_flattens_as_one_step() {
    let (mut app, id) = open_scene();
    let before = app.session.doc().unwrap().doc.clone();
    let undo = app.session.doc().unwrap().history.undo.len();
    assert!(!app.session.in_interaction(), "no preview until it is turned on");
    set(&app, id, "preview", json!(true));
    frame(&mut app);
    assert!(app.session.in_interaction() && !transparent_left(&app), "previewed on the canvas");
    let ctx = app.ui_ctx.clone().unwrap();
    app.dialogs().unwrap().with(|h| h.cancel::<HostedParamDialog>(&ctx));
    frame(&mut app);
    assert!(app.flatten_dialog.open.is_none() && !app.session.in_interaction());
    assert_eq!(app.session.doc().unwrap().doc, before, "Cancel rolls back");
    // OK without a preview flattens with the dialog's options as one undo step.
    let id = open_dialog(&mut app);
    set(&app, id, "preset", json!("High Resolution"));
    assert_eq!(number(&app, id, "lineArtPpi"), 1200.0, "a preset set from outside loads");
    set(&app, id, "balance", json!(0));
    confirm(&mut app);
    assert!(app.flatten_dialog.open.is_none());
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1);
    let mut images = 0;
    st.doc.layers[0].walk(&mut |n| images += matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)) as usize);
    assert_eq!(images, 1, "balance 0 rasterizes");
    assert!(!transparent_left(&app));
}

/// [`scene`] with a second drawing holding a half-transparent square, the first one active.
fn two_drawings() -> VectorcraftApp {
    let mut app = scene();
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 80, "height": 80})).unwrap();
    app.run("transparency.set", json!({"opacity": 50})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app
}

fn activate(app: &mut VectorcraftApp, index: usize) {
    app.run("document.activate", json!({"index": index})).unwrap();
    frame(app);
}

fn undo_steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

fn refused(app: &VectorcraftApp, id: DialogId) -> bool {
    matches!(app.dialogs().unwrap().with(|h| h.held_state(id)), Some(craft::ui::dialog::HeldOk::Refused(_)))
}

#[test]
fn flatten_preview_pauses_in_a_second_drawing() {
    let mut app = two_drawings();
    let id = open_dialog(&mut app);
    set(&app, id, "preview", json!(true));
    frame(&mut app);
    assert!(!transparent_left(&app), "previewed in the first drawing");
    activate(&mut app, 1);
    assert!(!app.session.in_interaction(), "no preview in the second drawing");
    assert!(transparent_left(&app), "the second drawing is not flattened");

    activate(&mut app, 0);
    assert!(app.session.in_interaction() && !transparent_left(&app), "the preview is back in the first drawing");
    let steps = undo_steps(&app);
    confirm(&mut app);
    assert!(app.flatten_dialog.open.is_none() && !app.session.in_interaction());
    assert_eq!(undo_steps(&app), steps + 1);
    activate(&mut app, 1);
    assert!(transparent_left(&app), "OK left the second drawing alone");
}

#[test]
fn flatten_ok_waits_for_its_original_drawing() {
    let mut app = two_drawings();
    let id = open_dialog(&mut app);
    activate(&mut app, 1);
    let steps = undo_steps(&app);
    confirm(&mut app);
    assert!(refused(&app, id), "OK in the second drawing is refused");
    assert!(transparent_left(&app) && !app.session.in_interaction());
    assert_eq!(undo_steps(&app), steps);

    activate(&mut app, 0);
    crate::tests::picks::answer_dialog(&mut app, id, &[], true);
    assert!(app.flatten_dialog.open.is_none());
    assert!(!transparent_left(&app), "OK flattens the first drawing");
    activate(&mut app, 1);
    assert!(transparent_left(&app));
}

#[test]
fn a_refused_flatten_stays_on_its_original_drawing() {
    let mut app = two_drawings();
    let id = open_dialog(&mut app);
    app.run("select.none", json!({})).unwrap();
    confirm(&mut app);
    assert!(refused(&app, id), "OK with nothing selected is refused");
    activate(&mut app, 1);
    let steps = undo_steps(&app);
    crate::tests::picks::answer_dialog(&mut app, id, &[], true);
    assert!(refused(&app, id), "OK in the second drawing is still refused");
    assert!(transparent_left(&app));
    assert_eq!(undo_steps(&app), steps);
}

#[test]
fn flatten_ok_refuses_a_reverted_drawing() {
    let mut app = scene();
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    let folder = vectorcraft_testkit::TempDir::new("flatten-opening-revert");
    app.run("file.saveAs", json!({"path": folder.join("drawing.vectorcraft")})).unwrap();
    app.run("shape.rectangle", json!({"x": 150, "y": 150, "width": 20, "height": 20})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let id = open_dialog(&mut app);
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    app.run("select.all", json!({})).unwrap();
    frame(&mut app);
    let steps = undo_steps(&app);
    confirm(&mut app);
    assert!(refused(&app, id), "OK in the reverted drawing is refused");
    assert!(transparent_left(&app));
    assert_eq!(undo_steps(&app), steps);
}

#[test]
fn cancelling_flatten_leaves_a_second_drawings_interaction_alone() {
    let mut app = two_drawings();
    let id = open_dialog(&mut app);
    set(&app, id, "preview", json!(true));
    frame(&mut app);
    activate(&mut app, 1);
    app.session.begin_interaction("The second drawing's edit").unwrap();
    let ctx = app.ui_ctx.clone().unwrap();
    app.dialogs().unwrap().with(|h| h.cancel::<HostedParamDialog>(&ctx));
    frame(&mut app);
    assert!(app.flatten_dialog.open.is_none());
    assert_eq!(app.session.active().unwrap().interaction.as_ref().unwrap().label, "The second drawing's edit");
}

#[test]
fn ok_says_in_the_status_bar_when_an_image_could_not_be_decoded() {
    const WARNING: &str = "an image couldn't be decoded and is missing from the picture";
    // A PNG whose header reads but whose pixel data is cut short.
    let img = craft_image_codecs::Image::from_raw(
        64,
        32,
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        [200u8, 30, 30, 255].repeat(64 * 32),
    )
    .unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    for preview in [true, false] {
        let mut app = scene();
        let placed = vectorcraft_testkit::fixtures::place_cut_png(&mut app.session, &png, json!({}));
        // The image is half transparent itself, so Flatten Transparency flattens it wherever it was placed.
        app.run("transparency.set", json!({"ids": placed["ids"], "opacity": 50})).unwrap();
        app.run("select.all", json!({})).unwrap();
        let id = open_dialog(&mut app);
        set(&app, id, "preview", json!(preview));
        frame(&mut app);
        assert_eq!(app.session.in_interaction(), preview);
        app.status("");
        confirm(&mut app);
        assert_eq!(app.ui.status, WARNING, "preview {preview}");
    }
}

/// The dialog shows the warning before OK, and OK repeats it in the status bar.
#[test]
fn a_document_with_many_bristle_strokes_warns_in_the_dialog_and_after_ok() {
    for (count, warns) in [(bristle_strokes::LIMIT, false), (bristle_strokes::LIMIT + 1, true)] {
        let mut app = scene();
        let transparent = app.session.doc().unwrap().selection.objects.iter().map(|id| id.0).collect::<Vec<_>>();
        assert_eq!(transparent.len(), 2);
        let brushed: Vec<Value> = (0..count)
            .map(|i| {
                let (x, y) = (170 + i % 5 * 6, 10 + i / 5 * 6);
                app.run("shape.rectangle", json!({"x": x, "y": y, "width": 3, "height": 3})).unwrap()["id"].clone()
            })
            .collect();
        app.run("brush.apply", json!({"name": "Bristle Round", "ids": brushed})).unwrap();
        app.run("select.set", json!({"ids": transparent})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(900.0, 900.0));
        open(&mut *panel.app()).unwrap();
        panel.frame();
        let shown = format!("⚠ {}", bristle_strokes::WARNING);
        assert_eq!(panel.shows_value(&shown), warns, "{count} strokes: {:?}", panel.values());
        panel.app().status("");
        panel.click("OK");
        panel.frame();
        panel.frame();
        let app = panel.app();
        assert!(app.flatten_dialog.open.is_none() && !transparent_left(&app));
        assert_eq!(app.ui.status.contains(bristle_strokes::WARNING), warns, "{count} strokes: {}", app.ui.status);
    }
}

#[test]
fn save_preset_keeps_the_options_and_lists_them() {
    let (mut app, id) = open_scene();
    let ctx = app.ui_ctx.clone().unwrap();
    set(&app, id, "balance", json!(30));
    let fields = app.dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(id).map(|d| d.fields().clone())).unwrap();
    let params = command_params(&option_params(&[], ""), &fields, &[]).unwrap();
    // The `Create` the presets row raises runs this.
    create(&mut app, &ctx, id, params.clone(), "Thirty");
    let saved = &app.session.prefs.flattener_presets;
    assert_eq!((saved.len(), saved[0].name.as_str(), saved[0].options.balance), (1, "Thirty", 30.0));
    set(&app, id, "preset", json!("Low Resolution"));
    assert_eq!(number(&app, id, "balance"), 75.0);
    set(&app, id, "preset", json!("Thirty"));
    assert_eq!(number(&app, id, "balance"), 30.0);
    // Built-in presets can't be replaced.
    create(&mut app, &ctx, id, params, "High Resolution");
    assert_eq!(app.session.prefs.flattener_presets.len(), 1);
}

#[test]
fn flattened_art_resolution_keeps_a_live_keyboard_edit() {
    assert_live_resolution(false);
}

#[test]
fn pdf_flattener_resolution_keeps_a_live_keyboard_edit() {
    assert_live_resolution(true);
}

fn assert_live_resolution(custom: bool) {
    use craft::ui::testing::Fixture;
    use std::cell::RefCell;
    use std::rc::Rc;

    let app = Rc::new(RefCell::new(scene()));
    let shown = app.clone();
    let mut fixture = Fixture::new(move |ui| {
        let mut app = shown.borrow_mut();
        let dialogs = app.dialogs().unwrap();
        dialogs.with(|host| host.run(ui));
        super::super::host::pump(&mut app, ui.ctx());
    });
    fixture.room(egui::vec2(880.0, 720.0));
    let ctx = fixture.ctx().clone();
    let document = app.borrow().session.active().unwrap().uid;
    let mut job = SavePdfJob {
        document,
        path: None,
        save_mode: None,
        suggested_from: None,
        flattener: Some(FlattenOptions { line_art_ppi: 611.0, ..FlattenOptions::default() }),
        tagged: false,
        selection: false,
        export_as_scope: None,
    };
    let parent = HostedPdfExport::new(vectorcraft_pdf::APP, vectorcraft_pdf::PdfSettings::default());
    let id = {
        let mut app = app.borrow_mut();
        app.ui_ctx = Some(ctx.clone());
        if custom {
            let dialog = custom_dialog(&ctx, &parent, &job, &[]);
            app.dialogs().unwrap().with(|host| host.open(dialog))
        } else {
            open(&mut *app).unwrap();
            app.flatten_dialog.open.as_ref().unwrap().id
        }
    };
    fixture.settle();
    let field = fixture
        .by_label("Line Art and Text Resolution")
        .or_else(|| fixture.by_label("Line Art and Text Resolution:"))
        .expect("the hosted resolution field");
    if custom {
        let fields = app.borrow().dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(id).unwrap().fields().clone());
        assert_eq!(fields.number("lineArtPpi"), Some(611.0), "the PDF dialog opens with the job's own resolution");
    }
    fixture.click(&field).key(egui::Key::A, egui::Modifiers::COMMAND).type_text("399").key(egui::Key::Tab, egui::Modifiers::NONE).settle();
    let app = app.borrow();
    let fields = app.dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(id).unwrap().fields().clone());
    assert_eq!(fields.number("lineArtPpi"), Some(399.0), "the hosted form keeps its keyboard edit");
    if custom {
        apply_custom(&mut job, &parent, &fields, &[]).unwrap();
        assert_eq!(job.flattener.unwrap().line_art_ppi, 399.0);
    } else {
        let params = command_params(&option_params(&[], ""), &fields, &[]).unwrap();
        assert_eq!(params["lineArtPpi"], 399.0);
    }
}
