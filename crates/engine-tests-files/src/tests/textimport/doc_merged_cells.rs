//! The merged cells of the tables in a placed Word 97-2003 document: the text of the first one, and the
//! tabs of the table's columns, as in a `.docx` document (`tests/docx_merged_cells.rs`).

use vectorcraft_doc::Justify;

use super::super::docx_pictures;
use super::super::links::png;
use super::doc_pictures::{PIB, floating, place, png_blip, shape};
use super::{HEADERS_PLACED, Word97, in_data, prls, prm0, prm1, session, with_headers};

const TABLES: &str = "the Word document's tables were placed as paragraphs with their cells separated by tabs";
const FIELDS: &str = "the Word document's fields were placed as the text of their results";
const BOXES: &str = "the Word document's text boxes were placed after its text";
const PICTURE: &str = "1 picture in the Word document was left out: missing from the document or damaged";
const UNREAD: &str = "the Word document's floating pictures and shapes that can't be read were left out";

/// The TCGRF of the first cell of a set merged across, and of the cells after it.
const ACROSS: u16 = 2;
const AFTER: u16 = 1;
/// The TCGRF of the first cell of a set merged down, and of the cells below it.
const DOWN: u16 = 3 << 5;
const BELOW: u16 = 1 << 5;

/// A row: the text of its cells, and the properties of its mark that define them.
#[derive(Clone)]
struct Row {
    cells: Vec<String>,
    properties: Vec<u8>,
}

/// A TDefTableOperand of cells with the edges `edges` and the TCGRFs `merges`. The cells after the last
/// merged one have no TC80.
fn definitions(edges: &[i16], merges: &[u16]) -> Vec<u8> {
    let tcs = merges.iter().rposition(|tcgrf| *tcgrf != 0).map_or(0, |last| last + 1);
    let mut rest = vec![merges.len() as u8];
    rest.extend(edges.iter().flat_map(|edge| edge.to_le_bytes()));
    for tcgrf in &merges[..tcs] {
        rest.extend(tcgrf.to_le_bytes());
        rest.extend([0; 18]);
    }
    [&(rest.len() as u16 + 1).to_le_bytes()[..], &rest].concat()
}

/// A row of `cells`, each its TCGRF and its text, with the edges `edges`.
fn row_at(edges: &[i16], cells: &[(u16, &str)]) -> Row {
    let merges: Vec<u16> = cells.iter().map(|cell| cell.0).collect();
    Row { cells: cells.iter().map(|cell| cell.1.to_string()).collect(), properties: prls(&[(0xD608, &definitions(edges, &merges))]) }
}

/// A row of `cells`, each 1000 twips wide.
fn row(cells: &[(u16, &str)]) -> Row {
    let edges: Vec<i16> = (0..=cells.len() as i16).map(|i| i * 1000).collect();
    row_at(&edges, cells)
}

/// A row of plain cells `cells`, whose mark has the properties `more` after the cells' definitions.
fn row_with(cells: &[&str], more: &[(u16, &[u8])]) -> Row {
    let cells: Vec<(u16, &str)> = cells.iter().map(|text| (0, *text)).collect();
    let mut row = row(&cells);
    row.properties.extend(prls(more));
    row
}

/// The text of a document and the properties of its paragraphs.
#[derive(Default)]
struct Story {
    text: String,
    papx: Vec<(u32, u16, Vec<u8>)>,
}

impl Story {
    /// Adds a paragraph: its text, its mark and its properties.
    fn paragraph(&mut self, text: &str, mark: char, properties: Vec<u8>) {
        self.text.push_str(text);
        self.papx.push((self.text.chars().count() as u32, 0, properties));
        self.text.push(mark);
    }

    fn rows(&mut self, rows: &[Row]) {
        for row in rows {
            for cell in &row.cells {
                self.paragraph(cell, '\u{7}', prls(&[(0x2416, &[1])]));
            }
            self.paragraph("", '\u{7}', [prls(&[(0x2416, &[1]), (0x2417, &[1])]), row.properties.clone()].concat());
        }
    }

    /// Adds the rows of a table in a cell, `depth` deep in tables.
    fn nested(&mut self, depth: u32, rows: &[Row]) {
        let depth = depth.to_le_bytes();
        let depth: (u16, &[u8]) = (0x6649, &depth);
        for row in rows {
            for cell in &row.cells {
                self.paragraph(cell, '\r', prls(&[(0x2416, &[1]), depth, (0x244B, &[1])]));
            }
            self.paragraph("", '\r', [prls(&[(0x2416, &[1]), depth, (0x244C, &[1])]), row.properties.clone()].concat());
        }
    }

    /// The document of this text and a paragraph "After".
    fn document(self) -> Word97 {
        Word97 { pieces: vec![((self.text + "After\r").leak(), true)], papx: self.papx, ..Word97::default() }
    }
}

/// The document of the table of `rows` and a paragraph "After".
fn document(rows: &[Row]) -> Word97 {
    let mut story = Story::default();
    story.rows(rows);
    story.document()
}

/// `document` places the text `text`, then "After", with no warning but the one about tables.
#[track_caller]
fn assert_document(document: &Word97, text: &str) {
    let (t, warnings) = place(&mut session(), document);
    assert_eq!(t.plain_text(), format!("{text}\nAfter"));
    assert_eq!(warnings, [TABLES]);
}

/// The table of `rows` places the text `text`.
#[track_caller]
fn assert_places(rows: &[Row], text: &str) {
    assert_document(&document(rows), text);
}

