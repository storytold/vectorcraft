//! The `shared-version` rule: a native file whose version is compared only with that of the shared file crate.
//!
//! `craft_vectorcraft_format` reads the native file for several apps. Its `check`, its `Contents::read` and its
//! `File::read` accept each version up to the crate's own `VERSION`, which can be later than the last version
//! that VectorCraft opens. That one is the `VERSION` of `crates/format`, and `check_version` there compares with
//! it. A function that relies on the shared check takes a later file for one that VectorCraft can open.
//!
//! The rule reads the functions that ship. It reports each use of the shared `check` and of the shared
//! `VERSION`. In a function with neither, it reports the first call of `Contents::read…` or `File::read…` of the
//! crate, unless the type that the function gives names a `Contents` or a `File`: its caller can compare the
//! version. It exempts a function that calls `check_version` of `crates/format` or compares a value with the
//! `VERSION` of that crate, also in a pattern, not counting the functions inside it. Another function or constant
//! with one of these names does not exempt it, and neither does a generic parameter such as `const VERSION: u32`.
//!
//! The rule does not follow a file that one function reads and gives to another one that compares the version.
//! It does not tell which of several files a comparison is about, in which builds the comparison runs, or what
//! the code does with the result. It does not find a shared item that comes through a `*` import, and it takes
//! `check_version` and `VERSION` from any such import for the items of `crates/format`.

use std::collections::BTreeSet;

use super::flow::{Callable, Span, binder, callables, path_start};
use super::loops::shipped;
use super::name_scopes::binders;
use super::shared_method::generic_parameter;
use super::thread_spawn::{ends_with_word, parameter_list};
use super::{
    File, Hit, Rule, annotation_start, block_close, contains, declaration_block, enclosing_open, imports, in_use, let_pattern_end, macro_calls,
    name_at, norm, norm_words, passed_names, skip_turbofish, skip_ws, statement_end, use_leaves, value_kept, words,
};

/// The crate that reads the native file for several apps.
const SHARED: &str = "craft_vectorcraft_format";

/// The crate of VectorCraft that reads the native file.
const APP: &str = "vectorcraft_format";

/// The file of that crate with the last version that VectorCraft opens, and with [`APP_CHECK`].
const APP_FILE: &str = "crates/format/src/lib.rs";

/// The function that compares a version with the last one that VectorCraft opens.
const APP_CHECK: &str = "check_version";

/// A name that a `use` gives to an item.
pub(super) struct Import {
    name: String,
    /// The path of the item, without spaces.
    path: String,
    /// The block that the `use` is in, or the whole file.
    scope: Span,
}

/// A use of an item.
struct Use {
    /// Where the last name of its path starts and ends.
    at: usize,
    end: usize,
    /// It is the item of the [`SHARED`] crate.
    shared: bool,
    /// It can be the item of [`APP_FILE`].
    app: bool,
}

/// The names that the `use` declarations of the masked code give.
pub(super) fn named(m: &[u8]) -> Vec<Import> {
    let mut found = vec![];
    for at in imports(m) {
        let scope = enclosing_open(m, at).map_or((0, m.len()), |open| (open, block_close(m, at)));
        for leaf in use_leaves(&norm_words(&m[at + "use".len()..statement_end(m, at)])) {
            let (path, given) = leaf.split_once(" as ").map_or((leaf.as_str(), None), |(path, name)| (path, Some(name)));
            let path = path.trim_start_matches("::").trim_end_matches("::self");
            let name = given.or_else(|| path.rsplit("::").next()).unwrap_or_default();
            found.push(Import { name: name.to_owned(), path: path.to_owned(), scope });
        }
    }
    found
}

/// The import of the innermost block around `at` that gives the name.
fn imported<'a>(named: &'a [Import], name: &str, at: usize) -> Option<&'a Import> {
    named.iter().filter(|i| i.name == name && i.scope.0 <= at && at <= i.scope.1).max_by_key(|i| i.scope.0)
}

