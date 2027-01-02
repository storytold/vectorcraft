//! CID-keyed fonts (PLRM 3rd ed., §5.11): CMaps built with the CIDInit procedure set's
//! operators, `composefont`, `FMapType` 9 fonts mapping codes to CIDs, Type 0 CIDFonts (Type 1
//! charstrings in the binary data `StartData` reads: Adobe Technical Note #5014) and Type 2
//! CIDFonts (TrueType glyphs through `CIDMap`). The CIDFonts are written from scratch: Type 0
//! glyphs are hand-made charstrings (Adobe Type 1 Font Format, chapter 6), Type 2 glyphs come
//! from the bundled Source Sans 3.

use vectorcraft_doc::NodeKind;

use super::obj::Op;
use super::tests::{all, bounds, check};
use super::tests_composite::{FONT, glyph, sfnts};
use crate::import::import;

/// A Type 1 charstring number (Adobe Type 1 Font Format, §6.2).
fn num(v: i32) -> Vec<u8> {
    match v {
        -107..=107 => vec![(v + 139) as u8],
        108..=1131 => vec![((v - 108) / 256 + 247) as u8, ((v - 108) % 256) as u8],
        -1131..=-108 => vec![((-v - 108) / 256 + 251) as u8, ((-v - 108) % 256) as u8],
        _ => [vec![255], v.to_be_bytes().to_vec()].concat(),
    }
}

/// A charstring from numbers and commands (`hsbw` 13, `rmoveto` 21, `rlineto` 5, `closepath`
/// 9, `callsubr` 10, `return` 11, `endchar` 14).
fn cs(parts: &[(&[i32], u8)]) -> Vec<u8> {
    parts.iter().flat_map(|(args, op)| args.iter().flat_map(|a| num(*a)).chain([*op])).collect()
}

