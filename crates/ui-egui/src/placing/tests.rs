use std::sync::{Arc, Mutex};

use craft::platform::clipboard::{Clipboard, ClipboardBackend, ClipboardError, ClipboardImage, EventClipboard, Flavor, TryLaterRead};
use craft_image_codecs::Format::{Bmp, Png, Tiff};
use vectorcraft_doc::{Document, NodeId};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::clipboard::{BITMAP, Flavour, PNG, TEXT};

use super::*;
use crate::Services;
use crate::place::{DropAt, DropTarget};
use crate::tests::picks::{answer_dialog, cancel_dialog, open_dialogs};

/// An app reading files from disk, with a 400 × 300 pt document, that reads the files the user
/// places off the UI thread when `background`.
fn app(background: bool) -> VectorcraftApp {
    let services = Services { read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.placing.off_the_ui_thread = background;
    crate::tests_background::threaded(&mut app);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app
}

/// `bytes` written to a fresh file named `name` in a folder of `test`'s own → its path. The file
/// has an old modification time ([`crate::tests_folder::settle`]), so each link to it keeps the
/// same time however long after the write it is read.
fn saved(test: &str, name: &str, bytes: &[u8]) -> String {
    let dir = std::env::temp_dir().join(format!("vc-placing-{test}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    crate::tests_folder::settle(&path);
    path.to_string_lossy().into_owned()
}

/// Whether the active document has links and each one keeps its file's modification time.
fn links_keep_times(app: &VectorcraftApp) -> bool {
    let times = crate::tests_folder::link_times(&app.session.doc().unwrap().doc);
    !times.is_empty() && times.iter().all(Option::is_some)
}

/// A `w` × `h` picture of one color in `format`.
fn picture(format: craft_image_codecs::Format, w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbImage::from_pixel(w, h, image::Rgb([200, 40, 40]))).into();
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
        craft_image_codecs::encode(&__cimg, format, &craft_image_codecs::EncodeOptions::default()).map(|__b| out.extend_from_slice(&__b))
    }
    .unwrap();
    out
}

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

/// Waits for each file read for Place in turn and polls once it is read, until every one has been
/// placed.
fn placed(app: &mut VectorcraftApp) {
    while !app.placing.pending.is_empty() {
        let waiting = app.placing.pending.len();
        wait(app);
        poll(app);
        assert!(app.placing.pending.len() < waiting, "the file that was read is placed");
    }
}

/// Waits until the read that was started has finished on its job (the held reader was let go).
fn read_finished(app: &VectorcraftApp) {
    app.placing.reading.wait_ended(&app.placing.lane);
}

/// A wait for a Place read to end, when no read was started, fails at once instead of waiting.
#[test]
fn a_wait_for_a_read_that_never_started_fails_at_once() {
    let app = app(true);
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read_finished(&app)));
    let text = failed.err().and_then(|p| p.downcast_ref::<&str>().map(|m| (*m).to_string())).unwrap_or_default();
    assert!(text.contains("the Place worker stopped before a read completed"), "the wait fails at once: {text:?}");
}

/// Waits until the first file read for Place has been read, then polls once.
fn poll_read(app: &mut VectorcraftApp) {
    wait(app);
    poll(app);
}

/// What a place changes: the active document (without the second it was made in), its
/// selection, its undo steps and the last journal entry.
fn state(app: &VectorcraftApp) -> (Document, Vec<NodeId>, usize, Option<(String, Value)>) {
    let st = app.session.doc().unwrap();
    let mut doc = (*st.doc).clone();
    doc.metadata.created = None;
    (doc, st.selection.objects.clone(), st.history.undo.len(), app.session.journal.last().cloned())
}

/// The key of the top dialog the window has open.
fn top_dialog(app: &VectorcraftApp) -> Option<String> {
    open_dialogs(app).last().and_then(|d| d.key.clone())
}

/// Whether the Swatch Conflict question is the top dialog.
fn swatches_asked(app: &VectorcraftApp) -> bool {
    top_dialog(app).as_deref() == Some(crate::dialogs::swatch_conflict::KIND)
}

/// Answers the Swatch Conflict question with Add (`ok`) or Cancel, and lets the paste waiting on it take the answer.
fn answer_swatches(app: &mut VectorcraftApp, ok: bool) {
    let id = crate::dialogs::swatch_conflict::id(app).expect("the Swatch Conflict question is open");
    if ok {
        answer_dialog(app, id, &[("choice", json!("add"))], true);
    } else {
        cancel_dialog(app, id);
    }
    settle_swatch_paste(app);
}

/// Cancels the top dialog.
fn cancel_top(app: &mut VectorcraftApp) {
    let id = open_dialogs(app).last().map(|d| d.id).expect("a dialog is open");
    cancel_dialog(app, id);
}

/// Presses OK on the open Place dialog; its pump places the files, reading them off the UI thread where it can.
fn ok_place(app: &mut VectorcraftApp) {
    let id = open_dialogs(app).iter().rev().find(|d| d.key.as_deref() == Some(crate::dialogs::place::KIND)).map(|d| d.id);
    answer_dialog(app, id.expect("the Place dialog is open"), &[], true);
}

/// The lines the open Place dialog shows about its files.
fn place_lines(app: &VectorcraftApp) -> Vec<String> {
    let host = app.dialogs().expect("the window's dialog host");
    host.with(|h| h.get::<crate::dialogs::place::PlaceDialog>().map(|d| d.info.clone())).expect("the Place dialog is open")
}

/// The names of the active document's top-level objects, bottom first.
fn names(app: &VectorcraftApp) -> Vec<String> {
    let st = app.session.doc().unwrap();
    st.doc.layers.iter().flat_map(|l| l.children().into_iter().flatten()).filter_map(|n| n.name.clone()).collect()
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

/// Another app's bitmap on the system clipboard, and the text beside it, read as the desktop
/// hosts read them: with `converts`, the bitmap as the work that makes its flavour (read later),
/// which notes the thread it runs on in `thread`. With no bitmap the work finds nothing to paste,
/// as when the clipboard turns out to hold the copy made here, or with `fails` fails, as when the
/// picture another app copied can't be read. The work of each read waits for its entry of `holds`
/// to send, when it has one.
struct OtherApps {
    bitmap: Option<Flavour>,
    text: Option<Flavour>,
    converts: bool,
    fails: bool,
    thread: Arc<Mutex<Option<String>>>,
    holds: Vec<Option<std::sync::mpsc::Receiver<()>>>,
}

/// A flavour of the engine's as the platform clipboard holds it.
fn platform(f: Flavour) -> Flavor {
    Flavor::new(f.mime, f.data)
}

impl ClipboardBackend for OtherApps {
    fn write(&mut self, _: &[Flavor]) -> Result<usize, ClipboardError> {
        Ok(0)
    }
    fn read(&mut self, mimes: &[&str], limit: u64) -> Result<Option<Flavor>, ClipboardError> {
        self.try_read_later(mimes, limit)?.map_or(Ok(None), |read| read())
    }
    fn read_image(&mut self, _: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        Ok(None)
    }
    fn read_files(&mut self, _: usize) -> Result<Option<Vec<std::path::PathBuf>>, ClipboardError> {
        Ok(None)
    }
    fn has(&mut self, mimes: &[&str]) -> bool {
        mimes.contains(&BITMAP) || (mimes.contains(&TEXT) && self.text.is_some())
    }
    fn read_later(&mut self, mimes: &[&str], limit: u64) -> Result<Option<Box<dyn FnOnce() -> Option<Flavor> + Send>>, ClipboardError> {
        Ok(self.try_read_later(mimes, limit)?.map(|read| Box::new(move || read().ok().flatten()) as Box<dyn FnOnce() -> Option<Flavor> + Send>))
    }
    fn try_read_later(&mut self, mimes: &[&str], _: u64) -> Result<Option<TryLaterRead>, ClipboardError> {
        if mimes.contains(&TEXT)
            && let Some(text) = self.text.clone()
        {
            return Ok(Some(Box::new(move || Ok(Some(platform(text)))) as TryLaterRead));
        }
        if !mimes.contains(&BITMAP) {
            return Ok(None);
        }
        let (bitmap, thread, fails) = (self.bitmap.clone(), self.thread.clone(), self.fails);
        if !self.converts {
            return Ok(bitmap.map(|b| Box::new(move || Ok(Some(platform(b)))) as TryLaterRead));
        }
        let hold = if self.holds.is_empty() { None } else { self.holds.remove(0) };
        Ok(Some(Box::new(move || {
            if let Some(hold) = hold {
                // A send lets the read go on, and so does a sender dropped without one.
                let _ = hold.recv();
            }
            *thread.lock().unwrap() = std::thread::current().name().map(str::to_string);
            if fails {
                return Err(ClipboardError::Other("the bitmap can't be converted".into()));
            }
            Ok(bitmap.map(platform))
        }) as TryLaterRead))
    }
}

/// A test backend's work for [`ClipboardBackend::read_later`].
type Later = Box<dyn FnOnce() -> Option<Flavor> + Send>;

/// `read`'s work as [`ClipboardBackend::try_read_later`] gives it, for a backend whose work does not fail.
fn later_as_try(read: Result<Option<Later>, ClipboardError>) -> Result<Option<TryLaterRead>, ClipboardError> {
    Ok(read?.map(|work| Box::new(move || Ok(work())) as TryLaterRead))
}

/// No clipboard of the system's, as an app without a host clipboard has: copies stay inside the app.
fn no_system_clipboard(app: &mut VectorcraftApp) {
    app.clipboard = Clipboard::new(EventClipboard::new(|| 0, |_| Ok(0)));
}

/// [`app`] with `bitmap` and `text` on the system clipboard ([`OtherApps`]), the view centered
/// on (250, 180) → the app and the thread the bitmap was converted on.
fn pasting_app(background: bool, bitmap: Option<Flavour>, text: Option<&str>, converts: bool) -> (VectorcraftApp, Arc<Mutex<Option<String>>>) {
    let thread = Arc::new(Mutex::new(None));
    let mut app = app(background);
    let text = text.map(|t| Flavour { mime: TEXT, data: t.as_bytes().to_vec() });
    app.clipboard = Clipboard::new(OtherApps { bitmap, text, converts, fails: false, thread: thread.clone(), holds: vec![] });
    let v = app.view_mut().unwrap();
    (v.center, v.fitted) = (craft_geom::Point::new(250.0, 180.0), true);
    (app, thread)
}

/// A clipboard any thread may open (Windows) is read only by the paste's work: art and text in
/// the paste order, and the bitmap that text standing in for a picture gives way to.
#[test]
fn an_any_thread_clipboard_paste_reads_text_vector_and_picture_on_the_worker() {
    use vectorcraft_engine::cmd::clipboard::{PASTE_ORDER, SVG};

    for (vector, text, bitmap, expected) in [
        (true, "https://example.test/picture.png", true, SVG),
        (false, "keep this text", true, TEXT),
        (false, "https://example.test/picture.png", true, PNG),
        (false, "https://example.test/picture.png", false, TEXT),
    ] {
        let (mut app, _) = pasting_app(true, None, Some("UI clipboard text"), false);
        let main = std::thread::current().id();
        let trace = Arc::new(Mutex::new(Vec::new()));
        let reads = trace.clone();
        app.services.clipboard_read_later = Some(Box::new(move |mimes| {
            assert_eq!(mimes, PASTE_ORDER);
            let reads = reads.clone();
            Some(Box::new(move |mimes| {
                assert_ne!(std::thread::current().id(), main);
                reads.lock().unwrap().push(mimes.contains(&BITMAP));
                Ok(if vector && mimes.contains(&SVG) {
                    Some(Flavor::new(SVG, b"<svg/>".to_vec()))
                } else if mimes.contains(&TEXT) {
                    Some(Flavor::text(text))
                } else {
                    bitmap.then(|| Flavor::new(PNG, picture(Png, 3, 2)))
                })
            }))
        }));
        let work = app.adopt_system_clipboard_or_defer(true).unwrap().unwrap();
        assert!(trace.lock().unwrap().is_empty());
        let (result, _) = std::thread::spawn(work).join().unwrap();
        assert_eq!(result.unwrap().unwrap().into_flavour().mime, expected);
        let reads = trace.lock().unwrap();
        assert_eq!(reads.as_slice(), if vector || text == "keep this text" { &[false][..] } else { &[false, true, true][..] });
    }
}

/// A system clipboard that keeps what is written to it and reads it back.
struct Board(Arc<Mutex<Vec<Flavor>>>);

impl Board {
    /// The first of `mimes` the board holds.
    fn first_of(board: &Mutex<Vec<Flavor>>, mimes: &[&str]) -> Option<Flavor> {
        let held = board.lock().unwrap();
        mimes.iter().find_map(|mime| held.iter().find(|f| *f.mime == **mime).cloned())
    }
}

impl ClipboardBackend for Board {
    fn write(&mut self, flavors: &[Flavor]) -> Result<usize, ClipboardError> {
        *self.0.lock().unwrap() = flavors.to_vec();
        Ok(0)
    }
    fn read(&mut self, mimes: &[&str], _: u64) -> Result<Option<Flavor>, ClipboardError> {
        Ok(Board::first_of(&self.0, mimes))
    }
    fn read_image(&mut self, _: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        Ok(None)
    }
    fn read_files(&mut self, _: usize) -> Result<Option<Vec<std::path::PathBuf>>, ClipboardError> {
        Ok(None)
    }
    fn has(&mut self, mimes: &[&str]) -> bool {
        Board::first_of(&self.0, mimes).is_some()
    }
}

/// [`app`] whose system clipboard is a [`Board`] that a paste reads off the UI thread, as another app's
/// copy is read, whatever clipboard sequence the app's own Copy wrote → the app and the board.
fn board_app() -> (VectorcraftApp, Arc<Mutex<Vec<Flavor>>>) {
    let mut app = app(true);
    let board = Arc::new(Mutex::new(Vec::new()));
    app.clipboard = Clipboard::new(Board(board.clone()));
    let read_from = board.clone();
    app.services.clipboard_read_later = Some(Box::new(move |_| {
        let read_from = read_from.clone();
        Some(Box::new(move |mimes: &[&str]| Ok(Board::first_of(&read_from, mimes))))
    }));
    (app, board)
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

/// A square that another Craft app copied, filled with `color` through the global swatch Brand in a
/// document assigned `profiles` → its objects and the numbers of its fill.
fn objects_copied_in(profiles: &Value, color: Value) -> (Flavor, vectorcraft_color::Color) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("edit.assignProfile", profiles).unwrap();
    s.execute("swatch.new", &json!({"name": "Brand", "color": color, "global": true})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"ids": [id], "swatch": "Brand"})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let fill = s.clipboard.nodes[0].appearance.fill_paint().color().unwrap();
    (Flavor::new(vectorcraft_engine::cmd::clipboard::OBJECTS, s.clipboard.to_objects_bundle().unwrap()), fill)
}

/// The fill of the one object that is selected.
fn selected_fill(app: &VectorcraftApp) -> Option<vectorcraft_color::Color> {
    let st = app.session.doc().unwrap();
    assert_eq!(st.selection.objects.len(), 1, "{}", app.ui.status);
    st.doc.node(st.selection.objects[0]).unwrap().appearance.fill_paint().color()
}

