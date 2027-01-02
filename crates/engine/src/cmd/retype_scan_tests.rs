use std::sync::OnceLock;

use kurbo::{Rect, Shape as _};
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeId, NodeKind};
use vectorcraft_text::FontDb;

use crate::Session;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s
}

/// The bundled fonts alone: a copy of one that another test adds ties with its original.
fn bundled() -> &'static FontDb {
    static DB: OnceLock<FontDb> = OnceLock::new();
    DB.get_or_init(|| FontDb::with_font_dirs(vec![]))
}

/// `type.retypeScan` with `params` for the objects `ids`, comparing the fonts of [`bundled`].
fn scan(s: &mut Session, ids: &[u64], params: Value) -> Value {
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    super::retype_scan_in(s, &params, bundled()).unwrap()
}

/// `text` at `x`, `y`, 30 points, outlined: the id of the outlines' group.
fn outlined(s: &mut Session, x: f64, y: f64, text: &str, font: (&str, &str)) -> u64 {
    let p = json!({"x": x, "y": y, "text": text, "size": 30, "font": font.0, "style": font.1});
    let id = s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap()
}

const SANS: (&str, &str) = ("Source Sans 3", "Regular");
const SERIF: (&str, &str) = ("Source Serif 4", "Regular");

fn rects(group: &Value) -> Vec<Rect> {
    let number = |v: &Value| v.as_f64().unwrap();
    group["areas"].as_array().unwrap().iter().map(|a| Rect::new(number(&a[0]), number(&a[1]), number(&a[2]), number(&a[3]))).collect()
}

/// Each group's first font, with how many shapes it matches, and the group's shapes.
fn firsts(r: &Value) -> Vec<(String, u64, u64)> {
    let groups = r["groups"].as_array().unwrap();
    groups
        .iter()
        .map(|g| (g["fonts"][0]["family"].as_str().unwrap().to_string(), g["fonts"][0]["matched"].as_u64().unwrap(), g["shapes"].as_u64().unwrap()))
        .collect()
}

