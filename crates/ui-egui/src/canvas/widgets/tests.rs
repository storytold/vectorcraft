//! The bounding box, Live Corners and the shape widgets, through the real pointer path and the inputs of the
//! controls that draw them.

use super::super::tests::painted_points;
use super::*;
use serde_json::{Value, json};
use vectorcraft_doc::LiveCorners;
use vectorcraft_engine::Session;
use vectorcraft_tools::{PointerEvent, PointerKind};

const NONE: egui::Modifiers = egui::Modifiers::NONE;

fn new_app(prefs: &[(&str, Value)]) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    for (key, value) in prefs {
        app.session.execute("prefs.set", &json!({"key": key, "value": value})).unwrap();
    }
    app.ui.view.smart_guides = false;
    app.ui.view.snap_to_point = false;
    app
}

fn make(app: &mut VectorcraftApp, command: &str, params: Value) -> u64 {
    app.session.execute(command, &params).unwrap()["id"].as_u64().unwrap()
}

fn pointer(app: &mut VectorcraftApp, kind: PointerKind, (x, y): (f64, f64)) {
    let view = app.view_info();
    app.session.pointer(&PointerEvent::new(kind, x, y), view).unwrap();
}

fn drag(app: &mut VectorcraftApp, from: (f64, f64), to: (f64, f64)) {
    pointer(app, PointerKind::Down, from);
    pointer(app, PointerKind::Drag, to);
}

fn layer(app: &VectorcraftApp, id: u64) -> DataColor {
    data_color(app.session.active().unwrap().doc.layer_color(vectorcraft_doc::NodeId(id)))
}

/// The tool whose widgets show with `held` and the pointer off the canvas: while Cmd is held, the selection tool it
/// lends.
fn shown(app: &VectorcraftApp, held: egui::Modifiers) -> &'static str {
    app.session.hover_tool_id(&super::super::mods(held, false))
}

/// The bounding box on show with `held`.
fn boxed(app: &mut VectorcraftApp, held: egui::Modifiers) -> Option<ShownBox> {
    let tool = shown(app, held);
    bounding_box(app, tool)
}

/// The shape widgets on show with `held`.
fn marks_with(app: &mut VectorcraftApp, held: egui::Modifiers) -> Vec<Mark> {
    let tool = shown(app, held);
    let shown = bounding_box(app, tool);
    let zoom = app.view_info().zoom;
    ShapeWidgets::of(app, tool, true, shown.as_ref(), zoom, 0.0).marks
}

fn marks(app: &mut VectorcraftApp) -> Vec<Mark> {
    marks_with(app, NONE)
}

fn count(marks: &[Mark], form: Form, radius: f32) -> usize {
    marks.iter().filter(|m| m.form == form && m.radius == radius).count()
}

fn corner_count(app: &VectorcraftApp) -> usize {
    let zoom = app.view_info().zoom;
    corners(app, app.session.tool_id(), zoom).map_or(0, |groups| groups.iter().flat_map(|(_, _, targets)| targets).map(|t| t.corners.len()).sum())
}

#[test]
fn real_time_drawing_off_moves_the_bounding_box_with_a_move_drag() {
    for (real_time, while_moving) in [(true, false), (false, false), (true, true), (false, true)] {
        let what = format!("real time {real_time}, box while moving {while_moving}");
        let mut app = new_app(&[("realTimeDrawing", json!(real_time)), ("boundingBoxWhileMovingAndDrawing", json!(while_moving))]);
        make(&mut app, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 60}));
        app.select_tool("selection");
        assert!(boxed(&mut app, NONE).is_some(), "{what}: at rest");
        drag(&mut app, (150.0, 130.0), (250.0, 230.0));
        let during = boxed(&mut app, NONE);
        if real_time && !while_moving {
            assert!(during.is_none(), "{what}: hidden while the art moves");
        } else {
            let rect = during.unwrap().obox.rect;
            assert_eq!((rect.x0, rect.y0), (200.0, 200.0), "{what}: where the drag carries the selection");
        }
        pointer(&mut app, PointerKind::Up, (250.0, 230.0));
        assert_eq!(boxed(&mut app, NONE).unwrap().obox.rect.x0, 200.0, "{what}: at rest after the release");
    }
}

#[test]
fn corner_widgets_hide_above_the_preference_angle() {
    let mut app = new_app(&[]);
    make(&mut app, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}));
    app.select_tool("selection");
    assert_eq!(corner_count(&app), 4);
    app.session.execute("prefs.set", &json!({"key": "hideCornerWidgetAbove", "value": 80})).unwrap();
    assert!(corners(&app, app.session.tool_id(), app.view_info().zoom).is_none());
}

