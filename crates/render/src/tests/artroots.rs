//! The outermost object of a symbol's art, of an opacity mask's art or of a brush's art draws with its effects as
//! the same object does on a layer, or in a group of that art.

use std::sync::Arc;

use craft_geom::{Affine, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization, PatternBrush, Scatter};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeKind, OpacityMask, Symbol};

use super::fontchange::fonts_steady;
use crate::{RenderOptions, Rendered, Renderer};

/// Gives the object that shows `art`, which lies around the origin, in a document.
type Place = fn(&mut Document, Node) -> Node;

const PLACES: &[(&str, Place)] = &[
    ("a symbol", in_symbol),
    ("an opacity mask", in_mask),
    ("a scatter brush", |d, art| in_brush(d, BrushKind::Scatter(Scatter { art, ..Default::default() }))),
    ("an art brush", |d, art| in_brush(d, BrushKind::Art(ArtBrush { art, colorization: Colorization::None, ..Default::default() }))),
    ("a pattern brush", |d, side| in_brush(d, BrushKind::Pattern(PatternBrush { side, colorization: Colorization::None, ..Default::default() }))),
];

fn fx(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// An opaque Drop Shadow without blur.
fn shadow(x: f64, y: f64, color: &str) -> Effect {
    fx("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": x, "y": y, "blur": 0, "color": color}))
}

/// The looks that depend on what an effect draws from: the second of two shadows falls from the first one too, and
/// a glow is as strong around half-opaque art as around opaque art.
fn stacked_looks() -> [(&'static str, Vec<Effect>); 2] {
    let glow = fx("stylize.outerGlow", json!({"mode": "normal", "opacity": 100, "blur": 8, "color": "#00ff00"}));
    [("two shadows", vec![shadow(12.0, 0.0, "#ff0000"), shadow(0.0, 12.0, "#00ff00")]), ("a glow", vec![glow])]
}

/// A group around the origin with `effects`: a cyan square of 8 points in the middle of a yellow one of 20 points,
/// both half opaque.
fn squares(d: &mut Document, effects: &[Effect]) -> Node {
    let members = [(10.0, Color::rgb(1.0, 1.0, 0.0)), (4.0, Color::rgb(0.0, 1.0, 1.0))].map(|(half, color)| {
        let path = shapes::rectangle(Rect::new(-half, -half, half, half));
        let mut square = Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        square.opacity = 0.5;
        Arc::new(square)
    });
    let mut group = Node::group(d.alloc_id(), members.to_vec());
    group.appearance.effects = effects.to_vec();
    group
}

/// `art` in the middle of the page.
fn centered(mut art: Node) -> Node {
    art.transform(Affine::translate((50.0, 50.0)), false);
    art
}

/// An instance in the middle of the page.
fn in_symbol(d: &mut Document, art: Node) -> Node {
    d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(art) });
    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::translate((50.0, 50.0)) })
}

/// A black square as large as the page, which shows where `art`, its opacity mask in the middle of the page, is light.
fn in_mask(d: &mut Document, art: Node) -> Node {
    let whole = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    let mut masked = Node::path(d.alloc_id(), whole, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(centered(art), true)));
    masked
}

/// A line across the page whose stroke has a brush of `kind`.
fn in_brush(d: &mut Document, kind: BrushKind) -> Node {
    vectorcraft_brush::store(d, &[Brush { name: "Art".into(), kind }]);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("Art".into());
    Node::path(d.alloc_id(), shapes::line((20.0, 50.0).into(), (80.0, 50.0).into()), look)
}

/// A page of 100 by 100 points with the object that `make` gives.
fn page(make: impl FnOnce(&mut Document) -> Node) -> Document {
    let mut d = Document::new(100.0, 100.0);
    let n = make(&mut d);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
    d
}

fn draw(r: &mut Renderer, d: &Document, view: Affine) -> Rendered {
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    r.render(d, 100, 100, view, &opts)
}

fn picture(d: &Document) -> Rendered {
    draw(&mut Renderer::new(), d, Affine::IDENTITY)
}

