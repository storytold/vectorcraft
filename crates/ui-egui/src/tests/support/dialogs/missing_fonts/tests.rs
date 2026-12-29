fn host<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().expect("a window host").with(f)
}

/// One frame's pump of the dialogs.
pub(super) fn pump(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().expect("a window context");
    crate::dialogs::host::pump(app, &ctx);
}

/// The Missing Fonts dialog's fields, while it is open.
pub(super) fn fields(app: &VectorcraftApp) -> Option<Value> {
    host(app, |h| h.open_dialogs().into_iter().find(|d| d.id == dialog_id(KIND)).and_then(|d| d.fields))
}

/// The family of the first missing font the open dialog lists.
pub(super) fn family(app: &VectorcraftApp) -> Option<String> {
    fields(app).and_then(|f| f["fonts"][0]["family"].as_str().map(str::to_string))
}

pub(super) fn set_field(app: &VectorcraftApp, field: &str, value: Value) -> Result<(), String> {
    let ctx = app.ui_ctx().clone().expect("a window context");
    host(app, |h| h.set_json_field(&ctx, dialog_id(KIND), field, value))
}

/// OK on the dialog (Add Fonts, or what its fields ask), then the frame's pump.
pub(super) fn answer_ok(app: &mut VectorcraftApp) -> bool {
    let ctx = app.ui_ctx().clone().expect("a window context");
    let done = host(app, |h| h.confirm_by_id(&ctx, dialog_id(KIND)));
    pump(app);
    done
}

/// Close on the dialog, then the frame's pump.
pub(super) fn answer_cancel(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().expect("a window context");
    host(app, |h| h.cancel_by_id(&ctx, dialog_id(KIND)));
    pump(app);
}

/// A fresh temporary folder (canonical, as a search reports it), removed when dropped.
pub(super) fn folder(tag: &str) -> Folder {
    let dir = vectorcraft_testkit::temp_dir(&format!("missing-fonts-{tag}"));
    Folder::adopt(vectorcraft_engine::cmd::findfiles::plain(std::fs::canonicalize(&dir).unwrap()))
}

/// An app that reads files and whose searches may go anywhere in `root`, on two threads.
pub(super) fn app_for(root: &Path) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.adopt_context(&crate::testing::ui_context());
    app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
    app.session.search_rules = Some(Rules { user_content: vec![root.to_path_buf()], ..Rules::default() });
    app.session.search_threads = Some(2);
    app
}

fn png() -> Vec<u8> {
    let mut out = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(40, 30, image::Rgba([200, 0, 0, 255]))).into();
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
            .map(|__b| out.extend_from_slice(&__b))
    }
    .unwrap();
    out
}

/// Save a new document with type in `font` at `path`, with a linked image that is then deleted
/// when `link`.
pub(super) fn save_doc(app: &mut VectorcraftApp, path: &Path, font: &str, link: bool) {
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let pic = path.with_extension("png");
    if link {
        std::fs::write(&pic, png()).unwrap();
        app.run("file.place", json!({"path": pic.to_string_lossy()})).unwrap();
    }
    app.run("text.create", json!({"x": 10, "y": 40, "text": "Type", "font": font})).unwrap();
    app.run("document.save", json!({"path": path.to_string_lossy()})).unwrap();
    if link {
        std::fs::remove_file(&pic).unwrap();
    }
    // Opened afresh by `open`: an open file would only come to the front (#3455).
    app.run("file.close", json!({})).unwrap();
}

pub(super) fn open(app: &mut VectorcraftApp, path: &Path) {
    crate::io::open_path(app, &path.to_string_lossy()).unwrap();
}
