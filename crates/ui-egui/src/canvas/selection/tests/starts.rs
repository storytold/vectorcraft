//! Selection & Anchor Display › Mark the First Anchor of Selected Paths: which anchors get the ring, and the ring itself.

use vectorcraft_tools::{PointerEvent, PointerKind, ToolKey};

use super::*;

/// The first and the last anchor of the open path of [`open_path`].
const ENDS: [Point; 2] = [Point::new(40.0, 100.0), Point::new(160.0, 100.0)];

fn marked_app() -> VectorcraftApp {
    let mut app = blank();
    app.session.prefs.mark_path_start = true;
    app
}

/// An open path from the first of [`ENDS`] to the last, selected.
fn open_path(app: &mut VectorcraftApp) -> NodeId {
    id_of(&app.run("path.create", json!({"d": "M40 100 L100 60 L160 100"})).unwrap())
}

/// The anchors that get the ring now, with the active tool as it is.
fn starts(app: &mut VectorcraftApp) -> Vec<Point> {
    let continued = continued_end(app, true);
    path_starts(app, app.session.active().unwrap(), continued)
}

fn send(app: &mut VectorcraftApp, kind: PointerKind, at: Point) {
    let view = app.view_info();
    app.session.pointer(&PointerEvent::new(kind, at.x, at.y), view).unwrap();
}

#[test]
fn the_first_anchor_of_each_selected_path_is_marked_with_the_preference_on() {
    let mut app = blank();
    let two = id_of(&app.run("path.create", json!({"d": "M40 40 L100 40 L100 90 M200 200 L250 200 L250 250 Z"})).unwrap());
    assert_eq!(starts(&mut app), [], "off by default");
    app.session.prefs.mark_path_start = true;
    let firsts = [Point::new(40.0, 40.0), Point::new(200.0, 200.0)];
    assert_eq!(starts(&mut app), firsts, "an open and a closed subpath");
    app.select_tool("directSelection");
    app.session.active_mut().unwrap().selection.anchors.insert(two, [(0, 1)].into());
    assert_eq!(starts(&mut app), firsts, "another anchor of the path is selected");

    app.select_tool("selection");
    let open = open_path(&mut app);
    app.run("select.set", json!({"ids": [two.0, open.0]})).unwrap();
    app.run("object.group", json!({})).unwrap();
    let marked = [firsts[0], firsts[1], ENDS[0]];
    assert_eq!(starts(&mut app), marked, "the paths of a selected group");
    app.session.active_mut().unwrap().selection.objects.push(open);
    assert_eq!(starts(&mut app), marked, "a path selected beside its group has one ring");
    app.run("select.none", json!({})).unwrap();
    assert_eq!(starts(&mut app), [], "nothing is selected");
}

/// A click on an end of an open path with a tool that then draws on from it marks the path's other end.
#[test]
fn a_click_that_takes_an_end_of_a_path_marks_the_other_end() {
    for (tool, selected) in [
        ("pen", false),
        (vectorcraft_tools::addons::smart_pen::ID, false),
        (vectorcraft_tools::quickpen::ID, false),
        ("curvature", true),
        ("lineSegment", false),
        ("arc", false),
        ("threePointArc", false),
    ] {
        for (end, other) in [(ENDS[0], ENDS[1]), (ENDS[1], ENDS[0])] {
            let mut app = marked_app();
            open_path(&mut app);
            if !selected {
                app.run("select.none", json!({})).unwrap();
            }
            app.select_tool(tool);
            assert_eq!(app.session.tool_id(), tool);
            app.session.set_tool_option("join", &json!(true));
            send(&mut app, PointerKind::Down, end);
            send(&mut app, PointerKind::Up, end);
            assert_eq!(starts(&mut app), [other], "{tool} from {end:?}");
        }
    }
}

