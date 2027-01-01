//! The six composers: the Middle Eastern & South Asian ones shape complex scripts with the font's
//! layout tables and put right-to-left text in reading order, the Standard ones set the characters
//! glyph by glyph as the font maps them, in typed order.
//! Uses fonts built in code: [`conjunct_font`], with Ka K, halant a period and vowel sign I i, in
//! Devanagari and Gujarati, and a `half` ligature of K and the period into k, and [`typed_db`]'s.
use crate::test_fonts::{CONJUNCT_FAMILY, conjunct_font, remapped_source_sans, source_sans_gid};
use crate::*;
use kurbo::{BezPath, Point, Rect, Shape};
use vectorcraft_doc::{CharStyle, Composer, Justify, ParaDirection, ParaStyle, TextKind, TextObject, TextRun};

/// Ka, halant, Ka, vowel sign I in Devanagari, then in Gujarati.
const DEVANAGARI: &str = "क\u{94D}क\u{93F}";
const GUJARATI: &str = "ક\u{ACD}ક\u{ABF}";

fn db() -> FontDb {
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(conjunct_font().expect("the test font builds"));
    db
}

fn object(text: &str, composer: Composer) -> TextObject {
    let st = CharStyle { font_family: CONJUNCT_FAMILY.into(), font_style: "Regular".into(), size: 20.0, ..CharStyle::default() };
    let mut t = TextObject::point(Point::ZERO, text, st);
    t.para.composer = composer;
    t
}

/// The glyph ids drawn for `text` with `composer`, and each glyph's source cluster length.
fn drawn(db: &FontDb, text: &str, composer: Composer) -> Vec<(u32, usize)> {
    layout(db, &object(text, composer)).glyphs.iter().map(|g| (g.gid, g.len)).collect()
}

fn g(c: char) -> u32 {
    u32::from(source_sans_gid(c).expect("a Source Sans glyph"))
}

/// Under the ME&SA composers the conjunct forms (the vowel sign I drawn before its syllable and Ka's
/// half form, in Devanagari and in Gujarati); under the Standard ones each character
/// has its own glyph, in text order, as the font maps it.
#[test]
fn standard_composers_set_indic_text_glyph_by_glyph() {
    let db = db();
    let ids = |v: Vec<(u32, usize)>| v.into_iter().map(|(gid, _)| gid).collect::<Vec<_>>();
    for composer in [Composer::SingleLine, Composer::EveryLine, Composer::Balanced] {
        assert_eq!(ids(drawn(&db, DEVANAGARI, composer)), [g('i'), g('k'), g('K')], "{composer:?} Devanagari");
        assert_eq!(ids(drawn(&db, GUJARATI, composer)), [g('i'), g('k'), g('K')], "{composer:?} Gujarati");
    }
    for composer in [Composer::StandardSingleLine, Composer::StandardEveryLine, Composer::StandardBalanced] {
        let plain = [g('K'), g('.'), g('K'), g('i')];
        let devanagari = drawn(&db, DEVANAGARI, composer);
        assert_eq!(ids(devanagari.clone()), plain, "{composer:?} Devanagari");
        assert_eq!(ids(drawn(&db, GUJARATI, composer)), plain, "{composer:?} Gujarati");
        assert_eq!(devanagari.len(), plain.len());
        assert!(devanagari.iter().all(|&(_, len)| len == 3), "each glyph is one character's own cluster: {devanagari:?}");
    }
}

/// The composer is per paragraph: of two paragraphs of the same text, each is shaped by its own.
#[test]
fn each_paragraph_follows_its_own_composer() {
    let db = db();
    let mut t = object(&format!("{DEVANAGARI}\n{DEVANAGARI}"), Composer::EveryLine);
    let standard = vectorcraft_doc::ParaStyle { composer: Composer::StandardEveryLine, ..t.para.clone() };
    t.set_paragraph_styles(vec![t.para.clone(), standard]);
    let l = layout(&db, &t);
    let second = DEVANAGARI.len() + 1;
    let of = |from: usize, to: usize| l.glyphs.iter().filter(|g| (from..to).contains(&g.byte) && g.len > 0).map(|g| g.gid).collect::<Vec<_>>();
    assert_eq!(of(0, second), [g('i'), g('k'), g('K')], "ME&SA paragraph");
    assert_eq!(of(second, second + DEVANAGARI.len()), [g('K'), g('.'), g('K'), g('i')], "Standard paragraph");
}

