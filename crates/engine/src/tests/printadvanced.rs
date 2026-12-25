//! File → Print › Advanced: simulated overprints print what Overprint Preview shows, Print as
//! Bitmap prints images of the art, and a flattener preset flattens transparency first.

use std::sync::Arc;

use craft_geom::{Affine, Homography, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Document, InlineArt, Node, NodeKind, PerspectiveAttachment, Symbol, TextObject, TextRun, cancel};
use vectorcraft_pdf::PrintSettings;
use vectorcraft_render::{RenderOptions, Renderer};

use crate::cmd::printadvanced::outline_simulated_characters;
use crate::*;

/// A 200 × 100 CMYK document: a cyan square under a yellow one whose fill overprints, and a
/// half-transparent magenta one; their ids.
fn session() -> (Session, [u64; 3]) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "colorMode": "cmyk"})).unwrap();
    let mut ids = [0; 3];
    for (i, (x, color)) in [(10, "#00ffff"), (40, "#ffff00"), (120, "#ff00ff")].into_iter().enumerate() {
        let r = s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 50, "height": 50})).unwrap();
        ids[i] = r["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [ids[i]], "color": color})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [ids[i]], "none": true})).unwrap();
    }
    s.execute("object.setOverprint", &json!({"ids": [ids[1]], "fill": true})).unwrap();
    s.execute("transparency.set", &json!({"ids": [ids[2]], "opacity": 50, "item": null})).unwrap();
    (s, ids)
}

fn settings(v: Value) -> PrintSettings {
    serde_json::from_value(v).unwrap()
}

fn doc(s: &Session) -> &Document {
    &s.doc().unwrap().doc
}

/// `doc` rendered over its artboard at 2 px/pt on white.
fn pixels(doc: &Document, opts: RenderOptions) -> Vec<u8> {
    let opts = RenderOptions { background: Some([255; 4]), skip_templates: true, ..opts };
    Renderer::new().render_region_with(doc, Rect::new(0.0, 0.0, 200.0, 100.0), 2.0, &opts).pixels
}

/// The pixel of the page `pdf` prints at document point `(x, y)` of the first sheet.
fn printed_pixel(s: &mut Session, settings: Value, (x, y): (f64, f64)) -> [u8; 4] {
    let v = s.execute("file.print", &json!({ "settings": settings })).unwrap();
    let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    let pv = s.execute("print.preview", &json!({ "settings": settings })).unwrap();
    let t: Vec<f64> = pv["sheets"][0]["transform"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    let back = vectorcraft_pdf::import(&bytes).unwrap();
    let page = back.artboards[0].rect;
    let (px, py) = (page.x0 + t[0] * x + t[2] * y + t[4], page.y0 + t[1] * x + t[3] * y + t[5]);
    let img = Renderer::new().render_region(&back, Rect::new(px - 0.5, py - 0.5, px + 0.5, py + 0.5), 1.0, true);
    img.pixels[..4].try_into().unwrap()
}

fn near(a: [u8; 4], b: [u8; 4]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4)
}

#[test]
fn simulated_overprints_print_what_overprint_preview_shows() {
    let (mut s, _) = session();
    let preview = pixels(doc(&s), RenderOptions { overprint_preview: true, ..Default::default() });
    let simulated = vectorcraft_pdf::printed_document(doc(&s), &settings(json!({"advanced": {"overprints": "simulate"}})));
    assert_eq!(pixels(&simulated, RenderOptions::default()), preview, "the same pixels as Overprint Preview");
    assert_ne!(pixels(doc(&s), RenderOptions::default()), preview, "overprinting shows");
    // On the printed page too: where yellow overprints cyan it prints green; discarded, yellow.
    let at = (55.0, 30.0);
    let i = ((30.0 * 2.0) as usize * 400 + (55.0 * 2.0) as usize) * 4;
    let shown: [u8; 4] = preview[i..i + 4].try_into().unwrap();
    let sim = printed_pixel(&mut s, json!({"advanced": {"overprints": "simulate"}}), at);
    assert!(near(sim, shown), "{sim:?} vs {shown:?}");
    let discarded = printed_pixel(&mut s, json!({"advanced": {"overprints": "discard"}}), at);
    assert!(!near(discarded, shown) && discarded[2] < 64 && discarded[0] > 192, "yellow knocks out: {discarded:?}");
}

fn prints_simulated_character_inks(format: &str, options: Value) {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{CharStyle, Node, TextObject};

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "colorMode": "cmyk"})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#00ffff"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 200, "height": 100})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 220, "y": 20, "width": 12, "height": 12})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff00ff"})).unwrap();
    s.execute("symbol.new", &json!({"name": "Dot"})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut fill_id = None;
    for (x, fills, strokes) in [(20.0, true, false), (110.0, false, true)] {
        let yellow = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
        let style = CharStyle {
            size: 48.0,
            fill: if fills { yellow.clone() } else { Paint::None },
            stroke: if strokes { yellow } else { Paint::None },
            stroke_width: 5.0,
            overprint_fill: fills,
            overprint_stroke: strokes,
            ..Default::default()
        };
        let text = TextObject::point(craft_geom::Point::new(x, 65.0), "H", style);
        let node = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        if fills {
            fill_id = Some(node.id.0);
        }
        d.insert(d.default_layer(), usize::MAX, node).unwrap();
    }
    s.execute("text.insertInline", &json!({"id": fill_id.unwrap(), "at": 1, "symbol": "Dot"})).unwrap();

    let settings = json!({"autoRotate": false, "advanced": options});
    let result = s.execute("file.print", &json!({"format": format, "settings": settings})).unwrap();
    let bytes = vectorcraft_format::base64_decode(result["dataBase64"].as_str().unwrap()).unwrap();
    let printed = if format == "postscript" { vectorcraft_eps::import(&bytes).unwrap().document } else { vectorcraft_pdf::import(&bytes).unwrap() };
    let page = printed.artboards[0].rect;
    let preview = s.execute("print.preview", &json!({"settings": settings})).unwrap();
    let transform: Vec<_> = preview["sheets"][0]["transform"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    let at = craft_geom::Affine::new(transform.try_into().unwrap());
    let mut renderer = Renderer::new();
    for (label, source) in [("fill", Rect::new(0.0, 0.0, 100.0, 100.0)), ("stroke", Rect::new(100.0, 0.0, 200.0, 100.0))] {
        let region = at.transform_rect_bbox(source) + page.origin().to_vec2();
        let image = renderer.render_region(&printed, region, 1.0, true);
        let (pixels, _) = image.pixels.as_chunks::<4>();
        let green = pixels.iter().filter(|p| p[1] > 128 && p[1].saturating_sub(p[0].max(p[2])) >= 64).count();
        assert!(green > 20, "{format} should print green where the overprinting character {label} overlaps cyan, got {green} green pixels");
        if label == "fill" {
            let magenta = pixels.iter().filter(|p| p[0].min(p[2]).saturating_sub(p[1]) >= 64).count();
            assert!(magenta > 20, "{format} should still show the inline magenta dot, got {magenta} magenta pixels");
        }
    }
}

#[test]
fn bitmap_print_simulates_character_overprints() {
    prints_simulated_character_inks("pdf", json!({"overprints": "simulate", "printAsBitmap": true}));
}

#[test]
fn flattened_postscript_simulates_character_overprints() {
    prints_simulated_character_inks("postscript", json!({"overprints": "simulate"}));
}

#[test]
fn a_flattener_preset_flattens_transparency_before_printing() {
    let (mut s, _) = session();
    let saved = s.prefs.flattener_presets.clone();
    let transparent = |d: &Document| {
        let mut any = false;
        d.walk(|n| any |= n.opacity < 1.0);
        any
    };
    assert!(transparent(doc(&s)));
    let none = crate::cmd::printadvanced::prepare("file.print", doc(&s), &settings(json!({})), &saved, false).unwrap();
    assert!(none.is_none(), "transparency prints live without a preset");
    for name in ["High Resolution", "low"] {
        let set = settings(json!({"advanced": {"flattenerPreset": name}}));
        let flat = crate::cmd::printadvanced::prepare("file.print", doc(&s), &set, &saved, false).unwrap().unwrap();
        assert!(!transparent(&flat), "{name}: flattened");
    }
    // A saved preset by name; an unknown one is refused by preview and print alike.
    s.execute("flattener.presets.save", &json!({"name": "Proofs", "preset": "low"})).unwrap();
    let ok = json!({"settings": {"advanced": {"flattenerPreset": "Proofs"}}});
    assert!(s.execute("print.preview", &ok).is_ok() && s.execute("file.print", &ok).is_ok());
    let bad = json!({"settings": {"advanced": {"flattenerPreset": "Nope"}}});
    assert!(s.execute("print.preview", &bad).is_err() && s.execute("file.print", &bad).is_err());
}

/// Separations expand a Repeater with sampled colors before the flattener preset flattens the art,
/// so the copy that prints no longer shows that the Repeater lost its distortion.
#[test]
fn flattened_separations_warn_of_a_distorted_repeater_that_stays_live() {
    use vectorcraft_render::effects::{REPEATER_UNDISTORTED, with_repeater_allowance};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "colorMode": "cmyk"})).unwrap();
    let [boundary, art] =
        [50, 10].map(|side| s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": side, "height": side})).unwrap()["id"].as_u64().unwrap());
    s.execute("effect.apply", &json!({"ids": [boundary], "effect": "distort.transform", "params": {"moveH": 20}})).unwrap();
    let repeater = json!({"ids": [boundary, art], "boundary": boundary, "distorted": true, "colorizer": "backdropContent"});
    s.execute("object.repeater.make", &repeater).unwrap();
    let set = json!({"output": {"mode": "separations"}, "advanced": {"flattenerPreset": "low"}});
    for format in ["pdf", "postscript"] {
        let mut warned = || {
            let out = s.execute("file.print", &json!({"format": format, "settings": set})).unwrap();
            out["warnings"].as_array().unwrap().iter().filter(|w| *w == REPEATER_UNDISTORTED).count()
        };
        assert_eq!(warned(), 0, "{format}: the Repeater fits in the allowance");
        assert_eq!(with_repeater_allowance(0, warned), 1, "{format}: the Repeater prints undistorted");
    }
}

/// A group with a fill and a Transform effect loses the effect when the distorted Repeater in it does
/// not fit in the allowance. Flattening and Print as Bitmap then draw the Repeater, so no writer
/// finds it, and the reply still says once that the effect can be missing. A group without a fill
/// keeps its effect.
#[test]
fn flattened_art_warns_of_a_group_effect_lost_around_a_distorted_repeater() {
    use vectorcraft_render::effects::{GROUP_EFFECTS_LEFT_OUT, REPEATER_UNDISTORTED, with_repeater_allowance};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "colorMode": "cmyk"})).unwrap();
    let [boundary, art] =
        [50, 10].map(|side| s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": side, "height": side})).unwrap()["id"].as_u64().unwrap());
    s.execute("effect.apply", &json!({"ids": [boundary], "effect": "distort.transform", "params": {"moveH": 20}})).unwrap();
    let made = s.execute("object.repeater.make", &json!({"ids": [boundary, art], "boundary": boundary, "distorted": true})).unwrap();
    s.execute("select.set", &json!({"ids": [made["id"]]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let moved = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveV": 5}), visible: true };
    s.edit("Style Group", |d, _| {
        let n = d.node_mut(group).unwrap();
        n.opacity = 0.5;
        n.appearance.effects.push(moved);
        Ok(())
    })
    .unwrap();
    let flattener = json!({"advanced": {"flattenerPreset": "low"}});
    let mut wrong = vec![];
    for filled in [false, true] {
        if filled {
            s.edit("Fill Group", |d, _| {
                d.node_mut(group).unwrap().appearance.set_fill(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)));
                Ok(())
            })
            .unwrap();
        }
        for (what, command, params) in [
            ("EPS", "document.export", json!({"format": "eps"})),
            ("PDF 1.3", "document.exportPdf", json!({"compatibility": "1.3", "preserveEditing": false})),
            ("Print as Bitmap", "file.print", json!({"settings": {"advanced": {"printAsBitmap": true}}})),
            ("a flattener preset in PDF", "file.print", json!({"format": "pdf", "settings": flattener})),
            ("a flattener preset in PostScript", "file.print", json!({"format": "postscript", "settings": flattener})),
            ("Flatten Transparency", "object.flattenTransparency", json!({"ids": [group.0]})),
        ] {
            let mut warned = || {
                let out = s.execute(command, &params).unwrap();
                if command == "object.flattenTransparency" {
                    s.execute("edit.undo", &json!({})).unwrap();
                }
                let warnings = ["warnings", "warningDetails"].iter().filter_map(|key| out[*key].as_array()).flatten();
                warnings.filter(|w| *w == GROUP_EFFECTS_LEFT_OUT || (filled && *w == REPEATER_UNDISTORTED)).count()
            };
            let got = (warned(), with_repeater_allowance(0, warned));
            if got != (0, usize::from(filled)) {
                wrong.push(format!("{what}, filled {filled}: {got:?}"));
            }
        }
    }
    // A native file keeps the group with its effect, although its PDF copy lacks it.
    let native = with_repeater_allowance(0, || s.execute("document.export", &json!({"format": "vectorcraft"})).unwrap());
    if native["warnings"].as_array().into_iter().flatten().any(|w| *w == GROUP_EFFECTS_LEFT_OUT) {
        wrong.push(format!("a native file: {}", native["warnings"]));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_flattener_preset_flattens_an_opacity_mask_in_a_symbol_instance() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let id = |v: Value| v["id"].as_u64().unwrap();
    let art = id(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 90, "height": 70})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#808080"})).unwrap();
    let mask = id(s.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 40, "height": 30})).unwrap());
    s.execute("select.set", &json!({"ids": [art, mask]})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [art]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Masked", "keepArt": false})).unwrap();
    let saved = s.prefs.flattener_presets.clone();
    let set = settings(json!({"advanced": {"flattenerPreset": "High Resolution"}}));
    let o = crate::cmd::flatten::FlattenOptions::default();
    assert!(crate::cmd::flatten::symbol_art_shows_transparency(doc(&s), &o));
    let flat = crate::cmd::printadvanced::prepare("file.print", doc(&s), &set, &saved, false).unwrap().unwrap();
    assert!(!crate::cmd::flatten::symbol_art_shows_transparency(&flat, &o), "the instance's mask is flattened");
}

#[test]
fn print_as_bitmap_prints_an_image_of_each_artboard() {
    let (mut s, _) = session();
    s.execute("artboard.new", &json!({"x": 300, "y": 0, "width": 200, "height": 100})).unwrap();
    let saved = s.prefs.flattener_presets.clone();
    let set = settings(json!({"advanced": {"printAsBitmap": true}}));
    let bitmap = crate::cmd::printadvanced::prepare("file.print", doc(&s), &set, &saved, false).unwrap().unwrap();
    let mut kinds = vec![];
    bitmap.walk(|n| kinds.push(matches!(n.kind, NodeKind::Image(_))));
    assert_eq!(kinds.iter().filter(|k| **k).count(), 1, "one image: the empty artboard gets none");
    // The image looks like the art, at the raster effects resolution.
    assert_eq!(pixels(&bitmap, RenderOptions::default()).len(), pixels(doc(&s), RenderOptions::default()).len());
    let v = s.execute("file.print", &json!({"settings": {"advanced": {"printAsBitmap": true}, "skipBlank": true}})).unwrap();
    assert_eq!(v["pages"], 1, "the blank artboard is skipped");
    let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    let back = vectorcraft_pdf::import(&bytes).unwrap();
    let (mut images, mut paths) = (0, 0);
    back.walk(|n| match n.kind {
        NodeKind::Image(_) => images += 1,
        NodeKind::Path { .. } => paths += 1,
        _ => {}
    });
    assert_eq!((images, paths), (1, 0), "no vector art is left");
    // Separations print the art as it is.
    let seps = json!({"settings": {"advanced": {"printAsBitmap": true}, "output": {"mode": "separations"}}});
    let pv = s.execute("print.preview", &seps).unwrap();
    assert!(pv["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("Print as Bitmap")));
    let set = settings(seps["settings"].clone());
    assert!(crate::cmd::printadvanced::prepare("file.print", doc(&s), &set, &saved, false).unwrap().is_none());
}

/// Print as Bitmap of an artboard longer than the renderer draws at the raster effects resolution
/// (32,768 pixels a side) prints an image of all of it, at a lower resolution.
#[test]
fn print_as_bitmap_prints_all_of_a_long_artboard() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 9000, "height": 100})).unwrap();
    s.execute("document.rasterEffectsSettings", &json!({"resolution": 300})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 9000, "height": 100})).unwrap();
    let set = settings(json!({"advanced": {"printAsBitmap": true}}));
    let saved = s.prefs.flattener_presets.clone();
    let bitmap = crate::cmd::printadvanced::prepare("file.print", doc(&s), &set, &saved, false).unwrap().unwrap();
    let mut placed = vec![];
    bitmap.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            placed.push((im.width, im.xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height)))));
        }
    });
    let [(width, b)] = placed[..] else { panic!("one image: {placed:?}") };
    assert!(width <= vectorcraft_render::MAX_RASTER_SIDE, "{width} pixels");
    assert!(b.x0 <= 0.0 && b.x1 >= 9000.0, "the image covers the artboard: {b:?}");
}

