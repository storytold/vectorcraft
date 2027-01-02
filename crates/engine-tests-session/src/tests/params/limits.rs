//! A live call rejects values outside the range. A saved step uses the nearest limit.
//! The table covers the stroke, type, graph, flare, repeater, symbol, color and artboard commands.
use super::*;
use crate::NodeId;

/// What a test compares to tell that a command changed nothing: the document and its undo steps.
fn state(s: &Session) -> (std::sync::Arc<crate::Document>, usize) {
    let st = s.doc().unwrap();
    (st.doc.clone(), st.history.undo.len())
}

/// The error message `r` was refused with.
fn refusal(r: Result<Value, EngineError>) -> String {
    match r {
        Err(EngineError::BadParams { msg, .. }) => msg,
        other => panic!("not refused for its params: {other:?}"),
    }
}

/// The objects of [`artwork`], by name.
struct Ids {
    square: u64,
    text: u64,
    area: u64,
    on_path: u64,
    graph: u64,
    flare: u64,
    image: u64,
}

/// A document with one object of each kind the table selects, and a symbol named Dot.
fn artwork() -> (Session, Ids) {
    let (mut s, square) = square();
    let made = |s: &mut Session, cmd: &str, p: Value| s.execute(cmd, &p).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"color": "#204060"})).unwrap();
    s.execute("symbol.new", &json!({"ids": [square], "name": "Dot", "keepArt": true})).unwrap();
    let text = made(&mut s, "text.create", json!({"x": 20, "y": 200, "text": "one two"}));
    let area = made(&mut s, "text.create", json!({"x": 20, "y": 250, "text": "one two", "area": {"width": 100, "height": 60}}));
    let line = made(&mut s, "path.create", json!({"d": "M200 200 L400 200"}));
    let on_path = made(&mut s, "text.createInPath", json!({"path": line, "mode": "onPath", "text": "abc"}));
    let graph = made(&mut s, "graph.create", json!({"x": 200, "y": 300, "width": 150, "height": 100}));
    let flare = made(&mut s, "shape.flare", json!({"cx": 300, "cy": 100}));
    let mut png = Vec::new();
    let pixels = image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 60, 40, 255]));
    image::DynamicImage::ImageRgba8(pixels).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    s.execute("file.place", &json!({"name": "a.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
    let image = s.doc().unwrap().selection.objects[0].0;
    (s, Ids { square, text, area, on_path, graph, flare, image })
}

/// One param of a command: the key, a number past its limit, the limit, and what the error says after "must be".
type Past = (&'static str, Value, Value, &'static str);

/// A command given one number past its limit names the param, its range and the number, and changes nothing. A saved
/// step with that number has the result of the command given the limit.
#[test]
fn a_number_past_its_limit_is_refused_and_a_saved_step_uses_the_limit() {
    let (mut saved, ids) = artwork();
    let (mut live, _) = artwork();
    let dot = json!({"points": [[50, 50], [80, 80]], "name": "Dot"});
    let at = json!({"x": 0, "y": 0, "width": 40, "height": 40});
    let center = json!({"cx": 50, "cy": 50});
    let table: [(u64, &str, Value, Vec<Past>); _] = [
        (
            ids.square,
            "stroke.set",
            json!({}),
            vec![
                ("weight", json!(1001), json!(1000), "from 0 to 1000, not 1001"),
                ("weight", json!(-1), json!(0), "from 0 to 1000, not -1"),
                ("miterLimit", json!(0.5), json!(1), "from 1 to 500, not 0.5"),
            ],
        ),
        (ids.square, "stroke.setAdvanced", json!({}), vec![("arrowScale", json!([100, 1001]), json!([100, 1000]), "from 1 to 1000, not 1001")]),
        (
            ids.text,
            "text.touchType",
            json!({"id": ids.text, "start": 0}),
            vec![
                ("hScale", json!(10_001), json!(10_000), "from 1 to 10000, not 10001"),
                ("vScale", json!(0.5), json!(1), "from 1 to 10000, not 0.5"),
            ],
        ),
        (ids.text, "text.setStyle", json!({}), vec![("tracking", json!(10_001), json!(10_000), "from -1000 to 10000, not 10001")]),
        (
            ids.text,
            "text.setRangeStyle",
            json!({"id": ids.text, "start": 0, "end": 2}),
            vec![
                ("tracking", json!(-1001), json!(-1000), "from -1000 to 10000, not -1001"),
                ("kerning", json!(10_001), json!(10_000), "from -1000 to 10000, not 10001"),
                ("kerningBefore", json!(-1001), json!(-1000), "from -1000 to 10000, not -1001"),
                ("baselineShift", json!(1297), json!(1296), "from -1296 to 1296, not 1297"),
                ("hScale", json!(0), json!(1), "from 1 to 10000, not 0"),
                ("vScale", json!(10_001), json!(10_000), "from 1 to 10000, not 10001"),
            ],
        ),
        (
            ids.text,
            "text.setFormat",
            json!({}),
            vec![
                ("kerning", json!(-1001), json!(-1000), "from -1000 to 10000, not -1001"),
                ("baselineShift", json!(-1297), json!(-1296), "from -1296 to 1296, not -1297"),
                ("hScale", json!(10_001), json!(10_000), "from 1 to 10000, not 10001"),
                ("vScale", json!(0), json!(1), "from 1 to 10000, not 0"),
                ("leftIndent", json!(1297), json!(1296), "from -1296 to 1296, not 1297"),
                ("rightIndent", json!(-1297), json!(-1296), "from -1296 to 1296, not -1297"),
                ("firstLineIndent", json!(1297), json!(1296), "from -1296 to 1296, not 1297"),
                ("spaceBefore", json!(1297), json!(1296), "from -1296 to 1296, not 1297"),
                ("spaceAfter", json!(-1297), json!(-1296), "from -1296 to 1296, not -1297"),
                ("wordsLongerThan", json!(26), json!(25), "from 1 to 25, not 26"),
                ("afterFirst", json!(0), json!(1), "from 1 to 15, not 0"),
                ("beforeLast", json!(16), json!(15), "from 1 to 15, not 16"),
                ("hyphenLimit", json!(26), json!(25), "from 0 to 25, not 26"),
                ("hyphenLimit", json!(-0.4), json!(0), "from 0 to 25, not -0.4"),
                ("wordsLongerThan", json!(25.4), json!(25), "from 1 to 25, not 25.4"),
                ("hyphenationZone", json!(1297), json!(1296), "from 0 to 1296, not 1297"),
                ("wordSpacing", json!([0, 100, 1001]), json!([0, 100, 1000]), "from 0 to 1000, not 1001"),
                ("letterSpacing", json!({"max": 501}), json!({"max": 500}), "from -100 to 500, not 501"),
                ("glyphScaling", json!([49, 100, 100]), json!([50, 100, 100]), "from 50 to 200, not 49"),
                ("autoLeading", json!(501), json!(500), "from 0 to 500, not 501"),
            ],
        ),
        (
            ids.area,
            "text.areaOptions",
            json!({}),
            vec![
                ("rows", json!(0), json!(1), "from 1 to 100, not 0"),
                ("columns", json!(101), json!(100), "from 1 to 100, not 101"),
                ("gutter", json!(-1), json!(0), "from 0 to 10000, not -1"),
                ("rowGutter", json!(-1), json!(0), "from 0 to 10000, not -1"),
                ("inset", json!(10_001), json!(10_000), "from 0 to 10000, not 10001"),
                ("firstBaselineMin", json!(10_001), json!(10_000), "from 0 to 10000, not 10001"),
                ("width", json!(0.5), json!(1), "from 1 to 100000, not 0.5"),
                ("height", json!(100_001), json!(100_000), "from 1 to 100000, not 100001"),
            ],
        ),
        (ids.area, "text.areaOptions", json!({"fit": "shrinkText"}), vec![("fitMinPercent", json!(9), json!(10), "from 10 to 100, not 9")]),
        (
            ids.on_path,
            "type.pathOptions",
            json!({}),
            vec![("start", json!(1.5), json!(1), "from -1000000 to 1, not 1.5"), ("end", json!(-0.5), json!(0), "from 0 to 1, not -0.5")],
        ),
        (
            ids.graph,
            "graph.setType",
            json!({}),
            vec![
                ("columnWidth", json!(0), json!(1), "from 1 to 1000, not 0"),
                ("clusterWidth", json!(1001), json!(1000), "from 1 to 1000, not 1001"),
                ("tickMarks", json!(21), json!(20), "from 1 to 20, not 21"),
                ("rightTickMarks", json!(0), json!(1), "from 1 to 20, not 0"),
                ("categoryTickMarks", json!(21), json!(20), "from 1 to 20, not 21"),
                ("ticks", json!(101), json!(100), "from 0 to 100, not 101"),
                ("ticks", json!(100.4), json!(100), "from 0 to 100, not 100.4"),
                ("tickMarks", json!(0.6), json!(1), "from 1 to 20, not 0.6"),
                ("rightTicks", json!(101), json!(100), "from 0 to 100, not 101"),
            ],
        ),
        (
            ids.flare,
            "shape.editFlare",
            json!({}),
            vec![("diameter", json!(0.5), json!(1), "1 or more, not 0.5"), ("opacity", json!(101), json!(100), "from 0 to 100, not 101")],
        ),
        (
            ids.square,
            "shape.flare",
            center,
            vec![
                ("diameter", json!(0.5), json!(1), "1 or more, not 0.5"),
                ("opacity", json!(-1), json!(0), "from 0 to 100, not -1"),
                ("brightness", json!(101), json!(100), "from 0 to 100, not 101"),
                ("growth", json!(1001), json!(1000), "from 0 to 1000, not 1001"),
                ("fuzziness", json!(101), json!(100), "from 0 to 100, not 101"),
                ("longest", json!(1001), json!(1000), "from 0 to 1000, not 1001"),
                ("rayFuzziness", json!(-1), json!(0), "from 0 to 100, not -1"),
                ("largest", json!(1001), json!(1000), "from 0 to 1000, not 1001"),
            ],
        ),
        (ids.square, "shape.rectangularGrid", at.clone(), vec![("rowSkew", json!(501), json!(500), "from -500 to 500, not 501")]),
        (ids.square, "shape.polarGrid", at, vec![("radialSkew", json!(-501), json!(-500), "from -500 to 500, not -501")]),
        (
            ids.square,
            "object.transformEach",
            json!({}),
            vec![
                ("scaleH", json!(100_001), json!(100_000), "from -100000 to 100000, not 100001"),
                ("scaleV", json!(-100_001), json!(-100_000), "from -100000 to 100000, not -100001"),
            ],
        ),
        (ids.square, "object.setBounds", json!({"width": 50}), vec![("reference", json!(9), json!(8), "from 0 to 8, not 9")]),
        (
            ids.square,
            "object.path.smooth",
            json!({}),
            vec![
                ("level", json!(101), json!(100), "from 0 to 100, not 101"),
                ("level", json!(100.4), json!(100), "from 0 to 100, not 100.4"),
                ("level", json!(-0.4), json!(0), "from 0 to 100, not -0.4"),
            ],
        ),
        (ids.square, "edit.colors.saturate", json!({}), vec![("intensity", json!(101), json!(100), "from -100 to 100, not 101")]),
        (ids.square, "symbol.spray", dot, vec![("density", json!(11), json!(10), "from 1 to 10, not 11")]),
        (
            ids.square,
            "object.repeater.make",
            // A live call without `resizeChangesCount` takes it from the preferences and records it in the step.
            json!({"ids": [ids.square, ids.text], "resizeChangesCount": false}),
            vec![
                ("scaleMin", json!(-1), json!(0), "from 0 to 1000, not -1"),
                ("scaleMax", json!(1001), json!(1000), "from 0 to 1000, not 1001"),
                ("toneRotation", json!(361), json!(360), "from -360 to 360, not 361"),
            ],
        ),
        (
            ids.image,
            "object.createObjectMosaic",
            json!({"rows": 1}),
            vec![
                ("columns", json!(0), json!(1), "from 1 to 1000, not 0"),
                ("columns", json!(1001), json!(1000), "from 1 to 1000, not 1001"),
                ("columns", json!(1e30), json!(1000), "from 1 to 1000, not 1000000000000000000000000000000"),
            ],
        ),
        (ids.square, "artboard.setProps", json!({"index": 0}), vec![("width", json!(0.5), json!(1), "1 or more, not 0.5")]),
    ];
    for (selected, cmd, base, cases) in table {
        for (key, past, limit, says) in cases {
            for s in [&mut saved, &mut live] {
                s.execute("select.set", &json!({"ids": [selected]})).unwrap();
            }
            let before = state(&saved);
            let with = |v: Value| {
                let mut p = base.clone();
                p[key] = v;
                p
            };
            assert_eq!(refusal(saved.execute(cmd, &with(past.clone()))), format!("`{key}` must be {says}"), "{cmd} {key}");
            assert!(state(&saved) == before, "{cmd} {key}: refused without an edit");
            let played = saved.replay(cmd, &with(past)).unwrap_or_else(|e| panic!("{cmd} {key}: {e}"));
            let ran = live.execute(cmd, &with(limit)).unwrap_or_else(|e| panic!("{cmd} {key}: {e}"));
            assert_eq!(played, ran, "{cmd} {key}");
            assert!(state(&saved) == state(&live), "{cmd} {key}: the saved step changed the document as the limit does");
            for s in [&mut saved, &mut live] {
                if s.doc().unwrap().history.undo.len() > before.1 {
                    s.execute("edit.undo", &json!({})).unwrap();
                }
            }
        }
    }
}

/// A live call rejects null leading. A saved step treats it as omitted.
#[test]
fn null_leading_is_refused_live_and_omitted_in_a_saved_step() {
    let (mut s, ids) = artwork();
    s.execute("select.set", &json!({"ids": [ids.area]})).unwrap();
    let before = state(&s);
    let null = json!({"ids": [ids.text], "leading": null, "tracking": 20});
    assert!(refusal(s.execute("text.setStyle", &null)).contains("leading"));
    assert!(state(&s) == before);
    s.execute("text.setStyle", &json!({"ids": [ids.text], "leading": 30})).unwrap();
    s.replay("text.setStyle", &null).unwrap();
    let node = s.doc().unwrap().doc.node(NodeId(ids.text)).unwrap();
    let vectorcraft_doc::NodeKind::Text(text) = &node.kind else { panic!("a text object") };
    assert_eq!((text.runs[0].style.leading, text.runs[0].style.tracking), (Some(30.0), 20.0));
}

#[test]
fn nested_limits_apply_to_live_calls_and_saved_steps() {
    let (mut live, ids) = artwork();
    let (mut saved, _) = artwork();
    let range_style = |weight| json!({"id": ids.text, "start": 0, "end": 2, "strokeOptions": {"weight": weight}});
    let fit = |min| json!({"fit": {"shrinkText": {"minPercent": min}}});
    // Seed 509 keeps the randomized displacement on the standard drawing area.
    let move_h = |move_h| json!({"moveH": move_h, "random": true, "seed": 509});
    let absolute = |height| json!({"relative": false, "scaleV": height});
    for (cmd, past, limit, says, infinite) in [
        ("text.setRangeStyle", range_style(1001), range_style(1000), "`weight` must be from 0 to 1000, not 1001", false),
        ("text.areaOptions", fit(101), fit(100), "`minPercent` must be from 10 to 100, not 101", false),
        ("object.transformEach", move_h(11_000_000), move_h(10_000_000), "`moveH` must be from -10000000 to 10000000, not 11000000", false),
        ("object.transformEach", absolute(10_000_001), absolute(10_000_000), "`scaleV` must be from -10000000 to 10000000, not 10000001", true),
    ] {
        for session in [&mut live, &mut saved] {
            if infinite {
                session.execute("document.setup", &json!({"canvas": "infinite"})).unwrap();
            }
            session.execute("select.set", &json!({"ids": [ids.area]})).unwrap();
        }
        let before = state(&live);
        assert_eq!(refusal(live.execute(cmd, &past)), says, "{cmd}");
        assert!(state(&live) == before, "{cmd}");
        assert_eq!(saved.replay(cmd, &past).unwrap(), live.execute(cmd, &limit).unwrap(), "{cmd}");
        assert!(state(&live) == state(&saved), "{cmd}");
    }
}

/// `fitMinPercent` goes before the percentage in `fit`, which is then not used: one past the limits there is refused only
/// without it.
#[test]
fn the_smallest_scale_beside_the_fit_replaces_the_one_in_it() {
    let (mut s, ids) = artwork();
    s.execute("select.set", &json!({"ids": [ids.area]})).unwrap();
    let mut p = json!({"fit": {"shrinkText": {"minPercent": 5}}});
    let before = state(&s);
    assert_eq!(refusal(s.execute("text.areaOptions", &p)), "`minPercent` must be from 10 to 100, not 5");
    assert!(state(&s) == before);
    p["fitMinPercent"] = json!(50);
    s.execute("text.areaOptions", &p).unwrap();
    let now = s.execute("text.areaOptions", &json!({})).unwrap();
    assert_eq!((&now["fit"], now["fitMinPercent"].as_f64()), (&json!("shrinkText"), Some(50.0)), "{now}");
}

/// A move past the limit of a standard canvas is refused as one that takes the objects off the drawing area.
/// The error names the range where a move past it could keep them there, and on an infinite canvas.
#[test]
fn a_move_past_the_limit_names_the_drawing_area_or_the_range() {
    let off_area = crate::OFF_DRAWING_AREA_ERR;
    let range = "`moveH` must be from -10000000 to 10000000, not 11000000";
    let infinite_range = "`moveH` must be from -2000000000 to 2000000000, not 2100000000";
    let far = 11_000_000;
    for (canvas, p, says) in [
        ("standard", json!({"moveH": far}), off_area),
        ("standard", json!({"moveV": -far, "scaleH": 100, "rotate": 0}), off_area),
        ("standard", json!({"moveH": far, "relative": false}), off_area),
        ("standard", json!({"moveH": far, "scaleV": "100"}), "`scaleV` must be a number, not \"100\""),
        ("standard", json!({"moveH": far, "relative": false, "scaleV": 100}), range),
        ("standard", json!({"moveH": far, "random": true}), range),
        ("standard", json!({"moveH": far, "scaleH": 100_000}), range),
        ("standard", json!({"moveH": far, "rotate": 90}), range),
        ("standard", json!({"moveH": far, "reflectX": true}), range),
        ("standard", json!({"moveH": far, "objects": false, "patterns": true}), range),
        ("infinite", json!({"moveH": 2_100_000_000_u32}), infinite_range),
    ] {
        let (mut s, _) = square();
        s.execute("document.setup", &json!({"canvas": canvas})).unwrap();
        let before = state(&s);
        let refused = match s.execute("object.transformEach", &p) {
            Err(EngineError::Other(msg)) if says == off_area => msg,
            r => refusal(r),
        };
        assert_eq!(refused, says, "{canvas} {p}");
        assert!(state(&s) == before, "{canvas} {p}: refused without an edit");
    }
}

/// OK in a dialog whose preview was refused for a move off the drawing area gives that error.
#[test]
fn a_commit_after_a_refused_long_move_says_that_it_leaves_the_drawing_area() {
    let (mut s, _) = square();
    s.execute("document.setup", &json!({"canvas": "standard"})).unwrap();
    let before = state(&s);
    s.begin_interaction("Transform Each").unwrap();
    assert!(s.preview("object.transformEach", &json!({"moveH": 11_000_000})).is_err());
    assert_eq!(s.commit_interaction().unwrap_err().to_string(), crate::OFF_DRAWING_AREA_ERR);
    assert!(state(&s) == before, "refused without an edit");
}

/// Transform Again repeats the scale a saved Transform Each was run with, which is the limit.
#[test]
fn transform_again_repeats_a_saved_scale_past_the_limit_at_the_limit() {
    let after = |play: fn(&mut Session, &str, &Value) -> Result<Value, EngineError>, scale: u32| {
        let (mut s, _) = square();
        let id = s.execute("path.create", &json!({"d": "M0 0 L0.01 0 L0.01 0.01 L0 0.01 Z"})).unwrap()["id"].as_u64().unwrap();
        play(&mut s, "object.transformEach", &json!({"scaleH": scale})).unwrap();
        s.execute("object.transformAgain", &json!({})).unwrap();
        anchors(&s, id)
    };
    assert_eq!(after(Session::replay, 200_000), after(Session::execute, 100_000));
}

/// A flare whose stored opacity is past the limit can still be edited; the edit keeps it at the limit.
#[test]
fn a_flare_stored_with_an_opacity_past_the_limit_stays_editable() {
    let (mut s, ids) = artwork();
    let id = NodeId(ids.flare);
    // A flare with a stored opacity past the limit is drawn at the limit.
    s.execute("shape.editFlare", &json!({"ids": [ids.flare], "opacity": 100})).unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(id).unwrap().extras_mut().flare.as_deref_mut().unwrap().params["opacity"] = json!(150);
    s.execute("shape.editFlare", &json!({"ids": [ids.flare], "rings": 3})).unwrap();
    let spec = crate::flare_settings(&s.doc().unwrap().doc, id).unwrap();
    assert_eq!((spec.params["opacity"].as_f64(), spec.params["rings"].as_f64()), (Some(100.0), Some(3.0)));
}

/// An artboard fitted to a horizontal line is 1 pt high, and Switch Orientation turns an artboard with a
/// side below 1 pt into one with a side of 1 pt.
#[test]
fn artboard_commands_keep_a_side_of_at_least_one_point() {
    let (mut s, _) = square();
    let size = |s: &Session, i: usize| {
        let r = s.doc().unwrap().doc.artboards[i].rect;
        (r.width(), r.height())
    };
    s.execute("path.create", &json!({"d": "M10 10 L110 10"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("artboard.fitToSelection", &json!({})).unwrap();
    assert_eq!(size(&s, 0), (100.0, 1.0));
    let thin = |s: &mut Session| {
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards[0].rect = craft_geom::Rect::new(0.0, 0.0, 0.5, 40.0);
    };
    thin(&mut s);
    s.execute("artboard.switchOrientation", &json!({"index": 0})).unwrap();
    assert_eq!(size(&s, 0), (40.0, 1.0));
    // The side it has can be given back; a saved step that gives it raises it to 1 pt.
    thin(&mut s);
    let own = json!({"index": 0, "width": 0.5, "height": 30});
    s.execute("artboard.setProps", &own).unwrap();
    assert_eq!(size(&s, 0), (0.5, 30.0));
    // The step in the journal keeps the side when it is played.
    let (cmd, step) = s.journal.last().cloned().unwrap();
    assert_eq!((cmd.as_str(), &step["keepOwnSize"]), ("artboard.setProps", &json!(true)));
    thin(&mut s);
    s.replay(&cmd, &step).unwrap();
    assert_eq!(size(&s, 0), (0.5, 30.0));
    s.replay("artboard.setProps", &own).unwrap();
    assert_eq!(size(&s, 0), (1.0, 30.0));
}

#[test]
fn artboard_options_keep_an_exact_side_within_the_tolerance_at_one_point() {
    let (mut s, _) = square();
    let side = 0.9999995;
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards[0].rect = craft_geom::Rect::new(0.0, 0.0, side, 40.0);
    s.execute("artboard.setProps", &json!({"index": 0, "width": side, "height": 30})).unwrap();
    let rect = s.doc().unwrap().doc.artboards[0].rect;
    assert_eq!((rect.width(), rect.height()), (side, 30.0));
    // On another artboard, a side that is 1 pt less a rounding error is 1 pt.
    s.execute("artboard.setProps", &json!({"index": 0, "width": 50})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "width": side})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards[0].rect.width(), 1.0);
}

/// A width past the limit that an area type frame has already stays when it is given back with another option. A
/// saved step that gives it uses the limit.
#[test]
fn area_options_take_back_a_width_past_the_limit_that_the_frame_has() {
    let (mut s, _) = square();
    let made = s.execute("text.create", &json!({"x": 0, "y": 0, "text": "abc", "area": {"width": 100, "height": 60}})).unwrap();
    let id = NodeId(made["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(vectorcraft_doc::NodeKind::Text(text)) = doc.node_mut(id).map(|n| &mut n.kind) else { panic!("a text object") };
    text.xf = craft_geom::Affine::scale(1500.0);
    let width = s.execute("text.areaOptions", &json!({})).unwrap()["width"].as_f64().unwrap();
    assert!(width > 100_000.0, "{width}");
    s.execute("text.areaOptions", &json!({"width": width, "inset": 5})).unwrap();
    // Played from the journal, the step keeps the width too.
    let (cmd, step) = s.journal.last().cloned().unwrap();
    s.replay(&cmd, &step).unwrap();
    let now = s.execute("text.areaOptions", &json!({})).unwrap();
    assert_eq!((now["width"].as_f64(), now["inset"].as_f64()), (Some(width), Some(5.0)));
    let r = s.execute("text.areaOptions", &json!({"width": width + 1.0}));
    assert!(refusal(r).starts_with("`width` must be from 1 to 100000"));
    s.replay("text.areaOptions", &json!({"width": width})).unwrap();
    let width = s.execute("text.areaOptions", &json!({})).unwrap()["width"].as_f64().unwrap();
    assert!((width - 100_000.0).abs() < 1e-3, "{width}");
}
