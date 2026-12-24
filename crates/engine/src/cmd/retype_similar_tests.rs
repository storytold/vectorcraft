use serde_json::{Value, json};
use vectorcraft_doc::cancel::CancelToken;
use vectorcraft_text::letter_shapes::{CHARS, ShapedFace};

use super::*;

fn piece(id: u64, path: BezPath, image: Option<NodeId>) -> Piece {
    Piece {
        id: NodeId(id),
        parent: None,
        after_barrier: false,
        path,
        nonzero: true,
        filled: true,
        appearance: Default::default(),
        opacity: 1.0,
        blend: Default::default(),
        keeps_outline: false,
        image,
    }
}

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s
}

/// Point text, outlined and selected: the id of the outlines' group.
fn outlined(s: &mut Session, text: &str, font: &str, style: &str) -> u64 {
    let id = s.execute("text.create", &json!({"x": 40, "y": 100, "text": text, "size": 40, "font": font, "style": style})).unwrap()["id"]
        .as_u64()
        .unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap()
}

/// A table that has a font of the app under another family's name, as a font not here.
fn table(faces: &[(&str, &str, &str)]) -> LetterShapes {
    let db = FontDb::global();
    let mut t = LetterShapes::default();
    for (font, style, family) in faces {
        let face = db.face(font, style).unwrap();
        let letters: Vec<_> = CHARS.chars().map(|c| LetterShape::of(&db.outline_uncached(&face, face.glyph_for(c)), true)).collect();
        assert!(t.add(ShapedFace { source: "test".into(), family: (*family).into(), style: (*style).into() }, &letters));
    }
    t
}

fn away() -> LetterShapes {
    table(&[("Source Sans 3", "Regular", "Sans Elsewhere"), ("Source Serif 4", "Regular", "Serif Elsewhere")])
}

fn search(s: &Session, table: &LetterShapes) -> Vec<SimilarFont> {
    SimilarSearch::prepare(s).unwrap().run_in(10, FontDb::global(), table).unwrap().fonts
}

#[test]
fn outlined_text_lists_the_font_that_looks_like_it() {
    let mut s = session();
    outlined(&mut s, "Handgloves", "Source Serif 4", "Regular");
    let found = search(&s, &away());
    assert_eq!((found[0].family.as_str(), found[0].style.as_str(), found[0].source.as_str()), ("Serif Elsewhere", "Regular", "test"));
    assert!(found[0].likeness > 0.9, "{found:?}");
}

#[test]
fn a_search_can_be_for_some_words_or_a_marquee() {
    let mut s = session();
    let serif = outlined(&mut s, "Handgloves", "Source Serif 4", "Regular");
    s.execute("object.move", &json!({"ids": [serif], "dx": 0, "dy": 200})).unwrap();
    let sans = outlined(&mut s, "Handgloves", "Source Sans 3", "Regular");
    s.execute("select.set", &json!({"ids": [sans, serif]})).unwrap();
    let [upper, lower] = [Rect::new(0.0, 0.0, 600.0, 200.0), Rect::new(0.0, 200.0, 600.0, 400.0)];
    let first = |area, members: &[usize]| {
        let run = SimilarSearch::prepare_in(&s, area, members).unwrap();
        run.run_in(10, FontDb::global(), &away()).unwrap().fonts[0].clone()
    };
    let (all, _) = SimilarSearch::prepare(&s).unwrap().pieces().unwrap();
    for (part, family) in [(upper, "Sans Elsewhere"), (lower, "Serif Elsewhere")] {
        let members: Vec<usize> = (0..all.len()).filter(|i| part.contains(all[*i].path.bounding_box().center())).collect();
        for found in [first(None, &members), first(Some(part), &[])] {
            assert_eq!(found.family, family);
            assert!(found.likeness > 0.9, "{found:?}");
        }
    }
}

#[test]
fn a_family_that_is_here_is_not_listed() {
    let mut s = session();
    outlined(&mut s, "Handgloves", "Source Serif 4", "Regular");
    let here = table(&[("Source Serif 4", "Regular", "Source Serif 4"), ("Source Sans 3", "Regular", "Sans Elsewhere")]);
    assert!(search(&s, &here).iter().all(|f| f.family != "Source Serif 4"));
}