/// Layout's composer override ([`LayoutOptions::composer`]) decides the shaping too.
#[test]
fn the_layout_composer_override_decides_the_shaping() {
    let db = db();
    let t = object(DEVANAGARI, Composer::EveryLine);
    let with = |c| layout_with(&db, &t, &LayoutOptions { composer: Some(c), ..Default::default() }).glyphs.len();
    assert_eq!((with(Composer::SingleLine), with(Composer::StandardSingleLine)), (3, 4));
}

/// Standard composers break lines as the ME&SA ones do (`is_single_line`), and old files' composers
/// keep their meaning.
#[test]
fn composers_split_into_breaking_and_shaping() {
    use Composer::*;
    for (c, single, shapes) in
        [(SingleLine, true, true), (EveryLine, false, true), (StandardSingleLine, true, false), (StandardEveryLine, false, false)]
    {
        assert_eq!((c.is_single_line(), c.shapes_complex_scripts()), (single, shapes), "{c:?}");
        assert_eq!(c.with_breaking(single), c, "{c:?}");
        assert_eq!(
            (c.with_breaking(!single).is_single_line(), c.with_breaking(!single).shapes_complex_scripts()),
            (!single, shapes),
            "{c:?} toggled"
        );
    }
    assert_eq!(Composer::default(), EveryLine, "new type and old documents are ME&SA Every-line");
}

/// A joiner or non-joiner has no glyph in most fonts and the shaper hides it; a Standard composer
/// draws it as no width at all, not as a missing-glyph box.
#[test]
fn standard_composers_give_format_characters_no_width() {
    let db = db();
    let text = "क\u{200C}क";
    for composer in [Composer::StandardSingleLine, Composer::StandardEveryLine, Composer::StandardBalanced] {
        let l = layout(&db, &object(text, composer));
        let widths: Vec<f64> = l.glyphs.iter().map(|g| g.advance).collect();
        assert_eq!(widths.len(), 3, "{composer:?}: {widths:?}");
        assert_eq!(widths[1], 0.0, "{composer:?}: the non-joiner takes no room: {widths:?}");
        assert!(widths[0] > 0.0 && widths[2] > 0.0, "{composer:?}: {widths:?}");
        // The test font maps no space: the control must still draw nothing (not glyph 0's outline).
        assert!(l.glyphs[1].outline.elements().is_empty(), "{composer:?}: the non-joiner has no ink");
    }
}

const TYPED_FAMILY: &str = "Typed Order Sans";

/// A font whose Hebrew, Arabic and Thaana letters have the glyphs of Latin capitals, with both
/// brackets of each pair: Alef A, Bet B and Gimel C, Seen S, Lam L, Alef I and Meem M, Haa X and
/// Shaviyani Y.
fn typed_db() -> FontDb {
    let hebrew = [('\u{5D0}', 'A'), ('\u{5D1}', 'B'), ('\u{5D2}', 'C')];
    let arabic = [('\u{633}', 'S'), ('\u{644}', 'L'), ('\u{627}', 'I'), ('\u{645}', 'M')];
    let thaana = [('\u{780}', 'X'), ('\u{781}', 'Y')];
    let others = "abc1 ()[]".chars().map(|c| (c, c));
    let letters: Vec<(char, char)> = hebrew.into_iter().chain(arabic).chain(thaana).chain(others).collect();
    let db = FontDb::with_font_dirs(vec![]);
    let font = remapped_source_sans(TYPED_FAMILY, "TypedOrderSans-Regular", &letters).expect("the test font builds");
    assert_eq!(db.add_font(font), 1);
    db
}

/// Point type `text` in [`typed_db`]'s font, aligned by its direction.
fn typed(text: &str, composer: Composer, direction: Option<ParaDirection>) -> TextObject {
    let style = CharStyle { font_family: TYPED_FAMILY.into(), font_style: "Regular".into(), size: 20.0, ..CharStyle::default() };
    let mut t = TextObject::point(Point::ZERO, text, style);
    (t.para.composer, t.para.direction, t.para.justify) = (composer, direction, Justify::Auto);
    t
}

