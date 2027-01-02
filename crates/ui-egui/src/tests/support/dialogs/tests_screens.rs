pub(super) type Log = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

/// An app with `artboards` 60×40 pt artboards and an ellipse on the first; `web` gives it a
/// download service (recorded in the log) instead of a file manager (whose reveals are recorded).
fn app(artboards: usize, web: bool) -> (VectorcraftApp, Log) {
    let log = Log::default();
    let l = log.clone();
    let mut services = Services::default();
    if web {
        services.download = Some(Box::new(move |name: &str, bytes: &[u8]| {
            l.borrow_mut().push((name.to_string(), bytes.to_vec()));
            Ok(())
        }));
    } else {
        services.reveal = Some(Box::new(move |path: &str| {
            l.borrow_mut().push((path.to_string(), vec![]));
            Ok(())
        }));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        services.write_new = Some(crate::testing::new_file_writer());
        services.write = Some(Box::new(|p, b| std::fs::write(p, b).map_err(|e| e.to_string())));
    }
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 60, "height": 40, "artboards": artboards})).unwrap();
    app.run("shape.ellipse", json!({"x": 5, "y": 4, "width": 30, "height": 20})).unwrap();
    (app, log)
}

/// The open dialog's fields.
fn values(app: &VectorcraftApp) -> Map<String, Value> {
    let Value::Object(fields) = fields(app) else { panic!("a dialog is open") };
    fields
}

/// The open dialog's value of `k`; null when it has none.
pub(super) fn field(app: &VectorcraftApp, k: &str) -> Value {
    values(app).get(k).cloned().unwrap_or(Value::Null)
}

fn open(app: &mut VectorcraftApp) {
    app.run("file.exportForScreens", json!({})).unwrap();
    assert_eq!(kind(app).as_deref(), Some(export_for_screens::KIND));
}

fn temp_folder(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("vc-efs-{tag}-{}", std::process::id()))
}

/// The files under `dir`, as paths below it with `/`, sorted.
pub(super) fn files_under(dir: &std::path::Path) -> Vec<String> {
    fn walk(at: &std::path::Path, root: &std::path::Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(at).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, root, out);
            } else if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/"));
            }
        }
    }
    let mut out = vec![];
    walk(dir, dir, &mut out);
    out.sort();
    out
}

/// The names of the entries of ZIP archive `zip`, in order: each local file header holds its name
/// 30 bytes in, its compressed size at byte 18 and the lengths of the name and the extra field at
/// bytes 26 and 28.
pub(super) fn zip_names(zip: &[u8]) -> Vec<String> {
    const HEADER: [u8; 4] = [b'P', b'K', 3, 4];
    let mut names = vec![];
    let mut at = 0;
    while zip.get(at..at + 4) == Some(&HEADER[..]) {
        let short = |i: usize| usize::from(u16::from_le_bytes([zip[at + i], zip[at + i + 1]]));
        let size = u32::from_le_bytes([zip[at + 18], zip[at + 19], zip[at + 20], zip[at + 21]]) as usize;
        let (name, extra) = (short(26), short(28));
        names.push(String::from_utf8_lossy(&zip[at + 30..at + 30 + name]).into_owned());
        at += 30 + name + extra + size;
    }
    names
}

/// [`app`] on the desktop with Background Export's thread-safe writer, which records the files it
/// is given once `gate` opens.
fn app_with_worker(artboards: usize, gate: &Gate) -> (VectorcraftApp, Log, Files) {
    let (mut app, log) = app(artboards, false);
    let (files, g) = (Files::default(), gate.clone());
    let recorded = files.clone();
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        g.wait();
        recorded.lock().unwrap().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    (app, log, files)
}

fn background_export(app: &mut VectorcraftApp, on: bool) {
    app.session.execute("prefs.set", &json!({"values": {"backgroundExport": on}})).unwrap();
}

