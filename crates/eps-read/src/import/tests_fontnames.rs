//! Type names the available family as the font spells it, not as the PostScript name splits into
//! words (#130).

use vectorcraft_doc::NodeKind;
use vectorcraft_text::FontDb;

use crate::import::import;

/// The bundled Source Sans 3 renamed `family` (as long as the original name).
fn renamed(family: &str) -> Vec<u8> {
    let mut data = include_bytes!("../../../../assets/fonts/SourceSans3-Regular.ttf").to_vec();
    let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
    for (from, to) in [(utf16("Source Sans 3"), utf16(family)), (b"Source Sans 3".to_vec(), family.as_bytes().to_vec())] {
        assert_eq!(from.len(), to.len());
        let mut i = 0;
        while let Some(at) = data[i..].windows(from.len()).position(|w| w == from) {
            data[i + at..i + at + to.len()].copy_from_slice(&to);
            i += at + to.len();
        }
    }
    data
}

#[test]
fn postscript_names_resolve_to_the_available_family() {
    // Split into words, its PostScript name would read "My Face Ya Hei3".
    assert!(FontDb::global().add_font(renamed("MyFaceYaHei 3")) > 0);
    let body = "/MyFaceYaHei3-Bold findfont 12 scalefont setfont 10 20 moveto (Hi) show";
    let eps = format!("%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n{body}\nshowpage\n%%EOF\n");
    let r = import(eps.as_bytes()).unwrap();
    let mut styles = vec![];
    r.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            styles.extend(t.runs.iter().map(|r| (r.style.font_family.clone(), r.style.font_style.clone())));
        }
    });
    assert_eq!(styles, [("MyFaceYaHei 3".to_string(), "Bold".to_string())]);
}

#[test]
fn reencoded_copies_of_a_font_name_the_font() {
    // A program that re-encodes a font sets the copy under `<subset>+<name>*<n>`.
    assert_eq!(crate::family_style("KBKNNM+RollerBabyBV*1"), ("Roller Baby BV".to_string(), "Regular".to_string()));
    assert_eq!(crate::family_style("ABCDEF+Helvetica-Bold*12"), ("Helvetica".to_string(), "Bold".to_string()));
    // Only `*` and digits at the end go; other names are as they were.
    assert_eq!(crate::family_style("Odd*Name").0, "Odd*Name");
    assert_eq!(crate::family_style("*1").0, "*1");
}

#[test]
fn abbreviated_styles_in_postscript_names_are_spelled_out() {
    // A style word PostScript names shorten is the style the installed font names in full.
    assert_eq!(crate::family_style("AkzidenzGroteskPro-Md"), ("Akzidenz Grotesk Pro".to_string(), "Medium".to_string()));
    assert_eq!(crate::family_style("AkzidenzGroteskPro-XBdCnIt").1, "Extra Bold Condensed Italic");
    assert_eq!(crate::family_style("AkzidenzGroteskPro-LightCn").1, "Light Condensed");
    // Whole words stay as they were.
    assert_eq!(crate::family_style("Helvetica-BoldOblique").1, "Bold Oblique");
}

