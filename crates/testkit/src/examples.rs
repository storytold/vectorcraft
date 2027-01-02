//! Params objects for a command, made from what its params text says about each value.

use std::collections::HashSet;

use serde_json::{Map, Value, json};
use vectorcraft_engine::CommandSpec;
use vectorcraft_engine::cmd::location_keys;
use vectorcraft_engine::cmd::params::{object_body, split_top};

/// The most words of one choice that are tried.
const MOST_WORDS: usize = 8;

/// Words between the `|` of a text that stand for a kind of value.
const KINDS: &[&str] = &["id", "null", "pt", "name", "color", "n", "deg", "index", "number", "or"];

/// Words that start the text of a number.
const UNITS: &[&str] = &[
    "pt",
    "deg",
    "degrees",
    "n",
    "ppi",
    "px",
    "number",
    "whole",
    "integer",
    "percent",
    "percentage",
    "count",
    "points",
    "pct",
    "positive",
    "factor",
];

/// Keys of a word or a name.
const WORD_KEYS: &[&str] = &[
    "name",
    "newName",
    "title",
    "label",
    "text",
    "query",
    "find",
    "characters",
    "word",
    "character",
    "replace",
    "with",
    "prefix",
    "tag",
    "key",
    "to",
    "from",
];

/// Keys of one point.
const POINT_KEYS: &[&str] = &["origin", "center", "at", "point"];

/// Keys of a place in a list, counted from 0.
const INDEX_KEYS: &[&str] = &["index", "subpath", "segment", "anchor", "item", "faceIndex", "row", "column"];

/// One value that a params text describes.
struct Entry<'a> {
    /// The first of its keys.
    key: &'a str,
    /// The command runs without it.
    optional: bool,
    /// What the text says about the value.
    says: &'a str,
}

/// The params objects that the params text of `spec` describes for a command that works on the objects `ids`: an empty
/// one, one with the values that the command needs, and that one with each other value in turn. A choice gives an object
/// for each of its words, and a switch gives one for on and one for off. A key about which the text says nothing gets a
/// number, on and off. Each alternative params object gets its own examples. Keys that name a file or a folder are left out.
pub fn described_params(spec: &CommandSpec, ids: &[u64]) -> Vec<Value> {
    let files: Vec<&str> = location_keys(spec).into_iter().map(|(key, _)| key).collect();
    described(spec.params, &files, ids)
}

/// [`described_params`] of the params text `doc`, without the keys `files`.
fn described(doc: &str, files: &[&str], ids: &[u64]) -> Vec<Value> {
    let mut rest = doc;
    let mut out = vec![json!({})];
    while let Ok((body, after)) = object_body(rest) {
        described_object(body, files, ids, &mut out);
        let after = after.trim_start();
        let Some(next) = after.strip_prefix("or ").or_else(|| after.strip_prefix("| ")) else { break };
        rest = next;
    }
    let mut seen = HashSet::new();
    out.retain(|params| seen.insert(params.to_string()));
    out
}

/// Adds the required values and the variants of one params object to `out`.
fn described_object(body: &str, files: &[&str], ids: &[u64], out: &mut Vec<Value>) {
    let entries: Vec<Entry<'_>> = split_top(body, ',').into_iter().filter_map(entry).filter(|entry| !files.contains(&entry.key)).collect();
    let mut needed = Map::new();
    for entry in entries.iter().filter(|entry| !entry.optional) {
        if let Some(value) = values(entry, ids).into_iter().next() {
            needed.insert(entry.key.to_string(), value);
        }
    }
    out.push(Value::Object(needed.clone()));
    for entry in &entries {
        for value in values(entry, ids) {
            let mut params = needed.clone();
            params.insert(entry.key.to_string(), value);
            out.push(Value::Object(params));
        }
    }
}

