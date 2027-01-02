//! Raster effects in PDF on every kind of object: groups, layers, type, images, symbol instances,
//! live objects and single fills and strokes are written with images of their shadows, glows and
//! blurs (no "left out" warning), and the PDF reads back looking like the canvas.

use std::sync::Arc;

use craft_geom::{Affine, Rect, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{
    Appearance, AppearanceItem, BlendSpacing, BlendSpec, Document, Effect, EnvelopeKind, FillLayer, ImageBlob, ImageObject, Knockout, Node, NodeKind,
    RepeatKind, RepeatSpec,
};
use vectorcraft_render::{Rendered, Renderer, effects};

include!("../../../engine/src/tests/support/pdfraster.rs");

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

/// The shadow at half opacity of a path or a group with a 3D effect is as dark in the PDF, drawn
/// again, as on the canvas, under the square (20..60) and under the copy that a Transform effect
/// listed after the shadow makes 80 pt down: each has one shadow, 70 pt to its right.
#[test]
fn the_shadow_of_a_copied_solid_is_written_to_pdf_once() {
    let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
    for grouped in [false, true] {
        let mut d = Document::new(200.0, 200.0);
        let square = rect(&mut d, Rect::new(20.0, 30.0, 60.0, 70.0), Color::rgb(1.0, 0.0, 0.0));
        let mut n = if grouped { Node::group(d.alloc_id(), vec![Arc::new(square)]) } else { square };
        n.appearance.effects = vec![
            effect("threeD.extrude", json!({"depth": 10, "rotationX": 0, "rotationY": 0, "rotationZ": 0})),
            effect("stylize.dropShadow", json!({"x": 70, "y": 0, "blur": 0, "opacity": 50, "mode": "normal", "color": "#000000"})),
            effect("distort.transform", json!({"moveV": 80, "copies": 1})),
        ];
        add(&mut d, n);
        let written = crate::cmd::rasterfx::export_pdf_with_report(&d, &Default::default()).unwrap();
        for (what, img) in [("the canvas", render(&d)), ("the PDF", render(&vectorcraft_pdf::import(&written.bytes).unwrap()))] {
            for y in [50, 130] {
                let gray = img.pixel(110, y);
                assert!((116..=140).contains(&gray[0]), "grouped {grouped}, {what} at y {y}: {gray:?} is not one shadow");
                let past = img.pixel(180, y);
                assert!(past[0] > 250, "grouped {grouped}, {what} at y {y}: {past:?} past the shadow");
            }
        }
    }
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

/// The image that a Transform effect moves is made of a piece without a name when a shadow is listed
/// after them. The warning still names the object. The strip is longer than one side of an image can
/// be at this resolution.
#[test]
fn pdf_resolution_cap_names_the_object_whose_moved_image_has_a_shadow() {
    let mut d = Document::new(1300.0, 100.0);
    d.raster_effects_ppi = 2400.0;
    let mut n = rect(&mut d, Rect::new(20.0, 20.0, 1220.0, 22.0), Color::BLACK);
    let id = n.id;
    n.name = Some("Long strip".into());
    n.appearance.effects = vec![
        Effect { id: effects::RASTERIZE.into(), params: json!({}), visible: true },
        Effect { id: "distort.transform".into(), params: json!({"moveV": 10}), visible: true },
        Effect { params: json!({"x": 1.0, "y": 1.0, "blur": 0.0}), ..shadow() },
    ];
    assert!(effects::placed_image_group(&n).is_some(), "the shadow paints around the moved image");
    add(&mut d, n);

    let r = crate::cmd::rasterfx::export_pdf_with_report(&d, &Default::default()).unwrap();

    let capped: Vec<_> = r.warnings.iter().filter(|w| w.contains("requested 2400.0 ppi")).collect();
    assert_eq!(capped.len(), 1, "{:?}", r.warnings);
    assert!(capped[0].contains(&format!("object {} (Long strip):", id.0)), "{:?}", r.warnings);
}

/// An SVG, a metafile and a print job name the objects whose raster effects have an image that a size
/// limit makes coarser than they ask for, and only those that they show.
#[test]
fn the_resolution_cap_names_objects_in_svg_metafile_and_print() {
    let mut d = two_wide_artboards();
    // On the first artboard, in a symbol there, and beside both artboards.
    let [shown, held, beside] = [20.0, 60.0, 1500.0].map(|y| {
        let mut strip = rect(&mut d, Rect::new(20.0, y, 1220.0, y + 2.0), Color::BLACK);
        strip.appearance.effects = vec![Effect { id: effects::RASTERIZE.into(), params: json!({}), visible: true }];
        strip
    });
    let ids = [shown.id, held.id, beside.id];
    d.symbols.push(vectorcraft_doc::Symbol { name: "Strip".into(), art: Arc::new(held), dynamic: false });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Strip".into(), xf: Affine::IDENTITY });
    for n in [shown, instance, beside] {
        add(&mut d, n);
    }
    // How many of `warnings` name each strip.
    let named = |warnings: &[String]| {
        ids.map(|id| {
            let warning = format!("raster effects on object {}: requested 2400.0 ppi", id.0);
            warnings.iter().filter(|w| w.starts_with(&warning)).count()
        })
    };

    for (format, params, want) in [
        ("svg", json!({"artboard": 0}), [1, 1, 0]),
        ("svg", json!({"artboard": 0, "profile": "tiny12"}), [1, 1, 0]),
        ("svg", json!({"artboard": 1}), [0, 0, 0]),
        ("emf", json!({"artboard": 0}), [1, 1, 0]),
    ] {
        let (_, warnings) = crate::cmd::fileio::encode_with_warnings(&d, format, &params).unwrap();
        assert_eq!(named(&warnings), want, "{format} {params}: {warnings:?}");
    }

    // A WMF or PICT writes one color for a pattern, so its tile has no image there.
    let mut tiled = two_wide_artboards();
    let mut strip = rect(&mut tiled, Rect::new(20.0, 20.0, 1220.0, 22.0), Color::BLACK);
    strip.appearance.effects = vec![Effect { id: effects::RASTERIZE.into(), params: json!({}), visible: true }];
    let warning = format!("raster effects on object {}:", strip.id.0);
    let tile_warnings = |warnings: &[String]| warnings.iter().filter(|w| w.starts_with(&warning)).count();
    let tile = Rect::new(0.0, 0.0, 1300.0, 100.0);
    tiled.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Strip", vec![Arc::new(strip)]) });
    let paint = Paint::Pattern { pattern: "Strip".into(), xf: Affine::IDENTITY };
    let filled = Node::path(tiled.alloc_id(), shapes::rectangle(tile), Appearance::basic(paint, Paint::None, 0.0));
    let filled_id = filled.id;
    add(&mut tiled, filled);
    for (format, want) in [("svg", 1), ("emf", 1), ("wmf", 0), ("pict", 0)] {
        let (_, warnings) = crate::cmd::fileio::encode_with_warnings(&tiled, format, &json!({"artboard": 0})).unwrap();
        assert_eq!(tile_warnings(&warnings), want, "{format}: {warnings:?}");
    }

    // A staged tile draws into the shadow's image.
    let transform = Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true };
    Arc::make_mut(&mut tiled.patterns[0].art[0]).appearance.effects.push(transform);
    *tiled.node_mut(filled_id).unwrap().path_data_mut().unwrap() = shapes::rectangle(Rect::new(20.0, 20.0, 120.0, 24.0));
    for with_shadow in [false, true] {
        if with_shadow {
            let effect = Effect { params: json!({"x": 1.0, "y": 1.0, "blur": 0.0}), ..shadow() };
            tiled.node_mut(filled_id).unwrap().appearance.effects.push(effect);
        }
        for format in ["wmf", "pict"] {
            let (_, warnings) = crate::cmd::fileio::encode_with_warnings(&tiled, format, &json!({"artboard": 0})).unwrap();
            assert_eq!(tile_warnings(&warnings), usize::from(with_shadow), "{format}, shadow: {with_shadow}: {warnings:?}");
        }
    }
    // The shadow shows nothing of a strip at 0% opacity.
    Arc::make_mut(&mut tiled.patterns[0].art[0]).opacity = 0.0;
    for format in ["wmf", "pict"] {
        let (_, warnings) = crate::cmd::fileio::encode_with_warnings(&tiled, format, &json!({"artboard": 0})).unwrap();
        assert_eq!(tile_warnings(&warnings), 0, "{format}, a strip at 0% opacity: {warnings:?}");
    }

    let mut s = crate::Session::new();
    s.execute("file.new", &json!({"width": 1300, "height": 100})).unwrap();
    s.doc_mut().unwrap().doc = Arc::new(d);
    for format in ["pdf", "postscript"] {
        let reply = s.execute("file.print", &json!({"settings": {}, "format": format})).unwrap();
        let warnings: Vec<String> = serde_json::from_value(reply["warnings"].clone()).unwrap();
        assert_eq!(named(&warnings), [1, 1, 0], "print to {format}: {warnings:?}");
    }
}

/// A strip at 0% opacity in a symbol or pattern draws nothing, so the exports and print do not name its coarser
/// image. They name that of the strip beside it, also when the image is made before a Transform effect moves it.
#[test]
fn the_resolution_cap_names_only_strips_that_draw_in_a_symbol_or_pattern() {
    for (in_pattern, strip_effects) in [(false, vec![rasterize()]), (false, moved_image()), (true, vec![rasterize()])] {
        let mut d = two_wide_artboards();
        let [shown, mut clear] = [20.0, 60.0].map(|y| {
            let mut strip = rect(&mut d, Rect::new(20.0, y, 1220.0, y + 2.0), Color::BLACK);
            strip.appearance.effects = strip_effects.clone();
            strip
        });
        clear.opacity = 0.0;
        let ids = [shown.id, clear.id];
        let art = Node::group(d.alloc_id(), vec![Arc::new(shown), Arc::new(clear)]);
        let user = if in_pattern {
            let tile = Rect::new(0.0, 0.0, 1300.0, 100.0);
            d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Strips", vec![Arc::new(art)]) });
            let paint = Paint::Pattern { pattern: "Strips".into(), xf: Affine::IDENTITY };
            Node::path(d.alloc_id(), shapes::rectangle(tile), Appearance::basic(paint, Paint::None, 0.0))
        } else {
            d.symbols.push(vectorcraft_doc::Symbol { name: "Strips".into(), art: Arc::new(art), dynamic: false });
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Strips".into(), xf: Affine::IDENTITY })
        };
        add(&mut d, user);

        let mut told = vec![("pdf", crate::cmd::rasterfx::export_pdf_with_report(&d, &Default::default()).unwrap().warnings)];
        for format in ["svg", "emf"] {
            told.push((format, crate::cmd::fileio::encode_with_warnings(&d, format, &json!({"artboard": 0})).unwrap().1));
        }
        let mut s = crate::Session::new();
        s.execute("file.new", &json!({"width": 1300, "height": 100})).unwrap();
        s.doc_mut().unwrap().doc = Arc::new(d);
        let reply = s.execute("file.print", &json!({"settings": {}, "format": "pdf"})).unwrap();
        told.push(("print", serde_json::from_value(reply["warnings"].clone()).unwrap()));
        for (output, warnings) in told {
            let named = ids.map(|id| warnings.iter().any(|w| w.starts_with(&format!("raster effects on object {}:", id.0))));
            assert_eq!(named, [true, false], "{output}, in a pattern: {in_pattern}, {strip_effects:?}: {warnings:?}");
        }
    }
}

#[test]
fn svg_and_print_name_a_symbols_reduced_image_only_where_it_is_written() {
    for (rasterized, template) in [(false, false), (true, false), (false, true)] {
        let mut d = two_wide_artboards();
        // SVG Tiny has no filters and makes no image of a blur, but it does of a Rasterize effect.
        let strip = with(rect(&mut d, Rect::new(20.0, 20.0, 1220.0, 22.0), Color::BLACK), rasterize());
        let warning = format!("raster effects on object {}:", strip.id.0);
        d.symbols.push(vectorcraft_doc::Symbol { name: "Strip".into(), art: Arc::new(strip), dynamic: false });
        let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Strip".into(), xf: Affine::IDENTITY });
        if rasterized {
            instance.appearance.effects.push(rasterize());
        }
        let beside = rect(&mut d, Rect::new(20.0, 60.0, 40.0, 80.0), Color::BLACK);
        if template {
            let mut layer = Node::layer(d.alloc_id(), "Notes", vectorcraft_doc::LayerColor::Preset(0));
            if let NodeKind::Layer { template, children, .. } = &mut layer.kind {
                *template = true;
                children.push(Arc::new(instance));
            }
            let art = Node::group(d.alloc_id(), vec![Arc::new(layer), Arc::new(beside)]);
            d.symbols.push(vectorcraft_doc::Symbol { name: "Sheet".into(), art: Arc::new(art), dynamic: false });
            let sheet = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Sheet".into(), xf: Affine::IDENTITY });
            add(&mut d, sheet);
        } else {
            add(&mut d, beside);
            add(&mut d, instance);
        }
        let names_strip = |warnings: &[String]| warnings.iter().any(|w| w.starts_with(&warning));
        let expected = !rasterized && !template;
        let params = json!({"artboard": 0, "profile": "tiny12", "hiddenLayers": true});
        let (_, warnings) = crate::cmd::fileio::encode_with_warnings(&d, "svg", &params).unwrap();
        assert_eq!(names_strip(&warnings), expected, "SVG, rasterized {rasterized}, template {template}: {warnings:?}");

        let mut s = crate::Session::new();
        s.execute("file.new", &json!({"width": 1300, "height": 100})).unwrap();
        s.doc_mut().unwrap().doc = Arc::new(d);
        for format in ["pdf", "postscript"] {
            let reply = s.execute("file.print", &json!({"settings": {}, "format": format})).unwrap();
            let warnings: Vec<String> = serde_json::from_value(reply["warnings"].clone()).unwrap();
            assert_eq!(names_strip(&warnings), expected, "print to {format}, rasterized {rasterized}, template {template}: {warnings:?}");
        }
    }
}

/// SVG Tiny has no opacity masks. A mask shows only in the image of a group around the masked object, also
/// when the object is in a symbol. The image of the masked object itself, or of a fill of the group, leaves
/// the mask out, and an image in a symbol that nothing shows, or in a group at 0% opacity, is not in the file.
/// The opacity that an instance gives a part of its symbol counts in place of the one in the symbol.
#[test]
fn svg_tiny_names_a_symbols_reduced_image_only_in_a_mask_that_an_image_draws() {
    for (rasterized, want) in [
        ("group", 1),
        ("group around a symbol", 1),
        ("unused symbol around a symbol", 0),
        ("transparent group around a symbol", 0),
        ("shown group around a symbol", 1),
        ("shown member of an image around a symbol", 1),
        ("cleared group around a symbol", 0),
        ("image of an instance without the object", 0),
        ("fill of the group", 0),
        ("masked object", 0),
        ("nothing", 0),
    ] {
        let mut d = two_wide_artboards();
        let mut strip = rect(&mut d, Rect::new(20.0, 20.0, 1220.0, 22.0), Color::WHITE);
        strip.appearance.effects = moved_image();
        let warning = format!("raster effects on object {}:", strip.id.0);
        d.symbols.push(vectorcraft_doc::Symbol { name: "Strip".into(), art: Arc::new(strip), dynamic: false });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Strip".into(), xf: Affine::IDENTITY });
        let mask_art = Node::group(d.alloc_id(), vec![Arc::new(instance)]);
        let mut member = rect(&mut d, Rect::new(20.0, 20.0, 120.0, 40.0), Color::BLACK);
        member.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask_art, true)));
        if rasterized == "masked object" {
            member.appearance.effects.push(rasterize());
        }
        if rasterized.ends_with("around a symbol") {
            d.symbols.push(vectorcraft_doc::Symbol { name: "Masked".into(), art: Arc::new(member), dynamic: false });
            member = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Masked".into(), xf: Affine::IDENTITY });
        }
        if rasterized.starts_with("unused symbol") {
            let unused = with(Node::group(d.alloc_id(), vec![Arc::new(member.clone())]), rasterize());
            d.symbols.push(vectorcraft_doc::Symbol { name: "Unused".into(), art: Arc::new(unused), dynamic: false });
        }
        if rasterized.starts_with("transparent group") {
            let image = with(Node::group(d.alloc_id(), vec![Arc::new(member.clone())]), rasterize());
            let mut transparent = Node::group(d.alloc_id(), vec![Arc::new(image)]);
            transparent.opacity = 0.0;
            add(&mut d, transparent);
        }
        match rasterized {
            "shown group around a symbol" => add_changed_image(&mut d, &member, false, [0.0, 1.0]),
            "shown member of an image around a symbol" => add_changed_image(&mut d, &member, true, [0.0, 1.0]),
            "cleared group around a symbol" => add_changed_image(&mut d, &member, false, [1.0, 0.0]),
            "image of an instance without the object" => {
                // One instance of the symbol is a vector object with the mask left out. The image draws the other
                // instance, which hides the masked object.
                let art = Node::group(d.alloc_id(), vec![Arc::new(member.clone())]);
                d.symbols.push(vectorcraft_doc::Symbol { name: "Holder".into(), art: Arc::new(art), dynamic: true });
                let [vector, mut hiding] =
                    [(); 2].map(|()| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Holder".into(), xf: Affine::IDENTITY }));
                let hidden = vectorcraft_doc::SymbolOverride { path: vec![0], opacity: Some(0.0), ..Default::default() };
                hiding.extras_mut().symbol_overrides = vec![hidden];
                add(&mut d, vector);
                add_changed_image(&mut d, &hiding, false, [0.0, 1.0]);
            }
            _ => {}
        }
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(member)]);
        if rasterized == "fill of the group" {
            group.appearance = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0).into();
            group.appearance.items[0].effects_mut().push(rasterize());
        }
        if rasterized.starts_with("group") {
            group.appearance.effects.push(rasterize());
        }
        add(&mut d, group);

        let (_, warnings) = crate::cmd::fileio::encode_with_warnings(&d, "svg", &json!({"artboard": 0, "profile": "tiny12"})).unwrap();
        assert_eq!(warnings.iter().filter(|w| w.starts_with(&warning)).count(), want, "Rasterize on {rasterized}: {warnings:?}");
    }
}

