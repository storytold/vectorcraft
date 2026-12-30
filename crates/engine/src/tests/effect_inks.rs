//! The inks that images of raster effects hold and print in a CMYK document: those of the art, on
//! the plates of separations, on pages that the output device separates, and in EPS files.

use std::io::Read;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Effect, ImageBlob, Node, NodeId, NodeKind, OpacityMask, PatternDef};
use vectorcraft_render::Renderer;

use crate::cmd::rasterfx::{images_made, raster_image, raster_images};
use crate::*;

const PROCESS: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

/// The effects that turn a whole object into an image.
fn effects() -> [(&'static str, Value); 3] {
    [("stylize.feather", json!({"radius": 5})), ("blur.gaussian", json!({"radius": 5})), ("rasterize", json!({}))]
}

/// A 200 × 200 document in `mode`, with raster effects at 72 ppi and a 100 pt square of `ink` at
/// (50, 50).
fn square(mode: &str, ink: Color) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": mode})).unwrap();
    s.execute("document.rasterEffectsSettings", &json!({"resolution": 72})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    s.edit("Paint", |d, _| {
        d.node_mut(NodeId(id)).unwrap().appearance = Appearance::basic(Paint::solid(ink), Paint::None, 0.0).into();
        Ok(())
    })
    .unwrap();
    (s, NodeId(id))
}

fn apply(s: &mut Session, id: NodeId, effect: &str, params: &Value) {
    s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [id.0]})).unwrap();
}

fn file(reply: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(reply["dataBase64"].as_str().unwrap()).unwrap()
}

/// How much of ink `ink` each pixel of its plate prints (0 to 255), with the separations of `inks`
/// printed as `format` with the Advanced settings `advanced`.
fn plate(s: &mut Session, format: &str, advanced: &Value, inks: &[&str], ink: &str) -> Vec<u8> {
    let set: Vec<Value> = inks.iter().map(|name| json!({"name": name, "print": *name == ink})).collect();
    let settings = json!({"output": {"mode": "separations", "inks": set}, "advanced": advanced});
    let reply = s.execute("file.print", &json!({"format": format, "settings": settings})).unwrap();
    assert_eq!(reply["pages"], 1, "{format}, {ink}: one plate");
    let bytes = file(&reply);
    let page = if format == "postscript" { vectorcraft_eps::import(&bytes).unwrap().document } else { vectorcraft_pdf::import(&bytes).unwrap() };
    let drawn = Renderer::new().render_region(&page, page.artboards[0].rect, 1.0, true);
    drawn.pixels.as_chunks::<4>().0.iter().map(|p| 255 - p[0].min(p[1]).min(p[2])).collect()
}

/// The most of each of `inks` that any pixel of its plate prints ([`plate`]).
fn plates(s: &mut Session, format: &str, inks: &[&str]) -> Vec<u8> {
    inks.iter().map(|ink| plate(s, format, &json!({}), inks, ink).into_iter().max().unwrap()).collect()
}

/// ASCII85 data without its end marker, decoded.
fn ascii85(data: &str) -> Vec<u8> {
    let digits: Vec<u8> =
        data.bytes().filter(|b| !b.is_ascii_whitespace()).flat_map(|b| if b == b'z' { vec![0; 5] } else { vec![b - b'!'] }).collect();
    let mut out = vec![];
    for group in digits.chunks(5) {
        let word = (0..5).fold(0u32, |v, i| v.wrapping_mul(85).wrapping_add(u32::from(group.get(i).copied().unwrap_or(84))));
        out.extend(&word.to_be_bytes()[..group.len() - 1]);
    }
    out
}

/// The most of cyan, magenta, yellow and black in any pixel of the images of `ps`
/// ([`image_pixels`]).
fn image_inks(ps: &str) -> [u8; 4] {
    image_pixels(ps).iter().fold([0; 4], |most, p| std::array::from_fn(|i| most[i].max(p[i])))
}

