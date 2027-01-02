//! Dynamic Text's Block for area type: `type.dynamicText`, Area Type Options › Block and the refit
//! after edits.

use serde_json::{Value, json};
use vectorcraft_doc::{AreaFit, NodeId, NodeKind, TextKind, TextObject};

use crate::Session;

include!("../../tests/support/cmd/typecmd/block_tests.rs");

/// The size of the character at `byte`.
fn size_at(t: &TextObject, byte: usize) -> f64 {
    super::block::size_at(&t.runs, byte)
}

/// Every typed line is one laid-out line whose width is within one 0.1 pt size step of its room.
fn assert_block(t: &TextObject) {
    let typed: Vec<usize> = std::iter::once(0).chain(t.plain_text().match_indices(['\n', '\u{2028}']).map(|(i, c)| i + c.len())).collect();
    let laid = lines(t);
    assert_eq!(laid.iter().map(|l| l.0).collect::<Vec<_>>(), typed, "one laid-out line per typed line: {laid:?}");
    for &(start, width, room) in &laid {
        let size = size_at(t, start);
        if width <= 1e-9 || size >= 1296.0 - 1e-9 || size <= 0.1 + 1e-9 {
            continue;
        }
        assert!(width <= room + 0.01, "line at {start} is wider than its room: {width} > {room}");
        assert!(width >= room * (size - 0.1) / size - 0.01, "line at {start} at {size} pt is short of its room: {width} < {room}");
    }
}

#[test]
fn block_sets_each_typed_line_to_the_frame_width_by_its_size() {
    let mut s = session();
    let id = area(&mut s, 300.0, 400.0, "BIG\na much longer second line\nmid one");
    let n = undo_len(&s);
    let r = s.execute("type.dynamicText", &json!({})).unwrap();
    assert_eq!(r, json!({"on": true, "ids": [id], "fitScale": 1.0, "wordGap": 100.0, "lineGap": 0.0}));
    assert_eq!(undo_len(&s), n + 1, "one undo step");
    let t = text(&s, id);
    assert!(t.dynamic_text);
    assert_eq!(t.area.fit, AreaFit::None);
    assert_block(&t);
    let (big, long, mid) = (size_at(&t, 0), size_at(&t, 4), size_at(&t, 31));
    assert!(big > mid && mid > long, "a shorter line is set larger: {big} {mid} {long}");
    for size in [big, long, mid] {
        assert!(((size * 10.0).round() - size * 10.0).abs() < 1e-6, "{size} is a whole number of tenths");
    }
    // Each character's leading is its size (line gap 0).
    assert_eq!(t.runs.len(), 3, "{:?}", t.runs);
    assert!(t.runs.iter().all(|r| r.style.leading == Some(r.style.size)), "{:?}", t.runs);
    // Inspect reports it.
    let doc = s.execute("document.inspect", &json!({})).unwrap();
    let node = doc["layers"][0]["children"].as_array().unwrap().iter().find(|k| k["id"] == id).unwrap().clone();
    assert_eq!((node["dynamicText"].as_bool(), node["fit"].as_str()), (Some(true), Some("block")));
}

#[test]
fn block_keeps_the_proportions_inside_a_line_and_fits_again_after_edits() {
    let mut s = session();
    let id = area(&mut s, 300.0, 400.0, "one two three\nfour");
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 3, "size": 24})).unwrap();
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let t = text(&s, id);
    assert_block(&t);
    let ratio = size_at(&t, 0) / size_at(&t, 4);
    assert!((ratio - 2.0).abs() < 0.02, "the first word stays twice the size of the rest: {ratio}");
    let four = size_at(&t, 14);
    // Typing into the first line makes it smaller, in the edit's own undo step; the second line stays.
    let first = size_at(&t, 4);
    let n = undo_len(&s);
    s.execute("text.editRange", &json!({"id": id, "start": 13, "end": 13, "insert": " and more words"})).unwrap();
    assert_eq!(undo_len(&s), n + 1);
    let t = text(&s, id);
    assert_block(&t);
    assert!(size_at(&t, 4) < first, "{} < {first}", size_at(&t, 4));
    assert_eq!(size_at(&t, t.plain_text().find("four").unwrap()), four);
    // A narrower frame sets every line smaller.
    s.execute("text.areaOptions", &json!({"width": 150})).unwrap();
    let narrow = text(&s, id);
    assert_block(&narrow);
    let f = size_at(&narrow, narrow.plain_text().find("four").unwrap()) / four;
    assert!((f - 0.5).abs() < 0.02, "half the width, half the size: {f}");
    // Undo brings the wider frame's sizes back.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(text(&s, id).runs, t.runs);
}

