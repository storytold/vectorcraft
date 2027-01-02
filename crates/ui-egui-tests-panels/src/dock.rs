pub(crate) use vectorcraft_ui_egui::testing::steps::dock::panel_body;

pub(crate) mod counts;

pub(crate) mod tests {
    use std::cell::{Cell, RefCell};
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    use egui::Ui;
    use serde_json::json;
    use vectorcraft_engine::Session;

    use super::counts::runs;
    use crate::VectorcraftApp;
    use crate::tests::panel_harness::Panel;

    include!("../../ui-egui/src/tests/support/dock/tests.rs");

    #[test]
    fn perf19562_rejected_commands_replay_color() {
        unchanged_after_rejected_commands("color");
    }

    #[test]
    fn perf19562_rejected_commands_replay_stroke() {
        unchanged_after_rejected_commands("stroke");
    }

    #[test]
    fn perf19562_rejected_commands_replay_layers() {
        unchanged_after_rejected_commands("layers");
    }

    #[test]
    fn perf19562_rejected_commands_replay_doc_info() {
        unchanged_after_rejected_commands("docInfo");
    }

    fn unchanged_idle_body_replays(id: &'static str) {
        let mut panel = panel(id);
        runs_in(&mut panel, 12);
        let shown = panel.values();
        let texts = panel.texts();
        let count = runs_in(&mut panel, 8);
        eprintln!("perf19562 panel={id} idle_frames=8 body_runs={count}");
        assert_eq!(panel.values(), shown);
        assert_eq!(panel.texts(), texts);
        assert_eq!(count, 0, "settled idle {id} contents must replay");
    }

    #[test]
    fn perf19562_idle_align_replays() {
        unchanged_idle_body_replays("align");
    }

    #[test]
    fn perf19562_idle_transform_replays() {
        unchanged_idle_body_replays("transform");
    }

    #[test]
    fn perf19562_idle_properties_replays() {
        unchanged_idle_body_replays("properties");
    }

    #[test]
    fn properties_replays_after_help_toggle_and_refreshes_arranged_quick_actions() {
        let mut panel = panel("properties");
        panel.room(egui::vec2(360.0, 720.0));
        panel.app().ui.quick_actions.insert("path".into(), vec!["object.lock".into()]);
        runs_in(&mut panel, 12);
        assert!(panel.enabled("Lock"));
        assert!(!panel.shows("Offset Path"));

        panel.app().run("window.helpBar", json!({})).unwrap();
        assert_eq!(runs_in(&mut panel, 2), 0);
        assert!(panel.enabled("Lock"));

        panel.app().ui.quick_actions.insert("path".into(), vec!["object.path.offsetPath".into()]);
        assert!(runs_in(&mut panel, 2) > 0);
        assert!(!panel.shows("Lock"));
        assert!(panel.enabled("Offset Path"));
    }

    #[test]
    fn stroke_unit_preference_refreshes_the_displayed_weight() {
        let mut panel = panel("stroke");
        panel.app().run("stroke.set", json!({"weight": 72})).unwrap();
        runs_in(&mut panel, 12);
        assert_eq!(runs_in(&mut panel, 5), 0);
        assert_eq!(panel.value("Weight").as_deref().and_then(leading_number), Some(72.0));
        panel.app().session.prefs.units_stroke = "millimeters".into();
        assert!(runs_in(&mut panel, 2) > 0);
        assert_eq!(panel.value("Weight").as_deref().and_then(leading_number), Some(25.4));
    }

