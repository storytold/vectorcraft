//! What the filters make of a shape of one color.

use vectorcraft_doc::Effect;

use super::tests_paint::{image, space};
use crate::{RasterFx, effect_catalog, raster_effects};

/// The filters that turn a square or a circle of one light blue wholly black or white with their
/// defaults, and why. The built-in graphic styles use none of them on a flat fill.
const BLACK_OR_WHITE: [(&str, &str); 7] = [
    ("artistic.fresco", "a tone that fills most of the object is among its darkest fifth"),
    ("artistic.watercolor", "the clear part of the bounds is white, so the only tone is the darkest"),
    ("sketch.charcoal", "a flat area is bare paper"),
    ("sketch.photocopy", "only edges are drawn"),
    ("sketch.stamp", "a tone lighter than the balance is paper"),
    ("sketch.tornEdges", "a tone lighter than the balance is paper"),
    ("stylize.glowingEdges", "only edges are drawn, on black"),
];

#[test]
fn few_filters_turn_a_shape_of_one_color_black_or_white() {
    let side = 80;
    let color = [0x8a, 0xb9, 0xc9, 255];
    let square = image(side, side, |_, _| color);
    let circle = image(side, side, |x, y| {
        let [x, y] = [x, y].map(|v| v as f64 + 0.5 - 40.0);
        if x.hypot(y) <= 40.0 { color } else { [0; 4] }
    });
    // Is all that `src` covers of one color, black or white, once `id` is applied?
    let blank = |id: &str, params: &serde_json::Value, src: &[u8]| {
        let effect = Effect { id: id.into(), params: params.clone(), visible: true };
        let effects = raster_effects(&[effect]);
        let Some(RasterFx::Pixel(filter)) = effects.first() else { return false };
        let mut out = src.to_vec();
        filter.apply(&mut out, side, side, &space(side, side));
        let (out, src) = (out.as_chunks::<4>().0, src.as_chunks::<4>().0);
        let covered: Vec<[u8; 3]> = out.iter().zip(src).filter(|(_, s)| s[3] == 255).map(|(&[r, g, b, _], _)| [r, g, b]).collect();
        assert!(covered.len() > 4000, "{id}: {} covered pixels", covered.len());
        [[0; 3], [255; 3]].iter().any(|end| covered.iter().all(|c| c == end))
    };
    let mut found: Vec<&str> =
        effect_catalog().iter().filter(|e| e.raster && [&square, &circle].iter().any(|src| blank(e.id, &e.defaults, src))).map(|e| e.id).collect();
    found.sort_unstable();
    assert_eq!(found, BLACK_OR_WHITE.map(|(id, _)| id));
}
