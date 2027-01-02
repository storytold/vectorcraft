use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind, TextObject};

use crate::Session;

#[path = "retype_inks_tests.rs"]
mod both_inks;

include!("../tests/support/cmd/retype/tests.rs");

#[test]
fn a_long_tracked_line_is_checked_in_time() {
    // Even tracking is kept on the line; the layout check of a long line must not lay out the rest
    // of the line again after each window: a line ten times as long lays out no more than twice as
    // many glyphs per glyph.
    let laid_out = |text: &str| {
        let mut s = session();
        let id = s.execute("text.create", &json!({"x": 10, "y": 100, "text": text, "size": 4})).unwrap()["id"].as_u64().unwrap();
        s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": text.len(), "tracking": 50})).unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [g]})).unwrap();
        super::GLYPHS_LAID_OUT.set(0);
        let r = s.execute("type.retype", &json!({})).unwrap();
        let laid = super::GLYPHS_LAID_OUT.get();
        let texts: Vec<String> = r["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().to_owned()).collect();
        assert_eq!(texts, vec![text], "the whole line is one object: {r}");
        assert_eq!(r["fonts"][0]["tracking"], json!(50.0), "{r}");
        assert_eq!(r["unmatched"], json!([]));
        laid
    };
    let short = laid_out(&"abe".repeat(15));
    let long = laid_out(&"abe".repeat(150));
    assert!(short > 0, "the line is laid out to be checked");
    assert!(long <= 20 * short, "450 glyphs: {long} laid out; 45 glyphs: {short}");
}

/// Create Outlines gives a hidden fill of type the contours that it fills once it is shown, also above a
/// stroke, and a hidden stroke the outside of the letters.
#[test]
fn outlined_type_keeps_hidden_fills_and_strokes_on_the_paths_they_paint() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{AppearanceItem, CharStyle, FillLayer, StrokeLayer};

    let red = || Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let plain = CharStyle { size: 100.0, fill: Paint::solid(Color::BLACK), ..CharStyle::default() };
    let crossed = vectorcraft_text::test_fonts::crossed_type(kurbo::Point::new(50.0, 200.0), true, plain).unwrap();
    let fill = |visible: bool| AppearanceItem::Fill(FillLayer { visible, ..FillLayer::new(red()) });
    let stroke = |visible: bool| AppearanceItem::Stroke(StrokeLayer { visible, ..StrokeLayer::new(red(), 4.0) });

    let mut s = session();
    let id = NodeId(s.execute("text.create", &json!({"x": 50, "y": 200, "text": "a"})).unwrap()["id"].as_u64().unwrap());
    let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
    n.kind = NodeKind::Text(Box::new(crossed));
    n.appearance.items = vec![fill(true), stroke(true), fill(false), stroke(false)];
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let group = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let mut rows = vec![];
    s.doc().unwrap().doc.node(NodeId(group)).unwrap().walk(&mut |n| {
        if let (Some(path), [item]) = (n.path_data(), n.appearance.items.as_slice())
            && *item.paint() == red()
        {
            rows.push((item.is_fill(), item.visible(), path.subpaths.len()));
        }
    });
    // The contours of the two letters, and their outside for strokes.
    assert_eq!(rows, [(true, true, 4), (false, true, 2), (true, false, 4), (false, false, 2)]);
}

/// A marquee at the corner of the bounds of a turned image does not reach the image.
#[test]
fn a_marquee_reaches_a_turned_image_only_where_the_image_lies() {
    let quad = [(50.0, 0.0), (100.0, 50.0), (50.0, 100.0), (0.0, 50.0)].map(kurbo::Point::from);
    let areas = [
        ((0.0, 0.0, 20.0, 20.0), false),
        ((85.0, 85.0, 120.0, 120.0), false),
        ((110.0, 40.0, 120.0, 60.0), false),
        ((0.0, 0.0, 30.0, 30.0), true),
        ((45.0, 45.0, 55.0, 55.0), true),
        ((-10.0, -10.0, 110.0, 110.0), true),
    ];
    for ((x0, y0, x1, y1), reached) in areas {
        assert_eq!(super::quad_overlaps(&quad, kurbo::Rect::new(x0, y0, x1, y1)), reached, "{x0}, {y0}");
    }
}

#[test]
fn a_split_takes_a_shorter_run_when_the_longest_leaves_a_group_unmatched() {
    use kurbo::Shape;
    // Three groups A, B and C side by side. A and B together are a glyph, but then C alone is
    // none; A alone and B and C together are glyphs, so the split is A, BC.
    let mut p = kurbo::BezPath::new();
    for x in [0.0, 100.0, 200.0] {
        p.extend(kurbo::Rect::new(x, 0.0, x + 40.0, 40.0).path_elements(0.1));
    }
    let find = |path: &kurbo::BezPath, part: bool, _near: bool| -> Vec<&'static str> {
        let b = path.bounding_box();
        match (part, b.x0.round() as i64, b.x1.round() as i64) {
            (true, 0, 140) => vec!["AB"],
            (true, 0, 40) => vec!["A"],
            (true, 100, 240) => vec!["BC"],
            _ => vec![],
        }
    };
    let groups = all_groups(&p);
    assert_eq!(super::parts(&p, &groups, &find, &|_, _| true), vec![vec!["A"], vec!["BC"]]);
    // A split the parts' paint does not allow is dropped.
    assert!(super::parts(&p, &groups, &find, &|_, _| false).is_empty());
    // With no way to match every group, nothing.
    let none = |path: &kurbo::BezPath, part: bool, _near: bool| -> Vec<&'static str> {
        let b = path.bounding_box();
        if part && b.x0.round() as i64 == 0 && b.x1.round() as i64 == 140 { vec!["AB"] } else { vec![] }
    };
    assert!(super::parts(&p, &groups, &none, &|_, _| true).is_empty());
}

#[test]
fn a_split_the_paint_check_rejects_gives_way_to_another_complete_split() {
    use kurbo::Shape;
    let mut p = kurbo::BezPath::new();
    for x in [0.0, 100.0, 200.0] {
        p.extend(kurbo::Rect::new(x, 0.0, x + 40.0, 40.0).path_elements(0.1));
    }
    let find = |path: &kurbo::BezPath, part: bool, _near: bool| -> Vec<&'static str> {
        let b = path.bounding_box();
        match (part, b.x0.round() as i64, b.x1.round() as i64) {
            (true, 0, 140) => vec!["AB"],
            (true, 0, 40) => vec!["A"],
            (true, 100, 140) => vec!["B"],
            (true, 200, 240) => vec!["C"],
            _ => vec![],
        }
    };
    let groups = all_groups(&p);
    // The longest runs first (AB, C) are rejected; the three single glyphs are kept.
    let singles = |runs: &[kurbo::BezPath], _near: bool| runs.len() == 3;
    assert_eq!(super::parts(&p, &groups, &find, &singles), vec![vec!["A"], vec!["B"], vec!["C"]]);
    // When no complete split is accepted, nothing.
    assert!(super::parts(&p, &groups, &find, &|_, _| false).is_empty());
}

#[test]
fn a_split_between_the_longest_and_the_shortest_runs_is_tried() {
    use kurbo::Shape;
    // Four groups A, B, C and D. ABC and D (the longest runs first) and the four single glyphs
    // (the shortest) are complete splits the paint check rejects; AB and CD is the one it accepts.
    let mut p = kurbo::BezPath::new();
    for x in [0.0, 100.0, 200.0, 300.0] {
        p.extend(kurbo::Rect::new(x, 0.0, x + 40.0, 40.0).path_elements(0.1));
    }
    let find = |path: &kurbo::BezPath, part: bool, _near: bool| -> Vec<&'static str> {
        let b = path.bounding_box();
        match (part, b.x0.round() as i64, b.x1.round() as i64) {
            (true, 0, 240) => vec!["ABC"],
            (true, 0, 140) => vec!["AB"],
            (true, 200, 340) => vec!["CD"],
            (true, 0, 40) => vec!["A"],
            (true, 100, 140) => vec!["B"],
            (true, 200, 240) => vec!["C"],
            (true, 300, 340) => vec!["D"],
            _ => vec![],
        }
    };
    let groups = all_groups(&p);
    let pairs = |runs: &[kurbo::BezPath], _near: bool| runs.len() == 2 && runs.first().is_some_and(|r| r.bounding_box().x1.round() as i64 == 140);
    assert_eq!(super::parts(&p, &groups, &find, &pairs), vec![vec!["AB"], vec!["CD"]]);
}

#[test]
fn at_most_max_split_tries_complete_splits_are_checked() {
    use kurbo::Shape;
    // Twelve groups, every run of up to three of them a glyph: far more complete splits than the
    // cap. The paint check is asked about the cap's number of them and no more, and each run is
    // looked up at most once.
    let mut p = kurbo::BezPath::new();
    for i in 0..12 {
        let x = f64::from(i) * 100.0;
        p.extend(kurbo::Rect::new(x, 0.0, x + 40.0, 40.0).path_elements(0.1));
    }
    let groups = all_groups(&p);
    assert_eq!(groups.len(), 12);
    let looked_up = std::cell::Cell::new(0usize);
    let find = |_: &kurbo::BezPath| -> Vec<&'static str> {
        looked_up.set(looked_up.get() + 1);
        vec!["glyph"]
    };
    let asked = &std::cell::Cell::new(0usize);
    let accept_at = |n: usize| {
        move |_: &[kurbo::BezPath]| {
            asked.set(asked.get() + 1);
            asked.get() == n
        }
    };
    // Rejected every time: the search stops at the cap.
    assert!(super::split_parts(&groups, &find, &accept_at(usize::MAX)).is_empty());
    assert_eq!(asked.get(), super::MAX_SPLIT_TRIES);
    assert!(looked_up.get() <= super::MAX_RUN * groups.len(), "{} lookups", looked_up.get());
    // A first split that is accepted looks up its own runs only: four runs of three groups.
    asked.set(0);
    looked_up.set(0);
    assert_eq!(super::split_parts(&groups, &find, &accept_at(1)).len(), 4);
    assert_eq!(looked_up.get(), 4);
    // The last split tried is still taken; the one past the cap is not tried.
    asked.set(0);
    assert!(super::split_parts(&groups, &find, &accept_at(super::MAX_SPLIT_TRIES)).len() > 1);
    asked.set(0);
    assert!(super::split_parts(&groups, &find, &accept_at(super::MAX_SPLIT_TRIES + 1)).is_empty());
    assert_eq!(asked.get(), super::MAX_SPLIT_TRIES);
}

/// `path`'s contour groups, with no limit on the contours grouped.
fn all_groups(path: &kurbo::BezPath) -> Vec<kurbo::BezPath> {
    let mut budget = usize::MAX;
    super::split_groups(path, &mut budget)
}

#[test]
fn exact_matches_of_the_parts_come_before_a_near_match_of_the_whole() {
    use kurbo::Shape;
    // Two groups side by side, each exactly a glyph (two periods), and the whole only nearly one
    // (a dieresis): the parts win.
    let mut p = kurbo::BezPath::new();
    for x in [0.0, 100.0] {
        p.extend(kurbo::Rect::new(x, 0.0, x + 40.0, 40.0).path_elements(0.1));
    }
    let find = |path: &kurbo::BezPath, part: bool, near: bool| -> Vec<&'static str> {
        let b = path.bounding_box();
        match (part, near, b.x0.round() as i64, b.x1.round() as i64) {
            (false, true, 0, 140) => vec!["dieresis"],
            (true, _, 0, 40) | (true, _, 100, 140) => vec!["period"],
            _ => vec![],
        }
    };
    let groups = all_groups(&p);
    assert_eq!(super::parts(&p, &groups, &find, &|_, _| true), vec![vec!["period"], vec!["period"]]);
    // When the parts match only nearly too, the whole near match comes first.
    let near_only = |path: &kurbo::BezPath, part: bool, near: bool| -> Vec<&'static str> {
        let b = path.bounding_box();
        match (part, near, b.x0.round() as i64, b.x1.round() as i64) {
            (false, true, 0, 140) => vec!["dieresis"],
            (true, true, 0, 40) | (true, true, 100, 140) => vec!["period"],
            _ => vec![],
        }
    };
    assert_eq!(super::parts(&p, &groups, &near_only, &|_, _| true), vec![vec!["dieresis"]]);
    // The split's paint check is told whether the parts were found nearly: exact parts are
    // checked at tolerance 0 whatever tolerance the command was given.
    let seen = std::cell::RefCell::new(vec![]);
    let record = |_: &[kurbo::BezPath], near: bool| {
        seen.borrow_mut().push(near);
        true
    };
    assert_eq!(super::parts(&p, &groups, &find, &record), vec![vec!["period"], vec!["period"]]);
    assert_eq!(*seen.borrow(), vec![false]);
    seen.borrow_mut().clear();
    let split_near_only = |path: &kurbo::BezPath, part: bool, near: bool| -> Vec<&'static str> {
        let b = path.bounding_box();
        match (part, near, b.x0.round() as i64, b.x1.round() as i64) {
            (true, true, 0, 40) | (true, true, 100, 140) => vec!["period"],
            _ => vec![],
        }
    };
    assert_eq!(super::parts(&p, &groups, &split_near_only, &record), vec![vec!["period"], vec!["period"]]);
    assert_eq!(*seen.borrow(), vec![true]);
}

#[test]
fn a_shape_that_lost_a_glyph_drops_the_lines_of_its_other_glyphs() {
    use std::collections::HashMap;
    // Shapes 1 and 2 are two glyphs each, shape 3 one. Line 0 sets one glyph of 1 and one of 2;
    // line 1 sets the other glyph of 2 and shape 3. Shape 1's other glyph is set nowhere.
    let (a, b, c) = (NodeId(1), NodeId(2), NodeId(3));
    let glyphs_of: HashMap<NodeId, usize> = [(a, 2), (b, 2), (c, 1)].into();
    let lines = vec![vec![a, b], vec![b, c]];
    let dropped = super::partial_lines(&lines, &glyphs_of);
    assert!(dropped.contains(&0), "shape 1 is set only in part: {dropped:?}");
    assert!(dropped.contains(&1), "then shape 2 is too: {dropped:?}");
    // Every glyph set: nothing goes.
    let whole = vec![vec![a, b], vec![a, b, c]];
    assert!(super::partial_lines(&whole, &glyphs_of).is_empty());
}

#[test]
fn a_compound_of_too_many_path_elements_is_not_grouped() {
    // Two contours side by side, each a polygon of `k` corners.
    let two = |k: usize| {
        let mut p = kurbo::BezPath::new();
        for x in [0.0, 300.0] {
            for i in 0..k {
                let a = i as f64 / k as f64 * std::f64::consts::TAU;
                let q = kurbo::Point::new(x + 100.0 + 100.0 * a.cos(), 100.0 + 100.0 * a.sin());
                if i == 0 { p.move_to(q) } else { p.line_to(q) }
            }
            p.close_path();
        }
        p
    };
    let mut budget = usize::MAX;
    assert_eq!(super::split_groups(&two(100), &mut budget).len(), 2, "a small compound is grouped");
    let big = two(super::MAX_SPLIT_ELEMENTS / 2);
    assert!(big.elements().len() > super::MAX_SPLIT_ELEMENTS);
    let mut budget = usize::MAX;
    assert!(super::split_groups(&big, &mut budget).is_empty(), "past the element limit it is matched whole only");
    assert_eq!(budget, usize::MAX, "and takes no contours from the budget");
}

#[test]
fn the_runs_and_near_keys_a_selection_is_looked_up_by_are_bounded() {
    use kurbo::Shape;
    use vectorcraft_text::retype::MAX_NEAR_KEYS;
    // A compound path of `n` rectangles side by side, each of another width: every run of up to
    // three of them has its own near key.
    let row = |n: usize| {
        let mut p = kurbo::BezPath::new();
        for i in 0..n {
            let x = i as f64 * 100.0;
            p.extend(kurbo::Rect::new(x, 0.0, x + 10.0 + i as f64 * 0.37, 40.0).path_elements(0.1));
        }
        p
    };
    // Each shape with its contour groups, as the command looks them up.
    let with_groups = |shapes: &[kurbo::BezPath]| -> Vec<(kurbo::BezPath, Vec<kurbo::BezPath>)> {
        let mut budget = super::MAX_SPLIT_TOTAL_CONTOURS;
        shapes.iter().map(|p| (p.clone(), super::split_groups(p, &mut budget))).collect()
    };
    let keys_of = |shapes: &[(kurbo::BezPath, Vec<kurbo::BezPath>)], tolerance: f64| {
        super::lookup_keys(shapes.iter().map(|(p, g)| (p, g.as_slice())), tolerance)
    };
    let few = with_groups(&[row(20)]);
    assert_eq!(super::runs(&few[0].1).len(), 20 + 19 + 18, "every run of 1 to 3 groups");
    let (_, keys) = keys_of(&few, 0.01);
    assert!(keys.len() > 20, "{}", keys.len());
    assert!(keys_of(&few, 0.0).1.is_empty(), "no near keys without a tolerance");
    // Past 256 groups the shape is matched whole only, and past 512 contours its contours are not
    // grouped at all.
    assert!(all_groups(&row(300)).is_empty());
    assert_eq!(all_groups(&row(256)).len(), 256);
    let mut nested = kurbo::BezPath::new();
    for i in 0..200 {
        // Each square with two squares inside it: 200 groups of 3 contours.
        let x = i as f64 * 100.0;
        nested.extend(kurbo::Rect::new(x, 0.0, x + 90.0, 90.0).path_elements(0.1));
        nested.extend(kurbo::Rect::new(x + 10.0, 10.0, x + 40.0, 40.0).path_elements(0.1));
        nested.extend(kurbo::Rect::new(x + 50.0, 50.0, x + 80.0, 80.0).path_elements(0.1));
    }
    assert!(all_groups(&nested).is_empty(), "600 contours");
    assert_eq!(vectorcraft_text::retype::clusters(&nested).len(), 200, "which would make 200 groups");
    // Many shapes with many runs each: the near keys stop at the cap.
    let mut shapes: Vec<kurbo::BezPath> = (0..8).map(|k| kurbo::Affine::scale_non_uniform(1.0, 1.0 + k as f64 * 0.5) * row(200)).collect();
    let (_, keys) = keys_of(&with_groups(&shapes), 0.01);
    assert_eq!(keys.len(), MAX_NEAR_KEYS);
    // A plain shape selected after them still gets its own near key: whole shapes come first.
    let plain = kurbo::Circle::new((0.0, 0.0), 30.0).to_path(0.1);
    let key = vectorcraft_text::retype::near_key(&plain).unwrap();
    shapes.push(plain);
    let (_, keys) = keys_of(&with_groups(&shapes), 0.01);
    assert!(keys.contains(&key));
    // One command groups at most MAX_SPLIT_TOTAL_CONTOURS contours: the shapes after them are
    // matched whole only.
    let full = vec![row(256); super::MAX_SPLIT_TOTAL_CONTOURS / 256 + 1];
    let split: Vec<usize> = with_groups(&full).iter().map(|(_, g)| g.len()).collect();
    assert!(split[..split.len() - 1].iter().all(|n| *n == 256), "{split:?}");
    assert_eq!(split.last(), Some(&0));
}

