//! Exports of objects alone (Export Selection, Export for Screens by selection or by layer, Asset
//! Export, a CSS rule's picture and `selectedOnly`) draw the objects as the canvas draws them: with
//! the clipping paths, opacity masks, effects, opacity and blend modes of the layers and groups that
//! hold them.

use craft_geom::Rect;
use serde_json::{Value, json};

use super::*;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_selexport.rs");

/// A red 300 pt square at (100, 100) clipped by a 200 pt circle at (150, 150): (square, clip group).
fn clipped(s: &mut Session) -> (u64, u64) {
    let square = id(&run(s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 300, "height": 300})));
    run(s, "paint.setFill", json!({"color": "#ff0000"}));
    let circle = id(&run(s, "shape.ellipse", json!({"x": 150, "y": 150, "width": 200, "height": 200})));
    let group = id(&run(s, "object.clippingMask.make", json!({"ids": [circle, square]})));
    (square, group)
}

/// Export Selection of what is selected, as a PNG, matches the canvas over its crop: fewer than 200
/// pixels differ (anti-aliased edges), or 200 times `edges` with [`selection_png_matches_canvas_with`].
fn selection_png_matches_canvas(s: &mut Session, want: Rect, what: &str) {
    selection_png_matches_canvas_with(s, want, what, 1);
}

fn selection_png_matches_canvas_with(s: &mut Session, want: Rect, what: &str, edges: usize) {
    let r = run(s, "document.exportSelection", json!({"format": "png", "scale": 1}));
    let got = rect_of(&r["bounds"]);
    assert!((got.x0 - want.x0).abs() < 1.5 && (got.y0 - want.y0).abs() < 1.5, "{what}: crop {got:?}, want {want:?}");
    assert!((got.width() - want.width()).abs() < 3.0 && (got.height() - want.height()).abs() < 3.0, "{what}: crop {got:?}, want {want:?}");
    let off = differing(&b64(&r), &canvas(s, got));
    assert!(off < 200 * edges, "{what}: {off} pixels differ from the canvas");
}

#[test]
fn export_selection_of_a_clipped_object_keeps_its_clip() {
    let mut s = session();
    let (square, _) = clipped(&mut s);
    run(&mut s, "select.set", json!({"ids": [square]}));
    selection_png_matches_canvas(&mut s, Rect::new(150.0, 150.0, 350.0, 350.0), "the square alone");
    let svg = b64(&run(&mut s, "document.exportSelection", json!({"format": "svg"})));
    let text = String::from_utf8_lossy(&svg);
    assert!(text.contains("<clipPath") && text.contains("clip-path"), "the SVG clips the square: {text}");
    // Opened again, the SVG draws what the canvas draws.
    let mut t = Session::new();
    run(&mut t, "document.open", json!({"name": "sel.svg", "dataBase64": vectorcraft_format::base64_encode(&svg)}));
    let board = t.doc().unwrap().doc.artboards[0].rect;
    let reopened = canvas(&t, board);
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = reopened.into();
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
    let off = differing(&png, &canvas(&s, Rect::new(150.0, 150.0, 350.0, 350.0)));
    assert!(off < 200, "the reopened SVG: {off} pixels differ from the canvas");
}

#[test]
fn export_selection_of_a_clipping_layer_keeps_the_layer_clip() {
    let mut s = session();
    let layer = id(&run(&mut s, "layer.new", json!({"name": "L"})));
    run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 300, "height": 300}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "shape.ellipse", json!({"x": 150, "y": 150, "width": 200, "height": 200}));
    run(&mut s, "layer.clippingMask.toggle", json!({"id": layer}));
    run(&mut s, "select.all", json!({}));
    selection_png_matches_canvas(&mut s, Rect::new(150.0, 150.0, 350.0, 350.0), "a clipping layer's objects");
}

