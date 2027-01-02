use craft_geom::Shape as _;
use craft_geom::{Affine, Point};
use egui::{Color32, Pos2, Shape, pos2, vec2};
use vectorcraft_doc::{Node, NodeKind};
use vectorcraft_engine::Session;
use vectorcraft_tools::{Cursor, Mods, Overlay, PointerEvent, PointerKind};
use vectorcraft_ui_egui::testing::steps::AppSteps;

use super::*;
use crate::CacheKey;
use crate::tests::taskbar::{BAR, click, on_canvas};

include!("../../../ui-egui/src/tests/support/canvas/tests.rs");

#[test]
fn canvas_accessibility_exposes_an_angled_ruler_guide() {
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
    app.ui.view.guides = true;
    let st = app.session.active_mut().unwrap();
    let guide = vectorcraft_doc::Guide { angle: 45.0, ..vectorcraft_doc::Guide::new(false, 300.0) };
    let id = std::sync::Arc::make_mut(&mut st.doc).add_ruler_guide(&guide);
    let frame = |app: &mut VectorcraftApp| {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1260.0, 850.0))), ..Default::default() };
        crate::testing::app_frame(app, &ctx, raw)
            .platform_output
            .accesskit_update
            .expect("the canvas publishes accessibility nodes")
            .nodes
            .into_iter()
            .find(|(_, node)| node.role() == egui::accesskit::Role::GraphicsObject && node.label() == Some("Angled Guide"))
            .expect("the angled guide is in the accessibility tree")
    };
    let (node_id, node) = frame(&mut app);
    assert_eq!(node.is_selected(), Some(false));
    assert!(!node.is_read_only());

    app.session.active_mut().unwrap().selection.set_guides([id]);
    let (selected_id, node) = frame(&mut app);
    assert_eq!(selected_id, node_id);
    assert_eq!(node.is_selected(), Some(true));

    app.run("view.guides.lock", json!({"locked": true})).unwrap();
    let (locked_id, node) = frame(&mut app);
    assert_eq!(locked_id, node_id);
    assert!(node.is_read_only());

    app.run("view.guides.lock", json!({"locked": false})).unwrap();
    let (unlocked_id, node) = frame(&mut app);
    assert_eq!(unlocked_id, node_id);
    assert!(!node.is_read_only());

    let st = app.session.active_mut().unwrap();
    std::sync::Arc::make_mut(&mut st.doc).node_mut(id).unwrap().locked = true;
    let (locked_id, node) = frame(&mut app);
    assert_eq!(locked_id, node_id);
    assert!(node.is_read_only());
}

/// A screen reader finds the metric guides of each glyph artboard by metric and artboard while they show.
#[test]
fn canvas_accessibility_exposes_the_font_metric_guides() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
    app.run("artboard.rename", json!({"index": 0, "name": "A"})).unwrap();
    app.run("document.addGlyphArtboard", json!({"character": "x"})).unwrap();
    let guides = |app: &mut VectorcraftApp| {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1260.0, 850.0))), ..Default::default() };
        let nodes =
            crate::testing::app_frame(app, &ctx, raw).platform_output.accesskit_update.expect("the canvas publishes accessibility nodes").nodes;
        ["Baseline, A", "Ascender, A", "Descender, A", "Baseline, U+0078"].map(|name| {
            nodes.iter().any(|(_, node)| {
                node.role() == egui::accesskit::Role::GraphicsObject && node.label() == Some(name) && node.is_read_only() && node.bounds().is_some()
            })
        })
    };
    assert_eq!(guides(&mut app), [false; 4], "off at first");
    // The view reaches the fit over the next frames.
    let fit_all = |app: &mut VectorcraftApp| {
        app.run("view.fitAll", json!({})).unwrap();
        for _ in 0..12 {
            guides(app);
        }
    };
    fit_all(&mut app);
    assert_eq!(guides(&mut app), [false; 4], "still off");
    app.run("view.fontMetricGuides", json!({})).unwrap();
    assert_eq!(guides(&mut app), [true; 4]);
    app.ui.screen_mode = 3;
    assert_eq!(guides(&mut app), [false; 4], "Presentation Mode");
    app.ui.screen_mode = 0;
    // Presentation Mode fitted the view to the first artboard.
    fit_all(&mut app);
    assert_eq!(guides(&mut app), [true; 4]);
}

/// The canvas describes a key its blend draws a quarter turn round, and the whole blend, at the place and size they
/// are drawn with.
#[test]
fn canvas_accessibility_describes_a_turned_blend_key_as_it_is_drawn() {
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
    let mut add = |x, y, w| app.run("shape.rectangle", json!({"x": x, "y": y, "width": w, "height": 20})).unwrap()["id"].clone();
    let (first, bar) = (add(40, 40, 20), add(220, 240, 60));
    let blend = app.run("object.blend.make", json!({"ids": [first, bar], "steps": 1, "orientation": "path"})).unwrap()["id"].clone();
    app.run("object.blend.spine.addAnchor", json!({"id": blend, "x": 150, "y": 150})).unwrap();
    app.run("object.blend.spine.moveAnchor", json!({"id": blend, "anchor": 1, "x": 250, "y": 50})).unwrap();
    let bar_bounds = ["X 240", "Y 220", "width 20", "height 60"];
    let blend_bounds = ["X 40", "Y 40", "width 220", "height 240"];
    for (ids, time, want) in [
        (json!([bar]), 30.0, bar_bounds.to_vec()),
        (json!([blend]), 60.0, blend_bounds.to_vec()),
        (json!([blend, bar]), 90.0, [blend_bounds, bar_bounds].concat()),
    ] {
        app.run("select.set", json!({"ids": ids})).unwrap();
        let raw =
            egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1260.0, 850.0))), time: Some(time), ..Default::default() };
        let nodes = crate::testing::app_frame(&mut app, &ctx, raw).platform_output.accesskit_update.expect("accessibility nodes").nodes;
        let canvas = nodes.iter().find(|(_, n)| n.role() == egui::accesskit::Role::Canvas && n.label() == Some("Document"));
        let text = canvas.and_then(|(_, n)| n.description()).expect("the canvas describes the selection");
        for v in want {
            assert!(text.contains(v), "{text}, not {v}");
        }
    }
}

#[test]
fn canvas_accessibility_describes_selection_and_announces_committed_changes() {
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 45, "y": 70, "width": 80, "height": 35})).unwrap()["id"].clone();
    app.run("object.setProps", json!({"id": id, "name": "Cut profile"})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let frame = |app: &mut VectorcraftApp, time| {
        let raw =
            egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1260.0, 850.0))), time: Some(time), ..Default::default() };
        crate::testing::app_frame(app, &ctx, raw).platform_output.accesskit_update.expect("the frame publishes accessibility nodes").nodes
    };
    let description = |nodes: &[(egui::accesskit::NodeId, egui::accesskit::Node)]| {
        nodes
            .iter()
            .find(|(_, node)| node.role() == egui::accesskit::Role::Canvas && node.label() == Some("Document"))
            .and_then(|(_, node)| node.description().map(str::to_owned))
    };
    let announced = |nodes: &[(egui::accesskit::NodeId, egui::accesskit::Node)], text: &str| {
        nodes.iter().any(|(_, node)| {
            node.role() == egui::accesskit::Role::Status
                && node.live() == Some(egui::accesskit::Live::Polite)
                && node.label().is_some_and(|label| label.contains(text))
        })
    };
    app.run("select.none", json!({})).unwrap();
    // Synthetic frame times stay beyond the status hold between actions.
    frame(&mut app, 10.0);
    frame(&mut app, 20.0);

    app.run("select.set", json!({"ids": [id]})).unwrap();
    let nodes = frame(&mut app, 30.0);
    let selected = description(&nodes).expect("the canvas describes the selection");
    assert!(announced(&nodes, "1 object selected."), "selection changed outside the canvas");
    assert!(selected.contains("1 object selected."), "{selected}");
    assert!(selected.contains("Rectangle, Cut profile"), "{selected}");
    for value in ["X 45", "Y 70", "width 80", "height 35"] {
        assert!(selected.contains(value), "{selected}");
    }
    app.run("object.move", json!({"dx": 4, "dy": -3})).unwrap();
    let nodes = frame(&mut app, 60.0);
    let moved = description(&nodes).expect("the canvas reports the moved object");
    assert!(moved.contains("X 49") && moved.contains("Y 67"), "{moved}");
    assert!(!announced(&nodes, "object selected."), "geometry alone does not announce a selection");

    app.run("artboard.setProps", json!({"index": 0, "videoRulerPixelAspectRatio": 2.0})).unwrap();
    app.ui.view.video_rulers = true;
    let video = description(&frame(&mut app, 70.0)).expect("the canvas uses the video rulers");
    assert!(video.contains("X 24.5") && video.contains("Y 67") && video.contains("width 40") && video.contains("height 35"), "{video}");

    app.run("select.none", json!({})).unwrap();
    let nodes = frame(&mut app, 80.0);
    assert_eq!(description(&nodes).as_deref(), Some("No artwork selected."));
    assert!(announced(&nodes, "No artwork selected."));

    let canvas = canvas_id(doc_windows::current(&app).unwrap());
    ctx.memory_mut(|memory| memory.request_focus(canvas));
    frame(&mut app, 90.0);
    assert!(ctx.memory(|memory| memory.has_focus(canvas)));
    app.run("select.set", json!({"ids": [id]})).unwrap();
    let nodes = frame(&mut app, 100.0);
    assert!(announced(&nodes, "1 object selected."), "an existing canvas focus also needs a live update");
    assert!(ctx.memory(|memory| memory.has_focus(canvas)));

    let whole = description(&nodes).expect("the canvas describes the whole artwork");
    assert!(!whole.contains("Partially selected."), "{whole}");
    let objects = app.session.active().unwrap().selection.objects.clone();
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 1]]})).unwrap();
    let nodes = frame(&mut app, 110.0);
    let partial = description(&nodes).expect("the canvas describes the partial artwork selection");
    assert_eq!(app.session.active().unwrap().selection.objects, objects, "the enclosing artwork stays selected");
    assert_eq!(partial, format!("{whole} Partially selected. Anchors selected."));
    assert!(announced(&nodes, &partial), "the polite announcement includes the partial scope");

    app.run("select.segments", json!({"id": id, "segments": [[0, 1]]})).unwrap();
    let nodes = frame(&mut app, 120.0);
    assert_eq!(app.session.active().unwrap().selection.objects, objects, "a segment keeps the same enclosing artwork");
    let segment = description(&nodes).expect("the canvas describes the selected segment category");
    assert_eq!(segment, format!("{whole} Partially selected. Segments selected."));
    assert_ne!(segment, partial, "segment movement endpoints are not described as selected anchors");
    assert!(announced(&nodes, &segment), "switching directly from anchors to segments has a polite announcement");

    app.run("select.set", json!({"ids": [id]})).unwrap();
    let nodes = frame(&mut app, 130.0);
    assert_eq!(description(&nodes).as_deref(), Some(whole.as_str()));
    assert!(announced(&nodes, &whole), "returning to whole artwork selection is announced");

    app.run("file.new", json!({"width": 480, "height": 400})).unwrap();
    frame(&mut app, 140.0);
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("document.activate", json!({"index": 1})).unwrap();
    frame(&mut app, 150.0);
    app.run("document.activate", json!({"index": 0})).unwrap();
    let nodes = frame(&mut app, 160.0);
    assert_eq!(description(&nodes).as_deref(), Some("No artwork selected."));
    assert!(announced(&nodes, "No artwork selected."), "returning to the document reports its new selection");
}

/// A Selection hover goes through the canvas tool host and paints the Smart Guides label itself.
#[test]
fn selection_canvas_labels_an_anchor_when_hovered_within_reach() {
    let mut missing = Vec::new();
    for (zoom, scale) in [(0.75, 1.0), (2.0, 2.0)] {
        for (filled, stroked, selected) in [(true, true, false), (false, true, false), (true, true, true), (false, true, true), (true, false, false)]
        {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
            let path = app.run("path.create", json!({"d": "M100 100 L180 100 L180 160 Z"})).unwrap()["id"].clone();
            let fill = if filled { json!({"color": "#305080", "ids": [path]}) } else { json!({"none": true, "ids": [path]}) };
            app.run("paint.setFill", fill).unwrap();
            let stroke = if stroked { json!({"color": "#000000", "ids": [path]}) } else { json!({"none": true, "ids": [path]}) };
            app.run("paint.setStroke", stroke).unwrap();
            if !selected {
                app.run("select.none", json!({})).unwrap();
            }
            let labels = selection_canvas_anchor_labels(&mut app, zoom, scale);
            if labels != [true, true, false] {
                missing.push((zoom, scale, filled, stroked, selected, labels));
            }
        }
    }
    assert!(missing.is_empty(), "zoom, density, filled, stroked, selected, at anchor / near / outside: {missing:?}");
}

#[test]
fn selection_canvas_labels_an_unselected_one_point_path() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("path.create", json!({"anchors": [{"x": 100, "y": 100}]})).unwrap();
    app.run("select.none", json!({})).unwrap();
    assert_eq!(selection_canvas_anchor_labels(&mut app, 1.0, 1.0), [true, true, false]);
}

#[test]
fn selection_canvas_labels_anchors_on_a_clip_boundary() {
    let lone = json!({"anchors": [{"x": 100, "y": 100}]});
    let closest_is_clipped = json!({"d": "M98 97 L100 100 L130 120 L130 80 Z"});
    for (path, edge) in [(lone, 50), (closest_is_clipped, 100)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let path = app.run("path.create", path).unwrap()["id"].clone();
        let mask = app.run("shape.rectangle", json!({"x": edge, "y": 70, "width": 50, "height": 60})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [path, mask]})).unwrap();
        app.run("object.clippingMask.make", json!({})).unwrap();
        app.run("select.none", json!({})).unwrap();
        assert_eq!(selection_canvas_anchor_labels(&mut app, 1.0, 1.0), [true, true, false], "clip begins at {edge}");
    }
}

#[test]
fn selection_canvas_labels_a_source_anchor_retained_by_a_live_effect() {
    for (copies, expected) in [(0, [false, false, false]), (1, [true, true, false])] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let path = app.run("path.create", json!({"d": "M100 100 L180 100 L180 160 Z"})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"color": "#305080", "ids": [path]})).unwrap();
        app.run("effect.apply", json!({"ids": [path], "effect": "distort.transform", "item": null, "params": {"moveH": 100, "copies": copies}}))
            .unwrap();
        app.run("select.none", json!({})).unwrap();
        assert_eq!(selection_canvas_anchor_labels(&mut app, 1.0, 1.0), expected, "effect copies: {copies}");
    }
}

#[test]
fn selection_canvas_labels_only_retained_compound_shape_anchors() {
    for (mode, expected) in [("add", true), ("intersect", false)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let back = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 60})).unwrap()["id"].clone();
        let front = app.run("shape.rectangle", json!({"x": 130, "y": 70, "width": 90, "height": 110})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"color": "#305080", "ids": [back, front]})).unwrap();
        app.run("select.set", json!({"ids": [back, front]})).unwrap();
        app.run("object.compoundShape.make", json!({"mode": mode})).unwrap();
        app.run("select.none", json!({})).unwrap();
        assert_eq!(selection_canvas_anchor_labels(&mut app, 1.0, 1.0)[1], expected, "{mode} near the back operand's corner");
    }
}

#[test]
fn selection_canvas_checks_effects_inside_a_shared_clip_group() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let layer = app.session.active().unwrap().doc.layers[0].id;
    let path = app.run("path.create", json!({"d": "M100 100 L180 100 L180 160 Z"})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"color": "#305080", "ids": [path]})).unwrap();
    let mask = app.run("shape.rectangle", json!({"x": 50, "y": 70, "width": 280, "height": 120})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [path, mask]})).unwrap();
    app.run("object.clippingMask.make", json!({})).unwrap();
    let sibling = app.run("shape.rectangle", json!({"x": 280, "y": 220, "width": 30, "height": 30})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"color": "#305080", "ids": [sibling]})).unwrap();
    app.run("effect.apply", json!({"ids": [sibling], "effect": "distort.transform", "item": null, "params": {"moveH": 50}})).unwrap();
    // The layer can return drawn art thanks to the sibling, while sharing the clip group.
    app.run("effect.apply", json!({"ids": [layer.0], "effect": "stylize.dropShadow", "item": null})).unwrap();
    app.run("select.none", json!({})).unwrap();
    assert!(selection_canvas_anchor_labels(&mut app, 1.0, 1.0)[1]);
    app.run("effect.apply", json!({"ids": [path], "effect": "distort.transform", "item": null, "params": {"moveH": 100}})).unwrap();
    app.run("select.none", json!({})).unwrap();
    assert!(!selection_canvas_anchor_labels(&mut app, 1.0, 1.0)[1]);
}

#[test]
fn selection_canvas_labels_nearby_anchors_according_to_paint_order() {
    let paint_rectangle = |app: &mut VectorcraftApp, left| {
        let rect = app.run("shape.rectangle", json!({"x": left, "y": 30, "width": 190, "height": 210})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"color": "#676767", "ids": [rect]})).unwrap();
    };
    let regular = json!({"d": "M100 100 L180 100 L180 160 Z"});
    let lone = json!({"anchors": [{"x": 100, "y": 100}]});
    for (covered, path, expected) in
        [(false, regular.clone(), [true, true, false]), (true, regular, [false, false, false]), (true, lone, [false, false, false])]
    {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        if !covered {
            paint_rectangle(&mut app, 20);
        }
        let path = app.run("path.create", path).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"color": "#305080", "ids": [path]})).unwrap();
        if covered {
            paint_rectangle(&mut app, 98);
        }
        app.run("select.none", json!({})).unwrap();
        assert_eq!(selection_canvas_anchor_labels(&mut app, 1.0, 1.0), expected, "anchor covered: {covered}");
    }
}

#[test]
fn selection_canvas_suppresses_nearby_anchor_label_under_locked_art() {
    let mut app = selection_canvas_with_locked_anchor_cover();
    assert!(!selection_canvas_anchor_labels(&mut app, 1.0, 1.0)[1]);
}

#[test]
fn selection_canvas_suppresses_nearby_anchor_label_under_locked_art_in_path_only_mode() {
    let mut app = selection_canvas_with_locked_anchor_cover();
    app.session.prefs.object_selection_by_path_only = true;
    assert!(!selection_canvas_anchor_labels(&mut app, 1.0, 1.0)[1], "the locked rectangle covers the anchor even in path-only mode");
}

fn selection_canvas_with_locked_anchor_cover() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("path.create", json!({"anchors": [{"x": 100, "y": 100}]})).unwrap();
    let rect = app.run("shape.rectangle", json!({"x": 90, "y": 70, "width": 90, "height": 80})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"color": "#676767", "ids": [rect]})).unwrap();
    app.run("object.lock", json!({})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app
}

#[test]
fn selection_canvas_anchor_label_respects_template_visibility() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("path.create", json!({"anchors": [{"x": 100, "y": 100}]})).unwrap();
    let layer = app.run("layer.new", json!({})).unwrap()["id"].clone();
    let rect = app.run("shape.rectangle", json!({"x": 90, "y": 70, "width": 90, "height": 80})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"color": "#676767", "ids": [rect]})).unwrap();
    app.run("layer.template", json!({"ids": [layer], "on": true})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let mut draw = selection_canvas_anchor_frames(&mut app, 1.0, 1.0);
    let anchor = app.canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
    draw(&mut app, vec![egui::Event::PointerMoved(anchor + vec2(-4.0, -4.0))]);
    assert!(!draw(&mut app, vec![]), "the visible template covers the anchor");
    app.run("view.template", json!({})).unwrap();
    assert!(draw(&mut app, vec![]), "Hide Template exposes the anchor under the stationary pointer");
    assert!(draw(&mut app, vec![]), "the anchor remains visible");
    app.run("view.template", json!({})).unwrap();
    assert!(!draw(&mut app, vec![]), "Show Template covers the anchor under the stationary pointer");
    app.session.prefs.anchor_path_labels = false;
    app.run("view.template", json!({})).unwrap();
    assert!(!draw(&mut app, vec![]), "labels are off with the anchor exposed");
    app.session.prefs.anchor_path_labels = true;
    assert!(draw(&mut app, vec![]), "enabling labels refreshes the stationary hover");
}

#[test]
fn selection_canvas_suppresses_nearby_anchor_label_only_under_image_frame() {
    let img = image::RgbaImage::from_pixel(40, 40, image::Rgba([200, 120, 40, 255]));
    let mut png = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let data = vectorcraft_format::base64_encode(&png);
    for (left, expected) in [(130, true), (99, false)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("path.create", json!({"anchors": [{"x": 100, "y": 100}]})).unwrap();
        app.run("file.place", json!({"name": "cover.png", "dataBase64": data, "link": false, "rect": [left, 80, 40, 40]})).unwrap();
        app.run("select.none", json!({})).unwrap();
        assert_eq!(selection_canvas_anchor_labels(&mut app, 1.0, 1.0)[1], expected, "image frame starts at {left}");
    }
}

fn selection_canvas_anchor_labels(app: &mut VectorcraftApp, zoom: f64, scale: f32) -> [bool; 3] {
    let mut draw = selection_canvas_anchor_frames(app, zoom, scale);
    let anchor = app.canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
    [vec2(0.0, 0.0), vec2(-4.0, -4.0), vec2(-12.0, -12.0)].map(|offset| {
        draw(app, vec![egui::Event::PointerMoved(anchor + offset)]);
        draw(app, vec![])
    })
}

fn selection_canvas_anchor_frames(
    app: &mut VectorcraftApp,
    zoom: f64,
    scale: f32,
) -> impl FnMut(&mut VectorcraftApp, Vec<egui::Event>) -> bool + use<> {
    app.select_tool("selection");
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    app.ui.view.smart_guides = true;
    app.ui.view.snap_to_grid = false;
    app.ui.view.pixel_preview = false;
    app.session.prefs.anchor_path_labels = true;
    let view = app.view_mut().unwrap();
    view.center = Point::new(200.0, 150.0);
    view.zoom = zoom;
    view.fitted = true;
    let ctx = crate::testing::ui_context();
    let mut time = 0.0;
    let mut draw = move |app: &mut VectorcraftApp, events| {
        time += 1.0;
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            time: Some(time),
            events,
            ..Default::default()
        };
        raw.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().native_pixels_per_point = Some(scale);
        let mut output = ctx.run_ui(raw, |ui| show(app, ui));
        output.textures_delta.clear();
        flat_shapes(output.shapes).iter().any(|shape| matches!(shape, Shape::Text(t) if t.galley.text() == "anchor"))
    };
    draw(app, vec![]);
    draw
}

/// The Image Trace panel's eye-button hold ends when the pointer is released, even when the
/// panel stopped drawing while the button was held, so a later press on the canvas does not
/// show the source image.
#[test]
fn a_release_ends_the_image_trace_hold_without_the_panel() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let made = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    let id = vectorcraft_doc::NodeId(made["id"].as_u64().unwrap());
    let ctx = crate::testing::ui_context();
    let at = pos2(400.0, 300.0);
    let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at), press(true)]);
    app.ui.trace_hold_source = Some(std::sync::Arc::new(vec![id]));
    frame(&mut app, &ctx, vec![]);
    assert!(app.ui.trace_hold_source.is_some(), "held while the button is down");
    frame(&mut app, &ctx, vec![press(false)]);
    assert_eq!(app.ui.trace_hold_source, None, "the release ends the hold");
    frame(&mut app, &ctx, vec![press(true)]);
    assert_eq!(app.ui.trace_hold_source, None, "a later press does not show the source image");
    frame(&mut app, &ctx, vec![press(false)]);
}

/// The canvas decides which tool's marks and widgets to show for the pointer where it is in the same frame: once a
/// Cmd-click has armed Select Behind, over the selected blend a Cmd press selects behind, so the Selection tool's
/// stay; moved away in the next frame, where Cmd lends Direct Selection, they are Direct Selection's in that frame.
#[test]
fn the_shown_tool_follows_the_pointer_in_the_frame_it_moves() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let id = |v: serde_json::Value| v["id"].as_u64().unwrap();
    // Behind the blend, an object to select behind.
    app.session.execute("shape.rectangle", &json!({"x": 20, "y": 120, "width": 360, "height": 160})).unwrap();
    let a = id(app.session.execute("shape.rectangle", &json!({"x": 60, "y": 160, "width": 80, "height": 80})).unwrap());
    let b = id(app.session.execute("shape.rectangle", &json!({"x": 260, "y": 160, "width": 80, "height": 80})).unwrap());
    app.session.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let blend = id(app.session.execute("object.blend.make", &json!({})).unwrap());
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let xf = app.canvas_view().unwrap();
    let held = |events: Vec<egui::Event>| std::iter::once(egui::Event::ModifiersChanged(egui::Modifiers::COMMAND)).chain(events).collect();
    let cmd_frame = |app: &mut VectorcraftApp, at: Point| {
        frame(app, &ctx, held(vec![egui::Event::PointerMoved(xf.to_screen(at))]));
        app.session.hover_tool_id(&Mods { cmd: true, ..Default::default() })
    };
    // A Cmd-click on empty canvas arms Select Behind; Cmd stays held.
    let empty = xf.to_screen(Point::new(200.0, 380.0));
    let button =
        |pressed| egui::Event::PointerButton { pos: empty, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::COMMAND };
    frame(&mut app, &ctx, held(vec![egui::Event::PointerMoved(empty), button(true)]));
    frame(&mut app, &ctx, held(vec![button(false)]));
    assert!(app.session.behind_armed());
    app.session.execute("select.set", &json!({"ids": [blend]})).unwrap();
    // Inside the first key object, away from its anchors and the spine.
    assert_eq!(cmd_frame(&mut app, Point::new(80.0, 175.0)), "selection", "over the selected blend, the press selects behind");
    assert_eq!(cmd_frame(&mut app, Point::new(200.0, 380.0)), "directSelection", "away from it, in the same frame");
}

/// Coverage requires a solid triangle with area, in either winding, and a point inside it.
#[test]
fn band_coverage_rejects_degenerate_and_transparent_triangles() {
    let mut mesh = egui::Mesh::default();
    for pos in [Pos2::new(0.0, 0.0), Pos2::new(10.0, 0.0), Pos2::new(0.0, 10.0)] {
        mesh.colored_vertex(pos, Color32::from_rgb(128, 128, 128));
    }
    let inside = Pos2::new(2.0, 2.0);
    assert!(!band_covers(&mesh, inside), "vertices without triangles cover nothing");
    for indices in [[0, 1, 2], [2, 1, 0]] {
        mesh.indices = indices.to_vec();
        assert!(band_covers(&mesh, inside), "either winding covers the interior");
        assert!(!band_covers(&mesh, Pos2::new(8.0, 8.0)), "inside the bounds but outside the triangle");
    }
    mesh.indices = vec![0, 0, 1];
    assert!(!band_covers(&mesh, Pos2::new(2.0, 0.0)), "a degenerate triangle has no coverage");
    mesh.indices = vec![0, 1, 2];
    mesh.vertices[0].color = Color32::TRANSPARENT;
    assert!(!band_covers(&mesh, inside), "an antialiased edge is not solid band coverage");
}

/// Selection & Anchor Display › Size sets the side of the bounding box's handles, as it sets the anchors': the handle
/// at the middle of the box's top edge, where a rectangle has no anchor, is drawn smaller at Size 1 and bigger at
/// Size 7 than at the default Size 3.
#[test]
fn the_bounding_box_handles_follow_the_anchor_display_size() {
    let mut app = drag_app();
    let id = app.session.execute("shape.rectangle", &json!({"x": 150, "y": 100, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("selection");
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let top = app.canvas_view().unwrap().to_screen(Point::new(180.0, 100.0));
    let mut side_at = |size: u32| {
        app.session.execute("prefs.set", &json!({"key": "anchorSize", "value": size})).unwrap();
        let (shapes, mut delta) = frame_output(&mut app, &ctx);
        delta.clear();
        // The squares centered on the top edge's middle; the edge's own line there is not square.
        let squares: Vec<f32> = shapes
            .iter()
            .map(Shape::visual_bounding_rect)
            .filter(|r| r.is_finite() && r.center().distance(top) < 1.0 && (r.width() - r.height()).abs() < 0.5)
            .map(|r| r.width())
            .collect();
        assert!(!squares.is_empty(), "Size {size}: a handle is drawn at the top edge's middle, {top:?}");
        squares.into_iter().fold(0.0_f32, f32::max)
    };
    let (small, default, large) = (side_at(1), side_at(3), side_at(7));
    assert!(small < default, "Size 1 draws a smaller handle than Size 3: {small} against {default}");
    assert!(default < large, "Size 7 draws a bigger handle than Size 3: {large} against {default}");
}

/// A press just inside the outer corner of the drawn bottom-right handle at Selection & Anchor Display › Size 7, where
/// the handle is drawn bigger than at the default Size, takes the handle: the drag scales the rectangle instead of
/// turning it.
#[test]
fn a_press_on_the_rim_of_a_large_bounding_box_handle_scales() {
    let mut app = drag_app();
    let id = app.session.execute("shape.rectangle", &json!({"x": 150, "y": 100, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("selection");
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "anchorSize", "value": 7})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let corner = app.canvas_view().unwrap().to_screen(Point::new(210.0, 140.0));
    let (shapes, mut delta) = frame_output(&mut app, &ctx);
    delta.clear();
    let handle = shapes
        .iter()
        .map(Shape::visual_bounding_rect)
        .filter(|r| r.is_finite() && r.center().distance(corner) < 1.0 && (r.width() - r.height()).abs() < 0.5)
        .max_by(|a, b| a.width().total_cmp(&b.width()))
        .unwrap_or_else(|| panic!("a handle is drawn at the box's bottom-right corner, {corner:?}"));
    let rim = handle.max - vec2(0.5, 0.5);
    assert!(rim.distance(corner) > 5.0 * std::f32::consts::SQRT_2, "the rim is past the default reach: {rim:?} from {corner:?}");
    let bounds = |app: &VectorcraftApp| app.session.active().unwrap().doc.bounds_of(&[vectorcraft_doc::NodeId(id)], false).unwrap();
    let before = bounds(&app);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(rim)]);
    frame(&mut app, &ctx, vec![press(rim, true)]);
    for i in 1..=4 {
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(rim + vec2(10.0, 0.0) * i as f32)]);
    }
    frame(&mut app, &ctx, vec![press(rim + vec2(40.0, 0.0), false)]);
    let after = bounds(&app);
    assert!(after.width() > before.width() + 20.0, "the drag widens the rectangle: {before:?} to {after:?}");
    // A scale from the bottom-right handle keeps the opposite corner in place; a turn about the centre moves it.
    assert!((after.x0 - before.x0).abs() < 1e-6 && (after.y0 - before.y0).abs() < 1e-6, "the top-left corner stays: {before:?} to {after:?}");
}

/// A click with the Selection tool inside an artboard makes it the active one, and Paste in
/// Place then pastes onto it, where the objects were on their own artboard (#693).
#[test]
fn a_click_activates_its_artboard_and_paste_in_place_goes_onto_it() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    let boards: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    app.session.execute("shape.rectangle", &json!({"x": boards[0].x0 + 10.0, "y": boards[0].y0 + 15.0, "width": 20, "height": 20})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.select_tool("selection");
    let view = app.view_info();
    let at = boards[2].center();
    for kind in [PointerKind::Down, PointerKind::Up] {
        dispatch(&mut app, &PointerEvent { kind, pos: at, mods: Default::default(), backquote: false, pressure: 1.0, pen: None }, view);
    }
    assert_eq!(app.view().unwrap().artboard, 2, "the clicked artboard is the active one");
    let ids: Vec<vectorcraft_doc::NodeId> = app.run("edit.pasteInPlace", json!({})).unwrap()["ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| vectorcraft_doc::NodeId(v.as_u64().unwrap()))
        .collect();
    let b = app.session.active().unwrap().doc.bounds_of(&ids, false).unwrap();
    assert_eq!((b.x0, b.y0), (boards[2].x0 + 10.0, boards[2].y0 + 15.0));
}

/// A marquee with the Selection tool from off the artboards makes the artboard of the art it
/// selects the active one, as a click on the art does, so Copy measures Paste in Place from that
/// artboard and not from the one that was active before (#10842).
#[test]
fn a_marquee_activates_the_artboard_of_the_art_it_selects() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    let boards: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    app.session.execute("shape.rectangle", &json!({"x": boards[0].x0 + 10.0, "y": boards[0].y0 + 15.0, "width": 20, "height": 20})).unwrap();
    app.session.execute("select.none", &json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.select_tool("selection");
    let view = app.view_info();
    let event = |kind, pos| PointerEvent { kind, pos, mods: Default::default(), backquote: false, pressure: 1.0, pen: None };
    let click = |app: &mut VectorcraftApp, at: Point| {
        for kind in [PointerKind::Down, PointerKind::Up] {
            dispatch(app, &event(kind, at), view);
        }
    };
    click(&mut app, boards[2].center());
    assert_eq!(app.view().unwrap().artboard, 2);
    let (from, to) = (Point::new(boards[0].x0 - 5.0, boards[0].y0 - 5.0), Point::new(boards[0].x0 + 40.0, boards[0].y0 + 50.0));
    dispatch(&mut app, &event(PointerKind::Down, from), view);
    dispatch(&mut app, &event(PointerKind::Drag, to), view);
    dispatch(&mut app, &event(PointerKind::Up, to), view);
    assert_eq!(app.session.active().unwrap().selection.objects.len(), 1, "the marquee selects the rectangle");
    assert_eq!(app.view().unwrap().artboard, 0, "the selected art's artboard is the active one");
    app.run("edit.copy", json!({})).unwrap();
    // A marquee over the empty pasteboard clears the selection and leaves the active artboard.
    let below = Point::new(boards[2].x0, boards[2].y1 + 30.0);
    dispatch(&mut app, &event(PointerKind::Down, below), view);
    let past = Point::new(below.x + 20.0, below.y + 10.0);
    dispatch(&mut app, &event(PointerKind::Drag, past), view);
    dispatch(&mut app, &event(PointerKind::Up, past), view);
    assert!(app.session.active().unwrap().selection.objects.is_empty());
    assert_eq!(app.view().unwrap().artboard, 0, "clearing the selection keeps the active artboard");
    click(&mut app, boards[1].center());
    let pasted = app.run("edit.pasteInPlace", json!({})).unwrap();
    let id = vectorcraft_doc::NodeId(pasted["ids"][0].as_u64().unwrap());
    let b = app.session.active().unwrap().doc.bounds_of(&[id], false).unwrap();
    assert_eq!((b.x0, b.y0), (boards[1].x0 + 10.0, boards[1].y0 + 15.0), "pasted in place on the artboard clicked");
}

/// Selecting pasteboard-only art whose combined center happens to fall on an empty artboard, or
/// releasing a selection press after switching to another document, leaves the active artboard
/// unchanged; a selection of art on an artboard and on the pasteboard activates an artboard that
/// holds selected art, not the one its center falls on (#10842).
#[test]
fn marquee_preserves_artboard_for_pasteboard_art_and_document_switch() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    let boards: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    // Two pasteboard rectangles straddling board 0 vertically: combined center lies inside board 0.
    app.session.execute("shape.rectangle", &json!({"x": boards[0].x0 + 20.0, "y": boards[0].y0 - 40.0, "width": 20, "height": 20})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": boards[0].x0 + 20.0, "y": boards[0].y1 + 20.0, "width": 20, "height": 20})).unwrap();
    app.session.execute("select.none", &json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.select_tool("selection");
    let view = app.view_info();
    let event = |kind, pos| PointerEvent { kind, pos, mods: Default::default(), backquote: false, pressure: 1.0, pen: None };
    app.views[0].artboard = 1;
    let (from, to) = (Point::new(boards[0].x0 + 10.0, boards[0].y0 - 50.0), Point::new(boards[0].x0 + 50.0, boards[0].y1 + 50.0));
    dispatch(&mut app, &event(PointerKind::Down, from), view);
    dispatch(&mut app, &event(PointerKind::Drag, to), view);
    dispatch(&mut app, &event(PointerKind::Up, to), view);
    assert_eq!(app.session.active().unwrap().selection.objects.len(), 2);
    assert_eq!(app.view().unwrap().artboard, 1, "pasteboard-only selection must not activate an empty board");

    // Art on board 0 and art on the pasteboard past board 1, their combined center on board 1: a Shift-click
    // adding the pasteboard art activates board 0, the only one holding selected art.
    let (a, c1) = (boards[0].center(), boards[1].center());
    let b = Point::new(2.0 * c1.x - a.x, 2.0 * c1.y - a.y);
    let square = |c: Point| json!({"x": c.x - 5.0, "y": c.y - 5.0, "width": 10, "height": 10});
    let on_board = app.session.execute("shape.rectangle", &square(a)).unwrap()["id"].clone();
    app.session.execute("shape.rectangle", &square(b)).unwrap();
    app.session.execute("select.set", &json!({"ids": [on_board]})).unwrap();
    app.views[0].artboard = 1;
    let shift = |kind| PointerEvent { mods: Mods { shift: true, ..Default::default() }, ..event(kind, b) };
    dispatch(&mut app, &shift(PointerKind::Down), view);
    dispatch(&mut app, &shift(PointerKind::Up), view);
    assert_eq!(app.session.active().unwrap().selection.objects.len(), 2);
    assert_eq!(app.view().unwrap().artboard, 0, "a mixed selection activates a board that holds selected art");

    // Second document has selected art on board 0 while board 1 is active.
    app.session.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 10.0, "y": 15.0, "width": 20, "height": 20})).unwrap();
    frame(&mut app, &ctx, vec![]);
    app.views[1].artboard = 1;
    // Press on doc 0 with empty selection, switch to doc 1, then release: doc 1's active board stays 1.
    assert!(app.session.set_active(0));
    app.session.execute("select.none", &json!({})).unwrap();
    let empty_pasteboard = Point::new(boards[0].x0 - 200.0, boards[0].y0 - 50.0);
    dispatch(&mut app, &event(PointerKind::Down, empty_pasteboard), view);
    assert!(app.session.set_active(1));
    dispatch(&mut app, &event(PointerKind::Up, empty_pasteboard), view);
    assert_eq!(app.view().unwrap().artboard, 1, "press snapshot from another document must be ignored");
}

