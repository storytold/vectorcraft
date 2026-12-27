//! The system clipboard's formats through a headless fake service (M4.57): what Copy publishes,
//! what Paste takes from other apps (bitmaps, PDF, text), the Paste menu and keyboard paste.

use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::platform::clipboard::{
    ClipboardBackend, ClipboardError, ClipboardImage, EventClipboard, Flavor, FlavorWithText, RGBA8, TryLaterRead, TryLaterReadWithText,
};
use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeKind};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::clipboard::{AICB, BITMAP, EMF, Flavour, OBJECTS, PASTE_ORDER, PDF, PNG, PRIVATE, PUBLIC_ORDER, SVG, TEXT};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::sysclip::engine_flavour;
use crate::{Services, VectorcraftApp, background};

include!("../../../ui-egui/src/tests/support/tests/sysclip.rs");

/// A clipboard that holds the text `held` until a write empties it and fails.
pub(crate) fn write_emptying_clipboard(held: &str) -> impl ClipboardBackend {
    let (fake, board) = fake();
    copy_elsewhere(&board, vec![(TEXT, held.as_bytes().to_vec())]);
    fail_writes_after_emptying(&board, false);
    fake
}

/// The fake clipboard's `has` finds text only, as the Linux clipboard's does.
pub(super) fn has_text_only(board: &Arc<Mutex<Board>>) {
    board.lock().unwrap().text_only_has = true;
}

/// Another app copies `data` of type `mime` while the app's next write tries to open the
/// clipboard, and that write fails. With `our_formats`, its copy also carries the app's formats
/// other than text.
pub(super) fn copy_during_next_write(board: &Arc<Mutex<Board>>, mime: &'static str, data: Vec<u8>, our_formats: bool) {
    let mut b = board.lock().unwrap();
    b.race = Some(Flavour { mime, data });
    b.race_with_our_formats = our_formats;
}

/// The formats the session makes for other apps, by type.
pub(super) fn made(app: &VectorcraftApp) -> Vec<Flavour> {
    let mut formats = app.session.clipboard_flavours();
    formats.sort_by_key(|f| f.mime);
    formats
}

/// An egui `PasteImage` from the host is the signal to read the rich system clipboard: it must
/// paste the bitmap even when no paste chord or text event came with it.
#[test]
fn an_image_only_paste_event_imports_the_system_image_once() {
    let (mut app, board) = app();
    copy_elsewhere(&board, vec![(PNG, blue_png())]);
    frame(&mut app, vec![egui::Event::PasteImage(Arc::new(egui::ColorImage::filled([4, 2], egui::Color32::BLUE)))]);
    frame(&mut app, vec![]);
    assert_eq!(count(&app), 1, "one image object, not zero or two");
    assert!(matches!(pasted(&app)[0].kind, NodeKind::Image { .. }));
}

/// The image-only paste runs the paste of the chord held when the image arrived (Paste in Place
/// for Cmd+Shift), not of the next pass's modifiers, and pastes once.
#[test]
fn an_image_only_paste_keeps_the_paste_time_chord() {
    let (mut app, board) = app();
    copy_elsewhere(&board, vec![(PNG, blue_png())]);
    // The first pass builds the keymap.
    frame(&mut app, vec![]);
    let held = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    frame(
        &mut app,
        vec![egui::Event::ModifiersChanged(held), egui::Event::PasteImage(Arc::new(egui::ColorImage::filled([4, 2], egui::Color32::BLUE)))],
    );
    // The next pass carries the keyboard's modifiers back as None.
    frame(&mut app, vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
    assert_eq!(count(&app), 1, "the image pasted once");
    let label = app.session.active().unwrap().history.undo.last().map(|step| step.label.clone());
    assert_eq!(label.as_deref(), Some("Paste in Place"), "the paste-time chord picks the paste");
}

/// A text paste alongside `PasteImage` takes the text path only: the image signal must not read
/// and paste the clipboard a second time.
#[test]
fn text_and_image_paste_events_paste_once_as_text() {
    let (mut app, board) = app();
    copy_elsewhere(&board, vec![(TEXT, b"Words".to_vec()), (PNG, blue_png())]);
    frame(
        &mut app,
        vec![egui::Event::Paste("Words".into()), egui::Event::PasteImage(Arc::new(egui::ColorImage::filled([4, 2], egui::Color32::BLUE)))],
    );
    frame(&mut app, vec![]);
    assert_eq!(count(&app), 1, "one paste, not text and picture");
    assert!(matches!(pasted(&app)[0].kind, NodeKind::Text(_)), "{:?}", pasted(&app)[0].kind);
}

/// The paste egui sends for a clipboard with a picture and no text.
fn picture_paste() -> egui::Event {
    egui::Event::PasteImage(std::sync::Arc::new(egui::ColorImage::filled([1, 1], egui::Color32::WHITE)))
}

fn key(key: egui::Key, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }
}

/// One headless frame of the whole window (app logic, then layout), in a context this test thread
/// keeps for these frames; `copy`: text copied through egui in it, as a text field or the Type
/// tool copies.
fn window_frame(app: &mut VectorcraftApp, copy: Option<&str>) {
    thread_local! {
        static CTX: egui::Context = crate::testing::ui_context();
    }
    let ctx = CTX.with(Clone::clone);
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0)));
    let mut out = ctx.run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| {
        app.tick(ui.ctx());
        if let Some(text) = copy {
            ui.ctx().copy_text(text.into());
        }
        app.ui(ui);
    });
    out.textures_delta.clear();
}

#[test]
fn our_own_copy_pastes_the_lossless_internal_clipboard() {
    let (mut app, board) = app();
    copy_rect(&mut app);
    // As if the clipboard held only the PNG: still ours, so the rectangle comes back as a path.
    board.lock().unwrap().flavours.retain(|f| f.mime == PNG);
    run(&mut app, "edit.paste", json!({}));
    assert!(matches!(pasted(&app)[0].kind, NodeKind::Path { .. }));
}

#[test]
fn a_craft_objects_paste_names_what_it_dropped_in_the_status_bar() {
    let (mut app, board) = app();
    let id = run(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 20}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [id]}));
    run(&mut app, "effect.apply", json!({"effect": "path.offsetPath", "params": {"offset": 5}}));
    run(&mut app, "edit.copy", json!({}));
    background::wait_all(&mut app);
    let objects = app.session.clipboard.to_objects_bundle().unwrap();
    copy_elsewhere(&board, vec![(OBJECTS, objects)]);
    run(&mut app, "edit.paste", json!({}));
    assert!(app.ui.status.starts_with("Pasted without 1 feature: "), "{}", app.ui.status);
}

