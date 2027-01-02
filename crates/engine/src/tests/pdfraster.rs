//! Raster effects in PDF on every kind of object: groups, layers, type, images, symbol instances,
//! live objects and single fills and strokes are written with images of their shadows, glows and
//! blurs (no "left out" warning), and the PDF reads back looking like the canvas.

use std::sync::Arc;

use craft_geom::{Affine, FillRule, Point, Rect, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::setup::Background;
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, Document, Effect, ImageBlob, ImageObject, Knockout, LiveShape, Node, NodeKind, Symbol, SymbolOverride,
    TextKind, TextObject,
};
use vectorcraft_render::{Rendered, Renderer, effects};

use crate::*;

include!("support/pdfraster.rs");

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
    // Scaling a rectangle sets the axes of its connector ports, which draw nothing.
    for scaled in [false, true] {
        let mut d = Document::new(240.0, 100.0);
        for x in [10.0, 60.0, 110.0, 160.0] {
            let mut n = with(rect(&mut d, Rect::new(x, 10.0, x + 24.0, 34.0), Color::rgb(0.25, 0.5, 0.75)), shadow());
            if scaled {
                n.transform(Affine::scale(0.5), false);
                n.transform(Affine::scale(2.0), false);
                assert!(n.extras().port_frame.is_some());
            }
            add(&mut d, n);
        }
        assert_eq!(shadow_passes(&d), 1, "scaled: {scaled}");
        d.raster_effects_ppi = 300.0;
        assert_eq!(shadow_passes(&d), 4, "scaled: {scaled}");
    }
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
fn pdf_shares_ordinary_shadows_across_fill_colors_but_keeps_phases_and_effects() {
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
    assert_eq!(shadow_passes(&d), 4);
}

#[test]
fn pdf_reuses_integrally_translated_shadows_with_fractional_blur() {
    let mut d = Document::new(240.0, 100.0);
    for (x, blur) in [(10.0, 2.25), (60.0, 2.25), (110.0, 2.5), (160.0, 2.5)] {
        let n = rect(&mut d, Rect::new(x, 10.0, x + 24.0, 34.0), Color::rgb(0.25, 0.5, 0.75));
        let mut effect = shadow();
        effect.params["blur"] = json!(blur);
        add(&mut d, with(n, effect));
    }
    assert_eq!(shadow_passes(&d), 2);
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

/// The 9-slice guides of a symbol in another symbol's art apply at the size that an inline graphic or a
/// repeat draws that art at. An instance of the outer symbol beside them still gets art at its size.
#[test]
fn guides_in_a_nested_symbol_apply_at_the_size_type_and_repeats_draw() {
    use vectorcraft_doc::{InlineArt, RepeatSpec, SymbolNineSlice, TextRun};

    // "Outer" shows "Panel", 40 pt square with a red square in each corner and a pale blurred dot, at twice its
    // width.
    let nested = || {
        let mut d = Document::new(200.0, 200.0);
        let corners = [(0.0, 0.0), (30.0, 0.0), (0.0, 30.0), (30.0, 30.0)].map(|(x, y)| Rect::new(x, y, x + 10.0, y + 10.0));
        let mut art = corners.map(|r| Arc::new(rect(&mut d, r, Color::rgb(0.9, 0.2, 0.0)))).to_vec();
        let dot = rect(&mut d, Rect::new(18.0, 18.0, 22.0, 22.0), Color::rgb(0.9, 0.9, 0.9));
        art.push(Arc::new(with(dot, Effect { params: json!({"radius": 0.5}), ..blur() })));
        let art = Node::group(d.alloc_id(), art);
        d.symbols.push(Symbol { dynamic: false, name: "Panel".into(), art: Arc::new(art) });
        d.set_symbol_nine_slice("Panel", Some(SymbolNineSlice::default()));
        let wide = instance(&mut d, "Panel", Affine::scale_non_uniform(2.0, 1.0));
        d.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(wide) });
        d
    };
    let mut type_holds = nested();
    let style = CharStyle { size: 40.0, ..CharStyle::default() };
    let mut t = TextObject::point(Point::new(20.0, 130.0), "", style.clone());
    t.runs = vec![TextRun::inline(InlineArt { scale: 2.0, ..InlineArt::new("Outer") }, style)];
    let line = Node::new(type_holds.alloc_id(), NodeKind::Text(Box::new(t)));
    add(&mut type_holds, line);
    type_holds.resolve_inline_art();

    let mut repeat_holds = nested();
    let large = instance(&mut repeat_holds, "Outer", Affine::translate((20.0, 20.0)) * Affine::scale(2.0));
    let grid = Node::new(repeat_holds.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(large)], 300.0, 300.0)));
    add(&mut repeat_holds, grid);

    for (what, mut d) in [("an inline graphic", type_holds), ("a repeat", repeat_holds)] {
        let canvas = render(&d);
        let blank = mean_diff(&canvas, &render(&Document::new(200.0, 200.0)));
        assert!(blank > 0.003, "{what}: the canvas draws it, {blank}");
        let r = crate::cmd::rasterfx::export_pdf_with_report(&d, &Default::default()).unwrap();
        let diff = mean_diff(&canvas, &render(&vectorcraft_pdf::import(&r.bytes).unwrap()));
        assert!(diff < blank / 2.0, "{what}: {:.2}% off, {:.2}% for a blank page", diff * 100.0, blank * 100.0);

        let beside = instance(&mut d, "Outer", Affine::IDENTITY);
        let id = beside.id;
        add(&mut d, beside);
        let flat = crate::flatten_raster_effects(&d).unwrap();
        let symbol = |n: &Node| if let NodeKind::SymbolInstance { symbol, .. } = &n.kind { symbol.clone() } else { String::new() };
        assert_ne!(symbol(flat.node(id).unwrap()), "Outer", "{what}: the instance beside it");
    }
}

/// Type that shows a symbol inline whose art holds a turned instance keeps the size of the graphic, and
/// the letters after it stay where the canvas has them. The canvas measures the turned instance by the
/// turned box of its circle, which is wider than the circle.
#[test]
fn letters_after_an_inline_symbol_with_a_turned_instance_keep_their_place() {
    use vectorcraft_doc::{InlineArt, TextRun};

    let mut d = Document::new(200.0, 200.0);
    let look = Appearance::basic(Paint::solid(Color::rgb(0.9, 0.2, 0.0)), Paint::None, 0.0);
    let circle = Node::path(d.alloc_id(), shapes::ellipse(Rect::new(-10.0, -10.0, 10.0, 10.0)), look);
    d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(with(circle, blur())) });
    let turned = instance(&mut d, "Mark", Affine::rotate(std::f64::consts::FRAC_PI_4));
    d.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(turned) });
    let style = CharStyle { size: 50.0, ..CharStyle::default() };
    let mut t = TextObject::point(Point::new(10.0, 130.0), "", style.clone());
    t.runs = vec![TextRun::inline(InlineArt { scale: 2.0, ..InlineArt::new("Outer") }, style.clone()), TextRun::new("HHH", style)];
    let line = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    add(&mut d, line);
    d.resolve_inline_art();
    let canvas = render(&d);
    let blank = mean_diff(&canvas, &render(&Document::new(200.0, 200.0)));
    assert!(blank > 0.02, "the canvas draws it, {blank}");
    let r = crate::cmd::rasterfx::export_pdf_with_report(&d, &Default::default()).unwrap();
    let diff = mean_diff(&canvas, &render(&vectorcraft_pdf::import(&r.bytes).unwrap()));
    assert!(diff < blank / 5.0, "{:.2}% off, {:.2}% for a blank page", diff * 100.0, blank * 100.0);
}

/// The PDF warns of an image at a lower resolution in the art of a symbol that is drawn at another size,
/// when a later effect moves that image too.
#[test]
fn a_moved_image_in_a_scaled_instance_warns_of_its_low_resolution() {
    let warned = |width: f64| {
        let mut d = marked(effect("rasterize", json!({})));
        d.raster_effects_ppi = 300.0;
        Arc::make_mut(&mut d.symbols[0].art).appearance.effects.push(effect("distort.transform", json!({"moveH": 5})));
        let wide = instance(&mut d, "Mark", Affine::translate((100.0, 100.0)) * Affine::scale_non_uniform(width / 20.0, 0.05));
        add(&mut d, wide);
        let r = crate::cmd::rasterfx::export_pdf_with_report(&d, &Default::default()).unwrap();
        r.warnings.iter().filter(|w| w.contains("achieved")).count()
    };
    // An image is at most 32,768 pixels wide: 7,864 pt at 300 ppi.
    assert_eq!([warned(500.0), warned(10_000.0)], [0, 1]);
}

/// Runs `f` with room for `objects` and `anchors` in the art made for the sizes of instances.
fn with_sized_room<T>((objects, anchors): (usize, usize), f: impl FnOnce() -> T) -> T {
    use crate::cmd::rasterfx::SIZED_ROOM;

    let before = SIZED_ROOM.replace((objects, anchors));
    let out = f();
    SIZED_ROOM.set(before);
    out
}

/// Every export that makes images of the effects in symbols, and print, tells when there was no room for
/// art at the size of each instance.
#[test]
fn exports_and_print_warn_about_symbols_without_room_for_their_size() {
    let mut d = marked(effect("blur.radial", json!({"amount": 10})));
    let large = instance(&mut d, "Mark", Affine::translate((100.0, 100.0)) * Affine::scale(3.0));
    add(&mut d, large);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    *Arc::make_mut(&mut s.doc_mut().unwrap().doc) = d;
    let exports = ["pdf", "svg", "emf", "wmf", "pict"].map(|format| ("document.export", format));
    let prints = ["pdf", "postscript"].map(|format| ("file.print", format));
    for (command, format) in exports.into_iter().chain(prints) {
        let mut told = |room: (usize, usize)| {
            let out = with_sized_room(room, || s.execute(command, &json!({"format": format})).unwrap());
            let warnings = out["warnings"].as_array().cloned().unwrap_or_default();
            warnings.iter().filter(|w| *w == crate::cmd::rasterfx::UNSIZED_SYMBOLS).count()
        };
        assert_eq!((told((0, usize::MAX)), told((usize::MAX, usize::MAX))), (1, 0), "{command} {format}");
    }
}

/// Art made for the sizes of instances has a limit on its anchors apart from the one on its objects:
/// instances past it keep the art of the symbol. The frame of area type and the areas of an Intertwine
/// group count as paths do.
#[test]
fn art_for_the_sizes_of_instances_has_a_limit_on_anchors() {
    let square = marked(blur());
    let mut area_type = marked(blur());
    let mut text = TextObject::point(Point::ZERO, "Type", CharStyle { size: 4.0, ..CharStyle::default() });
    text.kind = TextKind::Area { frame: shapes::polygon(Point::ZERO, 10.0, 12, 0.0) };
    let text = Node::new(area_type.alloc_id(), NodeKind::Text(Box::new(text)));
    area_type.symbols[0].art = Arc::new(with(text, blur()));
    let mut intertwined = marked(blur());
    let mut raised = rect(&mut intertwined, Rect::new(-10.0, -10.0, 5.0, 5.0), Color::BLACK);
    raised.extras_mut().intertwine = Some(Box::new(shapes::polygon(Point::ZERO, 4.0, 6, 0.0)));
    raised.extras_mut().intertwine_tiers = vec![shapes::polygon(Point::ZERO, 2.0, 5, 0.0)];
    let over = rect(&mut intertwined, Rect::new(-5.0, -5.0, 10.0, 10.0), Color::rgb(0.9, 0.2, 0.0));
    let group = Node::new(intertwined.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(raised), Arc::new(over)] });
    intertwined.symbols[0].art = Arc::new(with(group, blur()));
    // The anchors that the art holds at each size: two squares and the areas of both tiers for the group.
    for (what, mut d, holds) in [("a square", square, 4), ("area type", area_type, 12), ("an Intertwine group", intertwined, 19)] {
        for (i, scale) in [2.0, 3.0, 4.0].into_iter().enumerate() {
            let one = instance(&mut d, "Mark", Affine::translate((40.0 + 60.0 * i as f64, 100.0)) * Affine::scale(scale));
            add(&mut d, one);
        }
        for (anchors, made) in [(3 * holds, 3), (3 * holds - 1, 2), (holds - 1, 0)] {
            let flat = with_sized_room((usize::MAX, anchors), || crate::flatten_raster_effects(&d).unwrap());
            let sizes = flat.symbols.iter().filter(|s| s.name.starts_with("Mark ")).count();
            assert_eq!(sizes, made, "{what}, room for {anchors} anchors");
        }
    }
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
    let places: [Place; _] = [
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
        assert!(flat.symbols.iter().any(|s| s.name.starts_with("Card [0: Moon] ")), "inline: {inline}: a copy of the variant");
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

fn effect(id: &str, params: serde_json::Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

fn offset_path() -> Effect {
    effect("path.offsetPath", json!({"offset": 10.0}))
}

/// A red rectangle, 40 by 20 pt around (80, 70), whose Rasterize image a Transform effect turns by 90°.
fn turned_image(d: &mut Document) -> Node {
    let n = rect(d, Rect::new(60.0, 60.0, 100.0, 80.0), Color::rgb(1.0, 0.0, 0.0));
    let raster = effect(effects::RASTERIZE, json!({"useDocumentResolution": false, "resolution": 288, "background": "transparent"}));
    with(with(n, raster), effect("distort.transform", json!({"rotate": 90})))
}

/// Where the images in the layers of `d` are.
fn image_places(d: &Document) -> Vec<Affine> {
    let mut places = vec![];
    d.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            places.push(im.xf);
        }
    });
    places
}

/// The art that PDF and SVG get of `d`, and the PDF read back, look like the canvas, with nothing left
/// out, and its objects have ids of their own. Returns the art for PDF.
fn assert_exports_match_canvas(what: &str, d: &Document) -> Document {
    let canvas = render(d);
    let pdf = crate::flatten_raster_effects(d).unwrap();
    let svg = crate::cmd::rasterfx::flatten_pixel_effects(d).unwrap();
    let written = crate::cmd::rasterfx::export_pdf_with_report(d, &Default::default()).unwrap();
    assert!(written.warnings.is_empty(), "{what}: {:?}", written.warnings);
    let back = vectorcraft_pdf::import(&written.bytes).unwrap();
    for (format, art) in [("PDF art", &pdf), ("SVG art", &svg), ("PDF read back", &back)] {
        let diff = mean_diff(&canvas, &render(art));
        assert!(diff < 0.004, "{what}, {format}: {:.2}% off", diff * 100.0);
    }
    for art in [&pdf, &svg] {
        let mut seen = std::collections::HashSet::new();
        art.walk(|n| assert!(seen.insert(n.id), "{what}: two objects have the id {}", n.id));
    }
    pdf
}