/// After a selection gesture the active artboard stays when any selected object lies on it, else the
/// artboard of the topmost selected object becomes active, not the one under the selection's center
/// (#10842 review). A Shift-click that keeps the selection and a draw with a tool that isn't a
/// selection tool leave the active artboard.
#[test]
fn a_selection_gesture_activates_an_artboard_that_holds_selected_art() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    let b: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let rect = |app: &mut VectorcraftApp, x: f64, y: f64, w: f64| {
        app.session.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": 10})).unwrap()["id"].clone()
    };
    // Top strip: art on boards 0 and 2. Bottom strip: art on boards 0 and 1. Middle strip: one rectangle
    // spanning all three boards.
    let on_0 = rect(&mut app, b[0].x0 + 10.0, b[0].y0 + 10.0, 20.0);
    rect(&mut app, b[2].x1 - 30.0, b[2].y0 + 10.0, 20.0);
    rect(&mut app, b[0].x0 + 10.0, b[0].y0 + 70.0, 20.0);
    rect(&mut app, b[1].x1 - 30.0, b[1].y0 + 70.0, 20.0);
    rect(&mut app, b[0].x0 + 50.0, b[0].y0 + 40.0, b[2].x1 - b[0].x0 - 100.0);
    app.session.execute("select.none", &json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.select_tool("selection");
    let view = app.view_info();
    let event = |kind, pos| PointerEvent { kind, pos, mods: Default::default(), backquote: false, pressure: 1.0, pen: None };
    let drag = |app: &mut VectorcraftApp, from: Point, to: Point| {
        dispatch(app, &event(PointerKind::Down, from), view);
        dispatch(app, &event(PointerKind::Drag, to), view);
        dispatch(app, &event(PointerKind::Up, to), view);
    };
    let selected = |app: &VectorcraftApp| app.session.active().unwrap().selection.objects.len();
    let top = (Point::new(b[0].x0 - 5.0, b[0].y0 - 5.0), Point::new(b[2].x1 + 5.0, b[0].y0 + 30.0));
    let bottom = (Point::new(b[0].x0 - 5.0, b[0].y0 + 60.0), Point::new(b[1].x1 + 1.0, b[0].y1 + 5.0));

    // Art on boards 0 and 2, whose center falls on board 1: the topmost object's board 2.
    app.views[0].artboard = 1;
    drag(&mut app, top.0, top.1);
    assert_eq!(selected(&app), 2);
    assert_eq!(app.view().unwrap().artboard, 2, "not the empty board under the selection's center");

    // Art on boards 0 and 1, whose center falls between them: the topmost object's board 1.
    app.session.execute("select.none", &json!({})).unwrap();
    app.views[0].artboard = 2;
    drag(&mut app, bottom.0, bottom.1);
    assert_eq!(selected(&app), 2);
    assert_eq!(app.view().unwrap().artboard, 1, "the topmost selected object's board");

    // The same selection while board 0, which holds some of it, is active: board 0 stays.
    app.session.execute("select.none", &json!({})).unwrap();
    app.views[0].artboard = 0;
    drag(&mut app, bottom.0, bottom.1);
    assert_eq!(app.view().unwrap().artboard, 0, "the active board holds selected art");

    // A click inside board 2 on art that spans boards 0 to 2 keeps board 2, which the press made active.
    app.session.execute("select.none", &json!({})).unwrap();
    app.views[0].artboard = 0;
    let on_wide = Point::new(b[2].center().x, b[2].y0 + 45.0);
    dispatch(&mut app, &event(PointerKind::Down, on_wide), view);
    dispatch(&mut app, &event(PointerKind::Up, on_wide), view);
    assert_eq!(selected(&app), 1);
    assert_eq!(app.view().unwrap().artboard, 2, "the clicked board");

    // A Shift-click on empty space inside board 2 keeps the selection on board 0 and the board it pressed.
    app.session.execute("select.set", &json!({"ids": [on_0]})).unwrap();
    app.views[0].artboard = 0;
    let empty = Point::new(b[2].x0 + 10.0, b[2].y0 + 75.0);
    let shift = |kind| PointerEvent { mods: Mods { shift: true, ..Default::default() }, ..event(kind, empty) };
    dispatch(&mut app, &shift(PointerKind::Down), view);
    dispatch(&mut app, &shift(PointerKind::Up), view);
    assert_eq!(selected(&app), 1, "the Shift-click keeps the selection");
    assert_eq!(app.view().unwrap().artboard, 2, "an unchanged selection leaves the pressed board");

    // The Rectangle tool draws and selects art on board 1; the active board 0 stays.
    app.views[0].artboard = 0;
    app.select_tool("rectangle");
    let (from, to) = (Point::new(b[1].x0 + 10.0, b[1].y0 + 60.0), Point::new(b[1].x0 + 30.0, b[1].y0 + 80.0));
    let before = app.session.active().unwrap().doc.node_count();
    drag(&mut app, from, to);
    assert!(app.session.active().unwrap().doc.node_count() > before, "the Rectangle tool drew");
    assert_eq!(app.view().unwrap().artboard, 0, "only selection tools move the active board");
}

/// Copy uses the active board as its origin even when selected art lies on a different board.
#[test]
fn copy_and_paste_use_the_active_source_and_destination_artboards() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    let boards: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let origin = Point::new(boards[1].x0 + 10.0, boards[1].y0 + 15.0);
    app.run("shape.rectangle", json!({"x": origin.x, "y": origin.y, "width": 20, "height": 20})).unwrap();
    app.views[0].artboard = 0;
    app.run("edit.copy", json!({})).unwrap();
    app.views[0].artboard = 2;
    let pasted = app.run("edit.pasteInPlace", json!({})).unwrap();
    let id = vectorcraft_doc::NodeId(pasted["ids"][0].as_u64().unwrap());
    let bounds = app.session.active().unwrap().doc.bounds_of(&[id], false).unwrap();
    assert_eq!(bounds.origin(), origin + (boards[2].origin() - boards[0].origin()));
}

/// A Shift-click with the Selection tool on an empty spot inside an artboard makes it the active
/// one and keeps the selection, and Align to Artboard then aligns the objects to it unless the
/// call names another artboard.
#[test]
fn a_shift_click_activates_its_artboard_and_align_to_artboard_aligns_to_it() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 3})).unwrap();
    let boards: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let mut rect = |x: f64, y: f64| {
        let r = app.session.execute("shape.rectangle", &json!({"x": boards[0].x0 + x, "y": boards[0].y0 + y, "width": 20, "height": 20}));
        vectorcraft_doc::NodeId(r.unwrap()["id"].as_u64().unwrap())
    };
    let ids = [rect(10.0, 15.0), rect(50.0, 40.0)];
    app.session.execute("select.set", &json!({"ids": [ids[0].0, ids[1].0]})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.select_tool("selection");
    let view = app.view_info();
    let shift = Mods { shift: true, ..Default::default() };
    for kind in [PointerKind::Down, PointerKind::Up] {
        dispatch(&mut app, &PointerEvent { kind, pos: boards[2].center(), mods: shift, backquote: false, pressure: 1.0, pen: None }, view);
    }
    assert_eq!(app.view().unwrap().artboard, 2, "the clicked artboard is the active one");
    assert_eq!(app.session.active().unwrap().selection.objects, ids, "the selection stays");
    let lefts = |app: &VectorcraftApp| ids.map(|id| app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0);
    app.run("object.align", json!({"horizontal": "left", "to": "artboard"})).unwrap();
    assert_eq!(lefts(&app), [boards[2].x0; 2], "the left edges are on the active artboard's");
    app.run("object.align", json!({"horizontal": "left", "to": "artboard", "artboard": 1})).unwrap();
    assert_eq!(lefts(&app), [boards[1].x0; 2], "an artboard the caller names is kept");
}

/// In the Touch workspace a two-finger tap switches between the Selection tool and the drawing tool
/// chosen last, and undoes nothing; three fingers still redo. Outside it, two fingers undo again.
#[test]
fn two_finger_tap_in_touch_switches_selection_and_drawing_modes() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 40, "height": 40})).unwrap();
    crate::workspaces::switch(&mut app, crate::workspaces::TOUCH).unwrap();
    app.select_tool("rectangle");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let count = |app: &VectorcraftApp| app.session.active().unwrap().doc.layers[0].children().unwrap().len();
    let c = app.canvas_view().unwrap().rect.center();
    let touch = |n: u64, phase, pos| egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(n), phase, pos, force: None };
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let tap = |app: &mut VectorcraftApp, fingers: u64| {
        let at = |n: u64| c + vec2(n as f32 * 50.0, 0.0);
        frame(app, &ctx, vec![touch(0, egui::TouchPhase::Start, at(0)), egui::Event::PointerMoved(at(0)), button(at(0), true)]);
        frame(app, &ctx, vec![touch(0, egui::TouchPhase::Move, at(0) + vec2(6.0, 6.0)), egui::Event::PointerMoved(at(0) + vec2(6.0, 6.0))]);
        frame(app, &ctx, (1..fingers).map(|n| touch(n, egui::TouchPhase::Start, at(n))).collect());
        frame(app, &ctx, vec![touch(0, egui::TouchPhase::End, at(0)), button(at(0) + vec2(6.0, 6.0), false), egui::Event::PointerGone]);
        frame(app, &ctx, (1..fingers).map(|n| touch(n, egui::TouchPhase::End, at(n))).collect());
        frame(app, &ctx, vec![]);
    };
    tap(&mut app, 2);
    assert_eq!((app.session.tool_id(), count(&app)), ("selection", 1), "selection mode, nothing undone or drawn");
    tap(&mut app, 2);
    assert_eq!((app.session.tool_id(), count(&app)), ("rectangle", 1), "back to the drawing tool");
    // A tool chosen by hand becomes the drawing tool a switch returns to.
    app.select_tool("ellipse");
    tap(&mut app, 2);
    tap(&mut app, 2);
    assert_eq!((app.session.tool_id(), count(&app)), ("ellipse", 1));
    // The switches added no undo step: undo still takes the rectangle away, and three fingers redo it.
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(count(&app), 0);
    tap(&mut app, 3);
    assert_eq!(count(&app), 1, "three fingers redo in Touch too");
    // Presentation Mode runs neither.
    app.ui.screen_mode = 3;
    frame(&mut app, &ctx, vec![]);
    tap(&mut app, 2);
    assert_eq!(app.session.tool_id(), "ellipse", "Presentation Mode: no switch");
    app.ui.screen_mode = 0;
    // Enable Touch Gestures off: no switch.
    app.session.prefs.touch_gestures = false;
    app.select_tool("selection");
    frame(&mut app, &ctx, vec![]);
    tap(&mut app, 2);
    assert_eq!(app.session.tool_id(), "selection", "off: no switch");
    app.session.prefs.touch_gestures = true;
    // Another workspace: two fingers undo again and switch no tool.
    crate::workspaces::switch(&mut app, crate::workspaces::ESSENTIALS).unwrap();
    app.select_tool("rectangle");
    frame(&mut app, &ctx, vec![]);
    let before = count(&app);
    tap(&mut app, 2);
    assert_eq!(app.session.tool_id(), "rectangle");
    assert_eq!(count(&app), before - 1, "Essentials: undone");
}

/// Palm rejection: once a pen has been seen, a finger's drag on the canvas pans the view with any tool and draws
/// nothing; the pen still draws.
#[test]
fn a_finger_after_a_pen_pans_and_draws_nothing() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("rectangle");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let count = |app: &VectorcraftApp| app.session.active().unwrap().doc.layers[0].children().unwrap().len();
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let drag = |app: &mut VectorcraftApp, a: Pos2, b: Pos2| {
        for ev in
            [egui::Event::PointerMoved(a), button(a, true), egui::Event::PointerMoved(a.lerp(b, 0.5)), egui::Event::PointerMoved(b), button(b, false)]
        {
            frame(app, &ctx, vec![ev]);
        }
        frame(app, &ctx, vec![]);
    };
    let c = app.canvas_view().unwrap().rect.center();
    let origin = |app: &VectorcraftApp| app.canvas_view().unwrap().to_screen(Point::ZERO);
    crate::touch::set_source(crate::touch::Source::Pen);
    crate::touch::set_source(crate::touch::Source::Finger);
    let before = origin(&app);
    drag(&mut app, c, c + vec2(60.0, 40.0));
    assert_eq!(count(&app), 0, "the finger drew nothing");
    assert!(origin(&app) != before, "the finger panned the view");
    crate::touch::set_source(crate::touch::Source::Pen);
    drag(&mut app, c, c + vec2(60.0, 40.0));
    assert_eq!(count(&app), 1, "the pen draws");
    crate::touch::set_pen_seen(false);
    crate::touch::set_source(crate::touch::Source::Mouse);
}

/// Switch Selection and Drawing Modes from the command: Pencil when no drawing tool was chosen yet,
/// a view tool is left for Selection without becoming the drawing tool, and every selection tool
/// switches to drawing mode.
#[test]
fn switch_selection_and_drawing_modes_command() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    assert!(app.ui.touch_drawing_tool.is_none());
    app.select_tool("selection");
    let r = app.run(crate::touch::TOGGLE_MODE, json!({})).unwrap();
    assert_eq!((r, app.session.tool_id()), (json!({"tool": "pencil"}), "pencil"), "no drawing tool chosen yet: Pencil");
    app.select_tool("hand");
    assert_eq!(app.run(crate::touch::TOGGLE_MODE, json!({})).unwrap(), json!({"tool": "selection"}));
    assert_eq!(app.run(crate::touch::TOGGLE_MODE, json!({})).unwrap(), json!({"tool": "pencil"}), "the Hand tool is no drawing tool");
    app.select_tool("pen");
    for id in ["directSelection", "groupSelection", "magicWand", "lasso"] {
        app.select_tool(id);
        assert_eq!(app.run(crate::touch::TOGGLE_MODE, json!({})).unwrap(), json!({"tool": "pen"}), "{id}");
    }
}

/// Select Last Selection Tool: the Selection tool before any selection tool is chosen, then the
/// one of Selection, Direct Selection and Group Selection chosen last; Magic Wand and Lasso don't
/// count. Running it again keeps that tool, and it changes no art, selection or undo history.
#[test]
fn select_last_selection_tool_command() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap()["id"].clone();
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    let last = |app: &mut VectorcraftApp| app.run("tool.selectLastSelection", json!({})).unwrap();
    let state = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        (st.doc.clone(), st.selection.clone(), st.history.undo.len())
    };
    app.select_tool("pen");
    let before = state(&app);
    assert_eq!((last(&mut app), app.session.tool_id()), (json!({"tool": "selection"}), "selection"), "none chosen yet: Selection");
    for id in ["directSelection", "groupSelection", "selection"] {
        app.select_tool(id);
        app.select_tool("pen");
        assert_eq!(last(&mut app), json!({"tool": id}), "{id}");
    }
    app.select_tool("directSelection");
    for other in ["magicWand", "lasso", "rectangle", "hand"] {
        app.select_tool(other);
    }
    assert_eq!(last(&mut app), json!({"tool": "directSelection"}), "Magic Wand and Lasso are not remembered");
    assert_eq!(last(&mut app), json!({"tool": "directSelection"}), "again: the same tool, no cycling");
    assert!(state(&app) == before, "no art, selection or undo step changes");
}

/// The box-drawing shape tools show the bounding box of the shape just drawn (#5477). A drag of
/// its bottom-right handle with the tool still active scales that shape, as with the Selection
/// tool, rather than drawing a second shape from the handle.
#[test]
fn a_shape_tool_scales_the_shape_just_drawn_by_its_bounding_box_handle() {
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    for tool in ["rectangle", "roundedRectangle", "ellipse", "polygon", "star"] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        app.select_tool(tool);
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        let drag = |app: &mut VectorcraftApp, a: Pos2, b: Pos2| {
            for ev in [
                egui::Event::PointerMoved(a),
                button(a, true),
                egui::Event::PointerMoved(a.lerp(b, 0.5)),
                egui::Event::PointerMoved(b),
                button(b, false),
            ] {
                frame(app, &ctx, vec![ev]);
            }
            frame(app, &ctx, vec![]);
        };
        let xf = app.canvas_view().unwrap();
        drag(&mut app, xf.to_screen(Point::new(150.0, 120.0)), xf.to_screen(Point::new(210.0, 170.0)));
        let objects = |app: &VectorcraftApp| {
            let mut n = 0;
            app.session.active().unwrap().doc.walk(|node| n += usize::from(node.path_data().is_some()));
            n
        };
        assert_eq!(objects(&app), 1, "{tool}: the drag draws one shape");
        let before = app.selection_box().unwrap_or_else(|| panic!("{tool}: the shape just drawn shows its box"));
        // The bottom-right handle, dragged 40 pt along the box's width and 30 pt along its height
        // (a polygon's or star's box turns with the shape).
        let (corner, to) = (Point::new(before.rect.x1, before.rect.y1), Point::new(before.rect.x1 + 40.0, before.rect.y1 + 30.0));
        drag(&mut app, xf.to_screen(before.to_doc() * corner), xf.to_screen(before.to_doc() * to));
        let after = app.selection_box().unwrap_or_else(|| panic!("{tool}: the shape stays selected"));
        let label = app.session.active().and_then(|st| st.history.undo.last().map(|e| e.label.clone()));
        assert_eq!(objects(&app), 1, "{tool}: no second shape, last step {label:?}");
        assert!(
            (after.rect.width() - before.rect.width() - 40.0).abs() < 0.5 && (after.rect.height() - before.rect.height() - 30.0).abs() < 0.5,
            "{tool}: {:?} -> {:?}, last step {label:?}",
            before.rect,
            after.rect
        );
        assert_eq!(label.as_deref(), Some("Scale"), "{tool}");
    }
}

#[test]
fn cmd_with_another_tool_drags_with_the_selection_tool_used_last() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap()["id"].as_u64().unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let xf = app.canvas_view().unwrap();
    let cmd_frame = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let events = std::iter::once(egui::Event::ModifiersChanged(egui::Modifiers::COMMAND)).chain(events).collect();
        let raw = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| show(app, ui));
        out.textures_delta.clear();
    };
    let button =
        |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::COMMAND };
    // A Cmd drag from `a` to `b` with the Pen tool; → the tool that did it.
    let cmd_drag = |app: &mut VectorcraftApp, a: Pos2, b: Pos2| {
        app.select_tool("pen");
        cmd_frame(app, vec![egui::Event::PointerMoved(a), button(a, true)]);
        let used = app.session.tool_id().to_string();
        cmd_frame(app, vec![egui::Event::PointerMoved(b)]);
        cmd_frame(app, vec![button(b, false)]);
        assert_eq!(app.session.tool_id(), "pen", "back to the Pen tool");
        used
    };
    let bounds = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
    // Direct Selection used last: the drag moves the rectangle's bottom-right corner only (once
    // the rectangle isn't selected whole, which would move all its anchors).
    app.select_tool("directSelection");
    app.session.execute("select.none", &json!({})).unwrap();
    let corner = xf.to_screen(Point::new(200.0, 150.0));
    assert_eq!(cmd_drag(&mut app, corner, corner + vec2(20.0, 20.0)), "directSelection");
    let b = bounds(&app);
    assert_eq!((b.x0, b.y0), (100.0, 100.0));
    assert!((b.x1 - xf.to_doc(corner + vec2(20.0, 20.0)).x).abs() < 1e-6, "{b:?}");
    // Group Selection, then Selection: each is the one used.
    app.select_tool("groupSelection");
    let inside = xf.to_screen(Point::new(130.0, 120.0));
    assert_eq!(cmd_drag(&mut app, inside, inside), "groupSelection");
    app.select_tool("selection");
    assert_eq!(cmd_drag(&mut app, inside, inside), "selection");
}

/// The bounds of the paths in the active document. Each of them has to have a fill or a stroke that draws.
fn drawn_paths(app: &VectorcraftApp) -> Vec<Rect> {
    let mut found = vec![];
    app.session.active().unwrap().doc.walk(|n| {
        if n.path_data().is_some() {
            assert!(n.appearance.has_drawn_fill() || n.appearance.has_drawn_stroke(), "a path draws nothing: {:?}", n.geometric_bounds());
            found.extend(n.geometric_bounds());
        }
    });
    found
}

/// A primary button event at `pos` with `modifiers` held.
fn primary(pos: Pos2, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers }
}

/// A press or release of Space.
fn space_key(pressed: bool) -> egui::Event {
    egui::Event::Key { key: egui::Key::Space, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE }
}

#[test]
fn space_waits_for_a_drag_by_default() {
    let (mut app, ctx, xf) = rectangle_tool();
    let at = xf.rect.center();
    let delta = vec2(40.0, -20.0);
    let start = at + delta;
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at), space_key(true)]);
    let before = app.canvas_view().unwrap();
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(start)]);
    assert_eq!(app.canvas_view().unwrap().center, before.center, "holding Space alone does not pan");
    app_step(&mut app, &ctx, vec![primary(start, true, egui::Modifiers::NONE)]);
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(start + delta)]);
    app_step(&mut app, &ctx, vec![primary(start + delta, false, egui::Modifiers::NONE)]);
    let moved = app.canvas_view().unwrap();
    assert!((moved.center - (before.center - before.unmap_vec(delta))).length() < 1e-6, "dragging pans the view by the distance dragged");
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at), space_key(false)]);
    assert_eq!(app.canvas_view().unwrap().center, moved.center, "pointer motion after release leaves the view still");
    assert!(drawn_paths(&app).is_empty(), "the temporary Hand gesture does not draw with the active tool");
}

#[test]
fn holding_space_pans_with_pointer_motion_alone() {
    let (mut app, ctx, xf) = rectangle_tool();
    app.run("prefs.set", json!({"key": "panWithSpaceWithoutClick", "value": true})).unwrap();
    let at = xf.rect.center();
    let delta = vec2(40.0, -20.0);
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
    let before = app.canvas_view().unwrap();
    app_step(&mut app, &ctx, vec![space_key(true)]);
    assert_eq!(app.canvas_view().unwrap().center, before.center);
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at + delta)]);
    let moved = app.canvas_view().unwrap();
    assert!((moved.center - (before.center - before.unmap_vec(delta))).length() < 1e-6, "the view follows the pointer");
    assert_eq!(moved.zoom, before.zoom);
    assert_eq!(app.session.tool_id(), "rectangle");

    app_step(&mut app, &ctx, vec![space_key(false), egui::Event::PointerMoved(at)]);
    assert_eq!(app.canvas_view().unwrap().center, moved.center);
    assert!(drawn_paths(&app).is_empty());

    app_step(&mut app, &ctx, vec![space_key(true)]);
    app_step(&mut app, &ctx, vec![egui::Event::PointerGone]);
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at + delta)]);
    assert_eq!(app.canvas_view().unwrap().center, moved.center, "re-entering the canvas starts at the new pointer position");
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at + delta * 2.0)]);
    assert!((app.canvas_view().unwrap().center - (moved.center - moved.unmap_vec(delta))).length() < 1e-6, "panning resumes after re-entry");
    app_step(&mut app, &ctx, vec![space_key(false)]);
}

#[test]
fn space_pointer_pan_resets_its_anchor_outside_the_canvas_and_with_modifiers() {
    for modifiers in [egui::Modifiers::SHIFT, egui::Modifiers::CTRL, egui::Modifiers::ALT, egui::Modifiers::COMMAND] {
        let (mut app, ctx, xf) = rectangle_tool();
        app.run("prefs.set", json!({"key": "panWithSpaceWithoutClick", "value": true})).unwrap();
        let at = xf.rect.center();
        let delta = vec2(20.0, 10.0);
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at), space_key(true)]);
        let before = app.canvas_view().unwrap();
        app_step(&mut app, &ctx, vec![egui::Event::ModifiersChanged(modifiers), egui::Event::PointerMoved(at + delta)]);
        assert_eq!(app.canvas_view().unwrap().center, before.center, "modified Space does not pan: {modifiers:?}");
        app_step(&mut app, &ctx, vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
        assert_eq!(app.canvas_view().unwrap().center, before.center, "clearing modifiers starts a new anchor");
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(Pos2::new(-10.0, -10.0))]);
        assert_eq!(app.canvas_view().unwrap().center, before.center, "outside the canvas does not pan");
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
        assert_eq!(app.canvas_view().unwrap().center, before.center, "returning starts a new anchor");
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at + delta)]);
        assert!((app.canvas_view().unwrap().center - (before.center - before.unmap_vec(delta))).length() < 1e-6);
        app_step(&mut app, &ctx, vec![space_key(false)]);
        assert!(drawn_paths(&app).is_empty());
    }
}

/// A tool drag ends with the modifiers held when its button went up. Shift let go after the
/// release in the same frame still constrains the Rectangle tool's rectangle to a square, Shift
/// pressed after the release does not constrain it, and Alt held only at the release draws it
/// from its center.
#[test]
fn tool_drag_ends_with_the_modifiers_of_its_button_release() {
    let draw = |held: egui::Modifiers, after: egui::Modifiers| {
        let (mut app, ctx, xf) = rectangle_tool();
        let (from, to) = (xf.to_screen(Point::new(100.0, 100.0)), xf.to_screen(Point::new(160.0, 130.0)));
        let none = egui::Modifiers::NONE;
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(from)]);
        app_step(&mut app, &ctx, vec![primary(from, true, none)]);
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
        app_step(
            &mut app,
            &ctx,
            vec![egui::Event::PointerMoved(to), egui::Event::ModifiersChanged(held), primary(to, false, held), egui::Event::ModifiersChanged(after)],
        );
        app_step(&mut app, &ctx, vec![egui::Event::ModifiersChanged(none)]);
        let paths = drawn_paths(&app);
        assert_eq!(paths.len(), 1, "the drag draws one rectangle");
        paths[0]
    };
    let near = |a: f64, b: f64| (a - b).abs() < 1e-3;
    let r = draw(egui::Modifiers::SHIFT, egui::Modifiers::NONE);
    assert!(near(r.width(), r.height()), "Shift held at the release draws a square: {r:?}");
    let r = draw(egui::Modifiers::NONE, egui::Modifiers::SHIFT);
    assert!(near(r.width(), 60.0) && near(r.height(), 30.0), "Shift pressed after the release does not constrain: {r:?}");
    let r = draw(egui::Modifiers::ALT, egui::Modifiers::NONE);
    assert!(near(r.width(), 120.0) && near(r.x0, 40.0), "Alt held at the release draws from the center: {r:?}");
}

/// Shift pressed only in the frame of a tool drag's release, with the pointer held still since
/// the drag's last frame, still constrains the Rectangle tool's rectangle to a square.
#[test]
fn shift_pressed_at_a_still_release_constrains_the_tool_drag() {
    let (mut app, ctx, xf) = rectangle_tool();
    let (from, to) = (xf.to_screen(Point::new(100.0, 100.0)), xf.to_screen(Point::new(160.0, 130.0)));
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(from), primary(from, true, egui::Modifiers::NONE)]);
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(to)]);
    app_step(&mut app, &ctx, vec![egui::Event::ModifiersChanged(egui::Modifiers::SHIFT), primary(to, false, egui::Modifiers::SHIFT)]);
    app_step(&mut app, &ctx, vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
    let paths = drawn_paths(&app);
    assert_eq!(paths.len(), 1, "the drag draws one rectangle");
    assert!((paths[0].width() - paths[0].height()).abs() < 1e-3, "Shift pressed at a still release draws a square: {:?}", paths[0]);
}

/// The move in the frame of a tool drag's release counts for the drag: the Rectangle tool's last
/// move sizes the rectangle, and with Space held through the release it moves the rectangle
/// instead, at the size the drag had before that move.
#[test]
fn the_move_of_a_releasing_frame_counts_for_the_tool_drag() {
    let draw = |space: bool| {
        let (mut app, ctx, xf) = rectangle_tool();
        let (from, to) = (xf.to_screen(Point::new(100.0, 100.0)), xf.to_screen(Point::new(160.0, 130.0)));
        let none = egui::Modifiers::NONE;
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(from), primary(from, true, none)]);
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
        if space {
            app_step(&mut app, &ctx, vec![space_key(true)]);
        }
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(to), primary(to, false, none)]);
        app_step(&mut app, &ctx, if space { vec![space_key(false)] } else { vec![] });
        let paths = drawn_paths(&app);
        assert_eq!(paths.len(), 1, "the drag draws one rectangle");
        paths[0]
    };
    assert_eq!(draw(false), Rect::new(100.0, 100.0, 160.0, 130.0), "the last move sizes the rectangle");
    assert_eq!(draw(true), Rect::new(130.0, 115.0, 160.0, 130.0), "with Space held through the release the last move moves it");
}

/// How many times each frame of `steps` builds the menus' states again, with the Selection tool and a 60 × 30
/// rectangle at (100, 100) selected and the pointer resting over its middle (`steps` gets that point). The menus are
/// also built again when a process-wide catalog changes, so the fonts and plug-ins are held steady against tests
/// running alongside for the whole run, and the steps run again on a new app, at most 20 times, until the other
/// catalogs held still through them.
fn selection_tool_rebuilds(steps: impl Fn(Pos2, &craft::behavior::CanvasView) -> Vec<Vec<egui::Event>>) -> (VectorcraftApp, Vec<u64>) {
    let fonts = vectorcraft_text::FontDb::global();
    let _steady = (vectorcraft_text::test_fonts::steady_fonts(fonts), vectorcraft_plugins::steady::steady_plugins());
    let catalogs = || {
        (
            crate::menus::plugin_revision(),
            fonts.generation(),
            fonts.installed_fonts_ready(),
            crate::scripts_menu::revision(),
            crate::dialogs::proof_setup::saved_revision(),
        )
    };
    let run = || {
        let (mut app, ctx, xf) = rectangle_tool();
        let id = app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 60, "height": 30})).unwrap()["id"].as_u64().unwrap();
        app.select_tool("selection");
        app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
        let from = xf.to_screen(Point::new(130.0, 115.0));
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(from)]);
        for _ in 0..2 {
            app_step(&mut app, &ctx, vec![]);
        }
        let mut rebuilt = vec![];
        for events in steps(from, &xf) {
            let before = app.menu_rebuilds();
            app_step(&mut app, &ctx, events);
            rebuilt.push(app.menu_rebuilds() - before);
        }
        (app, rebuilt)
    };
    (0..20)
        .find_map(|_| {
            let before = catalogs();
            let out = run();
            (catalogs() == before).then_some(out)
        })
        .unwrap_or_else(|| panic!("tests running alongside kept changing the font and plug-in catalogs"))
}

/// A Selection tool move builds the menus' states again once, for the release that commits it. Its press lands on the
/// canvas, and the frame the move begins in and the frames of its previews, which change the document's revision, keep
/// them.
#[test]
fn a_selection_move_rebuilds_the_menus_for_its_release_only() {
    let none = egui::Modifiers::NONE;
    let (app, rebuilt) = selection_tool_rebuilds(|from, xf| {
        let to = xf.to_screen(Point::new(170.0, 135.0));
        let mut steps = vec![vec![primary(from, true, none)]];
        steps.extend((1..=8).map(|i| vec![egui::Event::PointerMoved(from.lerp(to, i as f32 / 8.0))]));
        steps.push(vec![primary(to, false, none)]);
        steps.extend([vec![], vec![], vec![]]);
        steps
    });
    assert_eq!(drawn_paths(&app), vec![Rect::new(140.0, 120.0, 200.0, 150.0)], "the drag moves the rectangle");
    assert_eq!(rebuilt[..9].iter().sum::<u64>(), 0, "the press and the 8 moves keep the menus: {rebuilt:?}");
    assert_eq!(rebuilt.iter().sum::<u64>(), 1, "the release that commits the move rebuilds them once: {rebuilt:?}");
}

/// A click on the selected rectangle that leaves it where it was, and F20 pressed and released with no field or dialog
/// taking it and no command on it, change nothing the menus show: no frame builds the menus' states again.
#[test]
fn a_canvas_click_that_changes_nothing_keeps_the_menus() {
    let none = egui::Modifiers::NONE;
    let f20 = |pressed| egui::Event::Key { key: egui::Key::F20, physical_key: None, pressed, repeat: false, modifiers: none };
    let (app, rebuilt) = selection_tool_rebuilds(|from, _| {
        vec![vec![primary(from, true, none)], vec![primary(from, false, none)], vec![f20(true)], vec![f20(false)], vec![], vec![]]
    });
    assert_eq!(drawn_paths(&app), vec![Rect::new(100.0, 100.0, 160.0, 130.0)], "the click leaves the rectangle where it was");
    assert_eq!(app.session.active().map(|d| d.selection.objects.len()), Some(1), "the rectangle stays selected");
    assert_eq!(rebuilt, [0; 6], "rebuilds in each frame: press, release, a key press and release, 2 idle");
}

impl Unselected {
    fn selected(&self) -> usize {
        self.app.session.active().map_or(0, |d| d.selection.objects.len())
    }
}

