//! Raster effects in PDF on every kind of object: groups, layers, type, images, symbol instances,
//! live objects and single fills and strokes are written with images of their shadows, glows and
//! blurs (no "left out" warning), and the PDF reads back looking like the canvas.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, Document, Effect, FillLayer, ImageBlob, ImageObject, LiveShape, Node, NodeKind, Symbol, TextObject,
};
use vectorcraft_render::{Rendered, Renderer, effects};

use crate::*;

fn shadow() -> Effect {
    Effect { id: "stylize.dropShadow".into(), params: json!({"x": 6.0, "y": 6.0, "blur": 3.0, "opacity": 75.0}), visible: true }
}

fn blur() -> Effect {
    Effect { id: "blur.gaussian".into(), params: json!({"radius": 3.0}), visible: true }
}

fn rect(d: &mut Document, r: Rect, fill: Color) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(fill), Paint::None, 0.0))
}

fn add(d: &mut Document, n: Node) {
    let l = d.layers[0].id;
    d.insert(Some(l), usize::MAX, n).unwrap();
}

fn with(mut n: Node, fx: Effect) -> Node {
    n.appearance.effects.push(fx);
    n
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbaImage::from_fn(w, h, |x, _| image::Rgba([(x * 255 / w) as u8, 60, 160, 255]));
    let mut out = Vec::new();
    {
        let __dyn: image::DynamicImage = image::DynamicImage::from(img);
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| out.extend_from_slice(&__b))
    }
    .unwrap();
    out
}

fn render(d: &Document) -> Rendered {
    Renderer::new().render_region(d, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true)
}

/// Mean difference of the colour channels of two renders, as a share of full scale.
fn mean_diff(a: &Rendered, b: &Rendered) -> f64 {
    let sum: u64 = a.pixels.iter().zip(&b.pixels).map(|(x, y)| x.abs_diff(*y) as u64).sum();
    sum as f64 / a.pixels.len() as f64 / 255.0
}

/// The PDF of `d` embeds images, warns about nothing and reads back within 2% of the canvas, much
/// closer than the art without its raster effects.
fn assert_written(what: &str, d: &Document) {
    let r = crate::cmd::rasterfx::export_pdf_with_report(d, &Default::default()).unwrap();
    assert!(r.warnings.is_empty(), "{what}: {:?}", r.warnings);
    assert!(String::from_utf8_lossy(&r.bytes).contains("/Subtype/Image"), "{what}: an image XObject");
    let canvas = render(d);
    let diff = mean_diff(&canvas, &render(&vectorcraft_pdf::import(&r.bytes).unwrap()));
    let mut plain = d.clone();
    for l in &mut plain.layers {
        crate::cmd::rasterfx::strip_raster(Arc::make_mut(l), true);
    }
    for s in &mut plain.symbols {
        crate::cmd::rasterfx::strip_raster(Arc::make_mut(&mut s.art), true);
    }
    let without = mean_diff(&canvas, &render(&plain));
    assert!(diff < 0.02 && diff < without / 4.0, "{what}: read back {:.2}% off ({:.2}% without the effects)", diff * 100.0, without * 100.0);
}

#[test]
fn raster_pass_keeps_layers_and_a_previously_generated_image() {
    use crate::cmd::rasterfx::{Holds, effect_image};

    let mut d = Document::new(200.0, 200.0);
    let art = rect(&mut d, Rect::new(40.0, 40.0, 80.0, 80.0), Color::rgb(1.0, 0.0, 0.0));
    let original_layer = Arc::clone(&d.layers[0]);
    let first = effect_image(&mut d, &art, Holds::Everything, 1.0, Default::default()).unwrap();
    let second = effect_image(&mut d, &first, Holds::Everything, 1.0, Default::default()).unwrap();

    assert_eq!(d.layers.len(), 1);
    assert!(Arc::ptr_eq(&d.layers[0], &original_layer));
    assert_eq!(d.images.len(), 2);

    add(&mut d, second);
    let rendered = render(&d);
    let at = (60 * rendered.width as usize + 60) * 4;
    let pixel = &rendered.pixels[at..at + 4];
    assert!(pixel[0] > 240 && pixel[1] < 15 && pixel[2] < 15, "the second pass still reads the first pass's image: {pixel:?}");
}

fn shadow_passes(d: &Document) -> usize {
    use crate::cmd::rasterfx::SHADOW_RENDER_PASSES;

    SHADOW_RENDER_PASSES.with(|count| count.set(0));
    let pdf = crate::cmd::rasterfx::export_pdf(d, &Default::default()).unwrap();
    assert!(pdf.starts_with(b"%PDF-"));
    SHADOW_RENDER_PASSES.with(std::cell::Cell::get)
}

#[test]
fn pdf_reuses_isolated_shadows_of_integrally_translated_rectangles() {
    let mut d = Document::new(240.0, 100.0);
    for x in [10.0, 60.0, 110.0, 160.0] {
        let n = rect(&mut d, Rect::new(x, 10.0, x + 24.0, 34.0), Color::rgb(0.25, 0.5, 0.75));
        add(&mut d, with(n, shadow()));
    }
    assert_eq!(shadow_passes(&d), 1);
    d.raster_effects_ppi = 300.0;
    assert_eq!(shadow_passes(&d), 4);
}

fn live_rectangle_shadow_passes(radius: f64) -> usize {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 240, "height": 100})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#4080BF", "defaultsOnly": true})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "defaultsOnly": true})).unwrap();
    let ids = [10, 60, 110, 160].map(|x| {
        let mut params = json!({"x": x, "y": 10, "width": 24, "height": 24});
        if radius > 0.0 {
            params["radius"] = json!(radius);
        }
        let result = s.execute("shape.rectangle", &params).unwrap();
        result["id"].as_u64().unwrap()
    });
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "item": null, "ids": ids, "params": shadow().params})).unwrap();

    let d = &s.doc().unwrap().doc;
    for id in ids {
        let node = d.node(NodeId(id)).unwrap();
        let NodeKind::Path { live: Some(live), .. } = &node.kind else { panic!("expected a live rectangle") };
        assert!(matches!(live.as_ref(), LiveShape::Rectangle { radii, .. } if radii == &[radius; 4]));
    }
    shadow_passes(d)
}

