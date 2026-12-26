use serde_json::json;
use vectorcraft_doc::DEFAULT_GRAPHIC_STYLE;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::panels::graphic_styles::*;

mod tests {
    use super::*;
    use crate::dialogs::{confirm, graphic_style_options};
    use crate::tests::picks::{answer_dialog, open_dialogs};
    use craft::ui::dialog::{DialogId, dialog_id};
    use vectorcraft_engine::Session;

    include!("../../../ui-egui/src/tests/support/panels/graphic_styles/tests.rs");

    /// A style of the list held across File › Revert and released on New Graphic Style duplicates no style of the
    /// restored contents; the same drag started after the revert still duplicates it.
    #[test]
    fn a_style_held_across_file_revert_is_not_dropped_on_the_footer() {
        use crate::tests::panel_harness::Panel as PanelHarness;
        use craft::ui::runtime::drag;

        let mut app = app();
        app.run("graphicStyle.new", json!({"name": "Held"})).unwrap();
        let folder = vectorcraft_testkit::TempDir::new("graphic-styles-footer-revert");
        let path = folder.join("drawing.vectorcraft");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|err| err.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|err| err.to_string())));
        app.run("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
        app.run("shape.ellipse", json!({"x": 60, "y": 60, "width": 20, "height": 20})).unwrap();

        let mut p = PanelHarness::new(app, show);
        let hold = |p: &mut PanelHarness| {
            let (from, to) = (p.rect("Held").center(), p.rect("New Graphic Style (Alt-click to name it)").center());
            p.drag_hold_between(from, to);
        };
        hold(&mut p);
        assert!(drag::mark(p.ctx()).is_some(), "New Graphic Style takes a style of the current contents");
        p.app().run("file.revert", json!({"confirmed": true})).unwrap();
        p.frame();
        let before = names(&p.app());
        assert!(drag::mark(p.ctx()).is_none(), "New Graphic Style refuses a style of the contents File › Revert replaced");
        p.release();
        assert_eq!(names(&p.app()), before, "the stale drop duplicates nothing");

        hold(&mut p);
        p.release();
        assert_eq!(names(&p.app()).len(), before.len() + 1, "a drag started after the revert still duplicates the style");
    }

    /// A rename left open in one document does not open in another document that has a style of the same name, and
    /// Enter there renames nothing.
    #[test]
    fn a_rename_left_open_does_not_carry_over_to_another_document() {
        use crate::tests::panel_harness::Panel;
        use egui::{Key, Modifiers};
        let mut app = app();
        app.session.execute("graphicStyle.new", &json!({"name": "Mine"})).unwrap();
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
        app.session.execute("graphicStyle.new", &json!({"name": "Mine"})).unwrap();
        app.ui.graphic_styles_view = View::SmallList;
        app.run("window.previousDocument", json!({})).unwrap();
        let first = app.session.active().unwrap().uid;
        let mut panel = Panel::new(app, show);
        panel.click("Mine");
        panel.key(Key::F2, Modifiers::NONE);
        panel.type_text("X");
        assert!(panel.shows_value("X"), "the rename field is open in the first document");
        panel.app().run("window.nextDocument", json!({})).unwrap();
        assert_ne!(panel.app().session.active().unwrap().uid, first, "the second document is active");
        panel.frame();
        panel.type_text("Y");
        panel.key(Key::Enter, Modifiers::NONE);
        let app = panel.app();
        let names: Vec<Vec<String>> =
            app.session.documents().iter().map(|st| st.doc.graphic_styles.iter().map(|g| g.name.clone()).collect()).collect();
        let kept = names.iter().filter(|n| n.iter().any(|g| g == "Mine")).count();
        assert_eq!(kept, 2, "both documents keep their style named Mine: {names:?}");
    }

    /// In Thumbnail View F2 opens Graphic Style Options and no field in the tile; its OK renames the style.
    #[test]
    fn f2_in_thumbnail_view_renames_in_graphic_style_options() {
        use craft::ui::contract::Role;
        use egui::{Key, Modifiers};
        let mut panel = panel_in(View::Thumbnail);
        panel.click("Mine");
        let steps = panel.app().session.active().unwrap().history.undo.len();
        panel.key(Key::F2, Modifiers::NONE);
        assert!(!panel.shows_role("Mine", Role::TEXT_INPUT) && !panel.shows_value("Mine"), "no field opens in the tile");
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps, "opening the dialog records no undo step");
        let mut app = panel.app();
        assert_eq!(open_dialogs(&app).len(), 1, "one press opens one dialog");
        rename_in_options(&mut app);
        let names = names(&app);
        assert!(names.last().is_some_and(|n| n == "Renamed") && !names.iter().any(|n| n == "Mine"), "{names:?}");
    }

    /// In Thumbnail View the context menu's Rename… opens Graphic Style Options and its Delete asks as the button does;
    /// neither takes the Default Graphic Style.
    #[test]
    fn the_thumbnail_menu_renames_in_graphic_style_options_and_deletes() {
        let mut panel = panel_in(View::Thumbnail);
        panel.secondary_click("Mine");
        panel.click_menu_item("Rename…");
        rename_in_options(&mut panel.app());
        assert!(names(&panel.app()).iter().any(|n| n == "Renamed"));

        panel.secondary_click("Renamed");
        panel.click_menu_item("Delete");
        assert!(names(&panel.app()).iter().any(|n| n == "Renamed"), "nothing goes before OK");
        answer_dialog(&mut panel.app(), dialog_id(confirm::KIND), &[], true);
        assert!(!names(&panel.app()).iter().any(|n| n == "Renamed"));

        panel.secondary_click(DEFAULT_GRAPHIC_STYLE);
        assert!(!panel.menu_item_enabled("Rename…") && !panel.menu_item_enabled("Delete"));
    }

    /// In a list view the name is renamed in its row, with no dialog.
    #[test]
    fn f2_in_a_list_view_renames_in_the_row() {
        use egui::{Key, Modifiers};
        let mut panel = panel_in(View::SmallList);
        panel.click("Mine");
        panel.key(Key::F2, Modifiers::NONE);
        assert!(open_dialogs(&panel.app()).is_empty(), "no dialog opens");
        panel.type_text("Renamed");
        panel.key(Key::Enter, Modifiers::NONE);
        assert!(names(&panel.app()).last().is_some_and(|n| n == "Renamed"));
    }

    /// A rename open in a row does not move into the style's tile when the view changes to Thumbnail View.
    #[test]
    fn a_rename_open_in_a_list_view_does_not_move_into_a_tile() {
        use egui::{Key, Modifiers};
        let mut panel = panel_in(View::SmallList);
        panel.click("Mine");
        panel.key(Key::F2, Modifiers::NONE);
        panel.type_text("Draft");
        assert!(panel.shows_value("Draft"), "the rename field is open in the row");
        panel.app().run("ui.panelView", json!({"panel": "graphicStyles", "view": "thumbnail"})).unwrap();
        panel.frame();
        assert!(panel.shows("Mine") && !panel.shows_value("Draft"), "the tile holds no field");
    }
}
