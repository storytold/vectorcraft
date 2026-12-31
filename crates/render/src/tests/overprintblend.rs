//! Overprinting art in a blend mode in Separations Preview and Overprint Preview. A plate that gets no ink from
//! a paint keeps what is below it, as on printed plates.

use craft_geom::{Affine, Point, Rect, shapes};
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::repeater::{BackdropMode, BackdropSample};
use vectorcraft_doc::text::{CharStyle, TextKind, TextObject};
use vectorcraft_doc::{
    Appearance, AppearanceItem, BlendSpacing, BlendSpec, ColorMode, Document, Effect, FillLayer, Knockout, Node, NodeId, NodeKind, RepeatKind,
    RepeatSpec, Symbol,
};

use crate::{Arc, RenderOptions, Renderer, proof};

const RED: Color = Color::Cmyk { c: 0.0, m: 1.0, y: 1.0, k: 0.0 };
/// The blend modes besides Normal that Separations Preview and printed plates blend each plate in.
const MODES: &[BlendMode] = &[
    BlendMode::Multiply,
    BlendMode::Screen,
    BlendMode::Overlay,
    BlendMode::Darken,
    BlendMode::Lighten,
    BlendMode::ColorDodge,
    BlendMode::ColorBurn,
    BlendMode::HardLight,
    BlendMode::SoftLight,
    BlendMode::Difference,
    BlendMode::Exclusion,
];

fn red_ink(tint: f32) -> Paint {
    Paint::Solid { color: RED, swatch: Some("Red Ink".into()), tint }
}

fn yellow() -> Paint {
    Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0))
}

fn square(fill: Paint, overprint: bool) -> Node {
    let mut n = Node::path(NodeId(900), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(fill, Paint::None, 0.0));
    n.appearance.fill_mut().unwrap().overprint = overprint;
    n
}

/// `n` with the blend mode `blend`.
fn blended(mut n: Node, blend: BlendMode) -> Node {
    n.blend = blend;
    n
}

/// `art` on a CMYK page of 50% black and 60% of the spot color "Red Ink".
fn over_inks(art: Node) -> Document {
    let mut d = Document::new(100.0, 100.0);
    d.color_mode = ColorMode::Cmyk;
    d.swatches.push(Swatch { name: "Red Ink".into(), paint: Paint::solid(RED), global: true, spot: true });
    let layer = d.layers[0].id;
    for mut n in [square(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.5)), false), square(red_ink(0.6), true), art] {
        n.id = d.alloc_id();
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    d
}

/// The ink of `plate` in the middle of `d`, in percent.
fn ink_in(r: &mut Renderer, d: &Document, plate: &str) -> f64 {
    proof::sample_plate(r, d, &proof::ProofSetup::default(), plate, Point::new(50.0, 50.0)).unwrap().round()
}

/// The yellow, black and Red Ink in the middle of `d`, in percent.
fn inks(d: &Document) -> [f64; 3] {
    let mut r = Renderer::new();
    ["Yellow", "Black", "Red Ink"].map(|plate| ink_in(&mut r, d, plate))
}

/// #16206: the yellow has no black and none of the spot ink.
#[test]
fn an_overprinting_object_leaves_the_inks_it_lacks_in_every_blend_mode() {
    for &mode in MODES {
        let [_, black, red] = inks(&over_inks(blended(square(yellow(), true), mode)));
        assert_eq!([black, red], [50.0, 60.0], "{mode:?}");
        let [_, black, _] = inks(&over_inks(blended(square(red_ink(0.9), true), mode)));
        assert_eq!(black, 50.0, "a spot color, {mode:?}");
    }
}

/// An ink that the object has blends as before: 80% black over 50%.
#[test]
fn an_overprinting_object_blends_the_inks_it_has() {
    let black = || Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.8));
    for (mode, want) in [(BlendMode::Multiply, 90.0), (BlendMode::Screen, 40.0), (BlendMode::Lighten, 50.0)] {
        assert_eq!(inks(&over_inks(blended(square(black(), true), mode))), [0.0, want, 60.0], "{mode:?}");
    }
    // Without the overprint, Multiply leaves the inks the black lacks and Screen takes them away.
    assert_eq!(inks(&over_inks(blended(square(black(), false), BlendMode::Multiply))), [0.0, 90.0, 60.0]);
    assert_eq!(inks(&over_inks(blended(square(black(), false), BlendMode::Screen))), [0.0, 40.0, 0.0]);
}

/// The object with the blend mode can be a group around the overprinting art or a symbol instance, or be in a
/// symbol or a half opaque group itself.
#[test]
fn overprinting_art_in_a_blended_group_or_symbol_leaves_the_inks_it_lacks() {
    let group = |n: Node| Node::group(NodeId(901), vec![Arc::new(n)]);
    let multiply = |n: Node| blended(n, BlendMode::Multiply);
    let instance = || Node::new(NodeId(902), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
    let of_symbol = |instance: Node, art: Node| {
        let mut d = over_inks(instance);
        d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(art) });
        d
    };
    let mut half = group(multiply(square(yellow(), true)));
    half.opacity = 0.5;
    let docs = [
        ("a group", over_inks(multiply(group(square(yellow(), true)))), 100.0),
        ("a group in a group", over_inks(multiply(group(group(square(yellow(), true))))), 100.0),
        ("a half opaque group", over_inks(half), 50.0),
        ("an instance", of_symbol(multiply(instance()), square(yellow(), true)), 100.0),
        ("a symbol", of_symbol(instance(), multiply(square(yellow(), true))), 100.0),
    ];
    for (what, d, yellow) in docs {
        assert_eq!(inks(&d), [yellow, 50.0, 60.0], "{what}");
    }
}

