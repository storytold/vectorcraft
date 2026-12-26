//! Object → Flatten Transparency (M3.91): atomic regions with the composited colours, rasterized
//! complex regions, the options and presets, undo and the look of the result.

use craft_geom::{Point, Rect};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{AppearanceItem, Node, NodeKind};
use vectorcraft_render::{Rendered, Renderer};

use crate::*;

include!("support/flatten.rs");

#[test]
fn flatten_painted_type_clip_preserves_glyph_region_for_export() {
    let _settings = settings_lock();
    for layer in [false, true] {
        let (s, _) = painted_type_clip(layer);
        let before = picture(&s);
        let options = crate::cmd::FlattenOptions { no_transparency: Some(Default::default()), ..Default::default() };
        let doc = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &options).unwrap().unwrap();
        let after = Renderer::new().render_region(&doc, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
        assert_painted_type_clip(&before, &after);
    }
}

/// The balance's region limit, `10^(balance/20)` rounded down, is the most regions a group keeps.
#[test]
fn the_region_limit_is_the_most_regions_the_balance_keeps() {
    use crate::cmd::FlattenOptions;
    for balance in [0.0, 1.0, 5.0, 16.0, 17.0, 20.0, 40.0, 60.0, 75.0, 99.0, 99.99, 100.0] {
        for clip in [false, true] {
            let o = FlattenOptions::from_params(&json!({"balance": balance, "clipComplexRegions": clip})).unwrap();
            match o.region_limit() {
                Some(n) => {
                    assert!(!o.rasterize_all(n) && o.rasterize_all(n + 1), "balance {balance}: limit {n}");
                    assert!(!clip, "balance {balance}: a limit with Clip Complex Regions");
                }
                None => assert!(clip || balance <= 0.0 || balance >= 100.0, "balance {balance}: no limit"),
            }
        }
    }
}

/// A row of four half-transparent rectangles splits into 7 regions. Under the balance's region
/// limit (10), at it (7), just over it (6) and far over it (1), Flatten Transparency, the flattened
/// document and the EPS file come out as they do when every region is built.
#[test]
fn groups_over_the_region_limit_flatten_as_with_every_region_built() {
    use crate::cmd::FlattenOptions;
    use crate::cmd::flatten::{flatten_document, with_every_region as every};
    let _settings = settings_lock();
    let setup = || {
        let mut s = session();
        let ids: Vec<u64> = (0..4).map(|k| rect(&mut s, 10.0 + 30.0 * f64::from(k), 10.0, 40.0, 60.0, "#ff8000")).collect();
        run(&mut s, "transparency.set", json!({"ids": ids, "opacity": 50}));
        (s, ids)
    };
    let eps = |s: &mut Session, balance: u32| {
        let r = run(s, "document.exportEps", json!({"flattener": {"balance": balance}, "previewFormat": "none", "thumbnails": false}));
        let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
        String::from_utf8_lossy(&bytes).lines().filter(|l| !l.contains("CreationDate")).collect::<Vec<_>>().join("\n")
    };
    for (balance, vector, rasterized) in [(20, 7, 0), (17, 7, 0), (16, 0, 1), (5, 0, 1)] {
        let (mut s, _) = setup();
        let o = FlattenOptions::from_params(&json!({"balance": balance})).unwrap();
        let src = s.doc().unwrap().doc.clone();
        let flat = flatten_document(&src, &o).unwrap();
        assert!(flat == every(|| flatten_document(&src, &o).unwrap()), "balance {balance}: flattened document");
        assert_eq!(eps(&mut s, balance), every(|| eps(&mut s, balance)), "balance {balance}: EPS");
        let (mut s, ids) = setup();
        let got = flatten(&mut s, json!({"ids": ids, "balance": balance}));
        assert_eq!((got.1, got.2), (vector, rasterized), "balance {balance}");
        let (mut t, ids) = setup();
        let want = every(|| flatten(&mut t, json!({"ids": ids, "balance": balance})));
        assert_eq!(got, want, "balance {balance}");
        // The two documents were made apart, so their creation times can differ.
        let (a, b) = (&s.doc().unwrap().doc, &t.doc().unwrap().doc);
        assert!(a.layers == b.layers && a.images == b.images, "balance {balance}: Flatten Transparency");
    }
}

