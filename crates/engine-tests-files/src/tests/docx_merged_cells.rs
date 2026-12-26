//! The merged cells of the tables in a placed Word document: the text of the first one, and the tabs of the
//! table's columns.

use vectorcraft_doc::{Justify, TextObject};

use super::docx_notes::{FOOTNOTES, note, notes_part, reference};
use super::docx_pictures::{BOXES, RED, alternate, boxed, inline, main_part, package, paragraph, place, run, session, shown, words};
use super::links::png;

/// The properties of the first cell of a set merged down, and of the cells below it.
const DOWN: &str = r#"<w:vMerge w:val="restart"/>"#;
const BELOW: &str = "<w:vMerge/>";
/// The properties of the first cell of a set merged across, and of the cells after it.
const ACROSS: &str = r#"<w:hMerge w:val="restart"/>"#;
const AFTER: &str = "<w:hMerge/>";

/// A cell with the properties `props` that holds `inside`.
fn cell(props: &str, inside: &str) -> String {
    format!("<w:tc><w:tcPr>{props}</w:tcPr>{inside}</w:tc>")
}

/// A row with the properties `props` of `cells`, each its properties and its word.
fn row_with(props: &str, cells: &[(&str, &str)]) -> String {
    let cells: String = cells.iter().map(|(props, word)| cell(props, &paragraph(&words(word)))).collect();
    format!("<w:tr><w:trPr>{props}</w:trPr>{cells}</w:tr>")
}

fn row(cells: &[(&str, &str)]) -> String {
    row_with("", cells)
}

/// A table of `rows` whose grid has `columns` columns.
fn table(columns: usize, rows: &[String]) -> String {
    format!("<w:tbl><w:tblGrid>{}</w:tblGrid>{}</w:tbl>", "<w:gridCol/>".repeat(columns), rows.concat())
}

