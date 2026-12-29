pub(super) type Written = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

/// How the save panel answers a pick: the path chosen, `None` for Cancel.
type Answer = Box<dyn Fn(&PickRequest) -> Option<String>>;

/// The save panel of this test's app: its scripted picks, how many of them [`frame`] has answered, and how it
/// answers.
struct Panel {
    picker: Picker,
    answered: usize,
    answer: Answer,
}

thread_local! {
    static PANEL: RefCell<Option<Panel>> = const { RefCell::new(None) };
}

/// The suggested name of a pick in `/out`.
fn in_out(p: &PickRequest) -> String {
    format!("/out/{}", p.file_name.as_deref().unwrap_or_default())
}

/// An app with `artboards` 60×40 pt artboards whose save panel answers `/out/<suggested>` and
/// whose writer records what it is given.
pub(super) fn app(artboards: usize) -> (VectorcraftApp, Written) {
    app_saving(artboards, in_out)
}

/// [`app`], with a save panel that answers `pick`.
pub(super) fn app_saving(artboards: usize, pick: impl Fn(&PickRequest) -> String + 'static) -> (VectorcraftApp, Written) {
    let written = Written::default();
    let w = written.clone();
    let services = Services {
        write: Some(Box::new(move |p: &str, b: &[u8]| {
            w.borrow_mut().push((p.to_string(), b.to_vec()));
            Ok(())
        })),
        ..Default::default()
    };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    save_panel(&mut app, move |p| Some(pick(p)));
    app.run("file.new", json!({"width": 60, "height": 40, "artboards": artboards})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    app.run("shape.ellipse", json!({"x": 5, "y": 4, "width": 30, "height": 20})).unwrap();
    (app, written)
}

/// Gives `app`, which has a window, a save panel that answers each pick with `answer` (`None`: Cancel) once a frame
/// has passed ([`answer_saves`]). The app keeps its own reader and writer.
pub(super) fn save_panel(app: &mut VectorcraftApp, answer: impl Fn(&PickRequest) -> Option<String> + 'static) {
    let (read, write) = (app.services.read.take(), app.services.write.take());
    let picker = crate::tests_picks::scripted(app);
    (app.services.read, app.services.write) = (read, write);
    PANEL.set(Some(Panel { picker, answered: 0, answer: Box::new(answer) }));
}

/// From now on the save panel answers picks with `answer` (`None`: Cancel).
pub(super) fn on_save(answer: impl Fn(&PickRequest) -> Option<String> + 'static) {
    PANEL.with_borrow_mut(|panel| {
        if let Some(panel) = panel {
            panel.answer = Box::new(answer);
        }
    });
}

/// One headless frame: the app's pass, the dialog layer's pump, then the save panels asked for meanwhile answer and
/// what waited on them runs.
pub(super) fn frame(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().expect("a test app has a window");
    // The window's pass with the app's frame input, as the hosts run it: what its controls fire reaches the app.
    crate::testing::part_frame(app, &ctx, Default::default(), |app, ui| app.ui(ui));
    super::host::pump(app, &ctx);
    answer_saves(app);
}

/// The save panels asked for since the last call answer, and what waited on them runs.
pub(super) fn answer_saves(app: &mut VectorcraftApp) {
    let asked = PANEL.with_borrow_mut(|panel| {
        let Some(panel) = panel else { return false };
        let requests = panel.picker.requests();
        // The newest open pick is answered first.
        for request in requests[panel.answered..].iter().rev() {
            match (panel.answer)(request) {
                Some(path) => panel.picker.answer_saved(&path, None),
                None => panel.picker.cancel(),
            }
        }
        let asked = requests.len() > panel.answered;
        panel.answered = requests.len();
        asked
    });
    if asked {
        let ctx = app.ui_ctx().clone().expect("a test app has a window");
        crate::tests_picks::poll(app, &ctx);
    }
}

/// Runs `f` on the host with the top dialog's id; `None` when no dialog is open.
fn on_top<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost, &egui::Context, DialogId) -> R) -> Option<R> {
    let ctx = app.ui_ctx().clone()?;
    app.dialogs()?.with(|host| {
        let id = host.open_dialogs().last()?.id;
        Some(f(host, &ctx, id))
    })
}