#[test]
fn export_selection_keeps_the_opacity_effects_and_mask_of_the_groups_around_it() {
    let mut s = session();
    let (square, group) = clipped(&mut s);
    let other = id(&run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40})));
    let outer = id(&run(&mut s, "object.group", json!({"ids": [group, other]})));
    run(&mut s, "transparency.set", json!({"ids": [outer], "opacity": 50}));
    run(&mut s, "select.set", json!({"ids": [square]}));
    selection_png_matches_canvas(&mut s, Rect::new(150.0, 150.0, 350.0, 350.0), "inside a group at 50%");
    // A drop shadow on the clip group reaches past its clip.
    run(&mut s, "effect.apply", json!({"ids": [group], "effect": "stylize.dropShadow"}));
    let r = run(&mut s, "document.exportSelection", json!({"format": "png", "scale": 1}));
    let got = rect_of(&r["bounds"]);
    assert!(got.x1 > 352.0 && got.y1 > 352.0, "the crop takes in the clip group's shadow: {got:?}");
    assert!(differing(&b64(&r), &canvas(&s, got)) < 200, "with the shadow");
    run(&mut s, "edit.undo", json!({}));
    // An opacity mask on the clip group.
    let mask = id(&run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 300, "height": 300})));
    run(
        &mut s,
        "paint.setFill",
        json!({"gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]}}),
    );
    run(&mut s, "transparency.makeOpacityMask", json!({"ids": [mask, group]}));
    run(&mut s, "select.set", json!({"ids": [square]}));
    let r = run(&mut s, "document.exportSelection", json!({"format": "png", "scale": 1}));
    let got = rect_of(&r["bounds"]);
    assert!(differing(&b64(&r), &canvas(&s, got)) < 200, "with an opacity mask on the clip group");
}

#[test]
fn export_selection_across_clip_groups_and_of_whole_ones() {
    let mut s = session();
    let (a, ga) = clipped(&mut s);
    let b = id(&run(&mut s, "shape.rectangle", json!({"x": 400, "y": 400, "width": 90, "height": 90})));
    let c = id(&run(&mut s, "shape.rectangle", json!({"x": 420, "y": 420, "width": 50, "height": 50})));
    let gb = id(&run(&mut s, "object.clippingMask.make", json!({"ids": [c, b]})));
    // A member of each clip group: each keeps its own clip.
    run(&mut s, "select.set", json!({"ids": [a, b]}));
    selection_png_matches_canvas(&mut s, Rect::new(150.0, 150.0, 470.0, 470.0), "a member of each of two clip groups");
    // The clip groups themselves.
    run(&mut s, "select.set", json!({"ids": [ga, gb]}));
    selection_png_matches_canvas(&mut s, Rect::new(150.0, 150.0, 470.0, 470.0), "two clip groups");
    // Nested clip groups: the inner group's member is clipped by both, and cropped to where the
    // outer clip shows the inner clip's art.
    let strip = id(&run(&mut s, "shape.rectangle", json!({"x": 0, "y": 200, "width": 500, "height": 100})));
    run(&mut s, "object.clippingMask.make", json!({"ids": [strip, ga]}));
    run(&mut s, "select.set", json!({"ids": [a]}));
    selection_png_matches_canvas(&mut s, Rect::new(150.0, 200.0, 350.0, 300.0), "a member of nested clip groups");
}

#[test]
fn members_of_nested_clip_groups_are_cropped_by_every_outline() {
    // A square clip inside a circle.
    let mut s = session();
    let shown = dot(&mut s, (60.0, 60.0));
    let hidden = dot(&mut s, (2.0, 2.0));
    let square = id(&run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})));
    let inner = id(&run(&mut s, "object.clippingMask.make", json!({"ids": [square, hidden, shown]})));
    let circle = id(&run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 200, "height": 200})));
    run(&mut s, "object.clippingMask.make", json!({"ids": [circle, inner]}));
    assert_crop(crop(&mut s, &[hidden, shown]), Rect::new(60.0, 60.0, 70.0, 70.0));

    // Two circles 100 pt apart overlap in a lens 173.2 pt high.
    let mut s = session();
    let art = id(&run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 400, "height": 400})));
    let mut group = art;
    for x in [0, 100] {
        let circle = id(&run(&mut s, "shape.ellipse", json!({"x": x, "y": 0, "width": 200, "height": 200})));
        group = id(&run(&mut s, "object.clippingMask.make", json!({"ids": [circle, group]})));
    }
    assert_crop(crop(&mut s, &[art]), Rect::new(100.0, 13.4, 200.0, 186.6));
}

/// `useArtboards` does not change a selection's page, and is refused when it is not true or false.
#[test]
fn export_selection_refuses_a_use_artboards_that_is_not_a_switch() {
    let mut s = session();
    let square = dot(&mut s, (90.0, 90.0));
    run(&mut s, "select.set", json!({"ids": [square]}));
    for p in [json!({"format": "png", "useArtboards": "yes"}), json!({"format": "svg", "svg": {"useArtboards": "yes"}})] {
        let e = s.execute("document.exportSelection", &p).unwrap_err().to_string();
        assert!(e.contains("useArtboards must be true or false"), "{p}: {e}");
    }
}

/// Every format's page is the crop, also when the options ask for artboards or the art's bounds.
#[test]
fn the_page_of_a_clipped_member_is_its_crop_in_every_format() {
    let mut s = session();
    let member = dot(&mut s, (90.0, 90.0));
    let circle = id(&run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 200, "height": 200})));
    run(&mut s, "object.clippingMask.make", json!({"ids": [circle, member]}));
    run(&mut s, "select.set", json!({"ids": [member]}));
    for asked in [Value::Null, json!(false), json!(true)] {
        let mut export = |format: &str| {
            let p = json!({"format": format, "scale": 1, "useArtboards": asked, "svg": {"useArtboards": asked}});
            b64(&run(&mut s, "document.exportSelection", p))
        };
        let eps = export("eps");
        let ps = String::from_utf8(vectorcraft_eps::sections(&eps).unwrap().0.to_vec()).unwrap();
        assert!(ps.contains("%%BoundingBox: 0 0 10 10"), "eps, useArtboards {asked}");
        let svg = String::from_utf8(export("svg")).unwrap();
        assert!(svg.contains(r#"viewBox="0 0 10 10""#), "svg, useArtboards {asked}: {svg}");
        let png = craft_image_codecs::decode(&export("png")).unwrap();
        assert_eq!(png.dimensions(), (10, 10), "png, useArtboards {asked}");
    }
}

/// `useArtboards: false` keeps the page of a selection's PDF or `.ai` file on its crop and leaves out
/// the editing data, so an `.ai` file without PDF content is refused.
#[test]
fn a_selection_of_the_arts_bounds_carries_no_editing_data() {
    let mut s = session();
    let member = dot(&mut s, (90.0, 90.0));
    let circle = id(&run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 200, "height": 200})));
    run(&mut s, "object.clippingMask.make", json!({"ids": [circle, member]}));
    run(&mut s, "select.set", json!({"ids": [member]}));
    for format in ["pdf", "ai"] {
        for (asked, carried) in [(Value::Null, true), (json!(true), true), (json!(false), false)] {
            let mut p = json!({"format": format, "useArtboards": asked});
            if format == "pdf" {
                p["preserveEditing"] = json!(true);
            }
            let r = run(&mut s, "document.exportSelection", p);
            let bytes = b64(&r);
            assert_eq!(vectorcraft_pdf::editing(&bytes).is_some(), carried, "{format}, useArtboards {asked}: {}", r["warnings"]);
            let page = vectorcraft_pdf::import(&bytes).unwrap().artboards[0].rect;
            assert_eq!((page.width().round(), page.height().round()), (10.0, 10.0), "{format}, useArtboards {asked}");
        }
    }
    let p = json!({"format": "ai", "useArtboards": false, "pdfCompatible": false});
    let e = s.execute("document.exportSelection", &p).unwrap_err().to_string();
    assert!(e.contains("pdfCompatible: false needs the artboards"), "{e}");
    // A version 7 file has no editing data to leave out, so it is written on its artboard as any other format.
    let ai = writable_format(Some("ai"), None).unwrap();
    for (version, kept) in [("7", false), ("14", true)] {
        let p = selection_page_params("document.exportSelection", ai, &json!({"useArtboards": false, "aiVersion": version})).unwrap();
        assert_eq!(p.get("useArtboards").is_some(), kept, "{version}: {p}");
    }
    // A layer that the PDF leaves out has nothing to show. A selected layer is no object to export, so the
    // selection is refused before that.
    let layer = s.doc().unwrap().doc.layers[0].id;
    run(&mut s, "layer.setProps", json!({"id": layer, "printable": false}));
    run(&mut s, "select.set", json!({"ids": [layer]}));
    let p = json!({"format": "pdf", "useArtboards": false, "createLayers": false, "includeNonPrinting": false});
    for (command, refusal) in [("document.export", "nothing to export"), ("document.exportSelection", "select something to export")] {
        let e = s.execute(command, &p).unwrap_err().to_string();
        assert!(e.contains(refusal), "{command}: {e}");
    }
}