/// The lines Retype reads from the outlines in group `g` (all in the face of its first glyph's
/// first match), before their tracking is measured and their layout checked.
fn lines_in(s: &Session, g: u64) -> Vec<super::Line> {
    lines_in_family(s, g, None)
}

/// [`lines_in`] with the face of the first glyph's match in `family` when given. The family is
/// compared first, as `type.retype`'s `fonts` puts it, so the faces loaded before it cannot leave it
/// out of the fonts Retype compares.
fn lines_in_family(s: &Session, g: u64, family: Option<&str>) -> Vec<super::Line> {
    let d = &s.doc().unwrap().doc;
    let (mut barrier, mut truncated, mut pieces) = (true, false, vec![]);
    super::collect(d.node(NodeId(g)).unwrap(), d.parent_of(NodeId(g)), 0, &mut barrier, &mut truncated, &mut pieces);
    let db = vectorcraft_text::FontDb::global();
    let wanted = pieces.iter().filter_map(|pc| vectorcraft_text::retype::shape_key(&pc.path)).collect();
    let fonts: Vec<String> = family.into_iter().map(str::to_string).collect();
    let index = super::RetypeIndex::build(db, super::candidate_faces(db, d, &fonts, None), &wanted);
    // Every match, as Retype reads them: the first MAX_CANDIDATES can all be faces drawn alike.
    let first = index.all_matches(&pieces[0].path);
    let face = match family {
        Some(f) => first.iter().find(|m| m.face.family == f).unwrap_or_else(|| panic!("the first glyph matches no glyph of {f}")),
        None => &first[0],
    }
    .face
    .id();
    let mut lines: Vec<super::Line> = vec![];
    for pc in &pieces {
        let cands: Vec<_> = index.all_matches(&pc.path).into_iter().filter(|m| m.face.id() == face).collect();
        if !lines.last_mut().is_some_and(|l| super::join(l, pc, &cands)) {
            let first = cands.iter().find(|m| !vectorcraft_text::retype::is_combining_mark(m.ch)).cloned();
            lines.extend(first.map(|m| super::new_line(pc, &m, cands, 0.0)));
        }
    }
    lines
}

/// The texts and the tracking of the lines that Retype makes of `text`, outlined in Inter Regular at 40 points with
/// `tracking`.
fn retyped_in_inter(text: &str, tracking: f64) -> Vec<(String, f64)> {
    let mut s = session();
    let p = json!({"x": 40, "y": 100, "text": text, "size": 40, "font": "Inter", "style": "Regular"});
    let id = s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "tracking": tracking})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("type.createOutlines", &json!({})).unwrap();
    let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
    assert_eq!(r["unmatched"], json!([]), "{text:?}: {r}");
    let fonts = r["fonts"].as_array().unwrap();
    let texts = r["texts"].as_array().unwrap();
    assert_eq!(fonts.len(), texts.len(), "{r}");
    texts.iter().zip(fonts).map(|(t, f)| (t.as_str().unwrap().to_string(), f["tracking"].as_f64().unwrap())).collect()
}

#[test]
fn a_hyphen_drawn_like_the_hyphen_minus_keeps_its_line_whole() {
    // Inter draws the hyphen (U+2010) like the hyphen-minus, 0.051 em closer to the glyph before it and to the one after
    // it, and the low quotation mark (U+201A) like the comma.
    let rows = [
        ("a\u{2010}b", 0.0),
        ("a\u{2010}bc", 0.0),
        ("\u{2010}bc", 0.0),
        ("well\u{2010}known, and so\u{2010}so", 0.0),
        ("a\u{2010}\u{2010}b", 0.0),
        ("so\u{2010}\u{2010}\u{2010}on", 0.0),
        ("a\u{201A}\u{2010}b", 0.0),
        ("end\u{2010}", 0.0),
        ("a \u{2010} b", 0.0),
        ("one\u{2010}two", 100.0),
        ("no \u{201A}x\u{201A}y", 0.0),
        // The common signs, and letter spacing of about as much as the signs differ by.
        ("a-b", 0.0),
        ("a-b", -50.0),
        ("well-known, yes", -50.0),
    ];
    for (text, tracking) in rows {
        assert_eq!(retyped_in_inter(text, tracking), [(text.to_string(), tracking)]);
    }
}

#[test]
fn letters_drawn_alike_take_the_script_of_the_letters_beside_them() {
    for text in [
        "\u{41C}\u{43E}\u{441}\u{43A}\u{432}\u{430}",
        // The second word has only letters that Latin has too.
        "\u{41C}\u{43E}\u{440}\u{435} \u{438} \u{421}\u{421}\u{421}\u{420}",
        // A word whose only letter that no usual Latin one is drawn like is the ve, drawn like a small capital B.
        "\u{441}\u{43E}\u{432}\u{430}",
        // Inter draws the mu like the micro sign.
        "\u{39A}\u{3CC}\u{3C3}\u{3BC}\u{3BF}\u{3C2}",
        "5 \u{B5}m",
        // Latin words beside a Cyrillic one, and a Greek letter that is a sign.
        "\u{416}\u{443}\u{43A} Wolf",
        "\u{416}\u{443}\u{43A}/Wolf",
        // The Coca has only letters that Cyrillic has too, and the word it is in is Latin.
        "\u{42D}\u{442}\u{43E} Coca-Cola",
        // One Greek letter alone is a sign. There is no equals sign here: Inter raises it after a capital, off the line.
        "\u{394}T 5",
        "Toxic",
    ] {
        assert_eq!(retyped_in_inter(text, 0.0), [(text.to_string(), 0.0)]);
    }
}

#[test]
fn a_cyrillic_word_in_an_image_is_read_in_cyrillic() {
    let text = "\u{41C}\u{43E}\u{441}\u{43A}\u{432}\u{430}";
    let mut s = session();
    lettering(&mut s, json!({"x": 40, "y": 100, "text": text, "size": 36, "font": "Source Sans 3", "style": "Regular"}), 6.0);
    let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
    assert_eq!(r["texts"], json!([text]), "{r}");
}

#[test]
fn the_glyphs_after_one_type_cannot_draw_keep_their_tracking() {
    // Glyph `bad` of a tracked line read as another glyph of its font, as when the line's type
    // would draw another form there: the glyphs after it are still one tracked object.
    for bad in [0usize, 1] {
        let mut s = session();
        let id = s.execute("text.create", &json!({"x": 40, "y": 100, "text": "MMMMMM", "size": 30})).unwrap()["id"].as_u64().unwrap();
        s.execute("text.setRangeStyle", &json!({"id": id, "tracking": 300})).unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
        let lines = lines_in(&s, g);
        assert_eq!(lines.len(), 1);
        let mut budget = 1000;
        let mut l = lines.into_iter().next().unwrap().tracked(false, &mut budget);
        assert_eq!(l.tracking, 300.0);
        let other = l.matches[bad].gid + 1;
        l.matches[bad].gid = other;
        let bad_id = l.pieces[bad];
        let mut unmatched = vec![];
        let out = super::verified(vec![l], false, &Default::default(), &mut unmatched);
        assert_eq!(unmatched, vec![bad_id], "{bad}");
        let last = out.last().unwrap();
        assert_eq!(last.pieces.len(), 5 - bad, "{bad}: {:?}", out.iter().map(|l| (l.pieces.len(), l.tracking)).collect::<Vec<_>>());
        assert_eq!(last.tracking, 300.0, "{bad}");
    }
}

#[test]
fn the_tracking_measure_counts_the_spaces_it_lays_out() {
    // Three glyphs ten spaces apart: a budget of six times the glyphs, short of the first
    // layout's 23 characters, lays nothing out.
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "a          b          c", "size": 30}));
    let lines = lines_in(&s, g);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].text.chars().filter(|c| *c == ' ').count() >= 20, "{}", lines[0].text);
    let mut budget = 3 * 6;
    let l = lines.into_iter().next().unwrap().tracked(false, &mut budget);
    assert_eq!((budget, l.tracking), (3 * 6, 0.0));
}

#[test]
fn the_tracking_measure_needs_only_the_layouts_it_runs() {
    // The line as read, without spaces, with one space per gap, then the tracked reading: a
    // budget of exactly those characters recovers the tracking.
    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 40, "y": 100, "text": "MMMMMM", "size": 30})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "tracking": 300})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let lines = lines_in(&s, g);
    assert_eq!(lines.len(), 1);
    let mut budget = lines[0].text.chars().count() + 6 + 11 + 6;
    let l = lines.into_iter().next().unwrap().tracked(false, &mut budget);
    assert_eq!((budget, l.tracking), (0, 300.0));
}

#[test]
fn the_rest_of_a_widely_tracked_line_keeps_its_tracking_after_a_split() {
    // Tracking 40 spaces wide: read untracked, the rest after the split holds 40 spaces per gap,
    // and its measure still has the budget to lay them out.
    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 10, "y": 100, "text": "M".repeat(100), "size": 2})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "tracking": 8000})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let mut budget = 100_000;
    let mut l = lines_in(&s, g).into_iter().next().unwrap().tracked(false, &mut budget);
    assert_eq!(l.tracking, 8000.0);
    l.matches[0].gid += 1;
    let mut unmatched = vec![];
    let out = super::verified(vec![l], false, &Default::default(), &mut unmatched);
    assert_eq!(unmatched.len(), 1);
    let last = out.last().unwrap();
    assert_eq!((last.pieces.len(), last.tracking), (99, 8000.0), "{:?}", out.iter().map(|l| (l.pieces.len(), l.tracking)).collect::<Vec<_>>());
}

#[test]
fn glyphs_type_cannot_draw_do_not_use_up_the_tracking_measure() {
    // A long tracked line whose first five glyphs are read as other glyphs: the rest is still one
    // tracked object.
    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 10, "y": 100, "text": "i".repeat(100), "size": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "tracking": 300})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let mut budget = 1000;
    let mut l = lines_in(&s, g).into_iter().next().unwrap().tracked(false, &mut budget);
    assert_eq!(l.tracking, 300.0);
    for m in l.matches.iter_mut().take(5) {
        m.gid += 1;
    }
    let mut unmatched = vec![];
    let out = super::verified(vec![l], false, &Default::default(), &mut unmatched);
    assert_eq!(unmatched.len(), 5);
    let last = out.last().unwrap();
    assert_eq!((last.pieces.len(), last.tracking), (95, 300.0), "{:?}", out.iter().map(|l| (l.pieces.len(), l.tracking)).collect::<Vec<_>>());
}

#[test]
fn a_long_run_after_a_split_keeps_a_tracking_under_one_unit_that_adds_up() {
    // Tracking 0.2 moves none of the 32 glyphs measured by more than the tolerance, but moves the
    // glyphs 399 places on: the rest after a split keeps it and stays one object.
    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 10, "y": 100, "text": "M".repeat(400), "size": 6})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "tracking": 0.2})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let mut budget = 100_000;
    let mut l = lines_in(&s, g).into_iter().next().unwrap().tracked(false, &mut budget);
    assert!(near(l.tracking, 0.2, 0.01), "{}", l.tracking);
    l.matches[0].gid += 1;
    let mut unmatched = vec![];
    let out = super::verified(vec![l], false, &Default::default(), &mut unmatched);
    assert_eq!(unmatched.len(), 1);
    let last = out.last().unwrap();
    assert!(last.pieces.len() == 399 && near(last.tracking, 0.2, 0.01), "{:?}", out.iter().map(|l| (l.pieces.len(), l.tracking)).collect::<Vec<_>>());
}

#[test]
fn a_long_rest_tracked_past_a_negative_space_advance_keeps_its_word_spaces_after_a_split() {
    // Tracking tighter than the space is wide, by one half to one and a half spaces more, gives the
    // space a negative advance; the word space past the glyphs the tracking is measured from is
    // still read.
    for (unit, times) in
        [("AV", 1.5), ("AV", 1.7), ("TA", 1.5), ("TA", 1.7), ("To", 1.5), ("To", 1.7), ("MM", 1.5), ("MM", 1.7), ("Wo", 1.6), ("Wo", 1.8)]
    {
        let mut s = session();
        let text = format!("{} {}", unit.repeat(20), unit.repeat(5));
        let id = s.execute("text.create", &json!({"x": 10, "y": 100, "text": text, "size": 10})).unwrap()["id"].as_u64().unwrap();
        let probe = s.execute("text.create", &json!({"x": 10, "y": 200, "text": unit, "size": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [probe]})).unwrap();
        let pg = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
        let pl = lines_in(&s, pg).into_iter().next().unwrap();
        let tracking = -(super::space_advance(&pl.face) / pl.face.units_per_em() * 1000.0 * times).round();
        s.execute("text.setRangeStyle", &json!({"id": id, "tracking": tracking})).unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
        let mut budget = 100_000;
        let mut l = lines_in(&s, g).into_iter().next().unwrap().tracked(false, &mut budget);
        assert_eq!((l.text.as_str(), l.tracking), (text.as_str(), tracking), "{times}");
        l.matches[0].gid += 1;
        let mut unmatched = vec![];
        let out = super::verified(vec![l], false, &Default::default(), &mut unmatched);
        assert_eq!(unmatched.len(), 1, "{times}");
        let texts: Vec<(&str, f64)> = out.iter().map(|l| (l.text.as_str(), l.tracking)).collect();
        assert_eq!(texts, vec![(&text[1..], tracking)], "{times}");
    }
}

#[test]
fn a_long_rest_with_a_positive_pair_kerning_that_matches_a_space_gains_no_space_after_a_split() {
    // The font adds 120 units to each i before an i. Tracking that leaves a space 120 wide makes the
    // gap a kerned pair leaves the same as the gap a word space leaves; the joined reading wins the
    // tie, as it does for the glyphs the tracking is measured from.
    use vectorcraft_text::test_fonts::{POSITIVE_KERNING_FAMILY, POSITIVE_KERNING_UNITS, positive_kerning_font};

    vectorcraft_text::FontDb::global().add_font(positive_kerning_font().unwrap());
    let mut s = session();
    let text = "i".repeat(60);
    let probe = s.execute("text.create", &json!({"x": 10, "y": 200, "text": "i", "size": 10, "font": POSITIVE_KERNING_FAMILY})).unwrap()["id"]
        .as_u64()
        .unwrap();
    s.execute("select.set", &json!({"ids": [probe]})).unwrap();
    let pg = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let pl = lines_in_family(&s, pg, Some(POSITIVE_KERNING_FAMILY)).into_iter().next().unwrap();
    let space = super::space_advance(&pl.face) / pl.face.units_per_em() * 1000.0;
    let tracking = (f64::from(POSITIVE_KERNING_UNITS) - space).round();
    assert!(space + tracking >= space / 2.0, "the space must stay at least half its width: {space} {tracking}");
    let id = s.execute("text.create", &json!({"x": 10, "y": 100, "text": text, "size": 10, "font": POSITIVE_KERNING_FAMILY})).unwrap()["id"]
        .as_u64()
        .unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "tracking": tracking})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let mut budget = 100_000;
    let mut l = lines_in_family(&s, g, Some(POSITIVE_KERNING_FAMILY)).into_iter().next().unwrap().tracked(false, &mut budget);
    assert_eq!((l.text.as_str(), l.tracking), (text.as_str(), tracking));
    l.matches[0].gid += 1;
    let mut unmatched = vec![];
    let out = super::verified(vec![l], false, &Default::default(), &mut unmatched);
    assert_eq!(unmatched.len(), 1);
    let texts: Vec<(&str, f64)> = out.iter().map(|l| (l.text.as_str(), l.tracking)).collect();
    assert_eq!(texts, vec![(&text[1..], tracking)]);
}

#[test]
fn a_long_rest_with_a_positive_pair_kerning_that_matches_a_space_gains_no_space_when_the_budget_runs_short() {
    // As above, with a measuring budget that covers the tracking's measure but not the layout of
    // the pairs after the glyphs measured: those pairs still read no space.
    use vectorcraft_text::test_fonts::{POSITIVE_KERNING_FAMILY, POSITIVE_KERNING_UNITS, positive_kerning_font};

    vectorcraft_text::FontDb::global().add_font(positive_kerning_font().unwrap());
    let mut s = session();
    let text = "i".repeat(60);
    let probe = s.execute("text.create", &json!({"x": 10, "y": 200, "text": "i", "size": 10, "font": POSITIVE_KERNING_FAMILY})).unwrap()["id"]
        .as_u64()
        .unwrap();
    s.execute("select.set", &json!({"ids": [probe]})).unwrap();
    let pg = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let pl = lines_in_family(&s, pg, Some(POSITIVE_KERNING_FAMILY)).into_iter().next().unwrap();
    let space = super::space_advance(&pl.face) / pl.face.units_per_em() * 1000.0;
    let tracking = (f64::from(POSITIVE_KERNING_UNITS) - space).round();
    let id = s.execute("text.create", &json!({"x": 10, "y": 100, "text": text, "size": 10, "font": POSITIVE_KERNING_FAMILY})).unwrap()["id"]
        .as_u64()
        .unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "tracking": tracking})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let mut budget = 100_000;
    let l = lines_in_family(&s, g, Some(POSITIVE_KERNING_FAMILY)).into_iter().next().unwrap().tracked(false, &mut budget);
    assert_eq!((l.text.as_str(), l.tracking), (text.as_str(), tracking));
    // What measuring the tracking of the rest's first 32 glyphs takes.
    let span = super::MEASURE_SPAN;
    let mut measure = 100_000;
    let measured = l.respaced(1, 1 + span, 0.0).unwrap().tracked_reaching(false, &mut measure, 59);
    assert_eq!(measured.tracking, tracking);
    let measure = 100_000 - measure;
    // The pairs after the glyphs measured take three characters each.
    let pairs = (60 - 1 - span + 1) * 3;
    for short in (0..pairs).step_by(7) {
        let mut track_budget = (span + measure + short).max(span * 6);
        let (mut glyphs, mut remeasured) = (100_000, 100_000);
        let r = super::rest_after_split(&l, 1, false, &mut glyphs, &mut remeasured, &mut track_budget).unwrap();
        assert_eq!(r.text, text[1..], "a budget {short} short of the pairs");
    }
}

