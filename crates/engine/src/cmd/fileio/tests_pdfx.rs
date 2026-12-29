//! `document.exportPdf {standard}` with the PDF/X standards: choosing one sets its version and
//! turns off what it forbids, PDF/X-1a and PDF/X-3 flatten transparency (images with see-through
//! pixels too) before writing, PDF/X-4 keeps it, and passwords are refused.

use serde_json::{Value, json};

use super::*;

include!("../../tests/support/cmd/fileio/tests_pdfx.rs");

/// The art a clip group crops in [`cropped`].
#[derive(Clone, Copy)]
pub(super) enum Art {
    /// A 240 × 160 image, with see-through pixels or without.
    Image { see_through: bool },
    /// A rectangle with a conic gradient fill, which the flattener rasterizes where transparency
    /// reaches it.
    Gradient,
    /// A rectangle with a drop shadow.
    Shadow,
}

/// The part of [`FRAME`] the clipping path of [`cropped`] shows.
pub(super) const CROP: [f64; 4] = [50.0, 50.0, 80.0, 60.0];

/// A `mode` document whose first artboard is `width` wide, with a dark square and, over it, `art`
/// filling [`FRAME`] in a clip group that shows [`CROP`] of it. The square lies inside the frame
/// and outside the crop: only the hidden part of the art covers it. → the session with the clip
/// group selected, and the group's id.
pub(super) fn cropped(mode: &str, width: f64, art: Art) -> (Session, u64) {
    cropped_by(mode, width, art, false)
}

/// [`cropped`], with the art and its clipping path in a clipping layer above the square's layer
/// when `layer`. → the session and the clip group's or the layer's id.
fn cropped_by(mode: &str, width: f64, art: Art, layer: bool) -> (Session, u64) {
    let [x, y, w, h] = FRAME;
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": width, "height": 300, "colorMode": mode}));
    run(&mut s, "shape.rectangle", json!({"x": 180, "y": 90, "width": 60, "height": 60}));
    run(&mut s, "paint.setFill", json!({"color": "#203040"}));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let layer = layer.then(|| run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap());
    let art = match art {
        Art::Image { see_through } => {
            let mut png = vec![];
            {
                let __dyn: image::DynamicImage = (image::RgbaImage::from_fn(240, 160, |x, y| {
                    image::Rgba([200, (x % 256) as u8, (y % 256) as u8, if see_through && x < 60 { 128 } else { 255 }])
                }))
                .into();
                let (__w, __h) = (__dyn.width(), __dyn.height());
                let (__layout, __sample, __raw) = match __dyn {
                    image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
                    image::DynamicImage::ImageLumaA8(b) => {
                        (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw())
                    }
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
                    .map(|__b| png.extend_from_slice(&__b))
            }
            .unwrap();
            let placed =
                run(&mut s, "file.place", json!({"name": "photo.png", "dataBase64": vectorcraft_format::base64_encode(&png), "rect": FRAME}));
            placed["ids"][0].clone()
        }
        Art::Gradient | Art::Shadow => {
            let id = run(&mut s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].clone();
            run(&mut s, "paint.setStroke", json!({"none": true}));
            if matches!(art, Art::Gradient) {
                let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
                run(&mut s, "paint.setFill", json!({"gradient": {"kind": "conic", "stops": stops}}));
            } else {
                run(&mut s, "paint.setFill", json!({"color": "#c04020"}));
                run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "ids": [id]}));
            }
            id
        }
    };
    let [x, y, w, h] = CROP;
    let clip = run(&mut s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].clone();
    let container = if let Some(layer) = layer {
        run(&mut s, "layer.clippingMask.toggle", json!({"id": layer}));
        run(&mut s, "select.set", json!({"ids": [art]}));
        layer
    } else {
        run(&mut s, "select.set", json!({"ids": [art, clip]}));
        run(&mut s, "object.clippingMask.make", json!({}))["id"].as_u64().unwrap()
    };
    let group = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(container)).unwrap();
    assert_eq!(group.clipping_path().map(|path| path.id.0), Some(clip.as_u64().unwrap()), "the crop rectangle became the clipping path");
    (s, container)
}

