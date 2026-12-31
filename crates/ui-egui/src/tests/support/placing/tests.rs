/// An app reading files from disk, with a 400 × 300 pt document, that reads the files the user
/// places off the UI thread when `background`.
fn app(background: bool) -> VectorcraftApp {
    let services = Services { read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.set_place_off_the_ui_thread(background);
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

/// Waits for each file read for Place in turn and polls once it is read, until every one has been
/// placed.
fn placed(app: &mut VectorcraftApp) {
    while !app.places_pending().is_empty() {
        let waiting = app.places_pending().len();
        wait(app);
        poll(app);
        assert!(app.places_pending().len() < waiting, "the file that was read is placed");
    }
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

/// Presses OK on the open Place dialog; its pump places the files, reading them off the UI thread where it can.
fn ok_place(app: &mut VectorcraftApp) {
    let id = open_dialogs(app).iter().rev().find(|d| d.key.as_deref() == Some(crate::dialogs::place::KIND)).map(|d| d.id);
    answer_dialog(app, id.expect("the Place dialog is open"), &[], true);
}

/// The names of the active document's top-level objects, bottom first.
fn names(app: &VectorcraftApp) -> Vec<String> {
    let st = app.session.doc().unwrap();
    st.doc.layers.iter().flat_map(|l| l.children().into_iter().flatten()).filter_map(|n| n.name.clone()).collect()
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

/// Waits for the one paste or embed being read and runs it, after its copy or images are made again
/// when they have to be.
fn settled(app: &mut VectorcraftApp) {
    for _ in 0..2 {
        wait(app);
        poll(app);
    }
    assert!(app.places_pending().is_empty(), "the paste or embed runs: {}", app.ui.status);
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

/// Another app's copy: a red square.
const RED_SQUARE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#ff0000"/></svg>"##;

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

/// One frame of the canvas on an 800 × 600 window with `events`.
fn canvas_frame(app: &mut VectorcraftApp, events: Vec<egui::Event>) {
    let ctx = app.ui_ctx().clone().unwrap();
    let raw =
        egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))), events, ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| crate::canvas::show(app, ui));
    out.textures_delta.clear();
}

/// The actual status bar's painted text, including its busy indicator.
fn status_text(app: &mut VectorcraftApp) -> String {
    let ctx = app.ui_ctx().clone().unwrap();
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 600.0))), ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| crate::chrome::status_bar(app, ui));
    out.textures_delta.clear();
    crate::tests_labels::text_shapes(&out).iter().map(|(t, _)| t.galley.text()).collect::<Vec<_>>().join("\n")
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
    assert_eq!(app.places_pending().len(), 1);
    app
}
