//! The `untyped-empty` rule: an assertion that compares a list with an empty one whose items have no type.
//!
//! In `assert_eq!(lines, [])` the compiler takes the type of the items of `[]` from the types that an item of `lines`
//! compares with, and it has to find exactly one. When the item has more than one `PartialEq` impl, the build of the tests
//! fails with "type annotations needed". These items have several:
//!
//! - A reference. `&A` has an impl for `&B` and one for `&mut B`, and so has `&mut A`. This holds for every `A`, so the
//!   items of `["a", "b"].iter()` and a `&char` are ambiguous in each build.
//! - A text, a path, a list and an address of the standard library. `String` has impls for `String`, `str`, `&str` and
//!   `Cow<str>`, `Vec<T>` has them for other lists, and `IpAddr` has them for `IpAddr`, `Ipv4Addr` and `Ipv6Addr`.
//! - A number and a `bool` where `serde_json` is in the build. `serde_json` adds an impl for its `Value`. Its `Value` has impls
//!   for these types and for texts.
//! - A `Cow<B>` whose `B` is one of these. Every `Cow<B>` has an impl for the `Cow<C>` of each `C` that `B` compares with, and
//!   `Cow<str>`, `Cow<[T]>`, `Cow<Path>`, `Cow<OsStr>` and `Cow<CStr>` have more. A `Cow<char>` compares with a `Cow<char>`
//!   alone.
//!
//! A `char`, a tuple and an `Option` have a single impl, for their own type.
//!
//! The rule reads the type of the other list in the same file: from the type of a function, a closure, a parameter or a
//! `let`, through `clone`, `to_vec`, `unwrap` and `expect`, and through a chain of iterator methods that ends with
//! `collect`, in which `map` takes the item or a field of a tuple. It follows a `&` and a `*` in front of a list: `iter` and
//! the `into_iter` of a reference to a list give references, and the `into_iter` of an owned list gives its items.
//!
//! It does not report a list whose type the file does not write, such as a field of a struct or the result of a function in
//! another file. An item type counts as one of the standard library when its path starts with `std`, `core` or `alloc`, written
//! out or through an import, and when it is a bare name that no `use` in the file names, as with `use super::*`. So a type of
//! the app with the name `String` is not reported when the file imports it or writes its path. The rule looks at the
//! imports of the whole file together, and it follows no `use` with an `as`, no type alias and no import from a module that
//! gives a type of the standard library another path: such an item is not reported. A `Vec`, a `VecDeque`, an `Option` and a
//! `Result` that hold the items are known by their names alone. `clone` and `to_owned` are taken to give an owned list, so the
//! rule misses the references that `into_iter` gives for the clone of a slice.
//!
//! When a change of a `Cargo.toml` brings `serde_json` into the tests of a crate, the files of the crate that the change does
//! not touch are read too, for the comparisons that are ambiguous only with `serde_json`. In a changed file, a hit on an
//! unchanged line counts when the base did not have it, for example after a change of an import alone.
//!
//! <https://doc.rust-lang.org/std/cmp/trait.PartialEq.html> and <https://doc.rust-lang.org/std/borrow/enum.Cow.html> list
//! the impls of the standard library, and <https://docs.rs/serde_json/latest/serde_json/enum.Value.html> lists the types
//! that a `Value` compares with.

use std::collections::BTreeSet;
use std::path::Path;

use super::flow::{Callable, Source, Span, arguments, bare, binding, callables, called, closure_body, receiver, unborrowed, whole_call};
use super::loops::is_word;
use super::missing_param::imports_at;
use super::random_source::last_method;
use super::reach::param_spans;
use super::thread_spawn::parameter_list;
use super::undeclared_read::Manifests;
use super::{
    File, Hit, MAX_FILE, Rule, allows, annotation_start, block_tail, cached_read, closure_body_start, closure_params_end, conditional_let, crate_of,
    git, ident_char, is_allowed, is_assert_macro, let_pattern_end, macro_calls, name_byte, norm, norm_words, parallel, read_all, read_git_blob,
    read_small, skip_turbofish, skip_ws, statement_end, tuple_elements, words,
};

/// How many expressions a type is followed through.
const STEPS: usize = 16;

/// The types with a name that have several `PartialEq` impls in the standard library. `CStr`, `OsStr` and `str` are behind a
/// `Cow`. A reference, a slice and an array have several too.
const WITH_SEVERAL: [&str; 12] =
    ["CStr", "CString", "IpAddr", "Ipv4Addr", "Ipv6Addr", "OsStr", "OsString", "PathBuf", "String", "Vec", "VecDeque", "str"];

/// The types that have a `PartialEq` impl for themselves and, from `serde_json`, one for its `Value`.
const WITH_JSON: [&str; 13] = ["bool", "f32", "f64", "i16", "i32", "i64", "i8", "isize", "u16", "u32", "u64", "u8", "usize"];

