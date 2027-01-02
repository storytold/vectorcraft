//! The `cache-key` rule: two tests of a file that put a placed file in the cache of placed
//! documents under one key.
//!
//! `placed_document::prime` keeps what a placed file reads as in a cache of the whole process, by the
//! key of the placement. `cargo test` runs the tests of a crate side by side in one process, so with
//! one key each test can draw the file of the other, or none. The pull request gate runs each test in
//! a process of its own and passes. Give each test a key of its own.
//!
//! The rule follows the key from `prime` back to a string literal: through the `PlacedDocument`,
//! locals, and the parameters of functions and closures of the file. A key that it cannot follow,
//! such as one from `format!` or an `if`, is not reported, and neither is a key that another file of
//! the crate uses. A test that runs in a process of its own (`in_own_process` with the name of that
//! test) and an ignored one are left out, and so are two tests that hold one lock. A test whose
//! `in_own_process` names another test uses no key: the rule reports that test alone. A guard is a
//! local whose whole value is a call with `lock` or `serial` as a word of its name, until its block
//! ends or a `drop` takes it; a read guard (`fonts_steady()`) keeps no test back. The modules and
//! imports of the file lead to the lock, as in `shared-folder`: write one path to a lock of another
//! file in both tests.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

use super::flow::{Callable, Source, Span, arguments, callables, called, calls_of, holder, locals, never_runs, path_start, runs, source, unborrowed};
use super::shared_process::{Scope, idle_hit, ignored, literal, one_item, starts_itself};
use super::{
    File, Hit, Rule, annotation_start, block_close, calls_at, contains, enclosing_open, in_regions, is_ident, let_pattern_end, matching, norm,
    skip_ws, split_args, statement_end, statement_start, words,
};

/// How many locals and calls a key is followed through.
const STEPS: usize = 8;

/// Calls that keep the text of a key.
const SAME_TEXT: &[&[u8]] = &[b"into", b"to_owned", b"to_string", b"clone", b"as_str"];

/// Tests by their index, each with the locks that it holds where it uses a key.
type Tests = BTreeMap<usize, BTreeSet<String>>;

/// A literal key that a test puts in the cache.
struct Key {
    text: String,
    at: usize,
    tests: Tests,
    /// The functions between the tests and the cache.
    through: Vec<Span>,
}

/// Where a key goes to the cache: the offset whose tests count, and the locks that the functions
/// between it and the cache hold.
struct Use {
    at: usize,
    held: BTreeSet<String>,
}

struct Search<'a> {
    file: &'a File<'a>,
    all: Vec<Callable>,
    /// The mutexes of the file.
    mutexes: OnceCell<Scope>,
    /// The tests by their index that start another test before they use a key, each with that use.
    idle: RefCell<BTreeMap<usize, usize>>,
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b"prime") || !contains(m, b"PlacedDocument") {
        return vec![];
    }
    let search = Search { file, all: callables(m), mutexes: OnceCell::new(), idle: RefCell::default() };
    let mut keys: BTreeMap<String, Vec<Key>> = BTreeMap::new();
    for (at, name, method) in calls_at(m, 0, m.len()) {
        if name != "prime" || method || m[..at].trim_ascii_end().ends_with(b"fn") || !in_regions(&file.regions, at) {
            continue;
        }
        let Some(&placed) = arguments(m, at).first() else { continue };
        for key in search.placed(placed, &Use { at, held: BTreeSet::new() }, 0) {
            keys.entry(key.text.clone()).or_default().push(key);
        }
    }
    let mut hits = vec![];
    for (text, uses) in keys {
        let mut held = Tests::new();
        for key in &uses {
            add(&mut held, key.tests.clone());
        }
        // Each test that another one runs beside.
        let beside = |test: usize, locks: &BTreeSet<String>| held.iter().any(|(&other, own)| other != test && own.is_disjoint(locks));
        let tests: BTreeSet<usize> = held.iter().filter(|(test, locks)| beside(**test, locks)).map(|(&test, _)| test).collect();
        let Some(at) = uses.iter().map(|key| key.at).max().filter(|_| tests.len() > 1) else { continue };
        let names: Vec<String> = tests.iter().map(|&t| format!("`{}`", file.tests[t].name)).collect();
        let note = format!("{} put a placed file in the cache of the process under the key \"{text}\"", names.join(" and "));
        let mut hit = file.hit(at, Rule::CacheKey, file.test_at(at), note);
        hit.gates.extend(uses.iter().map(|key| file.lines.of(key.at)));
        let tests = tests.iter().map(|&t| (file.tests[t].attr, file.tests[t].close));
        for (from, to) in tests.chain(uses.iter().flat_map(|key| key.through.iter().copied())) {
            hit.gates.extend(file.lines.of(from)..=file.lines.of(to));
        }
        hits.push(hit);
    }
    hits.extend(search.idle.into_inner().into_iter().map(|(test, at)| idle_hit(file, &file.tests[test], at, Rule::CacheKey)));
    hits
}

