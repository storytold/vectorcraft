//! CSV Rows: an example VectorCraft panel plug-in (plug-in ABI v1, see `docs/plugins.md`).
//!
//! Its panel reads a CSV file picked with its file field. Place Text makes a text variable and a
//! text frame bound to it for each of the file's columns, and a data set for each of its rows
//! (`variable.define`, `text.create`, `variable.bind`, `dataset.new`, `dataset.select`); Previous
//! Row and Next Row step the document through the rows (`dataset.prev`, `dataset.next`). Each
//! click is one undo step. Its manifest names those commands in `commandAllowlist`, and installing
//! it asks for the `ui.panel` and `commands` permissions. The document keeps the variables, the rows
//! and which one is applied; the plug-in keeps the file's name, columns and rows in the `state` the
//! host keeps for it, and reads nothing of the document. So Place Text always makes new variables
//! and data sets: in a document that already has one with the same name, the host refuses the
//! click, runs none of its commands and shows why under the panel. A file with more columns or rows
//! than one click can place, or that gives two rows the same name, is refused when it loads. Only
//! `serde_json` is used: no imports, no WASI.

use serde_json::{Map, Value, json};

const MANIFEST: &str = r#"{
  "id": "org.vectorcraft.example.csv-rows",
  "name": "CSV Rows",
  "version": "1.1.0",
  "kind": "panel",
  "api": 2,
  "permissions": ["ui.panel", "commands"],
  "commandAllowlist": ["variable.define", "text.create", "variable.bind", "dataset.new", "dataset.select", "dataset.prev", "dataset.next"],
  "author": "VectorCraft contributors",
  "description": "Steps text bound to the columns of a CSV file through its rows; an example of a panel plug-in."
}"#;

/// Most columns a file may have: Place Text runs three commands for each.
const MAX_COLUMNS: usize = 32;

/// Most rows a file may have: Place Text makes a data set for each. With [`MAX_COLUMNS`] and the
/// select, a click runs at most 225 of the 256 commands an answer may hold.
const MAX_ROWS: usize = 128;

/// Most bytes of JSON the host keeps as a panel's state.
const MAX_STATE: usize = 4 << 20;

/// Longest variable or data set name the host takes, in characters.
const MAX_NAME: usize = 255;

#[unsafe(no_mangle)]
pub extern "C" fn vc_abi_version() -> u32 {
    1
}

/// `len << 32 | ptr` of the UTF-8 manifest JSON.
#[unsafe(no_mangle)]
pub extern "C" fn vc_manifest() -> u64 {
    pack(MANIFEST.as_bytes())
}

/// A block of `size` bytes the host writes the input and the parameters into. Never freed: every
/// event gets a fresh instance.
#[unsafe(no_mangle)]
pub extern "C" fn vc_alloc(size: u32) -> u32 {
    let mut block = Vec::<u8>::with_capacity(size as usize);
    let ptr = block.as_mut_ptr();
    std::mem::forget(block);
    ptr as u32
}

/// Answers one event of the panel: `{"event", "state", "values", "objects"}` in, `{"panel",
/// "state", "commands"}` out, or `{"error"}`, which the host shows under the panel.
///
/// # Safety
/// The host guarantees the input block came from `vc_alloc` and holds `input_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_run(input: *const u8, input_len: u32, _params: *const u8, _params_len: u32) -> i64 {
    // SAFETY: see the function's contract.
    let input = unsafe { std::slice::from_raw_parts(input, input_len as usize) };
    let answer = match serde_json::from_slice::<Value>(input) {
        Ok(input) => answer(&input).unwrap_or_else(|e| json!({"error": e})),
        Err(_) => json!({"error": "the panel's input isn't JSON"}),
    };
    output(&answer)
}

