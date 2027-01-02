use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape as _, Vec2};
use vectorcraft_text::FontFace;
use vectorcraft_text::retype::{GlyphMatch, NEAR_WORK, RetypeIndex, near_key};

use super::super::touching::tests::{bundled, drawn_alike, piece};
use super::{Choice, FaceVote, Line, MAX_HELD, NodeId, Part, Piece, Reading, Scripts, Votes, is_combining_mark, is_solid, part_key};

const TOLERANCE: f64 = super::super::image::DEFAULT_TOLERANCE;

/// The size of the type that the shapes are glyphs of.
const SIZE: f64 = 36.0;

fn sans(style: &str) -> Arc<FontFace> {
    bundled().face("Source Sans 3", style).unwrap()
}

/// Glyph `ch` of `face` as the near match of a shape, its baseline start at `at`, turned by `degrees`.
fn near(face: &Arc<FontFace>, ch: char, at: Point, degrees: f64) -> GlyphMatch {
    let gid = face.glyph_for(ch);
    assert_ne!(gid, 0, "{ch} is in the font");
    let outline = bundled().outline_uncached(face, gid);
    let scale = SIZE / face.units_per_em();
    GlyphMatch {
        face: face.clone(),
        gid,
        ch,
        scale,
        angle: degrees.to_radians(),
        origin: at,
        residual: 0.01,
        exact: false,
        contours: outline.elements().iter().filter(|el| matches!(el, PathEl::MoveTo(_))).count(),
        alts: vec![],
        alt_residuals: vec![],
        pose_residual: 0.01,
        // About what the points along the outline have.
        spread: outline.bounding_box().size().to_vec2().hypot() * scale / 3.0,
    }
}

/// Glyph `ch` of `face` at [`SIZE`], its baseline start at `at`.
fn drawn(face: &Arc<FontFace>, ch: char, at: Point) -> BezPath {
    Affine::translate(at.to_vec2()) * Affine::scale(SIZE / face.units_per_em()) * bundled().outline_uncached(face, face.glyph_for(ch))
}

/// The I of `face` a little wider than it is, its baseline start at `at`.
fn bar(face: &Arc<FontFace>, at: Point) -> BezPath {
    Affine::translate(at.to_vec2()) * Affine::scale_non_uniform(1.01, 1.0) * drawn(face, 'I', Point::ORIGIN)
}

/// An index of the glyphs of `face` in the proportion of its [`bar`], with `work` comparisons.
fn index_of_bars(face: &Arc<FontFace>, work: u64) -> RetypeIndex {
    let key = near_key(&bar(face, Point::ORIGIN)).unwrap();
    RetypeIndex::build_near(bundled(), [face.clone()], &BTreeSet::new(), &[key]).with_near_work(work)
}

/// The lines that `shapes` make, each given as its outline and its near matches, in this order, with the glyphs of one
/// font looked up in `index`, and whether that is cut short for a shape.
fn read(shapes: &[(BezPath, Vec<GlyphMatch>)], index: &[RetypeIndex], votes: &[FaceVote]) -> (Vec<Line>, bool) {
    let (votes, scripts) = (Votes::new(votes), Scripts::default());
    let choice = Choice { votes: &votes, scripts: &scripts };
    let pieces: Vec<Piece> = shapes.iter().enumerate().map(|(n, (path, _))| piece(n as u64, path.clone())).collect();
    let mut reading = Reading::default();
    for (pc, (_, matches)) in pieces.iter().zip(shapes) {
        reading.add(Part::new(pc, matches, index, TOLERANCE, TOLERANCE, choice));
    }
    reading.end_line();
    let parts: Vec<Vec<NodeId>> = reading.parts.iter().map(|parts| parts.iter().map(|part| part.pc.id).collect()).collect();
    assert_eq!(parts, reading.lines.iter().map(|l| l.pieces.clone()).collect::<Vec<_>>(), "the shapes kept for each line");
    (reading.lines, reading.truncated)
}

/// The lines that `shapes` make, each given as its near matches alone, in this order.
fn lines(shapes: &[Vec<GlyphMatch>], votes: &[FaceVote]) -> Vec<Line> {
    let shapes: Vec<_> = shapes.iter().map(|matches| (BezPath::new(), matches.clone())).collect();
    read(&shapes, &[], votes).0
}

/// The character of each glyph of `lines`, and the style of each line.
fn glyphs(lines: &[Line]) -> String {
    let line = |l: &Line| l.matches.iter().map(|m| m.ch).chain([' ']).collect::<String>() + &l.face.style;
    lines.iter().map(line).collect::<Vec<_>>().join(", ")
}

#[test]
fn fonts_come_in_the_order_of_their_letters_and_then_of_their_distances() {
    let votes = Votes::new(&[(7, 2, 0.01), (3, 3, 0.09), (5, 3, 0.04)]);
    let mut faces = [9, 7, 3, 5];
    faces.sort_by(|a, b| votes.order(*a, *b));
    assert_eq!((votes.most, faces), (Some(5), [5, 3, 7, 9]), "9 fits no letter");
    assert_eq!(Votes::new(&[]).most, None);
}

#[test]
fn a_bar_or_a_dot_that_matches_nearly_is_a_solid_shape() {
    let face = sans("Regular");
    let solid = |ch: char, exact: bool| is_solid(&[GlyphMatch { exact, ..near(&face, ch, Point::ORIGIN, 0.0) }]);
    assert_eq!(['I', '-', '.', '|'].map(|ch| solid(ch, false)), [true; 4]);
    assert_eq!(['i', 'l', 'o', 'T'].map(|ch| solid(ch, false)), [false; 4], "two contours, or one that bends");
    assert_eq!((solid('I', true), is_solid(&[])), (false, false), "an exact match, and a shape without one");
    // The closest match decides, wherever it stands in the list. An exact one comes before the near ones.
    let at = |ch: char, degrees: f64, residual: f64| GlyphMatch { residual, pose_residual: residual, ..near(&face, ch, Point::ORIGIN, degrees) };
    let rows = [
        (vec![at('T', 0.0, 0.02), at('-', 90.0, 0.01)], true),
        (vec![at('I', 0.0, 0.02), at('T', 90.0, 0.01)], false),
        (vec![at('-', 90.0, 0.01), GlyphMatch { exact: true, ..at('I', 0.0, 0.02) }], false),
    ];
    for (matches, expected) in rows {
        let listed: Vec<(char, f64, bool)> = matches.iter().map(|m| (m.ch, m.residual, m.exact)).collect();
        assert_eq!(is_solid(&matches), expected, "{listed:?}");
    }
}

#[test]
fn a_letter_that_only_one_script_has_makes_that_script_usual() {
    let face = sans("Regular");
    // How rare I, 7, |, a stress mark, a Cyrillic zhe and a Greek lambda are beside shapes that fit these characters.
    let rareness = |shapes: &[&str]| {
        let fits = |chars: &&str| {
            vec![
                chars
                    .chars()
                    .map(|ch| {
                        // Give the combining letter an outline even though Source Sans has no glyph for it.
                        let drawn = if ch == '\u{2DE0}' { '\u{431}' } else { ch };
                        GlyphMatch { ch, ..near(&face, drawn, Point::ORIGIN, 0.0) }
                    })
                    .collect::<Vec<_>>(),
            ]
        };
        let scripts = Scripts::new(&shapes.iter().map(fits).collect::<Vec<_>>());
        ['I', '7', '|', '\u{2c8}', '\u{436}', '\u{3bb}'].map(|ch| scripts.rareness(ch))
    };
    assert_eq!(rareness(&[]), [0, 0, 1, 2, 2, 2]);
    assert_eq!(rareness(&["T", "\u{436}"]), [0, 0, 1, 2, 0, 2]);
    // A Cyrillic o beside a Latin one in either order, and a palochka, which is a bar.
    for shape in ["\u{43e}o", "o\u{43e}", "\u{4c0}"] {
        assert_eq!(rareness(&[shape]), [0, 0, 1, 2, 2, 2], "{shape:?} can be of another script");
    }
    assert_eq!(rareness(&["\u{2DE0}"]), rareness(&[]));
}

