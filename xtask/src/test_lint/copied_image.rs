//! The `copied-image` rule: a copy of the pixels of an image that the code does not need afterward.
//!
//! `let pixels = image::load_from_memory(bytes)?.to_rgba8();` copies every pixel, also of an image that has RGBA
//! pixels already, so a large image takes its memory twice. `into_rgba8` takes the pixels of such an image, and
//! makes new ones only for an image in another layout.
//!
//! In code that ships, the rule reports `to_rgba8`, `to_rgb8`, `to_luma8` and the other methods of a `DynamicImage`
//! that have an `into_*` twin, when no later code uses the image, or when that code reads only its size or its color
//! type, which can be read before the call. It finds an image that comes from a decoder of the `image` crate, from a
//! function of the workspace or from a parameter, and follows it through names, tuples, branches, `?` and methods of
//! an `Option` or a `Result` such as `ok_or` and `map`. When the path of a call can lead to several functions of the
//! workspace, each of them has to give an image. It also finds the new image that a method such as `resize` makes of
//! another image, which can be behind a reference. The result of `crop_imm`, `rotate90` and the other methods in
//! [`MAKES`] always counts as an image, because no other type of the workspace has a method with such a name.
//!
//! It does not report an image behind a reference, an `Arc` or an `Rc`, one that is made of pixels in a known layout
//! (`DynamicImage::ImageRgba8(pixels).to_rgb8()`), or one that a loop or a closure can need again. In the guard of a
//! match arm or of a `matches!`, it reports only an image that the guard makes: the names of the pattern are references
//! there. It does not find an image in a field or a collection, one that a method of the workspace gives, or an `Image`
//! of `craft_image_codecs`, which has a `to_rgba8` of its own.
//!
//! An `into_*` method cannot take an image that is still borrowed. The rule finds a reference in an earlier argument of
//! the same call, as in `keep(&image, image.to_rgba8())`. It does not find another value that borrows the image, so
//! such a copy takes an allow comment.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::iter::successors;

use super::clip_by_place::{match_value, value_end};
use super::empty_clip_box::method_before;
use super::empty_maximum::plain;
use super::flow::{Callable, Source, Span, binder, callables, closure_around, is_method, path_start, receiver, unborrowed, whole_call};
use super::hand_caption::trimmed;
use super::loops::{is_word, loops, shipped};
use super::name_scopes::binders;
use super::random_source::captured;
use super::reach::param_spans;
use super::shared_version::{Import, follows_dot, full_path, named};
use super::thread_spawn::parameter_list;
use super::{
    File, Hit, Rule, annotation_start, arm_end, block_tail, clock_conditional_body, closure_body_start, closure_params_end, conditional_let,
    contains, crate_of, enclosing_open, ident_char, in_opposite_if_branch, in_sibling_arm, is_ident, is_test_file, let_body, let_pattern_end,
    macro_calls, mask, matching, name_at, norm, norm_words, parallel, skip_ws, split_args, statement_end, tuple_elements, words,
};

/// How many expressions one call is followed through.
const STEPS: usize = 64;

/// How deep a type is read, with the `type` items that it names.
const DEPTH: usize = 8;

/// The methods that copy the pixels and have an `into_*` twin.
const COPIES: [&str; 10] =
    ["to_luma16", "to_luma8", "to_luma_alpha16", "to_luma_alpha8", "to_rgb16", "to_rgb32f", "to_rgb8", "to_rgba16", "to_rgba32f", "to_rgba8"];

/// The methods that read the size or the color type.
const READS: [&str; 4] = ["color", "dimensions", "height", "width"];

/// The methods that make another image of one. No other type of the workspace has a method with such a name.
const MAKES: [&str; 9] = ["crop_imm", "fliph", "flipv", "resize_exact", "resize_to_fill", "rotate180", "rotate270", "rotate90", "thumbnail_exact"];

/// The methods that make another image of one, with names that other types can have for their own methods.
const CHANGES: [&str; 12] = [
    "adjust_contrast",
    "blur",
    "blur_advanced",
    "brighten",
    "crop",
    "fast_blur",
    "filter3x3",
    "grayscale",
    "huerotate",
    "resize",
    "thumbnail",
    "unsharpen",
];

/// The functions of the `image` crate that read a file.
const DECODERS: [&str; 4] = ["load", "load_from_memory", "load_from_memory_with_format", "open"];

/// The methods of an `Option` or a `Result` that keep the value in it.
const KEEPS: [&str; 12] =
    ["context", "filter", "inspect", "inspect_err", "map_err", "ok", "ok_or", "ok_or_else", "or", "or_else", "transpose", "with_context"];

/// The methods that take the value out of it.
const OPENS: [&str; 6] = ["expect", "flatten", "unwrap", "unwrap_or", "unwrap_or_default", "unwrap_or_else"];

/// The methods that give the value in it to a closure.
const RUNS: [&str; 3] = ["and_then", "map", "map_or"];

/// What a value is, when it is an image or has one in it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Image,
    /// An image behind a reference, an `Arc` or an `Rc`.
    Shown,
    /// An `Option` or a `Result`.
    Maybe(Box<Kind>),
    Tuple(Vec<Option<Kind>>),
}

impl Kind {
    fn maybe(self) -> Self {
        Self::Maybe(Box::new(self))
    }

    /// The value in an `Option` or a `Result`.
    fn inside(self) -> Option<Self> {
        match self {
            Self::Maybe(kind) => Some(*kind),
            Self::Image | Self::Shown | Self::Tuple(_) => None,
        }
    }

    /// The same value behind a reference, an `Arc` or an `Rc`. A pattern gives references to its parts.
    fn shown(self) -> Self {
        match self {
            Self::Image | Self::Shown => Self::Shown,
            Self::Maybe(kind) => kind.shown().maybe(),
            Self::Tuple(kinds) => Self::Tuple(kinds.into_iter().map(|kind| kind.map(Self::shown)).collect()),
        }
    }

