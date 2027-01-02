//! EPS export through the commands: the art's bounds or one file per artboard, flattened
//! transparency, previews, colours, options and the document the file carries.

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeId, NodeKind};

use super::*;

include!("../../tests/support/cmd/fileio/tests_eps.rs");

/// The bounding box of type with a 10 pt stroke ends half the weight past its letters: room for the
/// longest miter the stroke allows is not in it. Export Selection crops to the same art.
#[test]
fn the_bounding_box_of_stroked_type_ends_at_its_strokes() {
    let mut s = session(400.0, 300.0, 1);
    let id = s.execute("text.create", &json!({"x": 60, "y": 150, "text": "HOME", "size": 60})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setStyle", &json!({"ids": [id], "style": "Bold"})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let rect = |v: &[f64]| craft_geom::Rect::new(v[0], v[1], v[2], v[3]);
    let boxes = |s: &mut Session| {
        let r = s.execute("document.exportEps", &json!({"previewFormat": "none"})).unwrap();
        let eps: Vec<f64> = dsc(&postscript(&b64(&r)), "BoundingBox").unwrap().split(' ').map(|v| v.parse().unwrap()).collect();
        let r = s.execute("document.exportSelection", &json!({"format": "png"})).unwrap();
        let b: Vec<f64> = r["bounds"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
        [rect(&eps), craft_geom::Rect::new(b[0], b[1], b[0] + b[2], b[1] + b[3])]
    };
    let letters = boxes(&mut s);
    s.execute("text.setStyle", &json!({"ids": [id], "stroke": "#000000", "strokeWidth": 10})).unwrap();
    // The sides of a bounding box are whole points.
    let (half, rounding) = (5.0, 1.5);
    for (what, (letters, stroked)) in ["EPS", "Export Selection"].into_iter().zip(letters.into_iter().zip(boxes(&mut s))) {
        let (least, most) = (letters.inflate(half - rounding, half - rounding), letters.inflate(half + rounding, half + rounding));
        assert!(stroked.contains_rect(least) && most.contains_rect(stroked), "{what}: {letters:?} became {stroked:?}");
    }
}

/// A gradient whose end stop is half transparent is written as a smooth shading of the colors it
/// shows over white, with no image, under the default preset and under High Resolution.
#[test]
fn a_gradient_with_a_transparent_stop_is_written_as_a_gradient() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for preset in ["medium", "high"] {
        let mut s = session(400.0, 200.0, 1);
        gradient_rect(&mut s, 50);
        let (bytes, code, w) = flat_eps(&mut s, preset);
        assert!(code.contains("shfill") && !code.contains("/ImageType"), "{preset}: {code}");
        assert!(!w.iter().any(|w| w == crate::cmd::flatten::GRADIENTS_RASTERIZED), "{preset}: {w:?}");
        let (off, at) = printed_difference(&s, &bytes, craft_geom::Rect::new(24.0, 24.0, 316.0, 176.0), |_, _| false);
        assert!(off <= 3, "{preset}: the file prints colors {off}/255 off at {at:?}");
    }
}

/// An opaque gradient under a half-transparent white circle is written as two smooth shadings, one
/// outside the circle and one of the lighter colors inside it, with no image.
#[test]
fn a_gradient_under_a_transparent_object_is_written_as_gradients() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session(400.0, 200.0, 1);
    gradient_rect(&mut s, 100);
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 120, "y": 50, "width": 100, "height": 100})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let (bytes, code, w) = flat_eps(&mut s, "medium");
    assert!(!code.contains("/ImageType") && code.matches("shfill").count() >= 2, "{code}");
    assert!(!w.iter().any(|w| w == crate::cmd::flatten::GRADIENTS_RASTERIZED), "{w:?}");
    // Pixels the circle's edge crosses are drawn by both regions, each anti-aliased.
    let edge = |x: f64, y: f64| ((x - 170.0).hypot(y - 100.0) - 50.0).abs() < 2.0;
    let (off, at) = printed_difference(&s, &bytes, craft_geom::Rect::new(24.0, 24.0, 316.0, 176.0), edge);
    assert!(off <= 3, "the file prints colors {off}/255 off at {at:?}");
}

/// Where two gradients meet transparency the color depends on both, so that part is still an
/// image, and the export says gradients went into images.
#[test]
fn overlapping_gradients_with_transparency_are_still_an_image_with_a_warning() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session(400.0, 200.0, 1);
    gradient_rect(&mut s, 100);
    let top = gradient_rect(&mut s, 100);
    s.execute("object.move", &json!({"ids": [top], "dx": 60, "dy": 0})).unwrap();
    s.execute("transparency.set", &json!({"ids": [top], "opacity": 50})).unwrap();
    let (_, code, w) = flat_eps(&mut s, "high");
    assert!(code.contains("/ImageType"), "{code}");
    assert!(w.iter().any(|w| w == crate::cmd::flatten::GRADIENTS_RASTERIZED), "{w:?}");
    // A gradient with a drop shadow is drawn as pixels with its shadow: the warning says so too.
    let mut s = session(400.0, 200.0, 1);
    let g = gradient_rect(&mut s, 100);
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [g]})).unwrap();
    let (_, code, w) = flat_eps(&mut s, "high");
    assert!(code.contains("/ImageType"), "{code}");
    assert!(w.iter().any(|w| w == crate::cmd::flatten::GRADIENTS_RASTERIZED), "{w:?}");
}

/// A hidden gradient inside a shadowed group adds no gradient rasterization warning.
#[test]
fn hidden_gradients_in_a_shadowed_group_give_no_gradient_warning() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session(400.0, 200.0, 1);
    let hidden = gradient_rect(&mut s, 100);
    let solid = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 300, "height": 160})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [solid], "color": "#ff0000"})).unwrap();
    let group = s.execute("object.group", &json!({"ids": [hidden, solid]})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.hide", &json!({"ids": [hidden]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [group]})).unwrap();
    let (_, code, w) = flat_eps(&mut s, "high");
    assert!(code.contains("/ImageType"), "{code}");
    assert!(!w.iter().any(|w| w == crate::cmd::flatten::GRADIENTS_RASTERIZED), "{w:?}");
}

#[test]
fn wholly_clipped_gradients_give_no_warning_when_everything_is_rasterized() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session(400.0, 200.0, 1);
    let gradient = gradient_rect(&mut s, 100);
    s.execute("object.move", &json!({"ids": [gradient], "dx": 100, "dy": 0})).unwrap();
    let solid = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [solid], "color": "#ff0000"})).unwrap();
    let clip = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    let group = s.execute("object.clippingMask.make", &json!({"ids": [gradient, solid, clip]})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [group], "opacity": 50})).unwrap();
    let out = s.execute("document.exportEps", &json!({"previewFormat": "none", "flattener": {"balance": 0, "clipComplexRegions": false}})).unwrap();
    let w = warnings(&out);
    assert!(postscript(&b64(&out)).contains("/ImageType"));
    assert!(!w.iter().any(|w| w == crate::cmd::flatten::GRADIENTS_RASTERIZED), "{w:?}");
}

/// A picture cropped by a clipping path, in a clip group at 80%, over a square that only the
/// hidden part of the picture covers: the file prints the square, and its image is as large as
/// the crop, with the default preset (a rectangle of image) and with High Resolution (an image
/// clipped to its regions).
#[test]
fn flattening_cropped_art_keeps_the_art_under_its_hidden_part() {
    use super::tests_pdfx::{Art, CROP, cropped, drawn, lost, shown_image_sizes};
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for preset in ["medium", "high"] {
        let (mut s, _) = cropped("rgb", 400.0, Art::Image { see_through: false });
        s.execute("transparency.set", &json!({"opacity": 80})).unwrap();
        let canvas = drawn(&s.doc().unwrap().doc);
        let opts = json!({"artboards": [0], "flattenerPreset": preset, "previewFormat": "none", "thumbnails": false});
        let r = s.execute("document.exportEps", &opts).unwrap();
        // What the file prints, not the document it carries.
        let back = vectorcraft_eps::import_with(&b64(&r), false).unwrap().document;
        assert_eq!(lost(&canvas, &drawn(&back)), 0, "{preset}: art went missing");
        let sizes = shown_image_sizes(&back);
        assert!(!sizes.is_empty() && sizes.iter().all(|(w, h)| *w <= CROP[2] + 1.0 && *h <= CROP[3] + 1.0), "{preset}: the images show {sizes:?}");
    }
}