pub(super) fn hits(file: &File, manifests: &Manifests) -> Vec<Hit> {
    let m = &file.m;
    let compares = |name: &str| is_assert_macro(name) && (name.ends_with("_eq") || name.ends_with("_ne"));
    let mut lists = vec![];
    for call in macro_calls(m, 0, m.len()).into_iter().filter(|call| compares(&call.name)) {
        let [left, right, ..] = call.args[..] else { continue };
        if is_untyped(m, right) {
            lists.push((call.at, right.1, left));
        } else if is_untyped(m, left) {
            lists.push((call.at, right.1, right));
        }
    }
    if lists.is_empty() {
        return vec![];
    }
    let all = callables(m);
    let json = manifests.has_package(file.path, "serde_json");
    let hit = |(at, end, other): (usize, usize, Span)| {
        let mut reader = Reader { file, all: &all, read: vec![] };
        let ty = reader.ty(other, STEPS)?;
        let item = item_of(&ty).filter(|item| is_open(m, item, json))?;
        let note = format!("the other list holds `{item}`, and nothing says what the empty list holds");
        let mut hit = file.hit(at, Rule::UntypedEmpty, file.test_at(at), note);
        hit.last = file.lines.of(end);
        hit.gates = reader.read.iter().flat_map(|&(from, to)| file.lines.of(from)..=file.lines.of(to)).collect();
        Some(hit)
    };
    lists.into_iter().filter_map(hit).collect()
}

/// The hits that `serde_json` brings in: the ones of the crates whose tests are compiled with it and were not at `base`, less
/// the ones that these crates have without it. `files` are the scanned files of the work tree.
pub(super) fn since(root: &Path, base: &str, files: &[String]) -> Result<Vec<Hit>, String> {
    let changed = git(root, &["diff", "--name-only", "-z", "--no-renames", base, "--", ":(glob)**/Cargo.toml"])?;
    let changed: BTreeSet<&str> = changed.split('\0').filter(|path| !path.is_empty()).collect();
    if changed.is_empty() {
        return Ok(vec![]);
    }
    let read = cached_read(|path| read_small(root, path));
    let read_base = |path: &str| if changed.contains(path) { read_git_blob(root, base, path, MAX_FILE) } else { read(path) };
    let (now, before) = (Manifests::of(files, &read), Manifests::of(files, &read_base));
    let mut crates: BTreeSet<String> = files.iter().map(|path| crate_of(path)).collect();
    crates.retain(|name| {
        let manifest = format!("{name}/Cargo.toml");
        now.has_package(&manifest, "serde_json") && !before.has_package(&manifest, "serde_json")
    });
    let own: Vec<String> = files.iter().filter(|path| crates.contains(&crate_of(path))).cloned().collect();
    let found = parallel::map(&read_all(root, &own)?, |(path, src)| {
        let file = File::new(path, src);
        let allowed = allows(src, &file.m);
        let old = hits(&file, &before);
        let mut found = hits(&file, &now);
        found.retain(|hit| !old.contains(hit) && !is_allowed(&allowed, hit.rule, hit.first, hit.line));
        found
    });
    Ok(found.concat())
}

/// Whether the expression is an empty list whose items have no type: `[]`, `&[]`, `vec![]` and `Vec::new()`.
fn is_untyped(m: &[u8], span: Span) -> bool {
    let (from, to) = bare(m, span);
    matches!(norm(&m[from..to]).as_str(), "[]" | "vec![]" | "Vec::new()")
}

/// Whether an item of the type `item` compares with more than one type. `json` tells whether `serde_json` is in the build.
fn is_open(m: &[u8], item: &str, json: bool) -> bool {
    if item.starts_with(['&', '[']) {
        return true;
    }
    let (path, arguments) = item.split_once('<').unwrap_or((item, ""));
    let name = path.rsplit("::").next().unwrap_or_default();
    // A path can be written out, or an import gives the name. A type of the app can have the name too.
    let is_type = |ty: &str| path == ty || path == name && ty.rsplit("::").next() == Some(name) && imports_at(m).any(|(_, import)| import == ty);
    if name == "Cow" {
        // A lifetime can be before the type.
        let borrowed = types(arguments.strip_suffix('>').unwrap_or_default()).last().copied();
        return borrowed.is_some_and(|borrowed| is_open(m, borrowed, json)) && is_of_std(m, path);
    }
    WITH_SEVERAL.contains(&name) && is_of_std(m, path)
        || is_type("std::path::Path")
        || json && (WITH_JSON.contains(&name) || is_type("serde_json::Value"))
}

/// Whether `path`, which ends with the name of a type of the standard library, is that type: its path is written out, or the
/// imports of the file give its first name from there. A bare name that no import gives is that type too.
fn is_of_std(m: &[u8], path: &str) -> bool {
    let first = |path: &str| path.trim_start_matches("::").split("::").next().unwrap_or_default().to_owned();
    let is_std = |path: &str| matches!(first(path).as_str(), "std" | "core" | "alloc");
    if is_std(path) {
        return true;
    }
    let name = first(path);
    let gives = |import: &String| import.strip_suffix("::self").unwrap_or(import).rsplit("::").next() == Some(name.as_str());
    let imports: Vec<String> = imports_at(m).map(|(_, import)| import).filter(gives).collect();
    if imports.is_empty() { path == name } else { imports.iter().all(|import| is_std(import)) }
}

/// Reads the type of an expression where the file writes it. A `_` stands for a part that it does not write.
struct Reader<'a> {
    file: &'a File<'a>,
    all: &'a [Callable],
    /// The code that the types come from: the heads of functions, parameters and `let`s.
    read: Vec<Span>,
}