/// Add an instance of a new symbol to `d` whose art holds a hidden object and, above it, a group of `member`.
/// The group has the first opacity in the symbol and the second in the instance. It is rasterized itself, or
/// is in a rasterized group when `inside`.
fn add_changed_image(d: &mut Document, member: &Node, inside: bool, [stored, given]: [f32; 2]) {
    let mut changed = Node::group(d.alloc_id(), vec![Arc::new(member.clone())]);
    changed.opacity = stored;
    let (image, path) = if inside { (Node::group(d.alloc_id(), vec![Arc::new(changed)]), vec![1, 0]) } else { (changed, vec![1]) };
    let mut hidden = rect(d, Rect::new(20.0, 20.0, 40.0, 40.0), Color::BLACK);
    hidden.visible = false;
    let art = Node::group(d.alloc_id(), vec![Arc::new(hidden), Arc::new(with(image, rasterize()))]);
    d.symbols.push(vectorcraft_doc::Symbol { name: "Changed".into(), art: Arc::new(art), dynamic: true });
    let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Changed".into(), xf: Affine::IDENTITY });
    instance.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { path, opacity: Some(given), ..Default::default() }];
    add(d, instance);
}

#[test]
fn only_emf_names_a_symbols_reduced_image_in_a_vector_pattern() {
    let mut d = two_wide_artboards();
    let strip = with(rect(&mut d, Rect::new(20.0, 20.0, 1220.0, 22.0), Color::BLACK), hard_blur());
    let warning = format!("raster effects on object {}:", strip.id.0);
    d.symbols.push(vectorcraft_doc::Symbol { name: "Strip".into(), art: Arc::new(strip), dynamic: false });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Strip".into(), xf: Affine::IDENTITY });
    let tile = Rect::new(0.0, 0.0, 1300.0, 100.0);
    d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(instance)]) });
    let paint = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
    let filled = Node::path(d.alloc_id(), shapes::rectangle(tile), Appearance::basic(paint, Paint::None, 0.0));
    add(&mut d, filled);

    for (format, want) in [("wmf", 0), ("emf", 1)] {
        let (_, warnings) = crate::cmd::fileio::encode_with_warnings(&d, format, &json!({"artboard": 0})).unwrap();
        assert_eq!(warnings.iter().filter(|w| w.starts_with(&warning)).count(), want, "{format}: {warnings:?}");
    }
}

