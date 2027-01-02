//! Object → Expand (M3.84): the Object, Fill and Stroke options, gradient fills into solid strips,
//! concentric ellipses or a gradient mesh inside a clip group, freeform gradients into a mesh,
//! pattern fills into their tiles inside a clip group, and Create Gradient Mesh taking a gradient
//! fill's colours.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::Node;

use crate::*;

include!("support/objexpand.rs");

/// A member's random Transform effect takes its seed from the member's id, and the canvas draws
/// every copy of the group with that id: Expand Appearance of a group with a stroke of its own, a
/// shadow and a copying Transform effect gives each copy's symbol instance, whose effect stays live for
/// its mask, the same random move, so the copies, 60 pt apart, still draw alike.
#[test]
fn each_copys_random_member_expands_as_the_canvas_draws_it() {
    let mut s = session();
    let mut ids = vec![];
    for x in [20, 50] {
        ids.push(run(&mut s, "shape.rectangle", json!({"x": x, "y": 20, "width": 20, "height": 20}))["id"].as_u64().unwrap());
        run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
    }
    run(&mut s, "select.set", json!({"ids": [ids[0]]}));
    ids[0] = run(&mut s, "symbol.new", json!({"name": "Box"}))["id"].as_u64().unwrap();
    crate::cmd::effectcmd::tests::mask_with_an_instance(&mut s, NodeId(ids[0]));
    run(&mut s, "select.set", json!({"ids": [ids[0]]}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 16, "moveV": 16, "random": true}}));
    run(&mut s, "select.set", json!({"ids": ids}));
    let g = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [g]}));
    run(&mut s, "appearance.addStroke", json!({}));
    assert!(node(&s, NodeId(g)).appearance.items.iter().any(|i| i.visible()), "the group has a stroke of its own");
    let shadow = json!({"x": 10, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveV": 60, "copies": 2}}));
    // The pixels of each copy's 60 pt band that differ from the first copy's by more than 64.
    let unlike = |r: &vectorcraft_render::Rendered| {
        let px = |x: usize, y: usize| {
            let i = (y * r.width as usize + x) * 4;
            r.pixels.get(i..i + 4).map(<[u8]>::to_vec).unwrap_or_default()
        };
        let mut n = 0;
        for k in [60, 120] {
            for y in 0..60 {
                for x in 0..r.width as usize {
                    n += usize::from(px(x, y).iter().zip(px(x, y + k)).any(|(a, b)| a.abs_diff(b) > 64));
                }
            }
        }
        n
    };
    let before = render(&s);
    assert_eq!(unlike(&before), 0, "the canvas draws the copies alike");
    let art = vectorcraft_render::effects::evaluate_container(Some(&s.doc().unwrap().doc), &node(&s, NodeId(g))).unwrap();
    let mut live = 0;
    art.walk(&mut |n| live += n.appearance.effects.iter().filter(|e| e.id == "distort.transform").count());
    assert_eq!(live, 3, "each copy's instance keeps its random effect live");
    run(&mut s, "effect.expandAppearance", json!({}));
    let after = render(&s);
    assert_eq!(unlike(&after), 0, "the expanded copies draw alike");
    assert!(differing(&before, &after, 64) < 200, "the copies stay where they are drawn");
}

/// Native models and automatic-point generation are preserved in either document mode.
#[test]
fn freeform_sampling_keeps_native_models_and_handles_automatic_points() {
    use craft_geom::Point;
    use vectorcraft_color::{Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint};
    for mode in [vectorcraft_doc::ColorMode::Rgb, vectorcraft_doc::ColorMode::Cmyk] {
        let d = vectorcraft_doc::Document::new_with_mode(20.0, 10.0, mode);
        let bounds = Rect::new(0.0, 0.0, 20.0, 10.0);
        for c in [Color::rgb(0.2, 0.6, 0.3), Color::lab(60.0, -30.0, 20.0), Color::gray(0.5), Color::cmyk(0.2, 0.4, 0.0, 0.1)] {
            let mut g = GradientPaint::new(Gradient::new(GradientKind::Freeform, vec![]));
            g.set_freeform(Freeform { points: vec![FreeformPoint::new(Point::ORIGIN, c)], ..Default::default() });
            let (got, opacity) = cmd::expand::gradient_sampler(&g, bounds, &d)(Point::new(10.0, 5.0));
            assert_eq!(got, c, "{mode:?}, {c:?}");
            assert_eq!(opacity, 1.0);
        }
        let mut unplaced = GradientPaint::new(Gradient::new(GradientKind::Freeform, vec![]));
        unplaced.set_freeform(Freeform::default());
        let (color, opacity) = cmd::expand::gradient_sampler(&unplaced, bounds, &d)(Point::ORIGIN);
        assert_eq!(color.model(), vectorcraft_color::cms::Model::Rgb, "automatic points keep their stops' model");
        let [r, g, b] = color.to_rgb();
        assert!(r.is_finite() && g.is_finite() && b.is_finite());
        assert_eq!(opacity, 1.0, "an unplaced gradient seeds automatic points");
    }
}

/// A Transform effect left out past the effect budget (its result over 8 million lines drawn)
/// leaves the art where it is, and Expand, Expand Appearance and Outline Stroke keep the drop
/// shadow before it with its own offset and blur, as the canvas draws it: the object's, the fill's
/// and the stroke's.
#[test]
fn a_shadow_before_a_skipped_transform_expands_with_its_own_offset() {
    use craft_geom::{Anchor, PathData, Point, SubPath};
    use vectorcraft_doc::{Appearance, Effect};
    let anchors = (0..=30_000)
        .map(|i| {
            let x = 2.0 * f64::from(i);
            Anchor::with_handles(Point::new(x, 0.0), Point::new(x - 0.5, -20.0), Point::new(x + 0.5, 20.0))
        })
        .collect();
    let path = PathData::single(SubPath::new(anchors, true));
    let bounds = path.bounds().unwrap();
    let effects = || {
        vec![
            Effect { id: "stylize.dropShadow".into(), params: json!({"x": 10, "y": 5, "blur": 4}), visible: true },
            Effect { id: "distort.transform".into(), params: json!({"scaleH": 100000, "scaleV": 100000}), visible: true },
        ]
    };
    let shadow = |effects: &[Effect]| match vectorcraft_render::effects::raster_effects(effects).first() {
        Some(vectorcraft_render::effects::RasterFx::DropShadow { dx, dy, blur, .. }) => (*dx, *dy, *blur),
        other => panic!("expected a drop shadow, got {other:?}"),
    };
    let mut d = vectorcraft_doc::Document::new(200.0, 200.0);
    let basic = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 2.0);
    let mut object = Node::path(NodeId(1), path.clone(), basic.clone());
    object.appearance.effects = effects();
    let m = crate::cmd::expand::reshaped(&d, &object).unwrap();
    assert_eq!(m.geometric_bounds(), Some(bounds), "the art stays where it is");
    assert_eq!(shadow(&m.appearance.effects), (10.0, 5.0, 4.0), "the object's shadow");
    let mut fill = Node::path(NodeId(2), path.clone(), basic.clone());
    *fill.appearance.items[0].effects_mut() = effects();
    let (_, _, _, moved) = crate::cmd::expand::fill_shape(&d, &fill, &fill.appearance.items[0], &path, bounds).unwrap();
    assert_eq!(shadow(moved.effects()), (10.0, 5.0, 4.0), "the fill's shadow");
    let mut stroke = Node::path(NodeId(3), path.clone(), basic);
    *stroke.appearance.items[1].effects_mut() = effects();
    let outlined = crate::cmd::pathops::try_outline_strokes(&mut d, &[], &stroke).unwrap().unwrap();
    let mut drawn = vec![];
    outlined.walk(&mut |n| {
        for item in &n.appearance.items {
            if !vectorcraft_render::effects::raster_effects(item.effects()).is_empty() {
                drawn.push(shadow(item.effects()));
            }
        }
    });
    assert_eq!(drawn, [(10.0, 5.0, 4.0)], "the stroke's shadow");
}

