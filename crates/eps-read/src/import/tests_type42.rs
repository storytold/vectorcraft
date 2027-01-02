//! Plain Type 42 fonts (TrueType fonts in PostScript, Adobe Technical Note #5012, "The Type 42
//! Font Format Specification") that carry their TrueType font: each code's character from its
//! glyph name, or from the glyph its `CharStrings` name gives when the name says nothing
//! (`/g12`); its width from the font's own metrics; glyphs that stand for no character drawn
//! from the font's outlines. Spacing from the show operators (PLRM 3rd ed., §5.1.4 and the
//! `ashow`, `widthshow` and `xshow` entries of chapter 8) is kept on live type as tracking. The
//! fonts are written from scratch around the bundled Source Sans 3.

use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider};
use vectorcraft_doc::{NodeKind, TextObject};

use super::tests::{all, bounds, fill, objects, read, stroke};
use super::tests_composite::{FONT, glyph, sfnts, sfnts_of};

/// A program defining Type 42 font `/Plain42` whose `Encoding` gives codes 1 to `names.len()`
/// glyph names `/g1`, `/g2`… mapped through `CharStrings` to the glyph of each of `glyphs`.
pub(super) fn font(glyphs: &[u32]) -> String {
    font_of(&sfnts(), glyphs)
}

/// [`font`] around the TrueType font of `sfnts` strings.
pub(super) fn font_of(sfnts: &str, glyphs: &[u32]) -> String {
    let mut enc = String::new();
    let mut strings = String::new();
    for (i, g) in glyphs.iter().enumerate() {
        enc.push_str(&format!("Encoding {} /g{} put ", i + 1, i + 1));
        strings.push_str(&format!("/g{} {g} def ", i + 1));
    }
    format!(
        "10 dict begin /FontName /Plain42 def /FontType 42 def /FontMatrix [1 0 0 1 0 0] def /FontBBox [0 0 1 1] def /PaintType 0 def\n\
         /Encoding 256 array def 0 1 255 {{ Encoding exch /.notdef put }} for {enc}\n\
         /CharStrings {} dict def CharStrings begin /.notdef 0 def {strings} end\n\
         /sfnts [\n{sfnts}] def FontName currentdict end definefont pop\n",
        glyphs.len() + 1
    )
}

fn texts(r: &crate::Imported) -> Vec<TextObject> {
    all(&r.document)
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Text(t) => Some((**t).clone()),
            _ => None,
        })
        .collect()
}

/// Where each glyph of `t` starts along its baseline (text space).
fn origins(t: &TextObject) -> Vec<f64> {
    vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).glyphs.iter().map(|g| g.origin.x).collect()
}

#[test]
fn glyph_names_that_say_nothing_read_the_fonts_character_map() {
    let (h, _) = glyph('H');
    let (i, _) = glyph('I');
    let r = read(&format!("{}/Plain42 findfont 40 scalefont setfont 10 20 moveto (\\001\\002) show", font(&[h, i])));
    let t = texts(&r);
    assert_eq!(t.len(), 1, "{:?}", all(&r.document));
    assert_eq!(t[0].plain_text(), "HI");
    assert_eq!(t[0].runs[0].style.font_family, "Plain42");
}

#[test]
fn a_glyph_name_says_its_character_whatever_its_code() {
    // The Euro by its name at code 128, where Latin-1 has a control code.
    // A standard encoding name says its character too (`hyphen`), not one the font's character
    // map also maps to its glyph (the soft hyphen).
    let (e, _) = glyph('€');
    let (h, _) = glyph('-');
    let program = font(&[e, h])
        .replace("Encoding 1 /g1 put", "Encoding 128 /Euro put")
        .replace("/g1 ", "/Euro ")
        .replace("Encoding 2 /g2 put", "Encoding 45 /hyphen put")
        .replace("/g2 ", "/hyphen ");
    let r = read(&format!("{program}/Plain42 findfont 40 scalefont setfont 10 20 moveto (\\200-) show"));
    assert_eq!(texts(&r).iter().map(|t| t.plain_text()).collect::<String>(), "€-");
}

/// A name of the Adobe Glyph List that `CharStrings` doesn't have finds its letter's glyph in the
/// font's character map: the string is as wide as that glyph, not as `.notdef`.
#[test]
fn a_listed_name_without_a_char_string_finds_its_glyph_by_its_letter() {
    let (h, _) = glyph('H');
    let (_, caron) = glyph('č');
    let program = font(&[h]).replace("Encoding 1 /g1 put", "Encoding 1 /ccaron put");
    let r = read(&format!("{program}/Plain42 findfont 40 scalefont setfont 10 20 moveto (\\001) show 0 0 (\\001) stringwidth pop 10 rectfill"));
    assert_eq!(texts(&r).iter().map(|t| t.plain_text()).collect::<String>(), "č");
    let o = objects(&r.document);
    let bar = o.iter().find(|n| matches!(n.kind, NodeKind::Path { .. })).unwrap();
    let notdef = super::type42::advance(FONT, 0);
    assert!((notdef - caron).abs() > 0.01, "the font's .notdef is as wide as the letter");
    assert!((bounds(bar).width() - 40.0 * caron).abs() < 0.05, "{o:#?}");
}

