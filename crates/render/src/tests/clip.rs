//! Clip groups clip by any clipping path (M3.26): compound holes, even-odd fills, the union of a
//! group's members, text outlines; with nothing to clip by the clipped art is hidden.

use crate::*;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle};
use vectorcraft_geom::{PathData, Point, SubPath, shapes};

const BLACK: [u8; 4] = [0, 0, 0, 255];
const CLEAR: [u8; 4] = [0, 0, 0, 0];

fn path(d: &mut Document, p: PathData, rule: FillRule) -> Arc<Node> {
    let mut n = Node::path(d.alloc_id(), p, Appearance::basic(Paint::None, Paint::None, 0.0));
    if let NodeKind::Path { rule: r, .. } = &mut n.kind {
        *r = rule;
    }
    Arc::new(n)
}

fn rect(r: Rect) -> PathData {
    shapes::rectangle(r)
}

/// `clip` clipping a black square over the whole 100×100 canvas, rendered transparent.
fn clipped(mut d: Document, clip: Arc<Node>) -> Rendered {
    let art = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let g = Node::new(d.alloc_id(), NodeKind::Group { children: vec![clip, Arc::new(art)], clip: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, g).unwrap();
    Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default())
}

#[test]
fn compound_clip_keeps_its_hole() {
    let mut d = Document::new(100.0, 100.0);
    let (outer, inner) = (rect(Rect::new(10.0, 10.0, 90.0, 90.0)), rect(Rect::new(35.0, 35.0, 65.0, 65.0)));
    let children = vec![path(&mut d, outer, FillRule::NonZero), path(&mut d, inner, FillRule::NonZero)];
    let donut = Arc::new(Node::new(d.alloc_id(), NodeKind::Compound { children, rule: FillRule::EvenOdd }));
    let r = clipped(d, donut);
    assert_eq!(r.pixel(20, 50), BLACK, "the ring");
    assert_eq!(r.pixel(50, 50), CLEAR, "the hole stays transparent");
    assert_eq!(r.pixel(5, 5), CLEAR);
}

#[test]
fn even_odd_star_clips_with_an_empty_centre() {
    let mut d = Document::new(100.0, 100.0);
    // A pentagram drawn in one stroke: its centre pentagon is outside under even-odd.
    let pts: Vec<Point> = (0..5)
        .map(|k| {
            let a = (k * 2 % 5) as f64 * std::f64::consts::TAU / 5.0 - std::f64::consts::FRAC_PI_2;
            Point::new(50.0 + 48.0 * a.cos(), 52.0 + 48.0 * a.sin())
        })
        .collect();
    let star = path(&mut d, PathData::single(SubPath::polyline(&pts, true)), FillRule::EvenOdd);
    let r = clipped(d, star);
    assert_eq!(r.pixel(50, 52), CLEAR, "the centre is empty");
    assert_eq!(r.pixel(50, 12), BLACK, "a point");
}

#[test]
fn group_clip_is_the_union_of_its_members() {
    let mut d = Document::new(100.0, 100.0);
    // Opposite windings: a plain concatenation would cancel out where they overlap.
    let mut b = rect(Rect::new(40.0, 0.0, 100.0, 50.0));
    b.reverse();
    let members = vec![path(&mut d, rect(Rect::new(0.0, 0.0, 60.0, 50.0)), FillRule::NonZero), path(&mut d, b, FillRule::NonZero)];
    let g = Arc::new(Node::group(d.alloc_id(), members));
    let r = clipped(d, g);
    for x in [20, 50, 80] {
        assert_eq!(r.pixel(x, 25), BLACK, "x = {x}");
    }
    assert_eq!(r.pixel(50, 75), CLEAR);
}

#[test]
fn text_clips_by_its_glyph_outlines() {
    let mut d = Document::new(100.0, 100.0);
    let t = vectorcraft_doc::TextObject::point(Point::new(5.0, 80.0), "O", CharStyle { size: 90.0, ..CharStyle::default() });
    let text = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))));
    let b = text.geometric_bounds().unwrap();
    let r = clipped(d, text);
    let cy = ((b.y0 + b.y1) / 2.0) as u32;
    // Across the middle of the "O": clear, ring, the counter (clear), ring, clear.
    let row: Vec<bool> = (0..100).map(|x| r.pixel(x, cy)[3] > 128).collect();
    let runs = row.windows(2).filter(|w| w[0] != w[1]).count();
    assert_eq!(runs, 4, "two ring crossings with the counter between: {row:?}");
}

#[test]
fn nothing_to_clip_by_hides_the_art() {
    let mut d = Document::new(100.0, 100.0);
    let empty = Arc::new(Node::group(d.alloc_id(), vec![]));
    let r = clipped(d, empty);
    assert_eq!(r.pixel(50, 50), CLEAR);
}

#[test]
fn the_clipping_paths_geometry_effects_shape_the_clip() {
    // A Transform effect moving the left half 50 pt right: the right half shows instead.
    let mut d = Document::new(100.0, 100.0);
    let mut clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    clip.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 50}), visible: true });
    let r = clipped(d, Arc::new(clip));
    assert_eq!(r.pixel(25, 50), CLEAR, "the clipping path's own place");
    assert_eq!(r.pixel(75, 50), BLACK, "where its effect moves it");
}

#[test]
fn a_view_of_only_the_moved_clip_draws_the_clipped_art() {
    // The clipping path covers x 0 to 50 and its Transform effect moves it to x 50 to 100; the
    // view shows x 60 to 100, past the clipping path's own shape.
    let mut d = Document::new(100.0, 100.0);
    let mut clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    clip.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 50}), visible: true });
    let art = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let members = vec![Arc::new(clip), Arc::new(art)];
    let g = Node::new(d.alloc_id(), NodeKind::Group { children: members.clone(), clip: true });
    // The same in a sublayer that clips by its first object.
    let mut sublayer = (*d.layers[0]).clone();
    sublayer.id = d.alloc_id();
    if let NodeKind::Layer { children, clip, .. } = &mut sublayer.kind {
        (*children, *clip) = (members, true);
    }
    for clipping in [g, sublayer] {
        let mut d = d.clone();
        let l = d.layers[0].id;
        d.insert(Some(l), 0, clipping).unwrap();
        let r = Renderer::new().render(&d, 40, 100, Affine::translate((-60.0, 0.0)), &RenderOptions::default());
        assert_eq!(r.pixel(20, 50), BLACK, "x 80, inside the moved clip");
    }
}

