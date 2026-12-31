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

/// On a knockout page, the art of a top layer at 0% opacity removes the art below it. A flattening for a
/// file without transparency draws that hole as the canvas does.
#[test]
fn a_clear_layer_on_a_knockout_page_removes_the_art_below_it() {
    let _settings = settings_lock();
    let mut s = session();
    rect(&mut s, 10.0, 10.0, 180.0, 180.0, "#0000ff");
    let red = rect(&mut s, 40.0, 40.0, 80.0, 80.0, "#ff0000");
    let layer = move_to_layer_above(&mut s, &[red]);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(layer).unwrap().opacity = 0.0;
    doc.page_knockout = true;
    let options = crate::cmd::FlattenOptions { no_transparency: Some(Default::default()), ..Default::default() };
    let flat = crate::cmd::flatten::flatten_document(doc, &options).unwrap().unwrap();
    let flat = Renderer::new().render_region(&flat, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
    for (what, shown) in [("canvas", picture(&s)), ("file", flat)] {
        for (x, y, want) in [(80.5, 80.5, [255u8; 3]), (20.5, 20.5, [0, 0, 255])] {
            let color = pixel(&shown, Point::new(x, y));
            for (got, want) in color.into_iter().zip(want) {
                assert!(got.abs_diff(want) <= 2, "{what}, at {x}, {y}: {color:?}");
            }
        }
    }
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
    let mut s = session();
    let green = rect(&mut s, 130.0, 20.0, 40.0, 40.0, "#20a040");
    let red = rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#ff0000");
    let blue = rect(&mut s, 80.0, 20.0, 40.0, 40.0, "#0080ff");
    run(&mut s, "transparency.set", json!({"ids": [red], "opacity": 50}));
    let layer = move_to_layer_above(&mut s, &[red, blue]);
    run(&mut s, "effect.apply", json!({"ids": [layer.0], "effect": "distort.transform", "item": null, "params": {"moveH": 30}}));
    assert_eq!(preview_boxes(&mut s, "transparentObjects"), [(layer.0, 50.0, 100.0)]);
    assert_eq!(preview_boxes(&mut s, "allAffected"), [(green, 130.0, 40.0), (layer.0, 50.0, 100.0)]);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(NodeId(blue)).unwrap().visible = false;
    assert_eq!(preview_boxes(&mut s, "allAffected"), [(red, 50.0, 40.0)], "one object");
}

/// The ids, left edges and widths of the regions that `flattener.preview` gives for `highlight`, to a
/// thousandth of a point.
fn preview_boxes(s: &mut Session, highlight: &str) -> Vec<(u64, f64, f64)> {
    let v = run(s, "flattener.preview", json!({"highlight": highlight}));
    let round = |v: &Value| (v.as_f64().unwrap() * 1000.0).round() / 1000.0;
    let regions = v["regions"].as_array().unwrap().iter();
    regions.map(|r| (r["id"].as_u64().unwrap(), round(&r["bounds"]["x"]), round(&r["bounds"]["width"]))).collect()
}

/// The Flattener Preview counts the art of a top layer with a wide stroke of its own when a see-through
/// object above meets only that stroke, as a flattened document shows it. Objects that overlap count as one
/// with the id of the layer. An object of the layer apart from them does not count.
#[test]
fn a_preview_counts_the_art_of_a_layer_whose_own_stroke_lies_under_see_through_art() {
    use vectorcraft_doc::Appearance;
    let _settings = settings_lock();
    for two in [false, true] {
        let mut s = session();
        let square = rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#0080ff");
        if two {
            rect(&mut s, 30.0, 30.0, 30.0, 40.0, "#20a040");
        }
        let apart = rect(&mut s, 20.0, 140.0, 20.0, 20.0, "#ffdd00");
        let half = rect(&mut s, 68.0, 20.0, 40.0, 40.0, "#ff0000");
        run(&mut s, "transparency.set", json!({"ids": [half], "opacity": 50}));
        move_to_layer_above(&mut s, &[half]);
        assert_eq!(previewed(&mut s, "allAffected", json!({})), [half], "two {two}: without the stroke");
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
        layer.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 30.0).into();
        let below = if two { layer.id.0 } else { square };
        assert_eq!(previewed(&mut s, "allAffected", json!({})), [below, half], "two {two}");
        assert_eq!(previewed(&mut s, "transparentObjects", json!({})), [half], "two {two}");
        let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &Default::default()).unwrap().unwrap();
        let kept = [square, apart, half].map(|id| flat.node(NodeId(id)).is_some());
        assert_eq!(kept, [false, true, false], "two {two}: what a flattened document keeps");
    }
}

/// The Flattener Preview counts a top layer that holds only a clipping path and has a fill of its own when a
/// see-through object above reaches the area it fills. Without the fill it leaves the layer out.
#[test]
fn a_preview_counts_a_filled_layer_with_only_a_clipping_path_under_see_through_art() {
    use vectorcraft_doc::Appearance;
    let _settings = settings_lock();
    let mut s = session();
    let window = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ffffff");
    let half = rect(&mut s, 50.0, 30.0, 60.0, 30.0, "#ff0000");
    run(&mut s, "transparency.set", json!({"ids": [half], "opacity": 50}));
    move_to_layer_above(&mut s, &[half]);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let clip = doc.node_mut(NodeId(window)).unwrap();
    clip.appearance = Appearance::default().into();
    clip.set_clipping_path(true);
    let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
    layer.set_clips(true);
    let layer = layer.id;
    assert_eq!(previewed(&mut s, "allAffected", json!({})), [half], "without the fill");
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(layer).unwrap().appearance = Appearance::basic(Paint::solid(Color::rgb8(255, 221, 0)), Paint::None, 0.0).into();
    assert_eq!(previewed(&mut s, "allAffected", json!({})), [layer.0, half]);
}

/// The bounds that the Flattener Preview gives take in the live effects of an object: a Transform effect
/// moves them and a Drop Shadow effect makes them wider.
#[test]
fn a_preview_measures_an_object_with_its_live_effects() {
    let _settings = settings_lock();
    let mut s = session();
    let square = rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#ff0000");
    run(&mut s, "transparency.set", json!({"ids": [square], "opacity": 50}));
    assert_eq!(preview_boxes(&mut s, "transparentObjects"), [(square, 20.0, 40.0)]);
    run(&mut s, "effect.apply", json!({"ids": [square], "effect": "distort.transform", "params": {"moveH": 30}}));
    assert_eq!(preview_boxes(&mut s, "transparentObjects"), [(square, 50.0, 40.0)], "moved");

    let mut s = session();
    let square = rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#ff0000");
    run(&mut s, "effect.apply", json!({"ids": [square], "effect": "stylize.dropShadow", "params": {"x": 20.0, "y": 0.0}}));
    let shown = preview_boxes(&mut s, "transparentObjects");
    assert_eq!(shown.len(), 1);
    let (id, left, width) = shown[0];
    assert_eq!(id, square);
    assert!(left <= 20.0 && left + width >= 80.0, "the shadow from 40 to 80 is outside {left} and {width}");
}

