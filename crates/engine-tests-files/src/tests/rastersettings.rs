//! Effect → Document Raster Effects Settings (`document.rasterEffectsSettings`): the settings, the
//! raster effect images they make (PDF export, Expand Appearance), the Rasterize defaults, and
//! Effect › Rasterize's image.

use serde_json::{Value, json};
use vectorcraft_doc::rastersettings::MAX_ADD_AROUND;
use vectorcraft_doc::{Background, Document, NodeId, NodeKind, RasterColorModel, RasterEffectsSettings};

use crate::*;

include!("../../../engine/src/tests/support/rastersettings.rs");

const C: &str = "document.rasterEffectsSettings";

/// A red rectangle with a drop shadow.
fn shadowed(s: &mut Session) -> NodeId {
    let r = id(&s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [r.0]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [r.0]})).unwrap();
    r
}

/// The decoded pixels of the first raster effect image of `doc` flattened for output.
fn effect_image(doc: &Document) -> image::RgbaImage {
    let flat = crate::flatten_raster_effects(doc).unwrap();
    let kids = flat.layers[0].children().unwrap();
    let NodeKind::Group { children, .. } = &kids[0].kind else { panic!("a shadow becomes a group") };
    let NodeKind::Image(im) = &children[0].kind else { panic!("the image goes under the object") };
    craft_image_codecs::decode(&flat.images[&im.key].bytes)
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
        .to_rgba8()
}

#[test]
fn settings_report_change_in_one_step_and_reject_junk() {
    let mut s = session();
    let r = s.execute(C, &json!({})).unwrap();
    assert_eq!(
        r,
        json!({"resolution": 72.0, "colorModel": "rgb", "background": "transparent", "antiAlias": true, "clippingMask": false, "addAround": 0.0, "preserveSpotColors": true})
    );
    let r = s
        .execute(C, &json!({"resolution": "high", "colorModel": "grayscale", "background": "white", "antiAlias": false, "clippingMask": true, "addAround": 36}))
        .unwrap();
    assert_eq!((r["resolution"].as_f64(), r["colorModel"].as_str(), r["addAround"].as_f64()), (Some(300.0), Some("grayscale"), Some(36.0)));
    assert_eq!(s.doc().unwrap().history.undo.len(), 1);
    // The report fed back is no change.
    s.execute(C, &r).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), 1);
    for bad in [
        json!({"colorModel": "cmyk"}),
        json!({"colorModel": "lab"}),
        json!({"background": "pink"}),
        json!({"antiAlias": "yes"}),
        json!({"addAround": -1}),
        json!({"addAround": 5000}),
        json!({"resolution": 0}),
        json!({"dpi": 300}),
    ] {
        assert!(s.execute(C, &bad).is_err(), "{bad}");
    }
    s.execute("edit.undo", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!((d.raster_effects_ppi, &d.raster_effects), (72.0, &RasterEffectsSettings::default()));
    // A CMYK document names its own mode.
    let mut s = Session::new();
    s.execute("file.new", &json!({"colorMode": "cmyk"})).unwrap();
    assert_eq!(s.execute(C, &json!({"colorModel": "cmyk"})).unwrap()["colorModel"], "cmyk");
}

#[test]
fn a_resolution_given_as_text_reads_digits_of_other_scripts() {
    let mut s = session();
    let r = s.execute(C, &json!({"resolution": "३०० ppi"})).unwrap();
    assert_eq!(r["resolution"].as_f64(), Some(300.0));
    assert_eq!(s.doc().unwrap().doc.raster_effects_ppi, 300.0);
    // One digit set per number, exponent included, and the same 1 to 2400 ppi range as ASCII digits.
    for bad in ["1५0", "५०००", "१e2", "1e२", "१e+2"] {
        assert!(s.execute(C, &json!({"resolution": bad})).is_err(), "{bad}");
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), 1);
    let r = s.execute(C, &json!({"resolution": "१e२"})).unwrap();
    assert_eq!(r["resolution"].as_f64(), Some(100.0));
}

#[test]
fn a_white_background_makes_effect_images_opaque() {
    let mut s = session();
    shadowed(&mut s);
    let clear = effect_image(&s.doc().unwrap().doc);
    assert_eq!(clear.get_pixel(0, 0)[3], 0, "transparent by default");
    s.execute(C, &json!({"background": "white"})).unwrap();
    let white = effect_image(&s.doc().unwrap().doc);
    assert_eq!(white.dimensions(), clear.dimensions(), "the same image, on white");
    assert!(white.pixels().all(|p| p[3] == 255), "every pixel is opaque");
    assert_eq!(white.get_pixel(0, 0).0, [255, 255, 255, 255]);
    // With a clipping mask, the white stays under the art only.
    s.execute(C, &json!({"clippingMask": true})).unwrap();
    assert_eq!(effect_image(&s.doc().unwrap().doc).get_pixel(0, 0)[3], 0);
}

#[test]
fn add_around_grows_the_effect_image() {
    let mut s = session();
    shadowed(&mut s);
    let before = effect_image(&s.doc().unwrap().doc);
    s.execute(C, &json!({"addAround": 36})).unwrap();
    let after = effect_image(&s.doc().unwrap().doc);
    // 36 pt on every side at 72 ppi.
    assert_eq!((after.width() - before.width(), after.height() - before.height()), (72, 72));
}

/// The transforms of the images in `doc` flattened for output.
fn image_transforms(doc: &Document) -> Vec<[f64; 6]> {
    let mut xfs = vec![];
    crate::flatten_raster_effects(doc).unwrap().walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            xfs.push(im.xf.as_coeffs());
        }
    });
    xfs
}

#[test]
fn a_file_with_add_around_out_of_range_opens_with_it_in_range() {
    let mut s = session();
    shadowed(&mut s);
    let mut d = (*s.doc().unwrap().doc).clone();
    d.raster_effects.add_around = 1e300;
    let back = vectorcraft_format::load(&vectorcraft_format::save_file(&d)).unwrap();
    assert_eq!(back.raster_effects.add_around, MAX_ADD_AROUND);
    let xfs = image_transforms(&back);
    assert!(!xfs.is_empty() && xfs.iter().flatten().all(|c| c.is_finite()), "{xfs:?}");
    // 1,000 pt on every side at 72 ppi.
    assert_eq!(effect_image(&back).width() - effect_image(&s.doc().unwrap().doc).width(), 2000);
    d.raster_effects.add_around = -5.0;
    assert_eq!(vectorcraft_format::load(&vectorcraft_format::save_file(&d)).unwrap().raster_effects.add_around, 0.0);
}

#[test]
fn art_too_large_for_f64_gets_no_effect_image() {
    let mut s = session();
    let r = shadowed(&mut s);
    // Settings out of range in a document made without opening a file.
    let mut d = (*s.doc().unwrap().doc).clone();
    d.raster_effects.add_around = 1e300;
    assert_eq!(image_transforms(&d), Vec::<[f64; 6]>::new());
    let mut d = (*s.doc().unwrap().doc).clone();
    let NodeKind::Path { path, live, .. } = &mut d.node_mut(r).unwrap().kind else { panic!("a path") };
    (*path, *live) = (craft_geom::shapes::rectangle(craft_geom::Rect::new(-1e300, -1e300, 1e300, 1e300)), None);
    assert_eq!(image_transforms(&d), Vec::<[f64; 6]>::new());
    // Expand Appearance of it by id, with nothing selected, puts no image into the document (the
    // rectangle at its own size gets one).
    let normal = (*s.doc().unwrap().doc).clone();
    let mut expanded_images = |d: Document| {
        let st = s.doc_mut().unwrap();
        (st.doc, st.selection) = (std::sync::Arc::new(d), Default::default());
        s.execute("effect.expandAppearance", &json!({"ids": [r.0]})).unwrap();
        let mut images = 0;
        s.doc().unwrap().doc.walk(|n| images += usize::from(matches!(n.kind, NodeKind::Image(_))));
        images
    };
    assert_eq!(expanded_images(normal), 1);
    assert_eq!(expanded_images(d), 0);
}

#[test]
fn the_color_model_and_anti_alias_reach_the_pixels() {
    let mut s = session();
    shadowed(&mut s);
    s.execute(C, &json!({"colorModel": "bitmap", "antiAlias": false})).unwrap();
    let img = effect_image(&s.doc().unwrap().doc);
    assert!(img.pixels().all(|p| p.0 == [0; 4] || p.0 == [0, 0, 0, 255]), "black and clear");
    assert!(img.pixels().any(|p| p[3] == 0) && img.pixels().any(|p| p[3] == 255));
    // On white, black and white, also where the shadow's blur covers part of a pixel.
    let mut d = (*s.doc().unwrap().doc).clone();
    d.raster_effects.background = Background::White;
    let img = effect_image(&d);
    assert!(img.pixels().all(|p| p.0 == [255; 4] || p.0 == [0, 0, 0, 255]), "black and white");
    assert!(img.pixels().any(|p| p[0] == 0) && img.pixels().any(|p| p[0] == 255));
    // Anti-alias off: Rasterize leaves no partly covered pixel on a circle's edge.
    let e = id(&s.execute("shape.ellipse", &json!({"x": 180, "y": 180, "width": 50, "height": 50})).unwrap());
    s.execute("select.set", &json!({"ids": [e.0]})).unwrap();
    let out = s.execute("object.rasterize", &json!({"colorModel": "rgb"})).unwrap();
    let d = &s.doc().unwrap().doc;
    let NodeKind::Image(im) = &d.node(id(&out)).unwrap().kind else { panic!("an image") };
    let img = craft_image_codecs::decode(&d.images[&im.key].bytes)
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
    assert!(img.pixels().all(|p| p[3] == 0 || p[3] == 255), "hard edges");
    assert!(img.pixels().any(|p| p[3] == 0) && img.pixels().any(|p| p[3] == 255));
}

#[test]
fn rasterize_takes_the_document_settings_as_defaults() {
    let mut s = session();
    s.execute(C, &json!({"background": "white", "colorModel": "grayscale", "addAround": 10})).unwrap();
    let r = id(&s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 40, "height": 40})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [r.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [r.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
    let out = s.execute("object.rasterize", &json!({"ppi": 72})).unwrap();
    assert_eq!((out["width"].as_u64(), out["height"].as_u64()), (Some(60), Some(60)), "10 pt around");
    let d = &s.doc().unwrap().doc;
    let NodeKind::Image(im) = &d.node(id(&out)).unwrap().kind else { panic!("an image") };
    let img = craft_image_codecs::decode(&d.images[&im.key].bytes)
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
    assert_eq!(img.get_pixel(0, 0).0, [255, 255, 255, 255], "white around the art");
    let p = img.get_pixel(30, 30).0;
    assert!(p[0] == p[1] && p[1] == p[2] && p[0] < 128, "red in grayscale: {p:?}");
    // Params win; a clipping mask makes a clip group with the art's outline.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
    let out = s.execute("object.rasterize", &json!({"ppi": 72, "padding": 0, "clippingMask": true, "background": "transparent"})).unwrap();
    let d = &s.doc().unwrap().doc;
    let NodeKind::Group { children, clip: true } = &d.node(id(&out)).unwrap().kind else { panic!("a clip group") };
    let clip = children[0].geometric_bounds().unwrap();
    assert!((clip.width() - 40.0).abs() < 1e-6 && matches!(children[1].kind, NodeKind::Image(_)));
    assert_eq!(s.doc().unwrap().selection.objects.to_vec(), [id(&out)]);
    assert!(s.execute("object.rasterize", &json!({"colorModel": "lab"})).is_err());
}

/// A rectangle of 40 × 30 pt with its default stroke and a red fill, selected.
fn red_rectangle(s: &mut Session) -> NodeId {
    let r = id(&s.execute("shape.rectangle", &json!({"x": 50.5, "y": 50.25, "width": 40, "height": 30})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [r.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
    r
}

#[test]
fn the_rasterize_effect_keeps_the_path_and_expands_to_the_image_object_rasterize_makes() {
    let cases = [
        (
            json!({"useDocumentResolution": false, "resolution": 150, "background": "white", "colorModel": "grayscale", "antiAlias": "none", "addAround": 3}),
            json!({"ppi": 150, "background": "white", "colorModel": "grayscale", "antiAlias": "none", "addAround": 3}),
        ),
        // At the document's resolution (300 ppi here), clipped to the art's outline.
        (
            json!({"clippingMask": true, "antiAlias": "type"}),
            json!({"ppi": 300, "clippingMask": true, "antiAlias": "type", "background": "transparent"}),
        ),
    ];
    for (effect, object) in cases {
        let mut s = session();
        s.execute(C, &json!({"resolution": "high"})).unwrap();
        let r = red_rectangle(&mut s);
        let before = s.doc().unwrap().doc.node(r).unwrap().path_data().cloned();
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": effect, "ids": [r.0]})).unwrap();
        let d = s.doc().unwrap().doc.clone();
        let n = d.node(r).unwrap();
        assert_eq!((n.path_data().cloned(), n.appearance.effects[0].id.as_str()), (before, "rasterize"), "the path stays as it was");
        // Saved and read back.
        let back = vectorcraft_format::load(&vectorcraft_format::save_file(&d)).unwrap();
        assert_eq!(back.node(r).unwrap().appearance.effects, n.appearance.effects);
        // Object › Rasterize of the same rectangle.
        let mut o = session();
        o.execute(C, &json!({"resolution": "high"})).unwrap();
        red_rectangle(&mut o);
        let made = id(&o.execute("object.rasterize", &object).unwrap());
        let od = &o.doc().unwrap().doc;
        let want = rasterized(od, od.node(made).unwrap());
        // PDF export draws that image in its place.
        let flat = crate::flatten_raster_effects(&d).unwrap();
        assert_eq!(rasterized(&flat, &flat.layers[0].children().unwrap()[0]), want, "{effect}");
        // So does Expand Appearance.
        s.execute("effect.expandAppearance", &json!({"ids": [r.0]})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert_eq!(rasterized(d, d.node(r).unwrap()), want, "{effect}");
    }
}

/// A 60 × 60 pt page with a group of a 1 pt square in the page corner, where an image of the group
/// starts, and at `x` on the baseline 40 the character "▬", a black bar 9 1/6 pt wide, which is its
/// advance of 0.304 em.
fn barred_group(x: f64) -> (Document, NodeId) {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, CharStyle, Node, TextObject};

    let mut d = Document::new(60.0, 60.0);
    let size = (9.0 + 1.0 / 6.0) / 0.304;
    let style = CharStyle { font_family: "Source Sans 3".into(), size, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let mut t = TextObject::point(craft_geom::Point::new(x, 40.0), "\u{25ac}", style);
    t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
    let bar = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 1.0, 1.0));
    let square = Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let group = Node::group(d.alloc_id(), vec![bar.into(), square.into()]);
    let layer = d.layers[0].id;
    let group = d.insert(Some(layer), 0, group).unwrap();
    (d, group)
}

/// The alpha of the last column of `png`, `columns` pixels wide, in row 32. That row lies inside the
/// bar of [`barred_group`], which covers 5.9 to 9.3 pt above the baseline.
fn end_of_bar(png: &[u8], columns: u32) -> u8 {
    let pixels = craft_image_codecs::decode(png).unwrap().to_rgba8();
    pixels.as_chunks::<4>().0[33 * columns as usize - 1][3]
}

/// The image that PDF export makes of a Rasterize effect holds a letter that ends a third of a pixel
/// before the edge of the art and is drawn half a pixel further out. An image whose letter stays
/// inside gets no more columns.
#[test]
fn an_exported_rasterize_image_has_room_for_the_letters_it_moves_to_whole_pixels() {
    // At 10.5 the bar ends at 19 2/3 and is drawn at 11, up to 20 1/6. At 10.25 it ends at 19 5/12 and
    // is drawn at 10, up to 19 1/6.
    for (x, columns) in [(10.5, 21), (10.25, 20)] {
        let (d, group) = barred_group(x);
        let mut s = Session::new();
        s.add_document(d, None);
        let params = json!({"useDocumentResolution": false, "resolution": 72, "antiAlias": "type"});
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": params, "ids": [group.0]})).unwrap();
        let flat = crate::flatten_raster_effects(&s.doc().unwrap().doc).unwrap();
        let (width, _, xf, png, _) = rasterized(&flat, &flat.layers[0].children().unwrap()[0]);
        assert_eq!((width, xf), (columns, craft_geom::Affine::IDENTITY), "the bar at {x}");
        let last = end_of_bar(&png, columns);
        assert!(last.abs_diff(43) <= 4, "the bar at {x} covers a sixth of the last column: {last}");
    }
}

/// Object › Rasterize with `clipBounds` starts the image half a point into the page. The bar that ends
/// at 19 5/12 is drawn at 10 1/2 on its pixels, up to 19 2/3, a sixth of a pixel past 19 columns. When
/// the clip ends at 19 1/2, the image stops there. The bar at 10 1/2 stays where it is, which fits in
/// 20 columns, though the pixels of the whole page would move it out.
#[test]
fn a_clipped_rasterize_image_has_room_for_the_letters_on_its_own_pixels() {
    for (x, right, columns) in [(10.25, 60.0, 20), (10.25, 19.5, 19), (10.5, 60.0, 20)] {
        let (d, group) = barred_group(x);
        let mut s = Session::new();
        s.add_document(d, None);
        let params = json!({"ids": [group.0], "ppi": 72, "antiAlias": "type", "background": "transparent", "clipBounds": [0.5, 0, right, 60]});
        let made = id(&s.execute("object.rasterize", &params).unwrap());
        let d = &s.doc().unwrap().doc;
        let (width, _, xf, png, _) = rasterized(d, d.node(made).unwrap());
        assert_eq!((width, xf), (columns, craft_geom::Affine::translate((0.5, 0.0))), "the bar at {x} clipped at {right}");
        let last = end_of_bar(&png, columns);
        let expected = if columns == 20 { 43 } else { 255 };
        assert!(last.abs_diff(expected) <= 4, "the bar at {x} clipped at {right} covers {last} of the last column");
    }
}

/// The clipping mask of an image with Type anti-aliasing ends where the image draws the bar, on whole
/// pixels: for Object › Rasterize, with the image from the page corner and from half a point into the
/// page, for Expand Appearance and for PDF export. The column that the bar covers a sixth of is in it.
#[test]
fn a_clipping_mask_shows_the_letters_that_the_rasterize_image_moves_to_whole_pixels() {
    // On the pixels from 0, the bar at 10.5 is drawn at 11, up to 20 1/6. On those from 1/2, the bar at
    // 10.25 is drawn at 10.5, up to 19 2/3.
    let whole = json!({"ppi": 72, "antiAlias": "type", "background": "transparent", "clippingMask": true});
    let mut part = whole.clone();
    part["clipBounds"] = json!([0.5, 0, 60, 60]);
    let effect = json!({"useDocumentResolution": false, "resolution": 72, "antiAlias": "type", "clippingMask": true});
    let cases = [
        ("Object > Rasterize", 10.5, &whole, 21, 20.0 + 1.0 / 6.0),
        ("Object > Rasterize with clipBounds", 10.25, &part, 20, 19.0 + 2.0 / 3.0),
        ("Expand Appearance", 10.5, &effect, 21, 20.0 + 1.0 / 6.0),
        ("PDF export", 10.5, &effect, 21, 20.0 + 1.0 / 6.0),
    ];
    for (what, x, params, columns, right) in cases {
        let (d, group) = barred_group(x);
        let mut s = Session::new();
        s.add_document(d, None);
        let mut params = params.clone();
        if what.starts_with("Object") {
            params["ids"] = json!([group.0]);
            s.execute("object.rasterize", &params).unwrap();
        } else {
            s.execute("effect.apply", &json!({"effect": "rasterize", "params": params, "ids": [group.0]})).unwrap();
        }
        if what == "Expand Appearance" {
            s.execute("effect.expandAppearance", &json!({"ids": [group.0]})).unwrap();
        }
        let d = &s.doc().unwrap().doc;
        let flat = if what == "PDF export" { crate::flatten_raster_effects(d).unwrap() } else { (**d).clone() };
        let (width, _, _, png, clip) = rasterized(&flat, &flat.layers[0].children().unwrap()[0]);
        assert_eq!(width, columns, "{what}: the image holds the bar");
        assert!(end_of_bar(&png, columns).abs_diff(43) <= 4, "{what}: the bar covers a sixth of the last column");
        let end = clip.unwrap().bounds().unwrap().x1;
        assert!((end - right).abs() < 1e-3, "{what}: the clipping mask ends at {end}, the bar at {right}");
    }
}

/// A bar below `clipBounds`, 30 pt or less than a point past its lower edge, adds no column.
#[test]
fn a_letter_below_the_clip_does_not_widen_the_rasterize_image() {
    for bottom in [1, 30] {
        let (d, group) = barred_group(10.25);
        let mut s = Session::new();
        s.add_document(d, None);
        let params = json!({"ids": [group.0], "ppi": 72, "antiAlias": "type", "clipBounds": [0.5, 0, 60, bottom]});
        let made = s.execute("object.rasterize", &params).unwrap();
        assert_eq!(made["width"], 19, "clipped at {bottom}");
    }
}

/// A letter that passes the left edge moves the start of the image to the edge of `clipBounds`, between
/// the pixels it was measured on, and the letter at the right edge gets the room it needs on the new
/// pixels.
#[test]
fn a_clipped_rasterize_image_measures_its_letters_on_the_pixels_that_the_clip_moves() {
    use craft_geom::Affine;

    // On the pixels that start at -1/2, both right bars are drawn at 10 1/2 and end at 19 2/3, in column
    // 21. The first ends at 19 5/12 and needs that column more. The second ends there in the art, and
    // only the pixels that start at 0 would move it out to a further column.
    for x in [10.25, 10.5] {
        let (mut d, group) = barred_group(x);
        let mut left = (*d.node(group).unwrap().children().unwrap()[0]).clone();
        left.id = d.alloc_id();
        // The reflected bar ends on the left at 1/12 and is drawn from -1/6 on the pixels that start at 0.
        left.transform(Affine::translate((9.25 + x, 0.0)) * Affine::scale_non_uniform(-1.0, 1.0), false);
        d.insert(Some(group), 0, left).unwrap();

        let mut s = Session::new();
        s.add_document(d, None);
        let params = json!({"ids": [group.0], "ppi": 72, "antiAlias": "type", "padding": 0, "clipBounds": [-0.5, 0, 60, 60]});
        let made = s.execute("object.rasterize", &params).unwrap();
        assert_eq!(made["width"], 21, "the bar at {x}");
    }
}

#[test]
fn the_rasterize_effect_follows_edits_to_the_path() {
    let mut s = session();
    let r = red_rectangle(&mut s);
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": {"background": "white"}, "ids": [r.0]})).unwrap();
    let width = |s: &Session| {
        let flat = crate::flatten_raster_effects(&s.doc().unwrap().doc).unwrap();
        rasterized(&flat, &flat.layers[0].children().unwrap()[0]).0
    };
    let before = width(&s);
    // Direct Selection moves the right-hand anchors 20 pt: the image widens with the path.
    s.execute("select.anchors", &json!({"id": r.0, "anchors": [[0, 1], [0, 2]]})).unwrap();
    s.execute("path.moveAnchors", &json!({"dx": 20, "dy": 0})).unwrap();
    let n = s.doc().unwrap().doc.node(r).unwrap().clone();
    assert!(matches!(n.kind, NodeKind::Path { .. }) && n.appearance.effects.len() == 1);
    assert_eq!(width(&s), before + 20, "72 ppi: a pixel a point");
}

#[test]
fn rasterize_measures_the_art_its_geometry_effects_draw() {
    let mut s = session();
    let r = red_rectangle(&mut s);
    s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": 100}, "ids": [r.0]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": {"background": "white"}, "ids": [r.0]})).unwrap();
    s.execute("effect.expandAppearance", &json!({"ids": [r.0]})).unwrap();
    let d = &s.doc().unwrap().doc;
    let (width, _, xf, ..) = rasterized(d, d.node(r).unwrap());
    // The rectangle as the Transform effect draws it: 100 pt to the right, 41 pt wide with its stroke.
    assert_eq!((xf.translation().x, width), (150.0, 41));
}