#[test]
fn a_view_of_only_the_moved_clip_draws_a_clip_group_with_its_own_appearance() {
    // As above, with the Transform effect on the clipping path itself or on its fill, and the clip
    // group with an effect of its own: a Drop Shadow, or a Transform that moves nothing.
    let moved = || vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 50}), visible: true };
    let shadow = vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 0, "y": 6, "blur": 0, "opacity": 100}),
        visible: true,
    };
    let still = vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveV": 0}), visible: true };
    for on_fill in [false, true] {
        for own in [shadow.clone(), still.clone()] {
            let mut d = Document::new(100.0, 100.0);
            let mut clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
            match clip.appearance.items.iter_mut().find_map(|i| match i {
                vectorcraft_doc::AppearanceItem::Fill(f) if on_fill => Some(f),
                _ => None,
            }) {
                Some(f) => f.effects.push(moved()),
                None => clip.appearance.effects.push(moved()),
            }
            let art =
                Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            let mut g = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
            g.appearance.effects.push(own.clone());
            let l = d.layers[0].id;
            d.insert(Some(l), 0, g).unwrap();
            let what = format!("effect on the fill: {on_fill}, group effect {}", own.id);
            let whole = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
            assert_eq!(whole.pixel(80, 50), BLACK, "the whole canvas ({what})");
            let r = Renderer::new().render(&d, 40, 100, Affine::translate((-60.0, 0.0)), &RenderOptions::default());
            assert_eq!(r.pixel(20, 50), BLACK, "x 80, inside the moved clip ({what})");
        }
    }
}

#[test]
fn a_pathfinder_outline_reaches_past_a_fill_only_rectangle_on_every_side() {
    let mut d = Document::new(100.0, 100.0);
    let rectangle =
        Node::path(d.alloc_id(), rect(Rect::new(20.0, 20.0, 80.0, 80.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let geometry = rectangle.geometric_bounds().unwrap();
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(rectangle)]);
    group.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.outline".into(), params: serde_json::json!({}), visible: true });
    let painted = crate::painted_bounds(&d, &group);
    assert!(
        painted.is_some_and(|b| b.x0 < geometry.x0 && b.y0 < geometry.y0 && b.x1 > geometry.x1 && b.y1 > geometry.y1),
        "Outline's stroke is centered on the filled rectangle's edge and reaches past its geometric bounds on every side: {painted:?}, {geometry:?}"
    );
}

#[test]
fn a_view_of_only_the_art_a_clip_hides_draws_a_pathfinder_result_made_from_it() {
    // A group whose Add effect unites a clip group: the clipping path covers x 0 to 50 and the art
    // it clips x 0 to 100. Add takes every member, the hidden art included, so the result covers
    // x 0 to 100. The view shows x 60 to 100, only the art the clip hides.
    let shadow = vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 0, "y": 6, "blur": 0, "opacity": 100}),
        visible: true,
    };
    for outer in [None, Some(shadow)] {
        let mut d = Document::new(100.0, 100.0);
        let clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        let art = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
        let mut united = Node::group(d.alloc_id(), vec![Arc::new(clipped)]);
        united.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
        // The same inside a group with a Drop Shadow, which is measured by its evaluated members.
        let top = match &outer {
            Some(e) => {
                let mut g = Node::group(d.alloc_id(), vec![Arc::new(united)]);
                g.appearance.effects.push(e.clone());
                g
            }
            None => united,
        };
        let l = d.layers[0].id;
        d.insert(Some(l), 0, top).unwrap();
        let what = if outer.is_some() { "in a group with a Drop Shadow" } else { "on its own" };
        let whole = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
        assert_eq!(whole.pixel(80, 50), BLACK, "the whole canvas draws the result over the hidden art ({what})");
        let r = Renderer::new().render(&d, 40, 100, Affine::translate((-60.0, 0.0)), &RenderOptions::default());
        assert_eq!(r.pixel(20, 50), BLACK, "x 80, where only the result over the hidden art shows ({what})");
        let top = d.layers[0].children().unwrap()[0].clone();
        let symbols = d.symbol_boxes();
        let reaches = |b: Option<Rect>| b.is_some_and(|b| b.x1 >= 100.0);
        assert!(reaches(painted_bounds(&d, &top)), "the painted bounds take in the result ({what}): {:?}", painted_bounds(&d, &top));
        assert!(reaches(effect_bounds(&symbols, &top)), "the effect bounds take in the result ({what}): {:?}", effect_bounds(&symbols, &top));
        let layer = d.layers[0].clone();
        assert!(reaches(Renderer::new().effect_bounds(&symbols, &layer)), "a renderer's effect bounds take in the result ({what})");
    }
}

/// A group whose Add effect unites a clip group: the clipping path covers x 0 to 50 and the black
/// art it clips x 0 to `width`, so the result covers x 0 to `width`.
fn add_over_clip(d: &mut Document, width: f64) -> Node {
    let clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    let art = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, width, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
    let mut united = Node::group(d.alloc_id(), vec![Arc::new(clipped)]);
    united.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
    united
}

#[test]
fn rasterize_and_export_bounds_take_in_a_pathfinder_result_past_a_clip() {
    let reaches = |b: Option<Rect>| b.is_some_and(|b| b.x1 >= 100.0);
    let mut d = Document::new(100.0, 100.0);
    let united = add_over_clip(&mut d, 100.0);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, united).unwrap();
    let top = d.layers[0].children().unwrap()[0].clone();
    let symbols = d.symbol_boxes();
    let drawn = crate::bounds::drawn_bounds(&d, &top);
    assert!(reaches(drawn), "Rasterize's bounds take in the result over the hidden art: {drawn:?}");
    let exported = crate::encode::drawn_bounds(&symbols, &top);
    assert!(reaches(exported), "an export's bounds of the group take in the result: {exported:?}");
    let art = crate::encode::art_bounds(&d);
    assert!(reaches(art), "an export's art bounds take in the result: {art:?}");

    // The same Add effect on a layer that holds the clip group.
    let mut d = Document::new(100.0, 100.0);
    let NodeKind::Group { children, .. } = add_over_clip(&mut d, 100.0).kind else { panic!("a group") };
    let l = d.layers[0].id;
    d.insert(Some(l), 0, Arc::unwrap_or_clone(children[0].clone())).unwrap();
    Arc::make_mut(&mut d.layers[0]).appearance.effects.push(vectorcraft_doc::Effect {
        id: "pathfinder.add".into(),
        params: serde_json::json!({}),
        visible: true,
    });
    let whole = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(whole.pixel(80, 50), BLACK, "the layer's result draws over the hidden art");
    let art = crate::encode::art_bounds(&d);
    assert!(reaches(art), "an export's art bounds take in the layer's result: {art:?}");
    let on = Renderer::new().art_bounds_on(&d, Rect::new(0.0, 0.0, 100.0, 100.0));
    assert!(reaches(on), "the art bounds on an artboard take in the layer's result: {on:?}");
}

