//! Use Artboard Size (`artboardSize`): the files of assets, layers and the selection at the size of the artboard their
//! art is on.

use serde_json::{Value, json};
use vectorcraft_engine::cmd::fileio::{SCREEN_OFF_ARTBOARDS, SCREEN_PAST_ARTBOARD};

use super::*;

/// `(name, bytes)` of each returned file.
fn files(r: &Value) -> Vec<(String, Vec<u8>)> {
    let bytes = |f: &Value| vectorcraft_format::base64_decode(f["dataBase64"].as_str().unwrap()).unwrap();
    r["files"].as_array().unwrap().iter().map(|f| (f["name"].as_str().unwrap().to_string(), bytes(f))).collect()
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// A document of two 40×30 pt artboards side by side, 20 pt apart.
fn session() -> Session {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 40, "height": 30, "artboards": 2}));
    s.paint.stroke = vectorcraft_color::Paint::None;
    s
}

/// The left edge of artboard `at`.
fn left(s: &Session, at: usize) -> f64 {
    s.doc().unwrap().doc.artboards[at].rect.x0
}

/// A rectangle from `x`, `y` as an asset named `name` → the asset's id.
fn asset(s: &mut Session, name: &str, [x, y, w, h]: [f64; 4]) -> u64 {
    let id = run(s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].clone();
    run(s, "assets.add", json!({"ids": [id], "name": name}))["assets"][0].as_u64().unwrap()
}

fn picture(png: &[u8]) -> image::RgbaImage {
    let decoded = craft_image_codecs::decode(png).unwrap();
    let (width, height) = decoded.dimensions();
    image::RgbaImage::from_raw(width, height, decoded.to_rgba8()).unwrap()
}

/// Whether pixel `x`, `y` of `picture` shows art.
fn inked(picture: &image::RgbaImage, x: u32, y: u32) -> bool {
    picture.get_pixel(x, y).0[3] > 0
}

fn off_artboards(r: &Value) -> bool {
    r["warnings"].as_array().unwrap().iter().any(|w| w == SCREEN_OFF_ARTBOARDS)
}

#[test]
fn an_asset_file_has_the_size_of_its_artboard_and_the_art_in_place() {
    let mut s = session();
    let x = left(&s, 1);
    let a = asset(&mut s, "Dot", [x + 5.0, 10.0, 20.0, 10.0]);
    let png = |s: &mut Session, p: Value| {
        let mut params = json!({"assets": [a], "formats": [{"format": "png"}]});
        params.as_object_mut().unwrap().extend(p.as_object().unwrap().clone());
        let r = run(s, "document.exportForScreens", params);
        assert!(!off_artboards(&r), "{r}");
        picture(&files(&r)[0].1)
    };
    assert_eq!(png(&mut s, json!({})).dimensions(), (20, 10), "off by default: the size of the art");
    let framed = png(&mut s, json!({"artboardSize": true}));
    assert_eq!(framed.dimensions(), (40, 30));
    assert!(inked(&framed, 15, 15));
    for (x, y) in [(2, 15), (30, 15), (15, 5), (15, 25)] {
        assert!(!inked(&framed, x, y), "nothing is drawn behind or beside the art at {x}, {y}");
    }
    // Include Bleed grows the files of artboards, and leaves these at the artboard's own size.
    run(&mut s, "document.setup", json!({"bleed": 6}));
    assert_eq!(png(&mut s, json!({"artboardSize": true, "includeBleed": true})).dimensions(), (40, 30));
}

