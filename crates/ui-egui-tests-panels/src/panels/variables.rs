use serde_json::json;
use vectorcraft_doc::VariableKind;
use vectorcraft_engine::cmd::VariableSortKey;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::panels::variables::*;

mod tests {
    use super::*;

    include!("../../../ui-egui/src/tests/support/panels/variables/tests.rs");

    #[test]
    fn context_menu_deletes_clicked_variable_in_one_undo_step() {
        let mut app = app_with_data();
        app.run("variable.define", json!({"name": "Other", "kind": "visibility"})).unwrap();
        app.run("variable.highlight", json!({"variable": "Other"})).unwrap();
        let before = undo_steps(&app);
        let mut d = Driver::new();
        let nodes = open_row_menu(&mut d, &mut app, "Name");
        // A command can change the highlight while this row's menu remains open.
        app.run("variable.highlight", json!({"variable": "Other"})).unwrap();
        app.run("variable.sort", json!({"by": "name", "descending": true})).unwrap();
        d.frame(&mut app, vec![]);
        d.click(&mut app, &menu_button(&nodes, "Delete Variable"));
        let st = app.session.active().unwrap();
        assert!(st.doc.variables.variable("Name").is_none());
        assert!(st.doc.variables.variable("Other").is_some());
        assert_eq!(undo_steps(&app), before + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert!(app.session.active().unwrap().doc.variables.variable("Name").is_some());
        assert!(!app.session.active().unwrap().doc.variables.objects_of("Name").is_empty());
    }

    #[test]
    fn context_menu_unbinds_only_clicked_variable() {
        let mut app = app_with_data();
        let bound = app.session.active().unwrap().doc.variables.objects_of("Name");
        app.run("variable.define", json!({"name": "Visible", "kind": "visibility"})).unwrap();
        app.run("variable.bind", json!({"variable": "Visible", "ids": [bound[0].0]})).unwrap();
        let before = undo_steps(&app);
        let mut d = Driver::new();
        let nodes = open_row_menu(&mut d, &mut app, "Name");
        d.click(&mut app, &menu_button(&nodes, "Unbind Variable"));
        let st = app.session.active().unwrap();
        assert!(st.doc.variables.objects_of("Name").is_empty());
        assert_eq!(st.doc.variables.objects_of("Visible"), bound);
        assert_eq!(undo_steps(&app), before + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().doc.variables.objects_of("Name"), bound);
    }

    #[test]
    fn context_menu_unbinds_both_group_and_nested_object() {
        let mut app = app_with_data();
        let text = app.session.active().unwrap().doc.variables.objects_of("Name")[0];
        let rect = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [text.0, rect]})).unwrap();
        let group = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
        app.run("variable.define", json!({"name": "Visible", "kind": "visibility"})).unwrap();
        // Bind separately so both the group and its child have the variable.
        for id in [group, text.0] {
            app.run("variable.bind", json!({"variable": "Visible", "ids": [id]})).unwrap();
        }
        assert_eq!(app.session.active().unwrap().doc.variables.objects_of("Visible").len(), 2);
        let before = undo_steps(&app);
        let mut d = Driver::new();
        let nodes = open_row_menu(&mut d, &mut app, "Visible");
        d.click(&mut app, &menu_button(&nodes, "Unbind Variable"));
        assert!(app.session.active().unwrap().doc.variables.objects_of("Visible").is_empty());
        assert_eq!(undo_steps(&app), before + 1);
        assert_eq!(app.session.active().unwrap().doc.variables.objects_of("Name"), vec![text]);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().doc.variables.objects_of("Visible").len(), 2);
    }

    #[test]
    fn context_menu_cannot_act_on_same_named_variable_in_another_document() {
        use egui::accesskit::{Action, ActionRequest, TreeId};
        for label in ["Delete Variable", "Unbind Variable"] {
            let mut app = app_with_data();
            let original = app.session.active().unwrap().doc.variables.clone();
            app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
            let text = app.run("text.create", json!({"x": 10, "y": 40, "text": "Alice"})).unwrap()["id"].clone();
            app.run("variable.define", json!({"name": "Name", "kind": "text"})).unwrap();
            app.run("variable.bind", json!({"variable": "Name", "ids": [text]})).unwrap();
            let other = app.session.active().unwrap().doc.variables.clone();
            assert!(app.session.set_active(0));
            let mut d = Driver::new();
            let nodes = open_row_menu(&mut d, &mut app, "Name");
            let action = menu_button(&nodes, label);
            let target_node = d
                .nodes(&mut app)
                .into_iter()
                .find(|(_, n)| n.role() == egui::accesskit::Role::MenuItem && n.label() == action.label())
                .expect("the open menu action")
                .0;
            assert!(app.session.set_active(1));
            assert!(!d.nodes(&mut app).iter().any(|(id, _)| *id == target_node), "{label}: the old menu carried over");
            // A queued accessibility click must not dispatch the old menu action in the new document.
            d.frame(
                &mut app,
                vec![egui::Event::AccessKitActionRequest(ActionRequest {
                    action: Action::Click,
                    target_node,
                    target_tree: TreeId::ROOT,
                    data: None,
                })],
            );
            assert_eq!(app.session.active().unwrap().doc.variables, other, "{label}: changed the second document");
            assert!(app.session.set_active(0));
            assert_eq!(app.session.active().unwrap().doc.variables, original, "{label}: changed the first document");
        }
    }

    #[test]
    fn context_menu_make_text_dynamic_requires_text_without_a_text_binding() {
        let mut app = app_with_data();
        let text = app.session.active().unwrap().doc.variables.objects_of("Name")[0];
        app.run("select.set", json!({"ids": [text.0]})).unwrap();
        let mut d = Driver::new();
        let nodes = open_row_menu(&mut d, &mut app, "Name");
        assert!(menu_button(&nodes, "Make Text Dynamic").is_disabled());
        assert!(!menu_button(&nodes, "Make Visibility Dynamic").is_disabled());
        d.frame(
            &mut app,
            vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }],
        );
        app.run("variable.unbind", json!({"ids": [text.0], "variable": "Name"})).unwrap();
        app.run("variable.define", json!({"name": "Visible", "kind": "visibility"})).unwrap();
        app.run("variable.bind", json!({"variable": "Visible", "ids": [text.0]})).unwrap();
        let nodes = open_row_menu(&mut d, &mut app, "Name");
        assert!(!menu_button(&nodes, "Make Text Dynamic").is_disabled(), "visibility bindings do not prevent a text variable");
        let before = undo_steps(&app);
        d.click(&mut app, &menu_button(&nodes, "Make Text Dynamic"));
        let vars = &app.session.active().unwrap().doc.variables;
        let bound = vars.bindings.get(&text).unwrap();
        assert!(bound.contains("Visible"));
        assert_eq!(vars.variables.iter().filter(|v| v.kind == VariableKind::Text && bound.contains(&v.name)).count(), 1);
        assert_eq!(undo_steps(&app), before + 1);
    }

    #[test]
    fn context_menu_disables_edits_when_locked_and_selection_actions_when_empty() {
        let mut app = app_with_data();
        app.run("variable.lock", json!({})).unwrap();
        let mut d = Driver::new();
        let nodes = open_row_menu(&mut d, &mut app, "Name");
        assert!(!menu_button(&nodes, "Select Bound Object").is_disabled());
        for label in [
            "Variable Options…",
            "Unbind Variable",
            "Make Text Dynamic",
            "Make Visibility Dynamic",
            "Make Image Dynamic",
            "Make Graph Dynamic",
            "Delete Variable",
        ] {
            assert!(menu_button(&nodes, label).is_disabled(), "{label}");
        }
        let mut app = app_with_data();
        app.run("variable.define", json!({"name": "Unbound", "kind": "visibility"})).unwrap();
        app.run("select.set", json!({"ids": []})).unwrap();
        let nodes = open_row_menu(&mut Driver::new(), &mut app, "Unbound");
        for label in
            ["Select Bound Object", "Unbind Variable", "Make Text Dynamic", "Make Visibility Dynamic", "Make Image Dynamic", "Make Graph Dynamic"]
        {
            assert!(menu_button(&nodes, label).is_disabled(), "{label}");
        }
        assert!(!menu_button(&nodes, "Delete Variable").is_disabled());
    }

    /// A document whose one data set, "Spring", is current.
    fn add_spring(app: &mut VectorcraftApp) {
        let t = app.run("text.create", json!({"x": 10, "y": 40, "text": "Alice"})).unwrap()["id"].as_u64().unwrap();
        app.run("variable.define", json!({"name": "Name", "kind": "text"})).unwrap();
        app.run("variable.bind", json!({"variable": "Name", "ids": [t]})).unwrap();
        app.run("dataset.capture", json!({})).unwrap();
        app.run("dataset.rename", json!({"name": "Data Set 1", "newName": "Spring"})).unwrap();
    }

    /// Clicks the Data Set box and types `text` over its name without pressing Enter.
    fn start_typing(panel: &mut crate::tests::panel_harness::Panel, text: &str) {
        panel.click_role(tl!("Data Set"), craft::ui::contract::Role::TEXT_INPUT);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(text);
    }

    /// With no current data set the Data Set box is empty and disabled, and shows no error. A blank
    /// name typed over a data set's shows the error, and Escape takes the error away with the name.
    #[test]
    fn the_data_set_box_shows_its_error_only_for_a_typed_blank_name() {
        use crate::tests::panel_harness::Panel;
        let field = craft::ui::contract::Role::TEXT_INPUT;
        let error = tl!("A data set needs a name");
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.frame();
        assert!(!panel.enabled_role(tl!("Data Set"), field), "there is no data set to rename");
        assert!(panel.painted(error).is_empty(), "no error before any input: {:?}", panel.texts());
        add_spring(&mut panel.app());
        panel.frame();
        panel.frame();
        assert!(panel.painted(error).is_empty(), "a named data set is no error: {:?}", panel.texts());
        start_typing(&mut panel, "  ");
        panel.frame();
        assert!(!panel.painted(error).is_empty(), "a typed blank name shows why it is refused: {:?}", panel.texts());
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        panel.frame();
        assert!(panel.painted(error).is_empty(), "Escape puts the name back: {:?}", panel.texts());
        assert_eq!(set_names(&mut panel.app()), ["Spring"], "nothing was renamed");
    }

    /// A name typed into the Data Set box renames nothing until it is committed, and it is dropped
    /// when another document becomes current, even when that document's current data set has the
    /// same name: Enter there renames neither document's data set.
    #[test]
    fn an_unfinished_data_set_name_does_not_rename_another_documents_data_set() {
        use crate::tests::panel_harness::Panel;
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        for _ in 0..2 {
            app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
            add_spring(&mut app);
        }
        app.run("document.activate", json!({"index": 0})).unwrap();
        let steps = undo_steps(&app);
        let mut panel = Panel::new(app, show);
        let names = |panel: &Panel| -> Vec<Vec<String>> {
            panel.app().session.documents().iter().map(|st| st.doc.variables.datasets.iter().map(|d| d.name.clone()).collect()).collect()
        };
        start_typing(&mut panel, "Summer");
        assert_eq!(names(&panel), [["Spring"], ["Spring"]], "typing renames nothing before Enter");
        assert_eq!(undo_steps(&panel.app()), steps, "typing adds no undo step");
        panel.app().run("document.activate", json!({"index": 1})).unwrap();
        panel.frame();
        panel.frame();
        let field = craft::ui::contract::Role::TEXT_INPUT;
        assert!(panel.focused_nth(field, 0), "the box keeps the focus through the switch");
        assert_eq!(panel.value_role(tl!("Data Set"), field).as_deref(), Some("Spring"), "the box shows the other document's name");
        assert_eq!(names(&panel), [["Spring"], ["Spring"]], "switching documents renames nothing");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(names(&panel), [["Spring"], ["Spring"]], "Enter in the other document renames neither data set");
    }

    /// A name typed into the Data Set box and not yet committed is dropped by File › Revert, which
    /// restores a data set of the same name: Enter afterwards does not rename the restored one.
    #[test]
    fn an_unfinished_data_set_name_does_not_rename_the_data_set_file_revert_restores() {
        use crate::tests::panel_harness::Panel;
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        add_spring(&mut app);
        let dir = vectorcraft_testkit::TempDir::new("variables-revert");
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        // An unsaved edit, so the revert has changes to throw away.
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
        let mut panel = Panel::new(app, show);
        start_typing(&mut panel, "Summer");
        panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
        assert_eq!(set_names(&mut panel.app()), ["Spring"], "the revert restores the data set");
        let steps = undo_steps(&panel.app());
        panel.frame();
        panel.frame();
        let field = craft::ui::contract::Role::TEXT_INPUT;
        assert!(panel.focused_nth(field, 0), "the box keeps the focus through the revert");
        assert_eq!(panel.value_role(tl!("Data Set"), field).as_deref(), Some("Spring"), "the box shows the restored name");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(set_names(&mut panel.app()), ["Spring"], "the restored data set keeps its name");
        assert_eq!(undo_steps(&panel.app()), steps, "no rename runs");
    }

    /// A name typed into the Data Set box and not yet committed is dropped when another data set of
    /// the same document becomes current: Enter afterwards renames neither data set. With the same
    /// data set current, Enter renames it.
    #[test]
    fn an_unfinished_data_set_name_does_not_rename_the_next_data_set() {
        use crate::tests::panel_harness::Panel;
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        add_spring(&mut app);
        app.run("dataset.capture", json!({"name": "Autumn"})).unwrap();
        app.run("dataset.select", json!({"name": "Spring"})).unwrap();
        let mut panel = Panel::new(app, show);
        start_typing(&mut panel, "Summer");
        panel.app().run("dataset.next", json!({})).unwrap();
        panel.frame();
        panel.frame();
        let field = craft::ui::contract::Role::TEXT_INPUT;
        assert_eq!(panel.value_role(tl!("Data Set"), field).as_deref(), Some("Autumn"), "the box shows the next data set's name");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(set_names(&mut panel.app()), ["Spring", "Autumn"], "Enter renames neither data set");
        start_typing(&mut panel, "Winter");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(set_names(&mut panel.app()), ["Spring", "Winter"], "Enter renames the data set the name was typed for");
    }

    /// A name being composed with an input method in the Data Set box is dropped when another data
    /// set becomes current: the composition's commit and Enter rename neither data set.
    #[test]
    fn a_composed_data_set_name_does_not_rename_the_next_data_set() {
        use crate::tests::panel_harness::Panel;
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        add_spring(&mut app);
        app.run("dataset.capture", json!({"name": "Autumn"})).unwrap();
        app.run("dataset.select", json!({"name": "Spring"})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.click_role(tl!("Data Set"), craft::ui::contract::Role::TEXT_INPUT);
        let preedit = |text: &str| egui::Event::Ime(egui::ImeEvent::Preedit { text: text.into(), active_range_chars: Some(0..text.chars().count()) });
        let field = craft::ui::contract::Role::TEXT_INPUT;
        panel.frame_with(vec![preedit("Sum")]);
        assert!(panel.value_role(tl!("Data Set"), field).is_some_and(|name| name.contains("Sum")), "the box shows the composition");
        panel.app().run("dataset.next", json!({})).unwrap();
        panel.frame();
        panel.frame();
        assert!(panel.focused_nth(field, 0), "the box keeps the focus through the switch");
        assert_eq!(panel.value_role(tl!("Data Set"), field).as_deref(), Some("Autumn"), "the box shows the next data set's name");
        panel.frame_with(vec![egui::Event::Ime(egui::ImeEvent::Commit("Summer".into()))]);
        assert_eq!(panel.value_role(tl!("Data Set"), field).as_deref(), Some("Autumn"), "the commit does not reach the box");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(set_names(&mut panel.app()), ["Spring", "Autumn"], "the composition renames neither data set");
    }

    /// Leaving the Data Set box with Tab commits the typed name as one undo step, and Escape puts
    /// the current name back without renaming anything.
    #[test]
    fn leaving_the_data_set_box_renames_once_and_escape_renames_nothing() {
        use crate::tests::panel_harness::Panel;
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        add_spring(&mut app);
        let steps = undo_steps(&app);
        let mut panel = Panel::new(app, show);
        let field = craft::ui::contract::Role::TEXT_INPUT;
        start_typing(&mut panel, "Summer");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!(panel.value_role(tl!("Data Set"), field).as_deref(), Some("Spring"), "Escape puts the name back");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(set_names(&mut panel.app()), ["Spring"], "Escape renames nothing");
        assert_eq!(undo_steps(&panel.app()), steps, "Escape adds no undo step");
        start_typing(&mut panel, "Summer");
        assert_eq!(set_names(&mut panel.app()), ["Spring"], "typing renames nothing");
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        assert_eq!(set_names(&mut panel.app()), ["Summer"], "Tab commits the typed name");
        assert_eq!(undo_steps(&panel.app()), steps + 1, "the rename is one undo step");
    }

    /// A press on a column header sorts the list by that column, and a second press on it reverses
    /// the order, as `variable.list` reports it; sorting is not an edit.
    #[test]
    fn a_header_click_sorts_the_list_and_a_second_click_reverses_it() {
        use egui::accesskit::Role;
        let mut app = app_with_data();
        let t = app.session.execute("text.create", &json!({"x": 10, "y": 80, "text": "Bob"})).unwrap()["id"].as_u64().unwrap();
        app.session.execute("layer.setProps", &json!({"id": t, "name": "Aaron"})).unwrap();
        let alice = app.session.doc().unwrap().doc.variables.objects_of("Name")[0];
        app.session.execute("layer.setProps", &json!({"id": alice.0, "name": "Bella"})).unwrap();
        app.session.execute("variable.define", &json!({"name": "age", "kind": "visibility"})).unwrap();
        app.session.execute("variable.bind", &json!({"variable": "age", "ids": [t]})).unwrap();
        let listed = |app: &mut VectorcraftApp| -> Vec<String> {
            let list = app.run("variable.list", json!({})).unwrap();
            list["variables"].as_array().unwrap().iter().map(|v| v["name"].as_str().unwrap().to_string()).collect()
        };
        let sort = |app: &VectorcraftApp| {
            let s = app.session.doc().unwrap().variables_sort;
            (s.by, s.descending)
        };
        let steps = undo_steps(&app);
        let mut d = Driver::new();
        // Objects: Aaron (age's type) before Bella (Name's); Type: text before visibility.
        for (header, key, ascending) in [
            ("Variables", VariableSortKey::Name, ["age", "Name"]),
            ("Objects", VariableSortKey::Object, ["age", "Name"]),
            ("Type", VariableSortKey::Type, ["Name", "age"]),
        ] {
            for descending in [false, true] {
                let nodes = d.nodes(&mut app);
                let (_, cell) = nodes.iter().find(|(_, n)| n.role() == Role::ColumnHeader && n.label() == Some(header)).expect("the header");
                let cell = cell.clone();
                d.click(&mut app, &cell);
                assert_eq!(sort(&app), (key, descending), "{header}");
                let mut want = ascending.map(str::to_string).to_vec();
                if descending {
                    want.reverse();
                }
                assert_eq!(listed(&mut app), want, "{header}");
            }
        }
        assert_eq!(undo_steps(&app), steps, "no undo step");
    }

    /// Choosing a data set, or stepping to one with the arrows, shows a status message when no
    /// object is bound to a variable it has a value for, for example after Import Data Sets…
    /// defines new variables. With such an object bound, choosing a data set or stepping to one
    /// clears the message.
    #[test]
    fn a_data_set_with_nothing_bound_shows_a_status_message() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let t = app.session.execute("text.create", &json!({"x": 10, "y": 40, "text": "x"})).unwrap()["id"].as_u64().unwrap();
        app.run("dataset.import", json!({"csv": "Name\nAnn\nBob\n"})).unwrap();
        let (a, b) = ("Data Set 1", "Data Set 2");
        let message = |row: &str| format!("nothing in data set {row} was applied: no object is bound to a variable it has a value for");
        app.run("dataset.select", json!({"name": a})).unwrap();
        assert_eq!(app.ui.status, message(a));
        app.run("dataset.next", json!({})).unwrap();
        assert_eq!(app.ui.status, message(b));
        app.run("dataset.prev", json!({})).unwrap();
        assert_eq!(app.ui.status, message(a));

        app.run("variable.bind", json!({"variable": "Name", "ids": [t]})).unwrap();
        app.run("dataset.select", json!({"name": b})).unwrap();
        assert_eq!(app.ui.status, "");
        // Stepping to a data set that applies clears the message as well.
        for step in ["dataset.next", "dataset.prev"] {
            app.run("variable.unbind", json!({"variable": "Name", "ids": [t]})).unwrap();
            app.run("dataset.select", json!({"name": a})).unwrap();
            assert_eq!(app.ui.status, message(a));
            app.run("variable.bind", json!({"variable": "Name", "ids": [t]})).unwrap();
            app.run(step, json!({})).unwrap();
            assert_eq!(app.ui.status, "", "{step}");
        }
    }

    /// The Type column's header shows its whole word, with room for its sort mark, in a panel as
    /// narrow as an icon-column flyout.
    #[test]
    fn the_type_column_header_shows_its_whole_word() {
        use crate::tests::panel_harness::Panel;
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.run("variable.define", json!({"name": "Caption", "kind": "text"})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(310.0, 300.0));
        panel.frame();
        panel.frame();
        let header = tl!("Type");
        let drawn = panel.painted(header);
        assert_eq!(drawn.len(), 1, "the header is drawn: {:?}", panel.texts());
        assert!(!panel.elided(header), "the header shows its whole word at {:?}", drawn[0]);
        panel.click_at(drawn[0].center());
        panel.frame();
        panel.frame();
        assert_eq!(panel.app().session.doc().unwrap().variables_sort.by, VariableSortKey::Type, "the click sorts by type");
        assert!(!panel.elided(header), "the sorted header shows its whole word beside its sort mark");
    }

    /// In a group shorter than its content, the body scrolls above the pinned footer: what the body draws shows only
    /// above the footer's first row, and the wheel brings the Data Sets heading into view there.
    /// Rendering the tall and short panels and driving wheel input requires several frames.
    #[test]
    fn a_short_panel_scrolls_its_body_above_the_footer() {
        use crate::tests::panel_harness::Panel;
        let mut panel = Panel::new(app_with_data(), show);
        let heading = tl!("Data Sets");
        let whole = |panel: &Panel| {
            panel.painted(heading).into_iter().zip(panel.painted_clips(heading)).any(|(rect, clip)| clip.expand(0.5).contains_rect(rect))
        };
        assert!(whole(&panel), "a tall panel shows the heading without scrolling");
        panel.room(egui::vec2(300.0, 100.0));
        panel.frame();
        panel.frame();
        let footer_top = panel.rect(tl!("Make Text Dynamic")).top();
        // The part of each run of the heading its clip lets through, and whether all of it is above the footer.
        let seen = |panel: &Panel| -> Vec<egui::Rect> {
            panel.painted(heading).into_iter().zip(panel.painted_clips(heading)).map(|(rect, clip)| rect.intersect(clip)).collect()
        };
        let clear = |shown: &[egui::Rect]| shown.iter().all(|r| !r.is_positive() || r.bottom() <= footer_top + 0.5);
        let before = seen(&panel);
        assert!(clear(&before), "the heading shows past the footer's top at {footer_top}: {before:?}");
        assert!(!whole(&panel), "the short body needs scrolling to show the whole heading");
        let body = egui::pos2(150.0, (footer_top / 2.0).max(1.0));
        for _ in 0..20 {
            if whole(&panel) {
                break;
            }
            panel.scroll_at(body, -10.0);
        }
        let after = seen(&panel);
        assert!(whole(&panel), "the wheel brings the whole heading into view: {after:?} with {:?}", panel.texts());
        assert!(clear(&after), "the scrolled heading shows above the footer's top at {footer_top}: {after:?}");
        assert!((panel.rect(tl!("Make Text Dynamic")).top() - footer_top).abs() < 0.5, "scrolling the body keeps the footer pinned");
    }
}
