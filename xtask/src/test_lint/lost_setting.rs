//! The `lost-setting` rule: a reader of the document that drops a value it cannot read and does not
//! count it.
//!
//! A field that a file holds in a form this version cannot use reads as absent, so the rest of the
//! document opens. Unless the reader calls `lost::count`, no warning tells the user, and the next save
//! writes the file without the value.
//!
//! In the code of `crates/doc` that ships, the rule reports a `.ok()` in a function whose parameters
//! name a `Deserializer`, unless that function calls `lost::count`. It does not follow a function that
//! the reader calls, and it does not find an error that a `match` or an `unwrap_or_default` drops.

use super::flow::callables;
use super::loops::shipped;
use super::{File, Hit, Rule, calls_at, contains, words};

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !file.path.starts_with("crates/doc/src/") || !contains(&file.m, b"Deserializer") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let mut readers = callables(m);
    readers.retain(|c| !words(m, b"Deserializer", c.span.0, c.body.0).is_empty());
    let mut hits = vec![];
    for (at, ..) in calls_at(m, 0, m.len()).into_iter().filter(|(_, name, method)| *method && name == "ok") {
        // A reader can hold another one.
        let mut around = readers.iter().filter(|c| c.body.0 < at && at < c.body.1).peekable();
        if around.peek().is_some() && !around.any(|c| counts(m, c.body)) {
            hits.push(file.hit(at, Rule::LostSetting, "", "a value of the file that cannot be read is dropped and not counted".to_owned()));
        }
    }
    hits
}

/// Whether the code calls `lost::count`.
fn counts(m: &[u8], (from, to): (usize, usize)) -> bool {
    calls_at(m, from, to).iter().any(|(at, name, _)| name == "count" && m[..*at].ends_with(b"lost::"))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "lost-setting").collect()
    }

    const READER: &str = "fn lenient<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Spec>, D::Error> {\n    let value = Value::deserialize(d)?;\n    Ok(serde_json::from_value(value).ok())\n}\n";

    #[test]
    fn a_reader_that_drops_a_value_without_counting_it_is_reported() {
        for src in [
            READER.to_owned(),
            READER
                .replace("<'de, D: Deserializer<'de>>(d: D)", "<'de, D>(d: D)")
                .replace(" {\n    let", "\nwhere\n    D: serde::Deserializer<'de>,\n{\n    let"),
            // Counting around the whole read is not counting this value.
            READER.replace("Ok(serde_json", "let (_, lost) = lost::counting(|| 1);\n    Ok(serde_json"),
            format!("impl<'de> Deserialize<'de> for Spec {{\n{READER}}}\n"),
        ] {
            assert_eq!(hits_in("crates/doc/src/spec.rs", &src).len(), 1, "{src}");
        }
    }

    #[test]
    fn a_reader_that_counts_and_other_code_are_not_reported() {
        let counted = READER.replace("    Ok(", "    crate::lost::count(|lost| lost.blends += 1);\n    Ok(");
        assert_ne!(counted, READER);
        for src in [
            counted,
            READER.replace("Ok(serde_json::from_value(value).ok())", "serde_json::from_value(value).map(Some).map_err(D::Error::custom)"),
            "fn number(text: &str) -> Option<f64> {\n    text.parse().ok()\n}\nfn read<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {\n    f64::deserialize(d)\n}\n".to_owned(),
        ] {
            assert_eq!(hits_in("crates/doc/src/spec.rs", &src), [], "{src}");
        }
    }

    #[test]
    fn only_the_documents_code_that_ships_is_read() {
        for path in ["crates/engine/src/spec.rs", "crates/doc/src/tests.rs"] {
            assert_eq!(hits_in(path, READER), [], "{path}");
        }
        assert_eq!(hits_in("crates/doc/src/spec.rs", &format!("#[cfg(test)]\nmod tests {{\n{READER}}}\n")), []);
    }

    #[test]
    fn the_hit_is_the_dropped_error_and_takes_a_reason() {
        let found = hits_in("crates/doc/src/spec.rs", READER);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [3]);
        assert!(touches(&found[0], Some(&[3].into())) && !touches(&found[0], Some(&[2].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("lost-setting") && failed.contains("lost::count"), "{failed}");
        let allowed = READER.replace("    Ok(", "    // test-lint: allow lost-setting the value has no effect on the art\n    Ok(");
        assert_ne!(allowed, READER);
        assert_eq!(hits_in("crates/doc/src/spec.rs", &allowed), []);
    }
}