/// Give object `id` of `s` a link and the SVG id `button`.
fn link(s: &mut Session, id: NodeId) {
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.node_mut(id).unwrap().edit_attrs(|a| {
        a.url = "https://example.com/button".into();
        a.svg_id = Some("button".into());
    });
}

/// The objects in `n`, itself included, that link to a URL.
fn links_in(n: &Node) -> Vec<NodeId> {
    let mut linked = vec![];
    n.walk(&mut |c| linked.extend(c.url().map(|_| c.id)));
    linked
}

/// A path whose brushed stroke is between two fills becomes a group of three parts: the group has the
/// path's link and SVG id, so the SVG has each of them once.
#[test]
fn a_linked_path_keeps_one_link_and_one_id_when_it_becomes_parts() {
    use vectorcraft_color::{Gradient, GradientPaint};
    use vectorcraft_doc::{AppearanceItem, FillLayer};
    for (command, params) in [("object.path.outlineStroke", json!({})), ("object.expand", json!({"object": false}))] {
        let mut s = session();
        let bar = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 4}))["id"].clone();
        run(&mut s, "brush.new", json!({"type": "art", "name": "Bar", "ids": [bar]}));
        let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 40, "y": 40, "width": 80, "height": 60}))["id"].as_u64().unwrap());
        run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
        run(&mut s, "brush.apply", json!({"name": "Bar", "ids": [id.0]}));
        link(&mut s, id);
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        d.node_mut(id).unwrap().appearance.items.push(AppearanceItem::Fill(FillLayer::new(gradient)));
        run(&mut s, "select.set", json!({"ids": [id.0]}));

        let made = NodeId(run(&mut s, command, params)["ids"][0].as_u64().unwrap());

        assert_eq!(node(&s, made).children().unwrap().len(), 3, "{command}");
        assert_eq!(links_in(&s.doc().unwrap().doc.layers[0]), [made], "{command}");
        let svg = run(&mut s, "document.serialize", json!({"format": "svg"}))["text"].as_str().unwrap().to_owned();
        assert_eq!(svg.matches("https://example.com/button").count(), 1, "{command}: {svg}");
        assert_eq!(svg.matches("id=\"button\"").count(), 1, "{command}: {svg}");
    }
}

