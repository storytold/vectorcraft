//! Area type fitting: Auto Size (the frame's height follows the text), Shrink Text to Fit, and
//! overflow reporting.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::{AreaFit, NodeKind, TextKind, TextObject};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use crate::*;

include!("../../../engine/src/tests/support/areafit.rs");

#[test]
fn area_options_set_and_report_the_fit() {
    let mut s = session();
    let id = area(&mut s, 120.0, 30.0, STORY, json!({}));
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let q = s.execute("text.areaOptions", &json!({})).unwrap();
    assert_eq!((q["fit"].as_str(), q["fitMinPercent"].as_f64()), (Some("none"), Some(50.0)));
    assert_eq!((q["overflow"].as_bool(), q["fitScale"].as_f64()), (Some(true), Some(1.0)));
    let n = undo_len(&s);
    let r = s.execute("text.areaOptions", &json!({"fit": "shrinkText", "fitMinPercent": 20})).unwrap();
    assert_eq!(undo_len(&s), n + 1);
    assert_eq!((r["fit"].as_str(), r["fitMinPercent"].as_f64()), (Some("shrinkText"), Some(20.0)));
    assert_eq!(r["overflow"], false, "{r}");
    let f = r["fitScale"].as_f64().unwrap();
    assert!((0.2..1.0).contains(&f), "{f}");
    assert_eq!(text(&s, id).area.fit, AreaFit::ShrinkText { min_percent: 20.0 });
    assert_eq!(text(&s, id).runs[0].style.size, 12.0, "the stored size stays");
    // The minimum alone, refused past its limit and clamped in a saved step; the object form; and bad values.
    assert!(s.execute("text.areaOptions", &json!({"fitMinPercent": 3})).is_err());
    assert_eq!(text(&s, id).area.fit, AreaFit::ShrinkText { min_percent: 20.0 });
    s.replay("text.areaOptions", &json!({"fitMinPercent": 3})).unwrap();
    assert_eq!(text(&s, id).area.fit, AreaFit::ShrinkText { min_percent: 10.0 });
    s.execute("text.areaOptions", &json!({"fit": {"shrinkText": {"minPercent": 95}}})).unwrap();
    assert_eq!(text(&s, id).area.fit, AreaFit::ShrinkText { min_percent: 95.0 });
    assert_eq!(s.execute("text.areaOptions", &json!({})).unwrap()["overflow"], true, "95 % is not enough");
    assert!(s.execute("text.areaOptions", &json!({"fit": "squash"})).is_err());
    assert!(s.execute("text.areaOptions", &json!({"fit": 7})).is_err());
    // The reply's own keys go back in unchanged (the dialog sends everything).
    let q = s.execute("text.areaOptions", &json!({})).unwrap();
    let n = undo_len(&s);
    let again = s.execute("text.areaOptions", &q).unwrap();
    assert_eq!(again, q);
    assert_eq!(undo_len(&s), n, "options that change nothing add no undo step");
    // Undo back to no fit.
    while text(&s, id).area.fit != AreaFit::None {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert!(overflows(&s, id));
}

/// Each option lays the text out once for the reply and the undo step together. The frame in the document is laid out as
/// its options say, the reply is what asking for the options gives afterward, and giving the same options again adds no
/// undo step.
#[test]
fn area_options_lay_the_text_out_once() {
    let options = [
        json!({"columns": 2}),
        json!({"rows": 2, "rowGutter": 6}),
        json!({"inset": 5}),
        json!({"firstBaseline": "capHeight"}),
        json!({"verticalAlign": "center"}),
        json!({"width": 220, "height": 90}),
    ];
    for given in options {
        let mut s = session();
        let id = area(&mut s, 260.0, 120.0, STORY, json!({}));
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        let (before, steps) = (text(&s, id), undo_len(&s));
        let laid = vectorcraft_text::test_fonts::layouts_on_this_thread();
        let reply = s.execute("text.areaOptions", &given).unwrap();
        assert_eq!(vectorcraft_text::test_fonts::layouts_on_this_thread() - laid, 1, "{given}");
        assert_eq!(undo_len(&s), steps + 1, "{given}");
        let after = text(&s, id);
        assert_ne!(after, before, "{given}");
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &after);
        assert_eq!((after.cached_bounds, &after.cached_baselines), (Some(lay.bounds), &lay.baselines()), "{given}");
        assert_eq!(reply, s.execute("text.areaOptions", &json!({})).unwrap(), "{given}");
        assert_eq!(s.execute("text.areaOptions", &given).unwrap(), reply, "{given}");
        assert_eq!(undo_len(&s), steps + 1, "{given}: given again");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(text(&s, id), before, "{given}");
    }
}

