//! The Libraries panel's libraries (#745): making, renaming and deleting them, adding graphics,
//! colours and text styles from the selection, using them in another document, and keeping them
//! in files across sessions.

use serde_json::{Value, json};
use vectorcraft_doc::{CanvasKind, MAX_COORD_INFINITE};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::*;

include!("../../../engine/src/tests/support/library.rs");

fn objects(s: &Session) -> usize {
    s.doc().unwrap().doc.layers[0].children().map_or(0, |c| c.len())
}

fn hex_of(s: &Session, id: &Value, stroke: bool) -> String {
    let n = s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().clone();
    let paint = if stroke { n.appearance.stroke().unwrap().paint.clone() } else { n.appearance.fill().unwrap().paint.clone() };
    paint.color().unwrap().to_hex()
}

#[test]
fn libraries_are_made_renamed_and_deleted() {
    let mut s = session();
    assert_eq!(run(&mut s, "library.list", json!({}))["libraries"], json!([]));
    let id = run(&mut s, "library.create", json!({"name": "Brand"}))["id"].as_str().unwrap().to_string();
    let other = run(&mut s, "library.create", json!({"name": "Brand"}))["id"].as_str().unwrap().to_string();
    assert_ne!(id, other, "two libraries of one name are two files");
    run(&mut s, "library.rename", json!({"library": other, "name": "Client"}));
    let list = run(&mut s, "library.list", json!({}));
    let names: Vec<&str> = list["libraries"].as_array().unwrap().iter().map(|l| l["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Brand", "Client"]);
    assert!(list["folder"].is_null(), "no folder: libraries last for the session");
    run(&mut s, "library.delete", json!({"library": "client"}));
    assert_eq!(run(&mut s, "library.list", json!({}))["libraries"].as_array().unwrap().len(), 1);
    assert!(s.execute("library.get", &json!({"library": "Client"})).is_err());
}

/// A library's file is named after it, and a Windows device name (`CON`, `NUL`, `COM1`…) gets a
/// `-` after it, on every platform.
#[test]
fn a_library_named_after_a_windows_device_gets_a_dash() {
    let mut s = session();
    let ids: Vec<String> = ["CON", "nul", "Com1", "LPT³", "Console", "COM10"]
        .iter()
        .map(|name| run(&mut s, "library.create", json!({"name": name}))["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, ["CON-", "nul-", "Com1-", "LPT³-", "Console", "COM10"]);
}

#[test]
fn a_graphic_goes_into_a_library_and_comes_out_in_another_document() {
    let mut s = session();
    let id = run(&mut s, "shape.ellipse", json!({"x": 10, "y": 10, "width": 40, "height": 30}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"color": "#cc3300", "ids": [id]}));
    run(&mut s, "select.set", json!({"ids": [id]}));
    // With no library yet, adding makes "My Library".
    let added = run(&mut s, "library.add", json!({"kind": "graphic"}));
    assert_eq!(added["existing"], false);
    let lib = added["library"].as_str().unwrap().to_string();
    let item = added["id"].as_str().unwrap().to_string();
    let got = run(&mut s, "library.get", json!({"library": lib}));
    assert_eq!(got["name"], "My Library");
    let g = &got["graphics"][0];
    // Its size as it draws: the 1 pt stroke included.
    assert!((g["width"].as_f64().unwrap() - 41.0).abs() < 1e-6 && (g["height"].as_f64().unwrap() - 31.0).abs() < 1e-6, "{g}");
    let thumbnail = vectorcraft_format::base64_decode(g["thumbnail"].as_str().unwrap()).unwrap();
    let (w, h) = craft_image_codecs::decode(&thumbnail).unwrap().dimensions();
    assert_eq!(w.max(h), vectorcraft_format::PREVIEW_MAX, "a thumbnail of the art, smaller than a file's preview");
    // The same art again is the item already there.
    assert_eq!(run(&mut s, "library.add", json!({"kind": "graphic"}))["existing"], true);
    // Placed in another document, centred where asked, selected, one undo step.
    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    let refused = s.execute("library.use", &json!({"library": lib, "kind": "graphic", "item": item, "center": [150, 100, 0]}));
    assert!(refused.unwrap_err().to_string().contains("`center` must be [x, y]"));
    let placed = run(&mut s, "library.use", json!({"library": lib, "kind": "graphic", "item": item, "center": [150, 100]}));
    let new_id = placed["ids"][0].clone();
    let st = s.doc().unwrap();
    let b = st.doc.node(NodeId(new_id.as_u64().unwrap())).unwrap().geometric_bounds().unwrap();
    assert!((b.center().x - 150.0).abs() < 1e-6 && (b.center().y - 100.0).abs() < 1e-6, "{b:?}");
    assert_eq!(st.selection.objects, vec![NodeId(new_id.as_u64().unwrap())]);
    assert_eq!(hex_of(&s, &new_id, false), "#cc3300");
    assert_eq!(objects(&s), 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(objects(&s), 0);
    // A graphic is removed by id.
    run(&mut s, "library.removeItem", json!({"library": lib, "kind": "graphic", "item": item}));
    assert!(s.execute("library.use", &json!({"library": lib, "kind": "graphic", "item": item})).is_err());
}

/// The thumbnail kept with a graphic, a pattern or a text item shows pure CMYK black in the color of its ink under both
/// choices of Appearance of Black › On Screen. The picture saved in a document's file shows the black of the choice.
#[test]
fn library_thumbnails_show_pure_black_in_the_color_of_its_ink() {
    // Other tests draw previews with `blackOnScreen`.
    if !super::in_own_process("tests::library::library_thumbnails_show_pure_black_in_the_color_of_its_ink") {
        return;
    }
    let ink = vectorcraft_color::Color::cmyk(0.0, 0.0, 0.0, 1.0).to_rgba8(1.0);
    assert!(ink[0].min(ink[1]).min(ink[2]) > 10, "the ink shows as a dark gray: {ink:?}");
    // The largest difference between `color` and the darkest opaque pixel of the picture `png`.
    let difference = |png: &[u8], color: [u8; 4]| {
        let pixels = craft_image_codecs::decode(png).unwrap().to_rgba8();
        let opaque = pixels.as_chunks::<4>().0.iter().filter(|p| p[3] == 255);
        let darkest = *opaque.min_by_key(|p| p[..3].iter().map(|v| u16::from(*v)).sum::<u16>()).unwrap();
        darkest.into_iter().zip(color).map(|(shown, v)| shown.abs_diff(v)).max().unwrap()
    };
    let bytes = |base64: &Value| vectorcraft_format::base64_decode(base64.as_str().unwrap()).unwrap();
    let black = json!({"c": 0, "m": 0, "y": 0, "k": 1});
    for (choice, in_file) in [("rich", [0, 0, 0, 255]), ("accurate", ink)] {
        let mut s = Session::new();
        run(&mut s, "prefs.set", json!({"key": "blackOnScreen", "value": choice}));
        run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        run(&mut s, "paint.setFill", json!({"color": black}));
        let tile = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}))["id"].clone();
        run(&mut s, "object.pattern.make", json!({"ids": [tile], "name": "Ink", "edit": false}));
        let text = run(&mut s, "text.create", json!({"x": 50, "y": 100, "text": "Ink", "size": 40}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"color": black, "ids": [text]}));
        run(&mut s, "library.add", json!({"kind": "graphic", "ids": [tile]}));
        run(&mut s, "library.add", json!({"kind": "fillPattern", "swatch": "Ink"}));
        run(&mut s, "library.add", json!({"kind": "text", "ids": [text]}));
        let items = run(&mut s, "library.get", json!({}));
        for list in ["graphics", "patterns", "texts"] {
            let off = difference(&bytes(&items[list][0]["thumbnail"]), ink);
            assert!(off <= 1, "{list}, {choice}: {off}");
        }
        let file = bytes(&run(&mut s, "document.save", json!({"preview": true}))["dataBase64"]);
        let off = difference(&vectorcraft_format::preview(&file).unwrap(), in_file);
        assert!(off <= 1, "the picture of the file, {choice}: {off}");
    }
}

#[test]
fn far_art_and_its_artboard_survive_a_library_round_trip() {
    let mut s = session();
    run(&mut s, "document.setup", json!({"canvas": "infinite"}));
    let far = 3.0 * MAX_COORD;
    let id = run(&mut s, "shape.ellipse", json!({"x": 10, "y": 10, "width": 40, "height": 30}))["id"].clone();
    run(&mut s, "object.move", json!({"ids": [id], "dx": far, "dy": 0}));
    let added = run(&mut s, "library.add", json!({"kind": "graphic", "ids": [id]}));
    let lib = added["library"].as_str().unwrap();
    let item = added["id"].as_str().unwrap();
    let graphic = &s.libraries.get(lib).unwrap().graphics[0];
    let bytes = vectorcraft_format::base64_decode(&graphic.data).unwrap();
    let stored = vectorcraft_format::load(&bytes).unwrap();
    let children = stored.layers[0].children().unwrap();
    assert_eq!(children.len(), 1);
    let bounds = children[0].geometric_bounds().unwrap();
    assert!(bounds.x0 > MAX_COORD);
    assert_eq!(stored.artboards.len(), 1);
    let board = stored.artboards[0].rect;
    assert!(board.x0 < bounds.x0 && board.x1 > bounds.x1 && board.y0 < bounds.y0 && board.y1 > bounds.y1);
    run(&mut s, "file.new", json!({"canvas": "infinite"}));
    let placed = run(&mut s, "library.use", json!({"library": lib, "kind": "graphic", "item": item, "center": [far, 100]}));
    assert_eq!(objects(&s), 1);
    let id = NodeId(placed["ids"][0].as_u64().unwrap());
    let bounds = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    assert!(bounds.x0 > MAX_COORD && bounds.width() > 0.0 && bounds.height() > 0.0);
}

/// Art that ends right at a canvas's edge is added: the 1 pt margin of its artboard stops at the
/// canvas, and the stored document has the canvas the art needs.
#[test]
fn art_at_the_edge_of_the_canvas_goes_into_a_library() {
    for (kind, limit) in [(CanvasKind::Standard, MAX_COORD), (CanvasKind::Infinite, MAX_COORD_INFINITE)] {
        let mut s = session();
        run(&mut s, "document.setup", json!({"canvas": kind.key()}));
        let id = run(&mut s, "shape.rectangle", json!({"x": limit - 40.0, "y": 10, "width": 40, "height": 30}))["id"].clone();
        let added = run(&mut s, "library.add", json!({"kind": "graphic", "ids": [id]}));
        let graphic = &s.libraries.get(added["library"].as_str().unwrap()).unwrap().graphics[0];
        let stored = vectorcraft_format::load(&vectorcraft_format::base64_decode(&graphic.data).unwrap()).unwrap();
        assert_eq!(stored.canvas, kind);
        assert_eq!(stored.layers[0].children().unwrap().len(), 1, "{kind:?}");
        let board = stored.artboards[0].rect;
        assert!(board.x1 == limit && board.x0 < limit - 40.0, "{kind:?}: {board:?}");
    }
}

/// A color without a swatch is named by its values in its own model (hex only for RGB), and a
/// process swatch dropped on the panel keeps its name, as a spot swatch does (#11410).
#[test]
fn a_cmyk_color_is_named_by_its_values_and_a_process_swatch_keeps_its_name() {
    let mut s = session();
    let lib = run(&mut s, "library.create", json!({}))["id"].as_str().unwrap().to_string();
    let cmyk = json!({"c": 10, "m": 20, "y": 30, "k": 0});
    let r = run(&mut s, "library.add", json!({"library": lib, "kind": "fillColor", "color": cmyk}));
    assert_eq!(r["name"], "C=10 M=20 Y=30 K=0");
    let r = run(&mut s, "library.add", json!({"library": lib, "kind": "fillColor", "color": {"gray": 40}}));
    assert_eq!(r["name"], "Gray K=40");
    let r = run(&mut s, "library.add", json!({"library": lib, "kind": "fillColor", "color": {"l": 52, "a": 70, "b": -30}}));
    assert_eq!(r["name"], "L=52 a=70 b=-30");
    let teal = json!({"c": 80, "m": 0, "y": 40, "k": 10});
    run(&mut s, "swatch.new", json!({"name": "Brand Teal", "color": teal, "keepModel": true}));
    let r = run(&mut s, "library.add", json!({"library": lib, "kind": "fillColor", "color": teal, "swatch": "Brand Teal"}));
    assert_eq!(r["name"], "Brand Teal");
    let got = run(&mut s, "library.get", json!({"library": lib}));
    assert_eq!(got["colors"][3]["spot"], Value::Null, "a process swatch stays a process colour");
    // The selection's color is named the same way.
    let a = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"color": {"c": 0, "m": 60, "y": 90, "k": 5}, "ids": [a]}));
    run(&mut s, "select.set", json!({"ids": [a]}));
    assert_eq!(run(&mut s, "library.add", json!({"library": lib, "kind": "fillColor"}))["name"], "C=0 M=60 Y=90 K=5");
}

#[test]
fn colours_come_from_the_selection_and_paint_it() {
    let mut s = session();
    let lib = run(&mut s, "library.create", json!({}))["id"].as_str().unwrap().to_string();
    let a = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"color": "#123456", "ids": [a]}));
    run(&mut s, "paint.setStroke", json!({"color": "#abcdef", "ids": [a]}));
    run(&mut s, "select.set", json!({"ids": [a]}));
    assert_eq!(run(&mut s, "library.add", json!({"library": lib, "kind": "fillColor"}))["name"], "#123456");
    assert_eq!(run(&mut s, "library.add", json!({"library": lib, "kind": "strokeColor"}))["name"], "#abcdef");
    assert_eq!(run(&mut s, "library.add", json!({"library": lib, "kind": "fillColor"}))["existing"], true);
    let b = run(&mut s, "shape.rectangle", json!({"x": 50, "y": 0, "width": 20, "height": 20}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [b]}));
    run(&mut s, "library.use", json!({"library": lib, "kind": "fillColor", "item": "#123456"}));
    run(&mut s, "library.use", json!({"library": lib, "kind": "fillColor", "item": "#123456", "to": "stroke"}));
    assert_eq!(hex_of(&s, &b, false), "#123456");
    assert_eq!(hex_of(&s, &b, true), "#123456");
    assert!(s.execute("library.use", &json!({"library": lib, "kind": "fillColor", "item": "#nope"})).is_err());
}

/// The spot swatch of object `id`'s fill: its name, whether it is spot, the paint's tint.
fn spot_of(s: &Session, id: &Value) -> (String, bool, f32) {
    match paint_of(s, id, false) {
        vectorcraft_color::Paint::Solid { swatch: Some(name), tint, .. } => {
            let spot = s.doc().unwrap().doc.swatch(&name).is_some_and(|w| w.spot);
            (name, spot, tint)
        }
        other => panic!("not linked to a swatch: {other:?}"),
    }
}

/// A spot colour added to a library keeps its ink, kept in the library's file: used in a new
/// document (or after its own was closed) it adds the spot swatch of that name and colour and
/// links the paint to it, at its tint; one the document has already is reused (#5812).
#[test]
fn a_spot_colour_stays_spot_in_another_document() {
    let dir = std::env::temp_dir().join(format!("vc-libraries-spot-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let folder = dir.to_string_lossy().to_string();
    let mut s = session();
    s.libraries.set_dir(Some(folder.clone()));
    let lib = run(&mut s, "library.create", json!({"name": "Inks"}))["id"].as_str().unwrap().to_string();
    let ink = vectorcraft_color::Color::cmyk(0.0, 1.0, 0.0, 0.0);
    run(&mut s, "swatch.new", json!({"name": "Kiss-cut", "color": ink, "spot": true}));
    let a = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Kiss-cut", "ids": [a]}));
    run(&mut s, "select.set", json!({"ids": [a]}));
    assert_eq!(run(&mut s, "library.add", json!({"library": lib, "kind": "fillColor"}))["name"], "Kiss-cut");
    // A swatch dropped on the panel: its colour with its spot swatch's name and tint.
    let r = run(&mut s, "library.add", json!({"library": lib, "kind": "fillColor", "color": ink, "swatch": "Kiss-cut", "tint": 40, "name": "Light"}));
    assert_eq!(r["existing"], false, "a tint is another colour");
    // The same colour as a process colour is another item.
    run(&mut s, "paint.setFill", json!({"color": ink, "ids": [a]}));
    assert_eq!(run(&mut s, "library.add", json!({"library": lib, "kind": "fillColor"}))["existing"], false);
    run(&mut s, "file.close", json!({}));

    // Another session reads the library's file into a new document.
    let mut t = session();
    t.libraries.set_dir(Some(folder));
    let got = run(&mut t, "library.get", json!({"library": "Inks"}));
    assert_eq!(got["colors"][0]["spot"], "Kiss-cut");
    assert_eq!(got["colors"][2]["spot"], Value::Null);
    let b = run(&mut t, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].clone();
    run(&mut t, "select.set", json!({"ids": [b]}));
    run(&mut t, "library.use", json!({"library": "Inks", "kind": "fillColor", "item": "Kiss-cut"}));
    assert_eq!(spot_of(&t, &b), ("Kiss-cut".to_string(), true, 1.0));
    let doc = &t.doc().unwrap().doc;
    assert_eq!(doc.swatch("Kiss-cut").unwrap().paint.color(), Some(ink), "the ink keeps its values");
    assert!(doc.spot_names().contains(&"Kiss-cut".to_string()));
    // Its tint links to the same swatch: none is added again.
    let swatches = doc.swatches.len();
    run(&mut t, "library.use", json!({"library": "Inks", "kind": "fillColor", "item": "Light"}));
    let (name, spot, tint) = spot_of(&t, &b);
    assert_eq!((name.as_str(), spot), ("Kiss-cut", true));
    assert!((tint - 0.4).abs() < 1e-4, "{tint}");
    assert_eq!(t.doc().unwrap().doc.swatches.len(), swatches);
    // One undo step takes back the new swatch along with the paint.
    run(&mut t, "edit.undo", json!({}));
    run(&mut t, "edit.undo", json!({}));
    assert!(t.doc().unwrap().doc.swatch("Kiss-cut").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The fill (`stroke`: stroke) paint of object `id`.
fn paint_of(s: &Session, id: &Value, stroke: bool) -> vectorcraft_color::Paint {
    let n = s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().clone();
    if stroke { n.appearance.stroke().unwrap().paint.clone() } else { n.appearance.fill().unwrap().paint.clone() }
}

/// The gradient of paint `p`.
fn gradient(p: &vectorcraft_color::Paint) -> &vectorcraft_color::GradientPaint {
    match p {
        vectorcraft_color::Paint::Gradient(g) => g,
        other => panic!("not a gradient: {other:?}"),
    }
}

/// A gradient added from a placed fill keeps its stops, kind and angle without the placement, and
/// paints another object's fill or stroke with the same stops; a gradient swatch adds under its
/// name.
#[test]
fn a_gradient_goes_into_a_library_and_paints_another_object() {
    let mut s = session();
    let lib = run(&mut s, "library.create", json!({}))["id"].as_str().unwrap().to_string();
    let a = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 20}))["id"].clone();
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 0.4, "color": "#00ff00", "opacity": 0.5, "midpoint": 0.3}, {"offset": 1, "color": "#0000ff"}]);
    let g = json!({"kind": "radial", "stops": stops, "start": [0, 0], "end": [40, 20]});
    run(&mut s, "paint.setFill", json!({"gradient": g, "ids": [a]}));
    run(&mut s, "select.set", json!({"ids": [a]}));
    assert!(s.execute("library.add", &json!({"library": lib, "kind": "strokeGradient"})).is_err(), "its stroke is solid");
    let added = run(&mut s, "library.add", json!({"library": lib, "kind": "fillGradient"}));
    assert_eq!((added["name"].as_str(), added["existing"].as_bool()), (Some("Gradient"), Some(false)));
    assert_eq!(run(&mut s, "library.add", json!({"library": lib, "kind": "fillGradient"}))["existing"], true);
    let source = gradient(&paint_of(&s, &a, false)).clone();
    // In another document: a rectangle's fill, then its stroke.
    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    let b = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 80}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [b]}));
    let r = run(&mut s, "library.use", json!({"library": lib, "kind": "fillGradient", "item": "Gradient"}));
    assert_eq!(r["kind"], "fillGradient");
    let fill = gradient(&paint_of(&s, &b, false)).clone();
    assert_eq!(fill.gradient, source.gradient, "the same kind and stops");
    assert_eq!((fill.angle, fill.geom), (source.angle, None), "fitted to the object it paints");
    run(&mut s, "library.use", json!({"library": lib, "kind": "fillGradient", "item": "Gradient", "to": "stroke"}));
    assert_eq!(gradient(&paint_of(&s, &b, true)).gradient, source.gradient);
    // A gradient swatch adds under its name.
    run(&mut s, "swatch.new", json!({"name": "Dusk", "gradient": {"stops": [{"offset": 0, "color": "#ffcc00"}, {"offset": 1, "color": "#cc3300"}]}}));
    assert_eq!(run(&mut s, "library.add", json!({"library": lib, "kind": "fillGradient", "swatch": "Dusk"}))["name"], "Dusk");
    assert!(s.execute("library.add", &json!({"library": lib, "kind": "fillGradient", "swatch": "White"})).is_err(), "not a gradient swatch");
    let got = run(&mut s, "library.get", json!({"library": lib}));
    let names: Vec<&str> = got["gradients"].as_array().unwrap().iter().map(|g| g["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Gradient", "Dusk"]);
    assert!(s.execute("library.use", &json!({"library": lib, "kind": "fillGradient", "item": "Nope"})).is_err());
}

/// Compound paths, groups and colorized objects add the paint their Fill proxy shows: a color by
/// its hex, a gradient with its stops.
#[test]
fn colors_and_gradients_come_from_compound_paths_groups_and_colorized_objects() {
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Node, NodeKind};
    let mut s = session();
    let lib = run(&mut s, "library.create", json!({}))["id"].as_str().unwrap().to_string();
    let solid = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].clone();
    let graded = run(&mut s, "shape.rectangle", json!({"x": 30, "y": 0, "width": 20, "height": 20}))["id"].clone();
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 0.5, "color": "#00ff00"}, {"offset": 1, "color": "#0000ff"}]);
    run(&mut s, "paint.setFill", json!({"color": "#123456", "ids": [solid]}));
    run(&mut s, "paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}, "ids": [graded]}));
    let sources = [NodeId(solid.as_u64().unwrap()), NodeId(graded.as_u64().unwrap())];
    // For each source: a compound path and a group painted as it is, and a gray rectangle
    // colorized with its fill.
    let mut made: Vec<(NodeId, bool)> = vec![];
    s.edit("Make", |d, _| {
        let l = d.layers[0].id;
        for (k, src) in sources.into_iter().enumerate() {
            let source = d.node(src).unwrap().clone();
            let fill = source.appearance.fill().unwrap().paint.clone();
            let gradient = matches!(fill, Paint::Gradient(_));
            let member = |d: &mut vectorcraft_doc::Document| {
                let mut m = source.clone();
                (m.id, m.appearance) = (d.alloc_id(), Default::default());
                Arc::new(m)
            };
            let (a, b) = (member(d), member(d));
            let mut compound = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![a], rule: Default::default() });
            let mut group = Node::group(d.alloc_id(), vec![b]);
            compound.appearance = source.appearance.clone();
            group.appearance = source.appearance.clone();
            let mut colorized = source.clone();
            colorized.id = d.alloc_id();
            colorized.appearance.set_fill(Paint::solid(Color::rgb8(128, 128, 128)));
            colorized.extras_mut().colorize = Some(Box::new(fill));
            for (j, n) in [compound, group, colorized].into_iter().enumerate() {
                made.push((n.id, gradient));
                d.insert(Some(l), 2 + 3 * k + j, n).unwrap();
            }
        }
        Ok(())
    })
    .unwrap();
    for (id, gradient) in made {
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        if gradient {
            run(&mut s, "library.add", json!({"library": lib, "kind": "fillGradient"}));
            let got = run(&mut s, "library.get", json!({"library": lib}));
            let last = &got["gradients"].as_array().unwrap().last().unwrap()["gradient"]["gradient"]["stops"];
            assert_eq!(last.as_array().map(Vec::len), Some(3), "{id:?}: {got}");
        } else {
            let added = run(&mut s, "library.add", json!({"library": lib, "kind": "fillColor"}));
            assert_eq!(added["name"], "#123456", "{id:?}");
        }
    }
}

/// A gradient added from an object that was rotated keeps the direction it shows there.
#[test]
fn a_gradient_from_rotated_art_keeps_its_direction() {
    let mut s = session();
    let lib = run(&mut s, "library.create", json!({}))["id"].as_str().unwrap().to_string();
    let a = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 20}))["id"].clone();
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    run(&mut s, "paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}, "ids": [a]}));
    run(&mut s, "select.set", json!({"ids": [a]}));
    run(&mut s, "object.rotate", json!({"angle": 90}));
    let shown = gradient(&paint_of(&s, &a, false)).geom.expect("placed by the rotation").angle_deg();
    assert!((shown.abs() - 90.0).abs() < 1e-6, "{shown}");
    run(&mut s, "library.add", json!({"library": lib, "kind": "fillGradient"}));
    let got = run(&mut s, "library.get", json!({"library": lib}));
    let angle = got["gradients"][0]["gradient"]["angle"].as_f64().unwrap();
    assert!((angle - shown).abs() < 1e-6, "{angle} vs {shown}");
}

/// A radial gradient keeps its aspect ratio and focal point in a library, in the library's exported file and on an
/// object of another size, also when it was placed on its art. Gradients that differ in these alone are two items.
#[test]
fn a_library_gradient_keeps_its_aspect_ratio_and_focal_point() {
    let mut s = session();
    let lib = run(&mut s, "library.create", json!({"name": "Shapes"}))["id"].clone();
    let a = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 20}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [a]}));
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    let round = json!({"kind": "radial", "stops": stops});
    let oval = json!({"kind": "radial", "stops": stops, "aspect": 50, "focalOffset": [0.4, -0.2]});
    for (name, gradient, existing) in [("Round", &round, false), ("Oval", &oval, false), ("Same", &oval, true)] {
        run(&mut s, "paint.setFill", json!({"gradient": gradient, "ids": [a]}));
        let added = run(&mut s, "library.add", json!({"library": lib, "kind": "fillGradient", "name": name}));
        assert_eq!(added["existing"], existing, "{name}: {added}");
    }
    let shape = |s: &Session, id: &Value| gradient(&paint_of(s, id, false)).own_shape().expect("an aspect ratio and a focal point");
    let fitted = shape(&s, &a);
    run(&mut s, "object.scale", json!({"sx": 150, "sy": 250}));
    assert!(gradient(&paint_of(&s, &a, false)).geom.is_some(), "the scaling places the gradient");
    let placed = shape(&s, &a);
    run(&mut s, "library.add", json!({"library": lib, "kind": "fillGradient", "name": "Placed"}));

    let data = run(&mut s, "library.export", json!({"library": lib}))["data"].clone();
    let copy = run(&mut s, "library.import", json!({"data": data}))["id"].clone();
    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    let b = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 90}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [b]}));
    for (library, what) in [(&lib, "the library"), (&copy, "its exported file")] {
        for (item, want) in [("Oval", fitted), ("Placed", placed)] {
            run(&mut s, "library.use", json!({"library": library, "kind": "fillGradient", "item": item}));
            // The object is 80 by 90 points, with its center at (140, 145).
            let fit = gradient(&paint_of(&s, &b, false)).geom.expect("a placement on the object");
            assert!(fit.start.distance(craft_geom::Point::new(140.0, 145.0)) < 1e-6, "{item} from {what} is centered: {fit:?}");
            assert!((fit.start.distance(fit.end) - 45.0).abs() < 1e-6, "{item} from {what} fits the object: {fit:?}");
            let (got, focal, want_focal) = (shape(&s, &b), shape(&s, &b).focal.unwrap(), want.focal.unwrap());
            assert!((got.aspect - want.aspect).abs() < 1e-6, "{item} from {what}: {} is not {}", got.aspect, want.aspect);
            assert!(focal.distance(want_focal) < 1e-6, "{item} from {what}: {focal:?} is not {want_focal:?}");
        }
        run(&mut s, "library.use", json!({"library": library, "kind": "fillGradient", "item": "Round"}));
        assert_eq!(gradient(&paint_of(&s, &b, false)).own_shape(), None, "a round gradient from {what}");
    }
}

/// The shape of a gradient in a library's file is put in range: its aspect ratio, and a focal point that is not in the
/// gradient. The focal point of a gradient whose aspect ratio is put in range keeps its place in the gradient. The
/// library has the focal point where it is on the objects.
#[test]
fn a_library_gradient_with_a_shape_out_of_range_is_put_in_range() {
    use craft_geom::Point;
    use vectorcraft_color::{GradientGeom, GradientPaint};

    let mut s = session();
    let a = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 20}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [a]}));
    run(&mut s, "paint.setFill", json!({"gradient": {"kind": "radial", "aspect": 50, "focalOffset": [0.4, -0.2]}, "ids": [a]}));
    let good = gradient(&paint_of(&s, &a, false)).clone();
    let shape = good.own_shape().expect("an aspect ratio and a focal point");
    // Where the focal point is in the gradient, in radii along and across its vector.
    let place = |shape: &GradientGeom| {
        let frame = shape.unit_frame().expect("a vector with a length");
        shape.focal.map(|focal| frame.inverse() * focal)
    };
    let with_focal_at = |shape: GradientGeom, place: Point| GradientGeom { focal: shape.unit_frame().map(|frame| frame * place), ..shape };
    let off_center = Point::new(0.3, 0.5);
    let far = GradientGeom { focal: Some(Point::new(50.0, -40.0)), ..shape };
    let outside = place(&far).expect("a focal point");
    assert!(outside.to_vec2().hypot() > 1.0, "{outside:?}");
    let edge = Point::new(0.0, 1.0);
    let widest = *GradientGeom::ASPECT_RANGE.end();
    for (what, shape, aspect, want) in [
        ("a huge aspect ratio", with_focal_at(GradientGeom { aspect: 1e4, ..shape }, off_center), widest, Some(off_center)),
        ("a focal point far away", far, shape.aspect, Some(outside)),
        ("a focal point on the edge", with_focal_at(shape, edge), shape.aspect, Some(edge)),
        ("a vector without a length", GradientGeom { end: shape.start, ..shape }, shape.aspect, None),
    ] {
        let paint = GradientPaint { shape: Some(shape), geom: None, ..good.clone() };
        let file = json!({"name": "Odd", "gradients": [{"name": "Odd", "gradient": paint}]});
        let lib = run(&mut s, "library.import", json!({"data": file.to_string()}))["id"].clone();
        run(&mut s, "library.use", json!({"library": lib, "kind": "fillGradient", "item": "Odd"}));
        let used = gradient(&paint_of(&s, &a, false)).clone();
        assert_eq!(used.gradient, good.gradient, "{what}");
        let data = run(&mut s, "library.export", json!({"library": lib}))["data"].clone();
        let file: Value = serde_json::from_str(data.as_str().unwrap()).unwrap();
        let kept: GradientPaint = serde_json::from_value(file["gradients"][0]["gradient"].clone()).unwrap();
        let [kept, used] = [("in the library", kept), ("on the object", used)].map(|(at, paint)| {
            let got = paint.own_shape().unwrap_or_else(|| panic!("{what} {at}: a round gradient"));
            assert!((got.aspect - aspect).abs() < 1e-6, "{what} {at}: {} is not {aspect}", got.aspect);
            let focal = place(&got);
            assert_eq!(focal.is_some(), want.is_some(), "{what} {at}: {focal:?}");
            focal.unwrap_or_default().to_vec2()
        });
        assert!((kept - used).hypot() < 1e-6, "{what}: the focal point is at {kept:?} in the library and at {used:?} on the object");
        let want = want.unwrap_or_default().to_vec2();
        if want.hypot() < 1.0 {
            assert!((kept - want).hypot() < 1e-6, "{what}: {kept:?} is not {want:?}");
        } else {
            // It is pulled to just inside the edge, in the same direction.
            assert!((0.9..1.0).contains(&kept.hypot()), "{what}: {kept:?}");
            assert!((kept.normalize() - want.normalize()).hypot() < 1e-6, "{what}: {kept:?} is not toward {want:?}");
        }
    }
}

