use std::sync::{Arc, Mutex};
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::platform::clipboard::{Clipboard, ClipboardBackend, ClipboardError, ClipboardImage, Flavor, TryLaterRead};
use craft_image_codecs::Format::{Bmp, Png, Tiff};
use vectorcraft_doc::{Document, NodeId};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::clipboard::{BITMAP, Flavour, PNG, TEXT};

use super::*;
use crate::Services;
use crate::place::{DropAt, DropTarget};
use crate::tests::picks::{answer_dialog, open_dialogs};

include!("../../../ui-egui/src/tests/support/placing/tests.rs");

/// A flat `w` × `h` Photoshop document of one color (raw RGB, no layers).
fn psd(w: u32, h: u32) -> Vec<u8> {
    let mut f = b"8BPS\0\x01\0\0\0\0\0\0\0\x03".to_vec();
    f.extend(h.to_be_bytes());
    f.extend(w.to_be_bytes());
    f.extend([0, 8, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    for v in [40u8, 40, 200] {
        f.extend(std::iter::repeat_n(v, (w * h) as usize));
    }
    f
}

/// A one-page PDF with a rectangle on it.
fn pdf() -> Vec<u8> {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 20, "height": 10})).unwrap();
    let v = s.execute("document.serialize", &json!({"format": "pdf"})).unwrap();
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()
}

/// A TIFF, a Photoshop document, a BMP, a PDF page and a PDF-compatible `.ai` page (both placed
/// linked) read off the UI thread are placed as when they are read at once: the same object
/// with its bounds and link, the same selection, one undo step and the same journal entry. Until
/// then the document is unchanged, and the status bar and the busy cursor show the file is being
/// placed.
#[test]
fn a_file_read_off_the_ui_thread_places_as_one_read_at_once() {
    let page = pdf();
    let files = [
        ("photo.tif", picture(Tiff, 300, 200)),
        ("photo.psd", psd(300, 200)),
        ("photo.bmp", picture(Bmp, 300, 200)),
        ("page.pdf", page.clone()),
        ("page.ai", page),
    ];
    for (name, bytes) in files {
        let p = json!({"path": saved("same", name, &bytes), "at": [200, 150]});
        let mut at_once = app(false);
        at_once.run("file.place", p.clone()).unwrap();
        let mut app = app(true);
        let before = state(&app);
        let r = start(&mut app, &p, false).unwrap();
        assert_eq!(r, json!({"background": true, "status": format!("Placing {name}…")}));
        assert_eq!(app.ui.status, format!("Placing {name}…"));
        assert!(crate::opening::long_operation_busy(&app), "{name}");
        assert!(state(&app) == before, "{name}: nothing is placed until the file is read");
        placed(&mut app);
        assert!(links_keep_times(&at_once), "{name}: the link's time does not depend on when the file is read");
        assert!(state(&app) == state(&at_once), "{name}: placed as at once");
        assert!(app.ui.status.is_empty(), "{name}: {}", app.ui.status);
        assert!(!crate::opening::long_operation_busy(&app), "{name}");
    }
}

/// A file read off the UI thread and placed into the document the Home screen covers shows the document again; a
/// read that fails places nothing and leaves the Home screen up.
#[test]
fn a_file_placed_off_the_ui_thread_under_home_shows_the_document() {
    let mut app = app(true);
    app.run("app.home", json!({})).unwrap();
    let bad = json!({"path": saved("home", "broken.png", b"not a picture"), "at": [200, 150]});
    start(&mut app, &bad, false).unwrap();
    placed(&mut app);
    assert!(app.ui.home.is_some(), "a failed read leaves the Home screen up");
    let before = state(&app);
    let good = json!({"path": saved("home", "photo.png", &picture(Png, 30, 20)), "at": [200, 150]});
    start(&mut app, &good, false).unwrap();
    assert!(app.ui.home.is_some(), "the Home screen stays while the file is read");
    placed(&mut app);
    assert!(state(&app) != before, "the file is placed");
    assert!(app.ui.home.is_none(), "the changed document shows");
    // Files loaded into the Place cursor are placed on the canvas: the document shows once the cursor is loaded.
    app.run("app.home", json!({})).unwrap();
    let photos = [saved("home", "a.png", &picture(Png, 30, 20)), saved("home", "b.png", &picture(Png, 20, 30))];
    start_queue(&mut app, &json!({"paths": photos}), false).unwrap();
    assert!(app.ui.home.is_some(), "the Home screen stays while the files are read");
    placed(&mut app);
    assert!(app.ui.home.is_none(), "the loaded cursor shows the document");
}