/// Symbol and ITC Zapf Dingbats have encodings of their own: a code of theirs isn't a Latin letter
/// (#14499). Copies keep the encoding but for the codes they give other names.
#[test]
fn codes_of_symbol_and_dingbats_read_by_their_own_encodings() {
    let shown = |program: &str| {
        let r = super::tests::read(program);
        let mut shown = vec![];
        r.document.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                shown.push(t.plain_text());
            }
        });
        shown
    };
    let set = "findfont 12 scalefont setfont 10 60 moveto";
    for font in ["Symbol", "SymbolMT", "ABCDEF+Symbol", "Symbol,Bold", "SymbolMT,Italic"] {
        assert_eq!(shown(&format!("/{font} {set} (abgS\\245 1\\360\\346) show")), ["αβγΣ∞ 1⎛"], "{font}");
    }
    // Fonts whose names only start or end alike are Latin.
    assert_eq!(shown(&format!("/Symbolia {set} (ab) show /MySymbol {set} (ab) show")), ["ab", "ab"]);

    let copy = |change: &str| {
        format!(
            "/Symbol findfont dup length dict begin {{ 1 index /FID ne {{ def }} {{ pop pop }} ifelse }} forall \
             {change} currentdict end /Copy exch definefont pop /Copy {set}"
        )
    };
    assert_eq!(shown(&format!("{} (ab\\001) show", copy("/Encoding Encoding 256 array copy dup 1 /gamma put dup 98 /b put def"))), ["αbγ"]);

    // The codes Symbol leaves out show nothing in a copy, also with a Latin name at 97. The letters
    // of a copy with a standard encoding are Latin.
    assert_eq!(shown(&format!("{} (ab\\360) show", copy("/Encoding Encoding 256 array copy dup 97 /a put def"))), ["aβ"]);
    assert_eq!(shown(&format!("{} (ab) show", copy("/Encoding StandardEncoding 256 array copy def"))), ["ab"]);
    // Symbol's names in a copy of another font leave its other codes as they are.
    let latin = copy("/Encoding Encoding 256 array copy dup 97 /alpha put def").replacen("/Symbol", "/SourceSans3-Regular", 1);
    assert_eq!(shown(&format!("{latin} (Hia) show")), ["Hiα"]);
    assert_eq!(shown(&format!("{} (abgp\\360S) show", copy("/FontName /Renamed def"))), ["αβγπΣ"]);

    // As a descendant of a composite font.
    let composite = format!(
        "/C 5 dict dup begin /FontType 0 def /FMapType 2 def /FontMatrix [1 0 0 1 0 0] def /Encoding [0] def \
         /FDepVector [/Symbol findfont] def end definefont pop /C {set} (\\000a\\000\\360\\000b) show"
    );
    assert_eq!(shown(&composite), ["α", "β"]);
    // Its characters are one group named by them.
    let r = super::tests::read(&composite);
    let mut groups = vec![];
    r.document.walk(|n| groups.extend(n.name.clone().filter(|_| matches!(n.kind, NodeKind::Group { .. }))));
    assert!(groups.iter().any(|name| name == "αβ"), "{groups:?}");

    for font in ["ZapfDingbatsNowhere", "ZapfDingbatsNowhere,Bold"] {
        assert_eq!(shown(&format!("/{font} {set} (a4\\254\\240) show")), ["❁✔①"], "{font}");
    }
    // An installed dingbats font that has its ornaments at the codes of letters keeps the codes.
    let by_code = vectorcraft_text::test_fonts::limited_font("Zapf Dingbats Coded", "ZapfDingbatsCoded", "4").unwrap();
    assert_eq!(FontDb::global().add_font(by_code), 1);
    assert_eq!(shown(&format!("/ZapfDingbatsCoded {set} (4\\360) show")), ["4ð"]);
}