/// A Transform effect after Rasterize moves the image the Rasterize effect makes: Expand Appearance
/// and PDF export make the image of the art before the Transform effect, as Object › Rasterize
/// makes it, and place it through the effect's map, as the canvas draws it.
#[test]
fn expand_rasterize_then_transform_matches_canvas() {
    let mut o = session();
    red_rectangle(&mut o);
    let made = id(&o.execute("object.rasterize", &json!({"ppi": 72, "background": "white", "addAround": 2})).unwrap());
    let od = &o.doc().unwrap().doc;
    let (w, h, xf, png, _) = rasterized(od, od.node(made).unwrap());
    // About the center of the rectangle's path.
    let about = |m: craft_geom::Affine| craft_geom::Affine::translate((70.5, 65.25)) * m * craft_geom::Affine::translate((-70.5, -65.25));
    let cases = [
        (json!({"scaleH": 200, "scaleV": 200}), about(craft_geom::Affine::scale(2.0))),
        (json!({"rotate": 30}), about(craft_geom::Affine::rotate(-30f64.to_radians()))),
        (
            json!({"rotate": 30, "moveH": 10, "strokes": true}),
            craft_geom::Affine::translate((10.0, 0.0)) * about(craft_geom::Affine::rotate(-30f64.to_radians())),
        ),
    ];
    for (params, map) in cases {
        let mut s = session();
        let r = red_rectangle(&mut s);
        let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "white", "addAround": 2});
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": raster, "ids": [r.0]})).unwrap();
        s.execute("effect.apply", &json!({"effect": "distort.transform", "params": params.clone(), "ids": [r.0]})).unwrap();
        let check = |d: &Document, n: &vectorcraft_doc::Node, what: &str| {
            let (w2, h2, xf2, png2, _) = rasterized(d, n);
            assert_eq!((w2, h2), (w, h), "{what} {params}");
            assert!(png2 == png, "{what} {params}: the same pixels");
            let want = map * xf;
            let diffs: Vec<f64> = xf2.as_coeffs().iter().zip(want.as_coeffs()).map(|(a, b)| (a - b).abs()).collect();
            assert_eq!(diffs.len(), 6, "{what} {params}: {xf2:?} {want:?}");
            assert!(diffs.iter().all(|&d| d < 1e-6), "{what} {params}: {xf2:?} {want:?}");
        };
        let flat = crate::flatten_raster_effects(&s.doc().unwrap().doc).unwrap();
        check(&flat, &flat.layers[0].children().unwrap()[0], "PDF export");
        s.execute("effect.expandAppearance", &json!({"ids": [r.0]})).unwrap();
        let d = &s.doc().unwrap().doc;
        check(d, d.node(r).unwrap(), "Expand Appearance");
    }
    // A Transform effect that scales the image to nothing leaves nothing in PDF export, as the
    // canvas draws nothing.
    // So does one with a blur or another Rasterize after it.
    for last in [None, Some("blur.gaussian"), Some("rasterize")] {
        let mut s = session();
        let r = red_rectangle(&mut s);
        let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "white", "addAround": 2});
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": raster, "ids": [r.0]})).unwrap();
        s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"scaleH": 0}, "ids": [r.0]})).unwrap();
        if let Some(last) = last {
            s.execute("effect.apply", &json!({"effect": last, "params": {}, "ids": [r.0]})).unwrap();
        }
        let flat = crate::flatten_raster_effects(&s.doc().unwrap().doc).unwrap();
        let n = &flat.layers[0].children().unwrap()[0];
        assert!(matches!(&n.kind, vectorcraft_doc::NodeKind::Group { children, .. } if children.is_empty()), "{last:?}: {:?}", n.kind);
    }
}

/// The image that a fill's or a stroke's own Rasterize effect makes moves with a Transform effect after
/// it, in the same list or among the object's: PDF export, SVG export and Expand Appearance place the
/// image that Object › Rasterize makes of the rectangle, with that fill or stroke alone, through the
/// effect's map.
#[test]
fn a_fills_or_strokes_own_rasterize_then_transform_exports_the_moved_image() {
    // The rectangle with its fill alone or its stroke alone, and the place of that one in its list.
    let painted = |s: &mut Session, fill: bool| {
        let r = red_rectangle(s);
        let other = if fill { "paint.setStroke" } else { "paint.setFill" };
        s.execute(other, &json!({"none": true, "ids": [r.0]})).unwrap();
        let at = s.doc().unwrap().doc.node(r).unwrap().appearance.items.iter().position(|i| i.is_fill() == fill).unwrap();
        (r, at)
    };
    let about = |m: craft_geom::Affine| craft_geom::Affine::translate((70.5, 65.25)) * m * craft_geom::Affine::translate((-70.5, -65.25));
    let cases = [
        (json!({"rotate": 90}), about(craft_geom::Affine::rotate(-90f64.to_radians()))),
        (json!({"rotate": 30}), about(craft_geom::Affine::rotate(-30f64.to_radians()))),
        (json!({"scaleH": 200, "scaleV": 100}), about(craft_geom::Affine::scale_non_uniform(2.0, 1.0))),
    ];
    for fill in [true, false] {
        let mut o = session();
        painted(&mut o, fill);
        let made = id(&o.execute("object.rasterize", &json!({"ppi": 72, "background": "white", "addAround": 2})).unwrap());
        let od = &o.doc().unwrap().doc;
        let (w, h, xf, png, _) = rasterized(od, od.node(made).unwrap());
        for (params, map) in &cases {
            for own in [false, true] {
                let mut s = session();
                let (r, at) = painted(&mut s, fill);
                let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "white", "addAround": 2});
                s.execute("effect.apply", &json!({"effect": "rasterize", "params": raster, "ids": [r.0], "item": at})).unwrap();
                let list = if own { Value::Null } else { json!(at) };
                s.execute("effect.apply", &json!({"effect": "distort.transform", "params": params, "ids": [r.0], "item": list})).unwrap();
                let check = |d: &Document, n: &vectorcraft_doc::Node, what: &str| {
                    let what = format!("{what}, fill {fill}, the object's Transform {own}, {params}");
                    // Exports keep the object as a group around the image.
                    let n = match &n.kind {
                        NodeKind::Group { children, clip: false } if children.len() == 1 => &*children[0],
                        _ => n,
                    };
                    let (w2, h2, xf2, png2, _) = rasterized(d, n);
                    assert_eq!((w2, h2), (w, h), "{what}");
                    assert!(png2 == png, "{what}: the same pixels");
                    let want = *map * xf;
                    let off = xf2.as_coeffs().iter().zip(want.as_coeffs()).filter(|(a, b)| (**a - b).abs() > 1e-6).count();
                    assert_eq!(off, 0, "{what}: {xf2:?} {want:?}");
                };
                let source = &s.doc().unwrap().doc;
                for (what, flat) in [("PDF", crate::flatten_raster_effects(source)), ("SVG", crate::cmd::rasterfx::flatten_pixel_effects(source))] {
                    let flat = flat.unwrap();
                    check(&flat, &flat.layers[0].children().unwrap()[0], what);
                }
                s.execute("effect.expandAppearance", &json!({"ids": [r.0]})).unwrap();
                let d = &s.doc().unwrap().doc;
                check(d, d.node(r).unwrap(), "Expand Appearance");
            }
        }
    }
}

/// The image of a stroke's own Rasterize effect with Create Clipping Mask turns with the Transform effect
/// after it in PDF export, SVG export and Expand Appearance too, clipped to the outline of the stroke: it
/// shows the half of the stroke outside the path. It has the effect's own resolution and background, not
/// those of the document.
#[test]
fn a_strokes_own_clipped_rasterize_exports_the_turned_image_of_the_stroke() {
    let mut s = session();
    let r = red_rectangle(&mut s);
    s.edit("Stroke with a clipped image", |d, _| {
        d.raster_effects_ppi = 300.0;
        d.raster_effects.background = vectorcraft_doc::Background::White;
        let n = d.node_mut(r).unwrap();
        let effect = |id: &str, params: Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "transparent", "clippingMask": true});
        let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        let mut stroke = vectorcraft_doc::AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(black, 8.0));
        stroke.effects_mut().extend([effect("rasterize", raster), effect("distort.transform", json!({"rotate": 30}))]);
        n.appearance.items = vec![stroke];
        Ok(())
    })
    .unwrap();
    // The rectangle is over 50.5 to 90.5 × 50.25 to 80.25 pt.
    let center = craft_geom::Affine::translate((70.5, 65.25));
    let map = center * craft_geom::Affine::rotate(-30f64.to_radians()) * center.inverse();
    let check = |d: &Document, n: &vectorcraft_doc::Node, what: &str| {
        // Exports keep the object as a group around the image.
        let n = match &n.kind {
            NodeKind::Group { children, clip: false } if children.len() == 1 => &*children[0],
            _ => n,
        };
        let (w, _, xf, png, clip) = rasterized(d, n);
        let turn = xf.as_coeffs()[1].atan2(xf.as_coeffs()[0]).to_degrees();
        assert!((turn + 30.0).abs() < 1e-6 && (xf.determinant() - 1.0).abs() < 1e-6, "{what}: {xf:?}, a pixel a point");
        let clip = clip.expect("a clipping path").to_bezpath();
        assert!(craft_geom::Shape::contains(&clip, map * craft_geom::Point::new(48.5, 65.25)), "{what}: the stroke outside the path");
        let pixels = craft_image_codecs::decode(&png).unwrap().to_rgba8();
        let alpha = |x: f64, y: f64| {
            let at = xf.inverse() * map * craft_geom::Point::new(x, y);
            pixels[(at.y.floor() as usize * w as usize + at.x.floor() as usize) * 4 + 3]
        };
        // Outside the path in the stroke, inside the path in the stroke, and inside the stroke.
        assert_eq!((alpha(48.5, 65.25), alpha(52.5, 65.25), alpha(70.5, 65.25)), (255, 255, 0), "{what}");
    };
    let source = &s.doc().unwrap().doc;
    for (what, flat) in [("PDF", crate::flatten_raster_effects(source)), ("SVG", crate::cmd::rasterfx::flatten_pixel_effects(source))] {
        let flat = flat.unwrap();
        check(&flat, &flat.layers[0].children().unwrap()[0], what);
    }
    s.execute("effect.expandAppearance", &json!({"ids": [r.0]})).unwrap();
    let d = &s.doc().unwrap().doc;
    check(d, d.node(r).unwrap(), "Expand Appearance");
}

/// The moved image of a brushed stroke's own Rasterize effect with Create Clipping Mask is clipped to the
/// outline of the brush art in PDF export: here a 20 pt nib along a line from 140 to 160 pt, moved from
/// x 100 to 200.
#[test]
fn a_brushed_strokes_own_clipped_rasterize_exports_all_of_its_brush_art() {
    let (mut s, n) = nib_art("a moved path");
    s.edit("Rasterize the stroke", |d, _| {
        let params = json!({"useDocumentResolution": false, "resolution": 72, "clippingMask": true});
        let stroke = d.node_mut(n).unwrap().appearance.stroke_mut().unwrap();
        stroke.effects.push(vectorcraft_doc::Effect { id: "rasterize".into(), params, visible: true });
        Ok(())
    })
    .unwrap();
    let flat = crate::flatten_raster_effects(&s.doc().unwrap().doc).unwrap();
    let object = &flat.layers[0].children().unwrap()[0];
    let image = match &object.kind {
        NodeKind::Group { children, clip: false } => &children[0],
        _ => object,
    };
    let clip = rasterized(&flat, image).4.expect("a clipping path").to_bezpath();
    let bounds = craft_geom::Shape::bounding_box(&clip);
    let off = [bounds.x0 - 190.0, bounds.y0 - 130.0, bounds.x1 - 210.0, bounds.y1 - 170.0];
    assert!(off.iter().all(|v| v.abs() < 0.5), "{bounds:?}");
}

/// The moved image of a stroke's own Rasterize effect with Create Clipping Mask is clipped to the
/// outline of the stroke with its arrowhead in PDF export.
#[test]
fn a_strokes_own_clipped_rasterize_exports_its_arrowhead() {
    let mut s = session();
    let id = s.execute("path.create", &json!({"d": "M50 60 L90 60"})).unwrap()["id"].as_u64().unwrap();
    s.edit("Stroke with a clipped image", |d, _| {
        let effect = |id: &str, params: Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "transparent", "clippingMask": true});
        let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        let mut stroke = vectorcraft_doc::StrokeLayer::new(black, 4.0);
        stroke.end_arrow = Some(vectorcraft_doc::Arrowhead::Triangle);
        stroke.arrow_align = vectorcraft_doc::ArrowAlign::Tip;
        stroke.effects = vec![effect("rasterize", raster), effect("distort.transform", json!({"moveH": 10}))];
        d.node_mut(vectorcraft_doc::NodeId(id)).unwrap().appearance.items = vec![vectorcraft_doc::AppearanceItem::Stroke(stroke)];
        Ok(())
    })
    .unwrap();
    let flat = crate::flatten_raster_effects(&s.doc().unwrap().doc).unwrap();
    let object = &flat.layers[0].children().unwrap()[0];
    let image = match &object.kind {
        NodeKind::Group { children, clip: false } => &children[0],
        _ => object,
    };
    let clip = rasterized(&flat, image).4.expect("a clipping path").to_bezpath();
    // The head reaches from x 84 to its tip at x 100, 8 pt to either side at its back.
    for y in [55.0, 60.0, 65.0] {
        assert!(craft_geom::Shape::contains(&clip, craft_geom::Point::new(87.0, y)), "the head at y {y}");
    }
    assert!(!craft_geom::Shape::contains(&clip, craft_geom::Point::new(70.0, 65.0)), "beside the line");
}

/// Exports keep a fill whose Rasterize image moves apart from the fill under it: a path and a turned
/// image, each with an id of its own, in a group with the object's id.
#[test]
fn an_export_places_the_moved_image_of_one_fill_over_the_other() {
    let mut s = session();
    let r = red_rectangle(&mut s);
    s.execute("paint.setStroke", &json!({"none": true, "ids": [r.0]})).unwrap();
    s.edit("Add a fill over the first", |d, _| {
        let n = d.node_mut(r).unwrap();
        let mut upper = n.appearance.items.iter().find(|i| i.is_fill()).unwrap().clone();
        let effect = |id: &str, params: Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "white"});
        upper.effects_mut().extend([effect("rasterize", raster), effect("distort.transform", json!({"rotate": 30}))]);
        n.appearance.items.push(upper);
        Ok(())
    })
    .unwrap();
    let d = &s.doc().unwrap().doc;
    let flat = crate::flatten_raster_effects(d).unwrap();
    let object = &flat.layers[0].children().unwrap()[0];
    let NodeKind::Group { children, .. } = &object.kind else { panic!("a group: {:?}", object.kind_label()) };
    let [below, above] = &children[..] else { panic!("two members: {}", children.len()) };
    assert_eq!(below.path_data().and_then(|p| p.bounds()), Some(craft_geom::Rect::new(50.5, 50.25, 90.5, 80.25)));
    let (.., xf, _, _) = rasterized(&flat, above);
    let turn = xf.as_coeffs()[1].atan2(xf.as_coeffs()[0]).to_degrees();
    assert!((turn + 30.0).abs() < 1e-6, "{turn}");
    assert_eq!(object.id, r);
    let ids = std::collections::HashSet::from([object.id, below.id, above.id]);
    assert_eq!(ids.len(), 3);
}

/// PDF export, SVG export and Expand Appearance place the turned image of a fill's own Rasterize effect
/// where they do without `imagesAround` and `movesArt`, params that no command sets, on its Transform
/// effect and on a hidden one of the object.
#[test]
fn params_in_a_file_do_not_change_an_exported_image() {
    let made = |extra: &[(&str, Value)]| {
        let mut s = session();
        let r = red_rectangle(&mut s);
        s.execute("paint.setStroke", &json!({"none": true, "ids": [r.0]})).unwrap();
        s.edit("Turn the image of the fill", |d, _| {
            let n = d.node_mut(r).unwrap();
            let effect = |id: &str, params: Value, visible| vectorcraft_doc::Effect { id: id.into(), params, visible };
            let mut turn = json!({"rotate": 30});
            for (key, value) in extra {
                turn[*key] = value.clone();
            }
            let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "white"});
            let fill = n.appearance.items.iter_mut().find(|i| i.is_fill()).unwrap();
            fill.effects_mut().extend([effect("rasterize", raster, true), effect("distort.transform", turn.clone(), true)]);
            n.appearance.effects.push(effect("distort.transform", turn, false));
            Ok(())
        })
        .unwrap();
        let image = |d: &Document, n: &vectorcraft_doc::Node| {
            // Exports keep the object as a group around the image.
            let n = match &n.kind {
                NodeKind::Group { children, clip: false } if children.len() == 1 => &*children[0],
                _ => n,
            };
            let (w, h, xf, png, _) = rasterized(d, n);
            (w, h, xf.as_coeffs(), png)
        };
        let source = &s.doc().unwrap().doc;
        let mut images = vec![];
        for flat in [crate::flatten_raster_effects(source), crate::cmd::rasterfx::flatten_pixel_effects(source)] {
            let flat = flat.unwrap();
            images.push(image(&flat, &flat.layers[0].children().unwrap()[0]));
        }
        s.execute("effect.expandAppearance", &json!({"ids": [r.0]})).unwrap();
        let d = &s.doc().unwrap().doc;
        images.push(image(d, d.node(r).unwrap()));
        images
    };
    let plain = made(&[]);
    let turn = plain[0].2[1].atan2(plain[0].2[0]).to_degrees();
    assert!((turn + 30.0).abs() < 1e-6, "{turn}");
    for around in [json!([0, 0]), json!([u64::MAX, u64::MAX])] {
        let marked = made(&[("imagesAround", around.clone()), ("movesArt", json!(true))]);
        assert!(marked == plain, "{around}: the same images in the same places");
    }
}

/// PDF export, SVG export and Expand Appearance keep the image that Rasterize makes of type, an image
/// or a symbol instance when a Transform effect follows it, and place it where the canvas draws it:
/// turned about the center of the art.
#[test]
fn a_rasterized_letter_image_or_instance_exports_and_expands_turned_by_the_transform_after_it() {
    let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "white", "addAround": 2});
    // A letter, an image of 5 × 5 pixels in colors of their own, or an instance of a symbol of two
    // rectangles, the last two 24 pt wide, with a Rasterize effect.
    let made = |kind: &str| {
        let mut s = session();
        let n = if kind == "letter" {
            id(&s.execute("text.create", &json!({"x": 50, "y": 100, "text": "R", "size": 40})).unwrap())
        } else if kind == "instance" {
            let mut made = NodeId(0);
            s.edit("Place", |d, _| {
                let mut part = |w: f64, h: f64, color| {
                    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, w, h));
                    let paint = vectorcraft_doc::Appearance::basic(color, vectorcraft_color::Paint::None, 0.0);
                    std::sync::Arc::new(vectorcraft_doc::Node::path(d.alloc_id(), path, paint))
                };
                let solid = |r, g, b| vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(r, g, b));
                let members = vec![part(12.0, 12.0, solid(1.0, 0.0, 0.0)), part(5.0, 8.0, solid(0.0, 0.0, 1.0))];
                let art = std::sync::Arc::new(vectorcraft_doc::Node::group(d.alloc_id(), members));
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art });
                let xf = craft_geom::Affine::translate((50.0, 60.0)) * craft_geom::Affine::scale(2.0);
                made = d.alloc_id();
                let layer = d.layers[0].id;
                d.insert(Some(layer), 0, vectorcraft_doc::Node::new(made, NodeKind::SymbolInstance { symbol: "Mark".into(), xf })).unwrap();
                Ok(())
            })
            .unwrap();
            made
        } else {
            let mut png = vec![];
            image::RgbImage::from_fn(5, 5, |x, y| image::Rgb([x as u8 * 50, y as u8 * 50, 90]))
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
            let blob = vectorcraft_doc::ImageBlob::new("image/png", png);
            let mut made = NodeId(0);
            s.edit("Place", |d, _| {
                let key = blob.content_key();
                d.images.insert(key.clone(), blob);
                let xf = craft_geom::Affine::translate((50.0, 60.0)) * craft_geom::Affine::scale(4.8);
                let image = vectorcraft_doc::ImageObject { key, width: 5, height: 5, xf, link: None, placement: Default::default(), pixels: None };
                made = d.alloc_id();
                let layer = d.layers[0].id;
                d.insert(Some(layer), 0, vectorcraft_doc::Node::new(made, NodeKind::Image(Box::new(image)))).unwrap();
                Ok(())
            })
            .unwrap();
            made
        };
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": raster, "ids": [n.0]})).unwrap();
        (s, n)
    };
    for kind in ["letter", "image", "instance"] {
        let (s, _) = made(kind);
        let flat = crate::flatten_raster_effects(&s.doc().unwrap().doc).unwrap();
        let (w, h, xf, png, _) = rasterized(&flat, &flat.layers[0].children().unwrap()[0]);
        assert!(w > 20 && h > 20, "{kind}, {w} × {h}");

        let (mut s, n) = made(kind);
        s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"rotate": 30}, "ids": [n.0]})).unwrap();
        let d = s.doc().unwrap().doc.clone();
        let (_, maps) = vectorcraft_render::rasterize_stage(&d, d.node(n).unwrap()).expect("the canvas moves the image");
        let [map] = maps[..] else { panic!("one place: {maps:?}") };
        let turn = craft_geom::Affine::rotate(-30f64.to_radians());
        let off = map.as_coeffs()[..4].iter().zip(&turn.as_coeffs()[..4]).filter(|(a, b)| (*a - *b).abs() > 1e-9).count();
        assert_eq!(off, 0, "{kind}, a turn by 30 degrees: {map:?}");
        let check = |d: &Document, n: &vectorcraft_doc::Node, what: &str| {
            let (w2, h2, xf2, png2, _) = rasterized(d, n);
            assert_eq!((w2, h2), (w, h), "{kind}, {what}");
            assert!(png2 == png, "{kind}, {what}: the same pixels");
            let want = map * xf;
            let off = xf2.as_coeffs().iter().zip(&want.as_coeffs()).filter(|(a, b)| (*a - *b).abs() > 1e-6).count();
            assert_eq!(off, 0, "{kind}, {what}: {xf2:?} {want:?}");
        };
        let flat = crate::flatten_raster_effects(&d).unwrap();
        check(&flat, &flat.layers[0].children().unwrap()[0], "PDF export");
        let flat = crate::cmd::rasterfx::flatten_pixel_effects(&d).unwrap();
        check(&flat, &flat.layers[0].children().unwrap()[0], "SVG export");
        s.execute("effect.expandAppearance", &json!({"ids": [n.0]})).unwrap();
        let d = &s.doc().unwrap().doc;
        check(d, d.node(n).unwrap(), "Expand Appearance");
    }
}

