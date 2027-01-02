//! The `dropped-reply` rule: a command of the app that starts work in the background, or asks for a file, and
//! does not say so in its reply.
//!
//! `placing::spawn` and `background::queue` give `{"background": true}`, and a file dialog or a question gives
//! `{"pending": "fileDialog"}`. A command that answers `null` in its place tells a script that the work is done,
//! and the script reads the document before the files are there.
//!
//! The rule reads the code of the interface ([`reads`]) that ships. A function gives a reply when it returns a
//! `Value`, also in a `Result` or an `Option` ([`gives_reply`]). Its reply is a pending one when its body writes
//! such an object, or when it returns what another function with a pending reply gives, also through a local. What a
//! closure in it returns does not count, also when the function runs the closure at once.
//!
//! A call loses a pending reply with `.map(drop)`, `.map(|_| ())`, `.map(|_| Value::Null)`, `let _ =`,
//! `let _reply =`, `if let Err(e) = …` or as a statement of its own, also with a `?`. Every call in a function that gives no reply
//! loses it, unless the function names the key `pending` or `background`. The rule looks for these calls in the
//! functions that give a reply and write no pending one themselves, and follows them through the functions that lose
//! it. It reports the call in the function that gives the reply, and the call that loses the pending one. A function that
//! gives a reply and loses the pending one is reported itself, and the calls of it are not.
//!
//! It does not report a callback: a closure that the code gives to a function or keeps, such as what a button or a
//! file dialog runs later. It does not follow methods, such as `app.run(…)`, the functions in [`RUNNERS`], or a name
//! that can stand for a function without a pending reply.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::command_params::after;
use super::flow::{
    Callable, Source as Origin, Span, arguments, binding, block_expression, callables, closure_around, is_declared, is_method, is_unread_let,
    path_start, plain_let,
};
use super::loops::shipped;
use super::shared_process::{type_head, use_tree};
use super::{
    File, Hit, INTERFACE_HARNESS, Rule, angle_end, calls_at, contains, enclosing_open, is_ident, is_test_file, matching, name_at, norm, parallel,
    skip_ws, split_args, statement_end, statement_start, words,
};

/// The crates of the interface: where the code of each is, and its name in a path.
const CRATES: [(&str, &str); 2] = [("crates/ui-egui/src/", "vectorcraft_ui_egui"), ("crates/ui-dialogs/src/", "vectorcraft_ui_dialogs")];

/// The methods that run the closure they get at once. An iterator runs the closure of `map`, `filter_map` and the like when
/// the code goes through it, which counts as at once here.
const AT_ONCE: [&str; 9] = ["and_then", "filter_map", "find_map", "for_each", "map", "map_or", "map_or_else", "or_else", "unwrap_or_else"];

/// The closures that give something else in place of the reply they get.
const LOSING: [&str; 4] = ["drop", "|_|()", "|_|{}", "|_|Value::Null"];

/// The functions that run the menu item or the command whose id they get. Most of these start nothing.
const RUNNERS: [&str; 1] = ["invoke"];

/// The calls of each file that lose a pending reply, by the path of the file.
#[derive(Default)]
pub struct Replies(HashMap<String, Vec<Lost>>);

/// A call that loses a pending reply: where its name starts, its [`Call::spans`], and what the hit says.
struct Lost {
    at: usize,
    spans: Vec<Span>,
    note: String,
}

/// A file of the interface.
struct Source<'a> {
    path: &'a str,
    /// The name of its crate, of [`CRATES`].
    of: &'static str,
    /// The modules that lead to it: `panels` and `links` for `panels/links.rs`.
    module: Vec<&'a str>,
    src: &'a [u8],
    /// Its code that ships, masked.
    m: Vec<u8>,
    all: Vec<Callable>,
    /// The names that its `use` lines bring in.
    imports: Vec<Import>,
    /// For each of `all`, whether it gives a reply, and whether it writes a pending one.
    replies: Vec<(bool, bool)>,
}

impl Source<'_> {
    /// Whether the brace at `open` is the body of a function or a named closure, or in one.
    fn is_in_body(&self, open: usize) -> bool {
        self.all.iter().any(|c| c.body.0 <= open && open <= c.body.1)
    }
}

/// A name that a `use` brings in.
struct Import {
    /// The block with the `use`. `None` for the whole file.
    scope: Option<Span>,
    /// The name in this file: the one after an `as`, and `*` for all names of a module.
    name: String,
    /// The path that it stands for.
    path: Vec<String>,
}

/// A function of the interface.
struct Function {
    source: usize,
    /// Its index in [`Source::all`].
    own: usize,
    /// The block with it. `None` at the top level of the file.
    block: Option<Span>,
    /// Whether the block is in a function, so that no path leads to it.
    is_inner: bool,
    /// Whether it gives a reply ([`gives_reply`]).
    gives: bool,
    /// Whether it writes a pending reply ([`writes_pending`]), or for one that gives none, whether it names the key of one.
    tells: bool,
    calls: Vec<Call>,
}

/// A call of functions of the interface.
struct Call {
    at: usize,
    fate: Fate,
    /// First the call, with the code beside it that loses its value. For a call in an arm or a block, then the code
    /// that loses the value of the whole `match` or `if`, without its other arms.
    spans: Vec<Span>,
    /// The functions that the name can stand for.
    targets: Vec<usize>,
}

/// What becomes of the value of a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fate {
    /// The function returns it.
    Given,
    Lost,
    /// The code reads it or keeps it.
    Used,
}

/// Whether the rule reads the file.
pub(super) fn reads(path: &str) -> bool {
    CRATES.iter().any(|(start, _)| path.starts_with(start)) && path.ends_with(".rs") && !is_test_file(path) && !path.starts_with(INTERFACE_HARNESS)
}

pub(super) fn hits(file: &File, module_cfgs: &[String], replies: &Replies) -> Vec<Hit> {
    let Some(lost) = replies.0.get(file.path) else { return vec![] };
    if shipped(file, module_cfgs).is_none() {
        return vec![];
    }
    let hit = |lost: &Lost| {
        let mut hit = file.hit(lost.at, Rule::DroppedReply, "", lost.note.clone());
        let mut lines = lost.spans.iter().map(|&(from, to)| file.lines.of(from)..=file.lines.of(to.saturating_sub(1)));
        if let Some(own) = lines.next() {
            (hit.first, hit.last) = (hit.line.min(*own.start()), hit.line.max(*own.end()));
        }
        hit.gates = lines.flatten().collect();
        hit
    };
    lost.iter().map(hit).collect()
}

impl Replies {
    /// The calls in `files` that lose a pending reply. Files that the rule does not read are left out, and so are
    /// those that the predicates in `module_cfgs`, by the path of the file, keep to test builds.
    pub(super) fn of(files: &[(String, String)], module_cfgs: &HashMap<String, Vec<String>>) -> Replies {
        let inherited = |path: &String| module_cfgs.get(path).map_or(&[][..], Vec::as_slice);
        let sources: Vec<Source> = parallel::map(files, |(path, src)| source(path, src, inherited(path))).into_iter().flatten().collect();
        let mut functions = vec![];
        for (index, source) in sources.iter().enumerate() {
            for (own, callable) in source.all.iter().enumerate().filter(|(_, c)| c.scope.is_none()) {
                let (gives, tells) = source.replies[own];
                let block = block_around(&source.m, callable.span.0);
                let is_inner = block.is_some_and(|(open, _)| source.is_in_body(open));
                functions.push(Function { source: index, own, block, is_inner, gives, tells, calls: vec![] });
            }
        }
        let mut named: HashMap<&str, Vec<usize>> = HashMap::new();
        for (index, function) in functions.iter().enumerate() {
            let source = &sources[function.source];
            let callable = &source.all[function.own];
            // A function of an `impl` is called by its type, as in `Kit::pick(app)`, which the rule does not follow.
            let of_type = is_method(callable) || type_head(&source.m, callable.span.0).is_some();
            if !of_type && !RUNNERS.contains(&callable.name.as_str()) {
                named.entry(&callable.name).or_default().push(index);
            }
        }
        let places: Vec<usize> = (0..sources.len()).collect();
        let calls = parallel::map(&places, |&index| calls_in(&sources, &functions, &named, index));
        for (holder, call) in calls.into_iter().flatten() {
            functions[holder].calls.push(call);
        }
        lost_in(&sources, &functions)
    }
}

