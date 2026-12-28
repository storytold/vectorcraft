//! 3D assets: Export 3D Object collects objects with a 3D effect as 3D assets, their Format picks
//! the mesh file (USDA by default, USDZ, glTF or OBJ), and `assets.export3D` writes them, apart from
//! the picture assets `assets.export` writes.

use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::cancel::{self, CancelToken};

use crate::cmd::MeshExport;
use crate::cmd::fileio::TextureBudget;
use crate::*;

include!("support/assets_3d.rs");

/// The picture of the side with graphics of the object of 3D asset `asset`, 128 pixels long.
fn side_picture(s: &Session, asset: u64) -> Vec<u8> {
    let parts = meshes_of(s, asset);
    let side = parts.iter().position(|p| p.graphics.as_ref().is_some_and(|g| g.unrolled)).unwrap();
    let (budget, reads) = (&mut TextureBudget::default(), &mut crate::cmd::fileio::TextureReads::default());
    let made = crate::cmd::fileio::textures(&s.doc().unwrap().doc, &parts, 128, budget, reads).unwrap();
    made[side].as_ref().unwrap().png.to_vec()
}

/// The size of PNG `png` in pixels.
fn size_of(png: &[u8]) -> (u32, u32) {
    image::load_from_memory(png).unwrap().to_rgba8().dimensions()
}

/// The colors at the two ends of the top of the side's picture ([`side_picture`]), away from the
/// graphic.
fn side_ends(s: &Session, asset: u64) -> [[u8; 4]; 2] {
    let picture = side_picture(s, asset);
    let (w, _) = size_of(&picture);
    [pixel(&picture, 2, 1), pixel(&picture, w - 3, 1)]
}

/// What the side with graphics of the object of 3D asset `asset` shows of its paint, next to the
/// same side exported without the graphics.
#[derive(Debug)]
struct Compared {
    /// The places compared, spread over every triangle of the side and beside the red graphic.
    places: usize,
    /// The most that a channel, premultiplied, differs at one of them.
    most: u8,
    /// The least and the most of the green channel at them.
    green: (u8, u8),
    /// The pixels in which the graphic shows.
    graphic: usize,
}

/// The values at `t`, the corners of a triangle, mixed by `weights`.
fn mixed<const N: usize>(values: &[[f64; N]], t: &[u32; 3], weights: [f64; 3]) -> [f64; N] {
    std::array::from_fn(|k| t.iter().zip(weights).map(|(i, w)| values[*i as usize][k] * w).sum())
}

/// The weights of the corners of the triangle with sides `u` and `v` from its first corner at the
/// point `p` from that corner, and how far `p` lies past its edges, as a share of them, or off its
/// plane, in points, whichever is more. `None` for a triangle without an area.
fn weights_at(u: [f64; 3], v: [f64; 3], p: [f64; 3]) -> Option<([f64; 3], f64)> {
    let dot = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    let (uu, uv, vv, up, vp) = (dot(u, u), dot(u, v), dot(v, v), dot(u, p), dot(v, p));
    let size = uu * vv - uv * uv;
    if size < 1e-9 {
        return None;
    }
    let (b, c) = ((vv * up - uv * vp) / size, (uu * vp - uv * up) / size);
    let weights = [1.0 - b - c, b, c];
    let off: [f64; 3] = std::array::from_fn(|k| p[k] - b * u[k] - c * v[k]);
    let past = -weights.iter().copied().fold(0.0, f64::min);
    Some((weights, past.max(dot(off, off).sqrt())))
}

