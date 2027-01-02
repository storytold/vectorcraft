//! View › Show Object Centers: which centers [`object_centers`] finds, where, and which of them are painted. The
//! canvas test crate has the tests of the marks on the canvas.

use super::super::super::{raster::trace_options, revolve_editing};
use super::*;

fn rectangle(app: &mut VectorcraftApp, x: i32, y: i32, side: i32) -> NodeId {
    id_of(&app.run("shape.rectangle", json!({"x": x, "y": y, "width": side, "height": side})).unwrap())
}

#[test]
fn hidden_art_and_the_content_of_envelopes_and_repeats_have_no_center_marks() {
    let mut app = blank();
    let hides = ViewHides::default();
    let opts = trace_options(false, None);
    rectangle(&mut app, 0, 0, 20);
    let hidden_layer = app.session.active().unwrap().doc.layers[0].id;
    let template = id_of(&app.run("layer.new", json!({"name": "Template"})).unwrap());
    rectangle(&mut app, 40, 0, 20);
    app.run("layer.new", json!({"name": "Art"})).unwrap();
    let locked = rectangle(&mut app, 80, 0, 20);
    let hidden = rectangle(&mut app, 120, 0, 20);
    let warped = rectangle(&mut app, 160, 0, 20);
    app.run("select.set", json!({"ids": [warped.0]})).unwrap();
    let envelope = id_of(&app.run("object.envelope.makeWithWarp", json!({"style": "arc", "bend": 20})).unwrap());
    let repeated = rectangle(&mut app, 200, 0, 20);
    app.run("select.set", json!({"ids": [repeated.0]})).unwrap();
    let repeat = id_of(&app.run("object.repeat.radial", json!({})).unwrap());
    app.run("object.repeat.options", json!({"startAngle": 45, "endAngle": 270})).unwrap();
    app.run("object.setProps", json!({"ids": [locked.0], "locked": true})).unwrap();
    app.run("object.setProps", json!({"ids": [hidden.0], "visible": false})).unwrap();
    app.run("layer.setProps", json!({"id": hidden_layer.0, "visible": false})).unwrap();
    app.run("layer.setProps", json!({"id": template.0, "template": true})).unwrap();
    let doc = &app.session.active().unwrap().doc;
    let at = |hides| object_centers(doc, None, hides, &opts).into_iter().map(|(at, _)| at).collect::<Vec<_>>();
    assert_eq!(at(hides), [Point::new(50.0, 10.0), Point::new(90.0, 10.0)], "the template's and the locked one's");
    assert_eq!(at(ViewHides { templates: true, ..hides }), [Point::new(90.0, 10.0)], "Hide Template");
    for (child, holder) in [(warped, envelope), (repeated, repeat)] {
        assert!(doc.ancestry(child).unwrap().contains(&holder));
        assert!(doc.node(child).unwrap().shows_center());
        assert!(object_centers(doc, Some(child), hides, &opts).is_empty(), "isolating {child:?} leaves its stored center hidden");
    }
    let color = c32(doc.layer_color(locked));
    assert_eq!(object_centers(doc, Some(locked), hides, &opts), [(Point::new(90.0, 10.0), color)], "the color of its own layer");
    assert_eq!(object_centers(doc, None, hides, &opts)[1].1, color);
    let art_layer = doc.parent_of(locked).unwrap();
    app.run("layer.setProps", json!({"id": art_layer.0, "visible": false})).unwrap();
    let doc = &app.session.active().unwrap().doc;
    assert_eq!(object_centers(doc, Some(locked), hides, &opts), [], "isolated on a layer that was hidden");
}