#[test]
fn rasterize_and_export_bounds_take_in_a_pathfinder_result_past_a_symbols_clip() {
    let mut d = Document::new(100.0, 100.0);
    let art = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let right = art.geometric_bounds().unwrap().x1;
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Wide".into(), art: Arc::new(art) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Wide".into(), xf: Affine::IDENTITY });
    let clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(instance)], clip: true });
    let mut united = Node::group(d.alloc_id(), vec![Arc::new(clipped)]);
    united.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, united).unwrap();
    let whole = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(whole.pixel(80, 50), BLACK, "the result draws the symbol art past the clip");
    let top = &d.layers[0].children().unwrap()[0];
    let symbols = d.symbol_boxes();
    let reaches = |b: Option<Rect>| b.is_some_and(|b| b.x1 >= right);
    let drawn = crate::bounds::drawn_bounds(&d, top);
    assert!(reaches(drawn), "Rasterize's bounds reach the symbol art's right edge: {drawn:?}");
    let exported = crate::encode::drawn_bounds(&symbols, top);
    assert!(reaches(exported), "export bounds reach the symbol art's right edge: {exported:?}");
    let effects = effect_bounds(&symbols, top);
    assert!(reaches(effects), "effect bounds reach the symbol art's right edge: {effects:?}");

    let mut renderer = Renderer::new();
    let first = renderer.art_bounds_on(&d, Rect::new(60.0, 0.0, 90.0, 100.0));
    assert!(reaches(first), "artboard bounds reach the symbol art's right edge: {first:?}");
    let evaluated = renderer.live.evaluated;
    assert!(evaluated > 0, "the first artboard evaluates the Pathfinder group");
    let second = renderer.art_bounds_on(&d, Rect::new(70.0, 0.0, 100.0, 100.0));
    assert!(reaches(second), "another artboard measures the same result: {second:?}");
    assert_eq!(renderer.live.evaluated, evaluated, "another artboard reuses the Pathfinder result");
}

#[test]
fn export_bounds_of_a_pathfinder_group_leave_out_hidden_members() {
    let mut d = Document::new(100.0, 100.0);
    let mut united = add_over_clip(&mut d, 100.0);
    let visible = united.children().unwrap()[0].children().unwrap()[1].clone();
    let mut hidden =
        Node::path(d.alloc_id(), rect(Rect::new(500.0, 0.0, 600.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    hidden.visible = false;
    let NodeKind::Group { children, .. } = &mut united.kind else { panic!("a group") };
    *children = vec![visible, Arc::new(hidden)];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, united).unwrap();
    let top = &d.layers[0].children().unwrap()[0];
    let exported = crate::encode::drawn_bounds(&d.symbol_boxes(), top);
    assert!(exported.is_some_and(|b| b.x1 <= 100.0), "the group's export bounds leave out the distant hidden rectangle: {exported:?}");
    let art = crate::encode::art_bounds(&d);
    assert!(art.is_some_and(|b| b.x1 <= 100.0), "the document's export bounds leave out the distant hidden rectangle: {art:?}");
}

#[test]
fn artboard_bounds_test_a_pathfinder_layers_members_and_result_pieces_separately() {
    let mut d = Document::new(600.0, 100.0);
    let l = d.layers[0].id;
    for (i, x) in [0.0, 500.0].into_iter().enumerate() {
        let r = Node::path(d.alloc_id(), rect(Rect::new(x, 0.0, x + 50.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.insert(Some(l), i, r).unwrap();
    }
    // Divide leaves the two rectangles as two pieces.
    Arc::make_mut(&mut d.layers[0]).appearance.effects.push(vectorcraft_doc::Effect {
        id: "pathfinder.divide".into(),
        params: serde_json::json!({}),
        visible: true,
    });
    let mut renderer = Renderer::new();
    let gap = renderer.art_bounds_on(&d, Rect::new(200.0, 0.0, 300.0, 100.0));
    assert!(gap.is_none(), "an artboard in the gap between the layer's members has no art bounds: {gap:?}");
    let first = renderer.art_bounds_on(&d, Rect::new(0.0, 0.0, 50.0, 100.0));
    assert!(first.is_some_and(|b| b.x1 <= 100.0), "an artboard over the first rectangle leaves out the distant second rectangle: {first:?}");
}

#[test]
fn artboard_bounds_test_a_transformed_pathfinder_layers_members_and_result_pieces_separately() {
    let mut d = Document::new(600.0, 100.0);
    let l = d.layers[0].id;
    for (i, (x0, x1)) in [(0.0, 50.0), (500.0, 600.0)].into_iter().enumerate() {
        let r = Node::path(d.alloc_id(), rect(Rect::new(x0, 0.0, x1, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.insert(Some(l), i, r).unwrap();
    }
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 30}),
        visible: true,
    });
    let mut renderer = Renderer::new();
    let gap = renderer.art_bounds_on(&d, Rect::new(200.0, 0.0, 300.0, 100.0));
    assert!(gap.is_none(), "an artboard in the gap between the layer's pieces has no art bounds: {gap:?}");
    let first = renderer.art_bounds_on(&d, Rect::new(0.0, 0.0, 50.0, 100.0));
    assert!(first.is_some_and(|b| b.x1 <= 100.0), "an artboard over the first rectangle leaves out the distant second rectangle: {first:?}");
    let below = renderer.art_bounds_on(&d, Rect::new(0.0, 110.0, 50.0, 200.0));
    assert!(
        below.is_some_and(|b| b.x1 <= 100.0 && (b.y1 - 130.0).abs() < 1e-6),
        "an artboard over only the moved part of the first piece takes in that piece where the layer draws it: {below:?}"
    );
}

#[test]
fn artboard_bounds_test_a_copied_pathfinder_layers_members_and_result_pieces_separately() {
    let mut d = Document::new(600.0, 300.0);
    let l = d.layers[0].id;
    for (i, (x0, x1)) in [(0.0, 50.0), (500.0, 600.0)].into_iter().enumerate() {
        let r = Node::path(d.alloc_id(), rect(Rect::new(x0, 0.0, x1, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.insert(Some(l), i, r).unwrap();
    }
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 200, "copies": 1}),
        visible: true,
    });
    let gap_rect = Rect::new(200.0, 0.0, 300.0, 300.0);
    let copy_rect = Rect::new(0.0, 200.0, 50.0, 300.0);
    let gap = crate::encode::art_bounds_on(&d, gap_rect);
    assert!(gap.is_none(), "an artboard between the original and copied pieces has no art bounds: {gap:?}");
    let first_copy = crate::encode::art_bounds_on(&d, copy_rect);
    assert!(
        first_copy.is_some_and(|b| b.x1 <= 100.0 && b.y0 >= 200.0),
        "an artboard over the first rectangle's copy takes in only that copy: {first_copy:?}"
    );
    let mut renderer = Renderer::new();
    let gap = renderer.art_bounds_on(&d, gap_rect);
    assert!(gap.is_none(), "the renderer finds no art bounds between the original and copied pieces: {gap:?}");
    let first_copy = renderer.art_bounds_on(&d, copy_rect);
    assert!(first_copy.is_some_and(|b| b.x1 <= 100.0 && b.y0 >= 200.0), "the renderer takes in only the first rectangle's copy: {first_copy:?}");
}

#[test]
fn artboard_bounds_test_a_copied_pathfinder_sublayers_members_and_result_pieces_separately() {
    let mut d = Document::new(600.0, 320.0);
    let l = d.layers[0].id;
    let mut sublayer = Node::layer(d.alloc_id(), "Sublayer", vectorcraft_doc::LayerColor::Preset(1));
    let sub = sublayer.id;
    sublayer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
    sublayer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 200, "copies": 1}),
        visible: true,
    });
    d.insert(Some(l), 0, sublayer).unwrap();
    for (i, (x0, x1)) in [(0.0, 50.0), (500.0, 600.0)].into_iter().enumerate() {
        let r = Node::path(d.alloc_id(), rect(Rect::new(x0, 0.0, x1, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.insert(Some(sub), i, r).unwrap();
    }
    let layer = Arc::make_mut(&mut d.layers[0]);
    // Trap keeps the sublayer, and the outer Transform moves its evaluated placement groups.
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 10}),
        visible: true,
    });
    let gap_rect = Rect::new(200.0, 0.0, 300.0, 320.0);
    let copy_rect = Rect::new(0.0, 210.0, 50.0, 310.0);
    let only_first_copy = |b: Rect| b.x0 >= copy_rect.x0 && b.x1 <= copy_rect.x1 && b.y0 >= copy_rect.y0 && b.y1 <= copy_rect.y1;
    let gap = crate::encode::art_bounds_on(&d, gap_rect);
    assert!(gap.is_none(), "an artboard between the sublayer's original and copied pieces has no art bounds: {gap:?}");
    let first_copy = crate::encode::art_bounds_on(&d, copy_rect);
    assert!(first_copy.is_some_and(only_first_copy), "an artboard over the first rectangle's copy takes in only that copy: {first_copy:?}");
    let mut renderer = Renderer::new();
    let gap = renderer.art_bounds_on(&d, gap_rect);
    assert!(gap.is_none(), "the renderer finds no art bounds between the sublayer's original and copied pieces: {gap:?}");
    let first_copy = renderer.art_bounds_on(&d, copy_rect);
    assert!(first_copy.is_some_and(only_first_copy), "the renderer takes in only the first rectangle's copy: {first_copy:?}");
}