/// Draws an open path stroked with the Lens width profile, or with `brush` the Tapered Stroke art
/// brush, and copies it → its id and its stroke.
fn copy_stroked_path(app: &mut VectorcraftApp, brush: bool) -> (NodeId, vectorcraft_doc::StrokeLayer) {
    let id = app.run("path.create", json!({"d": "M100 20 L100 280"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    if brush {
        app.run("brush.apply", json!({"name": "Tapered Stroke"})).unwrap();
    } else {
        app.run("stroke.set", json!({"weight": 20, "profile": "lens"})).unwrap();
    }
    let st = app.session.doc().unwrap();
    let id = st.selection.objects[0];
    let stroke = st.doc.node(id).unwrap().appearance.stroke_at(None).unwrap().clone();
    app.run("edit.copy", json!({})).unwrap();
    // The formats are written.
    assert!(app.written_clipboard_text().is_some_and(|svg| svg.contains("<svg")));
    (id, stroke)
}

/// Pastes and waits for the paste's read → the object the paste selected.
fn paste_one(app: &mut VectorcraftApp) -> vectorcraft_doc::Node {
    crate::menus::invoke(app, "edit.paste", json!({}));
    placed(app);
    let st = app.session.doc().unwrap();
    assert_eq!(st.selection.objects.len(), 1, "{}", app.ui.status);
    st.doc.node(st.selection.objects[0]).unwrap().clone()
}

/// A paste read off the UI thread that finds the formats the app's own Copy wrote, after the
/// clipboard's sequence moved on, pastes the internal clipboard: a path with a variable-width
/// stroke or a brush stays a stroked open path, in the document it came from and in another one,
/// rather than the filled outline its SVG draws.
#[test]
fn a_paste_of_the_apps_own_copy_keeps_the_stroke_profile_and_brush() {
    for (brush, other_document) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut app, _) = board_app();
        let (source, stroke) = copy_stroked_path(&mut app, brush);
        if other_document {
            app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
            if brush {
                app.run("brush.delete", json!({"name": "Tapered Stroke"})).unwrap();
                let st = app.session.doc().unwrap();
                assert!(!vectorcraft_brush::library(&st.doc).iter().any(|b| b.name == "Tapered Stroke"));
            }
        }

        let pasted = paste_one(&mut app);

        let case = format!("brush: {brush}, other document: {other_document}");
        assert!(other_document || pasted.id != source, "{case}: a new object");
        let path = pasted.path_data().expect("a path");
        assert!(path.subpaths.first().is_some_and(|part| !part.closed), "{case}: an open subpath");
        assert_eq!(pasted.appearance.stroke_at(None), Some(&stroke), "{case}");
        if brush {
            let st = app.session.doc().unwrap();
            assert!(vectorcraft_brush::library(&st.doc).iter().any(|b| b.name == "Tapered Stroke"), "{case}");
        }
    }
}

/// A copied gradient mesh keeps its points' colors with Paste, Paste in Front, and Paste in Back.
#[test]
fn a_paste_of_the_apps_own_copy_keeps_a_gradient_mesh() {
    for command in ["edit.paste", "edit.pasteInFront", "edit.pasteInBack"] {
        let (mut app, _) = board_app();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
        let source = app.session.active().unwrap().selection.objects[0];
        app.run("paint.setFill", json!({"color": "#ff8500"})).unwrap();
        app.run("object.mesh.create", json!({"rows": 2, "cols": 2})).unwrap();
        app.run("object.mesh.setPointColor", json!({"id": source.0, "index": 0, "color": "#0000ff"})).unwrap();
        let colors = |kind: &vectorcraft_doc::NodeKind| match kind {
            vectorcraft_doc::NodeKind::Mesh(m) => Some((m.rows, m.cols, m.points.iter().map(|p| p.color).collect::<Vec<_>>())),
            _ => None,
        };
        let mesh = colors(&app.session.doc().unwrap().doc.node(source).unwrap().kind).expect("a mesh");
        app.run("edit.copy", json!({})).unwrap();
        assert!(app.written_clipboard_text().is_some_and(|svg| svg.contains("<svg")));

        crate::menus::invoke(&mut app, command, json!({}));
        placed(&mut app);

        let st = app.session.doc().unwrap();
        assert_eq!(st.selection.objects.len(), 1, "{command}: {}", app.ui.status);
        let pasted = st.doc.node(st.selection.objects[0]).unwrap();
        assert_ne!(pasted.id, source, "{command}: a new object");
        assert_eq!(colors(&pasted.kind), Some(mesh.clone()), "{command}");
    }
}

/// A bitmap on the internal clipboard that was converted for one document is converted for another
/// one off the UI thread, and then pasted as at once. The next paste there finds it converted.
#[test]
fn a_bitmap_pasted_into_a_document_with_another_profile_is_converted_off_the_ui_thread() {
    if !crate::testing::in_own_process("placing::tests::a_bitmap_pasted_into_a_document_with_another_profile_is_converted_off_the_ui_thread") {
        return;
    }
    let copied = |background: bool| {
        let mut app = app(background);
        app.run("edit.colorSettings", json!({"rgbPolicy": "convert"})).unwrap();
        app.run("clipboard.importImage", json!({"dataBase64": vectorcraft_format::base64_encode(&wide_gamut_png())})).unwrap();
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("edit.assignProfile", json!({"rgb": vectorcraft_color::cms::DISPLAY_P3})).unwrap();
        app
    };
    let mut at_once = copied(false);
    crate::menus::invoke(&mut at_once, "edit.paste", json!({}));
    let mut app = copied(true);
    let before = state(&app);
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    assert_eq!(app.places_pending().len(), 1);
    assert!(state(&app) == before, "nothing is pasted until the bitmap is converted");
    settled(&mut app);
    assert!(state(&app) == state(&at_once), "pasted as at once");
    assert_eq!(state(&app).2, before.2 + 1, "one undo step");
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    assert!(app.places_pending().is_empty(), "converted already");
    assert_eq!(state(&app).2, before.2 + 2);
}

fn is_red(n: &vectorcraft_doc::Node) -> bool {
    n.appearance.fill_paint().color() == vectorcraft_color::Color::from_hex("#ff0000")
}

/// Whatever replaces the internal clipboard after a Copy (a `clipboard.importSvg` command, or a
/// paste of another app's copy) is newer than that Copy: Paste takes it, also while the system
/// clipboard holds the Copy's formats.
#[test]
fn a_newer_internal_clipboard_pastes_over_the_copy_the_clipboard_holds() {
    use vectorcraft_engine::cmd::clipboard::SVG;

    for by_paste in [true, false] {
        let (mut app, board) = board_app();
        copy_stroked_path(&mut app, false);
        let ours = board.lock().unwrap().clone();
        if by_paste {
            *board.lock().unwrap() = vec![Flavor::new(SVG, RED_SQUARE.as_bytes().to_vec())];
            assert!(is_red(&paste_one(&mut app)), "the other app's square");
            *board.lock().unwrap() = ours;
        } else {
            app.run("clipboard.importSvg", json!({"svg": RED_SQUARE})).unwrap();
        }
        assert!(is_red(&paste_one(&mut app)), "by paste: {by_paste}: the newer internal clipboard");
    }
}

/// A paste given in the app, whose read of the system clipboard would run on the worker, takes a
/// later `clipboard.importSvg` and starts no read; what another app copies next pastes (#14769).
#[test]
fn an_import_pastes_over_an_older_copy_without_a_read_on_the_worker() {
    let (mut app, board) = board_app();
    *board.lock().unwrap() = vec![Flavor::text("Words another app copied")];
    app.run("clipboard.importSvg", json!({"svg": RED_SQUARE})).unwrap();
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    assert!(app.places_pending().is_empty(), "nothing is read later");
    let st = app.session.doc().unwrap();
    assert!(is_red(st.doc.node(st.selection.objects[0]).unwrap()));
    *board.lock().unwrap() = vec![Flavor::text("Newer words")];
    let vectorcraft_doc::NodeKind::Text(t) = paste_one(&mut app).kind else { panic!("the newer text is pasted") };
    assert_eq!(t.plain_text(), "Newer words");
}

/// A `clipboard.importSvg` run while a pasted bitmap is read stays on the internal clipboard, and
/// the next Paste takes it.
#[test]
fn an_import_while_a_pasted_bitmap_is_read_stays_on_the_clipboard() {
    let (mut app, _) = pasting_app(true, Some(Flavour { mime: PNG, data: picture(Png, 60, 40) }), None, true);
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    app.run("clipboard.importSvg", json!({"svg": RED_SQUARE})).unwrap();
    placed(&mut app);
    let st = app.session.doc().unwrap();
    assert!(matches!(st.doc.node(st.selection.objects[0]).unwrap().kind, vectorcraft_doc::NodeKind::Image(_)), "the bitmap is pasted");
    assert!(is_red(&paste_one(&mut app)), "then the import");
}

/// A Copy or Cut run through the engine alone, of the same path after an edit, replaces the internal
/// clipboard without writing formats: the system clipboard still holds the earlier copy, but Paste
/// takes the newer one.
#[test]
fn an_engine_copy_or_cut_without_formats_pastes_over_the_copy_the_clipboard_holds() {
    for command in ["edit.copy", "edit.cut"] {
        let (mut app, _) = board_app();
        let (source, stroke) = copy_stroked_path(&mut app, false);
        app.run("stroke.set", json!({"weight": 10})).unwrap();
        app.session.execute(command, &json!({})).unwrap();

        let copied = &app.session.clipboard.nodes[0];
        assert_eq!(copied.id, source);
        assert_ne!(copied.appearance.stroke_at(None), Some(&stroke));
        let newer = copied.appearance.stroke_at(None).cloned();
        assert_eq!(paste_one(&mut app).appearance.stroke_at(None), newer.as_ref(), "{command}: the newer copy");
    }
}

/// A paste whose work finds that another copy replaced the system clipboard is canceled with a
/// status message: the document and the internal clipboard are unchanged.
#[test]
fn a_replaced_system_clipboard_cancels_a_queued_paste() {
    let (mut app, _) = pasting_app(true, None, None, false);
    app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.session.execute("edit.copy", &json!({})).unwrap();
    assert!(app.session.clipboard.has_art());
    let before = state(&app);
    let clipboard = app.session.clipboard.clone();
    app.services.clipboard_read_later = Some(Box::new(|_| Some(Box::new(|_| Err("the system clipboard changed".into())))));

    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    assert_eq!(app.places_pending().len(), 1);
    placed(&mut app);

    assert!(state(&app) == before);
    assert!(app.session.clipboard == clipboard);
    assert_eq!(app.ui.status, "Couldn't paste from the clipboard: the system clipboard changed");
}

#[test]
fn saved_text_probe_failure_allows_a_png_paste_and_keeps_the_failed_copy() {
    use vectorcraft_engine::cmd::clipboard::PASTE_ORDER;

    let mut app = app(true);
    app.clipboard = Clipboard::new(crate::tests::sysclip::write_refusing_clipboard("old text"));
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    let saved_copy_text = app.written_clipboard_text().unwrap();
    assert_ne!(saved_copy_text, "old text");

    let calls = Arc::new(Mutex::new(Vec::new()));
    let reads = calls.clone();
    app.services.clipboard_read_later = Some(Box::new(move |_| {
        let reads = reads.clone();
        Some(Box::new(move |mimes| {
            let mut reads = reads.lock().unwrap();
            reads.push(mimes.iter().map(|mime| (*mime).to_owned()).collect::<Vec<_>>());
            match reads.len() {
                1 => Err("TEXT read failed".into()),
                2 => Ok(None),
                3 => Ok(Some(Flavor::new(PNG, crate::tests::sysclip::blue_png()))),
                _ => panic!("unexpected clipboard read"),
            }
        }))
    }));
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    assert_eq!(app.places_pending().len(), 1);
    placed(&mut app);

    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 3, "clipboard reads: {calls:?}, status: {}", app.ui.status);
    assert_eq!(calls[0], [TEXT]);
    assert_eq!(calls[1].as_slice(), &PASTE_ORDER[..PASTE_ORDER.len() - 1]);
    assert_eq!(calls[2], vectorcraft_engine::cmd::clipboard::PUBLIC_ORDER);
    let st = app.session.doc().unwrap();
    assert!(matches!(st.doc.node(st.selection.objects[0]).map(|n| &n.kind), Some(vectorcraft_doc::NodeKind::Image(_))));
    assert_eq!(app.written_clipboard_text().as_deref(), Some(saved_copy_text.as_str()));
}

#[test]
fn a_canceled_paste_clears_a_failed_copy_after_reading_changed_text() {
    let mut app = app(true);
    app.clipboard = Clipboard::new(crate::tests::sysclip::write_refusing_clipboard("old text"));
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    let held_text = app.written_clipboard_text();
    assert!(app.ui.status.starts_with("Couldn't copy to the system clipboard: "));
    assert_ne!(held_text.as_deref(), Some("old text"));

    app.services.clipboard_read_later = Some(Box::new(|_| {
        let mut reads = 0;
        Some(Box::new(move |mimes| {
            reads += 1;
            if reads == 1 {
                assert_eq!(mimes, [TEXT]);
                Ok(Some(Flavor::text("different text")))
            } else {
                Err("the system clipboard changed".into())
            }
        }))
    }));
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    assert_eq!(app.places_pending().len(), 1);
    placed(&mut app);

    assert_eq!(app.ui.status, "Couldn't paste from the clipboard: the system clipboard changed");
    assert_eq!(app.written_clipboard_text().as_deref(), Some("old text"));
}

/// Another app's bitmap on the system clipboard, which another app opens as soon as a paste has
/// asked for the bitmap: every read after that one is `Busy`.
struct OpenedAfterTheBitmap {
    bitmap: Flavour,
    opened: bool,
}

impl ClipboardBackend for OpenedAfterTheBitmap {
    fn write(&mut self, _: &[Flavor]) -> Result<usize, ClipboardError> {
        Ok(0)
    }
    fn read(&mut self, _: &[&str], _: u64) -> Result<Option<Flavor>, ClipboardError> {
        if self.opened { Err(ClipboardError::Busy) } else { Ok(None) }
    }
    fn read_image(&mut self, _: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        Ok(None)
    }
    fn read_files(&mut self, _: usize) -> Result<Option<Vec<std::path::PathBuf>>, ClipboardError> {
        Ok(None)
    }
    fn has(&mut self, mimes: &[&str]) -> bool {
        mimes.contains(&BITMAP)
    }
    fn read_later(&mut self, mimes: &[&str], _: u64) -> Result<Option<Later>, ClipboardError> {
        if self.opened {
            return Err(ClipboardError::Busy);
        }
        if !mimes.contains(&BITMAP) {
            return Ok(None);
        }
        self.opened = true;
        let bitmap = self.bitmap.clone();
        Ok(Some(Box::new(move || Some(platform(bitmap))) as Later))
    }
    fn try_read_later(&mut self, mimes: &[&str], limit: u64) -> Result<Option<TryLaterRead>, ClipboardError> {
        later_as_try(self.read_later(mimes, limit))
    }
}