/// The commands that replace the selected stroke with the brush "Bar" by its art.
fn brush_expansions() -> [(&'static str, Value); 5] {
    [
        ("object.path.outlineStroke", json!({})),
        ("object.expand", json!({"object": false})),
        ("effect.expandAppearance", json!({})),
        ("object.expandBrush", json!({})),
        ("brush.delete", json!({"name": "Bar", "expandStrokes": true})),
    ]
}

/// Each expansion command preserves the overprint setting of a translucent brushed stroke on its paints.
/// Its overprinting paints have no isolated groups around them. Expand Brush isolates the group at
/// 50 percent opacity when the stroke knocks out.
#[test]
fn the_art_of_an_overprinting_brushed_stroke_overprints_after_each_expand_command() {
    for (command, params) in brush_expansions() {
        for overprint in [false, true] {
            let mut s = session();
            let bar = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 4}))["id"].clone();
            run(&mut s, "paint.setFill", json!({"color": "#00ff00"}));
            run(&mut s, "paint.setStroke", json!({"none": true}));
            run(&mut s, "brush.new", json!({"type": "art", "name": "Bar", "ids": [bar]}));
            run(&mut s, "edit.clear", json!({"ids": [bar]}));
            let id = NodeId(run(&mut s, "shape.rectangle", json!({"x": 40, "y": 40, "width": 80, "height": 60}))["id"].as_u64().unwrap());
            run(&mut s, "paint.setFill", json!({"none": true}));
            run(&mut s, "brush.apply", json!({"name": "Bar", "ids": [id.0]}));
            run(&mut s, "object.setOverprint", json!({"ids": [id.0], "stroke": overprint}));
            run(&mut s, "select.set", json!({"ids": [id.0]}));
            let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().opacity = 0.5;

            run(&mut s, command, params.clone());

            let mut marks = vec![];
            let mut isolated_group = false;
            let mut half_opacity_groups = vec![];
            s.doc().unwrap().doc.layers[0].walk(&mut |n| {
                if matches!(n.kind, vectorcraft_doc::NodeKind::Group { .. }) {
                    isolated_group |= n.isolate;
                    if (n.opacity - 0.5).abs() < f32::EPSILON {
                        half_opacity_groups.push(n.isolate);
                    }
                }
                let drawn = n.appearance.items.iter().filter(|i| !i.paint().is_none());
                marks.extend(drawn.map(|i| (matches!(i, vectorcraft_doc::AppearanceItem::Fill(_)), i.overprint())));
            });
            assert!(!marks.is_empty(), "{command}, overprint {overprint}");
            assert_eq!(marks, vec![(true, overprint); marks.len()], "{command}, overprint {overprint}");
            if overprint {
                assert!(!isolated_group, "{command} isolates overprinting paint");
            }
            if command == "object.expandBrush" {
                assert_eq!(half_opacity_groups, [!overprint], "{command}, overprint {overprint}");
            }
        }
    }
}