#[test]
fn a_bar_is_compared_with_the_font_most_letters_fit_when_its_matches_leave_it_out() {
    let (regular, bold) = (sans("Regular"), sans("Bold"));
    // The bold bar, which the list of its matches has as a | of the other style.
    let shapes = [(bar(&bold, Point::ORIGIN), vec![near(&regular, '|', Point::ORIGIN, 0.0)])];
    // `all` is the number of comparisons that the lookup of the bar in the bold font makes when enough are left.
    let index = [index_of_bars(&bold, NEAR_WORK)];
    let _ = read(&shapes, &index, &[(bold.id(), 3, 0.03)]);
    let all = NEAR_WORK - index[0].near_work_left();
    assert!(all > 1, "the lookup makes {all} comparisons");
    // The votes, the comparisons left, what the bar is then, and whether their lack is reported.
    let rows: [(&[FaceVote], u64, &str, bool); _] = [
        (&[(bold.id(), 3, 0.03)], NEAR_WORK, "I Bold", false),
        (&[(bold.id(), 3, 0.03)], all, "I Bold", false),
        (&[(bold.id(), 3, 0.03)], 1, "| Regular", true),
        (&[(bold.id(), 3, 0.03)], 0, "| Regular", true),
        (&[(regular.id(), 3, 0.03), (bold.id(), 2, 0.02)], NEAR_WORK, "| Regular", false),
        (&[(regular.id(), 3, 0.03), (bold.id(), 2, 0.02)], 0, "| Regular", false),
    ];
    for (votes, work, text, reported) in rows {
        let (lines, cut_short) = read(&shapes, &[index_of_bars(&bold, work)], votes);
        assert_eq!((glyphs(&lines).as_str(), cut_short), (text, reported), "{work} comparisons, {votes:?}");
    }
}

#[test]
fn a_bar_is_a_letter_of_a_font_that_draws_many_signs_as_the_same_bar() {
    let stroke = Rect::new(0.0, 0.0, 80.0, 660.0).to_path(0.1);
    // The 22 signs come before the l in Unicode, the order of glyphs that fit equally well.
    let (db, alike) = drawn_alike(('!'..='/').chain(':'..='@').chain(['l']), &stroke);
    let shape = Affine::scale(SIZE / 1000.0) * stroke;
    let index = |work: u64| RetypeIndex::build_near(&db, [alike.clone()], &BTreeSet::new(), &[near_key(&shape).unwrap()]).with_near_work(work);
    let signs = index(NEAR_WORK).near_matches(&shape, TOLERANCE);
    assert_eq!(signs.iter().map(|m| m.ch).collect::<String>(), "!\"#$%&'()*+,-./:", "the sixteen matches leave the l out");
    let other = |ch: char| near(&sans("Bold"), ch, Point::ORIGIN, 0.0);
    // The matches of the bar, its glyph with comparisons left and with none, and whether their lack is reported. Fifteen
    // matches are all there are in a font, and sixteen can leave others out.
    let rows = [
        (vec![other('|')], "l Regular", "| Bold", true),
        (signs[..15].to_vec(), "! Regular", "! Regular", false),
        (signs.clone(), "l Regular", "! Regular", false),
        ([signs, vec![other('I')]].concat(), "l Regular", "I Bold", true),
    ];
    for (matches, left, none, reported) in rows {
        for (work, text, reported) in [(NEAR_WORK, left, false), (0, none, reported)] {
            let (lines, cut_short) = read(&[(shape.clone(), matches.clone())], &[index(work)], &[(alike.id(), 3, 0.03)]);
            assert_eq!((glyphs(&lines).as_str(), cut_short), (text, reported), "{} matches, {work} comparisons", matches.len());
        }
    }
}

#[test]
fn a_comparison_with_one_font_adds_to_the_matches_a_shape_has_in_it() {
    let bold = sans("Bold");
    let (pc, index) = (piece(0, bar(&bold, Point::ORIGIN)), [index_of_bars(&bold, NEAR_WORK)]);
    let (votes, scripts) = (Votes::new(&[]), Scripts::default());
    let choice = Choice { votes: &votes, scripts: &scripts };
    // The characters that the matches of the bar list, and how often the I is found with them. Fifteen matches are all
    // there are in the font, and sixteen can leave others out.
    for (listed, bars) in [("", 1), ("ABCDEFGHJKLMNOP", 0), ("ABCDEFGHJKLMNOPQ", 1), ("ABCDEFGHIJKLMNOP", 1)] {
        let matches: Vec<GlyphMatch> = listed.chars().map(|ch| near(&bold, ch, Point::ORIGIN, 0.0)).collect();
        let part = Part::new(&pc, &matches, &index, TOLERANCE, TOLERANCE, choice);
        let found: String = part.in_face(bold.id()).iter().map(|m| m.ch).collect();
        assert!(found.starts_with(listed), "{listed:?} stays in {found:?}");
        assert_eq!(found.matches('I').count(), bars, "{found:?}");
    }
}

#[test]
fn a_shape_kept_off_its_line_for_lack_of_comparisons_is_reported() {
    let (regular, bold) = (sans("Regular"), sans("Bold"));
    let (start, after) = (Point::ORIGIN, Point::new(0.6 * SIZE, 0.0));
    let letter = |at: Point| (drawn(&bold, 'T', at), vec![near(&bold, 'T', at, 0.0)]);
    // A T, and a bar after it with `count` matches in the font of the T, each of them one line lower.
    let lower = |count: usize| {
        let lower = after + Vec2::new(0.0, SIZE);
        let matches: Vec<GlyphMatch> = "|ABCDEFGHJKLMNOP".chars().take(count).map(|ch| near(&bold, ch, lower, 0.0)).collect();
        assert_eq!(matches.len(), count);
        [letter(start), (bar(&bold, after), matches)]
    };
    // A bar that matches a | of the other style alone, and a T after it that matches the bold one alone.
    let before = [(bar(&bold, start), vec![near(&regular, '|', start, 0.0)]), letter(after)];
    let hyphen = near(&regular, '-', start, 0.0);
    let small = [(bar(&bold, start), vec![GlyphMatch { scale: hyphen.scale * 0.2, ..hyphen }]), letter(after)];
    let below = [before[0].clone(), letter(after + Vec2::new(0.0, 3.0 * SIZE))];
    let left = [before[0].clone(), letter(start - Vec2::new(SIZE, 0.0))];
    // The lines with comparisons left and with none, and whether their lack is reported.
    let rows = [
        (lower(16), "TI Bold", "T Bold, A Bold", true),
        (lower(15), "T Bold, A Bold", "T Bold, A Bold", false),
        (before, "IT Bold", "| Regular, T Bold", true),
        (small, "IT Bold", "- Regular, T Bold", true),
        (below, "| Regular, T Bold", "| Regular, T Bold", false),
        (left, "| Regular, T Bold", "| Regular, T Bold", false),
    ];
    for (shapes, left, none, reported) in rows {
        for (work, text, reported) in [(NEAR_WORK, left, false), (0, none, reported)] {
            let (lines, cut_short) = read(&shapes, &[index_of_bars(&bold, work)], &[(regular.id(), 3, 0.03), (bold.id(), 1, 0.01)]);
            assert_eq!((glyphs(&lines).as_str(), cut_short), (text, reported), "{work} comparisons");
        }
    }
}

#[test]
fn a_bar_is_compared_once_with_the_font_most_letters_fit() {
    let (regular, bold) = (sans("Regular"), sans("Bold"));
    let (start, after) = (Point::ORIGIN, Point::new(0.6 * SIZE, 0.0));
    // The bold bar, whose matches leave that style out, and a T after it that matches the bold one alone.
    let shapes = [(bar(&bold, start), vec![near(&regular, '|', start, 0.0)]), (drawn(&bold, 'T', after), vec![near(&bold, 'T', after, 0.0)])];
    let spent = |shapes: &[(BezPath, Vec<GlyphMatch>)]| {
        let index = [index_of_bars(&bold, NEAR_WORK)];
        let (lines, _) = read(shapes, &index, &[(bold.id(), 3, 0.03)]);
        (glyphs(&lines), NEAR_WORK - index[0].near_work_left())
    };
    let (alone, once) = spent(&shapes[..1]);
    assert!(alone == "I Bold" && once > 0, "{alone}, {once} comparisons");
    assert_eq!(spent(&shapes), ("IT Bold".to_string(), once));

    // The bar with sixteen matches in that style, which can leave others out, then a bar that continues it in the other
    // style alone, and a bold T that continues neither.
    let end = Point::new(1.2 * SIZE, 0.0);
    let mut matches: Vec<GlyphMatch> = "|ABCDEFGHJKLMNOP".chars().map(|ch| near(&bold, ch, start, 0.0)).collect();
    matches.push(near(&regular, 'I', start, 0.0));
    let lower = near(&bold, '|', after + Vec2::new(0.0, SIZE), 0.0);
    let between = [
        (bar(&bold, start), matches),
        (bar(&bold, after), vec![lower, near(&regular, 'I', after, 0.0)]),
        (drawn(&bold, 'T', end), vec![near(&bold, 'T', end, 0.0)]),
    ];
    assert_eq!(spent(&between), ("II Regular, T Bold".to_string(), once));
}