/// The character map of the Symbol font for Windows has the font's own codes, so that it draws U+00B5
/// with the glyph of code B5, which is another sign. Type of a file has the glyph of each code it shows.
#[test]
fn signs_of_symbol_have_the_glyphs_of_their_codes() {
    use vectorcraft_text::test_fonts::{SYMBOL_CODES, remapped_source_sans, source_sans_gid, symbol_map_font};

    let db = FontDb::global();
    assert_eq!(db.add_font(symbol_map_font("Symbol Signs", "Symbol,Signs", SYMBOL_CODES).unwrap()), 1);
    // The text shown in a font, and the letters whose outlines the test font draws it with.
    let drawn_in = |font: &str, show: &str| {
        let r = super::tests::read(&format!("/{font} findfont 20 scalefont setfont 10 60 moveto {show}"));
        let (mut text, mut gids) = (String::new(), vec![]);
        r.document.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                text.push_str(&t.plain_text());
                gids.extend(vectorcraft_text::layout(FontDb::global(), t).glyphs.iter().map(|g| g.gid));
            }
        });
        (text, gids)
    };
    let gids = |letters: &str| letters.chars().map(|c| u32::from(source_sans_gid(c).unwrap())).collect::<Vec<_>>();
    // The current font with an encoding that has glyph names `names` at the codes of `A` and the letters after it, and at
    // the codes that the font's own encoding gives the signs, in turn.
    let encoded = |names: [&str; 6]| {
        let at = |first: [u8; 6]| first.into_iter().zip(names).map(|(code, name)| format!("dup {code} /{name} put ")).collect::<String>();
        let encoding = at([0x41, 0x42, 0x43, 0x44, 0x45, 0x46]) + &at([0xD2, 0xE2, 0xD3, 0xE3, 0xD4, 0xE4]);
        format!(
            "currentfont dup length dict begin {{ 1 index /FID ne {{ def }} {{ pop pop }} ifelse }} forall \
             /Encoding 256 array {encoding} def currentdict end /Encoded exch definefont setfont"
        )
    };
    let swapped = encoded(["registersans", "registerserif", "copyrightsans", "copyrightserif", "trademarksans", "trademarkserif"]);
    for (show, text, letters) in [
        ("(5\\264m\\264\\264\\270) show", "5×µ××÷", "5XMXXD"),
        ("(\\330\\322\\323\\260\\261) show", "¬®©°±", "NRCoz"),
        // The serif and the sans serif signs are the same characters with different glyphs.
        ("(\\322\\342\\323\\343\\324\\344) show", "®®©©™™", "RSCGTW"),
        ("{pop pop 0 5 rmoveto} (\\342\\343\\324\\264) kshow", "®©™×", "SGTX"),
        // Spaced after each character, after one of them, and by the program for each.
        ("2 0 (\\264m\\264\\2641) ashow", "×µ××1", "XMXX1"),
        ("3 0 8#264 (1\\264\\264m) widthshow", "1××µ", "1XXM"),
        ("{pop pop 1 0 rmoveto} (\\264\\264m) kshow", "××µ", "XXM"),
        ("(\\264m1\\264) [14 15 9 16] xshow", "×µ1×", "XM1X"),
        // The glyph name tells the form of a sign, also of one shown by its name, and not the code.
        (&*format!("{swapped} (ABCDEF) show"), "®®©©™™", "SRGCWT"),
        (&*format!("{swapped} (\\322\\342\\323\\343\\324\\344) show"), "®®©©™™", "SRGCWT"),
        (&*format!("{} (A\\322) show", encoded(["registered", "a", "b", "c", "d", "e"])), "®®", "RR"),
        ("/registersans glyphshow /registerserif glyphshow /trademarksans glyphshow /mu glyphshow", "®®™µ", "SRWM"),
    ] {
        assert_eq!(drawn_in("Symbol,Signs", show), (text.to_string(), gids(letters)), "{show}");
    }

    // A sign keeps the form it is shown in when `kshow`'s procedure then gives its code another name. The
    // moves keep both signs in one line of type, put them into two, and set each by itself.
    for step in ["0 0", "-40 0", "0 5"] {
        let changed = format!("currentfont /Encoding get 65 /registerserif put {step} rmoveto");
        let show = format!("{swapped} 70 60 moveto {{pop pop {changed}}} (AD) kshow");
        assert_eq!(drawn_in("Symbol,Signs", &show), ("®©".to_string(), gids("SC")), "{step}");
    }
    // The encoding is the one that the procedure changed, for what is shown next.
    let show = format!("{swapped} {{pop pop currentfont /Encoding get 65 /registerserif put}} (AD) kshow (A) show");
    assert_eq!(drawn_in("Symbol,Signs", &show), ("®©®".to_string(), gids("SCR")));

    // A CMap asks for glyphs by names that the encoding of the font has no code for, then for a glyph by its
    // code. The name at code 0 is that of another form.
    let show = format!(
        "{} currentfont /Encoding get 0 /registerserif put \
         /CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Signs-H def /CMapType 1 def /WMode 0 def \
         1 begincodespacerange <00> <ff> endcodespacerange 0 usefont 1 beginbfchar <04> <D2> endbfchar \
         1 beginbfrange <01> <03> [/registersans /copyrightsans /trademarksans] endbfrange \
         endcmap CMapName currentdict /CMap defineresource pop end end \
         /SignsByName /Signs-H [currentfont] composefont setfont <01020304> show",
        encoded(["registerserif", "a", "b", "c", "d", "e"])
    );
    assert_eq!(drawn_in("Symbol,Signs", &show), ("®©™®".to_string(), gids("SGWR")));

    // A Symbol font with a Unicode character map has the forms of a sign at characters for private use.
    let forms = [('®', 'r'), ('\u{F6DA}', 'R'), ('\u{F8E8}', 'S'), ('™', 't'), ('\u{F6DB}', 'T'), ('©', 'c'), ('µ', 'M')];
    assert_eq!(db.add_font(remapped_source_sans("Symbol Forms", "Symbol,Forms", &forms).unwrap()), 1);
    assert_eq!(drawn_in("Symbol,Forms", "(\\322\\342\\324\\343m) show"), ("®®™©µ".to_string(), gids("RSTcM")));
    // A form that this font lacks is drawn with its glyph for the sign.
    assert_eq!(drawn_in("Symbol,Forms", &format!("{swapped} (\\322\\342\\323\\343\\324\\344) show")), ("®®©©™™".to_string(), gids("SRcctT")));

    // A right-to-left letter between two signs turns them round, each with the glyph of its own code.
    let names = encoded(["registersans", "afii57664", "registerserif", "a", "b", "c"]);
    let r = super::tests::read(&format!("/Symbol,Signs findfont 20 scalefont setfont 10 60 moveto {names} (ABC) show"));
    let mut signs = vec![];
    r.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            let text = t.plain_text();
            let glyphs = vectorcraft_text::layout(db, t).glyphs;
            signs.extend(glyphs.iter().filter(|g| text[g.byte..].starts_with('®')).map(|g| (g.byte, g.gid)));
        }
    });
    signs.sort_unstable();
    assert_eq!(signs, [(0, gids("R")[0]), ("®א".len(), gids("S")[0])]);

    // The current point moves by the advance of the glyph shown.
    let style = vectorcraft_doc::CharStyle { font_family: "Source Sans 3".into(), size: 20.0, ..Default::default() };
    let sign = vectorcraft_doc::TextObject::point(kurbo::Point::ZERO, "M", style);
    let advance: f64 = vectorcraft_text::layout(db, &sign).glyphs.iter().map(|g| g.advance).sum();
    let r = super::tests::read("/Symbol,Signs findfont 20 scalefont setfont 10 60 moveto (m) show currentpoint 5 5 rectfill");
    let drawn = super::tests::objects(&r.document);
    assert_eq!(drawn.len(), 2);
    let square = super::tests::bounds(&drawn[1]).x0;
    assert!((square - 10.0 - advance).abs() < 0.01, "the square is at {square}, the sign is {advance} wide");
}