/// `plain` encrypted with the charstring key and 4 leading bytes (Adobe Type 1 Font Format, §7).
fn encrypt(plain: &[u8]) -> Vec<u8> {
    let mut r: u16 = 4330;
    [0u8; 4]
        .iter()
        .chain(plain)
        .map(|&p| {
            let c = p ^ (r >> 8) as u8;
            r = (u16::from(c).wrapping_add(r)).wrapping_mul(52845).wrapping_add(22719);
            c
        })
        .collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A Type 0 CIDFont `/TestCID` with three CIDs: 0 an empty glyph 500 wide; 1 a square (100 to
/// 500 across, 500 high) 600 wide, its charstring plain (FDArray dictionary 0, `lenIV` -1); 2 a
/// triangle (500 across, 400 high) 500 wide drawn by a subroutine, encrypted (dictionary 1,
/// `lenIV` 4). The binary data section, written in hexadecimal when `hex_data`.
fn cid_font(hex_data: bool) -> Vec<u8> {
    let [empty, square, triangle] = cid_glyphs();
    // The offset table: FDArray index (1 byte) and offset (2 bytes) of CIDs 0 to 2 and the end.
    let table = 4 * 3;
    let offsets = [table, table + empty.len(), table + empty.len() + square.len(), table + empty.len() + square.len() + triangle.len()];
    let mut data = vec![];
    for (fd, at) in [0u8, 0, 1, 0].iter().zip(offsets) {
        data.push(*fd);
        data.extend_from_slice(&(at as u16).to_be_bytes());
    }
    data.extend(empty);
    data.extend(square);
    data.extend(triangle);
    let mut out = cid_font_head().into_bytes();
    if hex_data {
        out.extend(format!("(Hex) {} StartData\n{}>\n", data.len(), hex(&data)).into_bytes());
    } else {
        out.extend(format!("(Binary) {} StartData ", data.len()).into_bytes());
        out.extend(data);
        out.push(b'\n');
    }
    out
}

/// The charstrings of [`cid_font`]'s CIDs 0 to 2, as its data holds them.
fn cid_glyphs() -> [Vec<u8>; 3] {
    let empty = cs(&[(&[0, 500], 13), (&[], 14)]);
    let square = cs(&[(&[0, 600], 13), (&[100, 0], 21), (&[400, 0], 5), (&[0, 500], 5), (&[-400, 0], 5), (&[], 9), (&[], 14)]);
    let triangle = encrypt(&cs(&[(&[0, 500], 13), (&[0], 10), (&[], 14)]));
    [empty, square, triangle]
}

/// [`cid_font`] up to its glyph data: the CIDFont dictionary, its FDArray and its offset table's
/// layout.
fn cid_font_head() -> String {
    let subr = encrypt(&cs(&[(&[0, 0], 21), (&[500, 0], 5), (&[-250, 400], 5), (&[], 9), (&[], 11)]));
    format!(
        "/CIDInit /ProcSet findresource begin\n20 dict begin\n/CIDFontName /TestCID def /CIDFontType 0 def\n\
         /CIDSystemInfo 3 dict dup begin /Registry (Test) def /Ordering (Shapes) def /Supplement 0 def end def\n\
         /FontBBox [0 0 1000 1000] def\n/FDArray [\n\
         4 dict begin /FontMatrix [0.001 0 0 0.001 0 0] def /Private 2 dict dup begin /lenIV -1 def end def currentdict end\n\
         4 dict begin /FontMatrix [0.001 0 0 0.001 0 0] def /Private 2 dict dup begin /lenIV 4 def /Subrs [<{}>] def end def currentdict end\n\
         ] def\n/CIDMapOffset 0 def /FDBytes 1 def /GDBytes 2 def /CIDCount 3 def\n",
        hex(&subr)
    )
}

/// [`cid_font`] with its glyphs in a `GlyphDirectory` (each entry the FDArray index byte and the
/// charstring: PLRM 3rd ed., §5.11.3) instead of a binary data section, as an array
/// indexed by CID or as a dictionary keyed by CID, defined with `defineresource`. Its own matrix
/// is the identity, as its FDArray matrices give glyph space.
fn cid_font_in_a_directory(dict: bool) -> String {
    let entries: Vec<String> = cid_glyphs().iter().zip([0u8, 0, 1]).map(|(g, fd)| format!("<{:02x}{}>", fd, hex(g))).collect();
    let directory = if dict {
        format!("<< {} >>", entries.iter().enumerate().map(|(cid, e)| format!("{cid} {e}")).collect::<Vec<_>>().join(" "))
    } else {
        format!("[ {} ]", entries.join(" "))
    };
    format!(
        "{}/FontMatrix [1 0 0 1 0 0] def /GlyphDirectory {directory} def\nCIDFontName currentdict end /CIDFont defineresource pop end\n",
        cid_font_head()
    )
}

/// CMap `/Test-H`: one-byte codes 00–7F and two-byte codes 8000–FFFF; A and B are CIDs 1 and 2,
/// <8001> CID 2, and codes 00–1F without a character take CID 1 as their notdef.
const CMAP: &str = "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
    /CMapName /Test-H def /CMapType 1 def /WMode 0 def\n\
    2 begincodespacerange <00> <7f> <8000> <ffff> endcodespacerange\n\
    1 begincidrange <41> <42> 1 endcidrange\n1 begincidchar <8001> 2 endcidchar\n\
    1 beginnotdefrange <00> <1f> 1 endnotdefrange\n\
    endcmap CMapName currentdict /CMap defineresource pop end end\n\
    /TestFont /Test-H [/TestCID] composefont pop\n";

/// `body` after the CIDFont and the CMap, as an EPS file.
pub(super) fn program(hex_data: bool, body: &str) -> Vec<u8> {
    let head = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n".to_vec();
    [head, cid_font(hex_data), CMAP.as_bytes().to_vec(), format!("{body}\nshowpage\n%%EOF\n").into_bytes()].concat()
}

fn paths(r: &crate::Imported) -> Vec<craft_geom::Rect> {
    all(&r.document).iter().filter(|n| matches!(n.kind, NodeKind::Path { .. })).map(|n| bounds(n)).collect()
}

#[test]
fn type0_cidfonts_draw_their_charstrings_through_the_cmap() {
    for hex_data in [false, true] {
        let r = import(&program(hex_data, "/TestFont 50 selectfont 10 20 moveto (AB) show")).unwrap();
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        assert!(!all(&r.document).iter().any(|n| matches!(n.kind, NodeKind::Text(_))));
        let p = paths(&r);
        assert_eq!(p.len(), 2, "{p:?}");
        // The square, 100 to 500 units across at 50 pt an em; the triangle 600 units on.
        let (sq, tri) = (p[0], p[1]);
        assert!((sq.x0 - 15.0).abs() < 0.01 && (sq.width() - 20.0).abs() < 0.01 && (sq.height() - 25.0).abs() < 0.01, "{sq:?}");
        assert!((sq.y1 - 80.0).abs() < 0.01, "{sq:?}");
        assert!((tri.x0 - 40.0).abs() < 0.01 && (tri.width() - 25.0).abs() < 0.01 && (tri.height() - 20.0).abs() < 0.01, "{tri:?}");
    }
}

/// `font` and the CMap, then `body`, as an EPS file.
fn program_with(font: &str, body: &str) -> Vec<u8> {
    format!("%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n{font}{CMAP}{body}\nshowpage\n%%EOF\n").into_bytes()
}

/// Widths in a CIDFont's `Metrics` dictionary replace its glyphs' own (PLRM 3rd ed., §5.9.2): a
/// number is the width, a 2-element entry `[sbx wx]` gives its second element and a 4-element
/// entry `[sbx sby wx wy]` its third. An entry of another length keeps the glyph's width.
#[test]
fn cidfont_metrics_replace_the_glyph_widths() {
    let with = |metrics: &str| {
        String::from_utf8(cid_font(true)).unwrap().replace("/CIDCount 3 def", &format!("/CIDCount 3 def /Metrics << {metrics} >> def"))
    };
    let width = |font: &str, s: &str, w: f64| check(&format!("{font}{CMAP} /TestFont 50 selectfont {s} stringwidth pop {w} sub abs 0.01 lt"));
    let font = with("0 250 1 [0 700] 2 [0 0 800 0]");
    // At 50 points an em: 700 units for A (CID 1), 800 for B (CID 2), 250 for CID 0.
    width(&font, "(A)", 35.0);
    width(&font, "(B)", 40.0);
    width(&font, "<9041>", 12.5);
    // A 3-element entry keeps the square's 600 units.
    width(&with("1 [0 700 0]"), "(A)", 30.0);
    // The triangle is drawn where the square's new width ends, 700 units on, not 600.
    let r = import(&program_with(&font, "/TestFont 50 selectfont 10 20 moveto (AB) show")).unwrap();
    let p = paths(&r);
    assert_eq!(p.len(), 2, "{p:?} {:?}", r.warnings);
    assert!((p[1].x0 - 45.0).abs() < 0.01 && (p[1].width() - 25.0).abs() < 0.01, "{p:?}");
}

/// A Type 0 CIDFont whose glyphs are in a `GlyphDirectory`, an array or a dictionary, draws the
/// same glyphs as the same font with its glyphs in a binary data section.
#[test]
fn glyph_directories_draw_the_glyphs_a_data_section_does() {
    let show = "/TestFont 50 selectfont 10 20 moveto (AB) show";
    let want = paths(&import(&program(false, show)).unwrap());
    assert_eq!(want.len(), 2, "{want:?}");
    for dict in [false, true] {
        let r = import(&program_with(&cid_font_in_a_directory(dict), show)).unwrap();
        assert!(r.warnings.is_empty(), "{dict}: {:?}", r.warnings);
        let p = paths(&r);
        assert_eq!(p.len(), 2, "{dict}: {p:?}");
        assert!(p.iter().zip(&want).all(|(a, b)| super::tests::near(*a, *b)), "{dict}: {p:?} {want:?}");
    }
}

/// A binary data section longer than a font's data may be (64 MiB) is refused before it is read.
#[test]
fn start_data_over_the_glyph_data_limit_is_refused() {
    let font = String::from_utf8(cid_font(true)).unwrap();
    let font = format!("{}(Binary) 70000000 StartData abc\n", &font[..font.find("(Hex)").unwrap()]);
    let r = import(&program_with(&font, "/TestFont 50 selectfont 10 20 moveto (AB) show"));
    let said = match &r {
        Ok(r) => r.warnings.join("\n"),
        Err(e) => e.clone(),
    };
    assert!(said.contains("a font's data is too large"), "{said}");
}

/// Codes take as many bytes as their codespace range says; codes without a character take their
/// notdef mapping's CID, else CID 0 (PLRM 3rd ed., §5.11.5).
#[test]
fn codes_map_by_their_codespace_with_notdef_fallbacks() {
    let fonts = String::from_utf8(cid_font(true)).unwrap() + CMAP;
    let width = |s: &str, w: f64| check(&format!("{fonts} /TestFont 50 selectfont {s} stringwidth pop {w} sub abs 0.01 lt"));
    width("(AB)", 55.0);
    // A two-byte code mapped by a character mapping.
    width("<8001>", 25.0);
    // A two-byte code (one character) without a mapping: CID 0.
    width("<9041>", 25.0);
    // A one-byte code with a notdef mapping: CID 1.
    width("<01>", 30.0);
}

/// `cshow` over a CMap runs its procedure once for each code, whatever its length, with the
/// code's last byte and its width (PLRM 3rd ed., `cshow`).
#[test]
fn cshow_runs_once_for_each_cmap_code() {
    let fonts = String::from_utf8(cid_font(true)).unwrap() + CMAP;
    let check = |cond: &str| check(&format!("{fonts} /TestFont 50 selectfont {cond}"));
    check("[ {pop pop} <418001> cshow ] dup length 2 eq exch aload pop 1 eq exch 65 eq and and");
    check("0 {pop exch pop add} <418001> cshow 55 sub abs 0.01 lt");
    check(
        "{pop pop pop currentfont /CIDFontName get /seen exch def rootfont /FontName get /root exch def} <41> cshow seen /TestCID eq root /TestFont eq and",
    );
    // With the CIDFont current, the byte the procedure was given shows the glyph of its code's
    // CID: <8001>'s last byte draws CID 2, not code 01's CID 1. Another string is an error.
    let shown = "{pop pop ( ) dup 0 4 -1 roll put show} <418001> cshow";
    check(&format!("gsave nulldevice 10 20 moveto {shown} currentpoint grestore pop 65 sub abs 0.01 lt"));
    check("gsave nulldevice 10 20 moveto {{pop pop pop (B) show} <41> cshow} stopped grestore");
    let r = import(&program(true, &format!("/TestFont 50 selectfont 10 20 moveto {shown}"))).unwrap();
    let want = import(&program(true, "/TestFont 50 selectfont 10 20 moveto <418001> show")).unwrap();
    let (p, q) = (paths(&r), paths(&want));
    assert_eq!(p.len(), 2, "{p:?}");
    for (a, b) in p.iter().zip(&q) {
        assert!((a.x0 - b.x0).abs() < 0.01 && (a.width() - b.width()).abs() < 0.01 && (a.height() - b.height()).abs() < 0.01, "{p:?} {q:?}");
    }
}

/// `kshow` over a CMap runs its procedure between each two codes with their values, whatever
/// their length, and the next character follows where it moves the point (PLRM 3rd ed., `kshow`).
#[test]
fn kshow_runs_between_each_two_cmap_codes() {
    let fonts = String::from_utf8(cid_font(true)).unwrap() + CMAP;
    let check = |cond: &str| check(&format!("{fonts} /TestFont 50 selectfont {cond}"));
    check("gsave nulldevice 10 20 moveto [ {} <418001> kshow ] grestore aload length 2 eq exch 16#8001 eq and exch 65 eq and");
    check("gsave nulldevice 10 20 moveto {pop pop 100 0 rmoveto} <418001> kshow currentpoint grestore pop 165 sub abs 0.01 lt");
}

/// `usecmap` brings in another CMap's ranges and mappings; the CMap's own come after them.
#[test]
fn usecmap_takes_the_parents_mappings() {
    let r = import(&program(
        true,
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /Test-H usecmap /CMapName /Child def\n\
         1 begincidchar <43> 2 endcidchar endcmap CMapName currentdict /CMap defineresource pop end end\n\
         /Child2 /Child [/TestCID] composefont 50 scalefont setfont 10 20 moveto (AC) show",
    ))
    .unwrap();
    let p = paths(&r);
    assert_eq!(p.len(), 2, "{p:?}");
    assert!((p[1].x0 - 40.0).abs() < 0.01 && (p[1].height() - 20.0).abs() < 0.01, "{p:?}");
}

/// A Type 2 CIDFont with Source Sans 3's glyphs: CIDs 1 and 2 are H and I.
fn cid2_font(cid_map: &str) -> String {
    cid2_font_of(&sfnts(), cid_map)
}

/// [`cid2_font`] around the TrueType font of `sfnts` strings.
pub(super) fn cid2_font_of(sfnts: &str, cid_map: &str) -> String {
    format!(
        "20 dict begin /CIDFontName /TestCID2 def /CIDFontType 2 def /FontType 11 def /FontMatrix [1 0 0 1 0 0] def\n\
         /CIDSystemInfo 3 dict dup begin /Registry (Test) def /Ordering (Latin) def /Supplement 0 def end def\n\
         /FontBBox [0 0 1 1] def /CIDCount 3 def /GDBytes 2 def /CIDMap {cid_map} def\n\
         /sfnts [\n{sfnts}] def CIDFontName currentdict end /CIDFont defineresource pop\n"
    )
}

#[test]
fn type2_cidfonts_draw_their_truetype_glyphs_through_cidmap() {
    let (h, wh) = glyph('H');
    let (i, wi) = glyph('I');
    for cid_map in [format!("<0000{h:04x}{i:04x}>"), format!("[<0000{h:04x}> <{i:04x}>]")] {
        let body = format!("{}/T2 /Identity-H [/TestCID2] composefont 50 scalefont setfont 10 20 moveto <00010002> show", cid2_font(&cid_map));
        let r = super::tests::read(&body);
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        let p = paths(&r);
        assert_eq!(p.len(), 2, "{cid_map}: {p:?}");
        let (bh, bi) = (p[0], p[1]);
        assert!(bh.x0 > 10.0 && bh.x0 < 18.0 && bh.height() > 25.0 && bh.height() < 40.0, "{bh:?}");
        assert!(bi.x0 > 10.0 + 50.0 * wh - 1.0 && bi.x1 < 10.0 + 50.0 * (wh + wi), "{bi:?}");
    }
}

/// A CID whose `CIDMap` entry is past the font's last glyph has no glyph: CID 0's is shown, or, when
/// CID 0 has none either, nothing, an em wide, with a warning.
#[test]
fn cids_mapped_past_the_last_glyph_take_cid_0() {
    let (h, _) = glyph('H');
    let count = skrifa::raw::TableProvider::maxp(&skrifa::FontRef::new(FONT).unwrap()).unwrap().num_glyphs();
    for past in [count, 0xffff] {
        let shown = |cid_map: &str, codes: &str| {
            let font = cid2_font(cid_map);
            let r = super::tests::read(&format!("{font}/T2 /Identity-H [/TestCID2] composefont 50 scalefont setfont 10 20 moveto <{codes}> show"));
            (paths(&r), super::tests::program_warnings(&r.warnings).into_iter().cloned().collect::<Vec<_>>())
        };
        let map = format!("<{h:04x}{past:04x}{h:04x}>");
        let (missing, warnings) = shown(&map, "00010002");
        assert_eq!(missing.len(), 2, "{past}: {missing:?}");
        assert_eq!(missing, shown(&map, "00000002").0, "{past}");
        assert_eq!(warnings, [""; 0], "{past}");
        let (none, warnings) = shown(&format!("<{past:04x}{past:04x}{h:04x}>"), "00010002");
        assert_eq!(warnings, [super::text::NO_NOTDEF], "{past}");
        assert_eq!(none.len(), 1, "{past}: {none:?}");
        assert!(none[0].x0 > 60.0 && none[0].x0 < 70.0, "{past}: {none:?}");
    }
}

/// A CID whose `CIDMap` entry is glyph 0 shows that glyph, the font's box for missing characters.
#[test]
fn cids_without_a_glyph_show_glyph_0() {
    let font = cid2_font(&format!("<00000000{:04x}>", glyph('H').0));
    let shown = |used: &str| {
        let r = super::tests::read(&format!("{font}/T2 /Identity-H [/TestCID2] composefont 50 scalefont setfont 10 20 moveto {used}"));
        assert_eq!(super::tests::program_warnings(&r.warnings), Vec::<&String>::new(), "{used}");
        paths(&r)
    };
    let boxed = shown("<0001> show");
    assert_eq!(boxed.len(), 1, "{boxed:?}");
    assert!(boxed[0].x0 > 10.0 && boxed[0].width() > 5.0 && boxed[0].height() > 25.0, "{boxed:?}");
    assert_eq!(boxed, shown("<0000> show"));
    assert_eq!(boxed, shown("<0001> false charpath fill"));
    assert_eq!(shown("<00010002> show").len(), 2);
}

/// A glyph counts the elements of a `CIDMap` array it goes through, one operation for each 16, up to
/// the string its CID is in: those after that string add nothing.
#[test]
fn a_glyph_counts_the_cidmap_elements_before_its_own() {
    let cost = |cid_map: &str| {
        let set = "/T2 /Identity-H [/TestCID2] composefont 50 scalefont setfont <0001>";
        super::tests_strings::cost(&format!("{}{set}", cid2_font(cid_map)), Op::StringWidth)
    };
    let map = format!("<0000{:04x}>", glyph('H').0);
    let alone = cost(&map);
    assert_eq!(cost(&format!("[ {map} 65536 {{ 0 }} repeat ]")), alone);
    assert_eq!(cost(&format!("[ 65536 {{ 0 }} repeat {map} ]")), alone + 65536 / 16);
}

/// A `cshow` procedure over a Type 2 CIDFont without a `FontMatrix` sees the CIDFont current at
/// the scale its glyphs are drawn at: an em of the composite font's size, as with the identity.
#[test]
fn cshow_over_a_type2_cidfont_without_a_matrix_sees_it_at_its_drawn_scale() {
    let (h, i) = (glyph('H').0, glyph('I').0);
    let with = cid2_font(&format!("<0000{h:04x}{i:04x}>"));
    let without = with.replace("/FontMatrix [1 0 0 1 0 0] def", "");
    assert_ne!(with, without);
    for fonts in [with, without] {
        check(&format!(
            "{fonts}/T2 /Identity-H [/TestCID2] composefont 50 scalefont setfont \
             {{pop pop pop currentfont /FontMatrix get 0 get /m exch def}} <0001> cshow m 50 sub abs 0.01 lt"
        ));
    }
}

/// `Identity-V`: each glyph an em below the one before (writing mode 1).
#[test]
fn identity_v_sets_glyphs_downwards() {
    let (h, _) = glyph('H');
    let (i, _) = glyph('I');
    let body = format!(
        "{}/T2V /Identity-V [/TestCID2] composefont 40 scalefont setfont 50 90 moveto <00010002> show",
        cid2_font(&format!("<0000{h:04x}{i:04x}>"))
    );
    let p = paths(&super::tests::read(&body));
    assert_eq!(p.len(), 2, "{p:?}");
    // Document y runs down: the I is 40 pt (an em) below the H.
    assert!((p[1].y1 - p[0].y1 - 40.0).abs() < 0.5, "{p:?}");
    check(&format!(
        "{}/T2V /Identity-V [/TestCID2] composefont 40 scalefont setfont (\\000\\001\\000\\002) stringwidth -80 sub abs 0.01 lt exch abs 0.01 lt and",
        cid2_font("0")
    ));
}

/// A CIDFont the file doesn't carry draws nothing, an em a character, and says so.
#[test]
fn cidfonts_the_file_lacks_draw_nothing_with_a_warning() {
    let r = super::tests::read(
        "/X /Identity-H [/NotInFile] composefont 50 scalefont setfont 10 20 moveto <00410042> show 0 0 1 setrgbcolor currentpoint 5 5 rectfill",
    );
    let p = paths(&r);
    assert_eq!(p.len(), 1, "{p:?}");
    // The point moved two ems along.
    assert!((p[0].x0 - 110.0).abs() < 0.01, "{p:?}");
    assert!(r.warnings.iter().any(|w| w.contains("CID-keyed")), "{:?}", r.warnings);
}

/// The CIDInit operators are found through the procedure set, not systemdict.
#[test]
fn cidinit_operators_are_not_in_systemdict() {
    check("systemdict /begincmap known not /CIDInit /ProcSet findresource /begincmap known and systemdict /composefont known and");
}

/// A CFF INDEX (Adobe Technical Note #5176, §5) of `items`, with 2-byte offsets.
fn cff_index(items: &[Vec<u8>]) -> Vec<u8> {
    let mut out = (items.len() as u16).to_be_bytes().to_vec();
    if items.is_empty() {
        return out;
    }
    out.push(2);
    let mut at = 1u16;
    out.extend(at.to_be_bytes());
    for i in items {
        at += i.len() as u16;
        out.extend(at.to_be_bytes());
    }
    out.extend(items.iter().flatten());
    out
}

/// A CFF DICT operand as a 5-byte integer (TN #5176, Table 3), so offsets don't change its size.
fn cff_int(v: i32) -> Vec<u8> {
    [vec![29], v.to_be_bytes().to_vec()].concat()
}

/// A Type 2 charstring (Adobe Technical Note #5177) from numbers, each a 3-byte integer
/// (`28`), and operators (`rmoveto` 21, `rlineto` 5, `endchar` 14).
fn cs2(parts: &[(&[i16], u8)]) -> Vec<u8> {
    parts.iter().flat_map(|(args, op)| args.iter().flat_map(|a| [vec![28], a.to_be_bytes().to_vec()].concat()).chain([*op])).collect()
}

/// A CID-keyed CFF font `/CffCID` (TN #5176, §18): glyph 0 `.notdef`, glyph 1 CID 1 a square
/// (100 to 500 across, 500 high) 600 wide, glyph 2 CID 7 a triangle (500 across, 400 high) 500
/// wide (the first number of a charstring its width, `nominalWidthX` 0).
fn cid_cff() -> Vec<u8> {
    cid_cff_of("Test", "Shapes")
}

/// [`cid_cff`] in the character collection `registry` and `ordering` name.
fn cid_cff_of(registry: &str, ordering: &str) -> Vec<u8> {
    let glyphs = vec![
        cs2(&[(&[0], 14)]),
        cs2(&[(&[600, 100, 0], 21), (&[400, 0, 0, 500, -400, 0], 5), (&[], 14)]),
        cs2(&[(&[500, 0, 0], 21), (&[500, 0, -250, 400], 5), (&[], 14)]),
    ];
    let header = vec![1, 0, 4, 2];
    let names = cff_index(&[b"CffCID".to_vec()]);
    let strings = cff_index(&[registry.as_bytes().to_vec(), ordering.as_bytes().to_vec()]);
    let global = cff_index(&[]);
    // The top DICT: ROS (12 30), CIDCount (12 34), charset (15), CharStrings (17), FDArray
    // (12 36), FDSelect (12 37), each offset a 5-byte integer.
    let top = |charset: i32, strings_at: i32, fd_array: i32, fd_select: i32| -> Vec<u8> {
        [
            cff_int(391),
            cff_int(392),
            cff_int(0),
            vec![12, 30],
            cff_int(8),
            vec![12, 34],
            cff_int(charset),
            vec![15],
            cff_int(strings_at),
            vec![17],
            cff_int(fd_array),
            vec![12, 36],
            cff_int(fd_select),
            vec![12, 37],
        ]
        .concat()
    };
    let top_len = cff_index(&[top(0, 0, 0, 0)]).len();
    let charset_at = header.len() + names.len() + top_len + strings.len() + global.len();
    // Format 0: the CIDs of glyphs 1 and 2.
    let charset = vec![0, 0, 1, 0, 7];
    let fd_select_at = charset_at + charset.len();
    let fd_select = vec![0, 0, 0, 0];
    let strings_at = fd_select_at + fd_select.len();
    let char_strings = cff_index(&glyphs);
    let private_at = strings_at + char_strings.len();
    // defaultWidthX (20) and nominalWidthX (21) 0.
    let private = [cff_int(0), vec![20], cff_int(0), vec![21]].concat();
    let fd_array_at = private_at + private.len();
    let fd = [cff_int(private.len() as i32), cff_int(private_at as i32), vec![18]].concat();
    let fd_array = cff_index(&[fd]);
    let top = cff_index(&[top(charset_at as i32, strings_at as i32, fd_array_at as i32, fd_select_at as i32)]);
    [header, names, top, strings, global, charset, fd_select, char_strings, private, fd_array].concat()
}

/// A FontSet holding CID-keyed Compact Font Format data (PLRM 3rd ed., §5.8.1, `StartData`;
/// TN #5176) defines its CIDFont, whose glyphs are drawn by their CIDs.
#[test]
fn cff_fontsets_draw_their_cidfonts_glyphs() {
    let data = cid_cff();
    let head = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n".to_vec();
    let set =
        [format!("/FontSetInit /ProcSet findresource begin\n/CffCID {} StartData ", data.len()).into_bytes(), data, b"\nend\n".to_vec()].concat();
    let body = "/CffFont /Identity-H [/CffCID] composefont 50 scalefont setfont 10 20 moveto <00010007> show\n\
                (\\000\\001\\000\\007) stringwidth pop 55 sub abs 0.01 lt { 0 0 5 5 rectfill } if\nshowpage\n%%EOF\n";
    let r = import(&[head, set, body.as_bytes().to_vec()].concat()).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let p = paths(&r);
    assert_eq!(p.len(), 3, "{p:?}");
    let (sq, tri) = (p[0], p[1]);
    assert!((sq.x0 - 15.0).abs() < 0.01 && (sq.width() - 20.0).abs() < 0.01 && (sq.height() - 25.0).abs() < 0.01, "{sq:?}");
    assert!((tri.x0 - 40.0).abs() < 0.01 && (tri.width() - 25.0).abs() < 0.01 && (tri.height() - 20.0).abs() < 0.01, "{tri:?}");
}

/// A scaled copy of a CIDFont from a FontSet keeps its glyphs: one `scalefont` makes, and the
/// current font of a `cshow` procedure, over a CMap with CIDs and over a predefined one.
#[test]
fn scaled_copies_of_a_cff_cidfont_keep_its_glyphs() {
    let data = cid_cff();
    let set = [
        b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n".to_vec(),
        format!("/FontSetInit /ProcSet findresource begin\n/CffCID {} StartData ", data.len()).into_bytes(),
        data,
        b"\nend\n".to_vec(),
    ]
    .concat();
    let again = "pop pop pop /Y /Identity-H [currentfont] composefont 50 scalefont setfont 10 20 moveto <0001> show";
    for body in [
        "/X /Identity-H [/CffCID /CIDFont findresource 50 scalefont] composefont setfont 10 20 moveto <0001> show".to_string(),
        format!("/X /Identity-H [/CffCID] composefont setfont {{{again}}} <0007> cshow"),
        format!("/X /90ms-RKSJ-H [/CffCID] composefont setfont {{{again}}} <41> cshow"),
    ] {
        let r = import(&[set.clone(), format!("{body}\nshowpage\n%%EOF\n").into_bytes()].concat()).unwrap();
        let p = paths(&r);
        assert_eq!(p.len(), 1, "{body}: {p:?} {:?}", r.warnings);
        assert!((p[0].x0 - 15.0).abs() < 0.01 && (p[0].width() - 20.0).abs() < 0.01 && (p[0].height() - 25.0).abs() < 0.01, "{body}: {p:?}");
    }
}

/// Damaged FontSet data (each byte of the CFF data changed, in turn) is read as fonts or as
/// nothing, never a crash.
// test-lint: allow no-assertion damaged data may read as fonts or as nothing; it only must not panic
#[test]
fn damaged_cff_fontsets_never_panic() {
    let data = cid_cff();
    let head = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n".to_vec();
    let body = b"/CffFont /Identity-H [/CffCID] composefont 50 scalefont setfont 10 20 moveto <000100070002> show showpage\n%%EOF\n".to_vec();
    for at in 0..data.len() {
        for v in [0u8, 0x7f, 0xff, data[at].wrapping_add(1)] {
            let mut d = data.clone();
            d[at] = v;
            let set =
                [format!("/FontSetInit /ProcSet findresource begin\n/CffCID {} StartData ", d.len()).into_bytes(), d, b"\nend\n".to_vec()].concat();
            let _ = import(&[head.clone(), set, body.clone()].concat());
        }
    }
}

/// A CMap mapping two-byte codes to base fonts' codes and glyph names (`beginbfchar`,
/// `beginbfrange`, `usefont`: Adobe Technical Note #5099, "Building CMap Files for CID-Keyed
/// Fonts"): font 0 a Type 42 font that carries Source Sans 3, font 1 a font found by name.
const BF_CMAP: &str = "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
    /CMapName /TestBF-H def /CMapType 1 def /WMode 0 def\n\
    1 begincodespacerange <0000> <ffff> endcodespacerange\n\
    0 usefont 1 beginbfchar <0001> <01> endbfchar 1 beginbfrange <0002> <0003> [/g2 /g1] endbfrange\n\
    1 usefont 1 beginbfrange <0010> <0012> <41> endbfrange\n\
    endcmap CMapName currentdict /CMap defineresource pop end end\n";

#[test]
fn cmaps_map_codes_to_base_fonts_codes_and_glyph_names() {
    let (h, wh) = glyph('H');
    let (i, wi) = glyph('I');
    // `/Plain42`: codes 1 and 2 are glyphs g1 (H) and g2 (I); g2 is also named outside the encoding.
    let plain = format!(
        "10 dict begin /FontName /Plain42 def /FontType 42 def /FontMatrix [1 0 0 1 0 0] def /FontBBox [0 0 1 1] def /PaintType 0 def\n\
         /Encoding 256 array def 0 1 255 {{ Encoding exch /.notdef put }} for Encoding 1 /g1 put\n\
         /CharStrings 3 dict def CharStrings begin /.notdef 0 def /g1 {h} def /g2 {i} def end\n\
         /sfnts [\n{}] def FontName currentdict end definefont pop\n",
        sfnts()
    );
    let body = format!("{plain}{BF_CMAP}/BF /TestBF-H [/Plain42 /Helvetica] composefont 50 scalefont setfont 10 20 moveto <000100020003> show");
    let r = super::tests::read(&body);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let p = paths(&r);
    assert_eq!(p.len(), 3, "{p:?}");
    // H, I, H, each its own width along.
    assert!(p[0].x0 > 10.0 && p[0].x0 < 18.0, "{p:?}");
    assert!(p[1].x0 > 10.0 + 50.0 * wh - 1.0 && p[1].x1 < 10.0 + 50.0 * (wh + wi), "{p:?}");
    assert!(p[2].x0 > 10.0 + 50.0 * (wh + wi) && (p[2].width() - p[0].width()).abs() < 0.01, "{p:?}");
    // Codes to a font found by name set its characters as type.
    let body = format!("{plain}{BF_CMAP}/BF /TestBF-H [/Plain42 /Helvetica] composefont 20 scalefont setfont 10 20 moveto <001000110012> show");
    let r = super::tests::read(&body);
    let text: String = all(&r.document)
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Text(t) => Some(t.plain_text()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "ABC");
    // A `cshow` procedure that shows the byte it was given, in the base font current while it
    // runs, shows the character the code maps to, as `show` does.
    let body = format!(
        "{plain}{BF_CMAP}/BF /TestBF-H [/Plain42 /Helvetica] composefont 20 scalefont setfont 10 20 moveto \
         {{pop pop ( ) dup 0 4 -1 roll put show}} <001000110012> cshow"
    );
    let r = super::tests::read(&body);
    let text: String = all(&r.document)
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Text(t) => Some(t.plain_text()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "ABC");
    let body = format!(
        "{plain}{BF_CMAP}/BF /TestBF-H [/Plain42 /Helvetica] composefont 50 scalefont setfont 10 20 moveto \
         {{pop pop ( ) dup 0 4 -1 roll put show}} <000100020003> cshow"
    );
    let q = paths(&super::tests::read(&body));
    assert_eq!(q.len(), 3, "{q:?}");
    for (a, b) in p.iter().zip(&q) {
        assert!((a.x0 - b.x0).abs() < 0.01 && (a.width() - b.width()).abs() < 0.01, "{p:?} {q:?}");
    }
}

/// A CID-keyed font over a predefined Unicode CMap the file doesn't define, its CIDFont only
/// named: the codes say their characters, set as type in the font of the CIDFont's name,
/// whether found as `CIDFont-CMap` or composed.
#[test]
fn named_cidfonts_over_unicode_cmaps_set_their_characters_as_type() {
    let texts = |r: &crate::Imported| -> Vec<vectorcraft_doc::TextObject> {
        all(&r.document)
            .iter()
            .filter_map(|n| match &n.kind {
                NodeKind::Text(t) => Some((**t).clone()),
                _ => None,
            })
            .collect()
    };
    let r = super::tests::read("/Ryumin-Light-UniJIS-UCS2-H findfont 20 scalefont setfont 10 20 moveto <4e2d0041> show");
    assert!(super::tests::program_warnings(&r.warnings).is_empty(), "{:?}", r.warnings);
    let t = texts(&r);
    assert_eq!(t.len(), 1, "{:?}", all(&r.document));
    assert_eq!(t[0].plain_text(), "\u{4e2d}A");
    assert_eq!((t[0].runs[0].style.font_family.as_str(), t[0].runs[0].style.size), ("Ryumin", 20.0));
    let r = super::tests::read("/X /UniGB-UTF8-H [/NotInFile] composefont 20 scalefont setfont 10 20 moveto (\\344\\270\\255A) show");
    assert_eq!(texts(&r).iter().map(|t| t.plain_text()).collect::<String>(), "\u{4e2d}A");
    // The point moves past the type.
    check("/Ryumin-Light-UniJIS-UCS2-H findfont 20 scalefont setfont <00410042> stringwidth pop dup 5 gt exch 40 lt and");
}

/// The text objects of an import.
fn texts(r: &crate::Imported) -> Vec<vectorcraft_doc::TextObject> {
    all(&r.document)
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Text(t) => Some((**t).clone()),
            _ => None,
        })
        .collect()
}

