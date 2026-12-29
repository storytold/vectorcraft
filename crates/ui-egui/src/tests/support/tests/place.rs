/// A `w`×`h` red PNG declaring `ppi`.
fn png(w: u32, h: u32, ppi: f64) -> Vec<u8> {
    let mut out = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(w, h, image::Rgba([255, 0, 0, 255]))).into();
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
    vectorcraft_engine::cmd::fileio::ppi::with_png_resolution(&out, (ppi, ppi))
}

/// An app reading files from disk, as the desktop host's does, in a window with no document.
fn reading() -> VectorcraftApp {
    let services = crate::Services { read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))), ..Default::default() };
    crate::testing::windowed(VectorcraftApp::new(Session::new(), services))
}

/// [`reading`] with a 400×300 document.
fn app() -> VectorcraftApp {
    let mut app = reading();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app
}

/// The context of `app`'s window, which every frame of a test runs on.
fn window(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx().clone().expect("the app has a window")
}

/// File → Place… with `paths` chosen in the file picker.
fn place_picked_all(app: &mut VectorcraftApp, ctx: &egui::Context, paths: &[&str]) {
    let picker = scripted(app);
    app.run("file.place", json!({})).unwrap();
    picker.answer(paths);
    poll(app, ctx);
}

/// File → Place… with `path` chosen in the file picker.
fn place_picked(app: &mut VectorcraftApp, ctx: &egui::Context, path: &str) {
    place_picked_all(app, ctx, &[path]);
}

/// The top open dialog's key, if a dialog is open.
fn dialog_kind(app: &VectorcraftApp) -> Option<String> {
    open_dialogs(app).pop().and_then(|d| d.key)
}

/// The values of the top open dialog.
fn fields(app: &VectorcraftApp) -> Value {
    open_dialogs(app).pop().and_then(|d| d.fields).expect("a dialog with values is open")
}

/// Whether boolean `key` of the top dialog is on.
fn flag(app: &VectorcraftApp, key: &str) -> bool {
    fields(app)[key].as_bool().unwrap_or(false)
}

/// Sets `values` on the top dialog and presses OK.
fn answer(app: &mut VectorcraftApp, values: &[(&str, Value)]) {
    let id = open_dialogs(app).pop().expect("a dialog is open").id;
    answer_dialog(app, id, values, true);
}

/// Cancels every open dialog.
fn dismiss(app: &mut VectorcraftApp) {
    // PLAN: assumed `ui_ctx: Option<egui::Context>` (lib.rs:203) and `cancel_by_id` of the host
    let (Some(ctx), Some(dialogs)) = (app.ui_ctx().clone(), app.dialogs()) else { return };
    for d in open_dialogs(app).into_iter().rev() {
        dialogs.with(|host| host.cancel_by_id(&ctx, d.id));
    }
}

#[derive(Debug)]
struct Dropped(std::path::PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

/// The pointer over the middle of the canvas `rect`, as the events of a frame.
fn over(rect: egui::Rect) -> Vec<egui::Event> {
    vec![egui::Event::PointerMoved(rect.center())]
}

/// No pointer over the window, as the events of a frame: a drop then goes where no canvas is.
fn off() -> Vec<egui::Event> {
    vec![egui::Event::PointerGone]
}

/// One headless frame of the whole window (800×600) with `events` and `dropped` files. A drop is
/// three passes: the files hover with the pointer where `events` put it, they drop, and the
/// target under the pointer takes them in the pass the drop asks for.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>, dropped: &[&str], shift: bool) {
    let files = dropped.iter().map(|p| Arc::new(Dropped(p.into())) as egui::DroppedFileHandle).collect();
    frame_files(app, ctx, events, files, shift);
}