/// A click on the canvas that selects an object builds the menus' states again in the first frame with no input after
/// it: the frames of its press and its release keep them.
#[test]
fn a_click_that_selects_rebuilds_the_menus_in_the_first_frame_without_input() {
    if !crate::testing::in_own_process("canvas::tests::a_click_that_selects_rebuilds_the_menus_in_the_first_frame_without_input") {
        return;
    }
    let mut w = Unselected::new();
    assert_eq!(w.click(), [0, 0], "rebuilds in the frames of the press and the release");
    assert_eq!(w.selected(), 1, "the click selects the rectangle");
    assert!(!w.group_on(), "the states are from before the click");
    assert_eq!(w.frame(vec![]), 1, "the frame with no input after the click rebuilds them once");
    assert!(w.group_on(), "the states follow the selection");
    assert_eq!(w.frame(vec![]), 0, "the next one keeps them");
}

/// A shortcut pressed in the frame right after a click that selects runs on the new selection: that frame builds the
/// menus' states again before it reads the key.
#[test]
fn a_shortcut_right_after_a_click_sees_the_new_selection() {
    if !crate::testing::in_own_process("canvas::tests::a_shortcut_right_after_a_click_sees_the_new_selection") {
        return;
    }
    let mut w = Unselected::new();
    assert_eq!(w.click(), [0, 0], "rebuilds in the frames of the press and the release");
    let modifiers = craft::keymap::Mods::CMD.to_egui(crate::keymap::platform());
    let key = egui::Event::Key { key: egui::Key::G, physical_key: Some(egui::Key::G), pressed: true, repeat: false, modifiers };
    assert_eq!(w.frame(vec![key]), 1, "the frame of the key press rebuilds them");
    w.frame(vec![]);
    let st = w.app.session.active().unwrap();
    let kind = st.selection.objects.first().and_then(|&id| st.doc.node(id)).map(|n| &n.kind);
    assert!(matches!(kind, Some(NodeKind::Group { .. })), "the shortcut grouped the rectangle the click selected");
}

/// A pointer that keeps moving after a click that selects holds the menus' states back for two frames, the release's
/// and the first move's. The next frame builds them again, whatever its input.
#[test]
fn a_moving_pointer_holds_the_menus_back_for_two_frames() {
    if !crate::testing::in_own_process("canvas::tests::a_moving_pointer_holds_the_menus_back_for_two_frames") {
        return;
    }
    let mut w = Unselected::new();
    assert_eq!(w.click(), [0, 0], "rebuilds in the frames of the press and the release");
    let moves = [1.0, 2.0, 3.0, 4.0].map(|by| w.frame(w.moved(by)));
    assert_eq!(moves, [0, 1, 0, 0], "rebuilds in the frames of the moves");
    assert!(w.group_on(), "the states follow the selection");
}

/// A press and a secondary button's release read the menus' states in their own frame: either can open a menu or run a
/// button's command.
#[test]
fn a_press_and_a_secondary_release_rebuild_the_menus_at_once() {
    if !crate::testing::in_own_process("canvas::tests::a_press_and_a_secondary_release_rebuild_the_menus_at_once") {
        return;
    }
    use egui::PointerButton::{Primary, Secondary};
    let mut w = Unselected::new();
    w.click();
    assert_eq!(w.frame(vec![w.button(Primary, true)]), 1, "the next press rebuilds them");
    assert!(w.group_on(), "the press finds the states of the selection");

    let mut w = Unselected::new();
    w.frame(vec![w.button(Secondary, true)]);
    w.app.session.execute("select.all", &json!({})).unwrap();
    assert_eq!(w.frame(vec![w.button(Secondary, false)]), 1, "the secondary release rebuilds them");
    assert!(w.group_on());
    assert!(w.app.ui.context_menu_at.is_some(), "the canvas's context menu is open");
    w.app.session.execute("select.none", &json!({})).unwrap();
    assert_eq!(w.frame(w.moved(1.0)), 1, "the frames of an open menu rebuild them, its moves included");
}

/// A frame that only moves the pointer rebuilds the menus' states at once while a key is held, which a hold shortcut
/// runs from on time alone, while another window has the keyboard and while the command palette is open.
#[test]
fn a_held_key_and_an_open_palette_rebuild_the_menus_at_once() {
    if !crate::testing::in_own_process("canvas::tests::a_held_key_and_an_open_palette_rebuild_the_menus_at_once") {
        return;
    }
    let key = |pressed| egui::Event::Key { key: egui::Key::F20, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    let mut w = Unselected::new();
    w.frame(vec![key(true)]);
    w.app.session.execute("select.all", &json!({})).unwrap();
    assert_eq!(w.frame(w.moved(1.0)), 1, "a move while F20 is held");
    w.frame(vec![key(false)]);
    w.app.session.execute("select.none", &json!({})).unwrap();
    assert_eq!(w.frame(w.moved(2.0)), 0, "a move with no key held waits");

    // Another window of the app has the keyboard, and its keys are not in the main window's input.
    let mut w = Unselected::new();
    w.app.session.execute("select.all", &json!({})).unwrap();
    assert_eq!(w.host_frame(egui::RawInput { events: w.moved(1.0), focused: false, ..Default::default() }), 1, "a move without the keyboard");

    let mut w = Unselected::new();
    w.app.ui.palette_open = true;
    assert_eq!(w.frame(w.moved(1.0)), 1, "a move as the palette opens");
}

/// An edit of one object renders the canvas again only where it changed, into its texture; a
/// change of the view renders all of it.
#[test]
fn an_edit_renders_only_its_part_of_the_canvas() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width":400,"height":300})).unwrap();
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    app.canvas.worker_started = true; // every frame on this thread, however long it takes
    let id = app.run("shape.rectangle", json!({"x":50,"y":50,"width":40,"height":30})).unwrap()["id"].as_u64().unwrap();
    app.run("shape.rectangle", json!({"x":250,"y":200,"width":40,"height":30})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    // Where the canvas texture changed in a frame, and how much of it.
    let canvas = |app: &VectorcraftApp, mut delta: egui::TexturesDelta| {
        let tex = app.canvas.texture.as_ref().map(|t| t.id());
        let set = delta.set.iter().find(|(t, _)| tex == Some(**t)).and_then(|(_, d)| d.last()).map(|d| (d.pos, d.image.size()));
        delta.clear();
        set
    };
    let (_, delta) = frame_output(&mut app, &ctx);
    assert!(canvas(&app, delta).is_some_and(|(pos, _)| pos.is_none()), "the first frame renders all of it");
    app.run("paint.setFill", json!({"color": "#ff0000", "ids": [id]})).unwrap();
    let (_, delta) = frame_output(&mut app, &ctx);
    let (pos, size) = canvas(&app, delta).expect("the edit shows");
    let whole = app.canvas.key.as_ref().map(|k| (k.w as usize, k.h as usize)).unwrap();
    assert!(pos.is_some() && size[0] * size[1] * 10 < whole.0 * whole.1, "a small part of it: {pos:?} {size:?} of {whole:?}");
    // An edit with other render options than the frame shown's renders all of it.
    app.session.prefs.pattern_tile_edge_color = "#ff00ff".into();
    app.run("paint.setFill", json!({"color": "#00ff00", "ids": [id]})).unwrap();
    let (_, delta) = frame_output(&mut app, &ctx);
    assert!(canvas(&app, delta).is_some_and(|(pos, _)| pos.is_none()), "other options render all of it");
    app.run("view.setZoom", json!({"zoom": 2})).unwrap();
    let (_, delta) = frame_output(&mut app, &ctx);
    assert!(canvas(&app, delta).is_some_and(|(pos, _)| pos.is_none()), "a new view renders all of it");
}

/// An idle canvas whose proof device could not be read while it drew wakes up to look for it again.
#[test]
fn an_idle_canvas_looks_again_for_a_proof_device_that_failed() {
    if !crate::testing::in_own_process("canvas::tests::an_idle_canvas_looks_again_for_a_proof_device_that_failed") {
        return;
    }
    keeping_color_settings(an_idle_canvas_with_a_failing_proof_device);
}

fn an_idle_canvas_with_a_failing_proof_device() {
    use std::time::Duration;
    use vectorcraft_color::cms;
    const INTERVAL: Duration = Duration::from_secs(5);
    let dir = vectorcraft_testkit::TempDir::new("canvas-proof-device");
    let name = "Canvas Press";
    let path = dir.join("press.icc");
    std::fs::write(&path, crate::testing::named_cmyk_profile(name)).unwrap();
    cms::installed::use_folders(vec![dir.to_path_buf()]);
    assert!(cms::profile(name).is_some_and(|p| p.system));

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 80})).unwrap();
    app.canvas.worker_started = true; // every frame on this thread
    let ctx = crate::testing::ui_context();
    let mut time = 0.0;
    let mut wait = |app: &mut VectorcraftApp| {
        time += 1.0;
        let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect, time: Some(time), ..Default::default() }, |ui| show(app, ui));
        out.textures_delta.clear();
        out.viewport_output[&egui::ViewportId::ROOT].repaint_delay
    };
    for _ in 0..3 {
        wait(&mut app);
    }
    assert!(wait(&mut app) > INTERVAL, "nothing is waited for");
    std::fs::remove_file(path).unwrap();
    let mut view = vectorcraft_render::proof::view();
    view.setup.target = cms::ProofTarget::Cmyk(name.into());
    view.proof_colors = true;
    vectorcraft_render::proof::set_view(view);
    // What sets the proof view in the app counts up the documents' revisions, so that they are drawn again.
    app.session.active_mut().unwrap().revision += 1;
    assert_eq!(cms::installed::retry_after(), None, "the device was not read yet");
    let delay = wait(&mut app);
    assert!(cms::installed::retry_after().is_some(), "drawing found that it is gone");
    assert!(delay <= INTERVAL, "{delay:?}");
    vectorcraft_render::proof::set_view(Default::default());
    assert_eq!(cms::installed::retry_after(), None, "no proof needs it now");
}

/// An edit over art that a part of the canvas would draw with other pixels than the whole canvas
/// does ([`vectorcraft_render::FrameStats::view_sized`]) renders all of it, on this thread too,
/// and shows what a fresh renderer draws: a blur cropped to the view, which the frame shown drew,
/// and an inner glow that fits the view but not the part the edit changed.
#[test]
fn an_edit_over_art_drawn_for_the_frames_size_renders_all_of_it() {
    keeping_color_settings(an_edit_over_art_drawn_for_the_frames_size);
}

fn an_edit_over_art_drawn_for_the_frames_size() {
    for cropped in [true, false] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.ui.task_bar = false;
        app.ui.view.rulers = false;
        app.canvas.worker_started = true; // every frame on this thread, however long it takes
        app.canvas.renderer.threads = 2;
        let (rect, effect) = if cropped {
            (json!({"x": 0, "y": 0, "width": 400, "height": 300}), json!({"effect": "blur.gaussian", "params": {"radius": 8}}))
        } else {
            (json!({"x": 150, "y": 110, "width": 100, "height": 80}), json!({"effect": "stylize.innerGlow", "params": {"blur": 8}}))
        };
        let art = app.run("shape.rectangle", rect).unwrap()["id"].clone();
        let mut effect = effect;
        effect["ids"] = json!([art]);
        app.run("effect.apply", effect).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 145, "y": 105, "width": 10, "height": 10})).unwrap()["id"].clone();
        let outside = app.run("shape.rectangle", json!({"x": 5000, "y": 5000, "width": 10, "height": 10})).unwrap()["id"].clone();
        app.run("select.none", json!({})).unwrap();
        let ctx = crate::testing::ui_context();
        shapes(&mut app, &ctx);
        // A new view: the next frame renders whole.
        if let Some(vm) = app.view_mut() {
            (vm.zoom, vm.center) = if cropped { (16.0, Point::new(150.0, 110.0)) } else { (1.5, Point::new(200.0, 150.0)) };
        }
        // Where the canvas texture changed in a frame, and its pixels there.
        let canvas = |app: &VectorcraftApp, mut delta: egui::TexturesDelta| {
            let tex = app.canvas.texture.as_ref().map(|t| t.id());
            let set = delta.set.iter().find(|(t, _)| tex == Some(**t)).and_then(|(_, d)| d.last()).map(|d| {
                let egui::ImageData::Color(img) = &d.image;
                (d.pos, img.pixels.clone())
            });
            delta.clear();
            set
        };
        let (_, delta) = frame_output(&mut app, &ctx);
        assert!(canvas(&app, delta).is_some_and(|(pos, _)| pos.is_none()), "the first frame renders all of it");
        assert_eq!(app.canvas.renderer.stats.view_sized > 0, cropped, "the frame shown drew art for its size: {cropped}");
        assert_eq!(app.canvas.whole_frames, cropped, "the frame records whether its art depends on its size");
        app.run("paint.setFill", json!({"color": "#00ff00", "ids": [outside]})).unwrap();
        let (_, delta) = frame_output(&mut app, &ctx);
        assert!(canvas(&app, delta).is_none(), "an edit outside the view does not upload a new canvas");
        app.run("paint.setFill", json!({"color": "#ff0000", "ids": [id]})).unwrap();
        let (_, delta) = frame_output(&mut app, &ctx);
        let (pos, edited) = canvas(&app, delta).expect("the edit shows");
        assert!(pos.is_none(), "the edit renders all of it, cropped: {cropped}");
        assert_eq!(app.canvas.whole_frames, cropped, "the replacement records its own render stats");
        app.canvas.renderer = vectorcraft_render::Renderer::new();
        app.canvas.renderer.threads = 2;
        app.canvas.key = None;
        let (_, delta) = frame_output(&mut app, &ctx);
        let fresh = canvas(&app, delta).map(|(_, px)| px);
        assert!(fresh.as_ref() == Some(&edited), "what a fresh renderer draws, cropped {cropped}: {}", differing(&edited, fresh.as_deref()));
    }
}

/// On a display of 2 pixels a point, a canvas whose corner falls between device pixels still draws
/// its art's frame on whole device pixels at its own size, so each frame pixel covers one device
/// pixel and a stroke's edges stay sharp instead of spreading over two device pixels.
#[test]
fn the_art_lands_on_whole_device_pixels() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width":400,"height":300})).unwrap();
    app.canvas.worker_started = true; // every frame on this thread
    let ctx = crate::testing::ui_context();
    ctx.set_pixels_per_point(2.0);
    let mut shapes = vec![];
    // The first frame sets the pixels a point, the second draws at them.
    for _ in 0..2 {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(pos2(31.3, 19.7), vec2(800.3, 600.35))), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| show(&mut app, ui));
        out.textures_delta.clear();
        shapes = flat_shapes(out.shapes);
    }
    let ppp = ctx.pixels_per_point();
    assert_eq!(ppp, 2.0);
    let rect = app.canvas_view().unwrap().rect;
    let off_grid = |c: f32| ((c * ppp) - (c * ppp).round()).abs() > 0.01;
    assert!(off_grid(rect.min.x) || off_grid(rect.min.y), "the canvas {rect:?} starts between device pixels");
    let tex = app.canvas.texture.as_ref().expect("a rendered frame");
    let (tid, size) = (tex.id(), tex.size());
    let drawn = shapes
        .iter()
        .find_map(|s| match s {
            Shape::Mesh(m) if m.texture_id == tid => Some(m.calc_bounds()),
            _ => None,
        })
        .expect("the frame is drawn");
    for (c, what) in [(drawn.min.x, "left"), (drawn.min.y, "top")] {
        assert!(!off_grid(c), "the frame's {what} edge {c} is not on a device pixel");
    }
    assert!((drawn.width() * ppp - size[0] as f32).abs() < 0.01, "{} device pixels across for {} frame pixels", drawn.width() * ppp, size[0]);
    assert!((drawn.height() * ppp - size[1] as f32).abs() < 0.01, "{} device pixels down for {} frame pixels", drawn.height() * ppp, size[1]);
}

/// A placed document's bitmap made in the background renders the canvas again only where the
/// objects showing its file are: both copies of the file are in the part rendered again. A change
/// of the fonts renders all of the canvas of a document that shows a placed document, so the fonts
/// are held steady from before the first frame: the app's background scan of the installed fonts
/// has finished, and no test running alongside changes them.
#[test]
fn a_ready_placed_document_bitmap_renders_only_its_part_of_the_canvas() {
    keeping_color_settings(a_ready_placed_bitmap);
}

fn a_ready_placed_bitmap() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width":400,"height":300})).unwrap();
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    app.canvas.worker_started = true; // every frame on this thread, however long it takes
    let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
    // A document of one 60 × 30 artboard with a rectangle, placed linked twice.
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 60, "height": 30})).unwrap();
    src.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 60, "height": 30})).unwrap();
    let dir = std::env::temp_dir().join(format!("vectorcraft-placed-redraw-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("card.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&src.active().unwrap().doc)).unwrap();
    let path = path.to_string_lossy().into_owned();
    let ids: Vec<u64> = [[60, 50], [140, 50]]
        .iter()
        .map(|at| {
            let r = app.session.execute("file.place", &json!({"path": path, "at": at})).unwrap();
            assert_eq!(r["linked"], true, "{r}");
            r["ids"][0].as_u64().unwrap()
        })
        .collect();
    app.run("shape.rectangle", json!({"x":250,"y":200,"width":40,"height":30})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    // Where the canvas texture changed in a frame, and how much of it.
    let canvas = |app: &VectorcraftApp, mut delta: egui::TexturesDelta| {
        let tex = app.canvas.texture.as_ref().map(|t| t.id());
        let set = delta.set.iter().find(|(t, _)| tex == Some(**t)).and_then(|(_, d)| d.last()).map(|d| (d.pos, d.image.size()));
        delta.clear();
        set
    };
    let (_, delta) = frame_output(&mut app, &ctx);
    assert!(canvas(&app, delta).is_some_and(|(pos, _)| pos.is_none()), "the first frame renders all of it");
    vectorcraft_testkit::wait_until("the placed document's bitmaps", || !vectorcraft_render::placed_document::busy());
    let (_, delta) = frame_output(&mut app, &ctx);
    let (pos, size) = canvas(&app, delta).expect("the bitmap shows");
    let [px, py] = pos.expect("a part of the canvas");
    let key = app.canvas.key.clone().unwrap();
    let view = Affine::translate((f64::from(key.w) / 2.0, f64::from(key.h) / 2.0))
        * Affine::rotate(key.rot.to_radians())
        * Affine::scale(key.zoom * f64::from(key.ppp))
        * Affine::translate((-key.cx, -key.cy));
    let doc = &app.session.active().unwrap().doc;
    for id in ids {
        let b = doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
        let [x0, y0, x1, y1] = vectorcraft_render::view_pixels(b, view, key.w, key.h).unwrap();
        let inside = x0 as usize >= px && y0 as usize >= py && x1 as usize <= px + size[0] && y1 as usize <= py + size[1];
        assert!(inside, "object {id} at {:?} in the part at {:?} of size {size:?}", [x0, y0, x1, y1], [px, py]);
    }
    assert!(size[0] * size[1] * 2 <= key.w as usize * key.h as usize, "a part of it: {size:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// In Overprint Preview, a frame drawn on this thread that shows the preview of a file placed in a
/// placed file asks for another frame within 30 ms, and the canvas shows the file once a worker has
/// read it. An edit without such a file asks for no frame that soon.
#[test]
fn a_frame_that_has_a_nested_file_read_asks_for_the_frame_that_shows_it() {
    keeping_color_settings(a_frame_that_has_a_nested_file_read);
}

fn a_frame_that_has_a_nested_file_read() {
    use std::time::Duration;
    use vectorcraft_doc::{Document, ImageBlob, LinkInfo, NodeId, PlacedDocument};

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width":400,"height":300})).unwrap();
    app.run("view.overprintPreview", json!({"on": true})).unwrap();
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    app.canvas.worker_started = true; // every frame on this thread, however long it takes
    let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
    // A file with a blue page, placed in a file that holds only a white preview of it.
    let dir = vectorcraft_testkit::temp_dir("canvas-nested-read");
    let path = dir.join("inner.vectorcraft");
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 60, "height": 30})).unwrap();
    let page = src.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 60, "height": 30})).unwrap()["id"].clone();
    src.execute("paint.setFill", &json!({"ids": [page], "color": "#0000ff"})).unwrap();
    std::fs::write(&path, vectorcraft_format::save_file(&src.active().unwrap().doc)).unwrap();
    let placed = |key: &str, path: &str, xf: Affine| PlacedDocument {
        link: LinkInfo::new(path),
        key: key.into(),
        bounding: false,
        page_box: Default::default(),
        width: 60.0,
        height: 30.0,
        xf,
        placement: Default::default(),
    };
    let white = craft_image_codecs::Image::from_raw(1, 1, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, vec![255; 4]);
    let png = craft_image_codecs::encode(&white.unwrap(), craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let mut preview = ImageBlob::new("image/png", png.to_vec());
    preview.proxy = Some(preview.bytes.clone());
    let mut file = Document::new(60.0, 30.0);
    file.layers.clear();
    file.images.insert("canvas-nested-inner".into(), preview);
    let inner = placed("canvas-nested-inner", &path.to_string_lossy(), Affine::IDENTITY);
    let art = Node::new(NodeId(1), NodeKind::PlacedDocument(Box::new(inner)));
    let outer = placed("canvas-nested-outer", "/art/outer.vectorcraft", Affine::translate((100.0, 100.0)));
    let blob = ImageBlob::new("application/json", b"canvas nested outer".to_vec());
    // The outer file is read already.
    vectorcraft_doc::placed_document::prime(&outer, blob.bytes.clone(), (file, art, craft_geom::Rect::new(0.0, 0.0, 60.0, 30.0)));

    let ctx = crate::testing::ui_context();
    // One frame: how long it waits for the next one, and whether it uploads blue art.
    let frame = |app: &mut VectorcraftApp| {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| show(app, ui));
        let tex = app.canvas.texture.as_ref().expect("a rendered frame").id();
        let blue = |c: &Color32| i32::from(c.b()) - i32::from(c.r()) > 60;
        let shown = out.textures_delta.set.iter().filter(|(t, _)| tex == **t).flat_map(|(_, d)| d).any(|d| {
            let egui::ImageData::Color(img) = &d.image;
            img.pixels.iter().any(blue)
        });
        out.textures_delta.clear();
        (out.viewport_output[&egui::ViewportId::ROOT].repaint_delay, shown)
    };
    // Puts `kind` in the document as an edit does.
    let add = |app: &mut VectorcraftApp, kind: NodeKind| {
        let st = app.session.active_mut().unwrap();
        let doc = std::sync::Arc::make_mut(&mut st.doc);
        if matches!(kind, NodeKind::PlacedDocument(_)) {
            doc.images.insert("canvas-nested-outer".into(), blob.clone());
        }
        let (id, layer) = (doc.alloc_id(), doc.layers[0].id);
        doc.insert(Some(layer), 0, Node::new(id, kind)).unwrap();
        st.revision += 1;
    };
    let idle = (0..120).any(|_| frame(&mut app).0 > Duration::from_secs(1));
    assert!(idle, "the canvas comes to rest");
    add(&mut app, NodeKind::Group { children: vec![], clip: false });
    let (plain, _) = frame(&mut app);
    add(&mut app, NodeKind::PlacedDocument(Box::new(outer)));
    // The worker can end the read before the frame ends. The next frame is asked for then too.
    let (delay, _) = frame(&mut app);
    assert!(delay <= Duration::from_millis(30) && delay < plain, "the nested file is read: {delay:?}, an edit without one: {plain:?}");
    vectorcraft_testkit::wait_until("the nested file's read", || !vectorcraft_render::placed_document::busy());
    assert!(frame(&mut app).1, "the nested file's art");
    std::fs::remove_dir_all(&dir).ok();
}

/// While an opacity mask is viewed, an edit renders all of the canvas: the mask view shows the
/// mask's coverage wherever its art reaches, past its object's bounds.
#[test]
fn an_edit_while_a_mask_is_viewed_renders_all_of_the_canvas() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width":400,"height":300})).unwrap();
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    app.canvas.worker_started = true; // every frame on this thread, however long it takes
    let rect =
        |app: &mut VectorcraftApp, x: f64| app.run("shape.rectangle", json!({"x": x, "y": 50, "width": 60, "height": 40})).unwrap()["id"].clone();
    let (obj, mask) = (rect(&mut app, 50.0), rect(&mut app, 70.0));
    app.run("select.set", json!({"ids": [obj, mask]})).unwrap();
    app.run("transparency.makeOpacityMask", json!({})).unwrap();
    app.run("transparency.viewOpacityMask", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    let (_, mut delta) = frame_output(&mut app, &ctx);
    delta.clear();
    app.run("paint.setFill", json!({"color": "#ff0000", "ids": [obj]})).unwrap();
    let (_, mut delta) = frame_output(&mut app, &ctx);
    let tex = app.canvas.texture.as_ref().map(|t| t.id());
    let pos = delta.set.iter().find(|(t, _)| tex == Some(**t)).and_then(|(_, d)| d.last()).map(|d| d.pos);
    delta.clear();
    assert_eq!(pos, Some(None), "all of it");
}

/// View › Pixel Preview: magnified, the art shows as the document pixels it rasterizes to (one
/// per point, hard-edged), not as smooth vectors; zoomed out or out of Pixel Preview the canvas
/// renders for the screen again.
#[test]
fn pixel_preview_shows_the_document_pixels() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    // Its 1 pt stroke covers a quarter of document pixel 99 and most of pixel 100.
    app.session.execute("shape.rectangle", &json!({"x": 100.25, "y": 50, "width": 200, "height": 200})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let ctx = crate::testing::ui_context();
    // The art's raster uploaded by one frame: (width, height, hard-edged, pixels).
    let upload = |app: &mut VectorcraftApp| {
        let (_, mut delta) = frame_output(app, &ctx);
        let art = app.canvas.texture.as_ref().unwrap().id();
        let up = delta.set.iter().find(|e| e.0.eq(&art)).and_then(|e| e.1.last()).map(|d| {
            let egui::ImageData::Color(img) = &d.image;
            (img.width(), img.height(), d.options.magnification == egui::TextureFilter::Nearest, img.pixels.clone())
        });
        delta.clear();
        up.expect("the art re-rendered")
    };
    let screen = upload(&mut app); // the first frame fits the view to the artboard
    assert!(screen.0 > 600 && !screen.2, "out of Pixel Preview: the screen's pixels, smoothed");
    app.ui.view.pixel_preview = true;
    let view = app.view_mut().unwrap();
    (view.zoom, view.center) = (8.0, Point::new(100.0, 150.0));
    let (w, h, hard, px) = upload(&mut app);
    assert!(hard, "hard-edged pixels");
    assert!(w <= screen.0 / 8 + 2 && h <= screen.1 / 8 + 2, "one pixel per point: {w} × {h}");
    let [x0, y0, x1, y1] = app.canvas.key.as_ref().and_then(|k| k.pixel).expect("the pixels rendered");
    assert_eq!(((x1 - x0) as usize, (y1 - y0) as usize), (w, h));
    // Each document pixel is one texel, anti-aliased by how much of it the art covers.
    let alpha = |x: i64| px[((150 - y0) * w as i64 + x - x0) as usize].a();
    assert!((40..=90).contains(&alpha(99)), "a quarter of pixel 99: {}", alpha(99));
    assert!(alpha(100) > 200, "most of pixel 100: {}", alpha(100));
    assert_eq!((alpha(98), alpha(101)), (0, 255));
    // The pixels are placed over the document rect they cover.
    let s = shapes(&mut app, &ctx);
    let art = app.canvas.texture.as_ref().unwrap().id();
    let Some(Shape::Mesh(mesh)) = s.iter().find(|s| matches!(s, Shape::Mesh(m) if m.texture_id == art)) else { panic!("the art") };
    let xf = app.canvas_view().unwrap();
    let at = xf.to_screen(Point::new(x0 as f64, y0 as f64));
    assert!((mesh.vertices[0].pos - at).length() < 0.01, "{:?} at {at:?}", mesh.vertices[0].pos);
    // Zoomed out, a document pixel is no bigger than a screen pixel: rendered for the screen.
    app.view_mut().unwrap().zoom = 0.5;
    let (w, _, hard, _) = upload(&mut app);
    assert!(w > 600 && !hard, "zoomed out: the screen's pixels");
}

/// View › Hide Template (#2000): a template layer's art leaves the canvas, and Show Template
/// draws it again, dimmed as before; each re-renders at once.
#[test]
fn hide_template_leaves_template_layers_off_the_canvas() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap();
    let layer = app.session.active().unwrap().doc.layers[0].id.0;
    app.session.execute("layer.template", &json!({"ids": [layer], "on": true})).unwrap();
    let ctx = crate::testing::ui_context();
    // How many pixels of the art's raster one frame uploads are painted, None when it was not
    // re-rendered.
    let painted = |app: &mut VectorcraftApp| -> Option<usize> {
        let (_, mut delta) = frame_output(app, &ctx);
        let art = app.canvas.texture.as_ref().unwrap().id();
        let n = delta.set.iter().find(|e| e.0.eq(&art)).and_then(|e| e.1.last()).map(|d| {
            let egui::ImageData::Color(img) = &d.image;
            img.pixels.iter().filter(|c| c.a() != 0).count()
        });
        delta.clear();
        n
    };
    let shown = painted(&mut app).expect("the first frame renders the art");
    assert!(shown > 1000, "the template layer's art is drawn: {shown} pixels");
    assert_eq!(app.run("view.template", json!({})).unwrap(), json!(false));
    assert_eq!(painted(&mut app), Some(0), "Hide Template re-renders without the template layer");
    assert_eq!(painted(&mut app), None, "nothing changed: no re-render");
    assert_eq!(app.run("view.template", json!({})).unwrap(), json!(true));
    assert_eq!(painted(&mut app), Some(shown), "Show Template draws it again as before");
}

/// General › Anti-aliased Artwork (#394): on (the default), the art's edges are smoothed on
/// screen; off, every pixel is either painted or not, and turning it either way re-renders.
#[test]
fn anti_aliased_artwork_preference_smooths_the_canvas() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    // Render on this thread: the worker's frame would land later than the test looks.
    app.canvas.worker_started = true;
    // A disc: its edge crosses pixels at every angle.
    app.session.execute("shape.ellipse", &json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap();
    let ctx = crate::testing::ui_context();
    // The alphas of the art's raster uploaded by one frame, None when it was not re-rendered.
    let alphas = |app: &mut VectorcraftApp| -> Option<Vec<u8>> {
        let (_, mut delta) = frame_output(app, &ctx);
        let art = app.canvas.texture.as_ref().unwrap().id();
        let alphas = delta.set.iter().find(|e| e.0.eq(&art)).and_then(|e| e.1.last()).map(|d| {
            let egui::ImageData::Color(img) = &d.image;
            img.pixels.iter().map(|c| c.a()).collect()
        });
        delta.clear();
        alphas
    };
    let partial = |a: &[u8]| a.iter().filter(|&&a| a != 0 && a != 255).count();
    let on = alphas(&mut app).expect("the first frame renders the art");
    assert!(partial(&on) > 50, "anti-aliased: edge pixels partly covered ({} of them)", partial(&on));
    assert!(alphas(&mut app).is_none(), "nothing changed: no re-render");
    app.session.execute("prefs.set", &json!({"key": "antiAliasedArtwork", "value": false})).unwrap();
    let off = alphas(&mut app).expect("the preference change re-renders");
    assert_eq!(partial(&off), 0, "hard edges: every pixel painted or not");
    assert!(off.iter().filter(|&&a| a == 255).count() > 1000, "the disc is still painted");
    app.session.execute("prefs.set", &json!({"key": "antiAliasedArtwork", "value": true})).unwrap();
    assert!(partial(&alphas(&mut app).expect("re-rendered")) > 50, "smooth again");
}

/// Type › Highlight Substituted Fonts: on (the default), type in a missing font has pink
/// behind it on the canvas; off, it does not, and turning it either way re-renders.
#[test]
fn highlight_substituted_fonts_preference_reaches_the_canvas() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    app.session.execute("text.create", &json!({"x": 20, "y": 120, "text": "Hamburg", "size": 60, "font": "Missing Family"})).unwrap();
    let ctx = crate::testing::ui_context();
    // How many pink pixels the art's raster uploaded by one frame has, None when it was not
    // re-rendered.
    let pink = |app: &mut VectorcraftApp| -> Option<usize> {
        let (_, mut delta) = frame_output(app, &ctx);
        let art = app.canvas.texture.as_ref().unwrap().id();
        let n = delta.set.iter().find(|e| e.0.eq(&art)).and_then(|e| e.1.last()).map(|d| {
            let egui::ImageData::Color(img) = &d.image;
            img.pixels.iter().filter(|c| c.a() != 0 && c.r() > c.g().saturating_add(30) && c.b() > c.g()).count()
        });
        delta.clear();
        n
    };
    let on = pink(&mut app).expect("the first frame renders the art");
    assert!(on > 100, "on by default: the text has pink behind it ({on} pixels)");
    assert!(app.canvas.shown.as_ref().is_some_and(|(_, o)| o.highlight_substituted_fonts));
    app.session.execute("prefs.set", &json!({"key": "highlightSubstitutedFonts", "value": false})).unwrap();
    assert_eq!(pink(&mut app), Some(0), "the preference off re-renders without the highlight");
    assert!(app.canvas.key.as_ref().is_some_and(|k| !k.highlight_substituted_fonts));
    app.session.execute("prefs.set", &json!({"key": "highlightSubstitutedFonts", "value": true})).unwrap();
    assert_eq!(pink(&mut app), Some(on), "on again, as before");
}