#[test]
fn artboard_bounds_leave_out_unpainted_divide_pieces_in_a_moved_evaluated_sublayer() {
    let mut d = Document::new(400.0, 300.0);
    let NodeKind::Group { children, .. } = add_over_clip(&mut d, 50.0).kind else { panic!("a group") };
    let mut clipped = Arc::unwrap_or_clone(children[0].clone());
    let unpainted = path(&mut d, rect(Rect::new(300.0, 0.0, 350.0, 100.0)), FillRule::NonZero);
    clipped.children_mut().unwrap().push(unpainted);
    let mut sublayer = Node::layer(d.alloc_id(), "Sublayer", vectorcraft_doc::LayerColor::Preset(1));
    let sub = sublayer.id;
    sublayer.children_mut().unwrap().push(Arc::new(clipped));
    sublayer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, sublayer).unwrap();
    let layer = Arc::make_mut(&mut d.layers[0]);
    // Trap retains the sublayer, and Transform moves its evaluated Divide pieces.
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 200}),
        visible: true,
    });
    let art = crate::effects::evaluate_container(Some(&d), &d.layers[0]).unwrap();
    let evaluated = art.children().unwrap().iter().find(|c| c.id == sub).unwrap();
    assert!(matches!(evaluated.kind, NodeKind::Layer { template: false, clip: false, .. }) && evaluated.visible);
    assert!(!crate::effects::has_pathfinder(evaluated), "the retained sublayer's Divide is already evaluated");
    let empty_rect = Rect::new(280.0, 200.0, 380.0, 300.0);
    let inside_board = |b: Rect| b.x0 >= empty_rect.x0 && b.x1 <= empty_rect.x1 && b.y0 >= empty_rect.y0 && b.y1 <= empty_rect.y1;
    assert!(
        evaluated.children().unwrap().iter().any(|c| !crate::bounds::result_piece_paints(c) && c.geometric_bounds().is_some_and(inside_board)),
        "the evaluated sublayer retains an unpainted piece inside the moved artboard"
    );
    let on = crate::encode::art_bounds_on(&d, empty_rect);
    assert!(on.is_none(), "an artboard over only the sublayer's moved unpainted Divide piece has no art bounds: {on:?}");
    let on = Renderer::new().art_bounds_on(&d, empty_rect);
    assert!(on.is_none(), "the renderer leaves out the sublayer's moved unpainted Divide piece: {on:?}");
}

