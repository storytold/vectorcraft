use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind, TextObject};

use crate::Session;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s
}

/// Point text, outlined: the id of the outlines' group.
fn outlined(s: &mut Session, mut p: serde_json::Value) -> u64 {
    // A text without a font is set in the system's default face, which differs from machine to
    // machine and decides which glyphs a near match can tell apart.
    if p.get("font").is_none() {
        p["font"] = json!("Source Sans 3");
        p["style"] = json!("Regular");
    }
    let id = s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap()
}

fn text_of(s: &Session, id: u64) -> TextObject {
    let NodeKind::Text(t) = &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("text object") };
    (**t).clone()
}

fn near(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

#[test]
fn outlined_point_text_retypes_to_the_same_text_font_size_and_place() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "Retype me, 42!", "size": 36, "font": "Source Sans 3", "style": "Regular"}));
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["Retype me, 42!"]), "{r}");
    assert_eq!(r["unmatched"], json!([]));
    let id = r["ids"][0].as_u64().unwrap();
    let t = text_of(&s, id);
    assert_eq!(t.plain_text(), "Retype me, 42!");
    let st = t.first_style();
    assert_eq!((st.font_family.as_str(), st.font_style.as_str()), ("Source Sans 3", "Regular"));
    assert!(near(st.size, 36.0, 0.01), "size {}", st.size);
    let o = t.xf.translation();
    assert!(near(o.x, 40.0, 0.01) && near(o.y, 100.0, 0.01), "baseline start {o:?}");
    // The outlines are gone, in one undo step that brings them back.
    let d = &s.doc().unwrap().doc;
    assert!(d.node(NodeId(g)).is_none(), "the emptied group goes");
    s.execute("edit.undo", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.node(NodeId(g)).is_some() && d.node(NodeId(id)).is_none());
}

#[test]
fn turned_bold_and_serif_type_keeps_its_font_and_angle() {
    let mut s = session();
    let a = outlined(&mut s, json!({"x": 100, "y": 200, "text": "Bold", "size": 24, "font": "Source Sans 3", "style": "Bold", "rotation": 30}));
    let b = outlined(&mut s, json!({"x": 300, "y": 80, "text": "Serif", "size": 18, "font": "Source Serif 4", "style": "Regular"}));
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["Bold", "Serif"]), "{r}");
    let ids: Vec<u64> = r["ids"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    let bold = text_of(&s, ids[0]);
    assert_eq!(bold.first_style().font_style, "Bold");
    assert!(near(bold.first_style().size, 24.0, 0.01));
    // text.create turns as kurbo does: compare the turn the new type has with the old one's.
    let turned = kurbo::Affine::translate((100.0, 200.0)) * craft_geom::rotate_deg(30.0);
    for (x, y) in bold.xf.as_coeffs().iter().zip(turned.as_coeffs()) {
        assert!(near(*x, y, 1e-3), "{:?} vs {:?}", bold.xf, turned);
    }
    let serif = text_of(&s, ids[1]);
    assert_eq!(serif.first_style().font_family, "Source Serif 4");
    assert!(near(serif.first_style().size, 18.0, 0.01));
}

#[test]
fn a_drawn_shape_is_reported_and_left_alone() {
    let mut s = session();
    let rect = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [rect]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let e = s.execute("type.retype", &json!({})).unwrap_err().to_string();
    assert!(e.contains("no selected shape matches"), "{e}");
    assert!(s.doc().unwrap().doc == before, "nothing changes");
    // With outlines that would match, a bad `fonts` is refused for itself, and nothing changes.
    let g = outlined(&mut s, json!({"x": 40, "y": 200, "text": "AB", "size": 40}));
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    for bad in [json!("Source Sans 3"), json!([1]), json!({"family": "x"}), json!(null)] {
        let e = s.execute("type.retype", &json!({"fonts": bad})).unwrap_err().to_string();
        assert!(e.contains("fonts must be a list of family names"), "{e}");
    }
    assert!(s.doc().unwrap().doc == before);
}

#[test]
fn a_mark_in_one_font_starts_its_line_as_another_fonts_character() {
    use vectorcraft_text::test_fonts::{SPACING_COMMA_FAMILY, spacing_comma_font};
    // The comma below of Source Sans 3 is only marks there, and a modifier letter in this face.
    vectorcraft_text::FontDb::global().add_font(spacing_comma_font().unwrap());
    // Named, so it is among the fonts compared first, however many faces are loaded before it.
    let fonts = json!([SPACING_COMMA_FAMILY]);
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "\u{326}", "size": 40, "font": "Source Sans 3", "style": "Regular"}));
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({"fonts": fonts})).unwrap();
    assert_eq!(r["texts"], json!(["\u{2bb}"]), "{r}");
    assert_eq!(r["fonts"][0]["family"], json!(SPACING_COMMA_FAMILY), "{r}");
    // After a base, it joins the line as the mark; moved off its base, the split leaves it first,
    // and it becomes the other face's character there.
    let g = outlined(&mut s, json!({"x": 40, "y": 200, "text": "x\u{326}yz", "size": 40, "font": "Source Sans 3", "style": "Regular"}));
    let mark = s.doc().unwrap().doc.children(Some(NodeId(g))).unwrap()[1].id.0;
    s.execute("select.set", &json!({"ids": [mark]})).unwrap();
    s.execute("object.move", &json!({"dx": 3, "dy": 0})).unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({"fonts": fonts})).unwrap();
    assert_eq!((&r["texts"], &r["unmatched"]), (&json!(["x", "\u{2bb}", "yz"]), &json!([])), "{r}");
    assert_eq!(r["fonts"][1]["family"], json!(SPACING_COMMA_FAMILY), "{r}");
}

#[test]
fn a_combining_mark_starts_no_line() {
    // A combining mark on its own (a drawn dot, bar or ring is the same shape) stays an outline.
    // The calls that leave a shape an outline leave the installed fonts out, so what this machine
    // has installed does not change the result.
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "\u{312}", "size": 40, "font": "Source Sans 3", "style": "Regular"}));
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let e = s.execute("type.retype", &json!({"installed": false})).unwrap_err().to_string();
    assert!(e.contains("no selected shape matches"), "{e}");
    assert!(s.doc().unwrap().doc == before, "nothing changes");
    // A shape that is both a mark (tilde below) and a character (small tilde) starts its line as
    // the character.
    let g = outlined(&mut s, json!({"x": 140, "y": 100, "text": "\u{303}", "size": 40, "font": "Source Sans 3", "style": "Regular"}));
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["\u{2dc}"]), "{r}");
    // A glyph after it does not turn it back into the mark (diaeresis below, diaeresis).
    let g = outlined(&mut s, json!({"x": 240, "y": 100, "text": "\u{324}a", "size": 40, "font": "Source Sans 3", "style": "Regular"}));
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!((&r["texts"], &r["unmatched"]), (&json!(["\u{a8}", "a"]), &json!([])), "{r}");
    // First on a line, the mark stays an outline and the glyphs after it are retyped.
    let g = outlined(&mut s, json!({"x": 40, "y": 200, "text": "\u{312}ab", "size": 40, "font": "Source Sans 3", "style": "Regular"}));
    let mark = s.doc().unwrap().doc.children(Some(NodeId(g))).unwrap()[0].id.0;
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
    assert_eq!(r["texts"], json!(["ab"]), "{r}");
    assert_eq!(r["unmatched"], json!([mark]));
    // After a base, the mark is retyped with it.
    let g = outlined(&mut s, json!({"x": 40, "y": 300, "text": "x\u{323}", "size": 40, "font": "Source Sans 3", "style": "Regular"}));
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["x\u{323}"]), "{r}");
    // Moved off its base, the mark is where the line splits, and the part after the split does
    // not start with it either.
    let g = outlined(&mut s, json!({"x": 300, "y": 200, "text": "x\u{312}yz", "size": 40, "font": "Source Sans 3", "style": "Regular"}));
    let mark = s.doc().unwrap().doc.children(Some(NodeId(g))).unwrap()[1].id.0;
    s.execute("select.set", &json!({"ids": [mark]})).unwrap();
    s.execute("object.move", &json!({"dx": 3, "dy": 0})).unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
    assert_eq!((&r["texts"], &r["unmatched"]), (&json!(["x", "yz"]), &json!([mark])), "{r}");
    // A mark that is also another character (dot below, dot above) becomes that character there.
    let g = outlined(&mut s, json!({"x": 300, "y": 120, "text": "x\u{323}yz", "size": 40, "font": "Source Sans 3", "style": "Regular"}));
    let mark = s.doc().unwrap().doc.children(Some(NodeId(g))).unwrap()[1].id.0;
    s.execute("select.set", &json!({"ids": [mark]})).unwrap();
    s.execute("object.move", &json!({"dx": 3, "dy": 0})).unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!((&r["texts"], &r["unmatched"]), (&json!(["x", "\u{2d9}", "yz"]), &json!([])), "{r}");
    // Tracked, the part after the mark keeps the tracking its own glyphs are spaced by.
    let id = s
        .execute("text.create", &json!({"x": 40, "y": 60, "text": "x\u{312}yzw", "size": 40, "font": "Source Sans 3", "style": "Regular"}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 5, "tracking": 50})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let mark = s.doc().unwrap().doc.children(Some(NodeId(g))).unwrap()[1].id.0;
    s.execute("select.set", &json!({"ids": [mark]})).unwrap();
    s.execute("object.move", &json!({"dx": 3, "dy": 0})).unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
    assert_eq!((&r["texts"], &r["unmatched"]), (&json!(["x", "yzw"]), &json!([mark])), "{r}");
    assert_eq!(r["fonts"][1]["tracking"], json!(50.0), "{r}");
    // A one-contour glyph after a mark that stays an outline (a bar, then a dot) is alone, and
    // beside other shapes it stays an outline too.
    let dot = outlined(&mut s, json!({"x": 300, "y": 300, "text": "\u{312}.", "size": 40, "font": "Source Sans 3", "style": "Regular"}));
    let mut pair: Vec<u64> = s.doc().unwrap().doc.children(Some(NodeId(dot))).unwrap().iter().map(|n| n.id.0).collect();
    pair.sort_unstable();
    let word = outlined(&mut s, json!({"x": 40, "y": 380, "text": "ab", "size": 40, "font": "Source Sans 3", "style": "Regular"}));
    s.execute("select.set", &json!({"ids": [dot, word]})).unwrap();
    let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
    assert_eq!(r["texts"], json!(["ab"]), "{r}");
    let mut left: Vec<u64> = r["unmatched"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    left.sort_unstable();
    assert_eq!(left, pair, "{r}");
}

#[test]
fn marks_of_one_compound_path_each_become_their_own_character() {
    // Two marks that are also other characters (dot below, dot above; tilde, small tilde), moved
    // off their base and made one compound path: each becomes the character its own shape is.
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "x\u{323}\u{303}yz", "size": 40, "font": "Source Sans 3", "style": "Regular"}));
    let kids: Vec<u64> = s.doc().unwrap().doc.children(Some(NodeId(g))).unwrap().iter().map(|n| n.id.0).collect();
    assert_eq!(kids.len(), 5);
    s.execute("select.set", &json!({"ids": [kids[1], kids[2]]})).unwrap();
    s.execute("object.move", &json!({"dx": 3, "dy": 0})).unwrap();
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["unmatched"], json!([]), "{r}");
    let texts: Vec<&str> = r["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
    let mut marks = texts.get(1..3).unwrap_or_default().to_vec();
    marks.sort_unstable();
    assert_eq!((texts.first(), texts.get(3), texts.len()), (Some(&"x"), Some(&"yz"), 4), "{r}");
    assert_eq!(marks, ["\u{2d9}", "\u{2dc}"], "{r}");
}

#[test]
fn marks_first_after_a_split_leave_other_lines_their_tracking() {
    // Twenty marks moved off their base, each one first on its line in turn, do not use up the
    // measures of the other lines: the tracked line retyped with them keeps its tracking.
    let mut s = session();
    let marks = outlined(
        &mut s,
        json!({"x": 40, "y": 100, "text": format!("x{}a", "\u{312}".repeat(20)), "size": 40, "font": "Source Sans 3", "style": "Regular"}),
    );
    let mut moved: Vec<u64> = s.doc().unwrap().doc.children(Some(NodeId(marks))).unwrap().iter().map(|n| n.id.0).collect();
    assert_eq!(moved.len(), 22);
    moved = moved[1..21].to_vec();
    let id = s
        .execute("text.create", &json!({"x": 40, "y": 300, "text": "x\u{312}yzw", "size": 40, "font": "Source Sans 3", "style": "Regular"}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 5, "tracking": 50})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let tracked = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let mark = s.doc().unwrap().doc.children(Some(NodeId(tracked))).unwrap()[1].id.0;
    moved.push(mark);
    s.execute("select.set", &json!({"ids": moved})).unwrap();
    s.execute("object.move", &json!({"dx": 3, "dy": 0})).unwrap();
    s.execute("select.set", &json!({"ids": [marks, tracked]})).unwrap();
    // The installed fonts left out: what this machine has installed does not change the result.
    let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
    let texts = r["texts"].as_array().unwrap();
    let at = texts.iter().position(|t| t == "yzw").unwrap_or_else(|| panic!("yzw in {r}"));
    assert_eq!(r["fonts"][at]["tracking"], json!(50.0), "{r}");
    let mut left: Vec<u64> = r["unmatched"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    left.sort_unstable();
    moved.sort_unstable();
    assert_eq!(left, moved, "{r}");
}

#[test]
fn mixed_selection_retypes_the_glyphs_and_keeps_the_rest() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "Mix", "size": 30}));
    let rect = s.execute("shape.rectangle", &json!({"x": 10, "y": 200, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [g, rect]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["Mix"]));
    assert_eq!(r["unmatched"], json!([rect]));
    let d = &s.doc().unwrap().doc;
    assert!(matches!(d.node(NodeId(rect)).unwrap().kind, NodeKind::Path { .. }), "the rectangle stays");
}

#[test]
fn two_words_keep_their_space() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 20, "y": 60, "text": "two  words", "size": 20}));
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["two  words"]));
}

#[test]
fn craft_fonts_glyphs_retype_too() {
    let Some(f) = vectorcraft_text::CRAFT_FONTS.iter().find(|f| f.has_script("Jpan")) else {
        eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
        return;
    };
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 20, "y": 60, "text": "漢字です", "size": 20, "font": f.family, "style": f.style}));
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({"fonts": [f.family]})).unwrap();
    assert_eq!(r["texts"], json!(["漢字です"]), "{r}");
    assert_eq!(r["fonts"][0]["family"], json!(f.family));
}

fn children_of(s: &Session, g: u64) -> Vec<u64> {
    s.doc().unwrap().doc.node(NodeId(g)).unwrap().children().unwrap().iter().map(|c| c.id.0).collect()
}

#[test]
fn a_shape_between_glyphs_ends_the_line_so_paint_order_holds() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "AB", "size": 40}));
    let rect = s.execute("shape.rectangle", &json!({"x": 30, "y": 60, "width": 80, "height": 50})).unwrap()["id"].as_u64().unwrap();
    // The rectangle goes between A and B, inside the outlines' group.
    s.edit("test", |d, _| {
        let n = d.node(NodeId(rect)).unwrap().clone();
        d.remove(NodeId(rect))?;
        d.insert(Some(NodeId(g)), 1, n)?;
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["A", "B"]), "{r}");
    assert_eq!(r["unmatched"], json!([rect]));
    let ids: Vec<u64> = r["ids"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    assert_eq!(children_of(&s, g), vec![ids[0], rect, ids[1]], "A under the rectangle, B over it");
}