#[test]
fn a_word_in_one_path_is_read_letter_by_letter() {
    let mut s = session();
    let group = outlined(&mut s, "Ringed", "Source Serif 4", "Regular");
    s.execute("select.set", &json!({"ids": [group]})).unwrap();
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let found = search(&s, &away());
    assert_eq!(found.first().map(|f| f.family.as_str()), Some("Serif Elsewhere"), "{found:?}");
}

#[test]
fn overlapping_bars_stay_together_and_a_kerned_neighbor_stays_separate() {
    let bar = Rect::new(0.0, 8.0, 20.0, 13.0).to_path(0.1);
    let stem = Rect::new(8.0, 0.0, 13.0, 30.0).to_path(0.1);
    let neighbor = kurbo::Ellipse::new((28.0, 15.0), (10.0, 15.0), 0.0).to_path(0.1);
    let mut glyph = bar.clone();
    glyph.extend(stem.clone());
    let mut compound = bar;
    compound.extend(neighbor.clone());
    compound.extend(stem);
    let expected = [LetterShape::of(&glyph, true).unwrap(), LetterShape::of(&neighbor, true).unwrap()];
    let (read, truncated) = letters(&[piece(1, compound, None)]).unwrap();
    assert!(!truncated);
    assert_eq!(read, expected);
}

#[test]
fn an_insufficient_edge_budget_discards_crossing_bars() {
    let bar = Rect::new(0.0, 8.0, 20.0, 13.0).to_path(0.1);
    let stem = Rect::new(8.0, 0.0, 13.0, 30.0).to_path(0.1);
    let flatten_cost = (bar.elements().len() + stem.elements().len()) * 8;
    for mut edge_budget in [1, flatten_cost + 1] {
        let (groups, limited) = join_overlapping_groups(vec![bar.clone(), stem.clone()], &mut edge_budget).unwrap();
        assert!(groups.is_empty());
        assert!(limited);
        assert_eq!(edge_budget, 1);
    }
}

#[test]
fn letters_skips_the_entire_compound_when_the_edge_budget_runs_out() {
    // Subdivide one edge so this bar alone costs more to flatten than the budget holds.
    let mut compound = BezPath::new();
    compound.move_to((0.0, 8.0));
    for step in 1..=64 {
        compound.line_to((20.0 * f64::from(step) / 64.0, 8.0));
    }
    compound.line_to((20.0, 13.0));
    compound.line_to((0.0, 13.0));
    compound.close_path();
    compound.extend(kurbo::Ellipse::new((28.0, 15.0), (10.0, 15.0), 0.0).to_path(0.1));
    compound.extend(Rect::new(8.0, 0.0, 13.0, 30.0).to_path(0.1));
    let mut separate = Rect::new(60.0, 8.0, 80.0, 13.0).to_path(0.1);
    separate.extend(Rect::new(68.0, 0.0, 73.0, 30.0).to_path(0.1));
    let expected = LetterShape::of(&separate, true).unwrap();
    let (read, truncated) = letters_with_edge_budget(&[piece(1, compound, None), piece(2, separate, None)], 256).unwrap();
    assert!(truncated);
    assert_eq!(read, [expected]);
}

#[test]
fn slanted_glyphs_with_overlapping_bounds_stay_separate() {
    // Bevel one corner of each parallelogram so it has five straight edges.
    let glyph = |offset: f64| {
        let mut path = BezPath::new();
        path.move_to((offset, 0.0));
        for (x, y) in [(4.0, 0.0), (24.0, 40.0), (21.0, 40.0), (19.0, 38.0)] {
            path.line_to((x + offset, y));
        }
        path.close_path();
        path
    };
    let mut compound = glyph(0.0);
    let neighbor = glyph(7.0);
    let bounds = compound.bounding_box();
    assert!(bounds.intersect(neighbor.bounding_box()).width() > bounds.width() * 0.5);
    compound.extend(neighbor);
    let (read, truncated) = letters(&[piece(1, compound, None)]).unwrap();
    assert!(!truncated);
    assert_eq!(read.len(), 2);
}

#[test]
fn a_compound_past_the_group_limit_is_measured_whole_and_truncated() {
    let mut path = BezPath::new();
    for x in 0..257 {
        path.extend(kurbo::Circle::new((f64::from(x) * 3.0, 0.0), 1.0).to_path(0.1));
    }
    let whole = LetterShape::of(&path, true).unwrap();
    let (read, truncated) = letters(&[piece(1, path, None)]).unwrap();
    assert!(truncated);
    assert_eq!(read, [whole]);
}

