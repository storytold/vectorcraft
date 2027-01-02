use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use kurbo::{Affine, BezPath, Circle, Point, Rect, Shape as _};
use serde_json::json;
use vectorcraft_doc::{Document, NodeId};
use vectorcraft_text::FontFace;
use vectorcraft_text::retype::GlyphMatch;

use super::super::touching::tests::{bundled, glyph, piece, sans, touching};
use super::super::touching::{Cut, Fitted, Room, Search};
use super::super::{Block, MAX_PIECES, MAX_SPLIT_ELEMENTS, Piece, new_line};
use super::{Joined, TOLERANCE, United, Whole, into_found, line_slack, painted_apart, read, read_shape};
use crate::Session;

/// A document with `count` objects, and their ids.
fn document(count: usize) -> (Arc<Document>, Vec<NodeId>) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let mut rectangle = || s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    let ids = (0..count).map(|_| NodeId(rectangle())).collect();
    (s.doc().unwrap().doc.clone(), ids)
}

/// The outline `path` of object `id`.
fn outline(id: NodeId, path: BezPath) -> Piece {
    Piece { id, image: None, ..piece(0, path) }
}

/// The outlines `paths` that read as united letters in Source Sans 3 Regular within `tolerance`, and
/// whether `room` or another limit left some unread.
fn read_paths(paths: &[BezPath], tolerance: f64, room: &mut Room) -> (Vec<United>, bool) {
    let (d, ids) = document(paths.len());
    let pieces: Vec<Piece> = ids.into_iter().zip(paths).map(|(id, path)| outline(id, path.clone())).collect();
    let fitted: Vec<Fitted> = pieces.iter().map(|_| vec![]).collect();
    let search = Search { db: bundled(), d: &d, pieces: &pieces, fitted: &fitted, script: None, tolerance };
    read(&search, room, false, || vec![sans()]).unwrap()
}

/// Each outline read, by its number, with its text.
fn texts(read: &[United]) -> Vec<(usize, String)> {
    read.iter().map(|u| (u.piece, u.letters.iter().map(|(_, ms)| ms[0].ch).collect())).collect()
}

/// What the outline `path` reads as: its text, or none.
fn text(path: BezPath) -> Option<String> {
    let mut room = Room::new(1);
    let (read, limited) = read_paths(&[path], TOLERANCE, &mut room);
    assert!(!limited, "no limit left anything unread");
    texts(&read).pop().map(|(_, text)| text)
}

/// `a` with `b` beside it, `gap` to the right.
fn beside(a: &BezPath, b: &BezPath, gap: f64) -> BezPath {
    let mut out = a.clone();
    let x = a.bounding_box().x1 + gap - b.bounding_box().x0;
    out.extend((Affine::translate((x, 0.0)) * b.clone()).iter());
    out
}

#[test]
fn letters_united_into_one_contour_are_read() {
    let mut room = Room::new(2);
    let before = room.pieces;
    let (read, limited) = read_paths(&[touching("do", 36.0), touching("bod", 24.0)], TOLERANCE, &mut room);
    assert!(!limited);
    assert_eq!(texts(&read), [(0, "do".to_string()), (1, "bod".to_string())]);
    for (u, size) in read.iter().zip([36.0, 24.0]) {
        for (_, ms) in &u.letters {
            assert!((ms[0].scale * 1000.0 - size).abs() < size * 0.03 && ms[0].origin.y.abs() < size * 0.03, "{} at {:?}", ms[0].scale, ms[0].origin);
        }
    }
    assert_eq!(before - room.pieces, 3, "the letters past the first of each shape take places of the command's pieces");
}

#[test]
fn a_turned_shape_reads_at_its_turn() {
    use std::f64::consts::FRAC_PI_2;

    let level = touching("do", 36.0);
    let (level_read, _) = read_paths(std::slice::from_ref(&level), TOLERANCE, &mut Room::new(1));
    for turn in [0.5, -0.6, 1.2, FRAC_PI_2, -FRAC_PI_2, 2.6, -2.8] {
        let moved = Affine::translate((300.0, 200.0)) * Affine::rotate(turn);
        let (read, limited) = read_paths(&[moved * level.clone()], TOLERANCE, &mut Room::new(1));
        assert_eq!((texts(&read), limited), (vec![(0, "do".to_string())], false), "turned {turn}");
        for ((path, ms), (level_path, level_ms)) in read[0].letters.iter().zip(&level_read[0].letters) {
            assert!((ms[0].angle - turn).abs() < 0.03, "turned {turn}: {}", ms[0].angle);
            assert!(ms[0].origin.distance(moved * level_ms[0].origin) < 1.0, "turned {turn}: {:?}", ms[0].origin);
            let (b, wanted) = (path.bounding_box(), (moved * level_path.clone()).bounding_box());
            assert!(b.center().distance(wanted.center()) < 1.0, "turned {turn}: the ink {b:?} for {wanted:?}");
        }
    }
}