/// A raster effects resolution that isn't a number prints at the resolution the document reads it
/// as (72 ppi), not as an empty page.
#[test]
fn print_as_bitmap_of_a_resolution_that_is_not_a_number_prints_at_72_ppi() {
    let (s, _) = session();
    let saved = s.prefs.flattener_presets.clone();
    let set = settings(json!({"advanced": {"printAsBitmap": true}}));
    let widths = |ppi: f64| {
        let mut d = doc(&s).clone();
        d.raster_effects_ppi = ppi;
        let bitmap = crate::cmd::printadvanced::prepare("file.print", &d, &set, &saved, false).unwrap().unwrap();
        let mut widths = vec![];
        bitmap.walk(|n| {
            if let NodeKind::Image(im) = &n.kind {
                widths.push(im.width);
            }
        });
        widths
    };
    let at_72 = widths(72.0);
    assert_eq!(at_72.len(), 1, "{at_72:?}");
    assert_eq!(widths(f64::NAN), at_72);
    assert!(widths(144.0)[0] > at_72[0], "the resolution decides the image's size");
}

/// The images `file.print` prints with `settings`: their pixel sizes and their places on the page
/// in the print-ready PDF (read back), their pixel sizes in the PostScript file (its image
/// dictionaries, each size once), and the warnings of both.
struct Printed {
    pdf: Vec<(u32, u32)>,
    placed: Vec<Rect>,
    ps: Vec<(u32, u32)>,
    warnings: Vec<String>,
}

fn printed_images(s: &mut Session, settings: &Value) -> Printed {
    let warnings = |v: &Value| -> Vec<String> { v["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).map(str::to_string).collect() };
    let v = s.execute("file.print", &json!({ "settings": settings })).unwrap();
    let back = vectorcraft_pdf::import(&vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    let (mut pdf, mut placed) = (vec![], vec![]);
    back.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            pdf.push((im.width, im.height));
            placed.push(im.xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height))));
        }
    });
    let mut all = warnings(&v);
    let v = s.execute("file.print", &json!({ "settings": settings, "format": "postscript" })).unwrap();
    let ps = String::from_utf8_lossy(&vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()).into_owned();
    let mut sizes = vec![];
    for part in ps.split("<< /ImageType ").skip(1) {
        let after = |key: &str| part.split_once(key).and_then(|(_, r)| r.split_whitespace().next()).and_then(|n| n.parse::<u32>().ok());
        if let (Some(w), Some(h)) = (after("/Width "), after("/Height ")) {
            sizes.push((w, h));
        }
    }
    sizes.sort_unstable();
    sizes.dedup();
    all.extend(warnings(&v));
    Printed { pdf, placed, ps: sizes, warnings: all }
}

const CAPPED: &str = "Print as Bitmap prints at";

/// `advanced.bitmapResolution` sets how many pixels Print as Bitmap prints the art with, in a
/// print-ready PDF and in PostScript, on the same place of the page; 0 or none keeps the
/// document's raster effects resolution.
#[test]
fn bitmap_resolution_sets_the_printed_image_size() {
    let (mut s, _) = session();
    s.execute("document.rasterEffectsSettings", &json!({"resolution": 72})).unwrap();
    let mut places = vec![];
    for (ppi, size) in [(Value::Null, (200, 100)), (json!(0), (200, 100)), (json!(144), (400, 200)), (json!(36), (100, 50)), (json!(1), (3, 2))] {
        let mut advanced = json!({"printAsBitmap": true});
        if !ppi.is_null() {
            advanced["bitmapResolution"] = ppi.clone();
        }
        let p = printed_images(&mut s, &json!({ "advanced": advanced }));
        assert_eq!((p.pdf.as_slice(), p.ps.as_slice()), ([size].as_slice(), [size].as_slice()), "{ppi}");
        assert!(!p.warnings.iter().any(|w| w.starts_with(CAPPED)), "{ppi}: {:?}", p.warnings);
        // At 1 ppi the image is rounded up to whole pixels past the artboard.
        if ppi != json!(1) {
            places.extend(p.placed);
        }
    }
    let first = places[0];
    for r in &places {
        let apart = (r.x0 - first.x0).abs() + (r.y0 - first.y0).abs() + (r.width() - first.width()).abs() + (r.height() - first.height()).abs();
        assert!(apart < 1.0, "the image covers the same part of the page: {r:?} vs {first:?}");
    }
    // Art that does not print as a bitmap leaves it unused.
    let p = printed_images(&mut s, &json!({"advanced": {"bitmapResolution": 144}}));
    assert!(p.pdf.is_empty(), "{:?}", p.pdf);
}

#[test]
fn print_as_bitmap_keeps_its_resolution_at_unlinked_print_scales() {
    let (mut s, _) = session();
    s.execute("document.rasterEffectsSettings", &json!({"resolution": 72})).unwrap();
    let set = json!({
        "advanced": {"printAsBitmap": true, "bitmapResolution": 144},
        "scaling": "custom", "scale": {"width": 200, "height": 100, "linked": false}
    });
    let p = printed_images(&mut s, &set);
    assert_eq!((p.pdf.as_slice(), p.ps.as_slice()), ([(800, 200)].as_slice(), [(800, 200)].as_slice()));
    assert!(!p.warnings.iter().any(|w| w.starts_with(CAPPED)), "{:?}", p.warnings);
    let [placed] = p.placed[..] else { panic!("one image: {:?}", p.placed) };
    assert!((placed.width() - 400.0).abs() < 0.01 && (placed.height() - 100.0).abs() < 0.01, "{placed:?}");
}

/// Print as Bitmap prints at `bitmapResolution` on paper: a job printed at 200% renders twice the
/// pixels, and so does one that Fit to Page enlarges, so the image keeps its resolution.
#[test]
fn print_as_bitmap_keeps_its_resolution_at_a_print_scale() {
    let (mut s, _) = session();
    s.execute("document.rasterEffectsSettings", &json!({"resolution": 72})).unwrap();
    let advanced = json!({"printAsBitmap": true, "bitmapResolution": 144});
    let p = printed_images(&mut s, &json!({"advanced": advanced, "scaling": "custom", "scale": {"width": 200}}));
    assert_eq!((p.pdf.as_slice(), p.ps.as_slice()), ([(800, 400)].as_slice(), [(800, 400)].as_slice()));
    assert!(!p.warnings.iter().any(|w| w.starts_with(CAPPED)), "{:?}", p.warnings);
    let fit = printed_images(&mut s, &json!({"advanced": advanced, "scaling": "fit"}));
    let [(w, _)] = fit.pdf[..] else { panic!("one image: {:?}", fit.pdf) };
    let [placed] = fit.placed[..] else { panic!("one image: {:?}", fit.placed) };
    let ppi = f64::from(w) / placed.width() * 72.0;
    assert!((ppi - 144.0).abs() < 2.0, "{w} pixels across {} pt: {ppi} ppi", placed.width());
}

/// A `bitmapResolution` given to `file.print` applies to that job alone; `print.setup` saves it.
#[test]
fn a_bitmap_resolution_given_to_file_print_applies_to_that_job() {
    let (mut s, _) = session();
    s.execute("document.rasterEffectsSettings", &json!({"resolution": 72})).unwrap();
    let undo = s.active().unwrap().history.undo.len();
    let p = printed_images(&mut s, &json!({"advanced": {"printAsBitmap": true, "bitmapResolution": 144}}));
    assert_eq!(p.pdf, [(400, 200)]);
    assert!(doc(&s).print_setup.is_none(), "the saved settings stay as they are");
    assert_eq!(doc(&s).raster_effects_ppi, 72.0, "and so does the raster effects resolution");
    assert_eq!(s.active().unwrap().history.undo.len(), undo, "printing adds no undo step");
    let v = s.execute("print.setup", &json!({"settings": {"advanced": {"printAsBitmap": true, "bitmapResolution": 144}}})).unwrap();
    assert_eq!(v["settings"]["advanced"]["bitmapResolution"], 144.0);
    assert_eq!(printed_images(&mut s, &json!({})).pdf, [(400, 200)], "a job without settings prints at the saved one");
    assert_eq!(printed_images(&mut s, &json!({"advanced": {"bitmapResolution": 0}})).pdf, [(200, 100)], "0 over it: the document's");
    // A saved 0 is left out of the settings, which read it back as 0.
    let v = s.execute("print.setup", &json!({"settings": {"advanced": {"bitmapResolution": 0}}})).unwrap();
    assert!(v["settings"]["advanced"].get("bitmapResolution").is_none(), "{}", v["settings"]["advanced"]);
}

/// A `bitmapResolution` outside 0 and 1–9600 ppi, or that is not a number, is refused by
/// `print.setup`, `print.preview` and `file.print` alike, and nothing is saved.
#[test]
fn a_bitmap_resolution_out_of_range_is_refused() {
    let (mut s, _) = session();
    let undo = s.active().unwrap().history.undo.len();
    for bad in [json!(0.5), json!(-1), json!(-0.001), json!(9600.5), json!(1e300), json!("high"), json!(true), json!([300])] {
        let p = json!({"settings": {"advanced": {"printAsBitmap": true, "bitmapResolution": bad}}});
        for cmd in ["print.setup", "print.preview", "file.print"] {
            let e = s.execute(cmd, &p).map(|v| panic!("{cmd} {bad}: {v}")).unwrap_err().to_string();
            assert!(!bad.is_number() || e.contains("advanced.bitmapResolution must be 1–9600 ppi"), "{cmd} {bad}: {e}");
        }
    }
    assert!(doc(&s).print_setup.is_none());
    assert_eq!(s.active().unwrap().history.undo.len(), undo);
    for ok in [1.0, 9600.0] {
        s.execute("print.preview", &json!({"settings": {"advanced": {"printAsBitmap": true, "bitmapResolution": ok}}})).unwrap();
    }
}

/// A page the pixel limits print below the `bitmapResolution` asked for gets a warning that names
/// the resolution it prints at, in `file.print`'s PDF and PostScript replies and in
/// `print.preview`.
#[test]
fn a_bitmap_resolution_the_pixel_limits_lower_is_named() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 9000, "height": 2})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 9000, "height": 2})).unwrap();
    let set = json!({"advanced": {"printAsBitmap": true, "bitmapResolution": 600}});
    let p = printed_images(&mut s, &set);
    // 32,766 pixels across 9,000 pt: 262.1 ppi.
    let note = "Print as Bitmap prints at 262 ppi, not the 600 ppi bitmapResolution asks for";
    assert_eq!(p.warnings.iter().filter(|w| w.starts_with(note)).count(), 2, "{:?}", p.warnings);
    let [(w, _)] = p.pdf[..] else { panic!("one image: {:?}", p.pdf) };
    assert!((32_000..=vectorcraft_render::MAX_RASTER_SIDE).contains(&w), "{w} pixels");
    assert_eq!(p.ps, p.pdf);
    let pv = s.execute("print.preview", &json!({ "settings": set })).unwrap();
    assert!(pv["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().starts_with(note)), "{}", pv["warnings"]);
    // A resolution that fits, the document's resolution, and output that is not a bitmap: no note.
    for set in [
        json!({"advanced": {"printAsBitmap": true, "bitmapResolution": 200}}),
        json!({"advanced": {"printAsBitmap": true}}),
        json!({"advanced": {"bitmapResolution": 600}}),
        json!({"advanced": {"printAsBitmap": true, "bitmapResolution": 600}, "output": {"mode": "separations"}}),
    ] {
        let pv = s.execute("print.preview", &json!({ "settings": set })).unwrap();
        assert!(!pv["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().starts_with(CAPPED)), "{set}: {}", pv["warnings"]);
    }
}

/// An artboard with no art prints no image, so the pixel limits a bitmap of it would meet name no
/// lower resolution, also with only art that draws nothing on it in `file.print`; once a background
/// color or art that draws is on it, they do.
#[test]
fn an_empty_artboard_does_not_name_a_lower_bitmap_resolution() {
    let (mut s, _) = session();
    s.execute("artboard.new", &json!({"x": 0, "y": 500, "width": 9000, "height": 2})).unwrap();
    let set = json!({"advanced": {"printAsBitmap": true, "bitmapResolution": 600}});
    let p = printed_images(&mut s, &set);
    assert_eq!(p.pdf.len(), 1, "only the artboard with art prints an image: {:?}", p.pdf);
    assert!(!p.warnings.iter().any(|w| w.starts_with(CAPPED)), "{:?}", p.warnings);
    let pv = s.execute("print.preview", &json!({ "settings": set })).unwrap();
    assert!(!pv["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().starts_with(CAPPED)), "{}", pv["warnings"]);
    // A background color prints, in file.print and in what print.preview says alike.
    s.execute("artboard.setProps", &json!({"index": 1, "color": "#336699"})).unwrap();
    let p = printed_images(&mut s, &set);
    assert_eq!(p.pdf.len(), 2, "{:?}", p.pdf);
    assert_eq!(p.warnings.iter().filter(|w| w.starts_with(CAPPED)).count(), 2, "{:?}", p.warnings);
    let pv = s.execute("print.preview", &json!({ "settings": set })).unwrap();
    assert!(pv["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().starts_with(CAPPED)), "{}", pv["warnings"]);
    s.execute("artboard.setProps", &json!({"index": 1, "color": null})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 0, "y": 500, "width": 9000, "height": 2})).unwrap()["id"].clone();
    // Art that draws nothing prints no image either.
    s.execute("object.setProps", &json!({"ids": [id], "opacity": 0})).unwrap();
    let p = printed_images(&mut s, &set);
    assert_eq!(p.pdf.len(), 1, "{:?}", p.pdf);
    assert!(!p.warnings.iter().any(|w| w.starts_with(CAPPED)), "{:?}", p.warnings);
    s.execute("object.setProps", &json!({"ids": [id], "opacity": 100})).unwrap();
    let p = printed_images(&mut s, &set);
    assert_eq!(p.pdf.len(), 2, "{:?}", p.pdf);
    assert_eq!(p.warnings.iter().filter(|w| w.starts_with(CAPPED)).count(), 2, "{:?}", p.warnings);
}

/// Appearance of Black › Printing / Exporting (#394): Print as Bitmap draws pure CMYK black as RGB
/// black when `rich_black` is on.
#[test]
fn print_as_bitmap_honours_rich_black() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 20, "height": 20, "colorMode": "cmyk"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 0, "y": 0, "k": 1}})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    let set = settings(json!({"advanced": {"printAsBitmap": true}}));
    let saved = s.prefs.flattener_presets.clone();
    let centre = |prepared: &Document| {
        let mut key = None;
        prepared.walk(|n| {
            if let NodeKind::Image(im) = &n.kind {
                key = Some(im.key.clone());
            }
        });
        let bytes = &prepared.images[key.as_ref().expect("bitmap image")].bytes;
        let img = craft_image_codecs::decode(bytes)
            .map(|__cimg| {
                let (__w, __h) = __cimg.dimensions();
                match (__cimg.layout(), __cimg.sample_type()) {
                    (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                        image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                    }
                    (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                        image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                    }
                    (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                        image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                    }
                    _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
                }
            })
            .unwrap()
            .to_rgba8();
        img.get_pixel(img.width() / 2, img.height() / 2).0
    };
    let accurate = centre(&crate::cmd::printadvanced::prepare("file.print", doc(&s), &set, &saved, false).unwrap().unwrap());
    assert!(accurate[0] > 10, "accurate: dark grey, {accurate:?}");
    let rich = centre(&crate::cmd::printadvanced::prepare("file.print", doc(&s), &set, &saved, true).unwrap().unwrap());
    assert_eq!(rich, [0, 0, 0, 255], "rich: RGB black");
}

fn text(doc: &mut Document, overprints: bool, inlines: &[&str]) -> Node {
    let style = CharStyle { size: 24.0, overprint_fill: overprints, ..Default::default() };
    let mut text = TextObject::point(Point::new(10.0, 28.0), "H", style);
    text.runs.extend(inlines.iter().map(|name| TextRun::inline(InlineArt::new(*name), CharStyle::default())));
    Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)))
}

fn patch(doc: &mut Document, name: &str, color: Color, rect: Rect) -> Node {
    let mut node = Node::path(doc.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
    node.name = Some(name.to_string());
    node
}

fn define(doc: &mut Document, name: &str, art: Node) {
    doc.symbols.push(Symbol { name: name.to_string(), art: Arc::new(art), dynamic: false });
}

fn insert(doc: &mut Document, node: Node) {
    doc.insert(doc.default_layer(), usize::MAX, node).unwrap();
}

fn named<'a>(root: &'a Node, name: &str) -> Option<&'a Node> {
    let mut found = None;
    root.walk(&mut |node| {
        if node.name.as_deref() == Some(name) {
            found = Some(node);
        }
    });
    found
}

fn instance(doc: &mut Document, name: &str, symbol: &str, xf: Affine) -> Node {
    let mut node = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.to_string(), xf });
    node.name = Some(name.to_string());
    node
}

#[test]
fn simulated_character_outlines_interpolate_live_text_blends() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Knockout, live};

    let mut doc = Document::new(200.0, 100.0);
    let keys = [(20.0, 16.0, "H", Color::BLACK), (120.0, 48.0, "W", Color::cmyk(0.0, 0.0, 1.0, 0.0))]
        .into_iter()
        .map(|(x, size, label, color)| {
            let style = CharStyle { size, fill: Paint::solid(color), overprint_fill: true, ..Default::default() };
            let text = TextObject::point(Point::new(x, 65.0), label, style);
            Arc::new(Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text))))
        })
        .collect();
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
    let mut blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys, spec });
    // Knocking out opaque steps has no visible effect, so the live expansion turns it off.
    blend.knockout = Knockout::On;
    let expanded = live::expanded_group(&blend, None);
    assert_eq!(expanded.knockout, Knockout::Off);
    let mut expected = doc.clone();
    insert(&mut expected, expanded);
    outline_simulated_characters("file.print", &mut expected, 100).unwrap();

    insert(&mut doc, blend);
    let mut limited = doc.clone();
    let error = outline_simulated_characters("file.print", &mut limited, 1).unwrap_err();
    assert!(error.to_string().contains("print artwork limit"));
    assert!(limited == doc);
    outline_simulated_characters("file.print", &mut doc, 100).unwrap();
    let prepared = &doc.layers[0].children().unwrap()[0];
    assert!(matches!(prepared.kind, NodeKind::Group { .. }), "the text blend should be evaluated before outlining");
    assert_eq!(prepared.knockout, Knockout::Off, "the evaluated steps follow the live knockout rule");
    assert_eq!(pixels(&doc, RenderOptions::default()), pixels(&expected, RenderOptions::default()));
}

