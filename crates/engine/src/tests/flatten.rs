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

/// Moves the objects `ids` into a new layer above the others. → that layer's id.
fn move_to_layer_above(s: &mut Session, ids: &[u64]) -> NodeId {
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut above = Node::layer(doc.alloc_id(), "Above", vectorcraft_doc::LayerColor::Preset(1));
    let art = ids.iter().map(|&id| doc.remove(NodeId(id)).unwrap()).collect();
    *above.children_mut().unwrap() = art;
    let id = above.id;
    doc.layers.push(std::sync::Arc::new(above));
    id
}

/// A flattened document shows a layer at the top of the document with the layer's own opacity, blend
/// mode, opacity mask, isolated blending, knockout group, effects, fill and clipping mask, over the
/// art of the layer below.
#[test]
fn a_flattened_document_shows_a_top_layer_with_its_own_transparency() {
    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::{Appearance, Effect, Knockout, OpacityMask};
    let _settings = settings_lock();
    for kind in ["opacity", "blend", "mask", "isolate", "isolated symbol", "knockout", "effect", "fill", "clip", "sublayer"] {
        let mut s = session();
        rect(&mut s, 10.0, 10.0, 180.0, 180.0, "#0080ff");
        let red = rect(&mut s, 40.0, 40.0, 80.0, 80.0, "#ff0000");
        let green = rect(&mut s, 80.0, 80.0, 80.0, 80.0, "#20a040");
        let white = rect(&mut s, 60.0, 60.0, 90.0, 90.0, "#ffffff");
        let layer = move_to_layer_above(&mut s, &[red, green]);
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut window = std::sync::Arc::unwrap_or_clone(doc.remove(NodeId(white)).unwrap());
        match kind {
            "isolate" => doc.node_mut(NodeId(red)).unwrap().blend = BlendMode::Multiply,
            // The blend mode is in the symbol's art, not on the instance.
            "isolated symbol" => {
                let mut art = doc.node(NodeId(red)).unwrap().clone();
                art.id = doc.alloc_id();
                art.blend = BlendMode::Multiply;
                doc.symbols.push(vectorcraft_doc::Symbol { name: "Shade".into(), art: std::sync::Arc::new(art), dynamic: false });
                *doc.node_mut(NodeId(red)).unwrap() =
                    Node::new(NodeId(red), NodeKind::SymbolInstance { symbol: "Shade".into(), xf: Default::default() });
            }
            "knockout" => [red, green].into_iter().for_each(|id| doc.node_mut(NodeId(id)).unwrap().opacity = 0.5),
            _ => {}
        }
        let inner = doc.alloc_id();
        let above = doc.node_mut(layer).unwrap();
        match kind {
            "blend" => above.blend = BlendMode::Multiply,
            "mask" => above.extras_mut().mask = Some(Box::new(OpacityMask::new(window, true))),
            "isolate" | "isolated symbol" => above.isolate = true,
            "knockout" => above.knockout = Knockout::On,
            "effect" => {
                let params = json!({"x": 20, "y": 20, "blur": 0});
                above.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params, visible: true });
            }
            "fill" => {
                above.appearance = Appearance::basic(Paint::solid(Color::rgb8(255, 221, 0)), Paint::None, 0.0).into();
                above.opacity = 0.5;
            }
            "clip" => {
                window.set_clipping_path(true);
                above.children_mut().unwrap().insert(0, std::sync::Arc::new(window));
                above.set_clips(true);
                above.opacity = 0.5;
            }
            "sublayer" => {
                let mut sublayer = Node::layer(inner, "Inner", vectorcraft_doc::LayerColor::Preset(2));
                std::mem::swap(sublayer.children_mut().unwrap(), above.children_mut().unwrap());
                above.children_mut().unwrap().push(std::sync::Arc::new(sublayer));
                above.opacity = 0.5;
            }
            _ => above.opacity = 0.5,
        }
        let flat = crate::cmd::flatten::flatten_document(doc, &Default::default()).unwrap();
        let flat = flat.unwrap_or_else(|| panic!("{kind}: the layer is flattened"));
        assert!(!flat.layers.iter().any(|l| l.shows_transparency()), "{kind}: no transparency is left");
        let before = picture(&s);
        let after = Renderer::new().render_region(&flat, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
        // Points at least 10 pt from any edge: the backdrop, the red, the red in the window, both
        // squares, the green, and the shadow of each square alone.
        for (x, y) in [(25.0, 25.0), (50.0, 50.0), (70.0, 70.0), (100.0, 100.0), (135.0, 135.0), (70.0, 130.0), (170.0, 170.0)] {
            let (want, got) = (pixel(&before, Point::new(x, y)), pixel(&after, Point::new(x, y)));
            for (a, b) in want.into_iter().zip(got) {
                assert!(a.abs_diff(b) <= 3, "{kind}: at {x}, {y} the art shows {want:?}, flattened {got:?}");
            }
        }
    }
}