/// The bounds of the stroked objects in a see-through group are where a Transform effect of the group puts
/// each of them.
#[test]
fn a_preview_measures_the_objects_of_a_group_where_its_transform_effect_puts_them() {
    use vectorcraft_doc::Effect;
    let _settings = settings_lock();
    let mut s = session();
    let ids = [20.0, 90.0].map(|x| rect(&mut s, x, 20.0, 40.0, 40.0, "#ff0000"));
    run(&mut s, "paint.setStroke", json!({"color": "#000000", "ids": ids}));
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let members = ids.map(|id| doc.remove(NodeId(id)).unwrap());
    let mut group = Node::group(doc.alloc_id(), members.to_vec());
    group.opacity = 0.5;
    let id = group.id;
    std::sync::Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(std::sync::Arc::new(group));
    let before = preview_boxes(&mut s, "outlinedStrokes");
    assert_eq!(before.iter().map(|b| b.0).collect::<Vec<_>>(), ids);

    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let moved = Effect { id: "distort.transform".into(), params: json!({"moveH": 30}), visible: true };
    doc.node_mut(id).unwrap().appearance.effects.push(moved);
    let after = preview_boxes(&mut s, "outlinedStrokes");
    assert_eq!(after, before.iter().map(|&(id, left, width)| (id, left + 30.0, width)).collect::<Vec<_>>());
}

/// The bounds that the Flattener Preview gives for a see-through group or layer, and for the art of an
/// isolated layer, leave out a path made into a guide that reaches past the art.
#[test]
fn a_preview_measures_art_without_the_guides_in_it() {
    let _settings = settings_lock();
    for kind in ["group", "layer", "isolated layer"] {
        let mut s = session();
        let square = rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#ff0000");
        let guide_path = rect(&mut s, 40.0, 20.0, 60.0, 30.0, "#0080ff");
        let layer = move_to_layer_above(&mut s, &[square, guide_path]);
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Path { guide, .. } = &mut doc.node_mut(NodeId(guide_path)).unwrap().kind else { panic!("a path") };
        *guide = true;
        let counted = match kind {
            "group" => {
                let group = doc.alloc_id();
                let members = doc.node_mut(layer).unwrap().children_mut().unwrap();
                let mut held = Node::group(group, std::mem::take(members));
                held.opacity = 0.5;
                members.push(std::sync::Arc::new(held));
                group.0
            }
            "layer" => {
                doc.node_mut(layer).unwrap().opacity = 0.5;
                layer.0
            }
            _ => {
                doc.node_mut(NodeId(square)).unwrap().blend = vectorcraft_color::BlendMode::Multiply;
                doc.node_mut(layer).unwrap().isolate = true;
                square
            }
        };
        assert_eq!(preview_boxes(&mut s, "transparentObjects"), [(counted, 20.0, 40.0)], "{kind}");
    }
}

/// Flattening for a file without transparency leaves out the art of a top layer at 0% opacity, with a fill
/// of the layer or without, and keeps the type below it as type. The hidden object and the ruler guide of the
/// layer stay.
#[test]
fn a_layer_at_no_opacity_leaves_the_type_below_it_in_a_file_without_transparency() {
    let _settings = settings_lock();
    for filled in [false, true] {
        let mut s = session();
        let text = run(&mut s, "text.create", json!({"x": 20, "y": 80, "text": "Hi", "size": 48}))["id"].as_u64().unwrap();
        let red = rect(&mut s, 10.0, 30.0, 100.0, 80.0, "#ff0000");
        let hidden = rect(&mut s, 10.0, 30.0, 50.0, 80.0, "#20a040");
        let layer = move_to_layer_above(&mut s, &[red, hidden]);
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let guide = NodeKind::RulerGuide { vertical: true, pos: 5.0, angle: 0.0, artboard: None };
        let guide = Node::new(doc.alloc_id(), guide);
        doc.node_mut(NodeId(hidden)).unwrap().visible = false;
        let kept = [NodeId(hidden), guide.id];
        let above = doc.node_mut(layer).unwrap();
        above.children_mut().unwrap().push(std::sync::Arc::new(guide));
        above.opacity = 0.0;
        if filled {
            above.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb8(255, 221, 0)), Paint::None, 0.0).into();
        }
        let options = crate::cmd::FlattenOptions { no_transparency: Some(Default::default()), ..Default::default() };
        let flat = crate::cmd::flatten::flatten_document(doc, &options).unwrap().unwrap();
        let transparent: Vec<_> = flat.layers.iter().map(|l| l.shows_transparency()).collect();
        assert_eq!(transparent, [false, false], "filled {filled}: the file has no transparency");
        let left: Vec<_> = flat.layers[1].children().unwrap().iter().map(|n| n.id).collect();
        assert_eq!(left, kept, "filled {filled}: the layer keeps only its hidden object and its ruler guide");
        let below = flat.node(NodeId(text)).map(|n| matches!(n.kind, NodeKind::Text(_)));
        assert_eq!(below, Some(true), "filled {filled}: the type stays type");
    }
}

