use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind, TextObject};

use crate::Session;

include!("../../../engine/src/tests/support/cmd/retype/tests.rs");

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
fn evenly_tracked_near_matched_glyphs_are_one_tracked_line() {
    // Tracking of -200 takes back all of a space's advance: any number of spaces fits a gap about as well as none.
    for (text, tracking) in [("Raster", -40.0), ("Raster", 90.0), ("Raster", -200.0), ("Two words", 60.0), ("Two words", -100.0)] {
        let mut s = session();
        let p = json!({"x": 40, "y": 100, "text": text, "size": 40, "font": "Source Sans 3", "style": "Regular"});
        let id = s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap();
        s.execute("text.setRangeStyle", &json!({"id": id, "tracking": tracking})).unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        s.execute("type.createOutlines", &json!({})).unwrap();
        simplify_every_path(&mut s, 0.05);
        let r = s.execute("type.retype", &json!({"tolerance": 0.02, "installed": false})).unwrap();
        assert_eq!(r["texts"], json!([text]), "tracked {tracking}: {r}");
        assert!(near(r["fonts"][0]["tracking"].as_f64().unwrap(), tracking, 5.0), "tracked {tracking}: {r}");
    }
}

#[test]
fn a_stroked_letter_outlined_as_the_outside_of_its_glyph_becomes_type() {
    use vectorcraft_color::{Color, Paint};

    let _adding = vectorcraft_engine_test_support::adding_fonts();
    let stroke = Paint::solid(Color::BLACK);
    let style = vectorcraft_doc::CharStyle { size: 120.0, stroke: stroke.clone(), stroke_width: 4.0, ..Default::default() };
    let text = vectorcraft_text::test_fonts::overlap_type(kurbo::Point::new(40.0, 150.0), "H", style.clone()).unwrap();
    // The fonts of the document's live type are compared first, so the font added last is compared
    // however many others are loaded.
    let live = vectorcraft_text::test_fonts::overlap_type(kurbo::Point::new(40.0, 400.0), "O", style).unwrap();
    let family = text.first_style().font_family.clone();
    let mut s = session();
    let open = s.doc_mut().unwrap();
    let d = std::sync::Arc::make_mut(&mut open.doc);
    let live = vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::Text(Box::new(live)));
    let node = vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
    let (id, layer) = (node.id, d.layers[0].id);
    d.insert(Some(layer), 0, live).unwrap();
    d.insert(Some(layer), 0, node).unwrap();
    open.selection.objects = vec![id];
    s.execute("type.createOutlines", &json!({})).unwrap();
    let listed = s.execute("type.retypeFonts", &json!({"installed": false})).unwrap();
    assert_eq!(listed["fonts"][0]["family"], json!(family), "{listed}");
    let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
    assert_eq!((&r["texts"], &r["unmatched"]), (&json!(["H"]), &json!([])), "{r}");
    let t = text_of(&s, r["ids"][0].as_u64().unwrap());
    let made = t.first_style();
    assert_eq!((&made.font_family, &made.stroke, made.stroke_width), (&family, &stroke, 4.0));
    assert!(near(made.size, 120.0, 0.01) && (t.xf.translation() - kurbo::Vec2::new(40.0, 150.0)).hypot() < 0.05, "{:?}", t.xf);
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
    // The last letter (one path) of simplified outlines moved along the baseline by `shift` of the font
    // size (40), retyped with a tolerance of 0.03: it may sit 1% + 3% of the size from where the
    // type draws it.
    let run = |text: &str, shift: f64| {
        let mut s = session();
        let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": text, "size": 40}));
        simplify_every_path(&mut s, 0.05);
        let last = *children_of(&s, g).last().unwrap();
        s.edit("test", |d, _| {
            let data = d.node_mut(NodeId(last)).unwrap().path_data_mut().unwrap();
            *data = craft_geom::PathData::from_bezpath(&(kurbo::Affine::translate((40.0 * shift, 0.0)) * data.to_bezpath()));
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [g]})).unwrap();
        let r = s.execute("type.retype", &json!({"tolerance": 0.03})).unwrap();
        let texts: Vec<String> = r["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().to_owned()).collect();
        assert_eq!(texts.concat(), text, "the gap before the moved letter adds no spaces: {r}");
        texts.len()
    };
    assert_eq!(run("Tim", 0.02), 1, "within the tolerance: one line");
    for text in ["Tim", "Raster"] {
        assert!(run(text, 0.06) > 1, "past it: {text} splits where its last letter was moved");
    }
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

