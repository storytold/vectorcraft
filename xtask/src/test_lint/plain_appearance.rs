//! The `plain-appearance` rule: an `Appearance` assigned to the `appearance` of a node.
//!
//! `Node::appearance` is a `Shared<Appearance>`, so `n.appearance = Appearance::basic(…);` does not compile, and the
//! whole test binary fails with it. `n.appearance = Appearance::basic(…).into();` and
//! `*n.appearance = Appearance::basic(…);` compile.
//!
//! The rule reports an assignment to the `appearance` of a local or of a call, such as
//! `d.node_mut(id).unwrap().appearance`, whose value is one of [`MAKERS`] or an `Appearance { … }` with nothing after
//! it. The `appearance` of a style is no `Shared`. The rule leaves out a function that names a graphic style or a
//! struct of the file with such a field, also as the `self` or `Self` of its `impl`, and a place that goes
//! through a field, such as `self.look.appearance`. A struct that another file declares is not known.

use super::counted_rows::type_around;
use super::flow::{callables, receiver};
use super::types::{declared, fields};
use super::{File, Hit, Rule, contains, is_assignment, matching, norm, skip_ws, words};

/// The functions of `Appearance` that make one.
const MAKERS: [&str; 4] = ["basic", "default", "default_art", "default_art_for_mode"];

/// Names whose `appearance` is an `Appearance`.
const STYLES: [&str; 2] = ["GraphicStyle", "graphic_style"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !file.path.starts_with("crates/") || !contains(m, b".appearance") || !contains(m, b"Appearance") {
        return vec![];
    }
    let assigned = words(m, b"appearance", 0, m.len()).into_iter().filter_map(|at| Some((at, plain_value(m, at)?)));
    let mut assigned = assigned.filter(|&(at, _)| is_node_place(m, at)).peekable();
    if assigned.peek().is_none() {
        return vec![];
    }
    let all = callables(m);
    let plain = plain_structs(m);
    // A nested function belongs to the one around it.
    let around = |at: usize| all.iter().filter(|c| c.scope.is_none() && c.span.0 < at && at < c.span.1).map(|c| c.span).min_by_key(|span| span.0);
    let is_plain = |name: &str| STYLES.contains(&name) || plain.iter().any(|own| own == name);
    let names_style = |at: usize| {
        let Some((from, to)) = around(at) else { return false };
        let code = &m[from..to];
        // `self` and `Self` stand for the type of the `impl` around the function.
        let (start, end) = receiver(m, at);
        let names_own = m[start..end].trim_ascii() == b"self" || !words(m, b"Self", from, to).is_empty();
        if names_own && type_around(m, at).is_some_and(|kind| is_plain(&kind)) {
            return true;
        }
        STYLES.iter().any(|name| contains(code, name.as_bytes())) || plain.iter().any(|name| !words(m, name.as_bytes(), from, to).is_empty())
    };
    let found = assigned.filter(|&(at, _)| !names_style(at));
    let hit = |(at, end): (usize, usize)| {
        let last = file.lines.of(end);
        Hit { last, ..file.hit(at, Rule::PlainAppearance, file.test_at(at), "a node holds a `Shared<Appearance>`".to_owned()) }
    };
    found.map(hit).collect()
}

/// Where the plain `Appearance` that the field named at `at` gets ends. `None` for another value.
fn plain_value(m: &[u8], at: usize) -> Option<usize> {
    let equals = skip_ws(m, at + "appearance".len());
    if !is_assignment(m, equals) {
        return None;
    }
    let from = skip_ws(m, equals + 1);
    let open = from + m[from..].iter().position(|&c| matches!(c, b'(' | b'{' | b';' | b',' | b')' | b'}'))?;
    let path = norm(&m[from..open]);
    let mut parts = path.rsplit("::");
    let last = parts.next()?;
    let is_made = match m[open] {
        b'{' => last == "Appearance",
        b'(' => MAKERS.contains(&last) && parts.next() == Some("Appearance"),
        _ => false,
    };
    let is_path = path.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b':'));
    let end = matching(m, open).filter(|_| is_made && is_path)?;
    // `.into()` after it, or a method that gives something else.
    (m.get(skip_ws(m, end + 1)) != Some(&b'.')).then_some(end)
}

/// Whether the `appearance` at `at` is a field of a local or of what a call gives, without a `*` before it.
fn is_node_place(m: &[u8], at: usize) -> bool {
    let (from, to) = receiver(m, at);
    if from == to || m[..from].trim_ascii_end().ends_with(b"*") {
        return false;
    }
    let owner = m[from..to].trim_ascii_end();
    owner.ends_with(b")") || owner.ends_with(b"?") || !owner.contains(&b'.') && !owner.ends_with(b"]")
}

