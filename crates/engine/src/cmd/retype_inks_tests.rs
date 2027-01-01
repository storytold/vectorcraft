//! Images with dark and light lettering, built here.

use kurbo::{Affine, BezPath, Point, Rect, Shape as _, Vec2};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, NodeId};
use vectorcraft_text::FontDb;
use vectorcraft_text::retype::{MAX_FACES, MAX_NEAR_KEYS, NearKey, RetypeIndex, near_key};
use vectorcraft_trace::Raster;

use super::super::image::{DEFAULT_TOLERANCE, Ink, MAX_ANCHORS, MAX_PARTS, ink_parts, other_parts, outlines};
use super::super::inks::InCrop;
use super::super::{MAX_PIECES, inks, retype_pieces, retype_pieces_in, touching};
use super::{drawn, lettering, light_lettering, outline_of, outlined, placed_image, session};
use crate::Session;

const BLACK: [u8; 4] = [0, 0, 0, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];
const CLEAR: [u8; 4] = [0, 0, 0, 0];

/// Fills the pixels of `page` that `on` takes with `color`.
fn paint(page: &mut Raster, color: [u8; 4], on: impl Fn(u32, u32) -> bool) {
    let before = page.clone();
    *page = Raster::from_fn(before.width, before.height, |x, y| if on(x, y) { color } else { before.pixel(x, y) });
}

fn within(across: std::ops::Range<u32>, down: std::ops::Range<u32>) -> impl Fn(u32, u32) -> bool {
    move |x, y| across.contains(&x) && down.contains(&y)
}

/// Draws `text` in Source Sans 3 Regular on `page` in `color`, some 95 pixels high, its box from `x`, `y` on.
fn write(s: &mut Session, page: &mut Raster, text: &str, (x, y): (u32, u32), color: [u8; 4]) {
    let g = outlined(s, json!({"x": 40, "y": 100, "text": text, "size": 36}));
    let (png, _) = drawn(&outline_of(s, g), 3.0, 1.0);
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    let ink = Raster::decode_to_fit(&png).unwrap();
    let before = page.clone();
    *page = Raster::from_fn(before.width, before.height, |px, py| {
        let under = before.pixel(px, py);
        if px < x || py < y || px - x >= ink.width || py - y >= ink.height {
            return under;
        }
        let ground = u32::from(ink.pixel(px - x, py - y)[0]);
        std::array::from_fn(|i| ((u32::from(under[i]) * ground + u32::from(color[i]) * (255 - ground)) / 255) as u8)
    });
}

/// A white image with "Type" in black over a black banner with "type" in white.
fn banner(s: &mut Session) -> Raster {
    let mut page = Raster::from_fn(500, 420, |_, _| WHITE);
    paint(&mut page, BLACK, within(60..440, 230..390));
    write(s, &mut page, "Type", (60, 30), BLACK);
    write(s, &mut page, "type", (110, 262), WHITE);
    page
}

/// What `type.retype` makes of `page`, placed and selected.
fn retyped(s: &mut Session, page: &Raster) -> Value {
    placed_image(s, &page.encode_png());
    s.execute("type.retype", &json!({"installed": false})).unwrap()
}

#[test]
fn light_text_on_a_dark_banner_is_read_with_the_dark_text_around_it() {
    let mut s = session();
    let page = banner(&mut s);
    let r = retyped(&mut s, &page);
    assert_eq!(r["texts"], json!(["Type", "type"]), "{r}");
    // The banner stays. The insides of the white p and e are no shapes of their own.
    assert_eq!(r["imageLettersUnmatched"], json!(1), "{r}");
    assert_eq!(r["truncated"], json!(false), "{r}");
}

#[test]
fn dots_and_stems_in_the_other_ink_read_as_letters() {
    let mut s = session();
    let mut page = Raster::from_fn(500, 420, |_, _| WHITE);
    paint(&mut page, BLACK, within(60..440, 230..390));
    write(&mut s, &mut page, "B8", (60, 30), BLACK);
    write(&mut s, &mut page, "iii", (110, 262), WHITE);
    let r = retyped(&mut s, &page);
    assert_eq!(r["texts"], json!(["B8", "iii"]), "{r}");
}

#[test]
fn light_text_on_a_dark_badge_with_a_clear_margin_is_read() {
    let mut s = session();
    let mut page = Raster::from_fn(500, 240, |_, _| CLEAR);
    paint(&mut page, BLACK, within(60..440, 40..200));
    write(&mut s, &mut page, "Type", (110, 72), WHITE);
    let r = retyped(&mut s, &page);
    assert_eq!(r["texts"], json!(["Type"]), "{r}");
    assert_eq!(r["imageLettersUnmatched"], json!(1), "the badge: {r}");
}

#[test]
fn dark_text_on_a_light_label_is_read_with_the_light_text_around_it() {
    let mut s = session();
    let mut page = Raster::from_fn(640, 420, |_, _| BLACK);
    paint(&mut page, WHITE, within(60..420, 220..390));
    write(&mut s, &mut page, "type", (110, 252), BLACK);
    write(&mut s, &mut page, "Type", (60, 40), WHITE);
    let r = retyped(&mut s, &page);
    assert_eq!(r["texts"], json!(["type", "Type"]), "{r}");
    assert_eq!(r["imageLettersUnmatched"], json!(1), "the background: {r}");
}

#[test]
fn the_text_of_each_banner_takes_its_own_color() {
    let mut s = session();
    let mut page = Raster::from_fn(500, 600, |_, _| WHITE);
    paint(&mut page, BLACK, within(60..440, 30..190));
    paint(&mut page, [20, 30, 90, 255], within(60..440, 400..560));
    write(&mut s, &mut page, "type", (110, 62), WHITE);
    write(&mut s, &mut page, "Type", (110, 432), [255, 230, 0, 255]);
    let (img, _) = placed_image(&mut s, &page.encode_png());
    let (pieces, truncated, _) = retype_pieces(&s.doc().unwrap().doc, &[NodeId(img)], Some(128)).unwrap();
    assert!(!truncated);
    let light: Vec<_> = pieces.iter().filter(|pc| pc.other.is_some()).collect();
    assert_eq!(light.len(), 8, "two words");
    for (words, blue) in [(&light[..4], 0.95..=1.0), (&light[4..], 0.0..=0.2)] {
        assert!(words[0].after_barrier, "each word starts a line");
        for pc in words {
            let fill = pc.appearance.fill_paint().color().unwrap().to_rgb();
            assert!(fill[0] >= 0.95 && blue.contains(&fill[2]), "{fill:?}");
        }
    }
}

#[test]
fn the_other_ink_takes_its_color_from_the_letters_with_room() {
    let mut s = session();
    let outline = outlined(&mut s, json!({"x": 40, "y": 100, "text": "T", "size": 36}));
    let mut page = Raster::from_fn(500, 240, |_, _| WHITE);
    paint(&mut page, BLACK, within(60..440, 40..200));
    write(&mut s, &mut page, "T", (110, 72), WHITE);
    write(&mut s, &mut page, "T", (300, 72), [255, 230, 0, 255]);
    let png = page.encode_png();
    let first = NodeId(placed_image(&mut s, &png).0);
    let second = NodeId(placed_image(&mut s, &png).0);
    let mut roots = vec![NodeId(outline); MAX_PIECES - 5];
    roots.extend([first, second]);
    let (pieces, truncated, _) = retype_pieces(&s.doc().unwrap().doc, &roots, Some(128)).unwrap();
    assert!(truncated);
    assert_eq!(pieces.iter().filter(|pc| pc.image == Some(first) && pc.other.is_some()).count(), 2);
    let light: Vec<_> = pieces.iter().filter(|pc| pc.image == Some(second) && pc.other.is_some()).collect();
    assert_eq!(light.len(), 1);
    assert_white(light[0]);
    // The shapes painted after the image take the room of its second letter.
    let mut roots = vec![NodeId(outline); MAX_PIECES - 4];
    roots.extend([first, NodeId(outline), NodeId(outline)]);
    let (pieces, truncated, _) = retype_pieces(&s.doc().unwrap().doc, &roots, Some(128)).unwrap();
    assert!(truncated);
    assert_eq!(pieces.len(), MAX_PIECES);
    let light: Vec<usize> = (0..pieces.len()).filter(|i| pieces[*i].other.is_some()).collect();
    assert_eq!(light, [MAX_PIECES - 3], "the letter with room comes before the shapes after the image");
    assert_white(&pieces[light[0]]);
}

/// Checks that the fill of `pc` is white, and no mix with the yellow of the letter beside it.
fn assert_white(pc: &super::super::Piece) {
    let fill = pc.appearance.fill_paint().color().unwrap().to_rgb();
    assert!(fill[2] >= 0.95, "{fill:?}");
}

#[test]
fn a_letter_the_command_has_no_room_to_read_gives_the_other_ink_no_color() {
    let mut s = session();
    let mut page = Raster::from_fn(500, 240, |_, _| WHITE);
    paint(&mut page, BLACK, within(60..440, 40..200));
    write(&mut s, &mut page, "T", (110, 72), WHITE);
    write(&mut s, &mut page, "T", (300, 72), [255, 230, 0, 255]);
    let (img, _) = placed_image(&mut s, &page.encode_png());
    let d = &s.doc().unwrap().doc;
    let (first, others) = inks::split(retype_pieces(d, &[NodeId(img)], Some(128)).unwrap().0);
    assert_eq!((first.len(), others.len()), (1, 2), "the banner and two letters");
    let db = FontDb::global();
    let search = inks::Search { db, d, first: &first, read: &[false], script: None, tolerance: DEFAULT_TOLERANCE, area: None };
    let faces = || vec![db.face("Source Sans 3", "Regular").unwrap()];
    let read = inks::read(&search, others, inks::Near::left(&[], &[]), touching::Room::new(MAX_PIECES - 1), faces).unwrap();
    assert_eq!((read.pieces.len(), read.limited), (1, true));
    assert_white(&read.pieces[0]);
}