#[test]
fn a_bar_is_compared_once_with_each_font() {
    let (regular, bold) = (sans("Regular"), sans("Bold"));
    let (start, after) = (Point::ORIGIN, Vec2::new(0.6 * SIZE, 0.0));
    // Most letters fit Bold in the first set of votes and Regular in the second.
    let (bolder, lighter) = ([(bold.id(), 3, 0.03), (regular.id(), 1, 0.01)], [(regular.id(), 3, 0.03), (bold.id(), 1, 0.01)]);
    let letter = |face: &Arc<FontFace>, at: Point| (drawn(face, 'T', at), vec![near(face, 'T', at, 0.0)]);
    // The bold bar at `place` has one listed match, glyph `ch` of the regular style at `at`.
    let listed = |place: Point, ch: char, at: Point| (bar(&bold, place), vec![near(&regular, ch, at, 0.0)]);
    let other = |ch: char, at: Point| listed(at, ch, at);
    let spent = |shapes: &[(BezPath, Vec<GlyphMatch>)]| {
        let index = [index_of_bars(&bold, NEAR_WORK)];
        let (lines, _) = read(shapes, &index, &bolder);
        (glyphs(&lines), NEAR_WORK - index[0].near_work_left())
    };
    let (_, once) = spent(&[other('|', start)]);
    assert!(once > 0);

    // The bar is below a line, and the budget allows one lookup. In the last two rows a bold T comes after it.
    let above = start - Vec2::new(0.0, 3.0 * SIZE);
    let sixteen: Vec<GlyphMatch> = "|ABCDEFGHJKLMNOP".chars().map(|ch| near(&bold, ch, start, 0.0)).collect();
    let rows = [
        (vec![letter(&bold, above), other('|', start)], bolder, "T Bold, I Bold"),
        (vec![letter(&bold, above), letter(&bold, above + after), other('|', start)], bolder, "TT Bold, I Bold"),
        (vec![letter(&bold, above), other('|', start), letter(&bold, start + after)], lighter, "T Bold, IT Bold"),
        (vec![letter(&regular, above), (bar(&bold, start), sixteen), letter(&bold, start + after)], bolder, "T Regular, IT Bold"),
    ];
    for (shapes, votes, text) in rows {
        let (lines, cut_short) = read(&shapes, &[index_of_bars(&bold, once)], &votes);
        assert_eq!((glyphs(&lines).as_str(), cut_short), (text, false));
    }

    // Two bars make no line in either style. Another two make one in the other style before a bold T: the second is a
    // bold I one line lower.
    let lower = start + Vec2::new(0.0, SIZE);
    let apart = [other('|', start), other('|', lower)];
    let beside = [other('|', start), listed(lower + after, 'I', start + after), letter(&bold, start + after * 2.0)];
    assert_eq!(spent(&apart), ("I Bold, I Bold".to_string(), 2 * once));
    assert_eq!(spent(&beside), ("|I Regular, T Bold".to_string(), 2 * once));
}

#[test]
fn a_bar_and_a_letter_are_read_in_up_to_four_other_fonts_that_both_match() {
    // The more letters fit a font, the earlier it comes.
    let serif = bundled().face("Source Serif 4", "Regular").unwrap();
    let mono = bundled().face("JetBrains Mono", "Regular").unwrap();
    let inter = bundled().face("Inter", "Regular").unwrap();
    let faces: [Arc<FontFace>; 6] = [serif, mono, inter, sans("Regular"), sans("Semibold"), sans("Bold")];
    let after = Point::new(0.6 * SIZE, 0.0);
    // The bar is an I of the first `bar` of these fonts. The T is one of the first `letter`, a tenth larger than the bar
    // except in the last of them, which it fits closer than the others by `closer`.
    let read = |bar: usize, letter: usize, closer: f64| -> Vec<(String, u32)> {
        let bars: Vec<GlyphMatch> = faces[..bar].iter().map(|face| near(face, 'I', Point::ORIGIN, 0.0)).collect();
        let mut letters: Vec<GlyphMatch> = faces[..letter].iter().map(|face| near(face, 'T', after, 0.0)).collect();
        for m in &mut letters[..letter - 1] {
            m.scale *= 1.1;
            (m.residual, m.pose_residual) = (m.residual + closer, m.pose_residual + closer);
        }
        let votes: Vec<FaceVote> = faces.iter().enumerate().map(|(k, face)| (face.id(), 9 - k, 0.01)).collect();
        lines(&[bars, letters], &votes).into_iter().map(|l| (l.matches.iter().map(|m| m.ch).collect(), l.face.id())).collect()
    };
    let line = |text: &str, k: usize| (text.to_string(), faces[k].id());
    for fonts in 1..=5 {
        assert_eq!(read(fonts, fonts, 0.01), [line("IT", fonts - 1)], "{} fonts besides that of the line", fonts - 1);
    }
    let apart = [line("I", 0), line("T", 0)];
    assert_eq!(read(6, 6, 0.01), apart, "five fonts besides that of the line");
    assert_eq!(read(2, 3, 0.01), apart, "the bar has no match in the font");
    assert_eq!(read(2, 2, 0.002), apart, "the T fits the first font about as well");
    assert_eq!(read(2, 2, 0.0025), [line("IT", 1)], "the T fits the other font closer");
}

#[test]
fn a_letter_is_read_in_a_font_that_fewer_letters_fit_only_when_it_fits_that_font_closer() {
    let (regular, bold) = (sans("Regular"), sans("Bold"));
    let (start, after) = (Point::ORIGIN, Point::new(SIZE, 0.0));
    let votes = [(regular.id(), 3, 0.03), (bold.id(), 1, 0.01)];
    let fits = |face: &Arc<FontFace>, ch: char, at: Point, residual: f64| GlyphMatch { residual, pose_residual: residual, ..near(face, ch, at, 0.0) };
    // How much closer a letter fits the bold style than the one most letters fit, and the lines that it makes after an M
    // and before a hyphen of the bold style alone.
    for (closer, after_m, before_hyphen) in [(0.002, "M Bold, i Regular", "T Regular, - Bold"), (0.0025, "Mi Bold", "T- Bold")] {
        let letter = |ch: char, at: Point| vec![fits(&regular, ch, at, 0.01), fits(&bold, ch, at, 0.01 - closer)];
        let other = |ch: char, at: Point| vec![near(&bold, ch, at, 0.0)];
        assert_eq!(glyphs(&lines(&[other('M', start), letter('i', after)], &votes)), after_m, "closer by {closer}");
        assert_eq!(glyphs(&lines(&[letter('T', start), other('-', after)], &votes)), before_hyphen, "closer by {closer}");
    }
}

#[test]
fn a_letter_is_read_in_a_font_that_as_many_letters_fit() {
    let (regular, bold) = (sans("Regular"), sans("Bold"));
    let (start, after) = (Point::ORIGIN, Point::new(SIZE, 0.0));
    let letter = |ch: char, at: Point| vec![near(&regular, ch, at, 0.0), near(&bold, ch, at, 0.0)];
    let other = |ch: char, at: Point| vec![near(&bold, ch, at, 0.0)];
    // How many letters fit the bold style, and the lines that a letter of both styles makes after an M and before a
    // hyphen of the bold style alone. Three letters fit the regular style, which comes first for its shorter distances.
    for (of_bold, after_m, before_hyphen) in [(2, "M Bold, i Regular", "T Regular, - Bold"), (3, "Mi Bold", "T- Bold")] {
        let votes = [(regular.id(), 3, 0.03), (bold.id(), of_bold, 0.04)];
        assert_eq!(Votes::new(&votes).most, Some(regular.id()), "{of_bold} letters fit the bold style");
        assert_eq!(glyphs(&lines(&[other('M', start), letter('i', after)], &votes)), after_m, "{of_bold} letters fit the bold style");
        assert_eq!(glyphs(&lines(&[letter('T', start), other('-', after)], &votes)), before_hyphen, "{of_bold} letters fit the bold style");
    }
}

#[test]
fn the_fonts_after_the_first_take_no_comparisons() {
    let (regular, bold) = (sans("Regular"), sans("Bold"));
    let (start, after) = (Point::ORIGIN, Point::new(0.6 * SIZE, 0.0));
    // A T that fits the bold style closer than the one most letters fit, in which it is a tenth larger than the bar.
    let (t, closer) = (near(&regular, 'T', after, 0.0), near(&bold, 'T', after, 0.0));
    let letter =
        (drawn(&bold, 'T', after), vec![GlyphMatch { scale: t.scale * 1.1, ..t }, GlyphMatch { residual: 0.005, pose_residual: 0.005, ..closer }]);
    // A bar that matches an I of the style most letters fit and, one line lower, `others` of the bold style. With none or
    // sixteen of them its matches can leave out the bold I, and fifteen are all there are.
    for others in ["", "|ABCDEFGHJKLMNO", "|ABCDEFGHJKLMNOP"] {
        let mut matches = vec![near(&regular, 'I', start, 0.0)];
        matches.extend(others.chars().map(|ch| near(&bold, ch, start + Vec2::new(0.0, SIZE), 0.0)));
        let index = [index_of_bars(&bold, NEAR_WORK)];
        let votes = [(regular.id(), 3, 0.03), (bold.id(), 1, 0.01)];
        let (lines, cut_short) = read(&[(bar(&bold, start), matches), letter.clone()], &index, &votes);
        assert_eq!((glyphs(&lines).as_str(), cut_short), ("I Regular, T Regular", false), "{others}");
        assert_eq!(index[0].near_work_left(), NEAR_WORK, "{others}");
    }
}