/// A CID-keyed font over one of the other predefined CMaps (Shift-JIS, EUC, GBK, Big Five, UHC,
/// JIS row and cell: <https://github.com/adobe-type-tools/cmap-resources>), the file defining
/// neither, its CIDFont only named: the codes are read by that CMap and its character
/// collection's CIDs to Unicode, and set as type in the font of the CIDFont's name, whether
/// found as `CIDFont-CMap` or composed. Codes the CMap doesn't map and control codes are left out.
#[test]
fn named_cidfonts_over_predefined_cmaps_set_their_characters_as_type() {
    let cases: &[(&str, &str, &str)] = &[
        // 日 is 0x93FA and 本 0x967B in Shift-JIS.
        ("83pv-RKSJ-H", "93fa967b41", "日本A"),
        ("90ms-RKSJ-H", "93fa", "日"),
        ("EUC-H", "c6fc", "日"),
        ("GBK-EUC-H", "d6d0", "中"),
        ("B5pc-H", "a4a4", "中"),
        ("ETen-B5-H", "a4a4", "中"),
        ("KSCms-UHC-H", "c7d1", "한"),
        // A CMap read with the nearest carried one: GB 2312 row and cell in EUC form, 中 0x5650.
        ("GB-H", "5650", "中"),
        // 0x8540 maps to no CID, 0xFD is in no code space range, 0x0D is a control code.
        ("90ms-RKSJ-H", "854093fa41fd0d42", "日AB"),
    ];
    for (cmap, hex, want) in cases {
        let r = super::tests::read(&format!("/Ryumin-Light-{cmap} findfont 20 scalefont setfont 10 20 moveto <{hex}> show"));
        assert!(super::tests::program_warnings(&r.warnings).is_empty(), "{cmap}: {:?}", r.warnings);
        let t = texts(&r);
        assert_eq!(t.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), [*want], "{cmap}");
        let style = &t[0].runs[0].style;
        assert_eq!((style.font_family.as_str(), style.font_style.as_str(), style.size), ("Ryumin", "Light", 20.0), "{cmap}");
        assert!(!t[0].vertical, "{cmap}");
    }
    let r = super::tests::read("/X /GBK-EUC-H [/NotInFile] composefont 20 scalefont setfont 10 20 moveto <d6d041> show");
    assert_eq!(texts(&r).iter().map(|t| t.plain_text()).collect::<String>(), "中A");
    // JIS row and cell: 日 is 0x467C.
    let r = super::tests::read("/X /H [/Ryumin-Light] composefont 20 scalefont setfont 10 20 moveto <467c> show");
    assert_eq!(texts(&r).iter().map(|t| t.plain_text()).collect::<String>(), "日");
    // The point moves past the type, along the line.
    check("/Ryumin-Light-90ms-RKSJ-H findfont 20 scalefont setfont <93fa967b> stringwidth abs 0.01 lt exch dup 5 gt exch 60 lt and and");
}

/// Type directly over a predefined CMap that is read with the nearest carried one warns, once for a
/// font shown twice, that it may show other characters, as type over a CMap that extends it does.
/// The EUC form of the same codes, a vertical CMap read with its own horizontal one, a Unicode CMap
/// and control codes give the same characters, without a warning.
#[test]
fn type_directly_over_a_cmap_read_with_the_nearest_one_warns_once() {
    let (near, none): (&[&str], &[&str]) = (&[super::text::NEAR_CMAP], &[]);
    for (cmap, hex, want, warnings) in [
        ("78-RKSJ-H", "93fa", "日", near),
        ("RKSJ-V", "93fa", "日", near),
        ("B5-H", "a4a4", "中", near),
        // Only control codes.
        ("78-RKSJ-H", "0d", "", none),
        ("GB-H", "5650", "中", none),
        ("90ms-RKSJ-H", "93fa", "日", none),
        ("90ms-RKSJ-V", "93fa", "日", none),
        ("UniJIS2004-UTF16-H", "65e5", "日", none),
    ] {
        // The square is there so that a file whose type is only control codes draws something.
        let shown = format!("10 20 moveto <{hex}> show ").repeat(2);
        let r = super::tests::read(&format!("/X /{cmap} [/Ryumin-Light] composefont 20 scalefont setfont {shown}0 0 5 5 rectfill"));
        assert_eq!(plain_texts(&r).concat(), want.repeat(2), "{cmap}: {:?}", r.warnings);
        assert_eq!(super::tests::program_warnings(&r.warnings).as_slice(), warnings, "{cmap}: {:?}", r.warnings);
    }
}

/// Type in a CID-keyed font over a predefined CMap, its CIDFont only named, shown with `ashow`,
/// `widthshow` (matching a code by its value) and `xshow`, is spaced as the operator says: the
/// point moves that far, and the characters' tracking makes up the difference, as for type in a
/// font found by name. Over a vertical CMap the extra space runs down the column.
#[test]
fn named_cidfonts_over_predefined_cmaps_take_the_show_operators_spacing() {
    // Measured without painting.
    let measured = |body: &str| check(&format!("gsave nulldevice {body} grestore"));
    let set = "/Ryumin-Light-90ms-RKSJ-H findfont 20 scalefont setfont";
    // `ashow` adds 5 to each of the two codes.
    measured(&format!(
        "{set} 10 20 moveto <93fa967b> show currentpoint pop 10 20 moveto 5 0 <93fa967b> ashow currentpoint pop sub -10 sub abs 0.01 lt"
    ));
    let r = super::tests::read(&format!("{set} 10 20 moveto 5 0 <93fa967b> ashow"));
    let t = texts(&r);
    assert_eq!(t.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["日本"]);
    assert!(!t[0].runs.is_empty() && t[0].runs.iter().all(|run| (run.style.tracking - 250.0).abs() < 0.5), "{:?}", t[0].runs);
    // `widthshow` adds 7 to the space, code 0x20.
    measured(&format!(
        "{set} 10 20 moveto <93fa20967b> show currentpoint pop 10 20 moveto 7 0 32 <93fa20967b> widthshow currentpoint pop sub -7 sub abs 0.01 lt"
    ));
    // A row-and-cell code read in its EUC form keeps the value of the string's bytes: 中 0x5650.
    let gb = "/STSong-Light-GB-H findfont 20 scalefont setfont";
    measured(&format!(
        "{gb} 10 20 moveto <56505650> show currentpoint pop 10 20 moveto 7 0 16#5650 <56505650> widthshow currentpoint pop sub -14 sub abs 0.01 lt"
    ));
    // `awidthshow` adds 5 to each code and 7 more to the space.
    measured(&format!(
        "{set} 10 20 moveto <93fa20967b> show currentpoint pop 10 20 moveto 7 0 32 5 0 <93fa20967b> awidthshow currentpoint pop sub -22 sub abs 0.01 lt"
    ));
    // `xshow` moves 30 a code, `yshow` 10 up a code, `xyshow` both.
    measured(&format!("{set} 10 20 moveto <93fa967b> [30 30] xshow currentpoint pop 70 sub abs 0.01 lt"));
    measured(&format!("{set} 10 20 moveto <93fa967b> [10 10] yshow currentpoint 40 sub abs 0.01 lt exch 10 sub abs 0.01 lt and"));
    measured(&format!("{set} 10 20 moveto <93fa967b> [30 10 30 10] xyshow currentpoint 40 sub abs 0.01 lt exch 70 sub abs 0.01 lt and"));
    // `kshow` runs its procedure between each two codes: it moves the point 100 more here. The
    // current font is restored when the procedure completes (PLRM 3rd ed., `kshow`), so a font it
    // sets doesn't stay current, here or for a font found by name.
    measured(&format!(
        "{set} 10 20 moveto <93fa967b> show currentpoint 10 20 moveto {{pop pop 100 0 rmoveto}} <93fa967b> kshow currentpoint \
         3 -1 roll sub abs 0.01 lt 3 1 roll sub -100 sub abs 0.01 lt and"
    ));
    measured(&format!(
        "{set} 10 20 moveto {{pop pop /Helvetica findfont 10 scalefont setfont}} <93fa967b> kshow currentfont /FontName get /Ryumin-Light-90ms-RKSJ-H eq"
    ));
    measured(
        "/Helvetica findfont 20 scalefont setfont 10 20 moveto {pop pop /Courier findfont 10 scalefont setfont} (AB) kshow currentfont /FontName get /Helvetica eq",
    );
    // Each procedure sees the font the file set as current, also after an earlier one set another.
    measured(&format!("{set} 10 20 moveto {{pop pop currentfont /FontName get /seen exch def}} <93fa967b> kshow seen /Ryumin-Light-90ms-RKSJ-H eq"));
    measured(&format!(
        "{set} 10 20 moveto /n 0 def {{pop pop /n n 1 add def n 1 eq {{/Helvetica findfont 10 scalefont setfont}} {{currentfont /FontName get /seen exch def}} ifelse}} \
         <93fa967b41> kshow seen /Ryumin-Light-90ms-RKSJ-H eq"
    ));
    // A `kshow` the procedure runs in a font it set sees that font.
    measured(&format!(
        "{set} 10 20 moveto {{pop pop /Helvetica findfont 10 scalefont setfont {{pop pop currentfont /FontName get /seen exch def}} (AB) kshow}} \
         <93fa967b> kshow seen /Helvetica eq"
    ));
    // The procedure gets the two codes' values (left on the stack here).
    measured(&format!(
        "{set} 10 20 moveto [ {{}} <93fa967b41> kshow ] dup length 4 eq exch aload pop 65 eq exch 16#967b eq and exch 16#967b eq and exch 16#93fa eq and and"
    ));
    // Down the column: `ashow`'s 5 down each code.
    let set = "/Ryumin-Light-90ms-RKSJ-V findfont 20 scalefont setfont";
    measured(&format!(
        "{set} 10 200 moveto <93fa967b> show currentpoint exch pop 10 200 moveto 0 -5 <93fa967b> ashow currentpoint exch pop sub 10 sub abs 0.01 lt"
    ));
    let r = super::tests::read(&format!("{set} 10 200 moveto 0 -5 <93fa967b> ashow"));
    let t = texts(&r);
    assert_eq!(t.iter().map(|t| t.plain_text()).collect::<String>(), "日本");
    assert!(!t.is_empty() && t.iter().all(|t| t.vertical), "{t:?}");
}

/// A CID-keyed font over a vertical predefined CMap (`-V`), the file defining neither, its CIDFont
/// only named: the type is a vertical column, and the point moves down it, not along a line.
#[test]
fn named_cidfonts_over_vertical_cmaps_set_vertical_type() {
    for (cmap, hex) in [("90ms-RKSJ-V", "93fa967b"), ("UniJIS-UCS2-V", "65e5672c")] {
        let r = super::tests::read(&format!("/Ryumin-Light-{cmap} findfont 20 scalefont setfont 10 20 moveto <{hex}> show"));
        let t = texts(&r);
        assert_eq!(t.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["日本"], "{cmap}: {:?}", r.warnings);
        assert!(t[0].vertical, "{cmap}");
        check(&format!("/Ryumin-Light-{cmap} findfont 20 scalefont setfont <{hex}> stringwidth dup -60 gt exch -5 lt and exch abs 0.01 lt and"));
    }
}

/// Down a column each code of a CID-keyed font over a vertical predefined CMap moves the point one
/// em, the default vertical displacement (PDF Reference 1.7, §5.6.3, `DW2`), also two digits that
/// vertical type sets side by side in one em: `show` and `stringwidth` move the point as far as
/// showing the codes one at a time.
#[test]
fn codes_down_a_column_each_move_the_point_one_em() {
    // Measured without painting.
    let set = "gsave nulldevice /Ryumin-Light-90ms-RKSJ-V findfont 20 scalefont setfont";
    check(&format!("{set} (12) stringwidth grestore -40 sub abs 0.01 lt exch abs 0.01 lt and"));
    check(&format!("{set} 10 100 moveto (12) show currentpoint grestore 60 sub abs 0.01 lt exch 10 sub abs 0.01 lt and"));
    check(&format!(
        "{set} 10 100 moveto (1) show (2) show currentpoint 10 100 moveto (12) show currentpoint grestore \
         3 -1 roll sub abs 0.01 lt 3 1 roll sub abs 0.01 lt and"
    ));
}

/// Type in a CID-keyed font over a predefined CMap is set the same way by `show` and by the show
/// operators that space it: characters the font would join in a ligature (`fi` in the bundled
/// Source Serif 4) are set without the ligature, and the point moves as far.
#[test]
fn named_cid_type_is_set_alike_by_every_show_operator() {
    let set = "/SourceSerif4-Regular-UniJIS-UCS2-H findfont 50 scalefont setfont 10 20 moveto";
    let features = |show: &str| {
        let r = super::tests::read(&format!("{set} <00660069> {show}"));
        let t = texts(&r);
        assert_eq!(t.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["fi"], "{show}");
        // Spacing that differs from the advances splits the type into runs of the same features.
        let mut features = t[0].runs.iter().map(|r| r.style.features.clone()).collect::<Vec<_>>();
        features.dedup();
        features
    };
    let plain = features("show");
    for show in ["0 0 3 -1 roll ashow", "0 0 32 4 -1 roll widthshow", "0 0 32 0 0 6 -1 roll awidthshow", "[25 25] xshow", "{pop pop} exch kshow"] {
        assert_eq!(plain, features(show), "{show}");
    }
    assert!(!plain.is_empty() && plain.iter().all(|f| f.iter().any(|f| f == "-liga")), "{plain:?}");
    check(&format!(
        "gsave nulldevice {set} <00660069> stringwidth 10 20 moveto 0 0 <00660069> ashow currentpoint grestore \
         20 sub 3 -1 roll sub abs 0.01 lt 3 1 roll 10 sub sub abs 0.01 lt and"
    ));
}

/// `charpath`, `cshow` and `glyphshow` in a CID-keyed font over a predefined CMap, its CIDFont only
/// named: `charpath` adds the outlines of the characters the codes stand for and moves the point
/// as `show` does; `cshow`'s procedure gets each code's last byte with its width and runs with the
/// CIDFont current, a show in it setting the code's character; `glyphshow` sets the named
/// character itself.
#[test]
fn named_cid_type_in_charpath_cshow_and_glyphshow() {
    let set = "/Ryumin-Light-90ms-RKSJ-H findfont 20 scalefont setfont";
    let r = super::tests::read(&format!("{set} 10 20 moveto <4142> true charpath fill"));
    assert!(texts(&r).is_empty(), "{:?}", all(&r.document));
    assert!(all(&r.document).iter().any(|n| matches!(n.kind, NodeKind::Path { .. })), "{:?}", all(&r.document));
    check(&format!(
        "gsave nulldevice {set} 10 20 moveto <93fa41> show currentpoint newpath 10 20 moveto <93fa41> false charpath currentpoint grestore \
         3 -1 roll sub abs 0.01 lt 3 1 roll sub abs 0.01 lt and"
    ));
    // Down a column a code that stands for no character (0xFD) moves the outlines one em, as it
    // moves the type `show` sets.
    let top = |s: &str| format!("newpath 10 100 moveto <{s}> false charpath pathbbox 4 1 roll pop pop pop");
    check(&format!(
        "gsave nulldevice /Ryumin-Light-90ms-RKSJ-V findfont 20 scalefont setfont {} {} grestore sub -20 sub abs 0.5 lt",
        top("fd41"),
        top("41")
    ));
    // The procedure leaves each code's last byte (PLRM 3rd ed., `cshow`): 日 (0x93FA), then A.
    check(&format!("{set} [ {{pop pop}} <93fa41> cshow ] dup length 2 eq exch dup 0 get 16#fa eq exch 1 get 65 eq and and"));
    check(&format!("{set} 0 {{pop exch pop add}} <93fa967b41> cshow <93fa967b41> stringwidth pop sub abs 0.01 lt"));
    // While the procedure runs, the current font is the CIDFont and `rootfont` gives the composite
    // font (PLRM 3rd ed., `cshow` and `rootfont`); the current font is restored after each run,
    // also when the procedure sets another.
    check(&format!(
        "{set} {{pop pop pop currentfont dup /FontType get /t exch def /CIDFontName get /seen exch def}} <93fa> cshow \
         seen /Ryumin-Light eq t 9 eq and"
    ));
    check(&format!("{set} {{pop pop pop rootfont /FontName get /seen exch def}} <93fa> cshow seen /Ryumin-Light-90ms-RKSJ-H eq"));
    check(&format!(
        "{set} /n 0 def {{pop pop pop /n n 1 add def n 1 eq {{/Helvetica findfont 10 scalefont setfont rootfont /FontName get /r exch def}} \
         {{currentfont /CIDFontName get /seen exch def}} ifelse}} <93fa41> cshow seen /Ryumin-Light eq r /Helvetica eq and \
         currentfont /FontName get /Ryumin-Light-90ms-RKSJ-H eq and"
    ));
    // A show in the CIDFont shows the character of the code the procedure was given, the string
    // holding its last byte, and moves the point as far as `show` does. Any other string, an
    // empty one included, is a `rangecheck` error.
    for s in ["()", "(AB)", "<41>"] {
        check(&format!("gsave nulldevice {set} 10 20 moveto {{{{pop pop pop {s} show}} <93fa> cshow}} stopped grestore"));
    }
    check(&format!("gsave nulldevice {set} 10 20 moveto {{{{pop pop pop <fa> show}} <93fa> cshow}} stopped not grestore"));
    let r = super::tests::read(&format!("{set} 10 20 moveto {{pop pop ( ) dup 0 4 -1 roll put show}} <93fa967b> cshow"));
    assert_eq!(texts(&r).iter().map(|t| t.plain_text()).collect::<String>(), "日本");
    check(&format!(
        "gsave nulldevice {set} 10 20 moveto <93fa967b> show currentpoint 10 20 moveto {{pop pop ( ) dup 0 4 -1 roll put show}} <93fa967b> cshow \
         currentpoint grestore 3 -1 roll sub abs 0.01 lt 3 1 roll sub abs 0.01 lt and"
    ));
    let r = super::tests::read(&format!("{set} 10 20 moveto /uni00E9 glyphshow"));
    assert_eq!(texts(&r).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["é"]);
}

/// A font name ending in the row-and-cell CMap `H` or `V` stays a font of the whole name, its
/// strings read byte by byte, unless the part before the CMap names a CIDFont the file defines, a
/// Japanese CIDFont a printer carries (or an installed face that covers Japanese). Type in a
/// predefined CMap whose mappings aren't available is left out with a warning, each code moving
/// the point one em, and a long string in a CID-keyed font over a predefined CMap shown in a loop
/// runs out of the budget.
#[test]
fn latin_names_ending_in_h_and_cmaps_that_cannot_be_read() {
    for (font, family, style) in [("Futura-H", "Futura", "H"), ("Foo-Bold-H", "Foo", "Bold-H"), ("Foo-Condensed-V", "Foo", "Condensed-V")] {
        let r = super::tests::read(&format!("/{font} findfont 20 scalefont setfont 10 20 moveto (AB) show"));
        let t = texts(&r);
        assert_eq!(t.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["AB"], "{font}");
        let s = &t[0].runs[0].style;
        assert_eq!((s.font_family.as_str(), s.font_style.as_str()), (family, style), "{font}");
        assert!(!t[0].vertical, "{font}");
    }
    // The file defines the CIDFont `Ryumin-Light`, as a resource or as a font: `Ryumin-Light-H` is
    // it over the CMap `H`.
    // A CIDFont name without a hyphen too, when the file defines it.
    let cid_font = |name: &str| format!("/{name} << /CIDFontName /{name} /CIDFontType 0 /FontType 9 /FontMatrix [0.001 0 0 0.001 0 0] >>");
    let defines = [
        format!("{} /CIDFont defineresource pop /Ryumin-Light-H", cid_font("Ryumin-Light")),
        format!("{} definefont pop /Ryumin-Light-H", cid_font("Ryumin-Light")),
        format!("{} /CIDFont defineresource pop /Foo-H", cid_font("Foo")),
    ];
    for define in defines {
        let r = super::tests::read(&format!("{define} findfont 20 scalefont setfont 10 20 moveto <467c> show"));
        assert_eq!(texts(&r).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["日"], "{define}: {:?}", r.warnings);
    }
    // The Japanese CIDFonts a printer carries (Adobe Technical Note #5014, appendix A.2) split at
    // `H` or `V` without the file defining them or a face of their name being installed. A face
    // with the whole name, when installed, is that face's.
    for (font, vertical) in [("Ryumin-Light-H", false), ("GothicBBB-Medium-V", true)] {
        if vectorcraft_text::FontDb::global().find_postscript(font).is_some() {
            continue;
        }
        let r = super::tests::read(&format!("/{font} findfont 20 scalefont setfont 10 20 moveto <467c> show"));
        let t = texts(&r);
        assert_eq!(t.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["日"], "{font}: {:?}", r.warnings);
        assert_eq!(t[0].vertical, vertical, "{font}");
    }
    let r = super::tests::read("/Ryumin-Light-GBT-H findfont 20 scalefont setfont 10 20 moveto (AB) show 0 0 10 10 rectfill");
    assert!(texts(&r).is_empty(), "{:?}", all(&r.document));
    assert_eq!(super::tests::program_warnings(&r.warnings), [super::text::UNREAD_CMAP], "{:?}", r.warnings);
    // Two two-byte codes: two ems along the line, or down the column (a square drawn when the
    // point moved that far).
    for cond in [
        "/Ryumin-Light-GBT-H findfont 20 scalefont setfont <21212121> stringwidth abs 0.01 lt exch 40 sub abs 0.01 lt and",
        "/Ryumin-Light-GBT-V findfont 20 scalefont setfont 10 100 moveto <21212121> show currentpoint 60 sub abs 0.01 lt exch 10 sub abs 0.01 lt and",
        // A tab is a code of its own: three codes.
        "/Ryumin-Light-GBT-H findfont 20 scalefont setfont <09092121> stringwidth abs 0.01 lt exch 60 sub abs 0.01 lt and",
        // A byte that starts no row-and-cell code is a code of its own, also before a tab: three.
        "/Ryumin-Light-GBT-H findfont 20 scalefont setfont <21092121> stringwidth abs 0.01 lt exch 60 sub abs 0.01 lt and",
        // In the Johab code space each ASCII byte is a one-byte code and a Hangul code takes two
        // bytes: three codes, across and down.
        "/Ryumin-Light-KSC-Johab-H findfont 20 scalefont setfont <41428441> stringwidth abs 0.01 lt exch 60 sub abs 0.01 lt and",
        "/Ryumin-Light-KSC-Johab-V findfont 20 scalefont setfont 10 100 moveto <41428441> show currentpoint 40 sub abs 0.01 lt exch 10 sub abs 0.01 lt and",
    ] {
        let r = super::tests::read(&format!("{cond} {{ 0 0 10 10 rectfill }} if"));
        assert!(all(&r.document).iter().any(|n| matches!(n.kind, NodeKind::Path { .. })), "{cond}");
    }
    super::tests::runs_out_of_budget("/Ryumin-Light-90ms-RKSJ-H findfont 20 scalefont setfont { 100000 string stringwidth pop pop } loop");
}