/// An isolated group starts from nothing, so the paint covers what is below it in the group, on the plates too.
#[test]
fn an_isolated_group_still_blends_as_one_picture() {
    let isolated = |mode| {
        let mut n = blended(Node::group(NodeId(901), vec![Arc::new(square(yellow(), true))]), mode);
        n.isolate = true;
        inks(&over_inks(n))
    };
    assert_eq!(isolated(BlendMode::Multiply), [100.0, 50.0, 60.0]);
    assert_eq!(isolated(BlendMode::Screen), [0.0, 0.0, 0.0]);
    // As a symbol. Another instance of it, which adds its yellow above, doesn't change that.
    let instance = || Node::new(NodeId(902), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
    let mut one = blended(instance(), BlendMode::Screen);
    one.isolate = true;
    let mut other = blended(instance(), BlendMode::Multiply);
    other.id = NodeId(904);
    let of = |one: &Node, other: &Node| {
        let mut d = over_inks(Node::group(NodeId(901), vec![Arc::new(one.clone()), Arc::new(other.clone())]));
        d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(square(yellow(), true)) });
        inks(&d)
    };
    assert_eq!(of(&one, &other), [100.0, 0.0, 0.0]);
    // One that the view leaves out does nothing.
    let mut d = over_inks(Node::group(NodeId(901), vec![Arc::new(one.clone()), Arc::new(other.clone())]));
    d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(square(yellow(), true)) });
    let proof = proof::ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() };
    let opts = RenderOptions { background: Some([255; 4]), proof: Some(proof), hidden: [one.id].into(), ..Default::default() };
    let left_out = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts).pixel(50, 50)[0];
    assert!((126..=129).contains(&left_out), "left out: 50% black, {left_out}");
    // Nor does one on a template layer while the view hides templates. The art of the page covers it, also when it shows.
    let mut d = over_inks(other.clone());
    d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(square(yellow(), true)) });
    let mut layer = Node::clone(&d.layers[0]);
    layer.id = d.alloc_id();
    let NodeKind::Layer { template, children, .. } = &mut layer.kind else { panic!("a layer") };
    (*template, *children) = (true, vec![Arc::new(one.clone())]);
    d.layers.insert(0, Arc::new(layer));
    let mut r = Renderer::new();
    let mut black = |hide_templates| {
        let proof = proof::ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() };
        let opts = RenderOptions { background: Some([255; 4]), proof: Some(proof), hide_templates, ..Default::default() };
        r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixel(50, 50)[0]
    };
    let shown = [true, false, true].map(&mut black);
    assert!(shown[1] < 100 && [shown[0], shown[2]].iter().all(|v| (126..=129).contains(v)), "a template layer hidden, shown and hidden: {shown:?}");
    // Nor does a hidden one, alone or in a hidden group.
    one.visible = false;
    assert_eq!(of(&one, &other), [100.0, 50.0, 60.0], "hidden");
    one.visible = true;
    let mut hidden = Node::group(NodeId(905), vec![Arc::new(one)]);
    hidden.visible = false;
    assert_eq!(of(&hidden, &other), [100.0, 50.0, 60.0], "in a hidden group");
    // Also where the symbol's own art has the blend mode, and its instance is isolated.
    let mut alone = instance();
    alone.isolate = true;
    let mut d = over_inks(alone);
    d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(blended(square(yellow(), true), BlendMode::Screen)) });
    assert_eq!(inks(&d)[1..], [0.0, 0.0]);
}

/// 80% black on the left half of a group with `above` over it.
fn over_a_member(above: Node) -> Node {
    let left = shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 100.0));
    let member = Node::path(NodeId(900), left, Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.8)), Paint::None, 0.0));
    Node::group(NodeId(902), vec![Arc::new(member), Arc::new(Node { id: NodeId(901), ..above })])
}

/// The percent of black over the member of [`over_a_member`] and beside it.
fn black_over_a_member(r: &mut Renderer, d: &Document) -> [f64; 2] {
    [25.0, 75.0].map(|x| proof::sample_plate(r, d, &proof::ProofSetup::default(), "Black", Point::new(x, 50.0)).unwrap().round())
}

/// An overprinting yellow has no black, but in a knockout group it hides the member below it on the black plate too,
/// which shows the black of the page there, as on the printed plates.
#[test]
fn an_overprinting_object_without_ink_hides_the_members_below_it_in_a_knockout_group() {
    let multiplied = |n: Node| blended(n, BlendMode::Multiply);
    let instance = Node::new(NodeId(901), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
    let cases = [
        ("in Normal", over_a_member(square(yellow(), true)), [50.0, 50.0]),
        ("the group in Multiply", multiplied(over_a_member(square(yellow(), true))), [50.0, 50.0]),
        ("the yellow in Multiply", over_a_member(multiplied(square(yellow(), true))), [50.0, 50.0]),
        ("a symbol in Multiply", over_a_member(multiplied(instance)), [50.0, 50.0]),
        ("yellow that knocks out", over_a_member(square(yellow(), false)), [0.0, 0.0]),
    ];
    for (what, mut group, expected) in cases {
        group.knockout = Knockout::On;
        let mut d = over_inks(group);
        d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(square(yellow(), true)) });
        assert_eq!(black_over_a_member(&mut Renderer::new(), &d), expected, "{what}");
    }
}

