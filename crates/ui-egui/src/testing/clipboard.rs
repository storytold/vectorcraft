//! A system clipboard in memory that a test looks at and changes as another app would, and what tests copy and paste
//! through it.

use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};

use craft::platform::clipboard::{
    ClipboardBackend, ClipboardError, ClipboardImage, EventClipboard, Flavor, FlavorWithText, RGBA8, TryLaterRead, TryLaterReadWithText,
};
use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_doc::Node;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::clipboard::{BITMAP, Flavour, OBJECTS, PASTE_ORDER, PRIVATE, PUBLIC_ORDER, SVG, TEXT};

use crate::background::Track;
use crate::sysclip::{OfferState, engine_flavour};
use crate::{Services, VectorcraftApp, background};

/// The fake clipboard's contents: what the app wrote, or what "another app" copied.
#[derive(Default)]
pub struct Board {
    pub flavours: Vec<Flavour>,
    /// The app wrote what the clipboard holds (the platform's owner marker): nothing was copied since.
    pub ours: bool,
    /// How many times the app wrote it.
    pub writes: usize,
    /// Another app has the clipboard open: the app's writes fail and change nothing, and reads
    /// find nothing.
    pub locked: bool,
    /// The app's writes empty the clipboard and then fail.
    pub partial: bool,
    /// With `partial`, the formats other than text are written before the failure.
    pub partial_keeps_others: bool,
    /// Another app copies this while the app's write tries to open the clipboard, and the write
    /// fails.
    pub race: Option<Flavour>,
    /// With `race`, the other app's copy also carries the app's formats other than text.
    pub race_with_our_formats: bool,
    /// The app's writes fail and change nothing; reads still work.
    pub refuse: bool,
    /// `has` finds text only, as the Linux clipboard's does.
    pub text_only_has: bool,
    /// How many times `has` was asked.
    pub has_calls: usize,
    /// The types of each read, in order.
    pub reads: Vec<Vec<String>>,
    /// How many times the text alone was read.
    pub text_reads: usize,
    /// The clipboard's change counter: every copy and every write moves it.
    pub changes: u64,
    /// Another app copies this right after the app's next read of the paste order.
    pub copy_after_first_read: Option<Vec<Flavour>>,
    /// Another app copies this right before the app's next read of a bitmap alone.
    pub copy_before_bitmap_read: Option<Vec<Flavour>>,
    /// Another app copies this right before the app's next read of text alone.
    pub copy_before_text_read: Option<Vec<Flavour>>,
    /// Another app copies this right after the app's next read that gives this type.
    pub copy_after_type: Option<(&'static str, Vec<Flavour>)>,
    /// The work of every read prepared for later reads what the clipboard holds when it runs.
    pub defer_reads: bool,
    /// A read of a bitmap alone moves the change counter and leaves what the clipboard holds as it
    /// is, as when the app that copied supplies the bitmap only once it is asked for (delayed
    /// rendering).
    pub render_on_bitmap_read: bool,
    /// Start the bitmap transfer only when the returned work runs.
    pub defer_bitmap_read: bool,
    /// The other apps' formats and the text are read only when the returned work runs, as the
    /// clipboards of macOS and Linux read them.
    pub defer_public_reads: bool,
    /// Once the app has read the text, asking for these formats finds the clipboard busy.
    pub busy_after_text_read: Option<&'static [&'static str]>,
    /// The file-list transfer started by the deferred paste still occupies the text reader.
    pub busy_text_probe: bool,
    /// Text observation made after a deferred bitmap transfer fails.
    pub fail_bitmap_observation: bool,
    /// The backend returns a bitmap without observing its accompanying text.
    pub omit_bitmap_observation: bool,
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
pub struct Fake(Arc<Mutex<Board>>);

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
pub fn raw_bitmap(png: &[u8]) -> Option<Vec<u8>> {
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
pub fn fake() -> (Fake, Arc<Mutex<Board>>) {
    let board = Arc::new(Mutex::new(Board::default()));
    (Fake(board.clone()), board)
}

/// Services with a fake system clipboard, for a test elsewhere that reads what a Copy wrote
/// through [`VectorcraftApp::written_clipboard_text`].
pub fn fake_clipboard_services() -> Services {
    Services { clipboard: Some(Box::new(fake().0)), ..Default::default() }
}

pub fn write_refusing_clipboard(held: &str) -> impl ClipboardBackend {
    let (fake, board) = fake();
    copy_elsewhere(&board, vec![(TEXT, held.as_bytes().to_vec())]);
    refuse_writes(&board, true);
    fake
}

/// An app with a document and a fake system clipboard, the view centred on (250, 180). On Copy:
/// PDF is off: a PDF is dated to the second it is made in, so the formats a test compares byte for
/// byte would differ when the clock moves between two copies.
pub fn app() -> (VectorcraftApp, Arc<Mutex<Board>>) {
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
pub fn copy_elsewhere(board: &Arc<Mutex<Board>>, flavours: Vec<(&'static str, Vec<u8>)>) {
    let flavours = flavours.into_iter().map(|(mime, data)| Flavour { mime, data }).collect();
    board.lock().unwrap().copy_elsewhere(flavours);
}

/// Capture the clipboard's offer as a paste is given.
pub fn capture_offers(app: &mut VectorcraftApp, board: &Arc<Mutex<Board>>) {
    let board = Arc::clone(board);
    app.services.clipboard_offer = Some(Box::new(move || {
        let captured = board.lock().unwrap().changes;
        let board = Arc::clone(&board);
        Some(Box::new(move || {
            let b = board.lock().unwrap();
            if b.changes == captured || b.flavours.is_empty() {
                return OfferState::Kept;
            }
            OfferState::Replaced(b.flavours.iter().find(|f| f.mime == TEXT).map(|f| f.data.clone()))
        }))
    }));
}

/// Another app opens the clipboard (`true`) or closes it.
pub fn lock(board: &Arc<Mutex<Board>>, locked: bool) {
    board.lock().unwrap().locked = locked;
}

/// The app's writes fail (`true`) and change nothing, while reads still work.
pub fn refuse_writes(board: &Arc<Mutex<Board>>, refuse: bool) {
    board.lock().unwrap().refuse = refuse;
}

/// Another app holds the clipboard open (`true`), so a read of its text is busy, or closes it.
pub fn set_busy(board: &Arc<Mutex<Board>>, busy: bool) {
    board.lock().unwrap().busy_text_probe = busy;
}

/// The app's writes empty the clipboard and then fail, as when one format can't be written; with
/// `keep_others`, the formats other than text are written.
pub fn fail_writes_after_emptying(board: &Arc<Mutex<Board>>, keep_others: bool) {
    let mut b = board.lock().unwrap();
    b.partial = true;
    b.partial_keeps_others = keep_others;
}

pub fn run(app: &mut VectorcraftApp, id: &str, p: Value) -> Value {
    app.run(id, p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

pub fn copy_rect(app: &mut VectorcraftApp) {
    let id = run(app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 20}))["id"].clone();
    run(app, "paint.setFill", json!({"color": "#ff0000"}));
    run(app, "select.set", json!({"ids": [id]}));
    run(app, "edit.copy", json!({}));
}

/// How many times the app wrote the clipboard.
pub fn writes(board: &Arc<Mutex<Board>>) -> usize {
    board.lock().unwrap().writes
}

/// The formats the app wrote for other apps (not its own copy or the Craft apps' objects), by type.
pub fn published(board: &Arc<Mutex<Board>>) -> Vec<Flavour> {
    let mut formats: Vec<Flavour> = board.lock().unwrap().flavours.iter().filter(|f| ![PRIVATE, OBJECTS].contains(&f.mime)).cloned().collect();
    formats.sort_by_key(|f| f.mime);
    formats
}

pub fn written(board: &Arc<Mutex<Board>>) -> Vec<&'static str> {
    board.lock().unwrap().flavours.iter().map(|f| f.mime).collect()
}

/// The objects the last paste selected.
pub fn pasted(app: &VectorcraftApp) -> Vec<Node> {
    let st = app.session.active().unwrap();
    st.selection.objects.iter().map(|id| st.doc.node(*id).unwrap().clone()).collect()
}

/// The objects on the first layer (its ruler guides left out).
pub fn count(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().doc.layers[0].children().unwrap().iter().filter(|c| !c.is_ruler_guide()).count()
}

/// A 4 × 2 px blue PNG.
pub fn blue_png() -> Vec<u8> {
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

/// One headless frame of the app delivering `events` (its tick, then its pass: shortcuts too, from
/// the second frame on), then the commands the frame fired, which the window runs before its next
/// frame; in the test's one context (in a new one the app starts its fonts over).
pub fn frame(app: &mut VectorcraftApp, events: Vec<egui::Event>) -> egui::FullOutput {
    thread_local! {
        static CTX: egui::Context = crate::testing::ui_context();
    }
    let ctx = CTX.with(Clone::clone);
    crate::testing::app_frame(app, &ctx, egui::RawInput { events, ..Default::default() })
}

/// [`app`] with the background worker of a host that writes from any thread, as the desktop app's.
pub fn app_with_worker() -> (VectorcraftApp, Arc<Mutex<Board>>) {
    let (mut app, board) = app();
    app.services.write_shared = Some(Arc::new(|_: &str, _: &[u8]| Err("no files are written here".into())));
    (app, board)
}

/// [`app_with_worker`], busy with a job labeled `label` ([`hold_worker`]) until the sender is dropped.
pub fn app_with_busy_worker(label: &str) -> (VectorcraftApp, Arc<Mutex<Board>>, Sender<()>) {
    let (mut app, board) = app_with_worker();
    let hold = hold_worker(&mut app, label);
    (app, board, hold)
}

/// Start a job labeled `label` that holds the lane of saves and exports, or without a label the one that makes the
/// formats of a Copy, until the sender is dropped (also when the test panics). No time limit: a test slowed past one by
/// a loaded machine would see the held work run early.
pub fn hold_worker(app: &mut VectorcraftApp, label: &str) -> Sender<()> {
    hold_track(app, if label.is_empty() { Track::Clipboard } else { Track::Files }, label)
}

/// [`hold_worker`] for the lane that writes the recovery copies.
pub fn hold_recovery(app: &mut VectorcraftApp, label: &str) -> Sender<()> {
    hold_track(app, Track::Recovery, label)
}

fn hold_track(app: &mut VectorcraftApp, track: Track, label: &str) -> Sender<()> {
    let (hold, held) = channel::<()>();
    let work = move |_: background::Writer| {
        let _ = held.recv();
        Ok(Value::Null)
    };
    background::run_on(app, track, true, label.into(), None, work, |_, r| r).unwrap();
    hold
}

/// SVG markup of three closed paths, a group of two more and a compound path with a hole: five
/// objects.
pub fn closed_paths_svg() -> String {
    let mut svg = String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300">"#);
    for x in [10, 20, 30] {
        svg.push_str(&format!(r##"<path d="M{x} 10h4v4h-4z" fill="#336699"/>"##));
    }
    svg.push_str(r#"<g><path d="M200 200h2v2h-2z"/><path d="M204 200h2v2h-2z"/></g>"#);
    svg.push_str(r#"<path fill-rule="evenodd" d="M210 200h6v6h-6zM212 202h2v2h-2z"/></svg>"#);
    svg
}

/// Paste the objects of [`closed_paths_svg`] from another app and select them all → their count.
pub fn paste_closed_paths(app: &mut VectorcraftApp, board: &Arc<Mutex<Board>>) -> usize {
    copy_elsewhere(board, vec![(SVG, closed_paths_svg().into_bytes())]);
    run(app, "edit.paste", json!({}));
    run(app, "select.all", json!({}));
    let objects = count(app);
    assert_eq!(app.session.active().unwrap().selection.objects.len(), objects);
    objects
}

/// A PNG whose header reads but whose pixel data is cut short, which the renderer can't decode.
pub fn cut_short_png() -> Vec<u8> {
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

/// Puts the Type tool's caret after the fifth character of `text`, in frames on `ctx`: its editor appears and takes the
/// keys.
pub fn edit_type(app: &mut VectorcraftApp, ctx: &egui::Context, text: u64) {
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"id": text, "start": 5, "end": 5}));
    for _ in 0..2 {
        crate::testing::app_frame(app, ctx, egui::RawInput::default());
    }
}

/// An app on a host that reads its clipboard only inside a paste event (the web).
pub fn web_app() -> VectorcraftApp {
    let clipboard = EventClipboard::new(|| 0, |_| Ok(0));
    VectorcraftApp::new(Session::new(), Services { clipboard: Some(Box::new(clipboard)), ..Default::default() })
}
