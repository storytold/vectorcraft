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

include!("support/printadvanced.rs");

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

/// In the document that PostScript separations flatten, the group for a placed document inside a placed
/// file has its Pathfinder effect only with a 3D effect, whose faces it combines.
#[test]
fn separations_combine_the_3d_faces_of_a_document_in_a_placed_file() {
    use crate::cmd::printadvanced::{PreparedNotes, separation_source};
    use crate::tests_links::{Folder, place, save, session};

    const EXTRUDE: &str = "threeD.extrude";
    const ADD: &str = "pathfinder.add";
    let dir = Folder::new("placed-separation-faces");
    let inner = dir.file("inner.vectorcraft");
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 80, "height": 60})).unwrap();
    save(&mut s, &inner);
    let cases: [(&[&str], &[&str]); _] = [(&[EXTRUDE, ADD], &[EXTRUDE, ADD]), (&[ADD], &[])];
    for (i, (effects, kept)) in cases.into_iter().enumerate() {
        let mut s = session();
        let id = place(&mut s, &inner);
        s.edit("test", |d, _| {
            let effect = |id: &&str| vectorcraft_doc::Effect { id: (*id).into(), params: json!({}), visible: true };
            d.node_mut(id).unwrap().appearance.effects = effects.iter().map(effect).collect();
            Ok(())
        })
        .unwrap();
        let outer = dir.file(&format!("outer-{i}.vectorcraft"));
        save(&mut s, &outer);
        let mut s = session();
        place(&mut s, &outer);
        let set = settings(json!({"output": {"mode": "separations"}}));
        let source = separation_source(doc(&s), &set, &crate::cmd::flatten::FlattenOptions::default(), &mut PreparedNotes::default()).unwrap();
        assert!(!source.has_placed(), "{effects:?}");
        let mut found: Vec<Vec<String>> = vec![];
        source.walk(|n| {
            if !n.appearance.effects.is_empty() {
                found.push(n.appearance.effects.iter().map(|e| e.id.clone()).collect());
            }
        });
        let want: Vec<&[&str]> = if kept.is_empty() { vec![] } else { vec![kept] };
        assert_eq!(found, want, "{effects:?}");
    }
}

/// With a preset that doesn't preserve overprints, the art that stands in for a tile of images overprints nothing in the
/// document that separations flatten, also where nothing else overprints.
#[test]
fn separations_clear_the_overprint_of_the_art_that_stands_in_for_a_tile() {
    use vectorcraft_doc::overprint::any_overprints;
    use vectorcraft_doc::{NodeId, PatternDef};

    use crate::cmd::flatten::FlattenOptions;
    use crate::cmd::printadvanced::{PreparedNotes, separation_source};

    let (s, [plain, overprinting, _]) = session();
    let art = |id| Arc::new(doc(&s).node(NodeId(id)).unwrap().clone());
    let mut tile = PatternDef::new("Tile", vec![art(plain)]);
    tile.stand_in_art = Some(art(overprinting));
    assert!(!any_overprints(&tile.art[0]) && tile.stand_in_art.as_deref().is_some_and(any_overprints));

    let mut blank = Session::new();
    blank.execute("file.new", &json!({"width": 200, "height": 100, "colorMode": "cmyk"})).unwrap();
    let mut d = doc(&blank).clone();
    d.patterns.push(tile);
    let paint = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
    let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), Appearance::basic(paint, Paint::None, 0.0));
    d.insert(d.default_layer(), usize::MAX, square).unwrap();

    let set = settings(json!({"output": {"mode": "separations"}}));
    let source = |preserve_overprints| {
        let preset = FlattenOptions { preserve_overprints, ..FlattenOptions::default() };
        separation_source(&d, &set, &preset, &mut PreparedNotes::default())
    };
    assert!(source(true).is_none(), "the preset keeps the overprint");
    let cleared = source(false).expect("the art that stands in overprints");
    let tile = cleared.pattern("Tile").unwrap();
    assert!(tile.stand_in_art.as_deref().is_some_and(|art| !any_overprints(art)));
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

fn define(doc: &mut Document, name: &str, art: Node) {
    doc.symbols.push(Symbol { name: name.to_string(), art: Arc::new(art), dynamic: false });
}

fn insert(doc: &mut Document, node: Node) {
    doc.insert(doc.default_layer(), usize::MAX, node).unwrap();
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

/// The group of a type blend's steps keeps Knockout Group On where the blend's 3D effect builds
/// nothing, as a key holds an image, and has it Off where the effect builds solids.
#[test]
fn simulated_character_outlines_keep_the_knockout_of_a_blend_without_solids() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, ImageObject, Knockout};

    for (with_picture, want) in [(true, Knockout::On), (false, Knockout::Off)] {
        let mut doc = Document::new(200.0, 100.0);
        let mut keys = [20.0, 60.0].map(|x| {
            let style = CharStyle { size: 48.0, overprint_fill: true, ..Default::default() };
            let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(x, 65.0), "H", style))));
            Node { opacity: 0.5, ..Node::group(doc.alloc_id(), vec![Arc::new(text)]) }
        });
        if with_picture {
            let picture =
                ImageObject { key: "k".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
            let picture = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(picture)));
            keys[1].children_mut().unwrap().push(Arc::new(picture));
        }
        let children = keys.into_iter().map(Arc::new).collect();
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        let mut blend = Node::new(doc.alloc_id(), NodeKind::Blend { children, spec });
        blend.knockout = Knockout::On;
        blend.appearance.effects = vec![vectorcraft_render::effects::new_effect("threeD.extrude", &json!({})).unwrap()];
        insert(&mut doc, blend);
        outline_simulated_characters("file.print", &mut doc, 1000).unwrap();
        let prepared = &doc.layers[0].children().unwrap()[0];
        assert!(matches!(prepared.kind, NodeKind::Group { .. }), "the blend is evaluated");
        assert_eq!(prepared.knockout, want, "with an image: {with_picture}");
    }
}

/// Discard White Overprint leaves no ink in the steps between two white keys, so the blend stays live
/// and takes nothing of the artwork limit. A yellow key gives the steps ink.
#[test]
fn simulated_character_outlines_leave_a_blend_of_discarded_white_live() {
    let white = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0));
    let yellow = Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0));
    for stroked in [false, true] {
        for (last, discard, live) in [(&white, true, true), (&white, false, false), (&yellow, true, false)] {
            let mut doc = Document::new(200.0, 100.0);
            doc.setup.discard_white_overprint = discard;
            let keys = [&white, last].map(|paint| {
                let mut key = text(&mut doc, false, &[]);
                let NodeKind::Text(t) = &mut key.kind else { panic!("expected text") };
                let style = &mut t.runs[0].style;
                (style.fill, style.stroke) = if stroked { (Paint::None, paint.clone()) } else { (paint.clone(), Paint::None) };
                (style.stroke_width, style.overprint_fill, style.overprint_stroke) = (2.0, !stroked, stroked);
                Arc::new(key)
            });
            let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(2), ..Default::default() };
            let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec: Box::new(spec) });
            insert(&mut doc, blend);
            let original = doc.clone();
            let kept = outline_simulated_characters("file.print", &mut doc, 1000).map(|()| doc == original).unwrap();
            assert_eq!(kept, live, "stroked={stroked} discard={discard} last={last:?}");
        }
    }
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

/// Print separates clipping type into its region and its paint, so the members after it are one place further on
/// when an instance in perspective adds the effect of its fill to them. The drawing levels of the 9-slice cells
/// still count for the sliced type only, and not for the group before it, whose type is past the drawing depth.
#[test]
fn simulated_character_outlines_count_slice_depth_for_the_sliced_member_on_a_plane() {
    use vectorcraft_doc::depth::{MAX_DRAWN_DEPTH, with_deep_stack};

    with_deep_stack(|| {
        let mut doc = Document::new(300.0, 100.0);
        let across = Affine::translate((100.0, 160.0)) * Affine::scale(5.0);
        let mut mask = text(&mut doc, true, &[]);
        mask.transform(across, true);
        let deep = text(&mut doc, true, &[]);
        let mut beside = Node::group(doc.alloc_id(), vec![Arc::new(deep)]);
        beside.name = Some("Beside".into());
        let mut crossing = text(&mut doc, false, &[]);
        crossing.name = Some("Across guides".into());
        crossing.transform(across, true);
        let mut clip = Node::group(doc.alloc_id(), vec![Arc::new(mask), Arc::new(beside), Arc::new(crossing)]);
        clip.set_clips(true);
        define(&mut doc, "Mixed", clip);
        doc.set_symbol_nine_slice("Mixed", Some(vectorcraft_doc::SymbolNineSlice::default()));
        let mut sliced = instance(&mut doc, "Sliced", "Mixed", Affine::scale_non_uniform(2.0, 1.5));
        sliced.appearance = Appearance::basic(Paint::None, Paint::None, 1.0).into();
        let shadow = vectorcraft_render::effects::new_effect("stylize.dropShadow", &json!({})).unwrap();
        sliced.appearance.fill_mut().unwrap().effects.push(shadow);
        attach_projection(&mut sliced, Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]]).to_array());
        // The members of the clip group are at the last drawing level.
        let art = nested_instances(&mut doc, sliced, MAX_DRAWN_DEPTH - 4);
        insert(&mut doc, art);

        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        assert!(named(&doc.layers[0], "Beside").is_some());
        let mut sliced = false;
        doc.layers[0].walk(&mut |node| {
            sliced |= node.name.as_deref() == Some("Across guides") && node.children().is_some_and(|cells| cells.iter().any(|cell| cell.clips()));
        });
        assert!(sliced, "the group around the cells keeps the name of the type");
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
        doc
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
        // Print bakes the art of inline graphics before it outlines the characters.
        let set = settings(json!({"advanced": {"overprints": "simulate"}}));
        let mut baked = vectorcraft_pdf::printed_document(&small, &set).into_owned();
        let mut combined = small.clone();
        let carrier = combined.layers[0].children().unwrap()[0].clone();
        let copy = combined.reid(&carrier);
        insert(&mut combined, copy);
        let result = outline_simulated_characters("file.print", &mut combined, 20);
        assert!(result.is_err_and(|error| error.to_string().contains("print artwork limit")), "both placements share the budget");

        outline_simulated_characters("file.print", &mut small, 20).unwrap();
        let mut lefts = vec![];
        small.layers[0].walk(&mut |node| {
            if node.name.as_deref() == Some("Chip") {
                assert_eq!(node.appearance.fill().unwrap().effects[0].id, "distort.transform");
                lefts.push(node.geometric_bounds().unwrap().x0);
            }
        });
        assert_eq!(lefts.len(), 4);

        outline_simulated_characters("file.print", &mut baked, 100).unwrap();
        let mut moved = vec![];
        baked.layers[0].walk(&mut |node| {
            if node.name.as_deref() == Some("Chip") {
                // The chip's outline without paint stays in its place beside the fill.
                node.walk(&mut |part| {
                    if part.appearance.fill().is_some_and(|fill| !fill.paint.is_none()) {
                        moved.push(part.geometric_bounds().unwrap().x0);
                    }
                });
            }
        });
        assert_eq!(moved.len(), 4, "inline: {inline}");
        for (moved, left) in moved.iter().zip(&lefts) {
            assert!((moved - left - 3.0).abs() < 1e-6, "inline: {inline}: a baked chip is at {moved}, from {left}");
        }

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
        let region = |group: &Node| effects::clip_outline(group.clipping_path().unwrap()).unwrap().0;
        define(&mut doc, "Artwork", envelope);
        let mut placed = instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY);
        placed.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
        placed.appearance.fill_mut().unwrap().effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 3}), visible: true });
        insert(&mut doc, placed);

        outline_simulated_characters("file.print", &mut doc, 100).unwrap();
        let clip = named(&doc.layers[0], "Warped clip").unwrap();
        assert!(clip.clips());
        assert!(named(clip.clipping_path().unwrap(), "Inline chip").is_none(), "the clipping path must exclude the inline placement");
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

/// The inline graphics of type in a blend with Offset Path draw as deep as those of the same type in a
/// plain group, and no deeper. So do those of type in the pieces of a clipping path that paint.
#[test]
fn simulated_character_outlines_respect_inline_depth_in_a_blend_with_effects() {
    use vectorcraft_doc::depth::{MAX_DRAWN_DEPTH, with_deep_stack};
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Effect};

    fn clipped_by_pieces(doc: &mut Document) -> Node {
        let letters = text(doc, false, &["Chip"]);
        let mut pieces = Node::group(doc.alloc_id(), vec![Arc::new(letters)]);
        pieces.extras_mut().clip_pieces = true;
        let art = patch(doc, "Clipped", Color::WHITE, Rect::new(0.0, 0.0, 60.0, 40.0));
        Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(pieces), Arc::new(art)], clip: true })
    }
    let draws_chip = |parents: usize, blended: bool, clips: bool| {
        let mut doc = Document::new(300.0, 100.0);
        let chip = patch(&mut doc, "Blend chip", Color::BLACK, Rect::new(0.0, 0.0, 12.0, 12.0));
        define(&mut doc, "Chip", chip);
        let mut key = || if clips { clipped_by_pieces(&mut doc) } else { text(&mut doc, false, &["Chip"]) };
        let keys = vec![Arc::new(key()), Arc::new(key())];
        let mut member = if blended {
            let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
            Node::new(doc.alloc_id(), NodeKind::Blend { children: keys, spec })
        } else {
            Node::group(doc.alloc_id(), keys)
        };
        if blended {
            member.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 2}), visible: true });
        }
        let companion = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(member)]);
        define(&mut doc, "Artwork", art);
        let placed = effected_print_instance(&mut doc, Affine::IDENTITY);
        let art = nested_instances(&mut doc, placed, parents);
        insert(&mut doc, art);
        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        named(&doc.layers[0], "Blend chip").is_some()
    };
    with_deep_stack(|| {
        for clips in [false, true] {
            let mut seen = [false; 2];
            for parents in MAX_DRAWN_DEPTH - 12..MAX_DRAWN_DEPTH - 2 {
                let drawn = draws_chip(parents, false, clips);
                assert_eq!(draws_chip(parents, true, clips), drawn, "{parents} instances around, in a clipping path: {clips}");
                seen[usize::from(drawn)] = true;
            }
            assert_eq!(seen, [true; 2], "the depths reach both sides of the limit, in a clipping path: {clips}");
        }
    });
}

#[test]
fn simulated_character_outlines_limit_inline_depth_through_live_art() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Effect, RepeatSpec};

    for (blend_name, blend_key, carrier_name, carrier_child) in [("S1", "S2", "S2", "S3"), ("S2", "S3", "S1", "S2")] {
        let mut doc = Document::new(300.0, 100.0);
        let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
        let fifth = patch(&mut doc, "Fifth", Color::BLACK, rect);
        define(&mut doc, "S5", fifth);
        let fourth = patch(&mut doc, "Fourth", Color::BLACK, rect);
        let carrier = text(&mut doc, false, &["S5"]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(fourth), Arc::new(carrier)]);
        define(&mut doc, "S4", art);
        for (name, child) in [("S3", "S4"), (carrier_name, carrier_child)] {
            let art = text(&mut doc, false, &[child]);
            define(&mut doc, name, art);
        }
        let children = vec![Arc::new(text(&mut doc, false, &[blend_key])), Arc::new(text(&mut doc, false, &[blend_key]))];
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children, spec });
        define(&mut doc, blend_name, blend);

        let carrier = Arc::new(text(&mut doc, true, &["S1"]));
        let mut repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![carrier], 2.0, 2.0)));
        repeat.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 1}), visible: true });
        define(&mut doc, "Artwork", repeat);
        let placed = effected_print_instance(&mut doc, Affine::IDENTITY);
        insert(&mut doc, placed);

        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        assert!(named(&doc.layers[0], "Fourth").is_some(), "the fourth inline draws with the blend in {blend_name}");
        assert!(named(&doc.layers[0], "Fifth").is_none(), "the fifth inline is outside the limit with the blend in {blend_name}");
    }
}

#[test]
fn simulated_character_outlines_offset_instances_in_an_inline_blend() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Effect, RepeatSpec};

    let color = Color::cmyk(0.0, 1.0, 0.0, 0.0);
    let printed_width = |offset| {
        let mut doc = Document::new(300.0, 100.0);
        let chip = patch(&mut doc, "Chip", color, Rect::new(0.0, 0.0, 12.0, 12.0));
        define(&mut doc, "Chip", chip);
        let children = [0.0, 20.0].map(|x| Arc::new(instance(&mut doc, "Key", "Chip", Affine::translate((x, 0.0))))).into();
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children, spec });
        define(&mut doc, "Blend", blend);

        let carrier = Arc::new(text(&mut doc, true, &["Blend"]));
        let mut repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![carrier], 2.0, 2.0)));
        repeat.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": offset}), visible: true });
        define(&mut doc, "Artwork", repeat);
        let placed = effected_print_instance(&mut doc, Affine::IDENTITY);
        insert(&mut doc, placed);

        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        let mut width = 0.0_f64;
        doc.layers[0].walk(&mut |node| {
            if node.appearance.fill().is_some_and(|fill| fill.paint == Paint::solid(color))
                && let Some(bounds) = node.path_data().and_then(|path| path.bounds())
            {
                width = width.max(bounds.width());
            }
        });
        width
    };
    let narrow = printed_width(1);
    let wide = printed_width(3);
    assert!(narrow > 0.0 && wide > narrow + 2.0, "a larger offset widens the printed chips: {narrow}, {wide}");
}