#[test]
fn glyphs_of_different_groups_and_transparency_stay_apart() {
    let mut s = session();
    let a = outlined(&mut s, json!({"x": 40, "y": 100, "text": "ab", "size": 20}));
    let b = outlined(&mut s, json!({"x": 120, "y": 100, "text": "ed", "size": 20}));
    let first_d = children_of(&s, b)[1];
    s.edit("test", |d, _| {
        d.node_mut(NodeId(b)).unwrap().opacity = 0.5;
        d.node_mut(NodeId(first_d)).unwrap().opacity = 0.25;
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["ab", "e", "d"]), "same baseline, other group; d has its own opacity: {r}");
    let ids: Vec<u64> = r["ids"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    let d = &s.doc().unwrap().doc;
    assert!(d.node(NodeId(a)).is_none(), "a plain group gives way to its type");
    assert_eq!(d.node(NodeId(b)).unwrap().opacity, 0.5, "the half-transparent group stays");
    assert_eq!(children_of(&s, b), vec![ids[1], ids[2]]);
    assert_eq!(s.doc().unwrap().doc.node(NodeId(ids[2])).unwrap().opacity, 0.25, "the glyph's own opacity carries over");
}

#[test]
fn live_type_between_glyphs_ends_the_line_too() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "AB", "size": 40}));
    let live = s.execute("text.create", &json!({"x": 30, "y": 90, "text": "x", "size": 60})).unwrap()["id"].as_u64().unwrap();
    s.edit("test", |d, _| {
        let n = d.node(NodeId(live)).unwrap().clone();
        d.remove(NodeId(live))?;
        d.insert(Some(NodeId(g)), 1, n)?;
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["A", "B"]), "{r}");
    let ids: Vec<u64> = r["ids"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    assert_eq!(children_of(&s, g), vec![ids[0], live, ids[1]], "B stays over the live type");
    let t = text_of(&s, ids[0]);
    assert!(t.first_style().features.iter().any(|f| f == "-liga"), "glyphs drawn one by one: no ligatures");
}

#[test]
fn an_open_path_along_a_glyph_is_not_a_glyph() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "I", "size": 40}));
    s.edit("test", |d, _| {
        let glyph = d.node(NodeId(g)).unwrap().children().unwrap()[0].id;
        for sp in &mut d.node_mut(glyph).unwrap().path_data_mut().unwrap().subpaths {
            sp.closed = false;
        }
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    assert!(s.execute("type.retype", &json!({"installed": false})).is_err(), "nothing matches");
}

#[test]
fn live_type_selected_between_loose_glyphs_still_ends_the_line() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "AB", "size": 40}));
    let live = s.execute("text.create", &json!({"x": 30, "y": 90, "text": "x", "size": 60})).unwrap()["id"].as_u64().unwrap();
    let (a, b) = (children_of(&s, g)[0], children_of(&s, g)[1]);
    // A, the live type and B as siblings in the layer, as Ungroup leaves them.
    s.edit("test", |d, _| {
        let (par, idx, _) = d.position(NodeId(g)).unwrap();
        let live_n = d.node(NodeId(live)).unwrap().clone();
        let (an, bn) = (d.node(NodeId(a)).unwrap().clone(), d.node(NodeId(b)).unwrap().clone());
        d.remove(NodeId(live))?;
        d.remove(NodeId(g))?;
        d.insert(par, idx, an)?;
        d.insert(par, idx + 1, live_n)?;
        d.insert(par, idx + 2, bn)?;
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [a, live, b]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["A", "B"]), "the selected live type between them ends the line: {r}");
}

/// Type made of a clipping path and a glyph it clips is art: the clip is released, and the glyph
/// left in it still shows.
#[test]
fn type_made_of_a_clipping_path_and_clipped_glyphs_releases_the_clip() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "beb", "size": 40}));
    let glyphs = children_of(&s, g);
    s.edit("Clip by the e", |d, _| {
        d.node_mut(NodeId(glyphs[1])).unwrap().set_clipping_path(true);
        d.node_mut(NodeId(g)).unwrap().set_clips(true);
        Ok(())
    })
    .unwrap();
    assert_eq!(s.doc().unwrap().doc.node(NodeId(g)).unwrap().clipping_path().map(|c| c.id.0), Some(glyphs[1]));
    s.execute("select.set", &json!({"ids": [glyphs[1], glyphs[2]]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["eb"]), "{r}");
    let text = r["ids"][0].as_u64().unwrap();
    assert_eq!(children_of(&s, g), [glyphs[0], text]);
    let d = &s.doc().unwrap().doc;
    assert!(!d.node(NodeId(g)).unwrap().clips() && !d.node(NodeId(text)).unwrap().is_clipping_path());
}

#[test]
fn glyphs_selected_inside_groups_join_only_their_siblings() {
    let mut s = session();
    let g1 = outlined(&mut s, json!({"x": 40, "y": 100, "text": "ab", "size": 20}));
    let g2 = outlined(&mut s, json!({"x": 70, "y": 100, "text": "ed", "size": 20}));
    let (a, b, c) = (children_of(&s, g1)[0], children_of(&s, g1)[1], children_of(&s, g2)[0]);
    s.execute("select.set", &json!({"ids": [a, b, c]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["ab", "e"]), "a and b are siblings; e is in another group: {r}");
    let d = &s.doc().unwrap().doc;
    assert!(d.node(NodeId(g2)).is_some(), "d's group stays with c's type and d in it");
}

#[test]
fn tracked_type_splits_where_its_spacing_cannot_be_set_again() {
    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 40, "y": 100, "text": "abe", "size": 30})).unwrap()["id"].as_u64().unwrap();
    // Less than half a space: no whole number of spaces makes up the gap (0.4 em would be two
    // spaces in this font, and the outlines cannot tell those apart from tracking).
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 1, "end": 3, "tracking": 50})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    let texts: Vec<String> = r["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().to_owned()).collect();
    assert_eq!(texts.concat(), "abe", "{r}");
    assert!(texts.len() > 1, "the tracked glyphs are set where the outlines are, not where untracked type puts them: {r}");
    assert_eq!(r["unmatched"], json!([]));
}

#[test]
fn a_masked_glyph_stays_an_outline() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "AB", "size": 40}));
    let a = children_of(&s, g)[0];
    s.edit("test", |d, _| {
        let art = vectorcraft_doc::Node::path(d.alloc_id(), craft_geom::PathData::default(), Default::default());
        d.node_mut(NodeId(a)).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["B"]), "{r}");
    assert_eq!(r["unmatched"], json!([a]));
    assert!(s.doc().unwrap().doc.node(NodeId(a)).unwrap().extras().mask.is_some(), "A keeps its mask");
}

#[test]
fn shapes_past_the_limits_are_reported_as_left_out() {
    let mut s = session();
    let top = outlined(&mut s, json!({"x": 40, "y": 100, "text": "A", "size": 40}));
    let deep = outlined(&mut s, json!({"x": 40, "y": 200, "text": "B", "size": 40}));
    // B, deeper than Retype looks.
    s.edit("test", |d, _| {
        let (par, idx, _) = d.position(NodeId(deep)).unwrap();
        let mut n = d.node(NodeId(deep)).unwrap().clone();
        d.remove(NodeId(deep))?;
        for _ in 0..20 {
            n = vectorcraft_doc::Node::group(d.alloc_id(), vec![std::sync::Arc::new(n)]);
        }
        let wrapper = n.id.0;
        d.insert(par, idx, n)?;
        Ok(wrapper)
    })
    .map(|w| s.execute("select.set", &json!({"ids": [top, w]})).unwrap())
    .unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["A"]));
    assert_eq!(r["truncated"], json!(true), "{r}");
}

#[test]
fn a_glyph_painted_beyond_what_type_takes_stays_an_outline() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "AB", "size": 40}));
    let a = children_of(&s, g)[0];
    s.edit("test", |d, _| {
        let n = d.node_mut(NodeId(a)).unwrap();
        let mut ap = (*n.appearance).clone();
        let fill = ap.items.iter().find(|i| i.is_fill()).unwrap().clone();
        ap.items.push(fill);
        n.appearance = ap.into();
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    // The installed fonts left out: what this machine has installed does not change the result.
    let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
    assert_eq!(r["texts"], json!(["B"]), "two fills: A stays an outline: {r}");
    assert_eq!(r["unmatched"], json!([a]));
}

#[test]
fn a_hidden_or_locked_glyph_stays_an_outline() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "ABD", "size": 40}));
    let k = children_of(&s, g);
    s.edit("test", |d, _| {
        d.node_mut(NodeId(k[0])).unwrap().visible = false;
        d.node_mut(NodeId(k[2])).unwrap().locked = true;
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["B"]), "{r}");
    let d = &s.doc().unwrap().doc;
    assert!(!d.node(NodeId(k[0])).unwrap().visible, "A stays a hidden outline");
    assert!(d.node(NodeId(k[2])).unwrap().locked, "D stays a locked outline");
}

#[test]
fn an_isolated_or_knockout_group_keeps_its_type_inside() {
    for case in ["isolate", "knockout", "knockout_shape"] {
        let mut s = session();
        let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "AB", "size": 40}));
        s.edit("test", |d, _| {
            let n = d.node_mut(NodeId(g)).unwrap();
            match case {
                "isolate" => n.isolate = true,
                "knockout" => n.knockout = vectorcraft_doc::Knockout::On,
                _ => n.knockout_shape = true,
            }
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [g]})).unwrap();
        let r = s.execute("type.retype", &json!({})).unwrap();
        let id = r["ids"][0].as_u64().unwrap();
        assert_eq!(children_of(&s, g), vec![id], "{case}: the group stays, holding the type");
    }
}

#[test]
fn type_turned_half_round_stays_one_object() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 300, "y": 200, "text": "Upside", "size": 30, "rotation": 180}));
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["Upside"]), "{r}");
}

#[test]
fn a_drawn_dot_or_bar_beside_type_stays_art() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "AB", "size": 40}));
    let dot = s.execute("shape.ellipse", &json!({"x": 300, "y": 60, "width": 8, "height": 8})).unwrap()["id"].as_u64().unwrap();
    // A bar that is exactly a hyphen of the font, somewhere else: the worst case.
    let bar = outlined(&mut s, json!({"x": 200, "y": 300, "text": "-", "size": 50}));
    s.execute("select.set", &json!({"ids": [g, dot, bar]})).unwrap();
    // The installed fonts left out: what this machine has installed does not change the result.
    let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
    assert_eq!(r["texts"], json!(["AB"]), "{r}");
    let un = r["unmatched"].as_array().unwrap();
    assert!(un.contains(&json!(dot)) && un.len() == 2, "the dot and the bar stay art: {r}");
    // Selected on its own, the hyphen is what was asked for.
    s.execute("select.set", &json!({"ids": [bar]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["-"]), "{r}");
}

/// How long Retype takes with a large CJK face to match against (run with `--ignored
/// --nocapture`; skips when no such face is installed). Not a pass/fail budget: it prints.
#[test]
#[ignore = "timing: needs an installed CJK font"]
fn timing_with_a_large_cjk_face() {
    let db = vectorcraft_text::FontDb::global();
    let Some(family) = ["Microsoft YaHei", "Yu Gothic", "MS Gothic", "Noto Sans CJK JP", "Hiragino Sans"].into_iter().find(|f| db.has_family(f))
    else {
        eprintln!("skipped: no large CJK font installed");
        return;
    };
    let face = db.resolve(family, "Regular").map(|(f, _)| f).unwrap();
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 20, "y": 80, "text": "漢字のテスト ABC", "size": 24, "font": family, "style": face.style}));
    for run in ["cold", "warm"] {
        s.execute("select.set", &json!({"ids": [g]})).unwrap();
        let t0 = std::time::Instant::now();
        let r = s.execute("type.retype", &json!({"fonts": [family]})).unwrap();
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        eprintln!("{run}: Retype with {family} ({} encoded glyphs) loaded: {ms:.0} ms → {}", face.mapped_chars().len(), r["texts"]);
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

#[test]
fn a_compound_with_a_locked_or_hidden_part_stays_whole() {
    let mut s = session();
    // "B" outlines as a compound path of three contours.
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "AB", "size": 40}));
    let b = children_of(&s, g)[1];
    let part = children_of(&s, b)[1];
    s.edit("test", |d, _| {
        d.node_mut(NodeId(part)).unwrap().locked = true;
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["A"]), "{r}");
    let d = &s.doc().unwrap().doc;
    assert!(d.node(NodeId(part)).unwrap().locked, "B's locked part, and B, stay as they are");
}

#[test]
fn a_group_with_an_attributes_note_keeps_its_type_inside() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "AB", "size": 40}));
    s.execute("attributes.set", &json!({"ids": [g], "note": "logo, keep"})).unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    let id = r["ids"][0].as_u64().unwrap();
    assert_eq!(children_of(&s, g), vec![id], "the group and its note stay, holding the type");
}

#[test]
fn nothing_retypable_reads_no_font() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "A", "size": 40}));
    let a = children_of(&s, g)[0];
    s.edit("test", |d, _| {
        let art = vectorcraft_doc::Node::path(d.alloc_id(), craft_geom::PathData::default(), Default::default());
        d.node_mut(NodeId(a)).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let e = s.execute("type.retype", &json!({})).unwrap_err().to_string();
    assert!(e.contains("(1 checked)"), "the masked shape is reported, and no font was indexed: {e}");
}

#[test]
fn tracked_one_contour_letters_still_become_type() {
    for text in ["LIT", "HELLO", "LIST"] {
        let mut s = session();
        let id = s.execute("text.create", &json!({"x": 40, "y": 100, "text": text, "size": 30})).unwrap()["id"].as_u64().unwrap();
        let n = text.len() as u64;
        s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": n, "tracking": 50})).unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [g]})).unwrap();
        let r = s.execute("type.retype", &json!({})).unwrap();
        assert_eq!(r["texts"], json!([text]), "evenly tracked, the line is one object: {r}");
        assert_eq!(r["fonts"][0]["tracking"], json!(50.0), "{r}");
        assert_eq!(r["unmatched"], json!([]), "{r}");
        assert_eq!(text_of(&s, r["ids"][0].as_u64().unwrap()).first_style().tracking, 50.0);
    }
}

/// How long Retype takes on a few hundred CJK outlines at once (run with `--ignored --nocapture`;
/// skips when no large CJK font is installed). Not a pass/fail budget: it prints.
#[test]
#[ignore = "timing: needs an installed CJK font"]
fn timing_with_hundreds_of_cjk_outlines() {
    let db = vectorcraft_text::FontDb::global();
    let Some(family) = ["Microsoft YaHei", "Yu Gothic", "MS Gothic", "Noto Sans CJK JP", "Hiragino Sans"].into_iter().find(|f| db.has_family(f))
    else {
        eprintln!("skipped: no large CJK font installed");
        return;
    };
    let face = db.resolve(family, "Regular").map(|(f, _)| f).unwrap();
    // 300 common ideographs, ten lines of thirty.
    let chars: Vec<char> = (0x4E00u32..).filter_map(char::from_u32).filter(|c| face.covers(*c)).take(300).collect();
    let mut s = session();
    let mut groups = vec![];
    for (i, line) in chars.chunks(30).enumerate() {
        let text: String = line.iter().collect();
        groups.push(outlined(&mut s, json!({"x": 20, "y": 40 + 30 * i, "text": text, "size": 20, "font": family, "style": face.style})));
    }
    for run in ["cold", "warm"] {
        s.execute("select.set", &json!({"ids": groups})).unwrap();
        let t0 = std::time::Instant::now();
        let r = s.execute("type.retype", &json!({"fonts": [family]})).unwrap();
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let typed: usize = r["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().chars().count()).sum();
        eprintln!(
            "{run}: Retype of {} {family} outlines: {ms:.0} ms → {typed} characters typed, {} unmatched",
            chars.len(),
            r["unmatched"].as_array().unwrap().len()
        );
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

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

/// Every path in the document flattened into lines `tol` from its curves, each contour started at
/// its second point and run backwards: outlines simplified and built nothing like the font's.
fn simplify_every_path(s: &mut Session, tol: f64) {
    let mut ids = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. }) {
            ids.push(n.id);
        }
    });
    simplify_paths(s, &ids, tol);
}

