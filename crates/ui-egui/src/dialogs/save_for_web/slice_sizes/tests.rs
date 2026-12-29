//! The sizes the panes of Save for Web show for a document with slices, over jobs that the test runs itself.

use craft::host::{Host, InlineJobs, Jobs, ManualJobs};
use serde_json::{Value, json};

use super::super::export_of;
use super::super::tests::{app, frame, set, settle};
use super::*;

/// Save for Web, on the Optimized view with `settings`, over a document with a slice of its own and the slices that
/// fill the rest of the artboard. The app's background work runs on `jobs`.
fn opened(dir: &std::path::Path, jobs: Arc<dyn Jobs>, settings: Value) -> VectorcraftApp {
    let (mut app, _) = app(dir, false);
    let host = Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs).build();
    host.clone().install(app.ui_ctx.as_ref().expect("the app has a window"));
    app.host = Arc::new(host);
    app.run("object.slice.create", json!({"x": 0, "y": 0, "width": 30, "height": 20})).unwrap();
    app.run("webExport.settings", settings).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "view", json!("optimized"));
    app
}

/// The size `command` gives for the dialog's settings.
fn bytes_of(app: &mut VectorcraftApp, command: &str) -> u64 {
    let options = app.web_export.options.clone().expect("the dialog was shown");
    let p = export_of(app, &options, &app.web_export.table);
    app.session.execute(command, &p).unwrap()["bytes"].as_u64().unwrap()
}

/// The size of the files Save writes, together.
fn saved(app: &mut VectorcraftApp) -> u64 {
    bytes_of(app, "document.exportForWeb")
}

/// The size the Optimized pane shows.
fn shown(app: &VectorcraftApp) -> Option<u64> {
    app.web_export.slice_sizes.shown[0]
}

/// Runs the waiting jobs and hands the dialog what they measured.
fn measure(app: &mut VectorcraftApp, jobs: &ManualJobs) {
    jobs.run_all();
    settle(app);
}

/// The texts the window paints, once the dialog has faded in.
fn painted(app: &mut VectorcraftApp) -> String {
    let ctx = app.ui_ctx.clone().expect("the app has a window");
    let start = ctx.input(|input| input.time);
    let mut text = String::new();
    for k in 1..=4 {
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 1000.0)));
        let raw = egui::RawInput { screen_rect, time: Some(start + f64::from(k) * 0.25), ..Default::default() };
        text = crate::tests_labels::shapes_text(&crate::testing::app_frame(app, &ctx, raw));
    }
    text
}

/// `bytes` as the panes write a size.
fn size_text(bytes: u64) -> String {
    if bytes < 1024 { format!("{bytes} bytes") } else { format!("{:.1} KB", bytes as f64 / 1024.0) }
}

/// With slices, a pane shows the size of the files Save writes and not that of an image of the whole artboard. The
/// first size is waited for; after a change of the settings the pane keeps it until the new files are encoded.
#[test]
fn a_pane_shows_the_size_of_the_slice_files_together() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-slice-sizes");
    let jobs = Arc::new(ManualJobs::new());
    let mut app = opened(&dir, jobs.clone(), json!({"format": "png24", "percent": 400}));
    settle(&mut app);
    assert_eq!((shown(&app), app.web_export.slice_sizes.measuring.len()), (None, 1), "the pane waits for its first size");

    measure(&mut app, &jobs);
    let png = saved(&mut app);
    assert_ne!(png, bytes_of(&mut app, "document.exportForWeb.preview"), "the slice files are not the size of the whole image");
    assert_eq!(shown(&app), Some(png));
    assert!(app.web_export.slice_sizes.measuring.is_empty());
    let text = painted(&mut app);
    assert!(text.contains(&size_text(png)), "{} is not in {text}", size_text(png));

    // Two changes in a row: only the last one's files are measured.
    set(&mut app, "format", json!("gif"));
    settle(&mut app);
    let weak = Arc::downgrade(&app.web_export.slice_sizes.measuring[0].files);
    set(&mut app, "format", json!("jpeg"));
    settle(&mut app);
    assert_eq!(encoded_size(&weak, 0..1), Ok(0));
    assert!(weak.upgrade().is_none());
    assert_eq!((shown(&app), app.web_export.slice_sizes.measuring.len()), (Some(png), 1), "the last size until the new one is measured");
    measure(&mut app, &jobs);
    let jpeg = saved(&mut app);
    assert_ne!(jpeg, png);
    assert_eq!(shown(&app), Some(jpeg));
}