#[test]
fn pdf_reuses_shadows_of_live_square_rectangles() {
    assert_eq!(live_rectangle_shadow_passes(0.0), 1);
}

#[test]
fn pdf_does_not_reuse_shadows_of_live_rounded_rectangles() {
    assert_eq!(live_rectangle_shadow_passes(4.0), 4);
}

#[test]
fn pdf_does_not_reuse_isolated_shadows_across_colors_phases_or_effects() {
    let mut d = Document::new(340.0, 100.0);
    for (x, fill, blur) in [
        (10.0, Color::rgb(0.25, 0.5, 0.75), 3.0),
        (60.0, Color::rgb(0.75, 0.5, 0.25), 3.0),
        (110.5, Color::rgb(0.25, 0.5, 0.75), 3.0),
        (160.0, Color::rgb(0.25, 0.5, 0.75), 3.0),
        (210.0, Color::rgb(0.25, 0.5, 0.75), 4.0),
    ] {
        let n = rect(&mut d, Rect::new(x, 10.0, x + 24.0, 34.0), fill);
        let mut effect = shadow();
        effect.params["blur"] = json!(blur);
        add(&mut d, with(n, effect));
    }
    let n = rect(&mut d, Rect::new(260.0, 10.0, 284.0, 34.0), Color::rgb(0.25, 0.5, 0.75));
    let mut effect = shadow();
    effect.params["color"] = json!("#B23F1F");
    effect.params["shade"] = json!("color");
    add(&mut d, with(n, effect));
    assert_eq!(shadow_passes(&d), 5);
}

#[test]
fn groups_layers_type_images_and_symbols_keep_their_raster_effects() {
    // A group's shadow (one shadow of both members).
    let mut d = Document::new(200.0, 200.0);
    let (a, b) = (
        rect(&mut d, Rect::new(30.0, 30.0, 90.0, 90.0), Color::rgb(1.0, 0.0, 0.0)),
        rect(&mut d, Rect::new(70.0, 70.0, 150.0, 150.0), Color::rgb(0.0, 0.0, 1.0)),
    );
    let g = Node::group(d.alloc_id(), vec![Arc::new(a), Arc::new(b)]);
    add(&mut d, with(g, shadow()));
    assert_written("group", &d);

    // A layer's blur.
    let mut d = Document::new(200.0, 200.0);
    let r = rect(&mut d, Rect::new(40.0, 40.0, 160.0, 120.0), Color::rgb(0.1, 0.6, 0.2));
    add(&mut d, r);
    Arc::make_mut(&mut d.layers[0]).appearance.effects.push(blur());
    assert_written("layer", &d);

    // Type with a shadow.
    let mut d = Document::new(200.0, 200.0);
    let style = CharStyle { size: 60.0, fill: Paint::solid(Color::rgb(0.8, 0.1, 0.1)), ..Default::default() };
    let t = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 120.0), "Ab", style))));
    add(&mut d, with(t, shadow()));
    assert_written("type", &d);

    // An image with a shadow.
    let mut d = Document::new(200.0, 200.0);
    d.images.insert("pic".into(), ImageBlob::new("image/png", png(40, 30)));
    let xf = Affine::translate((40.0, 50.0)) * Affine::scale(2.5);
    let im = Node::new(
        d.alloc_id(),
        NodeKind::Image(Box::new(ImageObject {
            key: "pic".into(),
            width: 40,
            height: 30,
            xf,
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    add(&mut d, with(im, shadow()));
    assert_written("image", &d);

    // A symbol instance with a shadow, and a symbol whose art blurs.
    let mut d = Document::new(200.0, 200.0);
    let art = rect(&mut d, Rect::new(0.0, 0.0, 50.0, 50.0), Color::rgb(0.9, 0.6, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Tile".into(), art: Arc::new(art) });
    let blurred = with(rect(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0), Color::rgb(0.2, 0.2, 0.8)), blur());
    d.symbols.push(Symbol { dynamic: false, name: "Soft".into(), art: Arc::new(blurred) });
    let inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Tile".into(), xf: Affine::translate((30.0, 30.0)) });
    add(&mut d, with(inst, shadow()));
    let soft = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Soft".into(), xf: Affine::translate((120.0, 120.0)) });
    add(&mut d, soft);
    assert_written("symbols", &d);
}

/// The raster effects of a symbol's art become the same images whatever the visibility of the
/// art's root: its shadow, a Rasterize image that a Transform effect moves, and the shadow of an
/// object inside it. An object hidden inside the art makes no image.
#[test]
fn symbol_art_whose_root_is_hidden_keeps_its_raster_effects() {
    let red = Color::rgb(0.9, 0.2, 0.0);
    let moved = Effect { id: "distort.transform".into(), params: json!({"moveH": 20}), visible: true };
    let looks: [(&str, Vec<Effect>, bool); 3] =
        [("shadow", vec![shadow()], false), ("moved Rasterize", vec![fine_rasterize(), moved], false), ("member", vec![shadow()], true)];
    for (what, fx, in_group) in looks {
        let made = |visible: bool| {
            let mut d = Document::new(200.0, 200.0);
            let mut art = rect(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0), red);
            art.appearance.effects = fx.clone();
            if in_group {
                let mut hidden = with(rect(&mut d, Rect::new(0.0, 0.0, 90.0, 90.0), red), shadow());
                hidden.visible = false;
                art = Node::group(d.alloc_id(), vec![Arc::new(art), Arc::new(hidden)]);
            }
            art.visible = visible;
            d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
            let inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((60.0, 60.0)) });
            add(&mut d, inst);
            assert!(crate::cmd::rasterfx::has_raster_symbols(&d), "{what}");
            let flat = crate::flatten_raster_effects(&d).unwrap_or_else(|| panic!("{what}: an image"));
            let mut sizes = vec![];
            flat.symbols[0].art.walk(&mut |n| {
                if let NodeKind::Image(im) = &n.kind {
                    sizes.push((im.width, im.height));
                }
            });
            let r = crate::cmd::rasterfx::export_pdf_with_report(&d, &Default::default()).unwrap();
            assert!(r.warnings.is_empty(), "{what}: {:?}", r.warnings);
            sizes
        };
        let hidden = made(false);
        assert_eq!(hidden.len(), 1, "{what}: one image");
        assert_eq!(hidden, made(true), "{what}");
    }
}

/// An instance of `symbol` placed by `xf`.
fn instance(d: &mut Document, symbol: &str, xf: Affine) -> Node {
    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf })
}