/// Waits for the one paste or embed being read and runs it, after its copy or images are made again
/// when they have to be.
fn settled(app: &mut VectorcraftApp) {
    for _ in 0..2 {
        wait(app);
        poll(app);
    }
    assert!(app.placing.pending.is_empty(), "the paste or embed runs: {}", app.ui.status);
}

/// A PNG with a wide-gamut RGB profile, which the default working space is not.
pub(crate) fn wide_gamut_png() -> Vec<u8> {
    wide_gamut_picture(20, 10, [100, 160, 100])
}

/// [`wide_gamut_png`] of `w` × `h` pixels of `color`.
fn wide_gamut_picture(w: u32, h: u32, color: [u8; 3]) -> Vec<u8> {
    use image::ImageEncoder as _;
    let mut png = vec![];
    let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
    encoder.set_icc_profile(vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::WIDE_GAMUT_RGB).unwrap().to_vec()).unwrap();
    image::RgbImage::from_pixel(w, h, image::Rgb(color)).write_with_encoder(encoder).unwrap();
    png
}

/// An [`app`] that converts the colors of the images its documents take in, with [`wide_gamut_png`]
/// placed linked → the image's id.
fn converting_app(background: bool) -> (VectorcraftApp, u64) {
    let mut app = app(background);
    app.run("edit.colorSettings", json!({"rgbPolicy": "convert"})).unwrap();
    let path = saved("embed-policy", "wide.png", &wide_gamut_png());
    let id = app.run("file.place", json!({"path": path})).unwrap()["ids"][0].as_u64().unwrap();
    (app, id)
}

/// Embed Image, Break Link and the menu's Embed Image convert the images Color Settings' policies
/// change off the UI thread, with the progress window, and embed them as at once. A policy changed
/// meanwhile is followed, Cancel embeds nothing, and automation embeds at once.
#[test]
fn images_the_color_policies_change_are_converted_off_the_ui_thread_when_embedded() {
    if !crate::testing::in_own_process("placing::tests::images_the_color_policies_change_are_converted_off_the_ui_thread_when_embedded") {
        return;
    }
    let menu = |app: &mut VectorcraftApp, ids: Vec<u64>| crate::menus::invoke(app, "links.embed", json!({ "ids": ids }));
    type Embed = fn(&mut VectorcraftApp, Vec<u64>);
    let ways: [(Embed, &str); 3] =
        [(crate::panels::links::embed_images, "Embedded 1 image"), (crate::panels::links::break_link, "Broke 1 link"), (menu, "")];
    for (embed, line) in ways {
        for changed in [false, true] {
            let change = |app: &mut VectorcraftApp| {
                if changed {
                    app.run("edit.colorSettings", json!({"rgbPolicy": "off"})).unwrap();
                }
            };
            let (mut at_once, id) = converting_app(false);
            change(&mut at_once);
            embed(&mut at_once, vec![id]);
            assert!(at_once.placing.pending.is_empty() && !links_keep_times(&at_once), "{line}: embedded");

            let (mut app, id) = converting_app(true);
            let before = state(&app);
            embed(&mut app, vec![id]);
            assert_eq!(app.placing.pending.len(), 1, "{line}");
            assert_eq!(app.ui.status, "Embedding wide.png…");
            let shown = super::shown(&app).unwrap();
            assert_eq!((shown.title.as_str(), shown.step.as_str()), ("Embedding wide.png…", "Converting colors…"));
            assert!(state(&app) == before, "{line}: nothing is embedded until the colors are converted");
            wait(&mut app);
            change(&mut app);
            settled(&mut app);
            assert!(state(&app).0 == state(&at_once).0, "{line}, changed: {changed}: embedded as at once");
            assert_eq!(state(&app).2, before.2 + 1, "one undo step");
            assert!(app.ui.status.starts_with(line) && !app.ui.status.starts_with("Embedding"), "{}", app.ui.status);
        }
    }

    // Embed Image of the selection is recorded as it is given, so an action replays it on another
    // selection. After the selection changed meanwhile it still embeds the images it was given for.
    for deselects in [false, true] {
        let (mut app, id) = converting_app(true);
        app.run("select.set", json!({"ids": [id]})).unwrap();
        crate::menus::invoke(&mut app, "links.embed", json!({}));
        assert_eq!(app.placing.pending.len(), 1);
        if deselects {
            app.run("select.none", json!({})).unwrap();
        }
        placed(&mut app);
        assert!(!links_keep_times(&app), "embedded: {}", app.ui.status);
        let recorded = if deselects { json!({"ids": [id]}) } else { json!({}) };
        assert_eq!(app.session.journal.last(), Some(&("links.embed".to_string(), recorded)));
    }

    // An image deleted meanwhile leaves the others to embed.
    let (mut app, id) = converting_app(true);
    let path = saved("embed-policy", "second.png", &wide_gamut_png());
    let second = app.run("file.place", json!({"path": path})).unwrap()["ids"][0].as_u64().unwrap();
    crate::panels::links::embed_images(&mut app, vec![id, second]);
    assert_eq!(app.ui.status, "Embedding 2 images…");
    app.run("select.set", json!({"ids": [second]})).unwrap();
    app.run("edit.clear", json!({})).unwrap();
    placed(&mut app);
    assert!(app.ui.status.starts_with("Embedded 1 image"), "{}", app.ui.status);
    assert!(!links_keep_times(&app), "the first image is embedded");

    // Embed Image given again before the first one is done leaves that one's result as it is.
    let (mut app, id) = converting_app(true);
    let undo = state(&app).2;
    for _ in 0..2 {
        crate::panels::links::embed_images(&mut app, vec![id]);
    }
    assert_eq!(app.placing.pending.len(), 2);
    placed(&mut app);
    assert!(app.ui.status.starts_with("Embedded 1 image"), "{}", app.ui.status);
    assert_eq!(state(&app).2, undo + 1, "one undo step");

    // The Links panel's own command says that the image is embedded later.
    let (mut app, id) = converting_app(true);
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let h = crate::tests::panel_harness::Panel::new(app, crate::panels::links::show);
    let mut app = h.app();
    let reply = crate::panels::links::run(&mut app, "ui.links.embed", &json!({}));
    assert_eq!(reply, Some(Ok(json!({"background": true, "status": "Embedding wide.png…"}))));
    placed(&mut app);
    assert!(!links_keep_times(&app), "embedded once it is converted");
    drop(app);

    let (mut app, id) = converting_app(true);
    let before = state(&app);
    crate::panels::links::embed_images(&mut app, vec![id]);
    assert_eq!(app.run("file.cancelPlace", json!({})).unwrap()["cancelled"], 1);
    poll(&mut app);
    assert!(state(&app) == before && app.ui.status.is_empty(), "Cancel embeds nothing: {}", app.ui.status);
    app.run("links.embed", json!({"ids": [id]})).unwrap();
    assert!(app.placing.pending.is_empty() && state(&app) != before, "automation embeds at once");
}

/// An image relinked while its colors convert keeps its new link, also to a file of the same name and
/// content, or at the same path with other content. The others are embedded.
#[test]
fn an_image_relinked_while_it_converts_keeps_its_new_link() {
    if !crate::testing::in_own_process("placing::tests::an_image_relinked_while_it_converts_keeps_its_new_link") {
        return;
    }
    let small = picture(craft_image_codecs::Format::Png, 30, 30);
    for (folder, name, bytes) in
        [("embed-relinked", "other.png", &small), ("embed-relinked-again", "second.png", &wide_gamut_png()), ("embed-relinked", "second.png", &small)]
    {
        let (mut app, id) = converting_app(true);
        let path = saved("embed-relinked", "second.png", &wide_gamut_png());
        let second = app.run("file.place", json!({"path": path})).unwrap()["ids"][0].as_u64().unwrap();
        crate::panels::links::embed_images(&mut app, vec![id, second]);
        let other = saved(folder, name, bytes);
        app.run("links.relink", json!({"ids": [second], "path": other})).unwrap();
        placed(&mut app);
        assert!(app.ui.status.starts_with("Embedded 1 image"), "{folder}/{name}: {}", app.ui.status);
        let link = |id| match &app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
            vectorcraft_doc::NodeKind::Image(im) => im.link.as_ref().map(|link| link.path.clone()),
            _ => panic!("an image"),
        };
        assert_eq!((link(id), link(second)), (None, Some(other)));
    }
}

/// An image whose file changed and that Update Link read again while its colors convert is embedded
/// with the pixels its file has now.
#[test]
fn an_image_updated_while_it_converts_is_embedded_as_its_file_is_now() {
    if !crate::testing::in_own_process("placing::tests::an_image_updated_while_it_converts_is_embedded_as_its_file_is_now") {
        return;
    }
    let (mut app, id) = converting_app(true);
    let path = saved("embed-updated", "second.png", &wide_gamut_png());
    let second = app.run("file.place", json!({"path": path})).unwrap()["ids"][0].as_u64().unwrap();
    crate::panels::links::embed_images(&mut app, vec![id, second]);
    saved("embed-updated", "second.png", &picture(craft_image_codecs::Format::Png, 30, 30));
    assert_eq!(app.run("links.update", json!({"ids": [second]})).unwrap()["updated"], json!([second]));
    // The updated image is read again after the first read.
    settled(&mut app);
    assert!(app.ui.status.starts_with("Embedded 2 images"), "{}", app.ui.status);
    let image = |id| match &app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Image(im) => (im.link.is_none(), im.width, im.height),
        _ => panic!("an image"),
    };
    assert_eq!((image(id), image(second)), ((true, 20, 10), (true, 30, 30)));
}

/// When the file Update Link read again while its image waits has colors to convert too, they are
/// converted off the UI thread before the image is embedded.
#[test]
fn an_updated_image_is_converted_off_the_ui_thread_before_it_is_embedded() {
    if !crate::testing::in_own_process("placing::tests::an_updated_image_is_converted_off_the_ui_thread_before_it_is_embedded") {
        return;
    }
    let (mut app, first) = converting_app(true);
    let path = saved("embed-updated-wide", "second.png", &wide_gamut_png());
    let id = app.run("file.place", json!({"path": path})).unwrap()["ids"][0].as_u64().unwrap();
    crate::panels::links::embed_images(&mut app, vec![first, id]);
    wait(&mut app);
    let updated = wide_gamut_picture(30, 30, [100, 160, 100]);
    saved("embed-updated-wide", "second.png", &updated);
    assert_eq!(app.run("links.update", json!({"ids": [id]})).unwrap()["updated"], json!([id]));
    // The thread that converts them is kept busy until the check below.
    let ((started, busy), (free, freed)) = (channel(), channel::<()>());
    let hold = Box::new(move |_: &Lane| {
        let _ = started.send(());
        let _ = freed.recv();
    });
    app.placing.lane.push(&*app.jobs(), "vectorcraft-place", hold);
    busy.recv().unwrap();
    let before = state(&app);
    poll(&mut app);
    assert!(app.placing.pending.len() == 1 && state(&app) == before, "nothing is embedded until the new colors are converted");
    drop(free);
    placed(&mut app);
    assert!(app.ui.status.starts_with("Embedded 2 images"), "{}", app.ui.status);
    let doc = &app.session.doc().unwrap().doc;
    let vectorcraft_doc::NodeKind::Image(im) = &doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind else { panic!("an image") };
    assert_eq!((im.link.is_none(), im.width, im.height), (true, 30, 30));
    assert!(*doc.images[&im.key].bytes != *updated, "its colors are converted");
}

/// An image that Update Links read again while an embed of it was waiting is converted off the UI
/// thread too, also when the color settings changed as well, and is embedded as at once.
#[test]
fn an_image_updated_while_it_converts_is_converted_again_off_the_ui_thread() {
    if !crate::testing::in_own_process("placing::tests::an_image_updated_while_it_converts_is_converted_again_off_the_ui_thread") {
        return;
    }
    for policy in ["convert", "off"] {
        let update = |app: &mut VectorcraftApp, id: u64| {
            saved("embed-policy", "wide.png", &wide_gamut_picture(20, 10, [160, 100, 60]));
            assert_eq!(app.run("links.update", json!({"ids": [id]})).unwrap()["updated"], json!([id]));
            app.run("edit.colorSettings", json!({"rgbPolicy": policy})).unwrap();
        };
        let (mut at_once, id) = converting_app(false);
        update(&mut at_once, id);
        crate::panels::links::embed_images(&mut at_once, vec![id]);
        assert!(!links_keep_times(&at_once), "embedded: {}", at_once.ui.status);

        let (mut app, id) = converting_app(true);
        crate::panels::links::embed_images(&mut app, vec![id]);
        wait(&mut app);
        update(&mut app, id);
        let p = &mut app.placing.pending[0];
        p.ready = p.done.try_recv().ok();
        assert!(decode_again(&mut app), "{policy}: the updated image is converted on the thread that reads placed files");
        wait(&mut app);
        let p = &mut app.placing.pending[0];
        p.ready = p.done.try_recv().ok();
        assert!(p.ready.as_ref().is_some_and(Result::is_ok), "{policy}: converted");
        assert!(!decode_again(&mut app), "{policy}: it is converted once");
        placed(&mut app);
        assert!(app.ui.status.starts_with("Embedded 1 image"), "{}", app.ui.status);
        assert!(state(&app).0 == state(&at_once).0, "{policy}: embedded as at once");
    }
}

/// An embed whose document was closed meanwhile says so.
#[test]
fn an_embed_whose_document_was_closed_says_so() {
    if !crate::testing::in_own_process("placing::tests::an_embed_whose_document_was_closed_says_so") {
        return;
    }
    let (mut app, id) = converting_app(true);
    crate::panels::links::embed_images(&mut app, vec![id]);
    app.session.execute("file.close", &json!({})).unwrap();
    placed(&mut app);
    assert_eq!(app.ui.status, "Couldn't embed wide.png: the document was closed");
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
    assert_eq!(app.placing.pending.len(), 1);
    assert!(state(&app) == before, "nothing is pasted until the bitmap is converted");
    settled(&mut app);
    assert!(state(&app) == state(&at_once), "pasted as at once");
    assert_eq!(state(&app).2, before.2 + 1, "one undo step");
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    assert!(app.placing.pending.is_empty(), "converted already");
    assert_eq!(state(&app).2, before.2 + 2);
}

/// The document is assigned another profile after a paste of another Craft app's objects was decoded
/// and before it runs. The document then has the profile the objects were copied with, so their colors
/// keep the numbers they were copied with. A conversion through the document's earlier profile changes them.
#[test]
fn a_decoded_paste_takes_the_color_profiles_the_document_has_when_it_runs() {
    use vectorcraft_color::cms;

    if !crate::testing::in_own_process("placing::tests::a_decoded_paste_takes_the_color_profiles_the_document_has_when_it_runs") {
        return;
    }
    let ink = json!({"c": 80, "m": 10, "y": 90, "k": 5});
    for (profiles, color) in [(json!({"rgb": cms::WIDE_GAMUT_RGB}), json!("#20e030")), (json!({"cmyk": cms::FOGRA51_CMYK}), ink)] {
        let (objects, copied) = objects_copied_in(&profiles, color);
        let (mut app, board) = board_app();
        *board.lock().unwrap() = vec![objects];
        crate::menus::invoke(&mut app, "edit.paste", json!({}));
        assert_eq!(app.placing.pending.len(), 1);
        wait(&mut app);
        app.run("edit.assignProfile", profiles.clone()).unwrap();
        settled(&mut app);
        assert_eq!(selected_fill(&app), Some(copied), "{profiles}");
        assert!(app.placing.chains.is_empty(), "no paste waits");
    }
}