/// With copies, the Transform effect after Rasterize places the one image on the original and on
/// each copy: Expand Appearance and PDF export make a group of the image placed by each copy's
/// map, the last copy lowest and the original on top, as the canvas draws it, all on the pixels
/// Object › Rasterize makes of the art.
#[test]
fn expand_rasterize_then_copying_transform_places_the_image_on_each_copy() {
    let mut o = session();
    red_rectangle(&mut o);
    let made = id(&o.execute("object.rasterize", &json!({"ppi": 72, "background": "white", "addAround": 2})).unwrap());
    let od = &o.doc().unwrap().doc;
    let (w, h, xf, png, _) = rasterized(od, od.node(made).unwrap());
    let about = |m: craft_geom::Affine| craft_geom::Affine::translate((70.5, 65.25)) * m * craft_geom::Affine::translate((-70.5, -65.25));
    let turn = |deg: f64| about(craft_geom::Affine::rotate(-deg.to_radians()));
    let moved = |x: f64, y: f64| craft_geom::Affine::translate((x, y));
    // The Transform effects, and the maps of the copies, the lowest first.
    let cases = [
        (json!([{"moveH": 50, "copies": 2}]), vec![moved(100.0, 0.0), moved(50.0, 0.0)]),
        (json!([{"rotate": 30, "copies": 2}]), vec![turn(60.0), turn(30.0)]),
        // The second effect copies the first one's copies.
        (json!([{"moveH": 50, "copies": 1}, {"moveV": 60, "copies": 1}]), vec![moved(50.0, 60.0), moved(0.0, 60.0), moved(50.0, 0.0)]),
    ];
    for (params, mut maps) in cases {
        maps.push(craft_geom::Affine::IDENTITY);
        let mut s = session();
        let r = red_rectangle(&mut s);
        let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "white", "addAround": 2});
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": raster, "ids": [r.0]})).unwrap();
        for p in params.as_array().unwrap() {
            s.execute("effect.apply", &json!({"effect": "distort.transform", "params": p, "ids": [r.0]})).unwrap();
        }
        let check = |d: &Document, n: &vectorcraft_doc::Node, what: &str| {
            let NodeKind::Group { children, clip: false } = &n.kind else { panic!("{what} {params}: a group, {:?}", n.kind_label()) };
            assert_eq!(children.len(), maps.len(), "{what} {params}");
            let mut keys = std::collections::HashSet::new();
            for (c, map) in children.iter().zip(maps.iter().copied()) {
                let (w2, h2, xf2, png2, _) = rasterized(d, c);
                assert_eq!((w2, h2), (w, h), "{what} {params}");
                assert!(png2 == png, "{what} {params}: the same pixels");
                let want = map * xf;
                let diffs: Vec<f64> = xf2.as_coeffs().iter().zip(want.as_coeffs()).map(|(a, b)| (a - b).abs()).collect();
                assert_eq!(diffs.len(), 6, "{what} {params}: {xf2:?} {want:?}");
                assert!(diffs.iter().all(|&d| d < 1e-6), "{what} {params}: {xf2:?} {want:?}");
                if let NodeKind::Image(im) = &c.kind {
                    keys.insert(im.key.clone());
                }
            }
            assert_eq!(keys.len(), 1, "{what} {params}: one image for all the placements");
            let mut ids = std::collections::HashSet::new();
            n.walk(&mut |c| assert!(ids.insert(c.id), "{what} {params}: id {:?} twice", c.id));
        };
        let flat = crate::flatten_raster_effects(&s.doc().unwrap().doc).unwrap();
        check(&flat, &flat.layers[0].children().unwrap()[0], "PDF export");
        s.execute("effect.expandAppearance", &json!({"ids": [r.0]})).unwrap();
        let d = &s.doc().unwrap().doc;
        check(d, d.node(r).unwrap(), "Expand Appearance");
    }
}

/// With a Drop Shadow after the Transform effect, PDF export keeps the image Object › Rasterize
/// makes of the art, placed through the Transform effect's map, over an image of its shadow. With a
/// blur after it, PDF export and Expand Appearance make one image of the object.
#[test]
fn raster_effects_after_the_transform_export_around_the_placed_image() {
    let mut o = session();
    red_rectangle(&mut o);
    let made = id(&o.execute("object.rasterize", &json!({"ppi": 72, "background": "white", "addAround": 2})).unwrap());
    let od = &o.doc().unwrap().doc;
    let (w, h, xf, png, _) = rasterized(od, od.node(made).unwrap());
    let about = |m: craft_geom::Affine| craft_geom::Affine::translate((70.5, 65.25)) * m * craft_geom::Affine::translate((-70.5, -65.25));
    let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "white", "addAround": 2});
    let turn = json!({"rotate": 30});
    let listed = |last: &str| {
        let mut s = session();
        let r = red_rectangle(&mut s);
        for (effect, params) in [("rasterize", &raster), ("distort.transform", &turn), (last, &json!({}))] {
            s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [r.0]})).unwrap();
        }
        (s, r)
    };
    let (s, r) = listed("stylize.dropShadow");
    let flat = crate::flatten_raster_effects(&s.doc().unwrap().doc).unwrap();
    let n = &flat.layers[0].children().unwrap()[0];
    assert_eq!(n.id, r);
    let NodeKind::Group { children, clip: false } = &n.kind else { panic!("a group, {:?}", n.kind_label()) };
    let [shadow, image] = &children[..] else { panic!("the shadow and the image: {}", children.len()) };
    assert!(matches!(shadow.kind, NodeKind::Image(_)), "{:?}", shadow.kind_label());
    let (w2, h2, xf2, png2, _) = rasterized(&flat, image);
    assert_eq!((w2, h2), (w, h));
    assert!(png2 == png, "the same pixels");
    let want = about(craft_geom::Affine::rotate(-30f64.to_radians())) * xf;
    let diffs: Vec<f64> = xf2.as_coeffs().iter().zip(want.as_coeffs()).map(|(a, b)| (a - b).abs()).collect();
    assert_eq!(diffs.len(), 6);
    assert!(diffs.iter().all(|&d| d < 1e-6), "{xf2:?} {want:?}");
    let mut ids = std::collections::HashSet::new();
    n.walk(&mut |c| assert!(ids.insert(c.id), "id {:?} twice", c.id));

    let (mut s, r) = listed("blur.gaussian");
    let flat = crate::flatten_raster_effects(&s.doc().unwrap().doc).unwrap();
    rasterized(&flat, &flat.layers[0].children().unwrap()[0]);
    s.execute("effect.expandAppearance", &json!({"ids": [r.0]})).unwrap();
    let d = &s.doc().unwrap().doc;
    rasterized(d, d.node(r).unwrap());
}

/// A red path without a stroke, an instance of a symbol or a group that holds one, the letter R or an
/// image, as `kind` names it, with the effects `row` on its fill. The fill of the instance has no paint,
/// and the fill of the image paints its frame below it.
fn red_with_fill_effects(kind: &str, row: &[vectorcraft_doc::Effect]) -> (Session, NodeId) {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::text::{CharStyle, TextObject};
    use vectorcraft_doc::{Appearance, AppearanceItem, Effect, FillLayer, ImageBlob, ImageObject, Node, Symbol};
    let mut s = session();
    let mut made = NodeId(0);
    s.edit("Place", |d, _| {
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(50.5, 50.25, 90.5, 80.25));
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let art = Node::path(d.alloc_id(), square, Appearance::basic(red.clone(), Paint::None, 0.0));
        made = d.alloc_id();
        let mut fill = FillLayer::new(red);
        let node = match kind {
            "path" => art.kind.clone(),
            "instance" => {
                d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: std::sync::Arc::new(art) });
                fill.paint = Paint::None;
                NodeKind::SymbolInstance { symbol: "Mark".into(), xf: craft_geom::Affine::IDENTITY }
            }
            "group" => NodeKind::Group { children: vec![std::sync::Arc::new(art)], clip: false },
            "letter" => {
                let style = CharStyle { size: 40.0, ..Default::default() };
                NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(50.5, 80.25), "R", style)))
            }
            "image" => {
                let mut png = vec![];
                image::RgbImage::from_fn(5, 5, |x, y| image::Rgb([90, x as u8 * 50, y as u8 * 20]))
                    .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                    .unwrap();
                let blob = ImageBlob::new("image/png", png);
                let key = blob.content_key();
                d.images.insert(key.clone(), blob);
                fill.effects.push(Effect { id: "path.outlineObject".into(), params: json!({}), visible: true });
                let xf = craft_geom::Affine::translate((50.5, 50.25)) * craft_geom::Affine::scale(6.0);
                let placed = ImageObject { key, width: 5, height: 5, xf, link: None, placement: Default::default(), pixels: None };
                NodeKind::Image(Box::new(placed))
            }
            other => panic!("no such object: {other}"),
        };
        let mut n = Node::new(made, node);
        fill.effects.extend_from_slice(row);
        n.appearance.items = vec![AppearanceItem::Fill(fill)];
        if kind == "image" {
            n.appearance.set_contents_at(1);
        }
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, n).unwrap();
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [made.0]})).unwrap();
    (s, made)
}

/// The Rasterize effect of an object whose fill has a Drop Shadow makes the image Object › Rasterize
/// makes of the object with that shadow. A Transform effect after it that moves the object by a part of
/// a pixel moves those pixels: PDF export, SVG export and Expand Appearance place them where the canvas
/// draws them.
#[test]
fn a_rasterize_image_holds_the_shadow_of_a_fill_and_moves_by_a_part_of_a_pixel() {
    let shadow = || vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: json!({"x": 7, "y": 5, "blur": 1.5, "opacity": 80, "color": "#204060"}),
        visible: true,
    };
    let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "white", "addAround": 2});
    let cases = [("path", false), ("path", true), ("instance", true), ("letter", true), ("image", true), ("group", false), ("group", true)];
    for (kind, moved) in cases {
        let what = format!("{kind}, moved {moved}");
        let object = |row: &[vectorcraft_doc::Effect]| {
            let (mut o, _) = red_with_fill_effects(kind, row);
            let made = id(&o.execute("object.rasterize", &json!({"ppi": 72, "background": "white", "addAround": 2})).unwrap());
            let od = &o.doc().unwrap().doc;
            rasterized(od, od.node(made).unwrap())
        };
        let (w, h, xf, png, _) = object(&[shadow()]);
        let (plain_w, plain_h, ..) = object(&[]);
        assert!(w > plain_w && h > plain_h, "{what}: room for the shadow, {w} × {h}, {plain_w} × {plain_h} without it");
        let pixels = craft_image_codecs::decode(&png).unwrap().to_rgba8();
        let pixels = pixels.as_chunks::<4>().0;
        assert!(
            pixels.iter().enumerate().any(|(i, p)| i % w as usize >= plain_w as usize && p[2] > p[0]),
            "{what}: the image shows the blue shadow beyond the plain image"
        );
        if kind == "image" {
            assert!(pixels.iter().any(|p| p[1] > p[0] && p[1] > p[2]), "{what}: the image retains its green pixels");
        }

        let (mut s, n) = red_with_fill_effects(kind, &[shadow()]);
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": raster, "ids": [n.0], "item": null})).unwrap();
        if moved {
            let params = json!({"moveH": 0.3, "moveV": 0.4});
            s.execute("effect.apply", &json!({"effect": "distort.transform", "params": params, "ids": [n.0], "item": null})).unwrap();
        }
        let d = s.doc().unwrap().doc.clone();
        let map = if moved {
            let (_, maps) = vectorcraft_render::rasterize_stage(&d, d.node(n).unwrap()).expect("the canvas moves the image");
            let [map] = maps[..] else { panic!("{what}, one place: {maps:?}") };
            let by = map.translation();
            assert!((by.x - 0.3).abs() < 1e-9 && (by.y - 0.4).abs() < 1e-9, "{what}: {map:?}");
            map
        } else {
            craft_geom::Affine::IDENTITY
        };
        let check = |d: &Document, n: &vectorcraft_doc::Node, route: &str| {
            let (w2, h2, xf2, png2, _) = rasterized(d, n);
            assert_eq!((w2, h2), (w, h), "{what}, {route}");
            assert!(png2 == png, "{what}, {route}: the same pixels");
            let want = map * xf;
            let off = xf2.as_coeffs().iter().zip(&want.as_coeffs()).filter(|(a, b)| (*a - *b).abs() > 1e-6).count();
            assert_eq!(off, 0, "{what}, {route}: {xf2:?} {want:?}");
        };
        let flat = crate::flatten_raster_effects(&d).unwrap();
        check(&flat, &flat.layers[0].children().unwrap()[0], "PDF export");
        let flat = crate::cmd::rasterfx::flatten_pixel_effects(&d).unwrap();
        check(&flat, &flat.layers[0].children().unwrap()[0], "SVG export");
        s.execute("effect.expandAppearance", &json!({"ids": [n.0]})).unwrap();
        let d = &s.doc().unwrap().doc;
        check(d, d.node(n).unwrap(), "Expand Appearance");
    }
}

/// An object with two fills and its own Rasterize effect exports the image that Object › Rasterize makes of
/// both. A black fill at 40% opacity with a transparent Bitmap Rasterize of its own is clear in it, so the
/// white fill under it shows.
#[test]
fn a_rasterize_image_of_two_fills_keeps_the_opacity_of_one_with_its_own_rasterize() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{AppearanceItem, Effect, FillLayer};
    let bitmap = json!({"colorModel": "bitmap", "background": "transparent", "useDocumentResolution": false, "resolution": 72});
    let made = || {
        let (mut s, n) = red_with_fill_effects("path", &[Effect { id: "rasterize".into(), params: bitmap.clone(), visible: true }]);
        s.edit("Fills", |d, _| {
            let items = &mut d.node_mut(n).unwrap().appearance.items;
            let mut upper = items.iter().find(|i| i.is_fill()).unwrap().clone();
            if let AppearanceItem::Fill(f) = &mut upper {
                (f.paint, f.opacity) = (Paint::solid(Color::BLACK), 0.4);
            }
            *items = vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::WHITE))), upper];
            Ok(())
        })
        .unwrap();
        (s, n)
    };
    let (mut o, _) = made();
    let image = id(&o.execute("object.rasterize", &json!({"ppi": 72, "background": "transparent"})).unwrap());
    let od = &o.doc().unwrap().doc;
    let (w, h, xf, png, _) = rasterized(od, od.node(image).unwrap());
    let pixels = craft_image_codecs::decode(&png).unwrap().to_rgba8();
    let middle = (h / 2 * w + w / 2) as usize;
    assert_eq!(pixels.as_chunks::<4>().0[middle], [255; 4], "the upper fill is clear");

    let (mut s, n) = made();
    let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "transparent"});
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": raster, "ids": [n.0], "item": null})).unwrap();
    let source = &s.doc().unwrap().doc;
    for (what, flat) in [("PDF", crate::flatten_raster_effects(source)), ("SVG", crate::cmd::rasterfx::flatten_pixel_effects(source))] {
        let flat = flat.unwrap();
        let (w2, h2, xf2, png2, _) = rasterized(&flat, &flat.layers[0].children().unwrap()[0]);
        assert_eq!((w2, h2, xf2.as_coeffs()), (w, h, xf.as_coeffs()), "{what}");
        assert!(png2 == png, "{what}: the same pixels");
    }
}

/// Create Clipping Mask keeps the white around a fill whose own Rasterize image, on white with 2 pt around
/// the art, a Transform effect moves by 60 pt, with and without a fill under it. PDF export, SVG export,
/// Expand Appearance and Object › Rasterize clip to the box of that image, as the canvas does.
#[test]
fn a_clipping_mask_keeps_the_white_of_a_fill_image_that_moves() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{AppearanceItem, Effect, FillLayer};
    let white = json!({"useDocumentResolution": false, "resolution": 72, "background": "white", "addAround": 2});
    let row = [("rasterize", white), ("distort.transform", json!({"moveH": 60}))].map(|(id, params)| Effect { id: id.into(), params, visible: true });
    for under in [false, true] {
        let made = || {
            let (mut s, n) = red_with_fill_effects("path", &row);
            if under {
                s.edit("Fill", |d, _| {
                    let green = AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0))));
                    d.node_mut(n).unwrap().appearance.items.insert(0, green);
                    Ok(())
                })
                .unwrap();
            }
            (s, n)
        };
        let check = |n: &vectorcraft_doc::Node, route: &str| {
            let NodeKind::Group { children, clip: true } = &n.kind else { panic!("{under}, {route}: a clip group, {:?}", n.kind_label()) };
            let b = children[0].geometric_bounds().unwrap();
            // The moved art ends at 150.5, 80.25.
            assert!((152.25..154.0).contains(&b.x1) && (82.0..84.0).contains(&b.y1), "{under}, {route}: {b:?}");
            // The fill under it starts at 50.5, and the white of the image 2 pt before 110.5.
            let left = if under { 50.0..51.0 } else { 107.0..109.0 };
            assert!(left.contains(&b.x0), "{under}, {route}: {b:?}");
        };
        let (mut s, n) = made();
        let mask = json!({"useDocumentResolution": false, "resolution": 72, "background": "transparent", "clippingMask": true});
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": mask, "ids": [n.0], "item": null})).unwrap();
        let d = &s.doc().unwrap().doc;
        let flat = crate::flatten_raster_effects(d).unwrap();
        check(&flat.layers[0].children().unwrap()[0], "PDF export");
        let flat = crate::cmd::rasterfx::flatten_pixel_effects(d).unwrap();
        check(&flat.layers[0].children().unwrap()[0], "SVG export");
        s.execute("effect.expandAppearance", &json!({"ids": [n.0]})).unwrap();
        check(s.doc().unwrap().doc.node(n).unwrap(), "Expand Appearance");

        let (mut s, _) = made();
        let made = id(&s.execute("object.rasterize", &json!({"ppi": 72, "background": "transparent", "clippingMask": true})).unwrap());
        check(s.doc().unwrap().doc.node(made).unwrap(), "Object › Rasterize");
    }
}

/// With an outer glow on its fill, an object's Rasterize effect makes the exported image in its own color
/// model. A blur of the object after it makes one image with the document's raster effects settings.
#[test]
fn a_blur_after_rasterize_exports_with_the_document_settings_beside_a_fill_effect() {
    for (blur, moved) in [(false, false), (true, false), (true, true)] {
        let glow = vectorcraft_doc::Effect {
            id: "stylize.outerGlow".into(),
            params: json!({"blur": 3.5, "opacity": 90, "mode": "normal", "color": "#00c040"}),
            visible: true,
        };
        let (mut s, n) = red_with_fill_effects("path", &[glow]);
        s.execute(C, &json!({"colorModel": "grayscale"})).unwrap();
        let mut listed = vec![("rasterize", json!({"colorModel": "document", "background": "white"}))];
        if moved {
            listed.push(("distort.transform", json!({"moveH": 0.6})));
        }
        if blur {
            listed.push(("blur.gaussian", json!({"radius": 2.5})));
        }
        for (effect, params) in listed {
            s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [n.0], "item": null})).unwrap();
        }
        let flat = crate::flatten_raster_effects(&s.doc().unwrap().doc).unwrap();
        let (.., png, _) = rasterized(&flat, &flat.layers[0].children().unwrap()[0]);
        let pixels = craft_image_codecs::decode(&png).unwrap().to_rgba8();
        let (pixels, _) = pixels.as_chunks::<4>();
        assert!(pixels.iter().any(|p| p[3] == 255 && p[1] < 128), "blur {blur}, moved {moved}: the image shows the object");
        let colored = pixels.iter().filter(|p| p[0] != p[1] || p[1] != p[2]).count();
        assert_eq!(colored == 0, blur, "blur {blur}, moved {moved}: {colored} colored pixels");
    }
}

/// SVG export draws a Drop Shadow after the Transform effect with a filter, on a group that holds the
/// placed image. With a blur after the Transform effect, it holds one image of the object.
#[test]
fn a_shadow_after_the_transform_stays_a_filter_around_the_placed_image_in_svg() {
    let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "white", "addAround": 2});
    let flat = |last: Option<&str>| {
        let mut s = session();
        let r = red_rectangle(&mut s);
        for (effect, params) in [("rasterize", &raster), ("distort.transform", &json!({"rotate": 30}))] {
            s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [r.0]})).unwrap();
        }
        if let Some(last) = last {
            s.execute("effect.apply", &json!({"effect": last, "params": {}, "ids": [r.0]})).unwrap();
        }
        crate::cmd::rasterfx::flatten_pixel_effects(&s.doc().unwrap().doc).unwrap()
    };
    // The images in the document's one object, and the visible effects that object keeps.
    let read = |d: &Document| {
        let n = &d.layers[0].children().unwrap()[0];
        let mut images = vec![];
        n.walk(&mut |c| {
            if let NodeKind::Image(im) = &c.kind {
                images.push((im.xf, d.images[&im.key].bytes.to_vec()));
            }
        });
        let live: Vec<String> = n.appearance.effects.iter().filter(|e| e.visible).map(|e| e.id.clone()).collect();
        (matches!(n.kind, NodeKind::Group { clip: false, .. }), images, live)
    };
    let (_, alone, live) = read(&flat(None));
    assert_eq!((alone.len(), live.len()), (1, 0));
    let (group, images, live) = read(&flat(Some("stylize.dropShadow")));
    assert!(group, "a group");
    assert_eq!(live, ["stylize.dropShadow"]);
    assert!(images == alone, "the same image in the same place, {} of them", images.len());
    let (_, blurred, live) = read(&flat(Some("blur.gaussian")));
    assert_eq!((blurred.len(), live.len()), (1, 0));
    assert!(blurred != alone, "blurred");
}

/// A document of a letter with a Rasterize effect on white and then a Transform effect that turns it by
/// 45 degrees, its only object.
fn turned_letter() -> Document {
    let mut s = session();
    let letter = id(&s.execute("text.create", &json!({"x": 50, "y": 100, "text": "R", "size": 40})).unwrap());
    let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "white"});
    for (effect, params) in [("rasterize", raster), ("distort.transform", json!({"rotate": 45}))] {
        s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [letter.0]})).unwrap();
    }
    (*s.doc().unwrap().doc).clone()
}

