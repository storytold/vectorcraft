//! What a text file leaves unsaid: its byte order without a mark, and the separator of its cells.

/// The byte order of `bytes`, which hold NUL bytes and no byte-order mark, read as UTF-16:
/// `Some(true)` for little-endian, or `None` when they don't read as UTF-16. At least half of the
/// two-byte units must hold a NUL byte, as characters from U+0001 to U+00FF do; a file with fewer,
/// such as UTF-8 or Windows-1252 text with stray NUL bytes, is refused. The byte order is the one
/// that reads a line break (`\n` or `\r`). The other order reads one only from U+0A00 or U+0D00,
/// so a file that reads one in both orders is refused. A file that reads none in either order (one
/// line) is big-endian when more of its units start with a NUL byte than end with one, as
/// characters from U+0001 to U+00FF do in that order, and little-endian otherwise. An odd last
/// byte is left out of the count.
pub fn utf16_order_without_mark(bytes: &[u8]) -> Option<bool> {
    let units = bytes.as_chunks::<2>().0;
    if units.iter().filter(|c| c.contains(&0)).count() * 2 < units.len() {
        return None;
    }
    let is_line_break = |u: u16| matches!(u, 0x0A | 0x0D);
    let lines_le = units.iter().any(|&c| is_line_break(u16::from_le_bytes(c)));
    let lines_be = units.iter().any(|&c| is_line_break(u16::from_be_bytes(c)));
    match (lines_le, lines_be) {
        (true, true) => None,
        (false, false) => Some(units.iter().filter(|c| c[0] == 0).count() <= units.iter().filter(|c| c[1] == 0).count()),
        (_, lines_be) => Some(!lines_be),
    }
}

/// How many lines after the header [`semicolon_separated`] looks at.
const ROWS_READ: usize = 10;

/// The separator that a first line such as `sep=;` names, and the text after that line. The line
/// is `sep=` in any case and one character: a tab, or an ASCII punctuation character other than a
/// straight quote. `None` for any other first line, a quoted `"sep=;"` included.
pub fn separator_line(text: &str) -> Option<(char, &str)> {
    let (line, rest) = text.split_once('\n').unwrap_or((text, ""));
    let line = line.strip_suffix('\r').unwrap_or(line);
    let (key, value) = line.split_at_checked(4)?;
    let mut value = value.chars();
    let separator = value.next().filter(|c| *c == '\t' || (c.is_ascii_punctuation() && *c != '"'))?;
    (key.eq_ignore_ascii_case("sep=") && value.next().is_none()).then_some((separator, rest))
}

/// Whether the cells of `text` are separated by tabs: its header (the first line that isn't
/// blank), read with tabs between cells, has a tab outside quotes and no comma outside quotes.
pub fn tab_separated(text: &str) -> bool {
    unquoted_separators(text, '\t', &[','], Quotes::AtStart, 1) == [(true, false)]
}

/// Whether the cells of `text` are separated by semicolons: its header (the first line that isn't
/// blank), read with semicolons between cells, has a semicolon outside quotes and no comma or tab
/// outside quotes. When there are data rows to read, at least one of the first [`ROWS_READ`] must
/// also have a semicolon outside quotes. A file of one column whose name holds a semicolon stays
/// one column when it has data rows and none of the data rows read has a semicolon outside quotes.
pub fn semicolon_separated(text: &str) -> bool {
    separated_like_its_header(&unquoted_separators(text, ';', &[',', '\t'], Quotes::AtStart, 1 + ROWS_READ))
}

/// [`semicolon_separated`] for the cells of a graph data sheet, where a quote after leading spaces
/// starts a quoted cell too. A line of separators counts, and a tab outside quotes anywhere rules
/// out semicolons. `values`: the first line holds values, so a comma between two digits there is
/// a decimal comma.
pub fn semicolon_separated_sheet(text: &str, values: bool) -> bool {
    let quotes = if values { Quotes::AfterSpacesAndDecimals } else { Quotes::AfterSpaces };
    separated_like_its_header(&unquoted_separators(text, ';', &[',', '\t'], quotes, 1 + ROWS_READ))
}

/// Whether the first of `lines` ([`unquoted_separators`]) has the separator and no other, and one of
/// the lines after it, when there are any, has the separator too.
fn separated_like_its_header(lines: &[(bool, bool)]) -> bool {
    match lines {
        [(true, false), rows @ ..] => rows.is_empty() || rows.iter().any(|(separated, _)| *separated),
        _ => false,
    }
}

/// Where a straight quote starts a quoted cell.
#[derive(Clone, Copy, PartialEq)]
enum Quotes {
    /// At the start of the cell.
    AtStart,
    /// After leading spaces too.
    AfterSpaces,
    /// After leading spaces too, and a comma between two digits is a decimal comma.
    AfterSpacesAndDecimals,
}

