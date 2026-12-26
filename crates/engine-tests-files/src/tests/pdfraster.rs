//! Raster effects in PDF on every kind of object: groups, layers, type, images, symbol instances,
//! live objects and single fills and strokes are written with images of their shadows, glows and
//! blurs (no "left out" warning), and the PDF reads back looking like the canvas.

use std::sync::Arc;

use craft_geom::{Affine, Rect, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, FillLayer, ImageBlob, ImageObject, Node, NodeKind};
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