/// Art over an artboard's edge is cut off there. Art on two artboards goes on the one that shows more of it, and on the
/// first when both show as much.
#[test]
fn art_over_an_edge_or_on_two_artboards_goes_on_one() {
    let mut s = session();
    let (first, second) = (left(&s, 0), left(&s, 1));
    let end = first + 40.0;
    let equal = asset(&mut s, "Equal", [end - 5.0, 10.0, second - end + 10.0, 10.0]);
    let more = asset(&mut s, "More", [end - 5.0, 10.0, second - end + 15.0, 10.0]);
    let r = run(&mut s, "document.exportForScreens", json!({"assets": [equal, more], "artboardSize": true, "formats": [{"format": "png"}]}));
    let shown: Vec<_> = files(&r).iter().map(|(_, png)| picture(png)).collect();
    assert_eq!(shown.len(), 2);
    for picture in &shown {
        assert_eq!(picture.dimensions(), (40, 30));
    }
    assert_eq!([inked(&shown[0], 38, 15), inked(&shown[0], 1, 15)], [true, false], "the end of the first artboard");
    assert_eq!([inked(&shown[1], 38, 15), inked(&shown[1], 1, 15)], [false, true], "the start of the second one");
}

/// Art on no artboard keeps its own size, and the reply says so once.
#[test]
fn art_on_no_artboard_keeps_its_own_size() {
    let mut s = session();
    let on = asset(&mut s, "On", [5.0, 5.0, 10.0, 10.0]);
    let off = asset(&mut s, "Off", [5.0, 500.0, 12.0, 8.0]);
    let formats = json!([{"format": "png"}, {"format": "png", "scale": "2x"}]);
    let r = run(&mut s, "document.exportForScreens", json!({"assets": [on, off], "artboardSize": true, "formats": formats}));
    let sizes: Vec<_> = files(&r).iter().map(|(name, png)| (name.clone(), picture(png).dimensions())).collect();
    let expected = [("On.png", (40, 30)), ("On@2x.png", (80, 60)), ("Off.png", (12, 8)), ("Off@2x.png", (24, 16))];
    assert_eq!(sizes.len(), expected.len(), "{sizes:?}");
    for (name, size) in expected {
        assert!(sizes.contains(&(name.to_string(), size)), "{name} {size:?} in {sizes:?}");
    }
    let said = r["warnings"].as_array().unwrap().iter().filter(|w| *w == SCREEN_OFF_ARTBOARDS).count();
    assert_eq!(said, 1, "{r}");
}

/// Two objects of one file with an artboard in the gap between them go on the artboard that shows one of them, and on no
/// artboard when none does.
#[test]
fn an_artboard_in_a_gap_of_the_art_is_not_its_artboard() {
    let mut s = session();
    let (first, second) = (left(&s, 0), left(&s, 1));
    let mut pair = |xs: [f64; 2], grouped: bool| {
        let ids = xs.map(|x| run(&mut s, "shape.rectangle", json!({"x": x, "y": 10, "width": 5, "height": 5}))["id"].clone());
        let ids = if grouped { json!([run(&mut s, "object.group", json!({"ids": ids}))["id"]]) } else { json!(ids) };
        run(&mut s, "select.set", json!({"ids": ids}));
        let r = run(&mut s, "document.exportForScreens", json!({"selection": "one", "artboardSize": true, "formats": [{"format": "png"}]}));
        (picture(&files(&r)[0].1), off_artboards(&r))
    };
    for grouped in [false, true] {
        // One object left of both artboards, one at the start of the second: the first artboard is in the gap.
        let (shown, off) = pair([first - 30.0, second + 2.0], grouped);
        assert_eq!((shown.dimensions(), off), ((40, 30), false), "grouped {grouped}");
        assert!(inked(&shown, 4, 12), "grouped {grouped}: the object on the second artboard shows");
        // One object on each side of the first artboard.
        let (shown, off) = pair([first - 10.0, first + 45.0], grouped);
        assert_eq!((shown.dimensions(), off), ((60, 5), true), "grouped {grouped}");
    }
}

/// Two dots in opposite corners of the first artboard show less than one square on the second.
#[test]
fn gaps_between_objects_do_not_count_as_art() {
    let mut s = session();
    let (first, second) = (left(&s, 0), left(&s, 1));
    let shapes = [[first + 1.0, 1.0, 1.0, 1.0], [first + 38.0, 28.0, 1.0, 1.0], [second + 10.0, 5.0, 20.0, 20.0]];
    let ids = shapes.map(|[x, y, w, h]| run(&mut s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].clone());
    run(&mut s, "select.set", json!({"ids": ids}));
    let r = run(&mut s, "document.exportForScreens", json!({"selection": "one", "artboardSize": true, "formats": [{"format": "png"}]}));
    let shown = picture(&files(&r)[0].1);
    assert_eq!(shown.dimensions(), (40, 30));
    assert!(inked(&shown, 20, 15), "the square shows");
}

