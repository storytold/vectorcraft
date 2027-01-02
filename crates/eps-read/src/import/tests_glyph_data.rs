//! Glyphs of a TrueType font that a Type 42 font or a Type 2 CIDFont carries count against the
//! operation budget by the font data that is read for them, not only by the outline they draw. The
//! fonts are written from scratch from the OpenType specification's `glyf`, `loca`, `hmtx` and
//! `cmap` chapters (<https://learn.microsoft.com/en-us/typography/opentype/spec/>).

use super::obj::Op;
use super::tests_cid::cid2_font_of;
use super::tests_composite::{FONT, glyph};
use super::tests_strings::{after, cost};
use super::tests_type42::font_of;
use super::text::{Draw, OTHER_OUTLINES, SCATTERED_STROKES, TOO_MANY_TABLES};
use super::type1::Embedded;
use super::type42::{Font, Instructed, MAX_TABLES, advance, glyph_ops};
use craft_geom::Shape;
use std::rc::Rc;
use vectorcraft_text::test_fonts::{ENDLESS_PROGRAM, INSTRUCTIONS_OFF_PROGRAM, instructed_font, instructed_font_with_prep};

/// Values as big-endian 16-bit words.
fn words(values: &[i16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// A font file of `tables`.
fn font_file(tables: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut file = vec![0, 1, 0, 0];
    file.extend(u16::try_from(tables.len()).unwrap().to_be_bytes());
    file.extend([0; 6]);
    let mut at = 12 + 16 * tables.len();
    for (tag, data) in tables {
        file.extend(*tag);
        file.extend([0; 4]);
        file.extend(u32::try_from(at).unwrap().to_be_bytes());
        file.extend(u32::try_from(data.len()).unwrap().to_be_bytes());
        at += data.len();
    }
    file.extend(tables.iter().flat_map(|(_, data)| data));
    file
}

/// A TrueType font, 1000 units an em, of `glyphs` (`glyf` entries), each 600 units wide.
fn truetype(glyphs: &[Vec<u8>]) -> Vec<u8> {
    truetype_with_tables(glyphs, [])
}

/// A TrueType font with extra tables listed after its glyph and metric tables.
fn truetype_with_tables(glyphs: &[Vec<u8>], extra: impl IntoIterator<Item = (&'static [u8; 4], Vec<u8>)>) -> Vec<u8> {
    let count = u16::try_from(glyphs.len()).unwrap();
    let mut head = vec![0; 54];
    head[..4].copy_from_slice(&[0, 1, 0, 0]);
    head[12..16].copy_from_slice(&[0x5f, 0x0f, 0x3c, 0xf5]);
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    // `loca` holds 32-bit offsets.
    head[51] = 1;
    let mut hhea = vec![0; 36];
    hhea[..4].copy_from_slice(&[0, 1, 0, 0]);
    // One advance width, which the glyphs after the first take too.
    hhea[35] = 1;
    let mut hmtx = words(&[600, 0]);
    hmtx.resize(4 + 2 * (glyphs.len() - 1), 0);
    let mut maxp = vec![0, 0, 0x50, 0];
    maxp.extend(count.to_be_bytes());
    let mut loca = vec![0; 4];
    let mut end = 0u32;
    for glyph in glyphs {
        end += u32::try_from(glyph.len()).unwrap();
        loca.extend(end.to_be_bytes());
    }
    let mut tables = vec![(b"glyf", glyphs.concat()), (b"head", head), (b"hhea", hhea), (b"hmtx", hmtx), (b"loca", loca), (b"maxp", maxp)];
    tables.extend(extra);
    font_file(&tables)
}

/// A square of 4 points in one contour.
fn square() -> Vec<u8> {
    let mut glyph = words(&[1, 0, 0, 500, 500, 3, 0]);
    // Each point is on the curve, its coordinates 16-bit steps from the point before it.
    glyph.extend([1; 4]);
    glyph.extend(words(&[0, 0, 500, 0, 0, 500, 0, -500]));
    glyph
}

/// A composite glyph of `parts`, each a glyph placed where it is.
fn composite(parts: &[u16]) -> Vec<u8> {
    let mut glyph = words(&[-1, 0, 0, 500, 500]);
    for (i, part) in parts.iter().enumerate() {
        // The arguments are byte offsets, and another component follows all but the last.
        let flags: u16 = if i + 1 < parts.len() { 0x22 } else { 0x02 };
        glyph.extend(flags.to_be_bytes());
        glyph.extend(part.to_be_bytes());
        glyph.extend([0; 2]);
    }
    glyph
}

/// `count` components without an outline, then those of `last`: glyph 2 of [`with_glyph_3`] draws
/// nothing.
fn empties(count: usize, last: &[u16]) -> Vec<u8> {
    let mut parts = vec![2; count];
    parts.extend(last);
    composite(&parts)
}

/// A font of an empty glyph 0, the [`square`] as glyph 1, an empty glyph 2 and `third` as glyph 3.
fn with_glyph_3(third: Vec<u8>) -> Vec<u8> {
    truetype(&[vec![], square(), vec![], third])
}

/// The `sfnts` strings of font `data`.
fn strings(data: &[u8]) -> String {
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    data.chunks(40000).map(|chunk| format!("<{}{}>\n", hex(chunk), if chunk.len() % 2 == 1 { "00" } else { "" })).collect()
}

/// What a glyph counts for: one operation for each component listed, also those without an outline,
/// and one for each 4 points and contours, once for the glyph and once for each composite around
/// it.
#[test]
fn a_glyph_counts_its_components_and_points() {
    let ops = |third: Vec<u8>| glyph_ops(&with_glyph_3(third), 3, u64::MAX);
    // 4 points and a contour.
    assert_eq!(ops(square()), 2);
    // A component, and the square's 5 twice.
    assert_eq!(ops(composite(&[1])), 1 + 3);
    assert_eq!(ops(empties(3, &[1])), 4 + 3);
    assert_eq!(ops(empties(1000, &[])), 1000);
    // A component that isn't in the font ends the glyph; its list was read.
    assert_eq!(ops(empties(1000, &[99, 1, 1])), 1003);
    // A glyph inside itself ends at the font reader's depth limit, 33 lists.
    assert_eq!(ops(composite(&[3])), 33);
    // Glyph 0 is empty here.
    assert_eq!(glyph_ops(&with_glyph_3(square()), 0, u64::MAX), 0);
    assert_eq!(glyph_ops(b"not a font", 1, u64::MAX), 0);
}

/// The count ends as soon as it passes the operations left, not at the end of a list or the glyph.
#[test]
fn counting_a_glyph_ends_at_the_operations_left() {
    let font = truetype(&[vec![], composite(&[3; 100]), vec![], empties(1000, &[])]);
    assert_eq!(glyph_ops(&font, 1, u64::MAX), 100 + 100 * 1000);
    assert_eq!(glyph_ops(&font, 1, 5), 6);
    assert_eq!(glyph_ops(&font, 1, 150), 151);
}

/// The glyphs of an ordinary font count for less than their outlines do already
/// ([`super::interp::Interp::spend_outline`]), composites (é) included.
#[test]
fn ordinary_glyphs_count_for_less_than_their_outlines() {
    for c in ['H', 'a', 'g', '@', 'é'] {
        let gid = glyph(c).0;
        let elements = super::type42::glyph(FONT, gid).unwrap().0.elements().len() as u64;
        let ops = glyph_ops(FONT, gid, u64::MAX);
        assert!(ops > 0 && ops < elements + 16, "{c}: {ops} operations, {elements} elements");
    }
}

/// A glyph with 20,000 components of which one draws anything takes operations for all of them each
/// time it is read: shown and added to a path in a Type 42 font, shown and measured in a composite
/// font over it and in a Type 2 CIDFont. So does one whose last component isn't in the font, which
/// draws nothing.
#[test]
fn components_that_draw_nothing_count_against_the_budget_each_time() {
    const PARTS: usize = 20_000;
    for last in [1, 99] {
        let sfnts = |parts: usize| strings(&with_glyph_3(empties(parts - 1, &[last])));
        let plain = |parts| font_of(&sfnts(parts), &[3]) + "/Plain42 findfont 50 scalefont setfont 10 20 moveto ";
        let over = |parts| {
            font_of(&sfnts(parts), &[3])
                + "16 dict begin /FontName /Comp def /FontType 0 def /FontMatrix [1 0 0 1 0 0] def /FMapType 2 def\n\
                   /Encoding [0] def /FDepVector [/Plain42 findfont] def FontName currentdict end definefont pop\n\
                   /Comp findfont 50 scalefont setfont 10 20 moveto "
        };
        let cid = |parts| cid2_font_of(&sfnts(parts), "<00000003>") + "/T2 /Identity-H [/TestCID2] composefont 50 scalefont setfont 10 20 moveto ";
        type Set<'a> = &'a dyn Fn(usize) -> String;
        let cases: [(&str, Set<'_>, &str, &str, Op); 6] = [
            ("Type 42", &plain, "01", "", Op::Show),
            ("Type 42", &plain, "01", "true", Op::CharPath),
            ("composite", &over, "0001", "", Op::Show),
            ("composite", &over, "0001", "", Op::StringWidth),
            ("CIDFont", &cid, "0001", "", Op::Show),
            ("CIDFont", &cid, "0001", "", Op::StringWidth),
        ];
        for (font, set, code, operand, op) in cases {
            // The font is read once before, so that only showing the glyph is counted.
            let shown =
                |parts: usize, times: usize| cost(&format!("{}<{code}> stringwidth pop pop <{}> {operand}", set(parts), code.repeat(times)), op);
            let once = shown(PARTS, 1) - shown(1, 1);
            assert!(once >= PARTS as u64 - 1, "{font} {op:?}, last component {last}: {once} more operations");
            let ten = shown(PARTS, 10) - shown(1, 10);
            assert!(ten >= 10 * (PARTS as u64 - 1), "{font} {op:?}, last component {last}: {ten} more operations");
        }
    }
}

/// Characters set as type in a font kept from the file read their glyphs for that font: the glyph
/// of a character shown again in the string is read once.
#[test]
fn glyphs_kept_for_the_files_font_count_once_a_string() {
    const PARTS: usize = 20_000;
    // `/A` gives code 1 a character.
    let sfnts = strings(&with_glyph_3(empties(PARTS - 1, &[1])));
    let set = font_of(&sfnts, &[3]).replace("/g1", "/A") + "/Plain42 findfont 50 scalefont setfont 10 20 moveto";
    let shown = |times: usize| cost(&format!("{set} <{}>", "01".repeat(times)), Op::Show);
    let (one, ten) = (shown(1), shown(10));
    assert!(one >= PARTS as u64, "{one} operations");
    assert!(ten - one < PARTS as u64, "{one} operations for one character, {ten} for ten");
}

/// Looking a character up goes through the character map's list of subtables: one operation for
/// each 16.
#[test]
fn looking_a_character_up_counts_the_character_maps_subtables() {
    const SUBTABLES: u16 = 32_000;
    let mut cmap = vec![0, 0];
    cmap.extend(SUBTABLES.to_be_bytes());
    cmap.resize(4 + 8 * usize::from(SUBTABLES), 0);
    let font = Font::new(font_file(&[(b"cmap", cmap)]));
    for _ in 0..2 {
        assert_eq!(font.gid_of('A'), None);
        assert_eq!(font.take_char_map_work(), u64::from(SUBTABLES) / 16);
    }
}

/// The outlines kept for the file's font count against the memory limit once for a character: type
/// that shows it again holds no more, and type of spaces alone holds none.
#[test]
fn outlines_kept_for_the_files_font_count_against_the_memory_limit() {
    // The bytes of the outlines kept and all bytes counted, for a glyph of `parts` named `name`.
    let kept_as = |name: &str, parts: &[u16], shows: usize| {
        let set = font_of(&strings(&with_glyph_3(composite(parts))), &[3]).replace("/g1", name);
        let program = format!("{set}/Plain42 findfont 50 scalefont setfont 10 20 moveto {}", "<01> show ".repeat(shows));
        let mut it = after(program.as_bytes());
        let bytes = (it.out.file_glyphs.outline_bytes(), it.allocated());
        it.release();
        bytes
    };
    for shows in [1, 3] {
        // Fonts of the same size, whose glyph draws the square twice and once.
        let kept = |parts| kept_as("/A", parts, shows);
        let (two, one) = (kept(&[1, 1]), kept(&[1, 2]));
        assert!(two.0 > one.0, "{two:?} {one:?}");
        assert_eq!(two.1 - one.1, two.0 - one.0, "shown {shows} times");
        let spaces = |parts| kept_as("/space", parts, shows);
        let (two, one) = (spaces(&[1, 1]), spaces(&[1, 2]));
        assert_eq!((two.0, one.0, two.1), (0, 0, one.1), "spaces shown {shows} times");
    }
}

/// Count unsupported outline warnings for a Type 42 font showing the same glyph twice.
fn outline_warnings(font: &[u8], gid: u32, name: &str) -> usize {
    let font = font_of(&strings(font), &[gid]).replace("/g1", name);
    let body = format!("{font} /Plain42 findfont 50 scalefont setfont 10 20 moveto <0101> show");
    super::tests::read(&body).warnings.iter().filter(|w| *w == OTHER_OUTLINES).count()
}

/// A font without `glyf` warns once for shown glyphs and keeps their widths from `hmtx`.
#[test]
fn a_font_without_truetype_outlines_warns() {
    let font = with_glyph_3(square());
    // The first table listed is `glyf`.
    let mut other = font.clone();
    assert_eq!(&other[12..16], b"glyf");
    other[12..16].copy_from_slice(b"glyg");
    for name in ["/A", "/g1"] {
        assert_eq!(outline_warnings(&font, 3, name), 0);
        assert_eq!(outline_warnings(&other, 3, name), 1);
    }
    assert_eq!(outline_warnings(&other, 3, "/uni0001"), 0);
    assert_eq!([outline_warnings(&font, 0, "/A"), outline_warnings(&other, 0, "/A")], [0, 1]);
    let over = font_of(&strings(&other), &[3])
        + "16 dict begin /FontName /Comp def /FontType 0 def /FontMatrix [1 0 0 1 0 0] def /FMapType 2 def\n\
           /Encoding [0] def /FDepVector [/Plain42 findfont] def FontName currentdict end definefont pop\n\
           /Comp findfont 50 scalefont setfont 10 20 moveto <0001> ";
    let measured = super::tests::read(&format!("{over}stringwidth pop pop"));
    assert!(!measured.warnings.iter().any(|w| w == OTHER_OUTLINES), "{:?}", measured.warnings);
    let shown = super::tests::read(&format!("{over}show"));
    assert_eq!(shown.warnings.iter().filter(|w| *w == OTHER_OUTLINES).count(), 1);
    assert_eq!(super::type42::glyph(&other, 3).map(|(outline, width)| (outline.elements().len(), width)), Some((0, 0.6)));
    assert_eq!(advance(&other, 3), 0.6);
    assert_eq!(advance(&other, 4), 0.0);
}

/// Glyphs without an outline warn when the type they are in is painted, or the path they are in is
/// painted, clips or is given to the program with its bounds or elements. Painting and clipping on the
/// null device, painting in a color that paints nothing and dropping the path don't warn.
#[test]
fn a_glyph_without_an_outline_warns_only_where_it_is_painted() {
    let mut font = with_glyph_3(square());
    // The first table listed is `glyf`.
    font[12..16].copy_from_slice(b"glyg");
    let set = font_of(&strings(&font), &[3]) + "/Plain42 findfont 50 scalefont setfont";
    let none = "[/Separation /None /DeviceGray {}] setcolorspace 1 setcolor";
    for (device, used, warnings) in [
        ("", "show", 1),
        ("nulldevice", "show", 0),
        (none, "show", 0),
        ("", "true charpath fill", 1),
        ("", "true charpath clip newpath 0 0 90 90 rectfill", 1),
        ("", "true charpath false upath pop newpath", 1),
        ("", "true charpath pathbbox pop pop pop pop newpath", 1),
        ("nulldevice", "true charpath pathbbox pop pop pop pop newpath", 1),
        ("", "true charpath newpath", 0),
        ("nulldevice", "true charpath fill", 0),
        ("nulldevice", "true charpath clip newpath", 0),
        (none, "true charpath fill", 0),
    ] {
        let shown = super::tests::read(&format!("{set} {device} 10 20 moveto <01> {used}"));
        assert_eq!(shown.warnings.iter().filter(|w| *w == OTHER_OUTLINES).count(), warnings, "{device} {used}: {:?}", shown.warnings);
    }
}

/// Programs that draw glyph 2 of `data` at 50 points from a Type 42 font, added to a path, and from a composite font over
/// it and a Type 2 CIDFont, shown.
fn instructed_programs(data: &[u8]) -> [(&'static str, String); 3] {
    let plain = font_of(&strings(data), &[2]);
    let cid = cid2_font_of(&strings(data), "<00000002>");
    [
        ("Type 42", format!("{plain}/Plain42 findfont 50 scalefont setfont 10 20 moveto <01> true charpath fill")),
        (
            "composite",
            format!(
                "{plain}16 dict begin /FontName /Comp def /FontType 0 def /FontMatrix [1 0 0 1 0 0] def /FMapType 2 def\n\
                 /Encoding [0] def /FDepVector [/Plain42 findfont] def FontName currentdict end definefont pop\n\
                 /Comp findfont 50 scalefont setfont 10 20 moveto <0001> show"
            ),
        ),
        ("CIDFont", format!("{cid}/T2 /Identity-H [/TestCID2] composefont 50 scalefont setfont 10 20 moveto <0001> show")),
    ]
}

/// The width of the one path that `program` draws, and how often it warns of misplaced strokes.
fn drawn_width(program: &str) -> (f64, usize) {
    let read = super::tests::read(program);
    let nodes = super::tests::all(&read.document);
    let paths: Vec<_> = nodes.iter().filter(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. })).collect();
    let [path] = paths.as_slice() else { panic!("one path: {nodes:?}") };
    let width = (super::tests::bounds(path).width() * 1000.0).round() / 1000.0;
    (width, read.warnings.iter().filter(|w| *w == SCATTERED_STROKES).count())
}

/// Glyph 2 of the font is two squares of a tenth of an em whose program moves the second one right by three tenths.
/// When the font's own programs don't end, its stored points are drawn, with the squares in one place.
#[test]
fn glyphs_of_a_carried_font_are_drawn_with_the_instructions_that_place_their_strokes() {
    for (kind, program) in instructed_programs(&instructed_font().unwrap()) {
        assert_eq!(drawn_width(&program), (20.0, 0), "{kind}");
    }
    for (kind, program) in instructed_programs(&instructed_font_with_prep(&ENDLESS_PROGRAM).unwrap()) {
        assert_eq!(drawn_width(&program), (5.0, 1), "{kind}");
    }
}

/// Type that shows in the font kept from the file has its strokes in place there too.
#[test]
fn the_font_kept_from_the_file_has_the_strokes_in_place() {
    let set = font_of(&strings(&instructed_font().unwrap()), &[2]).replace("/g1", "/A").replace("/Plain42", "/PlacedStrokes");
    let read = super::tests::read(&format!("{set}/PlacedStrokes findfont 50 scalefont setfont 10 20 moveto <01> show"));
    let nodes = super::tests::all(&read.document);
    let text = nodes.iter().find_map(|n| if let vectorcraft_doc::NodeKind::Text(t) = &n.kind { Some(t) } else { None }).unwrap();
    assert_eq!(text.plain_text(), "A");
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), text);
    assert_eq!(layout.glyphs.len(), 1);
    let ink = layout.glyphs[0].outline.bounding_box();
    assert!((ink.width() / ink.height() - 4.0).abs() < 1e-6, "{ink:?}");
}

/// Misplaced strokes warn where the document has them, and not when the type is only measured.
#[test]
fn misplaced_strokes_warn_only_where_they_are_used() {
    let font = instructed_font_with_prep(&ENDLESS_PROGRAM).unwrap();
    let set = font_of(&strings(&font), &[2]) + "/Plain42 findfont 50 scalefont setfont";
    for (used, warnings) in [
        ("<0101> show", 1),
        ("<01> stringwidth pop pop", 0),
        ("<01> true charpath newpath", 0),
        ("<01> true charpath pathbbox pop pop pop pop newpath", 1),
        ("<01> true charpath clip newpath", 0),
        ("<01> true charpath clip newpath 0 0 90 90 rectfill", 1),
    ] {
        let read = super::tests::read(&format!("{set} 10 20 moveto {used}"));
        assert_eq!(read.warnings.iter().filter(|w| *w == SCATTERED_STROKES).count(), warnings, "{used}: {:?}", read.warnings);
    }
}

/// Measuring a glyph runs no instructions, and a glyph without an outline has no strokes that could be misplaced.
#[test]
fn measured_and_empty_glyphs_need_no_instructions() {
    let mut it = after(b"");
    let font = Embedded::TrueType(Rc::new(Font::new(instructed_font().unwrap())));
    let left = it.program_budget.points;
    assert_eq!(it.carried_glyph(&font, 2, Draw::No).unwrap().map(|(_, width)| width), Some(0.5));
    assert_eq!(it.program_budget.points, left);
    it.release();

    // Glyph 0 is empty.
    let [(_, plain), _, (_, cid)] = instructed_programs(&instructed_font_with_prep(&ENDLESS_PROGRAM).unwrap());
    for program in [plain.replace("<01> true charpath fill", "<00> show"), cid.replace("<0001> show", "<0000> show")] {
        let read = super::tests::read(&program);
        assert!(!read.warnings.iter().any(|w| w == SCATTERED_STROKES), "{:?}", read.warnings);
    }
}

/// A file pays once for the own programs of its fonts, also when two of them share these, and once for each glyph, also
/// when its font is read again. Past the budget the stored points are drawn.
#[test]
fn the_instructions_of_a_files_fonts_have_one_budget() {
    const START: usize = 544;
    // The program of glyph 2 reaches its 8 points and counts for 16 more.
    const GLYPH: usize = 24;
    let data = instructed_font().unwrap();
    let mut it = after(b"");
    // A byte after the last table makes another font with the same programs.
    let fonts = [Font::new(data.clone()), Font::new([data.as_slice(), &[0]].concat())];
    it.program_budget.points = START + 2 * GLYPH;
    // The width of the outline and the advance in thousandths of an em, and the program points left.
    let mut draw = |font: &Font, gid: u32| {
        let drawn = match it.instructed_glyph(font, gid).unwrap() {
            Instructed::Drawn(outline, advance) => Some([outline.bounding_box().width(), advance].map(|ems| (ems * 1000.0).round())),
            Instructed::Scattered => None,
            Instructed::NotNeeded => panic!("the font needs its instructions"),
        };
        (drawn, it.program_budget.points)
    };
    let moved = Some([400.0, 500.0]);
    assert_eq!(draw(&fonts[0], 2), (moved, GLYPH));
    assert_eq!(draw(&fonts[0], 2), (moved, GLYPH), "a glyph drawn before");
    assert_eq!(draw(&fonts[0], 5), (None, GLYPH), "a glyph with too many parts");
    assert_eq!(draw(&fonts[1], 2), (moved, 0), "another font with the same programs");
    assert_eq!(draw(&fonts[1], 3), (None, 0), "a glyph past the budget");
    assert_eq!(draw(&fonts[1], 2), (moved, 0), "a glyph paid for before the budget ended");
    assert_eq!(draw(&Font::new(data.clone()), 2), (moved, 0), "a font that is read again");

    let mut poor = after(b"");
    poor.program_budget.points = START - 1;
    assert_eq!(poor.instructed_glyph(&Font::new(data), 2), Ok(Instructed::Scattered), "a font whose own programs are past the budget");
    let ordinary = Font::new(with_glyph_3(square()));
    assert_eq!(poor.instructed_glyph(&ordinary, 3), Ok(Instructed::NotNeeded));
    it.release();
    poor.release();

    let mut off = after(b"");
    let font = Font::new(instructed_font_with_prep(&INSTRUCTIONS_OFF_PROGRAM).unwrap());
    assert_eq!(off.instructed_glyph(&font, 2), Ok(Instructed::NotNeeded), "a font that turns its instructions off");
    off.release();
}

/// A font of an empty glyph 0, the [`square`] as glyphs 1 and 3 and an empty glyph 2, whose `VARC` table
/// covers glyph `covered`.
fn with_varc(covered: i16) -> Vec<u8> {
    // The version and offsets are followed by format 1 coverage for one glyph.
    let mut varc = words(&[1, 0, 0, 24, 0, 0, 0, 0, 0, 0, 0, 30, 1, 1, covered]);
    // One empty variable composite in an INDEX with byte offsets.
    varc.extend([0, 0, 0, 1, 1, 1, 1]);
    truetype_with_tables(&[vec![], square(), vec![], square()], [(b"VARC", varc)])
}

/// A character without a drawable outline shows in the fallback font. The others of its string stay in the
/// font kept from the file, and each character stays where the file puts it.
#[test]
fn a_glyph_without_an_outline_leaves_the_rest_of_its_string_in_the_files_font() {
    let font = font_of(&strings(&with_varc(3)), &[1, 3]).replace("/g1", "/A").replace("/g2", "/B");
    let db = vectorcraft_text::FontDb::global();
    // Whether each character shows in the file's font, and where it starts along the line.
    let shown_in = |name: &str, show: &str| {
        let font = font.replace("/Plain42", name);
        let r = super::tests::read(&format!("{font} {name} findfont 50 scalefont setfont 10 20 moveto {show}"));
        assert_eq!(r.warnings.iter().filter(|w| *w == OTHER_OUTLINES).count(), 1, "{show}: {:?}", r.warnings);
        let nodes = super::tests::all(&r.document);
        let texts: Vec<_> = nodes.iter().filter_map(|n| if let vectorcraft_doc::NodeKind::Text(t) = &n.kind { Some(t) } else { None }).collect();
        assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["ABA"], "{show}");
        let glyphs = vectorcraft_text::layout(db, texts[0]).glyphs;
        glyphs.iter().map(|g| (db.is_file_font(g.font_id), g.origin.x.round())).collect::<Vec<_>>()
    };
    let shown = |show: &str| shown_in("/Plain42", show);
    assert_eq!(shown("<010201> show"), [(true, 0.0), (false, 30.0), (true, 60.0)]);
    // Beside a font of another style the fallback face can differ from the measured one, so all are in that.
    assert_eq!(shown_in("/Plain42-Light", "<010201> show"), [(false, 0.0), (false, 30.0), (false, 60.0)]);
    // A second font of that name draws the character: its string is outlines, so that the first one's
    // character keeps its font.
    let other = font_of(&strings(&with_varc(1)), &[3, 1]).replace("/g1", "/B").replace("/g2", "/A");
    let second = format!("<010201> show {other} /Plain42 findfont 50 scalefont setfont 10 90 moveto <01> show");
    assert_eq!(shown(&second), [(true, 0.0), (false, 30.0), (true, 60.0)]);
    // `kshow` moves the point 5 more after each character.
    assert_eq!(shown("{pop pop 5 0 rmoveto} <010201> kshow"), [(true, 0.0), (false, 35.0), (true, 70.0)]);
}

