use std::path::PathBuf;
use std::sync::Arc;

use craft::host::{Host, ManualJobs};
use egui::Ui;
use serde_json::json;
use vectorcraft_color::{Color, Paint, Swatch};
use vectorcraft_engine::Session;

use super::super::plates_section;
use super::*;
use crate::testing::in_own_process;
use crate::tests::panel_harness::Panel;

const PREVIEW: &str = "Overprint Preview (separations)";
const WARNING: &str = "A placed file has not been read in full, so its inks may be missing.";
const INK: &str = "Label Red";
/// The row of [`INK`]'s plate.
const PLATE: &str = "Label Red (spot)";
/// How the scan of a file read in full ends.
const READ: PlacedScan = PlacedScan { complete: true, found: Vec::new(), after: 0, limited: false };

/// The panel as a window shows it: the finished reads are taken before the panel is drawn.
fn frame(app: &mut VectorcraftApp, ui: &mut Ui) {
    poll(app);
    plates_section(app, ui);
}

/// A panel over an opened document that places a file which nothing has read yet, the jobs, which wait
/// until the test runs them, the file's path and its bytes. The file's art is filled with a spot ink of
/// its own, `ink`, when there is one.
fn window(tag: &str, ink: Option<&str>) -> (Panel, Arc<ManualJobs>, PathBuf, Vec<u8>) {
    let dir = vectorcraft_testkit::temp_dir(tag);
    let (file, parent) = (dir.join("label.vectorcraft"), dir.join("parent.vectorcraft"));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    let art = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 50})).unwrap();
    if let Some(ink) = ink {
        s.execute("swatch.new", &json!({"name": ink, "color": {"c": 0, "m": 100, "y": 100, "k": 0}, "spot": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [art["id"]], "swatch": ink})).unwrap();
    }
    s.execute("document.save", &json!({"path": file})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("file.place", &json!({"path": file, "at": [200, 150]})).unwrap();
    s.execute("document.save", &json!({"path": parent})).unwrap();
    // The file is away while the document opens, so that opening cannot read it.
    let bytes = std::fs::read(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("document.open", &json!({"path": parent})).unwrap();
    std::fs::write(&file, &bytes).unwrap();

    let jobs = Arc::new(ManualJobs::new());
    app.host = Arc::new(Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs.clone()).build());
    (Panel::new(app, frame), jobs, file, bytes)
}

/// Turning the preview on returns before the placed file is read. The plate of its ink comes with the
/// next frame after the read, shown as every plate is, and the canvas draws again.
#[test]
fn turning_the_preview_on_reads_the_placed_files_in_a_job() {
    if !in_own_process("panels::separations::reads::tests::turning_the_preview_on_reads_the_placed_files_in_a_job") {
        return;
    }
    let (mut panel, jobs, ..) = window("ui-plate-reads-on", Some(INK));
    assert_eq!(jobs.waiting(), 0, "nothing is read while the preview is off");
    panel.click(PREVIEW);
    assert!(proof::view().every_plate);
    assert_eq!(jobs.waiting(), 1, "the read waits for its worker");
    assert!(!panel.shows(PLATE));
    assert!(panel.is_live(WARNING));
    assert!(!panel.take_said().iter().any(|said| said.contains("Plates added")));
    assert_eq!(panel.app().plate_reads.redraws, 0);

    assert!(jobs.run_next());
    panel.frame();
    assert!(panel.shows(PLATE));
    assert!(!panel.is_live(WARNING));
    assert!(panel.take_said().contains(&"Plates added: Label Red".to_string()));
    assert!(proof::view().shows_plate(INK));
    assert_eq!(panel.app().plate_reads.redraws, 1, "the canvas draws the file's inks");
    panel.frame();
    assert_eq!(jobs.waiting(), 0, "the file is read once");
}