/// A translucent overprinting brush draws the same before and after each expansion command, including when a mark
/// uses Multiply.
#[test]
fn an_overprinting_brush_matches_its_expanded_art() {
    use std::sync::Arc;

    use craft_geom::shapes;
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization};
    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::{Appearance, ColorMode, Document};
    use vectorcraft_render::{RenderOptions, Renderer};

    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let yellow = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
    let region = Rect::new(0.0, 0.0, 200.0, 200.0);
    let cases: [(BlendMode, &[bool]); 2] = [(BlendMode::Normal, &[false, true]), (BlendMode::Multiply, &[false])];
    let runs = cases.into_iter().flat_map(|case| brush_expansions().map(|expansion| (case, expansion)));
    for ((blend, previews), (command, params)) in runs {
        let mut s = session();
        let rect = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 180, "height": 180}));
        let rect = NodeId(rect["id"].as_u64().unwrap());
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.color_mode = ColorMode::Cmyk;
        doc.node_mut(rect).unwrap().appearance = Appearance::basic(cyan.clone(), Paint::None, 0.0).into();
        let backdrop = doc.clone();

        let line = run(&mut s, "shape.line", json!({"x1": 30, "y1": 100, "x2": 170, "y2": 100}));
        let line = NodeId(line["id"].as_u64().unwrap());
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut art = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 140.0, 20.0)), Appearance::basic(yellow.clone(), Paint::None, 0.0));
        art.blend = blend;
        let brush = Brush { name: "Bar".into(), kind: BrushKind::Art(ArtBrush { art, colorization: Colorization::None, ..Default::default() }) };
        vectorcraft_brush::store(doc, &[brush]);
        let line_art = doc.node_mut(line).unwrap();
        line_art.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
        let stroke = line_art.appearance.stroke_mut().unwrap();
        stroke.brush = Some("Bar".into());
        stroke.overprint = true;
        stroke.opacity = 0.5;
        run(&mut s, "select.set", json!({"ids": [line.0]}));
        let live = s.doc().unwrap().doc.clone();

        run(&mut s, command, params);
        let expanded = &s.doc().unwrap().doc;
        for &overprint_preview in previews {
            let opts = RenderOptions { background: Some([255; 4]), artboards: false, overprint_preview, ..Default::default() };
            let draw = |doc: &Document| Renderer::new().render_region_with(doc, region, 1.0, &opts);
            let before = draw(&live);
            let case = format!("{command}, {blend:?}, Overprint Preview {overprint_preview}");
            assert!(differing(&before, &draw(&backdrop), 2) > 0, "{case}: the stroke must draw");
            assert_eq!(differing(&before, &draw(expanded), 2), 0, "{case}");
        }
    }
}

/// Fills and strokes that become other art, the command for it, and its options.
fn replaced_items() -> [(&'static str, &'static str, Value); 6] {
    [
        ("a brush", "object.path.outlineStroke", json!({})),
        ("a brush that overprints", "object.expand", json!({"object": false})),
        ("a brush with a Multiply mark", "object.path.outlineStroke", json!({})),
        ("a gradient along the stroke", "object.expand", json!({"object": false})),
        ("a pattern", "object.expand", json!({"object": false, "stroke": false})),
        ("a gradient", "object.expand", json!({"object": false, "stroke": false})),
    ]
}

/// The fill or stroke that [`replaced_items`] names `item`. Its brush or pattern goes into `doc`.
fn replaced_item(doc: &mut vectorcraft_doc::Document, item: &str) -> vectorcraft_doc::AppearanceItem {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization};
    use vectorcraft_color::{BlendMode, Gradient, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::{Appearance, AppearanceItem, FillLayer, PatternDef, StrokeGradientMode, StrokeLayer};

    let yellow = |width, height| {
        let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 1.0, 0.0)), Paint::None, 0.0);
        Node::path(NodeId(0), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, width, height)), look)
    };
    let gradient = |gradient| Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    match item {
        "a gradient" => AppearanceItem::Fill(FillLayer::new(gradient(Gradient::default()))),
        "a gradient along the stroke" => {
            // One color: a mesh may mix two colors by other steps than the stroke.
            let stops = [0.0, 1.0].map(|at| GradientStop::new(at, Color::rgb(1.0, 1.0, 0.0))).to_vec();
            let mut stroke = StrokeLayer::new(gradient(Gradient::new(GradientKind::Linear, stops)), 20.0);
            stroke.gradient_mode = StrokeGradientMode::Along;
            AppearanceItem::Stroke(stroke)
        }
        "a pattern" => {
            let tile = Rect::new(0.0, 0.0, 20.0, 20.0);
            doc.patterns.push(PatternDef { tile, ..PatternDef::new("Squares", vec![yellow(10.0, 10.0).into()]) });
            AppearanceItem::Fill(FillLayer::new(Paint::Pattern { pattern: "Squares".into(), xf: craft_geom::Affine::IDENTITY }))
        }
        _ => {
            let mut art = yellow(140.0, 20.0);
            if item == "a brush with a Multiply mark" {
                art.blend = BlendMode::Multiply;
            }
            let kind = BrushKind::Art(ArtBrush { art, colorization: Colorization::None, ..Default::default() });
            vectorcraft_brush::store(doc, &[Brush { name: "Bar".into(), kind }]);
            let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
            stroke.brush = Some("Bar".into());
            stroke.overprint = item == "a brush that overprints";
            AppearanceItem::Stroke(stroke)
        }
    }
}