/// How many shapes of a font list Source Sans 3 Regular matches.
fn sans_matched(fonts: &Value) -> u64 {
    let regular = fonts.as_array().unwrap().iter().find(|f| f["family"] == json!("Source Sans 3") && f["style"] == json!("Regular"));
    regular.map_or(0, |f| f["matched"].as_u64().unwrap())
}

#[test]
fn the_letters_in_the_other_ink_are_numbered_before_the_outlines_above_the_image() {
    let mut s = session();
    let page = banner(&mut s);
    let (img, _) = placed_image(&mut s, &page.encode_png());
    let word = outlined(&mut s, json!({"x": 40, "y": 900, "text": "Wxy", "size": 36, "font": "Source Serif 4", "style": "Regular"}));
    let (pieces, ..) = retype_pieces(&s.doc().unwrap().doc, &[NodeId(img), NodeId(word)], Some(128)).unwrap();
    let mut kinds: Vec<_> = pieces.iter().map(|pc| (pc.image.is_some(), pc.other.is_some())).collect();
    kinds.dedup();
    assert_eq!(kinds, [(true, false), (true, true), (false, false)], "the image's inks, then the outlines");
    s.execute("select.set", &json!({"ids": [img, word]})).unwrap();
    let r = s.execute("type.retypeScan", &json!({"count": 96, "installed": false})).unwrap();
    let members = |g: &Value| -> Vec<usize> { g["members"].as_array().unwrap().iter().map(|n| n.as_u64().unwrap() as usize).collect() };
    let groups: Vec<Vec<usize>> = r["groups"].as_array().unwrap().iter().map(members).collect();
    let outlines: Vec<usize> = (pieces.len() - 3..pieces.len()).collect();
    assert!(groups.contains(&outlines), "W, x and y have the last numbers: {r}");
    // The search for similar fonts takes the shapes the numbers are given to.
    let light: Vec<usize> = (0..pieces.len()).filter(|i| pieces[*i].other.is_some()).collect();
    let both = groups.iter().find(|members| members.contains(&light[0])).unwrap_or_else(|| panic!("{r}"));
    assert!(light.len() == 4 && light.iter().all(|i| both.contains(i)), "{light:?}: {r}");
    for numbers in [&outlines, both] {
        let search = super::super::similar::SimilarSearch::prepare_in(&s, None, numbers).unwrap();
        let compared: Vec<NodeId> = search.pieces(FontDb::global()).unwrap().0.iter().map(|pc| pc.id).collect();
        assert_eq!(compared, numbers.iter().map(|i| pieces[*i].id).collect::<Vec<_>>());
    }
}

#[test]
fn a_ground_is_lettered_by_a_letter_and_a_bar_but_not_by_a_letter_and_its_dot() {
    let bar = |x: f64, height: f64| Rect::new(x, 50.0 - height, x + 6.0, 50.0).to_path(0.1);
    let mut bent = bar(20.0, 40.0);
    bent.extend(Rect::new(26.0, 44.0, 40.0, 50.0).to_path(0.1));
    let mut ground = Rect::new(0.0, 0.0, 100.0, 60.0).to_path(0.1);
    ground.extend(Rect::new(10.0, 5.0, 90.0, 55.0).to_path(0.1));
    let lettered = |parts: Vec<BezPath>| inks::has_lettered_ground(parts, vec![ground.clone()]).unwrap();
    // One path with two contours is more than a solid shape.
    assert_eq!(lettered(vec![bent.clone(), bar(60.0, 40.0)]), Some(true));
    assert_eq!(lettered(vec![bent.clone(), bar(60.0, 12.0)]), Some(false), "a dot");
    assert_eq!(lettered(vec![bent]), Some(false), "one letter in its outline");
    assert_eq!(lettered(vec![bar(60.0, 40.0), bar(75.0, 40.0)]), Some(false), "bars alone");
    // The stems and dots of two letters are parts of their own.
    let mut s = session();
    let word = outlined(&mut s, json!({"x": 40, "y": 100, "text": "ii", "size": 36}));
    let word = outline_of(&s, word);
    let parts: Vec<BezPath> = word.subpaths().map(|contour| BezPath::from_vec(contour.to_vec())).collect();
    assert_eq!(parts.len(), 4);
    let around = word.bounding_box().inflate(10.0, 10.0);
    let mut ground = around.inflate(5.0, 5.0).to_path(0.1);
    ground.extend(around.to_path(0.1));
    assert_eq!(inks::has_lettered_ground(parts, vec![ground]).unwrap(), Some(true));
    // A row of more parts than are looked at leaves it open.
    let row: Vec<BezPath> = (0..=MAX_PARTS).map(|i| Affine::translate((10.0 * i as f64, 0.0)) * bar(20.0, 20.0)).collect();
    let around = Rect::new(10.0, 10.0, 10.0 * MAX_PARTS as f64 + 40.0, 70.0);
    let mut ground = around.inflate(5.0, 5.0).to_path(0.1);
    ground.extend(around.to_path(0.1));
    assert_eq!(inks::has_lettered_ground(row, vec![ground]).unwrap(), None);
}

fn stacked_badges(s: &mut Session) -> Raster {
    // The clear space makes up most of the edge of a vertical strip through both badges.
    let mut page = Raster::from_fn(500, 700, |_, _| CLEAR);
    paint(&mut page, BLACK, within(60..440, 30..190));
    paint(&mut page, WHITE, within(60..440, 230..390));
    write(s, &mut page, "type", (110, 62), WHITE);
    write(s, &mut page, "Type", (110, 262), BLACK);
    page
}

#[test]
fn an_area_over_a_dark_and_a_light_badge_reads_the_lettering_of_both() {
    let mut s = session();
    let page = stacked_badges(&mut s);
    let (_, xf) = placed_image(&mut s, &page.encode_png());
    let b = xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(page.width), f64::from(page.height)));
    for params in [json!({"count": 96, "installed": false}), json!({"count": 96, "installed": false, "area": [b.x0, b.y0, b.x1, b.y1]})] {
        let r = s.execute("type.retypeScan", &params).unwrap();
        let of_groups: u64 = r["groups"].as_array().unwrap().iter().map(|g| sans_matched(&g["fonts"])).sum();
        assert_eq!(of_groups, 8, "{params}: {r}");
    }
}

#[test]
fn an_area_over_a_badge_and_a_free_standing_word_of_its_letters_color_reads_both() {
    for (letters, badge) in [(WHITE, BLACK), (BLACK, WHITE)] {
        let mut s = session();
        let clear = [letters[0], letters[1], letters[2], 0];
        let mut page = Raster::from_fn(500, 420, |_, _| clear);
        paint(&mut page, badge, within(60..440, 30..190));
        write(&mut s, &mut page, "type", (110, 62), letters);
        write(&mut s, &mut page, "Type", (110, 262), letters);
        let (img, xf) = placed_image(&mut s, &page.encode_png());
        let all = xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(page.width), f64::from(page.height)));
        let (pieces, ..) = retype_pieces_in(&s.doc().unwrap().doc, &[NodeId(img)], Some(128), Some(all)).unwrap();
        let on_badge = xf.transform_rect_bbox(Rect::new(60.0, 30.0, 440.0, 190.0));
        let on = pieces.iter().filter(|pc| on_badge.contains(pc.path.bounding_box().center())).count();
        assert_eq!((on, pieces.len()), (4, 8), "letters of {letters:?}");
        let r = s.execute("type.retypeScan", &json!({"count": 96, "installed": false, "area": [all.x0, all.y0, all.x1, all.y1]})).unwrap();
        assert!(sans_matched(&r["groups"][0]["fonts"]) > 4, "letters of both words: {r}");
    }
}

/// The numbers a scan of an area gives are those the search for similar fonts takes with that area, and
/// the letters in the image's other ink are among them.
#[test]
fn a_similar_search_of_an_area_takes_the_letters_its_scan_numbered() {
    let mut s = session();
    let page = stacked_badges(&mut s);
    let (img, xf) = placed_image(&mut s, &page.encode_png());
    let b = xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(page.width), f64::from(page.height)));
    let r = s.execute("type.retypeScan", &json!({"count": 96, "installed": false, "area": [b.x0, b.y0, b.x1, b.y1]})).unwrap();
    let members: Vec<usize> = r["groups"][0]["members"].as_array().unwrap().iter().map(|n| n.as_u64().unwrap() as usize).collect();
    let (pieces, ..) = retype_pieces_in(&s.doc().unwrap().doc, &[NodeId(img)], Some(128), Some(b)).unwrap();
    let light = members.iter().filter(|i| pieces[**i].other.is_some()).count();
    assert_eq!(light, 4, "the letters of the light word: {r}");
    let compared = |numbers: &[usize]| -> Vec<BezPath> {
        let search = super::super::similar::SimilarSearch::prepare_in(&s, Some(b), numbers).unwrap();
        search.pieces(FontDb::global()).unwrap().0.into_iter().map(|pc| pc.path).collect()
    };
    let scanned: Vec<BezPath> = members.iter().map(|i| pieces[*i].path.clone()).collect();
    assert_eq!(compared(&members), scanned);
    assert_eq!(compared(&[]), scanned, "without the numbers the light letters that the fonts match are compared too");
}

