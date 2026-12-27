//! General › Show Clipped Art in Isolation Mode ([`RenderOptions::clipped_art_in_isolation`]): the
//! art that clipping paths hide of the isolated object draws dimmed over the page.

use crate::*;
use craft_geom::shapes;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::Appearance;

fn rect(d: &mut Document, r: Rect, paint: Paint) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(paint, Paint::None, 0.0))
}

fn black(d: &mut Document, r: Rect) -> Node {
    rect(d, r, Paint::solid(Color::BLACK))
}

fn clip_group(d: &mut Document, clip: Rect, art: Vec<Node>) -> Node {
    let clip = rect(d, clip, Paint::None);
    let children = std::iter::once(clip).chain(art).map(Arc::new).collect();
    Node::new(d.alloc_id(), NodeKind::Group { children, clip: true })
}

/// A 100 × 100 document of what `make` builds.
fn doc(make: impl FnOnce(&mut Document) -> Node) -> Document {
    let mut d = Document::new(100.0, 100.0);
    let n = make(&mut d);
    d.insert(d.default_layer(), 0, n).unwrap();
    d
}

/// Black art across the page at 60% opacity in a group clipped to its middle, and the ids of the
/// group and its clipping path.
fn clipped_band() -> (Document, NodeId, NodeId) {
    let d = doc(|d| {
        let mut art = black(d, Rect::new(0.0, 20.0, 100.0, 80.0));
        art.opacity = 0.6;
        clip_group(d, Rect::new(30.0, 10.0, 70.0, 90.0), vec![art])
    });
    let g = &d.layers[0].children().unwrap()[0];
    let (group, clip) = (g.id, g.clipping_path().unwrap().id);
    (d, group, clip)
}

fn draw(d: &Document, view: Affine, isolated: NodeId, shown: bool) -> Rendered {
    let opts = RenderOptions { isolated: Some(isolated), clipped_art_in_isolation: shown, clipped_art_outlines: shown, ..Default::default() };
    Renderer::new().render(d, 100, 100, view, &opts)
}

/// The alpha at each of `at`.
fn alphas<const N: usize>(r: &Rendered, at: [(u32, u32); N]) -> [u8; N] {
    at.map(|(x, y)| r.pixel(x, y)[3])
}

fn near(alpha: u8, want: f32) -> bool {
    (f32::from(alpha) - want * 255.0).abs() <= 3.0
}

#[test]
fn the_art_outside_the_mask_of_an_isolated_clip_group_shows_dimmed() {
    let (d, group, _) = clipped_band();
    let (off, on) = (draw(&d, Affine::IDENTITY, group, false), draw(&d, Affine::IDENTITY, group, true));
    let (left, right, empty, inside) = ((10, 50), (90, 50), (10, 5), (50, 50));
    assert_eq!(alphas(&off, [left, right]), [0, 0], "off: hidden");
    let [at_left, at_right] = alphas(&on, [left, right]);
    assert!(near(at_left, 0.6 * ISOLATION_DIM) && near(at_right, 0.6 * ISOLATION_DIM), "on: {at_left}, {at_right}");
    assert_eq!(alphas(&on, [empty]), [0], "no art there");
    assert_eq!(on.pixel(inside.0, inside.1), off.pixel(inside.0, inside.1), "inside the mask the art draws once");
    assert_ne!(on.pixel(50, 10), off.pixel(50, 10), "the outline of the mask, above the art");
}

#[test]
fn the_mask_edge_has_no_layer_color_with_outlines_off() {
    let (d, group, _) = clipped_band();
    let opts = RenderOptions { isolated: Some(group), clipped_art_in_isolation: true, ..Default::default() };
    let frame = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
    assert_eq!(frame.pixel(50, 10), [0; 4], "the mask edge above the art is transparent");
    assert!(near(frame.pixel(10, 50)[3], 0.6 * ISOLATION_DIM), "the art outside the mask still shows");
}

#[test]
fn the_opacity_of_the_clip_group_dims_the_art_outside_its_mask() {
    let (mut d, group, _) = clipped_band();
    d.node_mut(group).unwrap().opacity = 0.5;
    let [left] = alphas(&draw(&d, Affine::IDENTITY, group, true), [(10, 50)]);
    assert!(near(left, 0.6 * 0.5 * ISOLATION_DIM), "{left}");
}