/// `words` in Source Sans 3 Regular at 36 points on one baseline, each one reaching 0.36 points into
/// the ink of the one before it: the ink, its outlines hidden.
fn touching_ink(s: &mut Session, words: &[&str]) -> kurbo::BezPath {
    use kurbo::Shape;
    let mut ink = kurbo::BezPath::new();
    for word in words {
        let g = outlined(s, json!({"x": 40, "y": 100, "text": word, "size": 36, "font": "Source Sans 3", "style": "Regular"}));
        let next = outline_of(s, g);
        s.execute("select.set", &json!({"ids": [g]})).unwrap();
        s.execute("object.hide", &json!({})).unwrap();
        let x = if ink.elements().is_empty() { 0.0 } else { ink.bounding_box().x1 - next.bounding_box().x0 - 0.36 };
        ink.extend((kurbo::Affine::translate((x, 0.0)) * next).iter());
    }
    ink
}

/// The texts `type.retype` sets, joined in their order, and how many letters stay in the image.
fn retyped_text(s: &mut Session) -> (String, u64) {
    let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
    let texts: Vec<&str> = r["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
    (texts.concat(), r["imageLettersUnmatched"].as_u64().unwrap())
}

#[test]
fn letters_that_touch_in_a_placed_image_become_type() {
    for (words, text) in [(&["d", "o"][..], "do"), (&["b", "o", "d"][..], "bod"), (&["Hand", "o"][..], "Hando")] {
        let mut s = session();
        let ink = touching_ink(&mut s, words);
        let (png, to_pixels) = drawn(&ink, 4.0, 12.0);
        let (img, img_xf) = placed_image(&mut s, &png);
        // An object above the image, which the type goes below.
        let rect = s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [img]})).unwrap();
        assert_eq!(retyped_text(&mut s), (text.to_string(), 0), "{words:?}");
        // Each piece of type has the size and the baseline the image shows, and they all sit
        // between the image and the object above it.
        let xf = img_xf * to_pixels;
        let (size, y) = (36.0 * xf.as_coeffs()[0], (xf * kurbo::Point::new(40.0, 100.0)).y);
        let made = s.doc().unwrap().selection.objects.to_vec();
        assert!(!made.is_empty() && !made.contains(&NodeId(img)));
        let d = &s.doc().unwrap().doc;
        let (layer, at, _) = d.position(NodeId(img)).unwrap();
        assert_eq!(d.position(NodeId(rect)).map(|(parent, i, _)| (parent, i)), Some((layer, at + made.len() + 1)), "{words:?}");
        for &id in &made {
            let (parent, i, _) = d.position(id).unwrap();
            assert_eq!(parent, layer, "{words:?}");
            assert!(i > at && i <= at + made.len(), "{words:?}: type at {i}, the image at {at}");
            let t = text_of(&s, id.0);
            assert!(near(t.first_style().size, size, size * 0.03), "size {} for {size}", t.first_style().size);
            assert!(near(t.xf.translation().y, y, size * 0.03), "baseline {:?} for {y}", t.xf.translation());
        }
    }
}

#[test]
fn light_letters_that_touch_on_a_dark_background_become_type() {
    let mut s = session();
    let ink = touching_ink(&mut s, &["d", "o"]);
    let (png, _) = drawn(&ink, 4.0, 12.0);
    let r = vectorcraft_trace::Raster::decode_to_fit(&png).unwrap();
    // Wide dark margins, so most of the image is dark.
    let margin = 40;
    let light = vectorcraft_trace::Raster::from_fn(r.width + 2 * margin, r.height + 2 * margin, |x, y| {
        let inside = x >= margin && y >= margin && x < r.width + margin && y < r.height + margin;
        let v = if inside { 255 - r.pixel(x - margin, y - margin)[0] } else { 0 };
        [v, v, v, 255]
    });
    placed_image(&mut s, &light.encode_png());
    assert_eq!(retyped_text(&mut s), ("do".to_string(), 0));
}

#[test]
fn a_drawn_shape_beside_letters_that_is_no_letter_stays_in_the_image() {
    use kurbo::Shape;
    let mut s = session();
    let mut ink = touching_ink(&mut s, &["Han"]);
    // Two squares of different sizes on the baseline, joined by a thin bar.
    let x = ink.bounding_box().x1 + 8.0;
    for r in [
        kurbo::Rect::new(x, 88.0, x + 12.0, 100.0),
        kurbo::Rect::new(x + 11.0, 95.0, x + 23.0, 97.0),
        kurbo::Rect::new(x + 22.0, 92.0, x + 30.0, 100.0),
    ] {
        ink.extend(r.to_path(0.1).iter());
    }
    let (png, _) = drawn(&ink, 4.0, 12.0);
    placed_image(&mut s, &png);
    assert_eq!(retyped_text(&mut s), ("Han".to_string(), 1));
}