/// The document in the file that each command writes in the format `row` for a part of the document: the
/// selection, the layer `layer` or the asset `asset`. It is the file itself or its editing copy.
fn documents_of_a_part(s: &mut Session, row: &Value, layer: u64, asset: u64) -> Vec<(&'static str, vectorcraft_doc::Document)> {
    let mut whole = row.clone();
    whole["selectedOnly"] = json!(true);
    let screens = |choice: Value| {
        let mut p = choice;
        p["formats"] = json!([row]);
        p
    };
    let runs = [
        ("Export Selection", "document.exportSelection", row.clone()),
        ("Selected Only", "document.export", whole),
        ("Export for Screens", "document.exportForScreens", screens(json!({"selection": "one"}))),
        ("Export for Screens by object", "document.exportForScreens", screens(json!({"selection": "each"}))),
        ("Export for Screens by layer", "document.exportForScreens", screens(json!({"layers": [layer]}))),
        ("Asset Export", "assets.export", screens(json!({"assets": [asset]}))),
    ];
    runs.into_iter()
        .map(|(name, command, p)| {
            let r = run(s, command, p);
            let bytes = b64(r.get("files").map_or(&r, |files| &files[0]));
            let native = match row["format"].as_str() {
                Some("pdf") => vectorcraft_pdf::editing(&bytes).unwrap().data,
                Some("svg") => {
                    let copy = vectorcraft_svg::editing(std::str::from_utf8(&bytes).unwrap()).unwrap();
                    vectorcraft_format::base64_decode(&copy.data).unwrap()
                }
                _ => bytes,
            };
            (name, vectorcraft_format::load(&native).unwrap())
        })
        .collect()
}

/// A resource or record of each kind that no exported object uses is in none of the files, and Copy
/// leaves it out too.
#[test]
fn every_export_of_a_part_leaves_out_what_only_the_rest_uses() {
    const UNUSED: &[&str] = &[
        "Unused symbol",
        "Unused swatch",
        "Unused pattern",
        "Unused brush",
        "Unused style",
        "Unused graph design",
        "Unused variable",
        "Unused data set",
        "Unused selection",
    ];
    let left = |d: &vectorcraft_doc::Document| -> Vec<&'static str> {
        let saved = serde_json::to_string(d).unwrap();
        UNUSED.iter().copied().filter(|name| saved.contains(name)).collect()
    };
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    let art = dot(&mut s, (20.0, 20.0));
    let part = id(&run(&mut s, "symbol.new", json!({"name": "Dot", "ids": [art]})));
    run(&mut s, "layer.new", json!({"name": "Other layer"}));
    let other = vectorcraft_doc::NodeId(dot(&mut s, (60.0, 20.0)));
    let asset = run(&mut s, "assets.add", json!({"ids": [part]}))["assets"][0].as_u64().unwrap();

    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let art = d.symbols[0].art.clone();
    let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
    d.symbols.push(vectorcraft_doc::Symbol { name: "Unused symbol".into(), art: art.clone(), dynamic: false });
    d.patterns.push(vectorcraft_doc::PatternDef::new("Unused pattern", vec![art.clone()]));
    d.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Unused graph design".into(), art });
    d.swatches.push(vectorcraft_color::Swatch { name: "Unused swatch".into(), paint, global: true, spot: false });
    let mut brushes = vectorcraft_brush::library(d);
    brushes.push(vectorcraft_brush::Brush { name: "Unused brush".into(), ..brushes[0].clone() });
    vectorcraft_brush::store(d, &brushes);
    let linked = vectorcraft_color::Paint::Solid { color: vectorcraft_color::Color::BLACK, swatch: Some("Unused swatch".into()), tint: 1.0 };
    let mut look = vectorcraft_doc::Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Unused pattern"), linked, 1.0);
    look.stroke_mut().unwrap().brush = Some("Unused brush".into());
    d.graphic_styles.push(vectorcraft_doc::GraphicStyle { id: 77, ..vectorcraft_doc::GraphicStyle::new("Unused style", look.clone()) });
    // The other object uses the swatch, the pattern, the brush and the style, and an instance beside it
    // uses the symbol.
    let object = d.node_mut(other).unwrap();
    object.appearance = look.into();
    object.extras_mut().graphic_style = Some(77);
    let symbol = vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Unused symbol".into(), xf: craft_geom::Affine::IDENTITY };
    let instance = vectorcraft_doc::Node::new(d.alloc_id(), symbol);
    let other_layer = d.layer_containing(other);
    d.insert(other_layer, 0, instance).unwrap();
    d.saved_selections.push(vectorcraft_doc::SavedSelection { name: "Unused selection".into(), objects: vec![other] });
    let variable = "Unused variable".to_string();
    d.variables.variables.push(vectorcraft_doc::Variable { name: variable.clone(), kind: vectorcraft_doc::VariableKind::Visibility });
    d.variables.bindings.insert(other, [variable.clone()].into());
    let values = [(variable, vectorcraft_doc::DataValue::Visible(true))].into();
    d.variables.datasets.push(vectorcraft_doc::DataSet { name: "Unused data set".into(), values });
    assert_eq!(left(d), UNUSED, "the open document has all of them");

    run(&mut s, "select.set", json!({"ids": [part]}));
    let editing = |format: &str| json!({"format": format, "preserveEditing": true});
    for row in [json!({"format": "vectorcraft"}), editing("pdf"), editing("svg")] {
        for (command, written) in documents_of_a_part(&mut s, &row, layer, asset) {
            assert_eq!(left(&written), [""; 0], "{command}, {row}");
            assert_eq!(written.symbols.iter().map(|symbol| symbol.name.as_str()).collect::<Vec<_>>(), ["Dot"], "{command}, {row}");
        }
    }
    run(&mut s, "edit.copy", json!({}));
    let copied = s.clipboard.to_document();
    assert_eq!(left(&copied), [""; 0], "Copy");
    assert_eq!(copied.symbols.len(), 1, "Copy takes the symbol of the selected instance");
}

