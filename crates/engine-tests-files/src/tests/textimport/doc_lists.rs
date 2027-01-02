//! The list numbers and bullets of a placed Word 97-2003 document, by the rules of a `.docx` document, and
//! its changes of the type size by font levels.

use vectorcraft_doc::TextObject;

use super::doc_pictures::place;
use super::{Word97, list_markers, place_doc, prls, prm1, session};

const UNREAD: &str = "the Word document's list numbers, bullets and list indents that can't be read were left out";
const PICTURE_BULLETS: &str = "the Word document's picture bullets were left out, and the characters it has for them were placed";
const TABLES: &str = "the Word document's tables were placed as paragraphs with their cells separated by tabs";
const FIELDS: &str = "the Word document's fields were placed as the text of their results";
const NOTES: &str = "the Word document's footnotes were placed after its text, numbered from 1";
const FONT_LEVELS: &str = "the Word document's changes of the type size by font levels were left out";

/// The number formats (nfc) of a list level.
const DECIMAL: u8 = 0;
const UPPER_ROMAN: u8 = 1;
const LOWER_LETTER: u8 = 4;
const DECIMAL_ZERO: u8 = 0x16;
const BULLET: u8 = 0x17;
/// The flags of a list level: its numbers are in Arabic digits, and it restarts only after the levels before
/// `ilvlRestartLim`.
const LEGAL: u8 = 4;
const NO_RESTART: u8 = 8;

/// A list level (LVL) that starts at 1 and has a tab after its marker.
#[derive(Clone)]
struct Lvl {
    start: i32,
    format: u8,
    flags: u8,
    /// The number text, with U+0000 to U+0008 for the numbers of the levels.
    text: &'static str,
    papx: Vec<u8>,
    chpx: Vec<u8>,
}

impl Lvl {
    /// A level whose marker hangs 18 pt before the start indent `left`, in twips.
    fn new(format: u8, text: &'static str, left: i16) -> Self {
        let papx = prls(&[(0x840F, &left.to_le_bytes()), (0x8411, &(-360i16).to_le_bytes())]);
        Self { start: 1, format, flags: 0, text, papx, chpx: vec![] }
    }

    fn bytes(&self) -> Vec<u8> {
        let units: Vec<u16> = self.text.encode_utf16().collect();
        let mut lvlf = [0u8; 28];
        lvlf[..4].copy_from_slice(&self.start.to_le_bytes());
        (lvlf[4], lvlf[5]) = (self.format, self.flags);
        let numbers = units.iter().enumerate().filter(|(_, unit)| **unit < 9);
        for (slot, (at, _)) in lvlf[6..15].iter_mut().zip(numbers) {
            *slot = at as u8 + 1;
        }
        (lvlf[24], lvlf[25]) = (self.chpx.len() as u8, self.papx.len() as u8);
        let text = units.iter().flat_map(|unit| unit.to_le_bytes()).collect();
        [lvlf.to_vec(), self.papx.clone(), self.chpx.clone(), (units.len() as u16).to_le_bytes().to_vec(), text].concat()
    }
}

/// An override (LFO) of the list of its number, from 0, and the levels it changes: each one's index, start
/// and formatting.
type Override = (u32, Vec<(u32, Option<i32>, Option<Lvl>)>);