/// What the panel shows, keeps and runs after the event `input` hands it.
fn answer(input: &Value) -> Result<Value, String> {
    let event = &input["event"];
    let mut state = if input["state"].is_object() { input["state"].clone() } else { json!({}) };
    let mut commands = Vec::new();
    match (event["type"].as_str(), event["target"].as_str()) {
        (Some("file"), Some("csv")) => {
            let data = event["dataBase64"].as_str().unwrap_or_default();
            let bytes = base64_decode(data).ok_or("the file's bytes didn't decode")?;
            let (columns, rows) = table(&csv_text(&bytes)?)?;
            state = kept(json!({"file": event["name"], "columns": columns, "rows": rows}))?;
        }
        (Some("click"), Some("place")) => {
            let columns = columns_of(&state);
            for (i, column) in columns.iter().enumerate() {
                commands.push(json!({"command": "variable.define", "params": {"name": column, "kind": "text"}}));
                // The new text frame is selected, so the bind that follows acts on it.
                commands.push(json!({"command": "text.create", "params": {"x": 72, "y": 96 + 36 * i, "text": column, "size": 24}}));
                commands.push(json!({"command": "variable.bind", "params": {"variable": column}}));
            }
            let rows = state["rows"].as_array().cloned().unwrap_or_default();
            for row in &rows {
                commands.push(json!({"command": "dataset.new", "params": {"name": row["name"], "values": row["values"]}}));
            }
            if let Some(first) = rows.first() {
                commands.push(json!({"command": "dataset.select", "params": {"name": first["name"]}}));
            }
        }
        (Some("click"), Some("previous")) => commands.push(json!({"command": "dataset.prev"})),
        (Some("click"), Some("next")) => commands.push(json!({"command": "dataset.next"})),
        _ => {}
    }
    Ok(json!({"panel": panel(&state), "state": state, "commands": commands}))
}

/// `state` when the host keeps it: at most [`MAX_STATE`] bytes of JSON, which quotes and
/// backslashes in the cells take two of each. A larger one is refused when the file loads.
fn kept(state: Value) -> Result<Value, String> {
    let size = serde_json::to_vec(&state).map_or(usize::MAX, |b| b.len());
    if size > MAX_STATE {
        return Err(format!("the file's rows take {size} bytes kept; this panel keeps at most {MAX_STATE}"));
    }
    Ok(state)
}

/// The panel's items for what it keeps.
fn panel(state: &Value) -> Value {
    let columns = columns_of(state);
    let file = state["file"].as_str();
    // The document, not the panel, knows whether the text is placed (an undo takes it away), so
    // the buttons stay on and a click the document can't take says why under the panel.
    let loaded = !columns.is_empty();
    let status = match file {
        Some(file) if columns.is_empty() => format!("{file}: no text columns"),
        Some(file) => format!("{file}: {}", columns.join(", ")),
        None => "Load a CSV whose first row names its columns.".to_string(),
    };
    json!({"items": [
        {"type": "file", "id": "csv", "label": "Load CSV…", "extensions": ["csv", "tsv", "txt"]},
        {"type": "text", "text": status},
        {"type": "button", "id": "place", "label": "Place Text for Each Column", "enabled": loaded},
        {"type": "separator"},
        {"type": "row", "items": [
            {"type": "button", "id": "previous", "label": "◀ Previous Row", "enabled": loaded},
            {"type": "button", "id": "next", "label": "Next Row ▶", "enabled": loaded},
        ]},
    ]})
}