/// The properties of the marks can be in the `Data` stream.
#[test]
fn cells_whose_properties_are_in_the_data_stream_merge() {
    let mut document = document(&[row(&[(ACROSS, "wide"), (AFTER, "x"), (0, "c")]), row(&[(0, "d"), (0, "e"), (0, "f")])]);
    for (_, _, properties) in &mut document.papx {
        *properties = in_data(&mut document.data, properties);
    }
    assert_document(&document, "wide\tc\nd\te\tf");
}

/// A cell below the first of a merged set is blank, and one after it is no cell. The same cells without
/// the merge give their text and their tabs.
#[test]
fn covered_cells_place_no_text() {
    let down = |first, next, last| [row(&[(first, "tall"), (0, "a")]), row(&[(next, "x"), (0, "b")]), row(&[(last, "y"), (0, "c")])];
    assert_places(&down(0, 0, 0), "tall\ta\nx\tb\ny\tc");
    assert_places(&down(DOWN, BELOW, BELOW), "tall\ta\n\tb\n\tc");
    // Another set starts below the first.
    assert_places(&down(DOWN, DOWN, BELOW), "tall\ta\nx\tb\n\tc");

    let across = |first, next| [row(&[(first, "wide"), (next, "x"), (next, "y"), (0, "c")])];
    assert_places(&across(0, 0), "wide\tx\ty\tc");
    assert_places(&across(ACROSS, AFTER), "wide\tc");
    assert_places(&across(3, AFTER), "wide\tc");
    assert_places(&across(ACROSS, ACROSS), "wide\tx\ty\tc");

    // The last cell of its row, and text of more than one paragraph.
    let mut story = Story::default();
    story.rows(&[row(&[(0, "a"), (DOWN, "b")])]);
    story.paragraph("c", '\u{7}', prls(&[(0x2416, &[1])]));
    story.paragraph("x", '\r', prls(&[(0x2416, &[1])]));
    story.rows(&[Row { cells: vec!["y".into()], ..row(&[(0, ""), (BELOW, "")]) }]);
    assert_document(&story.document(), "a\tb\nc\t");
}

/// A cell that continues no merged cell keeps its text, and the cells after it can continue it.
#[test]
fn a_cell_that_continues_no_set_keeps_its_text() {
    assert_places(&[row(&[(BELOW, "a"), (0, "b")]), row(&[(BELOW, "x"), (0, "c")])], "a\tb\n\tc");
    // Below a row without a set there.
    assert_places(&[row(&[(DOWN, "a"), (0, "b")]), row(&[(0, "c"), (0, "d")]), row(&[(BELOW, "e"), (0, "f")])], "a\tb\nc\td\ne\tf");
    // After the only one before it is removed (sprmTDelete), and after one that is split (sprmTSplit).
    let changed = |sprm: u16, cells: &str| {
        let mut changed = row(&[(0, ""), (ACROSS, ""), (AFTER, ""), (AFTER, ""), (0, "")]);
        changed.properties.extend(prls(&[(sprm, &[1, 2])]));
        Row { cells: cells.chars().map(String::from).collect(), ..changed }
    };
    assert_places(&[changed(0x5622, "abxc")], "a\tb\tc");
    assert_places(&[changed(0x5625, "asbxc")], "a\ts\tb\tc");
    // In the first row of a table after another one.
    let mut story = Story::default();
    story.rows(&[row(&[(DOWN, "a"), (0, "b")])]);
    story.paragraph("between", '\r', vec![]);
    story.rows(&[row(&[(BELOW, "c"), (0, "d")])]);
    assert_document(&story.document(), "a\tb\nbetween\nc\td");
}

/// The value that starts a row's sets of cells merged across is the one of their first cells, and a row
/// with sets that start with either merges none.
#[test]
fn the_first_cell_of_a_set_merged_across_says_which_value_the_others_have() {
    let placed = |merges: [u16; 5]| {
        let cells: Vec<(u16, &str)> = merges.into_iter().zip(["a", "b", "c", "d", "e"]).collect();
        place(&mut session(), &document(&[row(&cells)])).0.plain_text()
    };
    for (merges, text) in [
        // One set, sets next to each other, and sets apart, each in both orders.
        ([0, 2, 1, 1, 0], "a\tb\te"),
        ([0, 1, 2, 2, 0], "a\tb\te"),
        ([2, 1, 2, 1, 0], "a\tc\te"),
        ([1, 2, 1, 2, 0], "a\tc\te"),
        ([2, 1, 0, 2, 1], "a\tc\td"),
        ([1, 2, 0, 1, 2], "a\tc\td"),
        ([3, 1, 0, 3, 1], "a\tc\td"),
        // The row is one of two sets only with the first cell's value 1.
        ([1, 1, 2, 0, 0], "a\tb\td\te"),
        // Each cell starts a set of its own.
        ([1, 1, 1, 0, 1], "a\tb\tc\td\te"),
        ([2, 2, 2, 0, 2], "a\tb\tc\td\te"),
        // The sets start with either.
        ([2, 1, 0, 1, 2], "a\tb\tc\td\te"),
        ([1, 2, 0, 2, 1], "a\tb\tc\td\te"),
        ([3, 1, 0, 1, 2], "a\tb\tc\td\te"),
    ] {
        assert_eq!(placed(merges), format!("{text}\nAfter"), "{merges:?}");
    }
}

