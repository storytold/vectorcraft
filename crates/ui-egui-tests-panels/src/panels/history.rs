use std::sync::Arc;

use serde_json::json;
use vectorcraft_engine::cmd::bookmarks;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::panels::history::*;

mod tests {
    use super::*;
    use crate::i18n::LangExt;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    include!("../../../ui-egui/src/tests/support/panels/history/tests.rs");

    /// A step that applies no effect, named like a menu item (Object › Path › Clean Up…), takes its
    /// plain row, else the menu item's row without the ellipsis; a name with no row has none.
    #[test]
    fn plain_steps_read_the_menu_row_and_unknown_steps_have_no_name() {
        for lang in some_languages() {
            let menu_row = crate::i18n::has(lang, "Clean Up…").then(|| crate::i18n::tr(lang, "Clean Up…").trim_end_matches('…').to_string());
            let plain_row = crate::i18n::has(lang, "Clean Up").then(|| crate::i18n::tr(lang, "Clean Up").to_string());
            assert_eq!(step_name(lang, "Clean Up"), plain_row.or(menu_row), "{}", lang.code());
        }
        let ja = crate::i18n::Lang::from_code("ja").expect("ja registered");
        assert_eq!(step_name(ja, "No Such Step"), None);
    }

    /// A step another command names like an effect (Object › Transform's `Transform`, the name of
    /// Distort & Transform › Transform) keeps its own name in each language checked.
    #[test]
    fn a_step_named_like_an_effect_keeps_its_own_name() {
        let mut app = app_with_two_rectangles();
        app.session.execute("object.transform", &json!({ "matrix": [1, 0, 0, 1, 5, 0] })).unwrap();
        let h = app.session.active().unwrap().history.undo.last().cloned().unwrap();
        assert_eq!((h.label.as_str(), h.effect()), ("Transform", None));
        // The step also names the rectangle it transformed; a language without a row for that
        // template shows the English name.
        assert_eq!(h.described(), "Transform Rectangle");
        for lang in some_languages() {
            if let Some(name) = entry_name(lang, &h) {
                let own = step_name(lang, "Transform").unwrap_or_default();
                assert!(!own.is_empty() && name.contains(&own), "{}: {name:?} names the step {own:?}", lang.code());
            }
        }
    }

    /// The bottom of the panel's New Document from State button makes a new document, the active
    /// one, from the state a click on a row moved to. The source document stays open at that state.
    #[test]
    fn the_new_document_button_makes_a_document_from_the_selected_state() {
        let mut app = app_with_two_rectangles();
        app.session.execute("edit.undo", &json!({})).unwrap();
        let source = app.session.active().unwrap().doc.clone();
        let mut panel = Panel::new(app, show);
        panel.click("Create New Document from Current State");
        let app = panel.app();
        assert_eq!(app.session.documents().len(), 2);
        assert_eq!(app.session.active_index(), Some(1), "the new document is the active one");
        let st = app.session.active().unwrap();
        assert_eq!(st.doc.layers[0].children().unwrap().len(), 1, "the art of the selected state");
        assert!(st.is_dirty(), "the new document is unsaved");
        assert!(std::sync::Arc::ptr_eq(&app.session.documents()[0].doc, &source), "the source stays at that state");
    }

    /// A row menu's Add Bookmark on a state to redo, while typing is in progress, keeps neither the
    /// typing nor a bookmark: keeping the typing would clear that state.
    #[test]
    fn adding_a_bookmark_to_a_state_to_redo_does_not_keep_typing_in_progress() {
        let mut app = app_with_two_rectangles();
        app.session.execute("edit.undo", &json!({})).unwrap();
        app.session.begin_interaction("Typing").unwrap();
        app.session.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        let mut h = row_menu_harness(app, 2);
        h.click_menu_item("Add Bookmark");
        h.frame();
        h.frame();
        let app = h.app();
        let st = app.session.active().unwrap();
        assert!(st.interaction.is_some(), "the typing goes on");
        assert_eq!(depth(&app), (1, 1), "the state to redo stays");
        assert!(st.history.bookmarks().is_empty());
    }

    /// The command checks that bookmarks can change before it applies the edit a tool computes.
    #[test]
    fn a_refused_add_bookmark_command_does_not_apply_a_pending_tool_edit() {
        let mut app = app_with_a_row_of_rectangles();
        app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        app.session.execute("edit.undoGroup.begin", &json!({})).unwrap();
        app.session.execute("document.activate", &json!({"index": 0})).unwrap();
        start_tool_edit(&mut app.session);
        let before = depth(&app);
        let doc = app.session.active().unwrap().doc.clone();

        let error = app.run("ui.history.addBookmark", json!({})).unwrap_err();
        assert!(error.contains(bookmarks::CHANGE_BLOCKED), "{error}");
        assert!(app.session.tool_waiting(), "the edit still waits");
        assert_eq!(depth(&app), before);
        assert!(Arc::ptr_eq(&app.session.active().unwrap().doc, &doc));
    }