/// A 200 × 200 document with the symbol "Mark": a 20 × 20 square around the origin with `fx`.
fn marked(fx: Effect) -> Document {
    let mut d = Document::new(200.0, 200.0);
    let art = rect(&mut d, Rect::new(-10.0, -10.0, 10.0, 10.0), Color::rgb(0.9, 0.2, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(with(art, fx)) });
    d
}

/// The offset and the blur of an effect in a symbol's art don't scale, turn or flip with an
/// instance, as on the canvas (#14634). So it is in a symbol inside another one.
#[test]
fn effects_in_symbol_art_keep_their_size_in_scaled_instances() {
    let at = Affine::translate((100.0, 100.0));
    for (what, xf) in [
        ("scaled", at * Affine::scale(5.0)),
        ("stretched and turned", at * Affine::rotate(0.6) * Affine::scale_non_uniform(6.0, 3.0)),
        ("reflected", at * Affine::scale_non_uniform(-5.0, 5.0)),
        ("sheared", at * Affine::new([5.0, 0.0, 2.0, 5.0, 0.0, 0.0])),
    ] {
        for (effect, fx) in [("shadow", shadow()), ("blur", blur())] {
            let mut d = marked(fx.clone());
            let inst = instance(&mut d, "Mark", xf);
            add(&mut d, inst);
            assert_written(&format!("{what}, {effect}"), &d);

            let mut d = marked(fx);
            let half = instance(&mut d, "Mark", Affine::scale(0.5));
            d.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(half) });
            let inst = instance(&mut d, "Outer", xf * Affine::scale(2.0));
            add(&mut d, inst);
            assert_written(&format!("{what}, {effect}, nested"), &d);
        }
    }
}

/// The effect of an instance of a symbol with 9-slice guides goes around the art as the guides
/// place it.
#[test]
fn an_effect_on_a_sliced_instance_follows_its_guides() {
    let mut d = Document::new(200.0, 200.0);
    // A square in each corner of a 100 × 100 box.
    let corners = [(0.0, 0.0), (76.0, 0.0), (0.0, 76.0), (76.0, 76.0)].map(|(x, y)| Rect::new(x, y, x + 24.0, y + 24.0));
    let squares = corners.map(|r| Arc::new(rect(&mut d, r, Color::rgb(0.9, 0.2, 0.0)))).to_vec();
    let art = Node::group(d.alloc_id(), squares);
    d.symbols.push(Symbol { dynamic: false, name: "Panel".into(), art: Arc::new(art) });
    d.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let inst = instance(&mut d, "Panel", Affine::translate((20.0, 20.0)) * Affine::scale_non_uniform(1.6, 1.3));
    add(&mut d, with(inst, shadow()));
    assert_written("sliced", &d);
}

/// WMF can't clip: an image across the guides of a symbol is written once under the shadow of its
/// instance, not once for each cell.
#[test]
fn wmf_writes_sliced_art_under_an_instances_shadow_once() {
    // The records that draw pixels: META_STRETCHDIB, after a placeable header of 22 bytes and one
    // of 18. Each starts with its size in 16-bit words.
    fn pixels(wmf: &[u8]) -> usize {
        let (mut at, mut found) = (40, 0);
        while let Some(&[a, b, c, d, e, f]) = wmf.get(at..at + 6) {
            found += usize::from([e, f] == [0x43, 0x0f]);
            let words = u32::from_le_bytes([a, b, c, d]) as usize;
            if words < 3 {
                break;
            }
            at += words * 2;
        }
        found
    }
    let mut d = Document::new(200.0, 200.0);
    let blob = ImageBlob::new("image/png", png(50, 50));
    let key = blob.content_key();
    d.images.insert(key.clone(), blob);
    let picture = ImageObject { key, width: 50, height: 50, xf: Affine::scale(2.0), link: None, placement: Default::default(), pixels: None };
    let picture = Node::new(d.alloc_id(), NodeKind::Image(Box::new(picture)));
    let art = Node::group(d.alloc_id(), vec![Arc::new(picture)]);
    d.symbols.push(Symbol { dynamic: false, name: "Panel".into(), art: Arc::new(art) });
    d.set_symbol_nine_slice("Panel", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let inst = instance(&mut d, "Panel", Affine::translate((20.0, 20.0)) * Affine::scale(1.5));
    add(&mut d, with(inst, shadow()));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    *Arc::make_mut(&mut s.doc_mut().unwrap().doc) = d;
    let out = s.execute("document.export", &json!({"format": "wmf"})).unwrap();
    let wmf = vectorcraft_format::base64_decode(out["dataBase64"].as_str().unwrap()).unwrap();
    assert_eq!(pixels(&wmf), 2, "the shadow and the picture");
}

/// A pattern stays in place on the page when art painted with it moves, so instances that paint the
/// art with one, in another symbol or not, have images of their own.
#[test]
fn a_pattern_an_instance_paints_its_art_with_keeps_its_place() {
    use vectorcraft_doc::{PatternDef, SymbolOverride};

    for nested in [false, true] {
        let mut d = marked(blur());
        d.symbols[0].dynamic = true;
        let stripes = [(0.0, [0.9, 0.2, 0.0]), (11.0, [0.0, 0.2, 0.9])]
            .map(|(x, [r, g, b])| Arc::new(rect(&mut d, Rect::new(x, 0.0, x + 11.0, 22.0), Color::rgb(r, g, b))));
        d.patterns.push(PatternDef::new("Stripes", stripes.to_vec()));
        let painted = |d: &mut Document, xf: Affine| {
            let mut n = instance(d, "Mark", xf);
            let fill = Some(Paint::Pattern { pattern: "Stripes".into(), xf: Affine::IDENTITY });
            n.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![], fill, ..Default::default() }];
            n
        };
        if nested {
            let inner = painted(&mut d, Affine::IDENTITY);
            d.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(inner) });
        }
        for x in [47.0, 140.0] {
            let xf = Affine::translate((x, 100.0)) * Affine::scale(3.0);
            let n = if nested { instance(&mut d, "Outer", xf) } else { painted(&mut d, xf) };
            add(&mut d, n);
        }
        assert_written(&format!("a pattern, nested {nested}"), &d);
    }
}

