use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, OnceLock};

use craft_geom::{FillRule, PathData};
use kurbo::{Affine, BezPath, Point, Rect, Shape as _};
use serde_json::json;
use vectorcraft_doc::{Document, NodeId};
use vectorcraft_text::retype::{GlyphMatch, MAX_NEAR_KEYS, NEAR_FITS, RetypeIndex, Script};
use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, FontFace, build_file_font};

use super::{
    COMPARED, Cut, FaceFit, Fit, Fitted, Letter, MAX_CUT_PARTS, MAX_RUNS, MAX_VALLEYS, Near, Part, PartReading, Piece, RUN_OUTLINES, Reading, Room,
    Run, Search, Step, Touching, anchors, best_row, column_ink, cut_parts, fitted, near_keys, on_one_line, prefer_whole_glyphs, preferred_face, read,
    read_batch, read_latin, reading_from_fits, reading_of, runs, separated, unread_ink,
};
use crate::Session;

const TOLERANCE: f64 = super::super::image::DEFAULT_TOLERANCE;

/// The bundled fonts alone: a copy of one that another test adds ties with its original.
pub(in super::super) fn bundled() -> &'static FontDb {
    static DB: OnceLock<FontDb> = OnceLock::new();
    DB.get_or_init(|| FontDb::with_font_dirs(vec![]))
}

pub(in super::super) fn sans() -> Arc<FontFace> {
    bundled().face("Source Sans 3", "Regular").unwrap()
}

fn document() -> Arc<Document> {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s.doc().unwrap().doc.clone()
}

/// Letter `n` of an image, with the ink `path`.
pub(in super::super) fn piece(n: u64, path: BezPath) -> Piece {
    Piece {
        id: NodeId(1000 + n),
        parent: None,
        after_barrier: n == 0,
        path,
        nonzero: false,
        filled: true,
        appearance: vectorcraft_doc::Appearance::default(),
        opacity: 1.0,
        blend: vectorcraft_color::BlendMode::Normal,
        keeps_outline: false,
        image: Some(NodeId(999)),
        other: None,
        sampled: None,
    }
}

/// `ch` of Source Sans 3 Regular at `size` points, its baseline start at 0, 0.
pub(in super::super) fn glyph(ch: char, size: f64) -> BezPath {
    let face = sans();
    let gid = face.mapped_chars().iter().find(|(c, _)| *c == ch).unwrap().1;
    Affine::scale(size / face.units_per_em()) * (*bundled().outline(&face, gid)).clone()
}

/// The face of a font that draws each of `chars` as `outline` (thousandths of an em, y down), with the database that holds it.
pub(in super::super) fn drawn_alike(chars: impl IntoIterator<Item = char>, outline: &BezPath) -> (FontDb, Arc<FontFace>) {
    let outline = Affine::FLIP_Y * outline.clone();
    let glyphs: Vec<FileGlyph> = chars.into_iter().map(|ch| FileGlyph { ch, outline: outline.clone(), advance: 600.0 }).collect();
    let info = FileFontInfo { family: "Alike".into(), style: "Regular".into(), ..Default::default() };
    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(build_file_font(&info, &glyphs).unwrap()), 1);
    let face = db.face("Alike", "Regular").unwrap();
    (db, face)
}

/// The ink of `text`'s letters at `size` points on one baseline, each one reaching a hundredth of
/// the size into the one before it.
pub(in super::super) fn touching(text: &str, size: f64) -> BezPath {
    let mut ink = PathData::default();
    for ch in text.chars() {
        let next = glyph(ch, size);
        let x = ink.control_bounds().map_or(0.0, |b| b.x1 - next.bounding_box().x0 - size / 100.0);
        let next = PathData::from_bezpath(&(Affine::translate((x, 0.0)) * next));
        ink = craft_pathops::boolean(&ink, FillRule::NonZero, &next, FillRule::NonZero, craft_pathops::BoolOp::Union);
    }
    ink.to_bezpath()
}

/// What `pieces` read as in Source Sans 3 Regular, `fitted` giving the faces each fits already.
fn read_in_sans(pieces: &[Piece], fitted: &[Fitted]) -> Vec<Touching> {
    let d = document();
    let search = Search { db: bundled(), d: &d, pieces, fitted, script: None, tolerance: TOLERANCE };
    let (read, truncated) = read(&search, &mut Room::new(pieces.len()), || vec![sans()]).unwrap();
    assert!(!truncated);
    read
}

/// The number of each part read, with its letters.
fn texts(read: &[Touching]) -> Vec<(usize, String)> {
    read.iter().map(|t| (t.piece, t.letters.iter().map(|l| l.matches[0].ch).collect())).collect()
}

#[test]
fn an_outline_that_crosses_its_columns_too_often_is_not_measured() {
    // Lines from side to side, 1,024 columns wide: each crosses all of them.
    let zigzag = |lines: usize| {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        for k in 1..=lines {
            path.line_to((if k % 2 == 1 { 800.0 } else { 0.0 }, 100.0 * k as f64 / lines as f64));
        }
        path.close_path();
        path
    };
    let measured = |lines: usize| column_ink(&zigzag(lines), Rect::new(0.0, 0.0, 800.0, 100.0)).map(|ink| ink.len());
    assert_eq!([measured(200), measured(300)], [Some(1024), None]);
    // The rest of an outline past the limit is not read.
    let path = zigzag(3000);
    let mut read = 0;
    let ink = super::ink_from(path.iter().inspect(|_| read += 1), 100.0, 0.0, 800.0 / 1024.0, 1024.0);
    assert_eq!(ink, None);
    assert!(read < 300, "{read} of {} elements read", path.elements().len());
}

#[test]
fn a_part_is_read_as_its_letters_from_the_left() {
    let pieces = [piece(0, touching("do", 36.0)), piece(1, touching("bod", 24.0))];
    let read = read_in_sans(&pieces, &[vec![], vec![]]);
    assert_eq!(texts(&read), [(0, "do".to_string()), (1, "bod".to_string())]);
    // Each letter is matched at the size and on the baseline of the others.
    for (t, size) in read.iter().zip([36.0, 24.0]) {
        for m in t.letters.iter().map(|l| &l.matches[0]) {
            assert!((m.scale * 1000.0 - size).abs() < size * 0.03 && m.origin.y.abs() < size * 0.03, "{} at {:?}", m.scale, m.origin);
        }
    }
}