/// A native file or the editing copy of a PDF keeps the symbols the exported objects use.
#[test]
fn a_file_of_some_objects_holds_only_the_symbols_they_use() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    let art = dot(&mut s, (20.0, 20.0));
    let placed = id(&run(&mut s, "symbol.new", json!({"name": "Dot", "ids": [art]})));
    // Card shows Dot inside it.
    let card = id(&run(&mut s, "symbol.new", json!({"name": "Card", "ids": [placed]})));
    let other_layer = id(&run(&mut s, "layer.new", json!({"name": "Other layer"})));
    let art = dot(&mut s, (20.0, 20.0));
    let other = id(&run(&mut s, "symbol.new", json!({"name": "Other", "ids": [art]})));
    assert_eq!(s.doc().unwrap().doc.layer_containing(vectorcraft_doc::NodeId(other)).map(|id| id.0), Some(other_layer));
    let asset = run(&mut s, "assets.add", json!({"ids": [card]}))["assets"][0].as_u64().unwrap();
    run(&mut s, "select.set", json!({"ids": [card]}));
    let before = s.doc().unwrap().doc.clone();
    for row in [json!({"format": "vectorcraft"}), json!({"format": "pdf", "preserveEditing": true})] {
        for (command, written) in documents_of_a_part(&mut s, &row, layer, asset) {
            let mut symbols: Vec<&str> = written.symbols.iter().map(|symbol| symbol.name.as_str()).collect();
            symbols.sort_unstable();
            assert_eq!(symbols, ["Card", "Dot"], "{command}, {row}");
        }
    }
    // Each object's file has the symbols of that object.
    run(&mut s, "select.set", json!({"ids": [card, other]}));
    let r = run(&mut s, "document.exportForScreens", json!({"selection": "each", "formats": [{"format": "vectorcraft"}]}));
    let mut each: Vec<Vec<String>> = vec![];
    for file in r["files"].as_array().unwrap() {
        let mut symbols: Vec<String> = vectorcraft_format::load(&b64(file)).unwrap().symbols.into_iter().map(|symbol| symbol.name).collect();
        symbols.sort_unstable();
        each.push(symbols);
    }
    each.sort_unstable();
    assert_eq!(each, [vec!["Card", "Dot"], vec!["Other"]]);
    assert_eq!(s.doc().unwrap().doc.symbols, before.symbols, "the open document keeps its symbols");
}

#[test]
fn export_selection_keeps_slices_that_meet_the_crop() {
    let mut s = session();
    let art = dot(&mut s, (20.0, 20.0));
    let overlap = id(&run(&mut s, "object.slice.create", json!({"x": 25, "y": 25, "width": 10, "height": 10})));
    let outside = id(&run(&mut s, "object.slice.create", json!({"x": 40, "y": 40, "width": 10, "height": 10})));
    run(&mut s, "select.set", json!({"ids": [art]}));

    let slices = |file: &Value| {
        let written = vectorcraft_format::load(&b64(file)).unwrap();
        written.slices.iter().map(|slice| slice.id.0).collect::<Vec<_>>()
    };
    let cropped = run(&mut s, "document.exportSelection", json!({"format": "vectorcraft"}));
    assert_eq!(slices(&cropped), [overlap]);
    let selected = run(&mut s, "document.export", json!({"format": "vectorcraft", "selectedOnly": true}));
    assert_eq!(slices(&selected), [overlap, outside]);
}

/// Fails unless the one type object on the layers of `got` is area type with the characters of `want`, each drawn
/// where it is in the frame of `want`.
#[track_caller]
fn same_area_type(got: &vectorcraft_doc::Document, want: &vectorcraft_doc::TextObject, what: &str) {
    let places = |t: &vectorcraft_doc::TextObject| {
        let vectorcraft_doc::TextKind::Area { frame } = &t.kind else { panic!("{what}: not area type") };
        let at = frame.bounds().unwrap().origin();
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        lay.glyphs.iter().map(|g| g.origin - at).collect::<Vec<_>>()
    };
    let mut type_objects = vec![];
    got.walk(|n| {
        if let vectorcraft_doc::NodeKind::Text(t) = &n.kind {
            type_objects.push(t);
        }
    });
    let [t] = type_objects.as_slice() else { panic!("{what}: {} type objects", type_objects.len()) };
    assert_eq!(t.plain_text(), want.plain_text(), "{what}");
    let (got, want) = (places(t), places(want));
    assert_eq!(got.len(), want.len(), "{what}");
    let moved = got.iter().zip(&want).position(|(a, b)| (*a - *b).hypot() > 0.01);
    assert_eq!(moved, None, "{what}: {got:?}, want {want:?}");
}