/// Art that only the fill of its layer paints stays under a half-opaque object of the same layer or
/// of the layer above, and shows through it.
#[test]
fn a_half_opaque_object_over_art_painted_by_its_layer_keeps_that_art() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for layer_above in [false, true] {
        let mut s = session(400.0, 200.0, 1);
        unpainted_rect(&mut s, [20.0, 20.0, 60.0, 120.0]);
        filled_rect(&mut s, [40.0, 40.0, 120.0, 60.0], "#dc1428");
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut above = vectorcraft_doc::Node::layer(doc.alloc_id(), "Above", vectorcraft_doc::LayerColor::Preset(1));
        let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
        let yellow = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 221, 0));
        let mut fill = vectorcraft_doc::Appearance::basic(yellow, vectorcraft_color::Paint::None, 0.0);
        fill.set_contents_at(1);
        layer.appearance = fill.into();
        let members = layer.children_mut().unwrap();
        std::sync::Arc::make_mut(members.last_mut().unwrap()).opacity = 0.5;
        if layer_above {
            *above.children_mut().unwrap() = vec![members.pop().unwrap()];
            doc.layers.push(std::sync::Arc::new(above));
        }
        let (bytes, _, w) = flat_eps(&mut s, "medium");
        assert!(image_notes(&w).0, "layer above {layer_above}: {w:?}");
        for area in [[22.0, 22.0, 38.0, 138.0], [44.0, 44.0, 76.0, 96.0]] {
            let (off, at) = printed_difference(&s, &bytes, craft_geom::Rect::new(area[0], area[1], area[2], area[3]), |_, _| false);
            assert!(off <= 6, "layer above {layer_above}: the file prints colors {off}/255 off at {at:?}");
        }
    }
}

/// The flattener preset of a PostScript job flattens an image with see-through pixels with the art
/// under it, one with only clear pixels at Level 2 alone. A PDF job keeps both images.
#[test]
fn postscript_printing_flattens_a_see_through_image_over_art() {
    use crate::cmd::printadvanced::{JobFormat, PreparedNotes, prepare_noting};
    use vectorcraft_eps::Level;
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let fading = red_png(120, 60, fade);
    let clear = red_png(120, 60, |x| if x < 60 { 255 } else { 0 });
    for (name, png, level, flattened) in [
        ("fading", &fading, Some(Level::Three), true),
        ("fading", &fading, Some(Level::Two), true),
        ("fading", &fading, None, false),
        ("clear", &clear, Some(Level::Three), false),
        ("clear", &clear, Some(Level::Two), true),
        ("clear", &clear, None, false),
    ] {
        let mut s = session(400.0, 200.0, 1);
        let image = image_over_yellow(&mut s, png, [20.0, 20.0, 200.0, 120.0]);
        let doc = &s.doc().unwrap().doc;
        let vectorcraft_doc::NodeKind::Image(placed) = &doc.node(vectorcraft_doc::NodeId(image)).unwrap().kind else { panic!("the placed image") };
        let set = serde_json::from_value(json!({"advanced": {"flattenerPreset": "medium"}})).unwrap();
        let mut notes = PreparedNotes::default();
        let format = level.map_or(JobFormat::Pdf(Default::default()), JobFormat::PostScript);
        let prepared = prepare_noting("file.print", doc, &set, &[], false, format, &mut notes).unwrap().unwrap();
        let kept = prepared.any_node(|n| matches!(&n.kind, vectorcraft_doc::NodeKind::Image(im) if im.key == placed.key));
        assert_eq!((kept, notes.transparency_flattened), (!flattened, flattened), "{name}, {level:?}");
    }
}

/// `file.print` to PostScript takes the language level into account and says when an image was
/// flattened. An image over bare paper is written over white with its own pixels.
#[test]
fn a_postscript_job_says_when_a_see_through_image_is_flattened() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let fading = red_png(120, 60, fade);
    let clear = red_png(120, 60, |x| if x < 60 { 255 } else { 0 });
    let over = [20.0, 20.0, 200.0, 120.0];
    let beside = [220.0, 20.0, 40.0, 40.0];
    for (png, under, level, expected) in [
        (&fading, over, 3, (true, false)),
        (&fading, over, 2, (true, false)),
        (&fading, beside, 3, (false, true)),
        (&clear, over, 3, (false, false)),
        (&clear, over, 2, (true, false)),
    ] {
        let mut s = session(400.0, 200.0, 1);
        image_over_yellow(&mut s, png, under);
        let r = s.execute("file.print", &json!({"format": "postscript", "level": level})).unwrap();
        assert_eq!(image_notes(&warnings(&r)), expected, "level {level}, {under:?}: {r}");
    }
}

/// A PostScript job reports a flattened image for a pattern fill whose tile image is see-through,
/// also for a scaled fill whose tile holds a symbol instance too, which is not expanded. It reports none
/// for a fill in a layer at 0% opacity or off the printed artboard.
#[test]
fn a_postscript_job_reports_pattern_tile_images_only_when_the_fill_is_flattened() {
    use crate::cmd::printadvanced::{JobFormat, PreparedNotes, prepare_noting};
    use vectorcraft_doc::{Node, NodeId, NodeKind};
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let tile = vectorcraft_format::base64_encode(&red_png(32, 32, |_| 100));
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="400" height="200" viewBox="0 0 400 200"><defs><pattern id="p" patternUnits="userSpaceOnUse" width="32" height="32"><image width="32" height="32" xlink:href="data:image/png;base64,{tile}"/></pattern></defs><rect x="32" y="32" width="128" height="96" fill="url(#p)"/></svg>"##
    );
    for (symbol, opacity, away, reported) in
        [(false, 1.0, false, true), (true, 1.0, false, true), (false, 0.0, false, false), (false, 1.0, true, false)]
    {
        let mut s = Session::new();
        s.execute("document.open", &json!({"name": "p.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())})).unwrap();
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut shape = None;
        doc.walk(|n| {
            if matches!(n.appearance.fill_paint(), vectorcraft_color::Paint::Pattern { .. }) {
                shape = Some(n.id);
            }
        });
        let shape = doc.node_mut(shape.expect("the filled shape")).unwrap();
        let vectorcraft_color::Paint::Pattern { pattern, .. } = shape.appearance.fill_paint() else { panic!("the pattern fill") };
        shape.appearance.set_fill(vectorcraft_color::Paint::Pattern { pattern, xf: kurbo::Affine::scale(2.0) });
        if symbol {
            let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Default::default() });
            doc.patterns[0].art.push(std::sync::Arc::new(instance));
        }
        for layer in &mut doc.layers {
            std::sync::Arc::make_mut(layer).opacity = opacity;
        }
        if away {
            let at = doc.artboards[0].rect;
            doc.artboards[0].rect = craft_geom::Rect::new(at.x0 + 1000.0, at.y0, at.x1 + 1000.0, at.y1);
            // An opaque square on the artboard shares the layer.
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(at.x0 + 1020.0, at.y0 + 20.0, at.x0 + 1040.0, at.y0 + 40.0));
            let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
            let look = vectorcraft_doc::Appearance::basic(black, vectorcraft_color::Paint::None, 0.0);
            let square = Node::path(doc.alloc_id(), square, look);
            std::sync::Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(std::sync::Arc::new(square));
        }
        let set = serde_json::from_value(json!({"advanced": {"flattenerPreset": "medium"}})).unwrap();
        let mut notes = PreparedNotes::default();
        prepare_noting("file.print", doc, &set, &[], false, JobFormat::PostScript(vectorcraft_eps::Level::Three), &mut notes).unwrap();
        assert_eq!(notes.transparency_flattened, reported, "symbol {symbol}, layer opacity {opacity}, off the artboard {away}");
    }
}

fn with_a_see_through_pattern_tile(shape: &str) -> vectorcraft_doc::Document {
    let tile = vectorcraft_format::base64_encode(&red_png(32, 32, |_| 100));
    let svg = format!(
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="400" height="200">"#,
            r#"<defs><pattern id="p" patternUnits="userSpaceOnUse" width="32" height="32">"#,
            r#"<image width="32" height="32" xlink:href="data:image/png;base64,{}"/></pattern></defs>"#,
            "{}</svg>",
        ),
        tile, shape
    );
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "pattern.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())})).unwrap();
    (*s.doc().unwrap().doc).clone()
}