/// The largest difference between two pictures' channels.
fn worst(a: &Rendered, b: &Rendered) -> u8 {
    a.pixels.iter().zip(&b.pixels).map(|(a, b)| a.abs_diff(*b)).max().unwrap()
}

#[test]
fn effects_of_the_outermost_group_show_as_those_of_a_group_in_it() {
    let pathfinder = ["pathfinder.subtract", "pathfinder.exclude"].map(|id| (id, vec![fx(id, json!({}))]));
    for (place, shown) in PLACES {
        let picture = |effects: &[Effect], in_a_group: bool| {
            picture(&page(|d| {
                let mut art = squares(d, effects);
                if in_a_group {
                    art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
                }
                shown(d, art)
            }))
        };
        let plain = picture(&[], false);
        for (look, effects) in pathfinder.iter().chain(&stacked_looks()) {
            let (outermost, inner) = (picture(effects, false), picture(effects, true));
            assert!(worst(&inner, &plain) > 40, "{look} changes the art of {place}");
            let off = worst(&outermost, &inner);
            assert!(off <= 1, "{look} on the art of {place}: a channel is {off} off the same group in another one");
        }
    }
}

#[test]
fn shadows_and_glows_of_an_instance_show_as_those_of_its_art_on_a_layer() {
    for (look, effects) in &stacked_looks() {
        let on_a_layer = picture(&page(|d| centered(squares(d, effects))));
        let on_the_art = picture(&page(|d| {
            let art = squares(d, effects);
            in_symbol(d, art)
        }));
        let on_the_instance = picture(&page(|d| {
            let art = squares(d, &[]);
            let mut instance = in_symbol(d, art);
            instance.appearance.effects = effects.clone();
            instance
        }));
        for (what, shown) in [("the symbol's art", &on_the_art), ("the instance", &on_the_instance)] {
            let off = worst(shown, &on_a_layer);
            assert!(off <= 1, "{look} on {what}: a channel is {off} off the group on a layer");
        }
    }
}

#[test]
fn a_pathfinder_result_in_kept_art_stays_between_frames() {
    let _fonts = fonts_steady();
    for (place, shown) in &PLACES[..3] {
        let d = page(|d| {
            let art = squares(d, &[fx("pathfinder.subtract", json!({}))]);
            shown(d, art)
        });
        let mut r = Renderer::new();
        let first = draw(&mut r, &d, Affine::IDENTITY);
        let evaluated = r.live.evaluated;
        assert!(evaluated >= 1, "{place}: the first frame makes the result");
        let second = draw(&mut r, &d, Affine::IDENTITY);
        assert_eq!(r.live.evaluated, evaluated, "{place}: the second frame makes it again");
        assert!(second.pixels == first.pixels, "{place}: the second frame draws the same");
    }
}

/// A black square with two shadows and a Rasterize, before them or after them, at a resolution whose image fits the
/// size limit and at one whose image is past it.
#[test]
fn a_shadow_falls_from_the_one_before_it_on_either_side_of_a_rasterize() {
    for (ppi, last) in [(72, true), (72, false), (2400, true), (2400, false)] {
        let image = fx("rasterize", json!({"background": "transparent", "useDocumentResolution": false, "resolution": ppi}));
        let mut effects = vec![shadow(200.0, 0.0, "#ff0000"), shadow(0.0, 200.0, "#00ff00")];
        effects.insert(if last { 2 } else { 0 }, image);
        let mut d = Document::new(1000.0, 1000.0);
        let path = shapes::rectangle(Rect::new(400.0, 400.0, 600.0, 600.0));
        let mut square = Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        square.appearance.effects = effects;
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, square).unwrap();
        let out = draw(&mut Renderer::new(), &d, Affine::scale(0.1));
        // The second shadow of the first one, which is right of the square and as large.
        let p = out.pixel(70, 70);
        assert!(p[1] > 250 && p[0] < 5 && p[2] < 5, "{ppi} ppi, the image made last {last}: {p:?}");
    }
}