/// Export Selection of one frame of a story writes the text it shows as type of its own, with its lines where the
/// canvas has them: the paragraph that goes on into the frame has no first-line indent there, in the document that
/// the file holds and in a `.ai` file's editing data for other apps.
#[test]
fn export_selection_of_a_threaded_frame_keeps_its_lines() {
    let mut s = session();
    let story = "The quick brown fox jumps over the lazy dog. ".repeat(4);
    let first = id(&run(&mut s, "text.create", json!({"x": 10, "y": 10, "text": story, "area": {"width": 150, "height": 40}})));
    run(&mut s, "text.setFormat", json!({"ids": [first], "firstLineIndent": 30}));
    let second = id(&run(&mut s, "text.thread.add", json!({"from": first, "rect": [200, 10, 150, 120]})));
    let Some(vectorcraft_doc::NodeKind::Text(frame)) = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(second)).map(|n| n.kind.clone()) else {
        panic!("not type")
    };
    assert!(frame.first_para_continues);
    run(&mut s, "select.set", json!({"ids": [second]}));
    for format in ["vectorcraft", "ai"] {
        let file = run(&mut s, "document.exportSelection", json!({"format": format}));
        let mut opened = Session::new();
        run(&mut opened, "document.open", json!({"name": format!("frame.{format}"), "dataBase64": file["dataBase64"]}));
        same_area_type(&opened.doc().unwrap().doc, &frame, format);
        if format == "ai" {
            let data = vectorcraft_pdf::illustrator_data(&b64(&file), None).expect("editing data");
            same_area_type(&vectorcraft_eps::ai_alone(&data).unwrap().0, &frame, "the editing data");
        }
    }
}

/// DXF, DWG, WMF, PICT and CMX write clipped art whole, so they are measured without the clips, also
/// when the clip group itself is selected; HP-GL cuts it.
#[test]
fn drawing_exports_measure_clipped_members_whole() {
    let mut s = session();
    let (across, hidden) = (dot(&mut s, (195.0, 95.0)), dot(&mut s, (300.0, 300.0)));
    let circle = id(&run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 200, "height": 200})));
    let group = id(&run(&mut s, "object.clippingMask.make", json!({"ids": [circle, across, hidden]})));
    let page = |s: &mut Session, ids: Value, format: &str| {
        run(s, "select.set", json!({"ids": ids}));
        selection_doc(s.doc().unwrap(), "document.exportSelection", format).map(|(_, r)| r)
    };
    for format in ["dxf", "dwg", "wmf", "pict", "cmx"] {
        for picked in [json!([across, hidden]), json!([group])] {
            assert_crop(page(&mut s, picked, format).unwrap(), Rect::new(195.0, 95.0, 310.0, 310.0));
        }
        assert_crop(page(&mut s, json!([hidden]), format).unwrap(), Rect::new(300.0, 300.0, 310.0, 310.0));
    }
    let plot = page(&mut s, json!([across, hidden]), "hpgl").unwrap();
    assert!(plot.x1 < 201.0, "the clip cuts the plot: {plot:?}");
    assert!(page(&mut s, json!([hidden]), "hpgl").is_err());
}

/// A rasterized CSS rule of an object that its clip hides is its box without a picture, and the
/// other objects keep their pictures.
#[test]
fn css_rules_of_objects_their_clip_hides_have_no_picture() {
    let mut s = session();
    let mut star = |x: f64| id(&run(&mut s, "shape.star", json!({"cx": x, "cy": 100, "radius1": 10, "radius2": 5, "points": 5})));
    let (shown, hidden) = (star(100.0), star(400.0));
    let circle = id(&run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 200, "height": 200})));
    run(&mut s, "object.clippingMask.make", json!({"ids": [circle, shown, hidden]}));
    let r = run(&mut s, "css.export", json!({"ids": [shown, hidden], "rasterize": true, "unnamed": true}));
    assert_eq!(r["rules"], json!(2), "{r}");
    assert_eq!(r["images"].as_array().map(Vec::len), Some(1), "{r}");
    let css = r["data"].as_str().unwrap();
    assert_eq!(css.matches("background-image").count(), 1, "{css}");
    let warnings = r["warnings"].as_array().unwrap();
    assert!(warnings.iter().any(|w| w.as_str().is_some_and(|w| w.contains("without a picture"))), "{r}");
}

/// A text export writes selected type that its clip hides. A picture of it fails, and so does one of
/// blank type whose layout box the clip hides.
#[test]
fn a_text_export_writes_selected_type_that_its_clip_hides() {
    let mut s = session();
    let hidden = id(&run(&mut s, "text.create", json!({"x": 300, "y": 300, "text": "Hidden"})));
    let blank = id(&run(&mut s, "text.create", json!({"x": 300, "y": 300, "text": " ", "area": {"width": 80, "height": 60}})));
    let circle = id(&run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 200, "height": 200})));
    run(&mut s, "object.clippingMask.make", json!({"ids": [circle, blank, hidden]}));
    run(&mut s, "select.set", json!({"ids": [hidden]}));
    for (cmd, params) in
        [("document.exportSelection", json!({"format": "txt"})), ("document.export", json!({"format": "txt", "selectionOnly": true}))]
    {
        let txt = b64(&run(&mut s, cmd, params));
        assert_eq!(String::from_utf8(txt).unwrap(), "Hidden\n", "{cmd}");
    }
    for picked in [hidden, blank] {
        run(&mut s, "select.set", json!({"ids": [picked]}));
        let e = s.execute("document.exportSelection", &json!({"format": "png"})).unwrap_err().to_string();
        assert!(e.contains("select something to export"), "{e}");
    }
}

#[test]
fn a_selected_clipping_path_and_a_blend_object_export_on_their_own() {
    let mut s = session();
    let (square, group) = clipped(&mut s);
    let circle = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(group)).unwrap().clipping_path().unwrap().id.0;
    assert_ne!(circle, square);
    // The clipping path alone: the clip group's other art stays out.
    run(&mut s, "select.set", json!({"ids": [circle]}));
    let r = run(&mut s, "document.exportSelection", json!({"format": "png", "scale": 1}));
    let img = craft_image_codecs::decode(&b64(&r))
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
    assert_eq!(img.dimensions(), (200, 200), "cropped to the clipping path");
    assert!(!img.pixels().any(|p| p[0] > 200 && p[1] < 80 && p[3] > 0), "the clipped square is left out");
    // An object of a blend goes in on its own, without the blend's steps.
    let mut s = session();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    let a = id(&run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 60, "height": 60})));
    let b = id(&run(&mut s, "shape.rectangle", json!({"x": 400, "y": 400, "width": 60, "height": 60})));
    run(&mut s, "select.set", json!({"ids": [a, b]}));
    run(&mut s, "object.blend.make", json!({}));
    run(&mut s, "select.set", json!({"ids": [a]}));
    let r = run(&mut s, "document.exportSelection", json!({"format": "png", "scale": 1}));
    let got = rect_of(&r["bounds"]);
    assert!(got.x1 < 90.0 && got.y1 < 90.0, "the blend object's own bounds: {got:?}");
    let img = craft_image_codecs::decode(&b64(&r))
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
    let centre = img.get_pixel(img.width() / 2, img.height() / 2);
    assert!(centre[0] > 200 && centre[3] > 200, "the object is drawn: {centre:?}");
}