/// A family can hold hyphens: the name splits before the part that names the style, not at its
/// first hyphen, and a name with several hyphens and no such part is all family (#13177).
#[test]
fn a_missing_font_keeps_the_hyphenated_part_of_its_family() {
    assert_eq!(crate::family_style("28-Days-Later-Regular"), ("28 Days Later".to_string(), "Regular".to_string()));
    assert_eq!(crate::family_style("Zed-Grotesk-BoldItalic"), ("Zed Grotesk".to_string(), "Bold Italic".to_string()));
    // No part names a style: a name with one hyphen splits at it, as before; one with more is all
    // family, in Regular.
    assert_eq!(crate::family_style("MyriadPro-BoldCond"), ("Myriad Pro".to_string(), "Bold Condensed".to_string()));
    assert_eq!(crate::family_style("Black-Ops-One"), ("Black Ops One".to_string(), "Regular".to_string()));
    // Shown type and the `.ai` text readers name the font the same way. With 28 Days Later
    // installed, the family comes in its installed spelling and the PostScript name is kept as
    // well, so only the family, ignoring case, and the style are compared. The made-up names are
    // installed nowhere and are kept, since their family and style don't give the hyphens back.
    let (family, style, _, _) = crate::import::text::document_font_kept("28-Days-Later-Regular", None, None);
    assert!(family.eq_ignore_ascii_case("28 Days Later"), "{family}");
    assert_eq!(style, "Regular");
    for name in ["Zqx-Hyphen-Fixture-Regular", "Zqx-Hyphen-Fixture"] {
        assert_eq!(
            crate::import::text::document_font_kept(name, None, None),
            ("Zqx Hyphen Fixture".to_string(), "Regular".to_string(), None, Some(name.to_string())),
            "{name}"
        );
    }
}

/// A face of that exact PostScript name gives its own family and style, however the name splits
/// (a family can hold hyphens, as Rounded-X M+ 1c's `rounded-x-mplus-1c-black` does).
#[test]
fn an_installed_face_of_the_postscript_name_names_the_font() {
    assert_eq!(crate::family_style("ABCDEF+SourceSans3-Semibold"), ("Source Sans 3".to_string(), "Semibold".to_string()));
}

/// The PostScript name and version of the face each `show` of a program that sets `fonts` in turn
/// draws its type in.
fn faces_shown(fonts: &[&str]) -> Vec<(String, String)> {
    let body: String = fonts.iter().map(|f| format!("/{f} findfont 12 scalefont setfont 10 20 moveto (Hi) show\n")).collect();
    let eps = format!("%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n{body}showpage\n%%EOF\n");
    let r = import(eps.as_bytes()).unwrap();
    let mut faces = vec![];
    r.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            let face = FontDb::global().style_face(&t.runs[0].style).unwrap();
            faces.push((face.postscript_name(), face.version.clone()));
        }
    });
    faces
}