/// [`Compared`] for a side whose paint has no red. The meshes are those the files hold, with the
/// facets of a bevel under Map Art divided.
fn compared(s: &Session, asset: u64) -> Compared {
    let parts = meshes_of(s, asset);
    let side = parts.iter().position(|p| p.graphics.as_ref().is_some_and(|g| g.unrolled)).unwrap();
    let mut plain = parts.clone();
    plain[side].graphics = None;
    let written = |mut parts: Vec<vectorcraft_render::effects::SolidMesh>| {
        let (budget, reads) = (&mut TextureBudget::default(), &mut crate::cmd::fileio::TextureReads::default());
        let mut made = crate::cmd::fileio::textures(&s.doc().unwrap().doc, &parts, 512, budget, reads).unwrap();
        let mapped = made.iter_mut().map(|t| t.as_mut().filter(|t| t.map_art).map(|t| &mut t.uv));
        vectorcraft_render::effects::divide_mapped(&mut parts, mapped);
        let made = made[side].clone().unwrap();
        (image::load_from_memory(&made.png).unwrap().to_rgba8(), made.uv, parts.swap_remove(side).mesh)
    };
    let ((image, uv, mesh), (own_image, own_uv, own_mesh)) = (written(parts), written(plain));
    // The premultiplied color at a place of a picture.
    let at = |image: &image::RgbaImage, [u, v]: [f64; 2]| {
        let pixel = |v: f64, side: u32| ((v * f64::from(side)) as u32).min(side - 1);
        let [r, g, b, a] = image.get_pixel(pixel(u, image.width()), pixel(v, image.height())).0;
        [r, g, b, 255].map(|v| (u32::from(v) * u32::from(a) / 255) as u8)
    };
    // The triangle of the whole mesh at a position of a divided one, and the weights of its corners.
    let whole = |p: [f64; 3]| {
        let found = own_mesh.triangles.iter().filter_map(|t| {
            let [a, b, c] = t.map(|i| own_mesh.positions[i as usize]);
            let from = |q: [f64; 3]| [q[0] - a[0], q[1] - a[1], q[2] - a[2]];
            Some((weights_at(from(b), from(c), from(p))?, t))
        });
        let ((weights, past), t) = found.min_by(|((_, a), _), ((_, b), _)| a.total_cmp(b)).unwrap();
        assert!(past < 1e-3, "{p:?} is not on the side");
        (t, weights)
    };
    let divided = mesh.triangles.len() != own_mesh.triangles.len();
    let graphic = image.pixels().filter(|p| p.0[0] > 200 && p.0[1] < 50 && p.0[2] < 50).count();
    let mut out = Compared { places: 0, most: 0, green: (255, 0), graphic };
    for (k, t) in mesh.triangles.iter().enumerate() {
        for (i, j) in (1..8).flat_map(|i| (1..9 - i).map(move |j| (i, j))) {
            let (a, b) = (f64::from(i) / 9.0, f64::from(j) / 9.0);
            let weights = [a, b, 1.0 - a - b];
            let (own, own_weights) = if divided { whole(mixed(&mesh.positions, t, weights)) } else { (&own_mesh.triangles[k], weights) };
            let (found, own) = (at(&image, mixed(&uv, t, weights)), at(&own_image, mixed(&own_uv, own, own_weights)));
            if found[0] > 8 {
                continue;
            }
            out.places += 1;
            out.most = found.iter().zip(own).map(|(a, b)| a.abs_diff(b)).fold(out.most, u8::max);
            out.green = (out.green.0.min(found[1]), out.green.1.max(found[1]));
        }
    }
    out
}

/// The gradient of a side lies under its graphics where it lies without them: on the walls and the
/// bevels of an extrusion, on a twisted and tapered one, on Revolve's side and under Map Art, for
/// each kind of gradient, transparent stops included.
#[test]
fn the_gradient_under_a_sides_graphics_lies_as_it_does_without_them() {
    let across = json!({"kind": "linear", "angle": 45, "stops": [{"offset": 0, "color": "#00ff00"}, {"offset": 1, "color": "#0000ff"}]});
    let faded = json!({"kind": "linear", "angle": 45, "stops": [{"offset": 0, "color": "#00ff00"}, {"offset": 1, "color": "#0000ff", "opacity": 0}]});
    let radial = json!({"kind": "radial", "stops": [{"offset": 0, "color": "#0000ff"}, {"offset": 1, "color": "#00ff00"}]});
    // From one color to the other over 20 pt in the middle of the art.
    let steep = json!({"kind": "linear", "stops": [{"offset": 0.4, "color": "#00ff00"}, {"offset": 0.6, "color": "#0000ff"}]});
    let contour = contour_from("#00ff00");
    let extrude = |params: Value| {
        let (mut s, asset) = wrapped("usda", 0.0);
        run(&mut s, "effect.setParams", json!({"index": 0, "params": params}));
        (s, asset)
    };
    let bevel = json!({"bevel": "classic", "bevelWidth": 10, "bevelHeight": 10});
    let on = |surface: u32| json!({"bevel": "classic", "bevelHeight": 10, "mapArt": [{"surface": surface, "symbol": "Mark"}]});
    for (what, (mut s, asset)) in [
        ("walls", wrapped("usda", 0.0)),
        ("walls and bevels", extrude(bevel)),
        ("twisted and tapered", extrude(json!({"twist": 60, "taper": 50}))),
        ("revolved", revolved("usda", json!({}), 0.0)),
        ("mapped wall", classic("usda", on(3))),
        ("mapped bevel", classic("usda", on(7))),
    ] {
        for (kind, gradient) in [("across", &across), ("steep", &steep), ("faded", &faded), ("radial", &radial), ("contour", &contour)] {
            fill_with_gradient(&mut s, asset, gradient.clone());
            let found = compared(&s, asset);
            // The steep and the contour gradient change by 13 levels a point.
            let most = if ["steep", "contour"].contains(&kind) { 40 } else { 24 };
            assert!(found.places >= 28 && found.most <= most, "{what} {kind}: {found:?}");
            // The graphic shows, and under a gradient across the art more than one color does.
            assert!(kind == "faded" || found.graphic > 50, "{what} {kind}: {found:?}");
            assert!(kind != "across" || found.green.1 > found.green.0.saturating_add(60), "{what} {kind}: {found:?}");
            let reply = run(&mut s, "assets.export3D", json!({"textureSize": 128}));
            assert!(reply["warnings"].is_null(), "{what} {kind}: {}", reply["warnings"]);
        }
    }
}

