//! The headers and footers of a placed or opened Word document: text after its text and notes, each
//! one once.

use serde_json::json;
use vectorcraft_doc::NodeKind;

use super::docx_notes::{FOOTNOTES, UNFOUND, note, notes_part, reference};
use super::docx_pictures::{
    ART, BLUE, BOXES, RED, TRANSITIONAL, alternate, boxed, images, inline, main_part, paragraph, place, run, session, symbol, words,
};
use super::links::png;
use crate::*;

pub(super) const HEADERS: &str = "the Word document's headers and footers were placed after its text, each one once";
const UNUSED: &str = "the Word document's headers and footers for first or even pages that no section uses were left out";

/// A reference of a section's properties to the header or footer (`kind`) `id` for the pages `page`.
fn refers(kind: &str, page: &str, id: &str) -> String {
    format!(r#"<w:{kind}Reference w:type="{page}" r:id="{id}"/>"#)
}

/// The last paragraph of a section with the properties `inside`, holding `text`.
fn section(inside: &str, text: &str) -> String {
    format!("<w:p><w:pPr><w:sectPr>{inside}</w:sectPr></w:pPr>{}</w:p>", words(text))
}

/// The properties `inside` of the last section.
fn last(inside: &str) -> String {
    format!("<w:sectPr>{inside}</w:sectPr>")
}

/// The relationship `id` of a header or footer (`kind`) with the part `target`.
fn relationship(kind: &str, id: &str, target: &str) -> String {
    format!(r#"<Relationship Id="{id}" Type="{}/{kind}" Target="{target}"/>"#, TRANSITIONAL[2])
}

/// A document of `body` with the relationships `rels` and the parts `files`.
fn package(body: &str, rels: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
    let (main, rels) = (main_part(body), format!("<Relationships>{rels}</Relationships>"));
    let mut all = vec![("word/document.xml", main.as_bytes()), ("word/_rels/document.xml.rels", rels.as_bytes())];
    all.extend(files);
    cmd::fileio::zip::store(&all).unwrap()
}

/// A document of `body` with the settings `settings` and the headers and footers `parts`: each one's
/// relationship, whose first letter is that of its kind, and its text.
fn document(body: &str, settings: &str, parts: &[(&str, &str)]) -> Vec<u8> {
    let mut rels = String::new();
    let mut files = vec![("word/settings.xml".to_string(), notes_part("settings", settings))];
    for (id, text) in parts {
        let (kind, root) = if id.starts_with('f') { ("footer", "ftr") } else { ("header", "hdr") };
        rels.push_str(&relationship(kind, id, &format!("{id}.xml")));
        files.push((format!("word/{id}.xml"), notes_part(root, &paragraph(&words(text)))));
    }
    let files: Vec<(&str, &[u8])> = files.iter().map(|(name, xml)| (name.as_str(), xml.as_bytes())).collect();
    package(body, &rels, &files)
}

/// The text and the warnings of `docx` placed.
fn placed(docx: &[u8]) -> (String, Vec<String>) {
    let (t, warnings) = place(&mut session(), docx);
    (t.plain_text(), warnings)
}

/// Section after section, the headers and then the footers of the first page, odd pages and even
/// pages follow the text and its notes, whether the document is placed or opened. One that a later
/// section takes from the one before, or refers to again, is placed once.
#[test]
fn headers_and_footers_follow_the_text_section_after_section() {
    let first = [
        refers("footer", "default", "f1"),
        refers("header", "even", "h3"),
        refers("header", "default", "h2"),
        refers("footer", "first", "f2"),
        refers("header", "first", "h1"),
        "<w:titlePg/>".to_string(),
    ]
    .concat();
    let second = [refers("header", "default", "h4"), refers("footer", "default", "f1"), "<w:titlePg/>".to_string()].concat();
    let body = [section(&first, "One"), section("", "Two"), paragraph(&words("Three")), last(&second)].concat();
    let parts = [("h1", "First"), ("h2", "Odd"), ("h3", "Even"), ("h4", "Last"), ("f1", "Foot"), ("f2", "First foot")];
    let docx = document(&body, "<w:evenAndOddHeaders/>", &parts);
    let text = "One\nTwo\nThree\nFirst\nOdd\nEven\nFirst foot\nFoot\nLast";
    assert_eq!(placed(&docx), (text.to_string(), vec![HEADERS.to_string()]));
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"name": "headers.docx", "dataBase64": vectorcraft_format::base64_encode(&docx)})).unwrap();
    assert_eq!(r["warnings"], json!([HEADERS]));
    let mut opened = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            opened.push(t.plain_text());
        }
    });
    assert_eq!(opened, [text]);
}

