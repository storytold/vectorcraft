//! The `name-clash` rule: a module that has one name twice, from two declarations, two imports or one of each.
//!
//! `struct Beside;` below `use super::pathops::Beside;` does not compile (E0255), and neither do two imports
//! (E0252) or two declarations (E0428) of one name. A merge can write such a pair without a conflict, and
//! `rustfmt` accepts it.
//!
//! The rule reads the items of a file, of each `mod name { … }` in it, and of each `impl` and `trait` there. The
//! items of an `extern "C" { … }` block are names of the module around it. The rule does not read the bodies of
//! functions or the arguments of macros, and a `*` import brings no name. Types and modules have names of their
//! own beside functions and constants, so `struct Size {}` and `fn Size` do not clash. `struct Size;` and
//! `struct Size(u8);` have the name in both.
//!
//! Two imports of the same path always clash. Otherwise the text of an import does not say what it brings, so the
//! rule goes by how the name is written and used:
//!
//! - `Beside` is a type, unless the file names it in a `#[derive(…)]`: a derive macro can share its name with a type.
//! - `MAX_SIZE` is a constant.
//! - `read` is a function where the file calls `read(` or `read::<u8>(`, and a module where it has `read::` in
//!   front of another name. The rule leaves the name out where it cannot tell: with neither or both of these, with
//!   `read::` and a `read` that stands alone, with a macro `read!` or `#[read]`, in a `pub use` that the file does
//!   not use as a module, and beside a `mod read`.
//!
//! Two items under different `cfg` attributes are left out, unless one has all those of the other.

use super::moved_code::{Declared, attribute_end, declared};
use super::{File, Hit, Rule, matching, name_at, norm_words, skip_ws, use_leaves, words};
use std::collections::{BTreeSet, HashMap};

/// What a name stands for, as bits: a module can have a name once for each of them.
const TYPE: u8 = 1;
const VALUE: u8 = 2;

enum Source {
    Item {
        spaces: u8,
        module: bool,
    },
    Import {
        /// The path without its `as`.
        path: String,
        public: bool,
    },
}

struct Name {
    text: String,
    /// The places of the name: the start of its declaration, or each one in its `use`.
    places: Vec<usize>,
    source: Source,
    cfgs: Cfgs,
}

/// The `cfg` attributes of an item.
#[derive(Clone, Default)]
struct Cfgs {
    texts: BTreeSet<String>,
    /// Where each one starts and ends.
    places: Vec<usize>,
}

impl Cfgs {
    /// Adds the attribute `text` at `start..=end` when it is a `cfg` or a `cfg_attr` that adds one.
    fn add(&mut self, text: &str, start: usize, end: usize) {
        if text.starts_with("#[cfg(") || text.starts_with("#[cfg_attr(") && text.contains(",cfg(") {
            self.texts.insert(text.to_owned());
            self.places.extend([start, end]);
        }
    }
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let mut hits = vec![];
    let mut pending = vec![(0, file.m.len())];
    while let Some(span) = pending.pop() {
        let names = names(file, span, Cfgs::default(), &mut pending);
        let mut earlier: HashMap<&str, Vec<&Name>> = HashMap::new();
        for name in &names {
            let same = earlier.entry(name.text.as_str()).or_default();
            if let Some(first) = same.iter().find(|first| clash(&file.m, first, name)) {
                hits.push(hit(file, first, name));
            }
            same.push(name);
        }
    }
    hits
}

