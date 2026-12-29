use super::{GraphSpec, Value, json, semicolon_separated_sheet, separator_line};

// ---------- graph data files ----------

/// The largest graph data file that Graph Data's Import Data and Import Data Sets' `%` columns
/// read, 1 MB (1,048,576 bytes).
pub const MAX_GRAPH_DATA_FILE: usize = 1 << 20;

/// A graph data sheet's size: a row of labels over a graph's categories, a column of labels
/// before its series; a cell's longest text.
const SHEET_ROWS: usize = vectorcraft_doc::MAX_GRAPH_CATEGORIES + 1;
const SHEET_COLS: usize = vectorcraft_doc::MAX_GRAPH_SERIES + 1;
const SHEET_CELL: usize = 256;

/// A graph data file's bytes as text: UTF-16 with its byte-order mark (spreadsheets' "Unicode
/// Text"), else UTF-16 without one when the bytes hold NUL bytes and Import Data Sets' rule gives
/// them a byte order ([`super::utf16_order_without_mark`]), else UTF-8 with or without one.
/// UTF-16 is read as it is after a byte-order mark: an odd last byte is left out, and an unpaired
/// surrogate reads as U+FFFD.
pub fn graph_data_text(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], le: bool| {
        let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|p| if le { u16::from_le_bytes(*p) } else { u16::from_be_bytes(*p) }).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, true),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, false),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => match bytes.contains(&0).then(|| super::utf16_order_without_mark(bytes)).flatten() {
            Some(le) => utf16(bytes, le),
            None => String::from_utf8_lossy(bytes).into_owned(),
        },
    }
}

/// A graph data sheet cell's text: one line (tabs and line breaks become spaces), at most 256
/// characters.
pub fn graph_cell_text(s: &str) -> String {
    s.chars().map(|c| if matches!(c, '\t' | '\r' | '\n') { ' ' } else { c }).take(SHEET_CELL).collect()
}

/// Text from a file or the clipboard as graph data sheet cells, at most a graph's rows and columns:
/// separated as a first line such as `sep=;` says ([`separator_line`]), which is left out; else
/// semicolon-separated by [`semicolon_separated_sheet`], tab-separated when a tab is outside quoted
/// cells in both the tab and comma readings ([`has_unquoted_tab`]), else comma-separated (decided
/// once, so a label with a comma in a tab-separated file stays whole). A value with a decimal comma
/// in a semicolon-separated text gets a decimal point ([`decimal_point`]). A cell that starts with a
/// straight quote runs to the quote that closes it, separators and line breaks included, and `""` in
/// it is one quote; the sheet shows the text inside the quotes, and a
/// number in quotes, or text that is itself in quotes, keeps a pair of quotes, so it stays that
/// label. Other cells are trimmed, and quotes inside them are kept.
pub fn graph_grid_from_text(text: &str) -> Vec<Vec<String>> {
    graph_block_from_text(text, (0, 0))
}

