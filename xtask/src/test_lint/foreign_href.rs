//! The `foreign-href` rule: the link of an XML element read without its namespace.
//!
//! In `roxmltree`, `n.attribute("href")` gives the first attribute with that local name, in any
//! namespace. On `<a xlink:href="old" href="new">` that is `old`, though a plain `href` wins over an
//! `xlink:href` in either order (<https://www.w3.org/TR/SVG2/linking.html#XLinkRefAttrs>), and on
//! `<a my:href="x">` it is `x`, which is no link.
//!
//! In code that ships, the rule reports the methods `attribute` and `attribute_node` with the literal
//! `"href"`. It does not report a name with a namespace, `attribute((XLINK_NS, "href"))`, and it does not
//! follow a name from a constant or a local.

use super::flow::arguments;
use super::loops::shipped;
use super::{File, Hit, Rule, calls_at, contains, ungroup, whole_literal};

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !contains(file.src, b"\"href\"") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let mut hits = vec![];
    for (at, name, method) in calls_at(&m, 0, m.len()) {
        if !method || !matches!(name.as_str(), "attribute" | "attribute_node") {
            continue;
        }
        let Some(&attribute) = arguments(&m, at).first() else { continue };
        if whole_literal(ungroup(&file.src_norm(attribute))) != Some("\"href\"") {
            continue;
        }
        let mut hit = file.hit(at, Rule::ForeignHref, "", format!("`{name}(\"href\")` gives the first `href` in any namespace"));
        hit.last = file.lines.of(attribute.1);
        hits.push(hit);
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file};
    use super::Hit;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "foreign-href").collect()
    }

    const NONE: [(usize, usize); 0] = [];

    /// The first and last lines of the hits in a function with the body `body`, which starts on line 2.
    fn lines(body: &str) -> Vec<(usize, usize)> {
        let src = format!("fn link<'a>(n: roxmltree::Node<'a, '_>) -> Option<&'a str> {{\n{body}\n}}\n");
        hits_in("crates/x/src/link.rs", &src).iter().map(|h| (h.line, h.last)).collect()
    }

    #[test]
    fn a_link_read_in_any_namespace_is_reported() {
        assert_eq!(lines("n.attribute(\"href\").or_else(|| n.attribute((XLINK_NS, \"href\")))"), [(2, 2)]);
        assert_eq!(lines("n.attribute((XLINK_NS, \"href\"))\n.or_else(|| n.attribute(\"href\"))"), [(3, 3)]);
        assert_eq!(lines("n.attribute_node(\"href\").map(|a| a.value())"), [(2, 2)]);
        assert_eq!(lines("n.attribute(\n\"href\",\n)"), [(2, 3)]);
        assert_eq!(lines("n.attribute(r\"href\")"), [(2, 2)]);
        assert_eq!(lines("n.attribute((\"href\"))"), [(2, 2)]);
        assert_eq!(lines("n.r#attribute(\"href\")"), [(2, 2)]);
        assert_eq!(lines("n\n.r#attribute(\"href\")"), [(3, 3)]);
    }

    #[test]
    fn a_link_with_its_namespace_and_other_attributes_are_not_reported() {
        for body in [
            "n.attribute((XLINK_NS, \"href\"))",
            "n.attributes().find(|a| a.name() == \"href\" && a.namespace().is_none()).map(|a| a.value())",
            "n.attribute(\"id\")",
            "n.attribute(\"data-href\")",
            "attribute(n, \"href\")",
            "r#attribute(n, \"href\")",
            "// n.attribute(\"href\")\nlink_of(n)",
        ] {
            assert_eq!(lines(body), NONE, "{body}");
        }
    }

    #[test]
    fn only_code_that_ships_is_read_and_a_reason_allows_it() {
        let src = "fn link(n: Node) -> Option<&str> {\nn.attribute(\"href\")\n}\n";
        let found = hits_in("crates/x/src/lib.rs", src);
        assert_eq!(found.len(), 1);
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("foreign-href"), "{failed}");
        for path in ["crates/x/src/tests.rs", "crates/x/tests/link.rs", "crates/x/examples/link.rs"] {
            assert_eq!(hits_in(path, src), [], "{path}");
        }
        assert_eq!(hits_in("crates/x/src/lib.rs", &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
        let allowed = src.replace("n.attribute", "// test-lint: allow foreign-href the library reads it this way\nn.attribute");
        assert_ne!(allowed, src);
        assert_eq!(hits_in("crates/x/src/lib.rs", &allowed), []);
    }
}