/// A glyph of the bundled font with an outline that the character map doesn't reach (an
/// alternate form) and whose name says no character.
fn alternate_glyph() -> u32 {
    let f = FontRef::new(FONT).unwrap();
    let mapped: std::collections::HashSet<u32> = f.charmap().mappings().map(|(_, g)| g.to_u32()).collect();
    let names = f.glyph_names();
    (1..names.num_glyphs())
        .filter(|g| !mapped.contains(g))
        .filter(|g| super::type42::post_name_char(names.get(skrifa::GlyphId::new(*g)).unwrap().as_str()).is_none())
        .find(|g| super::type42::glyph(FONT, *g).is_some_and(|(o, _)| !o.elements().is_empty()))
        .unwrap()
}

#[test]
fn glyphs_that_stand_for_no_character_are_drawn_from_the_font() {
    let alt = alternate_glyph();
    let (h, _) = glyph('H');
    let r = read(&format!("{}/Plain42 findfont 40 scalefont setfont 10 20 moveto (\\001\\002) show", font(&[h, alt])));
    assert!(texts(&r).is_empty());
    let paths = all(&r.document).iter().filter(|n| matches!(n.kind, NodeKind::Path { .. })).count();
    assert_eq!(paths, 2);
}

/// What `kshow`'s procedure draws between glyphs drawn from the font goes after their group,
/// outside it.
#[test]
fn art_a_kshow_procedure_draws_stays_out_of_the_group_of_outlined_glyphs() {
    let program = font(&[glyph('H').0, alternate_glyph()]);
    let r = read(&format!(
        "{program}/Plain42 findfont 40 scalefont setfont 10 20 moveto {{ pop pop currentpoint 2 2 rectfill }} (\\001\\002\\001) kshow"
    ));
    let o = super::tests::objects(&r.document);
    let [glyphs, squares @ ..] = o.as_slice() else { panic!("{o:#?}") };
    assert_eq!((glyphs.name.as_deref(), glyphs.children().map(Vec::len)), (Some("HH"), Some(3)), "{o:#?}");
    assert_eq!(squares.len(), 2, "{o:#?}");
    assert!(squares.iter().all(|n| (bounds(n).width() - 2.0).abs() < 0.01), "{o:#?}");
    assert!(bounds(&squares[0]).x0 < bounds(&squares[1]).x0, "in the order drawn: {o:#?}");
}

/// The group of a string's outlines is named by the characters of the glyphs that stand for one, or by the font when
/// none does.
#[test]
fn a_group_of_outlines_leaves_glyphs_without_a_character_out_of_its_name() {
    let (h, bullet) = (glyph('H').0, glyph('•').0);
    let program = font(&[h, bullet, alternate_glyph()]);
    for (shown, name) in [("\\001\\003", "H"), ("\\002\\003", "•"), ("\\003\\003", "Plain42")] {
        let r = read(&format!("{program}/Plain42 findfont 40 scalefont setfont 10 20 moveto ({shown}) show"));
        let names: Vec<_> = all(&r.document).iter().filter(|n| matches!(n.kind, NodeKind::Group { .. })).map(|n| n.name.clone()).collect();
        assert_eq!(names, [Some(name.to_string())], "{shown}");
    }
}

/// A code whose glyph name the font lacks shows the font's glyph for missing characters, glyph 0. A
/// control code without a glyph shows nothing.
#[test]
fn a_missing_glyph_name_shows_the_glyph_for_missing_characters() {
    let program = font(&[glyph('H').0]).replace("/g1 put ", "/g1 put Encoding 2 /nope put ");
    for (used, count) in [
        ("(\\001) show", 0),
        ("(\\002) show", 1),
        ("(\\001\\002\\003) show", 2),
        ("(\\002) false charpath fill", 1),
        ("(\\002\\003) false charpath fill", 1),
        // The square alone: the path of the code is the point it starts from.
        ("(\\003) false charpath fill 50 50 5 5 rectfill", 1),
    ] {
        let r = read(&format!("{program}/Plain42 findfont 40 scalefont setfont 10 20 moveto {used}"));
        let paths = all(&r.document).iter().filter(|n| matches!(n.kind, NodeKind::Path { .. })).count();
        assert_eq!(paths, count, "{used}: {:?}", r.warnings);
        assert_eq!(super::tests::program_warnings(&r.warnings), Vec::<&String>::new(), "{used}");
    }
}

#[test]
fn the_fonts_own_widths_space_its_type_and_move_the_point() {
    let (h, wh) = glyph('H');
    let (i, wi) = glyph('I');
    let f = font(&[h, i]);
    let check = |cond: String| super::tests::check(&format!("{f} /Plain42 findfont 50 scalefont setfont {cond}"));
    check(format!("(\\001\\002) stringwidth pop {} sub abs 0.01 lt", 50.0 * (wh + wi)));
    check(format!("gsave nulldevice 10 20 moveto (\\001\\002) show currentpoint grestore pop {} sub abs 0.01 lt", 10.0 + 50.0 * (wh + wi)));
    check("gsave nulldevice 10 20 moveto (\\001\\002) [30 7] xshow currentpoint grestore pop 47 sub abs 0.01 lt".into());
    check("newpath 10 20 moveto (\\001) true charpath pathbbox exch pop sub abs 25 gt exch 10 sub abs 8 lt and".into());
}