/// A Paste the user gives that has asked for another app's bitmap pastes it when another app
/// opens the clipboard before the paste checks the text beside the bitmap, as when the
/// clipboard stays free.
#[test]
fn a_bitmap_asked_for_before_another_app_opens_the_clipboard_is_pasted() {
    let png = Flavour { mime: PNG, data: picture(Png, 300, 200) };
    let (mut free, _) = pasting_app(true, Some(png.clone()), None, false);
    crate::menus::invoke(&mut free, "edit.paste", json!({}));
    placed(&mut free);
    let (mut app, _) = pasting_app(true, None, None, false);
    app.clipboard = Clipboard::new(OpenedAfterTheBitmap { bitmap: png, opened: false });
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    assert_eq!(app.places_pending().len(), 1, "{}", app.ui.status);
    placed(&mut app);
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
    assert!(state(&app) == state(&free), "the bitmap is pasted");
}

/// Paste uses the captured bitmap when another app copies a picture name and holds the clipboard
/// open during the follow-up bitmap request.
#[test]
fn a_bitmap_asked_for_before_another_app_copies_a_picture_name_is_pasted() {
    let png = Flavour { mime: PNG, data: picture(Png, 300, 200) };
    let (mut free, _) = pasting_app(true, Some(png.clone()), None, false);
    crate::menus::invoke(&mut free, "edit.paste", json!({}));
    placed(&mut free);
    let (mut app, _) = pasting_app(true, None, None, false);
    app.clipboard = Clipboard::new(PictureNameAfterTheBitmap { bitmap: Some(png), bitmap_requested: false });
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    assert_eq!(app.places_pending().len(), 1, "{}", app.ui.status);
    placed(&mut app);
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
    assert!(state(&app) == state(&free), "the bitmap is pasted");
}

/// Another app opens the clipboard after the first deferred read returns text that names a picture.
struct OpenedAfterThePictureName {
    opened: bool,
}

impl ClipboardBackend for OpenedAfterThePictureName {
    fn write(&mut self, _: &[Flavor]) -> Result<usize, ClipboardError> {
        Ok(0)
    }
    fn read(&mut self, _: &[&str], _: u64) -> Result<Option<Flavor>, ClipboardError> {
        if self.opened { Err(ClipboardError::Busy) } else { Ok(None) }
    }
    fn read_image(&mut self, _: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        if self.opened { Err(ClipboardError::Busy) } else { Ok(None) }
    }
    fn read_files(&mut self, _: usize) -> Result<Option<Vec<std::path::PathBuf>>, ClipboardError> {
        if self.opened { Err(ClipboardError::Busy) } else { Ok(None) }
    }
    fn has(&mut self, mimes: &[&str]) -> bool {
        mimes.contains(&TEXT) || mimes.contains(&BITMAP)
    }
    fn read_later(&mut self, mimes: &[&str], _: u64) -> Result<Option<Later>, ClipboardError> {
        if !self.has(mimes) {
            return Ok(None);
        }
        if self.opened {
            return Err(ClipboardError::Busy);
        }
        self.opened = true;
        let text = Flavour { mime: TEXT, data: b"https://example.com/picture.png".to_vec() };
        Ok(Some(Box::new(move || Some(platform(text))) as Later))
    }
    fn try_read_later(&mut self, mimes: &[&str], limit: u64) -> Result<Option<TryLaterRead>, ClipboardError> {
        later_as_try(self.read_later(mimes, limit))
    }
}

/// A Paste the user gives fails with a busy message and leaves the document unchanged when the
/// first deferred read returns a picture name and another app prevents the bitmap request.
#[test]
fn a_picture_name_read_before_another_app_opens_the_clipboard_is_not_pasted_as_text() {
    let (mut app, _) = pasting_app(true, None, None, false);
    app.clipboard = Clipboard::new(OpenedAfterThePictureName { opened: false });
    let before = state(&app);
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    assert_eq!(app.places_pending().len(), 1, "{}", app.ui.status);
    placed(&mut app);
    assert_eq!(app.ui.status, "Couldn't paste from the clipboard: another app is using the clipboard. Try pasting again.");
    assert!(state(&app) == before, "nothing is pasted");
}

/// A pasted bitmap whose header asks for more than the decoder allows, and a PNG cut short, are
/// refused off the UI thread with a message, as at once, and leave the document as it was.
#[test]
fn a_pasted_bitmap_too_large_or_cut_short_is_refused_with_a_message() {
    // A BMP whose header says 30000 × 30000 pixels (2.7 GB of samples), with one pixel's bytes.
    let mut huge = picture(Bmp, 1, 1);
    huge[18..22].copy_from_slice(&30_000i32.to_le_bytes());
    huge[22..26].copy_from_slice(&30_000i32.to_le_bytes());
    let png = picture(Png, 600, 300);
    let cut = png[..png.len() / 2].to_vec();
    for (bitmap, why) in [(Flavour { mime: "image/bmp", data: huge }, "too large to draw"), (Flavour { mime: PNG, data: cut }, "can't be read")] {
        let (mut at_once, _) = pasting_app(false, Some(bitmap.clone()), None, false);
        crate::menus::invoke(&mut at_once, "edit.paste", json!({}));
        let (mut app, _) = pasting_app(true, Some(bitmap.clone()), None, false);
        let before = state(&app);
        crate::menus::invoke(&mut app, "edit.paste", json!({}));
        assert_eq!(app.places_pending().len(), 1, "{why}");
        placed(&mut app);
        assert!(app.ui.status.starts_with("Couldn't paste from the clipboard: ") && app.ui.status.contains(why), "{}", app.ui.status);
        assert_eq!(app.ui.status, at_once.ui.status);
        assert!(state(&app) == before, "{why}: nothing is pasted");
    }
}

/// A bitmap pasted off the UI thread is one undo step: Undo leaves the document as it was before
/// the paste, and Redo pastes it again.
#[test]
fn a_bitmap_pasted_off_the_ui_thread_undoes_in_one_step() {
    let (mut app, _) = pasting_app(true, Some(Flavour { mime: PNG, data: picture(Png, 60, 40) }), None, true);
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let before = state(&app).0;
    let undo = app.session.doc().unwrap().history.undo.len();
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    placed(&mut app);
    let pasted = state(&app).0;
    assert!(pasted != before);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert!(state(&app).0 == before, "Undo removes the picture");
    app.run("edit.redo", json!({})).unwrap();
    assert!(state(&app).0 == pasted, "Redo pastes it again");
}