#[test]
fn a_shape_that_is_a_mark_on_its_line_keeps_its_other_character() {
    let bold = sans("Bold");
    let at = |x: f64| Point::new(x * SIZE, 0.0);
    let letter = |ch: char, x: f64| vec![near(&bold, ch, at(x), 0.0)];
    // A shape that is a macron at `x`, and a period at `other`.
    let mark = |x: f64, other: Point| vec![near(&bold, '.', other, 0.0), near(&bold, '\u{304}', at(x), 0.0)];
    let lower = at(0.0) + Vec2::new(0.0, SIZE);
    let exact = |matches: Vec<GlyphMatch>| matches.into_iter().map(|m| GlyphMatch { exact: true, ..m }).collect::<Vec<_>>();
    let rows = [
        // The period is closer, until the T starts before it.
        (vec![letter('I', 0.0), mark(0.3, at(0.9)), letter('T', 0.5)], "I\u{304}T Bold"),
        // The glyphs before the mark are settled, and the period is on another line.
        (vec![letter('T', 0.0), letter('T', 0.6), mark(1.2, lower)], "TT\u{304} Bold"),
        (vec![exact(letter('T', 0.0)), exact(mark(0.6, lower))], "T\u{304} Bold"),
    ];
    let (votes, scripts) = (Votes::new(&[(bold.id(), 1, 0.01)]), Scripts::default());
    let choice = Choice { votes: &votes, scripts: &scripts };
    for (shapes, text) in rows {
        let pieces: Vec<Piece> = (0..shapes.len()).map(|n| piece(n as u64, BezPath::new())).collect();
        let mut reading = Reading::default();
        for (pc, matches) in pieces.iter().zip(&shapes) {
            reading.add(Part::new(pc, matches, &[], TOLERANCE, TOLERANCE, choice));
        }
        reading.end_line();
        assert_eq!(glyphs(&reading.lines), text);
        let (line, spacing) = (&reading.lines[0], &reading.held.others.spacing);
        let ids = line.pieces.iter().copied();
        let kept: Vec<Option<char>> = ids.zip(&line.matches).map(|(id, m)| spacing.get(&part_key(id, m)).map(|m| m.ch)).collect();
        let marks: Vec<Option<char>> = line.matches.iter().map(|m| is_combining_mark(m.ch).then_some('.')).collect();
        assert_eq!(kept, marks, "{text:?}");
    }
}

#[test]
fn bars_one_below_the_other_run_downward_only_with_a_letter_after_them() {
    let (regular, bold) = (sans("Regular"), sans("Bold"));
    let votes = [(bold.id(), 3, 0.03), (regular.id(), 1, 0.01)];
    let at = |x: f64, row: usize| Point::new(x * SIZE, row as f64 * SIZE);
    // A bar that is an upright I of the bold style, and a hyphen of `face` on a line that runs downward.
    let bar = |face: &Arc<FontFace>, x: f64, row: usize| vec![near(&bold, 'I', at(x, row), 0.0), near(face, '-', at(x, row), 90.0)];
    let two = |face: &Arc<FontFace>| vec![bar(face, 0.0, 0), bar(face, 0.0, 1)];
    let and = |face: &Arc<FontFace>, last: Vec<GlyphMatch>| [two(face), vec![last]].concat();
    let hyphen = |row: usize| vec![near(&bold, '-', at(0.0, row), 90.0)];
    let rows = [
        (two(&bold), "I Bold, I Bold"),
        (two(&regular), "I Bold, I Bold"),
        // A letter below the bars that is turned like the hyphens.
        (and(&bold, vec![near(&bold, 'T', at(0.0, 2), 90.0)]), "--T Bold"),
        (and(&regular, vec![near(&regular, 'T', at(0.0, 2), 90.0)]), "--T Regular"),
        // An upright letter, and another bar, beside the second bar.
        (and(&bold, vec![near(&bold, 'T', at(0.4, 1), 0.0)]), "I Bold, IT Bold"),
        (and(&bold, bar(&bold, 0.4, 1)), "I Bold, II Bold"),
        // Two bars that fit no upright glyph.
        (vec![hyphen(0), hyphen(1)], "-- Bold"),
    ];
    for (shapes, text) in rows {
        assert_eq!(glyphs(&lines(&shapes, &votes)), text, "{} shapes", shapes.len());
    }

    // One bar more than a line holds before its glyphs are settled, and a letter beside the last of them.
    let mut column: Vec<Vec<GlyphMatch>> = (0..=MAX_HELD).map(|row| bar(&bold, 0.0, row)).collect();
    column.push(vec![near(&bold, 'T', at(0.4, MAX_HELD), 0.0)]);
    assert_eq!(glyphs(&lines(&column, &votes)), "I Bold, ".repeat(MAX_HELD) + "IT Bold");
}

#[test]
fn a_shape_that_matches_no_glyph_ends_the_line() {
    let bold = sans("Bold");
    let at = |row: usize| Point::new(0.0, row as f64 * SIZE);
    // Two bars and a letter below them, which are one line that runs downward when no shape is between them.
    let bar = |row: usize| vec![near(&bold, 'I', at(row), 0.0), near(&bold, '-', at(row), 90.0)];
    let shapes = [bar(0), bar(1), vec![near(&bold, 'T', at(3), 90.0)]];
    let pieces: Vec<Piece> = (0..shapes.len()).map(|n| piece(n as u64, BezPath::new())).collect();
    let (votes, scripts) = (Votes::new(&[(bold.id(), 1, 0.01)]), Scripts::default());
    let choice = Choice { votes: &votes, scripts: &scripts };
    for (between, text) in [(None, "--T Bold"), (Some(NodeId(9)), "I Bold, I Bold, T Bold")] {
        let mut reading = Reading::default();
        for (k, (pc, matches)) in pieces.iter().zip(&shapes).enumerate() {
            if let Some(id) = between.filter(|_| k == 2) {
                reading.leave(id);
            }
            reading.add(Part::new(pc, matches, &[], TOLERANCE, TOLERANCE, choice));
        }
        reading.end_line();
        assert_eq!((glyphs(&reading.lines).as_str(), reading.unmatched), (text, Vec::from_iter(between)));
    }
}

#[test]
fn two_dots_one_above_the_other_are_on_separate_lines() {
    let bold = sans("Bold");
    let dot = |ch: char, x: f64| {
        let at = Point::new(x * SIZE, 0.0);
        (drawn(&bold, ch, at), vec![near(&bold, ch, at, 0.0)])
    };
    // A dot at the height of the middle dot, and one on the baseline that starts `x` em farther on.
    let index = [index_of_bars(&bold, 0)];
    let text = |x: f64, index: &[RetypeIndex]| glyphs(&read(&[dot('\u{b7}', 0.0), dot('.', x)], index, &[(bold.id(), 1, 0.01)]).0);
    assert_eq!(text(0.04, &index), "\u{b7} Bold, . Bold");
    assert_eq!(text(0.06, &index), "\u{b7}. Bold");
    // No index is given with a part of a compound path, whose outline is that of the whole path.
    assert_eq!(text(0.04, &[]), "\u{b7}. Bold");
}

#[test]
fn a_bar_alone_is_a_letter_and_otherwise_a_glyph_of_the_font_most_letters_fit() {
    let (regular, bold) = (sans("Regular"), sans("Bold"));
    let votes = [(regular.id(), 3, 0.03), (bold.id(), 1, 0.01)];
    let glyph = |face: &Arc<FontFace>, ch: char| near(face, ch, Point::ORIGIN, 0.0);
    let rows = [
        ([glyph(&regular, '|'), glyph(&bold, 'I')], "I Bold"),
        ([glyph(&bold, '_'), glyph(&regular, '\u{2013}')], "\u{2013} Regular"),
        // In one font the rarer character counts as the farther one.
        ([glyph(&regular, '\u{2013}'), glyph(&regular, '_')], "_ Regular"),
    ];
    for (matches, text) in rows {
        assert_eq!(glyphs(&lines(&[matches.to_vec()], &votes)), text);
    }
}

