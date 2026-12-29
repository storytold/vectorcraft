use serde_json::{Value, json};
use vectorcraft_color::recolor::Method;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::recolor::*;

pub(crate) mod fixture;

mod tests {
    use super::fixture::Recolor;
    use super::*;
    use vectorcraft_engine::Session;

    include!("../../../ui-egui/src/tests/support/dialogs/recolor/tests.rs");

    #[test]
    fn recolor_cancel_leaves_the_other_drawings_pending_edit() {
        let (mut rc, opening, other) = two_red_drawings();
        rc.frame();
        assert_eq!(fill_hex(&rc, opening), "#00ff00");
        {
            let mut app = rc.app();
            app.run("document.activate", json!({"index": 1})).unwrap();
            app.session.begin_interaction("Other edit").unwrap();
            app.session.preview("paint.setFill", &json!({"ids": [other], "color": "#0000ff"})).unwrap();
        }
        rc.cancel();

        assert!(rc.app().session.in_interaction(), "Cancel preserves the other drawing's pending edit");
        assert_eq!(fill_hex(&rc, other), "#0000ff");
        rc.app().session.commit_interaction().unwrap();
        rc.app().run("document.activate", json!({"index": 0})).unwrap();
        assert_eq!(fill_hex(&rc, opening), "#ff0000");
    }

    /// `ui.recolorDialog` opens the dialog whose `key` its params text names, as `ui.inspect` lists it.
    #[test]
    fn params_text_names_the_dialog_key_ui_inspect_lists() {
        const COMMAND: &str = "ui.recolorDialog";
        let doc = crate::menus::UI_COMMANDS.iter().find(|c| c.0 == COMMAND).expect("registered").3;
        let mut app = app(120);
        let red = square(&mut app, 10.0, "#ff0000");
        app.run("select.set", json!({"ids": [red]})).unwrap();
        let rc = opened(app, json!({}));
        let app = rc.app();
        let ctx = app.ui_ctx().clone().unwrap();
        let ui = crate::control::inspect(&app, &ctx);
        let key = ui["dialogs"].as_array().and_then(|d| d.last()).and_then(|d| d["key"].as_str()).expect("a dialog with a key");
        assert_eq!(key, KIND);
        assert!(doc.contains(&format!("dialog `{key}`")), "{COMMAND} opens `{key}`, which its params text does not name");
    }
}