#[test]
fn readings_of_a_shape_at_other_turns_share_the_glyph_indexes() {
    let (d, ids) = document(1);
    let mut indexes = super::GlyphIndexes::default();
    // Whether the shape is a glyph, and the comparisons its index has left for the next reading.
    let mut read_at = |ch: char, turn: f64| {
        let pieces = [outline(ids[0], Affine::rotate(turn) * glyph(ch, 36.0))];
        let search = Search { db: bundled(), d: &d, pieces: &pieces, fitted: &[], script: None, tolerance: TOLERANCE };
        let (whole, _) = super::whole_glyphs(&search, &[Joined { piece: 0, ink: 0..1 }], &[sans()], &mut indexes).unwrap();
        (whole[0].fits, indexes.first[0].near_work_left(), indexes.first[0].take_near_work(1))
    };
    let (fits, all, _) = read_at('d', 0.0);
    assert!(fits);
    // The index of the level reading is the one with a comparison less.
    assert_eq!(read_at('d', 0.5), (true, all - 1, 1));
    assert_eq!(read_at('H', 0.5), (true, all, 1), "other shapes need other glyphs");
}

#[test]
fn later_turns_use_the_remaining_shape_budget() {
    let (d, ids) = document(1);
    let path = Affine::rotate(0.5) * touching("do", 36.0);
    let elements = path.elements().len();
    let contours = path.subpaths().count();
    let pieces = [outline(ids[0], path)];
    let fitted = [vec![]];
    let search = Search { db: bundled(), d: &d, pieces: &pieces, fitted: &fitted, script: None, tolerance: TOLERANCE };
    for mut budget in [super::ShapeBudget { elements, contours: 2 * contours }, super::ShapeBudget { elements: 2 * elements, contours }] {
        let mut skipped = HashSet::new();
        let (_, pieces) = super::turned_pieces(&search, false, |_| false, 1, budget, &mut skipped);
        assert_eq!(pieces.len(), 1);
        assert!(skipped.is_empty());
        let turned = Search { pieces: &pieces, ..search };
        assert!(!super::shapes(&turned, false, &mut budget).unwrap().2);

        let (_, pieces) = super::turned_pieces(&search, false, |_| false, 3, budget, &mut skipped);
        assert!(pieces.is_empty());
        assert_eq!(skipped, HashSet::from([0]));
    }
}

#[test]
fn a_shape_is_turned_as_its_straight_edges_are() {
    let bar = Rect::new(0.0, 0.0, 60.0, 10.0).to_path(0.0);
    let thousandths = |turns: [Option<f64>; super::MAX_TURNS]| turns.map(|t| t.map(|t| (t * 1e3).round()));
    let turned = |turn: f64| thousandths(super::turns(&(Affine::rotate(turn) * bar.clone())));
    // The longer axis comes first, with an empty slot for a direction already tried at level.
    assert_eq!(turned(0.0), [None, Some(3142.0), Some(-1571.0), Some(1571.0)]);
    assert_eq!(turned(0.05), [None, Some(3192.0), Some(-1521.0), Some(1621.0)]);
    assert_eq!(turned(0.3), [Some(300.0), Some(3442.0), Some(-1271.0), Some(1871.0)]);
    assert_eq!(turned(0.7), [Some(700.0), Some(3842.0), Some(-871.0), Some(2271.0)]);
    assert_eq!(turned(-0.4), [Some(-400.0), Some(2742.0), Some(-1971.0), Some(1171.0)]);
    assert_eq!(turned(std::f64::consts::FRAC_PI_2), [Some(-1571.0), Some(1571.0), None, Some(3142.0)]);
    let oval = Affine::rotate(0.5) * Affine::scale_non_uniform(4.0, 1.0) * Circle::new((0.0, 0.0), 10.0).to_path(0.01);
    assert_eq!(thousandths(super::turns(&oval)), turned(0.0), "no straight edge gives its turn");
}