#[test]
fn many_fonts_are_compared_by_their_latin_characters_first() {
    let d = document();
    let faces = bundled().loaded_faces();
    assert!(faces.len() * RUN_OUTLINES > NEAR_FITS, "{} fonts have more outlines than a run is compared with", faces.len());
    let read_with = |text: &str, faces: &[Arc<FontFace>]| {
        let pieces = [piece(0, touching(text, 36.0))];
        let search = Search { db: bundled(), d: &d, pieces: &pieces, fitted: &[vec![]], script: None, tolerance: TOLERANCE };
        let (read, _) = read(&search, &mut Room::new(1), || faces.to_vec()).unwrap();
        let [part] = <[Touching; 1]>::try_from(read).unwrap_or_else(|read| panic!("{text}: {} parts are read", read.len()));
        part.letters
    };
    let others = |letters: &[Letter]| letters.iter().flat_map(|l| &l.matches).filter(|m| !Script::Roman.has(m.ch)).count();
    // One font has room for all its characters: the o is also the Cyrillic and the Greek one.
    assert!(others(&read_with("do", &[sans()])) > 0);
    assert_eq!(others(&read_with("do", &faces)), 0, "letters that Latin reads take no comparison with other characters");
    // What Latin does not read is compared with every character.
    let letters = read_with("жд", &faces);
    assert_eq!(letters.len(), 2);
    assert!(letters.iter().zip("жд".chars()).all(|(l, ch)| l.matches.iter().any(|m| m.ch == ch)));
}

#[test]
fn a_glyph_of_another_script_is_not_cut_into_latin_letters() {
    let d = document();
    let pieces = [piece(0, glyph('ж', 36.0)), piece(1, touching("do", 36.0))];
    let search = Search { db: bundled(), d: &d, pieces: &pieces, fitted: &[vec![], vec![]], script: None, tolerance: TOLERANCE };
    // Both parts, as if Latin letters read them in two.
    let mut read = [0, 1].map(|piece| {
        let borders = vec![0.0, 10.0, 20.0];
        let part = Part { piece, turn: 0.0, height: 24.0, borders, runs: vec![], faces: vec![], beside: vec![], limited: false };
        let reading = Reading { spans: vec![(0, 1), (1, 2)], worst: 0.01, lines: vec![], lines_omitted: false, whole: vec![] };
        (part, PartReading { best: Some(reading), incomplete: false })
    });
    let unknown = prefer_whole_glyphs(&search, &mut read, &bundled().loaded_faces(), None).unwrap();
    assert!(unknown.is_empty(), "no limit is reached");
    let [zhe, cut] = read.map(|(_, reading)| reading.best.unwrap());
    assert_eq!(zhe.spans, [(0, 2)]);
    assert!(zhe.whole.iter().any(|m| m.ch == 'ж' && m.face.id() == sans().id()));
    assert_eq!(cut.spans, [(0, 1), (1, 2)], "the d and the o stay cut");
}

#[test]
fn a_whole_latin_glyph_gives_way_to_a_closer_one_of_another_script() {
    let d = document();
    let pieces = [piece(0, glyph('ж', 36.0)), piece(1, touching("do", 36.0))];
    let search = Search { db: bundled(), d: &d, pieces: &pieces, fitted: &[vec![], vec![]], script: None, tolerance: TOLERANCE };
    let part = |piece| {
        let borders = vec![0.0, 10.0, 20.0];
        Part { piece, turn: 0.0, height: 24.0, borders, runs: vec![], faces: vec![], beside: vec![], limited: false }
    };
    // The first part as if a Latin letter fitted it whole, and the second as if two did.
    let latin = || {
        let whole = vec![GlyphMatch { residual: TOLERANCE, ..n_match(sans()) }];
        let whole = Reading { spans: vec![(0, 2)], worst: TOLERANCE, lines: vec![], lines_omitted: false, whole };
        let split = Reading { spans: vec![(0, 1), (1, 2)], worst: 0.01, lines: vec![], lines_omitted: false, whole: vec![] };
        [(part(0), whole), (part(1), split)].map(|(part, best)| (part, PartReading { best: Some(best), incomplete: false }))
    };
    let mut read = latin();
    read[0].1.incomplete = true;
    assert!(prefer_whole_glyphs(&search, &mut read, &bundled().loaded_faces(), None).unwrap().is_empty());
    assert!(read[0].1.incomplete, "a limit that the Latin characters reached stays known");
    let chars: Vec<char> = read[0].1.best.as_ref().unwrap().whole.iter().map(|m| m.ch).collect();
    assert_eq!((chars.first(), chars.last()), (Some(&'ж'), Some(&'n')), "the closest one comes first");
    // Without a comparison left, the whole glyph stays, and the letters of the other part are unsure.
    let mut near = Near::left(&[], &[]);
    near.work = 0;
    let mut read = latin();
    let unknown = prefer_whole_glyphs(&search, &mut read, &bundled().loaded_faces(), Some(&mut near)).unwrap();
    assert_eq!(unknown, HashSet::from([1]));
    let kept = &read[0].1;
    assert!(kept.incomplete && kept.best.as_ref().unwrap().whole.iter().map(|m| m.ch).eq(['n']));
}

#[test]
fn latin_letters_leave_half_of_the_shared_comparisons() {
    let d = document();
    let pieces = [piece(0, touching("жд", 36.0))];
    let search = Search { db: bundled(), d: &d, pieces: &pieces, fitted: &[vec![]], script: None, tolerance: TOLERANCE };
    let mut room = Room::new(1);
    let (parts, _) = cut_parts(&search, &mut room).unwrap();
    assert_eq!(parts.len(), 1);
    let mut near = Near::left(&[], &[]);
    near.work = 2000;
    let (read, left) = read_latin(&search, &mut room, parts, &bundled().loaded_faces(), None, Some(&mut near)).unwrap();
    assert_eq!((read.len(), left.len(), near.work), (0, 1, 1000));
}