/// [`simplify_every_path`] for the paths `ids` only.
fn simplify_paths(s: &mut Session, ids: &[NodeId], tol: f64) {
    s.edit("test", |d, _| {
        for id in ids {
            let data = d.node_mut(*id).unwrap().path_data_mut().unwrap();
            let mut contours: Vec<Vec<kurbo::Point>> = vec![];
            kurbo::flatten(data.to_bezpath().iter(), tol, |el| match el {
                kurbo::PathEl::MoveTo(q) => contours.push(vec![q]),
                kurbo::PathEl::LineTo(q) => contours.last_mut().unwrap().push(q),
                _ => {}
            });
            let mut out = kurbo::BezPath::new();
            for mut c in contours {
                if c.len() > 1 && c.first() == c.last() {
                    c.pop();
                }
                c.rotate_left(1);
                c.reverse();
                out.move_to(c[0]);
                for q in &c[1..] {
                    out.line_to(*q);
                }
                out.close_path();
            }
            *data = craft_geom::PathData::from_bezpath(&out);
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn simplified_outlines_retype_only_with_a_tolerance_and_report_their_score() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "Rag", "size": 40, "font": "Source Sans 3", "style": "Regular"}));
    simplify_every_path(&mut s, 0.05);
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    // The installed fonts left out: what this machine has installed does not change the result.
    let e = s.execute("type.retype", &json!({"installed": false})).unwrap_err().to_string();
    assert!(e.contains("no selected shape matches"), "no exact match: {e}");
    for bad in [json!(-0.01), json!(0.06), json!("0.02"), json!(true), json!(null)] {
        let e = s.execute("type.retype", &json!({"tolerance": bad})).unwrap_err().to_string();
        assert!(e.contains("tolerance must be a number from 0 to 0.05"), "{e}");
    }
    assert!(s.doc().unwrap().doc == before, "nothing changes");
    let r = s.execute("type.retype", &json!({"tolerance": 0.02})).unwrap();
    assert_eq!(r["texts"], json!(["Rag"]), "{r}");
    assert_eq!(r["unmatched"], json!([]));
    assert_eq!((r["fonts"][0]["family"].as_str(), r["fonts"][0]["style"].as_str()), (Some("Source Sans 3"), Some("Regular")));
    let score = r["fonts"][0]["score"].as_f64().unwrap();
    assert!(score > 0.5 && score < 1.0, "a near match scores below an exact one: {score}");
    let t = text_of(&s, r["ids"][0].as_u64().unwrap());
    assert!(near(t.first_style().size, 40.0, 0.4), "size {}", t.first_style().size);
    let o = t.xf.translation();
    assert!(near(o.x, 40.0, 0.4) && near(o.y, 100.0, 0.4), "baseline start {o:?}");
}

#[test]
fn exact_matches_score_one() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "Rag", "size": 40}));
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({"tolerance": 0.02})).unwrap();
    assert_eq!(r["texts"], json!(["Rag"]), "{r}");
    assert_eq!(r["fonts"][0]["score"], json!(1.0));
}

#[test]
fn exact_matches_with_a_small_leftover_still_score_one() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "Rag", "size": 40}));
    // Each glyph stretched 0.1% across its own centre: still within the exact matcher's reach, with
    // a leftover distance above 0.
    let mut ids = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. }) {
            ids.push(n.id);
        }
    });
    s.edit("test", |d, _| {
        for id in &ids {
            let data = d.node_mut(*id).unwrap().path_data_mut().unwrap();
            let p = data.to_bezpath();
            let c = kurbo::Shape::bounding_box(&p).center();
            let xf = kurbo::Affine::translate(c.to_vec2()) * kurbo::Affine::scale_non_uniform(1.001, 1.0) * kurbo::Affine::translate(-c.to_vec2());
            *data = craft_geom::PathData::from_bezpath(&(xf * p));
        }
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    // Each glyph's size now differs a little, so each is its own line.
    let texts: Vec<&str> = r["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
    assert_eq!(texts.concat(), "Rag", "{r}");
    for f in r["fonts"].as_array().unwrap() {
        assert_eq!(f["score"], json!(1.0), "{r}");
    }
}

#[test]
fn two_overlapping_lone_glyphs_beside_art_stay_outlines() {
    // Two M outlines start 0.3 em apart, closer than the first one's advance: a tight-tracking
    // line of two, which the layout check splits again. Each is still a lone one-contour glyph.
    let mut s = session();
    let a = outlined(&mut s, json!({"x": 40, "y": 100, "text": "M", "size": 30}));
    let b = outlined(&mut s, json!({"x": 49, "y": 100, "text": "M", "size": 30}));
    let dot = s.execute("shape.ellipse", &json!({"x": 300, "y": 60, "width": 8, "height": 8})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b, dot]})).unwrap();
    // Nothing is left to retype: both stay outlines, as the lone bar beside art does. The installed
    // fonts are left out, so what this machine has installed does not change the result.
    let e = s.execute("type.retype", &json!({"installed": false})).unwrap_err();
    assert!(format!("{e:?}").contains("no selected shape matches"), "{e:?}");
}

/// Where type `t` draws each glyph that has ink, in document space.
fn glyph_places(t: &TextObject) -> Vec<kurbo::Point> {
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    lay.glyphs.iter().filter(|g| !g.outline.elements().is_empty()).map(|g| t.xf * (g.xf * kurbo::Point::ORIGIN)).collect()
}

/// Type made with `p` (and `setup` run on its id), outlined and retyped: the original type, and
/// Retype's result.
fn retyped(s: &mut Session, p: serde_json::Value, setup: &[serde_json::Value]) -> (TextObject, serde_json::Value) {
    let id = s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap();
    for q in setup {
        let mut q = q.clone();
        q["id"] = json!(id);
        s.execute("text.setRangeStyle", &q).unwrap();
    }
    let before = text_of(s, id);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    (before, s.execute("type.retype", &json!({})).unwrap())
}

fn assert_same_places(a: &TextObject, b: &TextObject) {
    let (pa, pb) = (glyph_places(a), glyph_places(b));
    assert_eq!(pa.len(), pb.len());
    for (x, y) in pa.iter().zip(&pb) {
        assert!(x.distance(*y) < 0.05, "{x:?} vs {y:?}");
    }
}

#[test]
fn exact_glyphs_of_another_size_are_another_line_even_with_a_tolerance() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "Tia", "size": 40}));
    // The a (two contours, so not a lone one-contour glyph) made 4% larger about where it starts
    // on the baseline: still exactly the glyph.
    let a = *children_of(&s, g).last().unwrap();
    // The a's paths (a compound path's, or its own).
    let paths: Vec<u64> = match s.doc().unwrap().doc.node(NodeId(a)).unwrap().children() {
        Some(c) => c.iter().map(|c| c.id.0).collect(),
        None => vec![a],
    };
    s.edit("test", |d, _| {
        let x0 = paths
            .iter()
            .map(|id| kurbo::Shape::bounding_box(&d.node_mut(NodeId(*id)).unwrap().path_data_mut().unwrap().to_bezpath()).x0)
            .fold(f64::INFINITY, f64::min);
        let at = kurbo::Vec2::new(x0, 100.0);
        let xf = kurbo::Affine::translate(at) * kurbo::Affine::scale(1.04) * kurbo::Affine::translate(-at);
        for id in &paths {
            let data = d.node_mut(NodeId(*id)).unwrap().path_data_mut().unwrap();
            *data = craft_geom::PathData::from_bezpath(&(xf * data.to_bezpath()));
        }
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({"tolerance": 0.05})).unwrap();
    assert_eq!(r["texts"], json!(["Ti", "a"]), "{r}");
    let sizes: Vec<f64> = r["fonts"].as_array().unwrap().iter().map(|f| f["size"].as_f64().unwrap()).collect();
    assert!(near(sizes[0], 40.0, 0.01) && near(sizes[1], 41.6, 0.01), "{sizes:?}");
    let fonts = r["fonts"].as_array().unwrap();
    assert_eq!(fonts.len(), 2, "{r}");
    assert!(fonts.iter().all(|f| f["score"] == json!(1.0)), "{r}");
}

#[test]
fn turned_near_matched_round_glyphs_keep_the_line_turn() {
    // Round glyphs (o, O, the period) and glyphs that look alike half round (N, x, z) fit
    // simplified outlines at more than one turn: each takes the turn of its line.
    for (text, rotation) in [("no.", 90), ("no.", 180), ("zoo", 135), ("NOON", 180), ("xoxo", 200), ("on", 120)] {
        let mut s = session();
        let g = outlined(&mut s, json!({"x": 300, "y": 200, "text": text, "size": 40, "rotation": rotation}));
        simplify_every_path(&mut s, 0.05);
        s.execute("select.set", &json!({"ids": [g]})).unwrap();
        let r = s.execute("type.retype", &json!({"tolerance": 0.02})).unwrap();
        assert_eq!(r["texts"], json!([text]), "turned {rotation}: {r}");
        assert_eq!(r["unmatched"], json!([]), "{r}");
    }
}

#[test]
fn several_lines_become_one_area_type_object() {
    let mut s = session();
    let text = "First line\nSecond one\nThird";
    let (before, r) = retyped(&mut s, json!({"x": 40, "y": 100, "text": text, "size": 24}), &[]);
    assert_eq!(r["texts"], json!([text]), "{r}");
    assert_eq!(r["fonts"][0]["area"], json!(true), "{r}");
    assert_eq!(r["fonts"][0]["leading"], json!(null), "Auto leading gives the lines' spacing: {r}");
    let t = text_of(&s, r["ids"][0].as_u64().unwrap());
    assert!(matches!(t.kind, vectorcraft_doc::TextKind::Area { .. }));
    assert_eq!(t.plain_text(), text);
    assert_same_places(&before, &t);
}

#[test]
fn lines_a_quarter_of_the_size_apart_join_and_closer_ones_do_not() {
    // At 20 pt, 5 pt is the least leading that joins lines.
    // 4.9999999 pt is 5 pt to the rounding of the outlines' positions.
    for (leading, objects) in [(5.0, 1), (4.9999999, 1), (4.9, 2)] {
        let mut s = session();
        let text = "One\nTwo";
        let (_, r) = retyped(&mut s, json!({"x": 40, "y": 100, "text": text, "size": 20}), &[json!({"leading": leading})]);
        assert_eq!(r["texts"].as_array().unwrap().len(), objects, "{leading}: {r}");
    }
}

#[test]
fn a_two_glyph_line_takes_the_tracking_of_the_lines_around_it() {
    let mut s = session();
    let text = "MMM\nMM\nMMM";
    let (before, r) = retyped(&mut s, json!({"x": 40, "y": 100, "text": text, "size": 24}), &[json!({"tracking": 50})]);
    assert_eq!(r["texts"], json!([text]), "{r}");
    assert_eq!(r["fonts"][0]["tracking"], json!(50.0), "{r}");
    assert_same_places(&before, &text_of(&s, r["ids"][0].as_u64().unwrap()));
}

#[test]
fn lines_keep_their_leading_and_alignment() {
    for justify in ["left", "center", "right"] {
        let mut s = session();
        let text = "Wide first line\nmid\nlast one";
        let (before, r) = retyped(&mut s, json!({"x": 300, "y": 100, "text": text, "size": 20, "justify": justify}), &[json!({"leading": 31})]);
        assert_eq!(r["texts"], json!([text]), "{justify}: {r}");
        assert!(near(r["fonts"][0]["leading"].as_f64().unwrap(), 31.0, 1e-3), "{justify}: {r}");
        assert_eq!(r["fonts"][0]["area"], json!(true), "{justify}: {r}");
        let t = text_of(&s, r["ids"][0].as_u64().unwrap());
        assert!(matches!(t.kind, vectorcraft_doc::TextKind::Area { .. }), "{justify}");
        assert_eq!(t.para.justify, before.para.justify, "{justify}");
        assert_same_places(&before, &t);
    }
}

#[test]
fn a_long_block_near_auto_leading_keeps_its_own_leading() {
    // 24.001 pt is Auto's 24 pt within a ten-thousandth of the size per line, but 250 lines
    // move the last one a quarter of a point.
    let mut s = session();
    let text = vec!["ab"; 250].join("\n");
    let (before, r) = retyped(&mut s, json!({"x": 40, "y": 40, "text": text, "size": 20}), &[json!({"leading": 24.001})]);
    assert_eq!(r["texts"], json!([text]), "{}", r["fonts"].as_array().map_or(0, |f| f.len()));
    assert!(near(r["fonts"][0]["leading"].as_f64().unwrap(), 24.001, 1e-4), "{}", r["fonts"][0]);
    assert_same_places(&before, &text_of(&s, r["ids"][0].as_u64().unwrap()));
}

#[test]
fn a_long_block_at_auto_leading_of_a_fractional_size_keeps_auto() {
    // Auto leading of 20.002 pt is 24.0024 pt, finer than the thousandth of a point the leading
    // between two lines is read to.
    let mut s = session();
    // Six hundred lines: read to a thousandth, each gap would be 0.0004 pt short, and the last
    // line 0.24 pt off.
    let text = vec!["ab"; 600].join("\n");
    let (before, r) = retyped(&mut s, json!({"x": 40, "y": 40, "text": text, "size": 20.002}), &[]);
    assert_eq!(r["texts"], json!([text]), "{}", r["fonts"].as_array().map_or(0, |f| f.len()));
    assert_eq!(r["fonts"][0]["leading"], json!(null), "{}", r["fonts"][0]);
    assert_same_places(&before, &text_of(&s, r["ids"][0].as_u64().unwrap()));
}

#[test]
fn a_long_block_at_a_leading_finer_than_a_thousandth_keeps_it() {
    // 23.9996 pt read to a thousandth is 24 pt, Auto for 20 pt type: over 600 lines the last one
    // would be 0.24 pt off.
    let mut s = session();
    let text = vec!["ab"; 600].join("\n");
    let (before, r) = retyped(&mut s, json!({"x": 40, "y": 40, "text": text, "size": 20}), &[json!({"leading": 23.9996})]);
    assert_eq!(r["texts"], json!([text]), "{}", r["fonts"].as_array().map_or(0, |f| f.len()));
    assert!(near(r["fonts"][0]["leading"].as_f64().unwrap(), 23.9996, 1e-6), "{}", r["fonts"][0]);
    assert_same_places(&before, &text_of(&s, r["ids"][0].as_u64().unwrap()));
}

#[test]
fn a_block_whose_first_gap_is_a_little_off_stays_one_object() {
    // The second line moved up 0.004 pt: its gap read alone, carried over 100 lines, would put
    // the last one 0.4 pt off.
    let mut s = session();
    let text = ["ab"; 100].join("\n");
    let id = s.execute("text.create", &json!({"x": 40, "y": 40, "text": text, "size": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "leading": 24.004})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let kids = children_of(&s, g);
    s.execute("select.set", &json!({"ids": kids[2..4]})).unwrap();
    s.execute("object.move", &json!({"dx": 0, "dy": -0.004})).unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!([text]), "{}", r["fonts"].as_array().map_or(0, |f| f.len()));
    assert!(near(r["fonts"][0]["leading"].as_f64().unwrap(), 24.004, 1e-3), "{}", r["fonts"][0]);
}

#[test]
fn lines_whose_frame_would_pass_the_coordinate_limit_stay_point_type() {
    let mut s = session();
    let text = "Wide line\nWide";
    let id = s.execute("text.create", &json!({"x": 3_999_000, "y": 100, "text": text, "size": 20})).unwrap()["id"].as_u64().unwrap();
    let right = s.doc().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap().x1;
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    // The ink ends 2 pt short of the limit; Convert To Area Type's slack would reach past it.
    s.execute("object.move", &json!({"dx": vectorcraft_doc::MAX_COORD - 2.0 - right, "dy": 0})).unwrap();
    let before = text_of(&s, id);
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!([text]), "{r}");
    assert_eq!(r["fonts"][0]["area"], json!(false), "{r}");
    assert_same_places(&before, &text_of(&s, r["ids"][0].as_u64().unwrap()));
}