/// A read redraws the canvas: it counts in the canvas's frame key while the preview is on and the
/// document has images, and the key holds 0 otherwise.
#[test]
fn a_read_changes_the_canvas_key_only_in_the_preview_of_a_document_with_images() {
    if !in_own_process("panels::separations::reads::tests::a_read_changes_the_canvas_key_only_in_the_preview_of_a_document_with_images") {
        return;
    }
    let (mut panel, jobs, ..) = window("ui-plate-reads-canvas", Some(INK));
    let ctx = crate::testing::ui_context();
    let drawn = |panel: &Panel| {
        let mut app = panel.app();
        app.canvas.worker_started = true; // render on this thread
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let raw = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| crate::canvas::show(&mut app, ui));
        out.textures_delta.clear();
        let key = app.canvas.key.as_ref().expect("a frame was rendered");
        (key.doc, key.placed_inks)
    };
    panel.click(PREVIEW);
    let (document, before) = drawn(&panel);
    assert_eq!(before, 0, "the file has not been read");
    while jobs.run_next() {}
    panel.frame();
    assert!(panel.shows(PLATE));
    assert_eq!(drawn(&panel), (document, 1), "the read draws the canvas again");

    panel.app().session.execute("view.separationsPreview", &json!({"on": false})).unwrap();
    assert_eq!(drawn(&panel), (document, 0), "the preview is off");
    panel.app().session.execute("view.separationsPreview", &json!({"on": true})).unwrap();
    panel.app().session.execute("file.new", &json!({})).unwrap();
    let (other, inks) = drawn(&panel);
    assert_ne!(other, document);
    assert_eq!(inks, 0, "the document has no image");
    assert_eq!(panel.app().plate_reads.redraws, 1, "the read is still counted");
}

/// The panel's body is drawn again while a file is read, also when nothing that it shows changed.
#[test]
fn the_panel_is_pending_while_a_file_is_read() {
    if !in_own_process("panels::separations::reads::tests::the_panel_is_pending_while_a_file_is_read") {
        return;
    }
    let (mut panel, jobs, ..) = window("ui-plate-reads-pending", Some(INK));
    let ctx = crate::testing::ui_context();
    let pending = |panel: &Panel| crate::dock::inputs::pending(&panel.app(), &ctx, "separations");
    assert!(!pending(&panel));
    panel.click(PREVIEW);
    assert!(pending(&panel), "the read waits for its worker");
    assert!(jobs.run_next());
    panel.frame();
    assert!(!pending(&panel), "the read ended");
}

/// A read that ends in the frame which shows an edit has its plate announced, and the ink that the edit
/// added to the document is not.
#[test]
fn a_read_that_ends_with_an_edit_has_its_plate_announced() {
    if !in_own_process("panels::separations::reads::tests::a_read_that_ends_with_an_edit_has_its_plate_announced") {
        return;
    }
    let (mut panel, jobs, ..) = window("ui-plate-reads-edit", Some(INK));
    panel.click(PREVIEW);
    panel.take_said();
    assert!(jobs.run_next());
    let own = json!({"name": "Own Ink", "color": {"c": 0, "m": 60, "y": 100, "k": 0}, "spot": true});
    panel.app().session.execute("swatch.new", &own).unwrap();
    panel.frame();
    assert!(panel.shows(PLATE) && panel.shows("Own Ink (spot)"));
    let said: Vec<String> = panel.take_said().into_iter().filter(|said| said.starts_with("Plates added")).collect();
    assert_eq!(said, ["Plates added: Label Red"]);
}