#[test]
fn the_letter_after_a_bar_tells_which_glyph_the_bar_is() {
    let bold = sans("Bold");
    // The glyphs that the bar fits, each with its turn, the turn of the T after it, and the line they make.
    let rows = [
        ([('-', 90.0), ('I', 0.0)], 0.0_f64, "IT"),
        ([('I', 90.0), ('-', 0.0)], 0.0, "-T"),
        ([('-', 120.0), ('I', 30.0)], 30.0, "IT"),
        ([('I', -60.0), ('-', 30.0)], 30.0, "-T"),
    ];
    for (bar, turn, text) in rows {
        let after = Point::ORIGIN + Vec2::from_angle(turn.to_radians()) * (0.3 * SIZE);
        let shapes = [bar.iter().map(|(ch, turn)| near(&bold, *ch, Point::ORIGIN, *turn)).collect(), vec![near(&bold, 'T', after, turn)]];
        let read: Vec<_> = lines(&shapes, &[(bold.id(), 1, 0.01)]).into_iter().map(|l| (l.text, l.angle.to_degrees().round())).collect();
        assert_eq!(read, [(text.to_string(), turn)], "{bar:?}");
    }
}

#[test]
fn a_bar_after_letters_is_the_glyph_closest_to_them_and_to_its_shape() {
    let inter = bundled().face("Inter", "Regular").unwrap();
    // The I and the l of this font are both bars. `apart` is how far each lies from the line in size, height and turn,
    // and how much farther from the shape.
    let read = |letters: usize, apart: [[f64; 4]; 2]| -> Vec<String> {
        let at = |k: usize| Point::new(0.65 * SIZE * k as f64, 0.0);
        let bar = |(ch, [size, height, turn, fit]): (char, [f64; 4])| {
            let m = near(&inter, ch, at(letters), 0.0);
            let residual = m.residual + fit;
            GlyphMatch {
                scale: m.scale * (1.0 + size),
                origin: m.origin - Vec2::new(0.0, height * SIZE),
                angle: turn,
                residual,
                pose_residual: residual,
                ..m
            }
        };
        let mut shapes: Vec<Vec<GlyphMatch>> = (0..letters).map(|k| vec![near(&inter, 'T', at(k), 0.0)]).collect();
        shapes.push(['I', 'l'].into_iter().zip(apart).map(bar).collect());
        lines(&shapes, &[(inter.id(), letters, 0.01)]).into_iter().map(|l| l.text).collect()
    };
    for letters in [1, 2] {
        for k in 0..4 {
            let mut apart = [0.0; 4];
            apart[k] = 0.01;
            let before = "T".repeat(letters);
            assert_eq!(read(letters, [[0.0; 4], apart]), [format!("{before}I")], "the l is the farther one by distance {k}");
            assert_eq!(read(letters, [apart, [0.0; 4]]), [format!("{before}l")], "the I is the farther one by distance {k}");
        }
    }
}

#[test]
fn a_bar_takes_the_closest_glyph_that_stays_within_tolerance_on_the_line() {
    let bold = sans("Bold");
    let at = |k: usize| Point::new(0.6 * SIZE * k as f64, 0.0);
    let t = near(&bold, 'T', at(0), 0.0);
    let candidates = |k| {
        vec![
            GlyphMatch { scale: t.scale * 1.014, residual: 0.028, pose_residual: 0.028, ..near(&bold, 'I', at(k), 0.0) },
            GlyphMatch { residual: 0.029, pose_residual: 0.029, ..near(&bold, '|', at(k) - Vec2::new(0.0, 0.02 * SIZE), 0.0) },
        ]
    };
    let (votes, scripts) = (Votes::new(&[]), Scripts::default());
    let choice = Choice { votes: &votes, scripts: &scripts };
    let track = super::Track::new(&t, TOLERANCE);
    let bars = candidates(1);
    let (i, pipe) = (choice.next_cost(&track, &bars[0]), choice.next_cost(&track, &bars[1]));
    assert!(i < pipe, "I costs {i}, | costs {pipe}");

    // One T is held and read again. Two T's settle the line before the bar.
    for letters in [1, 2] {
        let mut shapes: Vec<_> = (0..letters).map(|k| vec![near(&bold, 'T', at(k), 0.0)]).collect();
        shapes.push(candidates(letters));
        assert_eq!(glyphs(&lines(&shapes, &[])), format!("{}| Bold", "T".repeat(letters)));
    }
}

#[test]
fn a_line_checks_the_leftover_size_turn_and_baseline_of_its_glyphs() {
    let bold = sans("Bold");
    let t = near(&bold, 'T', Point::ORIGIN, 0.0);
    let rows: [(char, bool, f64, f64, f64, f64, &str); _] = [
        // Glyph, exact match, leftover, size factor, turn in radians, height in ems, and the lines they make.
        ('I', false, 0.028, 1.010, 0.0, 0.0, "TI Bold"),
        ('I', false, 0.028, 1.012, 0.0, 0.0, "T Bold, I Bold"),
        ('I', false, 0.028, 1.0, 0.010, 0.0, "TI Bold"),
        ('I', false, 0.028, 1.0, 0.012, 0.0, "T Bold, I Bold"),
        ('I', false, 0.01, 1.0, 0.0, 0.039, "TI Bold"),
        ('I', false, 0.01, 1.0, 0.0, 0.041, "T Bold, I Bold"),
        ('\u{304}', false, 0.01, 1.0, 0.0, 0.045, "T\u{304} Bold"),
        ('\u{304}', false, 0.01, 1.0, 0.0, 0.051, "T Bold"),
        // An exact match uses the near line's tolerance, with no leftover of its own.
        ('I', true, 0.028, 1.0 / (1.0 + TOLERANCE + 0.5e-9), 0.0, 0.0, "TI Bold"),
        ('I', true, 0.028, 1.0 / (1.0 + TOLERANCE + 1.5e-9), 0.0, 0.0, "T Bold, I Bold"),
        ('I', true, 0.0, 1.0, 0.0, 0.041, "T Bold, I Bold"),
    ];
    for (ch, exact, residual, size, turn, height, text) in rows {
        let at = Point::new(0.6 * SIZE, -height * SIZE);
        let m = GlyphMatch { exact, residual, pose_residual: residual, scale: t.scale * size, ..near(&bold, ch, at, turn.to_degrees()) };
        assert_eq!(glyphs(&lines(&[vec![t.clone()], vec![m]], &[])), text, "{ch:?}, exact {exact}, size {size}, turn {turn}, height {height}");
    }
}

/// The near matches of the glyphs of `text` in Source Sans 3 Bold where type at [`SIZE`] sets them.
fn set_as_type(text: &str) -> Vec<GlyphMatch> {
    let face = vectorcraft_text::FontDb::global().face("Source Sans 3", "Bold").unwrap();
    let first = near(&face, 'T', Point::ORIGIN, 0.0);
    let line = Line { text: text.to_string(), ..super::super::new_line(&piece(0, BezPath::new()), &first, vec![], TOLERANCE) };
    let type_of = line.probe(false);
    let layout = super::super::lay_out(&type_of);
    let places = layout.glyphs.iter().filter(|g| !g.outline.elements().is_empty()).map(|g| type_of.xf * (g.xf * Point::ORIGIN));
    let glyphs: Vec<GlyphMatch> = text.chars().filter(|c| *c != ' ').zip(places).map(|(ch, at)| near(&face, ch, at, 0.0)).collect();
    assert_eq!(glyphs.len(), text.chars().filter(|c| *c != ' ').count());
    glyphs
}

#[test]
fn a_small_first_mark_does_not_give_its_line_its_size() {
    // How much larger the first glyph is matched than the others, how far below their baseline in ems and how far turned.
    for (size, down, turn) in [(1.025, 0.0, 0.0), (0.975, 0.0, 0.0), (1.0, 0.03, 0.0), (1.0, 0.0, 0.025)] {
        for text in ["\u{2022} Item number one in this list", ". Item number one in this list"] {
            let mut glyphs = set_as_type(text);
            let first = &mut glyphs[0];
            first.scale *= size;
            first.origin.y += down * SIZE;
            first.angle = turn;
            let shapes: Vec<Vec<GlyphMatch>> = glyphs.iter().map(|m| vec![m.clone()]).collect();
            let read = lines(&shapes, &[(glyphs[0].face.id(), 20, 0.2)]);
            let mut unmatched = vec![];
            let set = super::super::verified(read, false, &Default::default(), &mut unmatched);
            let texts: Vec<&str> = set.iter().map(|l| l.text.as_str()).collect();
            assert_eq!((texts.as_slice(), unmatched), ([text].as_slice(), vec![]), "{size} times as large, {down} em down, turned by {turn}");
            let l = &set[0];
            let off = ((l.size() / SIZE - 1.0).abs(), l.origin.y.abs() / SIZE, l.angle.abs());
            assert!(off.0 < 0.002 && off.1 < 0.002 && off.2 < 0.002, "{text:?}: {off:?}");
        }
    }
}