/// The names that the items in `from..to` give to their module, in their order. `outer` are the `cfg` attributes
/// of the `extern` block that `from..to` is the body of. Adds the bodies of its modules, `impl`s and traits to
/// `pending`.
fn names(file: &File, (from, to): (usize, usize), mut outer: Cfgs, pending: &mut Vec<(usize, usize)>) -> Vec<Name> {
    let m = file.m.as_slice();
    let mut found = vec![];
    let mut at = skip_ws(m, from);
    while at < to {
        let mut cfgs = outer.clone();
        while let Some(end) = attribute_end(m, at) {
            let text = file.src_norm((at, end + 1));
            // `#![cfg(…)]` is one of every item in `from..to`.
            if let Some(inner) = text.strip_prefix("#!") {
                outer.add(&format!("#{inner}"), at, end);
                cfgs.add(&format!("#{inner}"), at, end);
            } else {
                cfgs.add(&text, at, end);
            }
            at = skip_ws(m, end + 1);
        }
        let Some(item) = declared(m, at).filter(|item| item.end < to) else {
            let end = matching(m, at).map_or_else(|| name_at(m, at).1.max(at + 1), |close| close + 1);
            at = skip_ws(m, end);
            continue;
        };
        if let Some((open, close)) = item.body.filter(|_| matches!(item.kind, "mod" | "impl" | "trait")) {
            pending.push((open + 1, close));
        }
        let next = skip_ws(m, item.end + 1);
        if item.kind == "use" {
            found.extend(imported(m, (at, item.end), &cfgs));
        } else if let ("extern", Some((open, close))) = (item.kind, item.body) {
            found.extend(names(file, (open + 1, close), cfgs, pending));
        } else if let Some(spaces) = spaces_of(&item) {
            found.push(Name { text: item.name, places: vec![at], source: Source::Item { spaces, module: item.kind == "mod" }, cfgs });
        }
        at = next;
    }
    found
}

/// What the name of `item` stands for, `None` when it has no name in its module.
fn spaces_of(item: &Declared) -> Option<u8> {
    // `const _` has no name, and the `r` is the start of `r#type`.
    if matches!(item.name.as_str(), "" | "_" | "r") {
        return None;
    }
    match item.kind {
        // The name of a struct without named fields is also the value or the function that makes one.
        "struct" if item.body.is_none() => Some(TYPE | VALUE),
        "struct" | "enum" | "union" | "trait" | "type" | "mod" => Some(TYPE),
        "fn" | "const" | "static" => Some(VALUE),
        _ => None,
    }
}

/// The names that the `use` at `from..to` brings. An `extern crate` gives none.
fn imported(m: &[u8], (from, to): (usize, usize), cfgs: &Cfgs) -> Vec<Name> {
    let Some(&keyword) = words(m, b"use", from, to).first() else { return vec![] };
    let tree = keyword + "use".len();
    let mut names = vec![];
    for leaf in use_leaves(&norm_words(&m[tree..to])) {
        let (path, alias) = leaf.split_once(" as ").map_or((leaf.as_str(), None), |(path, alias)| (path, Some(alias)));
        let text = alias.unwrap_or_else(|| last_name(path));
        if matches!(text, "" | "*" | "_") {
            continue;
        }
        let source = Source::Import { path: path.to_owned(), public: keyword > from };
        names.push(Name { text: text.to_owned(), places: words(m, text.as_bytes(), tree, to), source, cfgs: cfgs.clone() });
    }
    names
}

/// `std::fmt` of `std::fmt` and of `std::fmt::self`.
fn without_self(path: &str) -> &str {
    path.strip_suffix("::self").unwrap_or(path)
}

/// The name that `path` brings: `fmt` of `std::fmt` and of `std::fmt::self`.
fn last_name(path: &str) -> &str {
    let path = without_self(path);
    path.rsplit("::").next().unwrap_or(path)
}

fn clash(m: &[u8], a: &Name, b: &Name) -> bool {
    if !a.cfgs.texts.is_subset(&b.cfgs.texts) && !b.cfgs.texts.is_subset(&a.cfgs.texts) {
        return false;
    }
    if let (Source::Import { path: of_a, .. }, Source::Import { path: of_b, .. }) = (&a.source, &b.source)
        && without_self(of_a) == without_self(of_b)
    {
        return true;
    }
    spaces(m, a, b) & spaces(m, b, a) != 0
}

/// What `name` stands for beside `other`, 0 when the text does not say.
fn spaces(m: &[u8], name: &Name, other: &Name) -> u8 {
    let (path, public) = match &name.source {
        Source::Item { spaces, .. } => return *spaces,
        Source::Import { path, public } => (path, *public),
    };
    if path.ends_with("::self") {
        return TYPE;
    }
    let last = last_name(path);
    if last.starts_with(char::is_uppercase) {
        return match (last.contains(char::is_lowercase), is_derived(m, &name.text)) {
            (true, true) => 0,
            (true, false) => TYPE,
            (false, _) => VALUE,
        };
    }
    // `mod reach;` and `use reach::reach;` stand together.
    if matches!(other.source, Source::Item { module: true, .. }) {
        return 0;
    }
    match used_as(m, name, other) {
        Some((true, false)) => TYPE,
        Some((false, true)) if !public => VALUE,
        _ => 0,
    }
}