fn source<'a>(path: &'a str, src: &'a str, module_cfgs: &[String]) -> Option<Source<'a>> {
    if !reads(path) {
        return None;
    }
    let (_, of) = *CRATES.iter().find(|(start, _)| path.starts_with(start))?;
    let file = File::new(path, src);
    let m = shipped(&file, module_cfgs)?;
    let all = callables(&m);
    let imports = imports(&m);
    let reply = |c: &Callable| {
        let gives = c.scope.is_none() && gives_reply(&m, c);
        (gives, if gives { writes_pending(&file, &m, &all, c) } else { names_pending(&file, c) })
    };
    let replies = all.iter().map(reply).collect();
    let inside = path.split_once("/src/")?.1.strip_suffix(".rs")?;
    let mut module: Vec<&str> = inside.split('/').collect();
    if matches!(module.last(), Some(&("mod" | "lib"))) {
        module.pop();
    }
    Some(Source { path, of, module, src: src.as_bytes(), m, all, imports, replies })
}

/// Whether the function returns a `Value`, alone or in a `Result`, an `Option` or one of these in the other.
fn gives_reply(m: &[u8], function: &Callable) -> bool {
    let (_, name) = name_at(m, function.span.0 + "fn".len());
    let next = skip_ws(m, name);
    let list = if m.get(next) == Some(&b'<') { skip_ws(m, angle_end(m, next)) } else { next };
    let Some(close) = matching(m, list) else { return false };
    let end = function.body.0.max(close + 1);
    let end = words(m, b"where", close + 1, end).first().copied().unwrap_or(end);
    let returned = norm(&m[close + 1..end]).replace("serde_json::", "");
    ["->Value", "->Result<Value", "->Option<Value", "->Option<Result<Value", "->Result<Option<Value"]
        .iter()
        .any(|start| returned.strip_prefix(start).is_some_and(|rest| !rest.bytes().next().is_some_and(is_ident)))
}

/// Whether the function has the key of a pending reply in its body.
fn names_pending(file: &File, function: &Callable) -> bool {
    let body = &file.src[function.body.0..function.body.1];
    ["\"background\"", "\"pending\""].iter().any(|key| contains(body, key.as_bytes()))
}

/// Whether the function writes an object with `"background": true` or a `"pending"` that is not null or `false`. After other keys,
/// the `"pending"` is a text, `true` or a constant: a local there can be a number of waiting steps. An object in a callback
/// ([`in_callback`]) or in a function inside this one does not count.
fn writes_pending(file: &File, m: &[u8], all: &[Callable], function: &Callable) -> bool {
    if !names_pending(file, function) {
        return false;
    }
    let names_kind = |value: &str| {
        let last = value.rsplit("::").next().unwrap_or_default();
        let constant = last.starts_with(|c: char| c.is_ascii_uppercase()) && !last.bytes().any(|c| !is_ident(c) || c.is_ascii_lowercase());
        value == "true" || value.starts_with('"') || constant
    };
    let (from, to) = function.body;
    let in_inner = |at: usize| all.iter().any(|c| c.scope.is_none() && from < c.span.0 && c.span.0 < at && at < c.span.1 && c.span.1 < to);
    calls_at(m, from, to).into_iter().filter(|(_, name, _)| name == "json!").any(|(at, ..)| {
        if in_inner(at) || in_callback(m, all, at, function.body) {
            return false;
        }
        let Some(list) = m[at..to].iter().position(|&c| matches!(c, b'(' | b'[' | b'{')).map(|i| at + i) else { return false };
        let open = skip_ws(m, list + 1);
        let Some(close) = matching(m, open).filter(|_| m[open] == b'{') else { return false };
        split_args(m, open + 1, close).into_iter().enumerate().any(|(n, member)| {
            let member = file.src_norm(member);
            let pending = member.strip_prefix("\"pending\":").filter(|value| !matches!(*value, "null" | "false") && !value.ends_with("Value::Null"));
            member == "\"background\":true" || pending.is_some_and(|value| n == 0 || names_kind(value))
        })
    })
}

/// The calls in the file `index` of a name in `named`, each with the function that makes it. Calls in a
/// callback ([`in_callback`]) are left out, and so are those of a local or a parameter with the name ([`is_local`])
/// and those whose path is not read to its start ([`is_path_cut`]).
fn calls_in(sources: &[Source], functions: &[Function], named: &HashMap<&str, Vec<usize>>, index: usize) -> Vec<(usize, Call)> {
    let Source { src, m, all, imports, .. } = &sources[index];
    let own: Vec<usize> = (0..functions.len()).filter(|&i| functions[i].source == index).collect();
    let mut found = vec![];
    for (at, name, method) in calls_at(m, 0, m.len()) {
        if method || is_declared(m, at) || !named.contains_key(name.as_str()) && !imports.iter().any(|import| import.name == name) {
            continue;
        }
        let around = own.iter().copied().filter(|&i| {
            let (from, to) = all[functions[i].own].body;
            from < at && at < to
        });
        let Some(holder) = around.max_by_key(|&i| all[functions[i].own].body.0) else { continue };
        if is_path_cut(m, at) || is_local(m, all, at, &name) {
            continue;
        }
        let targets = targets(sources, functions, named, (index, at), &name);
        let body = all[functions[holder].own].body;
        if !targets.is_empty() && !in_callback(m, all, at, body) {
            let (fate, spans) = fate(src, m, all, at, body);
            found.push((holder, Call { at, fate, spans, targets }));
        }
    }
    found
}

/// Whether the call of `name` at `at`, without a path, runs what a local or a parameter holds.
fn is_local(m: &[u8], all: &[Callable], at: usize, name: &str) -> bool {
    path_start(m, at) == at && binding(m, all, name, at).is_some()
}

/// Whether the path of the call at `at` has a space or a comment in it, so that [`path_start`] does not read all of it.
fn is_path_cut(m: &[u8], at: usize) -> bool {
    let start = path_start(m, at);
    m[start..at].starts_with(b"::") || m[..start].trim_ascii_end().ends_with(b"::")
}