/// The pixels of the images of `ps`, a Level 3 file whose images are all CMYK.
fn image_pixels(ps: &str) -> Vec<[u8; 4]> {
    let mut found = vec![];
    let images: Vec<&str> = ps.split("<< /ImageType ").skip(1).collect();
    assert!(!images.is_empty(), "an image");
    assert_eq!(ps.matches("/DeviceCMYK setcolorspace").count(), images.len(), "CMYK images");
    for image in images {
        let data = image.split_once("} exec\n").unwrap().1.split_once("~>").unwrap().0;
        let mut samples = vec![];
        flate2::read::ZlibDecoder::new(ascii85(data).as_slice()).read_to_end(&mut samples).unwrap();
        let (pixels, rest) = samples.as_chunks::<4>();
        assert!(!pixels.is_empty() && rest.is_empty());
        found.extend_from_slice(pixels);
    }
    found
}

/// Is each of `got` what `want` asks for: all of an ink, or none, but for a rounding error?
#[track_caller]
fn assert_inks(got: &[u8], want: &[bool], what: &str) {
    assert_eq!(got.len(), want.len(), "{what}");
    assert!(got.iter().zip(want).all(|(v, full)| if *full { *v >= 252 } else { *v <= 3 }), "{what}: {got:?}, expected {want:?}");
}

const BLACK: ([f32; 4], [bool; 4]) = ([0.0, 0.0, 0.0, 1.0], [false, false, false, true]);
const CYAN: ([f32; 4], [bool; 4]) = ([1.0, 0.0, 0.0, 0.0], [true, false, false, false]);

fn cmyk([c, m, y, k]: [f32; 4]) -> Color {
    Color::cmyk(c, m, y, k)
}

/// 100% black or cyan art with a feathered edge, a blur or the Rasterize effect prints on its own
/// plate alone, in PDF and in PostScript.
#[test]
fn effect_images_print_on_the_plates_of_their_inks() {
    for (ink, want) in [BLACK, CYAN] {
        for (effect, params) in effects() {
            let (mut s, id) = square("cmyk", cmyk(ink));
            apply(&mut s, id, effect, &params);
            for format in ["pdf", "postscript"] {
                assert_inks(&plates(&mut s, format, &PROCESS), &want, &format!("{effect}, {format}"));
            }
        }
    }
}

/// A page that the output device separates holds the images in the inks of their art, and so does an
/// EPS file.
#[test]
fn in_rip_pages_and_eps_files_hold_the_inks_of_effect_images() {
    for (ink, want) in [BLACK, CYAN] {
        for (effect, params) in effects() {
            let (mut s, id) = square("cmyk", cmyk(ink));
            apply(&mut s, id, effect, &params);
            let settings = json!({"output": {"mode": "inRipSeparations"}});
            let reply = s.execute("file.print", &json!({"format": "postscript", "settings": settings})).unwrap();
            assert_inks(&image_inks(&String::from_utf8_lossy(&file(&reply))), &want, &format!("{effect}, In-RIP"));
            let reply = s.execute("document.exportEps", &json!({"previewFormat": "none", "thumbnails": false})).unwrap();
            assert_inks(&image_inks(&String::from_utf8_lossy(&file(&reply))), &want, &format!("{effect}, EPS"));
        }
    }
}

/// A feathered edge fades in an EPS file whatever the flattener preset: with Anti-alias off, as in
/// High, its pixels are not all of the ink or none.
#[test]
fn a_feathered_edge_fades_with_every_flattener_preset() {
    for preset in ["medium", "high"] {
        let (mut s, id) = square("cmyk", cmyk(BLACK.0));
        apply(&mut s, id, "stylize.feather", &json!({"radius": 5}));
        let opts = json!({"previewFormat": "none", "thumbnails": false, "flattenerPreset": preset});
        let pixels = image_pixels(&String::from_utf8_lossy(&file(&s.execute("document.exportEps", &opts).unwrap())));
        assert!(pixels.iter().any(|p| (80..=170).contains(&p[3])), "{preset}: the edge fades");
        assert!(pixels.iter().any(|p| p[3] >= 252), "{preset}: the middle is solid");
    }
}