/// Cells are merged down when each edge is at most 3 twips from that of the cell above.
#[test]
fn cells_with_edges_a_few_twips_apart_are_merged_down() {
    let first = row_at(&[0, 1000, 3000], &[(0, "a"), (DOWN, "b")]);
    let below = |left: i16, right: i16| row_at(&[0, left, right], &[(0, "c"), (BELOW, "x")]);
    assert_places(&[first.clone(), below(1003, 2997)], "a\tb\nc\t");
    assert_places(&[first.clone(), below(997, 3003), below(1000, 3000)], "a\tb\nc\t\nc\t");
    assert_places(&[first.clone(), below(1004, 3000)], "a\tb\nc\tx");
    assert_places(&[first, below(1000, 3004)], "a\tb\nc\tx");
}

/// The cell above is the one with the same edges, however many cells are before each.
#[test]
fn cells_are_merged_down_by_their_edges() {
    let first = row_at(&[0, 1000, 3000], &[(0, "a"), (DOWN, "b")]);
    assert_places(&[first.clone(), row_at(&[0, 500, 1000, 3000], &[(0, "c"), (0, "d"), (BELOW, "x")])], "a\tb\nc\td\t");
    assert_places(&[first, row_at(&[0, 1500, 3000], &[(0, "c"), (BELOW, "x")])], "a\tb\nc\tx");
    // Merged both ways: as two cells, and as one with the edges of both.
    let pair = row(&[(ACROSS | DOWN, "a"), (AFTER | DOWN, "y"), (0, "b")]);
    assert_places(&[pair.clone(), row_at(&[0, 2000, 3000], &[(BELOW, "x"), (0, "c")])], "a\tb\n\tc");
    assert_places(&[pair, row_at(&[0, 1000, 3000], &[(BELOW, "x"), (0, "c")])], "a\tb\nx\tc");
    // A cell without a width, before and after one that has it.
    let edges = [0, 0, 1000, 1000];
    let rows = [row_at(&edges, &[(DOWN, "a"), (0, "b"), (DOWN, "c")]), row_at(&edges, &[(BELOW, "x"), (0, "d"), (BELOW, "y")])];
    assert_places(&rows, "a\tb\tc\n\td\t");
}

/// The table properties after a row's definitions change them.
#[test]
fn the_properties_of_a_row_change_its_cells() {
    // sprmTMerge and sprmTSplit.
    assert_places(&[row_with(&["wide", "x", "c"], &[(0x5624, &[0, 2])])], "wide\tc");
    assert_places(&[row_with(&["wide", "x", "c"], &[(0x5624, &[0, 2]), (0x5625, &[0, 2])])], "wide\tx\tc");
    // sprmTVertMerge.
    let below = row(&[(BELOW, "x"), (0, "c")]);
    assert_places(&[row_with(&["a", "b"], &[(0xD62B, &[2, 0, 3])]), row_with(&["x", "c"], &[(0xD62B, &[2, 0, 1])])], "a\tb\n\tc");
    // sprmTInsert defines the cells of a row without sprmTDefTable.
    let inserted = prls(&[(0x7621, &[0, 2, 0xE8, 0x03]), (0xD62B, &[2, 0, 3])]);
    assert_places(&[Row { cells: vec!["a".into(), "b".into()], properties: inserted }, below.clone()], "a\tb\n\tc");
    // sprmTDelete removes the first of three definitions.
    let mut deleted = row(&[(0, ""), (ACROSS, ""), (AFTER, "")]);
    deleted.properties.extend(prls(&[(0x5622, &[0, 1])]));
    assert_places(&[Row { cells: vec!["a".into(), "x".into()], ..deleted }], "a");
    // sprmTDxaCol makes a cell as wide as the one below it.
    let narrow = row_at(&[0, 500, 1500], &[(DOWN, "a"), (0, "b")]);
    assert_places(&[narrow.clone(), below.clone()], "a\tb\nx\tc");
    let mut widened = narrow;
    widened.properties.extend(prls(&[(0x7623, &[0, 1, 0xE8, 0x03])]));
    assert_places(&[widened, below], "a\tb\n\tc");
}