/// An I shows no lettering by itself. The T beside it does, also from outside the area, and is not listed.
#[test]
fn an_area_over_a_straight_letter_in_the_other_ink_reads_it_by_its_neighbor() {
    let mut s = session();
    let mut page = Raster::from_fn(500, 420, |_, _| WHITE);
    paint(&mut page, BLACK, within(60..440, 230..390));
    write(&mut s, &mut page, "TI", (110, 262), WHITE);
    let (img, xf) = placed_image(&mut s, &page.encode_png());
    let image = xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(page.width), f64::from(page.height)));
    let d = &s.doc().unwrap().doc;
    let light = |area: Rect| -> Vec<(usize, Rect)> {
        let (pieces, ..) = retype_pieces_in(d, &[NodeId(img)], Some(128), Some(area)).unwrap();
        let numbered = pieces.into_iter().enumerate().filter(|(_, pc)| pc.other.is_some());
        let mut boxes: Vec<_> = numbered.map(|(i, pc)| (i, pc.path.bounding_box())).collect();
        boxes.sort_by(|a, b| a.1.x0.total_cmp(&b.1.x0));
        boxes
    };
    let word = light(image);
    assert_eq!(word.len(), 2, "the T and the I");
    let straight = word[1].1;
    let strip = Rect::new(straight.x0 - 1.0, image.y0, straight.x1 + 1.0, image.y1);
    assert!(!strip.contains(word[0].1.center()));
    let taken = light(strip);
    assert_eq!(taken.len(), 2, "the T comes along to tell that the I is a letter");
    let listed = super::super::fonts::listed_pieces(d, &[NodeId(img)], Some(strip)).unwrap();
    let read = super::super::fonts::rank_pieces(FontDb::global(), d, listed, None, false, None, Some(strip)).unwrap();
    let from: Vec<usize> = read.pieces.iter().zip(&read.from).filter(|(pc, _)| pc.other.is_some()).map(|(_, from)| *from).collect();
    assert_eq!(from, [taken[1].0], "the I alone is listed, by its number");
}

/// The letters around an area leave when the command has no room for all, and `places` counts what is left.
#[test]
fn letters_around_an_area_take_no_slot_from_the_letters_in_it() {
    let mut s = session();
    let (img, _) = placed_image(&mut s, &Raster::from_fn(16, 16, |_, _| WHITE).encode_png());
    let n = s.doc().unwrap().doc.node(NodeId(img)).unwrap();
    let area = Rect::new(0.0, 0.0, 10.0, 10.0);
    let at = |x: f64| Rect::new(x, 2.0, x + 2.0, 8.0).to_path(0.1);
    let pieces = |xs: &[f64]| inks::pieces_of(n, None, 0, xs.iter().map(|x| at(*x)), &Appearance::default());
    for (first, area, left, removed) in
        [(MAX_PIECES - 4, Some(area), 2, false), (MAX_PIECES - 3, Some(area), 1, true), (MAX_PIECES - 3, None, 2, false)]
    {
        let (mut others, mut places) = (pieces(&[2.0, 20.0]), [(0, 2)]);
        let (next, did_remove) = inks::with_room(pieces(&[30.0, 4.0]), first, &mut others, &mut places, area);
        assert_eq!((others.len(), places, next.len(), did_remove), (left, [(0, left)], left, removed), "{first} first");
        assert_eq!(next[left - 1].path, at(4.0), "the letter in the area stays");
    }
}

#[test]
fn reading_gives_letters_in_the_area_room_before_earlier_context() {
    let mut s = session();
    let straight = letter_at(&mut s, "I", 36.0, (300.0, 300.0));
    let context = letter_at(&mut s, "T", 36.0, (200.0, 300.0));
    let extra = letter_at(&mut s, "R", 36.0, (100.0, 300.0));
    let later = letter_at(&mut s, "O", 36.0, (500.0, 300.0));
    let (img, _) = placed_image(&mut s, &Raster::from_fn(16, 16, |_, _| WHITE).encode_png());
    let d = &s.doc().unwrap().doc;
    let n = d.node(NodeId(img)).unwrap();
    let mut others = inks::pieces_of(n, None, 0, [straight.clone(), context, extra].into_iter(), &Appearance::default());
    others.extend(inks::pieces_of(n, None, 1, [later.clone()].into_iter(), &Appearance::default()));
    let db = FontDb::global();
    let area = Some(Rect::new(250.0, 250.0, 550.0, 350.0));
    let search = inks::Search { db, d, first: &[], read: &[], script: None, tolerance: 0.0, area };
    let faces = || vec![db.face("Source Sans 3", "Regular").unwrap()];
    let read = inks::read(&search, others, inks::Near::left(&[], &[]), touching::Room::new(MAX_PIECES - 3), faces).unwrap();
    assert!(read.limited);
    assert_eq!(read.from, [0, 3]);
    assert_eq!(read.pieces.iter().map(|pc| &pc.path).collect::<Vec<_>>(), [&straight, &later]);
}

#[test]
fn cutting_gives_a_centered_part_room_before_an_earlier_group_at_the_edge() {
    let mut s = session();
    let across = touching::tests::touching("do", 36.0);
    let b = across.bounding_box();
    let centered = Affine::translate((2.0 * b.width(), 0.0)) * across.clone();
    let area = Rect::new(b.center().x + 1.0, b.y0 - 1.0, centered.bounding_box().x1 + 1.0, b.y1 + 1.0);
    let (img, _) = placed_image(&mut s, &Raster::from_fn(16, 16, |_, _| WHITE).encode_png());
    let d = &s.doc().unwrap().doc;
    let n = d.node(NodeId(img)).unwrap();
    let piece = |group, path| inks::pieces_of(n, None, group, std::iter::once(path), &Appearance::default());
    let mut others = piece(0, across);
    others.extend(piece(1, centered));
    let db = FontDb::global();
    let search = inks::Search { db, d, first: &[], read: &[], script: None, tolerance: DEFAULT_TOLERANCE, area: Some(area) };
    let faces = || vec![db.face("Source Sans 3", "Regular").unwrap()];
    let read = |others, room| inks::read(&search, others, inks::Near::left(&[], &[]), room, faces).unwrap();
    let mut room = touching::Room::new(0);
    room.parts = 1;
    let limited = read(others.clone(), room);
    assert_eq!((limited.limited, limited.split_letters.len(), limited.from), (true, 2, vec![1, 1]));
    let full = read(others, touching::Room::new(0));
    assert_eq!((full.limited, full.split_letters.len(), full.from), (false, 4, vec![0, 1, 1]));
}

#[test]
fn unread_shapes_across_an_area_edge_do_not_outvote_nearby_lettering() {
    let mut s = session();
    let straight = letter_at(&mut s, "I", 36.0, (300.0, 300.0));
    let context = letter_at(&mut s, "T", 36.0, (350.0, 300.0));
    let area = straight.bounding_box().inflate(3.0, 3.0);
    let zigzag = BezPath::from_svg("M0 0H9V4.5H1.5V3H0Z M0 6H9V12H6V9H0Z").unwrap();
    let mut paths = vec![straight.clone(), context];
    paths.extend([0.0, 5.0, 10.0].map(|dy| Affine::translate((area.x0 - 8.0, area.y0 + dy)) * zigzag.clone()));
    let paths = inks::in_area(paths, area);
    assert_eq!(paths.len(), 5);
    let (img, _) = placed_image(&mut s, &Raster::from_fn(16, 16, |_, _| WHITE).encode_png());
    let d = &s.doc().unwrap().doc;
    let n = d.node(NodeId(img)).unwrap();
    let others = inks::pieces_of(n, None, 0, paths.into_iter(), &Appearance::default());
    let db = FontDb::global();
    let search = inks::Search { db, d, first: &[], read: &[], script: None, tolerance: 0.0, area: Some(area) };
    let faces = || vec![db.face("Source Sans 3", "Regular").unwrap()];
    let read = inks::read(&search, others, inks::Near::left(&[], &[]), touching::Room::new(0), faces).unwrap();
    assert_eq!(read.from, [0]);
    assert_eq!(read.pieces[0].path, straight);
}

