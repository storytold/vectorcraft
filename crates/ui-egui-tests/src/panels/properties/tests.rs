// PLAN: control names are the accessible names of the controls (a field "X", not its label "X:"); a name that
// differs from the one assumed here fails with the visible names listed.
use egui::{Event, Key, Modifiers};
use serde_json::Value;
use vectorcraft_engine::Session;

use super::*;
use crate::tests::panel_harness::Panel;
use crate::tests::synthetic::key_frame;

include!("../../../../ui-egui/src/tests/support/panels/properties/tests.rs");

#[test]
fn connect_selected_end_points_follows_join_availability() {
    let mut app = new_app();
    let closed = app.run("path.create", json!({"d": "M10 10 L110 10 L110 80 L10 80 Z"})).unwrap()["id"].clone();
    app.run("tool.select", json!({"tool": "directSelection"})).unwrap();
    app.run("select.anchors", json!({"id": closed, "anchors": [[0, 0]]})).unwrap();
    let mut panel = Panel::new(app, show);
    let button = "Connect Selected End Points";
    assert!(!panel.enabled(button), "a closed path with one picked anchor cannot join");

    let open = panel.app().run("path.create", json!({"d": "M10 10 L110 10 L110 80"})).unwrap()["id"].clone();
    panel.app().run("select.anchors", json!({"id": open, "anchors": [[0, 0]]})).unwrap();
    panel.frame();
    assert!(panel.enabled(button), "an open path with one picked end can close");
    panel.click(button);
    let app = panel.app();
    let path = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(open.as_u64().unwrap())).unwrap().path_data().unwrap();
    assert!(path.is_closed());
}

/// One selected clip group has Edit Clipping Path and Edit Contents at the top of the panel,
/// above the Transform section and before every other section, and they select its clipping path
/// or its clipped art; one that clips nothing has Edit Clipping Path alone. A plain group, or a
/// clip group selected with another object, has neither.
#[test]
fn one_clip_group_has_edit_clipping_path_and_edit_contents_at_the_top() {
    let mut app = new_app();
    let art = rect(&mut app, 100.0, 80.0, 200.0, 140.0);
    let mask = app.run("shape.ellipse", json!({"x": 150, "y": 100, "width": 100, "height": 100})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [art, mask]})).unwrap();
    let group = app.run("object.clippingMask.make", json!({})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [group]})).unwrap();
    let mut panel = Panel::new(app, show);
    let selected = |panel: &Panel| panel.app().session.active().unwrap().selection.objects.iter().map(|n| json!(n.0)).collect::<Vec<_>>();
    assert!(panel.rect("Edit Clipping Path").top() < panel.rect("Transform").top(), "above the Transform section");
    assert!(panel.shows("Edit Contents"));
    panel.click("Edit Contents");
    assert_eq!(selected(&panel), std::slice::from_ref(&art), "Edit Contents selects the clipped art");
    panel.app().run("select.set", json!({"ids": [group]})).unwrap();
    panel.frame();
    panel.click("Edit Clipping Path");
    assert_eq!(selected(&panel), std::slice::from_ref(&mask), "Edit Clipping Path selects the clipping path");
    let neither = |panel: &mut Panel| {
        panel.frame();
        !panel.shows("Edit Clipping Path") && !panel.shows("Edit Contents")
    };
    // The clip group with another object, whichever is selected first.
    let other = rect(&mut panel.app(), 10.0, 10.0, 40.0, 40.0);
    panel.app().run("select.set", json!({"ids": [group, other]})).unwrap();
    assert!(neither(&mut panel), "a clip group and another object");
    panel.app().run("select.set", json!({"ids": [other, group]})).unwrap();
    assert!(neither(&mut panel), "another object and a clip group");
    // A plain group.
    let b = rect(&mut panel.app(), 60.0, 10.0, 40.0, 40.0);
    panel.app().run("select.set", json!({"ids": [other, b]})).unwrap();
    let plain = panel.app().run("object.group", json!({})).unwrap()["id"].clone();
    panel.app().run("select.set", json!({"ids": [plain]})).unwrap();
    assert!(neither(&mut panel), "a plain group");
    assert!(panel.shows("Ungroup"));
    // A clip group whose clipped art is deleted: Edit Clipping Path alone.
    panel.app().run("select.set", json!({"ids": [art]})).unwrap();
    panel.app().run("edit.clear", json!({})).unwrap();
    panel.app().run("select.set", json!({"ids": [group]})).unwrap();
    panel.frame();
    assert!(panel.shows("Edit Clipping Path") && !panel.shows("Edit Contents"), "nothing to edit");
    panel.click("Edit Clipping Path");
    assert_eq!(selected(&panel), std::slice::from_ref(&mask), "Edit Clipping Path selects the clipping path");
}

/// Selecting a second object, and going back to one, draws the panel in one pass: the sections are measured for the
/// new selection before they are placed, so the frame is not discarded and drawn again. The frame after each change
/// and a frame with no change take one pass too.
#[test]
fn a_selection_change_draws_the_panel_in_one_pass() {
    let mut app = new_app();
    let (a, b) = (rect(&mut app, 20.0, 20.0, 40.0, 40.0), rect(&mut app, 120.0, 20.0, 60.0, 30.0));
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut panel = Panel::new(app, show);
    let passes = |panel: &mut Panel| {
        let before = panel.ctx().cumulative_pass_nr();
        panel.frame();
        panel.ctx().cumulative_pass_nr() - before
    };
    panel.frame();
    assert_eq!(passes(&mut panel), 1, "a settled frame");
    for round in 0..2 {
        for (what, ids) in [("select two", json!([a, b])), ("select one", json!([b])), ("select the other", json!([a]))] {
            panel.app().run("select.set", json!({ "ids": ids })).unwrap();
            assert_eq!(passes(&mut panel), 1, "{what}, round {round}");
            assert_eq!(passes(&mut panel), 1, "the frame after {what}, round {round}");
        }
    }
}

/// The same selection changes in the whole window, with the Properties panel docked: each frame takes one pass, so
/// the canvas and the other panels are drawn once.
#[test]
fn a_selection_change_draws_the_window_in_one_pass() {
    let mut app = new_app();
    let (a, b) = (rect(&mut app, 20.0, 20.0, 40.0, 40.0), rect(&mut app, 120.0, 20.0, 60.0, 30.0));
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("window.panel", json!({"panel": "properties"})).unwrap();
    let ctx = crate::testing::ui_context();
    let mut time = 0.0;
    let mut passes = |app: &mut VectorcraftApp| {
        time += 1.0 / 60.0;
        let raw = egui::RawInput {
            time: Some(time),
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0))),
            focused: true,
            ..Default::default()
        };
        let before = ctx.cumulative_pass_nr();
        let _ = crate::testing::app_frame(app, &ctx, raw);
        ctx.cumulative_pass_nr() - before
    };
    for _ in 0..4 {
        passes(&mut app);
    }
    assert_eq!(passes(&mut app), 1, "a settled frame");
    for round in 0..2 {
        for (what, ids) in [("select two", json!([a, b])), ("select one", json!([b])), ("select the other", json!([a]))] {
            app.run("select.set", json!({ "ids": ids })).unwrap();
            assert_eq!(passes(&mut app), 1, "{what}, round {round}");
            assert_eq!(passes(&mut app), 1, "the frame after {what}, round {round}");
        }
    }
}