/// A document with the text `text`, whose paragraphs have the properties `paras`, the lists `lists` and the
/// overrides `overrides`. A list of one level is a simple one, and any other has nine, the last given one
/// again for those not given.
fn document(text: &'static str, paras: &[Vec<u8>], lists: &[Vec<Lvl>], overrides: &[Override]) -> Word97 {
    let marks = text.chars().enumerate().filter(|(_, c)| matches!(c, '\r' | '\u{7}')).map(|(at, _)| at as u32);
    let (mut plf_lst, mut list_levels) = ((lists.len() as u16).to_le_bytes().to_vec(), vec![]);
    for (id, levels) in lists.iter().enumerate() {
        let mut lstf = [0u8; 28];
        lstf[..4].copy_from_slice(&(100 + id as u32).to_le_bytes());
        lstf[26] = u8::from(levels.len() == 1);
        plf_lst.extend(lstf);
        let count = if levels.len() == 1 { 1 } else { 9 };
        list_levels.extend((0..count).flat_map(|i| levels[i.min(levels.len() - 1)].bytes()));
    }
    let mut plf_lfo = (overrides.len() as u32).to_le_bytes().to_vec();
    let mut data = vec![];
    for (list, levels) in overrides {
        let mut lfo = [0u8; 16];
        lfo[..4].copy_from_slice(&(100 + list).to_le_bytes());
        lfo[12] = levels.len() as u8;
        plf_lfo.extend(lfo);
        data.extend([0xFF; 4]);
        for (index, start, level) in levels {
            data.extend(start.unwrap_or_default().to_le_bytes());
            data.extend((index | (u32::from(start.is_some()) << 4) | (u32::from(level.is_some()) << 5)).to_le_bytes());
            data.extend(level.iter().flat_map(Lvl::bytes));
        }
    }
    plf_lfo.extend(data);
    Word97 {
        pieces: vec![(text, text.is_ascii())],
        papx: marks.zip(paras).map(|(at, grpprl)| (at, 0, grpprl.clone())).collect(),
        fonts: vec!["Arial", "Symbol"],
        symbol_fonts: vec![1],
        lists: plf_lst,
        list_levels,
        list_overrides: plf_lfo,
        ..Word97::default()
    }
}

/// The properties of a paragraph at level `level` of the list of `sprmPIlfo` `ilfo`.
fn item(ilfo: i16, level: u8) -> Vec<u8> {
    prls(&[(0x460B, &ilfo.to_le_bytes()), (0x260A, &[level])])
}

/// The paragraphs of `t`, each with the marker its list draws before it and "|" between them.
fn shown(t: &TextObject) -> Vec<String> {
    let text = t.plain_text();
    list_markers(t).into_iter().zip(text.split('\n')).map(|(marker, line)| format!("{}|{line}", marker.unwrap_or_default())).collect()
}

/// The start indent and the first line's indent of each paragraph of `t`, in points.
fn indents(t: &TextObject) -> Vec<(f64, f64)> {
    let level = |p: &vectorcraft_doc::ParaStyle| p.list.map_or(0.0, |list| list.level_indent());
    t.paragraph_styles().iter().map(|p| (p.left_indent + level(p), p.first_line_indent)).collect()
}

/// `1.`, then `a.`, then a dot.
fn nested() -> Vec<Lvl> {
    vec![Lvl::new(DECIMAL, "\0.", 720), Lvl::new(LOWER_LETTER, "\u{1}.", 1440), Lvl::new(BULLET, "\u{2022}", 2160)]
}

#[test]
fn doc_list_paragraphs_have_their_numbers_bullets_and_indents() {
    let paras = [item(1, 0), item(1, 1), item(1, 1), item(1, 0), item(1, 1), item(1, 2), vec![]];
    let doc = document("one\ra\rb\rtwo\rc\rdot\rplain\r", &paras, &[nested()], &[(0, vec![])]);
    let (t, warnings) = place(&mut session(), &doc);
    assert_eq!(shown(&t), ["1.|one", "a.|a", "b.|b", "2.|two", "a.|c", "\u{2022}|dot", "|plain"]);
    let (first, second, third) = ((36.0, -18.0), (72.0, -18.0), (108.0, -18.0));
    assert_eq!(indents(&t), [first, second, second, first, second, third, (0.0, 0.0)]);
    assert_eq!(warnings, [""; 0]);
}

#[test]
fn doc_list_paragraphs_take_their_list_from_their_style() {
    let mut doc = document("a\rb\r", &[], &[nested()], &[(0, vec![])]);
    doc.styles = vec![Some((1, 0x0FFF, vec![], vec![])), Some((1, 0, item(1, 1), vec![]))];
    doc.papx = vec![(1, 0, vec![]), (3, 1, vec![])];
    assert_eq!(shown(&place(&mut session(), &doc).0), ["|a", "a.|b"]);
}