/// How the art of a page uses the symbol or pattern `Strip` ([`strip_is_named`]).
#[derive(Clone, Copy, Debug)]
enum Use {
    Nothing,
    Shown,
    HiddenObject,
    /// Through a symbol that nothing uses.
    UnusedSymbol,
    /// Through a symbol that the page shows.
    ShownSymbol,
    /// Through a hidden member of a symbol that the page shows.
    HiddenMember,
    DisabledMask,
    EnabledMask,
    /// By a hidden member of the art of an enabled mask.
    HiddenInMask,
    /// On a layer that does not print.
    NonPrintingLayer,
    /// On a surface of a 3D effect.
    Mapping,
    /// On a surface of a 3D effect that is turned off.
    DisabledMapping,
    /// On a surface inside a group at zero opacity.
    TransparentMapping,
    /// By an object that a blur makes into one image.
    Blurred,
    /// By an object with a drop shadow.
    Shadowed,
    /// By an object with a drop shadow in a group at zero opacity.
    TransparentShadowed,
    /// By an object on an artboard that is not exported.
    OtherArtboard,
    /// By an object with a drop shadow on an artboard that is not exported.
    OtherArtboardShadowed,
    /// By a member of a group with Offset Path.
    Reshaped,
    /// By a member of a group with Offset Path on an artboard that is not exported.
    OtherArtboardReshaped,
    /// By a member of a group with Offset Path in a symbol, on an artboard that is not exported.
    OtherArtboardReshapedInSymbol,
    /// By the brush that a stroke draws with.
    Brush,
    /// By nothing, while a brush of the same name that no stroke draws with is in the document.
    BrushName,
}

/// A document with two artboards one below the other, whose raster effects are at 2400 ppi.
fn two_wide_artboards() -> Document {
    let mut d = Document::new(1300.0, 100.0);
    d.raster_effects_ppi = 2400.0;
    let second = vectorcraft_doc::Artboard { id: 2, rect: Rect::new(0.0, 200.0, 1300.0, 300.0), ..d.artboards[0].clone() };
    d.artboards.push(second);
    d
}

/// Whether the PDF export of `artboards` of `d` names each of `objects` in its warnings about reduced
/// images.
fn capped_objects<const N: usize>(d: &Document, artboards: &[usize], objects: [vectorcraft_doc::NodeId; N]) -> [bool; N] {
    let settings = vectorcraft_pdf::PdfSettings { include_non_printing: false, create_layers: false, ..Default::default() };
    let opts = vectorcraft_pdf::PdfOptions { settings, artboards: Some(artboards.to_vec()), ..Default::default() };
    let r = crate::cmd::rasterfx::export_pdf_with_report(d, &opts).unwrap();
    objects.map(|id| r.warnings.iter().any(|w| w.starts_with(&format!("raster effects on object {}:", id.0))))
}

/// Whether the PDF export of the first artboard names a strip with `strip_effects`, too long for one
/// image at this resolution, in its warnings about reduced images. The strip is the art of a symbol, or
/// the tile of a pattern.
fn strip_is_named(pattern: bool, used: Use, strip_effects: Vec<Effect>) -> bool {
    use vectorcraft_doc::{OpacityMask, PatternDef, Symbol};

    let mut d = two_wide_artboards();
    let mut strip = rect(&mut d, Rect::new(20.0, 20.0, 1220.0, 22.0), Color::BLACK);
    let id = strip.id;
    strip.appearance.effects = strip_effects;
    let mut user = if pattern {
        let tile = Rect::new(0.0, 0.0, 1300.0, 100.0);
        d.patterns.push(PatternDef { tile, ..PatternDef::new("Strip", vec![Arc::new(strip)]) });
        let paint = Paint::Pattern { pattern: "Strip".into(), xf: Affine::IDENTITY };
        Node::path(d.alloc_id(), shapes::rectangle(tile), Appearance::basic(paint, Paint::None, 0.0))
    } else {
        d.symbols.push(Symbol { name: "Strip".into(), art: Arc::new(strip), dynamic: false });
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Strip".into(), xf: Affine::IDENTITY })
    };
    match used {
        Use::Nothing => {}
        Use::Shown => add(&mut d, user),
        Use::HiddenObject => {
            user.visible = false;
            add(&mut d, user);
        }
        Use::UnusedSymbol | Use::ShownSymbol | Use::HiddenMember => {
            user.visible = !matches!(used, Use::HiddenMember);
            let art = Node::group(d.alloc_id(), vec![Arc::new(user)]);
            d.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(art), dynamic: false });
            if !matches!(used, Use::UnusedSymbol) {
                let outer = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Outer".into(), xf: Affine::IDENTITY });
                add(&mut d, outer);
            }
        }
        Use::NonPrintingLayer => {
            let mut layer = Node::layer(d.alloc_id(), "Notes", vectorcraft_doc::LayerColor::Preset(0));
            if let NodeKind::Layer { children, printable, .. } = &mut layer.kind {
                *printable = false;
                children.push(Arc::new(user));
            }
            d.layers.push(Arc::new(layer));
        }
        Use::Mapping | Use::DisabledMapping | Use::TransparentMapping => {
            let mut solid = rect(&mut d, Rect::new(60.0, 60.0, 80.0, 80.0), Color::BLACK);
            let params = json!({"graphics": [{"symbol": "Strip", "face": "front"}]});
            let visible = !matches!(used, Use::DisabledMapping);
            solid.appearance.effects.push(Effect { id: effects::EXTRUDE.into(), params, visible });
            if matches!(used, Use::TransparentMapping) {
                solid = Node::group(d.alloc_id(), vec![Arc::new(solid)]);
                solid.opacity = 0.0;
            }
            add(&mut d, solid);
        }
        Use::DisabledMask | Use::EnabledMask | Use::HiddenInMask => {
            user.visible = !matches!(used, Use::HiddenInMask);
            let mut mask = OpacityMask::new(Node::group(d.alloc_id(), vec![Arc::new(user)]), true);
            mask.disabled = matches!(used, Use::DisabledMask);
            let mut masked = rect(&mut d, Rect::new(0.0, 0.0, 1300.0, 100.0), Color::BLACK);
            masked.extras_mut().mask = Some(Box::new(mask));
            add(&mut d, masked);
        }
        Use::Blurred => add(&mut d, with(user, hard_blur())),
        Use::Shadowed => add(&mut d, with(user, shadow())),
        Use::TransparentShadowed => {
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(with(user, shadow()))]);
            group.opacity = 0.0;
            add(&mut d, group);
        }
        Use::OtherArtboard | Use::OtherArtboardShadowed => {
            user.transform(Affine::translate((0.0, 200.0)), false);
            if matches!(used, Use::OtherArtboardShadowed) {
                user = with(user, shadow());
            }
            add(&mut d, user);
        }
        Use::Reshaped | Use::OtherArtboardReshaped | Use::OtherArtboardReshapedInSymbol => {
            let offset = Effect { id: "path.offsetPath".into(), params: json!({"offset": 1}), visible: true };
            let mut object = with(Node::group(d.alloc_id(), vec![Arc::new(user)]), offset);
            if matches!(used, Use::OtherArtboardReshapedInSymbol) {
                d.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(object), dynamic: false });
                object = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Outer".into(), xf: Affine::IDENTITY });
            }
            if !matches!(used, Use::Reshaped) {
                object.transform(Affine::translate((0.0, 200.0)), false);
            }
            add(&mut d, object);
        }
        Use::Brush => {
            let line = brushed_line(&mut d, user);
            add(&mut d, line);
        }
        Use::BrushName => {
            d.unknown.insert("brushes".into(), json!([{"name": "Strip"}]));
        }
    }
    // An object beside it keeps the page from being empty.
    let beside = rect(&mut d, Rect::new(20.0, 60.0, 40.0, 80.0), Color::BLACK);
    add(&mut d, beside);
    capped_objects(&d, &[0], [id]) == [true]
}

/// A blur that leaves the edges hard and still makes an image.
fn hard_blur() -> Effect {
    Effect { params: json!({"radius": 0.0}), ..blur() }
}

/// A Rasterize effect at the resolution of the document.
fn rasterize() -> Effect {
    Effect { id: effects::RASTERIZE.into(), params: json!({}), visible: true }
}

/// A Rasterize effect and a Transform effect that moves its image, which is made before other images.
fn moved_image() -> Vec<Effect> {
    vec![rasterize(), Effect { id: "distort.transform".into(), params: json!({"moveV": 10}), visible: true }]
}

/// A line for `d` whose stroke draws with a scatter brush of `art`, the only brush of `d`.
fn brushed_line(d: &mut Document, art: Node) -> Node {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};

    let scatter = Scatter { art, ..Default::default() };
    vectorcraft_brush::store(d, &[Brush { name: "Strips".into(), kind: BrushKind::Scatter(scatter) }]);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("Strips".into());
    Node::path(d.alloc_id(), shapes::line((100.0, 50.0).into(), (300.0, 50.0).into()), look)
}