/// A bitmap pasted from another app while a group is isolated goes into that group when the
/// isolation ends and the current layer, which does not hold the group, is locked while the bitmap
/// is decoded.
#[test]
fn a_bitmap_pasted_into_an_isolated_group_stays_there_when_another_layer_is_locked() {
    let (mut app, _) = pasting_app(true, Some(Flavour { mime: PNG, data: picture(Png, 60, 40) }), None, true);
    let first = app.session.doc().unwrap().doc.layers[0].id;
    app.run("layer.new", json!({})).unwrap();
    let squares: Vec<Value> =
        (0..2).map(|i| app.run("shape.rectangle", json!({"x": 10 + 30 * i, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone()).collect();
    app.run("select.set", json!({"ids": squares})).unwrap();
    let group = NodeId(app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap());
    app.run("select.none", json!({})).unwrap();
    app.run("layer.setCurrent", json!({"id": first.0})).unwrap();
    app.run("object.isolate", json!({"id": group.0})).unwrap();
    app.session.doc_mut().unwrap().active_layer = Some(first);
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    app.run("object.exitIsolation", json!({})).unwrap();
    app.run("layer.setProps", json!({"ids": [first.0], "locked": true})).unwrap();
    placed(&mut app);
    let st = app.session.doc().unwrap();
    assert_eq!(st.selection.objects.first().and_then(|i| st.doc.parent_of(*i)), Some(group), "pasted into the group isolated at the paste");
    assert_eq!(st.isolation, None, "the isolation ended meanwhile stays ended");
}

/// A bitmap pasted from another app whose layer is locked while it is decoded goes into the layer
/// current then, also when the objects selected at the paste, which it selects again, are in
/// another layer.
#[test]
fn a_bitmap_whose_layer_is_locked_meanwhile_is_not_pasted_next_to_the_selection() {
    let (mut app, _) = pasting_app(true, Some(Flavour { mime: PNG, data: picture(Png, 60, 40) }), None, true);
    let first = app.session.doc().unwrap().doc.layers[0].id;
    app.run("layer.new", json!({})).unwrap();
    let selected = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    let second = app.session.doc().unwrap().current_layer().unwrap();
    app.run("layer.new", json!({})).unwrap();
    let third = app.session.doc().unwrap().current_layer().unwrap();
    app.run("select.set", json!({"ids": [selected]})).unwrap();
    app.run("layer.setCurrent", json!({"id": first.0})).unwrap();
    assert_eq!(app.session.doc().unwrap().selection.objects.len(), 1);
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    app.run("layer.setProps", json!({"ids": [first.0], "locked": true})).unwrap();
    app.run("layer.setCurrent", json!({"id": third.0})).unwrap();
    app.run("select.none", json!({})).unwrap();
    placed(&mut app);
    let st = app.session.doc().unwrap();
    let pasted = st.selection.objects.first().and_then(|i| st.doc.layer_containing(*i));
    assert_eq!(pasted, Some(third), "pasted into the current layer, not {second:?}");
}

/// In Draw Inside, a bitmap decoded off the UI thread is pasted inside the object Draw Inside draws
/// into, in another layer, when the layer current at the paste is locked meanwhile.
#[test]
fn a_bitmap_pasted_in_draw_inside_stays_inside_when_its_layer_is_locked() {
    let (mut app, _) = pasting_app(true, Some(Flavour { mime: PNG, data: picture(Png, 60, 40) }), None, true);
    let first = app.session.doc().unwrap().doc.layers[0].id;
    app.run("layer.new", json!({})).unwrap();
    let path = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 200, "height": 200})).unwrap()["id"].clone();
    app.run("layer.new", json!({})).unwrap();
    let third = app.session.doc().unwrap().current_layer().unwrap();
    app.run("select.set", json!({"ids": [path]})).unwrap();
    app.run("view.drawMode", json!({"mode": "inside"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("layer.setCurrent", json!({"id": first.0})).unwrap();
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    app.run("view.drawMode", json!({"mode": "normal"})).unwrap();
    app.run("layer.setProps", json!({"ids": [first.0], "locked": true})).unwrap();
    app.run("layer.setCurrent", json!({"id": third.0})).unwrap();
    placed(&mut app);
    let st = app.session.doc().unwrap();
    let group = st.selection.objects.first().and_then(|i| st.doc.parent_of(*i));
    assert!(
        group.is_some_and(|g| st.doc.node(g).is_some_and(|n| n.children().is_some_and(|c| c.iter().any(|n| n.id.0 == path.as_u64().unwrap())))),
        "pasted inside the path"
    );
}

/// Paste in Front does not paste inside the object Draw Inside draws into: a bitmap decoded off the
/// UI thread goes into the layer current at the paste when that object is locked meanwhile.
#[test]
fn a_bitmap_pasted_in_front_in_draw_inside_keeps_its_layer() {
    let (mut app, _) = pasting_app(true, Some(Flavour { mime: PNG, data: picture(Png, 60, 40) }), None, true);
    let first = app.session.doc().unwrap().doc.layers[0].id;
    app.run("layer.new", json!({})).unwrap();
    let second = app.session.doc().unwrap().current_layer().unwrap();
    let path = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 200, "height": 200})).unwrap()["id"].clone();
    app.run("layer.new", json!({})).unwrap();
    let third = app.session.doc().unwrap().current_layer().unwrap();
    app.run("select.set", json!({"ids": [path]})).unwrap();
    app.run("view.drawMode", json!({"mode": "inside"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("layer.setCurrent", json!({"id": first.0})).unwrap();
    crate::menus::invoke(&mut app, "edit.pasteInFront", json!({}));
    app.run("layer.setProps", json!({"ids": [second.0], "locked": true})).unwrap();
    app.run("layer.setCurrent", json!({"id": third.0})).unwrap();
    placed(&mut app);
    let st = app.session.doc().unwrap();
    assert_eq!(st.selection.objects.first().and_then(|i| st.doc.layer_containing(*i)), Some(first), "pasted into the layer current at the paste");
}

/// A paste given while a pasted bitmap is read waits for it, also when it pastes the internal
/// clipboard or another app's text at once: it is pasted above the picture, and what it pasted
/// stays on the internal clipboard.
#[test]
fn a_paste_given_while_a_pasted_bitmap_is_read_waits_for_it() {
    for text in [None, Some("hello")] {
        let (mut app, _) = pasting_app(true, None, None, true);
        let (go, hold) = channel();
        let bitmap = Some(Flavour { mime: PNG, data: picture(Png, 60, 40) });
        let clip = OtherApps { bitmap, text: None, converts: true, fails: false, thread: Arc::new(Mutex::new(None)), holds: vec![Some(hold)] };
        app.clipboard = Clipboard::new(clip);
        crate::menus::invoke(&mut app, "edit.paste", json!({}));
        assert_eq!(app.places_pending().len(), 1);
        // The internal clipboard: a square copied meanwhile. Text: another app's text.
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("edit.copy", json!({})).unwrap();
        let text = text.map(|t| Flavour { mime: TEXT, data: t.as_bytes().to_vec() });
        let clip = OtherApps { bitmap: None, text: text.clone(), converts: false, fails: false, thread: Arc::new(Mutex::new(None)), holds: vec![] };
        app.clipboard = Clipboard::new(clip);
        crate::menus::invoke(&mut app, "edit.paste", json!({}));
        let second = app.session.clipboard.clone();
        assert_eq!(app.places_pending().len(), 2, "text: {}: the second paste waits", text.is_some());
        let _ = go.send(());
        placed(&mut app);
        let st = app.session.doc().unwrap();
        let kinds: Vec<&str> = st.doc.layers[0]
            .children()
            .unwrap()
            .iter()
            .map(|n| match n.kind {
                vectorcraft_doc::NodeKind::Image(_) => "picture",
                vectorcraft_doc::NodeKind::Text(_) => "text",
                _ => "path",
            })
            .collect();
        let pasted = if text.is_some() { "text" } else { "path" };
        assert_eq!(kinds, ["path", "picture", pasted], "the second paste is above the picture");
        assert!(app.session.clipboard == second, "text: {}: what the second paste pasted stays on the internal clipboard", text.is_some());
    }
}

/// Paste in Front and Paste in Back put a bitmap decoded off the UI thread next to the objects
/// selected when the paste was given, as at once, when another object was selected meanwhile;
/// a second one given before the first is pasted goes next to the first, as at once.
#[test]
fn a_paste_in_front_read_off_the_ui_thread_keeps_its_place() {
    let bitmap = Some(Flavour { mime: PNG, data: picture(Png, 60, 40) });
    for id in ["edit.pasteInFront", "edit.pasteInBack"] {
        for twice in [false, true] {
            let (mut at_once, _) = pasting_app(false, bitmap.clone(), None, true);
            let (mut app, _) = pasting_app(true, bitmap.clone(), None, true);
            for app in [&mut at_once, &mut app] {
                let rect = |app: &mut VectorcraftApp, x: u32| {
                    app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone()
                };
                let (a, b, c) = (rect(app, 10), rect(app, 40), rect(app, 70));
                app.run("select.set", json!({"ids": [b]})).unwrap();
                crate::menus::invoke(app, id, json!({}));
                if twice {
                    crate::menus::invoke(app, id, json!({}));
                } else {
                    let other = if id.ends_with("Front") { a } else { c };
                    app.run("select.set", json!({"ids": [other]})).unwrap();
                }
                placed(app);
            }
            // Each object in paint order: `None` for a square, the paste order for a picture.
            let order = |app: &VectorcraftApp| {
                let st = app.session.doc().unwrap();
                let children = st.doc.layers[0].children().unwrap();
                let mut pictures: Vec<NodeId> =
                    children.iter().filter(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Image(_))).map(|n| n.id).collect();
                pictures.sort();
                children.iter().map(|n| pictures.iter().position(|p| *p == n.id)).collect::<Vec<_>>()
            };
            assert_eq!(order(&app), order(&at_once), "{id}, twice: {twice}");
        }
    }
}

/// A second Paste in Front given before the first is pasted goes next to the first one's
/// picture, also when another object was selected between the two pastes' ends, and a third
/// given after the first was pasted, while the second waits, goes next to the second's.
#[test]
fn a_second_paste_in_front_follows_the_first() {
    for third in [false, true] {
        let (mut app, _) = pasting_app(true, None, None, true);
        let (go, hold) = channel();
        let thread = Arc::new(Mutex::new(None));
        let bitmap = Some(Flavour { mime: PNG, data: picture(Png, 60, 40) });
        app.clipboard = Clipboard::new(OtherApps { bitmap, text: None, converts: true, fails: false, thread, holds: vec![None, Some(hold)] });
        let rect =
            |app: &mut VectorcraftApp, x: u32| app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
        let (a, b) = (rect(&mut app, 10), rect(&mut app, 40));
        app.run("select.set", json!({"ids": [b]})).unwrap();
        crate::menus::invoke(&mut app, "edit.pasteInFront", json!({}));
        crate::menus::invoke(&mut app, "edit.pasteInFront", json!({}));
        poll_read(&mut app);
        assert_eq!(app.places_pending().len(), 1, "the first paste ran");
        if third {
            crate::menus::invoke(&mut app, "edit.pasteInFront", json!({}));
        } else {
            app.run("select.set", json!({"ids": [a]})).unwrap();
        }
        let _ = go.send(());
        placed(&mut app);
        let st = app.session.doc().unwrap();
        let kinds: Vec<Option<NodeId>> =
            st.doc.layers[0].children().unwrap().iter().map(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)).then_some(n.id)).collect();
        let pictures: Vec<NodeId> = kinds.iter().flatten().copied().collect();
        assert!(pictures.len() == 2 + usize::from(third) && pictures.is_sorted(), "each picture is above the one before: {kinds:?}");
        assert_eq!(kinds.iter().position(Option::is_some), Some(2), "the pictures are above the square they were pasted on: {kinds:?}");
    }
}

/// A paste given beside the picture an independent paste left, while another paste waits, goes
/// beside that picture.
#[test]
fn a_paste_beside_a_finished_picture_does_not_follow_another_chain() {
    let (mut app, _) = pasting_app(true, None, None, true);
    let (go, hold) = channel();
    let bitmap = Some(Flavour { mime: PNG, data: picture(Png, 60, 40) });
    let clip = OtherApps { bitmap, text: None, converts: true, fails: false, thread: Arc::new(Mutex::new(None)), holds: vec![None, Some(hold)] };
    app.clipboard = Clipboard::new(clip);
    let rect =
        |app: &mut VectorcraftApp, x: u32| app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    let (x, y) = (rect(&mut app, 10), rect(&mut app, 40));
    app.run("select.set", json!({"ids": [x]})).unwrap();
    crate::menus::invoke(&mut app, "edit.pasteInFront", json!({}));
    app.run("select.set", json!({"ids": [y]})).unwrap();
    crate::menus::invoke(&mut app, "edit.pasteInFront", json!({}));
    poll_read(&mut app);
    assert_eq!(app.places_pending().len(), 1, "the first paste ran");
    // The first picture is selected.
    crate::menus::invoke(&mut app, "edit.pasteInFront", json!({}));
    let _ = go.send(());
    placed(&mut app);
    let st = app.session.doc().unwrap();
    let ids: Vec<Option<NodeId>> =
        st.doc.layers[0].children().unwrap().iter().map(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)).then_some(n.id)).collect();
    let last = ids.iter().flatten().max().copied();
    assert_eq!(ids.iter().position(|id| *id == last && last.is_some()), Some(2), "the third picture is above the first: {ids:?}");
}