#[test]
fn only_latin_readings_of_an_unread_outline_are_read_again() {
    let cut = |piece| Cut::from_fits(piece, vec![], TOLERANCE);
    let (mut known, mut latin) = (vec![cut(0)], vec![cut(1), cut(2)]);
    let again = unread_ink(&|cuts| cuts.keys().copied().filter(|piece| *piece < 2).collect(), &mut known, &mut latin);
    assert_eq!(again.iter().map(|part| part.piece).collect::<Vec<_>>(), [1]);
    assert_eq!([known, latin].map(|cuts| cuts.iter().map(Cut::piece).collect::<Vec<_>>()), [[0], [2]]);
}

#[test]
fn of_fonts_about_as_close_the_first_one_compared_is_set() {
    let [first, second, third] = [("Source Sans 3", "Regular"), ("Source Serif 4", "Regular"), ("Source Sans 3", "Bold")]
        .map(|(family, style)| bundled().face(family, style).unwrap());
    let order = [first.id(), second.id(), third.id()];
    let fit = |face: &Arc<FontFace>, residual| GlyphMatch { residual, ..n_match(face.clone()) };
    let set = |letters: &[Vec<GlyphMatch>], order: &[u32]| preferred_face(letters.iter().map(Vec::as_slice), order, TOLERANCE);
    // The letter furthest from its glyph tells how close a font is; the second font's is 0.001 closer.
    let near = [vec![fit(&first, 0.004), fit(&second, 0.009)], vec![fit(&second, 0.002), fit(&first, 0.010)]];
    assert_eq!(set(&near, &order), Some(first.id()));
    assert_eq!(set(&near, &[second.id(), first.id()]), Some(second.id()));
    // A font that is clearly closer is taken wherever it comes.
    let far = [vec![fit(&first, 0.004), fit(&second, 0.004)], vec![fit(&first, 0.012), fit(&second, 0.004)]];
    assert_eq!(set(&far, &order), Some(second.id()));
    // A font without a glyph for one of the letters is not taken.
    let partial = [vec![fit(&first, 0.001), fit(&third, 0.004)], vec![fit(&third, 0.004)]];
    assert_eq!(set(&partial, &order), Some(third.id()));
    assert_eq!(set(&[vec![fit(&first, 0.001)], vec![fit(&third, 0.001)]], &order), None);
}

#[test]
fn a_part_that_fits_a_glyph_is_never_cut() {
    let pieces = [piece(0, touching("do", 36.0))];
    assert_eq!(read_in_sans(&pieces, &[vec![]]).len(), 1, "the same ink that fits no glyph is cut");
    let before = COMPARED.get();
    assert!(read_in_sans(&pieces, &[vec![FaceFit { face: sans(), residual: 0.02, character: true }]]).is_empty());
    assert_eq!(COMPARED.get(), before, "nothing of it is compared");
}

#[test]
fn a_part_takes_the_size_and_baseline_of_the_letters_beside_it() {
    let beside = |size: f64, down: f64| {
        let part = touching("do", 36.0);
        let x = part.bounding_box().x1 + 4.0;
        let pieces = [piece(0, part), piece(1, Affine::translate((x, down)) * glyph('n', size))];
        texts(&read_in_sans(&pieces, &[vec![], vec![FaceFit { face: sans(), residual: 0.0, character: true }]]))
    };
    assert_eq!(beside(36.0, 0.0), [(0, "do".to_string())]);
    assert_eq!(beside(30.0, 0.0), [], "a letter of another size");
    assert_eq!(beside(36.0, 5.0), [], "a letter on another baseline");
}

fn n_match(face: Arc<FontFace>) -> GlyphMatch {
    let gid = face.mapped_chars().iter().find(|(c, _)| *c == 'n').unwrap().1;
    GlyphMatch {
        scale: 36.0 / face.units_per_em(),
        face,
        gid,
        ch: 'n',
        angle: 0.0,
        origin: Point::ZERO,
        residual: 0.0,
        exact: false,
        contours: 1,
        alts: vec![],
        alt_residuals: vec![],
        pose_residual: 0.0,
        spread: 10.0,
    }
}

#[test]
fn each_letter_must_agree_with_the_first_even_with_a_beside_anchor() {
    let anchor = n_match(sans());
    let reading = |first, second| {
        let fit = |from, to, glyph| Fit { step: Step { from, to, residual: 0.0 }, glyph };
        let fits = [fit(0, 1, first), fit(1, 2, second)];
        reading_from_fits(&[0.0, 20.0, 40.0], &fits, Some(std::slice::from_ref(&anchor)), TOLERANCE)
    };
    let pc = piece(0, glyph('n', 36.0));
    let second = GlyphMatch { origin: Point::new(20.0, 0.0), ..anchor.clone() };
    let line = super::super::new_line(&pc, &anchor, vec![], TOLERANCE);
    assert!(line.continues(&pc, &second));
    assert!(reading(anchor.clone(), second.clone()).is_some());
    for (size, turn, baseline) in [(0.02, 0.0, 0.0), (0.0, 0.02, 0.0), (0.0, 0.0, 1.2)] {
        let first = GlyphMatch { scale: anchor.scale * (1.0 - size), angle: -turn, origin: Point::new(0.0, -baseline), ..anchor.clone() };
        let next = GlyphMatch { scale: anchor.scale * (1.0 + size), angle: turn, origin: Point::new(20.0, baseline), ..second.clone() };
        assert!(on_one_line(&anchor, &first, TOLERANCE) && on_one_line(&anchor, &next, TOLERANCE));
        let line = super::super::new_line(&pc, &first, vec![], TOLERANCE);
        assert!(!line.continues(&pc, &next));
        assert!(reading(first, next).is_none());
    }
}

#[test]
fn each_beside_letter_must_match_the_anchor_face() {
    let d = document();
    let n = glyph('n', 36.0);
    let pieces = [piece(0, n.clone()), piece(1, Affine::translate((20.0, 0.0)) * n.clone()), piece(2, glyph('i', 36.0))];
    let search = Search { db: bundled(), d: &d, pieces: &pieces, fitted: &[], script: None, tolerance: TOLERANCE };
    let face = sans();
    let index = RetypeIndex::build_near_in(bundled(), vec![face.clone()], &BTreeSet::new(), &[super::near_key(&n).unwrap()], None);
    let mut part = Part { piece: 0, turn: 0.0, height: 24.0, borders: vec![], runs: vec![], faces: vec![face], beside: vec![0, 1], limited: false };
    assert!(!anchors(&search, &part, &index).is_empty());
    for beside in [vec![0, 2], vec![2, 1]] {
        part.beside = beside;
        assert!(anchors(&search, &part, &index).is_empty());
    }
}