/// A flattener preset flattens a feathered object with the art under it, in PDF too: both stay on
/// the plate of their ink, and the edge still fades with Anti-alias off, as in High.
#[test]
fn a_flattener_preset_keeps_the_inks_of_an_effect_image_and_the_art_under_it() {
    for preset in ["medium", "high"] {
        let (mut s, below) = square("cmyk", cmyk(BLACK.0));
        let above = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 90, "height": 90})).unwrap()["id"].as_u64().unwrap();
        s.edit("Paint", |d, _| {
            let look = d.node(below).unwrap().appearance.clone();
            d.node_mut(NodeId(above)).unwrap().appearance = look;
            Ok(())
        })
        .unwrap();
        apply(&mut s, NodeId(above), "stylize.feather", &json!({"radius": 10}));
        for format in ["pdf", "postscript"] {
            let printed = PROCESS.map(|ink| plate(&mut s, format, &json!({"flattenerPreset": preset}), &PROCESS, ink));
            let most = printed.each_ref().map(|pixels| *pixels.iter().max().unwrap());
            assert_inks(&most, &BLACK.1, &format!("{format}, {preset}"));
            let fading = printed[3].iter().filter(|v| (80..=170).contains(*v)).count();
            assert!(fading > 300, "{format}, {preset}: the feathered edge fades: {fading} pixels");
        }
    }
}

/// A 384 × 384 CMYK document with `rows` rows of as many black squares under one mask, from (`x`, 0).
/// At 300 ppi, the squares are 2 pixels wide with gaps of 2 pixels.
fn masked_squares(rows: u32, x: f64) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 384, "height": 384, "colorMode": "cmyk"})).unwrap();
    s.edit("Squares", |d, _| {
        let at = |i: u32| craft_geom::Point::new(x + f64::from(i % rows) * 0.96, f64::from(i / rows) * 0.96);
        let square = |i| craft_geom::shapes::rectangle(craft_geom::Rect::from_origin_size(at(i), (0.48, 0.48)));
        let squares = craft_geom::PathData::new((0..rows * rows).flat_map(|i| square(i).subpaths).collect());
        let page = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + 384.0, 384.0));
        let white = Appearance::basic(Paint::solid(Color::rgb(1.0, 1.0, 1.0)), Paint::None, 0.0);
        let mask = OpacityMask::new(Node::path(d.alloc_id(), page, white), true);
        let look = Appearance::basic(Paint::solid(cmyk(BLACK.0)), Paint::None, 0.0);
        let art = Node::path(d.alloc_id(), squares, look).with_mask(Some(Box::new(mask)));
        let layer = d.default_layer().unwrap();
        d.insert(Some(layer), 0, art)?;
        Ok(())
    })
    .unwrap();
    s
}

/// Whether the reply of `command` warns that an image is made in RGB instead of the art's inks.
fn notes_lost_inks(s: &mut Session, command: &str, params: &Value) -> bool {
    let reply = s.execute(command, params).unwrap();
    reply["warnings"].as_array().unwrap().iter().any(|w| w == crate::cmd::flatten::INKS_IN_RGB)
}

/// The 160,000 separate squares under a mask have 640,000 corners, more than an image is clipped to,
/// so their image is made in RGB, and EPS and print say so. An image of 100 squares is not noted.
#[test]
fn an_image_of_too_many_separate_pixels_for_its_inks_is_noted() {
    for (rows, noted) in [(10, false), (400, true)] {
        let mut s = masked_squares(rows, 0.0);
        let eps = json!({"previewFormat": "none", "thumbnails": false, "flattenerPreset": "medium"});
        let print = json!({"format": "postscript", "flattenerPreset": "medium"});
        for (command, params) in [("document.exportEps", eps), ("file.print", print)] {
            assert_eq!(notes_lost_inks(&mut s, command, &params), noted, "{command}, {rows} rows");
        }
    }
}

/// With artboards ignored, tiles are laid over all of the art. The image made in RGB is on the third
/// tile, so a job that prints only the first one has no warning about it.
#[test]
fn an_image_that_lost_its_inks_is_noted_only_on_the_tiles_that_print() {
    let mut s = masked_squares(400, 1608.0);
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
    for (tile, noted) in [("1", false), ("3", true)] {
        let settings = json!({"artboards": "ignore", "scaling": "tileFull", "tileRange": tile, "autoRotate": false});
        let print = json!({"format": "postscript", "flattenerPreset": "medium", "settings": settings});
        assert_eq!(notes_lost_inks(&mut s, "file.print", &print), noted, "tile {tile}");
    }
}