    /// The kind of a type that is written as [`norm_words`] gives it. `aliases` are the `type` items of its file.
    fn of_type(ty: &str, aliases: &[(String, String)], depth: usize) -> Option<Self> {
        let depth = depth.checked_sub(1)?;
        if let Some(ty) = ty.strip_prefix('&') {
            // `&'a mut DynamicImage`.
            let ty = ty.strip_prefix('\'').map_or(ty, |rest| rest.trim_start_matches(ident_char).trim_start());
            let ty = ty.strip_prefix("mut").filter(|rest| !rest.starts_with(ident_char)).map_or(ty, str::trim_start);
            return Self::of_type(ty, aliases, depth).map(Self::shown);
        }
        let parts = |list: &str| -> Vec<Option<Self>> {
            let spans = param_spans(list.as_bytes(), (0, list.len()));
            spans.into_iter().map(|(from, to)| Self::of_type(&list[from..to], aliases, depth)).collect()
        };
        if let Some(list) = ty.strip_prefix('(').and_then(|ty| ty.strip_suffix(')')) {
            let parts = parts(list);
            return parts.iter().any(Option::is_some).then_some(Self::Tuple(parts));
        }
        let (path, list) = ty.split_once('<').map_or((ty, None), |(path, rest)| (path, rest.strip_suffix('>')));
        if !path.bytes().all(|c| is_ident(c) || c == b':') {
            return None;
        }
        let name = path.rsplit_once("::").map_or(path, |(_, name)| name);
        match list {
            None if name == "DynamicImage" => Some(Self::Image),
            None => aliases.iter().find(|(alias, _)| alias == path).and_then(|(_, ty)| Self::of_type(ty, aliases, depth)),
            Some(list) if matches!(name, "Arc" | "Rc") => Self::of_type(list, aliases, depth).map(Self::shown),
            Some(list) if name == "Option" || name.ends_with("Result") => parts(list).into_iter().next()?.map(Self::maybe),
            Some(_) => None,
        }
    }
}

/// The names of the `type` items in the masked code, each with its type as [`norm_words`] gives it.
fn aliases(m: &[u8]) -> Vec<(String, String)> {
    let item = |at: usize| {
        let (from, to) = name_at(m, at + "type".len());
        let equals = skip_ws(m, to);
        (from < to && m.get(equals) == Some(&b'=')).then(|| (norm(&m[from..to]), norm_words(&m[equals + 1..statement_end(m, equals)])))
    };
    words(m, b"type", 0, m.len()).into_iter().filter_map(item).collect()
}

/// The functions among `all` that are no methods, each with what it gives.
fn functions(m: &[u8], all: &[Callable], aliases: &[(String, String)]) -> Vec<(String, Option<Kind>)> {
    let given = |own: &Callable| {
        let (_, close) = parameter_list(m, own)?;
        let end = words(m, b"where", close, own.body.0).first().copied().unwrap_or(own.body.0);
        Kind::of_type(norm_words(&m[close + 1..end]).strip_prefix("->")?, aliases, DEPTH)
    };
    all.iter().filter(|own| own.scope.is_none() && !is_method(own)).map(|own| (own.name.clone(), given(own))).collect()
}

/// The functions of the workspace that have the name of one that gives an image: the file of each and what it gives.
#[derive(Default)]
pub struct Images(HashMap<String, Vec<(String, Option<Kind>)>>);

impl Images {
    /// Collects the functions of `files`, which are paths with their text.
    pub(super) fn of(files: &[(String, String)]) -> Self {
        let functions_where = |holds: &(dyn Fn(&str) -> bool + Sync)| {
            parallel::map(files, |(path, src)| {
                if is_test_file(path) || !holds(src) {
                    return vec![];
                }
                let m = mask(src);
                functions(&m, &callables(&m), &aliases(&m))
            })
        };
        let given = functions_where(&|src| src.contains("DynamicImage"));
        let names: HashSet<String> = given.into_iter().flatten().filter(|(_, kind)| kind.is_some()).map(|(name, _)| name).collect();
        // Another function of the name can be in a file without the type.
        let found = functions_where(&|src| can_declare(src, "fn", |name| names.contains(name)));
        let mut images = Self::default();
        for ((path, _), functions) in files.iter().zip(found) {
            for (name, kind) in functions.into_iter().filter(|(name, _)| names.contains(name)) {
                images.0.entry(name).or_default().push((path.clone(), kind));
            }
        }
        images
    }
}

/// Whether the source, which is not masked, can declare one of the names after the keyword. A comment can stand in front
/// of a name.
pub(super) fn can_declare(src: &str, keyword: &str, is_one: impl Fn(&str) -> bool) -> bool {
    let b = src.as_bytes();
    words(b, keyword.as_bytes(), 0, b.len()).into_iter().any(|at| {
        let (from, to) = name_at(b, at + keyword.len());
        b.get(from) == Some(&b'/') || src.get(from..to).is_some_and(&is_one)
    })
}

/// Whether the source has a call that the rule can report.
pub(super) fn converts(src: &[u8]) -> bool {
    contains(src, b".to_rgb") || contains(src, b".to_luma")
}

/// Whether the file can have the function whose path has these modules: `src/png.rs` and `src/png/mod.rs` for
/// `super::png`. A path that names no module of the crate can lead to each of its files, as after `use super::*;`.
fn is_in(path: &str, modules: &str) -> bool {
    let path = path.strip_suffix("/mod.rs").or_else(|| path.strip_suffix(".rs")).unwrap_or(path);
    let is_module = |name: &&str| !matches!(*name, "" | "crate" | "self" | "super") && !name.starts_with("vectorcraft_");
    modules.rsplit("::").filter(is_module).zip(path.rsplit('/')).all(|(name, part)| name == part)
}

/// The kind that all of them have.
fn agreed(kinds: &[Option<&Kind>]) -> Option<Kind> {
    let first = (*kinds.first()?)?;
    kinds.iter().all(|kind| *kind == Some(first)).then(|| first.clone())
}

/// What a file says about the functions that its code calls.
struct Paths<'a> {
    path: &'a str,
    m: &'a [u8],
    imports: Vec<Import>,
    aliases: Vec<(String, String)>,
    functions: Vec<(String, Option<Kind>)>,
    images: &'a Images,
}