#[test]
fn united_letters_count_one_each_in_the_font_list_and_the_scan() {
    let mut s = session();
    let ink = super::super::touching::tests::touching("do", 36.0);
    // A new path has a stroke, which leaves the letters it is compared by as they are.
    let id = s.execute("path.create", &json!({"d": ink.to_svg()})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let r = s.execute("type.retypeFonts", &json!({"installed": false})).unwrap();
    assert_eq!((&r["shapes"], &r["truncated"]), (&json!(2), &json!(false)), "d and o: {r}");
    assert!(r["fonts"].as_array().unwrap().contains(&json!({"family": "Source Sans 3", "style": "Regular", "matched": 2})), "{r}");
    let r = scan(&mut s, &[id], json!({"installed": false}));
    assert_eq!(r["groups"].as_array().unwrap().len(), 1, "one word: {r}");
    assert_eq!((&r["groups"][0]["shapes"], &r["groups"][0]["members"]), (&json!(2), &json!([0])), "{r}");
    assert_eq!(firsts(&r), vec![("Source Sans 3".to_string(), 2, 2)], "{r}");
    assert!(s.doc().unwrap().doc == before, "nothing changes");
}

/// The shapes that the search for similar fonts takes of `area`, without the numbers of a scan.
fn similar_shapes(s: &Session, area: Rect) -> Vec<kurbo::BezPath> {
    let search = super::super::similar::SimilarSearch::prepare_in(s, Some(area), &[]).unwrap();
    search.pieces(bundled()).unwrap().0.into_iter().map(|pc| pc.path).collect()
}

/// The middle of the outline that the d and the o make lies outside an area over the o.
#[test]
fn an_area_over_one_of_two_united_letters_finds_it() {
    let mut s = session();
    let ink = super::super::touching::tests::touching("do", 36.0);
    let id = s.execute("path.create", &json!({"d": ink.to_svg()})).unwrap()["id"].as_u64().unwrap();
    let b = ink.bounding_box();
    let area = Rect::new(b.x0 + 0.55 * b.width(), b.y0 - 1.0, b.x1 + 1.0, b.y1 + 1.0);
    assert!(!area.contains(b.center()));
    let r = scan(&mut s, &[id], json!({"installed": false, "count": 96, "area": [area.x0, area.y0, area.x1, area.y1]}));
    assert_eq!((&r["shapes"], &r["groups"][0]["members"], &r["truncated"]), (&json!(1), &json!([0]), &json!(false)), "{r}");
    assert_eq!(sans_matched(&r), 1, "{r}");
    // The search for similar fonts compares the outline whole.
    assert_eq!(similar_shapes(&s, area).len(), 1);
    // The d and the o each have their middle beside an area between them.
    let between = [b.x0 + 0.45 * b.width(), b.y0 - 1.0, b.x0 + 0.55 * b.width(), b.y1 + 1.0];
    let r = scan(&mut s, &[id], json!({"installed": false, "area": between}));
    assert_eq!(r["shapes"], json!(0), "{r}");
}

/// The letters beside the n reach into the area. Each is a letter by itself, with its middle outside.
#[test]
fn whole_letters_that_reach_into_an_area_are_not_listed() {
    let mut s = session();
    let id = outlined(&mut s, 40.0, 100.0, "Hand", SANS);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let roots = super::super::selected_roots(&s).unwrap();
    let read = |s: &Session, area| -> Vec<kurbo::BezPath> {
        let (pieces, ..) = super::super::retype_pieces_in(&s.doc().unwrap().doc, &roots, Some(128), area).unwrap();
        pieces.into_iter().map(|pc| pc.path).collect()
    };
    let mut letters = read(&s, None);
    letters.sort_by(|a, b| a.bounding_box().x0.total_cmp(&b.bounding_box().x0));
    assert_eq!(letters.len(), 4);
    let n = letters.remove(2);
    let area = n.bounding_box().inflate(6.0, 6.0);
    let taken = read(&s, Some(area));
    assert_eq!((taken.len(), &taken[0]), (3, &n), "the a and the d come along, after the n");
    let r = scan(&mut s, &[id], json!({"installed": false, "count": 96, "area": [area.x0, area.y0, area.x1, area.y1]}));
    assert_eq!((&r["shapes"], &r["groups"][0]["members"], &r["truncated"]), (&json!(1), &json!([0]), &json!(false)), "{r}");
    assert_eq!(sans_matched(&r), 1, "{r}");
    assert_eq!(similar_shapes(&s, area), [n]);
}

#[test]
fn words_in_two_fonts_are_two_groups_the_largest_first() {
    let mut s = session();
    let small = outlined(&mut s, 40.0, 200.0, "Wxy", SERIF);
    let large = outlined(&mut s, 40.0, 100.0, "Ranking", ("Source Sans 3", "Bold"));
    let r = scan(&mut s, &[small, large], json!({}));
    assert_eq!(firsts(&r), vec![("Source Sans 3".to_string(), 7, 7), ("Source Serif 4".to_string(), 3, 3)], "{r}");
    assert_eq!((r["shapes"].clone(), r["truncated"].clone()), (json!(10), json!(false)), "{r}");
    let (first, second) = (rects(&r["groups"][0]), rects(&r["groups"][1]));
    assert_eq!((first.len(), second.len()), (1, 1), "{r}");
    assert!(first[0].y1 < second[0].y0, "each area is where its word is: {r}");
    assert!(first[0].width() > 80.0 && first[0].x0 > 38.0, "{r}");
}

#[test]
fn words_side_by_side_in_one_font_share_a_border_and_far_ones_their_group() {
    let mut s = session();
    let near = outlined(&mut s, 40.0, 100.0, "Find me", SANS);
    let far = outlined(&mut s, 400.0, 300.0, "Find", SANS);
    let r = scan(&mut s, &[near, far], json!({}));
    assert_eq!(firsts(&r), vec![("Source Sans 3".to_string(), 10, 10)], "{r}");
    let areas = rects(&r["groups"][0]);
    assert_eq!(areas.len(), 2, "one border around both words, one around the word apart: {r}");
    assert!(areas[0].x1 < 300.0 && areas[1].x0 > 390.0 && areas[0].area() > areas[1].area(), "{r}");
}

#[test]
fn words_side_by_side_in_two_fonts_have_a_border_each() {
    let mut s = session();
    let sans = outlined(&mut s, 40.0, 100.0, "Ranking", SANS);
    let end = rects(&scan(&mut s, &[sans], json!({}))["groups"][0])[0].x1;
    let serif = outlined(&mut s, end + 12.0, 100.0, "Wxy", SERIF);
    let r = scan(&mut s, &[sans, serif], json!({}));
    assert_eq!(firsts(&r), vec![("Source Sans 3".to_string(), 7, 7), ("Source Serif 4".to_string(), 3, 3)], "{r}");
    let (first, second) = (rects(&r["groups"][0]), rects(&r["groups"][1]));
    assert_eq!((first.len(), second.len()), (1, 1), "{r}");
    assert!((first[0].x1 - end).abs() < 1e-6 && second[0].x0 > end, "the first border ends with its word: {r}");
}

#[test]
fn turned_words_are_found_too() {
    let mut s = session();
    let id = outlined(&mut s, 200.0, 200.0, "Ranking Bay", SANS);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("object.rotate", &json!({"angle": 90})).unwrap();
    let r = scan(&mut s, &[id], json!({}));
    assert_eq!(firsts(&r), vec![("Source Sans 3".to_string(), 10, 10)], "{r}");
    let areas = rects(&r["groups"][0]);
    assert_eq!(areas.len(), 1, "{r}");
    assert!(areas[0].height() > 3.0 * areas[0].width(), "the words run down the page: {r}");
}

#[test]
fn art_beside_the_words_is_no_word() {
    let mut s = session();
    let word = outlined(&mut s, 60.0, 100.0, "Ranking", SANS);
    let alone = rects(&scan(&mut s, &[word], json!({}))["groups"][0]);
    let mut shape = |command: &str, p: Value| s.execute(command, &p).unwrap()["id"].as_u64().unwrap();
    let behind = shape("shape.rectangle", json!({"x": 40, "y": 40, "width": 160, "height": 80}));
    let dot = shape("shape.ellipse", json!({"x": 40, "y": 200, "width": 150, "height": 150}));
    let r = scan(&mut s, &[behind, dot, word], json!({}));
    assert_eq!(r["groups"].as_array().unwrap().len(), 1, "a disc that matches a period is no word beside one: {r}");
    assert_eq!(rects(&r["groups"][0]), alone, "{r}");
    assert_eq!(r["shapes"], json!(9), "{r}");
    // No shape that matches a glyph: no border.
    let r = scan(&mut s, &[behind], json!({}));
    assert_eq!((r["groups"].clone(), r["shapes"].clone()), (json!([]), json!(1)), "{r}");
}

#[test]
fn an_area_compares_the_shapes_in_it_alone() {
    let mut s = session();
    let sans = outlined(&mut s, 40.0, 100.0, "Ranking", SANS);
    let serif = outlined(&mut s, 40.0, 200.0, "Wxy", SERIF);
    let before = s.doc().unwrap().doc.clone();
    let area = json!([0, 150, 300, 250]);
    let r = scan(&mut s, &[sans, serif], json!({"area": area, "count": 1}));
    assert_eq!(firsts(&r), vec![("Source Serif 4".to_string(), 3, 3)], "{r}");
    assert_eq!(rects(&r["groups"][0]), vec![Rect::new(0.0, 150.0, 300.0, 250.0)]);
    assert_eq!(r["shapes"], json!(3), "{r}");
    // Nothing in the area: a group without fonts, and no error.
    let r = scan(&mut s, &[sans, serif], json!({"area": [400, 300, 500, 350]}));
    assert_eq!((r["groups"][0]["fonts"].clone(), r["shapes"].clone()), (json!([]), json!(0)), "{r}");
    assert!(s.doc().unwrap().doc == before, "nothing changes");
}

#[test]
fn an_area_reaches_the_shapes_past_the_limit_of_the_whole_selection() {
    let mut s = session();
    s.edit("test", |d, _| {
        let parent = d.layers[0].id;
        for _ in 0..super::super::MAX_PIECES {
            let id = d.alloc_id();
            let rect = craft_geom::shapes::rectangle(Rect::new(500.0, 300.0, 540.0, 380.0));
            d.insert(Some(parent), usize::MAX, Node::path(id, rect, Default::default())).unwrap();
        }
        Ok(())
    })
    .unwrap();
    outlined(&mut s, 40.0, 100.0, "Wxy", SERIF);
    s.execute("select.all", &json!({})).unwrap();
    let whole = super::retype_scan_in(&mut s, &json!({"installed": false}), bundled()).unwrap();
    assert_eq!((whole["groups"].clone(), whole["truncated"].clone()), (json!([]), json!(true)), "the word is past the limit: {whole}");
    let r = super::retype_scan_in(&mut s, &json!({"installed": false, "area": [0, 50, 300, 150]}), bundled()).unwrap();
    assert_eq!(firsts(&r), vec![("Source Serif 4".to_string(), 3, 3)], "{r}");
    assert_eq!(r["truncated"], json!(false), "{r}");
}

/// Shapes outside the area do not count as left out once the shapes in it fill the limit.
#[test]
fn an_area_that_holds_as_many_shapes_as_the_limit_is_not_truncated() {
    let mut s = session();
    // Its counters make the B a compound path; the W is one path.
    outlined(&mut s, 40.0, 100.0, "BW", SERIF);
    lettering(&mut s);
    let add = |s: &mut Session, count: usize, at: usize| {
        s.edit("test", |d, _| {
            let parent = d.layers[0].id;
            for _ in 0..count {
                let id = d.alloc_id();
                let rect = craft_geom::shapes::rectangle(Rect::new(500.0, 300.0, 540.0, 380.0));
                d.insert(Some(parent), at, Node::path(id, rect, Default::default())).unwrap();
            }
            Ok(())
        })
        .unwrap();
    };
    // Under the word and the image, so they come after the shapes that fill the limit.
    add(&mut s, super::super::MAX_PIECES, 0);
    let read = |s: &mut Session| {
        s.execute("select.all", &json!({})).unwrap();
        let roots = super::super::selected_roots(s).unwrap();
        let area = Some(Rect::new(450.0, 250.0, 590.0, 390.0));
        let (pieces, truncated, _) = super::super::retype_pieces_in(&s.doc().unwrap().doc, &roots, Some(128), area).unwrap();
        (pieces.len(), truncated)
    };
    assert_eq!(read(&mut s), (super::super::MAX_PIECES, false), "the word and the image lie outside the area");
    add(&mut s, 1, usize::MAX);
    assert_eq!(read(&mut s), (super::super::MAX_PIECES, true), "one more shape in the area is left out");
}

/// The border of a slanted word can hold the middle of another font's word: the members tell them apart.
#[test]
fn the_members_of_a_group_are_its_own_shapes_where_borders_overlap() {
    use super::super::similar::SimilarSearch;
    let mut s = session();
    let sans = outlined(&mut s, 200.0, 200.0, "Ranking Ranking", SANS);
    s.execute("select.set", &json!({"ids": [sans]})).unwrap();
    // Down to the right, so the upper right corner of its border is empty.
    s.execute("object.rotate", &json!({"angle": -45})).unwrap();
    let own: Vec<NodeId> = SimilarSearch::prepare(&s).unwrap().pieces(FontDb::global()).unwrap().0.iter().map(|pc| pc.id).collect();
    let slanted = rects(&scan(&mut s, &[sans], json!({}))["groups"][0])[0];
    let serif = outlined(&mut s, slanted.x1 - 50.0, slanted.y0 + 30.0, "Wxy", SERIF);
    let r = scan(&mut s, &[sans, serif], json!({}));
    assert_eq!(firsts(&r), vec![("Source Sans 3".to_string(), 14, 14), ("Source Serif 4".to_string(), 3, 3)], "{r}");
    assert!(rects(&r["groups"][0])[0].contains(rects(&r["groups"][1])[0].center()), "the borders overlap: {r}");
    let members = |at: usize| -> Vec<usize> { r["groups"][at]["members"].as_array().unwrap().iter().map(|n| n.as_u64().unwrap() as usize).collect() };
    let (first, second) = (members(0), members(1));
    assert_eq!((first.len(), second.len()), (14, 3), "{r}");
    assert!(first.iter().all(|i| !second.contains(i)), "{r}");
    let (compared, _) = SimilarSearch::prepare_in(&s, None, &first).unwrap().pieces(FontDb::global()).unwrap();
    assert_eq!(compared.iter().map(|pc| pc.id).collect::<Vec<_>>(), own, "the serif word is none of the shapes compared");
}

/// Outlines stacked on each other give a word and the font beside it once.
#[test]
fn a_word_is_checked_once_for_each_font_beside_it() {
    let mark = |x: f64| {
        let level = Rect::new(x, 0.0, x + 10.0, 20.0);
        super::Mark { bounds: level, turn: 0, level, plain: false, letter: true, fonts: vec![(7, 0.0), (9, 0.0)] }
    };
    // Three of one word, then two words that have a font, on either side of it.
    let marks = [30.0, 30.0, 30.0, 45.0, 45.0, 15.0, 15.0].map(mark);
    let font = std::collections::BTreeMap::from([(3, 7), (5, 9)]);
    assert_eq!(super::beside(&marks, &[0, 0, 0, 3, 3, 5, 5], &font).unwrap(), vec![(0, 7), (0, 9)]);
}

#[test]
fn bad_params_are_errors() {
    let mut s = session();
    let id = outlined(&mut s, 40.0, 100.0, "A", SANS);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    for bad in [json!([0, 0, 10]), json!([0, 0, 10, 10, 10]), json!([10, 0, 0, 10]), json!([0, 5, 10, 5]), json!(["0", 0, 10, 10]), json!("page")] {
        let e = s.execute("type.retypeScan", &json!({"area": bad})).unwrap_err().to_string();
        assert!(e.contains("`area` must be [x0, y0, x1, y1]"), "{bad}: {e}");
        assert!(crate::cmd::RetypeRun::prepare(&s, "type.retypeScan", &json!({"area": bad})).is_err(), "{bad}");
    }
    for bad in [json!(0), json!(97), json!(2.5)] {
        let e = s.execute("type.retypeScan", &json!({"count": bad})).unwrap_err().to_string();
        assert!(e.contains("type.retypeScan") && e.contains("from 1 to 96"), "{bad}: {e}");
    }
    assert!(s.execute("type.retypeScan", &json!({"installed": 1})).is_err());
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.execute("type.retypeScan", &json!({})).is_err(), "nothing to scan");
}