#[test]
fn doc_list_overrides_count_on_and_take_their_own_starts_and_levels() {
    let paras = [item(1, 0), item(2, 0), item(2, 0), item(1, 0), item(3, 0), item(4, 0)];
    let own = Lvl { start: 9, ..Lvl::new(LOWER_LETTER, "\0.", 1000) };
    let overrides = [
        (0, vec![]),
        // A start of its own.
        (0, vec![(0, Some(5), None)]),
        // Its own formatting, which has the start when both are given.
        (0, vec![(0, Some(5), Some(own))]),
        (1, vec![]),
    ];
    let doc = document("a\rb\rc\rd\re\rf\r", &paras, &[nested(), vec![Lvl::new(UPPER_ROMAN, "\0.", 720)]], &overrides);
    let (t, _) = place(&mut session(), &doc);
    assert_eq!(shown(&t), ["1.|a", "5.|b", "6.|c", "7.|d", "i.|e", "I.|f"]);
    assert_eq!(indents(&t).get(4), Some(&(50.0, -18.0)));
}

/// `fLegal` writes the numbers in Arabic digits except those in two digits, and `fNoRestart` with a limit of
/// 0 keeps a level counting. A marker that no VectorCraft list has is text, with a tab after it.
#[test]
fn doc_list_levels_can_be_legal_and_go_on_counting() {
    let levels = vec![
        Lvl::new(UPPER_ROMAN, "\0.", 720),
        Lvl { flags: LEGAL | NO_RESTART, ..Lvl::new(UPPER_ROMAN, "\0.\u{1}", 1440) },
        Lvl { flags: LEGAL, ..Lvl::new(DECIMAL_ZERO, "\0-\u{2}%", 2160) },
        Lvl::new(DECIMAL, "\0)", 720),
    ];
    let paras = [item(1, 0), item(1, 1), item(1, 0), item(1, 1), item(1, 2), item(1, 3)];
    let (t, _) = place(&mut session(), &document("a\rb\rc\rd\re\rf\r", &paras, &[levels], &[(0, vec![])]));
    assert_eq!(shown(&t), ["I.|a", "|1.1\tb", "II.|c", "|2.2\td", "|2-01%\te", "|II)\tf"]);
    // The tab goes to the start indent.
    let stops: Vec<Vec<f64>> = t.paragraph_styles().iter().map(|p| p.tabs.iter().map(|tab| tab.position).collect()).collect();
    assert_eq!(stops, [vec![], vec![72.0], vec![], vec![72.0], vec![108.0], vec![36.0]]);
}

#[test]
fn doc_lists_start_again_in_each_note() {
    let doc = Word97 {
        ccp_text: Some(6),
        stories: [7, 0, 0, 0, 0, 0],
        note_refs: [vec![(3, 1), (4, 1)], vec![]],
        note_cps: [vec![0, 3, 6, 7], vec![]],
        ..document("a\rb\u{2}\u{2}\r\u{2}c\r\u{2}d\r\r", &[item(1, 0), item(1, 0), item(1, 0), item(1, 0)], &[nested()], &[(0, vec![])])
    };
    let (t, warnings) = place(&mut session(), &doc);
    assert_eq!(shown(&t), ["1.|a", "2.|b12", "1.|1c", "1.|2d"]);
    assert_eq!(warnings, [NOTES]);
}

/// The indents of a level replace the paragraph's own, except where its `sprmPIlfo` is negative. The values
/// that name no list, and the level 12, leave the paragraph out of its list.
#[test]
fn doc_list_indents_and_paragraphs_out_of_a_list() {
    let indented = |ilfo: i16, level: u8| [item(ilfo, level), prls(&[(0x840F, &400i16.to_le_bytes())])].concat();
    let paras = [indented(1, 0), indented(-1, 0), indented(1, 12), indented(0, 0), indented(-2047, 0), indented(2047, 0), indented(1, 0)];
    let (t, warnings) = place(&mut session(), &document("a\rb\rc\rd\re\rf\rg\r", &paras, &[nested()], &[(0, vec![])]));
    assert_eq!(shown(&t), ["1.|a", "2.|b", "|c", "|d", "|e", "|f", "3.|g"]);
    let own = (20.0, 0.0);
    assert_eq!(indents(&t), [(36.0, -18.0), own, own, own, own, own, (36.0, -18.0)]);
    assert_eq!(warnings, [""; 0]);
}

