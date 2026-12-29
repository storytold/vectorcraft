type Log = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

const APPLY_PRESET: &str = "ui.assetExport.applyPreset";

/// An app with two unstroked squares; `web` gives it a download service (recorded in the log).
fn app(web: bool) -> (VectorcraftApp, Log, [u64; 2]) {
    let log = Log::default();
    let l = log.clone();
    let mut services = Services::default();
    if web {
        services.download = Some(Box::new(move |name: &str, bytes: &[u8]| {
            l.borrow_mut().push((name.to_string(), bytes.to_vec()));
            Ok(())
        }));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        services.write_new = Some(std::sync::Arc::new(|p, b| {
            use std::io::Write;
            match vectorcraft_engine::cmd::fileio::write_new_file_with(p, |f| f.write_all(b)) {
                Ok(()) => Ok(true),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
                Err(e) => Err(e.to_string()),
            }
        }));
    }
    services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|error| error.to_string())));
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.session.paint.stroke = vectorcraft_color::Paint::None;
    let mut rect = |x: f64| app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 20})).unwrap()["id"].as_u64().unwrap();
    let ids = [rect(10.0), rect(100.0)];
    (app, log, ids)
}

/// The panel over `app`, drawn once so its document state exists.
fn panel(app: VectorcraftApp) -> Panel {
    let mut p = Panel::new(app, super::asset_export::show);
    p.frame();
    p
}

fn run(p: &Panel, id: &str, params: Value) -> Value {
    p.app().run(id, params).unwrap()
}

fn assets(app: &mut VectorcraftApp) -> Vec<Value> {
    app.run("assets.list", json!({})).unwrap()["assets"].as_array().unwrap().clone()
}

/// Draws a row carrying the selected artwork's payload above the Asset Export panel.
fn art_and_assets(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    use craft::ui::contract::{ListDrag, ShowCollection as _};
    use craft::ui::list::{List, ListRow};

    let st = app.session.active().unwrap();
    let payload = crate::panel_drag::PanelDrag::Art { document: st.uid, reverts: st.reverts, ids: st.selection.objects.clone() };
    ui.allocate_ui(egui::vec2(ui.available_width(), 80.0), |ui| {
        let keys = craft::behavior::keyed(&[0_usize], |key: &usize| *key);
        List::<usize>::new("Artwork")
            .drag_payload(move |_: &ListDrag<usize>| Some(payload.clone()))
            .show_items(ui, &keys, &mut |_, _| ListRow::new("Dragged artwork"));
    });
    super::asset_export::show(app, ui);
}

/// The document's export settings, which the panel and Export for Screens share.
fn settings(p: &Panel) -> Value {
    run(p, "document.exportSettings", json!({}))["settings"].clone()
}

/// The settings of the saved export preset `name`.
fn saved_preset(p: &Panel, name: &str) -> Value {
    let app = p.app();
    let preset = app.session.prefs.screen_export_presets.iter().find(|x| x.name == name).expect("saved");
    serde_json::to_value(&preset.settings).unwrap()
}

fn apply_preset(p: &Panel, name: &str) {
    run(p, APPLY_PRESET, json!({"name": name}));
}

fn save_changes(p: &Panel) {
    run(p, "ui.assetExport.saveChanges", json!({}));
}

/// Save As Preset…: the panel's name row, typed into.
fn save_preset_as(p: &mut Panel, name: &str) {
    run(p, "ui.assetExport.savePresetAs", json!({}));
    p.frame();
    assert!(p.shows("Name:"));
    p.type_into("Name:", name);
    if p.shows("Save") {
        p.click("Save");
    }
}

/// Delivers the scripted pick's answer to the panel's pending export.
#[cfg(not(target_arch = "wasm32"))]
fn finish_pick(p: &Panel) {
    let ctx = p.ctx().clone();
    crate::tests::picks::poll(&mut p.app(), &ctx);
}

/// Picks `to` in the format select named `select` (the first row's "Format", or "3D Format:").
fn pick_format(p: &mut Panel, select: &str, to: &str) {
    p.click(select);
    p.click(to);
}

fn decoded(format: craft_image_codecs::Format, bytes: &[u8]) -> image::DynamicImage {
    craft_image_codecs::decode_as(format, bytes)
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
}

