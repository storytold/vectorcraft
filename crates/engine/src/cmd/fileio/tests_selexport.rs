//! Exports of objects alone (Export Selection, Export for Screens by selection or by layer, Asset
//! Export, a CSS rule's picture and `selectedOnly`) draw the objects as the canvas draws them: with
//! the clipping paths, opacity masks, effects, opacity and blend modes of the layers and groups that
//! hold them.

use craft_geom::Rect;
use serde_json::{Value, json};

use super::*;

include!("../../tests/support/cmd/fileio/tests_selexport.rs");

/// A symbol instance beside an artboard is in the artboard's own file when the stroke in its art
/// reaches onto the artboard.
#[test]
fn a_file_for_one_artboard_keeps_an_instance_whose_stroke_reaches_it() {
    let mut s = session();
    let kept = |s: &mut Session, x: f64| {
        run(s, "shape.rectangle", json!({"x": x, "y": 100, "width": 60, "height": 40}));
        run(s, "paint.setStroke", json!({"color": "#000000"}));
        run(s, "stroke.set", json!({"weight": 10}));
        run(s, "symbol.new", json!({"name": format!("Box {x}")}));
        let doc = s.doc().unwrap().doc.clone();
        let d = super::save::artboard_doc(&doc, 0, &super::save::DrawnBoxes::of(&doc));
        run(s, "edit.clear", json!({}));
        d.layers.iter().filter_map(|l| l.children()).map(|c| c.len()).sum::<usize>()
    };
    assert_eq!(kept(&mut s, 503.0), 1, "2 pt of the stroke are on the artboard");
    assert_eq!(kept(&mut s, 507.0), 0, "the stroke ends 2 pt beside it");
}

#[test]
fn a_css_picture_of_a_clipped_object_is_clipped() {
    let mut s = session();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    let star = id(&run(&mut s, "shape.star", json!({"cx": 250, "cy": 250, "radius1": 150, "radius2": 70, "points": 5})));
    let circle = id(&run(&mut s, "shape.ellipse", json!({"x": 200, "y": 200, "width": 100, "height": 100})));
    run(&mut s, "object.clippingMask.make", json!({"ids": [circle, star]}));
    let r = run(&mut s, "css.export", json!({"ids": [star], "rasterize": true, "unnamed": true}));
    let css = r["data"].as_str().unwrap();
    assert!(css.contains("width: 100px;") && css.contains("height: 100px;"), "{css}");
    let image = r["images"].as_array().and_then(|i| i.first()).unwrap_or_else(|| panic!("no picture: {r}"));
    let png = b64(image);
    let size = craft_image_codecs::decode(&png)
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
        .dimensions();
    assert_eq!(size, (100, 100), "the picture is cropped to the clip");
    assert!(differing(&png, &canvas(&s, Rect::new(200.0, 200.0, 300.0, 300.0))) < 100, "the picture matches the canvas");
}