/// The shadows, glows and blurs of a fill or stroke with an opacity or blend mode draw the same over a colored
/// backdrop before and after Outline Stroke or Expand replaces that fill or stroke by other art.
#[test]
fn the_effects_of_a_translucent_or_blended_item_match_its_expanded_art() {
    use std::sync::Arc;

    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect};
    use vectorcraft_render::{RenderOptions, Renderer};

    let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
    let shadow = || effect("stylize.dropShadow", json!({"x": 6, "y": 6, "blur": 2, "opacity": 100, "mode": "multiply", "color": "#ff0080"}));
    let glow = || effect("stylize.outerGlow", json!({"blur": 4, "opacity": 100, "mode": "screen", "color": "#ff0000"}));
    let blur = || effect("blur.gaussian", json!({"radius": 3}));
    let lists = [
        ("shadow", vec![shadow()]),
        ("glow", vec![glow()]),
        ("blur", vec![blur()]),
        ("blur, shadow", vec![blur(), shadow()]),
        ("shadow, blur", vec![shadow(), blur()]),
    ];
    let looks = [(0.5, BlendMode::Normal), (1.0, BlendMode::Multiply)];
    let opts = RenderOptions { background: Some([255; 4]), artboards: false, ..Default::default() };
    let draw = |doc: &Document| Renderer::new().render_region_with(doc, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, &opts);
    let cases = looks.into_iter().flat_map(|look| lists.iter().map(move |list| (look, list)));
    for ((opacity, blend), (effects_name, effects)) in cases {
        for (name, command, params) in replaced_items() {
            let case = format!("{name}, {command}, opacity {opacity}, {blend:?}, {effects_name}");
            let mut s = session();
            let backdrop = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 180, "height": 180}));
            let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let blue = Paint::solid(Color::rgb(0.4, 0.8, 1.0));
            doc.node_mut(NodeId(backdrop["id"].as_u64().unwrap())).unwrap().appearance = Appearance::basic(blue, Paint::None, 0.0).into();
            let mut item = replaced_item(doc, name);
            let object = match &mut item {
                AppearanceItem::Fill(fill) => {
                    (fill.opacity, fill.blend) = (opacity, blend);
                    run(&mut s, "shape.rectangle", json!({"x": 30, "y": 80, "width": 140, "height": 40}))
                }
                AppearanceItem::Stroke(stroke) => {
                    (stroke.opacity, stroke.blend) = (opacity, blend);
                    run(&mut s, "shape.line", json!({"x1": 30, "y1": 100, "x2": 170, "y2": 100}))
                }
            };
            let object = NodeId(object["id"].as_u64().unwrap());
            let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            doc.node_mut(object).unwrap().appearance = Appearance { items: vec![item.clone()], ..Default::default() }.into();
            let without_effects = doc.clone();
            item.effects_mut().clone_from(effects);
            doc.node_mut(object).unwrap().appearance = Appearance { items: vec![item], ..Default::default() }.into();
            let before = draw(doc);
            assert!(differing(&before, &draw(&without_effects), 2) > 0, "{case}: the effects must draw");
            run(&mut s, "select.set", json!({"ids": [object.0]}));

            run(&mut s, command, params);

            assert_eq!(differing(&before, &draw(&s.doc().unwrap().doc), 2), 0, "{case}");
        }
    }
}

/// Outlining the strokes of a linked path set to Subtract in a compound shape gives one linked object set
/// to Subtract. The parts in it have neither, also those of the copies that a Transform effect with Scale
/// Strokes & Effects makes.
#[test]
fn outlined_strokes_keep_the_paths_link_and_compound_shape_mode_once() {
    use craft_geom::shapes;
    use vectorcraft_doc::{Appearance, Effect, ShapeMode};
    let copies = Effect { id: "distort.transform".into(), params: json!({"moveH": 60, "copies": 1, "strokes": true}), visible: true };
    for effects in [vec![], vec![copies]] {
        let mut d = vectorcraft_doc::Document::new(200.0, 200.0);
        let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 4.0);
        let mut path = Node::path(NodeId(1), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), look);
        path.appearance.effects = effects.clone();
        path.edit_attrs(|a| a.url = "https://example.com/button".into());
        path.extras_mut().shape_mode = ShapeMode::Subtract;

        let art = crate::cmd::pathops::try_outline_strokes(&mut d, &[], &path).unwrap().unwrap();

        let (mut parts, mut subtracted) = (0, vec![]);
        art.walk(&mut |n| {
            parts += usize::from(n.id != art.id);
            if n.extras().shape_mode == ShapeMode::Subtract {
                subtracted.push(n.id);
            }
        });
        assert!(parts >= 2, "{effects:?}: {parts}");
        assert_eq!(links_in(&art), [art.id], "{effects:?}");
        assert_eq!(subtracted, [art.id], "{effects:?}");
    }
}