/// The columns the panel keeps.
fn columns_of(state: &Value) -> Vec<String> {
    state["columns"].as_array().map(|c| c.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
}

/// The file's text: UTF-16 with a byte-order mark, else UTF-8 with or without a byte-order mark,
/// else Windows-1252. A file with a byte-order mark must be valid in its encoding.
fn csv_text(bytes: &[u8]) -> Result<String, String> {
    let utf16 = match bytes {
        [0xFF, 0xFE, rest @ ..] => Some((rest, true)),
        [0xFE, 0xFF, rest @ ..] => Some((rest, false)),
        _ => None,
    };
    if let Some((bytes, le)) = utf16 {
        let (units, odd) = bytes.as_chunks::<2>();
        if !odd.is_empty() {
            return Err("the file is not valid UTF-16".to_string());
        }
        let units = units.iter().map(|&c| if le { u16::from_le_bytes(c) } else { u16::from_be_bytes(c) });
        return char::decode_utf16(units).collect::<Result<String, _>>().map_err(|_| "the file is not valid UTF-16".to_string());
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok(text.strip_prefix('\u{feff}').unwrap_or(text).to_string()),
        Err(_) if bytes.starts_with(b"\xEF\xBB\xBF") => Err("the file is not valid UTF-8".to_string()),
        Err(_) => {
            const HIGH: [char; 32] = [
                '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž', '\u{8F}', '\u{90}', '‘', '’', '“', '”', '•',
                '–', '\u{2014}', '˜', '™', 'š', '›', 'œ', '\u{9D}', 'ž', 'Ÿ',
            ];
            Ok(bytes
                .iter()
                .map(|&b| match b {
                    0x80..=0x9F => HIGH[usize::from(b - 0x80)],
                    _ => char::from(b),
                })
                .collect())
        }
    }
}

/// The text variables the header of CSV `text` names and its rows, roughly as Import Data Sets
/// reads them: records that aren't blank, split at tabs when the first record has one outside
/// quotes and else at commas, unquoted (a quoted cell may hold line breaks) and trimmed. Left out
/// of the columns: a first cell `name` (it names the rows), empty cells, and cells starting with
/// `#`, `@` or `%` (visibility, image and graph variables). Each row is `{name, values}`: its first
/// cell when the header's is `name`, else `Row <n>` (`Row <n> (2)` and so on when another row has
/// that name), and its cell under each column. More than [`MAX_COLUMNS`] columns or [`MAX_ROWS`]
/// rows, two rows the file gives the same name, two text columns with the same name, a column or
/// row name longer than [`MAX_NAME`] characters, or a quoted cell that isn't closed, is an error.
fn table(text: &str) -> Result<(Vec<String>, Vec<Value>), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = records(text, separator(text))?.into_iter();
    let Some(header) = lines.next() else { return Ok((Vec::new(), Vec::new())) };
    let named = header.first().is_some_and(|c| c.eq_ignore_ascii_case("name"));
    let columns: Vec<(usize, String)> = header
        .iter()
        .enumerate()
        .skip(usize::from(named))
        .filter(|(_, c)| !c.is_empty() && !c.starts_with(['#', '@', '%']))
        .map(|(i, c)| (i, c.clone()))
        .collect();
    if columns.len() > MAX_COLUMNS {
        return Err(format!("the file has {} text columns; this panel places at most {MAX_COLUMNS}", columns.len()));
    }
    // Each column becomes a text variable, and variable names must differ.
    let mut headers = std::collections::BTreeSet::new();
    if let Some((_, c)) = columns.iter().find(|(_, c)| !headers.insert(c.as_str())) {
        return Err(format!("the file has more than one column \"{c}\""));
    }
    let long = |name: &str| name.chars().count() > MAX_NAME;
    if columns.iter().any(|(_, c)| long(c)) {
        return Err(format!("the file has a column name longer than {MAX_NAME} characters"));
    }
    let lines: Vec<Vec<String>> = lines.collect();
    if lines.len() > MAX_ROWS {
        return Err(format!("the file has {} rows; this panel places at most {MAX_ROWS}", lines.len()));
    }
    // The names the file gives are kept for their rows, so a row it leaves unnamed is given one no
    // other row has: each becomes a data set, and data set names must differ.
    let given = |cells: &Vec<String>| cells.first().filter(|first| named && !first.is_empty()).cloned();
    let mut taken = std::collections::BTreeSet::new();
    for name in lines.iter().filter_map(&given) {
        if long(&name) {
            return Err(format!("the file names a row with more than {MAX_NAME} characters"));
        }
        if !taken.insert(name.clone()) {
            return Err(format!("the file names more than one row \"{name}\""));
        }
    }
    let rows = lines
        .iter()
        .enumerate()
        .map(|(n, cells)| {
            let name = given(cells).unwrap_or_else(|| {
                let first = format!("Row {}", n + 1);
                let (mut name, mut k) = (first.clone(), 2);
                while taken.contains(&name) {
                    name = format!("{first} ({k})");
                    k += 1;
                }
                taken.insert(name.clone());
                name
            });
            let values: Map<String, Value> = columns.iter().map(|(i, c)| (c.clone(), json!(cells.get(*i).cloned().unwrap_or_default()))).collect();
            json!({"name": name, "values": values})
        })
        .collect();
    Ok((columns.into_iter().map(|(_, c)| c).collect(), rows))
}

