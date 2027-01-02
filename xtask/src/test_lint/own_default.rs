//! The `own-default` rule: a value read from JSON that a test compares with the `Default` of its struct, although a
//! field of the struct has another default of its own.
//!
//! When the JSON lacks a field with `#[serde(default)]`, the field gets the `Default` of its type. One with
//! `#[serde(default = "f")]` gets what `f` returns (<https://serde.rs/field-attrs.html#default>). The `Default` of the
//! struct can give another value, and the struct read from `{}` then differs from `S::default()`. A
//! `#[serde(default)]` on the struct does not change that, because it applies only to the fields without such an
//! attribute.
//!
//! In tests, the rule reads the assertions that require two values to be equal. One is read from a JSON object that
//! the file writes out, by one of the [`READERS`]. The other is `S::default()` or `S { a: 1, ..Default::default() }`.
//! The rule reports the second one for each such field of `S` whose name is in neither the JSON nor the test. In code
//! that ships, it reports such a field when it has no comment.
//!
//! The rule can tell the defaults of numbers, of `bool`, `String`, `Option` and the collections, and of an enum in the
//! file of the struct. It follows a constant or a function of that file that gives a default, and reports nothing for
//! a value that it cannot tell, for a field with a `cfg` or a `cfg_attr`, or for a struct that shares its name with
//! another one. In a test, it follows locals, constants, and functions and closures of the file whose body is one
//! expression. It takes the keys of the outer object from JSON in a text, in bytes or in a `json!`. It follows a key of
//! `json!` that comes from code in the same way as other values, and also one that a `for` takes from the rows of a
//! list. It reports nothing when it cannot tell a key. It does not follow a `mut` local, or other values of such a list.

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use super::clock_step::constant;
use super::command_params::literal;
use super::copied_image::can_declare;
use super::empty_clip_box::method_before;
use super::empty_maximum::plain;
use super::flow::{Callable, Source, Span, arguments, bare, binding, callables, called, trait_end, type_name, unborrowed, value_of, whole_call};
use super::loops::{loops, shipped};
use super::shared_process::type_head;
use super::tag_count::comparisons;
use super::types::{after_attributes, declared, fields};
use super::{
    File, Hit, Rule, block_tail, contains, enclosing_open, float_value, in_regions, int_literal, is_assert_macro, is_ident, is_test_file,
    let_pattern_end, macro_calls, mask, mask_parts, mask_with, matching, name_at, norm, parallel, skip_ws, split_args, statement_end, tuple_elements,
    words,
};

/// How many names and calls a value is followed through.
const STEPS: usize = 64;

/// How many constants and functions a default is followed through.
const DEPTH: usize = 8;

/// The functions that read a value from JSON.
const READERS: &[&str] = &["from_reader", "from_saved", "from_slice", "from_str", "from_value"];

/// The methods whose result has the value that they are called on.
const KEEPS: &[&str] = &[
    "as_bytes",
    "as_object",
    "as_ref",
    "as_slice",
    "as_str",
    "clone",
    "context",
    "expect",
    "into",
    "into_bytes",
    "map_err",
    "ok",
    "to_owned",
    "to_string",
    "to_vec",
    "unwrap",
];

/// The value of a list, a set or a map without entries.
const EMPTY: &str = "an empty collection";

/// The value of a list with entries, whatever they are.
const FILLED: &str = "a collection with entries";

/// A field that JSON without it and the `Default` of its struct give different values.
struct Field {
    name: String,
    /// Its names in code and in JSON, as [`plain_key`] gives them.
    names: Vec<String>,
    /// What JSON without the field gives.
    read: String,
    /// What the `Default` of the struct gives.
    given: String,
    at: usize,
    has_comment: bool,
}

/// The fields of the workspace whose two defaults differ, by the name of their struct. Two structs of one name are not
/// told apart, and both are left out.
#[derive(Default)]
pub struct Defaults(HashMap<String, Vec<Field>>);

impl Defaults {
    pub fn of(files: &[(String, String)]) -> Defaults {
        let can_differ = |path: &str, src: &str| !is_test_file(path) && declares(src.as_bytes());
        let found = parallel::map(files, |(path, src)| {
            if !can_differ(path, src) {
                return vec![];
            }
            let m = mask(src);
            Code { src, m: &m, all: callables(&m) }.structs()
        });
        let mut structs = HashMap::<String, Vec<Field>>::new();
        for (name, fields) in found.into_iter().flatten() {
            structs.entry(name).and_modify(Vec::clear).or_insert(fields);
        }
        structs.retain(|_, fields| !fields.is_empty());
        let others = parallel::map(files, |(path, src)| {
            if can_differ(path, src) || !can_declare(src, "struct", |name| structs.contains_key(name)) {
                return vec![];
            }
            declared(&mask(src))
        });
        for (name, _) in others.into_iter().flatten() {
            structs.remove(&name);
        }
        Defaults(structs)
    }
}

/// Whether the source can have a field with a default of its own.
fn declares(src: &[u8]) -> bool {
    contains(src, b"serde(") && contains(src, b"default")
}

/// Whether the source can have an assertion that compares a value read from JSON with the `Default` of its struct.
pub(super) fn reads(src: &[u8]) -> bool {
    contains(src, b"default()") && contains(src, b"assert") && READERS.iter().any(|reader| contains(src, reader.as_bytes()))
}

/// The source of a file, its masked copy and its functions.
struct Code<'a> {
    src: &'a str,
    m: &'a [u8],
    all: Vec<Callable>,
}