/// An opacity mask on the clip group or on its layer still hides the art outside the clipping path;
/// a disabled one does not.
#[test]
fn an_opacity_mask_hides_the_art_outside_the_clipping_path_too() {
    for (on_layer, disabled) in [(false, false), (true, false), (false, true)] {
        let (mut d, group, _) = clipped_band();
        let white = rect(&mut d, Rect::new(50.0, 0.0, 100.0, 100.0), Paint::solid(Color::WHITE));
        let masked = if on_layer { d.layers[0].id } else { group };
        let mask = vectorcraft_doc::OpacityMask { disabled, ..vectorcraft_doc::OpacityMask::new(white, true) };
        d.node_mut(masked).unwrap().extras_mut().mask = Some(Box::new(mask));
        let [left, right] = alphas(&draw(&d, Affine::IDENTITY, group, true), [(10, 50), (90, 50)]);
        let shown = 0.6 * ISOLATION_DIM;
        assert!(near(left, if disabled { shown } else { 0.0 }) && near(right, shown), "layer {on_layer}, disabled {disabled}: {left}, {right}");
    }
}

/// Members of a knockout group replace each other outside the clipping path as inside it.
#[test]
fn the_art_outside_the_mask_of_a_knockout_group_knocks_out() {
    let d = doc(|d| {
        let below = black(d, Rect::new(0.0, 20.0, 100.0, 80.0));
        let mut above = black(d, Rect::new(0.0, 20.0, 100.0, 50.0));
        above.opacity = 0.4;
        let mut g = clip_group(d, Rect::new(30.0, 10.0, 70.0, 90.0), vec![below, above]);
        g.knockout = vectorcraft_doc::Knockout::On;
        g
    });
    let group = d.layers[0].children().unwrap()[0].id;
    let [above, below] = alphas(&draw(&d, Affine::IDENTITY, group, true), [(10, 35), (10, 65)]);
    assert!(near(above, 0.4 * ISOLATION_DIM) && near(below, ISOLATION_DIM), "{above}, {below}");
}

#[test]
fn only_raster_effects_on_a_clip_group_let_art_show_outside_its_mask() {
    use serde_json::json;

    for (id, params) in
        [("distort.transform", json!({"moveH": 10})), ("adjust.curves", json!({"points": "0,255 255,0"})), ("pathfinder.add", json!({}))]
    {
        let (mut d, group, _) = clipped_band();
        d.node_mut(group).unwrap().appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params, visible: true });
        assert!(draw(&d, Affine::IDENTITY, group, true).pixels == draw(&d, Affine::IDENTITY, group, false).pixels, "{id}");
    }

    let (mut d, group, _) = clipped_band();
    d.node_mut(group).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: json!({"x": 4, "y": 4, "blur": 1, "opacity": 100}),
        visible: true,
    });
    let outside = [(10, 50)];
    assert_eq!(alphas(&draw(&d, Affine::IDENTITY, group, false), outside), [0]);
    let [alpha] = alphas(&draw(&d, Affine::IDENTITY, group, true), outside);
    assert!(near(alpha, 0.6 * ISOLATION_DIM), "{alpha}");
}

/// A compound shape isolated in a clip group shows its result outside the mask, not its members.
#[test]
fn a_compound_shape_shows_its_result_outside_the_mask() {
    let d = doc(|d| {
        let below = black(d, Rect::new(0.0, 20.0, 100.0, 80.0));
        let mut hole = black(d, Rect::new(0.0, 40.0, 100.0, 60.0));
        hole.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Subtract;
        let mut shape = Node::group(d.alloc_id(), vec![Arc::new(below), Arc::new(hole)]);
        shape.extras_mut().compound_shape = true;
        // A compound shape paints its area with its own fill.
        shape.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        clip_group(d, Rect::new(30.0, 10.0, 70.0, 90.0), vec![shape])
    });
    let shape = d.layers[0].children().unwrap()[0].children().unwrap()[1].id;
    let [hole, ring] = alphas(&draw(&d, Affine::IDENTITY, shape, true), [(10, 50), (10, 30)]);
    assert!(hole == 0 && near(ring, ISOLATION_DIM), "{hole}, {ring}");
}