/// The value that `text` describes, or `None` for the keys of another command (`…settings as file.new`).
fn entry(text: &str) -> Option<Entry<'_>> {
    let text = text.trim();
    let head = text.split([':', '=', '(']).next()?;
    let says = text.get(head.len()..)?;
    let key = head.split(['|', '?', ' ']).next().filter(|key| key.starts_with(|c: char| c.is_ascii_alphabetic()))?;
    Some(Entry { key, optional: head.contains('?') || says.starts_with('='), says: says.trim_start_matches([':', '=', ' ']) })
}

/// The values to try for `entry`: none when it asks for an object, or for an array of anything but points and IDs.
fn values(entry: &Entry<'_>, ids: &[u64]) -> Vec<Value> {
    // What follows a `;` is about other values.
    let text = split_top(entry.says, ';').first().map_or("", |text| text.trim());
    let (key, word, words) = (entry.key, first_word(text), choice(text));
    let (corners, point, color) = (json!([[30, 40], [90, 80], [150, 50]]), json!([60, 60]), json!("#3366cc"));
    let is_color = text.contains("#rrggbb") || matches!(word, "color" | "colour") || key.to_ascii_lowercase().ends_with("color");
    let is_number = UNITS.contains(&word) || text.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '%' | '°'));
    match (key, word) {
        ("ids", _) => vec![json!(ids)],
        ("id", _) => vec![json!(ids.first())],
        (_, "bool" | "true" | "false") => vec![json!(true), json!(false)],
        _ if text.starts_with("[x") => vec![point_or_rect(key, text)],
        _ if !words.is_empty() => words,
        _ if text.starts_with("[[") => vec![corners],
        _ if text.starts_with("[id") || text.starts_with("[object") => vec![json!(ids)],
        _ if text.starts_with(['[', '{']) => vec![],
        (_, "id" | "object") => vec![json!(ids.first())],
        ("fill" | "stroke", _) => vec![color],
        _ if is_color => vec![color],
        _ if word == "index" || INDEX_KEYS.contains(&key) => vec![json!(0)],
        _ if POINT_KEYS.contains(&key) => vec![point],
        _ if is_number => vec![number(text)],
        _ if WORD_KEYS.contains(&key) || matches!(word, "string" | "name" | "text") => vec![json!("Word")],
        ("points", _) => vec![corners],
        _ => vec![json!(40), json!(true), json!(false)],
    }
}

/// A point or rectangle whose coordinates cross the shapes in the small document used to run commands twice.
fn point_or_rect(key: &str, text: &str) -> Value {
    let coordinates = text.split(']').next().unwrap_or_default();
    if coordinates.split(',').count() == 4 {
        json!([60, 60, 130, 85])
    } else if matches!(key, "to" | "end") {
        json!([190, 145])
    } else {
        json!([60, 60])
    }
}

/// The word or the number that `text` starts with.
fn first_word(text: &str) -> &str {
    text.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '.' | '-')).next().unwrap_or_default()
}

/// The words that `text` gives to choose from: the quoted ones, and the bare ones between `|`.
fn choice(text: &str) -> Vec<Value> {
    let parts = split_top(text, '|');
    let several = parts.len() > 1;
    let words = parts.into_iter().map(str::trim).filter_map(|part| match part.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next(),
        None => Some(first_word(part)).filter(|word| several && word.starts_with(|c: char| c.is_ascii_alphabetic())),
    });
    words.filter(|word| !word.is_empty() && !KINDS.contains(word)).take(MOST_WORDS).map(|word| json!(word)).collect()
}