/// The glyphs on line `line` of `l` in [`typed_db`]'s font from the line's start to its end, each as the
/// character it shows.
fn shown(l: &TextLayout, line: usize) -> String {
    let mut glyphs: Vec<_> = l.glyphs.iter().filter(|g| g.line == line && g.len > 0).map(|g| (l.logical_point(g.origin).x, g.gid)).collect();
    glyphs.sort_by(|a, b| a.0.total_cmp(&b.0));
    glyphs.iter().map(|&(_, gid)| "ABCSLIMXYabc1 ()[]".chars().find(|&c| g(c) == gid).unwrap_or('?')).collect()
}

fn straight_path(length: f64) -> TextKind {
    let mut line = BezPath::new();
    line.move_to((0.0, 0.0));
    line.line_to((length, 0.0));
    TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&line), start: 0.0, end: None }
}

/// A Standard composer draws the characters of a line from left to right as they are typed, and a
/// bracket as the one that was typed: also where a style change leaves the bracket in a piece of its
/// own, in a run with a Character Direction, and down a column. The paragraph's direction only picks
/// the side that Auto aligns the line to. The other composers draw the same text in reading order.
#[test]
fn standard_composers_set_right_to_left_text_in_typed_order() {
    let db = typed_db();
    let (ltr, rtl) = (Some(ParaDirection::LeftToRight), Some(ParaDirection::RightToLeft));
    let hebrew = "(\u{5D0}\u{5D1}\u{5D2}) abc [\u{5D0}]";
    for (text, direction, as_typed, as_read, right_to_left) in [
        (hebrew, None, "(ABC) abc [A]", "[A] abc (CBA)", true),
        (hebrew, rtl, "(ABC) abc [A]", "[A] abc (CBA)", true),
        (hebrew, ltr, "(ABC) abc [A]", "(CBA) abc [A]", false),
        ("(\u{633}\u{644}\u{627}\u{645})", None, "(SLIM)", "(MILS)", true),
        ("(\u{780}\u{781})", None, "(XY)", "(YX)", true),
        ("(abc) 1", rtl, "(abc) 1", "1 (abc)", true),
    ] {
        for composer in [Composer::SingleLine, Composer::EveryLine, Composer::Balanced] {
            assert_eq!(shown(&layout(&db, &typed(text, composer, direction)), 0), as_read, "{composer:?}, {direction:?}");
        }
        for composer in [Composer::StandardSingleLine, Composer::StandardEveryLine, Composer::StandardBalanced] {
            let whole = typed(text, composer, direction);
            let style = &whole.runs[0].style;
            let sizes = [20.0, 21.0].into_iter().cycle();
            let apart = text.chars().zip(sizes).map(|(c, size)| TextRun::new(c.to_string(), CharStyle { size, ..style.clone() })).collect();
            let set_apart = TextRun::new(text, CharStyle { char_direction: rtl, ..style.clone() });
            for (case, t) in [
                ("a piece for each character", TextObject { runs: apart, ..whole.clone() }),
                ("a Character Direction", TextObject { runs: vec![set_apart], ..whole.clone() }),
                ("a column", TextObject { vertical: true, ..whole.clone() }),
                ("one piece", whole),
            ] {
                let (l, at) = (layout(&db, &t), format!("{text:?} in {case}, {composer:?}, {direction:?}"));
                assert_eq!(shown(&l, 0), as_typed, "{at}");
                let line = &l.lines[0];
                assert_eq!((line.rtl, line.para_rtl, l.glyphs.iter().any(|g| g.rtl)), (false, right_to_left, false), "{at}");
                let anchored = if right_to_left { line.x1 } else { line.x0 };
                assert!(anchored.abs() < 1e-6, "{at}: {line:?}");
            }
        }
    }
    // The layout's composer override decides the order too.
    let standard = LayoutOptions { composer: Some(Composer::StandardSingleLine), ..Default::default() };
    assert_eq!(shown(&layout_with(&db, &typed(hebrew, Composer::EveryLine, None), &standard), 0), "(ABC) abc [A]");
}

/// A control typed before two Latin letters sets them from right to left. With a Standard composer they
/// stay in typed order.
#[test]
fn a_typed_direction_control_leaves_typed_order() {
    let db = typed_db();
    let text = "\u{202E}ab\u{202C}";
    let (a, b) = (text.find('a').unwrap(), text.find('b').unwrap());
    for (composer, order) in [(Composer::EveryLine, [b, a]), (Composer::StandardEveryLine, [a, b])] {
        let l = layout(&db, &typed(text, composer, None));
        let mut letters: Vec<_> = l.glyphs.iter().filter(|g| [a, b].contains(&g.byte)).map(|g| (g.origin.x, g.byte)).collect();
        letters.sort_by(|g, h| g.0.total_cmp(&h.0));
        assert_eq!(letters.iter().map(|g| g.1).collect::<Vec<_>>(), order, "{composer:?}: {letters:?}");
    }
}