fn painted_center_count(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> Option<usize> {
    canvas_frame(app, ctx, events);
    let nodes = canvas_frame(app, ctx, vec![]).platform_output.accesskit_update.expect("the canvas publishes accessibility nodes").nodes;
    nodes.iter().find(|(_, node)| node.label() == Some("Object Centers")).map(|(_, node)| node.value().unwrap().parse().unwrap())
}

fn trace_scene(view: &str) -> (VectorcraftApp, NodeId) {
    let mut app = blank();
    app.ui.task_bar = false;
    let (a, b) = (rectangle(&mut app, 20, 20, 20), rectangle(&mut app, 80, 20, 20));
    let group = id_of(&app.run("object.group", json!({"ids": [a.0, b.0]})).unwrap());
    app.run("select.none", json!({})).unwrap();
    let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
    let mut source = Node::new(
        doc.alloc_id(),
        NodeKind::Image(Box::new(vectorcraft_doc::ImageObject {
            key: "synthetic".into(),
            width: 120,
            height: 60,
            xf: craft_geom::Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    source.visible = false;
    doc.insert(Some(group), 0, source).unwrap();
    doc.node_mut(group).unwrap().extras_mut().trace = Some(Box::new(json!({"view": view})));

    app.ui.view.object_centers = true;
    (app, group)
}

fn trace_hold_button(pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos: egui::pos2(-10.0, -10.0), button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }
}

#[test]
fn trace_center_marks_follow_the_held_source_and_outline() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let ctx = crate::testing::window_context();
    let (mut app, group) = trace_scene("outlines");
    assert_eq!(painted_center_count(&mut app, &ctx, vec![]), Some(2));
    app.ui.trace_hold_source = Some(Arc::new(vec![group]));
    assert_eq!(painted_center_count(&mut app, &ctx, vec![trace_hold_button(true)]), None);
    assert!(app.ui.trace_hold_source.is_some());
    app.run("view.outline", json!({})).unwrap();
    assert_eq!(painted_center_count(&mut app, &ctx, vec![]), Some(2), "Outline draws the traced shapes during the hold");
    app.run("view.outline", json!({})).unwrap();
    assert_eq!(painted_center_count(&mut app, &ctx, vec![]), None, "Preview still shows only the held source");
    assert_eq!(painted_center_count(&mut app, &ctx, vec![trace_hold_button(false)]), Some(2), "releasing the hold restores the marks");

    let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
    doc.node_mut(group).unwrap().extras_mut().trace = Some(Box::new(json!({"view": "sourceImage"})));
    assert_eq!(painted_center_count(&mut app, &ctx, vec![]), None, "the saved Source view also hides the traced shapes");
    app.run("view.outline", json!({})).unwrap();
    assert_eq!(painted_center_count(&mut app, &ctx, vec![]), Some(2), "Outline overrides the saved Source view");
}

#[test]
fn tiled_windows_keep_the_center_marks_of_their_own_trace_view() {
    let (mut app, group) = trace_scene("sourceImage");
    app.run("window.newWindow", json!({})).unwrap();
    app.run("window.arrange.tile", json!({})).unwrap();
    let live = crate::doc_windows::current(&app).unwrap();
    let pane = [(0, 1), (0, 2)].into_iter().find(|win| *win != live).unwrap();
    crate::doc_windows::view_mut(&mut app, pane).unwrap().outline = true;
    let ctx = crate::testing::ui_context();
    let color = c32(app.session.active().unwrap().doc.layer_color(group));
    let frame = |app: &mut VectorcraftApp, events| {
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, 800.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| app.canvas_area(ui));
        out.textures_delta.clear();
        let painted = crate::tests::labels::flat_painted_shapes(&out.shapes);
        [live, pane].map(|win| {
            let (_, rect) = app.pane_rects().iter().find(|(shown, _)| *shown == win).unwrap();
            painted.iter().filter(|shape| matches!(shape, Shape::Rect(mark) if mark.fill == color && rect.contains(mark.rect.center()))).count()
        })
    };
    let built = || CENTERS_BUILT.with(std::cell::Cell::get);
    let start = built();
    frame(&mut app, vec![]);
    assert!(built() >= start + 2, "each window builds its centers");
    // Font inputs can change while other tests run.
    let (before, after, marks) = (0..100)
        .find_map(|_| {
            let fonts = vectorcraft_text::shared_layout_inputs();
            frame(&mut app, vec![]);
            let before = built();
            let marks = frame(&mut app, vec![]);
            (fonts == vectorcraft_text::shared_layout_inputs()).then(|| (before, built(), marks))
        })
        .expect("two frames with the same font inputs");
    assert_eq!(after, before, "neither window rebuilds on the second frame");
    assert_eq!(marks, [0, 2], "only the pane is in Outline for the saved Source Image view");

    crate::doc_windows::view_mut(&mut app, pane).unwrap().outline = false;
    assert_eq!(frame(&mut app, vec![]), [0, 0], "the pane's own Preview setting hides its marks");
    let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
    doc.node_mut(group).unwrap().extras_mut().trace = Some(Box::new(json!({"view": "outlines"})));
    assert_eq!(frame(&mut app, vec![]), [2, 2], "both windows show marks before the hold");
    app.ui.trace_hold_source = Some(Arc::new(vec![group]));
    frame(&mut app, vec![trace_hold_button(true)]);
    assert!(app.ui.trace_hold_source.is_some());
    assert_eq!(frame(&mut app, vec![]), [0, 2], "the Preview pane ignores the live view's hold");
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
    let centers = object_centers(&st.doc, None, ViewHides::default(), &trace_options(false, None));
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
    let normal = canvas_frame(&mut app, &ctx, vec![]);
    let normal_view = app.canvas_view().unwrap();
    app.session.active_mut().unwrap().isolation = Some(page);
    let page_isolated = canvas_frame(&mut app, &ctx, vec![]);
    let page_isolated_view = app.canvas_view().unwrap();
    let doc = &app.session.active().unwrap().doc;
    let layer = doc.pattern_edit.as_ref().unwrap().layer;
    let tile = object_centers(doc, Some(layer), ViewHides::default(), &trace_options(false, None));
    assert_eq!(tile.len(), 2, "the tile's two rectangles");
    let (tile_color, page_color) = (c32(doc.layer_color(layer)), c32(doc.layer_color(page)));
    assert_ne!(tile_color, page_color);
    let tile_child = doc.node(layer).unwrap().children().unwrap()[0].id;
    let child_center = doc.node(tile_child).unwrap().center_point_with(&doc.symbol_boxes()).unwrap();
    app.run("object.isolate", json!({"id": tile_child.0})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let child_isolated = canvas_frame(&mut app, &ctx, vec![]);
    for (out, view, isolated_center) in
        [(normal, normal_view, None), (page_isolated, page_isolated_view, None), (child_isolated, app.canvas_view().unwrap(), Some(child_center))]
    {
        let painted = crate::tests::labels::flat_painted_shapes(&out.shapes);
        let marks = |color: Color32, at: Point| {
            let at = view.to_screen(at);
            painted.iter().filter(|shape| matches!(shape, Shape::Rect(mark) if mark.fill == color && mark.rect.center().distance(at) < 0.01)).count()
        };
        for (at, _) in &tile {
            assert_eq!(marks(tile_color, *at), usize::from(isolated_center.is_none_or(|center| center == *at)), "tile center at {at:?}");
        }
        assert_eq!(marks(page_color, Point::new(30.0, 30.0)), 0, "the page's art has no mark even when isolated");
    }
}

#[test]
fn trim_center_index_matches_artboard_hits() {
    let mut app = blank();
    for (x, y) in [(350, 250), (640, 60), (20, 410)] {
        app.run("artboard.new", json!({"x": x, "y": y, "width": 150, "height": 100})).unwrap();
    }
    let doc = &app.session.active().unwrap().doc;
    let mut rects: Vec<_> = doc.artboards.iter().map(|board| board.rect).collect();
    let index = CenterArtboards::new(&mut rects).unwrap();
    let probes = [
        Point::new(30.0, 30.0),
        Point::new(380.0, 280.0),
        Point::new(450.0, 320.0),
        Point::new(660.0, 80.0),
        Point::new(30.0, 440.0),
        Point::new(500.0, 350.0),
        Point::new(500.0 + 0.5e-6, 350.0),
        Point::new(500.0 + 2e-6, 350.0),
        Point::new(540.0, 250.0),
        Point::new(200.0, 420.0),
    ];
    for at in probes {
        assert_eq!(index.contains(at), doc.artboard_at(at).is_some(), "{at:?}");
    }
}

#[test]
fn object_center_marks_return_after_3d_editing() {
    use craft::ui::dialog::StackDialog as _;

    crate::i18n::set_current(crate::i18n::Lang::EN);
    let ctx = crate::testing::window_context();
    let mut app = crate::testing::windowed_in(blank(), &ctx);
    app.ui.task_bar = false;
    rectangle(&mut app, 50, 50, 60);
    app.ui.view.object_centers = true;
    assert_eq!(painted_center_count(&mut app, &ctx, vec![]), Some(1));

    app.run("effect.dialog", json!({"effect": vectorcraft_effects::EXTRUDE})).unwrap();
    crate::dialogs::three_d::with_fields(&mut app, |dialog| dialog.set_json_field(&ctx, "preview", json!(false))).unwrap().unwrap();
    crate::dialogs::host::pump(&mut app, &ctx);
    assert!(revolve_editing(&app));
    assert_eq!(painted_center_count(&mut app, &ctx, vec![]), None);

    let id = app.dialogs().unwrap().with(|host| host.open_dialogs().last().unwrap().id);
    assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id)));
    crate::dialogs::host::pump(&mut app, &ctx);
    assert_eq!(painted_center_count(&mut app, &ctx, vec![]), Some(1));
}