/// The group that outlining the strokes of a path makes has all of the path's attributes and its slice
/// options. The copy of the path in it has only the data that tools read from a path itself.
#[test]
fn outlined_strokes_keep_slice_options_once_and_tool_data_on_the_copy() {
    use craft_geom::shapes;
    use vectorcraft_doc::{Appearance, Effect, ObjectAttributes, SliceOptions};
    let copies = Effect { id: "distort.transform".into(), params: json!({"moveH": 60, "copies": 1, "strokes": true}), visible: true };
    for effects in [vec![], vec![copies]] {
        let mut d = vectorcraft_doc::Document::new(200.0, 200.0);
        let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 4.0);
        let mut path = Node::path(NodeId(1), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), look);
        path.appearance.effects = effects.clone();
        let tool_data = vec![("vc-fold".to_owned(), "90".to_owned())];
        path.edit_attrs(|a| {
            a.url = "https://example.com/button".into();
            a.data = tool_data.clone();
        });
        path.extras_mut().slice = Some(Box::new(SliceOptions { alt: "Button".into(), ..Default::default() }));

        let art = crate::cmd::pathops::try_outline_strokes(&mut d, &[], &path).unwrap().unwrap();

        assert_eq!(art.extras().attrs, path.extras().attrs, "{effects:?}");
        assert_eq!(art.extras().slice, path.extras().slice, "{effects:?}");
        let (mut sliced, mut with_data) = (vec![], 0);
        art.walk(&mut |n| {
            sliced.extend(n.extras().slice.as_ref().map(|_| n.id));
            if let Some(attrs) = n.extras().attrs.as_deref().filter(|_| n.id != art.id) {
                assert_eq!(*attrs, ObjectAttributes { data: tool_data.clone(), ..Default::default() }, "{effects:?}");
                with_data += 1;
            }
        });
        assert_eq!(sliced, [art.id], "{effects:?}");
        assert!(with_data > 0, "{effects:?}: a copy of the path keeps the tool data");
    }
}

/// Create Outlines of linked type set to Subtract in a compound shape makes one group with the link, the
/// SVG id and the mode.
#[test]
fn outlined_type_keeps_its_link_and_compound_shape_mode() {
    use vectorcraft_doc::ShapeMode;
    let mut s = session();
    let square = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 150, "height": 80}))["id"].clone();
    let text = NodeId(run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "bo", "size": 36}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [square, text.0]}));
    run(&mut s, "object.compoundShape.make", json!({"mode": "subtract"}));
    link(&mut s, text);
    run(&mut s, "select.set", json!({"ids": [text.0]}));

    let ids = run(&mut s, "type.createOutlines", json!({}))["ids"].clone();

    assert_eq!(ids.as_array().unwrap().len(), 1, "{ids}");
    let made = NodeId(ids[0].as_u64().unwrap());
    let outlines = node(&s, made);
    assert_eq!(links_in(&s.doc().unwrap().doc.layers[0]), [made]);
    assert_eq!(outlines.extras().attrs.as_deref().and_then(|a| a.svg_id.as_deref()), Some("button"));
    assert_eq!(outlines.extras().shape_mode, ShapeMode::Subtract);
}

/// Create Outlines of linked type that clips a square and paints a fill and a stroke makes art for each
/// paint and for the clipping region. One of these objects has the link and the SVG id.
#[test]
fn outlined_clipping_type_keeps_one_link() {
    let mut s = session();
    let square = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 150, "height": 80}))["id"].clone();
    let text = NodeId(run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "bo", "size": 36}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [square, text.0]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    link(&mut s, text);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let vectorcraft_doc::NodeKind::Text(t) = &mut d.node_mut(text).unwrap().kind else { panic!("type") };
    for run in &mut t.runs {
        run.style.fill = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        run.style.stroke = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        run.style.stroke_width = 2.0;
    }
    run(&mut s, "select.set", json!({"ids": [text.0]}));

    let made = run(&mut s, "type.createOutlines", json!({}))["ids"].as_array().unwrap().len();

    assert!(made >= 3, "the fill, the stroke and the region: {made}");
    assert_eq!(links_in(&s.doc().unwrap().doc.layers[0]).len(), 1);
}