/// Start Global Edit in Quick Actions starts it on the one selected path, the button then reads
/// Stop Global Edit, and Escape stops it. Selected type has no Start Global Edit button.
#[test]
fn start_global_edit_quick_action_and_escape() {
    let mut app = new_app();
    let a = rect(&mut app, 20.0, 20.0, 40.0, 40.0);
    rect(&mut app, 200.0, 20.0, 80.0, 80.0);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut panel = Panel::new(app, show);
    let on = |panel: &Panel| panel.app().session.active().unwrap().global_edit.is_some();
    assert!(panel.shows("Start Global Edit") && !panel.shows("Stop Global Edit"));
    panel.click("Start Global Edit");
    assert!(on(&panel), "the Quick Action starts Global Edit");
    assert_eq!(panel.app().session.active().unwrap().global_edit.as_ref().unwrap().members.len(), 2);
    assert!(panel.shows("Stop Global Edit") && !panel.shows("Start Global Edit"));
    // The escape chain is the app's key stage, which the panel harness does not run.
    let escape = Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
    key_frame(&mut panel.app(), &crate::testing::ui_context(), vec![escape]);
    panel.frame();
    assert!(!on(&panel), "Escape stops Global Edit");
    assert!(panel.shows("Start Global Edit"));
    let selection = panel.app().session.active().unwrap().selection.objects.iter().map(|n| json!(n.0)).collect::<Vec<_>>();
    assert_eq!(selection, [a]);
    let t = panel.app().run("text.create", json!({"x": 50, "y": 200, "text": "Hi"})).unwrap()["id"].clone();
    panel.app().run("select.set", json!({"ids": [t]})).unwrap();
    panel.frame();
    assert!(!panel.shows("Start Global Edit"), "type has no Global Edit");
}

/// Both panels forward the Move Artwork toggle when their actual X field is edited.
#[test]
fn artboard_coordinate_fields_move_art_in_properties_and_transform() {
    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), super::super::transform::show] {
        for move_art in [false, true] {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
            let id = app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 30, "height": 40})).unwrap()["id"].as_u64().unwrap();
            app.select_tool("artboard");
            app.session.set_tool_option("moveArt", &json!(move_art));
            let mut panel = Panel::new(app, draw);
            panel.click("X position");
            panel.key(Key::ArrowUp, Modifiers::NONE);
            let app = panel.app();
            let d = &app.session.doc().unwrap().doc;
            assert_eq!(d.artboards[0].rect.x0, 1.0, "the focused X field steps its position");
            assert_eq!(d.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().x0, if move_art { 11.0 } else { 10.0 });
            drop(app);
            panel.app().run("edit.undo", json!({})).unwrap();
            let app = panel.app();
            let d = &app.session.doc().unwrap().doc;
            assert_eq!(d.artboards[0].rect.x0, 0.0);
            assert_eq!(d.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().x0, 10.0);
        }
    }
}

/// #2401: a percentage typed alone into W in Properties or the Transform panel is that share of the width shown, in a
/// unit other than the stored points too.
#[test]
fn a_lone_percentage_in_w_is_that_share_of_the_width() {
    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), super::super::transform::show] {
        let mut app = new_app();
        app.run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
        let id = rect(&mut app, 10.0, 20.0, 30.0, 40.0);
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let mut panel = Panel::new(app, draw);
        panel.type_into("Width", "50%");
        let id = vectorcraft_doc::NodeId(id.as_u64().unwrap());
        let width = panel.app().session.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().width();
        assert!((width - 15.0).abs() < 1e-6, "the width is {width}");
    }
}

/// A fraction with a unit typed into W in Properties or the Transform panel is that part of the unit, whatever unit the
/// document is in.
#[test]
fn a_fraction_of_an_inch_in_w_is_half_an_inch() {
    for draw in [show as fn(&mut VectorcraftApp, &mut Ui), super::super::transform::show] {
        for units in ["Points", "Millimeters"] {
            let mut app = new_app();
            app.run("document.setUnits", json!({"units": units})).unwrap();
            let id = rect(&mut app, 10.0, 20.0, 100.0, 40.0);
            app.run("select.set", json!({"ids": [id]})).unwrap();
            let mut panel = Panel::new(app, draw);
            panel.type_into("Width", "1/2 in");
            let id = vectorcraft_doc::NodeId(id.as_u64().unwrap());
            let width = panel.app().session.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().width();
            assert!((width - 36.0).abs() < 1e-6, "{units}: the width is {width}");
        }
    }
}

/// Variable fonts get the same Variable Font button in Properties as in the Character panel.
#[test]
fn properties_variable_font_button_for_variable_type() {
    use vectorcraft_text::test_fonts::{TWO_AXIS_FAMILY, two_axis_font};
    vectorcraft_text::FontDb::global().add_font(two_axis_font().unwrap());
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let plain = app.run("text.create", json!({"x": 20, "y": 50, "text": "Static"})).unwrap()["id"].clone();
    let id = app.run("text.create", json!({"x": 20, "y": 120, "text": "lIn", "font": TWO_AXIS_FAMILY})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [plain]})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(!panel.shows("Variable Font"));
    panel.app().run("select.set", json!({"ids": [id]})).unwrap();
    panel.frame();
    assert!(panel.shows("Variable Font"));
}

/// #671: Edit Artboards shows the artboard's preset (Custom when it matches none) and its
/// orientation; the other orientation swaps its width and height, its corner staying put.
#[test]
fn edit_artboards_shows_the_preset_and_flips_the_orientation() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"preset": "Letter"})).unwrap();
    app.run("artboard.setProps", json!({"index": 0, "x": 10, "y": 20})).unwrap();
    app.select_tool("artboard");
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Letter") && panel.shows("Portrait") && panel.shows("Landscape"));
    panel.click("Landscape");
    {
        let app = panel.app();
        let rect = app.session.active().unwrap().doc.artboards[0].rect;
        assert_eq!((rect.x0, rect.y0, rect.width(), rect.height()), (10.0, 20.0, 792.0, 612.0), "landscape, same corner");
    }
    assert!(panel.shows("Letter"), "still Letter, turned");
    panel.app().run("artboard.setProps", json!({"index": 0, "width": 333})).unwrap();
    panel.frame();
    assert!(panel.shows("Custom"));
}

/// #602: Edit Artboards shows Move and Scale Artwork with Artboard; with Scale on, a new size
/// (here the other orientation) takes the art on the artboard along.
#[test]
fn edit_artboards_scales_the_art_with_scale_artwork_with_artboard() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let r = app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("artboard");
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Move Artwork with Artboard"));
    assert_eq!(panel.app().session.tool_options()["scaleArt"], false);
    panel.click("Scale Artwork with Artboard");
    assert_eq!(panel.app().session.tool_options()["scaleArt"], true);
    // Portrait: 100 × 200, the art scaled by ½ across and 2 down.
    panel.click("Portrait");
    let app = panel.app();
    let d = &app.session.active().unwrap().doc;
    let ab = d.artboards[0].rect;
    assert_eq!((ab.width(), ab.height()), (100.0, 200.0));
    let b = d.node(vectorcraft_doc::NodeId(r)).unwrap().geometric_bounds().unwrap();
    assert_eq!((b.x0, b.y0, b.width(), b.height()), (10.0, 40.0, 20.0, 80.0));
}

/// An unfinished Opacity expression belongs to the object it was typed for: after another object with the same
/// opacity is selected, the field shows that object's value, and further typing starts a new value instead of
/// finishing the old expression.
#[test]
fn unfinished_opacity_does_not_reach_the_next_selected_object() {
    use craft::ui::contract::Role;
    let mut app = new_app();
    let (a, b) = (rect(&mut app, 20.0, 20.0, 40.0, 40.0), rect(&mut app, 200.0, 20.0, 40.0, 40.0));
    app.run("transparency.set", json!({"ids": [a, b], "opacity": 50})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let opacity =
        |panel: &Panel, id: &Value| panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().opacity;
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(400.0, 2400.0)).frame();
    panel.click_role("Opacity", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("20+");
    panel.app().run("select.set", json!({"ids": [b]})).unwrap();
    panel.frame();
    assert_eq!(panel.value_role("Opacity", Role::SPIN_BUTTON).as_deref(), Some("50%"), "the field shows the new object's value");
    panel.type_text("1");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!((opacity(&panel, &a), opacity(&panel, &b)), (0.5, 0.01), "the typing gives the new object 1%, not 20+1");
}

/// File › Revert drops an unfinished Opacity expression, though the reverted document has the same object, with the
/// same opacity, selected again before the next frame.
#[test]
fn unfinished_opacity_is_dropped_by_file_revert() {
    use craft::ui::contract::Role;
    let mut app = new_app();
    let a = rect(&mut app, 20.0, 20.0, 40.0, 40.0);
    app.run("transparency.set", json!({"ids": [a], "opacity": 50})).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("properties-opacity-revert");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Opacity.vectorcraft")})).unwrap();
    // An unsaved change for Revert to undo, leaving the rectangle as saved.
    rect(&mut app, 200.0, 20.0, 40.0, 40.0);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(400.0, 2400.0)).frame();
    panel.click_role("Opacity", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("20+");
    panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
    panel.app().run("select.set", json!({"ids": [a]})).unwrap();
    panel.type_text("1");
    panel.key(Key::Enter, Modifiers::NONE);
    let opacity = panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(a.as_u64().unwrap())).unwrap().opacity;
    assert_eq!(opacity, 0.01, "Revert drops the unfinished value: 1%, not 20+1");
}