/// Asserts that `flat` shows `points` as the document of `s` does.
fn assert_shown_as(s: &Session, flat: &vectorcraft_doc::Document, points: &[(f64, f64)], what: &str) {
    let before = picture(s);
    let after = Renderer::new().render_region(flat, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
    for &(x, y) in points {
        let (want, got) = (pixel(&before, Point::new(x, y)), pixel(&after, Point::new(x, y)));
        for (a, b) in want.into_iter().zip(got) {
            assert!(a.abs_diff(b) <= 3, "{what}: at {x}, {y} the art shows {want:?}, flattened {got:?}");
        }
    }
}

/// In a flattened document, Knockout Group of a top layer acts on a stroke of the layer itself that is
/// see-through and paints two objects, or that uses Multiply, and Isolate Blending acts on a Multiply
/// stroke of a group in the layer. A fill or stroke of a layer that paints several objects is one
/// element of the knockout group with an object opacity, which the shape it knocks out ignores. One
/// that paints a single object keeps its own opacity in that shape, so it looks the same without the
/// setting.
#[test]
fn a_flattened_document_applies_the_settings_of_a_layer_to_strokes_of_layers_and_groups() {
    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::{Appearance, Knockout};
    let _settings = settings_lock();
    // A point where the setting changes what shows: the stroke over the red, and the stroke beside it.
    for (kind, changed_at) in [("knockout", (65.0, 100.0)), ("blending knockout", (65.0, 100.0)), ("isolate", (55.0, 100.0))] {
        let mut s = session();
        rect(&mut s, 10.0, 10.0, 180.0, 180.0, "#0080ff");
        let mut art = vec![rect(&mut s, 60.0, 60.0, 80.0, 80.0, "#ff0000")];
        if kind == "knockout" {
            // Its stroke is away from the points looked at and from the stroke of the first square.
            art.push(rect(&mut s, 165.0, 165.0, 10.0, 10.0, "#ff0000"));
        }
        let layer = move_to_layer_above(&mut s, &art);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(255, 221, 0)), 20.0);
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let group = doc.alloc_id();
        let above = doc.node_mut(layer).unwrap();
        if kind == "knockout" {
            look.stroke_mut().unwrap().opacity = 0.5;
        } else {
            look.stroke_mut().unwrap().blend = BlendMode::Multiply;
        }
        if kind == "isolate" {
            let mut group = Node::group(group, std::mem::take(above.children_mut().unwrap()));
            group.appearance = look.into();
            above.children_mut().unwrap().push(std::sync::Arc::new(group));
        } else {
            above.appearance = look.into();
        }
        let at = Point::new(changed_at.0, changed_at.1);
        let without = pixel(&picture(&s), at);
        let above = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(layer).unwrap();
        (above.knockout, above.isolate) = if kind == "isolate" { (Knockout::Neutral, true) } else { (Knockout::On, false) };
        assert_ne!(pixel(&picture(&s), at), without, "{kind}: the setting changes the art");
        let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &Default::default()).unwrap();
        let flat = flat.unwrap_or_else(|| panic!("{kind}: the layer is flattened"));
        assert!(!flat.layers.iter().any(|l| l.shows_transparency()), "{kind}: no transparency is left");
        // The blue, the stroke beside the red, the stroke over the red, and the red.
        assert_shown_as(&s, &flat, &[(25.0, 25.0), (55.0, 100.0), (65.0, 100.0), (100.0, 100.0)], kind);
    }
}

/// A flattened document shows the step that a blend draws from hidden keys that are see-through, blend,
/// or show a symbol with see-through art. Between hidden opaque keys there is nothing to flatten.
#[test]
fn a_flattened_document_shows_the_steps_between_hidden_see_through_keys() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Symbol};
    let _settings = settings_lock();
    for (kind, flattens) in [("opacity", true), ("blend", true), ("symbol", true), ("opaque", false)] {
        let mut s = session();
        rect(&mut s, 10.0, 10.0, 180.0, 180.0, "#0080ff");
        let keys = [20.0, 140.0].map(|x| NodeId(rect(&mut s, x, 80.0, 40.0, 40.0, "#ffdd00")));
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut children = vec![];
        for (id, x) in keys.into_iter().zip([0.0, 120.0]) {
            let mut key = std::sync::Arc::unwrap_or_clone(doc.remove(id).unwrap());
            match kind {
                "opacity" => key.opacity = 0.5,
                "blend" => key.blend = vectorcraft_color::BlendMode::Multiply,
                // Both keys are instances of the symbol made from the first square.
                "symbol" => {
                    let instance = NodeKind::SymbolInstance { symbol: "Square".into(), xf: craft_geom::Affine::translate((x, 0.0)) };
                    let mut art = std::mem::replace(&mut key, Node::new(id, instance));
                    if x == 0.0 {
                        art.id = doc.alloc_id();
                        art.opacity = 0.5;
                        doc.symbols.push(Symbol { name: "Square".into(), art: std::sync::Arc::new(art), dynamic: false });
                    }
                }
                _ => {}
            }
            key.visible = false;
            children.push(std::sync::Arc::new(key));
        }
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children, spec });
        std::sync::Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(std::sync::Arc::new(blend));
        let shown = picture(&s);
        assert_ne!(pixel(&shown, Point::new(100.0, 100.0)), pixel(&shown, Point::new(25.0, 25.0)), "{kind}: the step shows");
        let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &Default::default()).unwrap();
        assert_eq!(flat.is_some(), flattens, "{kind}");
        if let Some(flat) = flat {
            // The blue, the place of a hidden key, and the step.
            assert_shown_as(&s, &flat, &[(25.0, 25.0), (40.0, 100.0), (100.0, 100.0)], kind);
        }
    }
}