/// A Copy or Cut whose formats can't be written to the system clipboard (another app holds it
/// open, or refuses the write) stays what every Paste command takes while nothing else is copied,
/// also when its formats have no text; the clipboard's older text does not replace it, and a paste
/// into text takes the copy's text, or nothing. A later copy in another app still wins. A later copy is
/// noticed only when it changes the clipboard's text, so when the clipboard held only a picture,
/// or could not be read (another app holds it open), Paste takes what the clipboard holds.
#[test]
fn a_copy_the_system_clipboard_refused_still_pastes_the_copied_art() {
    type Fail = fn(&Arc<Mutex<Board>>, bool);
    // Case, Copy or Cut, how the write fails, On Copy: Include SVG Code, the other app's copy
    // before it is a picture, Paste takes the copied art.
    let cases: [(&str, &str, Fail, bool, bool, bool); 5] = [
        ("refused", "edit.cut", refuse_writes, true, false, true),
        ("refused, no text", "edit.cut", refuse_writes, false, false, true),
        ("refused copy", "edit.copy", refuse_writes, true, false, true),
        ("locked", "edit.cut", lock, true, false, false),
        ("refused, over a picture", "edit.cut", refuse_writes, true, true, false),
    ];
    let pastes =
        ["edit.paste", "edit.pasteInFront", "edit.pasteInBack", "edit.pasteInPlace", "edit.pasteOnAllArtboards", "edit.pasteWithoutFormatting"];
    for (case, op, fail, svg_text, over_picture, kept) in cases {
        let (mut app, board) = app();
        run(&mut app, "prefs.set", json!({"key": "copyAsSvg", "value": svg_text}));
        let objects = paste_closed_paths(&mut app, &board);
        if over_picture {
            copy_elsewhere(&board, vec![(PNG, blue_png())]);
        } else {
            copy_elsewhere(&board, vec![(TEXT, b"Words another app copied".to_vec())]);
        }
        fail(&board, true);
        run(&mut app, op, json!({}));
        background::wait_all(&mut app);
        fail(&board, false);
        assert!(app.ui.status.starts_with("Couldn't copy to the system clipboard"), "{case}: {}", app.ui.status);
        let left = if op == "edit.cut" { 0 } else { objects };
        assert_eq!(count(&app), left, "{case}");
        if !kept {
            run(&mut app, "edit.paste", json!({}));
            match &pasted(&app)[0].kind {
                NodeKind::Image { .. } => assert!(over_picture, "{case}: the picture"),
                NodeKind::Text(t) => assert_eq!((over_picture, t.plain_text().as_str()), (false, "Words another app copied"), "{case}"),
                kind => panic!("{case}: not what the clipboard holds: {kind:?}"),
            }
            continue;
        }
        let text = app.written_clipboard_text();
        assert_eq!(text.is_some(), svg_text, "{case}: a paste into text takes the copy's text, or nothing: {text:?}");
        assert!(text.is_none_or(|t| t.contains("<svg")), "{case}: the copy's text");
        for (i, paste) in pastes.into_iter().enumerate() {
            run(&mut app, paste, json!({}));
            let p = pasted(&app);
            assert_eq!(p.len(), objects, "{case}, {paste}: the copied art, not the other app's copy");
            assert!(p.iter().all(|n| !matches!(n.kind, NodeKind::Text(_) | NodeKind::Image { .. })), "{case}, {paste}");
            assert_eq!(count(&app), left + objects * (i + 1), "{case}, {paste}");
        }
        copy_elsewhere(&board, vec![(TEXT, b"Newer words".to_vec())]);
        run(&mut app, "edit.paste", json!({}));
        let NodeKind::Text(t) = &pasted(&app)[0].kind else { panic!("{case}: not the newer copy") };
        assert_eq!(t.plain_text(), "Newer words", "{case}");
    }
}

/// Copy returns before the system clipboard's formats are made: the background worker makes them
/// (here after another Copy's) and they are written when it is done. A paste meanwhile takes what
/// was copied, and neither the status bar nor `ui.inspect` shows the work.
#[test]
fn copy_publishes_the_formats_the_worker_makes_and_pastes_meanwhile() {
    let (mut app, board, hold) = app_with_busy_worker("");
    app.status("Ready");
    copy_elsewhere(&board, vec![(TEXT, b"Words another app copied".to_vec())]);
    copy_rect(&mut app);
    assert_eq!(written(&board), [TEXT], "Copy wrote nothing itself");
    assert_eq!(app.ui.status, "Ready");
    let bar = crate::tests_background::status_bar_texts(&mut app);
    assert!(bar.iter().any(|t| t == "Ready") && !bar.iter().any(|t| t.contains('…')), "{bar:?}");
    assert_eq!(crate::control::inspect(&app, &crate::testing::ui_context())["background"], json!([]));
    run(&mut app, "edit.paste", json!({}));
    assert!(matches!(pasted(&app)[0].kind, NodeKind::Path { .. }), "the copied rectangle, not the other app's text");
    drop(hold);
    background::wait_all(&mut app);
    assert_eq!(written(&board), [PRIVATE, OBJECTS, SVG, PNG, TEXT]);
    assert_eq!(published(&board), made(&app));
    assert_eq!(app.ui.status, "Ready");
}

/// Two copies made before the worker gets to them: only the later one's formats are made and
/// written, and the earlier one ends without a message.
#[test]
fn a_later_copy_replaces_formats_not_written_yet() {
    let (mut app, board, hold) = app_with_busy_worker("");
    app.status("Ready");
    copy_rect(&mut app);
    let first = made(&app);
    let id = run(&mut app, "shape.ellipse", json!({"x": 100, "y": 100, "width": 30, "height": 30}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [id]}));
    run(&mut app, "edit.cut", json!({}));
    drop(hold);
    background::wait_all(&mut app);
    let b = board.lock().unwrap();
    assert_eq!(b.writes, 1);
    drop(b);
    assert_eq!(published(&board), made(&app));
    assert_ne!(published(&board), first);
    assert_eq!(app.ui.status, "Ready");
}

/// While the worker saves (or exports, prints, keeps a recovery copy), Copy makes and writes the
/// formats at once: they don't wait for that work.
#[test]
fn a_copy_while_the_worker_saves_writes_the_formats_at_once() {
    let (mut app, board, hold) = app_with_busy_worker("Saving a.vectorcraft");
    copy_elsewhere(&board, vec![(TEXT, b"Words another app copied".to_vec())]);
    copy_rect(&mut app);
    assert_eq!(written(&board), [PRIVATE, OBJECTS, SVG, PNG, TEXT]);
    assert_eq!(published(&board), made(&app));
    assert_eq!(app.background.jobs.len(), 1, "only the save");
    drop(hold);
    background::wait_all(&mut app);
    assert_eq!(board.lock().unwrap().writes, 1);
}

/// Where the system clipboard carries enhanced metafiles (Windows), Copy writes an EMF of the
/// copied art after the SVG and before the PNG, and that EMF alone pastes back as the path.
#[test]
fn copy_writes_a_metafile_where_the_system_clipboard_carries_one() {
    let (mut app, board, hold) = app_with_busy_worker("");
    app.session.clipboard_metafile = true;
    copy_rect(&mut app);
    drop(hold);
    background::wait_all(&mut app);
    assert_eq!(written(&board), [PRIVATE, OBJECTS, SVG, AICB, EMF, PNG, TEXT]);
    let emf = board.lock().unwrap().flavours.iter().find(|f| f.mime == EMF).map(|f| f.data.clone()).expect("an EMF");
    copy_elsewhere(&board, vec![(EMF, emf)]);
    run(&mut app, "edit.paste", json!({}));
    let pasted = pasted(&app);
    let (mut paths, mut images) = (0, 0);
    for n in &pasted {
        n.walk(&mut |c| match c.kind {
            NodeKind::Path { .. } => paths += 1,
            NodeKind::Image(_) => images += 1,
            _ => {}
        });
    }
    assert!(paths > 0 && images == 0, "the rectangle as paths, not a picture: {paths} paths, {images} images");
}

/// The metafile stays between the PDF and the PNG when On Copy: PDF is on, and follows the
/// legacy paths when both preferences are off, for Copy and for Cut.
#[test]
fn the_metafile_comes_before_the_picture_with_any_clipboard_preferences() {
    let (mut app, board) = app();
    app.session.clipboard_metafile = true;
    run(&mut app, "prefs.set", json!({"key": "copyAsPdf", "value": true}));
    copy_rect(&mut app);
    background::wait_all(&mut app);
    assert_eq!(written(&board), [PRIVATE, OBJECTS, SVG, PDF, AICB, EMF, PNG, TEXT]);
    run(&mut app, "prefs.set", json!({"key": "copyAsPdf", "value": false}));
    run(&mut app, "prefs.set", json!({"key": "copyAsSvg", "value": false}));
    run(&mut app, "edit.cut", json!({}));
    background::wait_all(&mut app);
    assert_eq!(written(&board), [PRIVATE, OBJECTS, AICB, EMF, PNG]);
}

