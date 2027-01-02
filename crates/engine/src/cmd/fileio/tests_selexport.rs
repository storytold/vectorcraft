//! Exports of objects alone (Export Selection, Export for Screens by selection or by layer, Asset
//! Export, a CSS rule's picture and `selectedOnly`) draw the objects as the canvas draws them: with
//! the clipping paths, opacity masks, effects, opacity and blend modes of the layers and groups that
//! hold them.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use super::export::export_crop;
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
fn members_of_a_clip_group_are_cropped_to_what_its_outline_shows_of_them() {
    let mut s = session();
    let shown = dot(&mut s, (90.0, 90.0));
    // In the circle's bounding box, but outside the circle.
    let hidden = dot(&mut s, (2.0, 2.0));
    // The circle shows the end of this bar, from x 56.4.
    let bar = id(&run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 10})));
    let circle = id(&run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 200, "height": 200})));
    run(&mut s, "object.clippingMask.make", json!({"ids": [circle, bar, hidden, shown]}));

    let of_shown = Rect::new(90.0, 90.0, 100.0, 100.0);
    assert_crop(crop(&mut s, &[shown]), of_shown);
    assert_crop(crop(&mut s, &[hidden, shown]), of_shown);
    assert_crop(crop(&mut s, &[bar]), Rect::new(56.4, 0.0, 100.0, 10.0));

    // Export for Screens writes no file for the hidden object.
    run(&mut s, "select.set", json!({"ids": [hidden, shown]}));
    let r = run(&mut s, "document.exportForScreens", json!({"selection": "each", "formats": [{"format": "png"}]}));
    assert_eq!(r["files"].as_array().map(Vec::len), Some(1), "{r}");
    run(&mut s, "select.set", json!({"ids": [hidden]}));
    let e = s.execute("document.exportSelection", &json!({"format": "png"})).unwrap_err().to_string();
    assert!(e.contains("select something to export"), "{e}");

    // The boxes of CSS rules are the crops of their objects.
    let doc = &s.doc().unwrap().doc;
    let drawn = doc.without_template_sublayers();
    let crops = ObjectCrops::new(doc, &drawn);
    for id in [shown, hidden, bar] {
        assert_eq!(crops.get(NodeId(id), false).map(|(crop, _)| crop), export_crop(doc, &[NodeId(id)]), "{id}");
    }
    assert_eq!(crops.get(NodeId(hidden), false), None);
}

/// An arm of the clip that reaches into the object's box by less than a hair doesn't widen its crop.
#[test]
fn a_clip_arm_along_the_edge_of_a_member_adds_nothing_to_its_crop() {
    let mut s = session();
    let bar = id(&run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 10})));
    run(&mut s, "paint.setStroke", json!({"none": true}));
    // The clip shows the bar up to x 40; its arm to x 100 ends 0.005 pt below the bar's top edge.
    let clip = id(&run(&mut s, "path.create", json!({"d": "M0 -20 L100 -20 L100 0.005 L40 0.005 L40 30 L0 30 Z"})));
    run(&mut s, "object.clippingMask.make", json!({"ids": [clip, bar]}));
    let doc = &s.doc().unwrap().doc;
    assert_crop(export_crop(doc, &[NodeId(bar)]).unwrap(), Rect::new(0.0, 0.0, 40.0, 10.0));
}

/// A path of a compound clipping path keeps the clip it is part of.
#[test]
fn a_path_of_a_compound_clipping_path_keeps_the_whole_clip() {
    let mut s = session();
    let member = dot(&mut s, (20.0, 20.0));
    let mut square = |x: f64| id(&run(&mut s, "shape.rectangle", json!({"x": x, "y": 0, "width": 50, "height": 50})));
    let (left, right) = (square(0.0), square(100.0));
    run(&mut s, "select.set", json!({"ids": [left, right]}));
    let clip = id(&run(&mut s, "object.compoundPath.make", json!({})));
    run(&mut s, "object.clippingMask.make", json!({"ids": [clip, member]}));
    let doc = &s.doc().unwrap().doc;
    assert_crop(export_crop(doc, &[NodeId(member)]).unwrap(), Rect::new(20.0, 20.0, 30.0, 30.0));
    assert!(export_crop(doc, &[NodeId(left)]).is_some(), "the path clips, so it is an export of its clip");
}

#[test]
fn a_clipping_path_that_paints_or_is_selected_keeps_the_whole_clip() {
    let mut s = session();
    let member = dot(&mut s, (90.0, 90.0));
    let circle = id(&run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 200, "height": 200})));
    run(&mut s, "object.clippingMask.make", json!({"ids": [circle, member]}));
    let whole = Rect::new(0.0, 0.0, 200.0, 200.0);
    assert_crop(crop(&mut s, &[member]), Rect::new(90.0, 90.0, 100.0, 100.0));
    let doc = &s.doc().unwrap().doc;
    assert_crop(export_crop(doc, &[NodeId(circle), NodeId(member)]).unwrap(), whole);

    run(&mut s, "select.set", json!({"ids": [circle]}));
    run(&mut s, "paint.setFill", json!({"color": "#0000ff"}));
    assert_crop(crop(&mut s, &[member]), whole);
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