/// A symbol instance in perspective in an inline graphic of type in a Repeat with Offset Path prints on
/// its plane.
#[test]
fn simulated_character_outlines_project_inline_instances_in_live_art_with_effects() {
    use vectorcraft_doc::{Effect, RepeatSpec};

    let color = Color::cmyk(0.0, 1.0, 0.0, 0.0);
    let printed_width = |projected: bool| {
        let mut doc = Document::new(300.0, 100.0);
        let chip = patch(&mut doc, "Chip", color, Rect::new(0.0, 0.0, 40.0, 12.0));
        define(&mut doc, "Chip", chip);
        let mut key = instance(&mut doc, "Key", "Chip", Affine::IDENTITY);
        if projected {
            // The plane takes the right side of the chip to 40 / 1.4.
            attach_projection(&mut key, Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.01, 0.0, 1.0]]).to_array());
        }
        let graphic = Node::group(doc.alloc_id(), vec![Arc::new(key)]);
        define(&mut doc, "Graphic", graphic);

        let carrier = Arc::new(text(&mut doc, true, &["Graphic"]));
        let mut repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![carrier], 2.0, 2.0)));
        repeat.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 1}), visible: true });
        define(&mut doc, "Artwork", repeat);
        let placed = effected_print_instance(&mut doc, Affine::IDENTITY);
        insert(&mut doc, placed);

        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        let mut width = 0.0_f64;
        doc.layers[0].walk(&mut |node| {
            if node.appearance.fill().is_some_and(|fill| fill.paint == Paint::solid(color))
                && let Some(bounds) = node.path_data().and_then(|path| path.bounds())
            {
                width = width.max(bounds.width());
            }
        });
        width
    };
    let (flat, projected) = (printed_width(false), printed_width(true));
    assert!(projected > 0.0 && projected < 0.85 * flat, "the plane narrows the chip: {projected}, from {flat}");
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

/// The box of the paths that `n` paints, where the geometry effects on it and on its fills and strokes
/// put them.
fn moved_box(doc: &Document, n: &Node) -> Rect {
    fn painted(doc: &Document, n: &Node) -> Option<Rect> {
        use vectorcraft_render::effects;
        if let NodeKind::Group { children, .. } = &n.kind {
            let drawn = effects::evaluate_container(Some(doc), n);
            let members = drawn.as_ref().and_then(Node::children).unwrap_or(children);
            return members.iter().filter_map(|c| painted(doc, c)).reduce(|a, b| a.union(b));
        }
        let paints = n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none());
        let moved = effects::bake_appearance(Some(doc), n);
        moved.as_ref().unwrap_or(n).geometric_bounds().filter(|_| paints)
    }
    painted(doc, n).expect("painted paths")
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
        // The letters' fill paints the whole region where it is: it takes no effects of the instance's fill.
        // The art that the letters clip does, which moves it 3 pt to the right.
        let [_, fill, art] = members(&doc.layers[0]);
        let fill = moved_box(&doc, &fill);
        assert!(near(fill.x0, printed.x0) && near(fill.x1, printed.x1), "{width} pt: the fill {fill:?} covers {printed:?}");
        assert!(near(fill.y0, printed.y0) && near(fill.y1, printed.y1), "{width} pt: the fill {fill:?} covers {printed:?}");
        let (still, moved) = (art.geometric_bounds().unwrap(), moved_box(&doc, &art));
        assert!(near(moved.x0, still.x0 + 3.0) && near(moved.x1, still.x1 + 3.0), "{width} pt: the art moves from {still:?} to {moved:?}");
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

        // What the chip paints, with the effects on its fill. The last chip of the Repeat is the one on
        // its far side.
        let chip = |art: &Node| {
            let chip = named(art, "Envelope chip").expect("the symbol art");
            moved_box(&doc, chip)
        };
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

/// The Offset Path of a group beside that type runs before the plane: the 40 pt chip grows to 60 pt first,
/// also in a group with a stroke of its own, and when the instance has an effect on its fill, which the chip
/// takes, or on its stroke, which the stroke of the group takes.
#[test]
fn simulated_character_outlines_run_the_effect_of_a_group_beside_the_type_before_the_plane() {
    use vectorcraft_render::effects::new_effect;

    // The move is down the page, where the plane leaves the sides of the chip.
    let moved = || new_effect("distort.transform", &json!({"moveV": 5})).unwrap();
    for (effect_on, group_stroke) in [("nothing", false), ("fill", false), ("stroke", false), ("fill", true), ("stroke", true)] {
        let mut doc = Document::new(300.0, 100.0);
        let chip = patch(&mut doc, "Grown chip", Color::BLACK, Rect::new(20.0, 20.0, 60.0, 60.0));
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(chip)]);
        if group_stroke {
            group.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0).into();
        }
        group.appearance.effects.push(new_effect("path.offsetPath", &json!({"offset": 10})).unwrap());
        let glyph = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(group)]);
        define(&mut doc, "Grown", art);
        let mut placed = instance(&mut doc, "Projected", "Grown", Affine::IDENTITY);
        if effect_on == "stroke" {
            placed.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0).into();
            placed.appearance.stroke_mut().unwrap().effects.push(moved());
        } else if effect_on == "fill" {
            placed.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
            placed.appearance.fill_mut().unwrap().effects.push(moved());
        }
        attach_projection(&mut placed, Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.005, 0.0, 1.0]]).to_array());
        insert(&mut doc, placed);
        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();

        let mut offsets = 0;
        doc.layers[0].walk(&mut |n| offsets += usize::from(n.appearance.effects.iter().any(|e| e.id == "path.offsetPath")));
        let what = format!("instance effect on: {effect_on}, group stroke: {group_stroke}");
        assert_eq!(offsets, 0, "{what}");
        let chip = named(&doc.layers[0], "Grown chip").expect("the symbol art").geometric_bounds().unwrap();
        let (left, right) = (10.0 / 1.05, 70.0 / 1.35);
        assert!((chip.x0 - left).abs() < 0.05 && (chip.x1 - right).abs() < 0.05, "{what}: {chip:?}, expected {left} to {right}");
    }
}

/// Beside that type, a group's stroke of no weight keeps the shape that the group's Offset Path gives it and
/// takes the Rasterize on white of the instance in perspective, or of an instance in perspective around it.
#[test]
fn simulated_character_outlines_keep_a_group_stroke_of_no_weight_that_the_instances_rasterize_draws() {
    let plane = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.005, 0.0, 1.0]]).to_array();
    // Two of these planes in a row make one with twice the perspective.
    for (what, nested, perspective) in [("one instance", false, 0.005), ("an instance in another one", true, 0.01)] {
        let mut doc = Document::new(300.0, 100.0);
        let chip = patch(&mut doc, "Grown chip", Color::BLACK, Rect::new(20.0, 20.0, 60.0, 60.0));
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(chip)]);
        group.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0).into();
        group.appearance.effects.push(vectorcraft_render::effects::new_effect("path.offsetPath", &json!({"offset": 10})).unwrap());
        let glyph = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(group)]);
        define(&mut doc, "Grown", art);
        let mut shown = "Grown";
        if nested {
            let mut inner = instance(&mut doc, "Inner", "Grown", Affine::IDENTITY);
            attach_projection(&mut inner, plane);
            let art = Node::group(doc.alloc_id(), vec![Arc::new(inner)]);
            define(&mut doc, "Outer", art);
            shown = "Outer";
        }
        let mut placed = instance(&mut doc, "Projected", shown, Affine::IDENTITY);
        placed.appearance = Appearance::basic(Paint::None, Paint::None, 1.0).into();
        let white = vectorcraft_doc::Effect { id: "rasterize".into(), params: json!({"background": "white"}), visible: true };
        placed.appearance.stroke_mut().unwrap().effects.push(white);
        attach_projection(&mut placed, plane);
        insert(&mut doc, placed);
        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();

        let mut strokes = vec![];
        doc.layers[0].walk(&mut |n| {
            let rasterized = n.appearance.items.iter().any(|i| !i.is_fill() && i.effects().iter().any(|e| e.id == "rasterize"));
            if rasterized && n.path_data().is_some() {
                strokes.extend(n.geometric_bounds());
            }
        });
        let [left, right] = [10.0, 70.0].map(|x| x / (1.0 + perspective * x));
        assert!(matches!(strokes[..], [s] if (s.x0 - left).abs() < 0.05 && (s.x1 - right).abs() < 0.05), "{what}: {strokes:?}");
    }
}

/// The shadow on the fill and stroke of an instance in perspective, beside that type: a type blend is outlined
/// with it, and the art in a type clip takes it, but not the stroke of the clipping type. In a symbol that shows
/// itself, only the first of the nested instances passes it on.
#[test]
fn simulated_character_outlines_add_the_effects_of_an_instance_on_a_plane_as_the_canvas_does() {
    // The symbol that shows itself is placed down to the drawing depth.
    vectorcraft_doc::depth::with_deep_stack(check_the_effects_of_an_instance_on_a_plane);
}

/// The stroke of a path that an envelope bends, in an instance in perspective inside another one, takes the glow
/// on the stroke of the outer instance and not the shadow on its fill.
#[test]
fn simulated_character_outlines_add_the_effects_of_an_instance_to_the_bent_strokes_of_one_on_another_plane() {
    use vectorcraft_render::effects::new_effect;

    let plane = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]]).to_array();
    let magenta = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
    let mut doc = Document::new(300.0, 100.0);
    let mut line = patch(&mut doc, "Line", Color::BLACK, Rect::new(20.0, 20.0, 60.0, 60.0));
    line.appearance = Appearance::basic(Paint::None, magenta.clone(), 4.0).into();
    let bent = print_envelope(&mut doc, vec![Arc::new(line)], 30.0);
    let glyph = text(&mut doc, true, &[]);
    let art = Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(bent)]);
    define(&mut doc, "Bent", art);
    let mut inner = instance(&mut doc, "Inner", "Bent", Affine::IDENTITY);
    attach_projection(&mut inner, plane);
    let art = Node::group(doc.alloc_id(), vec![Arc::new(inner)]);
    define(&mut doc, "Artwork", art);
    let mut placed = instance(&mut doc, "Projected", "Artwork", Affine::IDENTITY);
    placed.appearance = Appearance::basic(Paint::None, Paint::None, 1.0).into();
    placed.appearance.fill_mut().unwrap().effects.push(new_effect("stylize.dropShadow", &json!({})).unwrap());
    placed.appearance.stroke_mut().unwrap().effects.push(new_effect("stylize.outerGlow", &json!({})).unwrap());
    attach_projection(&mut placed, plane);
    insert(&mut doc, placed);
    outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();

    let mut taken = vec![];
    doc.layers[0].walk(&mut |n| {
        for i in n.appearance.items.iter().filter(|i| i.paint() == &magenta) {
            taken.push(i.effects().iter().map(|e| e.id.clone()).collect::<Vec<_>>());
        }
    });
    assert_eq!(taken, [["stylize.outerGlow"]]);
}

/// The Offset Path of an instance runs before the plane of the instance around it takes the art. The filled
/// path that its envelope makes of a stroke first takes the glow on the stroke of the outer instance and not
/// the shadow on its fill, also when the inner instance is in perspective.
#[test]
fn simulated_character_outlines_add_the_effects_of_an_instance_to_the_bent_strokes_of_one_with_an_effect() {
    use vectorcraft_render::effects::new_effect;

    let magenta = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
    for projected in [false, true] {
        let mut doc = Document::new(300.0, 100.0);
        let mut line = patch(&mut doc, "Line", Color::BLACK, Rect::new(20.0, 20.0, 60.0, 60.0));
        line.appearance = Appearance::basic(Paint::None, magenta.clone(), 4.0).into();
        let bent = print_envelope(&mut doc, vec![Arc::new(line)], 30.0);
        define(&mut doc, "Bent", bent);
        let mut inner = instance(&mut doc, "Inner", "Bent", Affine::IDENTITY);
        inner.appearance.effects.push(new_effect("path.offsetPath", &json!({"offset": 1})).unwrap());
        if projected {
            attach_projection(&mut inner, PRINT_PLANE.to_array());
        }
        let glyph = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(inner)]);
        define(&mut doc, "Artwork", art);
        let mut placed = instance(&mut doc, "Projected", "Artwork", Affine::IDENTITY);
        placed.appearance = Appearance::basic(Paint::None, Paint::None, 1.0).into();
        placed.appearance.fill_mut().unwrap().effects.push(new_effect("stylize.dropShadow", &json!({})).unwrap());
        placed.appearance.stroke_mut().unwrap().effects.push(new_effect("stylize.outerGlow", &json!({})).unwrap());
        attach_projection(&mut placed, PRINT_PLANE.to_array());
        insert(&mut doc, placed);
        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();

        let mut taken = vec![];
        doc.layers[0].walk(&mut |n| {
            for i in n.appearance.items.iter().filter(|i| i.paint() == &magenta) {
                taken.push((i.is_fill(), i.effects().iter().map(|e| e.id.clone()).collect::<Vec<_>>()));
            }
        });
        assert_eq!(taken, [(true, vec!["stylize.outerGlow".to_string()])], "inner instance in perspective: {projected}");
    }
}

fn check_the_effects_of_an_instance_on_a_plane() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, NodeId};

    let shadow = || vectorcraft_render::effects::new_effect("stylize.dropShadow", &json!({})).unwrap();
    let mut doc = Document::new(300.0, 100.0);
    let magenta = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
    let clip = stroked_type_clip(&mut doc, &magenta);
    // As the steps of a blend are: every object in them has id 0.
    let mut without_ids = clip.clone();
    for c in without_ids.children_mut().unwrap() {
        Arc::make_mut(c).id = NodeId(0);
    }
    let keys = [text(&mut doc, false, &[]), text(&mut doc, false, &[])].map(Arc::new).into();
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys, spec });
    let ring = patch(&mut doc, "Ring", Color::BLACK, Rect::new(20.0, 20.0, 60.0, 60.0));
    let inner = instance(&mut doc, "Inner", "Rings", Affine::IDENTITY);
    let rings = Node::group(doc.alloc_id(), vec![Arc::new(ring), Arc::new(inner)]);
    define(&mut doc, "Rings", rings);
    let nested = instance(&mut doc, "Nested", "Rings", Affine::IDENTITY);
    for (name, member) in [("Clip", clip), ("Clip without ids", without_ids), ("Blend", blend), ("Nested", nested)] {
        let mut doc = doc.clone();
        let glyph = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(member)]);
        define(&mut doc, "Artwork", art);
        let mut placed = instance(&mut doc, "Projected", "Artwork", Affine::IDENTITY);
        placed.appearance = Appearance::basic(Paint::None, Paint::None, 1.0).into();
        placed.appearance.fill_mut().unwrap().effects.push(shadow());
        placed.appearance.stroke_mut().unwrap().effects.push(shadow());
        attach_projection(&mut placed, Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]]).to_array());
        insert(&mut doc, placed);
        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();

        let shadows = |n: &Node| n.appearance.items.iter().any(|i| i.effects().iter().any(|e| e.id == "stylize.dropShadow"));
        let (mut live_type, mut outlines, mut strokes, mut ringed) = (0, 0, vec![], vec![]);
        doc.layers[0].walk(&mut |n| {
            live_type += usize::from(matches!(n.kind, NodeKind::Text(_)));
            outlines += usize::from(n.path_data().is_some() && shadows(n));
            if n.appearance.items.iter().any(|i| i.paint() == &magenta) {
                strokes.push(shadows(n));
            }
            if n.name.as_deref() == Some("Ring") {
                ringed.push(shadows(n));
            }
        });
        match name {
            "Clip" | "Clip without ids" => {
                assert!(!strokes.is_empty() && !strokes.contains(&true), "{name}: the stroke of the clipping type: {strokes:?}");
                assert!(shadows(named(&doc.layers[0], "Clipped art").expect("the clipped art")), "{name}");
            }
            "Blend" => assert!(live_type == 0 && outlines >= 4, "the type, the two keys and the step: {live_type} left, {outlines} outlines"),
            _ => assert_eq!(ringed.iter().filter(|r| **r).count(), 1, "{ringed:?}"),
        }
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

