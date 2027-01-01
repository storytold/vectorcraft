//! View › Show Object Centers: which objects' centers the canvas marks, and how big the marks are.

use std::collections::BTreeSet;

use egui::Rect;

use super::*;

/// The squares in the first layer's color that the canvas paints: the center of each in whole document points, and
/// the side of the marks on the screen.
fn marks_shown(app: &mut VectorcraftApp, ctx: &egui::Context) -> (BTreeSet<(i64, i64)>, Option<f32>) {
    let color = {
        let doc = &app.session.active().unwrap().doc;
        let [r, g, b] = doc.layer_color(doc.layers[0].id);
        Color32::from_rgb(r, g, b)
    };
    canvas_frame(app, ctx, vec![]);
    let out = canvas_frame(app, ctx, vec![]);
    let view = app.canvas_view().unwrap();
    let squares: Vec<Rect> = crate::tests::labels::flat_painted_shapes(&out.shapes)
        .into_iter()
        .filter_map(|shape| match shape {
            Shape::Rect(square) if square.fill == color && (square.rect.width() - square.rect.height()).abs() < 0.01 => Some(square.rect),
            _ => None,
        })
        .collect();
    let at = |square: &Rect| {
        let at = view.to_doc(square.center());
        (at.x.round() as i64, at.y.round() as i64)
    };
    (squares.iter().map(at).collect(), squares.first().map(Rect::width))
}

fn centers_shown(app: &mut VectorcraftApp, ctx: &egui::Context) -> BTreeSet<(i64, i64)> {
    marks_shown(app, ctx).0
}

fn rectangle(app: &mut VectorcraftApp, x: i32, y: i32, side: i32) -> NodeId {
    id_of(&app.run("shape.rectangle", json!({"x": x, "y": y, "width": side, "height": side})).unwrap())
}