#[test]
fn a_line_takes_the_mean_of_its_near_glyphs_and_the_size_of_an_exact_first_one() {
    let bold = sans("Bold");
    let glyph = |spread: f64, size: f64, at: Point, angle: f64, exact: bool| {
        let m = near(&bold, 'T', at, 0.0);
        GlyphMatch { spread, scale: size, angle, exact, ..m }
    };
    let at = |x: f64, y: f64| Point::new(x, y);
    let pose = |glyphs: &[GlyphMatch]| super::Fit::of(glyphs).unwrap().pose();
    // The second glyph spreads twice as far, so it counts four times as much.
    let (small, large) = (glyph(1.0, 1.0, at(5.0, 0.0), 0.0, false), glyph(2.0, 2.0, at(50.0, 10.0), 0.0, false));
    let mean = pose(&[small.clone(), large.clone()]);
    assert!((mean.scale - 1.8).abs() < 1e-12 && (mean.origin.y - 8.0).abs() < 1e-12, "{mean:?}");
    assert_eq!((mean.origin.x, mean.angle), (5.0, 0.0), "the line starts where its first glyph does");
    let turned = pose(&[glyph(1.0, 1.0, Point::ORIGIN, 3.1, false), glyph(1.0, 1.0, Point::ORIGIN, -3.1, false)]);
    assert!((turned.angle.abs() - std::f64::consts::PI).abs() < 1e-9, "the mean of turns on both sides of a half turn: {turned:?}");
    // A glyph alone, an exact first one, a mark and a shape with no extent leave the values of the first.
    let mark = GlyphMatch { spread: 9.0, ..near(&bold, '\u{304}', at(9.0, 9.0), 0.0) };
    let first = super::Pose { scale: small.scale, angle: 0.0, origin: small.origin };
    let exact = GlyphMatch { exact: true, ..small.clone() };
    for glyphs in [vec![small.clone()], vec![exact, large], vec![small.clone(), mark], vec![small.clone(), glyph(0.0, 3.0, at(1.0, 1.0), 1.0, false)]]
    {
        assert_eq!(pose(&glyphs), first);
    }
    assert!(super::Fit::of(&[]).is_none());
}

#[test]
fn a_letter_of_a_word_that_starts_a_line_by_its_size_and_turn_is_beside_the_others() {
    let bold = sans("Bold");
    let at = |x: f64| Point::new(x * SIZE, 0.0);
    // How much larger the second letter is matched, by how many degrees it is turned, how far from the T it stands in
    // ems, whether an unmatched shape lies between them, and whether both match exactly. Then the lines, and whether the
    // letters stand beside each other.
    let rows = [
        (1.02, 0.0, 0.6, false, false, "TT Bold", false),
        (1.025, 1.4, 0.6, false, false, "T Bold, T Bold", true),
        (1.025, 1.4, 0.6, true, false, "T Bold, T Bold", false),
        (1.025, 1.4, 2.0, false, false, "T Bold, T Bold", false),
        (1.2, 0.0, 0.6, false, false, "T Bold, T Bold", false),
        (1.02, 0.0, 0.6, false, true, "T Bold, T Bold", false),
    ];
    let pieces: Vec<Piece> = (0..2).map(|n| Piece { image: None, ..piece(n, BezPath::new()) }).collect();
    let glyphs_of = pieces.iter().map(|pc| (pc.id, 1)).collect();
    let (votes, scripts) = (Votes::new(&[(bold.id(), 2, 0.02)]), Scripts::default());
    let choice = Choice { votes: &votes, scripts: &scripts };
    for (larger, turn, x, apart, exact, text, beside) in rows {
        let mut second = GlyphMatch { exact, ..near(&bold, 'T', at(x), turn) };
        second.scale *= larger;
        let shapes = [vec![GlyphMatch { exact, ..near(&bold, 'T', at(0.0), 0.0) }], vec![second]];
        let mut reading = Reading::default();
        for (k, (pc, matches)) in pieces.iter().zip(&shapes).enumerate() {
            if apart && k == 1 {
                reading.leave(NodeId(9));
            }
            reading.add(Part::new(pc, matches, &[], TOLERANCE, TOLERANCE, choice));
        }
        reading.end_line();
        let row = format!("{larger} times as large, {turn} degrees, {x} em, exact {exact}");
        let expected = if beside { vec![1] } else { vec![] };
        assert_eq!((glyphs(&reading.lines).as_str(), &reading.beside), (text, &expected), "{row}");
        let [_, _] = reading.lines.as_slice() else { continue };
        // Letters alone on their lines become type when they stand beside each other and both do.
        let mut lone = super::super::lone_pieces(&reading.lines, &HashSet::new(), TOLERANCE);
        super::super::add_neighbors(&mut lone, &reading.lines, &reading.beside);
        for (dropped, left) in [(None, if beside { 2 } else { 0 }), (Some(0), 0), (Some(1), 0)] {
            let (mut lines, mut unmatched) = (reading.lines.clone(), vec![]);
            super::super::drop_lines(&mut lines, &dropped.into_iter().collect(), &mut unmatched);
            super::super::drop_incomplete_lines(&mut lines, &pieces, &glyphs_of, &lone, &mut unmatched);
            assert_eq!((lines.len(), unmatched.len()), (left, 2 - left), "{row}, without line {dropped:?}");
        }
    }
}

#[test]
fn a_bar_beside_a_letter_stays_beside_it_when_another_bar_lies_below() {
    let bold = sans("Bold");
    let at = |x: f64, row: f64| Point::new(x * SIZE, row * SIZE);
    // A bar that is an upright I, `larger` times as large and turned by `turn` degrees, and a hyphen on a line that runs
    // downward.
    let bar = |x: f64, row: f64, larger: f64, turn: f64| {
        let upright = near(&bold, 'I', at(x, row), turn);
        vec![GlyphMatch { scale: upright.scale * larger, ..upright }, near(&bold, '-', at(x, row), 90.0)]
    };
    let below = |x: f64| bar(x, 1.0, 1.0, 0.0);
    let letter = |x: f64| vec![near(&bold, 'T', at(x, 1.0), 0.0)];
    // How far from the T the first bar stands in ems, whether an unmatched shape lies between them, and the shapes after
    // that bar. Then the lines, whether the bar stands beside the T, and how many lines become type.
    let rows = [
        (0.6, false, vec![], "T Bold, I Bold", true, 2),
        (0.6, false, vec![below(0.6)], "T Bold, I Bold, I Bold", true, 2),
        // The letter beside the lower bar takes the line that runs downward apart before the shapes end.
        (0.6, false, vec![below(0.6), letter(1.0)], "T Bold, I Bold, IT Bold", true, 3),
        (0.6, true, vec![below(0.6)], "T Bold, I Bold, I Bold", false, 0),
        (2.0, false, vec![below(2.0)], "T Bold, I Bold, I Bold", false, 0),
    ];
    let (votes, scripts) = (Votes::new(&[(bold.id(), 2, 0.02)]), Scripts::default());
    let choice = Choice { votes: &votes, scripts: &scripts };
    for (x, apart, after, text, beside, left) in rows {
        let row = format!("{x} em, apart {apart}, {} shapes after the bar", after.len());
        let shapes = [vec![vec![near(&bold, 'T', at(0.0, 0.0), 0.0)], bar(x, 0.0, 1.025, 1.4)], after].concat();
        let pieces: Vec<Piece> = (0..).zip(&shapes).map(|(n, _)| Piece { image: None, ..piece(n, BezPath::new()) }).collect();
        let mut reading = Reading::default();
        for (k, (pc, matches)) in pieces.iter().zip(&shapes).enumerate() {
            if apart && k == 1 {
                reading.leave(NodeId(9));
            }
            reading.add(Part::new(pc, matches, &[], TOLERANCE, TOLERANCE, choice));
        }
        reading.end_line();
        let expected = if beside { vec![1] } else { vec![] };
        assert_eq!((glyphs(&reading.lines).as_str(), &reading.beside), (text, &expected), "{row}");

        let mut lone = super::super::lone_pieces(&reading.lines, &HashSet::new(), TOLERANCE);
        super::super::add_neighbors(&mut lone, &reading.lines, &reading.beside);
        let glyphs_of = pieces.iter().map(|pc| (pc.id, 1)).collect();
        let mut kept = reading.lines.clone();
        super::super::drop_incomplete_lines(&mut kept, &pieces, &glyphs_of, &lone, &mut vec![]);
        let ids = |lines: &[Line]| lines.iter().map(|l| l.pieces.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&kept), ids(&reading.lines[..left]), "{row}");
    }
}

#[test]
fn a_lone_letter_depends_on_the_letter_next_to_it() {
    let bold = sans("Bold");
    let t = |x: f64, larger: f64, turn: f64| {
        let m = near(&bold, 'T', Point::new(x * SIZE, 0.0), turn);
        vec![GlyphMatch { scale: m.scale * larger, ..m }]
    };
    let lines = lines(&[t(0.0, 1.0, 0.0), t(0.6, 1.0, 0.0), t(1.2, 1.025, 1.4)], &[(bold.id(), 3, 0.03)]);
    assert_eq!(glyphs(&lines), "TT Bold, T Bold");
    let (next, lone) = (lines[0].pieces[1], lines[1].pieces[0]);
    let mut beside = std::collections::HashMap::from([(lone, vec![vec![]])]);
    super::super::add_neighbors(&mut beside, &lines, &[1]);
    assert_eq!(beside, std::collections::HashMap::from([(lone, vec![vec![next]])]));
}