#[test]
fn doc_list_markers_in_table_cells_are_text() {
    let cell = |props: Vec<u8>| [props, prls(&[(0x2416, &[1])])].concat();
    let paras = [cell(item(1, 0)), cell(item(1, 0)), cell(prls(&[(0x2417, &[1])])), item(1, 0)];
    let (t, warnings) = place(&mut session(), &document("a\u{7}b\u{7}\u{7}c\r", &paras, &[nested()], &[(0, vec![])]));
    assert_eq!(shown(&t), ["|1. a\t2. b", "3.|c"]);
    assert_eq!(indents(&t), [(0.0, 0.0), (36.0, -18.0)]);
    assert_eq!(warnings, [TABLES]);
}

/// The second cell is empty and lacks `sprmPFInTable`. Its cell mark puts it in the table.
#[test]
fn doc_list_marker_of_a_cell_that_only_its_mark_puts_in_the_table_is_text() {
    let cell = |props: Vec<u8>| [props, prls(&[(0x2416, &[1])])].concat();
    let paras = [cell(item(1, 0)), item(1, 0), cell(prls(&[(0x2417, &[1])])), item(1, 0)];
    let (t, _) = place(&mut session(), &document("a\u{7}\u{7}\u{7}c\r", &paras, &[nested()], &[(0, vec![])]));
    assert_eq!(shown(&t), ["|1. a\t2.", "3.|c"]);
    assert_eq!(indents(&t), [(0.0, 0.0), (36.0, -18.0)]);
    // A hidden mark ends no cell, so the text goes on in the line of a list.
    let mut hidden = document("a\u{7}b\r", &[item(1, 0), item(1, 0)], &[nested()], &[(0, vec![])]);
    hidden.chpx = vec![(1, 2, prls(&[(0x083C, &[1])]))];
    let (t, warnings) = place(&mut session(), &hidden);
    assert_eq!(shown(&t), ["1.|ab"]);
    assert_eq!(indents(&t), [(36.0, -18.0)]);
    assert_eq!(warnings, [""; 0]);
}

/// A cell mark in the instructions of a field is left out with them, so the paragraph is in no table.
#[test]
fn doc_list_marker_before_a_cell_mark_in_field_instructions_is_that_of_a_list() {
    let doc = document("a\u{13}x\u{7}y\u{14}b\u{15}\rc\r", &[item(1, 0), item(1, 0), item(1, 0)], &[nested()], &[(0, vec![])]);
    let (t, warnings) = place(&mut session(), &doc);
    assert_eq!(shown(&t), ["1.|ab", "2.|c"]);
    assert_eq!(indents(&t), [(36.0, -18.0), (36.0, -18.0)]);
    assert_eq!(warnings, [FIELDS]);
}