/// Which functions the call at `at` of the file `index` can run, following a function or module imported into scope.
fn targets(sources: &[Source], functions: &[Function], named: &HashMap<&str, Vec<usize>>, (index, at): (usize, usize), name: &str) -> Vec<usize> {
    let source = &sources[index];
    let Source { m, module, of, imports, .. } = source;
    let path = norm(&m[path_start(m, at)..at]);
    let mut parts: Vec<&str> = path.split("::").filter(|part| !part.is_empty()).chain([name]).collect();
    let same = |name: &str| named.get(name).map_or(&[][..], Vec::as_slice);
    // `self::pick` is a name of the module, and not one that a block of a function brings in.
    let selfs = usize::from(parts.len() > 1 && parts[0] == "self");
    let sees = |block: Option<Span>| block.is_none_or(|(from, to)| from < at && at < to && (selfs == 0 || !source.is_in_body(from)));
    let visible = |import: &&Import| sees(import.scope);
    let import = imports.iter().filter(visible).filter(|import| import.name == parts[selfs]).max_by_key(|import| import.scope);
    if parts.len() == selfs + 1 {
        // The name that the innermost block has comes first. Two functions in one block are told apart by a `cfg`.
        let block = |i: usize| functions[i].block;
        let mut own: Vec<usize> = same(name).iter().copied().filter(|&i| functions[i].source == index && sees(block(i))).collect();
        let nearest = own.iter().map(|&i| block(i)).max();
        own.retain(|&i| Some(block(i)) == nearest && import.is_none_or(|import| block(i) >= import.scope));
        if !own.is_empty() {
            return own;
        }
    }
    if let Some(import) = import {
        parts.splice(..=selfs, import.path.iter().map(String::as_str));
    }
    let Some((name, owners)) = parts.split_last() else { return vec![] };
    let same: Vec<usize> = same(name).iter().copied().filter(|&i| !functions[i].is_inner).collect();
    if same.is_empty() {
        return vec![];
    }
    let those = |home: &str, kinds: &[Fits]| nearest(sources, functions, &same, home, kinds);
    let named = CRATES.iter().find(|(_, name)| owners.first() == Some(name));
    let home = named.map_or(*of, |(_, name)| *name);
    let roots = owners.iter().take_while(|part| matches!(**part, "crate" | "self" | "super") || named.is_some_and(|(_, name)| *part == name)).count();
    let (root, owners) = owners.split_at(roots);
    let ups = root.iter().filter(|part| **part == "super").count();
    let above = &module[..module.len().saturating_sub(ups)];
    let relative = matches!(root.first(), Some(&("self" | "super"))) || root.is_empty() && import.is_none();
    let start = if relative { above } else { &[] };
    if let Some(owner) = owners.last() {
        let whole = [start, owners].concat();
        // `io::export_files` can be one of `io/export.rs` that `io.rs` exports.
        return those(
            home,
            &[
                &|source| source.module == whole,
                &|source| source.module.ends_with(owners),
                &|source| source.module.last().is_some_and(|last| if import.is_some() { owners.contains(last) } else { last == owner }),
                &|source| import.is_none() && source.module.contains(owner),
            ],
        );
    }
    if import.is_some() || !matches!(root, [] | ["self"]) {
        return those(home, &[&|source| source.module == start]);
    }
    let parent = &module[..module.len().saturating_sub(1)];
    let all_of_parent =
        imports.iter().filter(visible).any(|import| import.name == "*" && matches!(import.path.as_slice(), [root] if root == "super"));
    if all_of_parent { those(home, &[&|source| source.module == parent]) } else { vec![] }
}

/// Whether a function of the file can be the one that a path or an import names.
type Fits<'a> = &'a dyn Fn(&Source) -> bool;

/// The functions of `same` in a file that the first of `kinds` which holds for one fits. Those of the crate `home` come
/// before those of the other crate, whose functions a module of `home` can export.
fn nearest(sources: &[Source], functions: &[Function], same: &[usize], home: &str, kinds: &[Fits]) -> Vec<usize> {
    for at_home in [true, false] {
        for fits in kinds {
            let holds = |source: &Source| (source.of == home) == at_home && fits(source);
            let found: Vec<usize> = same.iter().copied().filter(|&i| holds(&sources[functions[i].source])).collect();
            if !found.is_empty() {
                return found;
            }
        }
    }
    vec![]
}

/// The innermost braces around `at`. `None` at the top level of the file.
fn block_around(m: &[u8], at: usize) -> Option<Span> {
    enclosing_open(m, at).and_then(|open| Some((open, matching(m, open)?)))
}

/// Each name introduced by a use tree and the block where it is visible.
fn imports(m: &[u8]) -> Vec<Import> {
    let mut imports = vec![];
    for at in words(m, b"use", 0, m.len()) {
        let from = skip_ws(m, at + "use".len());
        // `impl Trait + use<'a>` captures a lifetime.
        if m.get(from) == Some(&b'<') {
            continue;
        }
        let scope = block_around(m, at);
        let mut names = vec![];
        use_tree(m, (from, statement_end(m, from)), &[], &mut names);
        imports.extend(names.into_iter().map(|(name, path)| Import { scope, name, path }));
    }
    imports
}

/// Whether the code at `at` is in a closure inside `body` that something else runs later. A closure with a name that the
/// code calls is not one, nor is the argument of a method in [`AT_ONCE`].
fn in_callback(m: &[u8], all: &[Callable], mut at: usize, body: Span) -> bool {
    while let Some((span, own)) = closure_around(m, all, at).filter(|(span, _)| span.0 > body.0) {
        let runs = match own {
            Some(own) => {
                let (from, to) = all[own].scope.unwrap_or(body);
                calls_at(m, from, to).into_iter().any(|(_, name, method)| !method && name == all[own].name)
            }
            None => enclosing_open(m, span.0).is_some_and(|open| {
                let head = m[..open].trim_ascii_end();
                let name = head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count();
                head[..name].trim_ascii_end().ends_with(b".") && AT_ONCE.iter().any(|method| head[name..] == *method.as_bytes())
            }),
        };
        if !runs {
            return true;
        }
        at = span.0;
    }
    false
}

/// What becomes of the value of the call at `at` in a function with `body`, and its [`Call::spans`].
fn fate(src: &[u8], m: &[u8], all: &[Callable], at: usize, body: Span) -> (Fate, Vec<Span>) {
    let from = path_start(m, at);
    let Some(to) = after(m, at) else { return (Fate::Used, vec![(from, at)]) };
    match value_fate(src, m, all, (from, to), body) {
        (Fate::Lost, spans) => (Fate::Lost, spans),
        (fate, _) => (fate, vec![(from, code_end(m, to))]),
    }
}

/// The end of the code before `to`, without the space after it.
fn code_end(m: &[u8], to: usize) -> usize {
    m[..to].trim_ascii_end().len()
}

/// Whether the statement is a `let` whose value starts at `from`, and the function with `body` returns its local while that
/// still has the value: not after an assignment, and not another local of the same name.
fn is_returned_later(src: &[u8], m: &[u8], all: &[Callable], from: usize, body: Span) -> bool {
    let start = skip_ws(m, statement_start(m, 0, from));
    if !m[start..].starts_with(b"let ") {
        return false;
    }
    let Some((name, (_, stop))) = plain_let(m, start).filter(|(_, value)| value.0 == from) else { return false };
    let returns = |at: usize| value_fate(src, m, all, (at, skip_ws(m, at + name.len())), body).0 == Fate::Given;
    let holds_it = |at: usize| matches!(binding(m, all, &name, at), Some((_, Some(Origin::Let(value)))) if value.0 == from);
    words(m, name.as_bytes(), stop, body.1).into_iter().any(|at| !m[..at].trim_ascii_end().ends_with(b".") && returns(at) && holds_it(at))
}