/// A font the file only names has a `FontInfo` with the installed font's underline, which programs
/// read to draw one: what followed was left out (#14528).
#[test]
fn fonts_only_named_say_where_their_underline_is() {
    use super::tests::{check, read};
    let font = vectorcraft_text::test_fonts::named_copy(false, ("Underlined Sans", "Bold", "Version 1.000", "UnderlinedSans-Bold")).unwrap();
    assert_eq!(FontDb::global().add_font(font), 1);
    let info = |cond: &str| check(&format!("/UnderlinedSans-Bold findfont /FontInfo get {cond}"));
    // The font's `post` table: a line 50 units thick whose top is 50 under the baseline, of 1000 an
    // em. PostScript gives its middle, where a stroke draws it.
    info("dup /UnderlineThickness get 50 sub abs 0.01 lt exch /UnderlinePosition get 75 add abs 0.01 lt and");
    info("dup /FamilyName get (Underlined Sans) eq exch /FullName get (Underlined Sans Bold) eq and");
    info("/Weight get (Bold) eq");
    // Also in a font that isn't installed, and after `scalefont`.
    check("/NowhereSans-Bold findfont 12 scalefont /FontInfo get dup /UnderlinePosition get 0 lt exch /FamilyName get (Nowhere Sans) eq and");

    let r = read(
        "/Helvetica findfont 30 scalefont setfont currentfont /FontInfo get /UnderlineThickness get pop \
         0 0 1 setrgbcolor 10 20 80 60 rectfill",
    );
    assert_eq!(super::tests::all(&r.document).iter().filter(|n| matches!(n.kind, NodeKind::Path { .. })).count(), 1);
}

/// The names a `FontInfo` copies count against the memory limit: with most of it used up, a few fonts
/// of a long name reach it.
#[test]
fn font_infos_of_long_names_use_up_the_memory_budget() {
    let r = super::tests::read(
        "0 0 10 10 rectfill 250 { 4194304 string pop } repeat /n 1000000 string cvn def \
         3 { n findfont pop n undefinefont } repeat",
    );
    assert!(r.warnings.iter().any(|w| w.contains("uses too much memory")), "{:?}", r.warnings);
}

/// Type a PostScript program sets is drawn in the installed face of exactly the font's PostScript
/// name, as type from a text document is: not another family spelled alike but for case and
/// punctuation, nor a face whose name differs only in case and loads first.
#[test]
fn shown_type_takes_the_face_of_its_exact_postscript_name() {
    use vectorcraft_text::test_fonts::named_copy;
    for (inter, names) in [
        (true, ("FUZZSHOW INK", "Regular", "Version 1.000", "FUZZSHOWINK-Regular")),
        (false, ("Fuzzshow/Ink", "Regular", "Version 1.000", "FuzzshowInk")),
        (true, ("CASESHOW INK", "Regular", "Version 1.000", "CASESHOWINK")),
        (false, ("Caseshow Ink", "Regular", "Version 2.000", "CaseshowInk")),
    ] {
        assert_eq!(FontDb::global().add_font(named_copy(inter, names).unwrap()), 1, "{names:?}");
    }
    let names: Vec<String> = faces_shown(&["FuzzshowInk", "CaseshowInk", "CASESHOWINK"]).into_iter().map(|f| f.0).collect();
    assert_eq!(names, ["FuzzshowInk", "CaseshowInk", "CASESHOWINK"]);
}

