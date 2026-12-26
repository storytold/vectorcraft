use serde_json::Value;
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
}