#[test]
fn a_turned_pair_reads_across_the_longer_side_of_its_box() {
    let level = touching("pd", 36.0);
    let bounds = level.bounding_box();
    assert!(bounds.width() < bounds.height());
    let wanted = vec![(0, "pd".to_string())];
    let (read, limited) = read_paths(std::slice::from_ref(&level), TOLERANCE, &mut Room::new(1));
    assert_eq!((texts(&read), limited), (wanted.clone(), false));

    let turn = 0.5;
    let mut room = Room::new(1);
    let before = room.pieces;
    let (read, limited) = read_paths(&[Affine::rotate(turn) * level], TOLERANCE, &mut room);
    assert_eq!((texts(&read), limited, before - room.pieces), (wanted, false, 1));
    assert!((read[0].letters[0].1[0].angle - turn).abs() < 0.03);
}

#[test]
fn turned_readings_that_are_not_kept_take_no_places() {
    let down = Affine::rotate(2.6) * touching("bod", 24.0);
    let up = Affine::rotate(-std::f64::consts::FRAC_PI_2) * touching("do", 36.0);
    // Room for the letters past the first of each shape.
    let mut room = Room::new(MAX_PIECES - 3);
    let (read, limited) = read_paths(&[down.clone(), up.clone()], TOLERANCE, &mut room);
    assert_eq!((texts(&read), limited, room.pieces), (vec![(0, "bod".to_string()), (1, "do".to_string())], false, 0));
    let mut room = Room::new(MAX_PIECES - 2);
    let (read, limited) = read_paths(&[down, up.clone()], TOLERANCE, &mut room);
    assert_eq!((texts(&read), limited, room.pieces), (vec![(0, "bod".to_string())], true, 0));
    // A shape that is read is not reported as cut short, also when no part is left to read it the other way.
    for parts in 1..=4 {
        let mut room = Room::new(1);
        room.parts = parts;
        let (read, limited) = read_paths(std::slice::from_ref(&up), TOLERANCE, &mut room);
        assert_eq!(limited, read.is_empty(), "{parts} parts: {:?}", texts(&read));
    }
}

#[test]
fn a_shape_with_a_gap_reads_when_all_its_ink_does() {
    let two = touching("do", 36.0);
    assert_eq!(text(beside(&two, &glyph('n', 36.0), 3.0)).as_deref(), Some("don"));
    let mut bolt = BezPath::new();
    bolt.move_to((0.0, -22.0));
    for p in [(9.0, -22.0), (5.0, -13.0), (12.0, -13.0), (0.0, 0.0), (4.0, -10.0), (-2.0, -10.0)] {
        bolt.line_to(p);
    }
    bolt.close_path();
    assert_eq!(text(beside(&two, &bolt, 3.0)), None, "one piece of ink is no letter");
}

#[test]
fn a_successful_read_reports_fonts_skipped_for_a_cut() {
    use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, build_file_font};

    let db = FontDb::with_font_dirs(vec![]);
    let letters = ['d', 'o', 'n'].map(|ch| FileGlyph {
        ch,
        outline: Affine::scale_non_uniform(1000.0 / 36.0, -1000.0 / 36.0) * glyph(ch, 36.0),
        advance: 600.0,
    });
    let faces: Vec<_> = (0..=super::super::MAX_SHARED_FACES)
        .map(|i| {
            let info = FileFontInfo {
                family: format!("Retype Cut {i}"),
                style: "Regular".into(),
                postscript: format!("RetypeCut{i}-Regular"),
                ascent: 900.0,
                descent: -200.0,
                fs_type: None,
            };
            assert_eq!(db.add_font(build_file_font(&info, &letters).unwrap()), 1);
            db.face(&info.family, &info.style).unwrap()
        })
        .collect();
    let face = &faces[0];
    let n = Affine::scale(36.0 / face.units_per_em()) * (*db.outline(face, face.glyph_for('n'))).clone();
    let (d, ids) = document(1);
    let pieces = [outline(ids[0], beside(&touching("do", 36.0), &n, 3.0))];
    let search = Search { db: &db, d: &d, pieces: &pieces, fitted: &[vec![]], script: None, tolerance: TOLERANCE };
    for (any_paint, count, truncated) in [(true, faces.len(), true), (false, faces.len(), false), (true, faces.len() - 1, false)] {
        let (read, limited) = read(&search, &mut Room::new(1), any_paint, || faces[..count].to_vec()).unwrap();
        assert_eq!((texts(&read), limited), (vec![(0, "don".to_string())], truncated), "{any_paint}, {count} faces");
    }
}