/// The group of a type blend's steps leaves out the blend's visible Pathfinder effect, which does
/// nothing on a blend, and keeps the hidden one.
#[test]
fn simulated_character_outlines_do_not_combine_a_blend_by_its_pathfinder_effect() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Effect};

    let effect = |id: &str, visible| Effect { id: id.into(), params: json!({}), visible };
    let mut doc = Document::new(200.0, 100.0);
    let keys = [20.0, 60.0]
        .map(|x| {
            let style = CharStyle { size: 48.0, overprint_fill: true, ..Default::default() };
            let text = TextObject::point(Point::new(x, 65.0), "H", style);
            Arc::new(Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text))))
        })
        .into();
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let mut blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys, spec });
    let hidden = effect("pathfinder.divide", false);
    blend.appearance.effects = vec![effect("pathfinder.add", true), hidden.clone()];
    insert(&mut doc, blend);
    outline_simulated_characters("file.print", &mut doc, 100).unwrap();
    let prepared = &doc.layers[0].children().unwrap()[0];
    assert!(matches!(prepared.kind, NodeKind::Group { .. }), "the blend is evaluated");
    assert_eq!(prepared.appearance.effects, [hidden]);
}

#[test]
fn simulated_character_outlines_skip_overset_symbol_ink() {
    use vectorcraft_doc::TextKind;
    use vectorcraft_text::{FontDb, layout};

    let mut doc = Document::new(200.0, 100.0);
    let mut area = text(&mut doc, false, &[]);
    let NodeKind::Text(t) = &mut area.kind else { panic!("expected text") };
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 120.0, 50.0)) };
    t.runs[0].text = "H\n".into();
    t.runs.push(TextRun::new("H", CharStyle { size: 90.0, overprint_fill: true, ..Default::default() }));
    let drawn = layout(FontDb::global(), t);
    assert!(drawn.overflow && !drawn.glyphs.is_empty() && drawn.glyphs.iter().all(|g| g.run == 0));
    define(&mut doc, "Area", area);
    for x in [0.0, 50.0, 100.0] {
        let placement = instance(&mut doc, "Placed label", "Area", Affine::translate((x, 0.0)));
        insert(&mut doc, placement);
    }

    let expected = doc.clone();
    outline_simulated_characters("file.print", &mut doc, 0).unwrap();
    assert!(doc == expected, "the placements stay live when only overset characters overprint");
}

#[test]
fn simulated_character_outlines_use_each_placement_depth() {
    let mut doc = Document::new(300.0, 100.0);
    let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
    let fifth = patch(&mut doc, "Fifth", Color::BLACK, rect);
    define(&mut doc, "S5", fifth);
    let fourth = patch(&mut doc, "Fourth", Color::BLACK, rect);
    let carrier = text(&mut doc, false, &["S5"]);
    let art = Node::group(doc.alloc_id(), vec![Arc::new(fourth), Arc::new(carrier)]);
    define(&mut doc, "S4", art);
    for (name, child, overprints) in [("S3", "S4", false), ("S2", "S3", false), ("S1", "S2", true)] {
        let art = text(&mut doc, overprints, &[child]);
        define(&mut doc, name, art);
    }
    let inline = text(&mut doc, false, &["S1"]);
    insert(&mut doc, inline);
    let ordinary = instance(&mut doc, "Ordinary", "S1", Affine::translate((150.0, 0.0)));
    insert(&mut doc, ordinary);
    let definitions = doc.symbols.clone();

    outline_simulated_characters("file.print", &mut doc, 100).unwrap();
    let art = doc.layers[0].children().unwrap();
    assert!(named(&art[0], "Fourth").is_some(), "the fourth inline draws");
    assert!(named(&art[0], "Fifth").is_none(), "the fifth inline is outside the limit");
    assert!(named(&art[1], "Fifth").is_some(), "an ordinary instance has one fewer enclosing inline");
    assert_eq!(doc.symbols, definitions);
}

#[test]
fn simulated_character_outlines_bound_fanout_and_stop_when_cancelled() {
    let mut doc = Document::new(300.0, 100.0);
    let dot = patch(&mut doc, "Dot", Color::BLACK, Rect::new(0.0, 0.0, 10.0, 10.0));
    define(&mut doc, "Dot", dot);
    let row = text(&mut doc, false, &["Dot"; 4]);
    define(&mut doc, "Row", row);
    let grid = text(&mut doc, false, &["Row"; 4]);
    define(&mut doc, "Grid", grid);
    let carrier = text(&mut doc, true, &["Grid"; 4]);
    insert(&mut doc, carrier);
    let original = doc.clone();

    let mut ample = doc.clone();
    outline_simulated_characters("file.print", &mut ample, 160).unwrap();
    assert!(named(&ample.layers[0], "Dot").is_some());

    let over_limit = outline_simulated_characters("file.print", &mut doc, 20);
    let token = cancel::CancelToken::new();
    token.cancel();
    let mut cancelled_doc = original.clone();
    let stopped = cancel::scope(&token, None, || outline_simulated_characters("file.print", &mut cancelled_doc, 100));
    let refused = over_limit.as_ref().is_err_and(|error| error.to_string().contains("print artwork limit"));
    let cancelled = matches!(stopped, Err(EngineError::Cancelled));
    assert!(refused && cancelled, "fan-out result: {over_limit:?}, cancelled result: {stopped:?}");
    assert!(doc == original && cancelled_doc == original, "failure leaves the source intact");
}

fn attach_projection(node: &mut Node, projection: [f64; 9]) {
    node.extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection: Some(projection), ..Default::default() }));
}

#[test]
fn simulated_character_outlines_project_placed_glyphs_and_instances() {
    let mut doc = Document::new(300.0, 100.0);
    let mut glyph = text(&mut doc, true, &[]);
    glyph.name = Some("Glyph".into());
    let shape = patch(&mut doc, "Chip", Color::BLACK, Rect::new(10.0, 30.0, 20.0, 40.0));
    define(&mut doc, "Chip", shape);
    let chip = instance(&mut doc, "Instance", "Chip", Affine::IDENTITY);
    let projection = Homography([[1.0, 0.0, 25.0], [0.0, 1.0, 0.0], [0.003, 0.0, 1.0]]).to_array();
    let mut projected_glyph = glyph.clone();
    attach_projection(&mut projected_glyph, projection);
    let mut projected_chip = chip.clone();
    attach_projection(&mut projected_chip, projection);
    for (name, glyph, chip) in [("Flat", glyph, chip), ("Projected", projected_glyph, projected_chip)] {
        let frame = patch(&mut doc, "Frame", Color::WHITE, Rect::new(0.0, 0.0, 80.0, 60.0));
        let art = Node::group(doc.alloc_id(), vec![Arc::new(frame), Arc::new(glyph), Arc::new(chip)]);
        define(&mut doc, name, art);
        let mut carrier = text(&mut doc, false, &[name]);
        carrier.name = Some(name.to_string());
        insert(&mut doc, carrier);
    }

    outline_simulated_characters("file.print", &mut doc, 100).unwrap();
    let shift = |name| {
        let center = |carrier| {
            let carrier = named(&doc.layers[0], carrier).unwrap();
            named(carrier, name).unwrap().geometric_bounds().unwrap().center()
        };
        center("Projected").x - center("Flat").x
    };
    let (glyph, instance) = (shift("Glyph"), shift("Chip"));
    assert!(glyph > 1.0 && instance > 1.0, "perspective shifts the glyph ({glyph}) and instance ({instance})");
}

#[test]
fn simulated_character_outlines_keep_nested_instance_stains() {
    let mut doc = Document::new(300.0, 100.0);
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let red = Color::rgb(1.0, 0.0, 0.0);
    let chip = patch(&mut doc, "Chip", blue, Rect::new(0.0, 0.0, 12.0, 12.0));
    define(&mut doc, "Chip", chip);
    let mut stained = instance(&mut doc, "Stained", "Chip", Affine::IDENTITY);
    stained.appearance.set_fill(Paint::solid(red));
    let plain = instance(&mut doc, "Plain", "Chip", Affine::translate((15.0, 0.0)));
    let art = Node::group(doc.alloc_id(), vec![Arc::new(stained), Arc::new(plain)]);
    define(&mut doc, "Swatches", art);
    let carrier = text(&mut doc, true, &["Swatches"]);
    insert(&mut doc, carrier);

    outline_simulated_characters("file.print", &mut doc, 100).unwrap();
    for (name, ink) in [("Stained", red), ("Plain", blue)] {
        let placed = named(&doc.layers[0], name).unwrap();
        let chip = named(placed, "Chip").unwrap();
        assert_eq!(chip.appearance.fill().unwrap().paint.color(), Some(ink), "{name} printed ink");
    }
}

#[test]
fn simulated_character_outlines_use_each_instances_overridden_inks() {
    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::symbol_overrides::SymbolOverride;

    let mut doc = Document::new(300.0, 100.0);
    doc.setup.discard_white_overprint = true;
    let ink = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
    let style = CharStyle { fill: Paint::None, overprint_fill: true, overprint_stroke: true, ..Default::default() };
    let run = TextObject::point(Point::new(10.0, 28.0), "H", style);
    let glyph = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(run)));
    define(&mut doc, "Glyph", glyph);
    doc.symbols.last_mut().unwrap().dynamic = true;

    let plain = instance(&mut doc, "Plain", "Glyph", Affine::IDENTITY);
    insert(&mut doc, plain);
    let mut fill = instance(&mut doc, "Fill", "Glyph", Affine::translate((50.0, 0.0)));
    fill.extras_mut().symbol_overrides.push(SymbolOverride { fill: Some(ink.clone()), ..Default::default() });
    insert(&mut doc, fill);
    let mut white = instance(&mut doc, "White", "Glyph", Affine::translate((100.0, 0.0)));
    white.extras_mut().symbol_overrides.push(SymbolOverride { fill: Some(Paint::solid(Color::WHITE)), ..Default::default() });
    insert(&mut doc, white);
    let mut missing = instance(&mut doc, "Missing", "Missing definition", Affine::IDENTITY);
    missing.extras_mut().symbol_overrides.push(SymbolOverride { fill: Some(ink.clone()), ..Default::default() });
    insert(&mut doc, missing);
    let mut stroke = instance(&mut doc, "Stroke", "Glyph", Affine::IDENTITY);
    stroke.extras_mut().symbol_overrides.push(SymbolOverride { stroke: Some(ink.clone()), ..Default::default() });
    define(&mut doc, "Nested", stroke);
    let carrier = text(&mut doc, false, &["Nested"]);
    insert(&mut doc, carrier);
    let white_style = CharStyle { fill: Paint::solid(Color::WHITE), overprint_fill: true, ..Default::default() };
    let white_glyph = TextObject::point(Point::new(10.0, 28.0), "H", white_style);
    let paper = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(white_glyph)));
    define(&mut doc, "Paper", paper);
    let mut stained = instance(&mut doc, "Stained", "Paper", Affine::translate((150.0, 0.0)));
    stained.appearance.set_fill(ink);
    insert(&mut doc, stained);

    let mut limited = doc.clone();
    Arc::make_mut(&mut limited.layers[0]).children_mut().unwrap().retain(|node| node.name.as_deref() == Some("White"));
    let definitions = doc.symbols.clone();

    outline_simulated_characters("file.print", &mut doc, 100).unwrap();
    let layer = &doc.layers[0];
    for name in ["Plain", "White", "Missing"] {
        assert!(matches!(named(layer, name).unwrap().kind, NodeKind::SymbolInstance { .. }), "{name} has no overprinting ink");
    }
    for (name, is_fill) in [("Fill", true), ("Stroke", false), ("Stained", true)] {
        let art = named(layer, name).unwrap_or_else(|| panic!("the outlines must reach {name}"));
        let mut darkens = false;
        art.walk(&mut |node| {
            darkens |= node.appearance.items.iter().any(|item| match item {
                vectorcraft_doc::AppearanceItem::Fill(row) => is_fill && row.blend == BlendMode::Darken,
                vectorcraft_doc::AppearanceItem::Stroke(row) => !is_fill && row.blend == BlendMode::Darken && row.width > 0.0,
            });
        });
        assert!(darkens, "{name} must simulate its own overprinting ink");
    }
    assert_eq!(doc.symbols, definitions);

    let original = limited.clone();
    let result = outline_simulated_characters("file.print", &mut limited, 0);
    assert!(result.is_err_and(|error| error.to_string().contains("print artwork limit")), "the scan is bounded even when it finds no ink");
    assert!(limited == original, "a failed scan leaves the source intact");
}

#[test]
fn simulated_character_outlines_skip_repainting_symbols_without_flags() {
    use vectorcraft_doc::symbol_overrides::SymbolOverride;

    let mut doc = Document::new(300.0, 100.0);
    let ink = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
    let mark = patch(&mut doc, "Mark", Color::BLACK, Rect::new(0.0, 0.0, 12.0, 12.0));
    define(&mut doc, "Mark", mark);
    let label = text(&mut doc, false, &["Mark"]);
    let logo = Node::group(doc.alloc_id(), vec![Arc::new(label)]);
    define(&mut doc, "Logo", logo);
    doc.symbols.last_mut().unwrap().dynamic = true;
    for _ in 0..4 {
        let mut stained = instance(&mut doc, "Stained logo", "Logo", Affine::IDENTITY);
        stained.appearance.set_fill(ink.clone());
        insert(&mut doc, stained);
        let mut overridden = instance(&mut doc, "Overridden logo", "Logo", Affine::IDENTITY);
        overridden.extras_mut().symbol_overrides.push(SymbolOverride { path: vec![0], fill: Some(ink.clone()), ..Default::default() });
        insert(&mut doc, overridden);
    }
    let flagged = text(&mut doc, true, &[]);
    define(&mut doc, "Flagged", flagged);
    let carrier = text(&mut doc, false, &["Flagged"]);
    define(&mut doc, "Carrier", carrier);
    let mut stained = instance(&mut doc, "Flagged placement", "Carrier", Affine::IDENTITY);
    stained.appearance.set_fill(ink);
    insert(&mut doc, stained);

    // Only the flagged placement needs a scan copy, a placement copy, its inline art and the two text outlines.
    outline_simulated_characters("file.print", &mut doc, 7).unwrap();
    let (flagged, logos) = doc.layers[0].children().unwrap().split_last().unwrap();
    assert_eq!(logos.len(), 8);
    assert!(logos.iter().all(|logo| matches!(logo.kind, NodeKind::SymbolInstance { .. })));
    assert!(matches!(flagged.kind, NodeKind::Group { .. }));
}

#[test]
fn simulated_character_outlines_skip_nonpaint_overrides() {
    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::symbol_overrides::SymbolOverride;

    let mut doc = Document::new(300.0, 100.0);
    let style = CharStyle { fill: Paint::None, overprint_fill: true, ..Default::default() };
    let glyph = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 28.0), "H", style))));
    define(&mut doc, "Glyph", glyph);
    doc.symbols.last_mut().unwrap().dynamic = true;
    let mut opacity = instance(&mut doc, "Opacity override", "Glyph", Affine::IDENTITY);
    opacity.extras_mut().symbol_overrides.push(SymbolOverride { opacity: Some(0.5), ..Default::default() });
    insert(&mut doc, opacity);
    let mut blend = instance(&mut doc, "Blend override", "Glyph", Affine::IDENTITY);
    blend.extras_mut().symbol_overrides.push(SymbolOverride { blend: Some(BlendMode::Multiply), ..Default::default() });
    define(&mut doc, "Nested", blend);
    let carrier = text(&mut doc, false, &["Nested"]);
    insert(&mut doc, carrier);
    let original = doc.clone();

    outline_simulated_characters("file.print", &mut doc, 0).unwrap();
    assert!(doc == original, "opacity and blend overrides leave inkless character placements live");
}

#[test]
fn simulated_character_outlines_skip_hidden_repainting_placements() {
    use vectorcraft_doc::symbol_overrides::SymbolOverride;

    for in_symbol in [false, true] {
        let mut doc = Document::new(300.0, 100.0);
        let style = CharStyle { fill: Paint::None, overprint_fill: true, ..Default::default() };
        let glyph = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 28.0), "H", style))));
        define(&mut doc, "Glyph", glyph);
        let mut placement = instance(&mut doc, "Inkless", "Glyph", Affine::IDENTITY);
        placement.extras_mut().symbol_overrides.push(SymbolOverride { stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() });
        let mut hidden = Node::group(doc.alloc_id(), vec![Arc::new(placement)]);
        hidden.visible = false;
        if in_symbol {
            let art = Node::group(doc.alloc_id(), vec![Arc::new(hidden)]);
            define(&mut doc, "Carrier", art);
            let carrier = instance(&mut doc, "Carrier placement", "Carrier", Affine::IDENTITY);
            insert(&mut doc, carrier);
        } else {
            insert(&mut doc, hidden);
        }
        let mut doc = vectorcraft_pdf::printed_document(&doc, &settings(json!({"advanced": {"overprints": "simulate"}}))).into_owned();
        let original = doc.clone();
        outline_simulated_characters("file.print", &mut doc, 0).unwrap();
        assert!(doc == original, "the hidden group and its placement remain live");

        if in_symbol {
            Arc::make_mut(&mut Arc::make_mut(&mut doc.symbols[1].art).children_mut().unwrap()[0]).visible = true;
        } else {
            Arc::make_mut(&mut Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap()[0]).visible = true;
        }
        let result = outline_simulated_characters("file.print", &mut doc, 0);
        assert!(result.is_err_and(|error| error.to_string().contains("print artwork limit")), "a visible repaint is charged");
    }
}