#[test]
fn a_majority_of_beside_letters_sets_the_anchor_line() {
    let d = document();
    let pieces = [
        piece(0, touching("do", 36.0)),
        piece(1, Affine::translate((40.0, 0.0)) * glyph('n', 36.0)),
        piece(2, Affine::translate((60.0, 0.0)) * glyph('B', 36.0)),
        piece(3, Affine::translate((80.0, -6.0)) * glyph('n', 18.0)),
    ];
    let search = Search { db: bundled(), d: &d, pieces: &pieces, fitted: &[], script: None, tolerance: TOLERANCE };
    let face = sans();
    let keys: Vec<_> = pieces[1..].iter().map(|pc| super::near_key(&pc.path).unwrap()).collect();
    let index = RetypeIndex::build_near_in(bundled(), vec![face.clone()], &BTreeSet::new(), &keys, None);
    let (faces, beside) = (vec![face], vec![3]);
    let mut part = Part { piece: 0, turn: 0.0, height: 24.0, borders: vec![], runs: vec![], faces, beside, limited: false };
    assert!(!anchors(&search, &part, &index).is_empty(), "the raised letter matches on its own");
    for beside in [vec![3, 1, 2], vec![1, 3, 2], vec![1, 2, 3]] {
        part.beside = beside;
        let line = anchors(&search, &part, &index);
        assert!(!line.is_empty(), "no anchors with beside letters {:?}", part.beside);
        for m in &line {
            assert!(m.origin.y.abs() < 2.0, "baseline at {:?}", m.origin);
            assert!((m.scale * m.face.units_per_em() - 36.0).abs() < 2.0, "scale {}", m.scale);
        }
    }
    part.beside = vec![1, 3];
    assert!(anchors(&search, &part, &index).is_empty());
}

#[test]
fn every_beside_letter_most_others_agree_with_is_an_anchor() {
    let d = document();
    // Baselines 1.3 points apart agree at this size, and those 2.6 points apart do not.
    let raised = |n: u64, up: f64| piece(n, Affine::translate((20.0 * n as f64, -up)) * glyph('n', 36.0));
    let pieces = [raised(0, 0.0), raised(1, 1.3), raised(2, 2.6)];
    let search = Search { db: bundled(), d: &d, pieces: &pieces, fitted: &[], script: None, tolerance: TOLERANCE };
    let face = sans();
    let keys = [super::near_key(&pieces[0].path).unwrap()];
    let index = RetypeIndex::build_near_in(bundled(), vec![face.clone()], &BTreeSet::new(), &keys, None);
    let (faces, beside) = (vec![face], vec![0, 1, 2]);
    let part = Part { piece: 0, turn: 0.0, height: 24.0, borders: vec![], runs: vec![], faces, beside, limited: false };
    let line = anchors(&search, &part, &index);
    for y in [0.0, -1.3, -2.6] {
        assert!(line.iter().any(|m| (m.origin.y - y).abs() < 0.3), "no anchor on the baseline {y}");
    }
}

#[test]
fn a_whole_glyph_in_an_images_matched_face_takes_precedence_over_its_runs() {
    let d = document();
    let pieces = [piece(0, glyph('m', 36.0)), comb(1, 12)];
    let search = Search { db: bundled(), d: &d, pieces: &pieces, fitted: &[vec![], vec![]], script: None, tolerance: TOLERANCE };
    let face = sans();
    let mut part = Part {
        piece: 0,
        turn: 0.0,
        height: 24.0,
        borders: vec![0.0, 20.0, 40.0],
        runs: vec![Run { from: 0, to: 1, path: glyph('d', 36.0) }, Run { from: 1, to: 2, path: Affine::translate((20.0, 0.0)) * glyph('o', 36.0) }],
        faces: vec![],
        beside: vec![],
        limited: false,
    };
    let (keys, complete) = near_keys(&search, std::slice::from_ref(&part), MAX_NEAR_KEYS, None);
    assert_eq!(complete, 1);
    let index = RetypeIndex::build_near_in(bundled(), vec![face.clone()], &BTreeSet::new(), &keys, None);
    let before = COMPARED.get();
    let open = reading_of(&search, &part, &index).unwrap();
    assert_eq!(COMPARED.get() - before, 1, "only the whole path is compared");
    assert_eq!(open.spans, [(0, 2)]);
    part.faces = vec![face];
    let whole = reading_of(&search, &part, &index).unwrap();
    part.piece = 1;
    let split = reading_of(&search, &part, &index).unwrap();
    assert_eq!(split.spans, [(0, 1), (1, 2)]);
    part.piece = 0;
    let letters = split.or_closer(whole).letters(&search, &part).unwrap();
    let [letter] = letters.as_slice() else { panic!("expected one letter") };
    assert_eq!(letter.path, pieces[0].path);
    assert!(letter.matches.iter().any(|m| m.ch == 'm' && m.face.id() == sans().id()));
}

#[test]
fn touching_letters_are_read_in_a_font_that_draws_many_characters_alike() {
    let (db, face) = drawn_alike(('\u{A000}'..).take(64), &glyph('d', 1000.0));
    let d = document();
    // The whole part has one contour, and the glyphs of the font have two. Five letters that each keep all
    // 64 glyphs make 64 lines of 257 fits, more than are saved for a part.
    let pieces = [comb(0, 12)];
    let search = Search { db: &db, d: &d, pieces: &pieces, fitted: &[vec![]], script: None, tolerance: TOLERANCE };
    for faces in [vec![], vec![face.clone()]] {
        let part = Part {
            piece: 0,
            turn: 0.0,
            height: 24.0,
            borders: (0..=5).map(|k| 20.0 * f64::from(k)).collect(),
            runs: (0..5).map(|k| Run { from: k, to: k + 1, path: Affine::translate((20.0 * k as f64, 0.0)) * glyph('d', 36.0) }).collect(),
            faces,
            beside: vec![],
            limited: false,
        };
        let (keys, complete) = near_keys(&search, std::slice::from_ref(&part), MAX_NEAR_KEYS, None);
        assert_eq!(complete, 1);
        let index = RetypeIndex::build_near_in(&db, vec![face.clone()], &BTreeSet::new(), &keys, None);
        let letters = reading_of(&search, &part, &index).and_then(|reading| reading.letters(&search, &part));
        assert_eq!(letters.map(|letters| letters.len()), Some(5), "{} faces", part.faces.len());
    }
}