/// The metafile of art it can't show as it looks (50% opacity, a blending mode, an opacity mask)
/// goes after the PNG, for Copy and for Cut, made on the worker or at once, and
/// `clipboard.flavours` lists the same order, the text last. Type keeps the metafile first: its note
/// is about editing.
#[test]
fn a_metafile_that_changes_the_look_comes_after_the_picture() {
    let picture_first = [PRIVATE, OBJECTS, SVG, PNG, EMF, TEXT];
    let metafile_first = [PRIVATE, OBJECTS, SVG, EMF, PNG, TEXT];
    let square = |app: &mut VectorcraftApp, x: i32| {
        let id = run(app, "shape.rectangle", json!({"x": x, "y": 10, "width": 40, "height": 20}))["id"].clone();
        run(app, "paint.setFill", json!({"color": "#ff0000"}));
        id
    };
    for worker in [false, true] {
        let (mut app, board) = if worker { app_with_worker() } else { app() };
        app.session.clipboard_metafile = true;
        let words = run(&mut app, "text.create", json!({"x": 20, "y": 200, "text": "Words"}))["id"].clone();
        let (faint, blended) = (square(&mut app, 10), square(&mut app, 60));
        let (art, mask) = (square(&mut app, 110), square(&mut app, 120));
        run(&mut app, "transparency.set", json!({"ids": [faint], "opacity": 50}));
        run(&mut app, "transparency.set", json!({"ids": [blended], "blend": "multiply"}));
        let masked = run(&mut app, "transparency.makeOpacityMask", json!({"ids": [art, mask]}))["id"].clone();
        for (what, id, order) in [
            ("50% opacity", faint, picture_first),
            ("a blending mode", blended, picture_first),
            ("an opacity mask", masked, picture_first),
            ("type", words, metafile_first),
        ] {
            run(&mut app, "select.set", json!({"ids": [id]}));
            for command in ["edit.copy", "edit.cut"] {
                run(&mut app, command, json!({}));
                background::wait_all(&mut app);
                assert_eq!(written(&board), order, "worker {worker}: {command} of {what}");
                let listed: Vec<_> = order.into_iter().filter(|m| ![PRIVATE, OBJECTS].contains(m)).collect();
                assert_eq!(run(&mut app, "clipboard.flavours", json!({}))["flavours"], json!(listed), "worker {worker}: {command} of {what}");
            }
        }
    }
}

/// Both writes carry editable paths on a Windows host, even with SVG and PDF off.
/// The fake board never opens the system clipboard.
#[test]
fn ai3_copy_and_cut_publish_the_same_rectangle_alongside_other_formats() {
    crate::sysclip::register_formats();
    let (mut app, board) = app();
    app.session.clipboard_metafile = true;
    app.session.prefs.copy_as_svg = false;
    app.session.prefs.copy_as_pdf = false;
    copy_rect(&mut app);
    background::wait_all(&mut app);
    let data = || board.lock().unwrap().flavours.iter().find(|f| f.mime == AICB).unwrap().data.clone();
    let copied = data();
    assert_eq!(written(&board), [PRIVATE, OBJECTS, AICB, EMF, PNG]);
    run(&mut app, "edit.cut", json!({}));
    background::wait_all(&mut app);
    assert_eq!(writes(&board), 2);
    assert_eq!(data(), copied);
    copy_elsewhere(&board, vec![(AICB, copied)]);
    run(&mut app, "edit.paste", json!({}));
    let pasted = pasted(&app);
    assert_eq!(pasted.len(), 1);
    let node = &pasted[0];
    assert!(node.path_data().unwrap().subpaths[0].closed);
    let b = node.geometric_bounds().unwrap();
    assert!((b.width() - 40.0).abs() < 0.01 && (b.height() - 20.0).abs() < 0.01);
}

/// The PNG's note on an image the renderer can't decode.
pub(super) const UNDECODED: &str = "an image couldn't be decoded and is missing from the picture";

/// Copy of an image the renderer can't decode: the PNG leaves it out, and once the formats are
/// written the status bar says the Copy (or Cut) has 1 note and shows it, made at once or on the
/// worker. The note is kept for the message's hover, and a Copy without notes leaves the message.
#[test]
fn copy_says_in_the_status_bar_when_an_image_could_not_be_decoded() {
    let png = cut_short_png();
    for worker in [false, true] {
        let (mut app, board) = if worker { app_with_worker() } else { app() };
        app.status("Ready");
        copy_rect(&mut app);
        background::wait_all(&mut app);
        assert_eq!((app.ui.status.as_str(), &app.ui.status_notes), ("Ready", &None), "worker {worker}: no note");
        for (id, said) in [("edit.copy", "Copied"), ("artboard.copy", "Copied"), ("edit.cut", "Cut")] {
            vectorcraft_testkit::fixtures::place_cut_png(&mut app.session, &png, json!({}));
            app.status("Ready");
            let p = if id == "artboard.copy" { json!({"index": 0}) } else { json!({}) };
            run(&mut app, id, p);
            background::wait_all(&mut app);
            assert_eq!(written(&board), [PRIVATE, OBJECTS, SVG, PNG, TEXT], "worker {worker}: {id}");
            let status = format!("{said} with 1 note: {UNDECODED}");
            assert_eq!(app.ui.status, status, "worker {worker}: {id}");
            assert_eq!(app.ui.status_notes, Some((status, vec![UNDECODED.to_string()])), "worker {worker}: {id}");
        }
    }
}

/// The SVG's warning about the art [`conic_rect`] makes.
const WEDGES: &str = "conic gradients are written as solid wedges clipped to their shapes";

/// Makes a rectangle with a conic gradient, which SVG doesn't have, and selects it.
fn conic_rect(app: &mut VectorcraftApp) {
    let id = run(app, "shape.rectangle", json!({"x": 100, "y": 10, "width": 40, "height": 20}))["id"].clone();
    run(app, "select.set", json!({"ids": [id]}));
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    run(app, "paint.setFill", json!({"gradient": {"kind": "conic", "stops": stops}}));
}

/// Each Copy of art the SVG changes says so in the status bar once its formats are written, made at
/// once or on the worker. The SVG and its markup as text give the note once. With Include SVG Code
/// off, no SVG is made and nothing is said.
#[test]
fn copy_says_in_the_status_bar_what_the_svg_changes() {
    for worker in [false, true] {
        let (mut app, board) = if worker { app_with_worker() } else { app() };
        conic_rect(&mut app);
        let status = format!("Copied with 1 note: {WEDGES}");
        for copy in ["first", "second"] {
            app.status("Ready");
            run(&mut app, "edit.copy", json!({}));
            background::wait_all(&mut app);
            assert_eq!(written(&board), [PRIVATE, OBJECTS, SVG, PNG, TEXT], "worker {worker}: {copy}");
            assert_eq!(app.ui.status, status, "worker {worker}: {copy}");
            assert_eq!(app.ui.status_notes, Some((status.clone(), vec![WEDGES.to_string()])), "worker {worker}: {copy}");
        }
        run(&mut app, "prefs.set", json!({"key": "copyAsSvg", "value": false}));
        app.status("Ready");
        run(&mut app, "edit.copy", json!({}));
        background::wait_all(&mut app);
        assert_eq!(written(&board), [PRIVATE, OBJECTS, PNG], "worker {worker}: without the SVG");
        assert_eq!(app.ui.status, "Ready", "worker {worker}: without the SVG");
    }
}

/// A script whose Copy leaves a note and whose commands take a recording past its limit keeps the
/// limit on the status bar once the Copy's formats are written.
#[test]
fn a_copy_note_does_not_replace_a_scripts_recording_limit() {
    let (mut app, board) = app_with_worker();
    vectorcraft_testkit::fixtures::place_cut_png(&mut app.session, &cut_short_png(), json!({}));
    run(&mut app, crate::panels::actions::START_RECORDING, json!({}));
    for _ in 0..vectorcraft_engine::script::actions::MAX_ACTION_STEPS - 1 {
        app.session.journal.push(("object.group".to_string(), json!({})));
    }
    app.session.script_frames = true;
    let source = "vc.run('edit.copy', {}); vc.run('object.move', {dx: 1, dy: 0}); vc.run('object.move', {dx: 1, dy: 0});";
    run(&mut app, "script.run", json!({"source": source, "name": "t.js"}));
    for _ in 0..10_000 {
        if !app.session.script_running() {
            break;
        }
        crate::script_runs::poll(&mut app);
    }
    assert!(!app.session.script_running(), "the script ends");
    let limit = "the action already has 10,000 steps";
    assert_eq!(app.ui.status, limit, "the status bar names the limit as the run ends");
    background::wait_all(&mut app);
    assert_eq!(written(&board), [PRIVATE, OBJECTS, SVG, PNG, TEXT]);
    assert_eq!((app.ui.status.as_str(), &app.ui.status_notes), (limit, &None), "the Copy's note does not replace the limit");
}