#[test]
fn simulated_character_outlines_keep_nested_instance_row_effects() {
    use vectorcraft_doc::Effect;

    let mut doc = Document::new(300.0, 100.0);
    let mut chip = patch(&mut doc, "Chip", Color::BLACK, Rect::new(0.0, 0.0, 12.0, 12.0));
    chip.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0).into();
    define(&mut doc, "Chip", chip);
    let mut decorated = instance(&mut doc, "Decorated", "Chip", Affine::IDENTITY);
    decorated.appearance = Appearance::basic(Paint::None, Paint::None, 1.0).into();
    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"blur": 2, "x": 2, "y": 2}), visible: true };
    let blur = Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true };
    let hidden = Effect { visible: false, ..shadow.clone() };
    decorated.appearance.items[0].effects_mut().push(shadow.clone());
    decorated.appearance.items[1].effects_mut().extend([blur.clone(), hidden]);
    let plain = instance(&mut doc, "Plain", "Chip", Affine::translate((15.0, 0.0)));
    let art = Node::group(doc.alloc_id(), vec![Arc::new(decorated), Arc::new(plain)]);
    define(&mut doc, "Chips", art);
    let carrier = text(&mut doc, true, &["Chips"]);
    insert(&mut doc, carrier);

    outline_simulated_characters("file.print", &mut doc, 100).unwrap();
    let chip_under = |name| named(named(&doc.layers[0], name).unwrap(), "Chip").unwrap();
    let decorated = chip_under("Decorated");
    assert_eq!(decorated.appearance.fill().unwrap().effects, [shadow]);
    assert_eq!(decorated.appearance.stroke().unwrap().effects, [blur]);
    let plain = chip_under("Plain");
    assert!(plain.appearance.fill().unwrap().effects.is_empty());
    assert!(plain.appearance.stroke().unwrap().effects.is_empty());
}

#[test]
fn simulated_character_outlines_keep_instance_effects_on_the_original_rows() {
    use vectorcraft_doc::Effect;

    let mut doc = Document::new(300.0, 100.0);
    let style = CharStyle {
        fill: Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)),
        stroke: Paint::solid(Color::BLACK),
        stroke_width: 3.0,
        overprint_fill: true,
        ..Default::default()
    };
    let glyph = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 28.0), "H", style))));
    define(&mut doc, "Glyph", glyph);
    let mut placed = instance(&mut doc, "Uneven", "Glyph", Affine::scale_non_uniform(2.0, 1.0));
    placed.appearance = Appearance::basic(Paint::None, Paint::None, 1.0).into();
    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"blur": 2, "x": 2, "y": 2}), visible: true };
    let blur = Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true };
    placed.appearance.items[0].effects_mut().push(shadow.clone());
    placed.appearance.items[1].effects_mut().push(blur.clone());
    insert(&mut doc, placed);

    outline_simulated_characters("file.print", &mut doc, 100).unwrap();
    let mut fills = Vec::new();
    named(&doc.layers[0], "Uneven").unwrap().walk(&mut |node| {
        if let Some(fill) = node.appearance.fill() {
            fills.push((fill.paint.clone(), fill.effects.clone()));
        }
    });
    assert!(fills.iter().any(|(paint, fx)| *paint == Paint::solid(Color::BLACK) && fx.as_slice() == std::slice::from_ref(&blur)), "{fills:?}");
    let yellow = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
    assert!(fills.iter().any(|(paint, fx)| *paint == yellow && fx.as_slice() == std::slice::from_ref(&shadow)), "{fills:?}");
}

#[test]
fn simulated_character_outlines_draw_hidden_definition_roots() {
    let mut doc = Document::new(300.0, 100.0);
    let mut glyph = text(&mut doc, true, &[]);
    glyph.visible = false;
    glyph.name = Some("Definition root".into());
    define(&mut doc, "Glyph", glyph);
    let placed = instance(&mut doc, "Placed", "Glyph", Affine::IDENTITY);
    insert(&mut doc, placed);
    let mut carrier = text(&mut doc, true, &["Glyph"]);
    carrier.name = Some("Inline".into());
    insert(&mut doc, carrier);

    outline_simulated_characters("file.print", &mut doc, 100).unwrap();
    for name in ["Placed", "Inline"] {
        let parent = named(&doc.layers[0], name).unwrap();
        let root = named(parent, "Definition root").unwrap();
        assert!(root.visible, "the renderer draws the definition root placed by {name}");
        assert!(matches!(root.kind, NodeKind::Group { .. }), "{name} preserves its outlined text");
    }
    assert!(!doc.symbols[0].art.visible, "the definition itself is preserved");
}

#[test]
fn simulated_character_outlines_budget_a_nine_slice_placement() {
    use vectorcraft_color::{Gradient, GradientPaint};

    let mut doc = Document::new(300.0, 100.0);
    let glyph = text(&mut doc, true, &[]);
    // Gradient bars across both guides are drawn once in each cell they reach, and outlining
    // charges nothing for paths, so only the slice reservation pays for those copies.
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let mut members = vec![Arc::new(glyph)];
    for i in 0..40 {
        let y = f64::from(i);
        let bar = shapes::rectangle(Rect::new(0.0, y, 100.0, y + 60.0));
        members.push(Arc::new(Node::path(doc.alloc_id(), bar, Appearance::basic(gradient.clone(), Paint::None, 0.0))));
    }
    let art = Node::group(doc.alloc_id(), members);
    define(&mut doc, "Glyph", art);
    doc.set_symbol_nine_slice("Glyph", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let xf = Affine::scale_non_uniform(2.0, 1.5);
    let art = &doc.symbols[0].art;
    let source_count = art.count_with_masks();
    let growth = usize::try_from(doc.symbol_slice_map("Glyph", xf).unwrap().most_placed(art, &doc)).unwrap();
    assert!(growth > source_count + 200, "the bars span multiple slice cells: {growth}");
    let placed = instance(&mut doc, "Sliced", "Glyph", xf);
    insert(&mut doc, placed);
    let original = doc.clone();

    // Room for the source copy and the glyph outlines, but not for the copies slicing makes.
    let error = outline_simulated_characters("file.print", &mut doc, source_count + 100).unwrap_err();
    assert!(error.to_string().contains("print artwork limit"), "{error}");
    assert!(doc == original, "the refused placement leaves the source document intact");
    outline_simulated_characters("file.print", &mut doc, source_count + growth + 100).unwrap();
    assert!(matches!(named(&doc.layers[0], "Sliced").unwrap().kind, NodeKind::Group { .. }));
}

#[test]
fn bitmap_simulation_checks_white_after_an_inline_symbol_override() {
    use vectorcraft_doc::symbol_overrides::SymbolOverride;

    let mut doc = Document::new(200.0, 100.0);
    let cyan = patch(&mut doc, "Cyan", Color::rgb(0.0, 1.0, 1.0), Rect::new(0.0, 0.0, 200.0, 100.0));
    insert(&mut doc, cyan);
    let glyph = text(&mut doc, true, &[]);
    define(&mut doc, "Glyph", glyph);
    doc.symbols[0].dynamic = true;
    let mut painted = instance(&mut doc, "Ink override", "Glyph", Affine::IDENTITY);
    painted.extras_mut().symbol_overrides.push(SymbolOverride { fill: Some(Paint::solid(Color::WHITE)), ..Default::default() });
    define(&mut doc, "Inline", painted);
    let carrier = text(&mut doc, false, &["Inline"]);
    insert(&mut doc, carrier);

    let white_style = CharStyle { fill: Paint::solid(Color::WHITE), overprint_fill: true, ..Default::default() };
    let glyph = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 28.0), "H", white_style))));
    define(&mut doc, "White glyph", glyph);
    doc.symbols.last_mut().unwrap().dynamic = true;
    let mut painted = instance(&mut doc, "Yellow override", "White glyph", Affine::IDENTITY);
    painted.extras_mut().symbol_overrides.push(SymbolOverride { fill: Some(Paint::solid(Color::rgb(1.0, 1.0, 0.0))), ..Default::default() });
    define(&mut doc, "Yellow inline", painted);
    let mut carrier = text(&mut doc, false, &["Yellow inline"]);
    carrier.transform(Affine::translate((90.0, 0.0)), true);
    insert(&mut doc, carrier);

    let set = settings(json!({"advanced": {"overprints": "simulate", "printAsBitmap": true}}));
    let painted_pixels = |doc: &Document| {
        let bitmap = crate::cmd::printadvanced::prepare("file.print", doc, &set, &[], false).unwrap().unwrap();
        let image = pixels(&bitmap, RenderOptions::default());
        let rgba = image.as_chunks::<4>().0;
        // The 72-ppi bitmap can gain red over cyan at an antialiased glyph without producing a fully white pixel.
        let (rows, remaining) = rgba.as_chunks::<400>();
        assert!(remaining.is_empty());
        let white_knockout = rows.iter().flat_map(|row| &row[..200]).filter(|p| p[0] > 0 && p[1] >= 250 && p[2] >= 250).count();
        let green = rows.iter().flat_map(|row| &row[200..]).filter(|p| p[1].saturating_sub(p[0].max(p[2])) >= 64).count();
        (white_knockout, green)
    };
    doc.setup.discard_white_overprint = false;
    let (overprinted, _) = painted_pixels(&doc);
    doc.setup.discard_white_overprint = true;
    let (knocked_out, green) = painted_pixels(&doc);
    assert!(knocked_out > overprinted + 10, "the white glyph knocks out cyan: {knocked_out} affected pixels vs {overprinted}");
    assert!(green > 10, "the glyph recolored to yellow overprints cyan: {green} green pixels");
}

#[test]
fn simulated_character_outlines_skip_inline_art_omitted_on_an_open_path() {
    use vectorcraft_doc::{TextKind, symbol_overrides::SymbolOverride};

    let mut doc = Document::new(300.0, 100.0);
    let glyph = text(&mut doc, true, &[]);
    define(&mut doc, "Glyph", glyph);
    doc.symbols[0].dynamic = true;
    let mut painted = instance(&mut doc, "Painted", "Glyph", Affine::IDENTITY);
    painted.extras_mut().symbol_overrides.push(SymbolOverride { fill: Some(Paint::solid(Color::BLACK)), ..Default::default() });
    define(&mut doc, "Inline", painted);
    let mut carrier = text(&mut doc, false, &["Inline"]);
    let NodeKind::Text(t) = &mut carrier.kind else { panic!("expected text") };
    let mut line = craft_geom::BezPath::new();
    line.move_to((10.0, 40.0));
    line.line_to((250.0, 40.0));
    let path = craft_geom::PathData::from_bezpath(&line);
    t.kind = TextKind::OnPath { path: path.clone(), start: 0.0, end: None };
    let mut visible = doc.clone();
    insert(&mut visible, carrier.clone());

    let NodeKind::Text(t) = &mut carrier.kind else { panic!("expected text") };
    t.kind = TextKind::OnPath { path, start: -1.0, end: None };
    insert(&mut doc, carrier);
    let before = doc.clone();
    outline_simulated_characters("file.print", &mut doc, 0).unwrap();
    assert!(doc == before, "the omitted inline needs no copy");

    let error = outline_simulated_characters("file.print", &mut visible, 0).unwrap_err();
    assert!(error.to_string().contains("print artwork limit"), "{error}");
    outline_simulated_characters("file.print", &mut visible, 20).unwrap();
    assert!(named(&visible.layers[0], "Painted").is_some(), "visible inline artwork still draws");
}

#[test]
fn simulated_character_outlines_keep_glyph_clip_and_paint_roles() {
    use vectorcraft_doc::TextKind;
    use vectorcraft_render::effects;

    let mut doc = Document::new(300.0, 100.0);
    let mut mask = text(&mut doc, false, &[]);
    let frame = Rect::new(10.0, 10.0, 180.0, 90.0);
    let NodeKind::Text(t) = &mut mask.kind else { panic!("expected text") };
    t.xf = Affine::IDENTITY;
    t.kind = TextKind::Area { frame: shapes::rectangle(frame) };
    t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
    let style = &mut t.runs[0].style;
    style.fill = Paint::None;
    style.stroke = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
    style.stroke_width = 4.0;
    style.overprint_stroke = true;
    let glyph_clip = effects::clip_outline(&mask).expect("the clip text has glyphs");
    let art = patch(&mut doc, "Clipped art", Color::rgb(0.0, 1.0, 1.0), frame);
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
    group.set_clips(true);
    group.name = Some("Glyph clip".into());
    insert(&mut doc, group.clone());
    define(&mut doc, "Clip symbol", group);
    let placed = instance(&mut doc, "Placed clip", "Clip symbol", Affine::IDENTITY);
    insert(&mut doc, placed);

    outline_simulated_characters("file.print", &mut doc, 100).unwrap();
    let direct = &doc.layers[0].children().unwrap()[0];
    let placed = named(&doc.layers[0], "Placed clip").unwrap();
    for outlined in [direct.as_ref(), named(placed, "Glyph clip").unwrap()] {
        let [background, clip, over] = outlined.children().unwrap().as_slice() else { panic!("expected frame, glyph clip and stroke") };
        assert!(!outlined.clips() && clip.clips() && !background.clips() && !over.clips());
        let [region, art] = clip.children().unwrap().as_slice() else { panic!("expected glyph region and clipped art") };
        assert_eq!(effects::clip_outline(region), Some(glyph_clip.clone()));
        assert!(region.clip_paint().stroke.is_none());
        assert_eq!(art.name.as_deref(), Some("Clipped art"));
        assert_eq!(background.geometric_bounds(), Some(frame));
        let mut darkens = false;
        over.walk(&mut |node| {
            darkens |= node.appearance.items.iter().any(|item| item.blend() == vectorcraft_color::BlendMode::Darken);
        });
        assert!(darkens, "the separate stroke simulates its ink over the clip");
    }
}

/// Wrap art in separately defined symbols to reach the drawing boundary without deep source trees.
fn nested_instances(doc: &mut Document, mut art: Node, parents: usize) -> Node {
    for i in 0..parents {
        let name = format!("Parent {i}");
        define(doc, &name, art);
        art = instance(doc, "", &name, Affine::IDENTITY);
    }
    art
}

#[test]
fn simulated_character_outlines_keep_clip_children_within_depth() {
    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::depth::{MAX_DRAWN_DEPTH, with_deep_stack};

    with_deep_stack(|| {
        for placed in [false, true] {
            let mut doc = Document::new(300.0, 100.0);
            let mut glyph = text(&mut doc, true, &[]);
            glyph.name = Some("Deep ink".into());
            define(&mut doc, "Glyph", glyph);
            let ink = instance(&mut doc, "", "Glyph", Affine::IDENTITY);
            let child = nested_instances(&mut doc, ink, MAX_DRAWN_DEPTH - 4 - usize::from(placed));

            let mut mask = text(&mut doc, true, &[]);
            let NodeKind::Text(t) = &mut mask.kind else { panic!("expected text") };
            t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(5.0, 5.0, 150.0, 75.0)) };
            t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
            let mut clip = Node::group(doc.alloc_id(), vec![Arc::new(mask), Arc::new(child)]);
            clip.set_clips(true);
            let root = if placed {
                define(&mut doc, "Clip", clip);
                instance(&mut doc, "", "Clip", Affine::IDENTITY)
            } else {
                clip
            };
            insert(&mut doc, root);

            outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
            let ink = named(&doc.layers[0], "Deep ink").expect("the original child fits the drawing depth");
            assert!(!matches!(ink.kind, NodeKind::Text(_)));
            let mut darkens = false;
            ink.walk(&mut |node| darkens |= node.appearance.items.iter().any(|item| item.blend() == BlendMode::Darken));
            assert!(darkens, "the child keeps its simulated ink (placed={placed})");
        }
    });
}

#[test]
fn simulated_character_outlines_skip_unneeded_slice_depth() {
    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::depth::{MAX_DRAWN_DEPTH, with_deep_stack};

    with_deep_stack(|| {
        for discard in [false, true] {
            let mut doc = Document::new(300.0, 100.0);
            doc.setup.discard_white_overprint = discard;
            let mut ink = text(&mut doc, true, &[]);
            ink.name = Some("Corner ink".into());
            let mut other = text(&mut doc, discard, &[]);
            other.name = Some("Deep ordinary text".into());
            let NodeKind::Text(t) = &mut other.kind else { panic!("expected text") };
            // The corner text fits within one cell. Only the large text crosses the guides.
            t.xf = Affine::translate((100.0, 160.0)) * Affine::scale(5.0);
            if discard {
                t.runs[0].style.fill = Paint::solid(Color::WHITE);
            }
            let group = Node::group(doc.alloc_id(), vec![Arc::new(ink), Arc::new(other)]);
            define(&mut doc, "Mixed", group);
            doc.set_symbol_nine_slice("Mixed", Some(vectorcraft_doc::SymbolNineSlice::default()));
            let sliced = instance(&mut doc, "Sliced", "Mixed", Affine::scale_non_uniform(2.0, 1.5));
            let art = nested_instances(&mut doc, sliced, MAX_DRAWN_DEPTH - 4);
            insert(&mut doc, art);

            outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
            let ink = named(&doc.layers[0], "Corner ink").expect("the corner text fits");
            let mut darkens = false;
            ink.walk(&mut |node| darkens |= node.appearance.items.iter().any(|item| item.blend() == BlendMode::Darken));
            assert!(darkens, "the corner text still simulates its ink");
            let mut live = false;
            doc.layers[0].walk(&mut |node| {
                live |= node.name.as_deref() == Some("Deep ordinary text") && matches!(node.kind, NodeKind::Text(_));
            });
            assert!(live, "ordinary text beyond the drawing limit keeps its fallback");
        }
    });
}