#[test]
fn disconnected_ink_can_use_other_cuts_to_share_a_font() {
    let (d, _) = document(0);
    let search = Search { db: bundled(), d: &d, pieces: &[], fitted: &[], script: None, tolerance: TOLERANCE };
    let sans = sans();
    let serif = bundled().face("Source Serif 4", "Regular").unwrap();
    let bold = bundled().face("Source Sans 3", "Bold").unwrap();
    let fit = |face: &Arc<FontFace>, ch, residual, from, to| {
        (
            from,
            to,
            GlyphMatch {
                face: face.clone(),
                gid: face.glyph_for(ch),
                ch,
                angle: 0.0,
                origin: Point::ZERO,
                scale: 36.0 / face.units_per_em(),
                residual,
                exact: false,
                contours: 1,
                alts: vec![],
                alt_residuals: vec![],
                pose_residual: 0.0,
                spread: 10.0,
            },
        )
    };
    let left = Cut::from_fits(
        0,
        vec![
            fit(&sans, 'd', 0.005, 0, 1),
            fit(&sans, 'o', 0.005, 1, 3),
            fit(&serif, 'b', 0.01, 0, 2),
            fit(&serif, 'o', 0.01, 2, 3),
            fit(&bold, 'd', 0.012, 0, 2),
            fit(&bold, 'o', 0.012, 2, 3),
        ],
        TOLERANCE,
    );
    let mut right = vec![fit(&serif, 'n', 0.01, 0, 1), fit(&serif, 'd', 0.01, 1, 3), fit(&bold, 'b', 0.012, 0, 1), fit(&bold, 'd', 0.012, 1, 3)];
    let mut cut = HashMap::from([(0, left), (1, Cut::from_fits(1, right.clone(), TOLERANCE))]);
    let whole = [Whole::default(), Whole::default()];
    let read = |cut: &HashMap<usize, Cut>, ink| {
        let letters = read_shape(&search, &Joined { piece: 0, ink }, &whole, cut).unwrap();
        let end = letters[0].0.bounding_box().x1;
        let glyphs = letters.iter().map(|(_, ms)| (ms[0].face.id(), ms[0].ch)).collect::<Vec<_>>();
        (end, glyphs)
    };
    assert_eq!(read(&cut, 0..1), (10.0, vec![(sans.id(), 'd'), (sans.id(), 'o')]));
    assert_eq!(read(&cut, 0..2), (20.0, vec![(serif.id(), 'b'), (serif.id(), 'o'), (serif.id(), 'n'), (serif.id(), 'd')]));
    let joined = Joined { piece: 0, ink: 0..2 };
    let letters = read_shape(&search, &joined, &whole, &cut).unwrap();
    let glyphs: Vec<Vec<_>> = letters.iter().map(|(_, ms)| ms.iter().map(|m| (m.face.id(), m.ch)).collect()).collect();
    assert_eq!(
        glyphs,
        [
            [(serif.id(), 'b'), (bold.id(), 'd')],
            [(serif.id(), 'o'), (bold.id(), 'o')],
            [(serif.id(), 'n'), (bold.id(), 'b')],
            [(serif.id(), 'd'), (bold.id(), 'd')],
        ]
    );

    right.extend([fit(&sans, 'n', 0.005, 0, 1), fit(&sans, 'd', 0.005, 1, 3)]);
    cut.insert(1, Cut::from_fits(1, right.clone(), TOLERANCE));
    assert_eq!(read(&cut, 0..2), (10.0, vec![(sans.id(), 'd'), (sans.id(), 'o'), (sans.id(), 'n'), (sans.id(), 'd')]));

    let left = Cut::from_fits(
        0,
        vec![fit(&sans, 'd', 0.005, 0, 1), fit(&sans, 'o', 0.005, 1, 3), fit(&serif, 'b', 0.006, 0, 2), fit(&serif, 'o', 0.006, 2, 3)],
        TOLERANCE,
    );
    assert!(left.letters(&search, None).is_none());
    cut.insert(0, left);
    assert!(read_shape(&search, &joined, &whole, &cut).is_none(), "both fonts read every piece with competing cuts");

    right.retain(|(_, _, m): &(usize, usize, GlyphMatch)| m.face.id() == serif.id());
    cut.insert(1, Cut::from_fits(1, right, TOLERANCE));
    assert_eq!(read(&cut, 0..2), (20.0, vec![(serif.id(), 'b'), (serif.id(), 'o'), (serif.id(), 'n'), (serif.id(), 'd')]));
}

