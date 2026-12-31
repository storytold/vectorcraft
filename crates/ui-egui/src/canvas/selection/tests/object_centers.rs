//! View › Show Object Centers: which objects' centers the canvas marks, where, and how big the marks are.

use super::*;

/// The squares in the first layer's color that the canvas paints: the center of each in whole document points, and
/// the side of the marks on the screen.
fn marks_shown(app: &mut VectorcraftApp, ctx: &egui::Context) -> (BTreeSet<(i64, i64)>, Option<f32>) {
    let color = {
        let doc = &app.session.active().unwrap().doc;
        c32(doc.layer_color(doc.layers[0].id))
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
    assert_eq!(app.run("view.objectCenters", json!({"on": true})), Err("view.objectCenters takes no parameters".to_string()));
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

    app.run("view.presentation", json!({})).unwrap();
    assert_eq!(centers_shown(&mut app, &ctx), BTreeSet::new(), "Presentation Mode");
    app.run("view.presentation", json!({})).unwrap();
    app.ui.view.edges = false;
    assert_eq!(centers_shown(&mut app, &ctx), BTreeSet::new(), "Hide Edges");
    app.ui.view.edges = true;
    assert_eq!(app.run("view.objectCenters", json!({})).unwrap(), json!(false));
    assert_eq!(centers_shown(&mut app, &ctx), BTreeSet::new(), "off again");
}

/// The marks grow with Selection & Anchor Display › Size as the center of a selected object does, and not with the zoom.
#[test]
fn object_center_marks_have_the_anchor_size_at_every_zoom() {
    let (mut app, first) = mixed_art();
    app.ui.view.object_centers = true;
    let ctx = crate::testing::ui_context();
    let side = |app: &mut VectorcraftApp| marks_shown(app, &ctx).1.expect("a mark");
    let at_default = side(&mut app);
    app.session.prefs.anchor_size = 7;
    let largest = side(&mut app);
    assert!((largest - at_default - grow(&app.session.prefs)).abs() < 0.01, "{at_default} and {largest}");
    app.view_mut().unwrap().zoom *= 1.5;
    assert!((side(&mut app) - largest).abs() < 0.01, "the zoom leaves the size");
    app.ui.view.object_centers = false;
    app.run("select.set", json!({"ids": [first.0]})).unwrap();
    assert_eq!(dots(&app, app.session.active().unwrap()).grow, grow(&app.session.prefs), "a selected object's mark grows as much");
}

#[test]
fn hidden_art_and_the_content_of_envelopes_and_repeats_have_no_center_marks() {
    let mut app = blank();
    let hides = ViewHides::default();
    rectangle(&mut app, 0, 0, 20);
    let hidden_layer = app.session.active().unwrap().doc.layers[0].id;
    let template = id_of(&app.run("layer.new", json!({"name": "Template"})).unwrap());
    rectangle(&mut app, 40, 0, 20);
    app.run("layer.new", json!({"name": "Art"})).unwrap();
    let locked = rectangle(&mut app, 80, 0, 20);
    let hidden = rectangle(&mut app, 120, 0, 20);
    let warped = rectangle(&mut app, 160, 0, 20);
    app.run("select.set", json!({"ids": [warped.0]})).unwrap();
    app.run("object.envelope.makeWithWarp", json!({"style": "arc", "bend": 20})).unwrap();
    let repeated = rectangle(&mut app, 200, 0, 20);
    app.run("select.set", json!({"ids": [repeated.0]})).unwrap();
    app.run("object.repeat.radial", json!({})).unwrap();
    app.run("object.setProps", json!({"ids": [locked.0], "locked": true})).unwrap();
    app.run("object.setProps", json!({"ids": [hidden.0], "visible": false})).unwrap();
    app.run("layer.setProps", json!({"id": hidden_layer.0, "visible": false})).unwrap();
    app.run("layer.setProps", json!({"id": template.0, "template": true})).unwrap();
    let doc = &app.session.active().unwrap().doc;
    let at = |hides| object_centers(doc, None, hides).into_iter().map(|(at, _)| at).collect::<Vec<_>>();
    assert_eq!(at(hides), [Point::new(50.0, 10.0), Point::new(90.0, 10.0)], "the template's and the locked one's");
    assert_eq!(at(ViewHides { templates: true, ..hides }), [Point::new(90.0, 10.0)], "Hide Template");
    let color = c32(doc.layer_color(locked));
    assert_eq!(object_centers(doc, Some(locked), hides), [(Point::new(90.0, 10.0), color)], "the color of its own layer");
    assert_eq!(object_centers(doc, None, hides)[1].1, color);
    let art_layer = doc.parent_of(locked).unwrap();
    app.run("layer.setProps", json!({"id": art_layer.0, "visible": false})).unwrap();
    let doc = &app.session.active().unwrap().doc;
    assert_eq!(object_centers(doc, Some(locked), hides), [], "isolated on a layer that was hidden");
}

/// The shapes of an Image Trace object have marks in the views that draw them.
#[test]
fn a_traces_shapes_have_no_center_marks_while_only_the_source_image_shows() {
    let mut app = blank();
    let (a, b) = (rectangle(&mut app, 0, 0, 20), rectangle(&mut app, 40, 0, 20));
    let group = id_of(&app.run("object.group", json!({"ids": [a.0, b.0]})).unwrap());
    let mut count = |view: &str| {
        let st = app.session.active_mut().unwrap();
        Arc::make_mut(&mut st.doc).node_mut(group).unwrap().extras_mut().trace = Some(Box::new(json!({"view": view})));
        object_centers(&st.doc, None, ViewHides::default()).len()
    };
    assert_eq!(count("outlines"), 2);
    assert_eq!(count("sourceImage"), 0);
}

/// A screen reader finds how many centers the canvas marks.
#[test]
fn canvas_accessibility_gives_the_number_of_object_centers() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let (mut app, _) = mixed_art();
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let count = |app: &mut VectorcraftApp| {
        canvas_frame(app, &ctx, vec![]);
        let nodes = canvas_frame(app, &ctx, vec![]).platform_output.accesskit_update.expect("the canvas publishes accessibility nodes").nodes;
        nodes.iter().find(|(_, node)| node.label() == Some("Object Centers")).map(|(_, node)| {
            assert!(node.is_read_only());
            node.value().unwrap().to_string()
        })
    };
    assert_eq!(count(&mut app), None, "off at first");
    app.ui.view.object_centers = true;
    assert_eq!(count(&mut app).as_deref(), Some("4"));
}