/// Images whose pixels can't be decoded draw as crossed boxes on the canvas, and the status
/// bar reports each of them once: two such images give one message, and later frames that
/// draw them again give none.
#[test]
fn undecodable_images_are_marked_and_reported_once() {
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    // PNGs of noisy pixels cut off halfway: their headers read, their pixels don't decode.
    let cut = |w: u32| {
        let img = image::RgbaImage::from_fn(w, 41, |x, y| image::Rgba([(x * 37 + y * 101) as u8, (x * y) as u8, (x ^ y) as u8, 255]));
        let mut png = vec![];
        {
            let __dyn: image::DynamicImage = img.into();
            let (__w, __h) = (__dyn.width(), __dyn.height());
            let (__layout, __sample, __raw) = match __dyn {
                image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLuma16(b) => (
                    craft_image_codecs::ChannelLayout::Gray,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageLumaA16(b) => (
                    craft_image_codecs::ChannelLayout::GrayA,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgb16(b) => (
                    craft_image_codecs::ChannelLayout::Rgb,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgba16(b) => (
                    craft_image_codecs::ChannelLayout::Rgba,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
            };
            let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
            craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
                .map(|__b| png.extend_from_slice(&__b))
        }
        .unwrap();
        png.truncate(png.len() / 2);
        png
    };
    {
        let st = app.session.doc_mut().unwrap();
        let d = std::sync::Arc::make_mut(&mut st.doc);
        for (i, w) in [53u32, 59].into_iter().enumerate() {
            let key = format!("cut{i}");
            d.images.insert(key.clone(), ImageBlob::new("image/png", cut(w)));
            let im = ImageObject {
                key,
                width: w,
                height: 41,
                xf: Affine::translate((40.0 + 150.0 * i as f64, 100.0)),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let (id, layer) = (d.alloc_id(), d.layers[0].id);
            d.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
        }
        st.revision += 1;
    }
    let ctx = crate::testing::ui_context();
    app.status("");
    frame(&mut app, &ctx, vec![]);
    assert!(app.canvas.shown.as_ref().is_some_and(|(_, o)| o.mark_undecoded_images), "the canvas marks them");
    assert_eq!(app.ui.status, "2 images couldn't be decoded and show as crossed boxes");
    app.status("");
    app.session.doc_mut().unwrap().revision += 1;
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.ui.status, "", "said once");
}

/// The plug-in effects a document's first view leaves out past its budget are reported in the
/// status bar once, in the singular or the plural, and Effect › Refresh Deferred Effects is
/// enabled until it has run them.
#[test]
fn the_first_view_reports_the_plug_in_effects_it_deferred() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use vectorcraft_plugins::wat as tpl;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.canvas.worker_started = true; // render on this thread
    let module = tpl::module(&tpl::manifest("test.ui.deferred", "effect", "{}"), tpl::ECHO, "", 1);
    app.session.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wat::parse_str(module).unwrap())})).unwrap();
    // Each reading of the clock is 3 s later: the first run's result comes back after the budget,
    // and no later run starts.
    let step = std::sync::Arc::new(AtomicU64::new(3_000));
    let ctx = crate::testing::ui_context();
    for (count, said) in [
        (2, "Opened with 2 plug-in effects deferred. Effect › Refresh Deferred Effects runs them."),
        (1, "Opened with 1 plug-in effect deferred. Effect › Refresh Deferred Effects runs it."),
    ] {
        app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        // Art the plug-in has not been given before: a result it gave is kept and drawn at once.
        for i in 0..count {
            let x = 31.0 + 97.0 * f64::from(i) + 13.0 * f64::from(count);
            let id = app.session.execute("shape.rectangle", &json!({"x": x, "y": 47, "width": 23, "height": 29})).unwrap()["id"].clone();
            app.session.execute("effect.apply", &json!({"ids": [id], "effect": "plugin.test.ui.deferred"})).unwrap();
        }
        app.session.execute("select.none", &json!({})).unwrap();
        let (now, by) = (std::sync::Arc::new(AtomicU64::new(0)), step.clone());
        let clock: vectorcraft_plugins::deferred::Clock =
            std::sync::Arc::new(move || Some(now.fetch_add(by.load(Ordering::Relaxed), Ordering::Relaxed)));
        app.session.doc_mut().unwrap().plugin_effects = vectorcraft_plugins::deferred::Deferrals::with_clock(clock);
        step.store(3_000, Ordering::Relaxed);
        app.status("");
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.ui.status, said);
        assert!(crate::menus::enabled(&app, "effect.refreshDeferred"));
        app.status("");
        app.session.doc_mut().unwrap().revision += 1;
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.ui.status, "", "said once");
        step.store(0, Ordering::Relaxed);
        app.session.execute("effect.refreshDeferred", &json!({})).unwrap();
        assert!(!crate::menus::enabled(&app, "effect.refreshDeferred"), "nothing is left deferred");
    }
}

/// A tool's drag on the canvas renders with `dragging` (#2558). At 3200% a rectangle with
/// Texturizer covers more than the raster budget, so its raster is cropped to the view: the first
/// frame of a Selection tool drag filters its content at the drag's lower resolution, and the
/// next moves that raster with the rectangle. The
/// frame after the drag draws what a fresh renderer draws. A dialog's preview, an interaction
/// without a drag, renders without `dragging` and draws the same.
#[test]
fn a_drag_on_the_canvas_draws_raster_effects_at_a_lower_resolution() {
    keeping_color_settings(|| a_drag_at_a_lower_resolution(false));
}

#[test]
fn a_whole_drag_preview_keeps_the_next_canvas_render_whole() {
    keeping_color_settings(|| a_drag_at_a_lower_resolution(true));
}

fn a_drag_at_a_lower_resolution(fits_frame: bool) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 80, "width": 200, "height": 150})).unwrap()["id"].clone();
    app.run("effect.apply", json!({"effect": "texture.texturizer", "ids": [id]})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    // One headless frame on a 1920 × 1200 window (a view larger than the drag's budget) with
    // `events` → the art's raster it uploaded, None when it was not re-rendered.
    let run = |app: &mut VectorcraftApp, events: Vec<egui::Event>| -> Option<Vec<Color32>> {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1200.0))), events, ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| show(app, ui));
        let art = app.canvas.texture.as_ref().map(|t| t.id());
        let px = out.textures_delta.set.iter().find(|e| Some(*e.0) == art).and_then(|e| e.1.last()).map(|d| {
            let egui::ImageData::Color(img) = &d.image;
            img.pixels.clone()
        });
        out.textures_delta.clear();
        px
    };
    run(&mut app, vec![]);
    if let Some(vm) = app.view_mut() {
        (vm.zoom, vm.center) = (if fits_frame { 6.4 } else { 32.0 }, Point::new(200.0, 155.0));
    }
    let still = run(&mut app, vec![]).expect("the zoomed view renders");
    assert_eq!(app.canvas.renderer.stats.previewed, 0, "a still frame");
    let at = app.canvas_view().unwrap().rect.center();
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    run(&mut app, vec![egui::Event::PointerMoved(at)]);
    run(&mut app, vec![button(at, true)]);
    if fits_frame {
        // Force the first move to draw a whole frame without a previous effect raster.
        app.canvas.renderer = vectorcraft_render::Renderer::new();
        app.canvas.key = None;
    }
    for step in [1.0, 2.0] {
        let drawn = run(&mut app, vec![egui::Event::PointerMoved(at + vec2(13.0, 7.0) * step)]).expect("each frame of the drag renders");
        assert!(app.canvas.key.as_ref().is_some_and(|k| k.interacting && k.dragging), "step {step}");
        // Cropped to the view, the first frame's raster moves with the rectangle on the second.
        let filtered = usize::from(fits_frame || step == 1.0);
        assert_eq!(app.canvas.renderer.stats.previewed, filtered, "the filtered content, step {step}");
        if fits_frame {
            assert_eq!(app.canvas.renderer.stats.view_sized, 0, "only the drag budget reduced the raster");
            assert!(app.canvas.whole_frames, "a whole drag preview cannot accept a full-resolution patch");
        }
        assert!(app.canvas.moved);
        assert!(drawn != still, "the rectangle moved, step {step}");
    }
    let after = run(&mut app, vec![button(at + vec2(26.0, 14.0), false)]).expect("the frame after the drag renders");
    assert!(app.canvas.key.as_ref().is_some_and(|k| !k.interacting && !k.dragging));
    assert_eq!(app.canvas.renderer.stats.previewed, 0, "the frame after the drag");
    assert!(!app.canvas.moved);
    app.canvas.renderer = vectorcraft_render::Renderer::new();
    app.canvas.key = None;
    let fresh = run(&mut app, vec![]);
    assert!(fresh.as_ref() == Some(&after), "the frame after the drag is what a fresh renderer draws: {}", differing(&after, fresh.as_deref()));
    // A dialog's preview: an interaction, and no drag.
    app.session.begin_interaction("Texturizer").unwrap();
    app.session.preview("effect.setParams", &json!({"index": 0, "item": null, "ids": [id], "params": {"relief": 20}})).unwrap();
    let preview = run(&mut app, vec![]).expect("the preview renders");
    assert!(preview != after, "the preview changes the art");
    assert!(app.canvas.key.as_ref().is_some_and(|k| k.interacting && !k.dragging));
    assert_eq!(app.canvas.renderer.stats.previewed, 0);
    app.canvas.renderer = vectorcraft_render::Renderer::new();
    app.canvas.key = None;
    let fresh = run(&mut app, vec![]);
    assert!(fresh.as_ref() == Some(&preview), "a dialog's preview draws the effect at full resolution: {}", differing(&preview, fresh.as_deref()));
}

/// An interaction's whole frames (here after a new zoom) stay on the worker once it drew the frame
/// shown, however fast that frame was: the worker's renderer keeps the effect rasters that made it
/// fast, and this thread's renderer, without them, would draw the next frame slowly. Without a
/// frame from the worker, a fast frame renders on this thread as before.
#[test]
fn an_interaction_stays_on_the_worker_that_drew_the_frame_shown() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap();
    app.canvas.worker_started = true; // the first frame renders on this thread
    let ctx = crate::testing::ui_context();
    shapes(&mut app, &ctx);
    for from_worker in [true, false] {
        app.canvas.worker = crate::render_worker::Worker::spawn(ctx.clone());
        (app.canvas.from_worker, app.canvas.last_ms) = (from_worker, 1.0);
        app.session.begin_interaction("Preview").unwrap();
        if let Some(vm) = app.view_mut() {
            vm.zoom *= 1.25;
        }
        shapes(&mut app, &ctx);
        let pending = app.canvas.worker.as_ref().and_then(|w| w.pending.as_ref()).is_some_and(|k| k.interacting);
        assert_eq!(pending, from_worker, "sent to the worker: {from_worker}");
        if !from_worker {
            assert!(app.canvas.key.as_ref().is_some_and(|k| k.interacting), "rendered on this thread");
        }
        app.session.cancel_interaction().unwrap();
        app.canvas.worker = None;
        shapes(&mut app, &ctx);
    }
}

/// The frame after an interaction renders without `interacting` also when the interaction
/// leaves the document as it was (#1257): here a drag back to where it started.
#[test]
fn a_drag_back_to_its_start_renders_again_after_it() {
    keeping_color_settings(a_drag_back_to_its_start);
}

fn a_drag_back_to_its_start() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 80, "width": 120, "height": 90})).unwrap()["id"].clone();
    app.run("effect.apply", json!({"effect": "texture.craquelure", "ids": [id]})).unwrap();
    let ctx = crate::testing::ui_context();
    shapes(&mut app, &ctx);
    app.select_tool("selection");
    let view = app.view_info();
    app.session.pointer(&PointerEvent::new(PointerKind::Down, 160.0, 125.0), view).unwrap();
    for (x, y) in [(173.3, 129.1), (160.0, 125.0)] {
        app.session.pointer(&PointerEvent::new(PointerKind::Drag, x, y), view).unwrap();
        shapes(&mut app, &ctx);
        assert_eq!(app.canvas.renderer.stats.moved, 1, "the filtered content at ({x}, {y})");
    }
    let revision = app.session.active().unwrap().revision;
    app.session.pointer(&PointerEvent::new(PointerKind::Up, 160.0, 125.0), view).unwrap();
    assert_eq!(app.session.active().unwrap().revision, revision, "the drag left the document as it was");
    shapes(&mut app, &ctx);
    assert!(app.canvas.key.as_ref().is_some_and(|k| !k.interacting), "rendered again");
    assert_eq!(app.canvas.renderer.stats.moved, 0);
    assert!(!app.canvas.moved);
}

/// With the web build's setting (`waits_for_still`, no render worker), a heavy document's canvas
/// is not rendered while the view moves: each frame draws the frame shown moved and scaled with
/// the view and asks for a frame within STILL_SECS. The canvas renders once the view has been
/// still for STILL_SECS. An edit while the view moves draws the part it changed into the frame
/// shown, and one that changes most of the frame renders it whole at once. With a worker's build settings the same frames render at once, as
/// before.
#[test]
fn without_a_worker_a_heavy_canvas_is_reprojected_until_the_view_is_still() {
    keeping_color_settings(without_a_worker_a_heavy_canvas);
}

fn without_a_worker_a_heavy_canvas() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap();
    assert!(!app.canvas.waits_for_still, "off the web build");
    app.canvas.worker_started = true; // no worker, as in the web build
    app.canvas.waits_for_still = true;
    let ctx = crate::testing::ui_context();
    // Frames at 60 fps: a frame's passes share its time.
    let clock = std::cell::Cell::new(0.0);
    // One frame → (the bounds of the mesh that draws the art's texture, the repaint delay asked for).
    let frame = |app: &mut VectorcraftApp| {
        clock.set(clock.get() + 1.0 / 60.0);
        let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)));
        let raw = egui::RawInput { screen_rect, time: Some(clock.get()), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| show(app, ui));
        out.textures_delta.clear();
        let tex = app.canvas.texture.as_ref().unwrap().id();
        let art = flat_shapes(std::mem::take(&mut out.shapes)).into_iter().find_map(|s| match s {
            Shape::Mesh(m) if m.texture_id == tex => Some(m.calc_bounds()),
            _ => None,
        });
        (art.expect("the art's texture is drawn"), out.viewport_output[&egui::ViewportId::ROOT].repaint_delay)
    };
    frame(&mut app); // the first frame fits the view to the artboard
    frame(&mut app);
    let rect = app.canvas_view().unwrap().rect;
    // A light document renders every change of view at once.
    app.canvas.last_ms = 1.0;
    app.view_mut().unwrap().center.x += 10.0;
    frame(&mut app);
    let shown = app.canvas.key.clone().unwrap();
    assert_eq!(shown.cx, app.view().unwrap().center.x, "rendered at once");
    // A heavy one draws the frame shown moved and scaled with the view.
    app.canvas.last_ms = 50.0;
    let old = app.canvas_view().unwrap();
    for (dx, zoom) in [(10.0, 1.0), (10.0, 1.5), (-25.0, 1.5)] {
        let v = app.view_mut().unwrap();
        v.center.x += dx;
        v.zoom *= zoom;
        let (b, delay) = frame(&mut app);
        assert_eq!(app.canvas.key.as_ref(), Some(&shown), "not rendered while the view moves");
        let new = app.canvas_view().unwrap();
        let (a, z) = (new.to_screen(old.to_doc(rect.min)), new.to_screen(old.to_doc(rect.max)));
        assert!((b.min - a).length() < 0.01 && (b.max - z).length() < 0.01, "{b:?}: the frame shown at {a:?} to {z:?}");
        assert!(delay <= std::time::Duration::from_secs_f64(STILL_SECS), "a frame within STILL_SECS: {delay:?}");
    }
    // The view stays still: frames at 60 fps wait until STILL_SECS has passed, and the next one
    // renders.
    let mut frames = 0;
    let b = loop {
        frames += 1;
        let (b, _) = frame(&mut app);
        if app.canvas.key.as_ref() != Some(&shown) || frames == 60 {
            break b;
        }
    };
    assert!((12..=13).contains(&frames), "rendered after about 12 frames: {frames}");
    let now = app.canvas.key.clone().unwrap();
    assert_eq!((now.cx, now.zoom), (app.view().unwrap().center.x, app.view().unwrap().zoom), "rendered for the view");
    assert!((b.min - rect.min).length() < 0.01 && (b.max - rect.max).length() < 0.01, "{b:?} over {rect:?}");
    // An edit while the view moves shows at once: the part it changed is drawn into the frame
    // shown, at the view that frame was rendered for, and the frame stays drawn reprojected until
    // the view is still (#8688).
    app.canvas.last_ms = 50.0;
    app.view_mut().unwrap().center.y += 10.0;
    frame(&mut app);
    assert_eq!(app.canvas.key.as_ref(), Some(&now), "waiting");
    app.session.execute("shape.rectangle", &json!({"x": 110, "y": 60, "width": 20, "height": 20})).unwrap();
    let render_ms = app.canvas.last_ms;
    let (b, delay) = frame(&mut app);
    let k = app.canvas.key.clone().unwrap();
    assert_eq!(k.revision, app.session.active().unwrap().revision, "the edit is drawn");
    assert_eq!((k.cx, k.cy, k.zoom), (now.cx, now.cy, now.zoom), "at the view of the frame shown");
    assert_eq!(app.canvas.last_ms, render_ms, "the frame was not rendered whole");
    let new = app.canvas_view().unwrap();
    let mut old = new;
    old.center = Point::new(now.cx, now.cy);
    let (a, z) = (new.to_screen(old.to_doc(rect.min)), new.to_screen(old.to_doc(rect.max)));
    assert!((b.min - a).length() < 0.01 && (b.max - z).length() < 0.01, "{b:?}: the frame shown at {a:?} to {z:?}");
    assert!(delay <= std::time::Duration::from_secs_f64(STILL_SECS), "a frame within STILL_SECS: {delay:?}");
    let mut frames = 0;
    while app.canvas.key.as_ref() == Some(&k) && frames < 60 {
        frames += 1;
        frame(&mut app);
    }
    let k = app.canvas.key.clone().unwrap();
    assert_eq!((k.revision, k.cy), (app.session.active().unwrap().revision, app.view().unwrap().center.y), "rendered once still");
    // An edit that changes more than half of the frame renders whole at once, view and all.
    app.canvas.last_ms = 50.0;
    app.view_mut().unwrap().center.y += 10.0;
    frame(&mut app);
    app.session.execute("shape.rectangle", &json!({"x": -1000, "y": -1000, "width": 3000, "height": 3000})).unwrap();
    frame(&mut app);
    let k = app.canvas.key.clone().unwrap();
    assert_eq!((k.revision, k.cy), (app.session.active().unwrap().revision, app.view().unwrap().center.y), "rendered whole after the edit");
    // With a worker's build settings and no worker (VECTORCRAFT_SYNC_RENDER), a heavy document
    // renders every change of view at once.
    app.canvas.waits_for_still = false;
    app.canvas.last_ms = 50.0;
    app.view_mut().unwrap().center.x += 10.0;
    frame(&mut app);
    assert_eq!(app.canvas.key.as_ref().map(|k| k.cx), Some(app.view().unwrap().center.x), "rendered at once");
}

/// With the web build's setting (`waits_for_still`, no render worker), a heavy document's view
/// that stops moving while a drag goes on editing the document renders whole once the view has
/// been still for STILL_SECS: each edit is drawn into the frame shown and does not start the wait
/// again.
#[test]
fn without_a_worker_edits_while_the_view_is_still_do_not_hold_off_the_render() {
    keeping_color_settings(edits_while_the_view_is_still);
}

fn edits_while_the_view_is_still() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap();
    app.canvas.worker_started = true; // no worker, as in the web build
    app.canvas.waits_for_still = true;
    let ctx = crate::testing::ui_context();
    // Frames at 60 fps: a frame's passes share its time.
    let clock = std::cell::Cell::new(0.0);
    let frame = |app: &mut VectorcraftApp| {
        clock.set(clock.get() + 1.0 / 60.0);
        let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)));
        let raw = egui::RawInput { screen_rect, time: Some(clock.get()), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| show(app, ui));
        out.textures_delta.clear();
    };
    frame(&mut app); // the first frame fits the view to the artboard
    frame(&mut app);
    app.canvas.last_ms = 50.0;
    // The view moves once (a drag at an edge of the canvas scrolls it) and then stays still.
    app.view_mut().unwrap().center.y += 10.0;
    frame(&mut app);
    let shown = app.canvas.key.clone().unwrap();
    assert_ne!(shown.cy, app.view().unwrap().center.y, "waiting");
    // The drag edits the document on every frame.
    let mut frames = 0;
    while app.canvas.key.as_ref().is_none_or(|k| k.cy != app.view().unwrap().center.y) && frames < 60 {
        frames += 1;
        let x = 110 + (frames % 10) * 5;
        app.session.execute("shape.rectangle", &json!({"x": x, "y": 60, "width": 4, "height": 4})).unwrap();
        frame(&mut app);
        let k = app.canvas.key.as_ref().unwrap();
        assert_eq!(k.revision, app.session.active().unwrap().revision, "each edit is drawn");
    }
    assert!((11..=13).contains(&frames), "rendered whole about STILL_SECS after the view stopped: {frames} frames");
}

/// The canvas key takes the document's value from [`placed_key`], which a bitmap made for a test
/// running beside this one does not move: this document holds no images.
#[test]
fn the_canvas_key_takes_the_documents_placed_value() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let uid = app.session.active().unwrap().uid;
    let generation = vectorcraft_render::placed_document::generation();
    let marked = generation.wrapping_add(1000);
    app.canvas.placed_keys.insert(uid, crate::PlacedKey { checked: generation, key: marked, before: (marked, generation) });
    shapes(&mut app, &crate::testing::ui_context());
    assert_eq!(app.canvas.key.as_ref().map(|k| k.placed), Some(marked));
}

/// The canvas key takes the document's value from [`super::raster::font_key`].
#[test]
fn the_canvas_key_takes_the_documents_font_value() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 200, "height": 200})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let uid = app.session.active().unwrap().uid;
    let marked = 0x5eed_u64;
    app.canvas.font_keys.insert(uid, (vectorcraft_text::shared_layout_inputs(), marked));
    let ctx = crate::testing::ui_context();
    // Fonts loaded meanwhile check the document again, and it shows no placed document: it keeps
    // the value.
    shapes(&mut app, &ctx);
    assert_eq!(app.canvas.key.as_ref().map(|k| k.fonts), Some(marked));
}

/// File Handling › Display Bitmaps as Anti-aliased Images in Pixel Preview (#394): off, Pixel
/// Preview draws images with each pixel taking its nearest image pixel; on, smoothly. Smoothing
/// turned on for the canvas out of Pixel Preview does not change that.
#[test]
fn pixel_preview_smooths_bitmaps_only_when_asked() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.run("prefs.set", json!({"key": "smoothBitmaps", "value": true})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let ctx = crate::testing::ui_context();
    let smooth = |app: &mut VectorcraftApp| {
        let (_, mut delta) = frame_output(app, &ctx);
        delta.clear();
        app.canvas.key.as_ref().map(|k| k.smooth_images).unwrap()
    };
    assert!(smooth(&mut app), "out of Pixel Preview");
    app.ui.view.pixel_preview = true;
    app.view_mut().unwrap().zoom = 8.0;
    assert!(!smooth(&mut app), "Pixel Preview, off by default");
    app.run("prefs.set", json!({"key": "antiAliasedBitmaps", "value": true})).unwrap();
    assert!(smooth(&mut app), "Pixel Preview, on");
}

/// File Handling › Display Bitmaps as Anti-aliased Images (#10712): off by default, the canvas
/// draws images with each pixel taking its nearest image pixel; on, it smooths them out of Pixel
/// Preview. Pixel Preview keeps following its own preference.
#[test]
fn every_view_shows_hard_bitmap_pixels_unless_smoothing_is_on() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let ctx = crate::testing::ui_context();
    let smooth = |app: &mut VectorcraftApp| {
        let (_, mut delta) = frame_output(app, &ctx);
        delta.clear();
        app.canvas.key.as_ref().map(|k| k.smooth_images).unwrap()
    };
    assert!(!smooth(&mut app), "off by default: nearest sampling in Preview");
    app.run("prefs.set", json!({"key": "antiAliasedBitmaps", "value": true})).unwrap();
    app.ui.view.pixel_preview = true;
    app.view_mut().unwrap().zoom = 8.0;
    assert!(smooth(&mut app), "Pixel Preview follows its own preference");
    app.ui.view.pixel_preview = false;
    app.run("prefs.set", json!({"key": "smoothBitmaps", "value": true})).unwrap();
    assert!(smooth(&mut app), "on: smoothed in Preview");
}

/// File Handling › Display Bitmaps as Anti-aliased Images (#10712), in the canvas's pixels: a 2×2
/// black and white checker zoomed far in shows only black and white with the setting off, and a
/// ramp of greys between its squares with it on.
#[test]
fn a_zoomed_in_bitmap_shows_hard_pixels_with_smoothing_off() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    let img = image::RgbaImage::from_fn(2, 2, |x, y| image::Rgba(if (x + y) % 2 == 0 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }));
    let mut png = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let data = vectorcraft_format::base64_encode(&png);
    app.run("file.place", json!({"name": "checker.png", "dataBase64": data, "link": false, "at": [200, 150]})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let ctx = crate::testing::ui_context();
    // How many pixels of the canvas's middle row, across the checker's top row, are neither its
    // black nor its white.
    let greys = |app: &mut VectorcraftApp| {
        let (_, mut delta) = frame_output(app, &ctx);
        let art = app.canvas.texture.as_ref().unwrap().id();
        let (w, h, px) = delta
            .set
            .iter()
            .find(|e| e.0.eq(&art))
            .and_then(|e| e.1.last())
            .map(|d| {
                let egui::ImageData::Color(img) = &d.image;
                (img.width(), img.height(), img.pixels.clone())
            })
            .expect("the art rendered");
        delta.clear();
        // The checker is centered in the view, 2 pt square at a zoom of 32: 64 pixels a side.
        let (cx, y) = (w / 2, h / 2 - 16);
        (cx - 28..cx + 28).filter(|x| (16..240).contains(&px[y * w + x].r())).count()
    };
    frame_output(&mut app, &ctx).1.clear(); // the first frame fits the view to the artboard
    let view = app.view_mut().unwrap();
    (view.zoom, view.center) = (32.0, Point::new(200.0, 150.0));
    assert_eq!(greys(&mut app), 0, "off by default: each pixel is black or white");
    app.run("prefs.set", json!({"key": "smoothBitmaps", "value": true})).unwrap();
    assert!(greys(&mut app) >= 8, "on: a ramp from black to white");
}

/// A change of the color settings, and a profile in use loaded again under its name, re-render the
/// canvas through the new conversion. They raise the documents' revisions but leave the art as it
/// is, so [`super::raster::changed_pixels`] finds no part of the frame shown that changed: the
/// frame's key holds the color settings and the loaded profiles' generation. A frame with nothing
/// changed renders nothing.
#[test]
fn color_settings_and_a_reloaded_profile_render_the_canvas_again() {
    const CHILD: &str = "VECTORCRAFT_TEST_CANVAS_COLOR_SETTINGS";
    if std::env::var_os(CHILD).is_none() {
        // Color settings and loaded profiles are process-wide: change them in a separate test process.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "canvas::tests::color_settings_and_a_reloaded_profile_render_the_canvas_again", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
            "isolated canvas color test failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }
    use vectorcraft_color::cms;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300, "colorMode": "cmyk"})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    // Larger than the view: the middle of the art's raster is its fill.
    let id = app.run("shape.rectangle", json!({"x": -5000, "y": -5000, "width": 10000, "height": 10000})).unwrap()["id"].clone();
    app.run("paint.setFill", json!({"ids": [id], "color": {"c": 60, "m": 10, "y": 80, "k": 0}})).unwrap();
    let ctx = crate::testing::ui_context();
    // The middle pixel of the art's raster uploaded by one frame, None when it was not re-rendered.
    let middle = |app: &mut VectorcraftApp| -> Option<[u8; 4]> {
        let (_, mut delta) = frame_output(app, &ctx);
        let art = app.canvas.texture.as_ref().unwrap().id();
        let px = delta.set.iter().find(|e| e.0.eq(&art)).and_then(|e| e.1.last()).map(|d| {
            let egui::ImageData::Color(img) = &d.image;
            let [w, h] = img.size;
            img.pixels[h / 2 * w + w / 2].to_array()
        });
        delta.clear();
        px
    };
    let ink = vectorcraft_color::Color::cmyk(0.6, 0.1, 0.8, 0.0);
    let through = |cmyk: &str| {
        let c = cms::Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), ..cms::working_settings() }).unwrap().display_rgb(&ink);
        c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
    };
    let near = |a: [u8; 4], b: [u8; 3]| a[..3].iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 3);
    let (generic, device) = (through(cms::GENERIC_CMYK), through(cms::DEVICE_CMYK));
    assert!(!near([generic[0], generic[1], generic[2], 255], device), "the two CMYK spaces draw the ink differently: {generic:?}, {device:?}");

    let first = middle(&mut app).expect("the first frame renders the art");
    assert!(near(first, generic), "through the working CMYK space: {first:?}, not {generic:?}");
    assert_eq!(middle(&mut app), None, "nothing changed: no re-render");
    app.run("edit.colorSettings", json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    let shown = middle(&mut app).expect("Color Settings re-render the canvas");
    assert!(near(shown, device), "through the new working CMYK space: {shown:?}, not {device:?}");
    assert_eq!(middle(&mut app), None, "nothing changed since: no re-render");
    app.run("edit.colorSettings", json!({"cmyk": cms::GENERIC_CMYK})).unwrap();
    assert!(near(middle(&mut app).expect("re-rendered"), generic), "back to the first working space");

    // A built-in CMYK profile's file renamed `name`: padded with spaces, which names drop.
    let renamed = |builtin: &str, name: &str| {
        let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
        let mut bytes = cms::icc_bytes(builtin).unwrap().to_vec();
        let (from, to) = (utf16(builtin), utf16(&format!("{name:<width$}", width = builtin.len())));
        let at = bytes.windows(from.len()).position(|w| w == from).unwrap();
        bytes[at..at + to.len()].copy_from_slice(&to);
        bytes
    };
    let name = "Canvas Reload CMYK";
    let dir = vectorcraft_testkit::temp_dir("canvas-reload-cmyk");
    let load = |app: &mut VectorcraftApp, builtin: &str| {
        let path = dir.join(format!("{}.icc", builtin.len()));
        std::fs::write(&path, renamed(builtin, name)).unwrap();
        let r = app.run("color.loadProfile", json!({"path": path.to_str().unwrap()})).unwrap();
        assert_eq!(r["name"], name);
    };
    load(&mut app, cms::GENERIC_CMYK);
    app.run("edit.assignProfile", json!({"cmyk": name})).unwrap();
    let assigned = middle(&mut app).expect("assigning a profile re-renders the canvas");
    assert!(near(assigned, generic), "through the assigned copy of the working space: {assigned:?}, not {generic:?}");
    assert_eq!(middle(&mut app), None, "nothing changed: no re-render");
    // The same name, the settings as they were: only the profile's file is new.
    load(&mut app, cms::DEVICE_CMYK);
    let reloaded = middle(&mut app).expect("the profile loaded again re-renders the canvas");
    assert!(near(reloaded, device), "through the profile's new file: {reloaded:?}, not {device:?}");
    assert_eq!(middle(&mut app), None, "nothing changed since: no re-render");

    // A proof of the working CMYK space converts through the working settings. With the document's
    // assigned profile in place of the working CMYK space, a new working CMYK space leaves the
    // active settings as they were and changes only the proof.
    app.run("view.proofSetup", json!({"target": "workingCmyk"})).unwrap();
    app.run("view.proofColors", json!({"on": true})).unwrap();
    let proofed = middle(&mut app).expect("Proof Colors re-renders the canvas");
    assert_eq!(middle(&mut app), None, "nothing changed: no re-render");
    let active = cms::active_settings();
    app.run("edit.colorSettings", json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    let reproofed = middle(&mut app).expect("a new working CMYK space re-renders the proof");
    assert_eq!(cms::active_settings(), active, "the assigned profile keeps the active settings");
    assert!(!near(reproofed, [proofed[0], proofed[1], proofed[2]]), "the proof through the new working CMYK space: {reproofed:?}, not {proofed:?}");
    assert_eq!(middle(&mut app), None, "nothing changed since: no re-render");
}

#[test]
fn top_bounding_box_handle_scales_a_default_mirror_repeat() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    app.run("object.repeat.mirror", json!({})).unwrap();
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);

    let initial = app.selection_bounds().unwrap();
    let bx = app.selection_box().unwrap();
    let top = bx.to_doc() * vectorcraft_tools::bbox::Handle::Top.pos(bx.rect);
    let xf = app.canvas_view().unwrap();
    let from = xf.to_screen(top);
    let to = from + vec2(0.0, -30.0);
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };

    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(from), button(from, true)]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(to)]);
    frame(&mut app, &ctx, vec![button(to, false)]);

    let scaled = app.selection_bounds().unwrap();
    assert!(scaled.height() > initial.height() + 10.0, "Top handle should scale the repeat: {initial:?} -> {scaled:?}");
    assert!((scaled.width() - initial.width()).abs() < 0.01, "Top handle should not scale width: {initial:?} -> {scaled:?}");
}

/// #3219: a selected path made into a guide is deselected when guides are hidden, so the
/// selection overlay cannot reveal the hidden path.
#[test]
fn hide_guides_deselects_selected_guide_paths() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("view.guides.make", json!({})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects, vec![vectorcraft_doc::NodeId(id)]);

    app.run("view.guides", json!({})).unwrap();

    assert!(app.session.active().unwrap().selection.objects.is_empty());
}

/// View › Pixel Preview turns Smart Guides off in the tools: a square moved to 3 pt below another
/// square's top lines up with it only while Pixel Preview is off.
#[test]
fn pixel_preview_stops_smart_guides_snapping_a_move() {
    for pixel in [false, true] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
        let id = app.session.execute("shape.rectangle", &json!({"x": 400, "y": 300, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
        if pixel {
            app.run("view.pixelPreview", json!({})).unwrap();
        }
        assert!(app.ui.view.smart_guides);
        assert_eq!(app.ui.view.pixel_preview, pixel);
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.select_tool("selection");
        let view = app.view_info();
        let mut at = |kind: PointerKind, y: f64| crate::canvas::dispatch(&mut app, &PointerEvent::new(kind, 425.0, y), view);
        at(PointerKind::Down, 325.0);
        for y in [300.0, 250.0, 200.0, 150.0, 128.0] {
            at(PointerKind::Drag, y);
        }
        at(PointerKind::Up, 128.0);
        let top = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().y0;
        assert_eq!(top, if pixel { 103.0 } else { 100.0 }, "Pixel Preview {pixel}");
    }
}

/// View › Hide Edges hides a live rectangle's corner widgets, and the Selection tool then
/// neither shows the corner cursor over one's place nor rounds the corners from it. With
/// edges shown, a drag from the same widget rounds them.
#[test]
fn hidden_corner_widgets_do_not_answer_the_pointer() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    let id = vectorcraft_doc::NodeId(id);
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.select_tool("selection");
    let widget = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        vectorcraft_tools::corners::CornerWidgets::of(&st.doc, &st.selection, app.view_info().zoom, false).unwrap().visible().next().unwrap()
    };
    let radius = |app: &VectorcraftApp| {
        let c = vectorcraft_doc::LiveCorners::of(app.session.active().unwrap().doc.node(id).unwrap()).unwrap();
        c.style(&c.all()).0
    };
    let drag = |app: &mut VectorcraftApp, from: Point| {
        let (view, to) = (app.view_info(), from + craft_geom::Vec2::new(10.0, 10.0));
        for (kind, at) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
            app.session.pointer(&PointerEvent::new(kind, at.x, at.y), view).unwrap();
        }
    };
    app.ui.view.edges = false;
    let at = widget(&app);
    let view = app.view_info();
    assert_ne!(app.session.cursor(at, Mods::default(), view), Cursor::CornerRadius);
    drag(&mut app, at);
    assert_eq!(radius(&app), Some(0.0), "a press on a hidden widget does not round the corners");
    app.ui.view.edges = true;
    let at = widget(&app);
    let view = app.view_info();
    assert_eq!(app.session.cursor(at, Mods::default(), view), Cursor::CornerRadius);
    drag(&mut app, at);
    assert!(radius(&app).is_some_and(|r| r > 0.0), "{:?}", radius(&app));
}