/// A linear or radial gradient under a half-transparent object becomes regions of gradients: the
/// gradient alone, and its colors under the object, with no image, and the look stays.
#[test]
fn linear_and_radial_gradients_under_transparency_stay_gradients() {
    let _settings = settings_lock();
    for kind in ["linear", "radial"] {
        for clip in [true, false] {
            let mut s = session();
            let g = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#000000");
            red_to_blue(&mut s, g, kind);
            let t = rect(&mut s, 80.0, 80.0, 100.0, 100.0, "#20c040");
            run(&mut s, "transparency.set", json!({"ids": [t], "opacity": 50}));
            let before = picture(&s);
            let ((ids, vector, rasterized), preparations) = crate::cmd::flatten::with_source_preparations(|| {
                flatten(&mut s, json!({"ids": [g, t], "preset": "high", "clipComplexRegions": clip}))
            });
            assert_eq!(preparations, 1, "one source preparation shared by both gradient regions");
            assert_eq!((rasterized, vector), (0, 3), "{kind}, clip {clip}");
            let grads = region_gradients(&s, ids[0]);
            assert_eq!(grads.len(), 2, "{kind}, clip {clip}: the gradient alone and under the green");
            let want = if kind == "linear" { vectorcraft_color::GradientKind::Linear } else { vectorcraft_color::GradientKind::Radial };
            assert!(grads.iter().all(|p| p.gradient.kind == want), "{kind}");
            assert!(changed(&before, &picture(&s)) < 0.005, "{kind}, clip {clip}");
        }
    }
}

/// Flattening a document for export in which two objects have the same id (a damaged file)
/// removes both objects and puts one group in their place.
#[test]
fn flattening_objects_that_share_an_id_removes_both() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#ff0000");
    let b = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#0000ff");
    run(&mut s, "transparency.set", json!({"ids": [a, b], "opacity": 50}));
    let mut doc = (*s.doc().unwrap().doc).clone();
    doc.node_mut(NodeId(b)).unwrap().id = NodeId(a);
    let flat = crate::cmd::flatten::flatten_document(&doc, &crate::cmd::FlattenOptions::default()).unwrap().unwrap();
    let art = flat.layers[0].children().unwrap();
    assert_eq!(art.len(), 1, "one group where the two objects were");
    assert!(matches!(art[0].kind, NodeKind::Group { .. }) && art[0].id != NodeId(a));
}