#[test]
fn conversion_uses_one_face_for_all_letters_of_a_part() {
    let closest = sans();
    let voted = bundled().face("Source Sans 3", "Bold").unwrap();
    let missing = bundled().face("Source Serif 4", "Regular").unwrap();
    let mut part = Part {
        piece: 0,
        turn: 0.0,
        height: 24.0,
        borders: vec![],
        runs: vec![],
        faces: vec![missing, voted.clone(), closest.clone()],
        beside: vec![],
        limited: false,
    };
    let ink = glyph('n', 36.0);
    for expected in [voted.id(), closest.id()] {
        let letters = [0.0, 20.0]
            .into_iter()
            .map(|x| Letter {
                path: Affine::translate((x, 0.0)) * ink.clone(),
                matches: [closest.clone(), voted.clone()].map(|face| GlyphMatch { origin: Point::new(x, 0.0), ..n_match(face) }).into(),
            })
            .collect::<Vec<_>>();
        let conversion_face = part.conversion_face(&letters).unwrap();
        let separated = separated(vec![piece(0, ink.clone())], vec![Touching { piece: 0, letters, conversion_face }], None);
        assert_eq!(separated.matches.len(), 2);
        assert!(separated.matches.iter().flatten().all(|ms| ms.len() == 2));
        let mut found = vec![vec![]];
        let _ = separated.renumbered(&mut found);
        let faces: Vec<_> = found.iter().flatten().flatten().map(|m| m.face.id()).collect();
        assert_eq!(faces, [expected, expected]);
        part.faces.clear();
    }
}

/// The matches follow the new piece numbers, and only the letters cut from a part are marked as split.
#[test]
fn renumbering_marks_only_letters_cut_from_a_part() {
    let ink = glyph('n', 36.0);
    let pieces = (0..4).map(|i| piece(i, ink.clone())).collect();
    let face = sans();
    let letter = || Letter { path: ink.clone(), matches: vec![n_match(face.clone())] };
    let read = vec![
        Touching { piece: 1, letters: vec![letter(), letter()], conversion_face: face.id() },
        Touching { piece: 2, letters: vec![letter()], conversion_face: face.id() },
    ];
    // Each piece matches one glyph, whose id is the piece's number.
    let mut found: Vec<_> = (0..4).map(|gid| vec![vec![GlyphMatch { gid, ..n_match(face.clone()) }]]).collect();
    let (pieces, split_letters) = separated(pieces, read, None).renumbered(&mut found);
    assert_eq!(pieces.len(), 5);
    assert_eq!(split_letters, HashSet::from([pieces[1].id, pieces[2].id]));
    let n = n_match(face).gid;
    assert_eq!(found.iter().map(|parts| parts[0][0].gid).collect::<Vec<_>>(), [0, n, n, n, 3]);
}

#[test]
fn split_letter_ids_are_distinct_beside_a_high_outline_id() {
    let ink = glyph('n', 36.0);
    let outline = Piece { id: NodeId(u64::MAX - 1), image: None, ..piece(0, ink.clone()) };
    let pieces = vec![outline, piece(1, touching("nn", 36.0))];
    let face = sans();
    let letter = || Letter { path: ink.clone(), matches: vec![n_match(face.clone())] };
    let read = vec![Touching { piece: 1, letters: vec![letter(), letter()], conversion_face: face.id() }];

    let out = separated(pieces, read, None);
    assert_eq!(out.pieces.len(), 3);
    assert_eq!(out.pieces.iter().map(|pc| pc.id).collect::<HashSet<_>>().len(), 3);
}

#[test]
fn area_keeps_only_split_letters_centered_inside_it() {
    let face = sans();
    let left = Rect::new(0.0, 0.0, 12.0, 10.0).to_path(0.1);
    let right = Rect::new(12.0, 0.0, 20.0, 10.0).to_path(0.1);
    let part = Rect::new(0.0, 0.0, 20.0, 10.0).to_path(0.1);
    let area = Rect::new(9.0, -1.0, 21.0, 11.0);
    assert!(area.contains(part.bounding_box().center()));
    let pieces = vec![piece(0, left.clone()), piece(1, part.clone()), piece(2, left.clone())];
    let letter = |path| Letter { path, matches: vec![n_match(face.clone())] };
    let read = vec![
        Touching { piece: 1, letters: vec![letter(left.clone()), letter(right.clone())], conversion_face: face.id() },
        Touching { piece: 2, letters: vec![letter(left.clone())], conversion_face: face.id() },
    ];
    let out = separated(pieces, read, Some(area));
    assert_eq!(out.from, [0, 1, 2]);
    assert_eq!(out.pieces.iter().map(|pc| &pc.path).collect::<Vec<_>>(), [&left, &right, &left]);
    assert_eq!(out.matches.iter().map(Option::is_some).collect::<Vec<_>>(), [false, true, true]);
    assert!(out.outside.is_empty(), "each part keeps a letter");
    // An area around the middle of the part, between the centers of its letters.
    let read = vec![Touching { piece: 1, letters: vec![letter(left.clone()), letter(right)], conversion_face: face.id() }];
    let out = separated(vec![piece(0, left), piece(1, part)], read, Some(Rect::new(9.0, -1.0, 11.0, 11.0)));
    assert_eq!((out.from, out.outside), (vec![0], vec![1]));
}