#[test]
fn a_line_type_cannot_join_ends_the_block_there() {
    // The fourth line keeps a fraction of a unit of tracking that the others do not: joined, it
    // moves, so the lines before it stay one object and the lines after it join again.
    let mut s = session();
    let line = "M".repeat(40);
    let text = [line.as_str(); 6].join("\n");
    let start = 3 * 41;
    let (before, r) =
        retyped(&mut s, json!({"x": 20, "y": 40, "text": text, "size": 20}), &[json!({"start": start, "end": start + 40, "tracking": 0.6})]);
    let texts: Vec<String> = r["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().to_owned()).collect();
    assert_eq!(texts.len(), 3, "{texts:?} {}", r["fonts"]);
    assert_eq!(texts.join("\n"), text);
    let places: Vec<kurbo::Point> = r["ids"].as_array().unwrap().iter().flat_map(|id| glyph_places(&text_of(&s, id.as_u64().unwrap()))).collect();
    let want = glyph_places(&before);
    assert_eq!(places.len(), want.len());
    for (x, y) in places.iter().zip(&want) {
        assert!(x.distance(*y) < 0.05, "{x:?} vs {y:?}");
    }
}

/// The glyphs of the outline groups `others` moved to the end of group `g`, in order, and the
/// emptied groups removed.
fn into_one_group(s: &mut Session, g: u64, others: &[u64]) {
    s.edit("test", |d, _| {
        for o in others {
            let kids: Vec<_> = d.node(NodeId(*o)).unwrap().children().unwrap().to_vec();
            d.remove(NodeId(*o))?;
            for k in kids {
                let at = d.node(NodeId(g)).unwrap().children().unwrap().len();
                d.insert(Some(NodeId(g)), at, (*k).clone())?;
            }
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn lines_that_do_not_stack_as_a_paragraph_stay_apart() {
    let mut s = session();
    // Far apart, then lined up at nothing.
    let a = outlined(&mut s, json!({"x": 40, "y": 100, "text": "Top", "size": 20}));
    let b = outlined(&mut s, json!({"x": 40, "y": 300, "text": "Far", "size": 20}));
    let c = outlined(&mut s, json!({"x": 75, "y": 324, "text": "Askew", "size": 20}));
    into_one_group(&mut s, a, &[b, c]);
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["Top", "Far", "Askew"]), "{r}");
    let fonts = r["fonts"].as_array().unwrap();
    assert!(!fonts.is_empty(), "{r}");
    assert!(fonts.iter().all(|f| f["area"] == json!(false)), "{r}");
}

#[test]
fn a_shape_between_lines_keeps_them_apart() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "AB\nCD", "size": 30}));
    let rect = s.execute("shape.rectangle", &json!({"x": 30, "y": 60, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap();
    s.edit("test", |d, _| {
        let n = d.node(NodeId(rect)).unwrap().clone();
        d.remove(NodeId(rect))?;
        d.insert(Some(NodeId(g)), 2, n)?;
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["AB", "CD"]), "the rectangle is painted between the lines: {r}");
}

#[test]
fn tracked_lines_keep_their_tracking_and_spaces() {
    let mut s = session();
    let text = "SPACED OUT\nTITLE";
    let (before, r) = retyped(&mut s, json!({"x": 40, "y": 100, "text": text, "size": 24}), &[json!({"tracking": 400})]);
    assert_eq!(r["texts"], json!([text]), "{r}");
    assert_eq!(r["fonts"][0]["tracking"], json!(400.0), "{r}");
    assert_same_places(&before, &text_of(&s, r["ids"][0].as_u64().unwrap()));
}

#[test]
fn a_short_line_takes_the_tracking_of_its_block() {
    // One glyph has no gap to measure tracking by: it joins the tracked lines.
    for text in ["TITLE\nB", "B\nTITLE", "TITLE\nB\nTITLE"] {
        let mut s = session();
        let (before, r) = retyped(&mut s, json!({"x": 40, "y": 100, "text": text, "size": 24}), &[json!({"tracking": 400})]);
        assert_eq!(r["texts"], json!([text]), "{r}");
        assert_eq!(r["fonts"][0]["tracking"], json!(400.0), "{r}");
        assert_same_places(&before, &text_of(&s, r["ids"][0].as_u64().unwrap()));
    }
}

#[test]
fn unevenly_tracked_type_still_becomes_type() {
    let mut s = session();
    // Less than half a space more after e: no gap can be read as a word space.
    let text = "abcdefgh";
    let (before, r) = retyped(
        &mut s,
        json!({"x": 40, "y": 100, "text": text, "size": 30}),
        &[json!({"start": 0, "end": 4, "tracking": 50}), json!({"start": 4, "end": 8, "tracking": 120})],
    );
    let texts: Vec<String> = r["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().to_owned()).collect();
    assert_eq!(texts.concat(), text, "{r}");
    assert!(texts.len() > 1, "{r}");
    assert_eq!(r["unmatched"], json!([]), "{r}");
    // Each object's glyphs are where the outlines were.
    let places: Vec<kurbo::Point> = r["ids"].as_array().unwrap().iter().flat_map(|id| glyph_places(&text_of(&s, id.as_u64().unwrap()))).collect();
    let want = glyph_places(&before);
    assert_eq!(places.len(), want.len());
    for (x, y) in places.iter().zip(&want) {
        assert!(x.distance(*y) < 0.05, "{x:?} vs {y:?}");
    }
    // The second half keeps its own tracking.
    assert_eq!(r["fonts"].as_array().unwrap().last().unwrap()["tracking"], json!(120.0), "{r}");
}

#[test]
fn a_tracked_line_keeps_its_tracking_and_spaces() {
    let mut s = session();
    let text = "SPACED OUT";
    let (before, r) = retyped(&mut s, json!({"x": 40, "y": 100, "text": text, "size": 24}), &[json!({"tracking": 400})]);
    assert_eq!(r["texts"], json!([text]), "{r}");
    assert_eq!(r["fonts"][0]["tracking"], json!(400.0), "{r}");
    assert_same_places(&before, &text_of(&s, r["ids"][0].as_u64().unwrap()));
}

#[test]
fn a_long_line_tracked_two_spaces_wide_keeps_its_tracking() {
    // Read as it is, the line holds two spaces in each gap, which the tracking measure lays out too.
    let mut s = session();
    let text = "M".repeat(400);
    let (_, r) = retyped(&mut s, json!({"x": 10, "y": 100, "text": text, "size": 10}), &[json!({"tracking": 400})]);
    assert_eq!(r["texts"], json!([text]), "{}", r["fonts"]);
    assert_eq!(r["fonts"][0]["tracking"], json!(400.0), "{}", r["fonts"]);
}

#[test]
fn a_long_tightly_tracked_line_keeps_its_word_spaces() {
    // Read as it is, the line holds no spaces; the tracked reading holds eight in each word gap.
    let mut s = session();
    let text = vec!["MMM"; 100].join("        ");
    let (_, r) = retyped(&mut s, json!({"x": 10, "y": 100, "text": text, "size": 10}), &[json!({"tracking": -180})]);
    assert_eq!(r["texts"], json!([text]), "{}", r["fonts"]);
    assert_eq!(r["fonts"][0]["tracking"], json!(-180.0), "{}", r["fonts"]);
}

#[test]
fn spaced_letters_keep_their_spaces_when_type_draws_them() {
    // Most gaps are word spaces: untracked type with the spaces draws every glyph in place.
    // Every gap one word space: tracking a space wide would draw them too, without the spaces.
    // L T J: without its spaces the pairs kern, which a measure of the gaps would read as more space.
    for text in ["a a a aa", "1 2 3", "a b c d", "x = y + 1", "L T J"] {
        let mut s = session();
        let (before, r) = retyped(&mut s, json!({"x": 40, "y": 100, "text": text, "size": 30}), &[]);
        assert_eq!(r["texts"], json!([text]), "{r}");
        assert_eq!(r["fonts"][0]["tracking"], json!(0.0), "{r}");
        assert_same_places(&before, &text_of(&s, r["ids"][0].as_u64().unwrap()));
    }
}

#[test]
fn a_near_glyph_moved_by_more_than_the_tolerance_ends_the_line() {
    // The m (one path) of simplified outlines moved along the baseline by `shift` of the font
    // size (40), retyped with a tolerance of 0.03: it may sit 1% + 3% of the size from where the
    // type draws it.
    let run = |shift: f64| {
        let mut s = session();
        let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "Tim", "size": 40}));
        simplify_every_path(&mut s, 0.05);
        let m = *children_of(&s, g).last().unwrap();
        s.edit("test", |d, _| {
            let data = d.node_mut(NodeId(m)).unwrap().path_data_mut().unwrap();
            *data = craft_geom::PathData::from_bezpath(&(kurbo::Affine::translate((40.0 * shift, 0.0)) * data.to_bezpath()));
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [g]})).unwrap();
        let r = s.execute("type.retype", &json!({"tolerance": 0.03})).unwrap();
        let texts: Vec<String> = r["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().to_owned()).collect();
        assert_eq!(texts.concat(), "Tim", "{r}");
        texts.len()
    };
    assert_eq!(run(0.02), 1, "within the tolerance: one line");
    assert!(run(0.06) > 1, "past it: the line splits where the m was moved");
}

/// The bounding box of shape `id` (a path, or a compound path's paths), in document space.
fn shape_box(s: &Session, id: u64) -> kurbo::Rect {
    let d = &s.doc().unwrap().doc;
    let n = d.node(NodeId(id)).unwrap();
    let paths: Vec<&vectorcraft_doc::Node> = match n.children() {
        Some(c) => c.iter().map(|c| &**c).collect(),
        None => vec![n],
    };
    paths
        .iter()
        .filter_map(|p| match &p.kind {
            NodeKind::Path { path, .. } => Some(kurbo::Shape::bounding_box(&path.to_bezpath())),
            _ => None,
        })
        .reduce(|a, b| a.union(b))
        .unwrap()
}

/// The bounding box of each glyph with ink that type `t` draws, in document space.
fn drawn_boxes(t: &TextObject) -> Vec<kurbo::Rect> {
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    lay.glyphs.iter().filter(|g| !g.outline.elements().is_empty()).map(|g| kurbo::Shape::bounding_box(&(t.xf * g.outline.clone()))).collect()
}

#[test]
fn a_near_glyph_whose_size_and_turn_differ_past_the_tolerance_ends_the_line() {
    // The m of simplified outlines made 4% larger, and turned 0.04 radians as well, about where it
    // starts on the baseline, retyped with a tolerance of 0.05. Each change alone is within the
    // size and turn a near-matched line allows, but drawn at the line's size and turn the m would
    // lie further than 0.05 of its spread from its outline: it becomes type of its own. Larger
    // alone, it is still within the tolerance and stays on the line.
    for (scale, turn, lines) in [(1.04, 0.0, 1), (1.04, 0.04, 2)] {
        let mut s = session();
        let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "Tim", "size": 40}));
        simplify_every_path(&mut s, 0.05);
        let kids = children_of(&s, g);
        let m = *kids.last().unwrap();
        let x0 = shape_box(&s, m).x0;
        s.edit("test", |d, _| {
            let at = kurbo::Vec2::new(x0, 100.0);
            let xf = kurbo::Affine::translate(at) * kurbo::Affine::rotate(turn) * kurbo::Affine::scale(scale) * kurbo::Affine::translate(-at);
            let data = d.node_mut(NodeId(m)).unwrap().path_data_mut().unwrap();
            *data = craft_geom::PathData::from_bezpath(&(xf * data.to_bezpath()));
            Ok(())
        })
        .unwrap();
        let before: Vec<kurbo::Rect> = kids.iter().map(|k| shape_box(&s, *k)).collect();
        s.execute("select.set", &json!({"ids": [g]})).unwrap();
        let r = s.execute("type.retype", &json!({"tolerance": 0.05})).unwrap();
        let texts: Vec<&str> = r["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
        assert_eq!(texts.concat(), "Tim", "{r}");
        assert_eq!(texts.len(), lines, "scale {scale}, turn {turn}: {r}");
        if lines == 1 {
            continue;
        }
        let drawn: Vec<kurbo::Rect> = r["ids"].as_array().unwrap().iter().flat_map(|id| drawn_boxes(&text_of(&s, id.as_u64().unwrap()))).collect();
        assert_eq!(drawn.len(), before.len(), "{r}");
        for b in &before {
            // The glyph drawn nearest where the outline was.
            let d = drawn.iter().min_by(|p, q| p.center().distance(b.center()).total_cmp(&q.center().distance(b.center()))).unwrap();
            let size = b.width().hypot(b.height());
            assert!(
                (d.width() - b.width()).abs() < size * 0.01 && (d.height() - b.height()).abs() < size * 0.01,
                "scale {scale}, turn {turn}: the outline's box {b:?}, the type's {d:?}: {r}"
            );
        }
    }
}

#[test]
fn an_exact_glyph_moved_splits_the_line_whatever_the_tolerance() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "Tim", "size": 40}));
    let m = *children_of(&s, g).last().unwrap();
    s.edit("test", |d, _| {
        let data = d.node_mut(NodeId(m)).unwrap().path_data_mut().unwrap();
        *data = craft_geom::PathData::from_bezpath(&(kurbo::Affine::translate((40.0 * 0.03, 0.0)) * data.to_bezpath()));
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({"tolerance": 0.05})).unwrap();
    assert_eq!(r["texts"], json!(["Ti", "m"]), "exact glyphs keep the exact limits: {r}");
}

#[test]
fn an_exact_glyph_after_a_near_one_keeps_the_exact_limits() {
    // T exact, o simplified (a near match), m exact moved by 3% of the size along the baseline.
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "Tom", "size": 40}));
    let kids = children_of(&s, g);
    let o: Vec<NodeId> = match s.doc().unwrap().doc.node(NodeId(kids[1])).unwrap().children() {
        Some(c) => c.iter().map(|c| c.id).collect(),
        None => vec![NodeId(kids[1])],
    };
    simplify_paths(&mut s, &o, 0.05);
    let m = kids[2];
    s.edit("test", |d, _| {
        let data = d.node_mut(NodeId(m)).unwrap().path_data_mut().unwrap();
        *data = craft_geom::PathData::from_bezpath(&(kurbo::Affine::translate((40.0 * 0.03, 0.0)) * data.to_bezpath()));
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({"tolerance": 0.05})).unwrap();
    assert_eq!(r["texts"], json!(["To", "m"]), "the near o does not loosen the m's limits: {r}");
}

/// The outlines of `text` made into one compound path: the compound's id.
fn one_compound(s: &mut Session, text: &str) -> u64 {
    let g = outlined(s, json!({"x": 40, "y": 100, "text": text, "size": 40}));
    let glyphs = children_of(s, g);
    s.execute("select.set", &json!({"ids": glyphs})).unwrap();
    s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap()
}

#[test]
fn a_word_outlined_as_one_compound_path_splits_into_its_glyphs() {
    let mut s = session();
    let c = one_compound(&mut s, "Tim");
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["Tim"]), "the i's stem and dot are one glyph: {r}");
    assert_eq!(r["unmatched"], json!([]));
    assert!(s.doc().unwrap().doc.node(NodeId(c)).is_none(), "the compound becomes the type");
}

#[test]
fn a_lone_period_in_a_compound_selected_alone_stays_an_outline() {
    let mut s = session();
    // An A and, far below it, a period, made into one compound path and selected alone: the
    // period, alone on its baseline beside the A, is a dot as much as a period, so it stays an
    // outline, and so does the A in the same compound.
    let t = outlined(&mut s, json!({"x": 40, "y": 100, "text": "A", "size": 40}));
    let dot = outlined(&mut s, json!({"x": 40, "y": 300, "text": ".", "size": 40}));
    let mut ids = children_of(&s, t);
    ids.extend(children_of(&s, dot));
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    // The installed fonts left out: what this machine has installed does not change the result.
    let e = match s.execute("type.retype", &json!({"installed": false})) {
        Ok(r) => panic!("the period became type: {r}"),
        Err(e) => e.to_string(),
    };
    assert!(e.contains("(1 checked)"), "{e}");
    assert!(s.doc().unwrap().doc == before, "nothing changes");
}

#[test]
fn lines_from_one_compound_path_keep_their_order() {
    let mut s = session();
    // Two lines of outlines made into one compound path, farther apart than the lines of one
    // paragraph, so each stays an object of its own.
    let top = outlined(&mut s, json!({"x": 40, "y": 100, "text": "Tim", "size": 40}));
    let low = outlined(&mut s, json!({"x": 40, "y": 300, "text": "Ham", "size": 40}));
    let mut glyphs = children_of(&s, top);
    glyphs.extend(children_of(&s, low));
    s.execute("select.set", &json!({"ids": glyphs})).unwrap();
    let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    let ids: Vec<u64> = r["ids"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    assert_eq!(ids.len(), 2, "{r}");
    let texts: Vec<String> = ids.iter().map(|id| text_of(&s, *id).plain_text()).collect();
    let d = &s.doc().unwrap().doc;
    let at: Vec<usize> = ids.iter().map(|id| d.position(NodeId(*id)).unwrap().1).collect();
    // The lines stack in the order of the compound's contours: the first line behind the second.
    let first = texts.iter().position(|t| t == "Tim").unwrap();
    let second = texts.iter().position(|t| t == "Ham").unwrap();
    assert!(at[first] < at[second], "{texts:?} at {at:?}");
}

#[test]
fn stacked_lines_from_one_compound_path_become_one_object() {
    let mut s = session();
    // Two lines of one paragraph, outlined and made into one compound path: they join as the
    // lines of separate outlines do.
    let text = "Tim\nHam";
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": text, "size": 40}));
    let glyphs = children_of(&s, g);
    s.execute("select.set", &json!({"ids": glyphs})).unwrap();
    let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!([text]), "{r}");
    assert_eq!(r["unmatched"], json!([]), "{r}");
    assert!(s.doc().unwrap().doc.node(NodeId(c)).is_none(), "the compound becomes the type");
}