/// A line that goes on after a hidden paragraph mark is in a table when a later mark ends a cell, and its
/// marker is text there. The mark can be in a field or a covered cell too.
#[test]
fn doc_list_marker_of_a_line_that_a_later_mark_puts_in_a_table_is_text() {
    let in_table = |props: Vec<u8>| [props, prls(&[(0x2416, &[1])])].concat();
    let row = || in_table(prls(&[(0x2417, &[1])]));
    // A row of two cells, the second merged into the first.
    let merged = || [row(), prls(&[(0x7621, &[0, 2, 0xE8, 3]), (0x5624, &[0, 2])])].concat();
    let rows = [
        ("one hidden mark", "a\rb\u{7}\u{7}c\r", vec![item(1, 0), item(1, 0), row(), item(1, 0)], vec![1], "|1. ab", vec![TABLES]),
        ("two", "a\r\rb\u{7}\u{7}c\r", vec![item(1, 0), item(1, 0), vec![], row(), item(1, 0)], vec![1, 2], "|1. ab", vec![TABLES]),
        (
            "a mark in a field",
            "a\u{13}x\ry\u{14}b\u{15}\u{7}\u{7}c\r",
            vec![item(1, 0), vec![], row(), item(1, 0)],
            vec![],
            "|1. ab",
            vec![FIELDS, TABLES],
        ),
        (
            "a covered cell",
            "a\u{7}x\ry\u{7}\u{7}c\r",
            vec![item(1, 0), in_table(vec![]), in_table(vec![]), merged(), item(1, 0)],
            vec![1],
            "|1. a",
            vec![TABLES],
        ),
    ];
    for (what, text, paras, hidden, line, warned) in rows {
        let mut doc = document(text, &paras, &[nested()], &[(0, vec![])]);
        doc.chpx = hidden.into_iter().map(|at| (at, at + 1, prls(&[(0x083C, &[1])]))).collect();
        let (t, warnings) = place(&mut session(), &doc);
        assert_eq!(shown(&t), [line, "2.|c"], "{what}");
        assert_eq!(indents(&t), [(0.0, 0.0), (36.0, -18.0)], "{what}");
        assert_eq!(warnings, warned, "{what}");
    }
}

/// The marker of a table cell with a field is text also where the properties of its mark are the last within the
/// limit of 16 MB: they aren't counted again to find whether the line ends a cell.
#[test]
fn doc_list_marker_of_a_cell_with_a_field_is_text_up_to_the_property_limit() {
    let last = |before: usize| {
        let text = format!("{}a\u{13}x\u{14}b\u{15}\u{7}", "x\r".repeat(before));
        let paras: Vec<Vec<u8>> = std::iter::repeat_n(vec![], before).chain([item(1, 0)]).collect();
        let mut doc = document(text.leak(), &paras, &[nested()], &[(0, vec![])]);
        // 16,000 bytes that count for each paragraph.
        doc.prms = vec![prm1(0)];
        doc.prcs = vec![prls(&[(0xCA4A, &[2, 0, 0])]).repeat(3200)];
        let r = place_doc(&mut session(), &doc)?;
        Ok::<_, String>(r.0.rsplit('\n').next().unwrap_or_default().to_string())
    };
    let most = (1040..1050).rev().find(|before| last(*before).is_ok());
    assert_eq!(most, Some(1046), "one paragraph more is past the limit");
    assert_eq!(last(1046), Ok("1. ab".to_string()));
}

/// The properties of a line that goes on over many hidden marks count once toward the limit of 16 MB.
#[test]
fn doc_list_line_over_many_hidden_marks_counts_its_properties_once() {
    let marks = 700;
    // The first paragraph's text and mark, and a mark in a piece of its own for each other one.
    let mut pieces = vec![("\r", true); marks];
    pieces[0] = ("a\r", true);
    let mut doc = document("", &[], &[nested()], &[(0, vec![])]);
    doc.pieces = pieces;
    doc.prms = vec![prm1(0); marks];
    doc.prcs = vec![[item(1, 0), prls(&[(0x2416, &[0])]).repeat(5000)].concat()];
    // All but the last mark are hidden.
    doc.chpx = vec![(1, marks as u32, prls(&[(0x083C, &[1])]))];
    let (t, warnings) = place(&mut session(), &doc);
    assert_eq!(shown(&t), ["1.|a"]);
    assert_eq!(warnings, [""; 0]);
}