fn repeat_with_a_see_through_pattern_tile() -> vectorcraft_doc::Document {
    use std::sync::Arc;
    use vectorcraft_doc::{Node, NodeKind, RepeatKind, RepeatSpec};

    let mut doc = with_a_see_through_pattern_tile(r##"<rect x="32" y="32" width="128" height="96" fill="url(#p)"/>"##);
    let mut shape = None;
    doc.walk(|n| {
        if matches!(n.appearance.fill_paint(), vectorcraft_color::Paint::Pattern { .. }) {
            shape = Some(n.id);
        }
    });
    let id = shape.expect("the filled shape");
    let mut source = doc.node(id).unwrap().clone();
    source.id = doc.alloc_id();
    let mut repeat = RepeatSpec::grid(vec![Arc::new(source)], 192.0, 0.0);
    if let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind {
        (*rows, *cols) = (1, 2);
    }
    *doc.node_mut(id).unwrap() = Node::new(id, NodeKind::Repeat(repeat));
    doc
}

#[test]
fn postscript_pattern_fill_only_warns_where_the_triangle_prints() {
    use crate::cmd::printadvanced::{JobFormat, PreparedNotes, prepare_noting};
    use craft_geom::Rect;

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut doc = with_a_see_through_pattern_tile(r##"<path d="M32 32H160L32 128Z" fill="url(#p)"/>"##);
    let set = serde_json::from_value(json!({"advanced": {"flattenerPreset": "medium"}})).unwrap();
    for (sheet, expected) in [(Rect::new(44.0, 44.0, 60.0, 60.0), true), (Rect::new(124.0, 96.0, 144.0, 116.0), false)] {
        doc.artboards[0].rect = sheet;
        let mut notes = PreparedNotes::default();
        prepare_noting("file.print", &doc, &set, &[], false, JobFormat::PostScript(vectorcraft_eps::Level::Three), &mut notes).unwrap();
        assert_eq!(notes.transparency_flattened, expected, "{sheet:?}");
    }
}

#[test]
fn a_postscript_job_reports_a_pattern_tile_on_a_repeat_copy() {
    use crate::cmd::printadvanced::{JobFormat, PreparedNotes, prepare_noting};

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut doc = repeat_with_a_see_through_pattern_tile();
    doc.artboards[0].rect = craft_geom::Rect::new(320.0, 0.0, 520.0, 200.0);
    let set = serde_json::from_value(json!({"advanced": {"flattenerPreset": "medium"}})).unwrap();
    let mut notes = PreparedNotes::default();
    prepare_noting("file.print", &doc, &set, &[], false, JobFormat::PostScript(vectorcraft_eps::Level::Three), &mut notes).unwrap();
    assert!(notes.transparency_flattened);
}

#[test]
fn a_postscript_job_reports_a_pattern_tile_where_the_group_effect_moves_it() {
    use std::sync::Arc;

    use crate::cmd::flatten::{FlattenOptions, OverWhite, flatten_document_noting_undecoded};
    use crate::cmd::printadvanced::{JobFormat, PreparedNotes, prepare_noting};
    use craft_geom::Rect;
    use vectorcraft_doc::{Effect, Node};

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut doc = with_a_see_through_pattern_tile(r##"<rect x="32" y="32" width="128" height="96" fill="url(#p)"/>"##);
    let id = doc.alloc_id();
    let children = Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap();
    let mut group = Node::group(id, std::mem::take(children));
    group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 224}), visible: true });
    children.push(Arc::new(group));
    let set = serde_json::from_value(json!({"advanced": {"flattenerPreset": "medium"}})).unwrap();
    let options = FlattenOptions { over_white: Some(OverWhite::of(&doc, true).unwrap()), ..FlattenOptions::default() };
    for (sheet, expected) in [(Rect::new(16.0, 16.0, 176.0, 144.0), false), (Rect::new(240.0, 16.0, 400.0, 144.0), true)] {
        doc.artboards[0].rect = sheet;
        // Check the live effect before print preparation bakes it.
        let (_, live_notes) = flatten_document_noting_undecoded(&doc, &options, Some(&[sheet]), None).unwrap();
        assert_eq!(live_notes.flattened_on_pages, expected, "{sheet:?}");
        let mut notes = PreparedNotes::default();
        prepare_noting("file.print", &doc, &set, &[], false, JobFormat::PostScript(vectorcraft_eps::Level::Three), &mut notes).unwrap();
        assert_eq!(notes.transparency_flattened, expected, "{sheet:?}");
    }
}

#[test]
fn postscript_flattened_art_can_be_checked_on_new_sheets() {
    use crate::cmd::flatten::{FlattenOptions, FlattenedArt, OverWhite, flatten_document_noting_undecoded};
    use craft_geom::Rect;

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let doc = repeat_with_a_see_through_pattern_tile();
    let options = FlattenOptions { over_white: Some(OverWhite::of(&doc, true).unwrap()), ..FlattenOptions::default() };
    let before = [Rect::new(600.0, 0.0, 800.0, 200.0)];
    let after = [Rect::new(320.0, 0.0, 520.0, 200.0)];
    let mut art = FlattenedArt::default();
    let (_, notes) = flatten_document_noting_undecoded(&doc, &options, Some(&before), Some(&mut art)).unwrap();
    assert!(notes.flattened);
    assert!(!notes.flattened_on_pages);
    assert!(!notes.undecoded_anywhere);
    assert!(!art.shows_on(Some(&before)));
    assert!(art.shows_on(Some(&after)));
}

/// 1,100 bars across a 551 × 551 pt artboard and 1,100 down it, the latter at 50% opacity, under a
/// small image that fades out. They have more pairs of edges with overlapping bounds than an
/// arrangement is built from, so the art becomes one image. With pixels written white, that image is
/// clipped to outlines that cannot be intersected either. A second artboard is empty.
fn fading_image_over_crossing_bars() -> Session {
    use craft_geom::{PathData, Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node};

    let mut s = session(551.0, 551.0, 2);
    s.edit("Add Paths", |doc, _| {
        let layer = doc.default_layer().unwrap();
        for (i, (across, opacity)) in [(true, 1.0), (false, 0.5)].into_iter().enumerate() {
            let bar = |k: u32| {
                let at = f64::from(k) * 0.5;
                let r = if across { Rect::new(0.0, at, 550.0, at + 0.25) } else { Rect::new(at, 0.0, at + 0.25, 550.0) };
                shapes::rectangle(r).subpaths
            };
            let path = PathData::new((0..1100).flat_map(bar).collect());
            let mut n = Node::path(doc.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            n.opacity = opacity;
            doc.insert(Some(layer), i, n).unwrap();
        }
        Ok(())
    })
    .unwrap();
    place_red(&mut s, &red_png(120, 60, fade), [40.0, 40.0, 120.0, 60.0]);
    s
}

/// An image clipped to outlines too complex to intersect gives the flattening warning in an EPS of
/// its artboard, and none in an EPS of the other one.
#[test]
fn a_flattened_image_with_a_complex_clip_gives_the_eps_warning() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = fading_image_over_crossing_bars();
    for (artboard, expected) in [(0, true), (1, false)] {
        let options = json!({"level": 2, "artboards": [artboard], "flattener": {"lineArtPpi": 72, "gradientPpi": 72}});
        let (_, _, w) = flat_eps_with(&mut s, "medium", options);
        assert_eq!(image_notes(&w).0, expected, "artboard {artboard}: {w:?}");
    }
}