#[test]
fn ink_of_an_outline_that_reads_as_no_lettering_is_unread() {
    let (d, _) = document(0);
    let search = Search { db: bundled(), d: &d, pieces: &[], fitted: &[], script: None, tolerance: TOLERANCE };
    let serif = bundled().face("Source Serif 4", "Regular").unwrap();
    let cut = |piece, face: &Arc<FontFace>, chars: [char; 2]| {
        let fits = chars.into_iter().zip([(0, 1), (1, 3)]).map(|(ch, (from, to))| {
            let (gid, scale) = (face.glyph_for(ch), 36.0 / face.units_per_em());
            let glyph = GlyphMatch {
                face: face.clone(),
                gid,
                ch,
                angle: 0.0,
                origin: Point::ZERO,
                scale,
                residual: 0.005,
                exact: false,
                contours: 1,
                alts: vec![],
                alt_residuals: vec![],
                pose_residual: 0.0,
                spread: 10.0,
            };
            (from, to, glyph)
        });
        (piece, Cut::from_fits(piece, fits.collect(), TOLERANCE))
    };
    let whole = [Whole::default(), Whole::default()];
    let unread = |cuts: [(usize, Cut); 2]| super::unread_ink(&search, &[Joined { piece: 0, ink: 0..2 }], &whole, &HashMap::from(cuts));
    assert!(unread([cut(0, &sans(), ['d', 'o']), cut(1, &sans(), ['n', 'd'])]).is_empty());
    let both = HashSet::from([0, 1]);
    assert_eq!(unread([cut(0, &sans(), ['d', 'o']), cut(1, &serif, ['n', 'd'])]), both, "no font reads both pieces");
    assert_eq!(unread([cut(0, &sans(), ['o', 'o']), cut(1, &sans(), ['o', 'o'])]), both, "one glyph repeated is a pattern");
}

#[test]
fn ink_that_a_glyph_fits_whole_is_never_cut() {
    // The one contour of the ff ligature could be cut between its two stems.
    for whole in [glyph('m', 36.0), glyph('\u{fb00}', 36.0), Affine::rotate(0.5) * glyph('m', 36.0)] {
        let mut room = Room::new(1);
        let before = room.parts;
        let (read, limited) = read_paths(&[whole], TOLERANCE, &mut room);
        assert!(read.is_empty() && !limited);
        assert_eq!(room.parts, before, "nothing is cut");
    }
    let mut room = Room::new(1);
    let before = room.parts;
    read_paths(&[touching("do", 36.0)], TOLERANCE, &mut room);
    assert_eq!(before - room.parts, 1, "ink that no glyph fits is cut");
}

