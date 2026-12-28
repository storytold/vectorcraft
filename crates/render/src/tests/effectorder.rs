//! Shadows, glows, blurs and Feather work on what the effects listed before them paint.

use std::sync::Arc;

use craft_geom::{Point, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::text::{CharStyle, TextObject};
use vectorcraft_doc::{Appearance, AppearanceItem, Effect, FillLayer, ImageBlob, ImageObject, Node, NodeKind, StrokeLayer};

use crate::*;

const SIDE: u32 = 100;
/// How far right of the art [`shadow`] falls.
const SHIFT: u32 = 45;

fn fx(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// A black shadow with sharp edges, [`SHIFT`] right of what it falls from.
fn shadow() -> Effect {
    fx("stylize.dropShadow", json!({"x": SHIFT, "y": 0, "blur": 0, "opacity": 100, "color": "#000000", "mode": "normal"}))
}

fn blur() -> Effect {
    fx("blur.gaussian", json!({"radius": 2}))
}

fn feather() -> Effect {
    fx("stylize.feather", json!({"radius": 2}))
}

fn glow(id: &str) -> Effect {
    fx(id, json!({"blur": 4, "opacity": 100, "color": "#ff0000", "mode": "normal"}))
}

fn square() -> Node {
    let path = shapes::rectangle(Rect::new(14.0, 40.0, 34.0, 60.0));
    Node::path(NodeId(0), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
}

fn with_effects(mut n: Node, effects: Vec<Effect>) -> Node {
    n.appearance.effects = effects;
    n
}

fn group(mut n: Node, effects: Vec<Effect>) -> Node {
    n.id = NodeId(9001);
    with_effects(Node::group(NodeId(0), vec![Arc::new(n)]), effects)
}

fn doc_with(mut n: Node) -> Document {
    let mut d = Document::new(f64::from(SIDE), f64::from(SIDE));
    n.id = d.alloc_id();
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// A black 20×20 image with the given alpha and its top-left corner at (14, 40).
fn image_doc(alpha: u8, effects: Vec<Effect>) -> Document {
    let pixels = [0, 0, 0, alpha].repeat(400);
    let image = craft_image_codecs::Image::from_raw(20, 20, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, pixels);
    let png = craft_image_codecs::encode(&image.unwrap(), craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default());
    let image = ImageObject {
        key: "black".into(),
        width: 20,
        height: 20,
        xf: Affine::translate((14.0, 40.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut d = doc_with(with_effects(Node::new(NodeId(0), NodeKind::Image(Box::new(image))), effects));
    d.images.insert("black".into(), ImageBlob::new("image/png", png.unwrap()));
    d
}

/// Black art in the left half of the page that takes `effects` on each kind of target.
fn targets(effects: &[Effect]) -> Vec<(&'static str, Document)> {
    let black = Paint::solid(Color::BLACK);
    let effects = || effects.to_vec();
    let mut layer = doc_with(square());
    Arc::make_mut(&mut layer.layers[0]).appearance.effects = effects();
    let style = CharStyle { size: 40.0, fill: black.clone(), ..Default::default() };
    let text = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(14.0, 60.0), "H", style))));
    let mut fill = square();
    fill.appearance.items = vec![AppearanceItem::Fill(FillLayer { effects: effects(), ..FillLayer::new(black.clone()) })];
    let mut stroke = square();
    stroke.appearance.items = vec![AppearanceItem::Stroke(StrokeLayer { effects: effects(), ..StrokeLayer::new(black, 6.0) })];
    vec![
        ("object", doc_with(with_effects(square(), effects()))),
        ("group", doc_with(group(square(), effects()))),
        ("layer", layer),
        ("type", doc_with(with_effects(text, effects()))),
        ("image", image_doc(255, effects())),
        ("fill", doc_with(fill)),
        ("stroke", doc_with(stroke)),
    ]
}

fn render_with(r: &mut Renderer, d: &Document, (width, height): (u32, u32), view: Affine) -> Rendered {
    r.render(d, width, height, view, &RenderOptions { background: Some([255; 4]), ..Default::default() })
}

fn render(d: &Document) -> Rendered {
    render_with(&mut Renderer::new(), d, (SIDE, SIDE), Affine::IDENTITY)
}

/// The largest difference of a channel between `a` and `b`, whose pixel (x, y) is compared with
/// `at(x, y)` of `b`, over the columns `xs`.
fn difference(a: &Rendered, b: &Rendered, xs: std::ops::Range<u32>, at: impl Fn(u32, u32) -> (u32, u32)) -> u8 {
    let mut most = 0;
    for y in 0..a.height {
        for x in xs.clone() {
            let (bx, by) = at(x, y);
            let apart = a.pixel(x, y).iter().zip(b.pixel(bx, by)).map(|(p, q)| p.abs_diff(q)).max().unwrap_or(0);
            most = most.max(apart);
        }
    }
    most
}

/// Every effect that softens or paints on the art does the same to its shadow, whichever of the two
/// is listed first, so the black shadow of black art looks as the art does.
#[test]
fn a_shadow_and_the_effects_beside_it_follow_the_listed_order_on_every_target() {
    let lists = [
        ("blur, shadow", vec![blur(), shadow()]),
        ("shadow, blur", vec![shadow(), blur()]),
        ("feather, shadow", vec![feather(), shadow()]),
        ("shadow, feather", vec![shadow(), feather()]),
        ("shadow, inner glow", vec![shadow(), glow("stylize.innerGlow")]),
    ];
    for (list, effects) in lists {
        for (target, d) in targets(&effects) {
            let drawn = render(&d);
            let ink = (5..45).map(|x| drawn.pixel(x, 50)[1]).min();
            assert!(ink < Some(200), "{list} on the {target}: the art is drawn");
            let apart = difference(&drawn, &drawn, 5..45, |x, y| (x + SHIFT, y));
            assert!(apart <= 4, "{list} on the {target}: the shadow differs from the art by {apart}");
        }
    }
}

/// An Inner Glow listed before a shadow stays out of it: the shadow falls from the glowing art's
/// whole shape in its own color.
#[test]
fn a_shadow_after_an_inner_glow_keeps_its_own_color() {
    let drawn = render(&doc_with(with_effects(square(), vec![glow("stylize.innerGlow"), shadow()])));
    // The first pixel inside the edge, where the glow is about 40% strong.
    let ([art, ..], [cast, ..]) = (drawn.pixel(14, 50), drawn.pixel(14 + SHIFT, 50));
    assert!(art > 60, "the glow colors the art's edge: {art}");
    assert_eq!(cast, 0, "and not the shadow");
}

/// A Darkness shadow cast from blurred red art keeps both its darkened red and its soft edge.
#[test]
fn a_darkness_shadow_takes_its_color_and_edge_from_blurred_art() {
    let mut n = square();
    n.appearance.fill_mut().unwrap().paint = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let dark =
        fx("stylize.dropShadow", json!({"shade": "darkness", "darkness": 50, "opacity": 100, "mode": "normal", "x": SHIFT, "y": 0, "blur": 0}));
    let drawn = render(&doc_with(with_effects(n, vec![blur(), dark])));
    let [art, ..] = drawn.pixel(24, 50);
    let [red, green, blue, _] = drawn.pixel(24 + SHIFT, 50);
    assert!(red < art && red.abs_diff(128) <= 2 && green <= 2 && blue <= 2, "shadow color: {red}, {green}, {blue}");
    let [_, art_edge, ..] = drawn.pixel(14, 50);
    let [_, shadow_edge, ..] = drawn.pixel(14 + SHIFT, 50);
    assert!(shadow_edge > green && shadow_edge < 255 && shadow_edge.abs_diff(art_edge) <= 4, "edge: {shadow_edge}, art: {art_edge}");
}

/// The second Inner Glow follows the alpha of the image and the first glow together.
#[test]
fn a_second_inner_glow_follows_the_first_on_a_translucent_image() {
    let first = glow("stylize.innerGlow");
    let mut second = first.clone();
    second.params["color"] = json!("#0000ff");
    let listed = render(&image_doc(128, vec![first.clone(), second.clone()]));
    let mut nested = image_doc(128, vec![first]);
    let layer = nested.layers[0].id;
    let image = &mut nested.children_mut(Some(layer)).unwrap()[0];
    // A group that represents a placed image shares the image's ID and uses its alpha for glows.
    *image = Arc::new(with_effects(Node::group(image.id, vec![image.clone()]), vec![second]));
    let nested = render(&nested);
    let apart = difference(&listed, &nested, 0..SIDE, |x, y| (x, y));
    assert!(apart <= 4, "the listed and grouped glows differ by {apart}");
}

/// A list of effects draws what groups around one another draw with one of the effects each.
#[test]
fn a_list_of_effects_draws_as_nested_groups_with_one_effect_each() {
    let outer = || glow("stylize.outerGlow");
    let lists = [
        ("blur, outer glow", vec![blur(), outer()]),
        ("outer glow, blur", vec![outer(), blur()]),
        ("feather, outer glow", vec![feather(), outer()]),
        ("blur, shadow, blur", vec![blur(), shadow(), blur()]),
        ("outer glow, blur, shadow", vec![outer(), blur(), shadow()]),
    ];
    for (list, effects) in lists {
        let mut nested = square();
        for (i, e) in effects.iter().enumerate() {
            nested = match i {
                0 => with_effects(nested, vec![e.clone()]),
                _ => {
                    nested.id = NodeId(9000 + i as u64);
                    with_effects(Node::group(NodeId(0), vec![Arc::new(nested)]), vec![e.clone()])
                }
            };
        }
        let (listed, nested) = (render(&doc_with(with_effects(square(), effects))), render(&doc_with(nested)));
        let apart = difference(&listed, &nested, 0..SIDE, |x, y| (x, y));
        assert!(apart <= 4, "{list}: {apart}");
        assert!(listed.pixel(24, 50)[1] < 40, "{list}: the art is drawn");
    }
}

/// Feather fades the edge made by Blur and transparent Rasterize.
#[test]
fn feather_fades_the_art_after_blur_and_transparent_rasterize() {
    let rasterize = fx("rasterize", json!({"background": "transparent", "useDocumentResolution": false, "resolution": 72}));
    let mut effects = vec![blur(), rasterize];
    let rasterized = render(&doc_with(with_effects(square(), effects.clone())));
    effects.push(feather());
    let feathered = render(&doc_with(with_effects(square(), effects)));
    let middle = feathered.pixel(24, 50)[0];
    let fringe = feathered.pixel(13, 50)[0];
    let before = rasterized.pixel(13, 50)[0];
    assert!(before < rasterized.pixel(5, 50)[0], "the blurred paint reaches outside the square");
    assert!(middle < fringe, "the middle keeps more ink than the fringe");
    assert!(fringe > before, "Feather fades the paint outside the square");
}

/// A view of the shadow alone, with the art that casts it outside, shows what the whole page does,
/// and so does the page drawn again from the rasters that a renderer keeps.
#[test]
fn a_view_of_the_shadow_alone_shows_the_listed_order() {
    for effects in [vec![blur(), shadow()], vec![shadow(), blur()], vec![feather(), shadow()], vec![shadow(), feather()]] {
        let ids: Vec<_> = effects.iter().map(|e| e.id.clone()).collect();
        let d = doc_with(with_effects(square(), effects));
        let mut renderer = Renderer::new();
        let page = render_with(&mut renderer, &d, (SIDE, SIDE), Affine::IDENTITY);
        let again = render_with(&mut renderer, &d, (SIDE, SIDE), Affine::IDENTITY);
        assert_eq!(page.pixels, again.pixels, "{ids:?}: drawn again");
        let left = 50;
        let part = render_with(&mut Renderer::new(), &d, (SIDE - left, SIDE), Affine::translate((-f64::from(left), 0.0)));
        assert!(part.pixel(69 - left, 50)[1] < 40, "{ids:?}: the shadow is in view");
        let apart = difference(&part, &page, 0..SIDE - left, |x, y| (x + left, y));
        assert!(apart <= 4, "{ids:?}: the part differs by {apart}");
    }
}

/// An Outer Glow without blur is a fringe a quarter of a raster pixel wide, and an Inner Glow listed
/// after it glows in the fringe too.
#[test]
fn an_inner_glow_reaches_the_fringe_of_an_outer_glow() {
    let outer = fx("stylize.outerGlow", json!({"blur": 0, "opacity": 100, "color": "#0000ff", "mode": "normal"}));
    let mut d = doc_with(with_effects(square(), vec![outer, glow("stylize.innerGlow")]));
    d.raster_effects_ppi = 18.0;
    // The fringe is 1 pt wide, and the view shows 13..14.25 across it at 40 pixels a point.
    let drawn = render_with(&mut Renderer::new(), &d, (50, 50), Affine::scale(40.0) * Affine::translate((-13.0, -50.0)));
    let [red, _, blue, _] = drawn.pixel(20, 25);
    assert!(red > 60 && blue < 220, "the glow's red over the fringe's blue: {red}, {blue}");
}

/// The pixels of a fill with a very long list of effects are not taken for those of the next fill.
#[test]
fn fills_with_long_effect_lists_keep_their_own_pixels() {
    let fills = |still: usize| {
        let fill = |color: Color, effects| AppearanceItem::Fill(FillLayer { effects, ..FillLayer::new(Paint::solid(color)) });
        let mut long = vec![fx("blur.gaussian", json!({"radius": 0})); still];
        long.extend([shadow(), blur()]);
        let mut n = square();
        n.appearance.items = vec![fill(Color::BLACK, long), fill(Color::rgb(0.0, 1.0, 0.0), vec![blur()])];
        render(&doc_with(n))
    };
    let (short, long) = (fills(0), fills(255));
    assert!(short.pixel(24, 50)[1] > 200 && short.pixel(24 + SHIFT, 50)[1] < 40, "a green fill over a black one with a shadow");
    assert_eq!(difference(&short, &long, 0..SIDE, |x, y| (x, y)), 0);
}

/// Blurs and shadows that take turns draw the art a number of times that grows with the square of
/// the list's length, not one that doubles with each, and a list past the limit still draws.
#[test]
fn effects_that_take_turns_draw_the_art_a_bounded_number_of_times() {
    let turns = |n: usize| {
        let turn = [
            fx("blur.gaussian", json!({"radius": 0.5})),
            fx("stylize.dropShadow", json!({"x": 1, "y": 0, "blur": 0, "opacity": 100, "color": "#000000", "mode": "normal"})),
        ];
        let effects = turn.iter().cycle().take(turn.len() * n).cloned().collect();
        let d = doc_with(with_effects(square(), effects));
        crate::frame::OFFSCREEN_PIXELS.set(0);
        let drawn = render(&d);
        assert!(drawn.pixel(24, 50)[1] < 40, "{n} turns: the art is drawn");
        crate::frame::OFFSCREEN_PIXELS.get()
    };
    let (three, six) = (turns(3), turns(6));
    assert!(three > 0);
    assert!(six < three * 12, "twice the list costs {six} pixels against {three}");
    turns(20);
}