/// A symbol with large art warns of no low resolution when its instances are small, on the page and in
/// a symbol drawn at its own size: nothing draws an image of the large art.
#[test]
fn large_symbol_art_shown_small_warns_of_no_low_resolution() {
    let mut d = Document::new(200.0, 200.0);
    d.raster_effects_ppi = 300.0;
    let art = rect(&mut d, Rect::new(0.0, 0.0, 10_000.0, 10_000.0), Color::rgb(0.9, 0.2, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Huge".into(), art: Arc::new(with(art, shadow())) });
    let inst = instance(&mut d, "Huge", Affine::translate((80.0, 80.0)) * Affine::scale(0.01));
    add(&mut d, inst);
    let small = instance(&mut d, "Huge", Affine::scale(0.005));
    d.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(small) });
    let outer = instance(&mut d, "Outer", Affine::translate((10.0, 10.0)));
    add(&mut d, outer);
    // The Symbols panel's current symbol and a layer have the name too, and draw nothing of it.
    d.unknown.insert("currentSymbol".into(), json!("Huge"));
    Arc::make_mut(&mut d.layers[0]).name = Some("Huge".into());
    let flat = crate::flatten_raster_effects(&d).unwrap();
    assert!(flat.symbols.iter().all(|s| s.name != "Huge") && flat.symbols.len() == 3, "{} symbols", flat.symbols.len());
    assert_written("a small instance of large art", &d);
}

/// A symbol whose instance is drawn at another size keeps its own art while anything else draws it:
/// its name is looked for in every place that shows a symbol's art.
#[test]
fn a_symbol_drawn_in_another_place_keeps_its_own_art() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind};
    use vectorcraft_doc::{GraphDesign, GraphicStyle, InlineArt, OpacityMask, PatternDef, RepeatSpec, TextRun};

    let graphic = || {
        let params = json!({"graphics": [{"symbol": "Mark"}]});
        Appearance { effects: vec![Effect { id: "threeD.extrude".into(), params, visible: true }], ..Default::default() }
    };
    let text = |d: &mut Document, change: &dyn Fn(&mut TextObject)| {
        let mut t = TextObject::point(Point::new(20.0, 60.0), "Type", CharStyle::default());
        change(&mut t);
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        add(d, n);
    };
    let mark = |d: &mut Document| instance(d, "Mark", Affine::IDENTITY);
    let square = |d: &mut Document| rect(d, Rect::new(10.0, 10.0, 40.0, 40.0), Color::BLACK);
    type Place<'a> = (&'a str, &'a dyn Fn(&mut Document));
    let places: [Place; 11] = [
        ("an inline graphic", &|d| text(d, &|t| t.runs.push(TextRun::inline(InlineArt::new("Mark"), CharStyle::default())))),
        ("a graphic on a type path", &|d| text(d, &|t| t.type_path_paint = Some(Box::new(graphic())))),
        ("a graphic on a 3D object", &|d| {
            let mut n = square(d);
            n.appearance.effects = graphic().effects;
            add(d, n);
        }),
        ("Map Art on a 3D object", &|d| {
            let mut n = square(d);
            let params = json!({"mapArt": [{"surface": 1, "symbol": "Mark"}]});
            n.appearance.effects = vec![Effect { id: "threeD.classicExtrude".into(), params, visible: true }];
            add(d, n);
        }),
        ("an opacity mask", &|d| {
            let (n, art) = (square(d), mark(d));
            add(d, n.with_mask(Some(Box::new(OpacityMask::new(art, true)))));
        }),
        ("a repeat", &|d| {
            let art = mark(d);
            let n = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(art)], 0.0, 0.0)));
            add(d, n);
        }),
        ("a pattern", &|d| {
            let art = mark(d);
            d.patterns.push(PatternDef::new("Tile", vec![Arc::new(art)]));
        }),
        ("a brush", &|d| {
            let art = mark(d);
            let kind = BrushKind::Art(ArtBrush { art, ..Default::default() });
            vectorcraft_brush::store(d, &[Brush { name: "Marks".into(), kind }]);
        }),
        ("a graph design", &|d| {
            let art = mark(d);
            d.graph_designs.push(GraphDesign { name: "Column".into(), art: Arc::new(art) });
        }),
        ("a graphic style", &|d| d.graphic_styles.push(GraphicStyle::new("Boxed", graphic()))),
        ("another symbol", &|d| {
            let art = mark(d);
            d.symbols.push(Symbol { dynamic: false, name: "Holder".into(), art: Arc::new(art) });
            let n = instance(d, "Holder", Affine::IDENTITY);
            add(d, n);
        }),
    ];
    let keeps = |place: &dyn Fn(&mut Document)| {
        let mut d = marked(shadow());
        let large = instance(&mut d, "Mark", Affine::translate((100.0, 100.0)) * Affine::scale(3.0));
        add(&mut d, large);
        place(&mut d);
        crate::flatten_raster_effects(&d).unwrap().symbols.iter().any(|s| s.name == "Mark")
    };
    assert!(!keeps(&|_| ()), "the instance alone draws a copy at its size");
    for (what, place) in places {
        assert!(keeps(place), "{what}");
    }
}