/// Type in a Type 42 font the file carries, whose family (Plain42) isn't available, is drawn
/// with the file's glyphs kept with the document, spaced by their own widths, as a Type 1 font's
/// is (see `tests_type1`).
#[test]
fn type_in_a_carried_type42_font_draws_with_the_files_glyphs() {
    let (h, wh) = glyph('H');
    let (i, _) = glyph('I');
    let r = read(&format!("{} /Plain42 findfont 50 scalefont setfont 10 20 moveto (\\001\\002) show", font(&[h, i])));
    let t = &texts(&r)[0];
    assert!(t.file_fonts.is_some(), "{:?}", r.warnings);
    let db = vectorcraft_text::FontDb::global();
    assert!(vectorcraft_text::layout(db, t).glyphs.iter().all(|g| db.is_file_font(g.font_id)));
    let o = origins(t);
    assert!((o[1] - o[0] - 50.0 * wh).abs() < 0.05, "{o:?}");
}

/// A string with a glyph too large for the font kept from the file is drawn as outlines, also after
/// type in that font. Its other characters still come in as type in strings without that glyph.
#[test]
fn a_string_with_a_glyph_the_kept_font_cannot_write_is_drawn_as_outlines() {
    let source = FontRef::new(FONT).unwrap();
    // At 45 units per em, I still fits the kept font, but the wider W exceeds its coordinate limit.
    let mut head = source.table_data(skrifa::Tag::new(b"head")).unwrap().as_bytes().to_vec();
    head[18..20].copy_from_slice(&45u16.to_be_bytes());
    let program = vectorcraft_text::test_fonts::with_tables(FONT, &[(b"head", Some(head))]).unwrap();
    let font = font_of(&sfnts_of(&program), &[glyph('I').0, glyph('W').0]);
    for (shown, text, outlines) in [
        ("10 20 moveto (\\001\\002) show", "", 2),
        ("10 20 moveto (\\001) show 10 200 moveto (\\001\\002) show", "I", 2),
        ("10 20 moveto (\\001\\002) show 10 200 moveto (\\001) show", "I", 2),
    ] {
        let r = read(&format!("{font} /Plain42 findfont 4 scalefont setfont {shown}"));
        let texts = texts(&r);
        assert_eq!(texts.iter().map(TextObject::plain_text).collect::<String>(), text, "{shown}: {:?}", r.warnings);
        assert_eq!(texts.iter().filter(|t| t.file_fonts.is_none()).count(), 0, "{shown}: the type is in the font kept from the file");
        let paths = all(&r.document).iter().filter(|n| matches!(n.kind, NodeKind::Path { .. })).count();
        assert_eq!(paths, outlines, "{shown}");
    }
}

#[test]
fn a_glyph_with_an_advance_the_kept_font_cannot_write_is_drawn_as_outlines() {
    let source = FontRef::new(FONT).unwrap();
    let (i, _) = glyph('I');
    assert!(i < u32::from(source.hhea().unwrap().number_of_h_metrics()));
    let mut hmtx = source.table_data(skrifa::Tag::new(b"hmtx")).unwrap().as_bytes().to_vec();
    let offset = i as usize * 4;
    hmtx[offset..offset + 2].copy_from_slice(&u16::MAX.to_be_bytes());
    let program = vectorcraft_text::test_fonts::with_tables(FONT, &[(b"hmtx", Some(hmtx))]).unwrap();
    let font = font_of(&sfnts_of(&program), &[i]);
    let r = read(&format!("{font} /Plain42 findfont 4 scalefont setfont 10 20 moveto (\\001) show (\\001) show"));
    assert!(texts(&r).is_empty());
    let paths: Vec<_> = all(&r.document).iter().filter(|n| matches!(n.kind, NodeKind::Path { .. })).map(|n| bounds(n)).collect();
    assert_eq!(paths.len(), 2, "{paths:?}");
    assert!((paths[1].x0 - paths[0].x0 - 65.535 * 4.0).abs() < 0.01, "{paths:?}");
}

/// A program that shows `ch`, a box `width` wide, in a font program of its own for `/Plain42`
/// with license flags `fs_type`, `y` up the page.
fn boxed_in_plain42(ch: char, width: f64, fs_type: u16, y: u32) -> String {
    use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font};

    let info = FileFontInfo { family: "Plain42".into(), style: "Regular".into(), fs_type: Some(fs_type), ..Default::default() };
    let outline = kurbo::Shape::to_path(&kurbo::Rect::new(50.0, 0.0, width, 700.0), 0.1);
    let mut data = build_file_font(&info, &[FileGlyph { ch, outline, advance: 800.0 }]).unwrap();
    let gid = FontRef::new(&data).unwrap().charmap().map(ch).unwrap().to_u32();
    // The last byte of a string of odd length isn't part of the font.
    data.resize(data.len().next_multiple_of(2), 0);
    let hex: String = data.iter().map(|b| format!("{b:02x}")).collect();
    format!("{} /Plain42 findfont 50 scalefont setfont 10 {y} moveto (\\001) show\n", font_of(&format!("<{hex}>"), &[gid]))
}