/// The 9-slice guides of a symbol place the art in the knockout shape of an instance, also in a kept preview.
#[test]
fn moving_the_guides_of_an_overprinting_symbol_moves_its_knockout_shape() {
    let part = |id: u64, x0: f64, x1: f64| {
        let kind = Node::path(NodeId(id), shapes::rectangle(Rect::new(x0, 0.0, x1, 50.0)), Appearance::default()).kind;
        Arc::new(Node { id: NodeId(id), kind, ..square(yellow(), true) })
    };
    let mut group = over_a_member(blended(
        Node::new(NodeId(901), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::scale(2.0) }),
        BlendMode::Multiply,
    ));
    group.knockout = Knockout::On;
    let mut d = over_inks(group);
    let art = Node::group(NodeId(912), vec![part(910, 0.0, 30.0), part(911, 49.0, 50.0)]);
    d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(art) });
    let mut r = Renderer::new();
    let mut black = |d: &Document| proof::sample_plate(&mut r, d, &proof::ProofSetup::default(), "Black", Point::new(45.0, 25.0)).unwrap().round();
    assert_eq!(black(&d), 50.0, "at twice its size the bar reaches 60 pt");
    d.set_symbol_nine_slice("Art", vectorcraft_doc::SymbolNineSlice::new(0.7, 0.1, 0.1, 0.1));
    assert_eq!(black(&d), 80.0, "left of the guide it keeps its width of 30 pt");
}

/// Where an object keeps a translucent fill on the plate and loses its overprinting stroke, the fill knocks out what is
/// below it once. The half of the stroke outside the fill hides the member below it, so the page shows there. So it is
/// with a Transform effect on the object or on the fill, which only moves them, here by nothing.
#[test]
fn a_translucent_fill_beside_an_overprinting_stroke_without_ink_knocks_out_once() {
    let transform = || vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({}), visible: true };
    let look = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.4)), yellow(), 4.0);
    let mut above = Node::path(NodeId(901), shapes::rectangle(Rect::new(10.0, 0.0, 100.0, 100.0)), look);
    above.appearance.fill_mut().unwrap().opacity = 0.5;
    above.appearance.stroke_mut().unwrap().overprint = true;
    let (mut moved, mut moved_fill) = (above.clone(), above.clone());
    moved.appearance.effects.push(transform());
    moved_fill.appearance.fill_mut().unwrap().effects.push(transform());
    let plain = {
        let mut above = above.clone();
        above.appearance.stroke_mut().unwrap().paint = Paint::None;
        let mut group = over_a_member(blended(above, BlendMode::Multiply));
        group.knockout = Knockout::On;
        black_over_a_member(&mut Renderer::new(), &over_inks(group))
    };
    for (what, above) in [("no effect", above), ("an effect on the object", moved), ("an effect on the fill", moved_fill)] {
        let mut group = over_a_member(blended(above, BlendMode::Multiply));
        group.knockout = Knockout::On;
        let d = over_inks(group);
        assert_eq!(black_over_a_member(&mut Renderer::new(), &d), plain, "{what}: as without the stroke");
        let stroke = proof::sample_plate(&mut Renderer::new(), &d, &proof::ProofSetup::default(), "Black", Point::new(9.0, 50.0)).unwrap().round();
        assert!((49.0..=51.0).contains(&stroke), "{what}: the stroke shows the page: {stroke}");
    }
}

/// Build an instance whose symbol can lose paint in the preview.
fn blended_instance(id: u64, symbol: impl Into<String>) -> Node {
    blended(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY }), BlendMode::Multiply)
}

/// Prepare the black plate without drawing it.
fn prepared_black(d: &Document) -> Document {
    prepare_black(d, &mut None)
}

/// Prepare the black plate with the cache from an earlier frame.
fn prepare_black(d: &Document, kept: &mut Option<proof::Prepared>) -> Document {
    let proof = proof::ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() };
    let opts = RenderOptions { proof: Some(proof), ..Default::default() };
    proof::prepare(d, &opts, kept).into_owned()
}