/// Pastes that follow each other in one document follow each other there, also when a paste in
/// another document runs between them.
#[test]
fn pastes_in_two_documents_follow_their_own() {
    let (mut app, _) = pasting_app(true, None, None, true);
    let (go, hold) = channel();
    let bitmap = Some(Flavour { mime: PNG, data: picture(Png, 60, 40) });
    let clip = OtherApps { bitmap, text: None, converts: true, fails: false, thread: Arc::new(Mutex::new(None)), holds: vec![None, Some(hold)] };
    app.clipboard = Clipboard::new(clip);
    let rect =
        |app: &mut VectorcraftApp, x: u32| app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    let (_, b) = (rect(&mut app, 10), rect(&mut app, 40));
    app.run("select.set", json!({"ids": [b]})).unwrap();
    crate::menus::invoke(&mut app, "edit.pasteInFront", json!({}));
    crate::menus::invoke(&mut app, "edit.pasteInFront", json!({}));
    poll_read(&mut app);
    assert_eq!(app.places_pending().len(), 1, "the first paste ran");
    // A paste in another document, then one more in the first.
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let x = rect(&mut app, 10);
    app.run("select.set", json!({"ids": [x]})).unwrap();
    crate::menus::invoke(&mut app, "edit.pasteInFront", json!({}));
    app.session.set_active(0);
    app.sync_views();
    crate::menus::invoke(&mut app, "edit.pasteInFront", json!({}));
    let _ = go.send(());
    placed(&mut app);
    let st = &app.session.documents()[0];
    let kinds: Vec<Option<NodeId>> =
        st.doc.layers[0].children().unwrap().iter().map(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)).then_some(n.id)).collect();
    let pictures: Vec<NodeId> = kinds.iter().flatten().copied().collect();
    assert!(pictures.len() == 3 && pictures.is_sorted(), "each picture is above the one before: {kinds:?}");
    assert_eq!(kinds.iter().position(Option::is_some), Some(2), "the pictures are above the square they were pasted on: {kinds:?}");
}

/// In Draw Inside in an isolated path, a bitmap decoded off the UI thread is pasted inside the path,
/// whose new clipping group stays isolated, when the user went back to Draw Normal meanwhile.
#[test]
fn a_bitmap_pasted_inside_an_isolated_path_stays_isolated() {
    let (mut app, _) = pasting_app(true, Some(Flavour { mime: PNG, data: picture(Png, 60, 40) }), None, true);
    let path = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 200, "height": 200})).unwrap()["id"].clone();
    app.run("object.isolate", json!({"id": path})).unwrap();
    app.run("select.set", json!({"ids": [path]})).unwrap();
    app.run("view.drawMode", json!({"mode": "inside"})).unwrap();
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    app.run("view.drawMode", json!({"mode": "normal"})).unwrap();
    placed(&mut app);
    let st = app.session.doc().unwrap();
    let pasted = st.selection.objects[0];
    let group = st.doc.parent_of(pasted);
    assert!(
        group.is_some_and(|g| st.doc.node(g).is_some_and(|n| n.children().is_some_and(|c| c.iter().any(|n| n.id.0 == path.as_u64().unwrap())))),
        "pasted inside the path"
    );
    assert_eq!(st.isolation, group, "the clipping group is isolated");
    assert_eq!(app.session.draw_mode, vectorcraft_engine::DrawMode::Normal, "Draw Normal stays");
}