/// Type's fill is its characters' paint: a gradient or a color on selected type is what it adds,
/// not the default for new art.
#[test]
fn type_adds_the_paint_of_its_characters() {
    let mut s = session();
    let lib = run(&mut s, "library.create", json!({}))["id"].as_str().unwrap().to_string();
    let t = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Hi"}))["id"].clone();
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    run(&mut s, "paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}, "ids": [t]}));
    run(&mut s, "paint.setStroke", json!({"color": "#00ff00", "ids": [t]}));
    // The defaults for new art differ from the type's paint.
    run(&mut s, "select.set", json!({"ids": []}));
    run(&mut s, "paint.setFill", json!({"color": "#123456"}));
    run(&mut s, "paint.setStroke", json!({"color": "#654321"}));
    run(&mut s, "select.set", json!({"ids": [t]}));
    run(&mut s, "library.add", json!({"library": lib, "kind": "fillGradient"}));
    run(&mut s, "library.add", json!({"library": lib, "kind": "strokeColor"}));
    let got = run(&mut s, "library.get", json!({"library": lib}));
    assert_eq!(got["gradients"][0]["gradient"]["gradient"]["stops"].as_array().map(Vec::len), Some(2), "{got}");
    assert_eq!(got["colors"][0]["name"].as_str().map(str::to_lowercase).as_deref(), Some("#00ff00"), "{got}");
    // Rotated type: the gradient keeps the direction it shows in the document.
    run(&mut s, "object.rotate", json!({"angle": 90}));
    let shown = s.doc().unwrap().doc.node(NodeId(t.as_u64().unwrap())).unwrap().proxy_gradient(false, None).unwrap().1.angle_deg();
    assert!((shown.abs() - 90.0).abs() < 1e-6, "{shown}");
    run(&mut s, "library.add", json!({"library": lib, "kind": "fillGradient"}));
    let got = run(&mut s, "library.get", json!({"library": lib}));
    let angle = got["gradients"].as_array().unwrap().last().unwrap()["gradient"]["angle"].as_f64().unwrap();
    assert!((angle - shown).abs() < 1e-6, "{angle} vs {shown}");
}

/// Pattern `name` made from object `id`, in a 20-point tile.
fn make_pattern(s: &mut Session, id: &Value, name: &str) {
    run(s, "select.set", json!({"ids": [id]}));
    run(s, "object.pattern.make", json!({"name": name, "width": 20, "height": 20}));
    run(s, "object.pattern.done", json!({}));
}

/// A pattern added from a fill comes with its art; used in a new document it defines the pattern
/// and its swatch and paints the selection in one undo step, used again it reuses that pattern,
/// and a document whose pattern of that name differs gets it under another name.
#[test]
fn a_pattern_item_defines_its_pattern_in_a_new_document() {
    let mut s = session();
    let lib = run(&mut s, "library.create", json!({}))["id"].as_str().unwrap().to_string();
    let dot = run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"color": "#cc3300", "ids": [dot]}));
    make_pattern(&mut s, &dot, "Dots");
    let a = run(&mut s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Dots", "ids": [a]}));
    run(&mut s, "select.set", json!({"ids": [a]}));
    assert!(s.execute("library.add", &json!({"library": lib, "kind": "strokePattern"})).is_err(), "its stroke is solid");
    let added = run(&mut s, "library.add", json!({"library": lib, "kind": "fillPattern"}));
    assert_eq!((added["name"].as_str(), added["existing"].as_bool()), (Some("Dots"), Some(false)));
    assert_eq!(run(&mut s, "library.add", json!({"library": lib, "kind": "fillPattern", "swatch": "Dots"}))["existing"], true);
    let got = run(&mut s, "library.get", json!({"library": lib}));
    assert!(!got["patterns"][0]["thumbnail"].as_str().unwrap().is_empty(), "a thumbnail of the pattern");
    let art = s.doc().unwrap().doc.pattern("Dots").unwrap().art.clone();
    // A new document has no pattern until the item is used.
    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    let b = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 80}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [b]}));
    let undo = s.doc().unwrap().history.undo.len();
    assert!(s.doc().unwrap().doc.pattern("Dots").is_none());
    let r = run(&mut s, "library.use", json!({"library": lib, "kind": "fillPattern", "item": "Dots"}));
    assert_eq!((r["kind"].as_str(), r["pattern"].as_str()), (Some("fillPattern"), Some("Dots")));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.pattern("Dots").unwrap().art.len(), art.len());
    assert!(d.swatch("Dots").is_some(), "its swatch comes along");
    assert!(matches!(paint_of(&s, &b, false), vectorcraft_color::Paint::Pattern { ref pattern, .. } if pattern == "Dots"));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    // Used again, on the stroke: the same pattern.
    run(&mut s, "library.use", json!({"library": lib, "kind": "fillPattern", "item": "Dots", "to": "stroke"}));
    assert!(matches!(paint_of(&s, &b, true), vectorcraft_color::Paint::Pattern { ref pattern, .. } if pattern == "Dots"));
    assert_eq!(s.doc().unwrap().doc.patterns.len(), 1);
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().doc.pattern("Dots").is_none(), "undone with the paint");
    // Another document's own "Dots" stays; the library's comes in under another name.
    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    let sq = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    // Painted unlike the library's pattern, so that this document's "Dots" differs from it.
    run(&mut s, "paint.setFill", json!({"color": "#0044aa", "ids": [sq]}));
    run(&mut s, "paint.setStroke", json!({"none": true, "ids": [sq]}));
    make_pattern(&mut s, &sq, "Dots");
    let c = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 80}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [c]}));
    let r = run(&mut s, "library.use", json!({"library": lib, "kind": "fillPattern", "item": "Dots"}));
    let renamed = r["pattern"].as_str().unwrap().to_string();
    assert_ne!(renamed, "Dots");
    assert!(matches!(paint_of(&s, &c, false), vectorcraft_color::Paint::Pattern { ref pattern, .. } if *pattern == renamed));
    assert_eq!(s.doc().unwrap().doc.patterns.len(), 2);
}

/// A library holding pattern "Dots", whose tile is painted with pattern "Checks", renamed `name` →
/// the library, with the document that defines both patterns open.
fn renamed_dots(s: &mut Session, name: &str) -> String {
    let lib = run(s, "library.create", json!({}))["id"].as_str().unwrap().to_string();
    let square = run(s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 6, "height": 6}))["id"].clone();
    make_pattern(s, &square, "Checks");
    let dot = run(s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    run(s, "paint.setFill", json!({"swatch": "Checks", "ids": [dot]}));
    make_pattern(s, &dot, "Dots");
    run(s, "library.add", json!({"library": lib, "kind": "fillPattern", "swatch": "Dots"}));
    run(s, "library.renameItem", json!({"library": lib, "kind": "fillPattern", "item": "Dots", "name": name}));
    lib
}

/// The document's pattern names, in name order.
fn pattern_names(s: &Session) -> Vec<String> {
    let mut names: Vec<String> = s.doc().unwrap().doc.patterns.iter().map(|p| p.name.clone()).collect();
    names.sort();
    names
}

/// The pattern the fill of the first object of `pattern`'s tile paints with.
fn tile_pattern(s: &Session, pattern: &str) -> String {
    match s.doc().unwrap().doc.pattern(pattern).unwrap().art[0].appearance.fill_paint() {
        vectorcraft_color::Paint::Pattern { pattern, .. } => pattern,
        p => panic!("the tile is not painted with a pattern: {p:?}"),
    }
}

/// A renamed pattern item comes into a new document under its new name, its swatch too, in one
/// undo step, and is reused the next time; the document it was added from, which holds the pattern
/// under its first name, keeps using that one.
#[test]
fn a_renamed_pattern_item_comes_in_under_its_new_name() {
    let mut s = session();
    let lib = renamed_dots(&mut s, "Spots");
    let item = json!({"library": lib, "kind": "fillPattern", "item": "Spots"});
    let b = run(&mut s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [b]}));
    assert_eq!(run(&mut s, "library.use", item.clone())["pattern"], "Dots", "the pattern there is reused");
    assert_eq!(pattern_names(&s), ["Checks", "Dots"]);

    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    let c = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 80}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [c]}));
    let undo = s.doc().unwrap().history.undo.len();
    assert_eq!(run(&mut s, "library.use", item.clone())["pattern"], "Spots");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    assert_eq!(pattern_names(&s), ["Checks", "Spots"]);
    let doc = &s.doc().unwrap().doc;
    assert!(doc.swatch("Spots").is_some() && doc.swatch("Dots").is_none(), "its swatch has the new name");
    assert!(matches!(paint_of(&s, &c, false), vectorcraft_color::Paint::Pattern { ref pattern, .. } if pattern == "Spots"));
    assert_eq!(tile_pattern(&s, "Spots"), "Checks");
    assert_eq!(run(&mut s, "library.use", item)["pattern"], "Spots");
    assert_eq!(pattern_names(&s), ["Checks", "Spots"], "used again, the pattern is reused");

    // Added back, it is the item the library has; another pattern is a new item.
    let r = run(&mut s, "library.add", json!({"library": lib, "kind": "fillPattern", "swatch": "Spots"}));
    assert_eq!((r["name"].as_str(), r["existing"].as_bool()), (Some("Spots"), Some(true)));
    let r = run(&mut s, "library.add", json!({"library": lib, "kind": "fillPattern", "swatch": "Checks"}));
    assert_eq!((r["name"].as_str(), r["existing"].as_bool()), (Some("Checks"), Some(false)));

    // Renamed once more, the item still uses the pattern it brought before.
    run(&mut s, "library.renameItem", json!({"library": lib, "kind": "fillPattern", "item": "Spots", "name": "Blobs"}));
    let r = run(&mut s, "library.use", json!({"library": lib, "kind": "fillPattern", "item": "Blobs"}));
    assert_eq!(r["pattern"], "Spots");
    assert_eq!(pattern_names(&s), ["Checks", "Spots"]);
}

/// A pattern item whose name is over 256 characters, as an imported file's second pattern of a
/// 256-character name is, comes into the document under its whole name.
#[test]
fn a_library_pattern_with_a_long_name_keeps_it_in_the_document() {
    let mut s = session();
    let long = "n".repeat(256);
    let id = renamed_dots(&mut s, &long);
    let mut lib = s.libraries.get(&id).unwrap().clone();
    lib.patterns.push(lib.patterns[0].clone());
    let id = run(&mut s, "library.import", json!({"data": serde_json::to_string(&lib).unwrap()}))["id"].clone();
    let second = format!("{long} 2");
    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    for time in ["first", "second"] {
        let r = run(&mut s, "library.use", json!({"library": id, "kind": "fillPattern", "item": second}));
        assert_eq!(r["pattern"], second, "{time}");
        assert_eq!(pattern_names(&s), ["Checks", &second], "{time}");
    }
}

/// A renamed pattern item without a thumbnail, or with one of the same size whose other bytes
/// differ, as a library file can hold, is found when its pattern is added back.
#[test]
fn a_renamed_pattern_item_with_no_thumbnail_or_one_written_another_way_is_found_when_added_back() {
    let mut s = session();
    let id = renamed_dots(&mut s, "Spots");
    let lib = s.libraries.get(&id).unwrap().clone();
    // The signature and the header chunk stay.
    let mut rewritten = vectorcraft_format::base64_decode(&lib.patterns[0].thumbnail).unwrap();
    rewritten.truncate(33);
    rewritten.extend(b"the pixels, compressed another way");
    for thumbnail in [String::new(), vectorcraft_format::base64_encode(&rewritten)] {
        let mut lib = lib.clone();
        lib.patterns[0].thumbnail = thumbnail.clone();
        let id = run(&mut s, "library.import", json!({"data": serde_json::to_string(&lib).unwrap()}))["id"].as_str().unwrap().to_string();
        assert_eq!(s.libraries.get(&id).unwrap().patterns[0].thumbnail, thumbnail, "the import keeps it");
        run(&mut s, "file.new", json!({"width": 300, "height": 300}));
        run(&mut s, "library.use", json!({"library": id, "kind": "fillPattern", "item": "Spots"}));
        let r = run(&mut s, "library.add", json!({"library": id, "kind": "fillPattern", "swatch": "Spots"}));
        assert_eq!((r["name"].as_str(), r["existing"].as_bool()), (Some("Spots"), Some(true)));
    }
}

/// A renamed pattern item whose tile is painted with a pattern that came in under a numbered name,
/// because the document has another one of its name, is found when its pattern is added back.
#[test]
fn a_renamed_pattern_item_is_found_when_the_pattern_in_its_tile_got_a_number() {
    let mut s = session();
    let lib = renamed_dots(&mut s, "Spots");
    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    let round = run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 8, "height": 8}))["id"].clone();
    make_pattern(&mut s, &round, "Checks");
    run(&mut s, "library.use", json!({"library": lib, "kind": "fillPattern", "item": "Spots"}));
    assert_eq!(pattern_names(&s), ["Checks", "Checks 2", "Spots"]);
    assert_eq!(tile_pattern(&s, "Spots"), "Checks 2");
    let r = run(&mut s, "library.add", json!({"library": lib, "kind": "fillPattern", "swatch": "Spots"}));
    assert_eq!((r["name"].as_str(), r["existing"].as_bool()), (Some("Spots"), Some(true)));
}

/// An item of a library file whose document also holds a pattern nothing paints with, under the
/// item's name, paints with its own pattern, which comes in under a numbered name.
#[test]
fn a_pattern_item_is_not_mixed_up_with_an_unused_pattern_of_its_name() {
    let mut s = session();
    let id = renamed_dots(&mut s, "Spots");
    let mut lib = s.libraries.get(&id).unwrap().clone();
    let item = &mut lib.patterns[0];
    let mut doc = vectorcraft_format::load(&vectorcraft_format::base64_decode(&item.data).unwrap()).unwrap();
    doc.patterns.push(vectorcraft_doc::PatternDef::new("Spots", vec![]));
    item.data = vectorcraft_format::base64_encode(&vectorcraft_format::save(&doc, false));
    let unused = run(&mut s, "library.import", json!({"data": serde_json::to_string(&lib).unwrap()}))["id"].clone();
    let unused = json!({"library": unused, "kind": "fillPattern", "item": "Spots"});
    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    assert_eq!(run(&mut s, "library.use", unused.clone())["pattern"], "Spots 2");
    assert_eq!(pattern_names(&s), ["Checks", "Spots 2"]);
    assert_eq!(tile_pattern(&s, "Spots 2"), "Checks");

    // A document that holds the item's own pattern as "Spots" uses it.
    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    run(&mut s, "library.use", json!({"library": id, "kind": "fillPattern", "item": "Spots"}));
    assert_eq!(run(&mut s, "library.use", unused)["pattern"], "Spots");
    assert_eq!(pattern_names(&s), ["Checks", "Spots"]);
    assert_eq!(tile_pattern(&s, "Spots"), "Checks");
}

/// A pattern item renamed to the name of a swatch every new document has keeps that name in a
/// document without the swatch, and gets a number in one with it.
#[test]
fn a_pattern_item_named_like_a_default_swatch_keeps_its_name_where_it_is_free() {
    let mut s = session();
    let lib = renamed_dots(&mut s, "Sand");
    for (free, want) in [(true, "Sand"), (false, "Sand 2")] {
        run(&mut s, "file.new", json!({"width": 300, "height": 300}));
        assert!(s.doc().unwrap().doc.swatch("Sand").is_some(), "a new document has the swatch");
        if free {
            run(&mut s, "swatch.delete", json!({"names": ["Sand"]}));
        }
        let r = run(&mut s, "library.use", json!({"library": lib, "kind": "fillPattern", "item": "Sand"}));
        assert_eq!(r["pattern"], want);
        assert_eq!(pattern_names(&s), ["Checks", want]);
    }
}

/// A pattern item renamed to the name of a pattern its own tile is painted with comes in under a
/// numbered name, and its tile keeps that pattern.
#[test]
fn a_pattern_item_named_like_the_pattern_in_its_tile_gets_a_number() {
    let mut s = session();
    let lib = renamed_dots(&mut s, "Checks");
    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    let c = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 80}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [c]}));
    let r = run(&mut s, "library.use", json!({"library": lib, "kind": "fillPattern", "item": "Checks"}));
    assert_eq!(r["pattern"], "Checks 2");
    assert_eq!(pattern_names(&s), ["Checks", "Checks 2"]);
    assert_eq!(tile_pattern(&s, "Checks 2"), "Checks");
}

/// A pattern used in a document that already holds it paints with the pattern even when a color
/// swatch there has the pattern's name (an imported SVG pattern can be named `White`).
#[test]
fn a_pattern_item_paints_its_pattern_over_a_color_swatch_of_its_name() {
    let mut s = session();
    let lib = run(&mut s, "library.create", json!({}))["id"].as_str().unwrap().to_string();
    let dot = run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"color": "#cc3300", "ids": [dot]}));
    make_pattern(&mut s, &dot, "Dots");
    let a = run(&mut s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Dots", "ids": [a]}));
    run(&mut s, "select.set", json!({"ids": [a]}));
    run(&mut s, "library.add", json!({"library": lib, "kind": "fillPattern"}));
    // The swatch named `Dots` becomes a solid color; the pattern of that name stays.
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    for sw in &mut doc.swatches {
        if sw.name == "Dots" {
            sw.paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 1.0, 0.0));
        }
    }
    assert!(doc.pattern("Dots").is_some());
    let b = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [b]}));
    let r = run(&mut s, "library.use", json!({"library": lib, "kind": "fillPattern", "item": "Dots"}));
    let used = r["pattern"].as_str().unwrap().to_string();
    let paint = paint_of(&s, &b, false);
    assert!(matches!(paint, vectorcraft_color::Paint::Pattern { ref pattern, .. } if *pattern == used), "{paint:?}");
}

/// The colors of a `library.get` result, as (name, spot ink, tint).
fn colors_of(got: &Value) -> Vec<(String, Option<String>, f64)> {
    let text = |v: &Value| v.as_str().map(str::to_string);
    got["colors"].as_array().unwrap().iter().map(|c| (text(&c["name"]).unwrap(), text(&c["spot"]), c["tint"].as_f64().unwrap())).collect()
}

/// `swatch.new` with `addToLibrary` puts each new swatch in the library named, under the swatch's
/// name: process colors as they are, a spot swatch and a tint of it with the ink, a gradient
/// without its placement and a pattern with its art. The same contents again are the item there.
#[test]
fn a_new_swatch_is_added_to_a_library_under_its_name() {
    let mut s = session();
    run(&mut s, "library.create", json!({"name": "Client"}));
    let brand = run(&mut s, "library.create", json!({"name": "Brand"}))["id"].clone();

    let r = run(&mut s, "swatch.new", json!({"name": "Sky", "color": "#336699", "addToLibrary": true}));
    assert_eq!(r["library"], json!({"id": brand, "items": [{"kind": "color", "name": "Sky", "existing": false}]}), "the current library");
    let r = run(&mut s, "swatch.new", json!({"name": "Sky", "color": "#336699", "addToLibrary": "brand"}));
    assert_eq!((r["name"].as_str(), &r["library"]["items"][0]["name"]), (Some("Sky 2"), &json!("Sky")), "the same color is one item");
    assert_eq!(r["library"]["items"][0]["existing"], true);
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#cc0066", "spot": true, "addToLibrary": brand}));
    run(&mut s, "swatch.new", json!({"paint": {"swatch": "Ink", "tint": 40}, "addToLibrary": brand}));
    run(&mut s, "swatch.new", json!({"name": "Base", "color": "#000000", "global": true}));
    run(&mut s, "swatch.new", json!({"paint": {"swatch": "Base", "tint": 50}, "addToLibrary": brand}));
    let ramp = json!({"stops": [{"offset": 0, "color": "#ffcc00"}, {"offset": 1, "color": "#cc3300"}], "start": [0, 0], "end": [40, 20]});
    run(&mut s, "swatch.new", json!({"name": "Dusk", "gradient": ramp, "addToLibrary": brand}));
    let dot = run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    make_pattern(&mut s, &dot, "Dots");
    run(&mut s, "swatch.new", json!({"name": "Spots", "pattern": "Dots", "addToLibrary": brand}));

    let got = run(&mut s, "library.get", json!({"library": brand}));
    let colors = colors_of(&got);
    let named: Vec<(&str, Option<&str>)> = colors.iter().map(|(n, ink, _)| (n.as_str(), ink.as_deref())).collect();
    assert_eq!(named, [("Sky", None), ("Ink", Some("Ink")), ("Ink 40%", Some("Ink")), ("Base 50%", None)]);
    assert!((colors[2].2 - 0.4).abs() < 1e-4, "{colors:?}");
    assert_eq!(colors[3].2, 1.0, "a tint of a process color is the color it shows");
    let shown = s.doc().unwrap().doc.swatch("Base 50%").unwrap().paint.color().unwrap();
    assert_eq!(got["colors"][3]["hex"], json!(shown.to_hex()));
    let lib = s.libraries.get(brand.as_str().unwrap()).unwrap();
    assert_eq!((lib.gradients.len(), lib.gradients[0].name.as_str(), lib.gradients[0].gradient.geom), (1, "Dusk", None));
    assert_eq!((lib.patterns.len(), lib.patterns[0].name.as_str(), lib.patterns[0].pattern.as_str()), (1, "Spots", "Dots"));
    assert_eq!(run(&mut s, "library.get", json!({"library": "Client"}))["colors"], json!([]));

    // Another drawing has the name free, the library doesn't: the item is numbered.
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let r = run(&mut s, "swatch.new", json!({"name": "Sky", "color": "#112233", "addToLibrary": brand}));
    assert_eq!((r["name"].as_str(), &r["library"]["items"][0]), (Some("Sky"), &json!({"kind": "color", "name": "Sky 2", "existing": false})));
}

/// Several colors go into the library with the one undo step that makes their swatches. Undoing it
/// leaves the library as it is.
#[test]
fn undoing_new_swatches_leaves_their_library_items() {
    let mut s = session();
    let undo = s.doc().unwrap().history.undo.len();
    let r = run(&mut s, "swatch.new", json!({"colors": ["#112233", "#445566"], "addToLibrary": true}));
    assert_eq!(r["library"]["items"].as_array().map(Vec::len), Some(2));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let got = run(&mut s, "library.get", json!({}));
    assert_eq!(got["name"], "My Library", "made when there is none");
    let names: Vec<String> = colors_of(&got).into_iter().map(|(n, ..)| n).collect();
    assert_eq!(json!(names), r["names"]);
    run(&mut s, "edit.undo", json!({}));
    let doc = &s.doc().unwrap().doc;
    for name in &names {
        assert!(doc.swatch(name).is_none(), "{name}");
    }
    assert_eq!(run(&mut s, "library.get", json!({}))["colors"].as_array().map(Vec::len), Some(2));
}

/// `newLibrary` makes a library with the swatch in it and makes it current, also next to an
/// `addToLibrary` of `false`; a blank name is "My Library".
#[test]
fn a_new_swatch_can_make_its_library() {
    let mut s = session();
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let r = run(&mut s, "swatch.new", json!({"name": "Sky", "color": "#336699", "newLibrary": " Client "}));
    let list = run(&mut s, "library.list", json!({}));
    assert_eq!(list["current"], r["library"]["id"]);
    let got = run(&mut s, "library.get", json!({}));
    assert_eq!((got["name"].as_str(), colors_of(&got)), (Some("Client"), vec![("Sky".to_string(), None, 1.0)]));
    run(&mut s, "swatch.new", json!({"name": "Sky", "color": "#336699", "addToLibrary": false, "newLibrary": " "}));
    assert_eq!(run(&mut s, "library.get", json!({}))["name"], "My Library");
}

/// A library that isn't there, a bad value, a missing color group and both params are errors that
/// make no swatch, no undo step and no library; `false` and null add to none.
#[test]
fn a_new_swatch_with_a_bad_library_makes_nothing() {
    let mut s = session();
    let undo = s.doc().unwrap().history.undo.len();
    let count = s.doc().unwrap().doc.swatches_iter().count();
    for (bad, why) in [
        (json!({"addToLibrary": "Nope"}), "no library `Nope`"),
        (json!({"addToLibrary": 1}), "`addToLibrary` must be"),
        (json!({"newLibrary": true}), "`newLibrary` must be a string"),
        (json!({"addToLibrary": true, "newLibrary": "Brand"}), "not both"),
        (json!({"newLibrary": "Brand", "group": "Nope"}), "no colour group `Nope`"),
    ] {
        let mut p = bad.clone();
        p["color"] = json!("#336699");
        let e = s.execute("swatch.new", &p).map(|_| ()).unwrap_err().to_string();
        assert!(e.contains(why), "{bad}: {e}");
        assert_eq!(s.doc().unwrap().doc.swatches_iter().count(), count, "{bad}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{bad}");
        assert!(s.libraries.all().is_empty(), "{bad}");
    }
    let r = run(&mut s, "swatch.new", json!({"color": "#336699", "addToLibrary": false, "newLibrary": null}));
    assert!(r.get("library").is_none(), "{r}");
    assert!(s.libraries.all().is_empty());
}

/// When the library's file can't be written, the command is an error that makes no swatch and no
/// undo step, and the library keeps the items it had.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_library_that_cannot_be_saved_makes_no_swatch() {
    let dir = vectorcraft_testkit::TempDir::new("library-new-swatch-unsaved");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    let lib = run(&mut s, "library.create", json!({"name": "Kept"}))["id"].as_str().unwrap().to_string();
    run(&mut s, "library.add", json!({"kind": "fillColor", "color": "#808080", "name": "Gray"}));
    // A folder stands where the file goes.
    let file = dir.join(format!("{lib}.vclibrary"));
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    assert!(s.execute("swatch.new", &json!({"name": "Sky", "color": "#336699", "addToLibrary": lib})).is_err());
    assert!(s.doc().unwrap().doc.swatch("Sky").is_none());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    let names: Vec<String> = colors_of(&run(&mut s, "library.get", json!({"library": lib}))).into_iter().map(|(n, ..)| n).collect();
    assert_eq!(names, ["Gray"]);
}

/// When the document refuses the edit, no library is changed or made for the swatch.
#[test]
fn a_document_that_refuses_the_swatch_leaves_the_libraries() {
    let mut s = session();
    let brand = run(&mut s, "library.create", json!({"name": "Brand"}))["id"].clone();
    // A ruler origin off the canvas: every edit of the document is refused.
    let far = crate::coord_limit() * 2.0;
    let origin = std::mem::replace(&mut std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).ruler_origin, (far, 0.0).into());
    for library in [json!({"addToLibrary": brand}), json!({"newLibrary": "New"})] {
        let mut p = json!({"name": "Sky", "color": "#336699"});
        p.as_object_mut().unwrap().extend(library.as_object().unwrap().clone());
        let e = s.execute("swatch.new", &p).unwrap_err().to_string();
        assert!(e.contains("result would exceed the canvas"), "{library}: {e}");
        assert!(s.doc().unwrap().doc.swatch("Sky").is_none(), "{library}");
        let libraries: Vec<(&str, usize)> = s.libraries.all().iter().map(|(_, l)| (l.name.as_str(), l.items().count())).collect();
        assert_eq!(libraries, [("Brand", 0)], "{library}");
    }

    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).ruler_origin = origin;
    let undo = s.doc().unwrap().history.undo.len();
    let r = run(&mut s, "swatch.new", json!({"name": "Sky", "color": "#336699", "addToLibrary": brand}));
    assert_eq!((r["name"].as_str(), &r["library"]["items"][0]["name"]), (Some("Sky"), &json!("Sky")));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
}

/// A library file that is in place is saved, also when its folder can't be flushed afterwards: the
/// swatch is made, and the session's libraries are those the files hold.
#[cfg(unix)]
#[test]
fn a_library_whose_folder_cannot_be_flushed_is_saved() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = vectorcraft_testkit::TempDir::new("library-unflushed");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    let lib = run(&mut s, "library.create", json!({"name": "Kept"}))["id"].clone();
    let mode = |mode| std::fs::set_permissions(&*dir, std::fs::Permissions::from_mode(mode)).unwrap();
    // Files can be written in the folder, but only an account that may read anything (root) can
    // open it to flush it.
    mode(0o300);
    let added = s.execute("swatch.new", &json!({"name": "Sky", "color": "#336699", "addToLibrary": lib}));
    let made = s.execute("swatch.new", &json!({"name": "Sea", "color": "#003366", "newLibrary": "Client"}));
    mode(0o700);
    assert_eq!(added.unwrap()["library"]["items"][0]["name"], "Sky");
    assert_eq!(made.unwrap()["library"]["items"][0]["name"], "Sea");
    for name in ["Sky", "Sea"] {
        assert!(s.doc().unwrap().doc.swatch(name).is_some(), "{name}");
    }
    let mut later = Session::new();
    later.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    let held: Vec<(&str, &str)> = later.libraries.all().iter().map(|(_, l)| (l.name.as_str(), l.colors[0].name.as_str())).collect();
    assert_eq!(held, [("Client", "Sea"), ("Kept", "Sky")]);
    assert_eq!(later.libraries.all(), s.libraries.all());
}

/// Puts copies of `other` before `items`, up to as many as a library may hold.
fn fill_up<T: Clone>(items: &mut Vec<T>, other: T) {
    let mut all = vec![other; 10_000 - items.len()];
    all.append(items);
    *items = all;
}

/// A library that holds as many items of a kind as it may still finds one it has, for `swatch.new`
/// and `library.add`. It refuses a new one, and no swatch is made for it.
#[test]
fn a_full_library_finds_the_items_it_has_and_refuses_new_ones() {
    let mut s = session();
    let dot = run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    make_pattern(&mut s, &dot, "Dots");
    let square = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 30, "height": 30}))["id"].clone();
    let t = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Heading", "size": 31}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [t]}));
    let ramp = json!({"stops": [{"offset": 0, "color": "#ffcc00"}, {"offset": 1, "color": "#cc3300"}]});
    let steps = [
        ("swatch.new", "addToLibrary", json!({"name": "Sky", "color": "#336699"})),
        ("swatch.new", "addToLibrary", json!({"name": "Dusk", "gradient": ramp})),
        ("swatch.new", "addToLibrary", json!({"name": "Spots", "pattern": "Dots"})),
        ("library.add", "library", json!({"kind": "graphic", "ids": [square]})),
        ("library.add", "library", json!({"kind": "charStyle"})),
        ("library.add", "library", json!({"kind": "paraStyle"})),
        ("library.add", "library", json!({"kind": "text", "ids": [t]})),
    ];
    // Whether the library had the item already.
    let add_to = |s: &mut Session, lib: &Value, (id, key, p): &(&str, &str, Value)| {
        let mut p = p.clone();
        p[*key] = lib.clone();
        s.execute(id, &p).map(|r| if *id == "swatch.new" { r["library"]["items"][0]["existing"].clone() } else { r["existing"].clone() })
    };
    let id = run(&mut s, "library.create", json!({"name": "Full"}))["id"].clone();
    for step in &steps {
        assert_eq!(add_to(&mut s, &id, step).unwrap(), false, "{step:?}");
    }

    let has = s.libraries.get(id.as_str().unwrap()).unwrap().clone();
    let mut full = has.clone();
    let mut color = has.colors[0].clone();
    (color.name, color.color) = ("Other".into(), vectorcraft_color::Color::BLACK);
    fill_up(&mut full.colors, color);
    let mut gradient = has.gradients[0].clone();
    (gradient.name, gradient.gradient.angle) = ("Other".into(), 90.0);
    fill_up(&mut full.gradients, gradient);
    let mut pattern = has.patterns[0].clone();
    (pattern.name, pattern.data, pattern.thumbnail) = ("Other".into(), String::new(), String::new());
    fill_up(&mut full.patterns, pattern);
    let mut graphic = has.graphics[0].clone();
    (graphic.name, graphic.id, graphic.data, graphic.thumbnail) = ("Other".into(), "other".into(), String::new(), String::new());
    fill_up(&mut full.graphics, graphic);
    let style = crate::cmd::library::LibraryStyle { def: vectorcraft_doc::TextStyleDef::new("Other", Default::default()), data: String::new() };
    fill_up(&mut full.char_styles, style.clone());
    fill_up(&mut full.para_styles, style);
    let mut text = has.texts[0].clone();
    (text.name, text.data, text.thumbnail) = ("Other".into(), String::new(), String::new());
    fill_up(&mut full.texts, text);
    // The same with another item in place of the one it had.
    let mut others = full.clone();
    others.colors[9_999] = others.colors[0].clone();
    others.gradients[9_999] = others.gradients[0].clone();
    others.patterns[9_999] = others.patterns[0].clone();
    others.graphics[9_999] = others.graphics[0].clone();
    others.char_styles[9_999] = others.char_styles[0].clone();
    others.para_styles[9_999] = others.para_styles[0].clone();
    others.texts[9_999] = others.texts[0].clone();
    let [full, others] = [full, others].map(|lib| run(&mut s, "library.import", json!({"data": serde_json::to_string(&lib).unwrap()}))["id"].clone());

    for step in &steps {
        assert_eq!(add_to(&mut s, &full, step).unwrap(), true, "{step:?}");
        let swatches = s.doc().unwrap().doc.swatches.len();
        let e = add_to(&mut s, &others, step).unwrap_err().to_string();
        assert!(e.contains("the library holds 10000 items of this kind already"), "{step:?}: {e}");
        assert_eq!(s.doc().unwrap().doc.swatches.len(), swatches, "{step:?}");
    }
}