/// A variable-width stroke with a brush that takes no profile: the Width Profile list lists only
/// Uniform, which removes the profile.
#[test]
fn the_width_profile_of_a_brushed_stroke_offers_only_uniform() {
    let mut app = new_app();
    let line = app.run("shape.line", json!({"x1": 20, "y1": 100, "x2": 300, "y2": 100})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [line]})).unwrap();
    app.run("stroke.set", json!({"profile": "lens"})).unwrap();
    app.run("brush.apply", json!({"ids": [line], "name": "Bristle Round"})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.click("Profile");
    assert!(!panel.shows("Taper Start"));
    panel.click("Uniform");
    let app = panel.app();
    let profile =
        app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(line.as_u64().unwrap())).unwrap().appearance.stroke().unwrap().profile.clone();
    assert_eq!(profile, None);
}

/// The Width Profile row follows a change of selection that leaves the document as it was: it
/// hides when the stroke with a variable width leaves the selection and shows again when it comes
/// back.
#[test]
fn the_width_profile_row_follows_a_selection_change() {
    let mut app = new_app();
    let a = app.run("shape.line", json!({"x1": 20, "y1": 100, "x2": 300, "y2": 100})).unwrap()["id"].clone();
    let b = app.run("shape.line", json!({"x1": 20, "y1": 160, "x2": 300, "y2": 160})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.run("stroke.set", json!({"profile": "lens"})).unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Profile"), "the other stroke has a variable width");
    panel.app().run("select.set", json!({"ids": [a]})).unwrap();
    panel.frame();
    assert!(!panel.shows("Profile"), "the uniform stroke alone");
    panel.app().run("select.set", json!({"ids": [a, b]})).unwrap();
    panel.frame();
    assert!(panel.shows("Profile"), "both strokes again");
}

/// With Direct Selection, a path whose corner is selected shows that corner's kind and radius;
/// each edit sets that corner alone in one undo step. Not with the Selection tool, nor with the
/// whole path selected; a live rectangle keeps its own Corner Radius row instead.
#[test]
fn direct_selected_corners_show_their_kind_and_radius() {
    let mut app = new_app();
    let star = app.run("shape.star", json!({"cx": 200, "cy": 150, "radius1": 80, "radius2": 40})).unwrap()["id"].as_u64().unwrap();
    app.run("select.anchors", json!({"id": star, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(!panel.shows("Corner"), "not with the Selection tool");
    panel.app().select_tool("directSelection");
    panel.app().run("select.anchors", json!({"id": star, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    panel.frame();
    assert!(panel.shows("Corner") && panel.shows("Corner Radius") && panel.shows("Corners"));
    let corners = |panel: &Panel| {
        let n = panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(star)).unwrap().clone();
        let lc = vectorcraft_doc::LiveCorners::of(&n).unwrap();
        (lc.radius(0), lc.radius(2), lc.kind(0), lc.kind(2))
    };
    let depth = undo_depth(&panel.app());
    panel.type_into("Corner Radius", "6");
    assert_eq!(undo_depth(&panel.app()), depth + 1, "one undo step");
    let round = craft_geom::shapes::CornerKind::Round;
    assert_eq!(corners(&panel), (0.0, 6.0, round, round));
    // The kind, from its list.
    panel.click("Corner");
    panel.click("Chamfer");
    assert_eq!(undo_depth(&panel.app()), depth + 2, "one undo step");
    assert_eq!(corners(&panel), (0.0, 6.0, round, craft_geom::shapes::CornerKind::Chamfer));
    // The whole path selected.
    panel.app().run("select.set", json!({"ids": [star]})).unwrap();
    panel.frame();
    assert!(!panel.shows("Corner"), "no corner selected");
    // A live rectangle's corner: its own Corner Radius row and Corner menu.
    let r = rect(&mut panel.app(), 20.0, 20.0, 60.0, 40.0).as_u64().unwrap();
    panel.app().run("select.anchors", json!({"id": r, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    panel.frame();
    assert!(panel.shows("Corner") && panel.shows("Corner Radius"));
    // And the Corners link, for the pop-up's rounding: Relative on the picked corner's rectangle.
    panel.click("Corners");
    panel.click("Relative");
    let n = panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(r)).unwrap().clone();
    assert!(vectorcraft_doc::LiveCorners::of(&n).unwrap().radii_relative());
}

/// With Direct Selection, a live rectangle or live polygon selected whole keeps its own rows and
/// shows the Corners link, whose pop-up sets every corner of the shape. A path with Live Corners
/// selected whole shows no corner rows.
#[test]
fn a_whole_live_shape_with_direct_selection_shows_the_corners_link() {
    let mut app = new_app();
    app.select_tool("directSelection");
    let r = rect(&mut app, 20.0, 20.0, 60.0, 40.0).as_u64().unwrap();
    let polygon = app.run("shape.polygon", json!({"cx": 200, "cy": 150, "radius": 50, "sides": 5})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [polygon]})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Corners"), "polygon");
    panel.app().run("select.set", json!({"ids": [r]})).unwrap();
    panel.frame();
    assert!(panel.shows("Corners") && panel.shows("Corner Radius"), "rectangle");
    // The pop-up's rounding: Relative on the rectangle.
    panel.click("Corners");
    let depth = undo_depth(&panel.app());
    panel.click("Relative");
    assert_eq!(undo_depth(&panel.app()), depth + 1, "one undo step");
    let n = panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(r)).unwrap().clone();
    assert!(vectorcraft_doc::LiveCorners::of(&n).unwrap().radii_relative());
    // A plain path selected whole: no corner selected.
    let path = square_path(&mut panel.app(), 200.0);
    panel.app().select_tool("directSelection");
    panel.app().run("select.set", json!({"ids": [path]})).unwrap();
    panel.frame();
    assert!(!panel.shows("Corner") && !panel.shows("Corners"));
}

/// The Corners link opens a pop-up with the corner kind, the radius and the rounding of the
/// Direct-Selected corners. A radius typed there, or a kind or rounding picked, sets the three
/// picked corners and leaves the fourth as it is, each in one undo step.
#[test]
fn the_corners_link_opens_the_settings_of_the_picked_corners() {
    let mut app = new_app();
    let id = square_path(&mut app, 50.0);
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 0], [0, 1], [0, 2]], "mode": "set"})).unwrap();
    let mut panel = Panel::new(app, show);
    assert!(!panel.shows("Relative") && !panel.shows("Chamfer"), "closed");
    panel.click("Corners");
    for name in ["Round", "Inverted Round", "Chamfer", "Radius", "Relative", "Absolute"] {
        assert!(panel.shows(name), "the pop-up has {name}");
    }
    let depth = undo_depth(&panel.app());
    panel.type_into("Radius", "18");
    assert_eq!(undo_depth(&panel.app()), depth + 1, "one undo step");
    let (round, chamfer) = (craft_geom::shapes::CornerKind::Round, craft_geom::shapes::CornerKind::Chamfer);
    assert_eq!(path_corners(&panel.app(), id), vec![(18.0, round), (18.0, round), (18.0, round), (0.0, round)]);
    // A kind, picked in the pop-up.
    panel.click("Chamfer");
    assert_eq!(undo_depth(&panel.app()), depth + 2, "one undo step");
    assert_eq!(path_corners(&panel.app(), id), vec![(18.0, chamfer), (18.0, chamfer), (18.0, chamfer), (0.0, round)]);
    // Relative rounding, for the path the corners are on.
    panel.click("Relative");
    assert_eq!(undo_depth(&panel.app()), depth + 3, "one undo step");
    let n = panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    assert!(vectorcraft_doc::LiveCorners::of(&n).unwrap().radii_relative());
}

#[test]
fn properties_remove_effect_requires_the_whole_symbol_instance() {
    let mut app = new_app();
    let left = rect(&mut app, 20.0, 20.0, 20.0, 20.0);
    let right = rect(&mut app, 60.0, 20.0, 20.0, 20.0);
    let instance = app.run("symbol.new", json!({"type": "dynamic", "ids": [left, right]})).unwrap()["id"].clone();
    let node = vectorcraft_doc::NodeId(instance.as_u64().unwrap());
    app.run("effect.apply", json!({"ids": [instance], "effect": "stylize.dropShadow"})).unwrap();
    app.run("symbol.instance.selectPart", json!({"id": instance, "path": [0]})).unwrap();
    let mut panel = Panel::new(app, show);
    let effects = |panel: &Panel| panel.app().session.active().unwrap().doc.node(node).unwrap().appearance.effects.len();
    let depth = undo_depth(&panel.app());

    assert_eq!(effects(&panel), 1);
    panel.click("Remove Effect");
    assert_eq!((effects(&panel), undo_depth(&panel.app())), (1, depth), "a part cannot remove the whole instance’s effect");
    assert!(!panel.enabled("Remove Effect"));
    assert!(panel.shows("Appearance panel"), "Appearance remains available for inspection");

    panel.app().run("select.set", json!({"ids": [instance]})).unwrap();
    panel.frame();
    assert!(panel.enabled("Remove Effect"));
    panel.click("Remove Effect");
    assert_eq!((effects(&panel), undo_depth(&panel.app())), (0, depth + 1));
}

/// The Properties panel with the Transform panel below it, as when both are open.
fn properties_and_transform(app: &mut VectorcraftApp, ui: &mut Ui) {
    show(app, ui);
    ui.separator();
    crate::panels::transform::show(app, ui);
}

/// A panel (or panels) drawn in a test frame.
type Draw = fn(&mut VectorcraftApp, &mut Ui);

fn near(a: craft_geom::Point, b: craft_geom::Point) -> bool {
    (a - b).hypot() < 1e-6
}

/// #4285: with the locator's top-left square chosen, a rotation typed in the Properties panel's
/// Transform section turns the selection about the box's top-left corner, as the Transform panel
/// does: on a plain rectangle, on one already turned 30°, and with the Transform panel open too.
#[test]
fn a_typed_rotation_turns_about_the_reference_point() {
    // (case, the angle the rectangle starts at, the panels, the angle typed)
    let cases: [(&str, f64, Draw, &str); 4] = [
        ("section", 0.0, transform_section, "45"),
        ("panel", 0.0, show, "45"),
        ("turned 30°", 30.0, transform_section, "60"),
        ("with the Transform panel", 0.0, properties_and_transform, "45"),
    ];
    for (case, start, draw, value) in cases {
        let mut panel = Panel::new(reference_setup(&[("object.rotate", json!({"angle": start}))]), draw);
        assert_eq!(panel.app().ui.transform_panel.reference_point, 0, "{case}: the locator's choice");
        let corner = panel.app().selection_box().unwrap().reference_point(0);
        panel.type_into("Rotate", value);
        let mut app = panel.app();
        let bx = app.selection_box().unwrap();
        assert!((bx.angle - value.parse::<f64>().unwrap()).abs() < 1e-6, "{case}: turned to {}", bx.angle);
        assert!(near(bx.reference_point(0), corner), "{case}: the top-left corner {corner:?} moved to {:?}", bx.reference_point(0));
    }
}

/// #4285: the flip buttons mirror the selection about the chosen reference point: with the
/// top-left square, across the box's left edge (left-right) or top edge (top-bottom).
#[test]
fn the_flip_buttons_mirror_about_the_reference_point() {
    for (button, want) in [("Flip Along Horizontal Axis", (0.0, 100.0, 100.0, 160.0)), ("Flip Along Vertical Axis", (100.0, 40.0, 200.0, 100.0))] {
        let mut panel = Panel::new(reference_setup(&[]), transform_section);
        panel.click(button);
        let r = panel.app().selection_box().unwrap().rect;
        let got = (r.x0, r.y0, r.x1, r.y1);
        assert!([got.0 - want.0, got.1 - want.1, got.2 - want.2, got.3 - want.3].iter().all(|d| d.abs() < 1e-6), "{button}: {got:?}, want {want:?}");
    }
}

/// While the bounding box is turned, the flip buttons mirror the selection along the page's axes about
/// the reference point of the box square to the page, which X and Y show, and the bounding box flips
/// with it. The flip commands do the same without a basis, and with `"box"` mirror along the bounding box,
/// which keeps its angle.
#[test]
fn the_flip_buttons_follow_the_page_while_the_box_is_turned() {
    let turned = || reference_setup(&[("object.rotate", json!({"angle": 30}))]);
    let before = turned().selection_page_box().unwrap();
    let (at, c) = (before.reference_point(0), before.center());
    for (button, want) in [
        ("Flip Along Horizontal Axis", craft_geom::Point::new(2.0 * at.x - c.x, c.y)),
        ("Flip Along Vertical Axis", craft_geom::Point::new(c.x, 2.0 * at.y - c.y)),
    ] {
        let mut panel = Panel::new(turned(), transform_section);
        panel.click(button);
        let b = panel.app().selection_box().unwrap();
        assert!(near(b.center(), want) && (b.angle + 30.0).abs() < 1e-6, "{button}: {b:?}, want the center at {want:?}");
    }
    for flip in ["ui.transform.flipHorizontal", "ui.transform.flipVertical"] {
        for (params, angle) in [(json!({}), -30.0), (json!({"basis": null}), -30.0), (json!({"basis": "box"}), 30.0)] {
            let mut app = turned();
            let was = app.selection_box().unwrap().center();
            app.run(flip, params.clone()).unwrap();
            let b = app.selection_box().unwrap();
            assert!(!near(b.center(), was) && (b.angle - angle).abs() < 1e-6, "{flip} {params}: {b:?}");
        }
        assert!(turned().run(flip, json!({"basis": "turned"})).is_err(), "{flip} with an unknown basis");
    }
}

/// With Use Registration Point for Symbol on, one symbol instance turns about its symbol's
/// registration point (here the bottom-right one) whatever the locator shows: the locator
/// follows the registration point.
#[test]
fn a_symbol_instance_turns_about_its_registration_point() {
    let mut app = reference_setup(&[]);
    let id = app.run("symbol.new", json!({"name": "Corner", "registration": 8})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.session.prefs.use_registration_point_for_symbol = true;
    let mut panel = Panel::new(app, transform_section);
    panel.type_into("Rotate", "45");
    let mut app = panel.app();
    let bx = app.selection_box().unwrap();
    assert!((bx.angle - 45.0).abs() < 1e-6, "turned to {}", bx.angle);
    assert!(near(bx.reference_point(8), craft_geom::Point::new(200.0, 160.0)), "the registration point moved to {:?}", bx.reference_point(8));
}

/// With nothing selected the panel's heading is No Selection and "Document" appears once, as the
/// Document section's title, not also as the heading above it.
#[test]
fn nothing_selected_shows_document_once() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.frame();
    assert!(panel.shows("No Selection"));
    let documents = panel.texts().iter().filter(|(text, _)| text == "Document").count();
    assert_eq!(documents, 1, "\"Document\" is shown once");
}

/// Ruler guides selected on their own (a click on one) show a Guides heading and a Transform
/// section, where X moves the vertical ones and Y the horizontal ones; with art selected too, the
/// panel shows the art's sections.
#[test]
fn selected_guides_show_their_position_in_a_transform_section() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let v = app.run("guide.add", json!({"vertical": true, "pos": 30})).unwrap()["index"].as_u64().unwrap();
    let h = app.run("guide.add", json!({"vertical": false, "pos": 20})).unwrap()["index"].as_u64().unwrap();
    let pos = |panel: &Panel, i: u64| panel.app().session.doc().unwrap().doc.ruler_guides()[i as usize].pos;
    let mut panel = Panel::new(app, show);
    for (index, name, before) in [(v, "X", 30.0), (h, "Y", 20.0)] {
        panel.app().run("guide.select", json!({"indexes": [index]})).unwrap();
        panel.frame();
        for shown in ["Guides", "Transform", "X", "Y"] {
            assert!(panel.shows(shown), "{shown:?}");
        }
        assert!(!panel.shows("Document"));
        panel.click(name);
        panel.key(Key::ArrowUp, Modifiers::NONE);
        panel.click("Guides");
        assert_eq!((pos(&panel, index) - before).abs(), 1.0, "{name} moves the selected guide");
    }
    // A guide and a rectangle: the rectangle's sections.
    let id = rect(&mut panel.app(), 10.0, 10.0, 30.0, 40.0);
    panel.app().run("select.set", json!({"ids": [id]})).unwrap();
    panel.app().run("guide.select", json!({"indexes": [v], "toggle": true})).unwrap();
    panel.frame();
    assert!(!panel.shows("Guides") && panel.shows("Width"));
}

