//! The complex fields of a placed Word document: which text is their codes, when part of a field is in a
//! table cell that is left out, and when a field has no end.

use super::docx_headers::HEADERS;
use super::docx_notes::{FOOTNOTES, notes_part, reference};
use super::docx_pictures::{BOXES, TRANSITIONAL, boxed, main_part, package, paragraph, place, run, session, words};
use crate::*;

/// The field character `kind`: `begin`, `separate` or `end`.
fn field(kind: &str) -> String {
    run(&format!(r#"<w:fldChar w:fldCharType="{kind}"/>"#))
}

/// The start of a field in its codes, which hold the word `code`.
fn begin() -> String {
    [field("begin"), run("<w:instrText> REF x </w:instrText>"), words("code")].concat()
}

/// The end of a field's codes, a result of its own and the field's end.
fn result(text: &str) -> String {
    [field("separate"), words(text), field("end")].concat()
}

/// A row with the properties `props` of `cells`, each its properties and what it holds.
fn row(props: &str, cells: &[(&str, &str)]) -> String {
    let cells: String = cells.iter().map(|(props, inside)| format!("<w:tc><w:tcPr>{props}</w:tcPr>{inside}</w:tc>")).collect();
    format!("<w:tr><w:trPr>{props}</w:trPr>{cells}</w:tr>")
}

fn table(rows: &[String]) -> String {
    format!("<w:tbl>{}</w:tbl>", rows.concat())
}

/// The document of `body` places the text `text`, without a warning.
#[track_caller]
fn assert_places(body: &str, text: &str) {
    let (t, warnings) = place(&mut session(), &package(&main_part(body), &[], &[]));
    assert_eq!(t.plain_text(), text, "{body}");
    assert_eq!(warnings, Vec::<String>::new(), "{body}");
}

/// A table with a cell of the runs `read`, then one that holds `left` and is left out, and a paragraph of the
/// runs `after`, place the text `cell`, the table's breaks and `rest`, in whatever way the second cell is
/// left out.
#[track_caller]
fn assert_left_out(read: &str, left: &str, after: &str, expected: (&str, &str)) {
    assert_deleted(read, left, after, expected);
    assert_merged(read, left, after, expected);
}

/// [`assert_left_out`] for a cell that is deleted.
#[track_caller]
fn assert_deleted(read: &str, left: &str, after: &str, (cell, rest): (&str, &str)) {
    let read = paragraph(read);
    let deleted = r#"<w:del w:id="1" w:author="A"/>"#;
    // A deleted row, and a deleted cell.
    for rows in [
        [row("", &[("", &read)]), row(deleted, &[("", left)])],
        [row("", &[("", &read), (r#"<w:cellDel w:id="1" w:author="A"/>"#, left)]), String::new()],
    ] {
        assert_places(&[table(&rows), paragraph(after)].concat(), &format!("{cell}\n{rest}"));
    }
}

/// [`assert_left_out`] for a cell that is merged into the first one.
#[track_caller]
fn assert_merged(read: &str, left: &str, after: &str, (cell, rest): (&str, &str)) {
    let read = paragraph(read);
    let tables = [
        ([row("", &[(r#"<w:hMerge w:val="restart"/>"#, &read), ("<w:hMerge/>", left)]), String::new()], "\n"),
        // One merged into the cell above it is a blank row here.
        ([row("", &[(r#"<w:vMerge w:val="restart"/>"#, &read)]), row("", &[("<w:vMerge/>", left)])], "\n\n"),
    ];
    for (rows, breaks) in tables {
        assert_places(&[table(&rows), paragraph(after)].concat(), &format!("{cell}{breaks}{rest}"));
    }
}

/// A field that begins in a cell goes on to its result, or ends, in a cell that is left out: the text after
/// it is placed, and its codes are not.
#[test]
fn a_field_ends_in_a_cell_that_is_left_out() {
    let read = [words("a"), begin()].concat();
    let both = paragraph(&result("old"));
    assert_left_out(&read, &both, &words("after"), ("a", "after"));
    assert_left_out(&read, &paragraph(&field("end")), &words("after"), ("a", "after"));
    // The field's result goes on after the cell.
    let separate = paragraph(&[field("separate"), words("old")].concat());
    let after = [words("new"), field("end"), words(" after")].concat();
    assert_left_out(&read, &separate, &after, ("a", "new after"));
    // The end is in a table in the cell, in containers.
    let end = paragraph(&format!("<w:ins><w:hyperlink>{}</w:hyperlink></w:ins>", field("end")));
    let inner = table(&[format!("<w:sdt><w:sdtContent>{}</w:sdtContent></w:sdt>", row("", &[("", &end)]))]);
    let nested = format!("<w:customXml><w:sdt><w:sdtContent>{inner}</w:sdtContent></w:sdt></w:customXml>");
    assert_left_out(&read, &nested, &words("after"), ("a", "after"));
}

/// The cells left out can hold only the end of the inner of two fields, or the ends of both.
#[test]
fn nested_fields_end_in_a_cell_that_is_left_out() {
    let read = [words("a"), begin(), begin()].concat();
    let one = paragraph(&field("end"));
    let after = [words("code"), result("result"), words(" after")].concat();
    assert_left_out(&read, &one, &after, ("a", "result after"));
    let two = paragraph(&[result("inner"), result("outer")].concat());
    assert_left_out(&read, &two, &words("after"), ("a", "after"));
    // More of them than are kept.
    let (begins, ends) = (begin().repeat(70), field("end").repeat(70));
    assert_left_out(&[words("a"), begins].concat(), &paragraph(&ends), &words("after"), ("a", "after"));
}

/// A field that begins in a deleted cell hides no text after it, and the codes of one that begins in a merged
/// cell go on after it. Neither takes the end of the field around it.
#[test]
fn a_field_begins_in_a_cell_that_is_left_out() {
    let left = paragraph(&begin());
    let after = [words("co"), result("de"), words(" after")].concat();
    assert_deleted(&words("a"), &left, &after, ("a", "code after"));
    assert_merged(&words("a"), &left, &after, ("a", "de after"));
    // In a deleted row of a table in the cell.
    let gone = table(&[row(r#"<w:del w:id="2" w:author="A"/>"#, &[("", &left)])]);
    assert_left_out(&words("a"), &gone, &after, ("a", "code after"));
    // Without an end.
    assert_left_out(&words("a"), &left, &words("after"), ("a", "after"));
    // In the codes of another field.
    let after = [field("end"), words("code"), result("result"), words(" after")].concat();
    let read = [words("a"), begin()].concat();
    assert_left_out(&read, &left, &after, ("a", "result after"));
    // With one end for the two of them, which is that of the field around the cell.
    let after = [words("code"), result("result"), words(" after")].concat();
    assert_left_out(&read, &left, &after, ("a", "result after"));
    // After the end of the field around the cell, without an end and with one.
    let left = paragraph(&[field("end"), begin()].concat());
    assert_left_out(&read, &left, &words("after"), ("a", "after"));
    let own = [words("co"), result("de"), words(" after")].concat();
    assert_deleted(&read, &left, &own, ("a", "code after"));
    assert_merged(&read, &left, &own, ("a", "de after"));
    // With one end for it and the outer of two fields around the cell.
    let two = [words("a"), begin(), begin()].concat();
    assert_left_out(&two, &left, &after, ("a", "result after"));
    // Two fields in the cell: the first end after it is that of the field around the cell.
    let after = [words("code"), result("result"), words(" after"), field("end"), words(" more")].concat();
    assert_left_out(&read, &paragraph(&begin().repeat(2)), &after, ("a", "result after more"));
    let after = [words("code"), result("result"), words(" after")].concat();
    // In a deleted row of a table in the cell, with one end after that table. In a merged cell it is that of
    // the field around the cell. In a deleted one, the end is deleted along with the field that begins there,
    // so the field around the cell has none.
    let ended = [gone.as_str(), &paragraph(&field("end"))].concat();
    assert_merged(&read, &ended, &words("after"), ("a", "after"));
    assert_deleted(&read, &ended, &words("after"), ("acode", "after"));
    // Before and after a table in the cell, which has a deleted row of its own.
    let inner = table(&[row(r#"<w:del w:id="2" w:author="A"/>"#, &[("", &paragraph(&words("old")))])]);
    let around = [paragraph(&begin()), inner, paragraph(&begin())].concat();
    assert_left_out(&read, &around, &after, ("a", "result after"));
}

/// A field without an end has no part in how another field, which begins in a merged cell, is read. It is no
/// field, so its own text, the word `code`, is placed.
#[test]
fn a_field_without_an_end_changes_no_field_of_a_cell_that_is_left_out() {
    let left = paragraph(&begin());
    let after = [words("co"), result("de"), words(" after "), begin(), words(" more")].concat();
    assert_merged(&words("a"), &left, &after, ("a", "de after code more"));
}

/// The characters of a field that is in two deleted rows are its own where as many fields are open as are
/// kept.
#[test]
fn a_field_of_two_deleted_rows_takes_no_end_of_the_fields_around_it() {
    let deleted = |xml: &str| row(r#"<w:del w:id="2" w:author="A"/>"#, &[("", &paragraph(xml))]);
    let gone = table(&[deleted(&begin()), deleted(&field("end"))]);
    let outer = [field("begin"), field("separate")].concat().repeat(63);
    let read = [words("a"), outer, begin()].concat();
    let after = [words("code"), result("result"), field("end").repeat(63), words(" after")].concat();
    assert_left_out(&read, &gone, &after, ("a", "result after"));
}

/// The end that a field around a deleted cell gets back is the first one after it, and the fields after that
/// one are read as they are.
#[test]
fn a_field_that_gets_its_end_back_leaves_the_next_field_whole() {
    let read = paragraph(&[words("a"), begin()].concat());
    let gone = row(r#"<w:del w:id="1" w:author="A"/>"#, &[("", &paragraph(&begin()))]);
    let first = [table(&[row("", &[("", &read)]), gone]), paragraph(&[field("end"), words("text")].concat())].concat();
    let left = paragraph(&[begin(), field("separate")].concat());
    let merged = row("", &[(r#"<w:hMerge w:val="restart"/>"#, &paragraph(&words("b"))), ("<w:hMerge/>", &left)]);
    let second = [table(&[merged]), paragraph(&[words("result"), field("end"), words(" more")].concat())].concat();
    assert_places(&[first, second].concat(), "a\ntext\nb\nresult more");
}

/// A field that begins in a merged cell keeps its end when a field begins in a deleted row after it.
#[test]
fn a_field_of_a_merged_cell_keeps_its_end_after_a_deleted_row() {
    let left = paragraph(&begin());
    let merged = row("", &[(r#"<w:hMerge w:val="restart"/>"#, &paragraph(&words("a"))), ("<w:hMerge/>", &left)]);
    let gone = row(r#"<w:del w:id="1" w:author="A"/>"#, &[("", &left)]);
    let after = paragraph(&[words("code"), result("result"), words(" after")].concat());
    assert_places(&[table(&[merged.clone(), gone.clone()]), after].concat(), "a\nresult after");

    // A field of another merged cell that ends before the deleted row is whole.
    let first = paragraph(&[words("code"), field("separate"), words("first")].concat());
    let second = paragraph(&[words("code"), result(" second")].concat());
    let last = paragraph(&[words("last"), field("end"), words(" after")].concat());
    let rows = [row("", &[("", &paragraph(&words("b")))]), gone];
    let body = [table(std::slice::from_ref(&merged)), first, table(std::slice::from_ref(&merged)), second, table(&rows), last].concat();
    assert_places(&body, "a\nfirst\na\n second\nb\nlast after");
}

/// The fields that begin in deleted rows don't count for how deep a field is nested.
#[test]
fn a_field_in_many_fields_of_a_deleted_row_has_its_result() {
    let left = paragraph(&begin().repeat(64));
    let after = [begin(), result("result"), field("end").repeat(64), words(" after")].concat();
    assert_deleted(&words("a"), &left, &after, ("a", "result after"));
}

/// A field without an end is none: its text is placed, without its instructions. A field with an end in it
/// is still one.
#[test]
fn a_field_without_an_end_places_its_text() {
    let next = paragraph(&words("next"));
    let places = |runs: &[String], text: &str| assert_places(&[paragraph(&runs.concat()), next.clone()].concat(), text);
    places(&[words("a"), begin(), field("separate"), words(" b")], "acode b\nnext");
    places(&[words("a"), begin()], "acode\nnext");
    places(&[words("a"), begin(), begin(), result(" b")], "acode b\nnext");
    // The field before it has an end.
    places(&[words("a"), begin(), result("b"), begin(), words(" c")], "abcode c\nnext");
}

/// A field ends in the story it begins in: the main text, a text box, a note or a header.
#[test]
fn a_field_without_an_end_is_so_in_each_story() {
    let story = |runs: &[String]| [paragraph(&format!("{}{}", runs.concat(), begin())), paragraph(&words("last"))].concat();
    let anchor = run(&boxed(&story(&[words("Box ")])));
    let body = story(&[words("Main"), reference("footnote", 1), words(" "), anchor]);
    let sections = r#"<w:sectPr><w:headerReference w:type="default" r:id="h"/></w:sectPr>"#;
    let main = main_part(&[body.as_str(), sections].concat());
    let notes = notes_part("footnotes", &format!(r#"<w:footnote w:id="1">{}</w:footnote>"#, story(&[words("Note ")])));
    let head = notes_part("hdr", &story(&[words("Head ")]));
    let rels = format!(r#"<Relationships><Relationship Id="h" Type="{}/header" Target="head.xml"/></Relationships>"#, TRANSITIONAL[2]);
    let files = [("word/document.xml", &main), ("word/_rels/document.xml.rels", &rels), ("word/footnotes.xml", &notes), ("word/head.xml", &head)];
    let (t, warnings) = place(&mut session(), &cmd::fileio::zip::store(&files).unwrap());
    assert_eq!(t.plain_text(), "Main1 code\nlast\nBox code\nlast\nNote code\nlast\nHead code\nlast");
    assert_eq!(warnings, [BOXES, FOOTNOTES, HEADERS]);

    // The end of a field in a text box isn't that of the field around its anchor.
    let anchor = run(&boxed(&paragraph(&[field("end"), words("Box")].concat())));
    let body = paragraph(&[words("a "), begin(), anchor].concat());
    let (t, warnings) = place(&mut session(), &package(&main_part(&body), &[], &[]));
    assert_eq!(t.plain_text(), "a code\nBox");
    assert_eq!(warnings, [BOXES]);
}

/// A field character in deleted text is none.
#[test]
fn deleted_field_characters_do_not_count() {
    let deleted = |runs: String| format!("<w:del>{runs}</w:del>");
    let next = paragraph(&words("next"));
    let body = paragraph(&[words("a "), begin(), deleted(field("end"))].concat());
    assert_places(&[body, next.clone()].concat(), "a code\nnext");
    let moved = [words("a "), begin(), format!("<w:moveFrom>{}</w:moveFrom>", field("end"))].concat();
    assert_places(&[paragraph(&moved), next.clone()].concat(), "a code\nnext");
    // One whose result and end were replaced.
    let new = format!("<w:ins>{}</w:ins>", [words("new"), field("end")].concat());
    let body = [words("a "), begin(), field("separate"), deleted([words("old"), field("end")].concat()), new].concat();
    assert_places(&[paragraph(&body), next].concat(), "a new\nnext");
}

/// An end that is nested too deep to be read ends no field, so the text after it is placed.
#[test]
fn an_end_nested_too_deep_ends_no_field() {
    let text = |controls: usize| {
        let (open, close) = ("<w:sdt><w:sdtContent>".repeat(controls), "</w:sdtContent></w:sdt>".repeat(controls));
        let end = format!("{open}{}{close}", paragraph(&field("end")));
        let body = [paragraph(&[words("a "), begin()].concat()), end, paragraph(&words("next"))].concat();
        place(&mut session(), &package(&main_part(&body), &[], &[])).0.plain_text()
    };
    assert_eq!(text(63), "a \n\nnext");
    // The paragraph is read, and its runs are not.
    assert_eq!(text(64), "a code\n\nnext");
    assert_eq!(text(65), "a code\nnext");
}

/// A field that goes on from cell to cell, all of them read, hides its codes only.
#[test]
fn a_field_goes_on_across_the_cells_of_a_table() {
    let cells = [paragraph(&[words("a"), begin()].concat()), paragraph(&[words("code"), result("b")].concat()), paragraph(&words("c"))];
    let rows = [row("", &[("", &cells[0]), ("", &cells[1])]), row("", &[("", &cells[2]), ("", &cells[2])])];
    assert_places(&[table(&rows), paragraph(&words("after"))].concat(), "a\tb\nc\tc\nafter");
}