/// See-through art that stays in an isolated layer with a clipping mask shows the opaque art of the layer
/// below it, also when Knockout Group of that layer is on.
#[test]
fn see_through_art_in_a_clipping_layer_shows_the_art_of_a_knockout_layer_below() {
    use vectorcraft_doc::{Appearance, Knockout};
    let _settings = settings_lock();
    for knockout in [Knockout::Neutral, Knockout::On] {
        let mut s = session();
        rect(&mut s, 10.0, 10.0, 180.0, 180.0, "#0080ff");
        let window = rect(&mut s, 60.0, 60.0, 90.0, 90.0, "#ffffff");
        let black = rect(&mut s, 40.0, 40.0, 120.0, 120.0, "#000000");
        let layer = move_to_layer_above(&mut s, &[window, black]);
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        std::sync::Arc::make_mut(&mut doc.layers[0]).knockout = knockout;
        let clip = doc.node_mut(NodeId(window)).unwrap();
        clip.appearance = Appearance::default().into();
        clip.set_clipping_path(true);
        doc.node_mut(NodeId(black)).unwrap().opacity = 0.5;
        let above = doc.node_mut(layer).unwrap();
        above.set_clips(true);
        above.isolate = true;
        let flat = crate::cmd::flatten::flatten_document(doc, &Default::default()).unwrap().expect("the black square is flattened");
        let before = picture(&s);
        let after = Renderer::new().render_region(&flat, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
        // The blue alone, outside the window, and the black over the blue.
        for (x, y) in [(25.0, 25.0), (50.0, 50.0), (100.0, 100.0)] {
            let (want, got) = (pixel(&before, Point::new(x, y)), pixel(&after, Point::new(x, y)));
            for (a, b) in want.into_iter().zip(got) {
                assert!(a.abs_diff(b) <= 3, "{knockout:?}: at {x}, {y} the art shows {want:?}, flattened {got:?}");
            }
        }
    }
}

/// A layer at the top of the document with its own opacity is flattened as one object, its type too.
/// Type stays type beside a see-through object that does not reach it in a layer with a disabled opacity
/// mask, Isolate Blending or any Knockout Group setting.
#[test]
fn only_a_top_layer_that_shows_its_own_transparency_flattens_as_one_object() {
    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::{Knockout, OpacityMask};
    let _settings = settings_lock();
    for (kind, kept) in [("opacity", false), ("disabled mask", true), ("isolated", true), ("knockout", true), ("knockout off", true)] {
        let mut s = session();
        let window = rect(&mut s, 0.0, 0.0, 200.0, 200.0, "#ffffff");
        let half = rect(&mut s, 120.0, 20.0, 50.0, 50.0, "#ff0000");
        run(&mut s, "transparency.set", json!({"ids": [half], "opacity": 50}));
        run(&mut s, "text.create", json!({"x": 10, "y": 150, "text": "Hi", "size": 24}));
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let window = std::sync::Arc::unwrap_or_clone(doc.remove(NodeId(window)).unwrap());
        // The object blends, so Isolate Blending acts on it. An empty sublayer and one that holds only a
        // ruler guide join no object to another.
        doc.node_mut(NodeId(half)).unwrap().blend = BlendMode::Multiply;
        let empty = Node::layer(doc.alloc_id(), "Empty", vectorcraft_doc::LayerColor::Preset(1));
        let guide = Node::new(doc.alloc_id(), NodeKind::RulerGuide { vertical: true, pos: 5.0, angle: 0.0, artboard: None });
        let mut guides = Node::layer(doc.alloc_id(), "Guides", vectorcraft_doc::LayerColor::Preset(2));
        guides.children_mut().unwrap().push(std::sync::Arc::new(guide));
        let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
        layer.children_mut().unwrap().extend([empty, guides].map(std::sync::Arc::new));
        match kind {
            "disabled mask" => {
                let mut mask = OpacityMask::new(window, true);
                mask.disabled = true;
                layer.extras_mut().mask = Some(Box::new(mask));
            }
            "knockout off" => layer.knockout = Knockout::Off,
            "knockout" => layer.knockout = Knockout::On,
            "isolated" => layer.isolate = true,
            _ => layer.opacity = 0.5,
        }
        let flat = crate::cmd::flatten::flatten_document(doc, &Default::default()).unwrap().unwrap();
        assert!(!flat.layers.iter().any(|l| l.shows_transparency()), "{kind}: the object is flattened");
        assert_eq!(flat.any_node(|n| matches!(n.kind, NodeKind::Text(_))), kept, "{kind}");
    }
}

/// Type stays type beside see-through art in a clipping layer with Isolate Blending when only a guide
/// blends or only a hidden fill has a pattern. With a pattern fill that shows, the layer is flattened
/// as one object.
#[test]
fn a_guide_or_a_hidden_fill_leaves_type_in_an_isolated_clipping_layer() {
    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::Appearance;
    let _settings = settings_lock();
    for (kind, kept) in [("guide", true), ("hidden pattern", true), ("pattern", false)] {
        let mut s = session();
        let window = rect(&mut s, 0.0, 0.0, 200.0, 200.0, "#ffffff");
        let half = rect(&mut s, 120.0, 20.0, 50.0, 50.0, "#ff0000");
        let other = rect(&mut s, 20.0, 20.0, 30.0, 30.0, "#00ff00");
        run(&mut s, "transparency.set", json!({"ids": [half], "opacity": 50}));
        run(&mut s, "text.create", json!({"x": 10, "y": 150, "text": "Hi", "size": 24}));
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let clip = doc.node_mut(NodeId(window)).unwrap();
        clip.appearance = Appearance::default().into();
        clip.set_clipping_path(true);
        let other = doc.node_mut(NodeId(other)).unwrap();
        if kind == "guide" {
            other.blend = BlendMode::Multiply;
            let NodeKind::Path { guide, .. } = &mut other.kind else { panic!("a path") };
            *guide = true;
        } else {
            let mut look = Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }, Paint::None, 0.0);
            look.fill_mut().unwrap().visible = kind == "pattern";
            other.appearance = look.into();
        }
        let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
        layer.set_clips(true);
        layer.isolate = true;
        let flat = crate::cmd::flatten::flatten_document(doc, &Default::default()).unwrap().expect("the red square is flattened");
        assert_eq!(flat.any_node(|n| matches!(n.kind, NodeKind::Text(_))), kept, "{kind}");
    }
}

/// A hidden layer, a template layer or a layer at 0% opacity over opaque art leaves nothing to flatten,
/// the last also when an object in it is see-through or the layer has a fill of its own.
#[test]
fn the_opacity_of_a_layer_that_does_not_draw_flattens_nothing() {
    let _settings = settings_lock();
    let cases = [
        ("shown", true),
        ("hidden", false),
        ("template", false),
        ("clear", false),
        ("clear with see-through art", false),
        ("clear with a fill", false),
    ];
    for (kind, flattens) in cases {
        let mut s = session();
        rect(&mut s, 10.0, 10.0, 180.0, 180.0, "#0080ff");
        let red = rect(&mut s, 40.0, 40.0, 80.0, 80.0, "#ff0000");
        let layer = move_to_layer_above(&mut s, &[red]);
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        if kind == "clear with see-through art" {
            doc.node_mut(NodeId(red)).unwrap().opacity = 0.5;
        }
        let above = doc.node_mut(layer).unwrap();
        if kind == "clear with a fill" {
            above.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb8(255, 221, 0)), Paint::None, 0.0).into();
        }
        above.opacity = if kind.starts_with("clear") { 0.0 } else { 0.5 };
        above.visible = kind != "hidden";
        let NodeKind::Layer { template, .. } = &mut above.kind else { panic!("a layer") };
        *template = kind == "template";
        let flat = crate::cmd::flatten::flatten_document(doc, &Default::default()).unwrap();
        assert_eq!(flat.is_some(), flattens, "{kind}");
    }
}