/// Runs a script whose Copy is followed by commands that take a recording past its limit, to its end.
fn run_copy_script_past_recording_limit(app: &mut VectorcraftApp) {
    run(app, crate::panels::actions::START_RECORDING, json!({}));
    for _ in 0..vectorcraft_engine::script::actions::MAX_ACTION_STEPS - 1 {
        app.session.journal.push(("object.group".to_string(), json!({})));
    }
    app.session.script_frames = true;
    let source = "vc.run('edit.copy', {}); vc.run('object.move', {dx: 1, dy: 0}); vc.run('object.move', {dx: 1, dy: 0});";
    run(app, "script.run", json!({"source": source, "name": "t.js"}));
    for _ in 0..10_000 {
        if !app.session.script_running() {
            break;
        }
        crate::script_runs::poll(app);
    }
    assert!(!app.session.script_running(), "the script ends");
}

/// While the worker has a save to finish, a script's Copy writes its formats at once: their note
/// does not replace the recording limit's message either.
#[test]
fn a_copy_note_written_at_once_does_not_replace_a_scripts_recording_limit() {
    let (mut app, board, hold) = app_with_busy_worker("Saving a.vectorcraft");
    vectorcraft_testkit::fixtures::place_cut_png(&mut app.session, &cut_short_png(), json!({}));
    run_copy_script_past_recording_limit(&mut app);
    assert_eq!(written(&board), [PRIVATE, OBJECTS, SVG, PNG, TEXT], "the formats are written before the save ends");
    let limit = "the action already has 10,000 steps";
    assert_eq!((app.ui.status.as_str(), &app.ui.status_notes), (limit, &None), "the Copy's note does not replace the limit");
    drop(hold);
    background::wait_all(&mut app);
    assert_eq!((app.ui.status.as_str(), &app.ui.status_notes), (limit, &None), "the save's end leaves the limit");
}

/// While the worker has a save to finish, a script's Copy whose formats cannot be written says so
/// in place of the recording limit's message.
#[test]
fn a_copy_written_at_once_that_fails_is_reported_over_a_scripts_recording_limit() {
    let (mut app, board, hold) = app_with_busy_worker("Saving a.vectorcraft");
    vectorcraft_testkit::fixtures::place_cut_png(&mut app.session, &cut_short_png(), json!({}));
    refuse_writes(&board, true);
    run_copy_script_past_recording_limit(&mut app);
    assert!(app.ui.status.starts_with("Couldn't copy to the system clipboard: "), "the failure is shown: {}", app.ui.status);
    drop(hold);
    background::wait_all(&mut app);
}

/// A script run in automation read roots whose Copy holds a linked image without its pixels, its
/// file outside the roots: the system clipboard gets no SVG, also when the formats are written after
/// the run has ended and the roots are no longer in force.
#[test]
fn a_scripts_copy_in_read_roots_writes_no_svg_naming_a_file_outside_them() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};

    let base = std::env::temp_dir().join(format!("vc-ui-script-copy-roots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for d in ["home", "away"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    let photo = base.join("away/photo.png");
    std::fs::write(&photo, blue_png()).unwrap();
    let (mut app, board) = app();
    let placed = run(&mut app, "file.place", json!({"path": photo.to_string_lossy(), "at": [200, 150]}));
    assert_eq!(placed["linked"], true, "{placed}");
    let id = vectorcraft_doc::NodeId(placed["ids"][0].as_u64().unwrap());
    // The image's pixels are not in the document, as a linked file that could not be read leaves it.
    let doc = &mut app.session.doc_mut().unwrap().doc;
    let key = match &doc.node(id).unwrap().kind {
        NodeKind::Image(im) => im.key.clone(),
        k => panic!("not an image: {k:?}"),
    };
    Arc::make_mut(doc).images.remove(&key);
    run(&mut app, "select.set", json!({"ids": [id.0]}));
    app.session.script_frames = true;
    let roots = AutomationRoots::new(&[&base.join("home")], &[&base.join("home")]).unwrap();
    confine(roots.as_ref(), || run(&mut app, "script.run", json!({"source": "vc.run('edit.copy', {});", "name": "t.js"})));
    for _ in 0..10_000 {
        if !app.session.script_running() {
            break;
        }
        crate::script_runs::poll(&mut app);
    }
    assert!(!app.session.script_running(), "the script ends");
    background::wait_all(&mut app);
    let written = written(&board);
    assert!(!written.contains(&SVG) && !written.contains(&TEXT), "{written:?}");
    let _ = std::fs::remove_dir_all(&base);
}

/// A message shown while a Copy's formats are made on the worker stays: the formats are written
/// once they are ready, and their note does not replace the newer message.
#[test]
fn a_copy_note_does_not_replace_a_newer_message() {
    let (mut app, board, hold) = app_with_busy_worker("");
    vectorcraft_testkit::fixtures::place_cut_png(&mut app.session, &cut_short_png(), json!({}));
    app.status("Ready");
    run(&mut app, "edit.copy", json!({}));
    app.status("Saved /out/a.vectorcraft");
    drop(hold);
    background::wait_all(&mut app);
    assert_eq!(written(&board), [PRIVATE, OBJECTS, SVG, PNG, TEXT]);
    assert_eq!((app.ui.status.as_str(), &app.ui.status_notes), ("Saved /out/a.vectorcraft", &None));
}

/// A message set while a Copy's formats are made on the worker stays even when its text is the
/// Copy's: an empty status bar set again, or File › New clearing it.
#[test]
fn a_copy_note_does_not_replace_a_message_with_the_same_text() {
    for then in ["status", "file.new"] {
        let (mut app, board, hold) = app_with_busy_worker("");
        vectorcraft_testkit::fixtures::place_cut_png(&mut app.session, &cut_short_png(), json!({}));
        app.status("");
        run(&mut app, "edit.copy", json!({}));
        if then == "status" {
            app.status("");
        } else {
            run(&mut app, "file.new", json!({}));
        }
        drop(hold);
        background::wait_all(&mut app);
        assert_eq!(written(&board), [PRIVATE, OBJECTS, SVG, PNG, TEXT], "{then}");
        assert_eq!((app.ui.status.as_str(), &app.ui.status_notes), ("", &None), "{then}");
    }
}

/// A Copy without notes clears the message an earlier Copy's notes left, with its hover notes,
/// made at once or on the worker. It leaves any other message, one with the same text set since
/// included.
#[test]
fn a_copy_without_notes_clears_an_earlier_copys_notes() {
    let earlier = format!("Copied with 1 note: {UNDECODED}");
    for worker in [false, true] {
        for (then, kept) in [(None, ""), (Some("Ready"), "Ready"), (Some(earlier.as_str()), earlier.as_str())] {
            let (mut app, _) = if worker { app_with_worker() } else { app() };
            vectorcraft_testkit::fixtures::place_cut_png(&mut app.session, &cut_short_png(), json!({}));
            run(&mut app, "edit.copy", json!({}));
            background::wait_all(&mut app);
            assert_eq!(app.ui.status, earlier, "worker {worker}, {then:?}");
            if let Some(then) = then {
                app.status(then);
                app.ui.status_notes = None;
            }
            copy_rect(&mut app);
            background::wait_all(&mut app);
            assert_eq!((app.ui.status.as_str(), &app.ui.status_notes), (kept, &None), "worker {worker}, {then:?}");
        }
    }
}

/// Text copied in a field or with the Type tool after Copy, before the formats are written: they
/// are not written, the system clipboard keeps the text, and Paste takes it.
#[test]
fn text_copied_before_the_formats_are_written_stays_on_the_clipboard() {
    let (mut app, board, hold) = app_with_busy_worker("");
    window_frame(&mut app, None);
    window_frame(&mut app, None);
    copy_rect(&mut app);
    window_frame(&mut app, Some("Words copied in a field"));
    // What the host puts on the system clipboard for that copy.
    copy_elsewhere(&board, vec![(TEXT, b"Words copied in a field".to_vec())]);
    drop(hold);
    background::wait_all(&mut app);
    assert_eq!(board.lock().unwrap().writes, 0);
    run(&mut app, "edit.paste", json!({}));
    let NodeKind::Text(t) = &pasted(&app)[0].kind else { panic!("not type: {:?}", pasted(&app)[0].kind) };
    assert_eq!(t.plain_text(), "Words copied in a field");
}

/// The Edit menu's Paste into a text field after Copy of type, before the formats are written: it
/// waits for them, not for a save started after them, and pastes the type's text, not what
/// another app copied before.
#[test]
fn the_menus_paste_into_a_field_waits_for_the_formats() {
    let (mut app, board) = app_with_worker();
    let t = run(&mut app, "text.create", json!({"x": 20, "y": 250, "text": "Words"}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [t]}));
    copy_elsewhere(&board, vec![(TEXT, b"Words another app copied".to_vec())]);
    run(&mut app, "edit.copy", json!({}));
    let hold = hold_worker(&mut app, "Saving a.vectorcraft");
    // A text field with the keyboard; in the second frame Paste is chosen from the menu.
    let (ctx, id, mut field) = (crate::testing::ui_context(), egui::Id::unique("field"), String::new());
    for paste in [false, true] {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            if paste {
                craft::ui::runtime::commands::fire(ui.ctx(), "edit.paste", craft::ui::runtime::commands::FireSource::Menu);
                for fired in &craft::ui::runtime::frame::take_output(ui.ctx()).fired {
                    crate::shortcuts::run_fired(&mut app, ui.ctx(), fired);
                }
            }
            ui.add(egui::TextEdit::singleline(&mut field).id(id)).request_focus();
        });
        out.textures_delta.clear();
    }
    assert_eq!(field, "Words");
    assert_eq!(app.background.jobs.len(), 1, "the save is still running");
    drop(hold);
    background::wait_all(&mut app);
}

