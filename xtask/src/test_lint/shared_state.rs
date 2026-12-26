//! The `shared-state` rule: a test that changes a setting of the whole process while the tests
//! beside it can read it.
//!
//! The pull request gate runs each test in a process of its own. The Windows and FreeBSD runs use
//! `cargo test`, where the tests of one binary are threads of one process and run side by side, so
//! these tests fail only there. The rule reads the calls of [`SETTERS`] in a test, those of a
//! `Drop` it declares included, the hyphenation exceptions given to `set_pref` or `prefs.set`, and,
//! in an integration test, `i18n::set_current` with another language than English. The unit tests of
//! the app each have a language of their own.
//!
//! These are not reported:
//!
//! - A test that holds a lock or a guard at the change: a local with what a call with the word
//!   `steady`, `serial`, `lock` or `turn` in its name gives, or a local that starts with `_` with
//!   what another function gives (`let _adding = adding_fonts();`). Such a function of the file has
//!   to give a `…Guard`, or lock and give a type of its own, and one of another file must not be
//!   named after a folder or a file, or read one of the settings. The local has to hold the guard
//!   itself: `let old = *LOCK.lock().unwrap();` keeps a copy and unlocks. For a change in a `Drop`,
//!   the guard is declared before the value that is dropped, so that it goes away after it, and for
//!   one in a closure that a local holds, it is there where the test uses the closure.
//! - A test that runs in a process of its own (`in_own_process`), as `shared-color` reads it, an
//!   ignored one, and the only test of a file in the `tests` folder itself.
//! - A call that sets the value in use again, such as
//!   `set_hyphenation_exceptions(&hyphenation_exceptions())`.
//! - A call that the test never runs: in a function or closure that it does not call, a `Drop` of a
//!   type that it does not make, or `stringify!`.
//! - A change made through a function outside the test. `shared-color` reports the color settings.

use super::document_date::Span;
use super::shared_process::{anywhere_in, borrowed, copied, expected_to_fail, ignored, isolated};
use super::{
    File, Hit, Rule, TestFn, calls_at, contains, enclosing_open, find_all, in_stringify, is_ident, item_at, matching, norm, skip_ws, statement_end,
    statement_start, words,
};

/// How many functions that a test declares a change is followed through.
const FUEL: usize = 4;

/// The functions that replace a setting of the whole process, and the function that reads it.
const SETTERS: &[(&str, &str)] = &[
    ("set_hyphenation_exceptions", "hyphenation_exceptions"),
    ("set_trim_inner_lobes", "trims_inner_lobes"),
    ("set_user_font_dirs", "user_font_dirs"),
    ("proof::set_view", "view"),
    ("packs::set_backend", "backend"),
    ("safe_mode::set_active", "active"),
    ("safe_mode::set_disabled", "disabled"),
];

const LANGUAGE: &str = "i18n::set_current";

/// The preference that `set_hyphenation_exceptions` passes on.
const EXCEPTIONS: &[u8] = b"\"hyphenationExceptions\"";

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let last = |path: &str| contains(&file.m, path.rsplit("::").next().unwrap_or(path).as_bytes());
    if !SETTERS.iter().any(|(setter, _)| last(setter)) && !last(LANGUAGE) && !contains(file.src, EXCEPTIONS) {
        return vec![];
    }
    let unit = file.path.contains("/src/");
    // A file in the `tests` folder itself is a program of its own, unless it has modules in other files.
    let inline = |at: usize| file.m[at..].iter().find(|c| matches!(c, b'{' | b';')) == Some(&b'{');
    let program = file.path.split_once("/tests/").is_some_and(|(_, name)| !name.contains('/'))
        && words(&file.m, b"mod", 0, file.m.len()).into_iter().all(inline);
    if !unit && program && file.tests.len() < 2 {
        return vec![];
    }
    let mut hits = vec![];
    for t in file.tests.iter().filter(|t| !ignored(file, t)) {
        let changes = SETTERS.iter().flat_map(|&(setter, reader)| changes(file, t, setter, reader));
        let languages = changes_of_language(file, t).into_iter().filter(|_| !unit);
        let changes = changes.chain(languages).chain(preferences(file, t));
        let alone = |&place: &Span| !isolated(file, t, place.0) && !guarded(file, t, t.open, place);
        let changes = changes.filter(|&at| !isolated(file, t, at) && runs(file, t, at, false, FUEL).iter().any(alone));
        let Some(at) = changes.min() else { continue };
        let note = "changes a setting of the whole process that the tests beside it read".to_owned();
        hits.push(anywhere_in(file, t, file.hit(at, Rule::SharedState, &t.name, note)));
    }
    hits
}