#[test]
fn a_word_space_after_a_glyph_kerned_against_it_reads_as_one_space_past_the_glyphs_measured() {
    // The font adds 130 units to an i before a space, so the gap before the next glyph is more than
    // one and a half spaces wide; the distance the pair with one space between them is laid out at
    // fits one space.
    use vectorcraft_text::test_fonts::{SPACE_KERNING_FAMILY, space_kerning_font};

    vectorcraft_text::FontDb::global().add_font(space_kerning_font().unwrap());
    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 10, "y": 100, "text": "ii ii", "size": 10, "font": SPACE_KERNING_FAMILY})).unwrap()["id"]
        .as_u64()
        .unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let l = lines_in_family(&s, g, Some(SPACE_KERNING_FAMILY)).into_iter().next().unwrap();
    assert_eq!(l.pieces.len(), 4);
    let mut r = l.respaced(0, 2, 0.0).unwrap();
    let mut budget = 1_000;
    let steps = r.pair_steps(&l.matches[1..], false, &mut budget).unwrap();
    for (j, (id, m)) in l.pieces.iter().zip(&l.matches).skip(2).enumerate() {
        r.push_joined(*id, m, steps.get(j).copied());
    }
    assert_eq!(r.text, "ii ii");
}

#[test]
fn a_word_space_after_a_glyph_kerned_toward_it_is_kept_past_the_glyphs_measured() {
    // The font takes 130 units off an i before a space, so the gap before the next glyph is under
    // half a space wide; the distance the pair with one space between them is laid out at fits it.
    use vectorcraft_text::test_fonts::{SPACE_NARROWING_FAMILY, space_narrowing_font};

    vectorcraft_text::FontDb::global().add_font(space_narrowing_font().unwrap());
    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 10, "y": 100, "text": "ii ii", "size": 10, "font": SPACE_NARROWING_FAMILY})).unwrap()["id"]
        .as_u64()
        .unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let l = lines_in_family(&s, g, Some(SPACE_NARROWING_FAMILY)).into_iter().next().unwrap();
    assert_eq!(l.pieces.len(), 4);
    let mut r = l.respaced(0, 2, 0.0).unwrap();
    let mut budget = 1_000;
    let steps = r.pair_steps(&l.matches[1..], false, &mut budget).unwrap();
    for (j, (id, m)) in l.pieces.iter().zip(&l.matches).skip(2).enumerate() {
        r.push_joined(*id, m, steps.get(j).copied());
    }
    assert_eq!(r.text, "ii ii");
}