/// A string in the file, in a CID-keyed font over a predefined CMap, too long to decode within the
/// memory budget stops the program with an error before it is decoded.
#[test]
fn huge_strings_over_predefined_cmaps_count_against_the_memory_budget() {
    // Codes the CMap doesn't map, so nothing is laid out when the string is decoded.
    let huge = "\u{1}".repeat(17 << 20);
    let r = import(&super::tests::eps(&format!(
        "0 0 10 10 rectfill /Ryumin-Light-90ms-RKSJ-H findfont 20 scalefont setfont 10 20 moveto ({huge}) stringwidth"
    )))
    .unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("too much memory")), "{:?}", r.warnings);
}

/// The text of each text object of an import.
fn plain_texts(r: &crate::Imported) -> Vec<String> {
    texts(r).iter().map(|t| t.plain_text()).collect()
}

/// A `CIDSystemInfo` dictionary for the character collection Adobe-`ordering`.
fn system_info(ordering: &str) -> String {
    format!("<< /Registry (Adobe) /Ordering ({ordering}) /Supplement 0 >>")
}

/// A CMap `/Coded-H` the file defines, with `CIDSystemInfo` `info`: one-byte codes, those of
/// `mappings` (CMap operators) with a CID.
fn coded_cmap(info: &str, mappings: &str) -> String {
    format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
         /CIDSystemInfo {info} def /CMapName /Coded-H def /CMapType 1 def /WMode 0 def\n\
         1 begincodespacerange <00> <ff> endcodespacerange\n{mappings}\n\
         endcmap CMapName currentdict /CMap defineresource pop end end\n"
    )
}

/// A CIDFont the file only names, over an Identity CMap: its name gives its character collection
/// (Adobe-Japan1 for `Ryumin-Light`: Adobe Technical Note #5014, appendix A.2), whose CIDs to
/// Unicode give the characters, set as one run of type in the font of the CIDFont's name, whether
/// it is composed or found as `CIDFont-CMap` or `CIDFont--CMap` (appendix A.4).
#[test]
fn missing_cidfonts_over_identity_cmaps_set_their_characters_as_type() {
    // CIDs of Adobe-Japan1: 3284 日, 3722 本, 34 A.
    let shown = "20 scalefont setfont 10 20 moveto <0cd40e8a0022> show";
    for font in ["/X /Identity-H [/Ryumin-Light] composefont", "/Ryumin-Light-Identity-H findfont", "/Ryumin-Light--Identity-H findfont"] {
        let r = super::tests::read(&format!("{font} {shown}"));
        assert!(super::tests::program_warnings(&r.warnings).is_empty(), "{font}: {:?}", r.warnings);
        assert_eq!(plain_texts(&r), ["日本A"], "{font}");
        let t = &texts(&r)[0];
        let style = &t.runs[0].style;
        assert_eq!((style.font_family.as_str(), style.font_style.as_str(), style.size), ("Ryumin", "Light", 20.0), "{font}");
        assert!(!t.vertical, "{font}");
    }
    // The other character collections, by the names of the fonts readers and printers have.
    for (font, hex, want) in [("STSong-Light", "11cf", "中"), ("MSung-Light", "0295", "中"), ("HYSMyeongJo-Medium", "0ce0", "한")] {
        let r = super::tests::read(&format!("/{font}-Identity-H findfont 20 scalefont setfont 10 20 moveto <{hex}> show"));
        assert_eq!(plain_texts(&r), [want], "{font}: {:?}", r.warnings);
    }
    // CID 95 is an accent on its own, which the collection's CMap gives as a combining mark.
    let r = super::tests::read("/Ryumin-Light-Identity-H findfont 20 scalefont setfont 10 20 moveto <005f> show");
    assert_eq!(plain_texts(&r), ["~"]);
}

/// A CIDFont the file only names, over a CMap the file defines: the CMap's `CIDSystemInfo` gives
/// the character collection, and the CIDFont's own, when the file gives it one, goes first.
#[test]
fn missing_cidfonts_take_the_character_collection_the_file_gives() {
    let show = "20 scalefont setfont 10 20 moveto (A) show";
    for (ordering, cid, want) in [("Japan1", 3284, "日"), ("GB1", 4559, "中"), ("CNS1", 661, "中"), ("Korea1", 3296, "한")] {
        let cmap = coded_cmap(&system_info(ordering), &format!("1 begincidchar <41> {cid} endcidchar"));
        for font in ["/X /Coded-H [/NotInFile] composefont", "/NotInFile-Coded-H findfont"] {
            let r = super::tests::read(&format!("{cmap}{font} {show}"));
            assert!(super::tests::program_warnings(&r.warnings).is_empty(), "{ordering} {font}: {:?}", r.warnings);
            assert_eq!(plain_texts(&r), [want], "{ordering} {font}");
        }
    }
    let cmap = coded_cmap(&system_info("GB1"), "1 begincidchar <41> 3296 endcidchar");
    let own = |ordering: &str| {
        format!(
            "/Own << /CIDFontName /Own /CIDFontType 0 /FontType 9 /FontMatrix [0.001 0 0 0.001 0 0] /CIDSystemInfo {} >> /CIDFont defineresource pop\n",
            system_info(ordering)
        )
    };
    let r = super::tests::read(&format!("{cmap}{}/X /Coded-H [/Own] composefont {show}", own("Korea1")));
    assert_eq!(plain_texts(&r), ["한"], "{:?}", r.warnings);
    // A Type 2 CIDFont without a matrix is in ems: its type is at the font's size.
    let ems = own("Korea1").replace("/CIDFontType 0 /FontType 9 /FontMatrix [0.001 0 0 0.001 0 0]", "/CIDFontType 2 /FontType 11");
    let r = super::tests::read(&format!("{cmap}{ems}/X /Coded-H [/Own] composefont {show}"));
    assert_eq!(plain_texts(&r), ["한"], "{:?}", r.warnings);
    assert_eq!(texts(&r)[0].runs[0].style.size, 20.0);
    // A CMap's collection without a CID to Unicode CMap leaves the type out, also in a CIDFont whose
    // name is known; Adobe-Identity in the CMap leaves it to the name.
    let named = |info: &str| {
        let cmap = coded_cmap(info, "1 begincidchar <41> 3284 endcidchar");
        super::tests::read(&format!("{cmap}/X /Coded-H [/Ryumin-Light] composefont {show} 0 0 10 10 rectfill"))
    };
    for info in ["<< /Registry (Test) /Ordering (Shapes) /Supplement 0 >>".to_string(), system_info("KR")] {
        let r = named(&info);
        assert!(texts(&r).is_empty(), "{info}: {:?}", plain_texts(&r));
        assert_eq!(super::tests::program_warnings(&r.warnings), [super::text::MISSING_CID_FONT], "{info}");
    }
    assert_eq!(plain_texts(&named(&system_info("Identity"))), ["日"]);
    // Adobe-Identity in the CIDFont: its CIDs stand for no characters.
    let r = super::tests::read(&format!("{cmap}{}/X /Coded-H [/Own] composefont {show} 0 0 10 10 rectfill", own("Identity")));
    assert!(texts(&r).is_empty(), "{:?}", plain_texts(&r));
    assert_eq!(super::tests::program_warnings(&r.warnings), [super::text::MISSING_CID_FONT]);
}

/// A CID that stands for no character, in a CIDFont the file only names, moves the point one em
/// and is left out with a warning; down a column every code moves the point one em.
#[test]
fn missing_cidfonts_move_an_em_for_a_cid_without_a_character() {
    let set = "/Ryumin-Light-Identity-H findfont 20 scalefont setfont";
    let r = super::tests::read(&format!("{set} 10 20 moveto <0cd4ffff0022> show"));
    assert_eq!(plain_texts(&r), ["日A"]);
    assert_eq!(super::tests::program_warnings(&r.warnings), [super::text::MISSING_CID_FONT]);
    // Whether `cond` leaves `true`, in a file that also gives the warning.
    let holds = |cond: &str| {
        let r = super::tests::read(&format!("gsave nulldevice {cond} grestore {{ 0 0 10 10 rectfill }} if"));
        assert_eq!(paths(&r).len(), 1, "{cond}: {:?}", r.warnings);
    };
    for moved in ["<0cd4ffff0022> stringwidth pop", "10 20 moveto <0cd4ffff0022> show currentpoint pop 10 sub"] {
        holds(&format!("{set} {moved} <0cd40022> stringwidth pop sub 20 sub abs 0.01 lt"));
    }
    let set = "/Ryumin-Light-Identity-V findfont 20 scalefont setfont";
    let r = super::tests::read(&format!("{set} 10 200 moveto <0cd40e8a> show"));
    assert_eq!(plain_texts(&r), ["日本"], "{:?}", r.warnings);
    assert!(texts(&r)[0].vertical);
    holds(&format!("{set} <0cd4ffff0022> stringwidth -60 sub abs 0.01 lt exch abs 0.01 lt and"));
}

/// Characters with codes without a character between them that move the point farther than
/// tracking reaches (ten ems) are type objects of their own, each where the file puts it.
#[test]
fn missing_cidfont_characters_far_apart_are_type_of_their_own() {
    let set = "/Ryumin-Light-Identity-H findfont 2 scalefont setfont 10 20 moveto";
    let near = super::tests::read(&format!("{set} <00220022{}00230023> show", "ffff".repeat(9)));
    assert_eq!(plain_texts(&near), ["AABB"], "{:?}", near.warnings);
    let r = super::tests::read(&format!("{set} <0022{}00230023> show", "ffff".repeat(12)));
    assert_eq!(plain_texts(&r), ["A", "BB"], "{:?}", r.warnings);
    assert_eq!(super::tests::program_warnings(&r.warnings), [super::text::MISSING_CID_FONT]);
    let gap = |r: &crate::Imported| {
        let at = |t: &vectorcraft_doc::TextObject| (t.xf * craft_geom::Point::ZERO).x;
        at(&texts(r)[1]) - at(&texts(r)[0])
    };
    // Shown one at a time, the characters are A's advance apart.
    let advance = gap(&super::tests::read(&format!("{set} <0022> show <0023> show")));
    let far = gap(&r);
    assert!((far - advance - 24.0).abs() < 0.01, "{far} {advance}");
    // What the show operator adds to the codes counts too: 2 to the character and to each of nine
    // codes of 2, 20 to one code, and 20 to it with 1 to each.
    for (show, moved) in [
        (format!("2 0 <0022{}00230023> ashow", "ffff".repeat(9)), 38.0),
        ("20 0 16#ffff <0022ffff00230023> widthshow".into(), 22.0),
        ("20 0 16#ffff 1 0 <0022ffff00230023> awidthshow".into(), 24.0),
    ] {
        let r = super::tests::read(&format!("{set} {show}"));
        assert_eq!(plain_texts(&r), ["A", "BB"], "{show}: {:?}", r.warnings);
        let far = gap(&r);
        assert!((far - advance - moved).abs() < 0.01, "{show}: {far} {advance}");
    }
}

/// Type at size 0 in a CIDFont the file only names is left out, and the program goes on; a CID
/// whose only character is a private-use one is left out too.
#[test]
fn missing_cidfonts_at_size_zero_and_private_use_characters_are_left_out() {
    for show in [
        "/Ryumin-Light-Identity-H findfont 0 scalefont setfont 10 20 moveto <0cd4> show",
        // CID 14514 of Adobe-CNS1.
        "/MSung-Light-Identity-H findfont 20 scalefont setfont 10 20 moveto <38b2> show",
    ] {
        let r = super::tests::read(&format!("{show} 0 0 10 10 rectfill"));
        assert!(texts(&r).is_empty(), "{show}: {:?}", plain_texts(&r));
        assert_eq!(super::tests::program_warnings(&r.warnings), [super::text::MISSING_CID_FONT], "{show}");
        assert_eq!(paths(&r).len(), 1, "{show}");
    }
}

/// The other show operators in a CIDFont the file only names: `ashow` spaces the characters,
/// `charpath` adds their outlines, and `cshow`'s procedure gets each code's last byte and shows
/// its character.
#[test]
fn missing_cidfonts_take_every_show_operator() {
    let set = "/Ryumin-Light-Identity-H findfont 20 scalefont setfont";
    let r = super::tests::read(&format!("{set} 10 20 moveto 5 0 <0cd40e8a> ashow"));
    assert_eq!(plain_texts(&r), ["日本"]);
    let runs = &texts(&r)[0].runs;
    assert!(!runs.is_empty());
    for run in runs {
        assert!((run.style.tracking - 250.0).abs() < 0.5, "{runs:?}");
    }
    let r = super::tests::read(&format!("{set} 10 20 moveto <00220023> true charpath fill"));
    assert!(texts(&r).is_empty(), "{:?}", plain_texts(&r));
    assert!(!paths(&r).is_empty(), "{:?}", r.warnings);
    check(&format!("{set} [ {{pop pop}} <0cd40022> cshow ] dup length 2 eq exch dup 0 get 16#d4 eq exch 1 get 16#22 eq and and"));
    let r = super::tests::read(&format!("{set} 10 20 moveto {{pop pop ( ) dup 0 4 -1 roll put show}} <0cd40e8a> cshow"));
    assert_eq!(plain_texts(&r).concat(), "日本");
}

/// A `cshow` procedure sees a CIDFont the file only names at the size the composite font sets it,
/// over an Identity CMap and a predefined one, and a show in it still sets type of that size.
#[test]
fn cshow_over_a_missing_cidfont_sees_it_at_its_drawn_scale() {
    for (cmap, code, byte) in [("Identity-H", "0cd4", "d4"), ("90ms-RKSJ-H", "93fa", "fa")] {
        let set = format!("/X /{cmap} [/Ryumin-Light] composefont 20 scalefont setfont");
        check(&format!("{set} {{pop pop pop currentfont /FontMatrix get 0 get /m exch def}} <{code}> cshow m 0.02 sub abs 0.0001 lt"));
        // The descendant itself keeps its matrix.
        check(&format!("{set} {{pop pop pop}} <{code}> cshow currentfont /FDepVector get 0 get /FontMatrix get 0 get 0.001 sub abs 0.00001 lt"));
        let r = super::tests::read(&format!("{set} 10 20 moveto {{pop pop pop <{byte}> show}} <{code}> cshow"));
        assert_eq!(plain_texts(&r), ["日"], "{cmap}");
        let size = texts(&r)[0].runs[0].style.size;
        assert!((size - 20.0).abs() < 0.01, "{cmap}: {size}");
    }
}

/// The matrix `scalefont` or `makefont` gives a CIDFont sizes its characters under a composite
/// font's matrix (PLRM 3rd ed., §5.11): in a CIDFont the file only names, over an Identity CMap
/// and one the file defines, and in one it carries, whose vertical moves are ems of that size.
#[test]
fn a_scaled_cidfont_sets_its_characters_at_its_size() {
    let font = |rest: &str| format!("/F << /CIDFontName /Ryumin-Light /FontType 9 {rest} >> def");
    let type0 = font("/CIDFontType 0 /FontMatrix [0.001 0 0 0.001 0 0]");
    let coded = coded_cmap(&system_info("Japan1"), "1 begincidchar <41> 3284 endcidchar");
    for set in [
        format!("{type0} /X /Identity-H [F 20 scalefont] composefont setfont"),
        format!("{type0} /X /Identity-H [F [20 0 0 20 0 0] makefont] composefont setfont"),
        format!("{type0} /X /Identity-H [F 4 scalefont 5 scalefont] composefont setfont"),
        format!("{type0} /X /Identity-H [F 2 scalefont] composefont 10 scalefont setfont"),
        format!("{} /X /Identity-H [F 20 scalefont] composefont setfont", font("/CIDFontType 2")),
        format!("{type0} {coded}/X /Coded-H [F 20 scalefont] composefont setfont"),
    ] {
        let code = if set.contains("/Coded-H [") { "41" } else { "0cd4" };
        let r = super::tests::read(&format!("{set} 10 20 moveto <{code}> show"));
        assert_eq!(plain_texts(&r), ["日"], "{set}");
        let size = texts(&r)[0].runs[0].style.size;
        assert!((size - 20.0).abs() < 0.01, "{set}: {size}");
    }
    let carried = String::from_utf8(cid_font(true)).unwrap();
    check(&format!(
        "{carried} /V /Identity-V [/TestCID /CIDFont findresource 40 scalefont] composefont setfont \
         <00010002> stringwidth -80 sub abs 0.01 lt exch abs 0.01 lt and"
    ));
}

/// Whether program `body` runs out of the memory budget. One that doesn't has to run to its end,
/// where a second square is drawn, and not stop at another limit.
fn runs_out_of_memory(body: &str) -> bool {
    let r = super::tests::read(&format!("0 0 10 10 rectfill {body} 30 0 10 10 rectfill"));
    let full = r.warnings.iter().any(|w| w.contains("too much memory"));
    assert_eq!(paths(&r).len(), if full { 1 } else { 2 }, "{body}: {:?}", r.warnings);
    full
}

/// The copy of a font's dictionary that scaling it makes counts as memory, for `scalefont`,
/// `makefont` and `selectfont` and for the current font of a `cshow` procedure: here all but 4 MiB
/// of the memory budget is used first, which the program without the copies stays within.
#[test]
fn scaled_copies_of_a_font_count_against_the_memory_budget() {
    let set = "/F 4010 dict def F begin /FontType 9 def /CIDFontType 0 def /CIDFontName /Ryumin-Light def /FontMatrix [0.001 0 0 0.001 0 0] def end \
               0 1 3999 { F exch dup put } for /Big F definefont pop /X /Identity-H [F] composefont setfont \
               255 { 4194304 string pop } repeat";
    let full = |body: &str| runs_out_of_memory(&format!("{set} 100 {{ {body} }} repeat"));
    assert!(!full("F pop"));
    for body in ["F 2 scalefont pop", "F [2 0 0 2 0 0] makefont pop", "/Big 2 selectfont", "/X findfont setfont {pop pop pop} <0022> cshow"] {
        assert!(full(body), "{body}");
    }
}