/// View › Hide Edges hides the bounding box and the type widget beside it, and the Selection
/// tool then answers neither: a double-click on the widget's place leaves point type as it is,
/// and a drag from a corner handle's place does not scale. With edges shown, both answer.
#[test]
fn a_hidden_bounding_box_and_type_widget_do_not_answer_the_pointer() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = app.session.execute("text.create", &json!({"x": 100, "y": 100, "text": "Type"})).unwrap()["id"].as_u64().unwrap();
    let id = vectorcraft_doc::NodeId(id);
    app.session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.select_tool("selection");
    let bx = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        st.doc.oriented_bounds(&st.selection.objects, app.session.prefs.use_preview_bounds).unwrap()
    };
    let widget = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        vectorcraft_tools::typewidget::TypeWidget::of(&st.doc, &st.selection, &bx(app), app.view_info().zoom).unwrap()
    };
    let area = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => matches!(t.kind, vectorcraft_doc::TextKind::Area { .. }),
        k => panic!("not type: {k:?}"),
    };
    let double_click = |app: &mut VectorcraftApp, at: Point| {
        let view = app.view_info();
        for kind in [PointerKind::Down, PointerKind::Up, PointerKind::Down, PointerKind::Up, PointerKind::DoubleClick] {
            app.session.pointer(&PointerEvent::new(kind, at.x, at.y), view).unwrap();
        }
    };
    let width = |app: &VectorcraftApp| bx(app).rect.width();
    let scale = |app: &mut VectorcraftApp| {
        let b = bx(app);
        let corner = b.to_doc() * Point::new(b.rect.x1, b.rect.y1);
        let (view, to) = (app.view_info(), corner + craft_geom::Vec2::new(30.0, 0.0));
        for (kind, at) in [(PointerKind::Down, corner), (PointerKind::Drag, to), (PointerKind::Up, to)] {
            app.session.pointer(&PointerEvent::new(kind, at.x, at.y), view).unwrap();
        }
        app.session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    };
    let w = widget(&app);
    app.ui.view.edges = false;
    let view = app.view_info();
    assert_ne!(app.session.cursor(w.at, Mods::default(), view), Cursor::TypeWidget);
    double_click(&mut app, w.at);
    assert!(!area(&app), "a double-click on the hidden widget leaves point type");
    app.session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let before = width(&app);
    scale(&mut app);
    assert!((width(&app) - before).abs() < 1e-6, "a drag from a hidden handle does not scale: {before} -> {}", width(&app));
    app.ui.view.edges = true;
    let w = widget(&app);
    let view = app.view_info();
    assert_eq!(app.session.cursor(w.at, Mods::default(), view), Cursor::TypeWidget);
    scale(&mut app);
    assert!(width(&app) > before + 1.0, "a drag from the handle scales: {before} -> {}", width(&app));
    let w = widget(&app);
    double_click(&mut app, w.at);
    assert!(area(&app), "a double-click on the widget converts to area type");
}

/// #3797: a preferences file saved while View › Outline was an interface setting still loads, with
/// its other view settings, and its Outline value does not put a document in Outline.
#[test]
fn old_outline_preference_loads_but_does_not_restore_outline() {
    let mut saved = serde_json::to_value(crate::UiState::default()).unwrap();
    assert!(saved["view"].get("outline").is_none(), "Outline is not saved with the interface");
    saved["view"]["outline"] = json!(true);
    saved["view"]["rulers"] = json!(true);
    let ui = serde_json::from_value::<crate::UiState>(saved).unwrap().sanitized();
    assert!(ui.view.rulers, "the other view settings load");
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.ui = ui;
    app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    app.sync_views();
    assert!(!app.outline_view(), "a new document is in Preview");
}

/// A document's saved view counts as shown on the canvas it was saved for: a canvas made standard
/// before the first frame still brings the zoom into the window's range.
#[test]
fn a_saved_infinite_view_is_clamped_when_the_canvas_turns_standard_before_its_first_frame() {
    for zoom in [5000.0, 12.0] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": true})).unwrap();
        app.set_screen_ppi(Some(144.0));
        app.session.execute("file.new", &json!({"width": 200, "height": 100, "canvas": "infinite"})).unwrap();
        let saved = vectorcraft_engine::doc::SavedView { name: "View".into(), center: craft_geom::Point::new(50.0, 50.0), zoom, rotation: 0.0 };
        app.session.execute("document.setup", &json!({"canvas": "standard"})).unwrap();
        *app.view_mut().unwrap() = crate::state::View::saved(&saved, vectorcraft_doc::CanvasKind::Infinite).unwrap();
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        let shown = app.view().unwrap().zoom;
        // 64,000% with 100% at 144 screen points for a document inch (72 pt).
        let max = 640.0 * 144.0 / 72.0;
        assert!((shown - zoom.min(max)).abs() < 1e-9, "saved at {zoom}, shown at {shown}");
    }
}

/// A zoom set on a new infinite document before its first frame comes into a standard canvas's range
/// when the canvas is made standard, also before that frame; one already in the range stays.
#[test]
fn a_zoom_set_before_the_first_frame_is_clamped_when_the_canvas_turns_standard() {
    for (percent, shown) in [(500_000, 640.0), (1_200, 12.0)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("prefs.set", &json!({"key": "displayPrintSize", "value": false})).unwrap();
        app.session.execute("file.new", &json!({"width": 200, "height": 100, "canvas": "infinite"})).unwrap();
        app.run("view.setZoom", json!({"zoom": percent})).unwrap();
        assert_eq!(app.view().unwrap().zoom, f64::from(percent) / 100.0);
        app.session.execute("document.setup", &json!({"canvas": "standard"})).unwrap();
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        let zoom = app.view().unwrap().zoom;
        assert!((zoom - shown).abs() < 1e-9, "set to {percent}%, shown at {zoom}");
    }
}

#[test]
fn an_empty_infinite_canvas_pans_farther_than_a_standard_canvas() {
    let pan_distance = |canvas| {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 200, "height": 100, "canvas": canvas})).unwrap();
        let ctx = crate::testing::ui_context();
        for _ in 0..3 {
            app_step(&mut app, &ctx, vec![]);
        }
        let before = app.canvas_view().unwrap();
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -8.0 * before.rect.height()),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::default(),
            source: egui::MouseWheelSource::Unknown,
        };
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(before.rect.center()), wheel]);
        (app.canvas_view().unwrap().center - before.center).length()
    };
    let standard = pan_distance("standard");
    let infinite = pan_distance("infinite");
    assert!(standard > 0.0 && infinite > 2.0 * standard, "the wheel pans farther on the infinite canvas: {infinite} vs. {standard}");
}

/// Fit Artboard in Window fits the active artboard as a turned view shows it: with the second of
/// two artboards active, at 45° all of it is on the canvas, and the two together are not.
#[test]
fn fit_artboard_fits_the_artboard_turned_with_the_view() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 612, "height": 792, "artboards": 2})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.view_mut().unwrap().artboard = 1;
    app.run("view.rotate", json!({"angle": 45})).unwrap();
    app.run("view.fitArtboard", json!({})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let view = app.canvas_view().unwrap();
    let boards: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let on_canvas = |r: craft_geom::Rect| view.quad(r).iter().all(|c| view.rect.contains(*c));
    assert!(on_canvas(boards[1]), "the turned active artboard is on the canvas: {:?} in {:?}", view.quad(boards[1]), view.rect);
    assert!(!on_canvas(boards[0].union(boards[1])), "fitted to the active artboard, not to both");
}

/// While the Type tool edits text, a zoom marquee that Cmd+Space started keeps its Space rules once
/// Cmd is let go: Space held since the press sizes it, and Space pressed again moves it on every
/// frame it stays held, without typing a space. With no marquee, Space types a space again, and
/// during an animated zoom drag it types none.
#[test]
fn space_moves_a_text_edit_zoom_marquee_after_cmd_is_let_go() {
    use egui::{Event, Modifiers};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    app.run("prefs.set", json!({"key": "animatedZoom", "value": false})).unwrap();
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let id = start_typing(&mut app, &ctx);
    let rect = app.canvas_view().unwrap().rect;
    let space = |pressed, modifiers| Event::Key { key: egui::Key::Space, physical_key: None, pressed, repeat: false, modifiers };
    let button = |pos, pressed, modifiers| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
    let out = typing_frame(&mut app, &ctx, vec![Event::Text("a".into())]);
    // The press starts on the canvas under the task bar: a press on the bar drags the bar.
    let at = under_task_bar(&out, rect);
    let z0 = app.view().unwrap().zoom;
    // Space held since the Cmd+Space press sizes the marquee, also once Cmd is let go.
    typing_frame(&mut app, &ctx, vec![Event::ModifiersChanged(Modifiers::COMMAND), space(true, Modifiers::COMMAND), Event::PointerMoved(at)]);
    typing_frame(&mut app, &ctx, vec![button(at, true, Modifiers::COMMAND)]);
    typing_frame(&mut app, &ctx, vec![Event::PointerMoved(at + vec2(50.0, 25.0))]);
    typing_frame(&mut app, &ctx, vec![Event::ModifiersChanged(Modifiers::NONE), Event::PointerMoved(at + vec2(80.0, 40.0))]);
    typing_frame(&mut app, &ctx, vec![Event::PointerMoved(at + vec2(100.0, 50.0))]);
    // Let go and pressed again, Space moves the marquee on this frame and the frames after it.
    typing_frame(&mut app, &ctx, vec![space(false, Modifiers::NONE)]);
    typing_frame(&mut app, &ctx, vec![space(true, Modifiers::NONE), Event::Text(" ".into()), Event::PointerMoved(at + vec2(120.0, 60.0))]);
    typing_frame(&mut app, &ctx, vec![Event::PointerMoved(at + vec2(140.0, 70.0))]);
    assert_eq!(plain(&app, id), "a", "the Space that moves the marquee types nothing");
    typing_frame(&mut app, &ctx, vec![space(false, Modifiers::NONE)]);
    typing_frame(&mut app, &ctx, vec![space(true, Modifiers::NONE), Event::Ime(egui::ImeEvent::Commit(" ".into()))]);
    assert_eq!(plain(&app, id), "a", "nor does a space an input method commits for it");
    // Let go, the drag sizes it again, and the release zooms to the moved marquee.
    typing_frame(&mut app, &ctx, vec![space(false, Modifiers::NONE), Event::PointerMoved(at + vec2(180.0, 95.0))]);
    typing_frame(&mut app, &ctx, vec![button(at + vec2(180.0, 95.0), false, Modifiers::NONE)]);
    // Moved by Space, the marquee spans 140 × 75 points; never moved, it would span 180 × 95.
    let to = |w: f32, h: f32| z0 * f64::from((rect.width() / w).min(rect.height() / h));
    let (moved, unmoved, zoom) = (to(140.0, 75.0), to(180.0, 95.0), app.view().unwrap().zoom);
    assert!((zoom - moved).abs() < (zoom - unmoved).abs(), "{z0} → {zoom}: zoomed to the moved marquee ({moved}), not {unmoved}");
    assert!(app.session.tool_wants_text(), "editing goes on");
    // With no marquee, Space types a space.
    typing_frame(&mut app, &ctx, vec![space(true, Modifiers::NONE), Event::Text(" ".into())]);
    typing_frame(&mut app, &ctx, vec![space(false, Modifiers::NONE)]);
    assert_eq!(plain(&app, id), "a ", "Space types a space");
    // With Animated Zoom, Space during the Cmd+Space drag does not type a space either.
    app.run("prefs.set", json!({"key": "animatedZoom", "value": true})).unwrap();
    // The zoom moved the text and its task bar.
    let at = under_task_bar(&typing_frame(&mut app, &ctx, vec![]), app.canvas_view().unwrap().rect);
    typing_frame(&mut app, &ctx, vec![Event::ModifiersChanged(Modifiers::COMMAND), space(true, Modifiers::COMMAND), Event::PointerMoved(at)]);
    typing_frame(&mut app, &ctx, vec![button(at, true, Modifiers::COMMAND)]);
    typing_frame(&mut app, &ctx, vec![Event::ModifiersChanged(Modifiers::NONE), space(false, Modifiers::NONE)]);
    typing_frame(&mut app, &ctx, vec![space(true, Modifiers::NONE), Event::Text(" ".into())]);
    typing_frame(&mut app, &ctx, vec![button(at, false, Modifiers::NONE)]);
    typing_frame(&mut app, &ctx, vec![space(false, Modifiers::NONE)]);
    assert_eq!(plain(&app, id), "a ", "the text is as typed");
}

#[test]
fn space_pressed_mid_drag_moves_what_the_tool_draws() {
    use egui::{Event, Modifiers};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.ui.view.smart_guides = false;
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let xf = app.canvas_view().unwrap();
    let space = |pressed| Event::Key { key: egui::Key::Space, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
    let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    // Press at `a`, drag to `b`, then hold Space while moving on by `by` and let go of both.
    let draw = |app: &mut VectorcraftApp, a: Pos2, b: Pos2, by: egui::Vec2| {
        frame(app, &ctx, vec![Event::PointerMoved(a)]);
        frame(app, &ctx, vec![button(a, true)]);
        frame(app, &ctx, vec![Event::PointerMoved(b)]);
        frame(app, &ctx, vec![space(true)]);
        frame(app, &ctx, vec![Event::PointerMoved(b + by)]);
        frame(app, &ctx, vec![space(false)]);
        frame(app, &ctx, vec![button(b + by, false)]);
    };
    let near = |p: Point, q: Point| p.distance(q) < 1e-3;
    let at = app.canvas_view().unwrap().rect.center() - vec2(100.0, 60.0);
    let center = app.view().unwrap().center;
    // The rectangle moves at its size instead of growing, and the view doesn't pan.
    app.select_tool("rectangle");
    draw(&mut app, at, at + vec2(80.0, 40.0), vec2(30.0, 20.0));
    assert_eq!(app.view().unwrap().center, center, "Space during a drag doesn't pan");
    let st = app.session.active().unwrap();
    let r = st.doc.node(st.selection.objects[0]).unwrap().path_data().unwrap().bounds().unwrap();
    assert!(
        near(Point::new(r.x0, r.y0), xf.to_doc(at + vec2(30.0, 20.0))) && near(Point::new(r.x1, r.y1), xf.to_doc(at + vec2(110.0, 60.0))),
        "{r:?}"
    );
    // The Pen's anchor being dragged out moves, handles and all.
    app.session.execute("select.none", &json!({})).unwrap();
    app.select_tool("pen");
    let a = at + vec2(0.0, 120.0);
    draw(&mut app, a, a + vec2(40.0, 0.0), vec2(20.0, 10.0));
    let st = app.session.active().unwrap();
    let anchor = st.doc.node(st.selection.objects[0]).unwrap().path_data().unwrap().subpaths[0].anchors[0];
    assert!(near(anchor.p, xf.to_doc(a + vec2(20.0, 10.0))) && near(anchor.h_out, xf.to_doc(a + vec2(60.0, 10.0))), "{anchor:?}");
}

#[test]
fn double_clicking_type_with_the_selection_tool_puts_the_caret_there() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = app.session.execute("text.create", &json!({"x": 100, "y": 150, "text": "Hello world", "size": 24})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.none", &json!({})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    let timed = |app: &mut VectorcraftApp, time: f64, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() }, |ui| show(app, ui));
        out.textures_delta.clear();
    };
    timed(&mut app, 0.0, vec![]);
    let xf = app.canvas_view().unwrap();
    let text = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not text"),
    };
    // Double-click the middle of the text.
    let b = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
    let at = xf.to_screen(b.center());
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    timed(&mut app, 1.0, vec![egui::Event::PointerMoved(at), button(true), button(false), button(true), button(false)]);
    // The framework holds a frame's second press for the next frame; the double-click it completes hands the text
    // to the Type tool two frames after that.
    timed(&mut app, 1.05, vec![]);
    timed(&mut app, 1.1, vec![]);
    timed(&mut app, 1.15, vec![]);
    // The Type tool edits the text, with the caret inside it, where it was clicked: typing goes
    // into the text, not to tool shortcuts (X would swap fill and stroke).
    assert_eq!(app.session.tool_id(), "type");
    assert!(app.session.tool_wants_text());
    let o = app.session.tool_options();
    assert_eq!(o["editing"], json!(id));
    let caret = o["caret"].as_u64().unwrap();
    assert!((1..11).contains(&caret), "caret {caret}");
    app.session.tool_text("X", app.view_info()).unwrap();
    let t = text(&app);
    assert_eq!((t.len(), t.find('X')), (12, Some(caret as usize)), "{t}");
}

#[test]
fn double_clicking_type_with_the_direct_selection_tool_puts_the_caret_there() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = app.session.execute("text.create", &json!({"x": 100, "y": 150, "text": "Hello world", "size": 24})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.none", &json!({})).unwrap();
    app.select_tool("directSelection");
    let ctx = crate::testing::ui_context();
    let timed = |app: &mut VectorcraftApp, time: f64, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() }, |ui| {
            show(app, ui);
            crate::shortcuts::escape(app, ui.ctx());
        });
        out.textures_delta.clear();
    };
    timed(&mut app, 0.0, vec![]);
    let xf = app.canvas_view().unwrap();
    let text = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not text"),
    };
    // Double-click the middle of the text with Direct Selection.
    let b = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
    let at = xf.to_screen(b.center());
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    timed(&mut app, 1.0, vec![egui::Event::PointerMoved(at), button(true), button(false), button(true), button(false)]);
    // The framework holds a frame's second press for the next frame; the double-click it completes hands the text
    // to the Type tool two frames after that.
    timed(&mut app, 1.05, vec![]);
    timed(&mut app, 1.1, vec![]);
    timed(&mut app, 1.15, vec![]);
    // The Type tool edits the text, with the caret inside it, where it was clicked: typing goes
    // into the text, not to tool shortcuts.
    assert_eq!(app.session.tool_id(), "type");
    assert!(app.session.tool_wants_text());
    let o = app.session.tool_options();
    assert_eq!(o["editing"], json!(id));
    let caret = o["caret"].as_u64().unwrap();
    assert!((1..11).contains(&caret), "caret {caret}");
    app.session.tool_text("X", app.view_info()).unwrap();
    let t = text(&app);
    assert_eq!((t.len(), t.find('X')), (12, Some(caret as usize)), "{t}");

    // Pressing Escape exits text editing and returns to Direct Selection tool.
    let esc = |pressed| egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
    timed(&mut app, 1.2, vec![esc(true), esc(false)]);
    assert_eq!(app.session.tool_id(), "directSelection");
    assert!(!app.session.tool_wants_text());
}

/// A double-click with Direct Selection on area type's frame where a port is edits the text: the
/// click handed to the Type tool puts the caret in it and loads no text from the port.
#[test]
fn double_clicking_type_on_a_port_with_the_direct_selection_tool_puts_the_caret_there() {
    use vectorcraft_tools::text::{Port, port_centre};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let params = json!({"x": 100, "y": 100, "text": "HHHHHHHH", "size": 48, "area": {"width": 300, "height": 100}});
    let id = app.session.execute("text.create", &params).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    app.select_tool("directSelection");
    let ctx = crate::testing::ui_context();
    let timed = |app: &mut VectorcraftApp, time: f64, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() }, |ui| show(app, ui));
        out.textures_delta.clear();
    };
    timed(&mut app, 0.0, vec![]);
    let xf = app.canvas_view().unwrap();
    let doc = app.session.active().unwrap().doc.clone();
    let NodeKind::Text(t) = &doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind else { panic!("not text") };
    let at = xf.to_screen(port_centre(t, Port::In, 1.0 / app.view_info().zoom).unwrap());
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    timed(&mut app, 1.0, vec![egui::Event::PointerMoved(at), button(true), button(false), button(true), button(false)]);
    timed(&mut app, 1.05, vec![]);
    timed(&mut app, 1.1, vec![]);
    timed(&mut app, 1.15, vec![]);
    assert_eq!(app.session.tool_id(), "type");
    assert!(app.session.tool_wants_text() && !app.session.tool_busy());
    let o = app.session.tool_options();
    // The in port is at the start of the first line.
    assert_eq!((&o["editing"], &o["caret"]), (&json!(id), &json!(0)));
}

/// Double-clicks still reach the text inside an isolated group when the task bar disappears.
/// Escape then ends editing before a second Escape leaves isolation.
#[test]
fn escape_while_editing_in_isolation_returns_to_selection_tool_and_keeps_isolation_until_second_escape() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let tid = app.session.execute("text.create", &json!({"x": 100, "y": 150, "text": "Nested hello", "size": 24})).unwrap()["id"].as_u64().unwrap();
    // Group the text inside a group.
    app.session.execute("select.all", &json!({})).unwrap();
    app.session.execute("object.group", &json!({})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    let timed = |app: &mut VectorcraftApp, time: f64, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() }, |ui| {
            show(app, ui);
            crate::shortcuts::escape(app, ui.ctx());
        });
        out.textures_delta.clear();
    };
    timed(&mut app, 0.0, vec![]);
    let xf = app.canvas_view().unwrap();
    let b = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(tid)).unwrap().geometric_bounds().unwrap();
    let at = xf.to_screen(b.center());
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let esc = |pressed| egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Default::default() };

    // 1st double-click on group enters isolation mode.
    timed(&mut app, 1.0, vec![egui::Event::PointerMoved(at), button(true), button(false), button(true), button(false)]);
    // The framework holds a frame's second press for the next frame; the double-click it completes isolates the group
    // two frames after that.
    timed(&mut app, 1.05, vec![]);
    timed(&mut app, 1.1, vec![]);
    timed(&mut app, 1.15, vec![]);
    assert!(app.session.active().unwrap().isolation.is_some(), "should be in isolation mode");
    assert_eq!(app.session.tool_id(), "selection");

    // 2nd double-click on the text inside the isolated group enters text editing.
    timed(&mut app, 2.0, vec![egui::Event::PointerMoved(at), button(true), button(false), button(true), button(false)]);
    timed(&mut app, 2.05, vec![]);
    timed(&mut app, 2.1, vec![]);
    assert_eq!(app.session.tool_id(), "type");
    assert!(app.session.tool_wants_text());
    assert!(app.session.active().unwrap().isolation.is_some(), "isolation mode still active while editing text");

    // 1st Escape exits text edit mode, returns to Selection tool, but keeps isolation mode.
    timed(&mut app, 3.0, vec![esc(true), esc(false)]);
    timed(&mut app, 3.1, vec![]);
    assert_eq!(app.session.tool_id(), "selection");
    assert!(!app.session.tool_wants_text());
    assert!(app.session.active().unwrap().isolation.is_some(), "1st Escape must NOT end isolation mode");

    // 2nd Escape exits isolation mode.
    timed(&mut app, 4.0, vec![esc(true), esc(false)]);
    timed(&mut app, 4.1, vec![]);
    assert_eq!(app.session.tool_id(), "selection");
    assert!(app.session.active().unwrap().isolation.is_none(), "2nd Escape must exit isolation mode");
}

/// One Escape leaves isolation mode from a sublayer two levels down, where Exit Isolation Mode goes
/// up one layer at a time.
#[test]
fn escape_leaves_an_isolated_sublayer_in_one_step() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let top = app.session.active().unwrap().doc.layers[0].id;
    let mid = app.session.execute("layer.newSublayer", &json!({"parent": top.0})).unwrap()["id"].as_u64().unwrap();
    let deep = app.session.execute("layer.newSublayer", &json!({"parent": mid})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("layer.setCurrent", &json!({"id": deep})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 20})).unwrap();
    app.session.execute("object.isolate", &json!({"id": deep})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    let timed = |app: &mut VectorcraftApp, time: f64, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() }, |ui| {
            show(app, ui);
            crate::shortcuts::escape(app, ui.ctx());
        });
        out.textures_delta.clear();
    };
    let esc = |pressed| egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
    timed(&mut app, 0.0, vec![]);
    assert_eq!(app.session.active().unwrap().isolation, Some(vectorcraft_doc::NodeId(deep)));
    timed(&mut app, 1.0, vec![esc(true), esc(false)]);
    timed(&mut app, 1.1, vec![]);
    assert_eq!(app.session.active().unwrap().isolation, None, "one Escape leaves every level");
}

/// The art the canvas hands the panels while a move is carried off it.
fn carried(ctx: &egui::Context) -> Option<Vec<vectorcraft_doc::NodeId>> {
    match craft::ui::runtime::drag::active::<crate::panel_drag::PanelDrag>(ctx).as_deref() {
        Some(crate::panel_drag::PanelDrag::Art { ids, .. }) => Some(ids.clone()),
        _ => None,
    }
}

/// A move with the Selection tool, or one the Direct or Group Selection tool makes of art it moves whole (#4233),
/// waits where it left the canvas while the panels get the art; released over a panel, the move goes back and
/// nothing is recorded.
#[test]
fn art_moved_off_the_canvas_waits_and_drops_on_the_panel() {
    for tool in ["selection", "directSelection", "groupSelection"] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let id = app.session.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
        let id = vectorcraft_doc::NodeId(id);
        app.session.execute("select.none", &json!({})).unwrap();
        app.select_tool(tool);
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        let view = app.canvas_view().unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let undo = app.session.active().unwrap().history.undo.len();
        let button = |pos: Pos2, pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let start = view.to_screen(Point::new(100.0, 100.0));
        let left = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0;
        let off = pos2(view.rect.right() + 50.0, view.rect.center().y);
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
        assert_eq!(app.session.active().unwrap().selection.whole(), [id], "{tool}: selected whole");
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start + vec2(40.0, 0.0))]);
        assert!(app.session.active().unwrap().interaction.is_some(), "{tool}: the move is live");
        let moved = left(&app);
        assert!(moved > 50.0, "{tool}: the art moved with the pointer");
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(off)]);
        frame(&mut app, &ctx, vec![]);
        assert!(app.session.active().unwrap().interaction.is_some(), "{tool}: the move waits, not cancels");
        assert_eq!(left(&app), moved, "{tool}: the art stays where it last moved");
        assert_eq!(carried(&ctx), Some(vec![id]), "{tool}");
        frame(&mut app, &ctx, vec![button(off, false)]);
        frame(&mut app, &ctx, vec![]);
        let st = app.session.active().unwrap();
        assert!(st.interaction.is_none(), "{tool}");
        assert_eq!(*st.doc, *before, "{tool}: the move goes back");
        assert_eq!(st.history.undo.len(), undo, "{tool}: nothing recorded");
    }
}

/// Art Alt-dragged off the canvas (a copy while it moves there) reaches the panels as the art the
/// drag started with, which is what stays when the release over a panel takes the copy back.
#[test]
fn art_alt_dragged_off_the_canvas_reaches_the_panels_as_the_original() {
    use egui::{Event, Modifiers};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = app.session.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    let id = vectorcraft_doc::NodeId(id);
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let view = app.canvas_view().unwrap();
    let before = app.session.active().unwrap().doc.clone();
    let button = |pos: Pos2, pressed: bool| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::ALT };
    let start = view.to_screen(Point::new(100.0, 100.0));
    let off = pos2(view.rect.right() + 50.0, view.rect.center().y);
    frame(&mut app, &ctx, vec![Event::ModifiersChanged(Modifiers::ALT), Event::PointerMoved(start), button(start, true)]);
    frame(&mut app, &ctx, vec![Event::PointerMoved(start + vec2(40.0, 0.0))]);
    let st = app.session.active().unwrap();
    assert_eq!(st.interaction.as_ref().map(|i| i.label.as_str()), Some("Copy"));
    assert!(!st.selection.objects.contains(&id), "the copy is selected while it moves");
    frame(&mut app, &ctx, vec![Event::PointerMoved(off)]);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(carried(&ctx), Some(vec![id]), "the panels get the original");
    frame(&mut app, &ctx, vec![button(off, false)]);
    frame(&mut app, &ctx, vec![]);
    let st = app.session.active().unwrap();
    assert!(st.interaction.is_none());
    assert_eq!(*st.doc, *before, "the copy goes, the original stays");
    assert!(st.doc.node(id).is_some());
}

/// #2826: a move taken off the canvas waits where it left it, and goes on with the pointer when it
/// comes back: it isn't dropped or put back.
#[test]
fn art_moved_off_the_canvas_resumes_when_the_pointer_returns() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = app.session.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let view = app.canvas_view().unwrap();
    let undo = app.session.active().unwrap().history.undo.len();
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let start = view.to_screen(Point::new(100.0, 100.0));
    let off = pos2(view.rect.right() + 50.0, view.rect.center().y);
    let left = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().x0;
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start + vec2(40.0, 0.0))]);
    let at_40 = left(&app);
    assert!(at_40 > 50.0, "the move is live");
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(off)]);
    assert!(app.session.active().unwrap().interaction.is_some(), "the move waits, not cancels");
    assert_eq!(left(&app), at_40, "the art stays where it last moved");
    // Back on the canvas it goes on with the pointer, further right.
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start + vec2(60.0, 0.0))]);
    assert!(app.session.active().unwrap().interaction.is_some(), "the move is live again");
    let at_60 = left(&app);
    assert!(at_60 > at_40, "the move resumes with the pointer: {at_40} → {at_60}");
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start + vec2(70.0, 0.0))]);
    frame(&mut app, &ctx, vec![button(start + vec2(70.0, 0.0), false)]);
    assert!(left(&app) > at_60, "released where the pointer was");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1, "one move, one undo step");
}

#[test]
fn cmd_released_while_carrying_art_suspends_snapping_when_pressed_again() {
    use egui::{Event, Modifiers};

    for outside_frames in [
        vec![],
        vec![vec![Event::ModifiersChanged(Modifiers::NONE)], vec![Event::ModifiersChanged(Modifiers::COMMAND)]],
        vec![vec![Event::ModifiersChanged(Modifiers::NONE), Event::ModifiersChanged(Modifiers::COMMAND)]],
    ] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        let guide_x = 173.4;
        app.run("guide.add", json!({"pos": guide_x, "vertical": true})).unwrap();
        app.select_tool("directSelection");
        app.ui.task_bar = false;
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);

        let view = app.canvas_view().unwrap();
        let from = view.to_screen(Point::new(150.0, 150.0));
        let near_guide = view.to_screen(Point::new(172.0, 150.0));
        let outside = pos2(view.rect.right() + 50.0, view.rect.center().y);
        let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::COMMAND };
        let left = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().x0;

        frame(&mut app, &ctx, vec![Event::ModifiersChanged(Modifiers::COMMAND), Event::PointerMoved(from), button(from, true)]);
        assert_eq!(app.session.tool_id(), "selection", "Cmd/Ctrl lends Selection");
        frame(&mut app, &ctx, vec![Event::PointerMoved(near_guide)]);
        let snapped = left(&app);
        assert!((snapped + 50.0 - guide_x).abs() < 0.001, "the drag starts with snapping");
        frame(&mut app, &ctx, vec![Event::PointerMoved(outside)]);
        assert_eq!(carried(&ctx), Some(vec![vectorcraft_doc::NodeId(id)]));

        let release_cmd = !outside_frames.is_empty();
        for events in outside_frames {
            frame(&mut app, &ctx, events);
        }
        assert_eq!(left(&app), snapped, "modifier changes while carrying preserve the preview");

        frame(&mut app, &ctx, vec![Event::PointerMoved(near_guide)]);
        let returned = left(&app);
        if release_cmd {
            assert!(returned < snapped - 1.0, "Cmd/Ctrl pressed again suspends snapping: {returned}");
        } else {
            assert_eq!(returned, snapped, "continuously held Cmd/Ctrl keeps snapping");
        }
        frame(&mut app, &ctx, vec![button(near_guide, false)]);
    }
}

/// A point on the canvas of `rect` just under the Contextual Task Bar of the frame `out`, or `rect`'s centre with no bar.
fn under_task_bar(out: &egui::FullOutput, rect: egui::Rect) -> Pos2 {
    let nodes = out.platform_output.accesskit_update.as_ref().map_or(&[][..], |u| &u.nodes[..]);
    let bar = nodes.iter().find(|(_, n)| n.label() == Some(BAR)).and_then(|(_, n)| n.bounds());
    bar.map_or(rect.center(), |b| pos2(rect.center().x - 100.0, b.y1 as f32 + 20.0))
}