/// A Character Direction on one letter of a ligature leaves the ligature whole with a Standard composer,
/// which doesn't use it. With another composer each letter has a glyph of its own.
#[test]
fn a_character_direction_splits_no_ligature_with_a_standard_composer() {
    for direction in [ParaDirection::LeftToRight, ParaDirection::RightToLeft] {
        for (composer, glyphs) in [(Composer::StandardEveryLine, 1), (Composer::EveryLine, 2)] {
            let style = CharStyle { font_family: "Source Serif 4".into(), size: 20.0, ..CharStyle::default() };
            let mut t = TextObject::point(Point::ZERO, "f", style.clone());
            t.runs.push(TextRun::new("i", CharStyle { char_direction: Some(direction), ..style }));
            t.para.composer = composer;
            assert_eq!(layout(FontDb::global(), &t).glyphs.len(), glyphs, "{composer:?}, {direction:?}");
        }
    }
}

/// Each paragraph is ordered by its own composer, in point type and on a path, where the paragraphs
/// follow one another. The caret of the one line on the path has the direction of the first paragraph.
#[test]
fn each_paragraph_is_ordered_by_its_own_composer() {
    let db = typed_db();
    for (composers, lines, on_path) in [
        ([Composer::StandardEveryLine, Composer::EveryLine], ["(AB)", "(BA)"], "(AB)(BA)"),
        ([Composer::EveryLine, Composer::StandardEveryLine], ["(BA)", "(AB)"], "(BA)(AB)"),
    ] {
        let mut t = typed("(\u{5D0}\u{5D1})\n(\u{5D0}\u{5D1})", composers[0], None);
        t.set_paragraph_styles(composers.map(|composer| ParaStyle { composer, ..t.para.clone() }).into());
        let l = layout(&db, &t);
        assert_eq!([shown(&l, 0), shown(&l, 1)], lines);
        assert_eq!(l.lines.iter().map(|line| line.rtl).collect::<Vec<_>>(), composers.map(Composer::shapes_complex_scripts));
        t.kind = straight_path(400.0);
        let l = layout(&db, &t);
        assert_eq!(shown(&l, 0), on_path);
        let told: Vec<_> = l.lines.iter().map(|line| (line.rtl, line.para_rtl)).collect();
        assert_eq!(told, [(composers[0].shapes_complex_scripts(), true)]);
    }
}

