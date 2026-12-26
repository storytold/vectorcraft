//! Raster effects on a stroke of no weight of a group, layer or symbol instance, compared with the
//! same stroke on a path over the art.

use std::sync::Arc;

use craft_geom::shapes;
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, FillLayer, Node, NodeKind, StrokeLayer, Symbol};

use crate::*;

/// The outline that the objects here have.
const SHAPE: Rect = Rect::new(60.0, 60.0, 120.0, 120.0);

/// A Rasterize on `background`, clipped to the outline when `mask`.
fn rasterize(background: &str, mask: bool) -> Effect {
    Effect { id: "rasterize".into(), params: json!({"background": background, "clippingMask": mask}), visible: true }
}

fn red() -> Paint {
    Paint::solid(Color::rgb(1.0, 0.0, 0.0))
}

/// A black stroke of no weight with `effects`.
fn weightless(effects: Vec<Effect>) -> AppearanceItem {
    AppearanceItem::Stroke(StrokeLayer { effects, ..StrokeLayer::new(Paint::solid(Color::BLACK), 0.0) })
}

fn path(d: &mut Document, r: Rect, items: Vec<AppearanceItem>) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(r), Appearance { items, ..Default::default() })
}

fn red_path(d: &mut Document, r: Rect) -> Node {
    path(d, r, vec![AppearanceItem::Fill(FillLayer::new(red()))])
}

/// `members` in a group with `row` as its own fill or stroke above them.
fn group(d: &mut Document, members: Vec<Node>, row: Option<AppearanceItem>) -> Node {
    let mut g = Node::group(d.alloc_id(), members.into_iter().map(Arc::new).collect());
    g.appearance.items.extend(row);
    g
}

/// `n` in `d` drawn on black.
fn draw(mut d: Document, n: Node) -> Rendered {
    d.insert(d.default_layer(), 0, n).unwrap();
    let opts = RenderOptions { background: Some([0, 0, 0, 255]), ..Default::default() };
    Renderer::new().render(&d, 200, 200, Affine::IDENTITY, &opts)
}

/// The largest difference between two pixels' channels.
fn worst(a: &Rendered, b: &Rendered) -> u8 {
    assert_eq!(a.pixels.len(), b.pixels.len());
    a.pixels.iter().zip(&b.pixels).map(|(a, b)| a.abs_diff(*b)).max().unwrap()
}

/// How many pixels are white.
fn white(img: &Rendered) -> usize {
    img.pixels.as_chunks::<4>().0.iter().filter(|p| p[..3].iter().all(|v| *v > 240)).count()
}

/// Red art under `row` as the stroke of a group, of a layer and of an instance of a symbol whose art
/// has a stroke of no weight without effects.
fn holders(row: &AppearanceItem) -> [(&'static str, Rendered); 3] {
    let mut d = Document::new(200.0, 200.0);
    let member = red_path(&mut d, SHAPE);
    let g = group(&mut d, vec![member], Some(row.clone()));
    let grouped = draw(d, g);

    let mut d = Document::new(200.0, 200.0);
    let member = red_path(&mut d, SHAPE);
    Arc::make_mut(&mut d.layers[0]).appearance.items.push(row.clone());
    let layer = draw(d, member);

    let mut d = Document::new(200.0, 200.0);
    let art = path(&mut d, SHAPE, vec![AppearanceItem::Fill(FillLayer::new(red())), weightless(vec![])]);
    d.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
    instance.appearance.items.push(row.clone());
    [("a group", grouped), ("a layer", layer), ("a symbol instance", draw(d, instance))]
}

/// Red art under a path of the same outline with `row`.
fn as_path(row: &AppearanceItem) -> Rendered {
    let mut d = Document::new(200.0, 200.0);
    let (member, over) = (red_path(&mut d, SHAPE), path(&mut d, SHAPE, vec![row.clone()]));
    let both = group(&mut d, vec![member, over], None);
    draw(d, both)
}

/// A stroke of no weight of a group, a layer or a symbol instance draws the white background of its
/// Rasterize effect as one on a path does: over the whole 60 by 60 pt outline of the art.
#[test]
fn a_white_rasterize_on_a_stroke_of_no_weight_draws_on_containers_as_on_a_path() {
    let row = weightless(vec![rasterize("white", false)]);
    let expected = as_path(&row);
    assert!(white(&expected) >= 3000, "the image on the path is white: {} pixels", white(&expected));
    for (what, drawn) in holders(&row) {
        let off = worst(&drawn, &expected);
        assert!(off <= 4, "{what}: a channel is {off} off the same effect on a path");
    }
}

/// Nothing is drawn over the art by a Rasterize without a background, one on white in a mask of the
/// empty stroke, that mask with an SVG filter that cannot be read, or a hidden stroke.
#[test]
fn a_stroke_of_no_weight_whose_effects_leave_no_pixels_draws_nothing_on_containers() {
    let unreadable = Effect { id: effects::SVG_FILTER.into(), params: json!({"xml": "no filter"}), visible: true };
    let shown = StrokeLayer::new(Paint::solid(Color::BLACK), 0.0);
    let hidden = AppearanceItem::Stroke(StrokeLayer { visible: false, effects: vec![rasterize("white", false)], ..shown });
    let rows = [
        ("a clear image", weightless(vec![rasterize("transparent", false)])),
        ("a white image in a mask", weightless(vec![rasterize("white", true)])),
        ("a white image in a mask with an unreadable filter", weightless(vec![rasterize("white", true), unreadable])),
        ("a hidden stroke", hidden),
    ];
    let mut d = Document::new(200.0, 200.0);
    let member = red_path(&mut d, SHAPE);
    let plain = draw(d, member);
    for (what, row) in rows {
        for (holder, drawn) in holders(&row) {
            assert_eq!((worst(&drawn, &plain), white(&drawn)), (0, 0), "{what} on {holder}");
        }
    }
}

/// A group's own fill or stroke with a Rasterize on white draws each of the group's shapes as a path
/// with that fill or stroke does. Its opacity fades the paint and not the white background.
#[test]
fn a_faded_row_with_a_white_rasterize_draws_every_shape_of_a_group_as_a_path() {
    let effects = || vec![rasterize("white", false)];
    let stroke = StrokeLayer { opacity: 0.5, effects: effects(), ..StrokeLayer::new(Paint::solid(Color::BLACK), 0.0) };
    let fill = FillLayer { opacity: 0.5, effects: effects(), ..FillLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0))) };
    let shapes = [Rect::new(20.0, 20.0, 80.0, 80.0), Rect::new(110.0, 110.0, 170.0, 170.0)];
    for (what, row) in [("a stroke of no weight", AppearanceItem::Stroke(stroke)), ("a fill", AppearanceItem::Fill(fill))] {
        let mut d = Document::new(200.0, 200.0);
        let members = shapes.map(|r| red_path(&mut d, r)).to_vec();
        let paths = shapes.map(|r| path(&mut d, r, vec![row.clone()])).to_vec();
        let g = group(&mut d, members.clone(), Some(row));
        let separate = group(&mut d, members.into_iter().chain(paths).collect(), None);
        let (drawn, expected) = (draw(d.clone(), g), draw(d, separate));
        let off = worst(&drawn, &expected);
        assert!(off <= 4, "{what}: a channel is {off} off the same effect on paths");
        let red = expected.pixels.as_chunks::<4>().0.iter().filter(|p| p[0] > 240 && p[1] < 15 && p[2] < 15).count();
        assert_eq!(red, 0, "{what}: the images cover both members");
    }
}