/// Saved steps make the swatch without the library: an action records neither param, also in a
/// batch, and a journal entry that has one plays where the library is missing and adds to none.
#[test]
fn a_saved_new_swatch_step_makes_the_swatch_without_the_library() {
    let mut s = session();
    let start = s.journal.len();
    run(&mut s, "swatch.new", json!({"name": "Sky", "color": "#336699", "newLibrary": "Brand"}));
    run(&mut s, "swatch.new", json!({"name": "Sea", "color": "#003366", "addToLibrary": "Brand"}));
    let batch = json!({"commands": [{"command": "swatch.new", "params": {"name": "Sun", "color": "#ffcc00", "addToLibrary": true}}]});
    run(&mut s, "command.batch", batch);
    let action = s.journal_for_action(start);
    assert_eq!(action.len(), 3, "{action:?}");
    assert_eq!(action[0].1, json!({"name": "Sky", "color": "#336699"}));
    assert_eq!(action[1].1, json!({"name": "Sea", "color": "#003366"}));
    assert_eq!(action[2].1["commands"][0]["params"], json!({"name": "Sun", "color": "#ffcc00"}));

    let mut other = session();
    for (id, params) in s.journal.since(start) {
        other.replay(id, params).unwrap();
    }
    for name in ["Sky", "Sea", "Sun"] {
        assert!(other.doc().unwrap().doc.swatch(name).is_some(), "{name}");
    }
    assert!(other.libraries.all().is_empty());
}

/// The steps a client gives `action.batch` use the library, and an action that records the batch
/// keeps them without it. The artboard a step names stays: the app passes none to these steps.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_recorded_batch_run_leaves_the_library_out_of_its_new_swatch_steps() {
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50}));
    run(&mut s, "dataset.new", json!({"name": "First"}));
    let start = s.journal.len();
    let steps = json!([
        {"command": "artboard.fitToArt", "params": {"index": 0}},
        {"command": "swatch.new", "params": {"name": "Sky", "color": "#336699", "newLibrary": "Brand"}},
        {"command": "swatch.new", "params": {"name": "Sea", "color": "#003366", "addToLibrary": "Brand"}},
    ]);
    let r = run(&mut s, "action.batch", json!({"source": "datasets", "commands": steps}));
    assert_eq!(r["failed"], 0, "{r}");
    let names: Vec<String> = colors_of(&run(&mut s, "library.get", json!({"library": "Brand"}))).into_iter().map(|(n, ..)| n).collect();
    assert_eq!(names, ["Sky", "Sea"]);

    let action = s.journal_for_action(start);
    let (_, recorded) = action.iter().find(|(id, _)| id == "action.batch").unwrap();
    let plain = json!([
        {"command": "artboard.fitToArt", "params": {"index": 0}},
        {"command": "swatch.new", "params": {"name": "Sky", "color": "#336699"}},
        {"command": "swatch.new", "params": {"name": "Sea", "color": "#003366"}},
    ]);
    assert_eq!(recorded["commands"], plain);
}

/// Typing in progress is kept as a step of its own before the library is written, as before every
/// edit: a library that can't be saved leaves the typed text and makes no step for the swatch.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_library_that_cannot_be_saved_leaves_the_text_being_typed() {
    let dir = vectorcraft_testkit::TempDir::new("library-new-swatch-typing");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    let lib = run(&mut s, "library.create", json!({"name": "Kept"}))["id"].as_str().unwrap().to_string();
    let file = dir.join(format!("{lib}.vclibrary"));
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let t = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "A"}))["id"].clone();
    let undo = s.doc().unwrap().history.undo.len();
    s.begin_interaction("Typing").unwrap();
    s.preview("text.setText", &json!({"id": t, "text": "AB"})).unwrap();

    assert!(s.execute("swatch.new", &json!({"name": "Sky", "color": "#336699", "addToLibrary": lib})).is_err());
    let text = |s: &Session| match &s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(t.as_u64().unwrap())).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.plain_text(),
        other => panic!("{other:?}"),
    };
    assert_eq!(text(&s), "AB");
    let steps: Vec<&str> = s.doc().unwrap().history.undo[undo..].iter().map(|u| u.label.as_str()).collect();
    assert_eq!(steps, ["Typing"]);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(text(&s), "A");
}

/// A script makes swatches but can't put them in a library, as it can't run the `library.`
/// commands.
#[test]
fn a_script_cannot_add_a_new_swatch_to_a_library() {
    let mut s = session();
    for p in ["addToLibrary: true", "newLibrary: 'Brand'"] {
        let source = format!("var m = ''; try {{ vc.run('swatch.new', {{color: '#336699', {p}}}); }} catch (e) {{ m = e.message; }} vc.log(m);");
        let r = run(&mut s, "script.run", json!({"source": source, "name": "t.js"}));
        assert!(r["log"][0].as_str().is_some_and(|m| m.contains("a script cannot change a library")), "{p}: {r}");
    }
    assert!(s.libraries.all().is_empty());
}

/// A pattern used in a document that holds it without a swatch (as an imported SVG can) gets its
/// swatch, in the same undo step as the paint.
#[test]
fn a_pattern_item_adds_the_swatch_of_a_pattern_the_document_holds_without_one() {
    let mut s = session();
    let lib = run(&mut s, "library.create", json!({}))["id"].as_str().unwrap().to_string();
    let dot = run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"color": "#cc3300", "ids": [dot]}));
    make_pattern(&mut s, &dot, "Dots");
    let a = run(&mut s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Dots", "ids": [a]}));
    run(&mut s, "select.set", json!({"ids": [a]}));
    run(&mut s, "library.add", json!({"library": lib, "kind": "fillPattern"}));
    let is_dots = |w: &vectorcraft_color::Swatch| matches!(&w.paint, vectorcraft_color::Paint::Pattern { pattern, .. } if pattern == "Dots");
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).swatches.retain(|w| !is_dots(w));
    let b = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [b]}));
    let undo = s.doc().unwrap().history.undo.len();
    run(&mut s, "library.use", json!({"library": lib, "kind": "fillPattern", "item": "Dots"}));
    assert_eq!(s.doc().unwrap().doc.patterns.len(), 1, "the pattern there is reused");
    assert!(s.doc().unwrap().doc.swatches_iter().any(is_dots), "its swatch is added");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    run(&mut s, "edit.undo", json!({}));
    assert!(!s.doc().unwrap().doc.swatches_iter().any(is_dots), "undone with the paint");
}

/// A pattern item whose art links to a global color that the document has under the same name in
/// another color keeps the item's color: the color comes in under a numbered name and the pattern
/// links to it. Used again, the pattern and that color are reused. A document whose pattern of
/// that name links to the document's own color (as pasting with Merge leaves it) reuses that one.
#[test]
fn a_pattern_item_keeps_its_global_color_when_the_document_has_that_name_in_another_color() {
    let mut s = session();
    let lib = run(&mut s, "library.create", json!({}))["id"].as_str().unwrap().to_string();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    let dot = run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "ids": [dot]}));
    make_pattern(&mut s, &dot, "Dots");
    let a = run(&mut s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Dots", "ids": [a]}));
    run(&mut s, "select.set", json!({"ids": [a]}));
    run(&mut s, "library.add", json!({"library": lib, "kind": "fillPattern"}));
    run(&mut s, "edit.copy", json!({}));
    let names = |s: &Session, base: &str| -> Vec<String> {
        let d = &s.doc().unwrap().doc;
        d.swatches_iter().filter(|w| w.name.starts_with(base)).map(|w| w.name.clone()).collect()
    };
    let art_link = |s: &Session, pattern: &str| match s.doc().unwrap().doc.pattern(pattern).unwrap().art[0].appearance.fill_paint() {
        vectorcraft_color::Paint::Solid { swatch, color, .. } => (swatch, color.to_hex()),
        p => panic!("the pattern's art is not filled with a color: {p:?}"),
    };
    // A document whose Ink is red.
    let red_ink = |s: &mut Session| {
        run(s, "file.new", json!({"width": 300, "height": 300}));
        run(s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
        let b = run(s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 80}))["id"].clone();
        run(s, "select.set", json!({"ids": [b]}));
    };
    red_ink(&mut s);
    let r = run(&mut s, "library.use", json!({"library": lib, "kind": "fillPattern", "item": "Dots"}));
    assert_eq!(r["pattern"], "Dots", "{r}");
    assert_eq!(art_link(&s, "Dots"), (Some("Ink 2".to_string()), "#0000ff".to_string()));
    assert_eq!(names(&s, "Ink"), ["Ink", "Ink 2"]);
    run(&mut s, "library.use", json!({"library": lib, "kind": "fillPattern", "item": "Dots", "to": "stroke"}));
    assert_eq!(s.doc().unwrap().doc.patterns.len(), 1, "the pattern is reused");
    assert_eq!(names(&s, "Ink"), ["Ink", "Ink 2"], "the color is reused");
    // Pasted with Merge, the pattern links to the document's red Ink.
    red_ink(&mut s);
    run(&mut s, "edit.paste", json!({"swatchConflict": "merge"}));
    assert_eq!(art_link(&s, "Dots"), (Some("Ink".to_string()), "#ff0000".to_string()));
    let r = run(&mut s, "library.use", json!({"library": lib, "kind": "fillPattern", "item": "Dots"}));
    assert_eq!(r["pattern"], "Dots", "{r}");
    assert_eq!(s.doc().unwrap().doc.patterns.len(), 1, "the pattern is reused");
    assert_eq!(names(&s, "Ink"), ["Ink"]);
}

/// Library with the pattern "Dots", whose tile is filled with the global blue "Ink", renamed
/// "Spots"; a rectangle painted with the pattern is on the clipboard → the library's id.
fn renamed_ink_dots(s: &mut Session) -> String {
    let lib = run(s, "library.create", json!({}))["id"].as_str().unwrap().to_string();
    run(s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    let dot = run(s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    run(s, "paint.setFill", json!({"swatch": "Ink", "ids": [dot]}));
    make_pattern(s, &dot, "Dots");
    let a = run(s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 40, "height": 40}))["id"].clone();
    run(s, "paint.setFill", json!({"swatch": "Dots", "ids": [a]}));
    run(s, "select.set", json!({"ids": [a]}));
    run(s, "library.add", json!({"library": lib, "kind": "fillPattern"}));
    run(s, "library.renameItem", json!({"library": lib, "kind": "fillPattern", "item": "Dots", "name": "Spots"}));
    run(s, "edit.copy", json!({}));
    lib
}

/// A document holding a renamed item's pattern twice, with the item's color and, as Merge pastes
/// it, with the document's, paints with the one that has the item's color. Added back, that one is
/// the item the library has, though its color has a numbered name in the document.
#[test]
fn a_renamed_pattern_item_uses_the_pattern_with_its_own_color_first() {
    let mut s = session();
    let lib = renamed_ink_dots(&mut s);
    let item = json!({"library": lib, "kind": "fillPattern", "item": "Spots"});
    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    assert_eq!(run(&mut s, "library.use", item.clone())["pattern"], "Spots");
    run(&mut s, "edit.paste", json!({"swatchConflict": "merge"}));
    assert_eq!(pattern_names(&s), ["Dots", "Spots"]);
    assert_eq!(run(&mut s, "library.use", item)["pattern"], "Spots");
    assert_eq!(pattern_names(&s), ["Dots", "Spots"]);
    let r = run(&mut s, "library.add", json!({"library": lib, "kind": "fillPattern", "swatch": "Spots"}));
    assert_eq!((r["name"].as_str(), r["existing"].as_bool()), (Some("Spots"), Some(true)));
}

/// A pattern whose global color was changed in the document is still used by its item, which has
/// its name. For an item of another name it is a pattern of another color: the item comes in with
/// its own color, whether or not the item was renamed.
#[test]
fn a_pattern_with_an_edited_color_is_used_only_by_an_item_of_its_name() {
    for name in ["Blobs", "Dots"] {
        let mut s = session();
        let lib = renamed_ink_dots(&mut s);
        let inks = |s: &Session| s.doc().unwrap().doc.swatches_iter().filter(|w| w.name.starts_with("Ink")).count();
        run(&mut s, "file.new", json!({"width": 300, "height": 300}));
        let item = json!({"library": lib, "kind": "fillPattern", "item": "Spots"});
        run(&mut s, "library.use", item.clone());
        run(&mut s, "swatch.edit", json!({"name": "Ink", "color": "#ff0000"}));
        assert_eq!(run(&mut s, "library.use", item)["pattern"], "Spots");
        assert_eq!(pattern_names(&s), ["Spots"]);
        assert_eq!(inks(&s), 1, "no second color is added");

        run(&mut s, "library.renameItem", json!({"library": lib, "kind": "fillPattern", "item": "Spots", "name": name}));
        let r = run(&mut s, "library.use", json!({"library": lib, "kind": "fillPattern", "item": name}));
        assert_eq!(r["pattern"], name);
        assert_eq!(pattern_names(&s), [name, "Spots"]);
        assert_eq!(inks(&s), 2, "the item's color comes in too");
    }
}

/// Two patterns with the same art and look on different spot inks are two library items.
#[test]
fn patterns_on_different_spot_inks_are_different_items() {
    let mut s = session();
    let lib = run(&mut s, "library.create", json!({}))["id"].as_str().unwrap().to_string();
    for (ink, name) in [("Varnish", "Dots A"), ("Varnish 2", "Dots B")] {
        run(&mut s, "swatch.new", json!({"name": ink, "color": "#0000ff", "spot": true}));
        let dot = run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"swatch": ink, "ids": [dot]}));
        make_pattern(&mut s, &dot, name);
        let r = run(&mut s, "library.add", json!({"library": lib, "kind": "fillPattern", "swatch": name}));
        assert_eq!((r["name"].as_str(), r["existing"].as_bool()), (Some(name), Some(false)));
    }
}

/// A pattern pasted with Merge whose art uses a tint of a global color is reused by its pattern
/// item after the tint swatch is deleted: the tint swatch comes back and no copy of the pattern is
/// added.
#[test]
fn a_merged_pattern_whose_tint_swatch_was_deleted_is_reused() {
    let mut s = session();
    let lib = run(&mut s, "library.create", json!({}))["id"].as_str().unwrap().to_string();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.new", json!({"swatch": "Ink", "tint": 50}));
    let dot = run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "tint": 50, "ids": [dot]}));
    make_pattern(&mut s, &dot, "Dots");
    let a = run(&mut s, "shape.rectangle", json!({"x": 50, "y": 50, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Dots", "ids": [a]}));
    run(&mut s, "select.set", json!({"ids": [a]}));
    run(&mut s, "library.add", json!({"library": lib, "kind": "fillPattern"}));
    run(&mut s, "edit.copy", json!({}));
    run(&mut s, "file.new", json!({"width": 300, "height": 300}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    run(&mut s, "edit.paste", json!({"swatchConflict": "merge"}));
    let tints: Vec<String> =
        s.doc().unwrap().doc.swatches_iter().filter(|w| w.name != "Ink" && w.name.starts_with("Ink")).map(|w| w.name.clone()).collect();
    assert_eq!(tints.len(), 1, "the tint swatch comes with the paste: {tints:?}");
    run(&mut s, "swatch.delete", json!({"names": tints, "unlink": false}));
    let b = run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 80, "height": 80}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [b]}));
    let r = run(&mut s, "library.use", json!({"library": lib, "kind": "fillPattern", "item": "Dots"}));
    assert_eq!(r["pattern"], "Dots", "{r}");
    assert_eq!(s.doc().unwrap().doc.patterns.len(), 1, "the pattern is reused");
    let restored = s.doc().unwrap().doc.swatch(&tints[0]).map(|w| w.paint.clone());
    assert!(
        matches!(&restored, Some(vectorcraft_color::Paint::Solid { swatch: Some(base), tint, .. }) if base == "Ink" && (*tint - 0.5).abs() < 1e-6),
        "the tint swatch comes back as a tint of the document's Ink: {restored:?}"
    );
}

/// Gradients and patterns go out to a library file and come back; read from a file, a gradient
/// with too few stops is dropped, one out of range is put in range, and a pattern whose data is
/// damaged or doesn't hold its pattern fails cleanly when used.
#[test]
fn library_gradients_and_patterns_round_trip_and_damaged_ones_fail_cleanly() {
    let mut s = session();
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let a = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    make_pattern(&mut s, &a, "Squares");
    run(&mut s, "swatch.new", json!({"name": "Dusk", "gradient": {"stops": [{"offset": 0, "color": "#ffcc00"}, {"offset": 1, "color": "#cc3300"}]}}));
    run(&mut s, "library.add", json!({"kind": "fillPattern", "swatch": "Squares"}));
    run(&mut s, "library.add", json!({"kind": "fillGradient", "swatch": "Dusk"}));
    run(
        &mut s,
        "library.createGroup",
        json!({"name": "Fills", "items": [{"kind": "gradient", "item": "Dusk"}, {"kind": "pattern", "item": "Squares"}]}),
    );
    let data = run(&mut s, "library.export", json!({}))["data"].as_str().unwrap().to_string();
    let r = run(&mut s, "library.import", json!({"data": data}));
    assert_eq!((r["gradients"].as_u64(), r["patterns"].as_u64(), r["groups"].as_u64()), (Some(1), Some(1), Some(1)));
    let (x, y) = (run(&mut s, "library.get", json!({"library": "Brand"})), run(&mut s, "library.get", json!({"library": r["id"]})));
    for k in ["gradients", "patterns", "groups"] {
        assert_eq!(x[k], y[k], "{k}");
    }
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "library.use", json!({"library": r["id"], "kind": "fillPattern", "item": "Squares"}));
    assert!(s.doc().unwrap().doc.pattern("Squares").is_some(), "an imported pattern defines itself");
    let stop = |o: f64| json!({"offset": o, "color": {"model": "rgb", "r": 1, "g": 0, "b": 0}});
    let paint = |stops: Vec<Value>| json!({"gradient": {"kind": "Linear", "stops": stops}, "angle": 30});
    let doc = s.doc().unwrap().doc.clone();
    let empty = vectorcraft_format::base64_encode(&vectorcraft_format::save(&doc, false));
    let messy = json!({
        "name": "Messy",
        "gradients": [
            {"name": "One", "gradient": paint(vec![stop(0.0)])},
            {"name": "Wild", "gradient": paint(vec![stop(7.0), {let mut v = stop(-2.0); v["midpoint"] = json!(5); v["opacity"] = json!(-1); v}])}
        ],
        "patterns": [
            {"name": "Broken", "pattern": "P", "data": "%%%"},
            {"name": "Missing", "pattern": "Nowhere", "data": empty}
        ],
        "groups": [{"name": "G", "items": [{"kind": "gradient", "item": "One"}, {"kind": "gradient", "item": "Wild"}]}]
    });
    let r = run(&mut s, "library.import", json!({"data": messy.to_string()}));
    assert_eq!((r["gradients"].as_u64(), r["patterns"].as_u64()), (Some(1), Some(2)));
    let got = run(&mut s, "library.get", json!({}));
    let wild = &got["gradients"][0]["gradient"];
    assert_eq!(wild["gradient"]["stops"][0]["offset"], 0.0);
    assert!((wild["gradient"]["stops"][0]["midpoint"].as_f64().unwrap() - 0.87).abs() < 1e-6, "{wild}");
    assert_eq!(wild["gradient"]["stops"][0]["opacity"], 0.0);
    assert_eq!(wild["gradient"]["stops"][1]["offset"], 1.0);
    assert_eq!(got["groups"], json!([{"name": "G", "items": [{"kind": "gradient", "item": "Wild"}]}]));
    let undo = s.doc().unwrap().history.undo.len();
    for item in ["Broken", "Missing"] {
        let e = s.execute("library.use", &json!({"kind": "fillPattern", "item": item})).unwrap_err().to_string();
        assert!(e.contains("the library item is damaged"), "{item}: {e}");
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "nothing changed");
    run(&mut s, "library.use", json!({"kind": "fillGradient", "item": "Wild"}));
}

#[test]
fn text_styles_come_from_the_selected_type_and_apply_in_one_step() {
    let mut s = session();
    let lib = run(&mut s, "library.create", json!({}))["id"].as_str().unwrap().to_string();
    assert!(s.execute("library.add", &json!({"library": lib, "kind": "charStyle"})).is_err(), "no type selected");
    let t = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Heading", "size": 31}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [t]}));
    let name = run(&mut s, "library.add", json!({"library": lib, "kind": "charStyle"}))["name"].as_str().unwrap().to_string();
    assert!(name.ends_with("31 pt"), "{name}");
    run(&mut s, "library.add", json!({"library": lib, "kind": "paraStyle"}));
    // Another document: the style is added and applied, and one undo takes both back.
    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    let u = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Body", "size": 9}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [u]}));
    let undo = s.doc().unwrap().history.undo.len();
    let r = run(&mut s, "library.use", json!({"library": lib, "kind": "charStyle", "item": name}));
    assert_eq!(r["style"], name);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    let size = |s: &Session| match &s.doc().unwrap().doc.node(NodeId(u.as_u64().unwrap())).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.runs[0].style.size,
        _ => 0.0,
    };
    assert_eq!(size(&s), 31.0);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(size(&s), 9.0);
    assert!(s.doc().unwrap().doc.char_styles.iter().all(|c| c.name != name), "the style went with the undo");
    // A style of that name with other attributes in the document: the library's comes in numbered.
    run(&mut s, "charStyle.new", json!({"name": name, "attrs": {"size": 5}}));
    let r = run(&mut s, "library.use", json!({"library": lib, "kind": "charStyle", "item": name}));
    assert_eq!(r["style"], format!("{name} 2"));
}

/// A paragraph style in a library keeps the character attributes it gives: they are listed, and a
/// document it is used in gets them with the style.
#[test]
fn a_library_paragraph_style_keeps_its_character_attributes() {
    let mut s = session();
    let lib = run(&mut s, "library.create", json!({}))["id"].as_str().unwrap().to_string();
    let t = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Heading", "size": 31}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [t]}));
    let name = run(&mut s, "library.add", json!({"library": lib, "kind": "paraStyle"}))["name"].as_str().unwrap().to_string();
    let got = run(&mut s, "library.get", json!({"library": lib}))["paraStyles"][0].clone();
    assert_eq!((got["name"].as_str(), got["charAttrs"]["size"].as_f64()), (Some(name.as_str()), Some(31.0)));
    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    let u = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Body"}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [u]}));
    let r = run(&mut s, "library.use", json!({"library": lib, "kind": "paraStyle", "item": name}));
    assert_eq!(r["style"], name);
    assert_eq!(run_size(&s, &u), 31.0);
    let def = &s.doc().unwrap().doc.para_styles[0];
    assert_eq!((def.name.as_str(), json!(def.char_attrs)), (name.as_str(), got["charAttrs"].clone()));
    // One that differs from the document's style only in them comes in numbered.
    run(&mut s, "paraStyle.setAttrs", json!({"name": name, "charAttrs": {"size": 5.0}}));
    let r = run(&mut s, "library.use", json!({"library": lib, "kind": "paraStyle", "item": name}));
    assert_eq!(r["style"], format!("{name} 2"));
}

/// A library style whose characters are painted with a pattern keeps the pattern: used, or added to
/// the character styles, in a document without it, the pattern comes along in the same undo step,
/// numbered where the document has another one of that name. An item whose pattern does not read
/// changes nothing. Without [`crate::cmd::library::LibraryStyle::data`] the documents get a style
/// that paints with a pattern they do not have.
#[test]
fn a_library_text_style_brings_the_pattern_of_its_characters() {
    // Type in a new document whose pattern "Dots", when it has one, is a square `side` points wide.
    let document = |s: &mut Session, side: Option<f64>| {
        run(s, "file.new", json!({"width": 300, "height": 300}));
        if let Some(side) = side {
            let sq = run(s, "shape.rectangle", json!({"x": 0, "y": 0, "width": side, "height": side}))["id"].clone();
            make_pattern(s, &sq, "Dots");
        }
        let t = run(s, "text.create", json!({"x": 10, "y": 50, "text": "Dotted"}))["id"].clone();
        run(s, "select.set", json!({"ids": [t]}));
        t
    };
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let fill = |s: &Session, id: &Value| match &s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.runs[0].style.fill.clone(),
        _ => panic!("not text"),
    };
    let mut s = session();
    let lib = run(&mut s, "library.create", json!({}))["id"].as_str().unwrap().to_string();
    for kind in ["charStyle", "paraStyle"] {
        // Type in no character style: a paragraph style leaves out the pattern of a character style.
        let t = document(&mut s, Some(10.0));
        run(&mut s, "paint.setFill", json!({"swatch": "Dots", "ids": [t]}));
        let add = json!({"library": lib, "kind": kind, "name": "Dotted"});
        assert_eq!(run(&mut s, "library.add", add.clone())["existing"], false);
        assert_eq!(run(&mut s, "library.add", add)["existing"], true, "{kind}: the same style is kept once");
        for (side, name) in [(None, "Dots"), (Some(6.0), "Dots 2")] {
            let t = document(&mut s, side);
            let steps = undo(&s);
            run(&mut s, "library.use", json!({"library": lib, "kind": kind, "item": "Dotted"}));
            assert!(s.doc().unwrap().doc.pattern(name).is_some(), "{kind}: {name}");
            assert!(matches!(fill(&s, &t), vectorcraft_color::Paint::Pattern { ref pattern, .. } if pattern == name), "{kind}: {name}");
            assert_eq!(undo(&s), steps + 1, "{kind}: one undo step");
            let r = run(&mut s, "library.use", json!({"library": lib, "kind": kind, "item": "Dotted"}));
            assert_eq!(r["style"], "Dotted", "{kind}: the document's style is the item's");
            assert_eq!(s.doc().unwrap().doc.patterns.len(), if side.is_some() { 2 } else { 1 }, "{kind}: its pattern too");
        }
    }
    // The same pattern made again, its art under another id, is the same item; an item kept without
    // its pattern, as an older file has it, gets the pattern.
    document(&mut s, None);
    run(&mut s, "shape.rectangle", json!({"x": 90, "y": 90, "width": 5, "height": 5}));
    let sq = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    make_pattern(&mut s, &sq, "Dots");
    let t = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Dotted"}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Dots", "ids": [t]}));
    run(&mut s, "select.set", json!({"ids": [t]}));
    let attrs = run(&mut s, "library.get", json!({"library": lib}))["charStyles"][0]["attrs"].clone();
    let old = json!({"name": "Old", "charStyles": [{"name": "Dotted", "attrs": attrs}]});
    let old = run(&mut s, "library.import", json!({"data": old.to_string()}))["id"].as_str().unwrap().to_string();
    for lib in [&lib, &old] {
        assert_eq!(run(&mut s, "library.add", json!({"library": lib, "kind": "charStyle"}))["existing"], true);
        assert!(!s.libraries.get(lib).unwrap().char_styles[0].data.is_empty());
    }
    document(&mut s, None);
    let steps = undo(&s);
    run(&mut s, "library.addToCharacterStyles", json!({"library": lib, "item": "Dotted"}));
    assert!(s.doc().unwrap().doc.pattern("Dots").is_some());
    assert_eq!(undo(&s), steps + 1);
    run(&mut s, "edit.undo", json!({}));
    let data = json!({"name": "Bad", "charStyles": [{"name": "Dotted", "attrs": {"size": 9.0}, "data": "AAAA"}]});
    let bad = run(&mut s, "library.import", json!({"data": data.to_string()}))["id"].as_str().unwrap().to_string();
    let before = s.doc().unwrap().doc.clone();
    assert!(before.pattern("Dots").is_none(), "undone with the style");
    assert!(s.execute("library.use", &json!({"library": bad, "kind": "charStyle", "item": "Dotted"})).is_err());
    assert!(s.execute("library.addToCharacterStyles", &json!({"library": bad, "item": "Dotted"})).is_err());
    assert_eq!(s.doc().unwrap().doc, before);
}

/// A library style painted with a pattern keeps its composite font in the document that has it, and
/// the pattern keeps its global color in a document that gives that name another one. With the style's
/// font imported along with its patterns the font gets another name; with the colors merged the
/// pattern is red.
#[test]
fn a_library_text_style_with_a_pattern_keeps_its_font_and_colors() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#0000ff", "global": true}));
    let dot = run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Ink", "ids": [dot]}));
    make_pattern(&mut s, &dot, "Dots");
    let font = json!({"name": "Mix", "parts": {"kanji": {"font": "Source Sans 3"}, "roman": {"font": "Inter"}}});
    run(&mut s, "type.compositeFonts.set", json!({"fonts": [font]}));
    let t = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Dotted", "font": "Mix"}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Dots", "ids": [t]}));
    run(&mut s, "select.set", json!({"ids": [t]}));
    run(&mut s, "library.add", json!({"kind": "charStyle", "name": "Dotted"}));
    run(&mut s, "library.use", json!({"kind": "charStyle", "item": "Dotted"}));
    assert_eq!(s.doc().unwrap().doc.char_styles[0].attrs["font_family"], "Mix");
    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true}));
    for _ in 0..2 {
        run(&mut s, "library.addToCharacterStyles", json!({"item": "Dotted"}));
        let doc = &s.doc().unwrap().doc;
        assert_eq!((doc.patterns.len(), doc.char_styles.len()), (1, 1));
        assert_eq!(doc.pattern("Dots").unwrap().art[0].appearance.fill_paint().color().unwrap().to_hex(), "#0000ff");
    }
}

/// Text typed but not yet applied, with Performance › Real-time Drawing and Editing off, stays when
/// a library style brings a pattern. Without the settling in `relink_style` the type is empty.
#[test]
fn a_library_text_style_with_a_pattern_keeps_the_typing() {
    let v = ViewInfo::default();
    for (id, p) in [("library.use", json!({"kind": "charStyle", "item": "Dotted"})), ("library.addToCharacterStyles", json!({"item": "Dotted"}))] {
        let mut s = session();
        let sq = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
        make_pattern(&mut s, &sq, "Dots");
        let t = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Dotted"}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"swatch": "Dots", "ids": [t]}));
        run(&mut s, "select.set", json!({"ids": [t]}));
        run(&mut s, "library.add", json!({"kind": "charStyle", "name": "Dotted"}));
        run(&mut s, "file.new", json!({"width": 200, "height": 200}));
        s.prefs.real_time_drawing = false;
        s.prefs.placeholder_text = false;
        s.select_tool("type", v).unwrap();
        for k in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(k, 50.0, 100.0), v).unwrap();
        }
        let typed = s.doc().unwrap().selection.objects[0];
        s.tool_text("Typed", v).unwrap();
        run(&mut s, id, p);
        let doc = &s.doc().unwrap().doc;
        assert!(doc.pattern("Dots").is_some(), "{id}");
        let Some(vectorcraft_doc::NodeKind::Text(t)) = doc.node(typed).map(|n| &n.kind) else { panic!("{id}: no text") };
        assert_eq!(t.plain_text(), "Typed", "{id}");
    }
}

/// A library with the character and paragraph styles of 31 pt type, an undo group opened in the
/// first document with a rectangle drawn in it, and a second document, active, with type
/// selected → (session, library, character style, paragraph style).
fn group_open_in_another_document() -> (Session, String, String, String) {
    let mut s = session();
    let lib = run(&mut s, "library.create", json!({}))["id"].as_str().unwrap().to_string();
    let t = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Heading", "size": 31}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [t]}));
    let char_style = run(&mut s, "library.add", json!({"library": lib, "kind": "charStyle"}))["name"].as_str().unwrap().to_string();
    let para_style = run(&mut s, "library.add", json!({"library": lib, "kind": "paraStyle"}))["name"].as_str().unwrap().to_string();
    // The second document exists before the group begins, so no group opens in it.
    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    run(&mut s, "document.activate", json!({"index": 0}));
    run(&mut s, "edit.undoGroup.begin", json!({}));
    run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}));
    run(&mut s, "document.activate", json!({"index": 1}));
    let u = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Body", "size": 9}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [u]}));
    (s, lib, char_style, para_style)
}