/// The middle of the part that the d and the o join in lies outside the area. They tell that the I is a letter,
/// and only the d is listed, when the area reaches past its middle.
#[test]
fn touching_letters_outside_an_area_tell_that_a_straight_letter_in_it_is_lettering() {
    let mut s = session();
    let straight = touching::tests::touching("I", 36.0);
    let joined = touching::tests::touching("do", 36.0);
    assert!(inks::is_solid_shape(&straight));
    let off = straight.bounding_box().x1 + 4.0 - joined.bounding_box().x0;
    let joined = Affine::translate((off, 0.0)) * joined;
    let around = joined.bounding_box();
    let narrow = straight.bounding_box().inflate(2.0, 2.0);
    // The middle of the d is about a quarter of the way through the part.
    let past_the_d = Rect { x1: around.x0 + 0.4 * around.width(), ..narrow };
    let (img, _) = placed_image(&mut s, &Raster::from_fn(16, 16, |_, _| WHITE).encode_png());
    let d = &s.doc().unwrap().doc;
    let n = d.node(NodeId(img)).unwrap();
    let db = FontDb::global();
    let faces = || vec![db.face("Source Sans 3", "Regular").unwrap()];
    let read = |area: Rect, paths: Vec<BezPath>| {
        let search = inks::Search { db, d, first: &[], read: &[], script: None, tolerance: DEFAULT_TOLERANCE, area: Some(area) };
        let pieces = inks::pieces_of(n, None, 0, paths.into_iter(), &Appearance::default());
        inks::read(&search, pieces, inks::Near::left(&[], &[]), touching::Room::new(0), faces).unwrap()
    };
    assert_eq!(read(narrow, vec![straight.clone()]).from.len(), 0, "an I alone shows no lettering");
    for (area, from) in [(narrow, vec![0]), (past_the_d, vec![0, 1])] {
        assert!(!area.contains(around.center()));
        let both = read(area, vec![straight.clone(), joined.clone()]);
        assert_eq!(both.from, from, "{area:?}");
        assert_eq!(both.pieces[0].path, straight);
    }
    // Shapes across the edge that are no letters leave a letter in the area listed.
    let letter = touching::tests::touching("d", 36.0);
    let b = letter.bounding_box();
    let zigzag = |y: f64| Affine::translate((b.x0 - 11.0, y)) * BezPath::from_svg("M0 0H9V4.5H1.5V3H0Z M0 6H9V12H6V9H0Z").unwrap();
    let shapes = vec![letter.clone(), zigzag(b.y0), zigzag(b.y0 + 13.0)];
    let area = b.inflate(3.0, 3.0);
    assert_eq!(inks::in_area(shapes.clone(), area).len(), 3, "both shapes reach into the area");
    let one = read(area, shapes);
    assert_eq!((one.from, &one.pieces[0].path), (vec![0], &letter));
}

/// The letters in the area come first, so that a limit drops those around them before it drops any of them.
#[test]
fn a_long_row_around_a_straight_letter_brings_its_closest_letters_along() {
    let bent = |x: f64| Affine::translate((x, 0.0)) * BezPath::from_svg("M0 0H8V32H24V40H0Z").unwrap();
    let straight = Rect::new(3000.0, 0.0, 3008.0, 40.0).to_path(0.1);
    let mut group: Vec<BezPath> = (0..60).map(|i| bent(f64::from(i) * 40.0)).collect();
    group.push(straight.clone());
    let read = inks::in_area(group.clone(), Rect::new(2990.0, -10.0, 3020.0, 50.0));
    assert!(read.len() > 1 && read.len() < group.len(), "{} of {}", read.len(), group.len());
    assert_eq!(read[..2], [straight, bent(59.0 * 40.0)]);
    // With a letter that is more than a solid shape in the area, only what is in the area is read.
    let read = inks::in_area(group.clone(), Rect::new(2350.0, -10.0, 3020.0, 50.0));
    assert_eq!(read.len(), 2);
    // A letter that reaches into the area comes after those in it, as it may be touching letters.
    let read = inks::in_area(group, Rect::new(2335.0, -10.0, 3020.0, 50.0));
    assert_eq!((read.len(), &read[2]), (3, &bent(58.0 * 40.0)));
}

#[test]
fn a_narrow_area_through_two_badges_reads_both_inks() {
    let mut s = session();
    let page = stacked_badges(&mut s);
    let (img, xf) = placed_image(&mut s, &page.encode_png());
    // The strip crosses the t and T. The rest of each word lies in the crop margin.
    let strip = xf.transform_rect_bbox(Rect::new(115.0, 0.0, 140.0, f64::from(page.height)));
    let (pieces, ..) = retype_pieces_in(&s.doc().unwrap().doc, &[NodeId(img)], Some(128), Some(strip)).unwrap();
    let in_badge = |top, bottom, other| {
        let badge = xf.transform_rect_bbox(Rect::new(60.0, top, 440.0, bottom));
        let middle = |p: &super::super::Piece| p.path.bounding_box().center();
        pieces.iter().filter(|p| p.other.is_some() == other && badge.contains(middle(p)) && strip.contains(middle(p))).count()
    };
    assert_eq!(in_badge(30.0, 190.0, true), 1, "the light t");
    assert_eq!(in_badge(230.0, 390.0, false), 1, "the dark T");
}

#[test]
fn fonts_and_scans_match_the_letters_in_both_inks() {
    let mut s = session();
    let page = banner(&mut s);
    let (_, xf) = placed_image(&mut s, &page.encode_png());
    let r = s.execute("type.retypeFonts", &json!({"count": 96, "installed": false})).unwrap();
    assert_eq!(sans_matched(&r["fonts"]), 8, "{r}");
    let b = xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(page.width), f64::from(page.height)));
    for params in [json!({"count": 96, "installed": false}), json!({"count": 96, "installed": false, "area": [b.x0, b.y0, b.x1, b.y1]})] {
        let r = s.execute("type.retypeScan", &params).unwrap();
        let of_groups: u64 = r["groups"].as_array().unwrap().iter().map(|g| sans_matched(&g["fonts"])).sum();
        assert_eq!(of_groups, 8, "{params}: {r}");
    }
}

/// Light pixels that a colorized image leaves clear show no lettering, in an area of it either.
#[test]
fn light_pixels_left_clear_on_the_canvas_hold_no_letters() {
    let mut s = session();
    let page = banner(&mut s);
    let (img, xf) = placed_image(&mut s, &page.encode_png());
    let whole = xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(page.width), f64::from(page.height)));
    for (opaque, light) in [(true, 4), (false, 0)] {
        s.edit("test", |d, _| {
            let mut extras = d.node_mut(NodeId(img)).unwrap().extras_mut();
            extras.colorize = Some(Box::new(Paint::solid(Color::rgb8(20, 40, 200))));
            extras.colorize_opaque = opaque;
            Ok(())
        })
        .unwrap();
        for area in [None, Some(whole)] {
            let (pieces, ..) = retype_pieces_in(&s.doc().unwrap().doc, &[NodeId(img)], Some(128), area).unwrap();
            assert_eq!(pieces.iter().filter(|pc| pc.other.is_some()).count(), light, "opaque: {opaque}, area: {area:?}");
        }
    }
}

/// Draws two uneven three-lobed shapes in white on the banner of [`banner`].
fn draw_lobes(page: &mut Raster) {
    for left in [170.0, 330.0] {
        paint(page, WHITE, |x, y| {
            let (dx, dy) = (f64::from(x) - left, f64::from(y) - 310.0);
            let turn = dy.atan2(dx);
            dx.hypot(dy) < 40.0 * (1.0 + 0.3 * (3.0 * turn).cos() + 0.2 * (2.0 * turn).sin())
        });
    }
}

#[test]
fn a_panel_with_a_drawing_on_it_gives_no_text() {
    let mut s = session();
    let mut page = Raster::from_fn(500, 420, |_, _| WHITE);
    paint(&mut page, BLACK, within(60..440, 230..390));
    write(&mut s, &mut page, "Type", (60, 30), BLACK);
    draw_lobes(&mut page);
    let r = retyped(&mut s, &page);
    assert_eq!(r["texts"], json!(["Type"]), "{r}");
    assert_eq!(r["imageLettersUnmatched"], json!(1), "the panel: {r}");
}

/// A search for similar fonts without members compares the light word on a banner, in a marquee too,
/// and leaves out the insides of its letters and shapes on a panel that are no letters.
#[test]
fn a_similar_font_search_compares_the_letters_in_the_other_ink() {
    use super::super::similar::SimilarSearch;
    let mut s = session();
    let mut page = banner(&mut s);
    let (_, xf) = placed_image(&mut s, &page.encode_png());
    let all = xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(page.width), f64::from(page.height)));
    // The pieces compared in the other ink, and those in the first.
    let compared = |s: &Session, area| {
        let (pieces, _) = SimilarSearch::prepare_in(s, area, &[]).unwrap().pieces(FontDb::global()).unwrap();
        let other = pieces.iter().filter(|pc| pc.other.is_some()).count();
        (other, pieces.len() - other)
    };
    assert_eq!(compared(&s, None), (4, 5), "the light word, then the dark word and the banner");
    assert_eq!(compared(&s, Some(all)).0, 4, "one word in the other ink of the marquee");
    // A drawing instead of the light word.
    paint(&mut page, BLACK, within(60..440, 230..390));
    draw_lobes(&mut page);
    placed_image(&mut s, &page.encode_png());
    assert_eq!(compared(&s, None), (0, 5), "the drawing is no lettering");
}