#[test]
fn simulated_character_outlines_ignore_inline_already_beyond_slice_depth() {
    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::depth::{MAX_DRAWN_DEPTH, with_deep_stack};

    with_deep_stack(|| {
        let mut doc = Document::new(300.0, 100.0);
        let mut glyph = text(&mut doc, true, &[]);
        glyph.name = Some("Inline glyph".into());
        define(&mut doc, "Glyph", glyph);
        let mut ink = text(&mut doc, true, &[]);
        ink.name = Some("Corner ink".into());
        let mut carrier = text(&mut doc, false, &["Glyph"]);
        carrier.name = Some("Carrier".into());
        carrier.transform(Affine::translate((100.0, 50.0)), true);
        let mut crossing = text(&mut doc, false, &[]);
        crossing.name = Some("Across guides".into());
        crossing.transform(Affine::translate((100.0, 160.0)) * Affine::scale(5.0), true);
        let mixed = Node::group(doc.alloc_id(), vec![Arc::new(ink), Arc::new(carrier), Arc::new(crossing)]);
        define(&mut doc, "Mixed", mixed);
        let sliced = instance(&mut doc, "Sliced", "Mixed", Affine::scale_non_uniform(2.0, 1.5));
        // Both labels fit, but the carrier's inline starts outside the source drawing depth.
        let art = nested_instances(&mut doc, sliced, MAX_DRAWN_DEPTH - 4);
        insert(&mut doc, art);

        for guides in [None, Some(vectorcraft_doc::SymbolNineSlice::default())] {
            doc.set_symbol_nine_slice("Mixed", guides);
            let mut job = doc.clone();
            outline_simulated_characters("file.print", &mut job, 100_000).unwrap();
            let ink = named(&job.layers[0], "Corner ink").expect("the corner text fits");
            let mut darkens = false;
            ink.walk(&mut |node| darkens |= node.appearance.items.iter().any(|item| item.blend() == BlendMode::Darken));
            assert!(darkens, "the corner text still simulates its ink");
            let carrier = named(&job.layers[0], "Carrier").expect("the carrier fits");
            assert!(named(carrier, "Inline glyph").is_none(), "the source drawing depth already omits the inline, so it is not copied");
            let mut wrapped = false;
            job.layers[0].walk(&mut |node| {
                wrapped |=
                    node.name.as_deref() == Some("Across guides") && node.children().is_some_and(|cells| cells.iter().any(|cell| cell.clips()));
            });
            assert_eq!(wrapped, guides.is_some(), "only the sliced job wraps the neighboring text");
        }
    });
}

#[test]
fn simulated_character_outlines_report_slice_depth_exhaustion() {
    use vectorcraft_doc::depth::{MAX_DRAWN_DEPTH, with_deep_stack};

    with_deep_stack(|| {
        let mut doc = Document::new(300.0, 100.0);
        let glyph = text(&mut doc, true, &[]);
        define(&mut doc, "Glyph", glyph);
        let sliced = instance(&mut doc, "Sliced", "Glyph", Affine::scale_non_uniform(2.0, 1.5));
        // The glyph fits unsliced. Slicing it adds two more levels.
        let art = nested_instances(&mut doc, sliced, MAX_DRAWN_DEPTH - 3);
        insert(&mut doc, art);
        let mut unsliced = doc.clone();
        outline_simulated_characters("file.print", &mut unsliced, 100_000).unwrap();
        assert!(named(&unsliced.layers[0], "Sliced").is_some_and(|node| node.children().is_some()));

        doc.set_symbol_nine_slice("Glyph", Some(vectorcraft_doc::SymbolNineSlice::default()));
        let before = doc.clone();
        let error = outline_simulated_characters("file.print", &mut doc, 100_000).unwrap_err();
        assert!(error.to_string().contains("print artwork limit"), "{error}");
        assert!(doc == before, "the refusal leaves all character flags intact");
    });
}

#[test]
fn simulated_character_outlines_skip_overset_ink_at_slice_depth() {
    use vectorcraft_doc::{
        TextKind,
        depth::{MAX_DRAWN_DEPTH, with_deep_stack},
    };
    use vectorcraft_text::{FontDb, decorations, layout};

    with_deep_stack(|| {
        for underline in [false, true] {
            let mut doc = Document::new(300.0, 100.0);
            let mut area = text(&mut doc, underline, &[]);
            area.name = Some("Area label".into());
            let NodeKind::Text(t) = &mut area.kind else { panic!("expected text") };
            t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 120.0, 50.0)) };
            t.runs[0].text = if underline { " \n" } else { "H\n" }.into();
            t.runs[0].style.underline = underline;
            t.runs.push(TextRun::new("H", CharStyle { size: 90.0, overprint_fill: true, ..Default::default() }));
            let db = FontDb::global();
            let laid_out = layout(db, t);
            assert!(laid_out.overflow && laid_out.glyphs.iter().all(|g| g.run == 0));
            assert_eq!(laid_out.glyphs.iter().any(|g| !g.outline.elements().is_empty()), !underline);
            assert_eq!(!decorations(&laid_out, db, t).is_empty(), underline);

            define(&mut doc, "Area", area);
            doc.set_symbol_nine_slice("Area", Some(vectorcraft_doc::SymbolNineSlice::default()));
            let sliced = instance(&mut doc, "Sliced", "Area", Affine::scale_non_uniform(2.0, 1.5));
            let art = nested_instances(&mut doc, sliced, MAX_DRAWN_DEPTH - 3);
            insert(&mut doc, art);
            let before = doc.clone();
            let result = outline_simulated_characters("file.print", &mut doc, 100_000);
            if underline {
                let error = result.unwrap_err();
                assert!(error.to_string().contains("print artwork limit"), "{error}");
                assert!(doc == before);
            } else {
                result.unwrap();
                assert!(doc == before, "overset ink leaves the sliced placement live");
            }
        }
    });
}

#[test]
fn simulated_character_outlines_share_bounds_for_inline_candidates() {
    use vectorcraft_doc::TextKind;

    let mut doc = Document::new(300.0, 100.0);
    let glyph = text(&mut doc, true, &[]);
    define(&mut doc, "Ink", glyph);
    for i in 0..64 {
        let other = patch(&mut doc, "Unused", Color::BLACK, Rect::new(0.0, 0.0, 10.0, 10.0));
        define(&mut doc, &format!("Unused {i}"), other);
    }
    let mut carrier = text(&mut doc, false, &["Ink", "Ink", "Missing"]);
    let NodeKind::Text(t) = &mut carrier.kind else { panic!("expected text") };
    let mut line = craft_geom::BezPath::new();
    line.move_to((10.0, 40.0));
    line.line_to((250.0, 40.0));
    t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&line), start: -1.0, end: None };
    for _ in 0..12 {
        let mut frame = carrier.clone();
        frame.id = doc.alloc_id();
        insert(&mut doc, frame);
    }

    let before = doc.clone();
    let start = vectorcraft_doc::symbols_read();
    outline_simulated_characters("file.print", &mut doc, 0).unwrap();
    let reads = vectorcraft_doc::symbols_read() - start;
    assert!(doc == before, "the omitted inlines need no copies");
    assert!(reads <= 3 * doc.symbols.len(), "preflight shares its validation and lookup ({reads} symbol entries read)");
}

#[test]
fn simulated_character_outlines_use_first_inline_definition() {
    let mut doc = Document::new(300.0, 100.0);
    let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
    let first = patch(&mut doc, "First", Color::BLACK, bounds);
    define(&mut doc, "Shared", first);
    let second = patch(&mut doc, "Second", Color::BLACK, bounds);
    define(&mut doc, "Shared", second);
    for i in 0..16 {
        let art = patch(&mut doc, "Unused", Color::BLACK, bounds);
        define(&mut doc, &format!("Unused {i}"), art);
    }
    for offset in [0.0, 100.0, 200.0] {
        let mut carrier = text(&mut doc, true, &["Shared", "Missing"]);
        carrier.transform(Affine::translate((offset, 0.0)), true);
        insert(&mut doc, carrier);
    }
    let glyph = text(&mut doc, true, &[]);
    define(&mut doc, "Sliced glyph", glyph);
    doc.set_symbol_nine_slice("Sliced glyph", Some(vectorcraft_doc::SymbolNineSlice::default()));
    for offset in [0.0, 100.0] {
        let xf = Affine::translate((offset, 30.0)) * Affine::scale_non_uniform(2.0, 1.5);
        let sliced = instance(&mut doc, "Sliced", "Sliced glyph", xf);
        insert(&mut doc, sliced);
    }
    let start = vectorcraft_doc::symbols_read();
    // The lookup check needs enough budget for both nine-slice placements and their outline paths.
    outline_simulated_characters("file.print", &mut doc, 128).unwrap();
    let reads = vectorcraft_doc::symbols_read() - start;
    assert!(reads <= 2 * doc.symbols.len(), "placement and layout share their indexes across the pass ({reads} entries read)");
    let [left, right, _, sliced_left, sliced_right] = doc.layers[0].children().unwrap().as_slice() else {
        panic!("expected three outlined texts and two sliced glyphs");
    };
    assert!([sliced_left, sliced_right].iter().all(|node| node.children().is_some()));
    let bounds = |carrier: &Node| named(carrier, "First").unwrap().geometric_bounds().unwrap();
    assert!(bounds(left).x1 < bounds(right).x0, "each inline keeps its own placement transform");
    assert!(named(left, "Second").is_none() && named(right, "Second").is_none());
}

#[test]
fn simulated_character_outlines_skip_layout_for_unrelated_inline_references() {
    let mut doc = Document::new(300.0, 100.0);
    let glyph = text(&mut doc, true, &[]);
    define(&mut doc, "Unplaced ink", glyph);
    let patch = patch(&mut doc, "Mark", Color::BLACK, Rect::new(0.0, 0.0, 10.0, 10.0));
    define(&mut doc, "Mark", patch);
    let nested = text(&mut doc, false, &["Mark"]);
    define(&mut doc, "Nested", nested);
    for _ in 0..8 {
        let frame = text(&mut doc, false, &["Nested", "Mark", "Missing"]);
        insert(&mut doc, frame);
    }

    let before = doc.clone();
    let layouts = vectorcraft_text::test_fonts::layouts_on_this_thread();
    outline_simulated_characters("file.print", &mut doc, 0).unwrap();
    let started = vectorcraft_text::test_fonts::layouts_on_this_thread() - layouts;
    assert_eq!(started, 0, "unrelated inline references need no layout in preflight");
    assert!(doc == before);
}

#[test]
fn simulated_character_outlines_budget_row_effect_expansion() {
    use vectorcraft_doc::{Effect, RepeatKind, RepeatSpec};

    let fixture = |side, effects, inline, hidden: bool| {
        let mut doc = Document::new(300.0, 100.0);
        let chip = patch(&mut doc, "Chip", Color::BLACK, Rect::new(0.0, 0.0, 4.0, 4.0));
        let mut spec = RepeatSpec::grid(vec![Arc::new(chip)], 2.0, 2.0);
        if let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind {
            (*rows, *cols) = (side, side);
        }
        let mut repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(spec));
        repeat.visible = !hidden;
        let glyph = text(&mut doc, true, &[]);
        let art = if inline {
            let root = if hidden { Node::group(doc.alloc_id(), vec![Arc::new(repeat)]) } else { repeat };
            define(&mut doc, "Repeat", root);
            text(&mut doc, true, &["Repeat"])
        } else {
            Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(repeat)])
        };
        define(&mut doc, "Artwork", art);
        let mut placed = instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY);
        if effects {
            placed.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
            placed.appearance.fill_mut().unwrap().effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 3}), visible: true });
        }
        define(&mut doc, "Placement", placed);
        let carrier = text(&mut doc, true, &["Placement"]);
        insert(&mut doc, carrier);
        vectorcraft_pdf::printed_document(&doc, &settings(json!({"advanced": {"overprints": "simulate"}}))).into_owned()
    };

    for inline in [false, true] {
        let mut doc = fixture(500, true, inline, false);
        let original = doc.clone();
        let result = outline_simulated_characters("file.print", &mut doc, 100_000);
        assert!(result.is_err_and(|error| error.to_string().contains("print artwork limit")), "inline: {inline}");
        assert!(doc == original, "a refused print leaves the artwork intact");

        let mut hidden = fixture(500, true, inline, true);
        outline_simulated_characters("file.print", &mut hidden, 20).unwrap();
        let mut preserved = false;
        hidden.layers[0].walk(&mut |node| preserved |= !node.visible && matches!(node.kind, NodeKind::Repeat(_)));
        assert!(preserved, "hidden Repeat stays live with row effects active");

        let mut small = fixture(2, true, inline, false);
        let mut combined = small.clone();
        let carrier = combined.layers[0].children().unwrap()[0].clone();
        let copy = combined.reid(&carrier);
        insert(&mut combined, copy);
        let result = outline_simulated_characters("file.print", &mut combined, 20);
        assert!(result.is_err_and(|error| error.to_string().contains("print artwork limit")), "both placements share the budget");

        outline_simulated_characters("file.print", &mut small, 20).unwrap();
        let mut painted = 0;
        small.layers[0].walk(&mut |node| {
            if node.name.as_deref() == Some("Chip") {
                assert_eq!(node.appearance.fill().unwrap().effects[0].id, "distort.transform");
                painted += 1;
            }
        });
        assert_eq!(painted, 4);

        let mut plain = fixture(500, false, inline, false);
        outline_simulated_characters("file.print", &mut plain, 10).unwrap();
        let mut live = false;
        plain.layers[0].walk(&mut |node| live |= matches!(node.kind, NodeKind::Repeat(_)));
        assert!(live, "without effects to transfer the Repeat stays live");
    }
}

/// `content` in an Arc envelope that maps type from its glyphs, as a session's envelopes do.
fn print_envelope(doc: &mut Document, content: Vec<Arc<Node>>, bend: f64) -> Node {
    use vectorcraft_doc::EnvelopeKind;
    use vectorcraft_doc::live::EnvelopeOptions;

    // Print evaluation registers this too, so art expanded before it would map from other bounds.
    vectorcraft_text::register_envelope_ink();
    Node::new(
        doc.alloc_id(),
        NodeKind::Envelope {
            content,
            kind: Box::new(EnvelopeKind::Warp {
                style: "arc".into(),
                bend,
                h: 0.0,
                v: 0.0,
                horizontal: true,
                version: vectorcraft_doc::live::WARP_NET,
            }),
            fidelity: 50.0,
            options: EnvelopeOptions::NEW,
            frame: Box::new(Affine::IDENTITY),
            editing: false,
        },
    )
}

#[test]
fn simulated_character_outlines_warp_inline_art_when_transferring_envelope_rows() {
    use vectorcraft_doc::Effect;

    let fixture = |bend, inline| {
        let mut doc = Document::new(300.0, 100.0);
        let chip = patch(&mut doc, "Inline chip", Color::BLACK, Rect::new(0.0, 0.0, 12.0, 12.0));
        define(&mut doc, "Chip", chip);
        let names: &[_] = if inline { &["Chip"] } else { &["Missing"] };
        let glyph = text(&mut doc, true, names);
        let envelope = print_envelope(&mut doc, vec![Arc::new(glyph)], bend);
        // A separate overprinting text object makes the containing instance enter the outline pass.
        let companion = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(envelope)]);
        define(&mut doc, "Artwork", art);
        let mut placed = instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY);
        placed.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
        placed.appearance.fill_mut().unwrap().effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 3}), visible: true });
        insert(&mut doc, placed);
        doc
    };
    let check = |bend| {
        let mut doc = fixture(bend, true);
        outline_simulated_characters("file.print", &mut doc, 100).unwrap();
        let chip = named(&doc.layers[0], "Inline chip").expect("the envelope must contain the placed inline artwork");
        assert_eq!(chip.appearance.fill().unwrap().effects[0].id, "distort.transform");
        chip.path_data().unwrap().clone()
    };
    assert_ne!(check(0.0), check(55.0), "the inline graphic follows the envelope's warp");

    let mut missing = fixture(55.0, false);
    outline_simulated_characters("file.print", &mut missing, 100).unwrap();
    assert!(named(&missing.layers[0], "Inline chip").is_none());

    let mut refused = fixture(55.0, true);
    let before = refused.clone();
    let result = outline_simulated_characters("file.print", &mut refused, 5);
    assert!(result.is_err_and(|error| error.to_string().contains("print artwork limit")));
    assert!(refused == before, "a refused outline leaves the input unchanged");
}