/// What becomes of the value of the expression `from..to` in a function with `body`, after a `?` and the methods that only
/// change its error, and, when it is lost, the [`Call::spans`] of the expression. `to` is where the code after it starts.
fn value_fate(src: &[u8], m: &[u8], all: &[Callable], (mut from, mut to): Span, body: Span) -> (Fate, Vec<Span>) {
    let used = (Fate::Used, vec![]);
    loop {
        match m.get(to) {
            Some(b'?') => to = skip_ws(m, to + 1),
            Some(b'.') => {
                let (name, end) = name_at(m, to + 1);
                let next = after(m, name);
                match (&m[name..end], next) {
                    (b"map", Some(next)) if loses(m, name) => return (Fate::Lost, vec![(from, code_end(m, next))]),
                    (b"is_err" | b"is_ok" | b"err", Some(next)) => return (Fate::Lost, vec![(from, code_end(m, next))]),
                    (b"map_err" | b"inspect" | b"inspect_err" | b"ok" | b"unwrap_or_default", Some(next)) => to = next,
                    _ => return used,
                }
            }
            Some(b')') => {
                let Some(open) = enclosing_open(m, from).filter(|&open| m[open + 1..from].trim_ascii().is_empty()) else { return used };
                let name = path_start(m, open);
                match &m[name..open] {
                    b"Ok" | b"Some" | b"Result::Ok" | b"Option::Some" => (from, to) = (name, skip_ws(m, to + 1)),
                    b"drop" => return (Fate::Lost, vec![(name, to + 1)]),
                    _ => return used,
                }
            }
            _ => return at_end(src, m, all, (from, to), body),
        }
    }
}

/// Whether the `map` at `at` gives something else in place of what it gets.
fn loses(m: &[u8], at: usize) -> bool {
    let [(from, to)] = arguments(m, at)[..] else { return false };
    LOSING.contains(&norm(&m[from..to]).replace("serde_json::", "").as_str())
}

/// [`value_fate`] of an expression without a method or a bracket after it.
fn at_end(src: &[u8], m: &[u8], all: &[Callable], (from, to): Span, body: Span) -> (Fate, Vec<Span>) {
    let end = code_end(m, to);
    let with_statement = || vec![(skip_ws(m, statement_start(m, 0, from)), end)];
    let head = m[..from].trim_ascii_end();
    let after_word = |word: &[u8]| head.strip_suffix(word).is_some_and(|before| !before.last().is_some_and(|&c| is_ident(c)));
    // A closure gives its value to the code that runs it, also in `(|| { reply })()`.
    let returned = || {
        let in_closure = closure_around(m, all, from).is_some_and(|(span, _)| span.0 > body.0);
        (if in_closure { Fate::Used } else { Fate::Given }, vec![])
    };
    if after_word(b"return") {
        return returned();
    }
    let next = m.get(to);
    let starts = matches!(head.last(), None | Some(b';' | b'{' | b'}'));
    let value = head.strip_suffix(b"=").map(<[u8]>::trim_ascii_end);
    // The arm of a `match` can have no `,` after a block.
    let is_arm = head.ends_with(b"=>") && (matches!(next, Some(b',' | b'}')) || m[..end].ends_with(b"}"));
    match next {
        Some(b';') if starts => (Fate::Lost, vec![(from, end)]),
        Some(b'{') if value.is_some_and(takes_error) => (Fate::Lost, with_statement()),
        Some(b';') if is_returned_later(src, m, all, from, body) => (Fate::Given, vec![]),
        Some(b';') if value.is_some_and(|value| is_unread_let(src, m, all, value.len())) => (Fate::Lost, with_statement()),
        // The value of a block is that of the `if` or the `match` with the block.
        _ if is_arm || (starts && next == Some(&b'}')) => {
            let Some((open, close)) = around(m, from, body) else { return returned() };
            let (fate, outer) = value_fate(src, m, all, (open, skip_ws(m, close)), body);
            let mut spans = vec![(from, end)];
            if let [(start, stop), rest @ ..] = &outer[..] {
                // The code in front of the `match` and the code after its `}`.
                spans.extend([(*start, open + 1), (close - 1, *stop)]);
                spans.extend(rest);
            }
            (fate, spans)
        }
        _ => (Fate::Used, vec![]),
    }
}

/// The `if`, the `match` or the block whose braces are the innermost ones around `at`. `None` for the `body` of the
/// function and for a closure.
fn around(m: &[u8], at: usize, body: Span) -> Option<Span> {
    let open = enclosing_open(m, at).filter(|&open| open > body.0 && !is_closure_body(m, open))?;
    block_expression(m, open)
}

/// Whether the brace at `open` is the body of a closure: `|app| {` or `|app| -> Value {`.
fn is_closure_body(m: &[u8], open: usize) -> bool {
    let head = m[statement_start(m, 0, open)..open].trim_ascii_end();
    let params = head.windows(2).rposition(|pair| pair == b"->").map_or(head, |arrow| head[..arrow].trim_ascii_end());
    params.ends_with(b"|")
}

/// Whether the code ends with the pattern `Err(…)`.
fn takes_error(head: &[u8]) -> bool {
    let open = head.len().checked_sub(1).filter(|&close| head[close] == b')').and_then(|close| enclosing_open(head, close));
    open.is_some_and(|open| head[..open].ends_with(b"Err"))
}

/// The functions that `is` holds for, where it can ask whether it holds for others.
fn closure_of(functions: &[Function], is: impl Fn(&Function, &HashSet<usize>) -> bool) -> HashSet<usize> {
    let mut found = HashSet::new();
    loop {
        let more: Vec<usize> = (0..functions.len()).filter(|i| !found.contains(i) && is(&functions[*i], &found)).collect();
        if more.is_empty() {
            return found;
        }
        found.extend(more);
    }
}