impl Code<'_> {
    /// The structs of the file, each with its fields whose two defaults differ.
    fn structs(&self) -> Vec<(String, Vec<Field>)> {
        let with_names = declared(self.m).into_iter().filter(|&(_, open)| self.m[open] == b'{');
        with_names
            .map(|(name, open)| {
                let fields = self.differing(&name, open).unwrap_or_default();
                (name, fields)
            })
            .collect()
    }

    /// The fields whose two defaults differ in the struct `of`, whose `{` is at `open`. `None` when its `Default` or
    /// one of its fields cannot be read.
    fn differing(&self, of: &str, open: usize) -> Option<Vec<Field>> {
        let m = self.m;
        let head = m[..open].iter().rposition(|&c| matches!(c, b';' | b'{' | b'}')).map_or(0, |at| at + 1);
        let mut traits = words(m, b"derive", head, open).into_iter().flat_map(|at| arguments(m, at));
        let derived = traits.any(|(from, to)| last_name(&m[from..to]) == "Default");
        let written = if derived { vec![] } else { self.written(of)? };
        let mut found = vec![];
        let mut from = open + 1;
        for field in fields(m, open)? {
            let before = (std::mem::replace(&mut from, field.ty.end), field.ty.at);
            let keys = self.serde(before);
            // A field or a default behind a `cfg` is not in every build.
            let own = keys.iter().find(|(key, _)| key == "default").filter(|_| !field.gated);
            let Some((_, path)) = own else { continue };
            let ty = norm(&m[field.ty.at..field.ty.end]);
            let read = path.first().map_or_else(|| self.of_type(&ty), |path| self.given_by(&of_self(path, of), &ty, 0));
            let given = if derived {
                self.of_type(&ty)
            } else {
                written.iter().find(|(name, _)| *name == field.name).and_then(|&(_, value)| self.value(value, &ty, 0))
            };
            let (Some(read), Some(given)) = (read, given) else { continue };
            if read == given {
                continue;
            }
            let others = keys.iter().filter(|(key, _)| key == "rename" || key == "alias").flat_map(|(_, names)| names);
            found.push(Field {
                names: others.chain([&field.name]).map(|name| plain_key(name)).collect(),
                read,
                given,
                at: words(m, field.name.as_bytes(), before.0, before.1).last().copied()?,
                has_comment: self.has_comment(before.0, field.ty.end),
                name: field.name,
            });
        }
        Some(found)
    }

    /// Whether a comment stands with the field whose type ends at `to`, above it or on its line. The rest of the line
    /// at `from`, where the field before it ends, is not read.
    fn has_comment(&self, from: usize, to: usize) -> bool {
        let end = self.src[to..].find('\n').map_or(self.src.len(), |line| to + line);
        let own = self.src[from..end].split_once('\n').map_or("", |(_, own)| own);
        let own = mask_with(own, false);
        contains(&own, b"//") || contains(&own, b"/*")
    }

    /// The keys in the `serde(…)` attributes of the span, each with the texts in its value.
    fn serde(&self, (from, to): Span) -> Vec<(String, Vec<String>)> {
        let m = self.m;
        let key = |(from, to): Span| {
            let key = norm(&m[from..to]).split(['=', '(']).next().unwrap_or_default().to_owned();
            (key, self.texts((from, to)))
        };
        words(m, b"serde", from, to).into_iter().flat_map(|at| arguments(m, at)).map(key).collect()
    }

    /// The values of the texts in the span, with their escapes decoded.
    fn texts(&self, (from, to): Span) -> Vec<String> {
        let m = self.m;
        let quotes: Vec<usize> = (from..to).filter(|&at| m[at] == b'"').collect();
        let text = |&[open, close]: &[usize; 2]| {
            let hashes = m[from..open].iter().rev().take_while(|&&c| c == b'#').count();
            // A raw text (`r#"…"#`) has no escapes.
            let is_raw = m[from..open - hashes].ends_with(b"r");
            let whole = if is_raw { (open - hashes - 1, close + 1 + hashes) } else { (open, close + 1) };
            literal(self.src.as_bytes(), m, whole)
        };
        quotes.as_chunks::<2>().0.iter().filter_map(text).collect()
    }

    /// The name of the type whose `impl` or trait has the function around `at`.
    fn type_around(&self, at: usize) -> Option<String> {
        let around = self.all.iter().filter(|c| c.span.0 < at && at < c.span.1);
        around.filter_map(|c| type_head(self.m, c.span.0)).max().map(|head| type_name(self.m, head))
    }

    /// The fields and their values in the struct that the only `impl Default for of` of the file gives.
    fn written(&self, of: &str) -> Option<Vec<(String, Span)>> {
        let m = self.m;
        let is_own = |head: Span| {
            let of_default = trait_end(m, head).is_some_and(|end| norm(&m[head.0..end]).ends_with("Default"));
            of_default && type_name(m, head) == of
        };
        let gives = |c: &&Callable| c.name == "default" && c.scope.is_none() && type_head(m, c.span.0).is_some_and(is_own);
        let found: Vec<&Callable> = self.all.iter().filter(gives).collect();
        let [own] = found[..] else { return None };
        let (from, to) = block_tail(m, own.body.0, own.body.1 + 1);
        let open = from + m[from..to].iter().position(|&c| c == b'{')?;
        let name = last_name(&m[from..open]);
        if name != "Self" && name != of || matching(m, open) != Some(to - 1) {
            return None;
        }
        let entry = |(from, to): Span| {
            let (at, end) = name_at(m, from);
            let colon = skip_ws(m, end);
            (m.get(colon) == Some(&b':')).then(|| (String::from_utf8_lossy(&m[at..end]).into_owned(), (colon + 1, to)))
        };
        Some(split_args(m, open + 1, to - 1).into_iter().filter_map(entry).collect())
    }

    /// The value of the expression for a field of the type `ty`, as a text that only equal values share, except for
    /// `Some` and [`FILLED`]. `None` for one that the rule cannot tell.
    fn value(&self, (from, to): Span, ty: &str, depth: usize) -> Option<String> {
        if depth > DEPTH {
            return None;
        }
        let m = self.m;
        let (from, to) = block_tail(m, from, to);
        let text = norm(&m[from..to]);
        // The expression is the word with brackets around the rest.
        let holds = |word: &str, bracket: u8| {
            let open = m[from..to].iter().position(|&c| c == bracket).map(|at| from + at);
            open.is_some_and(|open| norm(&m[from..open]) == word && matching(m, open) == Some(to - 1))
        };
        let is_text = ["\"\".into()", "\"\".to_owned()", "\"\".to_string()", "String::from(\"\")"].contains(&text.as_str());
        if matches!(text.as_str(), "true" | "false" | "None") {
            Some(text)
        } else if is_text && ty.ends_with("String") {
            // Two spellings of a text, such as `"\n"` and `"\x0a"`, have one value.
            self.texts((from, to)).first().map(|text| format!("{text:?}"))
        } else if text == "vec![]" {
            Some(EMPTY.to_owned())
        } else if holds("vec!", b'[') && !text.contains(';') {
            Some(FILLED.to_owned())
        } else if holds("Some", b'(') {
            Some("Some(…)".to_owned())
        } else if let Some(path) = text.strip_suffix("()") {
            let path = self.type_around(from).map_or_else(|| path.to_owned(), |of| of_self(path, &of));
            self.given_by(&path, ty, depth)
        } else if plain(m, (from, to)).is_some() {
            self.value(constant(m, &text, from)?.1, ty, depth + 1)
        } else if let Some((of, name)) = text.rsplit_once("::") {
            // A variant of the field's type, which the code can also name `Self` or by another name. A constant of the
            // type has no lower case letter.
            let is_variant = name.bytes().all(is_ident) && name.contains(|c: char| c.is_ascii_lowercase());
            let is_none = name == "None" && std_default(ty) == Some("None");
            let variant = || if is_none { name.to_owned() } else { format!("{ty}::{name}") };
            (is_type(&last_name(of.as_bytes())) && is_type(name) && is_variant).then(variant)
        } else {
            int_literal(&text).map(|n| n.to_string()).or_else(|| float_value(&text).map(|n| n.to_string()))
        }
    }

    /// What the function with the path gives for a field of the type `ty`: one of the file, or `Vec::new` and
    /// `Mode::default`, which give the default of the type. The path has no `Self`: see [`of_self`].
    fn given_by(&self, path: &str, ty: &str, depth: usize) -> Option<String> {
        let m = self.m;
        let (of, name) = path.rsplit_once("::").unwrap_or(("", path));
        let of = last_name(of.as_bytes());
        match name {
            "default" if is_type(&of) => {
                // A function of the type itself comes before the one of the trait.
                let is_own = |head: Span| trait_end(m, head).is_none() && type_name(m, head) == of;
                let gives = |c: &&Callable| c.name == name && c.scope.is_none() && type_head(m, c.span.0).is_some_and(is_own);
                let Some(own) = self.all.iter().find(gives) else { return self.of_type(ty) };
                return self.value(value_of(m, own)?, ty, depth + 1);
            }
            "new" if std_default(&of).is_some() => return self.of_type(&of),
            _ => {}
        }
        let mut named = self.all.iter().filter(|c| c.scope.is_none() && c.name == name);
        let (Some(own), None) = (named.next(), named.next()) else { return None };
        let leads = match type_head(m, own.span.0) {
            Some(head) => of == type_name(m, head),
            None => of.is_empty() && enclosing_open(m, own.span.0).is_none(),
        };
        self.value(value_of(m, own).filter(|_| leads)?, ty, depth + 1)
    }

    /// What `Default` gives for the type: one of the standard library, or an enum of the file.
    fn of_type(&self, ty: &str) -> Option<String> {
        let marked = || {
            let m = self.m;
            let at = words(m, ty.as_bytes(), 0, m.len()).into_iter().find(|&at| m[..at].trim_ascii_end().ends_with(b"enum"))?;
            let open = skip_ws(m, at + ty.len());
            let close = matching(m, open)?;
            let is_mark = |&at: &usize| m[..at].ends_with(b"#[") && m[at + "default".len()..].starts_with(b"]");
            let mark = words(m, b"default", open, close).into_iter().find(is_mark)?;
            let (from, to) = name_at(m, after_attributes(m, mark - "#[".len(), close));
            Some(format!("{ty}::{}", String::from_utf8_lossy(&m[from..to])))
        };
        std_default(ty).map(str::to_owned).or_else(marked)
    }
}