/// A Repeat lays out its copies by the layout box of type and by the square that stands for a symbol
/// instance. Print gives it the letters and the symbol art, and the copies stay where they are on the canvas,
/// on the page and in a symbol, also when the source is in a group, a blend or a clip group, when the fill of
/// a group around it becomes art, and when type is already measured as another object. A Radial Repeat places
/// its copies by the middle of that box.
#[test]
fn simulated_character_outlines_keep_the_copies_of_a_repeat_in_place() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, RepeatSpec};
    use vectorcraft_render::effects::has_own_paint;

    /// An instance of a symbol of `glyph` and a square beside it.
    fn chip_instance(doc: &mut Document, glyph: Node) -> Node {
        let chip = patch(doc, "Repeated chip", Color::BLACK, Rect::new(20.0, 20.0, 60.0, 60.0));
        let art = Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(chip)]);
        define(doc, "Chip", art);
        instance(doc, "Chip instance", "Chip", Affine::IDENTITY)
    }
    fn repeated(doc: &mut Document, source: &str) -> Node {
        let mut glyph = text(doc, true, &[]);
        match source {
            "type" => glyph,
            "type measured as another object" => {
                let measured = patch(doc, "Measured", Color::BLACK, Rect::new(0.0, 0.0, 30.0, 40.0));
                glyph.extras_mut().laid_out_as = Some(Arc::new(measured));
                glyph
            }
            "symbol" | "symbol in a Radial Repeat" => chip_instance(doc, glyph),
            "symbol in a group" => {
                let placed = chip_instance(doc, glyph);
                let beside = patch(doc, "Beside", Color::BLACK, Rect::new(0.0, 0.0, 12.0, 12.0));
                Node::group(doc.alloc_id(), vec![Arc::new(placed), Arc::new(beside)])
            }
            "symbol in a filled group" => {
                // The pieces of type with Crop Marks share ids, so the group's fill becomes art first.
                let marked = crop_marked_text(doc, true);
                let placed = chip_instance(doc, marked);
                let mut beside = patch(doc, "Beside", Color::BLACK, Rect::new(0.0, 0.0, 12.0, 12.0));
                let measured = patch(doc, "Measured", Color::BLACK, Rect::new(0.0, 0.0, 12.0, 40.0));
                beside.extras_mut().laid_out_as = Some(Arc::new(measured));
                let mut group = Node::group(doc.alloc_id(), vec![Arc::new(beside), Arc::new(placed)]);
                group.appearance = Appearance::basic(Paint::solid(Color::cmyk(1.0, 1.0, 0.0, 0.0)), Paint::None, 0.0).into();
                group
            }
            "blend" => {
                let mut end = text(doc, true, &[]);
                end.transform(Affine::translate((60.0, 0.0)), false);
                let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
                Node::new(doc.alloc_id(), NodeKind::Blend { children: vec![Arc::new(glyph), Arc::new(end)], spec })
            }
            "clip group" => stroked_type_clip(doc, &Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0))),
            _ => panic!("no source {source}"),
        }
    }

    fn repeat_in(node: &Node) -> RepeatSpec {
        let mut found = None;
        node.walk(&mut |n| {
            if let NodeKind::Repeat(repeat) = &n.kind {
                found = Some(repeat.clone());
            }
        });
        found.expect("the Repeat stays live")
    }
    let sources = [
        "type",
        "type measured as another object",
        "symbol",
        "symbol in a Radial Repeat",
        "symbol in a group",
        "symbol in a filled group",
        "blend",
        "clip group",
    ];
    for source in sources {
        for in_symbol in [false, true] {
            let case = format!("{source}, in a symbol: {in_symbol}");
            let mut doc = Document::new(300.0, 100.0);
            let before = Arc::new(repeated(&mut doc, source));
            let spec = if source == "symbol in a Radial Repeat" {
                RepeatSpec::radial(vec![before.clone()], 9, None)
            } else {
                RepeatSpec::grid(vec![before.clone()], 5.0, 7.0)
            };
            let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(spec));
            let shown = repeat_in(&repeat).transforms(Some(&doc));
            assert_eq!(shown.len(), 9, "{case}");
            if in_symbol {
                // A separate overprinting text object makes the containing instance enter the outline pass.
                let companion = text(&mut doc, true, &[]);
                let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(repeat)]);
                define(&mut doc, "Artwork", art);
                let placed = instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY);
                insert(&mut doc, placed);
            } else {
                insert(&mut doc, repeat);
            }

            outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
            let printed = repeat_in(&doc.layers[0]);
            let art = &printed.repeated()[0];
            assert_ne!(art.geometric_bounds(), before.geometric_bounds(), "{case}: the art has another box");
            if source == "symbol in a filled group" && !in_symbol {
                assert!(has_own_paint(&before) && !has_own_paint(art), "{case}: the fill of the group is art");
            }
            let copies = printed.transforms(Some(&doc));
            assert_eq!(copies.len(), shown.len(), "{case}");
            for (copy, canvas) in copies.iter().zip(&shown) {
                let off = (copy.translation() - canvas.translation()).hypot();
                assert!(off < 1e-6, "{case}: {copy:?} in print, {canvas:?} on the canvas");
            }
        }
    }
}

/// A Repeat around a Grid turns its source, and the Grid lays out its copies again by the turned type or symbol
/// instance. In print the Grid measures the object that its art stands for, turned the same way, also when the
/// object is turned, sheared or flipped itself and when a second Repeat turns the first one.
#[test]
fn simulated_character_outlines_keep_the_copies_of_a_turned_grid_in_place() {
    use vectorcraft_doc::{RepeatKind, RepeatSpec};

    /// The copies of the Grid in `node` as the first copy of the Repeats around it draws them.
    fn drawn_grid(node: &Node, doc: &Document) -> Vec<Affine> {
        let mut outermost = None;
        node.walk(&mut |n| {
            if let NodeKind::Repeat(repeat) = &n.kind
                && outermost.is_none()
            {
                outermost = Some(repeat.clone());
            }
        });
        let repeat = outermost.expect("a live Repeat");
        if matches!(repeat.kind, RepeatKind::Grid { .. }) {
            return repeat.transforms(Some(doc));
        }
        drawn_grid(&repeat.expand(Some(doc))[0], doc)
    }
    /// A Grid of type, or of an instance of a square symbol with type, placed by `xf`, in a one-copy Radial
    /// Repeat for each of `turns`.
    fn turned_grid(doc: &mut Document, of_symbol: bool, xf: Affine, turns: &[f64]) -> Node {
        let mut glyph = text(doc, true, &[]);
        let source = if of_symbol {
            let square = patch(doc, "Square", Color::BLACK, Rect::new(-10.0, -10.0, 10.0, 10.0));
            let art = Node::group(doc.alloc_id(), vec![Arc::new(square), Arc::new(glyph)]);
            define(doc, "Square", art);
            instance(doc, "Square instance", "Square", xf)
        } else {
            glyph.transform(xf, false);
            glyph
        };
        let mut repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(source)], 5.0, 7.0)));
        for &turn in turns {
            let mut radial = RepeatSpec::radial(vec![Arc::new(repeat)], 1, None);
            let RepeatKind::Radial { start_angle, end_angle, .. } = &mut radial.kind else { panic!("a Radial Repeat") };
            (*start_angle, *end_angle) = (turn, turn);
            repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(radial));
        }
        repeat
    }

    let placements = [
        ("turned", craft_geom::rotate_deg(45.0)),
        ("sheared", Affine::new([1.0, 0.0, 0.5, 1.0, 0.0, 0.0])),
        ("flipped", craft_geom::rotate_deg(30.0) * Affine::scale_non_uniform(-1.0, 1.0)),
    ];
    for of_symbol in [true, false] {
        for (placed, xf) in placements {
            for turns in [&[-45.0][..], &[-45.0, 30.0]] {
                let case = format!("{placed}, symbol: {of_symbol}, turns: {turns:?}");
                let mut doc = Document::new(300.0, 100.0);
                let repeat = turned_grid(&mut doc, of_symbol, xf, turns);
                let shown = drawn_grid(&repeat, &doc);
                assert_eq!(shown.len(), 9, "{case}");
                insert(&mut doc, repeat);

                outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
                doc.layers[0].walk(&mut |n| {
                    assert!(!matches!(n.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. }), "{case}: art in place of {n:?}");
                });
                let printed = drawn_grid(&doc.layers[0], &doc);
                assert_eq!(printed.len(), shown.len(), "{case}");
                for (copy, canvas) in printed.iter().zip(&shown) {
                    let off = (copy.translation() - canvas.translation()).hypot();
                    assert!(off < 1e-6, "{case}: {copy:?} in print, {canvas:?} on the canvas");
                }
                if of_symbol && placed == "turned" && turns.len() == 1 {
                    // The square is upright again, so the pitch is its width and the spacing.
                    let pitch = (printed[1].translation() - printed[0].translation()).hypot();
                    assert!((pitch - 25.0).abs() < 1e-6, "{case}: {pitch}");
                }
            }
        }
    }
}

/// The source of a Repeater for a test of its layout: overprinting type, an instance of a symbol of it and a
/// square, which can be at 0% opacity, or a Grid Repeat of it.
fn repeater_source(doc: &mut Document, source: &str) -> Node {
    use vectorcraft_doc::RepeatSpec;

    let glyph = text(doc, true, &[]);
    match source {
        "type" => glyph,
        "symbol" | "symbol with clear art" => {
            let mut chip = patch(doc, "Repeated chip", Color::BLACK, Rect::new(20.0, 20.0, 60.0, 60.0));
            if source == "symbol with clear art" {
                chip.opacity = 0.0;
            }
            let art = Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(chip)]);
            define(doc, "Chip", art);
            instance(doc, "Chip instance", "Chip", Affine::IDENTITY)
        }
        "Repeat" => Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(glyph)], 5.0, 7.0))),
        _ => panic!("no source {source}"),
    }
}

/// Asserts that the Repeater `spec` of `doc` places the same copies of the same sources in print as on the canvas,
/// also in the document that flattening makes, without the art at 0% opacity.
fn assert_repeater_prints_in_place(mut doc: Document, spec: vectorcraft_doc::RepeatSpec, case: &str) {
    let shown = spec.transforms_by_source(Some(&doc));
    assert!(shown.len() > 1, "{case}: the Repeater draws copies: {shown:?}");
    let repeater = Node::new(doc.alloc_id(), NodeKind::Repeat(spec));
    insert(&mut doc, repeater);
    outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
    let flattened = crate::cmd::flatten::without_clear_art(&doc);
    for (printed_doc, step) in [(&doc, "outlined"), (&*flattened, "without clear art")] {
        let NodeKind::Repeat(printed) = &printed_doc.layers[0].children().unwrap()[0].kind else { panic!("{case}: the Repeater stays live") };
        let mut left = 0;
        printed.repeated()[0].walk(&mut |n| left += usize::from(matches!(n.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. })));
        assert_eq!(left, 0, "{case}, {step}: the source is outlined");
        let copies = printed.transforms_by_source(Some(printed_doc));
        assert_eq!(copies.len(), shown.len(), "{case}, {step}");
        for ((copy, source), (canvas, canvas_source)) in copies.iter().zip(&shown) {
            assert_eq!(source, canvas_source, "{case}, {step}");
            let off = copy.as_coeffs().iter().zip(canvas.as_coeffs()).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
            assert!(off < 1e-6, "{case}, {step}: {copy:?} in print, {canvas:?} on the canvas");
        }
    }
}

/// A Repeater measures its source along its own axes, a cell that fits the art of symbols (as in a hex grid)
/// measures that art with the boxes of the type in it, a Repeater that places its sources in turn centers each
/// of them on its cells, and a Template fits each one to its area. Print lays out the same copies.
#[test]
fn simulated_character_outlines_keep_the_copies_of_every_repeater_in_place() {
    use vectorcraft_doc::repeater::RepeaterGeometry;
    use vectorcraft_doc::repeater_sources::SourceSelection;
    use vectorcraft_doc::repeater_template::{RepeaterTemplate, TemplateArea};
    use vectorcraft_doc::{RepeatKind, RepeatSpec};

    for source in ["type", "symbol", "symbol with clear art", "Repeat"] {
        for layout in ["upright", "symbol art", "in turn", "Template"] {
            for angle in [0.0, 30.0] {
                let mut doc = Document::new(300.0, 100.0);
                let mut art = repeater_source(&mut doc, source);
                art.name = Some("Tile".to_string());
                let beside = patch(&mut doc, "Beside", Color::BLACK, Rect::new(0.0, 0.0, 12.0, 8.0));
                let sources = if layout == "in turn" { vec![Arc::new(art), Arc::new(beside)] } else { vec![Arc::new(art)] };
                let boundary = patch(&mut doc, "Boundary", Color::WHITE, Rect::new(0.0, 0.0, 100.0, 100.0));
                let mut spec = RepeatSpec::repeater(sources, Arc::new(boundary));
                let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
                (grid.extent_w, grid.extent_h, grid.space_x, grid.space_y) = (20.0, 15.0, 5.0, 5.0);
                grid.angle = angle;
                match layout {
                    "symbol art" => grid.symbol_art = true,
                    "in turn" => grid.source_selection = SourceSelection::Cycle,
                    "Template" => {
                        let area = TemplateArea { name: "Tile".into(), bounds: Rect::new(0.0, 0.0, 20.0, 15.0) };
                        grid.geometry = RepeaterGeometry::Template;
                        grid.template = RepeaterTemplate::new(vec![area]).map(Box::new);
                    }
                    _ => {}
                }
                assert_repeater_prints_in_place(doc, spec, &format!("{source}, {layout}, axes turned by {angle}"));
            }
        }
    }
}

/// A Template matches an instance without a name of its own to an area by the name of its symbol. Print
/// replaces the instance with its art, and the Template still places it.
#[test]
fn simulated_character_outlines_keep_unnamed_instances_in_the_areas_of_a_template() {
    use vectorcraft_doc::repeater::RepeaterGeometry;
    use vectorcraft_doc::repeater_template::{RepeaterTemplate, TemplateArea};
    use vectorcraft_doc::{RepeatKind, RepeatSpec};

    let mut doc = Document::new(300.0, 100.0);
    let mut placed = repeater_source(&mut doc, "symbol");
    placed.name = None;
    let boundary = patch(&mut doc, "Boundary", Color::WHITE, Rect::new(0.0, 0.0, 100.0, 100.0));
    let mut spec = RepeatSpec::repeater(vec![Arc::new(placed)], Arc::new(boundary));
    let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.geometry = RepeaterGeometry::Template;
    grid.template = RepeaterTemplate::new(vec![TemplateArea { name: "Chip".into(), bounds: Rect::new(0.0, 0.0, 20.0, 15.0) }]).map(Box::new);
    assert_repeater_prints_in_place(doc, spec, "an unnamed instance");
}

/// An envelope maps from the square that stands for a symbol instance, here past the top left corner of the
/// other object in it. Print gives the instance its art, and the envelope still maps from the box that it has
/// on the canvas, on the page and in a symbol, also for instances in perspective and with a 3D effect.
#[test]
fn simulated_character_outlines_keep_the_box_an_envelope_maps_from() {
    use vectorcraft_doc::live::envelope_source;
    use vectorcraft_render::effects::{EXTRUDE, expanded_live_group, new_effect};

    fn envelope_in(doc: &Document) -> Node {
        let mut found = None;
        doc.layers[0].walk(&mut |n| {
            if matches!(n.kind, NodeKind::Envelope { .. }) {
                found = Some(n.clone());
            }
        });
        found.expect("the envelope stays live")
    }
    let cases = [(false, false, false), (true, false, false), (true, true, false), (false, false, true), (true, false, true)];
    for (projected, solid, in_symbol) in cases {
        let case = format!("projected: {projected}, solid: {solid}, in a symbol: {in_symbol}");
        let mut doc = Document::new(300.0, 100.0);
        let chip = patch(&mut doc, "Envelope chip", Color::BLACK, Rect::new(20.0, 20.0, 60.0, 60.0));
        let glyph = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(chip)]);
        define(&mut doc, "Chip", art);
        let mut placed = instance(&mut doc, "Chip instance", "Chip", Affine::IDENTITY);
        if projected {
            attach_projection(&mut placed, Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.005, 0.0, 1.0]]).to_array());
        }
        if solid {
            placed.appearance.effects.push(new_effect(EXTRUDE, &json!({})).unwrap());
        }
        let anchor = patch(&mut doc, "Warp bounds", Color::BLACK, Rect::new(0.0, 0.0, 200.0, 80.0));
        let envelope = print_envelope(&mut doc, vec![Arc::new(anchor), Arc::new(placed)], 55.0);
        let drawn = |doc: &Document, envelope: &Node| {
            let art = expanded_live_group(Some(doc), envelope);
            named(&art, "Envelope chip").expect("the symbol art").geometric_bounds().unwrap()
        };
        let source = envelope_source(&envelope).unwrap().bounds;
        assert!(source.x0 < -5.0 && source.y0 < -5.0, "{case}: the square is past the other object: {source:?}");
        let shown = (!solid).then(|| drawn(&doc, &envelope));
        if in_symbol {
            define(&mut doc, "Artwork", envelope);
            let outer = instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY);
            insert(&mut doc, outer);
        } else {
            insert(&mut doc, envelope);
        }

        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        assert!(named(&doc.layers[0], "Envelope chip").is_some(), "{case}: print replaces the instance with its art");
        let envelope = envelope_in(&doc);
        let kept = envelope_source(&envelope).unwrap().bounds;
        let same = |a: Rect, b: Rect| [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().map(|d| d.abs()).fold(0.0, f64::max) < 0.05;
        assert!(same(kept, source), "{case}: {kept:?} in print, {source:?} on the canvas");
        if let Some(shown) = shown {
            let printed = drawn(&doc, &envelope);
            assert!(same(printed, shown), "{case}: {printed:?} in print, {shown:?} on the canvas");
        }
    }
}

