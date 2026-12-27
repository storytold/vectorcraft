use crate::menus;

pub(crate) use vectorcraft_ui_egui::dialogs::action_insert_menu_item::*;

mod tests {
    use serde_json::json;

    use super::*;

    /// The list holds the menu items that run an engine command, and the View and Window menu
    /// items that the app runs itself, without asking for values first, outside the application, File
    /// and Help menus. It leaves out Undo, Redo, the Pastes, Image Trace's Make and Make and Expand,
    /// Pattern's Make and Edit Pattern, Window's New Window, Arrange and User Defined library items,
    /// and the saved-selection, saved-view and recent-font items.
    #[test]
    fn the_list_holds_only_menu_items_that_can_be_steps() {
        let items = menus::insertable_items(true, &menus::Listed::default());
        assert!(items.len() > 100, "only {} items", items.len());
        for item in &items {
            let in_app = menus::plays_in_app(&item.command);
            assert!(vectorcraft_engine::find_command(&item.command).is_some() != in_app, "{item:?}");
            let window = menus::plays_from_window_menu(&item.command);
            assert!(!in_app || item.path[0] == if window { "Window" } else { "View" }, "{item:?}");
            assert!(!item.label.ends_with('…'), "{item:?}");
            assert!(!["VectorCraft", "File", "Help"].contains(&item.path[0].as_str()), "{item:?}");
            assert!(item.params.is_object(), "{item:?}");
        }
        let has = |command: &str| items.iter().any(|i| i.command == command);
        for command in [
            "object.group",
            "object.ungroup",
            "object.arrange.bringToFront",
            "object.align",
            "view.outline",
            "view.zoomIn",
            "view.fitArtboard",
            "view.rotate",
            "view.rulers",
            "view.snapToGrid",
            "view.guides.lock",
            "window.learn",
            "window.control",
            "window.helpBar",
            "window.taskBar",
            "window.quickPenToolbar",
            "window.toolbar",
            "window.toolbarAdvanced",
            "window.toolbarColumns",
            "window.toolbarCompact",
            "window.workspace.reset",
            "window.brushLibrary",
            "window.graphicStyleLibrary",
            "window.swatchLibrary",
            "window.symbolLibrary",
        ] {
            assert!(has(command), "{command}");
        }
        let aligns = items.iter().filter(|i| i.command == "object.align").count();
        assert_eq!(aligns, 7, "each Object › Align item, by its params");
        let layers = items.iter().find(|i| i.command == "window.panel" && i.params["panel"] == "layers").unwrap();
        assert_eq!((layers.path.as_slice(), layers.label.as_str()), (&["Window".to_string()][..], "Layers"));
        assert!(items.iter().any(|i| i.command == "window.workspace" && i.params == json!({"name": "Painting"})));
        for command in [
            "edit.undo",
            "edit.redo",
            "edit.paste",
            "edit.pasteInFront",
            "object.move",
            "imageTrace.make",
            "imageTrace.makeAndExpand",
            "object.pattern.make",
            "object.pattern.edit",
            "file.save",
            "window.newWindow",
            "window.arrange.cascade",
            "window.workspace.new",
            "window.userSwatchLibrary1",
            "view.goto1",
            "view.saved.new",
            "select.recall1",
        ] {
            assert!(!has(command), "{command}");
        }
    }
}