/// A library style used in one document does not close an undo group that is open in another
/// document, so that document's next edit still joins the group's undo step.
#[test]
fn a_library_style_leaves_another_documents_undo_group_open() {
    let (mut s, lib, name, _) = group_open_in_another_document();
    run(&mut s, "library.use", json!({"library": lib, "kind": "charStyle", "item": name}));
    assert!(s.documents()[0].undo_group.is_some(), "the first document's undo group stays open");
    s.set_active(0);
    let undo = s.doc().unwrap().history.undo.len();
    run(&mut s, "shape.rectangle", json!({"x": 30, "y": 0, "width": 20, "height": 20}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "the edit joins the group's step");
}

/// A library style that fails to apply takes back only the edits it made in its own document: an
/// undo group open in another document stays open, and the edits made in it stay.
#[test]
fn a_library_style_that_fails_takes_back_only_its_own_edits() {
    let (mut s, lib, _, name) = group_open_in_another_document();
    run(&mut s, "select.none", json!({}));
    assert!(s.execute("library.use", &json!({"library": lib, "kind": "paraStyle", "item": name})).is_err(), "no type selected");
    assert!(s.doc().unwrap().doc.para_styles.iter().all(|p| p.name != name), "the style it added is taken back");
    let first = &s.documents()[0];
    assert_eq!(first.doc.layers[0].children().map_or(0, |c| c.len()), 2, "the type and the rectangle drawn in the group stay");
    assert!(first.undo_group.is_some(), "the first document's undo group stays open");
}

/// A library style that fails to apply inside an undo group open in its own document takes back
/// the style it added, and the group stays open with the edits made in it before.
#[test]
fn a_library_style_that_fails_in_an_open_group_takes_back_its_own_edits() {
    let (mut s, lib, _, name) = group_open_in_another_document();
    s.set_active(0);
    run(&mut s, "select.none", json!({}));
    let undo = s.doc().unwrap().history.undo.len();
    assert!(s.execute("library.use", &json!({"library": lib, "kind": "paraStyle", "item": name})).is_err(), "no type selected");
    let d = s.doc().unwrap();
    assert!(d.doc.para_styles.iter().all(|p| p.name != name), "the style it added is taken back");
    assert_eq!(d.doc.layers[0].children().map_or(0, |c| c.len()), 2, "the type and the rectangle drawn in the group stay");
    assert_eq!(d.history.undo.len(), undo, "still the group's one step");
    assert!(d.undo_group.is_some(), "the group stays open");
}

/// A text style that a library file names with spaces around it comes into the document with the
/// name trimmed, as New Character Style and New Paragraph Style trim a name, and applies.
#[test]
fn a_library_style_named_with_spaces_comes_in_trimmed() {
    let mut s = session();
    let style = |attrs: Value| json!([{"name": " Body ", "attrs": attrs}]);
    let data = json!({"name": "Spaced", "charStyles": style(json!({"size": 31.0})), "paraStyles": style(json!({}))});
    let lib = run(&mut s, "library.import", json!({"data": data.to_string()}))["id"].as_str().unwrap().to_string();
    let t = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Body", "size": 9}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [t]}));
    for kind in ["charStyle", "paraStyle"] {
        assert_eq!(run(&mut s, "library.use", json!({"library": lib, "kind": kind, "item": " Body "}))["style"], "Body", "{kind}");
    }
    let d = &s.doc().unwrap().doc;
    assert_eq!((d.char_styles[0].name.as_str(), d.para_styles[0].name.as_str()), ("Body", "Body"));
    let vectorcraft_doc::NodeKind::Text(text) = &d.node(NodeId(t.as_u64().unwrap())).unwrap().kind else { panic!("not text") };
    assert_eq!((text.runs[0].style.size, text.runs[0].style.style_name.as_deref()), (31.0, Some("Body")));
}

/// The size of the first run of text object `id`.
fn run_size(s: &Session, id: &Value) -> f64 {
    match &s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.runs[0].style.size,
        _ => 0.0,
    }
}

/// A style whose name is over 256 characters, as an imported file's second style of a 256-character
/// name is, keeps it in the document, so using the style again finds it there.
#[test]
fn a_library_style_with_a_long_name_is_added_to_the_document_once() {
    let mut s = session();
    let long = "n".repeat(256);
    let two = |a: Value, b: Value| json!([{"name": long, "attrs": a}, {"name": long, "attrs": b}]);
    let char_styles = two(json!({"size": 31.0}), json!({"size": 32.0}));
    let para_styles = two(json!({"left_indent": 4.0}), json!({"left_indent": 5.0}));
    let data = json!({"name": "Long", "charStyles": char_styles, "paraStyles": para_styles});
    run(&mut s, "library.import", json!({"data": data.to_string()}));
    let t = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Body", "size": 9}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [t]}));
    let second = format!("{long} 2");
    for time in ["first", "second"] {
        assert_eq!(run(&mut s, "library.use", json!({"kind": "paraStyle", "item": second}))["style"], second, "{time}");
        assert_eq!(run(&mut s, "library.addToCharacterStyles", json!({"item": second}))["style"], second, "{time}");
    }
}

/// Add to Character Styles puts a library character style into the document's character styles
/// without applying it, with or without type selected, in one undo step; the same style there is
/// reused without a step, and a name taken by other attributes gets a number. A bad call changes
/// nothing.
#[test]
fn a_library_character_style_is_added_to_the_document_without_applying_it() {
    let mut s = session();
    let data = json!({"name": "Kept", "charStyles": [{"name": "Headline", "attrs": {"size": 31.0}}, {"name": "Broken", "attrs": {"size": "big"}}]});
    let lib = run(&mut s, "library.import", json!({"data": data.to_string()}))["id"].as_str().unwrap().to_string();
    let styles = |s: &Session| s.doc().unwrap().doc.char_styles.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    // Nothing selected.
    let before = undo(&s);
    let r = run(&mut s, "library.addToCharacterStyles", json!({"library": lib, "item": "Headline"}));
    assert_eq!((r["style"].as_str(), r["existing"].as_bool()), (Some("Headline"), Some(false)));
    assert_eq!(styles(&s), ["Headline"]);
    assert_eq!(undo(&s), before + 1, "one undo step");
    let attrs = &s.doc().unwrap().doc.char_styles[0].attrs;
    assert_eq!(attrs.get("size"), Some(&json!(31.0)));
    // Selected type keeps its look.
    let t = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Body", "size": 9}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [t]}));
    let before = undo(&s);
    let r = run(&mut s, "library.addToCharacterStyles", json!({"library": lib, "item": "Headline"}));
    assert_eq!((r["style"].as_str(), r["existing"].as_bool()), (Some("Headline"), Some(true)));
    assert_eq!((undo(&s), run_size(&s, &t), styles(&s).len()), (before, 9.0, 1), "reused: no step, the type unchanged");
    // Another style of that name: numbered, still not applied.
    run(&mut s, "charStyle.setAttrs", json!({"name": "Headline", "attrs": {"size": 5}}));
    let r = run(&mut s, "library.addToCharacterStyles", json!({"library": lib, "item": "Headline"}));
    assert_eq!((r["style"].as_str(), r["existing"].as_bool()), (Some("Headline 2"), Some(false)));
    assert_eq!(run_size(&s, &t), 9.0);
    let vectorcraft_doc::NodeKind::Text(text) = &s.doc().unwrap().doc.node(NodeId(t.as_u64().unwrap())).unwrap().kind else { panic!("not text") };
    assert_eq!(text.runs[0].style.style_name, None, "no style applied");
    // Undo takes the added style back alone.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(styles(&s), ["Headline"]);
    // Bad calls: nothing changes.
    let before = (undo(&s), styles(&s));
    for bad in [
        json!({"library": lib}),
        json!({"library": lib, "item": 3}),
        json!({"library": lib, "item": "Nope"}),
        json!({"library": "Nope", "item": "Headline"}),
        json!({"library": lib, "item": "Broken"}),
        json!({"recorded": {"name": "X", "attrs": "damaged"}}),
    ] {
        assert!(s.execute("library.addToCharacterStyles", &bad).is_err(), "{bad}");
        assert_eq!((undo(&s), styles(&s)), before, "{bad}");
    }
    // Without a document it isn't available.
    run(&mut s, "file.close", json!({}));
    assert!(s.active().is_none());
    assert!(s.execute("library.addToCharacterStyles", &json!({"library": lib, "item": "Headline"})).is_err());
}

/// A library character style whose fill links to a swatch the document lacks is added and applied
/// with the color it shows, unlinked at full tint; a global swatch of that name in the document
/// keeps the link and gives its color.
#[test]
fn a_library_character_style_linked_to_a_missing_swatch_is_added_unlinked() {
    let base = vectorcraft_color::Color::rgb(0.2, 0.4, 0.6);
    let shown = base.tinted(0.5);
    let linked = vectorcraft_color::Paint::Solid { color: shown, swatch: Some("Brand".into()), tint: 0.5 };
    let data = json!({"name": "Kept", "charStyles": [{"name": "Accent", "attrs": {"size": 20.0, "fill": linked}}]});
    let mut s = session();
    let lib = run(&mut s, "library.import", json!({"data": data.to_string()}))["id"].as_str().unwrap().to_string();
    let fill = |s: &Session, name: &str| {
        let st = s.doc().unwrap().doc.char_styles.iter().find(|c| c.name == name).map(|c| c.attrs.clone()).unwrap();
        serde_json::from_value::<vectorcraft_color::Paint>(st["fill"].clone()).unwrap()
    };
    run(&mut s, "library.addToCharacterStyles", json!({"library": lib, "item": "Accent"}));
    assert_eq!(fill(&s, "Accent"), vectorcraft_color::Paint::Solid { color: shown, swatch: None, tint: 1.0 });
    // Apply as well, on selected type.
    let t = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Body", "size": 9}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [t]}));
    let r = run(&mut s, "library.use", json!({"library": lib, "kind": "charStyle", "item": "Accent"}));
    assert_eq!(r["style"], "Accent", "the added style is reused");
    assert_eq!(run_size(&s, &t), 20.0);
    // A document with a global swatch of that name keeps the link.
    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    let other = vectorcraft_color::Color::rgb(0.8, 0.1, 0.1);
    run(&mut s, "swatch.new", json!({"name": "Brand", "color": other, "global": true}));
    run(&mut s, "library.addToCharacterStyles", json!({"library": lib, "item": "Accent"}));
    let vectorcraft_color::Paint::Solid { swatch, tint, .. } = fill(&s, "Accent") else { panic!("not a solid fill") };
    assert_eq!((swatch.as_deref(), tint), (Some("Brand"), 0.5));
    // The style with the document's swatch color is the same style: added again, it is reused.
    let r = run(&mut s, "library.addToCharacterStyles", json!({"library": lib, "item": "Accent"}));
    assert_eq!((r["style"].as_str(), r["existing"].as_bool()), (Some("Accent"), Some(true)));
}

/// A gradient stop linked to a spot swatch with process plates, as a library file can hold one.
fn plated_stops() -> Value {
    let ink = vectorcraft_color::Color::cmyk(0.0, 0.5, 0.0, 0.0);
    json!([
        {"offset": 0, "color": vectorcraft_color::Color::WHITE},
        {"offset": 1, "color": ink, "swatch": "Brand", "tint": 0.5, "plates": [0.3, 0, 0, 0]}
    ])
}

/// Library gradients and the gradient stops of library character styles lose their links to
/// swatches the document does not have together with the process plates those links print with.
#[test]
fn library_stops_unlinked_from_their_swatch_keep_no_process_plates() {
    let data = json!({
        "name": "Plated",
        "gradients": [{"name": "Glow", "gradient": {"gradient": {"kind": "Linear", "stops": plated_stops()}, "angle": 0}}],
        "charStyles": [{"name": "Accent", "attrs": {"fill": {"type": "gradient", "gradient": {"kind": "Linear", "stops": plated_stops()}}}}]
    });
    let mut s = session();
    let lib = run(&mut s, "library.import", json!({"data": data.to_string()}))["id"].as_str().unwrap().to_string();
    let a = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 40, "height": 20}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [a]}));
    run(&mut s, "library.use", json!({"library": lib, "kind": "fillGradient", "item": "Glow"}));
    let st = gradient(&paint_of(&s, &a, false)).gradient.stops[1].clone();
    assert_eq!((st.swatch.as_deref(), st.tint, st.plates), (None, 1.0, None), "{st:?}");
    run(&mut s, "library.addToCharacterStyles", json!({"library": lib, "item": "Accent"}));
    let style = s.doc().unwrap().doc.char_styles.iter().find(|c| c.name == "Accent").map(|c| c.attrs["fill"].clone()).unwrap();
    let fill = serde_json::from_value::<vectorcraft_color::Paint>(style).unwrap();
    let st = gradient(&fill).gradient.stops[1].clone();
    assert_eq!((st.swatch.as_deref(), st.tint, st.plates), (None, 1.0, None), "{st:?}");
}

/// A library style is compared with the document's in the form the document stores it in, so a
/// style whose file writes a size as a whole number is reused, by Add to Character Styles and by a
/// click alike, also where the document's own file wrote it so.
#[test]
fn a_library_style_is_reused_whatever_form_its_file_writes_it_in() {
    let data = json!({"name": "Kept", "charStyles": [{"name": "Whole", "attrs": {"size": 31}}], "paraStyles": [{"name": "Para", "attrs": {"left_indent": 4}}]});
    let mut s = session();
    let lib = run(&mut s, "library.import", json!({"data": data.to_string()}))["id"].as_str().unwrap().to_string();
    run(&mut s, "library.addToCharacterStyles", json!({"library": lib, "item": "Whole"}));
    let r = run(&mut s, "library.addToCharacterStyles", json!({"library": lib, "item": "Whole"}));
    assert_eq!((r["style"].as_str(), r["existing"].as_bool()), (Some("Whole"), Some(true)));
    let t = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Body", "size": 9}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [t]}));
    for (kind, item) in [("charStyle", "Whole"), ("paraStyle", "Para"), ("paraStyle", "Para")] {
        assert_eq!(run(&mut s, "library.use", json!({"library": lib, "kind": kind, "item": item}))["style"], item);
    }
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.char_styles[0].attrs.insert("size".into(), json!(31));
    d.para_styles.iter_mut().filter(|p| p.name == "Para").for_each(|p| {
        p.attrs.insert("left_indent".into(), json!(4));
    });
    let r = run(&mut s, "library.addToCharacterStyles", json!({"library": lib, "item": "Whole"}));
    assert_eq!((r["style"].as_str(), r["existing"].as_bool()), (Some("Whole"), Some(true)));
    for (kind, item) in [("charStyle", "Whole"), ("paraStyle", "Para")] {
        assert_eq!(run(&mut s, "library.use", json!({"library": lib, "kind": kind, "item": item}))["style"], item);
    }
    let d = &s.doc().unwrap().doc;
    assert_eq!((d.char_styles.len(), d.para_styles.iter().filter(|p| p.name.starts_with("Para")).count()), (1, 1));
}

/// Type whose style the library holds from a file that writes the numbers whole (`31` for `31.0`)
/// is the same item, so adding it makes no second one; another size is another style.
#[test]
fn a_style_from_type_finds_the_library_style_its_file_writes_in_whole_numbers() {
    let mut s = session();
    let t = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Heading", "size": 31}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [t]}));
    let lib = run(&mut s, "library.create", json!({"name": "Source"}))["id"].as_str().unwrap().to_string();
    for (kind, name) in [("charStyle", "Head"), ("paraStyle", "Para")] {
        run(&mut s, "library.add", json!({"library": lib, "kind": kind, "name": name}));
    }
    let r = run(&mut s, "library.export", json!({"library": lib}));
    let mut data: Value = serde_json::from_str(r["data"].as_str().unwrap()).unwrap();
    for (n, whole) in [("/charStyles/0/attrs/size", 31), ("/paraStyles/0/attrs/left_indent", 0), ("/paraStyles/0/char_attrs/size", 31)] {
        let n = data.pointer_mut(n).unwrap();
        assert!(n.is_f64() && n.as_f64() == Some(f64::from(whole)), "type gives {n} as a float");
        *n = json!(whole);
    }
    data["name"] = json!("Kept");
    let kept = run(&mut s, "library.import", json!({"data": data.to_string()}))["id"].as_str().unwrap().to_string();
    for (kind, name) in [("charStyle", "Head"), ("paraStyle", "Para")] {
        let r = run(&mut s, "library.add", json!({"library": kept, "kind": kind, "name": "Second"}));
        assert_eq!((r["name"].as_str(), r["existing"].as_bool()), (Some(name), Some(true)), "{kind}");
    }
    let u = run(&mut s, "text.create", json!({"x": 10, "y": 90, "text": "Body", "size": 9}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [u]}));
    let r = run(&mut s, "library.add", json!({"library": kept, "kind": "charStyle", "name": "Second"}));
    assert_eq!((r["name"].as_str(), r["existing"].as_bool()), (Some("Second"), Some(false)));
    let r = run(&mut s, "library.get", json!({"library": kept}));
    assert_eq!((r["charStyles"].as_array().unwrap().len(), r["paraStyles"].as_array().unwrap().len()), (2, 1));
}

/// Rename gives a library item a new name, trimmed, in its place and its group; a character style
/// keeps its attributes, a graphic its id. Another item of its kind with that name, an empty or
/// too long name, a name that isn't text and an unknown item or library are errors that change
/// nothing; a name with path characters is a name like any other; the item's own name writes
/// nothing; and the document's history is not touched.
#[test]
fn library_items_are_renamed_in_place() {
    let (mut s, g, c, st) = brand();
    let t = run(&mut s, "text.create", json!({"x": 10, "y": 120, "text": "Body", "size": 9}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [t]}));
    let other = run(&mut s, "library.add", json!({"kind": "charStyle", "name": "Body"}))["name"].as_str().unwrap().to_string();
    run(&mut s, "library.createGroup", json!({"name": "Brand", "items": [{"kind": "charStyle", "item": st}, {"kind": "fillColor", "item": c}]}));
    let undo = s.doc().unwrap().history.undo.len();
    let attrs = run(&mut s, "library.get", json!({}))["charStyles"][0]["attrs"].clone();
    let r = run(&mut s, "library.renameItem", json!({"kind": "charStyle", "item": st, "name": "  Title  "}));
    assert_eq!((r["item"].as_str(), r["name"].as_str()), (Some("Title"), Some("Title")));
    let got = run(&mut s, "library.get", json!({}));
    assert_eq!(got["charStyles"][0], json!({"name": "Title", "attrs": attrs}), "first still, the attributes kept");
    assert_eq!(got["charStyles"][1]["name"], other.as_str());
    assert_eq!(groups(&mut s), [("Brand".into(), refs(&[("charStyle", "Title"), ("color", &c)]))]);
    // A colour keeps its group under its new name; a graphic keeps its id.
    run(&mut s, "library.renameItem", json!({"kind": "strokeColor", "item": c, "name": "Navy"}));
    assert_eq!(groups(&mut s), [("Brand".into(), refs(&[("charStyle", "Title"), ("color", "Navy")]))]);
    let r = run(&mut s, "library.renameItem", json!({"kind": "graphic", "item": "Logo", "name": "Mark"}));
    assert_eq!(r["item"], g.as_str());
    let graphic = run(&mut s, "library.get", json!({}))["graphics"][0].clone();
    assert_eq!((graphic["id"].as_str(), graphic["name"].as_str()), (Some(g.as_str()), Some("Mark")));
    // Path characters are kept.
    run(&mut s, "library.renameItem", json!({"kind": "charStyle", "item": "Title", "name": "a/b\\c:d"}));
    assert_eq!(style_order_of(&mut s)[0], "a/b\\c:d");
    // Errors change nothing.
    let before = run(&mut s, "library.get", json!({}));
    let long = "x".repeat(257);
    for bad in [
        json!({"kind": "charStyle", "item": "a/b\\c:d", "name": other}),
        json!({"kind": "charStyle", "item": "a/b\\c:d", "name": "   "}),
        json!({"kind": "charStyle", "item": "a/b\\c:d", "name": long}),
        json!({"kind": "charStyle", "item": "a/b\\c:d", "name": 5}),
        json!({"kind": "charStyle", "item": "a/b\\c:d"}),
        json!({"kind": "charStyle", "item": "Nope", "name": "X"}),
        json!({"kind": "paraStyle", "item": "a/b\\c:d", "name": "X"}),
        json!({"kind": "brush", "item": "a/b\\c:d", "name": "X"}),
        json!({"library": "Nope", "kind": "charStyle", "item": "a/b\\c:d", "name": "X"}),
    ] {
        assert!(s.execute("library.renameItem", &bad).is_err(), "{bad}");
        assert_eq!(run(&mut s, "library.get", json!({})), before, "{bad}");
    }
    // A style of another kind may have the name, and 256 characters are allowed.
    run(&mut s, "library.renameItem", json!({"kind": "charStyle", "item": "a/b\\c:d", "name": "Navy"}));
    run(&mut s, "library.renameItem", json!({"kind": "charStyle", "item": "Navy", "name": "y".repeat(256)}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no document undo step");
}

/// The current library's character style names, in order.
fn style_order_of(s: &mut Session) -> Vec<String> {
    order(s, "charStyles", "name")
}

/// A rename is kept in the library's file; renaming an item to its own name writes nothing; and a
/// rename whose file can't be written is taken back.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_library_item_rename_is_saved_or_taken_back() {
    let dir = vectorcraft_testkit::TempDir::new("library-rename-item");
    let folder = dir.to_string_lossy().to_string();
    let mut s = session();
    s.libraries.set_dir(Some(folder.clone()));
    let lib = run(&mut s, "library.create", json!({"name": "Kept"}))["id"].as_str().unwrap().to_string();
    let t = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Body", "size": 12}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [t]}));
    run(&mut s, "library.add", json!({"kind": "charStyle", "name": "Body"}));
    run(&mut s, "library.renameItem", json!({"kind": "charStyle", "item": "Body", "name": "Text"}));
    let mut t2 = session();
    t2.libraries.set_dir(Some(folder.clone()));
    assert_eq!(style_order_of(&mut t2), ["Text"], "kept in the file");
    // The file can't be written (a folder stands where it goes): its own name still succeeds, as
    // it writes nothing; a new name fails and is taken back.
    let file = dir.join(format!("{lib}.vclibrary"));
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    run(&mut s, "library.renameItem", json!({"kind": "charStyle", "item": "Text", "name": " Text "}));
    assert!(s.execute("library.renameItem", &json!({"kind": "charStyle", "item": "Text", "name": "Copy"})).is_err());
    assert_eq!(style_order_of(&mut s), ["Text"], "taken back");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn libraries_are_kept_in_files_across_sessions() {
    let dir = std::env::temp_dir().join(format!("vc-libraries-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let folder = dir.to_string_lossy().to_string();
    let mut s = session();
    s.libraries.set_dir(Some(folder.clone()));
    let lib = run(&mut s, "library.create", json!({"name": "Kept"}))["id"].as_str().unwrap().to_string();
    let id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [id]}));
    run(&mut s, "library.add", json!({"library": lib, "kind": "graphic", "name": "Square"}));
    run(&mut s, "library.add", json!({"library": lib, "kind": "fillColor"}));
    let mut t = session();
    t.libraries.set_dir(Some(folder.clone()));
    let got = run(&mut t, "library.get", json!({"library": "Kept"}));
    assert_eq!(got["graphics"][0]["name"], "Square");
    assert_eq!(got["colors"].as_array().unwrap().len(), 1);
    run(&mut t, "library.delete", json!({"library": "Kept"}));
    let mut u = session();
    u.libraries.set_dir(Some(folder));
    assert_eq!(run(&mut u, "library.list", json!({}))["libraries"], json!([]), "deleting removes the file");
    // A damaged file is skipped.
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Bad.vclibrary"), b"{not json").unwrap();
    let mut v = session();
    v.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    assert_eq!(run(&mut v, "library.list", json!({}))["libraries"], json!([]));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Deleting a library asks the write guard, as each other write does. A refused delete keeps the
/// library and its file.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_write_guard_keeps_a_library() {
    let dir = vectorcraft_testkit::TempDir::new("guarded-library");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().into_owned()));
    let id = run(&mut s, "library.create", json!({"name": "Kept"}))["id"].as_str().unwrap().to_string();
    let file = dir.join(format!("{id}.vclibrary"));
    let bytes = std::fs::read(&file).unwrap();
    let guard = std::rc::Rc::new(|_: &std::path::Path| Err("this file stays".to_owned()));
    let refused = vectorcraft_engine_base::file_access::with_write_guard(guard, || s.execute("library.delete", &json!({"library": id})));
    let error = refused.unwrap_err().to_string();
    assert!(error.contains("this file stays"), "{error}");
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
    assert_eq!(run(&mut s, "library.list", json!({}))["libraries"][0]["name"], "Kept");
}

/// A refused file keeps the links to it too: the guard is asked about all of them before the first goes.
#[cfg(unix)]
#[test]
fn a_write_guard_on_a_library_file_keeps_its_links() {
    let dir = vectorcraft_testkit::TempDir::new("guarded-library-links");
    let (file, link) = (dir.join("Brand.vclibrary"), dir.join("Alias.vclibrary"));
    std::fs::write(&file, json!({"name": "Brand"}).to_string()).unwrap();
    std::os::unix::fs::symlink("Brand.vclibrary", &link).unwrap();
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().into_owned()));
    let guard = std::rc::Rc::new(|path: &std::path::Path| if path.ends_with("Brand.vclibrary") { Err("this file stays".to_owned()) } else { Ok(()) });
    let refused = vectorcraft_engine_base::file_access::with_write_guard(guard, || s.execute("library.delete", &json!({"library": "Brand"})));
    let error = refused.unwrap_err().to_string();
    assert!(error.contains("this file stays"), "{error}");
    assert!(file.is_file() && std::fs::symlink_metadata(&link).is_ok());
    run(&mut s, "library.delete", json!({"library": "Brand"}));
    assert!(!file.exists() && std::fs::symlink_metadata(&link).is_err());
}

/// The document `g` stores.
fn stored(g: &cmd::library::LibraryGraphic) -> vectorcraft_doc::Document {
    vectorcraft_format::load(&vectorcraft_format::base64_decode(&g.data).unwrap()).unwrap()
}

/// A graphic is stacked as its art is in the document, each object once, in whatever order `ids`
/// lists the objects.
#[test]
fn a_graphic_added_by_ids_is_stacked_as_in_the_document() {
    let mut s = session();
    let back = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 100, "height": 100}))["id"].clone();
    let front = run(&mut s, "shape.rectangle", json!({"x": 60, "y": 60, "width": 80, "height": 80}))["id"].clone();
    run(&mut s, "library.create", json!({"name": "Brand"}));
    assert_eq!(run(&mut s, "library.add", json!({"kind": "graphic", "ids": [front, back]}))["existing"], false);
    let doc = stored(&graphic(&s, "Brand"));
    let widths: Vec<i64> = doc.layers[0].children().unwrap().iter().map(|n| n.geometric_bounds().unwrap().width().round() as i64).collect();
    assert_eq!(widths, [100, 80], "the larger square lies below");
    for ids in [json!([back, front]), json!([back, front, back])] {
        let r = run(&mut s, "library.add", json!({"kind": "graphic", "ids": ids}));
        assert_eq!(r["existing"], true, "{ids} is the same graphic");
    }
}

/// Area type added by `ids` after the wrap object above it still flows around that object where the
/// graphic is placed.
#[test]
fn a_graphic_added_by_ids_keeps_type_flowing_around_its_wrap_object() {
    let mut s = session();
    let text = json!({"x": 0, "y": 0, "text": "word ".repeat(100), "size": 12, "area": {"width": 200, "height": 200}});
    let text = run(&mut s, "text.create", text)["id"].clone();
    let art = run(&mut s, "shape.rectangle", json!({"x": 50, "y": 60, "width": 60, "height": 60}))["id"].clone();
    run(&mut s, "object.textWrap.make", json!({"ids": [art]}));
    let item = run(&mut s, "library.add", json!({"kind": "graphic", "ids": [art, text]}))["id"].clone();
    run(&mut s, "file.new", json!({"width": 400, "height": 400}));
    run(&mut s, "library.use", json!({"kind": "graphic", "item": item}));
    assert_eq!(objects(&s), 2);
    let placed = s.doc().unwrap().doc.layers[0].children().unwrap();
    let vectorcraft_doc::NodeKind::Text(t) = &placed[0].kind else { panic!("the type is not below its wrap object") };
    assert_eq!(t.wrap.len(), 1, "the type flows around the object above it");
    assert!(placed[1].extras().wrap.is_some());
}

/// `library.editGraphic` opens a graphic as a document of its own, once, and `document.save` there
/// puts the changed art back in its place: the graphic keeps its id, name and group, and the
/// copies placed before stay as they are.
#[test]
fn a_library_graphic_is_edited_and_saved_back() {
    let (mut s, g, ..) = brand();
    run(&mut s, "library.createGroup", json!({"name": "Marks", "items": [{"kind": "graphic", "item": g}]}));
    run(&mut s, "library.use", json!({"kind": "graphic", "item": g, "center": [100, 100]}));
    let (lib, before, placed) = (s.libraries.current().unwrap().to_string(), graphic(&s, "Brand"), objects(&s));

    let r = run(&mut s, "library.editGraphic", json!({"library": "brand", "item": "Logo"}));
    assert_eq!((r["library"].as_str(), r["item"].as_str()), (Some(lib.as_str()), Some(g.as_str())));
    assert_eq!((r["index"].as_u64(), r["title"].as_str(), s.documents().len()), (Some(1), Some("Logo"), 2));
    let st = s.doc().unwrap();
    assert_eq!((st.title().as_str(), st.is_dirty(), st.path.is_none()), ("Logo", false, true));
    assert_eq!(objects(&s), 1);
    let r = run(&mut s, "document.save", json!({}));
    assert_eq!((r["kind"].as_str(), r["item"].as_str(), r["name"].as_str()), (Some("graphic"), Some(g.as_str()), Some("Logo")));
    assert_eq!(graphic(&s, "Brand"), before, "a save without changes leaves the graphic as it was");

    run(&mut s, "shape.ellipse", json!({"x": 100, "y": 0, "width": 40, "height": 30}));
    assert!(s.doc().unwrap().is_dirty());
    run(&mut s, "document.save", json!({}));
    assert!(!s.doc().unwrap().is_dirty(), "the document is saved");
    let after = graphic(&s, "Brand");
    assert_eq!((&after.id, &after.name), (&before.id, &before.name));
    assert!(after.width > 100.0 && after.height > before.height, "{} x {}", after.width, after.height);
    assert!(after.thumbnail != before.thumbnail && !after.thumbnail.is_empty(), "a new thumbnail");
    assert_eq!(stored(&after).layers[0].children().unwrap().len(), 2);
    assert_eq!(groups(&mut s), [("Marks".into(), refs(&[("graphic", &g)]))]);

    // Asked for again, its document comes to the front.
    s.set_active(0);
    assert_eq!(objects(&s), placed, "the copy placed before is as it was");
    assert_eq!(run(&mut s, "library.editGraphic", json!({"item": g}))["index"], 1);
    assert_eq!((s.documents().len(), objects(&s)), (2, 2));
}

/// The document of a graphic that moves to another library saves to the graphic there.
#[test]
fn a_moved_library_graphic_is_saved_back_where_it_is_now() {
    let (mut s, g, ..) = brand();
    let from = s.libraries.current().unwrap().to_string();
    let to = run(&mut s, "library.create", json!({"name": "Other"}))["id"].as_str().unwrap().to_string();
    run(&mut s, "library.editGraphic", json!({"library": from, "item": g}));
    run(&mut s, "library.moveItems", json!({"library": from, "items": [{"kind": "graphic", "item": g}], "to": to}));
    let before = graphic(&s, "Other");
    assert!(!s.doc().unwrap().is_dirty(), "the library still holds the art");
    run(&mut s, "shape.ellipse", json!({"x": 100, "y": 0, "width": 40, "height": 30}));
    let r = run(&mut s, "document.save", json!({}));
    assert_eq!((r["library"].as_str(), r["item"].as_str()), (Some(to.as_str()), Some(before.id.as_str())));
    assert_eq!(stored(&graphic(&s, "Other")).layers[0].children().unwrap().len(), 2);
    // Asked for in its library now, the document that is open comes to the front.
    s.set_active(0);
    assert_eq!(run(&mut s, "library.editGraphic", json!({"library": to, "item": before.id}))["index"], 1);
}