/// The key of the top dialog, `None` when none is open.
pub(super) fn kind(app: &VectorcraftApp) -> Option<String> {
    app.dialogs().and_then(|d| d.with(|host| host.open_dialogs().last().and_then(|o| o.key.clone())))
}

/// The top dialog's values as JSON.
pub(super) fn fields(app: &VectorcraftApp) -> Value {
    app.dialogs().and_then(|d| d.with(|host| host.open_dialogs().last().and_then(|o| o.fields.clone()))).unwrap_or(Value::Null)
}

/// Sets a value of the top dialog as the user editing it would.
pub(super) fn set(app: &mut VectorcraftApp, field: &str, value: Value) {
    try_set(app, field, value).expect("the field is set");
}

/// [`set`], with the reason when the row refuses the value (a value the row can't hold, or a greyed-out row).
pub(super) fn try_set(app: &mut VectorcraftApp, field: &str, value: Value) -> Result<(), String> {
    on_top(app, |host, ctx, id| host.set_json_field(ctx, id, field, value)).expect("a dialog is open")
}

/// Presses OK on the top dialog: the first frame runs its confirmation, the second closes it and runs what follows.
pub(super) fn confirm(app: &mut VectorcraftApp) {
    // A refusal is read from the dialog staying open.
    let _ = try_confirm(app);
}

/// [`confirm`], with the reason when the dialog refused OK and stays open.
pub(super) fn try_confirm(app: &mut VectorcraftApp) -> Result<(), String> {
    // A held OK files its answer here (`confirm_by_id` reports `false`) and is answered in the first frame.
    let id = on_top(app, |host, ctx, id| {
        host.confirm_by_id(ctx, id);
        id
    })
    .expect("a dialog is open");
    frame(app);
    if let Some(HeldOk::Refused(reason)) = app.dialogs().and_then(|d| d.with(|host| host.held_state(id))) {
        return Err(reason.as_str().to_string());
    }
    frame(app);
    Ok(())
}

/// Cancels the top dialog.
pub(super) fn cancel(app: &mut VectorcraftApp) {
    on_top(app, |host, ctx, id| host.cancel_by_id(ctx, id)).expect("a dialog is open");
    frame(app);
    frame(app);
}

pub(super) fn names(w: &Written) -> Vec<String> {
    w.borrow().iter().map(|(p, _)| p.clone()).collect()
}

/// The picture a raster file holds.
pub(super) fn rgba(bytes: &[u8]) -> image::RgbaImage {
    craft_image_codecs::decode(bytes)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgba8()
}

fn native_export_as_source() -> (VectorcraftApp, Written, crate::tests_picks::Picker, vectorcraft_testkit::TempDir) {
    let (mut app, written) = app(1);
    let dir = vectorcraft_testkit::TempDir::new("export-as-after-revert");
    let capture = written.clone();
    app.services.write = Some(Box::new(move |path, bytes| {
        if path.ends_with(".vectorcraft") {
            std::fs::write(path, bytes).map_err(|error| error.to_string())
        } else {
            capture.borrow_mut().push((path.to_string(), bytes.to_vec()));
            Ok(())
        }
    }));
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|error| error.to_string())));
    let picker = crate::tests_picks::scripted(&mut app);
    app.run("file.saveAs", json!({"path": dir.join("Export.vectorcraft")})).unwrap();
    app.run("shape.ellipse", json!({"x": 45, "y": 20, "width": 10, "height": 10})).unwrap();
    (app, written, picker, dir)
}

fn revert_export_source(app: &mut VectorcraftApp) {
    let source = app.session.active().unwrap();
    let (uid, reverts) = (source.uid, source.reverts);
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let source = app.session.active().unwrap();
    assert_eq!((source.uid, source.reverts), (uid, reverts + 1));
}