/// Definitions that are damaged, or that a row's cells don't match, merge none of its cells.
#[test]
fn damaged_definitions_merge_no_cells() {
    let merged = row(&[(ACROSS, "a"), (AFTER, "x")]);
    assert_places(std::slice::from_ref(&merged), "a");
    // The operand ends early.
    let mut short = merged.clone();
    short.properties.pop();
    assert_places(&[short], "a\tx");
    // It has the edges of fewer cells than it says.
    let few = Row { properties: prls(&[(0xD608, &[4, 0, 2, 0, 0])]), ..merged.clone() };
    assert_places(&[few], "a\tx");
    // It ends in the third cell's TC80, which can only be missing as a whole.
    let mut operand = definitions(&[0, 1000, 2000, 3000], &[ACROSS, AFTER, 0]);
    let three = |operand: &[u8]| Row { cells: vec!["a".into(), "x".into(), "c".into()], properties: prls(&[(0xD608, operand)]) };
    assert_places(&[three(&operand)], "a\tc");
    operand.push(0);
    let size = operand.len() as u16 - 1;
    operand[..2].copy_from_slice(&size.to_le_bytes());
    assert_places(&[three(&operand)], "a\tx\tc");
    // An edge goes back. With a width of 0 for that cell, the next one would have the edges of the cell above.
    let above = row_at(&[0, 2000], &[(DOWN, "a")]);
    assert_places(&[above.clone(), row_at(&[0, 0, 2000], &[(0, "b"), (BELOW, "x")])], "a\nb\t");
    assert_places(&[above, row_at(&[0, -1000, 1000], &[(0, "b"), (BELOW, "x")])], "a\nb\tx");
    // Properties after damaged definitions define no cells in their place: edges that go back, and an
    // operand that ends in a TC80. Without them, the same properties do, and so do definitions that follow.
    let back = definitions(&[1000, 0, 1000], &[0, 0]);
    let mut cut = definitions(&[0, 1000, 2000], &[ACROSS, AFTER]);
    cut.pop();
    let size = cut.len() as u16 - 1;
    cut[..2].copy_from_slice(&size.to_le_bytes());
    let inserted: [(u16, &[u8]); 2] = [(0x7621, &[0, 2, 0xE8, 0x03]), (0x5624, &[0, 2])];
    let after = |properties: Vec<u8>| Row { properties, ..merged.clone() };
    assert_places(&[after(prls(&inserted))], "a");
    for damaged in [&back, &cut] {
        let damaged = prls(&[(0xD608, damaged)]);
        assert_places(&[after([damaged.clone(), prls(&inserted)].concat())], "a\tx");
        assert_places(&[after([damaged, merged.properties.clone()].concat())], "a");
    }
    // The row has a cell more than definitions.
    assert_places(&[Row { cells: vec!["a".into(), "x".into(), "y".into()], ..merged }], "a\tx\ty");
    // A range of cells past the last one, and one that ends before it starts.
    for range in [[1, 3], [2, 0]] {
        assert_places(&[row_with(&["a", "x"], &[(0x5624, &range)])], "a\tx");
    }
}

/// A row can have 63 cells.
#[test]
fn a_row_of_more_cells_than_a_table_can_have_merges_none() {
    let inserted =
        |cells: u8| Row { cells: vec!["a".into(); usize::from(cells)], properties: prls(&[(0x7621, &[0, cells, 10, 0]), (0x5624, &[0, cells])]) };
    assert_places(&[inserted(63)], "a");
    assert_places(&[inserted(64)], &["a"; 64].join("\t"));
}

/// The merged cells of a table in a cell are its own, and a covered cell's table is left out with it.
#[test]
fn a_table_in_a_cell_has_merged_cells_of_its_own() {
    let story = |inner: u16, outer: u16| {
        let mut story = Story::default();
        story.nested(2, &[row(&[(DOWN, "a"), (0, "b")]), row(&[(inner, "x"), (0, "c")])]);
        story.rows(&[row(&[(DOWN, "d")]), row(&[(outer, "y")])]);
        story.document()
    };
    assert_document(&story(BELOW, BELOW), "a\tb\n\tc\nd\n");
    assert_document(&story(0, BELOW), "a\tb\nx\tc\nd\n");
    assert_document(&story(BELOW, 0), "a\tb\n\tc\nd\ny");

    let covered = |outer: u16| {
        let mut story = Story::default();
        story.rows(&[row(&[(DOWN, "a"), (0, "b")])]);
        story.nested(2, &[row(&[(0, "x"), (0, "y")])]);
        story.rows(&[row(&[(outer, "z"), (0, "c")])]);
        story.document()
    };
    assert_document(&covered(BELOW), "a\tb\n\tc");
    assert_document(&covered(0), "a\tb\nx\ty\nz\tc");
}

/// The rows of a table 64 deep have merged cells, and those of a deeper one keep all their text.
#[test]
fn tables_nested_too_deep_merge_no_cells() {
    for (depth, text) in [(64, "a\tb\n\tc\nd"), (65, "a\tb\nx\tc\nd")] {
        let mut story = Story::default();
        story.nested(depth, &[row(&[(DOWN, "a"), (0, "b")]), row(&[(BELOW, "x"), (0, "c")])]);
        story.rows(&[row(&[(0, "d")])]);
        assert_document(&story.document(), text);
    }
}

/// A paragraph that doesn't say it is in a table ends none when a cell of its row has ended before it.
#[test]
fn a_table_does_not_end_in_a_row() {
    let mut story = Story::default();
    story.rows(&[row(&[(0, "a"), (DOWN, "b")])]);
    story.paragraph("c", '\u{7}', prls(&[(0x2416, &[1])]));
    story.paragraph("x", '\r', vec![]);
    story.rows(&[Row { cells: vec!["y".into()], ..row(&[(0, ""), (BELOW, "")]) }]);
    assert_document(&story.document(), "a\tb\nc\t");
}

/// The mark of a covered cell adds no tab when it is hidden, as that of another cell.
#[test]
fn a_hidden_mark_of_a_covered_cell_adds_no_tab() {
    for (below, text) in [(BELOW, "a\tb\nc\nAfter"), (0, "a\tb\nxc\nAfter")] {
        let mut doc = document(&[row(&[(DOWN, "a"), (0, "b")]), row(&[(below, "x"), (0, "c")])]);
        let mark = doc.papx[3].0;
        doc.chpx = vec![(mark, mark + 1, prls(&[(0x083C, &[1])]))];
        assert_eq!(place(&mut session(), &doc).0.plain_text(), text);
    }
}