/// The geometry effects of a group or layer reshape the path that a member's image is made of in the
/// exports too, and the member's Transform effect then turns the image.
#[test]
fn a_groups_effects_reshape_the_image_of_a_member_in_the_exports() {
    let transform = |params| effect("distort.transform", params);
    let grouped = |fx: Vec<Effect>| {
        let mut d = Document::new(200.0, 200.0);
        let member = turned_image(&mut d);
        let mut g = Node::group(d.alloc_id(), vec![Arc::new(member)]);
        g.appearance.effects = fx;
        (d, g)
    };
    let mut cases = vec![];

    let (mut d, g) = grouped(vec![offset_path()]);
    add(&mut d, g);
    cases.push(("a group", d));

    let (mut d, g) = grouped(vec![offset_path(), transform(json!({"moveH": 65, "copies": 1}))]);
    add(&mut d, g);
    cases.push(("a copied group", d));

    let (mut d, inner) = grouped(vec![offset_path()]);
    let mut outer = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
    outer.appearance.effects = vec![transform(json!({"moveV": 20}))];
    add(&mut d, outer);
    cases.push(("a nested group", d));

    let (mut d, mut g) = grouped(vec![offset_path()]);
    let clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 85.0)), Appearance::default());
    g.children_mut().unwrap().insert(0, Arc::new(clip));
    g.set_clips(true);
    add(&mut d, g);
    cases.push(("a clip group", d));

    let mut d = Document::new(200.0, 200.0);
    let member = turned_image(&mut d);
    add(&mut d, member);
    Arc::make_mut(&mut d.layers[0]).appearance.effects.push(offset_path());
    cases.push(("a layer", d));

    for (what, d) in cases {
        let canvas = render(&d);
        // Beside the turned rectangle, 70 to 90 pt across, inside the 10 pt that Offset Path adds.
        assert_eq!(canvas.pixel(65, 75)[..3], [255, 0, 0], "{what}: the canvas");
        let flat = assert_exports_match_canvas(what, &d);
        let places = image_places(&flat);
        assert!(!places.is_empty(), "{what}: an image");
        for xf in places {
            let [a, b, ..] = xf.as_coeffs();
            assert!(a.abs() < 1e-6 && b.abs() > 0.01, "{what}: the image is turned: {xf:?}");
        }
    }
}

/// A group's own stroke goes around the shape that the image of a member is made of in the exports too.
#[test]
fn a_groups_own_stroke_paints_the_shape_of_a_members_image_in_the_exports() {
    let mut d = Document::new(200.0, 200.0);
    let member = turned_image(&mut d);
    let mut g = Node::group(d.alloc_id(), vec![Arc::new(member)]);
    g.appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 16.0).into();
    add(&mut d, g);
    let flat = assert_exports_match_canvas("a stroke", &d);
    assert_eq!(render(&flat).pixel(65, 70)[..3], [0, 0, 255], "the outer half of the stroke");
    assert_eq!(image_places(&flat).len(), 1);
}

/// A Pathfinder effect of a group combines the shape that the image of a member is made of, as its
/// Transform effect turns it, with the other members in the exports too.
#[test]
fn a_groups_pathfinder_effect_combines_the_shape_of_a_members_image_in_the_exports() {
    let mut d = Document::new(200.0, 200.0);
    let member = turned_image(&mut d);
    let plain = rect(&mut d, Rect::new(85.0, 60.0, 120.0, 80.0), Color::rgb(1.0, 0.0, 0.0));
    let mut g = Node::group(d.alloc_id(), vec![Arc::new(member), Arc::new(plain)]);
    g.appearance.effects = vec![effect("pathfinder.add", json!({}))];
    add(&mut d, g);
    // In the turned rectangle, beside the other one.
    assert_eq!(render(&d).pixel(75, 55)[..3], [255, 0, 0], "the canvas");
    let flat = assert_exports_match_canvas("a Pathfinder effect", &d);
    assert_eq!(render(&flat).pixel(75, 55)[..3], [255, 0, 0], "the shape of the member");
}

/// A member without a Rasterize effect stays a path beside the image of another member, and type that
/// the group's effects only move stays type.
#[test]
fn members_without_an_image_stay_vector_beside_one_in_the_exports() {
    let green = Color::rgb(0.0, 0.6, 0.0);
    let mut d = Document::new(200.0, 200.0);
    let member = turned_image(&mut d);
    let plain = rect(&mut d, Rect::new(130.0, 60.0, 150.0, 80.0), green);
    let mut g = Node::group(d.alloc_id(), vec![Arc::new(member), Arc::new(plain)]);
    g.appearance.effects = vec![offset_path()];
    add(&mut d, g);
    let flat = assert_exports_match_canvas("a path", &d);
    assert_eq!(image_places(&flat).len(), 1);
    let mut widths = vec![];
    flat.walk(|n| {
        if n.appearance.has_drawn_fill() || n.appearance.has_drawn_stroke() {
            widths.extend(n.path_data().and_then(|p| p.bounds()).map(|b| b.width().round()));
        }
    });
    assert_eq!(widths, [40.0], "the path with its offset");

    let mut d = Document::new(200.0, 200.0);
    let member = turned_image(&mut d);
    let style = CharStyle { size: 40.0, fill: Paint::solid(green), ..Default::default() };
    let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 160.0), "Ab", style))));
    let mut g = Node::group(d.alloc_id(), vec![Arc::new(member), Arc::new(text)]);
    g.appearance.effects = vec![effect("distort.transform", json!({"moveH": 15}))];
    add(&mut d, g);
    let flat = assert_exports_match_canvas("type", &d);
    let mut type_objects = 0;
    flat.walk(|n| type_objects += usize::from(matches!(n.kind, NodeKind::Text(_))));
    assert_eq!((type_objects, image_places(&flat).len()), (1, 1));
}

/// A group without effects, fills or strokes of its own leaves the image of a member as it is outside
/// the group.
#[test]
fn a_plain_group_leaves_the_image_of_a_member_in_the_exports() {
    let flat = |in_group: bool| {
        let mut d = Document::new(200.0, 200.0);
        let member = turned_image(&mut d);
        let n = if in_group { Node::group(d.alloc_id(), vec![Arc::new(member)]) } else { member };
        add(&mut d, n);
        assert_exports_match_canvas("a plain group", &d)
    };
    let places = image_places(&flat(true));
    assert_eq!(places.len(), 1);
    assert_eq!(places, image_places(&flat(false)));
}

/// How many images the layers of `d` place.
fn image_keys(d: &Document) -> usize {
    let mut keys = std::collections::HashSet::new();
    d.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            keys.insert(im.key.clone());
        }
    });
    keys.len()
}

/// The copies that a member's Transform effect moves share one image when the group's effects give them
/// the same shape.
#[test]
fn copies_of_a_members_image_with_one_shape_share_it_in_the_exports() {
    let mut d = Document::new(200.0, 200.0);
    let mut member = turned_image(&mut d);
    member.appearance.effects[1] = effect("distort.transform", json!({"moveV": 50, "copies": 2}));
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(member)]);
    group.appearance.effects = vec![offset_path()];
    add(&mut d, group);

    let flat = assert_exports_match_canvas("a copied member", &d);
    assert_eq!(image_places(&flat).len(), 3);
    // The two moved copies share one. The original, which no Transform effect moves, has its own.
    assert_eq!(image_keys(&flat), 2);
}

/// The copies of a group of many members share the image of each member.
#[test]
fn copies_of_a_group_share_the_images_of_its_members_in_the_exports() {
    let mut d = Document::new(200.0, 200.0);
    let mut members = vec![];
    for i in 0..9 {
        let mut member = turned_image(&mut d);
        member.transform(Affine::translate((f64::from(i) * 5.0, 0.0)), false);
        members.push(Arc::new(member));
    }
    let mut group = Node::group(d.alloc_id(), members);
    group.appearance.effects = vec![offset_path(), effect("distort.transform", json!({"moveV": 50, "copies": 1}))];
    add(&mut d, group);

    let flat = assert_exports_match_canvas("a copied group", &d);
    assert_eq!(image_places(&flat).len(), 18);
    assert_eq!(image_keys(&flat), 9);
}

/// A group in a symbol keeps its effects, fills and members in the art for PDF and SVG: each instance
/// applies the effects at its own size, and its overrides name the members by their place.
#[test]
fn a_symbols_group_with_a_members_image_stays_live_in_the_exports() {
    let mut d = Document::new(200.0, 200.0);
    let member = turned_image(&mut d);
    let plain = rect(&mut d, Rect::new(130.0, 60.0, 150.0, 80.0), Color::rgb(0.0, 0.6, 0.0));
    let mut g = Node::group(d.alloc_id(), vec![Arc::new(member), Arc::new(plain.clone())]);
    g.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    g.appearance.set_contents_at(1);
    g.appearance.effects = vec![offset_path()];
    let appearance = g.appearance.clone();
    d.symbols.push(Symbol { dynamic: true, name: "Mark".into(), art: Arc::new(g) });
    let inst = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    add(&mut d, inst);
    for flat in [crate::flatten_raster_effects(&d).unwrap(), crate::cmd::rasterfx::flatten_pixel_effects(&d).unwrap()] {
        let art = &flat.symbols[0].art;
        assert_eq!(art.appearance, appearance);
        let [image, path] = art.children().unwrap().as_slice() else { panic!("the two members") };
        assert!(matches!(image.kind, NodeKind::Image(_)), "{image:?}");
        assert_eq!(path.kind, plain.kind);
    }
}

/// Checks that PDF export writes the shadow on a fill of type's own, below and above its characters
/// and over a painted frame, and that the characters over the fill stay type.
#[test]
fn a_shadow_on_types_own_fill_is_written_to_pdf() {
    for (below, framed) in [(true, false), (false, false), (true, true)] {
        let mut d = Document::new(200.0, 200.0);
        let style = CharStyle { size: 60.0, fill: Paint::solid(Color::rgb(0.8, 0.1, 0.1)), ..Default::default() };
        let mut text = TextObject::point(Point::new(20.0, 120.0), "Ab", style);
        if framed {
            text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, -80.0, 150.0, 40.0)) };
            text.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::rgb(0.9, 0.9, 0.5)), Paint::None, 0.0)));
        }
        let mut t = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        t.appearance = Appearance::basic(Paint::solid(Color::rgb(0.2, 0.4, 0.9)), Paint::None, 0.0).into();
        t.appearance.set_contents_at(usize::from(below));
        t.appearance.effects_mut(Some(0)).unwrap().push(shadow());
        add(&mut d, t);

        assert_written(&format!("type's own fill, below the characters {below}, framed {framed}"), &d);
        if below {
            let mut type_objects = 0;
            for l in &crate::flatten_raster_effects(&d).unwrap().layers {
                l.walk(&mut |n| type_objects += usize::from(matches!(n.kind, NodeKind::Text(_))));
            }
            assert_eq!(type_objects, 1, "the characters stay type");
        }
    }
}

/// Checks that PDF export writes the white background that a Rasterize paints on a stroke of no weight,
/// one of type's own and one of its frame, also when the type is a clipping path. A dark rectangle lies
/// behind the type.
#[test]
fn a_white_rasterize_on_a_stroke_of_no_weight_of_type_is_written_to_pdf() {
    for (on_frame, clips) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut d = Document::new(200.0, 200.0);
        let dark = rect(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), Color::rgb(0.1, 0.1, 0.3));
        add(&mut d, dark);
        let mut row = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0);
        let white = Effect { id: effects::RASTERIZE.into(), params: json!({"background": "white"}), visible: true };
        row.stroke_mut().unwrap().effects.push(white);
        let style = CharStyle { size: 120.0, fill: Paint::solid(Color::rgb(0.8, 0.1, 0.1)), ..Default::default() };
        let mut text = TextObject::point(Point::ZERO, "H", style);
        text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 180.0)) };
        text.type_path_paint = on_frame.then(|| Box::new(row.clone()));
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        if !on_frame {
            n.appearance = row.into();
        }
        if clips {
            n.set_clipping_path(true);
            let blue = rect(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), Color::rgb(0.0, 0.0, 1.0));
            n = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(n), Arc::new(blue)], clip: true });
        }
        add(&mut d, n);

        let what = format!("on the frame {on_frame}, clipping {clips}");
        let white = |img: &Rendered| img.pixels.as_chunks::<4>().0.iter().filter(|p| p[..3].iter().all(|v| *v > 240)).count();
        let canvas = render(&d);
        let pdf = crate::cmd::rasterfx::export_pdf(&d, &Default::default()).unwrap();
        let written = render(&vectorcraft_pdf::import(&pdf).unwrap());
        assert!(white(&canvas) > 1000, "{what}: the background is drawn: {} pixels", white(&canvas));
        assert!(white(&written) > 1000, "{what}: the background is written: {} pixels", white(&written));
        assert!(mean_diff(&canvas, &written) < 0.02, "{what}");
    }
}

/// Checks that PDF export writes the white background that a Rasterize paints on a stroke of no weight
/// of a group, of a layer and of an instance of a symbol whose art has a stroke of no weight.
#[test]
fn a_white_rasterize_on_a_stroke_of_no_weight_of_a_container_is_written_to_pdf() {
    let weightless = || Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0);
    for holder in ["group", "layer", "symbol instance"] {
        let mut d = Document::new(200.0, 200.0);
        let mut row = weightless();
        row.stroke_mut().unwrap().effects.push(Effect { id: effects::RASTERIZE.into(), params: json!({"background": "white"}), visible: true });
        let mut member = rect(&mut d, Rect::new(50.0, 50.0, 150.0, 150.0), Color::rgb(0.8, 0.1, 0.1));
        let n = match holder {
            "group" => {
                let mut g = Node::group(d.alloc_id(), vec![Arc::new(member)]);
                g.appearance = row.into();
                g
            }
            "layer" => {
                Arc::make_mut(&mut d.layers[0]).appearance = row.into();
                member
            }
            _ => {
                member.appearance.items.extend(weightless().items);
                d.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(member) });
                let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
                n.appearance = row.into();
                n
            }
        };
        add(&mut d, n);

        let red = |img: &Rendered| img.pixels.as_chunks::<4>().0.iter().filter(|p| p[0] > 150 && p[1] < 60 && p[2] < 60).count();
        // On transparency, a file without the image has no white pixels.
        let clear = |d: &Document| Renderer::new().render_region(d, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, false);
        let white = |img: &Rendered| img.pixels.as_chunks::<4>().0.iter().filter(|p| p.iter().all(|v| *v > 240)).count();
        let pdf = vectorcraft_pdf::import(&crate::cmd::rasterfx::export_pdf(&d, &Default::default()).unwrap()).unwrap();
        for (what, d) in [("the canvas", &d), ("the file", &pdf)] {
            let img = clear(d);
            assert_eq!(red(&img), 0, "{holder}, {what}: the white image covers the art");
            assert!(white(&img) > 9000, "{holder}, {what}: {} opaque white pixels", white(&img));
        }
        assert!(mean_diff(&render(&d), &render(&pdf)) < 0.02, "{holder}");
    }
}

fn type_over_blue_frame(d: &mut Document, frame_effects: Vec<Effect>) -> Node {
    let style = CharStyle { size: 120.0, fill: Paint::None, ..Default::default() };
    let mut text = TextObject::point(Point::ZERO, "H", style);
    text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(12.0, 12.0, 188.0, 188.0)) };
    let mut frame = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
    frame.effects = frame_effects;
    text.type_path_paint = Some(Box::new(frame));
    Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)))
}