/// The separator of CSV `text`: a tab when its first record that isn't blank has one outside
/// quotes, else a comma. A record of white space and commas alone is blank.
fn separator(text: &str) -> char {
    let (mut quoted, mut tab, mut seen) = (false, false, false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            // A doubled quote in a quoted cell is a quote the cell holds.
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                seen = true;
            }
            '"' => quoted = !quoted,
            '\t' if !quoted => tab = true,
            '\n' | '\r' if !quoted => {
                if seen {
                    break;
                }
                tab = false;
            }
            ',' if !quoted => {}
            c if !c.is_whitespace() => seen = true,
            _ => {}
        }
    }
    if tab && seen { '\t' } else { ',' }
}

/// The records of CSV `text`, each its cells: split at `sep` and at line breaks outside quotes,
/// unquoted and trimmed. A blank record is left out, by the rule [`separator`] uses: one of white
/// space and commas outside quotes alone. A quoted cell still open at the end of the text is an
/// error.
fn records(text: &str, sep: char) -> Result<Vec<Vec<String>>, String> {
    let (mut records, mut cells, mut cell, mut quoted, mut seen) = (Vec::new(), Vec::new(), String::new(), false, false);
    let mut end = |cells: &mut Vec<String>, cell: &mut String, seen: &mut bool| {
        cells.push(std::mem::take(cell));
        let record: Vec<String> = std::mem::take(cells).into_iter().map(|c| c.trim().to_string()).collect();
        if std::mem::take(seen) {
            records.push(record);
        }
    };
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
                seen = true;
            }
            '"' => quoted = !quoted,
            c if c == sep && !quoted => cells.push(std::mem::take(&mut cell)),
            '\r' if !quoted && chars.peek() == Some(&'\n') => {}
            '\n' | '\r' if !quoted => end(&mut cells, &mut cell, &mut seen),
            c => {
                seen |= !c.is_whitespace() && (quoted || c != ',');
                cell.push(c);
            }
        }
    }
    if quoted {
        return Err("the file has a quoted cell that isn't closed".to_string());
    }
    end(&mut cells, &mut cell, &mut seen);
    Ok(records)
}

/// Standard base64 with padding, as the host encodes a file; `None` for anything else.
fn base64_decode(s: &str) -> Option<Vec<u8>> {
    fn value(c: u8) -> Option<u32> {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        Some(u32::from(v))
    }
    let s = s.as_bytes();
    if !s.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    for chunk in s.chunks(4) {
        let pad = chunk.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 {
            return None;
        }
        let mut n = 0u32;
        for &c in &chunk[..4 - pad] {
            n = n << 6 | value(c)?;
        }
        n <<= 6 * pad as u32;
        out.extend_from_slice(&[(n >> 16) as u8, (n >> 8) as u8, n as u8][..3 - pad]);
    }
    Some(out)
}

/// Hands `v` to the host as JSON.
fn output(v: &Value) -> i64 {
    let Ok(bytes) = serde_json::to_vec(v) else { return -1 };
    pack(bytes.leak()) as i64
}