/// Type "H" with a red Extrude & Bevel fill of its own over black characters, which can overprint.
fn type_with_a_3d_fill(doc: &mut Document, overprints: bool) -> Node {
    type_with_a_3d_row(doc, overprints, "extruded fill")
}

/// Type "H" over black characters, which can overprint, with the red fill or stroke that `row` names: an
/// "extruded fill", also of type "in perspective", a "revolved fill" or an "extruded stroke".
fn type_with_a_3d_row(doc: &mut Document, overprints: bool, row: &str) -> Node {
    use vectorcraft_render::effects::{EXTRUDE, REVOLVE, new_effect};

    let mut word = text(doc, overprints, &[]);
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let effect = if row == "revolved fill" { new_effect(REVOLVE, &json!({"segments": 8})) } else { new_effect(EXTRUDE, &json!({})) };
    if row == "extruded stroke" {
        word.appearance = Appearance::basic(Paint::None, red, 4.0).into();
        word.appearance.stroke_mut().unwrap().effects.push(effect.unwrap());
    } else {
        word.appearance = Appearance::basic(red, Paint::None, 0.0).into();
        word.appearance.fill_mut().unwrap().effects.push(effect.unwrap());
    }
    if row == "extruded fill in perspective" {
        attach_projection(&mut word, Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]]).to_array());
    }
    word
}

/// Characters of type with a 3D effect on its own fill or stroke paint nothing, so their overprints change
/// nothing in print, on the page and in an envelope: the type prints as the canvas draws it without them.
#[test]
fn simulated_character_outlines_keep_type_with_a_3d_fill_as_it_is_drawn() {
    let blank = pixels(&Document::new(300.0, 100.0), RenderOptions::default());
    let rows = ["extruded fill", "extruded fill in perspective", "revolved fill", "extruded stroke"];
    for (row, bent) in rows.into_iter().flat_map(|row| [(row, false), (row, true)]) {
        let fixture = |overprints| {
            let mut doc = Document::new(300.0, 100.0);
            let word = type_with_a_3d_row(&mut doc, overprints, row);
            let art = if bent { print_envelope(&mut doc, vec![Arc::new(word)], 55.0) } else { word };
            insert(&mut doc, art);
            doc
        };
        let (mut doc, page) = (fixture(true), pixels(&fixture(false), RenderOptions::default()));
        assert!(page != blank, "{row}, bent: {bent}: the faces are on the page");
        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        let mut overprints = vec![];
        doc.layers[0].walk(&mut |n| {
            if let NodeKind::Text(t) = &n.kind {
                overprints.push(t.runs[0].style.overprint_fill);
            }
        });
        assert_eq!(overprints, [false], "{row}, bent: {bent}: the type stays type, without the overprint");
        let printed = pixels(&doc, RenderOptions::default());
        assert!(printed == page, "{row}, bent: {bent}: print draws what the canvas draws");
    }
}

/// Type with a 3D effect on its own fill, which can overprint, beside a chip in the object that `holder`
/// names, a group, a symbol instance or a repeat with an effect or fill of its own, in an envelope when `bent`.
/// A "-row" holder has a Transform effect on a fill of its own, which is "hidden", "clear" (at 0% opacity), the
/// "lower" one of two, or the "top" one.
fn type_with_a_3d_fill_in(holder: &str, overprints: bool, bent: bool) -> Document {
    use vectorcraft_doc::{AppearanceItem, Effect, FillLayer, RepeatKind, RepeatSpec};

    let mut doc = Document::new(300.0, 100.0);
    let word = type_with_a_3d_fill(&mut doc, overprints);
    let chip = patch(&mut doc, "Chip", Color::BLACK, Rect::new(60.0, 10.0, 90.0, 40.0));
    let group = Node::group(doc.alloc_id(), vec![Arc::new(word), Arc::new(chip)]);
    let mut art = if holder.ends_with("instance") {
        define(&mut doc, "Artwork", group);
        instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY)
    } else if holder.ends_with("repeat") {
        let mut grid = RepeatSpec::grid(vec![Arc::new(group)], 2.0, 2.0);
        if let RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
            (*rows, *cols) = (1, 2);
        }
        Node::new(doc.alloc_id(), NodeKind::Repeat(grid))
    } else if holder == "distorted Repeater" {
        let boundary = patch(&mut doc, "Boundary", Color::WHITE, Rect::new(0.0, 0.0, 100.0, 60.0));
        let mut spec = RepeatSpec::repeater(vec![Arc::new(group)], Arc::new(boundary));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.distorted = true;
        let effects = vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 3}), visible: true }];
        grid.boundary_distortion = Some(Box::new(vectorcraft_doc::repeater::BoundaryDistortion { outline: None, effects }));
        Node::new(doc.alloc_id(), NodeKind::Repeat(spec))
    } else {
        group
    };
    let effect = match holder.split(' ').next() {
        Some("moved") => Some(("distort.transform", json!({"moveH": 3}))),
        Some("shadowed") => Some(("stylize.dropShadow", json!({}))),
        Some("adjusted") => Some(("adjust.brightnessContrast", json!({"brightness": 40}))),
        Some("combined") => Some(("pathfinder.add", json!({}))),
        _ => None,
    };
    art.appearance.effects.extend(effect.map(|(id, params)| Effect { id: id.into(), params, visible: true }));
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    if holder.ends_with("filled group") {
        art.appearance.items = Appearance::basic(blue, Paint::None, 0.0).items;
    } else if let Some((row, _)) = holder.split_once("-row ") {
        // A repeat draws none of its own fills, and an instance takes the effects of its topmost one.
        let mut fill = FillLayer::new(if holder.ends_with("repeat") { blue } else { Paint::None });
        fill.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 3}), visible: true });
        fill.visible = row != "hidden";
        fill.opacity = if row == "clear" { 0.0 } else { 1.0 };
        art.appearance.items = vec![AppearanceItem::Fill(fill)];
        if row == "lower" {
            art.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::None)));
        }
    }
    if bent {
        // The frame holds the box of the instance and its art, so both give the envelope the same bounds.
        let frame =
            Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(-10.0, -10.0, 200.0, 80.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        art = print_envelope(&mut doc, vec![Arc::new(frame), Arc::new(art)], 15.0);
    }
    insert(&mut doc, art);
    doc
}

/// Type with a 3D effect on its own fill stays type in a symbol instance and in a group with a Transform
/// effect too, where print gives the pixels of the canvas. So it does on the page in a group with a fill of its
/// own, also with a raster effect, as that fill paints the outlines beside the type. It becomes outlines where
/// an object around it draws from those: a symbol instance or repeat with an effect, a Repeater whose boundary
/// distorts it, a group with a Pathfinder effect, and a group with a fill of its own that has a geometry effect
/// or is in an envelope. On the page, a raster effect or color adjustment of the symbol instance or repeat is
/// such an effect too, as the canvas then draws the type in it as outlines. An envelope bends that
/// type with its faces and puts such an effect on the bent art, so the type stays type there. The Transform
/// effect of a fill of an instance counts when the art takes it: not when the fill is hidden, at 0% opacity or
/// below another one. That of a fill of a repeat does not count.
#[test]
fn simulated_character_outlines_outline_type_with_a_3d_fill_for_what_takes_its_outlines() {
    let blank = pixels(&Document::new(300.0, 100.0), RenderOptions::default());
    // Whether the type stays type on the page and in an envelope.
    let holders = [
        ("plain instance", [true, true]),
        ("moved instance", [false, false]),
        ("shadowed instance", [false, true]),
        ("adjusted instance", [false, true]),
        ("hidden-row instance", [true, true]),
        ("clear-row instance", [true, true]),
        ("lower-row instance", [true, true]),
        ("top-row instance", [false, false]),
        ("shadowed repeat", [false, true]),
        ("top-row repeat", [true, true]),
        ("distorted Repeater", [false, false]),
        ("moved group", [true, true]),
        ("filled group", [true, false]),
        ("shadowed filled group", [true, false]),
        ("moved filled group", [false, false]),
        ("combined group", [false, false]),
    ];
    for (holder, [on_page, in_envelope]) in holders {
        for (bent, stays) in [(false, on_page), (true, in_envelope)] {
            let mut doc = type_with_a_3d_fill_in(holder, true, bent);
            outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
            let mut type_left = 0;
            doc.layers[0].walk(&mut |n| type_left += usize::from(matches!(n.kind, NodeKind::Text(_))));
            assert_eq!(type_left, usize::from(stays), "{holder}, bent: {bent}");
            if stays {
                let shown = pixels(&type_with_a_3d_fill_in(holder, false, bent), RenderOptions::default());
                assert!(shown != blank, "{holder}, bent: {bent}: the art is on the page");
                let printed = pixels(&doc, RenderOptions::default());
                assert!(printed == shown, "{holder}, bent: {bent}: print draws what the canvas draws");
            }
        }
    }
}

/// How many type objects are in the first layer of `doc`.
fn type_objects(doc: &Document) -> usize {
    let mut found = 0;
    doc.layers[0].walk(&mut |n| found += usize::from(matches!(n.kind, NodeKind::Text(_))));
    found
}

/// A group with a 3D effect builds its solids from the own fills and strokes of the type in it, at any depth
/// of its groups, and leaves out the characters, so that type stays type: print draws the solids of the
/// canvas, which are the same for characters of any color. Overprinting type becomes outlines when only the
/// characters paint some of it, when it has an effect or an inline graphic itself, when a symbol instance is
/// beside it, when a group in the 3D group or an envelope around it moves it, and when the 3D group has a fill
/// or a Vector Bevel of its own too.
#[test]
fn simulated_character_outlines_keep_the_painted_type_of_a_3d_group() {
    use vectorcraft_doc::Effect;
    use vectorcraft_render::effects::{EXTRUDE, REVOLVE, VECTOR_BEVEL, new_effect};

    let blank = pixels(&Document::new(300.0, 100.0), RenderOptions::default());
    let red = || Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let moved = || Effect { id: "distort.transform".into(), params: json!({"moveH": 3}), visible: true };
    let fixture = |what: &str, overprints: bool, characters: Color| {
        let mut doc = Document::new(300.0, 100.0);
        let dot = patch(&mut doc, "Dot", Color::BLACK, Rect::new(0.0, 0.0, 8.0, 8.0));
        define(&mut doc, "Dot symbol", dot);
        let inlines: &[&str] = if what == "with an inline graphic" { &["Dot symbol"] } else { &[] };
        let mut word = if what == "type with a 3D fill" { type_with_a_3d_fill(&mut doc, overprints) } else { text(&mut doc, overprints, inlines) };
        if !["type with a 3D fill", "characters"].contains(&what) {
            word.appearance = red().into();
        }
        if what == "moved type" {
            word.appearance.effects.push(moved());
        }
        let NodeKind::Text(t) = &mut word.kind else { panic!("expected text") };
        t.runs[0].style.fill = Paint::solid(characters);
        let chip = patch(&mut doc, "Chip", Color::BLACK, Rect::new(60.0, 10.0, 90.0, 40.0));
        let mut members = vec![Arc::new(word), Arc::new(chip)];
        if what == "beside a symbol instance" {
            members.push(Arc::new(instance(&mut doc, "Dot", "Dot symbol", Affine::IDENTITY)));
        }
        if ["beside characters", "beside hidden characters", "beside non-overprinting characters"].contains(&what) {
            let mut characters = text(&mut doc, overprints && what != "beside non-overprinting characters", &[]);
            characters.visible = what != "beside hidden characters";
            members.push(Arc::new(characters));
        }
        if ["nested", "nested moved group"].contains(&what) {
            let mut inner = Node::group(doc.alloc_id(), members);
            inner.appearance.effects.extend((what == "nested moved group").then(moved));
            members = vec![Arc::new(inner)];
        }
        let mut art = Node::group(doc.alloc_id(), members);
        if what == "filled group" {
            art.appearance = red().into();
        }
        if what == "beveled" {
            art.appearance.effects.push(new_effect(VECTOR_BEVEL, &json!({})).unwrap());
        }
        let effect = if what == "revolved" { new_effect(REVOLVE, &json!({"segments": 8})) } else { new_effect(EXTRUDE, &json!({})) };
        art.appearance.effects.push(effect.unwrap());
        if what == "bent" {
            art = print_envelope(&mut doc, vec![Arc::new(art)], 15.0);
        }
        insert(&mut doc, art);
        doc
    };
    let cases = [
        ("type with a 3D fill", true),
        ("flat", true),
        ("nested", true),
        ("revolved", true),
        ("beside hidden characters", true),
        ("characters", false),
        ("beside characters", false),
        ("beside non-overprinting characters", false),
        ("moved type", false),
        ("with an inline graphic", false),
        ("beside a symbol instance", false),
        ("nested moved group", false),
        ("beveled", false),
        ("filled group", false),
        ("bent", false),
    ];
    let green = Color::rgb(0.0, 1.0, 0.0);
    for (what, stays) in cases {
        let mut doc = fixture(what, true, Color::BLACK);
        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        // On the page, print leaves the non-overprinting sibling as type.
        let siblings_left = usize::from(["beside hidden characters", "beside non-overprinting characters"].contains(&what));
        assert_eq!(type_objects(&doc), usize::from(stays) + siblings_left, "{what}");
        if stays {
            let shown = pixels(&fixture(what, false, Color::BLACK), RenderOptions::default());
            assert!(shown != blank, "{what}: the solids are on the page");
            assert!(pixels(&fixture(what, false, green), RenderOptions::default()) == shown, "{what}: the canvas leaves out the characters");
            assert!(pixels(&doc, RenderOptions::default()) == shown, "{what}: print draws what the canvas draws");
        }
    }
}

/// Inserts `art` into `doc` in the object that `around` names: a group with a blue fill, or a clip group or the
/// first layer with a clipping path that cuts it.
fn insert_in_holder(doc: &mut Document, art: Node, around: &str) {
    if around == "filled group" {
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(art)]);
        group.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0).into();
        return insert(doc, group);
    }
    let region = patch(doc, "Region", Color::BLACK, Rect::new(0.0, 0.0, 75.0, 100.0));
    if around == "clipping layer" {
        insert(doc, region);
        insert(doc, art);
        return Arc::make_mut(&mut doc.layers[0]).set_clips(true);
    }
    let mut clip = Node::group(doc.alloc_id(), vec![Arc::new(region), Arc::new(art)]);
    clip.set_clips(true);
    insert(doc, clip);
}

/// On the page, a clip group or clipping layer draws the objects in it as they are inside its path, so type
/// with 3D solids stays type in a filled group or a 3D group in it. The fill of a group does not change the
/// type in a filled group, a clip group or a symbol instance in that group either, and paints nothing for the
/// instance. The type becomes outlines in a group with a Transform effect and in an envelope in a filled group.
#[test]
fn simulated_character_outlines_keep_type_with_3d_solids_in_clip_groups_and_filled_groups() {
    use vectorcraft_doc::Effect;
    use vectorcraft_render::effects::{EXTRUDE, new_effect};

    let blank = pixels(&Document::new(300.0, 100.0), RenderOptions::default());
    let fixture = |what: &str, around: &str, overprints: bool| {
        let mut doc = Document::new(300.0, 100.0);
        let mut word = type_with_a_3d_fill(&mut doc, overprints);
        if what == "3D group" {
            word.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0).into();
        }
        let chip = patch(&mut doc, "Chip", Color::BLACK, Rect::new(60.0, 10.0, 90.0, 40.0));
        let mut art = Node::group(doc.alloc_id(), vec![Arc::new(word), Arc::new(chip)]);
        match what {
            "3D group" => art.appearance.effects.push(new_effect(EXTRUDE, &json!({})).unwrap()),
            "filled group" => art.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 1.0, 0.0)), Paint::None, 0.0).into(),
            "moved group" => art.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 3}), visible: true }),
            "envelope" => art = print_envelope(&mut doc, vec![Arc::new(art)], 15.0),
            "symbol instance" => {
                define(&mut doc, "Artwork", art);
                art = instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY);
            }
            "clip group" => {
                let region = patch(&mut doc, "Inner region", Color::BLACK, Rect::new(5.0, 0.0, 70.0, 100.0));
                art = Node::group(doc.alloc_id(), vec![Arc::new(region), Arc::new(art)]);
                art.set_clips(true);
            }
            _ => panic!("no object {what}"),
        }
        insert_in_holder(&mut doc, art, around);
        doc
    };
    let cases = [
        ("3D group", "clip group", true),
        ("3D group", "clipping layer", true),
        ("filled group", "clip group", true),
        ("filled group", "clipping layer", true),
        ("filled group", "filled group", true),
        ("clip group", "filled group", true),
        ("symbol instance", "filled group", true),
        ("moved group", "filled group", false),
        ("envelope", "filled group", false),
    ];
    for (what, around, stays) in cases {
        let mut doc = fixture(what, around, true);
        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        assert_eq!(type_objects(&doc), usize::from(stays), "{what} in a {around}");
        if stays {
            let shown = pixels(&fixture(what, around, false), RenderOptions::default());
            assert!(shown != blank, "{what} in a {around}: the art is on the page");
            assert!(pixels(&doc, RenderOptions::default()) == shown, "{what} in a {around}: print draws what the canvas draws");
        }
    }
}