/// The same image counts as flattened art on a printed PostScript sheet, and on a sheet laid out
/// after the flattening.
#[test]
fn a_flattened_image_with_a_complex_clip_shows_on_postscript_sheets() {
    use crate::cmd::flatten::{FlattenOptions, FlattenedArt, OverWhite, flatten_document_noting_undecoded};
    use crate::cmd::printadvanced::{JobFormat, PreparedNotes, prepare_noting};
    use craft_geom::Rect;

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let s = fading_image_over_crossing_bars();
    let doc = &s.doc().unwrap().doc;
    let set = serde_json::from_value(json!({"advanced": {"flattenerPreset": "medium"}})).unwrap();
    let mut notes = PreparedNotes::default();
    prepare_noting("file.print", doc, &set, &[], false, JobFormat::PostScript(vectorcraft_eps::Level::Two), &mut notes).unwrap();
    assert!(notes.transparency_flattened);

    let over_white = Some(OverWhite::of(doc, false).unwrap());
    let options = FlattenOptions { over_white, line_art_ppi: 72.0, gradient_ppi: 72.0, ..FlattenOptions::default() };
    let before = [Rect::new(2000.0, 0.0, 2200.0, 200.0)];
    let mut art = FlattenedArt::default();
    let (_, notes) = flatten_document_noting_undecoded(doc, &options, Some(&before), Some(&mut art)).unwrap();
    assert!(notes.flattened);
    assert!(!notes.flattened_on_pages);
    assert!(!art.shows_on(Some(&before)));
    assert!(art.shows_on(Some(&[doc.artboards[0].rect])));
}

/// An expanded see-through pattern warns on sheets that meet the visible bars or triangle.
/// Sheets in the gap, in the triangle's blank corner, or hidden by the clip give no warning.
#[test]
fn an_expanded_pattern_in_a_complex_shape_shows_on_postscript_sheets() {
    use std::sync::Arc;

    use crate::cmd::flatten::{FlattenOptions, OverWhite, flatten_document_noting_undecoded};
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{Appearance, Node};

    let bars = |i: u32| {
        let at = f64::from(i) * 0.5;
        let end = at + 0.25;
        format!("M0 {at}H550V{end}H0ZM{at} 0H{end}V550H{at}Z")
    };
    let shape = format!(r##"<path d="{}M900 0H1000L900 200Z" fill="url(#p)"/>"##, (0..1100).map(bars).collect::<String>());
    for clipped in [false, true] {
        let mut doc = with_a_see_through_pattern_tile(&shape);
        if clipped {
            let clip = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(500.0, 0.0, 1000.0, 150.0)), Appearance::default());
            let id = doc.alloc_id();
            let children = Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap();
            let mut members = vec![Arc::new(clip)];
            members.append(children);
            let mut group = Node::group(id, members);
            group.set_clips(true);
            children.push(Arc::new(group));
        }
        let options = FlattenOptions { over_white: Some(OverWhite::of(&doc, true).unwrap()), ..FlattenOptions::default() };
        for (sheet, expected) in [
            (Rect::new(510.0, 10.0, 540.0, 40.0), true),
            (Rect::new(700.0, 10.0, 900.0, 210.0), false),
            (Rect::new(970.0, 100.0, 990.0, 130.0), false),
            (Rect::new(910.0, 10.0, 930.0, 50.0), true),
            (Rect::new(901.0, 160.0, 908.0, 175.0), !clipped),
        ] {
            let (_, notes) = flatten_document_noting_undecoded(&doc, &options, Some(&[sheet]), None).unwrap();
            assert_eq!(notes.flattened_on_pages, expected, "clipped {clipped}, {sheet:?}");
        }
    }
}

/// Whether a PostScript job, an EPS and a PDF 1.3 of an artboard at `sheet` warn that transparency in
/// `doc` is flattened.
fn flattening_warnings(doc: &vectorcraft_doc::Document, sheet: craft_geom::Rect) -> [bool; 3] {
    flattening_warnings_with(doc, sheet, None)
}

/// [`flattening_warnings`] with a raster/vector `balance` other than the preset's.
fn flattening_warnings_with(doc: &vectorcraft_doc::Document, sheet: craft_geom::Rect, balance: Option<f64>) -> [bool; 3] {
    use crate::cmd::flatten::{FlattenOptions, FlattenerPreset};
    use crate::cmd::printadvanced::{JobFormat, PreparedNotes, prepare_noting};

    let mut doc = doc.clone();
    doc.artboards[0].rect = sheet;
    let mut saved = vec![];
    let (mut preset, mut flattener) = ("medium", json!({}));
    if let Some(balance) = balance {
        (preset, flattener) = ("Balanced", json!({"balance": balance}));
        saved.push(FlattenerPreset { name: preset.into(), options: FlattenOptions { balance, ..FlattenOptions::default() } });
    }
    let set = serde_json::from_value(json!({"advanced": {"flattenerPreset": preset}})).unwrap();
    let mut notes = PreparedNotes::default();
    prepare_noting("file.print", &doc, &set, &saved, false, JobFormat::PostScript(vectorcraft_eps::Level::Three), &mut notes).unwrap();
    let mut s = session(100.0, 100.0, 1);
    s.doc_mut().unwrap().doc = std::sync::Arc::new(doc);
    let (_, _, eps) = flat_eps_with(&mut s, "medium", json!({"flattener": flattener}));
    let options = json!({"artboards": [0], "compatibility": "1.3", "preserveEditing": false, "thumbnails": false, "flattener": flattener});
    let pdf = warnings(&s.execute("document.exportPdf", &options).unwrap());
    [notes.transparency_flattened, image_notes(&eps).0, image_notes(&pdf).0]
}

/// The opaque background of see-through art keeps its look where nothing lies over it: a sheet that
/// shows only that part gives no flattening warning.
#[test]
fn a_sheet_of_the_opaque_background_alone_gives_no_flattening_warning() {
    use craft_geom::Rect;

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session(400.0, 200.0, 1);
    filled_rect(&mut s, [0.0, 0.0, 400.0, 200.0], "#ffdd00");
    let above = s.execute("shape.rectangle", &json!({"x": 250, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [above], "color": "#ff0000"})).unwrap();
    s.execute("transparency.set", &json!({"ids": [above], "opacity": 50})).unwrap();
    let doc = (*s.doc().unwrap().doc).clone();
    assert_eq!(flattening_warnings(&doc, Rect::new(10.0, 10.0, 110.0, 110.0)), [false; 3], "background");
    assert_eq!(flattening_warnings(&doc, Rect::new(240.0, 40.0, 340.0, 140.0)), [true; 3], "see-through art");
}

/// Flattening cuts the hole that a clear object makes in a knockout group: a sheet on the hole gives
/// the warning, and one on the opaque art beside it does not.
#[test]
fn a_sheet_on_the_hole_of_a_knockout_group_gives_the_flattening_warning() {
    use craft_geom::Rect;

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session(400.0, 200.0, 1);
    let mut rect = |x: u32, width: u32| {
        let id = s.execute("shape.rectangle", &json!({"x": x, "y": 20, "width": width, "height": 160})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [id], "color": "#ffdd00"})).unwrap();
        id
    };
    let (below, clear) = (rect(20, 360), rect(200, 100));
    s.execute("transparency.set", &json!({"ids": [clear], "opacity": 0})).unwrap();
    let group = s.execute("object.group", &json!({"ids": [below, clear]})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [group], "knockout": "on"})).unwrap();
    let doc = (*s.doc().unwrap().doc).clone();
    let (hole, whole) = (Rect::new(210.0, 40.0, 290.0, 160.0), Rect::new(10.0, 10.0, 390.0, 190.0));
    assert_eq!(flattening_warnings(&doc, hole), [true; 3], "on the hole");
    assert_eq!(flattening_warnings(&doc, Rect::new(30.0, 40.0, 130.0, 160.0)), [false; 3], "beside it");
    // At a balance of 0 the art becomes an image, which has no pixels in the hole.
    assert_eq!(flattening_warnings_with(&doc, hole, Some(0.0)), [true; 3], "on the hole of an image");
    assert_eq!(flattening_warnings_with(&doc, whole, Some(0.0)), [true; 3], "over the whole image");
}

/// The hole that a clear image makes in a knockout group gives the warning too, in a file whose image
/// has no pixels there as well.
#[test]
fn a_sheet_on_the_hole_of_a_clear_image_gives_the_flattening_warning() {
    use craft_geom::Rect;

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session(400.0, 200.0, 1);
    let under = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 300, "height": 120})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [under], "color": "#ffdd00"})).unwrap();
    let image = place_red(&mut s, &red_png(120, 60, |_| 255), [40.0, 40.0, 120.0, 60.0]);
    s.execute("transparency.set", &json!({"ids": [image], "opacity": 0})).unwrap();
    let group = s.execute("object.group", &json!({"ids": [under, image]})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [group], "knockout": "on"})).unwrap();
    let doc = (*s.doc().unwrap().doc).clone();
    let (hole, whole) = (Rect::new(60.0, 50.0, 140.0, 90.0), Rect::new(10.0, 10.0, 330.0, 150.0));
    for balance in [None, Some(0.0)] {
        assert_eq!(flattening_warnings_with(&doc, hole, balance), [true; 3], "on the hole, balance {balance:?}");
        assert_eq!(flattening_warnings_with(&doc, whole, balance), [true; 3], "over the whole group, balance {balance:?}");
    }
    let beside = Rect::new(200.0, 30.0, 300.0, 130.0);
    assert_eq!(flattening_warnings(&doc, beside), [false; 3], "beside the hole");
    assert_eq!(flattening_warnings_with(&doc, beside, Some(0.0)), [true; 3], "opaque art that becomes pixels");
}

