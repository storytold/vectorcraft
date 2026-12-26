//! The system clipboard's formats through a headless fake service (M4.57): what Copy publishes,
//! what Paste takes from other apps (bitmaps, PDF, text), the Paste menu and keyboard paste.

use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};

use craft::platform::clipboard::{
    ClipboardBackend, ClipboardError, ClipboardImage, CopyPart, EventClipboard, Flavor, FlavorWithText, RGBA8, TryLaterRead, TryLaterReadWithText,
};
use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeKind};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::clipboard::Clipboard as InternalClipboard;
use vectorcraft_engine::cmd::clipboard::{AICB, BITMAP, EMF, Flavour, OBJECTS, PASTE_ORDER, PDF, PNG, PRIVATE, PUBLIC_ORDER, SVG, TEXT};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::sysclip::{SystemPaste, UNREADABLE, engine_flavour};
use crate::{Services, VectorcraftApp, background};

include!("../tests/support/tests/sysclip.rs");

/// The fake clipboard's contents: what the app wrote, or what "another app" copied.
#[derive(Default)]
pub(super) struct Board {
    flavours: Vec<Flavour>,
    /// The app wrote what the clipboard holds (the platform's owner marker): nothing was copied since.
    ours: bool,
    /// How many times the app wrote it.
    writes: usize,
    /// Another app has the clipboard open: the app's writes fail and change nothing, and reads
    /// find nothing.
    locked: bool,
    /// The app's writes empty the clipboard and then fail.
    partial: bool,
    /// With `partial`, the formats other than text are written before the failure.
    partial_keeps_others: bool,
    /// Another app copies this while the app's write tries to open the clipboard, and the write
    /// fails.
    race: Option<Flavour>,
    /// With `race`, the other app's copy also carries the app's formats other than text.
    race_with_our_formats: bool,
    /// The app's writes fail and change nothing; reads still work.
    refuse: bool,
    /// `has` finds text only, as the Linux clipboard's does.
    text_only_has: bool,
    /// How many times `has` was asked.
    has_calls: usize,
    /// The types of each read, in order.
    reads: Vec<Vec<String>>,
    /// How many times the text alone was read.
    text_reads: usize,
    /// The clipboard's change counter: every copy and every write moves it.
    changes: u64,
    /// Another app copies this right after the app's next read of the paste order.
    copy_after_first_read: Option<Vec<Flavour>>,
    /// Another app copies this right before the app's next read of a bitmap alone.
    copy_before_bitmap_read: Option<Vec<Flavour>>,
    /// Another app copies this right before the app's next read of text alone.
    copy_before_text_read: Option<Vec<Flavour>>,
    /// Another app copies this right after the app's next read that gives this type.
    copy_after_type: Option<(&'static str, Vec<Flavour>)>,
    /// The work of every read prepared for later reads what the clipboard holds when it runs.
    defer_reads: bool,
    /// A read of a bitmap alone moves the change counter and leaves what the clipboard holds as it
    /// is, as when the app that copied supplies the bitmap only once it is asked for (delayed
    /// rendering).
    render_on_bitmap_read: bool,
    /// Start the bitmap transfer only when the returned work runs.
    defer_bitmap_read: bool,
    /// The other apps' formats and the text are read only when the returned work runs, as the
    /// clipboards of macOS and Linux read them.
    defer_public_reads: bool,
    /// Once the app has read the text, asking for these formats finds the clipboard busy.
    busy_after_text_read: Option<&'static [&'static str]>,
    /// The file-list transfer started by the deferred paste still occupies the text reader.
    busy_text_probe: bool,
    /// Text observation made after a deferred bitmap transfer fails.
    fail_bitmap_observation: bool,
    /// The backend returns a bitmap without observing its accompanying text.
    omit_bitmap_observation: bool,
}

impl Board {
    /// Another app copies `flavours`.
    fn copy_elsewhere(&mut self, flavours: Vec<Flavour>) {
        self.flavours = flavours;
        self.ours = false;
        self.changes += 1;
    }
}

/// A [`ClipboardBackend`] over a shared [`Board`]. It is `Send`, so the board is shared through a
/// mutex: the test keeps the other end to look at what the app wrote and to copy "elsewhere".
pub(super) struct Fake(Arc<Mutex<Board>>);

impl Fake {
    fn board(&self) -> MutexGuard<'_, Board> {
        self.0.lock().unwrap()
    }

    fn find(&self, mimes: &[&str]) -> Option<Flavour> {
        let b = self.board();
        if b.locked {
            return None;
        }
        let matches = |m: &str, f: &Flavour| f.mime == m || (m == BITMAP && f.mime.starts_with("image/") && f.mime != SVG);
        mimes.iter().find_map(|m| b.flavours.iter().find(|f| matches(m, f)).cloned())
    }
}

/// `png` as the raw bitmap a backend reads a bitmap as ([`RGBA8`]): width and height as little-endian
/// `u32`s, then straight RGBA8 pixels.
fn raw_bitmap(png: &[u8]) -> Option<Vec<u8>> {
    let img = image::load_from_memory(png).ok()?.to_rgba8();
    let mut raw = [img.width().to_le_bytes(), img.height().to_le_bytes()].concat();
    raw.extend_from_slice(img.as_raw());
    Some(raw)
}

impl ClipboardBackend for Fake {
    fn write(&mut self, flavors: &[Flavor]) -> Result<usize, ClipboardError> {
        let ours: Vec<Flavour> = flavors.iter().cloned().filter_map(engine_flavour).collect();
        let mut b = self.board();
        if b.locked || b.refuse {
            return Err(ClipboardError::Other("another app has the clipboard open".into()));
        }
        if let Some(copied) = b.race.take() {
            b.flavours = vec![copied];
            if b.race_with_our_formats {
                b.flavours.extend(ours.into_iter().filter(|f| f.mime != TEXT));
            }
            b.ours = false;
            b.changes += 1;
            return Err(ClipboardError::Other("another app has the clipboard open".into()));
        }
        if b.partial {
            b.flavours = if b.partial_keeps_others { ours.into_iter().filter(|f| f.mime != TEXT).collect() } else { vec![] };
            b.changes += 1;
            return Err(ClipboardError::Other("a format could not be written".into()));
        }
        *b = Board { flavours: ours, ours: true, writes: b.writes + 1, changes: b.changes + 1, ..std::mem::take(&mut *b) };
        Ok(0)
    }

    fn read(&mut self, mimes: &[&str], _limit: u64) -> Result<Option<Flavor>, ClipboardError> {
        self.board().reads.push(mimes.iter().map(|m| m.to_string()).collect());
        if mimes == [TEXT] {
            let mut b = self.board();
            b.text_reads += 1;
            if b.busy_text_probe {
                return Err(ClipboardError::Busy);
            }
            if let Some(copied) = b.copy_before_text_read.take() {
                b.copy_elsewhere(copied);
            }
        }
        if mimes == [BITMAP] {
            let mut b = self.board();
            if let Some(copied) = b.copy_before_bitmap_read.take() {
                b.copy_elsewhere(copied);
            }
            if b.render_on_bitmap_read {
                b.changes += 1;
            }
        }
        let found = self.find(mimes);
        // The first read of the paste order: all of it, or the other apps' formats a deferred paste
        // reads after the copies.
        if mimes == PASTE_ORDER || mimes == PUBLIC_ORDER {
            let mut b = self.board();
            if let Some(copied) = b.copy_after_first_read.take() {
                b.copy_elsewhere(copied);
            }
        }
        if let Some(f) = &found {
            let mut b = self.board();
            if let Some((_, copied)) = b.copy_after_type.take_if(|(mime, _)| *mime == f.mime) {
                b.copy_elsewhere(copied);
            }
        }
        Ok(found.map(|f| {
            // A bitmap found as "any bitmap" comes back raw, as a backend reads one.
            let any_bitmap = f.mime.starts_with("image/") && f.mime != SVG && mimes.contains(&BITMAP) && !mimes.contains(&f.mime);
            match any_bitmap.then(|| raw_bitmap(&f.data)).flatten() {
                Some(raw) => Flavor::new(RGBA8, raw),
                None => Flavor::new(f.mime, f.data),
            }
        }))
    }