fn trace_art(view: &str) -> (VectorcraftApp, NodeId, NodeId) {
    use std::sync::Arc;

    use vectorcraft_doc::{ImageObject, Node, NodeKind};

    let mut app = blank();
    app.ui.task_bar = false;
    let source_side = rectangle(&mut app, 55, 20, 20);
    let result_side = rectangle(&mut app, 80, 20, 20);
    let beyond_image = rectangle(&mut app, 20, 80, 20);
    let group = id_of(&app.run("object.group", json!({"ids": [source_side.0, result_side.0, beyond_image.0]})).unwrap());
    app.run("select.none", json!({})).unwrap();
    let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
    let mut source = Node::new(
        doc.alloc_id(),
        NodeKind::Image(Box::new(ImageObject {
            key: "synthetic".into(),
            width: 120,
            height: 60,
            xf: craft_geom::Affine::translate((10.0, 0.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    source.visible = false;
    doc.insert(Some(group), 0, source).unwrap();
    doc.node_mut(group).unwrap().extras_mut().trace = Some(Box::new(json!({"view": view, "split": 0.5})));
    app.ui.view.object_centers = true;
    (app, source_side, result_side)
}

#[test]
fn trace_split_marks_centers_where_the_result_is_drawn() {
    let (mut app, source_side, result_side) = trace_art("split");
    let ctx = crate::testing::ui_context();
    assert_eq!(centers_shown(&mut app, &ctx), BTreeSet::from([(30, 90), (90, 30)]));
    for (id, expected) in [(source_side, BTreeSet::new()), (result_side, BTreeSet::from([(90, 30)]))] {
        app.run("object.isolate", json!({"id": id.0})).unwrap();
        app.run("select.none", json!({})).unwrap();
        assert_eq!(centers_shown(&mut app, &ctx), expected);
    }
}

#[test]
fn trace_center_marks_follow_layer_outline_overrides() {
    let (mut app, _, _) = trace_art("sourceImage");
    let ctx = crate::testing::ui_context();
    let layer = app.session.active().unwrap().doc.layers[0].id;
    let all = BTreeSet::from([(30, 90), (65, 30), (90, 30)]);
    assert!(centers_shown(&mut app, &ctx).is_empty(), "Preview draws the source image alone");
    app.run("layer.setProps", json!({"id": layer.0, "preview": false})).unwrap();
    assert_eq!(centers_shown(&mut app, &ctx), all, "Preview off draws the layer in Outline");

    app.run("layer.setProps", json!({"id": layer.0, "preview": true})).unwrap();
    app.run("view.outline", json!({})).unwrap();
    assert_eq!(centers_shown(&mut app, &ctx), all, "Outline draws the traced shapes");
    app.run("layer.setProps", json!({"id": layer.0, "template": true})).unwrap();
    assert!(centers_shown(&mut app, &ctx).is_empty(), "a visible template layer draws in Preview");
}

/// [`trace_art`] with Show Center on for its hidden source image, whose center is (70, 30), and the traced group.
fn trace_art_with_source_center(view: &str) -> (VectorcraftApp, NodeId) {
    let (mut app, source_side, _) = trace_art(view);
    let doc = std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
    let group = doc.parent_of(source_side).unwrap();
    let source = doc.node(group).unwrap().children().unwrap()[0].id;
    let attrs = vectorcraft_doc::ObjectAttributes { show_center: Some(true), ..Default::default() };
    doc.node_mut(source).unwrap().extras_mut().attrs = Some(Box::new(attrs));
    (app, group)
}

/// Source Image view marks the source alone. Split view marks it when its center is on the source's side.
#[test]
fn the_center_of_a_hidden_trace_source_is_marked_in_the_views_that_draw_it() {
    let ctx = crate::testing::ui_context();
    for (view, split, expected) in [
        ("sourceImage", 0.5, BTreeSet::from([(70, 30)])),
        ("split", 0.75, BTreeSet::from([(30, 90), (70, 30)])),
        ("split", 0.25, BTreeSet::from([(30, 90), (65, 30), (90, 30)])),
        ("split", 0.0, BTreeSet::from([(30, 90), (65, 30), (90, 30)])),
        ("tracingResult", 0.5, BTreeSet::from([(30, 90), (65, 30), (90, 30)])),
    ] {
        let (mut app, group) = trace_art_with_source_center(view);
        let doc = std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
        doc.node_mut(group).unwrap().extras_mut().trace = Some(Box::new(json!({"view": view, "split": split})));
        assert_eq!(centers_shown(&mut app, &ctx), expected, "{view} at {split}");
    }
}

/// Outline draws the traced shapes in place of the source image, for the whole window or for one layer.
#[test]
fn the_center_of_a_hidden_trace_source_is_not_marked_in_outline() {
    let (mut app, _) = trace_art_with_source_center("outlinesWithSourceImage");
    let ctx = crate::testing::ui_context();
    let layer = app.session.active().unwrap().doc.layers[0].id;
    let shapes = BTreeSet::from([(30, 90), (65, 30), (90, 30)]);
    let with_source = BTreeSet::from([(30, 90), (65, 30), (70, 30), (90, 30)]);
    assert_eq!(centers_shown(&mut app, &ctx), with_source, "Preview draws the image under the outlines");
    app.run("layer.setProps", json!({"id": layer.0, "preview": false})).unwrap();
    assert_eq!(centers_shown(&mut app, &ctx), shapes, "the layer draws in Outline");
    app.run("layer.setProps", json!({"id": layer.0, "preview": true})).unwrap();
    app.run("view.outline", json!({})).unwrap();
    assert_eq!(centers_shown(&mut app, &ctx), shapes, "the window draws in Outline");
}

/// An Image Trace object among the shapes of another one that shows their outlines alone draws in Outline too.
#[test]
fn a_trace_inside_an_outline_view_marks_its_traced_shapes() {
    let (mut app, group) = trace_art_with_source_center("sourceImage");
    let ctx = crate::testing::ui_context();
    let outer = id_of(&app.run("object.group", json!({"ids": [group.0]})).unwrap());
    app.run("select.none", json!({})).unwrap();
    let doc = std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
    let mut source = (*doc.node(group).unwrap().children().unwrap()[0]).clone();
    source.id = doc.alloc_id();
    source.extras_mut().attrs = None;
    doc.insert(Some(outer), 0, source).unwrap();
    assert_eq!(centers_shown(&mut app, &ctx), BTreeSet::from([(70, 30)]), "the inner view shows its source image");
    let doc = std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
    doc.node_mut(outer).unwrap().extras_mut().trace = Some(Box::new(json!({"view": "outlines"})));
    assert_eq!(centers_shown(&mut app, &ctx), BTreeSet::from([(30, 90), (65, 30), (90, 30)]), "the outer view draws outlines");

    let doc = std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
    doc.node_mut(outer).unwrap().extras_mut().trace = Some(Box::new(json!({"view": "tracingResultWithOutlines"})));
    let both = BTreeSet::from([(30, 90), (65, 30), (70, 30), (90, 30)]);
    assert_eq!(centers_shown(&mut app, &ctx), both, "the outer view draws the result and the outlines over it");
}

/// A rectangle around (30, 30), an ellipse around (100, 100) with Show Center off, a plain path around (220, 30) with
/// Show Center on and a clipping group of rectangles around (320, 30) and (340, 60). Nothing is selected.
fn mixed_art() -> (VectorcraftApp, NodeId) {
    let mut app = blank();
    app.ui.task_bar = false;
    let first = rectangle(&mut app, 20, 20, 20);
    let opted_out = id_of(&app.run("shape.ellipse", json!({"x": 80, "y": 80, "width": 40, "height": 40})).unwrap());
    let opted_in = id_of(&app.run("path.create", json!({"d": "M200 10 L240 10 L240 50 L200 50 Z"})).unwrap());
    app.run("attributes.set", json!({"ids": [opted_out.0], "showCenter": false})).unwrap();
    app.run("attributes.set", json!({"ids": [opted_in.0], "showCenter": true})).unwrap();
    let clipped = rectangle(&mut app, 310, 30, 60);
    let clip = rectangle(&mut app, 300, 10, 40);
    app.run("select.set", json!({"ids": [clip.0, clipped.0]})).unwrap();
    app.run("object.clippingMask.make", json!({})).unwrap();
    app.run("select.none", json!({})).unwrap();
    (app, first)
}

#[test]
fn the_view_option_marks_the_centers_of_deselected_objects() {
    let (mut app, first) = mixed_art();
    let ctx = crate::testing::ui_context();
    assert_eq!(centers_shown(&mut app, &ctx), BTreeSet::new(), "off at first");
    let refused = app.run_as_request("view.objectCenters", json!({"on": true}));
    assert_eq!(refused, Err("unknown parameter `on`; the command takes no parameters".to_string()));
    assert!(!app.ui.view.object_centers, "a refused call leaves it off");
    let steps = app.session.active().unwrap().history.undo.len();
    assert_eq!(app.run("view.objectCenters", json!({})).unwrap(), json!(true));
    assert_eq!(app.session.active().unwrap().history.undo.len(), steps, "no undo step");
    let all = BTreeSet::from([(30, 30), (220, 30), (320, 30), (340, 60)]);
    assert_eq!(centers_shown(&mut app, &ctx), all);
    app.run("select.all", json!({})).unwrap();
    assert!(centers_shown(&mut app, &ctx).is_superset(&all), "a selection leaves the marks");
    app.run("select.none", json!({})).unwrap();

    app.run("object.move", json!({"ids": [first.0], "dx": 25, "dy": 5})).unwrap();
    let moved = BTreeSet::from([(55, 35), (220, 30), (320, 30), (340, 60)]);
    assert_eq!(centers_shown(&mut app, &ctx), moved, "the mark goes with an object moved while nothing is selected");
    app.run("edit.undo", json!({})).unwrap();
    app.run("select.none", json!({})).unwrap();
    assert_eq!(centers_shown(&mut app, &ctx), all, "after an undo");

    app.run("select.set", json!({"ids": [first.0]})).unwrap();
    centers_shown(&mut app, &ctx);
    app.run("object.move", json!({"dx": 25, "dy": 5})).unwrap();
    assert!(!centers_shown(&mut app, &ctx).contains(&(30, 30)), "no mark stays where a selected object was");
    app.run("select.none", json!({})).unwrap();
    assert_eq!(centers_shown(&mut app, &ctx), moved, "after a move of the selection");

    app.run("view.presentation", json!({})).unwrap();
    assert_eq!(centers_shown(&mut app, &ctx), BTreeSet::new(), "Presentation Mode");
    app.run("view.presentation", json!({})).unwrap();
    app.ui.view.edges = false;
    assert_eq!(centers_shown(&mut app, &ctx), BTreeSet::new(), "Hide Edges");
    app.ui.view.edges = true;
    assert_eq!(app.run("view.objectCenters", json!({})).unwrap(), json!(false));
    assert_eq!(centers_shown(&mut app, &ctx), BTreeSet::new(), "off again");
}

/// The marks grow from 5 to 9 points with Selection & Anchor Display › Size, and not with the zoom.
#[test]
fn object_center_marks_have_the_anchor_size_at_every_zoom() {
    let (mut app, _) = mixed_art();
    app.ui.view.object_centers = true;
    let ctx = crate::testing::ui_context();
    let side = |app: &mut VectorcraftApp| marks_shown(app, &ctx).1.expect("a mark");
    let at_default = side(&mut app);
    app.session.prefs.anchor_size = 7;
    let largest = side(&mut app);
    assert!((largest - at_default - 4.0).abs() < 0.01, "{at_default} and {largest}");
    app.view_mut().unwrap().zoom *= 1.5;
    assert!((side(&mut app) - largest).abs() < 0.01, "the zoom leaves the size");
}

/// Hide Guides takes the mark of a path made into a guide away and Show Guides brings it back, with no edit between.
#[test]
fn hidden_guides_have_no_center_marks() {
    let mut app = blank();
    app.ui.task_bar = false;
    let ctx = crate::testing::ui_context();
    rectangle(&mut app, 20, 20, 20);
    let guide = rectangle(&mut app, 100, 20, 20);
    app.run("select.none", json!({})).unwrap();
    let st = app.session.active_mut().unwrap();
    let vectorcraft_doc::NodeKind::Path { guide: is_guide, .. } = &mut std::sync::Arc::make_mut(&mut st.doc).node_mut(guide).unwrap().kind else {
        panic!("a rectangle is a path")
    };
    *is_guide = true;
    app.ui.view.object_centers = true;
    let both = BTreeSet::from([(30, 30), (110, 30)]);
    assert_eq!(centers_shown(&mut app, &ctx), both);
    app.ui.view.guides = false;
    assert_eq!(centers_shown(&mut app, &ctx), BTreeSet::from([(30, 30)]), "Hide Guides");
    app.ui.view.guides = true;
    assert_eq!(centers_shown(&mut app, &ctx), both, "Show Guides");
}

/// The number of centers that the canvas gives a screen reader.
fn centers_told(app: &mut VectorcraftApp, ctx: &egui::Context) -> Option<String> {
    canvas_frame(app, ctx, vec![]);
    let nodes = canvas_frame(app, ctx, vec![]).platform_output.accesskit_update.expect("the canvas publishes accessibility nodes").nodes;
    nodes.iter().find(|(_, node)| node.label() == Some("Object Centers")).map(|(_, node)| {
        assert!(node.is_read_only());
        node.value().unwrap().to_string()
    })
}

/// A screen reader finds how many centers the canvas marks.
#[test]
fn canvas_accessibility_gives_the_number_of_object_centers() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let (mut app, _) = mixed_art();
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    assert_eq!(centers_told(&mut app, &ctx), None, "off at first");
    app.ui.view.object_centers = true;
    assert_eq!(centers_told(&mut app, &ctx).as_deref(), Some("4"));
}

/// Two objects around one center are two centers, also in an isolated group.
#[test]
fn objects_with_one_center_count_each() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = blank();
    app.ui.task_bar = false;
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let (a, b) = (rectangle(&mut app, 100, 20, 40), rectangle(&mut app, 110, 30, 20));
    let group = id_of(&app.run("object.group", json!({"ids": [a.0, b.0]})).unwrap());
    app.run("select.none", json!({})).unwrap();
    app.ui.view.object_centers = true;
    assert_eq!(centers_told(&mut app, &ctx).as_deref(), Some("2"));
    app.run("object.isolate", json!({"id": group.0})).unwrap();
    app.run("select.none", json!({})).unwrap();
    assert_eq!(centers_told(&mut app, &ctx).as_deref(), Some("2"));
}

#[test]
fn isolation_marks_only_the_centers_in_the_isolated_group() {
    let mut app = blank();
    app.ui.task_bar = false;
    let ctx = crate::testing::ui_context();
    rectangle(&mut app, 20, 20, 20);
    let (a, b) = (rectangle(&mut app, 100, 20, 20), rectangle(&mut app, 140, 20, 20));
    let group = id_of(&app.run("object.group", json!({"ids": [a.0, b.0]})).unwrap());
    app.run("select.none", json!({})).unwrap();
    app.ui.view.object_centers = true;
    let all = BTreeSet::from([(30, 30), (110, 30), (150, 30)]);
    assert_eq!(centers_shown(&mut app, &ctx), all);
    app.run("object.isolate", json!({"id": group.0})).unwrap();
    app.run("select.none", json!({})).unwrap();
    assert_eq!(centers_shown(&mut app, &ctx), BTreeSet::from([(110, 30), (150, 30)]));
    app.run("object.exitIsolation", json!({"all": true})).unwrap();
    app.run("select.none", json!({})).unwrap();
    assert_eq!(centers_shown(&mut app, &ctx), all);
}

#[test]
fn trim_view_marks_only_the_centers_on_an_artboard() {
    let mut app = blank();
    app.ui.task_bar = false;
    let ctx = crate::testing::ui_context();
    rectangle(&mut app, 100, 100, 20);
    let outside = rectangle(&mut app, -30, 100, 20);
    app.run("select.none", json!({})).unwrap();
    app.ui.view.object_centers = true;
    // The first frames fit the artboard to the window; at 100% the art beside it is in view too.
    centers_shown(&mut app, &ctx);
    app.view_mut().unwrap().zoom = 1.0;
    assert_eq!(centers_shown(&mut app, &ctx), BTreeSet::from([(-20, 110), (110, 110)]));
    app.ui.view.trim_view = true;
    assert_eq!(centers_shown(&mut app, &ctx), BTreeSet::from([(110, 110)]));
    app.run("select.set", json!({"ids": [outside.0]})).unwrap();
    assert!(centers_shown(&mut app, &ctx).contains(&(-20, 110)), "the selected object keeps its center mark");
}

#[test]
fn trim_view_keeps_all_center_marks_when_there_are_no_artboards() {
    let (mut app, _) = mixed_art();
    let ctx = crate::testing::ui_context();
    app.ui.view.object_centers = true;
    let all = BTreeSet::from([(30, 30), (220, 30), (320, 30), (340, 60)]);
    assert_eq!(centers_shown(&mut app, &ctx), all);
    // The Delete Artboard command requires at least one artboard to remain.
    std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc).artboards.clear();
    assert_eq!(centers_shown(&mut app, &ctx), all);
    app.ui.view.trim_view = true;
    assert_eq!(centers_shown(&mut app, &ctx), all);
}