/// The decoded codes of a string count against the memory budget while the procedure of `cshow` or
/// `kshow` runs, so a procedure that shows the string again, one level deeper each time, runs out of
/// it. Shown eight times one after another, the string stays within the 4 MiB that are left.
#[test]
fn strings_shown_in_a_show_procedure_count_against_the_memory_budget() {
    for (font, op, again) in [
        ("/Ryumin-Light-90ms-RKSJ-H", "cshow", "pop pop pop rootfont setfont"),
        ("/Ryumin-Light-90ms-RKSJ-H", "kshow", "pop pop"),
        ("/Ryumin-Light-Identity-H", "kshow", "pop pop"),
        ("/Helvetica", "kshow", "pop pop"),
    ] {
        let full = |body: &str| {
            runs_out_of_memory(&format!(
                "{font} findfont 20 scalefont setfont 10 20 moveto /S 8192 string def /n 0 def \
                 /p {{ n 0 gt {{ /n n 1 sub def {again} /p load S {op} }} {{ clear }} ifelse }} def \
                 255 {{ 4194304 string pop }} repeat {body}"
            ))
        };
        assert!(!full(&format!("8 {{ /p load S {op} }} repeat")), "{font} {op}");
        assert!(full(&format!("/n 7 def /p load S {op}")), "{font} {op}");
    }
}

/// `glyphshow` in a font over a predefined CMap, whose CIDFont the file only names, copies the
/// composite font: the copy counts against the memory budget while the glyph is set. One with 60,000
/// more entries doesn't fit in the 4 MiB that are left. Eight of one with 20,000 more do, one after
/// another, though they wouldn't together.
#[test]
fn a_glyph_shown_by_name_counts_the_copy_of_its_font_against_the_memory_budget() {
    let full = |entries: usize, body: &str| {
        runs_out_of_memory(&format!(
            "/X /90ms-RKSJ-H [/Ryumin-Light] composefont setfont 1 1 {entries} {{ currentfont exch dup put }} for \
             10 20 moveto 255 {{ 4194304 string pop }} repeat {body}"
        ))
    };
    assert!(!full(60_000, ""));
    assert!(full(60_000, "/A glyphshow"));
    assert!(!full(20_000, "8 { /A glyphshow } repeat"));
}

/// A font name that ends in `H` or `V` stays a font of the whole name also when an open document uses
/// a font that covers Japanese, of the name before it, from a file of its own.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_font_an_open_document_uses_does_not_split_a_name_ending_in_h_or_v() {
    let dir = vectorcraft_testkit::temp_dir("cid-prefix-document-font");
    let path = dir.join("Prefix.ttf");
    // `IdeographProfileSans-Regular`, with 日.
    std::fs::write(&path, vectorcraft_text::test_fonts::ideograph_optical_font().unwrap()).unwrap();
    let db = vectorcraft_text::FontDb::global();
    let owner = u64::MAX - 2;
    assert!(db.use_document_fonts(owner, db.read_unloaded_file(&path, u64::MAX).faces));
    std::fs::remove_file(path).unwrap();
    let covers = db.find_postscript("IdeographProfileSans-Regular").is_some_and(|face| face.covers('日'));
    let shown = ["H", "V"]
        .map(|cmap| super::tests::read(&format!("/IdeographProfileSans-Regular-{cmap} findfont 20 scalefont setfont 10 20 moveto (AB) show")));
    db.release_document_fonts(owner);
    assert!(covers);
    for r in shown {
        assert_eq!(plain_texts(&r), ["AB"], "{:?}", r.warnings);
        assert!(!texts(&r)[0].vertical);
    }
}

/// A font name splits at its CMap also when an open document uses a font of the whole name from a
/// file of its own: what an EPS file shows doesn't depend on the documents that are open.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_font_an_open_document_uses_does_not_keep_a_cid_font_name_whole() {
    let dir = vectorcraft_testkit::temp_dir("cid-name-document-font");
    let path = dir.join("Held.ttf");
    let names = ("Eps Held Fixture", "Regular", "Version 1.000", "EpsHeld-Identity-H");
    std::fs::write(&path, vectorcraft_text::test_fonts::named_copy(false, names).unwrap()).unwrap();
    let db = vectorcraft_text::FontDb::global();
    let owner = u64::MAX - 1;
    assert!(db.use_document_fonts(owner, db.read_unloaded_file(&path, u64::MAX).faces));
    std::fs::remove_file(path).unwrap();
    let held = db.find_postscript("EpsHeld-Identity-H").is_some();
    let r = super::tests::read(&format!(
        "/EpsHeld << /CIDFontName /EpsHeld /CIDFontType 0 /FontType 9 /FontMatrix [0.001 0 0 0.001 0 0] /CIDSystemInfo {} >> \
         /CIDFont defineresource pop /EpsHeld-Identity-H findfont 20 scalefont setfont 10 20 moveto <0cd40e8a> show",
        system_info("Japan1")
    ));
    db.release_document_fonts(owner);
    assert!(held);
    assert_eq!(plain_texts(&r), ["日本"], "{:?}", r.warnings);
}

/// A composite font over a CIDFont the file carries and one it only names: each character in its
/// own, the `CIDSystemInfo` array of the CMap giving each descendant's character collection.
#[test]
fn a_missing_cidfont_beside_one_the_file_carries_sets_its_characters() {
    let cmap = coded_cmap(
        &format!("[ {} {} ]", system_info("Identity"), system_info("Japan1")),
        "1 begincidchar <41> 1 endcidchar 1 usefont 2 begincidchar <42> 3284 <43> 3722 endcidchar",
    );
    let set = format!("{}{cmap}/X /Coded-H [/TestCID /NotInFile] composefont 10 scalefont setfont", String::from_utf8(cid_font(true)).unwrap());
    let r = super::tests::read(&format!("{set} 10 20 moveto (AB) show"));
    assert!(super::tests::program_warnings(&r.warnings).is_empty(), "{:?}", r.warnings);
    assert_eq!(paths(&r).len(), 1);
    assert_eq!(plain_texts(&r), ["日"]);
    // After the square, 0.6 em wide.
    let x = (texts(&r)[0].xf * craft_geom::Point::ZERO).x;
    assert!((x - 16.0).abs() < 0.01, "{x}");
    // The characters beside each other in the missing CIDFont are one line of type.
    for show in ["(ABCA) show", "5 0 (ABCA) ashow", "7 0 67 (ABCA) widthshow"] {
        let r = super::tests::read(&format!("{set} 10 20 moveto {show}"));
        assert_eq!(plain_texts(&r), ["日本"], "{show}");
        assert_eq!(paths(&r).len(), 2, "{show}");
    }
    assert_eq!(plain_texts(&super::tests::read(&format!("{set} 10 20 moveto (ABCA) [20 20 20 20] xshow"))), ["日", "本"]);
    for (show, extra) in
        [("(ABCA) show", 0), ("(ABCA) false charpath", 0), ("5 0 (ABCA) ashow", 20), ("7 0 67 (ABCA) widthshow", 7), ("7 0 65 (ABCA) widthshow", 14)]
    {
        check(&format!(
            "gsave nulldevice {set} 10 20 moveto {show} currentpoint pop 10 sub (ABCA) stringwidth pop sub {extra} sub grestore abs 0.01 lt"
        ));
    }
}

/// Measuring in a composite font over many missing CIDFonts in a loop runs out of the budget:
/// every show pays for each CIDFont whose character collection it looks for.
#[test]
fn many_missing_cidfonts_run_out_of_the_budget() {
    super::tests::runs_out_of_budget(
        "/X /Identity-H [ 0 1 599 { 10 string cvs cvn } for ] composefont 20 scalefont setfont { <0001> stringwidth pop pop } loop",
    );
}

/// A font name longer than a PostScript name with a subset tag isn't read, so no show copies it
/// and no type keeps it: the type is in the default font.
#[test]
fn font_names_longer_than_a_postscript_name_are_not_read() {
    use super::obj::Obj;
    let longest = format!("ABCDEF+{}", "x".repeat(127));
    let named = |name: &str| super::text::font_name(&Obj::string(name.as_bytes().to_vec())).map(|n| n.to_string());
    assert_eq!(named(&longest), Some(longest.clone()));
    assert_eq!(named(&format!("{longest}x")), None);
    let family = |body: &str| {
        let r = super::tests::read(body);
        assert_eq!(plain_texts(&r), ["A"], "{body}: {:?}", r.warnings);
        texts(&r)[0].runs[0].style.font_family.clone()
    };
    // The CIDFont's collection still gives the characters.
    let big = format!(
        "/Big << /CIDFontName 4096 string /CIDFontType 0 /FontType 9 /FontMatrix [0.001 0 0 0.001 0 0] /CIDSystemInfo {} >> \
         /CIDFont defineresource pop /X /Identity-H [/Big] composefont 20 scalefont setfont 10 20 moveto <0022> show",
        system_info("Japan1")
    );
    assert_eq!(family(&big), family("/Helvetica findfont 20 scalefont setfont 10 20 moveto (A) show"));
}

/// The character collection of an installed CID-keyed font is its Compact Font Format data's
/// (`ROS`: Adobe Technical Note #5176, §18).
#[test]
fn a_cff_fonts_character_collection_is_read() {
    use craft_pdf::interpret::hayro_cmap::CidFamily;
    assert_eq!(super::cid::cff_collection(&cid_cff_of("Adobe", "Japan1")), Some(CidFamily::AdobeJapan1));
    let other = CidFamily::Custom { registry: b"Test".to_vec(), ordering: b"Shapes".to_vec() };
    assert_eq!(super::cid::cff_collection(&cid_cff()), Some(other));
    assert_eq!(super::cid::cff_collection(b"\x01\x00"), None);
}

/// A string too long to read as characters within the memory budget, in a CIDFont the file only
/// names, stops the program with an error before it is read.
#[test]
fn huge_strings_in_missing_cidfonts_count_against_the_memory_budget() {
    // Codes 0x0101: CID 257 has a character.
    let huge = "\u{1}".repeat(8 << 20);
    let r = import(&super::tests::eps(&format!(
        "0 0 10 10 rectfill /Ryumin-Light-Identity-H findfont 20 scalefont setfont 10 20 moveto ({huge}) stringwidth"
    )))
    .unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("too much memory")), "{:?}", r.warnings);
}

/// A Type 2 CIDFont the file carries (its glyph space one unit an em), over a Unicode CMap the
/// file doesn't define, sets its characters as type at the font's size, not a thousand times it.
#[test]
fn type2_cidfonts_over_unicode_cmaps_set_type_at_their_size() {
    let r =
        super::tests::read(&format!("{}/X /UniGB-UCS2-H [/TestCID2] composefont 20 scalefont setfont 10 20 moveto <4e2d0041> show", cid2_font("0")));
    let sizes: Vec<f64> = all(&r.document)
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Text(t) => Some(t.runs[0].style.size * t.xf.determinant().abs().sqrt()),
            _ => None,
        })
        .collect();
    assert!(!sizes.is_empty() && sizes.iter().all(|s| (s - 20.0).abs() < 0.5), "{sizes:?} {:?}", r.warnings);
}

/// A code a base-font CMap doesn't map, in a base font, takes that font's glyph named `.notdef`: it
/// moves the point by that glyph's width, not by a thousand ems, and the font isn't missing.
#[test]
fn unmapped_codes_in_base_fonts_take_their_notdef() {
    let plain = format!(
        "10 dict begin /FontName /Plain42 def /FontType 42 def /FontMatrix [1 0 0 1 0 0] def /FontBBox [0 0 1 1] def /PaintType 0 def\n\
         /Encoding 256 array def 0 1 255 {{ Encoding exch /.notdef put }} for\n\
         /CharStrings 1 dict def CharStrings begin /.notdef 0 def end\n\
         /sfnts [\n{}] def FontName currentdict end definefont pop\n",
        sfnts()
    );
    check(&format!(
        "{plain}{BF_CMAP}/BF /TestBF-H [/Plain42 /Helvetica] composefont 50 scalefont setfont <0009> stringwidth pop dup 0 gt exch 100 lt and"
    ));
    let r = super::tests::read(&format!(
        "{plain}{BF_CMAP}/BF /TestBF-H [/Plain42 /Helvetica] composefont 50 scalefont setfont 10 20 moveto <0009> show 0 0 10 10 rectfill"
    ));
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}

/// A CMap's mappings take font 0 until its own `usefont`, whatever font number an earlier CMap
/// ended with (Adobe Technical Note #5014).
#[test]
fn each_cmap_starts_at_font_0() {
    let r = import(&program(
        true,
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Two-H def\n\
         1 begincodespacerange <00> <ff> endcodespacerange 1 usefont 1 begincidchar <41> 1 endcidchar\n\
         endcmap CMapName currentdict /CMap defineresource pop end end\n\
         /CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /One-H def\n\
         1 begincodespacerange <00> <ff> endcodespacerange 1 begincidrange <41> <42> 1 endcidrange\n\
         endcmap CMapName currentdict /CMap defineresource pop end end\n\
         /One /One-H [/TestCID] composefont 50 scalefont setfont 10 20 moveto (AB) show",
    ))
    .unwrap();
    assert_eq!(paths(&r).len(), 2, "{:?}", r.warnings);
}

/// A Type 0 CIDFont with a matrix of its own (its FDArray matrices map 1000 units to an em):
/// vertical type moves an em a character, not a thousand.
#[test]
fn cidfonts_with_their_own_matrix_move_an_em_a_character() {
    let font = String::from_utf8(cid_font(true)).unwrap().replace("/CIDFontType 0 def", "/CIDFontType 0 def /FontMatrix [1 0 0 1 0 0] def");
    check(&format!(
        "{font}{CMAP} /V /Identity-V [/TestCID] composefont 40 scalefont setfont (\\000\\001\\000\\002) stringwidth -80 sub abs 0.01 lt exch abs 0.01 lt and"
    ));
}

/// `restore` undoes the matrices `StartData` gives a CIDFont and its FDArray dictionaries, as
/// it undoes the program's own changes.
#[test]
fn restore_undoes_the_matrices_start_data_sets() {
    let font = String::from_utf8(cid_font(true)).unwrap().replacen(
        "4 dict begin /FontMatrix [0.001 0 0 0.001 0 0] def /Private 2 dict dup begin /lenIV -1 def end def currentdict end",
        "fd0",
        1,
    );
    check(&format!(
        "/fd0 4 dict begin /FontMatrix [0.001 0 0 0.001 0 0] def /Private 2 dict dup begin /lenIV -1 def end def currentdict end def\n\
         /sv save def\n{font}\nsv restore fd0 /FontMatrix get 0 get 0.001 sub abs 1e-9 lt"
    ));
}

/// Notdef mappings added to a CMap that was already shown with take effect (its mappings are
/// read again).
#[test]
fn notdef_mappings_added_later_are_read() {
    let fonts = String::from_utf8(cid_font(true)).unwrap() + CMAP;
    check(&format!(
        "{fonts} /TestFont 50 selectfont <21> stringwidth pop pop\n\
         /CIDInit /ProcSet findresource begin /Test-H /CMap findresource begin 1 beginnotdefrange <20> <2f> 1 endnotdefrange end end\n\
         <21> stringwidth pop 30 sub abs 0.01 lt"
    ));
}

/// A CMap built of many small blocks pays for copying its mappings at each block.
#[test]
fn many_small_cmap_blocks_run_out_of_the_budget() {
    super::tests::runs_out_of_budget("/CIDInit /ProcSet findresource begin 12 dict begin begincmap { 1 begincidchar <41> 1 endcidchar } loop");
}

/// A CIDFont's subroutines are decrypted once, not again for every glyph: measuring a glyph of
/// a font with 10 MB of them in a loop ends within the budget.
#[test]
fn cidfont_subroutines_are_read_once() {
    let font = String::from_utf8(cid_font(true)).unwrap();
    let at = font.find("/Subrs [<").unwrap() + "/Subrs [".len();
    let font = format!(
        "{}{} 0 1 9998 {{ pop 1000 string }} for{}",
        &font[..at],
        &font[at..font[at..].find(']').unwrap() + at],
        &font[font[at..].find(']').unwrap() + at..]
    );
    super::tests::runs_out_of_budget(&format!("{font}{CMAP} /TestFont 50 selectfont {{ (B) stringwidth pop pop }} loop"));
}

/// Binary data larger than most operators' counts (4 MB) is read: CJK CIDFonts carry more.
#[test]
fn start_data_reads_more_than_4_mb() {
    let mut font = cid_font(false);
    let marker = b"(Binary) ";
    let at = font.windows(marker.len()).position(|w| w == marker).unwrap();
    let rest = font.split_off(at);
    let len_end = rest.iter().skip(marker.len()).position(|b| *b == b' ').unwrap() + marker.len();
    let n: usize = std::str::from_utf8(&rest[marker.len()..len_end]).unwrap().parse().unwrap();
    let data_at = len_end + " StartData ".len();
    let mut data = rest[data_at..data_at + n].to_vec();
    data.resize(5_000_000, 0);
    font.extend(format!("(Binary) {} StartData ", data.len()).into_bytes());
    font.extend(data);
    font.push(b'\n');
    let head = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n".to_vec();
    let r = import(&[head, font, CMAP.as_bytes().to_vec(), b"/TestFont 50 selectfont 10 20 moveto (AB) show\nshowpage\n%%EOF\n".to_vec()].concat())
        .unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert_eq!(paths(&r).len(), 2);
}

/// Decoding a string through a CMap with many mappings counts against the operation budget.
#[test]
fn decoding_through_a_large_cmap_runs_out_of_the_budget() {
    // A CIDFont the file doesn't carry: its glyphs cost nothing, so the decoding is what counts.
    super::tests::runs_out_of_budget(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Big-H def\n\
         2 begincodespacerange <00> <7f> <8000> <ffff> endcodespacerange\n\
         16000 begincidrange 0 1 15999 { /i exch def 2 string dup 0 i 256 idiv 128 add put dup 1 i 256 mod put dup 1 } for endcidrange\n\
         endcmap CMapName currentdict /CMap defineresource pop end end\n\
         /Big /Big-H [/NotInFile] composefont 50 scalefont setfont /s 1000 string def { s stringwidth pop pop } loop",
    );
}

/// A CID-keyed font's glyphs are grouped under the font's name: a CID stands for no character.
#[test]
fn cid_glyph_groups_take_the_fonts_name() {
    let r = import(&program(true, "/TestFont 50 selectfont 10 20 moveto (AB) show")).unwrap();
    let names: Vec<_> = all(&r.document).iter().filter(|n| matches!(n.kind, NodeKind::Group { .. })).map(|n| n.name.clone()).collect();
    assert_eq!(names, [Some("TestFont".to_string())]);
}

/// One show of a long string through a CMap with many mappings stops at the operation budget,
/// not after decoding the whole string. What the show holds of the string fits the memory budget.
#[test]
fn one_long_show_through_a_large_cmap_runs_out_of_the_budget() {
    super::tests::runs_out_of_budget(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Big-H def\n\
         2 begincodespacerange <00> <7f> <8000> <ffff> endcodespacerange\n\
         /mk { 0 1 15999 { /i exch def 2 string dup 0 i 256 idiv 128 add put dup 1 i 256 mod put dup 1 } for } def\n\
         16000 begincidrange mk endcidrange 16000 begincidrange mk endcidrange 16000 begincidrange mk endcidrange 16000 begincidrange mk endcidrange\n\
         16000 beginnotdefrange mk endnotdefrange 16000 beginnotdefrange mk endnotdefrange 16000 beginnotdefrange mk endnotdefrange 16000 beginnotdefrange mk endnotdefrange\n\
         endcmap CMapName currentdict /CMap defineresource pop end end\n\
         /Big /Big-H [/NotInFile] composefont 50 scalefont setfont 1000000 string stringwidth pop pop",
    );
}