/// A feathered object in a pattern tile fades on its plate in PostScript, whose patterns hold no
/// opacity masks.
#[test]
fn a_feathered_object_in_a_pattern_tile_fades_in_postscript() {
    let (mut s, id) = square("cmyk", cmyk(BLACK.0));
    s.edit("Pattern", |d, _| {
        let tile = craft_geom::Rect::new(0.0, 0.0, 50.0, 50.0);
        let look = Appearance::basic(Paint::solid(cmyk(BLACK.0)), Paint::None, 0.0);
        let mut art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(tile), look);
        art.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 10}), visible: true });
        d.patterns.push(PatternDef { tile, ..PatternDef::new("Soft", vec![Arc::new(art)]) });
        let fill = Paint::Pattern { pattern: "Soft".into(), xf: craft_geom::Affine::IDENTITY };
        d.node_mut(id).unwrap().appearance = Appearance::basic(fill, Paint::None, 0.0).into();
        Ok(())
    })
    .unwrap();
    let printed = PROCESS.map(|ink| plate(&mut s, "postscript", &json!({}), &PROCESS, ink));
    assert_inks(&printed.each_ref().map(|pixels| *pixels.iter().max().unwrap()), &BLACK.1, "the tiles");
    let fading = printed[3].iter().filter(|v| (80..=170).contains(*v)).count();
    assert!(fading > 800, "the edges of the four tiles fade: {fading} pixels");
}

/// A magenta shadow of cyan art prints on the Magenta plate, and so do the shadows that the copies of
/// a Transform effect carry, whose image leaves out the art they fall around.
#[test]
fn a_shadow_prints_on_the_plate_of_its_color() {
    let color = serde_json::to_value(Color::cmyk(0.0, 1.0, 0.0, 0.0)).unwrap();
    for copies in [0, 1] {
        let (mut s, id) = square("cmyk", cmyk(CYAN.0));
        apply(&mut s, id, "stylize.dropShadow", &json!({"color": color, "opacity": 100, "x": 30, "y": 30, "blur": 2}));
        if copies > 0 {
            apply(&mut s, id, "distort.transform", &json!({"moveV": -40, "copies": copies}));
        }
        for format in ["pdf", "postscript"] {
            assert_inks(&plates(&mut s, format, &PROCESS), &[true, true, false, false], &format!("{format}, {copies} copies"));
        }
    }
}

/// Preserve Spot Colors keeps a spot fill on its own plate in PDF, and the black stroke of the same
/// feathered object stays on the Black plate. PostScript flattens the page into one image, where a
/// spot ink can print in process colors: the edge of the stroke still prints in black alone there.
#[test]
fn process_inks_beside_a_spot_ink_stay_on_their_plates() {
    let (mut s, id) = square("cmyk", cmyk(BLACK.0));
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#cc0066", "spot": true})).unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Ink", "tint": 100, "ids": [id.0]})).unwrap();
    s.edit("Stroke", |d, _| {
        let n = d.node_mut(id).unwrap();
        n.appearance = Appearance::basic(n.appearance.fill_paint(), Paint::solid(cmyk(BLACK.0)), 20.0).into();
        Ok(())
    })
    .unwrap();
    apply(&mut s, id, "stylize.feather", &json!({"radius": 4}));
    let inks = ["Cyan", "Magenta", "Yellow", "Black", "Ink"];
    assert_inks(&plates(&mut s, "pdf", &inks), &[false, false, false, true, true], "pdf");
    let printed = inks.map(|ink| plate(&mut s, "postscript", &json!({}), &inks, ink));
    // The square is in the middle of a 612 x 792 pt sheet. The Feather softens the line between the
    // stroke and the fill, which doesn't reach the outer 5 pt of the square.
    assert_eq!(printed[0].len(), 612 * 792);
    let from_middle = |i: usize| ((i % 612) as f64 + 0.5 - 306.0).abs().max(((i / 612) as f64 + 0.5 - 396.0).abs());
    let edge = printed.each_ref().map(|p| (0..p.len()).filter(|&i| from_middle(i) > 45.0).map(|i| p[i]).max().unwrap());
    assert_inks(&edge, &[false, false, false, true, false], "postscript, the edge of the stroke");
    let fill = printed[1].iter().chain(&printed[4]).max().unwrap();
    assert!(*fill >= 252, "postscript: the fill prints: {fill}");
}