/// In a file without transparency, art that only the fill of its group or layer paints is still
/// drawn when a see-through object elsewhere is flattened.
#[test]
fn a_file_without_transparency_keeps_the_fill_of_a_group_or_layer() {
    let _settings = settings_lock();
    for by_layer in [false, true] {
        let mut s = session();
        let id = rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#00ff00");
        let half = rect(&mut s, 120.0, 120.0, 40.0, 40.0, "#ff0000");
        run(&mut s, "transparency.set", json!({"ids": [half], "opacity": 50}));
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let group = doc.alloc_id();
        let member = doc.node_mut(NodeId(id)).unwrap();
        member.appearance = Default::default();
        let member = std::sync::Arc::new(member.clone());
        *doc.node_mut(NodeId(id)).unwrap() = Node::group(group, vec![member]);
        let owner = if by_layer { doc.layers[0].id } else { group };
        let blue = Paint::solid(Color::rgb8(0, 0, 255));
        doc.node_mut(owner).unwrap().appearance = vectorcraft_doc::Appearance::basic(blue, Paint::None, 0.0).into();
        let o = crate::cmd::FlattenOptions { no_transparency: Some(Default::default()), ..Default::default() };
        let flat = crate::cmd::flatten::flatten_document(doc, &o).unwrap().unwrap();
        let flat = Renderer::new().render_region(&flat, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
        let shown = pixel(&flat, Point::new(40.5, 40.5));
        assert!(shown[0] <= 2 && shown[1] <= 2 && shown[2] >= 253, "layer {by_layer}: the fill draws {shown:?}");
    }
}

/// A see-through object in a layer with a fill of its own is flattened with the art that it reaches.
/// Type of that layer beside it stays type, painted by the fill of the layer.
#[test]
fn a_see_through_object_leaves_the_type_beside_it_in_a_painted_layer() {
    let _settings = settings_lock();
    for over_type in [false, true] {
        let mut s = session();
        run(&mut s, "text.create", json!({"x": 10, "y": 150, "text": "Hi", "size": 24}));
        let half = rect(&mut s, if over_type { 5.0 } else { 120.0 }, if over_type { 120.0 } else { 20.0 }, 50.0, 50.0, "#ff0000");
        run(&mut s, "transparency.set", json!({"ids": [half], "opacity": 50}));
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut fill = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::None, 0.0);
        fill.set_contents_at(1);
        let layer = doc.layers[0].id;
        doc.node_mut(layer).unwrap().appearance = fill.into();
        let flat = crate::cmd::flatten::flatten_document(doc, &Default::default()).unwrap().unwrap();
        assert!(!flat.layers.iter().any(|l| l.shows_transparency()), "over type {over_type}: the object is flattened");
        assert_eq!(flat.any_node(|n| matches!(n.kind, NodeKind::Text(_))), !over_type, "over type {over_type}");
        let painted = flat.any_node(|n| {
            matches!(n.kind, NodeKind::Group { .. })
                && n.children().is_some_and(|c| c.iter().any(|c| matches!(c.kind, NodeKind::Text(_))))
                && n.appearance.fill().is_some()
        });
        assert_eq!(painted, !over_type, "over type {over_type}: the fill of the layer paints the type");
    }
}

/// The gradient and the random Transform effect of a layer draw as before once its art is in a group
/// that they paint, also beside a hidden object, which neither the gradient nor the effect measures.
#[test]
fn a_flattened_document_draws_the_gradient_and_random_effect_of_a_layer_as_before() {
    let _settings = settings_lock();
    for random in [false, true] {
        let mut s = session();
        rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#00ff00");
        let hidden = rect(&mut s, 140.0, 20.0, 40.0, 40.0, "#00ff00");
        let half = rect(&mut s, 20.0, 140.0, 40.0, 40.0, "#ff0000");
        run(&mut s, "transparency.set", json!({"ids": [half], "opacity": 50}));
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(NodeId(hidden)).unwrap().visible = false;
        let mut above = Node::layer(doc.alloc_id(), "Above", vectorcraft_doc::LayerColor::Preset(1));
        let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
        *above.children_mut().unwrap() = vec![layer.children_mut().unwrap().pop().unwrap()];
        let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default())));
        let mut look = vectorcraft_doc::Appearance::basic(gradient, Paint::None, 0.0);
        if random {
            let params = json!({"moveH": 60, "rotate": 90, "random": true});
            look.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        }
        layer.appearance = look.into();
        doc.layers.push(std::sync::Arc::new(above));
        let flat = crate::cmd::flatten::flatten_document(doc, &Default::default()).unwrap().unwrap();
        let after = Renderer::new().render_region(&flat, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
        let before = picture(&s);
        // The band that the painted square can reach. Only its antialiased edges can differ.
        let off = (0..200)
            .flat_map(|x| (22..58).map(move |y| (x, y)))
            .filter(|&(x, y)| before.pixel(x, y).iter().zip(&after.pixel(x, y)).any(|(a, b)| a.abs_diff(*b) > 8));
        let off = off.count();
        assert!(off <= 200, "random {random}: {off} pixels differ");
        let white = (0..200).filter(|&x| before.pixel(x, 40) == [255; 4]).count();
        assert!(white < 180, "random {random}: the square is on the page");
    }
}