/// The evaluator limits each glyph, not the file: measuring a glyph whose subroutines (1 to 8
/// each calling the next four times) run a quarter of a million operations in a loop ends within
/// the operation budget.
#[test]
fn cid_glyphs_measured_in_a_loop_run_out_of_the_budget() {
    let font = String::from_utf8(cid_font(true)).unwrap();
    let at = font.find("/Subrs [<").unwrap() + "/Subrs [".len();
    let end = font[at..].find(']').unwrap() + at;
    let mut subrs = vec![encrypt(&cs(&[(&[1], 10), (&[0, 0], 21), (&[500, 0], 5), (&[-250, 400], 5), (&[], 9), (&[], 11)]))];
    for k in 1..=8 {
        subrs.push(encrypt(&cs(&[(&[k + 1], 10), (&[k + 1], 10), (&[k + 1], 10), (&[k + 1], 10), (&[], 11)])));
    }
    subrs.push(encrypt(&cs(&[(&[], 11)])));
    let list: String = subrs.iter().map(|s| format!("<{}> ", hex(s))).collect();
    let font = format!("{}{list}{}", &font[..at], &font[end..]);
    check(&format!("{font}{CMAP} /TestFont 50 selectfont (B) stringwidth pop 25 sub abs 0.01 lt"));
    super::tests::runs_out_of_budget(&format!("{font}{CMAP} /TestFont 50 selectfont {{ (B) stringwidth pop pop }} loop"));
}

/// Setting type over a Unicode CMap copies the composite font for every string: the copy is
/// charged by the font's size, so a font with a huge number of keys shown in a loop runs out of
/// the operation budget.
#[test]
fn unicode_type_in_a_huge_font_in_a_loop_runs_out_of_the_budget() {
    super::tests::runs_out_of_budget(
        "/Ryumin-Light-UniJIS-UCS2-H findfont dup length 200000 add dict copy dup begin 0 1 199999 { dup def } for end\n\
         /Huge exch definefont 20 scalefont setfont { <0041> stringwidth pop pop } loop",
    );
}

/// A `beginbfrange` destination array that holds itself is read without recursing into it (an
/// array element that is an array maps nothing), so showing its code is no crash.
#[test]
fn a_bfrange_array_holding_itself_is_no_crash() {
    let body = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Self-H def\n\
                1 begincodespacerange <00> <ff> endcodespacerange\n\
                /a 1 array def a 0 a put 1 beginbfrange <00> <00> a endbfrange\n\
                endcmap CMapName currentdict /CMap defineresource pop end end\n\
                /S /Self-H [/Helvetica] composefont 20 scalefont setfont 10 20 moveto <00> show 0 0 10 10 rectfill";
    let r = super::tests::read(body);
    assert_eq!(paths(&r).len(), 1, "{:?}", r.warnings);
}

/// Drawing a glyph of a FontSet's CIDFont counts the charstring bytes it enters, as Type 1
/// glyphs do, so glyphs that run long (nested subroutines) are paid for by the `show` that
/// draws them, not a flat amount.
#[test]
fn cff_glyphs_count_the_charstrings_they_run() {
    let cff = super::cid::Cff::new(std::rc::Rc::from(cid_cff()), 0);
    assert!(cff.glyph(1).is_some());
    assert!(cff.take_work() > 0);
    assert_eq!(cff.take_work(), 0);
}

/// `usecmap` copies the parent's mappings into new arrays: the copies count against the memory
/// budget, so keeping the CMaps made from a large one in a loop stops with an error instead of
/// growing without bound.
#[test]
fn usecmap_copies_count_against_the_memory_budget() {
    let r = import(&super::tests::eps(
        "0 0 10 10 rectfill /CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
         1 begincodespacerange <0000> <ffff> endcodespacerange\n\
         0 1 599 { pop 100 begincidrange 0 1 99 { pop <0000> <0001> 0 } for endcidrange } for\n\
         endcmap /Big currentdict /CMap defineresource pop end end\n\
         /CIDInit /ProcSet findresource begin { 12 dict begin /Big usecmap currentdict end } loop",
    ))
    .unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("too much memory")), "{:?}", r.warnings);
}

/// A CMap `/name` the file defines that extends CMap `parent` with `usecmap` and has `mappings`
/// (CMap operators and entries) of its own. It gives no character collection.
fn extending_cmap(name: &str, parent: &str, mappings: &str) -> String {
    format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /{parent} usecmap\n\
         /CMapName /{name} def /CMapType 1 def {mappings}\n\
         endcmap CMapName currentdict /CMap defineresource pop end end\n"
    )
}

/// What an import gives for `<hex>` shown in a CIDFont the file only names, over the CMap `/Own-H`
/// that `cmaps` defines.
fn shown_over(cmaps: &str, hex: &str) -> crate::Imported {
    super::tests::read(&format!("{cmaps}/X /Own-H [/NotInFile] composefont 20 scalefont setfont 10 20 moveto <{hex}> show"))
}

/// A CMap of the file that extends a predefined CMap the file doesn't define (`usecmap`: Adobe
/// Technical Note #5014, chapter 7) reads the codes it has no mapping for by the predefined CMap,
/// with its code lengths and its character collection; its own mappings go first.
#[test]
fn cmaps_over_predefined_cmaps_keep_their_characters() {
    let own = "1 begincidchar <42> 3722 endcidchar";
    type Case = (&'static str, &'static str, &'static str, &'static str, &'static [&'static str]);
    let cases: [Case; _] = [
        // One-byte and two-byte codes, and B as CID 3722 of Adobe-Japan1 (本).
        ("90msp-RKSJ-H", own, "93fa4142", "日A本", &[]),
        // Without a mapping of its own.
        ("GB-EUC-H", "", "d6d041", "中A", &[]),
        // VectorCraft has no CIDs for GBT-H, but its character collection reads the CMap's own.
        ("GBT-H", "1 begincidchar <2121> 4559 endcidchar", "2121", "中", &[]),
        ("ETen-B5-H", "", "a4a4", "中", &[]),
        ("KSCms-UHC-H", "", "c7d1", "한", &[]),
        ("H", "", "467c", "日", &[]),
        // Read with the nearest CMap VectorCraft carries.
        ("78-RKSJ-H", "", "93fa", "日", &[super::text::NEAR_CMAP]),
        ("78-RKSJ-H", own, "42", "本", &[]),
        ("GB-H", "", "5650", "中", &[]),
        // Unicode CMaps in UTF-16, with a surrogate pair, UTF-8 and UTF-32.
        ("UniJIS-UTF16-H", "", "65e50041d842dfb7", "日A𠮷", &[]),
        ("UniJIS-UTF16-H", "", "2329", "\u{2329}", &[]),
        ("UniJIS-UTF16-H", "1 begincidchar <0042> 3722 endcidchar", "00410042", "A本", &[]),
        ("UniJIS-UTF8-H", "", "e697a541", "日A", &[]),
        ("UniGB-UTF32-H", "", "00004e2d", "中", &[]),
        ("UniJIS2004-UTF16-H", "", "65e5", "日", &[]),
    ];
    for (parent, mappings, hex, want, warnings) in cases {
        let r = shown_over(&extending_cmap("Own-H", parent, mappings), hex);
        assert_eq!(plain_texts(&r), [want], "{parent}: {:?}", r.warnings);
        assert_eq!(super::tests::program_warnings(&r.warnings).as_slice(), warnings, "{parent}: {:?}", r.warnings);
        assert!(!texts(&r)[0].vertical, "{parent}");
    }
}

/// A CMap that gives Adobe-Identity leaves the character collection of a CIDFont the file only names
/// to the CIDFont's name, and to the predefined CMap it extends when the name tells none. A CMap that
/// gives no collection has that of the predefined CMap.
#[test]
fn cmaps_over_predefined_cmaps_with_adobe_identity_take_the_collection_of_the_cidfont() {
    let info = format!("/CIDSystemInfo {} def", system_info("Identity"));
    // CID 4559 is 中 in Adobe-GB1, the collection of STSong-Light, and CID 3284 is 日 in Adobe-Japan1.
    let cases = [(info.as_str(), "STSong-Light", 4559, "中"), (&info, "NotInFile", 3284, "日"), ("", "STSong-Light", 3284, "日")];
    for (info, font, cid, want) in cases {
        let cmap = extending_cmap("Own-H", "90ms-RKSJ-H", &format!("{info} 1 begincidchar <42> {cid} endcidchar"));
        let r = super::tests::read(&format!("{cmap}/X /Own-H [/{font}] composefont 20 scalefont setfont 10 20 moveto (B) show"));
        assert_eq!(plain_texts(&r), [want], "{info} {font}: {:?}", r.warnings);
        assert!(super::tests::program_warnings(&r.warnings).is_empty(), "{info} {font}: {:?}", r.warnings);
    }
}

/// The codes a CMap takes from a Unicode CMap are the characters, also in a CIDFont the file only
/// names whose own character collection has no CID to Unicode CMap. A CID the CMap maps itself has no
/// character there.
#[test]
fn cmaps_over_unicode_cmaps_keep_their_characters_in_any_collection() {
    let font = "/Own << /CIDFontName /Own /CIDFontType 0 /FontType 9 /FontMatrix [0.001 0 0 0.001 0 0]\n\
                /CIDSystemInfo << /Registry (Test) /Ordering (Shapes) /Supplement 0 >> >> /CIDFont defineresource pop\n";
    let cases: [(&str, &str, &[&str]); 2] = [("65e50041", "日A", &[]), ("65e50042", "日", &[super::text::MISSING_CID_FONT])];
    for (hex, want, warnings) in cases {
        let cmap = extending_cmap("Own-H", "UniJIS-UTF16-H", "1 begincidchar <0042> 3722 endcidchar");
        let r = super::tests::read(&format!("{cmap}{font}/X /Own-H [/Own] composefont 20 scalefont setfont 10 20 moveto <{hex}> show"));
        assert_eq!(plain_texts(&r), [want], "{hex}: {:?}", r.warnings);
        assert_eq!(super::tests::program_warnings(&r.warnings).as_slice(), warnings, "{hex}: {:?}", r.warnings);
    }
}

/// A CMap over a CMap of the file that extends a predefined one reads its codes through both, the
/// nearest mapping first. A CMap that has the name of the predefined CMap it extends takes the
/// predefined one's mappings, and one of that name after it takes those of the first.
#[test]
fn cmaps_over_predefined_cmaps_nest() {
    let middle = extending_cmap("Middle-H", "90msp-RKSJ-H", "2 begincidchar <42> 34 <43> 3284 endcidchar");
    let r = shown_over(&(middle + &extending_cmap("Own-H", "Middle-H", "1 begincidchar <42> 3722 endcidchar")), "41424393fa");
    assert_eq!(plain_texts(&r), ["A本日日"], "{:?}", r.warnings);
    let named = |mappings: &str| extending_cmap("90msp-RKSJ-H", "90msp-RKSJ-H", mappings);
    let first = named("1 begincidchar <42> 3722 endcidchar");
    let second = named("1 begincidchar <43> 3284 endcidchar");
    for (cmaps, want) in [(first.clone(), "日A本C"), (first + &second, "日A本日")] {
        let r = shown_over(&(cmaps + &extending_cmap("Own-H", "90msp-RKSJ-H", "")), "93fa414243");
        assert_eq!(plain_texts(&r), [want], "{:?}", r.warnings);
    }
}

/// Type over a CMap that extends a vertical predefined CMap runs down a column, as does type over
/// one that extends a horizontal CMap and has `WMode` 1; the CMap's own `WMode` goes first.
#[test]
fn cmaps_over_vertical_predefined_cmaps_set_vertical_type() {
    let cases = [("90msp-RKSJ-V", "", true), ("90msp-RKSJ-H", "/WMode 1 def", true), ("90msp-RKSJ-V", "/WMode 0 def", false)];
    for (parent, mappings, vertical) in cases {
        let r = shown_over(&extending_cmap("Own-H", parent, mappings), "93fa8141");
        assert_eq!(plain_texts(&r), ["日、"], "{parent} {mappings}: {:?}", r.warnings);
        assert_eq!(texts(&r)[0].vertical, vertical, "{parent} {mappings}");
    }
}

/// In a CIDFont the file carries, the codes of a predefined CMap that a CMap extends draw the glyphs
/// of their CIDs: 0x20 and 0x21 are CIDs 1 and 2 in 90msp-RKSJ-H, and the codes below 0x20 take the
/// notdef CID 1 unless the CMap has a notdef mapping of its own.
#[test]
fn cmaps_over_predefined_cmaps_draw_the_glyphs_a_cidfont_carries() {
    let font = |parent: &str, mappings: &str| {
        let cid_font = String::from_utf8(cid_font(true)).unwrap();
        format!("{cid_font}{}/T /Own-H [/TestCID] composefont 50 scalefont setfont", extending_cmap("Own-H", parent, mappings))
    };
    let r = super::tests::read(&format!("{} 10 20 moveto <2021> show", font("90msp-RKSJ-H", "")));
    let p = paths(&r);
    assert_eq!(p.len(), 2, "{p:?} {:?}", r.warnings);
    assert!((p[1].x0 - 40.0).abs() < 0.01 && (p[1].height() - 20.0).abs() < 0.01, "{p:?}");
    let width = |set: &str, hex: &str, w: f64| check(&format!("{set} <{hex}> stringwidth pop {w} sub abs 0.01 lt"));
    width(&font("90msp-RKSJ-H", ""), "01", 30.0);
    width(&font("90msp-RKSJ-H", "1 beginnotdefrange <00> <1f> 2 endnotdefrange"), "01", 25.0);
    // A missing glyph in font 1 takes the predefined CMap's notdef CID 1 of font 0.
    let two = "/T /Own-H [/TestCID /TestCID] composefont 50 scalefont setfont";
    width(&format!("{} {two}", font("90msp-RKSJ-H", "1 usefont 1 begincidchar <01> 9 endcidchar")), "01", 30.0);
    // VectorCraft has no CIDs for GBT-H: three codes of two bytes, each CID 0, with a warning.
    let gbt = font("GBT-H", "1 begincidchar <2121> 1 endcidchar");
    let r = super::tests::read(&format!("{gbt} 10 20 moveto <2122212221222121> show"));
    assert_eq!(super::tests::program_warnings(&r.warnings), [super::text::UNMAPPED_CMAP], "{:?}", r.warnings);
    let p = paths(&r);
    assert_eq!(p.len(), 1, "{p:?}");
    assert!((p[0].x0 - 90.0).abs() < 0.01, "{p:?}");
    let r = super::tests::read(&format!("{gbt} 10 20 moveto <2121> show"));
    assert!(super::tests::program_warnings(&r.warnings).is_empty(), "{:?}", r.warnings);
    // Also where a notdef mapping of the CMap gives the code a CID.
    let r = super::tests::read(&format!("{} 10 20 moveto <2122> show", font("GBT-H", "1 beginnotdefrange <2121> <217e> 1 endnotdefrange")));
    assert_eq!(super::tests::program_warnings(&r.warnings), [super::text::UNMAPPED_CMAP], "{:?}", r.warnings);
    assert_eq!(paths(&r).len(), 1, "{:?}", r.warnings);
    // 78-RKSJ-H is read by 90ms-RKSJ-H, which has other forms of some characters: a warning where
    // the font's own glyphs are drawn, but not for a code the CMap maps itself. The glyph of 41 is
    // the empty CID 0, so a square is drawn too.
    let near = font("78-RKSJ-H", "1 begincidchar <42> 1 endcidchar");
    for (hex, warnings) in [("41", vec![super::text::NEAR_CMAP]), ("42", vec![])] {
        let r = super::tests::read(&format!("{near} 0 0 5 5 rectfill 10 20 moveto <{hex}> show"));
        assert_eq!(super::tests::program_warnings(&r.warnings), warnings, "{hex}: {:?}", r.warnings);
    }
    // An unknown CMap is an error, as it is elsewhere.
    check("/CIDInit /ProcSet findresource begin 12 dict begin begincmap { /Nowhere-H usecmap } stopped endcmap end end");
}

/// A Type 42 font `/Plain42` with `I` at code 0 and `.notdef` at other codes, from Source Sans 3.
fn plain_type42() -> String {
    let (i, _) = glyph('I');
    format!(
        "10 dict begin /FontName /Plain42 def /FontType 42 def /FontMatrix [1 0 0 1 0 0] def /FontBBox [0 0 1 1] def /PaintType 0 def\n\
         /Encoding 256 array def 0 1 255 {{ Encoding exch /.notdef put }} for Encoding 0 /I put\n\
         /CharStrings 2 dict def CharStrings begin /.notdef 0 def /I {i} def end\n\
         /sfnts [\n{}] def FontName currentdict end definefont pop\n",
        sfnts()
    )
}

/// Every time a character's glyph is read from a Type 2 CIDFont, its data and its outline count
/// against the operation budget once: where only its presence decides whether the notdef mapping's
/// font is used, and where it is measured. Over a base font for notdefs the glyph is read twice;
/// over a CIDFont the file only names, whose type is looked at first, three times.
#[test]
fn glyphs_read_for_a_notdef_mapping_count_against_the_budget() {
    let gid = glyph('@').0;
    let outline = super::type42::glyph(FONT, gid).unwrap().0.elements().len() as u64 + 16;
    let read = super::type42::glyph_ops(FONT, gid, u64::MAX) + outline;
    let fonts = cid2_font(&format!("<0000{gid:04x}>")) + &plain_type42();
    let named = format!("[ {} {} ]", system_info("Identity"), system_info("Japan1"));
    for (info, notdef_font, notdef, reads) in [("[null null]", "Plain42", 1, 2), (named.as_str(), "NotInFile", 3284, 3)] {
        let mappings = format!("1 begincidchar <00> 1 endcidchar 1 usefont 1 beginnotdefrange <00> <ff> {notdef} endnotdefrange");
        let set = format!("{fonts}{}/X /Coded-H [/TestCID2 /{notdef_font}] composefont 50 scalefont setfont", coded_cmap(info, &mappings));
        let cost = |n: usize| super::tests_strings::cost(&format!("{set} {n} string"), Op::StringWidth);
        // What 100 characters more cost.
        let more = cost(200) - cost(100);
        assert!(more >= 100 * reads * read, "{notdef_font}: {more}, {read} for each glyph read");
        assert!(more < 100 * (reads + 1) * read, "{notdef_font}: {more}, {read} for each glyph read");
    }
}

/// A notdef mapping can select a base font for an unmapped code or a missing CID glyph.
#[test]
fn notdef_mappings_can_select_base_fonts() {
    let primary = cid_font_in_a_directory(false);
    let base = plain_type42();
    let cmap = coded_cmap("[null null]", "2 begincidchar <42> 9 <43> 1 endcidchar 1 usefont 1 beginnotdefrange <41> <43> 1 endnotdefrange");
    check(&format!(
        "{primary}{base}{cmap}/Plain42 50 selectfont <01> stringwidth pop /notdefWidth exch def\n\
         <00> stringwidth pop notdefWidth sub abs 0.01 gt\n\
         /X /Coded-H [/TestCID /Plain42] composefont 50 scalefont setfont\n\
         (A) stringwidth pop notdefWidth sub abs 0.01 lt and\n\
         (B) stringwidth pop notdefWidth sub abs 0.01 lt and\n\
         (C) stringwidth pop 30 sub abs 0.01 lt and"
    ));
    for (character, code, extra) in [("B", 66, 7), ("A", 65, 7), ("B", 0, 0)] {
        check(&format!(
            "{primary}{base}{cmap}/X /Coded-H [/TestCID /Plain42] composefont 50 scalefont setfont\n\
             gsave nulldevice 10 20 moveto ({character}) show currentpoint pop\n\
             10 20 moveto 7 0 {code} ({character}) widthshow currentpoint pop sub {extra} add abs 0.01 lt grestore"
        ));
    }
}