/// The calls of the function `path` in `t`, each with its arguments.
fn calls(file: &File, t: &TestFn, path: &str) -> Vec<(usize, String)> {
    let m = &file.m;
    let (module, name) = path.rsplit_once("::").unwrap_or(("", path));
    words(m, name.as_bytes(), t.open, t.close)
        .into_iter()
        .filter_map(|at| {
            let open = skip_ws(m, at + name.len());
            let close = matching(m, open).filter(|_| m[open] == b'(')?;
            let head = m[..at].trim_ascii_end();
            // A method and a function that the test declares are others, and `stringify!` calls none.
            let other = head.ends_with(b".") || head.ends_with(b"fn") || !module.is_empty() && !norm_end(head).ends_with(&format!("{module}::"));
            let other = other || in_stringify(m, t.open, t.close, at);
            (!other).then(|| (at, file.src_norm((open + 1, close))))
        })
        .collect()
}

/// The path in front of a name, `head` being all the code before it.
fn norm_end(head: &[u8]) -> String {
    let len = head.iter().rev().take_while(|&&c| is_ident(c) || c == b':').count();
    norm(&head[head.len() - len..])
}

/// The calls of `setter` in `t` that do not set what `reader` reads.
fn changes(file: &File, t: &TestFn, setter: &str, reader: &str) -> Vec<usize> {
    let read = format!("{reader}()");
    calls(file, t, setter).into_iter().filter(|(_, value)| after_path(value, &read) != Some("")).map(|(at, _)| at).collect()
}

/// What follows `last` in the argument `value`, when that starts with `last`, whatever module its
/// path names, or with a reference to it: not `!last`, or `last` in a part of the value.
fn after_path<'v>(value: &'v str, last: &str) -> Option<&'v str> {
    let value = value.trim_end_matches(',').trim_start_matches('&');
    let (path, rest) = value.split_once(last)?;
    ((path.is_empty() || path.ends_with("::")) && path.bytes().all(|c| is_ident(c) || c == b':')).then_some(rest)
}

/// The calls in `t` that make the interface another language than English. A value without a
/// language in it, such as a local, can be the language in use before.
fn changes_of_language(file: &File, t: &TestFn) -> Vec<usize> {
    let english = |value: &str| {
        let code = after_path(value, "from_code(\"en\")");
        after_path(value, "Lang::EN") == Some("") || code.is_some_and(|rest| rest == ".unwrap()" || rest.starts_with(".expect("))
    };
    calls(file, t, LANGUAGE).into_iter().filter(|(_, value)| value.contains("Lang::") && !english(value)).map(|(at, _)| at).collect()
}

/// The places in `t` that give the hyphenation exceptions preference words: `set_pref` with its
/// key, and `prefs.set`.
fn preferences(file: &File, t: &TestFn) -> Vec<usize> {
    let m = &file.m;
    let empty = [",\"\"", ",json!(\"\")", ",\"value\":\"\"", ":\"\"", ",\"value\":json!(\"\")"];
    let sets = |key: &usize| {
        let mut outer = enclosing_open(m, *key);
        while let Some(open) = outer.filter(|&open| open > t.open) {
            let head = m[..open].trim_ascii_end();
            let Some(close) = matching(m, open).filter(|_| m[open] == b'(' && !head.ends_with(b"!")) else {
                outer = enclosing_open(m, open);
                continue;
            };
            let command =
                [&b"execute"[..], b"run"].iter().any(|run| head.ends_with(run)) && file.src_norm((open + 1, close)).starts_with("\"prefs.set\"");
            let value = file.src_norm((key + EXCEPTIONS.len(), close));
            return (command || head.ends_with(b"set_pref"))
                && !expected_to_fail(m, (open, close))
                && !empty.iter().any(|text| value.starts_with(text));
        }
        false
    };
    let keys = find_all(&file.src[t.open..t.close], EXCEPTIONS).map(|p| t.open + p).filter(|&key| m[key] == b'"');
    keys.filter(|&key| !in_stringify(m, t.open, t.close, key)).filter(sets).collect()
}