/// What `Default` gives for the type of the standard library, as [`Code::value`] writes it.
fn std_default(ty: &str) -> Option<&'static str> {
    let name = ty.split('<').next().unwrap_or_default();
    Some(match name.rsplit("::").next().unwrap_or_default() {
        "bool" => "false",
        "u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "f32" | "f64" => "0",
        "String" => "\"\"",
        "Option" => "None",
        "Vec" | "VecDeque" | "HashMap" | "HashSet" | "BTreeMap" | "BTreeSet" | "IndexMap" | "IndexSet" => EMPTY,
        _ => return None,
    })
}

/// The path with the type `of` in place of a `Self` at its start.
fn of_self(path: &str, of: &str) -> String {
    path.strip_prefix("Self::").map_or_else(|| path.to_owned(), |rest| format!("{of}::{rest}"))
}

/// The last name of a path: `Prefs` of `prefs::Prefs` and of `prefs::Prefs::`.
fn last_name(path: &[u8]) -> String {
    norm(path).trim_end_matches("::").rsplit("::").next().unwrap_or_default().to_owned()
}

/// Whether the name is the one of a type or of a variant.
fn is_type(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_uppercase())
}

/// The name in the form that `lock_guides`, `lock-guides` and `lockGuides` share.
fn plain_key(name: &str) -> String {
    name.replace(['_', '-'], "").to_lowercase()
}

/// The names in the test, as [`plain_key`] gives them.
fn names(text: &[u8]) -> BTreeSet<String> {
    String::from_utf8_lossy(text).split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-').map(plain_key).collect()
}

/// A call whose function gives a value.
struct Call {
    /// The function or the closure, by its index in [`Test::all`].
    callee: usize,
    arguments: Vec<Span>,
    /// The call whose function has the arguments in its body.
    outer: Option<Rc<Call>>,
}

/// An expression, and the call whose function has it in its body.
type Place = (Span, Option<Rc<Call>>);

/// A file with tests, and its functions.
struct Test<'a> {
    file: &'a File<'a>,
    all: Vec<Callable>,
}