/// While the Type tool edits text, keys typed at a caret, Backspace and caret moves inside text of one style leave the
/// menus as they are: what the rows read from the text stays the same. A caret move into text of another style, a
/// selected range and a press that moves the caret there build the menus' states again, and the rows show the new state.
#[test]
fn keys_in_edited_text_rebuild_the_menus_only_when_the_rows_read_a_change() {
    use craft::keymap::CommandRef;
    use craft::ui::runtime::commands::CommandState;
    use egui::Event;
    // The menus' key holds the process's plug-in revision and font generation: another test's plug-in or font, or the
    // end of the installed-font scan, would build them again.
    if !crate::testing::in_own_process("canvas::tests::keys_in_edited_text_rebuild_the_menus_only_when_the_rows_read_a_change") {
        return;
    }
    vectorcraft_text::FontDb::global().family_list();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    typing_frame(&mut app, &ctx, vec![Event::Text("abc".into())]);
    typing_frame(&mut app, &ctx, vec![]);
    // "bc" underlined, the caret after it: typed characters take the underline.
    app.session.set_tool_option("select", &json!({"start": 1, "end": 3}));
    app.run("ui.character.toggle", json!({"key": "underline"})).unwrap();
    app.session.set_tool_option("select", &json!({"start": 3, "end": 3}));
    typing_frame(&mut app, &ctx, vec![]);
    typing_frame(&mut app, &ctx, vec![]);
    let underline = CommandRef::with_params("ui.character.toggle", json!({"key": "underline"}));
    let underlined = |app: &VectorcraftApp| app.menu_states().get(&underline).and_then(CommandState::is_checked);
    assert_eq!(underlined(&app), Some(true), "the caret takes the underline");
    let key = |key, pressed, modifiers| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
    let tapped = |k| vec![vec![key(k, true, egui::Modifiers::NONE)], vec![key(k, false, egui::Modifiers::NONE)]];
    let rebuilds = |app: &mut VectorcraftApp, steps: Vec<Vec<Event>>| {
        let before = app.menu_rebuilds();
        for events in steps {
            typing_frame(app, &ctx, events);
        }
        app.menu_rebuilds() - before
    };
    // A real key sends its press with the character, then its release.
    let typed: Vec<Vec<Event>> = (0..20)
        .flat_map(|_| {
            [vec![key(egui::Key::X, true, egui::Modifiers::NONE), Event::Text("x".into())], vec![key(egui::Key::X, false, egui::Modifiers::NONE)]]
        })
        .collect();
    assert_eq!(rebuilds(&mut app, typed), 0, "20 characters typed at a caret");
    let backspaces: Vec<Vec<Event>> = (0..10).flat_map(|_| tapped(egui::Key::Backspace)).collect();
    assert_eq!(rebuilds(&mut app, backspaces), 0, "10 Backspaces at a caret");
    assert_eq!(plain(&app, id), format!("abc{}", "x".repeat(10)));
    // The first caret move ends the typing session, an undo step of its own; the next ones move the caret alone.
    let undo = |app: &VectorcraftApp| app.session.active().map(|d| d.history.undo.len());
    let steps = undo(&app);
    assert_eq!(rebuilds(&mut app, tapped(egui::Key::ArrowLeft)), 1, "the typing session ends");
    assert_eq!(undo(&app), steps.map(|n| n + 1), "the typing is one undo step");
    let lefts: Vec<Vec<Event>> = (0..5).flat_map(|_| tapped(egui::Key::ArrowLeft)).collect();
    assert_eq!(rebuilds(&mut app, lefts), 0, "5 caret moves inside underlined text");
    assert_eq!(app.session.tool_options()["caret"], json!(7));
    assert_eq!(underlined(&app), Some(true));
    // Home moves the caret before "a", which has no underline.
    assert_eq!(rebuilds(&mut app, tapped(egui::Key::Home)), 1, "a caret move into text of another style");
    assert_eq!(underlined(&app), Some(false), "the row follows the caret's style");
    // A click at the caret leaves what the rows read as it is.
    let at = app.canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
    let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    let revision = app.session.active().map(|d| d.revision);
    assert_eq!(rebuilds(&mut app, vec![vec![Event::PointerMoved(at), button(true)], vec![button(false)]]), 0, "a click at the caret");
    assert_eq!(app.session.active().map(|d| d.revision), revision, "the click changes no revision");
    // Shift+Right selects "a": the range comes, and each Shift+Right that grows it reads the new range.
    let shift_right =
        vec![vec![key(egui::Key::ArrowRight, true, egui::Modifiers::SHIFT)], vec![key(egui::Key::ArrowRight, false, egui::Modifiers::SHIFT)]];
    assert_eq!(rebuilds(&mut app, shift_right.clone()), 1, "a selected range");
    assert_eq!(rebuilds(&mut app, shift_right), 1, "a grown range");
    assert_eq!(app.session.tool_options()["end"], json!(2));
    // A press inside the underlined text moves the caret there before the release comes.
    let inside = app.canvas_view().unwrap().to_screen(Point::new(140.0, 100.0));
    let press = |pressed| Event::PointerButton { pos: inside, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    assert_eq!(rebuilds(&mut app, vec![vec![Event::PointerMoved(inside), press(true)]]), 1, "a press in underlined text");
    rebuilds(&mut app, vec![vec![press(false)]]);
    assert_eq!(underlined(&app), Some(true));
    assert!(app.session.tool_wants_text(), "editing goes on");
}

/// With Show East Asian Options on, the Glyphs panel menu's glyph form rows read all the text of the edited object at a
/// caret: a Delete that leaves the caret's style as it was but changes the forms the text has builds the menus again.
#[test]
fn a_delete_that_changes_the_glyph_forms_of_edited_text_rebuilds_the_menus() {
    use craft::keymap::CommandRef;
    use craft::ui::runtime::commands::CommandState;
    use egui::Event;
    // The end of the installed-font scan would build the menus again without the Delete.
    vectorcraft_text::FontDb::global().family_list();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    app.session.prefs.show_east_asian_options = true;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    typing_frame(&mut app, &ctx, vec![Event::Text("abc".into())]);
    typing_frame(&mut app, &ctx, vec![]);
    // "a" in Traditional Forms, the caret after it: "bc" keep the default forms.
    app.session.set_tool_option("select", &json!({"start": 0, "end": 1}));
    app.run("ui.glyphs.glyphForm", json!({"form": "traditional"})).unwrap();
    app.session.set_tool_option("select", &json!({"start": 1, "end": 1}));
    typing_frame(&mut app, &ctx, vec![]);
    typing_frame(&mut app, &ctx, vec![]);
    let traditional = CommandRef::with_params("ui.glyphs.glyphForm", json!({"form": "traditional"}));
    let checked = |app: &VectorcraftApp| app.menu_states().get(&traditional).and_then(CommandState::is_checked);
    assert_eq!(checked(&app), Some(false), "not all of the text is in Traditional Forms");
    let delete = |pressed| Event::Key { key: egui::Key::Delete, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    let before = app.menu_rebuilds();
    for _ in 0..2 {
        typing_frame(&mut app, &ctx, vec![delete(true)]);
        typing_frame(&mut app, &ctx, vec![delete(false)]);
    }
    assert_eq!(plain(&app, id), "a");
    assert!(app.menu_rebuilds() > before, "the forms of the text changed");
    assert_eq!(checked(&app), Some(true), "all of the text is in Traditional Forms");
}

/// At a caret, the Character panel menu's Superscript row checks all the text of the edited object: a Delete that
/// leaves the caret's style as it was but takes away the last character in another position builds the menus again.
#[test]
fn a_delete_that_changes_the_styles_of_edited_text_rebuilds_the_menus() {
    use craft::keymap::CommandRef;
    use craft::ui::runtime::commands::CommandState;
    use egui::Event;
    // The end of the installed-font scan would build the menus again without the Delete.
    vectorcraft_text::FontDb::global().family_list();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    typing_frame(&mut app, &ctx, vec![Event::Text("abc".into())]);
    typing_frame(&mut app, &ctx, vec![]);
    // "a" in superscript, the caret after it: "bc" keep the normal position.
    app.session.set_tool_option("select", &json!({"start": 0, "end": 1}));
    app.run("type.superscript", json!({})).unwrap();
    app.session.set_tool_option("select", &json!({"start": 1, "end": 1}));
    typing_frame(&mut app, &ctx, vec![]);
    typing_frame(&mut app, &ctx, vec![]);
    let superscript = CommandRef::with_params("type.superscript", serde_json::Value::Null);
    let checked = |app: &VectorcraftApp| app.menu_states().get(&superscript).and_then(CommandState::is_checked);
    assert_eq!(checked(&app), Some(false), "not all of the text is superscript");
    let delete = |pressed| Event::Key { key: egui::Key::Delete, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    let before = app.menu_rebuilds();
    for _ in 0..2 {
        typing_frame(&mut app, &ctx, vec![delete(true)]);
        typing_frame(&mut app, &ctx, vec![delete(false)]);
    }
    assert_eq!(plain(&app, id), "a");
    assert!(app.menu_rebuilds() > before, "the styles of the text changed");
    assert_eq!(checked(&app), Some(true), "all of the text is superscript");
}

/// The first Backspace in the edited text of a saved document gives it unsaved changes: File › Save turns on at that
/// key, though the caret's style and the menus' revision stay as they were.
#[test]
fn a_key_that_leaves_unsaved_changes_in_edited_text_turns_save_on() {
    use craft::keymap::CommandRef;
    use egui::Event;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    typing_frame(&mut app, &ctx, vec![Event::Text("abc".into())]);
    typing_frame(&mut app, &ctx, vec![]);
    let st = app.session.active_mut().unwrap();
    st.path = Some("saved.vectorcraft".into());
    st.mark_saved();
    // A caret move ends the typing session; the document is saved as it stands.
    let key = |key, pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    typing_frame(&mut app, &ctx, vec![key(egui::Key::End, true)]);
    typing_frame(&mut app, &ctx, vec![key(egui::Key::End, false)]);
    app.session.active_mut().unwrap().mark_saved();
    typing_frame(&mut app, &ctx, vec![]);
    typing_frame(&mut app, &ctx, vec![]);
    let save = CommandRef::new("file.save");
    let enabled = |app: &VectorcraftApp| app.menu_states().get(&save).map(|s| s.is_enabled());
    assert_eq!(enabled(&app), Some(false), "a saved document");
    typing_frame(&mut app, &ctx, vec![key(egui::Key::Backspace, true)]);
    typing_frame(&mut app, &ctx, vec![key(egui::Key::Backspace, false)]);
    assert_eq!(plain(&app, id), "ab");
    assert!(app.session.active().is_some_and(|d| d.is_dirty()), "the deleted character is an unsaved change");
    assert_eq!(enabled(&app), Some(true), "Save turns on");
}

/// Selected text is tinted. With Preferences › Type › Invert Colors Under Selected Text on, a window that can invert
/// colors inverts them under the text and outlines the selection before painting the scroll bars.
/// Every halo segment paints before the thin outline segments. Other windows keep the tint.
/// A caret inverts nothing.
#[test]
fn selected_text_is_inverted_with_the_preference_on_where_the_window_can() {
    const TINT: Color32 = Color32::from_rgba_unmultiplied_const(60, 120, 255, 90);
    const INVERTED: Color32 = Color32::from_rgb(1, 254, 3);
    let painted = |out: &egui::FullOutput| crate::tests_labels::flat_painted_shapes(&out.shapes);
    let position = |shapes: &[Shape], color: Color32| {
        shapes.iter().position(|shape| match shape {
            Shape::Mesh(mesh) => mesh.vertices.iter().any(|v| v.color == color),
            Shape::Rect(rect) => rect.fill == color,
            _ => false,
        })
    };
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    app.ui.screen_mode = 0;
    let ctx = crate::testing::ui_context();
    let mut outline_colors = None;
    ctx.run_ui(Default::default(), |ui| {
        let env = craft::ui::runtime::env::Env::of(ui);
        let overlay = &env.tokens.tokens().color.overlay;
        outline_colors = Some([overlay.halo, overlay.marquee].map(craft::ui::style::rgba_color));
    })
    .textures_delta
    .clear();
    let [halo_color, line_color] = outline_colors.unwrap();
    start_typing(&mut app, &ctx);
    typing_frame(&mut app, &ctx, vec![egui::Event::Text("abc".into())]);
    // Stands in for the GPU's drawing: the triangles' bounds in a color nothing else has.
    let invert: InvertTriangles = std::sync::Arc::new(|rect, triangles| {
        let bounds = egui::Rect::from_points(triangles.as_flattened());
        assert!(!triangles.is_empty() && rect.intersects(bounds));
        Shape::rect_filled(bounds, 0.0, INVERTED)
    });
    for (preference, can_invert) in [(false, false), (false, true), (true, false), (true, true)] {
        app.session.execute("prefs.set", &json!({"key": "invertTextSelection", "value": preference})).unwrap();
        app.services.invert_triangles = can_invert.then(|| invert.clone());
        app.session.set_tool_option("select", &json!({"start": 0, "end": 2}));
        let shapes = painted(&typing_frame(&mut app, &ctx, vec![]));
        let inverted = preference && can_invert;
        let inversion = position(&shapes, INVERTED);
        assert_eq!(
            (position(&shapes, TINT).is_some(), inversion.is_some()),
            (!inverted, inverted),
            "preference {preference}, can invert {can_invert}"
        );
        if let Some(inversion) = inversion {
            let canvas = app.canvas_view().unwrap().rect;
            // The vertical track is a narrow rectangle that runs along the right edge of the canvas.
            let scrollbar = shapes.iter().position(|shape| {
                let Shape::Rect(track) = shape else { return false };
                let track = track.rect;
                canvas.contains_rect(track)
                    && track.height() > canvas.height() / 2.0
                    && track.width() < track.height()
                    && canvas.right() - track.right() < track.width()
            });
            let scrollbar = scrollbar.expect("the canvas paints its vertical scroll bar");
            assert!(inversion < scrollbar, "inversion paints below the scroll bar");

            let near = shapes[inversion].visual_bounding_rect().expand(1.0);
            let strokes: Vec<_> = shapes[inversion + 1..scrollbar]
                .iter()
                .filter_map(|shape| {
                    let Shape::Path(path) = shape else { return None };
                    (path.points.len() == 2 && path.points.iter().all(|&point| near.contains(point))).then_some(path)
                })
                .collect();
            let (halos, lines) = strokes.split_at(strokes.len() / 2);
            assert!(halos.len() > 1, "the outline spans multiple segments");
            assert_eq!(halos.len(), lines.len(), "each segment has two strokes");
            for (halo, line) in halos.iter().zip(lines) {
                assert_eq!(halo.stroke.color, egui::epaint::ColorMode::Solid(halo_color));
                assert_eq!(line.stroke.color, egui::epaint::ColorMode::Solid(line_color));
                assert_eq!(halo.points, line.points, "both strokes follow the same segment");
                assert!(halo.stroke.width > line.stroke.width, "the halo extends beyond the light stroke");
            }
        }
        app.session.set_tool_option("select", &json!({"start": 2, "end": 2}));
        let shapes = painted(&typing_frame(&mut app, &ctx, vec![]));
        assert!(position(&shapes, TINT).is_none() && position(&shapes, INVERTED).is_none(), "a caret");
        assert_eq!(app.session.can_invert_text_selection, can_invert, "automation hears whether the window can");
    }
}

/// With every pass taking 0.3 s, T tapped once chooses the Type tool for good: its release reaches the app in
/// the pass after its press. A click on the canvas then starts point type and the keys type into it, also when
/// T's release and the click's press come in one pass.
#[test]
fn a_tapped_type_tool_key_keeps_the_type_tool_when_each_pass_is_slow() {
    use egui::Event;
    for release_with_press in [false, true] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 640, "height": 480})).unwrap();
        let ctx = crate::testing::ui_context();
        let mut time = 0.0;
        let mut frame = |app: &mut VectorcraftApp, events: Vec<Event>| {
            time += 0.3;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1260.0, 850.0))),
                time: Some(time),
                events,
                ..Default::default()
            };
            crate::testing::app_frame(app, &ctx, raw)
        };
        frame(&mut app, vec![]);
        let at = app.canvas_view().unwrap().to_screen(Point::new(200.0, 200.0));
        let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let [down, up] = tap(egui::Key::T);
        frame(&mut app, vec![Event::PointerMoved(at), down, Event::Text("t".into())]);
        if release_with_press {
            frame(&mut app, vec![up, button(true)]);
        } else {
            frame(&mut app, vec![up]);
            frame(&mut app, vec![button(true)]);
        }
        frame(&mut app, vec![button(false)]);
        frame(&mut app, vec![]);
        assert_eq!(app.session.tool_id(), "type", "release with the press: {release_with_press}");
        let id = app.session.tool_options()["editing"].as_u64().expect("the click starts point type");
        frame(&mut app, vec![Event::Text("X".into())]);
        assert_eq!(plain(&app, id), "X", "release with the press: {release_with_press}");
    }
}

#[test]
fn the_canvas_type_editor_uses_the_interface_language() {
    use crate::i18n::LangExt as _;

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let former = crate::i18n::current();
    start_typing(&mut app, &ctx);
    crate::i18n::set_current(crate::i18n::Lang::from_code("fr").unwrap());
    let out = typing_frame(&mut app, &ctx, vec![egui::Event::Text("Bonjour".into())]);
    crate::i18n::set_current(former);

    let nodes = out.platform_output.accesskit_update.unwrap().nodes;
    assert!(nodes.iter().any(|(_, node)| node.role() == egui::accesskit::Role::MultilineTextInput && node.label() == Some("Texte")));
}

/// Returns a key press and its release.
fn tap(key: egui::Key) -> [egui::Event; 2] {
    [true, false].map(|pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() })
}

/// Arrows, Home, End, Tab, Enter and clipboard events go to the Type tool in order with the text
/// of the same frame, and each Enter types a line break.
#[test]
fn the_type_tool_takes_text_and_editing_keys_in_the_order_they_came() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    let text = |t: &str| egui::Event::Text(t.into());
    typing_frame(&mut app, &ctx, vec![text("ax")]);
    // ← moves the caret before the text that follows it goes in.
    typing_frame(&mut app, &ctx, [tap(egui::Key::ArrowLeft).to_vec(), vec![text("b")]].concat());
    assert_eq!(plain(&app, id), "abx");
    // Home and End move the caret before the text that follows each goes in.
    typing_frame(&mut app, &ctx, [tap(egui::Key::Home).to_vec(), vec![text("0")], tap(egui::Key::End).to_vec(), vec![text("9")]].concat());
    assert_eq!(plain(&app, id), "0abx9");
    // Tab and a paste go in between the texts around them.
    let paste = egui::Event::Paste("p".into());
    typing_frame(&mut app, &ctx, [vec![text("t")], tap(egui::Key::Tab).to_vec(), vec![text("u"), paste, text("q")]].concat());
    assert_eq!(plain(&app, id), "0abx9t\tupq");
    // Enter types its line break between the texts around it, once for each press.
    typing_frame(&mut app, &ctx, [vec![text("1")], tap(egui::Key::Enter).to_vec(), tap(egui::Key::Enter).to_vec(), vec![text("2")]].concat());
    assert_eq!(plain(&app, id), "0abx9t\tupq1\n\n2");
    // A key that comes before a composition starts in the same frame still moves the caret.
    typing_frame(&mut app, &ctx, [tap(egui::Key::Home).to_vec(), vec![preedit("k", 1)]].concat());
    typing_frame(&mut app, &ctx, vec![preedit("", 0), egui::Event::Ime(egui::ImeEvent::Commit("k".into()))]);
    assert_eq!(plain(&app, id), "0abx9t\tupq1\n\nk2");
}

/// The caret of edited type blinks on the canvas, and a forward Delete, which leaves the caret where it is, shows it at
/// once.
#[test]
fn a_forward_delete_starts_the_text_carets_blink_over() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    typing_frame(&mut app, &ctx, vec![egui::Event::Text("abc".into())]);
    typing_frame(&mut app, &ctx, tap(egui::Key::Home).to_vec());
    let caret = |app: &mut VectorcraftApp| {
        let view = app.view_info();
        app.session
            .overlays(view)
            .into_iter()
            .find_map(|o| match o {
                Overlay::TextCaret { a, b, at, .. } => Some((a, b, at)),
                _ => None,
            })
            .expect("the Type tool has a caret")
    };
    // Whether the frame `after` seconds after the last one paints the caret.
    let caret_painted = |app: &mut VectorcraftApp, after: f64, events: Vec<egui::Event>| {
        let time = ctx.input(|i| i.time) + after;
        let out = typing_frame_at(app, &ctx, Some(time), events);
        let xf = app.canvas_view().unwrap();
        let (a, b, _) = caret(app);
        let (a, b) = (xf.to_screen(a), xf.to_screen(b));
        let along = |points: &[Pos2]| matches!(points, [p, q] if p.distance(a) < 1.5 && q.distance(b) < 1.5);
        flat_shapes(out.shapes).iter().any(|shape| match shape {
            Shape::LineSegment { points, .. } => along(points),
            Shape::Path(path) => along(&path.points),
            _ => false,
        })
    };
    assert!(caret_painted(&mut app, 0.01, vec![]), "on after a move");
    assert!((0..100).any(|_| !caret_painted(&mut app, 0.05, vec![])), "it turns off");
    let before = caret(&mut app);
    caret_painted(&mut app, 0.01, tap(egui::Key::Delete).to_vec());
    assert_eq!(plain(&app, id), "bc");
    assert_eq!(caret(&mut app), before, "Delete leaves the caret endpoints and text offset unchanged");
    assert!(caret_painted(&mut app, 0.01, vec![]), "on after the Delete");
}

/// A caret rotated onto its side still hosts a focused editor rather than leaving keys to the canvas.
#[test]
fn rotated_point_and_area_text_keep_the_editor_keys() {
    // Vertical type turns every glyph a quarter turn, so its caret is horizontal at 0°.
    for (area, vertical, angle) in [
        (false, false, 0.0_f64),
        (false, false, 90.0),
        (true, false, 0.0),
        (true, false, 30.0),
        (true, false, 90.0),
        (true, false, -90.0),
        (true, false, 89.0),
        (false, true, 0.0),
    ] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 640, "height": 480})).unwrap();
        let y = if area { 195.0 } else { 248.0 };
        let mut params = json!({"x": 210, "y": y, "text": "Seed word", "size": 36, "vertical": vertical});
        if area {
            params["area"] = json!({"width": 210, "height": 120});
        }
        let made = app.session.execute("text.create", &params).unwrap();
        let id = made["id"].as_u64().unwrap();
        app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
        let origin = Point::new(255.0, 232.0);
        if angle != 0.0 {
            app.session.execute("object.rotate", &json!({"angle": angle, "origin": [origin.x, origin.y]})).unwrap();
        }
        app.select_tool("type");
        let ctx = crate::testing::ui_context();
        ctx.enable_accesskit();
        let mut time = 0.0;
        let mut frame = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
            time += 0.05;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1260.0, 850.0))),
                time: Some(time),
                events,
                ..Default::default()
            };
            crate::testing::app_frame(app, &ctx, raw)
        };
        frame(&mut app, vec![]);
        let local = if vertical {
            let b = &made["bounds"];
            let at = |k: &str| b[k].as_f64().unwrap();
            Point::new(at("x") + at("width") / 2.0, at("y") + at("height") / 2.0)
        } else {
            Point::new(226.0, if area { 219.0 } else { 237.0 })
        };
        let at = app.canvas_view().unwrap().to_screen(origin + (Affine::rotate(-angle.to_radians()) * (local - origin).to_point()).to_vec2());
        let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        frame(&mut app, vec![egui::Event::PointerMoved(at), press(true)]);
        frame(&mut app, vec![press(false)]);
        frame(&mut app, vec![]);
        let out = frame(&mut app, tap(egui::Key::End).to_vec());
        assert_eq!(app.session.tool_options()["editing"], json!(id), "{area} {vertical} {angle}");
        assert_eq!(app.session.tool_options()["caret"], json!(9), "End goes to the editor at {angle}");
        let tree = out.platform_output.accesskit_update.expect("the canvas accessibility tree");
        assert!(tree.nodes.iter().any(|(id, node)| *id == tree.focus && node.role() == egui::accesskit::Role::MultilineTextInput));

        frame(&mut app, vec![egui::Event::Text("X".into())]);
        assert_eq!(plain(&app, id), "Seed wordX");
        frame(&mut app, tap(egui::Key::Backspace).to_vec());
        assert_eq!(plain(&app, id), "Seed word");
        // In a vertical column the caret steps back a character with Up Arrow.
        frame(&mut app, tap(if vertical { egui::Key::ArrowUp } else { egui::Key::ArrowLeft }).to_vec());
        assert_eq!(app.session.tool_options()["caret"], json!(8));
        frame(&mut app, vec![egui::Event::Paste("!".into())]);
        assert_eq!(plain(&app, id), "Seed wor!d");
        let screen_mode = app.ui.screen_mode;
        frame(&mut app, tap(egui::Key::F).to_vec());
        assert_eq!(app.ui.screen_mode, screen_mode);
    }
}

/// The blank corner of a rotated frame's bounding box cannot take the editor from another frame.
#[test]
fn area_type_click_edits_the_frame_under_the_pointer() {
    for angle in [0.0_f64, 30.0] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.ui.task_bar = false;
        app.session.execute("file.new", &json!({"width": 640, "height": 480})).unwrap();
        let mut add_frame = |y, text| {
            let made = app
                .session
                .execute("text.create", &json!({"x": 210, "y": y, "text": text, "size": 24, "area": {"width": 220, "height": 70}}))
                .unwrap();
            made["id"].as_u64().unwrap()
        };
        let lower = add_frame(205, "Lower");
        let upper = add_frame(265, "Upper");
        app.session.execute("select.set", &json!({"ids": [upper]})).unwrap();
        let origin = Point::new(320.0, 300.0);
        app.session.execute("object.rotate", &json!({"angle": angle, "origin": [origin.x, origin.y]})).unwrap();
        app.select_tool("type");

        let ctx = crate::testing::ui_context();
        ctx.enable_accesskit();
        let mut time = 0.0;
        let mut frame = |app: &mut VectorcraftApp, events| {
            time += 0.05;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1260.0, 850.0))),
                time: Some(time),
                events,
                ..Default::default()
            };
            crate::testing::app_frame(app, &ctx, raw)
        };
        frame(&mut app, vec![]);
        // This point is inside the lower frame. At 30° it is also in the upper frame's page bounds, outside its path.
        let at = app.canvas_view().unwrap().to_screen(Point::new(224.0, 225.0));
        let press =
            |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        frame(&mut app, vec![egui::Event::PointerMoved(at), press(at, true)]);
        frame(&mut app, vec![press(at, false)]);
        frame(&mut app, vec![]);
        let out = frame(&mut app, tap(egui::Key::End).to_vec());
        assert_eq!(app.session.tool_options()["editing"], json!(lower), "upper frame at {angle}°");
        let tree = out.platform_output.accesskit_update.expect("the canvas accessibility tree");
        assert!(tree.nodes.iter().any(|(id, node)| *id == tree.focus && node.role() == egui::accesskit::Role::MultilineTextInput));

        frame(&mut app, vec![egui::Event::Text("X".into())]);
        assert_eq!(plain(&app, lower), "LowerX");
        assert_eq!(plain(&app, upper), "Upper");

        frame(&mut app, tap(egui::Key::Escape).to_vec());
        frame(&mut app, vec![]);
        assert!(!app.session.tool_wants_text());
        app.select_tool("type");
        frame(&mut app, vec![]);
        // Click well below and to the right of the upper frame's only line, away from its edges.
        let empty_interior = origin + (Affine::rotate(-angle.to_radians()) * Point::new(45.0, 15.0)).to_vec2();
        let at = app.canvas_view().unwrap().to_screen(empty_interior);
        frame(&mut app, vec![egui::Event::PointerMoved(at), press(at, true)]);
        frame(&mut app, vec![press(at, false)]);
        frame(&mut app, vec![]);
        assert_eq!(app.session.tool_options()["editing"], json!(upper), "empty interior at {angle}°");
    }
}

/// Enter keeps each key event's modifiers while sharing a frame with typed text.
#[test]
fn shift_enter_types_a_soft_return_in_order_with_plain_enter() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    let text = |t: &str| egui::Event::Text(t.into());
    let enter =
        |modifiers| [true, false].map(|pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers });
    typing_frame(
        &mut app,
        &ctx,
        [vec![text("a")], enter(egui::Modifiers::SHIFT).to_vec(), vec![text("b")], enter(egui::Modifiers::NONE).to_vec(), vec![text("c")]].concat(),
    );
    assert_eq!(plain(&app, id), "a\u{2028}b\nc");
}

/// Within one frame, Home between two texts, Tab inside a line, and Backspace after a paste each
/// act on the text as the events before them left it.
#[test]
fn home_tab_and_backspace_act_on_the_text_before_them_in_the_frame() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    let text = |t: &str| egui::Event::Text(t.into());
    typing_frame(&mut app, &ctx, vec![text("abc")]);
    typing_frame(&mut app, &ctx, [vec![text("d")], tap(egui::Key::Home).to_vec(), vec![text("0")]].concat());
    assert_eq!(plain(&app, id), "0abcd");
    typing_frame(&mut app, &ctx, [tap(egui::Key::ArrowRight).to_vec(), tap(egui::Key::Tab).to_vec(), vec![text("t")]].concat());
    assert_eq!(plain(&app, id), "0a\ttbcd");
    typing_frame(&mut app, &ctx, [tap(egui::Key::End).to_vec(), vec![egui::Event::Paste("pq".into())], tap(egui::Key::Backspace).to_vec()].concat());
    assert_eq!(plain(&app, id), "0a\ttbcdp");
}

/// Cmd/Ctrl+Enter bound to a command runs the command and types no line break, also when a plain
/// Enter comes in the same frame. Unbound, it ends editing and keeps the text.
#[test]
fn a_command_on_cmd_enter_runs_without_typing_a_line_break() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    let cmd_enter = [true, false].map(|pressed| egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });
    typing_frame(&mut app, &ctx, vec![egui::Event::Text("a".into())]);
    app.run("shortcuts.set", json!({"id": "view.grid", "shortcut": "Cmd+Enter"})).unwrap();
    typing_frame(&mut app, &ctx, vec![]);
    let grid = app.ui.view.grid;
    typing_frame(&mut app, &ctx, cmd_enter.to_vec());
    let ran = (plain(&app, id), app.ui.view.grid, app.session.tool_wants_text());
    typing_frame(&mut app, &ctx, [tap(egui::Key::Enter).to_vec(), cmd_enter.to_vec()].concat());
    app.run("shortcuts.reset", json!({})).unwrap();
    typing_frame(&mut app, &ctx, vec![]);
    assert_eq!((ran.0.as_str(), ran.1, ran.2), ("a", !grid, true), "Cmd+Enter runs Show Grid only");
    assert_eq!((plain(&app, id).as_str(), app.ui.view.grid), ("a\n", grid), "Enter types a line break and Cmd+Enter runs Show Grid");
    assert!(app.session.tool_wants_text(), "a bound Cmd+Enter does not end editing");
    typing_frame(&mut app, &ctx, cmd_enter.to_vec());
    assert_eq!(plain(&app, id), "a\n", "nothing is bound to Cmd+Enter: no line break");
    assert!(!app.session.tool_wants_text(), "unbound, Cmd+Enter ends editing");
    assert_eq!(app.session.tool_id(), "selection");
}

/// Cmd+Enter (Ctrl+Enter on Windows and Linux) ends editing like Escape: a repeat of it, and text,
/// keys and a paste after it in the same frame, leave the type as it was. Enter, Shift+Enter and
/// Ctrl+Enter on macOS still type line breaks.
#[test]
fn cmd_enter_ends_text_editing_and_keeps_the_text() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    let key = |pressed, repeat, modifiers| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat, modifiers };
    let mac_ctrl = egui::Modifiers { ctrl: true, ..Default::default() };
    typing_frame(&mut app, &ctx, vec![egui::Event::Text("a".into())]);
    typing_frame(&mut app, &ctx, vec![key(true, false, egui::Modifiers::NONE), key(false, false, egui::Modifiers::NONE)]);
    typing_frame(&mut app, &ctx, vec![key(true, false, egui::Modifiers::SHIFT), key(false, false, egui::Modifiers::SHIFT)]);
    // Off macOS Ctrl is the command key, so a Ctrl-only Enter is Cmd+Enter there.
    let mac = cfg!(target_os = "macos");
    if mac {
        typing_frame(&mut app, &ctx, vec![key(true, false, mac_ctrl), key(false, false, mac_ctrl)]);
    }
    let typed = if mac { "a\n\u{2028}\n" } else { "a\n\u{2028}" };
    assert_eq!(plain(&app, id), typed);
    assert!(app.session.tool_wants_text());
    let held = vec![
        key(true, false, egui::Modifiers::COMMAND),
        key(true, true, egui::Modifiers::COMMAND),
        egui::Event::Text("b".into()),
        egui::Event::Key { key: egui::Key::Backspace, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() },
        egui::Event::Paste("c".into()),
        egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() },
    ];
    typing_frame(&mut app, &ctx, held);
    assert!(!app.session.tool_wants_text(), "editing ended");
    assert_eq!(app.session.tool_id(), "selection");
    assert_eq!(plain(&app, id), typed, "the text is kept, and nothing after the chord changes it");
    assert_eq!(app.session.active().unwrap().selection.objects, vec![vectorcraft_doc::NodeId(id)], "the type stays selected");
    typing_frame(&mut app, &ctx, vec![key(true, true, egui::Modifiers::COMMAND)]);
    typing_frame(&mut app, &ctx, vec![key(false, false, egui::Modifiers::COMMAND)]);
    assert!(!app.any_dialog_open(), "the repeats of the chord open no dialog");
    assert_eq!(plain(&app, id), typed);
}

/// While the IME composes, Cmd+Enter is the IME's: it does not end editing, drop the marked text or
/// type a line break, in the frame that starts the composition or in a later one.
#[test]
fn cmd_enter_while_composing_keeps_the_composition_and_editing() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    let cmd_enter = [true, false].map(|pressed| egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });
    typing_frame(&mut app, &ctx, vec![egui::Event::Text("a".into())]);
    typing_frame(&mut app, &ctx, [vec![preedit("か", 1)], cmd_enter.to_vec()].concat());
    assert!(app.session.tool_composing(), "the same frame keeps the composition");
    assert!(app.session.tool_wants_text(), "the same frame keeps editing");
    assert_eq!(plain(&app, id), "aか", "the same frame keeps the marked text and types no line break");
    typing_frame(&mut app, &ctx, cmd_enter.to_vec());
    assert!(app.session.tool_composing(), "a later frame keeps the composition");
    assert!(app.session.tool_wants_text(), "a later frame keeps editing");
    assert_eq!(plain(&app, id), "aか", "a later frame keeps the marked text and types no line break");
}

/// #4711: Shift pressed and released while a corner handle is held still scales proportionally and
/// then freely again at once, without waiting for the pointer to move.
#[test]
fn a_modifier_changed_mid_scale_applies_with_the_pointer_held_still() {
    use egui::{Event, Modifiers};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.ui.view.smart_guides = false;
    app.ui.view.snap_to_point = false;
    let id = app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let xf = app.canvas_view().unwrap();
    let with = |app: &mut VectorcraftApp, mut events: Vec<Event>, modifiers: Modifiers| {
        events.insert(0, Event::ModifiersChanged(modifiers));
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), events, ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| show(app, ui));
        out.textures_delta.clear();
    };
    let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    let height =
        |app: &VectorcraftApp| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap().height();
    // The pointer's screen points are f32: the scaled height is within their precision of the exact one.
    let near = |h: f64, want: f64| (h - want).abs() < 1e-4;
    let corner = xf.to_screen(Point::new(200.0, 150.0));
    let to = xf.to_screen(Point::new(300.0, 150.0));
    with(&mut app, vec![Event::PointerMoved(corner)], Modifiers::NONE);
    with(&mut app, vec![button(corner, true)], Modifiers::NONE);
    with(&mut app, vec![Event::PointerMoved(to)], Modifiers::NONE);
    assert!(near(height(&app), 50.0), "a free scale keeps the height: {}", height(&app));
    with(&mut app, vec![], Modifiers::SHIFT);
    assert!(near(height(&app), 90.0), "Shift scales proportionally at once: {}", height(&app));
    with(&mut app, vec![], Modifiers::NONE);
    assert!(near(height(&app), 50.0), "releasing Shift frees it at once: {}", height(&app));
    with(&mut app, vec![button(to, false)], Modifiers::NONE);
    assert!(app.session.active().unwrap().interaction.is_none(), "committed");
}

#[test]
fn shift_changed_mid_repeater_spacing_drag_applies_with_the_pointer_held_still() {
    use egui::{Event, Modifiers};
    use vectorcraft_tools::repeater::RepeaterHandles;

    for live in [true, false] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 75, "y": 60, "width": 200, "height": 160})).unwrap();
        app.run("shape.rectangle", json!({"x": 300, "y": 60, "width": 10, "height": 10})).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run("object.repeater.make", json!({"extentW": 20, "extentH": 20, "spaceX": 40, "spaceY": 30})).unwrap();
        app.select_tool("selection");
        app.ui.task_bar = false;
        app.ui.view.rulers = false;
        app.ui.view.smart_guides = false;
        app.ui.view.snap_to_point = false;
        app.ui.view.snap_to_grid = false;
        app.ui.view.snap_to_pixel = false;
        app.ui.view.snap_to_glyph = false;
        app.session.prefs.real_time_drawing = live;
        let steps = app.session.active().unwrap().history.undo.len();
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        let xf = app.canvas_view().unwrap();
        let view = app.view_info();
        let at = app.session.with_tool_context(view, |cx| RepeaterHandles::of(cx.doc, cx.selection).unwrap().spacing_at);
        let from = xf.to_screen(at);
        let to = xf.to_screen(at + craft_geom::Vec2::new(10.0, 0.0));
        let button = |pos, pressed, modifiers| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
        let check = |app: &mut VectorcraftApp, expected: [f64; 2]| {
            let info = app.session.execute("object.repeater.info", &json!({})).unwrap();
            for (key, want) in ["spaceX", "spaceY"].into_iter().zip(expected) {
                let got = info["repeaters"][0][key].as_f64().unwrap();
                // Allow for the pointer's f32 precision and rounding to 0.01 pt.
                assert!((got - want).abs() < 0.02, "{key}: expected {want}, got {got} with Real-time Drawing {live}");
            }
        };
        let start = [40.0, 30.0];
        let across = [60.0, 30.0];
        let even = [60.0, 50.0];
        frame(&mut app, &ctx, vec![Event::PointerMoved(from)]);
        frame(&mut app, &ctx, vec![button(from, true, Modifiers::NONE)]);
        check(&mut app, start);
        frame(&mut app, &ctx, vec![Event::PointerMoved(to)]);
        check(&mut app, if live { across } else { start });
        frame(&mut app, &ctx, vec![Event::ModifiersChanged(Modifiers::SHIFT)]);
        check(&mut app, if live { even } else { start });
        frame(&mut app, &ctx, vec![Event::ModifiersChanged(Modifiers::NONE)]);
        check(&mut app, if live { across } else { start });
        let released = if live {
            Modifiers::NONE
        } else {
            frame(&mut app, &ctx, vec![Event::ModifiersChanged(Modifiers::SHIFT)]);
            check(&mut app, start);
            Modifiers::SHIFT
        };
        frame(&mut app, &ctx, vec![button(to, false, released)]);
        check(&mut app, if live { across } else { even });
        assert_eq!(app.session.active().unwrap().history.undo.len(), steps + 1);
        app.run("edit.undo", json!({})).unwrap();
        check(&mut app, start);
    }
}