fn assert_pdf_blends_with_blue_frame(d: &Document, what: &str) {
    let pdf = crate::cmd::rasterfx::export_pdf(d, &Default::default()).unwrap();
    let imported = render(&vectorcraft_pdf::import(&pdf).unwrap());
    let canvas = render(d);
    // Red multiplied over the blue frame is dark in both channels. The unblended paints are bright in one.
    // A pixel whose neighbors are as dark: an image's own pixels lie elsewhere at a sharp edge.
    let darkness = |x: usize, y: usize| {
        let around = (y - 1..=y + 1).flat_map(|y| (x - 1..=x + 1).map(move |x| (y * 200 + x) * 4));
        around.map(|at| canvas.pixels[at].max(canvas.pixels[at + 2])).max()
    };
    let (x, y) = (20..180).flat_map(|y| (20..180).map(move |x| (x, y))).min_by_key(|&(x, y)| darkness(x, y)).unwrap();
    let at = (y * 200 + x) * 4;
    let expected = &canvas.pixels[at..at + 3];
    let actual = &imported.pixels[at..at + 3];
    assert!(expected[0] < 16 && expected[2] < 128, "{what}, the effect darkens the blue frame: {expected:?}");
    assert_eq!(expected.len(), actual.len());
    assert!(expected.iter().zip(actual).all(|(a, b)| a.abs_diff(*b) < 16), "{what}, PDF pixel {actual:?}, canvas pixel {expected:?}");
}

#[test]
fn pdf_keeps_a_blurred_type_fill_blended_with_its_frame() {
    let offset = Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true };
    let rasterize = Effect { id: effects::RASTERIZE.into(), params: json!({"useDocumentResolution": false, "resolution": 72}), visible: true };
    let translate = Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true };
    for (what, frame_effects) in [
        ("plain frame", vec![]),
        ("blurred frame", vec![blur()]),
        ("offset frame", vec![offset]),
        ("rasterized and moved frame", vec![rasterize, translate]),
    ] {
        let mut d = Document::new(200.0, 200.0);
        let mut t = type_over_blue_frame(&mut d, frame_effects);
        t.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0).into();
        t.appearance.set_contents_at(1);
        let fill = t.appearance.fill_mut().unwrap();
        fill.blend = vectorcraft_color::BlendMode::Multiply;
        fill.effects.push(blur());
        add(&mut d, t);

        assert_pdf_blends_with_blue_frame(&d, what);
    }
}

/// A blurred fill in Multiply, alone or below a stroke, blends with the art below its path, and a fill in
/// Normal covers it.
#[test]
fn pdf_keeps_a_blurred_path_fill_blended_with_the_art_below() {
    for (stroked, multiplied) in [(false, true), (true, true), (false, false)] {
        let mut d = Document::new(200.0, 200.0);
        let back = rect(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), Color::rgb(0.0, 0.0, 1.0));
        add(&mut d, back);
        let mut n = rect(&mut d, Rect::new(60.0, 60.0, 140.0, 140.0), Color::rgb(1.0, 0.0, 0.0));
        if stroked {
            n.appearance.set_stroke(Paint::solid(Color::rgb(1.0, 1.0, 0.0)));
            n.appearance.stroke_mut().unwrap().width = 8.0;
        }
        let fill = n.appearance.fill_mut().unwrap();
        if multiplied {
            fill.blend = vectorcraft_color::BlendMode::Multiply;
        }
        fill.effects.push(blur());
        add(&mut d, n);

        let pdf = crate::cmd::rasterfx::export_pdf(&d, &Default::default()).unwrap();
        for (what, picture) in [("canvas", render(&d)), ("PDF", render(&vectorcraft_pdf::import(&pdf).unwrap()))] {
            let at = (100 * 200 + 100) * 4;
            let (red, blue) = (picture.pixels[at], picture.pixels[at + 2]);
            assert!(blue < 8 && if multiplied { red < 8 } else { red > 247 }, "{what}, stroked {stroked}, Multiply {multiplied}: {red}, {blue}");
        }
    }
}

/// The white background of the raster effects covers nothing in Multiply.
#[test]
fn pdf_keeps_a_type_strokes_multiply_shadow_blended_with_its_frame() {
    for background in [Background::Transparent, Background::White] {
        let mut d = Document::new(200.0, 200.0);
        d.raster_effects.background = background;
        let mut t = type_over_blue_frame(&mut d, vec![]);
        t.appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 8.0).into();
        t.appearance.set_contents_at(0);
        t.appearance.stroke_mut().unwrap().effects.push(Effect {
            id: "stylize.dropShadow".into(),
            params: json!({"mode": "multiply", "color": "#ff0000", "x": 30, "y": 8, "blur": 0, "opacity": 100}),
            visible: true,
        });
        add(&mut d, t);

        assert_pdf_blends_with_blue_frame(&d, &format!("Multiply shadow on a Normal stroke, {background:?} background"));
    }
}

/// With the white background of the Document Raster Effects Settings, an image of a stroke with a raster effect would
/// cover the fill under the stroke. PDF and SVG get one image of the whole object, which looks like the canvas. One
/// image holds type and its painted frame too, also when a Transform effect moves an image that the frame is.
#[test]
fn a_stroke_with_a_raster_effect_covers_no_fill_on_a_white_background_in_the_exports() {
    let stroked = |framed: bool, fx: Effect| {
        let mut d = Document::new(200.0, 200.0);
        d.raster_effects.background = Background::White;
        let mut n = if framed {
            let rasterize = effect(effects::RASTERIZE, json!({"useDocumentResolution": false, "resolution": 72}));
            type_over_blue_frame(&mut d, vec![rasterize, effect("distort.transform", json!({"moveH": 5}))])
        } else {
            rect(&mut d, Rect::new(60.0, 60.0, 140.0, 140.0), Color::rgb(0.0, 0.0, 1.0))
        };
        n.appearance.set_stroke(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        let stroke = n.appearance.stroke_mut().unwrap();
        stroke.width = 8.0;
        stroke.effects.push(fx);
        add(&mut d, n);
        d
    };
    for framed in [false, true] {
        let blurred = stroked(framed, blur());
        assert_written(&format!("a blurred stroke, framed {framed}"), &blurred);
        assert_eq!(image_places(&crate::flatten_raster_effects(&blurred).unwrap()).len(), 1, "framed {framed}: one image");
        let sharpened = stroked(framed, effect("sharpen.unsharpMask", json!({"radius": 1})));
        assert_exports_match_canvas(&format!("a sharpened stroke, framed {framed}"), &sharpened);
    }
}

/// A blue square, or type with a blue frame, with an 8 pt stroke of `color` on top. With `mode` the stroke has a
/// shadow in that blend mode, 30 pt to the right and 8 pt down. The raster effects have a white background.
fn stroked_over_blue(framed: bool, color: Color, mode: Option<&str>) -> Document {
    see_through_over_blue(framed, color, mode, [1.0, 1.0])
}

/// [`stroked_over_blue`] with the opacities `opacity` of the fill and the stroke.
fn see_through_over_blue(framed: bool, color: Color, mode: Option<&str>, opacity: [f32; 2]) -> Document {
    let mut d = Document::new(200.0, 200.0);
    d.raster_effects_ppi = 72.0;
    d.raster_effects.background = Background::White;
    let mut n =
        if framed { type_over_blue_frame(&mut d, vec![]) } else { rect(&mut d, Rect::new(40.0, 40.0, 140.0, 140.0), Color::rgb(0.0, 0.0, 1.0)) };
    let [of_fill, of_stroke] = opacity;
    if let Some(fill) = n.appearance.fill_mut() {
        fill.opacity = of_fill;
    }
    n.appearance.set_stroke(Paint::solid(color));
    let stroke = n.appearance.stroke_mut().unwrap();
    (stroke.width, stroke.opacity) = (8.0, of_stroke);
    if let Some(mode) = mode {
        let params = json!({"mode": mode, "shade": "darkness", "x": 30, "y": 8, "blur": 0, "opacity": 100});
        stroke.effects.push(effect("stylize.dropShadow", params));
    }
    add(&mut d, n);
    d
}

/// The image of the shadow of a stroke over a fill, or of type over its painted frame, would cover them with white in
/// the same way. PDF and SVG get that image below the whole object.
#[test]
fn the_shadow_of_an_upper_stroke_covers_no_paint_on_a_white_background_in_the_exports() {
    // SVG has no filter for a shadow with Darkness of a CMYK color, so the shadow becomes an image there too.
    let red = Color::cmyk(0.0, 1.0, 1.0, 0.0);
    for framed in [false, true] {
        let plain = render(&stroked_over_blue(framed, red, None));
        let d = stroked_over_blue(framed, red, Some("normal"));
        // The pixels of the object's paint that look different in `r`.
        let changed = |r: &Rendered| {
            let painted = |p: &[u8; 4]| p[..3].iter().any(|v| *v < 64);
            let pairs = plain.pixels.as_chunks::<4>().0.iter().zip(r.pixels.as_chunks::<4>().0);
            pairs.filter(|(p, q)| painted(p) && p.iter().zip(q.iter()).any(|(a, b)| a.abs_diff(*b) > 128)).count()
        };
        assert!(changed(&render(&d)) > 100, "framed {framed}: the canvas draws the shadow on the paint under the stroke");
        for (format, art) in [("PDF", crate::flatten_raster_effects(&d).unwrap()), ("SVG", crate::cmd::rasterfx::flatten_pixel_effects(&d).unwrap())]
        {
            let shown = render(&art);
            assert_eq!(image_places(&art).len(), 1, "framed {framed}, {format}: one image");
            assert_eq!(changed(&shown), 0, "framed {framed}, {format}: all of the object's paint shows");
            // Beside the path, and under the frame of the type.
            assert_eq!(shown.pixel(170, 100)[2] < 64, !framed, "framed {framed}, {format}: the shadow lies below the object");
        }
    }
}

/// The image below see-through paint holds the shadow without that paint, also as ink amounts. Where no shadow falls,
/// the paint has the color of the canvas in PDF and SVG, and the shadow shows through the stroke above it.
#[test]
fn the_image_of_a_shadow_holds_no_see_through_paint_of_its_object_in_the_exports() {
    use vectorcraft_doc::ColorMode;

    let off = |a: &Rendered, b: &Rendered, x: u32, y: u32| {
        let pairs = a.pixel(x, y).into_iter().zip(b.pixel(x, y));
        pairs.map(|(a, b)| a.abs_diff(b)).max().unwrap()
    };
    for (opacity, color_mode) in [([1.0, 0.5], ColorMode::Rgb), ([0.5, 0.5], ColorMode::Rgb), ([1.0, 0.5], ColorMode::Cmyk)] {
        let drawn = |mode| {
            let mut d = see_through_over_blue(false, Color::cmyk(0.0, 1.0, 1.0, 0.0), mode, opacity);
            d.color_mode = color_mode;
            d
        };
        let d = drawn(Some("normal"));
        let (plain, canvas) = (render(&drawn(None)), render(&d));
        // The pixels that no shadow reaches. Those next to one are left out, as an image's own pixels can lie elsewhere.
        let beside = |x: u32, y: u32| (y - 1..=y + 1).all(|y| (x - 1..=x + 1).all(|x| off(&plain, &canvas, x, y) < 2));
        let places: Vec<(u32, u32)> = (1..199).flat_map(|y| (1..199).map(move |x| (x, y))).filter(|(x, y)| beside(*x, *y)).collect();
        for part in [(38, 100), (42, 100), (60, 100)] {
            assert!(places.contains(&part), "no shadow reaches the stroke beside the fill and on it, and the fill, at {part:?}");
        }
        for (format, art) in [("PDF", crate::flatten_raster_effects(&d).unwrap()), ("SVG", crate::cmd::rasterfx::flatten_pixel_effects(&d).unwrap())]
        {
            let what = format!("opacity {opacity:?}, {color_mode:?}, {format}");
            let shown = render(&art);
            assert_eq!(image_places(&art).len(), 1, "{what}: one image");
            let changed = places.iter().filter(|(x, y)| off(&shown, &canvas, *x, *y) > 4).count();
            assert_eq!(changed, 0, "{what}: pixels beside the shadow with another color");
            // The stroke lies over its shadow here, beside the fill.
            assert!(off(&shown, &canvas, 142, 48) < 16, "{what}: the shadow shows through the stroke");
        }
    }
}

/// White covers nothing in Multiply, so the exports keep such a shadow on the fill under the stroke, as on the canvas.
#[test]
fn the_multiply_shadow_of_an_upper_stroke_falls_on_the_fill_on_a_white_background_in_the_exports() {
    let d = stroked_over_blue(false, Color::rgb(1.0, 0.0, 0.0), Some("multiply"));
    let flat = assert_exports_match_canvas("a Multiply shadow of a stroke", &d);
    assert_eq!(image_places(&flat).len(), 1);
}

/// A fill with a blur and then a Multiply shadow is one image, which holds the frame that the shadow
/// blends with.
#[test]
fn pdf_keeps_a_blurred_type_fills_multiply_shadow_blended_with_its_frame() {
    let offset = Effect { id: "path.offsetPath".into(), params: json!({"offset": 5}), visible: true };
    let rasterize = Effect { id: effects::RASTERIZE.into(), params: json!({"useDocumentResolution": false, "resolution": 72}), visible: true };
    let translate = Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true };
    for (what, frame_effects) in [
        ("plain frame", vec![]),
        ("blurred frame", vec![blur()]),
        ("offset frame", vec![offset]),
        ("rasterized and moved frame", vec![rasterize, translate]),
    ] {
        let mut d = Document::new(200.0, 200.0);
        let mut t = type_over_blue_frame(&mut d, frame_effects);
        t.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0).into();
        t.appearance.set_contents_at(1);
        let params = json!({"mode": "multiply", "color": "#ff0000", "x": 30, "y": 8, "blur": 0, "opacity": 100});
        t.appearance.fill_mut().unwrap().effects = vec![blur(), Effect { params, ..shadow() }];
        add(&mut d, t);

        assert_pdf_blends_with_blue_frame(&d, what);
    }
}

/// A Multiply fill under a Normal Inner Glow of the object blends with the art behind on the canvas,
/// and the export says that the image does not.
#[test]
fn pdf_warns_of_a_blended_fill_under_the_objects_inner_glow() {
    for blend in [vectorcraft_color::BlendMode::Multiply, vectorcraft_color::BlendMode::Normal] {
        let (mut d, mut n) = over_blue_square(false);
        n.appearance.fill_mut().unwrap().blend = blend;
        let params = json!({"mode": "normal", "color": "#888888", "blur": 4, "opacity": 75});
        n.appearance.effects.push(Effect { id: "stylize.innerGlow".into(), params, visible: true });
        add(&mut d, n);
        let r = crate::cmd::rasterfx::export_pdf_with_report(&d, &Default::default()).unwrap();
        let lost = usize::from(blend != vectorcraft_color::BlendMode::Normal);
        assert_eq!(r.warnings, vec![crate::cmd::rasterfx::BLENDS_LOST; lost], "{blend:?}");
    }
}

/// The spot ink of [`stained_blend`].
fn blend_ink() -> Paint {
    Paint::Solid { color: Color::rgb(0.8, 0.0, 0.4), swatch: Some("Ink".into()), tint: 1.0 }
}