/// The same while the paste waits for its Swatch Conflict question, which can be asked again about the
/// colors converted for the document's new profiles.
#[test]
fn a_paste_waiting_on_its_question_takes_the_color_profiles_the_document_has_when_it_runs() {
    if !crate::testing::in_own_process("placing::tests::a_paste_waiting_on_its_question_takes_the_color_profiles_the_document_has_when_it_runs") {
        return;
    }
    let profiles = json!({"rgb": vectorcraft_color::cms::WIDE_GAMUT_RGB});
    let (objects, copied) = objects_copied_in(&profiles, json!("#20e030"));
    let (mut app, board) = board_app();
    app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
    *board.lock().unwrap() = vec![objects];
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    placed(&mut app);
    assert!(swatches_asked(&app));
    app.run("edit.assignProfile", profiles).unwrap();
    answer_swatches(&mut app, true);
    settled(&mut app);
    if swatches_asked(&app) {
        answer_swatches(&mut app, true);
    }
    assert!(open_dialogs(&app).is_empty() && app.placing.swatch_paste.is_none());
    assert_eq!(selected_fill(&app), Some(copied));
}

/// A paste whose copy is decoded again after its question leaves the new copy on the internal clipboard,
/// for a later Paste that finds nothing on the system clipboard. Art put on the internal clipboard while
/// the question was open stays there.
#[test]
fn an_answered_paste_leaves_the_copy_it_decoded_again_on_the_internal_clipboard() {
    if !crate::testing::in_own_process("placing::tests::an_answered_paste_leaves_the_copy_it_decoded_again_on_the_internal_clipboard") {
        return;
    }
    let profiles = json!({"rgb": vectorcraft_color::cms::WIDE_GAMUT_RGB});
    for newer in [false, true] {
        let (objects, copied) = objects_copied_in(&profiles, json!("#20e030"));
        let (mut app, board) = board_app();
        app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
        *board.lock().unwrap() = vec![objects];
        crate::menus::invoke(&mut app, "edit.paste", json!({}));
        placed(&mut app);
        assert!(swatches_asked(&app));
        if newer {
            app.run("clipboard.importSvg", json!({"svg": RED_SQUARE})).unwrap();
        }
        let before = app.session.clipboard.clone();
        app.run("edit.assignProfile", profiles.clone()).unwrap();
        answer_swatches(&mut app, true);
        settled(&mut app);
        if swatches_asked(&app) {
            answer_swatches(&mut app, true);
        }
        assert!(open_dialogs(&app).is_empty() && app.placing.swatch_paste.is_none());
        assert_eq!(selected_fill(&app), Some(copied), "newer: {newer}");
        if newer {
            assert_eq!(app.session.clipboard, before, "the newer art stays");
        } else {
            assert_eq!(app.session.clipboard.nodes[0].appearance.fill_paint().color(), Some(copied), "the copy decoded again stays");
        }
    }
}

/// Another app's copy: a red square.
const RED_SQUARE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#ff0000"/></svg>"##;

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
    assert!(app.placing.pending.is_empty(), "nothing is read later");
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
    assert_eq!(app.placing.pending.len(), 1);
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
    assert_eq!(app.placing.pending.len(), 1);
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
    assert_eq!(app.placing.pending.len(), 1);
    placed(&mut app);

    assert_eq!(app.ui.status, "Couldn't paste from the clipboard: the system clipboard changed");
    assert_eq!(app.written_clipboard_text().as_deref(), Some("old text"));
}

/// Canceling a completed read discards its art but keeps its clipboard observation, even before
/// poll caches it. Unchanged or unreadable text and a newer Copy keep their failed-write record.
#[test]
fn canceling_a_completed_paste_keeps_clipboard_invalidation() {
    for cached in [false, true] {
        for newer_copy in [false, true] {
            // Changed text with art, changed text followed by a failed read, unchanged text, and
            // a read that fails before it can observe text.
            for outcome in 0..4 {
                let mut app = app(true);
                app.clipboard = Clipboard::new(crate::tests::sysclip::write_refusing_clipboard("old text"));
                app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
                app.run("edit.copy", json!({})).unwrap();
                let saved = app.field_paste_text().unwrap();
                assert_ne!(saved.as_deref(), Some("old text"));
                app.services.clipboard_read_later = Some(Box::new(move |_| {
                    let mut reads = 0;
                    Some(Box::new(move |_| {
                        reads += 1;
                        match (outcome, reads) {
                            (3, _) | (1, 2..) => Err("clipboard read failed".into()),
                            (2, _) => Ok(Some(Flavor::text("old text"))),
                            _ => Ok(Some(Flavor::text("different text"))),
                        }
                    }))
                }));
                crate::menus::invoke(&mut app, "edit.paste", json!({}));
                assert_eq!(app.placing.pending.len(), 1);
                wait(&mut app);
                if cached {
                    let question = crate::tests::picks::show_question(&mut app);
                    poll(&mut app);
                    assert!(app.placing.pending[0].ready.is_some());
                    crate::tests::picks::close_shown(&mut app, question);
                }
                if newer_copy {
                    app.run("edit.copy", json!({})).unwrap();
                    assert_eq!(app.field_paste_text().unwrap(), saved);
                }
                let before = state(&app);
                assert_eq!(app.run("file.cancelPlace", json!({})).unwrap()["cancelled"], 1);
                assert!(app.placing.pending.is_empty());
                poll(&mut app);
                assert!(state(&app) == before, "canceling pastes nothing and records no undo step");
                let expected = if outcome < 2 && !newer_copy { Some("old text".to_owned()) } else { saved };
                assert_eq!(app.field_paste_text().unwrap(), expected, "cached={cached}, newer_copy={newer_copy}, outcome={outcome}");
            }
        }
    }
}

/// Canceling during a clipboard read keeps its later observation without placing its result.
/// Unchanged text, unreadable text and a newer Copy preserve the failed-write record.
#[test]
fn canceling_an_in_flight_paste_keeps_clipboard_invalidation() {
    for disconnected in [false, true] {
        for newer_copy in [false, true] {
            // Changed text with art, changed text followed by a failed read, unchanged text, and
            // a read that fails before it can observe text.
            for outcome in 0..4 {
                let mut app = app(true);
                app.clipboard = Clipboard::new(crate::tests::sysclip::write_refusing_clipboard("old text"));
                app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
                app.run("edit.copy", json!({})).unwrap();
                let saved = app.field_paste_text().unwrap();
                assert_ne!(saved.as_deref(), Some("old text"));
                let (entered, started) = channel();
                let (resume, release) = channel();
                let release = Arc::new(Mutex::new(release));
                app.services.clipboard_read_later = Some(Box::new(move |_| {
                    let mut reads = 0;
                    let entered = entered.clone();
                    let release = release.clone();
                    Some(Box::new(move |_| {
                        reads += 1;
                        if reads == 1 {
                            entered.send(()).unwrap();
                            release.lock().unwrap().recv().unwrap();
                        }
                        match (outcome, reads) {
                            (3, _) | (1, 2..) => Err("clipboard read failed".into()),
                            (2, _) => Ok(Some(Flavor::text("old text"))),
                            _ => Ok(Some(Flavor::text("different text"))),
                        }
                    }))
                }));
                crate::menus::invoke(&mut app, "edit.paste", json!({}));
                assert_eq!(app.placing.pending.len(), 1);
                started.recv().unwrap();
                if newer_copy {
                    app.run("edit.copy", json!({})).unwrap();
                    assert_eq!(app.field_paste_text().unwrap(), saved);
                }
                let before = state(&app);
                assert_eq!(app.run("file.cancelPlace", json!({})).unwrap()["cancelled"], 1);
                assert!(app.placing.pending.is_empty());
                poll(&mut app);
                assert_eq!(app.placing.canceled_pastes.len(), 1, "an in-flight observation survives polling");
                resume.send(()).unwrap();
                let done = app.placing.canceled_pastes.pop().unwrap();
                let result = done.recv().unwrap();
                let (tx, done) = channel();
                if !disconnected {
                    tx.send(result).unwrap();
                }
                drop(tx);
                app.placing.canceled_pastes.push(done);
                app.status("Another message");
                poll(&mut app);
                assert!(app.placing.canceled_pastes.is_empty());
                assert_eq!(app.ui.status, "Another message");
                assert!(state(&app) == before, "canceling pastes nothing and records no undo step");
                let expected = if outcome < 2 && !newer_copy && !disconnected { Some("old text".to_owned()) } else { saved };
                assert_eq!(app.field_paste_text().unwrap(), expected, "disconnected={disconnected}, newer_copy={newer_copy}, outcome={outcome}");
            }
        }
    }
}

/// A Paste the user gives decodes another app's bitmap off the UI thread: a BMP as
/// `clipboard.importImage` reads it, and a bitmap the host converts to PNG (Windows'
/// device-independent bitmap, Linux's image) converted there too. Until then the document is
/// unchanged, and the status bar and the busy cursor show the paste; then it is pasted as at
/// once, where the view was centered when the paste was given: the same object, selection, undo
/// step and internal clipboard. `edit.paste` from MCP and scripts reads it at once.
#[test]
fn a_bitmap_the_user_pastes_is_read_off_the_ui_thread() {
    let bmp = Flavour { mime: "image/bmp", data: picture(Bmp, 300, 200) };
    let png = Flavour { mime: PNG, data: picture(Png, 300, 200) };
    for (bitmap, converts) in [(bmp, false), (png, true)] {
        for id in ["edit.paste", "edit.pasteInPlace"] {
            let (mut at_once, _) = pasting_app(false, Some(bitmap.clone()), None, converts);
            crate::menus::invoke(&mut at_once, id, json!({}));
            let (mut app, _) = pasting_app(true, Some(bitmap.clone()), None, converts);
            crate::menus::invoke(&mut app, id, json!({}));
            // The view moves before the bitmap is read.
            app.view_mut().unwrap().center = craft_geom::Point::new(40.0, 30.0);
            placed(&mut app);
            assert!(state(&app) == state(&at_once), "{} {id}: pasted where the view was", bitmap.mime);
        }
        let (mut at_once, _) = pasting_app(false, Some(bitmap.clone()), None, converts);
        crate::menus::invoke(&mut at_once, "edit.paste", json!({}));
        let (mut app, thread) = pasting_app(true, Some(bitmap.clone()), None, converts);
        let before = state(&app);
        app.placing.for_user = true;
        let r = app.run("edit.paste", json!({}));
        app.placing.for_user = false;
        assert_eq!(r, Ok(json!({"background": true, "status": "Pasting…"})), "{}", bitmap.mime);
        assert_eq!(app.ui.status, "Pasting…");
        assert!(crate::opening::long_operation_busy(&app));
        assert!(state(&app) == before, "{}: nothing is pasted until the bitmap is read", bitmap.mime);
        placed(&mut app);
        assert!(state(&app) == state(&at_once), "{}: pasted as at once", bitmap.mime);
        assert!(app.session.clipboard == at_once.session.clipboard, "{}", bitmap.mime);
        assert!(app.ui.status.is_empty(), "{}", app.ui.status);
        if converts {
            assert_eq!(thread.lock().unwrap().as_deref(), Some("vectorcraft-place"));
        }
        // From the menu or the keys too.
        crate::menus::invoke(&mut app, "edit.paste", json!({}));
        assert_eq!(app.placing.pending.len(), 1);
        placed(&mut app);
        // MCP and scripts: at once.
        let r = app.run("edit.paste", json!({})).unwrap();
        assert!(r["ids"].is_array() && app.placing.pending.is_empty(), "{r}");
        assert_eq!(app.session.doc().unwrap().selection.objects.len(), 1);
    }
}

/// A bitmap that can't be decoded reports as at once and pastes nothing. A picture the host can't
/// read (`fails`) reports the same and pastes nothing either, not the square copied here, and
/// records no undo step; with its address beside it, the address pastes as text. A read that finds
/// nothing from another app pastes the internal clipboard as it is. Each as at once.
#[test]
fn a_pasted_bitmap_that_cant_be_read_off_the_ui_thread_reports_as_at_once() {
    let url = "https://example.com/images/cat.png";
    let not_a_picture = Some(Flavour { mime: PNG, data: b"not a picture".to_vec() });
    let cases = [(not_a_picture, None, false, false), (None, None, true, false), (None, None, true, true), (None, Some(url), true, true)];
    for (bitmap, text, converts, fails) in cases {
        let (mut at_once, _) = pasting_app(false, bitmap.clone(), text, converts);
        let (mut app, _) = pasting_app(true, bitmap.clone(), text, converts);
        let mut before = vec![];
        for app in [&mut at_once, &mut app] {
            let held = text.map(|t| Flavour { mime: TEXT, data: t.as_bytes().to_vec() });
            let clip = OtherApps { bitmap: bitmap.clone(), text: held, converts, fails, thread: Arc::new(Mutex::new(None)), holds: vec![] };
            app.clipboard = Clipboard::new(clip);
            app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
            app.run("edit.copy", json!({})).unwrap();
            let copied = app.session.clipboard.clone();
            let (doc, selection, undo, _) = state(app);
            before.push((doc, selection, undo));
            crate::menus::invoke(app, "edit.paste", json!({}));
            assert_eq!(app.placing.pending.len(), usize::from(app.placing.off_the_ui_thread));
            placed(app);
            if fails && text.is_none() {
                assert!(app.session.clipboard == copied, "the internal clipboard is kept");
            }
        }
        assert_eq!(app.ui.status, at_once.ui.status);
        assert!(state(&app) == state(&at_once), "text: {text:?}, converts: {converts}, fails: {fails}");
        let st = app.session.doc().unwrap();
        let pasted = st.selection.objects.first().and_then(|id| st.doc.node(*id)).map(|n| &n.kind);
        match (text, converts, fails) {
            (Some(_), _, _) => assert!(matches!(pasted, Some(vectorcraft_doc::NodeKind::Text(_))), "the address is pasted as text"),
            (None, true, true) => {
                assert_eq!(app.ui.status, "Couldn't paste from the clipboard: what was copied could not be read");
                let (doc, selection, undo, _) = state(&app);
                assert!((doc, selection, undo) == before[1], "nothing is pasted and no undo step is recorded");
            }
            (None, true, false) => assert!(matches!(pasted, Some(vectorcraft_doc::NodeKind::Path { .. })), "the copied square is pasted"),
            (None, false, _) => assert!(app.ui.status.starts_with("Couldn't paste from the clipboard: "), "{}", app.ui.status),
        }
    }
}