/// The warnings about reduced images name the art of a symbol or pattern only when the file shows its
/// image, directly or through a symbol or an enabled opacity mask.
#[test]
fn pdf_resolution_cap_names_only_the_symbols_and_patterns_the_pages_use() {
    let cases = [
        (Use::Nothing, false),
        (Use::Shown, true),
        (Use::HiddenObject, false),
        (Use::UnusedSymbol, false),
        (Use::ShownSymbol, true),
        (Use::HiddenMember, false),
        (Use::DisabledMask, false),
        (Use::EnabledMask, true),
        (Use::HiddenInMask, false),
        (Use::NonPrintingLayer, false),
        (Use::OtherArtboard, false),
        (Use::BrushName, false),
    ];
    for pattern in [false, true] {
        for (used, named) in cases {
            assert_eq!(strip_is_named(pattern, used, vec![hard_blur()]), named, "pattern {pattern}: {used:?}");
        }
    }
}

#[test]
fn pdf_resolution_cap_names_a_blurred_strip_only_in_an_opaque_group() {
    let mut d = two_wide_artboards();
    let strip = rect(&mut d, Rect::new(20.0, 20.0, 1220.0, 22.0), Color::BLACK);
    let id = strip.id;
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(with(strip, hard_blur()))]);
    let beside = rect(&mut d, Rect::new(20.0, 60.0, 40.0, 80.0), Color::BLACK);
    add(&mut d, beside);

    for (opacity, named) in [(0.0, false), (1.0, true)] {
        let mut d = d.clone();
        group.opacity = opacity;
        add(&mut d, group.clone());
        assert_eq!(capped_objects(&d, &[0], [id]), [named], "group opacity {opacity}");
    }
}

/// The warnings about reduced images name the objects on the exported artboards only.
#[test]
fn pdf_resolution_cap_names_only_the_objects_on_the_exported_artboards() {
    for (in_mask, in_clip) in [(false, false), (true, false), (false, true)] {
        let mut d = two_wide_artboards();
        let shown = [20.0, 220.0].map(|y| {
            let n = rect(&mut d, Rect::new(20.0, y, 1220.0, y + 2.0), Color::BLACK);
            let id = n.id;
            let mut shown = with(n, hard_blur());
            if in_mask {
                let mask = vectorcraft_doc::OpacityMask::new(shown, true);
                shown = rect(&mut d, Rect::new(0.0, y - 10.0, 1300.0, y + 10.0), Color::BLACK);
                shown.extras_mut().mask = Some(Box::new(mask));
            }
            (id, shown)
        });
        let strips = shown.each_ref().map(|(id, _)| *id);
        if in_clip {
            let clip = rect(&mut d, Rect::new(0.0, 0.0, 1300.0, 300.0), Color::BLACK);
            let children = std::iter::once(Arc::new(clip)).chain(shown.map(|(_, n)| Arc::new(n))).collect();
            let group = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
            add(&mut d, group);
        } else {
            for (_, n) in shown {
                add(&mut d, n);
            }
        }
        for (artboards, named) in [(vec![0], [true, false]), (vec![1], [false, true]), (vec![0, 1], [true, true])] {
            assert_eq!(capped_objects(&d, &artboards, strips), named, "in a mask {in_mask}, in a clip {in_clip}, artboards {artboards:?}");
        }
    }
}

/// The art of one opacity mask can reach more than one artboard. The warnings name what the exported
/// artboards show of it, of an object and of a clip group.
#[test]
fn pdf_resolution_cap_names_only_the_mask_art_on_the_exported_artboards() {
    // A clip group is masked inside its clipping path only, here on the first artboard.
    let first_only = [(vec![0], [true, false]), (vec![1], [false, false]), (vec![0, 1], [true, false])];
    let each = [(vec![0], [true, false]), (vec![1], [false, true]), (vec![0, 1], [true, true])];
    for (clip_bottom, cases) in [(None, &each), (Some(300.0), &each), (Some(100.0), &first_only)] {
        let mut d = two_wide_artboards();
        let strips = [20.0, 220.0].map(|y| with(rect(&mut d, Rect::new(20.0, y, 1220.0, y + 2.0), Color::BLACK), hard_blur()));
        let ids = strips.each_ref().map(|n| n.id);
        let mask = Node::group(d.alloc_id(), strips.into_iter().map(Arc::new).collect());
        let mut masked = rect(&mut d, Rect::new(0.0, 0.0, 1300.0, 300.0), Color::BLACK);
        if let Some(bottom) = clip_bottom {
            let mut clip = rect(&mut d, Rect::new(0.0, 0.0, 1300.0, bottom), Color::BLACK);
            clip.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
            masked = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(masked)], clip: true });
        }
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
        // The second artboard shows this object also when the clip group does not reach it.
        let beside = rect(&mut d, Rect::new(20.0, 260.0, 40.0, 280.0), Color::BLACK);
        add(&mut d, masked);
        add(&mut d, beside);
        for (artboards, named) in cases {
            assert_eq!(capped_objects(&d, artboards, ids), *named, "clipped above {clip_bottom:?}, artboards {artboards:?}");
        }
    }
}

/// An instance of a dynamic symbol draws the symbol's art as the instance changes it. A pattern that
/// each instance replaces is not in the file, and one that an instance paints with instead is.
#[test]
fn pdf_resolution_cap_names_only_the_patterns_that_changed_instances_draw() {
    use vectorcraft_doc::{PatternDef, Symbol, SymbolOverride};

    let black = || Paint::solid(Color::BLACK);
    let strips = || Paint::Pattern { pattern: "Strip".into(), xf: Affine::IDENTITY };
    // The fill of the symbol's art, those that its instances give it, whether another symbol holds them
    // and whether they are visible.
    for (own, changes, nested, visible, named) in [
        (strips(), vec![Some(black())], false, true, false),
        (strips(), vec![Some(black()), Some(black())], false, true, false),
        (strips(), vec![Some(black()), None], false, true, true),
        (black(), vec![Some(strips())], false, true, true),
        (strips(), vec![Some(black())], true, true, false),
        (black(), vec![Some(strips())], true, true, true),
        (black(), vec![Some(strips())], false, false, false),
    ] {
        let mut d = two_wide_artboards();
        let tile = Rect::new(0.0, 0.0, 1300.0, 100.0);
        let strip = with(rect(&mut d, Rect::new(20.0, 20.0, 1220.0, 22.0), Color::BLACK), hard_blur());
        let id = strip.id;
        d.patterns.push(PatternDef { tile, ..PatternDef::new("Strip", vec![Arc::new(strip)]) });
        let what = format!("{own:?}, changed to {changes:?}, nested {nested}, visible {visible}");
        let art = Node::path(d.alloc_id(), shapes::rectangle(tile), Appearance::basic(own, Paint::None, 0.0));
        d.symbols.push(Symbol { name: "Tiled".into(), art: Arc::new(art), dynamic: true });
        for change in changes {
            let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Tiled".into(), xf: Affine::IDENTITY });
            if change.is_some() {
                instance.extras_mut().symbol_overrides = vec![SymbolOverride { fill: change, ..Default::default() }];
            }
            if nested {
                d.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(instance), dynamic: true });
                instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Outer".into(), xf: Affine::IDENTITY });
                // The instance fades the whole art of its symbol, which holds the changed instance.
                instance.extras_mut().symbol_overrides = vec![SymbolOverride { opacity: Some(0.5), ..Default::default() }];
            }
            instance.visible = visible;
            add(&mut d, instance);
        }
        assert_eq!(capped_objects(&d, &[0], [id]), [named], "{what}");
    }
}

/// Two symbols or two patterns can have one name. The first of them is the one drawn.
#[test]
fn pdf_resolution_cap_names_the_first_definition_of_a_name() {
    use vectorcraft_doc::{PatternDef, Symbol};

    for pattern in [false, true] {
        for strip_first in [false, true] {
            let mut d = two_wide_artboards();
            let strip = with(rect(&mut d, Rect::new(20.0, 20.0, 1220.0, 22.0), Color::BLACK), hard_blur());
            let id = strip.id;
            let small = rect(&mut d, Rect::new(20.0, 20.0, 40.0, 40.0), Color::BLACK);
            let tile = Rect::new(0.0, 0.0, 1300.0, 100.0);
            for art in if strip_first { [strip, small] } else { [small, strip] } {
                if pattern {
                    d.patterns.push(PatternDef { tile, ..PatternDef::new("Art", vec![Arc::new(art)]) });
                } else {
                    d.symbols.push(Symbol { name: "Art".into(), art: Arc::new(art), dynamic: false });
                }
            }
            let user = if pattern {
                let paint = Paint::Pattern { pattern: "Art".into(), xf: Affine::IDENTITY };
                Node::path(d.alloc_id(), shapes::rectangle(tile), Appearance::basic(paint, Paint::None, 0.0))
            } else {
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY })
            };
            add(&mut d, user);
            assert_eq!(capped_objects(&d, &[0], [id]), [strip_first], "pattern {pattern}");
        }
    }
}

/// The image of a blurred symbol instance shows the symbol's live art, so the file does not hold the
/// image of the symbol's own blur. It does show the image that a Transform effect in the symbol moves,
/// which is made before the instance's.
#[test]
fn pdf_resolution_cap_names_a_symbols_image_that_a_blurred_instance_draws() {
    assert!(!strip_is_named(false, Use::Blurred, vec![hard_blur()]));
    assert!(strip_is_named(false, Use::Blurred, moved_image()));
}

/// A 3D effect shows the symbols on its surfaces, unless it is turned off or in a group at zero opacity.
#[test]
fn pdf_resolution_cap_names_a_symbol_that_a_drawn_3d_effect_maps() {
    for (used, named) in [(Use::Mapping, true), (Use::DisabledMapping, false), (Use::TransparentMapping, false)] {
        assert_eq!(strip_is_named(false, used, moved_image()), named, "{used:?}");
    }
}

#[test]
fn pdf_resolution_cap_names_the_symbols_and_patterns_in_the_brush_of_a_stroke() {
    for pattern in [false, true] {
        assert!(strip_is_named(pattern, Use::Brush, moved_image()), "pattern {pattern}");
        assert!(!strip_is_named(pattern, Use::Nothing, moved_image()), "pattern {pattern}, without the stroke");
    }
}