/// The center of an object in the turned key of a blend is marked where the blend draws the object, which is where a
/// selected one has its mark.
#[test]
fn a_center_in_a_turned_blend_key_is_marked_where_it_is_drawn() {
    let (mut app, _) = canvas_app();
    let bar = id_of(&app.run("shape.rectangle", json!({"x": 220, "y": 240, "width": 60, "height": 8})).unwrap());
    let other = id_of(&app.run("shape.rectangle", json!({"x": 220, "y": 252, "width": 60, "height": 8})).unwrap());
    let key = id_of(&app.run("object.group", json!({"ids": [bar.0, other.0]})).unwrap());
    turning_blend(&mut app, key);
    app.run("select.set", json!({"ids": [bar.0]})).unwrap();
    let st = app.session.active().unwrap();
    let selected = dots(&app, st).centers[0].0;
    let stored = st.doc.node(bar).unwrap().center_point_with(&st.doc.symbol_boxes()).unwrap();
    assert!(selected.distance(stored) > 1.0, "the blend moves the center");
    let centers = object_centers(&st.doc, None, ViewHides::default());
    let near = |to: Point| centers.iter().filter(|(at, _)| at.distance(to) < 1e-6).count();
    assert_eq!((near(selected), near(stored)), (1, 0), "{centers:?}");
}