/// A system clipboard that another app holds open: every read is `Busy`, as on Windows while an app
/// that waits for the app that copied to render its data has the clipboard open.
struct Occupied;

impl ClipboardBackend for Occupied {
    fn write(&mut self, _: &[Flavor]) -> Result<usize, ClipboardError> {
        Ok(0)
    }
    fn read(&mut self, _: &[&str], _: u64) -> Result<Option<Flavor>, ClipboardError> {
        Err(ClipboardError::Busy)
    }
    fn read_image(&mut self, _: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        Err(ClipboardError::Busy)
    }
    fn read_files(&mut self, _: usize) -> Result<Option<Vec<std::path::PathBuf>>, ClipboardError> {
        Err(ClipboardError::Busy)
    }
    fn has(&mut self, _: &[&str]) -> bool {
        true
    }
    fn read_later(&mut self, _: &[&str], _: u64) -> Result<Option<Later>, ClipboardError> {
        Err(ClipboardError::Busy)
    }
    fn try_read_later(&mut self, mimes: &[&str], limit: u64) -> Result<Option<TryLaterRead>, ClipboardError> {
        later_as_try(self.read_later(mimes, limit))
    }
}

/// While another app holds the system clipboard open, Paste can't tell what it holds: the paste
/// fails with a message and pastes nothing, instead of pasting the art copied here before, which
/// a copy in another app may have replaced. A Paste the user gives says so too, and nothing waits
/// to be read.
#[test]
fn a_paste_while_another_app_holds_the_clipboard_open_says_so() {
    for (background, user) in [(false, false), (true, true)] {
        let mut app = app(background);
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.clipboard = Clipboard::new(Occupied);
        app.run("edit.copy", json!({})).unwrap();
        crate::background::wait_until(&mut app, |app| !app.clipboard_publishing.is_pending());
        assert!(!app.session.clipboard.is_empty());
        let before = state(&app);
        let busy = "Couldn't paste from the clipboard: another app is using the clipboard. Try pasting again.";
        if user {
            crate::menus::invoke(&mut app, "edit.paste", json!({}));
        } else {
            assert_eq!(app.run("edit.paste", json!({})), Err(busy.to_string()));
        }
        assert!(app.placing.pending.is_empty(), "user: {user}");
        assert_eq!(app.ui.status, busy, "user: {user}");
        assert!(state(&app) == before, "user: {user}: nothing is pasted");
    }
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
    assert_eq!(app.placing.pending.len(), 1, "{}", app.ui.status);
    placed(&mut app);
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
    assert!(state(&app) == state(&free), "the bitmap is pasted");
}

/// Another app copies a picture name after the paste requests a bitmap, then holds the clipboard
/// open for the next deferred read.
struct PictureNameAfterTheBitmap {
    bitmap: Option<Flavour>,
    bitmap_requested: bool,
}

impl ClipboardBackend for PictureNameAfterTheBitmap {
    fn write(&mut self, _: &[Flavor]) -> Result<usize, ClipboardError> {
        Ok(0)
    }
    fn read(&mut self, mimes: &[&str], _: u64) -> Result<Option<Flavor>, ClipboardError> {
        if self.bitmap_requested && mimes == [TEXT] {
            let text = Flavour { mime: TEXT, data: b"https://example.com/picture.png".to_vec() };
            return Ok(Some(platform(text)));
        }
        Ok(None)
    }
    fn read_image(&mut self, _: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        Ok(None)
    }
    fn read_files(&mut self, _: usize) -> Result<Option<Vec<std::path::PathBuf>>, ClipboardError> {
        Ok(None)
    }
    fn has(&mut self, mimes: &[&str]) -> bool {
        if self.bitmap_requested { mimes.contains(&TEXT) } else { mimes.contains(&BITMAP) }
    }
    fn read_later(&mut self, mimes: &[&str], _: u64) -> Result<Option<Later>, ClipboardError> {
        if self.bitmap_requested {
            return Err(ClipboardError::Busy);
        }
        if !mimes.contains(&BITMAP) {
            return Ok(None);
        }
        self.bitmap_requested = true;
        let bitmap = self.bitmap.clone();
        Ok(Some(Box::new(move || bitmap.map(platform)) as Later))
    }
    fn try_read_later(&mut self, mimes: &[&str], limit: u64) -> Result<Option<TryLaterRead>, ClipboardError> {
        later_as_try(self.read_later(mimes, limit))
    }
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
    assert_eq!(app.placing.pending.len(), 1, "{}", app.ui.status);
    placed(&mut app);
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
    assert!(state(&app) == state(&free), "the bitmap is pasted");
}