/// Whether a `#[derive(…)]` names `name`.
fn is_derived(m: &[u8], name: &str) -> bool {
    words(m, b"derive", 0, m.len()).into_iter().any(|at| {
        let open = skip_ws(m, at + "derive".len());
        matching(m, open).is_some_and(|close| !words(m, name.as_bytes(), open, close).is_empty())
    })
}

/// Whether the file uses the import `name` as a module (`name::`) and as a function (`name(`). `None` for a
/// macro, and for a module whose name also stands alone, as in `map(name)`.
fn used_as(m: &[u8], name: &Name, other: &Name) -> Option<(bool, bool)> {
    let (mut module, mut called, mut alone) = (false, false, false);
    for at in words(m, name.text.as_bytes(), 0, m.len()) {
        // The `flow::` in `use super::flow::flow;` is not a use of what that brings.
        if name.places.contains(&at) {
            continue;
        }
        let before = m[..at].trim_ascii_end();
        let after = &m[skip_ws(m, at + name.text.len())..];
        let is_run = after.starts_with(b"!") && !after.starts_with(b"!=");
        if is_run || before.ends_with(b"#[") || before.ends_with(b"macro_rules!") {
            return None;
        }
        let first = !before.ends_with(b"::") && !before.ends_with(b".") && !before.ends_with(b"fn");
        // `name::<u8>(` is a call.
        let generic = after.strip_prefix(b"::").is_some_and(|rest| rest.trim_ascii_start().starts_with(b"<"));
        if generic || after.starts_with(b"(") {
            called |= first;
        } else if after.starts_with(b"::") {
            // A module inside this one also reaches the import as `super::name::`.
            module |= first || before.ends_with(b"super::") || before.ends_with(b"self::");
        } else {
            // `name:` is a field or a parameter.
            alone |= first && !after.starts_with(b":") && !other.places.contains(&at);
        }
    }
    if module && alone {
        return None;
    }
    Some((module, called))
}