/// A document with a spot ink, and a blend of two instances, at `x` and 60 pt to the right of it, of a
/// symbol painted with `art`. Each instance stains it with the ink at `opacity`.
fn stained_blend(art: Paint, opacity: f32, x: f64) -> (Document, Node) {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, FillLayer};

    let mut d = Document::new(200.0, 200.0);
    let swatch = Paint::solid(Color::rgb(0.8, 0.0, 0.4));
    d.swatches.push(vectorcraft_color::Swatch { name: "Ink".into(), paint: swatch, global: true, spot: true });
    let mut mark = rect(&mut d, Rect::new(0.0, 0.0, 30.0, 30.0), Color::BLACK);
    mark.appearance = Appearance::basic(art, Paint::None, 0.0).into();
    d.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(mark), dynamic: false });
    let children = [x, x + 60.0].map(|x| {
        let xf = Affine::translate((x, 80.0));
        let mut key = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf });
        key.appearance.items.push(AppearanceItem::Fill(FillLayer { opacity, ..FillLayer::new(blend_ink()) }));
        Arc::new(key)
    });
    let spec = BlendSpec { spacing: BlendSpacing::Steps(1), no_spine: true, ..Default::default() };
    let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: children.to_vec(), spec: Box::new(spec) });
    (d, blend)
}

/// An image made of an image that mixes a stain by the amounts of each ink, here one without room for the
/// steps of its blend, gives the warning in its place when it keeps the spot ink. A Rasterize effect in
/// grayscale leaves none of the ink.
#[test]
fn an_image_made_of_an_image_with_mixed_inks_warns_of_them() {
    use crate::cmd::rasterfx::{INKS_MIXED, export_pdf_with_report};
    use vectorcraft_flatten::testing::with_copied_objects;

    let rasterize = |model: &str| effect(effects::RASTERIZE, json!({"colorModel": model}));
    let (mut d, blend) = stained_blend(Paint::solid(Color::BLACK), 0.5, 40.0);
    d.symbols.push(Symbol { name: "Card".into(), art: Arc::new(blend), dynamic: false });
    let card = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::IDENTITY });
    // The Transform effect moves the image of the instance, which the effect of the group then draws.
    let card = with(with(card, rasterize("document")), effect("distort.transform", json!({"moveH": 5})));
    for (what, around, times) in [("a blur", blur(), 1), ("a grayscale image", rasterize("grayscale"), 0)] {
        let mut d = d.clone();
        let group = Node::group(d.alloc_id(), vec![Arc::new(card.clone())]);
        add(&mut d, with(group, around));
        let warnings = with_copied_objects(0, || export_pdf_with_report(&d, &Default::default())).unwrap().warnings;
        assert_eq!(warnings.iter().filter(|w| *w == INKS_MIXED).count(), times, "{what}: {warnings:?}");
    }
}

/// A composite print job warns of the images that mix a stain by the amounts of each ink when it prints
/// spot inks, and not when it prints all colors in sRGB or as a bitmap. The images have no room for the
/// steps of the blend here.
#[test]
fn composite_print_warns_of_mixed_inks_when_it_prints_spot_inks() {
    use crate::cmd::rasterfx::INKS_MIXED;
    use vectorcraft_flatten::testing::with_copied_objects;

    let (mut d, blend) = stained_blend(Paint::solid(Color::BLACK), 0.5, 40.0);
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    add(&mut d, with(blend, blur()));
    let mut s = Session::new();
    s.add_document(d, None);
    for (what, p, times) in [
        ("PDF", json!({"format": "pdf"}), 1),
        ("PostScript", json!({"format": "postscript"}), 1),
        ("sRGB", json!({"format": "pdf", "documentColors": "srgb"}), 0),
        ("bitmap", json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true, "bitmapResolution": 72}}}), 0),
    ] {
        let warnings = with_copied_objects(0, || s.execute("file.print", &p)).unwrap()["warnings"].clone();
        let printed = warnings.as_array().unwrap().iter().filter(|w| **w == INKS_MIXED).count();
        assert_eq!(printed, times, "{what}: {warnings}");
    }
}

/// PDF export and print say when an image that they write mixes a partial stain of a symbol by the amounts
/// of each ink, as in a blend whose steps are past the limit on copied objects. They do not when the image
/// is off the page, or has the steps of the blend.
#[test]
fn pdf_and_print_warn_of_a_blend_whose_stains_mix_two_inks() {
    use crate::cmd::rasterfx::{INKS_MIXED, export_pdf_with_report};
    use vectorcraft_flatten::testing::with_copied_objects;

    for (what, art, opacity, x, warned) in [
        ("half stains", Paint::solid(Color::BLACK), 0.5, 40.0, true),
        ("full stains", Paint::solid(Color::BLACK), 1.0, 40.0, false),
        ("half stains in the ink of the art", blend_ink(), 0.5, 40.0, false),
        ("half stains off the page", Paint::solid(Color::BLACK), 0.5, 2000.0, false),
    ] {
        let (mut d, blend) = stained_blend(art, opacity, x);
        let blend = with(blend, blur());

        // The same art in a symbol that only an opacity mask shows, which prints no ink.
        let mut masked = d.clone();
        masked.symbols.push(Symbol { name: "Mask".into(), art: Arc::new(blend.clone()), dynamic: false });
        let mut shown = rect(&mut masked, Rect::new(20.0, 60.0, 180.0, 140.0), Color::BLACK);
        let mask = Node::new(masked.alloc_id(), NodeKind::SymbolInstance { symbol: "Mask".into(), xf: Affine::IDENTITY });
        shown.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
        add(&mut masked, shown);

        add(&mut d, blend);
        let times = usize::from(warned);
        let exported = |d: &Document, options: &vectorcraft_pdf::PdfOptions| {
            let warnings = with_copied_objects(0, || export_pdf_with_report(d, options)).unwrap().warnings;
            warnings.iter().filter(|w| *w == INKS_MIXED).count()
        };
        assert_eq!(exported(&d, &Default::default()), times, "{what}, PDF");
        let with_steps = export_pdf_with_report(&d, &Default::default()).unwrap().warnings;
        assert!(!with_steps.iter().any(|w| w == INKS_MIXED), "{what}, PDF with the steps: {with_steps:?}");
        // A PDF/A file has the ink in process colors.
        let mut pdf_a = vectorcraft_pdf::PdfOptions { created: Some(0), ..Default::default() };
        let standard = vectorcraft_pdf::Standard::PdfA2b;
        (pdf_a.settings.standard, pdf_a.settings.compatibility) = (standard, standard.version());
        assert_eq!(exported(&d, &pdf_a), 0, "{what}, PDF/A");
        assert_eq!(exported(&masked, &Default::default()), 0, "{what} in a mask, PDF");
        let mut s = Session::new();
        s.add_document(d, None);
        for format in ["pdf", "postscript"] {
            let p = json!({"format": format, "settings": {"output": {"mode": "separations"}}});
            let warnings = with_copied_objects(0, || s.execute("file.print", &p)).unwrap()["warnings"].clone();
            let printed = warnings.as_array().unwrap().iter().filter(|w| **w == INKS_MIXED).count();
            assert_eq!(printed, times, "{what}, print as {format}: {warnings}");
        }
    }
}

/// A blue square, and over it type "H" without paint on its characters or a path.
fn over_blue_square(on_type: bool) -> (Document, Node) {
    let mut d = Document::new(200.0, 200.0);
    let square = rect(&mut d, Rect::new(5.0, 5.0, 195.0, 195.0), Color::rgb(0.0, 0.0, 1.0));
    add(&mut d, square);
    let n = if on_type {
        let style = CharStyle { size: 120.0, fill: Paint::None, ..Default::default() };
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(40.0, 140.0), "H", style))))
    } else {
        rect(&mut d, Rect::new(50.0, 50.0, 110.0, 130.0), Color::BLACK)
    };
    (d, n)
}

/// A fill or stroke with a raster effect, of type or of a path, blends with the art behind the
/// object in PDF: with its own blend mode when the effect changes it, and with that of its shadow.
#[test]
fn pdf_blends_a_fill_with_a_raster_effect_with_the_art_behind_the_object() {
    let red = || Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let shadow = || Effect {
        id: "stylize.dropShadow".into(),
        params: json!({"mode": "multiply", "color": "#ff0000", "x": 30, "y": 8, "blur": 0, "opacity": 100}),
        visible: true,
    };
    for on_type in [true, false] {
        let (mut d, mut n) = over_blue_square(on_type);
        n.appearance = Appearance::basic(red(), Paint::None, 0.0).into();
        let fill = n.appearance.fill_mut().unwrap();
        fill.blend = vectorcraft_color::BlendMode::Multiply;
        fill.effects.push(blur());
        add(&mut d, n);
        assert_pdf_blends_with_blue_frame(&d, &format!("type {on_type}, blurred Multiply fill"));

        let (mut d, mut n) = over_blue_square(on_type);
        n.appearance = Appearance::basic(red(), red(), 6.0).into();
        n.appearance.fill_mut().unwrap().effects.push(blur());
        n.appearance.stroke_mut().unwrap().effects.push(shadow());
        add(&mut d, n);
        assert_pdf_blends_with_blue_frame(&d, &format!("type {on_type}, Multiply shadow of the stroke"));

        let (mut d, mut n) = over_blue_square(on_type);
        n.appearance = Appearance::basic(red(), Paint::None, 0.0).into();
        n.appearance.fill_mut().unwrap().effects.push(blur());
        n.appearance.effects.push(shadow());
        add(&mut d, n);
        assert_pdf_blends_with_blue_frame(&d, &format!("type {on_type}, Multiply shadow of the object"));
    }
}

/// The image of a Multiply fill's Rasterize effect, moved by a Transform effect of the fill or of the
/// object, blends with the art behind the object in PDF. One image can't also hold a shadow that keeps
/// its own mode, and the export says so.
#[test]
fn pdf_blends_a_moved_rasterize_image_with_the_art_behind_the_object() {
    let rasterize = || Effect { id: effects::RASTERIZE.into(), params: json!({"useDocumentResolution": false, "resolution": 72}), visible: true };
    let moved = || Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true };
    let params = json!({"mode": "normal", "color": "#0000ff", "x": 30, "y": 8, "blur": 0, "opacity": 100});
    let shadow = || Effect { params: params.clone(), ..shadow() };
    let zero_blur = Effect { params: json!({"radius": 0}), ..blur() };
    for (on_fill, own, lost) in [
        (vec![rasterize(), moved()], vec![], 0),
        (vec![rasterize()], vec![moved()], 0),
        (vec![rasterize(), moved(), shadow()], vec![], 0),
        (vec![rasterize(), shadow(), moved()], vec![], 1),
        (vec![rasterize(), shadow(), moved(), blur()], vec![], 0),
        (vec![rasterize(), moved()], vec![zero_blur], 1),
    ] {
        let what = format!("{on_fill:?}, {own:?}");
        let (mut d, mut n) = over_blue_square(false);
        n.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0).into();
        n.appearance.effects = own;
        let fill = n.appearance.fill_mut().unwrap();
        fill.blend = vectorcraft_color::BlendMode::Multiply;
        fill.effects = on_fill;
        add(&mut d, n);
        let r = crate::cmd::rasterfx::export_pdf_with_report(&d, &Default::default()).unwrap();
        assert_eq!(r.warnings, vec![crate::cmd::rasterfx::BLENDS_LOST; lost], "{what}");
        // Red multiplies with blue to black inside the image. The image that loses the mode stays red.
        let black = |drawn: Rendered| drawn.pixel(80, 90)[..3].iter().all(|v| *v < 16);
        assert!(black(render(&d)), "{what}: the canvas");
        assert_eq!(black(render(&vectorcraft_pdf::import(&r.bytes).unwrap())), lost == 0, "{what}: the PDF");
    }
}

/// The opacity of a fill does not fade the white that its Rasterize effect paints under it.
#[test]
fn pdf_keeps_the_white_of_a_translucent_rasterized_fill_opaque() {
    let (mut d, mut n) = over_blue_square(false);
    n.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0).into();
    let fill = n.appearance.fill_mut().unwrap();
    (fill.opacity, fill.blend) = (0.5, vectorcraft_color::BlendMode::Multiply);
    let params = json!({"background": "white", "useDocumentResolution": false, "resolution": 72});
    fill.effects.push(Effect { id: effects::RASTERIZE.into(), params, visible: true });
    add(&mut d, n);
    let pdf = crate::cmd::rasterfx::export_pdf(&d, &Default::default()).unwrap();
    // Half red on white is pink, and pink multiplies with blue to half blue.
    for (what, drawn) in [("canvas", render(&d)), ("PDF", render(&vectorcraft_pdf::import(&pdf).unwrap()))] {
        let pixel = drawn.pixel(80, 90);
        assert!(pixel[0] < 16 && pixel[1] < 16 && (112..=144).contains(&pixel[2]), "{what}: {pixel:?}");
    }
}

/// The characters, and the plain stroke next to them, stay type between the images of the fills
/// that blend with the art behind. Without a blend mode, one image holds all the type.
#[test]
fn the_characters_stay_type_beside_a_blended_blurred_fill() {
    for blend in [vectorcraft_color::BlendMode::Multiply, vectorcraft_color::BlendMode::Normal] {
        let (mut d, mut n) = over_blue_square(true);
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        t.runs[0].style.fill = Paint::solid(Color::rgb(1.0, 1.0, 1.0));
        let plain = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 1.0, 0.0)), 2.0);
        let (mut lower, stroke) = (plain.items[0].clone(), plain.items[1].clone());
        let AppearanceItem::Fill(fill) = &mut lower else { panic!("the fill comes first") };
        fill.blend = blend;
        fill.effects.push(blur());
        let upper = lower.clone();
        n.appearance.items = vec![lower, stroke, upper];
        n.appearance.set_contents_at(2);
        add(&mut d, n);

        let flat = crate::flatten_raster_effects(&d).unwrap();
        let mut art = vec![];
        flat.layers[0].walk(&mut |n| match &n.kind {
            NodeKind::Text(_) => art.push(("type", n.blend, n.appearance.items.len(), n.appearance.contents_at())),
            NodeKind::Image(_) => art.push(("image", n.blend, 0, 0)),
            _ => {}
        });
        let want = if blend == vectorcraft_color::BlendMode::Multiply {
            vec![("image", blend, 0, 0), ("type", vectorcraft_color::BlendMode::Normal, 1, 1), ("image", blend, 0, 0)]
        } else {
            vec![("image", blend, 0, 0)]
        };
        assert_eq!(art, want, "{blend:?}");
    }
}

#[test]
fn over_budget_type_rows_stay_in_one_image_and_warn_about_blends() {
    use crate::cmd::rasterfx::{BLENDS_LOST, export_pdf_with_report, rows_over_budget, split_at};

    let (mut d, mut n) = over_blue_square(true);
    n.appearance = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0).into();
    let fill = n.appearance.fill_mut().unwrap();
    fill.blend = vectorcraft_color::BlendMode::Multiply;
    fill.effects.push(blur());
    let id = n.id;
    assert_eq!(split_at(&d, &n), 0);
    add(&mut d, n);

    vectorcraft_doc::live::with_copy_room(1, || {
        let n = d.node(id).unwrap();
        assert_eq!(split_at(&d, n), n.appearance.items.len());
        let flat = crate::flatten_raster_effects(&d).unwrap();
        assert!(matches!(flat.node(id).unwrap().kind, NodeKind::Image(_)));
        let pdf = export_pdf_with_report(&d, &Default::default()).unwrap();
        assert_eq!(pdf.warnings, [BLENDS_LOST]);
    });

    // The image holds the painted frame that the fill blends with.
    let n = d.node_mut(id).unwrap();
    let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 180.0)) };
    t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0)));
    vectorcraft_doc::live::with_copy_room(1, || {
        let flat = crate::flatten_raster_effects(&d).unwrap();
        assert!(matches!(flat.node(id).unwrap().kind, NodeKind::Image(_)));
    });

    // A moved Rasterize image on the frame triggers staging and still shares the type's image.
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("type") };
    t.type_path_paint.as_mut().unwrap().effects = vec![
        Effect { id: effects::RASTERIZE.into(), params: json!({"useDocumentResolution": false, "resolution": 72}), visible: true },
        Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true },
    ];
    vectorcraft_doc::live::with_copy_room(1, || {
        assert!(rows_over_budget(&d, d.node(id).unwrap()));
        let flat = crate::flatten_raster_effects(&d).unwrap();
        assert!(matches!(flat.node(id).unwrap().kind, NodeKind::Image(_)));
        let pdf = export_pdf_with_report(&d, &Default::default()).unwrap();
        assert_eq!(pdf.warnings, [BLENDS_LOST]);
    });
}