impl Search<'_> {
    /// The keys of the placed document that the expression gives.
    fn placed(&self, span: Span, at: &Use, steps: usize) -> Vec<Key> {
        let m = &self.file.m;
        let (from, to) = unborrowed(m, span);
        if steps > STEPS {
            return vec![];
        }
        if let Some((field, base)) = self.key_field((from, to)) {
            return match (field, base) {
                (Some(key), _) => self.keys(key, at, steps + 1),
                (None, Some(base)) => self.placed(base, at, steps + 1),
                (None, None) => vec![],
            };
        }
        // The last name of a path: the `file` of `kit::file("k")`.
        let ident = |at: usize| at + m[at..to].iter().take_while(|&&c| is_ident(c)).count();
        let (mut last, mut end) = (from, ident(from));
        while m[end..to].starts_with(b"::") && ident(end + 2) > end + 2 {
            (last, end) = (end + 2, ident(end + 2));
        }
        let Ok(name) = std::str::from_utf8(&m[last..end]) else { return vec![] };
        if last == from && (end == to || m[end..to].trim_ascii() == b".clone()") {
            // Another key given to the local is not followed.
            let changed = |value: usize| {
                words(m, name.as_bytes(), value, at.at).into_iter().any(|p| {
                    let rest = m[p + name.len()..].trim_ascii_start();
                    rest.strip_prefix(b".key").is_some_and(|rest| rest.trim_ascii_start().starts_with(b"="))
                })
            };
            return match source(m, &self.all, name, from) {
                Some(Source::Let(value)) if !changed(value.1) => self.placed(value, at, steps + 1),
                Some(Source::Param(callee, index)) => self.arguments(callee, index, at, |span, call| self.placed(span, call, steps + 1)),
                _ => vec![],
            };
        }
        // A function or a closure of the file that makes the placed document.
        let Some(callee) = called(self.file, &self.all, name, last).pop() else { return vec![] };
        let Some((Some(key), _)) = self.key_field(self.all[callee].body) else { return vec![] };
        let mut key = unborrowed(m, without_conversions(m, key));
        // Through the locals of the function: this call alone gives its parameter.
        for _ in 0..=STEPS {
            let given = match std::str::from_utf8(&m[key.0..key.1]).ok().and_then(|name| source(m, &self.all, name, key.0)) {
                Some(Source::Param(owner, param)) if owner == callee => arguments(m, last).get(param).copied(),
                Some(Source::Let(value)) => {
                    key = unborrowed(m, without_conversions(m, value));
                    continue;
                }
                _ => Some(key),
            };
            let mut keys = given.map_or(vec![], |given| self.keys(given, at, steps + 1));
            keys.iter_mut().for_each(|key| key.through.push(self.all[callee].span));
            return keys;
        }
        vec![]
    }

    /// The value of `key` in the `PlacedDocument { … }` that the expression holds, or the `..base` of
    /// one without it.
    fn key_field(&self, (from, to): Span) -> Option<(Option<Span>, Option<Span>)> {
        let m = &self.file.m;
        let (open, close) = words(m, b"PlacedDocument", from, to).into_iter().find_map(|at| {
            let open = skip_ws(m, at + "PlacedDocument".len());
            // Not the return type of a closure or a function.
            let returned = m[..at].trim_ascii_end().ends_with(b"->");
            (m.get(open) == Some(&b'{') && !returned).then(|| matching(m, open).map(|close| (open, close))).flatten()
        })?;
        let (mut key, mut base) = (None, None);
        for (a, b) in split_args(m, open + 1, close) {
            let start = skip_ws(m, a);
            let field = &m[start..b];
            if let Some(rest) = field.strip_prefix(b"key") {
                let after = skip_ws(m, start + "key".len());
                if rest.trim_ascii().is_empty() {
                    key = Some((start, b));
                } else if m[after] == b':' {
                    key = Some((after + 1, b));
                }
            } else if field.starts_with(b"..") {
                base = Some((start + 2, b));
            }
        }
        Some((key, base))
    }

    /// The literals that the expression of a key can be.
    fn keys(&self, span: Span, at: &Use, steps: usize) -> Vec<Key> {
        let m = &self.file.m;
        let (from, to) = unborrowed(m, without_conversions(m, span));
        if steps > STEPS || from >= to {
            return vec![];
        }
        if let Some((text, _)) = literal(self.file, from).filter(|&(_, end)| end == to) {
            let mut through = vec![];
            let tests = self.tests(at.at, &at.held, None, &mut vec![], &mut through);
            return vec![Key { text, at: from, tests, through }];
        }
        let Some(name) = std::str::from_utf8(&m[from..to]).ok().filter(|name| name.bytes().all(is_ident)) else { return vec![] };
        match source(m, &self.all, name, from) {
            Some(Source::Let(value)) => self.keys(value, at, steps + 1),
            Some(Source::Param(callee, index)) => self.arguments(callee, index, at, |span, call| self.keys(span, call, steps + 1)),
            None => {
                let constants = words(m, b"const", 0, m.len()).into_iter().filter_map(|c| {
                    let equals = let_pattern_end(m, c + "const".len());
                    let own = m[c + "const".len()..equals].trim_ascii_start().strip_prefix(name.as_bytes())?;
                    let end = equals + m[equals..].iter().position(|&c| c == b';')?;
                    let block = enclosing_open(m, c);
                    let seen = block.is_none_or(|open| open < from && from < block_close(m, c));
                    (own.trim_ascii_start().starts_with(b":") && seen).then_some((block, (equals + 1, end)))
                });
                // The one of the innermost block: each test can have a constant of this name.
                constants.max_by_key(|&(block, _)| block).map_or(vec![], |(_, value)| self.keys(value, at, steps + 1))
            }
        }
    }

    /// What `follow` finds in the argument that each call of `callee` gives its parameter `index`,
    /// for the use at `at`.
    fn arguments(&self, callee: usize, index: usize, at: &Use, follow: impl Fn(Span, &Use) -> Vec<Key>) -> Vec<Key> {
        let Some(own) = self.held(callee, at.at, &mut vec![]) else { return vec![] };
        let held = &at.held | &own;
        let given = calls_of(self.file, &self.all, callee).into_iter().filter_map(|(call, args)| Some((call, *args.get(index)?)));
        given
            .flat_map(|(call, span)| follow(span, &Use { at: call, held: held.clone() }))
            .map(|mut key| {
                key.through.push(self.all[callee].span);
                key
            })
            .collect()
    }

    /// The locks that `callee` holds at `at` on every way through the closures in it. `None` when no
    /// way leads there: nothing runs the closure around `at`. `route` holds the closures so far.
    fn held(&self, callee: usize, at: usize, route: &mut Vec<usize>) -> Option<BTreeSet<String>> {
        let body = self.all[callee].body;
        if at < body.0 || body.1 < at {
            return Some(BTreeSet::new());
        }
        let own = holder(&self.all, at).filter(|own| route.len() < STEPS && !route.contains(own))?;
        let held = self.guards(&self.file.m, (self.all[own].body.0, at));
        if own == callee {
            return Some(held);
        }
        route.push(own);
        let around = runs(self.file, &self.all, own).into_iter().filter_map(|run| self.held(callee, run, route)).reduce(|a, b| &a & &b);
        route.pop();
        around.map(|around| &around | &held)
    }

    /// The tests that come to `at` with the locks `held`. `route` holds the functions between `at`
    /// and the key, and `through` those of every route. `idle` is a use of the key on the route that a guard
    /// for another test keeps from running.
    fn tests(&self, at: usize, held: &BTreeSet<String>, mut idle: Option<usize>, route: &mut Vec<usize>, through: &mut Vec<Span>) -> Tests {
        let file = self.file;
        if never_runs(file, &self.all, at) {
            return Tests::new();
        }
        let own = holder(&self.all, at);
        if let Some(index) = file.tests.iter().position(|t| t.open < at && at < t.close) {
            let t = &file.tests[index];
            let from = own.map_or(t.open, |own| self.all[own].body.0.max(t.open));
            let open = own
                .map(|own| self.all[own].body.1)
                .filter(|&close| file.m[close] == b'}')
                .and_then(|close| enclosing_open(&file.m, close))
                .filter(|&open| from <= open && open < at)
                .unwrap_or(from);
            let itself = starts_itself(file, t, (open, at));
            if ignored(file, t) || itself == Some(true) {
                return Tests::new();
            }
            if itself == Some(false) {
                idle = Some(at);
            }
            // A guard inside a local function or closure counts when a call reaches it.
            if from == t.open {
                if let Some(at) = idle {
                    self.idle.borrow_mut().entry(index).and_modify(|first| *first = at.min(*first)).or_insert(at);
                    return Tests::new();
                }
                return Tests::from([(index, held | &self.guards(&file.exec, (t.open, at)))]);
            }
        }
        let Some(own) = own.filter(|own| route.len() < STEPS && !route.contains(own)) else {
            return Tests::new();
        };
        let Callable { span, body, .. } = self.all[own];
        if !through.contains(&span) {
            through.push(span);
        }
        let held = held | &self.guards(&file.m, (body.0, at));
        let mut found = Tests::new();
        route.push(own);
        for run in runs(self.file, &self.all, own) {
            add(&mut found, self.tests(run, &held, idle, route, through));
        }
        route.pop();
        found
    }

    /// The locks whose guards a local of the code `m` keeps until `to`: the function that gives the
    /// guard (`cache_lock()`), or the mutex or the function that gives it (`TURN.lock()`, `turn().lock()`).
    fn guards(&self, m: &[u8], (from, to): Span) -> BTreeSet<String> {
        let calls = calls_at(m, from, to).into_iter();
        let locks = calls.filter(|(_, name, _)| name.split('_').any(|part| matches!(part, "lock" | "serial")));
        locks
            .filter_map(|(call, name, method)| {
                let before = |at: usize| from + m[from..at].trim_ascii_end().len();
                // The end of the path that the value starts with, past the calls between it and `lock`.
                let (mut end, mut function, mut member) = (call + name.len(), true, method);
                while member {
                    let name = path_start(m, end);
                    end = before(before(name).checked_sub(1).filter(|&dot| dot >= from && m[dot] == b'.')?);
                    function = m[from..end].ends_with(b")");
                    if function {
                        end = before(enclosing_open(m, end - 1)?);
                    }
                    member = m[from..path_start(m, end)].trim_ascii_end().ends_with(b".");
                }
                let start = path_start(m, end);
                let lock = norm(&m[start..end]);
                let last = lock.rsplit("::").next().filter(|last| !last.is_empty())?;
                // A mutex in a local name can be another one in each test.
                let named = function || !last.contains(|c: char| c.is_ascii_lowercase());
                if !named || !keeps(m, from, (start, call), to) {
                    return None;
                }
                if function {
                    one_item(self.file, &Scope::of_functions(self.file, last), &lock, call)
                } else {
                    one_item(self.file, self.mutexes.get_or_init(|| Scope::of(self.file)), &lock, call)
                }
            })
            .collect()
    }
}