/// The cells [`graph_grid_from_text`] reads in `text`, for a block whose first cell goes into the
/// sheet's row and column `at`: the sheet's first row and first column hold labels. The first line of
/// a block that goes below the first row holds values, whose decimal commas are not separators when
/// the line has semicolons.
pub fn graph_block_from_text(text: &str, at: (usize, usize)) -> Vec<Vec<String>> {
    let (sep, text) = match separator_line(text) {
        Some(named) => named,
        None if semicolon_separated_sheet(text, at.0 > 0) => (';', text),
        None if has_unquoted_tab(text) => ('\t', text),
        None => (',', text),
    };
    sheet_records(text, sep)
        .into_iter()
        .enumerate()
        .map(|(row, r)| {
            r.into_iter()
                .take(SHEET_COLS)
                .enumerate()
                .map(|(col, (t, quoted))| {
                    // The sheet's first row and first column hold labels, which stay as they are.
                    if sep == ';'
                        && !quoted
                        && (at.0 > 0 || row > 0)
                        && (at.1 > 0 || col > 0)
                        && let Some(number) = decimal_point(t.trim())
                    {
                        return graph_cell_text(&number);
                    }
                    let text = graph_cell_text(if quoted { &t } else { t.trim() });
                    let trimmed = text.trim();
                    // Test the final cell text: truncation can make it numeric or leave a pair of
                    // quotes that the sheet would otherwise strip from the label.
                    if quoted && (trimmed.parse::<f64>().is_ok() || (trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"'))) {
                        let inner: String = text.chars().take(SHEET_CELL - 2).collect();
                        format!("\"{inner}\"")
                    } else {
                        text
                    }
                })
                .collect()
        })
        .collect()
}

/// `cell` with a decimal point when it is a number with a decimal comma (`-1,5` gives `-1.5`): digits
/// on both sides of one comma, with or without a sign and an exponent.
fn decimal_point(cell: &str) -> Option<String> {
    let (whole, part) = cell.split_once(',')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let signed_digits = |s: &str| digits(s.strip_prefix(['-', '+']).unwrap_or(s));
    let mut parts = part.splitn(2, ['e', 'E']);
    let fraction = parts.next()?;
    (signed_digits(whole) && digits(fraction) && parts.next().is_none_or(signed_digits)).then(|| format!("{whole}.{part}"))
}

/// Checks whether `text` contains a tab outside quoted cells ([`sheet_records`]) in both the
/// tab-separated and comma-separated readings. In the comma-separated reading, a quoted cell
/// hides a tab only if a straight double quote appears after that tab.
fn has_unquoted_tab(text: &str) -> bool {
    #[derive(Clone, Copy)]
    enum Cell {
        Start,
        Unquoted,
        Quoted,
        AfterQuote,
    }

    impl Cell {
        fn read(&mut self, byte: u8, sep: u8) {
            *self = match (*self, byte) {
                (Self::Quoted, b'"') => Self::AfterQuote,
                (Self::Quoted, _) | (Self::Start | Self::AfterQuote, b'"') => Self::Quoted,
                (_, b'\n') => Self::Start,
                (_, byte) if byte == sep => Self::Start,
                (Self::Start, b' ') => Self::Start,
                _ => Self::Unquoted,
            };
        }
    }

    let last_quote = text.rfind('"');
    let (mut tsv, mut csv) = (Cell::Start, Cell::Start);
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\t' && !matches!(tsv, Cell::Quoted) && !(matches!(csv, Cell::Quoted) && last_quote.is_some_and(|quote| quote > index)) {
            return true;
        }
        tsv.read(byte, b'\t');
        csv.read(byte, b',');
    }
    false
}

/// The first [`SHEET_ROWS`] records of `text` and their first [`SHEET_COLS`] cells, split at `sep` and at line breaks
/// outside quoted cells, each cell's text with whether it was quoted. A cell is quoted when its
/// first character other than spaces is a straight quote: it runs to the quote that closes it
/// (`""` in it is one quote), and text after that quote up to the next separator is added to it.
/// Other quotes are ordinary characters. Only the carriage return of an unquoted CRLF record
/// boundary is left out; interior carriage returns reach cell normalization. A last line break
/// ends the last record.
fn sheet_records(text: &str, sep: char) -> Vec<Vec<(String, bool)>> {
    // A record keeps its first `SHEET_COLS` cells; the text of the others is read past.
    fn end_cell(row: &mut Vec<(String, bool)>, field: &mut String, quoted: &mut bool, only_spaces: &mut bool) {
        *only_spaces = true;
        let cell = (std::mem::take(field), std::mem::take(quoted));
        if row.len() < SHEET_COLS {
            row.push(cell);
        }
    }
    let mut records = vec![];
    let (mut row, mut field, mut quoted, mut inside) = (vec![], String::new(), false, false);
    let mut only_spaces = true;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if inside {
            match ch {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => inside = false,
                c => field.push(c),
            }
            continue;
        }
        match ch {
            '"' if !quoted && only_spaces => {
                field.clear();
                (quoted, inside) = (true, true);
            }
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' => {
                end_cell(&mut row, &mut field, &mut quoted, &mut only_spaces);
                records.push(std::mem::take(&mut row));
                if records.len() == SHEET_ROWS {
                    return records;
                }
            }
            c if c == sep => end_cell(&mut row, &mut field, &mut quoted, &mut only_spaces),
            c => {
                only_spaces &= c == ' ';
                field.push(c);
            }
        }
    }
    if !field.is_empty() || quoted || !row.is_empty() {
        end_cell(&mut row, &mut field, &mut quoted, &mut only_spaces);
        records.push(row);
    }
    records
}