#[test]
fn pdf_warns_of_inner_glow_blends_on_translucent_fills_and_strokes() {
    use crate::cmd::rasterfx::{BLENDS_LOST, export_pdf_with_report, splits_for_blends};
    use vectorcraft_color::{Gradient, GradientPaint};

    for on_fill in [true, false] {
        for (opacity, stop_opacity, mode) in [(1.0, 1.0, "multiply"), (0.5, 1.0, "multiply"), (1.0, 0.5, "multiply"), (0.5, 1.0, "normal")] {
            let (mut d, mut n) = over_blue_square(false);
            let mut gradient = Gradient::default();
            gradient.stops[0].opacity = stop_opacity;
            let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
            let (fill, stroke) = if on_fill { (paint, Paint::None) } else { (Paint::None, paint) };
            n.appearance = Appearance::basic(fill, stroke, 6.0).into();
            let inner =
                Effect { id: "stylize.innerGlow".into(), params: json!({"mode": mode, "color": "#888888", "blur": 4, "opacity": 75}), visible: true };
            if on_fill {
                n.appearance.fill_mut().unwrap().opacity = opacity;
            } else {
                n.appearance.stroke_mut().unwrap().opacity = opacity;
            }
            let translucent = opacity < 1.0 || stop_opacity < 1.0;
            for (on_object, isolate, opaque_fill) in [(false, false, false), (true, false, false), (true, true, false), (true, false, true)] {
                let mut art = n.clone();
                art.isolate = isolate;
                if on_object {
                    art.appearance.effects.push(inner.clone());
                } else if on_fill {
                    art.appearance.fill_mut().unwrap().effects.push(inner.clone());
                } else {
                    art.appearance.stroke_mut().unwrap().effects.push(inner.clone());
                }
                let mut two_rows = art.clone();
                two_rows.appearance.items.push(Appearance::default_art().items[0].clone());
                assert!(!splits_for_blends(&two_rows));
                add(&mut d, if opaque_fill { two_rows } else { art });

                let pdf = export_pdf_with_report(&d, &Default::default()).unwrap();
                // The object's glow also paints inside a stroke, where there is no paint.
                let shows_behind = translucent || (on_object && !on_fill);
                assert_eq!(
                    pdf.warnings.iter().any(|w| w == BLENDS_LOST),
                    mode == "multiply" && shows_behind && !isolate && !opaque_fill,
                    "fill {on_fill}, opacity {opacity}, stop {stop_opacity}, mode {mode}, object {on_object}, isolate {isolate}, opaque {opaque_fill}"
                );
                d.remove(n.id).unwrap();
            }
        }
    }
}

/// Feather and Gaussian Blur with positive radii make the edges of an opaque fill translucent, and
/// type without fills of its own shows what is behind translucent characters. A Multiply Inner Glow
/// blends with the art behind in both cases, and where an effect listed before it painted past the art.
#[test]
fn pdf_warns_of_inner_glow_blends_over_soft_edges_and_translucent_characters() {
    use crate::cmd::rasterfx::{BLENDS_LOST, export_pdf_with_report};
    use vectorcraft_color::{Gradient, GradientPaint};

    let inner =
        Effect { id: "stylize.innerGlow".into(), params: json!({"mode": "multiply", "color": "#888888", "blur": 4, "opacity": 75}), visible: true };
    let warns = |d: &Document| export_pdf_with_report(d, &Default::default()).unwrap().warnings.iter().any(|w| w == BLENDS_LOST);
    for effect in ["stylize.feather", "blur.gaussian"] {
        for radius in [0, 4] {
            for on_object in [false, true] {
                let (mut d, mut n) = over_blue_square(false);
                n.appearance.fill_mut().unwrap().effects.push(Effect { id: effect.into(), params: json!({"radius": radius}), visible: true });
                if on_object {
                    n.appearance.effects.push(inner.clone());
                } else {
                    n.appearance.fill_mut().unwrap().effects.push(inner.clone());
                }
                add(&mut d, n);
                assert_eq!(warns(&d), radius > 0, "{effect}, radius {radius}, object {on_object}");
            }
        }
    }
    // Effects of the object before its glow leave an opaque fill soft edges or paint past it, and one
    // after it takes the glow into its pixels.
    let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"mode": "normal", "opacity": 50}), visible: true };
    for (own, warned) in
        [(vec![blur(), inner.clone()], true), (vec![shadow, inner.clone()], true), (vec![inner.clone(), blur()], false), (vec![inner.clone()], false)]
    {
        for on_type in [true, false] {
            let (mut d, mut n) = over_blue_square(on_type);
            if let NodeKind::Text(t) = &mut n.kind {
                t.runs[0].style.fill = Paint::solid(Color::BLACK);
            }
            n.appearance.effects = own.clone();
            add(&mut d, n);
            assert_eq!(warns(&d), warned, "type {on_type}: {own:?}");
        }
    }
    for translucent in [true, false] {
        let (mut d, mut n) = over_blue_square(true);
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        let mut gradient = Gradient::default();
        gradient.stops[0].opacity = if translucent { 0.5 } else { 1.0 };
        t.runs[0].style.fill = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
        n.appearance.effects = vec![inner.clone()];
        add(&mut d, n);
        assert_eq!(warns(&d), translucent, "translucent characters: {translucent}");
    }
}

/// The Multiply Inner Glow of a group or an image blends with the art behind it where a shadow listed
/// before the glow painted past the art, unless the object isolates its blending.
#[test]
fn pdf_warns_of_the_inner_glow_of_a_group_or_an_image_over_its_shadow() {
    use crate::cmd::rasterfx::{BLENDS_LOST, export_pdf_with_report};

    let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
    let inner = effect("stylize.innerGlow", json!({"mode": "multiply", "color": "#888888", "blur": 4, "opacity": 75}));
    let shadow = effect("stylize.dropShadow", json!({"mode": "normal", "opacity": 50}));
    let cases = [
        (vec![shadow.clone(), inner.clone()], false, true),
        (vec![shadow.clone(), inner.clone()], true, false),
        (vec![inner.clone(), shadow], false, false),
        (vec![inner], false, false),
    ];
    for on_image in [false, true] {
        for (own, isolate, warned) in &cases {
            let (mut d, square) = over_blue_square(false);
            let mut n = if on_image {
                d.images.insert("pic".into(), ImageBlob::new("image/png", png(40, 30)));
                let xf = Affine::translate((40.0, 50.0)) * Affine::scale(2.5);
                let image = ImageObject { key: "pic".into(), width: 40, height: 30, xf, link: None, placement: Default::default(), pixels: None };
                Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)))
            } else {
                Node::group(d.alloc_id(), vec![Arc::new(square)])
            };
            n.appearance.effects = own.clone();
            n.isolate = *isolate;
            add(&mut d, n);
            let pdf = export_pdf_with_report(&d, &Default::default()).unwrap();
            assert_eq!(pdf.warnings.iter().any(|w| w == BLENDS_LOST), *warned, "image {on_image}, isolated {isolate}: {own:?}");
        }
    }
}

fn inner_glow_image_member(d: &mut Document, half_transparent: bool) -> Node {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};

    let bytes = if half_transparent {
        let pixels = Image::from_raw(40, 30, ChannelLayout::Rgba, SampleType::U8, [200, 60, 160, 128].repeat(40 * 30)).unwrap();
        encode(&pixels, Format::Png, &EncodeOptions::default()).unwrap()
    } else {
        png(40, 30)
    };
    d.images.insert("pic".into(), ImageBlob::png(bytes));
    let xf = Affine::translate((40.0, 50.0)) * Affine::scale(2.5);
    let image = ImageObject { key: "pic".into(), width: 40, height: 30, xf, link: None, placement: Default::default(), pixels: None };
    Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)))
}

/// The image of a group with an Inner Glow loses the glow's blend mode where the members let the art
/// behind the group show, and the blend modes of the members that reach that art.
#[test]
fn pdf_warns_of_blends_that_a_groups_inner_glow_makes_an_image_lose_in_its_members() {
    use crate::cmd::rasterfx::{BLENDS_LOST, export_pdf_with_report};

    for (what, mode, isolate, warned) in [
        ("opaque", "multiply", false, false),
        ("filtered", "multiply", false, true),
        ("half opaque", "multiply", false, true),
        ("half opaque", "multiply", true, false),
        ("half opaque", "normal", false, false),
        ("hidden", "multiply", false, false),
        ("opaque PNG", "multiply", false, false),
        ("half-transparent PNG", "multiply", false, true),
        ("half opaque symbol", "multiply", false, true),
        ("multiplied", "normal", false, true),
        ("multiplied in an isolated group", "normal", false, false),
        ("half opaque in a glowing group", "normal", false, true),
        ("clipped by a multiplied stroke", "normal", false, true),
        ("symbol made half opaque by its instance", "multiply", false, true),
    ] {
        let (mut d, square) = over_blue_square(false);
        let mut member = match what {
            "opaque PNG" => inner_glow_image_member(&mut d, false),
            "half-transparent PNG" => inner_glow_image_member(&mut d, true),
            _ => square,
        };
        if what == "filtered" {
            let xml = concat!(
                r#"<filter id="f"><feComponentTransfer in="SourceGraphic">"#,
                r#"<feFuncA type="linear" slope="0.5"/></feComponentTransfer></filter>"#,
            );
            member.appearance.fill_mut().unwrap().effects.push(Effect { id: effects::SVG_FILTER.into(), params: json!({"xml": xml}), visible: true });
        }
        if what.starts_with("half opaque") || what == "hidden" {
            member.opacity = 0.5;
        }
        member.visible = what != "hidden";
        if what.starts_with("multiplied") {
            member.blend = vectorcraft_color::BlendMode::Multiply;
        }
        if what.ends_with("isolated group") {
            member = Node::group(d.alloc_id(), vec![Arc::new(member)]);
            member.isolate = true;
        }
        let glow = |mode: &str| Effect {
            id: "stylize.innerGlow".into(),
            params: json!({"mode": mode, "color": "#888888", "blur": 4, "opacity": 75}),
            visible: true,
        };
        if what.ends_with("glowing group") {
            member = with(Node::group(d.alloc_id(), vec![Arc::new(member)]), glow("multiply"));
        }
        if what.starts_with("clipped") {
            let mut clip = rect(&mut d, Rect::new(60.0, 60.0, 100.0, 120.0), Color::BLACK);
            clip.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0).into();
            clip.appearance.stroke_mut().unwrap().blend = vectorcraft_color::BlendMode::Multiply;
            clip.set_clipping_path(true);
            member = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
        }
        if what.contains("symbol") {
            d.symbols.push(Symbol { name: "Art".into(), art: Arc::new(member), dynamic: true });
            member = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
            if what.ends_with("by its instance") {
                member.extras_mut().symbol_overrides = vec![SymbolOverride { opacity: Some(0.5), ..Default::default() }];
            }
        }
        let beside = rect(&mut d, Rect::new(130.0, 50.0, 160.0, 130.0), Color::BLACK);
        let mut group = with(Node::group(d.alloc_id(), vec![Arc::new(member), Arc::new(beside)]), glow(mode));
        group.isolate = isolate;
        add(&mut d, group);
        let pdf = export_pdf_with_report(&d, &Default::default()).unwrap();
        assert_eq!(pdf.warnings.iter().any(|w| w == BLENDS_LOST), warned, "{what} member, {mode} glow, isolated {isolate}: {:?}", pdf.warnings);
    }
}

/// Does a PDF warn of a lost blend mode when `n`, or a group that holds it, has an Inner Glow of `mode`
/// in `d`?
fn glow_loses_blend(mut d: Document, n: Node, mode: &str, in_group: bool) -> bool {
    use crate::cmd::rasterfx::{BLENDS_LOST, export_pdf_with_report};

    let glow = Effect { id: "stylize.innerGlow".into(), params: json!({"mode": mode, "color": "#888888", "blur": 4, "opacity": 75}), visible: true };
    let n = if in_group { Node::group(d.alloc_id(), vec![Arc::new(n)]) } else { n };
    add(&mut d, with(n, glow));
    export_pdf_with_report(&d, &Default::default()).unwrap().warnings.iter().any(|w| w == BLENDS_LOST)
}

/// An Inner Glow with a blend mode blends with the art behind a mesh through its translucent points,
/// and with the art behind type inside the characters that have a stroke and no fill. Spaces draw no
/// such characters, and a tab only those of its leader.
#[test]
fn pdf_warns_of_blends_that_the_inner_glow_of_a_mesh_or_of_stroked_type_loses() {
    for in_group in [false, true] {
        for (opacity, mode, warned) in [(1.0, "multiply", false), (0.5, "multiply", true), (0.5, "normal", false)] {
            let mut d = over_blue_square(false).0;
            let mut points: Vec<_> = vectorcraft_doc::live::grid_points(Rect::new(50.0, 50.0, 110.0, 130.0), 1, 1)
                .into_iter()
                .map(|p| vectorcraft_doc::MeshPoint::new(p, Color::BLACK, 1.0, Default::default()))
                .collect();
            points[0].opacity = opacity;
            let mesh = Node::new(d.alloc_id(), NodeKind::Mesh(vectorcraft_doc::GradientMesh { rows: 1, cols: 1, points }));
            assert_eq!(glow_loses_blend(d, mesh, mode, in_group), warned, "a mesh point at {opacity}, {mode} glow, in a group {in_group}");
        }
        // Whether the letter is filled, what follows it with a stroke and no fill, the leader of the
        // tab stop, and the glow.
        for (filled, after, leader, mode, warned) in [
            (true, "", "", "multiply", false),
            (true, " \n", "", "multiply", false),
            (true, "\t", "", "multiply", false),
            (true, "\t", ". ", "multiply", true),
            (true, " \n", ". ", "multiply", false),
            (true, "H", "", "multiply", true),
            (false, "", "", "multiply", true),
            (false, "", "", "normal", false),
        ] {
            let (d, mut n) = over_blue_square(true);
            let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
            t.para.tabs = vec![vectorcraft_doc::TabStop { position: 60.0, align: Default::default(), leader: leader.into(), align_on: '.' }];
            let style = &mut t.runs[0].style;
            (style.stroke, style.stroke_width) = (Paint::solid(Color::BLACK), 2.0);
            let stroked = style.clone();
            if filled {
                style.fill = Paint::solid(Color::BLACK);
            }
            if !after.is_empty() {
                t.runs.push(vectorcraft_doc::TextRun::new(after, stroked));
            }
            let what = format!("filled type {filled}, stroked {after:?} after it, leader {leader:?}, {mode} glow, in a group {in_group}");
            assert_eq!(glow_loses_blend(d, n, mode, in_group), warned, "{what}");
        }
    }
}