#[test]
fn the_font_list_and_the_scan_count_each_letter_that_touches() {
    let mut s = session();
    let ink = touching_ink(&mut s, &["Hand", "o"]);
    let (png, _) = drawn(&ink, 4.0, 12.0);
    placed_image(&mut s, &png);
    let before = s.doc().unwrap().doc.clone();
    let r = s.execute("type.retypeFonts", &json!({"installed": false})).unwrap();
    assert_eq!(r["shapes"], json!(5), "H, a, n, d and o: {r}");
    assert!(r["fonts"].as_array().unwrap().contains(&json!({"family": "Source Sans 3", "style": "Regular", "matched": 5})), "{r}");
    let r = s.execute("type.retypeScan", &json!({"installed": false})).unwrap();
    assert_eq!(r["shapes"], json!(5), "{r}");
    // One word. The image traces d and o as one part, which keeps one number.
    assert_eq!(r["groups"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!((&r["groups"][0]["shapes"], &r["groups"][0]["members"]), (&json!(5), &json!([0, 1, 2, 3])), "{r}");
    assert_eq!(s.doc().unwrap().doc, before, "nothing changes");
}

/// The d and the o trace as one part, whose middle lies outside an area over the o.
#[test]
fn an_area_over_one_of_two_touching_letters_of_an_image_finds_it() {
    use kurbo::Shape;
    let mut s = session();
    let ink = touching_ink(&mut s, &["Hand", "o"]);
    let (png, to_pixels) = drawn(&ink, 4.0, 12.0);
    let (_, img_xf) = placed_image(&mut s, &png);
    let b = ink.bounding_box();
    // The o is about 18 points wide, and so is the d.
    let area = (img_xf * to_pixels).transform_rect_bbox(kurbo::Rect::new(b.x1 - 14.0, b.y0 - 2.0, b.x1 + 2.0, b.y1 + 2.0));
    let r = s.execute("type.retypeScan", &json!({"installed": false, "count": 96, "area": [area.x0, area.y0, area.x1, area.y1]})).unwrap();
    assert_eq!((&r["shapes"], &r["groups"][0]["members"]), (&json!(1), &json!([0])), "{r}");
    let fonts = r["groups"][0]["fonts"].as_array().unwrap();
    assert!(fonts.contains(&json!({"family": "Source Sans 3", "style": "Regular", "matched": 1})), "{r}");
}

/// The margin around the area holds more dots than are traced, all of them below the letters or all above them,
/// so the area is traced alone. The o cut off at its side and the o read from the whole "do" are one letter.
#[test]
fn a_touching_letter_beside_a_crowded_image_counts_once() {
    use kurbo::Shape;
    use vectorcraft_trace::Raster;
    // The rows of pixels above the word.
    for top in [0, 400] {
        let mut s = session();
        let ink = touching_ink(&mut s, &["d", "o"]);
        let (png, to_pixels) = drawn(&ink, 12.0, 12.0);
        let word = Raster::decode_to_fit(&png).unwrap();
        let (w, h) = (word.width, word.height);
        let page = Raster::from_fn(w + 500, h + 400, |x, y| {
            let far = if top == 0 { y >= h + 144 } else { y + 160 < top };
            if x < w && (top..top + h).contains(&y) {
                word.pixel(x, y - top)
            } else if far && x % 6 < 3 && y % 6 < 3 {
                [0, 0, 0, 255]
            } else {
                [255; 4]
            }
        });
        let (_, img_xf) = placed_image(&mut s, &page.encode_png());
        let b = ink.bounding_box();
        let in_page = img_xf * kurbo::Affine::translate((0.0, f64::from(top))) * to_pixels;
        let area = in_page.transform_rect_bbox(kurbo::Rect::new(b.x1 - 14.0, b.y0 - 2.0, b.x1 + 14.0, b.y1 + 2.0));
        let r = s.execute("type.retypeScan", &json!({"installed": false, "count": 96, "area": [area.x0, area.y0, area.x1, area.y1]})).unwrap();
        assert_eq!((&r["shapes"], &r["groups"][0]["members"]), (&json!(1), &json!([0])), "{top} rows above: {r}");
        let fonts = r["groups"][0]["fonts"].as_array().unwrap();
        assert!(fonts.contains(&json!({"family": "Source Sans 3", "style": "Regular", "matched": 1})), "{top} rows above: {r}");
    }
}

#[test]
fn letters_that_overlap_deeply_stay_in_the_image() {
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

    // The panel route traces on the search thread, without reading an installed font when they are
    // left out. The command consumes the traced letters without changing the image.
    let p = json!({"count": 96, "installed": false});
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
    // preparation does not fail on it.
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
    // The lists of fonts name it too, one of an area only when the image reaches into the area.
    let loaded = json!({"installed": false});
    for (command, params) in [("type.retypeFonts", &loaded), ("type.retypeScan", &loaded), ("type.retypeSimilar", &json!({}))] {
        let r = s.execute(command, params).unwrap();
        assert_eq!(r["imagesNotRead"], json!([img]), "{command}: {r}");
    }
    let [a, b, c, d] = before.node(NodeId(img)).unwrap().image_corners().unwrap();
    let bounds = kurbo::Rect::from_points(a, b).union(kurbo::Rect::from_points(c, d));
    for (dx, named) in [(0.0, json!([img])), (bounds.width() + 1.0, json!([]))] {
        let area = json!([bounds.x0 + dx, bounds.y0, bounds.x1 + dx, bounds.y1]);
        let r = s.execute("type.retypeScan", &json!({"installed": false, "area": area})).unwrap();
        assert_eq!(r["imagesNotRead"], named, "{r}");
    }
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
fn the_bars_and_round_letters_of_an_image_are_those_of_the_font_beside_them() {
    // Traced, an I and an l are bars that fit glyphs of many fonts, and an o fits a Greek one a little closer.
    let rows: [(&str, &str, &str); _] = [
        ("IVORY", "Source Sans 3", "Bold"),
        ("I AM", "Source Sans 3", "Bold"),
        ("III ONLY", "Source Sans 3", "Bold"),
        ("Illness", "Inter", "Regular"),
        ("over the dog", "Source Sans 3", "Regular"),
    ];
    for (text, font, style) in rows {
        let mut s = session();
        lettering(&mut s, json!({"x": 40, "y": 100, "text": text, "size": 36, "font": font, "style": style}), 4.0);
        let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
        assert_eq!(r["texts"], json!([text]), "{r}");
        assert_eq!([&r["fonts"][0]["family"], &r["fonts"][0]["style"]], [font, style], "{text}: {r}");
    }
}

#[test]
fn bars_alone_in_an_image_become_upright_letters() {
    for text in ["I", "II"] {
        let mut s = session();
        lettering(&mut s, json!({"x": 40, "y": 100, "text": text, "size": 36, "font": "Source Sans 3", "style": "Bold"}), 4.0);
        let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
        assert_eq!(r["texts"], json!([text]), "{r}");
    }
}

/// Places and selects an image of `rows`, each a text and its style of Source Sans 3, one below the other.
fn rows_in_an_image(s: &mut Session, rows: &[(&str, &str)]) {
    let mut all = kurbo::BezPath::new();
    let mut ids = vec![];
    for (k, (text, style)) in rows.iter().enumerate() {
        let y = 100.0 + 60.0 * k as f64;
        let id = outlined(s, json!({"x": 40, "y": y, "text": text, "size": 36, "font": "Source Sans 3", "style": style}));
        all.extend(outline_of(s, id).iter());
        ids.push(id);
    }
    let (png, _) = drawn(&all, 4.0, 12.0);
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    placed_image(s, &png);
}

#[test]
fn bars_on_separate_rows_of_an_image_are_letters_of_separate_lines() {
    // Two bars one below the other also fit two minus signs of a line that runs downward.
    for rows in [vec![("I", "Bold"), ("IVORY", "Bold")], vec![("I", "Bold"), ("II", "Bold"), ("III", "Bold")]] {
        let mut s = session();
        rows_in_an_image(&mut s, &rows);
        let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
        let (texts, styles): (Vec<&str>, Vec<&str>) = rows.into_iter().unzip();
        assert_eq!(r["texts"], json!(texts), "{r}");
        let found: Vec<_> = r["fonts"].as_array().unwrap().iter().map(|f| f["style"].clone()).collect();
        assert_eq!(found, styles, "{r}");
    }
}

#[test]
fn a_dash_between_digits_of_an_image_is_a_dash_of_their_font() {
    let mut s = session();
    lettering(&mut s, json!({"x": 40, "y": 100, "text": "10 \u{2013} 20", "size": 36, "font": "Inter", "style": "Regular"}), 4.0);
    let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
    // Inter raises a dash between digits, so the dash is a line of its own.
    assert_eq!(r["texts"], json!(["10", "\u{2013}", "20"]), "{r}");
    assert_eq!([&r["fonts"][1]["family"], &r["fonts"][1]["style"]], ["Inter", "Regular"], "{r}");
}

#[test]
fn a_letter_that_fits_only_a_look_alike_font_leaves_the_word_in_its_own_font() {
    // Noto Sans CJK SC draws the Latin letters of Source Sans 3 at another size.
    if !vectorcraft_text::CRAFT_FONTS.iter().any(|f| f.family == "Noto Sans CJK SC") {
        eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
        return;
    }
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "Mini jig 42", "size": 36, "font": "Source Sans 3", "style": "Regular"}));
    // At this place on the pixel grid the traced M fits only the look-alike font.
    let (png, _) = drawn(&outline_of(&s, g), 3.0, 12.75);
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    placed_image(&mut s, &png);
    let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
    let texts = r["texts"].as_array().unwrap();
    assert!(texts.last().unwrap().as_str().unwrap().ends_with("ini jig 42"), "{r}");
    // The M is there too, on that line or on one of its own.
    assert_eq!(texts.iter().map(|t| t.as_str().unwrap()).collect::<String>(), "Mini jig 42", "{r}");
    let font = &r["fonts"][texts.len() - 1];
    assert_eq!([&font["family"], &font["style"]], ["Source Sans 3", "Regular"], "{r}");
}