/// A Paste the user gives fails with a busy message and pastes nothing, not the art copied here
/// before, when the bitmap it asked for can't be made and another app copies a picture name and
/// holds the clipboard open during the follow-up bitmap request.
#[test]
fn a_busy_picture_request_after_an_unreadable_bitmap_leaves_the_document_unchanged() {
    let mut app = app(true);
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    no_system_clipboard(&mut app);
    app.run("edit.copy", json!({})).unwrap();
    crate::background::wait_until(&mut app, |app| !app.clipboard_publishing.is_pending());
    assert!(!app.session.clipboard.is_empty());
    app.clipboard = Clipboard::new(PictureNameAfterTheBitmap { bitmap: None, bitmap_requested: false });
    let before = state(&app);
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    assert_eq!(app.placing.pending.len(), 1, "{}", app.ui.status);
    placed(&mut app);
    assert_eq!(app.ui.status, "Couldn't paste from the clipboard: another app is using the clipboard. Try pasting again.");
    assert!(state(&app) == before, "nothing is pasted");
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
    assert_eq!(app.placing.pending.len(), 1, "{}", app.ui.status);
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
        assert_eq!(app.placing.pending.len(), 1, "{why}");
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

#[test]
fn a_failed_bitmap_paste_keeps_the_document_the_user_switched_to() {
    let (mut app, _) = pasting_app(true, None, None, true);
    let (go, hold) = channel();
    let clip = OtherApps {
        bitmap: Some(Flavour { mime: PNG, data: b"not a picture".to_vec() }),
        text: None,
        converts: true,
        fails: false,
        thread: Arc::new(Mutex::new(None)),
        holds: vec![Some(hold)],
    };
    app.clipboard = Clipboard::new(clip);
    let first = app.session.doc().unwrap();
    let first = (first.doc.clone(), first.selection.objects.clone(), first.history.undo.len());
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    assert_eq!(app.placing.pending.len(), 1);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let selected = app.run("shape.rectangle", json!({"x": 30, "y": 40, "width": 25, "height": 35})).unwrap()["id"].as_u64().unwrap();
    app.run("layer.new", json!({})).unwrap();
    app.run("select.set", json!({"ids": [selected]})).unwrap();
    let second = state(&app);
    let insertion = Insertion::of(&app);
    let clipboard = app.session.clipboard.clone();
    let view = app.view_mut().unwrap();
    (view.center, view.zoom, view.rotation, view.fitted) = (craft_geom::Point::new(70.0, 90.0), 2.0, 15.0, true);
    let view = *app.view().unwrap();
    assert!(go.send(()).is_ok());
    placed(&mut app);
    assert_eq!(app.session.active_index(), Some(1));
    assert!(state(&app) == second);
    assert!(Insertion::of(&app) == insertion);
    assert!(app.session.clipboard == clipboard);
    let current_view = app.view().unwrap();
    assert_eq!(
        (current_view.center, current_view.zoom, current_view.rotation, current_view.fitted),
        (view.center, view.zoom, view.rotation, view.fitted)
    );
    assert!(app.ui.status.starts_with("Couldn't paste from the clipboard: "), "{}", app.ui.status);
    assert!(app.session.set_active(0));
    let after = app.session.doc().unwrap();
    assert!(after.doc == first.0 && after.selection.objects == first.1 && after.history.undo.len() == first.2);
    assert!(app.placing.chains.is_empty() && app.placing.latest_chain.is_empty());
}

#[test]
fn a_paste_queued_after_a_failed_bitmap_uses_the_original_selection() {
    for id in ["edit.pasteInFront", "edit.pasteInBack"] {
        let (mut app, _) = pasting_app(true, None, None, true);
        let source = app.run("shape.rectangle", json!({"x": 150, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("edit.copy", json!({})).unwrap();
        let clipboard = app.session.clipboard.clone();
        let rect = |app: &mut VectorcraftApp, x: u32| {
            app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap()
        };
        let (a, b, c) = (rect(&mut app, 10), rect(&mut app, 40), rect(&mut app, 70));
        app.run("select.set", json!({"ids": [b]})).unwrap();
        let (go, hold) = channel();
        app.clipboard = Clipboard::new(OtherApps {
            bitmap: Some(Flavour { mime: PNG, data: b"not a picture".to_vec() }),
            text: None,
            converts: true,
            fails: false,
            thread: Arc::new(Mutex::new(None)),
            holds: vec![Some(hold)],
        });
        crate::menus::invoke(&mut app, id, json!({}));
        no_system_clipboard(&mut app);
        crate::menus::invoke(&mut app, id, json!({}));
        assert_eq!(app.placing.pending.len(), 2, "{id}: both pastes wait");
        assert_eq!(app.placing.chains.len(), 1, "{id}: the second paste joined the first");
        app.run("select.set", json!({"ids": [if id.ends_with("Front") { a } else { c }]})).unwrap();
        assert!(go.send(()).is_ok());
        placed(&mut app);
        let st = app.session.doc().unwrap();
        let selected = st.selection.objects[0];
        let order: Vec<_> = st.doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
        let expected = if id.ends_with("Front") {
            vec![NodeId(source), NodeId(a), NodeId(b), selected, NodeId(c)]
        } else {
            vec![NodeId(source), NodeId(a), selected, NodeId(b), NodeId(c)]
        };
        assert_eq!(order, expected, "{id}: the internal paste stays beside the original anchor");
        assert!(matches!(st.doc.node(selected).map(|n| &n.kind), Some(vectorcraft_doc::NodeKind::Path { .. })), "{id}");
        assert!(app.session.clipboard == clipboard, "{id}: the failed bitmap did not replace the clipboard");
        assert!(app.placing.chains.is_empty() && app.placing.latest_chain.is_empty(), "{id}: the queue was released");
    }
}

/// A Copy made while a pasted bitmap is read keeps the internal clipboard it made, and a paste
/// whose document was closed meanwhile pastes nothing, with a message.
#[test]
fn a_copy_or_a_close_while_a_pasted_bitmap_is_read() {
    let bitmap = Some(Flavour { mime: PNG, data: picture(Png, 60, 40) });
    let (mut app, _) = pasting_app(true, bitmap.clone(), None, true);
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    let copied = app.session.clipboard.clone();
    placed(&mut app);
    let st = app.session.doc().unwrap();
    let pasted = st.doc.node(st.selection.objects[0]).unwrap();
    assert!(matches!(pasted.kind, vectorcraft_doc::NodeKind::Image(_)), "the bitmap is pasted");
    assert!(app.session.clipboard == copied, "the copy stays on the internal clipboard");
    // A bitmap that can't be converted pastes the internal clipboard as it was when the paste
    // was given, and the later copy stays on it.
    let (mut app, _) = pasting_app(true, None, None, true);
    let square = |app: &mut VectorcraftApp, x: u32| {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("edit.copy", json!({})).unwrap();
    };
    square(&mut app, 10);
    let first = app.session.clipboard.clone();
    crate::menus::invoke(&mut app, "edit.pasteInPlace", json!({}));
    square(&mut app, 200);
    let second = app.session.clipboard.clone();
    placed(&mut app);
    let st = app.session.doc().unwrap();
    let pasted = st.doc.node(st.selection.objects[0]).and_then(|n| n.geometric_bounds()).map(|b| b.x0);
    assert!(first != second && pasted == Some(10.0), "the first copy is pasted: {pasted:?}");
    assert!(app.session.clipboard == second, "the later copy stays on the internal clipboard");
    let (mut app, _) = pasting_app(true, bitmap, None, true);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    app.session.execute("file.close", &json!({})).unwrap();
    let left = state(&app);
    placed(&mut app);
    assert_eq!(app.ui.status, "Couldn't paste: the document it was pasted in was closed");
    assert!(state(&app) == left, "the other document is unchanged");
    assert!(app.placing.chains.is_empty() && app.placing.latest_chain.is_empty(), "no paste waits");
}

#[test]
fn deferred_fallback_keeps_its_swatch_dialog_art_and_later_copy() {
    for confirm in [true, false] {
        let (mut app, _) = pasting_app(true, None, None, true);
        app.run("swatch.new", json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("paint.setFill", json!({"ids": [source], "swatch": "Brand"})).unwrap();
        app.run("edit.copy", json!({})).unwrap();
        let requested = app.session.clipboard.clone();
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
        crate::menus::invoke(&mut app, "edit.pasteInPlace", json!({}));
        assert_eq!(app.placing.pending.len(), 1);
        let newer = app.run("shape.rectangle", json!({"x": 200, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("edit.copy", json!({})).unwrap();
        let copied = app.session.clipboard.clone();
        assert!(requested != copied);
        placed(&mut app);
        assert!(swatches_asked(&app));
        assert!(app.session.clipboard == copied);
        let latest = app.run("shape.rectangle", json!({"x": 250, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("edit.copy", json!({})).unwrap();
        let latest_copy = app.session.clipboard.clone();
        if confirm {
            answer_swatches(&mut app, true);
            assert!(open_dialogs(&app).is_empty());
            let st = app.session.doc().unwrap();
            let pasted = st.doc.node(st.selection.objects[0]).unwrap();
            assert_eq!(pasted.geometric_bounds().unwrap().x0, 10.0);
            assert_eq!(pasted.appearance.fill_paint().color(), Some(vectorcraft_color::Color::from_hex("#ff0000").unwrap()));
        } else {
            answer_swatches(&mut app, false);
            assert!(open_dialogs(&app).is_empty());
            assert_eq!(app.session.doc().unwrap().doc.layers[0].children().unwrap().len(), 2);
        }
        assert!(app.session.clipboard == latest_copy);
        app.run("edit.pasteInPlace", json!({})).unwrap();
        let st = app.session.doc().unwrap();
        assert_eq!(st.doc.node(st.selection.objects[0]).unwrap().geometric_bounds().unwrap().x0, 250.0);
        assert!(st.doc.node(NodeId(newer)).is_some() && st.doc.node(NodeId(latest)).is_some());
    }
}

#[test]
fn a_synchronous_paste_replaces_a_deferred_swatch_dialog() {
    let (mut app, _) = pasting_app(true, None, None, true);
    app.run("swatch.new", json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
    let first = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [first], "swatch": "Brand"})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
    crate::menus::invoke(&mut app, "edit.pasteInPlace", json!({}));
    placed(&mut app);
    assert!(swatches_asked(&app));
    app.run("swatch.new", json!({"name": "Other", "color": "#ffff00", "global": true})).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("swatch.new", json!({"name": "Other", "color": "#00ff00", "global": true})).unwrap();
    let second = app.run("shape.rectangle", json!({"x": 200, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [second], "swatch": "Other"})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    app.session.set_active(1);
    app.sync_views();
    let ctx = app.ui_ctx.clone().unwrap();
    let result = crate::control::handle(
        &mut app,
        &ctx,
        &craft::automation::ControlRequest::new("engine.execute", json!({"command": "edit.pasteInPlace", "params": {}})).0,
    );
    let craft::automation::Reply::Done(result) = result else { panic!("expected command result") };
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(open_dialogs(&app).len(), 1, "the paste's own question replaced the deferred one");
    answer_swatches(&mut app, true);
    let st = app.session.doc().unwrap();
    assert_eq!(st.doc.node(st.selection.objects[0]).unwrap().geometric_bounds().unwrap().x0, 200.0);
    assert!(app.placing.chains.is_empty());
}

#[test]
fn a_find_font_dialog_releases_a_deferred_swatch_paste_before_queued_work() {
    for id in ["edit.pasteInFront", "edit.pasteInBack"] {
        let (mut app, _) = pasting_app(true, None, None, true);
        app.run("swatch.new", json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [source], "swatch": "Brand"})).unwrap();
        app.run("edit.copy", json!({})).unwrap();
        let requested = app.session.clipboard.clone();
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
        let anchor = app.run("shape.rectangle", json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [anchor]})).unwrap();
        crate::menus::invoke(&mut app, id, json!({}));
        crate::menus::invoke(&mut app, id, json!({}));
        poll_read(&mut app);
        assert!(!open_dialogs(&app).is_empty(), "the first paste asks its question");
        assert!(swatches_asked(&app));
        assert_eq!(app.placing.pending.len(), 1);
        let later = app.run("shape.rectangle", json!({"x": 200, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("edit.copy", json!({})).unwrap();
        let newer = app.session.clipboard.clone();
        assert!(requested != newer);
        let ctx = app.ui_ctx.clone().unwrap();
        let result = crate::control::handle(
            &mut app,
            &ctx,
            &craft::automation::ControlRequest::new("engine.execute", json!({"command": "type.findFont", "params": {}})).0,
        );
        let craft::automation::Reply::Done(result) = result else { panic!("expected command result") };
        assert_eq!(result["ok"], true, "{result}");
        assert!(top_dialog(&app).is_some() && !swatches_asked(&app), "Find Font takes the window");
        assert!(app.placing.swatch_paste.is_none());
        assert_eq!(app.placing.chains.values().map(|ch| ch.waiting).collect::<Vec<_>>(), [1]);
        assert_eq!(app.session.doc().unwrap().doc.layers[0].children().unwrap().len(), 2);
        cancel_top(&mut app);
        placed(&mut app);
        assert!(swatches_asked(&app));
        answer_swatches(&mut app, true);
        assert!(open_dialogs(&app).is_empty());
        let st = app.session.doc().unwrap();
        let pasted_id = st.selection.objects[0];
        let pasted = st.doc.node(pasted_id).unwrap();
        assert_eq!(pasted.geometric_bounds().unwrap().x0, 10.0, "{id}");
        assert_eq!(pasted.appearance.fill_paint().color(), Some(vectorcraft_color::Color::from_hex("#ff0000").unwrap()));
        let order: Vec<_> = st.doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
        let anchor_pos = order.iter().position(|n| *n == NodeId(anchor)).unwrap();
        let pasted_pos = order.iter().position(|n| *n == pasted_id).unwrap();
        assert_eq!(pasted_pos, if id.ends_with("Front") { anchor_pos + 1 } else { anchor_pos - 1 }, "{id}");
        assert!(st.doc.node(NodeId(later)).is_some());
        assert!(app.session.clipboard == newer);
        assert!(app.placing.chains.is_empty() && app.placing.latest_chain.is_empty());
    }
}

#[test]
fn a_deferred_swatch_paste_rejects_a_changed_token_or_closed_document() {
    for close_document in [false, true] {
        let (mut app, _) = pasting_app(true, None, None, true);
        app.run("swatch.new", json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [source], "swatch": "Brand"})).unwrap();
        app.run("edit.copy", json!({})).unwrap();
        let clipboard = app.session.clipboard.clone();
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
        crate::menus::invoke(&mut app, "edit.pasteInPlace", json!({}));
        placed(&mut app);
        assert!(swatches_asked(&app));
        if close_document {
            app.session.execute("file.close", &json!({})).unwrap();
        } else {
            let result = crate::control::handle(
                &mut app,
                &crate::testing::ui_context(),
                &craft::automation::ControlRequest::new("ui.dialog.set", json!({"field": "__deferredPaste", "value": 999999})).0,
            );
            let craft::automation::Reply::Done(result) = result else { panic!("expected dialog result") };
            assert_ne!(result["ok"], true, "automation cannot set the paste the question hands back: {result}");
            crate::dialogs::swatch_conflict::defer(&app, 999999);
        }
        answer_swatches(&mut app, true);
        let error = &app.ui.status;
        assert!(
            error.contains(if close_document { "document it was pasted in was closed" } else { "deferred paste is no longer available" }),
            "{error}"
        );
        assert!(open_dialogs(&app).is_empty());
        assert!(app.placing.swatch_paste.is_none());
        assert!(app.placing.chains.is_empty() && app.placing.latest_chain.is_empty());
        assert!(app.session.clipboard == clipboard);
        let st = app.session.doc().unwrap();
        assert_eq!(st.doc.layers[0].children().unwrap().len(), if close_document { 1 } else { 0 });
    }
}

#[test]
fn a_deferred_swatch_paste_uses_its_original_layer() {
    let (mut app, _) = pasting_app(true, None, None, true);
    app.run("swatch.new", json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
    let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [source], "swatch": "Brand"})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
    let first = app.session.doc().unwrap().doc.layers[0].id;
    let selected = app.run("shape.rectangle", json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [selected]})).unwrap();
    crate::menus::invoke(&mut app, "edit.pasteInPlace", json!({}));
    app.run("layer.new", json!({})).unwrap();
    let second = app.session.doc().unwrap().current_layer().unwrap();
    placed(&mut app);
    assert!(swatches_asked(&app));
    answer_swatches(&mut app, true);
    let st = app.session.doc().unwrap();
    assert_eq!(st.doc.layer_containing(st.selection.objects[0]), Some(first));
    assert_eq!(st.current_layer(), Some(second));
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

/// A paste waiting for its Swatch Conflict dialog whose layer is locked before the dialog's OK
/// goes into the layer current at the OK, not into the topmost layer.
#[test]
fn a_deferred_swatch_paste_whose_layer_is_locked_meanwhile_uses_the_current_layer() {
    let (mut app, _) = pasting_app(true, None, None, true);
    app.run("swatch.new", json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
    let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [source], "swatch": "Brand"})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
    let first = app.session.doc().unwrap().doc.layers[0].id;
    app.run("layer.new", json!({})).unwrap();
    let second = app.session.doc().unwrap().current_layer().unwrap();
    app.run("layer.new", json!({})).unwrap();
    app.run("layer.setCurrent", json!({"id": first.0})).unwrap();
    app.run("select.none", json!({})).unwrap();
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    placed(&mut app);
    assert!(swatches_asked(&app));
    app.run("layer.setProps", json!({"ids": [first.0], "locked": true})).unwrap();
    app.run("layer.setCurrent", json!({"id": second.0})).unwrap();
    answer_swatches(&mut app, true);
    let st = app.session.doc().unwrap();
    assert_eq!(st.selection.objects.first().and_then(|i| st.doc.layer_containing(*i)), Some(second));
}

#[test]
fn a_queued_paste_stacks_after_a_deferred_swatch_confirmation() {
    for id in ["edit.pasteInFront", "edit.pasteInBack"] {
        let (mut app, _) = pasting_app(true, None, None, true);
        app.run("swatch.new", json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [source], "swatch": "Brand"})).unwrap();
        app.run("edit.copy", json!({})).unwrap();
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
        let anchor = app.run("shape.rectangle", json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [anchor]})).unwrap();
        crate::menus::invoke(&mut app, id, json!({}));
        crate::menus::invoke(&mut app, id, json!({}));
        poll_read(&mut app);
        assert!(!open_dialogs(&app).is_empty(), "the first paste asks its question");
        assert_eq!(app.placing.pending.len(), 1);
        answer_swatches(&mut app, true);
        placed(&mut app);
        assert!(swatches_asked(&app));
        answer_swatches(&mut app, true);
        let st = app.session.doc().unwrap();
        let xs: Vec<_> = st.doc.layers[0].children().unwrap().iter().map(|n| n.geometric_bounds().unwrap().x0).collect();
        let expected = if id.ends_with("Front") { vec![100.0, 10.0, 10.0] } else { vec![10.0, 10.0, 100.0] };
        assert_eq!(xs, expected, "{id}");
    }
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
        assert_eq!(app.placing.pending.len(), 1);
        // The internal clipboard: a square copied meanwhile. Text: another app's text.
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("edit.copy", json!({})).unwrap();
        let text = text.map(|t| Flavour { mime: TEXT, data: t.as_bytes().to_vec() });
        let clip = OtherApps { bitmap: None, text: text.clone(), converts: false, fails: false, thread: Arc::new(Mutex::new(None)), holds: vec![] };
        app.clipboard = Clipboard::new(clip);
        crate::menus::invoke(&mut app, "edit.paste", json!({}));
        let second = app.session.clipboard.clone();
        assert_eq!(app.placing.pending.len(), 2, "text: {}: the second paste waits", text.is_some());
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
        assert_eq!(app.placing.pending.len(), 1, "the first paste ran");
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
    assert_eq!(app.placing.pending.len(), 1, "the first paste ran");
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
    assert_eq!(app.placing.pending.len(), 1, "the first paste ran");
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
    assert_eq!(app.placing.pending.len(), 2);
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
    assert!(!app.placing.pending.is_empty(), "read off the UI thread");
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

/// The Place dialog's OK with one file, with several (the place cursor and its thumbnails), a
/// drop on the canvas and [`crate::io::place_bytes`] read their files off the UI thread;
/// `file.place` and `file.place.queue` from MCP and scripts read them at once, with the replies
/// they have always had.
#[test]
fn what_the_user_places_is_read_off_the_ui_thread_and_commands_read_at_once() {
    let mut app = app(true);
    let (a, b) = (saved("routes", "a.tif", &picture(Tiff, 60, 40)), saved("routes", "b.bmp", &picture(Bmp, 60, 40)));
    let r = app.run("file.place", json!({"path": a})).unwrap();
    assert!(r["ids"].is_array() && app.placing.pending.is_empty(), "{r}");
    let r = app.run("file.place.queue", json!({"paths": [b]})).unwrap();
    assert!(r["count"] == 1 && app.placing.pending.is_empty(), "{r}");
    assert_eq!(app.place.thumbnails(), ["b.bmp"]);
    app.select_tool("selection");
    // The Place dialog's OK with one file.
    app.run("file.place", json!({"paths": [a]})).unwrap();
    ok_place(&mut app);
    assert_eq!(app.placing.pending.len(), 1);
    placed(&mut app);
    assert_eq!(names(&app), ["a.tif", "a.tif"]);
    // With several: the place cursor is loaded once they are read.
    app.run("file.place", json!({"paths": [a, b]})).unwrap();
    ok_place(&mut app);
    assert_eq!(app.placing.pending.len(), 1, "both files are read together");
    assert_eq!(app.ui.status, "Placing a.tif, b.bmp…");
    assert_eq!(app.session.tool_id(), "selection");
    let (inspect, _) = craft::automation::ControlRequest::new("ui.inspect", json!({}));
    let craft::automation::Reply::Done(r) = crate::control::handle(&mut app, &crate::testing::ui_context(), &inspect) else { panic!("not done") };
    assert_eq!(r["result"]["placing"], json!(["a.tif, b.bmp"]), "ui.inspect lists the files being read");
    placed(&mut app);
    assert_eq!((app.session.tool_id(), app.session.tool_options()["count"].as_u64()), ("place", Some(2)));
    assert_eq!(app.place.thumbnails(), ["a.tif", "b.bmp"]);
    app.select_tool("selection");
    // A drop and bytes placed without a path.
    let doc = app.session.doc().unwrap().uid;
    let drop = DropTarget::Place(DropAt { doc, reverts: 0, at: craft_geom::Point::new(100.0, 100.0), embed: false });
    crate::place::drop_files(&mut app, vec![(drop, ("b.bmp".into(), Some(b.clone()), vec![]))]);
    crate::io::place_bytes(&mut app, "c.png", &picture(Png, 10, 10)).unwrap();
    assert_eq!(app.placing.pending.len(), 2);
    placed(&mut app);
    assert_eq!(names(&app), ["a.tif", "a.tif", "b.bmp", "c.png"]);
}

/// The Place dialog's OK with several files says in the status bar which thumbnails lack an image,
/// and keeps every note for its hover. With the memory for the image's inks it says nothing.
#[test]
fn a_place_cursor_whose_thumbnails_lack_an_image_says_so() {
    use vectorcraft_doc::cmyk::{Inks, with_image_room};
    let mut d = Document::new(40.0, 40.0);
    d.images.insert("inks".into(), vectorcraft_doc::ImageBlob::cmyk_tiff(&Inks::new(4, 4, [184, 0, 95, 29].repeat(16)).unwrap()).unwrap());
    let (id, layer, xf) = (d.alloc_id(), d.layers[0].id, craft_geom::Affine::scale(10.0));
    let im = vectorcraft_doc::ImageObject { key: "inks".into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
    d.insert(Some(layer), 0, vectorcraft_doc::Node::new(id, vectorcraft_doc::NodeKind::Image(Box::new(im)))).unwrap();
    let card = vectorcraft_format::save_file(&d);
    let files = [json!({"path": saved("lacking", "a.vectorcraft", &card)}), json!({"path": saved("lacking", "b.vectorcraft", &card)})];
    let mut app = app(false);
    let load = |app: &mut VectorcraftApp| crate::place::confirm(app, files.to_vec(), Default::default()).unwrap();
    let r = with_image_room(1, || load(&mut app));
    let notes: Vec<String> =
        r["files"].as_array().unwrap().iter().map(|f| format!("{}: {}", f["name"].as_str().unwrap(), warnings(f).concat())).collect();
    assert_eq!(notes.len(), 2, "{r}");
    assert!(notes[0].starts_with("a.vectorcraft: an image"), "{notes:?}");
    assert_eq!(app.ui.status, format!("Loaded the place cursor with 2 notes on its thumbnails: {}", notes[0]));
    assert_eq!(app.ui.status_notes, Some((app.ui.status.clone(), notes)));
    app.status("");
    load(&mut app);
    assert_eq!(app.ui.status, "", "the thumbnails show the image");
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
    assert!(names(&app).is_empty() && app.placing.pending.len() == 1, "nothing is placed until the file is read");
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

/// The Place dialog's line about each file is read off the UI thread: the lines are empty when
/// the dialog opens, and then show what the lines read at once show.
#[test]
fn the_place_dialogs_lines_are_read_off_the_ui_thread() {
    let p = json!({"paths": [saved("lines", "a.tif", &picture(Tiff, 60, 40)), saved("lines", "notes.xyz", b"hello")]});
    let mut at_once = app(false);
    at_once.run("file.place", p.clone()).unwrap();
    let want = place_lines(&at_once);
    assert!(want[0].starts_with("60 × 40 px"), "{want:?}");
    let mut app = app(true);
    app.run("file.place", p).unwrap();
    assert_eq!(place_lines(&app), ["", ""]);
    let host = app.dialogs().expect("the window's dialog host");
    crate::place::wait_lines(&mut app);
    let reading = host.with(|h| {
        let d = h.get_mut::<crate::dialogs::place::PlaceDialog>().expect("the dialog stays open");
        crate::place::fill_lines(&mut app, &d.files, &mut d.info)
    });
    assert!(!reading, "the lines were read");
    assert_eq!(place_lines(&app), want);

    // A canvas change must refresh the lines even after the first worker completed.
    app.session.execute("document.setup", &json!({"canvas": "infinite"})).unwrap();
    host.with(|h| {
        let d = h.get_mut::<crate::dialogs::place::PlaceDialog>().unwrap();
        d.info.fill("stale dimensions".into());
        crate::place::fill_lines(&mut app, &d.files, &mut d.info);
    });
    crate::place::wait_lines(&mut app);
    host.with(|h| {
        let d = h.get_mut::<crate::dialogs::place::PlaceDialog>().unwrap();
        assert!(!crate::place::fill_lines(&mut app, &d.files, &mut d.info));
    });
    assert_eq!(place_lines(&app), want);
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
    assert_eq!(app.placing.pending.len(), 3);
    placed(&mut app);
    assert_eq!(names(&app), ["large.tif", "small1.png", "small2.png"]);
}

/// Files dropped together are read one at a time, as when they are read at once, so a batch of
/// large pictures is not decoded all at once.
#[test]
fn files_dropped_together_are_read_one_at_a_time() {
    let files: Vec<String> = (0..4).map(|i| saved("one-at-a-time", &format!("large{i}.tif"), &picture(Tiff, 1500, 1500))).collect();
    let mut app = app(true);
    let doc = app.session.doc().unwrap().uid;
    let drop = DropTarget::Place(DropAt { doc, reverts: 0, at: craft_geom::Point::new(200.0, 150.0), embed: false });
    let dropped = files.iter().map(|p| (drop, (vectorcraft_engine::cmd::fileio::file_name(p), Some(p.clone()), vec![]))).collect();
    crate::place::drop_files(&mut app, dropped);
    placed(&mut app);
    assert_eq!(names(&app).len(), 4);
    assert_eq!(app.placing.reading.most(), 1, "the most reads at once");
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

/// `app`, which also writes files, with its active document saved to a file in a folder of
/// `test`'s own and then changed (a rectangle drawn since the save) → the app and the file.
fn saved_and_changed(mut app: VectorcraftApp, test: &str) -> (VectorcraftApp, String) {
    app.services.write = Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
    let path = saved(test, "saved.vectorcraft", b"");
    std::fs::remove_file(&path).unwrap();
    app.run("file.saveAs", json!({"path": path})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    (app, path)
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

/// Pastes whose bitmaps are read off the UI thread paste nothing when File › Revert threw away the
/// content of their document before they were read: the clipboard and the selection stay as they
/// are, and the status bar says why. A Paste in Front given after the Revert, while a paste given
/// before it waits, does not follow that paste: it goes in front of what was selected when it was
/// given.
#[test]
fn a_paste_whose_document_was_reverted_meanwhile_pastes_nothing() {
    let bitmap = Some(Flavour { mime: PNG, data: picture(Png, 60, 40) });
    let (pasting, _) = pasting_app(true, bitmap, None, true);
    let (mut app, _) = saved_and_changed(pasting, "revert-paste");
    app.run("select.set", json!({"ids": []})).unwrap();
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    assert_eq!(app.placing.pending.len(), 2);
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let (reverted, clipboard) = (state(&app), app.session.clipboard.clone());
    placed(&mut app);
    assert_eq!(app.ui.status, "Couldn't paste: the document it was pasted in was reverted");
    assert!(state(&app) == reverted, "nothing is pasted");
    assert!(app.session.clipboard == clipboard, "the clipboard is unchanged");
    assert!(app.placing.chains.is_empty() && app.placing.latest_chain.is_empty(), "no paste waits");
    // A paste given before a Revert, and one given after it with the same (empty) selection.
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("select.set", json!({"ids": []})).unwrap();
    crate::menus::invoke(&mut app, "edit.pasteInFront", json!({}));
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    crate::menus::invoke(&mut app, "edit.pasteInFront", json!({}));
    assert_eq!(app.placing.pending.len(), 2);
    let below = app.run("shape.rectangle", json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("shape.rectangle", json!({"x": 200, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("select.set", json!({"ids": [below]})).unwrap();
    placed(&mut app);
    let st = app.session.doc().unwrap();
    let order: Vec<_> = st.doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(order.len(), 3, "one picture is pasted");
    assert_eq!(st.selection.objects, [order[2]], "pasted on top, with nothing selected as when it was given");
    assert!(matches!(st.doc.node(order[2]).map(|n| &n.kind), Some(vectorcraft_doc::NodeKind::Image(_))));
}

/// A paste that waits for its own Swatch Conflict dialog pastes nothing once File › Revert (on its
/// own or in a batch) threw away the content of its document: confirming the dialog gives an
/// error, and the document and the clipboard stay as they are.
#[test]
fn a_deferred_swatch_paste_is_dropped_when_its_document_is_reverted() {
    for batch in [false, true] {
        let (mut app, _) = pasting_app(true, None, None, true);
        app.run("swatch.new", json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
        let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [source], "swatch": "Brand"})).unwrap();
        app.run("edit.copy", json!({})).unwrap();
        let clipboard = app.session.clipboard.clone();
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
        let (mut app, _) = saved_and_changed(app, &format!("revert-swatch-{batch}"));
        crate::menus::invoke(&mut app, "edit.pasteInPlace", json!({}));
        placed(&mut app);
        assert!(swatches_asked(&app));
        let revert = json!({"command": "file.revert", "params": {"confirmed": true}});
        if batch {
            app.run("command.batch", json!({"commands": [revert]})).unwrap();
        } else {
            app.run("file.revert", json!({"confirmed": true})).unwrap();
        }
        let reverted = state(&app);
        assert!(swatches_asked(&app), "batch {batch}");
        answer_swatches(&mut app, true);
        assert!(app.ui.status.contains("was reverted"), "{}", app.ui.status);
        assert!(open_dialogs(&app).is_empty() && app.placing.swatch_paste.is_none());
        assert!(app.placing.chains.is_empty() && app.placing.latest_chain.is_empty());
        assert!(app.session.clipboard == clipboard);
        assert!(state(&app) == reverted, "batch {batch}: nothing is pasted");
    }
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
    assert!(names(&app).is_empty() && app.placing.pending.len() == 1, "the file waits for the dialog");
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
        assert!(app.placing.pending.len() == 1 && app.session.in_interaction(), "other document: {other_document}");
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
    assert!(app.placing.pending.len() == 1 && app.session.tool_busy(), "the file waits for the drag");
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

/// Makes every file being read old enough for its window.
fn age(app: &mut VectorcraftApp) {
    for p in &mut app.placing.pending {
        p.started -= 2.0 * crate::export_progress::DELAY;
    }
}

/// Draws one frame of the progress window → the texts it drew.
fn progress(app: &mut VectorcraftApp, ctx: &egui::Context) -> String {
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| crate::export_progress::show(app, ui));
    out.textures_delta.clear();
    let mut texts = String::new();
    for (t, _) in crate::tests_labels::text_shapes(&out) {
        texts.push_str(t.galley.text());
        texts.push('\n');
    }
    texts
}

/// A ready placement leaves the canvas free to finish a Dimension preview, then places the file.
#[test]
fn place_progress_waits_for_a_live_dimension_preview() {
    use vectorcraft_tools::{PointerEvent, PointerKind};

    let mut app = app(true);
    app.now_override = Some(0.0);
    let ctx = crate::testing::ui_context();
    app.adopt_context(&ctx);
    app.select_tool("dimension");
    let view = vectorcraft_engine::ViewInfo::default();
    let click = |app: &mut VectorcraftApp, x, y| {
        for kind in [PointerKind::Down, PointerKind::Up] {
            crate::canvas::dispatch(app, &PointerEvent::new(kind, x, y), view);
        }
    };
    click(&mut app, 20.0, 20.0);
    click(&mut app, 80.0, 20.0);
    crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::Move, 50.0, 60.0), view);
    assert!(app.session.in_interaction());

    let path = saved("dimension-progress", "Placed.png", &picture(Png, 16, 16));
    start(&mut app, &json!({"path": path, "at": [250, 180]}), false).unwrap();
    poll_read(&mut app);
    assert_eq!(app.placing.pending.len(), 1, "the file waits for the preview");
    age(&mut app);
    progress(&mut app, &ctx); // The first frame measures the new window.
    assert_eq!(progress(&mut app, &ctx), "", "Place progress must leave the Dimension click available");
    assert!(!app.any_dialog_open());
    // Over the Home screen its window, with Cancel only, would keep the user from the document.
    crate::menus::invoke(&mut app, "app.home", json!({}));
    assert!(crate::menus::home_covers_document(&app) && app.session.in_interaction());
    progress(&mut app, &ctx);
    assert_eq!(progress(&mut app, &ctx), "", "the way back to the preview stays open");
    app.ui.home = None;

    click(&mut app, 50.0, 60.0);
    assert!(!app.session.in_interaction());
    placed(&mut app);
    assert!(names(&app).iter().any(|name| name == "Placed.png"));
    let doc = &app.session.doc().unwrap().doc;
    assert!(doc.layers.iter().flat_map(|layer| layer.children().into_iter().flatten()).any(|node| node.extras().dimension.is_some()));
}

/// #5930: placing a file that takes longer than 0.4 s shows a progress window with its name,
/// an indeterminate moving bar and a Cancel button (Escape); never two modals at once.
#[test]
fn a_file_that_takes_a_while_to_place_shows_a_progress_window() {
    // Each read waits until `go` is dropped.
    let (go, hold) = channel::<()>();
    let hold = Mutex::new(hold);
    let services = Services {
        read: Some(Box::new(move |p: &str| {
            let _ = hold.lock().map(|hold| hold.recv());
            std::fs::read(p).map_err(|e| e.to_string())
        })),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    crate::tests_background::threaded(&mut app);
    app.placing.off_the_ui_thread = true;
    // The app's clock stands still: a read is only old enough for its window after `age`.
    app.now_override = Some(0.0);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();

    let ctx = crate::testing::ui_context();
    app.adopt_context(&ctx);
    assert_eq!(progress(&mut app, &ctx), "", "nothing placing");

    let slow_path = saved("progress", "slow.png", &picture(Png, 100, 100));
    let p = json!({"path": slow_path, "at": [200, 150]});
    start(&mut app, &p, false).unwrap();

    // Not shown before DELAY (0.4 s)
    assert_eq!(progress(&mut app, &ctx), "", "not at once");
    age(&mut app);
    progress(&mut app, &ctx); // measures first
    let texts = progress(&mut app, &ctx);
    for want in ["Placing slow.png…", "Reading the file…", "Cancel"] {
        assert!(texts.contains(want), "{want} in {texts}");
    }
    assert!(!texts.contains("Continue in Background"), "no background button in {texts}");
    assert!(!texts.contains("waiting"), "{texts}");

    // A read that waits for the installed fonts says so.
    app.placing.pending[0].fonts.store(true, Ordering::Release);
    let texts = progress(&mut app, &ctx);
    assert!(texts.contains("Loading fonts…") && !texts.contains("Reading the file…"), "{texts}");

    // Another file queued shows more waiting
    let next_path = saved("progress", "next.png", &picture(Png, 100, 100));
    start(&mut app, &json!({"path": next_path, "at": [200, 150]}), false).unwrap();
    let texts = progress(&mut app, &ctx);
    assert!(texts.contains("Placing slow.png…") && texts.contains("waiting"), "{texts}");
    assert!(app.any_dialog_open());

    // Releasing the read applies both files without dismissing the progress window first.
    drop(go);
    placed(&mut app);
    assert_eq!(progress(&mut app, &ctx), "", "completion closes progress");
}

/// #5930: cancelling a place aborts the operation, drops the parsed asset, leaves the document
/// completely unmodified (no undo step added, no nodes added), and clears the status bar.
#[test]
fn cancelling_a_place_places_nothing() {
    // Each read waits until `go` is dropped.
    let (go, hold) = channel::<()>();
    let hold = Mutex::new(hold);
    let services = Services {
        read: Some(Box::new(move |p: &str| {
            let _ = hold.lock().map(|hold| hold.recv());
            std::fs::read(p).map_err(|e| e.to_string())
        })),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    crate::tests_background::threaded(&mut app);
    app.placing.off_the_ui_thread = true;
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();

    let before = state(&app);
    let initial_names = names(&app);
    assert!(!crate::menus::enabled(&app, "file.cancelPlace"));

    let slow_path = saved("cancel", "slow.png", &picture(Png, 100, 100));
    let p = json!({"path": slow_path, "at": [200, 150]});
    start(&mut app, &p, false).unwrap();

    assert!(crate::menus::enabled(&app, "file.cancelPlace"));
    assert!(crate::opening::long_operation_busy(&app));
    assert!(app.ui.status.starts_with("Placing"));

    // Cancel the place operation
    let cancelled = app.run("file.cancelPlace", json!({})).unwrap();
    assert_eq!(cancelled["cancelled"], 1);
    assert!(app.placing.pending.is_empty());
    assert!(!crate::opening::long_operation_busy(&app));
    assert!(!app.ui.status.starts_with("Placing"), "{}", app.ui.status);
    assert!(!crate::menus::enabled(&app, "file.cancelPlace"));

    // Let the background read finish and drain
    drop(go);
    read_finished(&app);
    poll(&mut app);

    // Document must be completely unmodified
    assert_eq!(state(&app), before, "document unmodified, no undo step added");
    assert_eq!(names(&app), initial_names, "no document nodes mutated or added");
    assert_eq!(app.session.doc().unwrap().history.undo.len(), 0, "no undo step added");
}

/// One frame of the canvas on an 800 × 600 window with `events`.
fn canvas_frame(app: &mut VectorcraftApp, events: Vec<egui::Event>) {
    let ctx = app.ui_ctx.clone().unwrap();
    let raw =
        egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))), events, ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| crate::canvas::show(app, ui));
    out.textures_delta.clear();
}

fn primary(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
}

/// The actual status bar's painted text, including its busy indicator.
fn status_text(app: &mut VectorcraftApp) -> String {
    let ctx = app.ui_ctx.clone().unwrap();
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 600.0))), ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| crate::chrome::status_bar(app, ui));
    out.textures_delta.clear();
    crate::tests_labels::text_shapes(&out).iter().map(|(t, _)| t.galley.text()).collect::<Vec<_>>().join("\n")
}

/// The busy indicator shows the waiting message for a decoded paste, independently of ui.status.
/// A read still in flight, a failed read and a disconnected reader keep the reading label.
#[test]
fn the_status_bar_distinguishes_a_waiting_paste_from_a_read() {
    for fails in [false, true] {
        let mut app = paste_during_a_press();
        wait(&mut app);
        let p = app.placing.pending.first_mut().unwrap();
        let result = p.done.recv().unwrap();
        let (tx, done) = channel();
        p.done = done;
        poll(&mut app);
        assert!(status_text(&mut app).contains("Pasting…"), "a read still in flight");
        if fails {
            tx.send(Err("read failed".into())).unwrap();
        } else {
            tx.send(result).unwrap();
        }
        poll(&mut app);
        app.status("Another message");
        let shown = status_text(&mut app);
        assert_eq!(shown.contains(WAITING), !fails, "{shown}");
        assert_eq!(shown.contains("Pasting…"), fails, "{shown}");
        // Once consumed, another poll must keep the cached result rather than treating the reader
        // as disconnected. Cancel also clears the busy indicator without replacing a newer message.
        drop(tx);
        poll(&mut app);
        assert_eq!(status_text(&mut app), shown);
        cancel_all(&mut app);
        assert!(status_text(&mut app).contains("Another message"));
    }

    let mut app = paste_during_a_press();
    wait(&mut app);
    let (tx, done) = channel();
    app.placing.pending[0].done = done;
    drop(tx);
    poll(&mut app);
    assert!(status_text(&mut app).contains("Pasting…"), "a disconnected reader does not promise a paste");
    let view = app.view_info();
    crate::canvas::dispatch(&mut app, &vectorcraft_tools::PointerEvent::new(vectorcraft_tools::PointerKind::Up, 380.0, 270.0), view);
    let before = state(&app);
    poll(&mut app);
    assert!(app.placing.pending.is_empty());
    assert!(status_text(&mut app).contains("the file stopped being read"));
    let after = state(&app);
    assert!(after.0 == before.0 && after.2 == before.2, "a disconnected reader pastes nothing and records no undo step");
}

/// A decoded paste behind a question uses the waiting busy label until the question closes.
#[test]
fn the_status_bar_shows_a_paste_waiting_for_a_dialog() {
    let (mut app, _) = pasting_app(true, Some(Flavour { mime: PNG, data: picture(Png, 60, 40) }), None, true);
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    let question = crate::tests::picks::show_question(&mut app);
    poll_read(&mut app);
    assert!(status_text(&mut app).contains(WAITING));
    assert_eq!(app.placing.pending.len(), 1);
    crate::tests::picks::close_shown(&mut app, question);
    poll(&mut app);
    assert!(app.placing.pending.is_empty());
    assert!(!status_text(&mut app).contains(WAITING));
    let pasted = app.session.doc().unwrap().selection.objects.first().and_then(|id| app.session.doc().unwrap().doc.node(*id));
    assert!(matches!(pasted.map(|n| &n.kind), Some(vectorcraft_doc::NodeKind::Image(_))));
}

/// A Paste the user gives with another app's 60 × 40 PNG on the clipboard, read off the UI thread, while the Selection
/// tool's marquee press from (350, 250) to (380, 270) is held in the engine → the app.
fn paste_during_a_press() -> VectorcraftApp {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let (mut app, _) = pasting_app(true, Some(Flavour { mime: PNG, data: picture(Png, 60, 40) }), None, true);
    canvas_frame(&mut app, vec![]);
    app.select_tool("selection");
    let view = app.view_info();
    for (kind, x, y) in [(PointerKind::Down, 350.0, 250.0), (PointerKind::Drag, 380.0, 270.0)] {
        crate::canvas::dispatch(&mut app, &PointerEvent::new(kind, x, y), view);
    }
    assert!(app.session.tool_busy() && app.session.pointer_held());
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    assert_eq!(app.placing.pending.len(), 1);
    app
}

/// A paste whose bitmap is ready while a press is held waits and says so in the status bar. When the canvas gave the
/// tool that press and its release never came (the framework holds no gesture and no button is down), the next canvas
/// frame drops the press, and the paste goes in.
#[test]
fn a_paste_waiting_on_a_press_whose_release_was_lost_is_pasted() {
    let mut app = paste_during_a_press();
    // The press came from the canvas, which keeps where it landed until its release or cancel.
    app.canvas.grab = Some(craft_geom::Point::new(350.0, 250.0));
    let undo = app.session.doc().unwrap().history.undo.len();
    poll_read(&mut app);
    assert_eq!(app.placing.pending.len(), 1, "the paste waits for the press");
    assert_eq!(app.ui.status, WAITING);
    assert!(status_text(&mut app).contains(WAITING));
    canvas_frame(&mut app, vec![]);
    assert!(app.canvas.grab.is_none() && !app.session.pointer_held() && !app.session.tool_busy(), "the lost press is dropped");
    poll(&mut app);
    assert!(app.placing.pending.is_empty(), "the paste goes in");
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1, "one undo step, the paste's");
    assert_eq!(st.selection.objects.len(), 1, "the picture is selected");
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
}