/// PDF and SVG export show the images of the type in a blend or a repeat turned by the Transform effect
/// after Rasterize, as the canvas does: without an effect on the blend or repeat, and with a Drop
/// Shadow, a blur, a Rasterize effect or a color adjustment. The blend or repeat keeps its link.
#[test]
fn a_blend_or_repeat_exports_the_turned_images_of_its_type() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Effect, Node, RepeatSpec};

    let covered = |d: &Document| -> Vec<bool> {
        let area = craft_geom::Rect::new(0.0, 0.0, 300.0, 300.0);
        vectorcraft_render::Renderer::new().render_region(d, area, 1.0, false).pixels.chunks(4).map(|p| p[3] > 128).collect()
    };
    let typed = turned_letter();
    let layer = typed.layers[0].id;
    let letter = (*typed.layers[0].children().unwrap()[0]).clone();
    let effect = |id: &str, params: Value| Effect { id: id.into(), params, visible: true };
    let cases = [
        ("no effect", vec![]),
        ("a shadow", vec![effect("stylize.dropShadow", json!({"mode": "normal", "opacity": 100, "x": 4, "y": 4, "blur": 0}))]),
        ("a blur", vec![effect("blur.gaussian", json!({"radius": 1}))]),
        ("Rasterize", vec![effect("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "background": "transparent"}))]),
        ("a color adjustment", vec![effect("adjust.brightnessContrast", json!({"brightness": 50}))]),
    ];
    for what in ["a blend", "a repeat"] {
        for (own, effects) in &cases {
            let mut d = typed.clone();
            let mut at = |x: f64| {
                let mut n = letter.clone();
                n.id = d.alloc_id();
                n.transform(craft_geom::Affine::translate((x, 0.0)), false);
                std::sync::Arc::new(n)
            };
            let kind = if what == "a blend" {
                let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
                NodeKind::Blend { children: vec![at(0.0), at(160.0)], spec }
            } else {
                NodeKind::Repeat(RepeatSpec::grid(vec![at(0.0)], 40.0, 40.0))
            };
            let mut live = Node::new(letter.id, kind);
            live.appearance.effects.clone_from(effects);
            live.edit_attrs(|a| a.url = "https://example.com/".into());
            d.children_mut(Some(layer)).unwrap()[0] = std::sync::Arc::new(live);

            let canvas = covered(&d);
            let shown = canvas.iter().filter(|c| **c).count();
            assert!(shown > 1000, "{what}, {own}: {shown} pixels drawn");
            for (format, flat) in [("PDF", crate::flatten_raster_effects(&d)), ("SVG", crate::cmd::rasterfx::flatten_pixel_effects(&d))] {
                let flat = flat.unwrap_or_else(|| panic!("{what}, {own}, {format}: images are made"));
                let (mut images, mut type_objects) = (0, 0);
                flat.layers[0].walk(&mut |n| {
                    images += usize::from(matches!(n.kind, NodeKind::Image(_)));
                    type_objects += usize::from(matches!(n.kind, NodeKind::Text(_)));
                });
                assert!(images > 0 && type_objects == 0, "{what}, {own}, {format}: {images} images, {type_objects} type objects");
                let object = &flat.layers[0].children().unwrap()[0];
                assert_eq!(object.extras().attrs.as_ref().map(|a| a.url.as_str()), Some("https://example.com/"), "{what}, {own}, {format}");
                if own == &"no effect" && what == "a repeat" {
                    assert_eq!(object.knockout, vectorcraft_doc::Knockout::Off, "{format}: one element of a knockout group");
                }
                let exported = covered(&flat);
                assert_eq!(exported.len(), canvas.len());
                let off = exported.iter().zip(&canvas).filter(|(a, b)| a != b).count();
                assert!(off * 10 < shown, "{what}, {own}, {format}: {off} of {shown} pixels differ");
            }
        }
    }
}

/// Invert Colors on a group, a blend, a repeat or a symbol instance turns the letters in it white and leaves
/// the white that their Rasterize effects put behind them, on the canvas and in PDF and SVG export.
#[test]
fn a_color_adjustment_leaves_the_white_behind_the_turned_images_in_exports() {
    use std::sync::Arc;
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Effect, Node, RepeatSpec, Symbol};

    // The opaque pixels, and the dark ones of them.
    let counts = |d: &Document| -> [usize; 2] {
        let area = craft_geom::Rect::new(0.0, 0.0, 300.0, 300.0);
        let drawn = vectorcraft_render::Renderer::new().render_region(d, area, 1.0, false);
        let opaque: Vec<u8> = drawn.pixels.as_chunks::<4>().0.iter().filter(|p| p[3] == 255).map(|p| p[0]).collect();
        [opaque.len(), opaque.iter().filter(|r| **r < 128).count()]
    };
    let typed = turned_letter();
    assert!(counts(&typed)[1] > 0, "the letter is black without the adjustment");
    let layer = typed.layers[0].id;
    for what in ["a group", "a blend", "a repeat", "an instance"] {
        let mut d = typed.clone();
        let letter = d.children_mut(Some(layer)).unwrap().remove(0);
        let kind = match what {
            "a group" => NodeKind::Group { children: vec![letter], clip: false },
            "a blend" => {
                let mut other = d.reid(&letter);
                other.transform(craft_geom::Affine::translate((160.0, 0.0)), false);
                let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
                NodeKind::Blend { children: vec![letter, Arc::new(other)], spec }
            }
            "a repeat" => NodeKind::Repeat(RepeatSpec::grid(vec![letter], 40.0, 40.0)),
            _ => {
                d.symbols.push(Symbol { dynamic: false, name: "Letter".into(), art: letter });
                NodeKind::SymbolInstance { symbol: "Letter".into(), xf: craft_geom::Affine::IDENTITY }
            }
        };
        let mut n = Node::new(d.alloc_id(), kind);
        n.appearance.effects = vec![Effect { id: "addon.color.invert".into(), params: json!({}), visible: true }];
        d.insert(Some(layer), 0, n).unwrap();

        let pdf = crate::flatten_raster_effects(&d).unwrap();
        let svg = crate::cmd::rasterfx::flatten_pixel_effects(&d).unwrap();
        for (output, shown) in [("the canvas", &d), ("PDF", &pdf), ("SVG", &svg)] {
            let [opaque, dark] = counts(shown);
            assert!(opaque > 300, "{what}, {output}: {opaque} opaque pixels");
            assert_eq!(dark, 0, "{what}, {output}: the letter and the white behind it are white");
        }
    }
}

/// Checks that the first object of `flat`, flattened from a repeat with `copies` copies, holds an object for
/// each copy and has no Rasterize effect left. Returns whether `flat` has images.
fn draws_copies_as_images(flat: &Document, copies: usize) -> bool {
    let object = &flat.layers[0].children().unwrap()[0];
    let drawn = object.children().unwrap().iter().filter(|copy| copy.geometric_bounds().is_some()).count();
    assert_eq!(drawn, copies, "copies that draw");
    let mut effects = 0;
    object.walk(&mut |n| effects += n.appearance.effects.iter().filter(|e| e.id == "rasterize").count());
    assert_eq!(effects, 0, "Rasterize effects left");
    !flat.images.is_empty()
}

/// A grid repeat of `source` with `rows` rows and `cols` columns, all copies in one place, in PDF export:
/// whether its copies become images.
fn repeats_images_in_pdf(mut d: Document, source: std::sync::Arc<vectorcraft_doc::Node>, (rows, cols): (u32, u32)) -> bool {
    use vectorcraft_doc::{Node, RepeatKind, RepeatSpec};

    let mut repeat = RepeatSpec::grid(vec![source], 0.0, 0.0);
    let RepeatKind::Grid { rows: r, cols: c, .. } = &mut repeat.kind else { panic!("a grid repeat") };
    (*r, *c) = (rows, cols);
    let copies = usize::try_from(rows * cols).unwrap();
    assert_eq!(repeat.instances(Some(&d)), copies);
    let live = Node::new(d.alloc_id(), NodeKind::Repeat(repeat));
    d.insert(Some(d.layers[0].id), 0, live).unwrap();

    draws_copies_as_images(&crate::flatten_raster_effects(&d).unwrap(), copies)
}

/// A repeat whose images would pass the image count limit has no image in PDF export: 1,400 places of a
/// square in one spot ink, which count three images each. Without Preserve Spot Colors each place has one
/// image, and the images are made.
#[test]
fn a_repeat_past_the_staged_image_limit_has_no_images_in_pdf() {
    let (mut s, square) = inked("rgb", 100);
    let raster = json!({"useDocumentResolution": false, "resolution": 72});
    for (effect, params) in [("rasterize", raster), ("distort.transform", json!({"moveH": 1}))] {
        s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [square.0]})).unwrap();
    }
    for preserve in [true, false] {
        s.execute(C, &json!({"preserveSpotColors": preserve})).unwrap();
        let mut d = (*s.doc().unwrap().doc).clone();
        let layer = d.layers[0].id;
        let mut source = d.children_mut(Some(layer)).unwrap().remove(0);
        std::sync::Arc::make_mut(&mut source).transform(craft_geom::Affine::scale(0.1), false);
        assert_eq!(repeats_images_in_pdf(d, source, (35, 40)), !preserve, "Preserve Spot Colors: {preserve}");
    }
}

/// A repeat at 0% opacity takes none of the images that an export can make for live objects from a visible
/// repeat above it: 800 places of a square in one spot ink each, which count three images each.
#[test]
fn a_clear_repeat_leaves_the_staged_images_to_a_visible_one() {
    use vectorcraft_doc::{Node, NodeKind, RepeatKind, RepeatSpec};

    let (mut s, square) = inked("rgb", 100);
    let raster = json!({"useDocumentResolution": false, "resolution": 72});
    for (effect, params) in [("rasterize", raster), ("distort.transform", json!({"moveH": 1}))] {
        s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [square.0]})).unwrap();
    }
    s.execute(C, &json!({"preserveSpotColors": true})).unwrap();
    for (opacity, has_images) in [(0.0, true), (0.5, false)] {
        let mut d = (*s.doc().unwrap().doc).clone();
        let layer = d.layers[0].id;
        let mut source = d.children_mut(Some(layer)).unwrap().remove(0);
        std::sync::Arc::make_mut(&mut source).transform(craft_geom::Affine::scale(0.1), false);
        for (at, opacity) in [(0, opacity), (1, 1.0)] {
            let mut repeat = RepeatSpec::grid(vec![source.clone()], 0.0, 0.0);
            let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("a grid repeat") };
            (*rows, *cols) = (20, 40);
            let live = Node { opacity, ..Node::new(d.alloc_id(), NodeKind::Repeat(repeat)) };
            d.insert(Some(layer), at, live).unwrap();
        }
        let flat = crate::flatten_raster_effects(&d).unwrap();
        let mut images = 0;
        flat.layers[0].children().unwrap()[1].walk(&mut |n| images += usize::from(matches!(n.kind, NodeKind::Image { .. })));
        assert_eq!(images > 0, has_images, "{images} images of the visible repeat over one at {opacity}");
    }
}

/// A repeat that would expand to more than 8,009 objects has no image in PDF export, although it would
/// make only 200 images: 200 copies of a letter with 43 squares. Without the squares the images are made.
#[test]
fn a_repeat_past_the_staged_object_limit_has_no_images_in_pdf() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Node};

    for squares in [43, 0] {
        let mut d = turned_letter();
        let layer = d.layers[0].id;
        let mut members = vec![d.children_mut(Some(layer)).unwrap().remove(0)];
        for _ in 0..squares {
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(20.0, 20.0, 30.0, 30.0));
            members.push(Arc::new(Node::path(d.alloc_id(), path, Appearance::default_art())));
        }
        let source = Arc::new(Node::group(d.alloc_id(), members));
        assert_eq!(repeats_images_in_pdf(d, source, (10, 20)), squares == 0, "{squares} squares");
    }
}

/// Build a blend from the document's turned letter and an offset copy, with translucent steps that overlap.
fn blend_of_turned_letters(d: &mut Document) -> vectorcraft_doc::Node {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Node};

    let layer = d.layers[0].id;
    let mut left = d.children_mut(Some(layer)).unwrap().remove(0);
    std::sync::Arc::make_mut(&mut left).opacity = 0.5;
    let mut right = d.reid(&left);
    right.transform(craft_geom::Affine::translate((10.0, 0.0)), false);
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let kind = NodeKind::Blend { children: vec![left, std::sync::Arc::new(right)], spec };
    Node::new(d.alloc_id(), kind)
}

/// PDF export of a blend or a group of type with Rasterize and then Transform, with Extrude & Bevel on the
/// blend or group, writes the solids of the turned letters: the faces of the same object without Rasterize.
#[test]
fn an_extruded_blend_or_group_of_rasterized_type_exports_its_solids() {
    use vectorcraft_doc::{Effect, Node};

    let faces = |d: &Document| {
        let (mut faces, mut images) = (vec![], 0);
        d.layers[0].walk(&mut |n| {
            if matches!(n.kind, NodeKind::Path { .. }) {
                faces.push(n.geometric_bounds());
            }
            images += usize::from(matches!(n.kind, NodeKind::Image(_)));
        });
        (faces, images)
    };
    for blended in [true, false] {
        let mut d = turned_letter();
        let mut object = blend_of_turned_letters(&mut d);
        if !blended {
            let letters = std::mem::take(object.children_mut().unwrap());
            object = Node::group(d.alloc_id(), letters);
        }
        let extrude = json!({"depth": 10, "rotationX": 20, "rotationY": 30, "rotationZ": 0});
        object.appearance.effects.push(Effect { id: "threeD.extrude".into(), params: extrude, visible: true });
        let mut plain = d.clone();
        let mut turned = object.clone();
        for letter in turned.children_mut().unwrap() {
            std::sync::Arc::make_mut(letter).appearance.effects.retain(|e| e.id != "rasterize");
        }
        plain.insert(Some(plain.layers[0].id), 0, turned).unwrap();
        d.insert(Some(d.layers[0].id), 0, object).unwrap();

        let (want, _) = faces(&vectorcraft_render::effects::bake_document(&plain).unwrap());
        assert!(want.len() > 10, "blend: {blended}, {} faces", want.len());
        assert_eq!(faces(&crate::flatten_raster_effects(&d).unwrap()), (want, 0), "blend: {blended}");
    }
}

/// Staging a blend preserves the path and image in each step when a Pathfinder effect is on the blend.
#[test]
fn a_pathfinder_effect_on_a_blend_does_not_apply_to_its_staged_group() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect, Node};

    let mut d = turned_letter();
    let mut blend = blend_of_turned_letters(&mut d);
    for (i, key) in blend.children_mut().unwrap().iter_mut().enumerate() {
        let x = i as f64 * 10.0;
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 50.0, x + 20.0, 70.0));
        let square = Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        *key = std::sync::Arc::new(Node::group(d.alloc_id(), vec![key.clone(), std::sync::Arc::new(square)]));
    }
    blend.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: json!({}), visible: true });
    d.insert(Some(d.layers[0].id), 0, blend).unwrap();

    let flat = crate::flatten_raster_effects(&d).unwrap();
    let group = &flat.layers[0].children().unwrap()[0];
    assert!(matches!(group.kind, NodeKind::Group { .. }));
    assert_eq!(group.appearance.effects.iter().filter(|e| e.visible && e.id == "pathfinder.add").count(), 0);
    let (mut paths, mut images) = (0, 0);
    group.walk(&mut |n| {
        paths += usize::from(matches!(n.kind, NodeKind::Path { .. }));
        images += usize::from(matches!(n.kind, NodeKind::Image(_)));
    });
    assert_eq!((paths, images), (3, 3));
}

/// PDF export places the blend's shadow behind one group that composites the knockout steps.
#[test]
fn a_blend_shadow_is_behind_the_knockout_steps_in_pdf() {
    use vectorcraft_doc::{Effect, Knockout};

    let mut d = turned_letter();
    let mut blend = blend_of_turned_letters(&mut d);
    blend.knockout = Knockout::On;
    blend.opacity = 0.75;
    blend.edit_attrs(|a| a.url = "https://example.com/".into());
    blend.appearance.effects.push(Effect {
        id: "stylize.dropShadow".into(),
        params: json!({"mode": "normal", "opacity": 100, "x": 4, "y": 4, "blur": 0}),
        visible: true,
    });
    let blend_id = blend.id;
    d.insert(Some(d.layers[0].id), 0, blend).unwrap();

    let flat = crate::flatten_raster_effects(&d).unwrap();
    let outer = &flat.layers[0].children().unwrap()[0];
    assert_eq!(outer.id, blend_id);
    assert_eq!(outer.knockout, Knockout::Off);
    assert_eq!(outer.opacity, 0.75);
    assert_eq!(outer.extras().attrs.as_ref().map(|a| a.url.as_str()), Some("https://example.com/"));
    let [shadow, steps] = outer.children().unwrap().as_slice() else { panic!("the shadow and steps are siblings") };
    assert!(matches!(shadow.kind, NodeKind::Image(_)));
    assert_eq!(steps.knockout, Knockout::On);
    assert_ne!(steps.id, blend_id);
    assert_eq!(steps.opacity, 1.0);
    assert!(steps.extras().attrs.is_none());
    assert!(steps.appearance.effects.is_empty());
    assert!(steps.children().unwrap().iter().all(|n| matches!(n.kind, NodeKind::Image(_))));
    assert_eq!(steps.children().unwrap().len(), 3);
}

/// A staged neutral blend stays one element and resolves its steps' knockout from the enclosing group.
#[test]
fn a_neutral_blend_stays_one_knockout_element_when_staged() {
    use vectorcraft_doc::{Knockout, Node};

    for (enclosing, expected) in [(Knockout::On, Knockout::On), (Knockout::Neutral, Knockout::Off)] {
        let mut d = turned_letter();
        let blend = blend_of_turned_letters(&mut d);
        assert_eq!(blend.knockout, Knockout::Neutral);
        let blend_id = blend.id;
        let mut group = Node::group(d.alloc_id(), vec![std::sync::Arc::new(blend)]);
        group.knockout = enclosing;
        d.insert(Some(d.layers[0].id), 0, group).unwrap();

        let flat = crate::flatten_raster_effects(&d).unwrap();
        let children = flat.layers[0].children().unwrap()[0].children().unwrap();
        let elements = Node::knockout_elements(children);
        let [blend] = elements.as_slice() else { panic!("the blend stays one element") };
        assert_eq!(blend.id, blend_id);
        assert!(matches!(blend.kind, NodeKind::Group { .. }));
        assert_eq!(blend.knockout, expected);
    }
}

/// A staged blend in a symbol definition keeps its neutral knockout setting for the instance to resolve.
#[test]
fn a_neutral_blend_in_a_symbol_definition_stays_neutral_when_staged() {
    use vectorcraft_doc::{Knockout, Symbol};

    let mut d = turned_letter();
    let blend = blend_of_turned_letters(&mut d);
    d.symbols.push(Symbol { dynamic: false, name: "Turned letters".into(), art: std::sync::Arc::new(blend) });

    let flat = crate::flatten_raster_effects(&d).unwrap();
    let blend = &flat.symbols[0].art;
    assert!(matches!(blend.kind, NodeKind::Group { .. }));
    assert_eq!(blend.knockout, Knockout::Neutral);
}

/// Two staged images of one object composite as one element inside a knockout group.
#[test]
fn a_staged_transform_copy_stays_in_its_knockout_element() {
    use std::sync::Arc;
    use vectorcraft_doc::{Knockout, Node};

    let mut d = turned_letter();
    let layer = d.layers[0].id;
    let mut letter = d.children_mut(Some(layer)).unwrap().remove(0);
    let letter_id = letter.id;
    Arc::make_mut(&mut letter).appearance.effects[1].params = json!({"moveH": 10, "copies": 1});
    let mut group = Node::group(d.alloc_id(), vec![letter]);
    group.knockout = Knockout::On;
    d.insert(Some(layer), 0, group).unwrap();

    let flat = crate::flatten_raster_effects(&d).unwrap();
    let children = flat.layers[0].children().unwrap()[0].children().unwrap();
    let elements = Node::knockout_elements(children);
    let [letter] = elements.as_slice() else { panic!("the letter stays one element") };
    assert_eq!(letter.id, letter_id);
    assert_eq!(letter.knockout, Knockout::Off);
    let placements = letter.children().unwrap();
    assert_eq!(placements.len(), 2);
    assert!(placements.iter().all(|n| matches!(n.kind, NodeKind::Image(_))));
}

/// A repeat of a clip group whose clipping path, type or an ellipse, has Rasterize and then Transform still
/// clips by outlines in PDF export: the art gets images, and no image takes the place of a clipping path.
#[test]
fn a_repeated_clip_group_keeps_its_rasterized_clipping_path() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Node, RepeatSpec};

    for by_type in [true, false] {
        let mut d = turned_letter();
        let layer = d.layers[0].id;
        let letter = d.children_mut(Some(layer)).unwrap().remove(0);
        let ellipse = craft_geom::shapes::ellipse(craft_geom::Rect::new(20.0, 40.0, 120.0, 120.0));
        let mut ellipse = Node::path(d.alloc_id(), ellipse, Appearance::default_art());
        ellipse.appearance.effects.clone_from(&letter.appearance.effects);
        let children = if by_type { vec![letter, Arc::new(ellipse)] } else { vec![Arc::new(ellipse), letter] };
        let group = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
        let repeat = RepeatSpec::grid(vec![Arc::new(group)], 20.0, 20.0);
        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(repeat));
        d.insert(Some(layer), 0, repeat).unwrap();

        let flat = crate::flatten_raster_effects(&d).unwrap();
        assert!(matches!(flat.layers[0].children().unwrap()[0].kind, NodeKind::Group { .. }), "clipped by type: {by_type}");
        assert!(!flat.images.is_empty(), "clipped by type: {by_type}");
        let mut clips = 0;
        flat.layers[0].walk(&mut |n| {
            let Some(clip) = n.children().filter(|_| n.clips()).and_then(|ch| ch.first()) else { return };
            clips += 1;
            clip.walk(&mut |c| assert!(!matches!(c.kind, NodeKind::Image(_)), "clipped by type: {by_type}"));
        });
        assert!(clips > 0, "clipped by type: {by_type}");
    }
}