/// Adds `more` to `tests`. A test that is in both holds the locks that it holds at each use.
fn add(tests: &mut Tests, more: Tests) {
    for (test, locks) in more {
        tests.entry(test).and_modify(|held| *held = &*held & &locks).or_insert(locks);
    }
}

/// Whether a local keeps the guard that the call at `call` gives until `to`: a `let` binds the whole
/// value, its block is open at `to`, and no `drop` takes the guard first, nor a `turn = None;` or a
/// `turn.take();` the one in an `Option`. The value starts at `start`, with the path of the function or
/// the mutex.
fn keeps(m: &[u8], from: usize, (start, call): Span, to: usize) -> bool {
    let at = skip_ws(m, statement_start(m, from, start));
    if !m[at..].starts_with(b"let ") {
        return false;
    }
    let pattern = at + "let ".len();
    let equals = let_pattern_end(m, pattern);
    if equals >= start || m[equals] != b'=' || block_close(m, at) < to {
        return false;
    }
    let bound = (pattern, annotation_start(m, pattern, equals));
    let names: Vec<String> = locals(m, bound).into_iter().map(|(_, name)| name).filter(|name| name != "_").collect();
    // `take` on a guard itself takes the data and keeps the lock.
    let value = norm(&m[equals + 1..statement_end(m, start)]);
    let option = !m[bound.0..bound.1].contains(&b'(') && (value.starts_with("Some(") || value.ends_with(".ok()"));
    // A `drop` in a block that leaves the function is not on the way to `to`.
    let leaves = |drop: usize| {
        let close = block_close(m, drop);
        let exits = [&b"return"[..], b"panic", b"unreachable"].into_iter().flat_map(|word| words(m, word, drop, close));
        close < to && exits.into_iter().any(|exit| block_close(m, exit) == close)
    };
    // The local gets the guard of the same lock again on the way to `to`.
    let retaken = |after: usize| {
        names.iter().any(|name| {
            words(m, name.as_bytes(), after, to).into_iter().any(|at| {
                let statement = norm(&m[statement_start(m, from, at)..at]).is_empty() && block_close(m, at) >= to;
                statement && norm(&m[at + name.len()..statement_end(m, at)]).strip_prefix('=') == Some(&value)
            })
        })
    };
    let dropped = words(m, b"drop", call, to).into_iter().any(|drop| {
        let open = skip_ws(m, drop + "drop".len());
        let given = matching(m, open).map(|close| norm(&m[open + 1..close])).unwrap_or_default();
        let guard = |arg: &str| names.iter().any(|name| name == arg || option && arg.strip_suffix(".take") == Some(name));
        given.split(['(', ')', ',']).any(guard) && !leaves(drop) && !retaken(drop)
    });
    let emptied = |name: &String| {
        words(m, name.as_bytes(), call, to).into_iter().any(|at| {
            let head = norm(&m[statement_start(m, from, at)..at]);
            let rest = norm(&m[at + name.len()..statement_end(m, at)]);
            (head.is_empty() && rest == "=None" || option && matches!(head.as_str(), "" | "let_=") && rest == ".take()")
                && !leaves(at)
                && !retaken(at)
        })
    };
    if names.is_empty() || dropped || names.iter().any(emptied) {
        return false;
    }
    // The end of the call at `name`.
    let after = |name: usize| {
        let open = skip_ws(m, name + m[name..].iter().take_while(|&&c| is_ident(c)).count());
        matching(m, open).filter(|_| m[open] == b'(').map(|close| skip_ws(m, close + 1))
    };
    let Some(mut end) = after(call) else { return false };
    let mut start = start;
    loop {
        // `.clone()` and any other call but these keeps a copy of the data, not the guard.
        loop {
            let name = skip_ws(m, end + 1).min(m.len());
            let word = &m[name..name + m[name..].iter().take_while(|&&c| is_ident(c)).count()];
            end = match m.get(end) {
                Some(b'?') => name,
                Some(b'.') if word == b"await" => skip_ws(m, name + word.len()),
                Some(b'.') if matches!(word, b"unwrap" | b"expect" | b"unwrap_or_else" | b"ok" | b"map_err") => match after(name) {
                    Some(end) => end,
                    None => return false,
                },
                _ => break,
            };
        }
        // The bracket of a tuple or an array, of `Some(…)`, or of `block_on(…)` or `Box::new(…)`.
        let around = enclosing_open(m, start).filter(|&open| open > equals);
        let part = around.and_then(|open| {
            let close = matching(m, open)?;
            split_args(m, open + 1, close).into_iter().find(|&(from, to)| from <= start && start < to).map(|(from, to)| (from, to, close))
        });
        let (from, to, _) = part.unwrap_or((equals + 1, statement_end(m, start), 0));
        // `*TURN.lock().unwrap()` copies the data and drops the guard; `&*` borrows it and keeps it.
        let head = norm(&m[from..start]);
        if !["", "match", "&", "&mut", "&*", "&mut*"].contains(&head.as_str()) {
            return false;
        }
        let Some((open, (.., close))) = around.zip(part) else {
            return end >= to || m[end..].starts_with(b"else") || head == "match" && m[end] == b'{';
        };
        let name = m[..open].trim_ascii_end().len();
        start = path_start(m, name);
        let kind = m[start..name].rsplit(|&c| c == b':').next().unwrap_or_default();
        let gives_back = kind.first().is_none_or(u8::is_ascii_uppercase) || head.is_empty() && matches!(kind, b"block_on" | b"new");
        if end < to || m[open] == b'{' || !gives_back {
            return false;
        }
        end = skip_ws(m, close + 1);
    }
}