impl Reader<'_> {
    /// The type of the expression in `span`, with the `&` and the `*` in front of it.
    fn ty(&mut self, span: Span, steps: usize) -> Option<String> {
        let m = &self.file.m;
        let inner = value(m, span);
        let ty = self.plain(inner, steps)?;
        Some(signed(m, (span.0, inner.0), ty))
    }

    /// The type of the expression in `span`, which has no sign in front of it ([`value`]).
    fn plain(&mut self, (from, to): Span, steps: usize) -> Option<String> {
        let steps = steps.checked_sub(1)?;
        let m = &self.file.m;
        let text = &m[from..to];
        if from < to && text.iter().all(|&c| name_byte(c)) {
            return self.local(&String::from_utf8_lossy(text), from, steps);
        }
        if let Some((at, name)) = whole_call(m, (from, to)) {
            return self.call(&name, at, steps);
        }
        let (at, name, before) = method(m, (from, to))?;
        match name {
            b"as_slice" => Some(format!("&{}", referred(&self.ty(before, steps)?))),
            b"clone" | b"to_owned" | b"to_vec" => Some(referred(&self.ty(before, steps)?).to_owned()),
            b"expect" | b"unwrap" => first_argument(&self.ty(before, steps)?, &["Option", "Result"]).map(str::to_owned),
            b"collect" => {
                let open = skip_ws(m, at + name.len());
                let list = norm_words(&m[open..skip_turbofish(m, open)]);
                let list = list.strip_prefix("::<").and_then(|ty| ty.strip_suffix('>')).unwrap_or("Vec<_>");
                let is_written = item_of(list) != Some("_");
                if is_written { Some(list.to_owned()) } else { Some(format!("Vec<{}>", self.item(before, steps)?)) }
            }
            _ => None,
        }
    }

    /// The type of what the iterator in `span` gives.
    fn item(&mut self, span: Span, steps: usize) -> Option<String> {
        let steps = steps.checked_sub(1)?;
        let m = &self.file.m;
        let (at, name, before) = method(m, value(m, span))?;
        match name {
            b"into_iter" => {
                let ty = self.ty(before, steps)?;
                let item = item_of(&ty)?;
                // The items of a list behind a reference are references too.
                Some(match ty[..ty.len() - referred(&ty).len()].trim_end() {
                    "" => item.to_owned(),
                    reference if reference.ends_with("mut") => format!("&mut {item}"),
                    _ => format!("&{item}"),
                })
            }
            b"iter" => item_of(&self.ty(before, steps)?).map(|item| format!("&{item}")),
            b"iter_mut" => item_of(&self.ty(before, steps)?).map(|item| format!("&mut {item}")),
            b"cloned" | b"copied" => self.item(before, steps).map(|item| pointee(&item).to_owned()),
            b"enumerate" => Some(format!("(usize,{})", self.item(before, steps).unwrap_or_else(|| "_".to_owned()))),
            b"map" => {
                let closure = *arguments(m, at).first()?;
                mapped(m, closure, &self.item(before, steps)?)
            }
            b"chain" | b"filter" | b"inspect" | b"rev" | b"skip" | b"skip_while" | b"take" | b"take_while" => self.item(before, steps),
            _ => None,
        }
    }

    /// The type of the local or the parameter that `name` at `at` stands for.
    fn local(&mut self, name: &str, at: usize, steps: usize) -> Option<String> {
        let m = &self.file.m;
        let (start, source) = binding(m, self.all, name, at)?;
        if let Some(Source::Param(own, index)) = source {
            let (from, to) = param_spans(m, parameter_list(m, &self.all[own])?).get(index).copied()?;
            self.read.push((from, to));
            return m.get(annotation_start(m, from, to) + 1..to).map(norm_words);
        }
        if !is_word(m, start, b"let") || conditional_let(m, start) {
            return None;
        }
        let pattern = start + "let".len();
        let equals = let_pattern_end(m, pattern);
        let colon = annotation_start(m, pattern, equals);
        let end = statement_end(m, equals);
        self.read.push((start, end));
        let written = m.get(colon + 1..equals).map(norm_words).filter(|ty| item_of(ty) != Some("_"));
        let ty = match written {
            Some(ty) => ty,
            None => self.ty((equals + 1, end), steps)?,
        };
        bound(m, (pattern, colon), name, &ty)
    }

    /// The type that the call of `name` at `at` gives. Functions that a `cfg` tells apart have to give the same one.
    fn call(&mut self, name: &str, at: usize, steps: usize) -> Option<String> {
        let own = called(self.file, self.all, name, at);
        let (&first, others) = own.split_first()?;
        let ty = self.given(first, steps)?;
        others.iter().all(|&other| self.given(other, steps).as_ref() == Some(&ty)).then_some(ty)
    }

    /// The type that the function or the closure with the index `own` gives.
    fn given(&mut self, own: usize, steps: usize) -> Option<String> {
        let m = &self.file.m;
        let callable = &self.all[own];
        let (start, end) = callable.body;
        let is_closure = callable.scope.is_some();
        // The code between the parameters and the body.
        let head = if is_closure { (start + 1, closure_body_start(m, start, end + 1)) } else { (parameter_list(m, callable)?.1 + 1, start) };
        let written = m.get(head.0..head.1).and_then(|head| head.trim_ascii().strip_prefix(b"->"));
        self.read.push((callable.span.0, head.1));
        if let Some(ty) = written {
            let end = words(ty, b"where", 0, ty.len()).first().copied().unwrap_or(ty.len());
            return Some(norm_words(&ty[..end]));
        }
        if !is_closure {
            return None;
        }
        self.read.push((head.1, end));
        self.ty((head.1, end + 1), steps)
    }
}

/// The expression without the block, the parentheses, the `&` and the `*` around it.
fn value(m: &[u8], mut span: Span) -> Span {
    loop {
        let (from, to) = unborrowed(m, block_tail(m, span.0, span.1));
        let inner = (from + usize::from(m[from..to].starts_with(b"*")), to);
        if inner == span {
            return span;
        }
        span = inner;
    }
}