#[test]
fn a_bar_painted_after_its_word_depends_on_the_letter_it_faces() {
    let face = sans("Bold");
    let advance = |ch| face.advance(face.glyph_for(ch)) * SIZE / face.units_per_em();
    let glyphs = [('A', 0.0), ('B', advance('A')), ('-', -advance('-'))];
    let pieces = glyphs.map(|(ch, x)| drawn(&face, ch, Point::new(x, 0.0)));
    let pieces: Vec<_> = pieces.into_iter().enumerate().map(|(i, outline)| Piece { image: None, ..piece(i as u64, outline) }).collect();
    let matches = glyphs.map(|(ch, x)| vec![near(&face, ch, Point::new(x, 0.0), 0.0)]);
    let (votes, scripts) = (Votes::new(&[(face.id(), 3, 0.03)]), Scripts::default());
    let choice = Choice { votes: &votes, scripts: &scripts };
    let mut reading = Reading::default();
    for (pc, matches) in pieces.iter().zip(&matches) {
        reading.add(Part::new(pc, matches, &[], TOLERANCE, TOLERANCE, choice));
    }
    reading.end_line();
    let [word, bar] = reading.lines.as_slice() else { panic!("the word and bar were read on separate lines") };
    let mut lone = super::super::lone_pieces(&reading.lines, &HashSet::new(), TOLERANCE);
    super::super::add_neighbors(&mut lone, &reading.lines, &reading.beside);
    // Verification separated the letters, and only one glyph of B's compound was read.
    let mut verified = vec![word.part(0, 1).unwrap(), word.part(1, 2).unwrap(), bar.clone()];
    let glyphs_of = [(pieces[0].id, 1), (pieces[1].id, 2), (pieces[2].id, 1)].into_iter().collect();
    let mut unmatched = vec![];
    super::super::drop_incomplete_lines(&mut verified, &pieces, &glyphs_of, &lone, &mut unmatched);
    assert_eq!(unmatched, [pieces[1].id], "the bar still has A beside it");
}

#[test]
fn a_bar_painted_before_its_word_depends_on_the_letters_next_to_it() {
    let face = sans("Bold");
    let advance = |ch| face.advance(face.glyph_for(ch)) * SIZE / face.units_per_em();
    // The letters before the bar and after it. The first A of AWW ends more than half an em away from the bar.
    for (before, after) in [("Ai", ""), ("AWW", ""), ("A", "W")] {
        let mut end = 0.0;
        let mut places = vec![];
        for ch in before.chars().chain(['-']).chain(after.chars()) {
            places.push((ch, end));
            end += advance(ch);
        }
        let bar = places.remove(before.len());
        places.insert(0, bar);
        let pieces: Vec<Piece> = (0..).zip(&places).map(|(n, _)| Piece { image: None, ..piece(n, BezPath::new()) }).collect();
        let matches: Vec<_> = places.iter().map(|(ch, x)| vec![near(&face, *ch, Point::new(*x, 0.0), 0.0)]).collect();
        let (votes, scripts) = (Votes::new(&[(face.id(), 3, 0.03)]), Scripts::default());
        let choice = Choice { votes: &votes, scripts: &scripts };
        let mut reading = Reading::default();
        for (pc, matches) in pieces.iter().zip(&matches) {
            reading.add(Part::new(pc, matches, &[], TOLERANCE, TOLERANCE, choice));
        }
        reading.end_line();
        assert_eq!(glyphs(&reading.lines), format!("- Bold, {before}{after} Bold"));
        let mut lone = super::super::lone_pieces(&reading.lines, &HashSet::new(), TOLERANCE);
        super::super::add_neighbors(&mut lone, &reading.lines, &reading.beside);
        let next_to_it: Vec<NodeId> = pieces[before.len()..].iter().take(1 + after.len()).map(|pc| pc.id).collect();
        assert_eq!(lone.get(&pieces[0].id), Some(&vec![next_to_it]), "{before}-{after}");
    }
}

#[test]
fn consecutive_signs_try_another_advance_before_splitting() {
    use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, build_file_font};

    let db = FontDb::global();
    let family = "Retype Consecutive Signs";
    let sign = Rect::new(70.0, 250.0, 230.0, 310.0).to_path(0.1);
    let glyphs = [
        FileGlyph { ch: 'a', advance: 600.0, outline: Rect::new(50.0, 0.0, 490.0, 400.0).to_path(0.1) },
        FileGlyph { ch: 'b', advance: 600.0, outline: Rect::new(50.0, 0.0, 500.0, 700.0).to_path(0.1) },
        FileGlyph { ch: '-', advance: 400.0, outline: sign.clone() },
        FileGlyph { ch: '\u{2010}', advance: 300.0, outline: sign.clone() },
        FileGlyph { ch: '\u{2011}', advance: 500.0, outline: sign },
    ];
    let info =
        FileFontInfo { family: family.into(), style: "Regular".into(), postscript: "RetypeConsecutiveSigns-Regular".into(), ..Default::default() };
    assert_eq!(db.add_font(build_file_font(&info, &glyphs).unwrap()), 1);
    let face = db.face(family, "Regular").unwrap();
    let at = |ch, x| GlyphMatch { exact: true, ..near(&face, ch, Point::new(x * SIZE, 0.0), 0.0) };
    let matches = [at('a', 0.0), at('-', 0.6), at('-', 0.9), at('b', 1.4)];
    let pc = piece(0, BezPath::new());
    let mut line = super::super::new_line(&pc, &matches[0], vec![], 0.0);
    for (id, m) in matches.iter().enumerate().skip(1) {
        line.push(piece(id as u64, BezPath::new()).id, m);
    }
    let key = |k: usize| part_key(line.pieces[k], &matches[k]);
    let signs =
        [(key(1), vec![at('\u{2010}', 0.6), at('\u{2011}', 0.6)]), (key(2), vec![at('\u{2010}', 0.9), at('\u{2011}', 0.9)])].into_iter().collect();
    let miss = line.first_mismatch(&line.probe(false));
    assert_eq!(miss, Some(2));
    let mut budget = super::super::signs::budget(std::slice::from_ref(&line));
    assert_eq!(super::super::signs::go_on(&mut line, 4, miss, &signs, false, &mut budget), None);
    assert_eq!(line.text, "a\u{2010}\u{2011}b");
}

#[test]
fn a_bar_keeps_each_baseline_that_the_letter_after_it_can_lie_on() {
    let bold = sans("Bold");
    let at = |x: f64, down: f64| Point::new(x * SIZE, down * SIZE);
    let first = near(&bold, 'I', at(0.0, 0.0), 0.0);
    // The second bar fits an I above the baseline a little closer than one below it.
    let above = near(&bold, 'I', at(0.3, -0.03), 0.0);
    let below = GlyphMatch { residual: 0.012, pose_residual: 0.012, ..near(&bold, 'I', at(0.3, 0.03), 0.0) };
    // How many more bars stand between it and the T, how far down the T lies, and the baseline of the second bar.
    for (more, down, origin) in [(0_usize, -0.05, -0.03), (0, 0.05, 0.03), (1, -0.045, -0.03), (1, 0.045, 0.03)] {
        let between = (0..more).map(|_| vec![near(&bold, 'I', at(0.6, 0.0), 0.0)]);
        let letter = GlyphMatch { spread: first.spread, ..near(&bold, 'T', at(0.6 + 0.3 * more as f64, down), 0.0) };
        let shapes: Vec<_> = [vec![first.clone()], vec![above.clone(), below.clone()]].into_iter().chain(between).chain([vec![letter]]).collect();
        let read = lines(&shapes, &[(bold.id(), 1, 0.01)]);
        assert_eq!(glyphs(&read), format!("II{}T Bold", "I".repeat(more)), "{more} more, the T lies {down} em down");
        assert_eq!(read[0].matches[1].origin, at(0.3, origin), "{more} more, the T lies {down} em down");
    }
}

#[test]
fn a_line_starts_with_the_glyph_whose_own_pose_lies_closest() {
    let inter = bundled().face("Inter", "Regular").unwrap();
    // The I lies closest when it is turned by half a turn, and upright it lies farther than the l.
    let upright = near(&inter, 'I', Point::ORIGIN, 0.0);
    let turned = super::Pose { scale: upright.scale, angle: std::f64::consts::PI, origin: Point::new(SIZE * 0.3, -SIZE * 0.7) };
    let i = GlyphMatch { residual: 0.014, pose_residual: 0.02, alts: vec![turned], alt_residuals: vec![0.014], ..upright };
    let l = GlyphMatch { residual: 0.016, pose_residual: 0.016, ..near(&inter, 'l', Point::ORIGIN, 0.0) };
    assert_eq!(glyphs(&lines(&[vec![i, l]], &[(inter.id(), 1, 0.01)])), "l Regular");
}