#[test]
fn added_plates_are_those_of_a_read_or_of_the_same_revision() {
    let inks = |names: &[&str]| {
        let mut doc = Document::new(100.0, 50.0);
        doc.swatches.extend(names.iter().map(|name| Swatch {
            name: (*name).into(),
            paint: Paint::solid(Color::gray(0.5)),
            global: true,
            spot: true,
        }));
        doc
    };
    let catalog = |names: &[&str]| Rc::new(proof::placed_plates(&inks(names), proof::PlacedFiles::Held));
    let doc = inks(&["Own Ink"]);
    let mut reads = PlateReads::default();
    assert!(reads.added(1, 1, &doc, &catalog(&["Label Red"])).is_empty());
    let expanded = catalog(&["Label Red", "Label Blue"]);
    assert_eq!(reads.added(1, 1, &doc, &expanded), ["Label Blue"]);
    assert!(reads.added(1, 1, &doc, &expanded).is_empty());
    assert!(reads.added(1, 2, &doc, &catalog(&["Label Red", "Label Blue", "Label Green"])).is_empty());
    assert!(reads.added(2, 2, &doc, &catalog(&["Label Gold"])).is_empty());

    let (tx, brought) = channel();
    reads.running.push(Reading { document: 2, revision: 2, files: vec![10], token: CancelToken::new(), brought });
    let two = catalog(&["Label Gold", "Own Ink", "Label Blue"]);
    assert_eq!(reads.added(2, 3, &doc, &two), ["Label Blue"], "an edit while a file is read");
    drop(tx);
    reads.collect();
    let three = catalog(&["Label Gold", "Own Ink", "Label Blue", "Label Green"]);
    assert_eq!(reads.added(2, 4, &doc, &three), ["Label Green"], "an edit in the frame after the read ended");
    assert!(reads.added(2, 5, &doc, &catalog(&["Label Teal"])).is_empty(), "no file is read any more");
}

#[test]
fn lookup_counts_spot_changes_when_collect_counted_no_redraw() {
    let catalog = |names: &[&str], gray| {
        let mut doc = Document::new(100.0, 50.0);
        doc.swatches.extend(names.iter().map(|name| Swatch {
            name: (*name).into(),
            paint: Paint::solid(Color::gray(gray)),
            global: true,
            spot: true,
        }));
        let mut plates = proof::placed_plates(&doc, proof::PlacedFiles::Held);
        plates.unread.push(10);
        Rc::new(plates)
    };
    let original = catalog(&["Label Red"], 0.5);
    let expanded = catalog(&["Label Red", "Label Blue"], 0.5);
    let recolored = catalog(&["Label Red", "Label Blue"], 0.25);
    let mut reads = PlateReads::default();

    assert!(!reads.count_newly_read(1, 1, &original, false));
    assert!(reads.count_newly_read(1, 1, &expanded, false), "new spot plate with the same unread files");
    assert!(!reads.count_newly_read(1, 1, &expanded, false), "same catalog");
    assert_eq!(reads.redraws, 1);

    assert!(reads.count_newly_read(1, 1, &recolored, false), "the plate colors changed");
    assert_eq!(reads.redraws, 2);

    assert!(!reads.count_newly_read(1, 1, &expanded, true), "collect counted a redraw");
    assert!(!reads.count_newly_read(1, 1, &expanded, false), "the lookup kept the catalog");
    assert!(!reads.count_newly_read(1, 2, &original, false), "another revision");
    assert_eq!(reads.redraws, 2);
}

/// A command can read a file placed in a placed file while another one there stays missing. The outer file
/// is then still unread and no plate is new, but the art changes. Letting go of a file redraws nothing.
#[test]
fn lookup_counts_a_nested_file_that_a_command_read() {
    let catalog = |read: &[u64]| {
        let mut plates = proof::placed_plates(&Document::new(100.0, 50.0), proof::PlacedFiles::Held);
        plates.unread.push(10);
        plates.read.extend(read);
        Rc::new(plates)
    };
    let mut reads = PlateReads::default();
    assert!(!reads.count_newly_read(1, 1, &catalog(&[10]), false));
    assert!(reads.count_newly_read(1, 1, &catalog(&[10, 11]), false), "the nested file was read");
    assert!(!reads.count_newly_read(1, 1, &catalog(&[10, 11]), false), "the same files");
    assert!(!reads.count_newly_read(1, 1, &catalog(&[10]), false), "a file was let go");
    assert_eq!(reads.redraws, 1);
}