/// A variant, a symbol with a nested instance replaced for one instance, gets a copy at the instance's
/// size too. The symbol it is made from and the one it replaces are not drawn then, and go, and stay
/// when type shows the variant inline.
#[test]
fn a_scaled_variant_leaves_out_the_symbols_it_is_made_from() {
    use vectorcraft_doc::{InlineArt, SymbolSwap, SymbolVariant, TextRun};

    for inline in [false, true] {
        let mut d = marked(shadow());
        let square = rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0), Color::BLACK);
        d.symbols.push(Symbol { dynamic: false, name: "Moon".into(), art: Arc::new(with(square, shadow())) });
        for (card, nested) in [("Card", "Mark"), ("Card [0: Moon]", "Moon")] {
            let nested = instance(&mut d, nested, Affine::IDENTITY);
            let art = Node::group(d.alloc_id(), vec![Arc::new(nested)]);
            d.symbols.push(Symbol { dynamic: true, name: card.into(), art: Arc::new(art) });
        }
        let swaps = vec![SymbolSwap { path: vec![0], symbol: "Moon".into(), scale: [1.0, 1.0] }];
        d.set_symbol_variant("Card [0: Moon]", Some(&SymbolVariant { of: "Card".into(), swaps }));
        let large = instance(&mut d, "Card [0: Moon]", Affine::translate((60.0, 60.0)) * Affine::scale(3.0));
        add(&mut d, large);
        if inline {
            let mut t = TextObject::point(Point::new(20.0, 60.0), "Type", CharStyle::default());
            t.runs.push(TextRun::inline(InlineArt::new("Card [0: Moon]"), CharStyle::default()));
            let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
            add(&mut d, n);
        }
        let flat = crate::flatten_raster_effects(&d).unwrap();
        let kept = ["Card", "Mark", "Card [0: Moon]", "Moon"].map(|name| flat.symbols.iter().any(|s| s.name == name));
        assert_eq!(kept, [inline; 4], "inline: {inline}");
        assert!(flat.symbols.iter().any(|s| s.name == "Card [0: Moon] 2"), "inline: {inline}");
    }
}

/// Type that shows a deleted symbol inline draws nothing for it: the art made for an instance of
/// another symbol doesn't take that name.
#[test]
fn art_made_for_an_instance_takes_no_name_of_a_deleted_symbol() {
    use vectorcraft_doc::{InlineArt, TextRun};

    let mut d = marked(blur());
    let style = CharStyle::default();
    let mut t = TextObject::point(Point::new(20.0, 60.0), "Type", style.clone());
    // The name that the first copy of "Mark" would get.
    t.runs.push(TextRun::inline(InlineArt::new("Mark 2"), style));
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    add(&mut d, text);
    let inst = instance(&mut d, "Mark", Affine::translate((120.0, 120.0)) * Affine::scale(3.0));
    add(&mut d, inst);
    let flat = crate::flatten_raster_effects(&d).unwrap();
    let names: Vec<&str> = flat.symbols.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names.len(), 1, "one copy, {names:?}");
    assert_ne!(names, ["Mark 2"]);
}

/// Instances of one size share the image of their effect, wherever they are.
#[test]
fn instances_of_one_size_share_the_images_of_their_art() {
    let images = |xfs: &[Affine]| {
        let mut d = marked(shadow());
        for &xf in xfs {
            let inst = instance(&mut d, "Mark", xf);
            add(&mut d, inst);
        }
        crate::flatten_raster_effects(&d).unwrap().images.len()
    };
    let at = |x: f64, scale: f64| Affine::translate((x, 100.0)) * Affine::scale(scale);
    let one = images(&[at(40.0, 2.0)]);
    assert_eq!(images(&[at(40.0, 2.0), at(90.5, 2.0), at(140.0, 2.0)]), one);
    assert_eq!(images(&[at(40.0, 2.0), at(90.0, 3.0)]), one + 1);
}

/// Art that holds smaller instances of its own symbol ends.
#[test]
fn a_symbol_with_an_effect_that_holds_itself_exports() {
    let mut d = marked(shadow());
    let own = instance(&mut d, "Mark", Affine::scale(0.9));
    let art = Node::group(d.alloc_id(), vec![d.symbols[0].art.clone(), Arc::new(own.clone()), Arc::new(own)]);
    d.symbols[0].art = Arc::new(art);
    let inst = instance(&mut d, "Mark", Affine::translate((100.0, 100.0)) * Affine::scale(3.0));
    add(&mut d, inst);
    let flat = crate::flatten_raster_effects(&d).unwrap();
    assert!((2..5).contains(&flat.symbols.len()), "{} symbols", flat.symbols.len());
}

#[test]
fn live_objects_and_single_fills_and_strokes_keep_their_raster_effects() {
    // A blend with a shadow.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let a = s.execute("shape.rectangle", &json!({"x": 20, "y": 40, "width": 30, "height": 30})).unwrap()["id"].clone();
    let b = s.execute("shape.rectangle", &json!({"x": 140, "y": 120, "width": 30, "height": 30})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let g = s.execute("object.blend.make", &json!({"steps": 3})).unwrap()["id"].clone();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [g]})).unwrap();
    assert_written("blend", &s.doc().unwrap().doc);

    // A stroke's shadow falls on the fill below it; a fill's blur stays under a sharp stroke.
    let wide_blur = Effect { params: json!({"radius": 12.0}), ..blur() };
    for (item, fx) in [(1, shadow()), (0, wide_blur)] {
        let mut d = Document::new(200.0, 200.0);
        let mut n = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(40.0, 40.0, 160.0, 160.0)),
            Appearance::basic(Paint::solid(Color::rgb(1.0, 0.9, 0.2)), Paint::solid(Color::rgb(0.1, 0.1, 0.6)), 6.0),
        );
        n.appearance.effects_mut(Some(item)).unwrap().push(fx);
        add(&mut d, n);
        assert_written(&format!("item {item}"), &d);
        let flat = crate::flatten_raster_effects(&d).unwrap();
        let pieces = flat.layers[0].children().unwrap()[0].children().map_or(0, |c| c.len());
        assert_eq!(pieces, 2, "item {item}: one piece per fill and stroke");
    }
}