/// The expression without the calls at its end that keep its text.
pub(super) fn without_conversions(m: &[u8], (from, to): Span) -> Span {
    let mut end = from + m[from..to].trim_ascii_end().len();
    while let Some(dot) = m[from..end].iter().rposition(|&c| c == b'.').map(|dot| from + dot)
        && conversion_end(m, dot) == Some(end)
    {
        end = from + m[from..dot].trim_ascii_end().len();
    }
    (from, end)
}

/// Where the calls that keep the text of the expression before `at` end.
pub(super) fn after_conversions(m: &[u8], mut at: usize) -> usize {
    loop {
        at = skip_ws(m, at);
        let Some(end) = conversion_end(m, at) else { return at };
        at = end;
    }
}

/// The end of a call from `SAME_TEXT` at the dot, including whitespace and masked comments between its tokens.
fn conversion_end(m: &[u8], dot: usize) -> Option<usize> {
    if m.get(dot) != Some(&b'.') || dot.checked_sub(1).and_then(|before| m.get(before)) == Some(&b'.') {
        return None;
    }
    let name = skip_ws(m, dot + 1);
    let end = name + m[name..].iter().take_while(|&&c| is_ident(c)).count();
    let open = skip_ws(m, end);
    if !SAME_TEXT.contains(&&m[name..end]) || m.get(open) != Some(&b'(') {
        return None;
    }
    let close = skip_ws(m, open + 1);
    (m.get(close) == Some(&b')')).then_some(close + 1)
}

#[cfg(test)]
mod tests {
    use super::super::shared_process::STARTS_ANOTHER;
    use super::super::{Ctx, finish, lint_file, touches};
    use std::collections::BTreeSet;