/// A pattern lies under a side's graphics too, its gaps clear: bars from 120 to 140 pt and from 160
/// to 180 pt across the art, which the side's top wall shows from 100 to 200 pt.
#[test]
fn the_pattern_under_a_sides_graphics_keeps_its_bars_and_gaps() {
    let (mut s, asset) = wrapped("usda", 0.0);
    fill_with_bars(&mut s, asset);
    let picture = side_picture(&s, asset);
    assert_eq!(size_of(&picture), (128, 13));
    // The side is 400 pt around, cut at the corner of its bottom and right walls, so the top wall starts
    // at 200 pt.
    let at = |art: f64| pixel(&picture, ((art + 100.0) * 0.32) as u32, 1);
    for (art, bar) in [(110.0, false), (130.0, true), (150.0, false), (170.0, true), (190.0, false)] {
        let found = at(art);
        assert!(if bar { is_red(found) } else { found[3] == 0 }, "{art}: {found:?}");
    }
    // The left wall is made of the art at 100 pt, where a bar ends, and the right wall of the art at
    // 200 pt, where one starts: each shows the gap inside the art, and nothing of the bar past it.
    let walls = [48, 112].map(|x| pixel(&picture, x, 1)[3]);
    assert!(walls[0] < 40 && walls[1] < 40, "{walls:?}");
    let graphic = pixel(&picture, 80, 6);
    assert!(is_red(graphic), "{graphic:?}");
    let reply = run(&mut s, "assets.export3D", json!({"textureSize": 128}));
    assert!(reply["warnings"].is_null(), "{}", reply["warnings"]);
}

/// A wall with Map Art shows the pattern inside the edge it is made of, on a solid without caps too: a
/// bar ends at the left wall, at 100 pt, and one starts at the right wall, at 200 pt, and both walls
/// show the gap between the bars around the symbol.
#[test]
fn a_mapped_wall_of_a_hollow_solid_shows_the_pattern_inside_its_edge() {
    let walls: Vec<Value> = (1..=4).map(|k| json!({"surface": k, "symbol": "Mark"})).collect();
    let (mut s, asset) = classic("usda", json!({"cap": false, "mapArt": walls}));
    fill_with_bars(&mut s, asset);
    let parts = meshes_of(&s, asset);
    let (budget, reads) = (&mut TextureBudget::default(), &mut crate::cmd::fileio::TextureReads::default());
    let made = crate::cmd::fileio::textures(&s.doc().unwrap().doc, &parts, 128, budget, reads).unwrap();
    let bounds: Vec<_> = parts.iter().map(|p| p.paint.as_ref().unwrap().art_bounds().unwrap()).collect();
    for x in [100.0, 200.0] {
        let wall = bounds.iter().position(|b| (b.x0 - x).abs() < 1e-6 && (b.x1 - x).abs() < 1e-6).unwrap();
        let picture = made[wall].as_ref().unwrap().png.to_vec();
        // The wall is 100 × 40 pt.
        assert_eq!(size_of(&picture), (128, 52));
        let (corner, symbol) = (pixel(&picture, 2, 2), pixel(&picture, 64, 26));
        assert!(corner[3] < 40 && is_red(symbol), "{x}: {corner:?} {symbol:?}");
    }
}