/// The ids that `flattener.preview` with `options` reports for `highlight`, one for each object it counts.
fn previewed(s: &mut Session, highlight: &str, options: Value) -> Vec<u64> {
    let mut p = options;
    p["highlight"] = json!(highlight);
    let v = run(s, "flattener.preview", p);
    let ids: Vec<u64> = v["regions"].as_array().unwrap().iter().map(|r| r["id"].as_u64().unwrap()).collect();
    assert_eq!(v["counts"][highlight], ids.len(), "{highlight}");
    ids
}

/// The Flattener Preview counts the overlapping objects of an isolated top layer in which one blends as
/// one object, with the art below that they reach, as a flattened document shows them. Objects of
/// that layer apart from them keep their own ids.
#[test]
fn a_preview_counts_the_overlapping_art_of_an_isolated_layer_as_one_object() {
    let _settings = settings_lock();
    let mut s = session();
    let green = rect(&mut s, 10.0, 10.0, 40.0, 40.0, "#20a040");
    let blue = rect(&mut s, 40.0, 10.0, 60.0, 40.0, "#0080ff");
    let red = rect(&mut s, 80.0, 10.0, 40.0, 40.0, "#ff0000");
    let yellow = rect(&mut s, 10.0, 120.0, 80.0, 60.0, "#ffdd00");
    let text = run(&mut s, "text.create", json!({"x": 20, "y": 160, "text": "Hi", "size": 24}))["id"].as_u64().unwrap();
    let layer = move_to_layer_above(&mut s, &[blue, red, yellow, text]);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(NodeId(red)).unwrap().blend = vectorcraft_color::BlendMode::Multiply;
    assert_eq!(previewed(&mut s, "allAffected", json!({})), [blue, red], "without Isolate Blending");
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(layer).unwrap().isolate = true;
    assert_eq!(previewed(&mut s, "transparentObjects", json!({})), [layer.0]);
    assert_eq!(previewed(&mut s, "allAffected", json!({})), [green, layer.0]);
    let bounds = run(&mut s, "flattener.preview", json!({"highlight": "transparentObjects"}))["regions"][0]["bounds"].clone();
    assert_eq!(bounds, json!({"x": 40.0, "y": 10.0, "width": 80.0, "height": 40.0}));
    // Type that is outlined without being flattened is reported itself, also where it lies over another object.
    assert_eq!(previewed(&mut s, "allAffected", json!({"textToOutlines": true})), [green, layer.0, text]);
    assert_eq!(previewed(&mut s, "outlinedText", json!({"textToOutlines": true})), [text]);
    let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &Default::default()).unwrap().unwrap();
    let kept = [green, blue, red, yellow, text].map(|id| flat.node(NodeId(id)).is_some());
    assert_eq!(kept, [false, false, false, true, true], "what a flattened document keeps");
}

/// An open path's Multiply fill activates Isolate Blending only while the fill draws.
#[test]
fn a_preview_groups_an_isolated_layer_without_the_fills_that_open_paths_hide() {
    use vectorcraft_color::BlendMode;
    let _settings = settings_lock();
    let mut s = session();
    let red = rect(&mut s, 10.0, 10.0, 70.0, 70.0, "#ff0000");
    let open = run(&mut s, "path.create", json!({"d": "M55 20 L105 20 L105 70"}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"color": "#0080ff", "ids": [open]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [open]}));
    let green = rect(&mut s, 15.0, 15.0, 30.0, 30.0, "#20a040");
    run(&mut s, "transparency.set", json!({"ids": [green], "opacity": 50}));
    move_to_layer_above(&mut s, &[green]);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(NodeId(open)).unwrap().appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
    std::sync::Arc::make_mut(&mut doc.layers[0]).isolate = true;
    let layer = doc.layers[0].id.0;
    let affected = previewed(&mut s, "allAffected", json!({}));
    assert!(affected.contains(&layer) && !affected.contains(&red), "the fill is drawn: {affected:?}");
    run(&mut s, "document.setup", json!({"dontFillOpenPaths": true}));
    let affected = previewed(&mut s, "allAffected", json!({}));
    assert!(affected.contains(&red) && !affected.contains(&layer), "the fill is hidden: {affected:?}");
}

/// The Flattener Preview counts overlapping see-through objects of a top layer with Knockout Group on as
/// one object, and one apart from them by itself. A locked one that overlaps no other is left out.
#[test]
fn a_preview_counts_the_overlapping_art_of_a_knockout_layer_as_one_object() {
    use vectorcraft_doc::Knockout;
    let _settings = settings_lock();
    for knockout in [Knockout::Neutral, Knockout::Off, Knockout::On] {
        let mut s = session();
        let red = rect(&mut s, 10.0, 10.0, 60.0, 60.0, "#ff0000");
        let green = rect(&mut s, 40.0, 40.0, 60.0, 60.0, "#20a040");
        let apart = rect(&mut s, 140.0, 10.0, 40.0, 40.0, "#0080ff");
        let locked = rect(&mut s, 140.0, 140.0, 40.0, 40.0, "#0080ff");
        run(&mut s, "transparency.set", json!({"ids": [red, green, apart, locked], "opacity": 50}));
        let layer = move_to_layer_above(&mut s, &[red, green, apart, locked]);
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(NodeId(locked)).unwrap().locked = true;
        doc.node_mut(layer).unwrap().knockout = knockout;
        let want = if knockout == Knockout::On { vec![layer.0, apart] } else { vec![red, green, apart] };
        for highlight in ["transparentObjects", "allAffected"] {
            assert_eq!(previewed(&mut s, highlight, json!({})), want, "{knockout:?}, {highlight}");
        }
    }
}