/// An object in a knockout group erases the art under it where its opacity mask hides the object
/// itself: a sheet on that hole gives the warning, and one on the opaque art beside the object does not.
#[test]
fn a_sheet_on_the_hole_of_an_opacity_mask_gives_the_flattening_warning() {
    use craft_geom::Rect;

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session(400.0, 200.0, 1);
    let mut rect = |[x, y, width, height]: [u32; 4], color: &str| {
        let id = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": width, "height": height})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [id], "color": color})).unwrap();
        id
    };
    let (under, object) = (rect([20, 20, 300, 140], "#ffdd00"), rect([180, 40, 120, 100], "#ff0000"));
    // The mask art is black over the left part of the object, and the rest of it stays visible.
    let mask = rect([170, 30, 80, 120], "#000000");
    let masked = s.execute("transparency.makeOpacityMask", &json!({"ids": [object, mask], "clip": false, "invert": false})).unwrap();
    let group = s.execute("object.group", &json!({"ids": [under, masked["id"]]})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [group], "knockout": "on"})).unwrap();
    let doc = (*s.doc().unwrap().doc).clone();
    let (hole, whole) = (Rect::new(190.0, 50.0, 240.0, 130.0), Rect::new(10.0, 10.0, 330.0, 170.0));
    for balance in [None, Some(0.0)] {
        assert_eq!(flattening_warnings_with(&doc, hole, balance), [true; 3], "on the hole, balance {balance:?}");
        assert_eq!(flattening_warnings_with(&doc, whole, balance), [true; 3], "over the whole group, balance {balance:?}");
    }
    assert_eq!(flattening_warnings(&doc, Rect::new(30.0, 30.0, 150.0, 150.0)), [false; 3], "beside the object");
}

/// A sheet between the copies of a Repeat whose pattern fill is expanded shows none of them.
#[test]
fn a_sheet_in_the_gap_of_a_repeat_gives_no_flattening_warning() {
    use craft_geom::Rect;

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let doc = repeat_with_a_see_through_pattern_tile();
    assert_eq!(flattening_warnings(&doc, Rect::new(200.0, 20.0, 320.0, 140.0)), [false; 3], "between the copies");
    assert_eq!(flattening_warnings(&doc, Rect::new(340.0, 20.0, 460.0, 140.0)), [true; 3], "on the second copy");
}