#[test]
fn gaps_set_word_spacing_and_leading() {
    let mut s = session();
    let id = area(&mut s, 300.0, 400.0, "two words\nthree more words");
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let plain = text(&s, id);
    let r = s.execute("type.dynamicText", &json!({"wordGap": 300, "lineGap": 6})).unwrap();
    assert_eq!((r["on"].as_bool(), r["wordGap"].as_f64(), r["lineGap"].as_f64()), (Some(true), Some(300.0), Some(6.0)));
    let t = text(&s, id);
    assert!(t.dynamic_text);
    assert_eq!((t.area.word_gap, t.area.line_gap), (300.0, 6.0));
    // The layout uses the gap as the Desired word spacing; the paragraph keeps its own.
    assert_eq!(t.para_at(0).justification.word_spacing, [80.0, 100.0, 133.0]);
    assert_eq!(t.layout_justification(t.para_at(0)).word_spacing, [80.0, 300.0, 300.0]);
    assert_eq!(t.plain_text(), "two words\nthree more words", "the runs hold the text");
    assert_eq!(t.runs.len(), 2, "{:?}", t.runs);
    assert!(t.runs.iter().all(|r| (r.style.leading.unwrap() - r.style.size - 6.0).abs() < 1e-9), "{:?}", t.runs);
    assert_block(&t);
    assert!(size_at(&t, 0) < size_at(&plain, 0), "wider word spaces leave the letters less room");
    // (own, used by the layout) word spacing of the first paragraph.
    let spacing = |s: &Session| {
        let t = text(s, id);
        (t.para_at(0).justification.word_spacing, t.layout_justification(t.para_at(0)).word_spacing)
    };
    // Minimum and Maximum move out only as far as the current gap needs, and the paragraph's own
    // values apply again when Block is off.
    s.execute("type.dynamicText", &json!({"wordGap": 1000})).unwrap();
    assert_eq!(spacing(&s), ([80.0, 100.0, 133.0], [80.0, 1000.0, 1000.0]));
    s.execute("type.dynamicText", &json!({"wordGap": 100})).unwrap();
    assert_eq!(spacing(&s), ([80.0, 100.0, 133.0], [80.0, 100.0, 133.0]));
    s.execute("type.dynamicText", &json!({"wordGap": 0})).unwrap();
    assert_eq!(spacing(&s), ([80.0, 100.0, 133.0], [0.0, 0.0, 133.0]));
    s.execute("type.dynamicText", &json!({"on": false})).unwrap();
    assert_eq!(spacing(&s), ([80.0, 100.0, 133.0], [80.0, 100.0, 133.0]));
    // A paragraph's own values, outside the default range and equal to Desired too, stay through
    // gap changes and refits after edits.
    s.execute("text.setFormat", &json!({"wordSpacing": [20, 20, 150]})).unwrap();
    s.execute("type.dynamicText", &json!({"on": true, "wordGap": 20})).unwrap();
    assert_eq!(spacing(&s), ([20.0, 20.0, 150.0], [20.0, 20.0, 150.0]));
    s.execute("type.dynamicText", &json!({"wordGap": 1000})).unwrap();
    assert_eq!(spacing(&s), ([20.0, 20.0, 150.0], [20.0, 1000.0, 1000.0]));
    s.execute("type.dynamicText", &json!({"wordGap": 100})).unwrap();
    s.execute("text.editRange", &json!({"id": id, "start": 0, "end": 0, "insert": "a "})).unwrap();
    assert_eq!(spacing(&s), ([20.0, 20.0, 150.0], [20.0, 100.0, 150.0]));
    s.execute("type.dynamicText", &json!({"on": false})).unwrap();
    assert_eq!(spacing(&s), ([20.0, 20.0, 150.0], [20.0, 20.0, 150.0]));
    // A gap alone on a frame without Block turns it on.
    let other = area(&mut s, 200.0, 200.0, "x y");
    let r = s.execute("type.dynamicText", &json!({"lineGap": -2})).unwrap();
    assert_eq!(r["on"], true);
    let t = text(&s, other);
    assert!(t.dynamic_text);
    assert_eq!((t.area.word_gap, t.area.line_gap), (100.0, -2.0));
}