/// Five grid cells that each place one image 1,001 times exceed the placement budget and have no image. Each
/// export and print job that writes them warns once.
#[test]
fn a_repeat_past_the_staged_placement_budget_has_no_images_in_pdf() {
    use std::sync::Arc;
    use vectorcraft_doc::{Node, RepeatKind, RepeatSpec};

    let mut d = turned_letter();
    let layer = d.layers[0].id;
    let mut letter = d.children_mut(Some(layer)).unwrap().remove(0);
    Arc::make_mut(&mut letter).appearance.effects[1].params = json!({"moveH": 1, "copies": 1000});
    assert_eq!(vectorcraft_render::rasterize_stage(&d, &letter).unwrap().1.len(), 1001);
    let mut repeat = RepeatSpec::grid(vec![letter], 0.0, 0.0);
    let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("a grid repeat") };
    (*rows, *cols) = (1, 5);
    assert_eq!(repeat.instances(Some(&d)), 5);
    let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(repeat));
    d.insert(Some(layer), 0, repeat).unwrap();

    let flat = crate::flatten_raster_effects(&d).unwrap();
    assert!(!draws_copies_as_images(&flat, 5));

    let mut s = session();
    s.doc_mut().unwrap().doc = Arc::new(d);
    for (command, params) in [
        ("document.exportPdf", json!({})),
        ("document.export", json!({"format": "svg"})),
        ("document.export", json!({"format": "emf"})),
        ("document.export", json!({"format": "wmf"})),
        ("file.print", json!({"format": "pdf"})),
        ("file.print", json!({"format": "postscript"})),
    ] {
        let exported = s.execute(command, &params).unwrap();
        let warnings: Vec<&str> =
            exported["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| w.contains("turned images")).collect();
        let [warning] = warnings.as_slice() else { panic!("{command} {params}: {warnings:?}") };
        assert!(warning.starts_with("One object holds"), "{command} {params}: {warning}");
    }
}

/// A repeat has no image when its high-resolution inner stages exceed the pixel budget, even though its final images would be small.
#[test]
fn a_repeat_past_the_nested_stage_pixel_budget_has_no_images_in_pdf() {
    use vectorcraft_doc::{Effect, Node, RepeatKind, RepeatSpec};

    let mut s = session();
    red_rectangle(&mut s);
    let mut d = (*s.doc().unwrap().doc).clone();
    let layer = d.layers[0].id;
    let mut source = d.children_mut(Some(layer)).unwrap().remove(0);
    let effect = |id: &str, params: Value| Effect { id: id.into(), params, visible: true };
    std::sync::Arc::make_mut(&mut source).appearance.effects = [2400, 36]
        .into_iter()
        .flat_map(|ppi| {
            [
                effect("rasterize", json!({"useDocumentResolution": false, "resolution": ppi, "background": "white"})),
                effect("distort.transform", json!({"moveH": 1})),
            ]
        })
        .collect();
    let mut repeat = RepeatSpec::grid(vec![source], 0.0, 0.0);
    let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("a grid repeat") };
    (*rows, *cols) = (10, 10);
    let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(repeat));
    d.insert(Some(layer), 0, repeat).unwrap();

    let flat = crate::flatten_raster_effects(&d).unwrap();
    assert!(!draws_copies_as_images(&flat, 100));
}

/// A repeat of type with Rasterize and then Transform that clips a group still clips by the outlines of
/// its type in PDF export: no image takes the place of the clipping path.
#[test]
fn a_clipping_repeat_of_rasterized_type_keeps_its_outlines_in_pdf() {
    use vectorcraft_doc::{Effect, Node, RepeatSpec};

    let mut d = turned_letter();
    let layer = d.layers[0].id;
    let letter = d.children_mut(Some(layer)).unwrap().remove(0);
    let clip = Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![letter], 40.0, 40.0)));
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 300.0, 300.0));
    let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
    let look = vectorcraft_doc::Appearance::basic(black, vectorcraft_color::Paint::None, 0.0);
    let mut square = Node::path(d.alloc_id(), path, look);
    square.appearance.effects = vec![Effect { id: "blur.gaussian".into(), params: json!({"radius": 1}), visible: true }];
    let members = vec![std::sync::Arc::new(clip), std::sync::Arc::new(square)];
    let group = Node::new(d.alloc_id(), NodeKind::Group { children: members, clip: true });
    d.insert(Some(layer), 0, group).unwrap();

    let flat = crate::flatten_raster_effects(&d).unwrap();
    let mut clips = 0;
    flat.layers[0].walk(&mut |n| {
        let Some(clip) = n.children().filter(|_| n.clips()).and_then(|ch| ch.first()) else { return };
        clips += 1;
        clip.walk(&mut |c| assert!(!matches!(c.kind, NodeKind::Image(_)), "the clipping path holds no image"));
    });
    assert!(clips > 0, "the group still clips");
}

/// SVG export of a symbol instance with a Drop Shadow writes the image of type with Rasterize and then
/// Transform in the symbol where it is without the symbol.
#[test]
fn a_shadowed_instances_type_exports_its_turned_image_in_svg() {
    let typed = turned_letter();
    let mut d = typed.clone();
    let layer = d.layers[0].id;
    let art = d.children_mut(Some(layer)).unwrap().remove(0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Letter".into(), art });
    let kind = NodeKind::SymbolInstance { symbol: "Letter".into(), xf: craft_geom::Affine::IDENTITY };
    let mut instance = vectorcraft_doc::Node::new(d.alloc_id(), kind);
    instance.appearance.effects = vec![vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true }];
    d.insert(Some(layer), 0, instance).unwrap();

    let plain = crate::cmd::rasterfx::flatten_pixel_effects(&typed).unwrap();
    let flat = crate::cmd::rasterfx::flatten_pixel_effects(&d).unwrap();
    let (w, h, want, png, _) = rasterized(&plain, &plain.layers[0].children().unwrap()[0]);
    let symbol = flat.symbols.iter().find(|s| s.name == "Letter").unwrap();
    let (w2, h2, xf, png2, _) = rasterized(&flat, &symbol.art);
    assert_eq!((w2, h2), (w, h));
    assert!(png2 == png, "the same pixels");
    assert!(want.as_coeffs()[1].abs() > 0.1, "turned: {want:?}");
    let far = xf.as_coeffs().iter().zip(want.as_coeffs()).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
    assert!(far < 1e-6, "{xf:?} {want:?}");
}

/// A list of nine Rasterize effects, each followed by a Transform effect, which nests eight placed
/// images in the last one, and a longer list export as the image that the last one places.
#[test]
fn a_long_list_of_placed_images_exports_one_image() {
    let mut s = session();
    let r = red_rectangle(&mut s);
    let effect = |id: &str, params: Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let raster = || effect("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "background": "white"}));
    for n in [9, 39] {
        let mut d = (*s.doc().unwrap().doc).clone();
        let pairs = std::iter::repeat_with(|| [raster(), effect("distort.transform", json!({"moveH": 1}))]).take(n).flatten();
        d.node_mut(r).unwrap().appearance.effects = pairs.collect();
        let flat = crate::flatten_raster_effects(&d).unwrap();
        let (w, h, xf, ..) = rasterized(&flat, &flat.layers[0].children().unwrap()[0]);
        let b = xf.transform_rect_bbox(craft_geom::Rect::new(0.0, 0.0, f64::from(w), f64::from(h)));
        // The rectangle and its stroke, over 50..91 by 49.75..80.75 pt, moved by `n` pt.
        let x = 50.0 + n as f64;
        assert!((b.x0 - x).abs() < 1.5 && (b.y0 - 49.75).abs() < 1.5 && (b.x1 - x - 41.0).abs() < 1.5, "{n}: {b:?}");
    }
}

/// A Rasterize effect after the Transform effect that places the image of an earlier one exports as
/// the image Object › Rasterize makes of the object without it: at its own resolution, not at the
/// finer one of the earlier effect. A Transform effect after it moves that image.
#[test]
fn a_rasterize_after_a_placed_image_exports_at_its_own_resolution() {
    let raster = |ppi: u32| json!({"useDocumentResolution": false, "resolution": ppi, "background": "white"});
    let object = |effects: &[(&str, Value)]| {
        let mut s = session();
        let r = red_rectangle(&mut s);
        for (effect, params) in effects {
            s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [r.0]})).unwrap();
        }
        s
    };
    let placed = [("rasterize", raster(150)), ("distort.transform", json!({"rotate": 30}))];
    let mut s = object(&placed);
    s.execute("object.rasterize", &json!({"ppi": 36, "background": "white"})).unwrap();
    let d = &s.doc().unwrap().doc;
    let (w, h, xf, png, _) = rasterized(d, &d.layers[0].children().unwrap()[0]);

    for moved in [0.0, 20.0] {
        let mut list = placed.to_vec();
        list.push(("rasterize", raster(36)));
        if moved > 0.0 {
            list.push(("distort.transform", json!({"moveH": moved})));
        }
        let flat = crate::flatten_raster_effects(&object(&list).doc().unwrap().doc).unwrap();
        let (w2, h2, xf2, png2, _) = rasterized(&flat, &flat.layers[0].children().unwrap()[0]);
        assert_eq!((w2, h2), (w, h), "moved by {moved}");
        assert!(png2 == png, "the same pixels, moved by {moved}");
        let want = craft_geom::Affine::translate((moved, 0.0)) * xf;
        let near = xf2.as_coeffs().iter().zip(want.as_coeffs()).all(|(a, b)| (a - b).abs() < 1e-6);
        assert!(near, "{xf2:?} {want:?}");
    }
}

/// Expand Appearance and an export with raster effects as images turn the image that Rasterize makes of a
/// group when a Transform effect is listed after it, as they turn that of the one object in the group.
#[test]
fn a_transform_after_rasterize_turns_the_image_of_a_group_in_files_and_expand() {
    let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "white", "addAround": 2});
    let object = |grouped: bool| {
        let mut s = session();
        let mut r = red_rectangle(&mut s);
        if grouped {
            r = id(&s.execute("object.group", &json!({})).unwrap());
        }
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": raster, "ids": [r.0]})).unwrap();
        s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"rotate": 30}, "ids": [r.0]})).unwrap();
        (s, r)
    };
    let image = |d: &Document| {
        let (w, h, xf, ..) = rasterized(d, &d.layers[0].children().unwrap()[0]);
        (w, h, xf)
    };
    let exported = |grouped: bool| image(&crate::flatten_raster_effects(&object(grouped).0.doc().unwrap().doc).unwrap());
    let expanded = |grouped: bool| {
        let (mut s, r) = object(grouped);
        s.execute("effect.expandAppearance", &json!({"ids": [r.0]})).unwrap();
        image(&s.doc().unwrap().doc)
    };
    for (what, group, alone) in [("a file", exported(true), exported(false)), ("Expand Appearance", expanded(true), expanded(false))] {
        assert_eq!((group.0, group.1), (alone.0, alone.1), "{what}");
        let near = group.2.as_coeffs().iter().zip(alone.2.as_coeffs()).filter(|(a, b)| (*a - *b).abs() < 1e-6).count();
        assert_eq!(near, 6, "{what}: {:?} {:?}", group.2, alone.2);
        assert!(group.2.as_coeffs()[1].abs() > 0.1, "{what}: the image is turned, {:?}", group.2);
    }
}

/// A Transform effect turns the image that Rasterize makes of a symbol instance whose fill or stroke has a
/// Rasterize effect too. Break Link to Symbol leaves out the effect of the fill or stroke, and the image of
/// the group that it makes is turned the same way.
#[test]
fn breaking_the_link_of_an_instance_with_a_rasterized_fill_or_stroke_keeps_its_image_turned() {
    use vectorcraft_doc::{AppearanceItem, Effect, StrokeLayer};
    let effect = |id: &str, params: Value| Effect { id: id.into(), params, visible: true };
    let raster = |background: &str| effect("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "background": background}));
    let turned = |d: &Document| {
        let flat = crate::flatten_raster_effects(d).unwrap();
        let (_, _, xf, ..) = rasterized(&flat, &flat.layers[0].children().unwrap()[0]);
        xf.as_coeffs()
    };
    for stroke in [false, true] {
        let (mut s, n) = red_with_fill_effects("instance", &[raster("transparent")]);
        s.edit("Effects", |d, _| {
            let appearance = &mut d.node_mut(n).unwrap().appearance;
            if stroke {
                let mut layer = StrokeLayer::new(vectorcraft_color::Paint::None, 1.0);
                layer.effects = std::mem::take(appearance.items[0].effects_mut());
                appearance.items = vec![AppearanceItem::Stroke(layer)];
            }
            appearance.effects = vec![raster("white"), effect("distort.transform", json!({"rotate": 30}))];
            Ok(())
        })
        .unwrap();
        let instance = turned(&s.doc().unwrap().doc);
        s.execute("symbol.breakLink", &json!({"ids": [n.0]})).unwrap();
        let group = turned(&s.doc().unwrap().doc);
        assert!(instance[1].abs() > 0.1, "stroke {stroke}: the image of the instance is turned, {instance:?}");
        let near = instance.iter().zip(&group).take(4).filter(|(a, b)| (*a - *b).abs() < 1e-6).count();
        assert_eq!(near, 4, "stroke {stroke}: {instance:?} {group:?}");
    }
}

/// Object › Rasterize and Expand Appearance make the image the canvas draws: for an object with a
/// Drop Shadow after the Transform effect that places its Rasterize image, the image they make of a
/// group with that Drop Shadow around the object without it.
#[test]
fn an_object_with_a_shadow_around_its_placed_image_rasterizes_as_a_group_with_the_shadow() {
    let raster = json!({"useDocumentResolution": false, "resolution": 72, "background": "white", "addAround": 2});
    let shadow = json!({"x": 6, "y": 4, "blur": 0});
    let made = |grouped: bool, command: &str, params: Value| {
        let mut s = session();
        let mut r = red_rectangle(&mut s);
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": raster, "ids": [r.0]})).unwrap();
        s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"rotate": 30, "copies": 1}, "ids": [r.0]})).unwrap();
        if grouped {
            r = id(&s.execute("object.group", &json!({})).unwrap());
        }
        s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "params": shadow, "ids": [r.0]})).unwrap();
        s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
        s.execute(command, &params).unwrap();
        (*s.doc().unwrap().doc).clone()
    };
    let raster = |grouped: bool| {
        let d = made(grouped, "object.rasterize", json!({"ppi": 72, "background": "transparent"}));
        rasterized(&d, &d.layers[0].children().unwrap()[0])
    };
    let (listed, want) = (raster(false), raster(true));
    assert_eq!((listed.0, listed.1, listed.2), (want.0, want.1, want.2));
    assert!(listed.3 == want.3, "the same pixels");
    // Expand Appearance makes one image of it, over the same area of the page. The image over 48..93
    // by 47.75..82.75 pt and its turned copy do not reach (97, 84.5): the shadow, 6 pt right of them
    // and 4 pt below, does.
    let d = made(false, "effect.expandAppearance", json!({}));
    let expanded = &d.layers[0].children().unwrap()[0];
    let (w, h, xf, ..) = rasterized(&d, expanded);
    let at = xf.inverse() * craft_geom::Point::new(97.0, 84.5);
    assert!((0.0..f64::from(w)).contains(&at.x) && (0.0..f64::from(h)).contains(&at.y), "{at:?} in {w} by {h}");
    let mut alpha = None;
    expanded.walk(&mut |n| {
        if let NodeKind::Image(im) = &n.kind {
            alpha = Some(d.images[&im.key].rgba().unwrap().2[(at.y as usize * w as usize + at.x as usize) * 4 + 3]);
        }
    });
    assert!(alpha.is_some_and(|a| a > 100), "the shadow: {alpha:?}");
    let (b, area) =
        (expanded.geometric_bounds().unwrap(), want.2.transform_rect_bbox(craft_geom::Rect::new(0.0, 0.0, f64::from(want.0), f64::from(want.1))));
    let center = |r: craft_geom::Rect| (r.center().x, r.center().y);
    assert!((center(b).0 - center(area).0).abs() < 7.0 && (center(b).1 - center(area).1).abs() < 7.0, "{b:?} {area:?}");
}

#[test]
fn the_clipping_mask_follows_the_art_its_geometry_effects_draw() {
    let clip = |s: &Session, n: NodeId| match &s.doc().unwrap().doc.node(n).unwrap().kind {
        NodeKind::Group { children, clip: true } => children[0].geometric_bounds(),
        _ => None,
    };
    let moved = |s: &mut Session, n: NodeId| {
        s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": 100}, "ids": [n.0]})).unwrap();
    };
    // Expand Appearance clips the image to the rectangle drawn 100 pt to the right, from 150.5 to
    // 190.5 pt.
    let mut s = session();
    let r = red_rectangle(&mut s);
    moved(&mut s, r);
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": {"clippingMask": true}, "ids": [r.0]})).unwrap();
    s.execute("effect.expandAppearance", &json!({"ids": [r.0]})).unwrap();
    let b = clip(&s, r).expect("a clip group");
    assert!((b.x0 - 150.5).abs() < 1e-6 && (b.x1 - 190.5).abs() < 1e-6, "{b:?}");
    // Object › Rasterize clips its image there too.
    let mut s = session();
    let r = red_rectangle(&mut s);
    moved(&mut s, r);
    let made = id(&s.execute("object.rasterize", &json!({"clippingMask": true})).unwrap());
    let b = clip(&s, made).expect("a clip group");
    assert!((b.x0 - 150.5).abs() < 1e-6 && (b.x1 - 190.5).abs() < 1e-6, "{b:?}");
    // Type's image is clipped to its glyphs, 100 pt right of where they are without the effect.
    let glyphs = |effect: bool| {
        let mut s = session();
        let t = id(&s.execute("text.create", &json!({"x": 50, "y": 100, "text": "H", "size": 40})).unwrap());
        if effect {
            moved(&mut s, t);
        }
        s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
        let made = id(&s.execute("object.rasterize", &json!({"clippingMask": true})).unwrap());
        clip(&s, made).expect("a clip group")
    };
    let (plain, shifted) = (glyphs(false), glyphs(true));
    assert!((shifted.x0 - plain.x0 - 100.0).abs() < 1e-6 && (shifted.x1 - plain.x1 - 100.0).abs() < 1e-6, "{plain:?} {shifted:?}");
}

#[test]
fn object_rasterize_takes_in_everything_an_effect_stack_paints() {
    let mut s = session();
    let r = red_rectangle(&mut s);
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"radius": 4}, "ids": [r.0]})).unwrap();
    let live = json!({"useDocumentResolution": false, "resolution": 72, "background": "white", "addAround": 10});
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": live, "ids": [r.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
    let made = id(&s.execute("object.rasterize", &json!({"ppi": 72, "background": "transparent"})).unwrap());
    let d = &s.doc().unwrap().doc;
    let (width, height, xf, png, _) = rasterized(d, d.node(made).unwrap());
    let img = craft_image_codecs::decode(&png)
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
    // 41 pt of rectangle and stroke, and 6 pt of blur and 10 pt of white on each side: white from
    // the first column to the last.
    assert_eq!((width, xf.translation().x), (73, 34.0));
    assert_eq!((img.get_pixel(0, height / 2).0, img.get_pixel(width - 1, height / 2).0), ([255; 4], [255; 4]));
}

#[test]
fn raster_settings_round_trip_and_old_files_load() {
    let mut d = Document::new(10.0, 10.0);
    d.raster_effects =
        RasterEffectsSettings { color_model: RasterColorModel::Bitmap, background: Background::White, add_around: 12.0, ..Default::default() };
    let back = vectorcraft_format::load(&vectorcraft_format::save_file(&d)).unwrap();
    assert_eq!(back.raster_effects, d.raster_effects);
    // Saved before the settings existed: only the resolution.
    let old = Document::new(10.0, 10.0);
    let bytes = vectorcraft_format::save_file(&old);
    assert!(!String::from_utf8_lossy(&bytes).contains("raster_effects\""), "default settings aren't written");
    let back = vectorcraft_format::load(&bytes).unwrap();
    assert_eq!((back.raster_effects_ppi, back.raster_effects), (72.0, RasterEffectsSettings::default()));
}

/// Save the active document with the raster effects resolution `ppi` and open the file.
fn reopen_with_ppi(s: &mut Session, ppi: f64) {
    let mut d = (*s.doc().unwrap().doc).clone();
    d.raster_effects_ppi = ppi;
    let data = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(&d));
    s.execute("document.open", &json!({"name": "ppi.vectorcraft", "dataBase64": data})).unwrap();
}

#[test]
fn a_file_with_the_resolution_out_of_range_opens_with_it_in_range() {
    for (saved, opened, pixels) in [(0.0, 1.0, 1), (-5.0, 1.0, 1), (5000.0, 2400.0, 334), (f64::MAX, 2400.0, 334)] {
        let mut s = session();
        let r = id(&s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 10, "height": 10})).unwrap());
        s.execute("paint.setStroke", &json!({"none": true, "ids": [r.0]})).unwrap();
        reopen_with_ppi(&mut s, saved);
        assert_eq!(s.doc().unwrap().doc.raster_effects_ppi, opened, "saved as {saved}");
        assert_eq!(s.execute(C, &json!({})).unwrap()["resolution"], opened);
        assert_eq!(s.execute("document.info", &json!({})).unwrap()["document"]["rasterEffectsPpi"], opened);
        // Rasterize without a ppi param renders the 10 pt square at it.
        s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
        let out = s.execute("object.rasterize", &json!({})).unwrap();
        assert_eq!((out["width"].as_u64(), out["height"].as_u64()), (Some(pixels), Some(pixels)), "saved as {saved}");
    }
}

#[test]
fn a_gradient_exports_at_the_resolution_the_file_opens_with() {
    for saved in [0.0, -5.0] {
        let mut s = session();
        let r = id(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 720, "height": 720})).unwrap());
        s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}, "ids": [r.0]})).unwrap();
        reopen_with_ppi(&mut s, saved);
        // EMF writes the gradient as an image at the raster effects resolution: 720 pt at 1 ppi.
        let region = craft_geom::Rect::new(0.0, 0.0, 720.0, 720.0);
        let out = vectorcraft_metafile::export(&s.doc().unwrap().doc, region, vectorcraft_metafile::Kind::Emf).unwrap();
        let mut sizes = vec![];
        vectorcraft_metafile::import(&out.bytes).unwrap().document.walk(|n| {
            if let NodeKind::Image(im) = &n.kind {
                sizes.push((im.width, im.height));
            }
        });
        assert_eq!(sizes, [(10, 10)], "saved as {saved}");
    }
}