/// The reply tells how the text fits after the whole edit: with a thread, whose text flows on into the next frame, and
/// with Auto Size, which sets the height. Several frames change in one undo step.
#[test]
fn area_options_report_threaded_and_automatic_frames_as_the_edit_leaves_them() {
    let mut s = session();
    let a = area(&mut s, 120.0, 40.0, STORY, json!({}));
    let b = s.execute("shape.rectangle", &json!({"x": 300, "y": 40, "width": 200, "height": 100})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a.0, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    let first = text(&s, a).plain_text();
    let reply = s.execute("text.areaOptions", &json!({"ids": [a.0], "height": 60})).unwrap();
    assert!(text(&s, a).plain_text().len() > first.len(), "more of the story fits the taller frame");
    assert_eq!(reply, s.execute("text.areaOptions", &json!({"ids": [a.0]})).unwrap());

    let free = area(&mut s, 120.0, 30.0, STORY, json!({}));
    let other = area(&mut s, 90.0, 30.0, STORY, json!({}));
    let steps = undo_len(&s);
    let reply = s.execute("text.areaOptions", &json!({"ids": [free.0, other.0], "fit": "autoHeight"})).unwrap();
    assert_eq!(undo_len(&s), steps + 1);
    assert_eq!(reply["overflow"], false);
    assert!(frame(&s, free).height() > 30.0 && frame(&s, other).height() > frame(&s, free).height());
    assert_eq!(reply, s.execute("text.areaOptions", &json!({"ids": [free.0]})).unwrap());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((frame(&s, free).height(), frame(&s, other).height()), (30.0, 30.0));
}

#[test]
fn area_options_report_the_effective_minimum_of_a_loaded_frame() {
    let mut s = session();
    let id = area(&mut s, 120.0, 30.0, STORY, json!({}));
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    for (stored, effective) in [(3.0, 10.0), (110.0, 100.0)] {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("area text") };
        t.area.fit = AreaFit::ShrinkText { min_percent: stored };
        let reported = s.execute("text.areaOptions", &json!({})).unwrap();
        assert_eq!(reported["fitMinPercent"], json!(effective));
        assert_eq!(s.execute("text.areaOptions", &reported).unwrap(), reported);
    }
}

#[test]
fn area_options_reject_a_malformed_keep_own_size_without_a_side() {
    let mut s = session();
    let id = area(&mut s, 120.0, 30.0, STORY, json!({}));
    let before = s.doc().unwrap().doc.clone();
    let undo = undo_len(&s);
    for mut params in [json!({"keepOwnSize": "true"}), json!({"keepOwnSize": "true", "inset": 5})] {
        params["id"] = json!(id.0);
        let error = s.execute("text.areaOptions", &params).unwrap_err().to_string();
        assert!(error.contains("`keepOwnSize` must be true or false"), "{error}");
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(undo_len(&s), undo);
    }
}