/// The shadow of a symbol instance makes the instance a group of the symbol's art, whose images count
/// only when the exported artboard shows the instance.
#[test]
fn pdf_resolution_cap_names_the_art_of_a_shadowed_symbol_instance_only_on_the_exported_artboard() {
    for (used, named) in [(Use::Shadowed, true), (Use::TransparentShadowed, false), (Use::OtherArtboardShadowed, false)] {
        assert_eq!(strip_is_named(false, used, vec![hard_blur()]), named, "{used:?}");
    }
}

/// A group whose effects reshape the image in the symbol that its member shows makes an image of its own,
/// which counts only when the exported artboard shows the group, or the symbol instance that the group is in.
#[test]
fn pdf_resolution_cap_names_the_art_that_a_group_reshapes_only_on_the_exported_artboard() {
    for (used, named) in [(Use::Reshaped, true), (Use::OtherArtboardReshaped, false), (Use::OtherArtboardReshapedInSymbol, false)] {
        assert_eq!(strip_is_named(false, used, moved_image()), named, "{used:?}");
    }
}

/// The export leaves out what a clip group holds outside its clipping path.
#[test]
fn pdf_resolution_cap_names_only_the_strips_inside_the_clipping_path() {
    for (bottom, named) in [(40.0, [true, false]), (100.0, [true, true])] {
        let mut d = two_wide_artboards();
        let strips = [20.0, 80.0].map(|y| with(rect(&mut d, Rect::new(20.0, y, 1220.0, y + 2.0), Color::BLACK), hard_blur()));
        let ids = strips.each_ref().map(|n| n.id);
        let clip = rect(&mut d, Rect::new(0.0, 0.0, 1300.0, bottom), Color::BLACK);
        let children = std::iter::once(clip).chain(strips).map(Arc::new).collect();
        let group = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
        add(&mut d, group);
        assert_eq!(capped_objects(&d, &[0], ids), named, "a clipping path {bottom} pt high");
    }
}

/// A clipping path's pattern counts on the artboard where the visible path paints.
#[test]
fn pdf_resolution_cap_names_the_pattern_of_a_clipping_path_only_when_the_path_is_visible() {
    use vectorcraft_doc::PatternDef;

    let moved = || Some(Effect { id: "distort.transform".into(), params: json!({"moveV": 200}), visible: true });
    let emptied = Effect { id: "path.offsetPath".into(), params: json!({"offset": -60}), visible: true };
    for (visible, effect, artboard, shown) in
        [(true, None, 0, true), (false, None, 0, false), (true, moved(), 0, false), (true, moved(), 1, true), (true, Some(emptied), 0, false)]
    {
        let what = format!("a clipping path with {effect:?}, visible {visible}, on artboard {artboard}");
        let mut d = two_wide_artboards();
        let strip = with(rect(&mut d, Rect::new(20.0, 20.0, 1220.0, 22.0), Color::BLACK), hard_blur());
        let id = strip.id;
        let tile = Rect::new(0.0, 0.0, 1300.0, 100.0);
        d.patterns.push(PatternDef { tile, ..PatternDef::new("Strip", vec![Arc::new(strip)]) });
        let mut clip = rect(&mut d, tile, Color::BLACK);
        let paint = Paint::Pattern { pattern: "Strip".into(), xf: Affine::IDENTITY };
        clip.appearance = Appearance::basic(paint, Paint::None, 0.0).into();
        clip.visible = visible;
        clip.appearance.effects.extend(effect);
        let member = rect(&mut d, Rect::new(20.0, 60.0, 40.0, 80.0), Color::BLACK);
        let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
        add(&mut d, group);
        assert_eq!(capped_objects(&d, &[artboard], [id]), [shown], "{what}");
    }
}

/// An object that a Transform effect moves from one artboard to another shows on the second one only.
#[test]
fn pdf_resolution_cap_names_a_moved_object_only_on_the_artboard_it_moves_to() {
    let rasterize = Effect { id: effects::RASTERIZE.into(), params: json!({}), visible: true };
    let moved = Effect { id: "distort.transform".into(), params: json!({"moveV": 200}), visible: true };
    for (what, own, around) in [
        ("moved and blurred", vec![moved.clone(), hard_blur()], None),
        ("moved as an image", vec![rasterize, moved.clone()], None),
        ("in a moved group", vec![hard_blur()], Some(moved)),
    ] {
        let mut d = two_wide_artboards();
        let mut strip = rect(&mut d, Rect::new(20.0, 20.0, 1220.0, 22.0), Color::BLACK);
        strip.appearance.effects = own;
        let id = strip.id;
        let mut outer = id;
        if let Some(moved) = around {
            strip = with(Node::group(d.alloc_id(), vec![Arc::new(strip)]), moved);
            outer = strip.id;
        }
        add(&mut d, strip);
        // Each artboard shows an object of its own.
        for y in [60.0, 260.0] {
            let beside = rect(&mut d, Rect::new(20.0, y, 40.0, y + 20.0), Color::BLACK);
            add(&mut d, beside);
        }
        // The image of a member can be named by the group that moves it.
        let named = [0, 1].map(|artboard| capped_objects(&d, &[artboard], [id, outer]).contains(&true));
        assert_eq!(named, [false, true], "{what}");
    }
}

/// A clip group shows its members inside the outline its clipping path's effects produce, whether
/// the clipping path is a path or a group. An empty outline shows no members, also not one that lies at
/// the origin.
#[test]
fn pdf_resolution_cap_names_the_members_of_a_clip_group_only_inside_its_moved_clipping_path() {
    for ((x, y), grouped, effect, params, shown) in [
        ((20.0, 20.0), false, "distort.transform", json!({"moveV": 0}), [true, false]),
        ((20.0, 20.0), false, "distort.transform", json!({"moveV": 200}), [false, false]),
        ((20.0, 220.0), false, "distort.transform", json!({"moveV": 200}), [false, true]),
        ((0.0, 0.0), false, "distort.transform", json!({"moveV": 0}), [true, false]),
        ((0.0, 0.0), false, "path.offsetPath", json!({"offset": -60}), [false, false]),
        ((20.0, 20.0), false, "path.offsetPath", json!({"offset": -60}), [false, false]),
        ((20.0, 20.0), true, "distort.transform", json!({"moveV": 200}), [false, false]),
        ((20.0, 220.0), true, "distort.transform", json!({"moveV": 200}), [false, true]),
    ] {
        let mut d = two_wide_artboards();
        let mut clip = rect(&mut d, Rect::new(0.0, 0.0, 1300.0, 100.0), Color::BLACK);
        if grouped {
            clip = Node::group(d.alloc_id(), vec![Arc::new(clip)]);
        }
        clip.appearance.effects = vec![Effect { id: effect.into(), params: params.clone(), visible: true }];
        let strip = with(rect(&mut d, Rect::new(x, y, x + 1200.0, y + 2.0), Color::BLACK), hard_blur());
        let id = strip.id;
        let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(strip)], clip: true });
        add(&mut d, group);
        for y in [60.0, 260.0] {
            let beside = rect(&mut d, Rect::new(20.0, y, 40.0, y + 20.0), Color::BLACK);
            add(&mut d, beside);
        }
        let named = [0, 1].map(|artboard| capped_objects(&d, &[artboard], [id]) == [true]);
        assert_eq!(named, shown, "a strip at ({x}, {y}) pt and a clipping path with {effect} {params}, grouped {grouped}");
    }
}

/// What draws the symbol of a placed file ([`placed_strip_is_named`]).
#[derive(Clone, Copy, Debug, PartialEq)]
enum PlacedUse {
    /// An instance in the file.
    Instance,
    /// Nothing in the file.
    Nothing,
    /// A stroke in the file, with a brush of the file.
    FileBrush,
    /// A stroke of the document, with a brush whose art is the placed file.
    DocumentBrush,
}

/// Whether the PDF export of a document that places a file named after `used` in `dir` names a strip in
/// its warnings about reduced images. The strip is the art of a symbol of the file, and a Transform
/// effect moves its image.
fn placed_strip_is_named(dir: &crate::tests_links::Folder, used: PlacedUse) -> bool {
    use crate::tests_links::{place, save, session};
    use vectorcraft_doc::Symbol;

    let mut inner = session();
    let d = Arc::make_mut(&mut inner.doc_mut().unwrap().doc);
    let mut strip = rect(d, Rect::new(20.0, 20.0, 1220.0, 22.0), Color::BLACK);
    strip.name = Some("Long strip".into());
    strip.appearance.effects = moved_image();
    d.symbols.push(Symbol { name: "Strip".into(), art: Arc::new(strip), dynamic: false });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Strip".into(), xf: Affine::IDENTITY });
    match used {
        PlacedUse::Instance | PlacedUse::DocumentBrush => add(d, instance),
        PlacedUse::Nothing => {}
        PlacedUse::FileBrush => {
            let line = brushed_line(d, instance);
            add(d, line);
        }
    }
    let beside = rect(d, Rect::new(20.0, 60.0, 40.0, 80.0), Color::BLACK);
    add(d, beside);
    let path = dir.file(&format!("{used:?}.vectorcraft"));
    save(&mut inner, &path);

    let mut s = session();
    let placed = place(&mut s, &path);
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.raster_effects_ppi = 2400.0;
    if used == PlacedUse::DocumentBrush {
        let art = Node::clone(&d.remove(placed).unwrap());
        let line = brushed_line(d, art);
        add(d, line);
    }
    // An image of the document that a Transform effect moves, too.
    let mut moved = rect(d, Rect::new(20.0, 60.0, 40.0, 80.0), Color::BLACK);
    moved.appearance.effects = moved_image();
    add(d, moved);

    let r = crate::cmd::rasterfx::export_pdf_with_report(d, &Default::default()).unwrap();
    r.warnings.iter().any(|w| w.starts_with("raster effects on object ") && w.contains("(Long strip):"))
}