/// A field that ends in a covered cell ends there: the text after it is placed. The mark of the set's
/// first cell is in the field's instructions, and the set is still one cell of its row.
#[test]
fn a_field_can_end_in_a_covered_cell() {
    for (begun, text) in [("a\u{13}X", "a"), ("\u{13}X", "")] {
        let (plain, set) = ((0, "p"), [(ACROSS, begun), (AFTER, "\u{14}x\u{15}")]);
        let rows = [row(&[plain, (0, "q"), (0, "r")]), row(&[set[0], set[1], (0, "c")]), row(&[(0, "d"), set[0], set[1]])];
        let (t, warnings) = place(&mut session(), &document(&rows));
        assert_eq!(t.plain_text(), format!("p\tq\tr\n{text}\tc\nd\t{text}\nAfter"));
        assert_eq!(warnings, [FIELDS, TABLES]);
    }
    // The mark of the set's second cell is in the instructions.
    let set = [(ACROSS, "wide"), (AFTER, "\u{13}X"), (AFTER, "\u{14}x\u{15}"), (0, "c")];
    let (t, warnings) = place(&mut session(), &document(&[row(&set)]));
    assert_eq!(t.plain_text(), "wide\tc\nAfter");
    assert_eq!(warnings, [FIELDS, TABLES]);
}

/// A row that is deleted starts no set of merged cells, and ends none.
#[test]
fn a_deleted_row_is_no_row_of_its_table() {
    let placed = |rows: [Row; 3], deleted: usize| {
        let mut doc = document(&rows);
        // Each row has two cells and its mark.
        let start = if deleted == 0 { 0 } else { doc.papx[3 * deleted - 1].0 + 1 };
        doc.chpx = vec![(start, doc.papx[3 * deleted + 2].0 + 1, prls(&[(0x0800, &[1])]))];
        place(&mut session(), &doc).0.plain_text()
    };
    let rows = |first: u16, middle: u16| [row(&[(first, "a"), (0, "b")]), row(&[(middle, "x"), (0, "c")]), row(&[(BELOW, "y"), (0, "d")])];
    assert_eq!(placed(rows(DOWN, BELOW), 0), "x\tc\n\td\nAfter");
    assert_eq!(placed(rows(DOWN, 0), 1), "a\tb\n\td\nAfter");
}

/// A cell that is deleted starts no set of merged cells, and one of a set doesn't end it.
#[test]
fn a_deleted_cell_starts_no_set() {
    let placed = |rows: &[Row], first: u32| {
        let mut doc = document(rows);
        // A character and the mark of its cell.
        doc.chpx = vec![(first, first + 2, prls(&[(0x0800, &[1])]))];
        place(&mut session(), &doc).0.plain_text()
    };
    let down = [row(&[(DOWN, "a"), (0, "b")]), row(&[(BELOW, "x"), (0, "c")]), row(&[(BELOW, "y"), (0, "d")])];
    assert_eq!(placed(&down, 0), "b\nx\tc\n\td\nAfter");
    // The second row starts after the four characters of the first one's cells and its mark.
    assert_eq!(placed(&down, 5), "a\tb\nc\n\td\nAfter");
    assert_eq!(placed(&[row(&[(ACROSS, "a"), (AFTER, "x"), (0, "c")])], 0), "x\tc\nAfter");
}

/// A cell's mark is also deleted by its paragraph's style, or by the style that its piece gives the
/// paragraph, unless the mark's own properties say otherwise.
#[test]
fn a_cell_deleted_by_a_paragraph_style_starts_no_set() {
    // The styles are Normal and one whose text is deleted; the piece's list gives the second one.
    let styles = vec![Some((1, 0x0FFF, vec![], vec![])), Some((1, 0x0FFF, vec![], prls(&[(0x0800, &[1])])))];
    let placed = |style: u16, prm: u16, own: &[u8]| {
        let mut doc = document(&[row(&[(ACROSS, "a"), (AFTER, "x"), (0, "c")])]);
        let text = doc.pieces[0].0;
        // The first piece is the first cell.
        doc.pieces = vec![(&text[..2], true), (&text[2..], true)];
        doc.prms = vec![prm, 0];
        doc.prcs = vec![prls(&[(0x4600, &[1, 0])])];
        doc.papx[0].1 = style;
        doc.chpx = vec![(0, 2, own.to_vec())];
        Word97 { styles: styles.clone(), ..doc }
    };
    let text = |doc: &Word97| place(&mut session(), doc).0.plain_text();
    assert_eq!(text(&placed(0, 0, &[])), "a\tc\nAfter");
    assert_eq!(text(&placed(1, 0, &[])), "x\tc\nAfter");
    assert_eq!(text(&placed(0, prm1(0), &[])), "x\tc\nAfter");
    // sprmCFRMarkDel turned off, and the reverse of what the style says.
    assert_eq!(text(&placed(1, 0, &prls(&[(0x0800, &[0])]))), "a\tc\nAfter");
    assert_eq!(text(&placed(1, 0, &prls(&[(0x0800, &[0x81])]))), "a\tc\nAfter");
}

/// The only property that puts a cell's first paragraph in the table can be its piece's, as in a document
/// last saved with fast save.
#[test]
fn a_paragraph_is_in_a_table_by_its_pieces_property() {
    let mut story = Story::default();
    story.rows(&[row(&[(DOWN, "a"), (0, "b")])]);
    story.paragraph("x", '\r', vec![]);
    story.rows(&[row(&[(BELOW, "y"), (0, "c")])]);
    let mut doc = story.document();
    let text = doc.pieces[0].0;
    // The second piece is the paragraph "x".
    doc.pieces = vec![(&text[..5], true), (&text[5..7], true), (&text[7..], true)];
    doc.prms = vec![0, prm0(0x18, 1)];
    assert_document(&doc, "a\tb\n\tc");
}