/// An overprinting stroke without ink on the plate is hidden and still measured where an effect follows it: an Outline
/// Stroke effect on the object or on its fill draws the outline of that stroke, and `strokeBounds` measures it. A
/// Transform effect only moves it. The plate keeps what is below the object with each of them.
#[test]
fn an_inkless_stroke_that_an_effect_follows_is_only_measured() {
    let cases = [("distort.transform", false, [false, false]), ("distort.twist", true, [true, false]), ("path.outlineStroke", false, [true, true])];
    for (id, measures_strokes, keeps) in cases {
        for (on_fill, keeps) in [false, true].into_iter().zip(keeps) {
            let mut n = Node::path(NodeId(901), shapes::rectangle(Rect::new(10.0, 0.0, 100.0, 100.0)), Appearance::basic(yellow(), yellow(), 12.0));
            n.appearance.stroke_mut().unwrap().overprint = true;
            n.appearance.fill_mut().unwrap().overprint = true;
            let effect =
                vectorcraft_doc::Effect { id: id.into(), params: serde_json::json!({"strokeBounds": measures_strokes, "angle": 0}), visible: true };
            if on_fill {
                n.appearance.fill_mut().unwrap().effects.push(effect);
            } else {
                n.appearance.effects.push(effect);
            }
            let d = over_inks(blended(n, BlendMode::Multiply));
            let shown = prepared_black(&d);
            let look = &shown.layers[0].children().unwrap().last().unwrap().appearance;
            let (fill, stroke) = (look.fill().unwrap(), look.stroke().unwrap());
            let what = format!("{id}, on the fill: {on_fill}");
            assert!(fill.paint.is_none(), "{what}");
            assert_eq!((!stroke.paint.is_none(), !stroke.visible, stroke.measure_in_clip_fill), (keeps, keeps, keeps), "{what}");
            let black = proof::sample_plate(&mut Renderer::new(), &d, &proof::ProofSetup::default(), "Black", Point::new(13.0, 50.0));
            assert_eq!(black.unwrap().round(), 50.0, "{what}: the ink below the stroke");
        }
    }
}

/// The extra shape, if preparation wrapped this object.
fn extra_shape(n: &Arc<Node>) -> Option<&Node> {
    let [shape, _] = n.children()?.as_slice() else { return None };
    vectorcraft_doc::overprint::only_knocks_out(shape).then_some(shape.as_ref())
}

/// A long symbol chain cannot contribute paint beyond the drawing limit.
#[test]
fn the_preview_stops_looking_for_lost_paint_in_deep_symbols() {
    let mut group = over_a_member(blended_instance(901, "S0"));
    group.knockout = Knockout::On;
    group.children_mut().unwrap().push(Arc::new(blended_instance(903, "S199")));
    let mut d = over_inks(group);
    for i in 0_u64..200 {
        let art = if i == 199 { Node { id: NodeId(1000 + i), ..square(yellow(), true) } } else { blended_instance(1000 + i, format!("S{}", i + 1)) };
        d.symbols.push(Symbol { name: format!("S{i}"), art: Arc::new(art), dynamic: false });
    }
    let shown = prepared_black(&d);
    let group = shown.layers[0].children().unwrap().last().unwrap();
    let members = group.children().unwrap();
    assert_eq!([extra_shape(&members[1]).is_some(), extra_shape(&members[2]).is_some()], [false, true]);
}

/// Two large symbols in separate knockout groups share the same frame allowance.
#[test]
fn the_preview_shares_one_symbol_copy_limit_across_knockout_shapes() {
    let group = |id, instance| {
        let mut n = Node::group(NodeId(id), vec![Arc::new(blended_instance(instance, "Art"))]);
        n.knockout = Knockout::On;
        Arc::new(n)
    };
    let mut d = over_inks(Node::group(NodeId(0), vec![group(902, 903), group(904, 905)]));
    let hidden = Arc::new(Node { visible: false, ..Node::group(NodeId(911), vec![]) });
    let mut parts = vec![hidden; 50_000];
    parts.push(Arc::new(Node { id: NodeId(912), ..square(yellow(), true) }));
    d.symbols.push(Symbol { name: "Art".into(), art: Arc::new(Node::group(NodeId(910), parts)), dynamic: false });
    let expanded = |shown: &Document, id| {
        let member = &shown.node(NodeId(id)).unwrap().children().unwrap()[0];
        let placed = &extra_shape(member).unwrap().children().unwrap()[0];
        placed.visible && matches!(placed.kind, NodeKind::Group { .. })
    };
    let mut kept = None;
    let mut first_only = d.clone();
    first_only.remove(NodeId(904)).unwrap();
    assert!(expanded(&prepare_black(&first_only, &mut kept), 902));
    let shown = prepare_black(&d, &mut kept);
    assert_eq!([902, 904].map(|id| expanded(&shown, id)), [true, false]);

    d.remove(NodeId(902)).unwrap();
    let fresh = prepared_black(&d);
    assert!(expanded(&fresh, 904));
    let shown = prepare_black(&d, &mut kept);
    assert!(shown.node(NodeId(904)) == fresh.node(NodeId(904)), "the remaining group matches a fresh preparation");
}