/// Two font programs of one family and style share one kept font, and its license flags are the
/// stricter of theirs whichever the file shows first. A program whose glyph the kept font can't
/// take, which is drawn as outlines, or that shows only spaces leaves the flags as they were.
#[test]
fn two_type42_programs_of_one_font_keep_the_stricter_license() {
    let (editable, print_only, restricted, whole) = (0x0008, 0x0004, 0x0002, 0x0100);
    for (first, second, shown, outlined, want) in [
        (('H', 400.0, editable), ('I', 300.0, restricted), "HI", 0, restricted),
        (('H', 400.0, restricted), ('I', 300.0, editable), "HI", 0, restricted),
        (('H', 400.0, editable), ('I', 300.0, print_only), "HI", 0, print_only),
        (('H', 400.0, editable), ('I', 300.0, whole), "HI", 0, editable | whole),
        (('H', 400.0, editable), ('I', 300.0, editable), "HI", 0, editable),
        // The glyph the kept font has already.
        (('H', 400.0, editable), ('H', 400.0, restricted), "HH", 0, restricted),
        // Another glyph for its character.
        (('H', 400.0, editable), ('H', 300.0, restricted), "H", 1, editable),
        // Nothing but a space, after the type and before it.
        (('H', 400.0, editable), (' ', 300.0, restricted), "H", 0, editable),
        ((' ', 300.0, restricted), ('H', 400.0, editable), "H", 0, editable),
    ] {
        let program = |(ch, width, fs_type), y| boxed_in_plain42(ch, width, fs_type, y);
        let r = read(&(program(first, 10) + &program(second, 55)));
        let paths = all(&r.document).iter().filter(|n| matches!(n.kind, NodeKind::Path { .. })).count();
        assert_eq!(paths, outlined, "{first:?} {second:?}");
        let texts = texts(&r);
        assert_eq!(texts.iter().map(TextObject::plain_text).collect::<String>(), shown, "{:?}", r.warnings);
        let keys: std::collections::BTreeSet<&str> =
            texts.iter().flat_map(|t| &t.file_fonts.as_ref().unwrap().fonts).map(|f| f.key.as_str()).collect();
        let [key] = keys.into_iter().collect::<Vec<_>>()[..] else { panic!("{shown}: one font is kept for both programs") };
        let face = vectorcraft_text::FontDb::global().keep_file_font(&r.document.images[key]).unwrap();
        assert_eq!(face.fs_type(), want, "{first:?} {second:?}");
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_document_folder_family_does_not_discard_type42_glyphs() {
    use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, build_file_font};

    let family = "Type42FolderFixture";
    let dir = vectorcraft_testkit::temp_dir("type42-folder-family");
    let path = dir.join("Folder.ttf");
    let info = FileFontInfo { family: family.into(), style: "Regular".into(), postscript: family.into(), ..Default::default() };
    let outline = kurbo::Shape::to_path(&kurbo::Rect::new(50.0, 0.0, 450.0, 700.0), 0.1);
    std::fs::write(&path, build_file_font(&info, &[FileGlyph { ch: 'x', outline, advance: 500.0 }]).unwrap()).unwrap();
    let db = FontDb::global();
    let owner = u64::MAX;
    assert!(db.use_document_fonts(owner, db.read_unloaded_file(&path, u64::MAX).faces));
    std::fs::remove_file(path).unwrap();
    let source = font(&[glyph('H').0]).replace("Plain42", family);
    let r = read(&format!("{source} /{family} findfont 50 scalefont setfont 10 20 moveto (\\001) show"));
    db.release_document_fonts(owner);
    let t = &texts(&r)[0];
    assert!(!t.file_fonts_in_use().is_empty(), "{:?}", r.warnings);
}

/// `xshow` and `ashow` put each character where they say: the type's tracking makes up the
/// difference from its font's advances.
#[test]
fn show_operators_space_live_type_with_tracking() {
    let (h, wh) = glyph('H');
    let (i, _) = glyph('I');
    let f = font(&[h, i, h]);
    let r = read(&format!("{f}/Plain42 findfont 50 scalefont setfont 10 20 moveto (\\001\\002\\003) [40 25 10] xshow"));
    let t = texts(&r);
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].plain_text(), "HIH");
    let o = origins(&t[0]);
    assert!((o[1] - o[0] - 40.0).abs() < 0.05 && (o[2] - o[1] - 25.0).abs() < 0.05, "{o:?}");
    let r = read(&format!("{f}/Plain42 findfont 50 scalefont setfont 10 20 moveto 6 0 (\\001\\002) ashow"));
    let o = origins(&texts(&r)[0]);
    assert!((o[1] - o[0] - (50.0 * wh + 6.0)).abs() < 0.05, "{o:?}");
}

