/// Export for Screens open on a desktop app with two 60×40 pt artboards, an ellipse on the first
/// and the files written before OK returns, with the extended options on or off.
fn panel(extended: bool) -> Panel {
    panel_with(extended, 2, crate::Services::default())
}

fn panel_with(extended: bool, artboards: usize, services: crate::Services) -> Panel {
    panel_drawn(extended, artboards, services, crate::tests::picks::dialogs)
}

fn panel_drawn(extended: bool, artboards: usize, services: crate::Services, draw: fn(&mut VectorcraftApp, &mut egui::Ui)) -> Panel {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), services));
    app.run("file.new", json!({"width": 60, "height": 40, "artboards": artboards})).unwrap();
    app.run("shape.ellipse", json!({"x": 5, "y": 4, "width": 30, "height": 20})).unwrap();
    app.run("prefs.set", json!({"values": {"backgroundExport": false, "exportForScreensExtended": extended}})).unwrap();
    let mut panel = Panel::new(app, draw);
    panel.room(egui::vec2(1400.0, 1100.0));
    panel.app().run("file.exportForScreens", json!({})).unwrap();
    // An export the test does not mean to run stays in a folder of its own.
    tests_export::set(&mut panel.app(), "folder", json!(std::env::temp_dir().join(format!("vc-efs-ext-{}", std::process::id())).to_string_lossy()));
    panel.frame();
    panel
}

fn set(panel: &Panel, key: &str, value: Value) {
    tests_export::set(&mut panel.app(), key, value);
}

/// The example line's text, when the dialog shows one.
fn example(panel: &Panel) -> Option<String> {
    panel.texts().into_iter().map(|(t, _)| t).find(|t| t.starts_with("Example: "))
}

/// Whether the latest frame's status text has `text`, alone or joined to the other announcements it still holds.
fn announced(panel: &Panel, text: &str) -> bool {
    panel.statuses().iter().any(|status| status.contains(text))
}

/// The controls only the extended options show.
const EXTENDED: [&str; 7] = ["Export Preset:", "Save Preset…", "Delete Preset", "Folders:", "Insert", "Start at:", "Preset:"];

fn fields(panel: &Panel) -> Value {
    tests_export::fields(&panel.app())
}