#[test]
fn a_long_tightly_tracked_rest_keeps_its_word_spaces_after_a_split() {
    // Tracking as tight as a space is wide leaves the space no advance, and only the kerning it
    // breaks shows it is there: the word space past the glyphs the rest's tracking is measured
    // from is read by that measure too.
    let mut s = session();
    let text = format!("{} {}", "AV".repeat(20), "AV".repeat(5));
    let id = s.execute("text.create", &json!({"x": 10, "y": 100, "text": text, "size": 10})).unwrap()["id"].as_u64().unwrap();
    let face = text_of(&s, id).runs[0].style.font_family.clone();
    let probe = s.execute("text.create", &json!({"x": 10, "y": 200, "text": "AV", "size": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [probe]})).unwrap();
    let pg = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let pl = lines_in(&s, pg).into_iter().next().unwrap();
    assert_eq!(pl.face.family, face);
    let tracking = -(super::space_advance(&pl.face) / pl.face.units_per_em() * 1000.0).round();
    s.execute("text.setRangeStyle", &json!({"id": id, "tracking": tracking})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let mut budget = 100_000;
    let mut l = lines_in(&s, g).into_iter().next().unwrap().tracked(false, &mut budget);
    assert_eq!((l.text.as_str(), l.tracking), (text.as_str(), tracking));
    l.matches[0].gid += 1;
    let mut unmatched = vec![];
    let out = super::verified(vec![l], false, &Default::default(), &mut unmatched);
    assert_eq!(unmatched.len(), 1);
    let texts: Vec<(&str, f64)> = out.iter().map(|l| (l.text.as_str(), l.tracking)).collect();
    assert_eq!(texts, vec![(&text[1..], tracking)]);
}

#[test]
fn lines_stay_point_type_past_the_text_wrap_limit_of_their_layer() {
    // A Text Wrap object above the lines that moves no glyph, on their layer or on another one,
    // with the limit lowered to nothing: only on their layer does it count.
    for same_layer in [true, false] {
        let mut s = session();
        let text = "First line\nSecond one";
        let id = s.execute("text.create", &json!({"x": 40, "y": 100, "text": text, "size": 24})).unwrap()["id"].as_u64().unwrap();
        let before = text_of(&s, id);
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
        if !same_layer {
            // Area type below the Text Wrap object on the other layer: work there, none on this one.
            s.execute("layer.new", &json!({})).unwrap();
            let other = s.execute("text.create", &json!({"x": 450, "y": 300, "text": "Other", "size": 12})).unwrap()["id"].as_u64().unwrap();
            s.execute("type.convertToAreaType", &json!({"ids": [other]})).unwrap();
        }
        let rect = s.execute("shape.rectangle", &json!({"x": 500, "y": 330, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.textWrap.make", &json!({"ids": [rect]})).unwrap();
        s.execute("select.set", &json!({"ids": [g]})).unwrap();
        super::WRAP_LIMIT.with(|c| c.set(0));
        let r = s.execute("type.retype", &json!({}));
        super::WRAP_LIMIT.with(|c| c.set(super::MAX_WRAP_WORK));
        let r = r.unwrap();
        assert_eq!(r["texts"], json!([text]), "{r}");
        assert_eq!(r["fonts"][0]["area"], json!(!same_layer), "{same_layer}: {r}");
        assert_same_places(&before, &text_of(&s, r["ids"][0].as_u64().unwrap()));
    }
}

#[test]
fn image_letters_no_candidate_matched_are_compared_with_the_other_loaded_faces() {
    // Past the faces Retype compares first, a loaded copy of Source Sans 3 holds the image's
    // letters.
    let mut s = session();
    let (img, _) = lettering(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    let (pieces, _, _) = super::retype_pieces(&s.doc().unwrap().doc, &[NodeId(img)], Some(128)).unwrap();
    assert!(pieces.len() >= 4 && pieces.iter().all(|pc| pc.image.is_some()), "{}", pieces.len());
    let db = vectorcraft_text::FontDb::with_font_dirs(vec![vectorcraft_testkit::temp_dir("retype-letters-rest")]);
    let compared: Vec<u32> = db.loaded_faces().iter().map(|f| f.id()).collect();
    db.add_font(vectorcraft_text::test_fonts::named_copy(false, ("Retype Rest S", "Regular", "Version 1.000", "RetypeRestS-Regular")).unwrap());
    let found = vec![vec![]; pieces.len()];
    let rest = |compared: &[u32]| {
        let (faces, left, _) = super::loaded_rest_for_letters(&db, &pieces, &found, super::image::DEFAULT_TOLERANCE, compared).unwrap();
        (faces.iter().map(|f| f.family.clone()).collect::<Vec<_>>(), left.len())
    };
    assert_eq!(rest(&compared), (vec!["Retype Rest S".to_string()], 0));
    // A face compared already is not compared again, and every letter is left.
    let every: Vec<u32> = db.loaded_faces().iter().map(|f| f.id()).collect();
    assert_eq!(rest(&every), (vec![], pieces.len()));
}

#[test]
fn light_type_from_a_colorized_image_takes_a_tint_of_its_paint() {
    use vectorcraft_color::{Color, Paint};
    let mut s = session();
    let img = light_lettering(&mut s);
    // The fill of each letter read from the image while it is colorized with `paint`, opaque or not,
    // overprinting with its white pixels clear on the canvas or not.
    let mut fills = |paint: &Paint, opaque: bool, clear_on_screen: bool| -> Vec<Paint> {
        s.edit("test", |d, _| {
            let mut extras = d.node_mut(NodeId(img)).unwrap().extras_mut();
            extras.colorize = Some(Box::new(paint.clone()));
            extras.colorize_opaque = opaque;
            (extras.colorize_overprint, extras.colorize_clear_on_screen) = (clear_on_screen, clear_on_screen);
            Ok(())
        })
        .unwrap();
        let (pieces, ..) = super::retype_pieces(&s.doc().unwrap().doc, &[NodeId(img)], Some(128)).unwrap();
        pieces.iter().map(|pc| pc.appearance.fill_paint()).collect()
    };
    let blue = Color::rgb8(20, 40, 200);
    for swatch in [None, Some("Bay Ink".to_string())] {
        // The blue shows on the black background, and the white letters stay white.
        let opaque = fills(&Paint::Solid { color: blue, swatch: swatch.clone(), tint: 1.0 }, true, false);
        assert_eq!(opaque.len(), 4, "T, y, p and e");
        for fill in opaque {
            let Paint::Solid { color, swatch: linked, tint } = fill else { panic!("a solid fill") };
            let [r, g, b] = color.to_rgb();
            assert!(r.min(g).min(b) >= 0.95, "{color:?}");
            assert_eq!(linked, swatch);
            assert!(if swatch.is_some() { tint < 0.05 } else { tint == 1.0 }, "{tint}");
        }
    }
    // An image that is not opaque, or not on the canvas, leaves its white pixels clear: the letters
    // have no color, and the blue parts are read.
    let paint = Paint::solid(blue);
    for (opaque, clear_on_screen) in [(false, false), (true, true)] {
        let clear = fills(&paint, opaque, clear_on_screen);
        assert!(!clear.is_empty(), "opaque: {opaque}");
        for fill in clear {
            assert_eq!(fill, paint, "opaque: {opaque}");
        }
    }
}

#[test]
fn lettering_is_light_on_a_mostly_dark_or_a_clear_background() {
    use super::image::{Backdrop, light_ink};
    const DARK: [u8; 4] = [30, 30, 30, 255];
    const LIGHT: [u8; 4] = [220, 220, 220, 255];
    const CLEAR: [u8; 4] = [0, 0, 0, 0];
    let within = |x: u32, y: u32, pad: u32| (pad..20 - pad).contains(&x) && (pad..20 - pad).contains(&y);
    // The background, the ink on it, how far the ink is from the border, the threshold, and what the
    // lettering stands on when it is light.
    for (background, ink, pad, threshold, backdrop) in [
        (DARK, LIGHT, 6, 128, Some(Backdrop::Dark)),
        (LIGHT, DARK, 6, 128, None),
        // A light page in a dark frame, and a dark one in a light frame.
        (DARK, LIGHT, 1, 128, None),
        (LIGHT, DARK, 1, 128, None),
        (CLEAR, LIGHT, 6, 128, Some(Backdrop::Clear)),
        (CLEAR, DARK, 6, 128, None),
        // No pixel is light, none is anything else, or none is ink.
        (DARK, DARK, 6, 128, None),
        (LIGHT, LIGHT, 6, 128, None),
        (DARK, LIGHT, 6, 240, None),
        (DARK, LIGHT, 6, 0, None),
        (CLEAR, LIGHT, 6, 0, None),
        (CLEAR, CLEAR, 6, 128, None),
    ] {
        let raster = vectorcraft_trace::Raster::from_fn(20, 20, |x, y| if within(x, y, pad) { ink } else { background });
        assert_eq!(light_ink(&raster, threshold).unwrap(), backdrop, "{ink:?} on {background:?}, {pad} px in, at {threshold}");
    }
    // Dark lettering on a light label with a clear background stays dark.
    let label = vectorcraft_trace::Raster::from_fn(20, 20, |x, y| match (within(x, y, 8), within(x, y, 3)) {
        (true, _) => DARK,
        (_, true) => LIGHT,
        _ => CLEAR,
    });
    assert_eq!(light_ink(&label, 128).unwrap(), None);
    // Light lettering on a dark badge whose rounded corners are clear.
    let badge = vectorcraft_trace::Raster::from_fn(20, 20, |x, y| match (within(x, y, 6), (3..17).contains(&x) || (3..17).contains(&y)) {
        (true, _) => LIGHT,
        (_, true) => DARK,
        _ => CLEAR,
    });
    assert_eq!(light_ink(&badge, 128).unwrap(), Some(Backdrop::Dark));
    // One with a clear margin all around: most of the image is dark, and none of its border.
    let inset = vectorcraft_trace::Raster::from_fn(20, 20, |x, y| match (within(x, y, 7), within(x, y, 2)) {
        (true, _) => LIGHT,
        (_, true) => DARK,
        _ => CLEAR,
    });
    assert_eq!(light_ink(&inset, 128).unwrap(), None);
    // A heavy dark E cropped to its edges: its two gaps leave a sixth of the border light. A light
    // one on a clear background covers most of the border.
    let e = |ink: [u8; 4], gap: [u8; 4]| {
        vectorcraft_trace::Raster::from_fn(20, 20, |x, y| if x >= 6 && ((3..9).contains(&y) || (11..17).contains(&y)) { gap } else { ink })
    };
    assert_eq!(light_ink(&e(DARK, LIGHT), 128).unwrap(), None);
    assert_eq!(light_ink(&e(LIGHT, CLEAR), 128).unwrap(), Some(Backdrop::Clear));
    // A light card whose corners are clear is no lettering.
    let card = vectorcraft_trace::Raster::from_fn(20, 20, |x, y| if (3..17).contains(&x) || (3..17).contains(&y) { LIGHT } else { CLEAR });
    assert_eq!(light_ink(&card, 128).unwrap(), None);
    let empty = vectorcraft_trace::Raster::from_fn(0, 0, |_, _| DARK);
    assert_eq!(light_ink(&empty, 128).unwrap(), None);
}

#[test]
fn heavy_light_lettering_on_a_clear_background_is_read_as_light() {
    use super::image::{Ink, ink_parts};
    const CLEAR: [u8; 4] = [0, 0, 0, 0];
    // A light block with this many small counters: on black these are labels with dark text.
    for counters in [1, 3] {
        let ink = |x: u32, y: u32| {
            let counter = (30..50).contains(&y) && x >= 40 && (x - 40) % 15 < 6 && (x - 40) / 15 < counters;
            (30..90).contains(&x) && (20..60).contains(&y) && !counter
        };
        let on = |background: [u8; 4]| {
            let raster = vectorcraft_trace::Raster::from_fn(120, 80, |x, y| if ink(x, y) { [255, 255, 255, 255] } else { background });
            let (parts, read) = ink_parts(&raster, 128, true).unwrap();
            (parts.len(), read)
        };
        assert_eq!(on(CLEAR), (1, Ink::light(128)), "{counters} counters");
        // The background and each counter are dark parts.
        assert_eq!(on([0, 0, 0, 255]), (counters as usize + 1, Ink::dark(128)), "{counters} counters");
    }
}

/// A dark hyphen cropped to its edges with one lighter edge pixel: the tracer drops a light part that
/// small, so the hyphen is the ink.
#[test]
fn a_dark_stroke_cropped_to_its_edges_is_read_as_dark() {
    use super::image::{Backdrop, Ink, ink_parts, light_ink};
    for speck in [(0, 0), (10, 3)] {
        let hyphen = vectorcraft_trace::Raster::from_fn(24, 8, |x, y| if (x, y) == speck { [200, 200, 200, 255] } else { [0, 0, 0, 255] });
        assert_eq!(light_ink(&hyphen, 128).unwrap(), Some(Backdrop::Dark), "{speck:?}");
        let (parts, read) = ink_parts(&hyphen, 128, true).unwrap();
        assert_eq!((parts.len(), read), (1, Ink::dark(128)), "{speck:?}");
    }
}

#[test]
fn dark_lettering_on_a_light_panel_in_a_dark_image_is_read_as_dark() {
    use super::image::{Ink, ink_parts};
    let within = |x: u32, y: u32, across: std::ops::Range<u32>, down: std::ops::Range<u32>| across.contains(&x) && down.contains(&y);
    let from_center = |x: u32, y: u32| (f64::from(x) - 59.5).hypot(f64::from(y) - 39.5);
    // The first `n` of three upright bars, as text.
    let bar = |x: u32, y: u32, n: u32| (30..50).contains(&y) && x >= 40 && (x - 40) % 15 < 6 && (x - 40) / 15 < n;
    type Shape<'a> = &'a dyn Fn(u32, u32) -> bool;
    let card: Shape = &|x, y| within(x, y, 30..90, 20..60);
    let disc: Shape = &|x, y| from_center(x, y) < 32.0;
    let disc_and_speck: Shape = &|x, y| disc(x, y) || within(x, y, 5..8, 5..7);
    let round_letter: Shape = &|x, y| (20.0..32.0).contains(&from_center(x, y));
    let narrow_letter: Shape = &|x, y| within(x, y, 48..72, 20..60) && !within(x, y, 54..66, 26..54);
    let turned_card: Shape = &|x, y| (f64::from(x) - 59.5).abs() + (f64::from(y) - 39.5).abs() < 36.0;
    let heavy_letters: Shape = &|x, y| {
        let letter = |left: u32| within(x, y, left..left + 24, 20..60) && !within(x, y, left + 8..left + 16, 35..45);
        letter(30) || letter(66)
    };
    let framed: Shape = &|x, y| within(x, y, 10..110, 10..70) && !within(x, y, 13..107, 13..67) || bar(x, y, 3);
    // Cards with three such bars, too far apart for either to hold the other.
    let page =
        |x: u32, y: u32, left: u32| within(x, y, left..left + 45, 20..60) && !((30..50).contains(&y) && x >= left + 6 && (x - left - 6) % 15 < 6);
    let two_pages: Shape = &|x, y| page(x, y, 10) || page(x, y, 65);
    let page_and_block: Shape = &|x, y| page(x, y, 10) || within(x, y, 65..110, 20..60);
    // The card with holes across `holes` and down `down`.
    let pierced = |x: u32, y: u32, holes: &[std::ops::Range<u32>], down: std::ops::Range<u32>| {
        card(x, y) && !(down.contains(&y) && holes.iter().any(|hole| hole.contains(&x)))
    };
    // 58% inked with three holes and with two, and 40% inked with three.
    let heavy_page: Shape = &|x, y| pierced(x, y, &[34..48, 53..67, 72..86], 28..52);
    let two_heavy_bars: Shape = &|x, y| pierced(x, y, &[34..55, 65..86], 28..52);
    let grid: Shape = &|x, y| pierced(x, y, &[33..48, 52..67, 71..86], 24..56);
    // The light shape on black, how many dark bars it carries, whether its image paints its light
    // pixels, and how many parts of which ink are read.
    for (name, shape, bars, paints_light, count, ink) in [
        // The bars are read with the background.
        ("card", card, 1, true, 2, Ink::dark(128)),
        ("card", card, 2, true, 3, Ink::dark(128)),
        ("card", card, 3, true, 4, Ink::dark(128)),
        ("disc", disc, 1, true, 2, Ink::dark(128)),
        ("disc and speck", disc_and_speck, 1, true, 2, Ink::dark(128)),
        ("disc", disc, 3, true, 4, Ink::dark(128)),
        ("turned card", turned_card, 3, true, 4, Ink::dark(128)),
        // Three holes make a page of a part that is under three quarters inked or has other light
        // ink beside it.
        ("two pages", two_pages, 0, true, 7, Ink::dark(128)),
        ("heavy page", heavy_page, 0, true, 4, Ink::dark(128)),
        // Two holes do not, nor do three in a part under half inked, nor a page with less light ink
        // than the rest of the image.
        ("two heavy bars", two_heavy_bars, 0, true, 1, Ink::light(128)),
        ("grid", grid, 0, true, 1, Ink::light(128)),
        ("page and block", page_and_block, 0, true, 2, Ink::light(128)),
        // A solid shape, letters with counters, and letters in a frame are light ink.
        ("heavy letters", heavy_letters, 0, true, 2, Ink::light(128)),
        ("card", card, 0, true, 1, Ink::light(128)),
        ("round letter", round_letter, 0, true, 1, Ink::light(128)),
        ("narrow letter", narrow_letter, 0, true, 1, Ink::light(128)),
        ("framed bars", framed, 0, true, 4, Ink::light(128)),
        // The background and the counter.
        ("round letter", round_letter, 0, false, 2, Ink::dark(128)),
    ] {
        // White, and a color whose gray is 128 and so is that of its negative.
        for light in [[255, 255, 255, 255], [135, 123, 131, 255]] {
            let raster = vectorcraft_trace::Raster::from_fn(120, 80, |x, y| if shape(x, y) && !bar(x, y, bars) { light } else { [0, 0, 0, 255] });
            let (parts, read) = ink_parts(&raster, 128, paints_light).unwrap();
            assert_eq!((parts.len(), read), (count, ink), "{name} in {light:?}, {bars} bars, light pixels painted: {paints_light}");
        }
    }
}

#[test]
fn light_ink_takes_the_mean_color_of_its_solid_pixels() {
    use kurbo::{Rect, Shape};
    use vectorcraft_color::Color;
    let profile = vectorcraft_doc::source_icc::SampleProfile::resolve(None, true);
    let color = |raster: &vectorcraft_trace::Raster, letters: &[kurbo::BezPath]| {
        super::image::profiled_ink_color(raster, super::image::Ink::light(128), letters, &profile, None).unwrap()
    };
    let letter = [Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1)];
    // A column of dark pixels and one of edge pixels beside the solid light ones.
    let mixed = vectorcraft_trace::Raster::from_fn(10, 10, |x, _| match x {
        0 => [10, 10, 10, 255],
        1 => [150, 150, 150, 255],
        _ => [240, 230, 200, 255],
    });
    assert_eq!(color(&mixed, &letter), Color::rgb8(240, 230, 200));
    let midtone = vectorcraft_trace::Raster::from_fn(10, 10, |x, y| if (x, y) == (5, 5) { [255; 4] } else { [255, 165, 0, 255] });
    assert_eq!(color(&midtone, &letter), Color::rgb8(255, 166, 3));
    let edges = vectorcraft_trace::Raster::from_fn(10, 10, |_, _| [150, 150, 150, 255]);
    assert_eq!(color(&edges, &letter), Color::rgb8(150, 150, 150));
    assert_eq!(color(&edges, &[]), Color::rgb8(255, 255, 255));
}

#[test]
fn outlines_and_image_letters_share_the_near_keys() {
    use vectorcraft_text::retype::{MAX_NEAR_KEYS, NearKey};
    let keys = |from: usize, n: usize| -> Vec<NearKey> { (from..from + n).map(|i| NearKey { contours: 1, compact: i as f64 }).collect() };
    // Both past half the room: each keeps its first half.
    let (outline, image) = (keys(0, MAX_NEAR_KEYS), keys(10_000, 600));
    let merged = super::merged_near_keys(outline.clone(), image.clone());
    assert_eq!(merged.len(), MAX_NEAR_KEYS);
    assert_eq!(merged[..MAX_NEAR_KEYS / 2], outline[..MAX_NEAR_KEYS / 2]);
    assert_eq!(merged[MAX_NEAR_KEYS / 2..], image[..MAX_NEAR_KEYS / 2]);
    // A side with few keys keeps them all, and the other takes the rest of the room.
    let merged = super::merged_near_keys(outline.clone(), keys(10_000, 10));
    assert_eq!(merged.len(), MAX_NEAR_KEYS);
    assert_eq!(merged[MAX_NEAR_KEYS - 10..], keys(10_000, 10)[..]);
    let merged = super::merged_near_keys(keys(0, 3), keys(10_000, 2000));
    assert_eq!(merged.len(), MAX_NEAR_KEYS);
    assert_eq!(merged[..3], keys(0, 3)[..]);
    // A key both sides have is kept once.
    assert_eq!(super::merged_near_keys(keys(0, 3), keys(1, 3)), keys(0, 4));
    // Room the shared keys leave free goes to the outlines' next keys.
    let merged = super::merged_near_keys(outline.clone(), keys(0, 600));
    assert_eq!(merged, outline);
    // Only the allocated image prefix participates, including keys shared with outlines.
    let image: Vec<_> = keys(0, 400).into_iter().chain(keys(10_000, 200)).collect();
    let merged = super::merged_near_keys(outline.clone(), image);
    assert_eq!(merged.len(), MAX_NEAR_KEYS);
    assert_eq!(merged.iter().filter(|k| k.compact < 10_000.0).count(), MAX_NEAR_KEYS - (MAX_NEAR_KEYS / 2 - 400));
    assert!(!merged.contains(&keys(10_112, 1)[0]));
}

/// The family of [`mirrored_letter_font`].
const MIRRORED_LETTER_FAMILY: &str = "Retype Mirrored Crowd";

/// A face of `count` glyphs, each `letter` (in document space, y down) turned by another angle and
/// mirrored, mapped to the Yi syllables from U+A000 on (private-use characters are not matched). A
/// mirror image is no turn of the letter, so these glyphs are close in proportion but do not fit.
fn mirrored_letter_font(letter: &kurbo::BezPath, count: usize) -> Vec<u8> {
    use kurbo::{Affine, Shape};
    let bb = letter.bounding_box();
    // Written y down where the font is y up: each glyph is the letter mirrored top to bottom.
    let at = Affine::translate((350.0, 350.0)) * Affine::scale(600.0 / bb.height()) * Affine::translate(-bb.center().to_vec2());
    let glyphs: Vec<vectorcraft_text::FileGlyph> = (0..count)
        .map(|i| vectorcraft_text::FileGlyph {
            ch: char::from_u32(0xA000 + i as u32).unwrap(),
            outline: Affine::rotate_about(std::f64::consts::TAU * i as f64 / count as f64, kurbo::Point::new(350.0, 350.0)) * at * letter.clone(),
            advance: 700.0,
        })
        .collect();
    let info = vectorcraft_text::FileFontInfo {
        family: MIRRORED_LETTER_FAMILY.into(),
        style: "Regular".into(),
        postscript: "RetypeMirroredCrowd-Regular".into(),
        ascent: 900.0,
        descent: -200.0,
        fs_type: None,
    };
    vectorcraft_text::build_file_font(&info, &glyphs).unwrap()
}

#[test]
fn a_traced_letter_whose_closest_outlines_are_all_other_faces_glyphs_is_matched_in_its_neighbors_face() {
    use kurbo::Shape;
    let mut s = session();
    let (img, _) = lettering(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    let threshold = super::image::threshold_param("type.retype", &json!({})).unwrap();
    let (mut letters, ..) = super::retype_pieces(&s.doc().unwrap().doc, &[NodeId(img)], Some(threshold)).unwrap();
    letters.sort_by(|a, b| a.path.bounding_box().x0.total_cmp(&b.path.bounding_box().x0));
    assert_eq!(letters.len(), 4, "T, y, p and e");
    let y = letters[1].path.clone();
    let db = vectorcraft_text::FontDb::global();
    // The crowd has more outlines close to the y than near matching can compare.
    db.add_font(mirrored_letter_font(&y, 320));
    let (crowd, source) = (db.face(MIRRORED_LETTER_FAMILY, "Regular").unwrap(), db.face("Source Sans 3", "Regular").unwrap());
    let tolerance = super::image::DEFAULT_TOLERANCE;
    let (keys, near) = super::lookup_keys(letters.iter().map(|pc| (&pc.path, &[][..])), tolerance);
    let build = |faces| vectorcraft_text::retype::RetypeIndex::build_near(db, faces, &keys, &near);
    let index = build(vec![source.clone(), crowd]);
    let groups = vec![vec![]; letters.len()];
    let (mut found, _) = super::match_pieces(&letters, &groups, &[&index], 0.0, tolerance, None, false);
    assert!(found[1].is_empty(), "the y matches nothing in the first index");
    let build_shared = |faces, near: &[vectorcraft_text::retype::NearKey]| {
        vectorcraft_text::retype::RetypeIndex::build_near(db, faces, &std::collections::BTreeSet::new(), near)
    };
    let mut no_votes = vec![vec![]; letters.len()];
    assert!(super::matched_in_shared_faces(&letters, &mut no_votes, |_, _| panic!("no faces to index"), 0.0, tolerance).is_empty());
    let mut empty_index = found.clone();
    assert!(super::matched_in_shared_faces(&letters, &mut empty_index, |_, _| Default::default(), 0.0, tolerance).is_empty());
    assert!(empty_index[1].is_empty(), "a failed retry leaves the shape unmatched");
    let rescued = super::matched_in_shared_faces(&letters, &mut found, build_shared, 0.0, tolerance);
    assert!(
        rescued.contains(&1) && found[1].iter().flatten().any(|m| m.face.id() == source.id() && m.ch == 'y'),
        "shared-face matching finds the Source Sans 3 y"
    );
    // The T, p and e are glyphs of Source Sans 3, so the y is looked for among its glyphs too. Both
    // families are named, so both are among the faces compared first, whatever else is loaded.
    let r = s.execute("type.retype", &json!({"installed": false, "fonts": ["Source Sans 3", MIRRORED_LETTER_FAMILY]})).unwrap();
    assert_eq!(r["texts"], json!(["Type"]), "{r}");
    assert_eq!((r["unmatched"].clone(), r["imageLettersUnmatched"].clone()), (json!([]), json!(0)), "{r}");

    letters[2].path = kurbo::BezPath::new();
    letters[2].image = None;
    for i in 0..9 {
        let x = f64::from(i) * 10.0;
        letters[2].path.extend(kurbo::Rect::new(x, 0.0, x + 5.0, 5.0).to_path(0.1).iter());
    }
    found[2].clear();
    let rescued = super::matched_in_shared_faces(&letters[1..3], &mut found[1..3], |_, _| panic!("unexpected index build"), tolerance, tolerance);
    assert!(rescued.is_empty());
}

/// The T and the y of "Type" traced from an image, and the y as an outline without a fill. Only near
/// matching finds these shapes, as their contours are traced ones.
fn traced_t_and_y(s: &mut Session) -> (super::Piece, super::Piece, super::Piece) {
    use kurbo::Shape;
    let (img, _) = lettering(s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    let (mut letters, ..) = super::retype_pieces(&s.doc().unwrap().doc, &[NodeId(img)], Some(128)).unwrap();
    letters.sort_by(|a, b| a.path.bounding_box().x0.total_cmp(&b.path.bounding_box().x0));
    assert_eq!(letters.len(), 4, "T, y, p and e");
    let (t, y) = (letters[0].clone(), letters[1].clone());
    let outline = super::Piece { image: None, filled: false, ..y.clone() };
    (t, y, outline)
}

#[test]
fn outlines_that_use_up_the_comparisons_leave_an_image_letter_its_share() {
    use vectorcraft_text::{
        FontDb,
        retype::{NEAR_WORK, RetypeIndex},
    };
    let mut s = session();
    let (_, letter, outline) = traced_t_and_y(&mut s);
    let db = FontDb::with_font_dirs(vec![]);
    let tolerance = super::image::DEFAULT_TOLERANCE;
    let (keys, near) = super::lookup_keys(std::iter::once((&letter.path, &[][..])), tolerance);
    // What matches with `work` comparisons, whether they ran out, and how many were made.
    let matched = |pieces: &[super::Piece], kept: bool, work: u64| {
        let index = RetypeIndex::build_near(&db, db.face("Source Sans 3", "Regular"), &keys, &near).with_near_work(work);
        let groups = vec![vec![]; pieces.len()];
        let (found, ran_out) = super::match_pieces(pieces, &groups, &[&index], tolerance, tolerance, None, kept);
        let found: Vec<bool> = found.iter().map(|parts| !parts.is_empty()).collect();
        (found, ran_out, work - index.near_work_left())
    };
    let alone = |pc: &super::Piece| {
        let (found, ran_out, made) = matched(std::slice::from_ref(pc), false, NEAR_WORK);
        assert!(found == [true] && ran_out == super::RanOut::default() && made > 0, "the shape alone matches nearly");
        made
    };
    let one = alone(&letter).max(alone(&outline));
    // Eight outlines come before the letter, with comparisons for three shapes.
    let mut pieces = vec![outline; 8];
    pieces.push(letter);
    let (found, ran_out, _) = matched(&pieces, false, 3 * one);
    assert!(found[0] && !found[7], "the outlines have comparisons for the first ones only: {found:?}");
    assert!(found[8], "the image letter has its share");
    assert!(ran_out.limited && ran_out.cut.is_empty(), "the result names the limit: {ran_out:?}");
    // The outlines past their half take what the letter leaves.
    let (found, ran_out, _) = matched(&pieces, false, 12 * one);
    assert_eq!((found, ran_out), (vec![true; 9], super::RanOut::default()));
    // Letters in the images' other ink are matched first: the outlines cut short are named for later.
    let (found, ran_out, made) = matched(&pieces, true, 12 * one);
    assert!(found[8] && !found[7] && !ran_out.limited, "{found:?}");
    assert_eq!(ran_out.cut.last(), Some(&7), "{ran_out:?}");
    assert!(made < 12 * one, "{made} of {}", 12 * one);
}

/// Outlines that only ran out of comparisons are not looked for in other fonts, and the comparisons that
/// shows take none from the letters read after them.
#[test]
fn outlines_cut_short_that_match_after_all_are_not_searched_for() {
    use vectorcraft_text::{
        FontDb,
        retype::{NEAR_WORK, RetypeIndex},
    };
    let mut s = session();
    let (_, letter, outline) = traced_t_and_y(&mut s);
    let db = FontDb::with_font_dirs(vec![]);
    let tolerance = super::image::DEFAULT_TOLERANCE;
    let (keys, near) = super::lookup_keys(std::iter::once((&letter.path, &[][..])), tolerance);
    let index = |work: u64| RetypeIndex::build_near(&db, db.face("Source Sans 3", "Regular"), &keys, &near).with_near_work(work);
    let whole = index(NEAR_WORK);
    let (found, _) = super::match_pieces(std::slice::from_ref(&outline), &[vec![]], &[&whole], tolerance, tolerance, None, false);
    assert_eq!(found[0].len(), 1, "the outline matches nearly");
    let one = NEAR_WORK - whole.near_work_left();
    let pieces = vec![outline; 8];
    let groups = vec![vec![]; pieces.len()];
    // The outlines have half of the comparisons, and the other half is kept for the other ink.
    let index = index(12 * one);
    let (mut found, ran_out) = super::match_pieces(&pieces, &groups, &[&index], tolerance, tolerance, None, true);
    let unmatched = |found: &[Vec<Vec<super::GlyphMatch>>]| found.iter().filter(|parts| parts.is_empty()).count();
    let (cut, work) = (unmatched(&found), index.near_work_left());
    assert!(cut > 0 && ran_out.cut.len() >= cut, "{cut} of {ran_out:?}");
    assert_eq!(super::left_shapes(&pieces, &groups, &found).len(), cut);
    let matched = super::match_cut_again(&pieces, &groups, &mut found, &ran_out.cut, &index, tolerance).unwrap();
    assert_eq!((matched.len(), index.near_work_left()), (cut, work), "the comparisons go back");
    assert_eq!(super::left_shapes(&pieces, &groups, &found).len(), 0);
    // A later pass that runs out again takes nothing from them.
    let mut later = vec![vec![]; pieces.len()];
    super::keep_matched_again(&mut later, matched.clone());
    assert_eq!(unmatched(&later), pieces.len() - cut);

    let (i, parts) = &matched[0];
    let mut other = parts.clone();
    let earlier_origin = other[0][0].origin;
    let later_origin = earlier_origin + kurbo::Vec2::new(1.0, 0.0);
    other[0] = vec![super::GlyphMatch { origin: later_origin, ..other[0][0].clone() }];
    later[*i] = other;
    let i = *i;
    super::keep_matched_again(&mut later, matched);
    let origins: Vec<_> = later[i][0].iter().map(|m| m.origin).collect();
    assert!(origins.contains(&earlier_origin) && origins.contains(&later_origin), "{origins:?}");
}

/// The command keeps an outline that it left out of the search of other fonts, also when the letters in
/// the other ink take every comparison left.
#[test]
fn an_outline_matched_again_stays_matched_when_the_other_ink_takes_the_comparisons() {
    use kurbo::Shape;
    use vectorcraft_text::{FontDb, retype::NEAR_WORK};
    let mut s = session();
    let (_, letter, outline) = traced_t_and_y(&mut s);
    // Two letters in one outline: the search in the fonts of the shapes beside it compares it whole only.
    let mut path = outline.path.clone();
    path.extend((kurbo::Affine::translate((2.0 * path.bounding_box().width(), 0.0)) * outline.path.clone()).iter());
    let outline = super::Piece { path, ..outline };
    let asked = super::Asked::new(&json!({"fonts": ["Source Sans 3"], "tolerance": super::image::DEFAULT_TOLERANCE})).unwrap();
    let db = FontDb::with_font_dirs(vec![]);
    let scanned: Vec<u32> = db.loaded_faces().iter().map(|f| f.id()).collect();
    let d = &s.doc().unwrap().doc;
    let matched = |outlines: u64, others: usize, work: u64| {
        super::NEAR_LIMIT.with(|limit| limit.set(work));
        let outlines = (0..outlines).map(|i| super::Piece { id: NodeId(1_000_000 + i), ..outline.clone() });
        let others = std::iter::repeat_n(super::Piece { other: Some(0), ..letter.clone() }, others);
        let handed = super::installed::Installed { scanned: scanned.clone(), ..Default::default() };
        super::match_shapes(&db, d, (outlines.chain(others).collect(), false, vec![]), &asked, Some(handed), false).unwrap()
    };
    let left_in = |m: &super::Matched| m.indexes.iter().chain(&m.other.indexes).map(|ix| ix.near_work_left()).sum::<u64>();
    let one = NEAR_WORK - left_in(&matched(1, 0, NEAR_WORK));
    assert!(one > 0, "the outline matches nearly");
    // Half of the comparisons reach six outlines, and the other half the four left.
    let m = matched(10, 40, 12 * one);
    super::NEAR_LIMIT.with(|limit| limit.set(NEAR_WORK));
    let unmatched = m.pieces.iter().zip(&m.found).filter(|(pc, parts)| pc.image.is_none() && parts.is_empty()).count();
    assert_eq!((m.pieces.iter().filter(|pc| pc.image.is_none()).count(), unmatched), (10, 0));
}

fn retry_match(face: std::sync::Arc<vectorcraft_text::FontFace>) -> vectorcraft_text::retype::GlyphMatch {
    vectorcraft_text::retype::GlyphMatch {
        face,
        gid: 1,
        ch: 'T',
        scale: 1.0,
        angle: 0.0,
        origin: kurbo::Point::ORIGIN,
        residual: 0.0,
        exact: true,
        contours: 1,
        alts: vec![],
        alt_residuals: vec![],
        pose_residual: 0.0,
        spread: 1.0,
    }
}

#[test]
fn retry_matches_keep_partial_results_and_take_complete_ones() {
    use vectorcraft_text::{FontDb, retype::GlyphMatch};

    let db = FontDb::with_font_dirs(vec![]);
    let face = db.face("Source Sans 3", "Regular").unwrap();
    let serif = db.face("Source Serif 4", "Regular").unwrap();
    let t = retry_match(face.clone());
    let y = GlyphMatch { ch: 'y', ..t.clone() };
    let turned = GlyphMatch { angle: 1.0, ..t.clone() };
    let serif_t = GlyphMatch { face: serif.clone(), ..t.clone() };
    let near_t = GlyphMatch { exact: false, ..t.clone() };
    let mut parts = vec![vec![t.clone()], vec![y.clone()]];

    assert!(super::apply_retry(&mut parts, vec![vec![near_t, turned, serif_t, y.clone(), y.clone()], vec![y.clone(), t.clone()]], true));
    let matches = |parts: &[Vec<GlyphMatch>]| {
        parts.iter().map(|ms| ms.iter().map(|m| (m.face.id(), m.ch, m.angle, m.exact)).collect::<Vec<_>>()).collect::<Vec<_>>()
    };
    let expected = [
        vec![(face.id(), 'T', 0.0, true), (face.id(), 'y', 0.0, true), (serif.id(), 'T', 0.0, true), (face.id(), 'T', 1.0, true)],
        vec![(face.id(), 'T', 0.0, true), (face.id(), 'y', 0.0, true)],
    ];
    assert_eq!(matches(&parts), expected);

    assert!(!super::apply_retry(&mut parts, vec![vec![t.clone()]], true));
    assert!(!super::apply_retry(&mut parts, vec![], false));
    assert_eq!(matches(&parts), expected);

    assert!(super::apply_retry(&mut parts, vec![vec![y.clone()]], false));
    assert_eq!(matches(&parts), [vec![(face.id(), 'y', 0.0, true)]]);

    parts.clear();
    assert!(super::apply_retry(&mut parts, vec![vec![t]], true));
    assert_eq!(matches(&parts), [vec![(face.id(), 'T', 0.0, true)]]);
}

#[test]
fn spent_retry_keeps_parts_split_at_different_contour_boundaries() {
    use vectorcraft_text::{FontDb, retype::GlyphMatch};

    let db = FontDb::with_font_dirs(vec![]);
    let one = retry_match(db.face("Source Sans 3", "Regular").unwrap());
    let two = GlyphMatch { ch: 'y', contours: 2, ..one.clone() };
    let mut parts = vec![vec![one.clone()], vec![two.clone()]];

    assert!(!super::apply_retry(&mut parts, vec![vec![two], vec![one]], true));
    let candidates: Vec<_> = parts.iter().map(|part| part.iter().map(|m| (m.ch, m.contours)).collect::<Vec<_>>()).collect();
    assert_eq!(candidates, [vec![('T', 1)], vec![('y', 2)]]);
}

#[test]
fn comparison_shares_retry_outlines_from_the_cut_after_image_letters() {
    use vectorcraft_text::{FontDb, retype::RetypeIndex};

    let mut s = session();
    let (_, letter, _) = traced_t_and_y(&mut s);
    let db = FontDb::with_font_dirs(vec![]);
    let (keys, near) = super::lookup_keys(std::iter::once((&letter.path, &[][..])), super::image::DEFAULT_TOLERANCE);
    let index = RetypeIndex::build_near(&db, db.face("Source Sans 3", "Regular"), &keys, &near).with_near_work(14);
    let mut calls = Vec::new();
    let ran_out = super::in_shares(&[0, 1, 2], &[3], false, &[&index], &mut |i, retry| {
        let spent = index.take_near_work([4, 4, 1, 1][i]);
        calls.push((i, retry, spent));
    });

    assert_eq!(calls, [(0, false, 4), (1, false, 3), (2, false, 0), (3, false, 1), (1, true, 4), (2, true, 1)]);
    assert_eq!(ran_out, super::RanOut::default());
}

#[test]
fn outlines_cut_short_take_what_the_other_ink_leaves() {
    use kurbo::Shape;
    use vectorcraft_text::{FontDb, retype::NEAR_WORK};
    let mut s = session();
    let (_, letter, outline) = traced_t_and_y(&mut s);
    // Two letters in one outline: the search in the fonts of the shapes beside it compares it whole only.
    let mut path = outline.path.clone();
    path.extend((kurbo::Affine::translate((2.0 * path.bounding_box().width(), 0.0)) * outline.path.clone()).iter());
    let outline = super::Piece { path, ..outline };
    let other = super::Piece { other: Some(0), ..letter.clone() };
    let asked = super::Asked::new(&json!({"fonts": ["Source Sans 3"], "tolerance": super::image::DEFAULT_TOLERANCE})).unwrap();
    let db = FontDb::with_font_dirs(vec![]);
    let scanned: Vec<u32> = db.loaded_faces().iter().map(|f| f.id()).collect();
    let d = &s.doc().unwrap().doc;
    let matched = |outlines: u64, work: u64| {
        super::NEAR_LIMIT.with(|limit| limit.set(work));
        let outlines = (0..outlines).map(|i| super::Piece { id: NodeId(1_000_000 + i), ..outline.clone() });
        let pieces: Vec<super::Piece> = outlines.chain([letter.clone(), other.clone()]).collect();
        let handed = super::installed::Installed { scanned: scanned.clone(), ..Default::default() };
        super::match_shapes(&db, d, (pieces, false, vec![]), &asked, Some(handed), false).unwrap()
    };
    // What the first index leaves is shared out with those of the other ink.
    let left_in_all = |m: &super::Matched| m.indexes.iter().chain(&m.other.indexes).map(|ix| ix.near_work_left()).sum::<u64>();
    let used = |m: &super::Matched| NEAR_WORK - m.other.used - left_in_all(m);
    let left = |m: &super::Matched| m.pieces.iter().zip(&m.found).filter(|(pc, parts)| pc.image.is_none() && parts.is_empty()).count();

    // What each outline takes, and what the letters in the two inks take.
    let (one, two) = (matched(1, NEAR_WORK), matched(2, NEAR_WORK));
    assert_eq!((left(&one), one.truncated, left(&two), two.truncated), (0, false, 0, false));
    let each = used(&two) - used(&one);
    assert!(each > 0 && one.other.used > 0, "both are matched nearly");
    let count = 12 + (8 * one.other.used + used(&one)) / each;
    // The outlines need three quarters of the comparisons, and the letters leave enough for them.
    let enough = matched(count, count * each / 3 * 4);
    assert_eq!((left(&enough), enough.truncated), (0, false), "{count} outlines");
    // The outlines need more than all of the comparisons.
    let short = matched(count, count * each / 3 * 2);
    assert!(left(&short) > 0 && short.truncated, "{} of {count} outlines", left(&short));
    super::NEAR_LIMIT.with(|limit| limit.set(NEAR_WORK));
}

#[test]
fn the_second_comparison_stays_within_what_the_other_ink_leaves() {
    use vectorcraft_text::{
        FontDb,
        retype::{NEAR_WORK, RetypeIndex},
    };
    let mut s = session();
    let (_, _, outline) = traced_t_and_y(&mut s);
    let db = FontDb::with_font_dirs(vec![]);
    let tolerance = super::image::DEFAULT_TOLERANCE;
    let (keys, near) = super::lookup_keys(std::iter::once((&outline.path, &[][..])), tolerance);
    // The comparisons left for the lookups in the font of a line, in the index of the outline and in
    // those of the other ink, whose letters took `used` and left `kept` in each of their indexes.
    let left = |used: u64, kept: &[u64]| {
        let indexes = [RetypeIndex::build_near(&db, db.face("Source Sans 3", "Regular"), &keys, &near)];
        let kept = kept.iter().map(|work| RetypeIndex::default().with_near_work(*work)).collect();
        let other = super::inks::OtherInk { used, indexes: kept, ..Default::default() };
        let mut found = [vec![]];
        let pieces = std::slice::from_ref(&outline);
        let (votes, limited) = super::retry_cut(pieces, &[(0, &[])], &mut found, &indexes, &other, tolerance).unwrap();
        assert!(!found[0].is_empty() && votes.is_some() && !limited, "the outline matches nearly");
        indexes.iter().chain(&other.indexes).map(RetypeIndex::near_work_left).collect::<Vec<u64>>()
    };
    let cost = NEAR_WORK - left(0, &[])[0];
    assert!(cost > 0, "the outline takes comparisons");
    // Three indexes share the rest. One holds more than its share, and one holds less.
    let used = NEAR_WORK / 2;
    let rest = NEAR_WORK - used - cost;
    let share = rest / 3;
    assert_eq!(left(used, &[used, 5]), [rest - share - 5, share, 5]);
}

#[test]
fn the_comparisons_are_shared_out_with_no_outline_to_compare_again() {
    use vectorcraft_text::retype::{NEAR_WORK, RetypeIndex};
    let index = |work| RetypeIndex::default().with_near_work(work);
    let indexes = [index(NEAR_WORK)];
    let used = NEAR_WORK / 2;
    let other = super::inks::OtherInk { used, indexes: vec![index(used), index(5)], ..Default::default() };
    let (votes, limited) = super::retry_cut(&[], &[], &mut [], &indexes, &other, 1.0).unwrap();
    assert!(votes.is_none() && !limited, "no outline is compared");
    let left: Vec<u64> = indexes.iter().chain(&other.indexes).map(RetypeIndex::near_work_left).collect();
    let share = (NEAR_WORK - used) / 3;
    assert_eq!(left, [NEAR_WORK - used - share - 5, share, 5]);
}

#[test]
fn outlines_read_as_united_letters_are_not_compared_again() {
    use std::collections::{HashMap, HashSet};
    let mut s = session();
    let (letter, _, outline) = traced_t_and_y(&mut s);
    // The letter is first here, so every outline's number is one more than its place in `groups`.
    let outlines = (0..4).map(|i| super::Piece { id: NodeId(1_000_000 + i), ..outline.clone() });
    let pieces: Vec<super::Piece> = std::iter::once(letter).chain(outlines).collect();
    let groups: Vec<Vec<kurbo::BezPath>> = (0..4).map(|n| vec![outline.path.clone(); n]).collect();
    let cut: HashMap<NodeId, usize> = (1..4).map(|i| (NodeId(1_000_000 + i as u64), i)).collect();
    let again = super::still_cut(&pieces, &groups, &cut, &HashSet::from([3]));
    let again: Vec<(usize, usize)> = again.iter().map(|(i, groups)| (*i, groups.len())).collect();
    assert_eq!(again, [(2, 1), (4, 3)], "the first outline is not cut short, and the third is united letters");
}

#[test]
fn a_closer_glyph_from_the_retry_comes_first() {
    use vectorcraft_text::{FontDb, retype::GlyphMatch};
    let db = FontDb::with_font_dirs(vec![]);
    let face = db.face("Source Sans 3", "Regular").unwrap();
    let glyph = |ch: char, residual: f64, angle: f64| GlyphMatch {
        face: face.clone(),
        gid: 1,
        ch,
        scale: 1.0,
        angle,
        origin: kurbo::Point::ORIGIN,
        residual,
        exact: false,
        contours: 1,
        alts: vec![],
        alt_residuals: vec![],
        pose_residual: residual,
        spread: 1.0,
    };
    let mut parts = vec![vec![glyph('I', 0.02, 0.0)]];
    let exact = GlyphMatch { exact: true, ..glyph('d', 0.0, 2.0) };
    assert!(super::apply_retry(&mut parts, vec![vec![glyph('l', 0.01, 0.0), glyph('i', 0.03, 0.0), glyph('z', 0.0, 1.0), exact]], true));
    let order: Vec<char> = parts[0].iter().map(|m| m.ch).collect();
    assert_eq!(order, ['d', 'l', 'I', 'i', 'z'], "the exact one first, then the upright ones, the closest first");
}

#[test]
fn a_shape_that_cannot_join_its_line_for_lack_of_comparisons_is_reported() {
    use kurbo::Shape;
    use vectorcraft_text::{FontDb, retype::NEAR_WORK};
    let mut s = session();
    let (t, y, _) = traced_t_and_y(&mut s);
    let asked = super::Asked::new(&json!({"fonts": ["Source Sans 3"]})).unwrap();
    let tolerance = super::image::DEFAULT_TOLERANCE;
    let db = FontDb::with_font_dirs(vec![]);
    let (sans, serif) = (db.face("Source Sans 3", "Regular").unwrap(), db.face("Source Serif 4", "Regular").unwrap());
    let scanned: Vec<u32> = db.loaded_faces().iter().map(|f| f.id()).collect();
    let d = &s.doc().unwrap().doc;
    // The T in its own font, then the y with glyphs of another font alone, which it fits less closely.
    let matched = |work: u64| {
        let handed = super::installed::Installed { scanned: scanned.clone(), ..Default::default() };
        let pieces = vec![t.clone(), y.clone()];
        let mut m = super::match_shapes(&db, d, (pieces, false, vec![]), &asked, Some(handed), false).unwrap();
        assert_eq!((m.pieces.len(), m.truncated), (2, false));
        m.found[0][0].retain(|own| own.face.id() == sans.id());
        m.found[0][0].truncate(1);
        for own in m.found[1].iter_mut().flatten() {
            own.face = serif.clone();
            for leftover in [&mut own.residual, &mut own.pose_residual].into_iter().chain(&mut own.alt_residuals) {
                *leftover += 0.01;
            }
        }
        m.indexes = m.indexes.into_iter().map(|ix| ix.with_near_work(work)).collect();
        m
    };
    let comb = kurbo::BezPath::from_svg("M0 0H40V30H36V4H28V22H24V4H14V34H10V4H4V12H0Z").unwrap();
    for (work, reported) in [(NEAR_WORK, false), (0, true)] {
        let m = matched(work);
        let (votes, scripts) = (super::Votes::new(&m.votes), super::Scripts::default());
        let choice = super::Choice { votes: &votes, scripts: &scripts };
        let read = {
            let mut reading = super::Reading::default();
            for (pc, parts) in [(&t, &m.found[0]), (&y, &m.found[1])] {
                reading.add(super::Part::new(pc, &parts[0], &m.indexes, tolerance, tolerance, choice));
            }
            (reading.lines.len(), reading.truncated)
        };
        assert_eq!(read, if reported { (2, true) } else { (1, false) }, "{work} comparisons");
        assert_eq!(m.set_in_lines(&asked, false).unwrap().truncated, reported, "{work} comparisons");
    }
    // With comparisons left, a shape that the line's font has no glyph for.
    let mut m = matched(NEAR_WORK);
    m.pieces[1].path = comb;
    assert!(!m.set_in_lines(&asked, false).unwrap().truncated);
    // With none left, the index has no candidates for the two-contour y. The T already has a
    // serif match, so it needs no lookup there, and the match is too large for the y's line.
    let mut m = matched(0);
    let first = m.found[0][0][0].clone();
    m.found[0][0].push(vectorcraft_text::retype::GlyphMatch {
        face: serif.clone(),
        gid: serif.glyph_for('T'),
        scale: first.scale * 2.0,
        alts: vec![],
        alt_residuals: vec![],
        ..first
    });
    m.pieces[1].path.extend(y.path.iter());
    assert!(!m.set_in_lines(&asked, false).unwrap().truncated);
    // A shape on the next row, and one with another paint than the line.
    let mut m = matched(0);
    let row = kurbo::Affine::translate((0.0, 3.0 * t.path.bounding_box().height()));
    m.pieces[1].path = row * y.path.clone();
    for own in m.found[1].iter_mut().flatten() {
        own.origin = row * own.origin;
        for pose in &mut own.alts {
            pose.origin = row * pose.origin;
        }
    }
    assert!(!m.set_in_lines(&asked, false).unwrap().truncated);
    let mut m = matched(0);
    m.pieces[1].opacity = 0.5;
    assert!(!m.set_in_lines(&asked, false).unwrap().truncated);
    // A cancel stops the command while the shapes are put in lines.
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    let m = matched(NEAR_WORK);
    let stopped = vectorcraft_doc::cancel::scope(&token, None, || m.set_in_lines(&asked, false));
    assert!(matches!(stopped, Err(crate::EngineError::Cancelled)));
    // The shape below the line reaches it when the line's one glyph may turn to run downward.
    let m = matched(0);
    let mut turned = m.found[0][0][0].clone();
    turned.angle = std::f64::consts::FRAC_PI_2;
    let mut line = super::new_line(&t, &m.found[0][0][0], m.found[0][0].clone(), tolerance);
    let below = super::Piece { path: row * y.path.clone(), ..y.clone() };
    assert!(!super::may_reach(&line, &below));
    line.first_cands.push(turned);
    assert!(super::may_reach(&line, &below));
}

#[test]
fn a_bar_that_starts_no_line_for_lack_of_comparisons_is_reported() {
    use kurbo::Shape;
    use vectorcraft_text::{
        FontDb,
        retype::{GlyphMatch, NEAR_WORK},
    };
    let mut s = session();
    let (t, ..) = traced_t_and_y(&mut s);
    let asked = super::Asked::new(&json!({"fonts": ["Source Sans 3"]})).unwrap();
    // A line is checked against a layout in the fonts of this list.
    let db = FontDb::global();
    let serif = db.face("Source Serif 4", "Regular").unwrap();
    let scanned: Vec<u32> = db.loaded_faces().iter().map(|f| f.id()).collect();
    let d = &s.doc().unwrap().doc;
    // A bar to the left of the T, as high as the T and in the proportion of the I of its font.
    let bounds = t.path.bounding_box();
    let height = bounds.height();
    let right = bounds.x0 - 0.2 * height;
    let path = kurbo::Rect::new(right - 0.127 * height, bounds.y0, right, bounds.y1).to_path(0.1);
    let bar = super::Piece { id: NodeId(1_000_000), path, ..t.clone() };
    // Whether the result names the limit, and how many shapes become no type, with `work` comparisons
    // left to look the bar up in the font of the T.
    let read = |work: u64| {
        let handed = super::installed::Installed { scanned: scanned.clone(), ..Default::default() };
        let mut m = super::match_shapes(db, d, (vec![bar.clone(), t.clone()], false, vec![]), &asked, Some(handed), false).unwrap();
        assert_eq!((m.pieces.len(), m.truncated), (2, false));
        // The bar matches the combining macron of another font, and nothing else.
        m.found[0] = vec![vec![GlyphMatch {
            face: serif.clone(),
            gid: serif.glyph_for('\u{304}'),
            ch: '\u{304}',
            exact: false,
            contours: 1,
            alts: vec![],
            alt_residuals: vec![],
            ..m.found[1][0][0].clone()
        }]];
        m.indexes = m.indexes.into_iter().map(|ix| ix.with_near_work(work)).collect();
        let retyped = m.set_in_lines(&asked, false).unwrap();
        (retyped.truncated, retyped.letters_unmatched)
    };
    assert_eq!(read(NEAR_WORK), (false, 0), "the bar is a letter of the font of the T");
    assert_eq!(read(0), (true, 1), "the bar starts no line, and the result names the limit");
}

#[test]
fn outlines_that_use_up_the_shared_face_retry_leave_an_image_letter_its_share() {
    use vectorcraft_text::{
        FontDb,
        retype::{NEAR_WORK, NearKey, RetypeIndex},
    };
    let mut s = session();
    let (t, letter, outline) = traced_t_and_y(&mut s);
    let db = FontDb::with_font_dirs(vec![]);
    let tolerance = super::image::DEFAULT_TOLERANCE;
    let (keys, near) = super::lookup_keys(std::iter::once((&t.path, &[][..])), tolerance);
    let index = RetypeIndex::build_near(&db, db.face("Source Sans 3", "Regular"), &keys, &near);
    let (first, _) = super::match_pieces(std::slice::from_ref(&t), &[vec![]], &[&index], tolerance, tolerance, None, false);
    assert!(!first[0].is_empty(), "the T gives the retry its face");
    // The shapes matched after the T with `work` comparisons, and how many are left.
    let retried = |shapes: &[super::Piece], work: u64| {
        let pieces: Vec<super::Piece> = std::iter::once(&t).chain(shapes).cloned().collect();
        let mut found = first.clone();
        found.resize(pieces.len(), vec![]);
        let build = |faces, near: &[NearKey]| RetypeIndex::build_near(&db, faces, &std::collections::BTreeSet::new(), near).with_near_work(work);
        let left = super::shared_face_matches(&pieces, &mut found, build, tolerance, tolerance);
        let matched: Vec<usize> = (1..found.len()).filter(|i| !found[*i].is_empty()).collect();
        (matched, left.expect("an index for the shapes left"))
    };
    let alone = |pc: &super::Piece| {
        let (matched, left) = retried(std::slice::from_ref(pc), NEAR_WORK);
        assert!(matched == [1] && left < NEAR_WORK, "the shape alone matches nearly");
        NEAR_WORK - left
    };
    let one = alone(&letter).max(alone(&outline));
    let mut shapes = vec![outline; 8];
    shapes.push(letter);
    let (matched, left) = retried(&shapes, 3 * one);
    assert!(matched.contains(&1) && !matched.contains(&8), "comparisons for the first outlines only: {matched:?}");
    assert!(matched.contains(&9), "the image letter has its share: {matched:?}");
    assert_eq!(left, 0);
    let (matched, left) = retried(&shapes, 12 * one);
    assert_eq!(matched, (1..=9).collect::<Vec<_>>());
    assert!(left > 0);
}

#[test]
fn a_reply_says_when_near_matching_ran_out_of_comparisons() {
    use vectorcraft_text::{FontDb, retype::NEAR_WORK};
    let mut s = session();
    let (img, _) = lettering(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    let asked = super::Asked::new(&json!({"fonts": ["Source Sans 3"]})).unwrap();
    let db = FontDb::with_font_dirs(vec![]);
    for (work, truncated) in [(1, true), (NEAR_WORK, false)] {
        super::NEAR_LIMIT.with(|limit| limit.set(work));
        let traced = super::retype_pieces(&s.doc().unwrap().doc, &[NodeId(img)], Some(asked.threshold)).unwrap();
        let handed = super::installed::Installed::default();
        let matched = super::match_shapes(&db, &s.doc().unwrap().doc, traced, &asked, Some(handed), false).unwrap();
        assert_eq!(matched.truncated, truncated, "type.retype with {work} comparisons");
        let r = s.execute("type.retypeFonts", &json!({"installed": false})).unwrap();
        assert_eq!(r["truncated"], json!(truncated), "type.retypeFonts with {work} comparisons: {r}");
    }
}

#[test]
fn shared_face_retry_only_indexes_the_highest_ranked_faces() {
    use vectorcraft_text::{FontDb, FontFace, retype::RetypeIndex};

    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "Typ", "size": 36}));
    let (pieces, ..) = super::retype_pieces(&s.doc().unwrap().doc, &[NodeId(g)], None).unwrap();
    let db = FontDb::global();
    let faces = [
        ("Source Sans 3", "Regular"),
        ("Source Sans 3", "Bold"),
        ("Source Sans 3", "Semibold"),
        ("Source Sans 3", "Italic"),
        ("Source Serif 4", "Regular"),
    ]
    .map(|(family, style)| db.face(family, style).unwrap());
    let tolerance = super::image::DEFAULT_TOLERANCE;
    let (keys, near) = super::lookup_keys(pieces.iter().map(|pc| (&pc.path, &[][..])), tolerance);
    let index = RetypeIndex::build_near(db, [faces[0].clone()], &keys, &near);
    let t = index.all_matches(&pieces[0].path).into_iter().find(|m| m.ch == 'T').unwrap();
    // All five faces match one part. The last one also matches a second part. Two matches of the
    // bold face on the same part count as one vote, using that part's closest match.
    let candidate = |face: usize, residual: f64| {
        let mut m = t.clone();
        m.face = faces[face].clone();
        m.residual = residual;
        m.exact = false;
        m
    };
    let mut found = vec![
        vec![vec![candidate(0, 0.01), candidate(1, 0.04), candidate(1, 0.02), candidate(2, 0.03), candidate(3, 0.02), candidate(4, 0.04)]],
        vec![vec![candidate(4, 0.04)]],
        vec![],
    ];
    let build_calls = std::cell::Cell::new(0);
    let build = |ranked: Vec<std::sync::Arc<FontFace>>, near: &[vectorcraft_text::retype::NearKey]| {
        build_calls.set(build_calls.get() + 1);
        assert_eq!(ranked.iter().map(|f| f.id()).collect::<Vec<_>>(), [4, 0, 1, 3].map(|i| faces[i].id()));
        assert_eq!(near, &[vectorcraft_text::retype::near_key(&pieces[2].path).unwrap()]);
        RetypeIndex::default()
    };
    assert!(super::matched_in_shared_faces(&pieces, &mut found, build, tolerance, 0.0).is_empty());
    assert_eq!(build_calls.get(), 1);
    assert!(found[2].is_empty());
}

#[test]
fn shared_face_retry_skips_new_keys_after_the_limit_and_keeps_known_keys() {
    use kurbo::Shape;
    let limit = vectorcraft_text::retype::MAX_NEAR_KEYS;
    let piece = |i: usize| super::Piece {
        id: NodeId(i as u64),
        parent: None,
        after_barrier: false,
        path: kurbo::Rect::new(0.0, 0.0, 1.0, (i + 1) as f64).to_path(0.1),
        nonzero: true,
        filled: true,
        appearance: vectorcraft_doc::Appearance::default(),
        opacity: 1.0,
        blend: vectorcraft_color::BlendMode::Normal,
        keeps_outline: false,
        image: None,
        other: None,
        sampled: None,
    };
    let tolerance = super::image::DEFAULT_TOLERANCE;
    let mut pieces: Vec<_> = (0..=limit).map(piece).collect();
    pieces.push(piece(0));
    let mut kept = piece(0);
    kept.keeps_outline = true;
    pieces.push(kept);
    let mut image = piece(0);
    image.image = Some(NodeId(1));
    pieces.push(image);
    let found = vec![vec![]; pieces.len()];

    let (misses, keys) = super::shared_face_misses(&pieces, &found, tolerance, 0.0);
    assert_eq!(misses.len(), limit + 1, "one shape per distinct key and one repeat");
    assert_eq!(misses[limit - 1], (limit - 1, tolerance), "the last new key that fits");
    assert_eq!(misses[limit], (limit + 1, tolerance), "the late repeat still gets a retry");
    assert_eq!(keys.len(), limit);
}

#[test]
fn image_parts_stacked_over_a_letter_join_it_and_rows_read_in_order() {
    use kurbo::Shape;
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64| kurbo::Rect::new(x0, y0, x1, y1).to_path(0.1);
    // Row one: a stem with a dot over it (an i), then a bar; row two, below: a bar under the i's
    // dot's column, one line gap away (not its part).
    let parts = vec![rect(30.0, 0.0, 40.0, 50.0), rect(0.0, 20.0, 10.0, 50.0), rect(0.0, 5.0, 10.0, 14.0), rect(0.0, 80.0, 10.0, 130.0)];
    let letters = super::image::grouped(parts);
    assert_eq!(letters.len(), 3, "the dot joins its stem: {letters:?}");
    let ordered: Vec<kurbo::Rect> = super::image::reading_order(letters).iter().map(kurbo::Shape::bounding_box).collect();
    assert_eq!(
        ordered,
        vec![kurbo::Rect::new(0.0, 5.0, 10.0, 50.0), kurbo::Rect::new(30.0, 0.0, 40.0, 50.0), kurbo::Rect::new(0.0, 80.0, 10.0, 130.0)]
    );
    // A small part nearer the letter below than the one above joins the one below.
    let parts = vec![rect(0.0, 0.0, 10.0, 50.0), rect(0.0, 62.0, 10.0, 70.0), rect(0.0, 74.0, 10.0, 120.0)];
    let letters = super::image::grouped(parts);
    let boxes: Vec<kurbo::Rect> = letters.iter().map(kurbo::Shape::bounding_box).collect();
    assert_eq!(boxes, vec![kurbo::Rect::new(0.0, 0.0, 10.0, 50.0), kurbo::Rect::new(0.0, 62.0, 10.0, 120.0)]);
    // A period ending one row, just above a letter of the next row, stays on its own row.
    let parts = vec![rect(0.0, 0.0, 20.0, 50.0), rect(25.0, 44.0, 31.0, 50.0), rect(24.0, 60.0, 40.0, 110.0)];
    assert_eq!(super::image::grouped(parts).len(), 3);
    // A mark of two parts that each join the other (the lower one is stacked under the upper, and
    // the upper is paired over the lower) is one letter beside the letter.
    let parts = vec![rect(0.0, 0.0, 20.0, 100.0), rect(30.0, 40.0, 36.0, 70.0), rect(30.0, 75.0, 36.0, 86.0)];
    let boxes: Vec<kurbo::Rect> = super::image::grouped(parts).iter().map(kurbo::Shape::bounding_box).collect();
    assert_eq!(boxes, vec![kurbo::Rect::new(0.0, 0.0, 20.0, 100.0), kurbo::Rect::new(30.0, 40.0, 36.0, 86.0)]);
}

#[test]
fn retype_does_not_mix_rows_inside_an_image_frame() {
    use kurbo::{Rect, Shape};

    let top_left = Rect::new(10.0, 10.0, 18.0, 15.0);
    let top_right = Rect::new(30.0, 10.0, 38.0, 15.0);
    let bottom_left = Rect::new(10.0, 35.0, 18.0, 40.0);
    let bottom_right = Rect::new(30.0, 35.0, 38.0, 40.0);
    let mut frame = Rect::new(0.0, 0.0, 50.0, 58.0).to_path(0.1);
    frame.extend(Rect::new(3.0, 3.0, 47.0, 55.0).path_elements(0.1));
    let mut counter = top_right.to_path(0.1);
    counter.extend(Rect::new(32.0, 11.0, 36.0, 14.0).path_elements(0.1));
    let parts = vec![frame, bottom_left.to_path(0.1), counter, bottom_right.to_path(0.1), top_left.to_path(0.1)];
    let mut truncated = false;
    let letters = super::image::letters_of(parts, |_| true, &mut truncated).unwrap();

    assert_eq!(letters.iter().map(Shape::bounding_box).collect::<Vec<_>>(), [top_left, top_right, bottom_left, bottom_right]);
    assert_eq!(letters[1].subpaths().count(), 2, "the letter keeps its counter");
    assert!(!truncated);
}

/// A framed page of more letters than are read keeps its rows from the top that fit.
#[test]
fn retype_reads_the_first_rows_of_a_crowded_page_in_a_frame() {
    use kurbo::{Rect, Shape};

    const IN_ROW: usize = 70;
    let mut frame = Rect::new(0.0, 0.0, 1006.0, 1006.0).to_path(0.1);
    frame.extend(Rect::new(3.0, 3.0, 1003.0, 1003.0).path_elements(0.1));
    let boxes: Vec<Rect> = (0..60 * IN_ROW)
        .map(|i| Rect::from_origin_size((10.0 + 12.0 * (i % IN_ROW) as f64, 10.0 + 15.0 * (i / IN_ROW) as f64), (8.0, 10.0)))
        .collect();
    let parts = std::iter::once(frame).chain(boxes.iter().map(|b| b.to_path(0.1))).collect();
    let mut truncated = false;
    let letters = super::image::letters_of(parts, |_| true, &mut truncated).unwrap();

    let fits = super::image::MAX_PARTS / IN_ROW * IN_ROW;
    assert_eq!(letters.iter().map(Shape::bounding_box).collect::<Vec<_>>(), boxes[..fits]);
    assert!(truncated);
}

#[test]
fn specks_inside_a_counter_do_not_hide_the_letter() {
    use kurbo::{Rect, Shape};

    let outer = Rect::new(0.0, 0.0, 40.0, 60.0);
    let mut letter = outer.to_path(0.1);
    letter.extend(Rect::new(5.0, 5.0, 35.0, 55.0).path_elements(0.1));
    let mut truncated = false;
    let letters = super::image::letters_of(
        vec![letter, Rect::new(17.0, 15.0, 23.0, 21.0).to_path(0.1), Rect::new(17.0, 39.0, 23.0, 45.0).to_path(0.1)],
        |_| true,
        &mut truncated,
    )
    .unwrap();

    assert!(letters.iter().any(|letter| letter.bounding_box() == outer && letter.subpaths().count() == 2));
    assert!(!truncated);
}

#[test]
fn a_mark_raised_over_lowercase_letters_reads_in_their_row() {
    use kurbo::Shape;
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64| kurbo::Rect::new(x0, y0, x1, y1).to_path(0.1);
    let order =
        |parts: Vec<kurbo::BezPath>| -> Vec<kurbo::Rect> { super::image::reading_order(parts).iter().map(kurbo::Shape::bounding_box).collect() };
    // Four lowercase letters with an apostrophe above the gap after the third, clear of them all.
    let mark = kurbo::Rect::new(41.0, 10.0, 44.0, 22.0);
    let mut parts: Vec<kurbo::BezPath> = [0.0, 15.0, 30.0, 45.0].iter().map(|x| rect(*x, 30.0, x + 10.0, 60.0)).collect();
    parts.insert(2, rect(mark.x0, mark.y0, mark.x1, mark.y1));
    let ordered = order(parts);
    assert_eq!(ordered.len(), 5);
    assert!(ordered.windows(2).all(|w| w[0].x0 < w[1].x0), "one row, from the left: {ordered:?}");
    assert_eq!(ordered.iter().position(|r| *r == mark), Some(3), "after the third letter");
    // A row of small print as long as the row below stays a row of its own, above it.
    let mut parts: Vec<kurbo::BezPath> = (0..6).map(|i| rect(i as f64 * 12.0, 0.0, i as f64 * 12.0 + 8.0, 10.0)).collect();
    parts.extend((0..3).map(|i| rect(i as f64 * 30.0, 14.0, i as f64 * 30.0 + 20.0, 54.0)));
    let ordered = order(parts);
    assert_eq!(ordered.len(), 9);
    assert!(ordered[..6].iter().all(|r| r.height() < 20.0) && ordered[6..].iter().all(|r| r.height() > 20.0), "{ordered:?}");
}

#[test]
fn an_image_past_the_part_limit_keeps_whole_rows() {
    use kurbo::Shape;
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64| kurbo::Rect::new(x0, y0, x1, y1).to_path(0.1);
    // Row one: an i (stem, and its dot listed last) and a bar; row two: two bars.
    let parts = vec![
        rect(0.0, 20.0, 10.0, 50.0),
        rect(30.0, 0.0, 40.0, 50.0),
        rect(0.0, 100.0, 10.0, 150.0),
        rect(30.0, 100.0, 40.0, 150.0),
        rect(0.0, 5.0, 10.0, 14.0),
    ];
    let boxes = |ps: &[kurbo::BezPath]| ps.iter().map(kurbo::Shape::bounding_box).collect::<Vec<_>>();
    let all = boxes(&parts);
    // Room for four: row one whole, the i's dot included, and nothing of row two.
    let (kept, cut) = super::image::kept_parts(parts.clone(), 4).unwrap();
    assert!(cut);
    let mut want = vec![all[4], all[0], all[1]];
    let mut got = boxes(&kept);
    for v in [&mut want, &mut got] {
        v.sort_by(|a, b| (a.y0, a.x0).partial_cmp(&(b.y0, b.x0)).unwrap());
    }
    assert_eq!(got, want);
    // Room for two: not even row one fits.
    assert_eq!(super::image::kept_parts(parts.clone(), 2).unwrap(), (vec![], true));
    // Room for all.
    assert!(!super::image::kept_parts(parts.clone(), 5).unwrap().1);
}

/// The rows that reach into the part of the image asked about are kept before the rows above them.
#[test]
fn an_image_past_the_part_limit_keeps_the_rows_asked_about_first() {
    use super::image::{LeftOut, kept_parts_near};
    use kurbo::{Rect, Shape};
    // Three bars in row one and two in row two.
    let top = [0.0, 30.0, 60.0].map(|x| Rect::new(x, 0.0, x + 10.0, 50.0));
    let low = [0.0, 30.0].map(|x| Rect::new(x, 100.0, x + 10.0, 150.0));
    let parts: Vec<kurbo::BezPath> = top.iter().chain(&low).map(|b| b.to_path(0.1)).collect();
    let kept = |max: usize, near: Rect| {
        let (kept, left_out) = kept_parts_near(parts.clone(), max, Some(near)).unwrap();
        (kept.iter().map(Shape::bounding_box).collect::<Vec<_>>(), left_out)
    };
    let over_low = Rect::new(5.0, 110.0, 8.0, 120.0);
    assert_eq!(kept(4, over_low), (low.to_vec(), LeftOut { any: true, near: false }));
    // Between the bars of row two there is no part of it.
    let between = Rect::new(15.0, 110.0, 20.0, 120.0);
    assert_eq!(kept(4, between), (top.to_vec(), LeftOut { any: true, near: false }));
    // Row one does not fit, which leaves the room to row two.
    let over_top = Rect::new(5.0, 10.0, 8.0, 20.0);
    assert_eq!(kept(2, over_top), (low.to_vec(), LeftOut { any: true, near: true }));
}

#[test]
fn raised_strokes_need_a_nearby_row_and_a_close_aligned_pair() {
    use kurbo::{Rect, Shape};
    let rect = |x0, y0, x1, y1| Rect::new(x0, y0, x1, y1).to_path(0.1);
    for (right, row, count) in [
        (rect(14.0, 0.0, 16.0, 5.0), rect(20.0, 6.0, 28.0, 20.0), 2),
        (rect(18.0, 0.0, 20.0, 5.0), rect(24.0, 6.0, 32.0, 20.0), 3),
        (rect(14.0, 3.0, 16.0, 8.0), rect(20.0, 9.0, 28.0, 23.0), 3),
        (rect(14.0, 0.0, 16.0, 5.0), rect(20.0, 30.0, 28.0, 44.0), 3),
        (rect(14.0, 0.0, 16.0, 5.0), rect(20.0, 6.0, 28.0, 10.0), 3),
        (rect(14.0, 0.0, 16.0, 5.0), rect(18.0, 6.0, 26.0, 14.0), 2),
        (rect(14.0, 0.0, 16.0, 5.0), rect(18.0, 4.0, 26.0, 12.0), 2),
        (rect(14.0, 0.0, 16.0, 5.0), rect(18.0, 2.0, 26.0, 10.0), 3),
    ] {
        let grouped = super::image::grouped(vec![rect(10.0, 0.0, 12.0, 5.0), right, row]);
        assert_eq!(grouped.len(), count);
    }
}

#[test]
fn images_past_the_piece_limit_are_validated_before_any_replacement() {
    for data in [None, Some(vec![0, 1, 2]), Some(vec![])] {
        let mut s = session();
        let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "a", "size": 36, "font": "Source Sans 3", "style": "Regular"}));
        let path = outline_of(&s, g);
        let (png, _) = drawn(&path, 3.0, 12.0);
        let (img, _) = placed_image(&mut s, &png);
        s.edit("test", |d, _| {
            let parent = d.parent_of(NodeId(g));
            for _ in 1..super::MAX_PIECES {
                let id = d.alloc_id();
                let node = vectorcraft_doc::Node::path(id, craft_geom::PathData::from_bezpath(&path), Default::default());
                let (_, at, _) = d.position(NodeId(img)).unwrap();
                d.insert(parent, at, node).unwrap();
            }
            let NodeKind::Image(im) = &d.node(NodeId(img)).unwrap().kind else { panic!("image") };
            let key = im.key.clone();
            match &data {
                None => {
                    d.images.remove(&key);
                }
                Some(bytes) if !bytes.is_empty() => {
                    d.images.insert(key, vectorcraft_doc::ImageBlob::png(bytes.clone()));
                }
                _ => {}
            }
            Ok(())
        })
        .unwrap();
        s.execute("select.all", &json!({})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let result = s.execute("type.retype", &json!({"installed": false}));
        if data.as_ref().is_some_and(Vec::is_empty) {
            assert_eq!(result.unwrap()["truncated"], json!(true));
        } else {
            let error = result.unwrap_err().to_string();
            assert!(error.contains(if data.is_some() { "could not decode image" } else { "missing" }), "{error}");
            assert_eq!(s.doc().unwrap().doc, before);
        }
    }
}

#[test]
fn traced_image_cache_is_single_use_and_rejects_changed_inputs() {
    for change in ["none", "threshold", "installed", "selection", "content", "document"] {
        let mut s = session();
        let (img, _) = lettering(&mut s, json!({"x": 40, "y": 100, "text": "type", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
        let run = super::RetypeRun::prepare(&s, "type.retype", &json!({"installed": false})).unwrap().unwrap();
        run.search().run().unwrap().hand_in(&mut s);
        match change {
            "selection" => {
                s.execute("select.set", &json!({"ids": []})).unwrap();
            }
            "content" => {
                s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 10, "height": 10})).unwrap();
                s.execute("select.set", &json!({"ids": [img]})).unwrap();
            }
            "document" => {
                s.execute("file.new", &json!({})).unwrap();
            }
            _ => {}
        }
        let roots = super::selected_roots(&s).unwrap_or_default();
        let params = if change == "threshold" { json!({"threshold": 0}) } else { json!({}) };
        let ask = super::installed::Ask::Type(super::Asked::new(&params).unwrap());
        let db = super::FontDb::global();
        let installed = change == "installed";
        let read = super::installed::read(&mut s, db, &roots, None, &ask, installed);
        assert_eq!(read.is_some(), change == "none", "{change}");
        assert!(super::installed::read(&mut s, db, &roots, None, &ask, installed).is_none(), "consumed once");
        // A command that searches the installed fonts takes nothing from a search without them.
        let fonts = super::installed::handed(&mut s, "type.retype", None).is_some();
        assert_eq!(fonts, matches!(change, "threshold" | "selection" | "content"), "{change}: the fonts of the search");
    }
}

#[test]
fn image_part_cutoff_keeps_punctuation_pairs_whole() {
    use kurbo::{Rect, Shape};
    let rect = |x0, y0, x1, y1| Rect::new(x0, y0, x1, y1).to_path(0.1);
    let earlier = rect(0.0, -100.0, 10.0, -75.0);
    let letter = rect(0.0, 0.0, 10.0, 25.0);
    let upper = rect(15.0, 16.0, 20.0, 21.0);
    let lower = rect(15.0, 40.0, 20.0, 45.0);
    let parts = vec![earlier.clone(), letter.clone(), upper.clone(), lower.clone()];
    assert_eq!(super::image::grouped(vec![letter, upper, lower]).len(), 2, "the dots are one letter");
    for max in [1, 2, 3] {
        let (kept, cut) = super::image::kept_parts(parts.clone(), max).unwrap();
        assert!(cut);
        assert_eq!(kept, vec![earlier.clone()], "the boundary row must be omitted whole");
    }
    assert_eq!(super::image::kept_parts(parts.clone(), parts.len()).unwrap(), (parts, false));
}

#[test]
fn zero_room_image_validation_honors_cancellation_before_decode() {
    let mut s = session();
    let (img, _) = lettering(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36}), 3.0);
    let d = &s.doc().unwrap().doc;
    let n = d.node(NodeId(img)).unwrap();
    let NodeKind::Image(im) = &n.kind else { panic!("image") };
    assert!(super::image::validate(d, n, im).is_ok());
    let mut missing = (**d).clone();
    missing.images.clear();
    assert!(super::image::validate(&missing, n, im).unwrap_err().to_string().contains("missing"));
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    let r = vectorcraft_doc::cancel::scope(&token, None, || super::image::validate(&missing, n, im));
    assert!(matches!(r, Err(crate::EngineError::Cancelled)), "cancel must precede reading image data");
}

