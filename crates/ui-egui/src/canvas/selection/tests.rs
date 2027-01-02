#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;

use craft_geom::Shape as _;
use serde_json::json;
use vectorcraft_engine::Session;

use super::super::outline::{OVERLAY_MAX_ANCHORS, OVERLAY_MAX_EDIT_ANCHORS};
use super::*;

mod object_centers;
mod starts;
mod turned;

include!("../../tests/support/canvas/selection/tests.rs");

/// A curve with handles, a live rectangle, a group, point type and a symbol instance, all selected.
fn scene() -> (VectorcraftApp, NodeId) {
    let mut app = blank();
    let curve = id_of(&app.run("path.create", json!({"d": "M40 40 C60 10 90 10 110 40 S160 70 180 40 L180 90"})).unwrap());
    app.run("shape.rectangle", json!({"x": 200.5, "y": 30.25, "width": 60, "height": 40})).unwrap();
    let a = id_of(&app.run("shape.ellipse", json!({"x": 40, "y": 120, "width": 50, "height": 30})).unwrap());
    let b = id_of(&app.run("shape.rectangle", json!({"x": 100, "y": 120, "width": 30, "height": 30})).unwrap());
    app.run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    app.run("object.group", json!({})).unwrap();
    app.run("text.create", json!({"x": 200, "y": 150, "text": "Mark", "size": 20})).unwrap();
    let art = id_of(&app.run("shape.rectangle", json!({"x": 280, "y": 200, "width": 20, "height": 20})).unwrap());
    app.run("symbol.new", json!({"name": "Mark", "ids": [art.0]})).unwrap();
    app.run("select.all", json!({})).unwrap();
    (app, curve)
}

/// The outlines and dots of a selected symbol instance are built again without measuring the
/// symbol's art again.
#[test]
fn the_marks_of_a_selected_symbol_keep_the_measurements_of_its_art() {
    let _steady = (vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global()), vectorcraft_plugins::steady::steady_plugins());
    let mut app = blank();
    app.run("shape.rectangle", json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
    let id = id_of(&app.run("symbol.new", json!({"name": "Corner", "registration": 0})).unwrap());
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let st = app.session.active().unwrap();
    let marks = || (outlines(&app, st).into_iter().flat_map(|o| o.paths).collect::<Vec<_>>(), dots(&app, st).registrations);
    let first = marks();
    assert_eq!((first.0.len(), first.1.len()), (1, 1), "an outline and a registration mark");
    let before = vectorcraft_doc::art_boxes_measured();
    assert_eq!(marks(), first);
    assert_eq!(vectorcraft_doc::art_boxes_measured(), before, "the marks use the kept measurements");
    let instance = st.doc.node(id).unwrap();
    assert_eq!(instance.geometric_bounds_with(&st.doc.symbol_boxes()), Some(craft_geom::Rect::new(100.0, 50.0, 180.0, 90.0)));
    assert_eq!(vectorcraft_doc::art_boxes_measured(), before + 1, "new boxes measure the art");
}