#[test]
fn a_pane_stops_measuring_while_hidden() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-slice-sizes-hidden");
    let jobs = Arc::new(ManualJobs::new());
    let mut app = opened(&dir, jobs.clone(), json!({"format": "png24", "percent": 400}));
    settle(&mut app);
    assert_eq!((shown(&app), app.web_export.slice_sizes.measuring.len()), (None, 1), "the pane waits for its first size");

    set(&mut app, "view", json!("original"));
    settle(&mut app);
    assert!(app.web_export.slice_sizes.measuring.is_empty());

    set(&mut app, "view", json!("optimized"));
    settle(&mut app);
    measure(&mut app, &jobs);
    assert_eq!(shown(&app), Some(saved(&mut app)));
}

/// Where jobs run on the interface thread, a pass encodes one slice file.
#[test]
fn a_pass_encodes_one_slice_file_where_jobs_run_inline() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-slice-sizes-inline");
    let mut app = opened(&dir, Arc::new(InlineJobs), json!({"format": "png24"}));
    // The Original view asks for no encode while the dialog opens.
    set(&mut app, "view", json!("original"));
    settle(&mut app);
    set(&mut app, "view", json!("fourUp"));
    for _ in 0..4 {
        if app.web_export.slice_sizes.measuring.is_empty() {
            frame(&mut app);
        }
    }
    let files: Vec<usize> = app.web_export.slice_sizes.measuring.iter().map(|m| m.files.files.len()).collect();
    assert_eq!(files.len(), 3, "one measurement for each encoded pane");
    assert!(files[0] > 1, "the slice made and the ones around it");
    let encoded = |app: &VectorcraftApp| app.web_export.slice_sizes.measuring.iter().map(|m| m.next).collect::<Vec<_>>();
    for pass in 1..=files[0] {
        assert_eq!(encoded(&app), [pass, 0, 0], "the other panes wait for their turn");
        assert_eq!(shown(&app), None, "the size is not known before the last file");
        frame(&mut app);
    }
    let saved = saved(&mut app);
    assert_eq!(shown(&app), Some(saved));
    for pass in 1..=files[1] {
        assert_eq!(encoded(&app), [pass, 0]);
        frame(&mut app);
    }
    for pass in 1..=files[2] {
        assert_eq!(encoded(&app), [pass]);
        frame(&mut app);
    }
    assert!(app.web_export.slice_sizes.measuring.is_empty());
    assert_eq!(app.web_export.slice_sizes.shown.map(|size| size.is_some()), [true; 3], "every pane has its size");
}

/// egui can run the window's pass again within a frame. Where jobs run on the interface thread, the second pass
/// encodes no further slice file, and the next frame goes on.
#[test]
fn a_frame_of_two_passes_encodes_one_slice_file_where_jobs_run_inline() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-slice-sizes-two-passes");
    let mut app = opened(&dir, Arc::new(InlineJobs), json!({"format": "png24"}));
    for _ in 0..4 {
        if app.web_export.slice_sizes.measuring.is_empty() {
            frame(&mut app);
        }
    }
    let encoded = |app: &VectorcraftApp| app.web_export.slice_sizes.measuring.iter().map(|m| m.next).collect::<Vec<_>>();
    assert_eq!(encoded(&app), [1], "the frame that asks for the size encodes the first file");
    let ctx = app.ui_ctx.clone().expect("the app has a window");
    let dialogs = app.dialogs().expect("the dialog is open");
    let mut passes = 0;
    let mut out = ctx.run_ui(Default::default(), |ui| {
        passes += 1;
        if passes == 1 {
            ui.ctx().request_discard("the window lays out again");
        }
        dialogs.with(|h| h.run(ui));
        crate::dialogs::host::pump(&mut app, ui.ctx());
    });
    out.textures_delta.clear();
    assert_eq!((passes, encoded(&app)), (2, vec![2]));
    settle(&mut app);
    assert!(app.web_export.slice_sizes.measuring.is_empty());
    assert_eq!(shown(&app), Some(saved(&mut app)));
}