/// A knockout shape can hold the art of a symbol that loses no paint itself, beside a path that does. When only that
/// symbol changes, the preview does not keep the shape of the earlier frame. When nothing changes, it keeps it.
#[test]
fn a_kept_knockout_shape_follows_a_symbol_that_loses_no_paint() {
    let mut instance = Node { id: NodeId(903), ..blended_instance(903, "Art") };
    instance.blend = BlendMode::Normal;
    instance.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({}), visible: true });
    let above = Node::group(NodeId(901), vec![Arc::new(Node { id: NodeId(904), ..square(yellow(), true) }), Arc::new(instance)]);
    let mut group = over_a_member(blended(above, BlendMode::Multiply));
    group.knockout = Knockout::On;
    let mut d = over_inks(group);
    let black = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.7));
    let art = Arc::new(Node { id: NodeId(910), ..square(black, false) });
    d.symbols.push(Symbol { name: "Art".into(), art, dynamic: false });
    let mut kept = None;
    let member = |shown: &Document| shown.layers[0].children().unwrap().last().unwrap().children().unwrap()[1].clone();
    let first = member(&prepare_black(&d, &mut kept));
    assert!(extra_shape(&first).is_some(), "the group has a shape of its own");
    assert!(Arc::ptr_eq(&first, &member(&prepare_black(&d, &mut kept))), "an unchanged document keeps it");
    Arc::make_mut(&mut d.symbols[0].art).transform(Affine::scale(0.5), false);
    let (shown, fresh) = (member(&prepare_black(&d, &mut kept)), member(&prepared_black(&d)));
    assert!(fresh != first, "the shape shows the art of the symbol");
    assert!(shown == fresh, "the kept frame does not hold the earlier art");
}

/// The art of a symbol is counted once in a frame, also where its copies no longer fit.
#[test]
fn the_preview_counts_the_art_of_a_symbol_once_in_a_frame() {
    let groups = (0..5).map(|i| {
        let mut n = Node::group(NodeId(920 + i), vec![Arc::new(blended_instance(930 + i, "Art"))]);
        n.knockout = Knockout::On;
        Arc::new(n)
    });
    let mut d = over_inks(Node::group(NodeId(0), groups.collect()));
    let hidden = Arc::new(Node { visible: false, ..Node::group(NodeId(911), vec![]) });
    let mut parts = vec![hidden; 50_000];
    parts.push(Arc::new(Node { id: NodeId(912), ..square(yellow(), true) }));
    d.symbols.push(Symbol { name: "Art".into(), art: Arc::new(Node::group(NodeId(910), parts)), dynamic: false });
    let before = proof::SHAPE_OBJECTS_COUNTED.get();
    prepared_black(&d);
    assert_eq!(proof::SHAPE_OBJECTS_COUNTED.get() - before, 50_002);
}

/// The preview hides the shape's instance when the art fits but its slices exceed the frame allowance.
#[test]
fn the_preview_leaves_no_partial_shape_when_symbol_slices_exceed_the_limit() {
    let stops = vec![GradientStop::new(0.0, Color::cmyk(0.0, 0.0, 1.0, 0.0)), GradientStop::new(1.0, Color::cmyk(1.0, 0.0, 0.5, 0.0))];
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let part = Arc::new(Node { id: NodeId(911), ..square(gradient, true) });
    let art = Node::group(NodeId(910), vec![part; 4_000]);
    let xf = Affine::scale(2.0);
    let instance = Node::new(NodeId(901), NodeKind::SymbolInstance { symbol: "Art".into(), xf });
    let mut group = over_a_member(blended(instance, BlendMode::Multiply));
    group.knockout = Knockout::On;
    let mut d = over_inks(group);
    d.symbols.push(Symbol { name: "Art".into(), art: Arc::new(art), dynamic: false });
    let shape_root = |shown: &Document| {
        let group = shown.layers[0].children().unwrap().last().unwrap();
        extra_shape(&group.children().unwrap()[1]).unwrap().children().unwrap()[0].clone()
    };
    let whole = shape_root(&prepared_black(&d));
    assert!(whole.visible && matches!(whole.kind, NodeKind::Group { .. }));
    d.set_symbol_nine_slice("Art", vectorcraft_doc::SymbolNineSlice::new(0.2, 0.2, 0.2, 0.2));
    assert!(d.symbol_slice_map("Art", xf).is_some());
    let sliced = shape_root(&prepared_black(&d));
    assert!(!sliced.visible && matches!(sliced.kind, NodeKind::SymbolInstance { .. }));
}

/// The extra shape keeps only the lost stroke, including when 9-slice guides place it.
#[test]
fn a_symbol_fill_that_stays_on_the_plate_is_outside_the_extra_shape() {
    let look = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.4)), yellow(), 4.0);
    let mut art = Node::path(NodeId(910), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), look);
    art.appearance.fill_mut().unwrap().opacity = 0.5;
    art.appearance.stroke_mut().unwrap().overprint = true;
    let xf = Affine::scale(2.0);
    let instance = Node::new(NodeId(901), NodeKind::SymbolInstance { symbol: "Art".into(), xf });
    let mut group = over_a_member(blended(instance, BlendMode::Multiply));
    group.knockout = Knockout::On;
    let mut d = over_inks(group);
    d.symbols.push(Symbol { name: "Art".into(), art: Arc::new(art), dynamic: false });
    for sliced in [false, true] {
        if sliced {
            d.set_symbol_nine_slice("Art", vectorcraft_doc::SymbolNineSlice::new(0.2, 0.2, 0.2, 0.2));
            assert!(d.symbol_slice_map("Art", xf).is_some());
        }
        let shown = prepared_black(&d);
        let look = &shown.symbol("Art").unwrap().art.appearance;
        let fill = look.fill().unwrap();
        assert!(!fill.paint.is_none());
        assert_eq!(fill.opacity, 0.5);
        assert!(look.stroke().unwrap().paint.is_none());
        let group = shown.layers[0].children().unwrap().last().unwrap();
        let shape = extra_shape(&group.children().unwrap()[1]).unwrap();
        let art = &shape.children().unwrap()[0].children().unwrap()[0];
        assert_eq!(art.appearance.fill().unwrap().paint, Paint::None);
        assert_eq!(art.appearance.stroke().unwrap().paint, yellow());
    }
}