/// A hidden marker still counts, and the text of its paragraph starts at the start indent.
#[test]
fn doc_list_markers_that_are_hidden_are_counted_and_left_out() {
    let hidden = Lvl { chpx: prls(&[(0x083C, &[1])]), ..Lvl::new(DECIMAL, "\0.", 720) };
    let levels = vec![hidden, Lvl::new(DECIMAL, "\0.\u{1}", 1440)];
    let paras = [item(1, 0), item(1, 1), item(1, 0), item(1, 1)];
    let (t, warnings) = place(&mut session(), &document("a\rb\rc\rd\r", &paras, &[levels], &[(0, vec![])]));
    assert_eq!(shown(&t), ["|a", "|1.1\tb", "|c", "|2.1\td"]);
    assert_eq!(indents(&t), [(36.0, 0.0), (72.0, -18.0), (36.0, 0.0), (72.0, -18.0)]);
    assert_eq!(warnings, [""; 0]);
}

/// A right-aligned marker (`jc` 2) ends where the first line starts, so the line starts its width earlier.
#[test]
fn doc_right_aligned_list_markers_end_where_the_first_line_starts() {
    let right = |text: &'static str| vec![Lvl { flags: 2, ..Lvl::new(DECIMAL, text, 720) }];
    let lists = [vec![Lvl::new(DECIMAL, "\0.", 720)], right("\0."), right("\0)")];
    let overrides = [(0, vec![]), (1, vec![]), (2, vec![])];
    let (t, _) = place(&mut session(), &document("a\rb\rc\r", &[item(1, 0), item(2, 0), item(3, 0)], &lists, &overrides));
    assert_eq!(shown(&t), ["1.|a", "1.|b", "|1)\tc"]);
    let starts: Vec<(f64, bool)> = indents(&t).into_iter().map(|(start, first)| (start, first < -18.0)).collect();
    assert_eq!(starts, [(36.0, false), (36.0, true), (36.0, true)]);
}

/// The start indent of a right-to-left paragraph is at its right. A marker placed as text has a space after
/// it there, and its line doesn't hang.
#[test]
fn doc_list_markers_of_right_to_left_paragraphs() {
    let level = |text: &'static str| {
        let papx = prls(&[(0x845E, &720i16.to_le_bytes()), (0x8411, &(-360i16).to_le_bytes())]);
        vec![Lvl { papx, ..Lvl::new(DECIMAL, text, 720) }]
    };
    let rtl = |ilfo: i16| [item(ilfo, 0), prls(&[(0x2441, &[1])])].concat();
    let doc = document("a\rb\r", &[rtl(1), rtl(2)], &[level("\0."), level("\0)")], &[(0, vec![]), (1, vec![])]);
    let (t, _) = place(&mut session(), &doc);
    assert_eq!(shown(&t), ["1.|a", "|1) b"]);
    // A list paragraph measures its left indent from the right.
    assert_eq!(indents(&t), [(36.0, -18.0), (0.0, 0.0)]);
    let paras = t.paragraph_styles();
    assert_eq!(paras.iter().map(|p| p.right_indent).collect::<Vec<_>>(), [0.0, 36.0]);
    let to_left = Some(vectorcraft_doc::ParaDirection::RightToLeft);
    assert_eq!(paras.iter().map(|p| p.direction).collect::<Vec<_>>(), [to_left, to_left]);
}

/// A list draws its number in the font of the line's first character. When that is a symbol font and the
/// marker's font is another one, the number is text. A bullet stays a list bullet.
#[test]
fn doc_list_numbers_before_text_in_a_symbol_font_are_text() {
    let symbol = || prls(&[(0x4A4F, &[1, 0])]);
    let rows = [
        ("text in Symbol", DECIMAL, "\0.", 1, "|1.\ta"),
        ("text and mark in Symbol", DECIMAL, "\0.", 2, "1.|a"),
        ("bullet", BULLET, "\u{2022}", 1, "\u{2022}|a"),
    ];
    for (what, format, text, symbols, expected) in rows {
        let doc = document("a\r", &[item(1, 0)], &[vec![Lvl::new(format, text, 720)]], &[(0, vec![])]);
        let doc = Word97 { chpx: vec![(0, symbols, symbol())], ..doc };
        assert_eq!(shown(&place(&mut session(), &doc).0), [expected], "{what}");
    }
}