#[test]
fn direct_selection_groups_corner_targets_by_transform_on_the_same_layer() {
    let mut app = new_app(&[]);
    let a = make(&mut app, "path.create", json!({"d": "M20 20 H100 V100 H20 Z"}));
    let b = make(&mut app, "path.create", json!({"d": "M120 20 H200 V100 H120 Z"}));
    let rect = make(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100}));
    // A quarter-turned rectangle's corners are measured in its own space; a sheared one's are
    // measured on its outline in the document (#12608).
    let turn = [0.0, 1.0, -1.0, 0.0, 320.0, 35.0];
    app.session.execute("object.transform", &json!({"ids": [rect], "matrix": turn})).unwrap();
    let sheared = make(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100}));
    app.session.execute("object.transform", &json!({"ids": [sheared], "matrix": [1.0, 0.0, 0.5, 1.0, 340.0, 35.0]})).unwrap();
    app.select_tool("directSelection");
    app.session.execute("select.set", &json!({"ids": [a, b, rect, sheared]})).unwrap();

    let doc = &app.session.active().unwrap().doc;
    let layer_id = doc.layer_of(NodeId(a)).unwrap();
    assert_eq!(doc.layer_of(NodeId(b)), Some(layer_id));
    assert_eq!(doc.layer_of(NodeId(rect)), Some(layer_id));
    assert_eq!(doc.layer_of(NodeId(sheared)), Some(layer_id));
    let color = layer(&app, a);
    let groups = corners(&app, app.session.tool_id(), 1.0).unwrap();
    assert_eq!(groups.len(), 2);
    let keys = |xf| {
        let (group_color, _, targets) = groups.iter().find(|(_, transform, _)| *transform == xf).unwrap();
        assert_eq!(*group_color, color);
        let mut keys: Vec<_> = targets.iter().map(|t| t.key).collect();
        keys.sort_unstable();
        keys
    };
    let mut in_document = [a, b, sheared];
    in_document.sort_unstable();
    assert_eq!(keys(Affine::IDENTITY), in_document);
    assert_eq!(keys(Affine::new(turn)), [rect]);
}

/// The tools hit-test corner widgets at the inset the canvas draws them at.
#[test]
fn corner_widgets_are_hit_tested_at_the_inset_they_are_drawn_at() {
    assert_eq!(vectorcraft_tools::corners::MIN_INSET_PX, f64::from(CornerWidgets::INSET));
}

/// #1232: the pointer within 5 screen points of a corner widget gives the cut of the corner it controls, in the
/// layer colour, with Direct Selection, the Selection tool and the Rectangle tool. It gives none with a mouse button
/// down (a press on the widget or a pan), during a drag from the widget, off the canvas, away from the widgets, or
/// where the widget is hidden by Hide Corner Widget for angles greater than.
#[test]
fn hovering_a_corner_widget_highlights_its_corner() {
    let mut app = new_app(&[]);
    let id = make(&mut app, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}));
    app.session.execute("object.setLiveShape", &json!({"id": id, "radius": 20})).unwrap();
    let color = layer(&app, id);
    let zoom = app.view_info().zoom;
    let bounds = |cut: &craft_geom::BezPath| {
        let b = craft_geom::Shape::bounding_box(cut);
        [b.x0, b.y0, b.x1, b.y1].map(|v| (v * 1e6).round() / 1e6)
    };
    let mut top_left = craft_geom::Point::ZERO;
    for tool in ["directSelection", "selection", "rectangle"] {
        app.select_tool(tool);
        let st = app.session.active().unwrap();
        top_left =
            vectorcraft_tools::corners::CornerWidgets::of(&st.doc, &st.selection, zoom, tool == "directSelection").unwrap().visible().next().unwrap();
        let (got, cut) = corner_hover(&app, tool, zoom, Some(top_left), false).unwrap_or_else(|| panic!("{tool}: over the widget"));
        assert_eq!(got, color, "{tool}");
        assert_eq!(bounds(&cut), [100.0, 100.0, 120.0, 120.0], "{tool}: the top-left arc");
        let near = top_left + craft_geom::Vec2::new(3.0 / zoom, -3.0 / zoom);
        assert!(corner_hover(&app, tool, zoom, Some(near), false).is_some(), "{tool}: within reach");
        let far = top_left + craft_geom::Vec2::new(7.0 / zoom, 0.0);
        assert!(corner_hover(&app, tool, zoom, Some(far), false).is_none(), "{tool}: past a press's reach");
        assert!(corner_hover(&app, tool, zoom, Some(craft_geom::Point::new(150.0, 150.0)), false).is_none(), "{tool}: away from the widgets");
        assert!(corner_hover(&app, tool, zoom, None, false).is_none(), "{tool}: off the canvas");
        assert!(corner_hover(&app, tool, zoom, Some(top_left), true).is_none(), "{tool}: a button down");
        let inward = (top_left.x + 8.0, top_left.y + 8.0);
        drag(&mut app, (top_left.x, top_left.y), inward);
        assert!(app.session.tool_busy(), "{tool}");
        assert!(corner_hover(&app, tool, zoom, Some(top_left), false).is_none(), "{tool}: during the drag");
        pointer(&mut app, PointerKind::Up, inward);
        app.session.execute("edit.undo", &json!({})).unwrap();
    }
    app.select_tool("directSelection");
    assert!(corner_hover(&app, "directSelection", zoom, Some(top_left), false).is_some(), "Direct Selection, before the preference");
    app.session.execute("prefs.set", &json!({"key": "hideCornerWidgetAbove", "value": 80})).unwrap();
    assert!(corner_hover(&app, "directSelection", zoom, Some(top_left), false).is_none(), "hidden above the angle");
}