    fn try_read_later(&mut self, mimes: &[&str], limit: u64) -> Result<Option<TryLaterRead>, ClipboardError> {
        {
            let b = self.board();
            if b.text_reads > 0 && b.busy_after_text_read.is_some_and(|busy| mimes == busy) {
                return Err(ClipboardError::Busy);
            }
        }
        if mimes == [BITMAP] && self.board().defer_bitmap_read {
            let mut backend = Fake(Arc::clone(&self.0));
            return Ok(Some(Box::new(move || backend.read(&[BITMAP], limit))));
        }
        let defer = {
            let b = self.board();
            b.defer_reads || (b.defer_public_reads && (mimes == PUBLIC_ORDER || mimes == [TEXT]))
        };
        if defer {
            let held = self.find(mimes).is_some();
            let mut backend = Fake(Arc::clone(&self.0));
            let mimes: Vec<String> = mimes.iter().map(|m| (*m).to_string()).collect();
            return Ok(held.then(|| -> TryLaterRead { Box::new(move || backend.read(&mimes.iter().map(String::as_str).collect::<Vec<_>>(), limit)) }));
        }
        Ok(self.read(mimes, limit)?.map(|f| -> TryLaterRead { Box::new(move || Ok(Some(f))) }))
    }

    fn try_read_later_with_text(&mut self, mimes: &[&str], limit: u64, _text_limit: u64) -> Result<Option<TryLaterReadWithText>, ClipboardError> {
        let Some(read) = self.try_read_later(mimes, limit)? else { return Ok(None) };
        let shared = Arc::clone(&self.0);
        Ok(Some(Box::new(move || {
            let Some(flavor) = read()? else { return Ok(None) };
            let b = shared.lock().unwrap();
            if b.fail_bitmap_observation || b.omit_bitmap_observation {
                return Ok(Some(FlavorWithText { flavor, text: None }));
            }
            let text = b.flavours.iter().find(|f| f.mime == TEXT).ok_or_else(|| crate::sysclip::ClipboardReadError::OfferChanged.into_platform())?;
            Ok(Some(FlavorWithText { flavor, text: Some(text.data.clone()) }))
        })))
    }

    fn read_image(&mut self, _limit: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        let img = self.find(&[BITMAP]).and_then(|f| image::load_from_memory(&f.data).ok()).map(|img| img.to_rgba8());
        Ok(img.map(|img| ClipboardImage { width: img.width(), height: img.height(), rgba: img.into_raw() }))
    }

    fn read_files(&mut self, _limit: usize) -> Result<Option<Vec<std::path::PathBuf>>, ClipboardError> {
        Ok(None)
    }

    fn owns(&mut self) -> Option<bool> {
        Some(self.board().ours)
    }

    fn has(&mut self, mimes: &[&str]) -> bool {
        self.board().has_calls += 1;
        if self.board().text_only_has {
            return mimes.contains(&TEXT) && self.find(&[TEXT]).is_some();
        }
        self.find(mimes).is_some()
    }

    fn formats(&mut self) -> Vec<String> {
        self.board().flavours.iter().map(|f| f.mime.to_string()).collect()
    }
}

/// A fake clipboard and the board the test looks at it through. A test that builds its own app
/// installs the fake with `Services::clipboard`.
pub(super) fn fake() -> (Fake, Arc<Mutex<Board>>) {
    let board = Arc::new(Mutex::new(Board::default()));
    (Fake(board.clone()), board)
}

/// Services with a fake system clipboard, for a test elsewhere that reads what a Copy wrote
/// through [`VectorcraftApp::written_clipboard_text`].
pub(crate) fn fake_clipboard_services() -> Services {
    Services { clipboard: Some(Box::new(fake().0)), ..Default::default() }
}

pub(crate) fn write_refusing_clipboard(held: &str) -> impl ClipboardBackend {
    let (fake, board) = fake();
    copy_elsewhere(&board, vec![(TEXT, held.as_bytes().to_vec())]);
    refuse_writes(&board, true);
    fake
}

/// A clipboard that holds the text `held` until a write empties it and fails.
pub(crate) fn write_emptying_clipboard(held: &str) -> impl ClipboardBackend {
    let (fake, board) = fake();
    copy_elsewhere(&board, vec![(TEXT, held.as_bytes().to_vec())]);
    fail_writes_after_emptying(&board, false);
    fake
}

/// An app with a document and a fake system clipboard, the view centred on (250, 180). On Copy:
/// PDF is off: a PDF is dated to the second it is made in, so the formats a test compares byte for
/// byte would differ when the clock moves between two copies.
pub(super) fn app() -> (VectorcraftApp, Arc<Mutex<Board>>) {
    let (fake, board) = fake();
    let changes = Arc::clone(&board);
    let services = Services {
        clipboard: Some(Box::new(fake)),
        clipboard_changes: Some(Box::new(move || Some(changes.lock().unwrap().changes))),
        ..Default::default()
    };
    let mut session = Session::new();
    session.prefs.copy_as_pdf = false;
    let mut app = VectorcraftApp::new(session, services);
    run(&mut app, "file.new", json!({"width": 400, "height": 300}));
    let v = app.view_mut().unwrap();
    (v.center, v.fitted) = (Point::new(250.0, 180.0), true);
    (app, board)
}

/// Another app copies `flavours`.
pub(super) fn copy_elsewhere(board: &Arc<Mutex<Board>>, flavours: Vec<(&'static str, Vec<u8>)>) {
    let flavours = flavours.into_iter().map(|(mime, data)| Flavour { mime, data }).collect();
    board.lock().unwrap().copy_elsewhere(flavours);
}

/// How many times the app asked the fake clipboard's `has`.
pub(super) fn has_calls(board: &Arc<Mutex<Board>>) -> usize {
    board.lock().unwrap().has_calls
}

/// Another app opens the clipboard (`true`) or closes it.
pub(super) fn lock(board: &Arc<Mutex<Board>>, locked: bool) {
    board.lock().unwrap().locked = locked;
}

/// The fake clipboard's `has` finds text only, as the Linux clipboard's does.
pub(super) fn has_text_only(board: &Arc<Mutex<Board>>) {
    board.lock().unwrap().text_only_has = true;
}

/// The app's writes fail (`true`) and change nothing, while reads still work.
pub(super) fn refuse_writes(board: &Arc<Mutex<Board>>, refuse: bool) {
    board.lock().unwrap().refuse = refuse;
}

/// Another app holds the clipboard open (`true`), so a read of its text is busy, or closes it.
pub(super) fn set_busy(board: &Arc<Mutex<Board>>, busy: bool) {
    board.lock().unwrap().busy_text_probe = busy;
}

/// Another app copies `flavours` right before the app's next read of text alone.
pub(super) fn copy_before_next_text_read(board: &Arc<Mutex<Board>>, flavours: Vec<(&'static str, Vec<u8>)>) {
    let flavours = flavours.into_iter().map(|(mime, data)| Flavour { mime, data }).collect();
    board.lock().unwrap().copy_before_text_read = Some(flavours);
}

/// The other apps' formats and the text are read only when the work of a deferred read runs.
pub(super) fn defer_public_reads(board: &Arc<Mutex<Board>>) {
    board.lock().unwrap().defer_public_reads = true;
}

/// Another app opens the clipboard once the app has read its text: asking for `mimes` is then busy.
pub(super) fn busy_after_text_read(board: &Arc<Mutex<Board>>, mimes: &'static [&'static str]) {
    board.lock().unwrap().busy_after_text_read = Some(mimes);
}

/// The app's writes empty the clipboard and then fail, as when one format can't be written; with
/// `keep_others`, the formats other than text are written.
pub(super) fn fail_writes_after_emptying(board: &Arc<Mutex<Board>>, keep_others: bool) {
    let mut b = board.lock().unwrap();
    b.partial = true;
    b.partial_keeps_others = keep_others;
}

/// Another app copies `flavours` right after the app's next read that gives data of type `mime`.
pub(super) fn copy_after_read_of(board: &Arc<Mutex<Board>>, mime: &'static str, flavours: Vec<(&'static str, Vec<u8>)>) {
    let flavours = flavours.into_iter().map(|(mime, data)| Flavour { mime, data }).collect();
    board.lock().unwrap().copy_after_type = Some((mime, flavours));
}