#[test]
fn doc_list_markers_come_once_in_a_line_and_not_after_a_line_break() {
    let paras = [item(1, 0), item(1, 0), item(1, 0), item(1, 0)];
    let mut doc = document("a\u{B}b\rc\rd\re\r", &paras, &[nested()], &[(0, vec![])]);
    // The mark after "c" is hidden, so "d" goes on in its line.
    doc.chpx = vec![(5, 6, prls(&[(0x083C, &[1])]))];
    let (t, _) = place(&mut session(), &doc);
    assert_eq!(shown(&t), ["1.|a", "|b", "2.|cd", "3.|e"]);
    assert_eq!(indents(&t), [(36.0, -18.0), (36.0, 0.0), (36.0, -18.0), (36.0, -18.0)]);
}

/// A symbol font's bullet is a list bullet, and a picture bullet is the character the level has for it.
#[test]
fn doc_symbol_and_picture_bullets_are_list_bullets() {
    let symbol = Lvl { chpx: prls(&[(0x4A4F, &[1, 0])]), ..Lvl::new(BULLET, "\u{F0B7}", 720) };
    let picture = Lvl { chpx: prls(&[(0x4888, &[1, 0]), (0x6887, &[0; 4])]), ..Lvl::new(BULLET, "\u{25AA}", 720) };
    for (level, marker, warned) in [(symbol, "\u{2022}|a", vec![]), (picture, "\u{25AA}|a", vec![PICTURE_BULLETS])] {
        let (t, warnings) = place(&mut session(), &document("a\r", &[item(1, 0)], &[vec![level]], &[(0, vec![])]));
        assert_eq!(shown(&t), [marker]);
        assert_eq!(warnings, warned, "{marker}");
    }
}

#[test]
fn doc_lists_that_cant_be_read_leave_the_text_without_markers() {
    let whole = || document("a\r", &[item(1, 0)], &[nested()], &[(0, vec![])]);
    let mut cut_levels = whole();
    // The overrides follow the levels, and the text of the last level, a bullet, isn't read from them.
    cut_levels.list_levels.truncate(cut_levels.list_levels.len() - 2);
    let mut cut_overrides = whole();
    cut_overrides.list_overrides.truncate(10);
    let missing = document("a\r", &[item(2, 0)], &[nested()], &[(0, vec![])]);
    let other_list = document("a\r", &[item(1, 0)], &[nested()], &[(7, vec![])]);
    let past_levels = document("a\r", &[item(1, 3)], &[vec![Lvl::new(DECIMAL, "\0.", 720)]], &[(0, vec![])]);
    // The PlfLst's size is too small for its LSTF.
    let mut short_lists = whole();
    let past = short_lists.lists.split_off(12);
    short_lists.list_levels.splice(0..0, past);
    let docs = [
        ("levels", cut_levels),
        ("lists", short_lists),
        ("overrides", cut_overrides),
        ("no override", missing),
        ("no list", other_list),
        ("no level", past_levels),
        // A list has nine levels, 0 to 8.
        ("level 9", document("a\r", &[item(1, 9)], &[nested()], &[(0, vec![])])),
        ("level 11", document("a\r", &[item(1, 11)], &[nested()], &[(0, vec![])])),
    ];
    for (what, doc) in docs {
        let (t, warnings) = place(&mut session(), &doc);
        assert_eq!(shown(&t), ["|a"], "{what}");
        assert_eq!(warnings, [UNREAD], "{what}");
    }
    // A document whose text is in no list doesn't need its lists.
    let mut unused = whole();
    unused.papx.clear();
    unused.list_overrides.truncate(10);
    assert_eq!(place(&mut session(), &unused).1, [""; 0]);
}