#[test]
fn a_bold_heading_in_an_image_keeps_its_style_above_rows_of_a_lighter_one() {
    // The lighter style, which most letters fit, has bars of the heading's proportions too: a macron and a stress mark.
    for heading in ["IVORY", "HILL", "III"] {
        let mut s = session();
        let rows = [(heading, "Bold"), ("quick brown", "Regular"), ("over the dog", "Regular")];
        rows_in_an_image(&mut s, &rows);
        let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
        assert_eq!(r["texts"], json!(rows.map(|(text, _)| text)), "{r}");
        let styles: Vec<_> = r["fonts"].as_array().unwrap().iter().map(|f| f["style"].clone()).collect();
        assert_eq!(styles, rows.map(|(_, style)| style), "{r}");
    }
}

#[test]
fn a_font_list_counts_the_bar_of_a_word_for_the_font_of_the_word() {
    let mut s = session();
    lettering(&mut s, json!({"x": 40, "y": 100, "text": "IVORY", "size": 36, "font": "Source Sans 3", "style": "Bold"}), 4.0);
    let r = s.execute("type.retypeFonts", &json!({"installed": false})).unwrap();
    let bold = r["fonts"].as_array().unwrap().iter().find(|f| f["family"] == "Source Sans 3" && f["style"] == "Bold");
    assert_eq!((&r["shapes"], &bold.unwrap()["matched"]), (&json!(5), &json!(5)), "{r}");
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
fn raised_quotation_strokes_pair_above_a_lowercase_row() {
    let mut s = session();
    lettering(&mut s, json!({"x": 40, "y": 100, "text": "say \"ooo\"", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    let r = s.execute("type.retype", &json!({})).unwrap();
    assert_eq!(r["texts"], json!(["say \"ooo\""]), "{r}");
    assert_eq!(r["imageLettersUnmatched"], json!(0), "{r}");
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

/// The outline of `letters` at 36 points on one baseline, united into one shape: each one reaches a
/// hundredth of the size into the one before it.
fn united_ink(s: &mut Session, letters: &[&str]) -> kurbo::BezPath {
    use kurbo::Shape;
    let mut right: Option<f64> = None;
    let mut glyphs = vec![];
    for letter in letters {
        let g = outlined(s, json!({"x": 40, "y": 100, "text": letter, "size": 36}));
        if let Some(x) = right {
            let dx = x - outline_of(s, g).bounding_box().x0 - 0.36;
            s.execute("object.move", &json!({"ids": [g], "dx": dx, "dy": 0})).unwrap();
        }
        right = Some(outline_of(s, g).bounding_box().x1);
        glyphs.extend(children_of(s, g));
    }
    let r = s.execute("object.pathfinder.unite", &json!({"ids": glyphs})).unwrap();
    assert_eq!(r["ids"].as_array().unwrap().len(), 1, "one shape: {r}");
    let ink = outline_of(s, r["ids"][0].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": r["ids"]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    ink
}

/// `path` as one filled object without a stroke, selected alone: its id.
fn filled(s: &mut Session, path: &kurbo::BezPath) -> u64 {
    let id = s.execute("path.create", &json!({"d": path.to_svg()})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [id], "color": "#204060"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [id], "none": true})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    id
}

#[test]
fn outlined_letters_united_into_one_contour_become_type() {
    use kurbo::Shape;
    for (letters, text) in [(&["d", "o"][..], "do"), (&["b", "o", "d"][..], "bod")] {
        let mut s = session();
        let ink = united_ink(&mut s, letters);
        let id = filled(&mut s, &ink);
        let before = s.doc().unwrap().doc.clone();
        let fill = before.node(NodeId(id)).unwrap().appearance.fill_paint();
        assert_eq!(retyped_text(&mut s), (text.to_string(), 0), "{letters:?}");
        assert!(s.doc().unwrap().doc.node(NodeId(id)).is_none(), "the type replaces the whole shape");
        let made = s.doc().unwrap().selection.objects.to_vec();
        let types: Vec<TextObject> = made.iter().map(|id| text_of(&s, id.0)).collect();
        for t in &types {
            let style = t.first_style();
            assert!(near(style.size, 36.0, 36.0 * 0.03), "size {}", style.size);
            assert!(near(t.xf.translation().y, 100.0, 36.0 * 0.03), "baseline {:?}", t.xf.translation());
            assert_eq!(style.fill, fill, "the shape's fill");
        }
        let drawn = types.iter().flat_map(drawn_boxes).reduce(|a, b| a.union(b)).unwrap();
        let shape = ink.bounding_box();
        assert!(near(drawn.x0, shape.x0, 1.0) && near(drawn.x1, shape.x1, 1.0), "{drawn:?} for {shape:?}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc == before, "one undo step brings the shape back");
    }
}

#[test]
fn united_letters_leave_the_next_exact_glyph_at_its_size_and_angle() {
    use kurbo::{Affine, Shape};

    for (size, rotation) in [(36.0 * 1.015, 0.0_f64), (36.0, 0.5)] {
        let mut s = session();
        let ink = united_ink(&mut s, &["d", "o"]);
        let ob = outlined(&mut s, json!({"x": 40, "y": 100, "text": "ob", "size": 36}));
        let ob = children_of(&s, ob);
        assert_eq!(ob.len(), 2);
        let neighbor = outlined(&mut s, json!({"x": 40, "y": 100, "text": "b", "size": size, "rotation": rotation}));
        let b = outline_of(&s, neighbor);
        let gap = outline_of(&s, ob[1]).bounding_box().x0 - outline_of(&s, ob[0]).bounding_box().x1;
        let dx = ink.bounding_box().x1 + gap - b.bounding_box().x0;
        let united = filled(&mut s, &ink);
        let exact = filled(&mut s, &(Affine::translate((dx, 0.0)) * b));
        s.execute("select.set", &json!({"ids": [united, exact]})).unwrap();
        let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
        assert_eq!(r["unmatched"], json!([]), "{r}");
        let texts = r["texts"].as_array().unwrap();
        let letters: String = texts.iter().map(|t| t.as_str().unwrap()).collect();
        assert_eq!(letters, "dob", "{r}");
        assert_eq!(texts.last().unwrap(), &json!("b"), "{r}");
        let last = r["ids"].as_array().unwrap().last().unwrap().as_u64().unwrap();
        let t = text_of(&s, last);
        let xf = t.xf.as_coeffs();
        assert!(near(t.first_style().size, size, 0.01), "size {}", t.first_style().size);
        assert!(near(xf[1].atan2(xf[0]), rotation.to_radians(), 1e-4), "{:?}", t.xf);
    }
}

#[test]
fn a_stacked_exact_line_stays_separate_from_a_recovered_outline() {
    use kurbo::Affine;

    let mut s = session();
    let do_ink = united_ink(&mut s, &["d", "o"]);
    let mut ink = Affine::translate((100.0, 0.0)) * do_ink;
    let anchor = outlined(&mut s, json!({"x": 40, "y": 145, "text": "B", "size": 36}));
    let b = outline_of(&s, anchor);
    ink.extend(b.iter());
    let united = filled(&mut s, &ink);
    let exact = filled(&mut s, &(Affine::translate((0.0, 45.0)) * b));
    s.execute("select.set", &json!({"ids": [united, exact]})).unwrap();
    let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
    assert_eq!(r["unmatched"], json!([]), "{r}");
    let texts = r["texts"].as_array().unwrap();
    let letters: String = texts.iter().map(|t| t.as_str().unwrap()).flat_map(str::chars).filter(|&c| c != '\n').collect();
    assert_eq!(letters, "doBB", "{r}");
    assert_eq!(texts.last(), Some(&json!("B")), "{r}");
    let last = r["ids"].as_array().unwrap().last().unwrap().as_u64().unwrap();
    let t = text_of(&s, last);
    assert!((t.xf * kurbo::Point::ORIGIN).distance(kurbo::Point::new(40.0, 190.0)) < 0.01, "{:?}", t.xf);
}

#[test]
fn a_shape_of_united_letters_with_a_gap_becomes_type_when_all_of_it_reads() {
    use kurbo::Shape;
    let mut s = session();
    let ink = united_ink(&mut s, &["d", "o"]);
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "n", "size": 36}));
    let n = outline_of(&s, g);
    let dx = ink.bounding_box().x1 + 3.0 - n.bounding_box().x0;
    let bolt = kurbo::BezPath::from_svg("M0 78h9l-4 9h7l-12 13l4 -10h-6z").unwrap();
    let bolt = kurbo::Affine::translate((ink.bounding_box().x1 + 5.0, 0.0)) * bolt;
    for (rest, text) in [(kurbo::Affine::translate((dx, 0.0)) * n, Some("don")), (bolt, None)] {
        let mut word = ink.clone();
        word.extend(rest.iter());
        let id = filled(&mut s, &word);
        let before = s.doc().unwrap().doc.clone();
        if let Some(text) = text {
            assert_eq!(retyped_text(&mut s), (text.to_string(), 0));
            assert!(s.doc().unwrap().doc.node(NodeId(id)).is_none());
        } else {
            let e = s.execute("type.retype", &json!({"installed": false})).unwrap_err().to_string();
            assert!(e.contains("no selected shape matches"), "{e}");
            assert!(s.doc().unwrap().doc == before, "the letters that read stay with the one that does not");
        }
    }
}

#[test]
fn a_plain_letter_beside_united_letters_becomes_type_and_one_far_off_does_not() {
    use kurbo::Shape;
    let cases = [
        (3.0, "", Some("don")),
        (-3.0, "", Some("ndo")),
        (200.0, "", None),
        (3.0, "group", None),
        (3.0, "fill", None),
        (3.0, "opacity", None),
        (3.0, "blend", None),
    ];
    for (gap, difference, text) in cases {
        let mut s = session();
        let ink = united_ink(&mut s, &["d", "o"]);
        let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "n", "size": 36}));
        let n = outline_of(&s, g);
        let (word, own) = (ink.bounding_box(), n.bounding_box());
        let dx = if gap > 0.0 { word.x1 + gap - own.x0 } else { word.x0 + gap - own.x1 };
        let n = kurbo::Affine::translate((dx, 0.0)) * n;
        let shapes = if gap > 0.0 { [&ink, &n] } else { [&n, &ink] };
        let ids = shapes.map(|path| filled(&mut s, path));
        let mut selected = ids;
        match difference {
            "group" => {
                selected[1] = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
            }
            "fill" => {
                s.execute("paint.setFill", &json!({"ids": [ids[1]], "color": "#ff0000"})).unwrap();
            }
            "opacity" | "blend" => {
                s.edit("test", |d, _| {
                    let letter = d.node_mut(NodeId(ids[1])).unwrap();
                    if difference == "opacity" {
                        letter.opacity = 0.5;
                    } else {
                        letter.blend = vectorcraft_color::BlendMode::Multiply;
                    }
                    Ok(())
                })
                .unwrap();
            }
            _ => {}
        }
        s.execute("select.set", &json!({"ids": selected})).unwrap();
        let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
        let texts: String = r["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
        assert_eq!(texts, text.unwrap_or("do"), "{difference}, {gap}: {r}");
        assert_eq!(r["unmatched"], if text.is_some() { json!([]) } else { json!([ids[1]]) }, "{difference}, {gap}: {r}");
    }
}

#[test]
fn a_compound_stays_an_outline_when_only_one_glyph_is_beside_united_letters() {
    use kurbo::{Affine, Shape};

    let mut s = session();
    let ink = united_ink(&mut s, &["d", "o"]);
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "n", "size": 36}));
    let n = outline_of(&s, g);
    let dx = ink.bounding_box().x1 + 3.0 - n.bounding_box().x0;
    let mut path = Affine::translate((dx, 0.0)) * n.clone();
    path.extend((Affine::translate((dx, 150.0)) * n).iter());
    let united = filled(&mut s, &ink);
    let compound = filled(&mut s, &path);
    s.execute("select.set", &json!({"ids": [united, compound]})).unwrap();
    let before = s.doc().unwrap().doc.clone();

    let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
    let texts: String = r["texts"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
    assert_eq!(texts, "do");
    assert_eq!(r["unmatched"], json!([compound]));
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(NodeId(united)).is_none());
    assert_eq!(doc.node(NodeId(compound)), before.node(NodeId(compound)));
}