#[test]
fn area_type_options_offer_block_with_its_gaps() {
    let mut s = session();
    let id = area(&mut s, 300.0, 400.0, "Fit me\nand me too");
    let q = s.execute("text.areaOptions", &json!({})).unwrap();
    assert_eq!((q["wordGap"].as_f64(), q["lineGap"].as_f64()), (Some(100.0), Some(0.0)));
    // Gaps alone are kept for Block, without turning it on or changing the text.
    let (n, runs) = (undo_len(&s), text(&s, id).runs);
    s.execute("text.areaOptions", &json!({"wordGap": 200})).unwrap();
    let t = text(&s, id);
    assert_eq!((undo_len(&s), t.dynamic_text, t.area.word_gap), (n + 1, false, 200.0));
    assert_eq!(t.runs, runs);
    let r = s.execute("text.areaOptions", &json!({"fit": "block", "lineGap": 4})).unwrap();
    assert_eq!((r["fit"].as_str(), r["wordGap"].as_f64(), r["lineGap"].as_f64()), (Some("block"), Some(200.0), Some(4.0)));
    assert!(text(&s, id).dynamic_text);
    assert_block(&text(&s, id));
    // The reply passed back (as the dialog does) changes nothing; naming Block again keeps the gaps.
    let n = undo_len(&s);
    assert_eq!(s.execute("text.areaOptions", &r).unwrap(), r);
    s.execute("text.areaOptions", &json!({"fit": "block"})).unwrap();
    assert_eq!(undo_len(&s), n);
    s.execute("text.areaOptions", &json!({"lineGap": 2})).unwrap();
    let t = text(&s, id);
    assert_eq!((t.dynamic_text, t.area.word_gap, t.area.line_gap), (true, 200.0, 2.0));
    assert!(s.execute("text.areaOptions", &json!({"lineGap": 5000})).is_err());
    assert!(s.execute("text.areaOptions", &json!({"wordGap": 2000})).is_err());
    assert!(s.execute("text.areaOptions", &json!({"wordGap": "wide"})).is_err());
    assert!(s.execute("text.areaOptions", &json!({"fit": "squash"})).unwrap_err().to_string().contains("shrinkText|block"));
    // Shrink Text to Fit replaces Block, keeping the sizes.
    let runs = text(&s, id).runs;
    s.execute("text.areaOptions", &json!({"fit": "shrinkText"})).unwrap();
    let t = text(&s, id);
    assert!(!t.dynamic_text);
    assert_eq!(t.runs, runs);
    // Block replaces Shrink Text to Fit and Auto Size.
    s.execute("text.areaOptions", &json!({"fit": "block"})).unwrap();
    assert_eq!(text(&s, id).area.fit, AreaFit::None);
    // New area type can start with it.
    let made = s
        .execute(
            "text.create",
            &json!({"x": 10, "y": 300, "size": 12, "area": {"width": 200, "height": 200, "fit": "block", "wordGap": 150}, "text": "made"}),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    let t = text(&s, made);
    assert_eq!((t.dynamic_text, t.area.word_gap, t.area.line_gap), (true, 150.0, 0.0));
    assert_block(&t);
}

#[test]
fn edge_cases_fit_without_failing() {
    let mut s = session();
    // Empty text, an empty line and a line of spaces keep their sizes.
    let empty = area(&mut s, 300.0, 400.0, "");
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    assert_eq!(size_at(&text(&s, empty), 0), 12.0);
    let gaps = area(&mut s, 300.0, 400.0, "top\n\n   \nbottom line");
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let t = text(&s, gaps);
    assert_eq!((size_at(&t, 4), size_at(&t, 5)), (12.0, 12.0));
    assert_block(&t);
    // One word.
    let word = area(&mut s, 300.0, 400.0, "Word");
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    assert_block(&text(&s, word));
    // A wide frame stops at 1,296 pt; a very long line in a narrow frame stops at 0.1 pt and wraps.
    let wide = area(&mut s, 100_000.0, 400.0, "i");
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    assert_eq!(size_at(&text(&s, wide), 0), 1296.0);
    let narrow = area(&mut s, 1.0, 400.0, &"long words ".repeat(40));
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let t = text(&s, narrow);
    assert_eq!(size_at(&t, 0), 0.1);
    assert!(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).overflow, "at 0.1 pt the line still does not fit");
    // A frame inset so far that it has no width keeps the sizes.
    let inset = area(&mut s, 50.0, 400.0, "Inset");
    s.execute("text.areaOptions", &json!({"inset": 30})).unwrap();
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    assert_eq!(size_at(&text(&s, inset), 0), 12.0);
}