#[test]
fn a_resize_drag_keeps_the_bounding_box_at_the_new_bounds() {
    for real_time in [true, false] {
        let mut app = new_app(&[("realTimeDrawing", json!(real_time))]);
        make(&mut app, "shape.ellipse", json!({"x": 100, "y": 100, "width": 100, "height": 60}));
        app.select_tool("selection");
        let before = boxed(&mut app, NONE).unwrap();
        drag(&mut app, (200.0, 160.0), (263.0, 211.0));
        assert!(app.session.tool_resizing(), "real time {real_time}: the handle was hit");
        let during = boxed(&mut app, NONE).unwrap();
        pointer(&mut app, PointerKind::Up, (263.0, 211.0));
        let after = boxed(&mut app, NONE).unwrap();
        assert_ne!(after.obox.rect, before.obox.rect, "real time {real_time}: the drag resized the ellipse");
        assert_eq!(during.obox.rect, after.obox.rect, "real time {real_time}: the box followed the drag");
    }
}

#[test]
fn a_move_drag_keeps_the_bounding_box_where_the_drag_carries_the_selection() {
    let mut app = new_app(&[("boundingBoxWhileMovingAndDrawing", json!(true))]);
    make(&mut app, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}));
    app.select_tool("selection");
    drag(&mut app, (150.0, 150.0), (170.0, 160.0));
    let rect = boxed(&mut app, NONE).unwrap().obox.rect;
    assert_eq!((rect.x0, rect.y0), (120.0, 110.0));
    app.ui.view.bounding_box = false;
    assert!(boxed(&mut app, NONE).is_none(), "View › Hide Bounding Box");
    app.ui.view.bounding_box = true;
    app.session.execute("prefs.set", &json!({"key": "boundingBoxWhileMovingAndDrawing", "value": false})).unwrap();
    assert!(boxed(&mut app, NONE).is_none(), "off: hidden while the selection moves");
}

#[test]
fn a_shape_being_drawn_shows_its_bounding_box() {
    for real_time in [true, false] {
        for tool in ["rectangle", "ellipse", "polygon", "star"] {
            let what = format!("{tool}, real time {real_time}");
            let mut app = new_app(&[("realTimeDrawing", json!(real_time)), ("boundingBoxWhileMovingAndDrawing", json!(true))]);
            app.select_tool(tool);
            drag(&mut app, (150.0, 120.0), (180.0, 140.0));
            assert!(app.session.draws_new_shape_box(), "{what}");
            let first = boxed(&mut app, NONE).unwrap_or_else(|| panic!("{what}: no box")).obox;
            pointer(&mut app, PointerKind::Drag, (210.0, 170.0));
            let during = boxed(&mut app, NONE).unwrap().obox;
            assert_ne!(first.rect, during.rect, "{what}: the box follows the drag");
            app.session.execute("prefs.set", &json!({"key": "boundingBoxWhileMovingAndDrawing", "value": false})).unwrap();
            assert!(boxed(&mut app, NONE).is_none(), "{what}: off, no box while drawing");
        }
    }
}

#[test]
fn a_failed_preview_of_a_shape_being_drawn_shows_no_bounding_box() {
    for real_time in [true, false] {
        let mut app = new_app(&[("realTimeDrawing", json!(real_time)), ("boundingBoxWhileMovingAndDrawing", json!(true))]);
        make(&mut app, "shape.rectangle", json!({"x": 20, "y": 20, "width": 30, "height": 30}));
        app.select_tool("rectangle");
        drag(&mut app, (150.0, 120.0), (180.0, 140.0));
        assert!(boxed(&mut app, NONE).is_some(), "real time {real_time}: the box of the shape being drawn");
        assert!(app.session.preview("shape.rectangle", &json!({"x": "left"})).is_err());
        assert!(app.session.draws_new_shape_box() && app.session.interaction_unapplied());
        assert!(boxed(&mut app, NONE).is_none(), "real time {real_time}: not the old selection's box");
        pointer(&mut app, PointerKind::Drag, (210.0, 170.0));
        assert!(boxed(&mut app, NONE).is_some(), "real time {real_time}: the next preview shows it again");
    }
}

#[test]
fn a_shape_being_drawn_has_its_box_in_its_own_layers_color() {
    for real_time in [true, false] {
        let mut app = new_app(&[("realTimeDrawing", json!(real_time)), ("boundingBoxWhileMovingAndDrawing", json!(true))]);
        let old = make(&mut app, "shape.rectangle", json!({"x": 20, "y": 20, "width": 30, "height": 30}));
        let old_color = layer(&app, old);
        let new_layer = make(&mut app, "layer.new", json!({}));
        let new_color = layer(&app, new_layer);
        assert_ne!(old_color, new_color);
        app.select_tool("rectangle");
        drag(&mut app, (150.0, 120.0), (180.0, 140.0));
        assert_eq!(boxed(&mut app, NONE).unwrap().color, new_color, "real time {real_time}");
    }
}