#[test]
fn artboard_bounds_leave_out_unpainted_divide_pieces_in_a_moved_evaluated_group() {
    let mut d = Document::new(400.0, 300.0);
    let NodeKind::Group { children, .. } = add_over_clip(&mut d, 50.0).kind else { panic!("a group") };
    let mut clipped = Arc::unwrap_or_clone(children[0].clone());
    let unpainted = path(&mut d, rect(Rect::new(300.0, 0.0, 350.0, 100.0)), FillRule::NonZero);
    clipped.children_mut().unwrap().push(unpainted);
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(clipped)]);
    let g = group.id;
    group.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
    let l = d.layers[0].id;
    d.insert(Some(l), 0, group).unwrap();
    let layer = Arc::make_mut(&mut d.layers[0]);
    // Trap retains the group, and Transform moves its evaluated Divide pieces.
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 200}),
        visible: true,
    });
    let art = crate::effects::evaluate_container(Some(&d), &d.layers[0]).unwrap();
    let evaluated = art.children().unwrap().iter().find(|c| c.id == g).unwrap();
    assert!(matches!(evaluated.kind, NodeKind::Group { clip: false, .. }) && evaluated.visible);
    assert_ne!(evaluated.id, art.id, "the retained group is an authored object");
    assert!(!crate::effects::has_pathfinder(evaluated), "the retained group's Divide is already evaluated");
    assert!(!crate::fx::has_object_fx(evaluated), "the retained group has no remaining object effects");
    let empty_rect = Rect::new(280.0, 200.0, 380.0, 300.0);
    let inside_board = |b: Rect| b.x0 >= empty_rect.x0 && b.x1 <= empty_rect.x1 && b.y0 >= empty_rect.y0 && b.y1 <= empty_rect.y1;
    assert!(
        evaluated.children().unwrap().iter().any(|c| !crate::bounds::result_piece_paints(c) && c.geometric_bounds().is_some_and(inside_board)),
        "the evaluated group retains an unpainted piece inside the moved artboard"
    );
    let on = crate::encode::art_bounds_on(&d, empty_rect);
    assert!(on.is_none(), "an artboard over only the group's moved unpainted Divide piece has no art bounds: {on:?}");
    let mut renderer = Renderer::new();
    let on = renderer.art_bounds_on(&d, empty_rect);
    assert!(on.is_none(), "the renderer leaves out the group's moved unpainted Divide piece: {on:?}");
    let painted_rect = Rect::new(0.0, 200.0, 50.0, 300.0);
    let excludes_unpainted = |b: Rect| b.x1 < empty_rect.x0 && b.y0 >= painted_rect.y0 - 1e-6 && b.y1 > painted_rect.y0;
    let on = crate::encode::art_bounds_on(&d, painted_rect);
    assert!(on.is_some_and(excludes_unpainted), "the painted group's bounds leave out its distant unpainted piece: {on:?}");
    let on = renderer.art_bounds_on(&d, painted_rect);
    assert!(on.is_some_and(excludes_unpainted), "the renderer keeps only the painted group's bounds: {on:?}");
}

#[test]
fn artboard_bounds_include_a_moved_retained_sublayers_own_fill() {
    let mut d = Document::new(400.0, 300.0);
    let mut sublayer = Node::layer(d.alloc_id(), "Sublayer", vectorcraft_doc::LayerColor::Preset(1));
    sublayer.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK))));
    let unpainted = path(&mut d, rect(Rect::new(20.0, 0.0, 70.0, 100.0)), FillRule::NonZero);
    sublayer.children_mut().unwrap().push(unpainted);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, sublayer).unwrap();
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 200}),
        visible: true,
    });
    let board = Rect::new(20.0, 200.0, 70.0, 300.0);
    let covers_moved_path = |b: Rect| b.x0 <= board.x0 && b.x1 >= board.x1 && b.y0 <= board.y0 && b.y1 >= board.y1;
    let on = crate::encode::art_bounds_on(&d, board);
    assert!(on.is_some_and(covers_moved_path), "the sublayer's own fill gives the moved path art bounds: {on:?}");
    let on = Renderer::new().art_bounds_on(&d, board);
    assert!(on.is_some_and(covers_moved_path), "the renderer includes the moved path painted by the sublayer's own fill: {on:?}");
}

#[test]
fn artboard_bounds_leave_a_transformed_pathfinder_layers_gap_empty_with_a_color_adjustment() {
    let mut d = Document::new(600.0, 100.0);
    let l = d.layers[0].id;
    for (i, (x0, x1)) in [(0.0, 50.0), (500.0, 600.0)].into_iter().enumerate() {
        let r = Node::path(d.alloc_id(), rect(Rect::new(x0, 0.0, x1, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.insert(Some(l), i, r).unwrap();
    }
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 30}),
        visible: true,
    });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "adjust.brightnessContrast".into(),
        params: serde_json::json!({"brightness": 50, "contrast": 0}),
        visible: true,
    });
    let board = Rect::new(200.0, 0.0, 300.0, 100.0);
    let gap = crate::encode::art_bounds_on(&d, board);
    assert!(gap.is_none(), "the color adjustment leaves the gap between the layer's pieces empty: {gap:?}");
    let gap = Renderer::new().art_bounds_on(&d, board);
    assert!(gap.is_none(), "the renderer also leaves the gap between the layer's pieces empty: {gap:?}");
}

#[test]
fn artboard_bounds_reuse_a_transformed_pathfinder_layers_pieces() {
    let mut d = Document::new(600.0, 100.0);
    let l = d.layers[0].id;
    for (i, (x0, x1)) in [(0.0, 50.0), (500.0, 600.0)].into_iter().enumerate() {
        let r = Node::path(d.alloc_id(), rect(Rect::new(x0, 0.0, x1, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.insert(Some(l), i, r).unwrap();
    }
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.divide".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 30}),
        visible: true,
    });
    let first_board = Rect::new(0.0, 110.0, 50.0, 200.0);
    let second_board = Rect::new(500.0, 110.0, 600.0, 200.0);
    let mut renderer = Renderer::new();
    let revisions = || (vectorcraft_doc::placed_document::reads_revision(), vectorcraft_text::layout_inputs(), crate::effects::plugin_revision());
    let before = revisions();
    let first = renderer.art_bounds_on(&d, first_board);
    assert_eq!(first, crate::encode::art_bounds_on(&d, first_board));
    assert!(first.is_some_and(|b| b.x1 <= 100.0), "the first artboard measures only the nearby piece: {first:?}");
    let key = Arc::as_ptr(&d.layers[0]) as usize;
    assert_eq!(renderer.pass_pieces.len(), 1, "the first artboard keeps the layer's painted object bounds");
    let (held, pieces) = renderer.pass_pieces.get(&key).unwrap();
    assert!(Arc::ptr_eq(held, &d.layers[0]), "the cache keeps the layer held in the document");
    let pieces = pieces.clone();
    let second = renderer.art_bounds_on(&d, second_board);
    let after = revisions();
    assert_eq!(second, crate::encode::art_bounds_on(&d, second_board));
    assert!(second.is_some_and(|b| b.x0 >= 500.0), "the second artboard measures only its nearby piece: {second:?}");
    if before == after {
        assert_eq!(renderer.pass_pieces.len(), 1, "both artboards share one entry for the layer");
        assert!(Arc::ptr_eq(&pieces, &renderer.pass_pieces.get(&key).unwrap().1), "the second artboard reuses the kept bounds");
    }
    renderer.let_go_of_measured();
    assert!(renderer.pass_pieces.is_empty(), "the painted object bounds are released with the measurement pass");
}

#[test]
fn artboard_bounds_measure_a_pathfinder_layers_result_after_its_transform() {
    let mut d = Document::new(100.0, 100.0);
    let NodeKind::Group { children, .. } = add_over_clip(&mut d, 100.0).kind else { panic!("a group") };
    let l = d.layers[0].id;
    d.insert(Some(l), 0, Arc::unwrap_or_clone(children[0].clone())).unwrap();
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 300}),
        visible: true,
    });
    let mut renderer = Renderer::new();
    let unmoved = renderer.art_bounds_on(&d, Rect::new(60.0, 0.0, 100.0, 100.0));
    assert!(unmoved.is_none(), "an artboard over the unmoved Pathfinder piece has no art bounds after the layer moves down: {unmoved:?}");
    let moved = renderer.art_bounds_on(&d, Rect::new(0.0, 300.0, 100.0, 400.0));
    assert!(moved.is_some_and(|b| b.y0 >= 300.0 - 1e-6), "an artboard where the layer draws its result takes in that result: {moved:?}");
}