#[test]
fn simulated_character_outlines_clip_warped_text_to_glyphs() {
    use vectorcraft_doc::{Effect, NodeId, TextKind};
    use vectorcraft_render::effects;

    for grouped in [false, true] {
        let mut doc = Document::new(300.0, 100.0);
        let frame = Rect::new(0.0, 0.0, 200.0, 80.0);
        let chip = patch(&mut doc, "Inline chip", Color::BLACK, Rect::new(0.0, 0.0, 12.0, 12.0));
        define(&mut doc, "Chip", chip);
        let mut mask = text(&mut doc, false, &["Chip"]);
        let NodeKind::Text(t) = &mut mask.kind else { panic!("expected text") };
        t.xf = Affine::IDENTITY;
        t.kind = TextKind::Area { frame: shapes::rectangle(frame) };
        if grouped {
            t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        }
        let (glyphs, _) = effects::clip_outline(&mask).unwrap();
        let glyphs = Node::path(mask.id, craft_geom::PathData::from_bezpath(&glyphs), Appearance::default());
        let wrap = |mask| if grouped { Node::group(NodeId(0), vec![Arc::new(mask)]) } else { mask };
        let art = patch(&mut doc, "Clipped art", Color::BLACK, frame);
        let clip = |id, mask| Node::new(id, NodeKind::Group { children: vec![Arc::new(wrap(mask)), Arc::new(art.clone())], clip: true });
        let mut group = clip(doc.alloc_id(), mask);
        group.name = Some("Warped clip".into());
        // Give both envelopes the same source bounds, independent of the mask's layout bounds.
        let anchor = Arc::new(patch(&mut doc, "Warp bounds", Color::BLACK, frame));
        let companion = text(&mut doc, true, &["Chip"]);
        let envelope = print_envelope(&mut doc, vec![Arc::new(group), Arc::new(companion), anchor.clone()], 55.0);
        let reference = print_envelope(&mut doc, vec![Arc::new(clip(NodeId(0), glyphs)), anchor], 55.0);
        let expected = vectorcraft_doc::live::expand_deep(&reference, None);
        let region = |group: &Node| effects::clip_outline(&group.children().unwrap()[0]).unwrap().0;
        define(&mut doc, "Artwork", envelope);
        let mut placed = instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY);
        placed.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
        placed.appearance.fill_mut().unwrap().effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 3}), visible: true });
        insert(&mut doc, placed);

        outline_simulated_characters("file.print", &mut doc, 100).unwrap();
        let clip = named(&doc.layers[0], "Warped clip").unwrap();
        assert!(clip.clips());
        assert!(named(&clip.children().unwrap()[0], "Inline chip").is_none(), "the clipping path must exclude the inline placement");
        assert!(region(clip) == region(&expected.children().unwrap()[0]), "the warp clips to the glyphs alone (grouped mask: {grouped})");
        assert!(named(&doc.layers[0], "Inline chip").is_some(), "painted text still places inline graphics");
    }
}

#[test]
fn simulated_character_outlines_skip_hidden_envelope_inline_art() {
    use vectorcraft_doc::{Effect, RepeatSpec};

    for hidden_group in [false, true] {
        let mut doc = Document::new(300.0, 100.0);
        let chips = (0..64).map(|_| Arc::new(patch(&mut doc, "Inline chip", Color::BLACK, Rect::new(0.0, 0.0, 12.0, 12.0)))).collect();
        let art = Node::group(doc.alloc_id(), chips);
        define(&mut doc, "Chip", art);

        let mut glyph = text(&mut doc, false, &["Chip"]);
        glyph.transform(Affine::translate((120.0, 45.0)), true);
        let mut hidden = if hidden_group {
            // Deep evaluation must also leave live artwork under this hidden group alone.
            let key = patch(&mut doc, "Repeat key", Color::BLACK, Rect::new(0.0, 0.0, 5.0, 5.0));
            let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(key)], 2.0, 2.0)));
            Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(repeat)])
        } else {
            glyph
        };
        hidden.visible = false;
        let anchor = patch(&mut doc, "Visible anchor", Color::BLACK, Rect::new(0.0, 0.0, 30.0, 10.0));
        let content = vec![Arc::new(Node::group(doc.alloc_id(), vec![Arc::new(anchor), Arc::new(hidden)]))];
        let envelope = print_envelope(&mut doc, content, 55.0);
        let ordinary = vectorcraft_doc::live::expanded_group(&envelope, None);
        let expected = named(&ordinary, "Visible anchor").unwrap().path_data().unwrap();
        let companion = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(envelope)]);
        define(&mut doc, "Artwork", art);
        let mut placed = instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY);
        placed.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
        placed.appearance.fill_mut().unwrap().effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 3}), visible: true });
        insert(&mut doc, placed);

        outline_simulated_characters("file.print", &mut doc, 20).unwrap();
        assert!(named(&doc.layers[0], "Inline chip").is_none(), "hidden group: {hidden_group}");
        if hidden_group {
            let mut kept_live = false;
            doc.layers[0].walk(&mut |node| kept_live |= matches!(node.kind, NodeKind::Repeat(_)));
            assert!(kept_live, "the hidden Repeat stays live");
        }
        let anchor = named(&doc.layers[0], "Visible anchor").unwrap();
        assert_eq!(anchor.path_data().unwrap(), expected, "hidden group: {hidden_group}");
        assert_eq!(anchor.appearance.fill().unwrap().effects.len(), 1);
    }
}

#[test]
fn simulated_character_outlines_keep_stroke_effects_on_warped_inline_type() {
    use vectorcraft_doc::Effect;

    for fill_effect in [false, true] {
        let mut doc = Document::new(300.0, 100.0);
        let fill = Paint::solid(Color::BLACK);
        let stroke = Paint::solid(Color::rgb(0.8, 0.2, 0.1));
        let style = CharStyle { fill: fill.clone(), stroke: stroke.clone(), stroke_width: 2.0, size: 24.0, ..Default::default() };
        let mut glyph = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(0.0, 24.0), "H", style))));
        glyph.name = Some("Inline type".into());
        glyph.transform(Affine::scale_non_uniform(2.0, 1.0), true);
        define(&mut doc, "Glyph", glyph);
        let carrier = text(&mut doc, false, &["Glyph"]);
        let envelope = print_envelope(&mut doc, vec![Arc::new(carrier)], 55.0);
        let companion = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(envelope)]);
        define(&mut doc, "Artwork", art);
        let mut placed = instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY);
        placed.appearance = Appearance::basic(Paint::None, Paint::None, 2.0).into();
        let effect = |dx| Effect { id: "distort.transform".into(), params: json!({"moveH": dx}), visible: true };
        if fill_effect {
            placed.appearance.fill_mut().unwrap().effects.push(effect(3));
        }
        placed.appearance.stroke_mut().unwrap().effects.push(effect(7));
        insert(&mut doc, placed);

        outline_simulated_characters("file.print", &mut doc, 100).unwrap();
        let outlined = named(&doc.layers[0], "Inline type").unwrap();
        let rows = outlined.children().unwrap();
        let row = |paint| rows.iter().filter_map(|node| node.appearance.fill()).find(|row| row.paint == paint).unwrap();
        let stroke = row(stroke);
        assert_eq!(stroke.effects.len(), 1, "the filled stroke keeps only its source row effects");
        assert_eq!(stroke.effects[0].params, json!({"moveH": 7}));
        let fill = row(fill);
        assert_eq!(fill.effects.len(), usize::from(fill_effect));
        if fill_effect {
            assert_eq!(fill.effects[0].params, json!({"moveH": 3}));
        }
    }
}

#[test]
fn simulated_character_outlines_respect_nested_envelope_inline_depth() {
    use vectorcraft_doc::depth::{MAX_DRAWN_DEPTH, with_deep_stack};

    with_deep_stack(|| {
        for parents in [MAX_DRAWN_DEPTH - 7, MAX_DRAWN_DEPTH - 6] {
            let mut doc = Document::new(300.0, 100.0);
            let mut glyph = text(&mut doc, true, &[]);
            glyph.name = Some("Envelope inline ink".into());
            define(&mut doc, "Glyph", glyph);
            let carrier = text(&mut doc, false, &["Glyph"]);
            let content = Node::group(doc.alloc_id(), vec![Arc::new(carrier)]);
            let envelope = print_envelope(&mut doc, vec![Arc::new(content)], 55.0);
            let companion = text(&mut doc, true, &[]);
            let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(envelope)]);
            define(&mut doc, "Artwork", art);
            let placed = effected_print_instance(&mut doc, Affine::IDENTITY);
            let art = nested_instances(&mut doc, placed, parents);
            insert(&mut doc, art);

            outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
            // Outline the inline only if it fits at its actual depth. Past it, the inline is not
            // drawn, so it is not copied either.
            let ink = named(&doc.layers[0], "Envelope inline ink");
            if parents == MAX_DRAWN_DEPTH - 6 {
                assert!(ink.is_none(), "the inline beyond the drawing depth is not copied");
            } else {
                assert!(ink.is_some_and(|ink| !matches!(ink.kind, NodeKind::Text(_))), "the inline within the drawing depth is outlined");
            }
        }
    });
}

#[test]
fn simulated_character_outlines_report_sliced_envelope_depth_exhaustion() {
    use vectorcraft_doc::depth::{MAX_DRAWN_DEPTH, with_deep_stack};

    with_deep_stack(|| {
        let mut doc = Document::new(300.0, 100.0);
        let mut ink = text(&mut doc, true, &[]);
        ink.name = Some("Envelope ink".into());
        ink.transform(Affine::translate((100.0, 170.0)) * Affine::scale(5.0), true);
        let content = Node::group(doc.alloc_id(), vec![Arc::new(ink)]);
        let envelope = print_envelope(&mut doc, vec![Arc::new(content)], 55.0);
        let companion = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(envelope)]);
        define(&mut doc, "Artwork", art);
        let placed = effected_print_instance(&mut doc, Affine::scale_non_uniform(2.0, 1.5));
        let art = nested_instances(&mut doc, placed, MAX_DRAWN_DEPTH - 6);
        insert(&mut doc, art);

        let mut unsliced = doc.clone();
        outline_simulated_characters("file.print", &mut unsliced, 100_000).unwrap();
        assert!(named(&unsliced.layers[0], "Envelope ink").is_some_and(|ink| ink.children().is_some()));

        doc.set_symbol_nine_slice("Artwork", Some(vectorcraft_doc::SymbolNineSlice::default()));
        let before = doc.clone();
        let error = outline_simulated_characters("file.print", &mut doc, 100_000).unwrap_err();
        assert!(error.to_string().contains("print artwork limit"), "{error}");
        assert!(doc == before, "the refusal leaves the document unchanged");
    });
}

fn effected_print_instance(doc: &mut Document, xf: Affine) -> Node {
    let mut placed = instance(doc, "Placed", "Artwork", xf);
    placed.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
    placed.appearance.fill_mut().unwrap().effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: json!({"moveH": 3}),
        visible: true,
    });
    placed
}

#[test]
fn simulated_character_outlines_budget_paths_from_one_inline_text_node() {
    let mut doc = Document::new(300.0, 100.0);
    let mut glyph = text(&mut doc, true, &[]);
    let NodeKind::Text(t) = &mut glyph.kind else { panic!("expected text") };
    let run = t.runs[0].clone();
    t.runs.extend(std::iter::repeat_n(run, 15));
    define(&mut doc, "Many runs", glyph);
    let carrier = text(&mut doc, false, &["Many runs"]);
    insert(&mut doc, carrier);

    let mut ample = doc.clone();
    outline_simulated_characters("file.print", &mut ample, 100).unwrap();
    let mut painted = 0;
    ample.layers[0].walk(&mut |node| painted += usize::from(node.path_data().is_some()));
    assert!(painted > 8, "the inline text generates more paths than the smaller budget");

    let before = doc.clone();
    let error = outline_simulated_characters("file.print", &mut doc, 8).unwrap_err();
    assert!(error.to_string().contains("print artwork limit"), "{error}");
    assert!(doc == before, "the refusal leaves the document unchanged");
}

/// Does any fill or stroke under `root` draw `paint` with Darken?
fn darkens_paint(root: &Node, paint: &Paint) -> bool {
    let mut darkens = false;
    root.walk(&mut |node| {
        darkens |= node.appearance.items.iter().any(|item| item.blend() == vectorcraft_color::BlendMode::Darken && item.paint() == paint);
    });
    darkens
}

/// A clip group whose clipping path is area type with an overprinting stroke and no fill.
fn stroked_type_clip(doc: &mut Document, stroke: &Paint) -> Node {
    use vectorcraft_doc::TextKind;

    let mut mask = text(doc, false, &[]);
    let frame = Rect::new(10.0, 10.0, 180.0, 90.0);
    let NodeKind::Text(t) = &mut mask.kind else { panic!("expected text") };
    t.xf = Affine::IDENTITY;
    t.kind = TextKind::Area { frame: shapes::rectangle(frame) };
    let style = &mut t.runs[0].style;
    style.fill = Paint::None;
    style.stroke = stroke.clone();
    style.stroke_width = 4.0;
    style.overprint_stroke = true;
    let art = patch(doc, "Clipped art", Color::rgb(0.0, 1.0, 1.0), frame);
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
    group.set_clips(true);
    group
}

#[test]
fn simulated_character_outlines_keep_the_paint_of_warped_clipping_type() {
    let mut doc = Document::new(300.0, 100.0);
    let magenta = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
    let clip = stroked_type_clip(&mut doc, &magenta);
    let envelope = print_envelope(&mut doc, vec![Arc::new(clip)], 55.0);
    // A separate overprinting text object makes the containing instance enter the outline pass.
    let companion = text(&mut doc, true, &[]);
    let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(envelope)]);
    define(&mut doc, "Artwork", art);
    let placed = effected_print_instance(&mut doc, Affine::IDENTITY);
    insert(&mut doc, placed);

    outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
    assert!(named(&doc.layers[0], "Clipped art").is_some(), "the warped clip keeps its contents");
    assert!(darkens_paint(&doc.layers[0], &magenta), "the clipping type's stroke still prints with its simulated ink");
}

#[test]
fn simulated_character_outlines_reshape_warped_clipping_type_with_its_paint() {
    use vectorcraft_doc::Effect;
    use vectorcraft_render::effects;

    let paths = |n: &Node| {
        let mut out = vec![];
        n.walk(&mut |c| out.extend(c.path_data().cloned()));
        out
    };
    let transform = |params| Effect { id: "distort.transform".into(), params, visible: true };
    for (painted, distort) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut doc = Document::new(300.0, 100.0);
        let mut mask = text(&mut doc, false, &[]);
        let NodeKind::Text(t) = &mut mask.kind else { panic!("expected text") };
        let mut run = t.runs[0].clone();
        run.text = "I".into();
        t.runs.push(run);
        if !painted {
            t.runs.iter_mut().for_each(|run| run.style.fill = Paint::None);
        }
        mask.appearance.effects.push(transform(json!({"moveH": 30, "moveV": 10})));
        let frame = Rect::new(0.0, 0.0, 200.0, 80.0);
        let art = patch(&mut doc, "Clipped art", Color::BLACK, frame);
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
        group.name = Some("Warped clip".into());
        group.set_clips(true);
        let anchor = patch(&mut doc, "Warp bounds", Color::BLACK, frame);
        let mut envelope = print_envelope(&mut doc, vec![Arc::new(anchor), Arc::new(group)], 55.0);
        if let NodeKind::Envelope { options, .. } = &mut envelope.kind {
            options.distort_appearance = distort;
        }
        let drawn = effects::expand_live_deep(Some(&doc), &envelope);
        let companion = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(envelope)]);
        define(&mut doc, "Artwork", art);
        let placed = effected_print_instance(&mut doc, Affine::IDENTITY);
        insert(&mut doc, placed);

        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        let clip = named(&doc.layers[0], "Warped clip").unwrap();
        let members = clip.children().unwrap();
        assert!(clip.clips() && members.len() == if painted { 3 } else { 2 }, "the letters, their fill and the art: {clip:?}");
        let region = |clip: &Node| effects::clip_outline(&clip.children().unwrap()[0]).unwrap().0;
        assert!(region(clip) == region(named(&drawn, "Warped clip").unwrap()), "the print clips to the region the canvas draws");
        if painted {
            let (letters, fill) = (&members[0], &members[1]);
            assert_eq!(paths(fill), paths(letters), "the fill covers what the letters clip to");
            assert_eq!(fill.appearance.effects, letters.appearance.effects, "the type's effect reshapes both after the bend");
        }
    }
}

/// Clipping type with an Outline Stroke effect without a width, in an envelope, clips to the outline
/// of its characters' 6 pt strokes in simulated print artwork, as on the canvas, and the fill of the
/// characters covers that region.
#[test]
fn simulated_character_outlines_keep_the_stroke_of_warped_clipping_type() {
    use craft_geom::Shape;
    use vectorcraft_render::effects;

    fn clip_group(n: &Node) -> Option<&Node> {
        if n.clips() { Some(n) } else { n.children()?.iter().find_map(|c| clip_group(c)) }
    }
    // The letters that clip, their fill and the art.
    let members = |root: &Node| -> [Arc<Node>; 3] {
        let clip = clip_group(named(root, "Warped clip").unwrap()).unwrap();
        clip.children().unwrap().clone().try_into().unwrap()
    };
    let region = |root: &Node| effects::clip_outline(&members(root)[0]).unwrap().0.bounding_box();
    let mut canvas = vec![];
    for width in [1.0, 6.0] {
        let mut doc = Document::new(300.0, 100.0);
        let mut mask = text(&mut doc, false, &[]);
        let NodeKind::Text(t) = &mut mask.kind else { panic!("expected text") };
        (t.runs[0].style.stroke, t.runs[0].style.stroke_width) = (Paint::solid(Color::BLACK), width);
        mask.appearance.effects.push(effects::new_effect("path.outlineStroke", &json!({})).unwrap());
        let frame = Rect::new(0.0, 0.0, 200.0, 80.0);
        let art = patch(&mut doc, "Clipped art", Color::BLACK, frame);
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(mask), Arc::new(art)]);
        group.name = Some("Warped clip".into());
        group.set_clips(true);
        let anchor = patch(&mut doc, "Warp bounds", Color::BLACK, frame);
        let envelope = print_envelope(&mut doc, vec![Arc::new(anchor), Arc::new(group)], 55.0);
        let drawn = region(&effects::expand_live_deep(Some(&doc), &envelope));
        let companion = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(envelope)]);
        define(&mut doc, "Artwork", art);
        let placed = effected_print_instance(&mut doc, Affine::IDENTITY);
        insert(&mut doc, placed);

        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        let printed = region(&doc.layers[0]);
        let near = |a: f64, b: f64| (a - b).abs() < 0.05;
        assert!(near(printed.x0, drawn.x0) && near(printed.x1, drawn.x1), "{width} pt: {printed:?}, want {drawn:?}");
        assert!(near(printed.y0, drawn.y0) && near(printed.y1, drawn.y1), "{width} pt: {printed:?}, want {drawn:?}");
        // The effect on the instance's fill moves the letters' fill 3 pt to the right, and that fill
        // paints the whole region there.
        let fill = vectorcraft_render::painted_bounds(&doc, &members(&doc.layers[0])[1]).unwrap();
        assert!(near(fill.x0, printed.x0 + 3.0) && near(fill.x1, printed.x1 + 3.0), "{width} pt: the fill {fill:?} covers {printed:?}");
        assert!(near(fill.y0, printed.y0) && near(fill.y1, printed.y1), "{width} pt: the fill {fill:?} covers {printed:?}");
        canvas.push(drawn);
    }
    assert!(canvas[1].width() > canvas[0].width() + 3.0, "the region takes the width of the stroke: {canvas:?}");
}