impl Test<'_> {
    /// The expression that the value of the one at `place` comes from.
    fn origin(&self, (span, call): Place) -> Place {
        let m = &self.file.m;
        let mut place = (opened(m, span), call);
        for _ in 0..STEPS {
            let Some((span, call)) = self.source(&place) else { break };
            place = (opened(m, span), call);
        }
        place
    }

    /// The value of the name, or what the function or the closure gives that the expression calls.
    fn source(&self, (span, call): &Place) -> Option<Place> {
        let m = &self.file.m;
        let Some(name) = plain(m, *span).filter(|name| !name.is_empty()) else {
            let (at, name) = whole_call(m, *span).filter(|(_, name)| name != "default")?;
            let [callee] = called(self.file, &self.all, &name, at)[..] else { return None };
            let value = value_of(m, &self.all[callee])?;
            return Some((value, Some(Rc::new(Call { callee, arguments: arguments(m, at), outer: call.clone() }))));
        };
        match binding(m, &self.all, name, span.0) {
            Some((_, Some(Source::Param(callee, index)))) => {
                let call = call.as_ref().filter(|call| call.callee == callee)?;
                Some((*call.arguments.get(index)?, call.outer.clone()))
            }
            Some((at, source)) => {
                let (pattern, equals) = (skip_ws(m, at + "let".len()), let_pattern_end(m, at + "let".len()));
                // In `let (prefs, unread) = from_saved(saved);`, the call stands for each part of its value.
                let is_whole = source.is_some() || m[at..].starts_with(b"let") && m.get(pattern) == Some(&b'(');
                let is_kept = is_whole && m.get(equals) == Some(&b'=') && words(m, b"mut", pattern, equals).is_empty();
                is_kept.then(|| ((equals + 1, statement_end(m, equals)), call.clone()))
            }
            None => constant(m, name, span.0).map(|(_, value)| (value, None)),
        }
    }

    /// The value with fields from the `Default` of a struct that the expression gives, and the name of the struct:
    /// `S::default()` or `S { a: 1, ..Default::default() }`.
    fn expected(&self, span: Span) -> Option<(Span, String)> {
        let m = &self.file.m;
        let default = |span: Span| whole_call(m, span).filter(|(_, name)| name == "default");
        let ((from, to), call) = self.origin((span, None));
        if let Some((at, _)) = default((from, to)) {
            return Some(((from, to), last_name(&m[from..at])));
        }
        let open = from + m[from..to].iter().position(|&c| c == b'{')?;
        let close = matching(m, open).filter(|close| close + 1 == to)?;
        let (rest, end) = split_args(m, open + 1, close).last().copied()?;
        let rest = skip_ws(m, rest);
        let (base, _) = m[rest..].starts_with(b"..").then(|| self.origin(((rest + "..".len(), end), call)))?;
        default(base).map(|_| ((from, to), last_name(&m[from..open])))
    }

    /// The keys of the JSON object that the expression is read from. `None` when the object or a key cannot be read.
    fn json(&self, span: Span) -> Option<Vec<String>> {
        let m = &self.file.m;
        let (read, call) = self.origin((span, None));
        let (at, _) = whole_call(m, read).filter(|(_, name)| READERS.contains(&name.as_str()))?;
        let ((from, to), call) = self.origin((arguments(m, at).first().copied()?, call));
        let Some(bang) = m[from..to].iter().position(|&c| c == b'!').map(|at| from + at) else {
            // `literal` reads the text of `b"{}"` after the `b`.
            let start = from + usize::from(m[from..to].starts_with(b"b"));
            let text = literal(self.file.src, m, (start, to))?;
            let value: serde_json::Value = serde_json::from_str(&text).ok()?;
            return Some(value.as_object()?.keys().cloned().collect());
        };
        let macro_open = skip_ws(m, bang + 1);
        let open = skip_ws(m, macro_open + 1);
        if last_name(&m[from..bang]) != "json" || matching(m, macro_open) != Some(to - 1) || m.get(open) != Some(&b'{') {
            return None;
        }
        let mut keys = vec![];
        for (from, to) in split_args(m, open + 1, matching(m, open)?) {
            // Not the `::` of a path.
            let is_colon = |at: usize| m[at] == b':' && m[at - 1] != b':' && m.get(at + 1) != Some(&b':');
            let end = (from..to).find(|&at| is_colon(at) && enclosing_open(m, at) == Some(open))?;
            keys.extend(self.texts(((from, end), call.clone()))?);
        }
        Some(keys)
    }

    /// The texts that the expression can have: one, or one for each row of the list that a `for` goes through.
    fn texts(&self, place: Place) -> Option<Vec<String>> {
        let m = &self.file.m;
        let text = |span: Span| literal(self.file.src, m, span);
        let (span, call) = self.origin(place);
        if let Some(own) = text(span) {
            return Some(vec![own]);
        }
        let name = plain(m, span).filter(|name| !name.is_empty())?;
        let (at, _) = binding(m, &self.all, name, span.0)?;
        let each = loops(m).into_iter().find(|each| each.start == at)?;
        let over = each.over(m)?;
        // In `for (key, value) in rows`, `key` is the first part of each row.
        let pattern = unborrowed(m, (at + "for".len(), over - "in".len()));
        let is_name = |span: Span| plain(m, unborrowed(m, span)) == Some(name);
        let index = tuple_elements(m, pattern.0, pattern.1).into_iter().position(is_name);
        let part = |row: Span| if is_name(pattern) { Some(row) } else { tuple_elements(m, row.0, row.1).get(index?).copied() };
        let ((from, to), call) = self.origin(((over, each.open), call));
        if m.get(from) != Some(&b'[') || matching(m, from) != Some(to - 1) {
            return None;
        }
        split_args(m, from + 1, to - 1).into_iter().map(|row| text(self.origin((part(row)?, call.clone())).0)).collect()
    }
}

/// The expression without what is around the value: a `&`, parentheses, a `?`, the `.0` of a tuple, `Ok(…)`, `Some(…)`
/// and the methods in [`KEEPS`].
fn opened(m: &[u8], span: Span) -> Span {
    let mut span = bare(m, span);
    while let Some(part) = inner(m, span) {
        span = bare(m, part);
    }
    span
}