/// A graph data sheet as `graph.setData` takes it: the first row holds the series labels, the
/// first column the category labels (none when all are blank), and the other cells the values (a
/// blank cell, or text that isn't a number, has none), without the empty rows and columns past
/// the data.
pub fn graph_data_from_grid(grid: &[Vec<String>]) -> Value {
    let cell = |r: usize, c: usize| grid.get(r).and_then(|row| row.get(c)).cloned().unwrap_or_default();
    let filled = |s: &String| !s.trim().is_empty();
    // At most a graph's rows and columns, as a file gives (`graph_grid_from_text`): a grid sent by
    // automation is any size, and the values are their product.
    let grid = &grid[..grid.len().min(SHEET_ROWS)];
    let rows = grid.iter().rposition(|r| r.iter().take(SHEET_COLS).any(filled)).map_or(1, |i| i + 1).max(1);
    let cols = grid.iter().take(rows).filter_map(|r| r.iter().take(SHEET_COLS).rposition(filled)).max().map_or(1, |i| i + 1).max(1);
    let label = |s: &str| {
        let s = s.trim();
        // A label typed in straight quotes (as the CSV form takes a number as a label) is the text inside.
        s.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(s).to_string()
    };
    // Series labels up to the last one given (none when all are blank).
    let mut series: Vec<String> = (1..cols).map(|c| label(&cell(0, c))).collect();
    while series.last().is_some_and(String::is_empty) {
        series.pop();
    }
    let mut categories: Vec<String> = (1..rows).map(|r| label(&cell(r, 0))).collect();
    if categories.iter().all(String::is_empty) {
        categories.clear();
    }
    let values: Vec<Vec<Value>> = (1..rows)
        .map(|r| {
            (1..cols)
                .map(|c| {
                    let t = cell(r, c);
                    t.trim().parse::<f64>().ok().filter(|v| v.is_finite() && !t.trim().starts_with('"')).map_or(Value::Null, |v| json!(v))
                })
                .collect()
        })
        .collect();
    json!({ "series": series, "categories": categories, "rows": values })
}

/// Drop right-axis series the data no longer has, so a series added later starts on the left.
pub fn keep_right_series(g: &mut GraphSpec) {
    let count = g.rows.iter().map(Vec::len).max().unwrap_or(0);
    g.right_series.retain(|i| *i < count);
}

/// Drop rows with neither a value nor a label; a label-only row stays, its values blank. Each kept row keeps its own
/// width, so a dropped row wider than the rest adds no blank series.
pub fn drop_empty_rows(g: &mut GraphSpec) {
    let blank: std::collections::HashSet<[usize; 2]> = g.blanks.iter().copied().collect();
    let mut cells: Vec<Vec<Option<f64>>> = g
        .rows
        .iter()
        .take(vectorcraft_doc::MAX_GRAPH_CATEGORIES)
        .enumerate()
        .map(|(c, r)| r.iter().take(vectorcraft_doc::MAX_GRAPH_SERIES).enumerate().map(|(s, v)| (!blank.contains(&[c, s])).then_some(*v)).collect())
        .collect();
    let keep: Vec<bool> = (0..cells.len())
        .map(|c| cells.get(c).is_some_and(|r| r.iter().any(Option::is_some)) || g.categories.get(c).is_some_and(|l| !l.is_empty()))
        .collect();
    if keep.contains(&false) || cells.len() < g.rows.len() {
        let mut k = keep.iter();
        cells.retain(|_| k.next().copied().unwrap_or(false));
        let mut k = keep.iter();
        g.categories.retain(|_| k.next().copied().unwrap_or(true));
        g.set_cells(cells);
    }
}

pub(super) fn fmt_value(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        // Beyond the i64 range the cast would saturate; every f64 that large is a whole number, so
        // `{:.0}` prints its exact digits.
        if v.abs() < 9e18 { format!("{}", v.round() as i64) } else { format!("{v:.0}") }
    } else {
        let s = format!("{:.2}", v).trim_end_matches('0').trim_end_matches('.').to_string();
        // A tiny negative rounds to "-0.00"; show it as plain zero like -0.0.
        if s == "-0" { "0".to_string() } else { s }
    }
}