#[test]
fn export_and_artboard_bounds_leave_out_unpainted_divide_pieces_past_a_clip() {
    let mut d = Document::new(400.0, 100.0);
    let NodeKind::Group { children, .. } = add_over_clip(&mut d, 50.0).kind else { panic!("a group") };
    let mut clipped = Arc::unwrap_or_clone(children[0].clone());
    let unpainted = path(&mut d, rect(Rect::new(300.0, 0.0, 350.0, 100.0)), FillRule::NonZero);
    clipped.children_mut().unwrap().push(unpainted);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, clipped).unwrap();
    Arc::make_mut(&mut d.layers[0]).appearance.effects.push(vectorcraft_doc::Effect {
        id: "pathfinder.divide".into(),
        params: serde_json::json!({}),
        visible: true,
    });
    let on = Renderer::new().art_bounds_on(&d, Rect::new(280.0, 0.0, 380.0, 100.0));
    assert!(on.is_none(), "an artboard over only an unpainted Divide piece has no art bounds: {on:?}");
    let art = crate::encode::art_bounds(&d);
    assert!(art.is_some_and(|b| b.x1 <= 100.0), "export bounds leave out the distant unpainted Divide piece: {art:?}");
    let drawn = crate::bounds::drawn_bounds(&d, &d.layers[0]);
    assert!(drawn.is_some_and(|b| b.x1 <= 100.0), "Rasterize's bounds leave out the distant unpainted Divide piece: {drawn:?}");
}

#[test]
fn export_bounds_of_a_trap_layer_leave_out_hidden_art_in_a_sublayer_with_a_ruler_guide() {
    let mut d = Document::new(600.0, 100.0);
    let visible = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let mut hidden =
        Node::path(d.alloc_id(), rect(Rect::new(500.0, 0.0, 600.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    hidden.visible = false;
    let guide = Node::new(d.alloc_id(), NodeKind::RulerGuide { vertical: true, pos: 20.0, artboard: None });
    let mut sublayer = (*d.layers[0]).clone();
    sublayer.id = d.alloc_id();
    *sublayer.children_mut().unwrap() = vec![Arc::new(hidden), Arc::new(guide)];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, visible).unwrap();
    d.insert(Some(l), 1, sublayer).unwrap();
    // Trap retains the members and has no overlapping painted shapes to make trap art from.
    Arc::make_mut(&mut d.layers[0]).appearance.effects.push(vectorcraft_doc::Effect {
        id: "pathfinder.trap".into(),
        params: serde_json::json!({}),
        visible: true,
    });
    let art = crate::encode::art_bounds(&d);
    assert!(art.is_some_and(|b| b.x1 <= 100.0), "export bounds leave out hidden art in the retained sublayer with a ruler guide: {art:?}");
}

#[test]
fn artboard_bounds_of_a_trap_layer_with_a_shadow_leave_out_hidden_art_in_a_sublayer_with_a_ruler_guide() {
    let mut d = Document::new(600.0, 100.0);
    let visible = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let mut hidden =
        Node::path(d.alloc_id(), rect(Rect::new(500.0, 0.0, 600.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    hidden.visible = false;
    let guide = Node::new(d.alloc_id(), NodeKind::RulerGuide { vertical: true, pos: 20.0, artboard: None });
    let mut sublayer = (*d.layers[0]).clone();
    sublayer.id = d.alloc_id();
    *sublayer.children_mut().unwrap() = vec![Arc::new(hidden), Arc::new(guide)];
    let l = d.layers[0].id;
    d.insert(Some(l), 0, visible).unwrap();
    d.insert(Some(l), 1, sublayer).unwrap();
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });
    layer.appearance.effects.push(vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 0, "y": 6, "blur": 0, "opacity": 100}),
        visible: true,
    });
    assert!(crate::effects::has_container_appearance(layer), "the visible shadow gives the layer an appearance of its own");
    let on = Renderer::new().art_bounds_on(&d, Rect::new(480.0, 0.0, 620.0, 100.0));
    assert!(on.is_none(), "an artboard over only the retained sublayer's hidden art has no art bounds: {on:?}");
}

#[test]
fn a_symbol_instance_with_a_transform_on_its_fill_is_measured_by_the_pathfinder_result_in_its_art() {
    // The result covers x 0 to 400, well past the room left around the clipped art.
    let mut d = Document::new(400.0, 100.0);
    let united = add_over_clip(&mut d, 400.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "United".into(), art: Arc::new(united) });
    let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "United".into(), xf: Affine::IDENTITY });
    instance.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
    // The fill's Transform effect moves each filled shape of the art 1 pt down.
    instance.appearance.fill_mut().unwrap().effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveV": 1}),
        visible: true,
    });
    let painted = painted_bounds(&d, &instance);
    assert!(painted.is_some_and(|b| b.x1 >= 400.0), "the instance's painted bounds take in the result out to x 400: {painted:?}");
    let drawn = crate::bounds::drawn_bounds(&d, &instance);
    assert!(drawn.is_some_and(|b| b.x1 >= 400.0), "Rasterize's bounds of the instance take in the result out to x 400: {drawn:?}");
}

