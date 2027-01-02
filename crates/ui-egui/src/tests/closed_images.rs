//! The decoded images of closed documents leave the store that the renderers share. Those that an open document, its undo
//! steps or the clipboard can still show stay.

use egui::{Pos2, vec2};
use serde_json::{Value, json};
use vectorcraft_doc::ImageBlob;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;
use crate::closed_memory::FRAMES_BETWEEN_SWEEPS;

/// A window without documents, whose canvas renders on this thread.
fn window() -> (VectorcraftApp, egui::Context) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.canvas.worker_started = true;
    let ctx = app.ui_ctx.clone().unwrap();
    (app, ctx)
}

fn frame(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))), ..Default::default() };
    crate::testing::app_frame(app, ctx, raw);
}

fn run(app: &mut VectorcraftApp, id: &str, params: Value) -> Value {
    app.run(id, params).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// Runs an engine command, whose clipboard is the session's own.
fn execute(app: &mut VectorcraftApp, id: &str, params: Value) {
    app.session.execute(id, &params).unwrap_or_else(|e| panic!("{id}: {e}"));
}

/// The file of a 40 × 30 image in a color that no other test uses, since tests can share the store.
fn png(blue: u8) -> Vec<u8> {
    let raw = [201, 17, blue, 255].repeat(40 * 30);
    let image =
        craft_image_codecs::Image::from_raw(40, 30, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, raw).unwrap();
    craft_image_codecs::encode(&image, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap()
}

/// Whether the store holds the decoded pixels of the file `png`.
fn decoded(png: &[u8]) -> bool {
    vectorcraft_render::image_cached(&ImageBlob::new("image/png", png.to_vec()))
}

/// Opens a document that shows the images `files` beside one another, and draws it.
#[track_caller]
fn open_with(app: &mut VectorcraftApp, ctx: &egui::Context, files: &[&[u8]]) {
    run(app, "file.new", json!({"width": 100, "height": 100}));
    for (i, file) in files.iter().enumerate() {
        let data = vectorcraft_format::base64_encode(file);
        run(app, "file.place", json!({"name": "image.png", "dataBase64": data, "link": false, "rect": [5 + 45 * i, 5, 40, 30]}));
    }
    draw(app, ctx, files);
}

/// Draws the active document until its images `files` are decoded.
#[track_caller]
fn draw(app: &mut VectorcraftApp, ctx: &egui::Context, files: &[&[u8]]) {
    for _ in 0..10 {
        frame(app, ctx);
    }
    for (i, file) in files.iter().enumerate() {
        assert!(decoded(file), "image {i} is drawn");
    }
}

/// An image of the closed document goes, whether the document can reopen or not, and one that an open document shows too
/// stays. The document that reopens shows its images again.
#[test]
fn a_close_drops_the_images_that_no_open_document_shows() {
    let (own, shared) = (png(1), png(2));
    for listed in [true, false] {
        let (mut app, ctx) = window();
        open_with(&mut app, &ctx, &[&shared]);
        open_with(&mut app, &ctx, &[&own, &shared]);
        if listed {
            run(&mut app, "file.close", json!({"index": 1}));
            if app.session.documents().len() > 1 {
                dont_save(&mut app);
            }
        } else {
            execute(&mut app, "file.close", json!({"index": 1}));
        }
        assert_eq!((app.session.documents().len(), app.session.closed_documents().len()), (1, usize::from(listed)));
        frame(&mut app, &ctx);
        assert!(!decoded(&own), "listed: {listed}");
        assert!(decoded(&shared), "listed: {listed}");

        if listed {
            run(&mut app, crate::closed_docs::LAST, json!({}));
            draw(&mut app, &ctx, &[&own, &shared]);
        }
    }
}

/// Answers Don't Save to the question of a close.
fn dont_save(app: &mut VectorcraftApp) {
    use craft::quit::CloseAnswer;
    use craft::ui::dialog::HostedUnsavedChangesDialog;
    let ctx = app.ui_ctx.clone().unwrap();
    app.dialogs().unwrap().with(|h| {
        h.get_mut::<HostedUnsavedChangesDialog>().expect("the question is open").set_answer(CloseAnswer::DontSave);
        assert!(h.confirm::<HostedUnsavedChangesDialog>(&ctx));
    });
    crate::dialogs::host::pump(app, &ctx);
}

/// Closes the documents in front of the first and draws a frame.
fn close_all_but_first(app: &mut VectorcraftApp, ctx: &egui::Context) {
    while app.session.documents().len() > 1 {
        run(app, "file.close", json!({"index": 1}));
        if app.dialogs().unwrap().with(|h| h.is_open::<craft::ui::dialog::HostedUnsavedChangesDialog>()) {
            dont_save(app);
        }
    }
    frame(app, ctx);
}

/// An image copied from the closed document stays decoded for Paste, and one that a step of an open document can bring
/// back stays decoded for Redo. Both go once the clipboard and the open document let go of them.
#[test]
fn images_that_paste_or_redo_can_bring_back_stay() {
    let file = png(3);
    let (mut app, ctx) = window();
    run(&mut app, "file.new", json!({"width": 100, "height": 100}));
    open_with(&mut app, &ctx, &[&file]);
    execute(&mut app, "edit.copy", json!({}));
    close_all_but_first(&mut app, &ctx);
    assert!(decoded(&file), "Paste can show it");

    execute(&mut app, "edit.paste", json!({}));
    execute(&mut app, "edit.undo", json!({}));
    app.session.clipboard = Default::default();
    // The next document shares the image's file with the redo step of the first.
    run(&mut app, "file.new", json!({"width": 100, "height": 100}));
    close_all_but_first(&mut app, &ctx);
    assert!(decoded(&file), "Redo can show it");
    execute(&mut app, "edit.redo", json!({}));
    draw(&mut app, &ctx, &[&file]);
    assert_eq!(app.session.active().unwrap().doc.images.len(), 1, "the image is back");

    execute(&mut app, "file.close", json!({"index": 0}));
    frame(&mut app, &ctx);
    assert!(!decoded(&file));
}

/// An image copied from a closed document goes at the next look after the clipboard takes something else, also when
/// earlier looks left it decoded for Paste.
#[test]
fn a_copied_image_goes_once_the_clipboard_lets_go_of_it() {
    let file = png(5);
    let (mut app, ctx) = window();
    run(&mut app, "file.new", json!({"width": 100, "height": 100}));
    open_with(&mut app, &ctx, &[&file]);
    execute(&mut app, "edit.copy", json!({}));
    close_all_but_first(&mut app, &ctx);
    for _ in 0..2 * FRAMES_BETWEEN_SWEEPS {
        app.tick(&ctx);
    }
    assert!(decoded(&file), "Paste can show it");

    execute(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
    execute(&mut app, "edit.copy", json!({}));
    for _ in 0..FRAMES_BETWEEN_SWEEPS {
        app.tick(&ctx);
    }
    assert!(!decoded(&file));
}

/// An image that a render thread decodes after the close goes at the next look for dropped art.
#[test]
fn an_image_decoded_after_the_close_goes_later() {
    let file = png(4);
    let (mut app, ctx) = window();
    run(&mut app, "file.new", json!({"width": 100, "height": 100}));
    open_with(&mut app, &ctx, &[&file]);
    let blob = app.session.active().unwrap().doc.images.values().next().unwrap().clone();
    close_all_but_first(&mut app, &ctx);
    assert!(!decoded(&file));

    assert!(vectorcraft_render::keep_decoded_image(&blob, image::DynamicImage::new_rgba8(40, 30)));
    assert!(decoded(&file));
    drop(blob);
    for _ in 0..FRAMES_BETWEEN_SWEEPS {
        app.tick(&ctx);
    }
    assert!(!decoded(&file));
}