#[test]
fn a_curvature_draft_marks_its_first_anchor_when_that_anchor_is_selected() {
    let mut app = marked_app();
    app.select_tool("curvature");
    for end in ENDS {
        send(&mut app, PointerKind::Down, end);
        send(&mut app, PointerKind::Up, end);
    }
    let id = app.session.active().unwrap().selection.objects[0];
    app.run("select.anchors", json!({"id": id.0, "anchors": [[0, 0]]})).unwrap();
    assert_eq!(starts(&mut app), [ENDS[0]]);

    let next = Point::new(210.0, 170.0);
    send(&mut app, PointerKind::Down, next);
    send(&mut app, PointerKind::Up, next);
    let path = app.session.active().unwrap().doc.node(id).unwrap().path_data().unwrap();
    let points: Vec<_> = path.subpaths[0].anchors.iter().map(|a| a.p).collect();
    assert_eq!(points, [ENDS[0], ENDS[1], next]);
}

/// The other end stays marked while a stroke, a line or an arc is drawn from an end, before and after its first preview.
#[test]
fn a_drag_from_an_end_of_a_path_marks_the_other_end() {
    for (tool, join) in [("pencil", false), ("pencil", true), ("paintbrush", false), ("paintbrush", true), ("lineSegment", true), ("arc", true)] {
        for (end, other) in [(ENDS[0], ENDS[1]), (ENDS[1], ENDS[0])] {
            let mut app = marked_app();
            open_path(&mut app);
            app.select_tool(tool);
            app.session.set_tool_option("join", &json!(join));
            let case = format!("{tool}, join {join}, from {end:?}");
            send(&mut app, PointerKind::Down, end);
            assert_eq!(starts(&mut app), [other], "{case}: pressed");
            for y in [150.0, 210.0] {
                send(&mut app, PointerKind::Drag, Point::new(end.x, y));
            }
            let dragged = starts(&mut app);
            assert_eq!(dragged.len(), 1, "{case}: dragged: {dragged:?}");
            assert!(dragged[0].distance(other) < 1e-6, "{case}: dragged: {dragged:?}");
            send(&mut app, PointerKind::Up, Point::new(end.x, 210.0));
            assert_eq!(continued_end(&mut app, true), None, "{case}: released");
        }
    }
}

#[test]
fn a_drag_onto_a_path_marks_its_other_end() {
    for tool in ["lineSegment", "arc", "threePointArc"] {
        let mut app = marked_app();
        let path = open_path(&mut app);
        app.run("select.none", json!({})).unwrap();
        app.select_tool(tool);
        app.session.set_tool_option("join", &json!(true));
        let from = Point::new(80.0, 220.0);
        if tool == "threePointArc" {
            app.session.set_tool_option("direction", &json!(true));
        }
        send(&mut app, PointerKind::Down, from);
        assert!(starts(&mut app).is_empty(), "{tool}: pressed in empty space");
        send(&mut app, PointerKind::Drag, ENDS[0]);
        if tool == "threePointArc" {
            send(&mut app, PointerKind::Up, ENDS[0]);
            let view = app.view_info();
            let mods = Mods { alt: true, ..Mods::default() };
            app.session.pointer(&PointerEvent::new(PointerKind::Move, 40.0, 200.0).with_mods(mods), view).unwrap();
        } else {
            let st = app.session.active().unwrap();
            let first = st.doc.node(path).unwrap().path_data().unwrap().subpaths[0].anchors[0].p;
            assert!(first.distance(from) < 1e-6, "{tool}: the preview joined the path at its first anchor");
        }
        assert_eq!(continued_end(&mut app, true).map(|end| end.path), Some(path), "{tool}");
        assert_eq!(starts(&mut app), [ENDS[1]], "{tool}");
    }
}