#[test]
fn block_fits_columns_lists_vertical_and_right_to_left_type() {
    let mut s = session();
    // Two columns: each line is set to a column's width.
    let cols = area(&mut s, 400.0, 600.0, "left column\nsecond");
    s.execute("text.areaOptions", &json!({"columns": 2, "gutter": 20})).unwrap();
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let t = text(&s, cols);
    assert_block(&t);
    assert_eq!(lines(&t).len(), 2, "{:?}", lines(&t));
    assert!(lines(&t).iter().all(|l| (l.2 - 190.0).abs() < 1e-6), "{:?}", lines(&t));
    // A bulleted list: each item stays one line, the marker and its tab taking their room before
    // the text (the room the layout reports takes in the marker's too).
    let list = area(&mut s, 300.0, 400.0, "first item\nsecond item here");
    s.execute("text.setFormat", &json!({"list": "bullet"})).unwrap();
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let t = text(&s, list);
    let laid = lines(&t);
    assert_eq!(laid.iter().map(|l| l.0).collect::<Vec<_>>(), vec![0, 11], "{laid:?}");
    assert!(laid.iter().all(|l| l.1 <= l.2), "{laid:?}");
    assert!(size_at(&t, 0) > size_at(&t, 11), "the shorter item is larger");
    // Right-to-left text.
    let rtl = area(&mut s, 300.0, 400.0, "שלום עולם\nטקסט ארוך יותר בשורה");
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    assert_block(&text(&s, rtl));
    // Vertical type: each column of text is set to the frame's height.
    let v = s
        .execute(
            "text.create",
            &json!({"x": 40, "y": 40, "size": 12, "vertical": true, "area": {"width": 300, "height": 200}, "text": "縦書き\nもっと長い縦書きの行"}),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    s.execute("select.set", &json!({"ids": [v]})).unwrap();
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let t = text(&s, v);
    assert!(t.vertical);
    assert_block(&t);
    assert_eq!(lines(&t).len(), 2, "{:?}", lines(&t));
    assert!(lines(&t).iter().all(|l| (l.2 - 200.0).abs() < 1e-6), "{:?}", lines(&t));
}

/// Where the first glyph of the laid-out line starting at byte `start` is in the document.
fn line_start(t: &TextObject, start: usize) -> craft_geom::Point {
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let l = lay.lines.iter().find(|l| l.start == start).expect("a line starts there");
    t.xf * lay.glyphs[l.glyph_start].origin
}

#[test]
fn point_type_becomes_area_type_with_block_at_its_widest_line() {
    for justify in ["left", "center", "right"] {
        let mut s = session();
        let id = point(&mut s, "Short\nA much longer line", json!({}));
        s.execute("text.setStyle", &json!({"ids": [id], "justify": justify})).unwrap();
        let before = line_start(&text(&s, id), 6);
        let n = undo_len(&s);
        let r = s.execute("type.dynamicText", &json!({})).unwrap();
        assert_eq!((r["on"].clone(), r["ids"].clone()), (json!(true), json!([id])));
        assert_eq!((r["wordGap"].clone(), r["lineGap"].clone()), (json!(100.0), json!(0.0)), "the reply gives the new frame's gaps");
        assert_eq!(undo_len(&s), n + 1, "{justify}: one undo step");
        assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Dynamic Text");
        let t = text(&s, id);
        assert!(t.dynamic_text && matches!(t.kind, TextKind::Area { .. }), "{justify}");
        assert_eq!(t.area.fit, AreaFit::None);
        assert_block(&t);
        assert_eq!(size_at(&t, 6), 12.0, "{justify}: the widest line keeps its size");
        assert!(size_at(&t, 0) > 24.0, "{justify}: the short line grows to the frame's width: {}", size_at(&t, 0));
        // Across, the widest line stays where it was; the short line above it grew, so it moved down.
        let after = line_start(&t, 6);
        assert!((after.x - before.x).abs() < 0.05, "{justify}: the widest line stays where it was across: {before:?} → {after:?}");
        assert!(after.y > before.y + 12.0, "{justify}");
        assert!(!vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).overflow, "{justify}: the frame holds every line");
        // Edits fit it again as area type; undo brings the point type back as it was.
        s.execute("edit.undo", &json!({})).unwrap();
        let back = text(&s, id);
        assert!(matches!(back.kind, TextKind::Point) && !back.dynamic_text && size_at(&back, 0) == 12.0, "{justify}");
    }
}