/// The Edit menu's Paste into a text field after a Copy whose formats have no text (On Copy:
/// Include SVG Code off) and could not be written: the field takes nothing, not the text another
/// app left on the clipboard, and the copied art is not pasted onto the canvas.
#[test]
fn the_menus_paste_into_a_field_after_a_refused_textless_copy_takes_nothing() {
    let (mut app, board) = app();
    run(&mut app, "prefs.set", json!({"key": "copyAsSvg", "value": false}));
    let rect = run(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 20}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [rect]}));
    copy_elsewhere(&board, vec![(TEXT, b"Old".to_vec())]);
    refuse_writes(&board, true);
    run(&mut app, "edit.copy", json!({}));
    background::wait_all(&mut app);
    refuse_writes(&board, false);
    let objects = count(&app);
    // A text field with the keyboard; in the second frame Paste is chosen from the menu.
    let (ctx, id, mut field) = (crate::testing::ui_context(), egui::Id::unique("field"), String::new());
    for paste in [false, true] {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            if paste {
                craft::ui::runtime::commands::fire(ui.ctx(), "edit.paste", craft::ui::runtime::commands::FireSource::Menu);
                for fired in &craft::ui::runtime::frame::take_output(ui.ctx()).fired {
                    crate::shortcuts::run_fired(&mut app, ui.ctx(), fired);
                }
            }
            ui.add(egui::TextEdit::singleline(&mut field).id(id)).request_focus();
        });
        out.textures_delta.clear();
    }
    assert_eq!(field, "", "the field takes nothing");
    assert_eq!(count(&app), objects, "nothing is pasted onto the canvas");
}

/// A Copy whose formats could not be written stops being what Paste takes once different text is
/// seen on the clipboard: when another app later puts the older text back, Paste takes that text,
/// not the copied art.
#[test]
fn a_refused_copy_stays_replaced_when_the_older_text_comes_back() {
    let (mut app, board) = app();
    let rect = run(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 20}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [rect]}));
    copy_elsewhere(&board, vec![(TEXT, b"Old".to_vec())]);
    refuse_writes(&board, true);
    run(&mut app, "edit.copy", json!({}));
    background::wait_all(&mut app);
    refuse_writes(&board, false);

    copy_elsewhere(&board, vec![(TEXT, b"New".to_vec())]);
    assert_eq!(app.written_clipboard_text().as_deref(), Some("New"));
    copy_elsewhere(&board, vec![(TEXT, b"Old".to_vec())]);
    assert_eq!(app.written_clipboard_text().as_deref(), Some("Old"), "a paste into text");
    run(&mut app, "edit.paste", json!({}));
    let NodeKind::Text(t) = &pasted(&app)[0].kind else { panic!("the copied art, not the clipboard's text") };
    assert_eq!(t.plain_text(), "Old");
}

/// While another app holds the clipboard open, the Edit menu's Paste into a text field and into type pastes nothing, not
/// the art copied here either, and the status bar says why and what to do. A paste once the clipboard is free goes in.
#[test]
fn a_paste_into_text_from_a_busy_clipboard_says_so() {
    const BUSY: &str = "Couldn't paste from the clipboard: another app is using the clipboard. Try pasting again.";
    let (mut app, board) = app();
    copy_rect(&mut app);
    background::wait_all(&mut app);
    copy_elsewhere(&board, vec![(TEXT, b"Words".to_vec())]);
    let objects = count(&app);
    let (ctx, id, mut field) = (crate::testing::ui_context(), egui::Id::unique("field"), String::new());
    for (busy, paste) in [(true, false), (true, true), (false, true)] {
        board.lock().unwrap().busy_text_probe = busy;
        app.status("");
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            if paste {
                craft::ui::runtime::commands::fire(ui.ctx(), "edit.paste", craft::ui::runtime::commands::FireSource::Menu);
                for fired in &craft::ui::runtime::frame::take_output(ui.ctx()).fired {
                    crate::shortcuts::run_fired(&mut app, ui.ctx(), fired);
                }
            }
            ui.add(egui::TextEdit::singleline(&mut field).id(id)).request_focus();
        });
        out.textures_delta.clear();
        assert_eq!(app.ui.status, if busy && paste { BUSY } else { "" }, "busy {busy}, paste {paste}");
        assert_eq!(field, if busy { "" } else { "Words" });
        assert_eq!(count(&app), objects, "nothing is pasted onto the canvas");
    }

    let text = run(&mut app, "text.create", json!({"x": 20, "y": 60, "text": "Own: ", "size": 12}))["id"].as_u64().unwrap();
    let v = app.view_info();
    app.session.select_tool("type", v).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": text, "start": 5, "end": 5}));
    *app.ui_ctx_mut() = Some(ctx);
    for (busy, status, expected) in [(true, BUSY, "Own: "), (false, "", "Own: Words")] {
        board.lock().unwrap().busy_text_probe = busy;
        app.status("");
        let r = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({"command": "edit.paste"}));
        assert_eq!(r["ok"], !busy, "{r}");
        if busy {
            assert_eq!(r["error"], status, "{r}");
        }
        assert_eq!(app.ui.status, status);
        let NodeKind::Text(t) = &app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(text)).unwrap().kind else { panic!() };
        assert_eq!(t.plain_text(), expected);
    }
}