/// Rasterize in a CMYK document's colour model makes a CMYK image of the art's inks (#4882): the
/// image says CMYK, CMYK colours keep their numbers, a CMYK export keeps them, and a transparent
/// background becomes the image's opacity mask.
#[test]
fn rasterize_to_cmyk_makes_a_cmyk_image() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "colorMode": "cmyk"})).unwrap();
    let r = id(&s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap());
    s.execute("paint.setFill", &json!({"color": {"c": 0.2, "m": 0.4, "y": 0.6, "k": 0.1}, "ids": [r.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [r.0]})).unwrap();
    let want = [51u8, 102, 153, 26];
    let near = |p: &[u8]| p.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1);
    let rasterize = |s: &mut Session, background: &str| {
        s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
        let p = json!({"ppi": 72, "colorModel": "cmyk", "background": background, "addAround": 5});
        let img = id(&s.execute("object.rasterize", &p).unwrap());
        assert_eq!(s.execute("image.info", &json!({"id": img.0})).unwrap()["colorMode"], "CMYK");
        let d = &s.doc().unwrap().doc;
        let n = d.node(img).unwrap().clone();
        let NodeKind::Image(im) = &n.kind else { panic!("an image") };
        let inks = d.images[&im.key].cmyk().expect("a CMYK image");
        assert_eq!((inks.width, inks.height), (50, 50));
        let at = |x: u32, y: u32| inks.data[((y * 50 + x) * 4) as usize..][..4].to_vec();
        assert!(near(&at(25, 25)), "the fill's inks: {:?}", at(25, 25));
        assert_eq!(at(1, 1), [0; 4], "no ink around the art");
        n
    };
    let opaque = rasterize(&mut s, "white");
    assert!(opaque.extras().mask.is_none(), "opaque: no mask");
    // A CMYK TIFF export keeps the image's inks.
    let tiff = s.execute("document.export", &json!({"format": "tiff", "colorModel": "cmyk", "ppi": 72})).unwrap();
    let tiff = vectorcraft_format::base64_decode(tiff["dataBase64"].as_str().unwrap()).unwrap();
    let inks = vectorcraft_doc::ImageBlob::new("image/tiff", tiff).cmyk().expect("a CMYK TIFF");
    let at = ((30 * inks.width + 30) * 4) as usize;
    assert!(near(&inks.data[at..at + 4]), "exported: {:?}", &inks.data[at..at + 4]);
    // Transparent: the art's coverage is the image's opacity mask.
    s.execute("edit.undo", &json!({})).unwrap();
    let masked = rasterize(&mut s, "transparent");
    let mask = masked.extras().mask.as_deref().expect("an opacity mask").clone();
    let d = &s.doc().unwrap().doc;
    let NodeKind::Image(m) = &mask.art.kind else { panic!("the mask is an image") };
    let alpha = craft_image_codecs::decode(&d.images[&m.key].bytes)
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
        .to_luma8();
    assert_eq!((alpha.get_pixel(1, 1).0, alpha.get_pixel(25, 25).0), ([0], [255]));
    assert!(mask.clip);
}

/// The images in `n`, the lowest first: the spot ink each is colorized with, its blending mode,
/// and the gray level and alpha (or the red, green, blue and alpha) of its pixel at `at`.
fn images_at(d: &Document, n: &vectorcraft_doc::Node, at: craft_geom::Point) -> Vec<(Option<String>, vectorcraft_doc::color::BlendMode, [u8; 4])> {
    let mut found = vec![];
    n.walk(&mut |n| {
        let NodeKind::Image(im) = &n.kind else { return };
        let ink = n.extras().colorize.as_deref().map(|p| match p {
            vectorcraft_color::Paint::Solid { swatch: Some(name), tint: 1.0, .. } => name.clone(),
            p => panic!("{p:?}"),
        });
        let blob = &d.images[&im.key];
        assert_eq!(ink.is_some(), blob.gray_source().is_some(), "an ink's image is grayscale");
        let (w, _, rgba) = blob.rgba().unwrap();
        let p = im.xf.inverse() * at;
        let i = (p.y as usize * w as usize + p.x as usize) * 4;
        found.push((ink, n.blend, rgba[i..i + 4].try_into().unwrap()));
    });
    found
}

const CENTER: craft_geom::Point = craft_geom::Point::new(100.0, 100.0);

/// `doc` as an uncompressed PDF.
fn pdf_text(doc: &Document) -> String {
    let opts = vectorcraft_pdf::PdfOptions { created: Some(0), ..vectorcraft_pdf::PdfOptions::uncompressed() };
    String::from_utf8_lossy(&crate::export_pdf(doc, &opts).unwrap()).into_owned()
}

/// With Preserve Spot Colors, a blurred object in one spot ink is an image in that ink, in PDF and
/// after Expand Appearance; without it, an image in process colors.
#[test]
fn preserve_spot_colors_keeps_a_blurred_objects_ink() {
    use vectorcraft_doc::color::BlendMode;
    for mode in ["rgb", "cmyk"] {
        for (effect, params) in [
            ("blur.gaussian", json!({"radius": 10})),
            ("blur.radial", json!({"amount": 10})),
            ("stylize.feather", json!({"radius": 10})),
            ("rasterize", json!({})),
        ] {
            let (mut s, r) = inked(mode, 100);
            s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [r.0]})).unwrap();
            assert!(pdf_text(&s.doc().unwrap().doc).contains("/Separation/Ink"), "{mode} {effect}");
            s.execute("effect.expandAppearance", &json!({})).unwrap();
            let d = &s.doc().unwrap().doc;
            assert_eq!(images_at(d, d.node(r).unwrap(), CENTER), [(Some("Ink".into()), BlendMode::Normal, [0, 0, 0, 255])], "{mode} {effect}");
            assert!(pdf_text(d).contains("/Separation/Ink"), "{mode} {effect}: expanded");

            s.execute("edit.undo", &json!({})).unwrap();
            s.execute(C, &json!({"preserveSpotColors": false})).unwrap();
            assert!(!pdf_text(&s.doc().unwrap().doc).contains("/Separation/Ink"), "{mode} {effect}: process");
            s.execute("effect.expandAppearance", &json!({})).unwrap();
            let d = &s.doc().unwrap().doc;
            let images = images_at(d, d.node(r).unwrap(), CENTER);
            assert!(images.len() == 1 && images[0].0.is_none(), "{mode} {effect}: {images:?}");
        }
    }
}

/// An uncompressed 1-bit TIFF, BlackIsZero, of `w` × `h` pixels, black where `black` says.
fn bilevel_tiff(w: u32, h: u32, black: impl Fn(u32, u32) -> bool) -> Vec<u8> {
    let row = w.div_ceil(8);
    let entries: [(u16, u16, u32); 9] =
        [(256, 4, w), (257, 4, h), (258, 3, 1), (259, 3, 1), (262, 3, 1), (273, 4, 122), (277, 3, 1), (278, 4, h), (279, 4, row * h)];
    let mut out = b"II*\0".to_vec();
    out.extend(8u32.to_le_bytes());
    out.extend((entries.len() as u16).to_le_bytes());
    for (tag, kind, value) in entries {
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(1u32.to_le_bytes());
        out.extend(value.to_le_bytes());
    }
    out.extend(0u32.to_le_bytes());
    for y in 0..h {
        for b in 0..row {
            // BlackIsZero: a set bit is white.
            out.push((0..8).fold(0u8, |acc, i| acc | (u8::from(b * 8 + i >= w || !black(b * 8 + i, y)) << (7 - i))));
        }
    }
    out
}

/// A 1-bit image in one spot ink, uneven, off the pixel grid and finer than a quarter of an effect
/// pixel, in a CMYK document, still makes one image in that ink: the ink's plate and the process
/// colors are drawn at the same supersampling, so the plate holds all the art covers.
#[test]
fn preserve_spot_colors_keeps_a_fine_1_bit_images_ink() {
    use vectorcraft_doc::color::BlendMode;
    for (effect, params) in [("stylize.feather", json!({"radius": 2})), ("rasterize", json!({}))] {
        let (mut s, r) = inked("cmyk", 100);
        let mut d = (*s.doc().unwrap().doc).clone();
        d.remove(r).unwrap();
        let black = |x: u32, y: u32| (x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)) % 7 < 3;
        d.images.insert("fine".into(), vectorcraft_doc::ImageBlob::new("image/tiff", bilevel_tiff(400, 400, black)));
        // 0.12 pt pixels (600 ppi): an effect pixel at 72 ppi holds more than 8 × 8 of them.
        let im = vectorcraft_doc::ImageObject {
            key: "fine".into(),
            width: 400,
            height: 400,
            xf: craft_geom::Affine::translate((50.3, 50.45)) * craft_geom::Affine::scale(0.12),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let node = vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
        let layer = Some(d.layers[0].id);
        let img = d.insert(layer, usize::MAX, node).unwrap();
        s.doc_mut().unwrap().doc = std::sync::Arc::new(d);
        s.execute("paint.setFill", &json!({"swatch": "Ink", "ids": [img.0]})).unwrap();
        s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [img.0]})).unwrap();
        s.execute("select.set", &json!({"ids": [img.0]})).unwrap();
        s.execute("effect.expandAppearance", &json!({})).unwrap();
        let d = &s.doc().unwrap().doc;
        let images = images_at(d, d.node(img).unwrap(), craft_geom::Point::new(70.0, 70.0));
        assert_eq!(images.iter().map(|i| (i.0.clone(), i.1)).collect::<Vec<_>>(), [(Some("Ink".into()), BlendMode::Normal)], "{effect}: {images:?}");
        // Inside the art, away from the feathered edge, the ink covers as much as the art does.
        let inside = |p: craft_geom::Point| (56.0..92.0).contains(&p.x) && (56.0..92.0).contains(&p.y);
        let mut covered = (0.0, 0);
        d.node(img).unwrap().walk(&mut |n| {
            let NodeKind::Image(im) = &n.kind else { return };
            let (w, h, rgba) = d.images[&im.key].rgba().unwrap();
            for (i, px) in rgba.as_chunks::<4>().0.iter().enumerate() {
                let at = im.xf * craft_geom::Point::new((i as u32 % w) as f64 + 0.5, (i as u32 / w) as f64 + 0.5);
                if (i as u32) < w * h && inside(at) {
                    covered.0 += px[3] as f64 / 255.0 * (1.0 - px[0] as f64 / 255.0);
                    covered.1 += 1;
                }
            }
        });
        let art =
            (0..400 * 400).filter(|i| inside(craft_geom::Point::new(50.3 + 0.12 * (i % 400) as f64 + 0.06, 50.45 + 0.12 * (i / 400) as f64 + 0.06)));
        let (black, all) = art.fold((0, 0), |(b, a), i| (b + black(i % 400, i / 400) as u32, a + 1));
        let (got, want) = (covered.0 / covered.1 as f64, black as f64 / all as f64);
        assert!((got - want).abs() < 0.02, "{effect}: the ink covers {got:.3} of the art's inside, the art {want:.3}");
    }
}

/// Several spot inks and process colors in one object are kept apart: the image in process colors
/// is white where the spot inks are, and each ink's image, multiplied over it, holds its tint.
#[test]
fn preserve_spot_colors_keeps_inks_and_process_colors_apart() {
    use vectorcraft_doc::color::BlendMode::{Multiply, Normal};
    for effect in ["blur.gaussian", "rasterize"] {
        let (mut s, r) = inked("rgb", 40);
        let gold = id(&s.execute("shape.rectangle", &json!({"x": 200, "y": 50, "width": 60, "height": 60})).unwrap());
        let black = id(&s.execute("shape.rectangle", &json!({"x": 200, "y": 150, "width": 60, "height": 60})).unwrap());
        s.execute("paint.setStroke", &json!({"none": true, "ids": [gold.0, black.0]})).unwrap();
        s.execute("paint.setFill", &json!({"swatch": "Gold", "ids": [gold.0]})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#000000", "ids": [black.0]})).unwrap();
        s.execute("select.set", &json!({"ids": [r.0, gold.0, black.0]})).unwrap();
        let g = id(&s.execute("object.group", &json!({})).unwrap());
        s.execute("effect.apply", &json!({"effect": effect, "ids": [g.0]})).unwrap();
        let pdf = pdf_text(&s.doc().unwrap().doc);
        assert!(pdf.contains("/Separation/Ink") && pdf.contains("/Separation/Gold"), "{effect}");
        s.execute("effect.expandAppearance", &json!({})).unwrap();
        let d = &s.doc().unwrap().doc;
        let at = |x: f64, y: f64| images_at(d, d.node(g).unwrap(), craft_geom::Point::new(x, y));
        let none = [0; 4];
        let looks = |process: [u8; 4], gold: u8, ink: u8| {
            let plate = |name: &str, cover: u8| (Some(name.to_string()), Multiply, if cover == 0 { none } else { [0, 0, 0, cover] });
            vec![(None, Normal, process), plate("Gold", gold), plate("Ink", ink)]
        };
        assert_eq!(at(100.0, 100.0), looks([255; 4], 0, 102), "{effect}: 40% of Ink");
        assert_eq!(at(230.0, 80.0), looks([255; 4], 255, 0), "{effect}: Gold");
        assert_eq!(at(230.0, 180.0), looks([0, 0, 0, 255], 0, 0), "{effect}: black");
    }
}

/// A shadow in an image with the object leaves no ink on the object's spot plate, and an image in
/// the art knocks the ink below it out.
#[test]
fn only_a_spot_inks_own_art_prints_on_its_plate() {
    let (mut s, r) = inked("rgb", 100);
    let shadow = json!({"x": 40, "y": 0, "blur": 0, "opacity": 100});
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "params": shadow, "ids": [r.0]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "stylize.feather", "params": {"radius": 2}, "ids": [r.0]})).unwrap();
    let ink_at = |d: &Document, id: NodeId, x: f64| {
        let images = images_at(d, d.node(id).unwrap(), craft_geom::Point::new(x, 100.0));
        assert_eq!(images.len(), 2, "{images:?}");
        assert_eq!(images[1].0.as_deref(), Some("Ink"));
        (images[0].2, images[1].2[3])
    };
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(ink_at(d, r, 100.0), ([255; 4], 255), "the object");
    let (process, ink) = ink_at(d, r, 170.0);
    assert!(process[0] < 20 && process[3] > 200 && ink == 0, "its shadow: {process:?} {ink}");

    // A blue image over half of the square.
    let (mut s, r) = inked("rgb", 100);
    let blue = id(&s.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 50, "height": 100})).unwrap());
    s.execute("paint.setStroke", &json!({"none": true, "ids": [blue.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": [blue.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [blue.0]})).unwrap();
    let blue = id(&s.execute("object.rasterize", &json!({"ppi": 72})).unwrap());
    s.execute("select.set", &json!({"ids": [r.0, blue.0]})).unwrap();
    let g = id(&s.execute("object.group", &json!({})).unwrap());
    s.execute("effect.apply", &json!({"effect": "stylize.feather", "params": {"radius": 2}, "ids": [g.0]})).unwrap();
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(ink_at(d, g, 75.0), ([255; 4], 255), "the square");
    assert_eq!(ink_at(d, g, 125.0), ([0, 0, 255, 255], 0), "the image over it");
}

/// Art in a tint of a spot ink, feathered over black, looks the same once its images keep
/// the ink: they cover what is below as much as the art does.
#[test]
fn the_images_of_spot_inks_look_like_the_art() {
    let (mut s, r) = inked("rgb", 40);
    s.execute("effect.apply", &json!({"effect": "stylize.feather", "params": {"radius": 40}, "ids": [r.0]})).unwrap();
    let below = id(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 300, "height": 300})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#000000", "ids": [below.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [below.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [below.0]})).unwrap();
    s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    let look = |s: &Session| {
        let area = craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0);
        vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, area, 1.0, true).pixels
    };
    let art = look(&s);
    s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(images_at(d, d.node(r).unwrap(), CENTER).len(), 2, "the process colors and the ink");
    let off = look(&s).iter().zip(&art).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(off.is_some_and(|v| v <= 10), "at most {off:?} of 255 off");
}

/// A colorized image that raster effects turn into new pixels is not colorized again: its color is
/// in them, on its spot plate or in process colors.
#[test]
fn a_blurred_colorized_image_keeps_its_color_once() {
    for keep in [true, false] {
        let (mut s, r) = inked("rgb", 100);
        s.execute(C, &json!({"preserveSpotColors": keep})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#000000", "ids": [r.0]})).unwrap();
        let gray = id(&s.execute("object.rasterize", &json!({"ppi": 72, "colorModel": "grayscale"})).unwrap());
        s.execute("paint.setFill", &json!({"swatch": "Ink", "ids": [gray.0]})).unwrap();
        s.execute("effect.apply", &json!({"effect": "blur.gaussian", "ids": [gray.0]})).unwrap();
        s.execute("effect.expandAppearance", &json!({})).unwrap();
        let d = &s.doc().unwrap().doc;
        let n = d.node(gray).unwrap();
        assert!(n.extras().colorize.is_none());
        let images = images_at(d, n, CENTER);
        assert_eq!(images.iter().map(|i| i.0.is_some()).collect::<Vec<_>>(), [keep], "{images:?}");
        assert_eq!(images[0].2[3], 255);
    }
}

/// The images of effects that work on the mixed colors, of the Grayscale color model and for SVG
/// are in process colors, one image to an object.
#[test]
fn some_raster_effects_make_spot_inks_process_colors() {
    let one_process_image = |d: &Document, n: &vectorcraft_doc::Node, what: &str| {
        let images = images_at(d, n, CENTER);
        assert!(images.len() == 1 && images[0].0.is_none(), "{what}: {images:?}");
    };
    let (mut s, r) = inked("rgb", 100);
    s.execute("effect.apply", &json!({"effect": "blur.radial", "ids": [r.0]})).unwrap();
    let svg = crate::cmd::rasterfx::flatten_pixel_effects(&s.doc().unwrap().doc).unwrap();
    one_process_image(&svg, svg.node(r).unwrap(), "SVG");
    s.execute(C, &json!({"colorModel": "grayscale"})).unwrap();
    let flat = crate::flatten_raster_effects(&s.doc().unwrap().doc).unwrap();
    one_process_image(&flat, flat.node(r).unwrap(), "grayscale");
    s.execute(C, &json!({"colorModel": "rgb"})).unwrap();
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"linear": true}, "ids": [r.0]})).unwrap();
    let flat = crate::flatten_raster_effects(&s.doc().unwrap().doc).unwrap();
    one_process_image(&flat, flat.node(r).unwrap(), "linear Gaussian Blur");
    s.execute("effect.apply", &json!({"effect": "artistic.filmGrain", "ids": [r.0]})).unwrap();
    let flat = crate::flatten_raster_effects(&s.doc().unwrap().doc).unwrap();
    one_process_image(&flat, flat.node(r).unwrap(), "Film Grain");
}

/// The images of `n` in process colors and in Ink at `at`: the gray level or red of the process
/// image and the cover of the ink's.
fn process_and_ink(d: &Document, n: &vectorcraft_doc::Node, at: craft_geom::Point) -> [u8; 2] {
    match &images_at(d, n, at)[..] {
        [(None, _, process), (Some(name), _, ink)] if name == "Ink" => [process[0], ink[3]],
        images => panic!("{images:?}"),
    }
}

/// `d` with its raster effects as images for a print job with `output` settings.
fn flat_for_print(d: &Document, output: &Value) -> Document {
    let set: vectorcraft_pdf::PrintSettings = serde_json::from_value(json!({ "output": output })).unwrap();
    crate::flatten_raster_effects_for_print(d, &set).unwrap()
}

fn cut_spot_mesh(d: &mut Document) -> vectorcraft_doc::Node {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint, Swatch};
    use vectorcraft_doc::live::{GradientMesh, MeshAppearance};

    let gold = Color::cmyk(0.0, 0.5, 1.0, 0.0);
    d.swatches.push(Swatch { name: "Mesh Gold".into(), paint: Paint::solid(gold), global: true, spot: true });
    let bounds = shapes::rectangle(Rect::new(200.0, 50.0, 360.0, 110.0));
    let mut mesh = GradientMesh::for_path(&bounds, 1, 1, Color::cmyk(1.0, 0.0, 0.0, 0.0), MeshAppearance::Flat, 0.0).unwrap();
    for r in 0..=1 {
        let i = mesh.idx(r, 0);
        mesh.points[i].set_paint(&Paint::Solid { color: gold, swatch: Some("Mesh Gold".into()), tint: 1.0 });
    }
    let mut n = vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::Mesh(mesh));
    n.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: json!({"offset": 1}), visible: true });
    n
}

fn check_cut_mesh_spot_plate(d: &Document) {
    use craft_geom::Rect;
    let output = json!({"mode": "separations"});
    let flat = flat_for_print(d, &output);
    let set: vectorcraft_pdf::PrintSettings = serde_json::from_value(json!({ "output": output })).unwrap();
    let plate = vectorcraft_pdf::plate_document(&flat, &set, "Mesh Gold");
    let page = vectorcraft_testkit::raster::render_region(&plate, Rect::new(0.0, 0.0, 400.0, 200.0), 1.0);
    let [left, right] = [210, 350].map(|x| page.over_white(x, 80)[0]);
    assert!(left < 80 && right > 200, "{left}, {right}");
}

/// Rendering the shadow of one object leaves the spot ink of a cut mesh on the ink's plate.
#[test]
fn separations_keep_the_spot_ink_of_a_cut_mesh_beside_a_raster_effect() {
    let mut s = session();
    shadowed(&mut s);
    let mut d = Document::clone(&s.doc().unwrap().doc);
    let n = cut_spot_mesh(&mut d);
    d.insert(d.default_layer(), usize::MAX, n).unwrap();
    check_cut_mesh_spot_plate(&d);
}

#[test]
fn separations_keep_the_spot_ink_of_a_cut_mesh_with_its_own_blur() {
    let mut d = Document::clone(&session().doc().unwrap().doc);
    let mut n = cut_spot_mesh(&mut d);
    n.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
    d.insert(d.default_layer(), usize::MAX, n).unwrap();
    check_cut_mesh_spot_plate(&d);
}

#[test]
fn spot_preserving_raster_effects_carry_only_existing_mesh_ink_losses() {
    use std::sync::Arc;

    use vectorcraft_color::Color;
    use vectorcraft_doc::Effect;

    for effect in ["blur.gaussian", "rasterize"] {
        let (s, ink) = inked("cmyk", 100);
        let mut d = Document::clone(&s.doc().unwrap().doc);
        let mut noted = d.remove(ink).unwrap();
        Arc::make_mut(&mut noted).extras_mut().mesh_ink_sources = Some(Arc::new(vec![(Color::BLACK, Some("Gold".into()))]));
        let mesh = cut_spot_mesh(&mut d);
        let mut group = vectorcraft_doc::Node::group(d.alloc_id(), vec![noted, Arc::new(mesh)]);
        group.appearance.effects.push(Effect { id: effect.into(), params: json!({}), visible: true });
        let id = group.id;
        d.insert(d.default_layer(), 0, group).unwrap();

        let flat = flat_for_print(&d, &json!({"mode": "separations"}));
        let mut names = Vec::new();
        flat.node(id).unwrap().walk(&mut |n| {
            if let Some(sources) = &n.extras().mesh_ink_sources {
                names.extend(sources.iter().filter_map(|(_, name)| name.clone()));
            }
        });
        assert_eq!(names, ["Gold"], "{effect}");
        assert!(plate_grays(&flat, "Mesh Gold", [(210, 80)])[0] < 80, "{effect}");
    }
}

/// The grays at `points` of the plate of `ink` in separations of `d`.
fn plate_grays<const N: usize>(d: &Document, ink: &str, points: [(u32, u32); N]) -> [u8; N] {
    plate_grays_with(d, &json!({"mode": "separations"}), ink, points)
}