/// Vector Bevel draws from the character paint in place of the 3D fill, so print outlines the type.
/// Vector Halftone samples the solids, with or without Clip to Art, so the type stays type.
#[test]
fn simulated_character_outlines_outline_type_whose_own_effect_draws_in_place_of_its_3d_fill() {
    use vectorcraft_render::effects::{VECTOR_BEVEL, addons::halftone::HALFTONE, new_effect};

    let blank = pixels(&Document::new(300.0, 100.0), RenderOptions::default());
    let cases = [
        (None, json!({}), true),
        (Some(VECTOR_BEVEL), json!({}), false),
        (Some(HALFTONE), json!({}), true),
        (Some(HALFTONE), json!({"clip": false}), true),
    ];
    for (effect, params, stays) in cases {
        let fixture = |overprints| {
            let mut doc = Document::new(300.0, 100.0);
            let mut word = type_with_a_3d_fill(&mut doc, overprints);
            word.appearance.effects.extend(effect.map(|id| new_effect(id, &params).unwrap()));
            insert(&mut doc, word);
            doc
        };
        let mut doc = fixture(true);
        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        assert_eq!(type_objects(&doc), usize::from(stays), "{effect:?}, {params}");
        if stays {
            let shown = pixels(&fixture(false), RenderOptions::default());
            assert!(shown != blank, "{effect:?}, {params}: the art is on the page");
            assert!(pixels(&doc, RenderOptions::default()) == shown, "{effect:?}, {params}: print draws what the canvas draws");
        }
    }
}

/// An envelope in a repeat with effects bends type with a 3D fill with its faces before those effects, so the
/// type stays type in it. It becomes outlines in an envelope in a repeat with a Pathfinder effect, which takes
/// the shapes that the envelope bends, and in a repeat with effects in the envelope.
#[test]
fn simulated_character_outlines_keep_type_with_a_3d_fill_in_an_envelope_in_a_repeat() {
    use vectorcraft_doc::{Effect, RepeatKind, RepeatSpec};

    let blank = pixels(&Document::new(300.0, 100.0), RenderOptions::default());
    let repeat = |doc: &mut Document, art: Node, (id, params): (&str, Value)| {
        let mut grid = RepeatSpec::grid(vec![Arc::new(art)], 2.0, 2.0);
        if let RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
            (*rows, *cols) = (1, 2);
        }
        let mut repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(grid));
        repeat.appearance.effects.push(Effect { id: id.into(), params, visible: true });
        repeat
    };
    let moved = || ("distort.transform", json!({"moveH": 3}));
    let cases = [
        ("moved repeat", moved(), true, true),
        ("shadowed repeat", ("stylize.dropShadow", json!({})), true, true),
        ("combined repeat", ("pathfinder.add", json!({})), true, false),
        ("repeat in the envelope", moved(), false, false),
    ];
    for (what, effect, envelope_inside, stays) in cases {
        let fixture = |overprints: bool| {
            let mut doc = Document::new(300.0, 100.0);
            let word = type_with_a_3d_fill(&mut doc, overprints);
            let art = if envelope_inside {
                let bent = print_envelope(&mut doc, vec![Arc::new(word)], 15.0);
                repeat(&mut doc, bent, effect.clone())
            } else {
                let copies = repeat(&mut doc, word, effect.clone());
                print_envelope(&mut doc, vec![Arc::new(copies)], 15.0)
            };
            insert(&mut doc, art);
            doc
        };
        let mut doc = fixture(true);
        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        assert_eq!(type_objects(&doc), usize::from(stays), "{what}");
        if stays {
            let shown = pixels(&fixture(false), RenderOptions::default());
            assert!(shown != blank, "{what}: the art is on the page");
            assert!(pixels(&doc, RenderOptions::default()) == shown, "{what}: print draws what the canvas draws");
        }
    }
}

/// The symbol instances with a 3D effect in a blend beside the type of an instance in perspective build
/// their solids from the art on the plane, as groups with that effect do.
#[test]
fn simulated_character_outlines_build_the_solids_of_a_blend_beside_the_type_from_the_plane() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};
    use vectorcraft_render::effects::{EXTRUDE, new_effect, solid_art_in};

    // The right side of the solid that the last key makes.
    let right = |grouped: bool, projected: bool| {
        let mut doc = Document::new(300.0, 100.0);
        let chip = patch(&mut doc, "Chip", Color::BLACK, Rect::new(0.0, 0.0, 40.0, 40.0));
        define(&mut doc, "Chip", chip);
        let keys = [20.0, 120.0].map(|x| {
            let mut key = if grouped {
                let chip = patch(&mut doc, "Chip", Color::BLACK, Rect::new(x, 20.0, x + 40.0, 60.0));
                Node::group(doc.alloc_id(), vec![Arc::new(chip)])
            } else {
                instance(&mut doc, "Solid", "Chip", Affine::translate((x, 20.0)))
            };
            key.name = Some("Solid".into());
            key.appearance.effects.push(new_effect(EXTRUDE, &json!({})).unwrap());
            Arc::new(key)
        });
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys.into(), spec });
        let glyph = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(blend)]);
        define(&mut doc, "Artwork", art);
        let mut placed = instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY);
        if projected {
            attach_projection(&mut placed, Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.005, 0.0, 1.0]]).to_array());
        }
        insert(&mut doc, placed);
        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        let solid = named(&doc.layers[0], "Solid").expect("the object with the 3D effect");
        solid_art_in(Some(&doc), solid).expect("a solid").geometric_bounds().unwrap().x1
    };
    let (instance, group, flat) = (right(false, true), right(true, true), right(false, false));
    assert!((instance - group).abs() < 0.05, "{instance}, not {group}");
    assert!((flat - group).abs() > 1.0, "the plane moves the solid: {flat}, {group}");
}

/// A plane that takes a point at x to x / (1 + 0.005 x).
const PRINT_PLANE: Homography = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.005, 0.0, 1.0]]);

fn offset_effect() -> vectorcraft_doc::Effect {
    vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: json!({"offset": 10}), visible: true }
}

/// The geometry effects of a symbol instance beside the type run on its flat art before the plane of the
/// instance around it takes it, and so do those of the instance in perspective itself. Those listed after
/// a 3D effect stay with it, for the solid.
#[test]
fn simulated_character_outlines_run_the_effects_of_instances_before_the_plane() {
    use vectorcraft_render::effects::{EXTRUDE, new_effect};

    let offset = offset_effect().id;
    for (what, holder, solid, left) in [
        ("nested", "Nested", false, vec![]),
        ("nested, 3D", "Nested", true, vec![EXTRUDE.to_string(), offset]),
        ("in perspective", "Projected", false, vec![]),
    ] {
        let mut doc = Document::new(300.0, 100.0);
        let chip = patch(&mut doc, "Chip", Color::BLACK, Rect::new(20.0, 20.0, 60.0, 60.0));
        define(&mut doc, "Chip", chip);
        let mut nested = instance(&mut doc, "Nested", "Chip", Affine::IDENTITY);
        if holder == "Nested" {
            nested.appearance.effects.push(offset_effect());
        }
        if solid {
            nested.appearance.effects.extend([new_effect(EXTRUDE, &json!({})).unwrap(), offset_effect()]);
        }
        let glyph = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(nested)]);
        define(&mut doc, "Artwork", art);
        let mut placed = instance(&mut doc, "Projected", "Artwork", Affine::IDENTITY);
        if holder == "Projected" {
            placed.appearance.effects.push(offset_effect());
        }
        attach_projection(&mut placed, PRINT_PLANE.to_array());
        insert(&mut doc, placed);
        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();

        let chip = named(&doc.layers[0], "Chip").expect("the symbol art").geometric_bounds().unwrap();
        // The offset takes the sides to 10 and 70, and the plane takes those to 10 / 1.05 and 70 / 1.35.
        assert!((chip.x0 - 10.0 / 1.05).abs() < 0.05 && (chip.x1 - 70.0 / 1.35).abs() < 0.05, "{what}: {chip:?}");
        let holder = named(&doc.layers[0], holder).expect("the art of the instance");
        let effects: Vec<_> = holder.appearance.effects.iter().map(|e| e.id.clone()).collect();
        assert_eq!(effects, left, "{what}");
    }
}

/// Type and blends of type in perspective print where the canvas draws their effects and copies.
#[test]
fn simulated_character_outlines_run_the_effects_of_type_and_blends_before_the_plane() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Effect};
    use vectorcraft_render::effects;

    let mut doc = Document::new(300.0, 100.0);
    let mut lettering = text(&mut doc, true, &[]);
    lettering.name = Some("Lettering".into());
    lettering.appearance.effects.push(offset_effect());
    attach_projection(&mut lettering, PRINT_PLANE.to_array());
    let canvas = effects::reshape(Some(&doc), &lettering, None).unwrap().geometric_bounds().unwrap();
    let mut shown = vec![("Lettering", canvas)];
    insert(&mut doc, lettering);

    let chip = patch(&mut doc, "Inline chip", Color::BLACK, Rect::new(0.0, 0.0, 30.0, 20.0));
    define(&mut doc, "Chip", chip);
    let mut copied = text(&mut doc, true, &["Chip"]);
    let NodeKind::Text(t) = &mut copied.kind else { panic!("expected text") };
    t.runs[1].inline.as_mut().unwrap().baseline_shift = 40.0;
    copied.name = Some("Copied lettering".into());
    copied.appearance.effects.extend([
        Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true },
        Effect { id: "distort.transform".into(), params: json!({"scaleH": 180, "scaleV": 160, "copies": 1}), visible: true },
    ]);
    attach_projection(&mut copied, PRINT_PLANE.to_array());
    let canvas = effects::reshape(Some(&doc), &copied, None).unwrap();
    let shadows = |art: &Node| {
        let mut count = 0;
        art.walk(&mut |n| count += n.appearance.effects.iter().filter(|e| e.visible && e.id == "stylize.dropShadow").count());
        count
    };
    let canvas_shadows = shadows(&canvas);
    assert!(canvas_shadows > 1, "the canvas gives each copy a shadow");
    shown.push(("Copied lettering", canvas.geometric_bounds().unwrap()));
    insert(&mut doc, copied);

    let keys = [0.0, 80.0].map(|x| {
        let mut key = text(&mut doc, true, &[]);
        key.transform(Affine::translate((x, 0.0)), false);
        Arc::new(key)
    });
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let mut blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys.into(), spec });
    blend.name = Some("Blend".into());
    blend.appearance.effects.push(offset_effect());
    let art = Node::group(doc.alloc_id(), vec![Arc::new(blend)]);
    define(&mut doc, "Artwork", art.clone());
    let mut placed = instance(&mut doc, "Projected", "Artwork", Affine::IDENTITY);
    attach_projection(&mut placed, PRINT_PLANE.to_array());
    let canvas = effects::reshape(Some(&doc), &placed, Some(&art)).unwrap();
    shown.push(("Blend", named(&canvas, "Blend").expect("the blend").geometric_bounds().unwrap()));
    insert(&mut doc, placed);

    outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
    let copied = named(&doc.layers[0], "Copied lettering").expect("the printed copies");
    assert_eq!(shadows(copied), canvas_shadows, "the printed copies keep the same shadows as the canvas");
    for (what, shown) in shown {
        let printed = named(&doc.layers[0], what).expect("the art").geometric_bounds().unwrap();
        let near = |a: f64, b: f64| (a - b).abs() < 0.1;
        assert!(near(printed.x0, shown.x0) && near(printed.x1, shown.x1), "{what}: {printed:?} in print, {shown:?} on the canvas");
        assert!(near(printed.y0, shown.y0) && near(printed.y1, shown.y1), "{what}: {printed:?} in print, {shown:?} on the canvas");
    }
}

/// A shadow before a scaling effect changes the reference box on the canvas and in print.
#[test]
fn simulated_character_outlines_scale_a_projected_instance_about_its_shadow_bounds() {
    use vectorcraft_doc::Effect;

    let mut doc = Document::new(300.0, 100.0);
    let chip = patch(&mut doc, "Chip", Color::BLACK, Rect::new(40.0, 20.0, 80.0, 60.0));
    let glyph = text(&mut doc, true, &[]);
    let art = Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(chip)]);
    define(&mut doc, "Artwork", art.clone());
    let mut placed = instance(&mut doc, "Projected", "Artwork", Affine::IDENTITY);
    placed.appearance.effects.extend([
        Effect { id: "stylize.dropShadow".into(), params: json!({"blur": 2, "x": 18, "y": -9}), visible: true },
        Effect { id: "distort.transform".into(), params: json!({"scaleH": 180, "scaleV": 160}), visible: true },
    ]);
    attach_projection(&mut placed, PRINT_PLANE.to_array());
    let bounds = |art: &Node| named(art, "Chip").unwrap().geometric_bounds().unwrap();
    let canvas = |n: &Node| bounds(&vectorcraft_render::effects::reshape(Some(&doc), n, Some(&art)).unwrap());
    let shown = canvas(&placed);
    let mut without_shadow = placed.clone();
    without_shadow.appearance.effects[0].visible = false;
    assert!((shown.x0 - canvas(&without_shadow).x0).abs() > 1.0, "the shadow shifts the scaling reference point");
    insert(&mut doc, placed);

    outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
    let printed = bounds(&doc.layers[0]);
    for (a, b) in [(printed.x0, shown.x0), (printed.y0, shown.y0), (printed.x1, shown.x1), (printed.y1, shown.y1)] {
        assert!((a - b).abs() < 0.05, "{printed:?} in print, {shown:?} on the canvas");
    }
}

/// Print keeps the active fill's shadow on the same copies as the canvas.
#[test]
fn simulated_character_outlines_keep_a_projected_instances_fill_shadows() {
    let mut doc = Document::new(300.0, 100.0);
    let chip = patch(&mut doc, "Chip", Color::BLACK, Rect::new(20.0, 20.0, 60.0, 60.0));
    define(&mut doc, "Chip", chip.clone());
    let mut placed = instance(&mut doc, "Projected", "Chip", Affine::IDENTITY);
    placed.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    placed.appearance.fill_mut().unwrap().effects.push(vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: json!({"blur": 2, "x": 2, "y": 2}),
        visible: true,
    });
    placed.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: json!({"scaleH": 180, "scaleV": 160, "copies": 1, "strokes": true}),
        visible: true,
    });
    attach_projection(&mut placed, PRINT_PLANE.to_array());
    let shadows = |art: &Node| {
        let mut count = 0;
        art.walk(&mut |n| {
            let rows = n.appearance.items.iter().flat_map(|item| item.effects());
            count += n.appearance.effects.iter().chain(rows).filter(|e| e.visible && e.id == "stylize.dropShadow").count();
        });
        count
    };
    let canvas = vectorcraft_render::effects::reshape(Some(&doc), &placed, Some(&chip)).unwrap();
    let canvas_shadows = shadows(&canvas);
    assert!(canvas_shadows > 1, "the canvas gives the copies shadows");
    let glyph = text(&mut doc, true, &[]);
    let art = Node::group(doc.alloc_id(), vec![Arc::new(placed), Arc::new(glyph)]);
    define(&mut doc, "Artwork", art);
    let outer = instance(&mut doc, "Outer", "Artwork", Affine::IDENTITY);
    insert(&mut doc, outer);
    outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
    let printed = named(&doc.layers[0], "Projected").expect("the printed instance");
    assert_eq!(shadows(printed), canvas_shadows);
}