/// A plate's command from the panel reads no file: the plates it lists are those of the files read
/// already. An ink found after a plate was hidden is hidden too, until every plate is shown again.
#[test]
fn hiding_a_plate_reads_nothing_and_leaves_a_later_ink_hidden() {
    if !in_own_process("panels::separations::reads::tests::hiding_a_plate_reads_nothing_and_leaves_a_later_ink_hidden") {
        return;
    }
    let (mut panel, jobs, ..) = window("ui-plate-reads-hide", Some(INK));
    panel.click(PREVIEW);
    let reads = reads_revision();
    panel.secondary_click("Cyan");
    panel.click_menu_item("Hide Plate");
    assert!(!proof::view().shows_plate("Cyan"));
    panel.secondary_click("Black");
    panel.click_menu_item("Show Only This Plate");
    assert!(!proof::view().shows_plate("Magenta"));
    assert_eq!(reads_revision(), reads, "the panel's commands read no file");
    assert_eq!(jobs.waiting(), 1);

    assert!(jobs.run_next());
    panel.frame();
    assert!(panel.shows(PLATE));
    assert!(!proof::view().shows_plate(INK));
    panel.secondary_click(PLATE);
    panel.click_menu_item("Show All Plates");
    assert!(proof::view().every_plate);
    assert_eq!(jobs.waiting(), 0);
}

/// A read that ends after another document came to the front adds no plate there and shows in its own
/// document when that comes back.
#[test]
fn a_read_that_ends_in_another_document_shows_only_in_its_own() {
    if !in_own_process("panels::separations::reads::tests::a_read_that_ends_in_another_document_shows_only_in_its_own") {
        return;
    }
    let (mut panel, jobs, ..) = window("ui-plate-reads-switch", Some(INK));
    panel.click(PREVIEW);
    panel.app().session.execute("file.new", &json!({})).unwrap();
    panel.frame();
    assert!(jobs.run_next());
    panel.frame();
    assert!(!panel.shows(PLATE));
    assert!(!panel.is_live(WARNING), "the new document places no file");
    panel.app().session.execute("document.activate", &json!({"index": 0})).unwrap();
    panel.frame();
    assert!(panel.shows(PLATE));
    assert_eq!(jobs.waiting(), 0);
}

/// Closing the document or turning the preview off stops the read before its next file. Turning the
/// preview on again reads the files once the stopped read has ended.
#[test]
fn a_read_no_longer_wanted_is_stopped() {
    if !in_own_process("panels::separations::reads::tests::a_read_no_longer_wanted_is_stopped") {
        return;
    }
    let (mut panel, jobs, ..) = window("ui-plate-reads-stop", Some(INK));
    let redraws = |panel: &Panel| panel.app().plate_reads.redraws;
    panel.click(PREVIEW);
    panel.click(PREVIEW);
    assert!(proof::view().separations.is_none());
    panel.click(PREVIEW);
    assert_eq!(jobs.waiting(), 1, "the next read waits for the stopped one");
    assert!(jobs.run_next());
    panel.frame();
    assert_eq!(redraws(&panel), 0, "the stopped read brought no file");
    assert!(!panel.shows(PLATE));
    assert_eq!(jobs.waiting(), 1);

    panel.app().session.execute("file.close", &json!({})).unwrap();
    panel.frame();
    assert!(jobs.run_next());
    panel.frame();
    assert_eq!(redraws(&panel), 0, "the document closed before its file was read");
    assert!(panel.app().plate_reads.running.is_empty());
    assert_eq!(jobs.waiting(), 0);
}

/// A file placed on a hidden layer brings no ink and is not read. Showing the layer has it read.
#[test]
fn a_file_on_a_layer_shown_later_is_read_then() {
    if !in_own_process("panels::separations::reads::tests::a_file_on_a_layer_shown_later_is_read_then") {
        return;
    }
    let (mut panel, jobs, ..) = window("ui-plate-reads-layer", Some(INK));
    let layer = panel.app().session.active().expect("the document").doc.layers[0].id.0;
    let set = |panel: &mut Panel, visible: bool| {
        panel.app().session.execute("layer.setProps", &json!({"ids": [layer], "visible": visible})).unwrap();
        panel.frame();
    };
    set(&mut panel, false);
    panel.click(PREVIEW);
    assert_eq!(jobs.waiting(), 0, "a hidden layer brings no ink");
    set(&mut panel, true);
    assert_eq!(jobs.waiting(), 1);
    assert!(jobs.run_next());
    panel.frame();
    assert!(panel.shows(PLATE));
}