/// A replacement group blocks inherited knockout and keeps an explicit setting.
#[test]
fn a_symbol_shape_does_not_pass_inherited_knockout_into_its_art() {
    for (setting, expected) in [(Knockout::Neutral, Knockout::Off), (Knockout::On, Knockout::On), (Knockout::Off, Knockout::Off)] {
        let mut instance = blended_instance(901, "Art");
        instance.knockout = setting;
        let mut group = over_a_member(instance);
        group.knockout = Knockout::On;
        let mut d = over_inks(group);
        d.symbols.push(Symbol { name: "Art".into(), art: Arc::new(square(yellow(), true)), dynamic: false });
        let shown = prepared_black(&d);
        let group = shown.layers[0].children().unwrap().last().unwrap();
        let shape = extra_shape(&group.children().unwrap()[1]).unwrap();
        assert_eq!(shape.children().unwrap()[0].knockout, expected);
    }
}

/// A symbol root draws when hidden, but its hidden child does not.
#[test]
fn the_preview_draws_a_hidden_symbol_root_in_its_knockout_shape() {
    let mut group = over_a_member(blended_instance(901, "Art"));
    group.knockout = Knockout::On;
    let mut d = over_inks(group);
    let art = Arc::new(Node { id: NodeId(910), visible: false, ..square(yellow(), true) });
    d.symbols.push(Symbol { name: "Art".into(), art: art.clone(), dynamic: false });
    assert_eq!(black_over_a_member(&mut Renderer::new(), &d), [50.0, 50.0]);
    d.symbols[0].art = Arc::new(Node { visible: false, ..Node::group(NodeId(911), vec![art]) });
    assert_eq!(black_over_a_member(&mut Renderer::new(), &d), [80.0, 50.0]);
}

/// What the view hides in an element knocks nothing out.
#[test]
fn a_member_hidden_in_the_view_is_not_in_the_knockout_shape_of_its_group() {
    let mut corner = square(yellow(), true);
    corner.kind = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default()).kind;
    corner.id = NodeId(910);
    let whole = Node { id: NodeId(911), ..square(yellow(), true) };
    let element = blended(Node::group(NodeId(901), vec![Arc::new(corner), Arc::new(whole)]), BlendMode::Multiply);
    let mut group = over_a_member(element);
    group.knockout = Knockout::On;
    let d = over_inks(group);
    let mut r = Renderer::new();
    let mut gray = |hidden: Option<NodeId>| {
        let proof = proof::ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() };
        let opts = RenderOptions { background: Some([255; 4]), proof: Some(proof), hidden: hidden.into_iter().collect(), ..Default::default() };
        r.render(&d, 100, 100, Affine::IDENTITY, &opts).pixel(25, 50)[0]
    };
    let (shown, hidden) = (gray(None), gray(Some(NodeId(911))));
    assert!((126..=129).contains(&shown), "the page's 50% black: {shown}");
    assert!((50..=52).contains(&hidden), "the member's 80% black: {hidden}");
}

/// The shape of an overprinting object follows the knockout setting of the group and of the page around it, also when
/// the renderer keeps the art of its last frame.
#[test]
fn a_kept_preview_follows_the_knockout_setting_around_an_overprinting_object() {
    let mut d = over_inks(over_a_member(blended(square(yellow(), true), BlendMode::Multiply)));
    let group = d.layers[0].children().unwrap()[2].id;
    let mut r = Renderer::new();
    assert_eq!(black_over_a_member(&mut r, &d), [80.0, 50.0], "without a knockout");
    d.node_mut(group).unwrap().knockout = Knockout::On;
    assert_eq!(black_over_a_member(&mut r, &d), [50.0, 50.0], "a knockout group");
    // The member below changes, and the yellow with its shape is kept.
    let id = d.node(group).unwrap().children().unwrap()[0].id;
    d.node_mut(id).unwrap().opacity = 0.5;
    assert_eq!(black_over_a_member(&mut r, &d), [50.0, 50.0], "a member that changed");
    d.node_mut(id).unwrap().opacity = 1.0;
    d.node_mut(group).unwrap().knockout = Knockout::Neutral;
    assert_eq!(black_over_a_member(&mut r, &d), [80.0, 50.0], "no knockout again");
    // On a page that is a knockout group only the paper is below its elements.
    d.page_knockout = true;
    assert_eq!(black_over_a_member(&mut r, &d), [0.0, 0.0], "a knockout page");
}