/// A covered cell's picture and its text box are left out with its text, and no warning names them.
#[test]
fn the_contents_of_a_covered_cell_are_left_out() {
    let document = |below: u16| {
        let mut doc = document(&[row(&[(DOWN, "a"), (0, "b")]), row(&[(below, "x\u{1}\u{8}"), (0, "c")])]);
        let main = doc.pieces[0].0;
        let anchor = main.find('\u{8}').unwrap() as u32;
        doc.pieces.push(("Box\r\r\r", true));
        doc.ccp_text = Some(main.len() as u32);
        doc.stories = [0, 0, 0, 0, 6, 0];
        doc.box_cps = vec![0, 5, 6];
        doc.boxes = vec![(0, 9), (1, 0)];
        doc.anchors = vec![(anchor, 9)];
        doc
    };
    let (t, warnings) = place(&mut session(), &document(BELOW));
    assert_eq!(t.plain_text(), "a\tb\n\tc\nAfter");
    assert_eq!(warnings, [TABLES]);
    let (t, warnings) = place(&mut session(), &document(0));
    assert_eq!(t.plain_text(), "a\tb\nx\tc\nAfter\nBox");
    assert_eq!(warnings, [TABLES, BOXES, PICTURE]);
}

/// A covered cell's floating pictures are left out with its text, and no warning names one whose shape
/// the document doesn't have.
#[test]
fn the_floating_pictures_of_a_covered_cell_are_left_out() {
    let of = |below: u16| {
        let table = document(&[row(&[(DOWN, "a"), (0, "b")]), row(&[(below, "x\u{8}\u{8}"), (0, "c")])]);
        // The drawing has the shape of the first anchor only.
        let store = [png_blip(&png(20, 10, [220, 30, 30]))];
        Word97 { papx: table.papx, ..floating(table.pieces[0].0, &store, &[shape(1025, 0, &[PIB], &[])]) }
    };
    let mut s = session();
    let (t, warnings) = place(&mut s, &of(BELOW));
    assert_eq!(t.plain_text(), "a\tb\n\tc\nAfter");
    assert_eq!(warnings, [TABLES]);
    assert_eq!(docx_pictures::picture_symbols(&s), 0);
    let (t, warnings) = place(&mut s, &of(0));
    assert_eq!(t.plain_text(), format!("a\tb\nx{}\tc\nAfter", docx_pictures::ART));
    assert_eq!(warnings, [UNREAD, TABLES]);
    assert_eq!(docx_pictures::shown(&t), ["Picture"]);
}

/// A note referred to in a covered cell is left out and not counted, also one whose reference is the
/// start of a field there, and no warning says that its reference was hidden.
#[test]
fn a_note_referred_to_in_a_covered_cell_is_left_out() {
    let document = |below: u16| {
        let mut doc = document(&[row(&[(DOWN, "a"), (0, "b")]), row(&[(below, "x\u{2}\u{13}X\u{14}*\u{15}"), (0, "c\u{2}")])]);
        let main = doc.pieces[0].0;
        let references = main.char_indices().filter(|&(_, c)| matches!(c, '\u{2}' | '\u{13}'));
        doc.note_refs[0] = references.map(|(at, c)| (at as u32, u16::from(c == '\u{2}'))).collect();
        doc.note_cps[0] = vec![0, 3, 6, 9, 10];
        doc.ccp_text = Some(main.len() as u32);
        doc.stories = [10, 0, 0, 0, 0, 0];
        doc.pieces.push(("\u{2}p\r*q\r\u{2}r\r\r", true));
        doc
    };
    let notes = "the Word document's footnotes were placed after its text, numbered from 1";
    for (below, text) in [(BELOW, "a\tb\n\tc1\nAfter\n1r"), (0, "a\tb\nx1*\tc2\nAfter\n1p\n*q\n2r")] {
        let (t, warnings) = place(&mut session(), &document(below));
        assert_eq!(t.plain_text(), text);
        assert_eq!(warnings, [FIELDS, TABLES, notes]);
    }
}

/// The table of a header has merged cells as one of the main text does.
#[test]
fn a_header_table_has_merged_cells() {
    let mut story = Story::default();
    story.rows(&[row(&[(DOWN, "a"), (0, "b")]), row(&[(BELOW, "x"), (0, "c")])]);
    // The main text is 5 characters long, and the header starts after 5 of the header document.
    let papx = [(9, 0, vec![])].into_iter().chain(story.papx.into_iter().map(|(mark, style, properties)| (mark + 10, style, properties)));
    let header = story.text + "\r";
    let doc = Word97 { papx: papx.collect(), ..with_headers("Main\r", &[["", &header, "", "", "", ""]]) };
    let (t, warnings) = place(&mut session(), &doc);
    assert_eq!(t.plain_text(), "Main\na\tb\n\tc");
    assert_eq!(warnings, [TABLES, HEADERS_PLACED]);
}

/// A table in a text box doesn't continue the one that the main text ends with.
#[test]
fn a_set_of_merged_cells_ends_with_its_story() {
    let mut story = Story::default();
    story.rows(&[row(&[(DOWN, "a"), (0, "b")])]);
    let main = story.text.len() as u32;
    story.rows(&[row(&[(BELOW, "x"), (0, "c")]), row(&[(BELOW, "y"), (0, "d")])]);
    let len = story.text.len() as u32 - main + 1;
    let doc = Word97 {
        pieces: vec![((story.text + "\r\r").leak(), true)],
        papx: story.papx,
        ccp_text: Some(main),
        stories: [0, 0, 0, 0, len + 1, 0],
        box_cps: vec![0, len, len + 1],
        boxes: vec![(0, 9), (1, 0)],
        ..Word97::default()
    };
    let (t, warnings) = place(&mut session(), &doc);
    assert_eq!(t.plain_text(), "a\tb\nx\tc\n\td");
    assert_eq!(warnings, [TABLES, BOXES]);
}