    /// The command applies the edit a tool computes, then marks the state it leads to.
    #[test]
    fn the_add_bookmark_command_applies_a_pending_tool_edit_first() {
        let mut app = app_with_a_row_of_rectangles();
        start_tool_edit(&mut app.session);
        let (undo, _) = depth(&app);

        app.run("ui.history.addBookmark", json!({})).unwrap();
        assert!(!app.session.tool_waiting());
        let st = app.session.active().unwrap();
        assert_eq!(st.history.undo.len(), undo + 1);
        assert!(Arc::ptr_eq(&st.history.bookmarks()[0].state().unwrap(), &st.doc));
    }

    #[test]
    fn the_current_row_menu_uses_the_committed_bookmark_during_a_preview() {
        let mut app = app_with_two_rectangles();
        app.run("history.addBookmark", json!({})).unwrap();
        let current = depth(&app).0;
        app.session.begin_interaction("Move").unwrap();
        app.session.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();

        let h = row_menu_harness(app, current);
        assert!(h.shows("Edit Bookmark…"));
        assert!(h.shows("Remove Bookmark"));
        assert!(!h.menu_item_enabled("Add Bookmark"));
    }

    fn focus_previous_state(panel: &mut Panel) {
        for _ in 0..4 {
            panel.key(egui::Key::Tab, egui::Modifiers::NONE);
            if panel.focused_nth(Role::LIST_ITEM, 2) {
                break;
            }
        }
        assert!(panel.focused_nth(Role::LIST_ITEM, 2));
        panel.key(egui::Key::ArrowUp, egui::Modifiers::NONE);
        assert!(panel.focused_nth(Role::LIST_ITEM, 1));
        assert_eq!(depth(&panel.app()), (2, 0), "moving focus must not step history");
    }

    #[test]
    fn keyboard_activation_steps_to_the_focused_state() {
        let mut h = history_harness(app_with_two_rectangles());
        focus_previous_state(&mut h);
        h.key(egui::Key::Enter, egui::Modifiers::NONE);
        h.frame();
        h.frame();
        assert_eq!(depth(&h.app()), (1, 1));
        assert_eq!(h.app().session.active().unwrap().doc.layers[0].children().unwrap().len(), 1);
    }
    #[test]
    fn switching_documents_dismisses_the_row_menu_without_clearing_either_history() {
        let mut app = app_with_two_rectangles();
        app.session.execute("edit.undo", &json!({})).unwrap();
        app.session.execute("file.new", &json!({"width": 200, "height": 150})).unwrap();
        for x in [10, 60] {
            app.session.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap();
        }
        app.session.execute("edit.undo", &json!({})).unwrap();
        app.session.execute("document.activate", &json!({"index": 0})).unwrap();
        let mut h = row_menu_harness(app, 1);
        assert!(h.shows("Clear History"));
        h.app().session.execute("document.activate", &json!({"index": 1})).unwrap();
        h.frame();
        h.frame();
        assert!(!h.shows("Clear History"), "the other document must not inherit the popup");
        h.app().session.execute("document.activate", &json!({"index": 0})).unwrap();
        h.frame();
        h.frame();
        assert!(!h.shows("Clear History"), "switching back must not revive the popup");
        for st in h.app().session.documents() {
            assert_eq!((st.history.undo.len(), st.history.redo.len()), (1, 1));
        }
    }

    #[test]
    fn keyboard_opens_dismisses_and_activates_the_focused_rows_menu() {
        let app = app_with_two_rectangles();
        let source = app.session.active().unwrap().doc.clone();
        let wanted = app.session.active().unwrap().history.undo[1].doc.clone();
        let mut h = history_harness(app);
        focus_previous_state(&mut h);
        h.key(egui::Key::F10, egui::Modifiers::SHIFT);
        h.frame();
        h.frame();
        assert!(h.focused("New Document from State"));
        assert_eq!(depth(&h.app()), (2, 0), "opening does not step");
        h.key(egui::Key::Escape, egui::Modifiers::NONE);
        h.frame();
        h.frame();
        assert!(!h.shows("New Document from State"));
        assert!(h.focused_nth(Role::LIST_ITEM, 1));
        h.key(egui::Key::F10, egui::Modifiers::SHIFT);
        h.frame();
        h.frame();
        h.key(egui::Key::Enter, egui::Modifiers::NONE);
        h.frame();
        h.frame();
        assert_eq!(h.app().session.documents().len(), 2);
        assert_eq!(h.app().session.active().unwrap().doc.layers, wanted.layers);
        assert!(Arc::ptr_eq(&h.app().session.documents()[0].doc, &source));
        assert_eq!(h.app().session.documents()[0].history.undo.len(), 2);
    }

    #[test]
    fn right_clicking_an_earlier_state_opens_its_menu_without_stepping() {
        let h = row_menu_harness(app_with_two_rectangles(), 1);
        assert!(h.shows("New Document from State"));
        assert!(h.shows("Step to This State"));
        assert!(h.shows("Clear History"));
        assert_eq!(depth(&h.app()), (2, 0));
    }