/// A marquee over a banner and the middle of two united outlined letters, but not over the middle of
/// either: the search for similar fonts takes their outline, as it does with no light word there.
#[test]
fn a_similar_font_search_takes_an_outline_whose_letters_lie_beside_the_marquee() {
    use super::super::similar::SimilarSearch;
    let mut s = session();
    let page = banner(&mut s);
    let (image, xf) = placed_image(&mut s, &page.encode_png());
    let area = xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(page.width), f64::from(page.height)));
    let two = touching::tests::touching("do", 36.0);
    let ink = two.bounding_box();
    let two = Affine::translate(area.center().to_vec2())
        * Affine::scale(5.0 * area.width() / ink.width())
        * Affine::translate(-ink.center().to_vec2())
        * two;
    let id = s.execute("path.create", &json!({"d": two.to_svg()})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [image, id]})).unwrap();
    let corners = json!([area.x0, area.y0, area.x1, area.y1]);
    let scan = s.execute("type.retypeScan", &json!({"installed": false, "area": corners})).unwrap();
    let (pieces, _) = SimilarSearch::prepare_in(&s, Some(area), &[]).unwrap().pieces(FontDb::global()).unwrap();
    let traced = pieces.iter().filter(|pc| pc.image.is_some()).count();
    assert_eq!(scan["shapes"], json!(traced), "the outline's letters are not in the marquee: {scan}");
    assert_eq!(pieces.iter().filter(|pc| pc.other.is_some()).count(), 4, "the light word");
    assert_eq!(pieces.iter().filter(|pc| pc.id == NodeId(id)).count(), 1, "the outline of the two letters");
}

#[test]
fn an_image_with_one_ink_has_no_letters_in_the_other() {
    let mut s = session();
    let dark = lettering(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36}), 3.0).0;
    let light = light_lettering(&mut s);
    for img in [dark, light] {
        let (pieces, truncated, _) = retype_pieces(&s.doc().unwrap().doc, &[NodeId(img)], Some(128)).unwrap();
        assert_eq!(pieces.len(), 4, "T, y, p and e");
        assert_eq!(pieces.iter().filter(|pc| pc.other.is_some()).count(), 0);
        assert!(!truncated);
        s.execute("select.set", &json!({"ids": [img]})).unwrap();
        let r = s.execute("type.retype", &json!({"installed": false})).unwrap();
        assert_eq!(r["texts"], json!(["Type"]), "{r}");
        assert_eq!(r["imageLettersUnmatched"], json!(0), "{r}");
    }
}

/// One heavy letter with two counters that covers more than half of the image.
#[test]
fn a_heavy_letter_is_a_letter_in_either_ink_and_its_counters_are_none() {
    let letter = |x: u32, y: u32| within(6..94, 6..94)(x, y) && !within(25..75, 22..42)(x, y) && !within(25..75, 58..78)(x, y);
    for (ink, ground, others) in [(BLACK, WHITE, vec![]), (WHITE, BLACK, vec![1])] {
        let raster = Raster::from_fn(100, 100, |x, y| if letter(x, y) { ink } else { ground });
        // So much light ink is taken for the ground, and the dark ink is read first.
        let (parts, first) = ink_parts(&raster, 128, true).unwrap();
        assert_eq!(first, Ink::dark(128));
        let parts = outlines(parts);
        let keep = |_| InCrop::WHOLE;
        let found = inks::letters(&raster, first, &parts, keep).unwrap();
        let traced = outlines(other_parts(&raster, first, MAX_ANCHORS).unwrap().unwrap());
        let reused = inks::letters_from_outlines(&raster, first, &parts, traced, keep).unwrap();
        assert_eq!(found.groups.iter().map(Vec::len).collect::<Vec<_>>(), others, "{ink:?} on {ground:?}");
        assert!(!found.limited);
        assert_eq!(reused.groups, found.groups);
        assert_eq!((reused.limited, reused.goes_on), (found.limited, found.goes_on));
    }
}

#[test]
fn a_solid_shape_fills_its_convex_hull() {
    let disc = kurbo::Circle::new((50.0, 50.0), 20.0).to_path(0.01);
    let bar = Rect::new(0.0, 0.0, 4.0, 90.0).to_path(0.01);
    let mut ring = disc.clone();
    ring.extend(kurbo::Circle::new((50.0, 50.0), 10.0).to_path(0.01));
    let corner = BezPath::from_svg("M0 0H60V20H20V60H0Z").unwrap();
    assert_eq!([&disc, &bar, &ring, &corner].map(inks::is_solid_shape), [true, true, false, false]);
}

#[test]
fn a_search_for_the_parts_around_letters_that_hits_its_limit_is_reported() {
    let letter = |x: u32, y: u32| within(20..26, 10..48)(x, y) || within(20..44, 42..48)(x, y);
    let raster = Raster::from_fn(60, 60, |x, y| if letter(x, y) { WHITE } else { BLACK });
    let (parts, first) = ink_parts(&raster, 128, false).unwrap();
    assert_eq!(first, Ink::dark(128));
    let first_parts = outlines(parts);
    // The scanned area ends at `side`.
    let read = |work, side: f64| {
        let keep = |b: Rect| InCrop { across: b.x0 < side && b.x1 > side, ..InCrop::WHOLE };
        inks::letters_within(&raster, first, &first_parts, keep, work).unwrap()
    };
    // The side at 30 cuts the letter, and the one at 52 only the black around it.
    for (side, across) in [(30.0, true), (52.0, false)] {
        let whole = read(usize::MAX, side);
        assert_eq!((whole.groups.len(), whole.limited, whole.across), (1, false, across), "{side}");
        let cut = read(0, side);
        assert_eq!((cut.groups.len(), cut.limited, cut.across), (0, true, across), "{side}");
    }
}

/// The outline of `text`, `size` points high, with the middle of its box at `at`.
fn letter_at(s: &mut Session, text: &str, size: f64, at: (f64, f64)) -> BezPath {
    let g = outlined(s, json!({"x": 40, "y": 100, "text": text, "size": size, "font": "Source Sans 3", "style": "Regular"}));
    let path = outline_of(s, g);
    Affine::translate(Point::from(at) - path.bounding_box().center()) * path
}

/// What is read of `others`, one group of the other ink, beside `first` in the first ink, each with
/// whether it matches a glyph. Only exact outlines of Source Sans 3 Regular match.
fn settled(s: &mut Session, first: &[(&BezPath, bool)], others: &[&BezPath]) -> inks::OtherInk {
    let (img, _) = placed_image(s, &Raster::from_fn(16, 16, |_, _| WHITE).encode_png());
    let d = &s.doc().unwrap().doc;
    let n = d.node(NodeId(img)).unwrap();
    let pieces = |paths: Vec<BezPath>| inks::pieces_of(n, None, 0, paths.into_iter(), &Appearance::default());
    let mut around = pieces(first.iter().map(|(path, _)| (*path).clone()).collect());
    for pc in &mut around {
        pc.other = None;
    }
    let read: Vec<bool> = first.iter().map(|(_, read)| *read).collect();
    let db = FontDb::global();
    let search = inks::Search { db, d, first: &around, read: &read, script: None, tolerance: 0.0, area: None };
    let faces = || vec![db.face("Source Sans 3", "Regular").unwrap()];
    let others = pieces(others.iter().map(|path| (*path).clone()).collect());
    inks::read(&search, others, inks::Near::left(&[], &[]), touching::Room::new(0), faces).unwrap()
}

#[test]
fn nothing_else_is_read_inside_a_matched_letter_of_the_first_ink() {
    let mut s = session();
    let around = letter_at(&mut s, "O", 144.0, (300.0, 300.0));
    let inside = letter_at(&mut s, "T", 36.0, (300.0, 300.0));
    assert!(!inks::is_solid_shape(&inside));
    assert_eq!(settled(&mut s, &[(&around, true)], &[&inside]).pieces.len(), 0);
    assert_eq!(settled(&mut s, &[(&around, false)], &[&inside]).pieces.len(), 1, "the shape around it is no letter");
    // A badge in the letter holds lettering of its own.
    let badge = Rect::new(280.0, 280.0, 320.0, 320.0).to_path(0.1);
    assert_eq!(settled(&mut s, &[(&around, true), (&badge, false)], &[&inside]).pieces.len(), 1);
}

#[test]
fn a_matched_letter_inside_one_of_the_other_ink_is_read_instead_of_it() {
    let mut s = session();
    let around = letter_at(&mut s, "O", 144.0, (300.0, 300.0));
    let inside = letter_at(&mut s, "T", 36.0, (300.0, 300.0));
    let r = settled(&mut s, &[(&inside, true)], &[&around]);
    assert_eq!((r.pieces.len(), r.hidden.len()), (0, 0));
    let r = settled(&mut s, &[(&inside, false)], &[&around]);
    assert_eq!((r.pieces.len(), r.hidden.len()), (1, 0), "the shape in it is no letter");
    // A solid shape in it is its counter, whether or not it matches a glyph.
    let counter = Rect::new(290.0, 270.0, 310.0, 330.0).to_path(0.1);
    for read in [false, true] {
        let r = settled(&mut s, &[(&counter, read)], &[&around]);
        assert_eq!((r.pieces.len(), r.hidden.contains(&0)), (1, true), "matched: {read}");
    }
}

/// A shape that is no glyph, its box from `x` on.
fn odd_shape(x: f64) -> BezPath {
    Affine::translate((x, 300.0)) * BezPath::from_svg("M0 0L50 10L20 20L60 50L10 40Z").unwrap()
}

#[test]
fn a_group_is_read_when_half_of_its_letters_match() {
    let mut s = session();
    let letter = letter_at(&mut s, "T", 36.0, (300.0, 300.0));
    let (one, two) = (odd_shape(400.0), odd_shape(500.0));
    let half = settled(&mut s, &[], &[&letter, &one]);
    assert_eq!(half.from, [0, 1]);
    assert!(half.found[1].is_empty(), "no glyph has the shape");
    assert_eq!(settled(&mut s, &[], &[&letter, &one, &two]).pieces.len(), 0, "one of three matches");
}