/// A paste key into type whose editor has the keys, after a Copy whose formats could not be written: the runtime takes
/// the paste event before the app's pass, and the copy's text still takes the place of the older text the event brought.
/// While another app holds the clipboard open, the paste types nothing and the status bar says why. Other text is another
/// app's copy and goes in. A copy without text types nothing. The copy is kept for a second paste, unless other text came.
#[test]
fn a_paste_key_into_edited_type_takes_a_failed_copy() {
    const BUSY: &str = "Couldn't paste from the clipboard: another app is using the clipboard. Try pasting again.";
    // The text, typing "!" after the paste and pasting "Old" again, and the status the first paste left.
    let cases = [
        (Some("Copied"), "Old", false, "Own: Copied!Copied", ""),
        (Some("Copied"), "Old", true, "Own: !Copied", BUSY),
        (Some("Copied"), "New", false, "Own: New!Old", ""),
        (Some("Copied"), "New", true, "Own: New!Old", ""),
        (None, "Old", false, "Own: !", ""),
        (None, "Old", true, "Own: !", BUSY),
    ];
    let pasted = cases.map(|(copy, delivered, busy, ..)| {
        let (mut app, board) = app();
        copy_elsewhere(&board, vec![(TEXT, b"Old".to_vec())]);
        refuse_writes(&board, true);
        if let Some(copy) = copy {
            let copied = run(&mut app, "text.create", json!({"x": 20, "y": 250, "text": copy}))["id"].clone();
            run(&mut app, "select.set", json!({"ids": [copied]}));
            run(&mut app, "edit.copy", json!({}));
        } else {
            run(&mut app, "prefs.set", json!({"key": "copyAsSvg", "value": false}));
            copy_rect(&mut app);
        }
        background::wait_all(&mut app);
        let text = run(&mut app, "text.create", json!({"x": 20, "y": 60, "text": "Own: ", "size": 12}))["id"].as_u64().unwrap();
        app.select_tool("type");
        app.session.set_tool_option("textSelection", &json!({"id": text, "start": 5, "end": 5}));
        // The editor appears and takes the keys.
        frame(&mut app, vec![]);
        frame(&mut app, vec![]);

        if delivered != "Old" {
            copy_elsewhere(&board, vec![(TEXT, delivered.as_bytes().to_vec())]);
        }
        set_busy(&board, busy);
        app.status("");
        frame(&mut app, vec![egui::Event::Paste(delivered.into())]);
        let status = app.ui.status.clone();
        set_busy(&board, false);
        // The editor has the keys: typed text goes after what the paste typed.
        frame(&mut app, vec![egui::Event::Text("!".into())]);
        frame(&mut app, vec![egui::Event::Paste("Old".into())]);
        let NodeKind::Text(t) = &app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(text)).unwrap().kind else { panic!() };
        let typed = t.plain_text();
        app.select_tool("selection");
        frame(&mut app, vec![]);
        (copy, delivered, busy, typed, status)
    });
    assert_eq!(pasted, cases.map(|(copy, delivered, busy, typed, status)| (copy, delivered, busy, typed.to_owned(), status.to_owned())));
}

/// A paste the host adds to the input after the app has seen it, as on Windows, takes a failed Copy's text too; other
/// text goes in, and the older text goes in after it.
#[test]
fn a_paste_the_host_adds_later_takes_a_failed_copy() {
    /// Adds the paste to the next frame's input.
    struct AddsPaste(Option<&'static str>);
    impl egui::Plugin for AddsPaste {
        fn debug_name(&self) -> &'static str {
            "adds a paste"
        }
        fn input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
            input.events.extend(self.0.take().map(|text| egui::Event::Paste(text.into())));
        }
    }
    // Another app can copy the text of the failed copy too.
    for (delivered, expected) in [("Old", "Own: CopiedCopied"), ("New", "Own: NewOld"), ("Copied", "Own: CopiedOld")] {
        let (mut app, board) = app();
        copy_elsewhere(&board, vec![(TEXT, b"Old".to_vec())]);
        refuse_writes(&board, true);
        let copied = run(&mut app, "text.create", json!({"x": 20, "y": 250, "text": "Copied"}))["id"].clone();
        run(&mut app, "select.set", json!({"ids": [copied]}));
        run(&mut app, "edit.copy", json!({}));
        background::wait_all(&mut app);
        let text = run(&mut app, "text.create", json!({"x": 20, "y": 60, "text": "Own: ", "size": 12}))["id"].as_u64().unwrap();
        let ctx = egui::Context::default();
        ctx.add_plugin(AddsPaste(None));
        crate::testing::install(&ctx);
        edit_type(&mut app, &ctx, text);

        for text in [delivered, "Old"] {
            ctx.with_plugin(|plugin: &mut AddsPaste| plugin.0 = Some(text));
            crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
        }
        let NodeKind::Text(t) = &app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(text)).unwrap().kind else { panic!() };
        assert_eq!(t.plain_text(), expected);
    }
}

/// The hosts turn the CRLF line ends of a paste event's text into LF: lines the clipboard held before a Copy whose
/// formats could not be written are still that older text.
#[test]
fn a_paste_key_into_edited_type_takes_a_failed_copy_over_lines() {
    let (mut app, board) = app();
    copy_elsewhere(&board, vec![(TEXT, b"Two\r\nlines".to_vec())]);
    refuse_writes(&board, true);
    let copied = run(&mut app, "text.create", json!({"x": 20, "y": 250, "text": "Copied"}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [copied]}));
    run(&mut app, "edit.copy", json!({}));
    background::wait_all(&mut app);
    let text = run(&mut app, "text.create", json!({"x": 20, "y": 60, "text": "Own: ", "size": 12}))["id"].as_u64().unwrap();
    let ctx = crate::testing::ui_context();
    edit_type(&mut app, &ctx, text);

    for (busy, expected) in [(true, "Own: "), (false, "Own: Copied")] {
        set_busy(&board, busy);
        crate::testing::app_frame(&mut app, &ctx, egui::RawInput { events: vec![egui::Event::Paste("Two\nlines".into())], ..Default::default() });
        let NodeKind::Text(t) = &app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(text)).unwrap().kind else { panic!() };
        assert_eq!(t.plain_text(), expected, "busy {busy}");
    }
}

/// Text copied in a field after a Copy whose formats could not be written goes in, also when it is the text the
/// clipboard held before that Copy.
#[test]
fn a_paste_key_into_edited_type_takes_text_copied_in_a_field_after_a_failed_copy() {
    let (mut app, board) = app();
    copy_elsewhere(&board, vec![(TEXT, b"Old".to_vec())]);
    refuse_writes(&board, true);
    let copied = run(&mut app, "text.create", json!({"x": 20, "y": 250, "text": "Copied"}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [copied]}));
    run(&mut app, "edit.copy", json!({}));
    background::wait_all(&mut app);
    let text = run(&mut app, "text.create", json!({"x": 20, "y": 60, "text": "Own: ", "size": 12}))["id"].as_u64().unwrap();
    let ctx = crate::testing::ui_context();
    edit_type(&mut app, &ctx, text);

    // The host wrote the field's text after the last frame.
    crate::sysclip::editor_copy_published(&ctx);
    crate::testing::app_frame(&mut app, &ctx, egui::RawInput { events: vec![egui::Event::Paste("Old".into())], ..Default::default() });
    let NodeKind::Text(t) = &app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(text)).unwrap().kind else { panic!() };
    assert_eq!(t.plain_text(), "Own: Old");
}

/// A paste chord into type being edited, before the formats are written: the formats are written
/// first, and the paste pastes their text whether the host read another app's text for it or found
/// no text (a picture), also when that paste comes a frame after they were written; with no text in
/// the formats (Include SVG Code off, a rectangle) it pastes nothing.
#[test]
fn a_paste_chord_into_type_waits_for_the_formats() {
    let (mut app, board) = app_with_worker();
    frame(&mut app, vec![]);
    frame(&mut app, vec![]);
    let texts = |app: &VectorcraftApp| -> Vec<String> {
        let layer = &app.session.active().unwrap().doc.layers[0];
        layer.children().unwrap().iter().filter_map(|n| if let NodeKind::Text(t) = &n.kind { Some(t.plain_text()) } else { None }).collect()
    };
    let read = || vec![egui::Event::Paste("Words another app copied".into())];
    let paste_into_new_type = |app: &mut VectorcraftApp, y: f64, frames: Vec<Vec<egui::Event>>| {
        app.select_tool("type");
        let view = app.view_info();
        for kind in [PointerKind::Down, PointerKind::Up] {
            app.session.pointer(&PointerEvent::new(kind, 100.0, y), view).unwrap();
        }
        assert!(app.session.tool_wants_text());
        for events in frames {
            frame(app, events);
        }
        app.select_tool("selection");
        // The window draws the frame without the edit's editor, as a host does before the next click starts one.
        frame(app, vec![]);
    };
    let t = run(&mut app, "text.create", json!({"x": 20, "y": 250, "text": "Words"}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [t]}));
    copy_elsewhere(&board, vec![(TEXT, b"Words another app copied".to_vec())]);
    run(&mut app, "edit.copy", json!({}));
    paste_into_new_type(&mut app, 100.0, vec![read()]);
    assert_eq!(texts(&app), ["Words", "Words"], "the host read another app's text");
    run(&mut app, "select.set", json!({"ids": [t]}));
    copy_elsewhere(&board, vec![(PNG, blue_png())]);
    run(&mut app, "edit.copy", json!({}));
    paste_into_new_type(&mut app, 130.0, vec![vec![picture_paste()]]);
    assert_eq!(texts(&app), ["Words", "Words", "Words"], "the host found no text");
    // The paste with no text comes in the frame after the one that writes the formats.
    run(&mut app, "select.set", json!({"ids": [t]}));
    copy_elsewhere(&board, vec![(PNG, blue_png())]);
    run(&mut app, "edit.copy", json!({}));
    paste_into_new_type(&mut app, 190.0, vec![vec![], vec![picture_paste()]]);
    assert_eq!(texts(&app), ["Words", "Words", "Words", "Words"], "the paste came a frame later");
    run(&mut app, "prefs.set", json!({"key": "copyAsSvg", "value": false}));
    copy_elsewhere(&board, vec![(TEXT, b"Words another app copied".to_vec())]);
    copy_rect(&mut app);
    paste_into_new_type(&mut app, 160.0, vec![read()]);
    assert_eq!(written(&board), [PRIVATE, OBJECTS, PNG]);
    assert!(!texts(&app).iter().any(|t| t.contains("another app")), "{:?}", texts(&app));
}