/// A PDF of an asset at the size of its artboard warns about art short of the bleed, whatever the other assets are on.
#[test]
fn an_asset_off_the_artboards_does_not_hide_the_bleed_warning_of_another() {
    let mut s = session();
    run(&mut s, "document.setup", json!({"bleed": 6}));
    let on = asset(&mut s, "On", [0.0, 0.0, 40.0, 10.0]);
    let off = asset(&mut s, "Off", [5.0, 500.0, 12.0, 8.0]);
    let formats = json!([{"format": "pdf", "bleed": {"useDocument": true}}]);
    for (assets, expected) in [(vec![on], true), (vec![on, off], true), (vec![off], false)] {
        let r = run(&mut s, "document.exportForScreens", json!({"assets": assets, "artboardSize": true, "formats": formats}));
        let warned = r["warnings"].as_array().unwrap().iter().any(|w| super::pdf::is_short_of_bleed(w.as_str().unwrap()));
        assert_eq!(warned, expected, "{assets:?}: {}", r["warnings"]);
    }
}

/// A layer or group can move its members onto another artboard.
#[test]
fn the_artboard_follows_an_effect_on_the_holder() {
    for grouped in [false, true] {
        let mut s = session();
        let move_h = left(&s, 1) - left(&s, 0);
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        let ids = [5, 15].map(|x| run(&mut s, "shape.rectangle", json!({"x": x, "y": 10, "width": 5, "height": 5}))["id"].clone());
        let holder = if grouped { run(&mut s, "object.group", json!({"ids": ids}))["id"].clone() } else { json!(layer) };
        run(&mut s, "effect.apply", json!({"effect": "distort.transform", "ids": [holder], "item": null, "params": {"moveH": move_h}}));
        let a = run(&mut s, "assets.add", json!({"ids": ids, "multiple": false, "name": "Moved"}))["assets"][0].clone();
        let r = run(&mut s, "document.exportForScreens", json!({"assets": [a], "artboardSize": true, "formats": [{"format": "png"}]}));
        assert!(!off_artboards(&r), "grouped {grouped}");
        let shown = picture(&files(&r)[0].1);
        assert_eq!(shown.dimensions(), (40, 30));
        assert!(inked(&shown, 7, 12) && inked(&shown, 17, 12), "grouped {grouped}");
    }
}

/// What a clipping group hides of an object does not count for the artboard.
#[test]
fn clipped_away_art_does_not_choose_the_artboard() {
    let mut s = session();
    let (first, second) = (left(&s, 0), left(&s, 1));
    let mut square = |x: f64, width: f64, height: f64| {
        run(&mut s, "shape.rectangle", json!({"x": x, "y": 0, "width": width, "height": height}))["id"].as_u64().unwrap()
    };
    let large = square(first, 40.0, 30.0);
    let clip = square(first, 3.0, 3.0);
    let other = square(second, 20.0, 20.0);
    run(&mut s, "object.clippingMask.make", json!({"ids": [clip, large]}));
    // The objects themselves, so the clipping group is what holds one of them.
    let asset = run(&mut s, "assets.add", json!({"ids": [large, other], "multiple": false, "name": "Both"}))["assets"][0].clone();
    let r = run(&mut s, "document.exportForScreens", json!({"assets": [asset], "artboardSize": true, "formats": [{"format": "png"}]}));
    let shown = picture(&files(&r)[0].1);
    assert_eq!((inked(&shown, 15, 15), inked(&shown, 30, 25)), (true, false), "the second artboard shows more");
}