/// The print limit counts a member's Transform copies when that member is drawn.
#[test]
fn simulated_character_outlines_charge_copies_of_visible_instance_members() {
    for fill in [false, true] {
        let mut doc = Document::new(300.0, 100.0);
        let mut chip = patch(&mut doc, "Chip", Color::BLACK, Rect::new(20.0, 20.0, 60.0, 60.0));
        let effects = if fill { &mut chip.appearance.fill_mut().unwrap().effects } else { &mut chip.appearance.effects };
        effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 1, "copies": 200}), visible: true });
        let glyph = text(&mut doc, true, &[]);
        let grouped = |id, chip| Node::group(id, vec![Arc::new(chip), Arc::new(glyph.clone())]);
        let id = doc.alloc_id();
        define(&mut doc, "Artwork", grouped(id, chip.clone()));
        let mut placed = instance(&mut doc, "Projected", "Artwork", Affine::IDENTITY);
        placed.appearance.effects.push(offset_effect());
        attach_projection(&mut placed, PRINT_PLANE.to_array());
        insert(&mut doc, placed);

        let mut hidden = doc.clone();
        chip.visible = false;
        hidden.symbols[0].art = Arc::new(grouped(id, chip));
        outline_simulated_characters("file.print", &mut hidden, 100).unwrap();
        let outlined = named(&hidden.layers[0], "Projected").unwrap();
        assert!(matches!(outlined.kind, NodeKind::Group { .. }));

        let before = doc.clone();
        let error = outline_simulated_characters("file.print", &mut doc, 100).unwrap_err();
        assert!(error.to_string().contains("print artwork limit"), "fill: {fill}: {error}");
        assert!(doc == before, "a refused copy leaves the source intact");
    }
}

/// Print charges the pieces a Warp effect cuts from a flat image after checking for Transform copies.
#[test]
fn flat_print_effects_charge_the_pieces_of_a_warped_image() {
    use vectorcraft_doc::{Effect, ImageObject};
    use vectorcraft_render::effects::run_effects_on_flat_art;

    let mut doc = Document::new(300.0, 100.0);
    let image = ImageObject {
        key: "Warped image".into(),
        width: 30,
        height: 20,
        xf: Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let image = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)));
    let flat = Node::group(doc.alloc_id(), vec![Arc::new(image)]);
    let mut placed = instance(&mut doc, "Projected", "Artwork", Affine::IDENTITY);
    placed.appearance.effects.push(Effect { id: "warp.arc".into(), params: json!({"bend": 30}), visible: true });
    attach_projection(&mut placed, PRINT_PLANE.to_array());

    let mut made = flat.clone();
    let charges = std::cell::RefCell::new(Vec::new());
    let reserve = |count| {
        charges.borrow_mut().push(count);
        true
    };
    assert!(run_effects_on_flat_art(&doc, &placed, &mut made, &reserve, false).is_some());
    assert!(matches!(charges.into_inner().as_slice(), [0, added] if *added > 0));
    assert!(made.count_with_masks() > flat.count_with_masks());

    let mut refused = flat.clone();
    assert!(run_effects_on_flat_art(&doc, &placed, &mut refused, &|count| count == 0, false).is_none());
    assert_eq!(refused.count_with_masks(), flat.count_with_masks());
}

/// The copies that the Transform effect of a symbol instance makes before the plane takes them count
/// toward the artwork limit.
#[test]
fn simulated_character_outlines_charge_the_copies_that_effects_make_before_the_plane() {
    let subpaths = |art: &Node| {
        let mut count = 0;
        art.walk(&mut |n| count += n.path_data().map_or(0, |p| p.subpaths.len()));
        count
    };
    let printed = |copies: u32| {
        let mut doc = Document::new(300.0, 100.0);
        let chip = patch(&mut doc, "Chip", Color::BLACK, Rect::new(20.0, 20.0, 60.0, 60.0));
        define(&mut doc, "Chip", chip.clone());
        let mut nested = instance(&mut doc, "Nested", "Chip", Affine::IDENTITY);
        let params = json!({"moveH": 1, "copies": copies});
        nested.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        let mut canvas_source = nested.clone();
        attach_projection(&mut canvas_source, PRINT_PLANE.to_array());
        let glyph = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(glyph), Arc::new(nested)]);
        define(&mut doc, "Artwork", art);
        let mut placed = instance(&mut doc, "Projected", "Artwork", Affine::IDENTITY);
        attach_projection(&mut placed, PRINT_PLANE.to_array());
        insert(&mut doc, placed);
        let before = doc.clone();
        let result = outline_simulated_characters("file.print", &mut doc, 100);
        if result.is_ok() {
            let canvas = vectorcraft_render::effects::reshape(Some(&before), &canvas_source, Some(&chip)).unwrap();
            let got = named(&doc.layers[0], "Nested").expect("the printed symbol art");
            assert_eq!(subpaths(got), subpaths(&canvas), "the printed symbol has the canvas's copies");
            assert_eq!(subpaths(&canvas) > subpaths(&chip), copies > 0);
        }
        (result, doc == before)
    };
    assert!(matches!(printed(0), (Ok(()), false)));
    assert!(matches!(printed(4), (Ok(()), false)));
    let (result, unchanged) = printed(200);
    let error = result.unwrap_err().to_string();
    assert!(error.contains("print artwork limit"), "{error}");
    assert!(unchanged, "the refusal leaves the document unchanged");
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

/// The geometry effect of a group in an envelope with Distort Appearance is in the art that the
/// envelope bends, and is not left on the bent art.
#[test]
fn simulated_character_outlines_distort_the_effects_of_groups_in_envelopes() {
    let live_effects = |distort| {
        let mut doc = Document::new(300.0, 100.0);
        let square = patch(&mut doc, "Square", Color::BLACK, Rect::new(10.0, 10.0, 190.0, 70.0));
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(square)]);
        group.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.zigZag".into(),
            params: json!({"size": 5, "ridges": 10}),
            visible: true,
        });
        let mut envelope = print_envelope(&mut doc, vec![Arc::new(group)], 55.0);
        if let NodeKind::Envelope { options, .. } = &mut envelope.kind {
            options.distort_appearance = distort;
        }
        let companion = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(envelope)]);
        define(&mut doc, "Artwork", art);
        let placed = effected_print_instance(&mut doc, Affine::IDENTITY);
        insert(&mut doc, placed);
        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        let mut live = 0;
        doc.layers[0].walk(&mut |node| live += node.appearance.effects.iter().filter(|e| e.id == "distort.zigZag").count());
        live
    };
    assert_eq!(live_effects(true), 0, "Distort Appearance bends the group's Zig Zag with the art");
    assert!(live_effects(false) > 0, "without Distort Appearance the effect applies to the bent art");
}

/// The tiles of a pattern fill in a symbol instance in perspective, in an envelope that bends pattern fills,
/// print where the canvas draws them.
#[test]
fn simulated_character_outlines_bend_the_pattern_tiles_of_a_projected_instance_where_the_canvas_does() {
    use vectorcraft_doc::PatternDef;
    use vectorcraft_doc::pattern::pattern_paint;
    use vectorcraft_render::effects;

    /// The boxes of the painted tiles in `n`, where the geometry effects on them and on the groups around
    /// them put them.
    fn motifs(doc: &Document, n: &Node) -> Vec<Rect> {
        if let Some(children) = n.children() {
            let drawn = effects::evaluate_container(Some(doc), n);
            let members = drawn.as_ref().and_then(Node::children).unwrap_or(children);
            return members.iter().flat_map(|c| motifs(doc, c)).collect();
        }
        let painted = n.appearance.fill().is_some_and(|fill| !fill.paint.is_none());
        if !painted || n.name.as_deref() != Some("Motif") {
            return vec![];
        }
        let moved = effects::bake_appearance(Some(doc), n);
        vec![moved.as_ref().unwrap_or(n).geometric_bounds().expect("the box of a tile")]
    }
    let mut doc = Document::new(300.0, 100.0);
    let motif = patch(&mut doc, "Motif", Color::BLACK, Rect::new(0.0, 0.0, 3.0, 3.0));
    let mut pattern = PatternDef::new("Tiles", vec![Arc::new(motif)]);
    pattern.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    doc.patterns.push(pattern);
    let mut patterned = patch(&mut doc, "Patterned", Color::BLACK, Rect::new(20.0, 20.0, 60.0, 60.0));
    patterned.appearance = Appearance::basic(pattern_paint("Tiles"), Paint::None, 0.0).into();
    define(&mut doc, "Chip", patterned);
    let mut placed_chip = instance(&mut doc, "Chip instance", "Chip", Affine::IDENTITY);
    attach_projection(&mut placed_chip, Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.005, 0.0, 1.0]]).to_array());
    let mut envelope = print_envelope(&mut doc, vec![Arc::new(placed_chip)], 55.0);
    if let NodeKind::Envelope { options, .. } = &mut envelope.kind {
        (options.distort_appearance, options.distort_pattern_fills) = (true, true);
    }
    let shown = motifs(&doc, &effects::expanded_live_group(Some(&doc), &envelope));
    let companion = text(&mut doc, true, &[]);
    let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(envelope)]);
    define(&mut doc, "Artwork", art);
    let placed = effected_print_instance(&mut doc, Affine::IDENTITY);
    insert(&mut doc, placed);

    outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
    let printed = motifs(&doc, &doc.layers[0]);
    assert!(shown.len() > 9, "the fill has more than one row of tiles: {shown:?}");
    assert_eq!(printed.len(), shown.len());
    // The effect on the placed artwork's fill moves the tiles 3 pt to the right.
    for (printed, shown) in printed.iter().zip(&shown) {
        let off = [printed.x0 - 3.0 - shown.x0, printed.y0 - shown.y0, printed.x1 - 3.0 - shown.x1, printed.y1 - shown.y1];
        assert!(off.iter().all(|d| d.abs() < 0.05), "{printed:?} in print, {shown:?} on the canvas");
    }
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

/// The frame of the type that [`crop_marked_text`] makes.
const CROP_MARKED_FRAME: Rect = Rect::new(10.0, 10.0, 180.0, 90.0);

/// Area type whose frame only Crop Marks draw.
fn crop_marked_text(doc: &mut Document, overprints: bool) -> Node {
    use vectorcraft_doc::{Effect, TextKind};

    let mut framed = text(doc, overprints, &[]);
    let NodeKind::Text(t) = &mut framed.kind else { panic!("expected text") };
    t.xf = Affine::IDENTITY;
    t.kind = TextKind::Area { frame: shapes::rectangle(CROP_MARKED_FRAME) };
    let marks = Effect { id: vectorcraft_render::effects::CROP_MARKS.into(), params: json!({}), visible: true };
    t.type_path_paint = Some(Box::new(Appearance { effects: vec![marks], ..Default::default() }));
    framed
}

/// Print takes framed type with a few copies, each with a shadow, and reports the artwork limit for type
/// whose copies pass it, after a part of them, in the document and in the art of an instance whose fill
/// has an effect.
#[test]
fn simulated_character_outlines_limit_the_copies_of_marked_type() {
    use vectorcraft_doc::Effect;

    for in_instance in [false, true] {
        // The result, whether the document is unchanged, and how many objects the effects reserved.
        let print = |copies: u32, remaining: usize| {
            let mut doc = Document::new(2000.0, 200.0);
            let mut framed = crop_marked_text(&mut doc, true);
            let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
            framed.appearance.effects =
                vec![effect("stylize.dropShadow", json!({})), effect("distort.transform", json!({"moveH": 1, "copies": copies}))];
            if in_instance {
                define(&mut doc, "Framed", framed);
                framed = instance(&mut doc, "Copies", "Framed", Affine::IDENTITY);
                let mut fill = vectorcraft_doc::FillLayer::new(Paint::None);
                fill.effects.push(effect("distort.transform", json!({"moveH": 3})));
                framed.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(fill));
            }
            insert(&mut doc, framed);
            let before = doc.clone();
            let around = 1_000_000;
            let mut left = around;
            let printed = vectorcraft_doc::live::with_placement_work(&mut left, || {
                (outline_simulated_characters("file.print", &mut doc, remaining).map_err(|error| error.to_string()), 0)
            });
            let (printed, _) = printed.expect("the limit around print takes all of this work");
            (printed, doc == before, around - left)
        };
        let (printed, unchanged, reserved) = print(3, 1_000);
        assert_eq!((printed, unchanged), (Ok(()), false), "in an instance: {in_instance}: outlined");
        // Each copy holds at least one object.
        assert!(reserved >= 3, "in an instance: {in_instance}: {reserved} objects reserved for three copies");
        let (printed, unchanged, reserved) = print(1000, 100);
        assert!(printed.is_err_and(|error| error.contains("print artwork limit")), "in an instance: {in_instance}");
        assert!(unchanged, "in an instance: {in_instance}: the refused document stays as it was");
        // Copies that cannot fit are refused before the first one is made, or after a part of them.
        assert!(reserved < 1000, "in an instance: {in_instance}: {reserved} objects reserved for 1,000 copies");
    }
}

/// `n` with the fills and effects of the groups in it as art.
fn painted_groups(doc: &Document, n: &Node) -> Node {
    let mut art = vectorcraft_render::effects::evaluate_container(Some(doc), n).unwrap_or_else(|| n.clone());
    for c in art.children_mut().into_iter().flatten() {
        *c = Arc::new(painted_groups(doc, c));
    }
    art
}

/// The number of marked frames in what `doc` prints, and the bounds of the paths that `fill` paints, with
/// the fills and effects of the groups in it as art.
fn printed_marks_and_fills(doc: &mut Document, fill: &Paint) -> (usize, Vec<Rect>) {
    use vectorcraft_render::effects;

    outline_simulated_characters("file.print", doc, 100_000).unwrap();
    let (mut marked, mut fills) = (0, vec![]);
    painted_groups(doc, &doc.layers[0]).walk(&mut |n| {
        let Some(path) = n.path_data() else { return };
        marked += usize::from(effects::has_crop_marks(n));
        if n.appearance.fill().is_some_and(|own| own.paint == *fill) {
            fills.extend(path.bounds());
        }
    });
    (marked, fills)
}

/// The fill of a group in symbol art paints the letters of area type in it, or the region that they clip
/// to, and not the frame that only Crop Marks draw. The frame keeps its marks, in clipping pieces that do
/// not overlap too, but for clipping type without characters. The art of a repeat has a frame in each of
/// its nine copies, and a repeat that stays live holds the one that it copies.
#[test]
fn simulated_character_outlines_leave_marked_type_frames_out_of_group_fills() {
    use vectorcraft_doc::{Effect, RepeatSpec};

    fn clip(doc: &mut Document, framed: Node) -> Node {
        let clipped = patch(doc, "Clipped art", Color::BLACK, CROP_MARKED_FRAME);
        let mut clip = Node::group(doc.alloc_id(), vec![Arc::new(framed), Arc::new(clipped)]);
        clip.set_clips(true);
        clip
    }
    // The type and a square far from it have no region in common to clip to.
    fn clip_apart(doc: &mut Document, framed: Node) -> Node {
        let far = patch(doc, "Far piece", Color::BLACK, CROP_MARKED_FRAME.with_origin((900.0, 900.0)));
        let mut pieces = Node::group(doc.alloc_id(), vec![Arc::new(framed), Arc::new(far)]);
        pieces.extras_mut().clip_pieces = true;
        pieces.extras_mut().clip_intersect = true;
        clip(doc, pieces)
    }
    fn empty_clip(doc: &mut Document, mut framed: Node) -> Node {
        let NodeKind::Text(t) = &mut framed.kind else { panic!("expected text") };
        t.runs.clear();
        clip(doc, framed)
    }
    fn blend(doc: &mut Document, framed: Node) -> Node {
        Node::new(doc.alloc_id(), NodeKind::Blend { children: vec![Arc::new(framed)], spec: Default::default() })
    }
    fn effected_blend(doc: &mut Document, framed: Node, id: &str, params: Value) -> Node {
        let mut blend = blend(doc, framed);
        blend.appearance.effects.push(Effect { id: id.into(), params, visible: true });
        blend
    }
    fn moved_blend(doc: &mut Document, framed: Node) -> Node {
        effected_blend(doc, framed, "distort.transform", json!({"moveH": 5}))
    }
    fn shadowed_blend(doc: &mut Document, framed: Node) -> Node {
        effected_blend(doc, framed, "stylize.dropShadow", json!({}))
    }
    fn repeat(doc: &mut Document, framed: Node) -> Node {
        Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(framed)], 0.0, 0.0)))
    }
    fn plain(_: &mut Document, framed: Node) -> Node {
        framed
    }
    fn inline(doc: &mut Document, framed: Node) -> Node {
        define(doc, "Inline type", framed);
        text(doc, false, &["Inline type"])
    }
    type Member = fn(&mut Document, Node) -> Node;

    // The member of the filled group, whether the instance's fill has an effect, whether the fill has
    // nothing to paint, and how many marked frames print.
    let cases: [(&str, Member, bool, bool, usize); _] = [
        ("clipping type", clip, true, false, 1),
        ("clipping type without characters", empty_clip, true, true, 0),
        ("type in a transformed blend", moved_blend, true, false, 1),
        ("type in a blend with a shadow", shadowed_blend, true, false, 1),
        ("type in a blend", blend, true, false, 1),
        ("type", plain, true, false, 1),
        ("type in an instance without effects", plain, false, false, 1),
        ("type in an inline graphic", inline, false, false, 1),
        ("clipping pieces without a region", clip_apart, true, true, 1),
        ("clipping pieces without a region in an instance without effects", clip_apart, false, true, 1),
        ("type in a repeat", repeat, true, false, 9),
        // The repeat copies the one frame in it.
        ("type in a repeat that stays live", repeat, false, false, 1),
    ];
    let blue = Paint::solid(Color::cmyk(1.0, 1.0, 0.0, 0.0));
    for (what, member, effected, empty, marks) in cases {
        let mut doc = Document::new(300.0, 100.0);
        let framed = crop_marked_text(&mut doc, false);
        let member = member(&mut doc, framed);
        let mut filled = Node::group(doc.alloc_id(), vec![Arc::new(member)]);
        filled.appearance = Appearance::basic(blue.clone(), Paint::None, 0.0).into();
        // A separate overprinting text object makes the instance enter the outline pass.
        let companion = text(&mut doc, true, &[]);
        let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(filled)]);
        define(&mut doc, "Artwork", art);
        let placed =
            if effected { effected_print_instance(&mut doc, Affine::IDENTITY) } else { instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY) };
        insert(&mut doc, placed);

        let (marked, fills) = printed_marks_and_fills(&mut doc, &blue);
        assert_eq!(marked, marks, "{what}: the marked frames");
        assert_eq!(fills.is_empty(), empty, "{what}: the fill paints the letters: {fills:?}");
        for fill in fills {
            assert!(fill.width() < CROP_MARKED_FRAME.width() / 2.0, "{what}: the fill does not paint the frame: {fill:?}");
        }
    }
}