/// A font found by name (its program isn't in the file) keeps the installed font's spacing,
/// plus what the show operator adds.
#[test]
fn named_fonts_take_the_show_operators_spacing() {
    let r = read("/Helvetica findfont 20 scalefont setfont 10 20 moveto (AB) [30 0] xshow");
    let t = texts(&r);
    assert_eq!(t[0].plain_text(), "AB");
    let o = origins(&t[0]);
    assert!((o[1] - o[0] - 30.0).abs() < 0.05, "{o:?}");
    // Plain `show` keeps a single run with no tracking.
    let r = read("/Helvetica findfont 20 scalefont setfont 10 20 moveto (AB) show");
    let t = texts(&r);
    assert!(t[0].runs.len() == 1 && t[0].runs[0].style.tracking == 0.0, "{:?}", t[0].runs);
}

/// `show` moves by each character's own width (PLRM 3rd ed., §5.4) and `stringwidth` and `charpath`
/// measure by it, so type in a font the file only names is as wide as its letters shown one by one (#14328), and
/// what follows it stays where the file puts it. Type the font has no kerning for stays automatic.
#[test]
fn type_in_a_named_font_is_not_kerned() {
    let widths: Vec<f64> = "AVAToYo".chars().map(|c| 50.0 * glyph(c).1).collect();
    let set = "/SourceSans3-Regular findfont 50 scalefont setfont 10 20 moveto";
    let r = read(&format!("{set} (AVAToYo) show"));
    let t = texts(&r);
    let style = &t[0].runs[0].style;
    assert_eq!((t[0].runs.len(), style.tracking, style.kerning), (1, 0.0, Some(0.0)));
    let o = origins(&t[0]);
    assert_eq!(o.len(), widths.len());
    assert!(o.windows(2).zip(&widths).all(|(o, w)| (o[1] - o[0] - w).abs() < 0.05), "{o:?} {widths:?}");

    let one_by_one = "(AVAToYo) { 1 string dup 0 4 -1 roll put";
    let same = |whole: &str, each: &str| super::tests::check(&format!("{set} {whole} {set} {each} sub abs 0.01 lt"));
    same("(AVAToYo) stringwidth pop", &format!("0 {one_by_one} stringwidth pop add }} forall"));
    let at = "currentpoint pop grestore";
    same(&format!("gsave nulldevice (AVAToYo) show {at}"), &format!("gsave nulldevice {one_by_one} show }} forall {at}"));
    let right = "pathbbox pop exch pop exch pop newpath";
    same(&format!("(AVAToYo) false charpath {right}"), &format!("{one_by_one} false charpath }} forall {right}"));

    let r = read(&format!("{set} (HIH) show"));
    assert_eq!(texts(&r)[0].runs[0].style.kerning, None);
}

/// Letters the file spaces by hand stand where it puts them. Those placed as the font kerns them
/// keep the font's kerning and take no tracking; evenly spaced ones share one tracking value.
#[test]
fn hand_spaced_letters_take_the_kerning_they_follow() {
    let set = "/SourceSans3-Regular findfont 50 scalefont setfont 10 20 moveto";
    let style = vectorcraft_doc::CharStyle { font_family: "Source Sans 3".into(), size: 50.0, ..Default::default() };
    let kerned = |text: &str| -> Vec<f64> {
        let t = TextObject::point(craft_geom::Point::ZERO, text, style.clone());
        vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).glyphs.iter().map(|g| g.advance).collect()
    };
    let spaced = |text: &str, moves: &[f64]| {
        let list: String = moves.iter().map(|m| format!("{m} ")).collect();
        let r = read(&format!("{set} ({text}) [{list}] xshow"));
        let t = texts(&r)[0].clone();
        let o = origins(&t);
        assert_eq!(o.len(), moves.len());
        assert!(o.windows(2).zip(moves).all(|(o, m)| (o[1] - o[0] - m).abs() < 0.05), "{o:?} {moves:?}");
        t
    };
    for text in ["AVAToYo", "AV"] {
        let t = spaced(text, &kerned(text));
        assert_eq!((t.runs.len(), t.runs[0].style.kerning), (1, None), "{:?}", t.runs);
    }
    // One letter moved from where the font's kerning, then its widths, would put it.
    let mut some = kerned("AVAToYo");
    some[1] += 5.0;
    assert_eq!(spaced("AVAToYo", &some).runs[0].style.kerning, None);
    let widths: Vec<f64> = "AVAToYo".chars().map(|c| 50.0 * glyph(c).1).collect();
    let mut odd = widths.clone();
    odd[3] += 5.0;
    assert_eq!(spaced("AVAToYo", &odd).runs[0].style.kerning, Some(0.0));

    let r = read(&format!("{set} 6 0 (AVAToYo) ashow"));
    let t = texts(&r);
    assert_eq!((t[0].runs.len(), t[0].runs[0].style.kerning), (1, Some(0.0)), "{:?}", t[0].runs);
    let o = origins(&t[0]);
    assert_eq!(o.len(), widths.len());
    assert!(o.windows(2).zip(&widths).all(|(o, w)| (o[1] - o[0] - w - 6.0).abs() < 0.05), "{o:?} {widths:?}");
}