/// The width and height of what each of `doc`'s images shows: its frame inside the clipping
/// paths around it.
pub(super) fn shown_image_sizes(doc: &vectorcraft_doc::Document) -> Vec<(f64, f64)> {
    use craft_geom::Rect;
    fn visit(n: &vectorcraft_doc::Node, clip: Option<Rect>, out: &mut Vec<(f64, f64)>) {
        let within = |r: Rect| clip.map_or(r, |c| c.intersect(r));
        if let vectorcraft_doc::NodeKind::Image(im) = &n.kind {
            let frame = im.xf.transform_rect_bbox(Rect::new(0.0, 0.0, im.width as f64, im.height as f64));
            let shown = within(frame);
            out.push((shown.width(), shown.height()));
        }
        let clip = if n.clips() { n.visual_bounds().map(within) } else { clip };
        for c in n.children().into_iter().flatten() {
            visit(c, clip, out);
        }
    }
    let mut out = vec![];
    for l in &doc.layers {
        visit(l, None, &mut out);
    }
    out
}

/// Checks that the PDF/X-1a, PDF/X-3 and PDF 1.3 files of `s` (with `extra` options) show all the
/// art the file with transparency shows, and that no image in them shows more than [`CROP`]. Adds
/// what is wrong to `wrong`.
fn check_flat_files(s: &mut Session, extra: &Value, what: &str, wrong: &mut Vec<String>) {
    let reference = drawn(&read_back(s, extra));
    for flat in [json!({"standard": "pdfX1a"}), json!({"standard": "pdfX3"}), json!({"compatibility": "1.3", "preserveEditing": false})] {
        let mut p = flat.clone();
        super::pdf::merge(&mut p, extra);
        let back = read_back(s, &p);
        let lost = lost(&reference, &drawn(&back));
        if lost > 0 {
            wrong.push(format!("{what}, {flat}: {lost} pixels of art went missing"));
        }
        let sizes = shown_image_sizes(&back);
        // An image reaches a pixel past its regions, and a group rasterized whole a point past
        // its visible bounds.
        if sizes.is_empty() || sizes.iter().any(|(w, h)| *w > CROP[2] + 3.0 || *h > CROP[3] + 3.0) {
            wrong.push(format!("{what}, {flat}: the images show {sizes:?}"));
        }
    }
}