#[test]
fn an_asset_on_a_hidden_layer_is_drawn_clipped() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    let (square, _) = clipped(&mut s);
    let asset = run(&mut s, "assets.add", json!({"ids": [square]}))["assets"][0].as_u64().unwrap();
    run(&mut s, "layer.setProps", json!({"id": layer, "visible": false}));
    let r = run(&mut s, "assets.export", json!({"assets": [asset], "formats": [{"format": "png", "scale": 1}]}));
    let img = craft_image_codecs::decode(&b64(&r["files"][0]))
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
    assert_eq!(img.dimensions(), (200, 200), "cropped to the clip");
    let (centre, corner) = (img.get_pixel(100, 100), img.get_pixel(3, 3));
    assert!(centre[0] > 200 && centre[3] > 200, "the square is drawn: {centre:?}");
    assert_eq!(corner[3], 0, "outside the circle stays clear: {corner:?}");
}

#[test]
fn export_for_screens_and_assets_by_selection_keep_the_clip() {
    let mut s = session();
    let (square, _) = clipped(&mut s);
    run(&mut s, "select.set", json!({"ids": [square]}));
    let r = run(&mut s, "document.exportForScreens", json!({"selection": "one", "formats": [{"format": "png", "scale": 1}, {"format": "svg"}]}));
    let want = canvas(&s, Rect::new(150.0, 150.0, 350.0, 350.0));
    let png = r["files"].as_array().unwrap().iter().find(|f| f["name"].as_str().is_some_and(|n| n.ends_with(".png"))).unwrap();
    assert!(differing(&b64(png), &want) < 200, "Export for Screens by selection: {}", png["name"]);
    let svg = r["files"].as_array().unwrap().iter().find(|f| f["name"].as_str().is_some_and(|n| n.ends_with(".svg"))).unwrap();
    let text = String::from_utf8(b64(svg)).unwrap();
    assert!(text.contains("<clipPath"), "the SVG clips the square: {text}");
    let asset = run(&mut s, "assets.add", json!({"ids": [square]}))["assets"][0].as_u64().unwrap();
    let list = run(&mut s, "assets.list", json!({}));
    let bounds = rect_of(&list["assets"][0]["bounds"]);
    assert!((bounds.width() - 200.0).abs() < 3.0, "the asset's crop is its clip: {bounds:?}");
    let r = run(&mut s, "assets.export", json!({"assets": [asset], "formats": [{"format": "png", "scale": 1}]}));
    assert!(differing(&b64(&r["files"][0]), &want) < 200, "Asset Export: {}", r["files"][0]["name"]);
}

/// A document in which an opacity mask (`mask`) or a symbol is being edited, with a blue and a red dot on
/// the editing layer and the red one selected → that layer.
fn editing_dots(s: &mut Session, mask: bool) -> u64 {
    let below = dot(s, (20.0, 20.0));
    let first = dot(s, (20.0, 20.0));
    run(s, "paint.setFill", json!({"color": "#0000ff"}));
    if mask {
        run(s, "select.set", json!({"ids": [below, first]}));
        run(s, "transparency.makeOpacityMask", json!({}));
        run(s, "transparency.editOpacityMask", json!({}));
    } else {
        let instance = id(&run(s, "symbol.new", json!({"name": "Dot", "ids": [first]})));
        run(s, "symbol.edit", json!({"id": instance}));
    }
    let second = dot(s, (60.0, 20.0));
    let d = &s.doc().unwrap().doc;
    assert_eq!((d.mask_edit.is_some(), d.symbol_edit.is_some()), (mask, !mask), "one mode is on");
    let layer = d.mask_edit.map(|e| e.layer).or(d.symbol_edit.as_ref().map(|e| e.layer)).unwrap();
    assert_eq!(d.layer_of(vectorcraft_doc::NodeId(second)), Some(layer), "the new dot is on the editing layer");
    assert_eq!(d.node(layer).and_then(|l| l.children()).map(Vec::len), Some(2), "the editing layer holds both dots");
    layer.0
}

#[test]
fn a_knockout_png_asset_keeps_the_mask_editing_layers_order() {
    let mut s = session();
    let artwork = dot(&mut s, (60.0, 20.0));
    run(&mut s, "paint.setFill", json!({"color": "#0000ff"}));
    let mask_layer = editing_dots(&mut s, true);
    let mask_art = s.doc().unwrap().selection.objects[0].0;
    run(&mut s, "transparency.togglePageKnockoutGroup", json!({"value": true}));
    let asset = run(&mut s, "assets.add", json!({"ids": [artwork, mask_art], "multiple": false}))["assets"][0].as_u64().unwrap();
    let png = |s: &mut Session| {
        let r = run(s, "assets.export", json!({"assets": [asset], "formats": [{"format": "png", "scale": 1}]}));
        b64(&r["files"][0])
    };
    assert!(red(&png(&mut s)) > 0, "the red mask art covers the blue artwork when the mask layer is above it");
    run(&mut s, "node.move", json!({"id": mask_layer, "parent": null, "index": 0}));
    let below = png(&mut s);
    assert_eq!(red(&below), 0, "the blue artwork covers the red mask art after the move");
    assert!(dark(&below) > 0, "the asset still draws the artwork");
}