#[test]
fn point_type_with_gaps_indents_and_vertical_type_turns_into_block() {
    let mut s = session();
    // The gaps apply to the frame point type becomes.
    let id = point(&mut s, "one\ntwo words here", json!({}));
    let r = s.execute("type.dynamicText", &json!({"wordGap": 300, "lineGap": 4})).unwrap();
    assert_eq!((r["wordGap"].clone(), r["lineGap"].clone()), (json!(300.0), json!(4.0)));
    let t = text(&s, id);
    assert!(t.dynamic_text && (t.area.word_gap, t.area.line_gap) == (300.0, 4.0));
    assert_block(&t);
    assert!(!vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).overflow);
    // Indents: the frame takes them in, so the widest line keeps its size.
    let id = point(&mut s, "Tiny\nThe widest line of all", json!({"y": 300}));
    s.execute("text.setFormat", &json!({"ids": [id], "leftIndent": 20, "firstLineIndent": 10})).unwrap();
    let before = line_start(&text(&s, id), 5);
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let t = text(&s, id);
    assert_block(&t);
    assert_eq!(size_at(&t, 5), 12.0);
    assert!((line_start(&t, 5).x - before.x).abs() < 0.05, "{before:?} → {:?}", line_start(&t, 5));
    // A nested list item: the frame takes in the level's indent too.
    let id = point(&mut s, "Tiny\nThe widest item of all", json!({"y": 200}));
    s.execute("text.setFormat", &json!({"ids": [id], "list": "bullet", "listLevel": 3})).unwrap();
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let t = text(&s, id);
    assert_eq!(size_at(&t, 5), 12.0, "nested list");
    assert!(size_at(&t, 0) > 12.0);
    assert!(!vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).overflow);
    // Mixed alignments: the widest line keeps its size and its place.
    let id = point(&mut s, "Left\nThe widest line, right aligned", json!({"y": 400}));
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    if let Some(NodeKind::Text(t)) = doc.node_mut(NodeId(id)).map(|n| &mut n.kind) {
        let right = vectorcraft_doc::ParaStyle { justify: vectorcraft_doc::Justify::Right, ..t.para.clone() };
        t.set_paragraph_styles(vec![t.para.clone(), right]);
    }
    let before = line_start(&text(&s, id), 5);
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let t = text(&s, id);
    assert_eq!(size_at(&t, 5), 12.0, "mixed alignments");
    assert!((line_start(&t, 5).x - before.x).abs() < 0.05, "{before:?} → {:?}", line_start(&t, 5));
    // A right-to-left list, whose indents the layout mirrors.
    let id = point(&mut s, "קצר\nשורה ארוכה בהרבה מהראשונה", json!({"y": 450}));
    s.execute("text.setFormat", &json!({"ids": [id], "list": "bullet", "rightIndent": 9})).unwrap();
    let widest = "קצר\n".len();
    let before = line_start(&text(&s, id), widest);
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let t = text(&s, id);
    assert_eq!(size_at(&t, widest), 12.0, "right-to-left list");
    assert!((line_start(&t, widest).x - before.x).abs() < 0.05, "{before:?} → {:?}", line_start(&t, widest));
    // Point type that was area type with its own options: the new frame takes the defaults but the
    // gaps.
    let id = point(&mut s, "Was\nonce a frame of two columns", json!({"y": 500}));
    s.execute("type.convertToAreaType", &json!({"ids": [id]})).unwrap();
    s.execute(
        "text.areaOptions",
        &json!({"columns": 2, "gutter": 12, "inset": 6, "verticalAlign": "bottom", "firstBaselineMin": 40, "wordGap": 150}),
    )
    .unwrap();
    s.execute("type.convertToPointType", &json!({"ids": [id]})).unwrap();
    let before = line_start(&text(&s, id), 4);
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let t = text(&s, id);
    let first_baseline_measure = vectorcraft_doc::FirstBaselineMeasure::Letters;
    let defaults = vectorcraft_doc::AreaOptions { first_baseline_measure, word_gap: 150.0, ..Default::default() };
    assert_eq!(t.area, defaults);
    assert_eq!(size_at(&t, 4), 12.0, "options from an earlier frame");
    assert!((line_start(&t, 4).x - before.x).abs() < 0.05, "{before:?} → {:?}", line_start(&t, 4));
    assert!(!vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).overflow);
    // Vertical type: the frame is as tall as the longest column and grows to the left.
    let id = point(&mut s, "縦書き\nもっと長い縦書きの行", json!({"x": 600, "y": 40, "vertical": true}));
    let before = line_start(&text(&s, id), "縦書き\n".len());
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let t = text(&s, id);
    assert!(t.vertical && t.dynamic_text && matches!(t.kind, TextKind::Area { .. }));
    assert_block(&t);
    assert_eq!(size_at(&t, "縦書き\n".len()), 12.0);
    let after = line_start(&t, "縦書き\n".len());
    assert!((after.y - before.y).abs() < 0.05, "the longest column stays where it was down the page: {before:?} → {after:?}");
    assert!(after.x < before.x - 12.0, "the short column before it grew, so it moved left: {before:?} → {after:?}");
    assert!(!vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).overflow);
}

/// Block keeps point type that ends in typed spaces where it was drawn: its frame holds the line
/// without the spaces, as the room it needs is measured, also with a word gap other than 100%.
/// Negative tracking with no spaces after it keeps the line where it is aligned, too. With another
/// word gap the line's width changes, so its center or right end is what stays.
#[test]
fn point_type_that_ends_in_spaces_turns_into_block_where_it_was() {
    // The widest line is the last one.
    let kept = |t: &TextObject, align: &str| {
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let l = lay.lines.last().expect("a line");
        let (x0, x1) = ((t.xf * craft_geom::Point::new(l.x0, l.baseline)).x, (t.xf * craft_geom::Point::new(l.x1, l.baseline)).x);
        if align == "center" { (x0 + x1) / 2.0 } else { x1 }
    };
    let cases = [
        ("Zorbin    ", 0, "center", 100),
        ("Zorbin    ", 0, "right", 100),
        ("Zorbin  ", -100, "center", 100),
        ("Zorbin", -100, "center", 100),
        ("Zorbin", -100, "right", 100),
        ("An owl    ", 0, "center", 50),
        ("An owl    ", 0, "right", 50),
        ("An owl    ", 0, "center", 200),
        ("An owl    ", 0, "right", 200),
        ("Ab\nAn owl    ", 0, "center", 200),
        ("Ab\nAn owl    ", 0, "right", 50),
    ];
    for (words, tracking, align, gap) in cases {
        let case = format!("{words:?} {align} at tracking {tracking}, word gap {gap}");
        let mut s = session();
        let id = point(&mut s, words, json!({}));
        s.execute("text.setStyle", &json!({"ids": [id], "justify": align, "tracking": tracking})).unwrap();
        let before = kept(&text(&s, id), align);
        s.execute("type.dynamicText", &json!({"on": true, "wordGap": gap})).unwrap();
        let t = text(&s, id);
        assert!(t.dynamic_text && matches!(t.kind, TextKind::Area { .. }), "{case}");
        assert_eq!(size_at(&t, words.len() - 1), 12.0, "{case}: the widest line fits at its size");
        let after = kept(&t, align);
        assert!((after - before).abs() < 1e-3, "{case}: the line's {align} moved from {before} to {after}");
    }
}