/// The paint under a side's graphics counts toward the limits of gradients and patterns: past the
/// pixels, the bytes or the steps, and in an export made again without them, the graphics lie over the
/// side's one color, and the budget tells that a gradient went without a picture.
#[test]
fn a_sides_gradient_past_the_limits_is_one_color_under_its_graphics() {
    let (mut s, asset) = wrapped("usda", 0.0);
    fill_with_gradient(&mut s, asset, red_to_blue());
    let d = &s.doc().unwrap().doc;
    // The side alone, without the caps' picture.
    let parts: Vec<_> = meshes_of(&s, asset).into_iter().filter(|p| p.graphics.as_ref().is_some_and(|g| g.unrolled)).collect();
    let make = |mut budget: TextureBudget| {
        let made = crate::cmd::fileio::textures(d, &parts, 128, &mut budget, &mut crate::cmd::fileio::TextureReads::default()).unwrap();
        let picture = made[0].as_ref().unwrap().png.clone();
        // Near the start and the end of the top wall, then on the graphic.
        ([66, 93, 80].map(|x| pixel(&picture, x, if x == 80 { 6 } else { 1 })), budget)
    };
    let ([start, end, graphic], budget) = make(TextureBudget::default());
    assert!(is_red(start) && is_blue(end) && is_red(graphic), "{start:?} {end:?} {graphic:?}");
    assert!(!budget.plain && !budget.averaged && budget.steps > 0);
    let side = 128 * 13;
    assert!(budget.painted.0 > side, "the side laid out and the flat paint: {:?}", budget.painted);
    assert_eq!(budget.pixels, side, "only the side's own picture is in a file");
    let half = crate::cmd::fileio::MAX_TEXTURE_PIXELS / 2;
    let fits = make(TextureBudget { painted: (half - budget.painted.0, 0), ..Default::default() }).1;
    assert_eq!((fits.plain, fits.painted.0), (false, half));
    let past = half - budget.painted.0 + 1;
    // The whole file of the side counts, its graphics included.
    assert!(budget.bytes > 0 && budget.painted.1 == budget.bytes, "{budget:?}");
    let bytes_left = (64 << 20) - budget.bytes;
    let fits = make(TextureBudget { painted: (0, bytes_left), ..Default::default() }).1;
    assert_eq!((fits.plain, fits.painted.1), (false, 64 << 20));
    for (what, limits) in [
        ("pixels", TextureBudget { painted: (past, 0), ..Default::default() }),
        ("bytes", TextureBudget { painted: (0, bytes_left + 1), ..Default::default() }),
        ("steps", TextureBudget { steps: u64::MAX, ..Default::default() }),
        ("made again", TextureBudget { colors_only: true, ..Default::default() }),
    ] {
        let ([start, end, graphic], budget) = make(limits);
        assert!(start == end && !is_red(start) && !is_blue(start) && is_red(graphic), "{what}: {start:?} {end:?} {graphic:?}");
        assert_eq!((budget.plain, budget.averaged, budget.pixels), (true, false, side), "{what}");
    }
}

/// Walls of one size with the same map show different parts of a gradient, so each has a picture of
/// its own. In one color, past the limits or in an export made again without gradients, they share one.
#[test]
fn equal_mapped_walls_in_a_gradient_have_their_own_pictures() {
    let walls = json!([{"surface": 3, "symbol": "Mark"}, {"surface": 5, "symbol": "Mark"}]);
    let (mut s, asset) = classic("usda", json!({"mapArt": walls}));
    let mut gradient = red_to_blue();
    gradient["angle"] = json!(45);
    fill_with_gradient(&mut s, asset, gradient);
    let parts = meshes_of(&s, asset);
    let make = |mut budget: TextureBudget| {
        let budget = &mut budget;
        let reads = &mut crate::cmd::fileio::TextureReads::default();
        let made = crate::cmd::fileio::textures(&s.doc().unwrap().doc, &parts, 128, budget, reads).unwrap();
        let walls: Vec<_> = made.iter().flatten().filter(|t| t.map_art).map(|t| t.png.clone()).collect();
        assert_eq!(walls.len(), 2);
        let size = size_of(&walls[0]);
        (walls[0] == walls[1], budget.plain, budget.pixels, u64::from(size.0) * u64::from(size.1))
    };
    let (equal, plain, ..) = make(TextureBudget::default());
    assert_eq!((equal, plain), (false, false));
    let (equal, plain, pixels, one) = make(TextureBudget { colors_only: true, ..Default::default() });
    assert_eq!((equal, plain, pixels), (true, true, one));
    // The caps' gradient has its picture; the walls' passes the limit.
    let (equal, plain, pixels, one) = make(TextureBudget { steps: u64::MAX, ..Default::default() });
    assert_eq!((equal, plain, pixels), (true, true, 128 * 128 + one));
    // Past the bytes the walls are drawn again in one color. The caps are drawn too, but have no picture.
    let (equal, plain, pixels, one) = make(TextureBudget { painted: (0, 64 << 20), ..Default::default() });
    assert_eq!((equal, plain, pixels), (true, true, 128 * 128 + one));
}