/// A flattening for a file without transparency leaves the art below a top layer at 0% opacity as it is.
/// When Knockout Group is on for the page, the art of that layer removes the art below it on the canvas, so
/// the two flatten together.
#[test]
fn a_layer_at_no_opacity_flattens_with_the_art_below_it_only_on_a_knockout_page() {
    let _settings = settings_lock();
    for knockout in [false, true] {
        let mut s = session();
        let blue = rect(&mut s, 10.0, 10.0, 180.0, 180.0, "#0000ff");
        let red = rect(&mut s, 40.0, 40.0, 80.0, 80.0, "#ff0000");
        let layer = move_to_layer_above(&mut s, &[red]);
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(layer).unwrap().opacity = 0.0;
        doc.page_knockout = knockout;
        let options = crate::cmd::FlattenOptions { no_transparency: Some(Default::default()), ..Default::default() };
        let flat = crate::cmd::flatten::flatten_document(doc, &options).unwrap().unwrap();
        assert_eq!(flat.node(NodeId(blue)).is_some(), !knockout, "knockout {knockout}: whether the art below stays as it is");
        let flattened = Renderer::new().render_region(&flat, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
        let inside = if knockout { [255, 255, 255] } else { [0, 0, 255] };
        for (what, shown) in [("the canvas", picture(&s)), ("the flattened page", flattened)] {
            assert_eq!(pixel(&shown, Point::new(80.5, 80.5)), inside, "knockout {knockout}: {what} under the layer");
            assert_eq!(pixel(&shown, Point::new(20.5, 20.5)), [0, 0, 255], "knockout {knockout}: {what} beside the layer");
        }
    }
}

/// A layer whose opacity defines its knockout shape leaves the type below it intact at 0% opacity.
#[test]
fn a_layer_at_no_opacity_with_an_empty_knockout_shape_leaves_type_intact() {
    let _settings = settings_lock();
    let mut s = session();
    let text = run(&mut s, "text.create", json!({"x": 20, "y": 80, "text": "Hi", "size": 48}))["id"].as_u64().unwrap();
    let red = rect(&mut s, 10.0, 30.0, 100.0, 80.0, "#ff0000");
    let layer = move_to_layer_above(&mut s, &[red]);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.page_knockout = true;
    let above = doc.node_mut(layer).unwrap();
    above.opacity = 0.0;
    above.knockout_shape = true;

    let options = crate::cmd::FlattenOptions { no_transparency: Some(Default::default()), ..Default::default() };
    let flat = crate::cmd::flatten::flatten_document(doc, &options).unwrap().unwrap();
    assert!(flat.node(NodeId(text)).is_some_and(|n| matches!(n.kind, NodeKind::Text(_))));
    assert!(flat.node(layer).is_some_and(|n| n.children().is_some_and(Vec::is_empty)));
    let file = Renderer::new().render_region(&flat, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
    assert!(file.pixels == picture(&s).pixels, "the flattened page draws as the canvas does");
}

/// The kinds of art that [`unseen_art_over_type`] puts over type.
const UNSEEN: [&str; 5] = ["object", "group", "member", "sublayer", "guide"];

/// Type, and in the layer above it a red rectangle that draws nothing: an object, a group or a sublayer at
/// 0% opacity, or in a group with an opaque blue square beside the type, a member at 0% opacity or a
/// see-through guide. → the type, the rectangle, and the object of the upper layer that is or holds it.
fn unseen_art_over_type(kind: &str) -> (Session, [u64; 3]) {
    let mut s = session();
    let text = run(&mut s, "text.create", json!({"x": 20, "y": 80, "text": "Hi", "size": 48}))["id"].as_u64().unwrap();
    let red = rect(&mut s, 10.0, 30.0, 100.0, 80.0, "#ff0000");
    let blue = rect(&mut s, 140.0, 140.0, 40.0, 40.0, "#0080ff");
    let layer = move_to_layer_above(&mut s, &[red, blue]);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let art = doc.remove(NodeId(red)).unwrap();
    let mut top = match kind {
        "object" => std::sync::Arc::unwrap_or_clone(art),
        "group" => Node::group(doc.alloc_id(), vec![art]),
        "sublayer" => {
            let mut sublayer = Node::layer(doc.alloc_id(), "Clear", vectorcraft_doc::LayerColor::Preset(2));
            *sublayer.children_mut().unwrap() = vec![art];
            sublayer
        }
        _ => {
            let mut art = std::sync::Arc::unwrap_or_clone(art);
            art.opacity = if kind == "guide" { 0.5 } else { 0.0 };
            if let NodeKind::Path { guide, .. } = &mut art.kind {
                *guide = kind == "guide";
            }
            let beside = doc.remove(NodeId(blue)).unwrap();
            Node::group(doc.alloc_id(), vec![std::sync::Arc::new(art), beside])
        }
    };
    if ["object", "group", "sublayer"].contains(&kind) {
        top.opacity = 0.0;
    }
    let id = top.id.0;
    doc.node_mut(layer).unwrap().children_mut().unwrap().push(std::sync::Arc::new(top));
    (s, [text, red, id])
}

/// Art at 0% opacity and a see-through guide are left out of a flattened document, and the type below them
/// stays type, in a file without transparency and in EPS and print output.
#[test]
fn art_that_draws_nothing_leaves_the_type_below_it_in_a_flattened_document() {
    let _settings = settings_lock();
    for kind in UNSEEN {
        for no_transparency in [None, Some(Default::default())] {
            let (s, [text, red, _]) = unseen_art_over_type(kind);
            let what = format!("{kind}, file without transparency {}", no_transparency.is_some());
            let options = crate::cmd::FlattenOptions { no_transparency, ..Default::default() };
            let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &options).unwrap().expect("a document without that art");
            let below = flat.node(NodeId(text)).map(|n| matches!(n.kind, NodeKind::Text(_)));
            assert_eq!((below, flat.node(NodeId(red)).is_some()), (Some(true), false), "{what}: the type stays, the clear art goes");
            let transparent: Vec<_> = flat.layers.iter().map(|l| l.shows_transparency()).collect();
            assert_eq!(transparent, [false, false], "{what}");
        }
    }
}

/// The Flattener Preview counts neither art that draws nothing nor the type below it, for the whole document
/// and for the objects by id, and Flatten Transparency keeps both as they are.
#[test]
fn art_that_draws_nothing_is_not_counted_or_flattened() {
    let _settings = settings_lock();
    for kind in UNSEEN {
        let (mut s, [text, red, top]) = unseen_art_over_type(kind);
        let ids = json!({"ids": [text, top]});
        for options in [json!({}), ids.clone()] {
            for highlight in ["transparentObjects", "allAffected"] {
                assert_eq!(previewed(&mut s, highlight, options.clone()), [0u64; 0], "{kind}, {highlight}, {options}");
            }
        }
        if kind == "sublayer" {
            continue;
        }
        let before = (node(&s, text), node(&s, red));
        let (kept, vector, rasterized) = flatten(&mut s, ids);
        assert_eq!((kept, vector, rasterized), (vec![text, top], 0, 0), "{kind}");
        assert_eq!((node(&s, text), node(&s, red)), before, "{kind}");
    }
}

/// Type, and in the layer above it an object whose symbol or pattern tile holds a blue square beside the type
/// and a red rectangle at 0% opacity over it. → the type and that object.
fn clear_art_in_a_definition(kind: &str) -> (Session, [u64; 2]) {
    let mut s = session();
    let text = run(&mut s, "text.create", json!({"x": 20, "y": 80, "text": "Hi", "size": 48}))["id"].as_u64().unwrap();
    let ids = [rect(&mut s, 140.0, 140.0, 40.0, 40.0, "#0080ff"), rect(&mut s, 10.0, 30.0, 100.0, 80.0, "#ff0000")];
    let top = rect(&mut s, 10.0, 30.0, 170.0, 150.0, "#0080ff");
    move_to_layer_above(&mut s, &[top]);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(NodeId(ids[1])).unwrap().opacity = 0.0;
    let art = ids.map(|id| doc.remove(NodeId(id)).unwrap()).to_vec();
    if kind == "symbol" {
        let art = std::sync::Arc::new(Node::group(doc.alloc_id(), art));
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Pair".into(), art, dynamic: false });
        *doc.node_mut(NodeId(top)).unwrap() = Node::new(NodeId(top), NodeKind::SymbolInstance { symbol: "Pair".into(), xf: Default::default() });
    } else {
        doc.patterns.push(vectorcraft_doc::PatternDef::new("Pair", art));
        let look = vectorcraft_doc::Appearance::basic(Paint::Pattern { pattern: "Pair".into(), xf: Default::default() }, Paint::None, 0.0);
        doc.node_mut(NodeId(top)).unwrap().appearance = look.into();
    }
    (s, [text, top])
}

/// Art at 0% opacity in a symbol or in a pattern tile does not count as transparency: the type under an
/// instance or under a pattern fill stays type in a flattened document, the Flattener Preview counts neither,
/// and Flatten Transparency keeps both.
#[test]
fn clear_art_in_a_symbol_or_a_pattern_tile_leaves_the_type_below_it() {
    let _settings = settings_lock();
    for kind in ["symbol", "pattern"] {
        let (mut s, [text, top]) = clear_art_in_a_definition(kind);
        for no_transparency in [None, Some(Default::default())] {
            let what = format!("{kind}, file without transparency {}", no_transparency.is_some());
            let options = crate::cmd::FlattenOptions { no_transparency, ..Default::default() };
            let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &options).unwrap().expect("a document without that art");
            assert!(flat.node(NodeId(text)).is_some_and(|n| matches!(n.kind, NodeKind::Text(_))), "{what}: the type stays");
            assert_eq!(flat.node(NodeId(top)), Some(&node(&s, top)), "{what}: the object over it stays");
        }
        let ids = json!({"ids": [text, top]});
        for options in [json!({}), ids.clone()] {
            for highlight in ["transparentObjects", "allAffected"] {
                assert_eq!(previewed(&mut s, highlight, options.clone()), [0u64; 0], "{kind}, {highlight}, {options}");
            }
        }
        let before = (node(&s, text), node(&s, top));
        assert_eq!(flatten(&mut s, ids), (vec![text, top], 0, 0), "{kind}");
        assert_eq!((node(&s, text), node(&s, top)), before, "{kind}");
        let doc = &s.doc().unwrap().doc;
        let members = if kind == "symbol" { doc.symbols.last().unwrap().art.children().unwrap() } else { &doc.patterns.last().unwrap().art };
        assert_eq!(members.len(), 2, "{kind}: the document keeps the clear art");
    }
}