/// A bitmap decoded off the UI thread is pasted into the layer that was current when the paste
/// was given, and a layer made current meanwhile stays current.
#[test]
fn a_bitmap_read_off_the_ui_thread_is_pasted_into_its_layer() {
    let (mut app, _) = pasting_app(true, Some(Flavour { mime: PNG, data: picture(Png, 60, 40) }), None, true);
    let first = app.session.doc().unwrap().doc.layers[0].id;
    app.run("layer.new", json!({})).unwrap();
    let second = app.session.doc().unwrap().current_layer().unwrap();
    app.run("layer.setCurrent", json!({"id": first.0})).unwrap();
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    app.run("layer.setCurrent", json!({"id": second.0})).unwrap();
    placed(&mut app);
    let st = app.session.doc().unwrap();
    let pasted = st.selection.objects[0];
    assert_eq!(st.doc.layer_containing(pasted), Some(first), "pasted into the layer current at the paste");
    assert_eq!(st.current_layer(), Some(second), "the layer made current meanwhile stays current");
    // With nothing selected, a Paste in Front given in another layer while the first waits
    // goes into that layer.
    app.run("layer.setCurrent", json!({"id": first.0})).unwrap();
    app.run("select.none", json!({})).unwrap();
    crate::menus::invoke(&mut app, "edit.pasteInFront", json!({}));
    app.run("layer.setCurrent", json!({"id": second.0})).unwrap();
    app.run("select.none", json!({})).unwrap();
    crate::menus::invoke(&mut app, "edit.pasteInFront", json!({}));
    assert_eq!(app.places_pending().len(), 2);
    placed(&mut app);
    let st = app.session.doc().unwrap();
    let tops: Vec<_> = [first, second]
        .iter()
        .map(|l| st.doc.node(*l).and_then(|n| n.children()).and_then(|c| c.last()).map(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Image(_))))
        .collect();
    assert_eq!(tops, [Some(true), Some(true)], "each layer has a picture on top");
    // A group isolated while the paste waits keeps its isolation, and the paste goes into the
    // layer, where it was given.
    let squares: Vec<Value> =
        (0..2).map(|i| app.run("shape.rectangle", json!({"x": 10 + 30 * i, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone()).collect();
    app.run("select.set", json!({"ids": squares})).unwrap();
    let group = NodeId(app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap());
    app.run("select.none", json!({})).unwrap();
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    app.run("object.isolate", json!({"id": group.0})).unwrap();
    placed(&mut app);
    let st = app.session.doc().unwrap();
    let pasted = st.selection.objects[0];
    assert_eq!(st.doc.parent_of(pasted), Some(second), "pasted into the layer, not the group isolated meanwhile");
    assert_eq!(st.isolation, Some(group), "the group stays isolated");
    // An object selected in another layer while the paste waits makes that layer current, and
    // it stays current after the paste.
    app.run("object.exitIsolation", json!({})).unwrap();
    let in_second = app.run("shape.rectangle", json!({"x": 300, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("layer.setCurrent", json!({"id": first.0})).unwrap();
    let in_first = app.run("shape.rectangle", json!({"x": 300, "y": 100, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [in_first]})).unwrap();
    crate::menus::invoke(&mut app, "edit.pasteInFront", json!({}));
    app.run("select.set", json!({"ids": [in_second]})).unwrap();
    assert_eq!(app.session.doc().unwrap().current_layer(), Some(second));
    placed(&mut app);
    let st = app.session.doc().unwrap();
    assert_eq!(st.doc.layer_containing(st.selection.objects[0]), Some(first), "pasted next to the object selected at the paste");
    assert_eq!(st.current_layer(), Some(second), "the layer of the object selected meanwhile stays current");
}

/// An app placing off the UI thread with three layers, the bottom one current → the app, a TIFF
/// file to place and the layers from the bottom up.
fn three_layers(test: &str) -> (VectorcraftApp, String, [NodeId; 3]) {
    let mut app = app(true);
    let path = saved(test, "a.tif", &picture(Tiff, 60, 40));
    let first = app.session.doc().unwrap().doc.layers[0].id;
    app.run("layer.new", json!({})).unwrap();
    let second = app.session.doc().unwrap().current_layer().unwrap();
    app.run("layer.new", json!({})).unwrap();
    let third = app.session.doc().unwrap().current_layer().unwrap();
    app.run("layer.setCurrent", json!({"id": first.0})).unwrap();
    (app, path, [first, second, third])
}

/// A file read off the UI thread after the Place dialog's OK is placed into the layer that was
/// current at the OK, and a layer made current while it is read stays current.
#[test]
fn a_file_read_off_the_ui_thread_is_placed_into_its_layer() {
    let (mut app, a, [first, second, _]) = three_layers("into-its-layer");
    app.run("file.place", json!({"paths": [a]})).unwrap();
    ok_place(&mut app);
    assert!(!app.places_pending().is_empty(), "read off the UI thread");
    app.run("layer.setCurrent", json!({"id": second.0})).unwrap();
    placed(&mut app);
    let st = app.session.doc().unwrap();
    assert_eq!(st.doc.layer_containing(st.selection.objects[0]), Some(first), "placed into the layer current at the OK");
    assert_eq!(st.current_layer(), Some(second), "the layer made current meanwhile stays current");
}

/// A file dropped on the canvas goes into the layer current at the drop, not into a group in
/// another layer isolated while the file is read, and the group stays isolated.
#[test]
fn a_dropped_file_is_placed_into_the_layer_current_at_the_drop() {
    let (mut app, a, [first, second, _]) = three_layers("drop-into-its-layer");
    app.run("layer.setCurrent", json!({"id": second.0})).unwrap();
    let squares: Vec<Value> =
        (0..2).map(|i| app.run("shape.rectangle", json!({"x": 10 + 30 * i, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone()).collect();
    app.run("select.set", json!({"ids": squares})).unwrap();
    let group = NodeId(app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap());
    app.run("select.none", json!({})).unwrap();
    app.run("layer.setCurrent", json!({"id": first.0})).unwrap();
    let doc = app.session.doc().unwrap().uid;
    let drop = DropTarget::Place(DropAt { doc, reverts: 0, at: craft_geom::Point::new(200.0, 150.0), embed: false });
    crate::place::drop_files(&mut app, vec![(drop, ("a.tif".into(), Some(a), vec![]))]);
    app.run("object.isolate", json!({"id": group.0})).unwrap();
    placed(&mut app);
    let st = app.session.doc().unwrap();
    assert_eq!(st.doc.parent_of(st.selection.objects[0]), Some(first), "placed into the layer current at the drop");
    assert_eq!(st.isolation, Some(group), "the group stays isolated");
}

/// An object selected in another layer while a placed file is read makes that layer current, and
/// it stays current after the file is placed into the layer current at the OK.
#[test]
fn a_file_placed_while_an_object_in_another_layer_is_selected_keeps_its_layer() {
    let (mut app, a, [first, second, _]) = three_layers("select-meanwhile");
    app.run("layer.setCurrent", json!({"id": second.0})).unwrap();
    let square = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("layer.setCurrent", json!({"id": first.0})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("file.place", json!({"paths": [a]})).unwrap();
    ok_place(&mut app);
    app.run("select.set", json!({"ids": [square]})).unwrap();
    assert_eq!(app.session.doc().unwrap().current_layer(), Some(second));
    placed(&mut app);
    let st = app.session.doc().unwrap();
    assert_eq!(st.doc.layer_containing(st.selection.objects[0]), Some(first), "placed into the layer current at the OK");
    assert_eq!(st.current_layer(), Some(second), "the layer of the object selected meanwhile stays current");
}

/// Replace swaps the object selected at the OK in its own layer, and a layer made current while the
/// file is read stays current after Replace selects that object again.
#[test]
fn a_replace_read_off_the_ui_thread_keeps_the_layer_made_current_meanwhile() {
    let (mut app, a, [first, second, _]) = three_layers("replace-meanwhile");
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    crate::place::run_for_user(&mut app, &json!({"path": a, "replace": true})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("layer.setCurrent", json!({"id": second.0})).unwrap();
    placed(&mut app);
    let st = app.session.doc().unwrap();
    let image = st.selection.objects[0];
    assert!(matches!(st.doc.node(image).map(|n| &n.kind), Some(vectorcraft_doc::NodeKind::Image(_))), "{}", app.ui.status);
    assert_eq!(st.doc.layer_containing(image), Some(first), "the image takes the replaced object's place");
    assert_eq!(st.current_layer(), Some(second), "the layer made current meanwhile stays current");
}

/// A file whose layer is deleted or locked while it is read goes where new art goes now: into the
/// layer current then, not into the topmost layer.
#[test]
fn a_file_whose_layer_is_deleted_or_locked_meanwhile_goes_into_the_current_layer() {
    let mut found = vec![];
    let mut wanted = vec![];
    for change in ["delete", "lock", "hide"] {
        let (mut app, a, [first, second, _]) = three_layers(&format!("layer-{change}"));
        app.run("file.place", json!({"paths": [a]})).unwrap();
        ok_place(&mut app);
        match change {
            "delete" => app.run("layer.delete", json!({"ids": [first.0]})).unwrap(),
            "lock" => app.run("layer.setProps", json!({"ids": [first.0], "locked": true})).unwrap(),
            _ => app.run("layer.setProps", json!({"ids": [first.0], "visible": false})).unwrap(),
        };
        app.run("layer.setCurrent", json!({"id": second.0})).unwrap();
        placed(&mut app);
        let st = app.session.doc().unwrap();
        let image = st.selection.objects.first().copied();
        found.push((change, image.and_then(|i| st.doc.layer_containing(i)), st.current_layer()));
        wanted.push((change, Some(second), Some(second)));
    }
    assert_eq!(found, wanted, "placed into the current layer, which stays current");
}

/// Place does not draw inside an object: with Draw Inside on for an object in another layer, a file
/// whose layer is locked while it is read goes into the layer current then.
#[test]
fn a_file_placed_with_draw_inside_on_follows_its_layer() {
    let (mut app, a, [first, second, _]) = three_layers("draw-inside");
    app.run("layer.setCurrent", json!({"id": second.0})).unwrap();
    let inside = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 200, "height": 200})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [inside]})).unwrap();
    app.run("view.drawMode", json!({"mode": "inside"})).unwrap();
    app.run("layer.setCurrent", json!({"id": first.0})).unwrap();
    app.run("select.none", json!({})).unwrap();
    assert_eq!(app.session.draw_inside.map(|t| t.0), inside.as_u64());
    app.run("file.place", json!({"paths": [a]})).unwrap();
    ok_place(&mut app);
    app.run("layer.setProps", json!({"ids": [first.0], "locked": true})).unwrap();
    app.run("layer.setCurrent", json!({"id": second.0})).unwrap();
    placed(&mut app);
    let st = app.session.doc().unwrap();
    assert_eq!(st.selection.objects.first().and_then(|i| st.doc.layer_containing(*i)), Some(second), "placed into the current layer");
}

/// A bitmap pasted from another app whose layer is deleted, locked or hidden while it is decoded
/// goes into the layer current then, not into the topmost layer.
#[test]
fn a_bitmap_whose_layer_is_deleted_or_locked_meanwhile_is_pasted_into_the_current_layer() {
    let mut found = vec![];
    let mut wanted = vec![];
    for change in ["delete", "lock", "hide"] {
        let (mut app, _) = pasting_app(true, Some(Flavour { mime: PNG, data: picture(Png, 60, 40) }), None, true);
        let first = app.session.doc().unwrap().doc.layers[0].id;
        app.run("layer.new", json!({})).unwrap();
        let second = app.session.doc().unwrap().current_layer().unwrap();
        app.run("layer.new", json!({})).unwrap();
        app.run("layer.setCurrent", json!({"id": first.0})).unwrap();
        crate::menus::invoke(&mut app, "edit.paste", json!({}));
        match change {
            "delete" => app.run("layer.delete", json!({"ids": [first.0]})).unwrap(),
            "lock" => app.run("layer.setProps", json!({"ids": [first.0], "locked": true})).unwrap(),
            _ => app.run("layer.setProps", json!({"ids": [first.0], "visible": false})).unwrap(),
        };
        app.run("layer.setCurrent", json!({"id": second.0})).unwrap();
        placed(&mut app);
        let st = app.session.doc().unwrap();
        found.push((change, st.selection.objects.first().and_then(|i| st.doc.layer_containing(*i))));
        wanted.push((change, Some(second)));
    }
    assert_eq!(found, wanted, "pasted into the current layer");
}

/// A click and a drag of the place cursor read their files off the UI thread, and place them as
/// a click and a drag place them when they are read at once.
#[test]
fn the_place_cursors_clicks_read_their_files_off_the_ui_thread() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let paths = [saved("cursor", "a.tif", &picture(Tiff, 60, 40)), saved("cursor", "b.bmp", &picture(Bmp, 60, 40))];
    let view = vectorcraft_engine::ViewInfo::default();
    let press = |app: &mut VectorcraftApp, from: (f64, f64), to: (f64, f64)| {
        for (kind, (x, y)) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
            crate::canvas::dispatch(app, &PointerEvent::new(kind, x, y), view);
        }
    };
    let (mut at_once, mut app) = (app(false), app(true));
    for app in [&mut at_once, &mut app] {
        app.run("file.place.queue", json!({"paths": paths})).unwrap();
        press(app, (10.0, 10.0), (10.0, 10.0));
    }
    assert_eq!(names(&at_once), ["a.tif"]);
    assert!(names(&app).is_empty() && app.places_pending().len() == 1, "nothing is placed until the file is read");
    assert_eq!(app.ui.status, "Placing a.tif…");
    placed(&mut app);
    assert!(state(&app) == state(&at_once), "the click places as at once");
    // A drag places the last file at the dragged size, and the previous tool comes back.
    for app in [&mut at_once, &mut app] {
        press(app, (100.0, 100.0), (180.0, 110.0));
    }
    placed(&mut app);
    assert!(links_keep_times(&at_once), "the links' times do not depend on when the files are read");
    assert!(state(&app) == state(&at_once), "the drag places as at once");
    assert_eq!(names(&app), ["a.tif", "b.bmp"]);
    assert_eq!(app.session.tool_id(), at_once.session.tool_id());
}

/// Several files dropped together are placed in the order they were dropped, a large one first
/// included, as when they are read at once.
#[test]
fn files_dropped_together_are_placed_in_the_order_dropped() {
    let large = saved("order", "large.tif", &picture(Tiff, 1500, 1500));
    let small = [saved("order", "small1.png", &picture(Png, 8, 8)), saved("order", "small2.png", &picture(Png, 8, 8))];
    let mut app = app(true);
    let doc = app.session.doc().unwrap().uid;
    let drop = DropTarget::Place(DropAt { doc, reverts: 0, at: craft_geom::Point::new(200.0, 150.0), embed: false });
    let files = [&large, &small[0], &small[1]].map(|p| (drop, (vectorcraft_engine::cmd::fileio::file_name(p), Some(p.clone()), vec![])));
    crate::place::drop_files(&mut app, files.into());
    assert_eq!(app.places_pending().len(), 3);
    placed(&mut app);
    assert_eq!(names(&app), ["large.tif", "small1.png", "small2.png"]);
}

/// A PNG read off the UI thread is decoded there once: its pixels are in the image store the
/// renderers share before the canvas draws it, and the canvas's first frame with it decodes
/// nothing on the UI thread.
#[test]
fn a_placed_image_is_drawn_without_decoding_it_on_the_ui_thread() {
    // The image has pixels no other test uses, since every test shares the image store.
    let noise = image::RgbImage::from_fn(2000, 2000, |x, y| image::Rgb([(x % 251) as u8, (y % 241) as u8, ((x + y) % 239) as u8]));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = noise.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let path = saved("seeded", "photo.png", &png);
    let mut app = app(true);
    start(&mut app, &json!({"path": path}), false).unwrap();
    placed(&mut app);
    assert_eq!(names(&app), ["photo.png"]);
    let st = app.session.doc().unwrap();
    let blob = st.doc.images.values().next().unwrap().clone();
    assert!(vectorcraft_render::image_cached(&blob), "kept before the canvas draws it");
    let decodes = vectorcraft_render::image_decodes();
    let ctx = crate::testing::ui_context();
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))), ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| crate::canvas::show(&mut app, ui));
    out.textures_delta.clear();
    assert!(app.canvas_view().is_some(), "the canvas drew a frame");
    assert_eq!(vectorcraft_render::image_decodes(), decodes, "no decode on the UI thread");
}

