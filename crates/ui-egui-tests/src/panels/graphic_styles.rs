use craft::ui::contract::ListDrag;
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::DEFAULT_GRAPHIC_STYLE;
use vectorcraft_ui_egui::{VectorcraftApp, testing::steps::panel_drag::PanelDrag};

pub(crate) use vectorcraft_ui_egui::panels::graphic_styles::*;

mod tests {
    use super::*;
    use crate::dialogs::{confirm, graphic_style_options};
    use crate::tests::picks::{answer_dialog, open_dialogs};
    use craft::ui::dialog::{DialogId, dialog_id};
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/panels/graphic_styles/tests.rs");

    #[test]
    fn new_graphic_style_reports_when_no_drawing_can_open_its_dialog() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        for _ in 0..2 {
            let error = app.run("ui.graphicStyles.new", json!({})).unwrap_err();
            assert!(error.contains("no document"));
            assert!(open_dialog(&app, graphic_style_options::KIND).is_none());
            app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
            app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
            let before = names(&app);
            let steps = app.session.active().unwrap().history.undo.len();
            assert_eq!(app.run("ui.graphicStyles.new", json!({})).unwrap(), Value::Null);
            let dialog = open_dialog(&app, graphic_style_options::KIND).expect("a reopened drawing can name a new style");
            assert_eq!(names(&app), before, "opening the name dialog creates no style");
            assert_eq!(app.session.active().unwrap().history.undo.len(), steps);
            let ctx = app.ui_ctx().clone().unwrap();
            app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, dialog));
            app.session.execute("file.close", &json!({"index": 0})).unwrap();
        }
    }

    #[test]
    fn graphic_styles_accepts_artwork_only_from_its_document() {
        use crate::tests::panel_harness::Panel as PanelHarness;
        use craft::ui::contract::ShowCollection as _;
        use craft::ui::list::{List, ListRow};
        use craft::ui::runtime::drag;

        fn with_artwork(app: &mut VectorcraftApp, ui: &mut Ui) {
            let st = app.session.active().unwrap();
            let payload = PanelDrag::Art { document: st.uid, reverts: st.reverts, ids: st.selection.objects.clone() };
            ui.allocate_ui(egui::vec2(ui.available_width(), 80.0), |ui| {
                let keys = craft::behavior::keyed(&[0_usize], |key: &usize| *key);
                List::<usize>::new("Artwork")
                    .drag_payload(move |_: &ListDrag<usize>| Some(payload.clone()))
                    .show_items(ui, &keys, &mut |_, _| ListRow::new("Dragged artwork"));
            });
            show(app, ui);
        }

        let mut app = app();
        app.run("graphicStyle.new", json!({"name": "Drop Target"})).unwrap();
        let source = app.session.active().unwrap().uid;
        let first = app.session.active().unwrap().selection.objects[0];
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 25, "y": 25, "width": 55, "height": 55})).unwrap();
        app.run("graphicStyle.new", json!({"name": "Drop Target"})).unwrap();
        let second = app.session.active().unwrap().selection.objects[0];
        assert_eq!(first, second, "the two documents have different artwork with the same local ID");
        let before = names(&app);
        assert!(app.session.set_active(0));

        let mut p = PanelHarness::new(app, with_artwork);
        let from = p.rect("Dragged artwork").center();
        let to = p.rect("Drop Target").center();
        p.drag_hold_role("Dragged artwork", craft::ui::contract::Role::LIST_ITEM, to - from);
        assert!(drag::mark(p.ctx()).is_some(), "Graphic Styles accepts the artwork before switching documents");
        assert!(p.app().session.set_active(1));
        p.frame();
        let carried = drag::active::<PanelDrag>(p.ctx());
        assert!(matches!(carried.as_deref(), Some(PanelDrag::Art { document, .. }) if *document == source));
        assert!(drag::mark(p.ctx()).is_none(), "Graphic Styles withdraws the drop indicator when the artwork is foreign");
        p.release();
        assert_eq!(names(&p.app()), before, "the foreign drop creates no style from the active document's same-ID artwork");

        p.drag("Dragged artwork", "Drop Target", egui::Modifiers::NONE);
        assert_eq!(names(&p.app()).len(), before.len() + 1, "a same-document drop still makes a style");
    }

    #[test]
    fn graphic_styles_rejects_a_foreign_appearance_after_next_document() {
        use crate::tests::panel_harness::Panel as PanelHarness;
        use craft::ui::contract::ShowCollection as _;
        use craft::ui::list::{List, ListRow};
        use craft::ui::runtime::drag;

        fn with_appearance(app: &mut VectorcraftApp, ui: &mut Ui) {
            let st = app.session.active().unwrap();
            let source = st.selection.objects.first().copied();
            let (document, reverts) = (st.uid, st.reverts);
            ui.allocate_ui(egui::vec2(ui.available_width(), 80.0), |ui| {
                let keys = craft::behavior::keyed(&[0_usize], |key: &usize| *key);
                List::<usize>::new("Appearance source")
                    .drag_payload(move |_: &ListDrag<usize>| source.map(|source| PanelDrag::Appearance { document, reverts, source }))
                    .show_items(ui, &keys, &mut |_, _| ListRow::new("Dragged appearance"));
            });
            show(app, ui);
        }

        let mut app = app();
        app.run("graphicStyle.new", json!({"name": "Drop Target"})).unwrap();
        let first = app.session.active().unwrap();
        let (source_document, source_reverts, source_object) = (first.uid, first.reverts, first.selection.objects[0]);
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 50, "height": 50})).unwrap();
        app.run("graphicStyle.new", json!({"name": "Drop Target"})).unwrap();
        let second = app.session.active().unwrap();
        assert_eq!(source_object, second.selection.objects[0], "both documents have distinct objects with the same local ID");
        let target_document = second.uid;
        let before = names(&app);
        assert!(app.session.set_active(0));

        let mut p = PanelHarness::new(app, with_appearance);
        let from = p.rect("Dragged appearance").center();
        let to = p.rect("Drop Target").center();
        p.drag_hold_role("Dragged appearance", craft::ui::contract::Role::LIST_ITEM, to - from);
        assert!(drag::mark(p.ctx()).is_some());
        p.key(egui::Key::F6, egui::Modifiers::COMMAND);
        assert_eq!(p.app().session.active().unwrap().uid, target_document, "Next Document switches tabs during the drag");
        let carried = drag::active::<PanelDrag>(p.ctx());
        let foreign = PanelDrag::Appearance { document: source_document, reverts: source_reverts, source: source_object };
        assert_eq!(carried.as_deref(), Some(&foreign));
        assert!(drag::mark(p.ctx()).is_none(), "the target withdraws its drop indicator for the foreign appearance");
        p.release();
        assert_eq!(names(&p.app()), before, "the foreign drop creates no style from the current document's same-ID object");

        p.drag("Dragged appearance", "Drop Target", egui::Modifiers::NONE);
        assert_eq!(names(&p.app()).len(), before.len() + 1, "a same-document appearance still makes a style");
    }

    /// The Appearance panel's thumbnail held across File › Revert makes no style of the restored object with the same
    /// ID; a thumbnail drag started after the revert still makes one.
    #[test]
    fn graphic_styles_rejects_an_appearance_carried_across_file_revert() {
        use crate::tests::panel_harness::Panel as PanelHarness;
        use craft::ui::runtime::drag;

        fn appearance_and_styles(app: &mut VectorcraftApp, ui: &mut Ui) {
            egui::Panel::top("appearance").exact_size(240.0).show(ui, |ui| crate::panels::appearance::show(app, ui));
            show(app, ui);
        }

        let mut app = app();
        let rect = app.session.active().unwrap().selection.objects[0];
        app.run("paint.setFill", json!({"color": "#ff0000", "ids": [rect.0]})).unwrap();
        app.run("graphicStyle.new", json!({"name": "Drop Target"})).unwrap();
        app.run("select.set", json!({"ids": [rect.0]})).unwrap();
        let folder = vectorcraft_testkit::TempDir::new("graphic-styles-appearance-revert");
        let path = folder.join("drawing.vectorcraft");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|err| err.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|err| err.to_string())));
        app.run("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
        app.run("shape.ellipse", json!({"x": 60, "y": 60, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [rect.0]})).unwrap();
        let before = names(&app);

        let mut p = PanelHarness::new(app, appearance_and_styles);
        let hold = |p: &mut PanelHarness| {
            // The thumbnail is the first part of the object row, after the empty disclosure column that lines the row's
            // label up with the Stroke and Fill labels.
            let row = p.rect("Rectangle: Drop Target");
            let (from, to) = (row.left_center() + egui::vec2(34.0, 0.0), p.rect("Drop Target").center());
            p.drag_hold_between(from, to);
            let carried = drag::active::<PanelDrag>(p.ctx());
            assert!(
                matches!(carried.as_deref(), Some(PanelDrag::Appearance { source, .. }) if *source == rect),
                "the thumbnail drags the appearance"
            );
        };
        hold(&mut p);
        assert!(drag::mark(p.ctx()).is_some(), "Graphic Styles takes an appearance from the current contents");
        let opening = {
            let app = p.app();
            let st = app.session.active().unwrap();
            (st.uid, st.reverts)
        };
        p.app().run("file.revert", json!({"confirmed": true})).unwrap();
        p.frame();
        {
            let app = p.app();
            let st = app.session.active().unwrap();
            assert_eq!((st.uid, st.reverts), (opening.0, opening.1 + 1));
            assert!(st.doc.node(rect).is_some(), "the restored object keeps the same ID");
        }
        assert!(drag::active::<PanelDrag>(p.ctx()).is_some(), "the revert leaves the drag held");
        assert!(drag::mark(p.ctx()).is_none(), "Graphic Styles refuses an appearance carried from before the revert");
        p.release();
        assert_eq!(names(&p.app()), before, "the stale drop makes no style of the restored object");

        p.app().run("select.set", json!({"ids": [rect.0]})).unwrap();
        p.frame();
        hold(&mut p);
        p.release();
        assert_eq!(names(&p.app()).len(), before.len() + 1, "a thumbnail drag started after the revert still makes a style");
    }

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

    /// The New and Delete buttons name what an Alt-click does, and an Alt-click does it: New asks for a name, Delete
    /// deletes without asking.
    #[test]
    fn the_new_and_delete_buttons_name_their_alt_click() {
        use crate::tests::panel_harness::Panel;
        use egui::Modifiers;
        let mut panel = Panel::new(app(), show);
        panel.click_with("New Graphic Style (Alt-click to name it)", Modifiers::ALT);
        assert!(open_dialog(&panel.app(), graphic_style_options::KIND).is_some(), "Alt-click on New asks for a name");
        let mut app = app();
        app.session.execute("graphicStyle.new", &json!({"name": "Mine"})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.click("Mine");
        panel.click_with("Delete Graphic Style (Alt-click: without asking)", Modifiers::ALT);
        let app = panel.app();
        assert!(!names(&app).iter().any(|s| s == "Mine") && confirm::open_question(&app).is_none(), "Alt-click on Delete deletes at once");
    }
}