#[test]
fn simulated_character_outlines_budget_unmatched_compound_blend_members() {
    use craft_geom::{FillRule, PathData, SubPath};
    use vectorcraft_doc::{BlendSpacing, BlendSpec, NodeId, live};

    let mut doc = Document::new(300.0, 100.0);
    let squares = (0..200)
        .map(|i| {
            let (x, y) = (f64::from(i % 20) * 3.0, f64::from(i / 20) * 3.0);
            SubPath::polyline(&[Point::new(x, y), Point::new(x + 2.0, y), Point::new(x + 2.0, y + 2.0)], true)
        })
        .collect();
    let members = vec![
        Arc::new(Node::path(NodeId(0), PathData::new(vec![]), Appearance::default())),
        Arc::new(Node::path(NodeId(0), PathData::new(squares), Appearance::default())),
    ];
    let mut compound = Node::new(doc.alloc_id(), NodeKind::Compound { children: members, rule: FillRule::NonZero });
    compound.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    let key = |doc: &mut Document, extra: Option<Node>| {
        // The compound's turn falls on this group, which is not shared, so it stays unmatched.
        let rect = Arc::new(patch(doc, "Key", Color::BLACK, Rect::new(0.0, 0.0, 10.0, 10.0)));
        let rect = Node::group(doc.alloc_id(), vec![rect]);
        let glyph = text(doc, true, &[]);
        let members = [rect, glyph].into_iter().chain(extra).map(Arc::new).collect();
        Arc::new(Node::group(doc.alloc_id(), members))
    };
    let keys = vec![key(&mut doc, Some(compound)), key(&mut doc, None)];
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(100), ..Default::default() });
    let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys, spec });
    let generated = live::expanded_group(&blend, None).count();
    assert!(generated > 15_000, "each step splits the unmatched compound into its contours: {generated}");
    insert(&mut doc, blend);

    let before = doc.clone();
    let error = outline_simulated_characters("file.print", &mut doc, generated / 2).unwrap_err();
    assert!(error.to_string().contains("print artwork limit"), "{error}");
    assert!(doc == before, "the refused Blend leaves the document unchanged");
    outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
}

#[test]
fn simulated_character_outlines_skip_transparent_text() {
    let fixture = |opacity| {
        let mut doc = Document::new(300.0, 100.0);
        let chips = (0..100).map(|_| Arc::new(patch(&mut doc, "Inline chip", Color::BLACK, Rect::new(0.0, 0.0, 2.0, 2.0)))).collect();
        let art = Node::group(doc.alloc_id(), chips);
        define(&mut doc, "Chips", art);
        let mut carrier = text(&mut doc, true, &["Chips"; 3]);
        carrier.opacity = opacity;
        insert(&mut doc, carrier);
        doc
    };

    let mut transparent = fixture(0.0);
    let before = transparent.clone();
    outline_simulated_characters("file.print", &mut transparent, 20).unwrap();
    assert!(transparent == before, "fully transparent text paints nothing and needs no copies");

    let mut painted = fixture(0.5);
    let error = outline_simulated_characters("file.print", &mut painted, 20).unwrap_err();
    assert!(error.to_string().contains("print artwork limit"), "{error}");
}

#[test]
fn simulated_character_outlines_budget_projected_linked_masks() {
    use vectorcraft_doc::{OpacityMask, RepeatKind, RepeatSpec};

    let fixture = |side| {
        let mut doc = Document::new(300.0, 100.0);
        let key = patch(&mut doc, "Mask key", Color::WHITE, Rect::new(0.0, 0.0, 0.5, 0.5));
        let mut spec = RepeatSpec::grid(vec![Arc::new(key)], 0.1, 0.1);
        if let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind {
            (*rows, *cols) = (side, side);
        }
        let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(spec));
        let masked =
            patch(&mut doc, "Masked", Color::BLACK, Rect::new(0.0, 0.0, 40.0, 40.0)).with_mask(Some(Box::new(OpacityMask::new(repeat, false))));
        let glyph = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(masked)]);
        define(&mut doc, "Artwork", art);
        let mut placed = instance(&mut doc, "Projected", "Artwork", Affine::IDENTITY);
        attach_projection(&mut placed, Homography([[1.0, 0.0, 25.0], [0.0, 1.0, 0.0], [0.003, 0.0, 1.0]]).to_array());
        insert(&mut doc, placed);
        doc
    };

    let mut small = fixture(2);
    outline_simulated_characters("file.print", &mut small, 100_000).unwrap();
    let mask = named(&small.layers[0], "Masked").and_then(|node| node.extras().mask.clone()).expect("the projected art keeps its mask");
    assert!(!matches!(mask.art.kind, NodeKind::Repeat(_)), "projection evaluates the linked mask");

    let mut large = fixture(320);
    let before = large.clone();
    let error = outline_simulated_characters("file.print", &mut large, 100_000).unwrap_err();
    assert!(error.to_string().contains("print artwork limit"), "{error}");
    assert!(large == before, "the refusal leaves the document unchanged");
}

#[test]
fn simulated_character_outlines_warp_placed_symbols_in_envelopes() {
    let fixture = |bend| {
        let mut doc = Document::new(300.0, 100.0);
        let chip = patch(&mut doc, "Envelope chip", Color::BLACK, Rect::new(20.0, 20.0, 60.0, 60.0));
        define(&mut doc, "Chip", chip);
        let placed_chip = instance(&mut doc, "Chip instance", "Chip", Affine::IDENTITY);
        let anchor = patch(&mut doc, "Warp bounds", Color::BLACK, Rect::new(0.0, 0.0, 200.0, 80.0));
        let envelope = print_envelope(&mut doc, vec![Arc::new(anchor), Arc::new(placed_chip)], bend);
        let companion = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(envelope)]);
        define(&mut doc, "Artwork", art);
        let placed = effected_print_instance(&mut doc, Affine::IDENTITY);
        insert(&mut doc, placed);
        doc
    };
    let chip = |bend| {
        let mut doc = fixture(bend);
        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        let chip = named(&doc.layers[0], "Envelope chip").expect("the placed symbol art prints");
        chip.path_data().unwrap().clone()
    };
    assert_ne!(chip(0.0), chip(55.0), "the symbol art follows the envelope's warp");

    let mut refused = fixture(55.0);
    let before = refused.clone();
    let result = outline_simulated_characters("file.print", &mut refused, 6);
    assert!(result.is_err_and(|error| error.to_string().contains("print artwork limit")));
    assert!(refused == before, "a refused placement leaves the input unchanged");
}

/// Print bends a symbol instance in perspective in an envelope where the canvas does: drawn on its
/// plane once, then bent. A Repeat in its symbol, which print does not outline first, is on the plane
/// too, also when the instance is in the symbol of another one.
#[test]
fn simulated_character_outlines_bend_a_projected_instance_where_the_canvas_does() {
    for (repeated, nested) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut doc = Document::new(300.0, 100.0);
        let side = if repeated { 12.0 } else { 40.0 };
        let mut chip = patch(&mut doc, "Envelope chip", Color::BLACK, Rect::new(20.0, 20.0, 20.0 + side, 20.0 + side));
        if repeated {
            let grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(chip)], 2.0, 2.0);
            chip = Node::new(doc.alloc_id(), NodeKind::Repeat(grid));
        }
        define(&mut doc, "Chip", chip);
        let mut placed_chip = instance(&mut doc, "Chip instance", "Chip", Affine::IDENTITY);
        attach_projection(&mut placed_chip, Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.005, 0.0, 1.0]]).to_array());
        if nested {
            let held = Node::group(doc.alloc_id(), vec![Arc::new(placed_chip)]);
            define(&mut doc, "Outer", held);
            placed_chip = instance(&mut doc, "Outer instance", "Outer", Affine::IDENTITY);
        }
        let anchor = patch(&mut doc, "Warp bounds", Color::BLACK, Rect::new(0.0, 0.0, 200.0, 80.0));
        let envelope = print_envelope(&mut doc, vec![Arc::new(anchor), Arc::new(placed_chip)], 55.0);
        let canvas = vectorcraft_render::effects::expanded_live_group(Some(&doc), &envelope);
        let companion = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(envelope)]);
        define(&mut doc, "Artwork", art);
        // The effect on the placed artwork's fill moves it 3 pt to the right.
        let placed = effected_print_instance(&mut doc, Affine::IDENTITY);
        insert(&mut doc, placed);
        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();

        // The last chip of the Repeat is the one on its far side.
        let chip = |art: &Node| named(art, "Envelope chip").expect("the symbol art").geometric_bounds().unwrap();
        let (shown, printed) = (chip(&canvas), chip(&doc.layers[0]));
        for (what, off) in [
            ("left", printed.x0 - 3.0 - shown.x0),
            ("right", printed.x1 - 3.0 - shown.x1),
            ("top", printed.y0 - shown.y0),
            ("bottom", printed.y1 - shown.y1),
        ] {
            assert!(off.abs() < 0.05, "{what}, repeated: {repeated}, nested: {nested}: {printed:?} in print, {shown:?} on the canvas");
        }
    }
}

/// A symbol instance in perspective straight in an envelope on the page: print fits its gradients to the
/// bent art, as the canvas does.
#[test]
fn simulated_character_outlines_fit_the_gradients_of_a_projected_instance_to_the_bent_art() {
    use vectorcraft_doc::color::{Gradient, GradientKind, GradientPaint, GradientStop};

    let mut doc = Document::new(300.0, 100.0);
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let mut chip = patch(&mut doc, "Gradient chip", Color::BLACK, Rect::new(20.0, 20.0, 60.0, 60.0));
    chip.appearance = Appearance::basic(paint, Paint::None, 0.0).into();
    let glyph = text(&mut doc, true, &[]);
    let art = Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(chip)]);
    define(&mut doc, "Chip", art);
    let mut placed = instance(&mut doc, "Chip instance", "Chip", Affine::IDENTITY);
    attach_projection(&mut placed, Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.005, 0.0, 1.0]]).to_array());
    // The frame holds the box of the instance and its art, so both give the envelope the same bounds.
    let anchor = patch(&mut doc, "Warp bounds", Color::BLACK, Rect::new(-200.0, -200.0, 300.0, 300.0));
    let envelope = print_envelope(&mut doc, vec![Arc::new(anchor), Arc::new(placed)], 55.0);
    insert(&mut doc, envelope);

    // Where the gradient starts and ends in what the envelope draws.
    let ends = |doc: &Document| {
        let envelope = &doc.layers[0].children().unwrap()[0];
        let drawn = vectorcraft_render::effects::expanded_live_group(Some(doc), envelope);
        let chip = named(&drawn, "Gradient chip").expect("the symbol art");
        let bounds = chip.geometric_bounds().unwrap();
        let Some(Paint::Gradient(gradient)) = chip.appearance.fill().map(|fill| &fill.paint) else { panic!("a gradient") };
        let geom = gradient.resolve(bounds);
        (bounds, geom.start, geom.end)
    };
    let (shown, start, end) = ends(&doc);
    outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
    assert!(named(&doc.layers[0], "Gradient chip").is_some(), "print replaces the instance with its art");
    let (printed, from, to) = ends(&doc);
    assert!((printed.x0 - shown.x0).abs() < 0.05 && (printed.y1 - shown.y1).abs() < 0.05, "{printed:?} in print, {shown:?} on the canvas");
    assert!(from.distance(start) < 0.05 && to.distance(end) < 0.05, "{from:?} to {to:?} in print, {start:?} to {end:?} on the canvas");
}

/// A symbol of overprinting type beside a Repeat of `side` by `side` chips, 14 pt apart from (20, 20), and
/// an instance of it in perspective, in an envelope when `bent`. The box of the last chip comes with it.
fn projected_type_and_repeat(side: u32, bent: bool) -> (Document, Rect) {
    use vectorcraft_doc::{RepeatKind, RepeatSpec};

    let mut doc = Document::new(300.0, 100.0);
    let chip = patch(&mut doc, "Repeated chip", Color::BLACK, Rect::new(20.0, 20.0, 32.0, 32.0));
    let mut grid = RepeatSpec::grid(vec![Arc::new(chip)], 2.0, 2.0);
    if let RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
        (*rows, *cols) = (side, side);
    }
    let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(grid));
    let glyph = text(&mut doc, true, &[]);
    let art = Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(repeat)]);
    define(&mut doc, "Chips", art);
    let mut placed = instance(&mut doc, "Chips instance", "Chips", Affine::IDENTITY);
    attach_projection(&mut placed, Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.005, 0.0, 1.0]]).to_array());
    if bent {
        // The frame holds the box of the instance and its art, so both give the envelope the same bounds.
        let anchor = patch(&mut doc, "Warp bounds", Color::BLACK, Rect::new(-200.0, -200.0, 300.0, 300.0));
        placed = print_envelope(&mut doc, vec![Arc::new(anchor), Arc::new(placed)], 55.0);
    }
    insert(&mut doc, placed);
    let last = 20.0 + 14.0 * f64::from(side - 1);
    (doc, Rect::new(last, last, last + 12.0, last + 12.0))
}

/// The art of a symbol instance in perspective that print outlines for its overprinting type is on its
/// plane with the Repeat beside that type, on the page and in an envelope.
#[test]
fn simulated_character_outlines_project_the_live_objects_beside_the_type() {
    for bent in [false, true] {
        let (mut doc, flat) = projected_type_and_repeat(2, bent);
        let drawn = |doc: &Document| {
            let object = doc.layers[0].children().unwrap()[0].as_ref();
            let art = if bent { vectorcraft_render::effects::expanded_live_group(Some(doc), object) } else { object.clone() };
            named(&art, "Repeated chip").expect("the symbol art").geometric_bounds().unwrap()
        };
        let (left, right) = if bent {
            let shown = drawn(&doc);
            (shown.x0, shown.x1)
        } else {
            (flat.x0 / (1.0 + 0.005 * flat.x0), flat.x1 / (1.0 + 0.005 * flat.x1))
        };
        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        let printed = drawn(&doc);
        assert!(
            (printed.x0 - left).abs() < 0.05 && (printed.x1 - right).abs() < 0.05,
            "bent: {bent}: {printed:?} in print, {left} to {right} on the canvas"
        );
    }
}

/// A blend of symbol instances beside that type is on the plane with its steps, and so is a gradient mesh
/// beside the blend, which stays a mesh.
#[test]
fn simulated_character_outlines_project_the_instances_of_a_blend_and_a_mesh_beside_the_type() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, GradientMesh};

    let mut doc = Document::new(300.0, 100.0);
    let dot = patch(&mut doc, "Dot", Color::BLACK, Rect::new(0.0, 0.0, 10.0, 10.0));
    define(&mut doc, "Dot", dot);
    let keys = [20.0, 120.0].map(|x| Arc::new(instance(&mut doc, "Key", "Dot", Affine::translate((x, 40.0)))));
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys.into(), spec });
    let point = |u: f64, v: f64| Point::new(40.0 + 20.0 * u, 60.0 + 20.0 * v);
    let shades = |u: f64, _: f64| Color::rgb(u as f32, 0.5, 0.5);
    let mesh = Node::new(doc.alloc_id(), NodeKind::Mesh(GradientMesh::from_surface(2, 2, &point, &shades)));
    let glyph = text(&mut doc, true, &[]);
    let art = Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(blend), Arc::new(mesh)]);
    define(&mut doc, "Artwork", art);
    let mut placed = instance(&mut doc, "Projected", "Artwork", Affine::IDENTITY);
    attach_projection(&mut placed, Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.005, 0.0, 1.0]]).to_array());
    insert(&mut doc, placed);
    outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();

    let (mut dots, mut meshes) = (vec![], vec![]);
    doc.layers[0].walk(&mut |n| match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } if symbol == "Dot" => dots.push(n.projection().is_some()),
        NodeKind::Mesh(mesh) => meshes.push(mesh.bounds().unwrap().x1),
        _ => {}
    });
    assert_eq!(dots, [true; 3], "the two keys and the step");
    // The plane takes the right side to 60 / 1.3.
    assert!(matches!(meshes[..], [right] if (right - 60.0 / 1.3).abs() < 0.05), "{meshes:?}");
}