/// The drawing's crop can include art that the picture's clip hides completely.
#[test]
fn a_drawing_uses_the_same_artboard_with_or_without_a_picture_row() {
    let mut s = session();
    let (first, second) = (left(&s, 0), left(&s, 1));
    let hidden = run(&mut s, "shape.rectangle", json!({"x": first, "y": 0, "width": 4, "height": 4}))["id"].clone();
    let clip = run(&mut s, "shape.ellipse", json!({"x": first, "y": 0, "width": 40, "height": 30}))["id"].clone();
    run(&mut s, "object.clippingMask.make", json!({"ids": [hidden, clip]}));
    let shown = run(&mut s, "shape.rectangle", json!({"x": second + 5.0, "y": 10, "width": 2, "height": 2}))["id"].clone();
    let a = run(&mut s, "assets.add", json!({"ids": [hidden, shown], "multiple": false, "name": "Clipped"}))["assets"][0].clone();
    let export =
        |s: &mut Session, formats| files(&run(s, "document.exportForScreens", json!({"assets": [a], "artboardSize": true, "formats": formats})));
    let dxf = json!({"format": "dxf", "unit": "pt"});
    let alone = export(&mut s, json!([dxf])).remove(0).1;
    for formats in [json!([dxf, {"format": "png"}]), json!([{"format": "png"}, dxf])] {
        let both = export(&mut s, formats);
        let png = picture(&both.iter().find(|(name, _)| name.ends_with(".png")).unwrap().1);
        assert!(inked(&png, 6, 11), "the picture uses the second artboard");
        assert_eq!(both.iter().find(|(name, _)| name.ends_with(".dxf")).unwrap().1, alone);
    }
}

/// An object in the box of a round clipping path and outside the path itself does not show, so it does not count either.
#[test]
fn art_in_the_corner_of_a_round_clip_does_not_choose_the_artboard() {
    let mut s = session();
    let (first, second) = (left(&s, 0), left(&s, 1));
    let hidden = run(&mut s, "shape.rectangle", json!({"x": first, "y": 0, "width": 4, "height": 4}))["id"].clone();
    let seen = run(&mut s, "shape.rectangle", json!({"x": first + 20.0, "y": 15, "width": 1, "height": 1}))["id"].clone();
    let clip = run(&mut s, "shape.ellipse", json!({"x": first, "y": 0, "width": 40, "height": 30}))["id"].clone();
    run(&mut s, "object.clippingMask.make", json!({"ids": [hidden, seen, clip]}));
    let other = run(&mut s, "shape.rectangle", json!({"x": second + 5.0, "y": 10, "width": 3, "height": 3}))["id"].clone();
    let asset = json!({"ids": [hidden, seen, other], "multiple": false, "name": "Round"});
    let asset = run(&mut s, "assets.add", asset)["assets"][0].clone();
    let r = run(&mut s, "document.exportForScreens", json!({"assets": [asset], "artboardSize": true, "formats": [{"format": "png"}]}));
    assert!(inked(&picture(&files(&r)[0].1), 6, 11), "the second artboard shows more");
}

/// Objects over each other count once, and an effect on a group that holds one of the objects leaves the gap empty.
#[test]
fn copies_and_effects_do_not_choose_another_artboard() {
    let mut s = session();
    let (first, second) = (left(&s, 0), left(&s, 1));
    let mut rectangle =
        |x: f64, width: f64| run(&mut s, "shape.rectangle", json!({"x": x, "y": 10, "width": width, "height": 10}))["id"].as_u64().unwrap();
    let copies = [rectangle(first + 5.0, 10.0), rectangle(first + 5.0, 10.0), rectangle(second + 5.0, 15.0)];
    let beside = [rectangle(first - 20.0, 5.0), rectangle(second + 5.0, 5.0)];
    let group = run(&mut s, "object.group", json!({"ids": [beside[0]]}))["id"].clone();
    run(&mut s, "effect.apply", json!({"effect": "distort.transform", "ids": [group], "item": null, "params": {"moveH": 1}}));
    for (name, ids) in [("Copies", copies.to_vec()), ("Beside", beside.to_vec())] {
        let a = run(&mut s, "assets.add", json!({"ids": ids, "multiple": false, "name": name}))["assets"][0].clone();
        let r = run(&mut s, "document.exportForScreens", json!({"assets": [a], "artboardSize": true, "formats": [{"format": "png"}]}));
        let shown = picture(&files(&r)[0].1);
        assert_eq!(shown.dimensions(), (40, 30), "{name}");
        assert!(inked(&shown, 7, 15), "{name}");
        assert_eq!(inked(&shown, 17, 15), name == "Copies", "{name}: the second artboard");
    }
}