/// [`plate_grays`] of a job with the output settings `output`.
fn plate_grays_with<const N: usize>(d: &Document, output: &Value, ink: &str, points: [(u32, u32); N]) -> [u8; N] {
    let set: vectorcraft_pdf::PrintSettings = serde_json::from_value(json!({ "output": output })).unwrap();
    let plate = vectorcraft_pdf::plate_document(d, &set, ink);
    let page = vectorcraft_testkit::raster::render_region(&plate, craft_geom::Rect::new(0.0, 0.0, 300.0, 300.0), 1.0);
    points.map(|(x, y)| page.over_white(x, y)[0])
}

/// Registration in an image of a raster effect prints on the plate of every ink, spot inks
/// included, whether the image holds it alone or beside art in two spot inks, and a spot ink stays
/// on its own plate.
#[test]
fn separations_print_registration_in_effect_images_on_every_plate() {
    use vectorcraft_color::Paint;
    for (effect, params) in [("blur.gaussian", json!({"radius": 3})), ("stylize.dropShadow", json!({}))] {
        for grouped in [false, true] {
            let (mut s, ink) = inked("cmyk", 100);
            let square = |s: &mut Session, y: u32| id(&s.execute("shape.rectangle", &json!({"x": 170, "y": y, "width": 80, "height": 80})).unwrap());
            let (gold, marks) = (square(&mut s, 40), square(&mut s, 160));
            s.execute("paint.setStroke", &json!({"none": true, "ids": [gold.0, marks.0]})).unwrap();
            s.execute("paint.setFill", &json!({"swatch": "Gold", "ids": [gold.0]})).unwrap();
            s.edit("Fill with Registration", |d, _| {
                d.node_mut(marks).unwrap().appearance.set_fill(Paint::registration());
                Ok(())
            })
            .unwrap();
            let target = if grouped {
                s.execute("select.set", &json!({"ids": [ink.0, gold.0, marks.0]})).unwrap();
                id(&s.execute("object.group", &json!({})).unwrap())
            } else {
                marks
            };
            s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [target.0]})).unwrap();
            let flat = flat_for_print(&s.doc().unwrap().doc, &json!({"mode": "separations"}));
            for name in ["Cyan", "Magenta", "Yellow", "Black", "Ink", "Gold"] {
                let grays = plate_grays(&flat, name, [(100, 100), (210, 80), (210, 200)]);
                let printed = grays.map(|g| g < 8);
                assert_eq!(printed, [name == "Ink", name == "Gold", true], "{effect}, grouped {grouped}, {name}: {grays:?}");
                assert_eq!(grays.map(|g| g > 247), printed.map(|solid| !solid), "{effect}, grouped {grouped}, {name}: {grays:?}");
            }
        }
    }
}

/// Where the edge of a tint of Registration fades over a spot ink, each plate of the image has what
/// the same art without the split into images prints.
#[test]
fn separations_fade_registration_over_a_spot_ink_without_printing_it_twice() {
    use vectorcraft_color::{Color, Paint};
    let (mut s, ink) = inked("cmyk", 50);
    let over = id(&s.execute("shape.rectangle", &json!({"x": 80, "y": 80, "width": 40, "height": 40})).unwrap());
    s.execute("paint.setStroke", &json!({"none": true, "ids": [over.0]})).unwrap();
    s.edit("Fill with Registration", |d, _| {
        let fill = Paint::Solid { color: Color::cmyk(0.5, 0.5, 0.5, 0.5), swatch: Some("[Registration]".into()), tint: 0.5 };
        d.node_mut(over).unwrap().appearance.set_fill(fill);
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [ink.0, over.0]})).unwrap();
    let group = id(&s.execute("object.group", &json!({})).unwrap());
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"radius": 4}, "ids": [group.0]})).unwrap();
    let flat = flat_for_print(&s.doc().unwrap().doc, &json!({"mode": "separations"}));
    // Both squares print half of the ink, so the blurred edge between them does too.
    let grays = plate_grays(&flat, "Ink", [(65, 100), (80, 100), (100, 100)]);
    let half = grays.map(|g| g.abs_diff(grays[0]) <= 4 && (110..145).contains(&g));
    assert_eq!(half, [true; 3], "{grays:?}");
    let [outside, edge, center] = plate_grays(&flat, "Cyan", [(65, 100), (80, 100), (100, 100)]);
    assert!(outside > 247 && (170..220).contains(&edge) && (110..145).contains(&center), "{outside}, {edge}, {center}");
}

#[test]
fn a_lighter_overprinting_spot_leaves_registration_on_the_other_plates() {
    use vectorcraft_color::{Color, Paint};

    let (mut s, marks) = inked("cmyk", 25);
    let over = id(&s.execute("shape.rectangle", &json!({"x": 80, "y": 80, "width": 40, "height": 40})).unwrap());
    s.execute("paint.setStroke", &json!({"none": true, "ids": [over.0]})).unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Ink", "tint": 25, "ids": [over.0]})).unwrap();
    let gold = id(&s.execute("shape.rectangle", &json!({"x": 180, "y": 80, "width": 40, "height": 40})).unwrap());
    s.execute("paint.setStroke", &json!({"none": true, "ids": [gold.0]})).unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Gold", "ids": [gold.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [over.0]})).unwrap();
    s.execute("attributes.set", &json!({"overprintFill": true})).unwrap();
    s.edit("Fill with Registration", |d, _| {
        let paint = Paint::Solid { color: Color::cmyk(0.5, 0.5, 0.5, 0.5), swatch: Some("[Registration]".into()), tint: 0.5 };
        d.node_mut(marks).unwrap().appearance.set_fill(paint);
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [marks.0, over.0]})).unwrap();
    let group = id(&s.execute("object.group", &json!({})).unwrap());
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"radius": 2}, "ids": [group.0]})).unwrap();
    let flat = flat_for_print(&s.doc().unwrap().doc, &json!({"mode": "separations"}));
    for preserve in [true, false] {
        let set = serde_json::from_value(json!({"output": {"mode": "separations"}, "color": {"preserveNumbers": preserve}})).unwrap();
        for name in ["Cyan", "Magenta", "Yellow", "Black", "Ink", "Gold"] {
            let plate = vectorcraft_pdf::plate_document(&flat, &set, name);
            let bounds = craft_geom::Rect::new(0.0, 0.0, 225.0, 130.0);
            let page = vectorcraft_testkit::raster::render_region(&plate, bounds, 1.0);
            let [outside, center, gold] = [65, 100, 200].map(|x| page.over_white(x, 100)[0]);
            assert!((110..145).contains(&outside), "{name}: {outside}");
            if name == "Ink" {
                assert!((175..210).contains(&center), "{name}: {center}");
            } else {
                assert!(outside.abs_diff(center) <= 5, "{name}: {outside}, {center}");
            }
            assert_eq!(gold < 8, name == "Gold", "{name}: {gold}");
        }
    }
}

/// A spot swatch with the name of a process ink prints its tint on that ink's plate from the image
/// of a raster effect, whatever its display color. A job that converts the swatch to process prints
/// that color instead. Both match the plates without the effect.
#[test]
fn separations_print_a_spot_swatch_named_cyan_in_an_effect_image_by_its_tint() {
    use vectorcraft_color::{Color, Paint, Swatch};
    let (mut s, r) = inked("cmyk", 100);
    s.edit("Fill with a Spot Named Cyan", |d, _| {
        let color = Color::cmyk(0.0, 1.0, 0.0, 0.0);
        d.swatches.retain(|w| w.name != "Cyan");
        d.swatches.push(Swatch { name: "Cyan".into(), paint: Paint::solid(color), global: true, spot: true });
        let half = Paint::Solid { color: Color::cmyk(0.0, 0.5, 0.0, 0.0), swatch: Some("Cyan".into()), tint: 0.5 };
        d.node_mut(r).unwrap().appearance.set_fill(half);
        Ok(())
    })
    .unwrap();
    let plain = Document::clone(&s.doc().unwrap().doc);
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"radius": 3}, "ids": [r.0]})).unwrap();
    let blurred = &s.doc().unwrap().doc;
    let inks = ["Cyan", "Magenta", "Yellow", "Black", "Ink"];
    for (output, printed) in [
        (json!({"mode": "separations"}), "Cyan"),
        (json!({"mode": "separations", "spotsToProcess": true}), "Magenta"),
        (json!({"mode": "separations", "inks": [{"name": "Cyan", "convertToProcess": true}]}), "Magenta"),
    ] {
        let plates = |d: &Document| inks.map(|ink| plate_grays_with(d, &output, ink, [(100, 100)])[0]);
        let (live, got) = (plates(&plain), plates(&flat_for_print(blurred, &output)));
        assert_eq!(got.map(|g| (110..145).contains(&g)), inks.map(|ink| ink == printed), "{output}: {got:?}");
        assert_eq!(got.map(|g| g > 247), inks.map(|ink| ink != printed), "{output}: {got:?}");
        let most = got.iter().zip(live).map(|(a, b)| a.abs_diff(b)).max();
        assert!(most <= Some(4), "{output}: {got:?}, not {live:?}");
    }
}

/// A gradient from a spot swatch named Cyan or from Registration to process cyan prints solid cyan
/// all along it in the image of a raster effect, without a light band between the two.
#[test]
fn separations_print_no_light_band_where_a_process_plate_ink_fades_into_process_cyan() {
    use vectorcraft_color::{Color, GradientPaint, GradientStop, Paint, Swatch};
    let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    for (name, color) in [("Cyan", cyan), ("[Registration]", Color::cmyk(1.0, 1.0, 1.0, 1.0))] {
        let (mut s, r) = inked("cmyk", 100);
        s.edit("Fill with a Gradient", |d, _| {
            d.swatches.retain(|w| w.name != "Cyan");
            d.swatches.push(Swatch { name: "Cyan".into(), paint: Paint::solid(cyan), global: true, spot: true });
            let mut fill = GradientPaint::new(Default::default());
            let linked = GradientStop { swatch: Some(name.into()), ..GradientStop::new(0.0, color) };
            fill.gradient.stops = vec![linked, GradientStop::new(1.0, cyan)];
            d.node_mut(r).unwrap().appearance.set_fill(Paint::Gradient(Box::new(fill)));
            Ok(())
        })
        .unwrap();
        s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"radius": 1}, "ids": [r.0]})).unwrap();
        let flat = flat_for_print(&s.doc().unwrap().doc, &json!({"mode": "separations"}));
        let [start, quarter, middle, end] = plate_grays(&flat, "Cyan", [(56, 100), (75, 100), (100, 100), (144, 100)]);
        assert!(start < 40, "{name}: {start}");
        assert!(quarter <= start.max(end) + 6 && middle <= start.max(end) + 6, "{name}: {start}, {quarter}, {middle}, {end}");
    }
}

/// A blur in linear light makes one process image of a cut mesh, and separations warn once that the
/// spot ink of its pieces is lost.
#[test]
fn separations_warn_about_a_cut_mesh_in_a_process_image() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 200, "colorMode": "cmyk"})).unwrap();
    s.edit("Add Mesh", |d, _| {
        let mut n = cut_spot_mesh(d);
        let params = json!({"radius": 2, "linear": true});
        n.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params, visible: true });
        d.insert(d.default_layer(), usize::MAX, n).unwrap();
        Ok(())
    })
    .unwrap();
    for mode in ["separations", "inRipSeparations"] {
        let out = s.execute("file.print", &json!({"format": "pdf", "settings": {"output": {"mode": mode}}})).unwrap();
        let warning = "expanded gradient meshes that mix a spot color with other colors are exported without the spot ink there";
        let warned = out["warnings"].as_array().unwrap().iter().filter(|w| *w == warning).count();
        assert_eq!(warned, 1, "{mode}: {}", out["warnings"]);
    }
}

/// In-RIP Separations of a cut mesh beside the image of a raster effect warn once that its pieces
/// lose the spot ink, and the image of a mesh's own blur has the ink.
#[test]
fn in_rip_separations_of_a_cut_mesh_beside_a_raster_effect_warn_about_its_ink() {
    for (format, warning) in [
        ("pdf", "expanded gradient meshes that mix a spot color with other colors are exported without the spot ink there"),
        ("postscript", "gradient meshes that mix a spot color with other colors are written without the spot ink there"),
    ] {
        for blurred in [false, true] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 200, "colorMode": "cmyk"})).unwrap();
            shadowed(&mut s);
            s.edit("Add Mesh", |d, _| {
                let mut n = cut_spot_mesh(d);
                if blurred {
                    n.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
                }
                d.insert(d.default_layer(), usize::MAX, n).unwrap();
                Ok(())
            })
            .unwrap();
            let settings = json!({"output": {"mode": "inRipSeparations"}});
            let out = s.execute("file.print", &json!({"format": format, "settings": settings})).unwrap();
            let warned = out["warnings"].as_array().unwrap().iter().filter(|w| *w == warning).count();
            assert_eq!(warned, usize::from(!blurred), "{format}, blurred {blurred}: {}", out["warnings"]);
            let flat = flat_for_print(&s.doc().unwrap().doc, &settings["output"]);
            let mut inks = 0;
            flat.layers[0].walk(&mut |n| {
                let ink = n.extras().colorize.as_deref();
                inks += usize::from(matches!(ink, Some(vectorcraft_color::Paint::Solid { swatch: Some(name), .. }) if name == "Mesh Gold"));
            });
            assert_eq!(inks, usize::from(blurred), "{format}, blurred {blurred}: images in the spot ink");
        }
    }
}

/// Without a spot ink in an RGB document, Registration in the image of a raster effect prints its
/// tint on each process plate, and not the inks that its black converts to.
#[test]
fn separations_of_an_rgb_document_print_registration_in_an_effect_image_by_its_tint() {
    use vectorcraft_color::{Color, Paint};
    for effect in ["blur.gaussian", "rasterize"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 300, "colorMode": "rgb"})).unwrap();
        let mark = id(&s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap());
        s.execute("paint.setStroke", &json!({"none": true, "ids": [mark.0]})).unwrap();
        s.edit("Fill with Registration", |d, _| {
            let fill = Paint::Solid { color: Color::rgb(0.5, 0.5, 0.5), swatch: Some("[Registration]".into()), tint: 0.5 };
            d.node_mut(mark).unwrap().appearance.set_fill(fill);
            Ok(())
        })
        .unwrap();
        s.execute("effect.apply", &json!({"effect": effect, "params": {}, "ids": [mark.0]})).unwrap();
        let flat = flat_for_print(&s.doc().unwrap().doc, &json!({"mode": "separations"}));
        for name in ["Cyan", "Magenta", "Yellow", "Black"] {
            let [mark, paper] = plate_grays(&flat, name, [(100, 100), (250, 250)]);
            assert!((120..136).contains(&mark) && paper > 247, "{effect}, {name}: {mark}, {paper}");
        }
    }
}

/// Registration in the image that Rasterize makes and a Transform effect moves prints on every plate,
/// also when that image is in a group that a second raster effect makes an image of.
#[test]
fn separations_print_registration_in_nested_effect_images_on_every_plate() {
    for mode in ["cmyk", "rgb"] {
        let (mut s, ink) = inked(mode, 100);
        let marks = id(&s.execute("shape.rectangle", &json!({"x": 50, "y": 170, "width": 80, "height": 80})).unwrap());
        s.execute("paint.setStroke", &json!({"none": true, "ids": [marks.0]})).unwrap();
        s.edit("Fill with Registration", |d, _| {
            d.node_mut(marks).unwrap().appearance.set_fill(vectorcraft_color::Paint::registration());
            Ok(())
        })
        .unwrap();
        for (effect, params) in [("rasterize", json!({})), ("distort.transform", json!({"moveH": 120}))] {
            s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [marks.0]})).unwrap();
        }
        s.execute("select.set", &json!({"ids": [ink.0, marks.0]})).unwrap();
        let group = id(&s.execute("object.group", &json!({})).unwrap());
        s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"radius": 3}, "ids": [group.0]})).unwrap();
        let flat = flat_for_print(&s.doc().unwrap().doc, &json!({"mode": "separations"}));
        for name in ["Cyan", "Magenta", "Yellow", "Black", "Ink", "Gold"] {
            let grays = plate_grays(&flat, name, [(100, 100), (210, 210), (80, 210)]);
            assert_eq!(grays.map(|g| g < 8), [name == "Ink", true, false], "{mode}, {name}: {grays:?}");
            assert_eq!(grays.map(|g| g > 247), [name != "Ink", false, true], "{mode}, {name}: {grays:?}");
        }
    }
}

/// [`inked`] in `mode` with a blurred image from (170, 50) to (270, 150): its magenta plate has 40%, and
/// its plate of the spot ink "Gold" the amount `gold`.
fn blurred_plates(mode: &str, gold: u8) -> (Session, NodeId) {
    use vectorcraft_doc::separated::{InkPlate, Separated};
    let (mut s, _) = inked(mode, 100);
    let mut picture = NodeId(0);
    s.edit("Place an Image", |d, _| {
        let plate = |name: &str, cmyk: [f32; 4], amount: u8| InkPlate { name: name.into(), cmyk, data: vec![amount] };
        let plates = vec![plate("Magenta", [0.0; 4], 102), plate("Gold", [0.2, 0.3, 0.8, 0.0], gold)];
        let blob = vectorcraft_doc::ImageBlob::separated_tiff(&Separated::new(1, 1, plates).unwrap(), None, &[]).unwrap();
        d.images.insert("plates".into(), blob);
        let image = vectorcraft_doc::ImageObject {
            key: "plates".into(),
            width: 1,
            height: 1,
            xf: craft_geom::Affine::translate((170.0, 50.0)) * craft_geom::Affine::scale(100.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let node = vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
        picture = node.id;
        d.insert(d.default_layer(), 0, node).unwrap();
        Ok(())
    })
    .unwrap();
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"radius": 3}, "ids": [picture.0]})).unwrap();
    (s, picture)
}

/// Exports, composite prints and Expand Appearance keep the spot plate of an image under a raster
/// effect in an image of its ink, over one of the image's process plates alone.
#[test]
fn an_image_under_a_raster_effect_keeps_its_spot_plate_without_separations() {
    use vectorcraft_doc::color::BlendMode;
    let center = craft_geom::Point::new(220.0, 100.0);
    for mode in ["cmyk", "rgb"] {
        for job in ["export", "composite print", "Expand Appearance"] {
            let images = |gold: u8| {
                let (mut s, picture) = blurred_plates(mode, gold);
                let flat = match job {
                    "export" => crate::flatten_raster_effects(&s.doc().unwrap().doc).unwrap(),
                    "composite print" => flat_for_print(&s.doc().unwrap().doc, &json!({"mode": "composite"})),
                    _ => {
                        s.execute("effect.expandAppearance", &json!({"ids": [picture.0]})).unwrap();
                        (*s.doc().unwrap().doc).clone()
                    }
                };
                images_at(&flat, flat.node(picture).unwrap(), center)
            };
            let [(None, BlendMode::Normal, process)] = images(0)[..] else { panic!("{mode}, {job}: one image without ink in Gold") };
            let images = images(204);
            let [(None, BlendMode::Normal, under), (Some(ink), BlendMode::Multiply, [_, _, _, amount])] = &images[..] else {
                panic!("{mode}, {job}: {images:?}")
            };
            let farthest = under.iter().zip(process).map(|(a, b)| a.abs_diff(b)).max();
            assert!(farthest.is_some_and(|difference| difference <= 3), "{mode}, {job}: {under:?} for {process:?}");
            assert!(ink == "Gold" && amount.abs_diff(204) <= 5, "{mode}, {job}: {amount} of {ink}");
        }
    }
}

/// An image with a spot plate of its own keeps the amounts of its plates in the image of a raster
/// effect.
#[test]
fn separations_keep_the_spot_plate_of_an_image_under_a_raster_effect() {
    for mode in ["cmyk", "rgb"] {
        let (s, _) = blurred_plates(mode, 204);
        let flat = flat_for_print(&s.doc().unwrap().doc, &json!({"mode": "separations"}));
        for (name, amount) in [("Cyan", 0u8), ("Magenta", 102), ("Yellow", 0), ("Black", 0), ("Ink", 0), ("Gold", 204)] {
            let [center, paper] = plate_grays(&flat, name, [(220, 100), (250, 250)]);
            assert!(center.abs_diff(255 - amount) <= 5 && paper > 247, "{mode}, {name}: {center}, {paper}");
        }
    }
}

/// A glow blends with the ink on the ink's plate as Normal does, and with the process colors in
/// its own mode, where the ink prints on a plate of its own.
#[test]
fn separations_keep_the_spot_ink_under_an_inner_glow_in_any_mode() {
    for (mode, darkens) in [("difference", true), ("screen", false)] {
        let (mut s, r) = inked("rgb", 100);
        let glow = json!({"mode": mode, "color": "#ffffff", "opacity": 100, "blur": 20, "source": "edge"});
        s.execute("effect.apply", &json!({"effect": "stylize.innerGlow", "params": glow, "ids": [r.0]})).unwrap();
        let d = &s.doc().unwrap().doc;
        for separated in ["separations", "inRipSeparations"] {
            let flat = flat_for_print(d, &json!({"mode": separated}));
            let at = |x: f64| process_and_ink(&flat, flat.node(r).unwrap(), craft_geom::Point::new(x, 100.0));
            let ([center, center_ink], [edge, edge_ink]) = (at(100.0), at(51.0));
            assert!(center > 250 && center_ink > 250, "{mode} {separated}: {center} {center_ink} without the glow");
            assert!((1..220).contains(&edge_ink), "{mode} {separated}: the glow knocks out the ink: {edge_ink}");
            assert_eq!(edge < 220, darkens, "{mode} {separated}: the process image keeps the mode: {edge}");
        }
        let one_process_image = |flat: &Document, what: &str| {
            let images = images_at(flat, flat.node(r).unwrap(), CENTER);
            assert!(images.len() == 1 && images[0].0.is_none(), "{mode} {what}: {images:?}");
        };
        one_process_image(&flat_for_print(d, &json!({"mode": "composite"})), "composite");
        one_process_image(&flat_for_print(d, &json!({"mode": "separations", "spotsToProcess": true})), "all inks to process");
        let converted = json!({"mode": "separations", "inks": [{"name": "Ink", "convertToProcess": true}]});
        one_process_image(&flat_for_print(d, &converted), "the ink to process");
        one_process_image(&crate::flatten_raster_effects(d).unwrap(), "PDF");
    }
}

