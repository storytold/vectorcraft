//! Raster effects in PDF on every kind of object: groups, layers, type, images, symbol instances,
//! live objects and single fills and strokes are written with images of their shadows, glows and
//! blurs (no "left out" warning), and the PDF reads back looking like the canvas.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Document, Effect, ImageBlob, ImageObject, LiveShape, Node, NodeKind, Symbol, TextObject};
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
