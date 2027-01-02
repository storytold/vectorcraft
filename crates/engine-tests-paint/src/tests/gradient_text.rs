//! The paint of type as it is drawn: a plain fill inside the text's bounds, a gradient vector across
//! the text, and run strokes fitted like object strokes.

use craft_geom::Rect;
use serde_json::json;
use vectorcraft_color::Paint;
use vectorcraft_doc::{Document, NodeId, NodeKind, TextObject, appearance::stroke_paint_bounds};
use vectorcraft_testkit::fixtures::{exec, session_with};
use vectorcraft_testkit::raster::{Image, assert_similar, render_view};

#[test]
fn text_renders_ink_inside_its_bounds() {
    let mut s = session_with(200.0, 100.0);
    exec(&mut s, "text.create", json!({"x": 10, "y": 60, "text": "Hello", "size": 40}));
    exec(&mut s, "paint.setFill", json!({"color": "#000000"}));
    let doc = s.doc().unwrap().doc.clone();
    let img = render_view(&doc, 200, 100);
    let ink = img.ink();
    assert!(ink > 300, "text rendered {ink} px");
    // Nothing far away from the text.
    let far = (150..200).flat_map(|x| (0..100).map(move |y| (x, y))).filter(|&(x, y)| img.over_white(x, y) != [255, 255, 255]).count();
    assert_eq!(far, 0);
    // Outlined text renders the same pixels (within anti-aliasing).
    exec(&mut s, "select.all", json!({}));
    exec(&mut s, "type.createOutlines", json!({}));
    let outlined = render_view(&s.doc().unwrap().doc, 200, 100);
    assert_similar(&img, &outlined, 24.0, 0.01);
}

/// Mean red and blue of the solid ink (no green: the ramp has none, the paper and anti-aliased
/// edges do) in columns `x0..x1`.
fn ink_tint(img: &Image, x0: u32, x1: u32) -> (f64, f64) {
    let px: Vec<[u8; 4]> =
        (x0..x1).flat_map(|x| (0..img.height).map(move |y| (x, y))).map(|(x, y)| img.pixel(x, y)).filter(|p| p[3] == 255 && p[1] < 40).collect();
    assert!(px.len() > 20, "ink in {x0}..{x1}: {}", px.len());
    let mean = |c: usize| px.iter().map(|p| p[c] as f64).sum::<f64>() / px.len() as f64;
    (mean(0), mean(2))
}

#[test]
fn gradient_vector_runs_across_the_text() {
    let mut s = session_with(300.0, 100.0);
    exec(&mut s, "text.create", json!({"x": 10, "y": 80, "text": "HHHHHH", "size": 60}));
    exec(&mut s, "paint.setFill", json!({"gradient": {"stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}}));
    exec(&mut s, "paint.setGradientGeom", json!({"start": [10, 50], "end": [200, 50]}));
    let img = render_view(&s.doc().unwrap().doc, 300, 100);
    let (r0, b0) = ink_tint(&img, 10, 50);
    let (r1, b1) = ink_tint(&img, 150, 200);
    assert!(r0 > 180.0 && b0 < 75.0, "red where the vector starts: {r0} {b0}");
    assert!(b1 > 160.0 && r1 < 95.0, "blue where it ends: {r1} {b1}");
}

fn text_mut(doc: &mut Document, id: NodeId) -> &mut TextObject {
    match &mut doc.node_mut(id).unwrap().kind {
        NodeKind::Text(t) => t,
        k => panic!("not text: {k:?}"),
    }
}

/// `doc` with every run's stroke gradient pinned to its fit on `b`.
fn pinned(doc: &Document, id: NodeId, b: Rect) -> Document {
    let mut d = doc.clone();
    for r in &mut text_mut(&mut d, id).runs {
        if let Paint::Gradient(g) = &mut r.style.stroke {
            g.pin(b);
        }
    }
    d
}

#[test]
fn unplaced_run_stroke_gradients_fit_the_stroke_inflated_box() {
    let mut s = session_with(300.0, 100.0);
    exec(&mut s, "text.create", json!({"x": 10, "y": 80, "text": "HHHH", "size": 60}));
    exec(&mut s, "paint.setFill", json!({"none": true}));
    exec(&mut s, "paint.setStroke", json!({"gradient": {"stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}}));
    let id = s.doc().unwrap().selection.objects[0];
    let mut doc: Document = (*s.doc().unwrap().doc).clone();
    let t = text_mut(&mut doc, id);
    t.runs.iter_mut().for_each(|r| r.style.stroke_width = 8.0);
    let lb = t.local_bounds();
    let unplaced = render_view(&doc, 300, 100);
    // Pinned to the fit on the layout box grown by half the 8 pt weight, it draws the same pixels;
    // the bare layout box would not.
    assert_eq!(render_view(&pinned(&doc, id, stroke_paint_bounds(lb, 8.0)), 300, 100), unplaced);
    assert_ne!(render_view(&pinned(&doc, id, lb), 300, 100), unplaced);
}

/// Coverage rendering keeps the shape of faint character paint without making invisible paint visible.
#[test]
fn coverage_keeps_positive_character_fill_opacity_at_full_strength() {
    use craft_geom::Affine;
    use vectorcraft_render::{RenderOptions, Renderer};
    let mut s = session_with(150.0, 100.0);
    exec(&mut s, "text.create", json!({"x": 10, "y": 80, "text": "HH", "size": 60}));
    let id = s.doc().unwrap().selection.objects[0];
    let mut doc: Document = (*s.doc().unwrap().doc).clone();
    let render = |doc: &Document, coverage_opacity| {
        let opts = RenderOptions { coverage_opacity, background: None, ..Default::default() };
        Image::from_rendered(&Renderer::new().render(doc, 150, 100, Affine::IDENTITY, &opts))
    };
    let opaque = render(&doc, true);
    assert!(opaque.count(|p| p[3] == 255) > 0);
    text_mut(&mut doc, id).runs[0].style.fill_opacity = 0.3;
    let faint = render(&doc, false);
    assert!(faint.count(|p| p[3] > 0) > 0);
    assert_eq!(faint.count(|p| p[3] == 255), 0);
    assert_eq!(render(&doc, true), opaque);
    text_mut(&mut doc, id).runs[0].style.fill_opacity = 0.0;
    assert_eq!(render(&doc, true).count(|p| p[3] > 0), 0);
}
