use serde_json::{Value, json};
use vectorcraft_ui_egui::VectorcraftApp;

mod tests {
    use super::*;

    /// The labels of Object › Repeat's Radial, Grid and Mirror end in "…" only while they open Repeat Options after
    /// the make.
    #[test]
    fn repeat_make_labels_end_in_an_ellipsis_only_while_they_open_options() {
        let labels = |on: bool| -> Vec<String> {
            let listed = crate::menus::Listed { repeat_options_on_make: on, ..Default::default() };
            let tree = crate::menus::menu_tree_named(true, &listed);
            let repeat = tree
                .iter()
                .filter(|(title, _)| *title == "Object")
                .flat_map(|(_, nodes)| nodes)
                .find_map(|n| match n {
                    crate::menus::Node::Submenu { label, children, .. } if label.as_str() == "Repeat" => Some(children),
                    _ => None,
                })
                .expect("Object › Repeat");
            repeat
                .iter()
                .filter_map(|n| match n {
                    crate::menus::Node::Item(item) if item.command.id.starts_with("object.repeat") => Some(item.label.to_string()),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(labels(false)[..3], ["Radial", "Grid", "Mirror"]);
        assert_eq!(labels(true)[..3], ["Radial…", "Grid…", "Mirror…"]);
        assert_eq!(labels(true)[3..], labels(false)[3..], "the other items keep their labels");

        // In another language each shows its plain label's translation followed by "…".
        use crate::i18n::LangExt as _;
        let app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        crate::i18n::set_current(crate::i18n::Lang::from_code("fr").unwrap());
        let shown = |label: &str| crate::menus::shown_label(&app, "object.repeat.grid", &Value::Null, label);
        let (plain, dotted) = (shown("Grid"), shown("Grid…"));
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert_ne!(plain, "Grid", "French translates Grid");
        assert_eq!(dotted, format!("{plain}…"));
    }

    /// When Repeat Options cannot open after a successful make, the repeat stays and the status bar reports the error.
    #[test]
    fn repeat_make_keeps_the_repeat_when_options_have_no_window() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({})).unwrap();
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        let rect = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [rect["id"]]})).unwrap();

        crate::menus::invoke(&mut app, "object.repeat.grid", json!({}));

        let targets = vectorcraft_engine::cmd::selected_repeats(&app.session);
        assert_eq!(targets.len(), 1);
        let node = app.session.active().unwrap().doc.node(targets[0]).unwrap();
        assert!(matches!(&node.kind, vectorcraft_doc::NodeKind::Repeat(spec) if matches!(&spec.kind, vectorcraft_doc::RepeatKind::Grid { .. })));
        assert!(app.ui.status.contains("no window"), "{}", app.ui.status);
        assert!(app.command_dialog_label().is_none());
    }

    /// Repeat commands with params make the repeat without opening options, even with the preference on.
    #[test]
    fn repeat_make_with_params_skips_options() {
        for (command, field, value, params) in [
            ("object.repeat.grid", "cols", json!(4), json!({"cols": 4})),
            ("object.repeat.radial", "instances", json!(5), json!({"instances": 5})),
            ("object.repeat.mirror", "angle", json!(30.0), json!({"angle": 30})),
        ] {
            let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
            app.run("file.new", json!({})).unwrap();
            app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
            let rect = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
            app.run("select.set", json!({"ids": [rect["id"]]})).unwrap();

            crate::menus::invoke(&mut app, command, params);

            assert!(app.command_dialog_label().is_none(), "{command}");
            let (targets, fields) = crate::panels::pattern_options::repeat_fields(&app).unwrap();
            assert_eq!(targets.len(), 1);
            assert_eq!(fields[field], value, "{command}");
        }
    }

    #[test]
    fn nest_repeat_menu_wraps_the_existing_repeat_and_opens_options() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.run("file.new", json!({})).unwrap();
        let rect = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [rect["id"]]})).unwrap();
        let nest = json!({"nest": true});
        assert_eq!(crate::menus::shown_state(&app, "object.repeat.grid", &nest).map(|s| s.0), Some(false));
        let radial = app.run("object.repeat.radial", json!({"instances": 3})).unwrap();
        assert_eq!(crate::menus::shown_state(&app, "object.repeat.grid", &nest).map(|s| s.0), Some(true));
        app.run("prefs.set", json!({"key": "repeatOptionsOnMake", "value": true})).unwrap();
        crate::menus::invoke(&mut app, "object.repeat.grid", nest);
        assert_eq!(app.command_dialog_label(), Some("Repeat Options"));
        let targets = vectorcraft_engine::cmd::selected_repeats(&app.session);
        assert_eq!(targets.len(), 1);
        let node = app.session.active().unwrap().doc.node(targets[0]).unwrap();
        let vectorcraft_doc::NodeKind::Repeat(spec) = &node.kind else { panic!("the outer repeat is live") };
        assert!(matches!(spec.kind, vectorcraft_doc::RepeatKind::Grid { .. }));
        assert_eq!(spec.source[0].id.0, radial["id"].as_u64().unwrap());
    }
}