/// Art without the ink, over it in Difference in a group that Rasterize or Feather turns into
/// images: it knocks out the ink, as Normal art does, and is inverted in the process colors.
#[test]
fn separations_keep_the_spot_ink_of_a_rasterized_group_with_art_in_difference() {
    for (effect, params) in [("rasterize", json!({})), ("stylize.feather", json!({"radius": 2}))] {
        // The flattened document and the group, with a white square from `x` to the right side of the ink.
        let flat = |x: f64| {
            let (mut s, r) = inked("rgb", 100);
            let top = id(&s.execute("shape.rectangle", &json!({"x": x, "y": 50, "width": 150.0 - x, "height": 100})).unwrap());
            s.execute("paint.setFill", &json!({"color": "#ffffff", "ids": [top.0]})).unwrap();
            s.execute("paint.setStroke", &json!({"none": true, "ids": [top.0]})).unwrap();
            s.execute("transparency.set", &json!({"ids": [top.0], "blend": "Difference", "item": null})).unwrap();
            s.execute("select.set", &json!({"ids": [r.0, top.0]})).unwrap();
            let g = id(&s.execute("object.group", &json!({})).unwrap());
            s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [g.0]})).unwrap();
            (flat_for_print(&s.doc().unwrap().doc, &json!({"mode": "separations"})), g)
        };
        let (half, g) = flat(100.0);
        let at = |x: f64| process_and_ink(&half, half.node(g).unwrap(), craft_geom::Point::new(x, 100.0));
        assert_eq!(at(75.0), [255, 255], "{effect}: the ink alone");
        assert_eq!(at(125.0), [0, 0], "{effect}: under the white square");
        // Over all of the ink the square leaves none, and the process colors still print.
        let (covered, g) = flat(50.0);
        let images = images_at(&covered, covered.node(g).unwrap(), CENTER);
        assert!(matches!(images[..], [(None, _, [0, 0, 0, 255])]), "{effect}: {images:?}");
    }
}

/// Overprinting art over the ink in a group that Rasterize or Feather turns into images leaves the
/// ink on its plate, whatever its blending mode, and the ink overprinting process colors leaves
/// those. A white fill whose overprint is discarded knocks the ink out, and a tint of the ink
/// replaces it.
#[test]
fn separations_keep_the_ink_under_overprinting_art_in_a_rasterized_group() {
    for (effect, params) in [("rasterize", json!({})), ("stylize.feather", json!({"radius": 2}))] {
        for (blend, fills, right) in [
            ("Normal", vec![(json!({"color": "#000000"}), true)], [0, 255]),
            // Red inverts the red of the paper white in the process colors.
            ("Difference", vec![(json!({"color": "#ff0000"}), true)], [0, 255]),
            ("Normal", vec![(json!({"color": "#ffffff"}), true)], [255, 0]),
            ("Normal", vec![(json!({"color": "#000000"}), false), (json!({"swatch": "Ink"}), true)], [0, 255]),
            ("Normal", vec![(json!({"swatch": "Ink", "tint": 50}), true)], [255, 128]),
        ] {
            let (mut s, r) = inked("rgb", 100);
            let mut members = vec![r.0];
            for (fill, overprints) in &fills {
                let top = id(&s.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 50, "height": 100})).unwrap());
                s.execute("select.set", &json!({"ids": [top.0]})).unwrap();
                s.execute("paint.setFill", fill).unwrap();
                s.execute("paint.setStroke", &json!({"none": true})).unwrap();
                s.execute("attributes.set", &json!({"overprintFill": overprints})).unwrap();
                s.execute("transparency.set", &json!({"blend": blend, "item": null})).unwrap();
                members.push(top.0);
            }
            s.execute("select.set", &json!({"ids": members})).unwrap();
            let g = id(&s.execute("object.group", &json!({})).unwrap());
            s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [g.0]})).unwrap();
            let flat = flat_for_print(&s.doc().unwrap().doc, &json!({"mode": "separations"}));
            let at = |x: f64| process_and_ink(&flat, flat.node(g).unwrap(), craft_geom::Point::new(x, 100.0));
            assert_eq!(at(75.0), [255, 255], "{effect}, {blend}, {fills:?}: the ink alone");
            let [process, ink] = at(125.0);
            assert!(
                process.abs_diff(right[0]) <= 1 && ink.abs_diff(right[1]) <= 1,
                "{effect}, {blend}, {fills:?}: {process} and {ink} under the art on top"
            );
        }
    }
}

/// The tile of a pattern that visible art and an opacity mask fill with, whose own art is
/// rasterized and then moved: the visible tile keeps its ink, and the mask's is in process colors.
#[test]
fn separations_keep_the_ink_of_a_rasterized_tile_outside_an_opacity_mask() {
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, AppearanceItem, Node, OpacityMask, PatternDef};
    let (mut s, r) = inked("rgb", 100);
    let top = id(&s.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 50, "height": 100})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#ffffff", "ids": [top.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [top.0]})).unwrap();
    s.execute("transparency.set", &json!({"ids": [top.0], "blend": "Difference", "item": null})).unwrap();
    s.execute("select.set", &json!({"ids": [r.0, top.0]})).unwrap();
    let g = id(&s.execute("object.group", &json!({})).unwrap());
    for (effect, params) in [("rasterize", json!({})), ("distort.transform", json!({"moveH": 10}))] {
        s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [g.0]})).unwrap();
    }
    let shown = id(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 200, "height": 200})).unwrap());
    let mut d = (*s.doc().unwrap().doc).clone();
    let art = d.remove(g).unwrap();
    d.patterns.push(PatternDef { tile: craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0), ..PatternDef::new("Tile", vec![art]) });
    let paint = Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::IDENTITY };
    let mut filled = d.node(shown).unwrap().clone();
    filled.id = d.alloc_id();
    filled.appearance = Appearance::basic(paint, Paint::None, 0.0).into();
    let n = d.node_mut(shown).unwrap();
    n.appearance = filled.appearance.clone();
    n.extras_mut().mask = Some(Box::new(OpacityMask::new(filled, true)));

    let flat = flat_for_print(&d, &json!({"mode": "separations"}));
    let tile = |n: &Node| {
        let AppearanceItem::Fill(fill) = &n.appearance.items[0] else { panic!("a fill") };
        let Paint::Pattern { pattern, .. } = &fill.paint else { panic!("a pattern") };
        flat.patterns.iter().find(|p| p.name == *pattern).unwrap().art[0].clone()
    };
    let shown = flat.node(shown).unwrap();
    let at = craft_geom::Point::new(80.0, 100.0);
    assert_eq!(process_and_ink(&flat, &tile(shown), at), [255, 255], "the visible tile");
    assert_eq!(process_and_ink(&flat, &tile(shown), craft_geom::Point::new(130.0, 100.0)), [0, 0], "under the white square");
    let images = images_at(&flat, &tile(&shown.extras().mask.as_ref().unwrap().art), at);
    assert!(images.len() == 1 && images[0].0.is_none(), "the tile in the mask: {images:?}");
}

/// Random in a Transform effect takes its seed from the object's id, so the copy of a symbol that an
/// opacity mask shows moves as the symbol does.
#[test]
fn separations_keep_the_random_transform_of_a_rasterized_symbol_in_an_opacity_mask() {
    use craft_geom::Affine;
    use vectorcraft_doc::{Node, OpacityMask, Symbol};

    let (mut s, r) = inked("rgb", 100);
    s.execute("paint.setFill", &json!({"color": "#ffffff", "ids": [r.0]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "rasterize", "item": null, "ids": [r.0]})).unwrap();
    let transform = json!({"effect": "distort.transform", "params": {"moveH": 80, "random": true}, "item": null, "ids": [r.0]});
    s.execute("effect.apply", &transform).unwrap();
    let masked = id(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 250, "height": 200})).unwrap());
    let mut d = (*s.doc().unwrap().doc).clone();
    let art = d.remove(r).unwrap();
    d.symbols.push(Symbol { name: "Mark".into(), art, dynamic: false });
    let instance = |id, name: &str| Node::new(id, NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
    // The outer mask uses a symbol whose own mask uses the rasterized symbol.
    let mut outer = d.node(masked).unwrap().clone();
    outer.id = d.alloc_id();
    outer.extras_mut().mask = Some(Box::new(OpacityMask::new(instance(d.alloc_id(), "Mark"), true)));
    d.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(outer), dynamic: false });
    let mask = instance(d.alloc_id(), "Outer");
    d.node_mut(masked).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));

    let images_in_mask = |flat: &Document| {
        let definition = |name: &str| &flat.symbols.iter().find(|s| s.name == name).unwrap().art;
        let mask = flat.node(masked).unwrap().extras().mask.as_ref().unwrap();
        let NodeKind::SymbolInstance { symbol, .. } = &mask.art.kind else { panic!("the outer mask shows a symbol") };
        let mask = definition(symbol).extras().mask.as_ref().unwrap();
        let NodeKind::SymbolInstance { symbol, .. } = &mask.art.kind else { panic!("the mask shows a symbol") };
        let mut places = vec![];
        definition(symbol).walk(&mut |n| {
            if let NodeKind::Image(image) = &n.kind {
                places.push(image.xf);
            }
        });
        (symbol.clone(), places)
    };
    let (original, composite) = images_in_mask(&flat_for_print(&d, &json!({"mode": "composite"})));
    let (copy, separated) = images_in_mask(&flat_for_print(&d, &json!({"mode": "separations"})));
    assert_ne!(copy, original);
    assert!(!composite.is_empty(), "the symbol is rasterized");
    assert_eq!(separated, composite, "the mask's image has the same placement in both jobs");
}

/// No plate separates an opacity mask, so the images in its art, and in the symbols and patterns it
/// shows, show them as the canvas does.
#[test]
fn separations_leave_the_images_of_an_opacity_mask_in_process_colors() {
    use vectorcraft_doc::{AppearanceItem, Node, OpacityMask, PatternDef, Symbol};
    let (mut s, r) = inked("rgb", 100);
    let glow = json!({"mode": "difference", "color": "#ffffff", "opacity": 100});
    s.execute("effect.apply", &json!({"effect": "stylize.innerGlow", "params": glow, "ids": [r.0]})).unwrap();
    let masked = id(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 200, "height": 200})).unwrap());
    let mut d = (*s.doc().unwrap().doc).clone();
    let art = Arc::new(d.node(r).unwrap().clone());
    // The mask shows the art itself, and Mark in a pattern.
    let tile = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: craft_geom::Affine::IDENTITY });
    let area = craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0);
    d.patterns.push(PatternDef { tile: area, ..PatternDef::new("Tile", vec![Arc::new(tile)]) });
    let mut filled = d.node(masked).unwrap().clone();
    filled.id = d.alloc_id();
    let paint = vectorcraft_color::Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::IDENTITY };
    filled.appearance = vectorcraft_doc::Appearance::basic(paint, vectorcraft_color::Paint::None, 0.0).into();
    let mask = Node::group(d.alloc_id(), vec![art.clone(), Arc::new(filled)]);
    d.node_mut(masked).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
    d.symbols.push(Symbol { name: "Mark".into(), art, dynamic: false });
    let flat = flat_for_print(&d, &json!({"mode": "separations"}));
    let one_process_image = |n: &Node, what: &str| {
        let images = images_at(&flat, n, CENTER);
        assert!(images.len() == 1 && images[0].0.is_none(), "{what}: {images:?}");
    };
    one_process_image(&flat.node(masked).unwrap().extras().mask.as_ref().unwrap().art, "the mask");
    let symbol = |name: &str| &*flat.symbols.iter().find(|s| s.name == name).unwrap().art;
    // Visible art can use the same symbol, so the mask shows a copy of it.
    let shown = &flat.node(masked).unwrap().extras().mask.as_ref().unwrap().art.children().unwrap()[1];
    let AppearanceItem::Fill(fill) = &shown.appearance.items[0] else { panic!("a fill") };
    let vectorcraft_color::Paint::Pattern { pattern, .. } = &fill.paint else { panic!("a pattern") };
    let tile = &flat.patterns.iter().find(|p| p.name == *pattern).unwrap().art[0];
    let NodeKind::SymbolInstance { symbol: copy, .. } = &tile.kind else { panic!("an instance") };
    assert_ne!(copy, "Mark");
    one_process_image(symbol(copy), "the symbol in the mask");
    assert_eq!(process_and_ink(&flat, symbol("Mark"), CENTER), [255, 255], "the symbol outside it");
    assert_eq!(process_and_ink(&flat, flat.node(r).unwrap(), CENTER), [255, 255], "the object itself");
}

/// Rasterize with the Grayscale or Bitmap colour model makes a grayscale image (#6969): the
/// image says Grayscale, its file holds one gray channel (one bit a pixel for an opaque Bitmap,
/// gray and alpha over a transparent background), in a CMYK document too, and a fill color
/// colorizes it.
#[test]
fn rasterize_to_grayscale_or_bitmap_makes_a_grayscale_image() {
    for mode in ["rgb", "cmyk"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100, "colorMode": mode})).unwrap();
        let r = id(&s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap());
        s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [r.0]})).unwrap();
        s.execute("paint.setStroke", &json!({"none": true, "ids": [r.0]})).unwrap();
        let mut rasterize = |model: &str, background: &str| {
            s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
            let p = json!({"ppi": 72, "colorModel": model, "background": background, "addAround": 5});
            let img = id(&s.execute("object.rasterize", &p).unwrap());
            let info = s.execute("image.info", &json!({"id": img.0})).unwrap();
            let d = &s.doc().unwrap().doc;
            let n = d.node(img).unwrap();
            assert!(n.extras().mask.is_none(), "{mode} {model} {background}: no opacity mask");
            let NodeKind::Image(im) = &n.kind else { panic!("an image") };
            let blob = d.images[&im.key].clone();
            let pixels = craft_image_codecs::decode(&blob.bytes)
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
                .to_luma_alpha8();
            assert_eq!(pixels.dimensions(), (50, 50));
            let at = |x, y| pixels.get_pixel(x, y).0;
            s.execute("edit.undo", &json!({})).unwrap();
            (info["colorMode"].clone(), blob.gray_source(), at(25, 25), at(1, 1))
        };
        let gray = |one_bit, alpha| Some(vectorcraft_doc::GraySource { one_bit, alpha });
        let (info, source, [level, alpha], corner) = rasterize("grayscale", "white");
        assert_eq!((info, source, alpha, corner), (json!("Grayscale"), gray(false, false), 255, [255, 255]), "{mode}");
        if mode == "rgb" {
            assert_eq!(level, 54, "red's Rec. 709 luma");
        } else {
            assert!((1..=254).contains(&level), "the CMYK red's screen color as a gray: {level}");
        }
        assert_eq!(rasterize("grayscale", "transparent"), (json!("Grayscale"), gray(false, true), [level, 255], [255, 0]), "{mode}");
        assert_eq!(rasterize("bitmap", "white"), (json!("Grayscale"), gray(true, false), [0, 255], [255, 255]), "{mode}");
        assert_eq!(rasterize("bitmap", "transparent"), (json!("Grayscale"), gray(false, true), [0, 255], [255, 0]), "{mode}");
        // A fill color colorizes the image, as it does any grayscale image.
        s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
        let img = id(&s.execute("object.rasterize", &json!({"ppi": 72, "colorModel": "grayscale"})).unwrap());
        s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": [img.0]})).unwrap();
        assert!(s.doc().unwrap().doc.node(img).unwrap().extras().colorize.is_some(), "{mode}: colorized");
    }
}

/// The images that Rasterize, Expand Appearance and Flatten Transparency draw declare the resolution
/// they are drawn at, and so do their opacity masks and the images that hold spot inks.
#[test]
fn drawn_images_declare_their_resolution() {
    let declared =
        |d: &Document| -> Vec<Option<(f64, f64)>> { d.images.values().map(|blob| vectorcraft_doc::ppi::resolution(&blob.bytes)).collect() };
    let effect = |id: &str, params: Value| ("effect.apply", json!({"effect": id, "params": params, "item": null}));
    let expand = || ("effect.expandAppearance", json!({}));
    let blur = || effect("blur.gaussian", json!({"radius": 3}));
    let rasterize = |model: &str, background: &str| vec![("object.rasterize", json!({"ppi": 300, "colorModel": model, "background": background}))];
    let flatten = || vec![("transparency.set", json!({"opacity": 50})), ("object.flattenTransparency", json!({"balance": 0, "lineArtPpi": 200}))];
    let extrude = json!({"depth": 20, "render": {"mode": "rendered", "quality": "low"}});
    let own = json!({"useDocumentResolution": false, "resolution": 200});
    let (orange, ink, tint) = (json!({"color": "#ff8800"}), json!({"swatch": "Ink"}), json!({"swatch": "Ink", "tint": 50}));
    // The fill, the commands, the resolution they draw at and the fewest images they make.
    let cases = [
        (&orange, rasterize("document", "transparent"), 300.0, 1),
        (&orange, rasterize("grayscale", "white"), 300.0, 1),
        (&orange, rasterize("bitmap", "white"), 300.0, 1),
        (&orange, rasterize("bitmap", "transparent"), 300.0, 1),
        (&orange, vec![blur(), expand()], 150.0, 1),
        (&orange, vec![effect("stylize.dropShadow", json!({})), expand()], 150.0, 1),
        (&orange, vec![effect("threeD.extrude", extrude), expand()], 150.0, 1),
        (&orange, flatten(), 200.0, 1),
        (&ink, vec![blur(), expand()], 150.0, 1),
        (&ink, flatten(), 200.0, 1),
        // The process colors, the ink and, around a blur, an opacity mask.
        (&tint, vec![blur(), expand()], 150.0, 3),
        (&tint, vec![effect("rasterize", own), expand()], 200.0, 2),
    ];
    for mode in ["rgb", "cmyk"] {
        for (fill, commands, ppi, fewest) in &cases {
            let what = format!("{mode} {fill} {commands:?}");
            let (mut s, _) = inked(mode, 100);
            s.execute(C, &json!({"resolution": 150})).unwrap();
            s.execute("paint.setFill", fill).unwrap();
            for (command, params) in commands {
                s.execute(command, params).unwrap_or_else(|e| panic!("{what}: {e}"));
            }
            let found = declared(&s.doc().unwrap().doc);
            assert!(found.len() >= *fewest, "{what}: {found:?}");
            assert_eq!(found, vec![Some((*ppi, *ppi)); found.len()], "{what}");
        }
    }
    // In a print job with separations, Registration is in an image with plates of its own.
    let (mut s, r) = inked("cmyk", 100);
    s.execute(C, &json!({"resolution": 150})).unwrap();
    s.edit("Fill with Registration", |d, _| {
        d.node_mut(r).unwrap().appearance.set_fill(vectorcraft_color::Paint::registration());
        Ok(())
    })
    .unwrap();
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"radius": 3}, "ids": [r.0]})).unwrap();
    let flat = flat_for_print(&s.doc().unwrap().doc, &json!({"mode": "separations"}));
    let found = declared(&flat);
    assert!(flat.images.values().any(vectorcraft_doc::ImageBlob::is_separated), "{} images, one with plates", found.len());
    assert_eq!(found, vec![Some((150.0, 150.0)); found.len()]);
}

#[test]
fn blending_that_changes_white_uses_a_process_image_without_changing_the_art() {
    use vectorcraft_color::BlendMode;
    for mode in [BlendMode::Screen, BlendMode::Lighten, BlendMode::Overlay, BlendMode::SoftLight, BlendMode::HardLight, BlendMode::ColorDodge] {
        let (mut s, r) = inked("rgb", 100);
        let top = id(&s.execute("shape.rectangle", &json!({"x": 80, "y": 50, "width": 100, "height": 100})).unwrap());
        s.execute("paint.setFill", &json!({"color": "#4080c0", "ids": [top.0]})).unwrap();
        s.execute("paint.setStroke", &json!({"none": true, "ids": [top.0]})).unwrap();
        let mut d = (*s.doc().unwrap().doc).clone();
        d.node_mut(top).unwrap().blend = mode;
        let group = vectorcraft_doc::Node::group(d.alloc_id(), vec![Arc::new(d.node(r).unwrap().clone()), Arc::new(d.node(top).unwrap().clone())]);
        let group_id = group.id;
        let mut group = group;
        group.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
        d.layers = vec![Arc::new(group)];
        let flat = crate::flatten_raster_effects(&d).unwrap();
        let images = images_at(&flat, flat.node(group_id).unwrap(), CENTER);
        assert!(images.len() == 1 && images[0].0.is_none(), "{mode:?}: process fallback");
        let area = craft_geom::Rect::new(0.0, 0.0, 220.0, 200.0);
        // Effect images use export supersampling, rather than the canvas's shape-by-shape edges.
        let opts = vectorcraft_render::RenderOptions { background: Some([255; 4]), skip_templates: true, supersample: true, ..Default::default() };
        let expected = vectorcraft_render::Renderer::new().render_region_with(&d, area, 1.0, &opts).pixels;
        let actual = vectorcraft_render::Renderer::new().render_region(&flat, area, 1.0, true).pixels;
        let off = expected.iter().zip(actual).map(|(a, b)| a.abs_diff(b)).max().unwrap();
        assert!(off <= 3, "{mode:?}: fallback differs by {off}");
    }
}

/// The box of the pixels that the canvas paints at least half opaque, a pixel a point.
fn painted_box(s: &Session) -> craft_geom::Rect {
    let area = craft_geom::Rect::new(0.0, 0.0, 300.0, 300.0);
    let r = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, area, 1.0, false);
    let mut b: Option<craft_geom::Rect> = None;
    for (i, p) in r.pixels.chunks(4).enumerate() {
        if p[3] >= 128 {
            let (x, y) = ((i % 300) as f64, (i / 300) as f64);
            b = craft_geom::union_opt(b, Some(craft_geom::Rect::new(x, y, x + 1.0, y + 1.0)));
        }
    }
    b.expect("painted pixels")
}

/// The farthest a side of `a` lies from the same side of `b`.
fn apart(a: craft_geom::Rect, b: craft_geom::Rect) -> f64 {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().fold(0.0, |most: f64, d| most.max(d.abs()))
}

/// Object › Rasterize, Effect › Rasterize on the canvas and Expand Appearance make an image that
/// holds the brush art of a path that a geometry effect moves, of a clipping path, and of the paths
/// in a blend and in a repeat: each paints the area the art painted before.
#[test]
fn rasterize_holds_brush_art_of_moved_clipping_blended_and_repeated_paths() {
    for what in ["a moved path", "a clip group", "a blend", "a repeat"] {
        let (mut s, n) = nib_art(what);
        let before = painted_box(&s);
        assert!(before.width() > 18.0 && before.height() > 38.0, "{what}: the nib paints, {before:?}");
        s.execute("object.rasterize", &json!({"ids": [n.0], "ppi": 72, "background": "transparent"})).unwrap();
        let after = painted_box(&s);
        assert!(apart(before, after) <= 2.0, "{what}, Object › Rasterize: {after:?}, {before:?} before");

        let (mut s, n) = nib_art(what);
        let params = json!({"useDocumentResolution": false, "resolution": 72, "background": "transparent"});
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": params, "ids": [n.0]})).unwrap();
        let after = painted_box(&s);
        assert!(apart(before, after) <= 2.0, "{what}, Effect › Rasterize: {after:?}, {before:?} before");
        s.execute("effect.expandAppearance", &json!({"ids": [n.0]})).unwrap();
        let after = painted_box(&s);
        assert!(apart(before, after) <= 2.0, "{what}, Expand Appearance: {after:?}, {before:?} before");
    }
}