/// The Flattener Preview of a group by its id highlights the type in it that shows, and not the type at 0%
/// opacity beside it. With text wrap options on the group, whose outline takes in that type, both count.
#[test]
fn a_preview_by_id_highlights_only_the_type_in_a_group_that_shows() {
    let _settings = settings_lock();
    let mut s = session();
    let [shown, clear] = [40, 140].map(|y| run(&mut s, "text.create", json!({"x": 20, "y": y, "text": "Hi", "size": 24}))["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(NodeId(shown)).unwrap().opacity = 0.5;
    doc.node_mut(NodeId(clear)).unwrap().opacity = 0.0;
    let members = [shown, clear].map(|id| doc.remove(NodeId(id)).unwrap()).to_vec();
    let group = Node::group(doc.alloc_id(), members);
    let id = group.id;
    std::sync::Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(std::sync::Arc::new(group));
    let ids = json!({"ids": [id.0]});
    assert_eq!(previewed(&mut s, "outlinedText", ids.clone()), [shown], "without text wrap options");
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(id).unwrap().extras_mut().wrap = Some(vectorcraft_doc::TextWrap::default());
    assert_eq!(previewed(&mut s, "outlinedText", ids), [shown, clear], "with text wrap options");
}

/// An object at 0% opacity still flattens with the art below it where it changes what is drawn: in a
/// knockout group it leaves a hole, and the fill of a group around it paints its shape.
#[test]
fn art_at_no_opacity_flattens_where_the_group_around_it_uses_its_shape() {
    let _settings = settings_lock();
    for kind in ["knockout", "filled"] {
        let mut s = session();
        let blue = rect(&mut s, 10.0, 10.0, 180.0, 180.0, "#0000ff");
        let red = rect(&mut s, 40.0, 40.0, 80.0, 80.0, "#ff0000");
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(NodeId(red)).unwrap().opacity = 0.0;
        let above = doc.remove(NodeId(red)).unwrap();
        let mut members = vec![above];
        if kind == "knockout" {
            members.insert(0, doc.remove(NodeId(blue)).unwrap());
        }
        let mut group = Node::group(doc.alloc_id(), members);
        if kind == "knockout" {
            group.knockout = vectorcraft_doc::Knockout::On;
        } else {
            group.appearance = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb8(255, 221, 0)), Paint::None, 0.0).into();
        }
        std::sync::Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(std::sync::Arc::new(group));
        let flat = crate::cmd::flatten::flatten_document(doc, &Default::default()).unwrap().expect("the group is flattened");
        assert!(flat.node(NodeId(blue)).is_none(), "{kind}: the blue square is flattened too");
        let flat = Renderer::new().render_region(&flat, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
        let canvas = picture(&s);
        for at in [Point::new(80.5, 80.5), Point::new(20.5, 20.5)] {
            let (shown, drawn) = (pixel(&canvas, at), pixel(&flat, at));
            let apart = shown.iter().zip(&drawn).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(apart.is_some_and(|apart| apart <= 2), "{kind}, {at:?}: {shown:?} on the canvas, {drawn:?} in the file");
        }
    }
}

/// A see-through path made into a guide is no transparent object of the Flattener Preview, and Flatten
/// Transparency keeps its overprint when it clears that of an object beside it.
#[test]
fn a_see_through_guide_is_not_counted_and_keeps_its_overprint() {
    let _settings = settings_lock();
    let mut s = session();
    let ids = [20.0, 120.0].map(|x| rect(&mut s, x, 20.0, 40.0, 40.0, "#ff0000"));
    let [square, path] = ids;
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    for id in ids {
        *doc.node_mut(NodeId(id)).unwrap().appearance.items[0].overprint_mut() = true;
    }
    let made = doc.node_mut(NodeId(path)).unwrap();
    made.opacity = 0.5;
    let NodeKind::Path { guide, .. } = &mut made.kind else { panic!("a path") };
    *guide = true;
    for options in [json!({}), json!({"ids": ids})] {
        assert_eq!(previewed(&mut s, "transparentObjects", options.clone()), [0u64; 0], "{options}");
    }
    flatten(&mut s, json!({"ids": ids, "preserveOverprints": false}));
    let overprints = [square, path].map(|id| node(&s, id).appearance.items[0].overprint());
    assert_eq!(overprints, [false, true], "the square, the guide");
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

/// Discarding the overprint of a layer's own fill affects the layer even when it has only one child, a
/// group with a symbol instance, which the fill does not paint, and a square, which it does.
#[test]
fn a_preview_counts_an_isolated_layer_with_one_child_when_its_own_overprint_is_discarded() {
    use vectorcraft_doc::{Appearance, Symbol};
    let _settings = settings_lock();
    let mut s = session();
    let square = NodeId(rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000"));
    let beside = rect(&mut s, 60.0, 20.0, 60.0, 60.0, "#0080ff");
    run(&mut s, "select.set", json!({"ids": [square.0, beside]}));
    run(&mut s, "object.group", json!({}));
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut art = doc.node(square).unwrap().clone();
    art.id = doc.alloc_id();
    doc.symbols.push(Symbol { name: "Square".into(), art: std::sync::Arc::new(art), dynamic: false });
    *doc.node_mut(square).unwrap() = Node::new(square, NodeKind::SymbolInstance { symbol: "Square".into(), xf: Default::default() });
    let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
    assert_eq!(layer.children().map_or(0, |members| members.len()), 1);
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

/// The document of `s` flattened without its overprints holds none, those that do not show included.
fn assert_overprints_dropped(s: &Session, what: &str) {
    let options = crate::cmd::flatten::FlattenOptions { preserve_overprints: false, ..Default::default() };
    let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &options).unwrap().unwrap();
    assert!(!flat.any_node(|n| n.appearance.items.iter().any(AppearanceItem::overprint)), "{what}");
}

/// The Flattener Preview counts a path or group that loses an overprint only where that shows: not for a
/// hidden fill, a fill without a paint or a hidden object in the group. A flattened document holds none of
/// these overprints.
#[test]
fn a_preview_counts_an_object_that_loses_an_overprint_only_where_it_shows() {
    use vectorcraft_doc::{Appearance, FillLayer};
    let _settings = settings_lock();
    let fill =
        |paint: &Paint, visible: bool, overprint: bool| AppearanceItem::Fill(FillLayer { visible, overprint, ..FillLayer::new(paint.clone()) });
    let yellow = Paint::solid(Color::rgb8(255, 221, 0));
    let (hidden, unpainted) = (fill(&yellow, false, true), fill(&Paint::None, true, true));
    let looks = [
        ("a hidden fill", vec![hidden.clone(), fill(&yellow, true, false)], false),
        ("a fill without a paint", vec![unpainted.clone(), fill(&yellow, true, false)], false),
        ("a visible fill beside them", vec![hidden, unpainted, fill(&yellow, true, true)], true),
    ];
    for (kind, items, shows) in looks {
        for place in ["path", "group", "hidden member"] {
            let mut s = session();
            let path = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
            let mut target = path;
            if place != "path" {
                let beside = rect(&mut s, 60.0, 20.0, 60.0, 60.0, "#0080ff");
                run(&mut s, "select.set", json!({"ids": [path, beside]}));
                target = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
            }
            let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let n = doc.node_mut(NodeId(if place == "group" { target } else { path })).unwrap();
            n.appearance = Appearance { items: items.clone(), ..Default::default() }.into();
            n.visible = place != "hidden member";
            let want = if shows && place != "hidden member" { vec![target] } else { vec![] };
            assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), want, "{kind}, {place}");
            assert_overprints_dropped(&s, &format!("{kind}, {place}"));
        }
    }
}

/// The preview counts a group when a solid overprinting stroke reaches a line entirely in a dashed stroke's gap.
#[test]
fn a_preview_counts_a_group_with_a_solid_overprint_and_a_gap_in_a_dashed_overprint() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Dash, StrokeLayer};

    let _settings = settings_lock();
    let mut s = session();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let path = craft_geom::shapes::line(Point::new(20.0, 20.0), Point::new(22.0, 20.0));
    let black = Paint::solid(Color::rgb8(0, 0, 0));
    let line = Node::path(doc.alloc_id(), path, Appearance::basic(Paint::None, black.clone(), 0.5));
    let id = doc.alloc_id();
    let mut group = Node::group(id, vec![Arc::new(line)]);
    let solid = StrokeLayer { overprint: true, ..StrokeLayer::new(black, 1.0) };
    let dashed = StrokeLayer { dash: Some(Dash { pattern: vec![2.0, 10.0], offset: 3.0, align_corners: false }), ..solid.clone() };
    group.appearance = Appearance { items: vec![AppearanceItem::Stroke(solid), AppearanceItem::Stroke(dashed)], ..Default::default() }.into();
    Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(group));

    assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), [id.0]);
}