/// A character with two different glyphs or a cluster that needs both fonts keeps its drawable outlines.
#[test]
fn a_character_or_cluster_with_drawable_and_undrawable_glyphs_is_drawn_as_outlines() {
    for name in ["/uni0042", "/uni0301"] {
        let font = font_of(&strings(&with_varc(3)), &[1, 3]).replace("/g1", "/B").replace("/g2", name);
        let r = super::tests::read(&format!("{font} /Plain42 findfont 50 scalefont setfont 10 20 moveto <0102> show"));
        let nodes = super::tests::all(&r.document);
        let paths = nodes.iter().filter(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. })).count();
        assert_eq!(paths, 1, "{name}: {:?}", r.warnings);
        assert!(!nodes.iter().any(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Text(_))), "{name}");
    }
}

#[test]
fn a_string_with_only_drawable_spaces_leaves_the_files_font_free_to_keep_later_glyphs() {
    let font = font_of(&strings(&with_varc(3)), &[2, 3, 1]).replace("/g1", "/space").replace("/g2", "/B").replace("/g3", "/uni0042");
    let r = super::tests::read(&format!("{font} /Plain42 findfont 50 scalefont setfont 10 20 moveto <0102> show 10 90 moveto <03> show"));
    let db = vectorcraft_text::FontDb::global();
    assert!(super::tests::all(&r.document).iter().any(|n| match &n.kind {
        vectorcraft_doc::NodeKind::Text(t) if t.plain_text() == "B" => {
            vectorcraft_text::layout(db, t).glyphs.iter().any(|g| db.is_file_font(g.font_id))
        }
        _ => false,
    }));
}