/// The structs of the file whose `appearance` is an `Appearance`.
fn plain_structs(m: &[u8]) -> Vec<String> {
    let is_plain = |open: usize| {
        let own = fields(m, open).unwrap_or_default();
        own.iter().any(|field| field.name == "appearance" && norm(&m[field.ty.at..field.ty.end]).rsplit("::").next() == Some("Appearance"))
    };
    declared(m).into_iter().filter(|&(_, open)| is_plain(open)).map(|(name, _)| name).collect()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits_in(src: &str) -> Vec<Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "plain-appearance").collect()
    }

    fn inside(body: &str) -> String {
        format!("fn paint(n: &mut Node) {{\n    {body}\n}}\n")
    }

    #[test]
    fn a_plain_appearance_of_a_node_is_reported() {
        for body in [
            "n.appearance = Appearance::basic(Paint::None, Paint::None, 0.0);",
            "n.appearance = vectorcraft_doc::Appearance::default();",
            "n.appearance =\n        Appearance::default_art();",
            "n.appearance = Appearance { items: vec![], ..Default::default() };",
            "d.node_mut(id).unwrap().appearance = Appearance::default_art();",
            "d.node_mut(id)?.appearance = Appearance::default_art();",
            "Arc::make_mut(&mut children[1]).appearance = Appearance::default_art();",
            "edit(s, id, |n| n.appearance = Appearance::basic(fill, Paint::None, 0.0));",
            "match kind { 0 => n.appearance = Appearance::default(), _ => {} }",
        ] {
            assert_eq!(hits_in(&inside(body)).len(), 1, "{body}");
        }
    }

    #[test]
    fn an_assignment_that_compiles_is_not_reported() {
        for body in [
            "n.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();",
            "n.appearance = Appearance { items: vec![], ..Default::default() }\n        .into();",
            "*n.appearance = Appearance::default();",
            "*d.node_mut(id).unwrap().appearance = Appearance::default();",
            "n.appearance = Default::default();",
            "n.appearance = key.appearance.clone();",
            "n.appearance = look;",
            "n.appearance = style();",
            "n.appearance = Shared::new(Appearance::default());",
            "assert!(n.appearance == Appearance::default());",
            "let appearance = Appearance::default();",
            "self.look.appearance = Appearance::default();",
            "let mut style = GraphicStyle::new();\n    style.appearance = Appearance::default();",
            "let style = &mut doc.graphic_styles[0];\n    style.appearance = Appearance::default();",
            "// n.appearance = Appearance::default();",
        ] {
            assert_eq!(hits_in(&inside(body)), [], "{body}");
        }
        let own = "struct Look {\n    pub appearance: vectorcraft_doc::Appearance,\n}\nfn paint(look: &mut Look) {\n    look.appearance = Appearance::default();\n}\n";
        assert_eq!(hits_in(own), []);
        let shared = own.replace("vectorcraft_doc::Appearance", "Shared<Appearance>");
        assert_eq!(hits_in(&shared).iter().map(|h| h.line).collect::<Vec<_>>(), [5]);
    }

    #[test]
    fn a_method_of_a_struct_with_a_plain_appearance_is_not_reported() {
        for (head, body) in [
            ("impl Look", "fn reset(&mut self) {\n        self.appearance = Appearance::default();\n    }"),
            ("impl Reset for Look", "fn reset(&mut self) {\n        if true { self.appearance = Appearance::default(); }\n    }"),
            (
                "impl Look",
                "fn new() -> Self {\n        let mut made = Self::empty();\n        made.appearance = Appearance::default();\n        made\n    }",
            ),
        ] {
            let own = format!("struct Look {{\n    appearance: Appearance,\n}}\n{head} {{\n    {body}\n}}\n");
            assert_eq!(hits_in(&own), [], "{head}: {body}");
            // A field of a node, and the method of another type beside the struct.
            assert_eq!(hits_in(&own.replace(": Appearance,", ": Shared<Appearance>,")).len(), 1, "{head}: {body}");
            assert_eq!(hits_in(&own.replace("Look {\n    fn", "Leaf {\n    fn")).len(), 1, "{head}: {body}");
        }
        // A node that the method gets.
        let node = "struct Look {\n    appearance: Appearance,\n}\nimpl Look {\n    fn paint(&self, n: &mut Node) {\n        n.appearance = Appearance::default();\n    }\n}\n";
        assert_eq!(hits_in(node).iter().map(|h| h.line).collect::<Vec<_>>(), [6]);
        assert_eq!(hits_in("impl GraphicStyle {\n    fn reset(&mut self) {\n        self.appearance = Appearance::default();\n    }\n}\n"), []);
    }

    #[test]
    fn the_hit_covers_the_value_and_takes_a_reason() {
        let src = inside("n.appearance = Appearance {\n        items: vec![],\n    };");
        let found = hits_in(&src);
        assert_eq!(found.iter().map(|h| (h.first, h.last)).collect::<Vec<_>>(), [(2, 4)]);
        assert!(touches(&found[0], Some(&[3].into())) && !touches(&found[0], Some(&[5].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("plain-appearance") && failed.contains(".into()"), "{failed}");
        let allowed = src.replace("    n.", "    // test-lint: allow plain-appearance a type of another crate\n    n.");
        assert_ne!(allowed, src);
        assert_eq!(hits_in(&allowed), []);
    }
}
