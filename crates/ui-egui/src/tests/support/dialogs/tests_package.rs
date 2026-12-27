/// A fresh folder for one test (removed when dropped).
struct Folder(std::path::PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("vectorcraft-ui-package-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An app with a window, so its dialogs have a host.
fn windowed() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    // A window context and a held file service.
    let _ = crate::tests::picks::scripted(&mut app);
    app
}

/// The id of the Package dialog.
fn package_id() -> DialogId {
    dialog_id("package")
}

/// Runs `f` on the open Package dialog.
fn with_package<R>(app: &VectorcraftApp, f: impl FnOnce(&mut HostedParamDialog) -> R) -> Option<R> {
    app.dialogs()?.with(|host| host.get_mut_by_id::<HostedParamDialog>(package_id()).map(f))
}

/// Sets the Package dialog's field `field`, as automation does.
fn set(app: &VectorcraftApp, field: &str, value: Value) -> Result<(), String> {
    let ctx = app.ui_ctx().clone().unwrap_or_default();
    app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, package_id(), field, value))
}

/// Presses OK on the dialog `id`: it files its answer, the pump runs the app's OK and answers it, and a second OK
/// closes the dialog when the answer was accepted. Whether it closed.
fn press_ok_on(app: &mut VectorcraftApp, id: DialogId) -> bool {
    let ctx = app.ui_ctx().clone().unwrap_or_default();
    let dialogs = app.dialogs().unwrap();
    dialogs.with(|host| host.confirm_by_id(&ctx, id));
    crate::dialogs::host::pump(app, &ctx);
    // A refused answer keeps the dialog open with its reason: another press would file the answer again.
    if matches!(dialogs.with(|host| host.held_state(id)), Some(HeldOk::Refused(_))) {
        return false;
    }
    dialogs.with(|host| host.confirm_by_id(&ctx, id))
}

/// [`press_ok_on`] the Package dialog.
fn press_ok(app: &mut VectorcraftApp) -> bool {
    press_ok_on(app, package_id())
}

/// What OK does with the dialog's values, for a test that reads the reply (the dialog stays open).
fn reply(app: &mut VectorcraftApp) -> Result<Value, String> {
    let fields = with_package(app, |d| d.fields().clone()).expect("the Package dialog is open");
    package::confirm(app, &fields)
}

/// The question the package asked (the one that is not the Package dialog), if one is open.
fn question_id(app: &VectorcraftApp) -> Option<DialogId> {
    let opened = app.dialogs()?.with(|host| host.open_dialogs());
    opened.into_iter().rev().find(|d| d.id != package_id()).map(|d| d.id)
}

/// Answers the question the package asked with OK, and runs what it asks for.
fn answer_question(app: &mut VectorcraftApp) {
    let id = question_id(app).expect("a question is open");
    press_ok_on(app, id);
}

/// Closes every open dialog, as Escape would.
fn close_all(app: &VectorcraftApp) {
    let ctx = app.ui_ctx().clone().unwrap_or_default();
    app.dialogs().unwrap().with(|host| {
        for d in host.open_dialogs().into_iter().rev() {
            host.cancel_by_id(&ctx, d.id);
        }
    });
}

/// An app writing through `std::fs`, with a saved document holding a placed linked image.
fn saved(dir: &Folder) -> VectorcraftApp {
    let mut app = windowed();
    #[cfg(not(target_arch = "wasm32"))]
    {
        app.services.write_new = Some(crate::testing::new_file_writer());
    }
    app.services.write = Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(300, 300, image::Rgba([1, 2, 3, 255]))).into();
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
    std::fs::write(dir.path("pic.png"), &png).unwrap();
    app.run("file.place", json!({"path": dir.path("pic.png")})).unwrap();
    app.run("document.save", json!({"path": dir.path("card.vectorcraft")})).unwrap();
    app
}

/// [`saved`] with a thread-safe writer, the background thread's, that records the files it is
/// given once `gate` opens.
fn saved_with_worker(dir: &Folder, gate: &Gate) -> (VectorcraftApp, Files) {
    let mut app = saved(dir);
    let (files, g) = (Files::default(), gate.clone());
    let recorded = files.clone();
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        g.wait();
        recorded.lock().unwrap().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    let write = app.services.write_shared.clone().unwrap();
    app.services.write_new = Some(Arc::new(move |path, bytes| {
        if std::path::Path::new(path).exists() {
            return Ok(false);
        }
        write(path, bytes).map(|()| true)
    }));
    (app, files)
}

/// The recorded files of the package `card Folder` in `out`, by name.
fn packaged_files(files: &Files, out: &str) -> std::collections::BTreeMap<String, Vec<u8>> {
    let root = std::path::Path::new(out).join("card Folder");
    let files = files.lock().unwrap();
    let inside = |path: &str| std::path::Path::new(path).strip_prefix(&root).ok().map(|name| name.to_string_lossy().replace('\\', "/"));
    files.iter().filter_map(|(path, bytes)| Some((inside(path)?, bytes.clone()))).collect()
}

/// Open the Package dialog for a package in `out`.
fn package_dialog(app: &mut VectorcraftApp, out: &str) {
    app.run("ui.packageDialog", json!({})).unwrap();
    set(app, "folder", json!(out)).unwrap();
}