/// The Flattener Preview counts all the art of an isolated top layer with a clipping mask as one object
/// when an object in it blends, also art that the blending object does not reach.
#[test]
fn a_preview_counts_the_art_of_an_isolated_clipping_layer_as_one_object() {
    let _settings = settings_lock();
    let mut s = session();
    let green = rect(&mut s, 150.0, 20.0, 30.0, 30.0, "#20a040");
    let window = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#ffffff");
    let blue = rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#0080ff");
    let red = rect(&mut s, 40.0, 20.0, 40.0, 40.0, "#ff0000");
    let yellow = rect(&mut s, 140.0, 30.0, 30.0, 30.0, "#ffdd00");
    let layer = move_to_layer_above(&mut s, &[window, blue, red, yellow]);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let clip = doc.node_mut(NodeId(window)).unwrap();
    clip.appearance = vectorcraft_doc::Appearance::default().into();
    clip.set_clipping_path(true);
    doc.node_mut(NodeId(red)).unwrap().blend = vectorcraft_color::BlendMode::Multiply;
    let above = doc.node_mut(layer).unwrap();
    above.set_clips(true);
    above.isolate = true;
    assert_eq!(previewed(&mut s, "transparentObjects", json!({})), [layer.0]);
    assert_eq!(previewed(&mut s, "allAffected", json!({})), [green, layer.0]);
    // The clipping path alone is nothing to flatten.
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    [blue, red, yellow].into_iter().for_each(|id| doc.node_mut(NodeId(id)).unwrap().locked = true);
    assert_eq!(previewed(&mut s, "allAffected", json!({})), [0u64; 0], "locked art");
}

/// The Flattener Preview counts the art of an isolated top layer with a clipping mask that is not on a
/// locked artboard, also when other art of the layer is on one.
#[test]
fn a_preview_counts_an_isolated_layer_that_reaches_a_locked_artboard() {
    let _settings = settings_lock();
    let mut s = session();
    let window = rect(&mut s, 10.0, 10.0, 1500.0, 100.0, "#ffffff");
    let blue = rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#0080ff");
    let red = rect(&mut s, 40.0, 20.0, 40.0, 40.0, "#ff0000");
    let yellow = rect(&mut s, 1100.0, 30.0, 30.0, 30.0, "#ffdd00");
    let layer = move_to_layer_above(&mut s, &[window, blue, red, yellow]);
    run(&mut s, "artboard.new", json!({"x": 1000, "y": 0, "width": 200, "height": 200}));
    run(&mut s, "artboard.setProps", json!({"index": 1, "locked": true}));
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let clip = doc.node_mut(NodeId(window)).unwrap();
    clip.appearance = vectorcraft_doc::Appearance::default().into();
    clip.set_clipping_path(true);
    doc.node_mut(NodeId(red)).unwrap().blend = vectorcraft_color::BlendMode::Multiply;
    let above = doc.node_mut(layer).unwrap();
    above.set_clips(true);
    above.isolate = true;
    assert_eq!(previewed(&mut s, "allAffected", json!({})), [layer.0]);
}

/// The Flattener Preview counts all the art of a top layer with a Transform effect as one object when an
/// object in it is see-through, also an opaque object apart from that one, with the art below that they
/// reach, as a flattened document shows them. Without the effect it counts the see-through object alone.
#[test]
fn a_preview_counts_the_art_of_a_layer_with_a_transform_effect_as_one_object() {
    let _settings = settings_lock();
    let mut s = session();
    let green = rect(&mut s, 130.0, 20.0, 40.0, 40.0, "#20a040");
    let red = rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#ff0000");
    let blue = rect(&mut s, 120.0, 20.0, 40.0, 40.0, "#0080ff");
    run(&mut s, "transparency.set", json!({"ids": [red], "opacity": 50}));
    let layer = move_to_layer_above(&mut s, &[red, blue]);
    assert_eq!(previewed(&mut s, "allAffected", json!({})), [red], "without the effect");
    run(&mut s, "effect.apply", json!({"ids": [layer.0], "effect": "distort.transform", "item": null, "params": {"moveH": 5}}));
    assert_eq!(previewed(&mut s, "transparentObjects", json!({})), [layer.0]);
    assert_eq!(previewed(&mut s, "allAffected", json!({})), [green, layer.0]);
    let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &Default::default()).unwrap().unwrap();
    let kept = [green, red, blue].map(|id| flat.node(NodeId(id)).is_some());
    assert_eq!(kept, [false, false, false], "what a flattened document keeps");
}

/// The bounds that the Flattener Preview gives for the art of a top layer with a Transform effect are
/// where the effect puts that art, also when the art is one object. Art of other layers keeps its own.
#[test]
fn a_preview_measures_the_art_of_a_layer_where_its_transform_effect_puts_it() {
    let _settings = settings_lock();
    // The left edges and widths of the regions, to a thousandth of a point.
    let reach = |s: &mut Session, highlight: &str| -> Vec<(u64, f64, f64)> {
        let v = run(s, "flattener.preview", json!({"highlight": highlight}));
        let round = |v: &Value| (v.as_f64().unwrap() * 1000.0).round() / 1000.0;
        let regions = v["regions"].as_array().unwrap().iter();
        regions.map(|r| (r["id"].as_u64().unwrap(), round(&r["bounds"]["x"]), round(&r["bounds"]["width"]))).collect()
    };
    let mut s = session();
    let green = rect(&mut s, 130.0, 20.0, 40.0, 40.0, "#20a040");
    let red = rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#ff0000");
    let blue = rect(&mut s, 80.0, 20.0, 40.0, 40.0, "#0080ff");
    run(&mut s, "transparency.set", json!({"ids": [red], "opacity": 50}));
    let layer = move_to_layer_above(&mut s, &[red, blue]);
    run(&mut s, "effect.apply", json!({"ids": [layer.0], "effect": "distort.transform", "item": null, "params": {"moveH": 30}}));
    assert_eq!(reach(&mut s, "transparentObjects"), [(layer.0, 50.0, 100.0)]);
    assert_eq!(reach(&mut s, "allAffected"), [(green, 130.0, 40.0), (layer.0, 50.0, 100.0)]);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(NodeId(blue)).unwrap().visible = false;
    assert_eq!(reach(&mut s, "allAffected"), [(red, 50.0, 40.0)], "one object");
}

