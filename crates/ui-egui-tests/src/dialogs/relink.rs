use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

mod tests {
    use super::*;
    use crate::tests::picks::open_dialogs;
    use vectorcraft_engine::Session;

    include!("../../../ui-egui/src/tests/support/dialogs/relink/tests.rs");

    /// The web build's picks give no path to relink to: Relink… is dimmed there and refuses to open, with a file
    /// service and a selected image, while the desktop with the same service offers it.
    #[test]
    fn relink_is_dimmed_and_refused_in_the_web_build() {
        let (mut app, dir) = setup("web", &["photo.png"]);
        let a = place(&mut app, &dir.join("photo.png"));
        app.run("select.set", json!({"ids": [a]})).unwrap();
        crate::tests::picks::install_files(&mut app, std::sync::Arc::new(craft::host::ScriptedFiles::held()));
        assert!(crate::menus::enabled(&app, "ui.relinkDialog"), "the desktop offers Relink…");
        app.services.download = Some(Box::new(|_, _| Ok(())));
        assert!(!crate::menus::enabled(&app, "ui.relinkDialog"), "Relink… is dimmed in the web build");
        assert!(app.run("ui.relinkDialog", json!({"ids": [a]})).is_err(), "Relink… refuses to open in the web build");
        assert!(open_dialogs(&app).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