/// The preview counts a clipped overprint only where the overprinting path reaches the clip, including when named directly.
#[test]
fn a_preview_omits_overprint_outside_a_clipping_path() {
    use std::sync::Arc;
    use vectorcraft_doc::Effect;

    let _settings = settings_lock();
    let cases = [
        (120.0, false, false, false, None),
        (120.0, true, false, false, None),
        (40.0, true, true, false, None),
        (120.0, true, false, true, None),
        (40.0, true, false, false, Some(100)),
        (120.0, true, true, false, Some(-80)),
    ];
    for (x, nested, inside, transformed, inner_move) in cases {
        let mut s = session();
        let window = NodeId(rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#ffffff"));
        let plain = NodeId(rect(&mut s, 25.0, 25.0, 10.0, 10.0, "#0080ff"));
        let overprint = NodeId(rect(&mut s, x, 20.0, 40.0, 40.0, "#ff0000"));
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(window).unwrap().set_clipping_path(true);
        doc.node_mut(overprint).unwrap().appearance.fill_mut().unwrap().overprint = true;
        let mut children = vec![doc.remove(window).unwrap()];
        let members = vec![doc.remove(plain).unwrap(), doc.remove(overprint).unwrap()];
        if nested {
            let mut inner = Node::group(doc.alloc_id(), members);
            if let Some(move_h) = inner_move {
                inner.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": move_h}), visible: true });
            }
            children.push(Arc::new(inner));
        } else {
            children.extend(members);
        }
        let id = doc.alloc_id();
        let mut group = Node::group(id, children);
        group.set_clips(true);
        if transformed {
            group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 30}), visible: true });
        }
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(group));

        let want: Vec<u64> = inside.then_some(id.0).into_iter().collect();
        assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), want, "inner move {inner_move:?}");
        if !inside {
            let named = json!({"overprints": "discard", "ids": [overprint.0]});
            assert!(previewed(&mut s, "allAffected", named).is_empty());
        }
    }
}

