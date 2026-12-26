use egui::Ui;
use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::panels::repeater::*;

mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use vectorcraft_engine::Session;

    include!("../../../ui-egui/src/tests/support/panels/repeater/tests.rs");

    /// With no document open, all the footer buttons are dimmed and their tooltips give the no-document reason.
    #[test]
    fn the_footer_buttons_give_the_no_document_reason() {
        let app = VectorcraftApp::new(Session::new(), Default::default());
        let mut panel = Panel::new(app, show);
        assert_eq!(footer(&panel), [false; 5]);
        for name in ["Make", "Release"] {
            let shown = tip(&mut panel, name);
            assert!(shown.contains("no document open"), "{shown}");
        }
    }

    /// Make is dimmed while the only shape to repeat has no size, a line whose ends meet, as Make Repeater refuses it
    /// though the path to fill is valid.
    #[test]
    fn make_is_dimmed_for_zero_size_source_art() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        app.run("shape.line", json!({"x1": 150, "y1": 10, "x2": 150, "y2": 10})).unwrap();
        app.run("select.all", json!({})).unwrap();
        let panel = Panel::new(app, show);
        assert!(!panel.enabled("Make"), "Make is dimmed for zero-size source art");
        assert!(panel.app().run("object.repeater.make", json!({})).is_err(), "Make Repeater refuses the selection");
    }

    /// The row flip description names grid rows even when Shift Y staggers the copies.
    #[test]
    fn the_row_flip_description_names_grid_rows_when_shift_y_staggers_copies() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({ "shiftY": 50 })).unwrap();
        panel.frame();
        assert_eq!(panel.description("Flip Alternate Rows Horizontally").as_deref(), Some("Mirror every other grid row left to right"));
    }

    /// Rotating a Repeater can leave its Angle a rounding residual away from a quarter turn
    /// (`RepeaterGrid::transform` measures the angle again with `atan2`). Such an angle keeps the
    /// flip descriptions on the page's axes.
    #[test]
    fn a_rounding_residual_in_the_angle_keeps_the_flip_descriptions_on_the_page_axes() {
        let mut panel = panel();
        for angle in [-1.4e-14, 180.0 - 3e-14] {
            panel.app().run("object.repeater.options", json!({ "angle": angle })).unwrap();
            panel.frame();
            assert_eq!(
                panel.description("Flip Alternate Rows Horizontally").as_deref(),
                Some("Mirror every other grid row left to right"),
                "at {angle}°"
            );
        }
    }

    /// A flip description explains how mirrors combine when another flip button is on.
    #[test]
    fn the_flip_descriptions_say_how_mirrors_combine() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({ "flipColumnsHorizontal": true })).unwrap();
        panel.frame();
        assert_eq!(
            panel.description("Flip Alternate Rows Horizontally").as_deref(),
            Some(
                "Mirror every other grid row left to right\n\
                 Where two flips mirror the same copy, two mirrors the same way cancel, and a mirror each way turns it halfway around."
            )
        );
        assert_eq!(panel.description("Flip Alternate Columns Horizontally").as_deref(), Some("Mirror every other grid column left to right"));

        panel.app().run("object.repeater.options", json!({ "flipColumnsHorizontal": false })).unwrap();
        panel.frame();
        assert_eq!(panel.description("Flip Alternate Rows Horizontally").as_deref(), Some("Mirror every other grid row left to right"));
    }

    /// With Rotate by Tone on and a Tone Rotation other than 0, the copies turn after their flips by an
    /// angle set by the darkness of the backdrop under each one, so the flip descriptions add a
    /// sentence that says so. A Tone Rotation of 0, or Rotate by Tone off, leaves the descriptions as
    /// they are.
    #[test]
    fn the_flip_descriptions_say_when_rotate_by_tone_turns_the_copies() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({ "rotateByTone": true, "toneRotation": 45 })).unwrap();
        panel.frame();
        assert_eq!(
            panel.description("Flip Alternate Rows Horizontally").as_deref(),
            Some(
                "Mirror every other grid row left to right\n\
                 Rotate by Tone then turns each copy by an angle set by the darkness of the backdrop under it."
            )
        );

        panel.app().run("object.repeater.options", json!({ "toneRotation": 0 })).unwrap();
        panel.frame();
        assert_eq!(panel.description("Flip Alternate Rows Horizontally").as_deref(), Some("Mirror every other grid row left to right"));

        panel.app().run("object.repeater.options", json!({ "rotateByTone": false, "toneRotation": 45 })).unwrap();
        panel.frame();
        assert_eq!(panel.description("Flip Alternate Rows Horizontally").as_deref(), Some("Mirror every other grid row left to right"));
    }

    /// With Distorted on, any visible object-level geometry effects of the boundary apply to the
    /// copies after their flips, so the flip descriptions add a sentence that says so, after the
    /// Rotate by Tone sentence when there is one. Turning Distorted off removes the sentence.
    #[test]
    fn the_flip_descriptions_say_when_distorted_applies_boundary_effects() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({ "distorted": true })).unwrap();
        panel.frame();
        assert_eq!(
            panel.description("Flip Alternate Rows Horizontally").as_deref(),
            Some(
                "Mirror every other grid row left to right\n\
                 Distorted then applies any visible object-level geometry effects of the boundary to the copies as a group."
            )
        );

        panel.app().run("object.repeater.options", json!({ "rotateByTone": true, "toneRotation": 45 })).unwrap();
        panel.frame();
        assert_eq!(
            panel.description("Flip Alternate Rows Horizontally").as_deref(),
            Some(
                "Mirror every other grid row left to right\n\
                 Rotate by Tone then turns each copy by an angle set by the darkness of the backdrop under it.\n\
                 Distorted then applies any visible object-level geometry effects of the boundary to the copies as a group."
            )
        );

        panel.app().run("object.repeater.options", json!({ "distorted": false, "rotateByTone": false })).unwrap();
        panel.frame();
        assert_eq!(panel.description("Flip Alternate Rows Horizontally").as_deref(), Some("Mirror every other grid row left to right"));
    }

    /// A rest on a flip button shows a tooltip that names the button and says which way it mirrors.
    /// The tooltip follows the grid's Angle.
    #[test]
    fn a_flip_buttons_tooltip_names_it_and_says_which_way_it_mirrors() {
        let mut panel = panel();
        panel.frame();
        let painted = |panel: &Panel, text: &str| panel.texts().iter().any(|(shown, _)| shown.contains(text));
        for (label, direction) in [
            ("Flip Alternate Rows Horizontally", "Mirror every other grid row left to right"),
            ("Flip Alternate Rows Vertically", "Mirror every other grid row top to bottom"),
            ("Flip Alternate Columns Horizontally", "Mirror every other grid column left to right"),
            ("Flip Alternate Columns Vertically", "Mirror every other grid column top to bottom"),
        ] {
            assert!(!painted(&panel, direction), "{label}: no tooltip says {direction} before the rest");
            panel.hover(label);
            panel.advance(2.0);
            panel.frame();
            panel.frame();
            assert!(painted(&panel, label) && painted(&panel, direction), "{label}: the tooltip names it and says {direction}");
        }

        panel.app().run("object.repeater.options", json!({ "angle": 90.0 })).unwrap();
        panel.frame();
        let label = "Flip Alternate Rows Horizontally";
        let direction = "Mirror every other grid row top to bottom";
        assert!(!painted(&panel, direction), "{label}: no tooltip says {direction} before the rest");
        panel.hover(label);
        panel.advance(2.0);
        panel.frame();
        panel.frame();
        assert!(painted(&panel, label) && painted(&panel, direction), "{label}: the tooltip names it and says {direction}");
    }

    /// An option that another option of the same geometry turns off keeps its row, dimmed: turning it on or off moves
    /// no control of the panel (#13885).
    #[test]
    fn turning_an_option_on_keeps_every_row_in_place() {
        let field = Role::SPIN_BUTTON;
        let check = Role::CHECK_BOX;
        for (start, change, off_before, off_after, off_stays) in [
            (json!({}), json!({"rotateByTone": true}), vec![("Tone Rotation", field)], vec![], vec![]),
            (json!({}), json!({"scaling": "backdropContent"}), vec![("Scale Min", field), ("Scale Max", field)], vec![], vec![]),
            (
                json!({"geometry": "offsetPath"}),
                json!({"pathOptions": {"mode": "nodes"}}),
                vec![],
                vec![("Shift", field), ("Spacing", field), ("Fixed Count (0 = Auto)", field)],
                vec![],
            ),
            (json!({"geometry": "offsetPath"}), json!({"pathOptions": {"fixedCount": 5}}), vec![], vec![("Spacing", field)], vec![]),
            (
                json!({"geometry": "alongPath"}),
                json!({"pathOptions": {"shape": "ellipse"}}),
                vec![("Scaled Path", check), ("Proportional Scaling", check), ("Rotation", field)],
                vec![],
                vec![],
            ),
            (
                json!({"geometry": "alongPath", "pathOptions": {"shape": "default"}}),
                json!({"pathOptions": {"shape": "line"}}),
                vec![("Scaled Path", check), ("Rotation", field)],
                vec![],
                vec![("Proportional Scaling", check)],
            ),
            (json!({"geometry": "polygonalSpiral"}), json!({"radialOptions": {"sideShape": "curved"}}), vec![("Bending", field)], vec![], vec![]),
        ] {
            let mut panel = panel();
            panel.app().run("object.repeater.options", start).unwrap();
            // Tone Rotation's field starts where the label column ends, and Release is below every row.
            let mut controls = vec![("Clipped Content", check), ("Rotate by Tone", check), ("Tone Rotation", field), ("Release", Role::BUTTON)];
            controls.extend(off_before.iter().chain(&off_after).chain(&off_stays).filter(|(name, _)| *name != "Tone Rotation"));
            let before = rects(&mut panel, &controls);
            let enabled = |panel: &Panel, options: &[(&str, Role)], on: bool| {
                for &(name, role) in options {
                    assert_eq!(panel.enabled_role(name, role), on, "{change}: {name}");
                }
            };
            let try_dimmed = |panel: &mut Panel, options: &[(&str, Role)]| {
                for &(name, role) in options {
                    let info = panel.app().session.execute("object.repeater.info", &json!({})).unwrap();
                    let steps = panel.app().session.active().unwrap().history.undo.len();
                    if role == field {
                        panel.type_into(name, "17");
                    } else {
                        panel.click_role(name, check);
                    }
                    assert_eq!(panel.app().session.execute("object.repeater.info", &json!({})).unwrap(), info, "{change}: {name}");
                    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps, "{change}: {name}");
                }
            };
            enabled(&panel, &off_before, false);
            enabled(&panel, &off_after, true);
            enabled(&panel, &off_stays, false);
            try_dimmed(&mut panel, &off_before);
            try_dimmed(&mut panel, &off_stays);
            panel.app().run("object.repeater.options", change.clone()).unwrap();
            assert_eq!(rects(&mut panel, &controls), before, "{change}: no control moves");
            enabled(&panel, &off_before, true);
            enabled(&panel, &off_after, false);
            enabled(&panel, &off_stays, false);
            try_dimmed(&mut panel, &off_after);
            try_dimmed(&mut panel, &off_stays);
        }
    }

    #[test]
    fn release_gives_the_shapes_and_the_boundary_back() {
        let mut panel = panel();
        panel.frame();
        panel.click("Release");
        let app = panel.app();
        let st = app.session.active().unwrap();
        assert_eq!(st.selection.objects.len(), 2);
        assert!(st.selection.objects.iter().all(|id| matches!(st.doc.node(*id).unwrap().kind, vectorcraft_doc::NodeKind::Path { .. })));
    }
}