/// A graphic opens in the color mode of the document its art came from, and keeps the mode its
/// document has when it is saved.
#[test]
fn an_edited_graphic_keeps_its_color_mode() {
    use vectorcraft_doc::ColorMode;
    let mut s = session();
    run(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
    assert_eq!(s.doc().unwrap().doc.color_mode, ColorMode::Cmyk);
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].clone();
    let g = run(&mut s, "library.add", json!({"kind": "graphic", "ids": [id], "name": "Logo"}))["id"].clone();
    run(&mut s, "library.editGraphic", json!({"item": g}));
    assert_eq!(s.doc().unwrap().doc.color_mode, ColorMode::Cmyk);
    let new = vectorcraft_doc::Document::new_with_mode(1.0, 1.0, ColorMode::Cmyk);
    assert_eq!(s.doc().unwrap().doc.swatches, new.swatches, "the swatches a new CMYK document has");
    assert_eq!(s.doc().unwrap().doc.graphic_styles, new.graphic_styles);
    run(&mut s, "file.documentColorMode", json!({"mode": "rgb"}));
    run(&mut s, "document.save", json!({}));
    assert_eq!(stored(&graphic(&s, "Brand")).color_mode, ColorMode::Rgb);
}

/// The graphic style a graphic's art is linked to replaces the default style with its id, so the
/// art opens linked to its own style.
#[test]
fn an_edited_graphic_keeps_the_style_its_art_is_linked_to() {
    let mut s = session();
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].clone();
    let node = NodeId(id.as_u64().unwrap());
    s.edit("test", |d, _| {
        let mut styles = d.graphic_styles.to_vec();
        styles.iter_mut().filter(|x| x.id == 2).for_each(|x| x.name = "Mine".into());
        d.graphic_styles = styles.into();
        d.node_mut(node).unwrap().extras_mut().graphic_style = Some(2);
        Ok(())
    })
    .unwrap();
    let g = run(&mut s, "library.add", json!({"kind": "graphic", "ids": [id], "name": "Logo"}))["id"].clone();
    run(&mut s, "library.editGraphic", json!({"item": g}));
    let styles = &s.doc().unwrap().doc.graphic_styles;
    let linked: Vec<_> = styles.iter().filter(|x| x.id == 2).map(|x| x.name.as_str()).collect();
    assert_eq!(linked, ["Mine"]);
}

/// A graphic deleted in a `command.batch` that then fails stays deleted, so a new graphic that gets
/// its id is not the one the open document saves to.
#[test]
fn a_failed_batch_does_not_bring_a_deleted_graphics_edit_back() {
    let (mut s, g, ..) = brand();
    run(&mut s, "library.editGraphic", json!({"item": g}));
    let steps = json!([
        {"command": "library.removeItem", "params": {"kind": "graphic", "item": g}},
        {"command": "library.removeItem", "params": {"kind": "graphic", "item": "Nothing"}},
    ]);
    assert!(s.execute("command.batch", &json!({"commands": steps})).is_err());
    assert_eq!(s.libraries.get("Brand").unwrap().graphics.len(), 0);
    assert!(s.doc().unwrap().is_dirty(), "the document holds the only copy of the art");
    let id = run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 9, "height": 9}))["id"].clone();
    assert_eq!(run(&mut s, "library.add", json!({"kind": "graphic", "ids": [id], "name": "Dot"}))["id"], json!(g));
    let dot = graphic(&s, "Brand");
    assert!(run(&mut s, "document.save", json!({}))["dataBase64"].is_string());
    assert_eq!(graphic(&s, "Brand"), dot);

    // The same when a step closed the document before the graphic was deleted.
    run(&mut s, "library.editGraphic", json!({"item": g}));
    assert!(!s.doc().unwrap().is_dirty());
    let remove = json!({"command": "library.removeItem", "params": {"kind": "graphic", "item": g}});
    let steps = json!([{"command": "file.close", "params": {}}, remove, remove]);
    assert!(s.execute("command.batch", &json!({"commands": steps})).is_err());
    assert_eq!(s.doc().unwrap().title(), "Dot");
    assert!(s.doc().unwrap().is_dirty());
}

/// A document a failed `command.batch` puts back still saves to its graphic: over the art a step of
/// the batch saved there, and after a step closed the document and another graphic was opened.
#[test]
fn a_failed_batch_leaves_a_graphics_document_saving_to_it() {
    let (mut s, g, ..) = brand();
    let other = run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 9, "height": 9}))["id"].clone();
    let other = run(&mut s, "library.add", json!({"kind": "graphic", "ids": [other], "name": "Dot"}))["id"].clone();
    run(&mut s, "library.editGraphic", json!({"item": g}));
    let width = graphic(&s, "Brand").width;
    let fail = json!({"command": "library.removeItem", "params": {"kind": "graphic", "item": "Nothing"}});
    let steps = json!([
        {"command": "shape.rectangle", "params": {"x": 500, "y": 0, "width": 10, "height": 10}},
        {"command": "document.save", "params": {}},
        fail,
    ]);
    assert!(s.execute("command.batch", &json!({"commands": steps})).is_err());
    assert!(graphic(&s, "Brand").width > width, "the step's save stays in the library");
    assert!(s.doc().unwrap().is_dirty());
    run(&mut s, "document.save", json!({}));
    assert_eq!(graphic(&s, "Brand").width, width);
    assert!(!s.doc().unwrap().is_dirty());

    let open = s.documents().len();
    let steps = json!([{"command": "file.close", "params": {}}, {"command": "library.editGraphic", "params": {"item": other}}, fail]);
    assert!(s.execute("command.batch", &json!({"commands": steps})).is_err());
    assert_eq!(s.documents().len(), open);
    assert_eq!(run(&mut s, "document.save", json!({}))["item"], json!(g));
}

/// A document without unsaved changes, put back by a failed `command.batch` that closed it and
/// saved other art to its graphic from a second document, counts as not saved: Save puts its art
/// back into the library.
#[test]
fn a_failed_batch_that_saved_a_graphic_from_a_reopened_document_leaves_the_first_not_saved() {
    let (mut s, g, ..) = brand();
    run(&mut s, "library.editGraphic", json!({"item": g}));
    let width = graphic(&s, "Brand").width;
    assert!(!s.doc().unwrap().is_dirty());
    let steps = json!([
        {"command": "file.close", "params": {}},
        {"command": "library.editGraphic", "params": {"item": g}},
        {"command": "shape.rectangle", "params": {"x": 500, "y": 0, "width": 10, "height": 10}},
        {"command": "document.save", "params": {}},
        {"command": "library.removeItem", "params": {"kind": "graphic", "item": "Nothing"}},
    ]);
    assert!(s.execute("command.batch", &json!({"commands": steps})).is_err());
    assert!(graphic(&s, "Brand").width > width, "the step's save stays in the library");
    assert!(s.doc().unwrap().is_dirty());
    run(&mut s, "document.save", json!({}));
    assert_eq!(graphic(&s, "Brand").width, width);
}

/// Hidden art and guides stay in a graphic without making it larger, and are refused as all of it.
#[test]
fn hidden_art_and_guides_do_not_count_in_a_graphics_size() {
    let (mut s, g, ..) = brand();
    let before = graphic(&s, "Brand");
    run(&mut s, "library.editGraphic", json!({"item": g}));
    let far = run(&mut s, "shape.rectangle", json!({"x": 500, "y": 0, "width": 10, "height": 10}))["id"].clone();
    run(&mut s, "object.hide", json!({"ids": [far]}));
    let guide = run(&mut s, "shape.rectangle", json!({"x": 700, "y": 0, "width": 10, "height": 10}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [guide]}));
    run(&mut s, "view.guides.make", json!({}));
    run(&mut s, "document.save", json!({}));
    let after = graphic(&s, "Brand");
    assert_eq!((after.width, after.height), (before.width, before.height));
    assert_eq!(objects(&s), stored(&after).layers[0].children().unwrap().len(), "both are kept");
    // Placed, the art that shows is what goes where the graphic is dropped.
    s.set_active(0);
    let placed = run(&mut s, "library.use", json!({"kind": "graphic", "item": g, "center": [100, 100]}))["ids"][0].as_u64().unwrap();
    let center = s.doc().unwrap().doc.node(NodeId(placed)).unwrap().geometric_bounds().unwrap().center();
    assert!((center.x - 100.0).abs() < 1e-6 && (center.y - 100.0).abs() < 1e-6, "{center:?}");
    s.set_active(1);
    run(&mut s, "select.all", json!({}));
    run(&mut s, "object.hide", json!({}));
    let e = s.execute("document.save", &json!({})).unwrap_err().to_string();
    assert!(e.contains("the graphic has no art"), "{e}");
    assert_eq!(graphic(&s, "Brand"), after);
}

/// A clip group whose clipped art is hidden shows nothing: it does not make a graphic larger, and
/// is refused as all of it.
#[test]
fn a_clip_group_without_shown_art_does_not_count_in_a_graphics_size() {
    let (mut s, g, ..) = brand();
    let before = graphic(&s, "Brand");
    run(&mut s, "library.editGraphic", json!({"item": g}));
    let logo = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id.0;
    let art = run(&mut s, "shape.ellipse", json!({"x": 500, "y": 0, "width": 10, "height": 10}))["id"].clone();
    let clip = run(&mut s, "shape.rectangle", json!({"x": 500, "y": 0, "width": 30, "height": 30}))["id"].clone();
    run(&mut s, "object.clippingMask.make", json!({"ids": [art, clip]}));
    run(&mut s, "object.hide", json!({"ids": [art]}));
    run(&mut s, "document.save", json!({}));
    let after = graphic(&s, "Brand");
    assert_eq!((after.width, after.height), (before.width, before.height));
    assert_eq!(stored(&after).layers[0].children().unwrap().len(), 2, "the clip group is kept");
    run(&mut s, "object.hide", json!({"ids": [logo]}));
    let e = s.execute("document.save", &json!({})).unwrap_err().to_string();
    assert!(e.contains("the graphic has no art"), "{e}");
    assert_eq!(graphic(&s, "Brand"), after);
}

/// Saving names the document's settings and data that the graphic does not keep.
#[test]
fn saving_an_edited_graphic_names_the_settings_and_data_left_out() {
    let (mut s, g, ..) = brand();
    run(&mut s, "library.editGraphic", json!({"item": g}));
    run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 9, "height": 9}));
    assert_eq!(run(&mut s, "document.save", json!({}))["warnings"], json!([]));
    run(&mut s, "document.rasterEffectsSettings", json!({"resolution": "high"}));
    run(&mut s, "dataset.new", json!({"name": "A"}));
    let notes = ["the graphic does not keep the Document Raster Effects Settings", "the graphic does not keep the variables and data sets"];
    assert_eq!(run(&mut s, "document.save", json!({}))["warnings"], json!(notes));
}

#[test]
fn saving_an_edited_graphic_names_units_artboards_and_unused_swatches() {
    let (mut s, g, ..) = brand();
    run(&mut s, "library.editGraphic", json!({"item": g}));
    run(&mut s, "document.setUnits", json!({"units": "pixels"}));
    run(&mut s, "swatch.new", json!({"name": "Unused ink", "color": "#123456"}));
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut extra = doc.artboards[0].clone();
    extra.id += 1;
    extra.name = "Extra".into();
    doc.artboards.push(extra);
    let unused = doc.swatches.iter().find(|swatch| swatch.name == "Unused ink").unwrap().clone();
    doc.swatches.retain(|swatch| swatch.name != "Unused ink");
    doc.swatch_groups.push(vectorcraft_color::SwatchGroup { name: "Extra inks".into(), swatches: vec![unused] });
    let saved = run(&mut s, "document.save", json!({}));
    assert_eq!(
        saved["warnings"],
        json!([
            "the graphic does not keep the document's ruler units",
            "the graphic does not keep extra artboards",
            "the graphic does not keep unused swatches"
        ])
    );
}

/// A layer with a look of its own goes back into the library as a group that keeps it, a plain one
/// as its objects, and a template layer is left out. A layer's lock is not kept. The reply names
/// what the graphic doesn't keep.
#[test]
fn an_edited_graphic_keeps_what_its_layers_draw() {
    use vectorcraft_doc::{LayerColor, Node, NodeKind};
    let (mut s, g, ..) = brand();
    run(&mut s, "library.editGraphic", json!({"item": g}));
    let st = s.doc_mut().unwrap();
    let doc = std::sync::Arc::make_mut(&mut st.doc);
    let art = doc.layers[0].children().unwrap()[0].clone();
    for (name, visible, opacity) in [("Faint", true, 0.5), ("Hidden", false, 1.0), ("Template", true, 1.0)] {
        let (layer_id, id) = (doc.alloc_id(), doc.alloc_id());
        let mut copy = (*art).clone();
        copy.id = id;
        let mut layer = Node::layer(layer_id, name, LayerColor::Preset(0));
        layer.visible = visible;
        layer.opacity = opacity;
        layer.locked = true;
        if let NodeKind::Layer { children, template, printable, .. } = &mut layer.kind {
            children.push(std::sync::Arc::new(copy));
            *template = name == "Template";
            *printable = name != "Faint";
        }
        doc.layers.push(std::sync::Arc::new(layer));
    }
    let r = run(&mut s, "document.save", json!({}));
    let notes = ["the art of the layer “Faint”, which does not print, prints in the graphic", "the template layer “Template” is not in the graphic"];
    assert_eq!(r["warnings"], json!(notes));
    let doc = stored(&graphic(&s, "Brand"));
    let art = doc.layers[0].children().unwrap();
    let got: Vec<_> =
        art.iter().map(|n| (matches!(n.kind, NodeKind::Group { .. }), n.visible, n.opacity, n.children().map_or(0, |c| c.len()), n.locked)).collect();
    assert_eq!(got, [(false, true, 1.0, 0, false), (true, true, 0.5, 1, false), (true, false, 1.0, 1, false)]);
}

/// Area type of `words` words in a frame 200 points square at `x`, on the current layer.
fn square_of_type(s: &mut Session, x: f64, words: usize) -> Value {
    run(s, "text.create", json!({"x": x, "y": 0, "text": "word ".repeat(words), "size": 12, "area": {"width": 200, "height": 200}}))["id"].clone()
}

/// A square wrap object over the type [`square_of_type`] makes at 0, on the current layer.
fn wrap_square(s: &mut Session) -> Value {
    let art = run(s, "shape.rectangle", json!({"x": 50, "y": 60, "width": 60, "height": 60}))["id"].clone();
    run(s, "object.textWrap.make", json!({"ids": [art]}));
    art
}

/// Where the lines of type object `id` start and end in its text.
fn line_ends(s: &Session, id: &Value) -> Vec<(usize, usize)> {
    let d = &s.doc().unwrap().doc;
    let vectorcraft_doc::NodeKind::Text(t) = &d.node(NodeId(id.as_u64().unwrap())).unwrap().kind else { panic!("{id} is not type") };
    lines_of(t)
}

/// Where the lines of `t` start and end in its text.
fn lines_of(t: &vectorcraft_doc::TextObject) -> Vec<(usize, usize)> {
    vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).lines.iter().map(|l| (l.start, l.end)).collect()
}

/// Commands that put the objects of several layers together ([`put_together`]).
const TOGETHER: [&str; 6] =
    ["symbol.new", "symbol.duplicateLinked", "symbol.update", "object.pattern.make", "object.pattern.replaceArt", "file.place"];

/// A small square away from the art that [`put_together`] takes.
fn dot(s: &mut Session) -> Value {
    run(s, "shape.rectangle", json!({"x": 400, "y": 400, "width": 20, "height": 20}))["id"].clone()
}

/// The objects `ids` as `command` puts them together: the command's reply, the lines of each type object in
/// that art and whether an object there has text wrap options.
fn put_together(s: &mut Session, command: &str, ids: &Value) -> (Value, Vec<Vec<(usize, usize)>>, bool) {
    let reply = match command {
        "file.place" => {
            let data = vectorcraft_format::base64_encode(&vectorcraft_format::save(&s.doc().unwrap().doc, false));
            run(s, "file.new", json!({"width": 800, "height": 600}));
            run(s, command, json!({"name": "layers.vectorcraft", "dataBase64": data, "crop": "bounding"}))
        }
        "symbol.new" => run(s, command, json!({"ids": ids, "name": "Together"})),
        "symbol.duplicateLinked" => run(s, command, json!({"ids": ids})),
        "symbol.update" => {
            let first = dot(s);
            run(s, "symbol.new", json!({"ids": [first], "name": "Together"}));
            run(s, command, json!({"ids": ids, "name": "Together"}))
        }
        "object.pattern.replaceArt" => {
            let first = dot(s);
            run(s, "object.pattern.make", json!({"ids": [first], "name": "Together", "edit": false}));
            run(s, command, json!({"ids": ids, "name": "Together"}))
        }
        _ => run(s, command, json!({"ids": ids, "name": "Together", "edit": false})),
    };
    let st = s.doc().unwrap();
    let symbol = |name: &str| vec![st.doc.symbols.iter().find(|symbol| symbol.name == name).unwrap().art.clone()];
    let art = match command {
        "file.place" => vec![std::sync::Arc::new(st.doc.node(st.selection.objects[0]).unwrap().clone())],
        "symbol.new" | "symbol.update" => symbol("Together"),
        "symbol.duplicateLinked" => symbol("Linked Artwork"),
        _ => st.doc.pattern("Together").unwrap().art.clone(),
    };
    let (mut lines, mut wraps) = (vec![], false);
    for n in &art {
        n.walk(&mut |n| {
            wraps |= n.extras().wrap.is_some();
            if let NodeKind::Text(t) = &n.kind {
                lines.push(lines_of(t));
            }
        });
    }
    (reply, lines, wraps)
}

/// Whether the reply `r` warns that type can flow around an object of another layer.
fn warns_of_another_layer(r: &Value) -> bool {
    [&r["warning"], &r["warnings"][0]].iter().filter_map(|w| w.as_str()).any(|w| w.contains("on another layer"))
}

/// Area type and a wrap object of the layer above it keep the type's lines in a symbol, a pattern tile and
/// a placed file, where they are on one layer. The object has no text wrap options there. Art of one layer
/// keeps the options and the lines around the object.
#[test]
fn art_of_two_layers_keeps_its_lines_of_type_when_it_goes_together() {
    for command in TOGETHER {
        for two_layers in [true, false] {
            let mut s = session();
            let text = square_of_type(&mut s, 0.0, 100);
            let plain = line_ends(&s, &text);
            if two_layers {
                run(&mut s, "layer.new", json!({"name": "Art"}));
            }
            let art = wrap_square(&mut s);
            let lines = line_ends(&s, &text);
            assert_eq!(lines == plain, two_layers, "setup: type flows around art of its own layer only");
            let (reply, together, wraps) = put_together(&mut s, command, &json!([text, art]));
            assert_eq!((together, wraps), (vec![lines], !two_layers), "{command}, two layers: {two_layers}");
            assert!(!warns_of_another_layer(&reply), "{reply}");
        }
    }
}

/// A wrap object that also changes the lines of its own layer's type keeps its text wrap options in a symbol,
/// a pattern tile and a placed file, and the reply warns of it.
#[test]
fn art_that_goes_together_warns_of_a_wrap_object_that_type_of_two_layers_would_flow_around() {
    for command in TOGETHER {
        let mut s = session();
        let below = square_of_type(&mut s, 0.0, 100);
        run(&mut s, "layer.new", json!({"name": "Art"}));
        let own = square_of_type(&mut s, 0.0, 100);
        let art = wrap_square(&mut s);
        let flowing = line_ends(&s, &own);
        assert_ne!(flowing, line_ends(&s, &below), "setup: only the type of the object's layer flows around it");
        let (reply, together, wraps) = put_together(&mut s, command, &json!([below, own, art]));
        assert_eq!((together.last(), wraps), (Some(&flowing), true), "{command}");
        assert!(warns_of_another_layer(&reply), "{command}: {reply}");
    }
}

/// A linked file gives that warning when it is placed and again when its link is broken. It gives none when
/// the wrap object loses its options because only type of the other layer would flow around it.
#[test]
fn a_linked_file_warns_of_a_wrap_object_that_type_of_two_layers_would_flow_around() {
    let dir = std::env::temp_dir().join(format!("vc-linked-wrap-layers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, own_type) in [("both.vectorcraft", true), ("one.vectorcraft", false)] {
        let mut s = session();
        square_of_type(&mut s, 0.0, 100);
        run(&mut s, "layer.new", json!({"name": "Art"}));
        if own_type {
            square_of_type(&mut s, 0.0, 100);
        }
        wrap_square(&mut s);
        let path = dir.join(name);
        std::fs::write(&path, vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
        run(&mut s, "file.new", json!({"width": 800, "height": 600}));
        let placed = run(&mut s, "file.place", json!({"path": path, "link": true, "crop": "bounding"}));
        let st = s.doc().unwrap();
        assert!(matches!(st.doc.node(st.selection.objects[0]).unwrap().kind, NodeKind::PlacedDocument(_)), "{name}: {placed}");
        assert_eq!(warns_of_another_layer(&placed), own_type, "{name}: {placed}");
        let copied = run(&mut s, "links.embed", json!({}));
        assert_eq!(warns_of_another_layer(&copied), own_type, "{name}: {copied}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

fn has_wrap(s: &Session, id: &Value) -> bool {
    s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().extras().wrap.is_some()
}

/// The id of the first object of layer `layer`.
fn first_on(s: &Session, layer: usize) -> Value {
    json!(s.doc().unwrap().doc.layers[layer].children().unwrap()[0].id.0)
}

/// Area type and a wrap object of the layer above it keep their layers in the graphic, where the type
/// keeps its lines, also once the graphic is edited. They are placed on one layer with those lines.
#[test]
fn a_graphic_keeps_the_lines_of_type_under_a_wrap_object_of_another_layer() {
    for with_ids in [false, true] {
        let mut s = session();
        let text = square_of_type(&mut s, 0.0, 100);
        let plain = line_ends(&s, &text);
        run(&mut s, "layer.new", json!({"name": "Art"}));
        let art = wrap_square(&mut s);
        assert_eq!(line_ends(&s, &text), plain, "setup: the type does not flow around art of another layer");
        run(&mut s, "library.create", json!({"name": "Brand"}));
        let mut add = json!({"kind": "graphic"});
        if with_ids {
            run(&mut s, "select.none", json!({}));
            add["ids"] = json!([text, art]);
        } else {
            run(&mut s, "select.set", json!({"ids": [text, art]}));
        }
        let item = run(&mut s, "library.add", add)["id"].clone();
        let counts = |s: &Session| stored(&graphic(s, "Brand")).layers.iter().map(|l| l.children().unwrap().len()).collect::<Vec<_>>();
        assert_eq!(counts(&s), [1, 1], "with ids: {with_ids}");

        run(&mut s, "library.editGraphic", json!({"item": item}));
        assert_eq!(line_ends(&s, &first_on(&s, 0)), plain, "with ids: {with_ids}");
        assert!(has_wrap(&s, &first_on(&s, 1)), "the graphic keeps the text wrap options");
        run(&mut s, "shape.ellipse", json!({"x": 150, "y": 150, "width": 20, "height": 20}));
        run(&mut s, "document.save", json!({}));
        assert_eq!(counts(&s).iter().sum::<usize>(), 3);
        assert_eq!(counts(&s).len(), 2, "a saved graphic keeps the layers apart too");

        run(&mut s, "file.new", json!({"width": 400, "height": 400}));
        let r = run(&mut s, "library.use", json!({"kind": "graphic", "item": item}));
        assert_eq!((s.doc().unwrap().doc.layers.len(), objects(&s)), (1, 3));
        assert_eq!(line_ends(&s, &r["ids"][0]), plain, "with ids: {with_ids}");
        assert!(!has_wrap(&s, &r["ids"][1]));
        assert!(r["warning"].is_null(), "{r}");
    }
}

/// Type and a wrap object of one layer are stored on one layer, and the type flows around the object
/// where the graphic is placed.
#[test]
fn a_graphic_of_one_layer_keeps_type_flowing_around_its_wrap_object() {
    let mut s = session();
    let text = square_of_type(&mut s, 0.0, 100);
    let plain = line_ends(&s, &text);
    let art = wrap_square(&mut s);
    let wrapped = line_ends(&s, &text);
    assert_ne!(wrapped, plain, "setup: the type flows around the art");
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let item = run(&mut s, "library.add", json!({"kind": "graphic", "ids": [text, art]}))["id"].clone();
    assert_eq!(stored(&graphic(&s, "Brand")).layers.len(), 1);
    run(&mut s, "file.new", json!({"width": 400, "height": 400}));
    let r = run(&mut s, "library.use", json!({"kind": "graphic", "item": item}));
    assert_eq!(line_ends(&s, &r["ids"][0]), wrapped);
    assert!(has_wrap(&s, &r["ids"][1]));
    assert!(r["warning"].is_null(), "{r}");
}

/// A wrap object that changes the lines of its own layer's type too keeps its text wrap options where
/// the graphic is placed, and the reply tells that type of the other layer can flow around it. Type
/// of its own layer in a frame that it does not reach, or that ends above it, is no reason to keep
/// them.
#[test]
fn a_graphic_warns_of_a_wrap_object_that_type_of_two_layers_would_flow_around() {
    for (x, words, reached) in [(0.0, 100, true), (1000.0, 100, false), (0.0, 1, false)] {
        let mut s = session();
        let below = square_of_type(&mut s, 0.0, 100);
        let plain = line_ends(&s, &below);
        run(&mut s, "layer.new", json!({"name": "Art"}));
        let own = square_of_type(&mut s, x, words);
        let alone = line_ends(&s, &own);
        let art = wrap_square(&mut s);
        let flowing = line_ends(&s, &own);
        assert_eq!(flowing != alone, reached, "setup: type at {x}");
        run(&mut s, "library.create", json!({"name": "Brand"}));
        let item = run(&mut s, "library.add", json!({"kind": "graphic", "ids": [below, own, art]}))["id"].clone();
        run(&mut s, "file.new", json!({"width": 400, "height": 400}));
        let r = run(&mut s, "library.use", json!({"kind": "graphic", "item": item}));
        assert_eq!(line_ends(&s, &r["ids"][1]), flowing, "type at {x}");
        assert_eq!(line_ends(&s, &r["ids"][0]) == plain, !reached, "type at {x}");
        assert_eq!(has_wrap(&s, &r["ids"][2]), reached, "type at {x}");
        assert_eq!(r["warning"].as_str().is_some_and(|w| w.contains("on another layer")), reached, "{r}");
    }
}

#[test]
fn a_graphic_places_a_mockups_photo_and_artwork_when_its_settings_cannot_be_used() {
    let mut s = session();
    let png = vectorcraft_trace::Raster::from_fn(100, 100, |_, _| [128, 128, 128, 255]).encode_png();
    run(&mut s, "file.place", json!({"name": "photo.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false}));
    let photo = s.doc().unwrap().selection.objects[0];
    run(&mut s, "object.setBounds", json!({"x": 0, "y": 0, "width": 100, "height": 100, "reference": 0}));
    let art = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 40, "height": 40}))["id"].clone();
    run(&mut s, "object.mockup.make", json!({"ids": [photo.0, art]}));
    let bytes = vectorcraft_format::save(&s.doc().unwrap().doc, false);
    let mut file: Value = serde_json::from_slice(&bytes).unwrap();
    file["document"]["layers"][0]["kind"]["children"][0]["mockup"] = json!({});
    let data = vectorcraft_format::base64_encode(&serde_json::to_vec(&file).unwrap());
    let lib = import(&mut s, "Brand", json!({"graphics": [{"id": "g", "name": "Mockup", "width": 100, "height": 100, "data": data}]}));

    run(&mut s, "file.new", json!({"width": 200, "height": 200}));
    let r = run(&mut s, "library.use", json!({"library": lib, "kind": "graphic", "item": "g"}));
    assert_eq!(r["warning"], lost_mockup_note());
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    let group = s.doc().unwrap().doc.node(id).unwrap();
    assert!(group.extras().mockup.is_none());
    let [photo, artwork] = group.children().unwrap().as_slice() else { panic!("expected the photo and artwork") };
    assert!(matches!(photo.kind, NodeKind::Image(_)));
    assert!(matches!(artwork.kind, NodeKind::Envelope { .. }));
}

/// The warning for one Mockup whose settings can't be used.
fn lost_mockup_note() -> String {
    vectorcraft_doc::lost::Lost { mockups: 1, ..Default::default() }.notes().concat()
}

/// A pattern, a text style and a text item warn when art of the pattern in their data lost settings
/// that could not be used, as a graphic does.
#[test]
fn an_item_whose_pattern_art_lost_settings_warns_when_it_is_used() {
    let mut s = session();
    let lib = run(&mut s, "library.create", json!({}))["id"].as_str().unwrap().to_string();
    let sq = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"].clone();
    make_pattern(&mut s, &sq, "Dots");
    let t = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Dotted"}))["id"].clone();
    run(&mut s, "paint.setFill", json!({"swatch": "Dots", "ids": [t]}));
    run(&mut s, "select.set", json!({"ids": [t]}));
    run(&mut s, "library.add", json!({"library": lib, "kind": "fillPattern", "swatch": "Dots"}));
    for kind in ["charStyle", "text"] {
        run(&mut s, "library.add", json!({"library": lib, "kind": kind, "name": "Dotted"}));
    }
    let whole = run(&mut s, "library.export", json!({"library": lib}))["data"].as_str().unwrap().to_string();
    let mut damaged: Value = serde_json::from_str(&whole).unwrap();
    for list in ["patterns", "charStyles", "texts"] {
        let data = &mut damaged[list][0]["data"];
        let doc = vectorcraft_format::load(&vectorcraft_format::base64_decode(data.as_str().unwrap()).unwrap()).unwrap();
        assert!(doc.pattern("Dots").is_some(), "{list}");
        let mut file: Value = serde_json::from_slice(&vectorcraft_format::save(&doc, false)).unwrap();
        for pattern in file["document"]["patterns"].as_array_mut().unwrap().iter_mut().filter(|p| p["name"] == "Dots") {
            pattern["art"][0]["mockup"] = json!({});
        }
        *data = json!(vectorcraft_format::base64_encode(&serde_json::to_vec(&file).unwrap()));
    }

    let note = lost_mockup_note();
    for (library, warns) in [(whole, false), (damaged.to_string(), true)] {
        let lib = run(&mut s, "library.import", json!({"data": library}))["id"].as_str().unwrap().to_string();
        for (kind, item) in [("fillPattern", "Dots"), ("charStyle", "Dotted"), ("text", "Dotted")] {
            run(&mut s, "file.new", json!({"width": 200, "height": 200}));
            let t = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Type"}))["id"].clone();
            run(&mut s, "select.set", json!({"ids": [t]}));
            let r = run(&mut s, "library.use", json!({"library": lib, "kind": kind, "item": item}));
            assert!(s.doc().unwrap().doc.pattern("Dots").is_some(), "{kind}");
            assert_eq!(r.to_string().contains(&note), warns, "{kind}: {r}");
        }
    }
}

/// A wrap object that reaches a frame of threaded type of its own layer keeps its text wrap options
/// where the graphic is placed, also when it lies over a part of the frame without lines. A thread
/// whose frames it does not reach is no reason to keep them.
#[test]
fn a_graphic_warns_of_a_wrap_object_that_reaches_threaded_type_of_its_own_layer() {
    for (x, reached) in [(0.0, true), (1000.0, false)] {
        let mut s = session();
        let below = square_of_type(&mut s, 0.0, 100);
        let plain = line_ends(&s, &below);
        run(&mut s, "layer.new", json!({"name": "Art"}));
        let own = square_of_type(&mut s, x, 1);
        let next = run(&mut s, "shape.rectangle", json!({"x": x + 300.0, "y": 0, "width": 200, "height": 200}))["id"].clone();
        run(&mut s, "select.set", json!({"ids": [own, next]}));
        run(&mut s, "text.thread.create", json!({}));
        let alone = line_ends(&s, &own);
        let art = wrap_square(&mut s);
        assert_eq!(line_ends(&s, &own), alone, "setup: the art is below the only line of type at {x}");
        run(&mut s, "library.create", json!({"name": "Brand"}));
        let item = run(&mut s, "library.add", json!({"kind": "graphic", "ids": [below, own, next, art]}))["id"].clone();
        run(&mut s, "file.new", json!({"width": 400, "height": 400}));
        let r = run(&mut s, "library.use", json!({"kind": "graphic", "item": item}));
        assert_eq!(s.doc().unwrap().doc.text_threads.len(), 1, "the placed type is threaded");
        assert_eq!(line_ends(&s, &r["ids"][0]) == plain, !reached, "type at {x}");
        assert_eq!(has_wrap(&s, &r["ids"][3]), reached, "type at {x}");
        assert_eq!(r["warning"].as_str().is_some_and(|w| w.contains("on another layer")), reached, "{r}");
    }
}

/// A wrap object that holds area type keeps its text wrap options where the graphic is placed, and the
/// reply tells that type of the other layer can flow around it.
#[test]
fn a_graphic_warns_of_a_wrap_object_that_holds_area_type() {
    let mut s = session();
    let below = square_of_type(&mut s, 0.0, 100);
    let plain = line_ends(&s, &below);
    run(&mut s, "layer.new", json!({"name": "Art"}));
    let square = run(&mut s, "shape.rectangle", json!({"x": 50, "y": 60, "width": 60, "height": 60}))["id"].clone();
    let label = run(&mut s, "text.create", json!({"x": 55, "y": 65, "text": "Label", "size": 12, "area": {"width": 50, "height": 50}}))["id"].clone();
    let group = run(&mut s, "object.group", json!({"ids": [square, label]}))["id"].clone();
    run(&mut s, "object.textWrap.make", json!({"ids": [group]}));
    assert_eq!(line_ends(&s, &below), plain, "setup: the type does not flow around art of another layer");
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let item = run(&mut s, "library.add", json!({"kind": "graphic", "ids": [below, group]}))["id"].clone();
    run(&mut s, "file.new", json!({"width": 400, "height": 400}));
    let r = run(&mut s, "library.use", json!({"kind": "graphic", "item": item}));
    assert!(has_wrap(&s, &r["ids"][1]));
    assert_ne!(line_ends(&s, &r["ids"][0]), plain);
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("on another layer")), "{r}");
}

/// A wrapped group of another layer that changes the lines of type loses its text wrap options where
/// the graphic is placed. So does an object in it that would change them on its own, and one that is
/// far from the type keeps its options.
#[test]
fn a_placed_graphic_releases_only_the_objects_in_a_group_that_change_the_lines() {
    let mut s = session();
    let text = square_of_type(&mut s, 0.0, 100);
    let plain = line_ends(&s, &text);
    run(&mut s, "layer.new", json!({"name": "Art"}));
    let near = run(&mut s, "shape.rectangle", json!({"x": 50, "y": 60, "width": 60, "height": 60}))["id"].clone();
    let far = run(&mut s, "shape.rectangle", json!({"x": 1000, "y": 60, "width": 60, "height": 60}))["id"].clone();
    let group = run(&mut s, "object.group", json!({"ids": [near, far]}))["id"].clone();
    for id in [&near, &far, &group] {
        run(&mut s, "object.textWrap.make", json!({"ids": [id]}));
    }
    for id in [&near, &far, &group] {
        assert!(has_wrap(&s, id), "setup: {id} is a wrap object");
    }
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let item = run(&mut s, "library.add", json!({"kind": "graphic", "ids": [text, group]}))["id"].clone();
    run(&mut s, "file.new", json!({"width": 400, "height": 400}));
    let r = run(&mut s, "library.use", json!({"kind": "graphic", "item": item}));
    assert_eq!(line_ends(&s, &r["ids"][0]), plain);
    assert!(!has_wrap(&s, &r["ids"][1]));
    let placed = NodeId(r["ids"][1].as_u64().unwrap());
    let children = s.doc().unwrap().doc.node(placed).unwrap().children().unwrap();
    let wraps: Vec<bool> = children.iter().map(|c| c.extras().wrap.is_some()).collect();
    assert_eq!(wraps, [false, true], "only the object far from the type keeps its options");
    assert!(r["warning"].is_null(), "{r}");
}

/// Of up to eight wrap objects over the frame of another layer's type, only the one that changes its
/// lines loses its text wrap options. The others are below the last line. Of more objects, all lose
/// them.
#[test]
fn a_placed_graphic_releases_only_the_wrap_object_that_changes_the_lines() {
    for (below_lines, kept) in [(1, true), (7, true), (8, false)] {
        let mut s = session();
        let text = square_of_type(&mut s, 0.0, 10);
        let plain = line_ends(&s, &text);
        run(&mut s, "layer.new", json!({"name": "Art"}));
        let mut ids = vec![text, run(&mut s, "shape.rectangle", json!({"x": 50, "y": 10, "width": 60, "height": 20}))["id"].clone()];
        for i in 0..below_lines {
            ids.push(run(&mut s, "shape.rectangle", json!({"x": 5 + 20 * i, "y": 170, "width": 10, "height": 20}))["id"].clone());
        }
        for art in &ids[1..] {
            run(&mut s, "object.textWrap.make", json!({"ids": [art]}));
        }
        run(&mut s, "library.create", json!({"name": "Brand"}));
        let item = run(&mut s, "library.add", json!({"kind": "graphic", "ids": ids}))["id"].clone();
        run(&mut s, "file.new", json!({"width": 400, "height": 400}));
        let r = run(&mut s, "library.use", json!({"kind": "graphic", "item": item}));
        assert_eq!(line_ends(&s, &r["ids"][0]), plain, "{below_lines} objects below the lines");
        let mut wraps = vec![kept; below_lines + 1];
        wraps[0] = false;
        let placed: Vec<bool> = r["ids"].as_array().unwrap()[1..].iter().map(|id| has_wrap(&s, id)).collect();
        assert_eq!(placed, wraps, "{below_lines} objects below the lines");
        assert!(r["warning"].is_null(), "{r}");
    }
}

/// A save that would leave the graphic without art, and one after the graphic or its library is
/// gone, change no graphic of a library.
#[test]
fn an_edited_graphic_is_never_emptied_nor_another_one_replaced() {
    let (mut s, g, ..) = brand();
    let before = graphic(&s, "Brand");
    run(&mut s, "library.editGraphic", json!({"item": g}));
    run(&mut s, "select.all", json!({}));
    run(&mut s, "edit.clear", json!({}));
    let e = s.execute("document.save", &json!({})).unwrap_err().to_string();
    assert!(e.contains("the graphic has no art"), "{e}");
    assert!(s.doc().unwrap().is_dirty(), "the document still has its change to save");
    assert_eq!(graphic(&s, "Brand"), before);

    // The deleted graphic's id goes to the next one, which the document was not opened from.
    run(&mut s, "library.removeItem", json!({"kind": "graphic", "item": g}));
    let id = run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 9, "height": 9}))["id"].clone();
    assert_eq!(run(&mut s, "library.add", json!({"kind": "graphic", "ids": [id], "name": "Dot"}))["id"], json!(g));
    let dot = graphic(&s, "Brand");
    run(&mut s, "shape.rectangle", json!({"x": 50, "y": 0, "width": 9, "height": 9}));
    assert!(run(&mut s, "document.save", json!({}))["dataBase64"].is_string(), "saved as a document without a file");
    assert_eq!(graphic(&s, "Brand"), dot);

    // The same for a library deleted while its graphic is open.
    run(&mut s, "library.editGraphic", json!({"item": g}));
    assert!(!s.doc().unwrap().is_dirty());
    run(&mut s, "library.delete", json!({"library": "Brand"}));
    assert!(s.doc().unwrap().is_dirty(), "the document holds the only copy of the art, not saved anywhere");
    assert!(run(&mut s, "document.save", json!({}))["dataBase64"].is_string());
}