/// With `defer`, the reads the app prepares for later give what the clipboard holds as they run.
pub(super) fn defer_reads(board: &Arc<Mutex<Board>>, defer: bool) {
    board.lock().unwrap().defer_reads = defer;
}

/// Another app copies `data` of type `mime` while the app's next write tries to open the
/// clipboard, and that write fails. With `our_formats`, its copy also carries the app's formats
/// other than text.
pub(super) fn copy_during_next_write(board: &Arc<Mutex<Board>>, mime: &'static str, data: Vec<u8>, our_formats: bool) {
    let mut b = board.lock().unwrap();
    b.race = Some(Flavour { mime, data });
    b.race_with_our_formats = our_formats;
}

pub(super) fn copy_rect(app: &mut VectorcraftApp) {
    let id = run(app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 20}))["id"].clone();
    run(app, "paint.setFill", json!({"color": "#ff0000"}));
    run(app, "select.set", json!({"ids": [id]}));
    run(app, "edit.copy", json!({}));
}

/// How many times the app wrote the clipboard.
pub(super) fn writes(board: &Arc<Mutex<Board>>) -> usize {
    board.lock().unwrap().writes
}

/// The formats the app wrote for other apps (not its own copy or the Craft apps' objects), by type.
pub(super) fn published(board: &Arc<Mutex<Board>>) -> Vec<Flavour> {
    let mut formats: Vec<Flavour> = board.lock().unwrap().flavours.iter().filter(|f| ![PRIVATE, OBJECTS].contains(&f.mime)).cloned().collect();
    formats.sort_by_key(|f| f.mime);
    formats
}

/// The formats the session makes for other apps, by type.
pub(super) fn made(app: &VectorcraftApp) -> Vec<Flavour> {
    let mut formats = app.session.clipboard_flavours();
    formats.sort_by_key(|f| f.mime);
    formats
}

pub(super) fn written(board: &Arc<Mutex<Board>>) -> Vec<&'static str> {
    board.lock().unwrap().flavours.iter().map(|f| f.mime).collect()
}

/// The objects the last paste selected.
pub(super) fn pasted(app: &VectorcraftApp) -> Vec<Node> {
    let st = app.session.active().unwrap();
    st.selection.objects.iter().map(|id| st.doc.node(*id).unwrap().clone()).collect()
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

/// A 4 × 2 px blue PNG.
pub(crate) fn blue_png() -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(4, 2, image::Rgba([0, 0, 255, 255]));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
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
    png
}

/// The paste egui sends for a clipboard with a picture and no text.
fn picture_paste() -> egui::Event {
    egui::Event::PasteImage(std::sync::Arc::new(egui::ColorImage::filled([1, 1], egui::Color32::WHITE)))
}

/// [`app`] with the background worker of a host that writes from any thread, as the desktop app's.
fn app_with_worker() -> (VectorcraftApp, Arc<Mutex<Board>>) {
    let (mut app, board) = app();
    app.services.write_shared = Some(Arc::new(|_: &str, _: &[u8]| Err("no files are written here".into())));
    (app, board)
}

/// [`app_with_worker`], its worker busy with a job labeled `label` (none: another Copy's formats)
/// until the sender is dropped.
pub(super) fn app_with_busy_worker(label: &str) -> (VectorcraftApp, Arc<Mutex<Board>>, Sender<()>) {
    let (mut app, board) = app_with_worker();
    let hold = hold_worker(&mut app, label);
    (app, board, hold)
}