#[test]
fn inspect_reports_overflow_and_fit_scale() {
    let mut s = session();
    let id = area(&mut s, 120.0, 30.0, STORY, json!({"fit": "shrinkText", "fitMinPercent": 10}));
    s.execute("text.create", &json!({"x": 10, "y": 500, "text": "point"})).unwrap();
    let doc = s.execute("document.inspect", &json!({})).unwrap();
    let kids = doc["layers"][0]["children"].as_array().unwrap();
    let node = kids.iter().find(|k| k["id"] == id.0).unwrap();
    assert_eq!(node["overflow"], false);
    assert_eq!(node["fit"], "shrinkText");
    assert!(node["fitScale"].as_f64().unwrap() < 1.0);
    let point = kids.iter().find(|k| k["id"] != id.0).unwrap();
    assert!(point.get("overflow").is_none() && point.get("fitScale").is_none(), "point type never overflows");
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("text.areaOptions", &json!({"fit": "none"})).unwrap();
    let doc = s.execute("document.inspect", &json!({})).unwrap();
    let node = doc["layers"][0]["children"].as_array().unwrap().iter().find(|k| k["id"] == id.0).unwrap().clone();
    assert_eq!((node["overflow"].as_bool(), node["fitScale"].as_f64(), node["fit"].as_str()), (Some(true), Some(1.0), Some("none")));
}

#[test]
fn auto_height_follows_edits_in_the_same_undo_step() {
    let mut s = session();
    let id = area(&mut s, 200.0, 300.0, "One line", json!({"fit": "autoHeight"}));
    let one = frame(&s, id);
    assert!(one.height() < 30.0, "the frame fits one line: {one:?}");
    assert_eq!((one.x0, one.y0, one.width()), (0.0, 0.0, 200.0), "top and width stay");
    assert!(!overflows(&s, id));
    let n = undo_len(&s);
    s.execute("text.editRange", &json!({"id": id.0, "start": 8, "insert": format!(" {STORY}")})).unwrap();
    assert_eq!(undo_len(&s), n + 1);
    let grown = frame(&s, id);
    assert!(grown.height() > one.height() * 2.0, "{grown:?}");
    assert!(!overflows(&s, id), "the grown frame holds the text");
    // Tight: a point less overflows.
    let mut t = text(&s, id);
    t.area.fit = AreaFit::None;
    t.kind = TextKind::Area {
        frame: craft_geom::PathData::from_bezpath(&craft_geom::Shape::to_path(&Rect::new(0.0, 0.0, 200.0, grown.height() - 1.0), 0.1)),
    };
    assert!(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).overflow);
    // Character changes resize it too.
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 0, "end": 3, "size": 40})).unwrap();
    assert!(frame(&s, id).height() > grown.height());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(frame(&s, id), grown);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(frame(&s, id), one, "one undo restores the text and the frame");
    assert_eq!(text(&s, id).plain_text(), "One line");
}

#[test]
fn auto_height_follows_typing_with_the_type_tool() {
    let mut s = session();
    s.prefs.auto_size_area_type = true;
    // An empty frame (no placeholder text), so its first height is one line.
    s.prefs.placeholder_text = false;
    let v = ViewInfo::default();
    s.select_tool("type", v).unwrap();
    for (kind, (x, y)) in [(PointerKind::Down, (100.0, 100.0)), (PointerKind::Drag, (300.0, 400.0)), (PointerKind::Up, (300.0, 400.0))] {
        s.pointer(&PointerEvent::new(kind, x, y), v).unwrap();
    }
    let id = s.doc().unwrap().selection.objects[0];
    assert_eq!(text(&s, id).area.fit, AreaFit::AutoHeight, "the preference gives new area type Auto Size");
    let empty = frame(&s, id);
    assert!(empty.height() < 30.0, "{empty:?}");
    let n = undo_len(&s);
    for word in STORY.split_inclusive(' ') {
        s.tool_text(word, v).unwrap();
    }
    s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
    assert_eq!(text(&s, id).plain_text(), STORY);
    assert_eq!(undo_len(&s), n + 1, "one typing step");
    let typed = frame(&s, id);
    assert!(typed.height() > empty.height() * 2.0, "{typed:?}");
    assert!(!overflows(&s, id));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(frame(&s, id), empty);
    assert_eq!(text(&s, id).plain_text(), "");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(frame(&s, id), typed);
}