impl Paths<'_> {
    /// What the function gives whose path ends with the name at the span. All functions that the path can lead to
    /// have to give the same.
    fn given_by(&self, name: Span) -> Option<Kind> {
        let path = full_path(self.m, &self.imports, name);
        let (modules, name) = path.rsplit_once("::").unwrap_or(("", path.as_str()));
        let (first, module) = (modules.split("::").next()?, modules.rsplit("::").next()?);
        if module == "DynamicImage" || modules == "image" {
            let reads = if modules == "image" { DECODERS.contains(&name) } else { name == "from_decoder" };
            return reads.then(|| Kind::Image.maybe());
        }
        let own: Vec<Option<&Kind>> = self.functions.iter().filter(|(of, _)| of == name).map(|(_, kind)| kind.as_ref()).collect();
        if matches!(modules, "" | "self" | "Self") && !own.is_empty() {
            return agreed(&own);
        }
        let of_workspace = first.strip_prefix("vectorcraft_").map(|name| format!("crates/{}", name.replace('_', "-")));
        let owner = of_workspace.unwrap_or_else(|| crate_of(self.path));
        let found = self.images.0.get(name)?.iter().filter(|(path, _)| crate_of(path) == owner && is_in(path, modules));
        agreed(&found.map(|(_, kind)| kind.as_ref()).collect::<Vec<_>>())
    }
}

/// The masked code of the outermost function around a call, with the functions and closures in it. Offsets count
/// from its `fn`.
struct Body<'a> {
    paths: &'a Paths<'a>,
    /// Where the `fn` is in the file.
    start: usize,
    m: &'a [u8],
    /// The source of the same code, which has the contents of its texts.
    src: &'a [u8],
    all: Vec<Callable>,
    /// How many more expressions are followed.
    steps: Cell<usize>,
}