/// Where `t` runs the code at `at`: from where on a guard has to be there, and until where. Code
/// that `t` never runs has no place, such as the one in a function that it declares and does not
/// call. A `Drop` that it declares runs where a value of its type goes away, which is where the
/// value at `at` does when it is `kept`. Another trait's method can run until the end of `t`.
fn runs(file: &File, t: &TestFn, at: usize, kept: bool, fuel: usize) -> Vec<Span> {
    let (m, exec) = (&file.m, &file.exec);
    if exec[at] == m[at] {
        let (start, end) = (skip_ws(exec, statement_start(exec, t.open + 1, at)), statement_end(exec, at));
        // A closure (`let make = || Clear;`) makes the value, or the change, where the test calls it.
        if let Some((name, let_at, value)) = closure_around(exec, t.open + 1, at).filter(|&(_, let_at, _)| !kept || let_at == start) {
            // It can take a lock of its own.
            if !kept && guarded(file, t, value, (at, at)) {
                return vec![];
            }
            let Some(fuel) = fuel.checked_sub(1) else { return vec![] };
            let end = statement_end(exec, let_at);
            let uses = words(exec, name.as_bytes(), end, dropped_at(exec, &name, end, t.close));
            // `s.set()`, `other::set()` and the field in `Frame { set: 1 }` are not the closure `set`.
            let named = |at: usize| {
                !matches!(exec[at - 1], b'.' | b':')
                    && exec.get(skip_ws(exec, at + name.len())) != Some(&b':')
                    && !in_stringify(exec, end, t.close, at)
            };
            let mut uses = uses.into_iter().filter(|&at| named(at)).peekable();
            if kept || uses.peek().is_some() {
                return uses.flat_map(|at| runs(file, t, at, kept, fuel)).collect();
            }
        }
        // A guard can be a part of the value: its `drop` runs before that part goes away.
        return match kept_in(exec, start) {
            Some(name) if kept && name != "_" => vec![(end, dropped_at(exec, &name, end, t.close).max(end))],
            // Something else can hold the value until the end: `resets.push(Clear)`.
            None if kept => vec![(at, t.close)],
            _ => vec![(at, at)],
        };
    }
    let Some(fuel) = fuel.checked_sub(1) else { return vec![] };
    let items = words(m, b"fn", t.open, at).into_iter().chain(words(m, b"macro_rules", t.open, at));
    let items = items.filter_map(|start| item_at(m, start).map(|(name, _, open, close)| (start, name, open, close)));
    let Some((start, name, open, close)) = items.filter(|&(_, _, open, close)| open < at && at < close).max() else { return vec![] };
    let head = enclosing_open(m, start).filter(|&open| open > t.open).map_or(&[][..], |open| &m[statement_start(m, t.open + 1, open)..open]);
    let type_after = |word: &[u8]| {
        let at = words(head, word, 0, head.len()).pop()?;
        let name = head[at + word.len()..].trim_ascii_start();
        Some(&name[..name.iter().take_while(|&&c| is_ident(c)).count()]).filter(|name| !name.is_empty())
    };
    let Some(of) = type_after(b"for") else {
        let own = type_after(b"impl");
        let uses = words(m, name, t.open, t.close).into_iter().filter(|&at| {
            // `Session::new()` runs no `new` of another type.
            let owner = norm_end(&m[..at]);
            let owner = owner.strip_suffix("::").map(|path| path.rsplit("::").next().unwrap_or(path).as_bytes());
            !(start..close).contains(&at) && owner.is_none_or(|owner| owner == b"Self" || own.is_none_or(|own| own == owner))
        });
        // The caller keeps what a function gives it.
        let kept = kept && contains(&m[start..open], b"->");
        return uses.flat_map(|at| runs(file, t, at, kept, fuel)).collect();
    };
    let mut made = words(m, of, t.open, t.close).into_iter().filter(|&at| !declares(m, t.open + 1, at));
    if name != b"drop" || words(head, b"Drop", 0, head.len()).is_empty() {
        return made.next().map(|_| (t.close, t.close)).into_iter().collect();
    }
    made.flat_map(|at| runs(file, t, at, true, fuel)).collect()
}

/// Whether the name at `at` is in the declaration of a type, or in the head of an `impl`.
fn declares(m: &[u8], from: usize, at: usize) -> bool {
    let head = |at: usize| {
        let start = skip_ws(m, statement_start(m, from, at));
        let words = m[start..at].split(|c| !is_ident(*c));
        words.into_iter().any(|word| [&b"struct"[..], b"enum", b"type", b"impl"].contains(&word))
    };
    let block = enclosing_open(m, at).filter(|&open| open > from && m[open] == b'{');
    let fields = block.is_some_and(|open| {
        let start = skip_ws(m, statement_start(m, from, open));
        [&b"struct"[..], b"enum"].iter().any(|word| !words(m, word, start, open).is_empty())
    });
    head(at) || fields
}

/// The local that holds the innermost closure with `at` in it, after `from`, with where its `let` and
/// its value start. A closure given to a call is not one: `let done = run(|| …);`.
fn closure_around(m: &[u8], from: usize, at: usize) -> Option<(String, usize, usize)> {
    let mut inner = at;
    loop {
        let start = skip_ws(m, statement_start(m, from, inner));
        if let Some(name) = kept_in(m, start).filter(|name| !name.is_empty() && name != "_")
            && let Some(equals) = m[start..inner].iter().position(|&c| c == b'=')
        {
            let value = skip_ws(m, start + equals + 1);
            let given = &m[value..inner.max(value)];
            if given.strip_prefix(b"move").map_or(given, <[u8]>::trim_ascii_start).starts_with(b"|") {
                return Some((name, start, value));
            }
        }
        inner = enclosing_open(m, inner).filter(|&open| open >= from)?;
    }
}