#[test]
fn image_cutoff_ignores_a_distant_tall_part_and_preserves_complete_rows() {
    use kurbo::{Rect, Shape};
    let rows: Vec<kurbo::BezPath> = (0..65)
        .flat_map(|row| {
            (0..64).map(move |col| Rect::new(col as f64 * 30.0, row as f64 * 40.0, col as f64 * 30.0 + 10.0, row as f64 * 40.0 + 20.0).to_path(0.1))
        })
        .collect();
    for extra in [None, Some(Rect::new(10000.0, 0.0, 10010.0, 100.0)), Some(Rect::new(0.0, -500.0, 10.0, -400.0))] {
        let mut parts = rows.clone();
        if let Some(b) = extra {
            parts.push(b.to_path(0.1));
        }
        let (kept, cut) = super::image::kept_parts(parts, 4096).unwrap();
        assert!(cut);
        assert!(kept.len() <= 4096 && kept.len() >= 63 * 64, "retained {} parts", kept.len());
        for row in 0..65 {
            let count = kept
                .iter()
                .filter(|p| {
                    let b = p.bounding_box();
                    b.height() == 20.0 && b.y0 == row as f64 * 40.0
                })
                .count();
            assert!(count == 0 || count == 64, "row {row} retained {count} parts");
        }
    }
}

