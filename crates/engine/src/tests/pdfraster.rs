//! Raster effects in PDF on every kind of object: groups, layers, type, images, symbol instances,
//! live objects and single fills and strokes are written with images of their shadows, glows and
//! blurs (no "left out" warning), and the PDF reads back looking like the canvas.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, Document, Effect, ImageBlob, ImageObject, LiveShape, Node, NodeKind, Symbol, TextKind, TextObject,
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
    let at =
        (20..180).flat_map(|y| (20..180).map(move |x| (y * 200 + x) * 4)).min_by_key(|&at| canvas.pixels[at].max(canvas.pixels[at + 2])).unwrap();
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

#[test]
fn pdf_keeps_a_type_strokes_multiply_shadow_blended_with_its_frame() {
    let mut d = Document::new(200.0, 200.0);
    let mut t = type_over_blue_frame(&mut d, vec![]);
    t.appearance = Appearance::basic(Paint::None, Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 8.0).into();
    t.appearance.set_contents_at(0);
    t.appearance.stroke_mut().unwrap().effects.push(Effect {
        id: "stylize.dropShadow".into(),
        params: json!({"mode": "multiply", "color": "#ff0000", "x": 30, "y": 8, "blur": 0, "opacity": 100}),
        visible: true,
    });
    add(&mut d, t);

    assert_pdf_blends_with_blue_frame(&d, "Multiply shadow on a Normal stroke");
}

/// A fill with a Multiply shadow and a blur is one image, which holds the frame that the shadow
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
        t.appearance.fill_mut().unwrap().effects = vec![Effect { params, ..shadow() }, blur()];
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
/// blends with the art behind in both cases.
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
/// that the shadow does not blend with the art behind, once for all such objects.
#[test]
fn pdf_warns_once_of_blend_modes_an_image_loses() {
    let shadow = Effect { params: json!({"mode": "multiply", "x": 6, "y": 6, "blur": 0, "opacity": 75}), ..shadow() };
    for on_fill in [true, false] {
        let mut d = Document::new(200.0, 200.0);
        for x in [20.0, 110.0] {
            let mut n = rect(&mut d, Rect::new(x, 40.0, x + 50.0, 90.0), Color::rgb(0.2, 0.4, 0.9));
            let both = vec![shadow.clone(), blur()];
            if on_fill {
                n.appearance.fill_mut().unwrap().effects = both;
            } else {
                n.appearance.effects = both;
            }
            add(&mut d, n);
        }
        let r = crate::cmd::rasterfx::export_pdf_with_report(&d, &Default::default()).unwrap();
        assert_eq!(r.warnings, [crate::cmd::rasterfx::BLENDS_LOST], "on the fill: {on_fill}");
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

/// A stroke of no weight draws the white background of its Rasterize effect, so its image loses the
/// Multiply mode of the stroke. Without a background it draws nothing.
#[test]
fn pdf_warns_of_a_blended_stroke_of_no_weight_with_a_white_rasterize() {
    let multiply = vectorcraft_color::BlendMode::Multiply;
    for (what, blend, fx, warnings) in [
        ("a Multiply stroke", multiply, vec![white_rasterize()], 1),
        ("a Normal stroke", Default::default(), vec![white_rasterize()], 0),
        ("a Multiply stroke without a background", multiply, vec![Effect { params: json!({}), ..white_rasterize() }], 0),
    ] {
        let (mut d, mut n) = over_blue_square(false);
        let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 0.0);
        stroke.blend = blend;
        stroke.effects = fx;
        n.appearance.items.push(AppearanceItem::Stroke(stroke));
        add(&mut d, n);
        assert_eq!(blend_warnings(&d), warnings, "{what}");
    }
}

/// PDF export warns only when artwork with nonzero opacity uses the symbol or pattern.
#[test]
fn pdf_warns_of_lost_blend_modes_only_in_symbols_and_patterns_it_writes() {
    let multiply = Effect { params: json!({"mode": "multiply", "x": 6, "y": 6, "blur": 0, "opacity": 75}), ..shadow() };
    for in_pattern in [false, true] {
        for (opacity, warnings) in [(None, 0), (Some(0.0), 0), (Some(1.0), 1)] {
            let (mut d, mut n) = over_blue_square(false);
            n.appearance.effects = vec![multiply.clone(), blur()];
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
        n.appearance.effects = vec![multiply.clone(), blur()];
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
        n.appearance.effects = vec![multiply.clone(), blur()];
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
fn pdf_keeps_the_glyph_clip_with_raster_effects_on_the_types_own_paint() {
    for (stroke, layer) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut d = Document::new(200.0, 200.0);
        let text = TextObject::point(Point::new(35.0, 145.0), "H", CharStyle { size: 130.0, ..Default::default() });
        let mut clip = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let (fill, line) = if stroke { (Paint::None, red) } else { (red, Paint::None) };
        clip.appearance = Appearance::basic(fill, line, if stroke { 4.0 } else { 0.0 }).into();
        let effect = if stroke { shadow() } else { blur() };
        clip.appearance.effects_mut(Some(usize::from(stroke))).unwrap().push(effect);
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
        assert_eq!(clips, vec![effects::clip_outline(&region)], "stroke {stroke}, layer {layer}");
        let pdf = crate::cmd::rasterfx::export_pdf(&d, &Default::default()).unwrap();
        let imported = vectorcraft_pdf::import(&pdf).unwrap();
        assert!(mean_diff(&render(&d), &render(&imported)) < 0.02, "stroke {stroke}, layer {layer}");
    }
}