#[test]
fn a_line_moves_to_the_font_that_its_other_letters_fit_better() {
    let (regular, bold) = (sans("Regular"), sans("Bold"));
    let at = |k: usize| Point::new(0.7 * SIZE * k as f64, 0.0);
    let fit =
        |face: &Arc<FontFace>, ch: char, k: usize, residual: f64| GlyphMatch { residual, pose_residual: residual, ..near(face, ch, at(k), 0.0) };
    let t = drawn(&bold, 'T', at(0));
    // The T matches the regular style alone, and the other letters both: `own` and `other` are how far they lie from the
    // regular and from the bold glyphs.
    let read = |own: f64, other: f64, first_is_bold: bool, work: u64| {
        let mut first = vec![fit(&regular, 'T', 0, 0.01)];
        first.extend(first_is_bold.then(|| fit(&bold, 'T', 0, 0.02)));
        let shapes =
            [first, vec![fit(&regular, 'o', 1, own), fit(&bold, 'o', 1, other)], vec![fit(&regular, 'm', 2, own), fit(&bold, 'm', 2, other)]];
        let pieces: Vec<Piece> = (0..3).map(|n| piece(n, if n == 0 { t.clone() } else { BezPath::new() })).collect();
        let index = [RetypeIndex::build_near(bundled(), [bold.clone()], &BTreeSet::new(), &[near_key(&t).unwrap()]).with_near_work(work)];
        let (votes, scripts) = (Votes::new(&[(regular.id(), 3, 0.05)]), Scripts::default());
        let choice = Choice { votes: &votes, scripts: &scripts };
        let mut reading = Reading::default();
        for (pc, matches) in pieces.iter().zip(&shapes) {
            reading.add(Part::new(pc, matches, &index, TOLERANCE, TOLERANCE, choice));
        }
        reading.end_line();
        assert_eq!(glyphs(&reading.lines), "Tom Regular");
        let (other, cut_short) = reading.held.in_better_font(&reading.lines[0], &reading.parts[0]);
        (glyphs(&other), cut_short)
    };
    let stays = (String::new(), false);
    assert_eq!(read(0.02, 0.005, false, NEAR_WORK), ("Tom Bold".to_string(), false));
    assert_eq!(read(0.005, 0.02, false, NEAR_WORK), stays, "the letters fit the font of the line better");
    assert_eq!(read(0.01, 0.01, false, NEAR_WORK), stays, "they fit both as well");
    assert_eq!(read(0.02, 0.005, true, NEAR_WORK), stays, "the votes of all letters chose between the fonts");
    assert_eq!(read(0.02, 0.005, false, 0), (String::new(), true), "no comparison is left for the T");
}

#[test]
fn a_letter_that_does_not_fit_the_better_font_of_its_line_stays_in_its_own() {
    let (regular, bold) = (sans("Regular"), sans("Bold"));
    let at = |k: usize| Point::new(0.7 * SIZE * k as f64, 0.0);
    // Each shape is a letter of `text` that fits the regular style, the bold one or both, as `styles` says: r, b or 2. The
    // letters of both lie closer to the bold glyphs. `breaks` is a shape before which the line ends.
    let read = |text: &str, styles: &str, breaks: Option<usize>| {
        let fits = |(k, (ch, style)): (usize, (char, char))| {
            let fit = |face: &Arc<FontFace>, residual: f64| GlyphMatch { residual, pose_residual: residual, ..near(face, ch, at(k), 0.0) };
            let mut matches = vec![];
            matches.extend((style != 'b').then(|| fit(&regular, 0.02)));
            matches.extend((style != 'r').then(|| fit(&bold, 0.005)));
            matches
        };
        let shapes: Vec<Vec<GlyphMatch>> = text.chars().zip(styles.chars()).enumerate().map(fits).collect();
        let pieces: Vec<Piece> = (0..shapes.len()).map(|n| piece(n as u64, BezPath::new())).collect();
        let (votes, scripts) = (Votes::new(&[(regular.id(), 4, 0.05), (bold.id(), 4, 0.05)]), Scripts::default());
        let choice = Choice { votes: &votes, scripts: &scripts };
        let mut reading = Reading::default();
        for (n, (pc, matches)) in pieces.iter().zip(&shapes).enumerate() {
            if breaks == Some(n) {
                reading.end_line();
            }
            reading.add(Part::new(pc, matches, &[], TOLERANCE, TOLERANCE, choice));
        }
        reading.end_line();
        let before = glyphs(&reading.lines);
        reading.in_better_fonts(false);
        let read: Vec<NodeId> = reading.lines.iter().flat_map(|l| l.pieces.clone()).collect();
        assert_eq!(read, pieces.iter().map(|pc| pc.id).collect::<Vec<_>>(), "{text}: every shape once, in order");
        (before, glyphs(&reading.lines), reading.beside)
    };
    // The first three are what `read` takes. The lines follow as they are read and then in better fonts, and then the places
    // of those that stand beside the line before them.
    type Row = (&'static str, &'static str, Option<usize>, &'static str, &'static str, &'static [usize]);
    let rows: [Row; _] = [
        ("Tom", "r22", None, "Tom Regular", "T Regular, om Bold", &[1]),
        ("omT", "22r", None, "omT Regular", "om Bold, T Regular", &[1]),
        ("omTom", "22r22", None, "omTom Regular", "om Bold, T Regular, om Bold", &[1, 2]),
        // The accent fits the regular style alone, and the o under it stays with it.
        ("To\u{301}mm", "r2r22", None, "To\u{301}mm Regular", "To\u{301} Regular, mm Bold", &[1]),
        // The a fits the bold style alone, so it started a line.
        ("Toma", "r22b", None, "Tom Regular, a Bold", "T Regular, oma Bold", &[1]),
        ("Toma", "r22b", Some(3), "Tom Regular, a Bold", "T Regular, om Bold, a Bold", &[1]),
    ];
    for (text, styles, breaks, before, after, beside) in rows {
        assert_eq!(read(text, styles, breaks), (before.to_string(), after.to_string(), beside.to_vec()), "{text} {styles} {breaks:?}");
    }
}

#[test]
fn a_bar_is_a_glyph_that_leaves_room_for_the_letter_after_it() {
    let bold = sans("Bold");
    let at = |x: f64| Point::new(x * SIZE, 0.0);
    // After an I, each bar lies closer to a period that starts 0.6 em farther on than to the I in its place.
    let bar = |k: usize| {
        let place = 0.3 * k as f64;
        let far = near(&bold, '.', at(place + 0.6), 0.0);
        let here = near(&bold, 'I', at(place), 0.0);
        vec![far, GlyphMatch { residual: 0.02, pose_residual: 0.02, ..here }]
    };
    let read = |bars: usize, letter: f64| {
        let mut shapes = vec![vec![near(&bold, 'I', at(0.0), 0.0)]];
        shapes.extend((1..=bars).map(bar));
        shapes.push(vec![near(&bold, 'T', at(letter), 0.0)]);
        glyphs(&lines(&shapes, &[(bold.id(), 1, 0.01)]))
    };
    for (bars, before, after) in [(1, "IIT Bold", "I.T Bold"), (2, "IIIT Bold", "I..T Bold"), (3, "IIIIT Bold", "I...T Bold")] {
        let next = 0.3 * (bars + 1) as f64;
        assert_eq!(read(bars, next), before, "the T starts before the last period");
        assert_eq!(read(bars, next + 0.6), after, "the T starts after the last period");
    }
}

#[test]
fn a_letter_changes_the_font_of_at_most_sixteen_bars_before_it() {
    let (regular, bold) = (sans("Regular"), sans("Bold"));
    // The bars fit an I of both styles and the T after them fits the bold one alone. Letters elsewhere fit the other.
    let votes = [(regular.id(), 2, 0.02), (bold.id(), 1, 0.01)];
    let read = |bars: usize| -> Vec<(String, String)> {
        let at = |k: usize| Point::new(0.3 * SIZE * k as f64, 0.0);
        let mut shapes: Vec<Vec<GlyphMatch>> = (0..bars).map(|k| [&regular, &bold].map(|face| near(face, 'I', at(k), 0.0)).to_vec()).collect();
        shapes.push(vec![near(&bold, 'T', at(bars), 0.0)]);
        lines(&shapes, &votes).into_iter().map(|l| (l.text, l.face.style.clone())).collect()
    };
    for bars in [1, MAX_HELD] {
        assert_eq!(read(bars), [("I".repeat(bars) + "T", "Bold".to_string())]);
    }
    let settled = ("I".repeat(MAX_HELD + 1), "Regular".to_string());
    assert_eq!(read(MAX_HELD + 1), [settled, ("T".to_string(), "Bold".to_string())]);
}