/// The layer of an opacity mask that is being edited is drawn apart from the page, so on a page that is a knockout
/// group its art gets no knockout shape. It gets one when it becomes a layer of the page.
#[test]
fn the_layer_of_an_edited_mask_is_no_element_of_a_knockout_page() {
    let mut d = over_inks(over_a_member(blended(square(yellow(), true), BlendMode::Multiply)));
    let edited = Node { id: NodeId(950), ..Node::clone(&d.layers[0]) };
    d.layers.push(Arc::new(edited));
    d.mask_edit = Some(vectorcraft_doc::MaskEdit { object: NodeId(951), layer: NodeId(950) });
    let proof = proof::ProofSetup { separations: Some(vec!["Black".into()]), ..Default::default() };
    let opts = RenderOptions { proof: Some(proof), ..Default::default() };
    let mut kept = None;
    let mut layers = |d: &Document| {
        let layers = proof::prepare(d, &opts, &mut kept).layers.clone();
        assert_eq!(layers.len(), 2);
        layers
    };
    let plain = layers(&d);
    d.page_knockout = true;
    let edited = layers(&d);
    assert_ne!(edited[0], plain[0], "a layer of the page");
    assert_eq!(edited[1], plain[1], "the layer of the mask");
    d.mask_edit = None;
    let left = layers(&d);
    assert_eq!(left[0], edited[0]);
    assert_ne!(left[1], plain[1], "a layer of the page again");
}

/// A symbol instance in Multiply that stains its art black prints on the black plate, though the symbol's own yellow
/// doesn't.
#[test]
fn a_stained_instance_in_multiply_keeps_its_stain() {
    let mut instance = Node::new(NodeId(902), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
    instance.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)))));
    let mut d = over_inks(blended(instance, BlendMode::Multiply));
    d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(square(yellow(), true)) });
    assert_eq!(inks(&d)[1], 100.0);
    // So does one that a Repeater gave a sampled color.
    let mut instance = Node::new(NodeId(902), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
    instance.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0))));
    let mut d = over_inks(blended(instance, BlendMode::Multiply));
    d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(square(yellow(), true)) });
    assert_eq!(inks(&d)[1], 100.0, "a sampled color");
    // And the copies of a live Repeater that takes their color from its backdrop, black here.
    let part = |id: u64, r: Rect, fill: Paint| {
        let mut n = Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(fill, Paint::None, 0.0));
        n.appearance.items.iter_mut().for_each(|item| *item.overprint_mut() = true);
        Arc::new(n)
    };
    let source = part(920, Rect::new(-20.0, -20.0, 20.0, 20.0), yellow());
    let mut spec = RepeatSpec::repeater(vec![source], part(921, Rect::new(30.0, 30.0, 70.0, 70.0), Paint::None));
    let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    (grid.clipped, grid.fixed_tile_count, grid.backdrop.colorizer) = (false, true, BackdropMode::BackdropContent);
    grid.backdrop.sample = Some(Arc::new(BackdropSample::new(1, 1, Affine::scale(100.0), vec![[0; 3]]).unwrap()));
    let repeater = blended(Node::new(NodeId(922), NodeKind::Repeat(spec)), BlendMode::Multiply);
    let [_, black, _] = inks(&over_inks(repeater));
    assert!(black > 80.0, "the copies of a Repeater: {black}");
}

/// A black shadow of an overprinting yellow object in Multiply shows on the black plate, though the object doesn't. So
/// does the shadow of its fill, and that of the frame of area type.
#[test]
fn an_overprinting_object_in_multiply_keeps_its_shadow() {
    let params = serde_json::json!({"x": 40, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#000000"});
    let shadow = Effect { id: "stylize.dropShadow".into(), params, visible: true };
    let object = |of_object: bool, of_fill: bool| {
        let mut n = Node::path(NodeId(900), shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 90.0)), Appearance::basic(yellow(), Paint::None, 0.0));
        let fill = n.appearance.fill_mut().unwrap();
        fill.overprint = true;
        fill.effects.extend(of_fill.then(|| shadow.clone()));
        n.appearance.effects.extend(of_object.then(|| shadow.clone()));
        let d = over_inks(blended(n, BlendMode::Multiply));
        proof::sample_plate(&mut Renderer::new(), &d, &proof::ProofSetup::default(), "Black", Point::new(65.0, 50.0)).unwrap()
    };
    let mut frame = Appearance::basic(yellow(), Paint::None, 0.0);
    frame.fill_mut().unwrap().overprint = true;
    frame.effects.push(shadow.clone());
    let mut text = TextObject::point(Point::ZERO, "", CharStyle::default());
    text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 90.0)) };
    text.type_path_paint = Some(Box::new(frame));
    let d = over_inks(blended(Node::new(NodeId(903), NodeKind::Text(Box::new(text))), BlendMode::Multiply));
    let of_frame = proof::sample_plate(&mut Renderer::new(), &d, &proof::ProofSetup::default(), "Black", Point::new(65.0, 50.0)).unwrap();
    assert!(of_frame > 80.0, "of the frame: {of_frame}");
    let [of_object, of_fill, none] = [object(true, false), object(false, true), object(false, false)];
    assert!(of_object > 80.0 && of_fill > 80.0, "of the object: {of_object}, of the fill: {of_fill}");
    assert!((none - 50.0).abs() < 1.0, "without a shadow: {none}");
}