/// The copies that print makes of a Repeat to project it count toward the artwork limit.
#[test]
fn simulated_character_outlines_charge_the_live_objects_they_project() {
    let (mut doc, _) = projected_type_and_repeat(320, false);
    let before = doc.clone();
    let error = outline_simulated_characters("file.print", &mut doc, 100_000).unwrap_err();
    assert!(error.to_string().contains("print artwork limit"), "{error}");
    assert!(doc == before, "the refusal leaves the document unchanged");
}

/// A symbol instance in perspective with a 3D effect draws the solid of its flat art, so print keeps the
/// art flat, on the page and in an envelope.
#[test]
fn simulated_character_outlines_keep_the_art_of_a_projected_solid_flat() {
    use vectorcraft_render::effects::{EXTRUDE, new_effect};

    for (bent, solid) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut doc = Document::new(300.0, 100.0);
        let chip = patch(&mut doc, "Solid chip", Color::BLACK, Rect::new(20.0, 20.0, 60.0, 60.0));
        let glyph = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(chip)]);
        define(&mut doc, "Chip", art);
        let mut placed = instance(&mut doc, "Chip instance", "Chip", Affine::IDENTITY);
        attach_projection(&mut placed, Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.005, 0.0, 1.0]]).to_array());
        if solid {
            placed.appearance.effects.push(new_effect(EXTRUDE, &json!({})).unwrap());
        }
        if bent {
            placed = print_envelope(&mut doc, vec![Arc::new(placed)], 55.0);
        }
        insert(&mut doc, placed);
        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        let chip = named(&doc.layers[0], "Solid chip").expect("the symbol art").geometric_bounds().unwrap();
        // The plane takes the right side to 60 / 1.3.
        let right = if solid { 60.0 } else { 60.0 / 1.3 };
        assert!((chip.x1 - right).abs() < 0.05, "bent: {bent}, solid: {solid}: {chip:?}");
    }
}

#[test]
fn simulated_character_outlines_distort_envelope_appearance() {
    let fixture = |distort| {
        let mut doc = Document::new(300.0, 100.0);
        let mut wide = patch(&mut doc, "Wide stroke", Color::BLACK, Rect::new(10.0, 10.0, 190.0, 70.0));
        wide.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0).into();
        let mut envelope = print_envelope(&mut doc, vec![Arc::new(wide)], 55.0);
        if let NodeKind::Envelope { options, .. } = &mut envelope.kind {
            options.distort_appearance = distort;
        }
        let companion = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(envelope)]);
        define(&mut doc, "Artwork", art);
        let placed = effected_print_instance(&mut doc, Affine::IDENTITY);
        insert(&mut doc, placed);
        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        let mut live_strokes = 0;
        doc.layers[0].walk(&mut |node| {
            live_strokes +=
                node.appearance.items.iter().filter(|item| matches!(item, vectorcraft_doc::AppearanceItem::Stroke(s) if s.width == 10.0)).count();
        });
        live_strokes
    };
    assert_eq!(fixture(true), 0, "Distort Appearance bends the stroke as filled art");
    assert!(fixture(false) > 0, "without Distort Appearance the stroke stays a stroke");
}

#[test]
fn simulated_character_outlines_bend_pattern_tiles_in_envelopes() {
    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::pattern::pattern_paint;
    use vectorcraft_doc::{Effect, PatternDef};
    use vectorcraft_render::effects;

    let motifs = |root: &Node| {
        let mut out = vec![];
        root.walk(&mut |n| {
            if n.name.as_deref() == Some("Motif") {
                out.extend(n.path_data().cloned());
            }
        });
        out
    };
    for (clipping, distort) in [(false, true), (false, false), (true, true), (true, false)] {
        let mut doc = Document::new(300.0, 100.0);
        let motif = patch(&mut doc, "Motif", Color::BLACK, Rect::new(0.0, 0.0, 3.0, 3.0));
        let mut pattern = PatternDef::new("Tiles", vec![Arc::new(motif)]);
        pattern.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        doc.patterns.push(pattern);
        // 18 by 6 tiles.
        let shape = Rect::new(10.0, 10.0, 190.0, 70.0);
        let mut patterned = patch(&mut doc, "Patterned", Color::BLACK, shape);
        patterned.appearance = Appearance::basic(pattern_paint("Tiles"), Paint::None, 0.0).into();
        let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true };
        let fill = patterned.appearance.fill_mut().unwrap();
        fill.effects.push(shadow.clone());
        fill.overprint = true;
        if clipping {
            let art = patch(&mut doc, "Clipped art", Color::WHITE, Rect::new(10.0, 10.0, 20.0, 20.0));
            patterned = Node::group(doc.alloc_id(), vec![Arc::new(patterned), Arc::new(art)]);
            patterned.set_clips(true);
        }
        let mut envelope = print_envelope(&mut doc, vec![Arc::new(patterned)], 55.0);
        if let NodeKind::Envelope { options, .. } = &mut envelope.kind {
            (options.distort_appearance, options.distort_pattern_fills) = (true, distort);
        }
        let drawn = effects::expand_live_deep(Some(&doc), &envelope);
        let companion = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(envelope)]);
        define(&mut doc, "Artwork", art);
        let mut placed = effected_print_instance(&mut doc, Affine::IDENTITY);
        let offset = Effect { id: "path.offsetPath".into(), params: json!({"offset": 2}), visible: true };
        let effects = [shadow, placed.appearance.fill().unwrap().effects[0].clone()];
        placed.appearance.fill_mut().unwrap().effects.insert(0, offset.clone());
        insert(&mut doc, placed);
        let source = doc.clone();

        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        let mut pattern_fills = 0;
        let mut tiled = vec![];
        doc.layers[0].walk(&mut |n| {
            pattern_fills += n.appearance.items.iter().filter(|item| matches!(item.paint(), Paint::Pattern { .. })).count();
            if n.clips() && n.children().and_then(|c| c.get(1)).is_some_and(|c| c.name.as_deref() == Some("Motif")) {
                tiled.push(n.clone());
            }
        });
        let mut refused = source.clone();
        let result = outline_simulated_characters("file.print", &mut refused, 100);
        if !distort {
            assert_eq!(pattern_fills, 1, "without Distort Pattern Fills the fill stays a pattern (clipping: {clipping})");
            assert!(motifs(&doc.layers[0]).is_empty());
            assert!(result.is_ok(), "{result:?}");
            continue;
        }
        assert_eq!(pattern_fills, 0, "the pattern fill prints as its tiles (clipping: {clipping})");
        let tiles = motifs(&doc.layers[0]);
        assert_eq!(tiles.len(), 108);
        assert!(tiles == motifs(&drawn), "the tiles bend as the envelope bends them outside a symbol (clipping: {clipping})");
        let [tiled] = tiled.as_slice() else { panic!("one group of tiles: {tiled:?}") };
        assert_eq!(tiled.appearance.effects, effects, "the tiles take the shadow and Transform together");
        assert_eq!(tiled.blend, BlendMode::Darken, "the tiles of an overprinting fill simulate its overprint");
        let members = tiled.children().unwrap();
        assert_eq!(members[0].appearance.effects, [offset], "Offset Path reshapes only the clipping path");
        for motif in &members[1..] {
            assert!(motif.appearance.effects.is_empty() && motif.appearance.items.iter().all(|item| item.effects().is_empty()));
        }
        let mut unoffset = tiled.clone();
        Arc::make_mut(&mut unoffset.children_mut().unwrap()[0]).appearance.effects.clear();
        let evaluated = effects::evaluate_container(Some(&doc), tiled).unwrap();
        let reference = effects::evaluate_container(Some(&doc), &unoffset).unwrap();
        let evaluated_motifs = motifs(&evaluated);
        assert_eq!(evaluated_motifs.len(), tiles.len());
        assert!(evaluated_motifs == motifs(&reference), "Offset Path leaves the evaluated motifs unchanged");
        let region_width =
            |group: &Node| effects::clip_region_path(&group.children().unwrap()[0]).unwrap().path_data().unwrap().bounds().unwrap().width();
        assert!(region_width(&evaluated) > region_width(&reference), "Offset Path grows the painted region");
        assert!(result.is_err_and(|error| error.to_string().contains("print artwork limit")), "the tiles count toward the limit");
        assert!(refused == source, "a refused print leaves the artwork intact");
    }
}

#[test]
fn simulated_character_outlines_skip_contents_of_empty_glyph_clips() {
    use vectorcraft_render::effects;

    let mut doc = Document::new(300.0, 100.0);
    let chips = (0..100).map(|_| Arc::new(patch(&mut doc, "Inline chip", Color::BLACK, Rect::new(0.0, 0.0, 2.0, 2.0)))).collect();
    let art = Node::group(doc.alloc_id(), chips);
    define(&mut doc, "Chips", art);
    let blank = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 28.0), "   ", CharStyle::default()))));
    assert!(effects::clip_outline(&blank).is_some_and(|(region, _)| region.elements().is_empty()), "whitespace gives an empty glyph region");
    let mut hidden = text(&mut doc, true, &["Chips"]);
    hidden.name = Some("Clipped ink".into());
    let mut clip = Node::group(doc.alloc_id(), vec![Arc::new(blank), Arc::new(hidden)]);
    clip.set_clips(true);
    let glyph = text(&mut doc, true, &[]);
    let art = Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(clip)]);
    define(&mut doc, "Artwork", art);
    let placed = instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY);
    insert(&mut doc, placed);

    outline_simulated_characters("file.print", &mut doc, 60).unwrap();
    assert!(named(&doc.layers[0], "Clipped ink").is_none(), "nothing shows through an empty glyph clip");
}

#[test]
fn simulated_character_outlines_skip_contents_of_empty_glyph_clips_in_envelopes() {
    let mut doc = Document::new(300.0, 100.0);
    let chips = (0..100).map(|_| Arc::new(patch(&mut doc, "Inline chip", Color::BLACK, Rect::new(0.0, 0.0, 2.0, 2.0)))).collect();
    let art = Node::group(doc.alloc_id(), chips);
    define(&mut doc, "Chips", art);
    let blank = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 28.0), "   ", CharStyle::default()))));
    let hidden = text(&mut doc, true, &["Chips", "Chips", "Chips"]);
    let mut clip = Node::group(doc.alloc_id(), vec![Arc::new(blank), Arc::new(hidden)]);
    clip.set_clips(true);
    let frame = patch(&mut doc, "Frame", Color::BLACK, Rect::new(10.0, 10.0, 190.0, 70.0));
    let envelope = print_envelope(&mut doc, vec![Arc::new(frame), Arc::new(clip)], 55.0);
    let companion = text(&mut doc, true, &[]);
    let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(envelope)]);
    define(&mut doc, "Artwork", art);
    let placed = effected_print_instance(&mut doc, Affine::IDENTITY);
    insert(&mut doc, placed);

    // The 300 inline chips behind the blank clip would take more than this allows.
    let result = outline_simulated_characters("file.print", &mut doc, 250);
    assert!(result.is_ok(), "{result:?}");
    assert!(named(&doc.layers[0], "Inline chip").is_none(), "nothing shows through an empty glyph clip");
}

#[test]
fn simulated_character_outlines_charge_glyph_clip_wrappers() {
    use std::cell::Cell;

    use vectorcraft_render::effects;

    let mut doc = Document::new(300.0, 100.0);
    let magenta = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
    let group = stroked_type_clip(&mut doc, &magenta);
    let reserved = Cell::new(0);
    let separated = effects::try_separate_type_clip_reserving(
        &group,
        |nodes| {
            reserved.set(reserved.get() + nodes);
            Ok::<_, ()>(())
        },
        |_| Ok(()),
    )
    .unwrap()
    .unwrap();
    let [inner, stroke] = separated.children().unwrap().as_slice() else { panic!("expected the glyph clip and the stroke") };
    assert!(inner.clips() && !stroke.clips());
    // The glyph clip path and the inner clip group are new; the clipped art and the stroke's
    // source type are not.
    assert_eq!(reserved.get(), 2, "the split charges the nodes it makes");

    let refused = effects::try_separate_type_clip_reserving(&group, |_| Err(()), |_| Ok(()));
    assert!(refused.is_err(), "a refused charge stops the split");
}

#[test]
fn simulated_character_outlines_keep_the_stroke_of_empty_glyph_clips() {
    use vectorcraft_render::effects;

    let mut doc = Document::new(300.0, 100.0);
    let magenta = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
    let mut group = stroked_type_clip(&mut doc, &magenta);
    let Some(NodeKind::Text(t)) = group.children_mut().and_then(|c| c.first_mut()).map(|c| &mut Arc::make_mut(c).kind) else {
        panic!("expected clipping text")
    };
    for run in &mut t.runs {
        run.text = "   ".into();
    }
    let mut visited = Vec::new();
    let separated = effects::try_separate_type_clip_reserving(
        &group,
        |_| Ok::<_, ()>(()),
        |piece| {
            visited.push(piece.name.clone());
            Ok(())
        },
    )
    .unwrap()
    .unwrap();
    assert!(named(&separated, "Clipped art").is_none(), "nothing shows through an empty glyph clip");
    assert_eq!(visited.len(), 1, "only the stroke is visited");
    assert_eq!(separated.children().map(Vec::len), Some(1), "the stroke stays outside the clip");
}

#[test]
fn simulated_character_outlines_keep_unpainted_text_blends_live() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    let fixture = |paint: Option<Paint>| {
        let mut doc = Document::new(300.0, 100.0);
        let key = |doc: &mut Document, fill: Paint| {
            let mut members: Vec<_> =
                (0..50).map(|i| Arc::new(patch(doc, "Rect", Color::BLACK, Rect::new(f64::from(i), 0.0, f64::from(i) + 1.0, 1.0)))).collect();
            let style = CharStyle { size: 24.0, fill, overprint_fill: true, ..Default::default() };
            members.push(Arc::new(Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 28.0), "H", style))))));
            Arc::new(Node::group(doc.alloc_id(), members))
        };
        let keys = vec![key(&mut doc, Paint::None), key(&mut doc, paint.clone().unwrap_or(Paint::None))];
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(400), ..Default::default() });
        let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys, spec });
        insert(&mut doc, blend);
        doc
    };

    let mut unpainted = fixture(None);
    let before = unpainted.clone();
    outline_simulated_characters("file.print", &mut unpainted, 1_000).unwrap();
    assert!(unpainted == before, "steps whose flagged characters take no paint stay live");

    let mut painted = fixture(Some(Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0))));
    let error = outline_simulated_characters("file.print", &mut painted, 1_000).unwrap_err();
    assert!(error.to_string().contains("print artwork limit"), "interpolated paint can still ink a flagged step: {error}");
}

#[test]
fn simulated_character_outlines_keep_text_blend_effects() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Effect};

    let mut doc = Document::new(200.0, 100.0);
    let keys = [(20.0, Color::BLACK), (120.0, Color::cmyk(0.0, 0.0, 1.0, 0.0))]
        .into_iter()
        .map(|(x, color)| {
            let style = CharStyle { size: 24.0, fill: Paint::solid(color), overprint_fill: true, ..Default::default() };
            Arc::new(Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(x, 65.0), "H", style)))))
        })
        .collect();
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
    let mut blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys, spec });
    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"blur": 2, "x": 2, "y": 2}), visible: true };
    blend.appearance.effects.push(shadow.clone());
    insert(&mut doc, blend);

    outline_simulated_characters("file.print", &mut doc, 1_000).unwrap();
    let prepared = &doc.layers[0].children().unwrap()[0];
    assert!(matches!(prepared.kind, NodeKind::Group { .. }), "the text blend is evaluated");
    assert_eq!(prepared.appearance.effects, [shadow], "the evaluated steps keep the Blend's object effects");
}

#[test]
fn simulated_character_outlines_report_sliced_blend_depth_exhaustion() {
    use vectorcraft_doc::depth::{MAX_DRAWN_DEPTH, with_deep_stack};
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    with_deep_stack(|| {
        let mut doc = Document::new(300.0, 100.0);
        doc.setup.discard_white_overprint = true;
        // The white key's overprint is discarded and the yellow key does not overprint, but a step
        // can take the white key's flag with a paint mixed from both.
        let keys = [(10.0, Color::WHITE, true), (60.0, Color::cmyk(0.0, 0.0, 1.0, 0.0), false)]
            .into_iter()
            .map(|(x, color, overprint_fill)| {
                let style = CharStyle { size: 24.0, fill: Paint::solid(color), overprint_fill, ..Default::default() };
                Arc::new(Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(x, 28.0), "H", style)))))
            })
            .collect();
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
        let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys, spec });
        define(&mut doc, "Blend", blend);
        let sliced = instance(&mut doc, "Sliced", "Blend", Affine::scale_non_uniform(2.0, 1.5));
        // The Blend's steps fit unsliced. Slicing adds two levels, so the Blend itself reaches the limit.
        let art = nested_instances(&mut doc, sliced, MAX_DRAWN_DEPTH - 4);
        insert(&mut doc, art);
        let mut unsliced = doc.clone();
        outline_simulated_characters("file.print", &mut unsliced, 100_000).unwrap();
        let mut live = false;
        unsliced.layers[0].walk(&mut |node| live |= matches!(node.kind, NodeKind::Text(_) | NodeKind::Blend { .. }));
        assert!(!live, "the unsliced steps are outlined");

        doc.set_symbol_nine_slice("Blend", Some(vectorcraft_doc::SymbolNineSlice::default()));
        let before = doc.clone();
        let error = outline_simulated_characters("file.print", &mut doc, 100_000).unwrap_err();
        assert!(error.to_string().contains("print artwork limit"), "{error}");
        assert!(doc == before, "the refusal leaves all character flags intact");
    });
}