impl Body<'_> {
    /// What the expression gives.
    fn kind(&self, (from, to): Span) -> Option<Kind> {
        self.steps.set(self.steps.get().checked_sub(1)?);
        let m = self.m;
        let (from, to) = block_tail(m, from, to);
        match &m[from..to] {
            [] => None,
            [b'&', ..] => self.kind(unborrowed(m, (from, to))).map(Kind::shown),
            [.., b'?'] => self.kind((from, to - 1))?.inside(),
            [.., b'}'] => self.branches((from, to)).into_iter().find_map(|branch| self.kind(branch)),
            [.., b')'] => self.call((from, to)),
            _ => self.local(plain(m, (from, to))?, from),
        }
    }

    /// What a call gives, or a tuple.
    fn call(&self, (from, to): Span) -> Option<Kind> {
        let m = self.m;
        let elements = tuple_elements(m, from, to);
        if !elements.is_empty() {
            let parts: Vec<Option<Kind>> = elements.into_iter().map(|element| self.kind(element)).collect();
            return parts.iter().any(Option::is_some).then_some(Kind::Tuple(parts));
        }
        let open = enclosing_open(m, to - 1).filter(|&open| from <= open)?;
        let arguments = split_args(m, open + 1, to - 1);
        if let Some((at, name)) = method_before(m, open) {
            let of = receiver(m, at);
            return if of.0 == from { self.method(name, of, &arguments) } else { None };
        }
        if let ("Some" | "Ok", [value]) = (norm(&m[from..open]).as_str(), arguments.as_slice()) {
            return self.kind(*value).map(Kind::maybe);
        }
        let (at, name) = whole_call(m, (from, to))?;
        self.given_by((at, at + name.len()))
    }

    /// What the function gives whose path ends with the name at the span. `None` for a local of that name.
    fn given_by(&self, (at, end): Span) -> Option<Kind> {
        let m = self.m;
        let name = std::str::from_utf8(&m[at..end]).ok()?;
        if path_start(m, at) == at && binder(m, &self.all, name, at).is_some() {
            return None;
        }
        self.paths.given_by((self.start + at, self.start + end))
    }

    /// What a method gives that is called on the value at the span `of`.
    fn method(&self, name: &str, of: Span, arguments: &[Span]) -> Option<Kind> {
        match name {
            _ if MAKES.contains(&name) => Some(Kind::Image),
            _ if CHANGES.contains(&name) => matches!(self.kind(of)?, Kind::Image | Kind::Shown).then_some(Kind::Image),
            _ if KEEPS.contains(&name) => self.kind(of).filter(|kind| matches!(kind, Kind::Maybe(_))),
            "as_ref" | "as_deref" | "as_mut" => self.kind(of).map(Kind::shown),
            _ if OPENS.contains(&name) => self.kind(of)?.inside(),
            "and_then" => self.given(arguments),
            "map_or" => self.given(arguments.get(1..)?),
            "map" => self.given(arguments).map(Kind::maybe),
            "decode" if arguments.is_empty() => self.is_reader(of).then(|| Kind::Image.maybe()),
            _ => None,
        }
    }

    /// What the only argument gives, which is a closure or the path of a function.
    fn given(&self, arguments: &[Span]) -> Option<Kind> {
        let [(from, to)] = *arguments else { return None };
        let m = self.m;
        let (mut from, to) = block_tail(m, from, to);
        if is_word(m, from, b"move") {
            from = skip_ws(m, from + "move".len());
        }
        if m.get(from) == Some(&b'|') {
            let close = closure_params_end(m, from, to)?;
            return self.kind((closure_body_start(m, close, to), to));
        }
        let at = to - m[from..to].iter().rev().take_while(|&&c| is_ident(c)).count();
        if path_start(m, at) != from {
            return None;
        }
        self.given_by((at, to))
    }

    /// Whether the value is an `ImageReader` of the `image` crate.
    fn is_reader(&self, span: Span) -> bool {
        let Some(steps) = self.steps.get().checked_sub(1) else { return false };
        self.steps.set(steps);
        let m = self.m;
        let (from, to) = trimmed(m, span);
        let bound = || plain(m, (from, to)).and_then(|name| binder(m, &self.all, name, from));
        !words(m, b"ImageReader", from, to).is_empty() || matches!(bound(), Some((_, Some(Source::Let(value)))) if self.is_reader(value))
    }

    /// What the local is at `pos`.
    fn local(&self, name: &str, pos: usize) -> Option<Kind> {
        let m = self.m;
        match binder(m, &self.all, name, pos)? {
            (at, Some(Source::Let(value))) => {
                let from = at + "let".len();
                self.kind(value).or_else(|| self.annotated((from, let_pattern_end(m, from))))
            }
            (_, Some(Source::Param(own, index))) => {
                let list = parameter_list(m, &self.all[own])?;
                self.annotated(*param_spans(m, list).get(index)?)
            }
            (at, None) => self.in_pattern(name, at),
        }
    }

    /// The kind of the type after the pattern of a parameter or a `let`.
    fn annotated(&self, (from, to): Span) -> Option<Kind> {
        let colon = annotation_start(self.m, from, to);
        Kind::of_type(&norm_words(self.m.get(colon + 1..to)?), &self.paths.aliases, DEPTH)
    }

    /// What a name is that the pattern at `at` binds: the `let`, the arm of a `match`, or the closure of a method.
    fn in_pattern(&self, name: &str, at: usize) -> Option<Kind> {
        let m = self.m;
        let binders = binders(m);
        let (pattern, of) = if m.get(at) == Some(&b'|') {
            let closure = binders.closures().iter().find(|closure| closure.open == at)?;
            let (method, _) = method_before(m, enclosing_open(m, at)?).filter(|(_, name)| RUNS.contains(name))?;
            ((at + 1, annotation_start(m, at + 1, closure.close)), self.kind(receiver(m, method))?.inside()?)
        } else if is_word(m, at, b"let") {
            let from = at + "let".len();
            let equals = let_pattern_end(m, from);
            if m.get(equals) != Some(&b'=') {
                return None;
            }
            let end = if conditional_let(m, at) {
                value_end(m, equals + 1, let_body(m, from)?.1, |i| m[i..].starts_with(b"&&"))
            } else {
                // `let Some(img) = decode(bytes) else { … };`, and not the `else` of an `if` in the value.
                let diverges = |i: usize| is_word(m, i, b"else") && !m[..i].trim_ascii_end().ends_with(b"}");
                value_end(m, equals + 1, m.len(), |i| m[i] == b';' || diverges(i))
            };
            ((from, annotation_start(m, from, equals)), self.kind((equals + 1, end))?)
        } else {
            let arm = binders.arms().iter().find(|arm| arm.start == at || arm.guard == at)?;
            ((arm.start, arm.guard), self.kind(match_value(m, arm)?)?)
        };
        part(m, name, pattern, &of)
    }

    /// The blocks of an `if` and its `else`, or the bodies of the arms of a `match`.
    fn branches(&self, (from, to): Span) -> Vec<Span> {
        let m = self.m;
        if is_word(m, from, b"match") {
            let own = |close: usize| close + 1 == to;
            let binders = binders(m);
            let arms = binders.arms().iter().filter(|arm| arm.owner.is_some_and(|(_, close)| own(close)));
            return arms.map(|arm| (arm.arrow + 2, arm.end)).collect();
        }
        let mut found = vec![];
        let mut at = from;
        while is_word(m, at, b"if") {
            let Some((open, close)) = clock_conditional_body(m, at, "if".len()) else { break };
            found.push((open, close + 1));
            let next = skip_ws(m, close + 1);
            if !is_word(m, next, b"else") {
                break;
            }
            at = skip_ws(m, next + "else".len());
        }
        if m.get(at) == Some(&b'{') {
            found.extend(matching(m, at).map(|close| (at, close + 1)));
        }
        found
    }

    /// Whether the call at `at` copies an image that is not needed afterward: with `true` when later code reads its
    /// size or its color type, and `None` when the code needs the image or has only a reference to it.
    fn copies(&self, at: usize) -> Option<bool> {
        let m = self.m;
        let of = receiver(m, at);
        if self.kind(of)? != Kind::Image {
            return None;
        }
        let (from, to) = block_tail(m, of.0, of.1);
        // An image without a name ends with the statement.
        let Some(name) = plain(m, (from, to)) else { return Some(false) };
        let (made, _) = binder(m, &self.all, name, from)?;
        // In a guard, a name of the pattern is a reference. A guard that was false runs again for the next alternative.
        if guards(m, at).into_iter().any(|guard| made <= guard) {
            return None;
        }
        let mut closures = successors(closure_around(m, &self.all, at), |(span, _)| closure_around(m, &self.all, span.0));
        if loops(m).iter().any(|of| of.start > made && of.repeats(at)) || closures.any(|((start, _), _)| start > made) {
            return None;
        }
        if self.is_borrowed(name, made, at) {
            return None;
        }
        // Nothing runs after the value of a `return`.
        let end = words(m, b"return", 0, at).into_iter().map(|from| arm_end(m, from)).filter(|&end| at < end).min().unwrap_or(m.len());
        let binders = binders(m);
        let is_later = |&later: &usize| {
            !follows_dot(m, later)
                && !binders.let_declares(name.as_bytes(), later)
                && binder(m, &self.all, name, later).is_some_and(|(own, _)| own == made)
                && !in_sibling_arm(m, made, at, later, false)
                && !in_opposite_if_branch(m, made, at, later, false)
        };
        let places = words(m, name.as_bytes(), at, end).into_iter().chain(self.in_texts(name, at).into_iter().filter(|&place| place < end));
        let later: Vec<usize> = places.filter(is_later).collect();
        let only_reads = later.iter().all(|&later| {
            let method = m[later + name.len()..].trim_ascii_start().strip_prefix(b".");
            method.is_some_and(|method| READS.iter().any(|read| is_word(method.trim_ascii_start(), 0, read.as_bytes())))
        });
        only_reads.then_some(!later.is_empty())
    }

    /// Where the format texts have the name in braces, in the macro calls that end after `at`. One of them can be around
    /// `at`: its text has a reference to the value while the macro computes the other arguments.
    fn in_texts(&self, name: &str, at: usize) -> Vec<usize> {
        let m = self.m;
        let calls = macro_calls(m, 0, m.len()).into_iter().filter(|call| call.args.last().is_some_and(|&(_, end)| at < end));
        let texts = calls.flat_map(|call| (0..call.args.len()).flat_map(|i| captured(self.src, m, &call.args[i..])).collect::<Vec<_>>());
        texts.filter(|&(_, used)| used == name.as_bytes()).map(|(place, _)| place).collect()
    }

    /// Whether a call, a tuple, a list or a struct around the code at `at` already has a reference to the image: in an
    /// earlier part, or as the value that the method is called on. `made` is where the name of the image is bound.
    fn is_borrowed(&self, name: &str, made: usize, at: usize) -> bool {
        let m = self.m;
        let is_own = |place: usize| binder(m, &self.all, name, place).is_some_and(|(of, _)| of == made);
        successors(enclosing_open(m, at), |&open| enclosing_open(m, open)).take_while(|&open| open > made).any(|open| {
            let of = method_before(m, open).map(|(method, _)| receiver(m, method));
            let parts = split_args(m, open + 1, matching(m, open).unwrap_or(at));
            let before = parts.into_iter().take_while(|&(_, to)| to < at);
            before.chain(of).any(|part| reference(m, name, part).is_some_and(is_own))
        })
    }
}