    #[test]
    fn the_row_menu_makes_a_new_document_from_that_snapshot() {
        let mut app = app_with_two_rectangles();
        app.session.execute("edit.undo", &json!({})).unwrap();
        let snapshot = app.session.active().unwrap().doc.clone();
        app.session.execute("edit.redo", &json!({})).unwrap();
        let source = app.session.active().unwrap().doc.clone();
        let mut h = row_menu_harness(app, 1);
        h.click_menu_item("New Document from State");
        h.frame();
        h.frame();
        let app = h.app();
        assert_eq!(app.session.documents().len(), 2);
        assert_eq!(app.session.active_index(), Some(1));
        let st = app.session.active().unwrap();
        assert_eq!(st.doc.layers, snapshot.layers, "the historic artwork");
        assert!(st.is_dirty());
        assert_eq!(depth(&app), (0, 0));
        assert!(std::sync::Arc::ptr_eq(&app.session.documents()[0].doc, &source));
        assert_eq!(app.session.documents()[0].history.undo.len(), 2);
    }

    #[test]
    fn the_row_menu_steps_backward_and_forward_to_the_target() {
        for (current, target) in [(2, 0), (0, 2), (1, 1)] {
            let mut app = app_with_two_rectangles();
            for _ in current..2 {
                app.session.execute("edit.undo", &json!({})).unwrap();
            }
            let mut h = row_menu_harness(app, target);
            assert_eq!(h.menu_item_enabled("Step to This State"), current != target);
            h.click_menu_item("Step to This State");
            h.frame();
            h.frame();
            assert_eq!(depth(&h.app()), (target, 2 - target));
            assert_eq!(h.app().session.active().unwrap().doc.layers[0].children().unwrap().len(), target);
        }
    }

    #[test]
    fn the_row_menu_clears_undo_and_redo_without_changing_art() {
        let mut app = app_with_two_rectangles();
        app.session.execute("edit.undo", &json!({})).unwrap();
        let source = app.session.active().unwrap().doc.clone();
        let mut h = row_menu_harness(app, 0);
        h.click_menu_item("Clear History");
        h.frame();
        h.frame();
        assert_eq!(depth(&h.app()), (0, 0));
        assert!(std::sync::Arc::ptr_eq(&h.app().session.active().unwrap().doc, &source));
        let mut empty = app_with_two_rectangles();
        empty.session.execute("edit.clearHistory", &json!({})).unwrap();
        let h = row_menu_harness(empty, 0);
        assert!(!h.menu_item_enabled("Clear History"));
    }

    #[test]
    fn stepping_settles_typing_and_follows_the_snapshot_when_rows_shift() {
        for (limit, row) in [(10, 0), (2, 1)] {
            let mut app = app_with_two_rectangles();
            app.session.active_mut().unwrap().history.limit = limit;
            let st = app.session.active().unwrap();
            let wanted = st.history.state(&st.doc, row).unwrap().clone();
            app.session.begin_interaction("Typing").unwrap();
            app.session.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
            let mut h = row_menu_harness(app, row);
            h.click_menu_item("Step to This State");
            h.frame();
            h.frame();
            let app = h.app();
            let st = app.session.active().unwrap();
            assert_eq!(st.doc.layers, wanted.layers, "limit {limit}, row {row}");
            assert!(st.interaction.is_none());
            assert_eq!(st.history.undo.len(), 0);
        }
    }

    #[test]
    fn copying_a_state_resolves_pending_tool_edits_without_copying_a_neighbor() {
        use vectorcraft_tools::{PointerEvent, PointerKind};

        for (row, finishes_while_open) in [(0, false), (1, false), (0, true), (1, true)] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.run("file.new", json!({"width": 800, "height": 200})).unwrap();
            // A Shape Builder merge over this many segments computes on another thread.
            for k in 0..40 {
                app.run("shape.rectangle", json!({"x": k * 10, "y": 0, "width": 20, "height": 20})).unwrap();
            }
            app.run("select.all", json!({})).unwrap();
            app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
            let st = app.session.active_mut().unwrap();
            st.history.limit = 2;
            st.trim_history();
            let wanted = st.history.state(&st.doc, row).unwrap().clone();
            let view = app.view_info();
            crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::Move, 15.0, 10.0), view);
            app.session.tool_poll(view, true).unwrap();
            crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::Down, 15.0, 10.0), view);
            crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::Up, 15.0, 10.0), view);
            assert!(app.session.tool_waiting());
            let mut h = row_menu_harness(app, row);
            if finishes_while_open {
                let requests = h.app().session.finish_tool_edit();
                crate::canvas::apply_requests(&mut h.app(), requests);
                h.frame();
                h.frame();
            }
            h.click_menu_item("New Document from State");
            h.frame();
            h.frame();
            let app = h.app();
            assert!(!app.session.tool_waiting());
            if row == 0 {
                assert_eq!(app.session.documents().len(), 1, "the pruned snapshot must not copy its neighbor");
                assert_eq!(app.ui.status, "That history state is no longer available.");
            } else {
                assert_eq!(app.session.active_index(), Some(1));
                assert_eq!(app.session.active().unwrap().doc.layers, wanted.layers, "the retained snapshot moved from row 1 to row 0");
            }
        }
    }
}