    /// Two tests that share a function with a key of its own, and the function that caches the file.
    const SHARED: &str = "fn place_brush_file(doc: &mut Document, key: &str, source: Read) -> Node {\n    \
         let placed = PlacedDocument {\n        name: \"brush\".into(),\n        key: key.into(),\n        width: 100.0,\n    };\n    \
         let blob = ImageBlob::new(\"application/json\", vec![]);\n    prime(&placed, blob.bytes.clone(), source);\n    \
         doc.images.insert(key.into(), blob);\n    Node::new(placed)\n}\n\
         fn assert_placed_scatter_mask(repeated: bool) {\n    let mut doc = Document::new(100.0, 100.0);\n    \
         let art = place_brush_file(&mut doc, \"translated-scatter-mask\", art(repeated));\n    assert!(kept(&doc, &art));\n}\n\
         #[test]\nfn once() {\n    assert_placed_scatter_mask(false);\n}\n#[test]\nfn repeated() {\n    assert_placed_scatter_mask(true);\n}\n";

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "cache-key").collect()
    }

    /// How many hits two tests have, one with each of these bodies.
    fn pair(helpers: &str, a: &str, b: &str) -> usize {
        hits(&format!("{helpers}#[test]\nfn a() {{\n{a}\n}}\n#[test]\nfn b() {{\n{b}\n}}\n")).len()
    }

    #[test]
    fn conversions_with_comments_keep_the_text_in_both_directions() {
        let key = "key".len();
        for (src, preserved) in [
            ("key.to_owned(/* keep the text */)", true),
            ("key /* before the dot */ . /* after the dot */ as_str ()\n.to_owned(/* keep the text */)", true),
            ("key.to_owned(/* argument */ value)", false),
        ] {
            let m = super::super::mask(src);
            let (base, after) = if preserved { (key, m.len()) } else { (m.len(), key) };
            assert_eq!(super::without_conversions(&m, (0, m.len())), (0, base), "{src}");
            assert_eq!(super::after_conversions(&m, key), after, "{src}");
        }
    }

    #[test]
    fn two_tests_that_share_a_function_with_one_key_are_found_and_a_key_of_each_test_passes() {
        let found = hits(SHARED);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].note, "`once` and `repeated` put a placed file in the cache of the process under the key \"translated-scatter-mask\"");
        assert_eq!(found[0].line, 14);
        let own = SHARED
            .replace(
                "    let art = ",
                "    let key = if repeated { \"repeated-scatter-mask\" } else { \"translated-scatter-mask\" };\n    let art = ",
            )
            .replace("&mut doc, \"translated-scatter-mask\"", "&mut doc, key");
        assert_ne!(own, SHARED);
        assert!(hits(&own).is_empty());
    }

    #[test]
    fn every_way_to_give_the_key_is_followed() {
        let file = "fn file(key: &str) -> PlacedDocument {\n    PlacedDocument { key: key.to_owned(), width: 1.0 }\n}\n";
        let two = |body: &str| pair(file, body, &body.replace("prime(", "other();\nplaced_document::prime("));
        for body in [
            "let p = PlacedDocument { key: \"k\".into(), width: 1.0 };\nprime(&p, bytes, read);",
            "prime(&PlacedDocument { key: \"k\".to_string(), width: 1.0 }, bytes, read);",
            "let key = \"k\";\nlet p = PlacedDocument { width: 1.0, key: key.into() };\nprime(&p, bytes, read);",
            "let p = file(\"k\");\nprime(&p, bytes, read);",
            "let base = file(\"k\");\nlet p = PlacedDocument { width: 2.0, ..base.clone() };\nprime(&p, bytes, read);",
            "let page = |key: &str| {\nlet p = PlacedDocument { key: key.into(), width: 1.0 };\nprime(&p, bytes, read);\np\n};\npage(\"k\");",
            "let make = |key: &str| PlacedDocument { key: key.into(), width: 1.0 };\nlet p = make(\"k\");\nprime(&p, bytes, read);",
        ] {
            assert_eq!(two(body), 1, "{body}");
        }
        let constant = format!("const KEY: &str = \"k\";\n{file}");
        assert_eq!(pair(&constant, "prime(&file(KEY), bytes, read);", "let p = file(KEY);\nprime(&p, bytes, read);"), 1);
    }

    /// The other test makes the placed document and does not cache it.
    #[test]
    fn a_function_that_makes_the_document_gives_the_key_of_the_call_that_is_cached() {
        for key in ["key.to_owned()", "own", "&again.clone()"] {
            let file = format!(
                "fn file(key: &str) -> PlacedDocument {{\nlet own = key.to_owned();\nlet again = &own;\nPlacedDocument {{ key: {key}, width: 1.0 }}\n}}\n"
            );
            let k = "prime(&file(\"k\"), bytes, read);";
            assert_eq!(pair(&file, k, k), 1, "CONTROL: {key}");
            assert_eq!(pair(&file, k, "let p = file(\"k\");\nassert_eq!(p.width, 1.0);"), 0, "{key}");
            assert_eq!(pair(&file, k, "prime(&file(\"other\"), bytes, read);"), 0, "{key}");
        }
        // As many locals as the rule follows, and one more.
        for (count, found) in [(8, 1), (9, 0)] {
            let locals: String = (1..count).map(|i| format!("let own{} = own{i};\n", i + 1)).collect();
            let file =
                format!("fn file(key: &str) -> PlacedDocument {{\nlet own1 = key;\n{locals}PlacedDocument {{ key: own{count}, width: 1.0 }}\n}}\n");
            let k = "prime(&file(\"k\"), bytes, read);";
            assert_eq!(pair(&file, k, k), found, "{count} locals");
            assert_eq!(pair(&file, k, "let p = file(\"k\");\nassert_eq!(p.width, 1.0);"), 0, "{count} locals");
        }
    }

    #[test]
    fn a_change_of_the_function_that_makes_the_document_counts() {
        for key in ["key.into()", "\"k\".into()"] {
            let file = format!("fn file(key: &str) -> PlacedDocument {{\nPlacedDocument {{\nkey: {key},\nwidth: 1.0,\n}}\n}}\nfn other() {{}}\n");
            let k = "prime(&file(\"k\"), bytes, read);";
            let hit = hits(&format!("{file}#[test]\nfn a() {{\n{k}\n}}\n#[test]\nfn b() {{\n{k}\n}}\n")).remove(0);
            for (line, changed) in [(3, true), (7, false)] {
                assert_eq!(touches(&hit, Some(&BTreeSet::from([line]))), changed, "{key}, line {line}");
            }
        }
    }

    #[test]
    fn keys_of_one_test_and_keys_that_differ_pass() {
        let file = "fn file(key: &str) -> PlacedDocument {\n    PlacedDocument { key: key.to_owned(), width: 1.0 }\n}\n";
        let k = "prime(&file(\"k\"), bytes, read);";
        assert_eq!(pair(file, k, k), 1, "CONTROL: the same key");
        for other in [
            "prime(&file(\"other\"), bytes, read);",
            "let p = file(\"k\");\nassert_eq!(p.key, \"k\");",
            "let key = format!(\"k\");\nprime(&file(&key), bytes, read);",
            "let mut p = file(\"k\");\np.key = \"own\".into();\nprime(&p, bytes, read);",
            "for key in [\"k\"] {\nprime(&file(key), bytes, read);\n}",
            "let key = \"k\";\n[\"b1\"].iter().for_each(|key| prime(&file(key), bytes, read));\nassert_eq!(key.len(), 1);",
            "if !in_own_process(\"tests::b\") {\nreturn;\n}\nprime(&file(\"k\"), bytes, read);",
        ] {
            assert_eq!(pair(file, k, other), 0, "{other}");
        }
        let own = |key: &str| format!("const KEY: &str = \"{key}\";\nprime(&file(KEY), bytes, read);");
        assert_eq!([pair(file, &own("a"), &own("b")), pair(file, &own("a"), &own("a"))], [0, 1], "a constant of each test");
        // A test that caches a new version of its own file.
        assert_eq!(pair(file, &format!("{k}\n{k}"), "other();"), 0);
        assert_eq!([pair(file, k, &k.replace("\"k\"", "\"\\x6b\"")), pair(file, k, &k.replace("\"k\"", "\"\\\\x6b\""))], [1, 0], "an escaped `k`");
    }

    /// `b` starts `a` and returns, so only `a` puts a file in the cache.
    #[test]
    fn a_guard_for_another_test_is_reported_for_the_test_that_has_it() {
        let told = |name: &str, uses: &str| -> Vec<(String, String)> {
            let src = format!(
                "fn put(key: &str) {{\nprime(&PlacedDocument {{ key: key.to_owned(), width: 1.0 }}, bytes, read);\n}}\n#[test]\nfn a() {{\nput(\"k\");\n}}\n\
                 #[test]\nfn b() {{\nif !in_own_process(\"tests::{name}\") {{\nreturn;\n}}\n{uses}\n}}\n"
            );
            hits(&src).into_iter().map(|hit| (hit.test, hit.note)).collect()
        };
        for uses in ["put(\"k\");", "put(\"k\");\nput(\"other\");", "let again = || put(\"k\");\nagain();"] {
            let found = told("a", uses);
            assert_eq!(found.len(), 1, "{uses}: {found:?}");
            assert!(found[0].0 == "b" && found[0].1.starts_with(STARTS_ANOTHER), "{uses}: {found:?}");
            assert_eq!(told("b", uses), [], "its own name: {uses}");
            // The first of two guards decides which test runs.
            let second = |name: &str| format!("if !in_own_process(\"tests::{name}\") {{\nreturn;\n}}\n{uses}");
            assert_eq!([told("a", &second("b")).len(), told("b", &second("a")).len()], [1, 0], "two guards: {uses}");
        }
        // The first call of `fill` is before the guard, which is above the function.
        let before = "fill();\nif !in_own_process(\"tests::b\") {\nreturn;\n}\nfn fill() {\nput(\"k\");\n}";
        let helper = "fn put(key: &str) {\nprime(&PlacedDocument { key: key.to_owned(), width: 1.0 }, bytes, read);\n}\n";
        assert_eq!(pair(helper, "put(\"k\");", before), 1, "a use before the guard");
        let after = before.replacen("fill();\n", "", 1).replacen("fn fill", "fill();\nfn fill", 1);
        assert_eq!(pair(helper, "put(\"k\");", &after), 0, "a use after it");
    }

    #[test]
    fn a_local_process_guard_counts_only_when_called() {
        let put = "prime(&file(\"k\"), bytes, read);";
        for guard in
            [format!("if in_own_process(\"tests::other\") {{\n{put}\n}}"), format!("if !in_own_process(\"tests::other\") {{ return; }}\n{put}")]
        {
            for helper in [format!("fn fill() {{\n{guard}\n}}"), format!("let fill = || {{\n{guard}\n}};")] {
                assert_eq!(pair(LOCKS, put, &helper), 0);
                assert_eq!(pair(LOCKS, put, &format!("{helper}\nlet unused = || fill();")), 0);
                let found = hits(&format!("{LOCKS}#[test]\nfn a() {{\n{put}\n}}\n#[test]\nfn b() {{\n{helper}\nfill();\n}}"));
                assert_eq!(found.len(), 1);
                assert!(found[0].test == "b" && found[0].note.starts_with(STARTS_ANOTHER));
            }
        }
    }

    /// A file with a mutex, a function that gives its guard, and one that gives the mutex.
    const LOCKS: &str = "fn file(key: &str) -> PlacedDocument {\n    PlacedDocument { key: key.to_owned(), width: 1.0 }\n}\n\
         static TURN: Mutex<()> = Mutex::new(());\nfn cache_lock() -> MutexGuard<'static, ()> {\n    turn().lock().unwrap()\n}\n\
         fn turn() -> &'static Mutex<()> {\n    &TURN\n}\n";

    /// How many hits two tests of [`LOCKS`] have that use one key after these statements.
    fn after(a: &str, b: &str) -> usize {
        let k = "prime(&file(\"k\"), bytes, read);";
        pair(LOCKS, &format!("{a}\n{k}"), &format!("{b}\n{k}"))
    }

    #[test]
    fn a_guard_that_both_tests_keep_until_they_use_the_key_passes() {
        for guard in [
            "let _turn = cache_lock();",
            "let _turn = TURN.lock().unwrap();",
            "let _turn: MutexGuard<'_, ()> = TURN.lock().unwrap_or_else(|e| e.into_inner());",
            "let _turn = turn().lock().expect(\"free\");",
            "let mut turn = &mut *TURN.lock().unwrap();",
            "let _turn = cache_lock().await;",
            "let Ok(_turn) = TURN.lock() else { panic!() };",
            "let _turn = match TURN.lock() { Ok(turn) => turn, Err(e) => e.into_inner() };",
            "let turn = cache_lock();\ndrop(doc);",
            "let turn = cache_lock();\nif !supported() {\ndrop(turn);\neprintln!(\"SKIPPED\");\nreturn;\n}",
            "let _turn = TURN.lock().ok();",
            "let (_turn, _other) = (TURN.lock().unwrap(), other());",
            "let _turn = Some(kit::Guard(cache_lock()));",
            "let _turn = TURN.get_or_init(|| Mutex::new(())).lock().unwrap();",
            "let _turn = block_on(TURN.lock());",
            "let _turns = [Box::new(cache_lock())];",
            "let mut turn = Some(cache_lock());\nlet _kept = turn.take();",
            "let mut turn = Some(cache_lock());\nif !supported() {\nturn = None;\nreturn;\n}",
            "let mut turn = Some(cache_lock());\nturn = None;\nother();\nturn = Some(cache_lock());",
            "let mut turn = TURN.lock().unwrap();\nturn.take();\n*turn = None;",
            "let mut turn = cache_lock();\nturn = CHANGED.wait(turn).unwrap();",
        ] {
            assert_eq!(after(guard, guard), 0, "{guard}");
        }
        for no_guard in [
            "let _steady = fonts_steady();",
            "let text = serialize(&doc);",
            "let read = block_on(load());",
            "let _ = cache_lock();",
            "let Ok(_) = TURN.lock() else { panic!() };",
            "cache_lock();",
            "let turn = cache_lock();\ndrop(turn);",
            "let turn = cache_lock();\nif early {\ndrop(turn);\nif skip {\nreturn;\n}\n}",
            "let (count, _other) = (*TURN.lock().unwrap(), other());",
            "let _turn = Some(TURN.lock().unwrap().len());",
            "let _turn = gate.lock().unwrap();",
            "let (turn, n) = cache_lock();\nstd::mem::drop((n, turn));",
            "{\nlet _turn = cache_lock();\nother();\n}",
            "let count = *TURN.lock().unwrap();",
            "let count = TURN.lock().unwrap().clone();",
            "let count = read(&TURN.lock().unwrap());",
            "let own = Mutex::new(());\nlet _own = own.lock().unwrap();",
            "let mut turn = Some(cache_lock());\nturn = None;",
            "let mut turn = Some(cache_lock());\nturn = None;\nif late {\nturn = Some(cache_lock());\n}",
            "let mut turn = TURN.lock().ok();\nturn.take();",
            "let mut turn = Some(cache_lock());\nlet _ = turn.take();",
            "let mut turn = Some(cache_lock());\ndrop(turn.take());",
        ] {
            assert_eq!(after(no_guard, no_guard), 1, "holds no other test back: {no_guard}");
        }
    }

    #[test]
    fn one_lock_by_two_paths_passes_and_two_locks_of_one_name_do_not() {
        let turn = |path: &str| format!("let _turn = {path};");
        let one = after(&turn("TURN.lock().unwrap()"), &turn("crate::tests::TURN.lock().unwrap()"));
        assert_eq!(one, 0, "one lock");
        assert_eq!(after("", &turn("cache_lock()")), 1, "a lock of one test alone");
        assert_eq!(after(&turn("TURN.lock().unwrap()"), &turn("cache_lock()")), 1, "two locks");
        let k = "prime(&file(\"k\"), bytes, read);";
        let modules = ["a", "b"].map(|name| format!("mod {name} {{\n{LOCKS}}}\n")).concat();
        let in_modules = |a: &str, b: &str| {
            let maker = LOCKS.split_once("static TURN").unwrap().0;
            pair(&format!("{maker}{modules}"), &format!("{}\n{k}", turn(a)), &format!("{}\n{k}", turn(b)))
        };
        for lock in ["TURN.lock().unwrap()", "cache_lock()", "turn().lock().unwrap()"] {
            let (a, b) = (format!("a::{lock}"), format!("b::{lock}"));
            assert_eq!([in_modules(&a, &a), in_modules(&a, &format!("self::{a}")), in_modules(&a, &b)], [0, 0, 1], "{lock}");
        }
    }

    /// `both` caches the file with the lock and without it.
    #[test]
    fn a_way_to_the_key_without_the_lock_counts_beside_one_with_it() {
        let cache = "fn cache() {\n    prime(&file(\"k\"), bytes, read);\n}\nfn locked() {\n    let _turn = TURN.lock().unwrap();\n    cache();\n}\n\
             fn open() {\n    cache();\n}\n";
        let both = |calls: &str| pair(&format!("{LOCKS}{cache}fn both() {{\n{calls}\n}}\n"), "both();", "locked();");
        assert_eq!(both("locked();"), 0, "CONTROL: every use has the lock");
        assert_eq!(both("locked();\nopen();"), 1);
        assert_eq!(both("open();\nlocked();"), 1);
        assert_eq!(both("locked();\nif again {\nboth();\n}"), 0, "a function that calls itself ends");
    }

    /// `put` takes the key as a parameter, or has it as a literal.
    #[test]
    fn a_lock_that_the_function_with_the_key_as_a_parameter_holds_counts() {
        let put = |body: &str, call: &str| pair(&format!("{LOCKS}fn put(key: &str) {{\n{body}\n}}\n"), call, call);
        let (lock, cache) = ("let _turn = cache_lock();", "prime(&file(key), bytes, read);");
        assert_eq!(put(cache, "put(\"k\");"), 1, "CONTROL: no lock");
        assert_eq!(put(&format!("{lock}\n{cache}"), "put(\"k\");"), 0);
        assert_eq!(put(&format!("{lock}\n{}", cache.replace("key", "\"k\"")), "put(\"k\");"), 0, "a literal key");
        assert_eq!(put(&format!("{cache}\n{lock}"), "put(\"k\");"), 1, "locked after the use");
        assert_eq!(put(&format!("let run = || {{\n{cache}\n}};\n{lock}\nrun();"), "put(\"k\");"), 0, "locked before the closure runs");
        assert_eq!(put(&format!("let run = || {{\n{cache}\n}};\nrun();\n{lock}\nrun();"), "put(\"k\");"), 1, "one way has no lock");
        let outer = format!("let outer = |key: &str| {{\n{lock}\nput(key);\n}};\nouter(\"k\");");
        assert_eq!(put(cache, &outer), 0, "locked in the function around it");
    }

    #[test]
    fn a_closure_or_a_nested_function_counts_where_it_runs() {
        let k = "prime(&file(\"k\"), bytes, read);";
        let with = |body: &str| pair(LOCKS, k, body);
        for (run, found) in [
            ("", 0),
            ("put();", 1),
            ("list.iter().for_each(put);", 1),
            ("list.iter().for_each(&mut put);", 1),
            ("let _turn = TURN.lock().unwrap();\nput();", 1),
            ("let put = 1;\nuse_it(put);", 0),
            ("drop(put);", 0),
            ("std::mem::drop(&put);", 0),
            ("use std::mem::drop;\ndrop(put);", 0),
            ("impl Drop for Guard {\nfn drop(&mut self) {}\n}\ndrop(put);", 0),
            ("callbacks::drop(put);", 1),
            ("pool.drop(put);", 1),
            ("use callbacks::drop;\ndrop(put);", 1),
            ("fn drop(f: impl FnOnce()) {\nf();\n}\ndrop(put);", 1),
            ("let drop = |f: &dyn Fn()| f();\ndrop(&put);", 1),
            ("let (put, _) = (noop, ());\nlist.iter().for_each(put);", 0),
            ("let unused = put;", 0),
            ("let _ = put;", 0),
            ("let kept = &put;\ndrop(kept);", 0),
            ("let unused = Some(put);", 0),
            ("let kept = Some(Box::new(put));\ndrop(kept);", 0),
            ("let kept = Some(put);\nkept.unwrap()();", 1),
            ("mod mem {\npub fn drop(f: impl FnOnce()) {\nf();\n}\n}\nmem::drop(put);", 1),
            ("use std::mem;\nmem::drop(put);", 0),
            ("let kept = put;\nkept();", 1),
            ("let kept = put;\nlet again = &kept;\nlist.iter().for_each(again);", 1),
            ("let put = noop;\nput();", 0),
        ] {
            assert_eq!(with(&format!("let put = || {{\n{k}\n}};\n{run}")), found, "a closure and {run:?}");
            assert_eq!(with(&format!("fn put() {{\n{k}\n}}\n{run}")), found, "a function and {run:?}");
        }
        let own_process = format!("let put = || {{\nif in_own_process(\"tests::b\") {{\n{k}\n}}\n}};\nput();");
        // An import or a function that the call does not see leaves `drop` the one of the standard library.
        let dropped = format!("let put = || {{\n{k}\n}};\ndrop(put);");
        for (other, found) in [
            ("mod other {\nuse core::ptr::drop_in_place as drop;\n}\n", 0),
            ("fn other() {\nuse callbacks::drop;\n}\n", 0),
            ("mod other {\nfn drop(f: impl FnOnce()) {\nf();\n}\n}\n", 0),
            ("use std::mem::drop;\n", 0),
            ("use callbacks::drop;\n", 1),
            ("fn drop(f: impl FnOnce()) {\nf();\n}\n", 1),
        ] {
            assert_eq!(pair(&format!("{LOCKS}{other}"), k, &dropped), found, "{other}");
        }
        assert_eq!(with(&own_process), 0, "in a process of its own");
        assert_eq!(with("let put = |key: &str| {\nlet late = || prime(&file(key), bytes, read);\n};\nput(\"k\");"), 0);
        assert_eq!(with(&format!("list.iter().for_each(|_| {k});").replace(";)", ")")), 1, "a closure without a name");
        let closure = format!("|| {}", k.trim_end_matches(';'));
        assert_eq!([with(&format!("let unused = Some({closure});")), with(&format!("run(Some({closure}));"))], [0, 1], "one in a `Some`");
    }

    #[test]
    fn a_key_given_to_a_function_by_its_path_is_followed() {
        let kit = LOCKS.split_once("static TURN").unwrap().0.replace("fn file", "pub fn file");
        let kit = format!("mod kit {{\nuse super::*;\n{kit}}}\n");
        let k = "prime(&kit::file(\"k\"), bytes, read);";
        assert_eq!(pair(&kit, k, k), 1);
        assert_eq!(pair(&kit, k, &k.replace("kit::file(", "self::kit::file::<u8>(")), 1);
        assert_eq!(pair(&kit, k, &k.replace("\"k\"", "\"other\"")), 0);
    }

    #[test]
    fn functions_of_one_name_in_two_modules_are_told_apart() {
        let file = LOCKS.split_once("static TURN").unwrap().0;
        let module = |name: &str, key: &str, call: &str| {
            format!(
                "mod {name} {{\nuse super::*;\nfn made() -> PlacedDocument {{\nPlacedDocument {{ key: \"{key}\".into(), width: 1.0 }}\n}}\n\
                 pub fn seed() {{\nprime(&file(\"{key}\"), bytes, read);\n}}\n#[test]\nfn in_{name}() {{\n{call}\n}}\n}}\n"
            )
        };
        let two = |key: &str, call: &str, other: &str| hits(&format!("{file}{}{}", module("a", "k", call), module("b", key, other))).len();
        for call in ["seed();", "self::seed();", "prime(&made(), bytes, read);"] {
            assert_eq!([two("k", call, call), two("other", call, call)], [1, 0], "{call}");
        }
        assert_eq!(two("other", "seed();", "super::a::seed();"), 1, "the function of the other module");
    }

    #[test]
    fn a_key_after_generic_arguments_is_followed() {
        let put = format!("{LOCKS}fn put<T>(key: &str) {{\n    prime(&file(key), bytes, read);\n}}\n");
        assert_eq!(pair(&put, "put::<u8>(\"k\");", "put::<Vec<u8>>(\"k\");"), 1);
        assert_eq!(pair(LOCKS, "prime::<u8>(&file::<u8>(\"k\"), bytes, read);", "prime(&file(\"k\"), bytes, read);"), 1);
    }

    #[test]
    fn a_change_of_either_test_or_of_the_function_between_them_counts() {
        let hit = hits(SHARED).remove(0);
        for (line, changed) in [(8, true), (14, true), (18, true), (22, true), (30, false)] {
            assert_eq!(touches(&hit, Some(&BTreeSet::from([line]))), changed, "line {line}");
        }
    }

    #[test]
    fn a_hit_fails_the_check_and_an_allow_with_a_reason_exempts_it() {
        assert!(finish(&hits(SHARED), 0, 1, "main").is_err());
        let line = "    let art = place";
        let allowed = SHARED.replace(line, &format!("    // test-lint: allow cache-key both tests cache one shared read\n{line}"));
        assert!(hits(&allowed).is_empty());
    }
}
