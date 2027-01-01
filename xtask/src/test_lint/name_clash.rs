//! The `name-clash` rule: a module that has one name twice, from two declarations, two imports or one of each.
//!
//! Two declarations of one name do not compile (E0428), and neither do two imports (E0252) or an import beside a
//! declaration (E0255). A merge can write such a pair without a conflict, and `rustfmt` accepts it.
//!
//! The rule reads the items of a file, of each `mod name { … }` in it, and of each `impl` and `trait` there. The
//! items of an `extern "C" { … }` block and the statics of a `thread_local! { … }` are names of the module around
//! it. The rule does not read the bodies of functions or the arguments of other macros, and a `*` import brings no
//! name. Types and modules have names of their own beside functions and constants, so `struct Size {}` and
//! `fn Size` do not clash. `struct Size;` and `struct Size(u8);` have the name in both.
//!
//! Two imports of the same path always clash. The import `use a::size::{self};` brings a module or a type, so it
//! clashes with a declaration of one and with another `{self}` import of that name. The text of any other import
//! does not say whether it brings a type, a function or a macro, and these can share a name. The rule leaves such
//! an import out beside a declaration and beside an import of another path, so it does not report
//! `struct Beside;` below `use super::pathops::Beside;`.
//!
//! Two items under different `cfg` attributes are left out, unless one has all those of the other.

use super::moved_code::{Declared, attribute_end, declared};
use super::{File, Hit, Rule, find, matching, name_at, norm_words, skip_ws, split_args, words};
use std::collections::{BTreeSet, HashMap};

/// What a name stands for, as bits: a module can have a name once for each of them.
const TYPE: u8 = 1;
const VALUE: u8 = 2;

struct Name {
    text: String,
    /// The start of the declaration, or the name in its `use`.
    at: usize,
    /// 0 for an import that can bring anything.
    spaces: u8,
    /// The path of an import, without its `as`, a `::self` at its end and the `r#` of its names.
    import: Option<String>,
    /// The first and last place of each piece of code that gives the name: the declaration without its body, or
    /// the pieces of the import's path.
    spans: Vec<(usize, usize)>,
    cfgs: Cfgs,
}

/// The `cfg` attributes of an item.
#[derive(Clone, Default)]
struct Cfgs {
    texts: BTreeSet<String>,
    /// Where each one starts and ends.
    spans: Vec<(usize, usize)>,
}

impl Cfgs {
    /// Adds the attribute `text` at `start..=end` when it is a `cfg` or a `cfg_attr` that adds one.
    fn add(&mut self, text: &str, start: usize, end: usize) {
        if text.starts_with("#[cfg(") || text.starts_with("#[cfg_attr(") && text.contains(",cfg(") {
            self.texts.insert(text.to_owned());
            self.spans.push((start, end));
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
            // `r#thing` and `thing` are one name.
            let same = earlier.entry(name.text.strip_prefix("r#").unwrap_or(&name.text)).or_default();
            if let Some(first) = same.iter().find(|first| clash(first, name)) {
                hits.push(hit(file, first, name));
            }
            same.push(name);
        }
    }
    hits
}

/// The names that the items in `from..to` give to their module, in their order. `outer` are the `cfg` attributes
/// of the `extern` block or the `thread_local!` that `from..to` is the body of. Adds the bodies of its modules,
/// `impl`s and traits to `pending`.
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
        let Some(item) = declared(m, at).filter(|item| item.end < to).or_else(|| last_static(m, at, to)) else {
            let end = matching(m, at).map_or_else(|| name_at(m, at).1.max(at + 1), |close| close + 1);
            at = skip_ws(m, end);
            continue;
        };
        if let Some((open, close)) = item.body.filter(|_| matches!(item.kind, "mod" | "impl" | "trait")) {
            pending.push((open + 1, close));
        }
        let next = skip_ws(m, item.end + 1);
        if item.kind == "use" {
            // An `extern crate` has no `use` and gives no name.
            // The `r#use` of a visibility such as `pub(in crate::r#use)` is a name.
            let keyword = words(m, b"use", at, item.end).into_iter().find(|&word| word == 0 || m[word - 1] != b'#');
            if let Some(keyword) = keyword {
                imported(m, (keyword + "use".len(), item.end), "", &[(at, keyword)], &cfgs, &mut found);
            }
        } else if let ("extern", Some((open, close))) = (item.kind, item.body) {
            found.extend(names(file, (open + 1, close), cfgs, pending));
        } else if item.kind == "macro" && item.name.rsplit("::").next().is_some_and(|name| name.trim() == "thread_local") {
            let open = at + m[at..].iter().take_while(|c| !matches!(c, b'(' | b'[' | b'{')).count();
            if let Some(close) = matching(m, open) {
                found.extend(names(file, (open + 1, close), cfgs, pending));
            }
        } else if let Some(spaces) = spaces_of(&item) {
            // Its lines up to the body say what the name stands for.
            let head = (at, item.body.map_or(item.end, |(open, _)| open));
            found.push(Name { text: item.name, at, spaces, import: None, spans: vec![head], cfgs });
        }
        at = next;
    }
    found
}