/// The symbols of a placed file count when its art draws them, also with a brush of the file, and when a
/// brush of the document draws the file.
#[test]
fn pdf_resolution_cap_names_the_symbols_that_placed_files_and_brushes_draw() {
    let dir = crate::tests_links::Folder::new("pdf-cap-placed-symbols");
    let cases = [(PlacedUse::Instance, true), (PlacedUse::Nothing, false), (PlacedUse::FileBrush, true), (PlacedUse::DocumentBrush, true)];
    for (used, named) in cases {
        assert_eq!(placed_strip_is_named(&dir, used), named, "{used:?}");
    }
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

/// A Rasterize effect finer than the document's raster effects is reported when its image is made
/// coarser than it asks for, alone and with another raster effect, also when the image is still finer
/// than the document's raster effects. A small one gets its resolution and no warning.
#[test]
fn pdf_resolution_cap_warns_of_a_rasterize_effect_finer_than_the_document() {
    let rasterize = || Effect { params: json!({"useDocumentResolution": false, "resolution": 2400}), ..fine_rasterize() };
    let sharp = || Effect { params: json!({"radius": 0.0}), ..blur() };
    for (width, capped) in [(1200.0, true), (20.0, false)] {
        for list in [vec![rasterize()], vec![rasterize(), sharp()]] {
            let mut d = Document::new(1300.0, 100.0);
            d.raster_effects_ppi = 72.0;
            let mut n = rect(&mut d, Rect::new(20.0, 20.0, 20.0 + width, 22.0), Color::BLACK);
            n.appearance.effects = list.clone();
            let id = n.id;
            add(&mut d, n);

            let r = crate::cmd::rasterfx::export_pdf_with_report(&d, &Default::default()).unwrap();

            assert!(String::from_utf8_lossy(&r.bytes).contains("/Subtype/Image"), "{width} {list:?}");
            let named = format!("object {}: requested 2400.0 ppi", id.0);
            let reductions: Vec<_> = r.warnings.iter().filter(|w| w.contains("ppi")).collect();
            assert_eq!(reductions.len(), usize::from(capped), "{width} {list:?}: {:?}", r.warnings);
            assert!(reductions.iter().all(|w| w.contains(&named) && w.contains("each side")), "{width} {list:?}: {reductions:?}");
        }
    }
}

/// The image of a Rasterize effect has the resolution that effect asks for, so one coarser than the
/// document's raster effects is not the cap's: alone, moved, or made of an earlier one's image.
#[test]
fn a_coarse_rasterize_effect_is_not_reported_as_capped() {
    let coarse = || Effect { params: json!({"useDocumentResolution": false, "resolution": 36}), ..fine_rasterize() };
    let turned = || Effect { id: "distort.transform".into(), params: json!({"rotate": 30}), visible: true };
    for list in [vec![coarse()], vec![coarse(), turned()], vec![fine_rasterize(), turned(), coarse()]] {
        let mut d = Document::new(50.0, 50.0);
        d.raster_effects_ppi = 300.0;
        let mut n = rect(&mut d, Rect::new(10.0, 10.0, 30.0, 30.0), Color::BLACK);
        n.appearance.effects = list.clone();
        add(&mut d, n);

        let r = crate::cmd::rasterfx::export_pdf_with_report(&d, &Default::default()).unwrap();

        assert!(String::from_utf8_lossy(&r.bytes).contains("/Subtype/Image"), "{list:?}");
        assert!(r.warnings.is_empty(), "{list:?}: {:?}", r.warnings);
    }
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

/// The shadow of a group with a geometry effect, of a member of one and of a compound shape follows
/// the art as the effects leave it in a pattern's tile and in an opacity mask, once the export bakes
/// that art: as in a layer.
#[test]
fn shadows_of_live_art_in_a_tile_and_a_mask_follow_it() {
    let two = |d: &mut Document| {
        let gray = Color::rgb(0.5, 0.5, 0.5);
        let a = rect(d, Rect::new(20.0, 20.0, 40.0, 40.0), gray);
        let mut b = rect(d, Rect::new(30.0, 30.0, 50.0, 50.0), gray);
        b.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Exclude;
        Node::group(d.alloc_id(), vec![Arc::new(a), Arc::new(b)])
    };
    let mut d = Document::new(200.0, 200.0);
    let moved = Effect { id: "distort.transform".into(), params: json!({"moveH": 60}), visible: true };
    let group = with(with(two(&mut d), moved), shadow());
    let mut compound = two(&mut d);
    compound.extras_mut().compound_shape = true;
    compound.appearance.set_fill(Paint::solid(Color::rgb(0.5, 0.5, 0.5)));
    let compound = with(compound, shadow());
    let member = with(rect(&mut d, Rect::new(60.0, 60.0, 120.0, 120.0), Color::rgb(0.5, 0.5, 0.5)), shadow());
    let grown = Effect { id: "path.offsetPath".into(), params: json!({"offset": 15}), visible: true };
    let around = with(Node::group(d.alloc_id(), vec![Arc::new(member)]), grown);
    // The boxes of the images and of the paths in `n`.
    fn boxes(n: &Node) -> (Vec<Rect>, Option<Rect>) {
        let (mut images, mut paths) = (vec![], None);
        n.walk(&mut |n| match n.kind {
            NodeKind::Image(_) => images.extend(n.geometric_bounds()),
            NodeKind::Path { .. } => paths = craft_geom::union_opt(paths, n.geometric_bounds()),
            _ => {}
        });
        (images, paths)
    }
    let near = |a: Rect, b: Rect| [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|v| v.abs() < 2.0);
    let written = effects::WrittenLayers { masks: true, tiles: true, ..Default::default() };
    for (what, art) in [("a moved group", group), ("a member of a group", around), ("a compound shape", compound)] {
        let export = |d: &Document| {
            let flat = crate::flatten_raster_effects(d).unwrap();
            effects::bake_document_placing_symbols(&flat, true, written).unwrap_or(flat)
        };
        let mut layer = d.clone();
        add(&mut layer, art.clone());
        let (images, paths) = boxes(&export(&layer).layers[0]);
        assert_eq!(images.len(), 1, "{what} in a layer");
        let paths = paths.unwrap();
        let mut tiled = d.clone();
        let mut square = rect(&mut tiled, Rect::new(0.0, 0.0, 200.0, 200.0), Color::BLACK);
        square.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
        add(&mut tiled, square);
        tiled.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(art.clone())]));
        let mut masked = d.clone();
        let mut square = rect(&mut masked, Rect::new(0.0, 0.0, 200.0, 200.0), Color::BLACK);
        square.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        let host = square.id;
        add(&mut masked, square);
        let masked = export(&masked);
        let mask = &masked.node(host).unwrap().extras().mask.as_ref().unwrap().art;
        for (place, baked) in [("a tile", &export(&tiled).patterns[0].art[0]), ("a mask", mask)] {
            let (got, drawn) = boxes(baked);
            assert!(got.len() == 1 && near(got[0], images[0]), "{what} in {place}: the shadow at {got:?}, not {images:?}");
            assert!(drawn.is_some_and(|b| near(b, paths)), "{what} in {place}: the art at {drawn:?}, not {paths:?}");
        }
    }
}

/// Making images of the shadows bakes the live art of the tiles that something paints with, and leaves
/// that of a pattern that nothing uses live.
#[test]
fn flattening_bakes_the_live_tiles_that_are_painted() {
    let mut d = Document::new(200.0, 200.0);
    let moved = Effect { id: "distort.transform".into(), params: json!({"moveH": 60}), visible: true };
    for name in ["Used", "Unused"] {
        let art = with(with(rect(&mut d, Rect::new(20.0, 20.0, 40.0, 40.0), Color::BLACK), moved.clone()), shadow());
        d.patterns.push(vectorcraft_doc::PatternDef::new(name, vec![Arc::new(art)]));
    }
    let mut square = rect(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), Color::BLACK);
    // A pattern that nothing uses paints with the unused one.
    square.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Unused"));
    d.patterns.push(vectorcraft_doc::PatternDef::new("Outer", vec![Arc::new(square.clone())]));
    square.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Used"));
    add(&mut d, square);
    let flat = crate::flatten_raster_effects(&d).unwrap();
    assert_eq!([0, 1].map(|i| effects::needs_bake(&flat.patterns[i].art[0])), [false, true]);
}

/// An opacity mask draws the root of its art even when that is hidden, so the root's shadow becomes an
/// image too. The root stays hidden.
#[test]
fn the_shadow_of_a_hidden_mask_root_becomes_an_image() {
    let mut d = masked_square(&[], &[shadow()], false);
    let host = d.layers[0].children().unwrap()[0].id;
    let mask = |d: &Document| d.node(host).unwrap().extras().mask.as_ref().unwrap().art.clone();
    let hidden = Node { visible: false, ..Node::clone(&mask(&d)) };
    let square = d.node_mut(host).unwrap();
    square.extras_mut().mask.as_mut().unwrap().art = Arc::new(hidden);
    let art = mask(&crate::flatten_raster_effects(&d).unwrap());
    assert!(!art.visible, "the root stays hidden");
    assert!(art.children().is_some_and(|ch| matches!(ch[0].kind, NodeKind::Image(_)) && ch[0].visible), "its shadow is an image");
}

/// Making images of the shadows bakes the live art of the opacity masks of the layers' objects, and
/// leaves that in a symbol's art live: an instance that scales the art does not scale what its effects
/// do.
#[test]
fn flattening_bakes_the_live_masks_of_objects_and_not_those_of_symbols() {
    let moved = Effect { id: "distort.transform".into(), params: json!({"moveH": 60}), visible: true };
    let mut d = masked_square(&[], &[moved.clone(), shadow()], false);
    let square = d.layers[0].children().unwrap()[0].clone();
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::scale(2.0) });
    add(&mut d, instance);
    let mut art = (*square).clone();
    art.id = d.alloc_id();
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    let flat = crate::flatten_raster_effects(&d).unwrap();
    let live = |host: &Node| {
        let art = &host.extras().mask.as_ref().unwrap().art;
        assert!(art.children().is_some_and(|ch| matches!(ch[0].kind, NodeKind::Image(_))), "the mask's shadow is an image");
        effects::needs_bake(art)
    };
    assert!(!live(flat.node(square.id).unwrap()), "the layer's mask");
    assert!(live(&flat.symbols[0].art), "the symbol's mask");
}

