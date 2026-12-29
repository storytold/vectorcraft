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

/// An overprinting yellow has no shape on the black plate, so in a knockout group it leaves the black of the member below
/// it too, as on the printed PDF plates.
#[test]
fn an_overprinting_object_without_ink_knocks_nothing_out_in_a_knockout_group() {
    for (what, group_blends, over_member) in [("the group in Multiply", true, 90.0), ("the yellow in Multiply", false, 80.0)] {
        let left = shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 100.0));
        let member = Node::path(NodeId(900), left, Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.8)), Paint::None, 0.0));
        let mut above = square(yellow(), true);
        above.id = NodeId(901);
        let mut group = Node::group(NodeId(902), vec![Arc::new(member), Arc::new(above)]);
        group.knockout = Knockout::On;
        if group_blends {
            group.blend = BlendMode::Multiply;
        } else {
            Arc::make_mut(&mut group.children_mut().unwrap()[1]).blend = BlendMode::Multiply;
        }
        let d = over_inks(group);
        let mut r = Renderer::new();
        let black =
            [25.0, 75.0].map(|x| proof::sample_plate(&mut r, &d, &proof::ProofSetup::default(), "Black", Point::new(x, 50.0)).unwrap().round());
        assert_eq!(black, [over_member, 50.0], "{what}: over the member and over the page");
    }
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