#[test]
fn a_group_of_bars_or_signs_alone_is_not_read() {
    let mut s = session();
    let letter = letter_at(&mut s, "T", 36.0, (300.0, 300.0));
    let odd = odd_shape(400.0);
    for (text, solid) in [("I", true), ("&", false)] {
        let sign = letter_at(&mut s, text, 36.0, (200.0, 300.0));
        assert_eq!(inks::is_solid_shape(&sign), solid);
        // Beside a letter it is read, so it does match a glyph.
        let beside = settled(&mut s, &[], &[&sign, &letter]);
        assert_eq!(beside.from, [0, 1]);
        assert!(beside.found[0].iter().flatten().any(|m| text.contains(m.ch)), "{text}");
        for others in [vec![&sign], vec![&sign, &odd]] {
            assert_eq!(settled(&mut s, &[], &others).pieces.len(), 0, "{text} and {} more", others.len() - 1);
        }
    }
}

/// The anchors of the first ink leave none for the other, which is then reported and not traced.
#[test]
fn both_inks_share_the_anchors_of_one_image() {
    let mut first = Rect::new(2.0, 2.0, 6.0, 6.0).to_path(0.1);
    first.move_to((10.0, 10.0));
    for k in 0..MAX_ANCHORS {
        first.line_to((10.0 + (k % 7) as f64, 10.0));
    }
    first.close_path();
    let raster = Raster::from_fn(40, 40, |_, _| WHITE);
    let found = inks::letters(&raster, Ink::dark(128), &[first], |_| InCrop::WHOLE).unwrap();
    assert!(found.limited && found.groups.is_empty());
}

#[test]
fn already_traced_ink_obeys_the_shared_anchor_limit_and_skip_rule() {
    let first = Rect::new(2.0, 2.0, 6.0, 6.0).to_path(0.1);
    let mut other = BezPath::new();
    other.move_to((10.0, 10.0));
    for k in 1..MAX_ANCHORS {
        other.line_to((10.0 + (k % 7) as f64, 10.0));
    }
    let ink = Ink::dark(128);
    let keep = |_| InCrop::WHOLE;
    let opaque = Raster::from_fn(40, 40, |_, _| WHITE);
    let clear = Raster::from_fn(40, 40, |_, _| CLEAR);
    let first = [first];
    let skipped = inks::letters_from_outlines(&opaque, ink, &first, vec![other.clone()], keep).unwrap();
    assert!(skipped.groups.is_empty() && !skipped.limited);
    let limited = inks::letters_from_outlines(&clear, ink, &first, vec![other], keep).unwrap();
    assert!(limited.groups.is_empty() && limited.limited);
}

#[test]
fn a_wider_crop_that_hits_the_other_ink_limit_keeps_the_earlier_groups() {
    let letter = Rect::new(2.0, 2.0, 6.0, 6.0).to_path(0.1);
    let limited = || inks::Groups { limited: true, ..inks::Groups::default() };
    for goes_on in [false, true] {
        let mut groups = inks::Groups::default();
        groups.keep_round(limited(), true);
        assert!(groups.limited);
        groups.keep_round(inks::Groups { groups: vec![vec![letter.clone()]], goes_on, ..inks::Groups::default() }, false);
        groups.keep_round(limited(), false);
        assert_eq!(groups.groups, vec![vec![letter.clone()]]);
        assert_eq!(groups.limited, goes_on);
    }
}

/// An L 8 pixels high and one 5 pixels high beside it, on one banner: the higher one shows that both are lettering.
#[test]
fn a_low_letter_across_the_side_of_an_area_is_told_by_the_letters_beside_it() {
    let l = |x: f64, height: f64| {
        let (top, foot) = (30.0 - height, 28.5);
        BezPath::from_svg(&format!("M{x} {top}H{}V{foot}H{}V30H{x}Z", x + 1.5, x + 5.0)).unwrap()
    };
    let (high, low) = (l(20.0, 8.0), l(27.0, 5.0));
    let mut banner = Rect::new(5.0, 5.0, 55.0, 55.0).to_path(0.1);
    banner.extend(high.iter().chain(low.iter()));
    let raster = Raster::from_fn(60, 60, |_, _| WHITE);
    let across = |others: Vec<BezPath>| {
        let keep = |b: Rect| InCrop { across: b.x0 < 30.0 && b.x1 > 30.0, ..InCrop::WHOLE };
        let found = inks::letters_from_outlines(&raster, Ink::dark(128), &[banner.clone()], others, keep).unwrap();
        (found.groups.iter().map(Vec::len).collect::<Vec<_>>(), found.across)
    };
    assert_eq!(across(vec![high, low.clone()]), (vec![2], true));
    assert_eq!(across(vec![low]), (vec![], false), "a low shape alone is no lettering");
    let speck = Rect::new(29.5, 10.0, 30.5, 11.0).to_path(0.1);
    assert_eq!(across(vec![l(8.0, 8.0), speck]), (vec![1], false), "a speck away from the letters");
}

/// The side of the area passes between the dot of an i and its stem, or cuts only the banner below them.
#[test]
fn a_letter_whose_parts_lie_on_both_sides_of_the_side_of_an_area_is_across_it() {
    let (dot, stem) = (Rect::new(20.0, 10.0, 24.0, 14.0).to_path(0.1), Rect::new(20.0, 18.0, 24.0, 34.0).to_path(0.1));
    let mut banner = Rect::new(5.0, 5.0, 55.0, 55.0).to_path(0.1);
    banner.extend(dot.iter().chain(stem.iter()));
    let raster = Raster::from_fn(60, 60, |_, _| WHITE);
    for (side, across) in [(16.0, true), (40.0, false)] {
        let keep = |b: Rect| InCrop { across: b.y0 < side && b.y1 > side, ..InCrop::WHOLE };
        let found = inks::letters_from_outlines(&raster, Ink::dark(128), &[banner.clone()], vec![dot.clone(), stem.clone()], keep).unwrap();
        assert_eq!((found.groups.iter().map(Vec::len).collect::<Vec<_>>(), found.across), (vec![1], across), "{side}");
    }
}

/// Squares on one banner, with the side of the area through the first one or between the first two. More of them than are
/// grouped may hide a letter there when one of them lies across the side. A group that is grouped shows that it has none.
#[test]
fn a_group_too_large_to_look_through_across_the_side_of_an_area_is_reported() {
    let square = |i: usize| (Rect::new(10.0, 10.0, 17.0, 17.0) + Vec2::new(20.0 * i as f64, 0.0)).to_path(0.1);
    let mut banner = Rect::new(5.0, 5.0, 20.0 * (MAX_PARTS + 2) as f64, 22.0).to_path(0.1);
    banner.extend(square(0).iter());
    let raster = Raster::from_fn(8, 8, |_, _| WHITE);
    // The banner takes one of the places for parts, so `MAX_PARTS` squares are not read but still looked through.
    for (count, side, across) in [(100, 12.0, false), (MAX_PARTS, 12.0, false), (MAX_PARTS + 1, 12.0, true), (MAX_PARTS + 1, 20.0, false)] {
        let squares: Vec<BezPath> = (0..count).map(square).collect();
        let keep = |b: Rect| InCrop { across: b.x0 < side && b.x1 > side, ..InCrop::WHOLE };
        let found = inks::letters_from_outlines(&raster, Ink::dark(128), &[banner.clone()], squares, keep).unwrap();
        assert_eq!((found.groups.len(), found.across), (0, across), "{count} squares, side at {side}");
    }
}

/// An L that touches the edge of the crop and lies across a side of the area. Among clear pixels it may be a light
/// letter. In an opaque image it is the paper.
#[test]
fn a_light_letter_on_no_ground_at_the_edge_of_a_crop_is_reported_among_clear_pixels() {
    let letter = BezPath::from_svg("M0 10H3V27H12V30H0Z").unwrap();
    let mut ring = Rect::new(30.0, 30.0, 50.0, 50.0).to_path(0.1);
    ring.extend(Rect::new(35.0, 35.0, 45.0, 45.0).to_path(0.1).iter());
    let bar = Rect::new(0.0, 10.0, 3.0, 30.0).to_path(0.1);
    // White paper with a clear hole. It covers a corner of the crop.
    let mut paper = Rect::new(0.0, 0.0, 58.0, 58.0).to_path(0.1);
    paper.extend(Rect::new(8.0, 8.0, 16.0, 16.0).to_path(0.1).iter());
    // `cut`: the letter goes on past the crop, as one across the sides of the area and of its margin does.
    for cut in [false, true] {
        let keep = |b: Rect| InCrop { whole: !cut || b.x0 >= 1.0, goes_on: cut && b.x0 < 1.0, across: b.x0 < 1.0, ..InCrop::WHOLE };
        for (ground, part, across) in [(CLEAR, &letter, true), (CLEAR, &bar, false), (CLEAR, &paper, false), (WHITE, &letter, false)] {
            let raster = Raster::from_fn(60, 60, |_, _| ground);
            let found = inks::letters_from_outlines(&raster, Ink::dark(128), &[ring.clone()], vec![part.clone()], keep).unwrap();
            assert_eq!((found.groups.len(), found.across), (0, across), "{ground:?}, cut {cut}: {part:?}");
        }
    }
}

