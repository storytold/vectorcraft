//! A fill color colorizes grayscale and 1-bit images (`paint.setFill` on the image).

use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{ImageBlob, Node, NodeKind};

use crate::*;

include!("support/colorize.rs");

/// A linked image showing the missing-link placeholder draws uncolorized, so its colorize paint
/// doesn't flatten it in EPS or PDF 1.3 export.
#[test]
fn a_colorized_missing_link_placeholder_is_not_flattened() {
    let mut s = session();
    let bytes = std::sync::Arc::new(vectorcraft_doc::links::missing_placeholder().unwrap());
    let id = image(&mut s, "pic", ImageBlob { mime: "image/png".into(), bytes: bytes.clone(), proxy: Some(bytes), file_font: Default::default() });
    s.edit("Colorize", |d, _| {
        d.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb8(255, 0, 0))));
        Ok(())
    })
    .unwrap();
    let flattened =
        |out: &serde_json::Value| out["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("transparency is flattened"));
    let eps = s.execute("document.exportEps", &json!({"previewFormat": "none", "useArtboards": false})).unwrap();
    assert!(!flattened(&eps), "{}", eps["warnings"]);
    let pdf = s.execute("document.exportPdf", &json!({"compatibility": "1.3"})).unwrap();
    assert!(!flattened(&pdf), "{}", pdf["warnings"]);
    assert_eq!(colorize(&s, id), Some(Paint::solid(Color::rgb8(255, 0, 0))), "the image keeps its paint");
}

#[test]
fn flattened_colorized_image_shows_the_art_under_white_pixels() {
    let mut s = session();
    let background = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 40, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": [background]})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [background]})).unwrap();
    let id = image(&mut s, "gray", gray(false));
    s.edit("Scale image", |d, _| {
        if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
            im.xf = craft_geom::Affine::scale(20.0);
        }
        Ok(())
    })
    .unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [id.0]})).unwrap();
    s.execute("object.arrange.bringToFront", &json!({"ids": [id.0]})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
    options.no_transparency = Some(Default::default());
    options.clip_complex_regions = true;
    let flat = crate::cmd::flatten::flatten_document(doc, &options).unwrap().unwrap();
    let region = craft_geom::Rect::new(0.0, 0.0, 40.0, 20.0);
    let before = vectorcraft_render::Renderer::new().render_region(doc, region, 1.0, true);
    let after = vectorcraft_render::Renderer::new().render_region(&flat, region, 1.0, true);
    for (x, expected) in [(10, [255, 0, 0]), (30, [0, 0, 255])] {
        let a = before.pixel(x, 10);
        let b = after.pixel(x, 10);
        for channel in 0..3 {
            assert!((i16::from(a[channel]) - i16::from(b[channel])).abs() <= 10, "x={x}: {a:?} became {b:?}");
            assert!((i16::from(b[channel]) - expected[channel]).abs() <= 10, "x={x}: {b:?}");
        }
    }
}

/// A flattening for a file that writes colorized images in their ink (EPS) keeps the image, and
/// without Preserve Overprints its color knocks out again, as fills do; with it, the color keeps
/// overprinting.
#[test]
fn flattening_without_preserve_overprints_drops_a_colorized_images_overprint() {
    let mut s = session();
    image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    // A translucent square elsewhere gives the flattener something to flatten.
    let square = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [square], "opacity": 50})).unwrap();
    let overprints = |preserve: bool| {
        let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
        (options.keeps_colorize, options.preserve_overprints) = (true, preserve);
        let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &options).unwrap().unwrap();
        let mut found = vec![];
        flat.walk(|n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                found.push(n.colorize_overprints());
            }
        });
        found
    };
    assert_eq!(overprints(true), [true]);
    assert_eq!(overprints(false), [false]);
}

/// Flattening without Preserve Overprints also clears the overprint an image keeps after its
/// color was removed, so a color given to it later knocks out.
#[test]
fn flattening_without_preserve_overprints_clears_an_uncolored_images_overprint() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    let square = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [square], "opacity": 50})).unwrap();
    let mut d = (*s.doc().unwrap().doc).clone();
    let Some(n) = d.node_mut(id) else { panic!("the image") };
    n.extras_mut().colorize = None;
    assert!(n.extras().colorize_overprint && !n.colorize_overprints(), "the flag outlives the color");
    let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
    (options.keeps_colorize, options.preserve_overprints) = (true, false);
    let flat = crate::cmd::flatten::flatten_document(&d, &options).unwrap().unwrap();
    let mut found = vec![];
    flat.walk(|n| {
        if matches!(n.kind, NodeKind::Image(_)) {
            found.push(n.extras().colorize_overprint);
        }
    });
    assert_eq!(found, [false]);
}