#[test]
fn a_shape_being_drawn_has_no_type_widget() {
    let mut app = new_app(&[("realTimeDrawing", json!(false)), ("boundingBoxWhileMovingAndDrawing", json!(true))]);
    let id = make(&mut app, "text.create", json!({"x": 40, "y": 40, "text": "Type"}));
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    app.select_tool("selection");
    assert_eq!(count(&marks(&mut app), Form::Disc, typewidget::RADIUS_PX), 1, "the selected type's widget");
    app.select_tool("rectangle");
    drag(&mut app, (150.0, 120.0), (210.0, 170.0));
    assert!(boxed(&mut app, NONE).is_some(), "the box of the shape being drawn");
    assert_eq!(count(&marks(&mut app), Form::Disc, typewidget::RADIUS_PX), 0, "no type widget beside it");
}

#[test]
fn freehand_and_pen_drawing_show_no_bounding_box() {
    for tool in ["pencil", "pen", "paintbrush"] {
        let mut app = new_app(&[("boundingBoxWhileMovingAndDrawing", json!(true))]);
        make(&mut app, "shape.rectangle", json!({"x": 20, "y": 20, "width": 30, "height": 30}));
        app.select_tool(tool);
        pointer(&mut app, PointerKind::Down, (150.0, 120.0));
        for at in [(170.0, 130.0), (190.0, 150.0), (210.0, 170.0)] {
            pointer(&mut app, PointerKind::Drag, at);
        }
        assert!(!app.session.draws_new_shape_box(), "{tool}");
        assert!(boxed(&mut app, NONE).is_none(), "{tool}: no box while it draws");
        pointer(&mut app, PointerKind::Up, (210.0, 170.0));
    }
}

#[test]
fn a_move_rotate_or_corner_radius_drag_hides_the_bounding_box() {
    let mut app = new_app(&[]);
    make(&mut app, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100}));
    app.select_tool("selection");
    let offset = 10.0 / app.view_info().zoom;
    // A move, a rotation from just outside a corner and a corner-radius drag, each hiding the box until the release.
    for what in ["a move", "a rotation", "a corner-radius drag"] {
        let (from, to) = match what {
            "a move" => ((150.0, 150.0), (160.0, 160.0)),
            "a rotation" => ((210.0 + offset, 210.0 + offset), (260.0, 160.0)),
            // A corner widget of the rectangle as the move and the rotation left it.
            _ => {
                let st = app.session.active().unwrap();
                let corner = vectorcraft_tools::corners::CornerWidgets::of(&st.doc, &st.selection, app.view_info().zoom, false)
                    .unwrap()
                    .visible()
                    .next()
                    .unwrap();
                ((corner.x, corner.y), (corner.x + 10.0, corner.y + 10.0))
            }
        };
        assert!(boxed(&mut app, NONE).is_some(), "{what}: at rest");
        drag(&mut app, from, to);
        assert!(app.session.tool_transforming(), "{what}");
        assert!(boxed(&mut app, NONE).is_none(), "{what}: hidden during the drag");
        pointer(&mut app, PointerKind::Up, to);
    }
}

#[test]
fn direct_selection_shows_the_bounding_box_while_cmd_is_held() {
    let mut app = new_app(&[]);
    make(&mut app, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 50}));
    app.select_tool("directSelection");
    assert!(boxed(&mut app, NONE).is_none(), "Direct Selection alone shows no box");
    assert!(boxed(&mut app, egui::Modifiers::COMMAND).is_some(), "Cmd held shows the Selection tool's box");
    assert!(boxed(&mut app, NONE).is_none(), "gone once Cmd is released");
    assert!(app.ui.view.bounding_box, "View › Show Bounding Box is unchanged");
}

#[test]
fn a_star_shows_corner_widgets_with_direct_selection() {
    let mut app = new_app(&[]);
    make(&mut app, "shape.star", json!({"cx": 200, "cy": 150, "radius1": 80, "radius2": 40}));
    app.select_tool("selection");
    assert_eq!(corner_count(&app), 0);
    app.select_tool("directSelection");
    assert_eq!(corner_count(&app), 10);
    app.run("view.cornerWidget", json!({})).unwrap();
    assert_eq!(corner_count(&app), 0);
}

/// #1232: with two of a star's corners picked, Direct Selection still shows all ten widgets: the two picked ones
/// with their dot, the other eight hollow in the layer color. With the star selected whole, every widget is picked.
#[test]
fn direct_selection_shows_the_widgets_of_corners_not_picked_hollow() {
    let mut app = new_app(&[]);
    let id = make(&mut app, "shape.star", json!({"cx": 200, "cy": 150, "radius1": 80, "radius2": 40}));
    app.session.execute("select.anchors", &json!({"id": id, "anchors": [[0, 0], [0, 2]], "mode": "set"})).unwrap();
    app.select_tool("directSelection");
    let zoom = app.view_info().zoom;
    let hollow = hollow_corners(&app, app.session.tool_id(), zoom);
    assert_eq!((corner_count(&app), hollow.len()), (2, 8));
    assert!(hollow.iter().all(|&(_, color)| color == layer(&app, id)));
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    assert_eq!((corner_count(&app), hollow_corners(&app, app.session.tool_id(), zoom).len()), (10, 0));
}