/// For each of the first `count` lines of `text` that aren't blank, read with `separator` between
/// cells: whether it has a `separator`, and whether it has one of `others`, outside quotes. A cell
/// that starts with a straight quote (`quotes`) runs to its closing quote, line breaks included.
/// When a quoted cell never closes, leave out its unfinished line, except the first one, whose
/// separator the reader needs to report the open quote. For a graph sheet, count separator-only
/// lines and return no lines if a quote never closes or any unquoted tab is found.
fn unquoted_separators(text: &str, separator: char, others: &[char], quotes: Quotes, count: usize) -> Vec<(bool, bool)> {
    let sheet = quotes != Quotes::AtStart;
    let mut lines = Vec::new();
    let mut after_digit = false;
    // `start`: nothing but `\r` read yet in this cell. `blank`: no cell on this line is quoted or
    // holds anything but white space yet.
    let (mut in_quotes, mut start, mut blank, mut line) = (false, true, true, (false, false));
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let decimal = c == ',' && after_digit && quotes == Quotes::AfterSpacesAndDecimals && chars.peek().is_some_and(char::is_ascii_digit);
        after_digit = c.is_ascii_digit();
        match c {
            ' ' if start && quotes != Quotes::AtStart => continue,
            '"' if in_quotes => {
                if chars.peek() == Some(&'"') {
                    chars.next();
                } else {
                    in_quotes = false;
                }
            }
            '"' if start => (in_quotes, blank) = (true, false),
            _ if in_quotes => {}
            '\r' if !sheet || chars.peek() == Some(&'\n') => continue,
            '\n' => {
                if !blank && lines.len() < count {
                    lines.push(line);
                    if !sheet && lines.len() == count {
                        return lines;
                    }
                }
                (start, blank, line) = (true, true, (false, false));
                continue;
            }
            c if c == separator => {
                line.0 = true;
                blank &= !sheet;
                start = true;
                continue;
            }
            '\t' if sheet => return Vec::new(),
            c => {
                line.1 |= !decimal && others.contains(&c);
                blank &= c.is_whitespace();
            }
        }
        start = false;
    }
    if in_quotes && sheet {
        return Vec::new();
    }
    if in_quotes && !lines.is_empty() {
        return lines;
    }
    if !blank && lines.len() < count {
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_first_line_names_the_separator() {
        assert_eq!(separator_line("sep=;\r\nName;City"), Some((';', "Name;City")));
        assert_eq!(separator_line("SEP=\t\nName\tCity"), Some(('\t', "Name\tCity")));
        assert_eq!(separator_line("sep=|"), Some(('|', "")));
        for header in ["sep=", "sep=;;\nx", "sep=a\nx", "sep=\"\nx", "\"sep=;\"\nx", "Name;City\nx", "séparé\nx"] {
            assert_eq!(separator_line(header), None, "{header:?}");
        }
    }

    #[test]
    fn a_graph_data_sheet_allows_spaces_before_a_quote_and_decimal_commas_in_values() {
        let quoted = "Quarter; \"Revenue, net\";Cost\nQ1;1;2";
        assert!(semicolon_separated_sheet(quoted, false) && !semicolon_separated(quoted));
        for text in ["1,5;2\n3;4,5", "-1,5;2"] {
            assert!(semicolon_separated_sheet(text, true) && !semicolon_separated_sheet(text, false), "{text:?}");
        }
        for text in ["1, 5;2", "a,5;2\n3;4", "1,b;2", "1,5\n2,5"] {
            assert!(!semicolon_separated_sheet(text, true), "{text:?}");
        }
    }

    #[test]
    fn a_header_with_an_open_quote_keeps_its_separator() {
        assert!(tab_separated("Name\t\"City\nAnn\tParis"));
        assert!(semicolon_separated("\nName;\"City\nAnn;Paris"));
        assert!(!semicolon_separated_sheet("Name;\"City\nAnn;1", false));
        for text in ["Name,\"City\nAnn\tParis", "\"Name\tCity\nAnn\tParis"] {
            assert!(!tab_separated(text), "{text:?}");
        }
    }

    #[test]
    fn semicolons_separate_cells_when_the_header_and_a_row_have_them() {
        for text in [
            "Name;City\nAnn;Paris\n",
            "\n;;\nName;City\nAnn\nBob;Oslo",
            "\"Last, First\";City\n\"a\nb\";c",
            ";2024\nQ1;1,5",
            "Name;\"a\tb\"\nAnn;1",
            "Name;City",
            "Name;City\nAnn;\"Paris",
        ] {
            assert!(semicolon_separated(text), "{text:?}");
        }
        for text in [
            "Name;City,Zip\na;b,c",
            "Name\nAnn;Paris",
            "Name; full\nAnn\nBob",
            "\"Name;City\"\nAnn;Paris",
            "Name;City\tZip\na;b\tc",
            "Name; full\n\"\"\n",
            "Name; full\n\" \"",
            "",
        ] {
            assert!(!semicolon_separated(text), "{text:?}");
        }
    }
}