/// A sheet that lies in the bounds of a clipping path and outside its outline shows none of the
/// clipped art.
#[test]
fn a_sheet_beside_the_outline_of_a_clipping_path_gives_no_flattening_warning() {
    use std::sync::Arc;

    use craft_geom::{BezPath, PathData, Rect};
    use vectorcraft_doc::{Appearance, Node};

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut doc = with_a_see_through_pattern_tile(r##"<rect x="32" y="32" width="320" height="128" fill="url(#p)"/>"##);
    let triangle = PathData::from_bezpath(&BezPath::from_svg("M32 32H352L32 160Z").unwrap());
    let clip = Node::path(doc.alloc_id(), triangle, Appearance::default());
    let id = doc.alloc_id();
    let children = Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap();
    let mut members = vec![Arc::new(clip)];
    members.append(children);
    let mut group = Node::group(id, members);
    group.set_clips(true);
    children.push(Arc::new(group));
    assert_eq!(flattening_warnings(&doc, Rect::new(280.0, 110.0, 340.0, 150.0)), [false; 3], "beside the outline");
    assert_eq!(flattening_warnings(&doc, Rect::new(40.0, 40.0, 100.0, 80.0)), [true; 3], "inside the outline");
}

/// A sheet in the hole of a shape too complex to intersect gives no warning; one on its bands does.
/// The shape is 2,000 nested diamonds around a hole, filled by the even-odd rule: the edges of each
/// quarter have bounds that all overlap, more pairs of them than an arrangement is built from.
#[test]
fn a_sheet_in_the_hole_of_a_complex_shape_shows_no_flattened_art() {
    use crate::cmd::flatten::{FlattenOptions, OverWhite, flatten_document_noting_undecoded};
    use craft_geom::Rect;

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let diamond = |i: u32| {
        let r = 60.0 + f64::from(i) * 0.05;
        let (left, right, top, bottom) = (200.0 - r, 200.0 + r, 180.0 - r, 180.0 + r);
        format!("M{left} 180L200 {top}L{right} 180L200 {bottom}Z")
    };
    let path: String = (0..2000).map(diamond).collect();
    let doc = with_a_see_through_pattern_tile(&format!(r##"<path fill-rule="evenodd" d="{path}" fill="url(#p)"/>"##));
    let options = FlattenOptions { over_white: Some(OverWhite::of(&doc, true).unwrap()), ..FlattenOptions::default() };
    for (sheet, expected) in [(Rect::new(185.0, 165.0, 215.0, 195.0), false), (Rect::new(285.0, 175.0, 295.0, 185.0), true)] {
        let (_, notes) = flatten_document_noting_undecoded(&doc, &options, Some(&[sheet]), None).unwrap();
        assert!(notes.flattened, "{sheet:?}");
        assert_eq!(notes.flattened_on_pages, expected, "{sheet:?}");
    }
}

/// An expanded see-through pattern in a ring-shaped clip group or clipping layer gives no warning on
/// a sheet in the hole of the ring, also when the sheets are laid out after the flattening. It gives
/// one on a sheet over the ring, and also when a second clip group shows only the lower half.
#[test]
fn an_expanded_pattern_counts_only_where_the_clips_around_it_show_it() {
    use std::sync::Arc;

    use crate::cmd::flatten::{FlattenOptions, FlattenedArt, OverWhite, flatten_document_noting_undecoded};
    use craft_geom::{FillRule, Rect, shapes};
    use vectorcraft_doc::{Appearance, Node, NodeKind};

    let square = r##"<rect x="0" y="0" width="200" height="200" fill="url(#p)"/>"##;
    let hole = Rect::new(80.0, 80.0, 120.0, 120.0);
    let (above, below) = (Rect::new(20.0, 10.0, 60.0, 30.0), Rect::new(20.0, 170.0, 60.0, 190.0));
    // The ring meets this one at its top and the lower half at its bottom, in the hole.
    let apart = Rect::new(80.0, 40.0, 120.0, 110.0);
    for (in_layer, halved) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut doc = with_a_see_through_pattern_tile(square);
        let mut ids = || doc.alloc_id();
        let path = |id, r: Rect| Node::path(id, shapes::rectangle(r), Appearance::default());
        let rings = [Rect::new(0.0, 0.0, 200.0, 200.0), Rect::new(50.0, 50.0, 150.0, 150.0)].map(|r| Arc::new(path(ids(), r)));
        let ring = Node::new(ids(), NodeKind::Compound { children: rings.to_vec(), rule: FillRule::EvenOdd });
        let half = path(ids(), Rect::new(0.0, 100.0, 200.0, 200.0));
        let (inner, outer) = (ids(), ids());
        let layer = Arc::make_mut(&mut doc.layers[0]);
        let mut art = std::mem::take(layer.children_mut().unwrap());
        if halved {
            art.insert(0, Arc::new(half));
            let mut group = Node::group(inner, art);
            group.set_clips(true);
            art = vec![Arc::new(group)];
        }
        art.insert(0, Arc::new(ring));
        if in_layer {
            *layer.children_mut().unwrap() = art;
            layer.set_clips(true);
        } else {
            let mut group = Node::group(outer, art);
            group.set_clips(true);
            *layer.children_mut().unwrap() = vec![Arc::new(group)];
        }
        let options = FlattenOptions { over_white: Some(OverWhite::of(&doc, true).unwrap()), ..FlattenOptions::default() };
        for (sheet, expected) in [(hole, false), (above, !halved), (below, true), (apart, !halved)] {
            let name = format!("layer {in_layer}, halved {halved}, {sheet:?}");
            let (_, notes) = flatten_document_noting_undecoded(&doc, &options, Some(&[sheet]), None).unwrap();
            assert!(notes.flattened, "{name}");
            assert_eq!(notes.flattened_on_pages, expected, "{name}");
            let mut art = FlattenedArt::default();
            flatten_document_noting_undecoded(&doc, &options, Some(&[]), Some(&mut art)).unwrap();
            assert_eq!(art.shows_on(Some(&[sheet])), expected, "{name}, laid out later");
        }
    }
}

/// Clipped art under a fading image counts only where its clipping path shows it, in a clip group
/// and in a clipping layer. A bar that meets the clipped art and the image keeps them in one group.
/// Where a flattened image reaches past the shown part it keeps its fade, whose pixels are written
/// over white with the warning. With art under all of it, none are.
#[test]
fn a_fading_image_beside_the_shown_part_of_clipped_art_is_not_flattened() {
    use std::sync::Arc;
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let rect = |s: &mut Session, x: f64, y: f64, width: f64, height: f64| {
        let id = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": width, "height": height})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [id], "color": "#ffdd00"})).unwrap();
        id
    };
    // The image goes from 20 to 140 pt past the left edge of the shown part.
    let shown_parts = [(10.0, false, true), (60.0, true, true), (160.0, true, false)];
    for (layer, (shown, flattened, over_white)) in [false, true].into_iter().flat_map(|layer| shown_parts.map(|part| (layer, part))) {
        let mut s = session(400.0, 200.0, 1);
        let art = rect(&mut s, 20.0, 20.0, 200.0, 120.0);
        let clip = rect(&mut s, 20.0, 20.0, shown, 120.0);
        let clipped = s.execute("object.clippingMask.make", &json!({"ids": [art, clip]})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.none", &json!({})).unwrap();
        let bar = rect(&mut s, 25.0, 20.0, 30.0, 19.0);
        s.execute("select.none", &json!({})).unwrap();
        let image = place_red(&mut s, &red_png(120, 60, fade), [40.0, 40.0, 120.0, 60.0]);
        if layer {
            let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let mut above = vectorcraft_doc::Node::layer(doc.alloc_id(), "Above", vectorcraft_doc::LayerColor::Preset(1));
            let below = Arc::make_mut(&mut doc.layers[0]);
            let members = below.children_mut().unwrap();
            *above.children_mut().unwrap() = members.split_off(1);
            let mut group = members.pop().unwrap();
            *members = std::mem::take(Arc::make_mut(&mut group).children_mut().unwrap());
            below.set_clips(true);
            doc.layers.push(Arc::new(above));
        } else {
            s.execute("object.group", &json!({"ids": [clipped, bar, image]})).unwrap();
        }
        let (_, code, w) = flat_eps(&mut s, "medium");
        assert_eq!(image_notes(&w), (flattened, over_white), "clipping layer {layer}, {shown} pt shown: {w:?}");
        assert_eq!(code.contains("/Width 120 "), !flattened, "clipping layer {layer}, {shown} pt shown: {code}");
    }
}

/// An EPS and a legacy .ai of outlines hold type in a missing font as outlines of the fallback font:
/// Save and Export both say so, once. A legacy .ai that keeps the type names its font.
#[test]
fn saves_and_exports_of_outlined_type_name_a_missing_font_once() {
    const FONT: &str = "No Such Outlined Family";
    let mut s = session(400.0, 300.0, 1);
    let create = json!({"x": 60, "y": 150, "text": "Ab", "size": 40, "font": FONT});
    let id = s.execute("text.create", &create).unwrap()["id"].as_u64().unwrap();
    for (format, options, named) in
        [("eps", json!({}), 1), ("ai", json!({"aiVersion": "7", "outlineText": true}), 1), ("ai", json!({"aiVersion": "7", "outlineText": false}), 0)]
    {
        let mut export = options.clone();
        export["format"] = json!(format);
        for (command, params) in [("document.export", export), ("file.saveCopy", json!({"format": format, "options": options}))] {
            let r = s.execute(command, &params).unwrap();
            let found = warnings(&r).iter().filter(|w| w.contains(FONT)).count();
            assert_eq!(found, named, "{command} {params}: {:?}", warnings(&r));
        }
    }
    // Type whose blurred image is left out, or that an effect moves off the artboard, isn't in the .ai file.
    for (effect, params) in [("blur.gaussian", json!({"radius": 4})), ("distort.transform", json!({"moveH": 2000}))] {
        s.execute("effect.apply", &json!({"id": id, "effect": effect, "params": params, "item": null})).unwrap();
        let export = json!({"format": "ai", "aiVersion": "7", "outlineText": true, "transparentImages": "omit"});
        let r = s.execute("document.export", &export).unwrap();
        assert!(!warnings(&r).iter().any(|w| w.contains(FONT)), "{effect}: {r}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
    // A blurred layer keeps its place in the file without its image.
    let layer = s.doc().unwrap().doc.layers[0].id;
    s.execute("effect.apply", &json!({"ids": [layer], "effect": "blur.gaussian", "params": {"radius": 4}, "item": null})).unwrap();
    for (images, named) in [("flatten", 1), ("omit", 0)] {
        for outline in [true, false] {
            let export = json!({"format": "ai", "aiVersion": "7", "outlineText": outline, "transparentImages": images});
            let r = s.execute("document.export", &export).unwrap();
            assert_eq!(warnings(&r).iter().filter(|w| w.contains(FONT)).count(), named, "a blurred layer, {images}, outlined {outline}: {r}");
        }
    }
    s.execute("edit.undo", &json!({})).unwrap();
    let export = json!({"format": "ai", "aiVersion": "7", "outlineText": true, "hiddenObjects": "omit"});
    let rect = s.execute("shape.rectangle", &json!({"x": 20, "y": 80, "width": 200, "height": 120})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.arrange.sendToBack", &json!({"ids": [rect]})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [rect, id]})).unwrap();
    let r = s.execute("document.export", &export).unwrap();
    assert!(!warnings(&r).iter().any(|w| w.contains(FONT)), "type in an opacity mask: {r}");
    s.execute("edit.undo", &json!({})).unwrap();

    s.execute("transparency.set", &json!({"ids": [id], "opacity": 0, "item": null})).unwrap();
    let r = s.execute("document.export", &export).unwrap();
    assert!(!warnings(&r).iter().any(|w| w.contains(FONT)), "type at zero opacity: {r}");

    s.execute("object.clippingMask.make", &json!({"ids": [rect, id]})).unwrap();
    let r = s.execute("document.export", &export).unwrap();
    assert_eq!(warnings(&r).iter().filter(|w| w.contains(FONT)).count(), 1, "clipping type at zero opacity: {r}");

    s.execute("transparency.set", &json!({"ids": [id], "opacity": 100, "item": null})).unwrap();
    s.execute("object.hide", &json!({"ids": [id]})).unwrap();
    let r = s.execute("document.export", &export).unwrap();
    assert_eq!(warnings(&r).iter().filter(|w| w.contains(FONT)).count(), 1, "hidden clipping type: {r}");
}

/// A legacy .ai that keeps type as text still writes some type as outlines or in an image, and names
/// its missing font, also beside live type in the same font.
#[test]
fn a_legacy_ai_of_live_type_names_the_missing_fonts_of_the_type_it_outlines() {
    const FONT: &str = "No Such Live Ai Family";
    let named = |outlined: &str, live: bool| {
        let mut s = session(400.0, 300.0, 1);
        let mut create = |p: Value| s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap();
        if live {
            create(json!({"x": 40, "y": 60, "text": "Ab", "size": 40, "font": FONT}));
        }
        let vertical = outlined == "vertical";
        let id = create(json!({"x": 200, "y": 150, "text": "Ab", "size": 40, "font": FONT, "vertical": vertical}));
        match outlined {
            "none" | "vertical" => {}
            "clip" => {
                let rect = s.execute("shape.rectangle", &json!({"x": 150, "y": 80, "width": 200, "height": 100})).unwrap()["id"].as_u64().unwrap();
                s.execute("object.arrange.sendToBack", &json!({"ids": [rect]})).unwrap();
                s.execute("object.clippingMask.make", &json!({"ids": [rect, id]})).unwrap();
            }
            "envelope" => {
                s.execute("object.envelope.makeWithWarp", &json!({"ids": [id], "style": "arc", "bend": 40})).unwrap();
            }
            "moved" => {
                let effect = json!({"id": id, "effect": "distort.transform", "params": {"moveH": 20}, "item": null});
                s.execute("effect.apply", &effect).unwrap();
            }
            "blurred instance" => {
                s.execute("symbol.new", &json!({"name": "Sign", "ids": [id]})).unwrap();
                let placed = s.execute("symbol.place", &json!({"name": "Sign", "x": 100, "y": 250})).unwrap()["id"].as_u64().unwrap();
                s.execute("effect.apply", &json!({"id": placed, "effect": "blur.gaussian", "params": {"radius": 4}, "item": null})).unwrap();
            }
            effect => {
                s.execute("effect.apply", &json!({"id": id, "effect": effect, "item": null})).unwrap();
            }
        }
        let r = s.execute("document.export", &json!({"format": "ai", "aiVersion": "7", "outlineText": false})).unwrap();
        warnings(&r).iter().filter(|w| w.contains(FONT)).count()
    };
    assert_eq!(named("none", true), 0, "live type names its font");
    // Expand Appearance outlines type with any effect, one that only moves it too.
    for outlined in ["vertical", "clip", "moved", "warp.arc", "blur.gaussian", "envelope", "blurred instance"] {
        for live in [false, true] {
            assert_eq!(named(outlined, live), 1, "{outlined}, beside live type: {live}");
        }
    }
}

/// When live copies outnumber the original type in a symbol, the expanded .ai art still needs
/// to name the missing font of its warped type, including inside a nested transparency group.
#[test]
fn a_legacy_ai_names_the_missing_font_of_warped_type_beside_live_copies_in_one_symbol() {
    use crate::cmd::fonts::{KeptType, export_font_warnings_of, legacy_ai_fonts};

    let font = "No Such Ai Copied Symbol Family";
    for (warped, nested, wrapped) in
        [(true, false, false), (true, true, false), (false, false, false), (false, true, false), (true, true, true), (true, false, true)]
    {
        let mut s = session(400.0, 400.0, 1);
        let mut create = |y| {
            let p = json!({"x": 40, "y": y, "text": "Ab", "size": 40, "font": font});
            s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap()
        };
        let ids = [create(60), create(160)];
        let transform = json!({"id": ids[0], "effect": "distort.transform", "params": {"moveH": 60, "copies": 2}, "item": null});
        s.execute("effect.apply", &transform).unwrap();
        if warped {
            s.execute("effect.apply", &json!({"id": ids[1], "effect": "warp.arc", "item": null})).unwrap();
        }
        let inner = s.execute("symbol.new", &json!({"name": "Sign", "ids": ids})).unwrap()["id"].as_u64().unwrap();
        if wrapped {
            s.edit("Set nested opacity", |d, _| {
                d.node_mut(NodeId(inner)).unwrap().opacity = 0.5;
                let sign = d.symbols.iter_mut().find(|s| s.name == "Sign").unwrap();
                Arc::make_mut(&mut sign.art).opacity = 0.75;
                Ok(())
            })
            .unwrap();
        }
        let outer = nested.then(|| s.execute("symbol.new", &json!({"name": "Holder", "ids": [inner]})).unwrap()["id"].as_u64().unwrap());
        let source = &*s.doc().unwrap().doc;
        let mut written = source.clone();
        let sign = source.symbol("Sign").unwrap();
        let mut art = (*sign.art).clone();
        // Prepare live copies before legacy Expand Appearance, which outlines type with effects.
        let live = &mut art.children_mut().unwrap()[0];
        let natural = source.symbol_natural_xf("Sign");
        let mut at_size = (**live).clone();
        at_size.transform(natural, false);
        let mut copies = vectorcraft_render::effects::bake_art(&mut written, &at_size).unwrap();
        copies.transform(natural.inverse(), false);
        *live = Arc::new(copies);
        written.symbols.iter_mut().find(|s| s.name == "Sign").unwrap().art = Arc::new(art);

        let mut sources = std::collections::HashMap::new();
        super::legacy_ai::expand_appearances_with_sources(&mut written, Default::default(), Some(&mut sources));
        if wrapped {
            let group = written.node(NodeId(outer.unwrap_or(inner))).unwrap();
            let [art] = group.children().unwrap().as_slice() else { panic!("the inner instance wraps one art node") };
            assert_eq!((group.opacity, art.opacity), (0.5, 0.75), "CONTROL: both opacities survive in separate groups");
        }
        let out = vectorcraft_eps::export_legacy_ai(&written, &Default::default()).unwrap();
        let live = String::from_utf8(out.bytes).unwrap().matches("0 To\n").count();
        assert!(live >= 3, "CONTROL: the copies stay live, {live}");
        assert_eq!(sources.is_empty(), !warped, "CONTROL: the warp expands the symbol");
        let art = || std::borrow::Cow::Borrowed(&written);
        let kept = KeptType { written: &out.written_type, art: &art, sources: &sources };
        let warnings = export_font_warnings_of(legacy_ai_fonts(source, &source.layers, None, Some(&kept)));
        assert_eq!(
            warnings.iter().filter(|w| w.contains(font)).count(),
            usize::from(warped),
            "warped {warped}, nested {nested}, wrapped {wrapped}: {warnings:?}"
        );
    }
}

#[test]
fn legacy_ai_counts_fonts_in_the_backdrop_of_a_flattened_image() {
    const BELOW: &str = "No Such Family Below Image";
    const ABOVE: &str = "No Such Family Above Image";
    const BESIDE: &str = "No Such Family Beside Image";
    const HIDDEN: &str = "No Such Hidden Family Below Image";
    const CLEAR: &str = "No Such Family In Clear Image Stripe";

    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session(400.0, 200.0, 1);
    let create =
        |s: &mut Session, x, font| s.execute("text.create", &json!({"x": x, "y": 75, "text": "Ab", "size": 20, "font": font})).unwrap()["id"].clone();
    create(&mut s, 42, BELOW);
    create(&mut s, 220, BESIDE);
    create(&mut s, 115, CLEAR);
    let hidden = create(&mut s, 42, HIDDEN);
    s.execute("object.hide", &json!({"ids": [hidden]})).unwrap();
    let png = red_png(160, 70, |x| if (60..130).contains(&x) { 0 } else { 128 });
    place_red(&mut s, &png, [30.0, 35.0, 160.0, 70.0]);
    create(&mut s, 42, ABOVE);

    let mut export = json!({"format": "ai", "aiVersion": "7", "outlineText": false});
    let flattened = s.execute("document.export", &export).unwrap();
    let found = warnings(&flattened);
    assert!(found.iter().any(|w| w.contains(super::legacy_ai::FLATTENED)), "{found:?}");
    assert_eq!(found.iter().filter(|w| w.contains(BELOW)).count(), 1, "{found:?}");
    for font in [ABOVE, BESIDE, HIDDEN, CLEAR] {
        assert!(!found.iter().any(|w| w.contains(font)), "{font}: {found:?}");
    }
    export["transparentImages"] = json!("omit");
    let omitted = s.execute("document.export", &export).unwrap();
    let found = warnings(&omitted);
    assert!(!found.iter().any(|w| w.contains(super::legacy_ai::FLATTENED)), "{found:?}");
    for font in [BELOW, ABOVE, BESIDE, HIDDEN, CLEAR] {
        assert!(!found.iter().any(|w| w.contains(font)), "{font}: {found:?}");
    }
}

/// Type in the opacity mask of an image shapes its pixels, so its missing font counts once the image is
/// flattened, unless the mask is disabled or the image is left out.
#[test]
fn legacy_ai_counts_fonts_in_the_opacity_mask_of_a_flattened_image() {
    const MASK: &str = "No Such Family In Image Mask";
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for (disabled, transparent, named) in [(false, "flatten", 1), (true, "flatten", 0), (false, "omit", 0)] {
        let mut s = session(400.0, 200.0, 1);
        place_red(&mut s, &red_png(160, 70, |_| 128), [30.0, 35.0, 160.0, 70.0]);
        let image = s.doc().unwrap().selection.objects[0];
        let text = json!({"x": 60, "y": 85, "text": "Ab", "size": 40, "font": MASK});
        let text = s.execute("text.create", &text).unwrap()["id"].as_u64().unwrap();
        s.execute("transparency.makeOpacityMask", &json!({"ids": [image, text], "clip": false, "invert": false})).unwrap();
        s.edit("Mask", |d, _| {
            d.node_mut(image).unwrap().extras_mut().mask.as_mut().unwrap().disabled = disabled;
            Ok(())
        })
        .unwrap();
        let export = json!({"format": "ai", "aiVersion": "7", "outlineText": false, "transparentImages": transparent});
        let r = s.execute("document.export", &export).unwrap();
        let found = warnings(&r).iter().filter(|w| w.contains(MASK)).count();
        assert_eq!(found, named, "disabled: {disabled}, {transparent}: {:?}", warnings(&r));
    }
}

/// With hidden objects left out, a legacy .ai writes the hidden members of a symbol only for the
/// instances on hidden layers, whatever other layers are hidden.
#[test]
fn legacy_ai_counts_hidden_symbol_type_only_where_a_hidden_layer_shows_the_symbol() {
    const FONT: &str = "No Such Hidden Member Family";
    for (instance_hidden, named) in [(false, 0), (true, 1)] {
        let mut s = session(400.0, 300.0, 1);
        let rect = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 100, "height": 60})).unwrap()["id"].as_u64().unwrap();
        let text = json!({"x": 40, "y": 60, "text": "Ab", "size": 30, "font": FONT});
        let text = s.execute("text.create", &text).unwrap()["id"].as_u64().unwrap();
        s.execute("symbol.new", &json!({"name": "Sign", "ids": [rect, text]})).unwrap();
        s.execute("layer.new", &json!({"name": "Other"})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 200, "y": 20, "width": 50, "height": 50})).unwrap();
        s.edit("Hide", |d, _| {
            let art = Arc::make_mut(&mut d.symbols[0].art);
            Arc::make_mut(art.children_mut().unwrap().last_mut().unwrap()).visible = false;
            let hidden = if instance_hidden { 0 } else { 1 };
            Arc::make_mut(&mut d.layers[hidden]).visible = false;
            Ok(())
        })
        .unwrap();
        let export = json!({"format": "ai", "aiVersion": "7", "outlineText": true, "hiddenObjects": "omit"});
        let r = s.execute("document.export", &export).unwrap();
        let found = warnings(&r).iter().filter(|w| w.contains(FONT)).count();
        assert_eq!(found, named, "instance on the hidden layer: {instance_hidden}: {:?}", warnings(&r));
    }
}

/// A legacy .ai holds the template sublayers of a symbol's art, so their type counts.
#[test]
fn legacy_ai_names_the_missing_font_of_a_template_sublayer_in_a_symbol() {
    const FONT: &str = "No Such Template Member Family";
    let mut s = session(400.0, 300.0, 1);
    let text = json!({"x": 40, "y": 60, "text": "Ab", "size": 30, "font": FONT});
    let text = s.execute("text.create", &text).unwrap()["id"].as_u64().unwrap();
    s.execute("symbol.new", &json!({"name": "Sign", "ids": [text]})).unwrap();
    s.edit("Template", |d, _| {
        let mut layer = Node::layer(d.alloc_id(), "Template", vectorcraft_doc::LayerColor::Preset(0));
        if let NodeKind::Layer { template, children, .. } = &mut layer.kind {
            *template = true;
            children.push(d.symbols[0].art.clone());
        }
        d.symbols[0].art = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(layer)]));
        Ok(())
    })
    .unwrap();
    let r = s.execute("document.export", &json!({"format": "ai", "aiVersion": "7", "outlineText": true})).unwrap();
    assert_eq!(warnings(&r).iter().filter(|w| w.contains(FONT)).count(), 1, "{r}");
}