/// A PostScript name that differs from an installed face's in punctuation alone is another font
/// unless the font record's version is that face's. Type keeps the name and uses the split family
/// and style when they resolve exactly, or the normalized match when the file or installed name
/// omits punctuation (#12937). A case change or subset prefix still identifies the face. With no
/// installed fallback, a name is kept only when the split family and style don't give it back. A
/// variable font's named instance is the face only under one of its own names.
#[test]
fn a_name_that_differs_in_punctuation_alone_is_kept_as_another_font() {
    use vectorcraft_text::test_fonts::{VARIABLE_FAMILY, named_copy, variable_font};
    assert_eq!(FontDb::global().add_font(named_copy(false, ("Keptname Sans", "Bold", "1.0", "KeptnameSansBold")).unwrap()), 1);
    let font = |name: &str, version: Option<&str>| crate::import::text::document_font_kept(name, version, None);
    let kept = |name: &str| ("Keptname Sans".to_string(), "Bold".to_string(), None, Some(name.to_string()));
    let face = ("Keptname Sans".to_string(), "Bold".to_string(), None, None);
    assert_eq!(font("KeptnameSans-Bold", None), kept("KeptnameSans-Bold"));
    assert_eq!(font("ABCDEF+KeptnameSans-Bold", None), kept("KeptnameSans-Bold"));
    assert_eq!(font("KeptnameSans-Bold", Some("9.9")), kept("KeptnameSans-Bold"));
    assert_eq!(font("KeptnameSans-Bold", Some("1.0")), face);
    assert_eq!(font("KeptnameSansBold", None), face);
    assert_eq!(font("keptnamesansbold", None), face);
    assert_eq!(font("KeptnameNowhere-Bold", None).3, None);
    let nowhere = |style: &str, name: &str| ("Keptname Nowhere".to_string(), style.to_string(), None, Some(name.to_string()));
    assert_eq!(font("ABCDEF+KeptnameNowherePS-BoldMT", None), nowhere("Bold", "KeptnameNowherePS-BoldMT"));
    assert_eq!(font("KeptnameNowhere-Regular", None), nowhere("Regular", "KeptnameNowhere-Regular"));
    // Not a PostScript name: the family and style as a `.ai` save joins them.
    assert_eq!(font("Keptname Nowhere-Bold", None).3, None);

    assert_eq!(FontDb::global().add_font(named_copy(false, ("Splitname Display", "Regular", "1.0", "SplitnameSansBold")).unwrap()), 1);
    assert_eq!(FontDb::global().add_font(named_copy(false, ("Splitname Sans", "Bold", "1.0", "SplitnameSans-Heavy")).unwrap()), 1);
    assert_eq!(font("SplitnameSans-Bold", None), ("Splitname Sans".into(), "Bold".into(), None, Some("SplitnameSans-Bold".into())));

    assert_eq!(FontDb::global().add_font(named_copy(false, ("Splitlone Display", "Regular", "1.0", "SplitloneSansBold")).unwrap()), 1);
    assert_eq!(font("SplitloneSans-Bold", None), ("Splitlone Display".into(), "Regular".into(), None, Some("SplitloneSans-Bold".into())));

    assert_eq!(FontDb::global().add_font(named_copy(false, ("Revname Sans", "Bold", "1.0", "RevnameSans-Bold")).unwrap()), 1);
    assert_eq!(font("RevnameSansBold", None), ("Revname Sans".into(), "Bold".into(), None, Some("RevnameSansBold".into())));

    FontDb::global().add_font(variable_font().unwrap());
    assert_eq!(font("VaritestSansBold", None), (VARIABLE_FAMILY.into(), "Bold".into(), None, Some("VaritestSansBold".into())));
    assert_eq!(font("varitestsans-bold", None), (VARIABLE_FAMILY.into(), "Bold".into(), None, None));
}

#[test]
fn a_retained_postscript_name_keeps_the_version_of_its_fallback() {
    use vectorcraft_text::test_fonts::named_copy;

    let db = FontDb::global();
    let family = "Kept Version Fixture";
    assert_eq!(db.add_font(named_copy(true, (family, "Regular", "Version 1.000", "KeptVersionDefault")).unwrap()), 1);
    assert_eq!(db.add_font(named_copy(false, (family, "Regular", "Version 2.000", "KeptVersionOddFace")).unwrap()), 1);
    assert_eq!(db.face(family, "Regular").unwrap().version, "Version 1.000");
    let name = "KeptVersion-OddFace";
    assert_eq!(
        crate::import::text::document_font_kept(name, None, None),
        (family.into(), "Regular".into(), Some("Version 2.000".into()), Some(name.into()))
    );
    assert_eq!(faces_shown(&[name]), [("KeptVersionOddFace".into(), "Version 2.000".into())]);
}

/// Type a PostScript program shows in a font no installed face has, whose family and style are
/// another installed font's, keeps the font's name and is named in a warning with the font it
/// shows in (#12937).
#[test]
fn shown_type_in_another_font_of_the_same_family_and_style_is_named_in_a_warning() {
    use vectorcraft_text::test_fonts::named_copy;
    assert_eq!(FontDb::global().add_font(named_copy(false, ("Keptshow Sans", "Bold", "1.0", "KeptshowSansBold")).unwrap()), 1);
    let eps = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n\
               /KeptshowSans-Bold findfont 12 scalefont setfont 10 20 moveto (Hi) show\nshowpage\n%%EOF\n";
    let r = import(eps.as_bytes()).unwrap();
    let mut kept = vec![];
    r.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            kept.push((t.runs[0].style.font_family.clone(), t.runs[0].style.font_postscript.clone()));
        }
    });
    assert_eq!(kept, [("Keptshow Sans".to_string(), Some("KeptshowSans-Bold".to_string()))]);
    let note = format!("{}: KeptshowSans-Bold (Keptshow Sans Bold)", vectorcraft_text::OTHER_FACES_NOTE);
    assert!(r.warnings.contains(&note), "{:?}", r.warnings);
}