/// The type `ty` of an expression with the signs in `span`, the code in front of it: a `&` makes a reference, and a `*` takes
/// one away. The statements of a block before the expression do not count.
fn signed(m: &[u8], (from, to): Span, ty: String) -> String {
    let signs = (from..to).rev().take_while(|&at| !matches!(m[at], b';' | b'}'));
    signs.fold(ty, |ty, at| match m[at] {
        b'&' if is_word(m, skip_ws(m, at + 1), b"mut") => format!("&mut {ty}"),
        b'&' => format!("&{ty}"),
        b'*' => pointee(&ty).to_owned(),
        _ => ty,
    })
}

/// The method that the expression in `span` ends with a call of: where its name starts, the name, and what it is called on.
fn method(m: &[u8], span: Span) -> Option<(usize, &[u8], Span)> {
    let at = last_method(m, span)?;
    let name = m[at..].iter().take_while(|&&c| name_byte(c)).count();
    let before = receiver(m, at);
    (before.0 == span.0).then_some((at, &m[at..at + name], before))
}

/// The type that the closure in `span` makes of an item of the type `ty`: the item or a field of a tuple in it, also with a
/// number added to it (`line + 1`), or with a `&` or a `*` in front.
fn mapped(m: &[u8], span: Span, ty: &str) -> Option<String> {
    let body = closure_body(m, span)?;
    let pipe = (span.0..body).find(|&at| m[at] == b'|')?;
    let params = (pipe + 1, closure_params_end(m, pipe, span.1)?);
    let (from, to) = value(m, (body, span.1));
    let end = from + m[from..to].iter().take_while(|&&c| name_byte(c)).count();
    let name = std::str::from_utf8(&m[from..end]).ok().filter(|name| !name.is_empty())?;
    let ty = bound(m, params, name, ty)?;
    let rest = norm(&m[end..to]);
    let mut fields = rest.split('+').next().unwrap_or_default().split('.');
    if fields.next() != Some("") {
        return None;
    }
    let ty = fields.try_fold(ty, |ty, field| tuple(&ty).get(field.parse::<usize>().ok()?).map(|&part| part.to_owned()))?;
    if rest.contains('+') {
        // The sum of a number and a reference to one is a number.
        return Some(referred(&ty).to_owned());
    }
    Some(signed(m, (body, from), ty))
}

/// The type of `name` in the pattern in `span`, which takes a value of the type `ty`. A `&` in the pattern takes one off the
/// type. A part of a tuple behind a reference is a reference, unless its own pattern starts with a `&`, a `ref` or a
/// `mut`.
fn bound(m: &[u8], span: Span, name: &str, ty: &str) -> Option<String> {
    let (from, to) = unborrowed(m, span);
    let borrows = m[span.0..from].iter().filter(|&&c| c == b'&').count();
    let ty = (0..borrows).fold(ty, |ty, _| pointee(ty));
    let to = annotation_start(m, from, to);
    let pattern = norm_words(&m[from..to]);
    let by_reference = pattern.strip_prefix("ref ");
    if by_reference.unwrap_or(&pattern).trim_start_matches("mut ") == name {
        return Some(if by_reference.is_some() { format!("&{ty}") } else { ty.to_owned() });
    }
    let parts = tuple_elements(m, from, to);
    let index = parts.iter().position(|&(from, to)| !words(m, name.as_bytes(), from, to).is_empty())?;
    let has_rest = parts[..index].iter().any(|&(from, to)| m[from..to].trim_ascii() == b"..");
    let inner = tuple(ty).get(index).copied().filter(|_| !has_rest)?;
    let (from, to) = parts[index];
    let part = m[from..to].trim_ascii_start();
    let has_own_mode = [&b"&"[..], b"ref ", b"mut "].iter().any(|mode| part.starts_with(mode));
    if ty.starts_with('&') && !has_own_mode { bound(m, (from, to), name, &format!("&{inner}")) } else { bound(m, (from, to), name, inner) }
}

/// The types in the list `list`, which commas separate.
fn types(list: &str) -> Vec<&str> {
    param_spans(list.as_bytes(), (0, list.len())).into_iter().map(|(from, to)| list[from..to].trim()).collect()
}

/// The types in the tuple type `ty`.
fn tuple(ty: &str) -> Vec<&str> {
    referred(ty).strip_prefix('(').and_then(|ty| ty.strip_suffix(')')).map_or(vec![], types)
}

/// The first generic argument of `ty` when it is one of the types `names`.
fn first_argument<'t>(ty: &'t str, names: &[&str]) -> Option<&'t str> {
    let (path, list) = referred(ty).strip_suffix('>')?.split_once('<')?;
    let name = path.rsplit("::").next().unwrap_or_default();
    types(list).into_iter().next().filter(|_| names.contains(&name))
}

/// What a list of the type `ty` holds: `usize` for `Vec<usize>`, `&[usize]` and `[usize; 3]`. `None` for a type that is no
/// list.
fn item_of(ty: &str) -> Option<&str> {
    let ty = referred(ty);
    match ty.strip_prefix('[').and_then(|ty| ty.strip_suffix(']')) {
        Some(inner) => Some(inner[..statement_end(inner.as_bytes(), 0)].trim_end()),
        None => first_argument(ty, &["Vec", "VecDeque"]),
    }
}

/// The type without every `&`, lifetime and `mut` in front of it.
fn referred(mut ty: &str) -> &str {
    while ty.starts_with('&') {
        ty = pointee(ty);
    }
    ty
}