/// A flattening for a file without transparency (PDF 1.3, PDF/X-1a) with Preserve Overprints keeps
/// an image whose color overprints in its ink, made opaque so its white pixels need no soft mask.
/// Without Preserve Overprints, without the overprint, or under translucent art, it is rasterized.
#[test]
fn flattening_with_preserve_overprints_keeps_an_overprinting_colorized_image_in_its_ink() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    let flatten = |s: &Session, preserve: bool| {
        let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
        options.no_transparency = Some(Default::default());
        (options.clip_complex_regions, options.preserve_overprints) = (true, preserve);
        let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &options).unwrap().unwrap();
        colorized_images(&flat)
    };
    assert_eq!(flatten(&s, true), [], "a color that knocks out is rasterized");
    s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    assert_eq!(flatten(&s, true), [(id, true, true)]);
    assert_eq!(flatten(&s, false), [], "without Preserve Overprints it is rasterized");
    assert!(!s.doc().unwrap().doc.node(id).unwrap().colorize_opaque(), "the document is unchanged");
    // Translucent art over it makes it part of the transparency.
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 1, "height": 1})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [square], "opacity": 50})).unwrap();
    assert_eq!(flatten(&s, true), []);
}

/// Preserve Overprints keeps only an image whose color really overprints: a white color that
/// Discard White Overprint knocks out is rasterized, and the image is not made opaque.
#[test]
fn flattening_rasterizes_a_white_colorized_image_that_discard_white_overprint_knocks_out() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 0, "y": 0, "k": 0}})).unwrap();
    s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    assert!(s.doc().unwrap().doc.node(id).unwrap().colorize_overprints(), "the flag is set");
    let flatten = |s: &Session| {
        let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
        options.no_transparency = Some(Default::default());
        options.clip_complex_regions = true;
        let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &options).unwrap().unwrap();
        colorized_images(&flat)
    };
    s.execute("document.setup", &json!({"discardWhiteOverprint": true})).unwrap();
    assert_eq!(flatten(&s), [], "a white that knocks out is rasterized");
    s.execute("document.setup", &json!({"discardWhiteOverprint": false})).unwrap();
    assert_eq!(flatten(&s), [(id, true, true)], "a white that overprints is kept");
}

/// An overprinting image in a white spot ink is kept while that ink prints on its own plate. Converted to process
/// inks, the ink is paper white, whose overprint the output discards, so the image is rasterized.
#[test]
fn an_image_in_a_converted_white_spot_ink_is_flattened() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.edit("White ink", |d, _| {
        let white = Color::cmyk(0.0, 0.0, 0.0, 0.0);
        let name = "Opaque White".to_string();
        d.swatches.push(vectorcraft_color::Swatch { name: name.clone(), paint: Paint::solid(white), global: true, spot: true });
        d.setup.discard_white_overprint = true;
        let mut extras = d.node_mut(id).unwrap().extras_mut();
        extras.colorize = Some(Box::new(Paint::Solid { color: white, swatch: Some(name), tint: 1.0 }));
        extras.colorize_overprint = true;
        Ok(())
    })
    .unwrap();
    let flatten = |converted: &[&str]| {
        let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
        options.no_transparency = Some(Default::default());
        options.clip_complex_regions = true;
        options.converted_spots = converted.iter().map(|ink| ink.to_string()).collect();
        let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &options).unwrap().unwrap();
        colorized_images(&flat)
    };
    assert_eq!(flatten(&[]), [(id, true, true)]);
    assert_eq!(flatten(&["Another Ink"]), [(id, true, true)]);
    assert_eq!(flatten(&["Opaque White"]), []);
}

/// The flattening of the document with the low preset, as PDF 1.3 export flattens it.
fn flattened(s: &Session) -> vectorcraft_doc::Document {
    let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
    options.no_transparency = Some(Default::default());
    options.clip_complex_regions = true;
    crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &options).unwrap().unwrap()
}