#[test]
fn a_compound_whose_parts_are_not_all_glyphs_stays_whole() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "Ti", "size": 40}));
    let mut ids = children_of(&s, g);
    // A shape no glyph is, beside the letters, in the same compound.
    ids.push(s.execute("shape.star", &json!({"cx": 140, "cy": 85, "radius1": 12, "radius2": 5, "points": 7})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    // The installed fonts left out: what this machine has installed does not change the result.
    let e = s.execute("type.retype", &json!({"installed": false})).unwrap_err().to_string();
    assert!(e.contains("(1 checked)"), "reported once: {e}");
    assert!(s.doc().unwrap().doc == before, "nothing changes");
}

#[test]
fn glyphs_that_overlap_in_an_even_odd_compound_stay_an_outline() {
    let mut s = session();
    // Two o's moved onto each other and made into one compound path: the even-odd rule leaves
    // the overlap unpainted, and two glyphs set side by side would paint it.
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "oo", "size": 40}));
    let kids = children_of(&s, g);
    s.execute("object.move", &json!({"ids": [kids[1]], "dx": -9, "dy": 0})).unwrap();
    s.execute("select.set", &json!({"ids": kids})).unwrap();
    let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    // The installed fonts left out: what this machine has installed does not change the result.
    let e = match s.execute("type.retype", &json!({"installed": false})) {
        Ok(r) => panic!("the overlapping o's became type: {r}"),
        Err(e) => e.to_string(),
    };
    assert!(e.contains("(1 checked)"), "{e}");
    assert!(s.doc().unwrap().doc == before, "nothing changes");
}

#[test]
fn a_translucent_compound_whose_glyphs_overlap_stays_an_outline() {
    // Two i's, the second moved half onto the first and down off its baseline, made into one
    // compound path filled by the nonzero rule with every contour running one way: the parts paint
    // the shape's area, but on two lines they become two objects, and at 50% opacity their
    // overlap would be painted twice.
    for opacity in [1.0f32, 0.5] {
        let mut s = session();
        let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "ii", "size": 40}));
        let kids = children_of(&s, g);
        let dx = shape_box(&s, kids[0]).x0 - shape_box(&s, kids[1]).x0 + 2.0;
        s.execute("object.move", &json!({"ids": [kids[1]], "dx": dx, "dy": 6})).unwrap();
        s.execute("select.set", &json!({"ids": kids})).unwrap();
        let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
        let paths = children_of(&s, c);
        s.edit("test", |d, _| {
            // Make Compound Path turns the second glyph's contours the other way round.
            for p in &paths {
                let data = d.node_mut(NodeId(*p)).unwrap().path_data_mut().unwrap();
                let b = data.to_bezpath();
                if kurbo::Shape::area(&b) < 0.0 {
                    *data = craft_geom::PathData::from_bezpath(&b.reverse_subpaths());
                }
            }
            let n = d.node_mut(NodeId(c)).unwrap();
            n.opacity = opacity;
            if let NodeKind::Compound { rule, .. } = &mut n.kind {
                *rule = craft_geom::FillRule::NonZero;
            }
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [c]})).unwrap();
        // The installed fonts left out: what this machine has installed does not change the result.
        let r = s.execute("type.retype", &json!({"installed": false}));
        if opacity == 1.0 {
            let r = r.unwrap();
            assert_eq!(r["texts"], json!(["i", "i"]), "opaque, the two lines become type: {r}");
        } else {
            assert!(r.is_err(), "translucent, the compound stays an outline: {r:?}");
        }
    }
}

#[test]
fn overlapping_exact_glyphs_stay_an_outline_when_near_matches_are_allowed() {
    // Exact parts the even-odd rule rejects stay rejected when the near phase finds them again.
    for dx in [-9.0, -11.0, -12.0, -13.0, -14.0] {
        let mut s = session();
        let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "oo", "size": 40}));
        let kids = children_of(&s, g);
        s.execute("object.move", &json!({"ids": [kids[1]], "dx": dx, "dy": 0})).unwrap();
        s.execute("select.set", &json!({"ids": kids})).unwrap();
        let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [c]})).unwrap();
        // The installed fonts left out: what this machine has installed does not change the result.
        for tolerance in [0.0, 0.05] {
            if let Ok(r) = s.execute("type.retype", &json!({"tolerance": tolerance, "installed": false})) {
                panic!("the overlapping o's became type at dx {dx}, tolerance {tolerance}: {r}");
            }
        }
    }
}

#[test]
fn exact_parts_of_a_compound_are_checked_at_tolerance_zero() {
    let mut s = session();
    // A T and an o whose boxes overlap by 4 units, one painted area apart (the o sits under the
    // bar's arm): a strip that the probes of tolerance 0.05 cannot see into but those of an exact
    // match can. Both parts match exactly, so asking for near matches does not change the result.
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "To", "size": 40}));
    let kids = children_of(&s, g);
    let (t, o) = (kids[0], kids[1]);
    let bounds = |s: &Session, id: u64| s.doc().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap();
    let dx = bounds(&s, t).x1 - 4.0 - bounds(&s, o).x0;
    s.execute("object.move", &json!({"ids": [o], "dx": dx, "dy": 0})).unwrap();
    s.execute("select.set", &json!({"ids": kids})).unwrap();
    let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    for params in [json!({}), json!({"tolerance": 0.05})] {
        s.execute("select.set", &json!({"ids": [c]})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let r = s.execute("type.retype", &params).unwrap();
        assert_eq!(r["unmatched"], json!([]), "{params}: {r}");
        assert!(s.doc().unwrap().doc.node(NodeId(c)).is_none(), "{params}: the compound becomes type");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc == before, "{params}: undo restores it");
    }
}

#[test]
fn glyphs_side_by_side_in_an_even_odd_compound_still_become_type() {
    let mut s = session();
    let c = one_compound(&mut s, "oo");
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["oo"]), "{r}");
}

#[test]
fn a_glyph_with_only_some_contours_turned_in_an_even_odd_compound_still_becomes_type() {
    // An even-odd compound paints the same whichever way its contours run, so an o's counter may
    // run the same way as its outer contour: neither the part as it is nor all its contours turned
    // is the glyph. Filled by the nonzero rule, the same contours paint the o's counter, and the
    // compound stays an outline.
    for turned in [1usize, 2] {
        let mut s = session();
        let c = one_compound(&mut s, "do");
        // One path per contour: the d's two, then the o's two.
        let paths = children_of(&s, c);
        assert_eq!(paths.len(), 4, "a d and an o are two contours each");
        let p = paths[paths.len() - turned];
        s.edit("test", |d, _| {
            let data = d.node_mut(NodeId(p)).unwrap().path_data_mut().unwrap();
            *data = craft_geom::PathData::from_bezpath(&data.to_bezpath().reverse_subpaths());
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [c]})).unwrap();
        // The installed fonts left out: what this machine has installed does not change the result.
        assert!(s.execute("type.retype", &json!({"installed": false})).is_err(), "nonzero, contour {turned} turned paints the counter");
        s.execute("path.setFillRule", &json!({"rule": "evenOdd", "ids": [c]})).unwrap();
        let r = s.execute("type.retype", &json!({})).unwrap();
        assert_eq!(r["texts"], json!(["do"]), "contour {turned} turned: {r}");
        assert_eq!(r["unmatched"], json!([]), "{r}");
    }
}

#[test]
fn a_compound_whose_glyph_stays_an_outline_keeps_its_other_glyphs_too() {
    let mut s = session();
    // An A (two contours), and far below it a period: a lone one-contour glyph beside other
    // shapes stays an outline, so the A, in the same compound, must stay too.
    let t = outlined(&mut s, json!({"x": 40, "y": 100, "text": "A", "size": 40}));
    let dot = outlined(&mut s, json!({"x": 40, "y": 300, "text": ".", "size": 40}));
    let paths = |s: &Session, id: u64| match s.doc().unwrap().doc.node(NodeId(id)).unwrap().children() {
        Some(c) => c.iter().map(|c| c.id.0).collect(),
        None => vec![id],
    };
    let mut ids: Vec<u64> = paths(&s, t);
    ids.extend(paths(&s, dot));
    assert_eq!(ids.len(), 2, "one path each");
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    let c = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    let r = s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 40, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [c, r]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    // The installed fonts left out: what this machine has installed does not change the result.
    let e = match s.execute("type.retype", &json!({"installed": false})) {
        Ok(r) => panic!("the A became type without its period: {r}"),
        Err(e) => e.to_string(),
    };
    assert!(e.contains("(2 checked)"), "{e}");
    assert!(s.doc().unwrap().doc == before, "nothing changes");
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

#[test]
fn slight_tracking_without_spaces_is_kept() {
    // Tracking 3 moves the last glyph less than the layout check notices: both readings draw it.
    // A word space both readings keep does not cost the tracking either.
    for text in ["MMM", "M MM"] {
        let mut s = session();
        let (before, r) = retyped(&mut s, json!({"x": 40, "y": 100, "text": text, "size": 30}), &[json!({"tracking": 3})]);
        assert_eq!(r["texts"], json!([text]), "{r}");
        assert_eq!(r["fonts"][0]["tracking"], json!(3.0), "{r}");
        assert_same_places(&before, &text_of(&s, r["ids"][0].as_u64().unwrap()));
    }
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
    let index = super::RetypeIndex::build(db, super::candidate_faces(db, d, &fonts), &wanted);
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
            lines.extend(super::new_line(pc, &cands, 0.0));
        }
    }
    lines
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
fn irregular_gaps_before_a_long_tracked_run_do_not_split_the_run() {
    // The first eight gaps each take another tracking, and the 92 glyphs after them are tracked
    // 300: measuring the rest after each irregular gap must not use up the budget the run needs,
    // so the run is one object with its tracking.
    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 10, "y": 100, "text": "i".repeat(100), "size": 6})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "tracking": 300})).unwrap();
    for (i, t) in [50, 170, 90, 230, 130, 410, 20, 520].into_iter().enumerate() {
        s.execute("text.setRangeStyle", &json!({"id": id, "start": i, "end": i + 1, "tracking": t})).unwrap();
    }
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    let texts: Vec<&str> = r["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
    assert_eq!(texts.concat(), "i".repeat(100), "{r}");
    assert_eq!(r["unmatched"], json!([]));
    assert!(texts.len() <= 9, "at most one object per irregular gap, then the run: {texts:?}");
    let run = text_of(&s, r["ids"].as_array().unwrap().last().unwrap().as_u64().unwrap());
    assert_eq!(run.plain_text().chars().count(), 92, "{texts:?}");
    assert!(run.runs.iter().all(|r| r.style.tracking == 300.0), "{texts:?}");
}

#[test]
fn a_long_run_after_a_split_keeps_the_fraction_of_its_tracking() {
    // Tracking 300.04 reads as 300 over the 32 glyphs measured, but 400 glyphs apart the two
    // differ by more than the tolerance: the run after the irregular gaps keeps 300.04 and stays
    // one object.
    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 10, "y": 100, "text": "i".repeat(400), "size": 6})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "tracking": 300.04})).unwrap();
    for (i, t) in [50, 170, 90, 230, 130, 410, 20, 520].into_iter().enumerate() {
        s.execute("text.setRangeStyle", &json!({"id": id, "start": i, "end": i + 1, "tracking": t})).unwrap();
    }
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    let texts: Vec<&str> = r["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
    assert_eq!(texts.concat(), "i".repeat(400), "{r}");
    assert!(texts.len() <= 9, "at most one object per irregular gap, then the run: {texts:?}");
    let run = text_of(&s, r["ids"].as_array().unwrap().last().unwrap().as_u64().unwrap());
    assert_eq!(run.plain_text().chars().count(), 392, "{texts:?}");
    assert!(run.runs.iter().all(|r| near(r.style.tracking, 300.04, 1e-3)), "{texts:?}");
}