/// The Home screen shown during a press the canvas gave the tool draws no canvas for its release to reach: the press is
/// dropped there once no button is down, so nothing waits for it.
#[test]
fn the_home_screen_drops_a_press_whose_release_was_lost() {
    let mut app = paste_during_a_press();
    app.canvas.grab = Some(craft_geom::Point::new(350.0, 250.0));
    app.ui.home = Some(crate::menus::home_key(&app));
    canvas_frame(&mut app, vec![]);
    assert!(crate::menus::home_showing(&app), "the Home screen shows");
    assert!(app.canvas.grab.is_none() && !app.session.pointer_held() && !app.session.tool_busy(), "the lost press is dropped");
    assert!(!crate::canvas::edit_in_progress(&app), "nothing waits for it");
}

/// A paste still waits for a drag the user holds on the canvas, frame after frame, and goes in once it is released.
#[test]
fn a_paste_waits_for_a_drag_held_on_the_canvas() {
    let (mut app, _) = pasting_app(true, Some(Flavour { mime: PNG, data: picture(Png, 60, 40) }), None, true);
    canvas_frame(&mut app, vec![]);
    app.select_tool("selection");
    let view = app.canvas_view().unwrap();
    let (from, to) = (view.to_screen(craft_geom::Point::new(350.0, 250.0)), view.to_screen(craft_geom::Point::new(380.0, 270.0)));
    canvas_frame(&mut app, vec![egui::Event::PointerMoved(from), primary(from, true)]);
    canvas_frame(&mut app, vec![egui::Event::PointerMoved(to)]);
    assert!(app.canvas.grab.is_some() && app.session.tool_busy() && app.session.pointer_held());
    let undo = app.session.doc().unwrap().history.undo.len();
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    poll_read(&mut app);
    for _ in 0..3 {
        canvas_frame(&mut app, vec![]);
        poll(&mut app);
        assert_eq!(app.placing.pending.len(), 1, "the paste waits while the drag is held");
        assert!(app.session.pointer_held(), "the held press stays the tool's");
    }
    assert_eq!(app.ui.status, WAITING);
    canvas_frame(&mut app, vec![primary(to, false)]);
    poll(&mut app);
    assert!(app.placing.pending.is_empty(), "the paste goes in after the release");
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1, "one undo step, the paste's");
    let pasted = st.selection.objects.first().and_then(|id| st.doc.node(*id)).map(|n| &n.kind);
    assert!(matches!(pasted, Some(vectorcraft_doc::NodeKind::Image(_))), "the picture is pasted and selected: {pasted:?}");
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
    assert_eq!(app.placing.pending.len(), 1, "the paste waits");
}