/// Inside a knockout group an overprinting colorized image stays transparency: the group's
/// knockout is flattened with it instead of being dropped.
#[test]
fn flattening_rasterizes_an_overprinting_colorized_image_in_a_knockout_group() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 1, "height": 1})).unwrap()["id"].as_u64().unwrap();
    // Not in the image's ink, which new art takes from the image's color.
    s.execute("paint.setFill", &json!({"ids": [square], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [(id, true, true)], "kept outside a knockout group");
    s.execute("select.set", &json!({"ids": [id.0, square]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("transparency.set", &json!({"knockout": "on"})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [], "rasterized inside one");
}

/// The Flattener Preview counts an overprinting colorized image that flattening makes opaque, also in an
/// isolated layer apart from an object of it that blends. An opaque square that the image almost touches
/// is not counted.
#[test]
fn a_preview_counts_an_overprinting_colorized_image_in_an_isolated_layer() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let mut square = |x: f64, y: f64| {
        let id = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [id], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
        id
    };
    let (_, _, above) = (square(3.0, 0.0), square(50.0, 60.0), square(70.0, 60.0));
    s.execute("transparency.set", &json!({"ids": [above], "blend": "Multiply"})).unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
    layer.isolate = true;
    let layer = layer.id;
    for highlight in ["transparentObjects", "allAffected"] {
        let v = s.execute("flattener.preview", &json!({"highlight": highlight, "overprints": "preserve"})).unwrap();
        let ids: Vec<_> = v["regions"].as_array().unwrap().iter().map(|r| r["id"].as_u64()).collect();
        assert_eq!(ids, [Some(id.0), Some(layer.0)], "{highlight}");
    }
}

/// An overprinting colorized image in a blend object whose translucent steps knock each other out
/// stays transparency, as in a knockout group. Opaque steps, or steps that show through each other,
/// leave it in its ink.
#[test]
fn an_overprinting_colorized_image_in_a_blend_that_knocks_out_stays_transparency() {
    use vectorcraft_doc::{BlendSpec, Knockout};

    let mut s = session();
    let id = overprinting_image(&mut s);
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 1, "height": 1})).unwrap()["id"].as_u64().unwrap();
    let kept = |knockout: Knockout, opacity: f32| {
        let mut d = (*s.doc().unwrap().doc).clone();
        let mut square = d.node(NodeId(square)).unwrap().clone();
        square.opacity = opacity;
        let children = vec![d.node(id).unwrap().clone().into(), square.into()];
        let mut blend = Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Box::new(BlendSpec::default()) });
        blend.knockout = knockout;
        let (blend_id, layer) = (blend.id, d.layers[0].id);
        d.insert(Some(layer), 0, blend).unwrap();
        let options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
        let mut out = Default::default();
        let white = vectorcraft_doc::overprint::DiscardWhite::of(&d);
        options.overprinting_colorize_of(&d, blend_id, &white, &mut Default::default(), &mut out);
        out.contains_key(&id)
    };
    assert!(!kept(Knockout::On, 0.5), "the steps knock out");
    assert!(kept(Knockout::On, 1.0), "opaque steps");
    assert!(kept(Knockout::Off, 0.5), "steps that show through each other");
}

/// Preserve Overprints keeps an overprinting colorized image in its ink over art that prints on
/// other plates, and rasterizes it when art reaching it prints on one of its plates: made opaque,
/// its white pixels would hide that ink.
#[test]
fn flattening_rasterizes_an_overprinting_colorized_image_over_art_on_its_plates() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [square], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [(id, true, true)], "kept over cyan");
    s.execute("paint.setFill", &json!({"ids": [square], "swatch": "Ink"})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [], "rasterized over its own ink");
    // A process color: black art reaches the black plate of an image colorized in black.
    s.execute("paint.setFill", &json!({"ids": [square], "color": {"c": 0, "m": 0, "y": 0, "k": 100}})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [(id, true, true)], "cyan kept over black");
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": {"c": 0, "m": 0, "y": 0, "k": 100}})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [], "black rasterized over black");
}