/// `n` with a hidden blue fill carrying `fx` on top of its own fills and strokes.
fn with_hidden_fill(mut n: Node, fx: Effect) -> Node {
    let mut hidden = FillLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    hidden.visible = false;
    hidden.effects = vec![fx];
    n.appearance.items.push(AppearanceItem::Fill(hidden));
    n
}

/// A red square in a document of its own, as `look` changes it.
fn square(look: impl FnOnce(Node) -> Node) -> Document {
    let mut d = Document::new(200.0, 200.0);
    let n = rect(&mut d, Rect::new(60.0, 60.0, 140.0, 140.0), Color::rgb(1.0, 0.0, 0.0));
    add(&mut d, look(n));
    d
}

/// The width and height of each image in `d`'s layers.
fn image_sizes(d: &Document) -> Vec<(u32, u32)> {
    let mut sizes = vec![];
    d.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            sizes.push((im.width, im.height));
        }
    });
    sizes
}

/// A Rasterize effect at 600 ppi, finer than the document's raster effects.
fn fine_rasterize() -> Effect {
    Effect { id: effects::RASTERIZE.into(), params: json!({"useDocumentResolution": false, "resolution": 600}), visible: true }
}

/// The raster effects of a fill that paints nothing (hidden, or without paint) make no image: the
/// art stays vector, as it does without them.
#[test]
fn the_effects_of_a_hidden_fill_make_no_image() {
    for fx in [blur(), shadow(), fine_rasterize()] {
        let d = square(|n| with_hidden_fill(n, fx.clone()));
        assert!(crate::flatten_raster_effects(&d).is_none(), "{}", fx.id);
        let r = crate::cmd::rasterfx::export_pdf_with_report(&d, &Default::default()).unwrap();
        assert!(r.warnings.is_empty(), "{}: {:?}", fx.id, r.warnings);
        assert!(!String::from_utf8_lossy(&r.bytes).contains("/Subtype/Image"), "{}: no image XObject", fx.id);

        let shown = |paint: Paint| {
            square(|n| {
                let mut n = with_hidden_fill(n, fx.clone());
                if let Some(AppearanceItem::Fill(f)) = n.appearance.items.last_mut() {
                    (f.visible, f.paint) = (true, paint);
                }
                n
            })
        };
        let painting = crate::flatten_raster_effects(&shown(Paint::solid(Color::BLACK))).unwrap();
        assert_eq!(image_sizes(&painting).len(), 1, "{}: the fill shown", fx.id);
        assert!(crate::flatten_raster_effects(&shown(Paint::None)).is_none(), "{}: a fill without paint", fx.id);
    }
    // SVG makes images of the effects its filters cannot draw.
    let radial = Effect { id: "blur.radial".into(), params: json!({}), visible: true };
    let d = square(|n| with_hidden_fill(n, radial.clone()));
    assert!(crate::cmd::rasterfx::flatten_pixel_effects(&d).is_none(), "SVG");
    assert!(crate::cmd::rasterfx::flatten_pixel_effects(&square(|n| with(n, radial))).is_some(), "the object's own Radial Blur");
}

/// SVG keeps the Darkness shadow of a plain fill as a filter, also under a hidden fill with
/// effects that change its colors.
#[test]
fn svg_keeps_a_darkness_shadow_as_a_filter_under_a_hidden_fill() {
    let _settings = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let darkness = Effect { params: json!({"shade": "darkness", "darkness": 25}), ..shadow() };
    for fx in [blur(), Effect { id: "adjust.levels".into(), params: json!({}), visible: true }] {
        let d = square(|n| with_hidden_fill(with(n, darkness.clone()), fx.clone()));
        assert!(crate::cmd::rasterfx::flatten_pixel_effects(&d).is_none(), "{}", fx.id);
        let mut shown = d.clone();
        let id = shown.layers[0].children().unwrap()[0].id;
        if let Some(AppearanceItem::Fill(f)) = shown.node_mut(id).unwrap().appearance.items.last_mut() {
            f.visible = true;
        }
        assert!(crate::cmd::rasterfx::flatten_pixel_effects(&shown).is_some(), "{}: the fill shown", fx.id);
    }
}

/// A red square with `host` effects, in a document of its own, masked by a white square with `art`
/// effects; `disabled` turns the mask off.
fn masked_square(host: &[Effect], art: &[Effect], disabled: bool) -> Document {
    let mut d = Document::new(200.0, 200.0);
    let mask_art = art.iter().cloned().fold(rect(&mut d, Rect::new(50.0, 50.0, 150.0, 150.0), Color::rgb(1.0, 1.0, 1.0)), with);
    let mut n = host.iter().cloned().fold(rect(&mut d, Rect::new(60.0, 60.0, 140.0, 140.0), Color::rgb(1.0, 0.0, 0.0)), with);
    let mut mask = vectorcraft_doc::OpacityMask::new(mask_art, true);
    mask.disabled = disabled;
    n.extras_mut().mask = Some(Box::new(mask));
    add(&mut d, n);
    d
}