/// The `{` of the innermost braces around `at`.
fn enclosing_brace(m: &[u8], at: usize) -> Option<usize> {
    let mut open = enclosing_open(m, at)?;
    while m[open] != b'{' {
        open = enclosing_open(m, open)?;
    }
    Some(open)
}

/// The statement after `from` with `at` in it. The statement with a struct literal is the one of its
/// fields too (`let _reset = Reset { _lock: LOCK.lock().unwrap() };`), and an `if`, `for`, `while` or
/// `match` ends with its last block.
fn statement(m: &[u8], from: usize, at: usize) -> Span {
    let mut inner = at;
    let start = loop {
        let start = skip_ws(m, statement_start(m, from, inner));
        // A field in front of `inner`: a name with one `:`.
        let text = m[start..inner].trim_ascii_start();
        let text = text.strip_prefix(b",").map_or(text, <[u8]>::trim_ascii_start);
        let name = text.iter().take_while(|&&c| is_ident(c)).count();
        let after = text[name..].trim_ascii_start();
        let field = name > 0 && after.starts_with(b":") && !after.starts_with(b"::");
        match enclosing_brace(m, inner).filter(|&open| field && open >= from) {
            Some(open) => inner = open,
            None => break start,
        }
    };
    let block = enclosing_brace(m, start).and_then(|open| matching(m, open)).unwrap_or(m.len());
    let mut end = statement_end(m, start).min(block);
    let word = &m[start..start + m[start..].iter().take_while(|&&c| is_ident(c)).count()];
    if [&b"if"[..], b"for", b"while", b"match"].contains(&word) {
        let mut at = start;
        while at < end {
            let Some(close) = matching(m, at) else {
                at += 1;
                continue;
            };
            let next = m[close + 1..end.max(close + 1)].trim_ascii_start();
            // `if let Fake { lock } = …` has braces in its pattern, and `if unsafe { … } && … {` in its
            // condition.
            let goes_on = [&b"else"[..], b"in ", b"&&"].iter().any(|word| next.starts_with(word))
                || next.first().is_some_and(|c| matches!(c, b'=' | b'|' | b'.' | b'{'));
            if m[at] == b'{' && !goes_on {
                end = close + 1;
            }
            at = close + 1;
        }
    }
    (start, end)
}

/// The local that the statement at `from` declares.
fn kept_in(m: &[u8], from: usize) -> Option<String> {
    let name = m[from..].strip_prefix(b"let ").map(|rest| rest.strip_prefix(b"mut ").unwrap_or(rest))?;
    Some(String::from_utf8_lossy(&name[..name.iter().take_while(|&&c| is_ident(c)).count()]).into_owned())
}

/// Where the local `name`, declared in the statement that ends at `end`, goes away: at its `drop`,
/// or at the end of its block.
fn dropped_at(m: &[u8], name: &str, end: usize, to: usize) -> usize {
    let block = enclosing_open(m, end).and_then(|open| matching(m, open)).unwrap_or(to);
    let drops = words(m, b"drop", end, block).into_iter().filter(|&at| {
        let open = skip_ws(m, at + "drop".len());
        matching(m, open).is_some_and(|close| norm(&m[open + 1..close]) == name) && !in_stringify(m, end, block, at)
    });
    drops.min().unwrap_or(block)
}

/// Whether the call of the name at `at`, in the statement `from..end`, gives the local of that
/// statement what it returns: not a part or a copy of it, which leaves the guard to the statement.
fn whole(m: &[u8], at: usize, (from, end): Span) -> bool {
    let name = |at: usize| at + m[at..].iter().take_while(|&&c| is_ident(c)).count();
    let Some(mut after) = matching(m, skip_ws(m, name(at))).map(|close| skip_ws(m, close + 1)) else { return true };
    // `.unwrap()`, `?` and `.await` hand on the guard.
    while after < end {
        let method = skip_ws(m, after + 1);
        let called = &m[method..name(method)];
        after = match m[after] {
            b'?' => skip_ws(m, after + 1),
            b'.' if called == b"await" => skip_ws(m, name(method)),
            b'.' if [&b"unwrap"[..], b"expect", b"unwrap_or_else", b"ok", b"map_err"].contains(&called) => {
                let Some(close) = matching(m, skip_ws(m, name(method))) else { return false };
                skip_ws(m, close + 1)
            }
            b'.' | b'[' => return false,
            _ => break,
        };
    }
    // The start of the expression: `crate::LOCK.get_or_init(…)` in front of `.lock()`.
    let mut start = at;
    loop {
        let before = m[from..start].trim_ascii_end();
        start = match before.last() {
            Some(b'.') => from + before[..before.len() - 1].trim_ascii_end().len(),
            Some(b')') => match enclosing_open(m, from + before.len() - 1).filter(|&open| open > from) {
                Some(open) => open,
                None => break,
            },
            Some(&c) if before.len() == start - from && (is_ident(c) || c == b':') => start - 1,
            _ => break,
        };
    }
    let before = &m[from..start];
    // `count(&LOCK.lock().unwrap())` lends the guard to the call.
    let lent = borrowed(before) && enclosing_open(m, start).is_some_and(|open| open > from);
    !copied(before) && !lent
}