#[test]
fn auto_height_in_columns_and_by_hand() {
    let mut s = session();
    let id = area(&mut s, 300.0, 400.0, &STORY.repeat(3), json!({"fit": "autoHeight"}));
    let one = frame(&s, id).height();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    // Height is ignored while Auto Size is on.
    let r = s.execute("text.areaOptions", &json!({"columns": 2, "gutter": 12, "height": 500})).unwrap();
    let two = r["height"].as_f64().unwrap();
    assert!(two < 500.0 && two > one * 0.5, "{one} → {two}");
    assert_eq!(r["overflow"], false);
    assert_eq!(r["fit"], "autoHeight");
    // The least height the two columns fit: a point less overflows, and both columns are used.
    let mut t = text(&s, id);
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    assert!(lay.glyphs.iter().any(|g| g.origin.x > 160.0), "text flows into the second column");
    t.area.fit = AreaFit::None;
    t.kind = TextKind::Area { frame: craft_geom::PathData::from_bezpath(&craft_geom::Shape::to_path(&Rect::new(0.0, 0.0, 300.0, two - 1.0), 0.1)) };
    assert!(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).overflow);
    // Dragging the bottom edge sets the height by hand: Auto Size goes off.
    let b = frame(&s, id);
    s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": [[0, 2], [0, 3]], "dx": 0, "dy": 50})).unwrap();
    assert_eq!(text(&s, id).area.fit, AreaFit::None);
    assert!((frame(&s, id).height() - (b.height() + 50.0)).abs() < 1e-6);
    s.execute("edit.undo", &json!({})).unwrap();
    // A new width keeps it: the height follows the reflow.
    s.execute("text.reshapeArea", &json!({"id": id.0, "anchors": [[0, 1], [0, 2]], "dx": 100, "dy": 0})).unwrap();
    assert_eq!(text(&s, id).area.fit, AreaFit::AutoHeight);
    assert!(frame(&s, id).height() < b.height());
    // Point type has no frame to size.
    let p = s.execute("text.create", &json!({"x": 10, "y": 10, "text": "x"})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [p]})).unwrap();
    assert!(s.execute("text.areaOptions", &json!({"fit": "autoHeight"})).is_err(), "point type has no area options");
}

#[test]
fn shrink_text_round_trips_through_the_native_format() {
    let mut s = session();
    let id = area(&mut s, 120.0, 30.0, STORY, json!({"fit": "shrinkText", "fitMinPercent": 35}));
    let doc = s.doc().unwrap().doc.clone();
    let bytes = vectorcraft_format::save(&doc, false);
    let back = vectorcraft_format::load(&bytes).unwrap();
    let NodeKind::Text(t) = &back.node(id).unwrap().kind else { panic!() };
    assert_eq!(t.area.fit, AreaFit::ShrinkText { min_percent: 35.0 });
}

#[test]
fn auto_height_follows_the_leading_model_and_character_alignment() {
    let mut s = session();
    let id = area(&mut s, 200.0, 300.0, STORY, json!({"fit": "autoHeight"}));
    let roman = frame(&s, id);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    // Top-to-Top leading: the first line moves up to touch the frame, the frame follows.
    s.execute("text.setFormat", &json!({"leadingModel": "emBoxTop"})).unwrap();
    let em = frame(&s, id);
    assert_ne!(em.height(), roman.height());
    assert!(!overflows(&s, id), "the frame holds the text under emBoxTop");
    // Mixed sizes aligned on the em box centre still fit exactly.
    s.execute("text.setRangeStyle", &json!({"id": id.0, "start": 0, "end": 3, "size": 30})).unwrap();
    s.execute("text.setFormat", &json!({"charAlign": "emBoxCenter"})).unwrap();
    let mixed = frame(&s, id);
    assert!(mixed.height() > em.height());
    assert!(!overflows(&s, id));
    let mut t = text(&s, id);
    t.area.fit = AreaFit::None;
    t.kind = TextKind::Area {
        frame: craft_geom::PathData::from_bezpath(&craft_geom::Shape::to_path(&Rect::new(0.0, 0.0, 200.0, mixed.height() - 1.0), 0.1)),
    };
    assert!(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).overflow, "tight");
}