#[test]
fn the_type_widget_shows_which_kind_the_type_is() {
    let mut app = new_app(&[]);
    let id = make(&mut app, "text.create", json!({"x": 100, "y": 100, "text": "Type"}));
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    app.select_tool("selection");
    let widget = |app: &mut VectorcraftApp| -> Vec<Filling> {
        marks(app).iter().filter(|m| m.form == Form::Disc && m.radius == typewidget::RADIUS_PX).map(|m| m.filling).collect()
    };
    assert_eq!(widget(&mut app), vec![Filling::Hollow]);
    app.session.execute("type.convertToAreaType", &json!({})).unwrap();
    assert_eq!(widget(&mut app), vec![Filling::Layer]);
    app.ui.view.bounding_box = false;
    assert!(widget(&mut app).is_empty(), "no bounding box, no widget");
}

#[test]
fn a_selected_ellipse_shows_its_pie_widgets() {
    let mut app = new_app(&[]);
    make(&mut app, "shape.ellipse", json!({"x": 100, "y": 100, "width": 200, "height": 100}));
    app.session.execute("object.setLiveShape", &json!({"pieStart": 0, "pieEnd": 90})).unwrap();
    app.select_tool("selection");
    let pies = marks(&mut app);
    assert_eq!(count(&pies, Form::Disc, pie::RADIUS_PX), 2);
    // test-lint: allow all-unguarded the count above finds two marks of this radius
    assert!(pies.iter().filter(|m| m.radius == pie::RADIUS_PX).all(|m| m.join.is_some()), "each joined to its outline point");
    app.select_tool("directSelection");
    assert_eq!(count(&marks(&mut app), Form::Disc, pie::RADIUS_PX), 0);
    app.select_tool("selection");
    app.run("view.boundingBox", json!({})).unwrap();
    assert_eq!(count(&marks(&mut app), Form::Disc, pie::RADIUS_PX), 0, "no bounding box, no widgets");
}

/// With a shape tool, Cmd held lends the selection tool chosen last; when that is Direct Selection, which does not
/// press them, a selected live ellipse's pie widgets hide while the key is down.
#[test]
fn pie_widgets_hide_while_cmd_lends_direct_selection() {
    let mut app = new_app(&[]);
    make(&mut app, "shape.ellipse", json!({"x": 100, "y": 100, "width": 200, "height": 100}));
    app.session.execute("object.setLiveShape", &json!({"pieStart": 0, "pieEnd": 90})).unwrap();
    app.select_tool("directSelection");
    app.select_tool("ellipse");
    let pies = |app: &mut VectorcraftApp, held| count(&marks_with(app, held), Form::Disc, pie::RADIUS_PX);
    assert_eq!(pies(&mut app, NONE), 2, "the Ellipse tool shows them");
    assert_eq!(pies(&mut app, egui::Modifiers::COMMAND), 0, "hidden while Cmd lends Direct Selection");
    assert_eq!(pies(&mut app, NONE), 2, "back when the key is let go");
}

/// With the Selection tool, Cmd held lends Direct Selection away from the selection, and a selected blend's widgets,
/// which only the Selection and Blend tools press, hide while the key is down.
#[test]
fn blend_widgets_hide_while_cmd_lends_direct_selection() {
    let mut app = new_app(&[]);
    let a = make(&mut app, "shape.rectangle", json!({"x": 90, "y": 190, "width": 20, "height": 20}));
    let b = make(&mut app, "shape.rectangle", json!({"x": 290, "y": 190, "width": 20, "height": 20}));
    app.session.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let blend = make(&mut app, "object.blend.make", json!({}));
    app.select_tool("selection");
    app.session.execute("select.set", &json!({"ids": [blend]})).unwrap();
    let widgets = |app: &mut VectorcraftApp, held| count(&marks_with(app, held), Form::Disc, blendwidget::RADIUS_PX);
    let plain = widgets(&mut app, NONE);
    assert!(plain >= 1, "the Appearance widget: {plain}");
    assert_eq!(widgets(&mut app, egui::Modifiers::COMMAND), 0, "hidden while Cmd lends Direct Selection");
    assert_eq!(widgets(&mut app, NONE), plain, "back when the key is let go");
}

#[test]
fn a_selected_polygon_shows_its_side_widget() {
    let mut app = new_app(&[]);
    make(&mut app, "shape.polygon", json!({"cx": 200, "cy": 150, "radius": 60, "sides": 5}));
    let sides = |app: &mut VectorcraftApp| count(&marks(app), Form::Diamond, sidewidget::RADIUS_PX);
    for (tool, shown) in [("selection", 1), ("polygon", 1), ("directSelection", 0), ("lineSegment", 0)] {
        app.select_tool(tool);
        assert_eq!(sides(&mut app), shown, "{tool}");
    }
    app.select_tool("selection");
    app.run("view.boundingBox", json!({})).unwrap();
    assert_eq!(sides(&mut app), 0, "no bounding box, no widget");
    app.run("view.boundingBox", json!({})).unwrap();
    drag(&mut app, (200.0, 150.0), (260.0, 150.0));
    assert_eq!(sides(&mut app), 0, "hidden while the polygon moves");
    pointer(&mut app, PointerKind::Up, (260.0, 150.0));
    assert_eq!(sides(&mut app), 1, "back after the release");
    make(&mut app, "shape.ellipse", json!({"x": 10, "y": 10, "width": 50, "height": 50}));
    assert_eq!(sides(&mut app), 0, "an ellipse has none");
}