/// A file that cannot be read is tried once: the panel says that inks can be missing, and neither the
/// frames after it nor an edit tries again. Turning the preview on again does.
#[test]
fn a_missing_file_is_tried_again_only_when_the_preview_is_turned_on_again() {
    if !in_own_process("panels::separations::reads::tests::a_missing_file_is_tried_again_only_when_the_preview_is_turned_on_again") {
        return;
    }
    let (mut panel, jobs, file, bytes) = window("ui-plate-reads-missing", Some(INK));
    std::fs::remove_file(&file).unwrap();
    panel.click(PREVIEW);
    assert!(jobs.run_next());
    panel.frame();
    assert!(panel.is_live(WARNING));
    panel.app().session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    panel.frame();
    assert_eq!(jobs.waiting(), 0, "the edit places no other file");

    std::fs::write(&file, bytes).unwrap();
    panel.click(PREVIEW);
    panel.click(PREVIEW);
    assert_eq!(jobs.waiting(), 1);
    assert!(jobs.run_next());
    panel.frame();
    assert!(panel.shows(PLATE));
    assert!(!panel.is_live(WARNING));
}

#[test]
fn a_command_that_reads_a_restored_file_redraws_the_canvas_once() {
    if !in_own_process("panels::separations::reads::tests::a_command_that_reads_a_restored_file_redraws_the_canvas_once") {
        return;
    }
    let (mut panel, jobs, file, bytes) = window("ui-plate-reads-command", Some(INK));
    std::fs::remove_file(&file).unwrap();
    panel.click(PREVIEW);
    assert!(jobs.run_next());
    panel.frame();
    assert!(!panel.shows(PLATE));
    assert!(panel.is_live(WARNING));
    let before = panel.app().plate_reads.redraws;

    std::fs::write(&file, bytes).unwrap();
    let reply = panel.app().session.execute("color.plates", &json!({})).unwrap();
    assert!(reply["plates"].as_array().unwrap().iter().any(|plate| plate["name"] == INK));
    panel.frame();
    assert!(panel.shows(PLATE));
    assert_eq!(panel.app().plate_reads.redraws, before + 1);
    panel.frame();
    assert_eq!(panel.app().plate_reads.redraws, before + 1);
}

/// The ink readout samples again once a file can be drawn from its full bytes, also when the file adds
/// no plate.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_file_read_with_no_ink_of_its_own_is_sampled_again() {
    if !in_own_process("panels::separations::reads::tests::a_file_read_with_no_ink_of_its_own_is_sampled_again") {
        return;
    }
    let (mut panel, jobs, ..) = window("ui-plate-reads-readout", None);
    let sampled = |panel: &Panel| {
        let mut app = panel.app();
        app.hover_doc = Some(craft_geom::Point::new(200.0, 150.0));
        let point = super::super::ink_point(&app, &proof::view()).expect("a point on the artboard");
        app.hover_doc = None;
        point
    };
    panel.click(PREVIEW);
    let before = sampled(&panel);
    assert_eq!(before.files.1, [false]);
    assert!(jobs.run_next());
    panel.frame();
    let after = sampled(&panel);
    assert_eq!(after.plates, before.plates);
    assert_eq!((before.reads, after.reads), (0, 1));
    assert_ne!(after, before, "the values sampled from the preview are not kept");
}

#[test]
fn collect_counts_one_redraw_per_reading_with_new_files() {
    let mut reads = PlateReads::default();
    let (tx, brought) = channel();
    reads.running.push(Reading { document: 1, revision: 1, files: vec![10, 20, 30], token: CancelToken::new(), brought });
    reads.seen = Some((1, 0, 0));

    tx.send((10, READ, true)).unwrap();
    tx.send((40, PlacedScan::default(), true)).unwrap();
    assert!(reads.collect());
    assert_eq!(reads.redraws, 1);
    assert_eq!(reads.running.len(), 1);

    tx.send((20, READ, false)).unwrap();
    assert!(!reads.collect());
    assert_eq!(reads.redraws, 1);
    assert_eq!(reads.running.len(), 1);

    tx.send((30, READ, true)).unwrap();
    assert!(reads.collect());
    assert_eq!(reads.redraws, 2);
    assert_eq!(reads.running.len(), 1);

    drop(tx);
    assert!(!reads.collect());
    assert_eq!(reads.redraws, 2);
    assert!(reads.running.is_empty());
    assert_eq!(reads.seen, None);
}

