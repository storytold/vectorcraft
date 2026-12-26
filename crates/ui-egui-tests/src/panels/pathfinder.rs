use craft::behavior::Mixed;
use serde_json::{Value, json};
use vectorcraft_engine::doc::ShapeMode;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::panels::pathfinder::*;

mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use egui::Modifiers;
    use vectorcraft_engine::doc::{NodeId, NodeKind};

    include!("../../../ui-egui/src/tests/support/panels/pathfinder/tests.rs");

    /// What a Shape Mode toggle reports: off, lit, or mixed.
    const OFF: Option<Mixed<bool>> = Some(Mixed::Same(false));

    const MIXED: Option<Mixed<bool>> = Some(Mixed::Mixed);

    /// The panel menu's compound shape items: Make with two or more objects selected, Release and
    /// Expand with a compound shape (or a member of one); the Expand button follows Expand, and
    /// with a member selected its Shape Mode button is lit.
    #[test]
    fn compound_shape_items_follow_the_selection() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let a = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].clone();
        let b = app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 50, "height": 50})).unwrap()["id"].clone();
        let mut p = Panel::new(app, show);
        let state = |p: &mut Panel| {
            p.frame();
            let app = p.app();
            let on = |id: &str| crate::menus::enabled(&app, id);
            (on("object.compoundShape.make"), on("object.compoundShape.release"), on("object.compoundShape.expand"), p.enabled("Expand"))
        };
        p.app().run("select.set", json!({"ids": [a]})).unwrap();
        assert_eq!(state(&mut p), (false, false, false, false), "one object");
        p.app().run("select.set", json!({"ids": [a, b]})).unwrap();
        assert_eq!(state(&mut p), (true, false, false, false), "two objects");
        p.app().run("object.compoundShape.make", json!({"mode": "subtract"})).unwrap();
        assert_eq!(state(&mut p), (false, true, true, true), "a compound shape");
        p.app().run("select.set", json!({"ids": [b]})).unwrap();
        assert_eq!(state(&mut p), (false, true, true, true), "a member");
        assert_eq!(p.toggled("Minus Front"), LIT, "the member's mode");
        assert!(p.enabled("Unite"), "a member takes another mode");
        assert_ne!(p.toggled("Unite"), LIT);
    }

    #[test]
    fn unite_cleans_up_overlaps_in_one_path() {
        for makes_compound in [false, true] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.run("file.new", json!({})).unwrap();
            app.run("path.create", json!({"d": "M 10 10 H 70 V 70 H 10 Z M 40 10 H 100 V 70 H 40 Z"})).unwrap();
            app.ui.shape_modes_compound = makes_compound;
            let mut panel = Panel::new(app, show);
            panel.frame();
            assert!(panel.enabled("Unite"), "one editable path can use permanent Unite");
            assert!(!panel.enabled("Minus Front"), "subtraction still needs a second shape");
            let undo_len = panel.app().session.doc().unwrap().history.undo.len();

            if makes_compound {
                panel.click("Unite");
                assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), undo_len, "one path cannot make a compound shape");

                // Alt has already gone up when the frame runs, but the click was released with it held.
                let pos = panel.rect("Unite").center();
                panel.frame_with(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::ALT },
                ]);
                panel.frame_with(vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::ALT,
                }]);
            } else {
                panel.click("Unite");
            }

            let app = panel.app();
            let st = app.session.doc().unwrap();
            let result = st.doc.node(st.selection.objects[0]).unwrap();
            assert_eq!(result.path_data().unwrap().subpaths.len(), 1);
            assert_eq!(st.history.undo.len(), undo_len + 1);
            assert!(crate::menus::enabled(&app, "pathfinder.repeat"));
        }
    }

    /// Two overlapping squares, the first at (`x`, 10), made into a Unite compound shape, which is
    /// left selected; returns the ids of its two members.
    fn compound_of_two(app: &mut VectorcraftApp, x: f64) -> [Value; 2] {
        select_two_squares(app, x);
        let ids = app.session.active().unwrap().selection.objects.clone();
        app.run("object.compoundShape.make", json!({"mode": "add"})).unwrap();
        [json!(ids[0].0), json!(ids[1].0)]
    }

    /// Selects `members` and gives them `mode`.
    fn set_mode(app: &mut VectorcraftApp, members: &[&Value], mode: &str) {
        app.run("select.set", json!({"ids": members})).unwrap();
        app.run("object.compoundShape.setMode", json!({"mode": mode})).unwrap();
    }

    /// The pressed state the toggle of each Shape Mode button reports.
    fn shape_mode_states(p: &mut Panel) -> Vec<Option<Mixed<bool>>> {
        p.frame();
        SHAPE_MODES.into_iter().map(|(_, label, _)| p.toggled(label)).collect()
    }

    /// Selected members in different modes show a mixed state on each of the four Shape Mode
    /// buttons, which stay enabled; the Pathfinder buttons are left as they are. A click gives every
    /// selected member the clicked mode in one undo step, and the mixed state goes.
    #[test]
    fn shape_modes_show_a_question_mark_while_the_selected_members_modes_differ() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let [a, b] = compound_of_two(&mut app, 10.0);
        set_mode(&mut app, &[&b], "subtract");
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        let mut p = Panel::new(app, show);
        let modes = vectorcraft_engine::cmd::selected_member_modes(&p.app().session);
        assert_eq!(modes.len(), 2);
        assert_ne!(modes[0], modes[1], "the members' modes differ");
        assert_eq!(shape_mode_states(&mut p), [MIXED; 4]);
        for (_, label, _) in SHAPE_MODES {
            assert!(p.enabled(label), "{label}");
        }
        for (_, label, _) in PATHFINDERS {
            assert_eq!(p.toggled(label), None, "{label}");
        }

        let undo = p.app().session.doc().unwrap().history.undo.len();
        p.click("Intersect");
        assert_eq!(vectorcraft_engine::cmd::selected_member_modes(&p.app().session), [ShapeMode::Intersect; 2]);
        assert_eq!(p.app().session.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
        assert_eq!(shape_mode_states(&mut p), [OFF, OFF, LIT, OFF]);
    }

    /// Members of two compound shapes are compared together: in different modes the buttons are
    /// mixed, and in one mode that mode's button is lit.
    #[test]
    fn members_of_two_compound_shapes_are_compared_together() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let [a, _] = compound_of_two(&mut app, 10.0);
        let [c, _] = compound_of_two(&mut app, 110.0);
        set_mode(&mut app, &[&c], "exclude");
        app.run("select.set", json!({"ids": [a, c]})).unwrap();
        let mut p = Panel::new(app, show);
        assert_eq!(shape_mode_states(&mut p), [MIXED; 4]);
        set_mode(&mut p.app(), &[&a, &c], "exclude");
        assert_eq!(shape_mode_states(&mut p), [OFF, OFF, OFF, LIT]);
    }

    /// No mixed state without members in different modes: nothing selected, plain objects, a
    /// whole compound shape, one member, members sharing a mode, and a whole compound shape with
    /// one of its members.
    #[test]
    fn shape_modes_show_no_question_mark_without_mixed_members() {
        let mut p = Panel::new(two_squares(), show);
        assert_eq!(shape_mode_states(&mut p), [OFF; 4], "two plain objects");
        let [a, b] = compound_of_two(&mut p.app(), 110.0);
        let shape = p.app().session.active().unwrap().selection.objects[0];
        set_mode(&mut p.app(), &[&b], "subtract");
        p.app().run("select.set", json!({"ids": [shape.0]})).unwrap();
        assert_eq!(shape_mode_states(&mut p), [OFF; 4], "the whole compound shape");
        p.app().run("select.set", json!({"ids": [b]})).unwrap();
        let lit = [OFF, LIT, OFF, OFF];
        assert_eq!(shape_mode_states(&mut p), lit, "one member");
        set_mode(&mut p.app(), &[&a, &b], "subtract");
        assert_eq!(shape_mode_states(&mut p), lit, "two members in one mode");
        set_mode(&mut p.app(), &[&a], "add");
        p.app().run("select.set", json!({"ids": [shape.0, b]})).unwrap();
        assert_eq!(shape_mode_states(&mut p), lit, "the shape and one member");
        p.app().run("select.none", json!({})).unwrap();
        assert_eq!(shape_mode_states(&mut p), [OFF; 4], "nothing selected");
    }

    /// Before a repeatable operation has run, Repeat Pathfinder is disabled and leaves the selected
    /// squares as they are, with a message in the status bar. After an operation has run, the
    /// command is disabled again while nothing is selected.
    #[test]
    fn cmd_4_does_nothing_before_an_operation_has_run() {
        let mut p = Panel::new(two_squares(), show);
        let before = objects(&p.app());
        assert_eq!(before.len(), 2);
        assert!(!crate::menus::enabled(&p.app(), "pathfinder.repeat"));
        press_repeat(&mut p.app());
        assert_eq!(objects(&p.app()), before, "Repeat changed nothing");
        assert!(!p.app().ui.status.is_empty(), "the status says why");
        p.click("Unite");
        p.app().run("select.none", json!({})).unwrap();
        assert!(!crate::menus::enabled(&p.app(), "pathfinder.repeat"), "nothing selected");
        assert!(p.app().run("pathfinder.repeat", json!({})).is_err());
    }

    /// One selected path cannot supply the operands for Minus Front; the command reports the failure.
    #[test]
    fn repeat_with_one_path_keeps_art_and_history() {
        let mut p = Panel::new(two_squares(), show);
        p.click("Minus Front");
        let before = objects(&p.app());
        assert_eq!(before.len(), 1);
        assert!(!crate::menus::enabled(&p.app(), "pathfinder.repeat"));
        press_repeat(&mut p.app());
        assert_eq!(objects(&p.app()), before);
        assert!(!p.app().ui.status.is_empty(), "the status says why");
        assert_eq!(p.app().last_pathfinder.as_deref(), Some("minusFront"));
    }

    /// A successful batch records its last repeatable Pathfinder step.
    #[test]
    fn batch_pathfinder_step_becomes_the_one_repeated() {
        let mut p = Panel::new(two_squares(), show);
        p.click("Intersect");
        select_two_squares(&mut p.app(), 110.0);
        p.app()
            .run(
                "command.batch",
                json!({"commands": [
                    {"command": "object.pathfinder.unite", "params": {}},
                    {"command": "select.none", "params": {}}
                ]}),
            )
            .unwrap();
        assert_eq!(p.app().last_pathfinder.as_deref(), Some("unite"));
        select_two_squares(&mut p.app(), 210.0);
        press_repeat(&mut p.app());
        assert_eq!(objects(&p.app()).last(), Some(&("path", [210.0, 10.0, 290.0, 90.0])));
    }

    /// A batch rollback leaves the previous Pathfinder operation available.
    #[test]
    fn failed_batch_pathfinder_step_keeps_history() {
        let mut p = Panel::new(two_squares(), show);
        p.click("Unite");
        select_two_squares(&mut p.app(), 110.0);
        let before = objects(&p.app());
        assert!(
            p.app()
                .run(
                    "command.batch",
                    json!({"commands": [
                        {"command": "object.pathfinder.intersect", "params": {}},
                        {"command": "unknown.command", "params": {}}
                    ]})
                )
                .is_err()
        );
        assert_eq!(p.app().last_pathfinder.as_deref(), Some("unite"));
        assert_eq!(objects(&p.app()), before);
        press_repeat(&mut p.app());
        assert_eq!(objects(&p.app()).last(), Some(&("path", [110.0, 10.0, 190.0, 90.0])));
    }

    /// A successful Trap keeps the last repeatable operation in history.
    #[test]
    fn successful_trap_keeps_history() {
        let mut p = Panel::new(two_squares(), show);
        p.click("Unite");
        let mut app = p.app();
        let mut rect = |x: f64, color: &str| {
            let id = app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 50, "height": 50})).unwrap()["id"].clone();
            app.run("paint.setFill", json!({"color": color})).unwrap();
            id
        };
        let (a, b) = (rect(110.0, "#ffff00"), rect(160.0, "#0000ff"));
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        app.run("object.pathfinder.trap", json!({"thickness": 2, "tintReduction": 30})).unwrap();
        assert_eq!(app.last_pathfinder.as_deref(), Some("unite"));
    }

    /// Repeat reads the current options instead of replaying the earlier command's settings.
    #[test]
    fn repeat_uses_current_pathfinder_options() {
        let mut app = two_squares();
        app.run("object.pathfinder.divide", json!({})).unwrap();
        assert_eq!(app.last_pathfinder.as_deref(), Some("divide"));
        app.run("object.pathfinder.options", json!({"precision": 1.0})).unwrap();
        let a = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap()["id"].clone();
        let b = app.run("shape.rectangle", json!({"x": 0, "y": 99.5, "width": 100, "height": 100})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        let id = app.run("pathfinder.repeat", json!({})).unwrap()["ids"][0].as_u64().unwrap();
        let group = app.session.active().unwrap().doc.node(NodeId(id)).unwrap();
        assert_eq!(group.children().unwrap().len(), 2);
        assert_eq!(app.last_pathfinder.as_deref(), Some("divide"));
    }

    /// Compound-shape creation and member edits leave destructive Pathfinder history alone.
    #[test]
    fn compound_shape_commands_do_not_set_history() {
        let mut p = Panel::new(two_squares(), show);
        let a = p.app().session.active().unwrap().selection.objects[0];
        p.click_with("Minus Front", Modifiers::ALT);
        assert_eq!(p.app().last_pathfinder, None);
        p.app().run("select.set", json!({"ids": [a.0]})).unwrap();
        p.click("Unite");
        assert_eq!(p.app().last_pathfinder, None);
        assert!(!crate::menus::enabled(&p.app(), "pathfinder.repeat"));
    }

    /// The panel over two selected squares, with the Compound Shapes add-on's setting `on` or off.
    fn panel_with_setting(on: bool) -> Panel {
        let mut app = two_squares();
        if on {
            app.run("window.pathfinder.compoundShapes", json!({})).unwrap();
        }
        Panel::new(app, show)
    }

    /// Off (the default) a Shape Mode click is the permanent Pathfinder result and Alt-click makes a
    /// compound shape; with the Compound Shapes add-on's setting on it is the other way round.
    #[test]
    fn the_compound_shapes_setting_swaps_click_and_alt_on_the_shape_modes() {
        // Off: unchanged.
        let mut p = panel_with_setting(false);
        assert!(!p.app().ui.shape_modes_compound);
        p.click("Unite");
        assert_eq!(
            {
                let app = p.app();
                (objects(&app).len(), compound_shapes(&app))
            },
            (1, 0),
            "a click is permanent"
        );
        let mut p = panel_with_setting(false);
        p.click_with("Unite", Modifiers::ALT);
        assert_eq!(compound_shapes(&p.app()), 1, "Alt makes a compound shape");

        // On: a click makes the compound shape, Alt the permanent result.
        let mut p = panel_with_setting(true);
        assert!(p.app().ui.shape_modes_compound);
        assert_eq!(crate::menus::checked(&p.app(), "window.pathfinder.compoundShapes", &Value::Null), Some(true));
        p.click("Unite");
        assert_eq!(compound_shapes(&p.app()), 1, "a click makes a compound shape");
        let mut p = panel_with_setting(true);
        p.click_with("Unite", Modifiers::ALT);
        assert_eq!(
            {
                let app = p.app();
                (objects(&app).len(), compound_shapes(&app))
            },
            (1, 0),
            "Alt is permanent"
        );

        // Toggled off again, and the check mark follows.
        p.app().run("window.pathfinder.compoundShapes", json!({})).unwrap();
        assert!(!p.app().ui.shape_modes_compound);
        assert_eq!(crate::menus::checked(&p.app(), "window.pathfinder.compoundShapes", &Value::Null), Some(false));
    }

    /// Members of a compound shape that are selected take the clicked mode whatever the setting says.
    #[test]
    fn selected_members_take_the_mode_with_the_setting_on() {
        let mut p = panel_with_setting(true);
        p.click("Unite");
        let shape = p.app().session.active().unwrap().selection.objects[0];
        let front = p.app().session.active().unwrap().doc.node(shape).unwrap().children().unwrap().last().unwrap().id;
        p.app().run("select.set", json!({"ids": [front.0]})).unwrap();
        p.click("Minus Front");
        assert_eq!(compound_shapes(&p.app()), 1, "no second compound shape");
        assert_eq!(vectorcraft_engine::cmd::selected_member_modes(&p.app().session), [ShapeMode::Subtract]);
    }

    /// The setting is kept with the preferences; preferences saved before it read as off.
    #[test]
    fn the_compound_shapes_setting_is_saved_and_older_preferences_read_as_off() {
        let mut app = two_squares();
        app.run("window.pathfinder.compoundShapes", json!({})).unwrap();
        let mut saved = serde_json::to_value(&app.ui).unwrap();
        assert_eq!(saved["shape_modes_compound"], json!(true));
        assert!(serde_json::from_value::<crate::state::UiState>(saved.clone()).unwrap().shape_modes_compound);
        saved.as_object_mut().unwrap().remove("shape_modes_compound");
        assert!(!serde_json::from_value::<crate::state::UiState>(saved).unwrap().shape_modes_compound);
    }
}
