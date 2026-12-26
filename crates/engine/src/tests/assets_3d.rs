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

/// The colors at the two ends of the top of the side's picture ([`side_picture`]), away from the
/// graphic.
fn side_ends(s: &Session, asset: u64) -> [[u8; 4]; 2] {
    let picture = side_picture(s, asset);
    let (w, _) = image::load_from_memory(&picture).unwrap().to_rgba8().dimensions();
    [pixel(&picture, 2, 1), pixel(&picture, w - 3, 1)]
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
/// on it, and the side keeps its gradient.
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
        let [a, b] = side_ends(&s, asset);
        assert_eq!((is_red(a), is_blue(b), a == b), (!shows, !shows, shows), "{past}: {a:?} {b:?}");
    }
}

/// The side of a solid with a gradient takes the average of its stops under the graphics it shows,
/// and keeps the gradient when it shows none: each lies past the side, or its symbol is gone.
#[test]
fn a_side_takes_one_color_only_under_graphics_that_show_on_it() {
    for ((mut s, asset), face) in [(wrapped("usda", 0.0), "side"), (revolved("usda", json!({}), 0.0), "front")] {
        fill_with_gradient(&mut s, asset, red_to_blue());
        let [a, b] = side_ends(&s, asset);
        assert!(a == b && !is_red(a) && !is_blue(a), "{face}: {a:?} {b:?}");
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
            // One color lies under art that shows. The gradient has a different one along the side.
            // The picture of a wall in a gradient is one pixel high: the wall is a line in the art.
            let picture = image::load_from_memory(&side_picture(&s, asset)).unwrap().to_rgba8();
            let y = 1.min(picture.height() - 1);
            let start = picture.get_pixel(2, y);
            let one_color = (2..picture.width() - 2).all(|x| picture.get_pixel(x, y) == start);
            assert_eq!(one_color, shows, "{params}");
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