/// The files reply `r` names (its `files`, else the ZIP at its `path`) as they are on disk.
fn on_disk(r: &Value) -> Vec<(String, Vec<u8>)> {
    let paths: Vec<&str> = match r["path"].as_str() {
        Some(zip) => vec![zip],
        None => r["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect(),
    };
    paths.into_iter().map(|p| (p.to_string(), std::fs::read(p).unwrap())).collect()
}

/// First-directory entries of the big-endian TIFF chosen below: tag, type, count, inline value.
fn big_tiff_tags(bytes: &[u8]) -> Vec<(u16, u16, u32, u16)> {
    assert_eq!(&bytes[..4], b"MM\0*");
    let short = |at| u16::from_be_bytes(bytes[at..at + 2].try_into().unwrap());
    let long = |at| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
    let dir = long(4) as usize;
    (0..usize::from(short(dir)))
        .map(|i| {
            let at = dir + 2 + 12 * i;
            (short(at), short(at + 2), long(at + 4), short(at + 8))
        })
        .collect()
}

/// Frames of the app's own window (`app.ui_ctx()`, where its dialogs are) with the accessibility
/// tree, input events and a clock; each frame runs the dialog layer's pump after it. The window is
/// 1280 by 900 unless `sized` gives another size.
#[derive(Default)]
pub(super) struct Window {
    time: f64,
    size: Option<egui::Vec2>,
}

impl Window {
    fn run(&mut self, app: &mut VectorcraftApp, events: Vec<egui::Event>) -> egui::FullOutput {
        let ctx = app.ui_ctx().clone().expect("a test app has a window");
        ctx.enable_accesskit();
        // Other helpers run frames of the same window without a time, which moves egui's clock too.
        self.time = ctx.input(|i| i.time).max(self.time) + 0.1;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, self.size.unwrap_or(egui::vec2(1280.0, 900.0)));
        let input = egui::RawInput { events, time: Some(self.time), screen_rect: Some(screen), ..Default::default() };
        // The window's frame with the app's frame input, as the hosts run it: the controls' commands reach the app.
        let out = crate::testing::part_frame(app, &ctx, input, |app, ui| app.ui(ui));
        super::host::pump(app, &ctx);
        out
    }

    /// The names the accessibility tree gives what the window shows, after the frame that lays the
    /// dialogs out.
    pub(super) fn names(&mut self, app: &mut VectorcraftApp) -> Vec<String> {
        self.run(app, vec![]);
        let out = self.run(app, vec![]);
        let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        nodes.iter().filter_map(|(_, n)| n.label().map(str::to_string)).collect()
    }

    /// The bounds of the control of `role` named `label`, with the frame they are from.
    fn bounds(&mut self, app: &mut VectorcraftApp, label: &str, role: Role) -> (egui::Rect, egui::FullOutput) {
        self.run(app, vec![]);
        let out = self.run(app, vec![]);
        let nodes = out.platform_output.accesskit_update.as_ref().map(|u| u.nodes.as_slice()).unwrap_or_default();
        let (_, n) =
            nodes.iter().find(|(_, n)| n.label() == Some(label) && n.role() == role).unwrap_or_else(|| panic!("no {role:?} named {label:?}"));
        let b = n.bounds().expect("bounds");
        let rect = egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32));
        (rect, out)
    }

    /// The center of the control of `role` named `label`.
    fn at(&mut self, app: &mut VectorcraftApp, label: &str, role: Role) -> egui::Pos2 {
        self.bounds(app, label, role).0.center()
    }

    /// Presses and releases the primary button at `at`.
    fn click(&mut self, app: &mut VectorcraftApp, at: egui::Pos2) {
        for pressed in [true, false] {
            let button = egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            self.run(app, vec![egui::Event::PointerMoved(at), button]);
        }
    }

    /// Clicks the control of `role` named `label`.
    pub(super) fn press(&mut self, app: &mut VectorcraftApp, label: &str, role: Role) {
        let at = self.at(app, label, role);
        self.click(app, at);
        self.run(app, vec![]);
    }
}