#[test]
fn object_center_marks_return_after_halftone_preview() {
    use crate::dialogs::{halftone, host};

    crate::i18n::set_current(crate::i18n::Lang::EN);
    let ctx = crate::testing::window_context();
    let mut app = crate::testing::windowed_in(blank(), &ctx);
    app.ui.task_bar = false;
    rectangle(&mut app, 210, 50, 60);
    let ellipse = id_of(&app.run("shape.ellipse", json!({"x": 50, "y": 50, "width": 120, "height": 100})).unwrap());
    app.run("select.set", json!({"ids": [ellipse.0]})).unwrap();
    app.run("paint.setFill", json!({"color": "#808080"})).unwrap();
    app.ui.view.object_centers = true;
    assert_eq!(painted_center_count(&mut app, &ctx, vec![]), Some(2));

    app.run("ui.menuDialog", json!({"command": halftone::CMD})).unwrap();
    host::pump(&mut app, &ctx);
    assert!(halftone::previewing(&app));
    assert_eq!(painted_center_count(&mut app, &ctx, vec![]), None);

    let id = app.effect_dialogs.halftone.as_ref().unwrap().id;
    app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, id, "preview", json!(false))).unwrap();
    host::pump(&mut app, &ctx);
    assert_eq!(painted_center_count(&mut app, &ctx, vec![]), Some(2));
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