/// Art cropped by a clipping path, in a PDF file without transparency: the part of the art the
/// clipping path hides is not rasterized, so art that lies under the hidden part alone still
/// shows. Each case is one way the cropped art comes to be flattened.
#[test]
fn flattening_cropped_art_for_pdfx_keeps_the_art_under_its_hidden_part() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let opaque = Art::Image { see_through: false };
    type Change = fn(&mut Session, u64);
    let cases: [(&str, Art, Change); 9] = [
        ("an image with see-through pixels", Art::Image { see_through: true }, |_, _| {}),
        ("a clip group with opacity", opaque, |s, _| {
            run(s, "transparency.set", json!({"opacity": 80}));
        }),
        ("a clip group with a blend mode", opaque, |s, _| {
            run(s, "transparency.set", json!({"blend": "multiply"}));
        }),
        ("a see-through object over the crop", opaque, |s, _| {
            run(s, "shape.rectangle", json!({"x": 60, "y": 60, "width": 40, "height": 30}));
            run(s, "paint.setFill", json!({"color": "#ffffff"}));
            run(s, "transparency.set", json!({"opacity": 60}));
        }),
        ("a gradient", Art::Gradient, |s, _| {
            run(s, "transparency.set", json!({"opacity": 80}));
        }),
        ("a raster effect", Art::Shadow, |_, _| {}),
        ("a clip group inside a clip group", Art::Image { see_through: true }, |s, group| {
            let outer = run(s, "shape.rectangle", json!({"x": 45, "y": 45, "width": 85, "height": 65}))["id"].clone();
            run(s, "select.set", json!({"ids": [group, outer]}));
            run(s, "object.clippingMask.make", json!({}));
        }),
        ("a clip group inside a group with opacity", opaque, |s, _| {
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"opacity": 80}));
        }),
        ("an even-odd compound clipping path", opaque, |s, group| {
            run(s, "transparency.set", json!({"opacity": 80}));
            let doc = s.doc_mut().unwrap();
            let mut d = (*doc.doc).clone();
            let clip = d.node(vectorcraft_doc::NodeId(group)).unwrap().clipping_path().unwrap().id;
            let mut ring = craft_geom::shapes::rectangle(craft_geom::Rect::new(50.0, 50.0, 130.0, 110.0));
            ring.subpaths.extend(craft_geom::shapes::rectangle(craft_geom::Rect::new(70.0, 65.0, 110.0, 95.0)).subpaths);
            let vectorcraft_doc::NodeKind::Path { path, rule, .. } = &mut d.node_mut(clip).unwrap().kind else {
                panic!("the crop rectangle should be a path");
            };
            (*path, *rule) = (ring, craft_geom::FillRule::EvenOdd);
            doc.doc = d.into();
        }),
    ];
    let mut wrong = vec![];
    for mode in ["cmyk", "rgb"] {
        for (what, art, change) in cases {
            let (mut s, group) = cropped(mode, 400.0, art);
            change(&mut s, group);
            check_flat_files(&mut s, &json!({}), &format!("{mode}: {what}"), &mut wrong);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The same with the Medium and Low Resolution presets, and with a balance of 0, which rasterizes
/// the whole group of the cropped art over the group's visible bounds.
#[test]
fn flattening_cropped_art_for_pdfx_keeps_the_art_under_its_hidden_part_with_each_preset() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut wrong = vec![];
    for extra in [json!({"flattenerPreset": "medium"}), json!({"flattenerPreset": "low"}), json!({"flattener": {"balance": 0}})] {
        for (art, name) in [(Art::Image { see_through: true }, "image"), (Art::Gradient, "gradient")] {
            let (mut s, _) = cropped("cmyk", 400.0, art);
            run(&mut s, "transparency.set", json!({"opacity": 80}));
            check_flat_files(&mut s, &extra, &format!("{name}, {extra}"), &mut wrong);
        }
    }
    // A cropped rectangle with a solid fill, rasterized whole.
    let (mut s, group) = cropped("cmyk", 400.0, Art::Gradient);
    let clip = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(group)).unwrap();
    let mask = clip.clipping_path().unwrap().id;
    let art = clip.children().unwrap().iter().find(|c| c.id != mask).unwrap().id.0;
    run(&mut s, "paint.setFill", json!({"ids": [art], "color": "#c04020"}));
    let group_node = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(group)).unwrap();
    let clipped_art = group_node.children().unwrap().iter().find(|c| c.id != mask).unwrap();
    assert!(matches!(clipped_art.appearance.fill_paint(), vectorcraft_color::Paint::Solid { .. }), "the clipped art has a solid fill");
    run(&mut s, "transparency.set", json!({"ids": [group], "opacity": 80}));
    check_flat_files(&mut s, &json!({"flattener": {"balance": 0}}), "solid fill, balance 0", &mut wrong);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A cropped rectangle with a linear gradient, in a clip group at 80%: the files without
/// transparency print the art the file with transparency prints, the gradient as a gradient with
/// no image, in a CMYK and an RGB document.
#[test]
fn flattening_a_cropped_linear_gradient_for_pdfx_keeps_it_a_gradient() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for mode in ["cmyk", "rgb"] {
        let (mut s, group) = cropped(mode, 400.0, Art::Gradient);
        let group_children = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(group)).unwrap().children().unwrap();
        let (_, mut clipped) = vectorcraft_doc::split_clipping_path(group_children).unwrap();
        let art = clipped.next().unwrap().id.0;
        let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
        run(&mut s, "paint.setFill", json!({"ids": [art], "gradient": {"kind": "linear", "stops": stops}}));
        run(&mut s, "transparency.set", json!({"ids": [group], "opacity": 80}));
        let reference = drawn(&read_back(&mut s, &json!({})));
        for flat in FLAT_FILES {
            let p: Value = serde_json::from_str(flat).unwrap();
            let back = read_back(&mut s, &p);
            assert_eq!(lost(&reference, &drawn(&back)), 0, "{mode}, {flat}: art went missing");
            assert!(shown_image_sizes(&back).is_empty(), "{mode}, {flat}: {:?}", shown_image_sizes(&back));
            let mut gradient_path = false;
            for layer in &back.layers {
                layer.walk(&mut |n| {
                    gradient_path |= matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. })
                        && n.appearance.items.iter().any(|i| i.is_fill() && matches!(i.paint(), vectorcraft_color::Paint::Gradient(_)));
                });
            }
            assert!(gradient_path, "{mode}, {flat}: no gradient-filled path");
        }
    }
}