/// A character farther from the one before it than tracking reaches (ten ems on, one em back) is
/// type of its own where the file puts it; what `kshow`'s procedure draws is over both.
#[test]
fn moves_past_the_range_of_tracking_start_type_of_their_own() {
    let gap = |show: &str| {
        let r = read(&format!("/Helvetica findfont 2 scalefont setfont 50 20 moveto {show}"));
        let t = texts(&r);
        assert_eq!(t.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["A", "B"], "{show}");
        assert!(t.iter().all(|t| t.runs.iter().all(|r| r.style.tracking == 0.0)), "{show}: {t:?}");
        let at = |t: &TextObject| (t.xf * craft_geom::Point::ZERO).x;
        at(&t[1]) - at(&t[0])
    };
    let advance = gap("(A) show (B) show");
    for (show, want) in [
        ("30 0 (AB) ashow", advance + 30.0),
        ("30 0 65 (AB) widthshow", advance + 30.0),
        ("(AB) [30 30] xshow", 30.0),
        ("(AB) [-20 -20] xshow", -20.0),
        ("{ pop pop 30 0 rmoveto } (AB) kshow", advance + 30.0),
    ] {
        let far = gap(show);
        assert!((far - want).abs() < 0.05, "{show}: {far} {want}");
    }
    // Moves along the baseline, and off it.
    for off in [0, 6] {
        let r = read(&format!(
            "/Helvetica findfont 2 scalefont setfont 50 20 moveto {{ pop pop 30 {off} rmoveto currentpoint 2 2 rectfill }} (AB) kshow"
        ));
        let kinds: Vec<bool> = all(&r.document)
            .iter()
            .filter(|n| matches!(n.kind, NodeKind::Text(_) | NodeKind::Path { .. }))
            .map(|n| matches!(n.kind, NodeKind::Text(_)))
            .collect();
        assert_eq!(kinds, [true, true, false], "{off}");
    }
    // The type after such a gap has the color that the procedure sets.
    let set = "/Helvetica findfont 2 scalefont setfont 0 0 1 setrgbcolor 50 20 moveto";
    let fills = |show: &str| -> Vec<_> { texts(&read(&format!("{set} {show}"))).iter().map(|t| t.runs[0].style.fill.clone()).collect() };
    let shown = fills("(A) show 30 0 rmoveto 1 0 0 setrgbcolor (B) show");
    assert_eq!(fills("{ pop pop 30 0 rmoveto 1 0 0 setrgbcolor } (AB) kshow"), shown);
}

/// `kshow` runs its procedure between each two characters with their codes (PLRM 3rd ed.,
/// `kshow`): where it moves the current point, the next character follows (kept on live type as
/// tracking), and what it draws is drawn over the type.
#[test]
fn kshow_procedures_kern_live_type() {
    let (h, wh) = glyph('H');
    let (i, wi) = glyph('I');
    let f = font(&[h, i, h]);
    // Only the pair of codes 1 then 2 is kerned, 20 units.
    let kern = "{ exch 1 eq exch 2 eq and { 20 0 rmoveto } if }";
    let r = read(&format!("{f}/Plain42 findfont 50 scalefont setfont 10 20 moveto {kern} (\\001\\002\\003) kshow"));
    let t = texts(&r);
    assert_eq!(t.len(), 1, "{:?}", all(&r.document));
    assert_eq!(t[0].plain_text(), "HIH");
    let o = origins(&t[0]);
    assert!((o[1] - o[0] - (50.0 * wh + 20.0)).abs() < 0.05, "{o:?}");
    assert!((o[2] - o[1] - 50.0 * wi).abs() < 0.05, "{o:?}");
    let check = |cond: String| super::tests::check(&format!("{f} /Plain42 findfont 50 scalefont setfont {cond}"));
    check(format!(
        "gsave nulldevice 10 20 moveto {kern} (\\001\\002\\003) kshow currentpoint grestore pop {} sub abs 0.01 lt",
        10.0 + 50.0 * (2.0 * wh + wi) + 20.0
    ));
    // A font found by name kerns the same way.
    let r = read("/Helvetica findfont 20 scalefont setfont 10 20 moveto { pop pop -3 0 rmoveto } (HIH) kshow");
    let t = texts(&r);
    let plain = read("/Helvetica findfont 20 scalefont setfont 10 20 moveto (HIH) show");
    let (o, p) = (origins(&t[0]), origins(&texts(&plain)[0]));
    assert!((o[1] - o[0] - (p[1] - p[0] - 3.0)).abs() < 0.05 && (o[2] - o[1] - (p[2] - p[1] - 3.0)).abs() < 0.05, "{o:?} {p:?}");
    // A procedure that draws: a square after the type, over it.
    let r = read("/Helvetica findfont 20 scalefont setfont 10 20 moveto { pop pop currentpoint 2 2 rectfill } (AB) kshow");
    let kinds: Vec<bool> = all(&r.document)
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Text(_) | NodeKind::Path { .. }))
        .map(|n| matches!(n.kind, NodeKind::Text(_)))
        .collect();
    assert_eq!(kinds, [true, false]);
}

#[test]
fn a_kshow_procedure_stroke_stays_above_live_type() {
    let r = read("10 20 30 20 rectfill /Helvetica findfont 20 scalefont setfont 10 20 moveto { pop pop 10 20 30 20 rectstroke } (AB) kshow");
    let o = objects(&r.document);
    let [filled, text, stroked] = o.as_slice() else { panic!("{o:#?}") };
    assert!(fill(filled).is_some() && stroke(filled).is_none(), "{filled:#?}");
    assert!(matches!(&text.kind, NodeKind::Text(t) if t.plain_text() == "AB"), "{text:#?}");
    assert!(fill(stroked).is_none() && stroke(stroked).is_some(), "{stroked:#?}");
}

