/// A 3 × 2 bitmap of color `model` whose top row is `top` and bottom row `bottom`.
fn bitmap(model: u32, bpp: u32, top: Vec<u8>, bottom: Vec<u8>) -> synth::Bitmap {
    synth::Bitmap { model, bpp, width: 3, height: 2, palette: vec![], rows: vec![top, bottom] }
}

/// Tiles of 36 × 18 points showing picture 9, in the units of the file.
const TILE: synth::Tile = synth::Tile { picture: 9, size: [127_000, 63_500], start: [0, 0], stagger: 0, flags: 0 };

/// A drawing of version 13 with the fill records `fills`, the `bmpt` list `pictures` and one layer
/// of `objects`.
fn tiled_drawing(fills: Vec<Vec<u8>>, pictures: Vec<synth::Node>, objects: Vec<synth::Node>) -> Vec<u8> {
    let fills = fills.into_iter().map(|f| chunk(b"fild", f)).collect();
    let v = V(1300);
    let paints = list(b"doc ", vec![synth::mcfg(v, 612.0, 792.0), list(b"filt", fills)]);
    let page = synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "Art", objects)]);
    synth::riff(1300, &[chunk(b"vrsn", 1300u16.to_le_bytes().to_vec()), paints, list(b"bmpt", pictures), page])
}

/// A square of 40 points from the origin with fill `fill`, placed by `matrix`, with the further
/// arguments `extra`.
fn filled_square(fill: u32, matrix: Option<[f64; 6]>, extra: Vec<(u32, Vec<u8>)>) -> synth::Node {
    let v = V(1300);
    let mut args = vec![(20, fill.to_le_bytes().to_vec()), (30, v.rect(40.0, 40.0, 0.0))];
    args.extend(extra);
    synth::object(v, 1, &args, matrix)
}

/// The pattern each fill of `n` paints with, and where it places the first tile.
fn pattern_fills(n: &Node) -> Vec<(String, craft_geom::Affine)> {
    use vectorcraft_doc::appearance::AppearanceItem;
    let paint = |i: &AppearanceItem| match i {
        AppearanceItem::Fill(f) => match &f.paint {
            vectorcraft_color::Paint::Pattern { pattern, xf } => Some((pattern.clone(), *xf)),
            _ => None,
        },
        AppearanceItem::Stroke(_) => None,
    };
    n.appearance.items.iter().filter_map(paint).collect()
}