#[test]
fn point_type_with_negative_indents_wider_than_its_line_turns_into_block() {
    // Block makes the line larger; it keeps its start, center or end by its alignment.
    let ends = |t: &TextObject| {
        let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let l = &lay.lines[0];
        ((t.xf * craft_geom::Point::new(l.x0, l.baseline)).x, (t.xf * craft_geom::Point::new(l.x1 - l.trailing, l.baseline)).x)
    };
    for justify in ["left", "center", "right"] {
        let mut s = session();
        let id = point(&mut s, "Short", json!({}));
        s.execute("text.setStyle", &json!({"ids": [id], "justify": justify})).unwrap();
        s.execute("text.setFormat", &json!({"ids": [id], "leftIndent": -200})).unwrap();
        let (b0, b1) = ends(&text(&s, id));
        let n = undo_len(&s);
        s.execute("type.dynamicText", &json!({"on": true})).unwrap();
        assert_eq!(undo_len(&s), n + 1, "{justify}");
        let t = text(&s, id);
        assert!(t.dynamic_text && matches!(t.kind, TextKind::Area { .. }), "{justify}: the frame is as wide as the line");
        assert!(!vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).overflow, "{justify}");
        assert!(size_at(&t, 0) > 12.0, "{justify}: Block makes the line larger");
        let (a0, a1) = ends(&t);
        let kept = match justify {
            "left" => (a0, b0),
            "center" => ((a0 + a1) / 2.0, (b0 + b1) / 2.0),
            _ => (a1, b1),
        };
        assert!((kept.0 - kept.1).abs() < 0.05, "{justify}: the line keeps its aligned point: {b0},{b1} → {a0},{a1}");
    }
}

#[test]
fn point_type_with_nothing_to_fit_is_left_as_it_is() {
    let mut s = session();
    for blank in ["", "   ", "\n\n"] {
        let id = point(&mut s, blank, json!({}));
        let before = text(&s, id);
        let n = undo_len(&s);
        let r = s.execute("type.dynamicText", &json!({})).unwrap();
        assert_eq!(r["on"], json!(true));
        assert_eq!(undo_len(&s), n, "{blank:?}: no undo step");
        assert_eq!(text(&s, id), before, "{blank:?}");
        // A gap needs type it can apply to.
        let e = s.execute("type.dynamicText", &json!({"wordGap": 200})).unwrap_err().to_string();
        assert!(e.contains("need area type"), "{blank:?}: {e}");
    }
    // A line far shorter than the widest one stops at the size limit, and the frame still holds it.
    let id = point(&mut s, &format!(".\n{}", "w".repeat(400)), json!({"size": 6}));
    s.execute("type.dynamicText", &json!({})).unwrap();
    let t = text(&s, id);
    assert!(t.dynamic_text);
    assert_eq!(size_at(&t, 0), 1296.0);
    assert!(!vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).overflow);
}

/// The distances between the baselines of `t`'s lines.
fn baseline_steps(t: &TextObject) -> Vec<f64> {
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    lay.lines.windows(2).map(|w| w[1].baseline - w[0].baseline).collect()
}