/// Characters that show in the fallback font beside those of a font kept from the file are placed where the file
/// puts them, also a pair that the fallback font kerns.
#[test]
fn fallback_characters_beside_the_files_font_keep_their_places() {
    let font = font_of(&strings(&with_varc(3)), &[1, 3, 3]).replace("/g1", "/B").replace("/g2", "/A").replace("/g3", "/V");
    let db = vectorcraft_text::FontDb::global();
    let r = super::tests::read(&format!("{font} /Plain42 findfont 50 scalefont setfont 10 20 moveto <01020302> show"));
    let nodes = super::tests::all(&r.document);
    let texts: Vec<_> = nodes.iter().filter_map(|n| if let vectorcraft_doc::NodeKind::Text(t) = &n.kind { Some(t) } else { None }).collect();
    assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["BAVA"]);
    let starts: Vec<f64> = vectorcraft_text::layout(db, texts[0]).glyphs.iter().map(|g| g.origin.x.round()).collect();
    assert_eq!(starts, [0.0, 30.0, 60.0, 90.0]);
}

/// A `VARC` table prevents drawing only the glyph its coverage lists.
#[test]
fn varc_warns_only_for_covered_glyphs() {
    for (covered, warnings) in [(1, 0), (3, 1)] {
        let font = with_varc(covered);
        for name in ["/A", "/g1"] {
            assert_eq!(outline_warnings(&font, 3, name), warnings);
        }
        let (outline, width) = super::type42::glyph(&font, 3).unwrap();
        assert_eq!(outline.elements().is_empty(), covered == 3);
        assert_eq!(width, 0.6);
    }
}