/// While an opacity mask or a symbol is edited, every export of chosen objects draws those on the editing
/// layer, and only the chosen ones. The export leaves the mode on.
#[test]
fn exports_of_objects_draw_the_art_of_an_edited_mask_or_symbol() {
    for mask in [true, false] {
        let mut s = session();
        let layer = editing_dots(&mut s, mask);
        let png = json!({"format": "png", "scale": 1});
        let screens = |choice: Value| {
            let mut p = choice;
            p["formats"] = json!([png]);
            p
        };
        for (command, p, dots) in [
            ("document.exportSelection", png.clone(), 1),
            ("document.export", json!({"format": "png", "scale": 1, "selectedOnly": true}), 1),
            ("document.exportForScreens", screens(json!({"selection": "one"})), 1),
            ("document.exportForScreens", screens(json!({"selection": "each"})), 1),
            ("document.exportForScreens", screens(json!({"layers": [layer]})), 2),
        ] {
            let r = run(&mut s, command, p.clone());
            let png = b64(r.get("files").map_or(&r, |files| &files[0]));
            assert_eq!((red(&png), dark(&png)), (100, dots * 100), "mask {mask}, {command} {p}");
        }
        let svg = String::from_utf8(b64(&run(&mut s, "document.exportSelection", json!({"format": "svg"})))).unwrap();
        assert_eq!(vectorcraft_testkit::svg_shapes(&svg), 1, "mask {mask}: {svg}");
        // CSS has no star, so its rule refers to a picture of it.
        let star = id(&run(&mut s, "shape.star", json!({"cx": 100, "cy": 100, "radius1": 20, "radius2": 10, "points": 5})));
        run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
        let css = run(&mut s, "css.export", json!({"ids": [star], "rasterize": true, "unnamed": true}));
        let pictures = css["images"].as_array().unwrap();
        assert_eq!(pictures.len(), 1, "mask {mask}: {css}");
        // The star has an area of 588 square points.
        assert!(red(&b64(&pictures[0])) > 400, "mask {mask}: the picture draws the star");
        let d = &s.doc().unwrap().doc;
        assert_eq!((d.mask_edit.is_some(), d.symbol_edit.is_some()), (mask, !mask), "the mode stays on");
    }
}

/// While an opacity mask or a symbol is edited, a plot of each selected object is written, under the name
/// that Export for Screens lists and shows for it.
#[test]
fn a_plot_of_an_object_of_an_edited_mask_or_symbol_has_the_listed_name() {
    for mask in [true, false] {
        let mut s = session();
        editing_dots(&mut s, mask);
        let p = json!({"selection": "each", "formats": [{"format": "hpgl"}]});
        // A plot draws strokes.
        run(&mut s, "paint.setStroke", json!({"color": "#000000"}));
        let listed = super::screen_file_names(&s, &p).unwrap();
        assert_eq!(listed.len(), 1, "mask {mask}: {listed:?}");
        assert_eq!(super::screen_first_file(&s, &p).unwrap(), listed[0], "mask {mask}");
        let r = run(&mut s, "document.exportForScreens", p);
        let files = r["files"].as_array().unwrap();
        let written: Vec<&str> = files.iter().filter_map(|f| f["name"].as_str()).collect();
        assert_eq!(written, listed, "mask {mask}");
    }
}

/// The red pixels of `png`.
fn red(png: &[u8]) -> usize {
    pixels_that(png, |p| p[0] > 200 && p[1] < 80 && p[3] > 200)
}

/// The opaque pixels of `png` of a strong color: white and gray are none.
fn dark(png: &[u8]) -> usize {
    pixels_that(png, |p| p[..3].iter().any(|c| *c < 80) && p[3] > 200)
}

fn pixels_that(png: &[u8], counts: impl Fn(&[u8; 4]) -> bool) -> usize {
    craft_image_codecs::decode(png)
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
        .pixels()
        .filter(|p| counts(&p.0))
        .count()
}

#[test]
fn a_selection_on_a_non_printing_layer_exports_to_pdf() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    let (square, _) = clipped(&mut s);
    run(&mut s, "layer.setProps", json!({"id": layer, "printable": false}));
    run(&mut s, "select.set", json!({"ids": [square]}));
    let pdf = b64(&run(&mut s, "document.exportSelection", json!({"format": "pdf", "createLayers": false, "preserveEditing": false})));
    let mut t = Session::new();
    run(&mut t, "document.open", json!({"name": "sel.pdf", "dataBase64": vectorcraft_format::base64_encode(&pdf)}));
    let page = t.doc().unwrap().doc.artboards[0].rect;
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (canvas(&t, page)).into();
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
    assert!(red(&png) > 20_000, "the PDF draws the square: {} red pixels", red(&png));
    assert!(differing(&png, &canvas(&s, Rect::new(150.0, 150.0, 350.0, 350.0))) < 300, "the PDF draws what the canvas draws");
}

#[test]
fn export_for_screens_of_layers_draws_them_as_the_canvas_does() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    clipped(&mut s);
    // A layer at 50% opacity: its art is drawn at 50%.
    run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": 50}));
    let r = run(&mut s, "document.exportForScreens", json!({"layers": [layer], "formats": [{"format": "png", "scale": 1}]}));
    let png = b64(&r["files"][0]);
    assert!(differing(&png, &canvas(&s, Rect::new(150.0, 150.0, 350.0, 350.0))) < 200, "the layer's opacity applies");
    // A template layer's art is still drawn.
    run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": 100}));
    run(&mut s, "layer.setProps", json!({"id": layer, "template": true}));
    let r = run(&mut s, "document.exportForScreens", json!({"layers": [layer], "formats": [{"format": "png", "scale": 1}, {"format": "svg"}]}));
    let files = r["files"].as_array().unwrap();
    let file = |ext: &str| b64(files.iter().find(|f| f["name"].as_str().is_some_and(|n| n.ends_with(ext))).unwrap());
    assert!(red(&file(".png")) > 20_000, "the template layer's art is drawn: {} red pixels", red(&file(".png")));
    assert!(String::from_utf8(file(".svg")).unwrap().contains("<clipPath"), "the SVG holds the clipped art");
}