/// Block owns each character's leading (its size plus the line gap): a leading change from
/// `text.setStyle`, `text.setRangeStyle` or `type.step` on area type with Block on changes the
/// line gap by the difference from the first character's leading, in one undo step, and sticks.
#[test]
fn a_leading_change_with_block_on_moves_the_line_gap() {
    let mut s = session();
    let id = area(&mut s, 300.0, 400.0, "BIG\na much longer second line\nmid one");
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let t = text(&s, id);
    let (first, second) = (t.runs[0].style.size, size_at(&t, 4));
    let steps = baseline_steps(&t);
    let n = undo_len(&s);

    // The whole object: the first character's leading becomes the leading given.
    s.execute("text.setStyle", &json!({"ids": [id], "leading": first + 6.0})).unwrap();
    assert_eq!(undo_len(&s), n + 1, "one undo step");
    let t = text(&s, id);
    assert!((t.area.line_gap - 6.0).abs() < 1e-9, "line gap {}", t.area.line_gap);
    assert!(t.runs.iter().all(|r| r.style.leading.is_some_and(|l| (l - r.style.size - 6.0).abs() < 1e-9)), "{:?}", t.runs);
    assert_block(&t);
    let wider = baseline_steps(&t);
    assert!(wider.iter().zip(&steps).all(|(w, s)| (w - s - 6.0).abs() < 1e-6), "every line spreads: {steps:?} -> {wider:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(text(&s, id).area.line_gap, 0.0);

    // A range: measured from the leading of its first character.
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 4, "end": 10, "leading": second - 3.0})).unwrap();
    let t = text(&s, id);
    assert!((t.area.line_gap + 3.0).abs() < 1e-9, "line gap {}", t.area.line_gap);
    assert!(baseline_steps(&t).iter().zip(&steps).all(|(w, s)| w < s), "every line tightens");

    // Alt+Up/Down steps by the Size/Leading increment.
    let inc = s.prefs.type_size_increment;
    s.execute("type.step", &json!({"attribute": "leading", "by": 1, "id": id, "start": 0, "end": 3})).unwrap();
    assert!((text(&s, id).area.line_gap - (inc - 3.0)).abs() < 1e-9);

    // Auto: the first character's Auto leading, 120% of its size.
    s.execute("text.setStyle", &json!({"ids": [id], "leading": "auto"})).unwrap();
    let t = text(&s, id);
    assert!((t.area.line_gap - t.runs[0].style.size * 0.2).abs() < 1e-6, "line gap {}", t.area.line_gap);

    // The leading the first character already has changes nothing.
    let n = undo_len(&s);
    let lead = text(&s, id).runs[0].style.leading.unwrap();
    s.execute("text.setStyle", &json!({"ids": [id], "leading": lead})).unwrap();
    assert_eq!(undo_len(&s), n, "no undo step");

    // The gap stays within its range.
    s.execute("text.setStyle", &json!({"ids": [id], "leading": 5000})).unwrap();
    assert_eq!(text(&s, id).area.line_gap, vectorcraft_doc::AreaOptions::LINE_GAP.1);
    // From a gap that holds every leading at its least, the leading given still applies.
    s.execute("text.areaOptions", &json!({"lineGap": -1296})).unwrap();
    s.execute("text.setStyle", &json!({"ids": [id], "leading": 1})).unwrap();
    let lead = text(&s, id).runs[0].style.leading.unwrap();
    assert!((lead - 1.0).abs() < 1e-6, "leading {lead}");
    s.execute("text.areaOptions", &json!({"lineGap": 0})).unwrap();
    // A size set with the leading: the gap follows the size Block gives the first character, on an
    // empty line (whose size Block keeps) too.
    s.execute("text.setStyle", &json!({"ids": [id], "size": 20, "leading": 50})).unwrap();
    let lead = text(&s, id).runs[0].style.leading.unwrap();
    assert!((lead - 50.0).abs() < 1e-6, "leading {lead}");
    s.execute("text.setText", &json!({"text": "\nwords"})).unwrap();
    s.execute("text.setStyle", &json!({"ids": [id], "size": 20, "leading": 30})).unwrap();
    let t = text(&s, id);
    assert_eq!(size_at(&t, 0), 20.0, "the empty line keeps the size set");
    assert!((t.runs[0].style.leading.unwrap() - 30.0).abs() < 1e-6, "{:?}", t.runs[0].style);
    s.execute("text.setText", &json!({"text": "BIG\na much longer second line\nmid one"})).unwrap();
    s.execute("text.areaOptions", &json!({"lineGap": 0})).unwrap();

    // Scaled type: the leading given and the line gap are in document points.
    s.execute("object.scale", &json!({"sx": 200, "sy": 200})).unwrap();
    let points = text(&s, id).style_scale().unwrap().points;
    s.execute("text.setStyle", &json!({"ids": [id], "leading": 150})).unwrap();
    let t = text(&s, id);
    let (size, lead) = (t.runs[0].style.size * points, t.runs[0].style.leading.unwrap() * points);
    assert!((lead - 150.0).abs() < 1e-6, "leading {lead}");
    assert!((t.area.line_gap - (150.0 - size)).abs() < 1e-6, "line gap {} for size {size}", t.area.line_gap);
}

#[test]
fn long_text_fits_in_a_bounded_number_of_layouts() {
    let mut s = session();
    let story: String = (0..300).map(|i| format!("line number {i} {}\n", "x".repeat(i % 17))).collect();
    let id = area(&mut s, 300.0, 100_000.0, &story);
    let before = vectorcraft_text::test_fonts::layouts_on_this_thread();
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let used = vectorcraft_text::test_fonts::layouts_on_this_thread() - before;
    assert_block(&text(&s, id));
    // The command fits the object to compare and to apply (each a measure, at most two layouts a
    // pass and the caches), plus the reply's own.
    let bound = 2 * (2 + 2 * super::block::BLOCK_PASSES as u64) + 4;
    assert!(used <= bound, "{used} layouts");
    // Long point type: measured, fitted in its frame and fitted again at its depth, with the
    // layouts that place and measure the frame.
    let id = point(&mut s, &story, json!({}));
    let before = vectorcraft_text::test_fonts::layouts_on_this_thread();
    s.execute("type.dynamicText", &json!({"on": true})).unwrap();
    let used = vectorcraft_text::test_fonts::layouts_on_this_thread() - before;
    let t = text(&s, id);
    assert!(t.dynamic_text && matches!(t.kind, TextKind::Area { .. }));
    assert_block(&t);
    assert!(!vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).overflow);
    let bound = 2 * (2 + 2 * super::block::BLOCK_PASSES as u64) + 8;
    assert!(used <= bound, "point type: {used} layouts");
}