/// The art outside the mask of a Multiply group multiplies with the page, as the art inside does.
#[test]
fn the_art_outside_the_mask_keeps_the_blend_mode_of_the_group() {
    let mut d = Document::new(100.0, 100.0);
    let page = Rect::new(0.0, 0.0, 100.0, 100.0);
    let backdrop = rect(&mut d, page, Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    let art = rect(&mut d, page, Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
    let mut group = clip_group(&mut d, Rect::new(30.0, 10.0, 70.0, 90.0), vec![art]);
    group.blend = vectorcraft_color::BlendMode::Multiply;
    let id = group.id;
    for n in [backdrop, group] {
        d.insert(d.default_layer(), usize::MAX, n).unwrap();
    }
    let opts = |shown| RenderOptions { background: Some([255; 4]), isolated: Some(id), clipped_art_in_isolation: shown, ..Default::default() };
    let pixel = |shown| Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts(shown)).pixel(10, 50);
    let (off, on) = (pixel(false), pixel(true));
    // Green multiplied with red is black, so the art adds no green to the page.
    assert!(on[0] < off[0] && on[1] <= off[1].saturating_add(3), "{off:?} without the art, {on:?} with it");
}

#[test]
fn a_multiply_child_in_a_normal_clip_group_darkens_the_backdrop_outside_the_mask() {
    let mut d = Document::new(100.0, 100.0);
    let page = Rect::new(0.0, 0.0, 100.0, 100.0);
    let backdrop = rect(&mut d, page, Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    let mut art = rect(&mut d, page, Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
    art.blend = vectorcraft_color::BlendMode::Multiply;
    let group = clip_group(&mut d, Rect::new(30.0, 10.0, 70.0, 90.0), vec![art]);
    let id = group.id;
    for n in [backdrop, group] {
        d.insert(d.default_layer(), usize::MAX, n).unwrap();
    }
    let render = |shown| {
        let opts = RenderOptions { background: Some([255; 4]), isolated: Some(id), clipped_art_in_isolation: shown, ..Default::default() };
        Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts)
    };
    let (hidden, shown) = (render(false), render(true));
    let (off, on) = (hidden.pixel(10, 50), shown.pixel(10, 50));
    assert!(on[0] < off[0] && on[1].abs_diff(off[1]) <= 3, "{off:?} without the art, {on:?} with it");
    assert_eq!(shown.pixel(50, 50), hidden.pixel(50, 50), "inside the mask the art draws once");
}

/// A Multiply clip group in a group that isolates blending does not multiply with the art below
/// that group, inside or outside the mask.
#[test]
fn the_art_outside_the_mask_does_not_blend_past_a_group_that_isolates_blending() {
    let mut d = Document::new(100.0, 100.0);
    let page = Rect::new(0.0, 0.0, 100.0, 100.0);
    let backdrop = rect(&mut d, page, Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    let art = rect(&mut d, page, Paint::solid(Color::rgb(0.0, 1.0, 0.0)));
    let mut group = clip_group(&mut d, Rect::new(30.0, 10.0, 70.0, 90.0), vec![art]);
    group.blend = vectorcraft_color::BlendMode::Multiply;
    let id = group.id;
    let mut parent = Node::group(d.alloc_id(), vec![Arc::new(group)]);
    parent.isolate = true;
    for n in [backdrop, parent] {
        d.insert(d.default_layer(), usize::MAX, n).unwrap();
    }
    let opts = |shown| RenderOptions { background: Some([255; 4]), isolated: Some(id), clipped_art_in_isolation: shown, ..Default::default() };
    let pixel = |shown| Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts(shown)).pixel(10, 50);
    let (off, on) = (pixel(false), pixel(true));
    assert!(on[1] > off[1].saturating_add(30), "green shows over the dimmed red: {off:?} without the art, {on:?} with it");
}

/// Outside the mask, the art blends through every group around it, as it does inside: the page there
/// is halfway between what it shows without the art and what it shows inside the mask.
#[test]
fn the_art_outside_the_mask_blends_through_every_group_around_it() {
    use vectorcraft_color::BlendMode::{Difference, Multiply, Normal, Screen};

    // The blend mode of each group, outermost first, the last one the clip group, and which of them
    // isolates blending.
    for (blends, isolating) in [
        (vec![Screen, Multiply], None),
        (vec![Multiply, Screen], None),
        (vec![Screen, Normal, Multiply], None),
        (vec![Difference, Screen, Multiply], None),
        (vec![Screen, Multiply], Some(0)),
        (vec![Screen, Multiply], Some(1)),
    ] {
        let mut d = Document::new(100.0, 100.0);
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        let backdrop = rect(&mut d, page, Paint::solid(Color::rgb(0.8, 0.3, 0.5)));
        // A part of the page, so three nested groups fit the offscreen budget (`OFFSCREEN_FRAMES`).
        let art = rect(&mut d, Rect::new(0.0, 40.0, 60.0, 60.0), Paint::solid(Color::rgb(0.2, 0.7, 0.4)));
        let mut group = clip_group(&mut d, Rect::new(30.0, 10.0, 70.0, 90.0), vec![art]);
        group.opacity = 0.8;
        let id = group.id;
        for (level, blend) in blends.iter().enumerate().rev() {
            if level + 1 < blends.len() {
                group = Node::group(d.alloc_id(), vec![Arc::new(group)]);
            }
            group.blend = *blend;
            group.isolate = isolating == Some(level);
        }
        for n in [backdrop, group] {
            d.insert(d.default_layer(), usize::MAX, n).unwrap();
        }
        let render = |shown| {
            let opts = RenderOptions { background: Some([255; 4]), isolated: Some(id), clipped_art_in_isolation: shown, ..Default::default() };
            Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts)
        };
        let (hidden, shown) = (render(false), render(true));
        let (without, inside, outside) = (hidden.pixel(10, 50), hidden.pixel(50, 50), shown.pixel(10, 50));
        for c in 0..3 {
            let want = f32::from(without[c]) + ISOLATION_DIM * (f32::from(inside[c]) - f32::from(without[c]));
            assert!(
                (f32::from(outside[c]) - want).abs() <= 4.0,
                "{blends:?}, isolating {isolating:?}, channel {c}: {without:?} without the art, {inside:?} inside, {outside:?} outside"
            );
        }
    }
}

/// In a view that lies inside the mask, the art is not drawn a second time.
#[test]
fn a_view_inside_the_mask_draws_no_art_outside_it() {
    let (d, group, _) = clipped_band();
    let view = Affine::translate((-150.0, -150.0)) * Affine::scale(4.0);
    let render = |shown| {
        let opts = RenderOptions { isolated: Some(group), clipped_art_in_isolation: shown, ..Default::default() };
        crate::OFFSCREEN_PIXELS.with(|n| n.set(0));
        let frame = Renderer::new().render(&d, 100, 100, view, &opts);
        (frame.pixels, crate::OFFSCREEN_PIXELS.with(|n| n.get()))
    };
    let ((hidden, before), (shown, after)) = (render(false), render(true));
    assert!(hidden == shown);
    assert!(after - before <= 10_000, "only the coverage of the mask is drawn: {before}, {after}");
}

/// Only an isolated object with a clipping path on it or around it can show more art.
#[test]
fn clipped_art_shows_only_with_a_clipping_path_around_the_isolated_object() {
    let (d, group, _) = clipped_band();
    let shows = |isolated, on| RenderOptions { isolated, clipped_art_in_isolation: on, ..Default::default() }.shows_clipped_art(&d);
    assert!(shows(Some(group), true));
    assert!(!shows(Some(group), false), "off");
    assert!(!shows(None, true), "nothing is isolated");
    assert!(!shows(Some(d.layers[0].id), true), "a layer without a clipping path");
    let outline = RenderOptions { isolated: Some(group), outline: true, clipped_art_in_isolation: true, ..Default::default() };
    assert!(!outline.shows_clipped_art(&d), "Outline mode");
}

/// The mask is left of the view, so the clip group itself is not drawn.
#[test]
fn the_art_outside_a_mask_that_is_out_of_view_shows() {
    let (d, group, _) = clipped_band();
    let view = Affine::translate((-75.0, 0.0));
    let at = [(10, 50)];
    assert_eq!(alphas(&draw(&d, view, group, false), at), [0]);
    let [alpha] = alphas(&draw(&d, view, group, true), at);
    assert!(near(alpha, 0.6 * ISOLATION_DIM), "{alpha}");
}

/// With the inner of two clip groups isolated, its art shows outside both masks. With the outer one
/// isolated, only its own mask lets art show: the inner mask still hides the inner art.
#[test]
fn a_nested_clip_group_shows_the_art_outside_every_mask_around_it() {
    let d = doc(|d| {
        let art = black(d, Rect::new(0.0, 0.0, 100.0, 100.0));
        let inner = clip_group(d, Rect::new(40.0, 40.0, 60.0, 60.0), vec![art]);
        let own = black(d, Rect::new(0.0, 80.0, 15.0, 100.0));
        clip_group(d, Rect::new(20.0, 20.0, 80.0, 80.0), vec![own, inner])
    });
    let outer = &d.layers[0].children().unwrap()[0];
    let (outer, inner) = (outer.id, outer.children().unwrap()[2].id);
    // Outside both masks, on the inner art alone and on the outer group's own art; between the masks;
    // inside both.
    let at = [(10, 50), (10, 90), (30, 50), (50, 50)];
    let shown = alphas(&draw(&d, Affine::IDENTITY, inner, true), at);
    assert!(shown[..3].iter().all(|a| near(*a, ISOLATION_DIM)) && shown[3] == 255, "inner isolated: {shown:?}");
    let shown = alphas(&draw(&d, Affine::IDENTITY, outer, true), at);
    assert!(shown[0] == 0 && near(shown[1], ISOLATION_DIM) && shown[2] == 0 && shown[3] == 255, "outer isolated: {shown:?}");
}

/// A plain group, and a path, isolated inside a clip group show outside its mask.
#[test]
fn an_object_isolated_in_a_clip_group_shows_outside_the_mask() {
    let d = doc(|d| {
        let art = black(d, Rect::new(0.0, 20.0, 100.0, 80.0));
        let plain = Node::group(d.alloc_id(), vec![Arc::new(art)]);
        clip_group(d, Rect::new(30.0, 10.0, 70.0, 90.0), vec![plain])
    });
    let plain = &d.layers[0].children().unwrap()[0].children().unwrap()[1];
    for id in [plain.id, plain.children().unwrap()[0].id] {
        let [outside, inside] = alphas(&draw(&d, Affine::IDENTITY, id, true), [(10, 50), (50, 50)]);
        assert!(near(outside, ISOLATION_DIM) && inside == 255, "{id:?}: {outside}, {inside}");
    }
}

/// A clipping path with no region hides all the art, and all of it shows dimmed.
#[test]
fn art_clipped_by_nothing_shows_whole() {
    let d = doc(|d| {
        let art = black(d, Rect::new(0.0, 20.0, 100.0, 80.0));
        let children = vec![Arc::new(Node::group(d.alloc_id(), vec![])), Arc::new(art)];
        Node::new(d.alloc_id(), NodeKind::Group { children, clip: true })
    });
    let group = d.layers[0].children().unwrap()[0].id;
    assert_eq!(alphas(&draw(&d, Affine::IDENTITY, group, false), [(50, 50)]), [0]);
    let [alpha] = alphas(&draw(&d, Affine::IDENTITY, group, true), [(50, 50)]);
    assert!(near(alpha, ISOLATION_DIM), "{alpha}");
}

/// The option draws nothing more without isolation mode, for a clip group that is hidden, for the
/// clipping path itself, for art that nothing clips and in Outline mode.
#[test]
fn nothing_more_shows_where_no_isolated_art_is_clipped() {
    let (d, group, clip) = clipped_band();
    let mut hidden = d.clone();
    hidden.node_mut(group).unwrap().visible = false;
    let layer = d.layers[0].id;
    for (what, d, isolated, outline) in [
        ("not isolated", &d, None, false),
        ("hidden", &hidden, Some(group), false),
        ("the clipping path", &d, Some(clip), false),
        ("the layer", &d, Some(layer), false),
        ("Outline mode", &d, Some(group), true),
    ] {
        let frame = |shown| {
            let opts = RenderOptions { isolated, outline, clipped_art_in_isolation: shown, clipped_art_outlines: shown, ..Default::default() };
            Renderer::new().render(d, 100, 100, Affine::IDENTITY, &opts).pixels
        };
        assert!(frame(true) == frame(false), "{what}");
    }
}