/// A slanted line hides both the group's own overprint and the one it clips. A triangle with the same bounds shows both.
#[test]
fn a_preview_omits_overprint_clipped_by_a_line() {
    use std::sync::Arc;

    use craft_geom::{PathData, SubPath};
    use vectorcraft_doc::Appearance;

    let _settings = settings_lock();
    let corners = [Point::new(20.0, 20.0), Point::new(80.0, 80.0), Point::new(80.0, 20.0)];
    for (points, encloses) in [(&corners[..2], false), (&corners[..], true)] {
        let mut s = session();
        let art = NodeId(rect(&mut s, 55.0, 25.0, 20.0, 20.0, "#ff0000"));
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(art).unwrap().appearance.fill_mut().unwrap().overprint = true;
        let path = PathData::single(SubPath::polyline(points, encloses));
        let mut clip = Node::path(doc.alloc_id(), path, Appearance::default());
        clip.set_clipping_path(true);
        let id = doc.alloc_id();
        let mut group = Node::group(id, vec![Arc::new(clip), doc.remove(art).unwrap()]);
        group.set_clips(true);
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(group));

        let group_want = if encloses { vec![id.0] } else { vec![] };
        assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), group_want, "encloses an area: {encloses}");
        let named = json!({"overprints": "discard", "ids": [art.0]});
        let want = if encloses { vec![art.0] } else { vec![] };
        assert_eq!(previewed(&mut s, "allAffected", named), want, "the object by its id, encloses an area: {encloses}");

        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(art).unwrap().appearance.fill_mut().unwrap().overprint = false;
        let mut stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
        stroke.stroke_mut().unwrap().overprint = true;
        doc.node_mut(id).unwrap().appearance = stroke.into();
        assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), group_want, "group stroke, encloses an area: {encloses}");
    }
}

/// The preview counts a blend whose hidden key has an overprint only when a step draws that key. The one
/// step between a group and a group that clips copies the second key.
#[test]
fn a_preview_counts_the_overprint_of_a_hidden_blend_key_only_where_a_step_draws_it() {
    use std::sync::Arc;
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    let _settings = settings_lock();
    for drawn in [false, true] {
        let mut s = session();
        let [inked, window, plain] = [20.0, 120.0, 130.0].map(|x| NodeId(rect(&mut s, x, 20.0, 40.0, 40.0, "#ff0000")));
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(inked).unwrap().appearance.fill_mut().unwrap().overprint = true;
        let mut hidden = Node::group(doc.alloc_id(), vec![doc.remove(inked).unwrap()]);
        hidden.visible = false;
        let mut clip = Node::group(doc.alloc_id(), vec![doc.remove(window).unwrap(), doc.remove(plain).unwrap()]);
        clip.set_clips(true);
        let mut children = vec![Arc::new(hidden), Arc::new(clip)];
        if drawn {
            children.reverse();
        }
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        let id = doc.alloc_id();
        let blend = Node::new(id, NodeKind::Blend { children, spec });
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(blend));

        let want = if drawn { vec![id.0] } else { vec![] };
        assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), want, "a step draws the hidden key: {drawn}");
        assert_overprints_dropped(&s, "a blend with a hidden key");
    }
}

/// The preview omits overprints outside a repeat's enclosing clip or a clip in its source, even when named directly.
#[test]
fn a_preview_omits_overprint_in_a_repeat_outside_a_clipping_path() {
    use std::sync::Arc;
    use vectorcraft_doc::RepeatSpec;

    let _settings = settings_lock();
    for clip_inside_repeat in [false, true] {
        let mut s = session();
        let window = NodeId(rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#ffffff"));
        let source = NodeId(rect(&mut s, 120.0, 20.0, 40.0, 40.0, "#ff0000"));
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(window).unwrap().set_clipping_path(true);
        doc.node_mut(source).unwrap().appearance.fill_mut().unwrap().overprint = true;
        let window = doc.remove(window).unwrap();
        let art = doc.remove(source).unwrap();
        let group_id = doc.alloc_id();
        let repeat_id = doc.alloc_id();
        let clip = |art| {
            let mut group = Node::group(group_id, vec![window, art]);
            group.set_clips(true);
            Arc::new(group)
        };
        let repeat = |art| Arc::new(Node::new(repeat_id, NodeKind::Repeat(RepeatSpec::grid(vec![art], 10.0, 10.0))));
        let root = if clip_inside_repeat { repeat(clip(art)) } else { clip(repeat(art)) };
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(root);

        assert!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})).is_empty());
        assert!(previewed(&mut s, "allAffected", json!({"overprints": "discard", "ids": [source.0]})).is_empty());
    }
}