/// A box much wider than the other art, starting far left of an overprinting colorized image,
/// still counts where it reaches the image.
#[test]
fn flattening_rasterizes_an_overprinting_colorized_image_under_a_wide_box_in_its_ink() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    for x in [40, 60, 80, 100, 120] {
        let small = s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 5, "height": 5})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setStroke", &json!({"ids": [small], "none": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [small], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    }
    let wide = s.execute("shape.rectangle", &json!({"x": -400, "y": 0, "width": 405, "height": 5})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"ids": [wide], "none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [wide], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [(id, true, true)], "kept under cyan");
    s.execute("paint.setFill", &json!({"ids": [wide], "swatch": "Ink"})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [], "rasterized under its own ink");
}

/// Art in an overprinting colorized image's ink inside a clip group counts only where the
/// clipping path shows it.
#[test]
fn flattening_keeps_an_overprinting_colorized_image_under_art_its_clip_hides() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let ink = |s: &mut Session, clip_at: f64| {
        let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setStroke", &json!({"ids": [square], "none": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [square], "swatch": "Ink"})).unwrap();
        let clip = s.execute("shape.rectangle", &json!({"x": clip_at, "y": clip_at, "width": 5, "height": 5})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.clippingMask.make", &json!({"ids": [square, clip]})).unwrap();
    };
    ink(&mut s, 50.0);
    assert_eq!(colorized_images(&flattened(&s)), [(id, true, true)], "kept where the clip hides the ink");
    ink(&mut s, 0.0);
    assert_eq!(colorized_images(&flattened(&s)), [], "rasterized where the clip shows it");
}

/// A symbol instance counts as reaching every plate where its art draws, which can be far from
/// the instance's origin.
#[test]
fn flattening_rasterizes_an_overprinting_colorized_image_under_a_symbols_art() {
    let beside = |size: f64| {
        let mut s = session();
        let id = overprinting_image(&mut s);
        s.execute("object.move", &json!({"ids": [id.0], "dx": 180, "dy": 180})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": size, "height": size})).unwrap();
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
        s.execute("symbol.new", &json!({"name": "Big"})).unwrap();
        (id, colorized_images(&flattened(&s)))
    };
    let (id, kept) = beside(100.0);
    assert_eq!(kept, [(id, true, true)], "kept beside the art");
    assert_eq!(beside(195.0).1, [], "rasterized under it");
}

/// Art that a Transform effect moves under an overprinting colorized image reaches it there.
#[test]
fn flattening_rasterizes_an_overprinting_colorized_image_under_art_a_transform_effect_moves() {
    let moved = |dx: f64| {
        let mut s = session();
        let id = overprinting_image(&mut s);
        let square = s.execute("shape.rectangle", &json!({"x": 100, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [square], "swatch": "Ink"})).unwrap();
        s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": dx}, "ids": [square], "item": null})).unwrap();
        (id, colorized_images(&flattened(&s)))
    };
    let (id, kept) = moved(20.0);
    assert_eq!(kept, [(id, true, true)], "kept when the art stays away");
    assert_eq!(moved(-100.0).1, [], "rasterized when the art is moved over it");
}

/// With Preserve Alpha an overprinting colorized image stays transparency: made opaque, its white
/// pixels would draw.
#[test]
fn flattening_with_preserve_alpha_keeps_an_overprinting_colorized_image_transparent() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
    options.no_transparency = Some(Default::default());
    let flat =
        |o: &crate::cmd::flatten::FlattenOptions, s: &Session| crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, o).unwrap().unwrap();
    assert_eq!(colorized_images(&flat(&options, &s)), [(id, true, true)], "kept without Preserve Alpha");
    options.preserve_alpha = true;
    assert!(colorized_images(&flat(&options, &s)).iter().all(|(_, _, opaque)| !opaque), "not made opaque with it");
}

/// When the file converts process colors to another CMYK space, a process color can print on
/// every process plate: an image in a process color is rasterized under other process art.
#[test]
fn flattening_for_a_color_conversion_rasterizes_a_process_colorized_image_under_other_art() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [square], "color": {"c": 0, "m": 0, "y": 0, "k": 100}})).unwrap();
    let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
    options.no_transparency = Some(Default::default());
    options.clip_complex_regions = true;
    let flat =
        |o: &crate::cmd::flatten::FlattenOptions, s: &Session| crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, o).unwrap().unwrap();
    assert_eq!(colorized_images(&flat(&options, &s)), [(id, true, true)], "cyan kept over black");
    options.converts_process = true;
    assert_eq!(colorized_images(&flat(&options, &s)), [], "rasterized when the colors are converted");
    // A spot ink keeps its own plate through the conversion.
    s.execute("paint.setFill", &json!({"ids": [id.0], "swatch": "Ink"})).unwrap();
    assert_eq!(colorized_images(&flat(&options, &s)), [(id, true, true)], "a spot ink kept");
}