    #[test]
    fn new_art_color_refreshes_without_a_document_or_command() {
        let mut panel = panel("color");
        assert!(panel.app().session.close_document(0));
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 5), 0);
        let values = panel.values();
        panel.app().session.paint.fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(51, 102, 153));
        assert!(runs_in(&mut panel, 2) > 0);
        assert_ne!(panel.values(), values);
        assert!(panel.shows_value_with(|v| v.eq_ignore_ascii_case("336699")));
    }

    #[test]
    fn memoized_properties_consumes_next_frame_flyout_focus() {
        let mut panel = panel("properties");
        runs_in(&mut panel, 12);
        assert_eq!(runs_in(&mut panel, 5), 0);
        assert!(!panel.focused("Rotate"));
        {
            let mut app = panel.app();
            app.run("window.focusSelectionProperties", json!({})).unwrap();
            app.ui.open_panel = Some("properties".into());
        }
        panel.frame();
        assert!(!panel.focused("Rotate"), "the first flyout frame defers focus");
        panel.frame();
        assert!(panel.focused("Rotate"), "the next frame delivers focus");
    }

    /// Frames that change nothing replay the Color panel's body. A fill set by a command run elsewhere runs it again,
    /// and its Hex field shows the new color; so does the fill or stroke brought to the front without a command, as
    /// the Contextual Task Bar does.
    #[test]
    fn idle_frames_replay_the_color_panel() {
        let mut panel = panel("color");
        assert_eq!(runs_in(&mut panel, 10), 0, "idle frames replay the Color panel");
        panel.app().run("paint.setFill", json!({"color": "#336699"})).unwrap();
        assert!(runs_in(&mut panel, 2) > 0, "a new fill runs the Color panel again");
        assert!(panel.shows_value_with(|v| v.eq_ignore_ascii_case("336699")), "and it shows the fill: {:?}", panel.values());
        assert_eq!(runs_in(&mut panel, 10), 0, "the frames after replay it again");
        let active = panel.app().session.fill_active;
        panel.app().session.fill_active = !active;
        assert!(runs_in(&mut panel, 2) > 0, "the other well brought to the front runs the Color panel again");
    }

    /// Frames that change nothing replay the Layers panel's body, and a new object, drawn by a command run elsewhere,
    /// runs it again and adds a row.
    #[test]
    fn idle_frames_replay_the_layers_panel() {
        let mut panel = panel("layers");
        assert_eq!(runs_in(&mut panel, 10), 0, "idle frames replay the Layers panel");
        let rows = panel.texts().len();
        panel.app().run("shape.ellipse", json!({"x": 80, "y": 80, "width": 40, "height": 40})).unwrap();
        assert!(runs_in(&mut panel, 2) > 0, "a new object runs the Layers panel again");
        assert!(panel.texts().len() > rows, "and it shows a row for it");
        // The panel runs while it reveals the new row.
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "once the row is revealed, the frames after replay it again");
    }

    /// The Color Mixer can change display units without changing a paint or running a command.
    #[test]
    fn color_options_changed_in_a_popover_refresh_the_body() {
        let mut panel = panel("color");
        assert_eq!(runs_in(&mut panel, 10), 0, "the Color panel has settled");
        let values = panel.values();
        let percent = panel.app().ui.color_panel.rgb_percent;
        panel.app().ui.color_panel.rgb_percent = !percent;
        assert!(runs_in(&mut panel, 2) > 0, "shared Color Mixer settings run the body again");
        assert_ne!(panel.values(), values, "the RGB fields show the new units");
        assert_eq!(runs_in(&mut panel, 10), 0, "the updated body replays again");
    }

    /// A stop selected by a command the session runs without the app, as the Gradient tool's click on a stop does,
    /// runs the Gradient panel again.
    #[test]
    fn a_stop_selected_on_the_canvas_runs_the_gradient_panel() {
        let mut panel = panel("gradient");
        let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
        panel.app().run("paint.setFill", json!({"gradient": {"stops": stops}})).unwrap();
        panel.app().run("gradient.selectStop", json!({"index": 0})).unwrap();
        assert!(runs_in(&mut panel, 2) > 0, "a new fill runs the Gradient panel");
        // The panel runs while the controls the gradient brought in finish their animations.
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "idle frames replay the Gradient panel");
        panel.app().session.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
        assert!(runs_in(&mut panel, 2) > 0, "a stop selected through the session runs the Gradient panel again");
    }

    /// Frames that change nothing replay the Document Info panel's body, as they do in a floating window beside the
    /// canvas, and a new object, drawn by a command run elsewhere, runs it again with the new counts.
    #[test]
    fn idle_frames_replay_the_document_info_panel() {
        let mut panel = panel("docInfo");
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "idle frames replay the Document Info panel");
        let before = panel.texts().into_iter().map(|(text, _)| text).collect::<Vec<_>>();
        panel.app().run("shape.ellipse", json!({"x": 80, "y": 80, "width": 40, "height": 40})).unwrap();
        assert!(runs_in(&mut panel, 2) > 0, "a new object runs the Document Info panel again");
        let after = panel.texts().into_iter().map(|(text, _)| text).collect::<Vec<_>>();
        assert_ne!(after, before, "and it shows the new counts");
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "the frames after replay it again");
    }

    /// Frames that change nothing replay the Separations Preview panel's body, and a spot color added by a command run
    /// elsewhere runs it again and lists the spot plate.
    #[test]
    fn idle_frames_replay_the_separations_panel() {
        let mut panel = panel("separations");
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "idle frames replay the Separations Preview panel");
        assert!(!panel.texts().iter().any(|(text, _)| text == "Memo Ink (spot)"), "no spot plate yet");
        let ink = json!({"name": "Memo Ink", "color": {"c": 0, "m": 60, "y": 100, "k": 0}, "spot": true});
        panel.app().run("swatch.new", ink).unwrap();
        assert!(runs_in(&mut panel, 2) > 0, "a new spot color runs the Separations Preview panel again");
        assert!(panel.texts().iter().any(|(text, _)| text == "Memo Ink (spot)"), "and it lists the spot plate: {:?}", panel.texts());
    }

    /// With the preview off, a placed file read in the background, without an edit of the document, runs the
    /// Separations Preview panel again and lists the file's spot ink.
    #[test]
    fn a_placed_file_read_later_lists_its_ink_in_the_separations_panel() {
        use vectorcraft_doc::{Document, ImageBlob, LinkInfo, Node, NodeId, NodeKind, PlacedDocument};

        let _view = crate::testing::DefaultProofView::new();
        let mut panel = panel("separations");
        let mut doc = Document::new(100.0, 100.0);
        let placed = PlacedDocument {
            link: LinkInfo::new("later-ink.vectorcraft"),
            key: "separations-later-ink".into(),
            bounding: false,
            page_box: Default::default(),
            width: 20.0,
            height: 20.0,
            xf: craft_geom::Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", b"later ink".to_vec());
        let bytes = blob.bytes.clone();
        doc.images.insert(placed.key.clone(), blob);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, Node::new(NodeId(50), NodeKind::PlacedDocument(Box::new(placed.clone())))).unwrap();
        assert!(panel.app().session.replace_document(0, doc));
        runs_in(&mut panel, 10);
        let lists_ink = |panel: &Panel| panel.texts().iter().any(|(text, _)| text == "Later Ink (spot)");
        assert!(!lists_ink(&panel), "the file is not read yet");

        let mut file = Document::new(20.0, 20.0);
        let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(0.0, 1.0, 1.0, 0.0));
        file.swatches.push(vectorcraft_color::Swatch { name: "Later Ink".into(), paint, global: true, spot: true });
        let read = (file, Node::group(NodeId(1), vec![]), craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0));
        vectorcraft_doc::placed_document::prime(&placed, bytes, read);
        assert!(runs_in(&mut panel, 2) > 0, "the read runs the Separations Preview panel again");
        assert!(lists_ink(&panel), "and it lists the ink: {:?}", panel.texts());
    }

    /// The Selection tool dragging the selected rectangle previews a move on every pointer move without changing its
    /// paint: the Color panel runs in the drag's first frame and replays in the frames after it. A fill the selected
    /// rectangle takes during the drag without a command or a new revision runs it again and shows the new fill; so
    /// does the drag's end.
    #[test]
    fn a_canvas_drag_replays_the_color_panel_until_the_selection_paint_changes() {
        drag_then_paint(false);
    }

    /// As [`a_canvas_drag_replays_the_color_panel_until_the_selection_paint_changes`], with the rectangle in a group
    /// that the drag moves: a fill the rectangle takes inside the selected group runs the Color panel.
    #[test]
    fn a_canvas_drag_runs_the_color_panel_when_a_member_of_the_selected_group_changes_paint() {
        drag_then_paint(true);
    }

    /// The Selection tool dragging selected type moves its transform on every pointer move: the Character panel
    /// replays in the frames that only move it.
    #[test]
    fn a_canvas_drag_of_type_replays_the_character_panel() {
        use vectorcraft_tools::{PointerEvent, PointerKind};
        let mut panel = panel("character");
        let at = {
            let mut app = panel.app();
            app.run("text.create", json!({"x": 100, "y": 140, "text": "HHHH", "size": 36})).unwrap();
            app.select_tool("selection");
            app.selection_bounds().unwrap().center()
        };
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "idle frames replay the Character panel");
        let drag = |panel: &mut Panel, kind: PointerKind, d: f64| {
            let mut app = panel.app();
            let view = app.view_info();
            app.session.pointer(&PointerEvent::new(kind, at.x + d, at.y + d), view).unwrap();
        };
        drag(&mut panel, PointerKind::Down, 0.0);
        for d in [4.0, 8.0, 12.0] {
            drag(&mut panel, PointerKind::Drag, d);
        }
        assert!(panel.app().session.interaction_joined_by_tool(), "the drag previews a move");
        runs_in(&mut panel, 1);
        let mut moves = 0;
        for k in 0..10 {
            drag(&mut panel, PointerKind::Drag, 14.0 + 2.0 * k as f64);
            moves += runs_in(&mut panel, 1);
        }
        let moved = panel.app().selection_bounds().unwrap().center();
        assert!(moved.x > at.x + 20.0, "the type moved: {at:?} to {moved:?}");
        assert_eq!(moves, 0, "frames that only move the type replay the Character panel");
        drag(&mut panel, PointerKind::Up, 34.0);
        assert!(runs_in(&mut panel, 1) > 0, "the drag's end runs the Character panel");
    }

    /// The pointer moving outside the Appearance panel, as it does over the canvas while a tool draws, replays the
    /// panel's body; the pointer moving over it runs it.
    #[test]
    fn pointer_moves_outside_the_appearance_panel_replay_it() {
        let mut panel = panel("appearance");
        runs_in(&mut panel, 10);
        let outside = crate::tests::panel_harness::ROOM.x + 40.0;
        let before = runs();
        for k in 0..10 {
            panel.frame_with(vec![egui::Event::PointerMoved(egui::pos2(outside + 3.0 * k as f32, 200.0))]);
        }
        assert_eq!(runs() - before, 0, "moves outside the panel replay it");
        let before = runs();
        panel.frame_with(vec![egui::Event::PointerMoved(egui::pos2(20.0, 20.0))]);
        assert!(runs() > before, "a move over the panel runs it");
    }

    /// The Selection tool dragging the selected rectangle moves it on every pointer move without changing the rows: the
    /// Layers panel replays. A name the rectangle takes during the drag without a command runs it again and shows the
    /// name; so does the drag's end.
    #[test]
    fn a_canvas_drag_replays_the_layers_panel_until_its_rows_change() {
        use vectorcraft_tools::PointerKind;
        let mut panel = panel("layers");
        panel.app().run("ui.layersExpand", json!({"open": true})).unwrap();
        start_drag(&mut panel, "selection", 30.0, 30.0);
        assert_eq!(runs_in_moves(&mut panel, 30.0, 30.0), 0, "frames that only move the rectangle replay the Layers panel");
        {
            let mut app = panel.app();
            let st = app.session.active_mut().unwrap();
            let id = st.selection.objects.first().copied().unwrap();
            std::sync::Arc::make_mut(&mut st.doc).node_mut(id).unwrap().name = Some("Dragged box".into());
            // A preview's edit moves the revision, which the panel lists its rows at.
            st.revision += 1;
        }
        assert!(runs_in(&mut panel, 1) > 0, "a new name of the dragged rectangle runs the Layers panel");
        assert!(panel.texts().iter().any(|(text, _)| text == "Dragged box"), "and its row shows the name: {:?}", panel.texts());
        pointer(&mut panel, PointerKind::Up, 60.0, 50.0);
        assert!(runs_in(&mut panel, 1) > 0, "the drag's end runs the Layers panel");
    }

    /// The Selection tool dragging the selected rectangle moves it on every pointer move: the Transform and Properties
    /// panels run in the frame after each move and show its position in their X and Y fields, and the Align panel,
    /// whose buttons do not change, replays. Once a frame without a move has shown where the moves stopped, the next
    /// frames replay all three.
    #[test]
    fn a_canvas_drag_of_the_selection_runs_the_panels_that_show_its_position() {
        for id in ["transform", "properties", "align"] {
            let mut panel = panel(id);
            start_drag(&mut panel, "selection", 30.0, 30.0);
            if id == "align" {
                assert_eq!(runs_in_moves(&mut panel, 30.0, 30.0), 0, "frames that only move the rectangle replay the Align panel");
            } else {
                let mut shown = panel.values();
                for k in 0..10 {
                    let d = 14.0 + 2.0 * k as f64;
                    pointer(&mut panel, vectorcraft_tools::PointerKind::Drag, 30.0 + d, 30.0 + d * 0.5);
                    assert!(runs_in(&mut panel, 1) > 0, "move {k} runs the {id} panel");
                    let now = panel.values();
                    assert_ne!(now, shown, "after move {k} the {id} panel shows where the rectangle moved");
                    shown = now;
                    let at = {
                        let mut app = panel.app();
                        app.selection_bounds().unwrap().center() - app.ruler_origin().to_vec2()
                    };
                    for (field, want) in [("X position", at.x), ("Y position", at.y)] {
                        let value = panel.value(field);
                        assert!(
                            value.as_deref().and_then(leading_number).is_some_and(|got| (got - want).abs() < 0.01),
                            "after move {k} the {id} panel's {field} shows {want}: {value:?}"
                        );
                    }
                }
            }
            runs_in(&mut panel, 1);
            assert_eq!(runs_in(&mut panel, 5), 0, "frames of the drag without a move replay the {id} panel");
        }
    }

    /// The Pencil tool selects the path it draws when its drag starts. Once the Align panel shows that selection, the
    /// moves that extend the path replay it, and the drag's end runs it.
    #[test]
    fn a_pencil_drag_replays_the_align_panel_while_the_selection_stays() {
        use vectorcraft_tools::PointerKind;
        let mut panel = panel("align");
        panel.app().run("select.none", json!({})).unwrap();
        start_drag(&mut panel, "pencil", 120.0, 120.0);
        runs_in(&mut panel, 10);
        assert_eq!(runs_in_moves(&mut panel, 120.0, 120.0), 0, "frames of the Pencil drag replay the Align panel");
        pointer(&mut panel, PointerKind::Up, 160.0, 140.0);
        assert!(runs_in(&mut panel, 1) > 0, "the drag's end runs the Align panel");
    }

    /// Changes the active document during a drag as a preview's edit does, moving its revision.
    fn edit_during_drag(panel: &mut Panel, edit: impl FnOnce(&mut vectorcraft_doc::Document, &vectorcraft_doc::Selection)) {
        let mut app = panel.app();
        let st = app.session.active_mut().unwrap();
        let selection = st.selection.clone();
        edit(std::sync::Arc::make_mut(&mut st.doc), &selection);
        st.revision += 1;
    }

    /// Sets the opacity of the first selected object to `opacity`.
    fn fade(opacity: f32) -> impl FnOnce(&mut vectorcraft_doc::Document, &vectorcraft_doc::Selection) {
        move |doc, sel| {
            let id = sel.objects.first().copied().unwrap();
            doc.node_mut(id).unwrap().opacity = opacity;
        }
    }

    /// A paint change of the dragged rectangle that its row does not show (a second opacity, once the row marks the
    /// first) replays the Layers panel while it runs the Align panel; a change of the selection, a layer targeted, runs the
    /// Layers panel, whose rows mark it.
    #[test]
    fn a_drag_runs_the_layers_panel_on_a_selection_change_and_not_on_a_paint_change() {
        let mut layers = panel("layers");
        layers.app().run("ui.layersExpand", json!({"open": true})).unwrap();
        start_drag(&mut layers, "selection", 30.0, 30.0);
        runs_in(&mut layers, 1);
        edit_during_drag(&mut layers, fade(0.25));
        assert!(runs_in(&mut layers, 1) > 0, "an opacity that the row marks as a styled target runs the Layers panel");
        edit_during_drag(&mut layers, fade(0.5));
        assert_eq!(runs_in(&mut layers, 3), 0, "another opacity during the drag replays the Layers panel");
        {
            let mut app = layers.app();
            let st = app.session.active_mut().unwrap();
            st.selection.target = Some(st.doc.layers[0].id);
        }
        assert!(runs_in(&mut layers, 1) > 0, "a layer targeted during the drag runs the Layers panel");

        let mut align = panel("align");
        start_drag(&mut align, "selection", 30.0, 30.0);
        runs_in(&mut align, 1);
        edit_during_drag(&mut align, fade(0.5));
        assert!(runs_in(&mut align, 1) > 0, "an opacity change during the drag runs the Align panel");
    }

    /// A ruler guide turned from vertical to horizontal during a drag, which names its row and picks its glyph, runs the
    /// Layers panel, and the row shows the new name.
    #[test]
    fn a_drag_runs_the_layers_panel_when_a_guide_turns() {
        let mut panel = panel("layers");
        let guide = {
            let mut app = panel.app();
            app.run("guide.add", json!({"vertical": true, "pos": 120})).unwrap();
            app.run("ui.layersExpand", json!({"open": true})).unwrap();
            let doc = &app.session.active().unwrap().doc;
            doc.ruler_guides().first().and_then(|g| g.id).unwrap()
        };
        start_drag(&mut panel, "selection", 30.0, 30.0);
        runs_in(&mut panel, 1);
        assert!(panel.texts().iter().any(|(text, _)| text == "<Vertical Guide>"), "{:?}", panel.texts());
        edit_during_drag(&mut panel, |doc, _| {
            if let vectorcraft_doc::NodeKind::RulerGuide { vertical, .. } = &mut doc.node_mut(guide).unwrap().kind {
                *vertical = false;
            }
        });
        assert!(runs_in(&mut panel, 1) > 0, "a guide that turns during the drag runs the Layers panel");
        assert!(panel.texts().iter().any(|(text, _)| text == "<Horizontal Guide>"), "{:?}", panel.texts());
    }

    /// A change of the General unit during a drag runs the Align panel, whose spacing field shows lengths in it.
    #[test]
    fn a_drag_runs_the_align_panel_when_the_unit_changes() {
        let mut panel = panel("align");
        start_drag(&mut panel, "selection", 30.0, 30.0);
        runs_in(&mut panel, 1);
        assert_eq!(runs_in(&mut panel, 3), 0, "frames without a change replay the Align panel");
        edit_during_drag(&mut panel, |doc, _| doc.units = vectorcraft_doc::Unit::Millimeters);
        assert!(runs_in(&mut panel, 1) > 0, "a unit change during the drag runs the Align panel");
        assert_eq!(runs_in(&mut panel, 3), 0, "and the frames after it replay it");
    }

    /// A reference point picked during a drag without a command runs the Transform and Properties panels, whose
    /// position fields count from it; frames that keep it replay them.
    #[test]
    fn a_drag_runs_the_geometry_panels_when_the_reference_point_changes() {
        for id in ["transform", "properties"] {
            let mut panel = panel(id);
            start_drag(&mut panel, "selection", 30.0, 30.0);
            runs_in(&mut panel, 1);
            assert_eq!(runs_in(&mut panel, 3), 0, "frames without a move replay the {id} panel");
            panel.app().ui.transform_panel.reference_point = 0;
            assert!(runs_in(&mut panel, 2) > 0, "a new reference point runs the {id} panel");
            assert_eq!(runs_in(&mut panel, 3), 0, "and the frames after it replay the {id} panel");
        }
    }

    /// The Selection tool drags the rectangle, in a group with `grouped`, and a fill it takes during the drag shows.
    fn drag_then_paint(grouped: bool) {
        use vectorcraft_tools::{PointerEvent, PointerKind};
        let mut panel = panel("color");
        let (moved, painted) = {
            let mut app = panel.app();
            let moved = app.session.active().and_then(|st| st.selection.objects.first().copied()).unwrap();
            app.run("shape.rectangle", json!({"x": 120, "y": 120, "width": 40, "height": 40})).unwrap();
            app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
            let painted = app.session.active().and_then(|st| st.selection.objects.first().copied()).unwrap();
            app.run("select.set", json!({"ids": [moved.0]})).unwrap();
            if grouped {
                app.run("object.group", json!({})).unwrap();
                let group = app.session.active().and_then(|st| st.selection.objects.first().copied()).unwrap();
                assert_ne!(group, moved, "the group is selected");
            }
            app.select_tool("selection");
            (moved, painted)
        };
        runs_in(&mut panel, 10);
        assert_eq!(runs_in(&mut panel, 10), 0, "idle frames replay the Color panel");
        let drag = |panel: &mut Panel, kind: PointerKind, at: f64| {
            let mut app = panel.app();
            let view = app.view_info();
            app.session.pointer(&PointerEvent::new(kind, at, at), view).unwrap();
        };
        drag(&mut panel, PointerKind::Down, 30.0);
        for at in [34.0, 38.0, 42.0] {
            drag(&mut panel, PointerKind::Drag, at);
        }
        assert!(panel.app().session.interaction_joined_by_tool(), "the drag previews a move");
        runs_in(&mut panel, 1);
        let mut moves = 0;
        for k in 0..10 {
            drag(&mut panel, PointerKind::Drag, 44.0 + 2.0 * k as f64);
            moves += runs_in(&mut panel, 1);
        }
        assert_eq!(moves, 0, "frames that only move the rectangle replay the Color panel");
        {
            let mut app = panel.app();
            let st = app.session.active_mut().unwrap();
            let fill = st.doc.node(painted).map(|n| n.appearance.clone()).unwrap();
            std::sync::Arc::make_mut(&mut st.doc).node_mut(moved).unwrap().appearance = fill;
        }
        assert!(runs_in(&mut panel, 1) > 0, "a fill the selected rectangle takes during the drag runs the Color panel");
        assert!(panel.shows_value_with(|v| v.eq_ignore_ascii_case("336699")), "and it shows the fill: {:?}", panel.values());
        drag(&mut panel, PointerKind::Up, 64.0);
        assert!(!panel.app().session.in_interaction(), "the drag has ended");
        assert!(runs_in(&mut panel, 1) > 0, "the drag's end runs the Color panel");
    }

    /// The Character or Paragraph empty state, drawn without a scroll body; [`UNSCROLLED_HEIGHT`] holds its height.
    fn draw_unscrolled(app: &mut VectorcraftApp, ui: &mut Ui) {
        let top = ui.min_rect().top();
        crate::panels::show_icon_panel(app, ui, SHOWN.with(|s| *s.borrow()));
        UNSCROLLED_HEIGHT.with(|h| h.set(ui.min_rect().bottom() - top));
    }

    /// Panel `id` drawn by `draw` in `room` where it shows only its empty state: Paragraph over a document with
    /// nothing selected, Character without a document.
    fn empty_panel(id: &'static str, draw: fn(&mut VectorcraftApp, &mut Ui), room: egui::Vec2) -> Panel {
        SHOWN.with(|s| *s.borrow_mut() = id);
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        if id != "character" {
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        }
        let mut panel = Panel::new(app, draw);
        panel.room(room);
        panel.frame();
        panel.frame();
        panel
    }

    /// The empty state's texts as `panel` paints them, in paint order.
    fn empty_state_texts(panel: &Panel, message: &str) -> Vec<(String, egui::Rect)> {
        panel.texts().into_iter().filter(|(text, _)| text == "No text selected" || text == message).collect()
    }

    /// In a dock group tall enough for the Character or Paragraph empty state at the group's full width, the dock body
    /// lays the message out as an unscrolled body does, and the wheel does not move it: the body shows no scroll bar
    /// and keeps no room for one. The groups are a little wider than the widths at which the message wraps onto one
    /// line fewer, so beside a bar's lane it would take one more line, and from the empty state's own height to about
    /// one line more.
    #[test]
    fn an_empty_state_that_fits_its_group_does_not_scroll() {
        let cases = [
            ("character", "Select a text object to edit its character attributes."),
            ("paragraph", "Select a text object to edit its paragraph attributes."),
        ];
        for (id, message) in cases {
            let height_at = |width: f32| {
                let tall = empty_panel(id, draw_unscrolled, egui::vec2(width, 1600.0));
                assert_eq!(empty_state_texts(&tall, message).len(), 2, "{id} shows its empty state: {:?}", tall.texts());
                UNSCROLLED_HEIGHT.with(Cell::get).ceil()
            };
            let mut widths = Vec::new();
            let mut last = height_at(120.0);
            for step in 1..=50 {
                let width = 120.0 + 4.0 * step as f32;
                let height = height_at(width);
                if height < last {
                    widths.extend([width, width + 2.0]);
                }
                last = height;
            }
            assert!(widths.len() >= 4, "{id}: the message wraps onto fewer lines as the group widens");
            for width in widths {
                let height = height_at(width);
                for extra in [0.0, 4.0, 8.0, 12.0] {
                    let room = egui::vec2(width, height + extra);
                    let unscrolled = empty_panel(id, draw_unscrolled, room);
                    let mut docked = empty_panel(id, draw, room);
                    docked.scroll_at(egui::pos2(width / 2.0, room.y / 2.0), -120.0);
                    assert_eq!(
                        empty_state_texts(&docked, message),
                        empty_state_texts(&unscrolled, message),
                        "{id} at {room:?}: the docked empty state is laid out and stays where the unscrolled one is"
                    );
                }
            }
        }
    }

    /// What the Properties panel shows of the app that can change without a command runs it again within three frames
    /// without input after it changes, and the frames after replay it.
    #[test]
    fn what_the_properties_panel_reads_without_a_command_runs_it() {
        type Change = fn(&mut VectorcraftApp);
        let changes: [(&str, Change); _] = [
            ("the reference point", |app| app.ui.transform_panel.reference_point = 0),
            ("the Align To choice", |app| app.ui.align_to = crate::panels::align::AlignTo::Artboard),
            ("the distribute spacing", |app| app.ui.align_spacing = 12.0),
            ("the rulers", |app| app.ui.view.rulers = !app.ui.view.rulers),
            ("Snap to Grid", |app| app.ui.view.snap_to_grid = !app.ui.view.snap_to_grid),
            ("Smart Guides", |app| app.ui.view.smart_guides = !app.ui.view.smart_guides),
            ("the open panel flyout", |app| app.ui.open_panel = Some("color".into())),
            ("the Quick Actions arranged", |app| {
                app.ui.quick_actions.insert("path".into(), vec!["object.lock".into()]);
            }),
            ("the active artboard's ruler origin", |app| {
                let before = app.ruler_origin();
                let artboard = app.view().unwrap().artboard;
                // Update the stored offset directly so the document revision stays fixed.
                let doc = std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
                let id = doc.artboards[artboard].id;
                doc.artboard_ruler_origins.insert(id, craft_geom::Vec2::new(12.0, 18.0));
                assert_ne!(app.ruler_origin(), before, "the ruler origin moves");
            }),
            ("the saved tracing presets", |app| {
                let before = app.session.trace_presets_revision();
                let mut prefs = app.session.prefs.clone();
                prefs.trace_presets.push(vectorcraft_engine::cmd::TracePreset { name: "Proof Trace".into(), params: Default::default() });
                app.session.apply_prefs(prefs);
                assert_ne!(app.session.trace_presets_revision(), before);
            }),
            ("the stroke unit", |app| app.session.prefs.units_stroke = "millimeters".into()),
            ("numbers without units", |app| {
                let points = app.session.prefs.numbers_without_units_are_points;
                app.session.prefs.numbers_without_units_are_points = !points;
            }),
            ("the keyboard increment", |app| app.session.prefs.keyboard_increment = 3.0),
            ("Constrain Angle", |app| app.session.prefs.constrain_angle = 15.0),
            ("Scale Corners", |app| app.session.prefs.scale_corners = !app.session.prefs.scale_corners),
            ("Scale Strokes & Effects", |app| app.session.prefs.scale_strokes = !app.session.prefs.scale_strokes),
            ("new art with basic appearance", |app| app.session.prefs.new_art_basic = !app.session.prefs.new_art_basic),
            ("Use Preview Bounds", |app| app.session.prefs.use_preview_bounds = !app.session.prefs.use_preview_bounds),
            ("Measure Type by Glyph Bounds", |app| app.session.prefs.type_glyph_bounds = !app.session.prefs.type_glyph_bounds),
            ("Keep Bounding Box Square to the Page", |app| {
                app.session.prefs.bounding_box_stays_square = !app.session.prefs.bounding_box_stays_square;
            }),
            ("Smaller Steps for X, Y, W and H in Large Units", |app| {
                app.session.prefs.transform_unit_steps = !app.session.prefs.transform_unit_steps;
            }),
            ("Right-Click W or H to Choose a Unit", |app| app.session.prefs.size_unit_menu = !app.session.prefs.size_unit_menu),
            ("Trim Inner Stroke Lobes", |app| {
                app.session.prefs.trim_inner_stroke_lobes = !app.session.prefs.trim_inner_stroke_lobes;
            }),
            ("Constrain Proportions", |app| app.session.prefs.constrain_proportions = !app.session.prefs.constrain_proportions),
            ("Use Registration Point for Symbol", |app| {
                app.session.prefs.use_registration_point_for_symbol = !app.session.prefs.use_registration_point_for_symbol;
            }),
            ("Show Contour Gradient", |app| app.session.prefs.show_contour_gradient = !app.session.prefs.show_contour_gradient),
            ("the East Asian Type unit", |app| app.session.prefs.units_asian_type = "ha".into()),
            ("the font preview size", |app| app.session.prefs.font_preview_size = "large".into()),
            ("the recent font limit", |app| app.session.prefs.recent_fonts_count += 1),
            ("the saved artboard presets", |app| {
                app.session
                    .prefs
                    .new_doc_presets
                    .push(vectorcraft_engine::cmd::newdoc::DocSettings { name: "Custom Size".into(), ..Default::default() });
            }),
            ("the Global Edit settings", |app| app.session.global_edit_options.appearance = !app.session.global_edit_options.appearance),
            ("the interface direction", |app| app.session.prefs.ui_direction = "rtl".into()),
            ("the favorite fonts", |app| app.ui.favorite_fonts.push("Test Family".into())),
            ("the font filters", |app| app.ui.font_filters.variable = !app.ui.font_filters.variable),
            ("Fade Region Outside Artboard", |app| {
                app.session.prefs.fade_region_outside_artboard = !app.session.prefs.fade_region_outside_artboard;
            }),
            ("Update While Dragging", |app| {
                app.session.prefs.artboard_update_while_dragging = !app.session.prefs.artboard_update_while_dragging;
            }),
            ("Convert to Artboards Offset", |app| app.session.prefs.convert_to_artboards_offset += 1.0),
            ("Include Locked and Hidden", |app| {
                app.session.prefs.move_locked_with_artboard = !app.session.prefs.move_locked_with_artboard;
            }),
        ];
        let next = std::rc::Rc::new(Cell::<Option<(&str, Change)>>::new(None));
        let before_draw = next.clone();
        let _steady = crate::testing::steady_inputs();
        let mut panel = Panel::showing(properties_app(), move |app, ui| {
            if let Some((what, change)) = before_draw.take() {
                let revision = app.session.active().unwrap().revision;
                let commands = app.run_count();
                change(app);
                assert_eq!(app.run_count(), commands, "{what} changes without an app command");
                assert_eq!(app.session.active().unwrap().revision, revision, "{what} leaves the document revision unchanged");
            }
            // The renderer publishes trimming process-wide. This panel uses its own preference.
            let trim = app.session.prefs.trim_inner_stroke_lobes;
            vectorcraft_render::effects::stroke::with_trim_inner_lobes(trim, || super::panel_body(app, ui, "properties"));
        });
        runs_in(&mut panel, 5);
        let mut missed = Vec::new();
        for (what, change) in changes {
            panel.advance(1.0);
            runs_in(&mut panel, 3);
            assert_eq!(runs_in(&mut panel, 3), 0, "idle frames replay the Properties panel before {what} changes");
            next.set(Some((what, change)));
            if runs_in(&mut panel, 3) == 0 {
                missed.push(what);
            }
        }
        assert!(missed.is_empty(), "changed without a command, these replay a stale Properties panel: {missed:?}");
        panel.advance(1.0);
        runs_in(&mut panel, 3);
        assert_eq!(runs_in(&mut panel, 5), 0, "the frames after replay it");
    }

    /// A saved artboard preset added without a command, with the active artboard's size, names the artboard's size in
    /// the Artboard tool's Preset menu button in the frames after without input.
    #[test]
    fn a_saved_artboard_preset_added_without_a_command_shows_in_the_properties_panel() {
        let _steady = crate::testing::steady_inputs();
        let mut app = properties_app();
        app.select_tool("artboard");
        let save = std::rc::Rc::new(Cell::new(false));
        let before_draw = save.clone();
        let mut panel = Panel::showing(app, move |app, ui| {
            if before_draw.replace(false) {
                let preset =
                    vectorcraft_engine::cmd::newdoc::DocSettings { name: "Square Board".into(), width: 200.0, height: 200.0, ..Default::default() };
                app.session.prefs.new_doc_presets.push(preset);
            }
            super::panel_body(app, ui, "properties");
        });
        runs_in(&mut panel, 5);
        assert!(panel.shows("Custom"), "the artboard matches no preset");
        assert_eq!(runs_in(&mut panel, 1), 0, "idle frames replay Properties");
        save.set(true);
        runs_in(&mut panel, 3);
        assert!(panel.shows("Square Board"), "the Preset menu button names the saved preset");
    }

    /// A replayed Properties panel still asks for a repaint when the Recently Added font filter's list expires.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn replaying_properties_requests_a_repaint_by_the_recently_added_font_deadline() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, SystemTime};

        let _steady = crate::testing::steady_inputs();
        let mut app = properties_app();
        let fonts = vectorcraft_text::FontDb::global();
        let now = SystemTime::now();
        let until_deadline = Duration::from_secs(3600);
        app.ui.font_filters.sets.push("recently-added".into());
        app.canvas.recently_added = Some((fonts.generation(), now, Arc::from(vec!["Test Family".into()]), Some(now + until_deadline)));
        let mut panel = Panel::showing(app, |app, ui| super::panel_body(app, ui, "properties"));
        panel.advance(1.0);
        runs_in(&mut panel, 5);

        let requested = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&requested);
        panel.ctx().set_repaint_observer(move |request| {
            // The long delay distinguishes the font deadline from immediate and animation repaints.
            if request.viewport_id == egui::ViewportId::ROOT && (until_deadline / 2..=until_deadline).contains(&request.delay) {
                observed.store(true, Ordering::Relaxed);
            }
        });
        assert_eq!(runs_in(&mut panel, 1), 0, "the observed frame only replays Properties");
        assert!(requested.load(Ordering::Relaxed), "the replay requests a repaint by the font deadline");
    }

    /// Properties runs without input when the Recently Added font filter's list is due for a recheck.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn the_recently_added_deadline_passing_runs_properties() {
        use std::sync::Arc;
        use std::time::{Duration, SystemTime};

        let _steady = crate::testing::steady_inputs();
        let mut app = properties_app();
        let fonts = vectorcraft_text::FontDb::global();
        let now = SystemTime::now();
        app.ui.font_filters.sets.push("recently-added".into());
        app.canvas.recently_added = Some((fonts.generation(), now, Arc::from(vec!["Test Family".into()]), Some(now + Duration::from_secs(3600))));
        let pass_deadline = std::rc::Rc::new(Cell::new(false));
        let before_draw = pass_deadline.clone();
        let mut panel = Panel::showing(app, move |app, ui| {
            if before_draw.replace(false) {
                let (_, asked_at, _, recheck) = app.canvas.recently_added.as_mut().expect("the Recently Added list is cached");
                *recheck = Some(*asked_at - Duration::from_secs(1));
            }
            super::panel_body(app, ui, "properties");
        });
        runs_in(&mut panel, 5);
        assert_eq!(runs_in(&mut panel, 1), 0, "idle frames replay Properties");
        pass_deadline.set(true);
        assert!(runs_in(&mut panel, 1) > 0, "a passed Recently Added deadline runs Properties");
    }

    /// Each typed character runs the Properties and Transform panels once, in the frame that shows it, and the frame
    /// after replays them: typing changes the type once per key, where a drag moves it in every frame.
    #[test]
    fn a_typed_character_runs_the_geometry_panels_once() {
        for id in ["properties", "transform"] {
            let mut panel = typing_panel(id);
            let (mut on_keys, mut after_keys) = (0, 0);
            for _ in 0..20 {
                type_into_canvas(&mut panel, "x");
                on_keys += runs_in(&mut panel, 1);
                after_keys += runs_in(&mut panel, 1);
            }
            assert_eq!((on_keys, after_keys), (20, 0), "20 characters run {id} in the frames that show them only");
        }
    }
}