/// The art of a disabled opacity mask is not drawn, so its raster effects make no image for PDF,
/// print or SVG, and its art stays as it is when other objects' effects do make images. An
/// enabled mask's effects still make images.
#[test]
fn a_disabled_opacity_masks_raster_effects_make_no_image() {
    let radial = Effect { id: "blur.radial".into(), params: json!({}), visible: true };
    let staged = vec![
        Effect { id: effects::RASTERIZE.into(), params: json!({"useDocumentResolution": false, "resolution": 72}), visible: true },
        Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true },
    ];
    for art in [vec![blur()], vec![shadow()], vec![radial.clone()], staged.clone()] {
        let names: Vec<&str> = art.iter().map(|e| e.id.as_str()).collect();
        let off = masked_square(&[], &art, true);
        assert!(crate::flatten_raster_effects(&off).is_none(), "{names:?}: PDF and print");
        assert!(crate::cmd::rasterfx::flatten_pixel_effects(&off).is_none(), "{names:?}: SVG");
        let r = crate::cmd::rasterfx::export_pdf_with_report(&off, &Default::default()).unwrap();
        assert!(r.warnings.is_empty(), "{names:?}: {:?}", r.warnings);
        assert!(!String::from_utf8_lossy(&r.bytes).contains("/Subtype/Image"), "{names:?}: no image XObject");

        // When the masked object's own shadow and another object's moved Rasterize image are made,
        // the disabled mask's art keeps its effects.
        let mut beside = masked_square(&[shadow()], &art, true);
        let host = beside.layers[0].children().unwrap()[0].id;
        let moved = staged.iter().cloned().fold(rect(&mut beside, Rect::new(0.0, 0.0, 40.0, 40.0), Color::rgb(0.0, 0.0, 1.0)), with);
        add(&mut beside, moved);
        let flat = crate::flatten_raster_effects(&beside).unwrap();
        let (mask, images) = mask_images(&flat, host);
        assert!(mask.disabled, "{names:?}");
        assert_eq!(images, 0, "{names:?}: no image in the disabled mask's art");
        assert_eq!(mask.art.appearance.effects, art, "{names:?}: the disabled mask's art keeps its effects");

        let on = masked_square(&[], &art, false);
        let host = on.layers[0].children().unwrap()[0].id;
        let flat = crate::flatten_raster_effects(&on).expect("an enabled mask's effects make an image");
        assert_eq!(mask_images(&flat, host).1, 1, "{names:?}: an image in the enabled mask's art");
    }
    let on = masked_square(&[], &[radial], false);
    let host = on.layers[0].children().unwrap()[0].id;
    let flat = crate::cmd::rasterfx::flatten_pixel_effects(&on).expect("SVG: an enabled mask's Radial Blur makes an image");
    assert_eq!(mask_images(&flat, host).1, 1, "SVG: an image in the enabled mask's art");
}

/// The opacity mask of object `host` in `d`, and how many images its art holds.
fn mask_images(d: &Document, host: vectorcraft_doc::NodeId) -> (&vectorcraft_doc::OpacityMask, usize) {
    let mask = d.node(host).and_then(|n| n.extras().mask.as_deref()).expect("the object keeps its mask");
    let mut images = 0;
    mask.art.walk(&mut |n| images += usize::from(matches!(n.kind, NodeKind::Image(_))));
    (mask, images)
}

/// Beside raster effects that do draw, a hidden fill's leave the images as they are: a shadow
/// goes under the vector art, and a blur's image is no larger or finer.
#[test]
fn a_hidden_fills_effects_do_not_change_the_images_of_the_others() {
    let d = square(|n| with_hidden_fill(with(n, shadow()), blur()));
    let flat = crate::flatten_raster_effects(&d).unwrap();
    let kinds: Vec<&NodeKind> = flat.layers[0].children().unwrap()[0].children().expect("the shadow under the art").iter().map(|c| &c.kind).collect();
    assert!(matches!(kinds[..], [NodeKind::Image(_), NodeKind::Path { .. }]), "{kinds:?}");

    let alone = image_sizes(&crate::flatten_raster_effects(&square(|n| with(n, blur()))).unwrap());
    for fx in [Effect { params: json!({"radius": 40.0}), ..blur() }, fine_rasterize()] {
        let flat = crate::flatten_raster_effects(&square(|n| with_hidden_fill(with(n, blur()), fx.clone()))).unwrap();
        assert_eq!(image_sizes(&flat), alone, "{}", fx.id);
    }
}

#[test]
fn shadows_and_glows_keep_their_blend_modes() {
    // #827: a red Screen glow over grey can't darken it, as Normal would.
    let glow = Effect {
        id: "stylize.outerGlow".into(),
        params: json!({"mode": "screen", "color": "#ff0000", "opacity": 100.0, "blur": 20.0}),
        visible: true,
    };
    let mut d = Document::new(200.0, 200.0);
    let back = rect(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), Color::rgb(0.5, 0.5, 0.5));
    add(&mut d, back);
    let dot = rect(&mut d, Rect::new(70.0, 70.0, 130.0, 130.0), Color::rgb(0.12, 0.12, 0.12));
    add(&mut d, with(dot, glow.clone()));
    assert_written("screen glow", &d);
    let r = crate::cmd::rasterfx::export_pdf_with_report(&d, &Default::default()).unwrap();
    let back = render(&vectorcraft_pdf::import(&r.bytes).unwrap());
    for x in [133, 138, 145] {
        let i = (100 * back.width as usize + x) * 4;
        let (red, green, blue) = (back.pixels[i], back.pixels[i + 1], back.pixels[i + 2]);
        assert!(red > green && green >= 124 && blue >= 124, "x {x}: {:?}", (red, green, blue));
    }

    // A Multiply shadow and the Screen glow: an image each, composited with its mode.
    let mut d = Document::new(200.0, 200.0);
    let dot = rect(&mut d, Rect::new(70.0, 70.0, 130.0, 130.0), Color::rgb(0.12, 0.12, 0.12));
    add(&mut d, with(with(dot, shadow()), glow));
    let flat = crate::flatten_raster_effects(&d).unwrap();
    let modes: Vec<_> =
        flat.layers[0].children().unwrap()[0].children().unwrap().iter().filter(|c| matches!(c.kind, NodeKind::Image(_))).map(|c| c.blend).collect();
    assert_eq!(modes, [vectorcraft_color::BlendMode::Multiply, vectorcraft_color::BlendMode::Screen]);
}