/// The Flattener Preview lists a pattern of a layer's own fill with the id of the layer, and that of the
/// only object in the layer with the id of the object, which is the object that is flattened.
#[test]
fn a_preview_lists_the_pattern_of_a_layer_with_one_object_as_the_layers() {
    use vectorcraft_doc::{Appearance, Knockout, PatternDef};
    let _settings = settings_lock();
    let mut s = session();
    let square = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    let tile = rect(&mut s, 0.0, 0.0, 10.0, 10.0, "#0080ff");
    run(&mut s, "transparency.set", json!({"ids": [square], "opacity": 50}));
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let tile = doc.remove(NodeId(tile)).unwrap();
    doc.patterns.push(PatternDef::new("Tile", vec![tile]));
    let look = Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }, Paint::None, 0.0);
    doc.node_mut(NodeId(square)).unwrap().appearance = look.clone().into();
    let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
    layer.knockout = Knockout::On;
    layer.appearance = look.into();
    let layer = layer.id.0;
    assert_eq!(previewed(&mut s, "expandedPatterns", json!({})), [layer, square]);
    assert_eq!(previewed(&mut s, "transparentObjects", json!({})), [square]);
    assert_eq!(previewed(&mut s, "allAffected", json!({})), [square]);
}

/// The Flattener Preview identifies the only transparent object in a transformed layer by its own ID
/// when a guide path lies above or below it.
#[test]
fn a_preview_identifies_the_only_object_in_a_transformed_layer_with_a_guide() {
    let _settings = settings_lock();
    for guide_above in [false, true] {
        let mut s = session();
        let square = rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#ff0000");
        let guide_path = rect(&mut s, 80.0, 20.0, 40.0, 30.0, "#0080ff");
        run(&mut s, "transparency.set", json!({"ids": [square], "opacity": 50}));
        let order = if guide_above { [square, guide_path] } else { [guide_path, square] };
        let layer = move_to_layer_above(&mut s, &order);
        run(&mut s, "effect.apply", json!({"ids": [layer.0], "effect": "distort.transform", "item": null, "params": {"moveH": 30}}));
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Path { guide, .. } = &mut doc.node_mut(NodeId(guide_path)).unwrap().kind else { panic!("a path") };
        *guide = true;
        assert_eq!(previewed(&mut s, "transparentObjects", json!({})), [square], "guide above: {guide_above}");
    }
}

/// The Flattener Preview gives the id of a sublayer with a fill and a random effect of its own that stands
/// apart in an isolated top layer.
#[test]
fn a_preview_names_a_sublayer_with_a_random_effect_in_an_isolated_layer() {
    use vectorcraft_doc::{Appearance, Effect, LayerColor};
    let _settings = settings_lock();
    let mut s = session();
    let blue = rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#0080ff");
    let red = rect(&mut s, 40.0, 20.0, 40.0, 40.0, "#ff0000");
    let green = rect(&mut s, 120.0, 130.0, 40.0, 40.0, "#20a040");
    run(&mut s, "transparency.set", json!({"ids": [green], "opacity": 50}));
    let layer = move_to_layer_above(&mut s, &[blue, red]);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut sublayer = Node::layer(doc.alloc_id(), "Inner", LayerColor::Preset(2));
    let mut look = Appearance::basic(Paint::solid(Color::rgb8(255, 221, 0)), Paint::None, 0.0);
    look.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5, "random": true}), visible: true });
    sublayer.appearance = look.into();
    *sublayer.children_mut().unwrap() = vec![doc.remove(NodeId(green)).unwrap()];
    let inner = sublayer.id;
    doc.node_mut(NodeId(red)).unwrap().blend = vectorcraft_color::BlendMode::Multiply;
    let above = doc.node_mut(layer).unwrap();
    above.children_mut().unwrap().push(std::sync::Arc::new(sublayer));
    above.isolate = true;
    assert_eq!(previewed(&mut s, "transparentObjects", json!({})), [layer.0, inner.0]);
}

/// The Flattener Preview counts the type that clips an isolated top layer with a symbol instance when
/// the type is outlined, and overprints of the layer's own fill that are discarded, as one object with
/// the layer.
#[test]
fn a_preview_counts_what_the_options_change_on_an_isolated_layer_itself() {
    use vectorcraft_doc::{Appearance, Symbol};
    let _settings = settings_lock();
    for clips in [true, false] {
        let mut s = session();
        let red = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        let blue = rect(&mut s, 60.0, 20.0, 60.0, 60.0, "#0080ff");
        let text = run(&mut s, "text.create", json!({"x": 20, "y": 60, "text": "Hi", "size": 24}))["id"].as_u64().unwrap();
        let layer = move_to_layer_above(&mut s, &[text, red, blue]);
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut art = doc.node(NodeId(red)).unwrap().clone();
        art.id = doc.alloc_id();
        doc.symbols.push(Symbol { name: "Square".into(), art: std::sync::Arc::new(art), dynamic: false });
        *doc.node_mut(NodeId(red)).unwrap() = Node::new(NodeId(red), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Default::default() });
        doc.node_mut(NodeId(text)).unwrap().set_clipping_path(clips);
        let above = doc.node_mut(layer).unwrap();
        above.isolate = true;
        above.set_clips(clips);
        if !clips {
            let mut fill = Appearance::basic(Paint::solid(Color::rgb8(255, 221, 0)), Paint::None, 0.0);
            *fill.items[0].overprint_mut() = true;
            above.appearance = fill.into();
        }
        let options = if clips { json!({"textToOutlines": true}) } else { json!({"overprints": "discard"}) };
        assert_eq!(previewed(&mut s, "allAffected", options.clone()), [layer.0], "clips {clips}");
        let outlined = if clips { vec![text] } else { vec![] };
        assert_eq!(previewed(&mut s, "outlinedText", options), outlined, "clips {clips}");
    }
}

/// Discarding the overprint of a layer's own fill affects the layer even when it has only one child.
#[test]
fn a_preview_counts_an_isolated_layer_with_one_child_when_its_own_overprint_is_discarded() {
    use vectorcraft_doc::{Appearance, Symbol};
    let _settings = settings_lock();
    let mut s = session();
    let square = NodeId(rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000"));
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut art = doc.node(square).unwrap().clone();
    art.id = doc.alloc_id();
    doc.symbols.push(Symbol { name: "Square".into(), art: std::sync::Arc::new(art), dynamic: false });
    *doc.node_mut(square).unwrap() = Node::new(square, NodeKind::SymbolInstance { symbol: "Square".into(), xf: Default::default() });
    let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
    layer.isolate = true;
    let mut fill = Appearance::basic(Paint::solid(Color::rgb8(255, 221, 0)), Paint::None, 0.0);
    *fill.items[0].overprint_mut() = true;
    layer.appearance = fill.into();
    let layer = layer.id.0;
    assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), [layer]);
}