/// Where the name is in an expression that is a reference to it or has one: `&mine`, `Some(&mine)`, `[&mine]` or
/// `Row { image: &mine }`. The result of a function can be another value, so its arguments do not count.
fn reference(m: &[u8], name: &str, (from, to): Span) -> Option<usize> {
    let colon = annotation_start(m, from, to);
    let (from, to) = unborrowed(m, (if colon < to { colon + 1 } else { from }, to));
    if plain(m, (from, to)) == Some(name) {
        return Some(from);
    }
    let open = from + m[from..to].iter().position(|&c| matches!(c, b'(' | b'[' | b'{'))?;
    let path = norm(&m[from..open]);
    let is_function = path.rsplit(':').next().is_some_and(|last| last.starts_with(|c: char| c.is_ascii_lowercase()));
    if is_function || !path.bytes().all(|c| is_ident(c) || c == b':') || matching(m, open) != Some(to - 1) {
        return None;
    }
    split_args(m, open + 1, to - 1).into_iter().find_map(|part| reference(m, name, part))
}

/// The `if` of each guard around the code at `at`, in a match arm or in a `matches!`.
fn guards(m: &[u8], at: usize) -> Vec<usize> {
    let binders = binders(m);
    let arms = binders.arms().iter().map(|arm| (arm.guard, arm.arrow));
    let tests = macro_calls(m, 0, m.len()).into_iter().filter(|call| call.name == "matches").filter_map(|call| {
        let (from, to) = *call.args.get(1)?;
        words(m, b"if", from, to).first().map(|&guard| (guard, to))
    });
    arms.chain(tests).filter(|&(guard, end)| guard < at && at < end).map(|(guard, _)| guard).collect()
}

/// What the pattern at the span gives the name, of a value of the kind.
fn part(m: &[u8], name: &str, span: Span, of: &Kind) -> Option<Kind> {
    let (from, to) = trimmed(m, span);
    let pattern = &m[from..to];
    if pattern.strip_prefix(b"mut ").unwrap_or(pattern).trim_ascii_start() == name.as_bytes() {
        return Some(of.clone());
    }
    match of {
        Kind::Image | Kind::Shown => None,
        Kind::Tuple(kinds) => {
            let elements = tuple_elements(m, from, to);
            let count = elements.len();
            let rest = elements.iter().position(|&(from, to)| m[from..to].trim_ascii() == b"..").unwrap_or(count);
            elements.into_iter().enumerate().find_map(|(i, element)| {
                // What stands after a `..` counts from the end.
                let of = if i < rest { i } else { (kinds.len() + i).checked_sub(count)? };
                part(m, name, element, kinds.get(of)?.as_ref()?)
            })
        }
        Kind::Maybe(kind) => {
            let open = ["Some", "Ok"].into_iter().find(|word| is_word(m, from, word.as_bytes())).map(|word| skip_ws(m, from + word.len()))?;
            if m.get(open) != Some(&b'(') || matching(m, open)? + 1 != to {
                return None;
            }
            part(m, name, (open + 1, to - 1), kind)
        }
    }
}