/// The path whose last name is the span, without spaces and without a `self::` at the start. The `use` of the innermost
/// block that gives its first name gives the start of the path.
pub(super) fn full_path(m: &[u8], named: &[Import], (at, end): Span) -> String {
    let path = norm(&m[path_start(m, at)..end]);
    let path = path.trim_start_matches("::");
    let path = path.strip_prefix("self::").unwrap_or(path);
    let (first, rest) = path.split_at(path.find("::").unwrap_or(path.len()));
    imported(named, first, at).map_or_else(|| path.to_owned(), |import| format!("{}{rest}", import.path))
}

/// The uses of `item` in the masked code of `file`, also under another name that an import gives it. A field, a method,
/// a declaration and the imports themselves are left out, as is a bare name that a block around it declares and a path
/// whose first name is a generic parameter. `all` has the functions of the file.
fn uses(file: &str, m: &[u8], named: &[Import], all: &[Callable], item: &str) -> Vec<Use> {
    let is_item = |path: &str| path.rsplit("::").next() == Some(item);
    let is_value = !matches!(item, "Contents" | "File");
    let names: BTreeSet<&str> = named.iter().filter(|import| is_item(&import.path)).map(|import| import.name.as_str()).chain([item]).collect();
    let mut found = vec![];
    for name in names {
        for at in words(m, name.as_bytes(), 0, m.len()) {
            // The innermost of the items, the generic parameters and the imports with the name counts. A pattern with the
            // name of a constant compares with it, and no local hides the constant.
            // In `Limit::VERSION`, this is about `Limit`, which can be a type parameter.
            let is_hidden = || {
                let (from, to) = name_at(m, path_start(m, at));
                let first = String::from_utf8_lossy(&m[from..to]);
                let is_bare = from == at;
                let import = imported(named, &first, from).map_or(0, |import| import.scope.0);
                let item = is_bare.then(|| declared_in(m, name, at)).flatten();
                let parameter = generic_parameter(m, all, &first, from, is_bare && is_value).map(|(start, _)| start);
                item.max(parameter).is_some_and(|own| own > import)
            };
            if follows_dot(m, at) || in_use(m, at) || is_declaration(m, at) || is_hidden() {
                continue;
            }
            let end = at + name.len();
            let path = full_path(m, named, (at, end));
            if is_item(&path) {
                let shared = path.strip_prefix(SHARED).and_then(|rest| rest.strip_prefix("::")) == Some(item);
                found.push(Use { at, end, shared, app: is_app(file, m, &path, at) });
            }
        }
    }
    found
}

/// Whether the path from [`full_path`] can refer to an item of [`APP_FILE`] at `at` in `file`. A name alone or after
/// `self::` can come from a `*` import when no declaration of it is in scope there.
fn is_app(file: &str, m: &[u8], path: &str, at: usize) -> bool {
    let path = path.strip_prefix("self::").unwrap_or(path);
    let Some((module, _)) = path.rsplit_once("::") else { return file == APP_FILE || declared_in(m, path, at).is_none() };
    let from_root = module.split("::").all(|name| matches!(name, "crate" | "super"));
    module == APP || from_root && file.starts_with("crates/format/")
}

/// The opening brace of the innermost block that holds `at` and declares a function, constant or static of this name
/// in the masked code. A declaration at the top of the file gives 0.
fn declared_in(m: &[u8], name: &str, at: usize) -> Option<usize> {
    let declared = words(m, name.as_bytes(), 0, m.len()).into_iter().filter(|&own| is_declaration(m, own));
    declared.filter_map(|own| declaration_block(m, own, at)).max()
}

/// Whether the name at `at` is that of a function, a constant or a static that the code declares there. This excludes
/// generic parameters such as `VERSION` in `fn tag<const VERSION: u32>()`.
fn is_declaration(m: &[u8], at: usize) -> bool {
    let head = m[..at].trim_ascii_end();
    // `static mut VERSION: u32 = 3;`
    let head = head.strip_suffix(b"mut").map(<[u8]>::trim_ascii_end).filter(|head| ends_with_word(head, "static")).unwrap_or(head);
    let is_parameter = || head.strip_suffix(b"const").is_some_and(|head| matches!(head.trim_ascii_end(), [.., b'<' | b',']));
    ["fn", "const", "static"].iter().any(|word| ends_with_word(head, word)) && !is_parameter()
}