/// Whether `t` can hold back the tests beside it from `from` to `to`: after `since`, it holds what
/// something that locks gives it, or what a function gives it in a local that starts with `_`.
fn guarded(file: &File, t: &TestFn, since: usize, (from, to): Span) -> bool {
    let m = &file.exec;
    let named = |name: &str, parts: &[&str]| name.to_ascii_lowercase().trim_end_matches('!').split('_').any(|part| parts.contains(&part));
    let locking = |from: usize, to: usize| {
        calls_at(m, from, to).into_iter().filter(|(_, name, _)| named(name, &["lock", "locked", "steady", "serial", "turn"]))
    };
    // Whether the statement with `at` in it is still there at `to`, such as the call in
    // `locked(|| …)`.
    let around = |at: usize| {
        let (start, end) = statement(m, t.open + 1, at);
        (start..end).contains(&to)
    };
    // Whether that statement keeps what the call at `at` gives in a local until `to`.
    let kept = |at: usize| {
        let (start, end) = statement(m, t.open + 1, at);
        // `Reset { _lock: LOCK.lock().unwrap() }.old` leaves the guard to the statement.
        let literal = enclosing_brace(m, at).filter(|&open| open > start).and_then(|open| matching(m, open));
        let used_up = literal.is_some_and(|close| m.get(skip_ws(m, close + 1)) == Some(&b'.'));
        kept_in(m, start).filter(|name| name != "_" && !used_up && dropped_at(m, name, end, t.close) >= to && whole(m, at, (start, end)))
    };
    let head = |open: usize| norm(&m[statement_start(m, 0, open)..open]);
    let takes_self = |name: &str, open: usize| {
        let head = head(open);
        let params = head.split_once(&format!("fn{name}")).and_then(|(_, rest)| rest.split_once('('));
        params.and_then(|(_, params)| params.split([',', ')', ':']).next()).is_some_and(|first| first.ends_with("self"))
    };
    // Whether a function (or `method`) of the file with this name gives a guard, or a type that can
    // hold a lock. When its name does not say so, it has to take the lock too.
    let own = |name: &str, method: bool, says_so: bool| {
        let own = words(m, b"fn", 0, m.len()).into_iter().filter_map(|at| item_at(m, at));
        let mut own = own.filter(|&(own, _, open, _)| own == name.as_bytes() && takes_self(name, open) == method).peekable();
        own.peek()?;
        Some(own.any(|(_, _, open, close)| {
            let head = head(open);
            let given = head.rsplit_once("->").map_or("", |(_, given)| given).trim_start_matches('(');
            let last = given.split('<').next().and_then(|path| path.rsplit("::").next()).unwrap_or_default();
            let holds = given.starts_with("impl") || last.starts_with(|c: char| c.is_ascii_uppercase()) && last != "String";
            given.contains("Guard") || holds && (says_so || locking(open, close).next().is_some())
        }))
    };
    // One of another file can.
    let guards = |name: &str| own(name, false, false).unwrap_or_else(|| !["dir", "folder", "temp", "file"].iter().any(|part| name.contains(part)));
    // `let was = s.guides_locked();` keeps a value, not a guard.
    let gives = |name: &str, method: bool, local: &str| {
        let guard = || !method || local.starts_with('_') || !named(name, &["locked"]);
        method && name == "lock" || own(name, method, true).unwrap_or_else(guard)
    };
    locking(since, from).any(|(at, name, method)| around(at) || kept(at).is_some_and(|local| gives(&name, method, &local)))
        || words(m, b"let", since, from).into_iter().any(|at| {
            let start = skip_ws(m, at + "let".len());
            let start = if m[start..].starts_with(b"mut ") { skip_ws(m, start + "mut ".len()) } else { start };
            let name = start + m[start..].iter().take_while(|&&c| is_ident(c)).count();
            let equals = skip_ws(m, name);
            // What it gives has to be there before the change.
            if m[start] != b'_' || m.get(equals) != Some(&b'=') || statement_end(m, equals) >= from {
                return false;
            }
            // A call of a function (`fonts_steady()`, `Guard::new()`), not a value of a type that
            // the test makes itself (`Clear`, `Reset(before)`).
            let value = skip_ws(m, equals + 1);
            let open = value + m[value..].iter().take_while(|&&c| is_ident(c) || c == b':').count();
            let callee = String::from_utf8_lossy(&m[value..open]);
            let name = callee.rsplit("::").next().filter(|_| m.get(open) == Some(&b'(')).unwrap_or_default();
            // `Session::new()` holds nothing back, and neither does the value in use before.
            let made = ["new", "default"].contains(&name) && !["Guard", "Lock"].iter().any(|part| callee.contains(part));
            let read = name == "current" || SETTERS.iter().any(|&(_, reader)| reader == name);
            name.starts_with(|c: char| c.is_ascii_lowercase())
                && !made
                && !read
                && !callee.contains("Dir::")
                && guards(name)
                && kept(open - name.len()).is_some()
        })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn found(path: &str, src: &str) -> Vec<(usize, String)> {
        let hits = lint_file(path, src, &Ctx::default());
        hits.into_iter().filter(|h| h.rule.id() == "shared-state").map(|h| (h.line, h.test)).collect()
    }

    /// The lines of the hits in a unit test with `body`.
    fn unit(body: &str) -> Vec<usize> {
        found("crates/x/src/tests.rs", &format!("#[test]\nfn t() {{\n{body}\n}}\n")).into_iter().map(|(line, _)| line).collect()
    }

    const CLEAR: &str = "struct Clear;\nimpl Drop for Clear {\nfn drop(&mut self) {\nvectorcraft_text::set_hyphenation_exceptions(\"\");\n}\n}\n\
         let _clear = Clear;\n";

    /// [`CLEAR`] with a function that makes the value, which nothing calls yet.
    const MAKE: &str = "struct Clear;\nimpl Drop for Clear {\nfn drop(&mut self) {\nvectorcraft_text::set_hyphenation_exceptions(\"\");\n}\n}\n\
         fn make() -> Clear {\nClear\n}\n";

    #[test]
    fn a_changed_setting_without_a_guard_is_found() {
        for (body, line) in [
            (format!("{CLEAR}set_pref(&mut s, \"hyphenationExceptions\", json!(\"a-b\"));"), 6),
            ("vectorcraft_render::proof::set_view(cmyk());\nassert_eq!(drawn(), 1);".to_owned(), 3),
            ("let _ = made();\nlet _reset = Reset(1);\nsafe_mode::set_active(Some(Source::Flag));".to_owned(), 5),
            ("packs::set_backend(Some(fake.clone()));\nassert!(offered());".to_owned(), 3),
            ("set_pref(&mut s, \"hyphenationExceptions\", json!(\"\"));\nset_pref(&mut s, \"hyphenationExceptions\", json!(\"a-b\"));".to_owned(), 4),
            ("s.execute(\"prefs.set\", &json!({\"key\": \"hyphenationExceptions\", \"value\": \"a-b\"})).unwrap();".to_owned(), 3),
            ("let _dir = tempfile::tempdir().unwrap();\nproof::set_view(cmyk());".to_owned(), 4),
            ("let _session = Session::new();\nproof::set_view(cmyk());".to_owned(), 4),
            ("proof::set_view(cmyk());\nlet _serial = serial();".to_owned(), 3),
            ("drop(LOCK.lock().unwrap());\nproof::set_view(cmyk());".to_owned(), 4),
            ("let _ = LOCK.lock().unwrap();\nproof::set_view(cmyk());".to_owned(), 4),
            ("let one = LOCK.lock().unwrap();\ndrop(one);\nproof::set_view(cmyk());".to_owned(), 5),
            ("{\nlet _one = serial();\n}\nproof::set_view(cmyk());".to_owned(), 6),
            ("{\nlet _one = serial();\nproof::set_view(cmyk());\n}\nproof::set_view(rgb());".to_owned(), 7),
            (format!("let one = LOCK.lock().unwrap();\n{CLEAR}drop(one);"), 7),
            (format!("let one = LOCK.lock().unwrap();\n{CLEAR}let _text = stringify!(drop(_clear));\ndrop(one);"), 7),
            // The guard, declared after the value that is dropped, goes away before it.
            (format!("{CLEAR}let fonts = steady_fonts(db);"), 6),
            (format!("{CLEAR}let _serial = LOCK.lock().unwrap();"), 6),
            // The local holds a copy or a part of what is locked, not the guard.
            ("let old = *LOCK.lock().unwrap();\nproof::set_view(cmyk());".to_owned(), 4),
            ("let old = LOCK.lock().unwrap().clone();\nproof::set_view(cmyk());".to_owned(), 4),
            ("let old = count(&LOCK.lock().unwrap());\nproof::set_view(cmyk());".to_owned(), 4),
            ("let _previous = hyphenation_exceptions();\nset_hyphenation_exceptions(\"a-b\");".to_owned(), 4),
            ("let time = clock();\nproof::set_view(cmyk());".to_owned(), 4),
            // Not the value in use, but another one made from it.
            ("set_trim_inner_lobes(!trims_inner_lobes());".to_owned(), 3),
            ("fn set() {\nproof::set_view(cmyk());\n}\nset();".to_owned(), 4),
            ("let _ = catch_unwind(|| {\nproof::set_view(cmyk());\n});".to_owned(), 4),
            ("let _done = set_pref(&mut s, \"hyphenationExceptions\", json!(\"a-b\"));".to_owned(), 3),
            (CLEAR.replace("let _clear = Clear;", "let make = || Clear;\nlet _clear = make();\nlet _serial = LOCK.lock().unwrap();"), 6),
            // The value that a function of the test makes goes away after the guard.
            (format!("{MAKE}let serial = LOCK.lock().unwrap();\nlet _clear = make();\ndrop(serial);"), 6),
            (format!("{MAKE}let serial = LOCK.lock().unwrap();\nlet mut resets = vec![];\nresets.push(Clear);\ndrop(serial);"), 6),
            ("let was = s.guides_locked();\nproof::set_view(cmyk());".to_owned(), 4),
            ("let old = Reset { old: 1, _lock: LOCK.lock().unwrap() }.old;\nproof::set_view(cmyk());".to_owned(), 4),
            // The guard goes away with the block of the `if`.
            ("if let Ok(mut seen) = SEEN.lock() {\nseen.push(1);\n}\nproof::set_view(cmyk());".to_owned(), 6),
            // The closure runs after the guard is gone.
            ("let serial = LOCK.lock().unwrap();\nlet set = || proof::set_view(cmyk());\ndrop(serial);\nset();".to_owned(), 4),
            ("impl Plugin for Fake {\nfn run(&self) {\nproof::set_view(cmyk());\n}\n}\ns.add(Fake);".to_owned(), 5),
        ] {
            assert_eq!(unit(&body), [line], "{body}");
        }
        let language = "#[test]\nfn a() {\ni18n::set_current(Lang::from_code(\"de\").unwrap());\nassert_eq!(tr(\"Open\"), \"X\");\n}\n";
        let other = "#[test]\nfn b() {\nassert_eq!(tr(\"Open\"), \"Open\");\n}\n";
        assert_eq!(found("crates/x/tests/menu.rs", &format!("{language}{other}")), [(3, "a".to_owned())]);
        assert_eq!(found("crates/x/tests/menu.rs", language), [], "the only test of its process");
        assert_eq!(found("crates/x/tests/it/menu.rs", language), [(3, "a".to_owned())], "a module of a program with other tests");
        assert_eq!(found("crates/x/tests/menu.rs", &format!("mod other;\n{language}")), [(4, "a".to_owned())], "a program with modules");
        let helpers = format!("mod helpers {{\npub fn one() {{}}\n}}\n{language}");
        assert_eq!(found("crates/x/tests/menu.rs", &helpers), [], "the only test of a file with a module in it");
        let file = |guard: &str| format!("{guard}#[test]\nfn t() {{\nlet _turn = one();\nproof::set_view(cmyk());\n}}\n");
        let own = "fn one() -> RwLockWriteGuard<'static, ()> {\nFONTS.write().unwrap()\n}\n";
        assert_eq!(found("crates/x/src/tests.rs", &file(own)), [], "a function that locks");
        let value = file("fn one() -> u8 {\n*LOCK.lock().unwrap()\n}\n");
        assert_eq!(found("crates/x/src/tests.rs", &value), [(7, "t".to_owned())], "one that keeps no lock");
        let named =
            |given: &str| format!("fn turn() -> {given} {{\none()\n}}\n#[test]\nfn t() {{\nlet one = turn();\nproof::set_view(cmyk());\n}}\n");
        assert_eq!(found("crates/x/src/tests.rs", &named("f64")), [(7, "t".to_owned())], "a number with the name of a guard");
        assert_eq!(found("crates/x/src/tests.rs", &named("crate::testing::Turn")), [], "a type that can hold a lock");
        let method = format!("impl History {{\nfn turn(&self) -> u64 {{\n1\n}}\n}}\n{}", named("(Turn, FontDb)"));
        assert_eq!(found("crates/x/src/tests.rs", &method), [], "a method is another function");
        assert_eq!(found("crates/x/src/tests.rs", &format!("{language}{other}")), [], "a unit test has a language of its own");
    }

    #[test]
    fn a_guarded_change_and_the_value_in_use_pass() {
        for body in [
            format!("let _adding = adding_fonts();\n{CLEAR}"),
            format!("let _serial = LOCK.lock().unwrap();\n{CLEAR}"),
            "let mut one = LOCK.lock().unwrap();\nproof::set_view(cmyk());\ndrop(one);".to_owned(),
            "with_lock(|| {\nproof::set_view(cmyk());\n});".to_owned(),
            format!("let _guard = crate::testutil::Inputs::changing();\n{CLEAR}"),
            format!("let fonts = steady_fonts(db);\n{CLEAR}"),
            format!("let one = LOCK.lock().unwrap();\n{CLEAR}drop(_clear);\ndrop(one);"),
            "let one = &mut *LOCK.lock().unwrap();\nproof::set_view(cmyk());".to_owned(),
            "let one = LOCK.lock().unwrap_or_else(PoisonError::into_inner);\nproof::set_view(cmyk());".to_owned(),
            "let _one = serial!();\nproof::set_view(cmyk());".to_owned(),
            "if let Ok(_one) = LOCK.lock() {\nproof::set_view(cmyk());\n}".to_owned(),
            "let _reset = Reset { old: 1, _lock: LOCK.lock().unwrap() };\nproof::set_view(cmyk());".to_owned(),
            "for Case { view, name } in CASES.lock().unwrap().iter() {\nproof::set_view(view);\n}".to_owned(),
            "let turn = GATE.turn();\nproof::set_view(cmyk());\ndrop(turn);".to_owned(),
            "let serial = serial();\nlet view = || proof::set_view(cmyk());\nview();\ndrop(serial);\nassert_eq!(frame, Frame { view: 1 });".to_owned(),
            "let set = || proof::set_view(cmyk());\nlet _serial = serial();\nset();".to_owned(),
            "let set = || {\nlet _one = serial();\nproof::set_view(cmyk());\n};\nset();".to_owned(),
            CLEAR.replace("let _clear = Clear;", "let _clear = Clear(LOCK.lock().unwrap());"),
            format!("{MAKE}let serial = LOCK.lock().unwrap();\nlet clear = make();\ndrop(clear);\ndrop(serial);"),
            CLEAR.replace("let _clear = Clear;", "let make = || Clear;\nlet _serial = LOCK.lock().unwrap();\nlet _clear = make();"),
            "impl Fake {\nfn new() -> Fake {\nproof::set_view(cmyk());\nFake\n}\n}\nlet s = Session::new();\nlet _one = serial();\nlet fake = Fake::new();"
                .to_owned(),
            // The test runs none of these.
            "let text = stringify!(proof::set_view(cmyk()));".to_owned(),
            "let text = stringify!(set_pref(&mut s, \"hyphenationExceptions\", json!(\"a-b\")));".to_owned(),
            "fn set() {\nproof::set_view(cmyk());\n}".to_owned(),
            "let _set = || proof::set_view(cmyk());".to_owned(),
            CLEAR.replace("let _clear = Clear;", "let clear = 1;"),
            format!("if !crate::tests::in_own_process(\"t\") {{\nreturn;\n}}\n{CLEAR}"),
            "vectorcraft_text::set_hyphenation_exceptions(&vectorcraft_text::hyphenation_exceptions());".to_owned(),
            "view.set_active(None);\nregistry::set_active(None);\nset_view(1);".to_owned(),
            "s.execute(\"prefs.get\", &json!({\"key\": \"hyphenationExceptions\"})).unwrap();".to_owned(),
            "s.execute(\"prefs.set\", &json!({\"key\": \"hyphenationExceptions\", \"value\": 1})).unwrap_err();".to_owned(),
        ] {
            assert!(unit(&body).is_empty(), "{body}");
        }
        let english = "#[test]\nfn a() {\ni18n::set_current(i18n::Lang::EN);\n}\n#[test]\nfn b() {\ni18n::set_current(i18n::Lang::EN);\n}\n";
        assert_eq!(found("crates/x/tests/menu.rs", english), []);
        let restored = english.replace("i18n::Lang::EN", "before");
        assert_eq!(found("crates/x/tests/menu.rs", &restored), [], "the language in use before");
        let code = english.replace("i18n::Lang::EN", "Lang::from_code(\"en\").unwrap()");
        assert_eq!(found("crates/x/tests/menu.rs", &code), [], "English by its code");
        let ignored = format!("#[test]\n#[ignore = \"slow\"]\nfn t() {{\n{CLEAR}}}\n");
        assert_eq!(found("crates/x/src/tests.rs", &ignored), []);
    }

    #[test]
    fn a_reason_allows_the_change_and_a_bare_hit_fails_the_run() {
        let src = format!("fn other() {{}}\n#[test]\nfn t() {{\n{CLEAR}set(1);\n}}\n");
        let hits = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
        let hit = hits.iter().find(|h| h.rule.id() == "shared-state").unwrap();
        assert!(touches(hit, Some(&[11].into())), "the line that sets it");
        assert!(!touches(hit, Some(&[1].into())), "another function");
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("shared-state") && failed.contains("in_own_process"), "{failed}");
        let allowed = src.replace("vectorcraft_text::set", "// test-lint: allow shared-state no other test reads it\nvectorcraft_text::set");
        assert_eq!(found("crates/x/src/tests.rs", &allowed), []);
    }
}