/// The groups of a wider crop have the letter that lies across the side of the area, unlike those of the area alone.
/// Wider crops that hit a limit do not take the place of the letters that were read.
#[test]
fn a_letter_cut_off_from_the_groups_of_the_area_alone_is_reported() {
    let letter = Rect::new(2.0, 2.0, 6.0, 6.0).to_path(0.1);
    for (alone, across, truncated) in [(true, true, true), (true, false, false), (false, true, false)] {
        let mut groups = inks::Groups { groups: vec![vec![letter.clone()]], alone, ..inks::Groups::default() };
        for round in 1..3 {
            groups.keep_round(inks::Groups { limited: true, across, ..inks::Groups::default() }, false);
            assert_eq!((groups.groups.len(), groups.truncated()), (1, truncated), "alone: {alone}, across: {across}, round {round}");
        }
    }
}

/// The margin tells whether a letter lies across the side of an area traced alone, unless a limit left letters out of it.
#[test]
fn a_margin_that_hit_a_limit_keeps_what_the_area_alone_shows_of_a_letter_across_its_side() {
    for (alone, margin, limited, across) in
        [(true, false, true, true), (true, false, false, false), (false, false, true, false), (false, true, true, true), (false, true, false, true)]
    {
        let mut groups = inks::Groups { alone: true, across: alone, ..inks::Groups::default() };
        groups.take_across(&inks::Groups { across: margin, limited, ..inks::Groups::default() });
        assert_eq!(groups.truncated(), across, "alone: {alone}, margin: {margin}, limited: {limited}");
    }
}

#[test]
fn a_wider_crop_swaps_inks_only_when_the_assigned_tones_differ() {
    for light in [false, true] {
        let groups = inks::Groups { light: Some(light), ..inks::Groups::default() };
        assert!(groups.swaps_tone(Some(!light)));
        assert!(!groups.swaps_tone(Some(light)));
        assert!(!groups.swaps_tone(None));
        assert!(!inks::Groups::default().swaps_tone(Some(light)));
    }
}

#[test]
fn a_free_standing_letter_at_an_internal_crop_edge_asks_for_more_pixels() {
    let make = |width| Raster::from_fn(width, 60, |x, y| if within(18..24, 10..48)(x, y) || within(18..42, 42..48)(x, y) { WHITE } else { CLEAR });
    let first = Ink::dark(128);
    let clipped = inks::letters(&make(32), first, &[], |b| InCrop { whole: b.x1 < 31.0, goes_on: b.x1 >= 31.0, ..InCrop::WHOLE }).unwrap();
    assert!(clipped.goes_on && clipped.groups.is_empty());
    let same_edge_at_image_end = inks::letters(&make(32), first, &[], |_| InCrop::WHOLE).unwrap();
    assert!(!same_edge_at_image_end.goes_on && same_edge_at_image_end.groups.is_empty());
    let wider = inks::letters(&make(60), first, &[], |_| InCrop::WHOLE).unwrap();
    assert!(!wider.goes_on);
    assert_eq!(wider.groups.iter().map(Vec::len).collect::<Vec<_>>(), [1]);
}

fn near_with_used(used: usize, indexes: &[RetypeIndex]) -> inks::Near {
    let keys: Vec<_> = (0..used).map(|i| NearKey { contours: 0, compact: i as f64 }).collect();
    inks::Near::left(&keys, indexes)
}