/// A number that `text` allows: 40, or when the first range in the text (`0–10`, `0..1` or `1 to 9`) leaves 40 out, one of
/// 3, 0.5 and the low end of the range.
fn number(text: &str) -> Value {
    let other = |c: char| !c.is_ascii_digit() && !matches!(c, '.' | '-');
    let range = ["–", "..", " to "].into_iter().find_map(|mark| {
        let (before, after) = text.split_once(mark)?;
        let low: f64 = before.rsplit(other).next()?.parse().ok()?;
        let high: f64 = after.trim_start().split(other).next()?.trim_end_matches('.').parse().ok()?;
        (low < high).then_some(low..=high)
    });
    let Some(range) = range else { return json!(40) };
    if range.contains(&40.0) {
        json!(40)
    } else if range.contains(&3.0) {
        json!(3)
    } else if range.contains(&0.5) {
        json!(0.5)
    } else if range.start().fract() == 0.0 {
        json!(*range.start() as i64)
    } else {
        json!(range.start())
    }
}

#[cfg(test)]
mod tests {
    use vectorcraft_engine::{check_keys, command_specs};

    use super::*;

    /// Each value of a params text is tried together with the values that the command needs. Keys of files, of lists of
    /// objects and of another command get no value.
    #[test]
    fn a_params_text_gives_an_object_for_each_of_its_values() {
        let doc = "{ids, mode: \"add\"|remove|null (default add), amount?|by?: % (0–1, default 1), width=6, copy?, color?: #rrggbb, start?: [x, y], \
                   rows?: [{x, y}], path?: string, …settings as file.new} → {count: number}";
        let with = |key: &str, value: Value| {
            let mut params = json!({"ids": [2, 3], "mode": "add"});
            params[key] = value;
            params
        };
        let expected = [
            json!({}),
            json!({"ids": [2, 3], "mode": "add"}),
            with("mode", json!("remove")),
            with("amount", json!(0.5)),
            with("width", json!(40)),
            with("copy", json!(40)),
            with("copy", json!(true)),
            with("copy", json!(false)),
            with("color", json!("#3366cc")),
            with("start", json!([60, 60])),
        ];
        assert_eq!(described(doc, &["path"], &[2, 3]), expected);
        assert_eq!(described("no parameters", &[], &[2, 3]), [json!({})]);
        assert_eq!(
            described("{rect: [x, y, width, height]} or {from: [x,y], to: [x,y]} → {ids}", &[], &[]),
            [json!({}), json!({"rect": [60, 60, 130, 85]}), json!({"from": [60, 60], "to": [190, 145]})],
        );
        assert_eq!(
            described("{start: [x, y], end: [x, y]} or {rect: [x, y, w, h] | trim}", &[], &[]),
            [json!({}), json!({"start": [60, 60], "end": [190, 145]}), json!({"rect": [60, 60, 130, 85]})],
        );
        assert_eq!(
            described("{index, pos: pt} | {dx?: pt, dy?: pt} or {copy: bool} → {moved} | {ignored: pt}", &[], &[]),
            [json!({}), json!({"index": 0, "pos": 40}), json!({"dx": 40}), json!({"dy": 40}), json!({"copy": true}), json!({"copy": false})],
        );
    }

    /// A number lies in the first range that its text names.
    #[test]
    fn a_number_is_one_that_the_text_allows() {
        let numbers = [
            ("pt", json!(40)),
            ("% (1..400)", json!(40)),
            ("0–10", json!(3)),
            ("-1 to 1, default 0", json!(0.5)),
            ("ppi, 72–2400 (default 300)", json!(72)),
            ("0.05–0.25", json!(0.05)),
            ("default 5, up to 100", json!(40)),
        ];
        for (text, value) in numbers {
            assert_eq!(number(text), value, "{text}");
        }
    }

    /// Every key that is given to a command is one that the command takes, and most commands get a value.
    #[test]
    fn the_objects_of_every_command_have_keys_that_it_takes() {
        let mut with_values = 0;
        for spec in command_specs() {
            let objects = described_params(spec, &[2, 3]);
            for params in &objects {
                check_keys(spec.id, spec.params, params).unwrap_or_else(|e| panic!("{} {params}: {e}", spec.id));
            }
            with_values += usize::from(objects.len() > 1);
        }
        assert!(with_values > command_specs().len() / 2, "only {with_values} commands get a value");
    }
}