/// A font the file only names lists the glyphs type in it can show in its `CharStrings`: prologs
/// look a glyph up there before they set any type, as MATLAB's does to find the fonts that take a
/// Latin encoding, and everything after that was left out (#14324). The Symbol font and a font
/// without the glyph don't list it, and a re-encoded copy keeps the list.
#[test]
fn fonts_only_named_list_the_glyphs_they_have() {
    use super::tests::{check, program_warnings, read};
    let roman = "/isroman {findfont /CharStrings get /Agrave known} def";
    let r = read(&format!(
        "{roman} 10 10 80 20 rectfill /SourceSans3-Regular isroman pop /SourceSans3-Regular findfont 12 scalefont setfont 10 60 moveto (Figure 1) show"
    ));
    let mut shown = vec![];
    r.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            shown.push(t.plain_text());
        }
    });
    assert_eq!(shown, ["Figure 1"]);
    assert!(program_warnings(&r.warnings).is_empty(), "{:?}", r.warnings);

    let few = vectorcraft_text::test_fonts::limited_font("Listed Few", "ListedFew-Regular", "A€").unwrap();
    assert_eq!(FontDb::global().add_font(few), 1);
    check(&format!("{roman} /SourceSans3-Regular isroman /Symbol isroman not and /ZapfDingbats isroman not and /ListedFew-Regular isroman not and"));
    let has = |font: &str, glyph: &str| check(&format!("/{font} findfont /CharStrings get /{glyph} known"));
    for (font, glyph) in [("ListedFew-Regular", "Euro"), ("ListedFew-Regular", ".notdef"), ("ListedFew-Regular", "A")] {
        has(font, glyph);
    }
    // Symbol lists its own names, where the installed font has their characters.
    let greek = vectorcraft_text::test_fonts::limited_font("Symbol Listed", "Symbol,Listed", "αA").unwrap();
    assert_eq!(FontDb::global().add_font(greek), 1);
    check("/Symbol,Listed findfont /CharStrings get dup /alpha known exch dup /A known not exch /beta known not and and");
    // No glyph a name can't set type in.
    check("/SourceSans3-Regular findfont /CharStrings get /nosuchglyph known not");
    check(&format!(
        "{roman} /SourceSans3-Regular findfont dup length dict begin {{ 1 index /FID ne {{ def }} {{ pop pop }} ifelse }} forall currentdict end \
         /Copy exch definefont pop /Copy isroman"
    ));
    // Names that only the Adobe Glyph List has.
    has("SourceSans3-Regular", "afii10017");
    check("/SourceSans3-Regular findfont /CharStrings get /ccaron get length 0 eq");
    let strings = "/SourceSans3-Regular findfont /CharStrings get";
    check(&format!("{strings} dup /afii10017 undef /afii10017 known not"));
    check(&format!("save {strings} /afii10017 undef restore {strings} /afii10017 known"));
    check(&format!("{strings} begin /afii10017 load length 0 eq /afii10017 where {{ {strings} eq }} {{ false }} ifelse and end"));
    check("/ListedFew-Regular findfont /CharStrings get /afii10017 known not");
    check("/SourceSans3-Regular findfont /FontInfo get /afii10017 known not");
    // A program that changes one font's list changes no other font's.
    check(&format!(
        "{roman} /SourceSans3-Regular findfont /CharStrings get /Agrave undef /SourceSans3-Regular isroman not /ABCDEF+SourceSans3-Regular isroman and"
    ));
}

/// Resolve glyph names on demand in dictionary stack order.
#[test]
fn listed_glyphs_follow_dictionary_stack_order() {
    use super::tests::check;
    let setup = "/afii10017 42 def /glyphs /SourceSans3-Regular findfont /CharStrings get def";
    check(&format!(
        "{setup} glyphs begin 4 dict begin /afii10017 load length 0 eq afii10017 length 0 eq and \
         /afii10017 where {{ glyphs eq }} {{ false }} ifelse and end end /afii10017 load 42 eq and"
    ));
    check(&format!(
        "{setup} glyphs begin 4 dict begin /afii10017 99 def /afii10017 load 99 eq end \
         /afii10017 17 store glyphs /afii10017 get 17 eq and end /afii10017 load 42 eq and"
    ));
    check(&format!("{setup} glyphs begin glyphs /afii10017 undef /afii10017 load 42 eq end"));
    check(&format!("{setup} glyphs begin cleardictstack 4 dict begin /afii10017 load 42 eq end"));
}