/// A character style edited to set a leading while Block text uses it moves the line gap; a style
/// without a leading leaves the gap.
#[test]
fn a_character_style_edited_to_a_leading_with_block_on_moves_the_line_gap() {
    let mut s = session();
    let id = block_text(&mut s);
    s.execute("charStyle.new", &json!({"name": "Plain", "attrs": {"tracking": 0}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Plain", "id": id})).unwrap();
    assert_eq!(text(&s, id).area.line_gap, 0.0, "no leading in the style");
    s.execute("charStyle.edit", &json!({"name": "Plain", "to": "Plain", "attrs": {"tracking": 0, "leading": 60}})).unwrap();
    let t = text(&s, id);
    assert!((t.area.line_gap - (60.0 - t.runs[0].style.size)).abs() < 1e-6, "edit: line gap {}", t.area.line_gap);
    assert!(leading_at(&t, 0).is_some_and(|l| (l - 60.0).abs() < 1e-6));
    assert_spread(&t);

    // Once Block has given the characters other leadings than the style's (a new line gap here), a
    // new leading in the style still applies: Block's leadings are not overrides.
    s.execute("text.areaOptions", &json!({"lineGap": 0})).unwrap();
    let gap = text(&s, id).area.line_gap;
    s.execute("charStyle.edit", &json!({"name": "Plain", "to": "Plain", "attrs": {"tracking": 0, "leading": 70}})).unwrap();
    let t = text(&s, id);
    assert!(t.area.line_gap != gap, "the line gap moved");
    assert!(leading_at(&t, 0).is_some_and(|l| (l - 70.0).abs() < 1e-6), "{:?}", leading_at(&t, 0));
    assert_spread(&t);
}

/// Every character's leading is its size plus the frame's line gap (at least the least size), so
/// every line spread or tightened by the same amount.
fn assert_spread(t: &TextObject) {
    let gap = t.area.line_gap;
    let least = super::block::SIZES.0;
    assert!(t.runs.iter().all(|r| r.style.leading.is_some_and(|l| (l - (r.style.size + gap).max(least)).abs() < 1e-6)), "{:?}", t.runs);
}

/// A character style that sets a leading, applied to Block text, moves the line gap.
#[test]
fn a_character_style_leading_applied_with_block_on_moves_the_line_gap() {
    let mut s = session();
    let id = block_text(&mut s);
    s.execute("charStyle.new", &json!({"name": "Loose", "attrs": {"leading": 50}})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Loose", "id": id})).unwrap();
    let t = text(&s, id);
    assert!((t.area.line_gap - (50.0 - t.runs[0].style.size)).abs() < 1e-6, "apply: line gap {}", t.area.line_gap);
    assert!(leading_at(&t, 0).is_some_and(|l| (l - 50.0).abs() < 1e-6));
    assert_spread(&t);

    // Clearing overrides gives the text the leading of the Normal style.
    s.execute("charStyle.setAttrs", &json!({"name": "[Normal Character Style]", "attrs": {"leading": 44}})).unwrap();
    s.execute("charStyle.new", &json!({"name": "Plain", "attrs": {"tracking": 0}})).unwrap();
    s.execute("text.areaOptions", &json!({"lineGap": 0})).unwrap();
    s.execute("charStyle.apply", &json!({"name": "Plain", "id": id, "clearOverrides": true})).unwrap();
    let t = text(&s, id);
    assert!(leading_at(&t, 0).is_some_and(|l| (l - 44.0).abs() < 1e-6), "clear: {:?}", leading_at(&t, 0));
    assert!((t.area.line_gap - (44.0 - t.runs[0].style.size)).abs() < 1e-6, "clear: line gap {}", t.area.line_gap);
    assert_spread(&t);
}

/// Text Tweaker's leading ramp on Block text moves the line gap to its first character's value;
/// Block then gives every other character its size plus that gap.
#[test]
fn a_text_tweaker_leading_with_block_on_moves_the_line_gap() {
    let mut s = session();
    let id = block_text(&mut s);
    s.execute("addon.type.textTweaker", &json!({"attribute": "leading", "from": 40, "to": 45, "ids": [id]})).unwrap();
    let t = text(&s, id);
    assert!((t.area.line_gap - (40.0 - t.runs[0].style.size)).abs() < 1e-6, "line gap {}", t.area.line_gap);
    assert!(leading_at(&t, 0).is_some_and(|l| (l - 40.0).abs() < 1e-6));
    assert_spread(&t);
}

/// The Eyedropper copies a whole character style, so the leading it copies onto Block text is not
/// a leading change: the line gap stays, and Block gives every character its size plus the gap.
#[test]
fn an_eyedropper_copy_onto_block_text_keeps_the_line_gap() {
    let mut s = session();
    let source = point(&mut s, "source", json!({}));
    s.execute("text.setStyle", &json!({"ids": [source], "leading": 33})).unwrap();
    let id = block_text(&mut s);
    let gap = text(&s, id).area.line_gap;
    s.execute("appearance.copyFrom", &json!({"source": source, "ids": [id]})).unwrap();
    let t = text(&s, id);
    assert_eq!(t.area.line_gap, gap);
    assert_spread(&t);
}