/// Ruler guides selected on their own show the Align section, whose buttons line them up as the
/// Align panel's do: Horizontal Align Left moves two vertical guides to the leftmost one.
#[test]
fn selected_guides_show_align_buttons_that_align_them() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let a = app.run("guide.add", json!({"vertical": true, "pos": 30})).unwrap()["index"].as_u64().unwrap();
    let b = app.run("guide.add", json!({"vertical": true, "pos": 80})).unwrap()["index"].as_u64().unwrap();
    let pos = |panel: &Panel, i: u64| panel.app().session.doc().unwrap().doc.ruler_guides()[i as usize].pos;
    let mut panel = Panel::new(app, show);
    // One guide: the section shows, and Align to the selection leaves it where it is.
    panel.app().run("guide.select", json!({"indexes": [b]})).unwrap();
    panel.frame();
    assert!(panel.shows("Guides") && panel.shows("Align"));
    assert!(panel.enabled("Horizontal Align Left"));
    panel.app().run("guide.select", json!({"indexes": [a, b]})).unwrap();
    panel.frame();
    assert!(panel.enabled("Horizontal Align Left"), "guides alone can be aligned");
    panel.click("Horizontal Align Left");
    assert_eq!((pos(&panel, a), pos(&panel, b)), (30.0, 30.0), "both guides at the leftmost one");
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(pos(&panel, b), 80.0, "one undo step");
    // Nothing selected: no Align section.
    panel.app().run("select.none", json!({})).unwrap();
    panel.frame();
    assert!(!panel.shows("Horizontal Align Left"));
}