/// The hit of `second`, which counts when a line of either one or of its `cfg` attributes is changed.
fn hit(file: &File, first: &Name, second: &Name) -> Hit {
    let is_import = |name: &Name| matches!(name.source, Source::Import { .. });
    let what = match (is_import(first), is_import(second)) {
        (true, true) => "imported twice",
        (false, false) => "declared twice",
        _ => "imported and declared",
    };
    let line = |at: &usize| file.lines.of(*at);
    let at = second.places.last().copied().unwrap_or_default();
    let note = format!("`{}` is {what} in one module, first on line {}", second.text, first.places.first().map_or(0, line));
    let gates = [first, second].into_iter().flat_map(|name| name.places.iter().chain(&name.cfgs.places)).map(line).collect();
    Hit { gates, ..file.hit(at, Rule::NameClash, "", note) }
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits_in(src: &str) -> Vec<Hit> {
        lint_file("crates/engine/src/cmd/intertwine.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "name-clash").collect()
    }

    /// The line and the message of each hit.
    fn found(src: &str) -> Vec<(usize, String)> {
        hits_in(src).into_iter().map(|h| (h.line, h.note)).collect()
    }

    fn one(line: usize, name: &str, what: &str, first: usize) -> Vec<(usize, String)> {
        vec![(line, format!("`{name}` is {what} in one module, first on line {first}"))]
    }

    #[test]
    fn a_name_that_is_imported_and_declared_is_reported() {
        let beside = "use super::pathops::Beside;";
        for (import, item, name) in [
            (beside, "struct Beside;", "Beside"),
            (beside, "pub(crate) enum Beside {\n    Left,\n}", "Beside"),
            (beside, "trait Beside {}", "Beside"),
            (beside, "type Beside = u8;", "Beside"),
            (beside, "union Beside {\n    a: u8,\n}", "Beside"),
            ("use super::pathops::{self, Side as Beside};", "struct Beside(u8);", "Beside"),
            ("use super::limits::MAX_SIZE;", "const MAX_SIZE: usize = 4;", "MAX_SIZE"),
            ("use super::limits::MAX_SIZE;", "static MAX_SIZE: usize = 4;", "MAX_SIZE"),
            ("use super::limits::sized;", "fn sized() -> u8 {\n    sized()\n}", "sized"),
            ("use super::limits::sized;", "fn sized<T>() {\n    sized::<u8>();\n}", "sized"),
            ("use super::flow::flow;", "fn flow() {\n    flow();\n}", "flow"),
            ("use super::limits::{self};", "mod limits {}", "limits"),
        ] {
            assert_eq!(found(&format!("{import}\n{item}\n")), one(2, name, "imported and declared", 1), "{import} {item}");
            let below = item.lines().count() + 1;
            assert_eq!(found(&format!("{item}\n{import}\n")), one(below, name, "imported and declared", 1), "{item} {import}");
        }
        // The call of a macro ends with its brace.
        let call = "use a::Beside;\ncrate::make! {\n    x\n}\nstruct Beside;\n";
        assert_eq!(found(call), one(5, "Beside", "imported and declared", 1));
    }

    #[test]
    fn a_name_in_an_extern_block_is_one_of_the_module_around_it() {
        let block = "extern \"C\" {\n    fn sized();\n}\n";
        assert_eq!(found("unsafe extern \"C\" {\n    fn sized();\n    safe fn sized();\n}\n"), one(3, "sized", "declared twice", 2));
        assert_eq!(found(&format!("{block}{block}")), one(5, "sized", "declared twice", 2));
        assert_eq!(found(&format!("{block}fn sized() {{}}\n")), one(4, "sized", "declared twice", 2));
        assert_eq!(found(&format!("use a::sized;\n{block}fn f() {{\n    sized();\n}}\n")), one(3, "sized", "imported and declared", 1));
        assert_eq!(found(&format!("{block}mod tests {{\n    fn sized() {{}}\n}}\n")), []);
        // The `cfg` of the block is one of each item in it.
        assert_eq!(found(&format!("#[cfg(unix)]\n{block}#[cfg(windows)]\nfn sized() {{}}\n")), []);
        assert_eq!(found(&format!("#[cfg(unix)]\n{block}fn sized() {{}}\n")), one(5, "sized", "declared twice", 3));
        let gated = |cfg: &str| format!("extern \"C\" {{\n    #![cfg({cfg})]\n    fn first();\n    fn sized();\n}}\n");
        assert_eq!(found(&(gated("unix") + &gated("windows"))), []);
        assert_eq!(found(&(gated("unix") + "#[cfg(unix)]\nfn sized() {}\n")), one(7, "sized", "declared twice", 4));
    }

    #[test]
    fn a_name_that_is_imported_or_declared_twice_is_reported() {
        assert_eq!(found("use a::{Node, NodeId};\nuse b::Node;\n"), one(2, "Node", "imported twice", 1));
        assert_eq!(found("use a::{\n    Node,\n    b::Node,\n};\n"), one(3, "Node", "imported twice", 2));
        assert_eq!(found("use a::sized;\nuse b::sized;\nfn f() {\n    sized(1);\n}\n"), one(2, "sized", "imported twice", 1));
        // The same path brings the same names, whatever they are.
        assert_eq!(found("use a::sized;\nuse a::sized;\n"), one(2, "sized", "imported twice", 1));
        assert_eq!(found("use a::fmt;\nuse a::fmt::{self};\n"), one(2, "fmt", "imported twice", 1));
        assert_eq!(found("use a::Spec;\nuse a::Spec;\n#[derive(Spec)]\nstruct S;\n"), one(2, "Spec", "imported twice", 1));
        assert_eq!(found("fn sized() {}\n\n#[inline]\nfn sized() {}\n"), one(4, "sized", "declared twice", 1));
        assert_eq!(found("struct Size(u8);\nfn Size() {}\n"), one(2, "Size", "declared twice", 1));
        assert_eq!(found("struct A;\nimpl A {\n    fn sized() {}\n    pub fn sized() {}\n}\n"), one(4, "sized", "declared twice", 3));
        assert_eq!(found("mod tests {\n    const N: u8 = 1;\n    const N: u8 = 1;\n}\n"), one(3, "N", "declared twice", 2));
    }

    #[test]
    fn names_that_stand_together_are_not_reported() {
        for src in [
            // Each module and each `impl` has names of its own.
            "use a::Beside;\nmod tests {\n    struct Beside;\n}\n",
            "impl A {\n    fn sized() {}\n}\nimpl B {\n    fn sized() {}\n}\n",
            "use a::Beside;\nfn f() {\n    struct Beside;\n}\n",
            // A type or a module, and a value.
            "struct Size {}\nfn Size() {}\n",
            "mod reach;\npub use reach::reach;\n",
            "mod reach;\nuse reach::reach;\nfn f() {\n    reach(1);\n}\n",
            "use super::path;\nfn path() -> path::Kind {\n    path::Kind::Line\n}\n",
            "use craft::text;\nfn text() {}\nfn f() {\n    text();\n}\nmod tests {\n    use super::text::Run;\n}\n",
            "use craft::fmt::{self};\nfn fmt() {}\n",
            "use craft::read::{self, read};\nfn f(v: &[u8]) -> Vec<read::Kind> {\n    v.iter().map(read).collect()\n}\n",
            // A macro.
            "use craft::text;\nfn text() {\n    text!(1);\n}\n",
            "use craft::traced;\n#[traced]\nfn traced() {\n    traced();\n}\n",
            "macro_rules! check {\n    () => {};\n}\npub(crate) use check;\nfn check() {\n    check();\n}\n",
            "use thiserror::Error;\n#[derive(Debug, Error)]\nenum Error {}\n",
            // An import that the file does not use.
            "use craft::text;\nfn text() {}\n",
            "pub use craft::text;\nfn text() {\n    text();\n}\n",
            // These bring no name, or another one.
            "use a::*;\nuse b::*;\nuse a::Beside as _;\nuse b::Beside as Next;\nstruct Beside;\nconst _: () = ();\nconst _: () = ();\n",
            "fn r#type() {}\nfn r#move() {}\n",
            // Builds that are not made together.
            "#[cfg(unix)]\nuse a::Beside;\n#[cfg(windows)]\nstruct Beside;\n",
            "#[cfg(test)]\nfn sized() {}\n#[cfg(not(test))]\nfn sized() {}\n",
            "#[cfg_attr(unix, cfg(any()))]\nfn sized() {}\n#[cfg(unix)]\nfn sized() {}\n",
            // Text and the arguments of a macro.
            "use a::Beside;\n// struct Beside;\nconst TEXT: &str = \"struct Beside;\";\nmake! {\n    struct Beside;\n}\n",
        ] {
            assert_eq!(found(src), [], "{src}");
        }
    }

    #[test]
    fn an_item_of_every_build_clashes_with_one_of_some() {
        assert_eq!(found("#[cfg(test)]\nuse a::Beside;\nstruct Beside;\n"), one(3, "Beside", "imported and declared", 2));
        assert_eq!(found("#[cfg(unix)]\nfn sized() {}\n#[cfg(unix)]\nfn sized() {}\n"), one(4, "sized", "declared twice", 2));
    }

    /// The lines of `src`, up to line 5, whose change counts for its one hit.
    fn counting(src: &str) -> Vec<usize> {
        let hits = hits_in(src);
        assert_eq!(hits.len(), 1, "{src}");
        (1..=5).filter(|&line| touches(&hits[0], Some(&[line].into()))).collect()
    }

    #[test]
    fn a_change_of_either_one_counts() {
        let src = "use a::{\n    Beside,\n    Node,\n};\nstruct Beside;\n";
        assert_eq!(counting(src), [2, 5]);
        assert_eq!(counting("#[cfg(unix)]\nfn sized() {}\n\n#[cfg(unix)]\nfn sized() {}\n"), [1, 2, 4, 5], "with the attributes");
        let failed = finish(&hits_in(src), 0, 1, "main").unwrap_err();
        assert!(failed.contains("name-clash") && failed.contains("intertwine.rs:5"), "{failed}");
        let allowed = src.replace("struct", "// test-lint: allow name-clash the import brings a macro alone\nstruct");
        assert_eq!(found(&allowed), []);
    }
}