/// A press delivered outside the canvas is not the canvas's to drop.
#[test]
fn a_press_not_owned_by_the_canvas_is_kept() {
    let mut app = paste_during_a_press();
    assert!(app.canvas.grab.is_none());
    canvas_frame(&mut app, vec![]);
    poll_read(&mut app);
    assert!(app.session.pointer_held() && app.session.tool_busy(), "the press stays held");
    assert_eq!(app.placing.pending.len(), 1, "the paste still waits for its press");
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
        assert_eq!(app.placing.pending.len(), 1, "fails: {fails}: the paste waits for the press");
        assert_eq!(app.ui.status, "Pasting…", "fails: {fails}");
        assert!(status_text(&mut app).contains("Pasting…"), "a failed decode keeps the reading label");
        crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::Up, 380.0, 270.0), view);
        poll(&mut app);
        assert!(app.placing.pending.is_empty());
        assert!(app.ui.status.starts_with("Couldn't paste from the clipboard: "), "fails: {fails}: {}", app.ui.status);
        let after = state(&app);
        assert!(after.0 == before.0 && after.2 == before.2, "fails: {fails}: nothing is pasted and no undo step is recorded");
    }
}

/// Cancel Place drops a paste that waits for a press: nothing is pasted, the status bar clears and no undo step is
/// recorded, also once the press ends.
#[test]
fn canceling_drops_a_waiting_paste() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut app = paste_during_a_press();
    let before = state(&app);
    poll_read(&mut app);
    assert_eq!(app.ui.status, WAITING);
    assert!(crate::menus::enabled(&app, "file.cancelPlace"));
    let cancelled = app.run("file.cancelPlace", json!({})).unwrap();
    assert_eq!(cancelled["cancelled"], 1);
    assert!(app.placing.pending.is_empty());
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
    assert!(!crate::menus::enabled(&app, "file.cancelPlace"));
    let view = app.view_info();
    crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::Up, 380.0, 270.0), view);
    poll(&mut app);
    let after = state(&app);
    assert!(after.0 == before.0, "nothing is pasted");
    assert_eq!(after.2, before.2, "no undo step");
}

/// Canceling an unfinished or disconnected read never waits for it and does not apply its paste.
#[test]
fn canceling_a_paste_without_a_result_leaves_the_document_unchanged() {
    for disconnected in [false, true] {
        let mut app = paste_during_a_press();
        wait(&mut app);
        let (tx, done) = channel();
        app.placing.pending[0].done = done;
        let tx = if disconnected {
            drop(tx);
            None
        } else {
            Some(tx)
        };
        let before = state(&app);
        assert_eq!(app.run("file.cancelPlace", json!({})).unwrap()["cancelled"], 1);
        assert!(app.placing.pending.is_empty() && app.placing.chains.is_empty());
        if let Some(tx) = tx {
            tx.send(Err("read failed after cancellation".into())).unwrap();
        }
        poll(&mut app);
        assert!(app.placing.canceled_pastes.is_empty(), "the completed or disconnected observation is released");
        assert!(state(&app) == before, "disconnected={disconnected}: no paste or undo step");
    }
}

/// A paste canceled behind one that waits on its Swatch Conflict question leaves their chain, and the question's
/// answer still pastes the first one: then no paste of the chain waits.
#[test]
fn canceling_a_paste_behind_a_swatch_question_leaves_its_chain() {
    let (mut app, _) = pasting_app(true, None, None, true);
    app.run("swatch.new", json!({"name": "Brand", "color": "#ff0000", "global": true})).unwrap();
    let source = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [source], "swatch": "Brand"})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("swatch.new", json!({"name": "Brand", "color": "#0000ff", "global": true})).unwrap();
    crate::menus::invoke(&mut app, "edit.pasteInPlace", json!({}));
    placed(&mut app);
    assert!(swatches_asked(&app));
    app.placing.for_user = true;
    let queued = app.run("edit.pasteInPlace", json!({}));
    app.placing.for_user = false;
    assert_eq!(queued.unwrap()["background"], true);
    assert_eq!(app.placing.chains.len(), 1, "the second paste joins the first one's chain");
    assert_eq!(app.run("file.cancelPlace", json!({})).unwrap()["cancelled"], 1);
    let undo = app.session.doc().unwrap().history.undo.len();
    answer_swatches(&mut app, true);
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1, "the answered paste goes in, as one undo step");
    assert_eq!(st.doc.layers[0].children().unwrap().len(), 1, "one copy is pasted");
    assert!(app.placing.chains.is_empty() && app.placing.latest_chain.is_empty(), "no paste of the chain waits");
}

/// A paste that was queued before its document's type was being edited pastes its characters into that type once Swatch
/// Conflict is answered, over the selection the question was asked for.
#[test]
fn a_queued_paste_of_characters_goes_into_the_type_being_edited() {
    let (mut app, _) = pasting_app(true, None, None, true);
    let brand = |app: &mut VectorcraftApp, color: &str| {
        app.run("swatch.new", json!({"name": "Brand", "color": color, "global": true})).unwrap();
    };
    let type_of = |app: &mut VectorcraftApp, text: &str| app.run("text.create", json!({"x": 20, "y": 200, "text": text})).unwrap()["id"].clone();
    let edit = |app: &mut VectorcraftApp, id: &Value, start: usize, end: usize| {
        let view = app.view_info();
        app.session.select_tool("type", view).unwrap();
        app.session.set_tool_option("textSelection", &json!({"id": id, "start": start, "end": end}));
    };
    brand(&mut app, "#ff0000");
    let source = type_of(&mut app, "Hi");
    app.run("paint.setFill", json!({"ids": [source], "swatch": "Brand"})).unwrap();
    edit(&mut app, &source, 0, 2);
    app.run("edit.copy", json!({})).unwrap();
    crate::background::wait_until(&mut app, |app| !app.clipboard_publishing.is_pending());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    brand(&mut app, "#0000ff");
    let into = type_of(&mut app, "abcd");
    let view = app.view_info();
    app.session.select_tool("selection", view).unwrap();
    crate::menus::invoke(&mut app, "edit.paste", json!({}));
    assert_eq!(app.placing.pending.len(), 1, "the paste is queued");
    // The Type tool takes what was copied last, without a clipboard of the system's to read.
    no_system_clipboard(&mut app);
    edit(&mut app, &into, 1, 3);
    placed(&mut app);
    assert!(swatches_asked(&app) && app.placing.swatch_paste.is_some());
    // What another app copies meanwhile is not what this paste asked about.
    let text = Some(Flavour { mime: TEXT, data: b"xyz".to_vec() });
    app.clipboard = Clipboard::new(OtherApps { bitmap: None, text, converts: true, fails: false, thread: Arc::default(), holds: vec![] });
    answer_swatches(&mut app, true);
    let node = app.session.doc().unwrap().doc.node(NodeId(into.as_u64().unwrap())).unwrap();
    let vectorcraft_doc::NodeKind::Text(t) = &node.kind else { panic!("not type") };
    assert_eq!(t.plain_text(), "aHid", "{}", app.ui.status);
    assert!(app.session.doc().unwrap().doc.swatch("Brand 2").is_some(), "Add brings the copied color");
    assert!(app.placing.chains.is_empty() && app.placing.swatch_paste.is_none(), "no paste waits");
}

/// The selection a failed Replace gives back, after the object it swaps was selected in its place.
fn swapped_out(app: &mut VectorcraftApp, other: NodeId) -> Reselect {
    let user = app.session.doc().unwrap().selection.clone();
    app.run("select.set", json!({"ids": [other.0]})).unwrap();
    let st = app.session.doc().unwrap();
    Reselect { doc: st.uid, swapped: st.selection.clone(), selections: st.selections, art: st.doc.clone(), isolation: st.isolation, user }
}