/// The canvas draws a side's graphics within its surface, which takes the opacity of the fill as
/// one: the graphic and the side around it are equally clear.
#[test]
fn a_sides_picture_takes_the_opacity_of_the_fill_once() {
    for ((mut s, asset), name) in [(wrapped("usda", 0.0), "extrude"), (revolved("usda", json!({}), 0.0), "revolve")] {
        let d = &s.doc().unwrap().doc;
        let id = d.asset(asset).unwrap().nodes[0];
        let fill = d.node(id).unwrap().appearance.items.iter().position(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap();
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "transparency.set", json!({"item": fill, "opacity": 50}));
        let picture = image::load_from_memory(&side_picture(&s, asset)).unwrap().to_rgba8();
        let (mut red, mut blue) = (0, 0);
        for p in picture.pixels() {
            let [r, _, b, a] = p.0;
            assert!((120..=135).contains(&a), "{name}: {p:?}");
            red += usize::from(r > 200 && b < 50);
            blue += usize::from(b > 200 && r < 50);
        }
        assert!(red > 0 && blue > 0, "{name}: {red} {blue}");
    }
}

/// A graphic whose bounds overlap the side but whose filled area lies past its corner does not show
/// on it: the side has the picture of its gradient alone, 100 × 100 pt of art, and not the one of the
/// side laid out flat, 400 × 40 pt.
#[test]
fn a_side_keeps_its_gradient_beside_a_graphic_past_its_corner() {
    let (mut s, asset) = wrapped("usda", 0.0);
    let id = s.doc().unwrap().doc.asset(asset).unwrap().nodes[0].0;
    // The half of a 10 × 10 square toward its bottom right corner.
    let half = run(&mut s, "path.create", json!({"d": "M310 300L310 310L300 310Z"}))["id"].clone();
    run(&mut s, "threeD.addGraphic", json!({"name": "Half", "ids": [half]}));
    fill_with_gradient(&mut s, asset, red_to_blue());
    let side = meshes_of(&s, asset).iter().find_map(|p| p.graphics.as_ref()?.art_bounds()).unwrap();
    // The side's bottom right corner is 3 pt into the square's bounds, then 7 pt.
    for (past, shows) in [(2.0, false), (-2.0, true)] {
        let graphic = json!([{"symbol": "Half", "face": "side", "x": side.x1 + past, "y": side.y1 + past}]);
        run(&mut s, "select.set", json!({"ids": [id]}));
        run(&mut s, "effect.setParams", json!({"index": 0, "params": {"graphics": graphic}}));
        assert_eq!(size_of(&side_picture(&s, asset)), if shows { (128, 13) } else { (128, 128) }, "{past}");
    }
}

/// The side of a solid with a gradient has a picture of its own, laid out flat, only under graphics
/// that it shows. It has the picture of the gradient alone when it shows none: each lies past the
/// side, or its symbol is gone. The ends of a side laid out flat meet, so their colors are close.
#[test]
fn a_side_is_laid_out_flat_only_under_graphics_that_show_on_it() {
    for ((mut s, asset), face) in [(wrapped("usda", 0.0), "side"), (revolved("usda", json!({}), 0.0), "front")] {
        fill_with_gradient(&mut s, asset, red_to_blue());
        let [a, b] = side_ends(&s, asset);
        let apart = a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max();
        assert!(apart.is_some_and(|apart| apart <= 60), "{face}: {a:?} {b:?}");
        let away = json!([{"symbol": "Mark", "face": face, "y": 5000.0}]);
        run(&mut s, "effect.setParams", json!({"index": 0, "params": {"graphics": away}}));
        let [a, b] = side_ends(&s, asset);
        assert!(is_red(a) && is_blue(b), "{face}: {a:?} {b:?}");
        let shown = json!([{"symbol": "Mark", "face": face}]);
        run(&mut s, "effect.setParams", json!({"index": 0, "params": {"graphics": shown}}));
        run(&mut s, "symbol.delete", json!({"name": "Mark"}));
        let [a, b] = side_ends(&s, asset);
        assert!(is_red(a) && is_blue(b), "{face}: {a:?} {b:?}");
    }
}