/// Selected Slices follows the document's selection while the dialog is open. The pane shows zero bytes when no
/// selected slice produces an image. HTML output can save a page without images.
#[test]
fn a_pane_follows_the_selected_slices() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-slice-sizes-selected");
    let jobs = Arc::new(ManualJobs::new());
    let mut app = opened(&dir, jobs.clone(), json!({"format": "png24", "slices": "selected"}));
    settle(&mut app);
    measure(&mut app, &jobs);
    let slice = app.session.active().unwrap().selection.slices.clone();
    assert_eq!(slice.len(), 1, "a slice made is selected");
    let one = saved(&mut app);
    assert_eq!(shown(&app), Some(one));

    app.run("object.slice.select", json!({"slices": []})).unwrap();
    app.status("");
    settle(&mut app);
    assert_eq!(shown(&app), Some(0));
    assert!(app.ui.status.contains("no selected slice"), "the reason Save gives: {}", app.ui.status);

    app.run("object.slice.select", json!({"slices": [slice[0].0]})).unwrap();
    settle(&mut app);
    measure(&mut app, &jobs);
    assert_eq!(shown(&app), Some(one));

    app.run("object.slice.options", json!({"kind": "noImage"})).unwrap();
    settle(&mut app);
    assert_eq!(shown(&app), Some(0));
    assert_eq!(app.ui.status, webexport::NO_IMAGE_SLICE);

    set(&mut app, "html", json!(true));
    settle(&mut app);
    assert_eq!(shown(&app), Some(0));
    let options = app.web_export.options.as_ref().expect("the dialog was shown");
    let p = export_of(&app, options, &app.web_export.table);
    let export = app.session.execute("document.exportForWeb", &p).unwrap();
    let files = export["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert!(files[0]["name"].as_str().unwrap().ends_with(".html"));
}

/// A slice resized while the dialog is open changes the files Save writes, so the pane is measured again. A layer
/// targeted without a change of the selection is another selected slice, so the art is not the same.
#[test]
fn a_pane_follows_the_slices_of_the_document() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-slice-sizes-resized");
    let jobs = Arc::new(ManualJobs::new());
    let mut app = opened(&dir, jobs.clone(), json!({"format": "png24", "slices": "user"}));
    settle(&mut app);
    measure(&mut app, &jobs);
    let small = shown(&app).expect("the pane is measured");

    let slice = app.session.active().unwrap().selection.slices[0].0;
    app.run("object.slice.setRect", json!({"id": slice, "x": 0, "y": 0, "width": 60, "height": 38})).unwrap();
    settle(&mut app);
    measure(&mut app, &jobs);
    let large = saved(&mut app);
    assert_ne!(large, small);
    assert_eq!(shown(&app), Some(large));

    let layer = app.session.active().unwrap().doc.layers[0].id.0;
    app.run("object.slice.make", json!({"ids": [layer]})).unwrap();
    let before = super::super::art_key(&app);
    app.run("layer.target", json!({"id": layer, "preserveSelection": true})).unwrap();
    assert_ne!(super::super::art_key(&app), before);
}

#[test]
fn a_pane_shows_zero_bytes_when_the_only_user_slice_is_outside_the_artboard() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-slice-sizes-outside");
    let jobs = Arc::new(ManualJobs::new());
    let mut app = opened(&dir, jobs.clone(), json!({"format": "png24", "slices": "user"}));
    settle(&mut app);
    measure(&mut app, &jobs);
    assert!(shown(&app).is_some_and(|bytes| bytes > 0));

    let slice = app.session.active().unwrap().selection.slices[0].0;
    app.run("object.slice.setRect", json!({"id": slice, "x": 70, "y": 0, "width": 30, "height": 20})).unwrap();
    app.status("");
    settle(&mut app);
    assert_eq!(shown(&app), Some(0));
    assert!(app.ui.status.contains("no user slice"), "{}", app.ui.status);
    assert!(matches!(&app.web_export.render, Some((_, Ok(_)))));
}

/// A closed measurement channel and an encode error both show a failure reason in the pane.
#[test]
fn a_pane_says_that_its_files_could_not_be_measured() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-slice-sizes-lost");
    for error in [None, Some("the encoder failed")] {
        let jobs = Arc::new(ManualJobs::new());
        let mut app = opened(&dir, jobs, json!({"format": "png24"}));
        settle(&mut app);
        let (sender, receiver) = channel();
        if let Some(reason) = error {
            sender.send(Err(reason.to_string())).unwrap();
        }
        drop(sender);
        app.web_export.slice_sizes.measuring[0].step = Some(receiver);
        settle(&mut app);
        assert!(app.web_export.slice_sizes.measuring.is_empty());
        let text = painted(&mut app);
        assert!(text.contains(error.unwrap_or(NOT_MEASURED)), "{text}");
    }
}