/// Backtick switches a moved Selection drag's live preview while the pointer stays still.
#[test]
fn backtick_changed_mid_selection_drag_applies_with_the_pointer_held_still() {
    use egui::Event;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let tile = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("object.pattern.make", json!({"ids": [tile], "name": "Dots", "width": 20, "height": 20})).unwrap();
    app.run("object.pattern.done", json!({})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "swatch": "Dots"})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool("selection");
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    app.ui.view.smart_guides = false;
    app.ui.view.snap_to_point = false;
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let xf = app.canvas_view().unwrap();
    let from = xf.to_screen(Point::new(125.0, 125.0));
    let to = xf.to_screen(Point::new(145.0, 125.0));
    let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let key = |pressed| Event::Key { key: egui::Key::Backtick, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
    let node = |app: &VectorcraftApp| app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
    let pattern_x = |node: &vectorcraft_doc::Node| {
        let vectorcraft_color::Paint::Pattern { xf, .. } = node.appearance.fill_paint() else { panic!("pattern fill expected") };
        xf.as_coeffs()[4]
    };
    let before = node(&app);
    frame(&mut app, &ctx, vec![Event::PointerMoved(from), button(from, true)]);
    frame(&mut app, &ctx, vec![Event::PointerMoved(to)]);
    let moved = node(&app);
    assert!((moved.geometric_bounds().unwrap().x0 - before.geometric_bounds().unwrap().x0 - 20.0).abs() < 0.001);
    frame(&mut app, &ctx, vec![key(true)]);
    let pattern_only = node(&app);
    assert_eq!(pattern_only.geometric_bounds(), before.geometric_bounds(), "Backtick restores geometry in the live preview");
    assert!((pattern_x(&pattern_only) - pattern_x(&before) - 20.0).abs() < 0.001, "Backtick moves the pattern in the live preview");
    frame(&mut app, &ctx, vec![key(false)]);
    let ordinary = node(&app);
    assert_eq!(ordinary.geometric_bounds(), moved.geometric_bounds(), "releasing Backtick restores the ordinary move in the live preview");
    assert!((pattern_x(&ordinary) - pattern_x(&before)).abs() < 0.001, "the ordinary move restores the pattern matrix");
    frame(&mut app, &ctx, vec![button(to, false)]);
}

/// Backtick pressed while a flare's rings' end point is placed places the rings anew, with the
/// pointer held still.
#[test]
fn backtick_places_a_flares_rings_anew_with_the_pointer_held_still() {
    use egui::Event;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("flare");
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    app.ui.view.smart_guides = false;
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let xf = app.canvas_view().unwrap();
    let from = xf.to_screen(Point::new(100.0, 100.0));
    let to = xf.to_screen(Point::new(130.0, 100.0));
    let end = xf.to_screen(Point::new(180.0, 160.0));
    assert!(app.canvas_view().unwrap().rect.contains(end));
    let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let key = |pressed| Event::Key { key: egui::Key::Backtick, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
    let rings = |app: &VectorcraftApp| {
        let st = app.session.doc().unwrap();
        let g = st.doc.node(st.selection.objects[0]).unwrap();
        let vectorcraft_doc::NodeKind::Group { children, .. } = &g.kind else { panic!("flare is a group") };
        children.iter().filter(|c| c.name.as_deref() == Some("Ring")).map(|c| c.geometric_bounds().unwrap()).collect::<Vec<_>>()
    };
    // Frames a sixtieth of a second apart while the pointer moves, and a second apart with it
    // still, so it counts as still once it stops.
    let mut time = 0.0;
    let mut step = |app: &mut VectorcraftApp, events: Vec<Event>| {
        time += if events.iter().any(|e| matches!(e, Event::PointerMoved(_))) { 1.0 / 60.0 } else { 1.0 };
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| show(app, ui));
        out.textures_delta.clear();
    };
    step(&mut app, vec![Event::PointerMoved(from), button(from, true)]);
    step(&mut app, vec![Event::PointerMoved(to)]);
    step(&mut app, vec![button(to, false)]);
    step(&mut app, vec![Event::PointerMoved(end - vec2(5.0, 5.0))]);
    step(&mut app, vec![Event::PointerMoved(end)]);
    step(&mut app, vec![]);
    step(&mut app, vec![]);
    let before = rings(&app);
    assert_eq!(before.len(), 10);
    assert!(before.iter().all(|r| r.center().y > 90.0 && r.center().x > 90.0), "the rings run towards the pointer: {before:?}");
    step(&mut app, vec![key(true)]);
    let after = rings(&app);
    assert_eq!(after.len(), 10);
    assert_ne!(after, before, "~ places the rings anew");
    step(&mut app, vec![key(false)]);
    assert_eq!(rings(&app), after, "letting ~ go keeps the placement");
}

/// The events eframe's winit integration sends for a pen (Windows Ink) or a finger: a touch
/// with its pressure, and the mouse it stands in for (#491).
fn pen(phase: egui::TouchPhase, pos: Pos2, force: f32) -> Vec<egui::Event> {
    let touch = egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos, force: Some(force) };
    let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    match phase {
        egui::TouchPhase::Start => vec![touch, egui::Event::PointerMoved(pos), button(true)],
        egui::TouchPhase::Move => vec![touch, egui::Event::PointerMoved(pos)],
        egui::TouchPhase::End | egui::TouchPhase::Cancel => vec![touch, button(false), egui::Event::PointerGone],
    }
}

/// The pen turned to its eraser end, with `pressure`.
fn eraser_end(pressure: f32) -> Option<craft::behavior::PointerSample> {
    let mut sample = craft::behavior::PointerSample::new(pressure);
    sample.eraser = true;
    Some(sample)
}

/// #764: turning the pen to its eraser end selects the Eraser, and turning it back to the tip
/// selects the tool before it, as the reference app's help describes ("Erase parts of a path
/// using a stylus pen"). Each turn acts once.
#[test]
fn the_eraser_end_selects_the_eraser_and_the_tip_brings_back_the_tool() {
    let (mut app, stylus, ctx) = pen_app();
    app.select_tool("paintbrush");
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush", "the tip hovers");
    stylus.set(eraser_end(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser", "the eraser end hovers");
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser");
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush", "the tip brings back the tool before");
    assert_eq!(app.ui.group_tool.get(vectorcraft_tools::catalog::group_of("paintbrush").unwrap()).map(String::as_str), Some("paintbrush"));

    // A turn acts once: a tool that becomes active while the eraser end stays in stays, and
    // the tip doesn't replace a tool other than the Eraser.
    stylus.set(eraser_end(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser");
    app.session.select_tool("pencil", app.view_info()).unwrap();
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "pencil");
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "pencil");
}

/// #764: the eraser end erases what it crosses, also when it comes in and presses in one
/// frame; the tool before it does not paint a stroke.
#[test]
fn the_eraser_end_erases() {
    let (mut app, stylus, ctx) = pen_app();
    app.session.execute("shape.rectangle", &json!({"x": 300, "y": 200, "width": 100, "height": 100})).unwrap();
    app.select_tool("paintbrush");
    let steps = app.session.journal.len();
    let xf = app.canvas_view().unwrap();
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let [a, b, c] = [280.0, 350.0, 420.0].map(|x| xf.to_screen(Point::new(x, 250.0)));
    stylus.set(eraser_end(0.6));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(a), button(a, true)]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(b)]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(c)]);
    frame(&mut app, &ctx, vec![button(c, false)]);
    let cmds: Vec<&str> = app.session.journal.since(steps).iter().map(|(c, _)| c.as_str()).collect();
    assert_eq!(cmds, ["path.eraseRegion"], "one Eraser step, no Paintbrush stroke");
    assert_eq!(app.session.active().unwrap().doc.layers[0].children().unwrap().len(), 2, "the rectangle cut in two");
}

/// #764: a turn of the pen while a press is held takes effect after the release.
#[test]
fn a_flip_during_a_press_waits_for_the_release() {
    let (mut app, stylus, ctx) = pen_app();
    app.select_tool("paintbrush");
    let xf = app.canvas_view().unwrap();
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let [a, b, c] = [100.0, 150.0, 200.0].map(|x| xf.to_screen(Point::new(x, 100.0)));
    stylus.set(tip(0.5));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(a), button(a, true)]);
    stylus.set(eraser_end(0.5));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(b)]);
    assert_eq!(app.session.tool_id(), "paintbrush");
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(c), button(c, false)]);
    assert_eq!(app.session.tool_id(), "paintbrush");
    assert_eq!(app.session.journal.last().unwrap().0, "path.freehand", "the stroke ends with the Paintbrush");
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser", "the frame after the release");
}

/// With Use Pressure Pen on, a pen that lands lightly and then presses harder without moving has Bloat work at the
/// harder pressure while it is held.
#[test]
fn a_still_pen_pressed_harder_works_harder() {
    let (mut app, stylus, ctx) = pen_app();
    app.session.execute("shape.rectangle", &json!({"x": 300, "y": 200, "width": 100, "height": 100})).unwrap();
    app.select_tool("bloat");
    app.session.set_tool_option("usePressure", &json!(true));
    let at = app.canvas_view().unwrap().to_screen(Point::new(400.0, 250.0));
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    stylus.set(tip(0.25));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at), button(true)]);
    stylus.set(tip(0.75));
    // Half a second of the frames egui counts as a sixtieth of a second each.
    for _ in 0..30 {
        frame(&mut app, &ctx, vec![]);
    }
    frame(&mut app, &ctx, vec![button(false)]);
    let (command, params) = app.session.journal.last().unwrap().clone();
    assert_eq!(command, "object.liquify");
    let pressures: Vec<f64> = params["points"].as_array().unwrap().iter().map(|p| p[2].as_f64().unwrap()).collect();
    assert!(pressures.len() > 1, "the hold adds to the stroke: {pressures:?}");
    assert!(pressures[1..].iter().all(|p| *p > pressures[0]), "at the harder pressure: {pressures:?}");
}

/// A selected Hand tracks its drag in the framework, outside the document tool's grab.
#[test]
fn turning_the_pen_during_a_hand_drag_waits_for_release() {
    let (mut app, stylus, ctx) = pen_app();
    app.select_tool("hand");
    let at = app.canvas_view().unwrap().rect.center();
    let to = at + egui::vec2(30.0, 20.0);
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    stylus.set(tip(0.5));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at), button(at, true)]);
    stylus.set(eraser_end(0.5));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(to)]);
    assert_eq!(app.session.tool_id(), "hand");
    frame(&mut app, &ctx, vec![button(to, false)]);
    assert_eq!(app.session.tool_id(), "hand");
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser");
}

/// #764: a tool chosen while the eraser end stands in (the toolbar and shortcuts call
/// `select_tool`; menus and MCP run `tool.select`) stays when the tip comes back.
#[test]
fn a_tool_chosen_while_the_eraser_end_stands_in_stays() {
    let (mut app, stylus, ctx) = pen_app();
    app.select_tool("paintbrush");
    stylus.set(eraser_end(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser");
    app.select_tool("rectangle");
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "rectangle");

    stylus.set(eraser_end(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser");
    app.run("tool.select", json!({"tool": "eraser"})).unwrap();
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser", "the Eraser chosen again stays too");
}

/// A sample of the framework's tablet reader (the native Wayland one), with `pressure` and the end `eraser`.
fn tablet_sample(pressure: f32, eraser: bool) -> Option<craft::tablet::Sample> {
    Some(craft::tablet::Sample { pressure, eraser, ..Default::default() })
}

/// Native Wayland: the eraser end the framework's tablet reader reports, written through `stylus::pen_feed`, selects
/// the Eraser, and the tip brings back the tool before.
#[test]
fn a_tablet_readers_eraser_end_selects_the_eraser_and_the_tip_brings_back_the_tool() {
    let (mut app, stylus, ctx) = pen_app();
    let feed = crate::stylus::pen_feed(stylus);
    app.select_tool("paintbrush");
    feed(tablet_sample(0.0, true));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser", "the eraser end hovers");
    feed(tablet_sample(0.0, false));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush", "the tip brings back the tool before");
    feed(None);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush", "the pen leaving changes no tool");
}

/// Native Wayland: the pressure of the framework's tablet reader, written through `stylus::pen_feed` before each move
/// as the reader does, reaches the Paintbrush, so a Calligraphic brush with Size on Pressure paints a wider stroke at
/// full pressure than at 0.2.
#[test]
fn a_tablet_readers_pressure_sets_a_calligraphic_strokes_width() {
    let (mut app, stylus, ctx) = pen_app();
    let feed = crate::stylus::pen_feed(stylus);
    let params = json!({"size": 10, "roundness": 100, "angle": 0, "variation": [0, 0, 8], "modes": ["fixed", "fixed", "pressure"]});
    let name = app.run("brush.new", json!({"type": "calligraphic", "name": "Pen", "params": params})).unwrap()["name"].clone();
    app.run("brush.setCurrent", json!({"name": name})).unwrap();
    app.select_tool("paintbrush");
    let xf = app.canvas_view().unwrap();
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let mut width = |y: f64, pressure: f32| {
        let [a, b, c] = [100.0, 200.0, 300.0].map(|x| xf.to_screen(Point::new(x, y)));
        feed(tablet_sample(pressure, false));
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(a), button(a, true)]);
        for at in [b, c] {
            feed(tablet_sample(pressure, false));
            frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
        }
        // The reader reports the lift as the release's frame begins.
        feed(tablet_sample(0.0, false));
        frame(&mut app, &ctx, vec![button(c, false)]);
        assert_eq!(app.session.journal.last().unwrap().0, "brush.freehand", "a brushed Paintbrush stroke");
        let stroke = app.session.active().unwrap().doc.layers[0].children().unwrap().last().map(|n| n.id.0);
        app.run("object.expandBrush", json!({"ids": [stroke]})).unwrap();
        let st = app.session.active().unwrap();
        let painted = st.doc.layers[0].children().unwrap().last().and_then(|n| n.geometric_bounds());
        painted.map_or(0.0, |b| b.height())
    };
    let light = width(100.0, 0.2);
    let heavy = width(300.0, 1.0);
    assert!(light > 0.0, "the light stroke paints");
    assert!(heavy > light * 1.5, "full pressure paints wider than 0.2: {heavy} against {light}");
}

/// #764: a mouse moving while the eraser end stands in does not change the tool, and an Eraser
/// chosen before the eraser end comes in stays when the tip comes back.
#[test]
fn a_mouse_and_an_explicit_eraser_change_nothing() {
    let (mut app, stylus, ctx) = pen_app();
    app.select_tool("paintbrush");
    stylus.set(None);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush", "a mouse");
    stylus.set(eraser_end(0.0));
    frame(&mut app, &ctx, vec![]);
    stylus.set(None);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser", "a mouse between the turns");
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush");

    app.select_tool("eraser");
    stylus.set(eraser_end(0.0));
    frame(&mut app, &ctx, vec![]);
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser", "chosen before the eraser end came in");
}

/// #764: the host reads the pen over every window. A turn made while the pointer is outside
/// this window takes effect when the pointer comes in, and a turn there and back does not
/// change the tool.
#[test]
fn a_turn_over_another_window_waits_for_the_pointer() {
    let (mut app, stylus, ctx) = pen_app();
    app.select_tool("paintbrush");
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    let inside = egui::Event::PointerMoved(Pos2::new(400.0, 300.0));
    frame(&mut app, &ctx, vec![egui::Event::PointerGone]);
    stylus.set(eraser_end(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush", "the pointer is in another window");
    frame(&mut app, &ctx, vec![inside.clone()]);
    assert_eq!(app.session.tool_id(), "eraser", "the pointer came in");

    frame(&mut app, &ctx, vec![egui::Event::PointerGone]);
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser");
    frame(&mut app, &ctx, vec![inside.clone()]);
    assert_eq!(app.session.tool_id(), "paintbrush");

    frame(&mut app, &ctx, vec![egui::Event::PointerGone]);
    stylus.set(eraser_end(0.0));
    frame(&mut app, &ctx, vec![]);
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![inside]);
    assert_eq!(app.session.tool_id(), "paintbrush", "turned there and back outside");
}

/// #764: the tip brings back the Perspective Grid tool as it was, with a grid hidden by Hide
/// Grid still hidden (choosing the tool afresh shows the grid).
#[test]
fn the_tip_brings_back_the_perspective_grid_tool_without_showing_the_grid() {
    let (mut app, stylus, ctx) = pen_app();
    let visible =
        |app: &VectorcraftApp| vectorcraft_tools::distort::perspective::PerspectiveGrid::current(&app.session.active().unwrap().doc).visible;
    app.select_tool("perspectiveGrid");
    assert!(visible(&app));
    app.session.execute("perspective.grid.show", &json!({"visible": false})).unwrap();
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    stylus.set(eraser_end(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "eraser");
    stylus.set(tip(0.0));
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.session.tool_id(), "perspectiveGrid");
    assert!(!visible(&app), "the grid stays hidden");
}

/// #491: a pen tap whose press and lift come in one frame selects what it tapped, and the
/// lift (the pointer gone with it) doesn't drag the selection to the canvas's centre.
#[test]
fn a_pen_tap_within_one_frame_clicks_where_it_tapped() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let id = app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.none", &json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    app.select_tool("selection");
    let before = app.session.active().unwrap().doc.art_bounds();
    let at = app.canvas_view().unwrap().to_screen(Point::new(150.0, 150.0));
    let mut tap = pen(egui::TouchPhase::Start, at, 0.5);
    tap.extend(pen(egui::TouchPhase::End, at, 0.5));
    frame(&mut app, &ctx, tap);
    frame(&mut app, &ctx, vec![]);
    let doc = app.session.active().unwrap();
    assert_eq!(doc.selection.objects, vec![vectorcraft_doc::NodeId(id)]);
    assert_eq!(doc.doc.art_bounds(), before, "the tap moved nothing");
}

/// The Contextual Task Bar's Lock button locks the selected member in isolation mode and the
/// selected group outside isolation mode.
#[test]
fn the_task_bar_lock_button_locks_selected_art_in_isolation_mode() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    // Plain paths: a basic shape shows its properties in Lock's place.
    let square =
        |x: f64| json!({"anchors": [{"x": x, "y": 130}, {"x": x + 40.0, "y": 130}, {"x": x + 40.0, "y": 170}, {"x": x, "y": 170}], "closed": true});
    let a = app.session.execute("path.create", &square(150.0)).unwrap()["id"].clone();
    let b = app.session.execute("path.create", &square(210.0)).unwrap()["id"].clone();
    app.session.execute("select.set", &json!({"ids": [a.clone(), b.clone()]})).unwrap();
    let g = app.session.execute("object.group", &json!({})).unwrap()["id"].clone();
    app.select_tool("selection");
    let click_lock = |app: &mut VectorcraftApp| {
        let name = lock_name(app);
        click(app, &name);
    };
    let locked = |app: &VectorcraftApp, id: &serde_json::Value| {
        app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().locked
    };
    app.session.execute("object.isolate", &json!({"id": g.clone()})).unwrap();
    app.session.execute("select.set", &json!({"ids": [a.clone()]})).unwrap();
    click_lock(&mut app);
    assert!(locked(&app, &a), "the selected member is locked in isolation mode");
    assert!(!locked(&app, &b), "the other member stays unlocked");
    assert_eq!(app.ui.status, "", "no error");
    app.session.execute("object.exitIsolation", &json!({})).unwrap();
    app.session.execute("select.set", &json!({"ids": [g.clone()]})).unwrap();
    click_lock(&mut app);
    assert!(locked(&app, &g), "the group is locked outside isolation mode");
}

/// #6333: the Contextual Task Bar's Unite is the Pathfinder panel's Shape Mode. A click unites
/// the selection into one path; Alt-click makes a live compound shape and keeps the originals;
/// selected members of a compound shape take Add instead of being united; the Compound Shapes
/// setting swaps click and Alt-click.
#[test]
fn the_task_bar_unite_makes_a_compound_shape_on_alt_click() {
    let two_squares = || {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let a = app.session.execute("shape.rectangle", &json!({"x": 150, "y": 100, "width": 60, "height": 60})).unwrap()["id"].clone();
        let b = app.session.execute("shape.rectangle", &json!({"x": 180, "y": 130, "width": 60, "height": 60})).unwrap()["id"].clone();
        app.session.execute("select.set", &json!({"ids": [a, b]})).unwrap();
        app.select_tool("selection");
        app
    };
    let click_unite = |app: &mut VectorcraftApp, mods: egui::Modifiers| on_canvas(app, |rig| rig.click_with("Unite", mods));
    let top = |app: &VectorcraftApp| {
        let top = app.session.active().unwrap().doc.layers[0].children().unwrap();
        (top.len(), top.iter().filter(|n| n.is_compound_shape()).count())
    };
    let mut app = two_squares();
    click_unite(&mut app, egui::Modifiers::NONE);
    assert_eq!(top(&app), (1, 0), "a click unites into one path");

    let mut app = two_squares();
    click_unite(&mut app, egui::Modifiers::ALT);
    assert_eq!(top(&app), (1, 1), "Alt-click makes a compound shape");

    // Both members selected and set to Minus Front: Unite gives them Add, keeping the shape.
    let shape = app.session.active().unwrap().selection.objects[0];
    let members: Vec<_> = app.session.active().unwrap().doc.node(shape).unwrap().children().unwrap().iter().map(|n| n.id.0).collect();
    app.session.execute("select.set", &json!({"ids": members})).unwrap();
    app.session.execute("object.compoundShape.setMode", &json!({"mode": vectorcraft_doc::ShapeMode::Subtract.name()})).unwrap();
    assert_eq!(
        vectorcraft_engine::cmd::selected_member_modes(&app.session),
        [vectorcraft_doc::ShapeMode::Subtract, vectorcraft_doc::ShapeMode::Subtract]
    );
    click_unite(&mut app, egui::Modifiers::NONE);
    assert_eq!(top(&app), (1, 1), "the compound shape is kept");
    assert_eq!(
        vectorcraft_engine::cmd::selected_member_modes(&app.session),
        [vectorcraft_doc::ShapeMode::Add, vectorcraft_doc::ShapeMode::Add],
        "the members take Add"
    );

    // With the Compound Shapes setting on, click and Alt-click swap.
    let mut app = two_squares();
    app.run("window.pathfinder.compoundShapes", json!({})).unwrap();
    click_unite(&mut app, egui::Modifiers::NONE);
    assert_eq!(top(&app), (1, 1), "with the setting on, a click makes a compound shape");
    let mut app = two_squares();
    app.run("window.pathfinder.compoundShapes", json!({})).unwrap();
    click_unite(&mut app, egui::Modifiers::ALT);
    assert_eq!(top(&app), (1, 0), "with the setting on, Alt-click is permanent");
}

/// The name of the Contextual Task Bar's Lock button: Lock with the key Object › Lock › Selection has, as
/// the menus write it on this platform.
fn lock_name(app: &mut VectorcraftApp) -> String {
    on_canvas(app, |rig| {
        rig.fx.settle();
        match crate::menus::shortcut_of(&rig.app(), "object.lock") {
            Some(chord) => format!("Lock ({})", chord.display(crate::keymap::platform())),
            None => "Lock".to_string(),
        }
    })
}

/// The Contextual Task Bar's Lock button names Lock's key as the menus write it on this platform
/// (Ctrl+2 on Windows and Linux, ⌘2 on macOS), follows a key set in Keyboard Shortcuts, and names no
/// key when Lock has none.
#[test]
fn the_task_bar_lock_button_names_the_key_of_this_platform() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let a = app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].clone();
    let b = app.session.execute("shape.rectangle", &json!({"x": 80, "y": 10, "width": 40, "height": 40})).unwrap()["id"].clone();
    app.session.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    app.session.execute("object.group", &json!({})).unwrap();
    app.select_tool("selection");
    let shown = |app: &mut VectorcraftApp, name: &str| on_canvas(app, |rig| rig.target(name).is_some());
    let mac = crate::keymap::platform() == craft::keymap::Platform::Mac;
    let default = if mac { "Lock (⌘2)" } else { "Lock (Ctrl+2)" };
    assert_eq!(lock_name(&mut app), default, "Lock's default key on this platform");
    assert!(shown(&mut app, default), "the button is named {default:?}");
    if !mac {
        assert!(!shown(&mut app, "Lock (⌘2)"), "no macOS key name on this platform");
    }
    app.run("shortcuts.set", json!({"id": "object.lock", "shortcut": "Cmd+Shift+9", "force": true})).unwrap();
    let rebound = if mac { "Lock (⇧⌘9)" } else { "Lock (Ctrl+Shift+9)" };
    assert_eq!(lock_name(&mut app), rebound, "the key set in Keyboard Shortcuts");
    assert!(shown(&mut app, rebound), "the button follows the key set in Keyboard Shortcuts");
    app.run("shortcuts.set", json!({"id": "object.lock", "shortcut": ""})).unwrap();
    assert!(shown(&mut app, "Lock"), "no key: the button is named Lock alone");
}

/// For a selected image the Contextual Task Bar offers Remove Background, which clears the
/// background in the image's pixels at once (no dialog) with the command's defaults.
#[test]
fn the_task_bar_removes_a_selected_images_background() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let img =
        image::RgbaImage::from_fn(20, 20, |x, y| image::Rgba(if (6..14).contains(&x) && (6..14).contains(&y) { [200, 0, 0, 255] } else { [255; 4] }));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let data = vectorcraft_format::base64_encode(&png);
    app.run("file.place", json!({"name": "dot.png", "dataBase64": data, "link": false, "at": [200, 150]})).unwrap();
    app.select_tool("selection");
    click(&mut app, "Remove Background");
    assert!(!app.any_dialog_open(), "it runs at once");
    let st = app.session.active().unwrap();
    let Some(NodeKind::Image(im)) = st.selection.objects.first().and_then(|id| st.doc.node(*id)).map(|n| &n.kind) else { panic!("an image") };
    let px = craft_image_codecs::decode(&st.doc.images[&im.key].bytes)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgba8();
    assert_eq!((px.get_pixel(0, 0).0[3], px.get_pixel(10, 10).0[3]), (0, 255), "the white background is cleared, the red dot kept");
}

#[test]
fn ruler_guide_origin_display_fallback_accepts_only_bounded_finite_pairs() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({})).unwrap();
    // The global zero point as stored (artboard rulers check their own, see `ruler_origin_for`).
    app.run("view.globalRulers", json!({"global": true})).unwrap();
    let max = vectorcraft_engine::MAX_COORD;
    for (origin, expected) in [
        (Point::ZERO, Point::ZERO),
        (Point::new(17.0, -23.0), Point::new(17.0, -23.0)),
        (Point::new(max, -max), Point::new(max, -max)),
        (Point::new(f64::NAN, 23.0), Point::ZERO),
        (Point::new(17.0, f64::INFINITY), Point::ZERO),
        (Point::new(max + 1.0, 23.0), Point::ZERO),
        (Point::new(17.0, -max - 1.0), Point::ZERO),
    ] {
        std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc).ruler_origin = origin;
        assert_eq!(app.ruler_origin(), expected);
    }
}

/// A double-click with the Selection tool on the out port of a threaded frame breaks the
/// thread there: no new frame is threaded on, and the story flows back into the first frame.
#[test]
fn a_double_click_on_a_threaded_out_port_breaks_the_thread() {
    use vectorcraft_tools::text::{Port, port_centre};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let text = "Words that fill more than the frame holds. ".repeat(10);
    let a = app.run("text.create", json!({"x": 20, "y": 20, "text": text, "area": {"width": 150, "height": 60}})).unwrap()["id"].as_u64().unwrap();
    app.run("text.thread.add", json!({"from": a, "at": [300, 200]})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.select_tool("selection");
    let doc = |app: &VectorcraftApp| app.session.active().unwrap().doc.clone();
    let before = doc(&app);
    let NodeKind::Text(t) = &before.node(vectorcraft_doc::NodeId(a)).unwrap().kind else { panic!("not text") };
    let view = app.view_info();
    let at = port_centre(t, Port::Out, 1.0 / view.zoom).unwrap();
    let count = doc(&app).layers[0].children().map_or(0, |c| c.len());
    for kind in [PointerKind::Down, PointerKind::Up, PointerKind::Down, PointerKind::Up, PointerKind::DoubleClick] {
        crate::canvas::dispatch(&mut app, &PointerEvent::new(kind, at.x, at.y), view);
    }
    let d = doc(&app);
    assert!(d.text_threads.is_empty(), "the thread is broken");
    assert_eq!(d.layers[0].children().map_or(0, |c| c.len()), count, "no new frame");
    let NodeKind::Text(t) = &d.node(vectorcraft_doc::NodeId(a)).unwrap().kind else { panic!("not text") };
    assert_eq!(t.plain_text(), text, "the story flows into the first frame");
    assert_eq!(app.session.tool_id(), "selection");
}

/// #4681: a click on another object moves the Contextual Task Bar to it without hiding it for the
/// press (it flashed); a drag hides it until the drag ends.
#[test]
fn the_task_bar_stays_up_through_a_click_and_gives_way_to_a_drag() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 40, "y": 60, "width": 60, "height": 60})).unwrap();
    app.run("shape.rectangle", json!({"x": 260, "y": 60, "width": 60, "height": 60})).unwrap();
    app.select_tool("selection");
    on_canvas(&mut app, |rig| {
        let first = rig.target(BAR).expect("the task bar shows under the second rectangle").rect;
        let at = rig.app().canvas_view().unwrap().to_screen(Point::new(70.0, 90.0));
        let press = egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() };
        rig.fx.frame(vec![egui::Event::PointerMoved(at), press]);
        rig.fx.frame(vec![]);
        assert!(rig.app().session.tool_busy(), "the press is under way");
        let pressed = rig.fx.by_label(BAR).expect("the task bar stays up through the press").rect;
        assert!(pressed.center().x < first.center().x - 50.0, "it moved under the rectangle pressed: {pressed:?} from {first:?}");
        // Dragged, it gives way until the drag ends.
        let to = at + vec2(40.0, 30.0);
        rig.fx.frame(vec![egui::Event::PointerMoved(at + vec2(20.0, 15.0))]);
        rig.fx.frame(vec![egui::Event::PointerMoved(to)]);
        rig.fx.frame(vec![]);
        assert!(rig.fx.by_label(BAR).is_none(), "hidden while the object is dragged");
        rig.fx.release_at(to);
        assert!(rig.fx.by_label(BAR).is_some(), "back once the drag ends");
    });
}

/// Turns the wheel over the Contour bar's Distance by `notches`, one a frame (up positive), and leaves the wheel gesture
/// open until [`end_wheel`].
fn turn_distance(rig: &mut crate::tests::taskbar::Rig, notches: i32) {
    use craft::ui::testing::pointer::{moved, wheel_lines};
    for _ in 0..notches.abs() {
        let at = rig.fx.by_label("Distance").unwrap().center();
        rig.run_fired();
        rig.fx.frame(vec![moved(at), wheel_lines(notches.signum() as f32)]);
    }
    rig.fx.frame(vec![]);
}

/// Lets the gap that ends a wheel gesture pass.
fn end_wheel(rig: &mut crate::tests::taskbar::Rig) {
    rig.fx.advance(craft::behavior::GESTURE_GAP * 2.0).idle(3);
}

/// The Contour bar keeps its place while a wheel run over Distance grows the Contour under it, so the pointer stays over
/// the field, and hangs clear of the grown Contour after the run.
#[test]
fn the_contour_bar_stays_under_the_pointer_while_the_wheel_turns() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 60})).unwrap();
    app.select_tool("contour");
    on_canvas(&mut app, |rig| {
        rig.click("Distance");
        let place = rig.fx.by_label("Distance").unwrap().rect;
        turn_distance(rig, 8);
        assert_eq!(rig.fx.by_label("Distance").unwrap().rect, place, "the bar holds still during the run");
        end_wheel(rig);
        assert!(rig.target("Distance").unwrap().rect.top() < place.top(), "the bar clears the grown Contour after it");
    });
}

/// The canvas follows a wheel run over the Contour bar's Distance before the run ends: a Contour shows at once and grows
/// with each notch. The run is one undo step, and a run back to the distance it began with changes nothing.
#[test]
fn a_wheel_run_on_the_contour_distance_shows_on_the_canvas_as_it_turns() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 60})).unwrap();
    app.select_tool("contour");
    let state = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        let mut found = vec![];
        st.doc.walk(|n| found.extend(n.appearance.effects.iter().find(|e| e.id == "path.offsetPath").map(|e| e.params["offset"].as_f64().unwrap())));
        (found, st.history.undo.len())
    };
    let steps = state(&app).1;
    on_canvas(&mut app, |rig| {
        rig.click("Distance");
        turn_distance(rig, 4);
        assert_eq!(state(&rig.app()), (vec![2.0], steps), "a new Contour shows before the run ends");
        end_wheel(rig);
        assert_eq!(state(&rig.app()), (vec![2.0], steps + 1), "the run is one undo step");

        rig.click("Distance");
        turn_distance(rig, 2);
        assert_eq!(state(&rig.app()), (vec![3.0], steps + 1), "the selected Contour grows, with none added");
        turn_distance(rig, -2);
        end_wheel(rig);
        assert_eq!(state(&rig.app()), (vec![2.0], steps + 1), "back at 2 pt, nothing changed");

        rig.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(state(&rig.app()), (vec![], steps));
        rig.click("Distance");
        turn_distance(rig, 1);
        assert_eq!(state(&rig.app()).0, [0.5]);
        turn_distance(rig, -1);
        end_wheel(rig);
        assert_eq!(state(&rig.app()), (vec![], steps), "back at 0, no Contour is made");
    });
}

/// An arrow press during a wheel run commits the run and steps from its distance, even back to where the run began.
#[test]
fn a_step_during_a_contour_distance_wheel_run_can_return_to_its_start() {
    use egui::{Key, Modifiers};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 60})).unwrap();
    app.run("addon.contour.set", json!({"offset": 2.0, "corners": "sharp"})).unwrap();
    app.select_tool("contour");
    let state = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        let mut found = vec![];
        st.doc.walk(|n| found.extend(n.appearance.effects.iter().find(|e| e.id == "path.offsetPath").map(|e| e.params["offset"].as_f64().unwrap())));
        (found, st.history.undo.len())
    };
    let steps = state(&app).1;
    on_canvas(&mut app, |rig| {
        rig.click("Distance");
        turn_distance(rig, 1);
        assert_eq!(state(&rig.app()), (vec![2.5], steps), "the wheel run previews before the step");
        rig.fx.key(Key::ArrowDown, Modifiers::NONE).settle();
        assert_eq!(state(&rig.app()), (vec![2.0], steps + 2), "the run and the step each add an undo step");
    });
}