#[test]
fn area_counts_only_letters_centered_inside_it() {
    let face = sans();
    let left = Rect::new(0.0, 0.0, 12.0, 10.0).to_path(0.1);
    let right = Rect::new(12.0, 0.0, 20.0, 10.0).to_path(0.1);
    let letter = |path| Letter { path, matches: vec![n_match(face.clone())] };
    let part = Touching { piece: 0, letters: vec![letter(left), letter(right)], conversion_face: face.id() };

    assert_eq!(part.centered_letters(Some(Rect::new(9.0, -1.0, 21.0, 11.0))), 1);
    assert_eq!(part.centered_letters(Some(Rect::new(9.0, -1.0, 11.0, 11.0))), 0);
    assert_eq!(part.centered_letters(None), 2);
}

#[test]
fn letters_across_an_area_edge_leave_room_for_the_pieces_still_to_come() {
    let mut room = Room::new(0);
    room.pieces = 5;
    // Two letters fit beside three pieces, and one more does not.
    assert_eq!((room.take_beside(2, 3), room.pieces), (true, 3));
    assert_eq!((room.take_beside(1, 3), room.pieces), (false, 3));
    // A shape without a letter in the area takes nothing, also when more pieces are to come than fit.
    assert_eq!((room.take_beside(0, 4), room.pieces), (true, 3));
}

#[test]
fn a_cut_drops_small_contours_at_the_cut_and_keeps_the_dot_and_counter() {
    let mut path = BezPath::new();
    for b in [
        Rect::new(0.0, 0.0, 20.0, 100.0),
        Rect::new(9.0, 10.0, 10.0, 11.0),
        Rect::new(0.0, 110.0, 1.0, 111.0),
        Rect::new(39.0, 30.0, 41.0, 31.0),
        Rect::new(50.0, 0.0, 60.0, 100.0),
    ] {
        path.extend(b.to_path(0.1).iter());
    }
    let (runs, failed) = runs(&path, path.bounding_box(), &[0.0, 40.0, 60.0], vec![(0, 1)], 0.0);
    assert!(!failed);
    let ink = PathData::from_bezpath(&runs[0].path);
    assert_eq!(ink.subpaths.len(), 3);
    let centers: Vec<_> = ink
        .subpaths
        .iter()
        .map(|sub| {
            let mut contour = BezPath::new();
            sub.to_bezpath_into(&mut contour);
            contour.bounding_box().center()
        })
        .collect();
    assert!(centers.iter().any(|p| (p.y - 10.5).abs() < 0.1), "counter: {centers:?}");
    assert!(centers.iter().any(|p| (p.y - 110.5).abs() < 0.1), "dot: {centers:?}");
}

#[test]
fn combining_mark_fits_supply_neither_beside_letters_nor_font_votes() {
    let d = document();
    let regular = sans();
    let bold = bundled().face("Source Sans 3", "Bold").unwrap();
    let mark = GlyphMatch { ch: '\u{0301}', ..n_match(bold) };
    let near = |i, x| piece(i, Affine::translate((x, 0.0)) * comb(0, 2).path);
    let pieces = [comb(0, 2), near(1, 15.0), near(2, 30.0)];
    let fitted = [vec![], fitted(&[vec![mark.clone()]]), fitted(&[vec![mark, n_match(regular.clone())]])];
    let search = Search { db: bundled(), d: &d, pieces: &pieces, fitted: &fitted, script: None, tolerance: TOLERANCE };
    let (parts, _) = cut_parts(&search, &mut Room::new(pieces.len())).unwrap();
    let [part] = parts.as_slice() else { panic!("expected only the unmatched part") };
    assert_eq!(part.piece, 0);
    assert_eq!(part.beside, [2]);
    assert_eq!(part.faces.iter().map(|f| f.id()).collect::<Vec<_>>(), [regular.id()]);
}

/// Local votes can bring in a face outside the image's four, while an isolated part uses the image's order.
#[test]
fn the_faces_beside_each_part_come_before_the_images_faces() {
    let d = document();
    let regular = sans();
    let bold = bundled().face("Source Sans 3", "Bold").unwrap();
    let italic = bundled().face("Source Sans 3", "Italic").unwrap();
    let serif = bundled().face("Source Serif 4", "Regular").unwrap();
    let semibold = bundled().face("Source Sans 3", "Semibold").unwrap();
    let near = |i, x| piece(i, Affine::translate((x, 0.0)) * comb(0, 2).path);
    let pieces = [comb(0, 2), comb(1, 2), near(2, 20.0), near(3, 40.0), comb(5, 2), comb(6, 2)];
    let fit = |face: &Arc<FontFace>, residual| FaceFit { face: face.clone(), residual, character: true };
    let distant = vec![fit(&serif, 0.0), fit(&semibold, 0.0), fit(&regular, 0.0), fit(&italic, 0.0)];
    let fitted = [
        vec![],
        vec![],
        vec![fit(&regular, 0.03), fit(&bold, 0.03), fit(&italic, 0.01)],
        vec![fit(&regular, 0.03), fit(&bold, 0.01)],
        distant.clone(),
        distant,
    ];
    let search = Search { db: bundled(), d: &d, pieces: &pieces, fitted: &fitted, script: None, tolerance: TOLERANCE };
    let (parts, truncated) = cut_parts(&search, &mut Room::new(pieces.len())).unwrap();
    assert!(!truncated);
    let [near, alone] = parts.as_slice() else { panic!("expected two parts") };
    let ids = |part: &Part| part.faces.iter().map(|f| f.id()).collect::<Vec<_>>();
    assert_eq!(near.beside, [2, 3]);
    assert_eq!(ids(near), [bold.id(), regular.id(), italic.id(), serif.id()]);
    assert!(alone.beside.is_empty());
    assert_eq!(ids(alone), [regular.id(), italic.id(), serif.id(), semibold.id()]);
}