/// The images and the opacity mask images of `n`.
fn images(d: &Document, n: &Node) -> (Vec<ImageBlob>, usize) {
    let (mut shown, mut masks) = (vec![], 0);
    n.walk(&mut |n| {
        if let NodeKind::Image(im) = &n.kind {
            shown.push(d.images[&im.key].clone());
            masks += usize::from(n.extras().mask.is_some());
        }
    });
    (shown, masks)
}

/// Expand Appearance leaves a CMYK image with an opacity mask in a CMYK document and a PNG with
/// alpha in an RGB one. A grayscale image, and an image over a white background, need no mask of
/// their own.
#[test]
fn expanded_effects_are_cmyk_images_in_a_cmyk_document_alone() {
    for (mode, settings, tiff, masked) in [
        ("cmyk", json!({}), true, 1),
        ("cmyk", json!({"background": "white"}), true, 0),
        ("cmyk", json!({"colorModel": "grayscale"}), false, 0),
        ("rgb", json!({}), false, 0),
    ] {
        let (mut s, id) = square(mode, cmyk(BLACK.0));
        s.execute("document.rasterEffectsSettings", &settings).unwrap();
        apply(&mut s, id, "stylize.feather", &json!({"radius": 5}));
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("effect.expandAppearance", &json!({})).unwrap();
        let d = &s.doc().unwrap().doc;
        let (shown, masks) = images(d, d.node(id).unwrap());
        assert_eq!((shown.len(), shown[0].is_cmyk(), masks), (1, tiff, masked), "{mode}, {settings}");
        let Some(inks) = shown[0].cmyk() else { continue };
        let at = |x: u32, y: u32| &inks.data[((y * inks.width + x) * 4) as usize..][..4];
        assert_eq!(at(inks.width / 2, inks.height / 2), [0, 0, 0, 255], "{settings}: the middle");
        if masked == 0 {
            assert_eq!(at(0, 0), [0; 4], "{settings}: paper at the corner");
        }
    }
}

/// The opacity mask of an effect image counts as one of the images Expand Appearance makes, where the
/// image can need one: in a CMYK document, but not in Grayscale or over a white background, unless the
/// background stays under the art alone. A Rasterize effect goes by its own options. This one covers
/// whole pixels, so no mask is made for it.
#[test]
fn an_effect_image_and_the_mask_it_can_need_count_as_images() {
    let (feather, shadow, rasterize) = ("stylize.feather", "stylize.dropShadow", "rasterize");
    let white = json!({"background": "white"});
    let gray = json!({"colorModel": "grayscale"});
    let under_art = json!({"background": "white", "clippingMask": true});
    for (mode, settings, effect, params, counted, made) in [
        ("rgb", json!({}), feather, json!({}), 1, 1),
        ("cmyk", json!({}), feather, json!({}), 2, 2),
        ("cmyk", json!({}), shadow, json!({}), 2, 2),
        ("cmyk", white.clone(), feather, json!({}), 1, 1),
        ("cmyk", under_art, feather, json!({}), 2, 2),
        ("cmyk", gray.clone(), feather, json!({}), 1, 1),
        ("cmyk", json!({}), rasterize, json!({}), 2, 1),
        ("cmyk", json!({}), rasterize, white, 1, 1),
        ("cmyk", json!({}), rasterize, gray, 1, 1),
    ] {
        let (mut s, id) = square(mode, cmyk(BLACK.0));
        s.execute("document.rasterEffectsSettings", &settings).unwrap();
        apply(&mut s, id, effect, &params);
        let mut d = (*s.doc().unwrap().doc).clone();
        let n = d.node(id).unwrap().clone();
        let below = effect == shadow;
        let most = raster_images(&d, &n, below, true);
        let image = raster_image(&mut d, &n, below, true).unwrap();
        assert_eq!((most, images_made(&image)), (counted, made), "{mode}, {settings}, {effect}, {params}");
    }
}