/// The compound shape paints its members' area with fills of its own, so Expand has no fill of theirs to
/// expand.
#[test]
fn expand_counts_no_gradient_fill_of_a_compound_shapes_member() {
    use vectorcraft_color::{Gradient, GradientPaint};
    let mut s = session();
    let ids = [20, 40].map(|x| run(&mut s, "shape.rectangle", json!({"x": x, "y": 20, "width": 40, "height": 40}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": ids}));
    let shape = run(&mut s, "object.compoundShape.make", json!({"mode": "subtract"}))["id"].as_u64().unwrap();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    d.node_mut(NodeId(ids[1])).unwrap().appearance.fill_mut().unwrap().paint = gradient;
    let before = node(&s, NodeId(shape));
    for selected in [shape, ids[1]] {
        run(&mut s, "select.set", json!({"ids": [selected]}));
        let info = run(&mut s, "object.expand.info", json!({}));
        assert_eq!((&info["fill"], &info["gradient"]), (&json!(false), &json!(false)), "{info}");
        s.execute("object.expand", &json!({"object": false, "stroke": false})).unwrap_err();
        assert_eq!(node(&s, NodeId(shape)), before);
    }
}

#[test]
fn expand_counts_symbol_gradient_fills_only_outside_compound_shapes() {
    use vectorcraft_color::{Gradient, GradientPaint};
    let mut s = session();
    let ids = [20, 40].map(|x| run(&mut s, "shape.rectangle", json!({"x": x, "y": 20, "width": 40, "height": 40}))["id"].as_u64().unwrap());
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let layer = d.layer_of(NodeId(ids[1])).unwrap();
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    d.node_mut(NodeId(ids[1])).unwrap().appearance.fill_mut().unwrap().paint = gradient;
    run(&mut s, "select.set", json!({"ids": [ids[1]]}));
    let inside = run(&mut s, "symbol.new", json!({"name": "Box"}))["id"].as_u64().unwrap();
    // A compound shape takes an instance in a group.
    run(&mut s, "select.set", json!({"ids": [inside]}));
    let group = run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [ids[0], group]}));
    run(&mut s, "object.compoundShape.make", json!({"mode": "subtract"}));
    run(&mut s, "select.set", json!({"ids": [inside]}));
    let info = run(&mut s, "object.expand.info", json!({}));
    assert!(info["symbolArt"].is_object(), "{info}");
    assert_eq!((&info["fill"], &info["gradient"]), (&json!(false), &json!(false)), "{info}");

    let outside = run(&mut s, "symbol.place", json!({"name": "Box", "parent": layer.0, "x": 120, "y": 20}))["id"].as_u64().unwrap();
    for command in ["object.arrange.bringToFront", "object.arrange.sendToBack"] {
        run(&mut s, "select.set", json!({"ids": [outside]}));
        run(&mut s, command, json!({}));
        run(&mut s, "select.set", json!({"ids": [inside, outside]}));
        let info = run(&mut s, "object.expand.info", json!({}));
        assert_eq!((&info["fill"], &info["gradient"]), (&json!(true), &json!(true)), "{info}");
    }
}

/// Groups the object to the document's nesting limit and returns the outermost group's ID.
fn nest_to_the_limit(s: &mut Session, id: NodeId) -> u64 {
    run(s, "select.set", json!({"ids": [id.0]}));
    let mut root = id.0;
    let refused = (0..=vectorcraft_doc::MAX_DEPTH).find_map(|_| match s.execute("object.group", &json!({})) {
        Ok(group) => {
            root = group["id"].as_u64().unwrap();
            None
        }
        Err(e) => Some(e.to_string()),
    });
    assert_eq!(refused.as_deref(), Some(TOO_DEEP), "grouping stops at the limit");
    root
}

/// An object in as many groups as a document may nest keeps the effects, type or fills whose art would go
/// deeper. Expand gives the reason as a warning when it changes other art, and as its error when it changes
/// nothing.
#[test]
fn expand_says_why_art_at_the_nesting_limit_stays() {
    use vectorcraft_color::{Gradient, GradientPaint};

    for kept in ["effects", "type", "gradient fills", "pattern fills"] {
        let mut s = session();
        let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
        run(&mut s, "object.pattern.make", json!({"ids": [dot], "name": "Dots", "width": 20, "height": 20, "edit": false}));
        let shape = json!({"x": 50, "y": 50, "width": 40, "height": 40});
        let deep = match kept {
            "type" => run(&mut s, "text.create", json!({"x": 50, "y": 90, "text": "Hi", "size": 24})),
            _ => run(&mut s, "shape.rectangle", shape),
        };
        let deep = NodeId(deep["id"].as_u64().unwrap());
        let paint = match kept {
            "gradient fills" => Some(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())))),
            "pattern fills" => Some(Paint::Pattern { pattern: "Dots".into(), xf: craft_geom::Affine::IDENTITY }),
            _ => None,
        };
        if let Some(paint) = paint {
            s.edit("Set fill", |d, _| {
                d.node_mut(deep).unwrap().appearance.fill_mut().unwrap().paint = paint;
                Ok(())
            })
            .unwrap();
        }
        if kept == "effects" {
            run(&mut s, "select.set", json!({"ids": [deep.0]}));
            run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": {"x": 5, "y": 5, "blur": 0}}));
        }
        let root = nest_to_the_limit(&mut s, deep);
        let nested = node(&s, deep).appearance;
        // A live shape that Expand makes a plain path.
        let other = run(&mut s, "shape.rectangle", json!({"x": 120, "y": 120, "width": 20, "height": 20}))["id"].as_u64().unwrap();

        run(&mut s, "select.set", json!({"ids": [root, other]}));
        let reply = run(&mut s, "object.expand", json!({"stroke": false}));
        let warnings = reply["warningDetails"].as_array().unwrap();
        assert_eq!(warnings.len(), 1, "{kept}: {reply}");
        let warning = warnings[0].as_str().unwrap();
        assert!(warning.contains(kept) && warning.ends_with(TOO_DEEP), "{kept}: {warning}");
        assert_eq!(node(&s, deep).appearance, nested, "{kept}");
        assert!(matches!(node(&s, NodeId(other)).kind, vectorcraft_doc::NodeKind::Path { live: None, .. }), "{kept}");

        run(&mut s, "select.set", json!({"ids": [root, other]}));
        let before = s.doc().unwrap().doc.clone();
        let error = s.execute("object.expand", &json!({"stroke": false})).unwrap_err();
        assert_eq!(error.to_string(), TOO_DEEP, "{kept}");
        assert_eq!(s.doc().unwrap().doc.layers, before.layers, "{kept}");
    }
}