/// Outlining keeps the frame that only Crop Marks draw beside the letters, for type directly in the
/// document and in symbol art. The fill of a group around the type does not paint the frame. A Pathfinder
/// effect around the type leaves the frame out.
#[test]
fn simulated_character_outlines_keep_marked_type_frames_beside_the_letters() {
    use vectorcraft_doc::Effect;

    let blue = Paint::solid(Color::cmyk(1.0, 1.0, 0.0, 0.0));
    let filled = Appearance::basic(blue.clone(), Paint::None, 0.0);
    let pathfinder = Appearance { effects: vec![Effect { id: "pathfinder.add".into(), params: json!({}), visible: true }], ..Default::default() };
    let cases = [
        ("type in the document", false, Appearance::default(), 1),
        ("type in a filled group in the document", false, filled, 1),
        ("type in a Pathfinder group in the document", false, pathfinder.clone(), 0),
        ("type in a symbol", true, Appearance::default(), 1),
        ("type in a Pathfinder group in a symbol", true, pathfinder, 0),
    ];
    for (what, in_symbol, look, marks) in cases {
        let mut doc = Document::new(300.0, 100.0);
        let framed = crop_marked_text(&mut doc, true);
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(framed)]);
        group.appearance = look.into();
        if in_symbol {
            define(&mut doc, "Artwork", group);
            group = instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY);
        }
        insert(&mut doc, group);

        let (marked, fills) = printed_marks_and_fills(&mut doc, &blue);
        assert_eq!(marked, marks, "{what}: the marked frames");
        for fill in fills {
            assert!(fill.width() < CROP_MARKED_FRAME.width() / 2.0, "{what}: the fill does not paint the frame: {fill:?}");
        }
        assert!(!doc.any_node(|n| matches!(n.kind, NodeKind::Text(_))) || in_symbol, "{what}: the letters are outlines");
    }
}

/// In a filled group in the document, the type of a blend's two keys and three steps keeps its marked frame,
/// as on the canvas, also with a geometry effect of a group around the filled group.
#[test]
fn simulated_character_outlines_keep_marks_of_blends_in_filled_groups() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Effect};

    let blue = Paint::solid(Color::cmyk(1.0, 1.0, 0.0, 0.0));
    let moved = Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true };
    let cases = [
        ("a plain group", vec![], false),
        ("a group with a Transform effect", vec![moved.clone()], false),
        ("a group with a Transform effect in a filled group", vec![moved], true),
    ];
    for (what, effects, in_filled) in cases {
        let mut doc = Document::new(300.0, 100.0);
        let keys = [(); 2].map(|()| Arc::new(crop_marked_text(&mut doc, true)));
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
        let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys.into(), spec });
        let mut filled = Node::group(doc.alloc_id(), vec![Arc::new(blend)]);
        filled.appearance = Appearance::basic(blue.clone(), Paint::None, 0.0).into();
        let mut around = Node::group(doc.alloc_id(), vec![Arc::new(filled)]);
        around.appearance.effects = effects;
        if in_filled {
            around = Node::group(doc.alloc_id(), vec![Arc::new(around)]);
            around.appearance = Appearance::basic(blue.clone(), Paint::None, 0.0).into();
        }
        insert(&mut doc, around);

        let (marked, fills) = printed_marks_and_fills(&mut doc, &blue);
        assert_eq!(marked, 5, "the marked frames in {what}");
        assert!(!fills.is_empty(), "the fill paints the letters in {what}");
        for fill in fills {
            assert!(fill.width() < CROP_MARKED_FRAME.width() / 2.0, "the fill does not paint the frame in {what}: {fill:?}");
        }
    }
}

/// The fill of a filled group becomes art with an id of its own, and its Transform effect with Random on
/// keeps the values that it takes by the id of the group.
#[test]
fn simulated_character_outlines_keep_random_transforms_of_group_fills() {
    use vectorcraft_doc::{Effect, random_transform::settle_own};

    let blue = Paint::solid(Color::cmyk(1.0, 1.0, 0.0, 0.0));
    let mut doc = Document::new(300.0, 100.0);
    let framed = crop_marked_text(&mut doc, true);
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(framed)]);
    group.appearance = Appearance::basic(blue.clone(), Paint::None, 0.0).into();
    let random = Effect { id: "distort.transform".into(), params: json!({"moveH": 50, "random": true}), visible: true };
    group.appearance.fill_mut().unwrap().effects.push(random.clone());
    let mut settled = group.clone();
    settle_own(&mut settled);
    let expected = settled.appearance.fill().unwrap().effects.clone();
    assert_ne!(expected, vec![random], "the effect takes values by the id of the group");
    insert(&mut doc, group);

    outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
    let mut fills = vec![];
    doc.layers[0].walk(&mut |n| {
        if let Some(fill) = n.appearance.fill().filter(|fill| n.path_data().is_some() && fill.paint == blue) {
            fills.push(fill.effects.clone());
        }
    });
    assert_eq!(fills, vec![expected; fills.len().max(1)]);
}

/// The copies that a Transform effect makes of type with a marked frame count toward the artwork limit.
/// Without room for them print is refused, and the document stays as it is.
#[test]
fn simulated_character_outlines_count_the_copies_of_marked_type() {
    use vectorcraft_doc::Effect;

    let fixture = |copies: u32| {
        let mut doc = Document::new(300.0, 100.0);
        let mut framed = crop_marked_text(&mut doc, true);
        framed.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 1, "copies": copies}), visible: true });
        insert(&mut doc, framed);
        doc
    };
    outline_simulated_characters("file.print", &mut fixture(2), 200).unwrap();
    let mut doc = fixture(300);
    let before = doc.clone();
    let error = outline_simulated_characters("file.print", &mut doc, 200).unwrap_err();
    assert!(error.to_string().contains("print artwork limit"), "{error}");
    assert!(doc == before, "a refused print leaves the artwork intact");
}

/// A patch that a Transform effect with Random on turns by a share of 40 degrees.
fn randomly_turned(doc: &mut Document, name: &str) -> Node {
    use vectorcraft_doc::Effect;

    let mut node = patch(doc, name, Color::BLACK, Rect::new(0.0, 0.0, 12.0, 12.0));
    node.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"rotate": 40, "random": true}), visible: true });
    node
}

/// The names of the objects in `node`, its opacity masks, the steps of its blends and the copies of its
/// repeats that a Transform effect turns, each with the angle it draws at.
fn drawn_turns(node: &Node) -> Vec<(Option<String>, f64)> {
    use vectorcraft_doc::{live, random_transform::settle_own};

    if live::is_live(node) {
        return live::expand_live_hooks(node, live::Hooks::default()).iter().flat_map(drawn_turns).collect();
    }
    let mut settled = node.clone();
    settle_own(&mut settled);
    let effects = settled.appearance.effects.iter();
    let mut turns: Vec<_> = effects.filter_map(|e| Some((node.name.clone(), e.params.get("rotate")?.as_f64()?))).collect();
    if let Some(mask) = &node.extras().mask {
        turns.extend(drawn_turns(&mask.art));
    }
    for child in node.children().into_iter().flatten() {
        turns.extend(drawn_turns(child));
    }
    turns
}

/// Outlined type and symbol instances get new ids. The Transform effects with Random on in their art, in
/// opacity masks, on the keys and steps of a blend and in the copies of a repeat keep the angles that they
/// had.
#[test]
fn simulated_character_outlines_keep_random_transforms_in_masks_and_blends() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, OpacityMask, RepeatSpec};

    fn masked(doc: &mut Document, node: Node, name: &str) -> Node {
        let art = randomly_turned(doc, name);
        node.with_mask(Some(Box::new(OpacityMask::new(art, false))))
    }

    let mut doc = Document::new(300.0, 100.0);
    let letters = text(&mut doc, true, &[]);
    let plain = randomly_turned(&mut doc, "Plain");
    let covered = patch(&mut doc, "Covered", Color::BLACK, Rect::new(20.0, 0.0, 40.0, 20.0));
    let covered = masked(&mut doc, covered, "Mask art");
    let repeated = patch(&mut doc, "Repeated", Color::BLACK, Rect::new(20.0, 30.0, 40.0, 50.0));
    let repeated = masked(&mut doc, repeated, "Mask art in a repeat");
    let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(repeated)], 0.0, 0.0)));
    let keys = ["First key", "Second key"].map(|name| Arc::new(randomly_turned(&mut doc, name)));
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys.into(), spec });
    let art = Node::group(doc.alloc_id(), [letters, plain, covered, repeat, blend].map(Arc::new).into());
    let word = text(&mut doc, true, &[]);
    let word = masked(&mut doc, word, "Mask art of type");

    let mut expected = drawn_turns(&art);
    expected.extend(drawn_turns(&word));
    assert_eq!(expected.len(), 15, "a plain object, two masks, nine in the repeat, two keys and a step: {expected:?}");
    define(&mut doc, "Artwork", art);
    let placed = instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY);
    insert(&mut doc, placed);
    insert(&mut doc, word);

    outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
    assert_eq!(drawn_turns(&doc.layers[0]), expected);
}

/// A blend that has a Transform effect with Random on in a key stays live in outlined symbol art when it is
/// fully transparent, so its steps take none of the room for print artwork. It becomes a group when it
/// draws, or when the fill of a group around it, in the symbol or around the instance, paints its shapes.
#[test]
fn simulated_character_outlines_keep_transparent_blends_live_unless_they_give_a_shape() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Filled {
        Nothing,
        InSymbol,
        AroundInstance,
    }
    let fixture = |blend_opacity: f32, group_opacity: f32, filled: Filled| {
        let mut doc = Document::new(300.0, 100.0);
        let letters = text(&mut doc, true, &[]);
        let keys = ["First key", "Second key"].map(|name| Arc::new(randomly_turned(&mut doc, name)));
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(400), ..Default::default() });
        let mut blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys.into(), spec });
        blend.opacity = blend_opacity;
        let mut around = Node::group(doc.alloc_id(), vec![Arc::new(blend)]);
        around.opacity = group_opacity;
        let mut art = Node::group(doc.alloc_id(), vec![Arc::new(letters), Arc::new(around)]);
        let blue = Appearance::basic(Paint::solid(Color::cmyk(1.0, 1.0, 0.0, 0.0)), Paint::None, 0.0);
        if filled == Filled::InSymbol {
            art.appearance = blue.clone().into();
        }
        define(&mut doc, "Artwork", art);
        let placed = instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY);
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(placed)]);
        if filled == Filled::AroundInstance {
            group.appearance = blue.into();
        }
        insert(&mut doc, group);
        doc
    };
    for (blend_opacity, group_opacity, filled, live) in [
        (0.0, 1.0, Filled::Nothing, 1),
        (1.0, 0.0, Filled::Nothing, 1),
        (0.5, 1.0, Filled::Nothing, 0),
        (0.0, 1.0, Filled::InSymbol, 0),
        (0.0, 1.0, Filled::AroundInstance, 0),
    ] {
        let what = format!("a blend at {blend_opacity} in a group at {group_opacity}, filled: {filled:?}");
        let mut doc = fixture(blend_opacity, group_opacity, filled);
        let fits = outline_simulated_characters("file.print", &mut doc.clone(), 300).is_ok();
        assert_eq!(fits, live == 1, "{what}: only a blend that stays live fits in the room");
        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        let mut blends = 0;
        doc.layers[0].walk(&mut |n| blends += usize::from(matches!(n.kind, NodeKind::Blend { .. })));
        assert_eq!(blends, live, "{what}");
    }
}

/// The steps of a blend show the members of its keys that are hidden or at 0% opacity, with the opacity masks
/// in them. The Transform effects with Random on in those masks keep the angles that they had.
#[test]
fn simulated_character_outlines_keep_random_transforms_in_masks_of_hidden_blend_members() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, OpacityMask};

    for (visible, opacity) in [(false, 1.0), (true, 0.0)] {
        let mut doc = Document::new(300.0, 100.0);
        let companion = text(&mut doc, true, &[]);
        // Type and a group do not morph into each other, so each step is a copy of the nearer one.
        let shown = text(&mut doc, false, &[]);
        let first = Node::group(doc.alloc_id(), vec![Arc::new(shown)]);
        let covered = patch(&mut doc, "Covered", Color::BLACK, Rect::new(60.0, 10.0, 80.0, 30.0));
        let covered = covered.with_mask(Some(Box::new(OpacityMask::new(randomly_turned(&mut doc, "Mask art"), false))));
        let mut unseen = Node::group(doc.alloc_id(), vec![Arc::new(covered)]);
        (unseen.visible, unseen.opacity) = (visible, opacity);
        let second = Node::group(doc.alloc_id(), vec![Arc::new(unseen)]);
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(2), ..Default::default() });
        let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: vec![Arc::new(first), Arc::new(second)], spec });
        let expected = drawn_turns(&blend);
        assert_eq!(expected.len(), 2, "the mask in the key and the one in the step nearer to it: {expected:?}");
        let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(blend)]);
        define(&mut doc, "Artwork", art);
        let placed = instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY);
        insert(&mut doc, placed);

        outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
        assert_eq!(drawn_turns(&doc.layers[0]), expected, "visible: {visible}, opacity: {opacity}");
    }
}

/// A blend at 0% opacity beside outlined type, also in an opacity mask, prints nothing, so its steps do not
/// count toward the print artwork limit. In a knockout group it removes what is below, unless its knockout
/// shape follows its opacity, and its steps count as those of a visible blend do.
#[test]
fn simulated_character_outlines_do_not_expand_transparent_blends_with_random_keys() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Knockout, OpacityMask};

    // The opacity of the blend, the knockout of the group around it, whether its knockout shape follows its
    // opacity, whether it is in an opacity mask instead, and whether its steps count.
    let cases = [
        (0.0, Knockout::Neutral, false, false, false),
        (0.5, Knockout::Neutral, false, false, true),
        (0.0, Knockout::On, false, false, true),
        (0.0, Knockout::On, true, false, false),
        (0.0, Knockout::Neutral, false, true, false),
        (0.5, Knockout::Neutral, false, true, true),
    ];
    for (opacity, knockout, follows, masking, counts) in cases {
        let mut doc = Document::new(300.0, 100.0);
        let letters = text(&mut doc, true, &[]);
        let keys = ["First key", "Second key"].map(|name| Arc::new(randomly_turned(&mut doc, name)));
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(400), ..Default::default() });
        let mut blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys.into(), spec });
        (blend.opacity, blend.knockout_shape) = (opacity, follows);
        let beside = if masking {
            let covered = patch(&mut doc, "Covered", Color::BLACK, Rect::new(60.0, 10.0, 80.0, 30.0));
            covered.with_mask(Some(Box::new(OpacityMask::new(blend, false))))
        } else {
            blend
        };
        let mut art = Node::group(doc.alloc_id(), vec![Arc::new(letters), Arc::new(beside)]);
        art.knockout = knockout;
        define(&mut doc, "Artwork", art);
        let placed = instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY);
        insert(&mut doc, placed);

        let result = outline_simulated_characters("file.print", &mut doc, 200);
        let case = format!("opacity {opacity}, {knockout:?}, follows its opacity: {follows}, in a mask: {masking}");
        if counts {
            let error = result.unwrap_err();
            assert!(error.to_string().contains("print artwork limit"), "{case}: {error}");
        } else {
            result.unwrap_or_else(|error| panic!("{case}: {error}"));
            let mut type_left = false;
            doc.layers[0].walk(&mut |n| type_left |= matches!(n.kind, NodeKind::Text(_)));
            assert!(!type_left, "{case}: the type is outlined");
        }
    }
}