/// Save As gives an edited graphic's document a file of its own, which its saves write from then
/// on; Save a Copy leaves it with the library. The library's file holds what was saved.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn save_as_takes_an_edited_graphic_out_of_the_library() {
    let dir = vectorcraft_testkit::TempDir::new("library-edit-graphic");
    let folder = dir.join("folder").to_string_lossy().to_string();
    let mut s = session();
    s.libraries.set_dir(Some(folder.clone()));
    run(&mut s, "library.create", json!({"name": "Brand"}));
    let id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].clone();
    let g = run(&mut s, "library.add", json!({"kind": "graphic", "ids": [id], "name": "Logo"}))["id"].clone();
    run(&mut s, "library.editGraphic", json!({"item": g}));
    run(&mut s, "shape.rectangle", json!({"x": 80, "y": 0, "width": 20, "height": 20}));
    run(&mut s, "file.saveCopy", json!({"path": dir.join("copy.vectorcraft").to_string_lossy()}));
    assert_eq!(run(&mut s, "document.save", json!({}))["kind"], "graphic", "after Save a Copy, Save still writes the library");
    let mut other = session();
    other.libraries.set_dir(Some(folder));
    run(&mut other, "library.list", json!({}));
    let kept = graphic(&other, "Brand");
    assert!(kept.width > 80.0, "the library's file has the edited art: {}", kept.width);

    let own = dir.join("Logo.vectorcraft").to_string_lossy().to_string();
    run(&mut s, "file.saveAs", json!({"path": own}));
    run(&mut s, "shape.rectangle", json!({"x": 180, "y": 0, "width": 20, "height": 20}));
    assert_eq!(run(&mut s, "document.save", json!({}))["path"], own.as_str());
    assert_eq!(graphic(&s, "Brand"), kept, "the library's graphic is not touched");
    // The graphic is open nowhere now: it opens as a new document.
    assert_eq!(run(&mut s, "library.editGraphic", json!({"item": g}))["index"], 2);
}

/// What `library.editGraphic` can't open is an error that opens no document.
#[test]
fn a_graphic_that_cannot_be_edited_opens_nothing() {
    let (mut s, ..) = brand();
    let svg = vectorcraft_format::base64_encode(b"<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'/>");
    let graphic = |id: &str, data: &str| json!({"id": id, "name": id, "width": 9, "height": 9, "data": data});
    let data = json!({"name": "Bad", "graphics": [graphic("garbled", "%%%"), graphic("other", &svg)]});
    run(&mut s, "library.import", json!({"data": data.to_string()}));
    for (p, says) in [
        (json!({"library": "Bad"}), "missing `item`"),
        (json!({"library": "Bad", "item": "Logo"}), "no graphic `Logo`"),
        (json!({"library": "Nowhere", "item": "Logo"}), "Nowhere"),
        (json!({"library": "Bad", "item": "garbled"}), "damaged"),
        (json!({"library": "Bad", "item": "other"}), "can't be read"),
    ] {
        let e = s.execute("library.editGraphic", &p).unwrap_err().to_string();
        assert!(e.contains(says), "{p}: {e}");
        assert_eq!(s.documents().len(), 1, "{p}");
    }
}

/// The current library's groups as `library.get` reports them: (name, [(kind, item)]).
fn groups(s: &mut Session) -> Vec<(String, Vec<(String, String)>)> {
    let got = run(s, "library.get", json!({}));
    got["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| {
            let items = g["items"].as_array().unwrap().iter().map(|r| (r["kind"].as_str().unwrap().into(), r["item"].as_str().unwrap().into()));
            (g["name"].as_str().unwrap().to_string(), items.collect())
        })
        .collect()
}

fn refs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter().map(|(k, i)| (k.to_string(), i.to_string())).collect()
}

/// Graphics added one after another get ids of their own (the third used to repeat the second's).
#[test]
fn every_graphic_gets_an_id_of_its_own() {
    let mut s = session();
    run(&mut s, "library.create", json!({}));
    let mut ids = vec![];
    for x in [0, 30, 60, 90] {
        let r = run(&mut s, "shape.rectangle", json!({"x": x, "y": 0, "width": 10 + x, "height": 10}))["id"].clone();
        ids.push(run(&mut s, "library.add", json!({"kind": "graphic", "ids": [r]}))["id"].as_str().unwrap().to_string());
    }
    assert_eq!(ids, ["graphic", "graphic-2", "graphic-3", "graphic-4"]);
}

/// Items go into user-named groups and back out (#926); deleting a group keeps its items.
#[test]
fn items_are_grouped_moved_and_ungrouped() {
    let (mut s, g, c, st) = brand();
    assert!(groups(&mut s).is_empty(), "no groups yet");
    // A group made with items; a graphic is named by its name or its id.
    let r = run(&mut s, "library.createGroup", json!({"name": "Logos", "items": [{"kind": "graphic", "item": "Logo"}]}));
    assert_eq!(r["group"], "Logos");
    assert_eq!(groups(&mut s), [("Logos".into(), refs(&[("graphic", &g)]))]);
    // A name taken (ignoring case) gets a number.
    assert_eq!(run(&mut s, "library.createGroup", json!({"name": "logos"}))["group"], "logos 2");
    run(&mut s, "library.renameGroup", json!({"group": "logos 2", "name": "Palette"}));
    assert!(s.execute("library.renameGroup", &json!({"group": "Palette", "name": "LOGOS"})).is_err(), "another group's name");
    assert!(s.execute("library.renameGroup", &json!({"group": "Nope", "name": "X"})).is_err());
    // Moving an item takes it out of the group it was in; a colour is named as fill or stroke.
    run(&mut s, "library.moveItem", json!({"kind": "strokeColor", "item": c, "group": "palette"}));
    run(&mut s, "library.moveItem", json!({"kind": "charStyle", "item": st, "group": "Palette"}));
    let moved = run(&mut s, "library.moveItem", json!({"kind": "graphic", "item": "Logo", "group": "Palette"}));
    assert_eq!((moved["item"].as_str(), moved["group"].as_str()), (Some(g.as_str()), Some("Palette")));
    assert_eq!(groups(&mut s), [("Logos".into(), vec![]), ("Palette".into(), refs(&[("color", &c), ("charStyle", &st), ("graphic", &g)]))]);
    // Without a group, out of its group.
    assert!(run(&mut s, "library.moveItem", json!({"kind": "fillColor", "item": c}))["group"].is_null());
    assert!(s.execute("library.moveItem", &json!({"kind": "fillColor", "item": c, "group": "Nope"})).is_err());
    assert!(s.execute("library.moveItem", &json!({"kind": "fillColor", "item": "#nope", "group": "Palette"})).is_err());
    assert!(s.execute("library.createGroup", &json!({"items": [{"kind": "graphic", "item": "nope"}]})).is_err(), "no such item");
    assert_eq!(groups(&mut s).len(), 2, "a failed command makes no group");
    // A deleted item leaves its group.
    run(&mut s, "library.removeItem", json!({"kind": "charStyle", "item": st}));
    assert_eq!(groups(&mut s)[1].1, refs(&[("graphic", &g)]));
    // A deleted group's items stay, ungrouped.
    assert_eq!(run(&mut s, "library.deleteGroup", json!({"group": "Palette"}))["ungrouped"], 1);
    assert_eq!(run(&mut s, "library.get", json!({}))["graphics"].as_array().unwrap().len(), 1);
    assert_eq!(groups(&mut s), [("Logos".into(), vec![])]);
    assert_eq!(run(&mut s, "library.list", json!({}))["libraries"][0]["groups"], 1);
}

/// The names of the current library's `list` ("colors", "graphics"…), in their order.
fn order(s: &mut Session, list: &str, key: &str) -> Vec<String> {
    let got = run(s, "library.get", json!({}));
    got[list].as_array().unwrap().iter().map(|v| v[key].as_str().unwrap().to_string()).collect()
}

/// Dragging in the Libraries panel: an item moves just before or after another of its kind, into
/// that one's group or out of every group, and groups move to another place in the list.
#[test]
fn items_and_groups_are_reordered() {
    let mut s = session();
    run(&mut s, "library.create", json!({"name": "Brand"}));
    for (name, color) in [("Red", "#ff0000"), ("Green", "#00ff00"), ("Blue", "#0000ff"), ("Gray", "#808080")] {
        run(&mut s, "library.add", json!({"kind": "fillColor", "color": color, "name": name}));
    }
    // Before an item, and after one; on itself it stays.
    run(&mut s, "library.moveItem", json!({"kind": "fillColor", "item": "Blue", "before": "Red"}));
    assert_eq!(order(&mut s, "colors", "name"), ["Blue", "Red", "Green", "Gray"]);
    run(&mut s, "library.moveItem", json!({"kind": "fillColor", "item": "Blue", "after": "Gray"}));
    assert_eq!(order(&mut s, "colors", "name"), ["Red", "Green", "Gray", "Blue"]);
    run(&mut s, "library.moveItem", json!({"kind": "fillColor", "item": "Red", "before": "Red"}));
    assert_eq!(order(&mut s, "colors", "name"), ["Red", "Green", "Gray", "Blue"]);
    // Into a group next to an item there: the group lists it next to that one too.
    run(
        &mut s,
        "library.createGroup",
        json!({"name": "Cool", "items": [{"kind": "fillColor", "item": "Green"}, {"kind": "fillColor", "item": "Blue"}]}),
    );
    let r = run(&mut s, "library.moveItem", json!({"kind": "fillColor", "item": "Gray", "group": "Cool", "before": "Blue"}));
    assert_eq!(r["group"], "Cool");
    assert_eq!(order(&mut s, "colors", "name"), ["Red", "Green", "Gray", "Blue"]);
    assert_eq!(groups(&mut s), [("Cool".into(), refs(&[("color", "Green"), ("color", "Gray"), ("color", "Blue")]))]);
    // Next to an ungrouped item, without a group: out of its group.
    run(&mut s, "library.moveItem", json!({"kind": "fillColor", "item": "Blue", "before": "Red"}));
    assert_eq!(order(&mut s, "colors", "name"), ["Blue", "Red", "Green", "Gray"]);
    assert_eq!(groups(&mut s), [("Cool".into(), refs(&[("color", "Green"), ("color", "Gray")]))]);
    // Wrong asks change nothing.
    assert!(s.execute("library.moveItem", &json!({"kind": "fillColor", "item": "Red", "before": "Nope"})).is_err());
    assert!(s.execute("library.moveItem", &json!({"kind": "fillColor", "item": "Red", "before": "Blue", "after": "Gray"})).is_err());
    assert!(s.execute("library.moveItem", &json!({"kind": "charStyle", "item": "Red", "before": "Blue"})).is_err(), "not a style");
    assert_eq!(order(&mut s, "colors", "name"), ["Blue", "Red", "Green", "Gray"]);
    // Groups: to an index, past the end to the last place.
    run(&mut s, "library.createGroup", json!({"name": "Warm"}));
    run(&mut s, "library.createGroup", json!({"name": "Neutral"}));
    let names = |s: &mut Session| groups(s).into_iter().map(|(n, _)| n).collect::<Vec<_>>();
    assert_eq!(run(&mut s, "library.moveGroup", json!({"group": "neutral", "to": 0}))["to"], 0);
    assert_eq!(names(&mut s), ["Neutral", "Cool", "Warm"]);
    assert_eq!(run(&mut s, "library.moveGroup", json!({"group": "Neutral", "to": 99}))["to"], 2);
    assert_eq!(names(&mut s), ["Cool", "Warm", "Neutral"]);
    assert!(s.execute("library.moveGroup", &json!({"group": "Nope", "to": 0})).is_err());
    assert!(s.execute("library.moveGroup", &json!({"group": "Cool", "to": -1})).is_err());
    assert!(s.execute("library.moveGroup", &json!({"group": "Cool"})).is_err());
    assert_eq!(groups(&mut s)[0].1, refs(&[("color", "Green"), ("color", "Gray")]), "a group keeps its items when it moves");
}

/// Every kind of item a library holds.
const LISTS: &[(&str, &str)] = &[
    ("colors", "color"),
    ("colorThemes", "colorTheme"),
    ("gradients", "gradient"),
    ("patterns", "pattern"),
    ("charStyles", "charStyle"),
    ("paraStyles", "paraStyle"),
    ("texts", "text"),
    ("graphics", "graphic"),
];

/// A library "From" with one item of each kind, all in group G → its id, and the items by key.
fn one_of_each(s: &mut Session) -> (String, Value) {
    let red = json!({"model": "rgb", "r": 1, "g": 0, "b": 0});
    let stops = json!([{"offset": 0, "color": red}, {"offset": 1, "color": red}]);
    let items: Value = LISTS.iter().map(|(list, kind)| json!({"kind": kind, "item": if *list == "graphics" { "g" } else { *list }})).collect();
    let lists = json!({
        "colors": [{"name": "colors", "color": red, "spot": "Ink", "tint": 0.5}],
        "colorThemes": [{"name": "colorThemes", "colors": [{"name": "Tone", "color": red, "spot": "Ink", "tint": 0.5}]}],
        "gradients": [{"name": "gradients", "gradient": {"gradient": {"kind": "Linear", "stops": stops}, "angle": 30}}],
        "patterns": [{"name": "patterns", "pattern": "P", "data": "pattern"}],
        "charStyles": styles(&[("charStyles", 9.0)]),
        "paraStyles": styles(&[("paraStyles", 9.0)]),
        "texts": [{"name": "texts", "data": "type"}],
        "graphics": [{"id": "g", "name": "graphics", "width": 4, "height": 3, "data": "art"}],
        "groups": [{"name": "G", "items": items}]
    });
    (import(s, "From", lists), items)
}

/// `library.copyItems` adds an item of every kind to another library as it is, outside the
/// groups, and leaves the originals and their group alone.
#[test]
fn items_are_copied_to_another_library() {
    let mut s = session();
    let (from, items) = one_of_each(&mut s);
    let to = import(&mut s, "To", json!({"charStyles": styles(&[("First", 5.0)])}));
    let undo = s.doc().unwrap().history.undo.len();
    let before = get(&mut s, &from);
    let r = run(&mut s, "library.copyItems", json!({"library": "From", "items": items, "to": "To"}));
    assert_eq!((r["library"].as_str(), r["to"].as_str()), (Some(from.as_str()), Some(to.as_str())));
    let got = r["items"].as_array().unwrap();
    assert_eq!(got.len(), LISTS.len());
    assert_eq!(got.last(), Some(&json!({"kind": "graphic", "item": "g", "name": "graphics", "existing": false})));
    assert_eq!(s.libraries.get(&to).unwrap().texts, s.libraries.get(&from).unwrap().texts, "with the type itself");
    assert_eq!(get(&mut s, &from), before, "the originals stay");
    let after = get(&mut s, &to);
    for (list, _) in LISTS {
        let last = after[list].as_array().unwrap().last().unwrap_or_else(|| panic!("no {list}"));
        assert_eq!(last, &before[list][0], "{list}");
    }
    assert_eq!(names_in(&mut s, &to, "charStyles"), ["First", "charStyles"], "after the ones there");
    assert_eq!(after["groups"], json!([]));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "not a document edit");
}

/// `library.moveItems` also takes the items out of their library and its groups.
#[test]
fn items_are_moved_to_another_library() {
    let mut s = session();
    let (from, items) = one_of_each(&mut s);
    let to = import(&mut s, "To", json!({}));
    let before = get(&mut s, &from);
    run(&mut s, "library.moveItems", json!({"library": from, "items": items, "to": to}));
    let (left, got) = (get(&mut s, &from), get(&mut s, &to));
    for (list, _) in LISTS {
        assert_eq!(left[list], json!([]), "{list} left");
        assert_eq!(got[list], before[list], "{list} arrived");
    }
    assert_eq!(left["groups"], json!([{"name": "G", "items": []}]), "the group stays, empty");
}

/// Only the named items move: those of other kinds with their name, and the rest of the group,
/// stay. A graphic is named by its name or its id, and one named twice goes once.
#[test]
fn only_the_named_items_move() {
    let mut s = session();
    let from = import(
        &mut s,
        "From",
        json!({
            "charStyles": styles(&[("A", 1.0), ("B", 2.0), ("C", 3.0)]),
            "paraStyles": styles(&[("A", 1.0)]),
            "graphics": [{"id": "g", "name": "Logo", "width": 1, "height": 1, "data": "x"}],
            "groups": [{"name": "G", "items": [{"kind": "charStyle", "item": "A"}, {"kind": "charStyle", "item": "B"}]}]
        }),
    );
    let to = import(&mut s, "To", json!({}));
    let items = json!([
        {"kind": "charStyle", "item": "C"},
        {"kind": "charStyle", "item": "A"},
        {"kind": "graphic", "item": "Logo"},
        {"kind": "graphic", "item": "g"}
    ]);
    let r = run(&mut s, "library.moveItems", json!({"library": from, "items": items, "to": to}));
    assert_eq!(r["items"].as_array().unwrap().len(), 3);
    assert_eq!(names_in(&mut s, &to, "charStyles"), ["A", "C"], "in the library's order");
    assert_eq!(names_in(&mut s, &to, "graphics"), ["Logo"]);
    assert_eq!(names_in(&mut s, &from, "charStyles"), ["B"]);
    assert_eq!(names_in(&mut s, &from, "paraStyles"), ["A"]);
    assert_eq!(get(&mut s, &from)["groups"], json!([{"name": "G", "items": [{"kind": "charStyle", "item": "B"}]}]));
}

/// An item the other library has with the same contents is not added again. A name another item
/// has there gets a number, and a graphic whose id is taken there another id.
#[test]
fn items_whose_name_is_taken_are_reused_or_numbered() {
    let mut s = session();
    let art = |id: &str, name: &str, data: &str| json!({"id": id, "name": name, "width": 1, "height": 1, "data": data});
    let from = import(
        &mut s,
        "From",
        json!({"charStyles": styles(&[("Head", 20.0), ("Body", 9.0)]), "graphics": [art("graphic", "Logo", "new"), art("g", "Seal", "seal")]}),
    );
    let to = import(
        &mut s,
        "To",
        json!({
            "charStyles": styles(&[("Head", 10.0), ("Head 2", 11.0), ("Body", 9.0)]),
            "graphics": [art("graphic", "Logo", "old"), art("graphic-2", "Seal", "seal")]
        }),
    );
    let items = json!([
        {"kind": "charStyle", "item": "Head"},
        {"kind": "charStyle", "item": "Body"},
        {"kind": "graphic", "item": "graphic"},
        {"kind": "graphic", "item": "g"}
    ]);
    let want = |existing: bool| {
        json!([
            {"kind": "charStyle", "item": "Head 3", "name": "Head 3", "existing": existing},
            {"kind": "charStyle", "item": "Body", "name": "Body", "existing": true},
            {"kind": "graphic", "item": "graphic-3", "name": "Logo 2", "existing": existing},
            {"kind": "graphic", "item": "graphic-2", "name": "Seal", "existing": true}
        ])
    };
    let params = json!({"library": from, "items": items, "to": to});
    assert_eq!(run(&mut s, "library.copyItems", params.clone())["items"], want(false));
    let after = get(&mut s, &to);
    assert_eq!(names_in(&mut s, &to, "charStyles"), ["Head", "Head 2", "Body", "Head 3"]);
    assert_eq!(names_in(&mut s, &to, "graphics"), ["Logo", "Seal", "Logo 2"]);
    assert_eq!(after["charStyles"][3]["attrs"]["size"], 20.0);
    // The numbered copies are found again.
    assert_eq!(run(&mut s, "library.copyItems", params)["items"], want(true));
    assert_eq!(get(&mut s, &to), after, "nothing is added twice");
}

/// The names of a color theme's colors are part of its contents: a theme that differs from the one of
/// its name only in them is added under a numbered name, and the same one is not added again.
#[test]
fn a_moved_color_theme_keeps_the_names_of_its_colors() {
    let mut s = session();
    let duo = |color: &str| json!({"colorThemes": [{"name": "Duo", "colors": [{"name": color, "color": {"model": "gray", "k": 0.5}}]}]});
    let from = import(&mut s, "From", duo("Smoke"));
    let to = import(&mut s, "To", duo("Ash"));
    let params = json!({"library": from, "items": [{"kind": "colorTheme", "item": "Duo"}], "to": to});
    for (command, existing) in [("library.copyItems", false), ("library.moveItems", true)] {
        let r = run(&mut s, command, params.clone());
        assert_eq!(r["items"], json!([{"kind": "colorTheme", "item": "Duo 2", "name": "Duo 2", "existing": existing}]), "{command}");
    }
    let themes = get(&mut s, &to)["colorThemes"].clone();
    let read: Vec<_> = themes.as_array().unwrap().iter().map(|t| (t["name"].as_str().unwrap(), t["colors"][0]["name"].as_str().unwrap())).collect();
    assert_eq!(read, [("Duo", "Ash"), ("Duo 2", "Smoke")]);
    assert!(names_in(&mut s, &from, "colorThemes").is_empty());
}

/// A moved text style keeps the art of the pattern its characters are painted with, and one that
/// differs from the style of its name only in that art is added under a numbered name.
#[test]
fn a_moved_text_style_keeps_its_pattern() {
    let mut s = session();
    let mut lib = |side: f64| {
        run(&mut s, "file.new", json!({"width": 300, "height": 300}));
        let square = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": side, "height": side}))["id"].clone();
        make_pattern(&mut s, &square, "Dots");
        let t = run(&mut s, "text.create", json!({"x": 10, "y": 50, "text": "Dotted"}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"swatch": "Dots", "ids": [t]}));
        run(&mut s, "select.set", json!({"ids": [t]}));
        let id = run(&mut s, "library.create", json!({"name": format!("Dots {side}")}))["id"].as_str().unwrap().to_string();
        run(&mut s, "library.add", json!({"library": id, "kind": "charStyle", "name": "Dotted"}));
        id
    };
    let (from, to) = (lib(10.0), lib(6.0));
    let moved = s.libraries.get(&from).unwrap().char_styles[0].data.clone();
    assert!(!moved.is_empty(), "the style holds its pattern");
    let r = run(&mut s, "library.moveItems", json!({"library": from, "items": [{"kind": "charStyle", "item": "Dotted"}], "to": to}));
    assert_eq!(r["items"], json!([{"kind": "charStyle", "item": "Dotted 2", "name": "Dotted 2", "existing": false}]));
    assert!(names_in(&mut s, &from, "charStyles").is_empty());
    assert_eq!(s.libraries.get(&to).unwrap().char_styles[1].data, moved);
}

/// A graphic open for editing that moves to a library that has it already leaves its document as one
/// that was never saved: Save there changes neither library. A copied one stays open for editing where
/// it was.
#[test]
fn a_moved_graphic_leaves_the_document_it_is_edited_in() {
    let (mut s, g, ..) = brand();
    let to = run(&mut s, "library.create", json!({"name": "Client"}))["id"].clone();
    run(&mut s, "library.editGraphic", json!({"library": "Brand", "item": g}));
    let params = json!({"library": "Brand", "items": [{"kind": "graphic", "item": g}], "to": to});
    run(&mut s, "library.copyItems", params.clone());
    assert!(!s.doc().unwrap().is_dirty());
    assert_eq!(run(&mut s, "document.save", json!({}))["kind"], "graphic", "the copied graphic is still the one edited");
    run(&mut s, "library.moveItems", params);
    assert!(s.doc().unwrap().is_dirty(), "the moved graphic's document is not saved anywhere");
    let before = graphic(&s, "Client");
    run(&mut s, "shape.ellipse", json!({"x": 100, "y": 0, "width": 40, "height": 30}));
    assert!(run(&mut s, "document.save", json!({}))["dataBase64"].is_string(), "saved as a document without a file");
    assert_eq!(graphic(&s, "Client"), before);
    assert!(names_in(&mut s, "Brand", "graphics").is_empty());
}

/// An item that needs a number does not take the name of one that comes with it.
#[test]
fn a_numbered_item_leaves_the_names_that_come_with_it() {
    let mut s = session();
    let from = import(&mut s, "From", json!({"charStyles": styles(&[("Blue", 1.0), ("Blue 2", 2.0)])}));
    let to = import(&mut s, "To", json!({"charStyles": styles(&[("Blue", 9.0)])}));
    let items = json!([{"kind": "charStyle", "item": "Blue"}, {"kind": "charStyle", "item": "Blue 2"}]);
    for existing in [false, true] {
        let r = run(&mut s, "library.copyItems", json!({"library": from, "items": items, "to": to}));
        let got: Vec<_> = r["items"].as_array().unwrap().iter().map(|i| (i["name"].as_str().unwrap(), i["existing"].as_bool().unwrap())).collect();
        assert_eq!(got, [("Blue 3", existing), ("Blue 2", existing)]);
    }
    let sizes: Vec<f64> = get(&mut s, &to)["charStyles"].as_array().unwrap().iter().map(|t| t["attrs"]["size"].as_f64().unwrap()).collect();
    assert_eq!(sizes, [9.0, 1.0, 2.0]);
}