/// Composite printing with a flattener preset counts a process color as printing on every process
/// plate when an RGB printer profile converts the PDF it prints. PostScript prints the document's
/// colors without the profile.
#[test]
fn printing_to_an_rgb_profile_rasterizes_a_process_colorized_image_under_other_art() {
    use crate::cmd::printadvanced::JobFormat;

    let mut s = session();
    let id = overprinting_image(&mut s);
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [square], "color": {"c": 0, "m": 0, "y": 0, "k": 100}})).unwrap();
    let print = |s: &Session, profile: &str, format: JobFormat| {
        let set: vectorcraft_pdf::PrintSettings =
            serde_json::from_value(json!({"advanced": {"flattenerPreset": "low"}, "color": {"profile": profile}})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let saved = s.prefs.flattener_presets.clone();
        let flat = crate::cmd::printadvanced::prepare_noting(
            "file.print",
            doc,
            &set,
            &saved,
            false,
            format,
            &mut crate::cmd::printadvanced::PreparedNotes::default(),
        )
        .unwrap()
        .unwrap();
        colorized_images(&flat)
    };
    let pdf = JobFormat::Pdf(vectorcraft_pdf::DocumentColors::Profile);
    let postscript = JobFormat::PostScript(vectorcraft_eps::Level::Three);
    assert_eq!(print(&s, "", pdf), [(id, true, true)], "cyan kept over black without a printer profile");
    assert_eq!(print(&s, vectorcraft_color::cms::SRGB, pdf), [], "rasterized for an RGB printer profile");
    assert_eq!(print(&s, vectorcraft_color::cms::SRGB, postscript), [(id, true, true)], "kept when PostScript prints the document's colors");
}

/// Separations that convert a spot ink to process count an image colorized with that ink as
/// printing on the process plates too.
#[test]
fn separations_converting_spots_rasterize_a_spot_colorized_image_over_process_art() {
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Other", "color": {"c": 0, "m": 0, "y": 100, "k": 0}, "spot": true})).unwrap();
    let id = overprinting_image(&mut s);
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [square], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    let print = |s: &Session, output: serde_json::Value| {
        let set: vectorcraft_pdf::PrintSettings = serde_json::from_value(json!({"advanced": {"flattenerPreset": "low"}, "output": output})).unwrap();
        let saved = s.prefs.flattener_presets.clone();
        let flat = crate::cmd::printadvanced::prepare("file.print", &s.doc().unwrap().doc, &set, &saved, false).unwrap().unwrap();
        colorized_images(&flat)
    };
    assert_eq!(print(&s, json!({"mode": "separations"})), [(id, true, true)], "the spot ink kept over cyan");
    let other = json!({"mode": "separations", "inks": [{"name": "Other", "convertToProcess": true}]});
    assert_eq!(print(&s, other), [(id, true, true)], "kept when only another spot ink converts");
    let ink = json!({"mode": "separations", "inks": [{"name": "Ink", "convertToProcess": true}]});
    assert_eq!(print(&s, ink), [], "rasterized when its spot ink prints on the process plates");
    assert_eq!(print(&s, json!({"mode": "separations", "spotsToProcess": true})), [], "rasterized when every spot ink converts");
}

/// A brushed stroke can paint inks of the brush's own art, so it counts as reaching every plate of
/// an overprinting colorized image it overlaps.
#[test]
fn flattening_rasterizes_an_overprinting_colorized_image_under_a_brushed_stroke() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [square], "color": {"c": 0, "m": 0, "y": 0, "k": 0}})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [square], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [(id, true, true)], "kept under a cyan stroke");
    s.execute("select.set", &json!({"ids": [square]})).unwrap();
    s.execute("brush.apply", &json!({"name": "Arrow"})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [], "rasterized under a brushed stroke");
}