/// A 24 pt teal square at (`x`, `y`) with the effects `fx`.
fn teal(d: &mut Document, (x, y): (f64, f64), fx: &[Effect]) -> Arc<Node> {
    let mut n = rect(d, Rect::new(x, y, x + 24.0, y + 24.0), Color::rgb(0.0, 0.5, 0.5));
    n.appearance.effects = fx.to_vec();
    Arc::new(n)
}

/// A grid repeat of `source` with `side` copies along each side, `gap` pt apart.
fn grid(d: &mut Document, source: Arc<Node>, side: u32, gap: f64) -> Node {
    let mut spec = RepeatSpec::grid(vec![source], gap, gap);
    if let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind {
        (*rows, *cols) = (side, side);
    }
    Node::new(d.alloc_id(), NodeKind::Repeat(spec))
}

/// Live object `kind` whose members have the effects `fx`, and the number of objects it draws.
fn live_object(d: &mut Document, kind: &str, fx: &[Effect]) -> (Node, usize) {
    if kind == "repeat" {
        let source = teal(d, (20.0, 20.0), fx);
        return (grid(d, source, 3, 20.0), 9);
    }
    let children = vec![teal(d, (30.0, 40.0), fx), teal(d, (120.0, 90.0), fx)];
    let (kind, drawn) = match kind {
        "blend" => (NodeKind::Blend { children, spec: Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() }) }, 3),
        "Intertwine group" => (NodeKind::Intertwine { children }, 2),
        "envelope" => {
            let arc = EnvelopeKind::Warp { style: "arc".into(), bend: 30.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
            let (kind, options, frame) = (Box::new(arc), Default::default(), Box::new(Affine::IDENTITY));
            (NodeKind::Envelope { content: children, kind, fidelity: 50.0, editing: false, options, frame }, 2)
        }
        other => panic!("{other}"),
    };
    (Node::new(d.alloc_id(), kind), drawn)
}

/// The sum of the differences between the pixels of `a` and `b`.
fn difference(a: &Rendered, b: &Rendered) -> u64 {
    assert_eq!((a.width, a.height), (b.width, b.height));
    a.pixels.iter().zip(&b.pixels).map(|(a, b)| u64::from(a.abs_diff(*b))).sum()
}

/// The shadows and blurs of the members of a blend, a repeat, an Intertwine group and an envelope are
/// images in the PDF, one for each object that the live object draws, and it looks like the canvas.
#[test]
fn pdf_has_the_raster_effects_of_the_members_of_live_objects() {
    for kind in ["blend", "repeat", "Intertwine group", "envelope"] {
        for fx in [shadow(), blur()] {
            let what = format!("{} in a {kind}", fx.id);
            let mut d = Document::new(200.0, 200.0);
            let (n, drawn) = live_object(&mut d, kind, std::slice::from_ref(&fx));
            let mut plain = d.clone();
            let (bare, _) = live_object(&mut plain, kind, &[]);
            add(&mut plain, bare);
            add(&mut d, n);

            let flat = crate::flatten_raster_effects(&d).unwrap();
            assert!(matches!(flat.layers[0].children().unwrap()[0].kind, NodeKind::Group { .. }), "{what}");
            assert_eq!(image_sizes(&flat).len(), drawn, "{what}");
            let canvas = render(&d);
            let (left, lost) = (difference(&render(&flat), &canvas), difference(&render(&plain), &canvas));
            assert!(left * 4 < lost, "{what}: {left} off the canvas, {lost} without the effect");
            let written = crate::cmd::rasterfx::export_pdf_with_report(&d, &Default::default()).unwrap();
            assert!(!written.warnings.iter().any(|w| w.contains(&fx.id) || w.contains("raster effects")), "{what}: {:?}", written.warnings);
        }
    }
}

/// The step between two hidden keys of a blend shows, and its blur is an image in the PDF.
#[test]
fn the_step_between_hidden_blurred_keys_gets_an_image() {
    let mut d = Document::new(200.0, 200.0);
    let (mut blend, _) = live_object(&mut d, "blend", &[blur()]);
    for key in blend.children_mut().unwrap() {
        Arc::make_mut(key).visible = false;
    }
    let drawn = effects::expanded_live_group(Some(&d), &blend).children().unwrap().iter().filter(|c| c.visible).count();
    add(&mut d, blend);
    let flat = crate::flatten_raster_effects(&d).unwrap();
    assert_eq!((drawn, image_sizes(&flat).len()), (1, 1));
}

/// SVG has no Rasterize effect, so the art of members with one is an image there. A shadow on a member
/// stays a filter, and the live object stays as it is.
#[test]
fn svg_has_images_for_the_rasterized_members_of_live_objects() {
    let rasterize = Effect { id: effects::RASTERIZE.into(), params: json!({}), visible: true };
    for kind in ["blend", "repeat", "Intertwine group", "envelope"] {
        let mut d = Document::new(200.0, 200.0);
        let (n, drawn) = live_object(&mut d, kind, std::slice::from_ref(&rasterize));
        add(&mut d, n);
        let flat = crate::cmd::rasterfx::flatten_pixel_effects(&d).unwrap();
        assert_eq!(image_sizes(&flat).len(), drawn, "{kind}");

        let mut shaded = Document::new(200.0, 200.0);
        let (n, _) = live_object(&mut shaded, kind, &[shadow()]);
        add(&mut shaded, n);
        assert!(crate::cmd::rasterfx::flatten_pixel_effects(&shaded).is_none(), "{kind}");
    }
}

/// A repeat with a geometry effect of its own still gives an image for each blurred copy.
#[test]
fn a_repeat_with_its_own_geometry_effect_gives_the_blurs_of_its_copies() {
    let mut d = Document::new(200.0, 200.0);
    let (n, drawn) = live_object(&mut d, "repeat", &[blur()]);
    add(&mut d, with(n, Effect { id: "path.offsetPath".into(), params: json!({"offset": 2}), visible: true }));
    let flat = crate::flatten_raster_effects(&d).unwrap();
    assert_eq!(image_sizes(&flat).len(), drawn);
}

/// Two overlapping translucent squares with blurs.
fn translucent_pair(d: &mut Document) -> Vec<Arc<Node>> {
    let mut pair = vec![teal(d, (60.0, 60.0), &[blur()]), teal(d, (72.0, 72.0), &[blur()])];
    for square in &mut pair {
        Arc::make_mut(square).opacity = 0.5;
    }
    pair
}

/// Translucent overlapping steps of a blend, or members of a group, knock each other out in the PDF as on
/// the canvas, above the image of the object's own shadow. A neutral object takes the setting of the group
/// around it.
#[test]
fn an_objects_own_shadow_lies_under_its_members_that_knock_out() {
    for (kind, drawn) in [("blend", 3), ("group", 2)] {
        for neutral in [false, true] {
            let what = format!("{kind}, neutral in a knockout group: {neutral}");
            let mut d = Document::new(200.0, 200.0);
            let children = translucent_pair(&mut d);
            let object = if kind == "blend" {
                let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
                Node::new(d.alloc_id(), NodeKind::Blend { children, spec })
            } else {
                Node::group(d.alloc_id(), children)
            };
            let mut object = with(object, shadow());
            if neutral {
                object = Node::group(d.alloc_id(), vec![Arc::new(object)]);
            }
            object.knockout = Knockout::On;
            add(&mut d, object);
            let flat = crate::flatten_raster_effects(&d).unwrap();
            let mut made = &flat.layers[0].children().unwrap()[0];
            if neutral {
                assert_eq!(made.knockout, Knockout::On, "{what}");
                made = &made.children().unwrap()[0];
            }
            assert_eq!(made.knockout, Knockout::Off, "{what}");
            let parts = made.children().unwrap();
            assert!(parts.len() == 2 && matches!(parts[0].kind, NodeKind::Image(_)), "{what}: the shadow, then the members: {}", parts.len());
            assert_eq!((parts[1].knockout, parts[1].children().map(Vec::len)), (Knockout::On, Some(drawn)), "{what}");
        }
    }
}

/// The canvas draws a symbol instance with a shadow as one element of a knockout group, whose parts composite
/// with each other. The group that replaces the instance does too.
#[test]
fn an_instance_with_a_shadow_stays_one_element_whose_parts_do_not_knock_out() {
    let mut d = Document::new(200.0, 200.0);
    let children = translucent_pair(&mut d);
    let art = Node::group(d.alloc_id(), children);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Pair".into(), art: Arc::new(art) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Pair".into(), xf: Affine::IDENTITY });
    let instance = with(instance, shadow());
    let mut around = Node::group(d.alloc_id(), vec![Arc::new(instance)]);
    around.knockout = Knockout::On;
    add(&mut d, around);
    let flat = crate::flatten_raster_effects(&d).unwrap();
    let around = &flat.layers[0].children().unwrap()[0];
    let [made] = around.children().unwrap().as_slice() else { panic!("the instance stays one object") };
    let [below, art] = made.children().unwrap().as_slice() else { panic!("the shadow and the art") };
    assert!(matches!(below.kind, NodeKind::Image(_)));
    assert_eq!([around.knockout, made.knockout, art.knockout], [Knockout::On, Knockout::Off, Knockout::Neutral]);
}