/// The Flattener Preview counts nothing in a top layer whose fill paints without an overprint, when only
/// a hidden stroke of the layer has one.
#[test]
fn a_preview_counts_nothing_in_a_layer_with_an_overprint_on_a_hidden_stroke() {
    use vectorcraft_doc::Appearance;
    let _settings = settings_lock();
    let mut s = session();
    rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut look = Appearance::basic(Paint::solid(Color::rgb8(255, 221, 0)), Paint::solid(Color::BLACK), 4.0);
    let stroke = look.stroke_mut().unwrap();
    (stroke.overprint, stroke.visible) = (true, false);
    std::sync::Arc::make_mut(&mut doc.layers[0]).appearance = look.into();
    assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), [0u64; 0]);
}

/// The Flattener Preview does not count a guide path in a top layer whose own fill loses its overprint,
/// and counts a painted square beside the guide once.
#[test]
fn a_preview_counts_only_the_painted_set_in_a_layer_that_loses_its_own_overprint() {
    use vectorcraft_doc::Appearance;
    let _settings = settings_lock();
    let mut s = session();
    let guide_path = NodeId(rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000"));
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Path { guide, .. } = &mut doc.node_mut(guide_path).unwrap().kind else { panic!("a path") };
    *guide = true;
    let mut fill = Appearance::basic(Paint::solid(Color::rgb8(255, 221, 0)), Paint::None, 0.0);
    *fill.items[0].overprint_mut() = true;
    let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
    layer.appearance = fill.into();
    let layer = layer.id.0;
    let options = json!({"overprints": "discard"});
    assert_eq!(previewed(&mut s, "allAffected", options.clone()), [0u64; 0]);

    let square = NodeId(rect(&mut s, 120.0, 20.0, 60.0, 60.0, "#0080ff"));
    assert_eq!(previewed(&mut s, "allAffected", options.clone()), [layer]);

    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.remove(guide_path).unwrap();
    let mut clip = std::sync::Arc::unwrap_or_clone(doc.remove(square).unwrap());
    clip.appearance = Appearance::default().into();
    clip.visible = false;
    clip.set_clipping_path(true);
    let mut group = Node::group(doc.alloc_id(), vec![std::sync::Arc::new(clip)]);
    group.set_clips(true);
    doc.node_mut(NodeId(layer)).unwrap().children_mut().unwrap().push(std::sync::Arc::new(group));
    assert_eq!(previewed(&mut s, "allAffected", options), [layer]);
}

/// The Flattener Preview counts a layer whose own fill loses its overprint and paints a blend step between hidden keys or guides.
#[test]
fn a_preview_counts_a_layer_with_only_a_blend_between_hidden_or_guide_keys_when_its_own_overprint_is_discarded() {
    use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec};
    let _settings = settings_lock();
    for guide_keys in [false, true] {
        let mut s = session();
        let keys = [20.0, 120.0].map(|x| NodeId(rect(&mut s, x, 20.0, 60.0, 60.0, "#ff0000")));
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let children = keys
            .into_iter()
            .map(|id| {
                let mut key = std::sync::Arc::unwrap_or_clone(doc.remove(id).unwrap());
                key.visible = guide_keys;
                let NodeKind::Path { guide, .. } = &mut key.kind else { panic!("expected a path") };
                *guide = guide_keys;
                std::sync::Arc::new(key)
            })
            .collect();
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children, spec });
        let mut fill = Appearance::basic(Paint::solid(Color::rgb8(255, 221, 0)), Paint::None, 0.0);
        *fill.items[0].overprint_mut() = true;
        let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
        layer.children_mut().unwrap().push(std::sync::Arc::new(blend));
        layer.appearance = fill.into();
        let layer = layer.id.0;
        assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), [layer], "guide keys: {guide_keys}");
    }
}

/// The Flattener Preview counts the art of a top layer without other settings when the overprint of the
/// layer's own fill is discarded, once for each set of objects apart from the others, where a flattened
/// document loses that overprint. A hidden fill of the layer paints nothing, so its overprint stays.
#[test]
fn a_preview_counts_a_plain_layer_that_loses_the_overprint_of_its_own_fill() {
    use vectorcraft_doc::Appearance;
    let _settings = settings_lock();
    for (kind, changes) in [("overprint", true), ("hidden overprint", false), ("no overprint", false)] {
        let mut s = session();
        rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        rect(&mut s, 120.0, 20.0, 60.0, 60.0, "#0080ff");
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut fill = Appearance::basic(Paint::solid(Color::rgb8(255, 221, 0)), Paint::None, 0.0);
        *fill.items[0].overprint_mut() = kind != "no overprint";
        fill.fill_mut().unwrap().visible = kind != "hidden overprint";
        let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
        layer.appearance = fill.into();
        let layer = layer.id.0;
        let want = if changes { vec![layer, layer] } else { vec![] };
        assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), want, "{kind}");
        assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "preserve"})), [0u64; 0], "{kind}, preserved");
        let options = crate::cmd::flatten::FlattenOptions { preserve_overprints: false, ..Default::default() };
        let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &options).unwrap();
        assert_eq!(flat.is_some(), changes, "{kind}: what a flattened document changes");
        if let Some(flat) = flat {
            assert!(!flat.any_node(|n| n.appearance.items.iter().any(AppearanceItem::overprint)), "{kind}: the overprint is dropped");
        }
    }
}