/// A Standard composer sets a right-to-left paragraph as it sets the same text in a left-to-right one,
/// with every alignment, and Auto as Right where the text has no tab: its indents, its list markers, its
/// tabs and the punctuation that hangs at its margins are on the same sides.
#[test]
fn a_standard_composer_sets_both_directions_alike() {
    use vectorcraft_doc::text::{Bullet, ParaList};
    type Edit = fn(&mut TextObject);
    fn area(t: &mut TextObject) {
        t.kind = TextKind::Area { frame: craft_geom::PathData::from_bezpath(&Rect::new(0.0, 0.0, 130.0, 400.0).to_path(0.1)) };
    }
    const WORDS: &str = "שלום עולם (1) abc de-fg, שלום עולם abc";
    let cases: [(&str, &str, Edit); _] = [
        ("point type with a forced line break and spaces at its ends", "שלום  \u{2028}abc  ", |_| {}),
        ("area type", WORDS, area),
        ("area type with tabs", "שלום\tabc\tab", area),
        ("tracked area type", WORDS, |t| {
            area(t);
            t.runs[0].style.tracking = 200.0;
        }),
        ("punctuation at the margins", "“שלום” “abc”, “שלום”.", |t| {
            area(t);
            t.optical_margin = true;
        }),
        ("a list", WORDS, |t| {
            area(t);
            (t.para.left_indent, t.para.first_line_indent, t.para.right_indent) = (18.0, -18.0, 5.0);
            t.para.list = Some(ParaList::bulleted(Bullet::Dot));
        }),
        ("a column", WORDS, |t| t.vertical = true),
        ("a path", "שלום abc", |t| t.kind = straight_path(400.0)),
        // The brackets leave less room between them than the two quotation marks are wide.
        ("a circle with punctuation at its brackets", "“שלום abc”", |t| {
            let circle = craft_geom::PathData::from_bezpath(&kurbo::Circle::new((0.0, 0.0), 100.0).to_path(0.1));
            t.kind = TextKind::OnPath { path: circle, start: 0.0, end: Some(0.99) };
            t.optical_margin = true;
        }),
    ];
    for (case, text, edit) in cases {
        let set = |direction, justify| {
            let mut t = TextObject::point(Point::ZERO, text, CharStyle { size: 20.0, ..CharStyle::default() });
            edit(&mut t);
            (t.para.composer, t.para.direction, t.para.justify) = (Composer::StandardEveryLine, Some(direction), justify);
            layout(FontDb::global(), &t)
        };
        let placed = |l: &TextLayout| l.glyphs.iter().map(|g| (g.gid, g.byte, g.origin, g.advance)).collect::<Vec<_>>();
        for (justify, left_to_right) in [
            (Justify::Auto, Justify::Right),
            (Justify::Left, Justify::Left),
            (Justify::Center, Justify::Center),
            (Justify::Right, Justify::Right),
            (Justify::JustifyLeft, Justify::JustifyLeft),
            (Justify::JustifyCenter, Justify::JustifyCenter),
            (Justify::JustifyRight, Justify::JustifyRight),
            (Justify::JustifyAll, Justify::JustifyAll),
        ] {
            // Right places the text before the last tab at the left edge, while Auto aligns the whole line.
            if case == "area type with tabs" && justify == Justify::Auto {
                continue;
            }
            let l = set(ParaDirection::RightToLeft, justify);
            assert!(!l.lines.is_empty() && l.lines.iter().all(|line| line.para_rtl && !line.rtl), "{case}, {justify:?}: {:?}", l.lines);
            assert_eq!(placed(&l), placed(&set(ParaDirection::LeftToRight, left_to_right)), "{case}, {justify:?}");
        }
    }
}

/// A reader sets a right-to-left letter, the characters of a right-to-left override and the signs between
/// two Arabic-Indic numbers right to left in left-to-right text. One Arabic-Indic number keeps its
/// order, and so does a letter in a left-to-right override.
#[test]
fn a_reader_sets_some_characters_right_to_left() {
    for (text, set) in [
        ("ab \u{5D0}", true),
        ("a\u{202E}b\u{202C}", true),
        ("\u{661}\u{662} / \u{663}\u{664}", true),
        ("\u{661}\u{662}", false),
        ("\u{202D}ab \u{5D0}\u{202C}", false),
        ("ab (1)", false),
        ("", false),
    ] {
        assert_eq!(reader_sets_rtl(text), set, "{text:?}");
    }
}

/// A Hebrew or Arabic letter counts as a right-to-left letter in a left-to-right override too. An
/// Arabic-Indic digit and a right-to-left override do not.
#[test]
fn right_to_left_letters_are_found_in_an_override() {
    for (text, found) in
        [("\u{202D}ab \u{5D0}\u{202C}", true), ("\u{202D}\u{633}\u{202C}", true), ("\u{661} / \u{662}", false), ("a\u{202E}b\u{202C}", false)]
    {
        assert_eq!(crate::has_rtl_letter(text), found, "{text:?}");
    }
}

/// A reader can change the order of type that has a Standard composer and a character of right-to-left
/// text.
#[test]
fn typed_order_can_change_with_a_standard_composer_and_right_to_left_text() {
    use Composer::{EveryLine, StandardEveryLine, StandardSingleLine};
    for (text, composers, can) in [
        ("ab\n\u{5D0}", [EveryLine, StandardSingleLine], true),
        ("\u{661} / \u{662}\n", [StandardEveryLine, EveryLine], true),
        ("ab\n\u{5D0}", [EveryLine, EveryLine], false),
        ("ab\n(1)", [StandardEveryLine, StandardEveryLine], false),
    ] {
        let mut t = TextObject::point(Point::ZERO, text, CharStyle::default());
        t.set_paragraph_styles(composers.into_iter().map(|composer| ParaStyle { composer, ..ParaStyle::default() }).collect());
        assert_eq!(typed_order_can_change(&t), can, "{text:?}, {composers:?}");
    }
}