/// When both ends join, the ring stays on the starting path's other end.
#[test]
fn joining_two_paths_keeps_the_ring_on_the_first_paths_other_end() {
    for tool in ["lineSegment", "arc", "threePointArc"] {
        let mut app = marked_app();
        let first = open_path(&mut app);
        let second = id_of(&app.run("path.create", json!({"d": "M65 250 L160 250"})).unwrap());
        app.run("select.none", json!({})).unwrap();
        app.select_tool(tool);
        app.session.set_tool_option("join", &json!(true));
        let onto = Point::new(65.0, 250.0);
        send(&mut app, PointerKind::Down, ENDS[0]);
        send(&mut app, PointerKind::Drag, Point::new(65.0, 180.0));
        send(&mut app, PointerKind::Drag, onto);
        if tool == "threePointArc" {
            send(&mut app, PointerKind::Up, onto);
        } else {
            let st = app.session.active().unwrap();
            assert_eq!(st.selection.objects, [first], "{tool}: the preview selected the joined path");
            assert!(st.doc.node(second).is_none(), "{tool}: the second path merged into the first");
        }
        assert_eq!(starts(&mut app), [ENDS[1]], "{tool}");
    }
}

#[test]
fn a_line_joining_subpaths_marks_each_subpath_shown_during_the_drag() {
    let first = Point::new(40.0, 100.0);
    let other = Point::new(40.0, 200.0);
    let untouched = Point::new(40.0, 300.0);
    for (real_time, expected) in [(true, vec![untouched, other]), (false, vec![first, untouched, other])] {
        let (mut app, _) = canvas_app();
        app.session.prefs.mark_path_start = true;
        app.session.prefs.real_time_drawing = real_time;
        let id = id_of(&app.run("path.create", json!({"d": "M40 100 L160 100 M40 200 L160 200 M40 300 L40 200 L160 300"})).unwrap());
        app.select_tool("lineSegment");
        app.session.set_tool_option("join", &json!(true));
        send(&mut app, PointerKind::Down, Point::new(160.0, 200.0));
        send(&mut app, PointerKind::Drag, Point::new(160.0, 150.0));
        send(&mut app, PointerKind::Drag, Point::new(160.0, 100.0));
        let st = app.session.active().unwrap();
        let path = st.doc.node(id).unwrap().path_data().unwrap();
        assert_eq!(path.subpaths.len(), expected.len(), "real-time drawing {real_time}");
        let ctx = crate::testing::ui_context();
        assert_eq!(canvas_ring_count(&mut app, &ctx), expected.len(), "real-time drawing {real_time}");
        assert_eq!(app.canvas.selection_marks.as_ref().unwrap().dots.starts, expected, "real-time drawing {real_time}");
    }
}

/// Alt, Space or a stroke that turns into smoothing takes the drawing off the end it was pressed on.
#[test]
fn a_drag_that_leaves_the_end_of_a_path_continues_nothing() {
    let alt = Mods { alt: true, ..Mods::default() };
    let space = Mods { space: true, ..Mods::default() };
    for (tool, option, mods) in
        [("lineSegment", "join", alt), ("lineSegment", "join", space), ("arc", "join", alt), ("arc", "join", space), ("pencil", "altSmooth", alt)]
    {
        let mut app = marked_app();
        open_path(&mut app);
        app.select_tool(tool);
        app.session.set_tool_option(option, &json!(true));
        let case = format!("{tool} with {mods:?}");
        send(&mut app, PointerKind::Down, ENDS[0]);
        assert_eq!(continued_end(&mut app, true).map(|end| end.other), Some(ENDS[1]), "{case}: pressed");
        if tool != "pencil" {
            send(&mut app, PointerKind::Drag, Point::new(40.0, 150.0));
        }
        for y in [180.0, 210.0] {
            let view = app.view_info();
            app.session.pointer(&PointerEvent::new(PointerKind::Drag, 60.0, y).with_mods(mods), view).unwrap();
        }
        assert_eq!(continued_end(&mut app, true), None, "{case}");
    }
}

