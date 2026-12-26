//! The symbol characters of a placed Word document (`w:sym`): text in the font each one names.

use vectorcraft_doc::TextObject;

use super::docx_notes::notes_part;
use super::docx_pictures::{BOXES, STRICT, TRANSITIONAL, boxed, main_part, package, paragraph, place, run, session, words};

const LEFT_OUT: &str = "the Word document's symbols whose font or character can't be read were left out";

/// The symbol `char` of `font`.
fn sym(font: &str, char: &str) -> String {
    format!(r#"<w:sym w:font="{font}" w:char="{char}"/>"#)
}

/// A run with the properties `rpr` holding `inside`.
fn formatted(rpr: &str, inside: &str) -> String {
    run(&format!("<w:rPr>{rpr}</w:rPr>{inside}"))
}

/// A font table part holding `fonts`.
fn font_table(fonts: &str) -> String {
    format!(r#"<w:fonts xmlns:w="{}">{fonts}</w:fonts>"#, TRANSITIONAL[0])
}

/// The text and the font of each run of `t`.
fn runs(t: &TextObject) -> Vec<(&str, &str)> {
    t.runs.iter().map(|r| (r.text.as_str(), r.style.font_family.as_str())).collect()
}

/// The type placed from a document of the paragraph `inside` with the parts `parts`, and the warnings.
fn placed(inside: &str, parts: &[(&str, &[u8])]) -> (TextObject, Vec<String>) {
    place(&mut session(), &package(&main_part(&paragraph(inside)), &[], parts))
}

/// A symbol is its character in the font it names, with the formatting of its run but without all
/// caps and small caps. The rest of the run keeps its own font and caps.
#[test]
fn symbols_place_as_their_characters_in_the_fonts_they_name() {
    let rpr = r#"<w:rFonts w:ascii="Georgia"/><w:b/><w:caps/><w:smallCaps/>"#;
    // U+03B1's capital is another character.
    let inside = ["<w:t>a</w:t>", &sym("Wingdings", "F0A7"), &sym("Wingdings", " f0fe "), &sym("Arial", "03B1"), "<w:t>b</w:t>"].concat();
    let body = formatted(rpr, &inside);
    for main in [main_part(&paragraph(&body)), main_part(&paragraph(&body)).replace(TRANSITIONAL[0], STRICT[0])] {
        let (t, warnings) = place(&mut session(), &package(&main, &[], &[]));
        assert_eq!(runs(&t), [("a", "Georgia"), ("\u{F0A7}\u{F0FE}", "Wingdings"), ("\u{3B1}", "Arial"), ("b", "Georgia")]);
        let caps: Vec<_> = t.runs.iter().map(|r| (r.style.all_caps, r.style.small_caps.is_some(), r.style.font_style.as_str())).collect();
        let (text, symbol) = ((true, true, "Bold"), (false, false, "Bold"));
        assert_eq!(caps, [text, symbol, symbol, text]);
        assert!(warnings.is_empty(), "{warnings:?}");
    }
}

/// The codes 0x20 to 0xFF of a symbol font are at U+F020 to U+F0FF: of the fonts that lists know, and
/// of the ones with the symbol character set in the font table.
#[test]
fn codes_of_symbol_fonts_are_in_the_private_use_area() {
    let table = font_table(concat!(
        r#"<w:font w:name="Marks"><w:altName w:val="Signs"/><w:charset w:val="02"/></w:font>"#,
        r#"<w:font w:name="Letters"><w:charset w:val="00"/></w:font><w:font w:name="Bare"/><w:font><w:charset w:val="02"/></w:font>"#,
        r#"<w:font w:name="Named"><w:charset w:val="02" w:characterSet="iso-8859-1"/></w:font>"#,
    ));
    let marked = [("Marks", "20"), ("MARKS", "00FF"), ("Marks", "0100"), ("Marks", "F041")];
    let known = [("Symbol", "61"), ("Wingdings", "62"), ("Wingdings 2", "50"), ("Wingdings 3", "70"), ("Webdings", "63")];
    let plain = [("Letters", "61"), ("Bare", "62"), ("Named", "63"), ("Unlisted", "64"), ("Letters", "F065")];
    let inside: String = marked.iter().chain(&known).chain(&plain).map(|(font, char)| sym(font, char)).collect();
    let (t, warnings) = placed(&run(&inside), &[("word/fontTable.xml", table.as_bytes())]);
    assert_eq!(t.plain_text(), "\u{F020}\u{F0FF}\u{100}\u{F041}\u{F061}\u{F062}\u{F050}\u{F070}\u{F063}abcd\u{F065}");
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// A font table that can't be read leaves the symbols of the fonts only it knows at their codes, with
/// a warning. One that no symbol needs isn't read.
#[test]
fn a_font_table_that_cannot_be_read_leaves_symbols_at_their_codes() {
    let table = "word/fontTable.xml";
    let told = |why: &str| format!("the Word document's symbols were placed without its font table: {why}");
    let needs = run(&[sym("Marks", "61"), sym("Marks", "62"), sym("Wingdings", "61")].concat());
    let (t, warnings) = placed(&needs, &[(table, b"<w:styles xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"/>")]);
    assert_eq!((t.plain_text().as_str(), warnings), ("ab\u{F061}", vec![told("`word/fontTable.xml` doesn't hold fonts")]));
    let (t, warnings) = placed(&needs, &[(table, b"<w:fonts")]);
    assert_eq!(t.plain_text(), "ab\u{F061}");
    let [warning] = &warnings[..] else { panic!("one warning: {warnings:?}") };
    assert!(warning.starts_with(&told("`word/fontTable.xml` in the Word document is not well-formed XML")), "{warning}");
    let (t, warnings) = placed(&run(&[sym("Marks", "F061"), sym("Wingdings", "61")].concat()), &[(table, b"<w:fonts")]);
    assert_eq!(t.plain_text(), "\u{F061}\u{F061}");
    assert!(warnings.is_empty(), "{warnings:?}");
    // The only symbol that needs it is left out.
    let (t, warnings) = placed(&run(&[sym("Marks", "0085"), sym("Wingdings", "61")].concat()), &[(table, b"<w:fonts")]);
    assert_eq!((t.plain_text().as_str(), warnings), ("\u{F061}", vec![LEFT_OUT.to_string()]));
}

/// The font table part is the one the main part's relationships name.
#[test]
fn the_font_table_is_the_part_the_relationships_name() {
    let table = font_table(r#"<w:font w:name="Marks"><w:charset w:val="02"/></w:font>"#);
    let main = main_part(&paragraph(&run(&sym("Marks", "61"))));
    let rels = r#"<Relationships><Relationship Id="rId1" Type="officeDocument/fontTable" Target="fonts/all.xml"/></Relationships>"#;
    let files = [("word/document.xml", main.as_str()), ("word/_rels/document.xml.rels", rels), ("word/fonts/all.xml", table.as_str())];
    let docx = |files: &[(&str, &str)]| crate::cmd::fileio::zip::store(files).unwrap();
    let (t, warnings) = place(&mut session(), &docx(&files));
    assert_eq!((t.plain_text().as_str(), warnings), ("\u{F061}", vec![]));
    let (t, warnings) = place(&mut session(), &docx(&files[..2]));
    let missing = "the Word document's symbols were placed without its font table: its package has no `word/fonts/all.xml`";
    assert_eq!((t.plain_text().as_str(), warnings), ("a", vec![missing.to_string()]));
}

/// A symbol whose font or character can't be read is left out with one warning. One in hidden or
/// deleted text or in a field's instructions is left out without a warning.
#[test]
fn symbols_that_cannot_be_read_are_left_out_with_a_warning() {
    let bad = [
        ("no font", r#"<w:sym w:char="F0A7"/>"#.to_string()),
        ("an empty font", sym(" ", "F0A7")),
        ("no character", r#"<w:sym w:font="Wingdings"/>"#.to_string()),
        ("an empty character", sym("Wingdings", "")),
        ("not hexadecimal", sym("Wingdings", "F0G7")),
        ("a sign", sym("Wingdings", "+F0A")),
        ("five digits", sym("Wingdings", "1F600")),
        ("a control character", sym("Wingdings", "000A")),
        ("a control character past 0x7F", sym("Arial", "0085")),
        ("half of a surrogate pair", sym("Wingdings", "D83D")),
    ];
    for (case, symbol) in &bad {
        let (t, warnings) = placed(&[words("a"), run(&[symbol.as_str(), symbol].concat()), words("b")].concat(), &[]);
        assert_eq!((t.plain_text().as_str(), warnings), ("ab", vec![LEFT_OUT.to_string()]), "{case}");
    }
    let field = |kind: &str| run(&format!(r#"<w:fldChar w:fldCharType="{kind}"/>"#));
    let both = run(&[sym("", "x"), sym("Wingdings", "F0A7")].concat());
    let unread = [
        words("a"),
        formatted("<w:vanish/>", &[sym("", "x"), sym("Wingdings", "F0A7")].concat()),
        format!("<w:del>{both}</w:del>"),
        field("begin"),
        both,
        field("separate"),
        run(&sym("Wingdings", "F0A8")),
        field("end"),
    ]
    .concat();
    let (t, warnings) = placed(&unread, &[]);
    assert_eq!((t.plain_text().as_str(), warnings), ("a\u{F0A8}", vec![]));
}

/// Symbols place in tables, text boxes and notes, and a note's custom mark can be one, at the
/// reference and in the note.
#[test]
fn symbols_place_in_tables_text_boxes_and_notes() {
    let mark = sym("Symbol", "F02A");
    let reference = run(&format!(r#"<w:footnoteReference w:customMarkFollows="1" w:id="1"/>{mark}"#));
    let cell = |inside: &str| format!("<w:tc>{}</w:tc>", paragraph(inside));
    let body = [
        paragraph(&[words("Text"), reference, run(&boxed(&paragraph(&run(&sym("Wingdings", "F0A7")))))].concat()),
        format!("<w:tbl><w:tr>{}{}</w:tr></w:tbl>", cell(&run(&sym("Wingdings", "F0A8"))), cell(&run(&sym("Wingdings", "F0FE")))),
    ]
    .concat();
    let note = paragraph(&[run(&mark), words(" Note")].concat());
    let notes = format!(r#"<w:footnotes xmlns:w="{}"><w:footnote w:id="1">{note}</w:footnote></w:footnotes>"#, TRANSITIONAL[0]);
    let (t, warnings) = place(&mut session(), &package(&main_part(&body), &[], &[("word/footnotes.xml", notes.as_bytes())]));
    assert_eq!(t.plain_text(), "Text\u{F02A}\n\u{F0A8}\t\u{F0FE}\n\u{F0A7}\n\u{F02A} Note");
    let marks: Vec<_> = runs(&t).into_iter().filter(|(text, _)| text.contains('\u{F02A}')).collect();
    assert_eq!(marks, [("\u{F02A}", "Symbol"), ("\u{F02A}", "Symbol")]);
    assert_eq!(warnings, [BOXES, "the Word document's footnotes were placed after its text"]);
}

/// Symbols place in headers, with the font table of the document. A header with only symbols that no
/// page shows is left out with a warning, as one with text is.
#[test]
fn symbols_place_in_headers() {
    let table = font_table(r#"<w:font w:name="Marks"><w:charset w:val="02"/></w:font>"#);
    let rels = format!(r#"<Relationships><Relationship Id="h1" Type="{}/header" Target="header1.xml"/></Relationships>"#, TRANSITIONAL[2]);
    let header = notes_part("hdr", &paragraph(&run(&[sym("Wingdings", "F0A7"), sym("Marks", "61")].concat())));
    let placed = |page: &str| {
        let section = format!(r#"<w:sectPr><w:headerReference w:type="{page}" r:id="h1"/></w:sectPr>"#);
        let main = main_part(&[paragraph(&words("Text")), section].concat());
        let files = [
            ("word/document.xml", main.as_str()),
            ("word/_rels/document.xml.rels", &rels),
            ("word/fontTable.xml", &table),
            ("word/header1.xml", &header),
        ];
        place(&mut session(), &crate::cmd::fileio::zip::store(&files).unwrap())
    };
    let (t, warnings) = placed("default");
    assert_eq!(t.plain_text(), "Text\n\u{F0A7}\u{F061}");
    let last: Vec<_> = runs(&t).into_iter().rev().take(2).collect();
    assert_eq!(last, [("\u{F061}", "Marks"), ("\u{F0A7}", "Wingdings")]);
    assert_eq!(warnings, ["the Word document's headers and footers were placed after its text, each one once"]);
    let (t, warnings) = placed("first");
    assert_eq!(t.plain_text(), "Text");
    assert_eq!(warnings, ["the Word document's headers and footers for first or even pages that no section uses were left out"]);
}

/// The type placed from a document of `body` with a numbered list, 1, and a bulleted one, 2, and the
/// warnings.
fn listed(body: &str) -> (TextObject, Vec<String>) {
    let level = |id: u32, format: &str, text: &str| {
        format!(
            r#"<w:abstractNum w:abstractNumId="{id}"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="{format}"/><w:lvlText w:val="{text}"/></w:lvl></w:abstractNum>"#
        )
    };
    let nums: String = (1..=2).map(|id| format!(r#"<w:num w:numId="{id}"><w:abstractNumId w:val="{id}"/></w:num>"#)).collect();
    let numbering =
        format!(r#"<w:numbering xmlns:w="{}">{}{}{nums}</w:numbering>"#, TRANSITIONAL[0], level(1, "decimal", "%1."), level(2, "bullet", "\u{2022}"));
    place(&mut session(), &package(&main_part(body), &[], &[("word/numbering.xml", numbering.as_bytes())]))
}

/// A paragraph of list `num` holding `runs`, whose mark is in Georgia.
fn item(num: u32, runs: &str) -> String {
    format!(
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="{num}"/></w:numPr><w:rPr><w:rFonts w:ascii="Georgia"/></w:rPr></w:pPr>{runs}</w:p>"#
    )
}

/// Whether each paragraph of `t` is in a list with numbers, and the number it is given; None for one
/// in no list.
fn lists(t: &TextObject) -> Vec<Option<(bool, Option<u32>)>> {
    t.paragraph_styles().iter().map(|p| p.list.map(|l| (l.number.is_some(), l.start))).collect()
}

/// A list draws its number in the font of the paragraph's first character, so the number before a
/// symbol font's character is text, in the font of the paragraph's mark. The list counts on after it,
/// and a bullet, which such a font doesn't have, stays the list's.
#[test]
fn the_number_before_a_symbol_is_text_in_the_marks_font() {
    let checked = [run(&sym("Wingdings", "F0FE")), words(" done")].concat();
    let (t, warnings) = listed(&[item(1, &words("one")), item(1, &checked), item(1, &words("three")), item(2, &checked)].concat());
    assert_eq!(t.plain_text(), "one\n2.\t\u{F0FE} done\nthree\n\u{F0FE} done");
    let number = t.runs.iter().find(|r| r.text.contains("2.")).map(|r| r.style.font_family.as_str());
    assert_eq!(number, Some("Georgia"));
    assert_eq!(lists(&t), [Some((true, None)), None, Some((true, Some(3))), Some((false, None))]);
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// The number is text before any text in a symbol font: a code that symbol fonts don't keep in the
/// private use area, and text that isn't a symbol.
#[test]
fn the_number_before_text_in_a_symbol_font_is_text() {
    let typed = formatted(r#"<w:rFonts w:ascii="Wingdings"/>"#, "<w:t>n</w:t>");
    let (t, warnings) = listed(&[item(1, &run(&sym("Wingdings", "2022"))), item(1, &typed), item(1, &run(&sym("Arial", "2022")))].concat());
    assert_eq!(t.plain_text(), "1.\t\u{2022}\n2.\tn\n\u{2022}");
    assert_eq!(lists(&t), [None, None, Some((true, Some(3)))]);
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// A list paragraph that goes on from one whose mark is hidden has its number at the start of their
/// line, in the font of the text there. After a symbol the number is left out, as other markers that
/// would be text in the middle of a line are.
#[test]
fn a_number_after_a_hidden_paragraph_mark_takes_the_font_its_line_starts_in() {
    let hidden = |runs: &str| format!("<w:p><w:pPr><w:rPr><w:vanish/></w:rPr></w:pPr>{runs}</w:p>");
    let symbol = run(&sym("Wingdings", "F0FE"));
    let body = [hidden(&words("Intro ")), item(1, &symbol), hidden(&[symbol.as_str(), &words(" and ")].concat()), item(1, &words("two"))];
    let (t, warnings) = listed(&body.concat());
    assert_eq!(t.plain_text(), "Intro \u{F0FE}\n\u{F0FE} and two");
    assert_eq!(lists(&t), [Some((true, None)), None]);
    assert!(warnings.is_empty(), "{warnings:?}");
}