/// The image of a Rasterize effect draws a group that is in no layer of the document with the knockout
/// that the group itself has, also when the page is a knockout group.
#[test]
fn a_rasterize_image_takes_no_knockout_from_the_page() {
    use vectorcraft_doc::{ColorMode, Knockout};

    let half = |d: &mut Document, x: f64, color: Color| {
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + 40.0, 40.0));
        let mut n = Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        n.opacity = 0.5;
        Arc::new(n)
    };
    for (knockout, shows_through) in [(Knockout::Neutral, true), (Knockout::On, false)] {
        let mut d = Document::new(200.0, 200.0);
        d.color_mode = ColorMode::Rgb;
        d.raster_effects_ppi = 72.0;
        d.page_knockout = true;
        let red = half(&mut d, 0.0, Color::rgb(1.0, 0.0, 0.0));
        let blue = half(&mut d, 20.0, Color::rgb(0.0, 0.0, 1.0));
        let mut group = Node::group(d.alloc_id(), vec![red, blue]);
        group.knockout = knockout;
        group.appearance.effects = vec![Effect { id: "rasterize".into(), params: json!({}), visible: true }];
        let image = raster_image(&mut d, &group, false, true).unwrap();
        let NodeKind::Image(im) = &image.kind else { panic!("{knockout:?}: {}", image.kind_label()) };
        let (w, h, pixels) = d.image_blob(im).unwrap().rgba().unwrap();
        // The blue square over the red one, and alone.
        let red_at = |x: u32| pixels[((h / 2 * w + x) * 4) as usize];
        assert_eq!([w / 2, w * 5 / 6].map(|x| red_at(x) > 40), [shows_through, false], "{knockout:?}");
        assert!(d.page_knockout, "{knockout:?}: the page keeps its setting");
    }
}

/// An object with an opacity mask keeps it when its effect image, which has a mask of its own,
/// takes the object's place.
#[test]
fn a_masked_object_keeps_its_mask_beside_the_effect_images() {
    let (mut s, id) = square("cmyk", cmyk(BLACK.0));
    let half = s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 60, "height": 120})).unwrap()["id"].as_u64().unwrap();
    s.edit("Mask", |d, _| {
        let mut art = (*d.remove(NodeId(half))?).clone();
        art.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 1.0, 1.0)), Paint::None, 0.0).into();
        d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        Ok(())
    })
    .unwrap();
    apply(&mut s, id, "stylize.feather", &json!({"radius": 5}));
    let flat = crate::flatten_raster_effects(&s.doc().unwrap().doc).unwrap();
    let area = craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0);
    let drawn = Renderer::new().render_region(&flat, area, 1.0, true);
    let red = |x: usize, y: usize| drawn.pixels[(y * drawn.width as usize + x) * 4];
    assert!(red(80, 100) < 80, "the half inside the mask shows: {}", red(80, 100));
    assert_eq!(red(120, 100), 255, "the half outside the mask is hidden");
    assert!(red(51, 100) > 128, "the feathered edge fades: {}", red(51, 100));
}

