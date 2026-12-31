//! View › Show Object Centers: which centers [`object_centers`] finds, where, and which of them are painted. The
//! canvas test crate has the tests of the marks on the canvas.

use super::*;

fn rectangle(app: &mut VectorcraftApp, x: i32, y: i32, side: i32) -> NodeId {
    id_of(&app.run("shape.rectangle", json!({"x": x, "y": y, "width": side, "height": side})).unwrap())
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
fn pattern_editing_marks_only_the_centers_in_the_tile() {
    let mut app = blank();
    app.ui.task_bar = false;
    let page = rectangle(&mut app, 20, 20, 20);
    let (a, b) = (rectangle(&mut app, 100, 20, 20), rectangle(&mut app, 140, 20, 20));
    app.run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    app.run("object.pattern.make", json!({"name": "Dots", "edit": false})).unwrap();
    app.run("object.pattern.edit", json!({"name": "Dots"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.ui.view.object_centers = true;
    let ctx = crate::testing::ui_context();
    canvas_frame(&mut app, &ctx, vec![]);
    let out = canvas_frame(&mut app, &ctx, vec![]);
    let doc = &app.session.active().unwrap().doc;
    let layer = doc.pattern_edit.as_ref().unwrap().layer;
    let tile = object_centers(doc, Some(layer), ViewHides::default());
    assert_eq!(tile.len(), 2, "the tile's two rectangles");
    let (tile_color, page_color) = (c32(doc.layer_color(layer)), c32(doc.layer_color(page)));
    assert_ne!(tile_color, page_color);
    let view = app.canvas_view().unwrap();
    let painted = crate::tests::labels::flat_painted_shapes(&out.shapes);
    let marks = |color: Color32, at: Point| {
        let at = view.to_screen(at);
        painted.iter().filter(|shape| matches!(shape, Shape::Rect(mark) if mark.fill == color && mark.rect.center().distance(at) < 0.01)).count()
    };
    assert_eq!(tile.iter().map(|(at, _)| marks(tile_color, *at)).collect::<Vec<_>>(), [1, 1]);
    assert_eq!(marks(page_color, Point::new(30.0, 30.0)), 0, "the page's art is not drawn");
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
