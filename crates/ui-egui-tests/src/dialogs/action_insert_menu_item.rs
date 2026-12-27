use crate::menus;

pub(crate) use vectorcraft_ui_egui::dialogs::action_insert_menu_item::*;

mod tests {
    use super::*;

    /// The list holds the menu items that run an engine command, and the View menu items that the
    /// app runs itself, without asking for values first, outside the application, File, Window and
    /// Help menus, and leaves out Undo, Redo, the Pastes, Image Trace's Make and Make and Expand,
    /// Pattern's Make and Edit Pattern and the saved-selection, saved-view and recent-font items.
    #[test]
    fn the_list_holds_only_menu_items_that_can_be_steps() {
        let items = menus::insertable_items(true, &menus::Listed::default());
        assert!(items.len() > 100, "only {} items", items.len());
        for item in &items {
            let in_app = menus::plays_in_app(&item.command);
            assert!(vectorcraft_engine::find_command(&item.command).is_some() != in_app, "{item:?}");
            assert!(!in_app || item.path[0] == "View", "{item:?}");
            assert!(!item.label.ends_with('…'), "{item:?}");
            assert!(!["VectorCraft", "File", "Window", "Help"].contains(&item.path[0].as_str()), "{item:?}");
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
        ] {
            assert!(has(command), "{command}");
        }
        let aligns = items.iter().filter(|i| i.command == "object.align").count();
        assert_eq!(aligns, 7, "each Object › Align item, by its params");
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
            "window.panel",
            "view.goto1",
            "view.saved.new",
            "select.recall1",
        ] {
            assert!(!has(command), "{command}");
        }
    }
}