/// The steps of a blend mix the paints of its keys: between an overprinting yellow and an overprinting black, the middle
/// step has half the black.
#[test]
fn the_steps_of_a_blend_in_multiply_mix_the_inks_of_its_keys() {
    let key = |id: u64, x: f64, fill: Paint| {
        let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 30.0, 100.0)), Appearance::basic(fill, Paint::None, 0.0));
        n.appearance.fill_mut().unwrap().overprint = true;
        Arc::new(n)
    };
    let children = vec![key(910, 0.0, yellow()), key(911, 70.0, Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)))];
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let blend = blended(Node::new(NodeId(912), NodeKind::Blend { children, spec }), BlendMode::Multiply);
    // Half black over half black: as before, the blend also darkens it with itself.
    let [_, black, _] = inks(&over_inks(blend));
    assert!((60.0..90.0).contains(&black), "{black}");
}

/// Type whose characters overprint, and a gradient with no black in any stop, leave the black below them too.
#[test]
fn overprinting_type_and_gradients_leave_the_inks_they_lack() {
    let style = CharStyle { font_family: "Source Sans 3".into(), size: 90.0, fill: yellow(), overprint_fill: true, ..Default::default() };
    let text = Node::new(NodeId(903), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 90.0), "H", style))));
    let stops = vec![GradientStop::new(0.0, Color::cmyk(0.0, 0.0, 1.0, 0.0)), GradientStop::new(1.0, Color::cmyk(1.0, 0.0, 0.5, 0.0))];
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    for (what, art) in [("type", text), ("a gradient", square(gradient, true))] {
        let d = over_inks(blended(art, BlendMode::Multiply));
        // The lightest and darkest pixel of a plate.
        let range = |plate: &str| {
            let separations = Some(vec![plate.to_string()]);
            let proof = proof::ProofSetup { separations, ..Default::default() };
            let opts = RenderOptions { background: Some([255; 4]), proof: Some(proof), ..Default::default() };
            let shown = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts);
            let levels = || shown.pixels.as_chunks::<4>().0.iter().map(|p| p[0]);
            (levels().min().unwrap(), levels().max().unwrap())
        };
        let (dark, light) = range("Black");
        assert!(dark == light && (126..=129).contains(&dark), "{what}: 50% black everywhere, {dark} to {light}");
        let (dark, light) = range("Red Ink");
        assert!(dark == light && (100..=104).contains(&dark), "{what}: 60% of the spot ink everywhere, {dark} to {light}");
        let (dark, light) = range("Yellow");
        assert!(dark < light, "{what} shows, {dark} to {light}");
    }
}

/// The preview keeps the art it prepared between frames, for the plate shown. The member of the group is the same
/// object throughout.
#[test]
fn a_kept_preview_follows_the_blend_mode_of_a_group() {
    for (plate, want) in [("Yellow", [100.0, 0.0, 100.0, 100.0]), ("Black", [50.0; 4]), ("Red Ink", [60.0; 4])] {
        let mut d = over_inks(Node::group(NodeId(901), vec![Arc::new(square(yellow(), true))]));
        let mut r = Renderer::new();
        let shown = [BlendMode::Normal, BlendMode::Screen, BlendMode::Normal, BlendMode::Multiply].map(|mode| {
            let layer = Arc::make_mut(&mut d.layers[0]);
            Arc::make_mut(layer.children_mut().unwrap().last_mut().unwrap()).blend = mode;
            ink_in(&mut r, &d, plate)
        });
        assert_eq!(shown, want, "{plate}");
    }
}

/// Overprint Preview, and Separations Preview of all plates, show an overprinting object in Multiply as they show it
/// without the overprint: Multiply leaves the inks below too.
#[test]
fn the_combined_previews_do_not_darken_below_an_overprinting_object_in_multiply() {
    let proof =
        proof::ProofSetup { separations: Some(["Cyan", "Magenta", "Yellow", "Black", "Red Ink"].map(String::from).to_vec()), ..Default::default() };
    let overprint = RenderOptions { background: Some([255; 4]), overprint_preview: true, ..Default::default() };
    let separations = RenderOptions { background: Some([255; 4]), proof: Some(proof), ..Default::default() };
    let cyan = || Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    for (what, opts) in [("Overprint Preview", overprint), ("Separations Preview", separations)] {
        let pixel = |art: Node| Renderer::new().render(&over_inks(art), 100, 100, Affine::IDENTITY, &opts).pixel(50, 50);
        let multiplied = |overprint| pixel(blended(square(cyan(), overprint), BlendMode::Multiply));
        assert_eq!(multiplied(true), multiplied(false), "{what}");
        assert_ne!(multiplied(true), pixel(square(Paint::None, false)), "{what}: the cyan shows");
        // Type, whose characters overprint.
        let darkest = |blend, overprint| {
            let style = CharStyle { font_family: "Source Sans 3".into(), size: 90.0, fill: cyan(), overprint_fill: overprint, ..Default::default() };
            let text = Node::new(NodeId(903), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 90.0), "H", style))));
            let shown = Renderer::new().render(&over_inks(blended(text, blend)), 100, 100, Affine::IDENTITY, &opts);
            shown.pixels.as_chunks::<4>().0.iter().map(|p| [p[0], p[1], p[2]]).min().unwrap()
        };
        assert_eq!(darkest(BlendMode::Multiply, true), darkest(BlendMode::Multiply, false), "{what}: type");
        assert_ne!(darkest(BlendMode::Multiply, true), darkest(BlendMode::Normal, false), "{what}: type multiplies");
    }
}