/// `sprmCMajority` takes the text's own size away, so that it has the size of its style, a font level more.
#[test]
fn doc_text_that_goes_back_to_a_style_with_a_font_level_change_has_the_warning() {
    let size = prls(&[(0x4A43, &[30, 0])]);
    let doc = Word97 {
        pieces: vec![("a\r", true)],
        prms: vec![prm1(0)],
        prcs: vec![prls(&[(0xCA47, &[&[size.len() as u8][..], &size].concat())])],
        chpx: vec![(0, 2, size)],
        styles: vec![Some((1, 0x0FFF, vec![], prls(&[(0x4A43, &[24, 0]), (0x2A44, &[1])])))],
        fonts: vec!["Arial"],
        ..Word97::default()
    };
    let (t, warnings) = place(&mut session(), &doc);
    assert_eq!(t.runs.iter().map(|r| r.style.size).collect::<Vec<_>>(), [12.0]);
    assert_eq!(warnings, [FONT_LEVELS]);
}

/// A list level's change of its marker's size by font levels has the warning both for a marker that the list
/// draws and for one that is text, and not for the level of a paragraph without text.
#[test]
fn doc_markers_with_font_level_changes_have_a_warning() {
    let up = prls(&[(0x2A44, &[1])]);
    // Only the first paragraph is in the list. A file without any text can't be placed.
    for (marker, chpx, text, warned) in [
        ("\0.", up.clone(), "a\rb\r", 1),
        ("\0)", up.clone(), "a\rb\r", 1),
        ("\0.", vec![], "a\rb\r", 0),
        ("\0)", vec![], "a\rb\r", 0),
        ("\0.", up.clone(), "\rb\r", 0),
        ("\0)", up, "\rb\r", 0),
    ] {
        let level = Lvl { chpx, ..Lvl::new(DECIMAL, marker, 720) };
        let (_, warnings) = place(&mut session(), &document(text, &[item(1, 0), vec![]], &[vec![level]], &[(0, vec![])]));
        assert_eq!(warnings.iter().filter(|w| *w == FONT_LEVELS).count(), warned, "{marker:?} before {text:?}: {warnings:?}");
    }
}

/// `sprmCHpsInc`, `sprmCSizePos` and `sprmCHpsPosAdj` can change the size by font levels, which has a
/// warning; a size given after them replaces what they did.
#[test]
fn doc_font_level_changes_that_are_left_out_have_a_warning() {
    let rows: [(&str, Vec<u8>, f64, bool); _] = [
        ("a level up", prls(&[(0x2A44, &[1])]), 12.0, true),
        ("no level", prls(&[(0x2A44, &[0])]), 12.0, false),
        ("a level up, then a size", prls(&[(0x2A44, &[1]), (0x4A43, &[30, 0])]), 15.0, false),
        ("a level up in SizePos", prls(&[(0xEA3F, &[0, 2, 0x80])]), 12.0, true),
        ("a size and an adjusted position", prls(&[(0xEA3F, &[40, 1, 6])]), 20.0, true),
        ("a size and a position", prls(&[(0xEA3F, &[40, 0, 6])]), 20.0, false),
        ("an adjusted position that stays 0", prls(&[(0xEA3F, &[0, 1, 0])]), 12.0, false),
        ("a position from 0", prls(&[(0x2A46, &[6])]), 12.0, true),
        ("a position from another one", prls(&[(0x4845, &[4, 0]), (0x2A46, &[6])]), 12.0, false),
    ];
    for (what, properties, size, warned) in rows {
        // The properties of the piece, then those of the characters.
        let of_piece = Word97 { prms: vec![prm1(0)], prcs: vec![properties.clone()], ..Word97::default() };
        let of_characters = Word97 { chpx: vec![(0, 2, properties)], ..Word97::default() };
        for doc in [of_piece, of_characters] {
            let doc = Word97 {
                pieces: vec![("a\r", true)],
                styles: vec![Some((1, 0x0FFF, vec![], prls(&[(0x4A43, &[24, 0])])))],
                fonts: vec!["Arial"],
                ..doc
            };
            let (t, warnings) = place(&mut session(), &doc);
            assert_eq!(t.runs.iter().map(|r| r.style.size).collect::<Vec<_>>(), [size], "{what}");
            assert_eq!(warnings, if warned { vec![FONT_LEVELS] } else { vec![] }, "{what}");
        }
    }
}