#[test]
fn a_ligature_of_one_contour_becomes_its_own_character() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "\u{fb00}", "size": 36}));
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
    assert_eq!((&r["texts"], &r["fonts"][0]["score"]), (&json!(["\u{fb00}"]), &json!(1.0)), "{r}");
}

#[test]
fn united_drawings_and_exact_only_searches_leave_the_outline() {
    // Two rings joined into a chain, and two united letters when only exact glyphs may be taken.
    for (letters, params) in [(["o", "o"], json!({"installed": false})), (["d", "o"], json!({"installed": false, "tolerance": 0}))] {
        let mut s = session();
        let ink = united_ink(&mut s, &letters);
        filled(&mut s, &ink);
        let before = s.doc().unwrap().doc.clone();
        let e = s.execute("type.retype", &params).unwrap_err().to_string();
        assert!(e.contains("no selected shape matches") && !e.contains("processing limit reached"), "{e}");
        assert!(s.doc().unwrap().doc == before, "nothing changes: {letters:?}");
    }
}

#[test]
fn a_translucent_shape_of_united_letters_stays_when_it_needs_several_objects() {
    for opacity in [1.0f32, 0.5] {
        let mut s = session();
        let ink = united_ink(&mut s, &["d", "o"]);
        let id = filled(&mut s, &ink);
        s.edit("test", |d, _| {
            d.node_mut(NodeId(id)).unwrap().opacity = opacity;
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let r = s.execute("type.retype", &json!({"installed": false}));
        if opacity == 1.0 {
            assert_eq!(r.unwrap()["texts"], json!(["d", "o"]), "the letters lie closer than the font sets them");
        } else {
            let e = r.unwrap_err().to_string();
            assert!(e.contains("no selected shape matches"), "{e}");
            assert!(s.doc().unwrap().doc == before, "the overlap would be painted twice");
        }
    }
}

#[test]
fn a_lone_outline_beside_rejected_united_letters_stays_an_outline() {
    use kurbo::{Affine, Shape};

    for opacity in [1.0f32, 0.5] {
        let mut s = session();
        let ink = united_ink(&mut s, &["d", "o"]);
        let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "n", "size": 36}));
        let n = outline_of(&s, g);
        let dx = ink.bounding_box().x1 + 3.0 - n.bounding_box().x0;
        let ids = [filled(&mut s, &ink), filled(&mut s, &(Affine::translate((dx, 0.0)) * n))];
        s.edit("test", |d, _| {
            for id in ids {
                d.node_mut(NodeId(id)).unwrap().opacity = opacity;
            }
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        if opacity == 1.0 {
            assert_eq!(retyped_text(&mut s), ("don".to_string(), 0));
            for id in ids {
                assert!(s.doc().unwrap().doc.node(NodeId(id)).is_none());
            }
        } else {
            let e = s.execute("type.retype", &json!({"installed": false})).unwrap_err().to_string();
            assert!(e.contains("no selected shape matches"), "{e}");
            assert!(s.doc().unwrap().doc == before);
        }
    }
}

#[test]
fn a_lone_outline_stays_when_compound_cleanup_removes_its_lettering() {
    use kurbo::{Affine, Shape};

    let mut s = session();
    let letters = Affine::translate((100.0, 0.0)) * united_ink(&mut s, &["d", "o"]);
    let g = outlined(&mut s, json!({"x": 40, "y": 145, "text": "Bn", "size": 36}));
    let glyphs = children_of(&s, g);
    assert_eq!(glyphs.len(), 2);
    // The B in the united shape shares a line with the first n of the compound.
    let mut ink = letters.clone();
    ink.extend(outline_of(&s, glyphs[0]).iter());
    let n = outline_of(&s, glyphs[1]);
    let mut compound = n.clone();
    compound.extend((Affine::translate((0.0, 150.0)) * n.clone()).iter());
    let dx = letters.bounding_box().x1 + 3.0 - n.bounding_box().x0;
    let lone = Affine::translate((dx, -45.0)) * n;
    let ids = [filled(&mut s, &ink), filled(&mut s, &compound), filled(&mut s, &lone)];
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    let before = s.doc().unwrap().doc.clone();

    let e = s.execute("type.retype", &json!({"installed": false, "tolerance": 0.02})).unwrap_err().to_string();
    assert!(e.contains("no selected shape matches a glyph of an available font (3 checked)"), "{e}");
    assert!(s.doc().unwrap().doc == before);
}

#[test]
fn a_translucent_shape_of_united_letters_leaves_its_neighbors_free_to_convert() {
    use kurbo::{Affine, Shape};

    let mut s = session();
    let ink = united_ink(&mut s, &["d", "o"]);
    let ad = outlined(&mut s, json!({"x": 40, "y": 100, "text": "ad", "size": 36}));
    let ob = outlined(&mut s, json!({"x": 40, "y": 100, "text": "ob", "size": 36}));
    let (ad, ob) = (children_of(&s, ad), children_of(&s, ob));
    assert_eq!((ad.len(), ob.len()), (2, 2));
    let dx = outline_of(&s, ad[1]).bounding_box().x0 - ink.bounding_box().x0;
    let ink = Affine::translate((dx, 0.0)) * ink;
    let dx = ink.bounding_box().x1 - outline_of(&s, ob[0]).bounding_box().x1;
    let a = outline_of(&s, ad[0]);
    let b = Affine::translate((dx, 0.0)) * outline_of(&s, ob[1]);
    let before = filled(&mut s, &a);
    let united = filled(&mut s, &ink);
    let after = filled(&mut s, &b);
    s.edit("test", |d, _| {
        for id in [before, united, after] {
            d.node_mut(NodeId(id)).unwrap().opacity = 0.5;
        }
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [before, united, after]})).unwrap();
    let original = s.doc().unwrap().doc.clone();
    let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
    assert_eq!(r["texts"], json!(["a", "b"]), "{r}");
    assert_eq!(r["unmatched"], json!([united]), "{r}");
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.node(NodeId(united)), original.node(NodeId(united)));
    assert!(doc.node(NodeId(before)).is_none() && doc.node(NodeId(after)).is_none());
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