#[test]
fn a_long_spaced_run_after_a_split_keeps_the_fraction_of_its_tracking() {
    // Tracking 300.04 read as 300 moves the last of the 192 glyphs after the irregular gaps by less
    // than the tolerance, counting the glyphs alone, but the word spaces between them take the
    // tracking too: the run keeps 300.04 and stays one object.
    let mut s = session();
    let text = vec!["ii"; 100].join(" ");
    let id = s.execute("text.create", &json!({"x": 10, "y": 100, "text": text, "size": 6})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "tracking": 300.04})).unwrap();
    // The first eight glyphs, at 0, 1, 3, 4, 6, 7, 9 and 10 (a space after each two).
    for (i, t) in [50, 170, 90, 230, 130, 410, 20, 520].into_iter().enumerate() {
        let at = i + i / 2;
        s.execute("text.setRangeStyle", &json!({"id": id, "start": at, "end": at + 1, "tracking": t})).unwrap();
    }
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    let texts: Vec<&str> = r["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
    assert_eq!(texts.concat().replace(' ', ""), "i".repeat(200), "{r}");
    assert!(texts.len() <= 9, "at most one object per irregular gap, then the run: {texts:?}");
    let run = text_of(&s, r["ids"].as_array().unwrap().last().unwrap().as_u64().unwrap());
    assert_eq!(run.plain_text().chars().filter(|c| *c == 'i').count(), 192, "{texts:?}");
    assert!(run.runs.iter().all(|r| near(r.style.tracking, 300.04, 1e-3)), "{texts:?}");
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
fn tightly_tracked_type_keeps_its_tracking() {
    // Tracking tighter than a space: the space moves the next glyph back.
    // M MM: of its two gaps, the word space is the tighter, and the lower median.
    // M M MM: most gaps hold a word space, so the tightest extras alone seed a tracking that
    // splits the last glyph.
    for text in ["MMMM", "MMMM MM", "M MM", "MM M", "M M MM"] {
        let mut s = session();
        let (before, r) = retyped(&mut s, json!({"x": 40, "y": 100, "text": text, "size": 30}), &[json!({"tracking": -300})]);
        assert_eq!(r["texts"], json!([text]), "{r}");
        assert_eq!(r["fonts"][0]["tracking"], json!(-300.0), "{r}");
        assert_same_places(&before, &text_of(&s, r["ids"][0].as_u64().unwrap()));
    }
}

#[test]
fn kerned_pairs_in_tight_tracking_are_not_read_as_spaces() {
    // Tracking -250 gives a space a negative advance; the pair kerning of T and a is no space.
    let mut s = session();
    let text = "MMMTaMMM";
    let (before, r) = retyped(&mut s, json!({"x": 40, "y": 100, "text": text, "size": 30}), &[json!({"tracking": -250})]);
    assert_eq!(r["texts"], json!([text]), "{r}");
    assert_eq!(r["fonts"][0]["tracking"], json!(-250.0), "{r}");
    assert_same_places(&before, &text_of(&s, r["ids"][0].as_u64().unwrap()));
}

#[test]
fn a_word_space_between_kerned_letters_is_read_as_a_space() {
    // T and a kern when they touch; with a space between them they do not.
    let mut s = session();
    let text = "MMMT aMMM";
    let (before, r) = retyped(&mut s, json!({"x": 40, "y": 100, "text": text, "size": 30}), &[json!({"tracking": -250})]);
    assert_eq!(r["texts"], json!([text]), "{r}");
    assert_eq!(r["fonts"][0]["tracking"], json!(-250.0), "{r}");
    assert_same_places(&before, &text_of(&s, r["ids"][0].as_u64().unwrap()));
    // Tracking that cancels the space's advance: the space still stops the pair kerning.
    let mut s = session();
    let text = "MMMT aMMM";
    let (before, r) = retyped(&mut s, json!({"x": 40, "y": 100, "text": text, "size": 30}), &[json!({"tracking": -200})]);
    assert_eq!(r["texts"], json!([text]), "{r}");
    assert_eq!(r["fonts"][0]["tracking"], json!(-200.0), "{r}");
    assert_same_places(&before, &text_of(&s, r["ids"][0].as_u64().unwrap()));
    // Tracking that nearly cancels it: the space still moves the glyphs after it a little.
    let mut s = session();
    let text = "MMMM MM";
    let (before, r) = retyped(&mut s, json!({"x": 40, "y": 100, "text": text, "size": 30}), &[json!({"tracking": -199.5})]);
    assert_eq!(r["texts"], json!([text]), "{r}");
    assert!(near(r["fonts"][0]["tracking"].as_f64().unwrap(), -199.5, 1e-3), "{r}");
    assert_same_places(&before, &text_of(&s, r["ids"][0].as_u64().unwrap()));
    // A word space a little narrower than its tracking makes it (the word after it moved left by
    // less than the layout check notices): one space still fits better than the kerned pair.
    for (tracking, dx) in [(-190, -0.18), (-193, -0.24)] {
        let mut s = session();
        let id = s.execute("text.create", &json!({"x": 40, "y": 100, "text": "MMMc aMMM", "size": 30})).unwrap()["id"].as_u64().unwrap();
        s.execute("text.setRangeStyle", &json!({"id": id, "tracking": tracking})).unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
        let kids = children_of(&s, g);
        assert_eq!(kids.len(), 8);
        s.execute("select.set", &json!({"ids": kids[4..]})).unwrap();
        s.execute("object.move", &json!({"dx": dx, "dy": 0})).unwrap();
        s.execute("select.set", &json!({"ids": [g]})).unwrap();
        let r = s.execute("type.retype", &json!({})).unwrap();
        assert_eq!(r["texts"], json!(["MMMc aMMM"]), "{tracking}: {r}");
    }
    // A space that kerns with the letter after it.
    let mut s = session();
    let text = "MMMd TMMM";
    let p = json!({"x": 40, "y": 100, "text": text, "size": 30, "font": "Source Serif 4", "style": "Regular"});
    let (before, r) = retyped(&mut s, p, &[json!({"tracking": -217})]);
    assert_eq!(r["texts"], json!([text]), "{r}");
    assert_eq!(r["fonts"][0]["tracking"], json!(-217.0), "{r}");
    assert_same_places(&before, &text_of(&s, r["ids"][0].as_u64().unwrap()));
}

#[test]
fn an_untracked_word_is_not_read_as_spaced_letters_in_tight_tracking() {
    // Letters, each followed by a space, at tracking of minus half a space, sit where the word's
    // letters do.
    let mut s = session();
    let (_, r) = retyped(&mut s, json!({"x": 40, "y": 100, "text": "Third", "size": 24}), &[]);
    assert_eq!(r["texts"], json!(["Third"]), "{r}");
    assert_eq!(r["fonts"][0]["tracking"], json!(0.0), "{r}");
}

#[test]
fn glyphs_barely_ahead_of_each_other_stay_one_line() {
    let mut s = session();
    let (before, r) = retyped(&mut s, json!({"x": 40, "y": 100, "text": "MMMM", "size": 30}), &[json!({"tracking": -700})]);
    assert_eq!(r["texts"], json!(["MMMM"]), "{r}");
    assert_eq!(r["fonts"][0]["tracking"], json!(-700.0), "{r}");
    assert_same_places(&before, &text_of(&s, r["ids"][0].as_u64().unwrap()));
}

#[test]
fn tracking_near_a_whole_number_is_kept_as_measured_when_rounding_moves_glyphs() {
    let mut s = session();
    let text = "i".repeat(400);
    let (before, r) = retyped(&mut s, json!({"x": 10, "y": 100, "text": text, "size": 10}), &[json!({"tracking": 50.04})]);
    assert_eq!(r["texts"], json!([text]), "{r}");
    assert!(near(r["fonts"][0]["tracking"].as_f64().unwrap(), 50.04, 1e-3), "{}", r["fonts"]);
    assert_same_places(&before, &text_of(&s, r["ids"][0].as_u64().unwrap()));
}

#[test]
fn a_tracking_translucent_glyphs_cannot_take_keeps_the_tracking_that_fits() {
    // The first three glyphs are tracked 50 and the last 150 further on. A tracking tighter than
    // zero is not tried for glyphs that cannot be one object, and the tracked prefix is kept.
    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 40, "y": 100, "text": "MMMM", "size": 30})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 0, "end": 2, "tracking": 50})).unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 2, "end": 3, "tracking": 150})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let kids = children_of(&s, g);
    s.edit("test", |d, _| {
        for k in &kids {
            d.node_mut(NodeId(*k)).unwrap().opacity = 0.5;
        }
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    let texts: Vec<&str> = r["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
    assert_eq!(texts.concat(), "MMMM", "{r}");
    assert!(texts.iter().any(|t| t.len() > 1), "the tracked glyphs stay one object: {r}");
}

#[test]
fn overlapping_translucent_glyphs_are_not_tracked_into_one_object() {
    let mut s = session();
    let id = s.execute("text.create", &json!({"x": 40, "y": 100, "text": "MMMM", "size": 30})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "tracking": -300})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    let kids = children_of(&s, g);
    s.edit("test", |d, _| {
        for k in &kids {
            d.node_mut(NodeId(*k)).unwrap().opacity = 0.5;
        }
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    // Each glyph composites on its own over the one it overlaps, as the outlines did.
    assert_eq!(r["texts"], json!(["M", "M", "M", "M"]), "{r}");
    assert_eq!(r["fonts"].as_array().unwrap().len(), 4, "{r}");
    assert!(r["fonts"].as_array().unwrap().iter().all(|f| f["tracking"] == json!(0.0)), "{r}");
}

#[test]
fn translucent_gradient_or_stroked_lines_stay_apart() {
    for case in ["opacity", "blend", "gradient", "stroke"] {
        let mut s = session();
        let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "One\nTwo", "size": 30}));
        let kids = children_of(&s, g);
        match case {
            "gradient" => {
                let gradient = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#000"}, {"offset": 1, "color": "#fff"}]});
                s.execute("paint.setFill", &json!({"gradient": gradient, "ids": kids})).unwrap();
            }
            "stroke" => {
                s.execute("paint.setStroke", &json!({"color": "#ff0000", "ids": kids})).unwrap();
            }
            _ => {
                s.edit("test", |d, _| {
                    for k in &kids {
                        let n = d.node_mut(NodeId(*k)).unwrap();
                        if case == "opacity" {
                            n.opacity = 0.5;
                        } else {
                            n.blend = vectorcraft_color::BlendMode::Multiply;
                        }
                    }
                    Ok(())
                })
                .unwrap();
            }
        }
        s.execute("select.set", &json!({"ids": [g]})).unwrap();
        let r = s.execute("type.retype", &json!({})).unwrap();
        assert_eq!(r["texts"], json!(["One", "Two"]), "{case}: one object would composite or fill the lines as one: {r}");
    }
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
fn empty_subpaths_of_a_text_wrap_object_count_as_wrap_work() {
    // Each one is copied into the wrap shapes of the area type below it.
    let mut s = session();
    let t = s.execute("text.create", &json!({"x": 40, "y": 100, "text": "Area", "size": 12})).unwrap()["id"].as_u64().unwrap();
    s.execute("type.convertToAreaType", &json!({"ids": [t]})).unwrap();
    let rect = s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.textWrap.make", &json!({"ids": [rect]})).unwrap();
    let base = vectorcraft_doc::text::wrap_copy_units(&s.doc().unwrap().doc);
    let file_work = vectorcraft_doc::text::wrap_work(&s.doc().unwrap().doc);
    s.edit("test", |d, _| {
        if let NodeKind::Path { path, .. } = &mut d.node_mut(NodeId(rect)).unwrap().kind {
            for _ in 0..100 {
                path.subpaths.push(craft_geom::SubPath::new(vec![], true));
            }
        }
        Ok(())
    })
    .unwrap();
    assert!(vectorcraft_doc::text::wrap_copy_units(&s.doc().unwrap().doc) >= base + 100);
    // The count file import and the `.ai` editing copy use stays anchors and shapes only.
    assert_eq!(vectorcraft_doc::text::wrap_work(&s.doc().unwrap().doc), file_work);
}

#[test]
fn lines_under_a_text_wrap_object_stay_point_type() {
    let mut s = session();
    let text = "First line\nSecond one";
    let id = s.execute("text.create", &json!({"x": 40, "y": 100, "text": text, "size": 24})).unwrap()["id"].as_u64().unwrap();
    let before = text_of(&s, id);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    // Above the outlines, over the end of both lines: area type would wrap round it.
    let rect = s.execute("shape.rectangle", &json!({"x": 90, "y": 70, "width": 60, "height": 50})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.textWrap.make", &json!({"ids": [rect]})).unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!([text]), "{r}");
    assert_eq!(r["fonts"][0]["area"], json!(false), "{r}");
    let t = text_of(&s, r["ids"][0].as_u64().unwrap());
    assert!(matches!(t.kind, vectorcraft_doc::TextKind::Point));
    assert_same_places(&before, &t);
}

/// Every path of object `id` and the objects inside it, as one path in document space.
fn outline_of(s: &Session, id: u64) -> kurbo::BezPath {
    let mut out = kurbo::BezPath::new();
    s.doc().unwrap().doc.node(NodeId(id)).unwrap().walk(&mut |n: &vectorcraft_doc::Node| {
        if let NodeKind::Path { path, .. } = &n.kind {
            out.extend(path.to_bezpath().iter());
        }
    });
    out
}

/// `path` drawn black on white, anti-aliased, at `k` pixels per point with a margin of `pad`
/// pixels: the PNG, and the transform from document space to its pixels.
fn drawn(path: &kurbo::BezPath, k: f64, pad: f64) -> (Vec<u8>, kurbo::Affine) {
    use kurbo::Shape;
    let bb = path.bounding_box();
    let xf = kurbo::Affine::translate((pad, pad)) * kurbo::Affine::scale(k) * kurbo::Affine::translate((-bb.x0, -bb.y0));
    let (w, h) = ((bb.width() * k + 2.0 * pad).ceil() as usize, (bb.height() * k + 2.0 * pad).ceil() as usize);
    let mut lines: Vec<(kurbo::Point, kurbo::Point)> = vec![];
    let (mut start, mut at) = (kurbo::Point::ZERO, kurbo::Point::ZERO);
    kurbo::flatten((xf * path.clone()).iter(), 0.02, |el| match el {
        kurbo::PathEl::MoveTo(p) => (start, at) = (p, p),
        kurbo::PathEl::LineTo(p) => {
            lines.push((at, p));
            at = p;
        }
        kurbo::PathEl::ClosePath => {
            lines.push((at, start));
            at = start;
        }
        _ => {}
    });
    // Coverage by nonzero winding, from four rows of samples per pixel and exact spans across.
    const SUB: usize = 4;
    let mut cover = vec![0f64; w * h];
    for row in 0..h {
        for sub in 0..SUB {
            let y = row as f64 + (sub as f64 + 0.5) / SUB as f64;
            let mut xs: Vec<(f64, i32)> = lines
                .iter()
                .filter(|(a, b)| (a.y <= y) != (b.y <= y))
                .map(|(a, b)| (a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x), if b.y > a.y { 1 } else { -1 }))
                .collect();
            xs.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (mut wind, mut from) = (0, 0.0);
            for (x, d) in xs {
                let before = wind;
                wind += d;
                if before == 0 && wind != 0 {
                    from = x;
                } else if before != 0 && wind == 0 {
                    for px in (from.floor().max(0.0) as usize)..(x.ceil().min(w as f64) as usize) {
                        let part = x.min(px as f64 + 1.0) - from.max(px as f64);
                        cover[row * w + px] += part.max(0.0) / SUB as f64;
                    }
                }
            }
        }
    }
    let png = vectorcraft_trace::Raster::from_fn(w as u32, h as u32, |x, y| {
        let c = 255 - (cover[y as usize * w + x as usize].min(1.0) * 255.0).round() as u8;
        [c, c, c, 255]
    })
    .encode_png();
    (png, xf)
}

/// `png` placed embedded and selected alone: its id and its pixels-to-document transform.
fn placed_image(s: &mut Session, png: &[u8]) -> (u64, kurbo::Affine) {
    s.execute("file.place", &json!({"name": "lettering.png", "dataBase64": vectorcraft_format::base64_encode(png), "link": false})).unwrap();
    let id = s.doc().unwrap().selection.objects[0];
    let NodeKind::Image(img) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("an image") };
    let xf = img.xf;
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    (id.0, xf)
}

/// Point text drawn into an image at `k` pixels per point and placed, its outlines left aside: the
/// image's id and the transform from the text's document space to the image's.
fn lettering(s: &mut Session, p: serde_json::Value, k: f64) -> (u64, kurbo::Affine) {
    let g = outlined(s, p);
    let (png, to_pixels) = drawn(&outline_of(s, g), k, 12.0);
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    let (id, img_xf) = placed_image(s, &png);
    (id, img_xf * to_pixels)
}

#[test]
fn text_in_a_placed_image_becomes_type_above_it() {
    let mut s = session();
    // The dots of i and j are letters' parts, and the descenders sit below the line.
    let (img, xf) =
        lettering(&mut s, json!({"x": 40, "y": 100, "text": "Mini jig 42", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["Mini jig 42"]), "{r}");
    assert_eq!((r["unmatched"].clone(), r["imageLettersUnmatched"].clone()), (json!([]), json!(0)), "{r}");
    let score = r["fonts"][0]["score"].as_f64().unwrap();
    assert!(score > 0.0 && score < 1.0, "a traced letter is a near match: {r}");
    let id = r["ids"][0].as_u64().unwrap();
    // The image leaves the selection, so Retype again sets nothing twice.
    assert_eq!(s.doc().unwrap().selection.objects.to_vec(), vec![NodeId(id)]);
    assert!(s.execute("type.retype", &json!({})).is_err(), "only type is selected");
    let t = text_of(&s, id);
    let st = t.first_style();
    assert_eq!((st.font_family.as_str(), st.font_style.as_str()), ("Source Sans 3", "Regular"));
    // The size and the baseline the image shows them at.
    let unit = xf.as_coeffs()[0];
    assert!(near(st.size, 36.0 * unit, 36.0 * unit * 0.02), "size {} for {}", st.size, 36.0 * unit);
    let want = xf * kurbo::Point::new(40.0, 100.0);
    let o = t.xf.translation();
    assert!(o.to_point().distance(want) < 36.0 * unit * 0.03, "baseline start {o:?}, want {want:?}");
    // The image stays, with the type just above it, filled with the ink's color.
    let d = &s.doc().unwrap().doc;
    let (ip, ii, _) = d.position(NodeId(img)).unwrap();
    assert_eq!(d.position(NodeId(id)).map(|p| (p.0, p.1)), Some((ip, ii + 1)));
    let vectorcraft_color::Paint::Solid { color: vectorcraft_color::Color::Rgb { r, g, b }, .. } = st.fill else {
        panic!("a solid fill: {:?}", st.fill)
    };
    assert!([r, g, b].iter().all(|c| *c <= 3.0 / 255.0), "black ink, within the anti-aliased edges' pull: {:?}", st.fill);
    // One undo step takes the type away again.
    s.execute("edit.undo", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.node(NodeId(id)).is_none() && d.node(NodeId(img)).is_some());
}

#[test]
fn letters_that_touch_stay_in_the_image() {
    use kurbo::Shape;
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "o", "size": 36, "font": "Source Sans 3", "style": "Regular"}));
    let o = outline_of(&s, g);
    // Two o's overlapping: one blot of ink, which is no glyph.
    let mut two = o.clone();
    two.extend((kurbo::Affine::translate((o.bounding_box().width() * 0.7, 0.0)) * o).iter());
    let (png, _) = drawn(&two, 3.0, 12.0);
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    let (img, _) = placed_image(&mut s, &png);
    let before = s.doc().unwrap().doc.clone();
    let e = s.execute("type.retype", &json!({})).unwrap_err().to_string();
    assert!(e.contains("no selected shape matches a glyph"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before, "nothing changes");
    assert!(s.doc().unwrap().doc.node(NodeId(img)).is_some());
}