/// The gaps that a group, a group around it or the copies of an object leave stay empty with an effect that only moves
/// them: the file has the artboard that shows the art.
#[test]
fn the_gaps_in_moved_art_do_not_choose_the_artboard() {
    let mut s = session();
    let (first, second) = (left(&s, 0), left(&s, 1));
    let mut rectangle = |x: f64| run(&mut s, "shape.rectangle", json!({"x": x, "y": 10, "width": 5, "height": 5}))["id"].as_u64().unwrap();
    let pairs = [(); 2].map(|()| [rectangle(first - 30.0), rectangle(second + 2.0)]);
    let copied = rectangle(first - 30.0);
    let [group, held] = pairs.map(|ids| run(&mut s, "object.group", json!({"ids": ids}))["id"].as_u64().unwrap());
    let holder = run(&mut s, "object.group", json!({"ids": [held]}))["id"].as_u64().unwrap();
    let copy = json!({"moveH": second + 32.0 - first, "copies": 1});
    for (id, params) in [(group, json!({"moveH": 1})), (holder, json!({"moveH": 1})), (copied, copy)] {
        run(&mut s, "effect.apply", json!({"effect": "distort.transform", "ids": [id], "item": null, "params": params}));
    }
    for (name, id) in [("Group", group), ("Held", held), ("Copies", copied)] {
        let a = run(&mut s, "assets.add", json!({"ids": [id], "name": name}))["assets"][0].clone();
        let r = run(&mut s, "document.exportForScreens", json!({"assets": [a], "artboardSize": true, "formats": [{"format": "png"}]}));
        let shown = picture(&files(&r)[0].1);
        assert_eq!(shown.dimensions(), (40, 30), "{name}");
        assert!(inked(&shown, 5, 12), "{name}: the second artboard");
    }
}

/// Use Artboard Size goes over a row that asks for the bounds of the art. A row with a value of the wrong type fails as
/// it does without it.
#[test]
fn a_rows_use_artboards_does_not_change_the_size() {
    let mut s = session();
    let a = asset(&mut s, "Dot", [5.0, 10.0, 20.0, 10.0]);
    let export =
        |s: &mut Session, row: Value| s.execute("document.exportForScreens", &json!({"assets": [a], "artboardSize": true, "formats": [row]}));
    let r = export(&mut s, json!({"format": "png", "useArtboards": false})).unwrap();
    assert_eq!(picture(&files(&r)[0].1).dimensions(), (40, 30));
    for bad in [
        json!({"format": "png", "useArtboards": "false"}),
        json!({"format": "eps", "useArtboards": "false"}),
        json!({"format": "svg", "svg": {"useArtboards": "false"}}),
    ] {
        let text = bad.to_string();
        assert!(export(&mut s, bad).is_err(), "{text}");
    }
}

/// A document file at the size of the artboard holds the objects on it alone, as the file of an artboard does.
#[test]
fn a_document_file_leaves_out_the_objects_off_the_artboard() {
    let mut s = session();
    let x = left(&s, 1);
    for x in [x + 5.0, x + 80.0] {
        run(&mut s, "shape.rectangle", json!({"x": x, "y": 10, "width": 10, "height": 10}));
    }
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    for (on, objects) in [(false, 2), (true, 1)] {
        let r = run(&mut s, "document.exportForScreens", json!({"layers": [layer], "artboardSize": on, "formats": [{"format": "vectorcraft"}]}));
        let (name, bytes) = files(&r).remove(0);
        let mut opened = Session::new();
        run(&mut opened, "document.open", json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes)}));
        let held = opened.doc().unwrap().doc.layers[0].children().map_or(0, Vec::len);
        assert_eq!(held, objects, "Use Artboard Size {on}");
    }
}