/// The calls that lose a pending reply, in a function that gives another reply or below one.
fn lost_in(sources: &[Source], functions: &[Function]) -> Replies {
    let all_in = |call: &Call, set: &HashSet<usize>| call.targets.iter().all(|target| set.contains(target));
    let returns = |f: &Function, set: &HashSet<usize>| f.calls.iter().any(|c| c.fate == Fate::Given && all_in(c, set));
    let pending = closure_of(functions, |f, pending| f.gives && (f.tells || returns(f, pending)));
    let loses = |f: &Function, call: &Call| (call.fate == Fate::Lost || !f.gives) && all_in(call, &pending);
    let silent = closure_of(functions, |f, silent| !f.gives && !f.tells && f.calls.iter().any(|c| loses(f, c) || all_in(c, silent)));

    let name = |index: usize| sources[functions[index].source].all[functions[index].own].name.as_str();
    let mut found: BTreeMap<(usize, usize), Lost> = BTreeMap::new();
    let mut next: Vec<usize> = (0..functions.len()).filter(|&i| functions[i].gives && !functions[i].tells).collect();
    let mut seen: HashSet<usize> = next.iter().copied().collect();
    while let Some(index) = next.pop() {
        let function = &functions[index];
        for call in &function.calls {
            let target = name(call.targets[0]);
            if loses(function, call) {
                let note = format!("the reply of `{target}`, which says that work goes on or a question is open, is lost");
                found.insert((function.source, call.at), Lost { at: call.at, spans: call.spans.clone(), note });
            } else if all_in(call, &silent) {
                if function.gives {
                    let note = format!("`{}` does not say in its reply that `{target}` starts work or asks a question", name(index));
                    found.insert((function.source, call.at), Lost { at: call.at, spans: call.spans.clone(), note });
                }
                next.extend(call.targets.iter().copied().filter(|target| seen.insert(*target)));
            }
        }
    }
    let mut replies = Replies::default();
    for ((source, _), lost) in found {
        replies.0.entry(sources[source].path.to_owned()).or_default().push(lost);
    }
    replies
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::super::{Ctx, finish, lint_file, touches};
    use super::{Hit, Replies};

    const LINKS: &str = "crates/ui-egui/src/panels/links.rs";

    /// Where reads start, in a file of its own.
    const PLACING: (&str, &str) = (
        "crates/ui-egui/src/placing.rs",
        "pub(crate) fn spawn(app: &mut App, name: String) -> Result<Value, String> {\n    Ok(json!({ \"background\": true, \"status\": name }))\n}\n\
         pub(crate) fn again(app: &mut App) -> Result<Value, String> {\n    if app.busy { return spawn(app, \"b\".into()); }\n    spawn(app, \"a\".into())\n}\n\
         pub(crate) fn update(app: &mut App) -> Result<(), String> {\n    spawn(app, \"c\".into())?;\n    app.marked = true;\n    Ok(())\n}\n\
         pub(crate) fn pick(app: &mut App) -> Value {\n    json!({ \"pending\": \"fileDialog\" })\n}\n\
         pub(crate) fn check(app: &mut App) -> Result<Value, String> {\n    Ok(json!({ \"pending\": Value::Null }))\n}\n",
    );

    /// The hits in the file at `path` with the code `src`, beside [`PLACING`].
    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        hits_among(path, &[PLACING, (path, src)], &HashMap::new())
    }

    /// The hits in the file at `path`, one of `files`, whose modules have the predicates in `module_cfgs`.
    fn hits_among(path: &str, files: &[(&str, &str)], module_cfgs: &HashMap<String, Vec<String>>) -> Vec<Hit> {
        let files: Vec<(String, String)> = files.iter().map(|&(path, src)| (path.to_owned(), src.to_owned())).collect();
        let (_, src) = files.iter().find(|(other, _)| other == path).expect("the file");
        let ctx = Ctx { replies: Replies::of(&files, module_cfgs), ..Ctx::default() };
        lint_file(path, src, &ctx).into_iter().filter(|h| h.rule.id() == "dropped-reply").collect()
    }

    /// The lines with a hit in a command with `body`, whose first line is line 2.
    fn lines(body: &str) -> Vec<usize> {
        let src = format!("pub(crate) fn run(app: &mut App, id: &str) -> Option<Result<Value, String>> {{\n{body}\n}}\n");
        hits_in(LINKS, &src).iter().map(|h| h.line).collect()
    }

    #[test]
    fn a_command_that_loses_a_pending_reply_is_reported() {
        for body in [
            "    let done = crate::placing::spawn(app, name).map(drop);\n    Some(done.map(|()| Value::Null))",
            "    let done = crate::placing::again(app).map(drop);\n    Some(done.map(|()| Value::Null))",
            "    let done = crate::placing::spawn(app, name).map_err(shown).map(|_| ());\n    Some(done.map(|()| Value::Null))",
            "    Some(crate::placing::spawn(app, name).map(|_| Value::Null))",
            "    Some(crate::placing::spawn(app, name).map(|_| serde_json::Value::Null))",
            "    crate::placing::pick(app);\n    Some(Ok(Value::Null))",
            "    let _ = crate::placing::spawn(app, name);\n    Some(Ok(Value::Null))",
            "    _ = crate::placing::spawn(app, name);\n    Some(Ok(Value::Null))",
            "    let _reply = crate::placing::spawn(app, name)?;\n    Some(Ok(Value::Null))",
            "    let mut _reply = crate::placing::spawn(app, name);\n    Some(Ok(Value::Null))",
            "    let _reply: Value = crate::placing::spawn(app, name)?;\n    Some(Ok(Value::Null))",
            "    let mut _reply: Result<Value, String> = crate::placing::spawn(app, name);\n    Some(Ok(Value::Null))",
            "    let _: Value = crate::placing::spawn(app, name)?;\n    Some(Ok(Value::Null))",
            // No text here reads the local.
            "    let _reply = crate::placing::pick(app);\n    println!(\"{{_reply}}\");\n    note(\"{_reply}\");\n    None",
            "    let _reply = crate::placing::pick(app);\n    let _reply = 1;\n    println!(\"{_reply}\");\n    None",
            "    drop(crate::placing::spawn(app, name));\n    Some(Ok(Value::Null))",
            "    crate::placing::spawn(app, name).ok();\n    Some(Ok(Value::Null))",
            "    if let Err(e) = crate::placing::spawn(app, name) {\n        app.status(e);\n    }\n    Some(Ok(Value::Null))",
            "    let ran = crate::placing::spawn(app, name).is_ok();\n    Some(Ok(json!(ran)))",
            // The function that it calls loses the reply.
            "    let done = crate::placing::update(app);\n    Some(done.map(|()| Value::Null))",
            // A closure that runs at once.
            "    let done = Some(1).map(|_| crate::placing::update(app));\n    Some(Ok(Value::Null))",
        ] {
            assert_eq!(lines(body), [2], "{body}");
        }
        let called = "    let start = |app: &mut App| {\n        crate::placing::update(app)\n    };\n    Some(start(app).map(|()| Value::Null))";
        assert_eq!(lines(called), [3], "a closure that the command calls");
    }

    #[test]
    fn a_reply_that_is_given_or_read_and_a_callback_are_not_reported() {
        for body in [
            "    Some(crate::placing::spawn(app, name))",
            "    return Some(crate::placing::spawn(app, name));",
            "    match id {\n        \"a\" => Some(crate::placing::spawn(app, name)),\n        _ => None,\n    }",
            "    Some(Ok(crate::placing::pick(app)))",
            "    let reply = crate::placing::spawn(app, name);\n    Some(reply)",
            "    let _reply = crate::placing::spawn(app, name);\n    Some(_reply)",
            "    let mut _reply: Result<Value, String> = crate::placing::spawn(app, name);\n    note(&_reply);\n    None",
            // A text that a macro formats reads the local.
            "    let _reply: Value = crate::placing::pick(app);\n    println!(\"{_reply}\");\n    None",
            "    let _reply = crate::placing::pick(app);\n    log::info!(target: \"ui\", \"asked: {_reply:?}\");\n    None",
            "    Some(crate::placing::spawn(app, name).map(|reply| json!({ \"read\": reply })))",
            // It says so itself.
            "    let _ = crate::placing::spawn(app, name);\n    Some(Ok(json!({ \"background\": true })))",
            // What a dialog runs later.
            "    app.ask(move |app| crate::placing::update(app));\n    Some(Ok(Value::Null))",
            "    let then = move |app: &mut App| crate::placing::update(app);\n    app.ask(then);\n    Some(Ok(Value::Null))",
            // Nothing is pending, or nothing tells what the name stands for.
            "    let _ = crate::placing::check(app);\n    Some(Ok(Value::Null))",
            "    let _ = crate::other::spawn(app, name);\n    Some(Ok(Value::Null))",
            "    let _ = Kit::spawn(app, name);\n    Some(Ok(Value::Null))",
            "    let _ = app.spawn(name);\n    Some(Ok(Value::Null))",
            "    let _ = spawn(app, name);\n    Some(Ok(Value::Null))",
        ] {
            assert_eq!(lines(body), [0; 0], "{body}");
        }
    }

    /// `ui.links.update` goes through two functions of the panel to the one that starts the read.
    #[test]
    fn a_reply_lost_below_the_command_is_reported_at_both_ends() {
        let src = "fn act(app: &mut App) {\n    update(app);\n}\nfn update(app: &mut App) {\n    let done = crate::placing::spawn(app, name).map(drop);\n    say(app, done);\n}\n\
                   fn run(app: &mut App) -> Result<Value, String> {\n    act(app);\n    Ok(Value::Null)\n}\n";
        let found: Vec<(usize, String)> = hits_in(LINKS, src).into_iter().map(|h| (h.line, h.note)).collect();
        let notes = [
            (5, "the reply of `spawn`, which says that work goes on or a question is open, is lost"),
            (9, "`run` does not say in its reply that `act` starts work or asks a question"),
        ];
        assert_eq!(found, notes.map(|(line, note)| (line, note.to_owned())));
        let click = src.replace("-> Result<Value, String> {\n    act(app);\n    Ok(Value::Null)", "{\n    act(app);");
        assert_ne!(click, src);
        assert_eq!(hits_in(LINKS, &click), [], "a click has no reply");
    }

    /// `ui.links.relinkToFolder` gets its folder through a function that returns the reply of the file dialog by a local,
    /// and gives that reply to one that shows errors.
    #[test]
    fn a_reply_that_a_local_returns_is_followed() {
        let src = "fn ask(app: &mut App) -> Result<Value, String> {\n    let asked = crate::placing::pick(app);\n    if asked.is_null() { Err(NO_PICKER.into()) } else { Ok(asked) }\n}\n\
                   fn relink(app: &mut App) {\n    let asked = ask(app);\n    say_failure(app, asked);\n}\n\
                   fn run(app: &mut App) -> Value {\n    relink(app);\n    Value::Null\n}\n";
        let lines = |src: &str| hits_in(LINKS, src).iter().map(|h| h.line).collect::<Vec<_>>();
        assert_eq!(lines(src), [6, 10]);
        let optional = src.replace("fn ask(app: &mut App) -> Result<Value, String>", "fn ask(app: &mut App) -> Result<Option<Value>, String>");
        let optional = optional.replace("Ok(asked) }", "Ok(Some(asked)) }");
        assert_ne!(optional, src);
        assert_eq!(lines(&optional), [6, 10], "an optional reply");
        for (from, to) in [
            // The local is only read, so `ask` has no pending reply.
            ("else { Ok(asked) }", "else { Ok(json!(1)) }"),
            ("else { Ok(asked) }", "else { Ok(app.asked) }"),
            // The function looks at what is pending.
            ("say_failure(app, asked);", "app.waits = asked.is_ok_and(|r| r.get(\"pending\").is_some());"),
        ] {
            let other = src.replace(from, to);
            assert_ne!(other, src);
            assert_eq!(lines(&other), [0; 0], "{to}");
        }
    }

    /// `ask` gives a pending reply only when the local that it returns still has the reply.
    #[test]
    fn a_local_with_another_value_does_not_return_the_reply() {
        let lines = |body: &str| {
            let src = format!(
                "fn ask(app: &mut App) -> Value {{\n    {body}\n}}\nfn run(app: &mut App) -> Value {{\n    let _ = ask(app);\n    Value::Null\n}}\n"
            );
            hits_in(LINKS, &src).iter().map(|h| h.line).collect::<Vec<_>>()
        };
        for body in [
            "let reply = crate::placing::pick(app); reply",
            "let mut reply = crate::placing::pick(app); reply[\"path\"] = json!(1); reply",
            "let reply = crate::placing::pick(app); if app.busy { let reply = Value::Null; note(reply); } reply",
            "let reply = crate::placing::pick(app); if app.busy { return reply; } let reply = Value::Null; reply",
            "let reply = crate::placing::pick(app); app.ask(|| { 1 }); reply",
        ] {
            assert_eq!(lines(body), [5], "{body}");
        }
        for body in [
            // A closure returns the reply to the code that runs it, also when that is the function itself.
            "let reply = crate::placing::pick(app); let then = move || { reply }; app.ask(then); Value::Null",
            "let reply = crate::placing::pick(app); app.ask(move || { return reply; }); Value::Null",
            "let reply = crate::placing::pick(app); app.ask(move || -> Value { reply }); Value::Null",
            "let reply = crate::placing::pick(app); app.ask(move || { if app.busy { reply } else { Value::Null } }); Value::Null",
            "let reply = crate::placing::pick(app); let asked = (|| { reply })(); note(asked); Value::Null",
            "app.rows.iter().for_each(|row| { crate::placing::pick(app) }); Value::Null",
            "let reply = crate::placing::pick(app); let reply = Value::Null; reply",
            "let mut reply = crate::placing::pick(app); reply = Value::Null; reply",
            "let reply = crate::placing::pick(app); match app.last { Some(reply) => reply, None => Value::Null }",
        ] {
            assert_eq!(lines(body), [0; 0], "{body}");
        }
    }

    /// A local or a parameter with the name of a function of the file is what the call runs.
    #[test]
    fn a_call_of_a_local_is_not_one_of_the_function_with_its_name() {
        let lines = |params: &str, body: &str| {
            let src = format!(
                "fn pick(app: &mut App) -> Value {{\n    json!({{ \"pending\": \"fileDialog\" }})\n}}\nfn run({params}) -> Value {{\n    {body}\n    Value::Null\n}}\n"
            );
            hits_in(LINKS, &src).iter().map(|h| h.line).collect::<Vec<_>>()
        };
        let call = "let _ = pick(app);";
        assert_eq!(lines("app: &mut App", call), [5]);
        assert_eq!(lines("app: &mut App", "{ let pick = other; } let _ = pick(app);"), [5], "a local of another block");
        assert_eq!(lines("app: &mut App, pick: fn(&mut App) -> Value", "let _ = self::pick(app);"), [5], "a path leads to the function");
        assert_eq!(lines("app: &mut App, pick: fn(&mut App) -> Value", call), [0; 0], "a parameter");
        for local in ["let pick = |app: &mut App| Value::Null;", "let pick = other;", "let (pick, n) = pair;"] {
            assert_eq!(lines("app: &mut App", &format!("{local} {call}")), [0; 0], "{local}");
        }
        for path in ["other:: /* kept */ pick", "other :: pick", "other ::pick"] {
            assert_eq!(lines("app: &mut App", &format!("let _ = {path}(app);")), [0; 0], "{path}");
        }
    }

    /// The value of an arm or of a block is the value of the whole `match` or `if`.
    #[test]
    fn a_reply_in_an_arm_goes_where_the_match_goes() {
        let arm =
            "match id {\n        \"a\" => crate::placing::spawn(app, name),\n        \"b\" => { other(app) }\n        _ => Ok(Value::Null),\n    }";
        let block = arm.replace("crate::placing::spawn(app, name),", "{ crate::placing::spawn(app, name) }");
        let branch = "if id == \"a\" {\n        crate::placing::spawn(app, name)\n    } else {\n        Ok(Value::Null)\n    }";
        for value in [arm, &block, branch] {
            for lost in
                [format!("    let _ = {value};\n    None"), format!("    {value};\n    None"), format!("    let done = {value}.map(drop);\n    None")]
            {
                assert_eq!(lines(&lost), [3], "{lost}");
            }
            for given in [
                format!("    Option::Some({value})"),
                format!("    Some({value})"),
                format!("    return Some({value});"),
                format!("    let reply = {value};\n    Some(reply)"),
            ] {
                assert_eq!(lines(&given), [0; 0], "{given}");
            }
        }
        // A change that adds the `.map(drop)` after the `match` counts, and one in another arm does not.
        let src = format!("fn run(app: &mut App, id: &str) -> Option<Value> {{\n    let done = {arm}.map(drop);\n    None\n}}\n");
        let found = hits_in(LINKS, &src);
        let counts: Vec<usize> = (1..=8).filter(|line| touches(&found[0], Some(&[*line].into()))).collect();
        assert_eq!(counts, [2, 3, 6]);
        // `start` gives the reply of its arm, so the command that calls it loses one.
        let src = format!(
            "fn start(app: &mut App, id: &str) -> Result<Value, String> {{\n    {arm}\n}}\nfn run(app: &mut App) -> Value {{\n    let _ = start(app, \"a\");\n    Value::Null\n}}\n"
        );
        assert_eq!(hits_in(LINKS, &src).iter().map(|h| h.line).collect::<Vec<_>>(), [9]);
    }

    #[test]
    fn a_pending_reply_has_its_key_in_any_place() {
        let hits = |reply: &str| {
            let src = format!(
                "fn start(app: &mut App) -> Value {{\n    json!({reply})\n}}\nfn run(app: &mut App) -> Value {{\n    let _ = start(app);\n    Value::Null\n}}\n"
            );
            hits_in(LINKS, &src).len()
        };
        for reply in [
            "{ \"status\": name(1, 2), \"background\": true }",
            "{ \"path\": path, \"pending\": \"fileDialog\" }",
            "{ \"path\": path, \"pending\": confirm::KIND }",
            "{ \"pending\": kind }",
        ] {
            assert_eq!(hits(reply), 1, "{reply}");
        }
        for reply in [
            "{ \"status\": name, \"background\": false }",
            "{ \"path\": path, \"pending\": Value::Null }",
            "{ \"pending\": null }",
            "{ \"pending\": false }",
            "{ \"results\": results, \"pending\": pending }",
            "{ \"job\": { \"background\": true } }",
        ] {
            assert_eq!(hits(reply), 0, "{reply}");
        }
    }

    /// The object in a closure that runs later, or in a function of its own, is not the reply of the function around it.
    #[test]
    fn a_pending_object_in_a_callback_is_not_the_reply() {
        let lines = |signature: &str, body: &str| {
            let src = format!(
                "fn ask{signature} {{\n    {body}\n}}\nfn run<T>(app: &mut App) -> Value where T: Clone {{\n    let _ = ask(app);\n    Value::Null\n}}\n"
            );
            hits_in(LINKS, &src).iter().map(|h| h.line).collect::<Vec<_>>()
        };
        let (plain, bound) = ("(app: &mut App) -> Value", "<T>(app: &mut App) -> Result<Value, String>\nwhere T: Clone");
        let asked = "json!({ \"pending\": \"fileDialog\" })";
        assert_eq!(lines(plain, asked), [5]);
        assert_eq!(lines(bound, &format!("Ok({asked})")), [6], "a `where` after the type");
        assert_eq!(lines(plain, &format!("app.name.map(|name| {asked}).unwrap_or_default()")), [5], "a closure that runs at once");
        for body in [
            format!("keep(|| {asked}); Value::Null"),
            format!("app.ask(move |app| {{ note({asked}); }}); Value::Null"),
            format!("fn later() -> Value {{ {asked} }} app.ask(later); Value::Null"),
        ] {
            assert_eq!(lines(plain, &body), [0; 0], "{body}");
        }
        // Such an object does not say what the command did.
        let src =
            format!("fn run(app: &mut App) -> Value {{\n    app.ask(|| {asked});\n    let _ = crate::placing::pick(app);\n    Value::Null\n}}\n");
        assert_eq!(hits_in(LINKS, &src).iter().map(|h| h.line).collect::<Vec<_>>(), [3]);
    }

    /// Both crates have a `file_asks.rs` with an `ask`, and only the one of `ui-egui` gives a pending reply that the rule sees.
    #[test]
    fn a_path_leads_to_the_function_of_its_own_crate() {
        let pending = "pub fn ask(app: &mut App) -> Value {\n    json!({ \"pending\": \"fileDialog\" })\n}\n";
        let other = "pub fn ask(app: &mut App) -> Value {\n    app.ask()\n}\n";
        let (app, dialogs) = ("crates/ui-egui/src/file_asks.rs", "crates/ui-dialogs/src/file_asks.rs");
        let hits = |path: &str, head: &str, call: &str| {
            let src = format!("{head}fn run(app: &mut App) -> Value {{\n    let _ = {call}(app);\n    Value::Null\n}}\n");
            hits_among(path, &[(app, pending), (dialogs, other), (path, &src)], &HashMap::new()).len()
        };
        let (in_app, in_dialogs) = ("crates/ui-egui/src/rows.rs", "crates/ui-dialogs/src/rows.rs");
        assert_eq!(hits(in_app, "", "crate::file_asks::ask"), 1);
        assert_eq!(hits(in_app, "use crate::file_asks::ask;\n", "ask"), 1);
        assert_eq!(hits(in_app, "", "vectorcraft_ui_dialogs::file_asks::ask"), 0, "the other crate");
        assert_eq!(hits(in_app, "use vectorcraft_ui_dialogs::file_asks::ask;\n", "ask"), 0, "an import from the other crate");
        assert_eq!(hits(in_dialogs, "", "crate::file_asks::ask"), 0);
        // A longer path tells two modules with one name apart.
        let (first, second) = ("crates/ui-egui/src/dialogs/rows.rs", "crates/ui-egui/src/panels/rows.rs");
        let run = |module: &str| format!("fn run(app: &mut App) -> Value {{\n    let _ = crate::{module}::rows::ask(app);\n    Value::Null\n}}\n");
        for (module, count) in [("dialogs", 1), ("panels", 0)] {
            let src = run(module);
            let files = [(first, pending), (second, other), (LINKS, src.as_str())];
            assert_eq!(hits_among(LINKS, &files, &HashMap::new()).len(), count, "{module}");
            for import in ["ask", "{ask, cancel}"] {
                let src =
                    format!("use crate::{module}::rows::{import};\nfn run(app: &mut App) -> Value {{\n    let _ = ask(app);\n    Value::Null\n}}\n");
                let files = [(first, pending), (second, other), (LINKS, src.as_str())];
                assert_eq!(hits_among(LINKS, &files, &HashMap::new()).len(), count, "{import} from {module}");
            }
        }
        // The module around `rows` has an `ask` too.
        let src = "use crate::dialogs::rows::ask;\nfn run(app: &mut App) -> Value {\n    let _ = ask(app);\n    Value::Null\n}\n";
        let files = [(first, pending), ("crates/ui-egui/src/dialogs.rs", other), (LINKS, src)];
        assert_eq!(hits_among(LINKS, &files, &HashMap::new()).len(), 1);
        // `crate::file_asks` is the module at the root, and not `dialogs::file_asks`.
        let src = "fn run(app: &mut App) -> Value {\n    let _ = crate::file_asks::ask(app);\n    Value::Null\n}\n";
        let files = [(app, pending), ("crates/ui-egui/src/dialogs/file_asks.rs", other), (LINKS, src)];
        assert_eq!(hits_among(LINKS, &files, &HashMap::new()).len(), 1);
    }

    /// A file that only tests load has a function with the name of the one that starts the work.
    #[test]
    fn a_module_of_the_tests_does_not_hide_a_lost_reply() {
        let fixture = "crates/ui-egui/src/panels/placing.rs";
        let src = "fn run(app: &mut App) -> Value {\n    let _ = placing::spawn(app, name);\n    Value::Null\n}\n";
        let files = [PLACING, (fixture, "pub fn spawn(app: &mut App, name: String) -> Value {\n    Value::Null\n}\n"), (LINKS, src)];
        assert_eq!(hits_among(LINKS, &files, &HashMap::new()), [], "the name can stand for both");
        let only_tests = HashMap::from([(fixture.to_owned(), vec!["test".to_owned()])]);
        assert_eq!(hits_among(LINKS, &files, &only_tests).len(), 1);
    }

    #[test]
    fn a_grouped_import_resolves_the_path_of_the_called_function() {
        let pending = "pub fn ask(app: &mut App) -> Value { json!({ \"pending\": \"fileDialog\" }) }";
        let synchronous = "pub fn ask(app: &mut App) -> Value { Value::Null }";
        for (import, call, expected) in [
            ("use crate::dialogs::rows::{ask, cancel};", "ask", 1),
            ("use crate::{dialogs::{rows::{ask, cancel}}, panels::rows::other};", "ask", 1),
            ("use crate::{dialogs::rows::ask as choose, panels::{rows::{ask, refresh}}};", "ask", 0),
            ("use crate::{dialogs::rows::ask as choose, panels::{rows::{ask, refresh}}};", "choose", 1),
            ("use crate::dialogs::{rows, other};", "rows::ask", 1),
            ("use crate::panels::{rows, other};", "rows::ask", 0),
        ] {
            let src = format!("{import}\nfn run(app: &mut App) -> Value {{\n    let _ = {call}(app);\n    Value::Null\n}}");
            let files = [("crates/ui-egui/src/dialogs/rows.rs", pending), ("crates/ui-egui/src/panels/rows.rs", synchronous), (LINKS, src.as_str())];
            assert_eq!(hits_among(LINKS, &files, &HashMap::new()).len(), expected, "{import} {call}");
        }
    }

    /// `invoke` runs the menu item it is given, and most of them start nothing.
    #[test]
    fn a_function_that_runs_any_menu_item_is_not_followed() {
        let src = |runner: &str| {
            format!(
                "fn {runner}(app: &mut App, id: &str) {{\n    let _ = crate::placing::spawn(app, name);\n}}\n\
                 fn run(app: &mut App) -> Value {{\n    {runner}(app, \"object.move\");\n    json!({{ \"dialog\": \"move\" }})\n}}\n"
            )
        };
        assert_eq!(hits_in(LINKS, &src("invoke")), []);
        assert_eq!(hits_in(LINKS, &src("start")).iter().map(|h| h.line).collect::<Vec<_>>(), [2, 5]);
    }

    /// Two functions that call each other do not keep the search going.
    #[test]
    fn functions_that_call_each_other_are_read_once() {
        let src = "fn a(app: &mut App) {\n    b(app);\n}\nfn b(app: &mut App) {\n    a(app);\n    let _ = crate::placing::spawn(app, name);\n}\n\
                   fn run(app: &mut App) -> Value {\n    a(app);\n    Value::Null\n}\n";
        assert_eq!(hits_in(LINKS, src).iter().map(|h| h.line).collect::<Vec<_>>(), [6, 9]);
    }

    #[test]
    fn a_name_without_a_path_leads_to_its_file_or_its_import() {
        let run = "fn run(app: &mut App) -> Value {\n    let _ = spawn(app, name);\n    Value::Null\n}\n";
        let hits = |head: &str| hits_in(LINKS, &format!("{head}{run}")).len();
        assert_eq!(hits("use crate::placing::{pick, spawn};\n"), 1);
        assert_eq!(hits("use crate::worker::spawn;\n"), 0, "a function of another module");
        assert_eq!(hits("use crate::placing::spawn;\nfn spawn(app: &mut App, name: String) -> Value {\n    json!(1)\n}\n"), 0, "its own function");
        let child = hits_in("crates/ui-egui/src/placing/tools.rs", &format!("use super::*;\n{run}"));
        assert_eq!(child.len(), 1, "a name of the parent module");
        let parent = hits_in("crates/ui-egui/src/placing/tools.rs", &run.replace("spawn", "super::spawn"));
        assert_eq!(parent.len(), 1, "a path to the parent module");
    }

    /// A `use` or a function in a block comes before one around it, and `self::` leaves out those in a function.
    #[test]
    fn the_innermost_import_or_function_of_a_name_is_called() {
        let own = "fn pick(app: &mut App) -> Value { json!(1) }";
        let asks = "fn pick(app: &mut App) -> Value { json!({ \"pending\": \"fileDialog\" }) }";
        let other = format!("use crate::placing::pick;\nfn other() {{ {own} }}");
        for (head, body, expected) in [
            (own, "use crate::placing::pick; let _ = pick(app);", 1),
            (own, "use crate::placing::pick; let _ = self::pick(app);", 0),
            (own, "{ use crate::placing::pick; } let _ = pick(app);", 0),
            ("use crate::placing::pick;", "let _ = self::pick(app);", 1),
            ("use crate::placing::pick as choose;", "let _ = self::choose(app);", 1),
            ("use crate::placing;", "let _ = self::placing::pick(app);", 1),
            ("use crate::worker::pick;", "let _ = self::pick(app);", 0),
            ("use crate::placing::pick;", &format!("{own} let _ = pick(app);"), 0),
            ("use crate::placing::pick;", &format!("{own} let _ = self::pick(app);"), 1),
            (&other, "let _ = pick(app);", 1),
            // A function in another one, or of a type, is not the one that the name leads to.
            (&format!("{asks}\nfn other() {{ {own} }}"), "let _ = pick(app);", 1),
            (&format!("{asks}\nfn other() {{ {own} }}"), "let _ = self::pick(app);", 1),
            (&format!("{asks}\nimpl Kit {{ {own} }}"), "let _ = pick(app);", 1),
            (asks, &format!("{own} let _ = pick(app);"), 0),
            (own, &format!("{asks} let _ = pick(app);"), 1),
            // Two of one block, one of them for the web.
            (&format!("#[cfg(unix)]\n{asks}\n#[cfg(not(unix))]\n{own}"), "let _ = pick(app);", 0),
            ("", "use crate::placing::pick; { use crate::worker::pick; let _ = pick(app); }", 0),
            ("", "use crate::worker::pick; { use crate::placing::pick; let _ = pick(app); }", 1),
        ] {
            let src = format!("{head}\nfn run(app: &mut App) -> Value {{\n    {body}\n    Value::Null\n}}\n");
            assert_eq!(hits_in(LINKS, &src).len(), expected, "{head} {body}");
        }
    }

    #[test]
    fn only_the_interface_that_ships_is_read_and_an_allow_comment_counts() {
        let src = "fn run(app: &mut App) -> Value {\n    let _ =\n        crate::placing::spawn(\n            app,\n            name,\n        );\n    Value::Null\n}\n";
        let found = hits_in("crates/ui-dialogs/src/rows.rs", src);
        assert_eq!(found.iter().map(|h| (h.line, h.first, h.last)).collect::<Vec<_>>(), [(3, 2, 6)]);
        assert!(touches(&found[0], Some(&[5].into())), "an argument");
        assert!(touches(&found[0], Some(&[2].into())), "the `let _`");
        let mapped = "fn run(app: &mut App) -> Option<Value> {\n    let done = crate::placing::spawn(app, name)\n        .map_err(shown)\n        .map(drop);\n    done.ok()?;\n    None\n}\n";
        let found = hits_in(LINKS, mapped);
        assert_eq!(found.iter().map(|h| (h.line, h.first, h.last)).collect::<Vec<_>>(), [(2, 2, 4)], "the method that loses the reply");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("dropped-reply") && failed.contains("return the reply"), "{failed}");
        for path in ["crates/engine/src/cmd/links.rs", "crates/ui-egui/src/panels/tests.rs", "crates/ui-egui/src/testing/steps.rs"] {
            assert_eq!(hits_in(path, src), [], "{path}");
        }
        assert_eq!(hits_in(LINKS, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
        let allowed = src.replace("        crate::", "        // test-lint: allow dropped-reply the reply names the job\n        crate::");
        assert_ne!(allowed, src);
        assert_eq!(hits_in(LINKS, &allowed), []);
    }
}