/// A brushed stroke near an overprinting colorized image counts as far as its brush art can paint
/// past the path.
#[test]
fn flattening_rasterizes_an_overprinting_colorized_image_beside_a_brushed_stroke() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let square = s.execute("shape.rectangle", &json!({"x": 12, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [square], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [square], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [(id, true, true)], "kept beside a plain stroke");
    s.execute("select.set", &json!({"ids": [square]})).unwrap();
    s.execute("brush.apply", &json!({"name": "Arrow"})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [], "rasterized beside a brushed stroke");
}

/// A linked image whose shown pixels don't take its color draws them as they are, on any plate.
#[test]
fn flattening_rasterizes_an_overprinting_colorized_image_over_an_image_whose_pixels_refuse_its_color() {
    let mut s = session();
    let rgb = png(image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(2, 1, vec![0, 128, 255, 255, 0, 0]).unwrap()));
    let under = image(&mut s, "rgb", rgb);
    s.edit("Colorize", |d, _| {
        d.node_mut(under).unwrap().extras_mut().colorize = Some(Box::new(Paint::solid(Color::Cmyk { c: 1.0, m: 0.0, y: 0.0, k: 0.0 })));
        Ok(())
    })
    .unwrap();
    let id = overprinting_image(&mut s);
    assert_eq!(colorized_images(&flattened(&s)).iter().find(|c| c.0 == id), None, "rasterized over pixels on every plate");
}

/// Art in an overprinting colorized image's ink on a template layer, which does not print, leaves
/// the image in its ink.
#[test]
fn flattening_keeps_an_overprinting_colorized_image_under_template_art_in_its_ink() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let template = s.execute("layer.new", &json!({"name": "Trace"})).unwrap()["id"].as_u64().unwrap();
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [square], "swatch": "Ink"})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [], "rasterized under printing art in its ink");
    s.execute("layer.setProps", &json!({"id": template, "template": true})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [(id, true, true)], "kept under a template layer");
}

/// Two overlapping overprinting images colorized with the same spot ink stay transparency: the
/// upper one's white pixels would hide the lower one's ink on that plate.
#[test]
fn flattening_rasterizes_overlapping_overprinting_colorized_images_in_one_ink() {
    let mut s = session();
    let a = overprinting_image(&mut s);
    let b = overprinting_image(&mut s);
    let images = colorized_images(&flattened(&s));
    assert!(!images.contains(&(a, true, true)) && !images.contains(&(b, true, true)), "{images:?}");
}

/// A placed document whose colorized image has the id of an overprinting colorized image in the
/// document is still transparency: the flattening keeps the document's image in its ink and
/// flattens the placed document, whose image knocks out.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn flattening_tells_a_placed_documents_image_from_one_with_the_same_id() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    // The placed file: one black colorized image, not overprinting, with the same id.
    let mut source = vectorcraft_doc::Document::new(20.0, 20.0);
    source.images.insert("gray".into(), gray(false));
    let same = loop {
        let next = source.alloc_id();
        if next.0 >= id.0 {
            break next;
        }
    };
    assert_eq!(same, id, "the placed image has the same id");
    let im = vectorcraft_doc::ImageObject {
        key: "gray".into(),
        width: 2,
        height: 1,
        xf: Default::default(),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut placed_image = Node::new(same, NodeKind::Image(Box::new(im)));
    placed_image.extras_mut().colorize = Some(Box::new(Paint::solid(Color::BLACK)));
    let layer = source.default_layer();
    source.insert(layer, 0, placed_image).unwrap();
    let dir = crate::tests_links::Folder::new("colorize-placed-same-id");
    let path = dir.file("placed.vectorcraft");
    crate::tests_links::write(&path, &vectorcraft_format::save_file(&source));
    let r = s.execute("file.place", &json!({"path": path, "at": [150, 150]})).unwrap();
    assert_eq!(r["linked"], true, "{r}");
    let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
    options.no_transparency = Some(Default::default());
    options.clip_complex_regions = true;
    let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &options).unwrap().unwrap();
    let mut placed = 0;
    flat.walk(|n| placed += usize::from(matches!(n.kind, NodeKind::PlacedDocument(_))));
    assert_eq!(placed, 0, "the placed document is flattened");
    assert!(colorized_images(&flat).contains(&(id, true, true)), "the document's image stays in its ink");
}
