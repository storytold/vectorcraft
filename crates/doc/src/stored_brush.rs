//! Finds the brush that a name stands for among the brushes stored in a document.

use std::collections::HashSet;

use serde_json::Value;

/// The brush that the strokes naming `name` draw with, of the `entries` of a stored brush library, as
/// `read` reads it. An entry that `read` gives `None` for is no brush, and is passed over.
///
/// It is the first brush stored under the name. The second and later brushes of a repeated name take
/// the numbers from 2 on, in order, that no stored brush of the library has: with "Ink", "Ink" and "Ink"
/// stored they are "Ink 2" and "Ink 3", and with an "Ink 2" stored as well, "Ink 3" and "Ink 4".
pub fn find_stored_brush<T>(entries: &[Value], name: &str, read: impl Fn(&Value) -> Option<T>) -> Option<T> {
    fn name_of(entry: &Value) -> Option<&str> {
        entry.get("name").and_then(Value::as_str)
    }
    fn named<'a>(entries: &'a [Value], name: &'a str) -> impl Iterator<Item = &'a Value> {
        entries.iter().filter(move |entry| name_of(entry) == Some(name))
    }
    if let Some(brush) = named(entries, name).find_map(&read) {
        return Some(brush);
    }
    // Only duplicate names can resolve to a name absent from the stored entries.
    let (base, suffix) = name.rsplit_once(' ')?;
    let number = suffix.parse::<u64>().ok()?;
    if number < 2 || suffix != number.to_string() {
        return None;
    }
    let mut reserved = HashSet::new();
    for entry in entries {
        let Some(suffix) = name_of(entry).and_then(|name| name.strip_prefix(base)?.strip_prefix(' ')) else { continue };
        if let Ok(n) = suffix.parse::<u64>()
            && (2..=number).contains(&n)
            && suffix == n.to_string()
            && !reserved.contains(&n)
            && read(entry).is_some()
        {
            reserved.insert(n);
        }
    }
    let mut duplicates = named(entries, base).filter_map(&read).skip(1);
    for n in (2..=number).filter(|n| !reserved.contains(n)) {
        let brush = duplicates.next()?;
        if n == number {
            return Some(brush);
        }
    }
    None
}