/// A font that lists more than [`MAX_TABLES`] tables isn't read, with a warning: each glyph would
/// look its tables up in that list.
#[test]
fn a_font_that_lists_too_many_tables_is_not_read() {
    use kurbo::Shape;
    // Tables of no data after those the font needs.
    let font = |tables: u16| {
        let mut data = with_glyph_3(square());
        let listed = u16::from_be_bytes([data[4], data[5]]);
        // The offsets, at byte 8 of each entry of 16, move past the entries added.
        let added = 16 * u32::from(tables - listed);
        for entry in 0..usize::from(listed) {
            let at = 12 + 16 * entry + 8;
            let offset = u32::from_be_bytes(data[at..at + 4].try_into().unwrap());
            data[at..at + 4].copy_from_slice(&(offset + added).to_be_bytes());
        }
        data[4..6].copy_from_slice(&tables.to_be_bytes());
        let (list, rest) = data.split_at(12 + 16 * usize::from(listed));
        [list, &b"zzzz\0\0\0\0\0\0\0\0\0\0\0\0".repeat(usize::from(tables - listed)), rest].concat()
    };
    let warned = |tables: u16| {
        let body = format!("{} /Plain42 findfont 50 scalefont setfont 10 20 moveto <01> show", font_of(&strings(&font(tables)), &[3]));
        super::tests::read(&body).warnings.iter().filter(|w| *w == TOO_MANY_TABLES).count()
    };
    let (outline, _) = super::type42::glyph(&font(MAX_TABLES), 3).unwrap();
    assert_eq!(outline.bounding_box(), craft_geom::Rect::new(0.0, 0.0, 0.5, 0.5));
    assert_eq!(warned(MAX_TABLES), 0);
    assert_eq!(warned(MAX_TABLES + 1), 1);
}