/// A paste key on the canvas before the formats are written pastes the internal clipboard at once,
/// without waiting for them.
#[test]
fn a_paste_key_on_the_canvas_does_not_wait_for_the_formats() {
    let (mut app, board, hold) = app_with_busy_worker("");
    frame(&mut app, vec![]);
    frame(&mut app, vec![]);
    copy_elsewhere(&board, vec![(TEXT, b"Words another app copied".to_vec())]);
    copy_rect(&mut app);
    frame(&mut app, vec![egui::Event::Paste("Words another app copied".into())]);
    assert!(matches!(pasted(&app)[0].kind, NodeKind::Path { .. }), "the copied rectangle");
    assert_eq!(written(&board), [TEXT], "the formats are not written yet");
    drop(hold);
    background::wait_all(&mut app);
}

/// The formats the worker makes from its copy of the clipboard are the ones the session makes,
/// byte for byte: a rectangle; a group with a gradient, a drop shadow and 50% opacity; an
/// embedded image; type alone (its text); and everything with On Copy: PDF.
#[test]
fn the_worker_makes_the_formats_the_session_makes() {
    let (mut app, board) = app_with_worker();
    // Copy the selection, then compare the formats the worker wrote with the session's. A PDF is
    // dated to the second it is made in, so when formats with a PDF differ and the clock has moved
    // to another second since the Copy, they are compared again after another Copy.
    let check = |app: &mut VectorcraftApp, what: &str, mimes: &[&str]| {
        for _ in 0..100 {
            let second = vectorcraft_doc::metadata::output_time();
            run(app, "edit.copy", json!({}));
            assert_eq!(app.background.jobs.len(), 1, "{what}: made on the worker");
            background::wait_all(app);
            let mut public: Vec<&str> = written(&board).into_iter().filter(|m| ![PRIVATE, OBJECTS].contains(m)).collect();
            let mut mimes = mimes.to_vec();
            public.sort();
            mimes.sort();
            assert_eq!(public, mimes, "{what}");
            let session = made(app);
            let dated = mimes.contains(&PDF) && vectorcraft_doc::metadata::output_time() != second;
            if published(&board) == session || !dated {
                assert_eq!(published(&board), session, "{what}");
                return;
            }
        }
        panic!("{what}: the clock moved to another second during each of 100 copies");
    };
    let r = run(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 20}))["id"].clone();
    run(&mut app, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut app, "select.set", json!({"ids": [r]}));
    check(&mut app, "a rectangle", &[TEXT, SVG, PNG]);
    let e = run(&mut app, "shape.ellipse", json!({"x": 60, "y": 60, "width": 80, "height": 50}))["id"].clone();
    run(&mut app, "paint.setFill", json!({"gradient": {"kind": "linear"}}));
    let s = run(&mut app, "shape.star", json!({"cx": 200, "cy": 100, "radius1": 40, "radius2": 20}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [e, s]}));
    run(&mut app, "object.group", json!({}));
    run(&mut app, "effect.apply", json!({"effect": "stylize.dropShadow", "params": {"x": 3}}));
    run(&mut app, "object.setProps", json!({"opacity": 50}));
    check(&mut app, "a group", &[TEXT, SVG, PNG]);
    run(&mut app, "clipboard.importImage", json!({"dataBase64": vectorcraft_format::base64_encode(&blue_png())}));
    run(&mut app, "edit.paste", json!({}));
    check(&mut app, "an embedded image", &[TEXT, SVG, PNG]);
    let t = run(&mut app, "text.create", json!({"x": 20, "y": 250, "text": "Words"}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [t]}));
    check(&mut app, "type alone", &[TEXT, SVG, PNG]);
    assert_eq!(board.lock().unwrap().flavours.iter().find(|f| f.mime == TEXT).unwrap().data, b"Words");
    run(&mut app, "prefs.set", json!({"key": "copyAsPdf", "value": true}));
    run(&mut app, "select.all", json!({}));
    check(&mut app, "everything, with On Copy: PDF", &[TEXT, SVG, PDF, PNG]);
}

#[test]
fn a_bitmap_from_another_app_pastes_as_an_embedded_image_at_the_view_centre() {
    let (mut app, board) = app();
    copy_rect(&mut app);
    copy_elsewhere(&board, vec![(PNG, blue_png())]);
    run(&mut app, "edit.paste", json!({}));
    let n = &pasted(&app)[0];
    let NodeKind::Image(im) = &n.kind else { panic!("not an image: {:?}", n.kind) };
    assert!(im.link.is_none() && (im.width, im.height) == (4, 2));
    let b = n.geometric_bounds().unwrap();
    assert!((b.center() - Point::new(250.0, 180.0)).hypot() < 1e-6, "{b:?}");
}

#[test]
fn text_from_another_app_pastes_as_point_text_and_svg_text_as_art() {
    let (mut app, board) = app();
    // Word processors offer a picture of the text too: the text wins.
    copy_elsewhere(&board, vec![(TEXT, b"Pasted words".to_vec()), (PNG, blue_png())]);
    run(&mut app, "edit.paste", json!({}));
    let NodeKind::Text(t) = &pasted(&app)[0].kind else { panic!("not type") };
    assert_eq!(t.plain_text(), "Pasted words");
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><circle cx="5" cy="5" r="5"/><circle cx="20" cy="5" r="5"/></svg>"##;
    copy_elsewhere(&board, vec![(TEXT, svg.as_bytes().to_vec())]);
    run(&mut app, "edit.paste", json!({}));
    assert_eq!(pasted(&app).len(), 2);
    assert!(pasted(&app).iter().all(|n| matches!(n.kind, NodeKind::Path { .. })));
    // Blank text beside a picture is the picture. Text alone that can't be pasted adds nothing.
    copy_elsewhere(&board, vec![(TEXT, b"  \r\n".to_vec()), (PNG, blue_png())]);
    run(&mut app, "edit.paste", json!({}));
    assert!(matches!(pasted(&app)[0].kind, NodeKind::Image(_)), "blank text yields the picture");
    let before = count(&app);
    copy_elsewhere(&board, vec![(TEXT, b"  \r\n".to_vec())]);
    assert!(app.run("edit.paste", json!({})).is_err());
    assert!(app.ui.status.starts_with("Couldn't paste"), "{}", app.ui.status);
    assert_eq!(count(&app), before);
}