/// The Inner Glow of a placed document paints in its whole frame. It blends with the art behind the
/// document unless an opaque background of the file covers the frame, as the blend modes in the file do.
#[test]
fn pdf_warns_of_blends_that_the_inner_glow_of_a_placed_document_loses() {
    use vectorcraft_color::BlendMode::{Multiply, Normal};
    use vectorcraft_doc::{LinkInfo, PlacedDocument, placed_document};

    let frame = Rect::new(0.0, 0.0, 60.0, 80.0);
    let corner = Rect::new(10.0, 10.0, 30.0, 30.0);
    let check = |mut d: Document, source: Document, art: Node, mode: &str, warned: bool, what: &str| {
        let p = PlacedDocument {
            link: LinkInfo::new("glowing.vectorcraft"),
            key: format!("engine-glowing-placed-{what}"),
            bounding: false,
            page_box: Default::default(),
            width: frame.width(),
            height: frame.height(),
            xf: Affine::translate((50.0, 50.0)),
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", vec![48]);
        placed_document::prime(&p, blob.bytes.clone(), (source, art, frame));
        d.images.insert(p.key.clone(), blob);
        let placed = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(p)));
        for in_group in [false, true] {
            assert_eq!(glow_loses_blend(d.clone(), placed.clone(), mode, in_group), warned, "{what}, in a group {in_group}");
        }
    };
    // Whether the lowest object is a clipping path, its box and opacity, and the blend modes of its
    // fill, the object above it, and the glow.
    for (clip, lowest, opacity, [fill, blend], mode, warned) in [
        (false, frame, 1.0, [Normal, Multiply], "multiply", false),
        (false, frame, 1.0, [Multiply, Normal], "normal", true),
        (false, frame, 0.5, [Normal, Normal], "multiply", true),
        (false, frame, 0.5, [Normal, Normal], "normal", false),
        (false, corner, 1.0, [Normal, Normal], "multiply", true),
        (false, corner, 1.0, [Normal, Normal], "normal", false),
        (false, corner, 1.0, [Normal, Multiply], "normal", true),
        (true, frame, 1.0, [Normal, Normal], "multiply", false),
        (true, frame, 1.0, [Multiply, Normal], "multiply", true),
        (true, frame, 0.5, [Normal, Normal], "multiply", true),
    ] {
        let mut source = Document::new(60.0, 80.0);
        let mut back = rect(&mut source, lowest, Color::rgb(1.0, 1.0, 0.0));
        back.opacity = opacity;
        back.appearance.fill_mut().unwrap().blend = fill;
        back.set_clipping_path(clip);
        let mut over = rect(&mut source, corner, Color::BLACK);
        over.blend = blend;
        let art = Node::new(source.alloc_id(), NodeKind::Group { children: vec![Arc::new(back), Arc::new(over)], clip });
        let what = format!("{lowest:?} at {opacity}, {fill:?} fill, {blend:?} over it, {mode} glow, clipping path {clip}");
        check(over_blue_square(false).0, source, art, mode, warned, &what);
    }
    for (mime, bytes, warned) in [("image/png", png(60, 80), false), ("image/jpeg", vec![0xff, 0xd8], true)] {
        let mut source = Document::new(60.0, 80.0);
        source.images.insert("pic".into(), ImageBlob::new(mime, bytes));
        let image =
            ImageObject { key: "pic".into(), width: 60, height: 80, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let back = Node::new(source.alloc_id(), NodeKind::Image(Box::new(image)));
        let over = rect(&mut source, corner, Color::BLACK);
        let art = Node::group(source.alloc_id(), vec![Arc::new(back), Arc::new(over)]);
        check(over_blue_square(false).0, source, art, "multiply", warned, mime);
    }
}

/// An effect of the object that changes its art draws all its fills and strokes in one image. Their
/// blend modes are lost in it under an Inner Glow. Under a blur of the object they stay inside the
/// object on the canvas too.
#[test]
fn pdf_warns_of_blended_fills_and_strokes_that_an_effect_of_the_object_takes_into_one_image() {
    use crate::cmd::rasterfx::{BLENDS_LOST, export_pdf_with_report};

    let glow = Effect { id: "stylize.innerGlow".into(), params: json!({"mode": "normal", "blur": 4, "opacity": 75}), visible: true };
    let multiply = Effect { params: json!({"mode": "multiply", "x": 6, "y": 6, "blur": 0, "opacity": 75}), ..shadow() };
    for on_fill in [vec![blur()], vec![blur(), multiply]] {
        for (own, warned) in [(glow.clone(), true), (blur(), false)] {
            let (mut d, mut n) = over_blue_square(false);
            n.appearance = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 6.0).into();
            let fill = n.appearance.fill_mut().unwrap();
            fill.blend = vectorcraft_color::BlendMode::Multiply;
            fill.effects = on_fill.clone();
            n.appearance.effects = vec![own];
            add(&mut d, n);
            let pdf = export_pdf_with_report(&d, &Default::default()).unwrap();
            let own = &d.layers[0].children().unwrap().last().unwrap().appearance.effects;
            assert_eq!(pdf.warnings.iter().any(|w| w == BLENDS_LOST), warned, "{on_fill:?} on the fill, {own:?} on the object");
        }
    }
}

#[test]
fn a_blended_row_splits_only_without_an_inner_glow_that_shows() {
    use crate::cmd::rasterfx::{BLENDS_LOST, export_pdf_with_report, splits_for_blends};
    use vectorcraft_color::BlendMode;

    for on_fill in [true, false] {
        for (mode, opacity, splits) in [("screen", 75, false), ("multiply", 75, false), ("screen", 0, true)] {
            let (mut d, mut n) = over_blue_square(false);
            let white = Paint::solid(Color::WHITE);
            let (fill, stroke) = if on_fill { (white, Paint::None) } else { (Paint::None, white) };
            n.appearance = Appearance::basic(fill, stroke, 6.0).into();
            let inner = Effect {
                id: "stylize.innerGlow".into(),
                params: json!({"mode": mode, "color": "#888888", "blur": 4, "opacity": opacity}),
                visible: true,
            };
            if on_fill {
                let row = n.appearance.fill_mut().unwrap();
                row.blend = BlendMode::Multiply;
                row.effects.push(inner);
            } else {
                let row = n.appearance.stroke_mut().unwrap();
                row.blend = BlendMode::Multiply;
                row.effects.push(inner);
            }
            assert_eq!(splits_for_blends(&n), splits, "fill {on_fill}, mode {mode}, opacity {opacity}");
            add(&mut d, n);
            let pdf = export_pdf_with_report(&d, &Default::default()).unwrap();
            assert_eq!(pdf.warnings.iter().any(|w| w == BLENDS_LOST), !splits, "fill {on_fill}, mode {mode}, opacity {opacity}");
        }
    }
}

/// One image holds the blur and the Multiply shadow of a fill, or of an object, so the export says
/// that the shadow does not blend with the art behind, once for all such objects. A blur listed after
/// the shadow draws it as pixels on the canvas too, and nothing is lost.
#[test]
fn pdf_warns_once_of_blend_modes_an_image_loses() {
    let shadow = Effect { params: json!({"mode": "multiply", "x": 6, "y": 6, "blur": 0, "opacity": 75}), ..shadow() };
    for (on_fill, blur_first) in [(true, true), (false, true), (true, false), (false, false)] {
        let mut d = Document::new(200.0, 200.0);
        for x in [20.0, 110.0] {
            let mut n = rect(&mut d, Rect::new(x, 40.0, x + 50.0, 90.0), Color::rgb(0.2, 0.4, 0.9));
            let both = if blur_first { vec![blur(), shadow.clone()] } else { vec![shadow.clone(), blur()] };
            if on_fill {
                n.appearance.fill_mut().unwrap().effects = both;
            } else {
                n.appearance.effects = both;
            }
            add(&mut d, n);
        }
        let r = crate::cmd::rasterfx::export_pdf_with_report(&d, &Default::default()).unwrap();
        assert_eq!(r.warnings, vec![crate::cmd::rasterfx::BLENDS_LOST; usize::from(blur_first)], "on the fill: {on_fill}, blur first: {blur_first}");
    }
}

/// The export says that images lose a blend mode only when the exported artboard shows one of them. The
/// image of a blurred symbol instance shows the symbol's live art, and the images in it that Transform
/// effects move, which are made first.
#[test]
fn pdf_warns_of_lost_blend_modes_only_on_the_artboards_that_show_them() {
    use crate::cmd::rasterfx::{BLENDS_LOST, export_pdf_with_report};
    use vectorcraft_doc::{Artboard, PatternDef};

    let multiply = Effect { params: json!({"mode": "multiply", "x": 6, "y": 6, "blur": 0, "opacity": 75}), ..shadow() };
    let rasterize = Effect { id: effects::RASTERIZE.into(), params: json!({"useDocumentResolution": false, "resolution": 72}), visible: true };
    let moved = |by: f64| Effect { id: "distort.transform".into(), params: json!({"moveH": by}), visible: true };
    let image = vec![blur(), multiply.clone()];
    let moved_image = vec![rasterize, multiply.clone(), moved(5.0)];
    let to_second = Affine::translate((300.0, 0.0));
    for (what, own, shown) in [
        ("on the first artboard", image.clone(), [true, false]),
        ("moved to the second artboard", vec![moved(300.0), blur(), multiply], [false, true]),
        ("in an unused symbol", image.clone(), [false, false]),
        ("in a symbol on the second artboard", image.clone(), [false, true]),
        ("in a pattern on the second artboard", image.clone(), [false, true]),
        ("in a blurred symbol", image, [false, false]),
        ("in a blurred symbol", moved_image.clone(), [true, false]),
        ("in a blurred group", moved_image, [true, false]),
    ] {
        let mut d = Document::new(200.0, 200.0);
        let second = Artboard { id: 2, rect: Rect::new(300.0, 0.0, 500.0, 200.0), ..d.artboards[0].clone() };
        d.artboards.push(second);
        let mut n = rect(&mut d, Rect::new(20.0, 20.0, 50.0, 50.0), Color::rgb(0.2, 0.4, 0.9));
        n.appearance.effects = own.clone();
        if what.contains("symbol") {
            d.symbols.push(Symbol { name: "Art".into(), art: Arc::new(n), dynamic: false });
            let xf = if what.ends_with("second artboard") { to_second } else { Affine::IDENTITY };
            n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Art".into(), xf });
        } else if what.contains("pattern") {
            let tile = Rect::new(0.0, 0.0, 70.0, 70.0);
            d.patterns.push(PatternDef { tile, ..PatternDef::new("Art", vec![Arc::new(n)]) });
            n = rect(&mut d, Rect::new(310.0, 10.0, 450.0, 150.0), Color::BLACK);
            let paint = Paint::Pattern { pattern: "Art".into(), xf: Affine::IDENTITY };
            n.appearance = Appearance::basic(paint, Paint::None, 0.0).into();
        } else if what.contains("group") {
            n = Node::group(d.alloc_id(), vec![Arc::new(n)]);
        }
        if what.contains("blurred") {
            n = with(n, blur());
        }
        if !what.contains("unused") {
            add(&mut d, n);
        }
        // Each artboard shows an object of its own.
        for x in [160.0, 460.0] {
            let beside = rect(&mut d, Rect::new(x, 160.0, x + 20.0, 180.0), Color::BLACK);
            add(&mut d, beside);
        }
        let warned = [0, 1].map(|artboard| {
            let opts = vectorcraft_pdf::PdfOptions { artboards: Some(vec![artboard]), ..Default::default() };
            export_pdf_with_report(&d, &opts).unwrap().warnings.iter().any(|w| w == BLENDS_LOST)
        });
        assert_eq!(warned, shown, "{what}: {own:?}");
    }
}

/// How often the PDF export of `d` warns that an image loses a blend mode.
fn blend_warnings(d: &Document) -> usize {
    let r = crate::cmd::rasterfx::export_pdf_with_report(d, &Default::default()).unwrap();
    r.warnings.iter().filter(|w| *w == crate::cmd::rasterfx::BLENDS_LOST).count()
}

fn white_rasterize() -> Effect {
    Effect { id: effects::RASTERIZE.into(), params: json!({"background": "white"}), visible: true }
}

/// A Rasterize effect with a white background covers the soft edges of a blurred fill, so a Multiply
/// Inner Glow over it has nothing behind the object to blend with. A blur after it softens the edges of
/// the background too.
#[test]
fn pdf_does_not_warn_of_an_inner_glow_over_a_white_rasterize_background() {
    let inner =
        Effect { id: "stylize.innerGlow".into(), params: json!({"mode": "multiply", "color": "#888888", "blur": 4, "opacity": 75}), visible: true };
    for on_object in [false, true] {
        for (what, fx, warnings) in [("white last", [blur(), white_rasterize()], 0), ("blur last", [white_rasterize(), blur()], 1)] {
            let (mut d, mut n) = over_blue_square(false);
            let fill = n.appearance.fill_mut().unwrap();
            fill.effects = fx.to_vec();
            if on_object {
                n.appearance.effects.push(inner.clone());
            } else {
                fill.effects.push(inner.clone());
            }
            add(&mut d, n);
            assert_eq!(blend_warnings(&d), warnings, "{what}, on the object: {on_object}");
        }
        // The background covers what shows through a translucent fill too.
        for (background, warnings) in [("white", 0), ("transparent", 1)] {
            let (mut d, mut n) = over_blue_square(false);
            let fill = n.appearance.fill_mut().unwrap();
            fill.opacity = 0.5;
            let rasterize = Effect { params: json!({"background": background}), ..white_rasterize() };
            let fx = vec![rasterize, inner.clone()];
            if on_object {
                n.appearance.effects = fx;
            } else {
                fill.effects = fx;
            }
            add(&mut d, n);
            assert_eq!(blend_warnings(&d), warnings, "translucent, {background} background, on the object: {on_object}");
        }
    }
}

/// Nothing lies behind the one image of a path that isolates its blending, so a Multiply fill whose
/// Rasterize image a Transform effect moves loses nothing there. With a copy, one image lies over the
/// other.
#[test]
fn pdf_does_not_warn_of_the_only_image_of_an_isolated_path() {
    for (isolate, copies, warnings) in [(true, 0, 0), (true, 1, 1), (false, 0, 1)] {
        let (mut d, mut n) = over_blue_square(false);
        let fill = n.appearance.fill_mut().unwrap();
        fill.blend = vectorcraft_color::BlendMode::Multiply;
        fill.effects = vec![
            Effect { id: effects::RASTERIZE.into(), params: json!({}), visible: true },
            Effect { params: json!({"mode": "normal", "x": 6, "y": 6, "blur": 0, "opacity": 75}), ..shadow() },
            Effect { id: "distort.transform".into(), params: json!({"moveH": 5, "copies": copies}), visible: true },
        ];
        n.isolate = isolate;
        add(&mut d, n);
        assert_eq!(blend_warnings(&d), warnings, "isolated: {isolate}, copies: {copies}");
    }
}

