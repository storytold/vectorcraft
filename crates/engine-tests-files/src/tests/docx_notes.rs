//! The footnotes and endnotes of a placed or opened Word document: text after its text, with their
//! automatic marks at the reference and in the note.

use serde_json::json;
use vectorcraft_doc::{CharPosition, NodeKind};

use super::docx_pictures::{
    ART, BLUE, BOXES, RED, STRICT, TRANSITIONAL, boxed, images, inline, main_part, package, paragraph, place, run, session, symbol, words,
};
use super::links::png;
use crate::*;

pub(super) const FOOTNOTES: &str = "the Word document's footnotes were placed after its text, numbered from 1";
const ENDNOTES: &str = "the Word document's endnotes were placed after its text, numbered from i";
/// The warning about references that no note is placed for.
pub(super) const UNFOUND: &str =
    "references to footnotes that the Word document doesn't hold, or that are in a note, a header or a footer, were left out";

/// The part whose root element is `kind` (`footnotes`, `endnotes`, `hdr`, `ftr` or `settings`),
/// holding `inside`.
pub(super) fn notes_part(kind: &str, inside: &str) -> String {
    main_part(inside).replace("<w:body>", "").replace("</w:body>", "").replace("w:document", &format!("w:{kind}"))
}

/// A run with a reference to the note `id` of `kind` (`footnote` or `endnote`).
pub(super) fn reference(kind: &str, id: i64) -> String {
    run(&format!(r#"<w:{kind}Reference w:id="{id}"/>"#))
}

/// The note `id` of `kind`: a paragraph with its mark and ` text`.
pub(super) fn note(kind: &str, id: i64, text: &str) -> String {
    let mark = run(&format!("<w:{kind}Ref/>"));
    format!(r#"<w:{kind} w:id="{id}">{}</w:{kind}>"#, paragraph(&[mark, words(&format!(" {text}"))].concat()))
}

/// A document of `body` with the footnotes `foot` and the endnotes `end`.
fn with_notes(body: &str, foot: &str, end: &str) -> Vec<u8> {
    let (foot, end) = (notes_part("footnotes", foot), notes_part("endnotes", end));
    package(&main_part(body), &[], &[("word/footnotes.xml", foot.as_bytes()), ("word/endnotes.xml", end.as_bytes())])
}

/// The footnotes, then the endnotes, follow the main text and its text boxes in the order of the
/// references to them, whether the document is placed or opened. A reference in a text box counts
/// after the main text's, and the separators are not notes.
#[test]
fn notes_follow_the_text_in_the_order_of_their_references() {
    let body = [
        paragraph(&[words("One"), reference("footnote", 7), words(" two"), reference("endnote", 1)].concat()),
        paragraph(&[words("Three"), run(&boxed(&paragraph(&[words("Box"), reference("footnote", 5)].concat()))), reference("footnote", 2)].concat()),
    ]
    .concat();
    let separators = r#"<w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:t>line</w:t></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p/></w:footnote>"#;
    let foot = [separators, &note("footnote", 2, "Second"), &note("footnote", 5, "In a box"), &note("footnote", 7, "First")].concat();
    let foot = foot + &note("footnote", 9, "Never referred to");
    let docx = with_notes(&body, &foot, &note("endnote", 1, "End"));
    let text = "One1 twoi\nThree2\nBox3\n1 First\n2 Second\n3 In a box\ni End";
    let (t, warnings) = place(&mut session(), &docx);
    assert_eq!(t.plain_text(), text);
    assert_eq!(warnings, [BOXES, FOOTNOTES, ENDNOTES]);
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"name": "notes.docx", "dataBase64": vectorcraft_format::base64_encode(&docx)})).unwrap();
    assert_eq!(r["warnings"], json!([BOXES, FOOTNOTES, ENDNOTES]));
    let mut opened = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            opened.push(t.plain_text());
        }
    });
    assert_eq!(opened, [text]);
}