/// Art that draws nothing does not show on a side: a fill with no opacity and a gradient that is
/// clear all over leave the side its gradient, as a graphic and as Map Art, though they lie on it.
#[test]
fn a_side_keeps_its_gradient_under_art_that_draws_nothing() {
    let on_side = |symbol: &str| json!({"graphics": [{"symbol": symbol, "face": "side"}]});
    let on_wall = |symbol: &str| json!({"mapArt": [{"surface": 3, "symbol": symbol}]});
    for ((mut s, asset), wall) in [(wrapped("usda", 0.0), false), (classic("usda", json!({})), true)] {
        let clear = json!({"stops": [{"offset": 0, "color": "#ff0000", "opacity": 0}, {"offset": 1, "color": "#ff0000", "opacity": 0}]});
        for (name, fill) in [("Clear", json!({"gradient": clear})), ("Faint", json!({"color": "#ff0000"}))] {
            let art = run(&mut s, "path.create", json!({"d": "M300 300L310 300L310 310L300 310Z"}))["id"].as_u64().unwrap();
            run(&mut s, "paint.setFill", fill);
            if name == "Faint" {
                let node = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(art)).unwrap();
                let item = node.appearance.items.iter().position(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap();
                run(&mut s, "transparency.set", json!({"item": item, "opacity": 0}));
            }
            run(&mut s, "threeD.addGraphic", json!({"name": name, "ids": [art]}));
        }
        // It runs across the diagonal, so it changes along every wall.
        let mut gradient = red_to_blue();
        gradient["angle"] = json!(45);
        fill_with_gradient(&mut s, asset, gradient);
        for (symbol, shows) in [("Mark", true), ("Faint", false), ("Clear", false)] {
            let params = if wall { on_wall(symbol) } else { on_side(symbol) };
            run(&mut s, "effect.setParams", json!({"index": 0, "params": params}));
            // Under art that shows, the picture is the side laid out flat: all four walls, 400 × 40 pt,
            // or the one wall, 100 × 40 pt. The picture of the gradient alone is the square's, and a
            // wall's is one pixel high: the wall is a line in the art.
            let picture = side_picture(&s, asset);
            let want = match (shows, wall) {
                (true, false) => (128, 13),
                (true, true) => (128, 52),
                (false, false) => (128, 128),
                (false, true) => (128, 1),
            };
            assert_eq!(size_of(&picture), want, "{params}");
            let ends = [2, 125].map(|x| pixel(&picture, x, 0));
            assert!(shows && !wall || ends[0] != ends[1], "{params}: {ends:?}");
        }
    }
}

/// The picture of the side counts its pixels before it is drawn, and one pixel too many refuses the
/// export.
#[test]
fn the_texture_of_an_extrudes_side_counts_against_the_pixels_of_one_export() {
    let (s, asset) = wrapped("gltf", 0.0);
    let d = &s.doc().unwrap().doc;
    let parts = meshes_of(&s, asset);
    let make = |pixels: u64| {
        let mut budget = TextureBudget { pixels, ..Default::default() };
        let made = crate::cmd::fileio::textures(d, &parts, 512, &mut budget, &mut crate::cmd::fileio::TextureReads::default());
        (made.map(|made| made.iter().map(Option::is_some).collect::<Vec<_>>()), budget.pixels)
    };
    let max = crate::cmd::fileio::MAX_TEXTURE_PIXELS;
    let (made, picture) = make(0);
    assert!(made == Ok(vec![false, true]) && picture > 0, "the caps have no picture");
    assert_eq!(make(max - picture), (made, max));
    let (refused, _) = make(max - picture + 1);
    assert!(refused.unwrap_err().contains("textureSize"));
}

/// Walls of one size with the same map share one picture, whose pixels count against the limit of
/// one export before it is drawn.
#[test]
fn equal_mapped_walls_share_a_picture_counted_before_it_is_drawn() {
    let walls = json!([{"surface": 3, "symbol": "Mark"}, {"surface": 5, "symbol": "Mark"}, {"surface": 6, "symbol": "Mark", "x": 20}]);
    let (s, asset) = classic("usda", json!({"mapArt": walls}));
    let d = &s.doc().unwrap().doc;
    let parts = meshes_of(&s, asset);
    let make = |pixels: u64| {
        let mut budget = TextureBudget { pixels, ..Default::default() };
        let made = crate::cmd::fileio::textures(d, &parts, 128, &mut budget, &mut crate::cmd::fileio::TextureReads::default());
        (made.map(|made| made.iter().map(|t| t.as_ref().map(|t| t.png.clone())).collect::<Vec<_>>()), budget.pixels)
    };
    let (made, pixels) = make(0);
    let made = made.unwrap();
    assert_eq!(made.iter().map(Option::is_some).collect::<Vec<_>>(), [false, true, true, true]);
    assert_eq!(made[1], made[2]);
    assert!(made[1] != made[3], "the third wall's art lies elsewhere");
    assert_eq!(pixels, 2 * 128 * 52);
    let max = crate::cmd::fileio::MAX_TEXTURE_PIXELS;
    assert!(make(max - pixels).0.is_ok());
    assert!(make(max - pixels + 1).0.unwrap_err().contains("textureSize"));
}