/// Charge extra lookup work only for stacked glyph dictionaries.
#[test]
fn only_stacked_glyph_dictionaries_add_lookup_work() {
    use super::obj::Op;
    use super::tests_strings::cost;
    let setup = "/glyphs /SourceSans3-Regular findfont /CharStrings get def";
    let ordinary = cost("4 dict begin /afii10017", Op::Where);
    assert_eq!(cost(&format!("{setup} 4 dict begin /afii10017"), Op::Where), ordinary);
    assert!(cost(&format!("{setup} glyphs begin /afii10017"), Op::Where) > ordinary);
}

/// `glyphshow` sets the character a glyph's name says, in a font the file only names and, by the
/// font's own glyph of that name, in one it carries.
#[test]
fn glyphshow_sets_the_character_its_name_says() {
    let shown = |program: &str| {
        let r = super::tests::read(program);
        let mut shown = vec![];
        r.document.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                shown.push(t.plain_text());
            }
        });
        shown
    };
    let set = "findfont 12 scalefont setfont 10 60 moveto";
    assert_eq!(shown(&format!("/SourceSans3-Regular {set} /Agrave glyphshow /A glyphshow /.notdef glyphshow /hyphen glyphshow")), ["À", "A", "-"]);
    assert_eq!(shown(&format!("/Symbol {set} /alpha glyphshow /perpendicular glyphshow")), ["α", "⊥"]);
    assert_eq!(shown(&format!("/SourceSans3-Regular {set} /afii10049 glyphshow /ccaron glyphshow /f_f_i glyphshow")), ["Я", "č", "ffi"]);
    let (h, _) = super::tests_composite::glyph('H');
    let carried = super::tests_type42::font(&[h]);
    assert_eq!(shown(&format!("{carried} /Plain42 {set} /g1 glyphshow")), ["H"]);
    // The Cyrillic letter that looks like it.
    let cyrillic = carried.replace("/g1 ", "/afii10031 ");
    assert_eq!(shown(&format!("{cyrillic} /Plain42 {set} /afii10031 glyphshow (\\001) show")), ["Н", "Н"]);
}

/// `glyphshow` of a name that says no character shows nothing in a font the file only names and doesn't move
/// the point, along a line or down a column, also in a `cshow` procedure. It warns where the type is painted.
/// `.notdef` gives no warning and `bullet` is still a bullet.
#[test]
fn glyphshow_leaves_out_a_name_that_says_no_character() {
    let named = "/SourceSans3-Regular findfont 12 scalefont setfont";
    let japanese = "/X /90ms-RKSJ-H [/Ryumin-Light] composefont 12 scalefont setfont";
    let vertical = "/X /90ms-RKSJ-V [/Ryumin-Light] composefont 12 scalefont setfont";
    for set in [named, japanese, vertical] {
        for (device, glyph, text, warnings) in
            [("", "/NoSuchGlyph", "", 1), ("nulldevice", "/NoSuchGlyph", "", 0), ("", "/.notdef", "", 0), ("", "/bullet", "•", 0)]
        {
            let r = super::tests::read(&format!("0 0 5 5 rectfill {device} {set} 10 60 moveto {glyph} glyphshow"));
            let mut shown = String::new();
            r.document.walk(|n| {
                if let NodeKind::Text(t) = &n.kind {
                    shown.push_str(&t.plain_text());
                }
            });
            assert_eq!(shown, text, "{set} {device} {glyph}");
            let left_out = r.warnings.iter().filter(|w| *w == super::text::NO_NOTDEF).count();
            assert_eq!(left_out, warnings, "{set} {device} {glyph}: {:?}", r.warnings);
        }
        for shown in ["/NoSuchGlyph glyphshow", "{pop pop pop /NoSuchGlyph glyphshow} <93fa> cshow"] {
            let stays = format!("gsave {set} 10 60 moveto {shown} currentpoint grestore 60 sub abs 0.01 lt exch 10 sub abs 0.01 lt and");
            super::tests::check_warned(&stays, &[super::text::NO_NOTDEF]);
        }
    }
}