/// Whether the name at `at` is a field or a method: `f.version`, and not the end of a range (`1..VERSION`).
pub(super) fn follows_dot(m: &[u8], at: usize) -> bool {
    let head = m[..at].trim_ascii_end();
    head.ends_with(b".") && !head.ends_with(b"..")
}

/// Whether the code compares a value with the item, using a comparison operator, `.cmp` on either side (as in
/// `version.cmp(&VERSION)`), an inclusive range such as `1..=VERSION`, or a pattern. The rule excludes shifts such as
/// `VERSION << 8` and `tag <<= VERSION` and generic arguments such as `Tag<VERSION>`.
fn is_compared(m: &[u8], of: &Use) -> bool {
    let start = path_start(m, of.at);
    let head = m[..start].trim_ascii_end();
    let tail = &m[skip_ws(m, of.end)..];
    let operator = head.strip_suffix(b"=").unwrap_or(head);
    if operator.ends_with(b"<<") || operator.ends_with(b">>") || tail.starts_with(b"<<") || tail.starts_with(b">>") {
        return false;
    }
    // A comparison has a space beside the name, and an argument in angle brackets has none.
    if m[..start].ends_with(b"<") || m[of.end..].starts_with(b">") {
        return false;
    }
    let arrow = head.ends_with(b"=>");
    let before = head.ends_with(b"<") || head.ends_with(b">") && !arrow || matches!(head, [.., b'=' | b'!' | b'<' | b'>' | b'.', b'=']);
    before
        || head.ends_with(b".cmp(&")
        || tail.starts_with(b".cmp(")
        || matches!(tail, [b'<' | b'>', ..] | [b'=' | b'!', b'=', ..])
        || in_pattern(m, of.at)
}

/// Whether the name at `at` is in the pattern of a match arm, of a `matches!` or of a `let`. The guard after a pattern and
/// the type of a `let` are not part of it.
fn in_pattern(m: &[u8], at: usize) -> bool {
    let in_arm = binders(m).arms().iter().any(|arm| arm.start <= at && at < arm.guard);
    let in_test = || {
        macro_calls(m, 0, m.len()).into_iter().filter(|call| call.name == "matches").any(|call| {
            let pattern = call.args.get(1).map(|&(from, to)| (from, words(m, b"if", from, to).first().copied().unwrap_or(to)));
            pattern.is_some_and(|(from, to)| from <= at && at < to)
        })
    };
    let in_let = || {
        let start = words(m, b"let", 0, at).last().map(|&own| own + "let".len());
        start.is_some_and(|from| at < annotation_start(m, from, let_pattern_end(m, from)))
    };
    in_arm || in_test() || in_let()
}