/// A file that can't be read shows the message it shows when read at once, dropped or placed
/// from the dialog, and nothing is placed: a PNG cut to half its length, whose header reads but
/// whose pixels don't, too.
#[test]
fn a_file_that_cant_be_read_off_the_ui_thread_reports_as_at_once() {
    let gone = saved("unread", "gone.tif", b"");
    std::fs::remove_file(&gone).unwrap();
    let unknown = saved("unread", "notes.xyz", b"hello");
    let noise = image::RgbImage::from_fn(600, 300, |x, y| {
        let v = x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503).rotate_left(13);
        image::Rgb([v as u8, (v >> 8) as u8, (v >> 16) as u8])
    });
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = noise.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    png.truncate(png.len() / 2);
    let cut = saved("unread", "cut.png", &png);
    for path in [gone, unknown, cut] {
        let p = json!({"path": path});
        let mut at_once = app(false);
        crate::place::run_for_user(&mut at_once, &p).unwrap_err();
        let mut app = app(true);
        let before = state(&app);
        crate::place::run_for_user(&mut app, &p).unwrap();
        placed(&mut app);
        assert_eq!(app.ui.status, at_once.ui.status);
        assert!(state(&app) == before, "{path}: nothing placed");
        // Dropped on the canvas.
        let name = vectorcraft_engine::cmd::fileio::file_name(&path);
        for app in [&mut at_once, &mut app] {
            let doc = app.session.doc().unwrap().uid;
            let drop = DropTarget::Place(DropAt { doc, reverts: 0, at: craft_geom::Point::new(100.0, 100.0), embed: false });
            crate::place::drop_files(app, vec![(drop, (name.clone(), Some(path.clone()), vec![]))]);
            placed(app);
        }
        assert_eq!(app.ui.status, at_once.ui.status);
        assert!(app.ui.status.starts_with(&format!("Couldn't place {name}: ")), "{}", app.ui.status);
    }
}

/// A file whose document closed before it was read is not placed, and the status bar says why.
#[test]
fn a_file_whose_document_closed_meanwhile_is_not_placed() {
    let path = saved("closed", "photo.tif", &picture(Tiff, 60, 40));
    for dropped in [false, true] {
        let mut app = app(true);
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        start(&mut app, &json!({"path": path}), dropped).unwrap();
        app.session.execute("file.close", &json!({})).unwrap();
        let left = state(&app);
        placed(&mut app);
        let why = if dropped { "dropped on" } else { "placed in" };
        assert_eq!(app.ui.status, format!("Couldn't place photo.tif: the document it was {why} was closed"));
        assert!(state(&app) == left, "the other document is unchanged");
    }
}

/// A file read for Place, for the place cursor or dropped on the canvas is not placed when File ›
/// Revert threw away the content of its document before it was read: the reverted document, its
/// undo steps and the tool stay as they are, and the status bar says why. A file read after the
/// Revert is placed.
#[test]
fn a_file_whose_document_was_reverted_meanwhile_is_not_placed() {
    let tif = saved("reverted", "photo.tif", &picture(Tiff, 60, 40));
    for kind in ["place", "drop", "queue"] {
        let (mut app, _) = saved_and_changed(app(true), &format!("reverted-{kind}"));
        let read = |app: &mut VectorcraftApp| match kind {
            "queue" => start_queue(app, &json!({"paths": [tif]}), false),
            _ => start(app, &json!({"path": tif}), kind == "drop"),
        };
        read(&mut app).unwrap();
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let reverted = state(&app);
        placed(&mut app);
        let why = if kind == "drop" { "dropped on" } else { "placed in" };
        assert_eq!(app.ui.status, format!("Couldn't place photo.tif: the document it was {why} was reverted"), "{kind}");
        assert!(state(&app) == reverted, "{kind}: nothing is placed");
        assert_ne!(app.session.tool_id(), "place", "{kind}: the place cursor is not loaded");
        read(&mut app).unwrap();
        placed(&mut app);
        if kind == "queue" {
            assert_eq!((app.session.tool_id(), app.session.tool_options()["count"].as_u64()), ("place", Some(1)));
        } else {
            assert_eq!(names(&app), ["photo.tif"], "{kind}: a file read after the Revert is placed");
        }
    }
}

/// A Revert that fails, or that a batch rolls back, leaves a file being read for its document to
/// be placed, and a Revert of one document leaves the files read for another to be placed.
#[test]
fn a_file_is_placed_after_a_revert_that_failed_or_of_another_document() {
    let tif = saved("revert-failed", "photo.tif", &picture(Tiff, 60, 40));
    let (mut first, path) = saved_and_changed(app(true), "revert-failed");
    start(&mut first, &json!({"path": tif}), false).unwrap();
    let revert = json!({"command": "file.revert", "params": {"confirmed": true}});
    let failing = json!({"command": "select.set", "params": {"ids": [999999]}});
    assert!(first.run("command.batch", json!({"commands": [revert, failing]})).is_err(), "the batch is rolled back");
    std::fs::remove_file(&path).unwrap();
    assert!(first.run("file.revert", json!({"confirmed": true})).is_err(), "the saved file is gone");
    placed(&mut first);
    assert_eq!(names(&first), ["photo.tif"]);
    let (mut second, _) = saved_and_changed(app(true), "revert-other");
    second.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    start(&mut second, &json!({"path": tif}), false).unwrap();
    second.session.set_active(0);
    second.sync_views();
    second.run("file.revert", json!({"confirmed": true})).unwrap();
    placed(&mut second);
    assert_eq!(second.session.active_index(), Some(1));
    assert_eq!(names(&second), ["photo.tif"], "the other document's file is placed");
}

/// Files dropped on a canvas that arrive after File › Revert threw away the content of their
/// document (the web reads dropped files asynchronously) are not placed.
#[test]
fn files_dropped_on_a_document_reverted_before_they_arrive_are_not_placed() {
    let tif = saved("revert-drop", "photo.tif", &picture(Tiff, 60, 40));
    let (mut app, _) = saved_and_changed(app(true), "revert-drop");
    let (doc, reverts) = app.session.doc().map(|st| (st.uid, st.reverts)).unwrap();
    let drop = DropTarget::Place(DropAt { doc, reverts, at: craft_geom::Point::new(100.0, 100.0), embed: false });
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let reverted = state(&app);
    crate::place::drop_files(&mut app, vec![(drop, ("photo.tif".into(), Some(tif), vec![]))]);
    placed(&mut app);
    assert_eq!(app.ui.status, "Couldn't place photo.tif: the document it was dropped on was reverted");
    assert!(state(&app) == reverted, "nothing is placed");
}

/// Replace swaps the object selected when Place started; when that object was deleted before the
/// file was read, nothing is placed and the status bar says why.
#[test]
fn a_replace_whose_object_was_deleted_meanwhile_places_nothing() {
    let path = saved("replace", "photo.tif", &picture(Tiff, 60, 40));
    let mut app = app(true);
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    crate::place::run_for_user(&mut app, &json!({"path": path, "replace": true})).unwrap();
    app.run("edit.clear", json!({})).unwrap();
    let cleared = state(&app);
    placed(&mut app);
    assert!(app.ui.status.contains("the object to replace was changed or deleted"), "{}", app.ui.status);
    assert!(state(&app) == cleared, "nothing placed");
}

/// A Replace started while a Shape Builder merge is computed on another thread swaps the object
/// as the merge leaves it: the merge is applied first.
#[test]
fn a_replace_during_a_merge_on_another_thread_swaps_the_merged_object() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind};
    let path = saved("replace-merge", "photo.tif", &picture(Tiff, 60, 40));
    let mut app = app(true);
    for k in 0..40 {
        app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap();
    }
    app.run("select.all", json!({})).unwrap();
    app.run("object.group", json!({})).unwrap();
    app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
    let view = app.view_info();
    let at = |kind, x| PointerEvent { kind, pos: craft_geom::Point::new(x, 10.0), mods: Mods::default(), pressure: 1.0, backquote: false, pen: None };
    crate::canvas::dispatch(&mut app, &at(PointerKind::Move, 5.0), view);
    app.session.tool_poll(view, true).unwrap();
    // A drag across the row merges every square into one object, the one Replace swaps.
    for (kind, x) in [(PointerKind::Down, 5.0), (PointerKind::Drag, 200.0), (PointerKind::Drag, 405.0), (PointerKind::Up, 405.0)] {
        crate::canvas::dispatch(&mut app, &at(kind, x), view);
    }
    assert!(app.session.tool_editing());
    start(&mut app, &json!({"path": path, "replace": true}), false).unwrap();
    assert!(!app.session.tool_editing(), "the merge is applied first");
    placed(&mut app);
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
    let mut placed_names = vec![];
    app.session.doc().unwrap().doc.walk(|n| placed_names.extend(n.name.clone()));
    assert!(placed_names.iter().any(|n| n == "photo.tif"), "the merged art is replaced: {placed_names:?}");
    let labels: Vec<String> = app.session.doc().unwrap().history.undo.iter().rev().take(2).map(|e| e.label.clone()).collect();
    assert_eq!(labels.last().map(String::as_str), Some("Shape Builder"), "{labels:?}");
}

/// A file read while a dialog is open waits for the dialog to close, as a document that opens
/// does (#1694): the dialog's OK acts on the active document.
#[test]
fn a_file_read_while_a_dialog_is_open_waits_for_it_to_close() {
    let path = saved("dialog", "photo.tif", &picture(Tiff, 60, 40));
    let mut app = app(true);
    start(&mut app, &json!({"path": path}), false).unwrap();
    let question = crate::tests::picks::show_question(&mut app);
    poll_read(&mut app);
    assert!(names(&app).is_empty() && app.places_pending().len() == 1, "the file waits for the dialog");
    assert!(status_text(&mut app).contains("Placing photo.tif…"), "a decoded file keeps its Place label");
    crate::tests::picks::close_shown(&mut app, question);
    placed(&mut app);
    assert_eq!(names(&app), ["photo.tif"]);
}