/// A layer's own fill paints its clipping path even when the layer holds no other objects.
#[test]
fn a_preview_counts_a_layer_with_only_a_clipping_path_when_its_own_overprint_is_discarded() {
    use vectorcraft_doc::Appearance;
    let _settings = settings_lock();
    let mut s = session();
    let window = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ffffff");
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let clip = doc.node_mut(NodeId(window)).unwrap();
    clip.appearance = Appearance::default().into();
    clip.set_clipping_path(true);
    let mut fill = Appearance::basic(Paint::solid(Color::rgb8(255, 221, 0)), Paint::None, 0.0);
    *fill.items[0].overprint_mut() = true;
    let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
    layer.set_clips(true);
    layer.appearance = fill.into();
    let layer = layer.id.0;
    assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), [layer]);
    assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "preserve"})), [0u64; 0]);
    let options = crate::cmd::flatten::FlattenOptions { preserve_overprints: false, ..Default::default() };
    let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &options).unwrap().unwrap();
    assert!(!flat.any_node(|n| n.appearance.items.iter().any(AppearanceItem::overprint)));

    let apart = rect(&mut s, 120.0, 20.0, 60.0, 60.0, "#ffffff");
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(NodeId(window)).unwrap().set_clipping_path(false);
    let children = vec![doc.remove(NodeId(window)).unwrap(), doc.remove(NodeId(apart)).unwrap()];
    let mut clip = Node::group(doc.alloc_id(), children);
    clip.extras_mut().clip_intersect = true;
    clip.set_clipping_path(true);
    doc.node_mut(NodeId(layer)).unwrap().children_mut().unwrap().push(std::sync::Arc::new(clip));
    assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), [0u64; 0]);
}

/// The Flattener Preview counts a see-through path without paint in a top layer with Knockout Group on by
/// itself, as in a layer without it.
#[test]
fn a_preview_counts_an_unpainted_see_through_path_in_a_knockout_layer() {
    use vectorcraft_doc::Knockout;
    let _settings = settings_lock();
    for knockout in [Knockout::Neutral, Knockout::On] {
        let mut s = session();
        let empty = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        run(&mut s, "paint.setFill", json!({"none": true, "ids": [empty]}));
        run(&mut s, "transparency.set", json!({"ids": [empty], "opacity": 50}));
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        std::sync::Arc::make_mut(&mut doc.layers[0]).knockout = knockout;
        assert_eq!(previewed(&mut s, "transparentObjects", json!({})), [empty], "{knockout:?}");
    }
}

/// The Flattener Preview does not count an open path of a top layer with Knockout Group on as transparent
/// when only a fill that Don't Fill Open Paths hides is see-through, also beside a see-through path without
/// paint. With the fill drawn, the two are flattened together.
#[test]
fn a_preview_leaves_out_an_open_path_with_a_hidden_see_through_fill_in_a_knockout_layer() {
    use vectorcraft_doc::Knockout;
    let _settings = settings_lock();
    let mut s = session();
    let empty = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    run(&mut s, "paint.setFill", json!({"none": true, "ids": [empty]}));
    run(&mut s, "transparency.set", json!({"ids": [empty], "opacity": 50}));
    let open = run(&mut s, "path.create", json!({"d": "M20 20 L80 20 L80 80"}))["id"].as_u64().unwrap();
    run(&mut s, "paint.setFill", json!({"color": "#0080ff", "ids": [open]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [open]}));
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(NodeId(open)).unwrap().appearance.fill_mut().unwrap().opacity = 0.5;
    std::sync::Arc::make_mut(&mut doc.layers[0]).knockout = Knockout::On;
    let layer = doc.layers[0].id;
    assert_eq!(previewed(&mut s, "transparentObjects", json!({})), [layer.0], "the fill is drawn");
    run(&mut s, "document.setup", json!({"dontFillOpenPaths": true}));
    assert_eq!(previewed(&mut s, "transparentObjects", json!({})), [empty], "the fill is hidden");
}

/// The Flattener Preview counts an instance of a symbol that holds a see-through path without paint in a
/// top layer with Knockout Group on, as in a layer without it.
#[test]
fn a_preview_counts_a_symbol_of_an_unpainted_see_through_path_in_a_knockout_layer() {
    use vectorcraft_doc::{Knockout, Symbol};
    let _settings = settings_lock();
    for knockout in [Knockout::Neutral, Knockout::On] {
        let mut s = session();
        let square = NodeId(rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000"));
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut art = doc.node(square).unwrap().clone();
        art.id = doc.alloc_id();
        art.appearance = vectorcraft_doc::Appearance::default().into();
        art.opacity = 0.5;
        doc.symbols.push(Symbol { name: "Clear".into(), art: std::sync::Arc::new(art), dynamic: false });
        *doc.node_mut(square).unwrap() = Node::new(square, NodeKind::SymbolInstance { symbol: "Clear".into(), xf: Default::default() });
        std::sync::Arc::make_mut(&mut doc.layers[0]).knockout = knockout;
        let preview = run(&mut s, "flattener.preview", json!({}));
        assert_eq!(preview["counts"]["transparentObjects"].as_u64(), Some(1), "{knockout:?}");
    }
}

/// The Flattener Preview counts nothing for a top layer whose settings do not change its opaque art, and
/// nothing for a layer at 0% opacity with a see-through object over other art.
#[test]
fn a_preview_counts_nothing_where_the_settings_of_a_layer_flatten_nothing() {
    use vectorcraft_doc::Knockout;
    let _settings = settings_lock();
    for kind in ["isolated", "knockout", "clear"] {
        let mut s = session();
        rect(&mut s, 10.0, 10.0, 180.0, 180.0, "#0080ff");
        let red = rect(&mut s, 40.0, 40.0, 60.0, 60.0, "#ff0000");
        let green = rect(&mut s, 80.0, 80.0, 60.0, 60.0, "#20a040");
        let layer = move_to_layer_above(&mut s, &[red, green]);
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        if kind == "clear" {
            doc.node_mut(NodeId(green)).unwrap().opacity = 0.5;
        }
        let above = doc.node_mut(layer).unwrap();
        match kind {
            "isolated" => above.isolate = true,
            "knockout" => above.knockout = Knockout::On,
            _ => above.opacity = 0.0,
        }
        for highlight in ["transparentObjects", "allAffected"] {
            assert_eq!(previewed(&mut s, highlight, json!({})), [0u64; 0], "{kind}, {highlight}");
        }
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
