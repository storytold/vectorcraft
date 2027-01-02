use egui::Ui;
use serde_json::json;
use vectorcraft_tools::{addons::box3d::CustomShape, shape::MAX_CORNER_RADIUS};
use vectorcraft_ui_egui::VectorcraftApp;

mod selection_tests;

mod cancel_tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers, vec2};

    fn window(app: &mut VectorcraftApp, ui: &mut Ui) {
        app.tick(ui.ctx());
        app.ui(ui);
    }

    fn application() -> VectorcraftApp {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        app.run("window.control", json!({})).unwrap();
        app
    }

    fn radius(panel: &Panel, node: vectorcraft_doc::NodeId) -> [f64; 4] {
        let app = panel.app();
        let shape = CustomShape::read_for_update(app.session.active().unwrap().doc.node(node).unwrap(), false).unwrap();
        let CustomShape::Rectangle { radii, .. } = shape else { panic!("the fixture is a live rectangle") };
        radii
    }

    #[test]
    fn a_canceled_radius_scrub_restores_future_tool_options_and_selected_geometry() {
        for tool in ["roundedRectangle", "box3d"] {
            for selected in [false, true] {
                for cancel in [false, true] {
                    let mut app = application();
                    let node = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 100, "height": 80, "radius": 3.5})).unwrap()["id"]
                        .as_u64()
                        .unwrap();
                    app.run("tool.select", json!({"tool": tool})).unwrap();
                    let values = if tool == "box3d" {
                        json!({"shape": "rectangle", "cornerSymmetry": true, "cornerRadius": 7.25, "cornerRadii": [7.25, 8.25, 9.25, 10.25]})
                    } else {
                        json!({"cornerRadius": 7.25})
                    };
                    app.run("tool.setOption", json!({"values": values})).unwrap();
                    if tool == "box3d" {
                        app.run("tool.setOption", json!({"key": "cornerRadii", "value": [7.25, 8.25, 9.25, 10.25]})).unwrap();
                        assert_eq!(app.session.tool_options()["cornerRadii"], json!([7.25, 8.25, 9.25, 10.25]));
                    }
                    app.run("select.set", json!({"ids": if selected { vec![node] } else { vec![] }})).unwrap();
                    let options = app.session.tool_options();
                    let original = app.session.active().unwrap().doc.clone();
                    let undo = app.session.active().unwrap().history.undo.len();
                    let mut panel = Panel::new(app, window);
                    panel.room(vec2(2200.0, 1000.0));
                    panel.frame();
                    panel.frame();
                    panel.drag_hold_role("Radius", Role::LABEL, vec2(12.0, 0.0));
                    let changed = panel.app().session.tool_options();
                    assert_ne!(changed, options, "the actual side-label scrub updates the future shape settings");
                    if selected {
                        assert_ne!(radius(&panel, vectorcraft_doc::NodeId(node)), [3.5; 4], "the selected shape previews the scrub");
                    }
                    if cancel {
                        panel.key(Key::Escape, Modifiers::NONE);
                        assert_eq!(
                            panel.app().session.tool_options(),
                            options,
                            "Escape restores the exact original tool settings, including coupled radii"
                        );
                        assert_eq!(panel.app().session.active().unwrap().doc, original);
                    }
                    panel.release();
                    assert_eq!(
                        panel.app().session.tool_options(),
                        if cancel { options.clone() } else { changed.clone() },
                        "release after Escape cannot reapply the scrub"
                    );
                    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + usize::from(selected && !cancel));
                    if selected && !cancel {
                        panel.app().run("edit.undo", json!({})).unwrap();
                    }
                    assert_eq!(panel.app().session.active().unwrap().doc, original);

                    // A normal subsequent canvas drag uses the settings that the field left behind.
                    let from = panel.app().canvas_view().unwrap().rect.min + vec2(120.0, 120.0);
                    panel.drag_between(from, from + vec2(100.0, 80.0), Modifiers::NONE);
                    let created = panel.app().session.active().unwrap().selection.objects[0];
                    assert_ne!(created.0, node, "the canvas drag creates new art rather than grabbing the selected shape's widgets");
                    let expected = if cancel { &options } else { &changed };
                    let radii = if tool == "box3d" && expected["cornerSymmetry"].as_bool() == Some(false) {
                        std::array::from_fn(|i| expected["cornerRadii"][i].as_f64().unwrap())
                    } else {
                        [expected["cornerRadius"].as_f64().unwrap(); 4]
                    };
                    assert_eq!(radius(&panel, created), radii, "the next shape uses the accepted or restored defaults");
                }
            }
        }
    }

    /// A rectangle that keeps relative radii shows and passes on its radius as a document length:
    /// unlinking the corners leaves it as it was drawn.
    #[test]
    fn a_relative_radius_shows_as_a_length_and_unlinking_keeps_it() {
        let mut app = application();
        let node = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 100, "height": 80, "radius": 10})).unwrap()["id"].as_u64().unwrap();
        app.run("object.setLiveShape", json!({"ids": [node], "relativeRadii": true})).unwrap();
        app.run("tool.select", json!({"tool": "box3d"})).unwrap();
        app.run("tool.setOption", json!({"values": {"shape": "rectangle", "cornerSymmetry": true}})).unwrap();
        app.run("select.set", json!({"ids": [node]})).unwrap();
        let drawn = app.session.active().unwrap().doc.clone();
        let mut panel = Panel::new(app, window);
        panel.room(vec2(2200.0, 1000.0));
        panel.frame();
        panel.frame();
        let shown = |panel: &Panel, name: &str| panel.numeric_role(name, Role::SPIN_BUTTON).and_then(|n| n.value).unwrap();
        assert!((shown(&panel, "Radius") - 10.0).abs() < 1e-6, "{}", shown(&panel, "Radius"));
        panel.click("Link");
        panel.frame();
        assert_eq!(panel.app().session.tool_options()["cornerSymmetry"], json!(false));
        assert!((shown(&panel, "TL") - 10.0).abs() < 1e-6, "{}", shown(&panel, "TL"));
        assert_eq!(panel.app().session.active().unwrap().doc, drawn, "unlinking changes no corner");
    }

    /// Types `text` into the number field `name` and accepts it.
    fn enter(panel: &mut Panel, name: &str, text: &str) {
        panel.click_role(name, Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text(&crate::tests::regional_text(text));
        panel.key(Key::Enter, Modifiers::NONE);
        panel.frame();
    }

    fn corner_lengths(panel: &Panel, node: u64) -> [f64; 4] {
        let app = panel.app();
        CustomShape::read(app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(node)).unwrap()).unwrap().corner_lengths().unwrap()
    }

    fn assert_lengths(got: [f64; 4], want: [f64; 4], what: &str) {
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6), "{what}: {got:?}, not {want:?}");
    }

    /// With several rectangles selected, unlinking changes none of them and a corner field sets
    /// that corner of each, whose other corners stay.
    #[test]
    fn unlinking_and_a_corner_field_keep_the_other_corners_of_every_selected_rectangle() {
        for relative in [false, true] {
            let mut app = application();
            let [a, b] = [([10, 100], [3.0, 5.0, 7.0, 9.0]), ([200, 160], [12.0, 14.0, 16.0, 18.0])].map(|([x, size], radii)| {
                let p = json!({"x": x, "y": 10, "width": size, "height": size, "radii": radii});
                let id = app.run("addon.shapes.rectangle", p).unwrap()["id"].as_u64().unwrap();
                app.run("object.setLiveShape", json!({"ids": [id], "relativeRadii": relative})).unwrap();
                id
            });
            app.run("tool.select", json!({"tool": "box3d"})).unwrap();
            app.run("tool.setOption", json!({"values": {"shape": "rectangle", "cornerSymmetry": true}})).unwrap();
            app.run("select.set", json!({"ids": [a, b]})).unwrap();
            let drawn = app.session.active().unwrap().doc.clone();
            let undo = app.session.active().unwrap().history.undo.len();
            let mut panel = Panel::new(app, window);
            panel.room(vec2(2200.0, 1000.0));
            panel.frame();
            panel.frame();
            panel.click("Link");
            panel.frame();
            assert_eq!(panel.app().session.tool_options()["cornerSymmetry"], json!(false));
            assert_eq!(panel.app().session.active().unwrap().doc, drawn, "relative {relative}: unlinking changes no corner");
            enter(&mut panel, "TR", "20");
            assert_lengths(corner_lengths(&panel, a), [3.0, 20.0, 7.0, 9.0], "the first");
            assert_lengths(corner_lengths(&panel, b), [12.0, 20.0, 16.0, 18.0], "the second");
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
        }
    }

    /// A shape can be rounder than the largest radius a tool keeps. Its fields still set the tool's
    /// radii, each at most that.
    #[test]
    fn a_radius_above_the_tool_limit_sets_the_tool_to_its_limit() {
        let limit = MAX_CORNER_RADIUS;
        for (linked, field, shape, tool) in
            [(false, "TL", [40.0, 1500.0, 1500.0, 1500.0], [40.0, limit, limit, limit]), (true, "Radius", [1400.0; 4], [limit; 4])]
        {
            let mut app = application();
            let p = json!({"x": 0, "y": 0, "width": 4000, "height": 4000, "radius": 1500});
            let id = app.run("addon.shapes.rectangle", p).unwrap()["id"].as_u64().unwrap();
            app.run("tool.select", json!({"tool": "box3d"})).unwrap();
            app.run("tool.setOption", json!({"values": {"shape": "rectangle", "cornerSymmetry": linked}})).unwrap();
            app.run("select.set", json!({"ids": [id]})).unwrap();
            let mut panel = Panel::new(app, window);
            panel.room(vec2(2200.0, 1000.0));
            panel.frame();
            panel.frame();
            enter(&mut panel, field, if linked { "1400" } else { "40" });
            assert_lengths(corner_lengths(&panel, id), shape, field);
            assert_eq!(panel.app().session.tool_options()["cornerRadii"], json!(tool), "{field}");
        }
    }

    #[test]
    fn a_retired_shape_scrub_cannot_restore_options_into_the_new_tool() {
        let mut app = application();
        app.run("tool.select", json!({"tool": "roundedRectangle"})).unwrap();
        app.run("tool.setOption", json!({"key": "cornerRadius", "value": 7.25})).unwrap();
        let mut panel = Panel::new(app, window);
        panel.room(vec2(2200.0, 1000.0));
        panel.frame();
        panel.frame();
        panel.drag_hold_role("Radius", Role::LABEL, vec2(12.0, 0.0));
        assert_ne!(panel.app().session.tool_options()["cornerRadius"], json!(7.25));
        panel.app().run("tool.select", json!({"tool": "ellipse"})).unwrap();
        let before = panel.app().session.tool_options();
        let document = panel.app().session.active().unwrap().doc.clone();
        let undo = panel.app().session.active().unwrap().history.undo.len();
        panel.frame();
        panel.key(Key::Escape, Modifiers::NONE);
        panel.release();
        assert_eq!(panel.app().session.tool_id(), "ellipse");
        assert_eq!(panel.app().session.tool_options(), before, "retired Radius events cannot edit the replacement tool");
        assert_eq!(panel.app().session.active().unwrap().doc, document);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
    }

    #[test]
    fn a_canceled_corner_edit_restores_a_scalar_changed_only_by_rollback() {
        let mut app = application();
        app.run("tool.select", json!({"tool": "box3d"})).unwrap();
        app.run("tool.setOption", json!({"values": {"shape": "rectangle", "cornerSymmetry": false}})).unwrap();
        app.run("tool.setOption", json!({"key": "cornerRadii", "value": [7.25, 8.25, 9.25, 10.25]})).unwrap();
        app.run("tool.setOption", json!({"key": "cornerRadius", "value": 4.125})).unwrap();
        let before = app.session.tool_options();
        let document = app.session.active().unwrap().doc.clone();
        let undo = app.session.active().unwrap().history.undo.len();
        let mut panel = Panel::new(app, window);
        panel.room(vec2(2200.0, 1000.0));
        panel.frame();
        panel.click_role("TL", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text(&crate::tests::regional_text("4.125"));
        panel.frame();
        let proposed = panel.app().session.tool_options();
        assert_ne!(proposed["cornerRadii"], before["cornerRadii"]);
        assert_eq!(proposed["cornerRadius"], before["cornerRadius"], "the edit leaves the hidden scalar unchanged");
        panel.key(Key::Escape, Modifiers::NONE);
        panel.frame();
        assert_eq!(panel.app().session.tool_options(), before, "rollback must restore the scalar even when only restoring the array would change it");
        assert_eq!(panel.app().session.active().unwrap().doc, document);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
    }

    #[test]
    fn canceled_individual_corner_scrubs_preserve_the_distinct_hidden_scalar_radius() {
        for label in ["TL", "TR"] {
            for cancel in [false, true] {
                let mut app = application();
                app.run("tool.select", json!({"tool": "box3d"})).unwrap();
                app.run("tool.setOption", json!({"values": {"shape": "rectangle", "cornerSymmetry": false}})).unwrap();
                app.run("tool.setOption", json!({"key": "cornerRadii", "value": [7.25, 8.25, 9.25, 10.25]})).unwrap();
                app.run("tool.setOption", json!({"key": "cornerRadius", "value": 4.125})).unwrap();
                let before = app.session.tool_options();
                assert_eq!(before["cornerRadius"], json!(4.125));
                assert_eq!(before["cornerRadii"], json!([7.25, 8.25, 9.25, 10.25]));
                let document = app.session.active().unwrap().doc.clone();
                let undo = app.session.active().unwrap().history.undo.len();
                let mut panel = Panel::new(app, window);
                panel.room(vec2(2200.0, 1000.0));
                panel.frame();
                panel.frame();
                panel.drag_hold_role(label, Role::LABEL, vec2(12.0, 0.0));
                let proposed = panel.app().session.tool_options();
                assert_ne!(proposed["cornerRadii"], before["cornerRadii"]);
                assert_ne!(proposed["cornerRadius"], before["cornerRadius"], "the array setter also changes the hidden scalar");
                if cancel {
                    panel.key(Key::Escape, Modifiers::NONE);
                    assert_eq!(panel.app().session.tool_options(), before, "both the array and its distinct scalar restore before release");
                }
                panel.release();
                assert_eq!(panel.app().session.tool_options(), if cancel { before } else { proposed });
                assert_eq!(panel.app().session.active().unwrap().doc, document);
                assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
            }
        }
    }

    fn spoke(panel: &Panel, node: vectorcraft_doc::NodeId) -> Option<f64> {
        let app = panel.app();
        let shape = CustomShape::read(app.session.active().unwrap().doc.node(node).unwrap());
        let Some(CustomShape::Polygon { spoke_ratio, .. }) = shape else { panic!("the fixture is a polygon or star") };
        spoke_ratio
    }

    /// A selected star switched to Polygon and back to Star on the Control bar keeps its ratio, and
    /// Reset keeps it too, while the tool's own Ratio setting stays as it was.
    #[test]
    fn a_star_keeps_its_ratio_through_polygon_and_reset() {
        let mut app = application();
        let node =
            app.run("shape.star", json!({"cx": 200, "cy": 200, "radius1": 100, "radius2": 38.2, "points": 5})).unwrap()["id"].as_u64().unwrap();
        let node = vectorcraft_doc::NodeId(node);
        app.run("tool.select", json!({"tool": "star"})).unwrap();
        app.run("tool.setOption", json!({"key": "starRatio", "value": 0.5})).unwrap();
        app.run("select.set", json!({"ids": [node.0]})).unwrap();
        let mut panel = Panel::new(app, window);
        panel.room(vec2(2200.0, 1000.0));
        panel.frame();
        panel.frame();
        panel.click_role("Polygon", Role::RADIO_BUTTON);
        panel.frame();
        assert_eq!(spoke(&panel, node), None, "the star is a polygon");
        panel.click_role("Star", Role::RADIO_BUTTON);
        panel.frame();
        let back = spoke(&panel, node).unwrap();
        assert!((back - 0.382).abs() < 1e-9, "the star takes its own ratio back, not the tool's 0.5: {back}");

        panel.app().run("addon.shapes.configure", json!({"ids": [node.0], "rounded": 0.4})).unwrap();
        panel.frame();
        panel.click("Reset");
        panel.frame();
        let after = spoke(&panel, node).unwrap();
        assert!((after - 0.382).abs() < 1e-9, "Reset keeps the ratio: {after}");
        let Some(CustomShape::Polygon { rounded, .. }) = CustomShape::read(panel.app().session.active().unwrap().doc.node(node).unwrap()) else {
            panic!("a star")
        };
        assert_eq!(rounded, 0.0, "Reset clears Round");
        assert_eq!(panel.app().session.tool_options()["starRatio"], json!(0.5));

        // With a plain polygon selected first, the former star still takes its own ratio back.
        let plain = panel.app().run("addon.shapes.polygon", json!({"cx": 450, "cy": 200, "radius": 60, "sides": 5})).unwrap()["id"].as_u64().unwrap();
        panel.app().run("addon.shapes.configure", json!({"ids": [node.0], "isStar": false})).unwrap();
        panel.app().run("select.set", json!({"ids": [plain, node.0]})).unwrap();
        panel.frame();
        panel.frame();
        panel.click_role("Star", Role::RADIO_BUTTON);
        panel.frame();
        let back = spoke(&panel, node).unwrap();
        assert!((back - 0.382).abs() < 1e-9, "the former star's own ratio: {back}");
        assert_eq!(spoke(&panel, vectorcraft_doc::NodeId(plain)), Some(0.5), "the plain polygon is a star with the default ratio");
    }
}