/// The glyph names that a CMap gives in a base font found by name set the characters they say, also those that
/// Latin-1 has no code for, and whatever the font's own encoding has at their code. Each moves the point by its
/// width. A name that says no character is left out with a warning.
#[test]
fn named_base_fonts_set_the_characters_of_a_cmaps_glyph_names() {
    let cmap = BF_CMAP.replace("<0010> <0012> <41>", "<0010> <0014> [/Scaron /alpha /eacute /uni2022 /NoSuchGlyph]");
    let set = format!("{cmap}/BF /TestBF-H [/Helvetica /Helvetica] composefont 20 scalefont setfont");
    let shown = |hex: &str| super::tests::read(&format!("{set} 0 0 5 5 rectfill 10 20 moveto <{hex}> show"));
    let r = shown("0010001100120013");
    assert_eq!(plain_texts(&r).concat(), "Šαé•", "{:?}", r.warnings);
    // The group of the glyphs is named by the same characters.
    let names: Vec<_> = all(&r.document).iter().filter(|n| matches!(n.kind, NodeKind::Group { .. })).map(|n| n.name.clone()).collect();
    assert_eq!(names, [Some("Šαé•".to_string())]);
    assert_eq!(super::tests::program_warnings(&r.warnings), [""; 0]);
    let r = shown("0014");
    assert!(texts(&r).is_empty(), "{:?}", plain_texts(&r));
    assert_eq!(super::tests::program_warnings(&r.warnings), [super::text::NO_NOTDEF]);
    check(&format!("{set} <0010> stringwidth pop 1 gt"));
    for op in ["show", "false charpath"] {
        check(&format!("gsave nulldevice {set} 10 20 moveto <0010> {op} currentpoint pop 10 sub <0010> stringwidth pop sub grestore abs 0.01 lt"));
    }
}

/// A named base font warns and leaves the point in place when asked for its notdef glyph.
#[test]
fn named_base_fonts_warn_and_skip_notdef_glyphs() {
    let primary = cid_font_in_a_directory(false);
    let cmap = coded_cmap("[null null]", "1 begincidchar <41> 9 endcidchar 1 usefont 1 beginnotdefchar <41> 1 endnotdefchar");
    for glyph in ["A", ".notdef"] {
        let r = super::tests::read(&format!(
            "{primary}{cmap}/Helvetica findfont dup length dict copy\n\
             dup /Encoding 256 array 0 1 255 {{ 2 copy /.notdef put pop }} for dup 0 /{glyph} put put\n\
             /Fallback exch definefont pop\n\
             /X /Coded-H [/TestCID /Fallback] composefont 50 scalefont setfont 10 20 moveto (A) show\n\
             currentpoint 20 eq exch 10 eq and {{ 0 0 10 10 rectfill }} if"
        ));
        assert!(texts(&r).is_empty(), "{glyph}: {:?}", plain_texts(&r));
        assert_eq!(paths(&r).len(), 1, "{glyph}: {:?}", r.warnings);
        assert_eq!(super::tests::program_warnings(&r.warnings), [super::text::NO_NOTDEF], "{glyph}: {:?}", r.warnings);
    }
}

/// Type 3 notdef fallbacks give BuildChar the encoded code and BuildGlyph the name /.notdef.
/// With only BuildChar and no encoded notdef, the glyph is skipped and the point stays in place.
#[test]
fn notdef_mappings_use_type3_build_procedures() {
    let primary = cid_font_in_a_directory(false);
    let cmap = coded_cmap("[null null]", "1 begincidchar <41> 9 endcidchar 1 usefont 1 beginnotdefrange <41> <42> 1 endnotdefrange");
    let cases = [("BuildChar", "0", "", true), ("BuildChar", "7", "Encoding 7 /.notdef put", false), ("BuildGlyph", "/.notdef", "", false)];
    for (builder, arg, encoding, skipped) in cases {
        let after_show = if skipped { "currentpoint 20 eq exch 10 eq and { 0 0 10 10 rectfill } if" } else { "" };
        for code in ["A", "B"] {
            let r = super::tests::read(&format!(
                "{primary}{cmap}10 dict begin /FontName /Fallback def /FontType 3 def\n\
                 /FontMatrix [0.001 0 0 0.001 0 0] def /FontBBox [0 0 500 700] def\n\
                 /Encoding 256 array def 0 1 255 {{ Encoding exch /A put }} for {encoding}\n\
                 /{builder} {{ exch pop {arg} eq {{ 600 0 setcharwidth 0 0 500 700 rectfill }} if }} def\n\
                 FontName currentdict end definefont pop\n\
                 /X /Coded-H [/TestCID /Fallback] composefont 50 scalefont setfont 10 20 moveto ({code}) show\n\
                 {after_show}"
            ));
            let p = paths(&r);
            assert_eq!(p.len(), 1, "{builder} {arg} ({code}): {:?}", r.warnings);
            assert!(texts(&r).is_empty(), "{builder} {arg} ({code}): {:?}", plain_texts(&r));
            let warnings = super::tests::program_warnings(&r.warnings);
            if skipped {
                assert!((p[0].width() - 10.0).abs() < 0.01, "{p:?}");
                assert_eq!(warnings, [super::text::NO_NOTDEF], "{builder} {arg} ({code}): {:?}", r.warnings);
            } else {
                assert!(warnings.is_empty(), "{builder} {arg} ({code}): {:?}", r.warnings);
            }
        }
    }
}

/// A missing glyph takes its notdef descendant's outline, width and matrix.
#[test]
fn notdef_glyphs_use_the_selected_descendants_metrics() {
    let primary = String::from_utf8(cid_font(true)).unwrap();
    let fallback = cid_font_in_a_directory(false)
        .replace("/TestCID", "/FallbackCID")
        .replace("/FontMatrix [1 0 0 1 0 0] def", "/FontMatrix [2 0 0 0.5 0 0] def");
    let cmap = coded_cmap(
        "[null null]",
        "3 begincidchar <41> 9 <42> 9 <43> 9 endcidchar \
         1 usefont 1 beginnotdefchar <41> 1 endnotdefchar 1 beginnotdefrange <43> <44> 9 endnotdefrange \
         2 usefont 1 beginnotdefchar <42> 1 endnotdefchar",
    );
    let set = format!("{primary}{fallback}{cmap}/X /Coded-H [/TestCID /FallbackCID] composefont 50 scalefont setfont");
    check(&format!("{set} (A) stringwidth pop 60 sub abs 0.01 lt (B) stringwidth pop 25 sub abs 0.01 lt and"));
    check(&format!("{set} (C) stringwidth pop 50 sub abs 0.01 lt (D) stringwidth pop 50 sub abs 0.01 lt and"));
    check(&format!("{set} {{pop 60 sub abs 0.01 lt exch 65 eq and currentfont /CIDFontName get /FallbackCID eq and}} (A) cshow"));
    for op in ["(A) show", "(A) false charpath fill", "{pop pop (A) show} (A) cshow"] {
        let r = super::tests::read(&format!("{set} 10 20 moveto {op}"));
        let p = paths(&r);
        assert_eq!(p.len(), 1, "{op}: {:?}", r.warnings);
        assert!((p[0].width() - 40.0).abs() < 0.01 && (p[0].height() - 12.5).abs() < 0.01, "{op}: {p:?}");
    }
    let vertical = set.replace("/WMode 0 def", "/WMode 1 def");
    check(&format!("{vertical} (A) stringwidth 25 add abs 0.01 lt exch abs 0.01 lt and"));
}

/// A named fallback descendant interprets its own notdef CID in its character collection.
#[test]
fn notdef_glyphs_take_the_characters_of_the_selected_descendant() {
    let cmap = coded_cmap(
        &format!("[ {} {} ]", system_info("Identity"), system_info("Japan1")),
        "2 begincidchar <41> 9 <42> 1 endcidchar 1 usefont 1 beginnotdefrange <41> <42> 3284 endnotdefrange",
    );
    let primary = String::from_utf8(cid_font(true)).unwrap();
    let set = format!("{primary}{cmap}/X /Coded-H [/TestCID /NotInFile] composefont 20 scalefont setfont");
    let r = super::tests::read(&format!("{set} 10 20 moveto (AB) show"));
    assert_eq!(plain_texts(&r), ["日"], "{:?}", r.warnings);
    assert_eq!(paths(&r).len(), 1);
    let r = super::tests::read(&format!("{set} 10 20 moveto {{pop pop (A) show}} (A) cshow"));
    assert_eq!(plain_texts(&r), ["日"], "{:?}", r.warnings);
    check(&format!("gsave nulldevice {set} 10 20 moveto (A) false charpath currentpoint pop 10 sub (A) stringwidth pop sub grestore abs 0.01 lt"));
}

/// Text from a notdef descendant keeps the warning for a Unicode stand-in.
#[test]
fn unicode_cmap_stand_ins_warn_for_notdef_text() {
    let primary = String::from_utf8(cid_font(true)).unwrap();
    let mappings =
        format!("/CIDSystemInfo [ {} {} ] def 1 usefont 1 beginnotdefchar <65e5> 3722 endnotdefchar", system_info("Identity"), system_info("Japan1"));
    let cmap = extending_cmap("Own-H", "UniJIS2004-UTF16-H", &mappings);
    let set = format!("{primary}{cmap}/X /Own-H [/TestCID /NotInFile] composefont 20 scalefont setfont");
    let r = super::tests::read(&format!("{set} 10 20 moveto <65e5> show"));
    assert_eq!(plain_texts(&r), ["本"], "{:?}", r.warnings);
    assert_eq!(super::tests::program_warnings(&r.warnings), [super::text::NEAR_CMAP], "{:?}", r.warnings);
}

/// A code missing from an approximate parent warns unless the child maps it.
#[test]
fn approximate_predefined_cmap_misses_warn() {
    let cid_font = String::from_utf8(cid_font(true)).unwrap();
    let cases = [
        ("78-RKSJ-H", "", vec![super::text::UNMAPPED_CMAP]),
        ("78-RKSJ-H", "1 begincidchar <8540> 1 endcidchar", vec![]),
        ("90ms-RKSJ-H", "", vec![]),
    ];
    for (parent, own, warnings) in cases {
        let cmap = extending_cmap("Own-H", parent, own);
        let set = format!("{cid_font}{cmap}/X /Own-H [/TestCID] composefont 50 scalefont setfont");
        let r = super::tests::read(&format!("{set} 0 0 5 5 rectfill 10 20 moveto <8540> show"));
        assert_eq!(super::tests::program_warnings(&r.warnings), warnings, "{parent} {own}: {:?}", r.warnings);
    }
}