/// Hidden and template sublayers stay editable and contribute nothing to the drawing or crop.
#[test]
fn a_layers_file_keeps_its_hidden_and_template_sublayers_for_editing() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    let shown = run(&mut s, "shape.rectangle", json!({"x": 2, "y": 2, "width": 10, "height": 10}))["id"].clone();
    let mut sublayers = vec![];
    for (name, x, props) in [("Hidden", 15, json!({"visible": false})), ("Template", 27, json!({"template": true}))] {
        run(&mut s, "layer.setCurrent", json!({"id": layer}));
        let sublayer = run(&mut s, "layer.newSublayer", json!({"name": name}))["id"].clone();
        run(&mut s, "layer.setCurrent", json!({"id": sublayer}));
        run(&mut s, "shape.rectangle", json!({"x": x, "y": 2, "width": 10, "height": 10}));
        run(&mut s, "shape.rectangle", json!({"x": x + 60, "y": 2, "width": 10, "height": 10}));
        let mut set = json!({"id": sublayer});
        set.as_object_mut().unwrap().extend(props.as_object().unwrap().clone());
        run(&mut s, "layer.setProps", set);
        sublayers.push(sublayer);
    }
    let formats = json!([{"format": "png"}, {"format": "vectorcraft"}, {"format": "dxf"}, {"format": "wmf"}, {"format": "hpgl"}]);
    for (framed, size) in [(false, (10, 10)), (true, (40, 30))] {
        let r = run(&mut s, "document.exportForScreens", json!({"layers": [layer], "artboardSize": framed, "formats": formats}));
        assert!(!off_artboards(&r), "{r}");
        let files = files(&r);
        let png = picture(&files.iter().find(|(name, _)| name.ends_with(".png")).unwrap().1);
        assert_eq!(png.dimensions(), size);
        assert!(inked(&png, 6, 6));
        if framed {
            assert!(!inked(&png, 20, 6) && !inked(&png, 32, 6));
        }
        let (name, bytes) = files.iter().find(|(name, _)| name.ends_with(".vectorcraft")).unwrap();
        let mut opened = Session::new();
        run(&mut opened, "document.open", json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)}));
        let doc = &opened.doc().unwrap().doc;
        for (index, id) in sublayers.iter().enumerate() {
            let n = doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap();
            assert!(if index == 0 { !n.visible } else { n.is_template() });
            // A document at the size of the artboard leaves out what lies off it, as the file of an artboard does.
            assert_eq!(n.children().unwrap().len(), if framed { 1 } else { 2 }, "framed {framed}");
        }
    }
    run(&mut s, "edit.clear", json!({"ids": [shown]}));
    for format in ["png", "vectorcraft", "dxf", "wmf", "hpgl"] {
        let e = s.execute("document.exportForScreens", &json!({"layers": [layer], "formats": [{"format": format}]})).unwrap_err();
        assert!(e.to_string().contains("has no art to export"), "{format}: {e}");
    }
}