/// A list starts again in each footnote, endnote and text box of a note, and neither goes on from the main
/// text nor from the note before.
#[test]
fn lists_start_again_in_each_note() {
    let numbering = format!(
        concat!(
            r#"<w:numbering xmlns:w="{}"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/>"#,
            r#"<w:suff w:val="space"/><w:lvlText w:val="%1)"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>"#,
            r#"</w:numbering>"#
        ),
        TRANSITIONAL[0]
    );
    let item = |inside: &str| format!(r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>{inside}</w:p>"#);
    let listed = |kind: &str, id: i64, items: &[String]| format!(r#"<w:{kind} w:id="{id}">{}</w:{kind}>"#, items.concat());
    let side = [words("b"), run(&boxed(&item(&words("side"))))].concat();
    let foot = [listed("footnote", 1, &[item(&words("a")), item(&side)]), listed("footnote", 2, &[item(&words("c"))])].concat();
    let (foot, end) = (notes_part("footnotes", &foot), notes_part("endnotes", &listed("endnote", 1, &[item(&words("d"))])));
    let body =
        [item(&[words("One"), reference("footnote", 1), reference("footnote", 2)].concat()), item(&[words("Two"), reference("endnote", 1)].concat())]
            .concat();
    let parts = [("word/numbering.xml", numbering.as_bytes()), ("word/footnotes.xml", foot.as_bytes()), ("word/endnotes.xml", end.as_bytes())];
    let (t, _) = place(&mut session(), &package(&main_part(&body), &[], &parts));
    assert_eq!(t.plain_text(), "1) One12\n2) Twoi\n1) a\n2) b\n1) side\n1) c\n1) d");
}

/// The marks have the formatting of their runs.
#[test]
fn note_marks_take_the_formatting_of_their_runs() {
    let raised = |inside: &str| run(&format!(r#"<w:rPr><w:vertAlign w:val="superscript"/></w:rPr>{inside}"#));
    let body = paragraph(&[words("Text"), raised(r#"<w:footnoteReference w:id="1"/>"#)].concat());
    let foot = format!(r#"<w:footnote w:id="1">{}</w:footnote>"#, paragraph(&[raised("<w:footnoteRef/>"), words(" Note")].concat()));
    let (t, _) = place(&mut session(), &with_notes(&body, &foot, ""));
    assert_eq!(t.plain_text(), "Text1\n1 Note");
    let raised: Vec<&str> = t.runs.iter().filter(|r| matches!(r.style.position, CharPosition::Superscript(_))).map(|r| r.text.trim()).collect();
    assert_eq!(raised, ["1", "1"]);
}

/// A reference followed by a custom mark is not counted, and its note is placed with its own text.
#[test]
fn a_custom_mark_is_not_counted() {
    let custom = |id: i64, on: &str, mark: &str| run(&format!(r#"<w:footnoteReference w:customMarkFollows="{on}" w:id="{id}"/><w:t>{mark}</w:t>"#));
    let own = r#"<w:footnote w:id="1"><w:p><w:r><w:t>* Own</w:t></w:r></w:p></w:footnote>"#;
    let foot = [own, &note("footnote", 2, "Auto"), &note("footnote", 3, "Off")].concat();
    let body = paragraph(&[words("a"), custom(1, "1", "*"), words("b"), reference("footnote", 2), words("c"), custom(3, "false", "")].concat());
    let (t, warnings) = place(&mut session(), &with_notes(&body, &foot, ""));
    assert_eq!(t.plain_text(), "a*b1c2\n* Own\n1 Auto\n2 Off");
    assert_eq!(warnings, [FOOTNOTES]);
    let (t, warnings) = place(&mut session(), &with_notes(&paragraph(&custom(1, "true", "*")), own, ""));
    assert_eq!(t.plain_text(), "*\n* Own");
    assert_eq!(warnings, ["the Word document's footnotes were placed after its text"]);
}

/// Notes referred to only in hidden or deleted text or in a field's instructions are left out and
/// not counted.
#[test]
fn notes_of_text_that_is_not_read_are_left_out() {
    let field = |kind: &str| run(&format!(r#"<w:fldChar w:fldCharType="{kind}"/>"#));
    let body = paragraph(
        &[
            words("Text"),
            run(r#"<w:rPr><w:vanish/></w:rPr><w:footnoteReference w:id="1"/>"#),
            format!("<w:del>{}</w:del>", reference("footnote", 2)),
            field("begin"),
            reference("footnote", 3),
            field("separate"),
            words("Result"),
            field("end"),
            reference("footnote", 4),
        ]
        .concat(),
    );
    let foot = [(1, "Hidden"), (2, "Deleted"), (3, "Field"), (4, "Kept")].map(|(id, text)| note("footnote", id, text)).concat();
    let (t, warnings) = place(&mut session(), &with_notes(&body, &foot, ""));
    assert_eq!(t.plain_text(), "TextResult1\n1 Kept");
    assert_eq!(warnings, [FOOTNOTES]);
}

/// The first of two notes with one id is placed, once however often it is referred to. A reference
/// to no note, and one in a note, its own included, is left out.
#[test]
fn notes_with_bad_ids_are_placed_at_most_once() {
    let body = paragraph(
        &[
            words("a"),
            reference("footnote", 1),
            reference("footnote", 9),
            reference("footnote", 0),
            run(r#"<w:footnoteReference/><w:footnoteReference w:id="x"/><w:footnoteRef/>"#),
            words("b"),
            reference("footnote", 1),
        ]
        .concat(),
    );
    let inside = [run("<w:footnoteRef/>"), words(" First"), reference("footnote", 1), reference("footnote", 2)].concat();
    let foot = [
        r#"<w:footnote w:type="separator" w:id="0"><w:p/></w:footnote>"#.to_string(),
        format!(r#"<w:footnote w:id="1">{}</w:footnote>"#, paragraph(&inside)),
        note("footnote", 1, "Again"),
        note("footnote", 2, "Only in a note"),
    ]
    .concat();
    let (t, warnings) = place(&mut session(), &with_notes(&body, &foot, ""));
    assert_eq!(t.plain_text(), "a1b1\n1 First");
    assert_eq!(warnings, [FOOTNOTES, UNFOUND]);
}

/// A note holds what the main text can: links, revisions, tables, pictures of its own part's
/// relationships, lists and text boxes, whose text comes right after the note's.
#[test]
fn notes_hold_what_the_main_text_holds() {
    let cell = |text: &str| format!("<w:tc>{}</w:tc>", paragraph(&words(text)));
    let first = [
        run("<w:footnoteRef/>"),
        words(" See "),
        format!("<w:hyperlink>{}</w:hyperlink>", words("link")),
        format!("<w:ins>{}</w:ins><w:del>{}</w:del>", words(" new"), words(" old")),
        run(&boxed(&paragraph(&words("Side")))),
    ]
    .concat();
    let list = r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Item</w:t></w:r></w:p>"#;
    let foot = format!(
        r#"<w:footnote w:id="1">{}<w:tbl><w:tr>{}{}</w:tr></w:tbl>{}{list}</w:footnote>{}"#,
        paragraph(&first),
        cell("A"),
        cell("B"),
        paragraph(&run(&inline("rId1", (30, 10)))),
        note("footnote", 2, "Next")
    );
    let numbering = format!(
        r#"<w:numbering xmlns:w="{}"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#,
        TRANSITIONAL[0]
    );
    let rels = r#"<Relationships><Relationship Id="rId1" Type="image" Target="media/image2.png"/></Relationships>"#;
    let foot = notes_part("footnotes", &foot);
    let (red, blue) = (png(20, 10, RED), png(30, 10, BLUE));
    let media = [
        ("word/media/image1.png", red.as_slice()),
        ("word/media/image2.png", blue.as_slice()),
        ("word/numbering.xml", numbering.as_bytes()),
        ("word/footnotes.xml", foot.as_bytes()),
        ("word/_rels/footnotes.xml.rels", rels.as_bytes()),
    ];
    let body = paragraph(&[words("Body"), reference("footnote", 1), reference("footnote", 2)].concat());
    let mut s = session();
    let (t, warnings) = place(&mut s, &package(&main_part(&body), &[("rId1", "media/image1.png")], &media));
    assert_eq!(t.plain_text(), format!("Body12\n1 See link new\nA\tB\n{ART}\nItem\nSide\n2 Next"));
    assert_eq!(warnings, [BOXES, FOOTNOTES]);
    let lists: Vec<bool> = t.paragraph_styles().iter().map(|p| p.list.is_some()).collect();
    assert_eq!(lists, [false, false, false, false, true, false, false]);
    let shown = images(&symbol(&s, "Picture"));
    let [image] = &shown[..] else { panic!("one image: {shown:?}") };
    assert_eq!((image.width, image.height), (30, 10), "the picture of the footnotes part's relationship");
}

/// The relationships of the main part name the notes parts, in either form of the namespaces. A part
/// that is missing, damaged or another part leaves its notes out with a warning, and one whose notes
/// the text doesn't refer to is not read.
#[test]
fn a_notes_part_that_cannot_be_read_leaves_its_notes_out() {
    let place = |body: &str, target: Option<&str>, foot: Option<&str>| {
        let main = main_part(body);
        let rel = target.map(|t| format!(r#"<Relationship Id="rId1" Type="{}/footnotes" Target="{t}"/>"#, STRICT[2])).unwrap_or_default();
        let rels = format!("<Relationships>{rel}</Relationships>");
        let mut files = vec![("word/document.xml", main.as_str()), ("word/_rels/document.xml.rels", rels.as_str())];
        files.extend(foot.map(|foot| ("word/notes/foot.xml", foot)));
        let (t, warnings) = place(&mut session(), &cmd::fileio::zip::store(&files).unwrap());
        (t.plain_text(), warnings)
    };
    let body = paragraph(&[words("Text"), reference("footnote", 1), words(" on")].concat());
    let strict = notes_part("footnotes", &note("footnote", 1, "Note")).replace(TRANSITIONAL[0], STRICT[0]);
    let part = Some("notes/foot.xml");
    assert_eq!(place(&body, part, Some(&strict)), ("Text1 on\n1 Note".to_string(), vec![FOOTNOTES.to_string()]));
    let left_out = |target: Option<&str>, foot: Option<&str>| {
        let (text, warnings) = place(&body, target, foot);
        assert_eq!(text, "Text on");
        let [warning] = &warnings[..] else { panic!("one warning: {warnings:?}") };
        warning.strip_prefix("the Word document's footnotes were left out: ").unwrap_or_else(|| panic!("{warning}")).to_string()
    };
    assert_eq!(left_out(None, None), "its package has no `word/footnotes.xml`");
    assert_eq!(left_out(part, None), "its package has no `word/notes/foot.xml`");
    assert_eq!(left_out(Some("document.xml"), None), "`word/document.xml` doesn't hold footnotes");
    let cut = left_out(part, Some("<w:footnotes>"));
    assert!(cut.contains("not well-formed"), "{cut}");
    assert_eq!(place(&paragraph(&words("Text")), part, Some("<w:footnotes>")), ("Text".to_string(), vec![]));
}