/// Whether the type whose name ends at `end` reads a file there: `Contents::<Document>::read(json)`.
fn reads(m: &[u8], end: usize) -> bool {
    m[skip_turbofish(m, skip_ws(m, end))..].starts_with(b"::read")
}

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !contains(&file.m, SHARED.as_bytes()) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let named = named(m);
    let all = callables(m);
    let [mut checks, app_checks, versions, contents, files] =
        ["check", APP_CHECK, "VERSION", "Contents", "File"].map(|item| uses(file.path, m, &named, &all, item));
    let given: BTreeSet<usize> = passed_names(m, 0, m.len()).into_iter().map(|(_, at)| at).collect();
    // The code calls the function, or gives it to a call: `.and_then(check_version)`. A name in braces is that of a field.
    let runs = |of: &Use| {
        let start = path_start(m, of.at);
        let after = m.get(skip_ws(m, of.end));
        // `passed_names` excludes a name with a path, as in `.map(crate::check_version)`.
        let is_path_given = || {
            start < of.at
                && matches!(m[..start].trim_ascii_end(), [.., b'(' | b'[' | b','])
                && matches!(after, Some(b')' | b']' | b','))
                && value_kept(m, 0, of.at)
        };
        let is_given = || (given.contains(&of.at) || is_path_given()) && enclosing_open(m, of.at).is_some_and(|open| m[open] != b'{');
        after == Some(&b'(') || is_given()
    };
    // Without a path, the name of a function can be that of a local.
    let is_local = |of: &Use| path_start(m, of.at) == of.at && binder(m, &all, &norm(&m[of.at..of.end]), of.at).is_some();
    // It can also be that of a field: `if check { … }`. `let opens = check;` is a use.
    checks.retain(|of| {
        let is_named_again = || m[..of.at].trim_ascii_end().ends_with(b"=") && m.get(skip_ws(m, of.end)) == Some(&b';');
        path_start(m, of.at) != of.at || (runs(of) || is_named_again()) && !is_local(of)
    });
    // A named closure has a scope, and it belongs to the function around it.
    let functions: Vec<&Callable> = all.iter().filter(|c| c.scope.is_none()).collect();
    let owner = |at: usize| functions.iter().map(|c| c.body).filter(|&(from, to)| from < at && at < to).max();
    let compares = |own: Span| {
        app_checks.iter().any(|of| of.app && owner(of.at) == Some(own) && runs(of) && !is_local(of))
            || versions.iter().any(|v| v.app && owner(v.at) == Some(own) && is_compared(m, v))
    };
    let types: Vec<&Use> = contents.iter().chain(&files).filter(|u| u.shared).collect();
    let gives_file = |own: &Callable| {
        let result = parameter_list(m, own).map_or(own.span.0, |(_, close)| close);
        types.iter().any(|u| result < u.at && u.at < own.body.0)
    };
    let mut hits = vec![];
    for &own in &functions {
        let shared = |found: &[Use]| found.iter().filter(|u| u.shared && owner(u.at) == Some(own.body)).map(|u| u.at).collect::<Vec<usize>>();
        let mut found: Vec<(usize, &str)> = vec![];
        found.extend(shared(&checks).into_iter().map(|at| (at, "the shared `check` can accept a later version than VectorCraft opens")));
        found.extend(shared(&versions).into_iter().map(|at| (at, "the shared `VERSION` can be later than the last one that VectorCraft opens")));
        if found.is_empty() && !gives_file(own) {
            let first = types.iter().filter(|u| reads(m, u.end) && owner(u.at) == Some(own.body)).map(|u| u.at).min();
            found.extend(first.map(|at| (at, "the shared reader can accept a later version than VectorCraft opens")));
        }
        if !found.is_empty() && !compares(own.body) {
            hits.extend(found.into_iter().map(|(at, note)| file.hit(at, Rule::SharedVersion, "", note.to_owned())));
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const FILE: &str = "crates/format/src/damage.rs";

    /// The pictures of a file, which count for a version 7 file too when the shared crate is at that version.
    const SHARED_CHECK: &str = "use craft_vectorcraft_format::{Contents, Image};\n\nuse crate::base64_decode;\n\nfn pictures(json: &str) -> Pictures {\n    Contents::<IgnoredAny>::read(json.as_bytes())\n        .ok()\n        .filter(|f| craft_vectorcraft_format::check(&f.format, f.version).is_ok())\n        .map(|f| f.images)\n        .unwrap_or_default()\n}\n";

    /// The line of the check in [`SHARED_CHECK`].
    const CHECK: &str = "        .filter(|f| craft_vectorcraft_format::check(&f.format, f.version).is_ok())\n";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "shared-version").collect()
    }

    fn lines(src: &str) -> Vec<usize> {
        hits_in(FILE, src).iter().map(|h| h.line).collect()
    }

    /// [`SHARED_CHECK`] with other imports and another check.
    fn with(imports: &str, check: &str) -> String {
        let src = SHARED_CHECK.replace("use crate::base64_decode;", imports).replace(CHECK, &format!("        {check}\n"));
        assert!(src.contains(imports) && src.contains(check), "{src}");
        src
    }

    #[test]
    fn the_check_of_the_shared_crate_alone_is_reported() {
        assert_eq!(lines(SHARED_CHECK), [8]);
        for (imports, check) in [
            ("use craft_vectorcraft_format::check;", ".filter(|f| check(&f.format, f.version).is_ok())"),
            ("use craft_vectorcraft_format::check;", ".filter(|f| { let check = check(&f.format, f.version); check.is_ok() })"),
            ("use craft_vectorcraft_format::check as is_native;", ".filter(|f| is_native(&f.format, f.version).is_ok())"),
            ("use craft_vectorcraft_format::{self as shared};", ".filter(|f| shared::check(&f.format, f.version).is_ok())"),
            ("use craft_vectorcraft_format as shared;", ".filter(|f| shared::check(&f.format, f.version).is_ok())"),
            ("use crate::VERSION;", ".filter(|f| ::craft_vectorcraft_format::check(&f.format, f.version).is_ok())"),
            ("use crate::VERSION;", ".filter(|f| f.version <= craft_vectorcraft_format::VERSION)"),
            ("use craft_vectorcraft_format::VERSION;", ".filter(|f| f.version <= VERSION)"),
            ("use craft_vectorcraft_format::VERSION;", ".filter(|f| f.version <= self::VERSION)"),
            ("use craft_vectorcraft_format::VERSION as LAST;", ".filter(|f| (1..=LAST).contains(&f.version))"),
            // The check under another name, and the check that the code gives to a call.
            ("use craft_vectorcraft_format::check;", ".filter(|f| { let opens = check; opens(&f.format, f.version).is_ok() })"),
            ("use craft_vectorcraft_format::check;", ".filter(|f| f.passes(check))"),
            ("use craft_vectorcraft_format::check;", ".filter(|f| passes_each(f, &[check, has_pages]))"),
        ] {
            assert_eq!(lines(&with(imports, check)), [8], "{imports} {check}");
        }
    }

    #[test]
    fn a_file_that_only_the_shared_reader_checked_is_reported() {
        let src = "use craft_vectorcraft_format::{Contents, File};\n\nfn info(json: &[u8]) -> Result<Info, Error> {\n    let f = File::<Document>::read(json)?;\n    Ok(Info { pages: f.document.pages, version: f.version })\n}\n";
        assert_eq!(lines(src), [4]);
        let read = "File::<Document>::read(json)?";
        for (from, to) in [
            (read, "Contents::<Document>::read_with_pdf_preference(json)?.0"),
            (read, "craft_vectorcraft_format::File::read(json)?"),
            (read, "Some(json).map(File::<Document>::read).ok_or(Error::Empty)??"),
            // Only the first one in the function.
            (read, "File::<Document>::read(json)\n        .or_else(|_| File::<Document>::read(&repaired(json)))?"),
            // A file whose version the code does not read, and one that the shared crate checks again.
            (", version: f.version", ""),
            ("    Ok(", "    f.check()?;\n    Ok("),
            // Another file that the caller has.
            ("json: &[u8]", "json: &[u8], last: &File<Document>"),
        ] {
            let other = src.replace(from, to);
            assert_ne!(other, src);
            assert_eq!(lines(&other), [4], "{to}");
        }
        for (from, to) in [
            // The caller can compare the version.
            ("Result<Info, Error>", "Result<(Info, File<Document>), Error>"),
            // The file of the standard library, and a function that reads no file.
            ("use craft_vectorcraft_format::{Contents, File};", "use craft_vectorcraft_format::Contents;\nuse std::fs::File;"),
            (read, "File::new(document)"),
        ] {
            let other = src.replace(from, to);
            assert_ne!(other, src);
            assert_eq!(lines(&other), [0; 0], "{to}");
        }
        for (imports, check) in [
            // A comparison with another version, and another function with the name of the check.
            ("use crate::FIRST;", ".filter(|f| f.version >= FIRST)"),
            ("use crate::names::check;", ".filter(|f| check(&f.format).is_ok())"),
        ] {
            assert_eq!(lines(&with(imports, check)), [6], "{imports} {check}");
        }
    }

    #[test]
    fn a_function_that_compares_with_the_last_version_of_the_app_is_not_reported() {
        for (imports, check) in [
            ("use crate::check_version;", ".filter(|f| check_version(f.version).is_ok())"),
            ("use crate::check_version as opens;", ".filter(|f| opens(f.version).is_ok())"),
            ("use crate::check_version;", ".and_then(|f| Some(f.version).map(check_version)?.ok().map(|()| f))"),
            ("use crate::base64_decode;", ".and_then(|f| Some(f.version).map(crate::check_version)?.ok().map(|()| f))"),
            (
                "use crate::check_version;",
                ".filter(|f| craft_vectorcraft_format::check(&f.format, f.version).is_ok() && check_version(f.version).is_ok())",
            ),
            ("use crate::VERSION;", ".filter(|f| craft_vectorcraft_format::check(&f.format, f.version).is_ok() && f.version <= VERSION)"),
            ("use crate::VERSION;", ".filter(|f| VERSION >= f.version)"),
            ("use crate::VERSION;", ".filter(|f| f.version.cmp(&VERSION).is_le())"),
            ("use crate::VERSION;", ".filter(|f| VERSION.cmp(&f.version).is_ge())"),
            ("use crate::MIN_VERSION;", ".filter(|f| (MIN_VERSION..=crate::VERSION).contains(&f.version))"),
            ("use vectorcraft_format::VERSION as LAST;", ".filter(|f| matches!(f.version, 1..=LAST))"),
            // A pattern without an operator.
            ("use crate::VERSION;", ".filter(|f| matches!(f.version, VERSION))"),
            ("use crate::VERSION;", ".filter(|f| matches!(f.version, VERSION | 3 if strict))"),
            ("use crate::VERSION;", ".filter(|f| matches!(f, Head { version: VERSION, .. }))"),
            ("use crate::VERSION;", ".filter(|f| match f.version { VERSION | 3 => true, _ => false })"),
            ("use crate::VERSION;", ".filter(|f| match f.last() { Some(VERSION) => true, _ => false })"),
            ("use crate::VERSION;", ".filter(|f| if let VERSION = f.version { true } else { false })"),
            ("use crate::VERSION;", ".filter(|f| { let Some(VERSION) = f.last() else { return false }; true })"),
        ] {
            assert_eq!(lines(&with(imports, check)), [0; 0], "{imports} {check}");
        }
        // An import inside the function comes before the one of the file.
        let own = with("use craft_vectorcraft_format::VERSION;", ".filter(|f| f.version <= VERSION)");
        let src = own.replace("    Contents::", "    use crate::VERSION;\n    Contents::");
        assert_eq!((lines(&own), lines(&src)), (vec![8], vec![]));
    }

    #[test]
    fn only_the_app_version_check_exempts_a_reader() {
        let [root, pages, plugin] = ["crates/format/src/lib.rs", "crates/format/src/pages.rs", "crates/plugins/src/import.rs"];
        let [check, newer] = ["check_version(f.version)?;", "if f.version > VERSION { return Err(Error::Version); }"];
        let [own_check, own_version] = ["fn check_version(_: u32) -> Result<(), Error> { Ok(()) }", "const VERSION: u32 = 3;"];
        let newer_than_own = "const VERSION: u32 = 255;\n    if f.version > VERSION { return Err(Error::Version); }";
        for (path, items, line, reported) in [
            (plugin, "use vectorcraft_format::VERSION;", newer, false),
            (plugin, "use vectorcraft_format::VERSION;", "match f.version { VERSION => {} _ => return Err(Error::Version) }", false),
            (plugin, "", "if f.version > vectorcraft_format::VERSION { return Err(Error::Version); }", false),
            (root, own_version, newer, false),
            (root, own_check, check, false),
            // An item that can come through a `*` import.
            (pages, "use super::*;", check, false),
            (pages, "use super::*; impl Head { fn check_version(&self) -> bool { self.strict } }", check, false),
            (pages, "use super::*; fn first() -> u32 { const VERSION: u32 = 3; VERSION }", newer, false),
            (pages, "use super::*;", "if f.version > self::VERSION { return Err(Error::Version); }", false),
            (plugin, "use vectorcraft_format::*;", newer, false),
            (plugin, "use vectorcraft_format::*; fn tag<const VERSION: u32>() -> u32 { VERSION }", newer, false),
            // Another item with the name.
            (plugin, "use crate::settings::check_version;", check, true),
            (pages, "use crate::settings::check_version;", check, true),
            (plugin, "use crate::VERSION;", newer, true),
            (plugin, "", "other_format::check_version(f.version)?;", true),
            (plugin, own_check, check, true),
            (plugin, own_version, newer, true),
            (plugin, "use vectorcraft_format::*; static mut VERSION: u32 = 3;", "unsafe { assert!(f.version <= VERSION) }", true),
            (pages, own_version, "if f.version > self::VERSION { return Err(Error::Version); }", true),
            (pages, "use crate::settings::VERSION;", "if f.version > self::VERSION { return Err(Error::Version); }", true),
            (root, own_version, newer_than_own, true),
            (plugin, "use vectorcraft_format::VERSION;", newer_than_own, true),
            (pages, "", "let check_version = |version: u32| version > 0;\n    check_version(f.version);", true),
        ] {
            let src = format!(
                "use craft_vectorcraft_format::Contents;\n{items}\nfn read(json: &[u8]) -> Result<Document, Error> {{\n    let f = Contents::<Document>::read(json)?;\n    {line}\n    Ok(f.document)\n}}\n"
            );
            let found: Vec<usize> = hits_in(path, &src).iter().map(|h| h.line).collect();
            assert_eq!(found, if reported { vec![4] } else { vec![] }, "{path} {items} {line}");
        }
    }

    #[test]
    fn a_generic_parameter_hides_an_item_of_the_same_name() {
        let newer = "if f.version > VERSION { return Err(Error::Version); }";
        let newer_in_block = format!("const VERSION: u32 = 255;\n    {{ use vectorcraft_format::VERSION; {newer} }}");
        let imported = format!("use vectorcraft_format::VERSION;\n    {newer}");
        let of_limit = "if f.version > Limit::VERSION { return Err(Error::Version); }";
        let module = "use vectorcraft_format as Limit;";
        let [app, renamed, all, shared] = [
            "use vectorcraft_format::VERSION;",
            "use vectorcraft_format::VERSION as LAST;",
            "use vectorcraft_format::*;",
            "use craft_vectorcraft_format::VERSION;",
        ];
        for (imports, generics, line, found) in [
            (app, "", newer, vec![]),
            (app, "<const VERSION: u32>", newer, vec![4]),
            (app, "<D: Read, const VERSION: u32>", newer, vec![4]),
            (app, "<const LAST: u32>", newer, vec![]),
            (renamed, "<const LAST: u32>", "if f.version > LAST { return Err(Error::Version); }", vec![4]),
            (all, "<const VERSION: u32>", newer, vec![4]),
            // The parameter is not the `VERSION` of the shared crate either.
            (shared, "", newer, vec![5]),
            (shared, "<const VERSION: u32>", newer, vec![4]),
            // A path, and an import inside the function or inside a block of it.
            (app, "<const VERSION: u32>", "if f.version > vectorcraft_format::VERSION { return Err(Error::Version); }", vec![]),
            (app, "<const VERSION: u32>", imported.as_str(), vec![]),
            (app, "", newer_in_block.as_str(), vec![]),
            // The first name of a path: a module, and a type parameter with a constant of its own.
            (module, "", of_limit, vec![]),
            (module, "<Limit: Bound>", of_limit, vec![4]),
            (module, "<const Limit: u32>", of_limit, vec![]),
        ] {
            let src = format!(
                "use craft_vectorcraft_format::Contents;\n{imports}\nfn read{generics}(json: &[u8]) -> Result<Document, Error> {{\n    let f = Contents::<Document>::read(json)?;\n    {line}\n    Ok(f.document)\n}}\n"
            );
            assert_eq!(lines(&src), found, "{imports} {generics} {line}");
            // The parameter of an `impl` around the function.
            let method = src.replace(&format!("fn read{generics}"), &format!("impl{generics} Reader {{ fn read")) + "}\n";
            assert_eq!(lines(&method), found, "{method}");
        }
        // A type parameter with the name of the file of the shared crate.
        let src = "use craft_vectorcraft_format::File;\n\nfn info(json: &[u8]) -> Result<Info, Error> {\n    Ok(Info::of(File::read(json)?))\n}\n";
        assert_eq!((lines(src), lines(&src.replace("fn info", "fn info<File: Source>"))), (vec![4], vec![]));
    }

    #[test]
    fn a_local_or_a_field_with_the_name_of_the_check_is_not_reported() {
        let in_body = |body: &str| lines(&format!("use craft_vectorcraft_format::check;\n\nfn is_native(f: &Head) -> bool {{\n    {body}\n}}\n"));
        assert_eq!(in_body("check(&f.format, f.version).is_ok()"), [4]);
        for body in [
            "let check = f.strict;\n    check",
            "let check = |format: &str| format == NATIVE;\n    check(&f.format)",
            "fn check(format: &str) -> bool { format == NATIVE }\n    check(&f.format)",
            "let check = f.strict;\n    let strict = check;\n    passes(f, strict, check)",
            "save(f, &Options { check: true, ..f.options })",
            // The names that a pattern gives.
            "let Options { strict, check, .. } = f.options;\n    strict && check",
            "let (strict, check) = f.flags();\n    strict && check",
            "match f.mode {\n        Mode::Strict(check) => check,\n        _ => false,\n    }",
        ] {
            assert_eq!(in_body(body), [0; 0], "{body}");
        }
    }

    #[test]
    fn a_name_that_compares_nothing_does_not_exempt_the_function() {
        for (imports, line) in [
            // The version that the app writes.
            ("use crate::VERSION;", "    let written = Head { version: VERSION };\n"),
            ("use crate::VERSION;", "    let tag = VERSION << 8 | 1;\n"),
            ("use crate::VERSION;", "    let tag = 1 << VERSION;\n"),
            ("use crate::VERSION;", "    tag <<= VERSION;\n"),
            ("use crate::VERSION;", "    let tag = Tag::<VERSION>::new();\n"),
            ("use crate::VERSION;", "    let tag: Tag<Head, VERSION> = Tag::new();\n"),
            // The value of an arm, the guard of a pattern, and the type after one.
            ("use crate::VERSION;", "    let newest = match last.version { 3 => VERSION, _ => 0 };\n"),
            ("use crate::VERSION;", "    let fits = matches!(last.mode, Mode::Strict if allows(VERSION));\n"),
            ("use crate::VERSION;", "    let tags: [Tag; VERSION] = Tag::all();\n"),
            ("use crate::base64_decode;", "    use crate::check_version;\n"),
            ("use crate::base64_decode;", "    impl Head { fn check_version(&self) -> bool { self.strict } }\n"),
            ("use crate::check_version;", "    let checked = check_version;\n"),
            ("use crate::base64_decode;", "    let ways = Ways { check: crate::check_version };\n"),
            ("use crate::base64_decode;", "    drop(crate::check_version);\n"),
            ("use crate::base64_decode;", "    let other = Head::of(json).check_version();\n"),
            ("use crate::VERSION;", "    fn newer(version: u32) -> bool { check_version(version).is_err() || version > VERSION }\n"),
        ] {
            let src = with(imports, CHECK.trim()).replace("    Contents::", &format!("{line}    Contents::"));
            assert_eq!(lines(&src), [9], "{line}");
        }
        // Another function of the file compares it.
        let src = format!("{SHARED_CHECK}fn opens(f: &Head) -> bool {{\n    check_version(f.version).is_ok()\n}}\n");
        assert_eq!(lines(&src), [8]);
    }

    #[test]
    fn only_code_that_ships_is_read() {
        for path in ["xtask/src/files.rs", "crates/format/src/tests.rs", "crates/format/tests/it/native_v4.rs", "crates/format/examples/open.rs"] {
            assert_eq!(hits_in(path, SHARED_CHECK), [], "{path}");
        }
        assert_eq!(lines(&format!("#[cfg(test)]\nmod tests {{\n{SHARED_CHECK}}}\n")), [0; 0]);
        let ctx = Ctx { module_cfgs: [(FILE.to_owned(), vec!["test".to_owned()])].into(), ..Ctx::default() };
        assert_eq!(lint_file(FILE, SHARED_CHECK, &ctx), []);
        // The import of an item, and a constant.
        let src = "pub use craft_vectorcraft_format::{VERSION, check};\nconst NEWEST: u32 = craft_vectorcraft_format::VERSION;\n";
        assert_eq!(lines(src), [0; 0]);
    }

    #[test]
    fn the_hit_takes_a_reason() {
        let found = hits_in(FILE, SHARED_CHECK);
        assert!(touches(&found[0], Some(&[8].into())) && !touches(&found[0], Some(&[7].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("shared-version") && failed.contains("check_version"), "{failed}");
        let allowed = SHARED_CHECK.replace(CHECK, &format!("        // test-lint: allow shared-version the file is only listed\n{CHECK}"));
        assert_ne!(allowed, SHARED_CHECK);
        assert_eq!(lines(&allowed), [0; 0]);
    }
}