/// All visible ordinary instances in Outline, and the ones on a layer with Preview off in Preview.
#[test]
fn outline_registration_points_follow_each_layers_preview() {
    let mut app = blank();
    app.run("shape.rectangle", json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
    let first = id_of(&app.run("symbol.new", json!({"name": "Corner", "registration": 0})).unwrap());
    let first_layer = app.session.active().unwrap().doc.parent_of(first).unwrap();
    app.run("layer.new", json!({"name": "Other"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let second = id_of(&app.run("symbol.place", json!({"name": "Corner", "x": 220, "y": 120})).unwrap());
    app.run("select.none", json!({})).unwrap();
    let mut doc = (*app.session.active().unwrap().doc).clone();
    assert_ne!(doc.parent_of(second), Some(first_layer));
    let points = |doc: &Document, outline| outline_registrations(doc, outline).into_iter().map(|mark| mark.at).collect::<Vec<_>>();
    let corner = Point::new(100.0, 50.0);
    let both = points(&doc, true);
    assert_eq!(both.len(), 2);
    assert!(both.contains(&corner));
    assert!(both.contains(&Point::new(220.0, 120.0)));
    assert!(points(&doc, false).is_empty());
    let NodeKind::Layer { preview, .. } = &mut doc.node_mut(first_layer).unwrap().kind else { panic!("layer fixture") };
    *preview = false;
    assert_eq!(points(&doc, false), [corner]);
    doc.node_mut(first_layer).unwrap().visible = false;
    assert!(points(&doc, false).is_empty());
    assert_eq!(points(&doc, true), [Point::new(220.0, 120.0)]);
}

#[test]
fn selected_symbols_keep_their_registration_mark_in_preview() {
    let mut app = blank();
    app.run("shape.rectangle", json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
    let id = id_of(&app.run("symbol.new", json!({"name": "Corner", "registration": 0})).unwrap());
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let marks = dots(&app, app.session.active().unwrap());
    assert_eq!(marks.registrations, [(Point::new(100.0, 50.0), Color32::BLACK)]);
    app.run("select.none", json!({})).unwrap();
    assert!(dots(&app, app.session.active().unwrap()).registrations.is_empty());
}

#[test]
fn outlined_and_selected_registration_marks_follow_the_instances_projection() {
    let mut app = blank();
    app.run("shape.rectangle", json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap();
    let id = id_of(&app.run("symbol.new", json!({"name": "Corner", "registration": 0})).unwrap());
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let projection = craft_geom::Homography::from_array([1.0, 0.0, 40.0, 0.0, 1.0, 20.0, 0.002, 0.0, 1.0]).unwrap();
    let st = app.session.active_mut().unwrap();
    let node = Arc::make_mut(&mut st.doc).node_mut(id).unwrap();
    node.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment {
        projection: Some(projection.to_array()),
        ..vectorcraft_doc::PerspectiveAttachment::new("left", 0.0)
    }));
    let flat = Point::new(100.0, 50.0);
    let projected = projection.apply(flat).unwrap();
    assert_ne!(flat, projected);
    let st = app.session.active().unwrap();
    assert_eq!(outline_registrations(&st.doc, true).iter().map(|mark| mark.at).collect::<Vec<_>>(), [projected]);
    assert_eq!(dots(&app, st).registrations, [(projected, Color32::BLACK)]);
}

#[test]
fn registration_marks_are_upright_and_use_screen_point_sizes() {
    let center = egui::pos2(60.0, 20.0);
    for arm in [2.0, 4.0] {
        let [horizontal, vertical] = registration_shapes(center, arm, Color32::BLACK);
        for (shape, delta) in [(horizontal, vec2(arm, 0.0)), (vertical, vec2(0.0, arm))] {
            let Shape::LineSegment { points, stroke } = shape else { panic!("registration arm") };
            assert_eq!(points, [center - delta, center + delta]);
            assert_eq!(stroke, Stroke::new(1.0, Color32::BLACK));
        }
    }
}

/// The outlines as (colour, path boxes, key box, revision), for comparing before and after a change.
type Seen = Vec<(Color32, Vec<craft_geom::Rect>, Option<craft_geom::Rect>, u64)>;

fn seen(app: &VectorcraftApp) -> Seen {
    let st = app.session.active().unwrap();
    let boxes = |paths: &[BezPath]| paths.iter().map(|p| p.bounding_box()).collect::<Vec<_>>();
    outlines(app, st).iter().map(|o| (o.color, boxes(&o.paths), o.key.as_ref().map(|k| k.bounding_box()), o.revision)).collect()
}

fn revisions(seen: &Seen) -> Vec<u64> {
    seen.iter().map(|o| o.3).collect()
}

fn marks(app: &VectorcraftApp) -> Anchors {
    anchors(app, app.session.active().unwrap(), app.session.tool_id(), false)
}

/// Every path whose anchors show, with handles or without.
fn shown_paths(anchors: &Anchors) -> Vec<&EditPath> {
    anchors.paths.iter().chain(&anchors.plain).collect()
}

fn all_selected(selection: &PathSelection) -> usize {
    selection.anchors.len() + selection.others.iter().map(|(_, knots)| knots.len()).sum::<usize>()
}

/// A selected top object envelope shows the anchors of its outline, and none while its contents are edited.
#[test]
fn a_top_object_envelope_shows_its_outlines_anchors() {
    let mut app = blank();
    let art = id_of(&app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap());
    let top = id_of(&app.run("path.create", json!({"d": "M100 100 L150 80 L200 100 L200 150 L100 150 Z"})).unwrap());
    app.run("select.set", json!({"ids": [art.0, top.0]})).unwrap();
    let e = id_of(&app.run("object.envelope.makeWithTopObject", json!({})).unwrap());
    app.select_tool("directSelection");
    let shown = |app: &VectorcraftApp| -> Vec<Point> {
        let marks = marks(app);
        let paths = shown_paths(&marks);
        paths.iter().flat_map(|p| p.subpaths.iter().flat_map(|sp| sp.knots.iter().map(|k| k.anchor))).collect()
    };
    assert_eq!(shown(&app), [(100.0, 100.0), (150.0, 80.0), (200.0, 100.0), (200.0, 150.0), (100.0, 150.0)].map(Point::from));
    app.run("object.envelope.editContents", json!({"editing": true})).unwrap();
    app.run("select.set", json!({"ids": [e.0]})).unwrap();
    assert_eq!(shown(&app), vec![]);
}

/// Every change of the document, the selection, the tool or the preferences gives the outlines and anchors of the
/// new state, and the outline's revision follows the paths, the key and the colour it is given.
fn no_stale_marks_after_a_change(tool: &str) {
    let (mut app, curve) = scene();
    app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
    app.select_tool(tool);
    let all = app.session.active().unwrap().selection.objects.clone();
    let ids = |list: &[NodeId]| json!({"ids": list.iter().map(|i| i.0).collect::<Vec<_>>()});
    let start = seen(&app);
    assert!(!start.is_empty(), "the selection is outlined");

    // An edit moves the curve's outline: the paths and the revision change; undo returns both.
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    app.run("object.nudge", json!({"dx": 12, "dy": -5})).unwrap();
    app.run("select.set", ids(&all)).unwrap();
    let edited = seen(&app);
    assert_ne!(edited, start, "after an edit");
    assert_ne!(revisions(&edited), revisions(&start), "an edit changes the revision");
    app.run("edit.undo", json!({})).unwrap();
    app.run("select.set", ids(&all)).unwrap();
    assert_eq!(seen(&app), start, "after an undo the outlines are the first ones, revision included");
    app.run("edit.redo", json!({})).unwrap();
    app.run("select.set", ids(&all)).unwrap();
    assert_eq!(seen(&app), edited, "after a redo");

    // A layer colour changes the colour and the revision, not the paths.
    let layer = app.session.active().unwrap().doc.layers[0].id;
    app.run("layer.setProps", json!({"id": layer.0, "color": "#ff00aa"})).unwrap();
    let recolored = seen(&app);
    assert_ne!(recolored.iter().map(|o| o.0).collect::<Vec<_>>(), edited.iter().map(|o| o.0).collect::<Vec<_>>(), "a layer colour");
    assert_ne!(revisions(&recolored), revisions(&edited), "a colour changes the revision");

    // Fewer objects, then the key object.
    app.run("select.set", ids(&all[..2])).unwrap();
    let fewer = seen(&app);
    assert_eq!(fewer.iter().map(|o| o.1.len()).sum::<usize>(), 2, "one outline per selected object");
    let keyless = revisions(&fewer);
    app.session.active_mut().unwrap().selection.key = Some(curve);
    let keyed = seen(&app);
    assert!(keyed.iter().any(|o| o.2.is_some()), "the key object's outline");
    assert_ne!(revisions(&keyed), keyless, "a key object changes the revision");
    app.session.active_mut().unwrap().selection.key = None;

    // The tool decides what anchors show, and leaves the outlines as they are.
    app.select_tool(if tool == "selection" { "directSelection" } else { "selection" });
    assert_eq!(seen(&app), fewer, "the other tool outlines the same paths");
    app.select_tool(tool);

    // Anchors and a segment of the curve are the selection's own state, not a command's.
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    app.session.active_mut().unwrap().selection.anchors.insert(curve, [(0, 1)].into_iter().collect());
    let one = marks(&app).selection;
    assert_eq!((one.path, one.anchors.clone()), (Some(curve.0), vec![KnotRef::new(0, 1)]), "one anchor of the curve");
    app.session.active_mut().unwrap().selection.anchors.insert(curve, [(0, 2), (0, 3)].into_iter().collect());
    assert_eq!(marks(&app).selection.anchors, vec![KnotRef::new(0, 2), KnotRef::new(0, 3)], "other anchors of the curve");
    app.session.active_mut().unwrap().selection.segments.insert(curve, [(0, 2)].into_iter().collect());
    let segment = marks(&app).selection;
    assert_eq!((segment.segment, segment.anchors.len()), (Some(KnotRef::new(0, 2)), 0), "a segment hollows the anchors");

    // The display preferences.
    app.session.active_mut().unwrap().selection.segments.clear();
    let at_default = marks(&app).options.anchor_size.unwrap();
    app.session.prefs.anchor_size = 6;
    app.session.prefs.handle_style = "hollow".into();
    let options = marks(&app).options;
    assert_eq!((options.anchor_size, options.handles), (Some(at_default + 3.0), HandleStyle::Hollow), "Size 6 is three points up");
    app.session.prefs.show_handles_multiple_anchors = false;
    assert_eq!(marks(&app).handles, HandlesShown::OneAnchor);
    app.session.prefs.show_handles_multiple_anchors = true;
    assert_eq!(marks(&app).handles, HandlesShown::Selected);
}

/// With Show Handles When Multiple Anchors Are Selected off, points of two shapes at one place show
/// their handles with the Shared Points tool; points apart don't.
#[test]
fn shared_points_show_the_handles_of_one_anchor() {
    let mut app = blank();
    let [a, b] = [(), ()].map(|()| id_of(&app.run("path.create", json!({"d": "M40 40 C60 10 90 10 110 40"})).unwrap()));
    app.select_tool("directSelection");
    app.run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    app.session.prefs.show_handles_multiple_anchors = false;
    let pick = |app: &mut VectorcraftApp, second: usize| {
        let anchors = &mut app.session.active_mut().unwrap().selection.anchors;
        anchors.insert(a, [(0, 1)].into());
        anchors.insert(b, [(0, second)].into());
    };
    pick(&mut app, 1);
    assert_eq!(marks(&app).handles, HandlesShown::OneAnchor, "Direct Selection");
    app.select_tool(vectorcraft_tools::shared::ID);
    pick(&mut app, 1);
    assert_eq!(marks(&app).handles, HandlesShown::Selected);
    pick(&mut app, 0);
    assert_eq!(marks(&app).handles, HandlesShown::OneAnchor, "points apart");
}

#[test]
fn no_stale_marks_after_a_change_with_the_selection_tool() {
    no_stale_marks_after_a_change("selection");
}

#[test]
fn no_stale_marks_after_a_change_with_the_direct_selection_tool() {
    no_stale_marks_after_a_change("directSelection");
}

/// Direct Selection edits anchors, and so draws the anchors of a partial selection; the Selection tool, a whole one.
#[test]
fn only_the_chosen_anchors_of_a_partial_selection_are_selected() {
    let (mut app, curve) = scene();
    app.select_tool("directSelection");
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    let NodeKind::Path { path, .. } = &app.session.active().unwrap().doc.node(curve).unwrap().kind else { panic!("a path") };
    assert_eq!(marks(&app).selection.anchors.len(), path.anchor_count(), "selected whole: every anchor");
    app.run("select.anchors", json!({"id": curve.0, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    assert_eq!(marks(&app).selection.anchors, vec![KnotRef::new(0, 2)], "partial: the chosen anchor");
}

#[test]
fn selected_segments_render_endpoint_markers_without_overlay_anchor_selection() {
    let (mut app, curve) = scene();
    app.select_tool("directSelection");
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    app.session.active_mut().unwrap().selection.segments.insert(curve, [(0, 0), (0, 2)].into_iter().collect());

    let anchors = marks(&app);
    assert_eq!(anchors.selection.segment, Some(KnotRef::new(0, 0)));
    assert!(anchors.selection.anchors.is_empty(), "the canvas overlay remains segment-only");
    assert_eq!(anchors.plain.len(), 1, "only endpoint markers are added without handles");
    let marked = &anchors.plain[0];
    assert_eq!(
        marked.color,
        Some(Srgba::from(c32(app.session.active().unwrap().doc.layer_color(curve)))),
        "endpoint markers retain the selected path's layer color"
    );
    let NodeKind::Path { path, .. } = &app.session.active().unwrap().doc.node(curve).unwrap().kind else { panic!("a path") };
    let expected = [path.subpaths[0].anchors[0].p, path.subpaths[0].anchors[1].p, path.subpaths[0].anchors[2].p, path.subpaths[0].anchors[3].p];
    let actual: Vec<_> = marked.subpaths.iter().map(|subpath| subpath.knots[0].anchor).collect();
    assert_eq!(actual, expected, "all selected segments' endpoints are marked");
    assert_eq!(
        anchors.plain_selection.others,
        vec![(curve.0, (0..4).map(|subpath| KnotRef::new(subpath, 0)).collect())],
        "the visual-only markers identify every selected segment endpoint"
    );
}

#[test]
fn clicking_a_segment_selects_its_endpoint_anchors_in_the_document() {
    let (mut app, curve) = canvas_app();
    app.select_tool("directSelection");
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    let ctx = crate::testing::ui_context();
    canvas_frame(&mut app, &ctx, vec![]);
    let at = app.canvas_view().unwrap().to_screen(Point::new(180.0, 65.0));
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    canvas_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
    canvas_frame(&mut app, &ctx, vec![button(true)]);
    canvas_frame(&mut app, &ctx, vec![button(false)]);

    let st = app.session.active().unwrap();
    assert!(st.selection.segments.get(&curve).is_some_and(|segments| segments.len() == 1 && segments.contains(&(0, 2))));
    assert_eq!(st.selection.partial(curve).unwrap().iter().copied().collect::<Vec<_>>(), vec![(0, 2), (0, 3)]);
    let overlay = marks(&app);
    assert_eq!(overlay.selection.segment, Some(KnotRef::new(0, 2)));
    assert!(overlay.selection.anchors.is_empty(), "the overlay represents the click as a segment selection");
}

/// The view the marks are drawn in below: it shows the document's points unchanged.
fn unchanged_view() -> CanvasView {
    CanvasView::new(Rect::from_min_size(egui::Pos2::ZERO, vec2(1000.0, 1000.0)), Point::new(500.0, 500.0), 1.0)
}

/// The two ends and the color of every heavy line the marks of `app`'s selection draw: the selected segments.
fn marked_segments(app: &VectorcraftApp) -> Vec<([(f32, f32); 2], egui::epaint::ColorMode)> {
    marked_segments_in(app, unchanged_view().rect)
}

/// [`marked_segments`] on a canvas of `rect`.
fn marked_segments_in(app: &VectorcraftApp, rect: Rect) -> Vec<([(f32, f32); 2], egui::epaint::ColorMode)> {
    let (anchors, view, look) = (marks(app), unchanged_view(), mark_look(20.0));
    let mut shapes = Vec::new();
    for set in mark_sets(&anchors) {
        mark_shapes(&mut shapes, &set, &view, rect, &look, None);
    }
    let end = |at: &egui::Pos2| (at.x.round(), at.y.round());
    shapes
        .iter()
        .filter_map(|shape| match shape {
            Shape::Path(path) if path.stroke.width == look.thick => {
                Some(([end(path.points.first()?), end(path.points.last()?)], path.stroke.color.clone()))
            }
            Shape::LineSegment { points, stroke } if stroke.width == look.thick => {
                Some((points.each_ref().map(end), egui::epaint::ColorMode::Solid(stroke.color)))
            }
            _ => None,
        })
        .collect()
}

/// Every selected segment is marked in its own layer's color: a curved one, a straight one and the one that closes a
/// path, on two paths at once. A segment toggled out of the selection loses its mark and the others keep theirs.
#[test]
fn every_selected_segment_is_marked() {
    let (mut app, curve) = canvas_app();
    let layer = app.run("layer.new", json!({"name": "Other"})).unwrap()["id"].clone();
    app.run("layer.setProps", json!({"id": layer, "color": "#ff00aa"})).unwrap();
    let triangle = id_of(&app.run("path.create", json!({"d": "M200 200 L260 200 L230 250 Z"})).unwrap());
    app.select_tool("directSelection");
    let solid = |app: &VectorcraftApp, id| egui::epaint::ColorMode::Solid(c32(app.session.active().unwrap().doc.layer_color(id)));
    let (first, second) = (solid(&app, curve), solid(&app, triangle));
    assert_ne!(first, second, "the layers have different colors");

    app.run("select.segments", json!({"id": curve.0, "segments": [[0, 0], [0, 2]]})).unwrap();
    let on_curve = [([(40.0, 40.0), (110.0, 40.0)], first.clone()), ([(180.0, 40.0), (180.0, 90.0)], first)];
    assert_eq!(marked_segments(&app), on_curve, "two segments of one path");

    app.run("select.segments", json!({"id": triangle.0, "segments": [[0, 1], [0, 2]], "mode": "add"})).unwrap();
    let on_triangle = [([(260.0, 200.0), (230.0, 250.0)], second.clone()), ([(230.0, 250.0), (200.0, 200.0)], second)];
    assert_eq!(marked_segments(&app), [on_curve.clone(), on_triangle.clone()].concat(), "and two of another path");

    app.run("select.segments", json!({"id": curve.0, "segments": [[0, 0]], "mode": "toggle"})).unwrap();
    assert_eq!(marked_segments(&app), [&on_curve[1..], &on_triangle[..]].concat(), "one taken out again");
}

/// Selected segments off the canvas draw no line, and one that crosses the canvas with both ends off it does.
#[test]
fn selected_segments_off_the_canvas_draw_no_line() {
    let mut app = blank();
    let frame = id_of(&app.run("path.create", json!({"d": "M100 200 L700 200 L700 600 L100 600 Z"})).unwrap());
    app.select_tool("directSelection");
    app.run("select.segments", json!({"id": frame.0, "segments": [[0, 0], [0, 1], [0, 2], [0, 3]]})).unwrap();
    assert_eq!(marked_segments(&app).len(), 4, "the whole path is on the canvas");
    let canvas = Rect::from_min_max(egui::pos2(300.0, 100.0), egui::pos2(500.0, 300.0));
    let drawn: Vec<_> = marked_segments_in(&app, canvas).into_iter().map(|(ends, _)| ends).collect();
    assert_eq!(drawn, [[(100.0, 200.0), (700.0, 200.0)]], "only the top segment crosses it");

    // Both anchors lie above the canvas and the curve bows down into it.
    let bow = id_of(&app.run("path.create", json!({"d": "M300 50 C300 250 500 250 500 50"})).unwrap());
    app.run("select.segments", json!({"id": bow.0, "segments": [[0, 0]]})).unwrap();
    assert_eq!(marked_segments_in(&app, canvas).len(), 1, "the curve reaches the canvas");
}

/// A selected segment's direction handle whose end lies off the canvas is drawn while its line crosses the canvas, on
/// every selected path.
#[test]
fn a_segments_handle_line_that_crosses_the_canvas_draws() {
    let mut app = blank();
    let [a, b] =
        ["M100 100 C400 100 400 300 100 300", "M100 150 C400 150 400 350 100 350"].map(|d| id_of(&app.run("path.create", json!({"d": d})).unwrap()));
    app.select_tool("directSelection");
    app.session.prefs.show_handles_multiple_anchors = true;
    app.run("select.segments", json!({"id": a.0, "segments": [[0, 0]]})).unwrap();
    app.run("select.segments", json!({"id": b.0, "segments": [[0, 0]], "mode": "add"})).unwrap();
    let canvas = Rect::from_min_max(egui::pos2(50.0, 50.0), egui::pos2(200.0, 200.0));
    let (_, dots) = squares_and_dots_in(&app, &mark_look(20.0), canvas);
    let ends: BTreeSet<_> = dots.iter().map(|dot| (dot.center.x.round() as i32, dot.center.y.round() as i32)).collect();
    assert_eq!(ends, BTreeSet::from([(400, 100), (400, 150)]), "the handles of the two lower anchors stay off the canvas");
}

/// An anchor selected beside a segment of the same path draws filled, as the segment's ends do.
#[test]
fn an_anchor_selected_beside_a_segment_draws_filled() {
    let (mut app, curve) = canvas_app();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": curve.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    app.run("select.segments", json!({"id": curve.0, "segments": [[0, 2]], "mode": "add"})).unwrap();
    let color = c32(app.session.active().unwrap().doc.layer_color(curve));
    let (squares, _) = squares_and_dots(&app, &mark_look(20.0));
    let filled: BTreeSet<_> = squares
        .iter()
        .filter(|square| square.fill == color)
        .map(|square| (square.rect.center().x.round() as i32, square.rect.center().y.round() as i32))
        .collect();
    assert_eq!(filled, BTreeSet::from([(40, 40), (180, 40), (180, 90)]), "the anchor and the segment's two ends, not (110, 40)");
}

/// Shift-clicks with Direct Selection add segments of the same path and of another one, each with its mark, and a
/// Shift-click on a selected segment takes it out.
#[test]
fn shift_clicked_segments_are_all_marked() {
    let (mut app, curve) = canvas_app();
    let triangle = id_of(&app.run("path.create", json!({"d": "M200 200 L260 200 L230 250 Z"})).unwrap());
    app.select_tool("directSelection");
    app.run("select.set", json!({"ids": []})).unwrap();
    let ctx = crate::testing::ui_context();
    canvas_frame(&mut app, &ctx, vec![]);
    let view = app.canvas_view().unwrap();
    let click = |app: &mut VectorcraftApp, x: f64, y: f64, modifiers: egui::Modifiers| {
        let pos = view.to_screen(Point::new(x, y));
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
        for event in [egui::Event::PointerMoved(pos), button(true), button(false)] {
            canvas_frame(app, &ctx, vec![egui::Event::ModifiersChanged(modifiers), event]);
        }
    };
    let marked = |app: &VectorcraftApp| marked_segments(app).into_iter().map(|(ends, _)| ends).collect::<Vec<_>>();
    let (arch, side, top) = ([(40.0, 40.0), (110.0, 40.0)], [(180.0, 40.0), (180.0, 90.0)], [(200.0, 200.0), (260.0, 200.0)]);

    click(&mut app, 180.0, 65.0, egui::Modifiers::NONE);
    assert_eq!(marked(&app), [side]);
    click(&mut app, 75.0, 17.5, egui::Modifiers::SHIFT);
    assert_eq!(marked(&app), [arch, side], "a second segment of the path");
    click(&mut app, 230.0, 200.0, egui::Modifiers::SHIFT);
    assert_eq!(marked(&app), [arch, side, top], "and one of another path");
    click(&mut app, 75.0, 17.5, egui::Modifiers::SHIFT);
    assert_eq!(marked(&app), [side, top], "the second one taken out");
    let segments = &app.session.active().unwrap().selection.segments;
    assert_eq!((segments[&curve].len(), segments[&triangle].len()), (1, 1), "the marks are the selection's segments");
}

/// Every selected segment shows its own two direction handles, also on a second path, and with Show Handles When
/// Multiple Anchors Are Selected off, where an anchor selected beside it shows none. The handles shown are the ones a
/// press takes.
#[test]
fn every_selected_segment_shows_its_handles() {
    let (mut app, curve) = canvas_app();
    let other = id_of(&app.run("path.create", json!({"d": "M40 140 C60 110 90 110 110 140 C130 170 160 170 180 140"})).unwrap());
    app.select_tool("directSelection");
    app.session.prefs.show_handles_multiple_anchors = true;
    let look = mark_look(20.0);
    let ends = |app: &VectorcraftApp| -> BTreeSet<(i32, i32)> {
        squares_and_dots(app, &look).1.iter().map(|dot| (dot.center.x.round() as i32, dot.center.y.round() as i32)).collect()
    };
    app.run("select.segments", json!({"id": curve.0, "segments": [[0, 0], [0, 1]]})).unwrap();
    assert_eq!(marks(&app).plain[0].anchor_count(), 3, "the anchor two segments share is marked once");
    app.run("select.segments", json!({"id": other.0, "segments": [[0, 0]], "mode": "add"})).unwrap();
    assert_eq!(ends(&app), BTreeSet::from([(60, 10), (90, 10), (130, 70), (160, 70), (60, 110), (90, 110)]));

    app.run("select.segments", json!({"id": curve.0, "segments": [[0, 0]]})).unwrap();
    app.run("select.anchors", json!({"id": other.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    let selection = app.session.active().unwrap().selection.clone();
    // The handle ends of both paths where a press begins a drag of the handle, with this selection.
    let dragged = |app: &mut VectorcraftApp| -> BTreeSet<(i32, i32)> {
        let view = app.view_info();
        let all = [(60, 10), (90, 10), (130, 70), (160, 70), (60, 110), (90, 110), (130, 170), (160, 170)];
        all.into_iter()
            .filter(|&(x, y)| {
                app.session.active_mut().unwrap().selection = selection.clone();
                let press = |kind| vectorcraft_tools::PointerEvent::new(kind, f64::from(x), f64::from(y));
                app.session.pointer(&press(vectorcraft_tools::PointerKind::Down), view).unwrap();
                let took = app.session.in_interaction();
                app.session.tool_key(vectorcraft_tools::ToolKey::Escape, Default::default(), view).unwrap();
                app.session.pointer(&press(vectorcraft_tools::PointerKind::Up), view).unwrap();
                app.session.active_mut().unwrap().selection = selection.clone();
                took
            })
            .collect()
    };
    let shown = ends(&app);
    assert_eq!(shown, BTreeSet::from([(60, 10), (90, 10), (60, 110), (90, 110)]), "the segment's, the anchor's and the one facing it");
    assert_eq!(dragged(&mut app), shown, "every handle shown drags, and no other");
    app.session.prefs.show_handles_multiple_anchors = false;
    let shown = ends(&app);
    assert_eq!(shown, BTreeSet::from([(60, 10), (90, 10)]), "the segment's alone: more than one point is selected");
    assert_eq!(dragged(&mut app), shown, "every handle shown drags, and no other");
    app.select_tool("groupSelection");
    assert!(ends(&app).is_empty(), "Group Selection drags no handle");
    app.select_tool("addAnchor");
    assert!(ends(&app).is_empty(), "Add Anchor Point drags no handle");
    app.session.prefs.show_handles_multiple_anchors = true;
    assert_eq!(ends(&app), BTreeSet::from([(60, 10), (90, 10), (60, 110), (90, 110)]));
}

/// With Show Handles When Multiple Anchors Are Selected off, the anchors of selected type on a path count as selected
/// points: one anchor of another path beside them shows no handles, as none of its handles take a press.
#[test]
fn type_on_a_path_beside_an_anchor_hides_the_anchors_handles() {
    let (mut app, curve) = canvas_app();
    let line = id_of(&app.run("path.create", json!({"d": "M40 200 L200 200"})).unwrap());
    let text = id_of(&app.run("text.createInPath", json!({"path": line.0, "mode": "onPath", "text": "Hello"})).unwrap());
    app.select_tool("directSelection");
    app.session.prefs.show_handles_multiple_anchors = false;
    let look = mark_look(20.0);
    app.run("select.anchors", json!({"id": curve.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    assert!(!squares_and_dots(&app, &look).1.is_empty(), "one anchor on its own");
    app.session.active_mut().unwrap().selection.add(text);
    assert!(squares_and_dots(&app, &look).1.is_empty(), "beside the type");
}

/// The instance's outline comes from its symbol's art, which is not part of the instance's node.
#[test]
fn an_edit_of_a_symbol_outlines_its_instance_again() {
    let (mut app, _) = scene();
    let instance = {
        let st = app.session.active().unwrap();
        st.selection.objects.iter().copied().find(|id| matches!(st.doc.node(*id).map(|n| &n.kind), Some(NodeKind::SymbolInstance { .. }))).unwrap()
    };
    app.run("select.set", json!({"ids": [instance.0]})).unwrap();
    let before = seen(&app);
    app.run("symbol.edit", json!({"name": "Mark"})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("object.scale", json!({"sx": 3, "sy": 2})).unwrap();
    app.run("symbol.exitEditing", json!({})).unwrap();
    app.run("select.set", json!({"ids": [instance.0]})).unwrap();
    let after = seen(&app);
    assert_ne!(before[0].1, after[0].1, "the instance is outlined around its edited art");
    assert_ne!(revisions(&before), revisions(&after), "and the revision follows");
}

/// A clip group of a wide rectangle and a square: the group is `(group, wide, square)`.
fn clip_group() -> (VectorcraftApp, NodeId, NodeId) {
    let mut app = blank();
    let wide = id_of(&app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 300, "height": 300})).unwrap());
    let square = id_of(&app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap());
    app.run("select.set", json!({"ids": [wide.0, square.0]})).unwrap();
    let group = id_of(&app.run("object.clippingMask.make", json!({})).unwrap());
    (app, group, wide)
}

#[test]
fn a_selected_clip_group_shows_its_clipping_path_not_its_hidden_art() {
    let (mut app, group, _) = clip_group();
    for tool in ["selection", "directSelection", "groupSelection"] {
        app.select_tool(tool);
        app.run("select.set", json!({"ids": [group.0]})).unwrap();
        let shown = seen(&app);
        assert_eq!(shown.iter().map(|o| o.1.clone()).collect::<Vec<_>>(), vec![vec![craft_geom::Rect::new(100.0, 100.0, 200.0, 200.0)]], "{tool}");
    }
}

#[test]
fn the_art_a_clip_group_clips_shows_whole_when_picked() {
    let (mut app, _, wide) = clip_group();
    app.select_tool("groupSelection");
    app.run("select.set", json!({"ids": [wide.0]})).unwrap();
    assert_eq!(seen(&app)[0].1, vec![craft_geom::Rect::new(0.0, 0.0, 300.0, 300.0)]);
}

#[test]
fn a_clip_group_over_a_huge_path_shows_its_clipping_path() {
    let mut app = blank();
    app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
    let n = OVERLAY_MAX_ANCHORS + 10;
    let points = (0..n).map(|i| format!("L{} {}", 20.0 + 360.0 * i as f64 / n as f64, 100 + (i % 2) * 50)).collect::<String>();
    let huge = id_of(&app.run("path.create", json!({"d": format!("M20 20 {points} Z")})).unwrap());
    let square = id_of(&app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap());
    app.run("select.set", json!({"ids": [huge.0, square.0]})).unwrap();
    let group = id_of(&app.run("object.clippingMask.make", json!({})).unwrap());
    app.select_tool("selection");
    app.run("select.set", json!({"ids": [group.0]})).unwrap();
    assert_eq!(seen(&app)[0].1, vec![craft_geom::Rect::new(100.0, 100.0, 200.0, 200.0)], "the square's outline, not the bounds of the huge art");
    assert_eq!(shown_paths(&marks(&app)).iter().map(|p| p.anchor_count()).sum::<usize>(), 4, "and its four anchors");
}

#[test]
fn a_huge_selection_shows_its_bounds_instead_of_every_outline() {
    let mut app = blank();
    app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
    let points = |n: usize| (0..n).map(|i| format!("L{} {}", 20.0 + 360.0 * i as f64 / n as f64, 100 + (i % 2) * 50)).collect::<String>();
    app.run("path.create", json!({"d": format!("M20 20 {} Z", points(OVERLAY_MAX_ANCHORS + 10))})).unwrap();
    let color = c32(app.session.active().unwrap().doc.layer_color(app.session.active().unwrap().selection.objects[0]));
    let huge = seen(&app);
    assert_eq!((huge.len(), huge[0].0, huge[0].1.len()), (1, color, 1), "one bounds path in the layer colour");
    let st = app.session.active().unwrap();
    assert!(outlines(&app, st)[0].paths[0].elements().len() < 10, "a rectangle, not the outline");
    assert!(shown_paths(&marks(&app)).is_empty(), "no anchors either");
    assert!(dots(&app, st).origins.is_empty());
    app.session.prefs.mark_path_start = true;
    assert!(path_starts(&app, app.session.active().unwrap(), None).is_empty(), "no rings while only the bounds show");
    app.run("edit.undo", json!({})).unwrap();
    app.run("path.create", json!({"d": format!("M20 20 {} Z", points(200))})).unwrap();
    let st = app.session.active().unwrap();
    assert!(outlines(&app, st)[0].paths[0].elements().len() > 200, "a path of few points is outlined whole");
    assert_eq!(shown_paths(&marks(&app)).len(), 1);
    assert_eq!(path_starts(&app, st, None).len(), 1, "the smaller selection shows its ring");
}

/// Anchors and handles cost far more to draw than outlines: a selection with too many points for them keeps its
/// outlines but marks no anchors, under the Direct Selection tool too (#10697).
#[test]
fn a_selection_with_too_many_points_to_mark_keeps_its_outlines() {
    let mut app = blank();
    let points = |n: usize| (0..n).map(|i| format!("L{} {}", 20.0 + 360.0 * i as f64 / n as f64, 100 + (i % 2) * 50)).collect::<String>();
    app.select_tool("directSelection");
    app.run("path.create", json!({"d": format!("M20 20 {} Z", points(OVERLAY_MAX_EDIT_ANCHORS + 10))})).unwrap();
    let st = app.session.active().unwrap();
    assert!(outlines(&app, st)[0].paths[0].elements().len() > OVERLAY_MAX_EDIT_ANCHORS, "the whole outline, not the bounds");
    assert!(shown_paths(&marks(&app)).is_empty(), "no anchors");
    app.run("edit.undo", json!({})).unwrap();
    app.run("path.create", json!({"d": format!("M20 20 {} Z", points(OVERLAY_MAX_EDIT_ANCHORS - 10))})).unwrap();
    assert_eq!(shown_paths(&marks(&app)).len(), 1, "fewer points mark their anchors");
}

/// On a path with too many points to mark, the anchors selected with Direct Selection, and the ends of a selected
/// segment, still show with the handles that drag. Selecting the whole path marks none.
#[test]
fn a_path_with_too_many_points_to_mark_shows_its_selected_anchors() {
    let mut app = blank();
    let n = OVERLAY_MAX_EDIT_ANCHORS + 10;
    let points = (0..n).map(|i| format!("L{} {}", 20.0 + 360.0 * i as f64 / n as f64, 200 + (i % 2) * 50)).collect::<String>();
    app.select_tool("directSelection");
    let dense = id_of(&app.run("path.create", json!({"d": format!("M20 100 C20 140 80 140 80 100 S140 60 140 100 {points}")})).unwrap());
    app.session.prefs.show_handles_multiple_anchors = true;
    let look = mark_look(2.0);
    // Where the anchors and the handle ends are drawn, each place once.
    let drawn = |app: &VectorcraftApp| {
        let (squares, dots) = squares_and_dots(app, &look);
        let place = |at: egui::Pos2| (at.x.round() as i32, at.y.round() as i32);
        let anchors: BTreeSet<_> = squares.iter().map(|s| place(s.rect.center())).collect();
        let ends: BTreeSet<_> = dots.iter().map(|d| place(d.center)).collect();
        (anchors, ends)
    };
    let places = |at: &[(i32, i32)]| at.iter().copied().collect::<BTreeSet<_>>();
    assert_eq!(drawn(&app), (places(&[]), places(&[])), "the whole path");

    app.run("select.anchors", json!({"id": dense.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    let one = (places(&[(20, 100), (80, 100), (140, 100)]), places(&[(20, 140), (80, 60), (80, 140), (140, 60)]));
    assert_eq!(drawn(&app), one, "one anchor with both its handles, and the anchors beside it with the handles that face it");
    app.session.prefs.show_handles_multiple_anchors = false;
    assert_eq!(drawn(&app), one, "a lone anchor keeps its handles with the preference off");
    app.run("select.anchors", json!({"id": dense.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    assert_eq!(drawn(&app), (places(&[(20, 100), (80, 100)]), places(&[])), "two anchors without handles with the preference off");

    app.session.prefs.show_handles_multiple_anchors = true;
    app.run("select.segments", json!({"id": dense.0, "segments": [[0, 0]], "mode": "set"})).unwrap();
    assert_eq!(drawn(&app), (places(&[(20, 100), (80, 100)]), places(&[(20, 140), (80, 140)])), "a segment's ends with the handles on it");

    // The anchors of a second path selected with it show too, whole only under a tool that drags its handles.
    let small = id_of(&app.run("path.create", json!({"d": "M300 300 C300 330 360 330 360 300"})).unwrap());
    app.run("select.anchors", json!({"id": dense.0, "anchors": [[0, 1]], "mode": "add"})).unwrap();
    let both = (
        places(&[(20, 100), (80, 100), (140, 100), (300, 300), (360, 300)]),
        places(&[(20, 140), (80, 60), (80, 140), (140, 60), (300, 330), (360, 330)]),
    );
    assert_eq!(drawn(&app), both, "the whole second path and one anchor of the first");
    let st = app.session.active().unwrap();
    let keys = |tool: &str| anchors(&app, st, tool, false).paths.iter().map(|p| p.key).collect::<Vec<_>>();
    assert_eq!(keys("directSelection"), [small.0, dense.0]);
    assert_eq!(keys("selection"), [dense.0], "the Selection tool drags no handles of a path selected whole");

    // The anchors of type on a path count as selected anchors, though the tool draws them.
    let text = id_of(&app.run("text.createInPath", json!({"path": small.0, "mode": "onPath", "text": "Along"})).unwrap());
    app.run("select.set", json!({"ids": [text.0]})).unwrap();
    app.run("select.anchors", json!({"id": dense.0, "anchors": [[0, 1]], "mode": "add"})).unwrap();
    assert_eq!(drawn(&app), one, "beside type on a path");
    app.session.prefs.show_handles_multiple_anchors = false;
    assert_eq!(drawn(&app), (places(&[(80, 100)]), places(&[])), "beside type on a path, with the preference off");
}

#[test]
fn the_key_object_has_its_own_outline() {
    let (mut app, curve) = scene();
    let ids = app.session.active().unwrap().selection.objects.clone();
    app.run("select.key", json!({"id": curve.0})).unwrap();
    let st = app.session.active().unwrap();
    let want = node_outline(st.doc.node(curve).unwrap(), &st.doc.node_boxes(), ViewHides::default());
    let color = c32(st.doc.layer_color(curve));
    let out = outlines(&app, st);
    let key = out.iter().find(|o| o.color == color).and_then(|o| o.key.as_ref()).unwrap();
    assert_eq!(key.bounding_box(), want.bounding_box());
    assert_eq!(out.iter().filter(|o| o.key.is_some()).count(), 1, "one key outline");
    assert_eq!(out.iter().map(|o| o.paths.len()).sum::<usize>(), ids.len(), "the selection's own outlines stay");
}

/// A file with a 40 × 40 px red PNG in a new temporary folder named `name`.
fn red_png(name: &str) -> std::path::PathBuf {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType};
    let png = vectorcraft_testkit::temp_dir(name).join("red.png");
    let image = Image::from_raw(40, 40, ChannelLayout::Rgba, SampleType::U8, [200u8, 40, 40, 255].repeat(40 * 40)).unwrap();
    std::fs::write(&png, craft_image_codecs::encode(&image, Format::Png, &EncodeOptions::default()).unwrap()).unwrap();
    png
}

/// The two lines from corner to corner of `[tl, tr, br, bl]`.
fn cross_of([tl, tr, br, bl]: [Point; 4]) -> Vec<PathEl> {
    vec![PathEl::MoveTo(tl), PathEl::LineTo(br), PathEl::MoveTo(tr), PathEl::LineTo(bl)]
}

/// The outline of `[tl, tr, br, bl]`: its corners joined by straight lines.
fn frame_of([tl, tr, br, bl]: [Point; 4]) -> Vec<PathEl> {
    vec![PathEl::MoveTo(tl), PathEl::LineTo(tr), PathEl::LineTo(br), PathEl::LineTo(bl), PathEl::ClosePath]
}

/// A selected linked image and a selected placed document are crossed from corner to corner, on a turned or
/// distorted image along its frame; a selected embedded image shows its outline alone, along its frame when turned or
/// distorted. The key object's outline and the hover outline are not crossed (#9080).
#[test]
fn a_selected_linked_image_is_crossed_and_an_embedded_one_is_not() {
    let png = red_png("selection-linked");
    let placed = png.with_file_name("art.vectorcraft");
    std::fs::write(&placed, vectorcraft_format::save_file(&vectorcraft_doc::Document::new(60.0, 40.0))).unwrap();
    let mut app = blank();
    let place = |app: &mut VectorcraftApp, path: &std::path::Path, link: bool, at: [f64; 2]| {
        NodeId(app.run("file.place", json!({"path": path, "link": link, "at": at})).unwrap()["ids"][0].as_u64().unwrap())
    };
    let linked = place(&mut app, &png, true, [100.0, 120.0]);
    let embedded = place(&mut app, &png, false, [300.0, 120.0]);
    let document = place(&mut app, &placed, true, [200.0, 230.0]);
    let corners = |app: &VectorcraftApp, id: NodeId| {
        let n = app.session.active().unwrap().doc.node(id).unwrap();
        match &n.kind {
            NodeKind::PlacedDocument(p) => p.corners(),
            _ => n.image_corners().unwrap(),
        }
    };
    // Whether the selection's outlines hold a path made of `els`.
    let drawn = |app: &VectorcraftApp, els: &[PathEl]| {
        outlines(app, app.session.active().unwrap()).iter().any(|o| o.paths.iter().any(|p| p.elements() == els))
    };
    // Whether `id` is crossed, and whether it is outlined along its frame.
    let marked = |app: &VectorcraftApp, id: NodeId| (drawn(app, &cross_of(corners(app, id))), drawn(app, &frame_of(corners(app, id))));
    app.run("select.all", json!({})).unwrap();
    assert_eq!(marked(&app, linked), (true, true), "a linked image");
    assert!(drawn(&app, &cross_of(corners(&app, document))), "a placed document");
    assert_eq!(marked(&app, embedded), (false, true), "an embedded image");
    assert_eq!(outlines(&app, app.session.active().unwrap()).iter().map(|o| o.paths.len()).sum::<usize>(), 5, "three outlines and two crosses");
    app.run("select.set", json!({"ids": [linked.0, embedded.0]})).unwrap();
    app.run("object.rotate", json!({"angle": 30})).unwrap();
    assert_eq!(marked(&app, linked), (true, true), "a turned linked image, along its frame");
    assert_eq!(marked(&app, embedded), (false, true), "a turned embedded image, outlined along its frame");
    // Move each image's bottom right corner up its right side, so its corners no longer make a parallelogram.
    app.session
        .edit("Distort", |doc, _| {
            for id in [linked, embedded] {
                if let Some(n) = doc.node_mut(id)
                    && let Some([tl, tr, br, bl]) = n.image_corners()
                {
                    n.set_image_corners([tl, tr, br.lerp(tr, 0.4), bl]).map_err(|e| vectorcraft_engine::EngineError::Other(format!("{e:?}")))?;
                }
            }
            Ok(())
        })
        .unwrap();
    let doc = &app.session.active().unwrap().doc;
    assert!([linked, embedded].iter().all(|id| doc.node(*id).unwrap().is_distorted_image()), "both images are distorted");
    assert_eq!(marked(&app, linked), (true, true), "a distorted linked image, corner to corner");
    assert_eq!(marked(&app, embedded), (false, true), "a distorted embedded image, outlined along its frame");
    // The key object's outline is its frame alone, and so is the hover outline.
    for id in [linked, embedded] {
        app.run("select.key", json!({"id": id.0})).unwrap();
        let st = app.session.active().unwrap();
        let key = outlines(&app, st).into_iter().find_map(|o| o.key).unwrap();
        assert_eq!(key.elements(), frame_of(corners(&app, id)).as_slice(), "the key object's outline of {id:?}");
        assert_eq!(
            outline_of(&app.canvas.hover_outline, st, id, ViewHides::default(), false).unwrap().path.elements(),
            frame_of(corners(&app, id)).as_slice(),
            "the hover outline of {id:?}"
        );
    }
}

/// The selection's outlines count the ends of the lines that cross linked images toward the overlay's limit; the
/// hover outline and the key object's outline, which draw no such lines, do not (#9080).
#[test]
fn the_overlay_limit_counts_crossing_lines_only_where_they_are_drawn() {
    use super::super::outline::{too_many_anchors, too_many_marks};
    let image = |link: Option<vectorcraft_doc::LinkInfo>| {
        let im = vectorcraft_doc::ImageObject {
            key: "k".into(),
            width: 10,
            height: 10,
            xf: craft_geom::Affine::IDENTITY,
            link,
            placement: Default::default(),
            pixels: None,
        };
        vectorcraft_doc::Node::new(NodeId(1), NodeKind::Image(Box::new(im)))
    };
    // Four corners each fit; with the four ends of the crossing lines they do not.
    let count = OVERLAY_MAX_ANCHORS / 6;
    let linked = vec![image(Some(vectorcraft_doc::LinkInfo { path: "/a.png".into(), ..Default::default() })); count];
    let embedded = vec![image(None); count];
    let all = ViewHides::default();
    assert!(!too_many_anchors(&linked, all) && too_many_marks(&linked, all), "linked images");
    assert!(!too_many_anchors(&embedded, all) && !too_many_marks(&embedded, all), "embedded images");
}

/// Every line of point type counts toward the most points an outline is drawn for, as each shows its baseline.
#[test]
fn the_baselines_of_point_type_count_toward_the_outline_limit() {
    let lines = |count: usize| {
        let mut t = vectorcraft_doc::TextObject::point(Point::ZERO, "a", Default::default());
        t.cached_baselines = vec![(Point::ZERO, Point::new(10.0, 0.0)); count];
        vectorcraft_doc::Node::new(NodeId(1), NodeKind::Text(Box::new(t)))
    };
    let all = ViewHides::default();
    assert!(!too_many_anchors([&lines(2)], all));
    let long = lines(OVERLAY_MAX_ANCHORS / 2 + 1);
    assert!(too_many_anchors([&long], all) && too_many_marks([&long], all));
    assert!(!too_many_to_mark_anchors([&long], all), "a baseline has no anchor squares or handles");
}

/// A selected group outlines, marks and crosses only the members the canvas draws: a hidden member and a linked image
/// in a hidden group inside it leave no outline, anchors or crossing lines, in the selection's marks and in the hover
/// outline. Hiding them shows the same as deleting them.
#[test]
fn a_selected_group_leaves_its_hidden_members_unmarked() {
    let png = red_png("selection-hidden");
    let mut app = blank();
    app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
    let left = id_of(&app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 20, "height": 20})).unwrap());
    let right = id_of(&app.run("shape.rectangle", json!({"x": 330, "y": 230, "width": 20, "height": 20})).unwrap());
    let hidden = id_of(&app.run("shape.rectangle", json!({"x": 120, "y": 100, "width": 40, "height": 40})).unwrap());
    let linked = app.run("file.place", json!({"path": png, "link": true, "at": [240.0, 150.0]})).unwrap()["ids"][0].as_u64().unwrap();
    app.run("select.set", json!({"ids": [linked]})).unwrap();
    let inner = id_of(&app.run("object.group", json!({})).unwrap());
    app.run("select.set", json!({"ids": [left.0, right.0, hidden.0, inner.0]})).unwrap();
    let group = id_of(&app.run("object.group", json!({})).unwrap());
    // With the group selected after the commands `edit`: its outline paths, the paths that show anchors with their
    // anchor count, and its hover outline.
    let shown = |app: &mut VectorcraftApp, edit: &[(&str, serde_json::Value)]| {
        for (command, params) in edit {
            app.run(command, params.clone()).unwrap();
        }
        app.run("select.set", json!({"ids": [group.0]})).unwrap();
        let st = app.session.active().unwrap();
        let outlined: Vec<Vec<PathEl>> = outlines(app, st).into_iter().flat_map(|o| o.paths).map(|p| p.elements().to_vec()).collect();
        let anchored = shown_paths(&marks(app)).iter().map(|p| p.anchor_count()).collect::<Vec<_>>();
        let hovered = outline_of(&app.canvas.hover_outline, st, group, view_hides(app), false).map(|h| h.path.elements().to_vec());
        (outlined, anchored, hovered)
    };
    let both = shown(&mut app, &[]);
    let without = shown(&mut app, &[("select.set", json!({"ids": [hidden.0, inner.0]})), ("edit.clear", json!({}))]);
    let with_hidden = shown(&mut app, &[("edit.undo", json!({})), ("select.set", json!({"ids": [hidden.0, inner.0]})), ("object.hide", json!({}))]);
    assert_ne!(both, without, "the marks show every member");
    assert_eq!(without.1, vec![4, 4], "the anchors of the two visible members");
    assert_eq!(with_hidden, without, "hidden members are not marked");
}

/// A selected group leaves out a member made into a guide while the guides are hidden, as the canvas does: its
/// outlines, anchors and hover outline are the same as with that member deleted. With the guides shown, the guide is
/// marked too.
#[test]
fn a_selected_group_leaves_out_its_guides_while_guides_are_hidden() {
    let mut app = blank();
    app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
    let path = id_of(&app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 20, "height": 20})).unwrap());
    let guide = id_of(&app.run("shape.rectangle", json!({"x": 200, "y": 150, "width": 40, "height": 40})).unwrap());
    app.run("select.set", json!({"ids": [guide.0]})).unwrap();
    app.run("view.guides.make", json!({})).unwrap();
    app.run("select.set", json!({"ids": [path.0, guide.0]})).unwrap();
    let group = id_of(&app.run("object.group", json!({})).unwrap());
    assert!(
        matches!(app.session.active().unwrap().doc.node(guide).map(|n| &n.kind), Some(NodeKind::Path { guide: true, .. })),
        "the group holds a guide"
    );
    // With the group selected: the boxes of its outline paths, the paths that show anchors, and its hover outline's box.
    let shown = |app: &mut VectorcraftApp| {
        app.run("select.set", json!({"ids": [group.0]})).unwrap();
        let st = app.session.active().unwrap();
        let outlined: Vec<craft_geom::Rect> = outlines(app, st).into_iter().flat_map(|o| o.paths).map(|p| p.bounding_box()).collect();
        let anchored = shown_paths(&marks(app)).iter().map(|p| p.anchor_count()).collect::<Vec<_>>();
        let hovered = outline_of(&app.canvas.hover_outline, st, group, view_hides(app), false).map(|h| h.path.bounding_box());
        (outlined, anchored, hovered)
    };
    let both = shown(&mut app);
    app.run("view.guides", json!({})).unwrap();
    assert!(!app.ui.view.guides_shown(), "the guides are hidden");
    let guides_hidden = shown(&mut app);
    app.run("view.guides", json!({})).unwrap();
    app.run("select.set", json!({"ids": [guide.0]})).unwrap();
    app.run("edit.clear", json!({})).unwrap();
    let without = shown(&mut app);
    assert_eq!(both.1.len(), 2, "with the guides shown, the guide shows its anchors too: {both:?}");
    assert_ne!(both, without, "with the guides shown, the guide is marked");
    assert_eq!(guides_hidden, without, "with the guides hidden, only the path is marked");
}

/// A selected layer leaves out the art of a template sublayer while View › Hide Template is on, and a group a guide
/// while the guides are hidden: their outlines and the overlay's point limit count only what the canvas draws.
#[test]
fn the_marks_leave_out_template_layers_and_guides_the_view_hides() {
    use super::super::outline::{node_outline, too_many_anchors, too_many_marks};
    use craft_geom::SubPath;
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, LayerColor, Node};
    let rect = |id: u64, r: craft_geom::Rect| Node::path(NodeId(id), craft_geom::shapes::rectangle(r), Appearance::default());
    let path = Arc::new(rect(2, craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)));
    let points: Vec<Point> = (0..=OVERLAY_MAX_ANCHORS).map(|i| Point::new(i as f64, 0.0)).collect();
    let mut many = Node::path(NodeId(3), PathData::single(SubPath::polyline(&points, false)), Appearance::default());
    let mut template = Node::layer(NodeId(4), "Template", LayerColor::Preset(1));
    if let NodeKind::Layer { template: on, children, .. } = &mut template.kind {
        *on = true;
        children.push(Arc::new(many.clone()));
    }
    let mut layer = Node::layer(NodeId(5), "Layer", LayerColor::Preset(0));
    if let Some(children) = layer.children_mut() {
        children.extend([Arc::new(template), path.clone()]);
    }
    if let NodeKind::Path { guide, .. } = &mut many.kind {
        *guide = true;
    }
    let group = Node::group(NodeId(6), vec![Arc::new(many), path.clone()]);
    let doc = vectorcraft_doc::Document::new(300.0, 300.0);
    let boxes = doc.node_boxes();
    let alone = node_outline(&path, &boxes, ViewHides::default()).bounding_box();
    let mut wrong = vec![];
    for (n, what, hides) in [
        (&layer, "a layer with a template sublayer", ViewHides { templates: true, guides: false }),
        (&group, "a group with a guide", ViewHides { templates: false, guides: true }),
    ] {
        for (hides, hidden) in [(ViewHides::default(), false), (hides, true)] {
            let outline = node_outline(n, &boxes, hides).bounding_box();
            if (outline == alone) != hidden || too_many_anchors([n], hides) == hidden || too_many_marks([n], hides) == hidden {
                wrong.push(format!("{what}, hidden by the view: {hidden}"));
            }
        }
    }
    assert!(wrong.is_empty(), "the marks count only what the view draws: {wrong:?}");
    // A compound path made into a guide draws every path, so each stays outlined while the guides are hidden.
    let guide_rect = |id: u64, r: craft_geom::Rect| {
        let mut n = rect(id, r);
        if let NodeKind::Path { guide, .. } = &mut n.kind {
            *guide = true;
        }
        Arc::new(n)
    };
    let compound = Node::new(
        NodeId(7),
        NodeKind::Compound {
            children: vec![
                guide_rect(8, craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)),
                guide_rect(9, craft_geom::Rect::new(30.0, 30.0, 70.0, 70.0)),
            ],
            rule: craft_geom::FillRule::EvenOdd,
        },
    );
    let contours = |hides| node_outline(&compound, &boxes, hides).elements().iter().filter(|e| matches!(e, PathEl::MoveTo(_))).count();
    assert_eq!(contours(ViewHides { templates: false, guides: true }), contours(ViewHides::default()), "a compound path keeps its guide paths");
}

/// The overlay's limit counts the points of the members the highlight outlines: a hidden member of a group, a blend, a
/// repeat or an intertwine, and the art of a hidden sublayer, do not count toward it.
#[test]
fn the_overlay_limit_leaves_out_hidden_members() {
    use super::super::outline::{too_many_anchors, too_many_marks};
    use craft_geom::SubPath;
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, LayerColor, Node};
    let points: Vec<Point> = (0..=OVERLAY_MAX_ANCHORS).map(|i| Point::new(i as f64, 0.0)).collect();
    let many = Arc::new(Node::path(NodeId(2), PathData::single(SubPath::polyline(&points, false)), Appearance::default()));
    let few = Arc::new(Node::path(NodeId(3), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default()));
    let mut wrong = vec![];
    for visible in [true, false] {
        let mut member = (*many).clone();
        member.visible = visible;
        let members = || vec![Arc::new(member.clone()), few.clone()];
        let group = Node::group(NodeId(1), members());
        let blend = Node::new(NodeId(6), NodeKind::Blend { children: members(), spec: Default::default() });
        let repeat = Node::new(NodeId(7), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(members(), 0.0, 0.0)));
        let intertwine = Node::new(NodeId(8), NodeKind::Intertwine { children: members() });
        let mut sublayer = Node::layer(NodeId(5), "Sublayer", LayerColor::Preset(1));
        sublayer.visible = visible;
        if let Some(children) = sublayer.children_mut() {
            children.push(many.clone());
        }
        let mut layer = Node::layer(NodeId(4), "Layer", LayerColor::Preset(0));
        if let Some(children) = layer.children_mut() {
            children.extend([Arc::new(sublayer), few.clone()]);
        }
        for (n, what) in [(&group, "a group"), (&blend, "a blend"), (&repeat, "a repeat"), (&intertwine, "an intertwine"), (&layer, "a layer")] {
            if too_many_anchors([n], ViewHides::default()) != visible || too_many_marks([n], ViewHides::default()) != visible {
                wrong.push(format!("{what}, member visible: {visible}"));
            }
        }
    }
    assert!(wrong.is_empty(), "the limit is crossed only by visible points: {wrong:?}");
}

#[test]
fn the_anchors_of_a_container_selected_whole_draw_selected() {
    let (mut app, _) = scene();
    let group = {
        let st = app.session.active().unwrap();
        st.selection.objects.iter().copied().find(|id| matches!(st.doc.node(*id).map(|n| &n.kind), Some(NodeKind::Group { .. }))).unwrap()
    };
    app.select_tool("directSelection");
    app.run("select.set", json!({"ids": [group.0]})).unwrap();
    let shown = marks(&app);
    // The ellipse's four anchors and the square's four, drawn without handles: the tools drag only the handles of a
    // path selected itself.
    assert_eq!(all_selected(&shown.plain_selection), 8);
    assert_eq!(shown.plain.len(), 2);
    assert!(shown.paths.is_empty() && all_selected(&shown.selection) == 0, "no member's handles show");
}

/// With Hide Anchor Points with the Selection and Shape Tools off, the Selection tool shows a path selected whole with
/// every anchor selected and no direction handles; Direct Selection shows the same path's handles, and a partial selection's anchors keep theirs under either tool.
#[test]
fn the_selection_tool_shows_a_whole_paths_anchors_without_handles() {
    let (mut app, curve) = scene();
    let count = {
        let NodeKind::Path { path, .. } = &app.session.active().unwrap().doc.node(curve).unwrap().kind else { panic!("a path") };
        path.anchor_count()
    };
    app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
    app.select_tool("selection");
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    let shown = marks(&app);
    assert!(shown.paths.is_empty(), "no path of the Selection tool's marks shows handles");
    assert_eq!(shown.plain.iter().map(|p| p.key).collect::<Vec<_>>(), vec![curve.0]);
    assert_eq!(all_selected(&shown.plain_selection), count, "every anchor draws selected");

    app.select_tool("directSelection");
    let direct = marks(&app);
    assert!(direct.plain.is_empty(), "Direct Selection draws the path with its handles");
    assert_eq!((direct.selection.path, direct.selection.anchors.len()), (Some(curve.0), count));

    app.select_tool("selection");
    app.run("select.anchors", json!({"id": curve.0, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    let partial = marks(&app);
    assert!(partial.plain.is_empty(), "a partial selection keeps its anchor's handles");
    assert_eq!(partial.selection.anchors, vec![KnotRef::new(0, 2)]);
}

/// With the Transform Each switch on, the Selection tool's box is the key object's, and a shape tool's stays around the
/// whole selection.
#[test]
fn the_selection_tool_shows_the_key_objects_box_with_transform_each() {
    let mut app = blank();
    let [key, other] = [10, 200].map(|x| id_of(&app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 40, "height": 40})).unwrap()).0);
    app.run("select.set", json!({"ids": [key, other]})).unwrap();
    app.run("select.key", json!({"id": key})).unwrap();
    let width = |app: &mut VectorcraftApp, tool: &str| {
        app.select_tool(tool);
        super::super::widgets::bounding_box(app, tool).unwrap().obox.rect.width()
    };
    assert_eq!(width(&mut app, "selection"), 230.0);
    app.run("object.transformEachByKey", json!({"on": true})).unwrap();
    assert_eq!([width(&mut app, "selection"), width(&mut app, "rectangle")], [40.0, 230.0]);
}

/// The Selection tool and a shape tool show a large group's outline and bounding box without its members' anchors, and
/// other tools show the anchors. With Hide Anchor Points with the Selection and Shape Tools off, every tool shows them.
#[test]
fn the_selection_and_shape_tools_hide_the_anchors_of_a_large_group() {
    let mut app = blank();
    let ids: Vec<u64> = (0..200)
        .map(|i| {
            let (x, y) = (10 + (i % 20) * 18, 10 + (i / 20) * 25);
            id_of(&app.run("shape.rectangle", json!({"x": x, "y": y, "width": 10, "height": 10})).unwrap()).0
        })
        .collect();
    app.run("select.set", json!({"ids": ids})).unwrap();
    let group = id_of(&app.run("object.group", json!({})).unwrap());
    app.run("select.set", json!({"ids": [group.0]})).unwrap();
    for tool in ["selection", "rectangle"] {
        app.select_tool(tool);
        assert!(shown_paths(&marks(&app)).is_empty(), "{tool} shows no anchors");
        assert!(super::super::widgets::bounding_box(&mut app, tool).is_some(), "{tool} shows the bounding box");
        let outlined = seen(&app);
        assert!(!outlined.is_empty(), "{tool} shows the outlines");

        app.run("prefs.set", json!({"key": "hideAnchorsWithSelectionAndShapeTools", "value": false})).unwrap();
        assert_eq!(all_selected(&marks(&app).plain_selection), 4 * ids.len(), "{tool} shows every member's anchors");
        assert_eq!(seen(&app), outlined, "{tool} keeps the outlines");
        app.run("prefs.set", json!({"key": "hideAnchorsWithSelectionAndShapeTools", "value": true})).unwrap();
    }
    for tool in ["directSelection", "lineSegment"] {
        app.select_tool(tool);
        assert_eq!(app.session.tool_id(), tool);
        assert_eq!(all_selected(&marks(&app).plain_selection), 4 * ids.len(), "{tool} shows every member's anchors");
    }
}

/// Where the anchors of whole objects are hidden, a mark stays where nothing else shows the selection: on a path of one
/// anchor, and on the subpaths of a path whose points are all in one place.
#[test]
fn hidden_anchors_leave_the_marks_of_points_without_an_outline() {
    let mut app = blank();
    app.select_tool("selection");
    let point = id_of(&app.run("path.create", json!({"d": "M40 40"})).unwrap());
    app.run("select.set", json!({"ids": [point.0]})).unwrap();
    assert_eq!(all_selected(&marks(&app).plain_selection), 1, "the lone anchor is marked");

    let line = id_of(&app.run("path.create", json!({"d": "M100 40 L150 40"})).unwrap());
    let (alone, doubled) = (Point::new(120.0, 80.0), Point::new(140.0, 80.0));
    let st = app.session.active_mut().unwrap();
    let NodeKind::Path { path, .. } = &mut Arc::make_mut(&mut st.doc).node_mut(line).unwrap().kind else { panic!("a path") };
    // The outer handle of an open path's end is not part of its outline; a handle inside it is, unless it is too short
    // to bend the line.
    let mut collapsed = SubPath::polyline(&[doubled, doubled], false);
    collapsed.anchors.first_mut().unwrap().h_in = Point::new(170.0, 60.0);
    collapsed.anchors.first_mut().unwrap().h_out = Point::new(doubled.x + craft_geom::EPS / 2.0, doubled.y);
    let mut looped = SubPath::polyline(&[doubled, doubled], false);
    looped.anchors.first_mut().unwrap().h_out = Point::new(170.0, 60.0);
    path.subpaths.extend([SubPath::polyline(&[alone], false), collapsed, looped]);
    app.run("select.set", json!({"ids": [line.0]})).unwrap();
    let shown = marks(&app);
    let selected: Vec<Point> = shown
        .plain_selection
        .others
        .iter()
        .flat_map(|(_, knots)| knots)
        .map(|knot| shown.plain[0].knot(*knot).expect("a selected anchor is one of the path's").anchor)
        .collect();
    assert_eq!(selected, [alone, doubled, doubled], "the anchors of the line and the loop are hidden");
}

/// With Hide Anchor Points with the Selection and Shape Tools on, anchors and segments picked with Direct Selection still
/// show under the Selection tool, as they do with it off.
#[test]
fn hidden_anchors_leave_the_marks_of_picked_anchors_and_segments() {
    let (mut app, curve) = scene();
    app.select_tool("selection");
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    let selection = |app: &mut VectorcraftApp, hide: bool| {
        app.session.prefs.hide_anchors_with_selection_and_shape_tools = hide;
        let shown = marks(app);
        (shown.paths.len(), shown.plain.len(), shown.selection.anchors.clone(), shown.selection.segment)
    };
    app.run("select.anchors", json!({"id": curve.0, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    let picked = selection(&mut app, true);
    assert_eq!(picked.2, vec![KnotRef::new(0, 2)]);
    assert_eq!(picked, selection(&mut app, false), "a picked anchor");

    let picks = &mut app.session.active_mut().unwrap().selection;
    picks.anchors.clear();
    picks.segments.insert(curve, [(0, 1)].into_iter().collect());
    let picked = selection(&mut app, true);
    assert_eq!(picked.3, Some(KnotRef::new(0, 1)));
    assert_eq!(picked, selection(&mut app, false), "a picked segment");
}

/// The Selection tool hides the points of a gradient mesh, an envelope and a blend's spine with the anchors of paths,
/// while their lines stay.
#[test]
fn the_selection_tool_hides_the_points_of_meshes_envelopes_and_spines() {
    type Change = fn(&mut VectorcraftApp);
    fn rectangle(app: &mut VectorcraftApp) -> NodeId {
        id_of(&app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap())
    }
    let cases: [(&str, Change); 4] = [
        ("a mesh", |app| {
            rectangle(app);
            app.run("object.mesh.create", json!({"rows": 2, "cols": 2})).unwrap();
        }),
        ("an envelope", |app| {
            let art = rectangle(app);
            let top = id_of(&app.run("path.create", json!({"d": "M100 100 L150 80 L200 100 L200 150 L100 150 Z"})).unwrap());
            app.run("select.set", json!({"ids": [art.0, top.0]})).unwrap();
            app.run("object.envelope.makeWithTopObject", json!({})).unwrap();
        }),
        ("a warp", |app| {
            rectangle(app);
            app.run("object.envelope.makeWithWarp", json!({"style": "arc", "bend": 20})).unwrap();
        }),
        ("a blend", |app| {
            let (whole, _) = turned_bar(app);
            app.run("select.set", json!({"ids": [whole.0]})).unwrap();
        }),
    ];
    for (what, draw) in cases {
        let mut app = blank();
        draw(&mut app);
        app.select_tool("selection");
        let outlined = seen(&app);
        assert!(!outlined.is_empty() && shown_paths(&marks(&app)).is_empty(), "{what} shows its lines without its points");
        app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
        assert!(!marks(&app).paths.is_empty(), "{what} shows its points");
        assert_eq!(seen(&app), outlined, "{what} keeps its lines");
    }
}

/// An envelope made with a top path that has a lone point keeps that point's mark under the Selection tool, since no
/// line shows it, and so does a mesh envelope of a lone point.
#[test]
fn hidden_anchors_leave_the_mark_of_an_envelopes_lone_point() {
    let mut app = blank();
    let art = id_of(&app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap());
    let top = id_of(&app.run("path.create", json!({"d": "M100 100 L200 100 L200 150 L100 150 Z"})).unwrap());
    let alone = Point::new(260.0, 180.0);
    let st = app.session.active_mut().unwrap();
    let NodeKind::Path { path, .. } = &mut Arc::make_mut(&mut st.doc).node_mut(top).unwrap().kind else { panic!("a path") };
    path.subpaths.push(SubPath::polyline(&[alone], false));
    app.run("select.set", json!({"ids": [art.0, top.0]})).unwrap();
    app.run("object.envelope.makeWithTopObject", json!({})).unwrap();
    app.select_tool("selection");
    let anchors = marks(&app);
    let shown: Vec<Point> = shown_paths(&anchors).into_iter().flat_map(|p| &p.subpaths).flat_map(|sp| &sp.knots).map(|k| k.anchor).collect();
    assert_eq!(shown, [alone]);

    // A mesh over a lone point has all its points there.
    let point = id_of(&app.run("path.create", json!({"d": "M40 40"})).unwrap());
    app.run("select.set", json!({"ids": [point.0]})).unwrap();
    app.run("object.envelope.makeWithMesh", json!({"rows": 1, "cols": 1})).unwrap();
    assert!(!shown_paths(&marks(&app)).is_empty(), "the mesh's points show where it is");
}

/// Turning Hide Anchor Points with the Selection and Shape Tools on or off changes the marks the canvas keeps in the next
/// frame.
#[test]
fn the_canvas_follows_the_preference_that_hides_anchors() {
    let (mut app, curve) = canvas_app();
    app.select_tool("selection");
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    let ctx = crate::testing::ui_context();
    let mut anchored = |hide: bool| {
        app.run("prefs.set", json!({"key": "hideAnchorsWithSelectionAndShapeTools", "value": hide})).unwrap();
        canvas_frame(&mut app, &ctx, vec![]);
        let kept = app.canvas.selection_marks.as_ref().expect("the canvas drew the selection's marks");
        assert!(!kept.outlines.is_empty(), "the outline shows");
        !shown_paths(&kept.anchors).is_empty()
    };
    assert_eq!([anchored(false), anchored(true), anchored(false)], [true, false, true]);
}

/// A lone anchor selected whole under the Selection tool is drawn with its handles retracted, since the overlay shows
/// handles while one anchor is selected.
#[test]
fn a_lone_anchor_selected_whole_shows_no_handles() {
    let mut app = blank();
    let point = id_of(&app.run("path.create", json!({"d": "M40 40"})).unwrap());
    app.run("path.setHandle", json!({"id": point.0, "anchor": 0, "which": "out", "x": 60, "y": 10, "independent": true})).unwrap();
    let NodeKind::Path { path, .. } = &app.session.active().unwrap().doc.node(point).unwrap().kind else { panic!("a path") };
    assert_eq!((path.anchor_count(), path.subpaths[0].anchors[0].h_out), (1, Point::new(60.0, 10.0)), "one anchor with a handle");
    app.select_tool("selection");
    app.run("select.set", json!({"ids": [point.0]})).unwrap();
    let shown = marks(&app);
    assert_eq!(all_selected(&shown.plain_selection), 1);
    let knots: Vec<_> = shown.plain.iter().flat_map(|p| &p.subpaths).flat_map(|sp| &sp.knots).collect();
    assert_eq!(knots.len(), 1);
    assert!(knots.iter().all(|k| k.in_ctrl == k.anchor && k.out_ctrl == k.anchor), "the lone anchor's handles are retracted");

    // Two anchors keep their handles in the marks: the overlay shows none while more than one is selected.
    app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
    let curve = id_of(&app.run("path.create", json!({"d": "M40 140 C60 110 90 110 110 140"})).unwrap());
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    let two = marks(&app);
    assert_eq!(all_selected(&two.plain_selection), 2);
    assert!(two.plain.iter().flat_map(|p| &p.subpaths).flat_map(|sp| &sp.knots).any(|k| k.out_ctrl != k.anchor), "the curve keeps its shape");
}

#[test]
fn point_type_baselines_run_under_the_line_whatever_its_alignment() {
    for justify in ["left", "center", "right"] {
        let mut app = blank();
        let id = id_of(&app.run("text.create", json!({"x": 300, "y": 150, "text": "Baseline marker", "size": 24, "justify": justify})).unwrap());
        app.run("select.set", json!({"ids": [id.0]})).unwrap();
        let st = app.session.active().unwrap();
        let b = st.doc.node(id).unwrap().geometric_bounds().unwrap();
        let line = outlines(&app, st)[0].paths[0].bounding_box();
        assert!((line.y0 - 150.0).abs() < 0.5 && (line.y1 - 150.0).abs() < 0.5, "{justify}: the baseline is level at the anchor's height");
        assert!((line.x0 - b.x0).abs() < 3.0 && (line.x1 - b.x1).abs() < 3.0, "{justify}: the baseline runs {line:?}, the type {b:?}");
        assert_eq!(dots(&app, st).origins.len(), 1, "{justify}: the origin dot");
    }
}

#[test]
fn point_type_hover_shows_baseline_only_and_selection_shows_both_box_and_baseline() {
    let mut app = blank();
    let id = id_of(&app.run("text.create", json!({"x": 200, "y": 150, "text": "Lorem ipsum", "size": 36})).unwrap());
    app.run("select.none", json!({})).unwrap();
    app.select_tool("selection");
    let over = Point::new(220.0, 140.0);
    let st = app.session.active().unwrap();
    let hovered = hover(&app, st, app.session.tool_id(), over, 1.0, true).expect("the type under the pointer is outlined");
    let line = hovered.path.bounding_box();
    assert!((line.y0 - 150.0).abs() < 0.5 && line.height() < 0.5, "the baseline only, not the box: {line:?}");
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let st = app.session.active().unwrap();
    assert!(hover(&app, st, app.session.tool_id(), over, 1.0, true).is_none(), "a selected object has no hover outline");
    assert_eq!(outlines(&app, st)[0].paths.len(), 1, "the selection outlines the baseline; the box is the bounding box's");
}

fn hover_scene() -> VectorcraftApp {
    let mut app = blank();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.select_tool("selection");
    app
}

fn hovered(app: &VectorcraftApp, still: bool) -> bool {
    hover(app, app.session.active().unwrap(), app.session.tool_id(), Point::new(150.0, 150.0), 1.0, still).is_some()
}

/// A press of Shared Points on a fill picks no object, so none is outlined under its pointer.
#[test]
fn shared_points_outline_no_object_under_the_pointer() {
    let mut app = hover_scene();
    for (tool, outlined) in [("directSelection", true), (vectorcraft_tools::shared::ID, false)] {
        app.select_tool(tool);
        assert_eq!(hovered(&app, true), outlined, "{tool}");
    }
}

/// While Cmd lends Shared Points to the Selection tool, the object under the pointer is outlined as it is without Cmd.
#[test]
fn shared_points_lent_by_cmd_outline_the_object_under_the_pointer() {
    let mut app = hover_scene();
    app.select_tool(vectorcraft_tools::shared::ID);
    app.select_tool("selection");
    let over = Point::new(150.0, 150.0);
    let cmd = held(false, false, true, false);
    let view = app.view_info();
    assert_eq!(app.session.hover_tool_at(Some(over), &cmd, view), vectorcraft_tools::shared::ID, "Cmd lends the tool used last");
    let outline = outline_box(&mut app, over, cmd).expect("the rectangle under the pointer is outlined");
    assert!(same_box(Some(craft_geom::Rect::new(100.0, 100.0, 200.0, 200.0)), outline), "{outline:?}");
}

#[test]
fn the_hover_outline_is_rebuilt_only_when_its_source_changes() {
    let cache = HoverOutlineCache::default();
    let key = |doc, object, templates_hidden, guides_hidden| HoverOutlineKey { doc, object, templates_hidden, guides_hidden, baselines: false };
    let builds = std::cell::Cell::new(0);
    let build = || {
        builds.set(builds.get() + 1);
        Some(Hovered { path: BezPath::new(), color: Color32::WHITE })
    };

    for changed in [
        ((1, 1), NodeId(2), false, false),
        ((1, 1), NodeId(3), false, false),
        ((1, 2), NodeId(3), false, false),
        ((2, 2), NodeId(3), false, false),
        ((2, 2), NodeId(3), true, false),
        ((2, 2), NodeId(3), true, true),
    ] {
        let (doc, object, templates, guides) = changed;
        let before = builds.get();
        assert!(cache.resolve(key(doc, object, templates, guides), build).is_some());
        assert!(cache.resolve(key(doc, object, templates, guides), build).is_some());
        assert_eq!(builds.get(), before + 1, "staying over the same object reuses its outline");
    }

    let excluded = key((3, 2), NodeId(3), false, false);
    assert!(cache.resolve(excluded, || None).is_none());
    assert!(cache.resolve(key((3, 2), NodeId(3), false, false), build).is_none(), "a skipped outline is also reused");
    cache.clear();
    assert!(cache.resolve(key((3, 2), NodeId(3), false, false), build).is_some(), "leaving the canvas releases the kept outline");
}

#[test]
fn hover_outlines_the_object_under_the_pointer_unless_something_hides_it() {
    let mut app = hover_scene();
    assert!(hovered(&app, true));
    // Snap to Grid, Pixel Preview, the preference, and a view that is still moving.
    app.ui.view.snap_to_grid = true;
    assert!(!hovered(&app, true), "Snap to Grid hides it");
    app.ui.view.snap_to_grid = false;
    app.ui.view.pixel_preview = true;
    assert!(!hovered(&app, true), "Pixel Preview hides it");
    app.ui.view.pixel_preview = false;
    app.session.prefs.object_highlighting = false;
    assert!(!hovered(&app, true), "the preference off hides it");
    app.session.prefs.object_highlighting = true;
    assert!(!hovered(&app, false), "a moving view leaves the art under the pointer alone");
    assert!(hovered(&app, true), "and it shows once the view rests");
    app.select_tool("pen");
    assert!(!hovered(&app, true), "a tool that is not a selection tool");
}

/// The hover outline under a resting pointer, whose hit the session keeps, follows everything that hit depends on: the
/// document, isolation, the zoom, Outline view, the selection preferences, and whether guides show and are locked. Each
/// step changes one of them and puts it back.
#[test]
fn the_hover_outline_under_a_resting_pointer_follows_what_its_hit_depends_on() {
    let mut app = blank();
    let filled_id = filled(&mut app, 100.0, 100.0, 80.0, 80.0, "#ff0000");
    let unfilled = filled(&mut app, 220.0, 100.0, 60.0, 60.0, "#ff0000");
    app.run("paint.setFill", json!({"ids": [unfilled.0], "none": true})).unwrap();
    let grouped = [filled(&mut app, 310.0, 20.0, 30.0, 30.0, "#00ff00"), filled(&mut app, 350.0, 20.0, 30.0, 30.0, "#00ff00")];
    app.run("select.set", json!({"ids": grouped.map(|id| id.0)})).unwrap();
    let group = id_of(&app.run("object.group", json!({})).unwrap());
    app.run("text.create", json!({"x": 40, "y": 260, "text": "MMM", "size": 40})).unwrap();
    app.run("path.create", json!({"d": "M30 20 L30 200"})).unwrap();
    app.run("view.guides.make", json!({})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.select_tool("selection");
    let (fill, inside, lettering, guide) = (Point::new(120.0, 130.0), Point::new(240.0, 120.0), Point::new(60.0, 245.0), Point::new(30.0, 110.0));

    // The changes that left the outline as it was before them, and the ones that did not give it back.
    let mut stale = Vec::new();
    let mut step = |app: &mut VectorcraftApp, name: &str, at: Point, first: bool, change: &dyn Fn(&mut VectorcraftApp, bool) -> f64| {
        for (changed, shows) in [(false, first), (true, !first), (false, first)] {
            let zoom = change(app, changed);
            let outlined = hover(app, app.session.active().unwrap(), "selection", at, zoom, true).is_some();
            if outlined != shows {
                stale.push(format!("{name} {}", if changed { "changed" } else { "as it was" }));
            }
        }
    };
    step(&mut app, "Hide", fill, true, &|app, on| {
        let (command, params) = if on { ("object.hide", json!({"ids": [filled_id.0]})) } else { ("object.showAll", json!({})) };
        app.run(command, params).unwrap();
        app.run("select.none", json!({})).unwrap();
        1.0
    });
    step(&mut app, "Lock", fill, true, &|app, on| {
        let (command, params) = if on { ("object.lock", json!({"ids": [filled_id.0]})) } else { ("object.unlockAll", json!({})) };
        app.run(command, params).unwrap();
        app.run("select.none", json!({})).unwrap();
        1.0
    });
    step(&mut app, "isolation", fill, true, &|app, on| {
        app.session.active_mut().unwrap().isolation = on.then_some(group);
        1.0
    });
    step(&mut app, "zoom", Point::new(94.0, 130.0), false, &|_, on| if on { 0.25 } else { 4.0 });
    step(&mut app, "Outline", fill, true, &|app, on| {
        app.view_mut().unwrap().outline = on;
        1.0
    });
    step(&mut app, "Object Selection by Path Only", fill, true, &|app, on| {
        app.session.prefs.object_selection_by_path_only = on;
        1.0
    });
    step(&mut app, "Type Object Selection by Path Only", lettering, true, &|app, on| {
        app.session.prefs.type_selection_by_path_only = on;
        1.0
    });
    step(&mut app, "Select Inside Unfilled Shapes", inside, false, &|app, on| {
        app.session.prefs.select_inside_unfilled_shapes = on;
        1.0
    });
    step(&mut app, "Hide Guides", guide, true, &|app, on| {
        app.ui.view.guides = !on;
        1.0
    });
    step(&mut app, "Lock Guides", guide, true, &|app, on| {
        app.run("view.guides.lock", json!({"locked": on})).unwrap();
        1.0
    });
    assert!(stale.is_empty(), "the outline does not follow {stale:?}");
}

/// Stroke trimming changes where strokes are hit, so a resting pointer's hit is found again when it changes, and only
/// then.
#[test]
fn a_resting_hover_hit_tests_again_when_stroke_trimming_changes() {
    use vectorcraft_render::effects::stroke::{trims_inner_lobes, with_trim_inner_lobes};
    let _steady = (vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global()), vectorcraft_plugins::steady::steady_plugins());
    let app = hover_scene();
    let tests = || {
        let before = app.session.selection_hit_tests();
        hovered(&app, true);
        app.session.selection_hit_tests() - before
    };
    let on = trims_inner_lobes();
    let counts = crate::testing::without_placed_reads(|| {
        with_trim_inner_lobes(!on, tests);
        [on, !on].map(|trim| with_trim_inner_lobes(trim, || [tests(), tests()]))
    });
    assert_eq!(counts, [[1, 0], [1, 0]]);
}

fn held(shift: bool, alt: bool, cmd: bool, space: bool) -> Mods {
    Mods { shift, alt, cmd, space, ..Mods::default() }
}

const NO_KEYS: Mods = Mods { shift: false, alt: false, cmd: false, ctrl: false, space: false };

/// The box of the hover outline at `at` with `held` keys down, as the canvas finds it: the tool whose marks show
/// (with Cmd, the selection tool a press there borrows), then that tool's outline.
fn outline_box(app: &mut VectorcraftApp, at: Point, held: Mods) -> Option<craft_geom::Rect> {
    let view = app.view_info();
    let tool = app.session.hover_tool_at(Some(at), &held, view);
    hover_target(app, tool, at, held, 1.0, true).map(|(h, _)| h.path.bounding_box())
}

/// Whether two boxes agree to within a point.
fn same_box(a: Option<craft_geom::Rect>, b: craft_geom::Rect) -> bool {
    a.is_some_and(|a| (a.x0 - b.x0).abs() < 1.0 && (a.y0 - b.y0).abs() < 1.0 && (a.x1 - b.x1).abs() < 1.0 && (a.y1 - b.y1).abs() < 1.0)
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> craft_geom::Rect {
    craft_geom::Rect::new(x0, y0, x1, y1)
}

/// A rectangle filled with `color`, its id.
fn filled(app: &mut VectorcraftApp, x: f64, y: f64, w: f64, h: f64, color: &str) -> NodeId {
    let id = id_of(&app.run("shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h})).unwrap());
    app.run("paint.setFill", json!({"ids": [id.0], "color": color})).unwrap();
    id
}

/// With the Eyedropper, Smart Guides › Object Highlighting outlines the object under the pointer as the selection
/// tools do, and nothing over empty canvas. While Space is held a press pans the view, so no tool outlines anything.
#[test]
fn eyedropper_hover_outlines_the_object_under_the_pointer() {
    let mut app = hover_scene();
    app.select_tool("eyedropper");
    let over = Point::new(150.0, 150.0);
    assert!(same_box(outline_box(&mut app, over, NO_KEYS), rect(100.0, 100.0, 200.0, 200.0)), "the rectangle under the pointer");
    assert!(outline_box(&mut app, Point::new(300.0, 50.0), NO_KEYS).is_none(), "nothing over empty canvas");
    for tool in ["eyedropper", "selection"] {
        app.select_tool(tool);
        assert!(outline_box(&mut app, over, NO_KEYS).is_some(), "{tool}: outlined");
        assert!(outline_box(&mut app, over, held(false, false, false, true)).is_none(), "{tool}: Space held");
        assert!(outline_box(&mut app, over, NO_KEYS).is_some(), "{tool}: Space let go");
    }
}

/// The Eyedropper outlines a selected object too, since its click still acts on it. With Cmd held, a click selects
/// with the selection tool lent to it, so the outline is that tool's: none on a selected object, and the object under
/// the pointer otherwise. Hiding the object under the pointer, or arming Image Trace's Ignore Color pick (which acts on
/// no object), removes the outline without the pointer moving.
#[test]
fn eyedropper_hover_outline_follows_the_selection_cmd_and_the_document() {
    let mut app = blank();
    let id = id_of(&app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap());
    app.select_tool("eyedropper");
    let (over, square) = (Point::new(150.0, 150.0), rect(100.0, 100.0, 200.0, 200.0));
    assert!(app.session.active().unwrap().selection.contains(id));
    assert!(same_box(outline_box(&mut app, over, NO_KEYS), square), "a selected object");
    let cmd = held(false, false, true, false);
    assert!(outline_box(&mut app, over, cmd).is_none(), "Cmd over a selected object");
    app.run("select.none", json!({})).unwrap();
    assert!(same_box(outline_box(&mut app, over, cmd), square), "Cmd over an unselected object");
    assert!(outline_box(&mut app, over, NO_KEYS).is_some(), "Cmd let go");
    app.session.set_tool_option("imageTraceIgnoreColor", &json!({"binding": 1}));
    assert!(outline_box(&mut app, over, NO_KEYS).is_none(), "an armed Ignore Color pick");
    app.session.set_tool_option("imageTraceIgnoreColor", &serde_json::Value::Null);
    assert!(outline_box(&mut app, over, NO_KEYS).is_some(), "the pick disarmed");
    app.run("object.hide", json!({"ids": [id.0]})).unwrap();
    assert!(outline_box(&mut app, over, NO_KEYS).is_none(), "hidden art");
}

/// With a group member selected (as Group Selection leaves it), the Selection tool outlines nothing over that member,
/// where a press keeps the selection, and the group over its other member, where a press selects the group.
#[test]
fn selection_hover_outline_skips_a_selected_group_member() {
    let mut app = blank();
    let a = id_of(&app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap());
    let b = id_of(&app.run("shape.rectangle", json!({"x": 200, "y": 100, "width": 50, "height": 50})).unwrap());
    app.run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    app.run("object.group", json!({})).unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    app.select_tool("selection");
    assert!(outline_box(&mut app, Point::new(125.0, 125.0), NO_KEYS).is_none(), "the selected member");
    let other = outline_box(&mut app, Point::new(225.0, 125.0), NO_KEYS);
    assert!(same_box(other, rect(100.0, 100.0, 250.0, 150.0)), "the other member: {other:?}");
}

/// For a Shift-click the Eyedropper outlines the object whose color the click samples: the blend where one of its
/// steps is drawn, and the rectangle below it in a gap between the steps.
#[test]
fn eyedropper_shift_hover_outlines_the_object_sampled() {
    let mut app = blank();
    filled(&mut app, 20.0, 50.0, 360.0, 150.0, "#00ff00");
    let a = filled(&mut app, 100.0, 100.0, 20.0, 20.0, "#ff0000");
    let b = filled(&mut app, 200.0, 100.0, 20.0, 20.0, "#0000ff");
    app.run("object.blend.make", json!({"ids": [a.0, b.0], "steps": 1})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.select_tool("eyedropper");
    let shift = held(true, false, false, false);
    // One step, halfway: (150, 100) to (170, 120).
    let step = outline_box(&mut app, Point::new(160.0, 110.0), shift);
    assert!(same_box(step, rect(100.0, 100.0, 220.0, 120.0)), "a blend step: {step:?}");
    let gap = outline_box(&mut app, Point::new(135.0, 110.0), shift);
    assert!(same_box(gap, rect(20.0, 50.0, 380.0, 200.0)), "a gap between the steps: {gap:?}");
}

/// The Eyedropper's hover outline follows Smart Guides › Object Highlighting.
#[test]
fn eyedropper_hover_outline_follows_object_highlighting() {
    let mut app = hover_scene();
    app.select_tool("eyedropper");
    let over = Point::new(150.0, 150.0);
    app.run("prefs.set", json!({"key": "objectHighlighting", "value": false})).unwrap();
    assert!(outline_box(&mut app, over, NO_KEYS).is_none(), "the option off");
    app.run("prefs.set", json!({"key": "objectHighlighting", "value": true})).unwrap();
    assert!(outline_box(&mut app, over, NO_KEYS).is_some(), "the option on");
}

/// Sends the active tool `kinds` of pointer events at `at`.
fn send(app: &mut VectorcraftApp, kinds: &[vectorcraft_tools::PointerKind], at: Point) {
    let view = app.view_info();
    for kind in kinds {
        crate::canvas::dispatch(app, &vectorcraft_tools::PointerEvent::new(*kind, at.x, at.y), view);
    }
}

/// The box outlined once the pointer has moved to `at`. A tool that snaps answers from the snap of that move, which
/// holds only while the fonts stay the same, so the first scan of the installed fonts has to end before the move.
fn outline_box_after_move(app: &mut VectorcraftApp, at: Point) -> Option<craft_geom::Rect> {
    vectorcraft_text::FontDb::global().wait_for_installed();
    send(app, &[vectorcraft_tools::PointerKind::Move], at);
    outline_box(app, at, NO_KEYS)
}

/// With Rotate, Reflect, Scale and Shear, Object Highlighting outlines the object whose path a click would snap to: a
/// member of a group by itself, and a selected object too, but nothing inside a fill or over empty canvas. With Reflect
/// the outline also shows while the axis waits for its second point, so one line can be the axis.
#[test]
fn transform_tools_outline_the_object_the_click_snaps_to() {
    use vectorcraft_tools::PointerKind::{Down, Up};
    let mut app = blank();
    let line = id_of(&app.run("path.create", json!({"d": "M300 100 L300 300"})).unwrap());
    let other = id_of(&app.run("path.create", json!({"d": "M400 100 L400 300"})).unwrap());
    app.run("select.set", json!({"ids": [line.0, other.0]})).unwrap();
    app.run("object.group", json!({})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    let hover_box = |app: &mut VectorcraftApp, x: f64, y: f64| outline_box_after_move(app, Point::new(x, y));
    let (on_line, axis) = (Point::new(301.0, 150.0), rect(300.0, 100.0, 300.0, 300.0));
    for tool in ["rotate", "reflect", "scale", "shear"] {
        app.select_tool(tool);
        assert!(same_box(hover_box(&mut app, on_line.x, on_line.y), axis), "{tool}: the member of the group");
        assert!(same_box(hover_box(&mut app, 201.0, 130.0), rect(100.0, 100.0, 200.0, 200.0)), "{tool}: the selected rectangle");
        assert!(hover_box(&mut app, 125.0, 130.0).is_none(), "{tool}: inside the fill");
        assert!(hover_box(&mut app, 250.0, 350.0).is_none(), "{tool}: empty canvas");
    }
    app.select_tool("reflect");
    assert!(hover_box(&mut app, on_line.x, on_line.y).is_some());
    app.session.prefs.object_highlighting = false;
    assert!(outline_box(&mut app, on_line, NO_KEYS).is_none(), "the option off");
    app.session.prefs.object_highlighting = true;
    app.ui.view.snap_to_grid = true;
    assert!(outline_box(&mut app, on_line, NO_KEYS).is_none(), "Snap to Grid");
    app.ui.view.snap_to_grid = false;
    assert!(same_box(hover_box(&mut app, on_line.x, on_line.y), axis));
    app.ui.view.pixel_preview = true;
    assert!(outline_box(&mut app, on_line, NO_KEYS).is_none(), "Pixel Preview");
    app.ui.view.pixel_preview = false;
    assert!(same_box(hover_box(&mut app, on_line.x, on_line.y), axis));
    app.session.prefs.allow_snapping = false;
    assert!(outline_box(&mut app, on_line, NO_KEYS).is_none(), "Allow Snapping off");
    app.session.prefs.allow_snapping = true;
    assert!(hover_target(&mut app, "reflect", on_line, NO_KEYS, 1.0, false).is_none(), "a moving view");
    send(&mut app, &[Down, Up], on_line);
    assert!(same_box(hover_box(&mut app, 301.0, 250.0), axis), "the axis waiting for its second point");
}

/// Drawing tools and the Dimension tool outline the object whose path the first point would snap to, and the
/// Scissors the path that a click would cut.
#[test]
fn drawing_tools_outline_the_object_the_first_point_snaps_to() {
    let mut app = blank();
    app.run("path.create", json!({"d": "M300 100 L300 300"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    for tool in ["rectangle", "lineSegment", "arc", "pen", "smartPen", "curvature", "scissors", "dimension"] {
        app.select_tool(tool);
        for (at, outlined) in [(Point::new(301.0, 150.0), true), (Point::new(250.0, 350.0), false)] {
            let shown = outline_box_after_move(&mut app, at);
            assert_eq!(same_box(shown, rect(300.0, 100.0, 300.0, 300.0)), outlined, "{tool} at {at:?}: {shown:?}");
        }
    }
}

/// The Eyedropper outlines the object its click there then acts on: the front object a plain click copies attributes
/// from, a locked one included (the Eyedropper reads locked art), and with Alt the unlocked object below it that an
/// Alt-click gives the selection's attributes to.
#[test]
fn eyedropper_hover_outline_is_the_object_the_click_acts_on() {
    let mut app = blank();
    let back = filled(&mut app, 100.0, 100.0, 100.0, 100.0, "#0000ff");
    let front = filled(&mut app, 150.0, 150.0, 100.0, 100.0, "#ff0000");
    let target = filled(&mut app, 20.0, 20.0, 40.0, 40.0, "#00ff00");
    app.run("select.set", json!({"ids": [target.0]})).unwrap();
    app.select_tool("eyedropper");
    let fill = |app: &VectorcraftApp, id: NodeId| app.session.active().unwrap().doc.node(id).unwrap().appearance.fill_paint();
    let click = |app: &mut VectorcraftApp, at: Point, mods: Mods| {
        let view = app.view_info();
        for kind in [vectorcraft_tools::PointerKind::Down, vectorcraft_tools::PointerKind::Up] {
            let ev = vectorcraft_tools::PointerEvent { mods, ..vectorcraft_tools::PointerEvent::new(kind, at.x, at.y) };
            crate::canvas::dispatch(app, &ev, view);
        }
    };
    let over = Point::new(175.0, 175.0);
    let alt = held(false, true, false, false);
    let shown = outline_box(&mut app, over, NO_KEYS);
    assert!(same_box(shown, rect(150.0, 150.0, 250.0, 250.0)), "the front rectangle: {shown:?}");
    click(&mut app, over, NO_KEYS);
    assert_eq!(fill(&app, target), fill(&app, front), "the click copied the outlined rectangle's fill");

    app.run("object.lock", json!({"ids": [front.0]})).unwrap();
    app.run("select.set", json!({"ids": [target.0]})).unwrap();
    app.run("paint.setFill", json!({"ids": [target.0], "color": "#00ff00"})).unwrap();
    let shown = outline_box(&mut app, over, NO_KEYS);
    assert!(same_box(shown, rect(150.0, 150.0, 250.0, 250.0)), "the locked front rectangle is still the source: {shown:?}");
    let shown = outline_box(&mut app, over, alt);
    assert!(same_box(shown, rect(100.0, 100.0, 200.0, 200.0)), "with Alt, the unlocked rectangle below: {shown:?}");
    click(&mut app, over, alt);
    assert_eq!(fill(&app, back), fill(&app, target), "the Alt-click gave the outlined rectangle the selection's fill");
    assert_ne!(fill(&app, front), fill(&app, target));
}

/// With a pick armed for a stop of the gradient the Shape Builder paints with, the Eyedropper's hover object is the
/// object a click samples into that stop, and none once a preview shows no stop, since the click then switches back
/// to the Shape Builder without sampling. The preview changes neither the document nor the selected stop.
#[test]
fn eyedropper_hover_object_follows_the_stop_a_preview_shows() {
    let mut app = blank();
    let source = filled(&mut app, 100.0, 100.0, 100.0, 100.0, "#ff0000");
    app.select_tool("shapeBuilder");
    app.run("paint.editGradient", json!({"stroke": false, "kind": "linear"})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    app.select_tool("eyedropper");
    app.session.set_tool_option("stop", &json!("shapeBuilder"));
    let over = Point::new(150.0, 150.0);
    let hovered = |app: &mut VectorcraftApp| {
        let view = app.view_info();
        hover_object_at(app, over, NO_KEYS, view).map(|t| t.id)
    };
    app.session.begin_interaction("Gradient").unwrap();
    assert_eq!(hovered(&mut app), Some(source), "the click samples the rectangle into the stop");
    assert!(app.session.preview_stop(None));
    assert_eq!(app.session.selected_stop(), Some(1), "the selected stop stays");
    assert_eq!(hovered(&mut app), None, "with no stop shown the click switches back");
}

thread_local! {
    /// How many times the canvas looked for a tool's hover object ([`hover_object_at`]).
    pub(super) static HOVERS_FOUND: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Two horizontal lines, 100 points apart, none selected, with the Type tool chosen: the upper line and the lower one.
fn two_lines() -> (VectorcraftApp, NodeId, NodeId) {
    let mut app = blank();
    let mut line = |y: u32| id_of(&app.run("path.create", json!({"d": format!("M100 {y} L300 {y}")})).unwrap());
    let ids = (line(100), line(200));
    app.run("select.none", json!({})).unwrap();
    app.select_tool("type");
    (app, ids.0, ids.1)
}

/// The Type tools outline the path their click would use whatever Smart Guides, Object Highlighting and the snapping
/// options say, also when it is selected and while the view moves, with an arrow to the pointer's side when the type
/// goes along it. The outline follows the tool the keys held switch to, and choosing another tool.
#[test]
fn type_tools_outline_the_path_the_click_uses_without_smart_guides() {
    let (mut app, upper, _) = two_lines();
    app.ui.view.smart_guides = false;
    app.ui.view.snap_to_grid = true;
    app.session.prefs.object_highlighting = false;
    let shown = |app: &mut VectorcraftApp, at: (f64, f64), held: Mods| {
        let view = app.view_info();
        let tool = app.session.hover_tool_at(Some(at.into()), &held, view);
        let (h, arrow) = hover_target(app, tool, at.into(), held, 1.0, false)?;
        Some((h.path.bounding_box(), arrow.map(|a| a.bounding_box().center().y)))
    };
    let (above, below) = ((200.0, 98.0), (200.0, 102.0));
    for selected in [false, true] {
        app.run("select.set", json!({"ids": if selected { vec![upper.0] } else { vec![] }})).unwrap();
        let (outline, arrow) = shown(&mut app, above, NO_KEYS).expect("the upper line");
        assert!(same_box(Some(outline), rect(100.0, 100.0, 300.0, 100.0)), "{outline:?}");
        assert!(arrow.unwrap() < 100.0, "the arrow points up");
        assert!(shown(&mut app, below, NO_KEYS).unwrap().1.unwrap() > 100.0, "the arrow points down");
    }
    let (outline, _) = shown(&mut app, (200.0, 198.0), NO_KEYS).expect("the lower line");
    assert!(same_box(Some(outline), rect(100.0, 200.0, 300.0, 200.0)), "{outline:?}");
    assert!(shown(&mut app, (200.0, 150.0), NO_KEYS).is_none(), "the click there makes point type");
    assert!(shown(&mut app, above, held(false, false, false, true)).is_none(), "Space pans the view");
    // Area Type has no use for an open path; Alt makes it Type on a Path, and choosing that tool does too.
    app.select_tool("areaType");
    assert!(shown(&mut app, above, NO_KEYS).is_none());
    assert!(shown(&mut app, above, held(false, true, false, false)).is_some());
    assert!(shown(&mut app, above, NO_KEYS).is_none());
    app.select_tool("typeOnPath");
    assert!(shown(&mut app, above, NO_KEYS).is_some(), "the tool changed and the pointer did not move");
}

/// The type `id` of the active document.
fn type_of(app: &VectorcraftApp, id: NodeId) -> &vectorcraft_doc::TextObject {
    match &app.session.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => t,
        _ => panic!("type"),
    }
}

/// The straight segments of `path` from side to side (`across`) or from top to bottom that lie inside its box, not on
/// its edge.
fn lines_inside(path: &BezPath, across: bool) -> usize {
    let b = path.bounding_box();
    let inside = |v: f64, from: f64, to: f64| v > from + 0.5 && v < to - 0.5;
    path.segments()
        .filter(|s| match s {
            craft_geom::kurbo::PathSeg::Line(l) if across => (l.p0.y - l.p1.y).abs() < 0.01 && inside(l.p0.y, b.y0, b.y1),
            craft_geom::kurbo::PathSeg::Line(l) => (l.p0.x - l.p1.x).abs() < 0.01 && inside(l.p0.x, b.x0, b.x1),
            _ => false,
        })
        .count()
}

/// A Type tool shows every baseline of the point type under the pointer, as the Selection tool does, also when the type
/// is in a group. The options that turn off the selection tools' highlight do not turn it off.
#[test]
fn a_type_tool_shows_the_baselines_of_the_point_type_a_click_edits() {
    let mut app = blank();
    let id = id_of(&app.run("text.create", json!({"x": 100, "y": 100, "text": "First line\nSecond line", "size": 24})).unwrap());
    let dot = id_of(&app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 10, "height": 10})).unwrap());
    let over = Point::new(110.0, 95.0);
    app.ui.view.smart_guides = false;
    app.session.prefs.object_highlighting = false;
    for grouped in [false, true] {
        if grouped {
            app.run("select.set", json!({"ids": [id.0, dot.0]})).unwrap();
            app.run("object.group", json!({})).unwrap();
        }
        app.run("select.none", json!({})).unwrap();
        app.select_tool("type");
        let (shown, arrow) = hover_target(&mut app, "type", over, NO_KEYS, 1.0, false).expect("the type under the pointer");
        assert!(arrow.is_none(), "the click makes no type along a path");
        let heights: Vec<f64> = shown.path.segments().map(|s| s.bounding_box().center().y).collect();
        assert_eq!(heights.len(), 2, "a line under each line of type");
        assert!((heights[0] - 100.0).abs() < 0.5 && heights[1] > heights[0] + 12.0, "at the type's origin and a line below: {heights:?}");
        let st = app.session.active().unwrap();
        let selection = outline_of(&HoverOutlineCache::default(), st, id, ViewHides::default(), false).unwrap();
        assert_eq!(shown.path, selection.path, "as with the Selection tool");
        assert!(outline_box(&mut app, Point::new(110.0, 250.0), NO_KEYS).is_none(), "the click there makes new type");
    }
}

/// Over area type, a Type tool shows the frame and a baseline for every line, turned with the type. The Selection tool's
/// outline of the same type, kept from a hover before it, is the frame alone. Locked type shows nothing.
#[test]
fn a_type_tool_shows_every_baseline_of_area_type_in_its_frame() {
    let mut app = blank();
    let text = "Several words that fill more than one line of the frame";
    let made = app.run("text.create", json!({"x": 100, "y": 100, "text": text, "size": 12, "area": {"width": 120, "height": 90}}));
    let id = id_of(&made.unwrap());
    let lines = type_of(&app, id).baselines().count();
    assert!(lines > 1, "the text wraps");
    for turned in [false, true] {
        if turned {
            app.run("select.set", json!({"ids": [id.0]})).unwrap();
            app.run("object.rotate", json!({"angle": 90})).unwrap();
        }
        app.run("select.none", json!({})).unwrap();
        app.select_tool("type");
        let st = app.session.active().unwrap();
        let over = type_of(&app, id).area_frame().unwrap().to_bezpath().bounding_box();
        let frame = outline_of(&app.canvas.hover_outline, st, id, view_hides(&app), false).unwrap().path;
        assert_eq!(lines_inside(&frame, !turned), 0, "the frame alone");
        let (shown, _) = hover_target(&mut app, "type", over.center(), NO_KEYS, 1.0, true).expect("a click in the frame edits the type");
        assert!(same_box(Some(shown.path.bounding_box()), over), "the frame around the lines");
        assert_eq!(lines_inside(&shown.path, !turned), lines, "a line under each line of type");
    }
    let over = type_of(&app, id).area_frame().unwrap().to_bezpath().bounding_box().center();
    app.run("object.lock", json!({"ids": [id.0]})).unwrap();
    assert!(outline_box(&mut app, over, NO_KEYS).is_none(), "locked type is not edited");
}

/// Over type on a path, a Type tool shows the path, which the letters stand on, and no arrow.
#[test]
fn a_type_tool_shows_the_path_of_type_on_a_path() {
    let (mut app, upper, _) = two_lines();
    app.run("text.createInPath", json!({"path": upper.0, "mode": "onPath", "text": "Along the line", "at": [100, 100]})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.select_tool("type");
    let (shown, arrow) = hover_target(&mut app, "type", Point::new(104.0, 97.0), NO_KEYS, 1.0, true).expect("the type on the path");
    assert!(same_box(Some(shown.path.bounding_box()), rect(100.0, 100.0, 300.0, 100.0)), "{:?}", shown.path.bounding_box());
    assert!(arrow.is_none(), "the click edits the type there");
}

/// On the canvas, the outline shows with the pointer near a path, is found once while the pointer rests and again after
/// an edit, and goes when the pointer leaves the path or the canvas.
#[test]
fn the_type_hover_outline_follows_the_pointer_and_the_document() {
    let (mut app, upper, _) = two_lines();
    let ctx = crate::testing::ui_context();
    canvas_frame(&mut app, &ctx, vec![]);
    let color = c32(app.session.active().unwrap().doc.layer_color(upper));
    // How many lines a frame paints in the layer's color.
    let lines = |out: &egui::FullOutput| {
        let shapes = crate::tests::labels::flat_painted_shapes(&out.shapes);
        let drawn = |s: &egui::Shape| match s {
            egui::Shape::Path(p) => p.stroke.color == egui::epaint::ColorMode::Solid(color),
            egui::Shape::LineSegment { stroke, .. } => stroke.color == color,
            _ => false,
        };
        shapes.iter().filter(|s| drawn(s)).count()
    };
    let hover = |app: &mut VectorcraftApp, at: (f64, f64)| {
        let at = app.canvas_view().unwrap().to_screen(at.into());
        canvas_frame(app, &ctx, vec![egui::Event::PointerMoved(at)]);
        lines(&canvas_frame(app, &ctx, vec![]))
    };
    assert_eq!(hover(&mut app, (200.0, 150.0)), 0, "away from the paths");
    assert!(hover(&mut app, (200.0, 98.0)) > 0, "near the upper line");
    let found = |app: &mut VectorcraftApp| {
        let before = HOVERS_FOUND.with(std::cell::Cell::get);
        for _ in 0..5 {
            canvas_frame(app, &ctx, vec![]);
        }
        HOVERS_FOUND.with(std::cell::Cell::get) - before
    };
    assert_eq!(found(&mut app), 0, "the pointer rests");
    app.session.prefs.type_selection_by_path_only ^= true;
    assert_eq!(found(&mut app), 1, "what a click hits changed");
    app.run("object.hide", json!({"ids": [upper.0]})).unwrap();
    assert_eq!(found(&mut app), 1, "the document changed");
    assert_eq!(lines(&canvas_frame(&mut app, &ctx, vec![])), 0, "the path under the pointer is hidden");
    assert!(hover(&mut app, (200.0, 198.0)) > 0, "near the lower line");
    canvas_frame(&mut app, &ctx, vec![egui::Event::PointerGone]);
    assert_eq!(lines(&canvas_frame(&mut app, &ctx, vec![])), 0, "the pointer left the canvas");
}

#[test]
fn a_group_of_too_many_paths_has_no_hover_outline_and_a_key_outline_of_its_bounds() {
    let mut app = blank();
    let n = OVERLAY_MAX_ANCHORS + 10;
    let points = (0..n).map(|i| format!("L{} {}", 20.0 + 360.0 * i as f64 / n as f64, 100 + (i % 2) * 50)).collect::<String>();
    let huge = id_of(&app.run("path.create", json!({"d": format!("M20 20 {points} Z")})).unwrap());
    app.run("select.none", json!({})).unwrap();
    app.select_tool("selection");
    let st = app.session.active().unwrap();
    assert!(hover(&app, st, app.session.tool_id(), Point::new(20.0, 20.0), 1.0, true).is_none(), "no hover outline for what is too big");
    // A key object stays while another selected object lies outside it.
    let other = id_of(&app.run("shape.rectangle", json!({"x": 300, "y": 20, "width": 20, "height": 20})).unwrap());
    app.run("select.set", json!({"ids": [huge.0, other.0]})).unwrap();
    app.run("select.key", json!({"id": huge.0})).unwrap();
    let st = app.session.active().unwrap();
    let key = outlines(&app, st)[0].key.as_ref().unwrap().bounding_box();
    assert_eq!(key, st.doc.node(huge).unwrap().geometric_bounds_with(&st.doc.symbol_boxes()).unwrap(), "the key outline is the bounds");
}

#[test]
fn curvature_marks_existing_paths_as_circles_and_leaves_a_drafts_points_to_the_tool() {
    let (mut app, curve) = scene();
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    app.select_tool("curvature");
    let st = app.session.active().unwrap();
    let existing = anchors(&app, st, app.session.tool_id(), false);
    assert_eq!((existing.shown, existing.paths.len()), (AnchorsShown::Curvature, 1), "one circle per point of the existing path");
    assert!(anchors(&app, st, app.session.tool_id(), true).paths.is_empty(), "while the tool draws its own points, none are drawn twice");
    app.select_tool("directSelection");
    assert_eq!(marks(&app).shown, AnchorsShown::All);
    assert!(!marks(&app).paths.is_empty(), "other tools keep their anchors whatever `tool_points` says");
}

#[test]
fn anchor_size_scales_anchors_and_handles() {
    let options =
        |size: u32, style: &str| path_options(&Prefs { anchor_size: size, handle_style: style.into(), ..Default::default() }, "directSelection");
    assert_eq!(options(1, "solid").anchor_size, Some(2.0), "Size 1 reaches 2.0 pt (60% below default)");
    assert_eq!(options(0, "solid").anchor_size, Some(2.0), "Size stays within 1–7");
    assert_eq!(options(2, "solid").anchor_size, Some(3.5), "Size 2 sits halfway between 2.0 and 5.0 pt");
    assert_eq!(options(3, "solid").anchor_size, Some(ANCHOR_AT_DEFAULT_SIZE));
    let large = options(7, "large");
    assert_eq!((large.anchor_size, large.handles), (Some(ANCHOR_AT_DEFAULT_SIZE + 4.0), HandleStyle::Large));
    assert_eq!(options(99, "solid").anchor_size, Some(ANCHOR_AT_DEFAULT_SIZE + 4.0), "Size stays within 1–7");
    assert_eq!(options(3, "solid").handles, HandleStyle::Solid);
    let look = mark_look(20.0);
    // Size 1 anchors (2.0 pt) narrow their inside border so the fill remains visible between selected and unselected states.
    assert!(2.0 * mark_edge_width(2.0, &look) < 2.0, "Size 1 inside stroke must leave an open interior fill");
    assert_eq!(mark_edge_width(3.5, &look), look.thin, "Size 2 keeps the full theme border");
    // Bounding-box handles follow the same step rule (1.5 pt below Size 3, 1.0 pt above).
    let handle = |size: u32| box_handle_side(&Prefs { anchor_size: size, ..Default::default() }, 8.0);
    assert_eq!(handle(1), 5.0, "Size 1 box handle steps down by 3.0 pt");
    assert_eq!(handle(2), 6.5, "Size 2 box handle steps down by 1.5 pt");
    assert_eq!(handle(3), 8.0, "Size 3 box handle matches theme side");
    assert_eq!(handle(7), 12.0, "Size 7 box handle steps up by 4.0 pt");
}

#[test]
fn anchor_marks_skip_invisible_outlines_and_keep_the_selected_segment() {
    let (mut app, curve) = scene();
    app.select_tool("directSelection");
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    let rect = Rect::from_min_size(egui::Pos2::ZERO, vec2(1000.0, 1000.0));
    let view = CanvasView::new(rect, Point::new(500.0, 500.0), 1.0);
    let look = mark_look(20.0);
    let shapes = |app: &VectorcraftApp| {
        let anchors = marks(app);
        let mut shapes = Vec::new();
        for set in mark_sets(&anchors) {
            mark_shapes(&mut shapes, &set, &view, rect, &look, None);
        }
        shapes
    };

    let selected_path = shapes(&app);
    assert!(selected_path.iter().any(|shape| matches!(shape, Shape::Rect(_) | Shape::Circle(_))));
    assert!(selected_path.iter().all(|shape| !matches!(shape, Shape::Path(path) if path.stroke.width <= 0.0)));

    app.session.active_mut().unwrap().selection.segments.insert(curve, [(0, 0)].into_iter().collect());
    let segment = shapes(&app);
    assert!(segment.iter().any(|shape| matches!(shape, Shape::Path(path) if path.stroke.width == look.thick)));
    assert!(segment.iter().all(|shape| !matches!(shape, Shape::Path(path) if path.stroke.width <= 0.0)));
}

/// The anchor squares and the handle-end dots `mark_shapes` draws for the marks of `app`'s selection under `look`,
/// each mark's fill and edge as two shapes, on a canvas of `rect` in a view that shows the document's points unchanged.
/// Each mark must have a larger halo behind it; the returned shapes contain its fill and edge.
fn squares_and_dots_in(app: &VectorcraftApp, look: &MarkLook, rect: Rect) -> (Vec<egui::epaint::RectShape>, Vec<egui::epaint::CircleShape>) {
    let anchors = marks(app);
    let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(1000.0, 1000.0));
    let view = CanvasView::new(screen, Point::new(500.0, 500.0), 1.0);
    let mut shapes = Vec::new();
    for set in mark_sets(&anchors) {
        mark_shapes(&mut shapes, &set, &view, rect, look, None);
    }
    let square_edges: Vec<_> = shapes
        .iter()
        .filter_map(|s| match s {
            Shape::Rect(r) if r.stroke.width > 0.0 => Some(r.rect),
            _ => None,
        })
        .collect();
    let dot_edges: Vec<_> = shapes
        .iter()
        .filter_map(|s| match s {
            Shape::Circle(c) if c.stroke.width > 0.0 => Some((c.center, c.radius)),
            _ => None,
        })
        .collect();
    for edge in &square_edges {
        assert!(
            shapes
                .iter()
                .any(|s| matches!(s, Shape::Rect(r) if r.fill == look.halo && r.stroke == Stroke::NONE && r.rect == edge.expand(look.halo_width)))
        );
    }
    for (center, radius) in &dot_edges {
        assert!(
            shapes.iter().any(
                |s| matches!(s, Shape::Circle(c) if c.fill == look.halo && c.stroke == Stroke::NONE && c.center == *center && (c.radius - radius - mark_edge_width(2.0 * radius, look) - look.halo_width).abs() < 1e-5)
            )
        );
    }
    let squares = shapes
        .iter()
        .filter_map(|s| match s {
            Shape::Rect(r) if square_edges.contains(&r.rect) => Some(r.clone()),
            _ => None,
        })
        .collect();
    let dots = shapes
        .iter()
        .filter_map(|s| match s {
            Shape::Circle(c) if dot_edges.contains(&(c.center, c.radius)) => Some(*c),
            _ => None,
        })
        .collect();
    (squares, dots)
}

/// Halos extend by the requested width beyond the tessellated mark, for joined and separate fill/stroke shapes.
#[test]
fn anchor_and_handle_halos_have_the_requested_width_outside_the_stroke() {
    let (mut app, _) = scene();
    app.session.prefs.show_handles_multiple_anchors = true;
    app.select_tool("directSelection");
    let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(1000.0, 1000.0));
    let view = CanvasView::new(screen, Point::new(500.0, 500.0), 1.0);
    for anchor_size in [1, 3] {
        app.session.prefs.anchor_size = anchor_size;
        let anchors = marks(&app);
        for thin in [0.0, 1.0, 2.0] {
            for width in [0.0, 1.5] {
                let look = MarkLook { thin, halo_width: width, halo: Color32::RED, ..mark_look(20.0) };
                for joins in [None, Joins::of(1.0, &egui::epaint::TessellationOptions::default(), 1.0)] {
                    let mut shapes = Vec::new();
                    for set in mark_sets(&anchors) {
                        mark_shapes(&mut shapes, &set, &view, screen, &look, joins);
                    }
                    let (mut squares, mut circles) = (0, 0);
                    // Disable feathering and pixel snapping to measure the geometric painted boundary.
                    let options = egui::epaint::TessellationOptions { feathering: false, round_rects_to_pixels: false, ..Default::default() };
                    let bounds = |shapes: &[Shape]| {
                        let mut tessellator = egui::epaint::Tessellator::new(1.0, options, [1, 1], Vec::new());
                        let mut mesh = egui::Mesh::default();
                        for shape in shapes {
                            tessellator.tessellate_shape(shape.clone(), &mut mesh);
                        }
                        assert!(!mesh.is_empty(), "the measured shape paints geometry");
                        mesh.calc_bounds()
                    };
                    for (i, pair) in shapes.windows(2).enumerate() {
                        let (kind, stroke) = match (&pair[0], &pair[1]) {
                            (Shape::Rect(halo), Shape::Rect(mark)) if halo.fill == look.halo => {
                                squares += 1;
                                ("square", mark.stroke)
                            }
                            (Shape::Circle(halo), Shape::Circle(mark)) if halo.fill == look.halo => {
                                circles += 1;
                                ("circle", mark.stroke)
                            }
                            _ => continue,
                        };
                        // Without joined painting the next shape supplies the mark's separate stroke.
                        let end = i + if stroke == Stroke::NONE && thin > 0.0 { 3 } else { 2 };
                        let expected = bounds(&shapes[i + 1..end]).expand(width);
                        let halo = bounds(&shapes[i..i + 1]);
                        assert!(
                            (halo.min - expected.min).length() < 1e-4 && (halo.max - expected.max).length() < 1e-4,
                            "the {kind} halo extends beyond the tessellated stroke: size {anchor_size}, {thin}, {width}: {halo:?} vs {expected:?}"
                        );
                    }
                    assert!(squares > 0 && circles > 0, "both anchors and handle ends were checked");
                }
            }
        }
    }
}

/// [`squares_and_dots_in`] on a canvas of the whole view.
fn squares_and_dots(app: &VectorcraftApp, look: &MarkLook) -> (Vec<egui::epaint::RectShape>, Vec<egui::epaint::CircleShape>) {
    squares_and_dots_in(app, look, Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(1000.0, 1000.0)))
}

/// A look with the theme's handle ends 6 and 8 pt across, a 1 pt white halo, and `reach`.
fn mark_look(reach: f32) -> MarkLook {
    MarkLook {
        line: Color32::BLACK,
        fill: Color32::WHITE,
        edge: Color32::BLACK,
        halo: Color32::WHITE,
        halo_width: 1.0,
        anchor: 6.0,
        large: 8.0,
        thin: 1.0,
        medium: 2.0,
        thick: 3.0,
        reach,
    }
}

// The handle end of another path's selected anchor that lies off the canvas still draws while its dot, sized with the
// anchors, reaches onto it: at Size 7 a Large end is 12 pt across, so its center 7 pt left of the canvas is within its
// half side, edge and feathered point of it, though not within the theme's large handle end's. Its halo ring reaches
// one point further, so a center 8.5 pt off still draws. The same holds for the edited path's own handle end.
#[test]
fn another_paths_large_handle_end_just_off_the_canvas_draws() {
    let (mut app, curve) = scene();
    app.session.prefs.anchor_size = 7;
    app.session.prefs.handle_style = "large".into();
    app.session.prefs.show_handles_multiple_anchors = true;
    app.select_tool("directSelection");
    let other = id_of(&app.run("path.create", json!({"d": "M300 300 C330 300 360 330 360 360"})).unwrap());
    app.run("select.anchors", json!({"id": curve.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    app.run("select.anchors", json!({"id": other.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    let look = mark_look(2.0);
    let ends_at = |dots: &[egui::epaint::CircleShape]| dots.iter().filter(|d| d.center == egui::pos2(330.0, 300.0)).count();
    let (_, all) = squares_and_dots(&app, &look);
    assert!(ends_at(&all) > 0, "on the whole canvas, the other path's out handle end at (330, 300) draws");
    let (_, beside) = squares_and_dots_in(&app, &look, Rect::from_min_max(egui::pos2(337.0, 200.0), egui::pos2(600.0, 400.0)));
    assert_eq!(ends_at(&beside), ends_at(&all), "7 pt off the canvas, the end still reaches onto it");
    let (_, ring) = squares_and_dots_in(&app, &look, Rect::from_min_max(egui::pos2(338.5, 200.0), egui::pos2(600.0, 400.0)));
    assert_eq!(ends_at(&ring), ends_at(&all), "8.5 pt off the canvas, the end's halo still reaches onto it");
    let (_, far) = squares_and_dots_in(&app, &look, Rect::from_min_max(egui::pos2(345.0, 200.0), egui::pos2(600.0, 400.0)));
    assert_eq!(ends_at(&far), 0, "15 pt off the canvas, it does not");

    app.run("select.anchors", json!({"id": other.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    let (_, all) = squares_and_dots(&app, &look);
    assert!(ends_at(&all) > 0, "on the whole canvas, the edited path's out handle end at (330, 300) draws");
    let (_, beside) = squares_and_dots_in(&app, &look, Rect::from_min_max(egui::pos2(337.0, 200.0), egui::pos2(600.0, 400.0)));
    assert_eq!(ends_at(&beside), ends_at(&all), "7 pt off the canvas, the edited path's end still reaches onto it");
    let (_, ring) = squares_and_dots_in(&app, &look, Rect::from_min_max(egui::pos2(338.5, 200.0), egui::pos2(600.0, 400.0)));
    assert_eq!(ends_at(&ring), ends_at(&all), "8.5 pt off the canvas, the edited path's halo still reaches onto it");
    let (_, far) = squares_and_dots_in(&app, &look, Rect::from_min_max(egui::pos2(345.0, 200.0), egui::pos2(600.0, 400.0)));
    assert_eq!(ends_at(&far), 0, "15 pt off the canvas, the edited path's end does not");
}

// Selection & Anchor Display › Size sizes the direction handles' ends with the anchors: a Solid or Hollow end is as
// wide as an anchor square at every Size, and a Large end is bigger than the anchors as the theme's large handle end is
// than its small one. Solid and Large ends are solid dots in the color of the path's selected anchors, Hollow ends
// take the look's fill as the unselected anchors do.
#[test]
fn handle_ends_follow_the_anchor_size_and_the_handle_style() {
    let (mut app, curve) = scene();
    let look = mark_look(20.0);
    app.session.prefs.show_handles_multiple_anchors = true;
    let mut draw = |size: u32, style: &str| {
        app.session.prefs.anchor_size = size;
        app.session.prefs.handle_style = style.into();
        app.select_tool("directSelection");
        app.run("select.anchors", json!({"id": curve.0, "anchors": [[0, 1], [0, 2]], "mode": "set"})).unwrap();
        squares_and_dots(&app, &look)
    };
    let filled = |fill: Color32| fill != Color32::TRANSPARENT;
    let mut widths = Vec::new();
    for size in [1, 3, 7] {
        for style in ["solid", "hollow", "large"] {
            let (squares, dots) = draw(size, style);
            assert!(!squares.is_empty() && !dots.is_empty(), "Size {size}, {style}: anchors and handle ends are drawn");
            let anchor = squares[0].rect.width();
            assert!(squares.iter().all(|s| s.rect.width() == anchor && s.rect.height() == anchor), "Size {size}, {style}: one anchor side");
            let end = dots[0].radius * 2.0;
            assert!(dots.iter().all(|d| d.radius * 2.0 == end), "Size {size}, {style}: one handle end side");
            if style == "large" {
                assert!(end > anchor, "Size {size}: Large handle ends are bigger than the anchors ({end} and {anchor})");
                assert!((end / anchor - look.large / look.anchor).abs() < 1e-5, "Size {size}: Large ends grow with the anchors");
            } else {
                assert_eq!(end, anchor, "Size {size}, {style}: handle ends are as wide as the anchors");
            }
            let selected: Vec<Color32> = squares.iter().map(|s| s.fill).filter(|f| filled(*f) && *f != look.fill).collect();
            assert!(!selected.is_empty(), "Size {size}, {style}: the selected anchors are drawn filled");
            let ends: Vec<Color32> = dots.iter().map(|d| d.fill).filter(|f| filled(*f)).collect();
            let want = if style == "hollow" { look.fill } else { selected[0] };
            assert!(!ends.is_empty() && ends.iter().all(|f| *f == want), "Size {size}, {style}: handle ends filled {ends:?}, wanted {want:?}");
            widths.push((size, style, end));
        }
    }
    for style in ["solid", "hollow", "large"] {
        let at = |size: u32| widths.iter().find(|w| w.0 == size && w.1 == style).map(|w| w.2).unwrap_or_default();
        assert!(at(1) < at(3) && at(3) < at(7), "{style}: handle ends grow with Size ({}, {}, {})", at(1), at(3), at(7));
    }
}

// A theme whose small handle end is 0 gives Large ends the anchor's side instead of an infinite one.
#[test]
fn large_handle_ends_keep_the_anchor_side_when_the_theme_gives_no_small_end() {
    assert_eq!(handle_end_side(HandleStyle::Large, 5.0, 0.0, 8.0), 5.0);
    assert_eq!(handle_end_side(HandleStyle::Large, 5.0, -2.0, 8.0), 5.0, "a negative small end counts as none");
    assert_eq!(handle_end_side(HandleStyle::Large, 5.0, 4.0, 8.0), 10.0, "with a small end, Large grows with the theme's ratio");
}

/// Anchors are a point smaller under the selection tools that move objects than under the tools that edit anchors,
/// at every Size.
#[test]
fn anchors_are_smaller_under_the_selection_tool_than_under_the_tools_that_edit_them() {
    let (mut app, _) = scene();
    app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
    let mut size_under = |tool: &str| {
        app.select_tool(tool);
        assert!(!shown_paths(&marks(&app)).is_empty(), "{tool} shows the selection's anchors");
        marks(&app).options.anchor_size.unwrap()
    };
    let (selection, group, direct, pen) = (size_under("selection"), size_under("groupSelection"), size_under("directSelection"), size_under("pen"));
    assert_eq!(direct, ANCHOR_AT_DEFAULT_SIZE);
    assert_eq!(pen, direct, "the Pen tool draws anchors as Direct Selection does");
    assert_eq!(selection, direct - SELECTING_ANCHOR_SHRINK);
    assert_eq!(group, selection, "Group Selection moves objects as the Selection tool does");
    let largest = |tool: &str| path_options(&Prefs { anchor_size: 7, ..Default::default() }, tool).anchor_size.unwrap();
    assert_eq!(largest("directSelection") - largest("selection"), SELECTING_ANCHOR_SHRINK, "Size grows both alike");
}

/// The revision is of the drawn outline: the same paths and colour give one value, other paths or another colour do not.
#[test]
fn the_outline_revision_follows_what_is_drawn() {
    let line = |x: f64| {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((x, 1.0));
        path
    };
    let rev = |paths: &[BezPath], key: Option<&BezPath>, color: Color32| outline_revision(paths, key, color.to_array());
    let base = rev(&[line(1.0)], None, Color32::RED);
    assert_eq!(base, rev(&[line(1.0)], None, Color32::RED), "equal inputs");
    assert_ne!(base, rev(&[line(2.0)], None, Color32::RED), "a moved point");
    assert_ne!(base, rev(&[line(1.0)], None, Color32::BLUE), "another colour");
    assert_ne!(base, rev(&[line(1.0)], Some(&line(1.0)), Color32::RED), "a key outline");
    assert_ne!(base, rev(&[line(1.0), line(1.0)], None, Color32::RED), "another number of paths");
}

#[test]
fn an_empty_selection_has_no_marks() {
    let (mut app, _) = scene();
    app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
    assert!(!seen(&app).is_empty() && !shown_paths(&marks(&app)).is_empty());
    app.run("select.none", json!({})).unwrap();
    assert!(seen(&app).is_empty() && shown_paths(&marks(&app)).is_empty());
    let st = app.session.active().unwrap();
    assert_eq!(dots(&app, st).centers.len() + dots(&app, st).origins.len(), 0);
}

/// A path key that counts the comparisons made with it.
#[derive(Clone, Copy, Debug)]
struct Counted<'a>(u64, &'a std::cell::Cell<usize>);

impl PartialEq for Counted<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.1.set(self.1.get() + 1);
        self.0 == other.0
    }
}

impl Eq for Counted<'_> {}

impl Hash for Counted<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

// Grouping the selected anchors of 2,000 paths compares each key a bounded number of times, not once per path listed
// before it, and joins a repeated path's anchors where the path first appears, as `PathSelection::also` does.
#[test]
fn grouping_selected_anchors_by_path_compares_each_path_a_bounded_number_of_times() {
    let compared = std::cell::Cell::new(0);
    let listed = (0..2000u64).map(|key| (Counted(key, &compared), vec![key])).chain([(Counted(5, &compared), vec![9])]);
    let grouped = by_key(listed);
    assert_eq!(grouped.iter().map(|(key, _)| key.0).collect::<Vec<_>>(), (0..2000).collect::<Vec<_>>());
    assert_eq!(grouped[5].1, vec![5, 9]);
    assert!(compared.get() < 2 * 2001, "{} comparisons for 2,001 entries", compared.get());
}

thread_local! {
    /// Whether `show` draws the anchor marks with `BezierOverlay`, as it did before [`AnchorMarks`].
    pub(super) static OVERLAY_MARKS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether [`AnchorMarks`] paints its shapes one by one instead of as a mesh.
    pub(in crate::canvas) static RAW_MARKS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// How many meshes [`AnchorMarks`] and the tools' kept lines tessellated.
    pub(in crate::canvas) static MESHES_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The anchor marks as `show` drew them before [`AnchorMarks`]: two `BezierOverlay`s under `BezierTool::Anchors`.
pub(super) fn paint_with_overlay(ui: &mut egui::Ui, rect: Rect, anchors: &Anchors) {
    use craft::draw::ui::{BezierOverlay, BezierTool};
    use craft::ui::contract::Bind;
    if !anchors.paths.is_empty() {
        let mut paths = anchors.paths.clone();
        let _ = BezierOverlay::new("Anchors", Bind::bound(&mut paths), &anchors.selection)
            .tool(BezierTool::Anchors)
            .handles(anchors.handles)
            .anchors(anchors.shown)
            .segment_mark(anchors.segment_mark)
            .path_options(&anchors.options)
            .show_at(ui, rect);
    }
    if !anchors.plain.is_empty() {
        let mut paths = anchors.plain.clone();
        let _ = BezierOverlay::new("Selected anchors", Bind::bound(&mut paths), &anchors.plain_selection)
            .tool(BezierTool::Anchors)
            .handles(HandlesShown::OneAnchor)
            .anchors(anchors.shown)
            .path_options(&anchors.options)
            .show_at(ui, rect);
    }
}

/// The shapes a canvas frame paints, with the anchor marks drawn by `BezierOverlay` (`overlay`) or by
/// [`AnchorMarks`] one shape at a time.
fn canvas_shapes(app: &mut VectorcraftApp, ctx: &egui::Context, overlay: bool) -> Vec<egui::Shape> {
    OVERLAY_MARKS.with(|on| on.set(overlay));
    RAW_MARKS.with(|on| on.set(!overlay));
    canvas_frame(app, ctx, vec![]);
    let out = canvas_frame(app, ctx, vec![]);
    OVERLAY_MARKS.with(|on| on.set(false));
    RAW_MARKS.with(|on| on.set(false));
    // The overlay can emit open paths with a zero-width stroke. Like an unused placeholder,
    // these paths paint no pixels, so compare only the geometry that each implementation draws.
    crate::tests::labels::flat_painted_shapes(&out.shapes)
        .into_iter()
        .filter(|shape| match shape {
            egui::Shape::Noop => false,
            egui::Shape::Path(path) => path.fill != Color32::TRANSPARENT || !path.stroke.is_empty(),
            _ => true,
        })
        .collect()
}

/// `marks` with each run of shapes that `overlay` paints as one kept mesh replaced by that run tessellated into one
/// mesh, as `Draw::kept_mesh` tessellates it: the context's options, no font atlas discs and no clip. A run ends where
/// its mesh reaches the vertex count of the overlay's mesh at the same place; anything else is left as it was. Also
/// returns how many runs of more than one shape became a mesh.
fn kept_like(overlay: &[egui::Shape], marks: Vec<egui::Shape>, ctx: &egui::Context) -> (Vec<egui::Shape>, usize) {
    let options = ctx.tessellation_options(|options| *options);
    let mut marks = marks.into_iter().peekable();
    let mut out = Vec::new();
    let mut runs = 0;
    for shape in overlay {
        // A mesh both frames paint is compared as it is.
        let both = matches!(marks.peek(), Some(egui::Shape::Mesh(_)));
        let egui::Shape::Mesh(kept) = shape else {
            out.extend(marks.next());
            continue;
        };
        if both {
            out.extend(marks.next());
            continue;
        }
        let mut tessellator = egui::epaint::Tessellator::new(ctx.pixels_per_point(), options, [1, 1], Vec::new());
        let mut mesh = egui::Mesh::default();
        let mut run = Vec::new();
        while mesh.vertices.len() < kept.vertices.len()
            && let Some(next) = marks.next()
        {
            run.push(next.clone());
            tessellator.tessellate_shape(next, &mut mesh);
        }
        if mesh.vertices.len() == kept.vertices.len() {
            runs += usize::from(run.len() > 1);
            out.push(egui::Shape::Mesh(std::sync::Arc::new(mesh)));
        } else {
            out.extend(run);
        }
    }
    out.extend(marks);
    (out, runs)
}

// Apart from halos measured from each mark's outer edge, anchor marks paint the shapes `BezierOverlay` paints:
// under Selection, Direct Selection with a partial selection, a selected segment and Curvature, with handles shown
// for one or every selected anchor, and the Path Options color and thickness on paths without a color.
#[test]
fn the_anchor_marks_paint_what_the_bezier_overlay_paints() {
    let (mut app, curve) = scene();
    app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
    let ctx = crate::testing::ui_context();
    let compare = |app: &mut VectorcraftApp, case: &str, extra_marks: usize, change: &dyn Fn(&mut Anchors)| {
        canvas_frame(app, &ctx, vec![]);
        if let Some(marks) = app.canvas.selection_marks.as_mut() {
            change(&mut marks.anchors);
        }
        let overlay = canvas_shapes(app, &ctx, true);
        // The pinned overlay sizes halos as if strokes were centered. Check the corrected outer-edge extents,
        // then express only those halos in its old dimensions for the exact comparison of the remaining geometry.
        let mut raw = canvas_shapes(app, &ctx, false);
        let marks = app.canvas.selection_marks.as_ref().unwrap();
        let key = marks.mesh.borrow().as_ref().unwrap().key;
        let look = key.look;
        // A Rect's computed center can round differently for different sides. Rebuild each reference halo from
        // the original screen point, before rectangle construction and pixel rounding, as the overlay does.
        let mut square_halos = Vec::new();
        for set in mark_sets(&marks.anchors) {
            let side = mark_sides(set.options, &look)[0];
            for knot in set.paths.iter().flat_map(|path| &path.subpaths).flat_map(|sub| &sub.knots) {
                let at = key.view.to_screen(knot.anchor);
                let square = |side| Rect::from_center_size(at, egui::Vec2::splat(side));
                square_halos.push((square(side), square(side + 2.0 * look.halo_width), square(side + look.thin + 2.0 * look.halo_width)));
            }
        }
        let mut halos = 0;
        for i in 0..raw.len().saturating_sub(1) {
            let (before, after) = raw.split_at_mut(i + 1);
            match (&mut before[i], &after[0]) {
                (Shape::Rect(halo), Shape::Rect(mark)) if halo.fill == look.halo && halo.stroke == Stroke::NONE && mark.stroke.width > 0.0 => {
                    if let Some((_, correct, legacy)) = square_halos.iter().find(|(square, _, _)| *square == mark.rect) {
                        assert_eq!(halo.rect, *correct, "{case}: a halo outside an inside square stroke");
                        halo.rect = *legacy;
                        halos += 1;
                    }
                }
                (Shape::Circle(halo), Shape::Circle(mark))
                    if halo.fill == look.halo && halo.stroke == Stroke::NONE && mark.stroke.width > 0.0 && halo.center == mark.center =>
                {
                    assert!((halo.radius - mark.radius - mark.stroke.width - look.halo_width).abs() < 1e-5, "{case}: a halo outside a circle stroke");
                    halo.radius = (2.0 * mark.radius + look.thin + 2.0 * look.halo_width) / 2.0;
                    halos += 1;
                }
                _ => {}
            }
        }
        assert!(halos > 0, "{case}: compared corrected halos");
        // The overlay paints its anchors and handles as one kept mesh, the marks paint them one shape at a time.
        let (marks, runs) = kept_like(&overlay, raw, &ctx);
        assert!(runs > 0, "{case}: the overlay painted the marks as a kept mesh ({} shapes)", overlay.len());
        let mut remaining = marks;
        for shape in &overlay {
            let Some(index) = remaining.iter().position(|mark| mark == shape) else {
                panic!("{case}: the marks did not paint an overlay shape");
            };
            let _ = remaining.remove(index);
        }
        assert_eq!(remaining.len(), extra_marks, "{case}: unexpected extra selection marks");
    };
    let same = |_: &mut Anchors| {};
    app.select_tool("selection");
    compare(&mut app, "the Selection tool", 0, &same);
    // The overlay at the pinned craft-libs draws every handle end at the theme's small handle end and fills it white
    // under every handle style, where the marks size the ends with the anchors and fill Solid and Large ends with the
    // path's color (`handle_ends_follow_the_anchor_size_and_the_handle_style`). So the two are compared with Hollow
    // handles at Size 4, where the anchors are as wide as the theme's small handle end (6 pt in both size sets).
    for (multiple, style) in [(true, "hollow"), (false, "hollow")] {
        app.session.prefs.show_handles_multiple_anchors = multiple;
        app.session.prefs.handle_style = style.into();
        app.session.prefs.anchor_size = 4;
        app.select_tool("directSelection");
        app.run("select.anchors", json!({"id": curve.0, "anchors": [[0, 1], [0, 2]], "mode": "set"})).unwrap();
        compare(&mut app, &format!("Direct Selection, multiple {multiple}, {style}"), 0, &same);
        app.run("select.anchors", json!({"id": curve.0, "anchors": [[0, 2]], "mode": "set"})).unwrap();
        compare(&mut app, &format!("one anchor, multiple {multiple}, {style}"), 0, &same);
    }
    // A segment selected in place keeps the revision, so the kept marks are dropped to build them again.
    let pick_segment = |app: &mut VectorcraftApp| {
        app.session.active_mut().unwrap().selection.segments.insert(curve, [(0, 1)].into_iter().collect());
        app.canvas.selection_marks = None;
    };
    // The overlay shows a segment's handles only with Show Handles When Multiple Anchors Are Selected on.
    app.session.prefs.show_handles_multiple_anchors = true;
    pick_segment(&mut app);
    compare(&mut app, "a selected segment", 0, &|anchors| assert!(anchors.selection.segment.is_some(), "a segment is selected"));
    app.session.active_mut().unwrap().selection.segments.clear();
    app.run("select.all", json!({})).unwrap();
    compare(&mut app, "every handle", 0, &|anchors| anchors.handles = HandlesShown::All);
    let options = |anchors: &mut Anchors| {
        anchors.options.color = Some([10, 200, 30]);
        anchors.options.thickness = Some(3.0);
        for path in anchors.paths.iter_mut().chain(&mut anchors.plain) {
            path.color = None;
        }
    };
    compare(&mut app, "the Path Options color and thickness", 0, &options);
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    app.select_tool("directSelection");
    pick_segment(&mut app);
    compare(&mut app, "a selected segment with a thickness", 0, &options);
    app.session.prefs.handle_style = "solid".into();
    canvas_frame(&mut app, &ctx, vec![]);
    let layer_color = Srgba::from(c32(app.session.active().unwrap().doc.layer_color(curve)));
    if let Some(marks) = app.canvas.selection_marks.as_mut() {
        marks.anchors.options.color = Some([10, 200, 30]);
        marks.anchors.options.thickness = Some(3.0);
        for path in &mut marks.anchors.paths {
            path.color = None;
        }
        for path in &mut marks.anchors.plain {
            path.color = Some(layer_color);
        }
    }
    let painted = canvas_shapes(&mut app, &ctx, false);
    let marker_color = egui::Color32::from(layer_color);
    let endpoints: Vec<_> = app.session.active().unwrap().doc.node(curve).unwrap().path_data().unwrap().subpaths[0]
        .anchors
        .iter()
        .skip(1)
        .take(2)
        .map(|anchor| anchor.p)
        .collect();
    for (index, point) in [1, 2].into_iter().zip(endpoints) {
        let at = app.canvas_view().unwrap().to_screen(point);
        assert!(
            painted.iter().any(|shape| matches!(
                shape,
                egui::Shape::Rect(rect) if rect.fill == marker_color && rect.rect.center().distance(at) < 1.0
            )),
            "a filled endpoint marker uses the layer color at anchor {index}"
        );
    }
    app.session.active_mut().unwrap().selection.segments.clear();
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    app.session.prefs.show_handles_multiple_anchors = false;
    app.session.prefs.handle_style = "hollow".into();
    compare(&mut app, "paths without a color", 0, &|anchors| {
        for path in anchors.paths.iter_mut().chain(&mut anchors.plain) {
            path.color = None;
        }
    });
    app.session.active_mut().unwrap().selection.segments.clear();
    // Another path's selected anchors far off the canvas: their handles, ends and lines both off it, are left out.
    let far = id_of(&app.run("path.create", json!({"d": "M-3000 -3000 C-2900 -3100 -2800 -3100 -2700 -3000"})).unwrap());
    app.run("select.anchors", json!({"id": curve.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    app.run("select.anchors", json!({"id": far.0, "anchors": [[0, 0], [0, 1]], "mode": "add"})).unwrap();
    compare(&mut app, "handles of another path off the canvas", 0, &|anchors| {
        assert!(
            anchors.selection.others.iter().any(|(key, knots)| !knots.is_empty() && anchors.paths.iter().any(|p| p.key == *key)),
            "another path's anchors are selected"
        );
    });
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    app.select_tool("curvature");
    compare(&mut app, "the Curvature tool", 0, &same);
}

/// How many stroked lines in `shapes` reach further than four line widths and a point from their own points, as the
/// frame tessellates them: a corner drawn as a miter spike.
fn spikes(shapes: &[egui::Shape], ctx: &egui::Context) -> usize {
    let options = ctx.tessellation_options(|options| *options);
    let spiked = |shape: &egui::Shape| {
        let egui::Shape::Path(path) = shape else { return false };
        if path.stroke.width <= 0.0 || path.points.is_empty() {
            return false;
        }
        let mut tessellator = egui::epaint::Tessellator::new(ctx.pixels_per_point(), options, [1, 1], Vec::new());
        let mut mesh = egui::Mesh::default();
        tessellator.tessellate_shape(shape.clone(), &mut mesh);
        let reach = Rect::from_points(&path.points).expand(4.0 * path.stroke.width + 1.0);
        mesh.vertices.iter().any(|vertex| !reach.contains(vertex.pos))
    };
    shapes.iter().filter(|shape| spiked(shape)).count()
}

// A closed path with a corner that turns back almost on itself (0.09°) is outlined without a spike: under the
// Selection tool, with Direct Selection, with a segment selected, and with a path thickness set on the anchors layer.
#[test]
fn a_corner_that_turns_back_draws_no_spike_when_selected() {
    let mut app = blank();
    app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
    app.ui.task_bar = false;
    app.canvas.worker_started = true;
    let sliver = id_of(&app.run("path.create", json!({"d": "M100 100 L300 100 L100 100.3 Z"})).unwrap());
    let ctx = crate::testing::ui_context();
    let check = |app: &mut VectorcraftApp, case: &str, change: &dyn Fn(&mut Anchors)| {
        canvas_frame(app, &ctx, vec![]);
        if let Some(marks) = app.canvas.selection_marks.as_mut() {
            change(&mut marks.anchors);
        }
        let shapes = canvas_shapes(app, &ctx, false);
        assert!(shapes.iter().any(|shape| matches!(shape, egui::Shape::Path(_))), "{case}: the outline is drawn");
        assert_eq!(spikes(&shapes, &ctx), 0, "{case}: no line reaches past its corners");
    };
    let same = |_: &mut Anchors| {};
    app.run("select.set", json!({"ids": [sliver.0]})).unwrap();
    app.select_tool("selection");
    check(&mut app, "the Selection tool", &same);
    app.select_tool("directSelection");
    check(&mut app, "Direct Selection", &same);
    app.session.active_mut().unwrap().selection.segments.insert(sliver, [(0, 0)].into_iter().collect());
    app.canvas.selection_marks = None;
    check(&mut app, "a selected segment", &|anchors| assert!(anchors.selection.segment.is_some(), "a segment is selected"));
    app.session.active_mut().unwrap().selection.segments.clear();
    app.canvas.selection_marks = None;
    check(&mut app, "a path thickness", &|anchors| anchors.options.thickness = Some(3.0));
}

// Each selected path is stroked once, by the selection's outline: the anchors layer draws no second line over it.
#[test]
fn a_selected_path_is_outlined_once() {
    let mut app = blank();
    app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
    app.ui.task_bar = false;
    app.canvas.worker_started = true;
    // A triangle, so the bounding box does not trace it too.
    let triangle = id_of(&app.run("path.create", json!({"d": "M100 100 L200 100 L150 200 Z"})).unwrap());
    app.run("select.set", json!({"ids": [triangle.0]})).unwrap();
    let ctx = crate::testing::ui_context();
    for tool in ["selection", "directSelection"] {
        app.select_tool(tool);
        let shapes = canvas_shapes(&mut app, &ctx, false);
        let view = app.canvas_view().unwrap();
        let corners = [(100.0, 100.0), (200.0, 100.0), (150.0, 200.0)].map(|(x, y)| view.to_screen(Point::new(x, y)));
        let traces = |shape: &&egui::Shape| {
            let egui::Shape::Path(path) = shape else { return false };
            path.stroke.width > 0.0 && corners.iter().all(|corner| path.points.iter().any(|p| p.distance(*corner) < 0.5))
        };
        assert_eq!(shapes.iter().filter(traces).count(), 1, "{tool}: one line traces the triangle");
    }
}

/// The widths of the lines among `shapes` that pass within half a point of every corner in `corners`.
fn widths_tracing(shapes: &[egui::Shape], corners: &[egui::Pos2]) -> Vec<f32> {
    shapes
        .iter()
        .filter_map(|shape| match shape {
            egui::Shape::Path(path) if corners.iter().all(|corner| path.points.iter().any(|p| p.distance(*corner) < 0.5)) => Some(path.stroke.width),
            _ => None,
        })
        .filter(|width| *width > 0.0)
        .collect()
}

fn widest(widths: &[f32]) -> f32 {
    widths.iter().copied().fold(0.0, f32::max)
}

// With two objects selected, the key object (`select.key`) is drawn with a line at least twice as heavy as the line
// around the other selected object, so the key can be told apart from the rest of the selection (#11168).
#[test]
fn the_key_object_is_outlined_at_least_twice_as_heavy_as_the_other_selected_object() {
    let mut app = blank();
    app.ui.task_bar = false;
    app.canvas.worker_started = true;
    // Triangles, so the bounding box does not trace them.
    let plain = [(40.0, 60.0), (140.0, 60.0), (90.0, 160.0)];
    let keyed = [(220.0, 60.0), (320.0, 60.0), (270.0, 160.0)];
    let d = |c: [(f64, f64); 3]| format!("M{} {} L{} {} L{} {} Z", c[0].0, c[0].1, c[1].0, c[1].1, c[2].0, c[2].1);
    let a = id_of(&app.run("path.create", json!({"d": d(plain)})).unwrap());
    let b = id_of(&app.run("path.create", json!({"d": d(keyed)})).unwrap());
    app.run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    app.run("select.key", json!({"id": b.0})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    let shapes = canvas_shapes(&mut app, &ctx, false);
    let view = app.canvas_view().unwrap();
    let screen = |c: [(f64, f64); 3]| c.map(|(x, y)| view.to_screen(Point::new(x, y)));
    let (line, key) = (widths_tracing(&shapes, &screen(plain)), widths_tracing(&shapes, &screen(keyed)));
    assert!(!line.is_empty() && !key.is_empty(), "both objects are outlined: {line:?} {key:?}");
    assert!(widest(&key) >= 2.0 * widest(&line), "the key line is {key:?} wide over a selection line {line:?} wide");
}

// A key anchor (Align to Key Anchor) is framed with a line at least twice as heavy as the selection's line around its
// path, as heavy as a key object's outline.
#[test]
fn the_key_anchor_frame_is_at_least_twice_as_heavy_as_the_selection_line() {
    let mut app = blank();
    app.ui.task_bar = false;
    app.canvas.worker_started = true;
    let corners = [(100.0, 40.0), (200.0, 60.0), (150.0, 160.0)];
    let id = id_of(&app.run("path.create", json!({"d": "M100 40 L200 60 L150 160 Z"})).unwrap());
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": id.0, "anchors": [[0, 0], [0, 2]], "mode": "set"})).unwrap();
    app.run("select.key", json!({"id": id.0, "anchor": [0, 2]})).unwrap();
    let ctx = crate::testing::ui_context();
    let shapes = canvas_shapes(&mut app, &ctx, false);
    let view = app.canvas_view().unwrap();
    let line = widths_tracing(&shapes, &corners.map(|(x, y)| view.to_screen(Point::new(x, y))));
    let anchor = view.to_screen(Point::new(150.0, 160.0));
    let frames: Vec<f32> = shapes
        .iter()
        .filter_map(|shape| match shape {
            egui::Shape::Rect(rect) if rect.stroke.width > 0.0 && rect.rect.center().distance(anchor) < 0.5 => Some(rect.stroke.width),
            _ => None,
        })
        .collect();
    assert!(!line.is_empty() && !frames.is_empty(), "the path is outlined and the key anchor framed: {line:?} {frames:?}");
    assert!(widest(&frames) >= 2.0 * widest(&line), "the key anchor's frame is {frames:?} wide over a selection line {line:?} wide");
}

// The canvas tessellates the anchor marks once and paints the kept mesh while nothing they show changes: frames that
// change nothing tessellate none, and a new selection, a scroll of the view and a new zoom each tessellate them once.
#[test]
fn an_idle_frame_tessellates_no_anchor_marks() {
    let (mut app, curve) = canvas_app();
    app.select_tool("directSelection");
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    let ctx = crate::testing::ui_context();
    let frames = |app: &mut VectorcraftApp, n: usize| {
        let before = MESHES_BUILT.with(std::cell::Cell::get);
        for _ in 0..n {
            canvas_frame(app, &ctx, vec![]);
        }
        MESHES_BUILT.with(std::cell::Cell::get) - before
    };
    assert_eq!(frames(&mut app, 3), 1, "the first frame tessellates the marks");
    assert_eq!(frames(&mut app, 10), 0, "frames that change nothing");
    app.run("select.anchors", json!({"id": curve.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    assert_eq!(frames(&mut app, 5), 1, "a new selection");
    app.view_mut().unwrap().center.x += 40.0;
    assert_eq!(frames(&mut app, 5), 1, "a scroll");
    app.view_mut().unwrap().zoom *= 2.0;
    assert_eq!(frames(&mut app, 5), 1, "a new zoom");
    app.run("select.none", json!({})).unwrap();
    assert_eq!(frames(&mut app, 5), 0, "nothing selected, nothing to tessellate");
}

#[test]
fn reselecting_unchanged_art_reuses_its_anchor_mesh_after_deselecting() {
    let (mut app, curve) = canvas_app();
    app.select_tool("directSelection");
    let ctx = crate::testing::ui_context();
    let frames = |app: &mut VectorcraftApp| {
        let before = MESHES_BUILT.with(std::cell::Cell::get);
        for _ in 0..3 {
            canvas_frame(app, &ctx, vec![]);
        }
        MESHES_BUILT.with(std::cell::Cell::get) - before
    };

    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    assert_eq!(frames(&mut app), 1, "selecting the curve builds its mesh");
    app.run("select.none", json!({})).unwrap();
    assert_eq!(frames(&mut app), 0, "clearing draws no new mesh");
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    assert_eq!(frames(&mut app), 0, "reselecting unchanged art keeps the anchor mesh");

    app.run("select.none", json!({})).unwrap();
    app.run("object.move", json!({"ids": [curve.0], "dx": 12, "dy": 0})).unwrap();
    app.run("select.none", json!({})).unwrap();
    assert_eq!(frames(&mut app), 0, "an edit with no selection left draws no marks");
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    assert_eq!(frames(&mut app), 1, "the new curve geometry needs new marks");
}

/// What a press-drag and Tab presses did: the curve's bounds, its selected anchors, and the focused accessibility node
/// after each Tab.
type Reached = (craft_geom::Rect, Vec<(usize, usize)>, Vec<Option<String>>);

/// What the canvas does with a press-drag from the curve's third anchor under `tool`, then Tab presses.
fn press_and_tab(tool: &str, overlay: bool) -> Reached {
    OVERLAY_MARKS.with(|on| on.set(overlay));
    let (mut app, curve) = canvas_app();
    app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
    app.select_tool(tool);
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    canvas_frame(&mut app, &ctx, vec![]);
    let xf = app.canvas_view().unwrap();
    // The curve's third anchor, and a drag away from it.
    let (from, to) = (xf.to_screen(Point::new(110.0, 40.0)), xf.to_screen(Point::new(130.0, 60.0)));
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    canvas_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(from)]);
    canvas_frame(&mut app, &ctx, vec![button(from, true)]);
    for i in 1..=5 {
        canvas_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(from + (to - from) * (i as f32 / 5.0))]);
    }
    canvas_frame(&mut app, &ctx, vec![button(to, false)]);
    let tab = egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
    let focused = (0..4)
        .map(|_| {
            let out = canvas_frame(&mut app, &ctx, vec![tab.clone()]);
            let update = out.platform_output.accesskit_update.as_ref().expect("an accessibility tree");
            update.nodes.iter().find(|(id, _)| *id == update.focus).and_then(|(_, node)| node.label().map(str::to_owned))
        })
        .collect();
    OVERLAY_MARKS.with(|on| on.set(false));
    let st = app.session.active().unwrap();
    let bounds = st.doc.bounds_of(&[curve], false).unwrap();
    let mut chosen: Vec<(usize, usize)> = st.selection.partial(curve).map(|set| set.iter().copied().collect()).unwrap_or_default();
    chosen.sort_unstable();
    (bounds, chosen, focused)
}

// A press on a shown anchor reaches the tool and Tab from the canvas goes where it went with `BezierOverlay`: the
// Selection tool drags the whole path, Direct Selection drags the anchor, and Tab keeps the focus on the canvas.
#[test]
fn a_press_on_an_anchor_and_tab_reach_what_they_reached_with_the_overlay() {
    for tool in ["selection", "directSelection"] {
        let overlay = press_and_tab(tool, true);
        let marks = press_and_tab(tool, false);
        assert_eq!(marks, overlay, "{tool}");
        let (bounds, ..) = &marks;
        assert!((bounds.x0 - 40.0).abs() > 1.0 || (bounds.x1 - 180.0).abs() > 1.0, "{tool}: the drag edited the curve: {bounds:?}");
    }
}

thread_local! {
    /// How many times the canvas built the selection's marks ([`SelectionMarks::build`]).
    pub(in crate::canvas) static MARKS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The marks the canvas drew last, for comparing with what the builders give now.
fn kept(app: &VectorcraftApp) -> (Vec<Vec<craft_geom::Rect>>, usize) {
    let marks = app.canvas.selection_marks.as_ref().expect("the canvas drew the selection's marks");
    let boxes = marks.outlines.iter().map(|o| o.paths.iter().map(|p| p.bounding_box()).collect()).collect();
    (boxes, all_selected(&marks.anchors.selection) + all_selected(&marks.anchors.plain_selection))
}

// Whole-app frames build the selection's marks once for each change: none in frames that change nothing, one after
// the selection changes and one after the tool changes, and what the canvas keeps is what the builders give.
#[test]
fn the_canvas_builds_the_selection_marks_once_per_change() {
    let (mut app, curve) = scene();
    app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
    let ctx = crate::testing::ui_context();
    let frames = |app: &mut VectorcraftApp, n: usize| {
        let before = MARKS_BUILT.with(std::cell::Cell::get);
        for _ in 0..n {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0));
            crate::testing::app_frame(app, &ctx, egui::RawInput { screen_rect: Some(screen), ..Default::default() });
        }
        MARKS_BUILT.with(std::cell::Cell::get) - before
    };
    frames(&mut app, 3);
    assert_eq!(frames(&mut app, 10), 0, "frames that change nothing build no marks");
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    assert_eq!(frames(&mut app, 5), 1, "a new selection builds its marks once");
    let st = app.session.active().unwrap();
    let boxes = outlines(&app, st).iter().map(|o| o.paths.iter().map(|p| p.bounding_box()).collect()).collect::<Vec<_>>();
    let shown = marks(&app);
    assert_eq!(kept(&app), (boxes, all_selected(&shown.selection) + all_selected(&shown.plain_selection)));
    app.select_tool("directSelection");
    assert_eq!(frames(&mut app, 5), 1, "another tool builds the marks once");
}

#[test]
fn closing_the_last_document_releases_reusable_selection_marks() {
    let (mut app, curve) = scene();
    let ctx = crate::testing::ui_context();
    let frame = |app: &mut VectorcraftApp| {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0));
        crate::testing::app_frame(app, &ctx, egui::RawInput { screen_rect: Some(screen), ..Default::default() });
    };
    app.select_tool("directSelection");
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    frame(&mut app);
    app.run("select.none", json!({})).unwrap();
    frame(&mut app);
    assert!(app.canvas.selection_marks.is_some(), "deselection keeps reusable marks for the open drawing");
    app.session.execute("file.close", &json!({})).unwrap();
    assert!(app.session.active().is_none());
    frame(&mut app);
    assert!(app.canvas.selection_marks.is_none(), "the closed drawing's marks are released");
}

/// Every point of the outlines, the anchors and their handles, and the dots, in order.
fn points_of(outlines: &[Outlined], anchors: &Anchors, dots: &Dots) -> Vec<Point> {
    let mut out = vec![];
    for path in outlines.iter().flat_map(|o| o.paths.iter().chain(&o.key)) {
        for el in path.elements() {
            match *el {
                PathEl::MoveTo(a) | PathEl::LineTo(a) => out.push(a),
                PathEl::QuadTo(a, b) => out.extend([a, b]),
                PathEl::CurveTo(a, b, c) => out.extend([a, b, c]),
                PathEl::ClosePath => {}
            }
        }
    }
    for knot in anchors.paths.iter().chain(&anchors.plain).flat_map(|p| &p.subpaths).flat_map(|sp| &sp.knots) {
        out.extend([knot.anchor, knot.in_ctrl, knot.out_ctrl]);
    }
    out.extend(dots.origins.iter().chain(&dots.centers).chain(&dots.registrations).chain(&dots.key_anchor).map(|(at, _)| *at));
    out
}

/// Whether the marks the canvas keeps are, to rounding, the ones the builders give for the state now.
fn kept_marks_are_current(app: &VectorcraftApp) -> bool {
    let kept = app.canvas.selection_marks.as_ref().expect("the canvas drew the selection's marks");
    let st = app.session.active().unwrap();
    let now = points_of(&outlines(app, st), &anchors(app, st, app.session.tool_id(), false), &dots(app, st));
    let was = points_of(&kept.outlines, &kept.anchors, &kept.dots);
    now.len() == was.len() && now.iter().zip(&was).all(|(a, b)| (*a - *b).hypot() < 1e-9)
}

// Whole-app frames keep the selection's marks through a new revision of the same document and selection, and move
// them with a move of the selection instead of building them: a move command, each step of a drag, and the drag's end
// build nothing and keep the marks of the state now. A scale and an undo still build them once.
#[test]
fn a_move_of_the_selection_moves_its_marks_without_building_them() {
    let (mut app, _) = scene();
    app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
    let ctx = crate::testing::ui_context();
    let frames = |app: &mut VectorcraftApp, n: usize| {
        let before = MARKS_BUILT.with(std::cell::Cell::get);
        for _ in 0..n {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0));
            crate::testing::app_frame(app, &ctx, egui::RawInput { screen_rect: Some(screen), ..Default::default() });
        }
        MARKS_BUILT.with(std::cell::Cell::get) - before
    };
    frames(&mut app, 3);
    let layer = app.session.active().unwrap().doc.layers[0].id;
    let revision = app.session.active().unwrap().revision;
    app.run("layer.setCurrent", json!({"id": layer.0})).unwrap();
    assert_ne!(app.session.active().unwrap().revision, revision, "a new revision");
    assert_eq!(frames(&mut app, 3), 0, "a new revision of the same document and selection");
    app.run("object.move", json!({"dx": 12.25, "dy": -5})).unwrap();
    assert_eq!(frames(&mut app, 3), 0, "a move command");
    assert!(kept_marks_are_current(&app), "after a move command");

    app.session.begin_interaction("Move").unwrap();
    for dx in [3.0, 7.5, -2.0] {
        app.session.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, dx, 4], "copy": false})).unwrap();
        assert_eq!(frames(&mut app, 2), 0, "a drag's step by {dx}");
        assert!(kept_marks_are_current(&app), "after a drag's step by {dx}");
    }
    app.session.commit_interaction().unwrap();
    assert_eq!(frames(&mut app, 2), 0, "the drag's end");
    assert!(kept_marks_are_current(&app), "after the drag");

    app.run("object.transform", json!({"matrix": [2, 0, 0, 1, 0, 0]})).unwrap();
    assert_eq!(frames(&mut app, 3), 1, "a scale");
    assert!(kept_marks_are_current(&app), "after a scale");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(frames(&mut app, 3), 1, "an undo");
    assert!(kept_marks_are_current(&app), "after an undo");
}

/// The box of the anchors that show.
fn anchors_box(anchors: &Anchors) -> craft_geom::Rect {
    let points = shown_paths(anchors).into_iter().flat_map(|p| &p.subpaths).flat_map(|sp| &sp.knots).map(|k| k.anchor);
    points.map(|p| craft_geom::Rect::from_points(p, p)).reduce(|a, b| a.union(b)).expect("anchors show")
}

/// The outline, the anchors, the key outline, the key anchor and the hover outline of a key that
/// its blend turns stand where the canvas draws the key, and the whole blend's outline goes round
/// the keys as drawn.
#[test]
fn the_marks_of_a_turned_blend_key_stand_where_it_is_drawn() {
    let (mut app, _) = canvas_app();
    app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
    let (blend, bar) = turned_bar(&mut app);
    let drawn = craft_geom::Rect::new(240.0, 220.0, 260.0, 280.0);
    app.run("select.set", json!({"ids": [bar.0]})).unwrap();
    for tool in ["selection", "directSelection"] {
        app.select_tool(tool);
        let shown = seen(&app);
        assert!(shown.iter().flat_map(|o| &o.1).any(|r| is_box(*r, drawn)), "{tool}: {shown:?}");
        // The spine shows with the key, so its anchors are left out by the key's id.
        let mut of_bar = marks(&app);
        of_bar.paths.retain(|p| p.key == bar.0);
        assert!(is_box(anchors_box(&of_bar), drawn), "{tool}: {:?}", anchors_box(&of_bar));
    }
    let st = app.session.active_mut().unwrap();
    st.selection.key = Some(bar);
    st.selection.key_anchor = Some((bar, (0, 1)));
    assert!(seen(&app).iter().any(|o| o.2.is_some_and(|r| is_box(r, drawn))), "the key object's outline");
    let key_anchor = dots(&app, app.session.active().unwrap()).key_anchor.unwrap().0;
    assert!(key_anchor.distance(Point::new(260.0, 280.0)) < 1e-6, "{key_anchor:?}");
    let hovered = outline_of(&app.canvas.hover_outline, app.session.active().unwrap(), bar, view_hides(&app), false).unwrap();
    assert!(is_box(hovered.path.bounding_box(), drawn), "{:?}", hovered.path.bounding_box());

    app.run("select.set", json!({"ids": [blend.0]})).unwrap();
    let whole = craft_geom::Rect::new(40.0, 40.0, 260.0, 280.0);
    assert!(seen(&app).iter().flat_map(|o| &o.1).any(|r| is_box(*r, whole)), "{:?}", seen(&app));
}

/// Moving an object inside a key that its blend turns moves it another way on the canvas and can
/// turn the key, so the marks are built again instead of moved by the same distance.
#[test]
fn the_marks_of_an_object_moved_inside_a_turned_blend_key_follow_the_turn() {
    let (mut app, _) = canvas_app();
    app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
    let bar = id_of(&app.run("shape.rectangle", json!({"x": 220, "y": 240, "width": 60, "height": 8})).unwrap());
    let other = id_of(&app.run("shape.rectangle", json!({"x": 220, "y": 252, "width": 60, "height": 8})).unwrap());
    let key = id_of(&app.run("object.group", json!({"ids": [bar.0, other.0]})).unwrap());
    turning_blend(&mut app, key);
    app.run("select.set", json!({"ids": [bar.0]})).unwrap();
    let ctx = crate::testing::ui_context();
    canvas_frame(&mut app, &ctx, vec![]);
    assert!(kept_marks_are_current(&app), "before the move");
    app.run("object.move", json!({"dx": -60, "dy": 0})).unwrap();
    canvas_frame(&mut app, &ctx, vec![]);
    assert!(kept_marks_are_current(&app), "after the move");
}

/// In a zoomed and rotated view, the pointer takes the drawn edge of a key its blend turns and
/// drags it along: the edge lands under the pointer, the marks go with it, and one undo takes the
/// drag back.
#[test]
fn a_turned_blend_keys_edge_follows_the_pointer_in_a_rotated_view() {
    use egui::{Event, Modifiers};
    let (mut app, _) = canvas_app();
    let (_, bar) = turned_bar(&mut app);
    app.run("select.none", json!({})).unwrap();
    app.select_tool("directSelection");
    (app.ui.view.smart_guides, app.ui.view.snap_to_point) = (false, false);
    let ctx = crate::testing::ui_context();
    canvas_frame(&mut app, &ctx, vec![]);
    app.run("view.rotate", json!({"angle": 30})).unwrap();
    let view = app.view_mut().unwrap();
    (view.center, view.zoom) = (Point::new(250.0, 250.0), 1.75);
    canvas_frame(&mut app, &ctx, vec![]);
    let space = app.canvas_view().unwrap();
    let (from, to) = (space.to_screen(Point::new(250.0, 280.0)), space.to_screen(Point::new(250.0, 310.0)));
    assert!((to - from).x.abs() > 10.0, "the view is turned");
    let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    let before = app.session.active().unwrap().doc.node(bar).unwrap().clone();
    let steps = app.session.active().unwrap().history.undo.len();
    canvas_frame(&mut app, &ctx, vec![Event::PointerMoved(from)]);
    canvas_frame(&mut app, &ctx, vec![button(from, true)]);
    canvas_frame(&mut app, &ctx, vec![Event::PointerMoved(from + (to - from) * 0.5)]);
    canvas_frame(&mut app, &ctx, vec![Event::PointerMoved(to)]);
    canvas_frame(&mut app, &ctx, vec![button(to, false)]);
    canvas_frame(&mut app, &ctx, vec![]);
    let drawn = drawn_object(&app.session.active().unwrap().doc, bar).unwrap().geometric_bounds().unwrap();
    assert!(is_box(drawn, craft_geom::Rect::new(240.0, 220.0, 260.0, 310.0)), "{drawn:?}");
    assert!(kept_marks_are_current(&app), "the marks go with the edge");
    assert_eq!(app.session.active().unwrap().history.undo.len(), steps + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(*app.session.active().unwrap().doc.node(bar).unwrap(), before, "one undo step");
}

/// The mesh of the anchor marks the canvas keeps.
fn kept_mesh(app: &VectorcraftApp) -> Arc<egui::Mesh> {
    let marks = app.canvas.selection_marks.as_ref().expect("the canvas drew the selection's marks");
    let kept = marks.mesh.borrow();
    Arc::clone(&kept.as_ref().expect("the canvas kept the anchor marks' mesh").mesh)
}

// A drag of the selection moves the kept mesh of its anchor marks instead of tessellating them again: steps of whole
// pixels tessellate nothing and leave the mesh a new tessellation gives, a new revision of the same marks keeps it, and
// a step of part of a pixel or one that takes the marks past the canvas's edge tessellates them once.
#[test]
fn a_drag_of_the_selection_moves_the_anchor_marks_mesh_without_tessellating_it() {
    let (mut app, curve) = canvas_app();
    app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
    app.select_tool("selection");
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    let ctx = crate::testing::ui_context();
    let frames = |app: &mut VectorcraftApp, n: usize| {
        let before = MESHES_BUILT.with(std::cell::Cell::get);
        for _ in 0..n {
            canvas_frame(app, &ctx, vec![]);
        }
        MESHES_BUILT.with(std::cell::Cell::get) - before
    };
    assert_eq!(frames(&mut app, 2), 1, "the first frame tessellates the marks");
    // A document distance that is `px` physical pixels across on screen.
    let pixels = |app: &VectorcraftApp, px: f64| px / (app.canvas_view().unwrap().zoom * f64::from(ctx.pixels_per_point()));
    let step = |app: &mut VectorcraftApp, dx: f64| {
        app.session.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, dx, 0], "copy": false})).unwrap();
    };

    let layer = app.session.active().unwrap().doc.layers[0].id;
    app.run("layer.setCurrent", json!({"id": layer.0})).unwrap();
    assert_eq!(frames(&mut app, 2), 0, "a new revision of the same document and selection");

    // The kept mesh matches the one marks built now tessellate; the kept marks go back afterwards, so the drag
    // goes on moving them.
    let matches_new = |app: &mut VectorcraftApp, case: &str| {
        let moved = kept_mesh(app);
        let kept = app.canvas.selection_marks.take();
        canvas_frame(app, &ctx, vec![]);
        let fresh = kept_mesh(app);
        app.canvas.selection_marks = kept;
        assert!(!fresh.vertices.is_empty(), "{case}: the marks drew something");
        assert_eq!(moved.indices, fresh.indices, "{case}: the moved mesh has the triangles of a new one");
        assert_eq!(moved.vertices.len(), fresh.vertices.len(), "{case}");
        for (a, b) in moved.vertices.iter().zip(&fresh.vertices) {
            assert_eq!(a.color, b.color, "{case}");
            assert!((a.pos - b.pos).length() < 1e-3, "{case}: a moved vertex at {:?}, a new one at {:?}", a.pos, b.pos);
        }
    };

    app.session.begin_interaction("Move").unwrap();
    let built = MARKS_BUILT.with(std::cell::Cell::get);
    for px in [3.0, 10.0, -4.0] {
        let dx = pixels(&app, px);
        step(&mut app, dx);
        assert_eq!(frames(&mut app, 2), 0, "a drag's step to {px} pixels");
    }
    assert_eq!(MARKS_BUILT.with(std::cell::Cell::get), built, "the drag moved the kept marks");
    matches_new(&mut app, "after whole pixels");

    let built = MARKS_BUILT.with(std::cell::Cell::get);
    let dx = pixels(&app, -4.5);
    step(&mut app, dx);
    assert_eq!(frames(&mut app, 2), 1, "a step to part of a pixel");
    let dx = pixels(&app, -3.5);
    step(&mut app, dx);
    assert_eq!(frames(&mut app, 2), 0, "a whole pixel from the marks tessellated at part of one");
    assert_eq!(MARKS_BUILT.with(std::cell::Cell::get), built, "the drag moved the kept marks");
    matches_new(&mut app, "after part of a pixel and a whole one");
    // Whole pixels from the last step.
    let dx = pixels(&app, 1996.5);
    step(&mut app, dx);
    assert_eq!(frames(&mut app, 2), 1, "a step past the canvas's edge");
    app.session.commit_interaction().unwrap();
}

// At a zoom whose screen positions `f32` cannot hold exactly, a drag of whole pixels still moves the kept mesh, and the
// moved mesh is the one a new tessellation gives, also after a step whose `f32` screen positions move by a little more
// or less than the whole pixels.
#[test]
fn a_drag_at_an_uneven_zoom_moves_the_anchor_marks_mesh_without_tessellating_it() {
    let (mut app, curve) = canvas_app();
    app.session.prefs.hide_anchors_with_selection_and_shape_tools = false;
    app.select_tool("selection");
    app.run("select.set", json!({"ids": [curve.0]})).unwrap();
    let ctx = crate::testing::ui_context();
    let frames = |app: &mut VectorcraftApp, n: usize| {
        let before = MESHES_BUILT.with(std::cell::Cell::get);
        for _ in 0..n {
            canvas_frame(app, &ctx, vec![]);
        }
        MESHES_BUILT.with(std::cell::Cell::get) - before
    };
    assert_eq!(frames(&mut app, 2), 1, "the first frame tessellates the marks");
    app.view_mut().unwrap().zoom = 0.915_404_040_404_040_4;
    assert_eq!(frames(&mut app, 2), 1, "the new zoom tessellates the marks");
    let per_pixel = 1.0 / (app.canvas_view().unwrap().zoom * f64::from(ctx.pixels_per_point()));
    let ppp = f64::from(ctx.pixels_per_point());
    // A whole-pixel step after which the first anchor's `f32` screen position has moved by a little more or less than
    // those pixels.
    let first = {
        let view = app.canvas_view().unwrap().affine();
        view * knot_points(&app.canvas.selection_marks.as_ref().unwrap().anchors).next().unwrap()
    };
    // Within one binade the `f32` values are evenly spaced and every whole-pixel step is exact, so the step takes the
    // anchor into the next one.
    let across = (1..=1000)
        .map(f64::from)
        .find(|px| {
            let (from, to) = (first.x as f32, (first.x + px / ppp) as f32);
            to < 700.0 && (f64::from(to) - f64::from(from)) * ppp != *px
        })
        .unwrap_or_else(|| panic!("a step that f32 cannot move exactly from {first:?} at {ppp} pixels per point"));
    app.session.begin_interaction("Move").unwrap();
    for (dx, dy) in [(3.0, 0.0), (across, 0.0), (-4.0, 11.0)] {
        let matrix = [1.0, 0.0, 0.0, 1.0, dx * per_pixel, dy * per_pixel];
        app.session.preview("object.transform", &json!({"matrix": matrix, "copy": false})).unwrap();
        assert_eq!(frames(&mut app, 2), 0, "a drag's step to ({dx}, {dy}) pixels");
    }
    let moved = kept_mesh(&app);
    app.canvas.selection_marks = None;
    canvas_frame(&mut app, &ctx, vec![]);
    let fresh = kept_mesh(&app);
    assert!(!fresh.vertices.is_empty(), "the marks drew something");
    assert_eq!(moved.indices, fresh.indices, "the moved mesh has the triangles of a new one");
    assert_eq!(moved.vertices.len(), fresh.vertices.len());
    for (a, b) in moved.vertices.iter().zip(&fresh.vertices) {
        assert_eq!(a.color, b.color);
        assert!((a.pos - b.pos).length() < 1e-3, "a moved vertex at {:?}, a new one at {:?}", a.pos, b.pos);
    }
    app.session.commit_interaction().unwrap();
}

// A move of whole pixels keeps the mesh when every point's `f32` screen position moves by those whole pixels within
// the rounding of `f32`: at x = 255.7 the screen position before a one-pixel move is 255.69999695 and after it
// 256.70001221, 1.0000153 pixels on, and its squares still round one pixel on. At x = 255.999991 the position goes from
// 255.99998 to 257.0, but the marks' squares would round to other pixels than the moved mesh's.
#[test]
fn a_whole_pixel_move_keeps_the_mesh_only_when_the_screen_positions_move_by_whole_pixels() {
    let by = Vec2::new(1.0, 0.0);
    let options = PathOptionsSettings::default();
    assert!(kept_at_one_pixel_per_point().translate(by, [Point::new(255.5, 10.0)], &options), "a point whose screen position moves one whole pixel");
    let mut rounded = kept_at_one_pixel_per_point();
    assert!(
        rounded.translate(by, [Point::new(255.5, 10.0), Point::new(255.7, 10.0)], &options),
        "a point whose f32 screen position moves 1.0000153 pixels"
    );
    assert_eq!(rounded.moved, [1.0, 0.0], "the kept move");
    let mut off = kept_at_one_pixel_per_point();
    assert!(!off.translate(by, [Point::new(255.5, 10.0), Point::new(255.999_991, 10.0)], &options), "a point whose squares round two pixels on");
    assert_eq!(off.moved, [0.0; 2], "the refused move leaves the mesh where it was");
}

// The halo square under a mark is 8 points wide here (a 5-point anchor and a 1.5-point halo on each
// side), so its edges sit a whole number of points from the center while the 5-point marks' edges sit half a point
// off. At x = 255.49999 the screen position goes from 255.49998 to 256.5: the marks' squares still round one pixel
// on, but the halo's left edge goes from 251.49998 to 252.5 and rounds two pixels on, so the mesh is tessellated again.
#[test]
fn a_whole_pixel_move_keeps_the_mesh_only_when_the_halo_squares_move_by_whole_pixels() {
    let by = Vec2::new(1.0, 0.0);
    let options = PathOptionsSettings::default();
    let mut halo = kept_at_one_pixel_per_point();
    assert!(
        !halo.translate(by, [Point::new(252.0 - f64::from(2.0_f32.powi(-16)), 10.0)], &options),
        "a point whose halo square rounds two pixels on"
    );
    halo = kept_at_one_pixel_per_point();
    halo.key.look.halo_width = 1.5;
    assert!(!halo.translate(by, [Point::new(255.499_99, 10.0)], &options), "a point whose halo square rounds two pixels on");
    assert_eq!(halo.moved, [0.0; 2], "the refused move leaves the mesh where it was");
}

/// A kept mesh of no marks at one physical pixel per point, with the document's coordinates on screen unchanged.
fn kept_at_one_pixel_per_point() -> KeptMesh {
    let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), vec2(1000.0, 1000.0));
    let look = MarkLook {
        line: Color32::BLACK,
        fill: Color32::WHITE,
        edge: Color32::BLACK,
        halo: Color32::WHITE,
        halo_width: 1.0,
        anchor: 5.0,
        large: 7.0,
        thin: 1.0,
        medium: 2.0,
        thick: 3.0,
        reach: 20.0,
    };
    KeptMesh {
        key: MeshKey {
            marks: 0,
            view: CanvasView::new(screen, Point::new(500.0, 500.0), 1.0),
            rect: screen,
            clip: screen,
            pixels_per_point: 1.0,
            options: egui::epaint::TessellationOptions::default(),
            look,
            joins: Joins::of(1.0, &egui::epaint::TessellationOptions::default(), 1.0),
        },
        mesh: Arc::new(egui::Mesh::default()),
        moved: [0.0; 2],
    }
}

// A point whose `f32` screen position moves by exactly one pixel can still put a square's edge on other pixels: an
// anchor at x = 252.99998 moves to 253.99998, but its 5 pt square's right edge goes from 255.49998 to 256.5, which
// round to 255 and 257, so the moved mesh's edge at 256 is not the one a new tessellation draws. A 6 pt square there
// has edges that round one pixel on while its `f32` width grows from 6 to 6.0000153, which moves the mesh unless the
// width crosses the tessellator's threshold for drawing the square's edge as a fill of the whole square.
#[test]
fn a_whole_pixel_move_keeps_the_mesh_only_when_every_square_edge_rounds_by_those_pixels() {
    let by = Vec2::new(1.0, 0.0);
    let options = PathOptionsSettings::default();
    // The `f32` just under 253: 252.99998474121094.
    let center = f64::from(253.0_f32 - 2.0_f32.powi(-16));
    let mut kept = kept_at_one_pixel_per_point();
    assert!(!kept.translate(by, [Point::new(center, 10.0)], &options), "a right edge that rounds two pixels on");
    assert_eq!(kept.moved, [0.0; 2], "the refused move leaves the mesh where it was");
    assert!(kept_at_one_pixel_per_point().translate(by, [Point::new(252.5, 10.0)], &options), "edges on whole pixels");
    // Near the origin a move is whole within the rounding noise: an anchor at x = 2.9999998 (the `f32` just under 3)
    // moved to 4 keeps its square's width, but the left edge goes from 0.4999998 to 1.5, which round to 0 and 2.
    let near = f64::from(3.0_f32 - 2.0_f32.powi(-22));
    let step = Vec2::new(4.0 - near, 0.0);
    assert!(!kept_at_one_pixel_per_point().translate(step, [Point::new(near, 10.0)], &options), "a left edge that rounds two pixels on");
    // Anchors and handle ends 6 pt across.
    let mut six = kept_at_one_pixel_per_point();
    six.key.look.anchor = 6.0;
    assert!(six.translate(by, [Point::new(center, 10.0)], &options), "a square whose width changes by its rounding");
    // The 8 pt halo around a 6 pt square can cross a rounding boundary the mark does not.
    let mut six = kept_at_one_pixel_per_point();
    six.key.look.anchor = 6.0;
    let over = 251.5 - f64::from(2.0_f32.powi(-16));
    assert!(!six.translate(by, [Point::new(over, 10.0)], &options), "a halo square whose edge does not round one pixel on");
    assert_eq!(six.moved, [0.0; 2], "the refused move leaves the mesh where it was");
    // With a 1.5 pt ring on each side, their halo squares are 9 pt across: the 6 pt square plus the ring. An anchor at
    // x = 3.0000002 (the `f32` just over 3) moves to 4 in `f32`; the 6 pt squares' edges round one pixel on, but the halo
    // square's left edge goes from -1.4999998 to -0.5, which round to -1 and -1.
    let over = f64::from(3.0_f32 + 2.0_f32.powi(-22));
    let mut six = kept_at_one_pixel_per_point();
    six.key.look.anchor = 6.0;
    six.key.look.halo_width = 1.5;
    assert!(!six.translate(by, [Point::new(over, 10.0)], &options), "a halo square whose edge does not round one pixel on");
    assert_eq!(six.moved, [0.0; 2], "the refused move leaves the mesh where it was");
    // A 7 pt square at x = 253.6493 is 6.9999847 wide in `f32`, and 7 wide two pixels to the left. An edge 3.249995 pt
    // wide covers a square up to 2 × 3.249995 + 0.5 × 1 = 6.99999 pt across, so the moved square is drawn another way.
    let at = Point::new(f64::from(253.649_3_f32), 10.0);
    let mut covered = kept_at_one_pixel_per_point();
    covered.key.look.anchor = 7.0;
    assert!(covered.translate(Vec2::new(-2.0, 0.0), [at], &options), "a 7 pt square with a thin edge");
    let mut covered = kept_at_one_pixel_per_point();
    covered.key.look.anchor = 7.0;
    covered.key.look.thin = 3.249_995;
    assert!(!covered.translate(Vec2::new(-2.0, 0.0), [at], &options), "a square whose edge stops covering it");
}

// The tessellator draws a filled square no wider than twice its feathering as a line and rounds it another way, so a
// square that small is tessellated again after any move.
#[test]
#[allow(clippy::field_reassign_with_default)] // `PathOptionsSettings` is non-exhaustive: no struct literal outside its crate
fn a_move_tessellates_the_marks_again_when_a_square_is_drawn_as_a_line() {
    let by = Vec2::new(1.0, 0.0);
    let mut options = PathOptionsSettings::default();
    options.anchor_size = Some(2.0);
    assert!(!kept_at_one_pixel_per_point().translate(by, [Point::new(252.5, 10.0)], &options), "a 2 pt anchor at 1 pixel per point");
    // The `f32` just over 2 passes the check on the side, but the square built at x = 252.5 spans 251.5 to 253.5 in
    // `f32`, 2 pixels wide, so the tessellator draws it as a line.
    options.anchor_size = Some(f32::from_bits(2.0_f32.to_bits() + 1));
    assert!(!kept_at_one_pixel_per_point().translate(by, [Point::new(252.5, 10.0)], &options), "a square built 2 pixels wide");
    options.anchor_size = Some(3.0);
    assert!(kept_at_one_pixel_per_point().translate(by, [Point::new(252.5, 10.0)], &options), "a 3 pt anchor");
}