#[test]
fn hidden_shape_widgets_leave_the_bounding_box() {
    let mut app = new_app(&[]);
    let rect = make(&mut app, "shape.rectangle", json!({"x": 20, "y": 20, "width": 80, "height": 80}));
    let polygon = make(&mut app, "shape.polygon", json!({"cx": 200, "cy": 150, "radius": 50, "sides": 5}));
    let ellipse = make(&mut app, "shape.ellipse", json!({"x": 280, "y": 100, "width": 100, "height": 60}));
    // The corner widgets, the side and pie widgets, and whether the box shows, with `id` selected.
    let drawn = |app: &mut VectorcraftApp, id: u64| {
        app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
        let m = marks(app);
        (corner_count(app), count(&m, Form::Diamond, sidewidget::RADIUS_PX), count(&m, Form::Disc, pie::RADIUS_PX), boxed(app, NONE).is_some())
    };
    for tool in ["selection", "polygon", "rectangle"] {
        app.select_tool(tool);
        assert_eq!(drawn(&mut app, rect), (4, 0, 0, true), "{tool}");
        assert_eq!(drawn(&mut app, polygon), (5, 1, 0, true), "{tool}");
        assert_eq!(drawn(&mut app, ellipse), (0, 0, 2, true), "{tool}");
        assert_eq!(app.run("view.shapeWidgets", json!({})).unwrap(), json!(false));
        assert_eq!(drawn(&mut app, rect), (0, 0, 0, true), "{tool}");
        assert_eq!(drawn(&mut app, polygon), (0, 0, 0, true), "{tool}");
        assert_eq!(drawn(&mut app, ellipse), (0, 0, 0, true), "{tool}");
        assert_eq!(app.run("view.shapeWidgets", json!({})).unwrap(), json!(true));
    }
    // Direct Selection keeps its corner widgets: they follow View › Hide Corner Widget alone.
    app.run("view.shapeWidgets", json!({"on": false})).unwrap();
    app.select_tool("directSelection");
    assert_eq!(drawn(&mut app, rect).0, 4);
    app.run("view.cornerWidget", json!({})).unwrap();
    assert_eq!(drawn(&mut app, rect).0, 0);
}

/// A group of `n` rectangles on a line, selected as the group, and the group's id.
fn objects_on_path(app: &mut VectorcraftApp, n: u32) -> (u64, Vec<u64>) {
    let line = make(app, "shape.line", json!({"x1": 20, "y1": 200, "x2": 380, "y2": 200}));
    let members: Vec<u64> = (0..n).map(|i| make(app, "shape.rectangle", json!({"x": 40 + 40 * i, "y": 40, "width": 20, "height": 20}))).collect();
    app.run("select.set", json!({"ids": members})).unwrap();
    let group = app.session.execute("object.objectsOnPath.attach", &json!({"path": line})).unwrap()["id"].as_u64().unwrap();
    (group, members)
}

/// How many widgets of `form` and `radius` show for each of the tools, then for one object of the group.
fn on_tools(app: &mut VectorcraftApp, member: u64, form: Form, radius: f32) -> [usize; 4] {
    let mut out = [0; 4];
    for (i, tool) in ["selection", "objectsOnPath", "directSelection"].into_iter().enumerate() {
        app.select_tool(tool);
        out[i] = count(&marks(app), form, radius);
    }
    app.select_tool("selection");
    app.run("select.set", json!({"ids": [member]})).unwrap();
    out[3] = count(&marks(app), form, radius);
    out
}

#[test]
fn a_selected_objects_on_path_group_shows_its_rotate_all_widget() {
    let mut app = new_app(&[]);
    let (group, members) = objects_on_path(&mut app, 2);
    let r = objects_on_path::ROTATE_ALL_RADIUS_PX;
    assert_eq!(on_tools(&mut app, members[0], Form::Disc, r), [1, 1, 0, 0], "an object in the group, not the group");
    // It is a control, so it stays with the edges hidden.
    app.run("select.set", json!({"ids": [group]})).unwrap();
    let zoom = app.view_info().zoom;
    app.select_tool("selection");
    assert_eq!(count(&ShapeWidgets::of(&app, "selection", false, None, zoom, 0.0).marks, Form::Disc, r), 1);
}

#[test]
fn a_selected_objects_on_path_group_shows_its_space_widget() {
    let mut app = new_app(&[]);
    let (group, members) = objects_on_path(&mut app, 2);
    let half = objects_on_path::SPACE_HALF_PX;
    assert_eq!(on_tools(&mut app, members[0], Form::Square, half), [1, 1, 0, 0]);
    app.run("edit.clear", json!({"ids": [members[1]]})).unwrap();
    app.run("select.set", json!({"ids": [group]})).unwrap();
    assert_eq!(count(&marks(&mut app), Form::Square, half), 0, "one object has no space to set");
}