/// TIFF tag 262 identifies RGB (2) or separated CMYK (5), independently of a decoder's conversion.
fn tiff_photometric(bytes: &[u8]) -> u16 {
    let big = match &bytes[..4] {
        b"II*\0" => false,
        b"MM\0*" => true,
        magic => panic!("not TIFF: {magic:?}"),
    };
    let short = |at: usize| {
        let b = bytes[at..at + 2].try_into().unwrap();
        if big { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) }
    };
    let long = |at: usize| {
        let b = bytes[at..at + 4].try_into().unwrap();
        if big { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) }
    };
    let dir = long(4) as usize;
    let entry = (0..usize::from(short(dir))).map(|i| dir + 2 + 12 * i).find(|&at| short(at) == 262).expect("PhotometricInterpretation");
    assert_eq!((short(entry + 2), long(entry + 4)), (3, 1), "one SHORT");
    short(entry + 8)
}

/// Collects object `a` as the 3D asset Box, whose OBJ export has one warning, and `b` as the picture
/// asset Flat.
#[cfg(not(target_arch = "wasm32"))]
fn a_mesh_with_a_warning_and_a_picture(app: &mut VectorcraftApp, [a, b]: [u64; 2]) -> Vec<u64> {
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbaImage::from_pixel(2, 2, image::Rgba([90, 90, 90, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let map = vectorcraft_format::base64_encode(&png.into_inner());
    app.run("material.new", json!({"name": "Brick"})).unwrap();
    // An OBJ has no place for this map, which the export warns of.
    app.run("material.setMap", json!({"name": "Brick", "role": "ambientOcclusion", "dataBase64": map})).unwrap();
    app.run("material.apply", json!({"name": "Brick", "ids": [a]})).unwrap();
    app.run("layer.setProps", json!({"id": a, "name": "Box"})).unwrap();
    app.run("assets.add3D", json!({"ids": [a], "format": "obj"})).unwrap();
    app.run("assets.add", json!({"ids": [b], "name": "Flat"})).unwrap();
    asset_ids(app)
}

/// The panel over `app`'s assets, with the tiles `picked` picked by clicks (Cmd adding after the first).
fn picking(app: VectorcraftApp, picked: &[&str]) -> Panel {
    let mut p = panel(app);
    for (i, name) in picked.iter().enumerate() {
        p.click_with(name, if i == 0 { egui::Modifiers::NONE } else { egui::Modifiers::COMMAND });
    }
    p
}

fn asset_ids(app: &mut VectorcraftApp) -> Vec<u64> {
    assets(app).iter().map(|v| v["id"].as_u64().unwrap()).collect()
}

type HeldJob = Box<dyn FnOnce() + Send>;

/// Background jobs that wait until the test runs them.
#[derive(Default)]
struct HeldJobs(std::sync::Mutex<Vec<HeldJob>>);

impl craft::host::Jobs for HeldJobs {
    fn spawn(&self, _: &str, job: HeldJob) {
        self.0.lock().unwrap().push(job);
    }
}

impl HeldJobs {
    /// Runs the work queued so far, whose results wait for the app.
    fn work(&self) {
        let jobs = std::mem::take(&mut *self.0.lock().unwrap());
        assert!(!jobs.is_empty(), "work is queued");
        for job in jobs {
            job();
        }
    }

    /// Runs the work queued so far, then applies its results.
    fn run(&self, app: &mut VectorcraftApp) {
        self.work();
        crate::background::wait_all(app);
    }
}

/// An app that exports in the background, on jobs the test runs, with the 3D assets Box and Crate →
/// the app, its jobs, and the ids of the two objects and the two assets.
fn held_meshes() -> (VectorcraftApp, std::sync::Arc<HeldJobs>, [u64; 2], Vec<u64>) {
    let (mut app, _, nodes) = app(false);
    let jobs = std::sync::Arc::new(HeldJobs::default());
    crate::tests::background::with_jobs(&mut app, jobs.clone());
    app.services.write_shared = Some(std::sync::Arc::new(|p, b| std::fs::write(p, b).map_err(|e| e.to_string())));
    app.services.exists = Some(std::sync::Arc::new(|p| std::path::Path::new(p).exists()));
    for (node, name) in nodes.iter().zip(["Box", "Crate"]) {
        app.run("select.set", json!({"ids": [node]})).unwrap();
        app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20}})).unwrap();
        app.run("layer.setProps", json!({"id": node, "name": name})).unwrap();
        app.run("assets.add3D", json!({"ids": [node]})).unwrap();
    }
    let ids = asset_ids(&mut app);
    (app, jobs, nodes, ids)
}

/// `(name, bytes)` of each file that `assets.export3D` returns now.
fn meshes_now(app: &mut VectorcraftApp, ids: &[u64]) -> Vec<(String, Vec<u8>)> {
    let reply = app.session.execute("assets.export3D", &json!({"assets": ids})).unwrap();
    let files = reply["files"].as_array().unwrap().iter();
    files.map(|f| (f["name"].as_str().unwrap().into(), vectorcraft_format::base64_decode(f["dataBase64"].as_str().unwrap()).unwrap())).collect()
}