#[test]
fn both_inks_share_the_letters_and_the_comparisons_of_one_command() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "T", "size": 36}));
    let letter = outline_of(&s, g);
    let (img, _) = lettering(&mut s, json!({"x": 40, "y": 100, "text": "Type", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    let d = &s.doc().unwrap().doc;
    let n = d.node(NodeId(img)).unwrap();
    let pieces = |count: usize| inks::pieces_of(n, None, 0, std::iter::repeat_n(letter.clone(), count), &Appearance::default());
    for (count, cut) in [(1, false), (2, true)] {
        let mut all = pieces(MAX_PIECES - 1);
        assert_eq!(inks::add(&mut all, pieces(count), &[], 5000), cut);
        assert_eq!(all.len(), MAX_PIECES);
        assert_eq!(all[MAX_PIECES - 1].id, NodeId(5000));
    }
    let db = FontDb::global();
    let search = inks::Search { db, d, first: &[], read: &[], script: None, tolerance: DEFAULT_TOLERANCE, area: None };
    let read = |keys: usize, taken: usize| {
        let faces = || vec![db.face("Source Sans 3", "Regular").unwrap()];
        inks::read(&search, pieces(1), near_with_used(keys, &[]), touching::Room::new(taken), faces).unwrap()
    };
    let whole = read(0, 0);
    assert_eq!((whole.pieces.len(), whole.limited), (1, false));
    let no_keys = read(MAX_NEAR_KEYS, 0);
    assert_eq!((no_keys.pieces.len(), no_keys.limited), (1, true), "the first ink takes all the near keys");
    let (mut traced, ..) = retype_pieces(d, &[NodeId(img)], Some(128)).unwrap();
    traced.sort_by(|a, b| a.path.bounding_box().x0.total_cmp(&b.path.bounding_box().x0));
    let mixed = || inks::pieces_of(n, None, 0, [letter.clone(), traced[1].path.clone()].into_iter(), &Appearance::default());
    let faces = || vec![db.face("Source Sans 3", "Regular").unwrap()];
    let admitted = inks::read(&search, mixed(), inks::Near::left(&[], &[]), touching::Room::new(0), faces).unwrap();
    assert!(admitted.found[1].iter().flatten().any(|m| m.ch == 'y' && !m.exact));
    let spent = [RetypeIndex::default().with_near_work(0)];
    for near in [near_with_used(MAX_NEAR_KEYS, &[]), near_with_used(1, &spent)] {
        let excluded = inks::read(&search, mixed(), near, touching::Room::new(0), faces).unwrap();
        assert!(excluded.limited);
        assert_eq!(excluded.from, [0, 1], "one match keeps both pieces of the group");
        assert!(excluded.found[1].is_empty(), "the traced y needs near matching");
        assert!(excluded.found[0].iter().flatten().any(|m| m.ch == 'T' && m.exact));
    }
    let mut keys: Vec<_> = (1..MAX_NEAR_KEYS).map(|i| NearKey { contours: 0, compact: i as f64 }).collect();
    keys.push(near_key(&traced[1].path).unwrap());
    let reused = inks::read(&search, mixed(), inks::Near::left(&keys, &[]), touching::Room::new(0), faces).unwrap();
    assert!(reused.found[1].iter().flatten().any(|m| m.ch == 'y' && !m.exact), "the admitted key works even after a key is left out");
    let full = read(0, MAX_PIECES);
    assert_eq!((full.pieces.len(), full.limited), (0, true), "the first ink has as many letters as one command may");
}

#[test]
fn a_centered_letter_gets_the_last_near_key_before_an_earlier_ink_group() {
    let mut s = session();
    let edge = letter_at(&mut s, "B", 36.0, (40.0, 100.0));
    let (img, _) = lettering(&mut s, json!({"x": 40, "y": 100, "text": "y", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    let d = &s.doc().unwrap().doc;
    let n = d.node(NodeId(img)).unwrap();
    let (traced, ..) = retype_pieces(d, &[NodeId(img)], Some(128)).unwrap();
    let letter = traced[0].path.clone();
    let (edge_box, letter_box) = (edge.bounding_box(), letter.bounding_box());
    let left = letter_box.x0 - edge_box.width();
    let area = Rect::new(left, letter_box.y0, letter_box.x1, letter_box.y1);
    // The area starts one quarter of the way from the middle of the B to its right edge.
    let edge = Affine::translate((left - edge_box.width() / 8.0 - edge_box.center().x, letter_box.center().y - edge_box.center().y)) * edge;
    let piece = |group, path| inks::pieces_of(n, None, group, std::iter::once(path), &Appearance::default());
    let mut pieces = piece(0, edge);
    pieces.extend(piece(1, letter));
    let db = FontDb::global();
    let search = inks::Search { db, d, first: &[], read: &[], script: None, tolerance: DEFAULT_TOLERANCE, area: Some(area) };
    let faces = || vec![db.face("Source Sans 3", "Regular").unwrap()];
    let near = near_with_used(MAX_NEAR_KEYS - 1, &[]);
    let read = inks::read_for_list(&search, pieces, near, touching::Room::new(0), faces).unwrap();
    assert_eq!(read.from, [1]);
    assert!(read.limited);
    assert!(read.found[0].iter().flatten().any(|m| m.ch == 'y' && !m.exact));
}

#[test]
fn the_other_ink_reports_keys_left_out_at_the_command_limit() {
    let mut s = session();
    let (img, _) = placed_image(&mut s, &Raster::from_fn(16, 16, |_, _| WHITE).encode_png());
    let d = &s.doc().unwrap().doc;
    let n = d.node(NodeId(img)).unwrap();
    let search = inks::Search { db: FontDb::global(), d, first: &[], read: &[], script: None, tolerance: DEFAULT_TOLERANCE, area: None };
    for extra in [0, 1] {
        let paths = (1..=MAX_NEAR_KEYS + extra).map(|w| Rect::new(0.0, 0.0, w as f64, 2048.0).to_path(0.1));
        let pieces = inks::pieces_of(n, None, 0, paths, &Appearance::default());
        let result = inks::read(&search, pieces, inks::Near::left(&[], &[]), touching::Room::new(0), Vec::new).unwrap();
        assert_eq!(result.limited, extra > 0);
    }
}

#[test]
fn touching_letters_ignore_a_neighbor_in_another_ink_group() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "T", "size": 72, "font": "Source Sans 3", "style": "Regular"}));
    let neighbor = outline_of(&s, g);
    let joined = touching::tests::touching("do", 36.0);
    let (joined_box, neighbor_box) = (joined.bounding_box(), neighbor.bounding_box());
    // The neighbor sits beside the joined letters at twice their size.
    let neighbor = Affine::translate((joined_box.x1 + 4.0 - neighbor_box.x0, joined_box.center().y - neighbor_box.center().y)) * neighbor;
    let (img, _) = placed_image(&mut s, &Raster::from_fn(16, 16, |_, _| WHITE).encode_png());
    let d = &s.doc().unwrap().doc;
    let n = d.node(NodeId(img)).unwrap();
    let db = FontDb::global();
    let search = inks::Search { db, d, first: &[], read: &[], script: None, tolerance: DEFAULT_TOLERANCE, area: None };
    let faces = || vec![db.face("Source Sans 3", "Regular").unwrap()];
    for (group, split) in [(0, 0), (1, 2)] {
        let piece = |group, path| inks::pieces_of(n, None, group, std::iter::once(path), &Appearance::default());
        let mut pieces = piece(0, joined.clone());
        pieces.extend(piece(group, neighbor.clone()));
        let read = inks::read(&search, pieces, inks::Near::left(&[], &[]), touching::Room::new(0), faces).unwrap();
        assert_eq!(read.split_letters.len(), split);
    }
}

/// The matches of the first fonts stay when their index has no comparisons left to give them again.
#[test]
fn a_letter_keeps_its_earlier_matches_after_those_of_other_fonts() {
    let mut s = session();
    let (img, _) = lettering(&mut s, json!({"x": 40, "y": 100, "text": "y", "size": 36, "font": "Source Sans 3", "style": "Regular"}), 3.0);
    let (pieces, ..) = retype_pieces(&s.doc().unwrap().doc, &[NodeId(img)], Some(128)).unwrap();
    assert_eq!(pieces.len(), 1);
    let near = near_key(&pieces[0].path).unwrap();
    let db = FontDb::with_font_dirs(vec![]);
    let names = ("Retype Copy", "Regular", "Version 1.000", "RetypeCopy-Regular");
    assert_eq!(db.add_font(vectorcraft_text::test_fonts::named_copy(false, names).unwrap()), 1);
    let faces = ["Source Sans 3", "Retype Copy"].map(|family| db.face(family, "Regular").unwrap());
    let index = |face: usize| RetypeIndex::build_near(&db, [faces[face].clone()], &Default::default(), &[near]);
    // Two sets of fonts, of which the first gave the letter its matches with the last of its comparisons.
    let near_matches = || vec![vec![index(0).near_matches(&pieces[0].path, DEFAULT_TOLERANCE)]];
    let has = |found: &[Vec<Vec<vectorcraft_text::retype::GlyphMatch>>], face: usize| found[0][0].iter().any(|m| m.face.id() == faces[face].id());
    for first in [index(0), index(0).with_near_work(0)] {
        let spent = first.near_work_is_spent();
        let mut found = near_matches();
        assert!(has(&found, 0) && !has(&found, 1), "spent: {spent}");
        inks::match_in_every(&[first, index(1)], &pieces, &mut found, DEFAULT_TOLERANCE).unwrap();
        assert!(has(&found, 0), "the matches of the first font stay, spent: {spent}");
        assert!(has(&found, 1), "the other font matches too, spent: {spent}");
    }
}

/// A list of fonts credits each font that has the letter, also one compared after a set of fonts that
/// all match. `type.retype` needs one match and stops there.
#[test]
fn a_list_compares_a_matched_letter_with_the_fonts_after_the_first_set() {
    let mut s = session();
    let letter = letter_at(&mut s, "T", 36.0, (300.0, 300.0));
    let (img, _) = placed_image(&mut s, &Raster::from_fn(16, 16, |_, _| WHITE).encode_png());
    let d = &s.doc().unwrap().doc;
    let n = d.node(NodeId(img)).unwrap();
    let db = FontDb::with_font_dirs(vec![]);
    let names = ("Retype Late Copy", "Regular", "Version 1.000", "RetypeLateCopy-Regular");
    assert_eq!(db.add_font(vectorcraft_text::test_fonts::named_copy(false, names).unwrap()), 1);
    let [first, late] = ["Source Sans 3", "Retype Late Copy"].map(|family| db.face(family, "Regular").unwrap());
    let faces = || {
        let mut faces = vec![first.clone(); MAX_FACES];
        faces.push(late.clone());
        faces
    };
    let search = inks::Search { db: &db, d, first: &[], read: &[], script: None, tolerance: DEFAULT_TOLERANCE, area: None };
    let pieces = || inks::pieces_of(n, None, 0, std::iter::once(letter.clone()), &Appearance::default());
    let near = || inks::Near::left(&[], &[]);
    let one = inks::read(&search, pieces(), near(), touching::Room::new(0), faces).unwrap();
    let list = inks::read_for_list(&search, pieces(), near(), touching::Room::new(0), faces).unwrap();
    let families = |read: &inks::OtherInk| -> Vec<bool> {
        let matches = read.matches[0].as_deref().unwrap_or_default();
        [&first, &late].map(|face| matches.iter().any(|m| m.face.id() == face.id() && m.ch == 'T')).to_vec()
    };
    assert_eq!(families(&one), [true, false]);
    assert_eq!(families(&list), [true, true]);
    assert_eq!(list.votes.len(), 2, "both fonts have a vote");
    assert!(!list.limited);
}

#[test]
fn the_other_inks_touching_letters_use_the_remaining_near_allowance() {
    let mut s = session();
    let (img, _) = placed_image(&mut s, &Raster::from_fn(16, 16, |_, _| WHITE).encode_png());
    let d = &s.doc().unwrap().doc;
    let n = d.node(NodeId(img)).unwrap();
    let db = FontDb::global();
    let search = inks::Search { db, d, first: &[], read: &[], script: None, tolerance: DEFAULT_TOLERANCE, area: None };
    let read = |near| {
        let paths = std::iter::once(touching::tests::touching("do", 36.0));
        let pieces = inks::pieces_of(n, None, 0, paths, &Appearance::default());
        let faces = || vec![db.face("Source Sans 3", "Regular").unwrap()];
        inks::read(&search, pieces, near, touching::Room::new(0), faces).unwrap()
    };
    let whole = read(inks::Near::left(&[], &[]));
    assert_eq!((whole.split_letters.len(), whole.limited), (2, false));
    let spent = [RetypeIndex::default().with_near_work(0)];
    for near in [near_with_used(MAX_NEAR_KEYS - 1, &[]), near_with_used(1, &spent)] {
        let limited = read(near);
        assert!(limited.limited && limited.split_letters.is_empty());
    }
}

#[test]
fn the_near_keys_of_the_first_inks_cuts_leave_fewer_for_the_other() {
    let mut s = session();
    let g = outlined(&mut s, json!({"x": 40, "y": 100, "text": "T", "size": 36, "font": "Source Sans 3", "style": "Regular"}));
    let letter = outline_of(&s, g);
    let (img, _) = placed_image(&mut s, &Raster::from_fn(16, 16, |_, _| WHITE).encode_png());
    let d = &s.doc().unwrap().doc;
    let n = d.node(NodeId(img)).unwrap();
    let db = FontDb::global();
    let faces = || vec![db.face("Source Sans 3", "Regular").unwrap()];
    let piece = |path| inks::pieces_of(n, None, 0, std::iter::once(path), &Appearance::default());
    let mut after_cuts = touching::Room::new(1);
    let first = piece(touching::tests::touching("do", 36.0));
    let search = touching::Search { db, d, pieces: &first, fitted: &[vec![]], script: None, tolerance: DEFAULT_TOLERANCE };
    let (cut, _) = touching::read(&search, &mut after_cuts, faces).unwrap();
    assert_eq!(cut.len(), 1);
    let search = inks::Search { db, d, first: &[], read: &[], script: None, tolerance: DEFAULT_TOLERANCE, area: None };
    // One slot is left before the cuts, and the letter needs one.
    for (room, limited) in [(touching::Room::new(1), false), (after_cuts, true)] {
        let read = inks::read(&search, piece(letter.clone()), near_with_used(MAX_NEAR_KEYS - 1, &[]), room, faces).unwrap();
        assert_eq!((read.pieces.len(), read.limited), (1, limited));
    }
}

/// Two dark panels on a clear ground, each with a row of 3,000 light squares too low for letters.
#[test]
fn a_group_without_letters_takes_its_room_from_the_groups_after_it() {
    let squares = |x: u32| x % 8 < 4 && (8..24_008).contains(&x);
    let page = |panels: u32| {
        Raster::from_fn(24_016, 40, move |x, y| match (y / 20 < panels, y % 20) {
            (true, 6..10) if squares(x) => WHITE,
            (true, 2..14) => BLACK,
            _ => CLEAR,
        })
    };
    for (panels, limited) in [(1, false), (2, true)] {
        let raster = page(panels);
        let (parts, ink) = ink_parts(&raster, 128, false).unwrap();
        assert_eq!(parts.len(), panels as usize);
        let found = inks::letters(&raster, ink, &outlines(parts), |_| InCrop::WHOLE).unwrap();
        assert!(found.groups.is_empty());
        assert_eq!(found.limited, limited, "{panels} panels");
    }
}