#[test]
fn image_letters_need_a_tolerance_and_a_threshold_that_finds_ink() {
    let mut s = session();
    lettering(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Bold"}), 3.0);
    let before = s.doc().unwrap().doc.clone();
    // Traced outlines are never exactly glyphs: with tolerance 0 nothing matches.
    assert!(s.execute("type.retype", &json!({"tolerance": 0})).is_err());
    // With a threshold of 0 no pixel is ink.
    let e = s.execute("type.retype", &json!({"threshold": 0})).unwrap_err().to_string();
    assert!(e.contains("(0 checked)"), "{e}");
    for bad in [json!(256), json!(-1), json!(1.5), json!("128"), json!(true), json!(null)] {
        let e = s.execute("type.retype", &json!({ "threshold": bad })).unwrap_err().to_string();
        assert!(e.contains("threshold must be a whole number from 0 to 255"), "{bad}: {e}");
    }
    assert_eq!(s.doc().unwrap().doc, before);
    // A whole number written with a decimal point is one too.
    let r = s.execute("type.retype", &json!({"threshold": 128.0, "tolerance": 0.03})).unwrap();
    assert_eq!(r["texts"], json!(["Type"]), "{r}");
    assert_eq!(text_of(&s, r["ids"][0].as_u64().unwrap()).first_style().font_style, "Bold");
}

#[test]
fn matching_fonts_ranks_a_readable_raster_selection_without_changing_it() {
    let mut s = session();
    s.execute("text.create", &json!({"x": 40, "y": 220, "text": "Live", "font": "Source Sans 3", "style": "Bold", "size": 36})).unwrap();
    let (img, _) = lettering(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Bold"}), 3.0);
    let before = s.doc().unwrap().doc.clone();
    let selected = s.doc().unwrap().selection.clone();
    let enabled = crate::cmd::find_command("type.retypeFonts").unwrap().enabled;
    assert!(enabled(&s).is_ok(), "a readable selected image is searchable");

    // The normal panel route traces on the search thread, preserving the installed search's
    // outline-only scope. The command consumes the traced letters without changing the image.
    let p = json!({"count": 96});
    let run = super::RetypeRun::prepare(&s, "type.retypeFonts", &p).unwrap().unwrap();
    assert!(run.traces_images());
    let found = run.search().run().unwrap();
    assert_eq!(found.json(), json!({"read": 0, "skipped": 0}));
    found.hand_in(&mut s);
    let result = s.execute("type.retypeFonts", &p).unwrap();
    assert_eq!(result["shapes"], json!(4), "{result}");
    assert!(
        result["fonts"].as_array().unwrap().iter().any(|f| { f["family"] == "Source Sans 3" && f["style"] == "Bold" && f["matched"] == 4 }),
        "{result}"
    );
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().selection, selected);
    assert!(s.doc().unwrap().doc.node(NodeId(img)).is_some());
}

#[test]
fn outlines_and_an_image_selected_together_both_retype() {
    let mut s = session();
    let (img, _) = lettering(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    let g = outlined(&mut s, json!({"x": 40, "y": 300, "text": "Words", "size": 24, "font": "Source Serif 4", "style": "Regular"}));
    s.execute("select.set", &json!({"ids": [img, g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["Type", "Words"]), "{r}");
    let d = &s.doc().unwrap().doc;
    assert!(d.node(NodeId(img)).is_some(), "the image stays");
    assert!(d.node(NodeId(g)).is_none(), "the outlines go");
    let words = text_of(&s, r["ids"][1].as_u64().unwrap());
    assert!(near(words.first_style().size, 24.0, 0.01));
}

#[test]
fn an_image_selected_alone_is_prepared_for_the_app_as_the_command_takes_it() {
    // The app prepares Retype before it runs it: a selected image is something to read, so the
    // preparation does not fail on it, and no installed font is searched for its letters.
    let mut s = session();
    let (img, _) = lettering(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    assert!(super::RetypeRun::prepare(&s, "type.retype", &json!({})).unwrap().is_some());
    // A bad threshold fails there, as the command fails on it, whether or not installed fonts are
    // searched.
    for p in [json!({"threshold": 300}), json!({"threshold": 300, "installed": false})] {
        let e = super::RetypeRun::prepare(&s, "type.retype", &p).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(e.contains("threshold"), "{p}: {e}");
    }
    // An image that is not read fails as the command does.
    s.execute("object.lock", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [img]})).unwrap();
    let prepared = super::RetypeRun::prepare(&s, "type.retype", &json!({})).err().map(|e| e.to_string()).unwrap_or_default();
    let ran = s.execute("type.retype", &json!({})).err().map(|e| e.to_string()).unwrap_or_default();
    assert!(prepared.contains("not read") && prepared == ran, "{prepared} / {ran}");
    // With a valid outline beside the unread image, preparation still succeeds and the worker
    // leaves that image alone while retaining the outline for matching.
    let g = outlined(&mut s, json!({"x": 40, "y": 300, "text": "Words", "size": 24}));
    s.execute("select.set", &json!({"ids": [img, g]})).unwrap();
    let run = super::RetypeRun::prepare(&s, "type.retype", &json!({})).unwrap().unwrap();
    run.search().run().unwrap().hand_in(&mut s);
    let result = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(result["texts"], json!(["Words"]));
    assert_eq!(result["imagesNotRead"], json!([img]));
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
        let faces = super::loaded_rest_for_letters(&db, &pieces, &found, super::image::DEFAULT_TOLERANCE, compared).unwrap();
        faces.iter().map(|f| f.family.clone()).collect::<Vec<_>>()
    };
    assert_eq!(rest(&compared), ["Retype Rest S"]);
    // A face compared already is not compared again.
    let every: Vec<u32> = db.loaded_faces().iter().map(|f| f.id()).collect();
    assert!(rest(&every).is_empty());
}

#[test]
fn type_from_an_image_takes_its_transparency_and_colorize_paint() {
    let mut s = session();
    let blue = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(20, 40, 200));
    let (img, _) = lettering(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    s.edit("test", |d, _| {
        let n = d.node_mut(NodeId(img)).unwrap();
        n.opacity = 0.5;
        n.blend = vectorcraft_color::BlendMode::Multiply;
        // Colorized: the ink shows in this blue.
        n.extras_mut().colorize = Some(Box::new(blue.clone()));
        Ok(())
    })
    .unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    let t = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    assert_eq!((t.opacity, t.blend), (0.5, vectorcraft_color::BlendMode::Multiply), "{r}");
    let NodeKind::Text(text) = &t.kind else { panic!("type") };
    assert_eq!(text.first_style().fill, blue);
    // A linked image showing its preview, whose pixels are not grayscale, shows no colorize paint:
    // the type takes the ink's own color.
    s.execute("edit.undo", &json!({})).unwrap();
    s.edit("test", |d, _| {
        let NodeKind::Image(im) = &d.node(NodeId(img)).unwrap().kind else { panic!("an image") };
        let key = im.key.clone();
        let blob = d.images.get_mut(&key).unwrap();
        blob.proxy = Some(blob.bytes.clone());
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [img]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    let fill = text_of(&s, r["ids"][0].as_u64().unwrap()).first_style().fill.clone();
    let vectorcraft_color::Paint::Solid { color: vectorcraft_color::Color::Rgb { r, g, b }, .. } = fill else { panic!("a solid fill: {fill:?}") };
    assert!([r, g, b].iter().all(|c| *c <= 3.0 / 255.0), "black ink: {fill:?}");
}

/// An image of "Type" that reads while plain is not read once `set` changes it: alone it is an
/// error that names why, and beside outlined text it is listed in `imagesNotRead`.
fn not_read_when(set: impl Fn(&mut Session, u64)) {
    let mut s = session();
    let (img, _) = lettering(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    let word = outlined(&mut s, json!({"x": 40, "y": 300, "text": "Word", "size": 24, "font": "Source Sans 3", "style": "Regular"}));
    s.execute("select.set", &json!({"ids": [img]})).unwrap();
    // It reads while it is plain.
    assert!(s.execute("type.retype", &json!({})).is_ok());
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [img]})).unwrap();
    set(&mut s, img);
    s.execute("select.set", &json!({"ids": [img]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let e = s.execute("type.retype", &json!({})).unwrap_err().to_string();
    assert!(e.contains("images that are locked, hidden, distorted, clipped, or have an opacity mask or effects are not read"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    s.execute("select.set", &json!({"ids": [img, word]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["Word"]), "{r}");
    assert_eq!(r["imagesNotRead"], json!([img]), "{r}");
}

#[test]
fn a_locked_image_is_not_read() {
    not_read_when(|s, _| {
        s.execute("object.lock", &json!({})).unwrap();
    });
}

#[test]
fn a_distorted_image_is_not_read() {
    // Its pixels show through a perspective map: type set by its transform would not stand over
    // its lettering.
    not_read_when(|s, img| {
        s.edit("test", |d, _| {
            let n = d.node_mut(NodeId(img)).unwrap();
            let [a, b, c, e] = n.image_corners().unwrap();
            n.set_image_corners([a, b + (b - a) * 0.2, c, e]).map_err(|e| crate::EngineError::Other(e.to_string()))?;
            assert!(n.is_distorted_image());
            Ok(())
        })
        .unwrap();
    });
}

#[test]
fn a_hidden_image_is_not_read() {
    not_read_when(|s, _| {
        s.execute("object.hide", &json!({})).unwrap();
    });
}

#[test]
fn an_image_with_its_own_opacity_mask_is_not_read() {
    // An opacity mask hides part of the image: type over it would show what the mask hides.
    not_read_when(|s, img| {
        s.edit("test", |d, _| {
            let art = vectorcraft_doc::Node::path(d.alloc_id(), craft_geom::PathData::default(), Default::default());
            d.node_mut(NodeId(img)).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
            Ok(())
        })
        .unwrap();
    });
}

#[test]
fn an_image_with_effects_is_not_read() {
    not_read_when(|s, img| {
        s.execute("effect.apply", &json!({"effect": "stylize.dropShadow"})).unwrap();
        assert!(!s.doc().unwrap().doc.node(NodeId(img)).unwrap().appearance.is_basic());
    });
}

#[test]
fn an_image_inside_a_selected_group_is_not_read() {
    let mut s = session();
    lettering(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    s.execute("object.group", &json!({})).unwrap();
    // The group holds no path and is no image: Retype is not available.
    let e = s.execute("type.retype", &json!({})).unwrap_err().to_string();
    assert!(e.contains("not available right now"), "{e}");
}

/// "Type" in white on black, drawn into an image that is placed and selected alone: its id.
fn light_lettering(s: &mut Session) -> u64 {
    let g = outlined(s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Regular"}));
    let (png, _) = drawn(&outline_of(s, g), 3.0, 12.0);
    let r = vectorcraft_trace::Raster::decode_to_fit(&png).unwrap();
    let inverted = vectorcraft_trace::Raster::from_fn(r.width, r.height, |x, y| {
        let [c, ..] = r.pixel(x, y);
        [255 - c, 255 - c, 255 - c, 255]
    })
    .encode_png();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    placed_image(s, &inverted).0
}

#[test]
fn light_lettering_on_a_dark_background_becomes_light_type() {
    let mut s = session();
    let img = light_lettering(&mut s);
    // Find Matching Fonts compares the four letters, not the background and the counters.
    let listed = s.execute("type.retypeFonts", &json!({"installed": false})).unwrap();
    assert_eq!(listed["shapes"], json!(4), "{listed}");
    let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
    assert_eq!(r["texts"], json!(["Type"]), "{r}");
    assert_eq!((r["unmatched"].clone(), r["imageLettersUnmatched"].clone()), (json!([]), json!(0)), "{r}");
    assert!(s.doc().unwrap().doc.node(NodeId(img)).is_some(), "the image stays");
    let fill = text_of(&s, r["ids"][0].as_u64().unwrap()).first_style().fill.clone();
    let vectorcraft_color::Paint::Solid { color: vectorcraft_color::Color::Rgb { r, g, b }, .. } = fill else { panic!("a solid fill: {fill:?}") };
    assert!([r, g, b].iter().all(|c| *c >= 252.0 / 255.0), "white ink, within the anti-aliased edges' pull: {fill:?}");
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
    let edges = vectorcraft_trace::Raster::from_fn(10, 10, |_, _| [150, 150, 150, 255]);
    assert_eq!(color(&edges, &letter), Color::rgb8(150, 150, 150));
    assert_eq!(color(&edges, &[]), Color::rgb8(255, 255, 255));
}

#[test]
fn an_unmatched_object_is_listed_whatever_its_id_and_image_letters_are_counted() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "o", "size": 36, "font": "Source Sans 3", "style": "Regular"}));
    let o = outline_of(&s, g);
    // An image of two o's that touch (one letter that is no glyph) and, beside it, a drawn square
    // with an id as high as an object's id can be.
    let mut two = o.clone();
    two.extend((kurbo::Affine::translate((kurbo::Shape::bounding_box(&o).width() * 0.7, 0.0)) * o).iter());
    let (png, _) = drawn(&two, 3.0, 12.0);
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    let (img, _) = placed_image(&mut s, &png);
    let word = outlined(&mut s, json!({"x": 40, "y": 300, "text": "Word", "size": 24, "font": "Source Sans 3", "style": "Regular"}));
    let high = NodeId(u64::MAX - 7);
    s.edit("test", |d, _| {
        let square = kurbo::Rect::new(300.0, 300.0, 340.0, 340.0);
        let node = vectorcraft_doc::Node::path(high, craft_geom::PathData::from_bezpath(&kurbo::Shape::to_path(&square, 0.1)), Default::default());
        let (par, idx, _) = d.position(NodeId(word)).unwrap();
        d.insert(par, idx + 1, node).unwrap();
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [img, word, high.0]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["Word"]), "{r}");
    assert_eq!(r["unmatched"], json!([high.0]), "{r}");
    assert_eq!(r["imageLettersUnmatched"], json!(1), "{r}");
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

#[test]
fn outlines_selected_with_an_image_keep_the_exact_default() {
    let mut s = session();
    let (img, _) = lettering(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    // Outlines that only nearly match: they need a tolerance asked for.
    let g = outlined(&mut s, json!({"x": 40, "y": 300, "text": "Rag", "size": 40, "font": "Source Sans 3", "style": "Regular"}));
    simplify_every_path(&mut s, 0.05);
    s.execute("select.set", &json!({"ids": [img, g]})).unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["Type"]), "the image's letters only: {r}");
    assert_eq!(r["unmatched"].as_array().map(Vec::len), Some(3), "{r}");
    assert!(s.doc().unwrap().doc.node(NodeId(g)).is_some(), "the outlines stay");
}

#[test]
fn a_one_contour_letter_alone_on_its_row_of_an_image_is_read() {
    let mut s = session();
    // An S above a C: each one contour, each alone on its row.
    let top = outlined(&mut s, json!({"x": 40, "y": 100, "text": "S", "size": 36, "font": "Source Sans 3", "style": "Regular"}));
    let bottom = outlined(&mut s, json!({"x": 40, "y": 160, "text": "C", "size": 36, "font": "Source Sans 3", "style": "Regular"}));
    let mut both = outline_of(&s, top);
    both.extend(outline_of(&s, bottom).iter());
    let (png, _) = drawn(&both, 3.0, 12.0);
    s.execute("select.set", &json!({"ids": [top, bottom]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    placed_image(&mut s, &png);
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["S", "C"]), "{r}");
    assert_eq!(r["imageLettersUnmatched"], json!(0), "{r}");
}

#[test]
fn the_rows_of_an_image_stay_one_point_type_object_each() {
    let mut s = session();
    // Two rows lined up at their starts, one leading apart, as the lines of area type are.
    let p = |y: f64| json!({"x": 40, "y": y, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Regular"});
    let top = outlined(&mut s, p(100.0));
    let bottom = outlined(&mut s, p(145.0));
    let mut both = outline_of(&s, top);
    both.extend(outline_of(&s, bottom).iter());
    let (png, _) = drawn(&both, 3.0, 12.0);
    s.execute("select.set", &json!({"ids": [top, bottom]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    let (img, _) = placed_image(&mut s, &png);
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["Type", "Type"]), "{r}");
    assert_eq!((r["fonts"][0]["area"].clone(), r["fonts"][1]["area"].clone()), (json!(false), json!(false)), "{r}");
    // Both above the image, in reading order.
    let d = &s.doc().unwrap().doc;
    let (ip, ii, _) = d.position(NodeId(img)).unwrap();
    let at: Vec<_> = r["ids"].as_array().unwrap().iter().map(|id| d.position(NodeId(id.as_u64().unwrap())).map(|p| (p.0, p.1))).collect();
    assert_eq!(at, vec![Some((ip, ii + 1)), Some((ip, ii + 2))]);
    for id in r["ids"].as_array().unwrap() {
        assert!(matches!(text_of(&s, id.as_u64().unwrap()).kind, vectorcraft_doc::TextKind::Point));
    }
}

#[test]
fn a_color_masked_image_is_read_as_it_shows() {
    let mut s = session();
    let (img, _) = lettering(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    // The color mask hides every letter: the pixels it shows are blank.
    s.edit("test", |d, _| {
        let NodeKind::Image(im) = &d.node(NodeId(img)).unwrap().kind else { panic!("an image") };
        let (from, w, h) = (im.key.clone(), im.width, im.height);
        let blank = vectorcraft_trace::Raster::from_fn(w, h, |_, _| [255, 255, 255, 255]).encode_png();
        d.images.insert("masked".into(), vectorcraft_doc::ImageBlob::png(blank));
        d.node_mut(NodeId(img)).unwrap().extras_mut().color_mask = Some(Box::new(vectorcraft_doc::color_mask::ColorMask {
            key: "masked".into(),
            from,
            background: vectorcraft_doc::color_mask::MaskBackground::Colors,
            colors: vec![[0, 0, 0]],
            contiguous: false,
            measure: vectorcraft_doc::color_mask::MaskMatch::Distance,
            tolerance: 0.0,
            softness: 0.0,
        }));
        Ok(())
    })
    .unwrap();
    let e = s.execute("type.retype", &json!({})).unwrap_err().to_string();
    assert!(e.contains("(0 checked)"), "{e}");
}

#[test]
fn an_image_holding_its_own_pixels_is_read_from_them() {
    let mut s = session();
    let (img, _) = lettering(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    // The image holds the lettering itself, as the renderer draws it; the document's pixels under
    // its key are blank.
    s.edit("test", |d, _| {
        let NodeKind::Image(im) = &d.node(NodeId(img)).unwrap().kind else { panic!("an image") };
        let (key, w, h) = (im.key.clone(), im.width, im.height);
        let own = d.images.get(&key).unwrap().clone();
        let blank = vectorcraft_trace::Raster::from_fn(w, h, |_, _| [255, 255, 255, 255]).encode_png();
        d.images.insert(key, vectorcraft_doc::ImageBlob::png(blank));
        let NodeKind::Image(im) = &mut d.node_mut(NodeId(img)).unwrap().kind else { panic!("an image") };
        im.pixels = Some(std::sync::Arc::new(own));
        Ok(())
    })
    .unwrap();
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["Type"]), "{r}");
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
    let mut found = super::match_pieces(&letters, &groups, &[&index], 0.0, tolerance);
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
fn an_image_whose_pixels_are_missing_or_unreadable_stops_the_command_and_changes_nothing() {
    for bytes in [None, Some(vec![0x89, b'P', b'N', b'G', 0, 1, 2, 3])] {
        let mut s = session();
        let (img, _) = lettering(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
        let broken = bytes.is_some();
        s.edit("test", |d, _| {
            let NodeKind::Image(im) = &d.node(NodeId(img)).unwrap().kind else { panic!("an image") };
            let key = im.key.clone();
            match &bytes {
                None => d.images.remove(&key),
                Some(b) => d.images.insert(key, vectorcraft_doc::ImageBlob::png(b.clone())),
            };
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [img]})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let e = s.execute("type.retype", &json!({})).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(!e.is_empty(), "broken data {broken}: an error");
        assert!(e.contains(if broken { "could not decode image" } else { "missing" }), "{e}");
        assert_eq!(s.doc().unwrap().doc, before, "broken data {broken}");
        assert_eq!(s.doc().unwrap().selection.objects.to_vec(), vec![NodeId(img)]);
    }
}

#[test]
fn punctuation_after_a_word_in_an_image_stays_with_it() {
    let mut s = session();
    lettering(&mut s, json!({"x": 40, "y": 100, "text": "re-type it.", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["re-type it."]), "{r}");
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
fn a_lowercase_contraction_in_an_image_reads_in_order() {
    let mut s = session();
    lettering(&mut s, json!({"x": 40, "y": 100, "text": "we're", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["we're"]), "{r}");
}

#[test]
fn an_apostrophe_in_an_image_reads_in_its_place() {
    let mut s = session();
    lettering(&mut s, json!({"x": 40, "y": 100, "text": "don't stop", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["don't stop"]), "{r}");
}

#[test]
fn punctuation_of_two_parts_in_an_image_is_one_letter() {
    let mut s = session();
    lettering(&mut s, json!({"x": 40, "y": 100, "text": "Hi! Why? a:b; c=d", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["Hi! Why? a:b; c=d"]), "{r}");
    let mut s = session();
    lettering(&mut s, json!({"x": 40, "y": 100, "text": "Say \"Hello\"", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["Say \"Hello\""]), "{r}");
}

#[test]
fn specks_of_ink_apart_from_the_lettering_are_dropped() {
    use kurbo::Shape;
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Regular"}));
    let mut art = outline_of(&s, g);
    // Dots and a short bar well away from the word, as a scan's dust would be, two of the dots
    // close together.
    for (x, y) in [(40.0, 220.0), (180.0, 300.0), (320.0, 200.0), (100.0, 300.0), (106.0, 302.0)] {
        art.extend(kurbo::Circle::new((x, y), 1.5).to_path(0.05).iter());
    }
    art.extend(kurbo::Rect::new(300.0, 320.0, 305.0, 321.0).to_path(0.05).iter());
    let (png, _) = drawn(&art, 3.0, 12.0);
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    placed_image(&mut s, &png);
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["Type"]), "{r}");
    assert_eq!(r["imageLettersUnmatched"], json!(0), "{r}");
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

#[test]
fn raised_quotation_strokes_pair_above_a_lowercase_row() {
    let mut s = session();
    lettering(&mut s, json!({"x": 40, "y": 100, "text": "say \"ooo\"", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["say \"ooo\""]), "{r}");
    assert_eq!(r["imageLettersUnmatched"], json!(0), "{r}");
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
fn image_background_trace_cancels_and_reuses_only_current_inputs() {
    for installed in [false, true] {
        let mut s = session();
        let (img, _) = lettering(&mut s, json!({"x": 40, "y": 100, "text": "type", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
        let p = json!({"installed": installed});
        let run = super::RetypeRun::prepare(&s, "type.retype", &p).unwrap().unwrap();
        let token = vectorcraft_doc::cancel::CancelToken::new();
        token.cancel();
        let cancelled = vectorcraft_doc::cancel::scope(&token, None, || run.search().run());
        assert!(matches!(cancelled, Err(crate::EngineError::Cancelled)));
        let token = vectorcraft_doc::cancel::CancelToken::new();
        let stop = token.clone();
        let sink: vectorcraft_doc::cancel::ProgressSink = std::rc::Rc::new(move |_, _, _| stop.cancel());
        let cancelled = vectorcraft_doc::cancel::scope(&token, Some(sink), || run.search().run());
        assert!(matches!(cancelled, Err(crate::EngineError::Cancelled)), "cancel during tracing");
        let found = run.search().run().unwrap();
        assert!(run.current(&s));
        found.hand_in(&mut s);
        let r = s.execute("type.retype", &p).unwrap();
        assert_eq!(r["texts"], json!(["type"]));
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [img]})).unwrap();
        let run = super::RetypeRun::prepare(&s, "type.retype", &p).unwrap().unwrap();
        run.search().run().unwrap().hand_in(&mut s);
        // A different threshold must not take the cached shapes.
        let before = s.doc().unwrap().doc.clone();
        let e = s.execute("type.retype", &json!({"threshold": 0, "installed": installed})).unwrap_err();
        assert!(e.to_string().contains("no selected shape matches"));
        assert_eq!(s.doc().unwrap().doc, before);
        s.execute("select.set", &json!({"ids": []})).unwrap();
        assert!(!run.current(&s));
        s.execute("select.set", &json!({"ids": [img]})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 10, "height": 10})).unwrap();
        s.execute("select.set", &json!({"ids": [img]})).unwrap();
        assert!(!run.current(&s));
    }
}

#[test]
fn traced_image_cache_is_single_use_and_rejects_changed_inputs() {
    for change in ["none", "threshold", "selection", "content", "document"] {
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
        let threshold = if change == "threshold" { 0 } else { 128 };
        let traced = super::installed::traced(&mut s, &roots, threshold);
        assert_eq!(traced.is_some(), change == "none", "{change}");
        assert!(super::installed::traced(&mut s, &roots, threshold).is_none(), "consumed once");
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

fn image_ancestor_checks(changes: &[&str]) {
    for &change in changes {
        let mut s = session();
        let (img, _) = lettering(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36}), 3.0);
        s.execute("object.group", &json!({})).unwrap();
        if change == "group_effect" {
            s.execute("effect.apply", &json!({"effect": "stylize.dropShadow"})).unwrap();
        }
        let word = outlined(&mut s, json!({"x": 40, "y": 300, "text": "Word", "size": 24}));
        s.edit("test", |d, _| {
            let ids = d.ancestry(NodeId(img)).unwrap();
            let parent = *ids.iter().rev().nth(1).unwrap();
            match change {
                "hidden" => d.node_mut(parent).unwrap().visible = false,
                "locked" => d.node_mut(parent).unwrap().locked = true,
                "artboard_locked" => d.artboards[0].locked = true,
                "layer_hidden" => d.node_mut(ids[0]).unwrap().visible = false,
                "layer_locked" => d.node_mut(ids[0]).unwrap().locked = true,
                "group_mask" => {
                    let art = vectorcraft_doc::Node::path(d.alloc_id(), craft_geom::PathData::default(), Default::default());
                    d.node_mut(parent).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
                }
                "group_clip" => {
                    let NodeKind::Group { clip, .. } = &mut d.node_mut(parent).unwrap().kind else { panic!("group") };
                    *clip = true;
                }
                "layer_clip" => {
                    let NodeKind::Layer { clip, .. } = &mut d.node_mut(ids[0]).unwrap().kind else { panic!("layer") };
                    *clip = true;
                }
                _ => {}
            }
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [img]})).unwrap();
        if change == "artboard_locked" {
            // Selection commands already filter locked artboards; exercise a stale selection.
            s.doc_mut().unwrap().selection.set([NodeId(img)]);
        }
        let before = s.doc().unwrap().doc.clone();
        let result = s.execute("type.retype", &json!({"installed": false}));
        if change == "plain" {
            assert_eq!(result.unwrap()["texts"], json!(["Type"]));
        } else {
            let error = result.unwrap_err().to_string();
            assert!(error.contains("are not read"), "{change}: {error}");
            assert_eq!(s.doc().unwrap().doc, before);
            // The control shares the layer and artboard, so use mixed selection only for group changes.
            if !change.starts_with("layer_") && change != "artboard_locked" {
                s.execute("select.set", &json!({"ids": [img, word]})).unwrap();
                let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
                assert_eq!(r["texts"], json!(["Word"]));
                assert_eq!(r["imagesNotRead"], json!([img]));
            }
        }
    }
}

#[test]
fn image_letters_do_not_change_the_lone_outline_rule() {
    for outlines in [1, 2] {
        let mut s = session();
        let mut ids = vec![];
        for i in 0..outlines {
            ids.push(outlined(&mut s, json!({"x": 40, "y": 100 + i * 100, "text": "S", "size": 36})));
        }
        let (img, _) = lettering(&mut s, json!({"x": 250, "y": 100, "text": "S", "size": 36}), 3.0);
        ids.push(img);
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
        assert_eq!(r["texts"].as_array().unwrap().len(), if outlines == 1 { 2 } else { 1 }, "{r}");
        assert_eq!(r["imageLettersUnmatched"], json!(0));
        assert_eq!(r["unmatched"].as_array().unwrap().len(), if outlines == 1 { 0 } else { 2 }, "{r}");
    }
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
fn selected_image_children_require_editable_ancestors() {
    image_ancestor_checks(&["plain", "hidden", "locked", "layer_hidden", "layer_locked", "artboard_locked"]);
}

#[test]
fn selected_image_children_in_clipped_ancestors_are_not_read() {
    image_ancestor_checks(&["group_clip", "layer_clip"]);
}

#[test]
fn selected_image_children_in_masked_or_effected_ancestors_are_not_read() {
    image_ancestor_checks(&["group_mask", "group_effect"]);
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
fn an_image_with_no_retained_letters_reports_a_limit_only_when_truncated() {
    for busy in [false, true] {
        let mut s = session();
        // More than 4,096 separate ink parts in one row: none of that row fits.
        let png = vectorcraft_trace::Raster::from_fn(4097 * 6, 8, |x, y| {
            if busy && x % 6 < 3 && (2..6).contains(&y) { [0, 0, 0, 255] } else { [255, 255, 255, 255] }
        })
        .encode_png();
        placed_image(&mut s, &png);
        let before = s.doc().unwrap().doc.clone();
        let e = s.execute("type.retype", &json!({"installed": false})).unwrap_err().to_string();
        assert!(e.contains("(0 checked)"), "{e}");
        assert_eq!(e.contains("processing limit reached"), busy, "{e}");
        assert_eq!(s.doc().unwrap().doc, before);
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
fn image_fill_ignores_discarded_dark_specks() {
    for speck in [false, true] {
        let mut s = session();
        let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Regular"}));
        let (png, _) = drawn(&outline_of(&s, g), 3.0, 20.0);
        let mut raster = vectorcraft_trace::Raster::decode_to_fit(&png).unwrap();
        for pixel in raster.rgba.as_chunks_mut::<4>().0 {
            for channel in &mut pixel[..3] {
                *channel = 80 + (u16::from(*channel) * 175 / 255) as u8;
            }
        }
        if speck {
            raster.rgba[..4].copy_from_slice(&[0, 0, 0, 255]);
        }
        placed_image(&mut s, &raster.encode_png());
        let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
        assert_eq!(r["texts"], json!(["Type"]));
        let t = text_of(&s, r["ids"][0].as_u64().unwrap());
        let vectorcraft_color::Paint::Solid { color: vectorcraft_color::Color::Rgb { r, g, b }, .. } = t.first_style().fill else {
            panic!("solid ink")
        };
        assert!([r, g, b].iter().all(|c| *c >= 79.0 / 255.0 && *c < 100.0 / 255.0), "retained gray ink: {r} {g} {b}, speck {speck}");
    }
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
    let dark = vectorcraft_trace::Raster::from_fn(10, 10, |x, _| if x < 2 { [20, 20, 20, 255] } else { [80, 80, 80, 255] });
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
        let pieces = super::image::letters(d, n, img, 128, room, &mut next, &mut cut).unwrap();
        assert_eq!(pieces.len(), room.min(2));
        assert_eq!(cut, room < 2);
        if let Some(first) = pieces.first() {
            let gray = if room == 1 { 80 } else { 0 };
            assert_eq!(first.appearance.fill_paint(), Paint::solid(Color::rgb8(gray, gray, gray)));
        }
    }
}

#[test]
fn image_letters_preserve_tagged_working_rgb() {
    image_letters_tagged_rgb(vectorcraft_color::cms::PROPHOTO_RGB);
}

#[test]
fn image_letters_use_displayed_colors_of_other_rgb_profiles() {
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
        let pieces = super::image::letters(d, n, img, 128, 1, &mut next, &mut cut).unwrap();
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

    if !crate::tests::in_own_process("cmd::retype::tests::image_letters_preserve_tagged_working_rgb") {
        return;
    }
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
        let pieces = super::image::letters(d, n, img, 128, 1, &mut next, &mut cut).unwrap();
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