/// The tab to a covered cell isn't underlined like the mark of the cell before it, and the row has the
/// paragraph formatting of its last cell that isn't covered.
#[test]
fn a_covered_cell_does_not_format_its_row() {
    let placed = |below: u16| {
        let mut doc = document(&[row(&[(0, "a"), (DOWN, "b")]), row(&[(0, "c"), (below, "")])]);
        // The marks of the last row's cells are underlined, and the first one's paragraph is centered.
        let c = doc.papx[3].0;
        doc.chpx = vec![(c, c + 2, prls(&[(0x2A3E, &[1])]))];
        doc.papx[3].2.extend(prls(&[(0x2403, &[1])]));
        let (t, _) = place(&mut session(), &doc);
        let lined: String = t.runs.iter().filter(|run| run.style.underline).map(|run| run.text.replace('\n', "")).collect();
        (t.plain_text(), lined, t.paragraph_styles().iter().map(|p| p.justify).collect::<Vec<_>>())
    };
    let (left, center) = (Justify::Left, Justify::Center);
    assert_eq!(placed(BELOW), ("a\tb\nc\t\nAfter".into(), String::new(), vec![left, center, left]));
    assert_eq!(placed(0), ("a\tb\nc\t\nAfter".into(), "\t".into(), vec![left, left, left]));
}