/// A first page's header is placed only when a section that has it, or takes it from the section
/// before, has a different first page, and an even page's only when the settings give even pages their
/// own. The others are left out with a warning when they have text.
#[test]
fn headers_of_first_and_even_pages_place_only_when_a_section_uses_them() {
    let all = [refers("header", "first", "h1"), refers("header", "default", "h2"), refers("header", "even", "h3")].concat();
    let parts = [("h1", "First"), ("h2", "Odd"), ("h3", "Even")];
    let title = |inside: &str| format!("{all}{inside}");
    let (even, not_even) = ("<w:evenAndOddHeaders/>", r#"<w:evenAndOddHeaders w:val="0"/>"#);
    let before = format!("<w:sectPrChange><w:sectPr>{}<w:titlePg/></w:sectPr></w:sectPrChange>", refers("header", "default", "h1"));
    // The properties of the first section and the last, the settings, the text after the main text and
    // whether something is left out.
    let cases = [
        (title(""), "", "", "Odd", true),
        (title(r#"<w:titlePg w:val="false"/>"#), "", not_even, "Odd", true),
        (title("<w:titlePg/>"), "", "", "First\nOdd", true),
        (title(""), "", even, "Odd\nEven", true),
        (title("<w:titlePg/>"), "", even, "First\nOdd\nEven", false),
        // The last section takes the first page's header from the one before it, whose pages show the
        // others first.
        (title(""), "<w:titlePg/>", even, "Odd\nEven\nFirst", false),
        (title(""), "<w:titlePg/>", "", "Odd\nFirst", true),
        // What a section had before a tracked change is not read.
        (title(&before), "", "", "Odd", true),
    ];
    for (first, second, settings, after, unused) in cases {
        let body = [section(&first, "One"), paragraph(&words("Two")), last(second)].concat();
        let mut warnings = vec![HEADERS];
        warnings.extend(unused.then_some(UNUSED));
        let (text, found) = placed(&document(&body, settings, &parts));
        assert_eq!(text, format!("One\nTwo\n{after}"), "{first} {second} {settings}");
        assert_eq!(found, warnings, "{first} {second} {settings}");
    }
    // One without text is left out without a warning.
    let body = [paragraph(&words("Text")), last(&refers("header", "first", "h1"))].concat();
    assert_eq!(placed(&document(&body, "", &[("h1", " ")])), ("Text".to_string(), vec![]));
    // One that no page of the first section shows is placed where a later section shows it.
    let first = [refers("header", "first", "h1"), refers("header", "default", "h2")].concat();
    let body = [section(&first, "One"), paragraph(&words("Two")), last(&refers("header", "default", "h1"))].concat();
    assert_eq!(placed(&document(&body, "", &parts)), ("One\nTwo\nOdd\nFirst".to_string(), vec![HEADERS.to_string()]));
}

/// A header holds what the main text can: formatting, tables, revisions, page numbers as the results
/// of their fields, and pictures of its own part's relationships. Its text boxes come after all the
/// headers and footers, and a reference to a note in it is left out.
#[test]
fn headers_hold_what_the_main_text_holds() {
    let field = |kind: &str| run(&format!(r#"<w:fldChar w:fldCharType="{kind}"/>"#));
    let page = [field("begin"), run("<w:instrText> PAGE </w:instrText>"), field("separate"), words("3"), field("end")].concat();
    let cell = |text: &str| format!("<w:tc>{}</w:tc>", paragraph(&words(text)));
    let head = [
        run(r#"<w:rPr><w:b/></w:rPr><w:t xml:space="preserve">Page </w:t>"#),
        page,
        reference("footnote", 1),
        run(&boxed(&paragraph(&[words("Side "), run(&inline("rId1", (20, 10)))].concat()))),
    ]
    .concat();
    let head = [paragraph(&head), format!("<w:tbl><w:tr>{}{}</w:tr></w:tbl>", cell("A"), cell("B"))].concat();
    let foot = [
        format!(r#"<w:fldSimple w:instr=" PAGE ">{}</w:fldSimple>"#, words("4")),
        format!("<w:ins>{}</w:ins><w:del>{}</w:del>", words(" new"), words(" old")),
    ]
    .concat();
    let foot = [paragraph(&foot), paragraph(&run(&inline("rId1", (30, 10))))].concat();
    let (head, foot, notes) = (notes_part("hdr", &head), notes_part("ftr", &foot), notes_part("footnotes", &note("footnote", 1, "Note")));
    let own = |target: &str| format!(r#"<Relationships><Relationship Id="rId1" Type="image" Target="{target}"/></Relationships>"#);
    let (head_rels, foot_rels) = (own("red.png"), own("blue.png"));
    let (red, blue) = (png(20, 10, RED), png(30, 10, BLUE));
    let files = [
        ("word/head.xml", head.as_bytes()),
        ("word/_rels/head.xml.rels", head_rels.as_bytes()),
        ("word/foot.xml", foot.as_bytes()),
        ("word/_rels/foot.xml.rels", foot_rels.as_bytes()),
        ("word/footnotes.xml", notes.as_bytes()),
        ("word/red.png", red.as_slice()),
        ("word/blue.png", blue.as_slice()),
    ];
    let ends = last(&[refers("header", "default", "h"), refers("footer", "default", "f")].concat());
    let body = [paragraph(&[words("Body"), reference("footnote", 1)].concat()), ends].concat();
    let rels = [relationship("header", "h", "head.xml"), relationship("footer", "f", "foot.xml")].concat();
    let mut s = session();
    let (t, warnings) = place(&mut s, &package(&body, &rels, &files));
    assert_eq!(t.plain_text(), format!("Body1\n1 Note\nPage 3\nA\tB\n4 new\n{ART}\nSide {ART}"));
    assert_eq!(warnings, [BOXES, FOOTNOTES, UNFOUND, HEADERS]);
    let bold: Vec<&str> = t.runs.iter().filter(|r| r.style.font_style == "Bold").map(|r| r.text.trim()).collect();
    assert_eq!(bold, ["Page"]);
    // The pictures in the order of the text.
    let widths = ["Picture", "Picture 2"].map(|name| images(&symbol(&s, name)).iter().map(|image| image.width).collect::<Vec<_>>());
    assert_eq!(widths, [[30], [20]], "each picture is that of its own part's relationship");
}

/// The lists of the main text start again in each header or footer and in its text boxes, a list
/// instance with a start of its own at that start.
#[test]
fn lists_start_again_in_each_header_and_footer() {
    let numbering = format!(
        concat!(
            r#"<w:numbering xmlns:w="{}"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/>"#,
            r#"<w:suff w:val="space"/><w:lvlText w:val="%1)"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>"#,
            r#"<w:num w:numId="2"><w:abstractNumId w:val="1"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride></w:num>"#,
            r#"</w:numbering>"#
        ),
        TRANSITIONAL[0]
    );
    let item =
        |num: u32, inside: &str| format!(r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="{num}"/></w:numPr></w:pPr>{inside}</w:p>"#);
    let side = run(&boxed(&item(1, &words("Side"))));
    let head = notes_part("hdr", &[item(1, &[words("Head"), side].concat()), item(2, &words("Next"))].concat());
    let foot = notes_part("ftr", &item(1, &words("Foot")));
    let ends = last(&[refers("header", "default", "h"), refers("footer", "default", "f")].concat());
    let body = [item(1, &words("One")), item(2, &words("Two")), ends].concat();
    let rels = [relationship("header", "h", "head.xml"), relationship("footer", "f", "foot.xml")].concat();
    let files = [("word/numbering.xml", numbering.as_bytes()), ("word/head.xml", head.as_bytes()), ("word/foot.xml", foot.as_bytes())];
    let (text, _) = placed(&package(&body, &rels, &files));
    assert_eq!(text, "1) One\n5) Two\n1) Head\n5) Next\n1) Foot\n1) Side");
}

/// The text box of a header without other text places, with the warnings of both.
#[test]
fn a_header_with_only_a_text_box_places_its_text() {
    let header = notes_part("hdr", &paragraph(&run(&boxed(&paragraph(&words("Side"))))));
    let ends = last(&[refers("header", "default", "h"), refers("footer", "default", "f")].concat());
    let docx = package(&[paragraph(&words("Text")), ends].concat(), &relationship("header", "h", "h.xml"), &[("word/h.xml", header.as_bytes())]);
    let some = "some of the Word document's headers and footers were left out: its package names no part for one";
    assert_eq!(placed(&docx), ("Text\nSide".to_string(), [BOXES, HEADERS, some].map(str::to_string).to_vec()));
}

/// A section can end in a paragraph inserted or moved there with Track Changes. One whose paragraph
/// mark was deleted or moved away is part of the next section, which takes the headers and footers it
/// has none of its own for. The others are left out with a warning when they have text.
#[test]
fn sections_end_as_their_tracked_changes_leave_them() {
    let parts = [("h1", "First"), ("h2", "Second"), ("f1", "Foot")];
    let ends = section(&[refers("header", "default", "h1"), refers("footer", "default", "f1")].concat(), "One");
    let end = [paragraph(&words("Two")), last(&refers("header", "default", "h2"))].concat();
    let (kept, deleted) = (vec![HEADERS], vec![HEADERS, "the headers and footers of section breaks deleted from the Word document were left out"]);
    for (body, text, warnings) in [
        (ends.clone(), "One\nTwo\nFirst\nFoot\nSecond", &kept),
        (format!("<w:ins>{ends}</w:ins>"), "One\nTwo\nFirst\nFoot\nSecond", &kept),
        (format!("<w:moveTo>{ends}</w:moveTo>"), "One\nTwo\nFirst\nFoot\nSecond", &kept),
        (ends.replace("<w:sectPr>", "<w:rPr><w:del/></w:rPr><w:sectPr>"), "OneTwo\nSecond\nFoot", &deleted),
        (ends.replace("<w:sectPr>", "<w:rPr><w:moveFrom/></w:rPr><w:sectPr>"), "OneTwo\nSecond\nFoot", &deleted),
    ] {
        let (found, said) = placed(&document(&[body.clone(), end.clone()].concat(), "", &parts));
        assert_eq!(found, text, "{body}");
        assert_eq!(&said, warnings, "{body}");
    }
    // The last section has no properties of its own.
    let body = [ends.replace("<w:sectPr>", "<w:rPr><w:del/></w:rPr><w:sectPr>"), paragraph(&words("Two"))].concat();
    assert_eq!(placed(&document(&body, "", &parts)), ("OneTwo\nFirst\nFoot".to_string(), vec![HEADERS.to_string()]));
}

/// A header or footer that can't be read, or that a relationship doesn't name, is left out with a
/// warning, and the rest places.
#[test]
fn headers_that_cannot_be_read_are_left_out() {
    let good = notes_part("hdr", &paragraph(&words("Good")));
    let place = |properties: &str, rels: &str, extra: &[(&str, &str)]| {
        let body = [paragraph(&words("Text")), last(properties)].concat();
        let mut files = vec![("word/good.xml", good.as_bytes())];
        files.extend(extra.iter().map(|(name, xml)| (*name, xml.as_bytes())));
        placed(&package(&body, &[relationship("header", "good", "good.xml"), rels.to_string()].concat(), &files))
    };
    let good_one = refers("footer", "default", "good");
    // Why one header is left out, with another one placed and without.
    let why = |id: &str, rels: &str, extra: &[(&str, &str)]| {
        let bad = refers("header", "default", id);
        let (text, warnings) = place(&bad, rels, extra);
        assert_eq!(text, "Text");
        let [warning] = &warnings[..] else { panic!("one warning: {warnings:?}") };
        let why = warning.strip_prefix("the Word document's headers and footers were left out: ").unwrap_or_else(|| panic!("{warning}"));
        let (text, warnings) = place(&format!("{bad}{good_one}"), rels, extra);
        assert_eq!(text, "Text\nGood");
        assert_eq!(warnings, [HEADERS.to_string(), format!("some of {warning}")]);
        why.to_string()
    };
    let bad = relationship("header", "bad", "bad.xml");
    let unnamed = "its package names no part for one";
    assert_eq!(why("bad", "", &[]), unnamed);
    assert_eq!(why("", "", &[]), unnamed);
    assert_eq!(why("bad", &bad.replace("/>", r#" TargetMode="External"/>"#), &[("word/bad.xml", &good)]), unnamed);
    assert_eq!(why("bad", &bad, &[]), "its package has no `word/bad.xml`");
    assert_eq!(why("bad", &relationship("header", "bad", "document.xml"), &[]), "`word/document.xml` doesn't hold a header or a footer");
    let cut = why("bad", &bad, &[("word/bad.xml", "<w:hdr>")]);
    assert!(cut.contains("not well-formed"), "{cut}");

    // The first of two relationships with one id is read, and the first of two references of one kind.
    let both = [refers("header", "default", "good"), refers("header", "default", "bad")].concat();
    let (text, warnings) = place(&both, &[bad.clone(), relationship("header", "good", "bad.xml")].concat(), &[]);
    assert_eq!(text, "Text\nGood");
    let twice = "some of the Word document's headers and footers were left out: a section refers to two for the same pages";
    assert_eq!(warnings, [HEADERS, twice]);
    // Two references by different ids to one part leave nothing out.
    let (text, warnings) = place(&both, &relationship("header", "bad", "x/../GOOD.xml"), &[]);
    assert_eq!((text.as_str(), warnings), ("Text\nGood", vec![HEADERS.to_string()]));
    // The second one is not left out when another section shows it.
    let parts = [("h1", "One"), ("h2", "Two")];
    let both = [refers("header", "default", "h1"), refers("header", "default", "h2")].concat();
    let body = [section(&both, "Text"), last(&refers("header", "default", "h2"))].concat();
    assert_eq!(placed(&document(&body, "", &parts)), ("Text\nOne\nTwo".to_string(), vec![HEADERS.to_string()]));

    // Even pages have none of their own when the settings can't be read.
    let even = [refers("header", "even", "good"), refers("header", "default", "bad")].concat();
    let settings = relationship("settings", "s", "settings.xml");
    let other = notes_part("hdr", &paragraph(&words("Other")));
    let (text, warnings) = place(&even, &[bad, settings].concat(), &[("word/bad.xml", &other)]);
    assert_eq!(text, "Text\nOther");
    let missing = "some of the Word document's headers and footers were left out: its package has no `word/settings.xml`";
    assert_eq!(warnings, [HEADERS, UNUSED, missing]);
}

/// A header whose own text ends a section with a reference to the header is placed once, and section
/// properties in a table or a text box end no section.
#[test]
fn section_properties_outside_the_main_text_name_no_headers() {
    let again = section(&refers("header", "default", "h1"), "Head");
    let other = section(&refers("header", "default", "h2"), "Inside");
    let body = [
        format!("<w:tbl><w:tr><w:tc>{other}</w:tc></w:tr></w:tbl>"),
        paragraph(&run(&boxed(&other))),
        format!("<w:sdt><w:sdtContent>{}</w:sdtContent></w:sdt>", section(&refers("header", "default", "h1"), "Text")),
    ]
    .concat();
    let rels = ["h1", "h2"].map(|id| relationship("header", id, &format!("{id}.xml"))).concat();
    let (h1, h2) = (notes_part("hdr", &again), notes_part("hdr", &paragraph(&words("Never"))));
    let docx = package(&body, &rels, &[("word/h1.xml", h1.as_bytes()), ("word/_rels/h1.xml.rels", rels.as_bytes()), ("word/h2.xml", h2.as_bytes())]);
    assert_eq!(placed(&docx), ("Inside\n\nText\nInside\nHead".to_string(), vec![BOXES.to_string(), HEADERS.to_string()]));
}

/// A section that ends in a form of the document's text has its headers when that form is the one taken,
/// and so does one whose reference is in the form taken of its properties.
#[test]
fn a_section_that_ends_in_the_form_taken_has_its_headers() {
    let [head, never] = ["h1", "h2"].map(|id| refers("header", "default", id));
    for one in [alternate(&section(&head, "One"), &section(&never, "No")), section(&alternate(&head, &never), "One")] {
        let docx = document(&[one, paragraph(&words("Two"))].concat(), "", &[("h1", "Head"), ("h2", "Never")]);
        assert_eq!(placed(&docx), ("One\nTwo\nHead".to_string(), vec![HEADERS.to_string()]));
    }
}