#[test]
fn an_exact_glyph_with_many_contours_anchors_united_letters() {
    use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, build_file_font};

    let mut outline_with_holes = Rect::new(0.0, 0.0, 600.0, 700.0).to_path(0.0);
    for i in (0..8).rev() {
        let y = 40.0 + f64::from(i) * 75.0;
        let hole = if i == 7 {
            let mut triangle = BezPath::new();
            triangle.move_to((60.0, y));
            triangle.line_to((380.0, y));
            triangle.line_to((60.0, y + 35.0));
            triangle.close_path();
            triangle
        } else {
            Rect::new(60.0, y, 380.0 + f64::from(i) * 12.0, y + 35.0).to_path(0.0)
        };
        outline_with_holes.extend(hole.reverse_subpaths().iter());
    }
    let info = FileFontInfo {
        family: "Retype Many Contours".into(),
        style: "Regular".into(),
        postscript: "RetypeManyContours-Regular".into(),
        ascent: 900.0,
        descent: -200.0,
        fs_type: None,
    };
    let db = FontDb::with_font_dirs(vec![]);
    let letters = [
        FileGlyph { ch: 'X', outline: outline_with_holes, advance: 650.0 },
        FileGlyph { ch: 'd', outline: Affine::scale_non_uniform(1000.0 / 36.0, -1000.0 / 36.0) * glyph('d', 36.0), advance: 600.0 },
        FileGlyph { ch: 'o', outline: Affine::scale_non_uniform(1000.0 / 36.0, -1000.0 / 36.0) * glyph('o', 36.0), advance: 600.0 },
    ];
    assert_eq!(db.add_font(build_file_font(&info, &letters).unwrap()), 1);
    let face = db.face(&info.family, &info.style).unwrap();
    let glyph = Affine::scale(36.0 / face.units_per_em()) * (*db.outline(&face, face.glyph_for('X'))).clone();
    let united = touching("do", 36.0);
    let dx = united.bounding_box().x1 + 3.0 - glyph.bounding_box().x0;
    let glyph = Affine::translate((dx, 0.0)) * glyph;
    let mut path = united;
    path.extend(glyph.iter());
    let (d, ids) = document(1);
    let shape = outline(ids[0], path);
    let mut contours = super::MAX_SPLIT_CONTOURS;
    let ink = super::ink_of(&shape, &mut contours).unwrap();
    assert_eq!(ink.len(), 2);
    assert_eq!(ink[1], glyph);
    assert_eq!(ink[1].iter().filter(|e| matches!(e, kurbo::PathEl::MoveTo(_))).count(), 9);
    assert!(super::near_key(&ink[1]).is_none());
    let pieces: Vec<Piece> = ink.into_iter().map(|path| outline(ids[0], path)).collect();
    let search = Search { db: &db, d: &d, pieces: &pieces, fitted: &[], script: None, tolerance: TOLERANCE };
    let joined = [super::Joined { piece: 0, ink: 0..2 }];
    let (whole, complete) = super::whole_glyphs(&search, &joined, std::slice::from_ref(&face), &mut super::GlyphIndexes::default()).unwrap();
    assert!(complete && super::can_read(&whole));
    assert!(!whole[0].fits && whole[1].fits);
    assert!(whole[1].upright.iter().any(|m| m.ch == 'X' && m.exact));

    let search = Search { pieces: &[shape], fitted: &[vec![]], ..search };
    let (read, limited) = super::read(&search, &mut Room::new(1), false, || vec![face]).unwrap();
    assert!(!limited);
    assert_eq!(texts(&read), [(0, "doX".to_string())]);
}

#[test]
fn a_drawing_that_is_no_lettering_is_not_read() {
    assert_eq!(text(touching("bo", 36.0)).as_deref(), Some("bo"));
    // A chain of rings, a chain of discs and a comb of bars.
    assert_eq!(text(touching("oo", 36.0)), None, "one glyph repeated");
    assert_eq!(text(touching("ooo", 36.0)), None, "one glyph repeated");
    let disc = |x: f64| craft_geom::PathData::from_bezpath(&Circle::new((x, 0.0), 10.0).to_path(0.01));
    let nonzero = craft_geom::FillRule::NonZero;
    let discs = craft_pathops::boolean(&disc(0.0), nonzero, &disc(19.5), nonzero, craft_pathops::BoolOp::Union).to_bezpath();
    assert_eq!(text(discs), None, "two dots");
    let mut comb = BezPath::new();
    comb.move_to((0.0, 0.0));
    for x in [0.0, 12.0, 24.0] {
        for (dx, y) in [(0.0, -40.0), (4.0, -40.0), (4.0, -1.0), (12.0, -1.0)] {
            comb.line_to((x + dx, y));
        }
    }
    comb.line_to((36.0, 0.0));
    comb.close_path();
    assert_eq!(text(comb), None, "bars alone");
}

#[test]
fn each_font_must_read_a_shape_as_lettering() {
    let (d, _) = document(0);
    let search = Search { db: bundled(), d: &d, pieces: &[], fitted: &[], script: None, tolerance: TOLERANCE };
    let serif = bundled().face("Source Serif 4", "Regular").unwrap();
    let (mut read, _) = read_paths(&[touching("do", 36.0)], TOLERANCE, &mut Room::new(1));
    let mut letters = read.remove(0).letters;
    // The serif has two signs of the same shapes.
    for ((_, ms), ch) in letters.iter_mut().zip(['+', '*']) {
        ms.push(GlyphMatch { face: serif.clone(), gid: serif.glyph_for(ch), ch, ..ms[0].clone() });
    }
    assert!(super::is_lettering(&search, &letters, sans().id()));
    assert!(!super::is_lettering(&search, &letters, serif.id()), "signs alone");
    letters[1].1.retain(|m| m.face.id() != sans().id());
    assert!(!super::is_lettering(&search, &letters, sans().id()), "a letter it lacks");
}