/// A 600×100 document whose layer clips: the clipping path covers x 0 to 50, and black rectangles
/// cover x 0 to 100 and x 500 to 600. The layer carries Pathfinder effect `id`.
fn clipping_layer_with(id: &str) -> Document {
    let mut d = Document::new(600.0, 100.0);
    let l = d.layers[0].id;
    let clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    d.insert(Some(l), 0, clip).unwrap();
    for (i, x) in [(0.0, 100.0), (500.0, 600.0)].into_iter().enumerate() {
        let r = Node::path(d.alloc_id(), rect(Rect::new(x.0, 0.0, x.1, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.insert(Some(l), i + 1, r).unwrap();
    }
    let layer = Arc::make_mut(&mut d.layers[0]);
    if let NodeKind::Layer { clip, .. } = &mut layer.kind {
        *clip = true;
    }
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params: serde_json::json!({}), visible: true });
    d
}

/// The columns of `r` with a pixel that is not transparent: the first and the one past the last.
fn drawn_columns(r: &Rendered) -> Option<(f64, f64)> {
    let drawn = |x: u32| (0..r.height).any(|y| r.pixel(x, y)[3] > 0);
    let first = (0..r.width).find(|&x| drawn(x))?;
    let last = (0..r.width).rev().find(|&x| drawn(x))?;
    Some((f64::from(first), f64::from(last + 1)))
}

#[test]
fn a_clipping_layers_pathfinder_result_is_measured_by_the_clip_and_the_art_it_draws() {
    for (id, ..) in crate::effects::PATHFINDER_EFFECTS {
        let d = clipping_layer_with(id);
        assert!(d.layers[0].clips() && crate::effects::has_pathfinder(&d.layers[0]), "{id}: the layer clips and has the effect");
        let whole = Renderer::new().render(&d, 600, 100, Affine::IDENTITY, &RenderOptions::default());
        let drawn = drawn_columns(&whole);
        // The bounds take in every column the result draws, and reach no further than those columns
        // and the clipping path at x 0 to 50, give or take the column a stroke edge covers in part.
        let fits = |b: Option<Rect>| match (b, drawn) {
            (Some(b), Some((x0, x1))) => b.x0 <= x0 + 1.0 && b.x1 >= x1 - 1.0 && b.x0 >= -1.0 && b.x1 <= x1.max(50.0) + 1.0,
            (Some(b), None) => b.x0 >= -1.0 && b.x1 <= 51.0,
            (None, drawn) => drawn.is_none(),
        };
        let layer = d.layers[0].clone();
        let symbols = d.symbol_boxes();
        let effects = effect_bounds(&symbols, &layer);
        assert!(fits(effects), "{id}: the effect bounds fit the columns drawn, {drawn:?}: {effects:?}");
        let kept = Renderer::new().effect_bounds(&symbols, &layer);
        assert!(fits(kept), "{id}: a renderer's effect bounds fit the columns drawn, {drawn:?}: {kept:?}");
        let painted = painted_bounds(&d, &layer);
        assert!(fits(painted), "{id}: the painted bounds fit the columns drawn, {drawn:?}: {painted:?}");
        let rasterized = crate::bounds::drawn_bounds(&d, &layer);
        assert!(fits(rasterized), "{id}: Rasterize's bounds fit the columns drawn, {drawn:?}: {rasterized:?}");
        let art = crate::encode::art_bounds(&d);
        assert!(fits(art), "{id}: an export's art bounds fit the columns drawn, {drawn:?}: {art:?}");
        // Fit to Artwork Bounds counts the clipping layer as one object: an artboard at x 450 to 650
        // takes it in only when the result draws there.
        let far = drawn.is_some_and(|(_, x1)| x1 > 450.0);
        let on = Renderer::new().art_bounds_on(&d, Rect::new(450.0, 0.0, 650.0, 100.0));
        assert_eq!(on.is_some(), far, "{id}: an artboard at x 450 to 650 has art bounds only when the result draws there: {on:?}, {drawn:?}");
    }
}

#[test]
fn a_clipping_trap_layers_export_bounds_leave_out_hidden_art_in_a_retained_group() {
    let mut d = Document::new(600.0, 100.0);
    let clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    let visible = Node::path(d.alloc_id(), rect(Rect::new(10.0, 0.0, 40.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let mut hidden =
        Node::path(d.alloc_id(), rect(Rect::new(500.0, 0.0, 600.0, 100.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    hidden.visible = false;
    let group = Node::group(d.alloc_id(), vec![Arc::new(visible), Arc::new(hidden)]);
    let l = d.layers[0].id;
    d.insert(Some(l), 0, clip).unwrap();
    d.insert(Some(l), 1, group).unwrap();
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.set_clips(true);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });

    let art = crate::encode::art_bounds(&d);
    assert!(art.is_some_and(|b| b.x1 <= 50.0), "export bounds leave out the retained group's distant hidden rectangle: {art:?}");
    let on = Renderer::new().art_bounds_on(&d, Rect::new(450.0, 0.0, 650.0, 100.0));
    assert!(on.is_none(), "an artboard over only the retained group's hidden rectangle has no art bounds: {on:?}");
}

#[test]
fn a_clipping_trap_layers_export_bounds_leave_out_a_retained_shaper_groups_source_art() {
    let mut d = Document::new(600.0, 100.0);
    let clip = Node::path(d.alloc_id(), rect(Rect::new(0.0, 0.0, 50.0, 100.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    let source = Node::path(d.alloc_id(), rect(Rect::new(500.0, 10.0, 600.0, 90.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    let mut sources = Node::group(d.alloc_id(), vec![Arc::new(source)]);
    sources.name = Some(vectorcraft_doc::shaper::SOURCES.into());
    let face = Node::path(d.alloc_id(), rect(Rect::new(10.0, 10.0, 40.0, 90.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let mut shaper = Node::group(d.alloc_id(), vec![Arc::new(sources), Arc::new(face)]);
    shaper.extras_mut().shaper = Some(Box::default());
    let l = d.layers[0].id;
    d.insert(Some(l), 0, clip).unwrap();
    d.insert(Some(l), 1, shaper).unwrap();
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.set_clips(true);
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "pathfinder.trap".into(), params: serde_json::json!({}), visible: true });

    // The face is inside the clip; only the transparent source reaches past it.
    let symbols = d.symbol_boxes();
    let fits = |b: Option<Rect>| b.is_some_and(|b| b.x0 >= 0.0 && b.x0 <= 10.0 && b.x1 >= 40.0 && b.x1 <= 50.0);
    let art = crate::encode::art_bounds(&d);
    assert!(fits(art), "export bounds include the face and leave out the Shaper source art: {art:?}");
    let kept = Renderer::new().effect_bounds(&symbols, &d.layers[0]);
    assert!(fits(kept), "a renderer's effect bounds leave out the Shaper source art: {kept:?}");
    let on = Renderer::new().art_bounds_on(&d, Rect::new(0.0, 0.0, 600.0, 100.0));
    assert!(fits(on), "Fit to Artwork Bounds leaves out the Shaper source art: {on:?}");
}

#[test]
fn a_view_of_only_the_art_a_clipping_layer_hides_draws_the_pathfinder_result_made_from_it() {
    // Add unites the clipping path and both rectangles; Minus Back keeps the front rectangle at
    // x 500 to 600 less the shapes behind it. Neither result is clipped by the layer's clip.
    for (id, x) in [("pathfinder.add", 60.0), ("pathfinder.add", 520.0), ("pathfinder.minusBack", 520.0)] {
        let d = clipping_layer_with(id);
        let r = Renderer::new().render(&d, 40, 100, Affine::translate((-x, 0.0)), &RenderOptions::default());
        assert_eq!(r.pixel(20, 50), BLACK, "{id}: a fresh renderer draws the result at x {}, past the clip", x + 20.0);
    }
}

#[test]
fn a_narrow_outline_view_draws_an_unpainted_pathfinder_result_past_a_layers_clip() {
    let mut d = clipping_layer_with("pathfinder.divide");
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.appearance.effects[0].params = serde_json::json!({"removeUnpainted": false});
    let NodeKind::Layer { children, .. } = &mut layer.kind else { panic!("a layer") };
    Arc::make_mut(&mut children[2]).appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
    let layer = d.layers[0].clone();
    let symbols = d.symbol_boxes();
    let reaches = |b: Option<Rect>| b.is_some_and(|b| b.x1 >= 600.0);
    assert!(reaches(crate::fx::cull_bounds(&symbols, &layer)), "viewport bounds include the unpainted result");
    assert!(!reaches(crate::bounds::drawn_bounds(&d, &layer)), "Rasterize leaves out the unpainted result");
    assert!(!reaches(crate::encode::drawn_bounds(&symbols, &layer)), "export bounds leave out the unpainted result");
    assert!(!reaches(Renderer::new().art_bounds_on(&d, Rect::new(0.0, 0.0, 600.0, 100.0))), "artboard bounds leave out the unpainted result");

    // The view crosses the far rectangle's left edge and excludes the clip and painted result.
    let opts = RenderOptions { outline: true, background: None, ..Default::default() };
    let r = Renderer::new().render(&d, 20, 20, Affine::translate((-490.0, -40.0)), &opts);
    assert!((8..=11).any(|x| r.pixel(x, 10)[3] > 0), "the unpainted result's outline draws at x 500");
    assert_eq!(r.pixel(3, 10), CLEAR, "the outline leaves the surrounding view transparent");
}

#[test]
fn a_narrow_view_draws_a_path_guide_a_clipping_layers_pathfinder_result_keeps() {
    let mut d = clipping_layer_with("pathfinder.trap");
    let layer = Arc::make_mut(&mut d.layers[0]);
    let NodeKind::Layer { children, .. } = &mut layer.kind else { panic!("a layer") };
    let far = Arc::make_mut(&mut children[2]);
    let NodeKind::Path { guide, .. } = &mut far.kind else { panic!("a path") };
    *guide = true;
    let symbols = d.symbol_boxes();
    assert!(crate::fx::cull_bounds(&symbols, &d.layers[0]).is_some_and(|b| b.x1 >= 600.0), "viewport bounds include the retained guide");
    let r = Renderer::new().render(&d, 20, 20, Affine::translate((-490.0, -40.0)), &RenderOptions { background: None, ..Default::default() });
    assert!((8..=11).any(|x| (0..r.height).any(|y| r.pixel(x, y)[3] > 0)), "the retained path guide draws past the clip at x 500");
}

#[test]
fn a_clipping_layer_reuses_its_pathfinder_result_between_bounds_and_drawing() {
    let d = clipping_layer_with("pathfinder.add");
    let symbols = d.symbol_boxes();
    let mut measured = Renderer::new();
    let bounds = measured.bounds_of(&symbols, &d.layers[0]);
    assert!(bounds.is_some_and(|b| b.x1 >= 600.0), "the bounds include the far result");
    assert_eq!(measured.live.evaluated, 1, "cold bounds measurement caches the layer's one Pathfinder result");

    let mut renderer = Renderer::new();
    let r = renderer.render(&d, 40, 100, Affine::translate((-520.0, 0.0)), &RenderOptions::default());
    assert_eq!(r.pixel(20, 50), BLACK, "the result draws past the clip");
    assert_eq!(renderer.live.evaluated, 1, "a cold render shares one Pathfinder evaluation between bounds and drawing");
}

#[test]
fn a_clipping_layer_past_the_pathfinder_budget_is_measured_by_the_members_it_draws_unclipped() {
    let mut d = clipping_layer_with("pathfinder.intersect");
    // An unpainted line inside the clip with more segments than a live Pathfinder effect takes in
    // (65,536): the layer draws its members as they are, without the clip.
    let points = (0..=70_000).map(|i| Point::new(10.0 + f64::from(i) / 7_000.0, 50.0 + f64::from(i % 2))).collect::<Vec<_>>();
    let line = PathData::single(SubPath::polyline(&points, false));
    let line = Arc::unwrap_or_clone(path(&mut d, line, FillRule::NonZero));
    let l = d.layers[0].id;
    d.insert(Some(l), 1, line).unwrap();
    let whole = Renderer::new().render(&d, 600, 100, Affine::IDENTITY, &RenderOptions::default());
    assert_eq!(whole.pixel(550, 50), BLACK, "the layer draws the far rectangle, past the clip");
    let layer = d.layers[0].clone();
    let symbols = d.symbol_boxes();
    let reaches = |b: Option<Rect>| b.is_some_and(|b| b.x1 >= 600.0);
    let effects = effect_bounds(&symbols, &layer);
    assert!(reaches(effects), "the effect bounds take in the far rectangle: {effects:?}");
    let rasterized = crate::bounds::drawn_bounds(&d, &layer);
    assert!(reaches(rasterized), "Rasterize's bounds take in the far rectangle: {rasterized:?}");
    let r = Renderer::new().render(&d, 40, 100, Affine::translate((-520.0, 0.0)), &RenderOptions::default());
    assert_eq!(r.pixel(20, 50), BLACK, "a fresh renderer draws the far rectangle in a view of x 520 to 560");
}

#[test]
fn clip_regions_are_cached_per_clipping_path() {
    let mut d = Document::new(100.0, 100.0);
    let clip = path(&mut d, rect(Rect::new(0.0, 0.0, 50.0, 100.0)), FillRule::NonZero);
    let mut r = Renderer::new();
    let first = r.clip_of(&clip).unwrap();
    assert!(Arc::ptr_eq(&first, &r.clip_of(&clip).unwrap()));
    assert_eq!(first.1, FillRule::NonZero);
}