/// A legacy .ai names the missing font of mask type drawn into a blurred group's image.
#[test]
fn legacy_ai_names_the_missing_font_in_a_rasterized_groups_opacity_mask() {
    const FONT: &str = "No Such Blurred Mask Family";
    let mut s = session(400.0, 300.0, 1);
    let group = s.execute("object.newGroup", &json!({})).unwrap()["id"].as_u64().unwrap();
    let rect = json!({"parent": group, "x": 20, "y": 80, "width": 200, "height": 120});
    let rect = s.execute("shape.rectangle", &rect).unwrap()["id"].as_u64().unwrap();
    let text = json!({"parent": group, "x": 60, "y": 150, "text": "Ab", "size": 40, "font": FONT, "color": "#ffffff"});
    let text = s.execute("text.create", &text).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [rect, text]})).unwrap();
    s.execute("effect.apply", &json!({"id": group, "effect": "blur.gaussian", "params": {"radius": 4}, "item": null})).unwrap();

    s.execute("text.create", &json!({"x": 300, "y": 40, "text": "Ab", "size": 20, "font": FONT})).unwrap();
    for (masked, outline, named) in [(true, true, 1), (true, false, 1), (false, false, 0)] {
        if !masked {
            s.execute("object.hide", &json!({"ids": [group]})).unwrap();
        }
        let export = json!({"format": "ai", "aiVersion": "7", "outlineText": outline, "hiddenObjects": "omit"});
        let notes = warnings(&s.execute("document.export", &export).unwrap());
        assert_eq!(notes.iter().filter(|w| w.contains(FONT)).count(), named, "masked {masked}, outlined {outline}: {notes:?}");
    }
}