/// The part that gives the expression its value, for [`opened`].
fn inner(m: &[u8], (from, to): Span) -> Option<Span> {
    let text = &m[from..to];
    if text.ends_with(b"?") {
        return Some((from, to - 1));
    }
    // A part of a tuple, and not a number (`1.0`).
    let digits = text.iter().rev().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && text[..text.len() - digits].ends_with(b".") && !text[0].is_ascii_digit() {
        return Some((from, to - digits - 1));
    }
    if !text.ends_with(b")") {
        return None;
    }
    // In `check(if let (a, b) = pair() { a } else { c });`, the last `)` opens before the value of the `let`.
    let open = enclosing_open(m, to - 1).filter(|&open| from <= open)?;
    if matches!(norm(&m[from..open]).as_str(), "Ok" | "Some") {
        return Some((open + 1, to - 1));
    }
    let (at, name) = method_before(m, open)?;
    let dot = m[..at].trim_ascii_end().len() - 1;
    (KEEPS.contains(&name) && from < dot).then_some((from, dot))
}

/// The fields of the structs that ship whose two defaults differ and that have no comment.
fn of_structs(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !declares(file.src) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let src = String::from_utf8_lossy(file.src);
    let code = Code { src: &src, m: &m, all: callables(&m) };
    let mut hits = vec![];
    for (of, fields) in code.structs() {
        for Field { name, read, given, at, .. } in fields.into_iter().filter(|field| !field.has_comment) {
            let note = format!("JSON without `{name}` gives {read}, and the field gets {given} from the `Default` of `{of}`");
            hits.push(file.hit(at, Rule::OwnDefault, "", note));
        }
    }
    hits
}

/// The values in tests that take another value from the `Default` of their struct than the JSON beside them gives.
fn of_tests(file: &File, defaults: &Defaults) -> Vec<Hit> {
    if !reads(file.src) || !defaults.0.keys().any(|of| contains(file.src, of.as_bytes())) {
        return vec![];
    }
    let m = &file.m;
    let test = Test { file, all: callables(m) };
    let code = mask_parts(&String::from_utf8_lossy(file.src), true, false);
    let mut found = BTreeSet::new();
    for call in macro_calls(m, 0, m.len()).into_iter().filter(|call| is_assert_macro(&call.name) && in_regions(&file.regions, call.at)) {
        let equal = comparisons(m, &call).into_iter().filter(|(op, ..)| *op == "==");
        for (wanted, read) in equal.flat_map(|(_, left, right)| [(left, right), (right, left)]) {
            let Some((value, of)) = test.expected(wanted) else { continue };
            let Some(fields) = defaults.0.get(&of) else { continue };
            let Some(keys) = test.json(read) else { continue };
            let around = test.all.iter().map(|c| c.span).filter(|&(from, to)| from <= call.at && call.at <= to).min();
            let mut named: BTreeSet<String> = keys.iter().map(|key| plain_key(key)).collect();
            named.extend(around.into_iter().chain([value]).flat_map(|(from, to)| names(&code[from..to])));
            for Field { name, read, given, .. } in fields.iter().filter(|field| !field.names.iter().any(|name| named.contains(name))) {
                found.insert((value.0, format!("JSON without `{name}` gives {read}, and this value takes {given} from the `Default` of `{of}`")));
            }
        }
    }
    found.into_iter().map(|(at, note)| file.hit(at, Rule::OwnDefault, file.test_at(at), note)).collect()
}

pub(super) fn hits(file: &File, module_cfgs: &[String], defaults: &Defaults) -> Vec<Hit> {
    let mut hits = of_structs(file, module_cfgs);
    hits.extend(of_tests(file, defaults));
    hits
}

#[cfg(test)]
mod tests {
    use super::super::moved_code::tests::since;
    use super::super::{Ctx, finish, lint_file, touches};
    use super::{Defaults, Hit};

    const PREFS: &str = "crates/x/src/prefs.rs";
    const TESTS: &str = "crates/x/src/prefs/tests.rs";

    /// Preferences with a field on line 9 that is 0 in JSON without it and 3 in `Default`.
    const STRUCT: &str = "const NEWEST: u32 = 3;\n\n#[derive(Deserialize, PartialEq)]\n#[serde(default, rename_all = \"camelCase\")]\npub struct Prefs {\n    pub lock_guides: bool,\n    /// 0 when they were saved without one.\n    #[serde(default)]\n    pub defaults_version: u32,\n}\n\nimpl Default for Prefs {\n    fn default() -> Self {\n        Self { lock_guides: false, defaults_version: NEWEST }\n    }\n}\n";

    /// The comment of that field.
    const COMMENT: &str = "    /// 0 when they were saved without one.\n";

    /// What the tests call.
    const HELPERS: &str = "\nconst SAVED: &str = r#\"{\"lockGuides\": false}\"#;\nconst GUIDES: &str = \"lockGuides\";\nconst VERSION: &str = \"defaultsVersion\";\n\nfn read(saved: Value) -> Prefs {\n    serde_json::from_value(saved).unwrap()\n}\n\nfn base() -> Prefs {\n    Prefs::default()\n}\n";

    /// The hits in the last of the files.
    fn hits_in(files: &[(&str, &str)]) -> Vec<Hit> {
        let all: Vec<_> = files.iter().map(|&(path, src)| (path.to_owned(), src.to_owned())).collect();
        let ctx = Ctx { defaults: Defaults::of(&all), ..Ctx::default() };
        let (path, src) = files[files.len() - 1];
        lint_file(path, src, &ctx).into_iter().filter(|h| h.rule.id() == "own-default").collect()
    }

    /// A test with the body, whose first line is line 3 of the file.
    fn test(body: &str) -> String {
        format!("#[test]\nfn reads() {{\n{body}\n}}\n{HELPERS}")
    }

    /// The lines of the body with a hit, from 1.
    fn lines(body: &str) -> Vec<usize> {
        hits_in(&[(PREFS, STRUCT), (TESTS, &test(body))]).iter().map(|h| h.line - 2).collect()
    }