/// The last static of a `thread_local!`, which can stand without a `;`: its declaration is all of `m[at..to]`.
fn last_static(m: &[u8], at: usize, to: usize) -> Option<Declared> {
    let (start, end) = name_at(m, at);
    if !matches!(&m[start..end], b"pub" | b"static") {
        return None;
    }
    let text = [&m[at..to], b";"].concat();
    let item = declared(&text, 0).filter(|item| item.kind == "static" && item.end == to - at)?;
    Some(Declared { end: to - 1, ..item })
}

/// What the name of `item` stands for, `None` when it has no name in its module.
fn spaces_of(item: &Declared) -> Option<u8> {
    // `const _` has no name.
    if matches!(item.name.as_str(), "" | "_") {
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

/// Adds the names that the `use` tree, or the group of one, at `from..to` brings to `found`. `path` is the path in
/// front of a group, and `spans` are the pieces of code before the tree that belong to each of its names.
fn imported(m: &[u8], (from, to): (usize, usize), path: &str, spans: &[(usize, usize)], cfgs: &Cfgs, found: &mut Vec<Name>) {
    for (start, end) in split_args(m, from, to) {
        let start = skip_ws(m, start);
        let mut spans = spans.to_vec();
        if let Some(open) = find(&m[..end], b"{", start) {
            spans.push((start, open));
            if let Some(close) = matching(m, open) {
                let path = format!("{path}{}", norm_words(&m[start..open]));
                imported(m, (open + 1, close), &path, &spans, cfgs, found);
            }
            continue;
        }
        let leaf = format!("{path}{}", norm_words(&m[start..end]));
        let (path, alias) = leaf.split_once(" as ").map_or((leaf.as_str(), None), |(path, alias)| (path, Some(alias)));
        // `{self}` brings the module or the type of the path, and not a function or a macro of that name.
        let (path, spaces) = path.strip_suffix("::self").map_or((path, 0), |path| (path, TYPE));
        let text = alias.unwrap_or_else(|| path.rsplit("::").next().unwrap_or(path));
        if matches!(text, "" | "*" | "_") {
            continue;
        }
        let last = leaf.rsplit([' ', ':']).next().unwrap_or(text);
        let at = words(m, last.as_bytes(), start, end).last().copied().unwrap_or(start);
        spans.push((start, at));
        found.push(Name { text: text.to_owned(), at, spaces, import: Some(path.replace("r#", "")), spans, cfgs: cfgs.clone() });
    }
}

fn clash(a: &Name, b: &Name) -> bool {
    if !a.cfgs.texts.is_subset(&b.cfgs.texts) && !b.cfgs.texts.is_subset(&a.cfgs.texts) {
        return false;
    }
    a.import.is_some() && a.import == b.import || a.spaces & b.spaces != 0
}

/// The hit of `second`, which counts when a line of either one or of its `cfg` attributes is changed.
fn hit(file: &File, first: &Name, second: &Name) -> Hit {
    let what = match (&first.import, &second.import) {
        (Some(_), Some(_)) => "imported twice",
        (None, None) => "declared twice",
        _ => "imported and declared",
    };
    let line = |at: usize| file.lines.of(at);
    let note = format!("`{}` is {what} in one module, first on line {}", second.text, line(first.at));
    let spans = [first, second].into_iter().flat_map(|name| name.spans.iter().chain(&name.cfgs.spans));
    let gates = spans.flat_map(|&(from, to)| line(from)..=line(to)).collect();
    Hit { gates, ..file.hit(second.at, Rule::NameClash, "", note) }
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
        let beside = "use super::beside::{self as Beside};";
        for (import, item, name) in [
            (beside, "struct Beside;", "Beside"),
            (beside, "pub(crate) enum Beside {\n    Left,\n}", "Beside"),
            (beside, "trait Beside {}", "Beside"),
            (beside, "type Beside = u8;", "Beside"),
            (beside, "union Beside {\n    a: u8,\n}", "Beside"),
            ("use super::{Side, limits::{self, Size}};", "mod limits {}", "limits"),
        ] {
            assert_eq!(found(&format!("{import}\n{item}\n")), one(2, name, "imported and declared", 1), "{import} {item}");
            let below = item.lines().count() + 1;
            assert_eq!(found(&format!("{item}\n{import}\n")), one(below, name, "imported and declared", 1), "{item} {import}");
        }
    }

    #[test]
    fn a_name_in_an_extern_block_is_one_of_the_module_around_it() {
        let block = "extern \"C\" {\n    fn sized();\n}\n";
        assert_eq!(found("unsafe extern \"C\" {\n    fn sized();\n    safe fn sized();\n}\n"), one(3, "sized", "declared twice", 2));
        assert_eq!(found(&format!("{block}{block}")), one(5, "sized", "declared twice", 2));
        assert_eq!(found(&format!("{block}fn sized() {{}}\n")), one(4, "sized", "declared twice", 2));
        assert_eq!(found(&format!("{block}mod tests {{\n    fn sized() {{}}\n}}\n")), []);
        // The `cfg` of the block is one of each item in it.
        assert_eq!(found(&format!("#[cfg(unix)]\n{block}#[cfg(windows)]\nfn sized() {{}}\n")), []);
        assert_eq!(found(&format!("#[cfg(unix)]\n{block}fn sized() {{}}\n")), one(5, "sized", "declared twice", 3));
        let gated = |cfg: &str| format!("extern \"C\" {{\n    #![cfg({cfg})]\n    fn first();\n    fn sized();\n}}\n");
        assert_eq!(found(&(gated("unix") + &gated("windows"))), []);
        assert_eq!(found(&(gated("unix") + "#[cfg(unix)]\nfn sized() {}\n")), one(7, "sized", "declared twice", 4));
    }

    #[test]
    fn a_static_of_a_thread_local_is_one_of_the_module_around_it() {
        let block = "thread_local! {\n    static DEEPEST: Cell<u8> = const { Cell::new(0) };\n}\n";
        assert_eq!(found(&format!("{block}{block}")), one(5, "DEEPEST", "declared twice", 2));
        assert_eq!(found(&format!("mod draw {{\n{block}{block}}}\n")), one(6, "DEEPEST", "declared twice", 3));
        assert_eq!(found(&format!("{block}static DEEPEST: u8 = 0;\n")), one(4, "DEEPEST", "declared twice", 2));
        // The last static without a `;`, the brackets of a call, a path and a visibility.
        let short = "std::thread_local!(pub(crate) static DEEPEST: Cell<u8> = Cell::new(0));\n";
        assert_eq!(found(&format!("{block}{short}")), one(4, "DEEPEST", "declared twice", 2));
        assert_eq!(found(&format!("{short}{block}")), one(3, "DEEPEST", "declared twice", 1));
        let two = "thread_local! {\n    static FIRST: u8 = 0;\n    static FIRST: u8 = 0\n}\nfn f() {}\nconst LAST: u8 = 0;\n";
        assert_eq!(found(two), one(3, "FIRST", "declared twice", 2));
        let at_the_end = "thread_local! {\n    static FIRST: u8 = 0;\n    static FIRST: [u8; 2] = [0; 2]\n}\n";
        assert_eq!(found(at_the_end), one(3, "FIRST", "declared twice", 2));
        // A `cfg` of the block or of the static in it.
        let gated = |cfg: &str| format!("#[cfg({cfg})]\n{block}");
        assert_eq!(found(&(gated("unix") + &gated("windows"))), []);
        assert_eq!(found(&(gated("unix") + &gated("unix"))), one(7, "DEEPEST", "declared twice", 3));
        assert_eq!(found(&(gated("test") + block)), one(6, "DEEPEST", "declared twice", 3));
        let inside = |cfg: &str| block.replace("    static", &format!("    #[cfg({cfg})]\n    static"));
        assert_eq!(found(&(inside("unix") + &inside("windows"))), []);
        // Each function and each module has names of its own.
        assert_eq!(found(&format!("{block}fn f() {{\n{block}}}\nmod draw {{\n{block}}}\n")), []);
        assert_eq!(found(&(block.replace("thread_local", "make") + block)), []);
    }

    #[test]
    fn a_name_that_is_imported_twice_is_reported() {
        // The same path brings the same names, whatever they are.
        assert_eq!(found("use a::sized;\nuse a::sized;\n"), one(2, "sized", "imported twice", 1));
        assert_eq!(found("use a::Token;\nuse a::Token;\n"), one(2, "Token", "imported twice", 1));
        assert_eq!(found("use a::{Node, NodeId};\npub use a::Node;\n"), one(2, "Node", "imported twice", 1));
        assert_eq!(found("use a::{\n    b::Node,\n    b::{Node, Rest},\n};\n"), one(3, "Node", "imported twice", 2));
        assert_eq!(found("use a::Side as Next;\nuse a::Side as Next;\n"), one(2, "Next", "imported twice", 1));
        assert_eq!(found("use a::fmt;\nuse a::fmt::{self};\n"), one(2, "fmt", "imported twice", 1));
        let named_use = "mod r#use {\n    pub(in crate::r#use) use std::fmt;\n    use std::fmt;\n}\n";
        assert_eq!(found(named_use), one(3, "fmt", "imported twice", 2));
        // Two modules of one name.
        assert_eq!(found("use a::fmt::{self};\nuse b::fmt::{self};\n"), one(2, "fmt", "imported twice", 1));
    }

    #[test]
    fn a_name_that_is_declared_twice_is_reported() {
        assert_eq!(found("fn sized() {}\n\n#[inline]\nfn sized() {}\n"), one(4, "sized", "declared twice", 1));
        assert_eq!(found("struct Size(u8);\nfn Size() {}\n"), one(2, "Size", "declared twice", 1));
        assert_eq!(found("struct A;\nimpl A {\n    fn sized() {}\n    pub fn sized() {}\n}\n"), one(4, "sized", "declared twice", 3));
        assert_eq!(found("mod tests {\n    const N: u8 = 1;\n    const N: u8 = 1;\n}\n"), one(3, "N", "declared twice", 2));
        // The name `r` is not the start of a raw identifier.
        assert_eq!(found("fn r() {}\nfn r() {}\n"), one(2, "r", "declared twice", 1));
        assert_eq!(found("fn r#type() {}\nfn r#type() {}\n"), one(2, "r#type", "declared twice", 1));
        assert_eq!(found("fn thing() {}\nfn r#thing() {}\n"), one(2, "r#thing", "declared twice", 1));
        assert_eq!(found("use a::r#size::thing;\nuse a::size::r#thing;\n"), one(2, "r#thing", "imported twice", 1));
        // The call of a macro ends with its brace.
        assert_eq!(found("struct Beside;\ncrate::make! {\n    x\n}\nstruct Beside;\n"), one(5, "Beside", "declared twice", 1));
    }

    #[test]
    fn names_that_stand_together_are_not_reported() {
        for src in [
            // Each module and each `impl` has names of its own.
            "struct Beside;\nmod tests {\n    struct Beside;\n}\n",
            "impl A {\n    fn sized() {}\n}\nimpl B {\n    fn sized() {}\n}\n",
            "struct Beside;\nfn f() {\n    struct Beside;\n}\n",
            // A type or a module, and a value.
            "struct Size {}\nfn Size() {}\n",
            "mod reach;\npub use reach::reach;\n",
            "use craft::fmt::{self};\nfn fmt() {}\n",
            "use craft::read::{self, read};\nfn f(v: &[u8]) -> Vec<read::Kind> {\n    v.iter().map(read).collect()\n}\n",
            // An import that can be a macro, a type, a module or a function.
            "use a::Token;\nuse b::Token;\n",
            "use a::Beside;\nstruct Beside;\n",
            "use a::MAX_SIZE;\nconst MAX_SIZE: usize = 4;\n",
            "use std::thread;\nfn thread() {}\nfn f() {\n    thread();\n}\n",
            "use craft::text;\nfn text() {\n    text!(1);\n}\n",
            "macro_rules! check {\n    () => {};\n}\npub(crate) use check;\nfn check() {\n    check();\n}\n",
            "use thiserror::Error;\n#[derive(Debug, Error)]\nenum Error {}\n",
            // These bring no name, or another one.
            "use a::*;\nuse a::*;\nuse a::Beside as _;\nuse a::Beside as _;\nuse a::Beside as Next;\nuse a::Beside;\n",
            "const _: () = ();\nconst _: () = ();\n",
            "fn r#type() {}\nfn r#move() {}\nfn r() {}\n",
            // Builds that are not made together.
            "#[cfg(unix)]\nuse a::Beside;\n#[cfg(windows)]\nuse a::Beside;\n",
            "#[cfg(test)]\nfn sized() {}\n#[cfg(not(test))]\nfn sized() {}\n",
            "#[cfg_attr(unix, cfg(any()))]\nfn sized() {}\n#[cfg(unix)]\nfn sized() {}\n",
            // Text and the arguments of a macro.
            "struct Beside;\n// struct Beside;\nconst TEXT: &str = \"struct Beside;\";\nmake! {\n    struct Beside;\n}\n",
        ] {
            assert_eq!(found(src), [], "{src}");
        }
    }

    #[test]
    fn an_item_of_every_build_clashes_with_one_of_some() {
        assert_eq!(found("#[cfg(test)]\nuse a::Beside;\nuse a::Beside;\n"), one(3, "Beside", "imported twice", 2));
        assert_eq!(found("#[cfg(unix)]\nfn sized() {}\n#[cfg(unix)]\nfn sized() {}\n"), one(4, "sized", "declared twice", 2));
    }

    /// The lines of `src` whose change counts for its one hit.
    fn counting(src: &str) -> Vec<usize> {
        let hits = hits_in(src);
        assert_eq!(hits.len(), 1, "{src}");
        (1..=src.lines().count()).filter(|&line| touches(&hits[0], Some(&[line].into()))).collect()
    }

    #[test]
    fn a_change_of_either_one_counts() {
        let src = "use a::{\n    beside::{self},\n    Node,\n};\nmod beside {}\n";
        assert_eq!(counting(src), [1, 2, 5]);
        assert_eq!(counting("#[cfg(unix)]\nfn sized() {}\n\n#[cfg(unix)]\nfn sized() {}\n"), [1, 2, 4, 5], "with the attributes");
        let failed = finish(&hits_in(src), 0, 1, "main").unwrap_err();
        assert!(failed.contains("name-clash") && failed.contains("intertwine.rs:5"), "{failed}");
        let allowed = src.replace("mod", "// test-lint: allow name-clash the build makes one of the two\nmod");
        assert_eq!(found(&allowed), []);
    }

    #[test]
    fn each_line_of_a_cfg_and_of_the_path_of_a_group_counts() {
        let gated = "#[cfg(any(\n    unix,\n    windows,\n))]\nfn sized() {}\n\nfn sized() {}\n";
        assert_eq!(counting(gated), [1, 2, 3, 4, 5, 7]);
        // A struct without a body is a value too, which its last line tells.
        assert_eq!(counting("pub struct Size\nwhere\n    [(); N]: Sized;\nfn Size() {\n    f();\n}\n"), [1, 2, 3, 4]);
        let grouped = "pub use b::{\n    First,\n    c::{\n        Rest,\n        Node,\n    },\n    Last,\n};\n\nuse b::c::Node;\n";
        assert_eq!(counting(grouped), [1, 3, 5, 10]);
        assert_eq!(counting("use a::\n    b::\n    Node as\n    Next;\nuse a::b::Node as Next;\n"), [1, 2, 3, 4, 5]);
    }
}