/// An opaque overprinting fill of a magenta pattern leaves the cyan below it on the Cyan plate also when
/// the page has see-through art elsewhere on the same background, which PostScript separations flatten.
/// One that doesn't overprint knocks out.
#[test]
fn an_overprinting_pattern_beside_see_through_art_keeps_the_ink_below_on_separations() {
    for (overprint, expected) in [(true, 255), (false, 0)] {
        let (mut s, below) = square("cmyk", Color::cmyk(1.0, 0.0, 0.0, 0.0));
        s.edit("Pattern", |d, _| {
            let rectangle = |x: f64, y: f64, side: f64, paint: Paint| {
                let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, y, x + side, y + side));
                Node::path(NodeId(0), path, Appearance::basic(paint, Paint::None, 0.0))
            };
            let magenta = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
            d.patterns.push(PatternDef::new("Magenta", vec![Arc::new(rectangle(0.0, 0.0, 20.0, magenta))]));
            let mut art = rectangle(55.0, 55.0, 40.0, Paint::Pattern { pattern: "Magenta".into(), xf: craft_geom::Affine::IDENTITY });
            *art.appearance.items[0].overprint_mut() = overprint;
            let mut faded = rectangle(110.0, 110.0, 30.0, Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)));
            faded.opacity = 0.5;
            assert!(d.node(below).is_some());
            for mut n in [art, faded] {
                n.id = d.alloc_id();
                d.insert(d.default_layer(), usize::MAX, n)?;
            }
            Ok(())
        })
        .unwrap();
        // Paper of the page's size, so that the plate's pixels are the page's.
        s.execute("print.setup", &json!({"settings": {"media": "custom", "width": 200, "height": 200}})).unwrap();
        for format in ["pdf", "postscript"] {
            let cyan = plate(&mut s, format, &json!({}), &PROCESS, "Cyan");
            assert_eq!(cyan.len(), 200 * 200);
            let (pattern, faded) = (cyan[75 * 200 + 75], cyan[125 * 200 + 125]);
            assert!(pattern.abs_diff(expected) <= 2, "{format}, overprint {overprint}: {pattern}, not {expected}");
            assert!(faded.abs_diff(128) <= 2, "{format}: the see-through art is flattened: {faded}");
        }
    }
}

/// In a tile of an overprinting pattern, a magenta brushed stroke covers the cyan square below it on the
/// Cyan plate, also when see-through art on the page has the plate flattened.
#[test]
fn a_brushed_stroke_in_an_overprinting_pattern_covers_its_tile_on_separations() {
    for see_through in [false, true] {
        let (mut s, _) = square("cmyk", Color::cmyk(0.0, 0.0, 1.0, 0.0));
        s.edit("Pattern", |d, _| {
            let rectangle = |x: f64, side: f64, paint: Paint| {
                let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, x, x + side, x + side));
                Node::path(NodeId(0), path, Appearance::basic(paint, Paint::None, 0.0))
            };
            let mut nib = vectorcraft_brush::find(d, "3 pt. Round").unwrap();
            nib.name = "Nib".into();
            let vectorcraft_brush::BrushKind::Calligraphic(shape) = &mut nib.kind else { panic!("a calligraphic nib") };
            shape.size = 10.0;
            vectorcraft_brush::store(d, &[nib]);
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), 1.0);
            look.stroke_mut().unwrap().brush = Some("Nib".into());
            let line = Node::path(NodeId(0), craft_geom::shapes::line((5.0, 20.0).into(), (35.0, 20.0).into()), look);
            let cyan = rectangle(10.0, 20.0, Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
            let tile = craft_geom::Rect::new(0.0, 0.0, 40.0, 40.0);
            d.patterns.push(PatternDef { tile, ..PatternDef::new("Brushed", vec![Arc::new(cyan), Arc::new(line)]) });
            let mut art = rectangle(20.0, 160.0, Paint::Pattern { pattern: "Brushed".into(), xf: craft_geom::Affine::IDENTITY });
            *art.appearance.items[0].overprint_mut() = true;
            let mut faded = rectangle(140.0, 50.0, Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)));
            faded.opacity = 0.5;
            for mut n in std::iter::once(art).chain(see_through.then_some(faded)) {
                n.id = d.alloc_id();
                d.insert(d.default_layer(), usize::MAX, n)?;
            }
            Ok(())
        })
        .unwrap();
        // Paper of the page's size, so that the plate's pixels are the page's.
        s.execute("print.setup", &json!({"settings": {"media": "custom", "width": 200, "height": 200}})).unwrap();
        for format in ["pdf", "postscript"] {
            let cyan = plate(&mut s, format, &json!({}), &PROCESS, "Cyan");
            // In the tile that starts at (80, 40): the stroke, and the cyan square beside it.
            let (stroke, beside) = (cyan[60 * 200 + 100], cyan[68 * 200 + 100]);
            assert!(stroke <= 2, "{format}, see-through art: {see_through}: {stroke} under the stroke");
            assert!(beside >= 253, "{format}, see-through art: {see_through}: {beside} beside it");
        }
    }
}