/// A clipping layer whose members knock each other out keeps its clipping path, under the image of the
/// layer's own shadow and the group of the members.
#[test]
fn a_knockout_layers_own_shadow_lies_over_its_clipping_path_and_under_its_members() {
    let mut d = Document::new(200.0, 200.0);
    let mut clip = rect(&mut d, Rect::new(40.0, 40.0, 120.0, 120.0), Color::BLACK);
    clip.appearance = Appearance::default().into();
    clip.set_clipping_path(true);
    add(&mut d, clip);
    for square in translucent_pair(&mut d) {
        add(&mut d, Arc::unwrap_or_clone(square));
    }
    let layer = Arc::make_mut(&mut d.layers[0]);
    layer.set_clips(true);
    layer.knockout = Knockout::On;
    layer.appearance.effects.push(shadow());
    let flat = crate::flatten_raster_effects(&d).unwrap();
    let layer = &flat.layers[0];
    let [clip, below, members] = layer.children().unwrap().as_slice() else { panic!("the clipping path, the shadow and the members") };
    assert!(clip.is_clipping_path() && matches!(below.kind, NodeKind::Image(_)));
    assert_eq!((layer.knockout, members.knockout, members.children().map(Vec::len)), (Knockout::Off, Knockout::On, Some(2)));
}

/// The clipping path of a repeated clip group stays a path, and the art it clips gets the image of its
/// shadow.
#[test]
fn a_repeated_clip_group_keeps_its_clipping_path_beside_the_images() {
    let mut d = Document::new(200.0, 200.0);
    let mut clip = rect(&mut d, Rect::new(16.0, 16.0, 40.0, 40.0), Color::BLACK);
    clip.set_clipping_path(true);
    let art = teal(&mut d, (20.0, 20.0), &[shadow()]);
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), art], clip: true });
    let repeat = grid(&mut d, Arc::new(group), 2, 20.0);
    add(&mut d, repeat);
    let flat = crate::flatten_raster_effects(&d).unwrap();
    let mut clips = vec![];
    flat.walk(|n| {
        if matches!(n.kind, NodeKind::Group { clip: true, .. }) {
            clips.push(n.clipping_path().is_some_and(|c| matches!(c.kind, NodeKind::Path { .. })));
        }
    });
    assert_eq!(clips, [true; 4]);
    assert_eq!(image_sizes(&flat).len(), 4);
}

/// A repeat that would need more images than one export makes for the members of live objects stays a
/// repeat, and the PDF has a warning about the effects that it leaves out.
#[test]
fn a_repeat_of_too_many_shadows_stays_live_with_a_warning() {
    let mut d = Document::new(200.0, 200.0);
    let mut dot = rect(&mut d, Rect::new(10.0, 10.0, 11.0, 11.0), Color::BLACK);
    dot.appearance.effects.push(shadow());
    let side = effects::MAX_IMAGE_DRAWS.isqrt() as u32 + 1;
    let repeat = grid(&mut d, Arc::new(dot), side, 1.0);
    add(&mut d, repeat);
    let flat = crate::flatten_raster_effects(&d).unwrap();
    assert!(matches!(flat.layers[0].children().unwrap()[0].kind, NodeKind::Repeat(_)));
    assert!(image_sizes(&flat).is_empty());
    let written = crate::cmd::rasterfx::export_pdf_with_report(&d, &Default::default()).unwrap();
    assert!(written.warnings.iter().any(|w| w.contains("raster effects")), "{:?}", written.warnings);
}

/// The group that takes the place of a linked blend keeps its URL, the alt text of its slice and its
/// Text Wrap Options.
#[test]
fn a_linked_blend_keeps_its_url_alt_text_and_text_wrap_as_a_group() {
    let mut d = Document::new(200.0, 200.0);
    let (mut blend, _) = live_object(&mut d, "blend", &[shadow()]);
    let slice = vectorcraft_doc::SliceOptions { alt: "Three squares".into(), ..Default::default() };
    blend.edit_attrs(|a| a.url = "https://example.com/squares".into());
    blend.extras_mut().slice = Some(Box::new(slice.clone()));
    let wrap = vectorcraft_doc::TextWrap { offset: 9.0, invert: true };
    blend.extras_mut().wrap = Some(wrap);
    add(&mut d, blend);
    let flat = crate::flatten_raster_effects(&d).unwrap();
    let made = &flat.layers[0].children().unwrap()[0];
    assert!(matches!(made.kind, NodeKind::Group { .. }));
    assert_eq!(made.extras().attrs.as_ref().map(|a| a.url.as_str()), Some("https://example.com/squares"));
    assert_eq!(made.extras().slice.as_deref(), Some(&slice));
    assert_eq!(made.extras().wrap, Some(wrap));
}

/// A grid of 33 by 33 dots with two fills makes an image for each fill, however many blurs a fill has:
/// 2,178 images fit where one for each of the 4,356 blurs would not.
#[test]
fn a_repeat_counts_one_image_for_each_fill_with_blurs() {
    let mut d = Document::new(200.0, 200.0);
    let mut dot = rect(&mut d, Rect::new(10.0, 10.0, 11.0, 11.0), Color::BLACK);
    dot.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)))));
    for item in &mut dot.appearance.items {
        *item.effects_mut() = vec![blur(), blur()];
    }
    let fills = dot.appearance.items.iter().filter(|i| effects::paints(i)).count();
    let repeat = grid(&mut d, Arc::new(dot), 33, 1.0);
    add(&mut d, repeat);
    let flat = crate::flatten_raster_effects(&d).unwrap();
    assert_eq!((fills, image_sizes(&flat).len()), (2, 2 * 33 * 33));
}

/// In a symbol, a blend with a number of steps becomes a group with images. One spaced by distance stays
/// a blend, as an instance at another size can draw more or fewer steps.
#[test]
fn a_blend_spaced_by_distance_stays_live_in_a_symbol() {
    let mut d = Document::new(200.0, 200.0);
    let spacings = [BlendSpacing::Steps(1), BlendSpacing::Distance(20.0)];
    for (name, spacing) in ["Steps", "Distance"].into_iter().zip(spacings) {
        let children = vec![teal(&mut d, (30.0, 40.0), &[blur()]), teal(&mut d, (120.0, 90.0), &[blur()])];
        let blend = NodeKind::Blend { children, spec: Box::new(BlendSpec { spacing, ..Default::default() }) };
        let art = Arc::new(Node::new(d.alloc_id(), blend));
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art });
    }
    let flat = crate::flatten_raster_effects(&d).unwrap();
    let live: Vec<bool> = flat.symbols.iter().map(|s| matches!(s.art.kind, NodeKind::Blend { .. })).collect();
    assert_eq!(live, [false, true]);
}

/// A symbol group's fill needs the paths of the repeat it surrounds.
#[test]
fn a_symbols_group_fill_keeps_its_repeat_live() {
    let mut d = Document::new(200.0, 200.0);
    let (repeat, _) = live_object(&mut d, "repeat", &[blur()]);
    let mut art = Node::group(d.alloc_id(), vec![Arc::new(repeat)]);
    art.appearance.set_fill(Paint::solid(Color::BLACK));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    let flat = crate::flatten_raster_effects(&d).unwrap();
    assert!(matches!(flat.symbols[0].art.children().unwrap()[0].kind, NodeKind::Repeat(_)));
}

/// A symbol whose instances recolor it keeps its repeat, so that the color still reaches the art. An instance
/// that changes parts of the art draws a symbol of its own, whose art has the changes. Its repeat becomes a
/// group with images, as does the repeat of another symbol and one in the tile of a pattern with the name of
/// the first symbol.
#[test]
fn a_recolored_symbol_keeps_its_repeat() {
    let mut d = Document::new(200.0, 200.0);
    for name in ["Changed", "Recolored", "Plain"] {
        let (art, _) = live_object(&mut d, "repeat", &[shadow()]);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: name.into(), art: Arc::new(art) });
        let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
        match name {
            "Changed" => {
                instance.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { opacity: Some(0.5), ..Default::default() });
            }
            "Recolored" => instance.appearance.set_fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0))),
            _ => {}
        }
        add(&mut d, instance);
    }
    let (tile, _) = live_object(&mut d, "repeat", &[shadow()]);
    d.patterns.push(vectorcraft_doc::PatternDef::new("Changed", vec![Arc::new(tile)]));
    let flat = crate::flatten_raster_effects(&d).unwrap();
    let live: Vec<(&str, bool)> = flat.symbols.iter().map(|s| (s.name.as_str(), matches!(s.art.kind, NodeKind::Repeat(_)))).collect();
    assert_eq!(live, [("Recolored", true), ("Plain", false), ("Changed 2", false)]);
    let drawn = flat.layers[0].children().unwrap().iter().filter_map(|n| match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => Some((symbol.as_str(), n.extras().symbol_overrides.len())),
        _ => None,
    });
    assert_eq!(drawn.collect::<Vec<_>>(), [("Changed 2", 0), ("Recolored", 0), ("Plain", 0)]);
    assert_eq!(flat.symbols[2].art.opacity, 0.5, "the art of its own has the change");
    assert!(matches!(flat.patterns[0].art[0].kind, NodeKind::Group { .. }));
}

/// Sampled colors reach symbols inside the Repeater's source and the symbols they draw.
#[test]
fn a_symbol_recolored_by_a_repeater_keeps_its_nested_symbols_repeat() {
    let mut d = Document::new(200.0, 200.0);
    let (art, _) = live_object(&mut d, "repeat", &[shadow()]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Nested".into(), art: Arc::new(art) });

    let nested = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Nested".into(), xf: Affine::IDENTITY });
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "Source".into(), art: Arc::new(nested) });
    let source = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Source".into(), xf: Affine::IDENTITY });
    let group = Node::group(d.alloc_id(), vec![Arc::new(source)]);
    let boundary = rect(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), Color::BLACK);
    let mut spec = RepeatSpec::repeater(vec![Arc::new(group)], Arc::new(boundary));
    if let RepeatKind::Repeater(grid) = &mut spec.kind {
        grid.backdrop.colorizer = vectorcraft_doc::repeater::BackdropMode::BackdropContent;
    }
    let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
    add(&mut d, repeat);

    let flat = crate::flatten_raster_effects(&d).unwrap();
    assert!(matches!(flat.symbols[0].art.kind, NodeKind::Repeat(_)));
}