#[test]
fn a_selected_objects_on_path_group_shows_its_move_all_widget_when_it_has_room() {
    let mut app = new_app(&[]);
    let (group, members) = objects_on_path(&mut app, 2);
    let half = objects_on_path::MOVE_ALL_HALF_PX;
    app.select_tool("selection");
    app.run("select.set", json!({"ids": [group]})).unwrap();
    assert_eq!(count(&marks(&mut app), Form::Diamond, half), 0, "Auto: the objects reach both ends");
    app.session.execute("object.objectsOnPath.options", &json!({"ids": [group], "spacing": 60})).unwrap();
    assert_eq!(on_tools(&mut app, members[0], Form::Diamond, half), [1, 1, 0, 0]);
    app.session.execute("object.objectsOnPath.options", &json!({"ids": [group], "spacing": "auto"})).unwrap();
    app.run("edit.clear", json!({"ids": [members[1]]})).unwrap();
    app.run("select.set", json!({"ids": [group]})).unwrap();
    assert_eq!(count(&marks(&mut app), Form::Diamond, half), 1, "one object can move along the path whatever its Space");
}

#[test]
fn a_selected_objects_on_path_group_shows_a_select_move_widget_per_object() {
    let mut app = new_app(&[]);
    let (_, members) = objects_on_path(&mut app, 3);
    let r = objects_on_path::MEMBER_RADIUS_PX;
    let by_filling = |app: &mut VectorcraftApp| {
        let m = marks(app);
        let of = |f: Filling| m.iter().filter(|m| m.radius == r && m.filling == f).count();
        (of(Filling::Ring), of(Filling::Chosen))
    };
    app.select_tool("selection");
    assert_eq!(by_filling(&mut app), (3, 0));
    app.run("object.objectsOnPath.selectMember", json!({"member": members[1]})).unwrap();
    assert_eq!(by_filling(&mut app), (2, 1), "the chosen one is marked");
    app.select_tool("objectsOnPath");
    assert_eq!(by_filling(&mut app), (2, 1));
    app.select_tool("directSelection");
    assert_eq!(by_filling(&mut app), (0, 0));
    app.select_tool("selection");
    app.run("select.set", json!({"ids": [members[0]]})).unwrap();
    assert_eq!(by_filling(&mut app), (0, 0), "an object in the group, not the group");
}

/// The sharp outline of path `id` in the document and the radius its corner `k` is drawn with, as Direct Selection
/// numbers the corners.
fn outline_and_radius(app: &VectorcraftApp, id: u64, k: usize) -> (Vec<craft_geom::Point>, f64) {
    let st = app.session.active().unwrap();
    let lc = LiveCorners::for_widgets(st.doc.node(NodeId(id)).unwrap()).unwrap();
    (lc.base.anchors().map(|(_, _, a)| lc.xf * a.p).collect(), lc.drawn_radius(k))
}

/// Whether `p` is inside the closed polygon through `outline`'s points (even-odd).
fn inside(outline: &[craft_geom::Point], p: craft_geom::Point) -> bool {
    let mut odd = false;
    for (a, b) in outline.iter().zip(outline.iter().cycle().skip(1)) {
        if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
            odd = !odd;
        }
    }
    odd
}