/// A stroke of no weight draws the white background of its Rasterize effect as an image beside the path of
/// the fill, on either side of it, and each of the two keeps its blend mode. Without a background the
/// stroke draws nothing, and one image holds what the path draws.
#[test]
fn a_fill_stays_a_path_beside_the_image_of_a_stroke_of_no_weight() {
    use vectorcraft_color::BlendMode::{Multiply, Normal};

    let clear = || Effect { params: json!({}), ..white_rasterize() };
    for (what, fill, stroke, below, fx, drawn) in [
        ("a Multiply stroke", Normal, Multiply, false, white_rasterize(), vec![("path", Normal), ("image", Multiply)]),
        ("a Multiply fill", Multiply, Normal, false, white_rasterize(), vec![("path", Multiply), ("image", Normal)]),
        ("a stroke below the fill", Normal, Normal, true, white_rasterize(), vec![("image", Normal), ("path", Normal)]),
        ("a stroke without a background", Normal, Multiply, false, clear(), vec![("image", Normal)]),
    ] {
        let (mut d, mut n) = over_blue_square(false);
        n.appearance.fill_mut().unwrap().blend = fill;
        let mut row = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 0.0);
        row.blend = stroke;
        row.effects = vec![fx];
        n.appearance.items.insert(usize::from(!below), AppearanceItem::Stroke(row));
        let id = n.id;
        add(&mut d, n);

        let flat = crate::flatten_raster_effects(&d).unwrap();
        let mut written = vec![];
        flat.node(id).unwrap().walk(&mut |n| match n.kind {
            NodeKind::Path { .. } => written.push(("path", n.blend)),
            NodeKind::Image(_) => written.push(("image", n.blend)),
            _ => {}
        });
        assert_eq!(written, drawn, "{what}");
        assert_eq!(blend_warnings(&d), 0, "{what}");
    }
}

/// On type too, a stroke of no weight with a blend mode becomes an image of its own, below or above the
/// characters, which stay type with the fill. Without a blend mode to keep, one image holds them all.
#[test]
fn type_keeps_the_blend_mode_of_a_stroke_of_no_weight() {
    use vectorcraft_color::BlendMode::{Multiply, Normal};

    for (blend, below, drawn) in [
        (Multiply, false, vec![("type", Normal), ("image", Multiply)]),
        (Multiply, true, vec![("image", Multiply), ("type", Normal)]),
        (Normal, false, vec![("image", Normal)]),
    ] {
        let (mut d, mut n) = over_blue_square(true);
        let mut look = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
        look.items.truncate(1);
        let mut row = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 0.0);
        row.blend = blend;
        row.effects = vec![white_rasterize()];
        look.items.insert(usize::from(!below), AppearanceItem::Stroke(row));
        look.set_contents_at(usize::from(below));
        n.appearance = look.into();
        let id = n.id;
        add(&mut d, n);

        let flat = crate::flatten_raster_effects(&d).unwrap();
        let mut written = vec![];
        flat.node(id).unwrap().walk(&mut |n| match n.kind {
            NodeKind::Text(_) => written.push(("type", n.blend)),
            NodeKind::Image(_) => written.push(("image", n.blend)),
            _ => {}
        });
        assert_eq!(written, drawn, "{blend:?}, below the characters: {below}");
        assert_eq!(blend_warnings(&d), 0, "{blend:?}, below the characters: {below}");
    }
}

/// The path of a fill and the image of a stroke, also one of no weight, never knock each other out, whatever
/// Knockout Group is on the path and on the group around it.
#[test]
fn a_fill_and_the_image_of_a_stroke_are_one_knockout_element() {
    for weight in [0.0, 4.0] {
        for (outer, own) in [(Knockout::On, Knockout::Neutral), (Knockout::On, Knockout::On), (Knockout::Neutral, Knockout::On)] {
            let (mut d, mut n) = over_blue_square(false);
            let mut row = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), weight);
            row.blend = vectorcraft_color::BlendMode::Multiply;
            row.effects = vec![white_rasterize()];
            n.appearance.items.push(AppearanceItem::Stroke(row));
            n.knockout = own;
            let id = n.id;
            let mut around = Node::group(d.alloc_id(), vec![Arc::new(n)]);
            around.knockout = outer;
            let around_id = around.id;
            add(&mut d, around);

            let flat = crate::flatten_raster_effects(&d).unwrap();
            let split = flat.node(id).unwrap();
            let what = format!("weight {weight}, {own:?} in {outer:?}");
            assert_eq!(split.children().map(Vec::len), Some(2), "{what}");
            assert_eq!([flat.node(around_id).unwrap().knockout, split.knockout], [outer, Knockout::Off], "{what}");
        }
    }
}

/// The image of a path has the blend mode of its stroke of no weight with a white Rasterize background
/// when no other fill or stroke draws.
#[test]
fn the_image_of_a_path_blends_as_the_only_row_that_draws() {
    let multiply = vectorcraft_color::BlendMode::Multiply;
    let (mut d, mut n) = over_blue_square(false);
    let mut row = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 0.0);
    row.blend = multiply;
    row.effects = vec![white_rasterize()];
    n.appearance.items.clear();
    n.appearance.items.push(AppearanceItem::Stroke(row));
    let id = n.id;
    add(&mut d, n);
    let flat = crate::flatten_raster_effects(&d).unwrap();
    assert_eq!(flat.node(id).unwrap().blend, multiply);
    assert_eq!(blend_warnings(&d), 0);
}

/// PDF export warns only when artwork with nonzero opacity uses the symbol or pattern.
#[test]
fn pdf_warns_of_lost_blend_modes_only_in_symbols_and_patterns_it_writes() {
    let multiply = Effect { params: json!({"mode": "multiply", "x": 6, "y": 6, "blur": 0, "opacity": 75}), ..shadow() };
    for in_pattern in [false, true] {
        for (opacity, warnings) in [(None, 0), (Some(0.0), 0), (Some(1.0), 1)] {
            let (mut d, mut n) = over_blue_square(false);
            n.appearance.effects = vec![blur(), multiply.clone()];
            let name = "Blurred square";
            Arc::make_mut(&mut d.layers[0]).name = Some(name.into());
            d.title = name.into();
            let user = if in_pattern {
                let tile = Rect::new(40.0, 40.0, 140.0, 140.0);
                d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new(name, vec![Arc::new(n)]) });
                let mut user = rect(&mut d, Rect::new(20.0, 20.0, 180.0, 180.0), Color::BLACK);
                user.appearance.fill_mut().unwrap().paint = Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
                user
            } else {
                d.symbols.push(Symbol { name: name.into(), art: Arc::new(n), dynamic: false });
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })
            };
            if let Some(opacity) = opacity {
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(user)]);
                group.opacity = opacity;
                add(&mut d, group);
            }
            assert_eq!(blend_warnings(&d), warnings, "in a pattern: {in_pattern}, group opacity: {opacity:?}");
        }
    }
}

#[test]
fn pdf_warns_of_lost_blend_modes_only_in_groups_that_show_art() {
    let multiply = Effect { params: json!({"mode": "multiply", "x": 6, "y": 6, "blur": 0, "opacity": 75}), ..shadow() };
    for (opacity, warnings) in [(0.0, 0), (1.0, 1)] {
        let (mut d, mut n) = over_blue_square(false);
        n.appearance.effects = vec![blur(), multiply.clone()];
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(n)]);
        group.opacity = opacity;
        add(&mut d, group);
        assert_eq!(blend_warnings(&d), warnings, "group opacity: {opacity}");
    }
}

/// PDF export warns for the art on the pages it writes, their bleed included, and not for the art on
/// another artboard or off all of them. The printer's marks reach past the bleed and show no art.
#[test]
fn pdf_warns_of_lost_blend_modes_only_on_the_pages_it_writes() {
    let multiply = Effect { params: json!({"mode": "multiply", "x": 6, "y": 6, "blur": 0, "opacity": 75}), ..shadow() };
    let warnings = |x: f64, artboards: Option<Vec<usize>>, bleed: bool| {
        let (mut d, _) = over_blue_square(false);
        let mut second = d.artboards[0].clone();
        second.id += 1;
        second.rect = Rect::new(500.0, 0.0, 700.0, 200.0);
        d.artboards.push(second);
        d.setup.bleed = [0.0, 0.0, 0.0, 72.0];
        let mut n = rect(&mut d, Rect::new(x, 50.0, x + 30.0, 80.0), Color::BLACK);
        n.appearance.effects = vec![blur(), multiply.clone()];
        add(&mut d, n);
        let mut opts = vectorcraft_pdf::PdfOptions { artboards, ..Default::default() };
        opts.settings.bleed.use_document = bleed;
        opts.settings.marks.trim = true;
        let r = crate::cmd::rasterfx::export_pdf_with_report(&d, &opts).unwrap();
        r.warnings.iter().filter(|w| *w == crate::cmd::rasterfx::BLENDS_LOST).count()
    };
    for (what, x, bleed, [first, second, all]) in [
        ("on the first artboard", 50.0, false, [1, 0, 1]),
        ("on the second artboard", 550.0, false, [0, 1, 1]),
        ("in the bleed of the second artboard", 755.0, true, [0, 1, 1]),
        ("beside the second artboard", 755.0, false, [0, 0, 0]),
        ("off all artboards", 1000.0, true, [0, 0, 0]),
    ] {
        assert_eq!(warnings(x, Some(vec![0]), bleed), first, "{what}, the first page");
        assert_eq!(warnings(x, Some(vec![1]), bleed), second, "{what}, the second page");
        assert_eq!(warnings(x, None, bleed), all, "{what}, both pages");
    }
}

/// One image of area type and its painted frame has the resolution that the frame's Rasterize effect
/// asks for, which is finer than the document's.
#[test]
fn an_image_of_type_and_its_frame_has_the_resolution_of_the_frames_rasterize() {
    let (mut d, _) = over_blue_square(true);
    d.raster_effects_ppi = 72.0;
    let rasterize = Effect { id: effects::RASTERIZE.into(), params: json!({"useDocumentResolution": false, "resolution": 144}), visible: true };
    let mut n = type_over_blue_frame(&mut d, vec![rasterize]);
    n.appearance = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0).into();
    let fill = n.appearance.fill_mut().unwrap();
    fill.blend = vectorcraft_color::BlendMode::Multiply;
    fill.effects.push(blur());
    let id = n.id;
    add(&mut d, n);
    // Without room for the outlines of the fill, the type and its frame go into one image.
    let (flat, _) = vectorcraft_doc::live::with_copy_room(1, || crate::flatten_raster_effects(&d).unwrap());
    let NodeKind::Image(image) = &flat.node(id).unwrap().kind else { panic!("one image") };
    let [a, b, ..] = image.xf.as_coeffs();
    let ppi = 72.0 / a.hypot(b);
    assert!((ppi - 144.0).abs() < 1.0, "{ppi} ppi");
}

#[test]
fn pdf_keeps_the_blend_mode_of_a_fill_with_a_blurred_shadow() {
    use crate::cmd::rasterfx::{BLENDS_LOST, export_pdf_with_report};

    let (mut d, mut n) = over_blue_square(false);
    let fill = n.appearance.fill_mut().unwrap();
    fill.blend = vectorcraft_color::BlendMode::Multiply;
    let mut shadow = shadow();
    shadow.params["mode"] = json!("normal");
    fill.effects = vec![shadow, blur()];
    add(&mut d, n);
    let pdf = export_pdf_with_report(&d, &Default::default()).unwrap();
    assert!(!pdf.warnings.iter().any(|w| w == BLENDS_LOST), "{:?}", pdf.warnings);
}

#[test]
fn pdf_keeps_the_glyph_clip_with_raster_effects_on_the_types_own_paint() {
    for case in 0..8 {
        let (stroke, layer, whole) = (case & 1 != 0, case & 2 != 0, case & 4 != 0);
        let what = format!("stroke {stroke}, layer {layer}, on the type as a whole {whole}");
        let mut d = Document::new(200.0, 200.0);
        let text = TextObject::point(Point::new(35.0, 145.0), "H", CharStyle { size: 130.0, ..Default::default() });
        let mut clip = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let (fill, line) = if stroke { (Paint::None, red) } else { (red, Paint::None) };
        clip.appearance = Appearance::basic(fill, line, if stroke { 4.0 } else { 0.0 }).into();
        let effect = if stroke { shadow() } else { blur() };
        clip.appearance.effects_mut((!whole).then_some(usize::from(stroke))).unwrap().push(effect);
        let region = effects::clip_region_path(&clip).unwrap();
        let blue = rect(&mut d, Rect::new(75.0, 0.0, 200.0, 200.0), Color::rgb(0.0, 0.0, 1.0));
        if layer {
            add(&mut d, clip);
            add(&mut d, blue);
            Arc::make_mut(&mut d.layers[0]).set_clips(true);
        } else {
            let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(blue)], clip: true });
            add(&mut d, group);
        }

        let flat = crate::flatten_raster_effects(&d).unwrap();
        let mut clips = Vec::new();
        flat.layers[0].walk(&mut |n| {
            if n.clips()
                && let Some(first) = n.children().and_then(|ch| ch.first())
            {
                clips.push(effects::clip_outline(first));
            }
        });
        assert_eq!(clips, vec![effects::clip_outline(&region)], "{what}");
        let pdf = crate::cmd::rasterfx::export_pdf(&d, &Default::default()).unwrap();
        let imported = vectorcraft_pdf::import(&pdf).unwrap();
        assert!(mean_diff(&render(&d), &render(&imported)) < 0.02, "{what}");
    }
}

/// A 200 pt page filled with `color`.
fn page(color: Color) -> Document {
    let mut d = Document::new(200.0, 200.0);
    let back = rect(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), color);
    add(&mut d, back);
    d
}

fn dark_page() -> Document {
    page(Color::rgb(0.1, 0.1, 0.3))
}

/// The square from 40 to 160 pt with a black stroke of `width`, or without a `width` a red fill at 50%
/// opacity, whose own effects are `fx`.
fn painted_square(d: &mut Document, width: Option<f64>, fx: Vec<Effect>) -> Node {
    let mut look = match width {
        Some(width) => Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width),
        None => Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
    };
    look.fill_mut().unwrap().opacity = 0.5;
    *look.effects_mut(Some(usize::from(width.is_some()))).unwrap() = fx;
    Node::path(d.alloc_id(), shapes::rectangle(Rect::new(40.0, 40.0, 160.0, 160.0)), look)
}

/// A clip group with the clipping path `clip` and a blue rectangle.
fn clipping_blue(d: &mut Document, clip: Node) -> Node {
    let blue = rect(d, Rect::new(80.0, 80.0, 190.0, 190.0), Color::rgb(0.0, 0.0, 1.0));
    Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(blue)], clip: true })
}

/// A Rasterize effect on white with 10 pt around the art.
fn on_white() -> Effect {
    Effect { id: effects::RASTERIZE.into(), params: json!({"background": "white", "addAround": 10.0}), visible: true }
}

