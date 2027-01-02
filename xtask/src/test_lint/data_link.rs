//! The `data-link` rule: a link in SVG that is taken for a `data:` URL by its first characters.
//!
//! The scheme of a URL may be in any letter case, with spaces before it and tabs and line breaks in it
//! (<https://url.spec.whatwg.org/#url-parsing>). Code that compares the first characters takes such a
//! link for a file.
//!
//! In the code of `crates/svg` and `crates/effects` that ships, the rule reports `starts_with`,
//! `strip_prefix` and `eq_ignore_ascii_case` with a literal that starts with `data:`. It does not find a
//! literal behind a constant, or a comparison of bytes in a pattern.

use super::flow::arguments;
use super::loops::shipped;
use super::{File, Hit, Rule, calls_at};

/// The methods that compare the start of a text.
const COMPARES: [&str; 3] = ["starts_with", "strip_prefix", "eq_ignore_ascii_case"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !["crates/svg/src/", "crates/effects/src/"].iter().any(|dir| file.path.starts_with(dir)) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let compares = calls_at(m, 0, m.len()).into_iter().filter(|(_, name, method)| *method && COMPARES.contains(&name.as_str()));
    let of_data = compares.filter(|(at, ..)| arguments(m, *at).first().is_some_and(|what| is_data_scheme(&file.src_norm(*what))));
    of_data.map(|(at, ..)| file.hit(at, Rule::DataLink, "", "a `data:` URL written another way is taken for a file".to_owned())).collect()
}

/// Whether the expression is a literal that starts with `data:`.
fn is_data_scheme(what: &str) -> bool {
    let literal = what.trim_start_matches(['&', 'b', 'r', '#']);
    literal.get(..6).is_some_and(|start| start.eq_ignore_ascii_case("\"data:"))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "data-link").collect()
    }

    const READER: &str = "fn is_embedded(href: &str) -> bool {\n    href.starts_with(\"data:\")\n}\n";

    #[test]
    fn a_comparison_with_the_scheme_is_reported() {
        for compare in [
            "href.starts_with(\"data:\")",
            "href.trim().starts_with(\n        \"data:image/\",\n    )",
            "href.strip_prefix(\"DATA:\").is_some()",
            "href.as_bytes().starts_with(b\"data:\")",
            "href.starts_with(r#\"data:\"#)",
            "href.get(..5).is_some_and(|s| s.eq_ignore_ascii_case(\"data:\"))",
        ] {
            let src = READER.replace("href.starts_with(\"data:\")", compare);
            assert_eq!(hits_in("crates/svg/src/import/links.rs", &src).len(), 1, "{src}");
        }
    }

    #[test]
    fn other_comparisons_are_not_reported() {
        for compare in [
            "vectorcraft_effects::dataurl::is_data_url(href)",
            "href.starts_with(\"data-\")",
            "href.starts_with(\"file:\")",
            "href.contains(\"data:\")",
            "href.starts_with(scheme)",
        ] {
            let src = READER.replace("href.starts_with(\"data:\")", compare);
            assert_eq!(hits_in("crates/svg/src/import/links.rs", &src), [], "{src}");
        }
    }

    #[test]
    fn only_svg_code_that_ships_is_read() {
        assert_eq!(hits_in("crates/effects/src/svg_filter.rs", READER).len(), 1);
        for path in ["crates/engine/src/cmd/clipboard.rs", "crates/svg/src/import/tests.rs", "crates/svg/tests/it/links.rs"] {
            assert_eq!(hits_in(path, READER), [], "{path}");
        }
        assert_eq!(hits_in("crates/svg/src/import/links.rs", &format!("#[cfg(test)]\nmod tests {{\n{READER}}}\n")), []);
    }

    #[test]
    fn the_hit_is_the_comparison_and_takes_a_reason() {
        let found = hits_in("crates/svg/src/import/links.rs", READER);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [2]);
        assert!(touches(&found[0], Some(&[2].into())) && !touches(&found[0], Some(&[1].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("data-link") && failed.contains("is_data_url"), "{failed}");
        let allowed = READER.replace("    href", "    // test-lint: allow data-link the writer made this URL\n    href");
        assert_ne!(allowed, READER);
        assert_eq!(hits_in("crates/svg/src/import/links.rs", &allowed), []);
    }
}