#[test]
fn turning_join_off_drops_the_held_ends_ring() {
    for tool in ["lineSegment", "arc", "threePointArc"] {
        let mut app = marked_app();
        open_path(&mut app);
        app.run("select.none", json!({})).unwrap();
        app.select_tool(tool);
        app.session.set_tool_option("join", &json!(true));
        send(&mut app, PointerKind::Down, ENDS[0]);
        send(&mut app, PointerKind::Up, ENDS[0]);
        assert_eq!(starts(&mut app), [ENDS[1]], "{tool}: held");
        app.session.set_tool_option("join", &json!(false));
        assert_eq!(continued_end(&mut app, true), None, "{tool}: join off");
        assert!(starts(&mut app).is_empty(), "{tool}: join off");
    }
}

#[test]
fn closing_an_arc_during_its_drag_ends_the_continuation() {
    let mut app = marked_app();
    open_path(&mut app);
    app.run("select.none", json!({})).unwrap();
    app.select_tool("arc");
    app.session.set_tool_option("join", &json!(true));
    send(&mut app, PointerKind::Down, ENDS[0]);
    send(&mut app, PointerKind::Drag, Point::new(80.0, 180.0));
    assert_eq!(starts(&mut app), [ENDS[1]]);
    let view = app.view_info();
    app.session.tool_key(ToolKey::Letter('c'), Mods::default(), view).unwrap();
    assert_eq!(app.session.tool_options()["closed"], json!(true));
    assert_eq!(continued_end(&mut app, true), None);
}

#[test]
fn the_ring_has_one_size_at_every_zoom_and_leaves_room_for_big_anchors() {
    let rect = unchanged_view().rect;
    let radii = |zoom: f64, grow: f32| {
        let view = CanvasView::new(rect, Point::new(500.0, 500.0), zoom);
        let rings = start_rings(&[Point::new(500.0, 500.0)], &view, rect, grow);
        rings
            .iter()
            .map(|shape| match shape {
                Shape::Circle(ring) => (ring.center, ring.radius, ring.stroke.width),
                other => panic!("a ring is a circle: {other:?}"),
            })
            .collect::<Vec<_>>()
    };
    let default = radii(1.0, 0.0);
    assert_eq!(default.len(), START_RING_LINES.len());
    assert_eq!(radii(0.05, 0.0), default);
    assert_eq!(radii(64.0, 0.0), default);
    assert_eq!(radii(1.0, -3.0), default, "small anchors keep the ring");
    // The biggest anchor, 9 points across, ends inside the widest line.
    let (_, radius, width) = radii(1.0, 4.0)[0];
    assert!(radius - width / 2.0 > 9.0 / 2.0 * std::f32::consts::SQRT_2, "{radius} {width}");
}

#[test]
fn rings_out_of_view_are_left_out_and_too_many_in_view_draw_none() {
    let view = unchanged_view();
    let spread = |n: usize| (0..n).map(|i| Point::new(i as f64, 100.0)).collect::<Vec<_>>();
    let off = [Point::new(-5000.0, 100.0), Point::new(100.0, 9000.0)];
    assert!(start_rings(&off, &view, view.rect, 0.0).is_empty(), "out of view");
    assert_eq!(start_rings(&spread(MAX_START_RINGS), &view, view.rect, 0.0).len(), MAX_START_RINGS * START_RING_LINES.len());
    assert!(start_rings(&spread(MAX_START_RINGS + 1), &view, view.rect, 0.0).is_empty(), "one too many");
    let mostly_off: Vec<Point> = off.iter().cycle().take(MAX_START_RINGS * 2).copied().chain(spread(1)).collect();
    assert_eq!(start_rings(&mostly_off, &view, view.rect, 0.0).len(), START_RING_LINES.len(), "only those in view count");
    let outer = f64::from(START_RING_RADIUS + START_RING_LINES[0].0 / 2.0);
    let at_corner = |offset| {
        let mut starts = spread(MAX_START_RINGS);
        starts.push(Point::new(offset, offset));
        start_rings(&starts, &view, view.rect, 0.0)
    };
    assert_eq!(at_corner(-0.8 * outer).len(), MAX_START_RINGS * START_RING_LINES.len(), "a ring that misses the corner");
    assert!(at_corner(-0.5 * outer).is_empty(), "a ring that reaches the corner counts toward the cap");
}