/// A gradient fill at the nesting limit stays in place while Expand turns a shallow pattern fill into tiles.
#[test]
fn expand_keeps_a_deep_gradient_and_expands_a_shallow_pattern() {
    use vectorcraft_color::{Gradient, GradientPaint};

    let mut s = session();
    let dot = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    run(&mut s, "object.pattern.make", json!({"ids": [dot], "name": "Dots", "width": 20, "height": 20, "edit": false}));
    let [deep, shallow] =
        [50, 120].map(|x| NodeId(run(&mut s, "shape.rectangle", json!({"x": x, "y": 50, "width": 40, "height": 40}))["id"].as_u64().unwrap()));
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let pattern = Paint::Pattern { pattern: "Dots".into(), xf: craft_geom::Affine::IDENTITY };
    s.edit("Set fills", |d, _| {
        d.node_mut(deep).unwrap().appearance.fill_mut().unwrap().paint = gradient.clone();
        d.node_mut(shallow).unwrap().appearance.fill_mut().unwrap().paint = pattern;
        Ok(())
    })
    .unwrap();
    let root = nest_to_the_limit(&mut s, deep);
    run(&mut s, "select.set", json!({"ids": [root, shallow.0]}));

    let reply = run(&mut s, "object.expand", json!({"object": false, "stroke": false}));
    assert_eq!(node(&s, deep).appearance.fill().unwrap().paint, gradient);
    let ids = reply["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 2, "{reply}");
    assert!(ids.contains(&json!(root)), "{reply}");
    let replacement = ids.iter().map(|id| id.as_u64().unwrap()).find(|&id| id != root).unwrap();
    let art = node(&s, NodeId(replacement));
    assert!(matches!(art.kind, vectorcraft_doc::NodeKind::Group { .. }));
    assert!(!art.children().unwrap().is_empty());
    art.walk(&mut |n| {
        for item in &n.appearance.items {
            assert!(!matches!(item.paint(), Paint::Pattern { .. }));
        }
    });
    let warnings = reply["warningDetails"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{reply}");
    let warning = warnings[0].as_str().unwrap();
    assert!(warning.contains("gradient fills") && warning.ends_with(TOO_DEEP), "{warning}");
}

/// The art that Break Link leaves of a linked symbol instance has the instance's link. Art with a link of
/// its own keeps that one, in a group with the instance's.
#[test]
fn the_art_of_a_linked_instance_keeps_the_instances_link() {
    for own in [false, true] {
        let mut s = session();
        let id = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40}))["id"].clone();
        run(&mut s, "select.set", json!({"ids": [id]}));
        let inst = NodeId(run(&mut s, "symbol.new", json!({"name": "Box"}))["id"].as_u64().unwrap());
        if own {
            let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            std::sync::Arc::make_mut(&mut d.symbols[0].art).edit_attrs(|a| a.url = "https://example.com/art".into());
        }
        link(&mut s, inst);
        run(&mut s, "select.set", json!({"ids": [inst.0]}));

        run(&mut s, "symbol.breakLink", json!({}));

        let mut urls = vec![];
        s.doc().unwrap().doc.layers[0].walk(&mut |n| urls.extend(n.url().map(str::to_owned)));
        let expected: &[&str] = if own { &["https://example.com/button", "https://example.com/art"] } else { &["https://example.com/button"] };
        assert_eq!(urls, expected, "own link: {own}");
    }
}