/// White lettering on black is read as `type.retype` reads it, and an area of it too.
#[test]
fn a_scan_of_a_whole_image_reads_light_lettering() {
    let mut s = session();
    let dark = lettering(&mut s);
    let whole = scan(&mut s, &[dark.0], json!({"installed": false}));
    let png = {
        let d = &s.doc().unwrap().doc;
        let NodeKind::Image(img) = &d.node(dark).unwrap().kind else { panic!("an image") };
        let r = vectorcraft_trace::Raster::decode_to_fit(&d.image_blob(img).unwrap().bytes).unwrap();
        vectorcraft_trace::Raster::from_fn(r.width, r.height, |x, y| {
            let v = 255 - r.pixel(x, y)[0];
            [v, v, v, 255]
        })
        .encode_png()
    };
    s.execute("file.place", &json!({"name": "light.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
    let id = s.doc().unwrap().selection.objects[0];
    let light = scan(&mut s, &[id.0], json!({"installed": false}));
    assert_eq!(light["shapes"], json!(9), "Mini, jig and 42: {light}");
    assert_eq!(firsts(&light), firsts(&whole), "the words of the dark lettering");
    let bounds = image_bounds(&s, id);
    assert_eq!(scan_area(&mut s, id, bounds)["shapes"], json!(9));
}

/// Light gray lettering on a dark gray ground: a scan of the whole image takes the ground for ink,
/// since both tones are below its threshold, and an area is read at a threshold of its own.
#[test]
fn an_area_of_an_image_reads_light_lettering_on_a_dark_ground() {
    let mut s = session();
    let dark = lettering(&mut s);
    let png = {
        let d = &s.doc().unwrap().doc;
        let NodeKind::Image(img) = &d.node(dark).unwrap().kind else { panic!("an image") };
        let r = vectorcraft_trace::Raster::decode_to_fit(&d.image_blob(img).unwrap().bytes).unwrap();
        // Light gray on dark gray: both tones are darker than the threshold of a whole image.
        vectorcraft_trace::Raster::from_fn(r.width, r.height, |x, y| {
            let c = 100 - (u32::from(r.pixel(x, y)[0]) * 80 / 255) as u8;
            [c, c, c, 255]
        })
        .encode_png()
    };
    s.execute("file.place", &json!({"name": "light.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
    let id = s.doc().unwrap().selection.objects[0];
    let whole = scan(&mut s, &[id.0], json!({"installed": false}));
    assert!(whole["shapes"].as_u64().unwrap() <= 1, "no letters: {whole}");
    let bounds = image_bounds(&s, id);
    let r = scan(&mut s, &[id.0], json!({"installed": false, "count": 96, "area": [bounds.x0, bounds.y0, bounds.x1, bounds.y1]}));
    let fonts = r["groups"][0]["fonts"].as_array().unwrap();
    assert!(fonts.iter().any(|f| f["family"] == json!(SANS.0) && f["style"] == json!(SANS.1)), "{r}");
    assert_eq!(r["shapes"], json!(9), "Mini, jig and 42: {r}");
    // Half of the image holds fewer letters.
    let half = scan(&mut s, &[id.0], json!({"installed": false, "area": [bounds.x0, bounds.y0, bounds.center().x, bounds.y1]}));
    let read = half["shapes"].as_u64().unwrap();
    assert!((1..9).contains(&read), "{half}");
}

/// "Mini jig 42" in Source Sans 3 at 36 points, its baseline at y 100, as a selected image.
fn lettering(s: &mut Session) -> NodeId {
    let p = json!({"x": 40, "y": 100, "text": "Mini jig 42", "size": 36, "font": "Source Sans 3", "style": "Regular"});
    let text = s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [text]})).unwrap();
    s.execute("object.rasterize", &json!({"ppi": 216, "background": "white", "padding": 12})).unwrap();
    s.doc().unwrap().selection.objects[0]
}

/// How many shapes of `r`'s first group Source Sans 3 Regular matches.
fn sans_matched(r: &Value) -> u64 {
    let fonts = r["groups"][0]["fonts"].as_array().unwrap();
    let sans = fonts.iter().find(|f| f["family"] == json!(SANS.0) && f["style"] == json!(SANS.1));
    sans.unwrap_or_else(|| panic!("{r}"))["matched"].as_u64().unwrap()
}

/// `area` of an image with every font listed.
fn scan_area(s: &mut Session, id: NodeId, area: Rect) -> Value {
    scan(s, &[id.0], json!({"installed": false, "count": 96, "area": [area.x0, area.y0, area.x1, area.y1]}))
}

#[test]
fn an_area_of_an_image_reads_the_whole_letters_it_cuts_and_no_slivers() {
    let mut s = session();
    let id = lettering(&mut s);
    let b = image_bounds(&s, id);
    let whole = scan_area(&mut s, id, b);
    assert_eq!(whole["shapes"], json!(9), "{whole}");
    // It ends 2 points below the baseline, through the descenders of j and g.
    let cut = scan_area(&mut s, id, Rect::new(b.x0, b.y0, b.x1, 102.0));
    assert_eq!(cut["shapes"], json!(9), "{cut}");
    assert!(sans_matched(&cut) + 1 >= sans_matched(&whole), "j and g match too: {cut} {whole}");
    // A strip 6 points high through the middle of the letters.
    let strip = scan_area(&mut s, id, Rect::new(b.x0, 87.0, b.x1, 93.0));
    assert!(sans_matched(&strip) >= 5, "{strip}");
    // It starts right of the middle of M.
    let without = scan_area(&mut s, id, Rect::new(62.0, b.y0, b.x1, b.y1));
    assert_eq!(without["shapes"], json!(8), "{without}");
}

#[test]
fn an_area_of_an_image_reads_lettering_on_a_plate_and_letters_alone_on_a_transparent_ground() {
    let mut s = session();
    let id = lettering(&mut s);
    let page = {
        let d = &s.doc().unwrap().doc;
        let NodeKind::Image(img) = &d.node(id).unwrap().kind else { panic!("an image") };
        vectorcraft_trace::Raster::decode_to_fit(&d.image_blob(img).unwrap().bytes).unwrap()
    };
    let margin = 40;
    let (w, h) = (page.width, page.height);
    // Ink from 0 (the paper) to 255.
    let ink = |x: u32, y: u32| (x >= margin && y >= margin && x < w + margin && y < h + margin).then(|| 255 - page.pixel(x - margin, y - margin)[0]);
    let gray = |v: u8, alpha: u8| [v, v, v, alpha];
    let half = margin + w / 2;
    type Pixels<'a> = &'a dyn Fn(u32, u32) -> [u8; 4];
    // Within 2 pixels of a letter; within 6 of the page's edge.
    let inked = |x: u32, y: u32| ink(x, y).is_some_and(|i| i >= 128);
    let outline = |x: u32, y: u32| (x.saturating_sub(2)..=x + 2).any(|x| (y.saturating_sub(2)..=y + 2).any(|y| inked(x, y)));
    let rim = |x: u32, y: u32| x < margin + 6 || y < margin + 6 || x + 6 >= w + margin || y + 6 >= h + margin;
    let grounds: [(&str, Pixels); 6] = [
        ("outlined letters", &|x, y| if inked(x, y) { gray(20, 255) } else { gray(230, if outline(x, y) { 255 } else { 0 }) }),
        ("a white plate with a black rim", &|x, y| ink(x, y).map_or([0; 4], |i| gray(if rim(x, y) { 0 } else { 255 - i }, 255))),
        ("a white plate", &|x, y| ink(x, y).map_or([0; 4], |i| gray(255 - i, 255))),
        ("a black plate", &|x, y| ink(x, y).map_or([0; 4], |i| gray(i, 255))),
        ("letters of one color", &|x, y| gray(230, ink(x, y).unwrap_or(0))),
        ("letters of two colors", &|x, y| gray(if x < half { 20 } else { 230 }, ink(x, y).unwrap_or(0))),
    ];
    for (what, pixel) in grounds {
        let png = vectorcraft_trace::Raster::from_fn(w + 2 * margin, h + 2 * margin, pixel).encode_png();
        s.execute("file.place", &json!({"name": "p.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
        let id = s.doc().unwrap().selection.objects[0];
        let bounds = image_bounds(&s, id);
        let r = scan_area(&mut s, id, bounds);
        assert_eq!(r["shapes"], json!(9), "{what}: {r}");
        assert!(sans_matched(&r) >= 5, "{what}: {r}");
    }
}

/// A row of dark L shapes in light surroundings over a row of light ones in dark surroundings, on a
/// transparent ground. Surroundings two pixels wide are the outline of each shape, and ten pixels wide they
/// join into a plate for each row.
#[test]
fn letters_with_outlines_of_both_tones_are_one_ink_and_two_plates_keep_their_tones() {
    use super::super::image::{Ink, ink_apart};
    let shape = |x: u32, y: u32| {
        let (left, row) = (x.checked_sub(20).filter(|x| *x < 120)? % 40, usize::from(y >= 80));
        let down = y.checked_sub([20, 100][row]).filter(|y| *y < 40)?;
        (left < 8 || (left < 24 && down >= 32)).then_some(row)
    };
    let tones = [20, 230];
    for (around, plates) in [(2, false), (10, true)] {
        let page = vectorcraft_trace::Raster::from_fn(160, 160, |x, y| {
            let mut near = (x.saturating_sub(around)..=x + around).flat_map(|x| (y.saturating_sub(around)..=y + around).map(move |y| (x, y)));
            let own = shape(x, y).map(|row| tones[row]);
            let tone = own.or_else(|| near.find_map(|(x, y)| shape(x, y)).map(|row| tones[1 - row]));
            tone.map_or([0; 4], |v| [v, v, v, 255])
        });
        let mut read = page.clone();
        let mut limited = false;
        let area_ink = ink_apart(&mut read, Rect::new(0.0, 0.0, 160.0, 160.0), &mut limited).unwrap().unwrap();
        let ink = area_ink.ink;
        assert!(!limited);
        assert_eq!(area_ink.silhouettes, !plates);
        assert_eq!(area_ink.plates.is_some(), plates);
        assert_eq!(read.rgba == page.rgba, plates, "{around} pixels around each shape");
        assert_eq!(ink == Ink::dark(128), !plates, "{around} pixels around each shape: {ink:?}");
        assert_eq!(read.pixel(100, 100)[0] < ink.threshold, !plates, "a light shape is ink only without plates");
    }
}

/// A row of L shapes on a plate over a row of free-standing ones in the same tone, on a transparent ground.
/// The shapes are the ink of both rows. When the free-standing ones hold both tones side by side, all of
/// the image is one ink. A speck of both tones does not make it one.
#[test]
fn letters_beside_a_lettered_plate_of_the_other_tone_are_read_with_those_on_it() {
    use super::super::image::ink_apart;
    let shape = |x: u32, y: u32| {
        let left = x.checked_sub(20).filter(|x| *x < 120)? % 40;
        let down = y.checked_sub(if y < 80 { 20 } else { 100 }).filter(|y| *y < 40)?;
        (left < 8 || (left < 24 && down >= 32)).then_some(left)
    };
    for (letter, plate) in [(230, 20), (20, 230)] {
        for (two_tones, speck) in [(false, false), (true, false), (false, true)] {
            let page = vectorcraft_trace::Raster::from_fn(160, 160, |x, y| {
                let on_plate = (10..150).contains(&x) && (10..70).contains(&y);
                let tone = match shape(x, y) {
                    _ if speck && (4..6).contains(&x) && (4..6).contains(&y) => Some(if x == 4 { plate } else { letter }),
                    Some(left) if two_tones && !on_plate && left < 4 => Some(plate),
                    Some(_) => Some(letter),
                    None => on_plate.then_some(plate),
                };
                tone.map_or([0; 4], |v| [v, v, v, 255])
            });
            let mut read = page.clone();
            let mut limited = false;
            let area_ink = ink_apart(&mut read, Rect::new(0.0, 0.0, 160.0, 160.0), &mut limited).unwrap().unwrap();
            let what = format!("letters of {letter}, two tones: {two_tones}, speck: {speck}");
            assert!(!limited, "{what}");
            assert_eq!((area_ink.silhouettes, area_ink.plates.is_none()), (two_tones, two_tones), "{what}");
            let is_ink = |x, y| read.pixel(x, y)[0] < area_ink.ink.threshold;
            // A shape on the plate, a free-standing one, and the plate.
            assert_eq!([is_ink(24, 30), is_ink(26, 110), is_ink(50, 30)], [true, true, two_tones], "{what}");
        }
    }
}

/// An opaque gray image placed in a new document, its id, and `area`, in pixels, in document space.
fn gray_page(w: u32, h: u32, gray: impl Fn(u32, u32) -> u8, area: [f64; 4]) -> (Session, NodeId, Rect) {
    let mut s = session();
    let of = |x, y| {
        let v = gray(x, y);
        [v, v, v, 255]
    };
    let png = vectorcraft_trace::Raster::from_fn(w, h, of).encode_png();
    s.execute("file.place", &json!({"name": "p.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
    let id = s.doc().unwrap().selection.objects[0];
    let b = image_bounds(&s, id);
    let at = |x: f64, y: f64| (b.x0 + x * b.width() / f64::from(w), b.y0 + y * b.height() / f64::from(h));
    let [x0, y0, x1, y1] = area;
    (s, id, Rect::from_points(at(x0, y0), at(x1, y1)))
}

/// How many shapes `area`, in pixels, of an opaque gray image shows.
fn shapes_in(w: u32, h: u32, gray: impl Fn(u32, u32) -> u8, area: [f64; 4]) -> Value {
    let (mut s, id, area) = gray_page(w, h, gray, area);
    scan_area(&mut s, id, area)["shapes"].clone()
}

/// Ten bars 14 pixels wide and 6 apart cover most of the edge of a strip through their middle.
#[test]
fn a_strip_through_heavy_letters_reads_the_letters_and_not_the_gaps() {
    let bars = |x: u32, y: u32| (40..234).contains(&x) && (40..120).contains(&y) && (x - 40) % 20 < 14;
    assert_eq!(shapes_in(274, 160, |x, y| if bars(x, y) { 0 } else { 255 }, [38.0, 74.0, 236.0, 86.0]), json!(10));
    assert_eq!(shapes_in(274, 160, |x, y| if bars(x, y) { 255 } else { 0 }, [38.0, 74.0, 236.0, 86.0]), json!(10), "light on dark");
}

#[test]
fn the_noise_of_blank_paper_is_no_lettering() {
    let paper = |x: u32, y: u32| if (x / 6 + y / 6).is_multiple_of(3) { 250 } else { 255 };
    assert_eq!(shapes_in(200, 120, paper, [20.0, 20.0, 180.0, 100.0]), json!(0));
}

/// A rule that goes on past the margin asks for a wider one, which holds more dots than are traced,
/// all of them above the bars in the area.
#[test]
fn a_crowded_image_around_an_area_does_not_hide_its_letters() {
    let page = |x: u32, y: u32| {
        let dot = y < 500 && x % 6 < 3 && y % 6 < 3;
        let bar = (520..560).contains(&y) && (120..280).contains(&x) && x % 40 < 10;
        let rule = (570..573).contains(&y);
        if dot || bar || rule { 0 } else { 255 }
    };
    assert_eq!(shapes_in(900, 600, page, [100.0, 510.0, 300.0, 580.0]), json!(4));
    // The rule is no part of the bar nearest to it, also without the dots.
    let ruled = |x: u32, y: u32| if y < 500 { 255 } else { page(x, y) };
    assert_eq!(shapes_in(900, 600, ruled, [100.0, 510.0, 300.0, 580.0]), json!(4));
}

/// The first margin, as wide as the area, holds more dots than are traced: the area is traced alone.
#[test]
fn a_crowded_image_beside_a_large_area_does_not_hide_its_letters() {
    let page = |x: u32, y: u32| {
        let dot = y < 290 && x % 6 < 3 && y % 6 < 3;
        let bar = (400..480).contains(&y) && (350..550).contains(&x) && x % 40 < 10;
        if dot || bar { 0 } else { 255 }
    };
    assert_eq!(shapes_in(900, 600, page, [300.0, 300.0, 600.0, 595.0]), json!(5));
    // A cross that goes on past the area on every side is left out then too.
    let cross = |x: u32, y: u32| {
        let dot = y < 290 && x % 6 < 3 && y % 6 < 3;
        let arm = ((440..460).contains(&x) && y >= 250) || ((440..460).contains(&y) && (250..650).contains(&x));
        if dot || arm { 0 } else { 255 }
    };
    assert_eq!(shapes_in(900, 600, cross, [300.0, 300.0, 600.0, 595.0]), json!(0));
}

/// Two bars joined by a crossbar, with an area over the right one, whose first margin holds the whole shape or
/// cuts it off. The margin that holds the shape has more dots than are traced, and for the last area so does
/// the one that cuts it off. Dots above the shape leave it whole. Dots beside it are in its row, which is too
/// long to read.
#[test]
fn a_shape_that_reaches_into_an_area_is_read_whole_from_a_crowded_margin_or_reported() {
    const W: u32 = 1200;
    const H: u32 = 1000;
    let joined = |x: u32, y: u32| {
        let bar = (500..800).contains(&y) && ((300..380).contains(&x) || (620..700).contains(&x));
        bar || ((600..640).contains(&y) && (380..620).contains(&x))
    };
    let read = |dot: fn(u32, u32) -> bool, area: [f64; 4]| -> (Vec<Rect>, bool) {
        let (s, id, area) = gray_page(W, H, |x, y| if joined(x, y) || dot(x, y) { 0 } else { 255 }, area);
        let b = image_bounds(&s, id);
        let (pieces, truncated, _) = super::super::retype_pieces_in(&s.doc().unwrap().doc, &[id], Some(128), Some(area)).unwrap();
        let (kx, ky) = (f64::from(W) / b.width(), f64::from(H) / b.height());
        let pixels = |p: Rect| Rect::new((p.x0 - b.x0) * kx, (p.y0 - b.y0) * ky, (p.x1 - b.x0) * kx, (p.y1 - b.y0) * ky);
        (pieces.iter().map(|pc| pixels(pc.path.bounding_box())).collect(), truncated)
    };
    let above: fn(u32, u32) -> bool = |x, y| y < 330 && x % 5 < 3 && y % 5 < 3;
    let beside: fn(u32, u32) -> bool = |x, y| x >= 870 && (500..800).contains(&y) && x % 4 < 3 && y % 4 < 3;
    for area in [[540.0, 480.0, 860.0, 820.0], [620.0, 480.0, 760.0, 820.0], [590.0, 480.0, 870.0, 820.0]] {
        let (boxes, truncated) = read(above, area);
        assert_eq!((boxes.len(), truncated), (1, false), "{area:?}: {boxes:?}");
        let b = boxes[0];
        let off = [b.x0 - 300.0, b.y0 - 500.0, b.x1 - 700.0, b.y1 - 800.0].map(f64::abs).into_iter().fold(0.0, f64::max);
        assert!(off < 3.0, "{area:?}: {b:?}");
        let (boxes, truncated) = read(beside, area);
        assert!(truncated, "{area:?}: {boxes:?}");
    }
}

/// Two light letters, each an L, on a black banner, with an area whose left side cuts the first one or lies between
/// them. The first margin holds the whole banner or cuts it off. With dots above the banner it holds more parts
/// than are read, so the area is traced alone, without the letter that its side cuts.
#[test]
fn a_light_letter_cut_off_at_the_side_of_an_area_in_a_crowded_image_is_reported() {
    const W: u32 = 1300;
    const H: u32 = 800;
    let dots: fn(u32, u32) -> bool = |x, y| y < 340 && x % 5 < 3 && y % 5 < 3;
    let none: fn(u32, u32) -> bool = |_, _| false;
    // How many letters in the light ink are read, and whether the limits left something out.
    let read = |art: &dyn Fn(u32, u32) -> bool, dot: fn(u32, u32) -> bool, left: f64| {
        let (s, id, area) = gray_page(W, H, |x, y| if art(x, y) || dot(x, y) { 0 } else { 255 }, [left, 400.0, 1000.0, 580.0]);
        let (pieces, truncated, _) = super::super::retype_pieces_in(&s.doc().unwrap().doc, &[id], Some(128), Some(area)).unwrap();
        (pieces.iter().filter(|pc| pc.other.is_some()).count(), truncated)
    };
    for start in [260, 60] {
        let letter = |x: u32, y: u32, from: u32| (from..from + 40).contains(&x) && (440..500).contains(&y) && (x < from + 10 || y >= 490);
        let banner = |x: u32, y: u32| (start..500).contains(&x) && (420..520).contains(&y) && !letter(x, y, 300) && !letter(x, y, 400);
        assert_eq!(read(&banner, none, 306.0), (2, false), "banner from {start}, no dots");
        assert_eq!(read(&banner, dots, 306.0), (1, true), "banner from {start}, the first letter is cut off");
        assert_eq!(read(&banner, dots, 360.0), (1, false), "banner from {start}, no letter is cut off");
    }
    // The hole in a black letter is no light one.
    let ring = |x: u32, y: u32| (280..360).contains(&x) && (420..520).contains(&y) && !((300..340).contains(&x) && (440..500).contains(&y));
    assert_eq!(read(&ring, dots, 306.0), (0, false), "a black ring");
}

/// A black cross past an area on all four sides is not read, so an area traced alone reports that its sides may
/// cut a light letter on it. A bar that crosses two of the sides is read and tells this by itself.
#[test]
fn a_shape_all_around_an_area_traced_alone_may_hold_a_light_letter_that_is_cut_off() {
    use super::super::image::{LeftOut, letters_around};
    let seen = Rect::new(100.0, 100.0, 200.0, 200.0);
    for (arms, across) in [(2, true), (1, false)] {
        let source = vectorcraft_trace::Raster::from_fn(300, 300, |x, y| {
            // Off the middle, so that the white below and to the left of the arms holds the most of the area's edge.
            let level = (60..240).contains(&x) && (112..136).contains(&y);
            let upright = arms == 2 && (170..180).contains(&x) && (60..240).contains(&y);
            let letter = (92..112).contains(&x) && (116..132).contains(&y) && (x < 106 || y >= 126);
            if (level || upright) && !letter { [0, 0, 0, 255] } else { [255; 4] }
        });
        let (letters, others, _) = letters_around(&source, seen, seen, 90_000, true, &mut LeftOut::default()).unwrap();
        assert_eq!((letters.len(), others.across), (2 - arms, across), "{arms} arms");
    }
}

/// A black cross through all of the art traced around an area. The paper between its arms goes on past that art and is
/// no letter. A light shape on the cross that goes on past it is reported when it has a bend, or when a letter lies
/// on the cross too, so that it may be an I. A letter on the cross tells nothing about a bar on a dark shape beside it.
#[test]
fn a_light_letter_that_goes_on_past_the_art_around_an_area_is_told_from_the_paper() {
    use super::super::image::{LeftOut, letters_around};
    let (seen, around) = (Rect::new(250.0, 250.0, 350.0, 350.0), Rect::new(150.0, 150.0, 450.0, 450.0));
    let reported = |cut: &str, whole_letter: bool, ring: bool| {
        let source = vectorcraft_trace::Raster::from_fn(600, 600, |x, y| {
            let cross = (100..500).contains(&x) && (262..286).contains(&y) || (320..330).contains(&x) && (100..500).contains(&y);
            // An L from `left` to `right`, its foot from `foot` on.
            let l = |left: u32, stem: u32, right: u32, foot: u32| (left..right).contains(&x) && (266..282).contains(&y) && (x < stem || y >= foot);
            let light = match cut {
                "L" => l(140, 170, 260, 276),
                "bar" => l(140, 260, 260, 266),
                // It reaches into the area, leaves the art by the top and by the right, and the corner between them is dark.
                "corner" => (336..342).contains(&x) && y < 256 || x >= 336 && (250..256).contains(&y),
                _ => false,
            };
            let band = match cut {
                "band" => 100..200,
                "corner" => 100..286,
                _ => 0..0,
            };
            let cross = cross || (320..500).contains(&x) && band.contains(&y);
            let light = light || whole_letter && l(290, 296, 310, 276);
            // A shape with a hole, so that the light pixels are read for letters.
            let in_square = |from: u32, to: u32| (from..to).contains(&x) && (from..to).contains(&y);
            let ring = ring && in_square(400, 430) && !in_square(408, 422);
            // A black shape below the arm, with a white bar from its left end into the area.
            let bar_beside = (100..262).contains(&x) && (312..330).contains(&y);
            let beside = cut == "bar beside" && (100..275).contains(&x) && (296..346).contains(&y) && !bar_beside;
            if cross && !light || ring || beside { [0, 0, 0, 255] } else { [255; 4] }
        });
        letters_around(&source, seen, around, 90_000, true, &mut LeftOut::default()).unwrap().1.across
    };
    for ring in [false, true] {
        for (cut, across) in [("", false), ("L", true), ("bar", false), ("band", false), ("corner", true), ("bar beside", false)] {
            assert_eq!(reported(cut, false, ring), across, "cut: {cut:?}, ring: {ring}");
        }
        for (cut, across) in [("", false), ("bar", true), ("bar beside", false)] {
            assert_eq!(reported(cut, true, ring), across, "beside a letter, cut: {cut:?}, ring: {ring}");
        }
    }
}

/// Black lettering on a white label on black: the black around the label is no letter.
#[test]
fn an_area_inside_a_light_label_on_a_dark_ground_reads_its_dark_letters() {
    let mut s = session();
    let id = lettering(&mut s);
    let page = {
        let d = &s.doc().unwrap().doc;
        let NodeKind::Image(img) = &d.node(id).unwrap().kind else { panic!("an image") };
        vectorcraft_trace::Raster::decode_to_fit(&d.image_blob(img).unwrap().bytes).unwrap()
    };
    let (w, h) = (page.width, page.height);
    let png = vectorcraft_trace::Raster::from_fn(w + 2 * h, 3 * h, |x, y| {
        let on_label = x >= h && y >= h && x < w + h && y < 2 * h;
        let v = if on_label { page.pixel(x - h, y - h)[0] } else { 0 };
        [v, v, v, 255]
    })
    .encode_png();
    s.execute("file.place", &json!({"name": "p.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
    let id = s.doc().unwrap().selection.objects[0];
    let b = image_bounds(&s, id);
    // 10 pixels inside the label.
    let inside = b.height() / f64::from(3 * h) * f64::from(h + 10);
    let r = scan_area(&mut s, id, b.inflate(-inside, -inside));
    assert_eq!(r["shapes"], json!(9), "{r}");
    assert!(sans_matched(&r) >= 5, "{r}");
}

/// An image outside the area is not read, so one without its data does not stop the search.
#[test]
fn an_image_outside_the_area_is_not_read() {
    let mut s = session();
    let id = lettering(&mut s);
    let d = &s.doc().unwrap().doc;
    let b = image_bounds(&s, id);
    let mut missing = (**d).clone();
    missing.images.clear();
    let read = |area: Rect| super::super::retype_pieces_in(&missing, &[id], Some(128), Some(area));
    let beside = Rect::new(b.x1 + 10.0, b.y0, b.x1 + 60.0, b.y1);
    assert!(read(beside).unwrap().0.is_empty());
    assert!(read(b).err().unwrap().to_string().contains("missing"), "the one in the area is");
}

/// Two bars, 40 by 200 pixels, on white, with `clear` columns at the left transparent.
fn two_bars(clear: u32) -> vectorcraft_trace::Raster {
    vectorcraft_trace::Raster::from_fn(400, 300, |x, y| {
        let bar = (50..250).contains(&y) && ((100..140).contains(&x) || (240..280).contains(&x));
        let v = if bar { 0 } else { 255 };
        [v, v, v, if x < clear { 0 } else { 255 }]
    })
}

#[test]
fn an_area_past_the_pixel_limit_is_analyzed_smaller_and_its_letters_stay_in_place() {
    use super::super::image::{LeftOut, letters_around, part_of};
    let source = two_bars(0);
    let all = Rect::new(0.0, 0.0, 400.0, 300.0);
    let max = 120_000 / 9;
    let small = part_of(&source, all, max).unwrap();
    assert!(u64::from(small.width) * u64::from(small.height) <= max, "{} by {}", small.width, small.height);
    let same = part_of(&source, Rect::new(90.0, 40.0, 150.0, 100.0), max).unwrap();
    assert_eq!((same.width, same.height, same.pixel(9, 10), same.pixel(10, 10)), (60, 60, [255; 4], [0, 0, 0, 255]), "a small part is copied");
    let (letters, ..) = letters_around(&source, all, all, max, true, &mut LeftOut::default()).unwrap();
    assert_eq!(letters.len(), 2);
    for (letter, bar) in letters.iter().zip([Rect::new(100.0, 50.0, 140.0, 250.0), Rect::new(240.0, 50.0, 280.0, 250.0)]) {
        let b = letter.bounding_box();
        let off = [b.x0 - bar.x0, b.y0 - bar.y0, b.x1 - bar.x1, b.y1 - bar.y1].map(f64::abs).into_iter().fold(0.0, f64::max);
        assert!(off < 4.0, "{b:?} for {bar:?}");
    }
}

#[test]
fn a_canceled_search_stops_in_each_pass_over_the_pixels() {
    use super::super::image::{clear_rim, ink_apart, part_of};
    use crate::cmd::EngineError;
    let all = Rect::new(0.0, 0.0, 400.0, 300.0);
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    vectorcraft_doc::cancel::scope(&token, None, || {
        assert!(matches!(part_of(&two_bars(0), all, 1000), Err(EngineError::Cancelled)));
        assert!(matches!(ink_apart(&mut two_bars(0), all, &mut false), Err(EngineError::Cancelled)));
        assert!(matches!(clear_rim(&mut two_bars(20), [0, 0, 400, 300], 128, false), Err(EngineError::Cancelled)));
    });
}

fn image_bounds(s: &Session, id: NodeId) -> Rect {
    let NodeKind::Image(img) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("an image") };
    (img.xf * Rect::new(0.0, 0.0, f64::from(img.width), f64::from(img.height)).to_path(0.1)).bounding_box()
}

/// Shapes traced for one area are not taken for another, or for the whole image.
#[test]
fn a_hand_off_is_for_its_area() {
    use super::super::installed::{Ask, Matches};
    let mut s = session();
    let p = json!({"x": 40, "y": 100, "text": "R", "size": 36, "font": "Source Sans 3", "style": "Regular"});
    let text = s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [text]})).unwrap();
    s.execute("object.rasterize", &json!({"ppi": 216, "background": "white", "padding": 4})).unwrap();
    let id = s.doc().unwrap().selection.objects[0];
    let b = image_bounds(&s, id);
    let area = json!([b.x0, b.y0, b.x1, b.y1]);
    let params = json!({"installed": false, "area": area});
    let run = crate::cmd::RetypeRun::prepare(&s, "type.retypeScan", &params).unwrap().unwrap();
    let area = super::area_param(&params).unwrap();
    let mut read = |area| {
        run.search().run().unwrap().hand_in(&mut s);
        super::super::installed::read(&mut s, FontDb::global(), &[id], None, &Ask::Fonts { area }, false)
    };
    assert!(read(None).is_none(), "the whole image is traced again");
    let Some(Matches::Fonts(ranked)) = read(area) else { panic!("the shapes in the area are taken") };
    assert_eq!(ranked.pieces.len(), 1);
}

#[test]
fn a_level_word_and_a_turned_one_do_not_join() {
    let turned = std::f64::consts::FRAC_PI_2;
    // A level n, an o that fits level and turned, and a turned n beside the o.
    let angles = vec![vec![0.0], vec![0.0, turned], vec![turned], vec![]];
    let bounds: Vec<Rect> = [0.0, 80.0, 100.0, 104.0].iter().map(|x| Rect::new(*x, 0.0, x + 10.0, 10.0)).collect();
    let (of, turns) = super::turns(&angles, &bounds);
    assert_eq!(of, vec![0, 1, 1, 1], "the o reads as the letter nearest to it, and so does a shape without a glyph");
    assert_eq!(turns, vec![0.0, turned]);
    // Half a turn is no other direction.
    assert_eq!(super::turns(&[vec![std::f64::consts::PI]], &bounds[..1]).0, vec![0]);
}