/// The canvas paints a rounded corner's widget where Direct Selection takes the press, on live, expanded,
/// transformed and curved shapes, including a polygon rounded to its limit. Dragging the widget toward the vertex
/// shrinks the radius without moving the outline.
#[test]
fn a_rounded_corners_widget_drags_where_the_canvas_draws_it() {
    let cases = [
        ("polygon", "shape.polygon", json!({"cx": 200, "cy": 150, "radius": 100, "sides": 6}), 60.0, false, None),
        ("fully rounded polygon", "shape.polygon", json!({"cx": 200, "cy": 150, "radius": 100, "sides": 6}), 50.0 * 3.0_f64.sqrt(), false, None),
        ("expanded polygon", "shape.polygon", json!({"cx": 200, "cy": 150, "radius": 100, "sides": 6}), 60.0, true, None),
        ("sheared polygon", "shape.polygon", json!({"cx": 200, "cy": 150, "radius": 100, "sides": 6}), 40.0, false, Some([1, 0, 1, 1, -150, 0])),
        ("star", "shape.star", json!({"cx": 200, "cy": 150, "radius1": 120, "radius2": 80, "points": 5}), 30.0, false, None),
        ("rectangle", "shape.rectangle", json!({"x": 100, "y": 60, "width": 200, "height": 160}), 60.0, false, None),
        (
            "sheared rectangle",
            "shape.rectangle",
            json!({"x": 0, "y": 0, "width": 100, "height": 100}),
            40.0 * 5.0_f64.sqrt(),
            false,
            Some([1, -2, 1, 2, 100, 200]),
        ),
        (
            "sheared rectangle rounded near its limit",
            "shape.rectangle",
            json!({"x": 0, "y": 0, "width": 100, "height": 100}),
            95.0,
            false,
            Some([1, -2, 1, 2, 100, 200]),
        ),
        (
            "curved sides",
            "path.create",
            json!({"anchors": [{"x": 60, "y": 240}, {"x": 200, "y": 60, "in": [160, 100], "out": [240, 100]}, {"x": 340, "y": 240}]}),
            40.0,
            false,
            None,
        ),
        (
            "rounded past half a side",
            "path.create",
            json!({"anchors": [{"x": 150, "y": 146.6025}, {"x": 200, "y": 60}, {"x": 250, "y": 146.6025}]}),
            40.0,
            false,
            None,
        ),
    ];
    for (what, command, params, radius, expand, transform) in cases {
        let mut app = new_app(&[]);
        let id = make(&mut app, command, params);
        let k = if let Some(matrix) = transform {
            app.session.execute("object.transform", &json!({"ids": [id], "matrix": matrix})).unwrap();
            0
        } else {
            1
        };
        let fully_rounded = what == "fully rounded polygon";
        let rounding = if fully_rounded { json!({"id": id, "radius": radius * 2.0}) } else { json!({"id": id, "corners": [k], "radius": radius}) };
        app.session.execute("object.setLiveShape", &rounding).unwrap();
        if expand {
            app.session.execute("object.expandShape", &json!({})).unwrap();
        }
        app.select_tool("directSelection");
        if transform.is_some() {
            // Pick this corner alone, so its two neighbors stay square during the drag.
            let doc = &app.session.active().unwrap().doc;
            let live = LiveCorners::for_widgets(doc.node(NodeId(id)).unwrap()).unwrap();
            let anchors: Vec<_> = live.anchors_of(&[k].into()).into_iter().collect();
            app.session.execute("select.anchors", &json!({"id": id, "anchors": anchors, "mode": "set"})).unwrap();
        }
        app.canvas.worker_started = true;
        app.ui.task_bar = false;
        let ctx = crate::testing::ui_context();
        painted_points(&mut app, &ctx, vec![]);
        let zoom = app.view_info().zoom;
        let (outline, before) = outline_and_radius(&app, id, k);
        assert!((before - radius).abs() < 1e-6, "{what}: rounded to {before}");
        let vertex = doc_point(outline[k]);
        let (xf, drawn) = corners(&app, "directSelection", zoom)
            .into_iter()
            .flatten()
            .flat_map(|(_, xf, targets)| targets.into_iter().flat_map(move |t| t.corners.into_iter().map(move |c| (xf, c))))
            .find(|(xf, c)| (*xf * c.vertex).distance(vertex) < 1e-6)
            .unwrap_or_else(|| panic!("{what}: the canvas draws no widget in the rounded corner"));
        let at = xf * craft::draw::geometry::fillet::fillet(drawn.prev, drawn.vertex, drawn.next, drawn.radius).unwrap().centre;
        let st = app.session.active().unwrap();
        let tool = vectorcraft_tools::corners::CornerWidgets::of(&st.doc, &st.selection, zoom, true).unwrap();
        let hit = tool.visible_on().zip(tool.corners()).find(|(_, index)| *index == k).map(|((_, p, _), _)| p).unwrap();
        if fully_rounded {
            let vertex = outline[k];
            let center = vertex.midpoint(outline[(k + 3) % outline.len()]);
            let hit_reach = 5.0 / zoom;
            let from_vertex = hit.distance(vertex);
            let from_center = hit.distance(center);
            assert!(from_center >= hit_reach, "{what}: the press point is within hit reach of the polygon center");
            assert!(
                from_vertex > 0.0 && (from_vertex + from_center - vertex.distance(center)).abs() < 1e-6,
                "{what}: the press point lies between the vertex and the polygon center"
            );
        }
        assert!(hit.distance(craft_geom::Point::new(at.x, at.y)) < 1e-6, "{what}: the tool takes the press at {hit:?}, the canvas draws at {at:?}");
        let screen = app.canvas_view().unwrap().to_screen(doc_point(hit));
        let painted = painted_points(&mut app, &ctx, vec![]);
        assert!(painted.iter().any(|p| p.distance(screen) < 0.5), "{what}: the canvas paints a widget at the press point {screen:?}");
        // The widget center stays inside the transformed shape.
        assert!(transform.is_none() || inside(&outline, hit), "{what}: the widget at {hit:?} is inside the shape");
        let toward = (vertex - at).normalize() * (10.0 / zoom);
        pointer(&mut app, PointerKind::Down, (at.x, at.y));
        pointer(&mut app, PointerKind::Drag, (at.x + toward.x, at.y + toward.y));
        assert!(app.session.tool_busy(), "{what}: the press is on the widget");
        pointer(&mut app, PointerKind::Up, (at.x + toward.x, at.y + toward.y));
        let (after_outline, after) = outline_and_radius(&app, id, k);
        assert!(after < before - 1.0, "{what}: the drag toward the corner made it smaller ({before} to {after})");
        if fully_rounded {
            assert!(before - after <= toward.hypot() + 1e-6, "{what}: the drag starts at the drawn radius");
        }
        assert_eq!(after_outline.len(), outline.len(), "{what}");
        assert!(after_outline.iter().zip(&outline).all(|(a, b)| a.distance(*b) < 1e-6), "{what}: the outline did not move");
    }
}