fn canvas_ring_count(app: &mut VectorcraftApp, ctx: &egui::Context) -> usize {
    let red = START_RING_LINES[2].1;
    let shapes = crate::tests::labels::flat_painted_shapes(&canvas_frame(app, ctx, vec![]).shapes);
    shapes.iter().filter(|shape| matches!(shape, Shape::Circle(ring) if ring.stroke.color == red)).count()
}

/// The canvas draws the ring while the path is selected and the preference is on, and moves it with a dragged selection.
#[test]
fn the_canvas_draws_the_ring_and_moves_it_with_the_selection() {
    let (mut app, curve) = canvas_app();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    assert_eq!(canvas_ring_count(&mut app, &ctx), 0, "the preference is off");
    app.session.prefs.mark_path_start = true;
    assert_eq!(canvas_ring_count(&mut app, &ctx), 1, "the preference is on");

    app.session.begin_interaction("Move").unwrap();
    app.session.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, 12, 5], "copy": false})).unwrap();
    assert_eq!(canvas_ring_count(&mut app, &ctx), 1);
    let kept = &app.canvas.selection_marks.as_ref().unwrap().dots.starts;
    assert_eq!(kept.len(), 1);
    assert!(kept[0].distance(Point::new(52.0, 45.0)) < 1e-9, "{kept:?}");
    app.session.cancel_interaction().unwrap();

    app.run("select.none", json!({})).unwrap();
    assert_eq!(canvas_ring_count(&mut app, &ctx), 0, "deselected");
}

#[test]
fn the_canvas_marks_an_unselected_paths_other_end_until_the_press_is_canceled() {
    let (mut app, _) = canvas_app();
    open_path(&mut app);
    app.run("select.none", json!({})).unwrap();
    app.session.prefs.mark_path_start = true;
    app.select_tool("lineSegment");
    app.session.set_tool_option("join", &json!(true));
    let ctx = crate::testing::ui_context();
    assert_eq!(canvas_ring_count(&mut app, &ctx), 0);

    send(&mut app, PointerKind::Down, ENDS[0]);
    assert!(app.session.active().unwrap().selection.is_empty());
    assert_eq!(canvas_ring_count(&mut app, &ctx), 1, "while the press holds the end");
    assert_eq!(app.canvas.selection_marks.as_ref().unwrap().dots.starts, [ENDS[1]]);

    let view = app.view_info();
    app.session.drop_tool_press(view).unwrap();
    assert_eq!(canvas_ring_count(&mut app, &ctx), 0, "after canceling the press");
    assert!(app.canvas.selection_marks.is_none());
}

#[test]
fn halftone_preview_hides_the_rings() {
    use crate::dialogs::{halftone, host};

    let mut app = marked_app();
    app.run("shape.ellipse", json!({"x": 50, "y": 50, "width": 120, "height": 100})).unwrap();
    app.run("paint.setFill", json!({"color": "#000000"})).unwrap();
    assert_eq!(starts(&mut app).len(), 1);

    let ctx = crate::testing::ui_context();
    app.ui_ctx = Some(ctx.clone());
    app.run("ui.menuDialog", json!({"command": halftone::CMD})).unwrap();
    host::pump(&mut app, &ctx);
    assert!(halftone::previewing(&app));
    assert!(!app.session.active().unwrap().selection.is_empty());
    assert!(starts(&mut app).is_empty());
}

#[test]
fn mark_path_start_accepts_true_and_rejects_null() {
    let mut app = blank();
    let key = json!({"key": "markPathStart"});
    assert_eq!(app.run("prefs.get", key.clone()).unwrap(), json!(false));
    app.run("prefs.set", json!({"key": "markPathStart", "value": true})).unwrap();
    assert_eq!(app.run("prefs.get", key.clone()).unwrap(), json!(true));
    assert!(app.run("prefs.set", json!({"key": "markPathStart", "value": null})).is_err());
    assert_eq!(app.run("prefs.get", key).unwrap(), json!(true));
}
