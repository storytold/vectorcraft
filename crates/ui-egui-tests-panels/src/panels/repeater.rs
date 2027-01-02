use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::repeater::MIN_FIXED_SEGMENT_GAP;
use vectorcraft_ui_egui::{VectorcraftApp, testing::steps::panels::repeater::selected};

pub(crate) use vectorcraft_ui_egui::panels::repeater::*;

mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use vectorcraft_doc::{NodeId, NodeKind};
    use vectorcraft_engine::Session;

    include!("../../../ui-egui/src/tests/support/panels/repeater/tests.rs");

    /// A value typed for a Repeater and not entered is dropped when another document shows a Repeater with the same id.
    #[test]
    fn an_unfinished_value_does_not_reach_a_repeater_of_another_document() {
        use egui::{Key, Modifiers};
        let mut panel = panel();
        let first = option(&panel, "id");
        for (command, params) in [
            ("file.new", json!({"width": 200, "height": 200})),
            ("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})),
            ("shape.rectangle", json!({"x": 150, "y": 0, "width": 20, "height": 10})),
            ("select.all", json!({})),
            ("object.repeater.make", json!({})),
        ] {
            panel.app().run(command, params).unwrap();
        }
        assert_eq!(option(&panel, "id"), first, "both documents' Repeaters have the same id");
        panel.click_role("Space X", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("40");
        panel.app().run("document.activate", json!({"index": 0})).unwrap();
        let before = option(&panel, "spaceX");
        panel.frame();
        panel.key(Key::Enter, Modifiers::NONE);
        panel.frame();
        assert_ne!(before, json!(40.0));
        assert_eq!(option(&panel, "spaceX"), before, "the first document's Repeater keeps its spacing");
    }

    /// Undo and Make give another Repeater the same id, and it does not get a value typed for the one before.
    #[test]
    fn an_unfinished_value_does_not_reach_a_repeater_that_reuses_the_id() {
        use egui::{Key, Modifiers};
        let mut panel = panel();
        let (id, before) = (option(&panel, "id"), option(&panel, "spaceX"));
        panel.click_role("Space X", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("40+");
        panel.app().run("edit.undo", json!({})).unwrap();
        assert!(selected(&mut panel.app()).is_none(), "the typing is no undo step, so Undo takes Make back");
        panel.app().run("select.all", json!({})).unwrap();
        panel.app().run("object.repeater.make", json!({})).unwrap();
        assert_eq!(option(&panel, "id"), id, "the new Repeater has the id of the one undone");
        panel.frame();
        panel.type_text("2");
        panel.key(Key::Enter, Modifiers::NONE);
        panel.frame();
        assert_eq!(option(&panel, "spaceX"), before, "the new Repeater keeps its spacing");
    }

    #[test]
    fn ring_spacing_edits_only_the_shape_options() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({"geometry":"shapes","shapeOptions":{"rings":2}})).unwrap();
        panel.frame();
        let spacing = option(&panel, "shapeOptions")["ringSpacing"].clone();
        let path = option(&panel, "pathOptions");
        panel.type_into("Ring Spacing", "18");
        assert_eq!(option(&panel, "shapeOptions")["ringSpacing"], 18.0);
        assert_eq!(option(&panel, "shapeOptions")["rings"], 2);
        assert_eq!(option(&panel, "pathOptions"), path);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(option(&panel, "shapeOptions")["ringSpacing"], spacing);
    }

    #[test]
    fn repeater_review_linked_edit_targets_only_the_displayed_repeater() {
        let mut panel = panel();
        let first = selected(&mut panel.app()).unwrap()["id"].as_u64().unwrap();
        panel.app().run("edit.duplicate", json!({"dx":200})).unwrap();
        let second = selected(&mut panel.app()).unwrap()["id"].as_u64().unwrap();
        panel.app().run("object.repeater.options", json!({"extentW":10,"extentH":20})).unwrap();
        panel.app().run("select.all", json!({})).unwrap();
        let displayed = selected(&mut panel.app()).unwrap()["id"].as_u64().unwrap();
        let other = if displayed == first { second } else { first };
        panel.app().session.prefs.constrain_proportions = true;
        let before = panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(other)).unwrap().clone();
        panel.frame();
        panel.type_into("Extent W", "30");
        assert_eq!(panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(other)).unwrap(), &before);
        assert_eq!(option(&panel, "extentW"), json!(30.0));
    }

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

    #[test]
    fn a_field_sets_the_selected_repeaters_option_as_one_undo_step() {
        let mut panel = panel();
        panel.frame();
        panel.type_into("Space X", "4");
        assert_eq!(option(&panel, "spaceX"), json!(4.0));
        panel.type_into("Shift X", "50");
        assert_eq!(option(&panel, "shiftX"), json!(50.0));
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(option(&panel, "shiftX"), json!(0.0), "one step undoes the shift alone");
        assert_eq!(option(&panel, "spaceX"), json!(4.0));
    }

    #[test]
    fn the_hex_grid_sets_the_spacing_until_a_space_is_edited() {
        let mut panel = panel();
        panel.frame();
        assert!(!panel.shows("Gap"));
        panel.click("Hex Grid");
        panel.click("Automatic");
        assert_eq!(option(&panel, "hexGrid"), json!("auto"));
        // The source is wider than it is tall, so its hexagons line up in columns.
        assert_eq!((option(&panel, "shiftX"), option(&panel, "shiftY")), (json!(0.0), json!(50.0)));
        panel.type_into("Gap", "2");
        assert_eq!((option(&panel, "hexGap"), option(&panel, "spaceY")), (json!(2.0), json!(2.0)));
        // One extent alone keeps the source's proportions.
        panel.app().session.prefs.constrain_proportions = false;
        panel.type_into("Extent W", "40");
        assert_eq!((option(&panel, "extentW"), option(&panel, "extentH")), (json!(40.0), json!(20.0)));
        assert_eq!(option(&panel, "hexGrid"), json!("auto"));
        panel.type_into("Space X", "4");
        assert_eq!((option(&panel, "hexGrid"), option(&panel, "spaceX")), (json!("none"), json!(4.0)));
        assert_eq!(option(&panel, "shiftY"), json!(50.0), "the rest of the spacing stays");
        assert!(!panel.shows("Gap"));
    }

    /// Match Shape Angle turns the grid to the hexagon it repeats, until a Rotation is typed.
    #[test]
    fn the_hex_grid_can_match_the_angle_of_its_hexagon() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        app.run("shape.polygon", json!({"cx": 150, "cy": 50, "radius": 10, "rotation": 15})).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run("object.repeater.make", json!({})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.frame();
        panel.click("Hex Grid");
        panel.click("Match Shape Angle");
        assert_eq!((option(&panel, "hexGrid"), option(&panel, "angle")), (json!("matchShape"), json!(45.0)));
        panel.type_into("Rotation", "20");
        assert_eq!((option(&panel, "hexGrid"), option(&panel, "angle")), (json!("auto"), json!(20.0)));
    }

    /// Artwork edited after the hex grid was set has other proportions than the cell, and the typed extent holds.
    #[test]
    fn a_linked_extent_in_a_hex_grid_keeps_the_typed_length() {
        let mut panel = panel();
        {
            let mut app = panel.app();
            app.session.prefs.constrain_proportions = true;
            app.run("object.repeater.options", json!({ "hexGrid": "auto" })).unwrap();
            let id = NodeId(selected(&mut app).unwrap()["id"].as_u64().unwrap());
            let tall = app.run("shape.rectangle", json!({"x": 150, "y": 50, "width": 10, "height": 20})).unwrap();
            let tall = NodeId(tall["id"].as_u64().unwrap());
            let kind = app.session.active().unwrap().doc.node(tall).unwrap().kind.clone();
            app.session
                .edit("Edit Artwork", |doc, _| {
                    let NodeKind::Repeat(spec) = &mut doc.node_mut(id).unwrap().kind else { panic!("a Repeater") };
                    std::sync::Arc::make_mut(&mut spec.source[0]).kind = kind;
                    Ok(())
                })
                .unwrap();
            app.run("select.set", json!({ "ids": [id.0] })).unwrap();
        }
        panel.frame();
        panel.type_into("Extent W", "40");
        assert_eq!((option(&panel, "extentW"), option(&panel, "extentH")), (json!(40.0), json!(80.0)));
    }

    #[test]
    fn linked_extents_keep_a_non_square_sources_proportions_and_undo_together() {
        let mut panel = panel();
        panel.app().session.prefs.constrain_proportions = true;
        let steps = panel.app().session.active().unwrap().history.undo.len();
        panel.frame();
        let w = option(&panel, "extentW").as_f64().unwrap();
        let h = option(&panel, "extentH").as_f64().unwrap();
        panel.type_into("Extent W", "40");
        let new_w = option(&panel, "extentW").as_f64().unwrap();
        let new_h = option(&panel, "extentH").as_f64().unwrap();
        assert!(new_w > w && new_h > h);
        assert!((new_h / new_w - h / w).abs() < 1e-9);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps + 1);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(option(&panel, "extentW"), json!(w));
        assert_eq!(option(&panel, "extentH"), json!(h));
    }

    #[test]
    fn the_flip_buttons_and_check_boxes_toggle_their_options() {
        let mut panel = panel();
        panel.frame();
        panel.click("Flip Alternate Columns Vertically");
        assert_eq!(option(&panel, "flipColumnsVertical"), json!(true));
        assert_eq!(option(&panel, "flipRowsHorizontal"), json!(false));
        panel.click("Clipped Content");
        assert_eq!(option(&panel, "clipped"), json!(false));
    }

    /// The row flip description names grid rows even when Shift Y staggers the copies.
    #[test]
    fn the_row_flip_description_names_grid_rows_when_shift_y_staggers_copies() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({ "shiftY": 50 })).unwrap();
        panel.frame();
        assert_eq!(panel.description("Flip Alternate Rows Horizontally").as_deref(), Some("Mirror every other grid row left to right"));
    }

    /// Rotating a Repeater can leave its Rotation a rounding residual away from a quarter turn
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

    /// The layout turns the grid by a whole number of quarter turns exactly, however large the angle
    /// is, so the flip description keeps to the page's axes and gives the direction the copies mirror.
    #[test]
    fn a_huge_multiple_of_a_quarter_turn_keeps_the_flip_descriptions_on_the_page_axes() {
        for (angle, expected) in [
            (90.0 * 2f64.powi(54), "Mirror every other grid row left to right"),
            (90.0 * (2f64.powi(40) + 1.0), "Mirror every other grid row top to bottom"),
        ] {
            let mut panel = panel();
            panel.app().run("object.repeater.options", json!({ "angle": angle })).unwrap();
            panel.frame();
            panel.click("Flip Alternate Rows Horizontally");
            let (_, left_right, tilted) = page_flip(&panel);
            assert!(!tilted, "the layout keeps the grid on the page's axes at {angle}°");
            assert_eq!(left_right, expected.ends_with("left to right"), "the direction the copies mirror at {angle}°");
            panel.frame();
            assert_eq!(panel.description("Flip Alternate Rows Horizontally").as_deref(), Some(expected), "at {angle}°");
        }
    }

    /// A huge angle that is no multiple of 90 degrees turns the grid off the page's axes. The flip
    /// description then says "tilted with the grid".
    #[test]
    fn a_huge_angle_that_turns_the_grid_off_the_page_axes_is_described_as_tilted() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({ "angle": (90.0 * 2f64.powi(54)).next_up() })).unwrap();
        panel.frame();
        panel.click("Flip Alternate Rows Horizontally");
        let (_, left_right, tilted) = page_flip(&panel);
        assert!(tilted, "the layout turns the grid off the page's axes");
        panel.frame();
        let expected = if left_right {
            "Mirror every other grid row left to right, tilted with the grid"
        } else {
            "Mirror every other grid row top to bottom, tilted with the grid"
        };
        assert_eq!(panel.description("Flip Alternate Rows Horizontally").as_deref(), Some(expected));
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
    /// The tooltip follows the grid's Rotation.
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

    #[test]
    fn geometry_select_shows_properties_of_the_selected_path_layout() {
        let mut panel = panel();
        panel.frame();
        panel.click("Geometry");
        panel.click("Offset Path");
        assert_eq!(option(&panel, "geometry"), json!("offsetPath"));
        panel.type_into("Spacing", "8");
        assert_eq!(option(&panel, "pathOptions")["spacing"], json!(8.0));
        panel.click("Rotate by Path");
        assert_eq!(option(&panel, "pathOptions")["rotateByPath"], json!(true));
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(option(&panel, "geometry"), json!("offsetPath"));
        assert_eq!(option(&panel, "pathOptions")["rotateByPath"], json!(false));
    }

    #[test]
    fn fixed_segment_gap_raises_a_zero_gap_in_the_same_undo_step() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({"geometry": "waves", "pathOptions": {"gap": 0}})).unwrap();
        let steps = panel.app().session.active().unwrap().history.undo.len();
        panel.frame();
        panel.click("Fixed Segment Gap");
        let path = option(&panel, "pathOptions");
        assert_eq!((path["fixedSegmentGap"].clone(), path["gap"].clone()), (json!(true), json!(MIN_FIXED_SEGMENT_GAP)));
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps + 1);
        panel.app().run("edit.undo", json!({})).unwrap();
        let path = option(&panel, "pathOptions");
        assert_eq!((path["fixedSegmentGap"].clone(), path["gap"].clone()), (json!(false), json!(0.0)));

        // A positive gap stays as it is.
        panel.app().run("object.repeater.options", json!({"pathOptions": {"gap": 7}})).unwrap();
        panel.frame();
        panel.click("Fixed Segment Gap");
        let path = option(&panel, "pathOptions");
        assert_eq!((path["fixedSegmentGap"].clone(), path["gap"].clone()), (json!(true), json!(7.0)));
    }

    #[test]
    fn automatic_segments_raise_a_zero_fixed_segment_gap() {
        let mut panel = panel();
        let fixed = json!({"geometry": "waves", "pathOptions": {"fixedSegments": 4, "fixedSegmentGap": true, "gap": 0}});
        panel.app().run("object.repeater.options", fixed).unwrap();
        let steps = panel.app().session.active().unwrap().history.undo.len();
        panel.frame();
        panel.type_into("Fixed Segments (0 = Auto)", "0");
        let path = option(&panel, "pathOptions");
        assert_eq!((path["fixedSegments"].clone(), path["gap"].clone()), (json!(0), json!(MIN_FIXED_SEGMENT_GAP)));
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps + 1);
    }

    #[test]
    fn a_radial_fixed_segment_gap_keeps_a_zero_path_gap() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({"geometry": "concentric", "pathOptions": {"gap": 0}})).unwrap();
        panel.frame();
        panel.click("Fixed Segment Gap");
        let path = option(&panel, "pathOptions");
        assert_eq!((path["fixedSegmentGap"].clone(), path["gap"].clone()), (json!(true), json!(0.0)));
    }

    #[test]
    fn switching_to_waves_raises_a_zero_gap_left_by_a_radial_fixed_gap() {
        let mut panel = panel();
        let radial = json!({"geometry": "concentric", "pathOptions": {"gap": 0, "fixedSegmentGap": true}});
        panel.app().run("object.repeater.options", radial).unwrap();
        let steps = panel.app().session.active().unwrap().history.undo.len();
        panel.frame();
        panel.click("Geometry");
        panel.click("Waves");
        assert_eq!(option(&panel, "geometry"), json!("waves"));
        assert_eq!(option(&panel, "pathOptions")["gap"], json!(MIN_FIXED_SEGMENT_GAP));
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps + 1);
    }

    #[test]
    fn the_backdrop_pickers_and_fields_edit_the_repeaters_options() {
        let mut panel = panel();
        panel.frame();
        panel.click("Scaling");
        panel.click("Backdrop Content");
        assert_eq!(option(&panel, "scaling"), json!("backdropContent"));
        panel.type_into("Minimum Scale", "32");
        assert_eq!(option(&panel, "scaleMin"), json!(32.0));
        panel.click("Rotate by Tone");
        panel.type_into("Tone Rotation", "90");
        assert_eq!(option(&panel, "toneRotation"), json!(90.0));
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(option(&panel, "toneRotation"), json!(45.0));
        assert_eq!(option(&panel, "rotateByTone"), json!(true));
    }

    /// An option that another option of the same geometry turns off keeps its row, dimmed: turning it on or off moves
    /// no control of the panel (#13885).
    #[test]
    fn turning_an_option_on_keeps_every_row_in_place() {
        let field = Role::SPIN_BUTTON;
        let check = Role::CHECK_BOX;
        for (start, change, off_before, off_after, off_stays) in [
            (json!({}), json!({"rotateByTone": true}), vec![("Tone Rotation", field)], vec![], vec![]),
            (json!({}), json!({"scaling": "backdropContent"}), vec![("Minimum Scale", field), ("Maximum Scale", field)], vec![], vec![]),
            (
                json!({"geometry": "offsetPath"}),
                json!({"pathOptions": {"mode": "nodes"}}),
                vec![],
                vec![("Shift", field), ("Spacing", field), ("Fixed Count (0 = Auto)", field)],
                vec![],
            ),
            (json!({"geometry": "offsetPath"}), json!({"pathOptions": {"fixedCount": 5}}), vec![], vec![("Spacing", field)], vec![]),
            (json!({"geometry": "offsetPath"}), json!({"pathOptions": {"fixedStripes": 5}}), vec![], vec![("Gap", field)], vec![]),
            (json!({"geometry": "waves"}), json!({"pathOptions": {"fixedSegments": 5}}), vec![], vec![("Gap", field)], vec![]),
            (
                json!({"geometry": "waves", "pathOptions": {"fixedSegments": 5}}),
                json!({"pathOptions": {"fixedSegments": 0}}),
                vec![("Gap", field)],
                vec![],
                vec![],
            ),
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
    fn sunflower_uses_spacing_and_fixed_count_with_path_nodes_mode() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({"geometry": "sunflower", "pathOptions": {"mode": "nodes", "fixedCount": 0}})).unwrap();
        panel.frame();
        assert_eq!(option(&panel, "pathOptions")["mode"], json!("nodes"));
        assert!(panel.enabled_role("Spacing", Role::SPIN_BUTTON));
        assert!(panel.enabled_role("Fixed Count (0 = Auto)", Role::SPIN_BUTTON));
    }

    /// A dimmed option takes no edit and records no undo step, and says which option turns it on.
    #[test]
    fn a_dimmed_option_takes_no_edit_and_names_the_option_that_turns_it_on() {
        let mut panel = panel();
        panel.frame();
        let steps = panel.app().session.active().unwrap().history.undo.len();
        let before = option(&panel, "toneRotation");
        panel.type_into("Tone Rotation", "90");
        assert_eq!(option(&panel, "toneRotation"), before);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps);

        // Typing hides the tooltip of the control it goes to until the pointer comes back to the control.
        let at = panel.rect_role("Tone Rotation", Role::SPIN_BUTTON).center();
        let away = panel.rect_role("Rotate by Tone", Role::CHECK_BOX).center();
        panel.frame_with(vec![egui::Event::PointerMoved(away)]);
        panel.frame_with(vec![egui::Event::PointerMoved(at)]);
        panel.advance(2.0);
        panel.frame();
        panel.frame();
        let shown: Vec<String> = panel.texts().into_iter().map(|(text, _)| text).collect();
        assert!(shown.iter().any(|text| text.contains("Turn on Rotate by Tone")), "{shown:?}");
    }

    #[test]
    fn copy_rotation_is_offered_in_every_layout() {
        let mut panel = panel();
        panel.frame();
        let steps = panel.app().session.active().unwrap().history.undo.len();
        panel.type_into("Copy Rotation", "30");
        assert_eq!(option(&panel, "copyRotation"), json!(30.0));
        assert_eq!(option(&panel, "angle"), json!(0.0), "the grid's angle stays as it was");
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps + 1);
        panel.app().run("object.repeater.options", json!({"geometry": "alongPath"})).unwrap();
        panel.frame();
        panel.type_into("Copy Rotation", "-15");
        assert_eq!(option(&panel, "copyRotation"), json!(-15.0));
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(option(&panel, "copyRotation"), json!(30.0));
        panel.app().run("object.repeater.options", json!({"geometry": "recursion"})).unwrap();
        panel.frame();
        panel.type_into("Copy Rotation", "45");
        assert_eq!(option(&panel, "copyRotation"), json!(45.0));
    }

    include!("../../../ui-egui/src/tests/support/panels/repeater/sources.rs");

    /// Selecting a source turns on the buttons that act on it and moves no control of the panel (#13886).
    #[test]
    fn selecting_a_source_keeps_the_panel_in_place() {
        let mut panel = sources_panel();
        let controls = ["Add Symbol", "Move Later", "Randomize Sources", "Release"].map(|name| (name, Role::BUTTON));
        let before = rects(&mut panel, &controls);
        assert_eq!(source_buttons(&panel), [false; 4], "no source is selected");
        panel.click("First");
        assert_eq!(rects(&mut panel, &controls), before);
        assert_eq!(source_buttons(&panel), [false, true, false, true], "no symbol is chosen, and the first source is selected");
        panel.click_role("Move Later", Role::BUTTON);
        assert_eq!(rects(&mut panel, &controls), before);
        assert_eq!(source_buttons(&panel), [false, true, true, false], "the source is the last one now");
    }

    /// Selection sets the option, and Randomize Sources stays, dimmed until Selection is Random Sources.
    #[test]
    fn the_seed_button_is_dimmed_until_the_sources_are_random() {
        let mut panel = sources_panel();
        let seed = |panel: &Panel| option(panel, "sourceSeed").as_u64().unwrap();
        let (undo, start) = (steps(&panel), seed(&panel));
        panel.click_role("Randomize Sources", Role::BUTTON);
        assert_eq!((steps(&panel), seed(&panel)), (undo, start), "a dimmed button changes nothing");
        panel.click("Selection");
        panel.click("Random Sources");
        assert_eq!(option(&panel, "sourceSelection"), json!("random"));
        panel.frame();
        panel.click_role("Randomize Sources", Role::BUTTON);
        assert_eq!(seed(&panel), start + 1);
        assert_eq!(steps(&panel), undo + 2);
    }

    /// A scatter layout has Minimum Separation in the panel.
    #[test]
    fn minimum_separation_is_set_in_the_panel() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({"geometry": "halton"})).unwrap();
        panel.frame();
        panel.frame();
        panel.type_into("Minimum Separation", "5");
        assert_eq!(option(&panel, "scatterOptions")["minimumSeparation"], json!(5.0));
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

    #[test]
    fn with_no_repeater_selected_make_builds_one_from_the_selection() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 10, "height": 10})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.frame();
        assert!(!panel.enabled("Make"), "one object selected");
        panel.app().run("select.all", json!({})).unwrap();
        panel.frame();
        panel.click("Make");
        let mut app = panel.app();
        assert!(selected(&mut app).is_some());
    }
}