/// A file read while an object is being dragged, in its document or in another one, waits for
/// the drag to end: the drag is not canceled, and the placed art stays.
#[test]
fn a_file_read_during_a_drag_waits_for_it_to_end() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let path = saved("drag", "photo.tif", &picture(Tiff, 60, 40));
    for other_document in [false, true] {
        let mut app = app(true);
        start(&mut app, &json!({"path": path, "at": [300, 200]}), false).unwrap();
        if other_document {
            app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        }
        let square = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let dragged = app.session.active_index();
        app.select_tool("selection");
        let view = vectorcraft_engine::ViewInfo::default();
        for (kind, x) in [(PointerKind::Down, 20.0), (PointerKind::Drag, 40.0), (PointerKind::Drag, 60.0)] {
            app.session.pointer(&PointerEvent::new(kind, x, 20.0), view).unwrap();
        }
        assert!(app.session.in_interaction());
        poll_read(&mut app);
        assert!(app.places_pending().len() == 1 && app.session.in_interaction(), "other document: {other_document}");
        // The drag moves on before it ends.
        for kind in [PointerKind::Drag, PointerKind::Up] {
            app.session.pointer(&PointerEvent::new(kind, 60.0, 20.0), view).unwrap();
        }
        placed(&mut app);
        let moved = app.session.documents()[dragged.unwrap()].doc.node(NodeId(square)).and_then(|n| n.geometric_bounds());
        assert_eq!(moved.map(|b| (b.x0, b.y0)), Some((50.0, 10.0)), "other document: {other_document}");
        assert_eq!(names(&app), ["photo.tif"], "other document: {other_document}");
    }
}

/// A file read for one document while the place cursor is dragged in another waits for the drag
/// to end, which the place cursor keeps to itself: the drag still places its file.
#[test]
fn a_file_read_during_a_place_cursor_drag_waits_for_it_to_end() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let path = saved("cursor-drag", "photo.tif", &picture(Tiff, 60, 40));
    let cursor = [saved("cursor-drag", "a.png", &picture(Png, 8, 8)), saved("cursor-drag", "b.png", &picture(Png, 8, 8))];
    let mut app = app(true);
    start(&mut app, &json!({"path": path, "at": [300, 200]}), false).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("file.place.queue", json!({"paths": cursor})).unwrap();
    let view = vectorcraft_engine::ViewInfo::default();
    for (kind, x) in [(PointerKind::Down, 20.0), (PointerKind::Drag, 60.0)] {
        crate::canvas::dispatch(&mut app, &PointerEvent::new(kind, x, 20.0), view);
    }
    assert!(app.session.tool_busy() && !app.session.in_interaction());
    poll_read(&mut app);
    assert!(app.places_pending().len() == 1 && app.session.tool_busy(), "the file waits for the drag");
    crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::Up, 60.0, 20.0), view);
    placed(&mut app);
    let placed_in = |i: usize| -> Vec<(String, Option<craft_geom::Rect>)> {
        let st = &app.session.documents()[i];
        st.doc
            .layers
            .iter()
            .flat_map(|l| l.children().into_iter().flatten())
            .map(|n| (n.name.clone().unwrap_or_default(), n.geometric_bounds()))
            .collect()
    };
    assert_eq!(placed_in(0).iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["photo.tif"]);
    assert_eq!(placed_in(1), [("a.png".to_string(), Some(craft_geom::Rect::new(20.0, 20.0, 60.0, 60.0)))], "the drag placed its file");
}

/// A file read while a tool waits between its clicks (the Dimension tool after its first point),
/// in the file's document or in another one, is placed without waiting for the next click. In
/// the same document the tool keeps its point; in another one it starts afresh, as when the user
/// switches documents.
#[test]
fn a_file_read_between_a_tools_clicks_is_placed() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let path = saved("clicks", "photo.tif", &picture(Tiff, 60, 40));
    for other_document in [false, true] {
        let mut app = app(true);
        start(&mut app, &json!({"path": path, "at": [300, 200]}), false).unwrap();
        if other_document {
            app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        }
        app.select_tool("dimension");
        let view = vectorcraft_engine::ViewInfo::default();
        for kind in [PointerKind::Down, PointerKind::Up] {
            crate::canvas::dispatch(&mut app, &PointerEvent::new(kind, 20.0, 20.0), view);
        }
        assert!(app.session.tool_busy() && !app.session.in_interaction(), "other document: {other_document}");
        placed(&mut app);
        assert_eq!(names(&app), ["photo.tif"], "other document: {other_document}");
        assert_eq!(app.session.tool_busy(), !other_document, "other document: {other_document}");
    }
}

/// A DXF placed within automation roots is read again within them when it is placed against an
/// artboard that changed meanwhile: a path redirected outside the roots after the read is refused.
#[cfg(unix)]
#[test]
fn a_file_read_again_when_placed_stays_within_the_roots_it_was_read_in() {
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    src.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 20, "height": 10})).unwrap();
    let v = src.execute("document.serialize", &json!({"format": "dxf"})).unwrap();
    let dxf = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    let base = std::env::temp_dir().join(format!("vc-placing-reread-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for d in ["in", "out"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
        std::fs::write(base.join(d).join("real.dxf"), &dxf).unwrap();
    }
    let link = base.join("in").join("plan.dxf");
    std::os::unix::fs::symlink(base.join("in").join("real.dxf"), &link).unwrap();
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&base.join("in")], &[]).unwrap().unwrap();
    let mut app = app(true);
    let p = json!({"path": link.to_string_lossy(), "dxf": {"fit": true}, "at": [100, 150]});
    vectorcraft_engine::file_access::confine(Some(&roots), || start(&mut app, &p, false)).unwrap();
    wait(&mut app);
    // Read; now the path leads outside the roots and the artboard under `at` changes.
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(base.join("out").join("real.dxf"), &link).unwrap();
    app.run("artboard.setProps", json!({"index": 0, "width": 200})).unwrap();
    placed(&mut app);
    assert_eq!(app.session.doc().unwrap().doc.layers.iter().flat_map(|l| l.children().into_iter().flatten()).count(), 0, "nothing placed");
    assert!(app.ui.status.contains("outside the read root"), "{}", app.ui.status);
    let _ = std::fs::remove_dir_all(base);
}

/// A press the canvas gave the tool is kept while a pointer button is down, also one the framework holds no gesture
/// for: here the secondary button.
#[test]
fn a_press_is_kept_while_a_pointer_button_is_down() {
    let mut app = paste_during_a_press();
    app.canvas.grab = Some(craft_geom::Point::new(350.0, 250.0));
    let at = app.canvas_view().unwrap().to_screen(craft_geom::Point::new(100.0, 100.0));
    let secondary = egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed: true, modifiers: Default::default() };
    canvas_frame(&mut app, vec![egui::Event::PointerMoved(at), secondary]);
    canvas_frame(&mut app, vec![]);
    assert!(app.canvas.grab.is_some() && app.session.pointer_held(), "the press stays the tool's while a button is down");
    poll_read(&mut app);
    assert_eq!(app.places_pending().len(), 1, "the paste waits");
}

/// A press delivered outside the canvas is not the canvas's to drop.
#[test]
fn a_press_not_owned_by_the_canvas_is_kept() {
    let mut app = paste_during_a_press();
    assert!(app.canvas.grab.is_none());
    canvas_frame(&mut app, vec![]);
    poll_read(&mut app);
    assert!(app.session.pointer_held() && app.session.tool_busy(), "the press stays held");
    assert_eq!(app.places_pending().len(), 1, "the paste still waits for its press");
}

/// A paste whose bitmap could not be decoded, or whose copy could not be read at all, keeps "Pasting…" while a press is
/// held, not the line that says it will be pasted, and reports the failure once the press ends, with nothing pasted.
#[test]
fn a_failed_paste_read_during_a_press_does_not_say_it_will_paste() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let not_a_picture = Flavour { mime: PNG, data: b"not a picture".to_vec() };
    // Bytes that do not decode, and a copy the host can't convert.
    for (bitmap, converts, fails) in [(Some(not_a_picture), false, false), (None, true, true)] {
        let (mut app, _) = pasting_app(true, bitmap.clone(), None, converts);
        app.clipboard = Clipboard::new(OtherApps { bitmap, text: None, converts, fails, thread: Arc::new(Mutex::new(None)), holds: vec![] });
        app.select_tool("selection");
        let view = app.view_info();
        for (kind, x, y) in [(PointerKind::Down, 350.0, 250.0), (PointerKind::Drag, 380.0, 270.0)] {
            crate::canvas::dispatch(&mut app, &PointerEvent::new(kind, x, y), view);
        }
        let before = state(&app);
        crate::menus::invoke(&mut app, "edit.paste", json!({}));
        poll_read(&mut app);
        assert_eq!(app.places_pending().len(), 1, "fails: {fails}: the paste waits for the press");
        assert_eq!(app.ui.status, "Pasting…", "fails: {fails}");
        assert!(status_text(&mut app).contains("Pasting…"), "a failed decode keeps the reading label");
        crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::Up, 380.0, 270.0), view);
        poll(&mut app);
        assert!(app.places_pending().is_empty());
        assert!(app.ui.status.starts_with("Couldn't paste from the clipboard: "), "fails: {fails}: {}", app.ui.status);
        let after = state(&app);
        assert!(after.0 == before.0 && after.2 == before.2, "fails: {fails}: nothing is pasted and no undo step is recorded");
    }
}

/// A picture dropped while a panel shows in its icon column's flyout is placed while the flyout stays open: the flyout
/// asks nothing, so the read does not wait for it to close and the status bar does not stay at "Placing" (#10738).
#[test]
fn a_file_dropped_while_a_panel_shows_in_its_flyout_is_placed() {
    let mut app = app(true);
    let ctx = app.ui_ctx().clone().expect("a window");
    let mut time = 0.0;
    let mut frame = move |app: &mut VectorcraftApp| {
        time += 0.05;
        crate::testing::app_frame(app, &ctx, egui::RawInput { time: Some(time), ..Default::default() });
    };
    frame(&mut app);
    app.run("window.panel.dock", json!({"panel": "imageTrace", "onto": "gradient"})).unwrap();
    for _ in 0..3 {
        frame(&mut app);
    }
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the panel shows in its icon column's flyout");
    let undo = app.session.doc().unwrap().history.undo.len();
    let p = json!({"path": saved("flyout", "photo.png", &picture(Png, 30, 20)), "at": [200, 150]});
    start(&mut app, &p, true).unwrap();
    wait(&mut app);
    frame(&mut app);
    assert!(app.places_pending().is_empty(), "the file was placed");
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    assert!(!app.ui.status.starts_with("Placing"), "{}", app.ui.status);
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the flyout stays open");
}