/// Arrow presses in the Contour bar's Distance step on from the Contour the first press made, and a value typed for one
/// shape and not yet entered does not reach another shape.
#[test]
fn the_contour_distance_steps_the_contour_it_made_and_drops_a_draft_with_its_shape() {
    use egui::{Key, Modifiers};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let rect = |app: &mut VectorcraftApp, x: i32| {
        app.session.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 80, "height": 60})).unwrap()["id"].as_u64().unwrap()
    };
    let (a, b) = (rect(&mut app, 50), rect(&mut app, 200));
    app.select_tool("contour");
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let offsets = |app: &VectorcraftApp| {
        let mut found = vec![];
        app.session.active().unwrap().doc.walk(|n| {
            if let Some(e) = n.appearance.effects.iter().find(|e| e.id == "path.offsetPath") {
                found.push(e.params["offset"].as_f64().unwrap());
            }
        });
        found
    };
    on_canvas(&mut app, |rig| {
        rig.click("Distance");
        for want in [0.5, 1.0] {
            rig.fx.key(Key::ArrowUp, Modifiers::NONE).settle();
            assert_eq!(offsets(&rig.app()), [want], "each press steps the one Contour");
        }
        rig.app().run("edit.undo", json!({})).unwrap();
        rig.app().run("edit.undo", json!({})).unwrap();
        rig.app().run("select.set", json!({"ids": [a]})).unwrap();
        rig.click("Distance");
        rig.fx.key(Key::A, Modifiers::COMMAND).type_text("3+").settle();
        rig.app().run("select.set", json!({"ids": [b]})).unwrap();
        rig.fx.settle();
        rig.fx.type_text("1").key(Key::Enter, Modifiers::NONE).settle();
        assert_eq!(offsets(&rig.app()), [1.0], "the other shape takes 1 pt, not 3+1");

        // Another shape selected while a run previews ends the run on the shape it began with.
        rig.app().run("edit.undo", json!({})).unwrap();
        rig.app().run("select.set", json!({"ids": [a]})).unwrap();
        rig.click("Distance");
        turn_distance(rig, 4);
        rig.app().run("select.set", json!({"ids": [b]})).unwrap();
        turn_distance(rig, 2);
        end_wheel(rig);
        let app = rig.app();
        assert_eq!(offsets(&app), [2.0], "the Contour of the first shape stays at 2 pt, and the other gets none");
        let doc = &app.session.active().unwrap().doc;
        let mut made = vec![];
        doc.walk(|n| made.extend(n.appearance.effects.iter().any(|e| e.id == "path.offsetPath").then_some(n.id)));
        let first = doc.bounds_of(&[vectorcraft_doc::NodeId(a)], false);
        assert_eq!(doc.bounds_of(&made, false), first, "the Contour stands over the first shape");
    });
}

/// A Hand drag by parts of a device pixel, at a zoom and center that put the document's origin between device pixels,
/// ends where the pointer let go: the document is within half a device pixel of where the drag puts it, after the
/// release too.
#[test]
fn a_hand_drag_by_parts_of_a_pixel_ends_where_the_pointer_lets_go() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("hand");
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        app_step(&mut app, &ctx, vec![]);
    }
    {
        let v = app.view_mut().unwrap();
        v.zoom = 1.37;
        v.center = Point::new(200.3, 150.7);
    }
    app_step(&mut app, &ctx, vec![]);
    let start = app.canvas_view().unwrap();
    let at = start.rect.center();
    let end = at + vec2(17.7, 12.35);
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at), press(at, true)]);
    for to in [at + vec2(13.7, 9.35), end] {
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(to)]);
    }
    let origin = |v: &CanvasView| v.affine() * Point::ZERO;
    let wanted = origin(&start) + craft_geom::Vec2::new(f64::from(end.x - at.x), f64::from(end.y - at.y));
    let near = |app: &VectorcraftApp, when: &str| {
        let got = origin(&app.canvas_view().unwrap());
        assert!((got.x - wanted.x).abs() <= 0.5 + 1e-6 && (got.y - wanted.y).abs() <= 0.5 + 1e-6, "{when}: {got:?}, the drag puts it at {wanted:?}");
    };
    near(&app, "dragging");
    app_step(&mut app, &ctx, vec![press(end, false)]);
    app_step(&mut app, &ctx, vec![]);
    near(&app, "released");
}

/// A middle-button drag at 1.25 device pixels a point moves the view by whole device pixels and keeps the parts of a
/// pixel each move leaves: after moves of one point each the document is within half a device pixel of the pointer.
#[test]
fn a_middle_button_drag_keeps_the_parts_of_a_pixel_it_moves() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let ctx = crate::testing::ui_context();
    let step = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0));
        let mut raw = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(1.25);
        crate::testing::app_frame(app, &ctx, raw);
    };
    for _ in 0..3 {
        step(&mut app, vec![]);
    }
    {
        let v = app.view_mut().unwrap();
        v.zoom = 1.37;
        v.center = Point::new(200.3, 150.7);
    }
    step(&mut app, vec![]);
    assert_eq!(ctx.pixels_per_point(), 1.25);
    let start = app.canvas_view().unwrap();
    let at = start.rect.center();
    let middle =
        |at: Pos2, pressed: bool| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Middle, pressed, modifiers: Default::default() };
    step(&mut app, vec![egui::Event::PointerMoved(at), middle(at, true)]);
    let mut to = at;
    for _ in 0..8 {
        to += vec2(1.0, 0.0);
        step(&mut app, vec![egui::Event::PointerMoved(to)]);
    }
    let origin = |v: &CanvasView| v.affine() * Point::ZERO;
    let (got, from) = (origin(&app.canvas_view().unwrap()), origin(&start));
    let moved = (got.x - from.x) * 1.25;
    assert!((moved - f64::from(to.x - at.x) * 1.25).abs() <= 0.5 + 1e-6, "moved {moved} device pixels for {} points", to.x - at.x);
    assert!(((got.y - from.y) * 1.25).abs() <= 0.5 + 1e-6, "no move down");
    step(&mut app, vec![middle(to, false)]);
}

/// Adding a missing font redraws the whole canvas in the next frame, makes the placed document's
/// bitmap again, and changes the placed type's pixels once that bitmap arrives. This test runs in
/// its own process because fonts are shared by the whole process.
#[test]
fn a_font_change_draws_a_document_showing_a_placed_document_again() {
    if !crate::testing::in_own_process("canvas::tests::a_font_change_draws_a_document_showing_a_placed_document_again") {
        return;
    }
    keeping_color_settings(a_font_change_with_a_placed_document);
}

fn a_font_change_with_a_placed_document() {
    // The placed file draws in a substitute until its requested font is available.
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 70, "height": 40})).unwrap();
    src.execute("text.create", &json!({"x": 5, "y": 30, "text": "Card", "font": "Placedredraw Sans", "size": 30})).unwrap();
    let dir = std::env::temp_dir().join(format!("vectorcraft-placed-fonts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("card.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&src.active().unwrap().doc)).unwrap();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 256, "height": 128})).unwrap();
    app.session.execute("file.place", &json!({"path": path.to_string_lossy(), "at": [100, 60]})).unwrap();
    let mut own = false;
    app.session.active().unwrap().doc.walk(|n| own |= matches!(n.kind, vectorcraft_doc::NodeKind::Text(_)));
    assert!(!own, "the document's own art has no type");
    app.canvas.worker_started = true; // render on this thread
    let ctx = crate::testing::ui_context();
    // Keep the canvas picture as the texture uploads replace or patch it.
    let apply = |app: &VectorcraftApp, mut delta: egui::TexturesDelta, picture: &mut Option<egui::ColorImage>| {
        let tex = app.canvas.texture.as_ref().map(|t| t.id());
        let updates = tex.and_then(|t| delta.set.get(&t));
        let uploaded = updates.is_some_and(|updates| !updates.is_empty());
        let whole = updates.and_then(|updates| updates.last()).is_some_and(|d| d.pos.is_none());
        if let Some(updates) = updates {
            for update in updates {
                let egui::ImageData::Color(image) = &update.image;
                if let Some([x, y]) = update.pos {
                    let picture = picture.as_mut().expect("a canvas image precedes its patches");
                    assert!(x + image.size[0] <= picture.size[0] && y + image.size[1] <= picture.size[1]);
                    for row in 0..image.size[1] {
                        let start = (y + row) * picture.size[0] + x;
                        let source = row * image.size[0];
                        picture.pixels[start..start + image.size[0]].copy_from_slice(&image.pixels[source..source + image.size[0]]);
                    }
                } else {
                    *picture = Some(image.as_ref().clone());
                }
            }
        }
        delta.clear();
        (uploaded, whole)
    };
    // The placed document's bitmap arrives from another thread and draws the canvas again; then a
    // frame draws nothing.
    let settle = |app: &mut VectorcraftApp, picture: &mut Option<egui::ColorImage>| {
        for _ in 0..20 {
            vectorcraft_testkit::wait_until("the placed document's bitmap", || !vectorcraft_render::placed_document::busy());
            let (_, delta) = frame_output(app, &ctx);
            if !apply(app, delta, picture).0 {
                return;
            }
        }
        panic!("the canvas did not settle within 20 frames");
    };
    let mut picture = None;
    let (_, delta) = frame_output(&mut app, &ctx);
    assert!(apply(&app, delta, &mut picture).1, "the first frame renders all of it");
    settle(&mut app, &mut picture);
    let before_pixels = picture.as_ref().expect("the canvas has a picture").pixels.clone();
    // The canvas picture holds the art over transparent pixels: the type is its opaque pixels.
    let inked = |pixels: &[egui::Color32]| pixels.iter().filter(|p| p.a() >= 128).count();
    let ink_before = inked(&before_pixels);
    let before = app.canvas.key.as_ref().expect("a frame was rendered").fonts;
    let made = vectorcraft_render::placed_document::generation();
    // Inter's outlines, which differ from the substitute's.
    let font = vectorcraft_text::test_fonts::named_copy(true, ("Placedredraw Sans", "Regular", "Version 1.000", "PlacedredrawSans-Regular"));
    assert_eq!(vectorcraft_text::FontDb::global().add_font(font.expect("the test font builds")), 1, "the font is new");
    let (_, delta) = frame_output(&mut app, &ctx);
    assert!(apply(&app, delta, &mut picture).1, "the frame after the font was added renders all of it");
    let after = app.canvas.key.as_ref().expect("a frame was rendered").fonts;
    assert_ne!(after, before, "drawn again once a font was added");
    settle(&mut app, &mut picture);
    assert!(vectorcraft_render::placed_document::generation() > made, "the placed document's bitmap is made again");
    // The glyphs of "Card" at 30 pt cover thousands of pixels; a frame drawn without the new
    // bitmap differs from the one before in a few dozen at most.
    let changed = picture.as_ref().expect("the canvas has a picture").pixels.iter().zip(&before_pixels).filter(|(a, b)| a != b).count();
    assert!(changed > 1000, "the placed type draws in the font that was added: {changed} pixels changed");
    // The two faces draw "Card" with ink of a similar area.
    let ink_after = inked(&picture.as_ref().expect("the canvas has a picture").pixels);
    assert!(ink_before > 300, "the substitute draws the type: {ink_before} inked pixels");
    assert!(ink_after * 2 >= ink_before, "the replacement keeps the type: {ink_after} inked pixels after, {ink_before} before");
    std::fs::remove_dir_all(&dir).ok();
}

/// The worker thread itself copies pixels on a pan and reports it.
#[test]
fn the_render_worker_thread_copies_a_pan() {
    let (doc, key) = pan_doc();
    let mut worker = crate::render_worker::Worker::spawn(crate::testing::ui_context()).expect("a worker");
    // Blocks until the worker sends its frame. A worker thread that stopped gives None.
    let wait = |worker: &mut crate::render_worker::Worker| worker.wait(std::time::Duration::MAX).expect("the worker sends the frame");
    worker.submit(pan_job(&doc, &key, (0.0, 0.0)));
    assert!(!wait(&mut worker).reused);
    worker.submit(pan_job(&doc, &key, (10.0, 0.0)));
    assert!(wait(&mut worker).reused);
}

/// Leaving isolation mode shows the frame from before it was entered again, and entering it again
/// shows the dimmed frame again, without rendering the canvas when nothing changed meanwhile: the
/// dimming changes every pixel of the frame (#11360).
#[test]
fn leaving_isolation_shows_the_frame_from_before_it_again() {
    let ctx = crate::testing::ui_context();
    let (mut app, g) = isolation_canvas(&ctx);
    let tex = |app: &VectorcraftApp| app.canvas.texture.as_ref().map(egui::TextureHandle::id);
    let before = tex(&app);
    app.run("object.isolate", json!({"id": g.clone()})).unwrap();
    shapes(&mut app, &ctx);
    let dimmed = tex(&app);
    assert!(app.canvas.key.as_ref().is_some_and(|k| k.isolated.is_some()), "the dimmed frame is shown");
    assert_ne!(dimmed, before, "the dimmed frame is drawn into a texture of its own");
    for (run, params, shown) in [("object.exitIsolation", json!({}), before), ("object.isolate", json!({"id": g}), dimmed)] {
        app.run(run, params).unwrap();
        app.canvas.renderer.stats.drawn = usize::MAX;
        shapes(&mut app, &ctx);
        let st = app.session.active().unwrap();
        let key = app.canvas.key.clone().unwrap();
        assert_eq!((key.isolated, key.revision), (st.isolation.map(|id| id.0), st.revision), "{run}: the frame is shown for the document now");
        assert_eq!(tex(&app), shown, "{run}: the frame kept from before is shown again");
        assert_eq!(app.canvas.renderer.stats.drawn, usize::MAX, "{run}: nothing was rendered");
    }
}

/// After a zoom in isolation mode, leaving it renders the frame for the new view instead of showing
/// the frame kept from before isolation mode, which was drawn at the old zoom.
#[test]
fn leaving_isolation_after_a_zoom_renders_the_new_view() {
    let ctx = crate::testing::ui_context();
    let (mut app, g) = isolation_canvas(&ctx);
    let before = app.canvas.texture.as_ref().map(egui::TextureHandle::id);
    app.run("object.isolate", json!({"id": g})).unwrap();
    shapes(&mut app, &ctx);
    app.view_mut().unwrap().zoom *= 2.0;
    shapes(&mut app, &ctx);
    app.run("object.exitIsolation", json!({})).unwrap();
    app.canvas.renderer.stats.drawn = usize::MAX;
    shapes(&mut app, &ctx);
    assert_ne!(app.canvas.renderer.stats.drawn, usize::MAX, "leaving isolation mode rendered the frame");
    assert_ne!(app.canvas.texture.as_ref().map(egui::TextureHandle::id), before, "the frame drawn at the old zoom is not shown");
}

/// An edit to a 3D effect renders the part it changed on this thread, measured by the renderer
/// that drew the frame shown ([`vectorcraft_render::Renderer::changed`]): it draws the part with
/// the 3D art it made to measure it.
#[test]
fn an_edit_to_a_3d_effect_redraws_with_the_art_measured() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    app.canvas.worker_started = true; // render on this thread
    let id = app.run("shape.rectangle", json!({"x": 380, "y": 280, "width": 40, "height": 40})).unwrap()["id"].clone();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "ids": [id], "params": {"depth": 60.0}})).unwrap();
    let ctx = crate::testing::ui_context();
    shapes(&mut app, &ctx);
    assert_eq!(app.canvas.renderer.stats.three_d_built, 1, "the whole frame made the art");
    app.run("effect.setParams", json!({"ids": [id], "index": 0, "item": null, "params": {"depth": 5.0}})).unwrap();
    // Drawing only a part keeps the whole frame's time; drawing it whole measures it again.
    app.canvas.last_ms = 7.25;
    shapes(&mut app, &ctx);
    assert!(!app.canvas.from_worker);
    assert_eq!(app.canvas.last_ms, 7.25, "only the part that changed was drawn");
    assert_eq!(app.canvas.renderer.stats.three_d_built, 0, "the part was drawn with the art made to measure the edit");
}

/// #8363: a selected guide path is deselected when Trim View hides it, as Hide Guides does (#3219).
#[test]
fn trim_view_deselects_selected_guide_paths() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("view.guides.make", json!({})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects, vec![vectorcraft_doc::NodeId(id)]);

    app.run("view.trimView", json!({})).unwrap();

    assert!(app.session.active().unwrap().selection.objects.is_empty());
}

/// #8363: a Selection move begun with the guides shown gathers the ruler guides to snap to. When
/// they stop showing during the move (Trim View or Hide Guides turned on), it no longer snaps to
/// them; with them shown throughout, it does.
#[test]
fn a_move_stops_snapping_to_guides_hidden_during_it() {
    // What hides the guides mid-move (none: they stay shown), and whether the move then snaps.
    for (hide, snaps) in [(None, true), (Some("trim"), false), (Some("guides"), false)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 50, "height": 50})).unwrap();
        app.session.execute("guide.add", &json!({"vertical": true, "pos": 200})).unwrap();
        app.select_tool("selection");
        app.ui.view.smart_guides = false;
        app.ui.view.snap_to_point = true;
        app.ui.view.guides = true;
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        let xf = app.canvas_view().unwrap();
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        // Grabbed at its centre, moved first well away from the guide, then 1.5 px short of it.
        let grab = xf.to_screen(Point::new(75.0, 75.0));
        let away = xf.to_screen(Point::new(120.0, 75.0));
        let near = xf.to_screen(Point::new(200.0, 75.0)) - vec2(1.5, 0.0);
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(grab)]);
        frame(&mut app, &ctx, vec![button(grab, true)]);
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(away)]);
        match hide {
            Some("trim") => app.ui.view.trim_view = true,
            Some(_) => app.ui.view.guides = false,
            None => {}
        }
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(near)]);
        frame(&mut app, &ctx, vec![button(near, false)]);
        let b = app.session.active().unwrap().doc.art_bounds().unwrap();
        let centre = (b.x0 + b.x1) / 2.0;
        assert_eq!((centre - 200.0).abs() < 1e-6, snaps, "{hide:?}: the grabbed centre at {centre}");
        // Within the precision of the pointer's f32 screen points.
        assert!((centre - xf.to_doc(near).x).abs() < 1e-4 || snaps, "{hide:?}: unsnapped, it follows the pointer: {centre}");
    }
}

/// The scroll range is that of the whole drawing after symbol, effect, clipping and envelope edits, undone and redone,
/// and after a font that an envelope's type is set in is installed.
#[test]
fn the_kept_drawing_span_follows_every_kind_of_edit() {
    use vectorcraft_text::test_fonts::{FULL_WIDTH_CHARS, FULL_WIDTH_FAMILY, full_width_font};
    let fonts = vectorcraft_text::FontDb::global();
    let _steady_fonts = vectorcraft_text::test_fonts::steady_fonts(fonts);
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    let check = |app: &mut VectorcraftApp, what: &str| {
        let span = app.content_bounds();
        assert_eq!(span, whole_span(app), "{what}");
        span.unwrap()
    };
    let mut ids = vec![];
    for i in 0..40 {
        let made = app.run("shape.rectangle", json!({"x": 300 + i * 20, "y": 20, "width": 15, "height": 10})).unwrap();
        ids.push(made["id"].as_u64().unwrap());
    }
    check(&mut app, "rectangles");
    let step = |app: &mut VectorcraftApp, command: &str, p: serde_json::Value| {
        let made = app.run(command, p).unwrap_or_else(|e| panic!("{command}: {e}"));
        check(app, command);
        made
    };
    step(&mut app, "select.set", json!({"ids": ids[..3]}));
    step(&mut app, "symbol.new", json!({"name": "Mark"}));
    step(&mut app, "symbol.place", json!({"name": "Mark", "x": 1500, "y": 900}));
    step(&mut app, "object.scale", json!({"sx": 300, "sy": 120}));
    step(&mut app, "object.rotate", json!({"angle": 30}));
    step(&mut app, "symbol.options", json!({"name": "Mark", "nineSlice": true}));
    step(&mut app, "symbol.edit", json!({"name": "Mark"}));
    step(&mut app, "select.all", json!({}));
    step(&mut app, "object.scale", json!({"sx": 250, "sy": 250}));
    step(&mut app, "symbol.exitEditing", json!({}));
    step(&mut app, "select.set", json!({"ids": ids[10..20]}));
    step(&mut app, "object.group", json!({}));
    step(&mut app, "effect.apply", json!({"effect": "stylize.dropShadow"}));
    step(&mut app, "object.hide", json!({}));
    step(&mut app, "select.set", json!({"ids": ids[20..30]}));
    step(&mut app, "object.clippingMask.make", json!({}));
    step(&mut app, "object.clippingMask.release", json!({}));
    step(&mut app, "select.set", json!({"ids": [ids[35]]}));
    step(&mut app, "object.arrange.sendToBack", json!({}));
    step(&mut app, "edit.clear", json!({}));
    step(&mut app, "text.create", json!({"x": -400, "y": 50, "text": FULL_WIDTH_CHARS, "font": FULL_WIDTH_FAMILY, "size": 60}));
    step(&mut app, "object.envelope.makeWithWarp", json!({"style": "flag"}));

    let steps = app.session.active().unwrap().history.undo.len();
    for _ in 0..steps {
        app.run("edit.undo", json!({})).unwrap();
        check(&mut app, "undo");
    }
    for _ in 0..steps {
        app.run("edit.redo", json!({})).unwrap();
        check(&mut app, "redo");
    }
    let before = check(&mut app, "the last edit");
    assert!(fonts.add_font(full_width_font().expect("the test font builds")) > 0, "the font is new");
    assert_ne!(check(&mut app, "a font installed"), before, "the envelope draws its type in the new font");
}

#[test]
fn the_canvas_measures_a_linked_image_again_when_the_file_grows() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("canvas-content-bounds-linked-image");
    let path = dir.join("image.png");
    let write = |width| image::RgbaImage::from_pixel(width, 10, image::Rgba([200, 120, 40, 255])).save(&path).unwrap();
    write(20);
    let placed = app.session.execute("file.place", &json!({"path": path, "link": true, "at": [180, 75]})).unwrap();
    let id = &placed["ids"][0];
    app.session.execute("links.placementOptions", &json!({"ids": [id], "preserve": "fileDimensions", "align": "topLeft"})).unwrap();
    let original = app.content_bounds().unwrap();
    write(60);
    let updated = app.session.execute("links.update", &json!({"ids": [id]})).unwrap();
    assert_eq!(updated["updated"], json!([id]));
    let expanded = app.content_bounds().unwrap();
    assert!(expanded.x1 > original.x1, "the bigger image extends the bounds from {original:?} to {expanded:?}");
    assert_eq!(expanded.x0, original.x0, "the update keeps the image at its old left edge");
    app.session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(app.content_bounds(), Some(original));
    app.session.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(app.content_bounds(), Some(expanded));
}

#[test]
fn direct_selection_refreshes_the_anchor_highlight_after_a_pan_under_a_resting_pointer() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.session.prefs.highlight_anchors_on_hover = true;
    app.select_tool("directSelection");
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        app_step(&mut app, &ctx, vec![]);
    }
    let anchor = Point::new(100.0, 100.0);
    let canvas = app.canvas_view().unwrap();
    let at = canvas.to_screen(anchor);
    let marked = |app: &mut VectorcraftApp| {
        let view = app.view_info();
        app.session.overlays(view).iter().any(|o| matches!(o, Overlay::Path { path, .. } if path.bounding_box().center().distance(anchor) < 1e-6))
    };
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
    assert!(marked(&mut app), "hovering the anchor shows its ring");

    app.view_mut().unwrap().center = canvas.center + craft_geom::Vec2::new(50.0, 25.0);
    // Empty frames advance the clock past HOVER_STILL_SECS while the pointer stays still.
    for _ in 0..20 {
        app_step(&mut app, &ctx, vec![]);
    }
    assert!(app.hover_doc.is_some() && !marked(&mut app), "the pan moves the anchor away from the resting pointer");

    app.view_mut().unwrap().center = canvas.center;
    app_step(&mut app, &ctx, vec![]);
    assert!(!marked(&mut app), "returning to the same view does not revive the old ring during the pan");
    for _ in 0..20 {
        app_step(&mut app, &ctx, vec![]);
    }
    assert!(marked(&mut app), "the anchor under the resting pointer is marked once the view settles");
}

/// The ring on an anchor that a press takes in both views comes back under a resting pointer after Outline
/// view or isolation changes.
#[test]
fn direct_selection_marks_the_anchor_again_when_outline_view_or_isolation_changes() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 50})).unwrap()["id"].clone();
    app.run("select.none", json!({})).unwrap();
    app.session.prefs.highlight_anchors_on_hover = true;
    app.select_tool("directSelection");
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        app_step(&mut app, &ctx, vec![]);
    }
    let anchor = Point::new(100.0, 100.0);
    let at = app.canvas_view().unwrap().to_screen(anchor);
    let marked = |app: &mut VectorcraftApp| {
        let view = app.view_info();
        app.session.overlays(view).iter().any(|o| matches!(o, Overlay::Path { path, .. } if path.bounding_box().center().distance(anchor) < 1e-6))
    };
    app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
    assert!(marked(&mut app), "hovering the anchor shows its ring");
    for (command, params) in [("view.outline", json!({})), ("view.outline", json!({})), ("object.isolate", json!({"id": id}))] {
        app.run(command, params).unwrap();
        assert!(!marked(&mut app), "the ring found before {command} goes");
        // Empty frames advance the clock past HOVER_STILL_SECS while the pointer stays still.
        for _ in 0..20 {
            app_step(&mut app, &ctx, vec![]);
        }
        assert!(marked(&mut app), "after {command}");
    }
}

/// With the Selection tool, Object Highlighting, the tool's hover and its cursor hit-test the document once for each
/// point the pointer moves to, and once after an edit under a resting pointer, whether or not an object is selected.
#[test]
fn a_hover_hit_tests_the_document_once_for_each_point() {
    let _steady = (vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global()), vectorcraft_plugins::steady::steady_plugins());
    let mut counts = Vec::new();
    for selected in [false, true] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let shape = |app: &mut VectorcraftApp, x: i32| {
            let id = app.run("shape.rectangle", json!({"x": x, "y": 100, "width": 100, "height": 100})).unwrap()["id"].clone();
            app.run("paint.setFill", json!({"ids": [id], "color": "#ff0000"})).unwrap();
            id
        };
        let under = shape(&mut app, 50);
        let other = shape(&mut app, 280);
        app.run("select.set", json!({"ids": if selected { vec![other] } else { vec![] }})).unwrap();
        app.ui.task_bar = false;
        app.select_tool("selection");
        let ctx = crate::testing::ui_context();
        for _ in 0..3 {
            app_step(&mut app, &ctx, vec![]);
        }
        let canvas = app.canvas_view().unwrap();
        let at = |i: i32| egui::Event::PointerMoved(canvas.to_screen(Point::new(70.0 + f64::from(i), 130.0)));
        // Empty frames advance the clock past HOVER_STILL_SECS, so the view is still.
        app_step(&mut app, &ctx, vec![at(0)]);
        for _ in 0..20 {
            app_step(&mut app, &ctx, vec![]);
        }
        let tested = |app: &mut VectorcraftApp, events: &dyn Fn(i32) -> Vec<egui::Event>| {
            let before = app.session.selection_hit_tests();
            for i in 1..=10 {
                app_step(app, &ctx, events(i));
            }
            app.session.selection_hit_tests() - before
        };
        let mut blue = 0xa0;
        let (moving, still) = crate::testing::without_placed_reads(|| {
            let moving = tested(&mut app, &|i| vec![at(i)]);
            // Another color in each run, so that every run edits the document.
            blue += 1;
            app.run("paint.setFill", json!({"ids": [under], "color": format!("#0000{blue:02x}")})).unwrap();
            (moving, tested(&mut app, &|_| vec![]))
        });
        counts.push((selected, moving, still));
    }
    assert_eq!(counts, [(false, 10, 1), (true, 10, 1)], "(an object is selected, tests over ten moves, tests over ten still passes after an edit)");
}

/// While type is being edited, Alt (Option) with an arrow steps the type and moves no caret: Left and Right the
/// tracking of a range and the kerning at a caret, Down the leading, Shift+Up the baseline shift, and the command
/// modifier five steps (#10523, #10733).
#[test]
fn alt_arrows_step_the_type_being_edited() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.prefs.placeholder_text = false;
    let inc = app.session.prefs.tracking_increment;
    let ctx = crate::testing::ui_context();
    let id = start_typing(&mut app, &ctx);
    typing_frame(&mut app, &ctx, vec![egui::Event::Text("abcd".into())]);
    let key = |key, modifiers| [true, false].map(|pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }).to_vec();
    let style = |app: &VectorcraftApp, byte: usize| match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => vectorcraft_text::edit::style_at(&t.runs, byte + 1),
        _ => panic!("not text"),
    };
    let (alt, shift) = (egui::Modifiers::ALT, egui::Modifiers::SHIFT);
    // Select "cd".
    typing_frame(&mut app, &ctx, [key(egui::Key::ArrowLeft, shift), key(egui::Key::ArrowLeft, shift)].concat());
    typing_frame(&mut app, &ctx, key(egui::Key::ArrowRight, alt));
    assert_eq!([0, 1, 2, 3].map(|at| style(&app, at).tracking), [0.0, 0.0, inc, inc], "Alt+Right tracks the range, which stays selected");
    typing_frame(&mut app, &ctx, key(egui::Key::ArrowRight, alt | egui::Modifiers::COMMAND));
    assert_eq!(style(&app, 3).tracking, inc * 6.0, "with the command modifier, five steps");
    let leading = style(&app, 3).leading;
    typing_frame(&mut app, &ctx, key(egui::Key::ArrowDown, alt));
    assert_ne!(style(&app, 3).leading, leading, "Alt+Down steps the leading");
    typing_frame(&mut app, &ctx, key(egui::Key::ArrowUp, alt | shift));
    assert!(style(&app, 3).baseline_shift > 0.0, "Alt+Shift+Up raises the baseline");
    assert_eq!(style(&app, 0).baseline_shift, 0.0);
    // A caret between "b" and "c".
    typing_frame(&mut app, &ctx, key(egui::Key::ArrowLeft, egui::Modifiers::NONE));
    typing_frame(&mut app, &ctx, key(egui::Key::ArrowLeft, alt));
    assert_eq!(style(&app, 1).kerning, Some(-inc), "Alt+Left kerns at the caret");
    // The caret did not move by a word: typing goes in where it was.
    typing_frame(&mut app, &ctx, vec![egui::Event::Text("x".into())]);
    assert_eq!(plain(&app, id), "abxcd");
    // In one frame the steps run in the order the keys came: Alt+Right tracks "abx" before a plain Left collapses it.
    typing_frame(&mut app, &ctx, key(egui::Key::Home, shift));
    typing_frame(&mut app, &ctx, [key(egui::Key::ArrowRight, alt), key(egui::Key::ArrowLeft, egui::Modifiers::NONE)].concat());
    assert_eq!(style(&app, 0).tracking, inc, "the step ran on the range, before the move that collapsed it");
}

/// Alt+wheel notches keep the document point under the pointer still when the pointer is over art above the first
/// artboard and over the empty pasteboard beside it, as they do over the artboard.
#[test]
fn alt_wheel_zoom_off_the_artboard_keeps_the_point_under_the_pointer() {
    let alt_wheel = || egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, 1.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::ALT,
        source: egui::MouseWheelSource::Wheel,
    };
    let cases = [("art above the artboard", -400.0, Point::new(150.0, -350.0)), ("pasteboard", 40.0, Point::new(-200.0, 50.0))];
    for (case, art_y, pointer_doc) in cases {
        let (mut app, ctx, _) = rectangle_tool();
        for i in 0..10 {
            app.session.execute("shape.rectangle", &json!({"x": f64::from(i) * 30.0, "y": art_y, "width": 20, "height": 20})).unwrap();
        }
        app.session.prefs.animated_zoom = false;
        app.select_tool("selection");
        let view = app.view_mut().unwrap();
        view.center = Point::new(pointer_doc.x + 60.0, pointer_doc.y + 40.0);
        view.zoom = 1.0;
        view.fitted = true;
        app_step(&mut app, &ctx, vec![]);
        let at = app.canvas_view().unwrap().to_screen(pointer_doc);
        app_step(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
        let before = app.canvas_view().unwrap();
        let anchor = before.to_doc(at);
        assert!(anchor.distance(pointer_doc) < 0.01, "{case}: the pointer starts over {pointer_doc:?}");
        let mut zoom = before.zoom;
        for notch in 0..3 {
            app_step(&mut app, &ctx, vec![alt_wheel()]);
            let now = app.canvas_view().unwrap();
            assert!(now.zoom > zoom, "{case}: notch {notch} zooms in");
            zoom = now.zoom;
            let drift = now.to_doc(at).distance(anchor);
            assert!(drift < 0.01, "{case}: notch {notch} moves the point under the pointer by {drift} pt");
        }
    }
}

/// Artboards made with no spacing touch, and the canvas paints every artboard's drop shadow before any artboard's
/// paper, so the lower artboard's shadow does not darken the upper one along the shared edge.
#[test]
fn touching_artboards_cast_no_shadow_on_each_other() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200, "artboards": 2, "artboardLayout": {"layout": "column", "spacing": 0}})).unwrap();
    let boards: Vec<_> = app.session.active().unwrap().doc.artboards.iter().map(|ab| ab.rect).collect();
    assert_eq!(boards[0].y1, boards[1].y0, "the artboards touch");
    app.ui.task_bar = false;
    app.ui.view.rulers = false;
    app.canvas.worker_started = true;
    let ctx = crate::testing::ui_context();
    let _ = shapes(&mut app, &ctx);
    let view = app.view_mut().unwrap();
    (view.zoom, view.center) = (1.0, Point::new(100.0, 200.0));
    let all = shapes(&mut app, &ctx);
    let papers: Vec<usize> = all
        .iter()
        .enumerate()
        .filter(|(_, s)| matches!(s, Shape::Mesh(m) if m.texture_id == egui::TextureId::default() && m.vertices.first().is_some_and(|v| v.color == Color32::WHITE)))
        .map(|(at, _)| at)
        .collect();
    let shadows: Vec<usize> = all.iter().enumerate().filter(|(_, s)| matches!(s, Shape::Rect(r) if r.blur_width > 0.0)).map(|(at, _)| at).collect();
    assert_eq!((papers.len(), shadows.len()), (2, 2), "each artboard paints its paper and casts a shadow");
    assert!(shadows.iter().all(|s| papers.iter().all(|p| s < p)), "every shadow lies under both papers: shadows {shadows:?}, papers {papers:?}");
}

/// An Objects on Path click that attaches nothing says why in the status bar. The click that then
/// attaches clears that message, and leaves a message set since in place.
#[test]
fn an_objects_on_path_click_says_why_it_attached_nothing_until_one_attaches() {
    use vectorcraft_tools::objects_on_path::{CLICK_PATH, SELECT_OBJECTS};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let id = |v: serde_json::Value| v["id"].as_u64().unwrap();
    app.session.execute("shape.line", &json!({"x1": 50, "y1": 200, "x2": 350, "y2": 200})).unwrap();
    let square = id(app.session.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 20, "height": 20})).unwrap());
    app.session.execute("select.none", &json!({})).unwrap();
    app.select_tool("objectsOnPath");
    let view = app.view_info();
    let click = |app: &mut VectorcraftApp, x: f64, y: f64| {
        for kind in [PointerKind::Down, PointerKind::Up] {
            crate::canvas::dispatch(app, &PointerEvent::new(kind, x, y), view);
        }
    };
    click(&mut app, 200.0, 200.0);
    assert_eq!(app.ui.status, SELECT_OBJECTS, "nothing is selected");
    app.session.execute("select.set", &json!({"ids": [square]})).unwrap();
    click(&mut app, 200.0, 280.0);
    assert_eq!(app.ui.status, CLICK_PATH, "the click missed the path");
    click(&mut app, 200.0, 200.0);
    assert_eq!(app.ui.status, "", "the click that attaches clears the message");
    app.session.execute("edit.undo", &json!({})).unwrap();
    app.session.execute("select.set", &json!({"ids": [square]})).unwrap();
    click(&mut app, 200.0, 280.0);
    assert_eq!(app.ui.status, CLICK_PATH);
    app.status("A newer message");
    click(&mut app, 200.0, 200.0);
    assert_eq!(app.ui.status, "A newer message", "a message set since stays");

    app.session.execute("shape.line", &json!({"x1": 50, "y1": 250, "x2": 350, "y2": 250})).unwrap();
    app.session.execute("select.set", &json!({"ids": [square]})).unwrap();
    click(&mut app, 200.0, 280.0);
    assert_eq!(app.ui.status, CLICK_PATH);
    click(&mut app, 200.0, 250.0);
    assert!(app.ui.status.contains("an object already on a path can't be attached again"), "the refusal replaces the guidance: {}", app.ui.status);
}