#[test]
fn image_cutoff_truncates_dense_pages_with_short_marks() {
    use kurbo::{Rect, Shape};
    let parts = (0..100)
        .flat_map(|row| {
            (0..64).flat_map(move |col| {
                let (x, y) = (col as f64 * 30.0, row as f64 * 50.0);
                [Rect::new(x, y, x + 10.0, y + 20.0).to_path(0.1), Rect::new(x + 15.0, y + 15.0, x + 18.0, y + 18.0).to_path(0.1)]
            })
        })
        .collect();
    let (kept, cut) = super::image::kept_parts(parts, 4096).unwrap();
    assert!(cut && !kept.is_empty());
    assert!(kept.len() <= 4096);
    for row in 0..100 {
        let count = kept.iter().filter(|p| (p.bounding_box().y0 / 50.0).floor() == row as f64).count();
        assert!(count == 0 || count == 128, "row {row} retained {count} parts");
    }
}

#[test]
fn image_cutoff_can_be_cancelled_after_neighbor_work_starts() {
    use kurbo::{Rect, Shape};
    use std::cell::Cell;
    use std::rc::Rc;
    use vectorcraft_doc::cancel::{self, CancelToken};
    let parts =
        (0..100).map(|col| Rect::new(col as f64 * 20.0, 0.0, col as f64 * 20.0 + 5.0, if col % 2 == 0 { 5.0 } else { 20.0 }).to_path(0.1)).collect();
    let token = CancelToken::new();
    let seen = Rc::new(Cell::new(false));
    let sink: cancel::ProgressSink = {
        let token = token.clone();
        let seen = seen.clone();
        Rc::new(move |done, _, _| {
            if done > 0 {
                seen.set(true);
                token.cancel();
            }
        })
    };
    let result = cancel::scope(&token, Some(sink), || super::image::kept_parts(parts, 50));
    assert!(seen.get(), "cancellation was requested after the first part");
    assert!(matches!(result, Err(crate::EngineError::Cancelled)), "{result:?}");
}