/// The help page's Objects on Path Options section of the Properties panel shows for an Objects on
/// Path group selected on its own or with other such groups, and not for a plain group, an object
/// or an Objects on Path group selected with another object.
#[test]
fn objects_on_path_groups_show_objects_on_path_options() {
    let mut app = new_app();
    let group = objects_on_path(&mut app, 150.0, 0.0);
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Objects on Path Options") && panel.shows("Pivot") && panel.shows("Rotate"), "one group");
    let other = objects_on_path(&mut panel.app(), 250.0, 0.0);
    panel.app().run("select.set", json!({"ids": [group, other]})).unwrap();
    panel.frame();
    assert!(panel.shows("Objects on Path Options"), "two groups");
    let r = rect(&mut panel.app(), 300.0, 20.0, 40.0, 40.0);
    panel.app().run("select.set", json!({"ids": [group, r]})).unwrap();
    panel.frame();
    assert!(!panel.shows("Objects on Path Options"), "a group and a rectangle");
    panel.app().run("select.set", json!({"ids": [r]})).unwrap();
    panel.frame();
    assert!(!panel.shows("Objects on Path Options"), "a rectangle");
    let s = rect(&mut panel.app(), 340.0, 20.0, 20.0, 20.0);
    panel.app().run("select.set", json!({"ids": [r, s]})).unwrap();
    panel.app().run("object.group", json!({})).unwrap();
    panel.frame();
    assert!(!panel.shows("Objects on Path Options"), "a plain group");
}

/// Two area type frames at `x` 10 and 200 with Dynamic Text on, Word Gap 100% and Line Gap 2 pt, in a new document →
/// their ids.
fn dynamic_text_frames(app: &mut VectorcraftApp) -> (u64, u64) {
    app.run("file.new", json!({"width": 500, "height": 400})).unwrap();
    let mut make = |x: f64| {
        let id = app.run("text.create", json!({"x": x, "y": 10, "text": "Panel\ntext", "area": {"width": 100, "height": 120}})).unwrap()["id"]
            .as_u64()
            .unwrap();
        app.run("type.dynamicText", json!({"ids": [id], "on": true, "lineGap": 2})).unwrap();
        id
    };
    (make(10.0), make(200.0))
}

/// The Word Gap and Line Gap of area type `id` in the active document.
fn block_gaps(app: &VectorcraftApp, id: u64) -> (f64, f64) {
    match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.area.block_gaps(),
        _ => panic!("object {id} is not type"),
    }
}

/// Selects all of the field `name`'s value and types `3+`, leaving it unfinished.
fn type_unfinished(panel: &mut Panel, name: &str) {
    use craft::ui::contract::Role;
    panel.click_role(name, Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("3+");
}

/// A Word Gap or Line Gap typed for one frame and not yet entered is dropped when another frame with the same gap is
/// selected, so it does not reach that frame. With the selection unchanged, the value typed so far is kept.
#[test]
fn dynamic_text_gaps_drop_an_unfinished_value_when_the_selection_changes() {
    use craft::ui::contract::Role;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let (a, b) = dynamic_text_frames(&mut app);
    let mut panel = Panel::new(app, type_sections);
    for (name, gap) in [("Word Gap", 0), ("Line Gap", 1)] {
        let at = |panel: &Panel, id| {
            let gaps = block_gaps(&panel.app(), id);
            [gaps.0, gaps.1][gap]
        };
        let before = (at(&panel, a), at(&panel, b));
        panel.app().run("select.set", json!({"ids": [a]})).unwrap();
        panel.frame();
        type_unfinished(&mut panel, name);
        panel.app().run("select.set", json!({"ids": [b]})).unwrap();
        panel.frame();
        assert_ne!(panel.value_role(name, Role::SPIN_BUTTON).as_deref(), Some("3+"), "{name} drops the value typed for a");
        panel.type_text("1");
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!((at(&panel, a), at(&panel, b)), (before.0, 1.0), "{name}: a keeps its gap, b takes 1, not 3+1");

        // With the selection unchanged, 3+ then 1 gives 4.
        type_unfinished(&mut panel, name);
        panel.frame();
        panel.type_text("1");
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!(at(&panel, b), 4.0, "{name}: an unchanged selection keeps the typed value");
        panel.app().run("type.dynamicText", json!({"ids": [b], "wordGap": 100, "lineGap": 2})).unwrap();
    }
}

/// The type follows a wheel run over Word Gap or Line Gap before the run ends, and the run is one undo step.
#[test]
fn a_wheel_run_on_a_dynamic_text_gap_shows_in_the_type_as_it_turns() {
    for (name, turned) in [("Word Gap", (120.0, 2.0)), ("Line Gap", (100.0, 4.0))] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let (a, _) = dynamic_text_frames(&mut app);
        app.run("select.set", json!({"ids": [a]})).unwrap();
        let steps = undo_depth(&app);
        let mut panel = Panel::new(app, type_sections);
        panel.wheel_field(name, 2);
        assert_eq!(block_gaps(&panel.app(), a), turned, "{name} shows before the run ends");
        assert_eq!(undo_depth(&panel.app()), steps, "{name}: the run is not over");
        panel.end_wheel();
        assert_eq!(block_gaps(&panel.app(), a), turned, "{name} keeps the value");
        assert_eq!(undo_depth(&panel.app()), steps + 1, "{name} is one undo step");
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(block_gaps(&panel.app(), a), (100.0, 2.0), "{name}");
    }
}