/// Each copy of a group's Transform effect has its own image of the shadow listed before the
/// effect, under that copy: the squares' shadow (40..60) paints over their copy moved 30 pt right
/// (50..70), as on the canvas, and the copies' objects have ids of their own.
#[test]
fn each_copys_shadow_on_a_group_flattens_under_that_copy() {
    let mut d = Document::new(200.0, 200.0);
    let members = [20.0, 30.0].map(|x| Arc::new(rect(&mut d, Rect::new(x, 40.0, x + 10.0, 60.0), Color::rgb(1.0, 0.0, 0.0))));
    let mut g = Node::group(d.alloc_id(), members.to_vec());
    g.appearance.effects = vec![
        Effect {
            id: "stylize.dropShadow".into(),
            params: json!({"x": 20.0, "y": 0.0, "blur": 0.0, "opacity": 100.0, "mode": "normal", "color": "#00ff00"}),
            visible: true,
        },
        Effect { id: "distort.transform".into(), params: json!({"moveH": 30.0, "copies": 1}), visible: true },
    ];
    add(&mut d, g);
    let canvas = render(&d);
    let flat = crate::flatten_raster_effects(&d).unwrap();
    let back = render(&flat);
    let at = |r: &Rendered, x: usize| {
        let i = (50 * r.width as usize + x) * 4;
        (r.pixels[i], r.pixels[i + 1], r.pixels[i + 2])
    };
    for x in [55, 65, 85] {
        let (want, got) = (at(&canvas, x), at(&back, x));
        assert!(want.0.abs_diff(got.0) < 32 && want.1.abs_diff(got.1) < 32 && want.2.abs_diff(got.2) < 32, "x {x}: {want:?} {got:?}");
    }
    assert!(at(&back, 55).1 > 200 && at(&back, 55).0 < 60, "the squares' shadow over the copy: {:?}", at(&back, 55));
    let (mut seen, mut count) = (std::collections::HashSet::new(), 0);
    for l in &flat.layers {
        l.walk(&mut |n| {
            seen.insert(n.id);
            count += 1;
        });
    }
    assert_eq!(seen.len(), count, "each object has an id of its own");
}

#[test]
fn pdf_resolution_cap_warns_once_for_original_object_when_appearance_items_split() {
    let mut d = Document::new(300.0, 300.0);
    d.raster_effects_ppi = 2400.0;
    d.raster_effects.anti_alias = false;
    let mut n = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(20.0, 20.0, 270.0, 270.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 20.0),
    );
    let id = n.id;
    n.name = Some("Large original".into());
    for item in &mut n.appearance.items {
        item.effects_mut().push(Effect { params: json!({"radius": 0.0}), ..blur() });
    }
    add(&mut d, n);

    let r = crate::cmd::rasterfx::export_pdf_with_report(&d, &Default::default()).unwrap();

    assert!(String::from_utf8_lossy(&r.bytes).contains("/Subtype/Image"));
    assert_eq!(r.warnings.len(), 1, "{:?}", r.warnings);
    let warning = &r.warnings[0];
    assert!(warning.contains(&format!("object {}", id.0)) && warning.contains("Large original"), "{warning}");
    assert!(warning.contains("requested 2400.0 ppi") && warning.contains("achieved 1268.7 ppi"), "{warning}");
}

#[test]
fn pdf_resolution_cap_stays_quiet_when_small_effect_meets_requested_ppi() {
    let mut d = Document::new(50.0, 50.0);
    d.raster_effects_ppi = 300.0;
    let n = with(rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), Color::BLACK), blur());
    add(&mut d, n);

    let r = crate::cmd::rasterfx::export_pdf_with_report(&d, &Default::default()).unwrap();

    assert!(String::from_utf8_lossy(&r.bytes).contains("/Subtype/Image"));
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}

/// The group a shadow's image and an image go into does not take the image's embedded-profile
/// flag; the image inside keeps it.
#[test]
fn the_group_under_an_images_shadow_does_not_take_its_embedded_profile() {
    let mut d = Document::new(200.0, 200.0);
    d.images.insert("pic".into(), ImageBlob::new("image/png", png(40, 30)));
    let image = ImageObject {
        key: "pic".into(),
        width: 40,
        height: 30,
        xf: Affine::translate((40.0, 50.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut im = with(Node::new(d.alloc_id(), NodeKind::Image(Box::new(image))), shadow());
    im.extras_mut().embedded_profile = true;
    let id = im.id;
    add(&mut d, im);
    let flat = crate::flatten_raster_effects(&d).unwrap();
    let outer = flat.node(id).unwrap();
    assert!(matches!(outer.kind, NodeKind::Group { clip: false, .. }), "the shadow and the image are grouped");
    assert!(!outer.extras().embedded_profile, "a group has no embedded profile");
    let inner: Vec<_> = outer.children().unwrap().iter().filter(|c| matches!(c.kind, NodeKind::Image(_))).collect();
    assert_eq!(inner.len(), 2, "the shadow's image and the image");
    let (pic, shadow): (Vec<&&Arc<Node>>, Vec<_>) = inner.iter().partition(|c| matches!(&c.kind, NodeKind::Image(im) if im.key == "pic"));
    assert_eq!((pic.len(), shadow.len()), (1, 1), "the image and the shadow's image");
    assert!(pic[0].extras().embedded_profile, "the image keeps its embedded profile");
    assert!(!shadow[0].extras().embedded_profile, "the shadow's image has none");
}

/// Checks that PDF export preserves the shadow on a group fill below its members.
#[test]
fn a_groups_fill_below_its_members_keeps_its_shadow_in_pdf() {
    let mut d = Document::new(100.0, 100.0);
    let red = Color::rgb(1.0, 0.0, 0.0);
    let a = rect(&mut d, Rect::new(20.0, 20.0, 40.0, 40.0), red);
    let b = rect(&mut d, Rect::new(50.0, 50.0, 70.0, 70.0), red);
    let mut g = Node::group(d.alloc_id(), vec![Arc::new(a), Arc::new(b)]);
    g.appearance = Appearance::basic(Paint::solid(Color::rgb(0.2, 0.4, 0.9)), Paint::None, 0.0).into();
    g.appearance.set_contents_at(1);
    g.appearance.effects_mut(Some(0)).unwrap().push(shadow());
    add(&mut d, g);

    assert_written("a group's fill below its members", &d);
}