#[test]
fn traced_and_outlined_letters_stay_in_paint_order() {
    let image = kurbo::Circle::new((0.0, 0.0), 5.0).to_path(0.1);
    let outline = kurbo::Ellipse::new((20.0, 0.0), (8.0, 5.0), 0.0).to_path(0.1);
    let expected = [LetterShape::of(&image, true).unwrap(), LetterShape::of(&outline, true).unwrap()];
    let (read, truncated) = letters(&[piece(2, image, Some(NodeId(1))), piece(3, outline, None)]).unwrap();
    assert!(!truncated);
    assert_eq!(read, expected);
}

#[test]
fn traced_letters_from_different_images_stay_separate() {
    let large = kurbo::Circle::new((0.0, 8.0), 5.0).to_path(0.1);
    // Small enough to be a dot of the large one. The small letter beside it makes small the usual height.
    let small = |x: f64| kurbo::Circle::new((x, 0.0), 1.9).to_path(0.1);
    let (read, truncated) =
        letters(&[piece(3, large, Some(NodeId(1))), piece(4, small(0.0), Some(NodeId(2))), piece(5, small(50.0), Some(NodeId(2)))]).unwrap();
    assert!(!truncated);
    assert_eq!(read.len(), 3);
}

/// The dots of `i` and `j` belong to their letters, alone as separate paths too.
#[test]
fn dots_and_accents_go_with_their_letters() {
    let db = FontDb::global();
    let face = db.face("Source Sans 3", "Regular").unwrap();
    let whole = |c: char| LetterShape::of(&db.outline_uncached(&face, face.glyph_for(c)), true).unwrap();
    let mut s = session();
    outlined(&mut s, "nij", "Source Sans 3", "Regular");
    let run = SimilarSearch::prepare(&s).unwrap();
    let (pieces, _, _) = super::super::retype_pieces(&run.content, &run.roots, None).unwrap();
    let (read, truncated) = letters(&pieces).unwrap();
    assert!(!truncated);
    assert_eq!(read.len(), 3, "a dot is no letter of its own");
    for (shape, c) in read.iter().zip("nij".chars()) {
        assert!(shape.distance(&whole(c)) < 0.02, "{c}");
    }
}

#[test]
fn few_letters_and_plain_shapes_list_nothing() {
    let mut s = session();
    outlined(&mut s, "RaRa", "Source Sans 3", "Regular");
    assert!(search(&s, &away()).is_empty(), "two different letters");
    let ids: Vec<Value> = [20, 50, 90]
        .iter()
        .map(|w| s.execute("shape.rectangle", &json!({"x": 10 + w, "y": 200, "width": w, "height": 40})).unwrap()["id"].clone())
        .collect();
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    assert!(search(&s, &away()).is_empty(), "rectangles");
}

/// Four letters among more rectangles, each far taller than they are.
#[test]
fn plain_shapes_do_not_set_the_height_of_the_letters() {
    let mut s = session();
    let letters = outlined(&mut s, "Rage", "Source Sans 3", "Regular");
    let rect = |s: &mut Session, x: u32| s.execute("shape.rectangle", &json!({"x": x, "y": 20, "width": 30, "height": 200})).unwrap()["id"].clone();
    let ids: Vec<Value> = [200, 250, 300, 350, 400].map(|x| rect(&mut s, x)).into_iter().chain([json!(letters)]).collect();
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    assert_eq!(search(&s, &away())[0].family, "Sans Elsewhere");
}

#[test]
fn a_wide_rectangle_above_the_word_does_not_take_its_letters_as_marks() {
    let mut s = session();
    let letters = outlined(&mut s, "Rage", "Source Sans 3", "Regular");
    // The rectangle ends at y = 60, less than half its height above each letter.
    let rectangle = s.execute("shape.rectangle", &json!({"x": 20, "y": -125, "width": 240, "height": 185})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [rectangle, letters]})).unwrap();
    let found = search(&s, &away());
    assert_eq!(found.first().map(|f| f.family.as_str()), Some("Sans Elsewhere"), "{found:?}");
}