/// A step arrow of Word Gap takes no focus, so a click on it leaves a Line Gap typed and not yet entered in its field.
/// Both values stay, each as its own undo step, and Enter in Line Gap adds no third one.
#[test]
fn stepping_word_gap_keeps_a_line_gap_being_typed() {
    use craft::ui::contract::Role;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let (a, _) = dynamic_text_frames(&mut app);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let steps = undo_depth(&app);
    let mut panel = Panel::new(app, type_sections);
    panel.click_role("Line Gap", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("4");
    let shown = |panel: &Panel| {
        let app = panel.app();
        (block_gaps(&app, a), undo_depth(&app))
    };
    assert_eq!(shown(&panel), ((100.0, 4.0), steps), "the typed gap shows");
    panel.click_part("Word Gap", craft::ui::text::NumberField::STEP_UP, Modifiers::NONE);
    let ((word, line), depth) = shown(&panel);
    assert!(word > 100.0, "Word Gap steps up: {word}");
    assert_eq!((line, depth), (4.0, steps + 2), "Line Gap keeps its typed value as a step of its own");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(shown(&panel), ((word, 4.0), steps + 2), "Enter changes nothing more");
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(block_gaps(&panel.app(), a), (100.0, 4.0), "Undo takes back Word Gap alone");
    assert!(!panel.app().session.in_interaction(), "no preview is open");
}

/// The gap fields' unfinished value follows the area type frames Dynamic Text changes, not the selected objects: a
/// rectangle added to the selection keeps it, and a frame moved into a selected group drops it.
#[test]
fn dynamic_text_gaps_keep_an_unfinished_value_while_the_frames_stay_the_same() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let (a, b) = dynamic_text_frames(&mut app);
    let square = app.run("shape.rectangle", json!({"x": 10, "y": 300, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut panel = Panel::new(app, type_sections);
    type_unfinished(&mut panel, "Word Gap");
    panel.app().run("select.set", json!({"ids": [a, square]})).unwrap();
    panel.frame();
    panel.type_text("1");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(block_gaps(&panel.app(), a).0, 4.0, "the same frame keeps the typed value: 3+1");

    // b and a group holding a, selected; a third frame moved into the group while a value is typed.
    let c = {
        let mut app = panel.app();
        app.run("type.dynamicText", json!({"ids": [a], "wordGap": 100})).unwrap();
        let c = app.run("text.create", json!({"x": 10, "y": 150, "text": "Panel\ntext", "area": {"width": 100, "height": 120}})).unwrap()["id"]
            .as_u64()
            .unwrap();
        app.run("type.dynamicText", json!({"ids": [c], "on": true, "lineGap": 2})).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        let group = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [b, group]})).unwrap();
        c
    };
    panel.frame();
    type_unfinished(&mut panel, "Word Gap");
    let selected = panel.app().session.active().unwrap().selection.objects.clone();
    let group = selected[1].0;
    panel.app().run("layer.move", json!({"id": c, "target": group, "place": "inside"})).unwrap();
    assert_eq!(panel.app().session.active().unwrap().selection.objects, selected, "b and the group stay selected");
    panel.frame();
    panel.type_text("1");
    panel.key(Key::Enter, Modifiers::NONE);
    let gaps = [a, b, c].map(|id| block_gaps(&panel.app(), id).0);
    assert_eq!(gaps, [1.0; 3], "all three frames take 1%, not 3+1");
}

/// A Word Gap typed in one document and not yet entered is dropped when another document whose frame has the same id
/// and the same gap becomes active, and when File › Revert restores the frame.
#[test]
fn dynamic_text_gaps_drop_an_unfinished_value_in_another_document_or_after_revert() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let (a, _) = dynamic_text_frames(&mut app);
    let (other, _) = dynamic_text_frames(&mut app);
    assert_eq!(other, a, "both documents' first frames have the same id");
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut panel = Panel::new(app, type_sections);
    type_unfinished(&mut panel, "Word Gap");
    panel.app().run("document.activate", json!({"index": 1})).unwrap();
    panel.app().run("select.set", json!({"ids": [a]})).unwrap();
    panel.frame();
    panel.type_text("1");
    panel.key(Key::Enter, Modifiers::NONE);
    let word_gap = |panel: &mut Panel, index: u64| {
        panel.app().run("document.activate", json!({"index": index})).unwrap();
        block_gaps(&panel.app(), a).0
    };
    assert_eq!((word_gap(&mut panel, 0), word_gap(&mut panel, 1)), (100.0, 1.0), "the other document's frame takes 1%, not 3+1");

    // The second document, saved, then changed so that Revert has something to undo.
    let dir = vectorcraft_testkit::TempDir::new("dynamic-text-revert");
    {
        let mut app = panel.app();
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("type.dynamicText", json!({"ids": [a], "wordGap": 100})).unwrap();
        app.run("file.saveAs", json!({"path": dir.join("Dynamic Text.vectorcraft")})).unwrap();
        app.run("shape.rectangle", json!({"x": 100, "y": 300, "width": 20, "height": 20})).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
    }
    panel.frame();
    type_unfinished(&mut panel, "Word Gap");
    panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
    panel.app().run("select.set", json!({"ids": [a]})).unwrap();
    panel.frame();
    panel.type_text("1");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(block_gaps(&panel.app(), a).0, 1.0, "Revert drops the unfinished value");
}

/// A Word Gap typed and not yet entered is dropped when Undo takes its frame away and a new frame with the same gap
/// takes the undone frame's id.
#[test]
fn dynamic_text_gaps_drop_an_unfinished_value_when_a_new_frame_takes_an_undone_frames_id() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let (_, b) = dynamic_text_frames(&mut app);
    app.run("select.set", json!({"ids": [b]})).unwrap();
    let mut panel = Panel::new(app, type_sections);
    type_unfinished(&mut panel, "Word Gap");
    let again = {
        let mut app = panel.app();
        // Undo Dynamic Text, then the frame itself.
        app.run("edit.undo", json!({})).unwrap();
        app.run("edit.undo", json!({})).unwrap();
        let id = app.run("text.create", json!({"x": 200, "y": 10, "text": "Panel\ntext", "area": {"width": 100, "height": 120}})).unwrap()["id"]
            .as_u64()
            .unwrap();
        app.run("type.dynamicText", json!({"ids": [id], "on": true, "lineGap": 2})).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        id
    };
    assert_eq!(again, b, "the new frame takes the undone frame's id");
    panel.frame();
    panel.type_text("1");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(block_gaps(&panel.app(), again).0, 1.0, "the new frame takes 1%, not 3+1");
}

/// A Word Gap typed for a duplicated frame in a preview and not yet entered is dropped when canceling the preview
/// takes the copy away and a new copy with the same gap takes its id.
#[test]
fn dynamic_text_gaps_drop_an_unfinished_value_when_a_new_frame_takes_a_canceled_previews_frame_id() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let (_, b) = dynamic_text_frames(&mut app);
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.session.begin_interaction("Duplicate").unwrap();
    app.session.preview("edit.duplicate", &json!({})).unwrap();
    let copy = app.session.active().unwrap().selection.objects.clone();
    assert!(copy.len() == 1 && copy[0].0 != b, "the preview selects the copy");
    let mut panel = Panel::new(app, type_sections);
    type_unfinished(&mut panel, "Word Gap");
    {
        let mut app = panel.app();
        let rollbacks = app.session.active().unwrap().rollbacks;
        app.session.cancel_interaction().unwrap();
        assert!(app.session.active().unwrap().rollbacks > rollbacks, "canceling the preview advances the rollback count");
        app.run("edit.duplicate", json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().selection.objects, copy, "the new copy takes the canceled copy's id");
    }
    panel.frame();
    panel.type_text("1");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(block_gaps(&panel.app(), copy[0].0).0, 1.0, "the new copy takes 1%, not 3+1");
}