/// A browser's Copy Image: the picture with its address as text (and HTML, which Paste doesn't
/// read), or its markup as text. The picture is pasted; an address alone pastes as text, nothing
/// is fetched (#597, #1089).
#[test]
fn an_image_copied_in_a_browser_pastes_as_the_picture_not_its_address() {
    let (mut app, board) = app();
    let url = b"https://example.com/images/cat.png".to_vec();
    copy_elsewhere(&board, vec![(TEXT, url.clone()), ("text/html", b"<img src=\"https://example.com/images/cat.png\">".to_vec()), (PNG, blue_png())]);
    run(&mut app, "edit.paste", json!({}));
    let NodeKind::Image(im) = &pasted(&app)[0].kind else { panic!("not an image: {:?}", pasted(&app)[0].kind) };
    assert!(im.link.is_none() && (im.width, im.height) == (4, 2));
    // Some browsers (on Linux) put the image's markup there as its text: the picture still (#1089).
    let markup = br#"<img src="https://example.com/images/cat.png" jsaction="" class="sFlh5c" style="max-width: 351px" alt="">"#.to_vec();
    copy_elsewhere(&board, vec![(TEXT, markup), (PNG, blue_png())]);
    run(&mut app, "edit.paste", json!({}));
    assert!(matches!(pasted(&app)[0].kind, NodeKind::Image(_)), "{:?}", pasted(&app)[0].kind);
    copy_elsewhere(&board, vec![(TEXT, url)]);
    run(&mut app, "edit.paste", json!({}));
    let NodeKind::Text(t) = &pasted(&app)[0].kind else { panic!("not type") };
    assert_eq!(t.plain_text(), "https://example.com/images/cat.png");
}

#[test]
fn a_pdf_from_another_app_pastes_as_vectors_ahead_of_its_bitmap() {
    let (mut app, board) = app();
    let mut other = Session::new();
    other.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let id = other.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap()["id"].clone();
    other.execute("select.set", &json!({"ids": [id]})).unwrap();
    other.execute("edit.copy", &json!({})).unwrap();
    let (pdf, _) = other.clipboard_pdf().unwrap().unwrap();
    copy_elsewhere(&board, vec![(PNG, blue_png()), (PDF, pdf)]);
    run(&mut app, "edit.paste", json!({}));
    let p = pasted(&app);
    assert!(!p.is_empty() && p.iter().all(|n| !matches!(n.kind, NodeKind::Image(_))), "{p:?}");
}

#[test]
fn keyboard_paste_of_a_bitmap_without_a_paste_event() {
    let (mut app, board) = app();
    copy_elsewhere(&board, vec![(PNG, blue_png())]);
    frame(&mut app, vec![]);
    // Cmd+V: egui sends no Paste event with text, only the paste of a picture.
    frame(&mut app, vec![picture_paste()]);
    assert_eq!(count(&app), 1);
    assert!(matches!(pasted(&app)[0].kind, NodeKind::Image(_)));
    // A V typed is no paste.
    frame(&mut app, vec![key(egui::Key::V, true, egui::Modifiers::NONE)]);
    assert_eq!(count(&app), 1);
    // Text on the clipboard: egui's Paste event pastes once.
    copy_elsewhere(&board, vec![(TEXT, b"words".to_vec())]);
    frame(&mut app, vec![egui::Event::Paste("words".into())]);
    assert_eq!(count(&app), 2);
}

#[test]
fn on_the_web_plain_text_is_still_not_pasted() {
    // The web: SVG text through the paste event only (see shortcuts' copy_and_paste_events_use_the_system_clipboard).
    let mut app = web_app();
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    frame(&mut app, vec![]);
    frame(&mut app, vec![key(egui::Key::V, false, egui::Modifiers::COMMAND)]);
    frame(&mut app, vec![egui::Event::Paste("hello".into())]);
    assert_eq!(count(&app), 0);
}

/// A picture pasted while About, a message or a context menu is open pastes nothing in the document behind it, as with
/// the paste keys: not while it is open, not when the host reads the file after it closed, and not when the paste came
/// before it opened. Once it has closed, a paste goes in.
#[test]
fn on_the_web_a_paste_behind_a_dialog_or_a_menu_leaves_the_document_alone() {
    let window_frame = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
        let ctx = app.ui_ctx().clone().unwrap();
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        crate::testing::app_frame(app, &ctx, egui::RawInput { screen_rect, events, ..Default::default() });
    };
    let secondary = |pressed| egui::Event::PointerButton {
        pos: egui::pos2(700.0, 500.0),
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let picture = || Flavour { mime: PNG, data: blue_png() };
    let mut wrong = vec![];
    for layer in ["about", "message", "menu"] {
        let mut app = crate::testing::windowed(web_app());
        run(&mut app, "file.new", json!({"width": 400, "height": 300}));
        let ctx = app.ui_ctx().clone().unwrap();
        for _ in 0..3 {
            window_frame(&mut app, vec![]);
        }
        let before = VectorcraftApp::paste_origin(&ctx);
        match layer {
            "about" => drop(run(&mut app, "help.about", json!({}))),
            "message" => crate::dialogs::confirm::tell(&mut app, "Test", ""),
            _ => {
                window_frame(&mut app, vec![egui::Event::PointerMoved(egui::pos2(700.0, 500.0)), secondary(true)]);
                window_frame(&mut app, vec![secondary(false)]);
            }
        }
        for _ in 0..3 {
            window_frame(&mut app, vec![]);
        }
        assert!(app.dialog_has_keys(), "{layer}: open");
        let behind = VectorcraftApp::paste_origin(&ctx);
        app.paste_from_host(&ctx, picture(), egui::Modifiers::COMMAND, behind);
        let open = count(&app);
        app.paste_from_host(&ctx, picture(), egui::Modifiers::COMMAND, before);
        let opened_since = count(&app) - open;
        window_frame(&mut app, vec![key(egui::Key::Escape, true, egui::Modifiers::NONE)]);
        window_frame(&mut app, vec![key(egui::Key::Escape, false, egui::Modifiers::NONE)]);
        assert!(!app.dialog_has_keys(), "{layer}: closed");
        let shown = count(&app);
        app.paste_from_host(&ctx, picture(), egui::Modifiers::COMMAND, behind);
        let closed_since = count(&app) - shown;
        if (open, opened_since, closed_since) != (0, 0, 0) {
            wrong.push((layer, open, opened_since, closed_since));
        }
        let shown = count(&app);
        app.paste_from_host(&ctx, picture(), egui::Modifiers::COMMAND, VectorcraftApp::paste_origin(&ctx));
        assert_eq!(count(&app), shown + 1, "{layer}: a paste after it closed goes in");
    }
    assert!(wrong.is_empty(), "pasted behind (while open, opened since, closed since): {wrong:?}");

    // The flyout of an icon column shows a panel, which leaves the paste to the document.
    let mut app = crate::testing::windowed(web_app());
    run(&mut app, "file.new", json!({"width": 400, "height": 300}));
    run(&mut app, "window.panel.dock", json!({"panel": "imageTrace", "onto": "gradient"}));
    for _ in 0..3 {
        window_frame(&mut app, vec![]);
    }
    assert!(app.any_dialog_open() && !app.dialog_has_keys(), "the flyout is open");
    let ctx = app.ui_ctx().clone().unwrap();
    app.paste_from_host(&ctx, picture(), egui::Modifiers::COMMAND, VectorcraftApp::paste_origin(&ctx));
    assert_eq!(count(&app), 1, "a paste with a panel's flyout open goes in");
}

/// On the web Copy writes the SVG alone: the status bar says what the SVG changes, and a Copy
/// without notes, or without an SVG, clears that message.
#[test]
fn on_the_web_copy_says_what_the_svg_changes() {
    let mut app = web_app();
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    let plain = run(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 20}))["id"].clone();
    for svg in [true, false] {
        run(&mut app, "prefs.set", json!({"key": "copyAsSvg", "value": true}));
        conic_rect(&mut app);
        app.status("Ready");
        run(&mut app, "edit.copy", json!({}));
        let status = format!("Copied with 1 note: {WEDGES}");
        assert_eq!(app.ui.status, status);
        assert_eq!(app.ui.status_notes, Some((status, vec![WEDGES.to_string()])));
        run(&mut app, "select.set", json!({"ids": [&plain]}));
        run(&mut app, "prefs.set", json!({"key": "copyAsSvg", "value": svg}));
        run(&mut app, "edit.copy", json!({}));
        assert_eq!((app.ui.status.as_str(), &app.ui.status_notes), ("", &None), "SVG written: {svg}");
    }
}