/// The formats that write an object over the artboard's edge whole say so, and only for such an object.
#[test]
fn formats_that_do_not_cut_art_at_the_edge_say_so() {
    let mut s = session();
    let inside = asset(&mut s, "Inside", [5.0, 5.0, 10.0, 10.0]);
    let over = asset(&mut s, "Over", [30.0, 5.0, 15.0, 10.0]);
    for (row, id, expected) in [
        (json!({"format": "wmf"}), inside, false),
        (json!({"format": "wmf"}), over, true),
        (json!({"format": "dxf"}), over, true),
        (json!({"format": "pict"}), over, true),
        (json!({"format": "vectorcraft"}), over, true),
        (json!({"format": "ai"}), over, true),
        (json!({"format": "eps"}), over, true),
        (json!({"format": "pdf", "preserveEditing": true}), over, true),
        (json!({"format": "svg", "svg": {"preserveEditing": true}}), over, true),
        (json!({"format": "svg"}), over, false),
        (json!({"format": "pdf"}), over, false),
        (json!({"format": "png"}), over, false),
    ] {
        let format = row.clone();
        let r = run(&mut s, "document.exportForScreens", json!({"assets": [id], "artboardSize": true, "formats": [row]}));
        let said = r["warnings"].as_array().unwrap().iter().any(|w| w == SCREEN_PAST_ARTBOARD);
        assert_eq!(said, expected, "{format} of asset {id}: {r}");
    }
    let layer = run(&mut s, "layer.new", json!({"name": "Grouped"}))["id"].clone();
    let ids = [5, 50].map(|x| run(&mut s, "shape.rectangle", json!({"x": x, "y": 5, "width": 10, "height": 10}))["id"].clone());
    run(&mut s, "object.group", json!({"ids": ids}));
    let formats = json!([{"format": "vectorcraft"}, {"format": "ai"}, {"format": "eps"}]);
    let r = run(&mut s, "document.exportForScreens", json!({"layers": [layer], "artboardSize": true, "formats": formats}));
    assert_eq!(r["warnings"].as_array().unwrap().iter().filter(|w| *w == SCREEN_PAST_ARTBOARD).count(), 1, "{r}");
    for (name, bytes) in files(&r) {
        let mut opened = Session::new();
        run(&mut opened, "document.open", json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes)}));
        let group = &opened.doc().unwrap().doc.layers[0].children().unwrap()[0];
        assert_eq!(group.children().unwrap().len(), 2, "{name} keeps the whole group");
    }
}

/// The selection, as one file or a file per object, has the artboard's size too.
#[test]
fn the_selection_exports_at_the_size_of_its_artboard() {
    let mut s = session();
    let x = left(&s, 1);
    s.paint.stroke = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
    let line = run(&mut s, "path.create", json!({"anchors": [{"x": x + 5.0, "y": 15}, {"x": x + 35.0, "y": 15}]}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [line]}));
    for mode in ["one", "each"] {
        let r = run(&mut s, "document.exportForScreens", json!({"selection": mode, "artboardSize": true, "formats": [{"format": "png"}]}));
        let picture = picture(&files(&r)[0].1);
        assert_eq!(picture.dimensions(), (40, 30), "{mode}");
        assert!(inked(&picture, 20, 15) && !inked(&picture, 20, 5), "{mode}: the line is in its place");
    }
}

/// Every layer of one artboard as a file with the artboard's size, named after the layer. The document remembers the
/// setting and not which layers were exported.
#[test]
fn the_layers_of_an_artboard_export_at_its_size() {
    let mut s = session();
    run(&mut s, "shape.rectangle", json!({"x": 2, "y": 2, "width": 10, "height": 10}));
    run(&mut s, "layer.new", json!({"name": "Second"}));
    run(&mut s, "shape.rectangle", json!({"x": 20, "y": 15, "width": 10, "height": 10}));
    let layers: Vec<u64> = s.doc().unwrap().doc.layers.iter().map(|l| l.id.0).collect();
    let r = run(&mut s, "document.exportForScreens", json!({"layers": layers, "artboardSize": true, "formats": [{"format": "png"}]}));
    let shown = files(&r);
    assert_eq!(shown.len(), 2, "{r}");
    // The middle of the square on the first layer, and of the one on the second.
    let squares = [(6, 6), (25, 20)];
    for ((name, png), (stem, drawn)) in shown.iter().zip([("Layer-1", [true, false]), ("Second", [false, true])]) {
        assert_eq!(name, &format!("{stem}.png"));
        let picture = picture(png);
        assert_eq!(picture.dimensions(), (40, 30), "{name}");
        assert_eq!(squares.map(|(x, y)| inked(&picture, x, y)), drawn, "{name} holds the art of its layer alone, in place");
    }
    let saved = run(&mut s, "document.exportSettings", json!({}))["settings"].clone();
    assert_eq!(saved["artboardSize"], true, "{saved}");
    assert!(saved.get("layers").is_none(), "{saved}");
}