#[test]
fn a_tall_thin_rule_does_not_take_a_letter_as_a_mark() {
    let rule = Rect::new(0.0, -185.0, 20.0, 0.0).to_path(0.1);
    let letter = |x| kurbo::Ellipse::new((x, 25.0), (10.0, 20.0), 0.0).to_path(0.1);
    let (read, truncated) = letters(&[piece(1, rule, None), piece(2, letter(10.0), None), piece(3, letter(50.0), None)]).unwrap();
    assert!(!truncated);
    assert_eq!(read.len(), 2);
}

#[test]
fn plain_shapes_before_the_letters_do_not_use_up_the_letter_limit() {
    let mut s = session();
    let rect = s.execute("shape.rectangle", &json!({"x": 400, "y": 200, "width": 30, "height": 100})).unwrap()["id"].as_u64().unwrap();
    let group = outlined(&mut s, "Rage", "Source Sans 3", "Regular");
    let mut run = SimilarSearch::prepare(&s).unwrap();
    let doc = Arc::make_mut(&mut run.content);
    let rect = NodeId(rect);
    let parent = doc.parent_of(rect);
    let rectangle = doc.node(rect).unwrap().clone();
    let mut roots = vec![rect];
    for index in 1..520 {
        let mut node = rectangle.clone();
        node.id = doc.alloc_id();
        roots.push(doc.insert(parent, index, node).unwrap());
    }
    roots.push(NodeId(group));
    run.roots = roots;
    let found = run.run_in(10, FontDb::global(), &away()).unwrap();
    assert_eq!(found.fonts.first().map(|f| f.family.as_str()), Some("Sans Elsewhere"), "{found:?}");
}

#[test]
fn the_command_lists_fonts_of_the_built_in_table_and_changes_nothing() {
    let mut s = session();
    outlined(&mut s, "Handgloves", "Source Serif 4", "Regular");
    let before = s.doc().unwrap().doc.clone();
    let r = s.execute("type.retypeSimilar", &json!({"count": 3})).unwrap();
    assert_eq!(r["truncated"], false);
    let fonts = r["fonts"].as_array().unwrap();
    assert!((1..=3).contains(&fonts.len()), "{r}");
    for f in fonts {
        assert!(!FontDb::global().has_family(f["family"].as_str().unwrap()), "{r}");
        assert!((0.0..=1.0).contains(&f["likeness"].as_f64().unwrap()), "{r}");
    }
    assert!(s.doc().unwrap().doc == before);
}

/// The table as shipped knows a font by its letters: the one the letters are of is the closest.
#[test]
fn the_built_in_table_names_the_font_of_the_letters() {
    let db = FontDb::with_font_dirs(vec![]);
    let face = db.face("Source Serif 4", "Regular").unwrap();
    let letters: Vec<_> = "Handgloves".chars().filter_map(|c| LetterShape::of(&db.outline_uncached(&face, face.glyph_for(c)), true)).collect();
    let (found, truncated) = super::table().unwrap().similar(&letters, 10, &|_| true).unwrap();
    assert!(!truncated);
    assert!(found.iter().any(|f| f.face.family == "Source Serif 4"), "{found:?}");
}

#[test]
fn a_count_that_is_not_a_whole_number_from_1_to_50_is_an_error() {
    let mut s = session();
    outlined(&mut s, "Hand", "Source Sans 3", "Regular");
    for bad in [json!(0), json!(51), json!(-1), json!(2.5), json!("10"), json!(true)] {
        let e = s.execute("type.retypeSimilar", &json!({"count": bad})).unwrap_err().to_string();
        assert!(e.contains("`count` must be a whole number from 1 to 50"), "{bad}: {e}");
    }
}

#[test]
fn a_search_ends_with_a_cancel() {
    let table = away();
    // Two letters are too few to compare with the table: the cancel ends the measuring.
    for text in ["Handgloves", "Ra"] {
        let mut s = session();
        outlined(&mut s, text, "Source Sans 3", "Regular");
        let run = SimilarSearch::prepare(&s).unwrap();
        let token = CancelToken::new();
        token.cancel();
        let stopped = cancel::scope(&token, None, || run.run_in(10, FontDb::global(), &table));
        assert!(matches!(stopped, Err(EngineError::Cancelled)), "{text}");
    }
}