/// Flatten Transparency gives an envelope of a half-transparent rectangle with a Transform effect, and
/// a grid repeat of such a rectangle, the shapes that the canvas draws.
#[test]
fn live_objects_with_effects_in_them_flatten_to_the_shapes_on_the_canvas() {
    let _settings = settings_lock();
    type Make = fn(&mut Session, u64) -> u64;
    let cases: [(&str, Make); 3] = [
        ("envelope", |s, _| run(s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 50}))["id"].as_u64().unwrap()),
        ("envelope without Distort Appearance", |s, _| {
            let id = run(s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 50}))["id"].as_u64().unwrap();
            run(s, "object.envelope.options", json!({"distortAppearance": false}));
            id
        }),
        ("grid repeat", |s, a| {
            run(s, "object.repeat.grid", json!({"ids": [a], "rows": 1, "cols": 2, "hSpacing": 30, "vSpacing": 0}))["id"].as_u64().unwrap()
        }),
    ];
    for (what, make) in cases {
        let mut s = session();
        let a = rect(&mut s, 60.0, 80.0, 30.0, 40.0, "#ff0000");
        run(&mut s, "effect.apply", json!({"ids": [a], "item": null, "effect": "distort.transform", "params": {"scaleH": 200, "moveH": 10}}));
        run(&mut s, "transparency.set", json!({"ids": [a], "opacity": 50}));
        run(&mut s, "select.set", json!({"ids": [a]}));
        let id = make(&mut s, a);
        let live = picture(&s);
        run(&mut s, "object.flattenTransparency", json!({"ids": [id], "balance": 100}));
        let off = changed(&live, &picture(&s));
        assert!(off < 0.005, "{what}: {off} of the picture changed");
    }
}

/// Flattening for EPS draws a distorted Repeater that did not fit in the export's allowance with
/// its distortion, so the file needs no warning about it.
#[test]
fn flattening_for_eps_keeps_the_distortion_of_a_repeater_that_stays_live() {
    let _settings = settings_lock();
    let mut s = session();
    let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0, "#ffffff");
    let art = rect(&mut s, 0.0, 0.0, 10.0, 10.0, "#ff0000");
    run(&mut s, "effect.apply", json!({"ids": [boundary], "effect": "distort.transform", "params": {"moveH": 90}}));
    run(&mut s, "object.repeater.make", json!({"ids": [boundary, art], "boundary": boundary, "distorted": true}));
    let doc = s.doc().unwrap().doc.clone();
    let page = Rect::new(0.0, 0.0, 200.0, 200.0);
    let o = crate::cmd::flatten::FlattenOptions { preserve_alpha: false, ..Default::default() };
    let flat = || crate::cmd::flatten::flatten_expanded_noting_in(&doc, &o, &[page]).unwrap().0;
    let flat = vectorcraft_render::effects::with_repeater_allowance(0, flat).unwrap_or_else(|| panic!("the Repeater is flattened"));
    let live = |l| vectorcraft_render::effects::holds_distorted_repeater(&flat, l, Default::default());
    assert!(!flat.layers.iter().any(|l| live(l)), "no Repeater stays live");
    let drawn = Renderer::new().render_region(&flat, page, 1.0, true);
    let live = picture(&s);
    let past_boundary = (0..200u32).flat_map(|y| (110..200u32).map(move |x| (x, y))).any(|(x, y)| live.pixel(x, y)[..3] != [255, 255, 255]);
    assert!(past_boundary, "the distortion moves the copies past the boundary");
    // The copies become an image, whose edges are sampled again here.
    assert!(changed(&live, &drawn) < 0.05, "the flattened copies moved ({})", changed(&live, &drawn));
}