/// The type without the first `&` in front of it and the lifetime and the `mut` of that `&`.
fn pointee(ty: &str) -> &str {
    let Some(inner) = ty.strip_prefix('&') else { return ty };
    let inner = inner.strip_prefix('\'').map_or(inner, |lifetime| lifetime.trim_start_matches(ident_char)).trim_start();
    inner.strip_prefix("mut").filter(|after| !after.starts_with(ident_char)).map_or(inner, str::trim_start)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, hits_since, is_scanned, lint_file, places, touches};
    use super::*;

    const PATH: &str = "crates/x/src/tests.rs";

    /// What the tests call, on 15 lines.
    const MADE: &str = "\
fn found(rule: &str) -> Vec<(usize, String)> {
    make(rule)
}
fn lines(rule: &str) -> Vec<usize> {
    make(rule)
}
fn read(rule: &str) -> Result<Vec<usize>, String> {
    make(rule)
}
fn sized<F>(size: F) -> (Vec<char>, Vec<usize>)
where
    F: Fn(u8) -> usize,
{
    make(size)
}
";

    /// The crate around [`PATH`] with a dependency on `package`.
    fn with(package: &str) -> Ctx {
        let manifest = format!("[package]\nname = \"x\"\n[dependencies]\n{package} = {{ workspace = true }}\n");
        Ctx { manifests: Manifests::of(&[PATH.to_owned()], &|_: &str| Some(manifest.clone())), ..Ctx::default() }
    }

    fn reported(src: &str, ctx: &Ctx) -> Vec<Hit> {
        lint_file(PATH, src, ctx).into_iter().filter(|hit| hit.rule == Rule::UntypedEmpty).collect()
    }

    /// The line of each hit in a test that starts on line 16 and has the statements `body`.
    fn lines_of(body: &str) -> Vec<usize> {
        reported(&format!("{MADE}#[test]\nfn t() {{\n{body}\n}}\n"), &with("serde_json")).iter().map(|hit| hit.line).collect()
    }

    #[test]
    fn a_list_of_numbers_compared_with_an_empty_one_is_reported() {
        // As it was in the tests of this lint.
        let src = "fn found(rule: &str, body: &str) -> Vec<(usize, String)> {\n    make(rule, body)\n}\n#[test]\nfn t() {\n    \
                   let lines = |body: &str| found(\"all-unguarded\", body).into_iter().map(|(line, _)| line).collect::<Vec<_>>();\n    \
                   assert_eq!(lines(\"a\"), []);\n    assert_eq!(\n        lines(\"b\"),\n        [],\n        \"{a} message\"\n    );\n    \
                   assert_ne!(lines(\"c\"), [], \"c\");\n}\n";
        let hits = reported(src, &with("serde_json"));
        let note = "the other list holds `usize`, and nothing says what the empty list holds";
        let shown: Vec<_> = hits.iter().map(|hit| (hit.line, hit.last, hit.test.as_str(), hit.note.as_str())).collect();
        assert_eq!(shown, [(7, 7, "t", note), (8, 10, "t", note), (13, 13, "t", note)]);
        assert_eq!(reported(src, &with("serde")).len(), 0, "a number compares with a number alone");
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("untyped-empty: write what the empty list holds, such as `[0; 0]`"), "{failed}");
    }

    #[test]
    fn the_items_tell_whether_the_empty_list_gets_a_type() {
        let holds = |item: &str, package: &str| {
            let src = format!("use serde_json::Value;\nfn made() -> Vec<{item}> {{\n    make()\n}}\nfn t() {{\n    assert_eq!(made(), []);\n}}\n");
            reported(&src, &with(package)).len()
        };
        for item in [
            "String",
            "&'static str",
            "std::path::PathBuf",
            "&OsString",
            "CString",
            "IpAddr",
            "std::net::Ipv4Addr",
            "Ipv6Addr",
            "Vec<char>",
            "VecDeque<Row>",
            "[char; 4]",
            "&'static mut [char]",
            "&char",
            "&'static mut char",
            "&Row",
            "&f64",
            "&'static serde_json::Value",
            "Cow<'static, str>",
            "std::borrow::Cow<str>",
            "Cow<'static, [Row]>",
            "Cow<'static, OsStr>",
            "Cow<'static, CStr>",
            "Cow<'static, std::path::Path>",
            "Cow<'static, String>",
            "Cow<'static, Cow<'static, str>>",
        ] {
            assert_eq!((holds(item, "serde_json"), holds(item, "serde")), (1, 1), "{item}");
        }
        for item in ["usize", "i8", "bool", "Value", "serde_json::Value", "Cow<'static, usize>", "Cow<'static, Value>"] {
            assert_eq!((holds(item, "serde_json"), holds(item, "serde")), (1, 0), "{item}");
        }
        for item in [
            "char",
            "u128",
            "()",
            "(usize, String)",
            "(&'static str, &'static char)",
            "Option<usize>",
            "Option<&'static str>",
            "Row",
            "Strings",
            "row::Value",
            "row::String",
            "crate::row::Vec<char>",
            "row::Cow<'static, str>",
            "fn() -> Vec<usize>",
            "Cow<'static, char>",
            "Cow<'static, Row>",
            "Cow<'static, Path>",
        ] {
            assert_eq!((holds(item, "serde_json"), holds(item, "serde")), (0, 0), "{item}");
        }
        let borrowed = "use std::path::{Path, PathBuf};\nfn t(paths: &[Cow<'_, Path>]) {\n    assert_eq!(paths, []);\n}\n";
        assert_eq!(reported(borrowed, &with("serde")).len(), 1, "the `Path` of the standard library");
        // Another type can have the name `Value` too.
        for (import, count) in [
            ("use serde_json::Value;", 1),
            ("use serde_json::{Map, Value, json};", 1),
            ("use serde_json::{Value as Json, json};", 0),
            ("use super::adapter::Value;", 0),
            ("", 0),
        ] {
            let src = format!("{import}\nfn t(values: &[Value]) {{\n    assert_eq!(values, []);\n}}\n");
            assert_eq!(reported(&src, &with("serde_json")).len(), count, "{import}");
        }
        // So can a type with the name of one of the standard library.
        for (import, item, count) in [
            ("use super::*;", "String", 1),
            ("use super::row::String;", "String", 0),
            ("use super::row::{Row, String as Text};", "String", 1),
            ("use std::path::{self, PathBuf};", "PathBuf", 1),
            ("use std::path::{self, PathBuf};", "path::PathBuf", 1),
            ("use ::std::ffi;", "ffi::OsString", 1),
            ("use super::path;", "path::PathBuf", 0),
            ("use super::row::Cow;", "Cow<'static, str>", 0),
        ] {
            let src = format!("{import}\nfn t(values: &[{item}]) {{\n    assert_eq!(values, []);\n}}\n");
            assert_eq!(reported(&src, &with("serde")).len(), count, "{import} {item}");
        }
    }

    /// A reference compares with `&B` and with `&mut B`, and a `char` compares with a `char` alone.
    #[test]
    fn a_chain_of_methods_tells_whether_the_items_are_references() {
        let chars = "fn t(all: &[char], own: Vec<char>, pairs: &[(char, &char)]) {\n    let lent = &own;\n    \
                     assert_eq!(LIST.collect::<Vec<_>>(), []);\n}\n";
        for (list, item) in [
            ("all.into_iter()", Some("&char")),
            ("lent.into_iter()", Some("&char")),
            ("(&own).into_iter().rev()", Some("&char")),
            ("(&mut own).into_iter()", Some("&mut char")),
            ("own.as_slice().into_iter()", Some("&char")),
            ("pairs.into_iter().map(|(first, _)| first)", Some("&char")),
            ("own.into_iter()", None),
            ("(*lent).into_iter()", None),
            ("lent.clone().into_iter()", None),
            ("all.into_iter().copied()", None),
            ("all.into_iter().map(|&c| c)", None),
            ("all.iter()", Some("&char")),
            ("all.iter_mut()", Some("&mut char")),
            ("all.iter().rev().filter(|c| c.is_ascii())", Some("&char")),
            ("all.iter().map(|c| c)", Some("&char")),
            ("all.iter().enumerate().map(|(_, c)| c)", Some("&char")),
            ("pairs.iter().map(|(first, _)| first)", Some("&char")),
            ("pairs.iter().map(|(ref first, _)| first)", Some("&char")),
            ("pairs.iter().map(|pair| &pair.0)", Some("&char")),
            ("pairs.iter().map(|pair| pair.1)", Some("&char")),
            ("pairs.iter().map(|&(_, second)| second)", Some("&char")),
            ("pairs.iter().cloned().map(|(_, second)| second)", Some("&char")),
            ("all.to_vec().into_iter()", None),
            ("all.iter().cloned()", None),
            ("all.iter().copied().rev()", None),
            ("all.iter().map(|c| *c)", None),
            ("all.iter().map(|&c| c)", None),
            ("all.iter().map(|c| { check(&all); *c })", None),
            ("all.iter().enumerate().map(|(_, &c)| c)", None),
            ("pairs.iter().map(|(first, _)| *first)", None),
            ("pairs.iter().map(|(mut first, _)| first)", None),
            ("pairs.iter().map(|&(first, _)| first)", None),
            ("pairs.iter().map(|(_, &second)| second)", None),
            ("pairs.iter().map(|pair| pair.0)", None),
            ("pairs.iter().map(|pair| *pair.1)", None),
        ] {
            let notes: Vec<String> = reported(&chars.replace("LIST", list), &with("serde")).into_iter().map(|hit| hit.note).collect();
            let note = item.map(|item| format!("the other list holds `{item}`, and nothing says what the empty list holds"));
            assert_eq!(notes, note.into_iter().collect::<Vec<_>>(), "{list}");
        }
        let sums = "fn t(all: &[usize]) {\n    assert_eq!(all.iter().map(|n| n + 1).collect::<Vec<_>>(), []);\n}\n";
        assert_eq!((reported(sums, &with("serde_json")).len(), reported(sums, &with("serde")).len()), (1, 0), "a sum is a number");
    }

    #[test]
    fn an_empty_list_with_a_type_is_not_reported() {
        for (list, lines) in [
            ("[]", vec![18]),
            ("&[]", vec![18]),
            ("([ ])", vec![18]),
            ("vec![]", vec![18]),
            ("Vec::new()", vec![18]),
            ("[0; 0]", vec![]),
            ("[\"\"; 0]", vec![]),
            ("Vec::<usize>::new()", vec![]),
            ("[] as [usize; 0]", vec![]),
            ("vec![0; 0]", vec![]),
            ("[3]", vec![]),
            ("[[]]", vec![]),
            ("none()", vec![]),
        ] {
            assert_eq!(lines_of(&format!("    assert_eq!(lines(\"a\"), {list});")), lines, "{list}");
            assert_eq!(lines_of(&format!("    debug_assert_ne!({list}, lines(\"a\"), \"{{list}}\");")), lines, "{list} on the left");
        }
        for other in [
            "assert!(lines(\"a\").is_empty());",
            "check_eq!(lines(\"a\"), []);",
            "assert_eq!(lines(\"a\"), [0; 0], \"[]\");",
            "// assert_eq!(lines(\"a\"), []);",
        ] {
            assert_eq!(lines_of(other), [0; 0], "{other}");
        }
    }

    #[test]
    fn the_type_is_read_where_the_file_writes_it() {
        for (case, before, list) in [
            ("a function", "", "lines(\"a\")"),
            ("a path, parentheses and a block", "", "{ check(); (self::lines(\"a\")) }"),
            ("the list in a `Result`", "", "read(\"a\").unwrap()"),
            ("the list in an `Option`", "let first: Option<&[usize]> = make();", "first.expect(\"a list\")"),
            ("a local with the name of the function", "let lines = lines(\"a\");", "lines"),
            ("a local that gets another value", "let mut all = lines(\"a\");\nall = more();", "all"),
            ("the type of a local", "let all: std::collections::VecDeque<usize> = make();", "all"),
            ("a part of the type of a local", "let all: Vec<_> = found(\"a\").iter().map(|hit| hit.0).collect();", "all"),
            ("a tuple in a `let`", "let (_, all) = sized(size);", "all"),
            ("a tuple with its types", "let (mut first, ref all): (Vec<char>, Vec<usize>) = make();", "*all"),
            ("a closure", "let all = |rule: &str| lines(rule);", "all(\"a\")"),
            ("a closure with its type", "let all = |rule: &str| -> Vec<usize> { make(rule) };", "all(\"a\")"),
            (
                "a closure with a block",
                "let all = move |rule| {\n    let hits = found(rule);\n    hits.iter().map(|&(line, _)| line).collect::<Vec<_>>()\n};",
                "all(\"a\")",
            ),
            ("a parameter of a closure", "let check = |all: &mut Vec<usize>| all.to_vec();", "check(&mut all)"),
            ("a copy", "let all = &mut lines(\"a\").clone();", "(*all).as_slice().to_owned()"),
            (
                "the numbers of the lines",
                "let all: Vec<_> = text.lines().enumerate().filter(|(_, line)| line.is_empty()).map(|(n, _)| n + 1).collect();",
                "all",
            ),
            ("a tuple in a tuple", "let all = found(\"a\").into_iter().enumerate().skip(1).rev().map(|(_, hit)| hit.0).collect::<Vec<_>>();", "all"),
            (
                "a chain over several lines",
                "let all = found(\"a\")\n    .into_iter()\n    .map(|(line, _): (usize, String)| line)\n    .collect::<Vec<_>>();",
                "all",
            ),
            ("the type at `collect`", "", "text.split(' ').map(size).collect::<Vec<usize>>()"),
        ] {
            let body = format!("{before}\nassert_eq!({list}, []);");
            assert_eq!(lines_of(&body), [18 + before.split('\n').count()], "{case}");
        }
        let src = "fn t(first: &[char], all: &'static [usize]) {\n    assert_eq!(all, []);\n    assert_eq!(first, []);\n}\n";
        assert_eq!(reported(src, &with("serde_json")).iter().map(|hit| hit.line).collect::<Vec<_>>(), [2], "the parameters of a function");
        // Each copy is one more expression, and the call is the last of them.
        for (copies, lines) in [(STEPS - 2, vec![18]), (STEPS - 1, vec![18]), (STEPS, vec![])] {
            assert_eq!(lines_of(&format!("assert_eq!(lines(\"a\"){}, []);", ".clone()".repeat(copies))), lines, "{copies} copies");
        }
    }

    #[test]
    fn a_type_that_the_file_does_not_write_is_not_reported() {
        for (case, before, list) in [
            ("a field", "", "row.lines"),
            ("a method", "", "row.lines()"),
            ("a function of another file", "", "other(\"a\")"),
            ("a local from another file", "let lines = other(\"a\");", "lines"),
            ("a closure with the name of the function", "let lines = |rule: &str| other(rule);", "lines(\"a\")"),
            ("a method of a list", "", "lines(\"a\").split_off(1)"),
            ("a part of an expression", "", "first + lines(\"a\").to_vec()"),
            ("the error of a `Result`", "", "read(\"a\").unwrap_err()"),
            ("a local without a value", "let lines;\nlines = other();", "lines"),
            ("a parameter without a type", "let all = |lines| lines.to_vec();", "all(other())"),
            ("a tuple after a rest", "let (.., all) = sized(size);", "all"),
            ("another part of a tuple", "let (all, _) = sized(size);", "all"),
            ("the texts of the hits", "", "found(\"a\").into_iter().map(|hit| hit.1.len()).collect::<Vec<_>>()"),
            ("a part that no tuple has", "", "found(\"a\").into_iter().map(|hit| hit.2).collect::<Vec<_>>()"),
            ("a closure that calls a function", "", "found(\"a\").into_iter().map(|hit| count(hit)).collect::<Vec<_>>()"),
            ("a function in place of a closure", "", "found(\"a\").into_iter().map(count).collect::<Vec<_>>()"),
            ("a set", "", "lines(\"a\").into_iter().collect::<HashSet<_>>()"),
            ("a local that is its own value", "let all = all.clone();", "all"),
        ] {
            assert_eq!(lines_of(&format!("{before}\nassert_eq!({list}, []);")), [0; 0], "{case}");
        }
        assert_eq!(lines_of("if let Some(lines) = other() {\n    assert_eq!(lines, []);\n}"), [0; 0], "a part of a pattern");
        assert_eq!(lines_of("for lines in other() {\n    assert_eq!(lines, []);\n}"), [0; 0], "the pattern of a loop");
    }

    #[test]
    fn a_change_of_the_type_counts() {
        let src = "fn lines(rule: &str) -> Vec<usize> {\n    make(rule)\n}\n#[test]\nfn t() {\n    let all = lines(\"a\");\n    check(&all);\n    \
                   assert_eq!(\n        all,\n        [],\n        \"a\"\n    );\n}\n";
        let hits = reported(src, &with("serde_json"));
        assert_eq!(hits.len(), 1);
        let counts: Vec<usize> = (1..=13).filter(|&line| touches(&hits[0], Some(&[line].into()))).collect();
        assert_eq!(counts, [1, 6, 8, 9, 10], "the function, the local and the comparison");
        let allowed = src.replace("    assert_eq!(", "    // test-lint: allow untyped-empty the macro of this crate gives the type\n    assert_eq!(");
        assert_ne!(allowed, src);
        assert_eq!(reported(&allowed, &with("serde_json")).len(), 0);
    }

    #[test]
    fn a_change_of_an_import_alone_counts() {
        let repo = tempfile::Builder::new().prefix("test-lint-untyped-empty-import-").tempdir().unwrap();
        let root = repo.path();
        std::fs::create_dir_all(root.join(PATH).parent().unwrap()).unwrap();
        std::fs::write(root.join("crates/x/Cargo.toml"), "[package]\nname = \"x\"\n[dependencies]\nserde_json = \"1\"\n").unwrap();
        git(root, &["init", "--quiet"]).unwrap();
        for (item, before, after, lines) in [
            ("String", "use row::String;\n", "use std::string::String;\n", vec![8]),
            // A bare name without an import is the type of the standard library.
            ("String", "use row::String;\n", "", vec![7]),
            ("Value", "use row::Value;\n", "use serde_json::Value;\n", vec![8]),
            ("String", "use std::string::String;\n", "use row::String;\n", vec![]),
            // The base had these hits, the last one on another line.
            ("String", "use std::string::String;\n", "use alloc::string::String;\n", vec![]),
            ("String", "", "use std::string::String;\n", vec![]),
        ] {
            let write = |import: &str| {
                // The second import keeps the changed line away from the function, whose lines count too.
                let head = format!("{import}use super::make;\nfn made() -> Vec<{item}> {{\n    make()\n}}\n");
                let src = format!("{head}#[test]\nfn t() {{\n    assert_eq!(made(), []);\n}}\n");
                std::fs::write(root.join(PATH), src).unwrap();
            };
            write(before);
            git(root, &["add", "-A"]).unwrap();
            let base = git(root, &["write-tree"]).unwrap();
            write(after);
            let files = [PATH.to_owned()];
            let mut counted = hits_since(root, &base, &files, Default::default(), &Default::default()).unwrap().counted;
            counted.retain(|hit| hit.rule == Rule::UntypedEmpty);
            let found: Vec<usize> = counted.iter().map(|hit| hit.line).collect();
            assert_eq!(found, lines, "{item}: {before:?} to {after:?}");
        }
    }

    #[test]
    fn a_manifest_that_brings_in_serde_json_counts() {
        let repo = tempfile::Builder::new().prefix("test-lint-untyped-empty-").tempdir().unwrap();
        let root = repo.path();
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let manifest = |name: &str, dependencies: &str| {
            write(&format!("crates/{name}/Cargo.toml"), &format!("[package]\nname = \"{name}\"\n{dependencies}"));
        };
        // The texts compare with several types in every build.
        let src = "fn lines() -> Vec<usize> {\n    make()\n}\n#[test]\nfn t() {\n    assert_eq!(lines(), []);\n    assert_eq!(names(), []);\n}\n\
                   fn names() -> Vec<String> {\n    make()\n}\n";
        let allowed = src.replace("    assert_eq!", "    // test-lint: allow untyped-empty the macro of this crate gives the type\n    assert_eq!");
        for name in ["first", "second", "third"] {
            write(&format!("crates/{name}/src/lib.rs"), src);
            write(&format!("crates/{name}/src/allowed.rs"), &allowed);
        }
        manifest("first", "");
        manifest("second", "[dependencies]\nfirst.workspace = true\n");
        manifest("third", "[dev-dependencies]\nserde_json = \"1\"\n");
        git(root, &["init", "--quiet"]).unwrap();
        git(root, &["add", "-A"]).unwrap();
        let base = git(root, &["write-tree"]).unwrap();
        let found = || {
            let files: Vec<String> = crate::repo_files(root).unwrap().into_iter().filter(|path| is_scanned(path)).collect();
            since(root, &base, &files).unwrap()
        };
        assert_eq!(places(&found()), [], "nothing changed");
        manifest("third", "[dependencies]\nserde_json = \"1\"\n");
        assert_eq!(places(&found()), [], "the tests had it before");
        let (first, second) = ("crates/first/src/lib.rs", "crates/second/src/lib.rs");
        for (dependencies, hits) in [
            ("[build-dependencies]\nserde_json = \"1\"\n", vec![]),
            ("[dev-dependencies]\nserde_json = \"1\"\n", vec![(first, 6)]),
            ("[dependencies]\nserde_json = \"1\"\n", vec![(first, 6), (second, 6)]),
        ] {
            manifest("first", dependencies);
            assert_eq!(places(&found()), hits, "{dependencies}");
        }
    }
}