#[test]
fn a_text_export_of_the_selection_leaves_out_a_type_clipping_path() {
    let mut s = session();
    // The front object, the type "Clip", becomes the clipping path.
    let inner = id(&run(&mut s, "text.create", json!({"x": 100, "y": 110, "text": "Inner"})));
    let clip = id(&run(&mut s, "text.create", json!({"x": 100, "y": 100, "text": "Clip"})));
    run(&mut s, "object.clippingMask.make", json!({"ids": [clip, inner]}));
    let mut clipping = None;
    s.doc().unwrap().doc.layers[0].walk(&mut |n| {
        if matches!(n.kind, vectorcraft_doc::NodeKind::Group { clip: true, .. }) {
            clipping = n.clipping_path().map(|c| c.id.0);
        }
    });
    assert_eq!(clipping, Some(clip), "the type is the clipping path");
    run(&mut s, "select.set", json!({"ids": [inner]}));
    let txt = b64(&run(&mut s, "document.export", json!({"format": "txt", "selectionOnly": true})));
    assert_eq!(String::from_utf8(txt).unwrap(), "Inner\n");
    let txt = b64(&run(&mut s, "document.exportSelection", json!({"format": "txt"})));
    assert_eq!(String::from_utf8(txt).unwrap(), "Inner\n");
}

#[test]
fn deep_clip_groups_symbols_and_large_selections_keep_their_clips() {
    // Five clip groups inside each other, each clip a little smaller.
    let mut s = session();
    let (square, mut group) = clipped(&mut s);
    for i in 1..5 {
        let inset = 10.0 * f64::from(i);
        let clip = id(&run(&mut s, "shape.rectangle", json!({"x": 150.0 + inset, "y": 150.0 + inset, "width": 200.0 - 2.0 * inset, "height": 400})));
        group = id(&run(&mut s, "object.clippingMask.make", json!({"ids": [clip, group]})));
    }
    run(&mut s, "select.set", json!({"ids": [square]}));
    // The rectangles are taller than the circle in them, so the circle ends the crop at the bottom.
    selection_png_matches_canvas(&mut s, Rect::new(190.0, 190.0, 310.0, 350.0), "a member of five nested clip groups");

    // A symbol instance in a clip group.
    let mut s = session();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    let art = id(&run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 300, "height": 300})));
    run(&mut s, "select.set", json!({"ids": [art]}));
    let instance = id(&run(&mut s, "symbol.new", json!({"name": "Red"})));
    let circle = id(&run(&mut s, "shape.ellipse", json!({"x": 150, "y": 150, "width": 200, "height": 200})));
    run(&mut s, "object.clippingMask.make", json!({"ids": [circle, instance]}));
    run(&mut s, "select.set", json!({"ids": [instance]}));
    selection_png_matches_canvas(&mut s, Rect::new(150.0, 150.0, 350.0, 350.0), "a symbol instance in a clip group");

    // 200 clip groups, a member of each selected.
    let mut s = session();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    let mut members = vec![];
    for i in 0..200 {
        let (x, y) = (f64::from(i % 20) * 25.0, f64::from(i / 20) * 25.0);
        let m = id(&run(&mut s, "shape.rectangle", json!({"x": x, "y": y, "width": 20, "height": 20})));
        let c = id(&run(&mut s, "shape.ellipse", json!({"x": x, "y": y, "width": 20, "height": 20})));
        run(&mut s, "object.clippingMask.make", json!({"ids": [c, m]}));
        members.push(m);
    }
    run(&mut s, "select.set", json!({"ids": members}));
    // The circles' anti-aliased edges differ by up to about 30 pixels each; without their clips the
    // squares' corners differ by 86 pixels each.
    selection_png_matches_canvas_with(&mut s, Rect::new(0.0, 0.0, 495.0, 245.0), "members of 200 clip groups", 40);
}

#[test]
fn an_asset_in_a_hidden_or_locked_clip_group_is_drawn_clipped() {
    for change in ["object.hide", "object.lock"] {
        let mut s = session();
        let (square, group) = clipped(&mut s);
        let asset = run(&mut s, "assets.add", json!({"ids": [square]}))["assets"][0].as_u64().unwrap();
        let want = canvas(&s, Rect::new(150.0, 150.0, 350.0, 350.0));
        run(&mut s, "select.set", json!({"ids": [group]}));
        run(&mut s, change, json!({}));
        let r = run(&mut s, "assets.export", json!({"assets": [asset], "formats": [{"format": "png", "scale": 1}]}));
        assert!(differing(&b64(&r["files"][0]), &want) < 200, "{change}: the asset draws as the canvas did");
    }
}

#[test]
fn selected_only_keeps_holders_and_takes_a_blend_object_alone() {
    let mut s = session();
    let (square, _) = clipped(&mut s);
    run(&mut s, "select.set", json!({"ids": [square]}));
    let r = run(&mut s, "document.export", json!({"format": "png", "scale": 1, "selectedOnly": true}));
    let board = s.doc().unwrap().doc.artboards[0].rect;
    assert!(differing(&b64(&r), &canvas(&s, board)) < 200, "selectedOnly keeps the clip");
    // An object of a blend is written on its own.
    let mut s = session();
    let a = id(&run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 60, "height": 60})));
    let b = id(&run(&mut s, "shape.rectangle", json!({"x": 400, "y": 400, "width": 60, "height": 60})));
    run(&mut s, "select.set", json!({"ids": [a, b]}));
    run(&mut s, "object.blend.make", json!({}));
    run(&mut s, "select.set", json!({"ids": [a]}));
    let svg = run(&mut s, "document.serialize", json!({"format": "svg", "selectedOnly": true}))["text"].as_str().unwrap().to_string();
    let mut t = Session::new();
    run(&mut t, "document.open", json!({"name": "a.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())}));
    let mut paths = 0;
    for l in &t.doc().unwrap().doc.layers {
        l.walk(&mut |n| paths += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. })));
    }
    assert_eq!(paths, 1, "the blend object alone, without the steps: {svg}");
}