/// #1471: the commands that make type or change what it holds say which text no longer fits, so
/// the call that pushed it out of its frame doesn't read as plain success.
#[test]
fn making_and_restyling_type_reports_its_overflow() {
    let mut s = session();
    // A headline in a frame lower than its line draws nothing.
    let low = s.execute("text.create", &json!({"x": 0, "y": 20, "text": "NEON DRIVE", "size": 60, "area": {"width": 400, "height": 60}})).unwrap();
    assert_eq!(low["overflow"], json!([low["id"]]), "{low}");
    // One that fits says nothing, nor does point type.
    let fits = s.execute("text.create", &json!({"x": 0, "y": 200, "text": "NEON DRIVE", "size": 60, "area": {"width": 400, "height": 90}})).unwrap();
    assert!(fits.get("overflow").is_none(), "{fits}");
    let point = s.execute("text.create", &json!({"x": 0, "y": 400, "text": "NEON DRIVE", "size": 60})).unwrap();
    assert!(point.get("overflow").is_none(), "{point}");
    // Growing the type pushes it out; of the two restyled, only the area type is named.
    let ids = json!([fits["id"], point["id"]]);
    let grown = s.execute("text.setStyle", &json!({"ids": ids, "size": 96})).unwrap();
    assert_eq!((&grown["ids"], &grown["overflow"]), (&ids, &json!([fits["id"]])), "{grown}");
    let back = s.execute("text.setStyle", &json!({"ids": ids, "size": 60})).unwrap();
    assert!(back.get("overflow").is_none(), "{back}");
    // More words than the frame holds.
    let long = s.execute("text.setText", &json!({"id": fits["id"], "text": STORY})).unwrap();
    assert_eq!(long["overflow"], json!([fits["id"]]), "{long}");
    // Type flowed into a path too small for it.
    let frame = s.execute("shape.rectangle", &json!({"x": 500, "y": 300, "width": 60, "height": 20})).unwrap();
    let inside = s.execute("text.createInPath", &json!({"path": frame["id"], "mode": "area", "text": STORY, "size": 12, "fit": "none"})).unwrap();
    assert_eq!(inside["overflow"], json!([inside["id"]]), "{inside}");
}

/// The formats whose exports draw type.
const DRAWING_FORMATS: [&str; 9] = ["pdf", "eps", "svg", "png", "jpg", "tiff", "emf", "wmf", "hpgl"];

/// The warnings of `document.export {format, …options}` about type that doesn't fit its frame.
fn export_overflow(s: &mut Session, format: &str, options: Value) -> Vec<String> {
    let mut p = json!({ "format": format });
    if let (Some(p), Some(o)) = (p.as_object_mut(), options.as_object()) {
        p.extend(o.clone());
    }
    let v = s.execute("document.export", &p).unwrap();
    let over = |w: &&str| w.contains("fit its frame") || w.contains("fit their frames");
    v["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).filter(over).map(str::to_string).collect()
}

#[test]
fn exports_that_draw_type_name_the_type_that_does_not_fit() {
    let mut s = session();
    let id = area(&mut s, 100.0, 20.0, "Ab\nCd\nEf\nGh", json!({}));
    assert!(overflows(&s, id));
    let one = format!("1 text object doesn't fit its frame: the text past the end of the frame isn't drawn in the export (id {})", id.0);
    for format in DRAWING_FORMATS {
        assert_eq!(export_overflow(&mut s, format, json!({})), [one.as_str()], "{format}");
    }
    // A .ai file carries the whole text in its editing data.
    assert_eq!(export_overflow(&mut s, "ai", json!({})), Vec::<String>::new());
    // A frame that holds its text, or a hidden object, leaves nothing out.
    s.execute("text.areaOptions", &json!({"ids": [id.0], "height": 150})).unwrap();
    for format in DRAWING_FORMATS {
        assert_eq!(export_overflow(&mut s, format, json!({})), Vec::<String>::new(), "{format}");
    }
    s.execute("text.areaOptions", &json!({"ids": [id.0], "height": 20})).unwrap();
    s.execute("object.setProps", &json!({"ids": [id.0], "visible": false})).unwrap();
    // The type is hidden, so a rectangle gives the EPS of the visible art something to export.
    s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 50, "height": 50})).unwrap();
    for format in DRAWING_FORMATS {
        assert_eq!(export_overflow(&mut s, format, json!({})), Vec::<String>::new(), "{format}");
    }
}