/// What a clipping path paints with raster effects reads back from PDF as the canvas draws it, and the
/// art stays clipped to the path, whether or not the path is marked as a clipping path.
#[test]
fn pdf_writes_the_raster_effects_of_a_clipping_paths_fill_and_strokes() {
    for marked in [true, false] {
        let cases = [
            ("Drop Shadow on the fill", None, vec![shadow()]),
            ("white Rasterize on a weighted stroke", Some(4.0), vec![on_white()]),
            ("white Rasterize on a stroke of no weight", Some(0.0), vec![on_white()]),
            // The bake makes a group of pieces of these clipping paths.
            ("white Rasterize after Offset Path", Some(0.0), vec![effect("path.offsetPath", json!({"offset": -20})), on_white()]),
            ("white Rasterize before a rotation", Some(0.0), vec![on_white(), effect("distort.transform", json!({"rotate": 30}))]),
        ];
        for (what, width, fx) in cases {
            let mut d = if width.is_some() { dark_page() } else { page(Color::WHITE) };
            let mut clip = painted_square(&mut d, width, fx);
            clip.set_clipping_path(marked);
            let group = clipping_blue(&mut d, clip);
            add(&mut d, group);
            assert_written(&format!("{what}, marked {marked}"), &d);
        }
    }
}

#[test]
fn pdf_keeps_the_shadow_of_a_clipping_paths_fill_inside_a_knockout_group() {
    let mut d = page(Color::WHITE);
    let mut clip = painted_square(&mut d, None, vec![shadow()]);
    clip.set_clipping_path(true);
    let group = clipping_blue(&mut d, clip);
    let mut around = Node::group(d.alloc_id(), vec![Arc::new(group)]);
    around.knockout = Knockout::On;
    add(&mut d, around);
    assert_written("Drop Shadow on a clipping path's fill inside a knockout group", &d);
}

#[test]
fn pdf_places_a_clipping_paths_rasterized_stroke_with_an_outline_stroke_on_its_fill() {
    let mut d = dark_page();
    let mut clip = painted_square(&mut d, Some(4.0), vec![on_white(), effect("distort.transform", json!({"rotate": 30}))]);
    let fill = clip.appearance.fill_mut().unwrap();
    fill.paint = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    fill.effects.push(effect("path.outlineStroke", json!({})));
    let group = clipping_blue(&mut d, clip);
    add(&mut d, group);
    assert_written("Outline Stroke on the fill and rotated white Rasterize on the stroke", &d);
}

/// The image of a clipping path's own Rasterize effect moves with the Transform effect after it, as on
/// the canvas.
#[test]
fn pdf_places_the_rasterize_image_of_a_clipping_path_by_its_transform() {
    for marked in [true, false] {
        let mut d = dark_page();
        let mut clip = painted_square(&mut d, Some(4.0), vec![]);
        clip.appearance.effects = vec![on_white(), effect("distort.transform", json!({"rotate": 30}))];
        clip.set_clipping_path(marked);
        let group = clipping_blue(&mut d, clip);
        add(&mut d, group);
        assert_written(&format!("marked {marked}"), &d);
    }
}

#[test]
fn pdf_keeps_the_hole_of_a_compound_clipping_path_with_a_drop_shadow() {
    for marked in [true, false] {
        let mut d = page(Color::WHITE);
        let square = painted_square(&mut d, None, vec![shadow()]);
        let children = [Rect::new(40.0, 40.0, 160.0, 160.0), Rect::new(83.0, 83.0, 150.0, 150.0)]
            .into_iter()
            .map(|r| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::default())))
            .collect();
        let mut clip = Node::new(square.id, NodeKind::Compound { children, rule: FillRule::EvenOdd });
        clip.appearance = square.appearance.clone();
        clip.set_clipping_path(marked);
        let group = clipping_blue(&mut d, clip);
        add(&mut d, group);
        assert_written(&format!("marked {marked}"), &d);
        let pdf = crate::cmd::rasterfx::export_pdf(&d, &Default::default()).unwrap();
        let written = render(&vectorcraft_pdf::import(&pdf).unwrap());
        let (hole, ring) = (written.pixel(120, 120), written.pixel(155, 120));
        assert!(hole[0] > 240 && hole[2] > 240, "the hole shows the page: {hole:?}");
        assert!(ring[0] < 15 && ring[2] > 240, "the blue art shows beside the hole: {ring:?}");
    }
}

/// In a knockout group, a clip group and its clipping path's stroke are one element: the translucent
/// stroke blends over the clipped art instead of knocking it out.
#[test]
fn pdf_keeps_a_clip_group_with_a_painted_clipping_path_one_knockout_element() {
    let mut d = page(Color::WHITE);
    let mut clip = painted_square(&mut d, Some(24.0), vec![shadow()]);
    clip.appearance.stroke_mut().unwrap().opacity = 0.5;
    clip.set_clipping_path(true);
    let group = clipping_blue(&mut d, clip);
    let id = group.id;
    let mut around = Node::group(d.alloc_id(), vec![Arc::new(group)]);
    around.knockout = Knockout::On;

    // The same art in a symbol.
    let mut in_symbol = page(Color::WHITE);
    in_symbol.raise_next_id(d.peek_next_id());
    in_symbol.symbols.push(Symbol { dynamic: false, name: "Knockout".into(), art: Arc::new(around.clone()) });
    let instance = Node::new(in_symbol.alloc_id(), NodeKind::SymbolInstance { symbol: "Knockout".into(), xf: Affine::IDENTITY });
    add(&mut in_symbol, instance);
    let flat = crate::flatten_raster_effects(&in_symbol).unwrap();
    let apart = &flat.symbols[0].art.children().unwrap()[0];
    assert_eq!((apart.clips(), apart.knockout), (false, Knockout::Off), "in a symbol");

    let mut in_mask = page(Color::WHITE);
    in_mask.raise_next_id(d.peek_next_id());
    let mut masked = rect(&mut in_mask, Rect::new(40.0, 40.0, 200.0, 200.0), Color::BLACK);
    let masked_id = masked.id;
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(around.clone(), true)));
    add(&mut in_mask, masked);
    let flat = crate::flatten_raster_effects(&in_mask);
    let apart = flat.as_ref().and_then(|d| d.node(masked_id)).and_then(|n| n.extras().mask.as_ref()).and_then(|m| m.art.children()?.first());
    assert_eq!(apart.map(|n| (n.clips(), n.knockout)), Some((false, Knockout::Off)), "in an opacity mask");

    add(&mut d, around);
    let flat = crate::flatten_raster_effects(&d).unwrap();
    let apart = flat.node(id).unwrap();
    assert!(!apart.clips(), "the stroke is taken apart from the clip");
    assert_eq!(apart.knockout, Knockout::Off);
    assert_eq!(apart.children().unwrap()[0].knockout, Knockout::On);
    let pdf = crate::cmd::rasterfx::export_pdf(&d, &Default::default()).unwrap();
    let written = render(&vectorcraft_pdf::import(&pdf).unwrap()).pixel(154, 120);
    assert!(i32::from(written[2]) - i32::from(written[0]) > 60, "the stroke shows the blue art under it: {written:?}");
    assert!(mean_diff(&render(&d), &render(&vectorcraft_pdf::import(&pdf).unwrap())) < 0.02);
}

/// The fill and the stroke of a clipping path become objects of their own: the fill has the data and
/// events of the path, and both have its link.
#[test]
fn raster_preparation_writes_a_clipping_paths_attributes_once() {
    let mut d = page(Color::WHITE);
    let mut clip = painted_square(&mut d, None, vec![blur()]);
    *clip.appearance.stroke_mut().unwrap() = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 4.0);
    clip.edit_attrs(|a| {
        a.url = "https://example.com/".into();
        a.data = vec![("part".into(), "frame".into())];
    });
    clip.set_clipping_path(true);
    let group = clipping_blue(&mut d, clip);
    add(&mut d, group);
    let flat = crate::flatten_raster_effects(&d).unwrap();
    let (mut data, mut links) = (0, 0);
    flat.layers[0].walk(&mut |n| {
        if let Some(attrs) = &n.extras().attrs {
            data += usize::from(!attrs.data.is_empty());
            links += usize::from(!attrs.url.is_empty());
        }
    });
    assert_eq!((data, links), (1, 2));
}

/// A Pathfinder effect does not run on a clip group, nor on the group its clipping path's paint and
/// its art become for the file.
#[test]
fn pdf_leaves_out_the_pathfinder_effect_of_a_clip_group_with_a_painted_clipping_path() {
    let mut d = dark_page();
    let mut clip = painted_square(&mut d, Some(0.0), vec![on_white()]);
    clip.set_clipping_path(true);
    let mut group = clipping_blue(&mut d, clip);
    group.appearance.effects.push(effect("pathfinder.intersect", json!({})));
    let id = group.id;
    add(&mut d, group);
    assert_written("Pathfinder on the clip group", &d);
    let flat = crate::flatten_raster_effects(&d).unwrap();
    let apart = flat.node(id).unwrap();
    assert!(!apart.clips() && apart.appearance.effects.is_empty(), "{:?}", apart.appearance.effects);
}

/// The result of a Pathfinder effect on a clipping layer, whose clipping path takes part in it, reads
/// back from PDF as the canvas draws it.
#[test]
fn pdf_matches_the_canvas_for_a_clipping_layer_with_a_pathfinder_effect() {
    let mut d = dark_page();
    let mut clip = painted_square(&mut d, Some(0.0), vec![on_white()]);
    clip.set_clipping_path(true);
    let blue = rect(&mut d, Rect::new(80.0, 80.0, 190.0, 190.0), Color::rgb(0.0, 0.0, 1.0));
    let mut layer = Node::layer(d.alloc_id(), "Clipping", vectorcraft_doc::LayerColor::Preset(0));
    *layer.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(blue)];
    layer.set_clips(true);
    layer.appearance.effects.push(effect("pathfinder.intersect", json!({})));
    d.layers.push(Arc::new(layer));
    let pdf = crate::cmd::rasterfx::export_pdf(&d, &Default::default()).unwrap();
    assert!(mean_diff(&render(&d), &render(&vectorcraft_pdf::import(&pdf).unwrap())) < 0.02);
}

#[test]
fn pdf_writes_sublayers_when_rasterizing_a_clipping_layers_stroke() {
    let mut d = Document::new(200.0, 200.0);
    let mut clip = painted_square(&mut d, Some(4.0), vec![on_white()]);
    clip.set_clipping_path(true);
    let mut layer = Node::layer(d.alloc_id(), "Clipping", vectorcraft_doc::LayerColor::Preset(0));
    let mut children = vec![Arc::new(clip)];
    for (name, visible, x) in [("Visible sublayer", true, 60.0), ("Hidden sublayer", false, 100.0)] {
        let mut sub = Node::layer(d.alloc_id(), name, vectorcraft_doc::LayerColor::Preset(0));
        sub.visible = visible;
        let art = rect(&mut d, Rect::new(x, 60.0, x + 20.0, 80.0), Color::BLACK);
        sub.children_mut().unwrap().push(Arc::new(art));
        children.push(Arc::new(sub));
    }
    *layer.children_mut().unwrap() = children;
    layer.set_clips(true);
    d.layers = vec![Arc::new(layer)];

    let mut opts = vectorcraft_pdf::PdfOptions::default();
    opts.settings.create_layers = true;
    let pdf = crate::cmd::rasterfx::export_pdf(&d, &opts).unwrap();
    let back = vectorcraft_pdf::import(&pdf).unwrap();
    let layer = back.layers.iter().find(|n| n.name.as_deref() == Some("Clipping")).unwrap();
    let sublayers: Vec<_> = layer
        .children()
        .unwrap()
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Layer { .. }))
        .map(|n| (n.name.as_deref(), n.visible, !n.children().unwrap().is_empty()))
        .collect();
    assert_eq!(sublayers, [(Some("Visible sublayer"), true, true), (Some("Hidden sublayer"), false, true)]);
}

/// The image of the shadow of a layer with Knockout Group on leaves its sublayers, a hidden one too, as
/// layers of the PDF.
#[test]
fn pdf_writes_the_sublayers_of_a_knockout_layer_with_a_shadow() {
    let mut d = Document::new(200.0, 200.0);
    let mut layer = Node::layer(d.alloc_id(), "Main", vectorcraft_doc::LayerColor::Preset(0));
    for (name, visible, x) in [("Visible sublayer", true, 60.0), ("Hidden sublayer", false, 100.0)] {
        let mut sub = Node::layer(d.alloc_id(), name, vectorcraft_doc::LayerColor::Preset(0));
        sub.visible = visible;
        let art = rect(&mut d, Rect::new(x, 60.0, x + 20.0, 80.0), Color::BLACK);
        sub.children_mut().unwrap().push(Arc::new(art));
        layer.children_mut().unwrap().push(Arc::new(sub));
    }
    layer.knockout = vectorcraft_doc::Knockout::On;
    let layer = with(layer, shadow());
    d.layers = vec![Arc::new(layer)];

    let mut opts = vectorcraft_pdf::PdfOptions::default();
    opts.settings.create_layers = true;
    opts.settings.compression.compress_text = false;
    let pdf = crate::cmd::rasterfx::export_pdf(&d, &opts).unwrap();
    // An import puts all art of a knockout group on one layer, so this reads the marks in the content of the
    // file.
    let text = String::from_utf8_lossy(&pdf);
    for (i, name) in ["Main", "Visible sublayer", "Hidden sublayer"].into_iter().enumerate() {
        assert!(text.contains(&format!("/OC /VCoc{i} BDC ")), "{name} has content");
    }
    assert!(!text.contains("/OC /VCoc3 BDC "), "no other layer");
}

/// An object that only gives a clip group its region, such as a nested clip group, paints nothing, so
/// raster effects in it make no image, whose frame would become the region.
#[test]
fn raster_preparation_keeps_a_group_that_clips_as_it_is() {
    for nested in [true, false] {
        let mut d = dark_page();
        let square = painted_square(&mut d, Some(0.0), vec![on_white()]);
        let region = if nested { clipping_blue(&mut d, square) } else { Node::group(d.alloc_id(), vec![Arc::new(square)]) };
        let outline = effects::clip_outline(&region);
        assert!(outline.is_some());
        let mut group = clipping_blue(&mut d, region);
        Arc::make_mut(&mut group.children_mut().unwrap()[1]).appearance.effects.push(blur());
        let id = group.id;
        add(&mut d, group);
        let flat = crate::flatten_raster_effects(&d).unwrap();
        let members = flat.node(id).unwrap().children().unwrap();
        assert!(matches!(members[1].kind, NodeKind::Image(_) | NodeKind::Group { .. }), "nested {nested}: the blurred art is an image");
        assert_eq!(effects::clip_outline(&members[0]), outline, "nested {nested}");
        members[0].walk(&mut |n| assert!(!matches!(n.kind, NodeKind::Image(_)), "nested {nested}: no image in the region"));
        let pdf = crate::cmd::rasterfx::export_pdf(&d, &Default::default()).unwrap();
        assert!(mean_diff(&render(&d), &render(&vectorcraft_pdf::import(&pdf).unwrap())) < 0.02, "nested {nested}");
    }
}

#[test]
fn raster_preparation_keeps_a_clip_group_without_raster_effects_as_it_is() {
    let mut d = page(Color::WHITE);
    let mut clip = painted_square(&mut d, Some(4.0), vec![]);
    clip.set_clipping_path(true);
    let group = clipping_blue(&mut d, clip);
    let (id, before) = (group.id, group.clone());
    add(&mut d, group);
    let shadowed = rect(&mut d, Rect::new(5.0, 5.0, 25.0, 25.0), Color::BLACK);
    add(&mut d, with(shadowed, shadow()));
    let flat = crate::flatten_raster_effects(&d).unwrap();
    assert_eq!(*flat.node(id).unwrap(), before);
}