#[test]
fn the_closer_reading_is_taken_and_one_as_good_with_other_cuts_is_found() {
    let borders = [0.0, 10.0, 20.0, 30.0];
    let step = |from, to, residual| Step { from, to, residual };
    let ends = |row: Vec<Step>| row.iter().map(|s| s.to).collect::<Vec<_>>();
    let steps = [step(0, 1, 0.01), step(0, 2, 0.004), step(1, 3, 0.02), step(2, 3, 0.005)];
    let (worst, row) = best_row(&borders, &steps, None, 1.0).unwrap();
    assert_eq!((worst, ends(row)), (0.005, vec![2, 3]));
    let (rival, row) = best_row(&borders, &steps, Some(&[2, 3]), 1.0).unwrap();
    assert_eq!((rival, ends(row)), (0.02, vec![1, 3]), "the closest with another cut");
    assert!(best_row(&borders, &steps, Some(&[2, 3]), 15.0).is_none(), "a cut that near is the same one");
    // Of rows as close, the one of fewest letters; the row of three is still another reading.
    let steps = [step(0, 1, 0.01), step(1, 2, 0.01), step(1, 3, 0.01), step(2, 3, 0.01)];
    let (worst, row) = best_row(&borders, &steps, None, 1.0).unwrap();
    assert_eq!((worst, ends(row)), (0.01, vec![1, 3]));
    assert_eq!(best_row(&borders, &steps, Some(&[1, 3]), 1.0).map(|(worst, row)| (worst, ends(row))), Some((0.01, vec![1, 2, 3])));
    // The letters must reach the end.
    assert!(best_row(&borders, &steps[..2], None, 1.0).is_none());
}

#[test]
fn readings_in_two_groups_of_fonts_make_the_closer_one() {
    // Cuts 0.8 apart are the same at this height, and those 1.6 apart are not.
    let borders = vec![0.0, 10.0, 10.8, 11.6, 30.0];
    let part = Part { piece: 0, turn: 0.0, height: 10.0, borders, runs: vec![], faces: vec![], beside: vec![], limited: false };
    let reading = |cut, worst| {
        let spans = vec![(0, cut), (cut, 4)];
        let line = spans.iter().map(|&(from, to)| Fit { step: Step { from, to, residual: worst }, glyph: n_match(sans()) }).collect();
        Reading { spans, worst, lines: vec![line], lines_omitted: false, whole: vec![] }
    };
    // The closer one wins, whichever fonts are compared first.
    for (a, b) in [((1, 0.02), (3, 0.01)), ((3, 0.01), (1, 0.02))] {
        let both = reading(a.0, a.1).or_closer(reading(b.0, b.1));
        assert_eq!((&both.spans, both.worst), (&vec![(0, 3), (3, 4)], 0.01));
        assert!(!both.is_ambiguous(&part, 0.03));
        assert!(both.is_ambiguous(&part, 0.2), "with a tolerance that large the two are as good");
    }
    assert!(!reading(2, 0.011).or_closer(reading(1, 0.01)).is_ambiguous(&part, 0.03), "the same cuts");
    // A reading with the cuts of the one that was closest first still counts against the one that is.
    let first = reading(2, 0.011).or_closer(reading(1, 0.0115));
    assert!(!first.is_ambiguous(&part, 0.03));
    assert!(first.or_closer(reading(3, 0.01)).is_ambiguous(&part, 0.03));
}

#[test]
fn a_batch_with_missing_near_keys_reports_incomplete_parts_and_keeps_whole_glyphs() {
    let d = document();
    let ink = glyph('n', 36.0);
    let pieces = [piece(0, ink.clone()), piece(1, ink)];
    let search = Search { db: bundled(), d: &d, pieces: &pieces, fitted: &[vec![], vec![]], script: None, tolerance: TOLERANCE };
    let face = sans();
    let mut parts = [0, 1].map(|piece| Part {
        piece,
        turn: 0.0,
        height: 20.0,
        borders: vec![0.0, 10.0, 20.0],
        runs: vec![],
        faces: vec![face.clone()],
        beside: vec![],
        limited: false,
    });
    parts[1].runs.push(Run { from: 0, to: 1, path: Rect::new(0.0, 0.0, 1.0, 20.0).to_path(0.1) });
    let (keys, complete) = near_keys(&search, &parts, 1, None);
    assert_eq!(complete, 1);
    let index = RetypeIndex::build_near_in(bundled(), vec![face], &BTreeSet::new(), &keys, None);
    let mut readings = [PartReading::default(), PartReading::default()];
    let truncated = read_batch(&parts, &mut readings, complete, |part| (reading_of(&search, part, &index), false)).unwrap();
    assert!(truncated);
    assert!(!readings[0].incomplete);
    assert!(readings[1].incomplete);
    assert!(readings[1].best.as_ref().is_some_and(Reading::is_whole));
}

#[test]
fn a_spent_batch_drops_incomplete_split_readings_and_keeps_whole_glyphs() {
    let parts: Vec<_> = (0..4)
        .map(|piece| Part {
            piece,
            turn: 0.0,
            height: 10.0,
            borders: vec![0.0, 10.0, 20.0],
            runs: vec![],
            faces: vec![],
            beside: vec![],
            limited: false,
        })
        .collect();
    let whole = || Reading { spans: vec![(0, 2)], worst: 0.0, lines: vec![], lines_omitted: false, whole: vec![n_match(sans())] };
    let split = || {
        let fit = |from, to| Fit { step: Step { from, to, residual: 0.0 }, glyph: n_match(sans()) };
        Reading { spans: vec![(0, 1), (1, 2)], worst: 0.0, lines: vec![vec![fit(0, 1), fit(1, 2)]], lines_omitted: false, whole: vec![] }
    };
    let mut readings: [PartReading; 4] = std::array::from_fn(|_| PartReading::default());
    assert!(!read_batch(&parts, &mut readings, parts.len(), |part| (Some(if part.piece == 3 { whole() } else { split() }), false)).unwrap());
    let mut compared = vec![];
    let truncated = read_batch(&parts, &mut readings, parts.len(), |part| {
        compared.push(part.piece);
        (Some(split()), part.piece == 1)
    })
    .unwrap();
    assert!(truncated);
    assert_eq!(compared, [0, 1]);
    assert!(readings[0].best.is_some());
    assert!(readings[1].best.is_none() && readings[2].best.is_none());
    assert!(readings[3].best.as_ref().is_some_and(Reading::is_whole));
    let truncated =
        read_batch(&parts, &mut readings, parts.len(), |part| (Some(if part.piece == 2 { whole() } else { split() }), part.piece == 2)).unwrap();
    assert!(truncated);
    assert!(readings[1].best.is_none());
    assert!(readings[2].best.as_ref().is_some_and(Reading::is_whole));
}