#[test]
fn image_cutoff_spatial_neighbors_match_exhaustive_search() {
    use super::image::{Neighbor, PartNeighbors, letter_beside};
    use kurbo::Rect;
    let mut boxes: Vec<_> = (0..120)
        .map(|i| {
            let x = (i % 12) as f64 * 31.0 - 150.0;
            let y = (i / 12) as f64 * 39.0 - 200.0;
            Rect::new(x, y, x + 4.0 + (i % 7) as f64, y + 3.0 + (i % 5) as f64 * 9.0)
        })
        .collect();
    // Equal heights exercise the exhaustive rule's input-order tie break. Wide boxes
    // cross tree regions without enumerating a coordinate range.
    boxes.extend([Rect::new(-90.0, -10.0, -80.0, 40.0), Rect::new(80.0, -10.0, 90.0, 40.0), Rect::new(-1e12, 70.0, 1e12, 80.0)]);
    let index = PartNeighbors::new(&boxes).unwrap();
    for small in boxes.iter().copied().chain([Rect::new(-1.0, 0.0, 1.0, 5.0), Rect::new(-1e15, 15.0, 1e15, 16.0)]) {
        assert_eq!(index.neighbor(small), Neighbor::Exact(letter_beside(small, &boxes)), "{small:?}");
    }
    let invalid = [Rect::ZERO, Rect::new(0.0, 0.0, f64::INFINITY, 10.0), Rect::new(f64::NAN, 0.0, 1.0, 20.0)];
    let index = PartNeighbors::new(&invalid).unwrap();
    for small in invalid {
        assert_eq!(index.neighbor(small), Neighbor::Exact(None));
    }
}

#[test]
fn image_cutoff_spatial_fallback_keeps_punctuation_pairs_whole() {
    use super::image::{Neighbor, PartNeighbors};
    use kurbo::{Rect, Shape};
    let letter = Rect::new(0.0, 0.0, 10.0, 25.0);
    let upper = Rect::new(15.0, 16.0, 20.0, 21.0);
    let lower = Rect::new(15.0, 40.0, 20.0, 45.0);
    assert_eq!(super::image::grouped(vec![letter.to_path(0.1), upper.to_path(0.1), lower.to_path(0.1)]).len(), 2);
    // Many overlapping candidates defeat pruning. Their boxes can be arbitrarily wide.
    let mut boxes: Vec<_> = (0..5000).map(|i| Rect::new(-1e12 - i as f64, 0.0, 1e12, 25.0)).collect();
    boxes.extend([letter, upper, lower]);
    assert!(matches!(PartNeighbors::new(&boxes).unwrap().neighbor(upper), Neighbor::Conservative(h) if h >= letter.height()));
    let earlier = Rect::new(0.0, -100.0, 10.0, -75.0).to_path(0.1);
    let mut parts = vec![earlier.clone()];
    parts.extend(boxes.iter().map(|b| b.to_path(0.1)));
    let (kept, cut) = super::image::kept_parts(parts, 5003).unwrap();
    assert!(cut);
    assert_eq!(kept, vec![earlier], "the punctuation row must be omitted whole");
}

#[test]
fn image_cutoff_keeps_close_separate_rows() {
    use kurbo::{Rect, Shape};
    let parts = (0..65)
        .flat_map(|row| {
            (0..64).map(move |col| Rect::new(col as f64 * 30.0, row as f64 * 32.0, col as f64 * 30.0 + 10.0, row as f64 * 32.0 + 20.0).to_path(0.1))
        })
        .collect();
    let (kept, cut) = super::image::kept_parts(parts, 4096).unwrap();
    assert!(cut);
    assert_eq!(kept.len(), 4096);
    assert!(kept.iter().all(|p| p.bounding_box().y0 < 64.0 * 32.0));
}

#[test]
fn zero_threshold_does_not_truncate_images_past_the_piece_limit() {
    for threshold in [0, 128] {
        let mut s = session();
        let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "a", "size": 36, "font": "Source Sans 3", "style": "Regular"}));
        let path = outline_of(&s, g);
        let (png, _) = drawn(&path, 3.0, 12.0);
        let (img, _) = placed_image(&mut s, &png);
        s.edit("test", |d, _| {
            let parent = d.parent_of(NodeId(g));
            for _ in 1..super::MAX_PIECES {
                let id = d.alloc_id();
                let (_, at, _) = d.position(NodeId(img)).unwrap();
                d.insert(parent, at, vectorcraft_doc::Node::path(id, craft_geom::PathData::from_bezpath(&path), Default::default())).unwrap();
            }
            Ok(())
        })
        .unwrap();
        s.execute("select.all", &json!({})).unwrap();
        let roots = super::selected_roots(&s).unwrap();
        let (pieces, truncated, _) = super::retype_pieces(&s.doc().unwrap().doc, &roots, Some(threshold)).unwrap();
        assert_eq!(pieces.len(), super::MAX_PIECES);
        assert_eq!(truncated, threshold != 0);
        // An earlier outline omission still reports truncation at threshold zero.
        let mut repeated = roots.clone();
        repeated.insert(0, NodeId(g));
        assert!(super::retype_pieces(&s.doc().unwrap().doc, &repeated, Some(threshold)).unwrap().1);
        s.edit("test", |d, _| {
            let NodeKind::Image(im) = &d.node(NodeId(img)).unwrap().kind else { panic!("image") };
            d.images.remove(&im.key.clone());
            Ok(())
        })
        .unwrap();
        assert!(super::retype_pieces(&s.doc().unwrap().doc, &roots, Some(threshold)).err().unwrap().to_string().contains("missing"));
        s.edit("test", |d, _| {
            let NodeKind::Image(im) = &d.node(NodeId(img)).unwrap().kind else { panic!("image") };
            d.images.insert(im.key.clone(), vectorcraft_doc::ImageBlob::png(vec![0, 1, 2]));
            Ok(())
        })
        .unwrap();
        assert!(super::retype_pieces(&s.doc().unwrap().doc, &roots, Some(threshold)).err().unwrap().to_string().contains("could not decode image"));
    }
}

#[test]
fn image_cutoff_keeps_dots_above_and_below_their_stems() {
    use kurbo::{Rect, Shape};
    for below in [false, true] {
        let earlier = Rect::new(0.0, -100.0, 10.0, -75.0).to_path(0.1);
        let stem = Rect::new(0.0, 0.0, 10.0, 40.0).to_path(0.1);
        let dot = if below { Rect::new(0.0, 50.0, 10.0, 60.0) } else { Rect::new(0.0, -20.0, 10.0, -10.0) }.to_path(0.1);
        let parts = vec![earlier.clone(), stem, dot];
        assert_eq!(super::image::grouped(parts.clone()).len(), 2);
        let (kept, cut) = super::image::kept_parts(parts.clone(), 2).unwrap();
        assert!(cut);
        assert_eq!(kept, vec![earlier]);
        assert_eq!(super::image::kept_parts(parts.clone(), 3).unwrap(), (parts, false));
    }
}

#[test]
fn image_fill_samples_only_opaque_retained_ink_and_honors_cancel() {
    use kurbo::{Rect, Shape};
    use vectorcraft_color::Color;
    use vectorcraft_doc::cancel::{self, CancelToken};
    let mut ring = Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1);
    ring.extend(Rect::new(2.0, 2.0, 8.0, 8.0).to_path(0.1).iter());
    let raster = vectorcraft_trace::Raster::from_fn(10, 10, |x, y| {
        if (2..8).contains(&x) && (2..8).contains(&y) {
            [0, 0, 0, 255]
        } else if x == 0 {
            [0, 0, 0, 0]
        } else {
            [80, 80, 80, 255]
        }
    });
    assert_eq!(super::image::ink_color(&raster, 128, std::slice::from_ref(&ring)).unwrap(), Color::rgb8(80, 80, 80));
    // The two shades each cover 32 of the ring's 64 retained pixels.
    let dark = vectorcraft_trace::Raster::from_fn(10, 10, |x, _| if x < 5 { [20, 20, 20, 255] } else { [80, 80, 80, 255] });
    assert_eq!(super::image::ink_color(&dark, 128, std::slice::from_ref(&ring)).unwrap(), Color::rgb8(20, 20, 20));
    assert_eq!(super::image::ink_color(&raster, 0, std::slice::from_ref(&ring)).unwrap(), Color::rgb8(0, 0, 0));
    assert_eq!(super::image::ink_color(&raster, 128, &[]).unwrap(), Color::rgb8(0, 0, 0));
    let mut missing_pixels = raster.clone();
    missing_pixels.rgba.clear();
    assert_eq!(super::image::ink_color(&missing_pixels, 128, std::slice::from_ref(&ring)).unwrap(), Color::rgb8(0, 0, 0));
    let token = CancelToken::new();
    token.cancel();
    assert!(matches!(cancel::scope(&token, None, || super::image::ink_color(&raster, 128, &[ring])), Err(crate::EngineError::Cancelled)));
}

