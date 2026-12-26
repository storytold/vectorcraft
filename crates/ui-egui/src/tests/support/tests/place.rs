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

/// The top open dialog's key, if a dialog is open.
fn dialog_kind(app: &VectorcraftApp) -> Option<String> {
    open_dialogs(app).pop().and_then(|d| d.key)
}

/// Sets `values` on the top dialog and presses OK.
fn answer(app: &mut VectorcraftApp, values: &[(&str, Value)]) {
    let id = open_dialogs(app).pop().expect("a dialog is open").id;
    answer_dialog(app, id, values, true);
}

fn selected_image(app: &VectorcraftApp) -> vectorcraft_doc::Node {
    let st = app.session.active().unwrap();
    let n = st.doc.node(st.selection.objects[0]).unwrap().clone();
    assert!(matches!(n.kind, NodeKind::Image(_)), "{:?}", n.kind);
    n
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

/// The text of the one selected type object.
fn selected_text(app: &VectorcraftApp) -> String {
    let st = app.session.active().unwrap();
    let NodeKind::Text(t) = &st.doc.node(st.selection.objects[0]).unwrap().kind else { panic!("not type") };
    t.plain_text()
}

const NOTES: &[u8] = b"one\r\ntwo\r\n\r\nthree\r\n";