/// The letters that `kshow`'s procedure hides, on the null device or in a color that paints nothing, stay out
/// of the document wherever they are in the string. The others are where `show` puts them.
#[test]
fn letters_a_kshow_procedure_hides_stay_out() {
    let hide = "[/Separation /None /DeviceGray {}] setcolorspace 1 setcolor";
    let letters = |program: &str| -> Vec<(String, f64)> {
        let r = read(&format!("/Helvetica findfont 20 scalefont setfont 0 0 5 5 rectfill 10 20 moveto {program}"));
        texts(&r).iter().map(|t| (t.plain_text(), (t.xf * craft_geom::Point::ZERO).x)).collect()
    };
    let all_shown = letters("(A) show (B) show (C) show");
    let [a, b, c] = all_shown.as_slice() else { panic!("{all_shown:?}") };
    for (program, shown) in [
        ("{pop pop nulldevice} (ABC) kshow".to_string(), vec![a]),
        (format!("{{pop pop {hide}}} (ABC) kshow"), vec![a]),
        (format!("{hide} {{pop pop 0 setgray}} (ABC) kshow"), vec![b, c]),
        (format!("/n 0 def {{pop pop /n n 1 add def n 1 eq {{{hide}}} {{0 setgray}} ifelse}} (ABC) kshow"), vec![a, c]),
        (format!("{hide} {{pop pop}} (ABC) kshow"), vec![]),
    ] {
        let found = letters(&program);
        assert_eq!(found.iter().map(|l| &l.0).collect::<Vec<_>>(), shown.iter().map(|l| &l.0).collect::<Vec<_>>(), "{program}");
        for (found, shown) in found.iter().zip(shown) {
            assert!((found.1 - shown.1).abs() < 0.05, "{program}: {found:?} is not at {shown:?}");
        }
    }
}

/// Each letter of a `kshow` has the paint, the matrix and the clip that the procedure before it leaves, off the
/// baseline and along it, as letters shown one at a time do.
#[test]
fn kshow_uses_each_letters_paint_matrix_and_clip() {
    let set = "/Helvetica findfont 20 scalefont setfont 0 0 1 setrgbcolor 20 40 moveto";
    let red = "1 0 0 setrgbcolor";
    let hide = "[/Separation /None /DeviceGray {}] setcolorspace 1 setcolor";
    let after_a = |adjust: &str| (format!("(A) show {adjust} (B) show"), format!("{{ pop pop {adjust} }} (AB) kshow"));
    for (shows, kshow) in [
        after_a(&format!("{red} 2 1 scale 0 6 rmoveto")),
        after_a(red),
        after_a("2 1 scale"),
        after_a("5 0 translate"),
        after_a("currentpoint 0 0 90 90 rectclip moveto"),
        ("(A) show".into(), format!("{{ pop pop currentpoint 90 90 5 5 rectclip moveto {hide} }} (AB) kshow")),
        // The procedure hides the C between the other letters.
        (format!("(A) show {hide} (C) show {red} (B) show"), format!("{{ exch pop 67 eq {{ {hide} }} {{ {red} }} ifelse }} (ACB) kshow")),
    ] {
        let separate = read(&format!("{set} {shows}"));
        let together = read(&format!("{set} {kshow}"));
        let kinds = [&separate, &together].map(|r| all(&r.document).iter().map(|n| std::mem::discriminant(&n.kind)).collect::<Vec<_>>());
        assert_eq!(kinds[1], kinds[0], "{kshow}");
        let (expected, actual) = (texts(&separate), texts(&together));
        let [want, got] = [&expected, &actual].map(|texts| texts.iter().map(TextObject::plain_text).collect::<Vec<_>>());
        assert_eq!(want.first().map(String::as_str), Some("A"), "{kshow}");
        assert_eq!(got, want, "{kshow}");
        for (actual, expected) in actual.iter().zip(expected) {
            assert_eq!(actual.first_style().fill, expected.first_style().fill, "{kshow}");
            let a = actual.xf.as_coeffs();
            let b = expected.xf.as_coeffs();
            for (n, (x, y)) in a.into_iter().zip(b).enumerate() {
                assert!((x - y).abs() < 1e-6, "{kshow}: {n}: {a:?} vs {b:?}");
            }
        }
    }
}

/// The letters of a `kshow` stay one text object when its procedure leaves the state as it was.
#[test]
fn kshow_letters_in_one_state_are_one_text_object() {
    for procedure in ["0 0 1 setrgbcolor", "gsave 1 0 0 setrgbcolor 2 1 scale 0 0 9 9 rectclip grestore"] {
        let r = read(&format!("/Helvetica findfont 20 scalefont setfont 0 0 1 setrgbcolor 20 40 moveto {{ pop pop {procedure} }} (AB) kshow"));
        assert_eq!(texts(&r).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["AB"], "{procedure}");
    }
}