#[test]
fn the_chosen_cuts_keep_fonts_that_preferred_other_cuts() {
    let early = sans();
    let late = bundled().face("Source Sans 3", "Bold").unwrap();
    let fit =
        |face: &Arc<FontFace>, from, to, residual| Fit { step: Step { from, to, residual }, glyph: GlyphMatch { residual, ..n_match(face.clone()) } };
    let borders = [0.0, 10.0, 20.0, 30.0];
    let earlier = [fit(&early, 0, 1, 0.02), fit(&early, 0, 2, 0.03), fit(&early, 1, 3, 0.02), fit(&early, 2, 3, 0.03)];
    let later = [fit(&late, 0, 2, 0.01), fit(&late, 2, 3, 0.01)];
    let first = reading_from_fits(&borders, &earlier, None, TOLERANCE).unwrap();
    let second = reading_from_fits(&borders, &later, None, TOLERANCE).unwrap();
    assert_eq!(first.spans, [(0, 1), (1, 3)]);
    let reading = first.or_closer(second);
    assert_eq!(reading.spans, [(0, 2), (2, 3)]);
    let matches = reading.matches();
    assert_eq!(matches.len(), 2);
    for glyphs in matches {
        assert_eq!(glyphs.iter().map(|m| m.face.id()).collect::<Vec<_>>(), [late.id(), early.id()]);
    }
}

#[test]
fn letters_far_along_the_row_do_not_set_the_size() {
    let part = touching("do", 36.0);
    let x = part.bounding_box().x1;
    let pieces = [
        piece(0, part),
        piece(1, Affine::translate((x + 4.0, 0.0)) * glyph('n', 36.0)),
        piece(2, Affine::translate((x + 200.0, 0.0)) * glyph('n', 30.0)),
    ];
    let fits = || vec![FaceFit { face: sans(), residual: 0.0, character: true }];
    assert_eq!(texts(&read_in_sans(&pieces, &[vec![], fits(), fits()])), [(0, "do".to_string())]);
}

#[test]
fn a_part_too_complex_to_cut_is_reported() {
    let d = document();
    let mut path = BezPath::new();
    path.move_to((0.0, 0.0));
    for k in 0..super::MAX_ELEMENTS {
        path.line_to((k as f64, f64::from(u8::from(k % 2 == 0)) * 10.0));
    }
    path.close_path();
    let search = Search { db: bundled(), d: &d, pieces: &[piece(0, path)], fitted: &[vec![]], script: None, tolerance: TOLERANCE };
    let (read, truncated) = read(&search, &mut Room::new(1), || vec![sans()]).unwrap();
    assert!(read.is_empty() && truncated);
}

/// A comb of `teeth` bars standing on one, `n` places down.
fn comb(n: u64, teeth: u32) -> Piece {
    let y = 100.0 * n as f64;
    let mut path = BezPath::new();
    path.move_to((0.0, y + 40.0));
    for k in 0..teeth {
        let x = f64::from(k) * 10.0;
        path.line_to((x, y));
        path.line_to((x + 4.0, y));
        if k + 1 < teeth {
            path.line_to((x + 4.0, y + 35.0));
            path.line_to((x + 10.0, y + 35.0));
        } else {
            path.line_to((x + 4.0, y + 40.0));
        }
    }
    path.close_path();
    piece(n, path)
}

#[test]
fn an_unread_part_over_the_valley_limit_is_reported() {
    let d = document();
    for (valleys, limited) in [(MAX_VALLEYS, false), (MAX_VALLEYS + 1, true)] {
        let pieces = [comb(0, valleys as u32 + 1)];
        let search = Search { db: bundled(), d: &d, pieces: &pieces, fitted: &[vec![]], script: None, tolerance: TOLERANCE };
        let (read, truncated) = read(&search, &mut Room::new(1), Vec::new).unwrap();
        assert!(read.is_empty());
        assert_eq!(truncated, limited);
    }
}

#[test]
fn a_page_of_parts_that_are_no_letters_is_compared_within_the_limits() {
    let d = document();
    let parts_of = |pieces: &[Piece]| {
        let fitted = vec![vec![]; pieces.len()];
        let search = Search { db: bundled(), d: &d, pieces, fitted: &fitted, script: None, tolerance: TOLERANCE };
        let (parts, _) = cut_parts(&search, &mut Room::new(pieces.len())).unwrap();
        let runs: usize = parts.iter().map(|p| p.runs.len()).sum();
        let before = COMPARED.get();
        let mut room = Room::new(pieces.len());
        let (_, truncated) = read(&search, &mut room, || vec![sans()]).unwrap();
        assert!(truncated, "the parts left out are reported");
        let compared = COMPARED.get() - before;
        // A second search of the command gets only what the first one left.
        let left = MAX_CUT_PARTS - parts.len();
        let (more, limited) = cut_parts(&search, &mut room).unwrap();
        assert!(more.len() <= left && limited, "{} parts are cut with room for {left}", more.len());
        (parts.len(), runs, parts.iter().map(|p| p.borders.len()).max().unwrap(), compared)
    };
    // Eleven narrow places each: only the narrowest are cut, and only the first parts are.
    let wide: Vec<Piece> = (0..20).map(|n| comb(n, 12)).collect();
    let (parts, runs, borders, compared) = parts_of(&wide);
    assert!((1..20).contains(&parts), "{parts} parts are cut");
    assert!(runs <= MAX_RUNS && borders <= 2 + 3 * MAX_VALLEYS, "{runs} pieces, {borders} borders");
    assert!((2 * parts..=parts + runs).contains(&compared), "{compared} comparisons of {parts} whole paths and {runs} runs");
    // One narrow place each: the number of parts is what stops it.
    let narrow: Vec<Piece> = (0..MAX_CUT_PARTS as u64 + 10).map(|n| comb(n, 2)).collect();
    let (parts, runs, _, compared) = parts_of(&narrow);
    assert_eq!(parts, MAX_CUT_PARTS);
    assert!(runs <= MAX_RUNS && (2 * parts..=parts + runs).contains(&compared), "{compared} comparisons of {parts} whole paths and {runs} runs");
}