/// Two items that differ in name alone stay two items when one of them needs a number.
#[test]
fn items_with_the_same_contents_are_not_joined() {
    let mut s = session();
    let from = import(&mut s, "From", json!({"charStyles": styles(&[("Blue 2", 1.0), ("Blue", 1.0)])}));
    let to = import(&mut s, "To", json!({"charStyles": styles(&[("Blue", 9.0)])}));
    let items = json!([{"kind": "charStyle", "item": "Blue 2"}, {"kind": "charStyle", "item": "Blue"}]);
    run(&mut s, "library.moveItems", json!({"library": from, "items": items, "to": to}));
    let got = get(&mut s, &to);
    let names: Vec<&str> = got["charStyles"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Blue", "Blue 2", "Blue 3"]);
}

/// They also stay two when the other library has one of them already: `Blue 2` there is the
/// `Blue 2` that moves, not the `Blue` that needs a number. Alone, `Blue` is that item.
#[test]
fn an_item_there_already_stands_for_one_moved_item() {
    let mut s = session();
    let from = import(&mut s, "From", json!({"charStyles": styles(&[("Blue", 1.0), ("Blue 2", 1.0)])}));
    let to = import(&mut s, "To", json!({"charStyles": styles(&[("Blue", 9.0), ("Blue 2", 1.0)])}));
    let blue = json!({"kind": "charStyle", "item": "Blue"});
    let r = run(&mut s, "library.copyItems", json!({"library": from, "items": [blue], "to": to}));
    assert_eq!(r["items"], json!([{"kind": "charStyle", "item": "Blue 2", "name": "Blue 2", "existing": true}]));
    assert_eq!(names_in(&mut s, &to, "charStyles"), ["Blue", "Blue 2"]);
    let r = run(&mut s, "library.moveItems", json!({"library": from, "items": [blue, {"kind": "charStyle", "item": "Blue 2"}], "to": to}));
    assert_eq!(
        r["items"],
        json!([
            {"kind": "charStyle", "item": "Blue 3", "name": "Blue 3", "existing": false},
            {"kind": "charStyle", "item": "Blue 2", "name": "Blue 2", "existing": true}
        ])
    );
    assert_eq!(names_in(&mut s, &to, "charStyles"), ["Blue", "Blue 2", "Blue 3"]);
    assert!(names_in(&mut s, &from, "charStyles").is_empty());
}

/// The numbered copy of an item is found again when a different item of that name comes with it.
#[test]
fn a_numbered_copy_is_found_beside_a_different_item_of_its_name() {
    let mut s = session();
    let from = import(&mut s, "From", json!({"charStyles": styles(&[("Blue", 1.0), ("Blue 2", 2.0)])}));
    let to = import(&mut s, "To", json!({"charStyles": styles(&[("Blue", 9.0), ("Blue 2", 1.0)])}));
    let items = json!([{"kind": "charStyle", "item": "Blue"}, {"kind": "charStyle", "item": "Blue 2"}]);
    for existing in [false, true] {
        let r = run(&mut s, "library.copyItems", json!({"library": from, "items": items, "to": to}));
        assert_eq!(
            r["items"],
            json!([
                {"kind": "charStyle", "item": "Blue 2", "name": "Blue 2", "existing": true},
                {"kind": "charStyle", "item": "Blue 2 2", "name": "Blue 2 2", "existing": existing}
            ])
        );
        assert_eq!(names_in(&mut s, &to, "charStyles"), ["Blue", "Blue 2", "Blue 2 2"]);
    }
}

/// Two long names that are cut to one numbered name are not joined there either.
#[test]
fn long_names_cut_to_one_name_stay_two_items() {
    let mut s = session();
    let cut = "é".repeat(254);
    let (a, b, two) = (format!("{cut}aa"), format!("{cut}bb"), format!("{cut} 2"));
    let from = import(&mut s, "From", json!({"charStyles": styles(&[(&a, 1.0), (&b, 1.0)])}));
    let to = import(&mut s, "To", json!({"charStyles": styles(&[(&a, 9.0), (&b, 9.0), (&two, 1.0)])}));
    let items = json!([{"kind": "charStyle", "item": a}, {"kind": "charStyle", "item": b}]);
    run(&mut s, "library.moveItems", json!({"library": from, "items": items, "to": to}));
    assert_eq!(names_in(&mut s, &to, "charStyles"), [a, b, two, format!("{cut} 3")]);
}

/// `items` takes the place of `kind` and `item`: either beside it is an error.
#[test]
fn items_beside_a_kind_or_an_item_are_an_error() {
    let mut s = session();
    let lib = import(&mut s, "Brand", json!({"charStyles": styles(&[("A", 1.0), ("B", 2.0)])}));
    let items = json!([{"kind": "charStyle", "item": "A"}]);
    for (key, value) in [("kind", json!("charStyle")), ("item", json!("B")), ("item", json!(5))] {
        for command in ["library.removeItem", "library.moveItem"] {
            let mut params = json!({"library": lib, "items": items});
            params[key] = value.clone();
            let error = s.execute(command, &params).unwrap_err().to_string();
            assert!(error.contains("not both"), "{command} with {key}: {error}");
        }
    }
    assert_eq!(get(&mut s, &lib)["charStyles"].as_array().unwrap().len(), 2);
}

/// A numbered name stays within the 256 characters a name may have.
#[test]
fn a_long_name_is_cut_to_take_its_number() {
    let mut s = session();
    let long = "é".repeat(256);
    let from = import(&mut s, "From", json!({"charStyles": styles(&[(&long, 1.0)])}));
    let to = import(&mut s, "To", json!({"charStyles": styles(&[(&long, 2.0)])}));
    run(&mut s, "library.copyItems", json!({"library": from, "items": [{"kind": "charStyle", "item": long}], "to": to}));
    assert_eq!(names_in(&mut s, &to, "charStyles"), [long.clone(), format!("{} 2", "é".repeat(254))]);
}

/// A copied graphic is placed from the library it went to.
#[test]
fn a_copied_graphic_is_usable() {
    let (mut s, g, _, _) = brand();
    let to = run(&mut s, "library.create", json!({"name": "Client"}))["id"].clone();
    run(&mut s, "library.moveItems", json!({"library": "Brand", "items": [{"kind": "graphic", "item": g}], "to": to}));
    let count = objects(&s);
    run(&mut s, "library.use", json!({"library": "Client", "kind": "graphic", "item": "Logo"}));
    assert_eq!(objects(&s), count + 1);
}

/// A bad ask changes neither library, also when others of its items are good.
#[test]
fn a_failed_copy_or_move_changes_nothing() {
    let mut s = session();
    let from = import(&mut s, "From", json!({"charStyles": styles(&[("A", 1.0)])}));
    let to = import(&mut s, "To", json!({"charStyles": styles(&[("B", 1.0)])}));
    let before = (get(&mut s, &from), get(&mut s, &to));
    let a = json!([{"kind": "charStyle", "item": "A"}]);
    for (params, want) in [
        (json!({"library": from, "items": a}), "missing `to`"),
        (json!({"library": from, "items": a, "to": "Nope"}), "no library `Nope`"),
        (json!({"library": from, "items": a, "to": "from"}), "`to` is the library the items are in"),
        (json!({"library": 42, "items": a, "to": to}), "`library` must be a string"),
        (json!({"library": from, "items": a, "to": 42}), "`to` must be a string"),
        // The current library, `To`, has the item.
        (json!({"library": 5, "items": [{"kind": "charStyle", "item": "B"}], "to": from}), "`library` must be a string"),
        (json!({"library": from, "to": to}), "missing `items`"),
        (json!({"library": from, "items": [], "to": to}), "missing `items`"),
        (json!({"library": from, "items": "A", "to": to}), "`items` is a list of {kind, item}"),
        (json!({"library": from, "items": ["A"], "to": to}), "kind"),
        (json!({"library": from, "items": [a[0], {"kind": "paraStyle", "item": "A"}], "to": to}), "the library has no item `A`"),
    ] {
        for command in ["library.copyItems", "library.moveItems"] {
            let e = s.execute(command, &params).err().unwrap_or_else(|| panic!("{command} {params} ran")).to_string();
            assert!(e.contains(want), "{command} {params}: {e}");
            assert_eq!((get(&mut s, &from), get(&mut s, &to)), before, "{command} {params}");
        }
    }
}

/// A move is kept in both files. When the library the items leave can't be written, they stay
/// there and the other library gives up the ones it got.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_move_is_saved_or_taken_back() {
    let dir = vectorcraft_testkit::TempDir::new("library-move-items");
    let folder = dir.to_string_lossy().to_string();
    let mut s = session();
    s.libraries.set_dir(Some(folder.clone()));
    let from = import(&mut s, "From", json!({"charStyles": styles(&[("A", 1.0), ("B", 2.0), ("C", 3.0)])}));
    let to = import(&mut s, "To", json!({"charStyles": styles(&[("C", 3.0)])}));
    let item = |name: &str| json!({"kind": "charStyle", "item": name});
    run(&mut s, "library.moveItems", json!({"library": from, "items": [item("A")], "to": to}));
    let kept = |id: &str, want: &[&str]| {
        let mut t = session();
        t.libraries.set_dir(Some(folder.clone()));
        assert_eq!(names_in(&mut t, id, "charStyles"), want, "kept in the file of {id}");
    };
    kept(&from, &["B", "C"]);
    kept(&to, &["C", "A"]);
    // A folder stands where the file of `From` goes.
    let file = dir.join(format!("{from}.vclibrary"));
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert!(s.execute("library.moveItems", &json!({"library": from, "items": [item("B"), item("C")], "to": to})).is_err());
    assert_eq!(names_in(&mut s, &from, "charStyles"), ["B", "C"]);
    assert_eq!(names_in(&mut s, &to, "charStyles"), ["C", "A"], "`B` is taken back, `C` was there");
    kept(&to, &["C", "A"]);
}

/// A copy of an item that the other library has already writes its file, which another program can
/// have removed.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_copy_that_adds_nothing_writes_the_file() {
    let dir = vectorcraft_testkit::TempDir::new("library-copy-nothing");
    let folder = dir.to_string_lossy().to_string();
    let mut s = session();
    s.libraries.set_dir(Some(folder.clone()));
    let from = import(&mut s, "From", json!({"charStyles": styles(&[("A", 1.0)])}));
    let to = import(&mut s, "To", json!({"charStyles": styles(&[("A", 1.0)])}));
    std::fs::remove_file(dir.join(format!("{to}.vclibrary"))).unwrap();
    let r = run(&mut s, "library.copyItems", json!({"library": from, "items": [{"kind": "charStyle", "item": "A"}], "to": to}));
    assert_eq!(r["items"], json!([{"kind": "charStyle", "item": "A", "name": "A", "existing": true}]));
    let mut t = session();
    t.libraries.set_dir(Some(folder));
    assert_eq!(names_in(&mut t, &to, "charStyles"), ["A"]);
}

/// One call may name every item of a library that is full in every kind.
#[test]
fn a_list_of_items_may_name_every_kind_in_full() {
    let mut s = session();
    let from = run(&mut s, "library.create", json!({"name": "From"}))["id"].as_str().unwrap().to_string();
    let to = run(&mut s, "library.create", json!({"name": "To"}))["id"].as_str().unwrap().to_string();
    let mut error = |items: usize| {
        let items = vec![json!({"kind": "color", "item": "none"}); items];
        s.execute("library.copyItems", &json!({"library": from, "items": items, "to": to})).unwrap_err().to_string()
    };
    let full = 10_000 * LISTS.len();
    let too_long = "`items` is a list of {kind, item}";
    assert!(!error(full).contains(too_long), "the list is read, and no item has the name");
    assert!(error(full + 1).contains(too_long));
}

/// A library file and the links to it in the library folder are one library, under the name of the
/// file: moving an item between two of them would lose it. A link to a file elsewhere is a library.
#[cfg(unix)]
#[test]
fn a_library_file_and_its_links_are_one_library() {
    use std::os::unix::fs::symlink;
    let dir = vectorcraft_testkit::TempDir::new("library-links");
    let (folder, elsewhere) = (dir.join("libraries"), dir.join("elsewhere"));
    std::fs::create_dir_all(&elsewhere).unwrap();
    let write = |path: &std::path::Path, name: &str| std::fs::write(path, json!({"name": name}).to_string()).unwrap();
    std::fs::create_dir_all(&folder).unwrap();
    write(&folder.join("Brand.vclibrary"), "Brand");
    write(&folder.join("Client.vclibrary"), "Client");
    write(&elsewhere.join("Shared.vclibrary"), "Shared");
    // `Alias` sorts before the file it names.
    symlink("Brand.vclibrary", folder.join("Alias.vclibrary")).unwrap();
    for name in ["Team", "Work"] {
        symlink(elsewhere.join("Shared.vclibrary"), folder.join(format!("{name}.vclibrary"))).unwrap();
    }
    let mut s = session();
    s.libraries.set_dir(Some(folder.to_string_lossy().to_string()));
    let ids: Vec<&str> = s.libraries.all().iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(ids, ["Brand", "Client", "Team"]);
    // A new library does not take the name of a link that is left out, or of one that leads nowhere.
    symlink(elsewhere.join("Gone.vclibrary"), folder.join("Gone.vclibrary")).unwrap();
    for (name, id) in [("Alias", "Alias 2"), ("Gone", "Gone 2")] {
        assert_eq!(run(&mut s, "library.create", json!({"name": name}))["id"], id);
    }
    // A deleted library takes the links to its file with it, and the file of a link stays.
    for id in ["Brand", "Team"] {
        run(&mut s, "library.delete", json!({"library": id}));
    }
    let mut left: Vec<String> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    left.sort();
    assert_eq!(left, ["Alias 2.vclibrary", "Client.vclibrary", "Gone 2.vclibrary", "Gone.vclibrary", "libraries.lock"]);
    assert!(elsewhere.join("Shared.vclibrary").is_file());
}

/// A library whose file has become a link to another library's file since it was read takes no items
/// from that one, and gives it none: the second write would undo the first.
#[cfg(unix)]
#[test]
fn items_do_not_move_between_two_names_of_one_file() {
    let dir = vectorcraft_testkit::TempDir::new("library-one-file");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    let from = import(&mut s, "From", json!({"charStyles": styles(&[("A", 1.0)])}));
    let to = import(&mut s, "To", json!({"charStyles": styles(&[("B", 2.0)])}));
    let (file, link) = (dir.join(format!("{from}.vclibrary")), dir.join(format!("{to}.vclibrary")));
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&file, &link).unwrap();
    let before = (std::fs::read(&file).unwrap(), get(&mut s, &from), get(&mut s, &to));
    for (from, to, item) in [(&from, &to, "A"), (&to, &from, "B")] {
        for command in ["library.copyItems", "library.moveItems"] {
            let params = json!({"library": from, "items": [{"kind": "charStyle", "item": item}], "to": to});
            let e = s.execute(command, &params).unwrap_err().to_string();
            assert!(e.contains("are kept in one file"), "{command}: {e}");
        }
    }
    assert_eq!((std::fs::read(&file).unwrap(), get(&mut s, &from), get(&mut s, &to)), before);
}

/// Deleting a library leaves the link that another library's file has become since it was read: that
/// library is still listed.
#[cfg(unix)]
#[test]
fn deleting_a_library_leaves_the_link_of_another_listed_one() {
    let dir = vectorcraft_testkit::TempDir::new("library-listed-link");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    let gone = import(&mut s, "Gone", json!({"charStyles": styles(&[("A", 1.0)])}));
    let kept = import(&mut s, "Kept", json!({"charStyles": styles(&[("B", 2.0)])}));
    let (file, link) = (dir.join(format!("{gone}.vclibrary")), dir.join(format!("{kept}.vclibrary")));
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&file, &link).unwrap();
    run(&mut s, "library.delete", json!({"library": gone}));
    let ids: Vec<&str> = s.libraries.all().iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(ids, [kept.as_str()]);
    assert!(std::fs::symlink_metadata(&link).is_ok(), "the link stays");
    assert!(std::fs::symlink_metadata(&file).is_err(), "the deleted library's file is gone");
}

/// Another program can make one library's file a link to another's after both were read. Neither
/// command writes then: each library would write over the other's items.
#[cfg(unix)]
#[test]
fn items_do_not_go_to_a_library_that_shares_the_file() {
    let dir = vectorcraft_testkit::TempDir::new("library-one-file");
    let mut s = session();
    s.libraries.set_dir(Some(dir.to_string_lossy().to_string()));
    let from = import(&mut s, "From", json!({"charStyles": styles(&[("A", 1.0), ("B", 2.0)])}));
    let to = import(&mut s, "To", json!({"charStyles": styles(&[("C", 3.0)])}));
    let file = |id: &str| dir.join(format!("{id}.vclibrary"));
    let shared = std::fs::read(file(&to)).unwrap();
    std::fs::remove_file(file(&to)).unwrap();
    std::os::unix::fs::symlink(file(&from), file(&to)).unwrap();
    let before = std::fs::read(file(&from)).unwrap();
    let item = |name: &str| json!([{"kind": "charStyle", "item": name}]);
    for (from, name, to) in [(&from, "A", &to), (&to, "C", &from)] {
        for command in ["library.copyItems", "library.moveItems"] {
            let e = s.execute(command, &json!({"library": from, "items": item(name), "to": to})).unwrap_err().to_string();
            assert!(e.contains("are kept in one file"), "{command} {from}: {e}");
        }
    }
    assert_eq!(names_in(&mut s, &from, "charStyles"), ["A", "B"]);
    assert_eq!(names_in(&mut s, &to, "charStyles"), ["C"]);
    assert_eq!(std::fs::read(file(&from)).unwrap(), before);
    // A link to a file of its own is another library.
    let own = vectorcraft_testkit::TempDir::new("library-own-file");
    std::fs::remove_file(file(&to)).unwrap();
    std::os::unix::fs::symlink(own.join("Shared.vclibrary"), file(&to)).unwrap();
    std::fs::write(own.join("Shared.vclibrary"), &shared).unwrap();
    run(&mut s, "library.moveItems", json!({"library": from, "items": item("A"), "to": to}));
    assert_eq!(names_in(&mut s, &to, "charStyles"), ["C", "A"]);
}

/// `library.moveItem` and `library.removeItem` take several items: they go into a group, or next
/// to an item one after another, or out of the library, all or none.
#[test]
fn several_items_are_placed_or_deleted_at_once() {
    let mut s = session();
    let lib = import(
        &mut s,
        "Lib",
        json!({"charStyles": styles(&[("A", 1.0), ("B", 2.0), ("C", 3.0), ("D", 4.0)]), "paraStyles": styles(&[("P", 1.0)]), "groups": [{"name": "G", "items": []}]}),
    );
    let c = |name: &str| json!({"kind": "charStyle", "item": name});
    let p = json!({"kind": "paraStyle", "item": "P"});
    let r = run(&mut s, "library.moveItem", json!({"items": [c("B"), p], "group": "g"}));
    assert_eq!(r, json!({"library": lib, "items": [c("B"), p], "group": "G"}));
    assert_eq!(groups(&mut s), [("G".into(), refs(&[("charStyle", "B"), ("paraStyle", "P")]))]);
    // In the order given, before an item and after one.
    run(&mut s, "library.moveItem", json!({"items": [c("D"), c("C")], "before": "A"}));
    assert_eq!(style_order_of(&mut s), ["D", "C", "A", "B"]);
    run(&mut s, "library.moveItem", json!({"items": [c("C"), c("A")], "after": "B", "group": "G"}));
    assert_eq!(style_order_of(&mut s), ["D", "B", "C", "A"]);
    let grouped = [("G".to_string(), refs(&[("charStyle", "B"), ("charStyle", "C"), ("charStyle", "A"), ("paraStyle", "P")]))];
    assert_eq!(groups(&mut s), grouped);
    for (command, params) in [
        ("library.moveItem", json!({"items": [c("A"), p], "before": "D"})),
        ("library.moveItem", json!({"items": [c("A"), c("Nope")]})),
        ("library.moveItem", json!({"items": []})),
        ("library.moveItem", json!({"items": [c("A"), p], "group": false})),
        ("library.moveItem", json!({"items": [c("A")], "before": 1})),
        // Left out, `group` takes `A` out of its group, and `before` leaves it where it is.
        ("library.moveItem", json!({"items": [c("A")], "group": 5})),
        ("library.moveItem", json!({"items": [c("A")], "group": "G", "before": 5})),
        ("library.moveItem", json!({"items": [c("A")], "group": "G", "after": ["D"]})),
        ("library.moveItem", json!({"items": [c("A")], "kind": "charStyle", "item": "A"})),
        ("library.removeItem", json!({"items": [c("A"), c("Nope")]})),
        ("library.removeItem", json!({"items": []})),
        ("library.removeItem", json!({"items": [c("A")], "kind": "charStyle", "item": "D"})),
    ] {
        assert!(s.execute(command, &params).is_err(), "{command} {params}");
        assert_eq!(style_order_of(&mut s), ["D", "B", "C", "A"], "{command} {params}");
        assert_eq!(groups(&mut s), grouped, "{command} {params}");
    }
    run(&mut s, "library.removeItem", json!({"items": [c("B"), p, c("D")]}));
    assert_eq!(style_order_of(&mut s), ["C", "A"]);
    assert_eq!(groups(&mut s), [("G".into(), refs(&[("charStyle", "C"), ("charStyle", "A")]))]);
}

/// Dropping art or a colour among the Libraries panel's items: the new item goes just before or
/// after one of its kind and into a group, or into a group alone, and a bad place adds nothing.
#[test]
fn a_new_item_is_added_where_it_is_dropped() {
    let mut s = session();
    run(&mut s, "library.create", json!({"name": "Brand"}));
    for (name, color) in [("Red", "#ff0000"), ("Green", "#00ff00")] {
        run(&mut s, "library.add", json!({"kind": "fillColor", "color": color, "name": name}));
    }
    run(&mut s, "library.createGroup", json!({"name": "Cool", "items": [{"kind": "fillColor", "item": "Green"}]}));
    // Before an ungrouped item: ungrouped too.
    let r = run(&mut s, "library.add", json!({"kind": "fillColor", "color": "#ffff00", "name": "Yellow", "before": "Red"}));
    assert!(r["group"].is_null());
    assert_eq!(order(&mut s, "colors", "name"), ["Yellow", "Red", "Green"]);
    // After an item in a group, into that group next to it.
    let r = run(&mut s, "library.add", json!({"kind": "fillColor", "color": "#0000ff", "name": "Blue", "group": "cool", "after": "Green"}));
    assert_eq!(r["group"], "Cool");
    assert_eq!(order(&mut s, "colors", "name"), ["Yellow", "Red", "Green", "Blue"]);
    assert_eq!(groups(&mut s), [("Cool".into(), refs(&[("color", "Green"), ("color", "Blue")]))]);
    // Into a group alone: last in it, and last of its kind.
    let shape = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20}))["id"].clone();
    let g = run(&mut s, "library.add", json!({"kind": "graphic", "ids": [shape], "group": "Cool"}));
    assert_eq!(g["group"], "Cool");
    let g = g["id"].as_str().unwrap().to_string();
    assert_eq!(groups(&mut s)[0].1, refs(&[("color", "Green"), ("color", "Blue"), ("graphic", &g)]));
    // One the library has stays where it is.
    let r = run(&mut s, "library.add", json!({"kind": "fillColor", "color": "#ff0000", "before": "Yellow"}));
    assert_eq!((r["name"].as_str(), r["existing"].as_bool()), (Some("Red"), Some(true)));
    assert_eq!(order(&mut s, "colors", "name"), ["Yellow", "Red", "Green", "Blue"]);
    // Bad places add nothing.
    let other = run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 20, "height": 10}))["id"].clone();
    for bad in [
        json!({"kind": "fillColor", "color": "#808080", "group": "Nope"}),
        json!({"kind": "fillColor", "color": "#808080", "before": "Nope"}),
        json!({"kind": "fillColor", "color": "#808080", "before": "Red", "after": "Blue"}),
        json!({"kind": "graphic", "ids": [other], "before": "Red"}),
    ] {
        assert!(s.execute("library.add", &bad).is_err(), "{bad}");
    }
    assert_eq!(order(&mut s, "colors", "name"), ["Yellow", "Red", "Green", "Blue"]);
    assert_eq!(order(&mut s, "graphics", "id"), [g]);
}

/// With no library yet, an add that can't be placed makes no "My Library", in the session or in
/// the library folder; one that can makes it.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_add_that_cannot_be_placed_makes_no_library() {
    let dir = vectorcraft_testkit::TempDir::new("library-add-unplaced");
    let folder = dir.to_string_lossy().to_string();
    let mut s = session();
    s.libraries.set_dir(Some(folder.clone()));
    for bad in [json!({"kind": "fillColor", "color": "#808080", "group": "Nope"}), json!({"kind": "fillColor", "color": "#808080", "after": "Nope"})]
    {
        assert!(s.execute("library.add", &bad).is_err(), "{bad}");
        assert_eq!(run(&mut s, "library.list", json!({}))["libraries"], json!([]), "{bad}");
    }
    let mut t = session();
    t.libraries.set_dir(Some(folder.clone()));
    assert_eq!(run(&mut t, "library.list", json!({}))["libraries"], json!([]), "no file was written");
    let r = run(&mut s, "library.add", json!({"kind": "fillColor", "color": "#808080"}));
    let list = run(&mut s, "library.list", json!({}));
    assert_eq!((list["current"].clone(), list["libraries"][0]["name"].clone()), (r["library"].clone(), json!("My Library")));
    let mut u = session();
    u.libraries.set_dir(Some(folder));
    assert_eq!(run(&mut u, "library.list", json!({}))["libraries"].as_array().map(Vec::len), Some(1));
}

/// A library goes out to a file with its art and groups and comes back as a new library, numbered
/// when its name is taken; the graphic it brings places in a document (#926).
#[test]
fn a_library_is_exported_and_imported() {
    let (mut s, g, c, _) = brand();
    run(&mut s, "library.createGroup", json!({"name": "Logos", "items": [{"kind": "graphic", "item": g}, {"kind": "fillColor", "item": c}]}));
    let out = run(&mut s, "library.export", json!({}));
    assert_eq!(out["name"], "Brand");
    let data = out["data"].as_str().unwrap().to_string();
    let r = run(&mut s, "library.import", json!({"data": data}));
    let counts = ["graphics", "colors", "charStyles", "paraStyles", "groups"].map(|k| r[k].as_u64().unwrap());
    assert_eq!((r["name"].as_str(), counts), (Some("Brand (2)"), [1, 1, 1, 0, 1]));
    let id = r["id"].as_str().unwrap().to_string();
    assert_eq!(run(&mut s, "library.list", json!({}))["current"], id, "the imported library is the current one");
    let a = run(&mut s, "library.get", json!({"library": "Brand"}));
    let b = run(&mut s, "library.get", json!({"library": id}));
    for k in ["graphics", "colors", "charStyles", "paraStyles", "groups"] {
        assert_eq!(a[k], b[k], "{k}");
    }
    // Again: the next number; given a name, that name.
    let b64 = vectorcraft_format::base64_encode(data.as_bytes());
    assert_eq!(run(&mut s, "library.import", json!({"dataBase64": b64}))["name"], "Brand (3)");
    assert_eq!(run(&mut s, "library.import", json!({"data": data, "name": "Client"}))["name"], "Client");
    // Its graphic places in another document.
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let placed = run(&mut s, "library.use", json!({"library": id, "kind": "graphic", "item": "Logo", "center": [50, 50]}));
    assert_eq!(placed["ids"].as_array().unwrap().len(), 1);
    // Not a library file.
    let swatches = json!({"format": "vcswatches", "name": "S"}).to_string();
    for bad in [json!({"data": "{not json"}), json!({"data": "[1, 2]"}), json!({"data": swatches}), json!({"dataBase64": "%%"}), json!({})] {
        assert!(s.execute("library.import", &bad).is_err(), "{bad}");
    }
}