fn pack(bytes: &[u8]) -> u64 {
    ((bytes.len() as u64) << 32) | bytes.as_ptr() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_inside_quotes_does_not_choose_the_separator() {
        let (columns, rows) = table("\"First\tName\",City\nAlice,Paris\n").unwrap();
        assert_eq!(columns, ["First\tName", "City"]);
        assert_eq!(rows[0]["values"], json!({"First\tName": "Alice", "City": "Paris"}));
        let (columns, _) = table("\n\nA\tB\n1\t2\n").unwrap();
        assert_eq!(columns, ["A", "B"], "a tab-separated file after blank lines");
        let (columns, _) = table("A,B\n1\t2\n").unwrap();
        assert_eq!(columns, ["A", "B"], "a tab in a later record");
    }

    #[test]
    fn a_blank_first_record_does_not_choose_the_separator() {
        let (columns, rows) = table("\t\nA,B\n1,2\n").unwrap();
        assert_eq!(columns, ["A", "B"]);
        assert_eq!(rows[0]["values"], json!({"A": "1", "B": "2"}));
        let (columns, _) = table(" \t \nA\tB\n1\t2\n").unwrap();
        assert_eq!(columns, ["A", "B"], "a tab-separated file after a blank record");
        let (columns, rows) = table(",,\nA\tB\n1\t2\n").unwrap();
        assert_eq!(columns, ["A", "B"], "a record of commas alone is no header");
        assert_eq!(rows[0]["values"], json!({"A": "1", "B": "2"}));
        let (columns, _) = table("\",\"\tB\n1\t2\n").unwrap();
        assert_eq!(columns, [",", "B"], "a quoted comma is a header's content");
    }

    #[test]
    fn rows_have_names_no_other_row_has() {
        let (_, rows) = table("name,Title\nRow 2,A\n,B\n").unwrap();
        let names: Vec<&Value> = rows.iter().map(|r| &r["name"]).collect();
        assert_eq!(names, [&json!("Row 2"), &json!("Row 2 (2)")]);
        let (_, rows) = table("name,Title\n,A\nRow 1,B\n").unwrap();
        assert_eq!((&rows[0]["name"], &rows[1]["name"]), (&json!("Row 1 (2)"), &json!("Row 1")));
        assert!(table("name,Title\nA,1\nA,2\n").unwrap_err().contains("more than one row \"A\""));
    }

    #[test]
    fn a_quoted_cell_must_be_closed() {
        assert!(table("Title\n\"Alice\nBob").is_err());
        let (_, rows) = table("Title\n\"Alice\nBob\"\n").unwrap();
        assert_eq!(rows[0]["values"], json!({"Title": "Alice\nBob"}), "a closed multi-line cell");
    }

    #[test]
    fn two_text_columns_may_not_have_one_name() {
        assert!(table("Title,Title\nA,B\n").unwrap_err().contains("more than one column \"Title\""));
        let (columns, _) = table("name,Title,#Title\nA,B,true\n").unwrap();
        assert_eq!(columns, ["Title"], "a visibility column is not a text column");
    }

    #[test]
    fn names_the_host_takes_load_and_longer_ones_do_not() {
        let fits = "n".repeat(MAX_NAME);
        let (columns, rows) = table(&format!("name,{fits}\n{fits},A\n")).unwrap();
        assert_eq!((columns[0].as_str(), &rows[0]["name"]), (fits.as_str(), &json!(fits)));
        let long = "n".repeat(MAX_NAME + 1);
        assert!(table(&format!("{long}\nA\n")).unwrap_err().contains("column name longer than 255"));
        assert!(table(&format!("name,Title\n{long},A\n")).unwrap_err().contains("more than 255 characters"));
    }

    #[test]
    fn state_larger_than_the_host_keeps_is_refused() {
        // A cell of quotes takes two bytes of JSON for each.
        let quotes = "\"".repeat(MAX_STATE / 2 + 1);
        let state = json!({"file": "big.csv", "columns": ["Title"], "rows": [{"name": "Row 1", "values": {"Title": quotes}}]});
        assert!(kept(state).unwrap_err().contains("this panel keeps at most"));
        let small = json!({"file": "small.csv", "columns": ["Title"], "rows": [{"name": "Row 1", "values": {"Title": "\"A\""}}]});
        assert_eq!(kept(small.clone()), Ok(small));
    }

    #[test]
    fn a_doubled_quote_is_content_of_its_record() {
        let (columns, rows) = table("\"\"\"\"\nA\tB\n").unwrap();
        assert_eq!(columns, ["\""]);
        assert_eq!(rows[0]["values"], json!({"\"": "A\tB"}));
        let (columns, _) = table("\"\"\nA\tB\n1\t2\n").unwrap();
        assert_eq!(columns, ["A", "B"], "an empty quoted cell leaves its record blank");
    }
}