/// A read goes on while one of its files is unread in the document. When none is, it stops, and the
/// files placed then are read once it has ended: other files, or the same ones put back by Undo.
#[test]
fn a_read_of_other_files_waits_for_the_one_it_replaces() {
    for placed_then in [30, 10] {
        let mut reads = PlateReads::default();
        assert_eq!(reads.ask(1, &[10, 20], false), [10, 20]);
        let (tx, brought) = channel();
        reads.running.push(Reading { document: 1, revision: 1, files: vec![10, 20], token: CancelToken::new(), brought });
        assert!(reads.ask(1, &[20], false).is_empty());
        assert!(reads.reads(1), "20 is still unread");
        assert!(reads.ask(1, &[], false).is_empty());
        assert!(!reads.reads(1), "the document places neither file");
        reads.collect();
        assert!(reads.ask(1, &[placed_then], false).is_empty(), "the stopped read has not ended");
        drop(tx);
        reads.collect();
        assert_eq!(reads.redraws, 0);
        assert_eq!(reads.ask(1, &[placed_then], false), [placed_then]);
        assert_eq!(reads.ask(1, &[placed_then, 40], false), [40], "one file is asked for once");
    }
}

#[test]
fn returning_to_a_document_retries_an_evicted_file_but_not_a_failed_file() {
    let mut reads = PlateReads::default();
    assert_eq!(reads.ask(1, &[10, 20], true), [10, 20]);
    assert!(reads.ask(1, &[20], false).is_empty());
    assert!(reads.ask(1, &[10, 20], false).is_empty());
    assert_eq!(reads.ask(1, &[10, 20], true), [10]);
}

#[test]
fn returning_to_a_document_retries_a_file_read_in_the_background() {
    let mut reads = PlateReads::default();
    let files = reads.ask(1, &[10, 20], true);
    assert_eq!(files, [10, 20]);
    let (tx, brought) = channel();
    reads.running.push(Reading { document: 1, revision: 1, files, token: CancelToken::new(), brought });
    assert!(reads.ask(2, &[], true).is_empty());

    // File 20 fails without changing the cache.
    tx.send((10, READ, false)).unwrap();
    tx.send((20, PlacedScan::default(), false)).unwrap();
    drop(tx);
    reads.collect();
    assert_eq!(reads.ask(1, &[10, 20], true), [10]);
}

/// A list of document 1 in which the files `unread` are unread, their scans ended as given.
fn unread_list(unread: &[(u64, PlacedScan)]) -> proof::PlacedPlates {
    let mut plates = proof::placed_plates(&Document::new(100.0, 50.0), proof::PlacedFiles::Held);
    plates.unread.extend(unread.iter().map(|(file, _)| file));
    plates.unread_scans.extend(unread.iter().map(|(_, scan)| scan.clone()));
    plates
}

/// The files asked for as [`poll`] does, for a lookup of document 1.
fn look(reads: &mut PlateReads, revision: u64, unread: &[(u64, PlacedScan)], shown_again: bool) -> Vec<u64> {
    let plates = unread_list(unread);
    reads.forget_readable(1, revision, &plates, shown_again);
    reads.ask(1, &plates.unread, shown_again)
}

/// Runs a read of the files `scans` of document 1 at `revision` to its end.
fn read_to_end(reads: &mut PlateReads, revision: u64, scans: &[(u64, PlacedScan)]) {
    let (tx, brought) = channel();
    let files = scans.iter().map(|(file, _)| *file).collect();
    reads.running.push(Reading { document: 1, revision, files, token: CancelToken::new(), brought });
    for (file, scan) in scans {
        tx.send((*file, scan.clone(), true)).unwrap();
    }
    drop(tx);
    reads.collect();
}