/// The text and the warnings that a table places from a `.doc` document, and the text it places from a
/// `.docx` one. The cells have the TCGRFs `merges` and their row and column as text ("r0c1"), and
/// `deleted` are the rows and columns of the deleted ones. A row itself is column 3 there.
fn in_both_formats(merges: &[[u16; 3]], deleted: &[(usize, usize)]) -> (String, Vec<String>, String) {
    let word = |r: usize, c: usize| format!("r{r}c{c}");
    let rows: Vec<Row> = merges
        .iter()
        .enumerate()
        .map(|(r, merges)| Row { cells: (0..3).map(|c| word(r, c)).collect(), ..row(&merges.map(|tcgrf| (tcgrf, ""))) })
        .collect();
    let mut doc = document(&rows);
    for &(r, c) in deleted {
        // Each row has three cells and its mark.
        let at = 4 * r + c;
        let start = if at == 0 { 0 } else { doc.papx[at - 1].0 + 1 };
        doc.chpx.push((start, doc.papx[at].0 + 1, prls(&[(0x0800, &[1])])));
    }
    let (doc, warnings) = place(&mut session(), &doc);

    let cell = |r: usize, c: usize| {
        let across = ["", "<w:hMerge/>", r#"<w:hMerge w:val="restart"/>"#][usize::from(merges[r][c] & 3)];
        let down = ["", "<w:vMerge/>", "", r#"<w:vMerge w:val="restart"/>"#][usize::from(merges[r][c] >> 5)];
        let gone = if deleted.contains(&(r, c)) { r#"<w:cellDel w:id="1" w:author="A"/>"# } else { "" };
        let text = docx_pictures::paragraph(&docx_pictures::words(&word(r, c)));
        format!("<w:tc><w:tcPr>{across}{down}{gone}</w:tcPr>{text}</w:tc>")
    };
    let rows: String = (0..merges.len())
        .map(|r| {
            let gone = if deleted.contains(&(r, 3)) { r#"<w:trPr><w:del w:id="2" w:author="A"/></w:trPr>"# } else { "" };
            format!("<w:tr>{gone}{}</w:tr>", (0..3).map(|c| cell(r, c)).collect::<String>())
        })
        .collect();
    let after = docx_pictures::paragraph(&docx_pictures::words("After"));
    let body = format!("<w:tbl><w:tblGrid>{}</w:tblGrid>{rows}</w:tbl>{after}", "<w:gridCol/>".repeat(3));
    let docx = docx_pictures::package(&docx_pictures::main_part(&body), &[], &[]);
    let (docx, _) = docx_pictures::place(&mut docx_pictures::session(), &docx);
    (doc.plain_text(), warnings, docx.plain_text())
}

/// The TCGRFs of a table's cells, the rows and columns of the deleted ones, and the text it places.
type Case<'a> = (&'a [[u16; 3]], &'a [(usize, usize)], &'a str);

/// A deleted cell of a set merged across doesn't end the set down the table that it is in, also when it is
/// the first one of its row.
#[test]
fn a_deleted_cell_of_a_block_does_not_end_it() {
    let (first, below) = ([ACROSS | DOWN, AFTER | DOWN, 0], [ACROSS | BELOW, AFTER | BELOW, 0]);
    let block = [first, below, below];
    let all_below = [ACROSS | BELOW, AFTER | BELOW, AFTER | BELOW];
    let wide = [[ACROSS | DOWN, AFTER | DOWN, AFTER | DOWN], all_below, all_below];
    let down = [[DOWN, 0, 0], [BELOW, 0, 0], [BELOW, 0, 0]];
    let whole = "r0c0\tr0c2\n\tr1c2\n\tr2c2";
    let cases: [Case<'_>; 14] = [
        (&block, &[], whole),
        // One cell of the second row, and of the third.
        (&block, &[(1, 0)], whole),
        (&block, &[(1, 1)], whole),
        (&block, &[(2, 0)], whole),
        (&block, &[(2, 1)], whole),
        (&block, &[(1, 0), (2, 0)], whole),
        (&block, &[(0, 1)], whole),
        // Without the first cell of the block, the one after it has other edges than the sets below it.
        (&block, &[(0, 0)], "r0c1\tr0c2\nr1c0\tr1c2\n\tr2c2"),
        (&block, &[(0, 0), (1, 0)], "r0c1\tr0c2\n\tr1c2\nr2c0\tr2c2"),
        // All cells of the set, which leave no blank cell, and the whole row.
        (&block, &[(1, 0), (1, 1)], "r0c0\tr0c2\nr1c2\n\tr2c2"),
        (&block, &[(1, 0), (1, 1), (1, 2), (1, 3)], "r0c0\tr0c2\n\tr2c2"),
        // The first two cells of three.
        (&wide, &[(1, 0), (1, 1)], "r0c0\n\n"),
        (&wide, &[(0, 0), (1, 0), (1, 1)], "r0c1\n\nr2c0"),
        // A cell in no set.
        (&down, &[(1, 1)], "r0c0\tr0c1\tr0c2\n\tr1c2\n\tr2c1\tr2c2"),
    ];
    for (merges, deleted, text) in cases {
        let (doc, _, docx) = in_both_formats(merges, deleted);
        assert_eq!(doc, format!("{text}\nAfter"), "{merges:?} {deleted:?}");
        assert_eq!(docx, doc, "{merges:?} {deleted:?}");
    }
}

/// A row whose cells are all deleted, but not its own mark, ends no set and leaves a blank line.
#[test]
fn a_row_of_deleted_cells_ends_no_set() {
    let block = [[ACROSS | DOWN, AFTER | DOWN, 0], [ACROSS | BELOW, AFTER | BELOW, 0], [ACROSS | BELOW, AFTER | BELOW, 0]];
    let plain = [[DOWN, 0, 0], [0, 0, 0], [BELOW, 0, 0]];
    let deleted = [(1, 0), (1, 1), (1, 2)];
    assert_eq!(in_both_formats(&block, &deleted).0, "r0c0\tr0c2\n\n\tr2c2\nAfter");
    assert_eq!(in_both_formats(&plain, &deleted).0, "r0c0\tr0c1\tr0c2\n\n\tr2c1\tr2c2\nAfter");
}

/// A deleted cell without a width doesn't end the set above it, when it is the first of a set merged across.
#[test]
fn a_deleted_cell_without_a_width_ends_no_set() {
    let edges = [0, 0, 1000];
    let first = row_at(&edges, &[(DOWN, "a"), (0, "b")]);
    let middle = row_at(&edges, &[(ACROSS | BELOW, "x"), (AFTER, "c")]);
    let mut doc = document(&[first, middle, row_at(&edges, &[(BELOW, "y"), (0, "d")])]);
    // The first cell of the second row, after the two cells and the mark of the first one.
    let start = doc.papx[2].0 + 1;
    doc.chpx = vec![(start, doc.papx[3].0 + 1, prls(&[(0x0800, &[1])]))];
    assert_eq!(place(&mut session(), &doc).0.plain_text(), "a\tb\nc\n\td\nAfter");
}

/// The tab to the blank cell of a covered set isn't underlined like the mark of the cell that gives it, when
/// the first cell of the set is deleted.
#[test]
fn the_blank_cell_after_a_deleted_one_has_no_line() {
    let mut doc =
        document(&[row(&[(0, "a"), (ACROSS | DOWN, "b"), (AFTER | DOWN, "")]), row(&[(0, "c"), (ACROSS | BELOW, ""), (AFTER | BELOW, "")])]);
    // The marks of the last row's cells.
    let c = doc.papx[4].0;
    doc.chpx = vec![(c + 1, c + 2, prls(&[(0x0800, &[1])])), (c + 2, c + 3, prls(&[(0x2A3E, &[1])]))];
    let (t, _) = place(&mut session(), &doc);
    assert_eq!(t.plain_text(), "a\tb\nc\t\nAfter");
    let lined: String = t.runs.iter().filter(|run| run.style.underline).map(|run| run.text.replace('\n', "")).collect();
    assert_eq!(lined, "");
}

/// The same table places the same text from a `.docx` document.
#[test]
fn a_table_places_the_same_text_as_in_a_docx_document() {
    let tables: [[[u16; 3]; 2]; 6] = [
        [[ACROSS | DOWN, AFTER | DOWN, 0], [ACROSS | BELOW, AFTER | BELOW, 0]],
        [[ACROSS | DOWN, AFTER | DOWN, 0], [BELOW, 0, 0]],
        [[0, DOWN, DOWN], [BELOW, BELOW, BELOW]],
        [[DOWN, ACROSS, AFTER], [ACROSS | BELOW, AFTER, AFTER]],
        [[ACROSS | DOWN, AFTER, AFTER], [ACROSS | BELOW, AFTER, AFTER]],
        [[BELOW, ACROSS | BELOW, AFTER], [BELOW, ACROSS | BELOW, AFTER]],
    ];
    for merges in tables {
        let (doc, warnings, docx) = in_both_formats(&merges, &[]);
        assert_eq!(warnings, [TABLES]);
        assert_eq!(doc, docx, "{merges:?}");
    }
}