    /// [`STRUCT`] with another attribute, type and `Default` of its last field, and more code.
    fn with(attribute: &str, ty: &str, given: &str, more: &str) -> String {
        let src = STRUCT.replace("#[serde(default)]", attribute).replace("version: u32", &format!("version: {ty}"));
        src.replace("version: NEWEST", &format!("version: {given}")) + more
    }

    #[test]
    fn a_value_with_the_default_of_the_struct_is_reported() {
        let body = "    let from_saved = |saved: Value| Prefs::from_saved(saved.as_object().unwrap());\n    let outside = [(\"keyboardIncrement\", json!(1e300)), (\"historyStates\", json!(4))];\n    for (key, value) in outside {\n        let (prefs, unread) = from_saved(json!({(key): value, \"lockGuides\": true}));\n        assert_eq!(prefs, Prefs { lock_guides: true, ..Default::default() }, \"{key}\");\n        assert_eq!(unread, [key]);\n    }";
        let found = hits_in(&[(PREFS, STRUCT), (TESTS, &test(body))]);
        assert_eq!(found.iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(7, "reads")]);
        for part in ["`defaults_version` gives 0", "takes 3", "`Prefs`"] {
            assert!(found[0].note.contains(part), "{}", found[0].note);
        }
        let named = body.replace("true, ..", "true, defaults_version: 0, ..");
        assert_ne!(named, body);
        assert_eq!(lines(&named), [0; 0]);
    }

    #[test]
    fn a_value_is_followed_to_its_struct_and_to_its_json() {
        for (body, line) in [
            // Each reader, in each order.
            ("    assert_eq!(serde_json::from_str::<Prefs>(\"{\\\"lockGuides\\\": false}\").unwrap(), Prefs::default());", 1),
            ("    assert_eq!(Prefs::default(), serde_json::from_slice(b\"{}\").unwrap());", 1),
            ("    assert!(ready && serde_json::from_reader::<_, Prefs>(\"{}\".as_bytes())? == crate::prefs::Prefs::default());", 1),
            // Locals, constants and functions.
            (
                "    let wanted = Prefs { lock_guides: true, ..Default::default() };\n    let saved = json!({\"lockGuides\": true});\n    assert_eq!(read(saved.clone()), wanted);",
                1,
            ),
            (
                "    let prefs: Prefs = serde_json::from_str(SAVED).unwrap();\n    let other = Prefs { lock_guides: false, ..base() };\n    assert_eq!(prefs, other);",
                2,
            ),
            (
                "    let saved = json!({}).to_string();\n    let prefs = serde_json::from_str(&saved).ok();\n    assert_eq!(prefs, Some(Prefs::default()));",
                3,
            ),
            // The parts of tuples.
            ("    assert_eq!(\n        (read(json!({})), 1),\n        (Prefs::default(), count),\n    );", 3),
            ("    assert_eq!(Prefs::from_saved(json!({}).as_object().unwrap()).0, Prefs::default());", 1),
        ] {
            assert_eq!(lines(body), [line], "{body}");
        }
    }

    #[test]
    fn a_value_that_can_be_equal_is_not_reported() {
        for body in [
            // The JSON, the value or the rest of the test names the field.
            "    assert_eq!(read(json!({\"defaultsVersion\": 3})), Prefs::default());",
            "    assert_eq!(read(json!({})), Prefs { defaults_version: 0, ..Default::default() });",
            "    let version = Prefs::default().defaults_version;\n    assert_eq!(read(json!({\"lockGuides\": version > 3})), Prefs::default());",
            // Code can change the value.
            "    let mut prefs = read(json!({}));\n    prefs.migrate();\n    assert_eq!(prefs, Prefs::default());",
            "    let mut saved = json!({});\n    saved[key] = json!(3);\n    assert_eq!(read(saved), Prefs::default());",
            // JSON that cannot be read.
            "    assert_eq!(serde_json::from_str::<Prefs>(\"{\").unwrap_or_default(), Prefs::default());",
            // JSON that the file does not write out.
            "    assert_eq!(read(serde_json::to_value(Prefs::default()).unwrap()), Prefs::default());",
            "    assert_eq!(serde_json::from_str::<Prefs>(&saved_by(4)).unwrap(), Prefs::default());",
            // Another operator, struct and field.
            "    assert_ne!(read(json!({})), Prefs::default());",
            "    assert_eq!(serde_json::from_str::<Page>(\"{}\").unwrap(), Page::default());",
            "    assert_eq!(read(json!({})).lock_guides, Prefs::default().lock_guides);",
            "    assert_eq!(save(), Ok(()));",
            // The value of this `let` ends inside another call.
            "    check(if let (prefs, _) = saved() { assert_eq!(prefs, Prefs::default()) } else { stop() });",
        ] {
            assert_eq!(lines(body), [0; 0], "{body}");
        }
    }

    #[test]
    fn a_key_that_comes_from_code_can_name_the_field() {
        let saved = |keys: &str| format!("    assert_eq!(read(json!({{{keys}}})), Prefs::default());");
        let passed = |key: &str| format!("    let with = |key: &str| read(json!({{(key): 3}}));\n    assert_eq!(with({key}), Prefs::default());");
        let each = |row: &str, rows: &str| format!("    for {row} in {rows} {{\n    {}\n    }}", saved("(key): 3"));
        for (body, found) in [
            (saved("(GUIDES): true"), 1),
            (saved("GUIDES: true, \"lockRulers\": true"), 1),
            (saved("(VERSION): 3"), 0),
            (saved("VERSION: 3"), 0),
            (saved("\"lockGuides\": true, (VERSION.to_string()): 3"), 0),
            (passed("GUIDES"), 1),
            (passed("VERSION"), 0),
            // The rows of a list.
            (each("(key, value)", "[(GUIDES, 1), (\"lockRulers\", VERSION)]"), 1),
            (each("(key, value)", "[(GUIDES, 1), (VERSION, 3)]"), 0),
            (each("key", "[GUIDES]"), 1),
            (each("&key", "&[GUIDES, VERSION]"), 0),
            // A key that the rule cannot tell.
            (saved("(saved_key()): 3"), 0),
            (saved("prefs::VERSION: 3"), 0),
            (each("(key, value)", "saved_rows()"), 0),
            (each("key", "[GUIDES, saved_key()]"), 0),
        ] {
            assert_eq!(lines(&body).len(), found, "{body}");
        }
    }

    #[test]
    fn literal_json_uses_decoded_top_level_keys() {
        let nested = "\nconst NESTED: &str = r#\"{\"other\": {\"defaultsVersion\": 3}}\"#;\n";
        for (json, found) in
            [(r##"r#"{"defaults\u0056ersion": 3}"#"##, 0), (r##"r#"{"lock\u0047uides": false}"#"##, 1), ("NESTED", 1), (r#""{invalid""#, 0)]
        {
            let body = format!("    assert_eq!(serde_json::from_str::<Prefs>({json}).ok(), Some(Prefs::default()));");
            let src = test(&body) + nested;
            assert_eq!(hits_in(&[(PREFS, STRUCT), (TESTS, &src)]).len(), found, "{json}");
        }
    }

    #[test]
    fn the_two_defaults_of_a_field_are_compared() {
        let own = "#[serde(default)]";
        let mode = "\n#[derive(Default)]\nenum Mode {\n    /// The default.\n    #[default]\n    Slow,\n    Fast,\n}\n";
        // A function of the type that gives a variant by another name of the type, or calls another function.
        let gives = |value: &str| format!("{mode}\nimpl Mode {{\n    fn first() -> Self {{\n        {value}\n    }}\n}}\n");
        let [slow, fast, marked] = ["Self::Slow", "Self::Fast", "Self::default()"].map(gives);
        let alias = gives("Speed::Slow") + "\ntype Speed = Mode;\n";
        let of_trait = gives("Self::start()") + "\nimpl Start for Mode {}\n\nimpl Other {\n    fn start() -> Mode {\n        Mode::Fast\n    }\n}\n";
        // The type has a `default` beside the one of the trait.
        let inherent = marked.clone() + "\nimpl Mode {\n    fn default() -> Self {\n        Self::Fast\n    }\n}\n";
        let first = "#[serde(default = \"Mode::first\")]";
        let ending = "\nfn ending() -> String {\n    \"\\n\".into()\n}\n";
        let src = test("    assert_eq!(read(json!({})), Prefs::default());");
        for (attribute, ty, given, more, found) in [
            (first, "Mode", "Mode::Slow", slow.as_str(), 0),
            (first, "Mode", "Mode::Fast", slow.as_str(), 1),
            (first, "Mode", "Mode::Slow", fast.as_str(), 1),
            (first, "Mode", "Mode::default()", slow.as_str(), 0),
            (first, "Mode", "Mode::Slow", marked.as_str(), 0),
            (first, "Mode", "Mode::Fast", marked.as_str(), 1),
            (first, "Mode", "Mode::Fast", inherent.as_str(), 0),
            (first, "Mode", "Mode::Slow", inherent.as_str(), 1),
            (own, "Mode", "Mode::default()", inherent.as_str(), 1),
            (first, "Mode", "Mode::Slow", alias.as_str(), 0),
            // The function that `Self::start` names is not in the file.
            (first, "Mode", "Mode::Slow", of_trait.as_str(), 0),
            // Two spellings of one text, and two texts.
            ("#[serde(default = \"ending\")]", "String", "\"\\x0a\".into()", ending, 0),
            ("#[serde(default = \"ending\")]", "String", "\"\\u{a}\".to_owned()", ending, 0),
            ("#[serde(default = \"\\x65nding\")]", "String", "\"en\".into()", ending, 1),
            ("#[serde(default = \"ending\")]", "String", "\"\\\\n\".into()", ending, 1),
            (own, "Option<u8>", "Option::None", "", 0),
            (own, "bool", "true", "", 1),
            (own, "bool", "false", "", 0),
            (own, "f64", "0.5", "", 1),
            (own, "f64", "0.0", "", 0),
            (own, "Option<u8>", "Some(1)", "", 1),
            (own, "Option<u8>", "None", "", 0),
            (own, "String", "\"en\".into()", "", 1),
            (own, "String", "String::new()", "", 0),
            (own, "Vec<u8>", "vec![4]", "", 1),
            (own, "Vec<u8>", "Vec::new()", "", 0),
            (own, "Mode", "Mode::Fast", mode, 1),
            (own, "Mode", "Mode::Slow", mode, 0),
            // A default and a field that are not in every build.
            ("#[cfg_attr(feature = \"saved\", serde(default))]", "u32", "NEWEST", "", 0),
            ("#[cfg(feature = \"saved\")]\n    #[serde(default)]", "u32", "NEWEST", "", 0),
            // A function, a constant, and a function of the type.
            ("#[serde(default = \"oldest\")]", "u32", "NEWEST", "\nfn oldest() -> u32 {\n    1\n}\n", 1),
            ("#[serde(default = \"newest\")]", "u32", "3", "\nfn newest() -> u32 {\n    NEWEST\n}\n", 0),
            ("#[serde(default = \"Prefs::oldest\")]", "u32", "3", "\nimpl Prefs {\n    fn oldest() -> u32 {\n        1\n    }\n}\n", 1),
            // A value that the rule cannot tell, and a field without a default of its own.
            ("#[serde(default = \"crate::oldest\")]", "u32", "3", "", 0),
            (own, "u32", "crate::newest()", "", 0),
            (own, "Mode", "Mode::Fast", "", 0),
            ("#[serde(skip_serializing_if = \"is_zero\")]", "u32", "3", "", 0),
        ] {
            let prefs = with(attribute, ty, given, more);
            assert_eq!(hits_in(&[(PREFS, &prefs), (TESTS, &src)]).len(), found, "{attribute} {ty} {given}");
        }
    }

    #[test]
    fn a_struct_without_a_default_attribute_is_read() {
        let prefs = STRUCT.replace("serde(default, rename_all", "serde(rename_all");
        assert_ne!(prefs, STRUCT);
        let src = test("    assert_eq!(read(json!({\"lockGuides\": false})), Prefs::default());");
        assert_eq!(hits_in(&[(PREFS, &prefs), (TESTS, &src)]).iter().map(|h| h.line).collect::<Vec<_>>(), [3]);
        assert_eq!(hits_in(&[(PREFS, &prefs.replace(COMMENT, ""))]).iter().map(|h| h.line).collect::<Vec<_>>(), [8]);
    }

    #[test]
    fn a_field_is_known_by_each_of_its_names_in_json() {
        for names in [
            "rename = \"version\", alias = \"saved-with\"",
            // The same names with an escape and in a raw text.
            "rename = \"\\x76ersion\", alias = r\"saved-with\"",
            "rename = r#\"version\"#, alias = \"saved\\u{2d}with\"",
        ] {
            let prefs = with(&format!("#[serde(default, {names})]"), "u32", "NEWEST", "");
            for (key, found) in [("version", 0), ("saved-with", 0), ("lockGuides", 1)] {
                let src = test(&format!("    assert_eq!(read(json!({{\"{key}\": 0}})), Prefs::default());"));
                assert_eq!(hits_in(&[(PREFS, &prefs), (TESTS, &src)]).len(), found, "{names} {key}");
            }
        }
    }

    #[test]
    fn a_struct_is_known_by_its_name() {
        let src = test("    assert_eq!(read(json!({})), Prefs::default());");
        assert_eq!(hits_in(&[(PREFS, STRUCT), (TESTS, &src)]).len(), 1);
        // Another file has a struct of that name, and so has the test file.
        let other = "\npub struct Prefs {\n    pub lock_guides: bool,\n}\n";
        let commented = other.replace("struct", "struct /* saved */");
        for (path, more) in [
            ("crates/y/src/prefs.rs", STRUCT),
            ("crates/y/src/prefs.rs", other),
            ("crates/y/src/prefs.rs", commented.as_str()),
            ("crates/x/src/prefs/tests/saved.rs", other),
        ] {
            assert_eq!(hits_in(&[(PREFS, STRUCT), (path, more), (TESTS, &src)]), [], "{path} {more}");
        }
        assert_eq!(hits_in(&[(PREFS, STRUCT), (TESTS, &format!("{src}{other}"))]), []);
        // A struct with a longer name, and one in a text.
        let text = "pub struct PrefsPage {\n    pub open: bool,\n}\n\nconst HELP: &str = \"struct Prefs {}\";\n";
        assert_eq!(hits_in(&[(PREFS, STRUCT), ("crates/y/src/page.rs", text), (TESTS, &src)]).len(), 1);
    }

    #[test]
    fn a_field_that_ships_needs_a_comment() {
        let bare = STRUCT.replace(COMMENT, "");
        let derived = "#[derive(Default, Deserialize)]\n#[serde(default)]\nstruct Studio {\n    name: String,\n    #[serde(default = \"margin\")]\n    margin: u16,\n}\n\nfn margin() -> u16 {\n    50\n}\n";
        for (src, found) in [
            (STRUCT.to_owned(), vec![]),
            (bare.clone(), vec![8]),
            (bare.replace("version: u32,", "version: u32, // 0 when it is missing"), vec![]),
            (bare.replace("guides: bool,", "guides: bool, // and the grid"), vec![8]),
            (bare.replace("(default)]", "(default, rename = \"//\")]"), vec![8]),
            (bare.replace("version: NEWEST", "version: 0"), vec![]),
            (derived.to_owned(), vec![6]),
        ] {
            assert_eq!(hits_in(&[(PREFS, &src)]).iter().map(|h| h.line).collect::<Vec<_>>(), found, "{src}");
        }
        for path in ["xtask/src/prefs.rs", TESTS, "crates/x/examples/prefs.rs"] {
            assert_eq!(hits_in(&[(path, &bare)]), [], "{path}");
        }
        assert_eq!(hits_in(&[(PREFS, &format!("#[cfg(test)]\nmod tests {{\n{bare}}}\n"))]), []);
    }

    #[test]
    fn an_unchanged_assertion_counts_when_the_default_of_the_struct_changes() {
        let src = test("    assert_eq!(read(json!({})), Prefs::default());");
        let longer = format!("{src}\nfn outside() -> [u8; 2] {{\n    [4, 5]\n}}\n");
        let counted = |before: &str| {
            let hits = since(&[(PREFS, before), (TESTS, &src)], &[(PREFS, STRUCT), (TESTS, &longer)]);
            hits.into_iter().filter(|(.., rule)| *rule == "own-default").map(|(path, line, _)| (path, line)).collect::<Vec<_>>()
        };
        assert_eq!(counted(&STRUCT.replace("version: NEWEST", "version: 0")), [(TESTS.to_owned(), 3)], "the two were equal");
        assert_eq!(counted(STRUCT), [], "they differed before");
        assert_eq!(counted(&STRUCT.replace("NEWEST: u32 = 3", "NEWEST: u32 = 4")), [], "both values differed from the JSON default");
    }

    #[test]
    fn an_unchanged_field_does_not_count_when_the_text_of_its_default_changes() {
        let before = with("#[serde(default)]", "String", "\"`a`\".into()", "").replace(COMMENT, "");
        let after = with("#[serde(default)]", "String", "\"`b`\".into()", "").replace(COMMENT, "");
        assert_eq!(hits_in(&[(PREFS, &after)]).len(), 1);
        let counted = since(&[(PREFS, &before)], &[(PREFS, &after)]);
        assert_eq!(counted.into_iter().filter(|(.., rule)| *rule == "own-default").count(), 0);
    }

    #[test]
    fn the_hit_takes_a_reason() {
        let bare = STRUCT.replace(COMMENT, "");
        let found = hits_in(&[(PREFS, &bare)]);
        assert!(touches(&found[0], Some(&[8].into())) && !touches(&found[0], Some(&[7].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("own-default") && failed.contains("serde(default)"), "{failed}");
        let body = "    // test-lint: allow own-default the reader sets the version\n    assert_eq!(read(json!({})), Prefs::default());";
        assert_eq!(lines(body), [0; 0]);
        assert_eq!(lines(&body.replace("test-lint", "lint")), [2]);
    }
}