/// Characters the installed font would join in a ligature (`fi`) keep the places the file gives
/// each of them: the type is set without ligatures and each character's tracking is its own.
#[test]
fn characters_a_ligature_would_join_keep_their_places() {
    // Each character at its own width in the bundled Source Sans 3, as a PDF converter writes them.
    let (_, wf) = glyph('f');
    let (_, wi) = glyph('i');
    let (f, i) = (50.0 * wf, 50.0 * wi);
    let r = read(&format!("/SourceSans3-Regular findfont 50 scalefont setfont 10 20 moveto (fit) [{f} {i} 0] xshow"));
    let t = texts(&r);
    assert_eq!(t[0].plain_text(), "fit");
    let o = origins(&t[0]);
    assert_eq!(o.len(), 3, "{o:?}");
    assert!((o[1] - o[0] - f).abs() < 0.05 && (o[2] - o[1] - i).abs() < 0.05, "{o:?} {f} {i}");
}

/// A move that is finite in user space but not along the type's baseline (a font matrix
/// squashed a thousandfold) is an `undefinedresult`, not a tracking that isn't a number.
#[test]
fn moves_too_large_for_the_baseline_are_refused() {
    let r = read("0 0 10 10 rectfill /Helvetica findfont [0.001 0 0 50 0 0] makefont setfont 10 20 moveto (A\\001) [1e307 -1e307] xshow");
    assert!(texts(&r).iter().all(|t| t.runs.iter().all(|r| r.style.tracking.is_finite())), "{:?}", texts(&r));
    assert!(r.warnings.iter().any(|w| w.contains("undefinedresult")), "{:?}", r.warnings);
}

/// Moves that overflow (two `1e308` numbers in `xshow`) in type drawn from the font's outlines
/// are an `undefinedresult` before anything is painted, as for live type: no glyph lands at
/// infinity.
#[test]
fn outline_moves_that_overflow_are_refused() {
    let alt = alternate_glyph();
    let (h, _) = glyph('H');
    let r = read(&format!(
        "0 0 10 10 rectfill {}/Plain42 findfont 40 scalefont setfont 10 20 moveto (\\001\\002\\001) [1e308 1e308 0] xshow",
        font(&[h, alt])
    ));
    assert!(r.warnings.iter().any(|w| w.contains("undefinedresult")), "{:?}", r.warnings);
    assert_eq!(all(&r.document).iter().filter(|n| matches!(n.kind, NodeKind::Path { .. })).count(), 1, "{:?}", all(&r.document));
}

/// Reading a font's character map counts the mappings it visits, once, for the operation
/// budget.
#[test]
fn reading_the_character_map_counts_its_mappings() {
    let f = super::type42::Font::new(FONT.to_vec());
    let (h, _) = glyph('H');
    assert_eq!(f.char_of(h), Some('H'));
    let n = f.take_char_map_work();
    assert!(n > 100, "{n}");
    f.char_of(h);
    assert_eq!(f.take_char_map_work(), 0);
}

/// A glyph named for a symbol font's private-use code (`uniF041`) stands for no character, as
/// when the character map maps only that code to it, so it's drawn from the font's outline;
/// other names still say their character.
#[test]
fn private_use_glyph_names_stand_for_no_character() {
    use super::type42::post_name_char;
    assert_eq!(post_name_char("uniF041"), None);
    assert_eq!(post_name_char("uF0FF"), None);
    assert_eq!(post_name_char("uni00AD"), None);
    assert_eq!(post_name_char("uniF100"), Some('\u{F100}'));
    assert_eq!(post_name_char("uni20AC"), Some('€'));
    assert_eq!(post_name_char("A"), Some('A'));
    assert_eq!(["bullet", "uni2022", "u2022"].map(post_name_char), [Some('\u{2022}'); 3]);
    assert_eq!(["eacute", "afii10017", "afii57664"].map(post_name_char), [Some('é'), Some('А'), Some('\u{5D0}')]);
    // The replacement character, a bidirectional control and another form of a letter.
    assert_eq!(["g12", "uniFFFD", "uni202E", "a.sc"].map(post_name_char), [None; 4]);
}

/// A glyph the character map doesn't reach is looked up by its glyph name once: the first lookup
/// counts for the operation budget, a second one is remembered (a miss too).
#[test]
fn glyph_name_lookups_are_counted_once() {
    let f = super::type42::Font::new(FONT.to_vec());
    let alt = alternate_glyph();
    let first = f.char_of(alt);
    f.take_char_map_work();
    // The character map was read by the first call; the name lookup is remembered.
    let g = FontRef::new(FONT).unwrap().glyph_names().num_glyphs() + 5;
    assert_eq!(f.char_of(g), None);
    assert!(f.take_char_map_work() > 0);
    assert_eq!(f.char_of(g), None);
    assert_eq!(f.char_of(alt), first);
    assert_eq!(f.take_char_map_work(), 0);
}

/// Control codes (a new string's zeros) set no type but are still read: showing or measuring a
/// long string of them in a loop runs out of the operation budget.
#[test]
fn control_codes_in_a_loop_run_out_of_the_budget() {
    for body in ["{ s stringwidth pop pop } loop", "{ 0 0 moveto s show } loop"] {
        super::tests::runs_out_of_budget(&format!("/Helvetica findfont 10 scalefont setfont /s 1000000 string def {body}"));
    }
}