/// The vector formats have the artboard's size too.
#[test]
fn vector_files_have_the_size_of_the_artboard() {
    let mut s = session();
    let x = left(&s, 1);
    let a = asset(&mut s, "Dot", [x + 5.0, 10.0, 20.0, 10.0]);
    let formats = json!([
        {"format": "svg"},
        {"format": "svg", "suffix": "-art", "svg": {"useArtboards": false}},
        {"format": "pdf"},
        {"format": "vectorcraft"},
        {"format": "eps"}
    ]);
    let r = run(&mut s, "document.exportForScreens", json!({"assets": [a], "artboardSize": true, "formats": formats}));
    let shown = files(&r);
    assert_eq!(shown.len(), 5, "{r}");
    for (name, bytes) in shown {
        let mut opened = Session::new();
        run(&mut opened, "document.open", json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes)}));
        let boards = &opened.doc().unwrap().doc.artboards;
        assert_eq!(boards.len(), 1, "{name}");
        let size = (boards[0].rect.width().round(), boards[0].rect.height().round());
        assert_eq!(size, (40.0, 30.0), "{name}");
    }
}

/// Artboards and the full document have a size of their own: the setting is accepted, as the document remembers it for
/// the assets, and changes nothing about their files.
#[test]
fn artboards_and_the_full_document_do_not_use_it() {
    let mut s = session();
    asset(&mut s, "Dot", [5.0, 10.0, 20.0, 10.0]);
    for what in [json!({"range": "1"}), json!({"fullDocument": true})] {
        let sizes = [false, true].map(|on| {
            let mut p = what.clone();
            p["artboardSize"] = json!(on);
            p["formats"] = json!([{"format": "png"}]);
            let r = run(&mut s, "document.exportForScreens", p);
            assert!(!off_artboards(&r), "{r}");
            picture(&files(&r)[0].1).dimensions()
        });
        assert_eq!(sizes[0], sizes[1], "{what}");
    }
}

/// The Asset Export panel's settings hold it, an export preset carries it, and a param of the export goes over both.
#[test]
fn the_shared_settings_and_presets_keep_it() {
    let mut s = session();
    asset(&mut s, "Dot", [5.0, 10.0, 20.0, 10.0]);
    let size = |s: &mut Session, p: Value| picture(&files(&run(s, "assets.export", p))[0].1).dimensions();
    let set = run(&mut s, "assets.settings.set", json!({"artboardSize": true}))["settings"].clone();
    assert_eq!((&set["artboardSize"], &set["subfolders"]), (&json!(true), &json!(true)), "Create Sub-folders stays on: {set}");
    assert_eq!(size(&mut s, json!({})), (40, 30));
    assert_eq!(size(&mut s, json!({"artboardSize": false})), (20, 10));
    // A preset without it leaves it as it is, and one with it sets it.
    for (name, preset, expected) in [
        ("Plain", json!({"formats": [{"format": "png"}]}), (40, 30)),
        ("Art", json!({"formats": [{"format": "png"}], "artboardSize": false}), (20, 10)),
        ("Board", json!({"formats": [{"format": "png"}], "artboardSize": true}), (40, 30)),
    ] {
        let saved = run(&mut s, "document.exportPresets.save", json!({"name": name, "settings": preset}));
        assert_eq!(saved["settings"].get("artboardSize"), preset.get("artboardSize"), "{saved}");
        run(&mut s, "assets.settings.set", json!({"exportPreset": name}));
        assert_eq!(size(&mut s, json!({})), expected, "{name}");
    }
    for bad in [json!("yes"), json!(1)] {
        assert!(s.execute("assets.settings.set", &json!({"artboardSize": bad})).is_err(), "{bad}");
        assert!(s.execute("assets.export", &json!({"artboardSize": bad})).is_err(), "{bad}");
    }
    let set = run(&mut s, "assets.settings.set", json!({"artboardSize": null}))["settings"].clone();
    assert!(set.get("artboardSize").is_none(), "{set}");
    assert_eq!(size(&mut s, json!({})), (20, 10));
}