#[test]
fn an_even_odd_shape_is_read_by_the_area_it_paints() {
    // The n lies half on the two letters united before it: under the even-odd rule their overlap is
    // a hole, so the shape is not the three letters.
    let two = touching("do", 36.0);
    assert_eq!(text(beside(&two, &glyph('n', 36.0), 3.0)).as_deref(), Some("don"));
    assert_eq!(text(beside(&two, &glyph('n', 36.0), -6.0)), None);
}

#[test]
fn a_tolerance_of_zero_reads_no_united_letters() {
    let mut room = Room::new(1);
    let (read, limited) = read_paths(&[touching("do", 36.0)], 0.0, &mut room);
    assert!(read.is_empty() && !limited);
}

#[test]
fn what_an_image_took_of_the_limits_is_gone_for_outlines() {
    let paths = [touching("do", 36.0), touching("bod", 24.0)];
    // One part can still be cut.
    let mut room = Room::new(2);
    room.parts = 1;
    let (read, limited) = read_paths(&paths, TOLERANCE, &mut room);
    assert_eq!((texts(&read), limited), (vec![(0, "do".to_string())], true));
    // One letter can still join the command's pieces.
    let mut room = Room::new(MAX_PIECES - 1);
    let (read, limited) = read_paths(&paths, TOLERANCE, &mut room);
    assert_eq!((texts(&read), limited, room.pieces), (vec![(0, "do".to_string())], true, 0));
    // A shape that is cut and then found to be no lettering takes no place.
    let mut room = Room::new(MAX_PIECES - 1);
    let (read, limited) = read_paths(&[touching("oo", 36.0), touching("do", 36.0)], TOLERANCE, &mut room);
    assert_eq!((texts(&read), limited, room.pieces), (vec![(1, "do".to_string())], false, 0));
}

#[test]
fn exhausted_split_budgets_report_only_eligible_outlines_without_loading_fonts() {
    let (d, ids) = document(2);
    let plain = outline(ids[0], Rect::new(0.0, 0.0, 20.0, 10.0).to_path(0.0));
    let pieces = [plain, outline(ids[1], touching("do", 36.0))];
    let fitted = [vec![], vec![]];
    let mut no_parts = Room::new(2);
    no_parts.parts = 0;
    for mut room in [Room::new(MAX_PIECES), no_parts] {
        for (count, expected) in [(1, false), (2, true)] {
            let search = Search { db: bundled(), d: &d, pieces: &pieces[..count], fitted: &fitted[..count], script: None, tolerance: TOLERANCE };
            let (read, limited) = read(&search, &mut room, false, || panic!("no split fits")).unwrap();
            assert!(read.is_empty());
            assert_eq!(limited, expected);
        }
    }
}

#[test]
fn the_contours_of_a_shape_are_counted_before_its_overlaps_are_united() {
    let once = touching("do", 36.0);
    // The same letters many times over: united again, they have few contours.
    let copies = |count: usize| {
        let mut path = BezPath::new();
        for _ in 0..count {
            path.extend(once.iter());
        }
        path
    };
    let (d, ids) = document(1);
    let read = |count: usize| {
        let pieces = [Piece { nonzero: true, ..outline(ids[0], copies(count)) }];
        let search = Search { db: bundled(), d: &d, pieces: &pieces, fitted: &[vec![]], script: None, tolerance: TOLERANCE };
        let (read, limited) = super::read(&search, &mut Room::new(1), false, || vec![sans()]).unwrap();
        (texts(&read), limited)
    };
    assert_eq!(read(1), (vec![(0, "do".to_string())], false));
    // Each copy has at least one contour.
    assert_eq!(read(super::MAX_SPLIT_CONTOURS + 1), (vec![], true));
}

#[test]
fn a_stroked_shape_becomes_no_type_but_its_fonts_are_found() {
    let (d, ids) = document(1);
    let mut stroked = outline(ids[0], touching("do", 36.0));
    // The document's rectangle has a stroke.
    stroked.appearance = (*d.node(ids[0]).unwrap().appearance).clone();
    assert!(!matches!(stroked.appearance.stroke_paint(), vectorcraft_color::Paint::None));
    let pieces = [stroked];
    let search = Search { db: bundled(), d: &d, pieces: &pieces, fitted: &[vec![]], script: None, tolerance: TOLERANCE };
    let read = |any_paint: bool| texts(&super::read(&search, &mut Room::new(1), any_paint, || vec![sans()]).unwrap().0);
    assert_eq!(read(false), vec![]);
    assert_eq!(read(true), [(0, "do".to_string())]);
}

