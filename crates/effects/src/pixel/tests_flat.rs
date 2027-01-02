//! What the filters make of a shape of one color.

use vectorcraft_doc::Effect;

use super::tests_paint::{image, space};
use crate::{RasterFx, effect_catalog, raster_effects};

/// The filters that turn a square or a circle of one light blue wholly black or white with their
/// defaults: the shape, the color it gets, and why.
const BLACK_OR_WHITE: &[(&str, &str, &str, &str)] = &[
    ("artistic.fresco", "square", "black", "a tone that fills most of the object is among its darkest fifth"),
    ("artistic.fresco", "circle", "black", "a tone that fills most of the object is among its darkest fifth"),
    ("artistic.watercolor", "circle", "black", "the clear part of the bounds is white, so the only tone is the darkest"),
    ("sketch.charcoal", "square", "white", "a flat area is bare paper"),
    ("sketch.charcoal", "circle", "white", "a flat area is bare paper"),
    ("sketch.photocopy", "square", "white", "only edges are drawn"),
    ("sketch.stamp", "square", "white", "a tone lighter than the balance is paper"),
    ("sketch.stamp", "circle", "white", "a tone lighter than the balance is paper"),
    ("sketch.tornEdges", "square", "white", "a tone lighter than the balance is paper"),
    ("sketch.tornEdges", "circle", "white", "a tone lighter than the balance is paper"),
    ("stylize.glowingEdges", "square", "black", "only edges are drawn, on black"),
    ("stylize.glowingEdges", "circle", "black", "only edges are drawn, on black"),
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
    let mut found = vec![];
    for info in effect_catalog().iter().filter(|e| e.raster) {
        let effect = Effect { id: info.id.into(), params: info.defaults.clone(), visible: true };
        let effects = raster_effects(&[effect]);
        let Some(RasterFx::Pixel(filter)) = effects.first() else { continue };
        for (shape, src) in [("square", &square), ("circle", &circle)] {
            let mut out = src.clone();
            filter.apply(&mut out, side, side, &space(side, side));
            // The colors of the pixels inside the shape that are still drawn.
            let pixels = out.as_chunks::<4>().0.iter().zip(src.as_chunks::<4>().0);
            let drawn: Vec<[u8; 3]> = pixels.filter(|(o, s)| s[3] == 255 && o[3] > 0).map(|(&[r, g, b, _], _)| [r, g, b]).collect();
            assert!(drawn.len() > 2000, "{} on the {shape}: {} pixels are drawn", info.id, drawn.len());
            for (name, end) in [("black", [0; 3]), ("white", [255; 3])] {
                // A few pixels at the edge can have another color.
                if drawn.iter().filter(|c| **c == end).count() * 10 >= drawn.len() * 9 {
                    found.push((info.id, shape, name));
                }
            }
        }
    }
    found.sort_by_key(|(id, ..)| *id);
    let expected: Vec<_> = BLACK_OR_WHITE.iter().map(|&(id, shape, name, _)| (id, shape, name)).collect();
    assert_eq!(found, expected);
}