/// A file whose nested files were past the limit is asked for again once for an edit that leaves it more
/// of the limit. One that is missing, or cut short with as many files before it, is not.
#[test]
fn an_edit_that_frees_the_nested_limit_has_the_files_cut_short_read_again() {
    let part = |after| PlacedScan { complete: false, found: vec![10], after, limited: false };
    let cut = |after| PlacedScan { limited: true, ..part(after) };
    let missing = |after| PlacedScan { after, ..PlacedScan::default() };
    let mut reads = PlateReads::default();
    assert_eq!(look(&mut reads, 1, &[(10, missing(0)), (20, missing(0))], true), [10, 20]);
    read_to_end(&mut reads, 1, &[(10, cut(200)), (20, missing(240))]);

    let none: [u64; 0] = [];
    assert_eq!(look(&mut reads, 1, &[(10, part(150)), (20, missing(150))], false), none, "no edit");
    assert_eq!(look(&mut reads, 2, &[(10, part(200)), (20, missing(200))], false), none, "the edit freed nothing");
    assert_eq!(look(&mut reads, 3, &[(10, part(100)), (20, missing(100))], false), [10]);

    // The document is edited again while the file is read, and the read is cut short once more.
    let (tx, brought) = channel();
    reads.running.push(Reading { document: 1, revision: 3, files: vec![10], token: CancelToken::new(), brought });
    assert_eq!(look(&mut reads, 4, &[(10, part(0)), (20, missing(0))], false), none, "the read goes on");
    tx.send((10, cut(100), true)).unwrap();
    drop(tx);
    reads.collect();
    assert_eq!(look(&mut reads, 4, &[(10, part(0)), (20, missing(0))], false), [10]);
    read_to_end(&mut reads, 4, &[(10, cut(0))]);
    assert_eq!(look(&mut reads, 5, &[(10, part(0)), (20, missing(0))], false), none, "nothing is left to free");
}

/// The inks of a file read in part can be let go of while another document is in front. The file is asked
/// for again when its document returns, but not when its inks are still known or nothing of it was read.
#[test]
fn returning_to_a_document_retries_a_file_read_in_part_that_was_let_go() {
    // 11, 12 and 13 are placed in the file 10.
    let part = |found: &[u64]| PlacedScan { found: found.to_vec(), ..PlacedScan::default() };
    let missing = || (20, PlacedScan::default());
    let mut reads = PlateReads::default();
    assert_eq!(look(&mut reads, 1, &[(10, part(&[])), missing()], true), [10, 20]);
    read_to_end(&mut reads, 1, &[(10, part(&[10, 11, 12])), missing()]);
    let none: [u64; 0] = [];
    assert_eq!(look(&mut reads, 1, &[(10, part(&[12, 11, 10])), missing()], true), none, "its inks are known");
    assert_eq!(look(&mut reads, 1, &[(10, part(&[10])), missing()], false), none, "the document stayed in front");
    assert_eq!(look(&mut reads, 1, &[(10, part(&[10])), missing()], true), [10], "only the outer file is known");
    read_to_end(&mut reads, 1, &[(10, part(&[10, 11])), missing()]);
    assert_eq!(look(&mut reads, 1, &[(10, part(&[10, 11])), missing()], true), none, "a file in it is gone");
    assert_eq!(look(&mut reads, 1, &[(10, part(&[10, 13])), missing()], true), [10], "another file is known in the place of 11");
    read_to_end(&mut reads, 1, &[(10, part(&[10, 13])), missing()]);
    assert_eq!(look(&mut reads, 1, &[(10, part(&[10, 11, 12])), missing()], true), [10], "more files are known, without 13");
    read_to_end(&mut reads, 1, &[(10, part(&[10])), missing()]);
    assert_eq!(look(&mut reads, 1, &[(10, part(&[10, 11])), missing()], true), none, "a file came and none went");
    assert_eq!(look(&mut reads, 1, &[(10, part(&[])), missing()], true), [10]);
}