#[test]
fn an_outline_too_complex_to_split_is_reported() {
    let mut path = BezPath::new();
    path.move_to((0.0, 0.0));
    for k in 0..MAX_SPLIT_ELEMENTS {
        path.line_to((k as f64, if k % 2 == 0 { 10.0 } else { 20.0 }));
    }
    path.close_path();
    let mut room = Room::new(1);
    let before = room.parts;
    let (read, limited) = read_paths(&[path], TOLERANCE, &mut room);
    assert!(read.is_empty() && limited);
    assert_eq!(room.parts, before, "it is not measured");
}

#[test]
fn united_letters_take_the_font_most_other_shapes_match() {
    let serif = bundled().face("Source Serif 4", "Regular").unwrap();
    let (first, second) = (sans().id(), serif.id());
    for (votes, face) in [(vec![], first), (vec![(second, 2, 0.0)], second), (vec![(second, 2, 0.0), (first, 3, 0.1)], first)] {
        let (mut read, _) = read_paths(&[touching("do", 36.0)], TOLERANCE, &mut Room::new(1));
        for (_, ms) in read.iter_mut().flat_map(|u| &mut u.letters) {
            // The same letter in the serif, a little farther off.
            let other = GlyphMatch { face: serif.clone(), residual: ms[0].residual + 0.001, ..ms[0].clone() };
            ms.push(other);
        }
        let mut found = vec![vec![]];
        assert_eq!(into_found(read, &votes, &mut found).into_iter().collect::<Vec<_>>(), [0]);
        // A letter keeps every glyph of the font that fits it: the o is also the Cyrillic and the Greek one.
        let faces: Vec<Vec<u32>> =
            found[0].iter().map(|ms| ms.iter().map(|m| m.face.id()).collect::<BTreeSet<u32>>().into_iter().collect()).collect();
        assert_eq!(faces, [[face], [face]], "{votes:?}");
    }
}

#[test]
fn a_line_allows_for_united_letters_only_in_outlines() {
    let ink = glyph('n', 36.0);
    let (drawn, traced) = (outline(NodeId(1), ink.clone()), piece(0, ink));
    assert_eq!(line_slack(&drawn, 0.0, Some(0.02)), 0.02);
    assert_eq!(line_slack(&drawn, 0.03, Some(0.02)), 0.03);
    assert_eq!(line_slack(&drawn, 0.0, None), 0.0);
    assert_eq!(line_slack(&traced, 0.01, Some(0.02)), 0.01);
}

#[test]
fn stacked_lines_share_a_block_only_at_equal_slack() {
    let (read, limited) = read_paths(&[touching("do", 36.0)], TOLERANCE, &mut Room::new(1));
    assert!(!limited);
    let (ink, matches) = &read[0].letters[0];
    let top = outline(NodeId(1), ink.clone());
    let bottom = outline(NodeId(2), Affine::translate((0.0, 45.0)) * ink.clone());
    let mut next = matches[0].clone();
    next.origin.y += 45.0;
    for (first, second) in [(0.0, 0.0), (TOLERANCE, TOLERANCE), (TOLERANCE, 0.0), (0.0, TOLERANCE)] {
        let mut block = Block::new(new_line(&top, &matches[0], vec![], first));
        let line = new_line(&bottom, &next, vec![], second);
        assert_eq!(block.take(line, |_, _| true).is_none(), first == second);
    }
}

#[test]
fn a_translucent_shape_is_not_set_by_several_lines() {
    let ink = glyph('n', 36.0);
    let translucent = Piece { opacity: 0.5, ..outline(NodeId(1), ink.clone()) };
    let opaque = outline(NodeId(2), ink);
    let (one, two) = (NodeId(1), NodeId(2));
    let united = [translucent, opaque];
    let dropped = painted_apart(&[vec![one, one], vec![two], vec![two]], united.iter());
    assert!(dropped.is_empty(), "one line sets the translucent shape, and the opaque one paints the same: {dropped:?}");
    let mut dropped: Vec<usize> = painted_apart(&[vec![one], vec![two], vec![two, one]], united.iter()).into_iter().collect();
    dropped.sort_unstable();
    assert_eq!(dropped, [0, 2]);
}