/// Hidden type in a symbol counts only in a legacy .ai that writes hidden objects.
#[test]
fn legacy_ai_names_the_font_of_hidden_symbol_type_only_when_written() {
    const FONT: &str = "No Such Hidden Symbol Family";
    let mut s = session(400.0, 300.0, 1);
    let rect = s.execute("shape.rectangle", &json!({"x": 20, "y": 80, "width": 200, "height": 120})).unwrap()["id"].as_u64().unwrap();
    let text = s.execute("text.create", &json!({"x": 60, "y": 150, "text": "Ab", "size": 40, "font": FONT})).unwrap()["id"].as_u64().unwrap();
    let group = s.execute("object.group", &json!({"ids": [rect, text]})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.hide", &json!({"ids": [text]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Sign", "ids": [group]})).unwrap();
    for (hidden, named) in [("visible", 1), ("omit", 0)] {
        let r = s.execute("document.export", &json!({"format": "ai", "aiVersion": "7", "outlineText": true, "hiddenObjects": hidden})).unwrap();
        let notes = warnings(&r);
        assert_eq!(notes.iter().filter(|w| w.contains(FONT)).count(), named, "{hidden}: {notes:?}");
    }
}

/// The files of two artboards share their warnings: each missing font is named once.
#[test]
fn legacy_ai_names_each_missing_font_once_across_artboards() {
    const BOTH: &str = "No Such Shared Artboard Family";
    const SECOND: &str = "No Such Second Artboard Family";
    let mut s = session(400.0, 300.0, 2);
    let first = s.doc().unwrap().doc.artboards[0].rect;
    let second = s.doc().unwrap().doc.artboards[1].rect;
    for (board, offset, font) in [(first, 60.0, BOTH), (second, 60.0, BOTH), (second, 180.0, SECOND)] {
        s.execute("text.create", &json!({"x": board.x0 + offset, "y": board.y0 + 150.0, "text": "Ab", "size": 40, "font": font})).unwrap();
    }
    let r = s.execute("document.export", &json!({"format": "ai", "aiVersion": "7", "outlineText": true})).unwrap();
    assert_eq!(r["files"].as_array().map(Vec::len), Some(2));
    let notes = warnings(&r);
    for font in [BOTH, SECOND] {
        assert_eq!(notes.iter().filter(|w| w.contains(font)).count(), 1, "{notes:?}");
    }
}

/// A canceled export stops looking for see-through images.
#[test]
fn a_canceled_export_stops_at_the_images() {
    let mut s = session(400.0, 200.0, 1);
    place_red(&mut s, &red_png(120, 60, fade), [40.0, 40.0, 120.0, 60.0]);
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    let doc = &s.doc().unwrap().doc;
    let found = vectorcraft_doc::cancel::scope(&token, None, || crate::cmd::flatten::OverWhite::of(doc, true));
    assert!(matches!(found, Err(crate::EngineError::Cancelled)));
}