/// Start a job labeled `label` that holds the worker until the sender is dropped (also when the
/// test panics). No time limit: a test slowed past one by a loaded machine would see the held
/// work run early.
fn hold_worker(app: &mut VectorcraftApp, label: &str) -> Sender<()> {
    let (hold, held) = channel::<()>();
    let work = move |_: background::Writer| {
        let _ = held.recv();
        Ok(Value::Null)
    };
    background::run(app, true, label.into(), None, work, |_, r| r).unwrap();
    hold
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
fn copy_publishes_pdf_to_the_service_only_with_the_preference_on() {
    let (mut app, board) = app();
    copy_rect(&mut app);
    assert_eq!(written(&board), [PRIVATE, OBJECTS, SVG, PNG, TEXT]);
    assert!(String::from_utf8_lossy(&board.lock().unwrap().flavours.iter().find(|f| f.mime == TEXT).unwrap().data).contains("<svg"));
    run(&mut app, "prefs.set", json!({"key": "copyAsPdf", "value": true}));
    run(&mut app, "edit.cut", json!({}));
    assert_eq!(written(&board), [PRIVATE, OBJECTS, SVG, PDF, PNG, TEXT]);
    assert!(board.lock().unwrap().flavours[3].data.starts_with(b"%PDF"));
    // Nothing goes through egui's text output when the service is there.
    assert!(app.clipboard_out.is_none());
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
fn a_copy_offers_vectorcraft_and_craft_objects_first_and_pastes_its_snapshot_without_a_read() {
    let (mut app, board) = app();
    copy_rect(&mut app);
    background::wait_all(&mut app);
    assert_eq!(written(&board)[..3], [PRIVATE, OBJECTS, SVG]);
    let copied = app.session.clipboard.clone();
    board.lock().unwrap().reads.clear();
    app.adopt_system_clipboard().unwrap();
    assert_eq!(app.session.clipboard, copied);
    assert!(board.lock().unwrap().reads.is_empty(), "no read of the system clipboard");
}

#[test]
fn a_copy_from_another_vectorcraft_process_pastes_from_its_private_flavour() {
    let (mut app, board) = app();
    copy_rect(&mut app);
    background::wait_all(&mut app);
    let copied = app.session.clipboard.clone();
    // The same formats, written by another process: the snapshot is not this one's.
    let formats = board.lock().unwrap().flavours.iter().map(|f| (f.mime, f.data.clone())).collect();
    copy_elsewhere(&board, formats);
    // Read off the UI thread, as a Paste the user gives reads it.
    let make = app.adopt_system_clipboard_or_defer(true).unwrap().expect("read off the UI thread");
    let (Ok(Some(SystemPaste::Copy(copy))), _) = make() else { panic!("not a copy") };
    assert_eq!(*copy.clip, copied);
    assert!(copy.report.is_empty(), "{:?}", copy.report.dropped());
}

#[test]
fn a_copy_on_offer_that_doesnt_decode_with_nothing_else_fails_the_paste() {
    let (mut app, board) = app();
    copy_rect(&mut app);
    background::wait_all(&mut app);
    let copied = app.session.clipboard.clone();
    copy_elsewhere(&board, vec![(OBJECTS, b"not a bundle".to_vec())]);
    let make = app.adopt_system_clipboard_or_defer(true).unwrap().expect("read off the UI thread");
    assert_eq!(make().0.err().as_deref(), Some(UNREADABLE), "off the UI thread");
    assert_eq!(app.adopt_system_clipboard().err().map(|e| e.ends_with(UNREADABLE)), Some(true), "at once");
    assert_eq!(app.session.clipboard, copied);
}

/// A craft-objects copy with nothing VectorCraft can paste gives way to the SVG beside it, read off
/// the UI thread and at once.
#[test]
fn a_craft_objects_copy_with_nothing_to_paste_gives_way_to_the_svg() {
    let (mut app, board) = app();
    let empty = InternalClipboard::default().to_objects_bundle().unwrap();
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#ff0000"/></svg>"##;
    copy_elsewhere(&board, vec![(OBJECTS, empty), (SVG, svg.as_bytes().to_vec())]);
    let make = app.adopt_system_clipboard_or_defer(true).unwrap().expect("read off the UI thread");
    let (Ok(Some(SystemPaste::Flavour(f))), _) = make() else { panic!("not the SVG") };
    assert_eq!(f.mime, SVG);
    app.adopt_system_clipboard().unwrap();
    assert!(app.session.clipboard.has_art(), "at once");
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

/// When a paste report drops tables, the status bar names them with the human-readable label "Tables".
#[test]
fn a_craft_objects_paste_names_a_table_in_words() {
    use vectorcraft_engine::cmd::clipboard::{Feature, Report};
    let (mut app, _) = app();
    let mut report = Report::default();
    report.drop_feature(Feature::Table);
    report.drop_feature(Feature::MergedCells);
    app.adopt_copy(InternalClipboard::default(), &report);
    assert_eq!(app.ui.status, "Pasted without 2 features: Tables");
    assert_eq!(crate::sysclip::feature_label(&Feature::MergedCells), "Merged cells");
}

/// A VectorCraft object part that pasted as its drawn copy is named in words, not as unknown.
#[test]
fn a_known_dropped_requirement_shows_its_label() {
    use crate::sysclip::feature_label;
    use vectorcraft_engine::cmd::clipboard::Feature;
    assert_eq!(feature_label(&Feature::Other("vectorcraft_effects".into())), "Effects");
    assert_eq!(feature_label(&Feature::Other("vectorcraft_contour_gradient".into())), "Contour gradients");
    assert_eq!(feature_label(&Feature::Other("vectorcraft_arrowhead_subpath".into())), "Arrowhead subpaths");
}

/// A feature the payload names but this version doesn't know shows its name, without control
/// characters.
#[test]
fn an_unknown_dropped_feature_shows_its_name_without_control_characters() {
    use vectorcraft_engine::cmd::clipboard::Feature;
    assert_eq!(crate::sysclip::feature_label(&Feature::Other("outer\u{7}_glow\n".into())), "Unknown feature: outer_glow");
}

/// The clipboard leaves VectorCraft's copy and the objects out of a Copy when they are over its
/// limit and writes the rest; a copy whose parts all make nothing leaves the clipboard as it was.
#[test]
fn a_copy_leaves_out_its_own_formats_over_the_clipboards_limit_and_writes_the_rest() {
    use craft::platform::clipboard::{ClipCopy, Clipboard, ClipboardLimits, MemoryClipboard, Written};
    crate::sysclip::register_formats();
    let (mut app, _) = app();
    copy_rect(&mut app);
    let clip = Arc::new(app.session.clipboard.clone());
    let mut limits = ClipboardLimits::DEFAULT;
    limits.app_bytes = 64;
    let mut cb = Clipboard::new(MemoryClipboard::default()).limits(limits);
    // The registered path format also observes this limit on Windows.
    let notes = Arc::default();
    let (parts, _) = crate::sysclip::rendered(crate::sysclip::copy_parts(&clip, true, false, cfg!(windows), &notes), &notes);
    assert_eq!(cb.copy(ClipCopy::new(parts)), Ok(Written::Written));
    let held: Vec<_> = [PRIVATE, OBJECTS, SVG, AICB, PNG, TEXT].into_iter().filter(|mime| cb.has(&[mime])).collect();
    assert_eq!(held, [SVG, PNG, TEXT]);
    assert_eq!(cb.has(&[EMF]), cfg!(windows));

    let (parts, _) = crate::sysclip::rendered(vec![CopyPart::later(SVG, || None)], &notes);
    assert_eq!(cb.copy(ClipCopy::new(parts)), Err(ClipboardError::NoFormat));
    assert!(cb.has(&[SVG, PNG, TEXT]), "the clipboard keeps the earlier copy");
}

#[test]
fn craft_objects_paste_before_svg_and_give_way_to_it_when_they_dont_decode() {
    let (mut source, _) = app();
    copy_rect(&mut source);
    let objects = source.session.clipboard.to_objects_bundle().unwrap();
    for (bundle, from_objects) in [(objects, true), (b"not a bundle".to_vec(), false)] {
        let (mut app, board) = app();
        copy_elsewhere(&board, vec![(OBJECTS, bundle), (SVG, closed_paths_svg().into_bytes())]);
        // Read off the UI thread, as a Paste the user gives reads it.
        let make = app.adopt_system_clipboard_or_defer(true).unwrap().expect("read off the UI thread");
        let (read, _) = make();
        let copy = matches!(read, Ok(Some(crate::sysclip::SystemPaste::Copy(..))));
        let svg = matches!(&read, Ok(Some(crate::sysclip::SystemPaste::Flavour(f))) if f.mime == SVG);
        assert_eq!((copy, svg), (from_objects, !from_objects));
    }
}

/// SVG markup of three closed paths, a group of two more and a compound path with a hole: five
/// objects.
fn closed_paths_svg() -> String {
    let mut svg = String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300">"#);
    for x in [10, 20, 30] {
        svg.push_str(&format!(r##"<path d="M{x} 10h4v4h-4z" fill="#336699"/>"##));
    }
    svg.push_str(r#"<g><path d="M200 200h2v2h-2z"/><path d="M204 200h2v2h-2z"/></g>"#);
    svg.push_str(r#"<path fill-rule="evenodd" d="M210 200h6v6h-6zM212 202h2v2h-2z"/></svg>"#);
    svg
}

/// Paste the objects of [`closed_paths_svg`] from another app and select them all → their count.
fn paste_closed_paths(app: &mut VectorcraftApp, board: &Arc<Mutex<Board>>) -> usize {
    copy_elsewhere(board, vec![(SVG, closed_paths_svg().into_bytes())]);
    run(app, "edit.paste", json!({}));
    run(app, "select.all", json!({}));
    let objects = count(app);
    assert_eq!(app.session.active().unwrap().selection.objects.len(), objects);
    objects
}

#[test]
fn a_direct_editor_copy_replaces_a_failed_art_copy_with_identical_system_text() {
    for next_tick in [false, true] {
        let (mut app, board) = app();
        paste_closed_paths(&mut app, &board);
        copy_elsewhere(&board, vec![(TEXT, b"foo".to_vec())]);
        refuse_writes(&board, true);
        run(&mut app, "edit.copy", json!({}));
        background::wait_all(&mut app);
        refuse_writes(&board, false);
        assert_ne!(app.written_clipboard_text().as_deref(), Some("foo"), "failed art copy substitutes its own text");
        let ctx = egui::Context::default();
        crate::sysclip::editor_copy_published(&ctx);
        if next_tick {
            app.tick(&ctx);
        } else {
            app.drop_formats_after_egui_copy(&ctx);
        }
        assert_eq!(app.written_clipboard_text().as_deref(), Some("foo"), "direct Cut owns the same text bytes");
    }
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

/// A stroke wider than the diameter of its circle loses its inner lobe when
/// trimming is on. The deferred encoder must see the choice at Copy time.
#[test]
fn ai3_clipboard_checks_the_actual_stroke_and_keeps_the_copy_time_trim_setting() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, NodeId};
    use vectorcraft_render::effects::stroke::{loses_inner_lobe, with_trim_inner_lobes};

    let circle = shapes::ellipse(Rect::new(-30.0, -30.0, 30.0, 30.0));
    let appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 150.0);
    assert!(loses_inner_lobe(&circle.to_bezpath(), appearance.stroke().unwrap()));
    let mut clip = InternalClipboard::default();
    clip.nodes.push(Node::path(NodeId(1), circle, appearance));
    let mut clip = Arc::new(clip);
    let rendered = |clip: &Arc<InternalClipboard>, copy_trim, worker_trim| {
        let parts = with_trim_inner_lobes(copy_trim, || crate::sysclip::copy_parts(clip, false, false, true, &Arc::default()));
        with_trim_inner_lobes(worker_trim, || {
            parts.into_iter().find_map(|part| match part {
                CopyPart::Later { mime, render } if mime == AICB => render(),
                _ => None,
            })
        })
    };
    assert!(rendered(&clip, true, false).is_none(), "a trimmed curve is not offered");
    assert!(rendered(&clip, false, true).is_some(), "an earlier copy still carries the untrimmed curve");
    Arc::make_mut(&mut clip).nodes[0].appearance.stroke_mut().unwrap().width = 1.0;
    assert!(rendered(&clip, true, true).is_some(), "a thin stroke has no lobe to trim");
}

/// A PNG whose header reads but whose pixel data is cut short, which the renderer can't decode.
pub(super) fn cut_short_png() -> Vec<u8> {
    let mut png = Vec::new();
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(64, 32, image::Rgba([200, 30, 30, 255]))).into();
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
    png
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

/// Objects that share too large an opacity mask get no formats: a Copy of them empties the system
/// clipboard, so Paste does not take what another app copied before, and the status bar says why.
/// Type still offers its text.
#[test]
fn a_copy_that_shares_too_large_an_opacity_mask_offers_only_the_text_of_type() {
    let (mut app, board) = app();
    copy_rect(&mut app);
    copy_elsewhere(&board, vec![(PNG, blue_png())]);
    app.session.clipboard.shared_mask_objects = 250_001;
    let note = app.session.clipboard.mask_note().unwrap();
    app.publish_clipboard(false);
    background::wait_all(&mut app);
    assert_eq!(written(&board), Vec::<&str>::new());
    assert_eq!(app.ui.status, format!("Copied with 1 note: {note}"));
    let refused = app.run("edit.paste", json!({})).unwrap_err();
    assert!(refused.contains("would hold too many objects"), "{refused}");

    let words = run(&mut app, "text.create", json!({"x": 20, "y": 200, "text": "Words"}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [words]}));
    run(&mut app, "edit.copy", json!({}));
    app.session.clipboard.shared_mask_objects = 250_001;
    app.status("Ready");
    app.publish_clipboard(false);
    background::wait_all(&mut app);
    assert_eq!(written(&board), [TEXT]);
    assert_eq!(app.ui.status, format!("Copied with 1 note: {note}"));
}

/// Where the clipboard is read only inside a paste event, type that shares too large an opacity mask
/// offers its text in place of the SVG, and the status bar says why.
#[test]
fn on_the_web_type_that_shares_too_large_an_opacity_mask_offers_its_text() {
    let sent = Arc::new(Mutex::new(Vec::<Flavor>::new()));
    let out = sent.clone();
    let clipboard = EventClipboard::new(
        || 0,
        move |flavors| {
            out.lock().unwrap().extend_from_slice(flavors);
            Ok(0)
        },
    );
    let mut app = VectorcraftApp::new(Session::new(), Services { clipboard: Some(Box::new(clipboard)), ..Default::default() });
    run(&mut app, "file.new", json!({"width": 400, "height": 300}));
    let words = run(&mut app, "text.create", json!({"x": 20, "y": 200, "text": "Words"}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [words]}));
    run(&mut app, "edit.copy", json!({}));
    app.session.clipboard.shared_mask_objects = 250_001;
    let note = app.session.clipboard.mask_note().unwrap();
    sent.lock().unwrap().clear();
    app.publish_clipboard(false);
    let sent: Vec<(String, Vec<u8>)> = sent.lock().unwrap().iter().map(|f| (f.mime.to_string(), f.data.clone())).collect();
    assert_eq!(sent, [(TEXT.to_string(), b"Words".to_vec())]);
    assert_eq!(app.ui.status, format!("Copied with 1 note: {note}"));
}

/// The status bar names how many notes a Copy's or Cut's formats have and the first of them, and
/// keeps them all, in order, for the message's hover. Without notes it keeps its message.
#[test]
fn copy_notes_are_counted_and_kept_in_order() {
    let (mut app, _) = app();
    let notes: Vec<String> = ["first", "second", "third"].map(String::from).to_vec();
    for (cut, said) in [(false, "Copied"), (true, "Cut")] {
        crate::sysclip::show_copy_notes(&mut app, cut, notes.clone());
        let status = format!("{said} with 3 notes: first");
        assert_eq!(app.ui.status, status);
        assert_eq!(app.ui.status_notes, Some((status, notes.clone())));
    }
    app.status("Ready");
    app.ui.status_notes = None;
    crate::sysclip::show_copy_notes(&mut app, false, vec![]);
    assert_eq!((app.ui.status.as_str(), &app.ui.status_notes), ("Ready", &None));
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

/// After a Copy whose formats could not be written, another app's copy of the same text the clipboard
/// held is noticed by the clipboard's change counter: Paste and a paste into text take it, not the art
/// copied here. Without a counter the text alone can't tell it.
#[test]
fn a_refused_copy_is_replaced_by_the_same_text_copied_again() {
    for (counter, paste) in [(true, "canvas"), (true, "text"), (false, "text")] {
        let (mut app, board) = app();
        copy_elsewhere(&board, vec![(TEXT, b"Old".to_vec())]);
        refuse_writes(&board, true);
        if !counter {
            app.services.clipboard_changes = None;
        }
        copy_rect(&mut app);
        background::wait_all(&mut app);
        refuse_writes(&board, false);
        let kept = app.field_paste_text().unwrap();
        assert_ne!(kept.as_deref(), Some("Old"), "nothing was copied since");

        copy_elsewhere(&board, vec![(TEXT, b"Old".to_vec())]);
        let taken = match paste {
            "canvas" => {
                run(&mut app, "edit.paste", json!({}));
                let NodeKind::Text(t) = &pasted(&app)[0].kind else { panic!("the copied art, not the clipboard's text") };
                Some(t.plain_text())
            }
            _ => app.field_paste_text().unwrap(),
        };
        assert_eq!(taken, if counter { Some("Old".to_owned()) } else { kept }, "counter {counter}, {paste}");
    }
}

/// The same copy of the older text, made after a paste has checked the change counter and before it reads the
/// clipboard's text, is noticed too: Paste and a paste into text take it, not the art copied here.
#[test]
fn a_refused_copy_is_replaced_by_the_same_text_copied_during_a_paste() {
    for paste in ["canvas", "text"] {
        let (mut app, board) = app();
        copy_elsewhere(&board, vec![(TEXT, b"Old".to_vec())]);
        refuse_writes(&board, true);
        copy_rect(&mut app);
        background::wait_all(&mut app);
        refuse_writes(&board, false);
        board.lock().unwrap().copy_before_text_read = Some(vec![Flavour { mime: TEXT, data: b"Old".to_vec() }]);
        let taken = if paste == "canvas" {
            run(&mut app, "edit.paste", json!({}));
            let NodeKind::Text(t) = &pasted(&app)[0].kind else { panic!("the copied art, not the clipboard's text") };
            t.plain_text()
        } else {
            app.field_paste_text().unwrap().unwrap()
        };
        assert!(board.lock().unwrap().copy_before_text_read.is_none(), "{paste}: the other app copied during the paste");
        assert_eq!(taken, "Old", "{paste}");
    }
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
    app.ui_ctx = Some(ctx);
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

/// After a Copy whose write emptied the clipboard and failed, a paste while another app holds the clipboard open takes
/// nothing and says why: that read does not show whether the clipboard still holds what the failed write left. The copy
/// is kept, so the same paste once the clipboard is free takes it.
#[test]
fn a_busy_clipboard_is_not_the_one_a_failed_write_emptied() {
    const BUSY: &str = "Couldn't paste from the clipboard: another app is using the clipboard. Try pasting again.";
    for paste in ["text", "canvas"] {
        let (mut app, board) = app();
        copy_elsewhere(&board, vec![(TEXT, b"Old".to_vec())]);
        fail_writes_after_emptying(&board, false);
        copy_rect(&mut app);
        background::wait_all(&mut app);
        let objects = count(&app);

        board.lock().unwrap().busy_text_probe = true;
        let error = match paste {
            "text" => app.field_paste_text().map_err(|e| format!("Couldn't paste from the clipboard: {e}")).map(drop),
            _ => app.adopt_system_clipboard(),
        };
        assert_eq!(error, Err(BUSY.to_owned()), "{paste}");

        board.lock().unwrap().busy_text_probe = false;
        match paste {
            "text" => assert!(app.field_paste_text().unwrap().is_some_and(|text| text.contains("<svg")), "the kept copy's text"),
            _ => {
                run(&mut app, "edit.paste", json!({}));
                assert_eq!(count(&app), objects + 1, "the kept copy");
            }
        }
    }
}

/// The text a paste event brought into text while another app holds the clipboard open, after a Copy whose formats could
/// not be written: the text the clipboard held when the write failed is not pasted, and the status bar says why; once
/// the clipboard is free, the copy's text takes its place. Other text is another app's copy and goes in.
#[test]
fn a_paste_event_into_text_keeps_a_failed_copy_while_the_clipboard_is_busy() {
    const BUSY: &str = "Couldn't paste from the clipboard: another app is using the clipboard. Try pasting again.";
    for delivered in ["Old", "New"] {
        let (mut app, board) = app();
        copy_elsewhere(&board, vec![(TEXT, b"Old".to_vec())]);
        refuse_writes(&board, true);
        let copied = run(&mut app, "text.create", json!({"x": 20, "y": 250, "text": "Copied"}))["id"].clone();
        run(&mut app, "select.set", json!({"ids": [copied]}));
        run(&mut app, "edit.copy", json!({}));
        background::wait_all(&mut app);
        let text = run(&mut app, "text.create", json!({"x": 20, "y": 60, "text": "Own: ", "size": 12}))["id"].as_u64().unwrap();
        let v = app.view_info();
        app.session.select_tool("type", v).unwrap();
        app.session.set_tool_option("textSelection", &json!({"id": text, "start": 5, "end": 5}));
        // A context without the framework's input stage: the paste events stay in egui's input, as for a field egui draws.
        let ctx = egui::Context::default();
        let pasted = |app: &mut VectorcraftApp| {
            let mut pasted = vec![];
            let mut out = ctx.run_ui(egui::RawInput { events: vec![egui::Event::Paste(delivered.into())], ..Default::default() }, |ui| {
                app.write_formats_before_text_input(ui.ctx());
                pasted = ui.input(|i| i.events.iter().filter_map(|e| if let egui::Event::Paste(t) = e { Some(t.clone()) } else { None }).collect());
            });
            out.textures_delta.clear();
            pasted
        };

        board.lock().unwrap().busy_text_probe = true;
        app.status("");
        let busy = if delivered == "Old" { (vec![], BUSY) } else { (vec!["New".to_owned()], "") };
        assert_eq!((pasted(&mut app), app.ui.status.as_str()), busy, "busy, {delivered}");

        board.lock().unwrap().busy_text_probe = false;
        let free = if delivered == "Old" { "Copied" } else { "New" };
        assert_eq!(pasted(&mut app), [free], "free, {delivered}");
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

/// A paste key into type whose editor has the keys, while a Copy's formats are being written: the paste waits for them
/// and types their text, not the older text its event brought.
#[test]
fn a_paste_key_into_edited_type_waits_for_the_formats() {
    let (mut app, board) = app_with_worker();
    copy_elsewhere(&board, vec![(TEXT, b"Old".to_vec())]);
    let copied = run(&mut app, "text.create", json!({"x": 20, "y": 250, "text": "Copied"}))["id"].clone();
    let text = run(&mut app, "text.create", json!({"x": 20, "y": 60, "text": "Own: ", "size": 12}))["id"].as_u64().unwrap();
    let ctx = crate::testing::ui_context();
    edit_type(&mut app, &ctx, text);

    let hold = hold_worker(&mut app, "");
    app.select_tool("selection");
    run(&mut app, "select.set", json!({"ids": [copied]}));
    run(&mut app, "edit.copy", json!({}));
    assert!(app.clipboard_publishing.is_pending());
    drop(hold);
    // The raw input alone: the rest of a frame waits for the formats too, after the editor has read the paste.
    let mut raw = egui::RawInput { events: vec![egui::Event::Paste("Old".into())], ..Default::default() };
    app.raw_input(&ctx, &mut raw);
    assert_eq!(raw.events, [egui::Event::Paste("Copied".into())]);
    assert!(!app.clipboard_publishing.is_pending(), "the formats are written");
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

/// Puts the Type tool's caret after the fifth character of `text`, in frames on `ctx`: its editor appears and takes the
/// keys.
fn edit_type(app: &mut VectorcraftApp, ctx: &egui::Context, text: u64) {
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"id": text, "start": 5, "end": 5}));
    for _ in 0..2 {
        crate::testing::app_frame(app, ctx, egui::RawInput::default());
    }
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

/// The flavour Paste reads from the system clipboard, at once or (`defer`) through the work that
/// finishes the read off the UI thread.
pub(super) fn system_read(app: &mut VectorcraftApp, defer: bool) -> Result<Option<Flavour>, String> {
    match app.adopt_system_clipboard_or_defer(defer)? {
        Some(make) => make().0.map(|f| f.map(SystemPaste::into_flavour)),
        None => Ok(None),
    }
}

/// When the clipboard changes between the original address and a usable bitmap, Paste rejects
/// the substitution. If the later copy has no bitmap, Paste keeps the captured address.
#[test]
fn a_copy_between_a_pictures_address_and_its_bitmap_pastes_nothing() {
    let url = b"https://example.com/images/cat.png".to_vec();
    let screenshot = vec![Flavour { mime: PNG, data: blue_png() }];
    let words_and_picture = vec![Flavour { mime: TEXT, data: b"New words".to_vec() }, Flavour { mime: PNG, data: blue_png() }];
    let other_address = vec![Flavour { mime: TEXT, data: b"https://example.com/dog.png".to_vec() }, Flavour { mime: PNG, data: blue_png() }];
    for counter in [true, false] {
        for (copied, text_names_picture) in [(&screenshot, false), (&words_and_picture, false), (&other_address, true)] {
            for (before_bitmap, defer) in [(true, false), (true, true), (false, false), (false, true)] {
                let (mut app, board) = app();
                if !counter {
                    app.services.clipboard_changes = None;
                }
                copy_elsewhere(&board, vec![(TEXT, url.clone()), (PNG, blue_png())]);
                {
                    let mut b = board.lock().unwrap();
                    if before_bitmap {
                        b.copy_before_bitmap_read = Some((*copied).clone());
                    } else {
                        b.copy_after_first_read = Some((*copied).clone());
                    }
                }
                let at = format!("counter {counter}, defer {defer}, before the bitmap {before_bitmap}, {} formats", copied.len());
                let result = system_read(&mut app, defer);
                if defer && !before_bitmap && !text_names_picture {
                    // The follow-up probe sees the new offer and schedules no bitmap read.
                    let address = result.expect(&at).expect("the original address");
                    assert_eq!((address.mime, address.data), (TEXT, url.clone()), "{at}");
                    continue;
                }
                let err = result.expect_err(&at);
                assert!(err.ends_with("the system clipboard changed. Try pasting again."), "{at}: {err}");
                assert!(app.session.clipboard.is_empty(), "{at}");
            }
        }
    }
    // With a counter, a copy of the same address made before the picture is asked for is a copy too.
    for defer in [false, true] {
        let (mut app, board) = app();
        copy_elsewhere(&board, vec![(TEXT, url.clone()), (PNG, blue_png())]);
        board.lock().unwrap().copy_after_first_read = Some(vec![Flavour { mime: TEXT, data: url.clone() }, Flavour { mime: PNG, data: blue_png() }]);
        let err = system_read(&mut app, defer).expect_err("the copy of the same address");
        assert!(err.ends_with("Try pasting again."), "defer {defer}: {err}");
        assert!(app.session.clipboard.is_empty(), "defer {defer}");
    }
    for defer in [false, true] {
        let (mut app, board) = app();
        copy_elsewhere(&board, vec![(TEXT, url.clone()), (PNG, blue_png())]);
        board.lock().unwrap().copy_before_bitmap_read = Some(vec![Flavour { mime: TEXT, data: b"New words".to_vec() }]);
        if let Some(flavour) = system_read(&mut app, defer).unwrap() {
            app.adopt_flavour(&flavour, None).unwrap();
        }
        app.session.execute("edit.paste", &json!({})).unwrap();
        let NodeKind::Text(text) = &pasted(&app)[0].kind else { panic!("the address should paste as text") };
        assert_eq!(text.plain_text().as_bytes(), url);
    }
    // The Paste command reports it in the status bar and pastes nothing.
    for counter in [true, false] {
        let (mut app, board) = app();
        if !counter {
            app.services.clipboard_changes = None;
        }
        copy_elsewhere(&board, vec![(TEXT, url.clone()), (PNG, blue_png())]);
        board.lock().unwrap().copy_before_bitmap_read = Some(words_and_picture.clone());
        assert!(app.run("edit.paste", json!({})).is_err(), "counter {counter}");
        assert!(app.ui.status.ends_with("Try pasting again."), "counter {counter}: {}", app.ui.status);
        assert_eq!(count(&app), 0, "counter {counter}");
    }
}

/// An earlier deferred transfer can occupy the text reader. A completed paste that only offers
/// a picture address still uses that text when no bitmap can replace it.
#[test]
fn an_address_without_a_usable_bitmap_survives_a_busy_text_probe() {
    let address = "https://example.com/cat.png";
    let mut cut_short = [3u32.to_le_bytes(), 2u32.to_le_bytes()].concat();
    cut_short.extend_from_slice(&[255; 20]);
    for defer in [false, true] {
        for bitmap in [None, Some(cut_short.clone())] {
            let (mut app, board) = app();
            app.services.clipboard_changes = None;
            let mut formats = vec![(TEXT, address.as_bytes().to_vec())];
            if let Some(bitmap) = bitmap {
                formats.push((RGBA8, bitmap));
            }
            copy_elsewhere(&board, formats);
            {
                let mut b = board.lock().unwrap();
                b.busy_text_probe = true;
                b.omit_bitmap_observation = true;
            }
            if let Some(flavour) = system_read(&mut app, defer).unwrap() {
                app.adopt_flavour(&flavour, None).unwrap();
            }
            app.session.execute("edit.paste", &json!({})).unwrap();
            let NodeKind::Text(text) = &pasted(&app)[0].kind else { panic!("the address should paste as text") };
            assert_eq!(text.plain_text(), address);
        }
    }
}

/// A paste read off the UI thread reads a picture address once when the clipboard has no bitmap
/// to take its place, and pastes the address.
#[test]
fn an_address_without_a_bitmap_is_read_once() {
    let address = b"https://example.com/cat.png";
    let (mut app, board) = app();
    app.services.clipboard_changes = None;
    copy_elsewhere(&board, vec![(TEXT, address.to_vec())]);
    let pasted = system_read(&mut app, true).unwrap().expect("the address");
    assert_eq!((pasted.mime, pasted.data), (TEXT, address.to_vec()));
    assert_eq!(board.lock().unwrap().text_reads, 1);
}

/// A queued bitmap transfer can start after a subsequent copy. Check the text only after
/// the worker returns the bitmap, and stop if that check cannot establish a match.
#[test]
fn a_queued_bitmap_checks_the_text_after_the_transfer() {
    let address = b"https://example.com/cat.png";
    for (name, copied, fail) in [
        ("unchanged", None, false),
        ("same address", Some(address.as_slice()), false),
        ("changed address", Some(b"https://example.com/dog.png".as_slice()), false),
        ("missing text", Some(b"".as_slice()), false),
        ("failed reread", None, true),
        ("missing observation", None, false),
    ] {
        let (mut app, board) = app();
        app.services.clipboard_changes = None;
        {
            let mut b = board.lock().unwrap();
            b.defer_bitmap_read = true;
            b.fail_bitmap_observation = fail;
            b.omit_bitmap_observation = name == "missing observation";
        }
        copy_elsewhere(&board, vec![(TEXT, address.to_vec()), (PNG, blue_png())]);
        let work = app.adopt_system_clipboard_or_defer(true).unwrap().expect("queued paste");
        if let Some(text) = copied {
            let mut formats = vec![(PNG, blue_png())];
            if !text.is_empty() {
                formats.push((TEXT, text.to_vec()));
            }
            copy_elsewhere(&board, formats);
        }
        let result = work().0.map(|f| f.map(SystemPaste::into_flavour));
        match name {
            "changed address" | "missing text" => {
                assert_eq!(result.unwrap_err(), crate::sysclip::ClipboardReadError::OfferChanged.to_string(), "{name}");
                assert!(app.session.clipboard.is_empty());
            }
            "failed reread" | "missing observation" => {
                assert_eq!(result.unwrap_err(), crate::sysclip::UNREADABLE);
                assert!(app.session.clipboard.is_empty());
            }
            _ => {
                assert_eq!(result.unwrap().expect("matching picture").mime, RGBA8, "{name}");
            }
        }
    }
}

/// An app that supplies the picture only when Paste asks for it moves the change counter without
/// copying anything new, so the picture still pastes.
#[test]
fn a_picture_supplied_when_asked_for_still_pastes() {
    for defer in [false, true] {
        let (mut app, board) = app();
        copy_elsewhere(&board, vec![(TEXT, b"https://example.com/cat.png".to_vec()), (PNG, blue_png())]);
        board.lock().unwrap().render_on_bitmap_read = true;
        if let Some(f) = system_read(&mut app, defer).unwrap_or_else(|e| panic!("defer {defer}: {e}")) {
            let (mime, read) = crate::sysclip::read_bitmap(f);
            app.adopt_image_read(mime, None, read).unwrap();
        }
        app.session.execute("edit.paste", &json!({})).unwrap();
        assert!(matches!(pasted(&app)[0].kind, NodeKind::Image(_)), "defer {defer}: {:?}", pasted(&app)[0].kind);
    }
    // Through the Paste command too.
    let (mut app, board) = app();
    copy_elsewhere(&board, vec![(TEXT, b"https://example.com/cat.png".to_vec()), (PNG, blue_png())]);
    board.lock().unwrap().render_on_bitmap_read = true;
    run(&mut app, "edit.paste", json!({}));
    assert!(matches!(pasted(&app)[0].kind, NodeKind::Image(_)), "{:?}", pasted(&app)[0].kind);
}

/// A paste whose bitmap is read off the UI thread takes the pixels the clipboard gives as they are:
/// it encodes them once for the document and decodes nothing, before or after the paste.
#[test]
fn a_bitmap_read_off_the_ui_thread_is_not_decoded_again() {
    let (mut app, board) = app();
    let img = image::RgbaImage::from_fn(3, 2, |x, y| image::Rgba([(x * 80) as u8, (y * 120) as u8, 200, 255 - x as u8]));
    let mut png = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    copy_elsewhere(&board, vec![(TEXT, b"https://example.com/images/cat.png".to_vec()), (PNG, png)]);
    let make = app.adopt_system_clipboard_or_defer(true).unwrap().expect("the picture is read later");
    let before = vectorcraft_doc::decode::decodes();
    let (mime, read) = crate::sysclip::read_bitmap(make().0.unwrap().expect("a picture").into_flavour());
    app.adopt_image_read(mime, Some([250.0, 180.0]), read).unwrap();
    // The paste the read was for, of the internal clipboard the read loaded.
    app.session.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(vectorcraft_doc::decode::decodes() - before, 0, "the pixels were decoded again");
    let NodeKind::Image(im) = &pasted(&app)[0].kind else { panic!("not an image: {:?}", pasted(&app)[0].kind) };
    assert_eq!((im.width, im.height), (3, 2));
    let blob = &app.session.active().unwrap().doc.images[&im.key];
    assert_eq!(image::load_from_memory(&blob.bytes).unwrap().to_rgba8(), img, "the document keeps the copied pixels");
    // The first draw paints the image from the pixels the read kept.
    let center = im.xf * Point::new(1.5, 1.0);
    let decodes = vectorcraft_render::image_decodes();
    let doc = &app.session.active().unwrap().doc;
    let opts = vectorcraft_render::RenderOptions::default();
    let r = vectorcraft_render::Renderer::new().render(doc, 800, 800, craft_geom::Affine::IDENTITY, &opts);
    assert_eq!(vectorcraft_render::image_decodes(), decodes, "the first draw decoded the pasted image");
    assert!(r.pixel(center.x as u32, center.y as u32)[3] > 0, "the pasted image is drawn at {center:?}");
}

/// A raw bitmap read off the UI thread whose pixels don't fill its size is not taken: the text
/// beside it is pasted instead.
#[test]
fn a_cut_short_bitmap_read_off_the_ui_thread_gives_way_to_its_text() {
    let (mut app, board) = app();
    assert!(RGBA8.starts_with("image/"), "the fake clipboard finds a raw bitmap as any bitmap");
    // 3 by 2 pixels need 24 bytes after the header; 20 are there.
    let mut raw = [3u32.to_le_bytes(), 2u32.to_le_bytes()].concat();
    raw.extend_from_slice(&[255; 20]);
    copy_elsewhere(&board, vec![(TEXT, b"https://example.com/images/cat.png".to_vec()), (RGBA8, raw.clone())]);
    let make = app.adopt_system_clipboard_or_defer(true).unwrap().expect("the picture is read later");
    let f = make().0.unwrap().expect("the text").into_flavour();
    assert_eq!((f.mime, f.data.as_slice()), (TEXT, &b"https://example.com/images/cat.png"[..]));
    // With no text beside it, the bitmap is read and its error reported, not dropped.
    copy_elsewhere(&board, vec![(RGBA8, raw)]);
    let make = app.adopt_system_clipboard_or_defer(true).unwrap().expect("the picture is read later");
    let (_, read) = crate::sysclip::read_bitmap(make().0.unwrap().expect("the bitmap").into_flavour());
    assert_eq!(read.err().as_deref(), Some("the copied bitmap is cut short"));
}

/// A raw bitmap read off the UI thread with no width or no height is not taken: the text beside
/// it is pasted instead.
#[test]
fn an_empty_bitmap_read_off_the_ui_thread_gives_way_to_its_text() {
    let (mut app, board) = app();
    for (w, h) in [(0u32, 2u32), (3, 0)] {
        let raw = [w.to_le_bytes(), h.to_le_bytes()].concat();
        copy_elsewhere(&board, vec![(TEXT, b"https://example.com/images/cat.png".to_vec()), (RGBA8, raw)]);
        let make = app.adopt_system_clipboard_or_defer(true).unwrap().expect("the picture is read later");
        let f = make().0.unwrap().expect("the text").into_flavour();
        assert_eq!((f.mime, f.data.as_slice()), (TEXT, &b"https://example.com/images/cat.png"[..]), "{w} by {h}");
    }
}

/// A raw bitmap read off the UI thread with bytes past its pixels pastes its pixels.
#[test]
fn a_padded_bitmap_read_off_the_ui_thread_pastes_its_pixels() {
    let (mut app, board) = app();
    // 3 by 2 pixels need 24 bytes after the header; 28 are there.
    let mut raw = [3u32.to_le_bytes(), 2u32.to_le_bytes()].concat();
    raw.extend_from_slice(&[255; 28]);
    copy_elsewhere(&board, vec![(TEXT, b"https://example.com/images/cat.png".to_vec()), (RGBA8, raw)]);
    let make = app.adopt_system_clipboard_or_defer(true).unwrap().expect("the picture is read later");
    let (mime, read) = crate::sysclip::read_bitmap(make().0.unwrap().expect("the bitmap").into_flavour());
    app.adopt_image_read(mime, Some([250.0, 180.0]), read).unwrap();
    app.session.execute("edit.paste", &json!({})).unwrap();
    let NodeKind::Image(im) = &pasted(&app)[0].kind else { panic!("not an image: {:?}", pasted(&app)[0].kind) };
    assert_eq!((im.width, im.height), (3, 2));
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
fn on_the_web_a_picture_the_host_read_from_a_paste_pastes() {
    // The web: the page's paste event carries the picture, egui's Paste event no text.
    let mut app = web_app();
    run(&mut app, "file.new", json!({"width": 400, "height": 300}));
    let v = app.view_mut().unwrap();
    (v.center, v.fitted) = (Point::new(250.0, 180.0), true);
    let ctx = crate::testing::ui_context();
    host_paste(&mut app, &ctx, Flavour { mime: PNG, data: blue_png() }, egui::Modifiers::COMMAND);
    let n = &pasted(&app)[0];
    let NodeKind::Image(im) = &n.kind else { panic!("not an image: {:?}", n.kind) };
    assert!(im.link.is_none() && (im.width, im.height) == (4, 2));
    assert!((n.geometric_bounds().unwrap().center() - Point::new(250.0, 180.0)).hypot() < 1e-6);
    // Cmd+Shift+V held: Paste in Place, where the picture was put (the view's centre) again.
    host_paste(&mut app, &ctx, Flavour { mime: PNG, data: blue_png() }, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT);
    assert_eq!(count(&app), 2);
    // A picture that isn't one pastes nothing, the stale internal clipboard neither.
    host_paste(&mut app, &ctx, Flavour { mime: PNG, data: b"not a picture".to_vec() }, egui::Modifiers::COMMAND);
    assert_eq!(count(&app), 2);
    assert!(app.ui.status.starts_with("Couldn't paste"), "{}", app.ui.status);
    // A copied SVG file pastes as art.
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="10"/></svg>"#;
    host_paste(&mut app, &ctx, Flavour { mime: SVG, data: svg.as_bytes().to_vec() }, egui::Modifiers::COMMAND);
    assert!(matches!(pasted(&app)[0].kind, NodeKind::Path { .. }));
}

#[test]
fn on_the_web_a_paste_under_the_home_screen_leaves_the_covered_document_alone() {
    let mut app = web_app();
    run(&mut app, "file.new", json!({"width": 400, "height": 300}));
    run(&mut app, "app.home", json!({}));
    let ctx = crate::testing::ui_context();
    host_paste(&mut app, &ctx, Flavour { mime: PNG, data: blue_png() }, egui::Modifiers::COMMAND);
    assert_eq!(count(&app), 0, "nothing is pasted into the covered document");
    assert!(app.ui.home.is_some(), "the Home screen stays");
    // Back on the document, the same paste goes in.
    app.ui.home = None;
    host_paste(&mut app, &ctx, Flavour { mime: PNG, data: blue_png() }, egui::Modifiers::COMMAND);
    assert_eq!(count(&app), 1);
}

/// A picture pasted while About, a message or a context menu is open pastes nothing in the document behind it, as with
/// the paste keys: not while it is open, not when the host reads the file after it closed, and not when the paste came
/// before it opened. Once it has closed, a paste goes in.
#[test]
fn on_the_web_a_paste_behind_a_dialog_or_a_menu_leaves_the_document_alone() {
    let window_frame = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
        let ctx = app.ui_ctx.clone().unwrap();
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
        let ctx = app.ui_ctx.clone().unwrap();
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
    let ctx = app.ui_ctx.clone().unwrap();
    app.paste_from_host(&ctx, picture(), egui::Modifiers::COMMAND, VectorcraftApp::paste_origin(&ctx));
    assert_eq!(count(&app), 1, "a paste with a panel's flyout open goes in");
}

/// Pastes `f` as a web page does that reads its file at once.
pub(super) fn host_paste(app: &mut VectorcraftApp, ctx: &egui::Context, f: Flavour, held: egui::Modifiers) {
    app.note_paste_origin(ctx);
    app.paste_from_host(ctx, f, held, VectorcraftApp::paste_origin(ctx));
}

/// A picture pasted on the Home screen, with or without a document behind it, whose file is read once a document shows
/// pastes nothing: not into a document opened meanwhile, nor into the one the Home screen covered.
#[test]
fn on_the_web_a_paste_on_the_home_screen_read_later_pastes_nothing() {
    for covered in [false, true] {
        for opened in [false, true] {
            if !covered && !opened {
                continue;
            }
            let mut app = web_app();
            if covered {
                run(&mut app, "file.new", json!({"width": 400, "height": 300}));
            }
            run(&mut app, "app.home", json!({}));
            let ctx = crate::testing::ui_context();
            app.note_paste_origin(&ctx);
            let origin = VectorcraftApp::paste_origin(&ctx);
            if opened {
                run(&mut app, "file.new", json!({"width": 200, "height": 200}));
            }
            app.ui.home = None;
            app.paste_from_host(&ctx, Flavour { mime: PNG, data: blue_png() }, egui::Modifiers::COMMAND, origin);
            assert_eq!(count(&app), 0, "covered {covered}, opened {opened}");
        }
    }
}

/// A picture pasted in one document whose file is read once another document shows pastes nothing there, and the status
/// bar says so. Back in its own document, a late paste goes in.
#[test]
fn on_the_web_a_paste_read_after_another_document_shows_pastes_nothing_in_it() {
    let mut app = web_app();
    run(&mut app, "file.new", json!({"width": 400, "height": 300}));
    let ctx = crate::testing::ui_context();
    app.note_paste_origin(&ctx);
    let origin = VectorcraftApp::paste_origin(&ctx);
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    let picture = || Flavour { mime: PNG, data: blue_png() };
    app.paste_from_host(&ctx, picture(), egui::Modifiers::COMMAND, origin);
    assert_eq!(count(&app), 0);
    assert_eq!(app.ui.status, "Couldn't paste: the document it was pasted in is no longer shown");
    app.session.set_active(0);
    app.paste_from_host(&ctx, picture(), egui::Modifiers::COMMAND, origin);
    assert_eq!(count(&app), 1);
}