/// Restore `back`, then check that the journal entries the restore added select the same again
/// when they are run after the swapped object is selected.
fn reselect_and_replay(app: &mut VectorcraftApp, back: &Reselect, other: NodeId) {
    let from = app.session.journal.len();
    reselect(app, back);
    let restored = app.session.doc().unwrap().selection.clone();
    let steps: Vec<(String, serde_json::Value)> = app.session.journal.since(from).to_vec();
    assert!(!steps.is_empty(), "the journal records the restored selection");
    app.run("select.set", json!({"ids": [other.0]})).unwrap();
    for (id, p) in steps {
        app.run(&id, p).unwrap();
    }
    assert_eq!(app.session.doc().unwrap().selection, restored, "the journal replays the restored selection");
}

#[test]
fn a_restored_segment_selection_replays_as_segments() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    app.run("select.segments", json!({"id": mine.0, "segments": [[0, 1], [0, 3]]})).unwrap();
    assert!(!app.session.doc().unwrap().selection.segments.is_empty());
    let back = swapped_out(&mut app, other);
    reselect_and_replay(&mut app, &back, other);
    let segments = &app.session.doc().unwrap().selection.segments[&mine];
    assert_eq!(segments.iter().copied().collect::<Vec<_>>(), [(0, 1), (0, 3)]);
}

#[test]
fn a_restore_inside_a_canceled_undo_group_leaves_the_journal() {
    let mut app = app(false);
    let (_, other) = two_rectangles(&mut app);
    let before = app.session.journal.len();
    app.run("edit.undoGroup.begin", json!({})).unwrap();
    let made = NodeId(app.run("shape.rectangle", json!({"x": 120, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [made.0]})).unwrap();
    let back = swapped_out(&mut app, other);
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![made]);
    let last = app.session.journal.last().cloned().unwrap();
    assert_eq!(last, ("select.set".to_string(), json!({"ids": [made.0]})), "the restore is journaled");
    app.run("edit.undoGroup.end", json!({"cancel": true})).unwrap();
    let left: Vec<&str> = app.session.journal.since(before).iter().map(|(id, _)| id.as_str()).collect();
    assert!(!left.iter().any(|id| *id == "select.set" || *id == "shape.rectangle"), "{left:?}");
}

#[test]
fn a_restored_selection_is_journaled_and_brings_its_paints_back() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    app.run("paint.setFill", json!({"ids": [mine.0], "color": "#ff0000"})).unwrap();
    app.run("paint.setFill", json!({"ids": [other.0], "color": "#0000ff"})).unwrap();
    // Selecting the red rectangle loads its paints for new art.
    app.run("select.none", json!({})).unwrap();
    app.run("select.set", json!({"ids": [mine.0]})).unwrap();
    let red = app.session.paint.clone();
    let back = swapped_out(&mut app, other);
    assert_ne!(app.session.paint, red, "selecting the swapped object loads its paints");
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![mine]);
    assert_eq!(app.session.paint, red, "the restored selection's paints are the paints for new art");
    let last = app.session.journal.last().cloned().unwrap();
    assert_eq!(last, ("select.set".to_string(), json!({"ids": [mine.0]})), "the journal records the restored selection");
    // Replayed, the journal leaves the same paints for new art.
    app.run("select.set", json!({"ids": [other.0]})).unwrap();
    app.run(&last.0, last.1).unwrap();
    assert_eq!(app.session.paint, red, "the replay loads the same paints");
}

#[test]
fn a_restored_selection_gives_new_art_its_appearance_with_basic_appearance_off() {
    let mut app = app(false);
    app.session.prefs.new_art_basic = false;
    let (mine, other) = two_rectangles(&mut app);
    app.run("paint.setFill", json!({"ids": [mine.0], "color": "#ff0000"})).unwrap();
    app.run("paint.setFill", json!({"ids": [other.0], "color": "#0000ff"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("select.set", json!({"ids": [mine.0]})).unwrap();
    let red = app.session.paint.clone();
    let back = swapped_out(&mut app, other);
    assert_ne!(app.session.paint, red, "new art takes the swapped object's appearance");
    reselect(&mut app, &back);
    assert_eq!(app.session.paint, red, "new art takes the restored object's appearance again");
}

#[test]
fn a_restore_after_a_defaults_only_paint_gives_new_art_the_restored_appearance() {
    let mut app = app(false);
    app.session.prefs.new_art_basic = false;
    let (mine, other) = two_rectangles(&mut app);
    app.run("paint.setFill", json!({"ids": [mine.0], "color": "#ff0000"})).unwrap();
    app.run("paint.setFill", json!({"ids": [other.0], "color": "#0000ff"})).unwrap();
    app.run("select.set", json!({"ids": [mine.0, other.0]})).unwrap();
    let back = swapped_out(&mut app, mine);
    let red = app.session.paint.clone();
    app.run("paint.setFill", json!({"color": "#00ff00", "defaultsOnly": true})).unwrap();
    assert_ne!(app.session.paint, red, "the defaults-only paint changes the defaults");
    let from = app.session.journal.len();
    reselect(&mut app, &back);
    assert_eq!(app.session.paint, red, "new art takes the restored selection's appearance");
    // Replayed after the same defaults-only paint, the journal leaves the same defaults.
    let steps: Vec<(String, serde_json::Value)> = app.session.journal.since(from).to_vec();
    app.run("select.set", json!({"ids": [mine.0]})).unwrap();
    app.run("paint.setFill", json!({"color": "#00ff00", "defaultsOnly": true})).unwrap();
    for (id, p) in steps {
        app.run(&id, p).unwrap();
    }
    assert_eq!(app.session.paint, red, "the replay gives new art the same appearance");
}

#[test]
fn a_restored_symbol_part_leaves_the_paints_as_its_replay_does() {
    let mut app = app(false);
    let rect = |app: &mut VectorcraftApp, x: i32, color: &str| {
        let id = app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("paint.setFill", json!({"ids": [id], "color": color})).unwrap();
        id
    };
    let (left, right) = (rect(&mut app, 10, "#ff0000"), rect(&mut app, 40, "#00ff00"));
    let other = NodeId(rect(&mut app, 120, "#0000ff"));
    let instance = app.run("symbol.new", json!({"type": "dynamic", "ids": [left, right]})).unwrap()["id"].as_u64().unwrap();
    app.run("symbol.instance.selectPart", json!({"id": instance, "path": [0]})).unwrap();
    let back = swapped_out(&mut app, other);
    let blue = app.session.paint.clone();
    let from = app.session.journal.len();
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.symbol_part.as_ref().map(|p| p.path.clone()), Some(vec![0]));
    // `symbol.instance.selectPart` keeps the paints for new art, and so does the restore.
    assert_eq!(app.session.paint, blue, "the restored part keeps the paints for new art");
    let steps: Vec<(String, serde_json::Value)> = app.session.journal.since(from).to_vec();
    assert!(steps.iter().any(|(id, _)| id == "symbol.instance.selectPart"), "{steps:?}");
    app.run("select.set", json!({"ids": [other.0]})).unwrap();
    for (id, p) in steps {
        app.run(&id, p).unwrap();
    }
    assert_eq!(app.session.paint, blue, "the replay leaves the same paints");
}

/// The objects selected before the swap, with two rectangles drawn: the user's and the swapped one.
fn two_rectangles(app: &mut VectorcraftApp) -> (NodeId, NodeId) {
    let mut rect = |x| NodeId(app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let (mine, other) = (rect(10.0), rect(60.0));
    app.run("select.set", json!({"ids": [mine.0]})).unwrap();
    (mine, other)
}

#[test]
fn a_raised_revision_alone_does_not_block_the_restore() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    let back = swapped_out(&mut app, other);
    // The rollback of a failed Replace puts the document back as it was and raises its revision
    // (`Session::place_read`), which this does alone.
    let uid = app.session.doc().unwrap().uid;
    app.session.document_mut(uid).unwrap().revision += 1;
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![mine], "the user's selection comes back");
}

#[test]
fn a_selection_undo_and_redo_gave_back_is_kept() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    app.run("select.set", json!({"ids": [other.0]})).unwrap();
    app.run("artboard.setProps", json!({"index": 0, "name": "Front"})).unwrap();
    app.run("select.set", json!({"ids": [mine.0]})).unwrap();
    let back = swapped_out(&mut app, other);
    app.run("edit.undo", json!({})).unwrap();
    app.run("edit.redo", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![other], "Redo selects the object again");
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![other], "the selection Redo gave back is kept");
}

#[test]
fn a_selection_isolation_gave_back_is_kept() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    let group = NodeId(app.run("object.group", json!({ "ids": [other.0] })).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [mine.0]})).unwrap();
    let back = swapped_out(&mut app, group);
    app.run("object.isolate", json!({"id": group.0})).unwrap();
    app.run("object.exitIsolation", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![group], "leaving isolation selects the group again");
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![group], "the selection leaving isolation made is kept");
}

#[test]
fn a_selection_a_batch_step_gave_back_is_kept() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    let group = NodeId(app.run("object.group", json!({ "ids": [other.0] })).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [mine.0]})).unwrap();
    let back = swapped_out(&mut app, group);
    let steps = json!([{"command": "object.isolate", "params": {"id": group.0}}, {"command": "object.exitIsolation"}]);
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![group], "leaving isolation selects the group again");
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![group], "the selection the batch made is kept");
}

#[test]
fn leaving_isolation_onto_the_swapped_group_keeps_it_selected() {
    let mut app = app(false);
    let (_, other) = two_rectangles(&mut app);
    let group = NodeId(app.run("object.group", json!({ "ids": [other.0] })).unwrap()["id"].as_u64().unwrap());
    app.run("object.isolate", json!({"id": group.0})).unwrap();
    app.run("select.set", json!({"ids": [other.0]})).unwrap();
    let back = swapped_out(&mut app, group);
    app.run("object.exitIsolation", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![group], "leaving isolation selects the group");
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![group], "the selection leaving isolation made is kept");
}

#[test]
fn a_selection_a_lock_and_unlock_batch_gave_back_is_kept() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    app.run("select.set", json!({"ids": [mine.0]})).unwrap();
    let back = swapped_out(&mut app, other);
    let steps = json!([{"command": "object.lock"}, {"command": "object.unlockAll"}]);
    app.run("command.batch", json!({"commands": steps})).unwrap();
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![other], "Unlock All selects what it unlocks");
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![other], "the selection the batch made is kept");
}

#[test]
fn a_selection_is_not_restored_into_another_isolation() {
    let mut app = app(false);
    let (_, other) = two_rectangles(&mut app);
    let group = NodeId(app.run("object.group", json!({ "ids": [other.0] })).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": []})).unwrap();
    let mut back = swapped_out(&mut app, group);
    app.run("object.isolate", json!({"id": group.0})).unwrap();
    app.run("select.set", json!({"ids": [group.0]})).unwrap();
    let st = app.session.doc().unwrap();
    (back.swapped, back.selections) = (st.selection.clone(), st.selections);
    let selected = st.selection.objects.clone();
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, selected, "the selection made in isolation is kept");
}

#[test]
fn a_command_that_fails_and_puts_the_selection_back_does_not_block_the_restore() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    let back = swapped_out(&mut app, other);
    let far = NodeId(app.run("shape.rectangle", json!({"x": 300, "y": 300, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [other.0]})).unwrap();
    let mut back = back;
    let st = app.session.doc().unwrap();
    (back.swapped, back.selections, back.art) = (st.selection.clone(), st.selections, st.doc.clone());
    assert!(app.run("object.pathfinder.intersect", json!({"ids": [other.0, far.0]})).is_err(), "disjoint shapes have no intersection");
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![other], "the failed command puts the selection back");
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![mine], "the user's selection comes back");
}

#[test]
fn a_symbol_part_is_not_restored_after_an_edit() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    let mut back = swapped_out(&mut app, other);
    back.user.symbol_part = Some(vectorcraft_doc::SymbolPart { instance: mine, path: vec![0] });
    app.run("artboard.setProps", json!({"index": 0, "name": "Front"})).unwrap();
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![other], "a part of art that may have changed is not restored");
}

#[test]
fn selected_anchors_of_a_reversed_path_are_not_restored() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    app.run("select.anchors", json!({"id": mine.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    let back = swapped_out(&mut app, other);
    app.run("path.reverse", json!({"ids": [mine.0], "reversed": true})).unwrap();
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![other], "the edit keeps the selection");
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![other], "anchor numbers of the edited path are not restored");
}

#[test]
fn an_edit_that_keeps_the_selection_still_restores_it() {
    let mut app = app(false);
    let (mine, other) = two_rectangles(&mut app);
    let back = swapped_out(&mut app, other);
    let revision = app.session.doc().unwrap().revision;
    app.run("artboard.setProps", json!({"index": 0, "name": "Front"})).unwrap();
    assert_ne!(app.session.doc().unwrap().revision, revision, "the edit changes the document");
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![other], "the edit keeps the selection");
    reselect(&mut app, &back);
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![mine], "the user's selection comes back");
}

#[test]
fn a_restored_selection_leaves_out_guides_locked_since() {
    let mut app = app(false);
    let other = NodeId(app.run("shape.rectangle", json!({"x": 60, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    app.run("guide.add", json!({"vertical": true, "pos": 40})).unwrap();
    app.run("select.set", json!({"ids": []})).unwrap();
    app.run("guide.select", json!({"indexes": [0]})).unwrap();
    assert_eq!(app.session.doc().unwrap().selection.guides.len(), 1, "the ruler guide is selected");
    let mut back = swapped_out(&mut app, other);
    app.run("view.guides.lock", json!({"locked": true})).unwrap();
    let st = app.session.doc().unwrap();
    (back.swapped, back.selections) = (st.selection.clone(), st.selections);
    reselect(&mut app, &back);
    assert!(app.session.doc().unwrap().selection.guides.is_empty(), "the locked guide is not selected again");
}

#[test]
fn a_restored_selection_keeps_new_art_on_a_locked_artboard() {
    let mut app = app(false);
    app.run("artboard.setProps", json!({"index": 0, "locked": true})).unwrap();
    let mut rect = |x| NodeId(app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let (other, drawn) = (rect(60.0), rect(10.0));
    assert_eq!(app.session.doc().unwrap().selection.objects, vec![drawn], "new art is selected");
    let back = swapped_out(&mut app, other);
    reselect(&mut app, &back);
    let st = app.session.doc().unwrap();
    assert_eq!(st.selection.objects, vec![drawn], "the new art is selected again");
    assert!(st.selection.new_art.contains(&drawn), "it is still new art");
}

/// A picture dropped while a panel shows in its icon column's flyout is placed while the flyout stays open: the flyout
/// asks nothing, so the read does not wait for it to close and the status bar does not stay at "Placing" (#10738).
#[test]
fn a_file_dropped_while_a_panel_shows_in_its_flyout_is_placed() {
    let mut app = app(true);
    let ctx = app.ui_ctx.clone().expect("a window");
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
    assert!(app.placing.pending.is_empty(), "the file was placed");
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    assert!(!app.ui.status.starts_with("Placing"), "{}", app.ui.status);
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the flyout stays open");
}