pub(super) fn hits(file: &File, module_cfgs: &[String], images: &Images) -> Vec<Hit> {
    if !converts(file.src) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let all = callables(&m);
    let aliases = aliases(&m);
    let functions = functions(&m, &all, &aliases);
    let paths = Paths { path: file.path, m: &m, imports: named(&m), aliases, functions, images };
    let mut hits = vec![];
    for name in COPIES {
        for at in words(&m, name.as_bytes(), 0, m.len()).into_iter().filter(|&at| follows_dot(&m, at)) {
            let around = all.iter().map(|of| of.span).filter(|&(from, to)| from <= at && at <= to).min();
            let Some((start, end)) = around else { continue };
            let text = &m[start..=end];
            let body = Body { paths: &paths, start, m: text, src: &file.src[start..=end], all: callables(text), steps: Cell::new(STEPS) };
            let Some(reads) = body.copies(at - start) else { continue };
            let what = if reads { "of which later code reads only the size or the color type" } else { "that no later code uses" };
            hits.push(file.hit(at, Rule::CopiedImage, "", format!("`{name}` copies an image {what}")));
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::super::moved_code::tests::since;
    use super::super::{Ctx, finish, lint_file, touches};
    use super::{Hit, Images};

    const FILE: &str = "crates/x/src/place.rs";

    /// Files with functions that give an image, and with others of the same names.
    const WORKSPACE: [(&str, &str); 6] = [
        (
            "crates/doc/src/decode.rs",
            "pub type DecodedImage = (image::DynamicImage, Option<Vec<u8>>);\n\npub fn decode_within(bytes: &[u8], limits: &Limits) -> Result<Option<DecodedImage>, DecodeError> {\n    read(bytes, limits)\n}\n",
        ),
        ("crates/x/src/scale.rs", "pub(crate) fn fitted(img: DynamicImage, w: u32, h: u32) -> DynamicImage {\n    scaled(img, w, h)\n}\n"),
        ("crates/x/src/png/mod.rs", "pub fn read<R>(from: R) -> io::Result<DynamicImage>\nwhere\n    R: Read,\n{\n    open(from)\n}\n"),
        ("crates/x/src/fonts.rs", "pub fn /* the font */ read(from: File) -> io::Result<Font> {\n    Font::open(from)\n}\n"),
        ("crates/x/src/page.rs", "pub fn shown(page: &Page) -> DynamicImage {\n    page.image.clone()\n}\n"),
        ("crates/x/src/cache.rs", "pub fn shown(page: &Page) -> &DynamicImage {\n    &page.image\n}\n"),
    ];

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        let files: Vec<_> = WORKSPACE.into_iter().chain([(path, src)]).map(|(path, src)| (path.to_owned(), src.to_owned())).collect();
        let ctx = Ctx { images: Images::of(&files), ..Ctx::default() };
        lint_file(path, src, &ctx).into_iter().filter(|h| h.rule.id() == "copied-image").collect()
    }

    /// A function with the body, whose first line is line 4 of the file.
    fn function(body: &str) -> String {
        format!(
            "use image::{{DynamicImage, ImageReader}};\n\nfn place(bytes: &[u8], mine: DynamicImage, shown: &DynamicImage, shared: Arc<DynamicImage>) -> Option<Pixels> {{\n{body}\n}}\n"
        )
    }

    /// The lines of the body with a hit, from 1.
    fn lines(body: &str) -> Vec<usize> {
        hits_in(FILE, &function(body)).iter().map(|h| h.line - 3).collect()
    }

    #[test]
    fn an_image_that_no_later_code_uses_is_reported() {
        for (body, found) in [
            // A decoder of the image crate.
            ("    Some(image::load_from_memory_with_format(bytes, format).ok()?.to_rgba8())", vec![1]),
            ("    let img = image::load_from_memory(bytes).map_err(broken)?;\n    keep(img.to_luma16())", vec![2]),
            (
                "    let mut reader = ImageReader::new(Cursor::new(bytes));\n    reader.limits(limits);\n    keep(reader.decode().ok()?.to_rgb8())",
                vec![3],
            ),
            ("    let img = DynamicImage::from_decoder(decoder).unwrap_or_default();\n    keep(img.to_rgba32f())", vec![2]),
            // A parameter, and another image that is made of one.
            ("    keep(mine.to_rgba8())", vec![1]),
            ("    keep(shown.thumbnail(w, h).to_luma_alpha8())", vec![1]),
            ("    keep(shared.resize(w, h, filter).to_rgba8())", vec![1]),
            ("    keep(shown.grayscale().to_luma8())", vec![1]),
            ("    keep(mine.blur(2.0).to_rgba8())", vec![1]),
            ("    let img: Rc<DynamicImage> = page.into();\n    keep(img.resize(w, h, filter).to_rgba8(), img)", vec![2]),
            ("    keep(image::open(path).ok().map_or(mine, |img| img.rotate90()).to_rgba8())", vec![1]),
            ("    let view = &mine;\n    keep(view.resize(w, h, filter).to_rgba8(), view)", vec![2]),
            ("    match shown {\n        _ if small => None,\n        other => keep(other.thumbnail(w, h).to_rgba8()),\n    }", vec![3]),
            ("    match &image::open(path) {\n        Ok(img) => keep(img.thumbnail(w, h).to_rgba8()),\n        _ => None,\n    }", vec![2]),
            ("    let img = image::open(path);\n    keep(img.as_ref().ok()?.thumbnail(w, h).to_rgba8(), &img)", vec![2]),
            (
                "    let pair: &'a mut (DynamicImage, Name) = page.pair();\n    let (img, _) = pair;\n    keep(img.thumbnail(w, h).to_rgba8())",
                vec![3],
            ),
            // A method that only an image has.
            ("    let img = page.decoded(blob)?;\n    keep(img.crop_imm(0, y, w, h).to_rgba8())", vec![2]),
            ("    keep(page.image.rotate90().to_rgba8())", vec![1]),
            // A name with a type, and one that gets another value.
            ("    let img: DynamicImage = page.into();\n    keep(img.to_rgba8())", vec![2]),
            ("    let mut img = image::open(path).ok()?;\n    if turned {\n        img = img.rotate90();\n    }\n    keep(img.to_rgba8())", vec![5]),
            // Another image has the name afterward.
            ("    let pixels = mine.to_rgb16();\n    let mine = image::open(path).ok()?;\n    keep(pixels, &mine)", vec![1]),
            ("    let pixels = mine.to_rgb16();\n    if let Ok(mine) = image::open(path) {\n        show(&mine);\n    }\n    keep(pixels)", vec![1]),
            // A field of the name, and another value in a format text.
            ("    let pixels = mine.to_rgba8();\n    page.mine.show(pixels)", vec![1]),
            ("    let pixels = mine.to_rgba8();\n    let mine = name(path);\n    keep(pixels, format!(\"{mine}\"))", vec![1]),
            // A format text before the call, and a text that no macro formats.
            ("    log!(\"{mine:?}\");\n    keep(mine.to_rgba8())", vec![2]),
            ("    let pixels = mine.to_rgba8();\n    keep(pixels, \"{mine}\")", vec![1]),
            // A reference that is not needed anymore, one to another value, and an argument that gives another value.
            ("    show(&mine);\n    keep(mine.to_rgba8())", vec![2]),
            ("    keep(&other, mine.to_rgba8())", vec![1]),
            ("    keep(mine.width(), mine.to_rgba8())", vec![1]),
            ("    keep(size(&mine), mine.to_rgba8())", vec![1]),
            ("    keep(&mine.rotate90(), mine.to_rgba8())", vec![1]),
            ("    match space {\n        Space::Gray => View::Image(&mine),\n        _ => View::Pixels(mine.to_rgba8()),\n    }", vec![3]),
            // An image that the guard of an arm makes.
            (
                "    match space {\n        Space::Gray if { let img = image::open(path).ok()?; accepts(img.to_luma8()) } => None,\n        _ => keep(path),\n    }",
                vec![2],
            ),
            // Each branch has its own use.
            ("    if gray {\n        Some(mine.to_luma8().into_raw())\n    } else {\n        Some(mine.to_rgb8().into_raw())\n    }", vec![2, 4]),
            ("    match space {\n        Space::Gray => keep(mine.to_luma8()),\n        _ => keep(mine.to_rgb8()),\n    }", vec![2, 3]),
            ("    if gray {\n        keep(mine.to_luma8())\n    } else {\n        keep(format!(\"{mine:?}\"))\n    }", vec![2]),
            ("    if small {\n        return keep(mine.to_rgba8());\n    }\n    show(&mine)", vec![2]),
            (
                "    if small {\n        return match space {\n            Space::Gray => keep(mine.to_luma8()),\n            _ => keep(mine.to_rgb8()),\n        };\n    }\n    show(&mine)",
                vec![3, 4],
            ),
        ] {
            assert_eq!(lines(body), found, "{body}");
        }
    }

    #[test]
    fn an_image_is_followed_through_patterns_and_branches() {
        let decode = "vectorcraft_doc::decode::decode_within(bytes, &limits)";
        for (body, found) in [
            (format!("    let (img, _) = {decode}.map_err(failure)?.ok_or(\"no image\")?;\n    let img = img.to_rgba16();\n    keep(img)"), 2),
            (
                format!(
                    "    let (img, icc) = {decode}.ok()??;\n    let img = if icc.is_some() {{ converted(img, icc) }} else {{ img }};\n    keep(img.to_rgba8())"
                ),
                3,
            ),
            (
                format!(
                    "    let Some(img) = blob.and_then(|blob| {{\n        let (img, _) = {decode}.ok()??;\n        Some(img)\n    }}) else {{\n        return None;\n    }};\n    keep(img.to_rgba8())"
                ),
                7,
            ),
            (format!("    if let Ok(Some((mut img, _))) = {decode}\n        && wanted\n    {{\n        keep(img.to_rgba8());\n    }}"), 4),
            (format!("    match {decode} {{\n        Ok(Some((img, _))) if wanted => keep(img.to_rgba8()),\n        _ => None,\n    }}"), 2),
            (
                "    let img = match image::open(path) {\n        Ok(img) => img,\n        Err(_) => return None,\n    };\n    keep(img.to_rgba8())"
                    .into(),
                5,
            ),
            ("    let (img, name) = (image::open(path).ok()?, name(path));\n    keep(img.to_rgba8(), name)".into(), 2),
            ("    let (.., img) = (path, name(path), image::open(path).ok()?);\n    keep(img.to_rgba8())".into(), 2),
            ("    image::open(path).ok().map(|img| img.to_rgba8())".into(), 1),
            ("    let decode = |img: DynamicImage| img.to_rgba8();\n    decode(mine)".into(), 1),
        ] {
            assert_eq!(lines(&body), [found], "{body}");
        }
    }

    #[test]
    fn later_code_that_reads_the_size_or_the_color_type_can_read_it_before() {
        let note = |body: &str| hits_in(FILE, &function(body)).iter().map(|h| h.note.contains("size")).collect::<Vec<_>>();
        for (later, found) in [
            ("keep(pixels)", vec![false]),
            ("keep(pixels, mine.width(), mine.height())", vec![true]),
            ("keep(pixels, mine.dimensions())", vec![true]),
            ("keep(pixels, mine\n        .color()\n        .has_color())", vec![true]),
            // The rest needs the image.
            ("keep(pixels, mine.width(), mine.get_pixel(0, 0))", vec![]),
            ("keep(pixels, &mine)", vec![]),
            ("keep(pixels, mine)", vec![]),
        ] {
            assert_eq!(note(&format!("    let pixels = mine.to_rgba8();\n    {later}")), found, "{later}");
        }
    }

    #[test]
    fn an_image_that_the_code_still_needs_is_not_reported() {
        for body in [
            // The next pass, and the next call.
            "    for row in rows {\n        keep(row, mine.to_rgba8());\n    }",
            "    while let Some(row) = rows.next() {\n        keep(row, mine.to_rgba8());\n    }",
            "    rows.iter().map(|row| keep(row, mine.to_rgba8())).collect()",
            "    let pixels = || mine.to_rgba8();\n    keep(pixels(), pixels())",
            // The rest of a `return`, and the code after a `match` of which another arm returns.
            "    return keep(mine.to_rgba8(), &mine);",
            "    let pixels = match space {\n        Space::Gray => return None,\n        _ => mine.to_rgba8(),\n    };\n    keep(pixels, &mine)",
            // A format text: a later one, and that of the macro around the call.
            "    let pixels = mine.to_rgba8();\n    keep(pixels, format!(\"{mine:?}\"))",
            "    let pixels = mine.to_rgba8();\n    log!(pixels, \"{mine:?}\")",
            "    log!(\"{mine:?} {}\", mine.to_rgba8().len())",
            // A reference in an earlier part of the same call or value.
            "    keep(&mine, mine.to_rgba8())",
            "    keep(Some(&mine), mine.to_rgba8())",
            "    keep([&mine], count(mine.to_rgba8()))",
            "    keep(Row { image: &mine, pixels: mine.to_rgba8() })",
            "    let row = (&mine, mine.to_rgba8());\n    keep(row)",
            "    mine.compare(mine.to_rgba8())",
            "    log!(\"{:?} {}\", mine, mine.to_rgba8().len())",
            // A guard: a name of the pattern, and an image that each alternative of the pattern needs.
            "    match image::open(path) {\n        Ok(img) if accepts(img.to_rgba8()) => None,\n        _ => keep(path),\n    }",
            "    match space {\n        Space::Gray | Space::Mask if accepts(mine.to_luma8()) => None,\n        _ => keep(path),\n    }",
            "    let fits = matches!(space, Space::Gray | Space::Mask if accepts(mine.to_luma8()));\n    keep(fits)",
            // Only a reference.
            "    keep(shown.to_rgba8())",
            "    keep(shared.to_rgba8())",
            "    let img: Rc<DynamicImage> = page.into();\n    keep(img.to_rgba8())",
            "    let img = &mine;\n    keep(img.to_rgba8())",
            "    let Some(img) = &page.image else { return None };\n    keep(img.to_rgba8())",
            "    match &image::open(path) {\n        Ok(img) => keep(img.to_rgba8()),\n        _ => None,\n    }",
            "    let pair: &(DynamicImage, Name) = page.pair();\n    let (img, _) = pair;\n    keep(img.to_rgba8())",
            "    let img = image::open(path);\n    img.as_ref().ok().map(|img| img.to_rgba8())",
            "    let img = image::open(path);\n    keep(img.as_ref().ok()?.to_rgba8(), &img)",
            "    let img = image::open(path);\n    keep(img.as_ref().map_or(shown, |img| img).to_rgba8(), &img)",
            "    image::open(path).ok().inspect(|img| keep(img.to_rgba8()))",
            // A field, and a value of another type.
            "    keep(page.image.to_rgba8())",
            "    keep(page.thumbnail(8, 8).to_rgba8())",
            "    keep(page.image.resize(8, 8, filter).to_rgba8())",
            "    keep(page.blur(2.0).to_rgba8())",
            "    keep(Color::from_hex(name)?.to_rgba8(255))",
            "    keep(craft_image_codecs::open(bytes).ok()?.to_rgba8())",
            // The layout is known.
            "    keep(DynamicImage::ImageRgba8(pixels).to_rgb8())",
        ] {
            assert_eq!(lines(body), [0; 0], "{body}");
        }
    }

    #[test]
    fn a_path_leads_to_the_function_that_gives_the_image() {
        let call = |imports: &str, call: &str| format!("{imports}\n\nfn place(page: Page) -> Pixels {{\n    {call}.to_rgba8()\n}}\n");
        for (path, imports, value, found) in [
            (FILE, "use super::scale::fitted;", "fitted(page.image, 8, 8)", 1),
            (FILE, "use super::scale::fitted as small;", "small(page.image, 8, 8)", 1),
            (FILE, "use super::scale;", "scale::fitted(page.image, 8, 8)", 1),
            (FILE, "mod scale;", "scale::fitted(page.image, 8, 8)", 1),
            (FILE, "use super::*;", "fitted(page.image, 8, 8)", 1),
            (FILE, "use super::png;", "png::read(file).unwrap()", 1),
            ("crates/y/src/place.rs", "use vectorcraft_x::scale;", "scale::fitted(page.image, 8, 8)", 1),
            ("crates/y/src/place.rs", "use vectorcraft_x::fitted;", "fitted(page.image, 8, 8)", 1),
            // A crate without the function, and a crate outside the workspace.
            ("crates/y/src/place.rs", "use super::scale;", "scale::fitted(page.image, 8, 8)", 0),
            (FILE, "use vectorcraft_y::scale::fitted;", "fitted(page.image, 8, 8)", 0),
            (FILE, "use vectorcraft_y::scale;", "self::scale::fitted(page.image, 8, 8)", 0),
            (FILE, "use craft_ui::fitted;", "fitted(page.image, 8, 8)", 0),
            (FILE, "use craft_ui::scale;", "scale::fitted(page.image, 8, 8)", 0),
            // Two functions of a name: one gives the image, and the other one a reference to it or another type.
            (FILE, "use super::page;", "page::shown(&page)", 1),
            (FILE, "use super::cache;", "cache::shown(&page)", 0),
            (FILE, "use super::cache;", "cache::shown(&page).thumbnail(8, 8)", 1),
            (FILE, "use super::*;", "shown(&page)", 0),
            (FILE, "use super::*;", "read(file).unwrap()", 0),
            // The type of the file, and its function.
            (FILE, "type Shown = Option<DynamicImage>;\nfn shown(page: Page) -> Shown {\n    page.image\n}", "shown(page).unwrap()", 1),
            (FILE, "fn fitted(img: Image, w: u32, h: u32) -> Color {\n    img.average()\n}", "fitted(page.image, 8, 8)", 0),
            // A closure of the name.
            (FILE, "use super::scale::fitted;", "let fitted = |img: &Image| img.average();\n    fitted(&page.image)", 0),
            (FILE, "use super::scale::fitted;", "let fitted = |img: &Image| img.average();\n    Some(&page.image).map(fitted).unwrap()", 0),
        ] {
            let src = call(imports, value);
            assert_eq!(hits_in(path, &src).len(), found, "{path} {src}");
        }
        // A function of the type.
        let own =
            "use super::scale::fitted;\n\nimpl Page {\n    fn place(self) -> Pixels {\n        Self::fitted(self.image, 8, 8).to_rgba8()\n    }\n}\n";
        assert_eq!(hits_in(FILE, own), []);
        assert_eq!(hits_in(FILE, &own.replace("Self::", "")).len(), 1);
    }

    #[test]
    fn an_unchanged_call_counts_when_a_function_of_another_file_starts_to_give_the_image() {
        let scale = |ty: &str| format!("pub(crate) fn fitted(page: &Page) -> {ty} {{\n    page.fitted()\n}}\n");
        let (shared, own) = (scale("&DynamicImage"), scale("DynamicImage"));
        let call = "use super::scale::fitted;\n\nfn place(page: &Page) -> Pixels {\n    fitted(page).to_rgba8()\n}\n";
        let longer = format!("{call}\nfn name(page: &Page) -> &str {{\n    &page.name\n}}\n");
        let other = "crates/x/src/scale.rs";
        let counted = |before: &str| since(&[(other, before), (FILE, call)], &[(other, &own), (FILE, &longer)]);
        assert_eq!(counted(&shared), [(FILE.to_owned(), 4, "copied-image")], "the function gave a reference");
        assert_eq!(counted(&own), [], "the function gave the image before");
    }

    #[test]
    fn only_code_that_ships_is_read() {
        let src = function("    keep(mine.to_rgba8())");
        for path in ["xtask/src/icons.rs", "crates/x/src/tests.rs", "crates/x/tests/it/place.rs", "crates/x/examples/place.rs"] {
            assert_eq!(hits_in(path, &src), [], "{path}");
        }
        assert_eq!(hits_in(FILE, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
        let ctx = Ctx { module_cfgs: [(FILE.to_owned(), vec!["test".to_owned()])].into(), ..Ctx::default() };
        assert_eq!(lint_file(FILE, &src, &ctx), []);
    }

    #[test]
    fn the_hit_takes_a_reason() {
        let found = hits_in(FILE, &function("    keep(mine.to_rgba8())"));
        assert!(touches(&found[0], Some(&[4].into())) && !touches(&found[0], Some(&[3].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("copied-image") && failed.contains("into_rgba8"), "{failed}");
        let allowed =
            "    let view = View::of(&mine);\n    // test-lint: allow copied-image `view` borrows the image\n    keep(mine.to_rgba8(), view)";
        assert_eq!(lines(allowed), [0; 0]);
        assert_eq!(lines(&allowed.replace("test-lint", "lint")), [3]);
    }
}