#[test]
fn texture_pixels_are_counted_across_one_export() {
    let (s, asset) = mapped("gltf");
    let d = &s.doc().unwrap().doc;
    let node = d.node(d.asset(asset).unwrap().nodes[0]).unwrap();
    let parts = vectorcraft_render::effects::three_d_meshes_in(Some(d), node).unwrap();
    let mut budget = TextureBudget::default();
    let reads = &mut crate::cmd::fileio::TextureReads::default();
    let made = crate::cmd::fileio::textures(d, &parts, 128, &mut budget, reads).unwrap();
    let bytes: usize = made.iter().flatten().map(|t| t.png.len() + t.opacity.as_ref().map_or(0, |o| o.len())).sum();
    assert_eq!((made.iter().flatten().count(), budget.pixels, budget.bytes), (2, 2 * 128 * 128, bytes));
    // Past the pixels, and past the bytes of the encoded pictures, the export is refused.
    let pixels = TextureBudget { pixels: crate::cmd::fileio::MAX_TEXTURE_PIXELS - 128 * 128, ..Default::default() };
    let bytes = TextureBudget { bytes: (128 << 20) - 1, ..Default::default() };
    for mut budget in [pixels, bytes] {
        let e = crate::cmd::fileio::textures(d, &parts, 128, &mut budget, reads).unwrap_err();
        assert!(e.contains("textureSize"), "{e}");
    }
}

/// A picture drawn at one size takes the pixels it has at the budget's `counted_size`, as the file count draws it.
#[test]
fn a_picture_takes_the_pixels_of_the_counted_size() {
    let (mut s, asset) = painted("usda");
    fill_with_gradient(&mut s, asset, red_to_blue());
    let d = &s.doc().unwrap().doc;
    let parts = meshes_of(&s, asset);
    let made = |counted_size: Option<u32>| {
        let mut budget = TextureBudget { counted_size, ..Default::default() };
        crate::cmd::fileio::textures(d, &parts, 128, &mut budget, &mut crate::cmd::fileio::TextureReads::default()).unwrap();
        budget.pixels
    };
    assert_eq!((made(None), made(Some(1024))), (128 * 128, 1024 * 1024));
}

#[test]
fn graphics_are_drawn_over_the_gradient_of_their_face() {
    let (mut s, asset) = mapped("usda");
    let green_to_blue = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#00ff00"}, {"offset": 1, "color": "#0000ff"}]});
    fill_with_gradient(&mut s, asset, green_to_blue);
    let out = files(&run(&mut s, "assets.export3D", json!({"textureSize": 128})));
    // The sides, then the front and the back with their graphics.
    assert_eq!(out.iter().filter(|(n, _)| n.ends_with(".png")).count(), 3);
    let d = &s.doc().unwrap().doc;
    let parts = vectorcraft_render::effects::three_d_meshes_in(Some(d), d.node(d.asset(asset).unwrap().nodes[0]).unwrap()).unwrap();
    let front = parts.iter().position(|p| p.graphics.as_ref().is_some_and(|g| g.face == vectorcraft_render::effects::PlanarFace::Front)).unwrap();
    let mut budget = TextureBudget::default();
    let made = crate::cmd::fileio::textures(d, &parts, 128, &mut budget, &mut crate::cmd::fileio::TextureReads::default()).unwrap();
    let picture = &made[front].as_ref().unwrap().png;
    let (left, middle, right) = (pixel(picture, 2, 64), pixel(picture, 64, 64), pixel(picture, 125, 64));
    assert!(left[1] > 200 && left[2] < 50 && is_red(middle) && is_blue(right), "{left:?} {middle:?} {right:?}");
    // A contour gradient runs inward from every edge under the graphic.
    fill_with_gradient(&mut s, asset, contour_from("#00ff00"));
    let d = &s.doc().unwrap().doc;
    let parts = vectorcraft_render::effects::three_d_meshes_in(Some(d), d.node(d.asset(asset).unwrap().nodes[0]).unwrap()).unwrap();
    let made = crate::cmd::fileio::textures(d, &parts, 128, &mut budget, &mut crate::cmd::fileio::TextureReads::default()).unwrap();
    let picture = &made[front].as_ref().unwrap().png;
    let [left, right] = [0, 127].map(|x| pixel(picture, x, 64));
    let [inside, middle] = [32, 64].map(|x| pixel(picture, x, 64));
    assert!(left[1] > 200 && left[2] < 60 && right[1] > 200 && right[2] < 60, "{left:?} {right:?}");
    assert!(is_blue(inside) && is_red(middle), "{inside:?} {middle:?}");
}