#[test]
fn isolation_and_pattern_editing_mark_only_the_edited_art() {
    let mut app = blank();
    app.ui.task_bar = false;
    let ctx = crate::testing::ui_context();
    rectangle(&mut app, 20, 20, 20);
    let (a, b) = (rectangle(&mut app, 100, 20, 20), rectangle(&mut app, 140, 20, 20));
    let group = id_of(&app.run("object.group", json!({"ids": [a.0, b.0]})).unwrap());
    app.run("select.none", json!({})).unwrap();
    app.ui.view.object_centers = true;
    assert_eq!(centers_shown(&mut app, &ctx), BTreeSet::from([(30, 30), (110, 30), (150, 30)]));
    app.run("object.isolate", json!({"id": group.0})).unwrap();
    app.run("select.none", json!({})).unwrap();
    assert_eq!(centers_shown(&mut app, &ctx), BTreeSet::from([(110, 30), (150, 30)]), "in isolation");
    app.run("object.exitIsolation", json!({"all": true})).unwrap();

    app.run("select.set", json!({"ids": [group.0]})).unwrap();
    app.run("object.pattern.make", json!({"name": "Dots", "edit": false})).unwrap();
    app.run("object.pattern.edit", json!({"name": "Dots"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let doc = &app.session.active().unwrap().doc;
    let layer = doc.pattern_edit.as_ref().unwrap().layer;
    let tile = object_centers(doc, Some(layer), ViewHides::default());
    assert_eq!(tile.len(), 2, "the tile's two rectangles");
    assert_eq!(object_centers(doc, None, ViewHides::default()).len(), 5, "and the page's three, which the mode does not draw");
    let color = c32(doc.layer_color(layer));
    assert_ne!(color, c32(doc.layer_color(group)), "the page's layer has another color");
    assert_eq!(centers_shown(&mut app, &ctx), BTreeSet::new(), "the page's art has no marks");
    canvas_frame(&mut app, &ctx, vec![]);
    let out = canvas_frame(&mut app, &ctx, vec![]);
    let view = app.canvas_view().unwrap();
    let painted = crate::tests::labels::flat_painted_shapes(&out.shapes);
    let marked = |at: Point| {
        painted.iter().any(|shape| matches!(shape, Shape::Rect(mark) if mark.fill == color && mark.rect.center().distance(view.to_screen(at)) < 0.01))
    };
    assert_eq!(tile.iter().filter(|(at, _)| marked(*at)).count(), 2);
}

#[test]
fn trim_view_marks_only_the_centers_on_an_artboard() {
    let mut app = blank();
    app.ui.task_bar = false;
    let ctx = crate::testing::ui_context();
    rectangle(&mut app, 100, 100, 20);
    rectangle(&mut app, -30, 100, 20);
    app.run("select.none", json!({})).unwrap();
    app.ui.view.object_centers = true;
    // The first frames fit the artboard to the window; at 100% the art beside it is in view too.
    centers_shown(&mut app, &ctx);
    app.view_mut().unwrap().zoom = 1.0;
    assert_eq!(centers_shown(&mut app, &ctx), BTreeSet::from([(-20, 110), (110, 110)]));
    app.ui.view.trim_view = true;
    assert_eq!(centers_shown(&mut app, &ctx), BTreeSet::from([(110, 110)]));
}

/// A large document paints the marks in view alone, and of a crowd of them no more than cover the canvas, the same ones
/// while the view pans.
#[test]
fn a_large_document_paints_no_more_center_marks_than_the_canvas_holds() {
    let rect = Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 300.0));
    let centers: Vec<(Point, Color32)> = (0..200_000).map(|i| (Point::new(f64::from(i % 1000), f64::from(i / 1000)), Color32::RED)).collect();
    let close = CanvasView::new(rect, Point::new(500.0, 100.0), 10.0);
    let shown = centers_in_view(&centers, &close, 5.0);
    assert!(shown.len() < 2_000, "40 by 30 points of the page are in view: {}", shown.len());
    assert!(shown.contains(&(Point::new(500.0, 100.0), Color32::RED)));
    assert!(!shown.contains(&(Point::new(560.0, 100.0), Color32::RED)), "outside the canvas");

    let whole = |x: f64| centers_in_view(&centers, &CanvasView::new(rect, Point::new(x, 100.0), 0.4), 5.0);
    let crowd = whole(500.0);
    assert!(!crowd.is_empty() && crowd.len() < 5_000, "one mark for each 5 points of the canvas: {}", crowd.len());
    let panned = whole(510.0);
    let kept = |(at, _): &&(Point, Color32)| (20.0..980.0).contains(&at.x);
    assert_eq!(crowd.iter().filter(kept).collect::<Vec<_>>(), panned.iter().filter(kept).collect::<Vec<_>>());
}
