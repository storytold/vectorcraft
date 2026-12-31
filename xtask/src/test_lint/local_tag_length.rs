//! The `local-tag-length` rule: the length of a local XML name taken for the length of the written one.
//!
//! In `<svg:feFlood>`, `tag_name().name()` of `roxmltree` gives `feFlood`, without the prefix. An offset that adds
//! its length to the start of the element ends inside the name, and an attribute written there breaks the element.
//!
//! The rule reads the code that ships. It reports `len()` of `….tag_name().name()`, also when a local holds the
//! name or the `tag_name()`.

use super::flow::{Callable, Source, Span, callables, receiver, source};
use super::loops::shipped;
use super::{File, Hit, Rule, calls_at, contains, norm};

const LOCAL_NAME: &str = ".tag_name().name()";

/// How many locals a name is followed through.
const STEPS: usize = 4;

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !contains(file.src, b"tag_name") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let all = callables(&m);
    let calls = calls_at(&m, 0, m.len()).into_iter().filter(|(_, name, method)| *method && name == "len");
    let found = calls.filter(|(at, ..)| written(&m, &all, receiver(&m, *at)).ends_with(LOCAL_NAME));
    found.map(|(at, ..)| file.hit(at, Rule::LocalTagLength, "", "`tag_name().name()` has no namespace prefix".to_owned())).collect()
}

/// The expression without whitespace, with the value of the local that it starts with in the place of the local.
fn written(m: &[u8], all: &[Callable], (from, to): Span) -> String {
    let mut text = norm(&m[from..to]);
    let mut at = from;
    for _ in 0..STEPS {
        let name: String = text.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        if name.is_empty() {
            break;
        }
        let Some(Source::Let((start, end))) = source(m, all, &name, at) else { break };
        text = format!("{}{}", norm(&m[start..end]), &text[name.len()..]);
        at = start;
    }
    text
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file};
    use super::Hit;

    const READER: &str = "crates/x/src/filter.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "local-tag-length").collect()
    }

    fn reader(body: &str) -> String {
        format!("fn end(n: roxmltree::Node) -> usize {{\n    {body}\n}}\n")
    }

    #[test]
    fn the_length_of_a_local_name_is_reported() {
        for body in [
            "n.range().start + 1 + n.tag_name().name().len()",
            "n.range().start + 1 + n\n        .tag_name()\n        .name()\n        .len()",
            "let name = n.tag_name().name();\n    n.range().start + 1 + name.len()",
            "let tag = n.tag_name();\n    n.range().start + 1 + tag.name().len()",
            "let tag = n.tag_name();\n    let name = tag.name();\n    1 + name.len()",
            "xml.root_element().tag_name().name().len()",
        ] {
            assert_eq!(hits_in(READER, &reader(body)).len(), 1, "{body}");
        }
    }

    #[test]
    fn other_lengths_are_not_reported() {
        for body in [
            "n.tag_name().name() == \"svg\"",
            "let name = written_name(n.tag_name().name());\n    name.len()",
            "let name = n.tag_name().name();\n    let name = &xml[1..];\n    name.len()",
            "let name = n.tag_name().name();\n    n.attributes().len()",
            "n.tag_name().namespace().map_or(0, str::len)",
            "// n.tag_name().name().len()\n    0",
        ] {
            assert_eq!(hits_in(READER, &reader(body)), [], "{body}");
        }
        let src = reader("n.tag_name().name().len()");
        assert_eq!(hits_in("crates/x/src/tests.rs", &src), []);
        assert_eq!(hits_in(READER, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
    }

    #[test]
    fn the_hit_says_what_to_measure_and_takes_a_reason() {
        let src = reader("n.tag_name().name().len()");
        let failed = finish(&hits_in(READER, &src), 0, 1, "main").unwrap_err();
        assert!(failed.contains("local-tag-length") && failed.contains("has no namespace prefix"), "{failed}");
        let allowed = src.replace("    n.", "    // test-lint: allow local-tag-length the width of a column\n    n.");
        assert_ne!(allowed, src);
        assert_eq!(hits_in(READER, &allowed), []);
    }
}