/// A file written before groups loads; one with repeated names, groups naming items that aren't
/// there or kinds this version doesn't know, and a thumbnail claiming a huge image is made safe.
#[test]
fn imported_libraries_are_made_consistent() {
    let mut s = session();
    let old = json!({"name": "Old", "colors": [{"name": "Red", "color": {"model": "rgb", "r": 1, "g": 0, "b": 0}}]});
    let r = run(&mut s, "library.import", json!({"data": old.to_string()}));
    assert_eq!((r["colors"].as_u64(), r["groups"].as_u64()), (Some(1), Some(0)));
    // A PNG header claiming 100000 × 100000 pixels.
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    png.extend(100_000u32.to_be_bytes());
    png.extend(100_000u32.to_be_bytes());
    png.extend([8, 6, 0, 0, 0]);
    let messy = json!({
        "name": "  ",
        "colors": [{"name": "Red", "color": {"model": "rgb", "r": 1, "g": 0, "b": 0}}, {"name": "Red", "color": {"model": "rgb", "r": 0, "g": 1, "b": 0}}, {"name": "", "color": {"model": "rgb", "r": 0, "g": 0, "b": 1}}],
        "graphics": [
            {"id": "g", "name": "A", "width": 1, "height": 1, "data": "", "thumbnail": vectorcraft_format::base64_encode(&png)},
            {"id": "g", "name": "B", "width": -5, "height": 1, "data": ""}
        ],
        "groups": [
            {"name": "One", "items": [{"kind": "color", "item": "Red 2"}, {"kind": "graphic", "item": "nope"}, {"kind": "brush", "item": "Red"}]},
            {"name": "one", "items": [{"kind": "color", "item": "Red 2"}, {"kind": "graphic", "item": "g-2"}]}
        ]
    });
    let r = run(&mut s, "library.import", json!({"data": messy.to_string()}));
    assert_eq!(r["name"], "Library", "a blank name");
    let got = run(&mut s, "library.get", json!({}));
    let names: Vec<&str> = got["colors"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Red", "Red 2", "Color"]);
    let graphics = got["graphics"].as_array().unwrap();
    assert_eq!((graphics[0]["id"].as_str(), graphics[1]["id"].as_str()), (Some("g"), Some("g-2")));
    assert_eq!((graphics[0]["thumbnail"].as_str(), graphics[1]["width"].as_f64()), (Some(""), Some(0.0)));
    assert_eq!(
        got["groups"],
        json!([{"name": "One", "items": [{"kind": "color", "item": "Red 2"}]}, {"name": "one 2", "items": [{"kind": "graphic", "item": "g-2"}]}])
    );
}

/// A library of one name repeated as often as it may hold numbers the copies in one pass.
#[test]
fn a_library_of_one_repeated_name_imports_numbered() {
    let mut s = session();
    let red = json!({"name": "Red", "color": {"model": "rgb", "r": 1, "g": 0, "b": 0}});
    let lib = json!({"name": "Many", "colors": vec![red; 10_000]});
    run(&mut s, "library.import", json!({"data": lib.to_string()}));
    let got = run(&mut s, "library.get", json!({}));
    let colors = got["colors"].as_array().unwrap();
    assert_eq!((colors.len(), colors[1]["name"].as_str(), colors[9_999]["name"].as_str()), (10_000, Some("Red 2"), Some("Red 10000")));
}

/// A repeated name of an imported file is cut to make room for its number: colors, graphics and
/// their ids, groups and the library itself keep names of at most 256 characters, which stay as they are, each
/// item in its group, when the library is exported and imported again.
#[test]
fn imported_long_names_are_cut_with_their_numbers() {
    let mut s = session();
    let long = "n".repeat(300);
    let numbered = |sep: &str, n: usize| {
        let suffix = format!("{sep}{n}");
        format!("{}{suffix}", "n".repeat(256 - suffix.len()))
    };
    let color = |i: usize| json!({"name": long, "color": {"model": "rgb", "r": 1, "g": 0, "b": i as f64 / 16.0}});
    let graphic = json!({"id": long, "name": long, "width": 1, "height": 1, "data": ""});
    let lib = json!({
        "name": long,
        "colors": (0..11).map(color).collect::<Vec<_>>(),
        "graphics": [graphic, graphic],
        "groups": [
            {"name": long, "items": [{"kind": "color", "item": numbered(" ", 2)}]},
            {"name": long.to_uppercase(), "items": [{"kind": "graphic", "item": numbered("-", 2)}]}
        ]
    });
    run(&mut s, "library.import", json!({"data": lib.to_string()}));
    let got = run(&mut s, "library.get", json!({}));
    let names = |list: &str, key: &str| got[list].as_array().unwrap().iter().map(|i| i[key].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let mut colors = vec!["n".repeat(256)];
    colors.extend((2..=11).map(|n| numbered(" ", n)));
    assert_eq!(names("colors", "name"), colors);
    assert_eq!(names("graphics", "name"), colors[..2]);
    assert_eq!(names("graphics", "id"), ["n".repeat(256), numbered("-", 2)]);
    assert_eq!(names("groups", "name"), ["n".repeat(256), format!("{} 2", "N".repeat(254))]);
    // A color the library has is reported by the name it is kept under.
    let r = run(&mut s, "library.add", json!({"kind": "fillColor", "color": got["colors"][1]["color"]}));
    assert_eq!((&r["name"], &r["existing"]), (&json!(colors[1]), &json!(true)));

    let data = run(&mut s, "library.export", json!({}))["data"].clone();
    let again = run(&mut s, "library.import", json!({"data": data}));
    assert_eq!(again["name"], format!("{} (2)", "n".repeat(252)));
    let after = run(&mut s, "library.get", json!({}));
    for list in ["colors", "graphics", "groups"] {
        assert_eq!(after[list], got[list], "{list}");
    }
    assert_eq!(after["groups"][0]["items"], json!([{"kind": "color", "item": colors[1]}]));
}

/// A file written when numbers went after the 256 characters: each group keeps the item it names,
/// whatever name the item gets, in any order of the items.
#[test]
fn groups_of_a_file_with_longer_names_keep_their_items() {
    let mut s = session();
    let long = "n".repeat(256);
    let color = |name: String, b: f64| json!({"name": name, "color": {"model": "rgb", "r": 1, "g": 0, "b": b}});
    let graphic = |id: String, name: &str| json!({"id": id, "name": name, "width": 1, "height": 1, "data": ""});
    let lib = json!({
        "name": "Old",
        "colors": [color(format!("{long} 2"), 0.25), color(long.clone(), 0.5)],
        "graphics": [graphic(long.clone(), "A"), graphic(format!("{long}-2"), "B")],
        "groups": [
            {"name": "One", "items": [{"kind": "color", "item": format!("{long} 2")}]},
            {"name": "Two", "items": [{"kind": "color", "item": long}, {"kind": "graphic", "item": format!("{long}-2")}]}
        ]
    });
    run(&mut s, "library.import", json!({"data": lib.to_string()}));
    let got = run(&mut s, "library.get", json!({}));
    let (second, id) = (format!("{} 2", &long[..254]), format!("{}-2", &long[..254]));
    let colors: Vec<(&str, f64)> =
        got["colors"].as_array().unwrap().iter().map(|c| (c["name"].as_str().unwrap(), c["color"]["b"].as_f64().unwrap())).collect();
    assert_eq!(colors, [(long.as_str(), 0.25), (second.as_str(), 0.5)]);
    assert_eq!(got["graphics"][1]["id"], id);
    let kept = [("One".into(), refs(&[("color", &long)])), ("Two".into(), refs(&[("color", &second), ("graphic", &id)]))];
    assert_eq!(groups(&mut s), kept);
}

/// Long names that differ only where the number goes still get names of their own.
#[test]
fn imported_long_names_alike_up_to_their_numbers_stay_apart() {
    let mut s = session();
    let color = |end: &str| json!({"name": format!("{}{end}", "n".repeat(254)), "color": {"model": "rgb", "r": 1, "g": 0, "b": 0}});
    let lib = json!({"name": "Ends", "colors": [color("ab"), color("ab"), color("cd"), color("cd")]});
    run(&mut s, "library.import", json!({"data": lib.to_string()}));
    let got = run(&mut s, "library.get", json!({}));
    let ends: Vec<&str> = got["colors"].as_array().unwrap().iter().map(|c| &c["name"].as_str().unwrap()[254..]).collect();
    assert_eq!(ends, ["ab", " 2", "cd", " 3"]);
}

/// The names are cut by characters, and white space before the cut stays.
#[test]
fn imported_long_names_are_cut_at_whole_characters() {
    let mut s = session();
    let color = |name: &str| json!({"name": name, "color": {"model": "rgb", "r": 1, "g": 0, "b": 0}});
    let (wide, spaced) = ("漢é".repeat(150), format!("{} {}", "n".repeat(253), "m".repeat(40)));
    let lib = json!({"name": "Cut", "colors": [color(&wide), color(&wide), color(&spaced), color(&spaced)]});
    run(&mut s, "library.import", json!({"data": lib.to_string()}));
    let got = run(&mut s, "library.get", json!({}));
    let names: Vec<&str> = got["colors"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    let n = "n".repeat(253);
    assert_eq!(names, ["漢é".repeat(128), format!("{} 2", "漢é".repeat(127)), format!("{n} mm"), format!("{n}  2")]);
    assert!(names.iter().all(|name| name.chars().count() == 256));
}

/// The full-strength color of the ink `Kiss-cut` that the color theme tests use.
const KISS_CUT: vectorcraft_color::Color = vectorcraft_color::Color::Cmyk { c: 0.0, m: 1.0, y: 0.0, k: 0.0 };

/// A session with library `Inks` holding the color theme `Job` of a document's color group: the spot
/// swatch `Kiss-cut`, the global RGB swatch `Sky` and `Kiss-cut 40%`, a tint of the spot swatch.
fn job_theme() -> Session {
    let mut s = session();
    run(&mut s, "library.create", json!({"name": "Inks"}));
    run(&mut s, "swatch.new", json!({"name": "Kiss-cut", "color": KISS_CUT, "spot": true}));
    run(&mut s, "swatch.new", json!({"name": "Sky", "color": "#3366cc", "global": true}));
    let group = json!({"name": "Job", "swatches": ["Kiss-cut", "Sky"], "colors": [{"swatch": "Kiss-cut", "tint": 40}]});
    assert_eq!(run(&mut s, "swatch.newGroup", group)["swatches"], json!(["Kiss-cut", "Sky", "Kiss-cut 40%"]));
    let r = run(&mut s, "library.add", json!({"kind": "colorTheme", "colorGroup": "Job"}));
    assert_eq!((&r["name"], &r["existing"], &r["kind"]), (&json!("Job"), &json!(false), &json!("colorTheme")));
    s
}

/// Color group `name` of the document.
fn color_group(s: &Session, name: &str) -> vectorcraft_color::SwatchGroup {
    let groups = &s.doc().unwrap().doc.swatch_groups;
    groups.iter().find(|g| g.name == name).unwrap_or_else(|| panic!("no color group {name}: {groups:?}")).clone()
}

/// The names of the document's spot swatches.
fn spot_swatches(s: &Session) -> Vec<String> {
    s.doc().unwrap().doc.swatches_iter().filter(|w| w.spot).map(|w| w.name.clone()).collect()
}

/// A color group goes into a library as a color theme with its colors in order, each in its own
/// model and a spot color with its ink and tint, and comes out in another document as a color group,
/// in one undo step. Where the document has the ink, the group links to it and no second plate is
/// made.
#[test]
fn a_color_group_is_kept_as_a_color_theme_and_added_to_another_document() {
    let mut s = job_theme();
    assert_eq!(run(&mut s, "library.add", json!({"kind": "colorTheme", "colorGroup": "Job", "name": "Again"}))["existing"], true, "the same colors");
    let got = run(&mut s, "library.get", json!({}));
    assert_eq!(got["colorThemes"].as_array().map(Vec::len), Some(1));
    let theme = got["colorThemes"][0].clone();
    assert_eq!(theme["name"], "Job");
    let colors = theme["colors"].as_array().unwrap();
    let read: Vec<(&str, Option<&str>)> = colors.iter().map(|c| (c["name"].as_str().unwrap(), c["spot"].as_str())).collect();
    assert_eq!(read, [("Kiss-cut", Some("Kiss-cut")), ("Sky", None), ("Kiss-cut 40%", Some("Kiss-cut"))]);
    assert_eq!((&colors[0]["color"], &colors[2]["color"]), (&json!(KISS_CUT), &json!(KISS_CUT)), "the ink at full strength");
    assert!((colors[2]["tint"].as_f64().unwrap() - 0.4).abs() < 1e-4, "{}", colors[2]);

    // A CMYK document that has none of the colors.
    run(&mut s, "file.new", json!({"width": 100, "height": 100, "colorMode": "cmyk"}));
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let (before, steps) = (s.doc().unwrap().doc.clone(), undo(&s));
    let r = run(&mut s, "library.addToSwatches", json!({"library": "Inks", "item": "Job"}));
    assert_eq!(r, json!({"group": "Job", "swatches": ["Kiss-cut", "Sky", "Kiss-cut 40%"], "inks": []}));
    assert_eq!(undo(&s), steps + 1, "one undo step");
    let g = color_group(&s, "Job");
    assert_eq!(g.swatches.len(), 3);
    assert_eq!((g.swatches[0].spot, g.swatches[0].global, g.swatches[0].paint.color()), (true, true, Some(KISS_CUT)));
    let sky = vectorcraft_color::Color::from_hex("#3366cc").unwrap();
    let w = &g.swatches[1];
    assert_eq!((w.spot, w.global, w.paint.color()), (false, false, Some(sky)), "an RGB color stays RGB, as a process swatch");
    let (base, tint) = g.swatches[2].tint_of().unwrap();
    assert!(base == "Kiss-cut" && (tint - 0.4).abs() < 1e-4, "{base} {tint}");
    assert_eq!(spot_swatches(&s), ["Kiss-cut"]);

    // Again: a new group whose colors link to the ink the document has.
    let r = run(&mut s, "library.addToSwatches", json!({"item": "Job"}));
    assert_eq!(r, json!({"group": "Job 2", "swatches": ["Kiss-cut 100%", "Sky 2", "Kiss-cut 40% 2"], "inks": []}));
    let g = color_group(&s, "Job 2");
    assert_eq!(g.swatches[0].tint_of().map(|(base, tint)| (base.to_string(), tint)), Some(("Kiss-cut".to_string(), 1.0)));
    assert_eq!(spot_swatches(&s), ["Kiss-cut"], "no second plate");
    let r = run(&mut s, "library.add", json!({"kind": "colorTheme", "colorGroup": "Job 2"}));
    assert_eq!((&r["name"], &r["existing"]), (&json!("Job"), &json!(true)), "the same colors under other swatch names");
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    let after = &s.doc().unwrap().doc;
    assert_eq!((&after.swatches, &after.swatch_groups), (&before.swatches, &before.swatch_groups));
}

/// A theme that holds only a tint of an ink adds the ink's spot swatch ungrouped. An ink whose name
/// the document gives another color comes in numbered, its tint named after the number, and is found
/// again under that number.
#[test]
fn a_color_theme_of_tints_brings_its_ink() {
    let mut s = session();
    let tint = json!({"name": "Kiss-cut 40%", "color": KISS_CUT, "spot": "Kiss-cut", "tint": 0.4});
    let data = json!({"name": "Tints", "colorThemes": [{"name": "Kiss-cut", "colors": [tint]}]});
    run(&mut s, "library.import", json!({"data": data.to_string()}));
    // The ink keeps its name, and the group with the same name is numbered.
    let r = run(&mut s, "library.addToSwatches", json!({"item": "Kiss-cut"}));
    assert_eq!(r, json!({"group": "Kiss-cut 2", "swatches": ["Kiss-cut 40%"], "inks": ["Kiss-cut"]}));
    let doc = &s.doc().unwrap().doc;
    assert!(doc.swatches.iter().any(|w| w.name == "Kiss-cut" && w.spot && w.paint.color() == Some(KISS_CUT)), "ungrouped");
    // A document whose Kiss-cut is another color.
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Kiss-cut", "color": "#00ff00", "spot": true}));
    for (group, swatch, inks) in [("Kiss-cut 3", "Kiss-cut 2 40%", json!(["Kiss-cut 2"])), ("Kiss-cut 4", "Kiss-cut 2 40% 2", json!([]))] {
        let r = run(&mut s, "library.addToSwatches", json!({"item": "Kiss-cut"}));
        assert_eq!(r, json!({"group": group, "swatches": [swatch], "inks": inks}));
        assert_eq!(color_group(&s, group).swatches[0].tint_of().map(|(base, _)| base.to_string()), Some("Kiss-cut 2".to_string()));
    }
    assert_eq!(spot_swatches(&s), ["Kiss-cut", "Kiss-cut 2"]);
}

/// Inks with other names stay other inks, though one is named like a numbered copy of the other and
/// has its color. A full-strength color with a name of its own keeps it, next to the swatch of its
/// ink.
#[test]
fn a_color_theme_keeps_its_inks_apart() {
    let mut s = session();
    let ink = |name: &str, spot: &str, tint: f32| json!({"name": name, "color": KISS_CUT, "spot": spot, "tint": tint});
    let other = json!({"name": "B", "color": {"model": "gray", "k": 0.5}, "spot": "Varnish", "tint": 0.4});
    let data = json!({"name": "Coats", "colorThemes": [
        {"name": "Full", "colors": [ink("Varnish", "Varnish", 1.0)]},
        {"name": "Tints", "colors": [ink("A", "Varnish 2", 0.4), ink("B", "Varnish", 0.4)]},
        {"name": "Swap", "colors": [ink("B", "Varnish", 0.4), ink("A", "Varnish 2", 0.4)]},
        {"name": "Twice", "colors": [ink("A", "Varnish", 0.4), other, ink("C", "Varnish 2", 0.4)]},
        {"name": "Coated", "colors": [ink("Varnish", "Varnish", 1.0), other]},
        {"name": "Lines", "colors": [ink("Cut line", "Varnish", 1.0), ink("Varnish", "Varnish", 1.0)]}
    ]});
    run(&mut s, "library.import", json!({"data": data.to_string()}));
    let base = |s: &Session, group: &str, i: usize| color_group(s, group).swatches[i].tint_of().map(|(base, _)| base.to_string());
    // A document with Varnish 2 only.
    run(&mut s, "swatch.new", json!({"name": "Varnish 2", "color": KISS_CUT, "spot": true}));
    let r = run(&mut s, "library.addToSwatches", json!({"item": "Full"}));
    assert_eq!(r, json!({"group": "Full", "swatches": ["Varnish"], "inks": []}));
    assert_eq!(spot_swatches(&s), ["Varnish 2", "Varnish"]);
    // A document with neither.
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let r = run(&mut s, "library.addToSwatches", json!({"item": "Tints"}));
    assert_eq!(r, json!({"group": "Tints", "swatches": ["A", "B"], "inks": ["Varnish 2", "Varnish"]}));
    assert_eq!((base(&s, "Tints", 0).as_deref(), base(&s, "Tints", 1).as_deref()), (Some("Varnish 2"), Some("Varnish")));
    // A document whose Varnish is another color: the numbered ink does not take the other's name.
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "swatch.new", json!({"name": "Varnish", "color": "#00ff00", "spot": true}));
    let r = run(&mut s, "library.addToSwatches", json!({"item": "Swap"}));
    assert_eq!(r, json!({"group": "Swap", "swatches": ["B", "A"], "inks": ["Varnish 2", "Varnish 3"]}));
    assert_eq!((base(&s, "Swap", 0).as_deref(), base(&s, "Swap", 1).as_deref()), (Some("Varnish 3"), Some("Varnish 2")));
    // A theme with one ink name in two colors: the second is numbered past the theme's own Varnish 2.
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let r = run(&mut s, "library.addToSwatches", json!({"item": "Twice"}));
    assert_eq!(r, json!({"group": "Twice", "swatches": ["A", "B", "C"], "inks": ["Varnish", "Varnish 2", "Varnish 3"]}));
    assert_eq!((base(&s, "Twice", 1).as_deref(), base(&s, "Twice", 2).as_deref()), (Some("Varnish 3"), Some("Varnish 2")));
    // Its numbered ink is found again when the group with the other one is gone.
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let r = run(&mut s, "library.addToSwatches", json!({"item": "Coated"}));
    assert_eq!(r, json!({"group": "Coated", "swatches": ["Varnish", "B"], "inks": ["Varnish 2"]}));
    run(&mut s, "swatch.delete", json!({"name": "Coated"}));
    assert_eq!(spot_swatches(&s), ["Varnish 2"]);
    let r = run(&mut s, "library.addToSwatches", json!({"item": "Coated"}));
    assert_eq!(r, json!({"group": "Coated", "swatches": ["Varnish", "B"], "inks": []}));
    assert_eq!(base(&s, "Coated", 1).as_deref(), Some("Varnish 2"));
    // The ink's swatch is the color named after it.
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let r = run(&mut s, "library.addToSwatches", json!({"item": "Lines"}));
    assert_eq!(r, json!({"group": "Lines", "swatches": ["Cut line", "Varnish"], "inks": []}));
    assert_eq!((base(&s, "Lines", 0).as_deref(), base(&s, "Lines", 1)), (Some("Varnish"), None));
    assert_eq!(spot_swatches(&s), ["Varnish"]);
}

/// A tint of Registration stays one: it prints on every plate of the document it is added to.
#[test]
fn a_color_theme_keeps_a_tint_of_registration() {
    let mut s = session();
    run(&mut s, "swatch.newGroup", json!({"name": "Marks", "colors": [{"swatch": "[Registration]", "tint": 50}]}));
    run(&mut s, "library.add", json!({"kind": "colorTheme", "colorGroup": "Marks"}));
    let got = run(&mut s, "library.get", json!({}));
    assert_eq!(got["colorThemes"][0]["colors"][0]["spot"], "[Registration]");
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let r = run(&mut s, "library.addToSwatches", json!({"item": "Marks"}));
    assert_eq!(r, json!({"group": "Marks", "swatches": ["[Registration] 50%"], "inks": []}));
    assert_eq!(color_group(&s, "Marks").swatches[0].tint_of(), Some(("[Registration]", 0.5)));
    assert!(spot_swatches(&s).is_empty());
}

/// A group with no color, with more than five or with a gradient, and a group that is not there, are
/// refused, and no library is made for them. Using a theme names the command that adds it.
#[test]
fn a_color_theme_holds_one_to_five_solid_colors() {
    let mut s = session();
    let solid = |i: usize| vectorcraft_color::Swatch {
        name: format!("Tone {i}"),
        paint: vectorcraft_color::Paint::solid(vectorcraft_color::Color::gray(i as f32 / 10.0)),
        global: false,
        spot: false,
    };
    let gradient = vectorcraft_color::Swatch {
        name: "Fade".into(),
        paint: vectorcraft_color::Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default()))),
        global: false,
        spot: false,
    };
    let group = |name: &str, swatches| vectorcraft_color::SwatchGroup { name: name.into(), swatches };
    s.edit("Groups", |d, _| {
        d.swatch_groups.extend([group("Empty", vec![]), group("Faded", vec![gradient])]);
        d.swatch_groups.extend([group("Five", (0..5).map(solid).collect()), group("Six", (5..11).map(solid).collect())]);
        Ok(())
    })
    .unwrap();
    let refused = |s: &mut Session, p: Value| {
        let e = s.execute("library.add", &p).err().unwrap_or_else(|| panic!("{p} was added")).to_string();
        assert!(s.libraries.all().is_empty(), "{p}: no library is made");
        e
    };
    for (name, count) in [("Empty", "has 0"), ("Six", "has 6")] {
        let e = refused(&mut s, json!({"kind": "colorTheme", "colorGroup": name}));
        assert!(e.contains("1 to 5 colors") && e.contains(count), "{e}");
    }
    let e = refused(&mut s, json!({"kind": "colorTheme", "colorGroup": "Faded"}));
    assert!(e.contains("`Fade` is not a solid color"), "{e}");
    for bad in [json!({"kind": "colorTheme"}), json!({"kind": "colorTheme", "colorGroup": "Nope"}), json!({"kind": "colorTheme", "colorGroup": 3})] {
        refused(&mut s, bad);
    }
    run(&mut s, "library.add", json!({"kind": "colorTheme", "colorGroup": "Five"}));
    let e = s.execute("library.use", &json!({"kind": "colorTheme", "item": "Five"})).unwrap_err().to_string();
    assert!(e.contains("library.addToSwatches"), "{e}");
    // Bad calls of Add to Swatches change nothing.
    let steps = s.doc().unwrap().history.undo.len();
    let color = json!({"name": "Tone", "color": KISS_CUT});
    for bad in [
        json!({}),
        json!({"item": "Nope"}),
        json!({"library": "Nope", "item": "Five"}),
        json!({"recorded": "damaged"}),
        json!({"recorded": {"name": "None", "colors": []}}),
        json!({"recorded": {"name": "Many", "colors": vec![color; 6]}}),
    ] {
        assert!(s.execute("library.addToSwatches", &bad).is_err(), "{bad}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{bad}");
    }
}

/// The journal's step holds the theme, so a replay adds the same group without the library.
#[test]
fn adding_a_color_theme_to_the_swatches_replays_without_the_library() {
    let mut s = job_theme();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "library.addToSwatches", json!({"item": "Job"}));
    let step = s.journal_for_action(0).into_iter().rev().find(|(id, _)| id == "library.addToSwatches").map(|(_, p)| p).unwrap();
    let mut t = session();
    run(&mut t, "library.addToSwatches", step);
    assert_eq!(color_group(&t, "Job"), color_group(&s, "Job"));
}

/// Color themes are renamed, grouped, moved, exported and removed as the library's other items are.
#[test]
fn color_themes_are_organized_like_other_items() {
    let mut s = job_theme();
    run(&mut s, "library.add", json!({"kind": "colorTheme", "colorGroup": "Brights"}));
    let names = |s: &mut Session| {
        let got = run(s, "library.get", json!({}));
        got["colorThemes"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    run(&mut s, "library.createGroup", json!({"name": "Set", "items": [{"kind": "colorTheme", "item": "Job"}]}));
    run(&mut s, "library.renameItem", json!({"kind": "colorTheme", "item": "Job", "name": "Order"}));
    assert!(s.execute("library.renameItem", &json!({"kind": "colorTheme", "item": "Order", "name": "Brights"})).is_err(), "taken");
    assert_eq!(groups(&mut s), [("Set".into(), refs(&[("colorTheme", "Order")]))], "the group keeps the renamed theme");
    run(&mut s, "library.moveItem", json!({"kind": "colorTheme", "item": "Brights", "group": "Set", "before": "Order"}));
    assert_eq!(names(&mut s), ["Brights", "Order"]);
    // The file holds them.
    let data = run(&mut s, "library.export", json!({}))["data"].clone();
    let before = run(&mut s, "library.get", json!({}));
    assert_eq!(run(&mut s, "library.import", json!({"data": data}))["colorThemes"], 2);
    let after = run(&mut s, "library.get", json!({}));
    assert_eq!((&after["colorThemes"], &after["groups"]), (&before["colorThemes"], &before["groups"]));
    run(&mut s, "library.removeItem", json!({"kind": "colorTheme", "item": "Order"}));
    assert_eq!(names(&mut s), ["Brights"]);
    assert_eq!(groups(&mut s), [("Set".into(), refs(&[("colorTheme", "Brights")]))]);
}

/// A name longer than a library file keeps is cut when the theme is added, its number included, so
/// the theme is in its group after the file is read again.
#[test]
fn a_long_theme_name_is_cut_when_the_theme_is_added() {
    let mut s = job_theme();
    run(&mut s, "swatch.newGroup", json!({"name": "Pale", "colors": [{"swatch": "Kiss-cut", "tint": 20}]}));
    run(&mut s, "library.createGroup", json!({"name": "Set"}));
    let kept = ["n".repeat(256), format!("{} 2", "n".repeat(254))];
    for (from, name) in ["Brights", "Pale"].into_iter().zip(&kept) {
        let r = run(&mut s, "library.add", json!({"kind": "colorTheme", "colorGroup": from, "name": "n".repeat(300), "group": "Set"}));
        assert_eq!((&r["name"], &r["existing"]), (&json!(name), &json!(false)), "{from}");
    }
    let data = run(&mut s, "library.export", json!({}))["data"].clone();
    run(&mut s, "library.import", json!({"data": data}));
    assert_eq!(groups(&mut s), [("Set".into(), refs(&[("colorTheme", &kept[0]), ("colorTheme", &kept[1])]))]);
}

/// Two themes with one name of 256 characters in an imported file are named apart within 256
/// characters, so each keeps its name and its group when they are moved and the file is read again. A
/// style's number follows its whole name, and its group still holds it then.
#[test]
fn imported_items_with_one_long_name_keep_their_group_when_reordered() {
    let long = "n".repeat(256);
    let color = |g: u8| json!([{"name": "Tone", "color": {"model": "rgb", "r": 0, "g": g, "b": 0}}]);
    let data = json!({
        "name": "Long",
        "colorThemes": [{"name": long, "colors": color(0)}, {"name": long, "colors": color(1)}],
        "charStyles": [{"name": long, "attrs": {"size": 31.0}}, {"name": long, "attrs": {"size": 32.0}}]
    });
    for (kind, list, second) in [("colorTheme", "colorThemes", format!("{} 2", "n".repeat(254))), ("charStyle", "charStyles", format!("{long} 2"))] {
        let mut s = session();
        run(&mut s, "library.import", json!({"data": data.to_string()}));
        let item = run(&mut s, "library.get", json!({}))[list][1].clone();
        assert_eq!(item["name"], second.as_str(), "{kind}");
        run(&mut s, "library.createGroup", json!({"name": "Set", "items": [{"kind": kind, "item": second}]}));
        run(&mut s, "library.moveItem", json!({"kind": kind, "item": second, "group": "Set", "before": long}));
        let file = run(&mut s, "library.export", json!({}))["data"].clone();
        run(&mut s, "library.import", json!({"data": file}));
        let got = run(&mut s, "library.get", json!({}));
        let held = got["groups"][0]["items"][0]["item"].clone();
        let found = got[list].as_array().unwrap().iter().find(|i| i["name"] == held).unwrap_or_else(|| panic!("{kind}: {held}"));
        let content = if kind == "colorTheme" { "colors" } else { "attrs" };
        assert_eq!(found[content], item[content], "{kind}: the group holds the same item");
        if kind == "colorTheme" {
            assert_eq!(found["name"], item["name"], "a theme keeps its name");
        }
    }
}

/// A group of an imported file follows its item when the item's name is numbered because another
/// item's number took it.
#[test]
fn a_group_follows_an_item_that_the_import_numbers() {
    let mut s = session();
    let red = |name: &str, r: f32| json!({"name": name, "color": {"model": "rgb", "r": r, "g": 0, "b": 0}});
    let data = json!({
        "name": "Reds",
        "colors": [red("Red", 1.0), red("Red", 0.5), red("Red 2", 0.0)],
        "groups": [{"name": "Dark", "items": [{"kind": "color", "item": "Red 2"}]}]
    });
    run(&mut s, "library.import", json!({"data": data.to_string()}));
    assert_eq!(order(&mut s, "colors", "name"), ["Red", "Red 2", "Red 2 2"]);
    assert_eq!(groups(&mut s), [("Dark".into(), refs(&[("color", "Red 2 2")]))]);
}

/// Inks whose names differ only after 256 characters stay two inks in a color theme and in a library
/// color, and link to the document's own swatches when it has them.
#[test]
fn long_ink_names_stay_whole_in_a_library() {
    let mut s = session();
    let [gloss, matte] = ["gloss", "matte"].map(|end| format!("{} {end}", "v".repeat(256)));
    for name in [&gloss, &matte] {
        run(&mut s, "swatch.new", json!({"name": name, "color": KISS_CUT, "spot": true}));
    }
    run(&mut s, "swatch.newGroup", json!({"name": "Coats", "swatches": [gloss, matte]}));
    run(&mut s, "library.create", json!({"name": "Inks"}));
    run(&mut s, "library.add", json!({"kind": "colorTheme", "colorGroup": "Coats"}));
    run(&mut s, "library.add", json!({"kind": "fillColor", "color": KISS_CUT, "swatch": matte}));
    let file = run(&mut s, "library.export", json!({}))["data"].clone();
    run(&mut s, "library.import", json!({"data": file}));
    assert_eq!(run(&mut s, "library.get", json!({}))["colors"][0]["spot"], matte.as_str());
    let r = run(&mut s, "library.addToSwatches", json!({"item": "Coats"}));
    assert_eq!(r, json!({"group": "Coats 2", "swatches": [format!("{gloss} 100%"), format!("{matte} 100%")], "inks": []}));
    assert_eq!(spot_swatches(&s), [gloss.clone(), matte.clone()], "no second plate");
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let r = run(&mut s, "library.addToSwatches", json!({"item": "Coats"}));
    assert_eq!(r, json!({"group": "Coats", "swatches": [gloss, matte], "inks": []}));
    assert_eq!(spot_swatches(&s), [gloss, matte]);
}

/// A theme that a full library holds is reported as there already; another one is refused.
#[test]
fn a_full_library_still_finds_the_theme_it_holds() {
    let mut s = job_theme();
    let theme = run(&mut s, "library.get", json!({}))["colorThemes"][0].clone();
    let other = |i: usize| json!({"name": format!("T{i}"), "colors": [{"name": "Red", "color": {"model": "rgb", "r": 1, "g": 0, "b": 0}}]});
    let themes: Vec<Value> = std::iter::once(theme).chain((1..10_000).map(other)).collect();
    run(&mut s, "library.import", json!({"data": json!({"name": "Full", "colorThemes": themes}).to_string()}));
    let r = run(&mut s, "library.add", json!({"kind": "colorTheme", "colorGroup": "Job"}));
    assert_eq!((&r["name"], &r["existing"]), (&json!("Job"), &json!(true)));
    let e = s.execute("library.add", &json!({"kind": "colorTheme", "colorGroup": "Brights"})).unwrap_err().to_string();
    assert!(e.contains("10000 items"), "{e}");
}

/// A file written before color themes loads without any, and a library without themes writes no list
/// of them. Themes with no color, more than five or an infinite component are dropped, repeated names
/// are numbered, and a tint of a process color is full strength.
#[test]
fn imported_color_themes_are_made_consistent() {
    let mut s = session();
    let old = json!({"name": "Old", "colors": [{"name": "Red", "color": {"model": "rgb", "r": 1, "g": 0, "b": 0}}]});
    assert_eq!(run(&mut s, "library.import", json!({"data": old.to_string()}))["colorThemes"], 0);
    let text = run(&mut s, "library.export", json!({}))["data"].as_str().unwrap().to_string();
    assert!(!text.contains("colorThemes"), "{text}");
    let red = json!({"name": "Red", "color": {"model": "rgb", "r": 1, "g": 0, "b": 0}, "tint": 0.5});
    let infinite = json!({"name": "Red", "color": {"model": "rgb", "r": 1e300, "g": 0, "b": 0}});
    let messy = json!({"name": "Messy", "colorThemes": [
        {"name": "None", "colors": []},
        {"name": "Bare"},
        {"name": "Six", "colors": vec![red.clone(); 6]},
        {"name": "Infinite", "colors": [infinite]},
        {"name": "Red", "colors": [red]},
        {"name": "Red", "colors": [red, red]},
        {"name": " ", "colors": [red]}
    ]});
    run(&mut s, "library.import", json!({"data": messy.to_string()}));
    let got = run(&mut s, "library.get", json!({}));
    let read: Vec<(&str, usize)> =
        got["colorThemes"].as_array().unwrap().iter().map(|t| (t["name"].as_str().unwrap(), t["colors"].as_array().unwrap().len())).collect();
    assert_eq!(read, [("Red", 1), ("Red 2", 2), ("Color Theme", 1)]);
    assert_eq!(got["colorThemes"][0]["colors"][0]["tint"], 1.0);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_library_is_exported_to_a_file_and_imported_from_it() {
    let dir = vectorcraft_testkit::TempDir::new("library-export");
    let path = dir.join("Brand.vclibrary").to_string_lossy().to_string();
    let (mut s, g, ..) = brand();
    run(&mut s, "library.createGroup", json!({"name": "Logos", "items": [{"kind": "graphic", "item": g}]}));
    assert_eq!(run(&mut s, "library.export", json!({"library": "Brand", "path": path}))["path"], path.as_str());
    let mut t = session();
    let r = run(&mut t, "library.import", json!({"path": path}));
    assert_eq!((r["name"].as_str(), r["graphics"].as_u64(), r["groups"].as_u64()), (Some("Brand"), Some(1), Some(1)));
    assert!(t.execute("library.import", &json!({"path": dir.join("missing.vclibrary").to_string_lossy()})).is_err());
    // Groups are kept in the library folder's files too.
    let folder = dir.join("folder").to_string_lossy().to_string();
    let mut u = session();
    u.libraries.set_dir(Some(folder.clone()));
    run(&mut u, "library.import", json!({"path": path}));
    let mut v = session();
    v.libraries.set_dir(Some(folder));
    assert_eq!(groups(&mut v), [("Logos".into(), refs(&[("graphic", &g)]))]);
}

/// A library file over 512 MB that the free memory has no room for is refused from its size before it is
/// opened: the file here cannot be opened at all, so only the size check gives this error.
#[cfg(unix)]
#[test]
fn a_library_file_without_the_memory_for_it_is_refused_before_it_is_read() {
    use std::os::unix::fs::PermissionsExt;
    use vectorcraft_doc::source::{SPARE_MEMORY, SourceError, with_free};
    let dir = std::env::temp_dir().join(format!("vc-library-too-big-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("big.vclibrary");
    // Sparse: no data blocks are written.
    std::fs::File::create(&path).unwrap().set_len((512 << 20) + 1).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    // A process that may read any file (root) opens it: nothing to check.
    let opened = std::fs::File::open(&path).is_ok();
    let import = || session().execute("library.import", &json!({"path": path.to_string_lossy()}));
    let r = (!opened).then(|| with_free(Some(SPARE_MEMORY), None, import));
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    let _ = std::fs::remove_dir_all(&dir);
    let Some(r) = r else { return }; // root opened the file: the size check is not what refuses it
    let e = r.err().unwrap_or_else(|| panic!("the file was imported")).to_string();
    assert!(e.contains(&SourceError::Memory.to_string()), "{e}");
}