#[test]
fn image_retained_ink_preserves_display_rgb_in_working_space() {
    use kurbo::{Rect, Shape};
    use vectorcraft_color::{Color, cms};
    let mut ring = Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1);
    ring.extend(Rect::new(2.0, 2.0, 8.0, 8.0).to_path(0.1).iter());
    let raster = vectorcraft_trace::Raster::from_fn(10, 10, |x, y| {
        if (2..8).contains(&x) && (2..8).contains(&y) {
            [0, 0, 0, 255]
        } else if x == 0 {
            [0, 0, 0, 127]
        } else {
            [200, 60, 40, 255]
        }
    });
    let want = [200u8, 60, 40].map(|v| f32::from(v) / 255.0);
    for profile in [cms::SRGB, cms::PROPHOTO_RGB] {
        let settings = cms::ColorSettings { rgb: profile.into(), ..Default::default() };
        cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
            if profile == cms::PROPHOTO_RGB {
                let misread = Color::rgb8(200, 60, 40).to_rgb();
                assert!(misread.iter().zip(want).any(|(a, b)| (a - b).abs() > 5.0 / 255.0), "{misread:?}");
            }
            let ink = super::image::ink_color(&raster, 128, std::slice::from_ref(&ring)).unwrap();
            assert!(matches!(ink, Color::Rgb { .. }));
            let shown = ink.to_rgb();
            assert!(shown.iter().zip(want).all(|(a, b)| (a - b).abs() <= 2.0 / 255.0), "{profile}: {shown:?} vs {want:?}");
            let empty = super::image::ink_color(&raster, 0, std::slice::from_ref(&ring)).unwrap().to_rgb();
            assert!(empty.iter().all(|v| v.abs() <= 1.0 / 255.0), "{profile}: empty ink {empty:?}");
        });
    }
}

#[test]
fn fitted_image_ink_averages_converted_source_pixels() {
    use kurbo::{Rect, Shape};
    use vectorcraft_color::{Color, cms};
    use vectorcraft_doc::source_icc::{SampleProfile, Scratch};
    use vectorcraft_trace::Raster;

    let cms = std::sync::Arc::new(cms::Cms::default());
    cms::with_active(cms, || {
        let source = cms::icc::builtin_rgb(cms::PROPHOTO_RGB).unwrap().bytes().unwrap();
        let profile = SampleProfile::resolve(Some(&source), true);
        assert!(profile.needs_conversion());
        let raw = Raster::from_fn(5, 3, |x, y| {
            if x == 1 && y == 0 {
                [255, 255, 255, 0]
            } else if x.is_multiple_of(2) {
                [100, 0, 10, 255]
            } else {
                [0, 70, 40, 255]
            }
        });
        let fitted = Raster::fitted(&raw, 4);
        let mut converted = raw;
        profile.convert_rgba(converted.rgba.as_chunks_mut::<4>().0, &mut Scratch::default());
        let expected = Raster::fitted(&converted, 4);
        let [r, g, b, _] = expected.pixel(0, 0);
        let path = Rect::new(0.0, 0.0, 1.0, 1.0).to_path(0.1);
        let ink = super::image::profiled_ink_color(&fitted, super::image::Ink::dark(128), &[path], &profile, Some(&converted)).unwrap();
        assert_eq!(ink, Color::rgb8(r, g, b), "conversion precedes the alpha-weighted source average");
    });
}

#[test]
fn image_cutoff_stacked_fallback_keeps_a_dot_with_its_stems() {
    use kurbo::{Rect, Shape};
    let earlier = Rect::new(0.0, -100.0, 10.0, -75.0).to_path(0.1);
    let mut parts = vec![earlier.clone()];
    parts.extend((0..5000).map(|i| Rect::new(-1e12 - i as f64, 0.0, 1e12, 40.0).to_path(0.1)));
    parts.push(Rect::new(0.0, 50.0, 10.0, 60.0).to_path(0.1));
    let (kept, cut) = super::image::kept_parts(parts, 5001).unwrap();
    assert!(cut);
    assert_eq!(kept, vec![earlier]);
}

#[test]
fn image_letter_room_excludes_omitted_ink_from_the_fill() {
    use vectorcraft_color::{Color, Paint};
    let mut s = session();
    let raster = vectorcraft_trace::Raster::from_fn(100, 60, |x, y| {
        if (10..50).contains(&y) && (10..30).contains(&x) {
            [80, 80, 80, 255]
        } else if (10..50).contains(&y) && (60..80).contains(&x) {
            [0, 0, 0, 255]
        } else {
            [255, 255, 255, 255]
        }
    });
    let (id, _) = placed_image(&mut s, &raster.encode_png());
    let d = &s.doc().unwrap().doc;
    let n = d.node(NodeId(id)).unwrap();
    let NodeKind::Image(img) = &n.kind else { panic!("image") };
    for room in [0, 1, 2, 3] {
        let (mut next, mut cut) = (d.peek_next_id(), false);
        let (pieces, _) = super::image::letters(d, n, img, 128, (room, 0), &mut next, &mut cut).unwrap();
        assert_eq!(pieces.len(), room.min(2));
        assert_eq!(cut, room < 2);
        if let Some(first) = pieces.first() {
            let gray = if room == 1 { 80 } else { 0 };
            assert_eq!(first.appearance.fill_paint(), Paint::solid(Color::rgb8(gray, gray, gray)));
        }
    }
}

#[test]
fn matched_image_letters_on_one_line_keep_distinct_colors_of_the_same_tone() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{CharStyle, TextObject};

    let mut s = session();
    let raster = vectorcraft_trace::Raster::from_fn(100, 60, |x, y| {
        if (10..50).contains(&y) && (10..30).contains(&x) {
            [120, 0, 0, 255]
        } else if (10..50).contains(&y) && (60..80).contains(&x) {
            [0, 0, 120, 255]
        } else {
            [255, 255, 255, 255]
        }
    });
    let (id, _) = placed_image(&mut s, &raster.encode_png());
    let d = &s.doc().unwrap().doc;
    let n = d.node(NodeId(id)).unwrap();
    let NodeKind::Image(img) = &n.kind else { panic!("image") };
    let (mut next, mut cut) = (d.peek_next_id(), false);
    let (pieces, _) = super::image::letters(d, n, img, 128, (2, 0), &mut next, &mut cut).unwrap();
    let [a, b] = pieces.as_slice() else { panic!("two letters") };
    assert_eq!(a.appearance, b.appearance, "matching still sees one ink");
    let fills: Vec<_> = pieces.iter().map(|pc| pc.sampled.as_ref().and_then(|sample| sample.fill())).collect();
    let style = CharStyle { fill: a.appearance.fill_paint(), ..CharStyle::default() };
    let mut text = TextObject::point(kurbo::Point::ORIGIN, "A V", style.clone());
    super::apply_image_ink(&mut text, &fills);

    assert_eq!(text.plain_text(), "A V");
    let [red, blue] = text.runs.as_slice() else { panic!("{:?}", text.runs) };
    assert_eq!((&*red.text, &*blue.text), ("A ", "V"));
    assert_eq!(red.style.fill, Paint::solid(Color::rgb8(120, 0, 0)));
    assert_eq!(blue.style.fill, Paint::solid(Color::rgb8(0, 0, 120)));

    // A second row or a one-letter result still starts with the pooled color.
    for (letter, fill) in ["A", "V"].into_iter().zip(&fills) {
        let mut line = TextObject::point(kurbo::Point::ORIGIN, letter, style.clone());
        super::apply_image_ink(&mut line, std::slice::from_ref(fill));
        assert_eq!(line.runs.len(), 1);
        assert_eq!(&line.runs[0].style.fill, fill.as_ref().expect("the letter's sampled fill"));
    }

    // The matching pass can recover several characters from one connected ink shape.
    let read = super::touching::Touching::new(0, vec![(a.path.clone(), vec![]), (a.path.clone(), vec![])], 1);
    let split = super::touching::separated(pieces, vec![read], None);
    let after: Vec<_> = split.pieces.iter().map(|pc| pc.sampled.as_ref().and_then(|sample| sample.fill())).collect();
    assert_eq!(after, [fills[0].clone(), fills[0].clone(), fills[1].clone()]);
}

#[test]
fn image_letters_preserve_tagged_working_rgb() {
    if !crate::tests::in_own_process("cmd::retype::tests::image_letters_preserve_tagged_working_rgb") {
        return;
    }
    image_letters_tagged_rgb(vectorcraft_color::cms::PROPHOTO_RGB);
}

#[test]
fn image_letters_use_displayed_colors_of_other_rgb_profiles() {
    if !crate::tests::in_own_process("cmd::retype::tests::image_letters_use_displayed_colors_of_other_rgb_profiles") {
        return;
    }
    image_letters_tagged_rgb(vectorcraft_color::cms::SRGB);
    image_letters_tagged_rgb(vectorcraft_color::cms::DISPLAY_P3);
}

#[test]
fn image_letters_average_displayed_ink_without_changing_raw_recognition() {
    use crate::tests::prophoto_png;
    use vectorcraft_color::{Paint, cms};

    let png = prophoto_png(100, 60, |x, y| {
        if (10..50).contains(&y) && (10..30).contains(&x) {
            if x % 2 == 0 { [80, 20, 20, 255] } else { [20, 80, 20, 255] }
        } else {
            [255, 255, 255, 255]
        }
    });
    let src = cms::icc::builtin_rgb(cms::PROPHOTO_RGB).unwrap().bytes().unwrap();
    let raw = image::load_from_memory(&png).unwrap();
    let shown = vectorcraft_doc::source_icc::in_srgb(raw, Some(&src)).into_rgba8();
    let [r, g, b, _] = shown.get_pixel(10, 20).0;
    let [r2, g2, b2, _] = shown.get_pixel(11, 20).0;
    let expected =
        [r, g, b].map(f32::from).into_iter().zip([r2, g2, b2].map(f32::from)).map(|(a, b)| ((a + b) * 0.5).round() / 255.0).collect::<Vec<_>>();
    let settings = cms::ColorSettings { rgb: cms::SRGB.into(), ..Default::default() };
    cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
        let mut s = session();
        s.execute("edit.assignProfile", &json!({"rgb": cms::SRGB})).unwrap();
        let (id, _) = placed_image(&mut s, &png);
        let d = &s.doc().unwrap().doc;
        let n = d.node(NodeId(id)).unwrap();
        let NodeKind::Image(img) = &n.kind else { panic!("image") };
        let (mut next, mut cut) = (d.peek_next_id(), false);
        let (pieces, _) = super::image::letters(d, n, img, 128, (1, 0), &mut next, &mut cut).unwrap();
        assert_eq!(pieces.len(), 1, "raw ink remains a single recognized contour");
        assert!(!cut);
        let Paint::Solid { color, .. } = pieces[0].appearance.fill_paint() else { panic!("a solid letter fill") };
        let rgb = color.to_rgb();
        assert_eq!(rgb.len(), expected.len());
        for (actual, wanted) in rgb.into_iter().zip(&expected) {
            assert!((actual - *wanted).abs() <= 2.0 / 255.0, "{rgb:?} vs {expected:?}");
        }
    });
}

fn image_letters_tagged_rgb(working: &str) {
    use crate::tests::{TAGGED_INK, assert_tagged_ink, prophoto_png, tagged_working_display};
    use vectorcraft_color::{Paint, cms};

    let [r, g, b] = TAGGED_INK;
    let png = prophoto_png(100, 60, |x, y| {
        if (10..50).contains(&y) && (10..30).contains(&x) {
            [r, g, b, 255]
        } else if (10..50).contains(&y) && (60..80).contains(&x) {
            [0, 0, 0, 255]
        } else {
            [255, 255, 255, 255]
        }
    });
    let settings = cms::ColorSettings { rgb: working.into(), ..Default::default() };
    cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
        let mut s = session();
        s.execute("edit.assignProfile", &json!({"rgb": working})).unwrap();
        let (id, _) = placed_image(&mut s, &png);
        let d = &s.doc().unwrap().doc;
        let n = d.node(NodeId(id)).unwrap();
        let NodeKind::Image(img) = &n.kind else { panic!("image") };
        let expected = tagged_working_display(&d.images[&img.key]);
        let (mut next, mut cut) = (d.peek_next_id(), false);
        let (pieces, _) = super::image::letters(d, n, img, 128, (1, 0), &mut next, &mut cut).unwrap();
        assert_eq!(pieces.len(), 1);
        assert!(cut, "the second letter was omitted");
        let first = &pieces[0];
        assert_eq!(first.image, Some(n.id));
        assert_eq!(first.opacity, n.opacity);
        let Paint::Solid { color, .. } = first.appearance.fill_paint() else { panic!("expected a solid letter fill") };
        assert_tagged_ink(color, expected);
    });
}

#[test]
fn image_fill_visits_only_edges_crossing_each_scan_row() {
    use kurbo::{Rect, Shape};
    let mut path = Rect::new(0.0, 0.0, 20.0, 1000.0).to_path(0.1);
    for y in (2..998).step_by(4) {
        path.extend(Rect::new(2.0, f64::from(y), 18.0, f64::from(y + 1)).to_path(0.1).iter());
    }
    // This contour lies entirely between sample rows and contributes no crossings.
    path.extend(Rect::new(2.0, 0.1, 18.0, 0.2).to_path(0.1).iter());
    let mut edges = super::image::InkEdges::new(&path);
    let mut visits = 0;
    for y in 0..1000 {
        let xs: Vec<_> = edges.crossings(f64::from(y) + 0.5).collect();
        let hole = (2..998).contains(&y) && y % 4 == 2;
        assert_eq!(xs.len(), if hole { 4 } else { 2 });
        visits += xs.len();
    }
    assert!(visits < 3000, "inactive hole edges must not be visited: {visits}");
    assert_eq!(edges.crossings(1000.5).count(), 0);
    assert_eq!(super::image::InkEdges::new(&kurbo::BezPath::new()).crossings(0.5).count(), 0);
    let raster = vectorcraft_trace::Raster::from_fn(20, 1000, |x, y| {
        if (2..18).contains(&x) && (2..998).contains(&y) && y % 4 == 2 { [0, 0, 0, 255] } else { [80, 80, 80, 255] }
    });
    assert_eq!(super::image::ink_color(&raster, 128, &[path]).unwrap(), vectorcraft_color::Color::rgb8(80, 80, 80));
}

#[test]
fn image_cutoff_retains_raised_marks_with_their_lowercase_context() {
    use kurbo::{Rect, Shape};
    let rect = |x0, y0, x1, y1| Rect::new(x0, y0, x1, y1).to_path(0.1);
    for (gap, stroke_shift) in [(12.0, 0.0), (16.0, 0.0), (12.0, -1.0), (15.0, -1.0), (16.0, -1.0)] {
        let mut parts: Vec<_> = (0..2047)
            .flat_map(|i| {
                let (x, y) = ((i % 64) as f64 * 30.0, (i / 64) as f64 * 70.0);
                [rect(x, y, x + 10.0, y + 30.0), rect(x, y - 8.0, x + 10.0, y - 3.0)]
            })
            .collect();
        let marks = [rect(0.0, 2600.0, 2.0, 2616.0), rect(4.0, 2600.0 + stroke_shift, 6.0, 2616.0 + stroke_shift)];
        let lower = [rect(10.0, 2616.0 + gap, 20.0, 2646.0 + gap), rect(30.0, 2616.0 + gap, 40.0, 2646.0 + gap)];
        parts.extend(marks);
        parts.extend(lower);
        let (kept, cut) = super::image::kept_parts(parts.clone(), 4096).unwrap();
        assert!(cut);
        assert_eq!(kept.len(), if gap <= 15.0 { 4094 } else { 4096 }, "gap {gap}");
        assert_eq!(super::image::kept_parts(parts.clone(), parts.len()).unwrap(), (parts, false));
    }
}

#[test]
fn image_cutoff_baseline_punctuation_does_not_bridge_tight_rows() {
    use kurbo::{Rect, Shape};
    for paired in [false, true] {
        let parts: Vec<_> = (0..65)
            .flat_map(|row| {
                (0..32).flat_map(move |col| {
                    let (x, y) = (col as f64 * 40.0, row as f64 * 32.0);
                    let mut row =
                        vec![Rect::new(x, y, x + 10.0, y + 24.0).to_path(0.1), Rect::new(x + 15.0, y + 21.0, x + 18.0, y + 24.0).to_path(0.1)];
                    if paired {
                        row.push(Rect::new(x + 15.0, y + 4.0, x + 18.0, y + 7.0).to_path(0.1));
                    }
                    row
                })
            })
            .collect();
        let per_row = if paired { 96 } else { 64 };
        let (kept, cut) = super::image::kept_parts(parts, 4096).unwrap();
        assert!(cut);
        assert_eq!(kept.len(), (4096 / per_row) * per_row);
        for row in 0..65 {
            let count = kept.iter().filter(|p| (p.bounding_box().y0 / 32.0).floor() == row as f64).count();
            assert!(count == 0 || count == per_row, "row {row}: {count}");
        }
    }
}

#[test]
fn image_cutoff_mixed_height_letters_do_not_bridge_tight_rows() {
    use kurbo::{Rect, Shape};
    for (lowercase_height, capital_every) in [(20.0, 2), (22.0, 2), (20.0, 64)] {
        let parts: Vec<_> = (0..65)
            .flat_map(|row| {
                (0..64).map(move |col| {
                    let (x, y) = (col as f64 * 20.0, row as f64 * 32.0);
                    let height = if col % capital_every == 0 { 24.0 } else { lowercase_height };
                    Rect::new(x, y + 24.0 - height, x + 10.0, y + 24.0).to_path(0.1)
                })
            })
            .collect();
        let (kept, cut) = super::image::kept_parts(parts, 4096).unwrap();
        assert!(cut);
        assert_eq!(kept.len(), 4096, "lowercase height {lowercase_height}");
        for row in 0..65 {
            let count = kept.iter().filter(|p| (p.bounding_box().y0 / 32.0).floor() == row as f64).count();
            assert_eq!(count, if row < 64 { 64 } else { 0 }, "row {row}, lowercase height {lowercase_height}");
        }
    }
}