/// Two overlapping gradients need an image where transparency reaches them; one gradient alone
/// stays a gradient. Only the former adds the gradient rasterization warning.
#[test]
fn pdfx_warns_only_when_flattening_rasterizes_a_gradient() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let warning = crate::cmd::flatten::GRADIENTS_RASTERIZED;
    for overlapping in [true, false] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 100}));
        let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
        if overlapping {
            run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 60}));
            run(&mut s, "paint.setStroke", json!({"none": true}));
            run(&mut s, "paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}}));
        }
        run(&mut s, "shape.rectangle", json!({"x": 40, "y": 30, "width": 60, "height": 60}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        run(&mut s, "paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}}));
        run(&mut s, "transparency.set", json!({"opacity": 50}));
        let (_, warnings) = pdf(&mut s, json!({"standard": "pdfX1a"}));
        assert!(warnings.iter().any(|w| w.contains("flattened")), "overlapping {overlapping}: {warnings:?}");
        assert_eq!(warnings.iter().any(|w| w == warning), overlapping, "overlapping {overlapping}: {warnings:?}");
    }
}

/// The hidden part of cropped art on one artboard lies over the next artboard: that page keeps
/// its art.
#[test]
fn flattening_cropped_art_for_pdfx_keeps_the_next_page_under_its_hidden_part() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    // The crop is on the first artboard, and the square on the second.
    let (mut s, _) = cropped("cmyk", 150.0, Art::Image { see_through: true });
    run(&mut s, "artboard.new", json!({"x": 170, "y": 0, "width": 230, "height": 300}));
    assert_eq!(read_back(&mut s, &json!({"standard": "pdfX1a"})).artboards.len(), 2);
    let mut wrong = vec![];
    check_flat_files(&mut s, &json!({}), "two artboards", &mut wrong);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Art cropped by a clipping layer, over a square in the layer below: the square keeps showing,
/// also with a second square in that layer under both the crop and the hidden part, or with a
/// see-through rectangle over both in a layer above.
#[test]
fn flattening_art_of_a_clipping_layer_for_pdfx_keeps_the_art_under_its_hidden_part() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    type Change = fn(&mut Session, u64);
    let cases: [(&str, Change); 3] = [
        ("alone", |_, _| {}),
        ("over a square under the crop's edge", |s, _| {
            let below = s.doc().unwrap().doc.layers[0].id.0;
            run(s, "layer.setCurrent", json!({"id": below}));
            run(s, "shape.rectangle", json!({"x": 110, "y": 60, "width": 50, "height": 30}));
            run(s, "paint.setFill", json!({"color": "#406020"}));
        }),
        ("under a see-through rectangle over the crop's edge", |s, _| {
            run(s, "layer.new", json!({}));
            run(s, "shape.rectangle", json!({"x": 110, "y": 60, "width": 50, "height": 30}));
            run(s, "paint.setFill", json!({"color": "#406020"}));
            run(s, "transparency.set", json!({"opacity": 60}));
        }),
    ];
    let mut wrong = vec![];
    for mode in ["cmyk", "rgb"] {
        for art in [Art::Image { see_through: true }, Art::Gradient] {
            for (what, change) in cases {
                let (mut s, layer) = cropped_by(mode, 400.0, art, true);
                run(&mut s, "transparency.set", json!({"opacity": 80}));
                change(&mut s, layer);
                check_flat_files(&mut s, &json!({}), &format!("{mode}: a clipping layer {what}"), &mut wrong);
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A PDF/X-1a file holds an opaque image as it is, with a smaller image of the see-through panel over
/// a part of it. Beside the panel it has the colors of a file whose whole image is drawn again, as
/// under a panel over most of it.
#[test]
fn a_flat_pdf_file_keeps_the_image_under_a_see_through_panel() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for mode in ["rgb", "cmyk"] {
        let file = |height: f64, downsample: &str| {
            let (mut s, _) = cropped(mode, 400.0, Art::Image { see_through: false });
            run(&mut s, "shape.rectangle", json!({"x": 60, "y": 55, "width": 60, "height": height}));
            run(&mut s, "paint.setFill", json!({"color": "#ffffff"}));
            run(&mut s, "paint.setStroke", json!({"none": true}));
            run(&mut s, "transparency.set", json!({"opacity": 50}));
            let color = json!({"downsample": downsample, "ppi": 72, "abovePpi": 2400, "compression": "zip"});
            let settings = json!({"standard": "pdfX1a", "compression": {"color": color}});
            let flat = read_back(&mut s, &settings);
            let mut images = vec![];
            flat.walk(|n| {
                if let vectorcraft_doc::NodeKind::Image(im) = &n.kind {
                    images.push((im.width, im.height, n.geometric_bounds().unwrap()));
                }
            });
            assert_eq!(lost(&drawn(&s.doc().unwrap().doc), &drawn(&flat)), 0, "{mode}, {height} pt");
            (images, drawn(&flat))
        };

        let (images, kept) = file(20.0, "none");
        let (redrawn_images, redrawn) = file(45.0, "none");
        // The placed image has 72 ppi and stays below the downsampling threshold.
        let (with_downsampling, _) = file(20.0, "average");

        let [(width, height, _), (.., panel)] = images.as_slice() else { panic!("{mode}: {images:?}") };
        assert_eq!((*width, *height), (240, 160), "{mode}: the pixels of the image");
        assert!(panel.width() < 62.0 && panel.height() < 22.0, "{mode}: only the panel is drawn again: {panel:?}");
        assert_eq!(with_downsampling, images, "{mode}: average downsampling");
        assert_eq!(redrawn_images.len(), 1, "{mode}: {redrawn_images:?}");
        // Beside both panels and in both.
        let shown = [(54, 60), (125, 75), (90, 106), (80, 65)].map(|(x, y)| (kept.pixel(x, y), redrawn.pixel(x, y)));
        for (a, b) in shown {
            let difference = a.iter().zip(&b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(difference <= 3, "{mode}: {shown:?}");
        }
    }
}

/// A PDF 1.3 file that keeps CMYK numbers in another CMYK profile converts an image that carries the
/// document's CMYK profile, but not the image of the see-through panel over it. So that image is
/// drawn again as a whole, and one without a profile, or in a file in the document's profile, stays.
#[test]
fn a_flat_pdf_file_draws_an_image_again_that_it_would_convert_alone() {
    use vectorcraft_color::cms;
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let (own, other) = (cms::active_settings().cmyk, cms::FOGRA52_CMYK.to_string());
    let icc = cms::active().cmyk_icc_bytes().unwrap();
    for (tagged, destination, count) in [(true, &other, 1), (false, &other, 2), (true, &own, 2)] {
        let (mut s, _) = cropped("cmyk", 400.0, Art::Image { see_through: false });
        let inks = vectorcraft_doc::cmyk::Inks::new(240, 160, [200, 30, 0, 10].repeat(240 * 160)).unwrap();
        let blob = vectorcraft_doc::ImageBlob::cmyk_tiff_with_icc(&inks, tagged.then_some(&*icc)).unwrap();
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let keys: Vec<_> = doc.images.keys().cloned().collect();
        let [key] = keys.as_slice() else { panic!("{keys:?}") };
        doc.images.insert(key.clone(), blob);
        run(&mut s, "shape.rectangle", json!({"x": 60, "y": 55, "width": 60, "height": 20}));
        run(&mut s, "paint.setFill", json!({"color": "#ffffff"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        run(&mut s, "transparency.set", json!({"opacity": 50}));
        let color = json!({"downsample": "none", "compression": "zip"});
        let output = json!({"conversion": "preserveNumbers", "destination": destination});

        let flat = read_back(&mut s, &json!({"compatibility": "1.3", "compression": {"color": color}, "output": output}));

        let mut images = 0;
        flat.walk(|n| images += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Image(_))));
        assert_eq!(images, count, "with a profile: {tagged}, {destination}");
    }
}

/// Documents in which no clip group hides art export the same bytes as they did when the
/// flattener rasterized hidden art too.
#[test]
fn flat_pdf_files_of_art_that_no_clip_group_hides_are_unchanged() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    use crate::cmd::flatten::with_clips_ignored as before;
    // Written at one time, so two files differ only by what they draw.
    let bytes = |s: &mut Session, p: &Value| {
        super::pdf::encode_at("document.exportPdf", &s.doc().unwrap().doc, p, Default::default(), Some(1_700_000_000)).unwrap().0
    };
    let files = [
        json!({"standard": "pdfX1a"}),
        json!({"standard": "pdfX3"}),
        json!({"compatibility": "1.3", "preserveEditing": false}),
        json!({"standard": "pdfX1a", "flattener": {"balance": 0}}),
        json!({"standard": "pdfX1a", "flattenerPreset": "low"}),
    ];
    // Transparency without a clip group.
    let mut plain = session();
    // A clip group at 80% whose clipping path is as large as its art, over the edge of a square.
    let mut fitted = Session::new();
    run(&mut fitted, "file.new", json!({"width": 400, "height": 300, "colorMode": "cmyk"}));
    run(&mut fitted, "shape.rectangle", json!({"x": 180, "y": 90, "width": 160, "height": 160}));
    run(&mut fitted, "paint.setFill", json!({"color": "#203040"}));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_fn(240, 160, |x, y| image::Rgba([200, x as u8, y as u8, 255]))).into();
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
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let photo =
        run(&mut fitted, "file.place", json!({"name": "photo.png", "dataBase64": vectorcraft_format::base64_encode(&png), "rect": FRAME}))["ids"][0]
            .clone();
    let [x, y, w, h] = FRAME;
    let clip = run(&mut fitted, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].clone();
    run(&mut fitted, "select.set", json!({"ids": [photo, clip]}));
    run(&mut fitted, "object.clippingMask.make", json!({}));
    run(&mut fitted, "transparency.set", json!({"opacity": 80}));
    // Cropped art that is not flattened: nothing on it is see-through.
    let (mut opaque, _) = cropped("cmyk", 400.0, Art::Image { see_through: false });
    for (what, s) in [("no clip group", &mut plain), ("a clipping path as large as its art", &mut fitted), ("opaque cropped art", &mut opaque)] {
        for p in &files {
            assert!(bytes(s, p) == before(|| bytes(s, p)), "{what}, {p}");
        }
    }
    // Art that a clip group hides is what changes.
    let (mut s, _) = cropped("cmyk", 400.0, Art::Image { see_through: true });
    assert!(bytes(&mut s, &files[0]) != before(|| bytes(&mut s, &files[0])));
}

/// [`cropped_by`]'s clipping layer of a gradient at 80%, with a rectangle in the layer below that
/// crosses the crop's right edge. → the session and the clipping layer's id.
fn clipping_layer_over_a_rectangle(mode: &str) -> (Session, u64) {
    let (mut s, layer) = cropped_by(mode, 400.0, Art::Gradient, true);
    run(&mut s, "transparency.set", json!({"opacity": 80}));
    let below = s.doc().unwrap().doc.layers[0].id.0;
    run(&mut s, "layer.setCurrent", json!({"id": below}));
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 60, "width": 120, "height": 40}));
    run(&mut s, "paint.setFill", json!({"color": "#406020"}));
    (s, layer)
}