#[test]
fn a_gradients_picture_past_the_limits_leaves_its_one_color() {
    let (mut s, asset) = painted("gltf");
    fill_with_gradient(&mut s, asset, red_to_blue());
    let d = &s.doc().unwrap().doc;
    let parts = vectorcraft_render::effects::three_d_meshes_in(Some(d), d.node(d.asset(asset).unwrap().nodes[0]).unwrap()).unwrap();
    let make = |budget: &mut TextureBudget| {
        let made = crate::cmd::fileio::textures(d, &parts, 128, budget, &mut crate::cmd::fileio::TextureReads::default()).unwrap();
        made.iter().flatten().count()
    };
    let mut budget = TextureBudget::default();
    assert_eq!((make(&mut budget), budget.plain, budget.pixels), (1, false, 128 * 128));
    assert!(budget.bytes > 0 && budget.painted == (budget.pixels, budget.bytes));
    // Each limit in turn: every picture's pixels and bytes, and the half gradients may take of each.
    let max = crate::cmd::fileio::MAX_TEXTURE_PIXELS;
    for (pixels, bytes, painted) in [(max, 0, (0, 0)), (0, 128 << 20, (0, 0)), (0, 0, (max / 2, 0)), (0, 0, (0, 64 << 20))] {
        let mut budget = TextureBudget { pixels, bytes, painted, ..Default::default() };
        assert_eq!((make(&mut budget), budget.plain, budget.bytes), (0, true, bytes), "{pixels} {bytes} {painted:?}");
    }
    // An export that fails after the gradient's picture is made again in one color; one that fails
    // without such a picture is not made again.
    let mut runs = 0;
    let (made, again) = TextureBudget::export(|budget| {
        runs += 1;
        match make(budget) {
            0 => Ok(runs),
            _ => Err("no room for the graphics"),
        }
    })
    .unwrap();
    assert_eq!((made, again.plain, again.pixels), (2, true, 0));
    let mut tries = 0;
    let refused = TextureBudget::export(|_| {
        tries += 1;
        Err::<(), _>("no solid")
    });
    assert_eq!((refused.err(), tries), (Some("no solid"), 1));
    // Nor is one that was canceled, and it keeps no picture.
    let token = CancelToken::new();
    let mut tries = 0;
    let stopped = cancel::scope(&token, None, || {
        TextureBudget::export(|budget| {
            tries += 1;
            assert_eq!(make(budget), 1);
            token.cancel();
            Err::<(), _>("cancelled")
        })
    });
    assert_eq!((stopped.err(), tries), (Some("cancelled"), 1));
    let none = cancel::scope(&token, None, || {
        crate::cmd::fileio::textures(d, &parts, 128, &mut TextureBudget::default(), &mut crate::cmd::fileio::TextureReads::default()).err()
    });
    assert_eq!(none.as_deref(), Some("cancelled"));
}

/// A prepared export gives the reply and the files of the command without writing any, and holds the
/// document as it was when it was prepared.
#[test]
fn a_prepared_3d_export_holds_the_document_as_it_was() {
    let dir = vectorcraft_testkit::TempDir::new("prepared-3d-export");
    for zip in [false, true] {
        let mut s = session();
        let a = extruded(&mut s, 10.0, "Box");
        run(&mut s, "assets.add3D", json!({"ids": [a], "format": "obj"}));
        let out = dir.join(if zip { "zipped" } else { "loose" });
        let p = json!({"folder": out.to_string_lossy().replace('\\', "/"), "zip": zip});
        let prepared = s.prepare_mesh_export(&p).unwrap();
        assert!(s.mesh_hand_off.is_none());
        let (reply, made) = write_prepared(&prepared).unwrap();
        assert_eq!(made.len(), if zip { 1 } else { 2 });
        assert!(!out.exists(), "the caller writes the files");
        assert_eq!(run(&mut s, "assets.export3D", p.clone()), reply);
        for (path, bytes) in &made {
            assert_eq!(&std::fs::read(path).unwrap(), bytes, "{path}");
        }
        run(&mut s, "select.set", json!({"ids": [a]}));
        run(&mut s, "object.move", json!({"dx": 5, "dy": 0}));
        run(&mut s, "effect.setParams", json!({"index": 0, "params": {"depth": 60}}));
        assert_ne!(write_prepared(&s.prepare_mesh_export(&p).unwrap()).unwrap().1, made, "the edit changes the files");
        assert_eq!(write_prepared(&prepared).unwrap(), (reply, made));
        // A refused one leaves commands writing as before.
        assert!(s.prepare_mesh_export(&json!({"assets": [999]})).is_err());
        assert!(s.mesh_hand_off.is_none());
    }
}