/// The preview counts a Repeater whose repeated art has an overprint, and neither one whose boundary alone has
/// an overprint nor the boundary named by its id: the boundary is not drawn.
#[test]
fn a_preview_counts_overprint_on_repeated_art_and_omits_the_boundary() {
    use std::sync::Arc;
    use vectorcraft_doc::RepeatSpec;

    let _settings = settings_lock();
    for on_art in [false, true] {
        let mut s = session();
        let boundary = NodeId(rect(&mut s, 20.0, 20.0, 100.0, 100.0, "#ffffff"));
        let art = NodeId(rect(&mut s, 30.0, 30.0, 20.0, 20.0, "#ff0000"));
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let overprint = if on_art { art } else { boundary };
        doc.node_mut(overprint).unwrap().appearance.fill_mut().unwrap().overprint = true;
        let spec = RepeatSpec::repeater(vec![doc.remove(art).unwrap()], doc.remove(boundary).unwrap());
        let id = doc.alloc_id();
        let repeat = Node::new(id, NodeKind::Repeat(spec));
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(repeat));

        let want: Vec<u64> = on_art.then_some(id.0).into_iter().collect();
        assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), want, "repeated art overprints: {on_art}");
        assert!(previewed(&mut s, "allAffected", json!({"overprints": "discard", "ids": [boundary.0]})).is_empty());
    }
}

/// The preview counts the back object's overprint in Subtract and omits source overprints that the Pathfinder result discards.
#[test]
fn a_preview_counts_overprint_kept_by_the_pathfinder_result() {
    use std::sync::Arc;
    use vectorcraft_doc::Effect;

    let _settings = settings_lock();
    for (effect, overprint_back, keeps_overprint) in
        [("pathfinder.subtract", false, false), ("pathfinder.subtract", true, true), ("pathfinder.hardMix", true, false)]
    {
        let mut s = session();
        let back = NodeId(rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#ff0000"));
        let front = NodeId(rect(&mut s, 40.0, 20.0, 40.0, 40.0, "#0080ff"));
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let overprint = if overprint_back { back } else { front };
        doc.node_mut(overprint).unwrap().appearance.fill_mut().unwrap().overprint = true;
        let id = doc.alloc_id();
        let mut group = Node::group(id, vec![doc.remove(back).unwrap(), doc.remove(front).unwrap()]);
        group.appearance.effects.push(Effect { id: effect.into(), params: json!({}), visible: true });
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(group));

        let want: Vec<u64> = keeps_overprint.then_some(id.0).into_iter().collect();
        assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), want, "{effect}, back overprints: {overprint_back}");
    }
}

/// The preview counts a compound shape's overprinting fill only when the intersection has an area.
#[test]
fn a_preview_omits_overprint_on_an_empty_compound_shape() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, ShapeMode};

    let _settings = settings_lock();
    for (x, overlaps) in [(40.0, true), (80.0, false)] {
        let mut s = session();
        let back = NodeId(rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#ff0000"));
        let front = NodeId(rect(&mut s, x, 20.0, 40.0, 40.0, "#0080ff"));
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(front).unwrap().extras_mut().shape_mode = ShapeMode::Intersect;
        let id = doc.alloc_id();
        let mut shape = Node::group(id, vec![doc.remove(back).unwrap(), doc.remove(front).unwrap()]);
        shape.extras_mut().compound_shape = true;
        shape.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        shape.appearance.fill_mut().unwrap().overprint = true;
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(shape));

        let want: Vec<u64> = overlaps.then_some(id.0).into_iter().collect();
        assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), want, "overlap: {overlaps}");
    }
}

/// The preview counts overprint on painted clipping paths and on painted clip pieces named by ID.
#[test]
fn a_preview_omits_overprint_on_a_group_that_only_defines_the_clip() {
    use std::sync::Arc;
    use vectorcraft_doc::Appearance;

    let _settings = settings_lock();
    for (grouped, pieces, overprints) in [(true, false, true), (true, true, false), (true, true, true), (false, false, true)] {
        let mut s = session();
        let window = NodeId(rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#ffffff"));
        let art = NodeId(rect(&mut s, 25.0, 25.0, 10.0, 10.0, "#0080ff"));
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut clip = doc.remove(window).unwrap();
        let mut overprint = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        overprint.fill_mut().unwrap().overprint = true;
        Arc::make_mut(&mut clip).appearance = if overprints { overprint.clone() } else { Appearance::default() }.into();
        if grouped {
            let mut holder = Node::group(doc.alloc_id(), vec![clip]);
            holder.extras_mut().clip_pieces = pieces;
            if !overprints {
                holder.appearance = overprint.into();
            }
            clip = Arc::new(holder);
        }
        Arc::make_mut(&mut clip).set_clipping_path(true);
        let id = doc.alloc_id();
        let mut group = Node::group(id, vec![clip, doc.remove(art).unwrap()]);
        group.set_clips(true);
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(group));

        let paints = overprints && (!grouped || pieces);
        let want: Vec<u64> = paints.then_some(id.0).into_iter().collect();
        let case = format!("grouped: {grouped}, clip pieces: {pieces}, path overprints: {overprints}");
        assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), want, "{case}");
        if grouped && overprints {
            let named = json!({"overprints": "discard", "ids": [window.0]});
            let want: Vec<u64> = paints.then_some(window.0).into_iter().collect();
            assert_eq!(previewed(&mut s, "allAffected", named), want, "the path by its id, {case}");
        }
    }
}

/// The preview omits a directly named overprinting path inside a group at zero opacity.
#[test]
fn a_preview_omits_overprint_in_a_fully_transparent_group() {
    use std::sync::Arc;

    let _settings = settings_lock();
    let mut s = session();
    let path = NodeId(rect(&mut s, 20.0, 20.0, 40.0, 40.0, "#ff0000"));
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(path).unwrap().appearance.fill_mut().unwrap().overprint = true;
    let mut group = Node::group(doc.alloc_id(), vec![doc.remove(path).unwrap()]);
    group.opacity = 0.0;
    Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(group));

    assert!(previewed(&mut s, "allAffected", json!({"overprints": "discard", "ids": [path.0]})).is_empty());
}

/// A group fill has no area to overprint over blank type and a line, or over a line with Round Corners applied to the group.
#[test]
fn a_preview_omits_a_group_fill_over_blank_type_and_a_line() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Effect};

    let _settings = settings_lock();
    for round_corners in [false, true] {
        let mut s = session();
        let blank =
            (!round_corners).then(|| NodeId(run(&mut s, "text.create", json!({"x": 20, "y": 20, "text": " ", "size": 24}))["id"].as_u64().unwrap()));
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut children: Vec<_> = blank.map(|id| doc.remove(id).unwrap()).into_iter().collect();
        let path = craft_geom::shapes::line(Point::new(20.0, 40.0), Point::new(80.0, 40.0));
        let line = Node::path(doc.alloc_id(), path, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
        children.push(Arc::new(line));
        let mut group = Node::group(doc.alloc_id(), children);
        group.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        group.appearance.fill_mut().unwrap().overprint = true;
        if round_corners {
            group.appearance.effects.push(Effect { id: "stylize.roundCorners".into(), params: json!({"radius": 5}), visible: true });
        }
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(group));

        assert!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})).is_empty(), "Round Corners applied: {round_corners}");
    }
}