/// A clipping layer over a layer that doesn't print, and a clipping layer that doesn't print
/// over one that does: the files without transparency print what the file with transparency
/// prints, and nothing of the layer that doesn't print.
#[test]
fn flattening_for_pdfx_leaves_out_the_layers_that_do_not_print() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut wrong = vec![];
    for mode in ["cmyk", "rgb"] {
        for clipping_layer_prints in [true, false] {
            let (mut s, layer) = clipping_layer_over_a_rectangle(mode);
            let below = s.doc().unwrap().doc.layers[0].id.0;
            let off = if clipping_layer_prints { below } else { layer };
            run(&mut s, "layer.setProps", json!({"id": off, "printable": false}));
            let reference = drawn(&read_back(&mut s, &json!({})));
            for flat in FLAT_FILES {
                let back = drawn(&read_back(&mut s, &serde_json::from_str(flat).unwrap()));
                let (lost, gained) = (lost(&reference, &back), lost(&back, &reference));
                if lost + gained > 0 {
                    wrong.push(format!("{mode}, clipping layer prints: {clipping_layer_prints}, {flat}: {lost} pixels lost, {gained} gained"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A clipping layer whose clipping path has a fill: the files without transparency show the art
/// over the fill, not the fill over the art.
#[test]
fn flattening_for_pdfx_keeps_the_art_of_a_clipping_layer_over_its_clipping_path_fill() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut wrong = vec![];
    for mode in ["cmyk", "rgb"] {
        let (mut s, layer) = clipping_layer_over_a_rectangle(mode);
        let clip = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(layer)).unwrap().clipping_path().unwrap().id.0;
        run(&mut s, "paint.setFill", json!({"ids": [clip], "color": "#ffdd00"}));
        let reference = drawn(&read_back(&mut s, &json!({})));
        for flat in FLAT_FILES {
            let back = drawn(&read_back(&mut s, &serde_json::from_str(flat).unwrap()));
            // PDF/X-1a converts an RGB document's colors to CMYK.
            let converted = mode == "rgb" && flat.contains("pdfX1a");
            let (lost, differ) = (lost(&reference, &back), if converted { 0 } else { differ(&reference, &back) });
            if lost > 0 || differ > 100 {
                wrong.push(format!("{mode}, {flat}: {lost} pixels of art lost, {differ} pixels differ"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// PDF 1.4 keeps the top layer's opacity with type outlined or kept as text. The flattened copy
/// has an opaque layer and no live type.
#[test]
fn pdf_1_4_keeps_the_opacity_of_a_top_layer_that_the_flattener_flattens() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    let layer1 = s.doc().unwrap().doc.layers[0].id.0;
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 80}));
    run(&mut s, "text.create", json!({"x": 10, "y": 150, "text": "Hi", "size": 24, "font": "Source Sans 3", "parent": layer1}));
    run(&mut s, "transparency.set", json!({"ids": [layer1], "opacity": 60}));

    let (text, warnings) = pdf(&mut s, json!({"compatibility": "1.4", "preserveEditing": false, "advanced": {"outlineText": true}}));
    assert!(text.replace(' ', "").contains("/ca0.6"), "the file keeps the opacity");
    assert!(!warnings.iter().any(|w| w.contains("flattened")), "{warnings:?}");
    // Real type is written in an embedded font with a map to its characters.
    let has_font = |pdf: &str| pdf.contains("/ToUnicode");
    assert!(!has_font(&text), "outlined type needs no font");
    let (live, _) = pdf(&mut s, json!({"compatibility": "1.4", "preserveEditing": false, "advanced": {"outlineText": false}}));
    assert!(has_font(&live), "live type uses a font");
    assert!(live.replace(' ', "").contains("/ca0.6"), "the file with live type keeps the opacity");

    let o = crate::cmd::FlattenOptions { text_to_outlines: true, ..Default::default() };
    let doc = &s.doc().unwrap().doc;
    let flat = crate::cmd::flatten::flatten_expanded(doc, &o).unwrap().expect("the layer is flattened");
    assert_eq!(flat.layers.len(), 1);
    assert_eq!(flat.layers[0].opacity, 1.0);
    assert!(!flat.layers[0].shows_transparency());
    assert_eq!(doc.layers[0].opacity, 0.6);
    let is_type = |n: &vectorcraft_doc::Node| matches!(n.kind, vectorcraft_doc::NodeKind::Text(_));
    assert!(!flat.any_node(is_type));
    assert!(doc.layers[0].children().unwrap().iter().any(|n| is_type(n)));
}