fn frame_files(app: &mut VectorcraftApp, ctx: &egui::Context, mut events: Vec<egui::Event>, dropped: Vec<egui::DroppedFileHandle>, shift: bool) {
    let mods = egui::Event::ModifiersChanged(egui::Modifiers { shift, ..Default::default() });
    events.push(mods.clone());
    if dropped.is_empty() {
        pass(app, ctx, raw_input(events, vec![], dropped));
        return;
    }
    let pointer = events.iter().filter(|e| matches!(e, egui::Event::PointerMoved(_) | egui::Event::PointerGone)).cloned().collect();
    let hovered = dropped
        .iter()
        .map(|f| egui::HoveredFile { path: Some(f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()), ..Default::default() })
        .collect();
    pass(app, ctx, raw_input(pointer, hovered, vec![]));
    pass(app, ctx, raw_input(events, vec![], dropped));
    pass(app, ctx, raw_input(vec![mods], vec![], vec![]));
}

fn raw_input(events: Vec<egui::Event>, hovered_files: Vec<egui::HoveredFile>, dropped_files: Vec<egui::DroppedFileHandle>) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
        events,
        hovered_files,
        dropped_files,
        ..Default::default()
    }
}

fn pass(app: &mut VectorcraftApp, ctx: &egui::Context, raw: egui::RawInput) {
    crate::testing::app_frame(app, ctx, raw);
}

fn selected_image(app: &VectorcraftApp) -> vectorcraft_doc::Node {
    let st = app.session.active().unwrap();
    let n = st.doc.node(st.selection.objects[0]).unwrap().clone();
    assert!(matches!(n.kind, NodeKind::Image(_)), "{:?}", n.kind);
    n
}

/// Two frames: fonts, then the canvas lays out → the canvas.
fn laid_out(app: &mut VectorcraftApp, ctx: &egui::Context) -> egui::Rect {
    frame(app, ctx, vec![], &[], false);
    frame(app, ctx, vec![], &[], false);
    // PLAN: assumed `CanvasView::rect` is an `egui::Rect` (`ScreenRect`)
    app.canvas_view().map(|v| v.rect).expect("the canvas is laid out")
}

/// The images in open document `i`.
fn images(app: &VectorcraftApp, i: usize) -> usize {
    let mut n = 0;
    app.session.documents()[i].doc.walk(|node| n += usize::from(matches!(node.kind, NodeKind::Image(_))));
    n
}

/// Where the Control bar draws `label`; menu items are drawn after the space a check mark takes.
fn label_at(app: &mut VectorcraftApp, ctx: &egui::Context, label: &str) -> egui::Pos2 {
    let texts = crate::tests_removeanchors::control_frame(app, ctx, vec![]);
    texts.iter().find(|(t, _)| t.trim() == label).map(|(_, r)| r.center()).unwrap_or_else(|| panic!("no `{label}` in {texts:?}"))
}

/// Click the Control bar's `label`.
fn click_label(app: &mut VectorcraftApp, ctx: &egui::Context, label: &str) {
    let p = label_at(app, ctx, label);
    crate::tests_removeanchors::click_control(app, ctx, p);
}

/// Tool key `key` as the Control bar's Apply (Enter) and Cancel (Escape) send it.
fn tool_key(app: &mut VectorcraftApp, key: vectorcraft_tools::ToolKey) {
    let view = app.view_info();
    let r = app.session.tool_key(key, vectorcraft_tools::Mods::default(), view);
    crate::canvas::apply_requests(app, r);
}

/// A press at (10, 10) of the place cursor, dragged and released at `to` (document points), as
/// the canvas sends it to the tool; what the tool asks for is acted on as the canvas acts on it.
fn cursor_gesture(app: &mut VectorcraftApp, mods: vectorcraft_tools::Mods, to: (f64, f64)) {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let view = app.view_info();
    for (kind, (x, y)) in [(PointerKind::Down, (10.0, 10.0)), (PointerKind::Drag, to), (PointerKind::Up, to)] {
        crate::canvas::dispatch(app, &PointerEvent::new(kind, x, y).with_mods(mods), view);
    }
}

/// A click of the place cursor at (10, 10).
fn click(app: &mut VectorcraftApp) {
    cursor_gesture(app, vectorcraft_tools::Mods::default(), (10.0, 10.0));
}