#[test]
fn canceled_property_corner_kind_keeps_the_selected_anchors_and_undo() {
    use craft::ui::contract::Role;
    use craft_geom::shapes::CornerKind;
    use vectorcraft_doc::{LiveCorners, NodeId};

    let mut app = new_app();
    let id = app.run("shape.star", json!({"cx": 200, "cy": 150, "radius1": 80, "radius2": 40})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.room(egui::vec2(420.0, 920.0));
    panel.type_into("Corner Radius", "6");
    let original = panel.app().session.active().unwrap().doc.clone();
    let original_corners = LiveCorners::of(original.node(NodeId(id)).unwrap()).unwrap();
    assert_eq!(original_corners.radius(2), 6.0);
    assert_eq!(original_corners.kind(2), CornerKind::Round);
    let undo = undo_depth(&panel.app());

    panel.click_role("Corner", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    assert!(panel.app().session.active().unwrap().doc == original, "highlighting a kind leaves the star as it was");
    panel.key(Key::Escape, Modifiers::NONE);
    assert!(panel.app().session.active().unwrap().doc == original);
    assert_eq!(undo_depth(&panel.app()), undo);

    panel.click_role("Corner", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.key(Key::Enter, Modifiers::NONE);
    {
        let app = panel.app();
        let doc = &app.session.active().unwrap().doc;
        let corners = LiveCorners::of(doc.node(NodeId(id)).unwrap()).unwrap();
        assert_eq!(corners.kind(2), CornerKind::ALL[1]);
        for corner in [0, 1, 3, 4, 5, 6, 7, 8, 9] {
            assert_eq!(corners.kind(corner), original_corners.kind(corner));
        }
        assert_eq!(corners.radius(2), 6.0);
        assert_eq!(undo_depth(&app), undo + 1);
    }
    panel.app().run("edit.undo", json!({})).unwrap();
    assert!(panel.app().session.active().unwrap().doc == original);
}

#[test]
fn select_by_path_properties_edits_the_saved_dialog_option() {
    use vectorcraft_tools::select_by_path::{ID, IGNORE_FILL_AREAS};

    let mut app = new_app();
    app.select_tool(ID);
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Ignore Fill Areas") && panel.shows("Tool Options…"));
    assert_eq!(panel.app().session.tool_options_of(ID)[IGNORE_FILL_AREAS], json!(false));
    panel.click("Ignore Fill Areas");
    assert_eq!(panel.app().session.tool_options_of(ID)[IGNORE_FILL_AREAS], json!(true));
    panel.app().select_tool("selection");
    panel.frame();
    assert!(!panel.shows("Ignore Fill Areas"));
    panel.app().select_tool(ID);
    panel.frame();
    assert!(panel.shows("Ignore Fill Areas"));
    assert_eq!(panel.app().session.tool_options_of(ID)[IGNORE_FILL_AREAS], json!(true));
}

#[test]
fn scallop_tool_options_show_in_properties_with_nothing_selected() {
    let mut app = new_app();
    app.select_tool("scallop");
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Width") && panel.shows("Complexity") && panel.shows("Tool Options…"));
    let height = panel.app().session.tool_options_of("scallop")["height"].clone();
    panel.type_into("Width", "80");
    panel.type_into("Complexity", "7");
    panel.type_into("Intensity", "30");
    let opts = panel.app().session.tool_options_of("scallop");
    assert_eq!(opts["width"].as_f64(), Some(80.0), "{opts}");
    assert_eq!(opts["complexity"].as_f64(), Some(7.0), "{opts}");
    assert!((opts["intensity"].as_f64().unwrap() - 0.3).abs() < 1e-9, "the percentage is kept as a fraction: {opts}");
    assert_eq!(opts["height"], height, "only the field entered changes");
    panel.type_into("Height", "65");
    let opts = panel.app().session.tool_options_of("scallop");
    assert_eq!(opts["height"].as_f64(), Some(65.0), "{opts}");
    assert_eq!(opts["width"].as_f64(), Some(80.0), "committing Height preserves Width");
    // The Global Brush Dimensions are shared, so another Liquify tool brushes at the new width.
    assert_eq!(panel.app().session.tool_options_of("bloat")["width"].as_f64(), Some(80.0));
    // A value typed and canceled with Escape sets nothing.
    panel.focus("Width");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("120");
    panel.key(Key::Escape, Modifiers::NONE);
    assert_eq!(panel.app().session.tool_options_of("scallop")["width"].as_f64(), Some(80.0), "Escape keeps the width");
    // Pen pressure sets the intensity of each dab, so the field is dimmed, as in the dialog.
    assert!(panel.enabled("Intensity"));
    panel.app().run("tool.setOption", json!({"key": "usePressure", "value": true})).unwrap();
    panel.frame();
    assert!(!panel.enabled("Intensity"), "Use Pressure Pen dims Intensity");
}

#[test]
fn liquify_intensity_relative_edits_start_at_the_displayed_percentage() {
    use craft::ui::contract::Role;

    let mut app = new_app();
    app.select_tool("scallop");
    app.run("tool.setOption", json!({"key": "intensity", "value": 0.125})).unwrap();
    let mut panel = Panel::new(app, show);
    assert_eq!(panel.value_role("Intensity", Role::SPIN_BUTTON).as_deref(), Some("13%"), "12.5% displays as 13%");
    panel.type_into("Intensity", "+1");
    assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"].as_f64(), Some(0.14));
    panel.app().run("tool.setOption", json!({"key": "intensity", "value": 0.125})).unwrap();
    panel.type_into("Intensity", "+0");
    assert_eq!(
        panel.app().session.tool_options_of("scallop")["intensity"].as_f64(),
        Some(0.125),
        "a result equal to the shown value keeps the option"
    );
}

#[test]
fn liquify_width_scrub_changes_the_brush_only_on_commit() {
    use craft::ui::contract::Role;
    use craft::ui::runtime::env::{ScrubDrags, with_env};

    fn show_scrub(app: &mut VectorcraftApp, ui: &mut Ui) {
        with_env(
            ui,
            |env| {
                env.values.set(ScrubDrags::LabelOnly);
            },
            |ui| show(app, ui),
        );
    }

    let mut app = new_app();
    app.select_tool("scallop");
    let mut panel = Panel::new(app, show_scrub);
    let width = |app: &VectorcraftApp| app.session.tool_options_of("scallop")["width"].as_f64().unwrap();
    let before = width(&panel.app());
    let movement = egui::vec2(30.0, 0.0);

    panel.drag_hold_role("Width", Role::LABEL, movement);
    assert_eq!(width(&panel.app()), before, "a scrub in progress leaves the brush width alone");
    panel.key(Key::Escape, Modifiers::NONE);
    panel.release();
    assert_eq!(width(&panel.app()), before, "Escape cancels the scrub");

    panel.drag_hold_role("Width", Role::LABEL, movement);
    assert_eq!(width(&panel.app()), before);
    panel.release();
    assert!(width(&panel.app()) > before, "releasing the scrub commits the new width");
}

#[test]
fn a_liquify_value_typed_for_one_tool_is_dropped_when_another_becomes_active() {
    let mut app = new_app();
    app.select_tool("scallop");
    let mut panel = Panel::new(app, show);
    let before = panel.app().session.tool_options_of("crystallize")["complexity"].clone();
    let scallop_before = panel.app().session.tool_options_of("scallop")["complexity"].clone();
    panel.focus("Complexity");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("9");
    panel.app().select_tool("crystallize");
    panel.frame();
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(panel.app().session.tool_options_of("crystallize")["complexity"], before, "Scallop's draft is not set on Crystallize");
    assert_eq!(panel.app().session.tool_options_of("scallop")["complexity"], scallop_before, "switching tools does not set the draft on Scallop");
}

#[test]
fn a_liquify_intensity_draft_is_dropped_when_use_pressure_pen_is_enabled() {
    let mut app = new_app();
    app.select_tool("scallop");
    let mut panel = Panel::new(app, show);
    let before = panel.app().session.tool_options_of("scallop")["intensity"].clone();
    panel.focus("Intensity");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("73");
    panel.app().run("tool.setOption", json!({"key": "usePressure", "value": true})).unwrap();
    panel.frame();
    panel.frame();
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"], before, "enabling pressure preserves the saved intensity");
    assert!(!panel.enabled("Intensity"), "Use Pressure Pen disables Intensity");
    panel.app().run("tool.setOption", json!({"key": "usePressure", "value": false})).unwrap();
    panel.frame();
    panel.focus("Intensity");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"], before, "the draft does not come back with the field");
}

#[test]
fn typed_liquify_intensity_is_dropped_when_the_saved_fraction_changes_under_the_same_percentage() {
    let mut app = new_app();
    app.select_tool("scallop");
    app.run("tool.setOption", json!({"key": "intensity", "value": 0.304})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.focus("Intensity");
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("73");
    panel.app().run("tool.setOption", json!({"key": "intensity", "value": 0.301})).unwrap();
    panel.frame();
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"].as_f64(), Some(0.301), "the newer saved value stays");
}

#[test]
fn liquify_intensity_entered_is_compared_with_the_stored_fraction() {
    let mut app = new_app();
    app.select_tool("scallop");
    // 30.4% shows as 30%; entering 30 still sets 30%.
    app.run("tool.setOption", json!({"key": "intensity", "value": 0.304})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.type_into("Intensity", "30");
    let intensity = panel.app().session.tool_options_of("scallop")["intensity"].as_f64().unwrap();
    assert!((intensity - 0.3).abs() < 1e-9, "{intensity}");
}

#[test]
fn liquify_intensity_entered_rounds_to_a_whole_percentage() {
    let mut app = new_app();
    app.select_tool("scallop");
    let mut panel = Panel::new(app, show);
    for (typed, stored) in [("31.4", 0.31), ("31.6", 0.32)] {
        panel.type_into("Intensity", &crate::tests::regional_text(typed));
        let intensity = panel.app().session.tool_options_of("scallop")["intensity"].as_f64().unwrap();
        assert!((intensity - stored).abs() < 1e-9, "{typed}: {intensity}");
    }
}

#[test]
fn liquify_intensity_alt_wheel_steps_by_one_whole_percentage_point() {
    use craft::ui::contract::Role;

    let mut app = new_app();
    app.select_tool("scallop");
    app.run("tool.setOption", json!({"key": "intensity", "value": 0.5})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.click_role("Intensity", Role::SPIN_BUTTON);
    assert!(panel.focused_role("Intensity", Role::SPIN_BUTTON));
    let at = panel.rect_role("Intensity", Role::SPIN_BUTTON).center();
    let mut notch = craft::ui::testing::pointer::wheel_lines(1.0);
    if let Event::MouseWheel { modifiers, .. } = &mut notch {
        *modifiers = Modifiers::ALT;
    }
    panel.frame_with(vec![Event::PointerMoved(at), notch]);
    assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"].as_f64(), Some(0.5), "nothing is set until the wheel ends");
    panel.end_wheel();
    assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"].as_f64(), Some(0.51));
}

#[test]
fn liquify_intensity_set_by_a_screen_reader_is_a_whole_percentage() {
    use craft::ui::contract::Role;
    use craft::ui::testing::focus::AccessActionKind;

    let mut app = new_app();
    app.select_tool("scallop");
    let mut panel = Panel::new(app, show);
    for (asked, stored) in [(33.4, 0.33), (33.6, 0.34)] {
        panel.access_role("Intensity", Role::SPIN_BUTTON, AccessActionKind::SetValue(asked));
        assert_eq!(panel.app().session.tool_options_of("scallop")["intensity"].as_f64(), Some(stored), "the stored value is the one shown");
    }
}

#[test]
fn eyedropper_tool_options_expose_the_sample_size_and_independent_attribute_trees() {
    let mut app = new_app();
    app.select_tool("eyedropper");
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Raster Sample Size") && panel.shows("Tool Options…"));
    assert!(!panel.shows("Transparency, Focal Fill, Eyedropper Picks Up"));
    panel.click("Raster Sample Size");
    panel.click("3 x 3 Average");
    assert_eq!(panel.app().session.prefs.eyedropper.sample_size, 3);
    let before = panel.app().session.prefs.eyedropper;
    panel.click("Appearance Options, Eyedropper Picks Up");
    panel.frame();
    assert!(panel.shows("Transparency, Focal Fill, Eyedropper Picks Up"));
    assert!(!panel.shows("Transparency, Focal Fill, Eyedropper Applies"));
    assert_eq!(panel.app().session.prefs.eyedropper, before);
    panel.click("Color, Focal Fill, Eyedropper Picks Up");
    let current = panel.app().session.prefs.eyedropper;
    assert_ne!(current.pick_up.appearance.fill.color, before.pick_up.appearance.fill.color);
    assert_eq!(current.apply, before.apply);

    panel.app().run("eyedropper.setOptions", json!({"sampleSize": 5})).unwrap();
    panel.frame();
    assert_eq!(panel.value("Raster Sample Size").as_deref(), Some("5 x 5 Average"));
    panel.app().select_tool("pen");
    panel.frame();
    assert!(!panel.shows("Raster Sample Size") && !panel.shows("Tool Options…"));
}

#[test]
fn twirl_tool_options_show_its_twirl_rate_and_no_complexity() {
    let mut app = new_app();
    app.select_tool("twirl");
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("Twirl Rate") && !panel.shows("Complexity"));
    panel.type_into("Twirl Rate", "-90");
    assert_eq!(panel.app().session.tool_options_of("twirl")["rate"].as_f64(), Some(-90.0));
}

#[test]
fn circle_and_trim_tool_options_show_and_edit_existing_settings() {
    let mut app = new_app();
    app.select_tool(vectorcraft_tools::circle::ID);
    let mut panel = Panel::new(app, show);
    assert!(panel.shows("From Center") && panel.shows("Round Sizes") && panel.shows("Tool Options…"));
    assert!(!panel.shows("Size:"));
    panel.click("From Center");
    panel.frame();
    assert_eq!(panel.app().session.tool_options()["fromCenter"], json!(true));
    assert!(panel.shows("Size:"));
    panel.click("Size:");
    panel.frame();
    panel.click("Diameter");
    assert_eq!(panel.app().session.tool_options()["centerSize"], json!("diameter"));
    panel.click("Round Sizes");
    assert_eq!(panel.app().session.tool_options()["roundSizes"], json!(true));

    panel.app().select_tool(vectorcraft_tools::addons::trim::ID);
    panel.frame();
    assert!(panel.shows("Join") && panel.shows("Tool Options…"));
    assert!(!panel.shows("From Center") && !panel.shows("Round Sizes"));
    let join = panel.app().session.tool_options()["join"].as_bool().unwrap();
    panel.click("Join");
    assert_eq!(panel.app().session.tool_options()["join"], json!(!join));
}

#[test]
fn tool_options_section_follows_the_active_tool_and_the_selection() {
    let mut app = new_app();
    app.select_tool("paintbrush");
    let mut panel = Panel::new(app, show);
    // A tool whose options are a dialog: the button alone.
    assert!(panel.shows("Tool Options…") && !panel.shows("Intensity"));
    panel.app().select_tool("pen");
    panel.frame();
    assert!(!panel.shows("Tool Options…"), "the Pen tool has no Tool Options");
    panel.app().select_tool("scallop");
    panel.frame();
    assert!(panel.shows("Complexity"));
    let id = rect(&mut panel.app(), 20.0, 20.0, 40.0, 40.0);
    panel.app().run("select.set", json!({"ids": [id]})).unwrap();
    panel.frame();
    assert!(!panel.shows("Tool Options…") && !panel.shows("Complexity"), "a selection shows its own sections");
    panel.app().run("select.set", json!({"ids": []})).unwrap();
    let guide = panel.app().run("guide.add", json!({"vertical": true, "pos": 30})).unwrap()["index"].clone();
    panel.app().run("guide.select", json!({"indexes": [guide]})).unwrap();
    panel.frame();
    assert!(panel.shows("Guides") && !panel.shows("Tool Options…"), "a selected ruler guide shows its own sections");
}

#[test]
fn a_selected_slice_hides_tool_options_but_keeps_document_sections() {
    let mut app = new_app();
    let id = app.run("object.slice.create", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("object.slice.select", json!({"slices": [id]})).unwrap();
    app.select_tool("scallop");
    assert_eq!(app.session.tool_id(), "scallop");
    let selection = &app.session.active().unwrap().selection;
    assert!(!selection.slices.is_empty() && selection.objects.is_empty());

    let panel = Panel::new(app, show);
    assert!(!panel.shows("Tool Options…"));
    assert!(panel.shows("Document"));
}