/// `n` columns of the grid for one cell.
fn span(n: &str) -> String {
    format!(r#"<w:gridSpan w:val="{n}"/>"#)
}

/// The type that the content `body` places, with the parts `parts`, without a warning.
#[track_caller]
fn placed(body: &str, parts: &[(&str, &str)]) -> TextObject {
    let parts: Vec<(&str, &[u8])> = parts.iter().map(|(name, xml)| (*name, xml.as_bytes())).collect();
    let (t, warnings) = place(&mut session(), &package(&main_part(body), &[], &parts));
    assert_eq!(warnings, Vec::<String>::new());
    t
}

/// The table of `rows` places the text `text`.
#[track_caller]
fn assert_places(columns: usize, rows: &[String], text: &str) {
    assert_eq!(placed(&table(columns, rows), &[]).plain_text(), text);
}

/// A cell below the first of a merged set is blank, and one after it is no cell. The same cells without the
/// merge give their text and their tabs.
#[test]
fn covered_cells_place_no_text() {
    let down =
        |first: &str, next: &str, last: &str| [row(&[(first, "tall"), ("", "a")]), row(&[(next, "x"), ("", "b")]), row(&[(last, "y"), ("", "c")])];
    assert_places(2, &down("", "", ""), "tall\ta\nx\tb\ny\tc");
    assert_places(2, &down(DOWN, BELOW, r#"<w:vMerge w:val="continue"/>"#), "tall\ta\n\tb\n\tc");
    // Another set starts below the first.
    assert_places(2, &down(DOWN, DOWN, BELOW), "tall\ta\nx\tb\n\tc");

    let across = |first: &str, next: &str| [row(&[(first, "wide"), (next, "x"), (next, "y"), ("", "c")])];
    assert_places(4, &across("", ""), "wide\tx\ty\tc");
    assert_places(4, &across(ACROSS, AFTER), "wide\tc");
    assert_places(4, &across(ACROSS, ACROSS), "wide\tx\ty\tc");

    // The last cell of its row.
    assert_places(2, &[row(&[("", "a"), (DOWN, "b")]), row(&[("", "c"), (BELOW, "x")])], "a\tb\nc\t");
}

/// A cell that continues no merged cell keeps its text, and the cells after it can continue it.
#[test]
fn a_cell_that_continues_no_set_keeps_its_text() {
    // In the first row.
    assert_places(2, &[row(&[(BELOW, "a"), ("", "b")]), row(&[(BELOW, "x"), ("", "c")])], "a\tb\n\tc");
    // Below a cell that isn't merged, and below one that ends a set.
    assert_places(2, &[row(&[("", "a"), ("", "b")]), row(&[(BELOW, "c"), ("", "d")]), row(&[(BELOW, "x"), ("", "e")])], "a\tb\nc\td\n\te");
    assert_places(2, &[row(&[(DOWN, "a"), ("", "b")]), row(&[("", "c"), ("", "d")]), row(&[(BELOW, "e"), ("", "f")])], "a\tb\nc\td\ne\tf");
    // Below a row that is too short to have a cell there.
    assert_places(2, &[row(&[(DOWN, "a")]), row(&[("", "b"), (BELOW, "c")]), row(&[("", "d"), (BELOW, "x")])], "a\nb\tc\nd\t");
    // After a cell that isn't merged, and as the first of its row.
    assert_places(4, &[row(&[("", "a"), (AFTER, "b"), (AFTER, "x"), ("", "c")])], "a\tb\tc");
    assert_places(3, &[row(&[(AFTER, "a"), (AFTER, "x"), ("", "b")])], "a\tb");
}

/// The cell above is the one that takes the same columns of the grid, however many cells are before each.
#[test]
fn cells_are_merged_down_by_the_columns_of_the_grid() {
    let two = span("2");
    let (two_down, two_below) = (format!("{two}{DOWN}"), format!("{two}{BELOW}"));
    assert_places(3, &[row(&[(&two, "a"), (DOWN, "b")]), row(&[("", "c"), ("", "d"), (BELOW, "x")])], "a\tb\nc\td\t");
    // The first cell of a row that skips a column.
    let skips = |n: &str| format!(r#"<w:gridBefore w:val="{n}"/>"#);
    let below = |n: &str| [row(&[("", "a"), (DOWN, "b")]), row_with(&skips(n), &[(BELOW, "x"), ("", "c")])];
    assert_places(3, &below("1"), "a\tb\n\tc");
    assert_places(3, &below("0"), "a\tb\nx\tc");
    // A row can't skip more columns than the grid has.
    let first = |n: &str| [row(&[(DOWN, "a"), ("", "b")]), row_with(&skips(n), &[(BELOW, "x"), ("", "c")])];
    assert_places(2, &first("3"), "a\tb\n\tc");
    assert_places(2, &first("2"), "a\tb\nx\tc");
    // A row that ends before the last column.
    let ends = row_with(r#"<w:gridAfter w:val="1"/>"#, &[("", "c"), (BELOW, "x")]);
    assert_places(3, &[row(&[("", "a"), (DOWN, "b"), ("", "e")]), ends], "a\tb\te\nc\t");
    // A merged cell across two columns, as one cell and as two.
    assert_places(3, &[row(&[(&two_down, "a"), ("", "b")]), row(&[(&two_below, "x"), ("", "c")])], "a\tb\n\tc");
    let pair = [format!("{ACROSS}{DOWN}"), format!("{AFTER}{DOWN}")];
    assert_places(3, &[row(&[(&pair[0], "a"), (&pair[1], "y"), ("", "b")]), row(&[(&two_below, "x"), ("", "c")])], "a\tb\n\tc");
    // One across other columns than the cell above it.
    assert_places(3, &[row(&[(&two_down, "a"), ("", "b")]), row(&[(BELOW, "c"), ("", "d"), ("", "e")])], "a\tb\nc\td\te");
}

/// A cell can say that it takes billions of columns, and one that says no number of columns takes one.
#[test]
fn a_cell_takes_the_columns_its_number_gives() {
    let most = span("4294967295");
    let (down, below) = (format!("{most}{DOWN}"), format!("{most}{BELOW}"));
    assert_places(2, &[row(&[(&down, "a"), (&down, "b"), ("", "c")]), row(&[(&below, "x"), (&below, "y"), ("", "d")])], "a\tb\tc\n\t\td");
    for n in ["0", "-2", "4294967296", "two", ""] {
        let one = span(n);
        assert_places(2, &[row(&[(&one, "a"), (DOWN, "b")]), row(&[("", "c"), (BELOW, "x")])], "a\tb\nc\t");
    }
}

/// What a covered cell holds is left out with its text: a table, a picture, a text box and the reference to a
/// note, which isn't counted. No warning names it.
#[test]
fn the_contents_of_a_covered_cell_are_left_out() {
    let inner = table(1, &[row(&[("", "inner")])]);
    let runs = [run(&inline("rId1", (40, 20))), run(&boxed(&paragraph(&words("Box")))), reference("footnote", 1)].concat();
    let holds = [inner, paragraph(&runs)].concat();
    let document = |below: &str| {
        let last = [cell(below, &holds), cell("", &paragraph(&[words("c"), reference("footnote", 2)].concat()))].concat();
        let body = table(2, &[row(&[(DOWN, "a"), ("", "b")]), format!("<w:tr>{last}</w:tr>")]);
        let foot = notes_part("footnotes", &[note("footnote", 1, "One"), note("footnote", 2, "Two")].concat());
        let image = png(20, 10, RED);
        let parts = [("word/footnotes.xml", foot.as_bytes()), ("word/media/image1.png", image.as_slice())];
        package(&main_part(&body), &[("rId1", "media/image1.png")], &parts)
    };
    let (t, warnings) = place(&mut session(), &document(BELOW));
    assert_eq!(t.plain_text(), "a\tb\n\tc1\n1 Two");
    assert_eq!(shown(&t).len(), 0);
    assert_eq!(warnings, [FOOTNOTES]);

    let (t, warnings) = place(&mut session(), &document(""));
    let text = t.plain_text();
    assert!(text.contains("inner") && text.contains("Box") && text.contains("1 One\n2 Two"), "{text:?}");
    assert_eq!(shown(&t).len(), 1);
    assert_eq!(warnings, [BOXES, FOOTNOTES]);
}

/// A complex field can begin or end in a covered cell: the text after its end is placed, and its
/// instructions aren't.
#[test]
fn a_field_can_begin_or_end_in_a_covered_cell() {
    let mark = |kind: &str| run(&format!(r#"<w:fldChar w:fldCharType="{kind}"/>"#));
    let shows = |rows: &[String], text: &str| assert_places(2, &[rows, &[row(&[("", "After"), ("", "z")])]].concat(), text);
    let cells = |cells: [(&str, String); 2]| format!("<w:tr>{}</w:tr>", cells.map(|(props, runs)| cell(props, &paragraph(&runs))).concat());
    let begun = [words("a"), mark("begin"), words("X")].concat();
    let ended = [mark("separate"), words("x"), mark("end")].concat();
    // Ended in a cell merged down, and in one merged across.
    let last = [cells([(DOWN, words("a")), ("", begun.clone())]), cells([(BELOW, ended.clone()), ("", words("b"))])];
    shows(&last, "a\ta\n\tb\nAfter\tz");
    shows(&[cells([(ACROSS, begun.clone()), (AFTER, ended.clone())])], "a\nAfter\tz");
    // In a table in the covered cell, some of whose cells are covered too.
    let nested = table(1, &[row(&[(DOWN, "y")]), format!("<w:tr>{}</w:tr>", cell(BELOW, &paragraph(&ended)))]);
    let nested = format!("<w:tr>{}{}</w:tr>", cell(ACROSS, &paragraph(&begun)), cell(AFTER, &nested));
    shows(&[nested], "a\nAfter\tz");
    // Begun in a covered cell: the text of the next cell is still in its instructions.
    let first = |begin: String| {
        let rest = [words("X"), mark("separate"), words("c"), mark("end")].concat();
        [cells([(DOWN, words("a")), ("", words("b"))]), cells([(BELOW, begin), ("", rest)])]
    };
    shows(&first(mark("begin")), "a\tb\n\tc\nAfter\tz");
    // A field character in a form is one of the field, and those of the other forms aren't.
    let forms = alternate(r#"<w:fldChar w:fldCharType="begin"/>"#, r#"<w:fldChar w:fldCharType="end"/>"#);
    shows(&first(run(&forms)), "a\tb\n\tc\nAfter\tz");
    // A field character that is deleted, or in a text box, says nothing of this field.
    let other = [format!("<w:del>{}</w:del>", mark("separate")), run(&boxed(&paragraph(&mark("separate"))))].concat();
    let still = [cells([(ACROSS, begun), (AFTER, other)]), cells([("", [words("X"), ended].concat()), ("", words("b"))])];
    shows(&still, "a\nx\tb\nAfter\tz");
}

/// The merged cells of a table in a cell are its own.
#[test]
fn a_table_in_a_cell_has_merged_cells_of_its_own() {
    let inner = |props: &str| table(2, &[row(&[(DOWN, "a"), ("", "b")]), row(&[(props, "x"), ("", "c")])]);
    let outer = |props: &str| table(1, &[format!("<w:tr>{}</w:tr>", cell(DOWN, &inner(props))), row(&[(BELOW, "y")]), row(&[("", "d")])]);
    assert_eq!(placed(&outer(BELOW), &[]).plain_text(), "a\tb\n\tc\n\nd");
    assert_eq!(placed(&outer(""), &[]).plain_text(), "a\tb\nx\tc\n\nd");
}

/// A tracked change's properties before it don't merge a cell, nor does the record of a merge.
#[test]
fn the_properties_before_a_tracked_change_do_not_merge_a_cell() {
    let before = |props: &str| format!(r#"<w:tcPrChange w:id="1" w:author="A"><w:tcPr>{props}</w:tcPr></w:tcPrChange>"#);
    let below = |props: &str| [row(&[(DOWN, "a"), ("", "b")]), row(&[(props, "x"), ("", "c")])];
    assert_places(2, &below(&before(BELOW)), "a\tb\nx\tc");
    assert_places(2, &below(r#"<w:cellMerge w:id="1" w:author="A" w:vMerge="cont"/>"#), "a\tb\nx\tc");
    assert_places(2, &below(&format!("{BELOW}{}", before(""))), "a\tb\n\tc");
}

/// A covered cell's paragraphs, with text and without, have no number in their list and are not counted.
#[test]
fn a_covered_cell_does_not_count_in_a_list() {
    let level = r#"<w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>"#;
    let lists = format!(r#"<w:abstractNum w:abstractNumId="1">{level}</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>"#);
    let numbering = notes_part("numbering", &lists);
    let numbered = |props: &str, runs: &str| {
        cell(props, &paragraph(&format!(r#"<w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>{runs}"#)))
    };
    let step = |props: &str, runs: &str, other: &str| format!("<w:tr>{}{}</w:tr>", numbered(props, runs), cell("", &paragraph(&words(other))));
    let text = |below: &str| {
        let rows = [step(DOWN, &words("one"), "a"), step(below, &words("x"), "b"), step(below, "", "c"), step("", &words("two"), "d")];
        placed(&table(2, &rows), &[("word/numbering.xml", &numbering)]).plain_text()
    };
    assert_eq!(text(BELOW), "1. one\ta\n\tb\n\tc\n2. two\td");
    assert_eq!(text(""), "1. one\ta\n2. x\tb\n3.\tc\n4. two\td");
}

/// A deleted cell covers no other and takes its columns, and a deleted row has no cells to cover others.
#[test]
fn deleted_cells_start_no_merged_set() {
    let deleted = r#"<w:cellDel w:id="1" w:author="A"/>"#;
    let gone = |props: &str| format!("{deleted}{props}");
    let gone_row = |cells: &[(&str, &str)]| row_with(r#"<w:del w:id="2" w:author="A"/>"#, cells);
    assert_places(2, &[row(&[(&gone(DOWN), "x"), ("", "a")]), row(&[(BELOW, "b"), ("", "c")])], "a\nb\tc");
    assert_places(2, &[row(&[(&gone(""), "x"), (DOWN, "a")]), row(&[("", "b"), (BELOW, "y")])], "a\nb\t");
    assert_places(3, &[row(&[(&gone(ACROSS), "x"), (AFTER, "a"), ("", "b")])], "a\tb");
    // A deleted cell in the middle of a set leaves the rest of the set.
    assert_places(2, &[row(&[(DOWN, "a"), ("", "b")]), row(&[(&gone(BELOW), "x"), ("", "c")]), row(&[(BELOW, "y"), ("", "d")])], "a\tb\nc\n\td");
    // A deleted row between the cells of a set, and one that has its first cell.
    let last = row(&[(BELOW, "x"), ("", "c")]);
    assert_places(2, &[row(&[(DOWN, "a"), ("", "b")]), gone_row(&[("", "y"), ("", "z")]), last.clone()], "a\tb\n\tc");
    assert_places(2, &[gone_row(&[(DOWN, "y"), ("", "z")]), row(&[(BELOW, "a"), ("", "b")]), last], "a\tb\n\tc");
}

/// A deleted first cell of a set merged across stays in the set that the one above covers, whose other cells
/// are one blank cell. A row whose cells are all deleted ends no set.
#[test]
fn a_deleted_first_cell_does_not_end_a_block_of_merged_cells() {
    let deleted = r#"<w:cellDel w:id="1" w:author="A"/>"#;
    let pair = |down: &str| [format!("{ACROSS}{down}"), format!("{AFTER}{down}")];
    let (first, below) = (pair(DOWN), pair(BELOW));
    let gone = format!("{deleted}{}", below[0]);
    let top = row(&[(&first[0], "a"), (&first[1], "x"), ("", "b")]);
    let last = row(&[(&below[0], "x"), (&below[1], "x"), ("", "d")]);
    let middle = |first: &str| row(&[(first, "x"), (&below[1], "x"), ("", "c")]);
    assert_places(3, &[top.clone(), middle(&gone), last.clone()], "a\tb\n\tc\n\td");
    assert_places(3, &[top.clone(), middle(&gone), middle(&gone), last.clone()], "a\tb\n\tc\n\tc\n\td");
    // Below a cell that takes as many columns.
    let one = row(&[(&format!("{}{DOWN}", span("2")), "a"), ("", "b")]);
    assert_places(3, &[one, middle(&gone), last.clone()], "a\tb\n\tc\n\td");
    // Below a set of the second column only, the deleted cell is not in the set.
    let second = row(&[("", "a"), (DOWN, "b"), ("", "e")]);
    assert_places(3, &[second, middle(&gone)], "a\tb\te\n\tc");
    // A row of deleted cells.
    let all = row(&[(&gone, "x"), (&format!("{deleted}{}", below[1]), "x"), (deleted, "x")]);
    assert_places(3, &[top, all, last], "a\tb\n\td");
}

/// The tab to a covered cell isn't underlined or struck through like the mark of the cell before it.
#[test]
fn the_tab_to_a_covered_cell_has_no_line() {
    let lined =
        |props: &str, runs: &str| cell(props, &paragraph(&format!(r#"<w:pPr><w:rPr><w:strike/><w:u w:val="single"/></w:rPr></w:pPr>{runs}"#)));
    let text_with_lines = |below: &str| {
        let last = format!("<w:tr>{}{}</w:tr>", lined("", &words("c")), lined(below, ""));
        let t = placed(&table(2, &[row(&[("", "a"), (DOWN, "b")]), last]), &[]);
        assert_eq!(t.plain_text(), "a\tb\nc\t");
        t.runs.iter().filter(|r| r.style.underline || r.style.strikethrough).map(|r| r.text.as_str()).collect::<String>()
    };
    assert_eq!(text_with_lines(BELOW), "");
    assert_eq!(text_with_lines(""), "\t");
}

/// A row has the paragraph formatting of its last cell that isn't covered. One of covered cells only has that
/// of the document's default paragraph style.
#[test]
fn a_covered_cell_does_not_format_its_row() {
    let aligned = |props: &str, side: &str, word: &str| cell(props, &paragraph(&format!(r#"<w:pPr><w:jc w:val="{side}"/></w:pPr>{}"#, words(word))));
    let rows = |below: &str| {
        [
            row(&[("", "a"), (DOWN, "b")]),
            format!("<w:tr>{}{}</w:tr>", aligned("", "right", "c"), aligned(below, "left", "x")),
            row(&[(DOWN, "d"), (DOWN, "e")]),
            format!("<w:tr>{}{}</w:tr>", aligned(below, "left", "x"), aligned(below, "right", "x")),
            row(&[("", "f"), ("", "g")]),
        ]
    };
    let style = r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:pPr><w:jc w:val="center"/></w:pPr></w:style>"#;
    let styles = notes_part("styles", style);
    let justified = |below: &str| {
        let t = placed(&table(2, &rows(below)), &[("word/styles.xml", &styles)]);
        (t.plain_text(), t.paragraph_styles().iter().map(|p| p.justify).collect::<Vec<_>>())
    };
    let center = Justify::Center;
    assert_eq!(justified(BELOW), ("a\tb\nc\t\nd\te\n\t\nf\tg".into(), vec![center, Justify::Right, center, center, center]));
    assert_eq!(justified(""), ("a\tb\nc\tx\nd\te\nx\tx\nf\tg".into(), vec![center, Justify::Left, center, Justify::Right, center]));
}