/// The fonts whose type may differ from the file's: what sets each, a code of it in hexadecimal, that
/// code's last byte, and the warning when the document has the character. They are a CIDFont the file
/// only names directly over a CMap read by a stand-in and over a CMap that extends it, and a CIDFont
/// the file carries over CMaps that extend the same one and one whose CIDs VectorCraft doesn't have.
fn unsure_fonts() -> [(String, &'static str, &'static str, &'static str); 4] {
    let near = extending_cmap("Own-H", "78-RKSJ-H", "");
    let unmapped = extending_cmap("Own-H", "GBT-H", "");
    let carried = String::from_utf8(cid_font(true)).unwrap();
    let set = "composefont 20 scalefont setfont 0 0 5 5 rectfill 10 20 moveto";
    [
        (format!("/X /78-RKSJ-H [/Ryumin-Light] {set}"), "93fa", "fa", super::text::NEAR_CMAP),
        (format!("{near}/X /Own-H [/NotInFile] {set}"), "93fa", "fa", super::text::NEAR_CMAP),
        (format!("{carried}{near}/X /Own-H [/TestCID] {set}"), "41", "41", super::text::NEAR_CMAP),
        (format!("{carried}{unmapped}/X /Own-H [/TestCID] {set}"), "2122", "22", super::text::UNMAPPED_CMAP),
    ]
}

/// Characters that may differ from the file's give their own warning once the document has them:
/// shown, also in `cshow` or after they are measured, or as outlines that are painted, clip or are
/// given to the program.
#[test]
fn characters_in_a_cmap_vectorcraft_lacks_warn_when_the_document_has_them() {
    for (set, hex, last, warning) in unsure_fonts() {
        for used in [
            format!("<{hex}> show"),
            format!("<{hex}> stringwidth pop pop <{hex}> show"),
            format!("{{pop pop pop <{last}> show}} <{hex}> cshow"),
            format!("<{hex}> false charpath fill"),
            format!("<{hex}> false charpath stroke"),
            format!("<{hex}> false charpath strokepath fill"),
            format!("gsave <{hex}> false charpath clip newpath 0 0 90 90 rectfill grestore"),
            format!("gsave <{hex}> false charpath clip clippath initclip fill grestore"),
            // A clip to a path with an open subpath, repeated with nothing drawn in it, is a path that
            // nothing paints.
            format!("gsave newpath 0 0 moveto 5 5 lineto 10 20 moveto <{hex}> false charpath clip clip grestore"),
            // The second clip covers the page, so it isn't kept.
            format!(
                "gsave newpath -10 -10 moveto 200 200 lineto 10 20 moveto <{hex}> false charpath clip clippath initclip clip \
                 newpath 0 0 90 90 rectfill grestore"
            ),
            format!("{{0 0 90 90 setbbox 10 20 moveto <{hex}> false charpath}} ufill"),
            format!("<{hex}> false charpath {{pop pop}} {{pop pop}} {{pop pop pop pop pop pop}} {{}} pathforall newpath"),
            format!("<{hex}> false charpath false upath pop newpath"),
            format!("gsave nulldevice 10 20 moveto <{hex}> false charpath false upath grestore ufill"),
        ] {
            let r = super::tests::read(&format!("{set} {used}"));
            assert_eq!(super::tests::program_warnings(&r.warnings), [warning], "{used}: {:?}", r.warnings);
        }
    }
}

/// The same characters only measured, by `stringwidth`, by `cshow`, by the bounds of their outlines,
/// on the null device or in the colorant `None`, which paints nothing, give a warning that is not a
/// loss. A CMap VectorCraft has gives none.
#[test]
fn characters_in_a_cmap_vectorcraft_lacks_are_no_loss_when_only_measured() {
    let measured = |hex: &str| {
        [
            format!("<{hex}> stringwidth pop pop"),
            format!("{{pop pop pop}} <{hex}> cshow"),
            format!("<{hex}> false charpath pathbbox pop pop pop pop newpath"),
            format!("<{hex}> false charpath newpath 5 5 moveto 9 9 lineto stroke"),
            format!("gsave <{hex}> false charpath grestore fill"),
            format!("gsave <{hex}> false charpath clip grestore"),
            format!("gsave nulldevice 10 20 moveto <{hex}> show grestore"),
            format!("gsave nulldevice 10 20 moveto <{hex}> false charpath clip fill grestore"),
            format!("[/Separation /None /DeviceGray {{}}] setcolorspace <{hex}> show"),
            format!("[/Separation /None /DeviceGray {{}}] setcolorspace <{hex}> false charpath fill"),
            format!("[/Separation /None /DeviceGray {{}}] setcolorspace <{hex}> false charpath stroke"),
        ]
    };
    for (set, hex, _, _) in unsure_fonts() {
        // A repeated clip to outlines that are all closed is no path that nothing paints. The empty glyph
        // of the font the file carries leaves the current point, an open subpath.
        let closed = (hex == "93fa").then(|| format!("gsave <{hex}> false charpath clip clip grestore"));
        for used in measured(hex).into_iter().chain(closed) {
            let r = super::tests::read(&format!("{set} {used}"));
            assert_eq!(super::tests::program_warnings(&r.warnings), [super::text::UNSHOWN_CMAP], "{used}: {:?}", r.warnings);
        }
    }
    for used in measured("93fa") {
        let r = super::tests::read(&format!("/X /90ms-RKSJ-H [/Ryumin-Light] composefont 20 scalefont setfont 0 0 5 5 rectfill 10 20 moveto {used}"));
        assert_eq!(super::tests::program_warnings(&r.warnings), Vec::<&String>::new(), "{used}: {:?}", r.warnings);
    }
}

/// Two clips to the same outline of characters warn for the characters of both once art is drawn in
/// them, or once they are a path that nothing paints, which only a path with an open subpath is.
#[test]
fn a_repeated_glyph_clip_warns_for_the_characters_of_both() {
    use super::text::{NEAR_CMAP, UNMAPPED_CMAP, UNSHOWN_CMAP};
    // The same character of one font, over a CMap VectorCraft has and over one read by a stand-in.
    let clip = |cmap: &str, font: &str, hex: &str| {
        format!("/X /{cmap} [/{font}] composefont 20 scalefont setfont newpath 10 20 moveto <{hex}> false charpath clip")
    };
    let (exact, near) = (clip("90ms-RKSJ-H", "Ryumin-Light", "93fa"), clip("78-RKSJ-H", "Ryumin-Light", "93fa"));
    // The empty glyph of a font the file carries, over CMaps that give each of the two warnings.
    let carried = String::from_utf8(cid_font(true)).unwrap();
    let cmaps = format!("{carried}{}{}", extending_cmap("Near-H", "78-RKSJ-H", ""), extending_cmap("Unmapped-H", "GBT-H", ""));
    let (first, second) = (clip("Near-H", "TestCID", "41"), clip("Unmapped-H", "TestCID", "2122"));
    let drawn = "newpath 0 0 90 90 rectfill";
    let open = |clip: &str| clip.replacen("newpath", "newpath 0 0 moveto 5 5 lineto", 1);
    let cases: [(String, &[&str]); 7] = [
        (format!("gsave {exact} {near} {drawn} grestore"), &[NEAR_CMAP]),
        (format!("gsave {exact} {near} grestore"), &[UNSHOWN_CMAP]),
        (format!("gsave {near} {exact} grestore"), &[UNSHOWN_CMAP]),
        (format!("gsave {} {} grestore", open(&exact), open(&near)), &[NEAR_CMAP]),
        (format!("gsave {} {} grestore", open(&near), open(&exact)), &[NEAR_CMAP]),
        (format!("{cmaps} gsave {first} {second} {drawn} grestore"), &[NEAR_CMAP, UNMAPPED_CMAP]),
        // Another clip follows, and nothing is drawn in it.
        (format!("gsave {exact} {near} 0 0 9 9 rectclip grestore"), &[UNSHOWN_CMAP]),
    ];
    for (body, warnings) in cases {
        let r = super::tests::read(&format!("0 0 5 5 rectfill {body}"));
        assert_eq!(super::tests::program_warnings(&r.warnings), warnings, "{body}: {:?}", r.warnings);
    }
}

/// A glyph clip nested too deep to be kept warns of the character differences at once. On the null device nothing is
/// drawn in it, so it doesn't.
#[test]
fn a_glyph_clip_past_the_nesting_limit_warns() {
    let set = "/X /78-RKSJ-H [/Ryumin-Light] composefont 20 scalefont setfont 0 0 5 5 rectfill";
    let deep = vectorcraft_doc::clipnest::deep_clips();
    for (device, warnings) in [("", vec![deep.as_str(), super::text::NEAR_CMAP]), ("nulldevice", vec![super::text::UNSHOWN_CMAP])] {
        let r = super::tests::read(&format!(
            "{set} gsave {device} {} {{0 0 50 50 rectclip}} repeat 10 20 moveto <93fa> false charpath clip newpath 0 0 90 90 rectfill grestore",
            vectorcraft_doc::clipnest::MAX_NEST
        ));
        assert_eq!(super::tests::program_warnings(&r.warnings), warnings, "{device}: {:?}", r.warnings);
    }
}

/// On the null device a clip nested too deep to be kept warns when the program reads the clip, whose bounds leave it
/// out, and its character differences when it uses the path read. A clip that is no longer in force doesn't warn.
#[test]
fn a_clip_past_the_nesting_limit_on_the_null_device_warns_where_it_is_read() {
    let set = "/X /78-RKSJ-H [/Ryumin-Light] composefont 20 scalefont setfont 0 0 5 5 rectfill";
    let clip = "10 20 moveto <93fa> false charpath clip newpath";
    let bounds = "clippath pathbbox pop pop pop pop newpath";
    let deep = vectorcraft_doc::clipnest::deep_clips();
    let (near, unshown) = (super::text::NEAR_CMAP, super::text::UNSHOWN_CMAP);
    let cases: [(String, &[&str]); 7] = [
        (format!("{clip} {bounds}"), &[&deep, unshown]),
        (format!("{clip} clippath false upath pop newpath"), &[&deep, near]),
        (format!("{clip} clipsave initclip cliprestore {bounds}"), &[&deep, unshown]),
        (format!("{clip} gsave initclip grestore {bounds}"), &[&deep, unshown]),
        (format!("{clip} initclip {bounds}"), &[unshown]),
        (format!("clipsave {clip} cliprestore {bounds}"), &[unshown]),
        (format!("gsave {clip} grestore {bounds}"), &[unshown]),
    ];
    for (body, warnings) in cases {
        let r = super::tests::read(&format!(
            "{set} gsave nulldevice {} {{0 0 50 50 rectclip}} repeat {body} grestore",
            vectorcraft_doc::clipnest::MAX_NEST
        ));
        assert_eq!(super::tests::program_warnings(&r.warnings), warnings, "{body}: {:?}", r.warnings);
    }
}

/// Discarded glyph clips warn about character differences once the clip tracking limit is exceeded.
#[test]
fn discarded_glyph_clips_warn_past_the_tracking_limit() {
    let set = "/X /78-RKSJ-H [/Ryumin-Light] composefont 20 scalefont setfont 0 0 5 5 rectfill 10 20 moveto";
    for (count, warning) in [(4096, super::text::UNSHOWN_CMAP), (5000, super::text::NEAR_CMAP)] {
        // Each restore discards the clip and keeps the glyph outline for the next iteration.
        let r = super::tests::read(&format!("{set} <93fa> false charpath {count} {{ gsave clip grestore }} repeat"));
        assert_eq!(super::tests::program_warnings(&r.warnings), [warning], "{count} clips: {:?}", r.warnings);
    }
}

/// A glyph clip past the tracking limit, made in a pattern's cell that is drawn again and not used,
/// warns when a graphics state object keeps it: the program can still draw in it.
#[test]
fn an_untracked_glyph_clip_kept_from_a_cell_not_used_warns() {
    let font = |size: f64| format!("/X /78-RKSJ-H [/Ryumin-Light] composefont {size} scalefont setfont");
    for (keep, warns) in [("", false), ("userdict /GS gstate put", true)] {
        let r = super::tests::read(&format!(
            "/runs 0 def /P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
             /PaintProc {{ pop userdict /runs runs 1 add put 2 2 8 [2 0 0 -2 0 2] {{<00ffff00>}} image \
             runs 2 eq {{ {} newpath 0 0 moveto <93fa> false charpath clip newpath {keep} stop }} if }} >> def \
             {} 10 20 moveto <93fa> false charpath 4096 {{ gsave clip grestore }} repeat newpath \
             P [20 0 0 20 0 0] makepattern setpattern 0 0 8 8 rectfill P [1 0 0 1 0 0] makepattern setpattern 10 0 8 8 rectfill",
            font(1.0),
            font(20.0)
        ));
        assert_eq!(r.document.patterns.len(), 1, "the second cell isn't used: {:?}", r.warnings);
        assert_eq!(r.warnings.iter().any(|w| w == super::text::NEAR_CMAP), warns, "{keep}: {:?}", r.warnings);
    }
}

/// A mesh pattern paints fills. It paints no stroke and no type set in a font the file only names, so
/// their characters are not in the document.
#[test]
fn characters_a_mesh_pattern_does_not_paint_are_only_measured() {
    let mesh = "<< /PatternType 2 /Shading << /ShadingType 4 /ColorSpace /DeviceRGB \
                /DataSource [0 0 0 1 0 0  0 90 0 0 1 0  0 0 90 0 0 1] >> >> matrix makepattern setpattern";
    let named = "/X /78-RKSJ-H [/Ryumin-Light] composefont 20 scalefont setfont 0 0 5 5 rectfill 10 20 moveto";
    for (set, hex, _, warning) in unsure_fonts() {
        for (used, painted) in [
            (format!("<{hex}> false charpath stroke"), false),
            (format!("{{0 0 90 90 setbbox 10 20 moveto <{hex}> false charpath}} ustroke"), false),
            (format!("<{hex}> false charpath fill"), true),
        ] {
            let r = super::tests::read(&format!("{set} {mesh} {used}"));
            let expected = if painted { warning } else { super::text::UNSHOWN_CMAP };
            assert!(r.warnings.iter().any(|w| w == expected), "{used}: {:?}", r.warnings);
            assert_eq!(r.warnings.iter().any(|w| w == warning), painted, "{used}: {:?}", r.warnings);
        }
    }
    let r = super::tests::read(&format!("{named} {mesh} <93fa> show"));
    assert_eq!(plain_texts(&r), Vec::<String>::new());
    assert_eq!(super::tests::program_warnings(&r.warnings), [super::text::UNSHOWN_CMAP], "{:?}", r.warnings);
}

/// A space that the moves of a show put apart from the other characters is in no text object, so it
/// gives no warning about them.
#[test]
fn a_space_left_out_of_placed_type_is_only_measured() {
    let cmap = extending_cmap("Own-H", "78-RKSJ-H", "1 begincidchar <42> 3722 endcidchar");
    let set = format!("{cmap}/X /Own-H [/NotInFile] composefont 20 scalefont setfont 10 20 moveto");
    for (used, warning) in [("<2042> [5 5] yshow", super::text::UNSHOWN_CMAP), ("<2093fa> [5 5] yshow", super::text::NEAR_CMAP)] {
        let r = super::tests::read(&format!("{set} {used}"));
        assert_eq!(plain_texts(&r).len(), 1, "{used}: {:?}", r.warnings);
        assert_eq!(super::tests::program_warnings(&r.warnings), [warning], "{used}: {:?}", r.warnings);
    }
}

/// A letter shown before `kshow`'s procedure sets the null device is in the document, so it warns that
/// it may differ from the file's. Letters that all go to the null device don't.
#[test]
fn a_letter_shown_before_kshow_sets_the_null_device_warns() {
    let set = "/X /78-RKSJ-H [/Ryumin-Light] composefont 20 scalefont setfont 0 0 5 5 rectfill";
    let show = "10 20 moveto { pop pop 0 6 rmoveto nulldevice } <93fa93fa> kshow";
    let cases = [("", vec!["日"], super::text::NEAR_CMAP), ("nulldevice", vec![], super::text::UNSHOWN_CMAP)];
    for (device, letters, warning) in cases {
        let r = super::tests::read(&format!("{set} {device} {show}"));
        assert_eq!(plain_texts(&r), letters, "{device}: {:?}", r.warnings);
        assert_eq!(super::tests::program_warnings(&r.warnings), [warning], "{device}: {:?}", r.warnings);
    }
}

/// Type left out because it is far off the page isn't in the document, so its characters give no
/// warning that they may differ from the file's.
#[test]
fn type_left_out_far_off_the_page_is_only_measured() {
    let set = "/X /78-RKSJ-H [/Ryumin-Light] composefont 20 scalefont setfont 0 0 5 5 rectfill 0 2000000 translate 10 20 moveto";
    for show in ["<93fa93fa> show", "<93fa93fa> [0 30] yshow"] {
        let r = super::tests::read(&format!("{set} {show}"));
        assert_eq!(plain_texts(&r), Vec::<String>::new(), "{show}");
        let notes: Vec<&String> = r.warnings.iter().filter(|w| [super::text::NEAR_CMAP, super::text::UNSHOWN_CMAP].contains(&w.as_str())).collect();
        assert_eq!(notes, [super::text::UNSHOWN_CMAP], "{show}: {:?}", r.warnings);
    }
}

/// Spaces in a named CIDFont are measured and produce no text objects or outlines.
#[test]
fn spaces_in_a_cmap_vectorcraft_lacks_are_only_measured() {
    let set = "/X /78-RKSJ-H [/Ryumin-Light] composefont 20 scalefont setfont 0 0 5 5 rectfill 10 20 moveto";
    for used in ["<2020> show", "<2020> false charpath stroke", "{pop pop 0 0 3 3 rectfill} <2020> kshow"] {
        let r = super::tests::read(&format!("{set} {used}"));
        assert_eq!(plain_texts(&r), Vec::<String>::new(), "{used}");
        assert_eq!(super::tests::program_warnings(&r.warnings), [super::text::UNSHOWN_CMAP], "{used}: {:?}", r.warnings);
    }
}

/// Showing a code the stand-in CMap leaves out warns of a lost character.
#[test]
fn codes_missing_from_the_stand_in_cmap_warn_when_shown() {
    let set = "/X /78-RKSJ-H [/Ryumin-Light] composefont 20 scalefont setfont 0 0 5 5 rectfill 10 20 moveto";
    for (used, warning) in [("<8540> show", super::text::NEAR_CMAP), ("<8540> stringwidth pop pop", super::text::UNSHOWN_CMAP)] {
        let r = super::tests::read(&format!("{set} {used}"));
        assert_eq!(plain_texts(&r), Vec::<String>::new(), "{used}");
        assert_eq!(super::tests::program_warnings(&r.warnings), [warning], "{used}: {:?}", r.warnings);
    }
}

/// `cshow` over a string whose first code is read by a stand-in CMap (`<93fa>`) and whose second the
/// file's CMap maps itself (`B`): the warning says the document has characters that may differ only
/// when the procedure shows the first.
#[test]
fn cshow_warns_for_the_codes_its_procedure_shows() {
    let cmap = extending_cmap("Own-H", "78-RKSJ-H", "1 begincidchar <42> 3722 endcidchar");
    let set = format!("{cmap}/X /Own-H [/NotInFile] composefont 20 scalefont setfont 0 0 5 5 rectfill 10 20 moveto");
    for (code, shown, text, warning) in [("16#fa", "<fa>", "日", super::text::NEAR_CMAP), ("16#42", "<42>", "本", super::text::UNSHOWN_CMAP)] {
        let r = super::tests::read(&format!("{set} {{pop pop {code} eq {{{shown} show}} if}} <93fa42> cshow"));
        assert_eq!(plain_texts(&r), [text], "{code}: {:?}", r.warnings);
        assert_eq!(super::tests::program_warnings(&r.warnings), [warning], "{code}: {:?}", r.warnings);
    }
}

#[test]
fn show_warns_for_a_space_from_a_stand_in_cmap() {
    let cmap = extending_cmap("Own-H", "78-RKSJ-H", "1 begincidchar <42> 3722 endcidchar");
    let r = shown_over(&cmap, "2042");
    // The half-width space of the character collection is an en space.
    assert_eq!(plain_texts(&r), ["\u{2002}本"]);
    assert_eq!(super::tests::program_warnings(&r.warnings), [super::text::NEAR_CMAP], "{:?}", r.warnings);
}

/// Characters left out because their CMap can't be read or because no font has a glyph for them warn of
/// that where they would show: painted, or in an outline that is painted or clips. Elsewhere the warning
/// says that they are only measured.
#[test]
fn characters_left_out_warn_of_a_loss_only_where_they_show() {
    use super::text::{MISSING_CID_FONT, NO_NOTDEF, UNREAD_CMAP, UNSHOWN_CMAP, UNSHOWN_GLYPHS};
    let set = "composefont 20 scalefont setfont 0 0 5 5 rectfill 10 20 moveto";
    // A Type 0 CIDFont that carries its glyphs, but none for CID 0.
    let carried = cid_font_in_a_directory(true).replace("/GlyphDirectory << 0 <", "/GlyphDirectory << 99 <");
    assert!(carried.contains("<< 99 <"), "{carried}");
    let fonts = [
        (format!("{carried}/X /Identity-H [/TestCID] {set}"), "0009", NO_NOTDEF, UNSHOWN_GLYPHS),
        (format!("/X /GBT-H [/Ryumin-Light] {set}"), "2122", UNREAD_CMAP, UNSHOWN_CMAP),
        (format!("/X /Identity-H [/NotInFile] {set}"), "0041", MISSING_CID_FONT, UNSHOWN_GLYPHS),
        // The CID without a character is beside one that has one.
        (format!("/X /Identity-H [/Ryumin-Light] {set}"), "0022ffff", MISSING_CID_FONT, UNSHOWN_GLYPHS),
        (format!("{}/X /Identity-H [/TestCID2] {set}", cid2_font("<ffffffff>")), "0001", NO_NOTDEF, UNSHOWN_GLYPHS),
    ];
    for (set, hex, left_out, measured) in fonts {
        for (used, warning) in [
            (format!("<{hex}> show"), left_out),
            (format!("<{hex}> stringwidth pop pop <{hex}> show"), left_out),
            (format!("<{hex}> false charpath fill"), left_out),
            (format!("<{hex}> false charpath clip newpath 0 0 90 90 rectfill"), left_out),
            (format!("<{hex}> stringwidth pop pop"), measured),
            (format!("<{hex}> false charpath newpath"), measured),
            (format!("gsave nulldevice 10 20 moveto <{hex}> show grestore"), measured),
            (format!("[/Separation /None /DeviceGray {{}}] setcolorspace <{hex}> show"), measured),
        ] {
            let r = super::tests::read(&format!("{set} {used}"));
            assert_eq!(super::tests::program_warnings(&r.warnings), [warning], "{used}: {:?}", r.warnings);
        }
    }
}

/// The characters a string shows before its `kshow` procedure sets a color that paints nothing are in the
/// document, and those left out warn of a loss. The ones after it stay out.
#[test]
fn type_shows_up_to_where_its_kshow_procedure_sets_a_color_that_paints_nothing() {
    let none = "[/Separation /None /DeviceGray {}] setcolorspace 1 setcolor";
    // CID 34 is A in Adobe-Japan1.
    let set = "/X /Identity-H [/Ryumin-Light] composefont 20 scalefont setfont 10 20 moveto";
    for (hex, texts, warnings) in [("00220022", vec!["A"], vec![]), ("ffffffff", vec![], vec![super::text::MISSING_CID_FONT])] {
        let r = super::tests::read(&format!("0 0 5 5 rectfill {set} {{pop pop {none}}} <{hex}> kshow"));
        assert_eq!(plain_texts(&r), texts, "{hex}: {:?}", r.warnings);
        assert_eq!(super::tests::program_warnings(&r.warnings), warnings, "{hex}");
    }
}

/// When a `kshow` procedure moves the point off the baseline, each character has the color set before it: a CID
/// without a character counts as left out only when that color paints.
#[test]
fn a_cid_without_a_character_is_left_out_only_where_its_color_paints() {
    use super::text::{MISSING_CID_FONT, UNSHOWN_GLYPHS};
    let none = "[/Separation /None /DeviceGray {}] setcolorspace 1 setcolor";
    let set = "/X /Identity-H [/Ryumin-Light] composefont 20 scalefont setfont 10 20 moveto";
    // CID 34 is A in Adobe-Japan1.
    for (hex, color, texts, warning) in
        [("0022ffff", "", vec!["A"], MISSING_CID_FONT), ("0022ffff", none, vec!["A"], UNSHOWN_GLYPHS), ("ffff0022", none, vec![], MISSING_CID_FONT)]
    {
        let r = super::tests::read(&format!("0 0 5 5 rectfill {set} {{pop pop 0 5 rmoveto {color}}} <{hex}> kshow"));
        assert_eq!(plain_texts(&r), texts, "{hex} {color}: {:?}", r.warnings);
        assert_eq!(super::tests::program_warnings(&r.warnings), [warning], "{hex} {color}");
    }
}

/// Spaces and control codes in a CMap that can't be read give no warning.
#[test]
fn spaces_in_a_cmap_that_cannot_be_read_are_not_left_out() {
    let set = "/X /GBT-EUC-H [/Ryumin-Light] composefont 20 scalefont setfont 0 0 5 5 rectfill 10 20 moveto";
    for (hex, warnings) in [("20200d", vec![]), ("2041", vec![super::text::UNREAD_CMAP])] {
        let r = super::tests::read(&format!("{set} <{hex}> show"));
        assert_eq!(super::tests::program_warnings(&r.warnings), warnings, "{hex}");
    }
}

/// Saving over a file asks first when characters or glyphs it shows are left out of the document or may
/// differ in it, also those of an EPS file it places, and not when they were only measured.
#[test]
fn characters_left_out_or_changed_are_a_loss_in_the_document() {
    use super::text::{LOSSES, MISSING_CID_FONT, NEAR_CMAP, NO_NOTDEF, OTHER_OUTLINES, TOO_MANY_TABLES, UNMAPPED_CMAP, UNREAD_CMAP, UNREAD_NAMES};
    let warnings = [MISSING_CID_FONT, NEAR_CMAP, NO_NOTDEF, OTHER_OUTLINES, TOO_MANY_TABLES, UNMAPPED_CMAP, UNREAD_CMAP, UNREAD_NAMES];
    assert_eq!(warnings.len(), LOSSES.len());
    for warning in warnings {
        assert!(crate::is_loss(warning), "{warning}");
        assert!(crate::is_loss(&format!("a placed EPS file: {warning}")), "{warning}, in an EPS file it places");
    }
    for note in [super::text::UNSHOWN_CMAP, super::text::UNSHOWN_GLYPHS] {
        assert!(!crate::is_loss(note), "{note}");
    }
}

/// The CIDs a [`ParentCMap`](super::predefined_cmap::ParentCMap) gives the codes of a predefined
/// CMap: a vertical one's glyph forms, also through its stand-in, those of the UTF-16 form of a
/// Unicode code, and none for a code it doesn't map, for a CMap VectorCraft has no CIDs for, or for
/// bytes that are no character.
#[test]
fn predefined_parents_give_the_cids_of_their_codes() {
    let read = |name: &str| super::predefined_cmap::read_carried(name).map(std::rc::Rc::new);
    let cases = [
        ("90ms-RKSJ-H", 0x8141, 2, Some(634)),
        ("90ms-RKSJ-V", 0x8141, 2, Some(7887)),
        ("78-RKSJ-V", 0x8141, 2, Some(7887)),
        ("90ms-RKSJ-V", 0x93fa, 2, Some(3284)),
        ("90ms-RKSJ-H", 0x0d, 1, Some(231)),
        ("90ms-RKSJ-H", 0x8540, 2, None),
        ("GB-V", 0x5650, 2, Some(4559)),
        // Not a code of GB-H, whose codes are two bytes of 0x21 to 0x7E.
        ("GB-H", 0xd6d0, 2, None),
        ("UniJIS-UTF8-H", 0xe697a5, 3, Some(3284)),
        ("UniJIS-UTF8-H", 0x4142, 2, None),
        ("UniJIS-UTF32-V", 0x3001, 4, Some(7887)),
        ("UniJIS-UTF32-H", 0xd800, 4, None),
        ("UniJISPro-UCS2-HW-V", 0x41, 2, Some(264)),
        ("UniJISPro-UCS2-V", 0x41, 2, Some(34)),
        ("UniHojo-UTF16-H", 0x65e5, 2, None),
        ("GBT-H", 0x2121, 2, None),
    ];
    for (cmap, code, len, cid) in cases {
        let parent = super::predefined_cmap::ParentCMap::new(cmap, read).unwrap();
        assert_eq!(parent.cid(code, len), cid, "{cmap} {code:x}");
    }
    for name in ["Nowhere-H", "Identity-H", "Adobe-Japan1-UCS2"] {
        assert!(super::predefined_cmap::ParentCMap::new(name, read).is_none(), "{name}");
    }
}