/// A Transform effect leaves a straight line without an area for an overprinting fill on the line or its group.
#[test]
fn a_preview_omits_an_overprinting_line_fill_under_transform() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Effect};

    let _settings = settings_lock();
    for (on_group, target) in [(false, "group"), (true, "group"), (false, "path"), (false, "fill"), (true, "fill")] {
        let mut s = session();
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let path = craft_geom::shapes::line(Point::new(20.0, 20.0), Point::new(80.0, 20.0));
        let black = Paint::solid(Color::BLACK);
        let fill = if on_group { Paint::None } else { black.clone() };
        let mut line = Node::path(doc.alloc_id(), path, Appearance::basic(fill, black.clone(), 1.0));
        if !on_group {
            line.appearance.fill_mut().unwrap().overprint = true;
        }
        let transform = || Effect { id: "distort.transform".into(), params: json!({"moveH": 30}), visible: true };
        if target == "path" {
            line.appearance.effects.push(transform());
        } else if target == "fill" && !on_group {
            line.appearance.fill_mut().unwrap().effects.push(transform());
        }
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(line)]);
        if on_group {
            group.appearance = Appearance::basic(black, Paint::None, 0.0).into();
            group.appearance.fill_mut().unwrap().overprint = true;
        }
        if target == "group" {
            group.appearance.effects.push(transform());
        } else if target == "fill" && on_group {
            group.appearance.fill_mut().unwrap().effects.push(transform());
        }
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(group));

        assert!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})).is_empty(), "{target}, group fill {on_group}");
    }
}

/// The Flattener Preview counts type whose characters lose an overprint only where its layout draws them:
/// not for characters that do not fit in the frame, nor for a space.
#[test]
fn a_preview_counts_type_that_loses_an_overprint_only_where_its_characters_draw() {
    use vectorcraft_doc::{CharStyle, TextRun};
    let _settings = settings_lock();
    for (kind, overprinting, shows) in [("overset", 2, false), ("a space", 1, false), ("drawn", 0, true)] {
        let mut s = session();
        let area = json!({"x": 20, "y": 20, "text": "Hi", "size": 24, "area": {"width": 100, "height": 40}});
        let text = run(&mut s, "text.create", area)["id"].as_u64().unwrap();
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Text(t) = &mut doc.node_mut(NodeId(text)).unwrap().kind else { panic!("type") };
        let style = CharStyle { size: 24.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
        t.runs = ["Hi", " ", "\n\n\n\nBelow"].into_iter().map(|run| TextRun::new(run, style.clone())).collect();
        t.runs[overprinting].style.overprint_fill = true;
        let want = if shows { vec![text] } else { vec![] };
        assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), want, "{kind}");
        let options = crate::cmd::flatten::FlattenOptions { preserve_overprints: false, ..Default::default() };
        let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &options).unwrap().unwrap();
        let NodeKind::Text(t) = &flat.node(NodeId(text)).unwrap().kind else { panic!("type") };
        assert!(!t.runs.iter().any(|r| r.style.overprint_fill), "{kind}: the overprint is dropped");
    }
}

/// The Flattener Preview counts a top layer that holds only a hidden clipping path and whose own fill loses
/// its overprint in the area of that path. It leaves the layer out when the path is locked or has no area.
#[test]
fn a_preview_counts_a_layer_with_only_a_hidden_clipping_path_when_its_own_overprint_is_discarded() {
    use vectorcraft_doc::Appearance;
    let _settings = settings_lock();
    let mut s = session();
    let window = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ffffff");
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let clip = doc.node_mut(NodeId(window)).unwrap();
    clip.appearance = Appearance::default().into();
    clip.set_clipping_path(true);
    clip.visible = false;
    let mut fill = Appearance::basic(Paint::solid(Color::rgb8(255, 221, 0)), Paint::None, 0.0);
    *fill.items[0].overprint_mut() = true;
    let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
    layer.set_clips(true);
    layer.appearance = fill.into();
    let layer = layer.id.0;
    assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), [layer]);
    assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "preserve"})), [0u64; 0]);
    assert_overprints_dropped(&s, "a hidden clipping path");

    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(NodeId(window)).unwrap().locked = true;
    assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), [0u64; 0], "locked");

    let clip = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(NodeId(window)).unwrap();
    clip.locked = false;
    let NodeKind::Path { path, .. } = &mut clip.kind else { panic!("a path") };
    *path = craft_geom::shapes::line(Point::new(20.0, 20.0), Point::new(80.0, 80.0));
    assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), [0u64; 0], "a straight line has no area to fill");

    let mut stroke = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(255, 221, 0)), 2.0);
    *stroke.items[1].overprint_mut() = true;
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    std::sync::Arc::make_mut(&mut doc.layers[0]).appearance = stroke.into();
    assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), [0u64; 0], "a straight line has no area to clip a stroke");
}

/// The Flattener Preview does not count a top layer for the overprint of its own fill where the layer holds
/// only an image, which the fill does not paint, and counts it once for a square apart from the image.
#[test]
fn a_preview_counts_a_layer_that_loses_its_own_overprint_only_where_its_fill_reaches_a_shape() {
    use vectorcraft_doc::{Appearance, ImageObject};
    let _settings = settings_lock();
    let mut s = session();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let photo = ImageObject {
        key: "photo".into(),
        width: 40,
        height: 40,
        xf: craft_geom::Affine::translate((20.0, 20.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let photo = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(photo)));
    let mut fill = Appearance::basic(Paint::solid(Color::rgb8(255, 221, 0)), Paint::None, 0.0);
    *fill.items[0].overprint_mut() = true;
    let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
    layer.children_mut().unwrap().push(std::sync::Arc::new(photo));
    layer.appearance = fill.into();
    let layer = layer.id.0;
    assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), [0u64; 0], "an image alone");
    assert_overprints_dropped(&s, "an image alone");

    rect(&mut s, 120.0, 20.0, 60.0, 60.0, "#0080ff");
    assert_eq!(previewed(&mut s, "allAffected", json!({"overprints": "discard"})), [layer], "a square beside the image");
    assert_overprints_dropped(&s, "a square beside the image");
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
