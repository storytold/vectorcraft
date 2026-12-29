//! The records of the fonts kept in the browser (`font_store`). A font has a description, the JSON
//! text `{"name", "size", "order"}`, and its bytes, in two object stores under the same key: the
//! SHA-256 of the bytes in hexadecimal. The list then needs no font's bytes. A font kept later has a
//! higher `order`.

use std::collections::HashSet;

use serde_json::{Value, json};
use vectorcraft_ui_egui::kept_fonts::KeptFont;

/// A stored description: its key, and its text or `None` for a value that is no text.
pub type Description = (String, Option<String>);

/// The font and the order that a description is of; `None` when it is damaged.
fn read((digest, text): &Description) -> Option<(u64, KeptFont)> {
    let record: Value = serde_json::from_str(text.as_deref()?).ok()?;
    let name = record["name"].as_str()?.to_owned();
    let size = usize::try_from(record["size"].as_u64()?).ok()?;
    Some((record["order"].as_u64()?, KeptFont { digest: digest.clone(), name, size }))
}

/// The font that the `stored` descriptions have under the key `digest` now.
pub fn described(digest: &str, stored: &[Description]) -> Option<KeptFont> {
    stored.iter().find(|(key, _)| key == digest).and_then(read).map(|(_, font)| font)
}

/// Describes `font` with its current size. A stored record keeps its order and keeps its name if
/// that name is valid with the current size. A new record goes after all the others.
pub fn describe(font: &KeptFont, stored: &[Description]) -> String {
    let mut records: Vec<_> = stored.iter().filter_map(read).collect();
    let known = records.iter().position(|(_, kept)| kept.digest == font.digest);
    let (order, name) = match known {
        Some(at) => {
            let (order, kept) = &mut records[at];
            kept.size = font.size;
            (*order, if kept.has_valid_description() { &kept.name } else { &font.name })
        }
        None => (records.iter().map(|(order, _)| order.saturating_add(1)).max().unwrap_or(0), &font.name),
    };
    json!({"name": name, "size": font.size, "order": order}).to_string()
}

/// Sorts out the `stored` descriptions and the keys that have `bytes` → the kept fonts in their
/// order, and the keys of the records that are damaged or have only one of the two halves.
pub fn sort_out(stored: &[Description], bytes: &[String]) -> (Vec<KeptFont>, Vec<String>) {
    let with_bytes: HashSet<&str> = bytes.iter().map(String::as_str).collect();
    let mut records: Vec<_> = stored.iter().filter(|(digest, _)| with_bytes.contains(digest.as_str())).filter_map(read).collect();
    records.sort_by_key(|(order, _)| *order);
    let kept: HashSet<&str> = records.iter().map(|(_, font)| font.digest.as_str()).collect();
    let mut damaged: Vec<String> =
        stored.iter().map(|(digest, _)| digest).chain(bytes).filter(|digest| !kept.contains(digest.as_str())).cloned().collect();
    damaged.sort();
    damaged.dedup();
    (records.into_iter().map(|(_, font)| font).collect(), damaged)
}

/// What the status line says for the browser's error `name` (a `DOMException`'s).
pub fn reason(name: &str) -> &'static str {
    match name {
        "QuotaExceededError" => "the browser's storage is full",
        _ => "the browser's storage is not available",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn font(digest: &str, name: &str, size: usize) -> KeptFont {
        KeptFont { digest: digest.into(), name: name.into(), size }
    }

    /// Describes `font` among the `stored` descriptions and stores that, as a write does.
    fn keep(stored: &mut Vec<Description>, font: &KeptFont) {
        let text = describe(font, stored);
        stored.retain(|(digest, _)| *digest != font.digest);
        stored.push((font.digest.clone(), Some(text)));
        // The browser gives the records in the order of their keys.
        stored.sort();
    }

    #[test]
    fn whole_records_are_listed_and_the_others_are_removed() {
        let whole = font("01", "b \"Bold\".otf", 5);
        let mut stored = Vec::new();
        keep(&mut stored, &whole);
        // No bytes, no text, text that is no description, and a size that is no byte count.
        keep(&mut stored, &font("03", "half.ttf", 9));
        stored.push(("04".to_owned(), None));
        stored.push(("05".to_owned(), Some("{\"name\":".to_owned())));
        stored.push(("06".to_owned(), Some(r#"{"name": "c.ttf", "size": -1, "order": 3}"#.to_owned())));
        // `07` has bytes without a description.
        let bytes = ["01", "04", "05", "06", "07"].map(str::to_owned);
        let (fonts, damaged) = sort_out(&stored, &bytes);
        assert_eq!(fonts, [whole]);
        assert_eq!(damaged, ["03", "04", "05", "06", "07"]);
    }

    #[test]
    fn fonts_stay_in_the_order_they_were_first_kept() {
        let mut stored = Vec::new();
        for (digest, name) in [("09", "z.ttf"), ("01", "m.ttf"), ("05", "a.ttf"), ("09", "again.ttf")] {
            keep(&mut stored, &font(digest, name, 4));
        }
        let bytes = ["01", "05", "09"].map(str::to_owned);
        let (fonts, damaged) = sort_out(&stored, &bytes);
        assert_eq!(fonts, [font("09", "z.ttf", 4), font("01", "m.ttf", 4), font("05", "a.ttf", 4)]);
        assert_eq!(damaged, Vec::<String>::new());

        // One kept again after it was removed comes last.
        stored.retain(|(digest, _)| digest != "09");
        keep(&mut stored, &font("09", "again.ttf", 4));
        let (fonts, _) = sort_out(&stored, &bytes);
        assert_eq!(fonts.last(), Some(&font("09", "again.ttf", 4)));
    }

    /// A record with a wrong size is repaired when the file is kept again: the size is the new one.
    #[test]
    fn a_font_kept_again_has_the_size_of_its_bytes() {
        let mut stored = Vec::new();
        keep(&mut stored, &font("01", "a.ttf", 0));
        keep(&mut stored, &font("01", "again.ttf", 4));
        assert_eq!(described("01", &stored), Some(font("01", "a.ttf", 4)));
        assert_eq!(described("02", &stored), None);

        keep(&mut stored, &font("02", "face.txt", 3));
        let after = font("03", "after.ttf", 4);
        keep(&mut stored, &after);
        let repaired = font("02", "face.ttf", 4);
        keep(&mut stored, &repaired);
        let bytes = ["01", "02", "03"].map(str::to_owned);
        let (fonts, _) = sort_out(&stored, &bytes);
        assert_eq!(fonts, [font("01", "a.ttf", 4), repaired, after]);
    }

    #[test]
    fn a_full_store_has_a_reason_of_its_own() {
        assert_ne!(reason("QuotaExceededError"), reason("SecurityError"));
        assert_eq!(reason("InvalidStateError"), reason("SecurityError"));
    }
}