/// Print makes a group of the keys and steps of a blend that has a Transform effect with Random on in a
/// key. The marks of the type of the keys and the steps stay apart from its shapes, and the fill of a group
/// around the blend does not paint the frames.
#[test]
fn simulated_character_outlines_keep_the_marks_of_steps_of_converted_blends_apart() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    let blue = Paint::solid(Color::cmyk(1.0, 1.0, 0.0, 0.0));
    let mut doc = Document::new(300.0, 100.0);
    let companion = text(&mut doc, true, &[]);
    let keys = [(); 2].map(|()| {
        let members = vec![Arc::new(randomly_turned(&mut doc, "Turned")), Arc::new(crop_marked_text(&mut doc, false))];
        Arc::new(Node::group(doc.alloc_id(), members))
    });
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
    let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys.into(), spec });
    let mut filled = Node::group(doc.alloc_id(), vec![Arc::new(blend)]);
    filled.appearance = Appearance::basic(blue.clone(), Paint::None, 0.0).into();
    let art = Node::group(doc.alloc_id(), vec![Arc::new(companion), Arc::new(filled)]);
    define(&mut doc, "Artwork", art);
    let placed = instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY);
    insert(&mut doc, placed);

    let (_, fills) = printed_marks_and_fills(&mut doc, &blue);
    let (mut blends, mut type_kept, mut marked) = (0, 0, 0);
    doc.layers[0].walk(&mut |n| {
        blends += usize::from(matches!(n.kind, NodeKind::Blend { .. }));
        // The type of the blend prints no simulated ink, so it is not outlined.
        if let NodeKind::Text(t) = &n.kind {
            type_kept += 1;
            marked += usize::from(t.type_path_paint.as_ref().is_some_and(|look| look.has_crop_marks()));
        }
    });
    assert_eq!((blends, type_kept, marked), (0, 5, 5), "the blend is a group of its keys and steps, whose type has its marks");
    assert!(!fills.is_empty(), "the fill paints the letters");
    for fill in fills {
        assert!(fill.width() < CROP_MARKED_FRAME.width() / 2.0, "the fill does not paint the frame: {fill:?}");
    }
}

/// The same inline graphic in the clipping type of two filled groups prints as pieces with ids of their
/// own, and its Transform effect with Random on keeps the angle that it had.
#[test]
fn simulated_character_outlines_give_inline_graphics_in_clipping_type_their_own_ids() {
    let mut doc = Document::new(300.0, 100.0);
    let chip = randomly_turned(&mut doc, "Chip art");
    let turn = drawn_turns(&chip).remove(0);
    define(&mut doc, "Chip", chip);
    for _ in 0..2 {
        let mut clip = stroked_type_clip(&mut doc, &Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)));
        let mask = Arc::make_mut(&mut clip.children_mut().unwrap()[0]);
        let NodeKind::Text(t) = &mut mask.kind else { panic!("expected text") };
        t.runs.push(TextRun::inline(InlineArt::new("Chip"), CharStyle { fill: Paint::None, ..Default::default() }));
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(clip)]);
        group.appearance = Appearance::basic(Paint::solid(Color::cmyk(1.0, 1.0, 0.0, 0.0)), Paint::None, 0.0).into();
        insert(&mut doc, group);
    }

    outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
    assert_eq!(drawn_turns(&doc.layers[0]), [turn.clone(), turn], "one chip for each clip group");
    let (mut ids, mut pieces) = (std::collections::HashSet::new(), 0);
    doc.layers[0].walk(&mut |n| {
        ids.insert(n.id);
        pieces += 1;
    });
    assert_eq!(ids.len(), pieces, "each piece has an id of its own");
}

/// The fill of a group or layer in the document paints the region that clipping type in it clips to, and
/// not the frame and the character strokes that the type paints beside its clip group. It paints nothing for
/// symbol instances, as on the canvas, except for those that an envelope around the group bends. The outlines
/// have ids of their own.
#[test]
fn simulated_character_outlines_leave_the_paint_of_clipping_type_out_of_group_fills() {
    use vectorcraft_doc::{Effect, RepeatSpec};

    fn blue() -> Paint {
        Paint::solid(Color::cmyk(1.0, 1.0, 0.0, 0.0))
    }
    fn stroked_clip(doc: &mut Document) -> Node {
        let mut clip = stroked_type_clip(doc, &Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)));
        let mask = Arc::make_mut(&mut clip.children_mut().unwrap()[0]);
        let NodeKind::Text(t) = &mut mask.kind else { panic!("expected text") };
        t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        clip
    }
    fn filled(doc: &mut Document, members: Vec<Node>) -> Node {
        let mut group = Node::group(doc.alloc_id(), members.into_iter().map(Arc::new).collect());
        group.appearance = Appearance::basic(blue(), Paint::None, 0.0).into();
        group
    }
    fn repeat(doc: &mut Document, member: Node) -> Node {
        Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(member)], 0.0, 0.0)))
    }
    fn in_group(doc: &mut Document) -> Node {
        let clip = stroked_clip(doc);
        filled(doc, vec![clip])
    }
    fn in_layer(doc: &mut Document) -> Node {
        Arc::make_mut(&mut doc.layers[0]).appearance = Appearance::basic(blue(), Paint::None, 0.0).into();
        stroked_clip(doc)
    }
    fn in_instances(doc: &mut Document) -> Node {
        let clip = stroked_clip(doc);
        define(doc, "Clip symbol", clip);
        let placed = ["First", "Second"].map(|name| instance(doc, name, "Clip symbol", Affine::IDENTITY));
        filled(doc, placed.into())
    }
    fn in_repeated_group(doc: &mut Document) -> Node {
        let group = in_group(doc);
        repeat(doc, group)
    }
    fn in_repeated_moved_group(doc: &mut Document) -> Node {
        let mut group = in_group(doc);
        group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });
        repeat(doc, group)
    }
    fn in_envelope(doc: &mut Document) -> Node {
        let group = in_group(doc);
        print_envelope(doc, vec![Arc::new(group)], 55.0)
    }
    fn clip_instance(doc: &mut Document) -> Node {
        let clip = stroked_clip(doc);
        define(doc, "Clip symbol", clip);
        instance(doc, "First", "Clip symbol", Affine::IDENTITY)
    }
    fn in_bent_instance(doc: &mut Document) -> Node {
        let placed = clip_instance(doc);
        let bent = print_envelope(doc, vec![Arc::new(placed)], 55.0);
        filled(doc, vec![bent])
    }
    fn in_bent_group_of_an_instance(doc: &mut Document) -> Node {
        let placed = clip_instance(doc);
        let group = filled(doc, vec![placed]);
        print_envelope(doc, vec![Arc::new(group)], 55.0)
    }
    fn in_repeat(doc: &mut Document) -> Node {
        let clip = stroked_clip(doc);
        let copies = repeat(doc, clip);
        filled(doc, vec![copies])
    }
    type Art = fn(&mut Document) -> Node;

    // The art, and how many regions its fill paints.
    let cases: [(&str, Art, usize); _] = [
        ("a filled group", in_group, 1),
        ("a filled layer", in_layer, 1),
        ("symbol instances in a filled group", in_instances, 0),
        ("a filled group in a repeat", in_repeated_group, 1),
        ("a filled group with a Transform effect in a repeat", in_repeated_moved_group, 1),
        ("a filled group in an envelope", in_envelope, 1),
        ("a symbol instance in an envelope in a filled group", in_bent_instance, 0),
        ("a symbol instance in a filled group in an envelope", in_bent_group_of_an_instance, 1),
        ("a repeat in a filled group", in_repeat, 9),
    ];
    for (what, art, regions) in cases {
        let mut doc = Document::new(300.0, 100.0);
        let art = art(&mut doc);
        insert(&mut doc, art);

        let (_, fills) = printed_marks_and_fills(&mut doc, &blue());
        assert_eq!(fills.len(), regions, "{what}: the fill paints the region of each clip group: {fills:?}");
        for fill in fills {
            assert!(fill.width() < CROP_MARKED_FRAME.width() / 2.0, "{what}: the fill does not paint the frame: {fill:?}");
        }
        let (mut ids, mut pieces) = (std::collections::HashSet::new(), 0);
        doc.layers[0].walk(&mut |n| {
            ids.insert(n.id);
            pieces += 1;
        });
        assert_eq!(ids.len(), pieces, "{what}: each piece has an id of its own");
    }
}

/// A Transform effect that scales a group about the middle of its art.
fn halved_width() -> vectorcraft_doc::Effect {
    vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"scaleH": 50}), visible: true }
}

/// Are the sides of `a` and `b` at the same places?
fn same_sides(a: Rect, b: Rect) -> bool {
    (a.x0 - b.x0).abs() < 0.01 && (a.x1 - b.x1).abs() < 0.01
}

/// An effect of a group around a filled group with area type measures the letters and not the frame that only
/// Crop Marks draw: the letters print where they do without that frame, which keeps its marks.
#[test]
fn simulated_character_outlines_keep_marked_type_frames_out_of_effect_bounds() {
    let blue = Paint::solid(Color::cmyk(1.0, 1.0, 0.0, 0.0));
    for in_symbol in [false, true] {
        let [(marked, with), (_, without)] = [true, false].map(|framed| {
            let mut doc = Document::new(300.0, 100.0);
            let mut letters = crop_marked_text(&mut doc, true);
            if !framed {
                let NodeKind::Text(t) = &mut letters.kind else { panic!("expected text") };
                t.type_path_paint = None;
            }
            let mut filled = Node::group(doc.alloc_id(), vec![Arc::new(letters)]);
            filled.appearance = Appearance::basic(blue.clone(), Paint::None, 0.0).into();
            let mut around = Node::group(doc.alloc_id(), vec![Arc::new(filled)]);
            around.appearance.effects.push(halved_width());
            if in_symbol {
                define(&mut doc, "Artwork", around);
                around = instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY);
            }
            insert(&mut doc, around);
            printed_marks_and_fills(&mut doc, &blue)
        });
        assert_eq!(marked, 1, "in a symbol: {in_symbol}: the frame keeps its marks");
        assert!(!with.is_empty(), "in a symbol: {in_symbol}: the fill paints the letters");
        assert_eq!(with.len(), without.len(), "in a symbol: {in_symbol}");
        for (with, without) in with.into_iter().zip(without) {
            assert!(same_sides(with, without), "in a symbol: {in_symbol}: {with:?}, want {without:?}");
        }
    }
}

/// An effect on a clip group whose clipping type paints its frame, or on a group around it, measures the
/// region that the type clips to, also after an effect that copies it: that region prints where it does when
/// the frame has no paint.
#[test]
fn simulated_character_outlines_keep_the_frame_of_clipping_type_out_of_effect_bounds() {
    fn region(n: &Node) -> Option<Rect> {
        match n.clipping_path() {
            Some(clip) => clip.geometric_bounds(),
            None => n.children().into_iter().flatten().find_map(|c| region(c)),
        }
    }

    let copying = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"copies": 1, "moveV": 40}), visible: true };
    // Is the effect on the clip group, is that in a symbol, and does another effect copy it first?
    let cases = [(false, false, false), (false, true, false), (true, false, false), (true, true, false), (true, false, true), (true, true, true)];
    for (on_clip, in_symbol, copied) in cases {
        let what = format!("the effect on the clip group: {on_clip}, in a symbol: {in_symbol}, after a copy: {copied}");
        let [with, without] = [true, false].map(|framed| {
            let mut doc = Document::new(300.0, 100.0);
            let mut art = stroked_type_clip(&mut doc, &Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)));
            if framed {
                let NodeKind::Text(t) = &mut Arc::make_mut(&mut art.children_mut().unwrap()[0]).kind else { panic!("expected text") };
                t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
            }
            if !on_clip {
                art = Node::group(doc.alloc_id(), vec![Arc::new(art)]);
            }
            art.appearance.effects.extend(copied.then(|| copying.clone()));
            art.appearance.effects.push(halved_width());
            if in_symbol {
                define(&mut doc, "Artwork", art);
                art = instance(&mut doc, "Placed", "Artwork", Affine::IDENTITY);
            }
            insert(&mut doc, art);
            outline_simulated_characters("file.print", &mut doc, 100_000).unwrap();
            region(&painted_groups(&doc, &doc.layers[0])).expect("the type clips")
        });
        assert!(same_sides(with, without), "{what}: {with:?}, want {without:?}");
    }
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

/// Print as Bitmap renders the entire artboard before cropping the selected
/// tiles. A refusal in the later tile must count even though that tile alone
/// would have enough expansion allowance, and must not warn on the first tile.
#[test]
fn bitmap_placement_warning_uses_the_whole_bitmap_admissions_and_selected_tiles() {
    use crate::tests_links::{Folder, save, session, write};
    use vectorcraft_doc::NodeId;

    let dir = Folder::new("bitmap-placement-tile-scope");
    let leaf = dir.file("leaf.vectorcraft");
    let card = dir.file("card.vectorcraft");
    let mut leaf_art = Document::new(40.0, 20.0);
    let id = leaf_art.alloc_id();
    leaf_art
        .insert(
            Some(leaf_art.layers[0].id),
            0,
            Node::path(
                id,
                shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)),
                Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::None, 0.0),
            ),
        )
        .unwrap();
    write(&leaf, &vectorcraft_format::save_file(&leaf_art));
    let place = |s: &mut Session, path: &str| {
        let result = s.execute("file.place", &json!({"path": path, "at": [200, 150]})).unwrap();
        NodeId(result["ids"][0].as_u64().unwrap())
    };
    let mut nested = session();
    let id = place(&mut nested, &leaf);
    {
        let d = Arc::make_mut(&mut nested.doc_mut().unwrap().doc);
        let original = d.node(id).unwrap().clone();
        for i in 1..10 {
            let mut copy = original.clone();
            copy.id = d.alloc_id();
            d.insert(Some(d.layers[0].id), i, copy).unwrap();
        }
    }
    save(&mut nested, &card);

    let mut host = session();
    host.execute("file.new", &json!({"width": 1200, "height": 300})).unwrap();
    let id = place(&mut host, &card);
    {
        let d = Arc::make_mut(&mut host.doc_mut().unwrap().doc);
        let original = d.node(id).unwrap().clone();
        for i in 1..409 {
            let mut copy = original.clone();
            copy.id = d.alloc_id();
            d.insert(Some(d.layers[0].id), i, copy).unwrap();
        }
        // 4,090 admissions on tile 1 leave six for the ten on tile 2.
        let mut last = original;
        last.id = d.alloc_id();
        let NodeKind::PlacedDocument(p) = &mut last.kind else { panic!("expected placement") };
        p.xf = Affine::translate((700.0, 0.0)) * p.xf;
        d.insert(Some(d.layers[0].id), 409, last).unwrap();
    }

    let warning = crate::cmd::rasterfx::NESTED_PLACEMENT_LIMIT;
    let settings = json!({
        "scaling": "tileFull", "autoRotate": false,
        "advanced": {"printAsBitmap": true, "bitmapResolution": 72}
    });
    for ignore_artboards in [false, true] {
        if ignore_artboards {
            // At 72 ppi an artwork height of 300.25 pt becomes a 301-pixel
            // image. With artboards ignored, this changes the final sheet area.
            let d = Arc::make_mut(&mut host.doc_mut().unwrap().doc);
            let background = Node::path(
                d.alloc_id(),
                shapes::rectangle(Rect::new(0.0, 0.0, 1200.0, 300.25)),
                Appearance::basic(Paint::solid(Color::rgb8(220, 220, 220)), Paint::None, 0.0),
            );
            d.insert(Some(d.layers[0].id), 0, background).unwrap();
        }
        for (tile, expected) in [("1", 0), ("2", 1)] {
            let mut settings = settings.clone();
            settings["tileRange"] = json!(tile);
            if ignore_artboards {
                settings["artboards"] = json!("ignore");
            }
            let before = vectorcraft_render::refused_placed_expansions();
            let result = host.execute("file.print", &json!({"format": "pdf", "settings": settings})).unwrap();
            assert_ne!(vectorcraft_render::refused_placed_expansions(), before, "the whole bitmap reaches the placement limit");
            assert_eq!(result["pages"], 1);
            assert!(!result["dataBase64"].as_str().unwrap().is_empty());
            let count = result["warnings"].as_array().unwrap().iter().filter(|w| w.as_str() == Some(warning)).count();
            assert_eq!(count, expected, "tile {tile}, ignore artboards {ignore_artboards}: {}", result["warnings"]);
        }
    }
}