/// An export names every id of a few objects, and the first 20 of more with how many there are besides.
#[test]
fn an_export_counts_the_type_that_does_not_fit_past_twenty() {
    let mut s = session();
    let mut ids: Vec<String> = vec![];
    for (count, end) in [(2, ""), (22, " and 2 more")] {
        ids.extend((ids.len()..count).map(|_| area(&mut s, 100.0, 20.0, "Ab\nCd\nEf\nGh", json!({})).0.to_string()));
        let named = ids[..count.min(20)].join(", ");
        let many =
            format!("{count} text objects don't fit their frames: the text past the end of each frame isn't drawn in the export (ids {named}{end})");
        assert_eq!(export_overflow(&mut s, "svg", json!({})), [many]);
    }
}

/// The clipboard's SVG names copied type that doesn't fit its frame, as an SVG export does. Copy's
/// formats name it once, and type that fits gives no warning.
#[test]
fn the_clipboard_svg_names_the_type_that_does_not_fit() {
    let mut s = session();
    let id = area(&mut s, 100.0, 20.0, "Ab\nCd\nEf\nGh", json!({}));
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let exported = export_overflow(&mut s, "svg", json!({}));
    assert_eq!(exported.len(), 1, "{exported:?}");
    let copied = s.execute("clipboard.exportSvg", &json!({})).unwrap();
    assert_eq!(copied["warnings"], json!(exported));
    assert_eq!(copied["svg"].as_str(), s.clipboard_svg().as_deref());
    // The SVG and the PNG give the same warning.
    let (flavours, notes) = s.clipboard.flavours_with_warnings(true, false, false);
    assert!(flavours.iter().any(|f| f.mime == "image/svg+xml"), "Copy offers the SVG");
    assert_eq!(notes.iter().filter(|n| **n == exported[0]).count(), 1, "{notes:?}");

    s.execute("text.areaOptions", &json!({"ids": [id.0], "height": 150})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    assert_eq!(s.execute("clipboard.exportSvg", &json!({})).unwrap()["warnings"], json!([]));
}

#[test]
fn exports_name_only_the_type_on_the_artboards_and_layers_they_draw() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 2})).unwrap();
    let r = s.doc().unwrap().doc.artboards[1].rect;
    let at = json!({"x": r.x0 + 10.0, "y": r.y0 + 10.0, "text": "Ab\nCd\nEf\nGh", "size": 12, "area": {"width": 100, "height": 20}});
    let v = s.execute("text.create", &at).unwrap();
    assert_eq!(v["overflow"], json!([v["id"]]), "{v}");
    for (format, first, second) in [
        ("pdf", json!({"range": "1"}), json!({"range": "2"})),
        ("eps", json!({"useArtboards": true, "range": "1"}), json!({"useArtboards": true, "range": "2"})),
        ("svg", json!({"range": "1"}), json!({"range": "2"})),
        ("png", json!({"artboard": 0}), json!({"artboard": 1})),
        ("emf", json!({"artboard": 0}), json!({"artboard": 1})),
    ] {
        assert_eq!(export_overflow(&mut s, format, first), Vec::<String>::new(), "{format}");
        assert_eq!(export_overflow(&mut s, format, second).len(), 1, "{format}");
    }
    // An EPS of the visible art and an SVG of the whole document hold it too.
    assert_eq!(export_overflow(&mut s, "eps", json!({})).len(), 1);
    assert_eq!(export_overflow(&mut s, "svg", json!({})).len(), 1);
    // On a layer that doesn't print: a PDF leaves it out unless asked to keep it; a PNG draws it.
    let layer = s.doc().unwrap().doc.layers[0].id;
    s.execute("layer.setProps", &json!({"id": layer.0, "printable": false})).unwrap();
    assert_eq!(export_overflow(&mut s, "pdf", json!({"range": "2"})), Vec::<String>::new());
    assert_eq!(export_overflow(&mut s, "pdf", json!({"range": "2", "includeNonPrinting": true})).len(), 1);
    assert_eq!(export_overflow(&mut s, "png", json!({"artboard": 1})).len(), 1);
}
