//! Tests that change what another test of the same process reads.
//!
//! The pull request gate runs each test in a process of its own. The Windows and FreeBSD runs use
//! `cargo test`, where the unit tests of a crate are threads of one process and run side by side,
//! so these tests fail only there:
//!
//! - `shared-folder`: two tests of a file that use one folder under `std::env::temp_dir()`, when
//!   one of them, or the function that makes the folder, removes it. A name that holds the process
//!   id is the same in both tests. The rule reads `temp_dir().join(…)` in a test, and in a function
//!   of the file that a test calls with the name; a name it cannot work out is not reported.
//! - `shared-color`: a unit test that assigns a document color profile, or changes Color Settings,
//!   in the process it shares. Those settings are the whole process's: `cms::with_active` keeps
//!   what its own thread reads, and every other test still converts colors through the new profile.
//!   The test that then fails is another one, so the rule reports the one that makes the change.
//!   It follows a call of the test into a function of the same file, and from there into the next
//!   one. A guard counts only for the test it names: another test that comes to it, also in a
//!   function that both call, starts the named one instead, and checks nothing itself. The rule does
//!   not follow a method called on a value, a function called through a module path other than
//!   `self` or `super`, or a function when its module has two of that name.
//!
//! A test that starts itself again in a process of its own (`in_own_process`, or `current_exe` with
//! the output or status of a `Command`, in an `if` that reads the variable or argument the child is
//! given under the same name, or in its `else`) and returns in the shared one is left out, and so
//! is an ignored one. The branch that starts the child has to be the one the shared process takes:
//! `if var_os(CHILD).is_none()`, or the `else` of `if var_os(CHILD).is_some()`. An `else if` can be
//! passed over, and a condition whose value there the rule cannot work out does not count. A test
//! whose `in_own_process` names another test does nothing in either process, so each rule says that
//! of it and counts it for no other test. A second guard that names another test has the same effect,
//! except with a helper that lets a process that a guard started go on at each guard, as that of the engine crates does.
//!
//! Two tests that hold the lock of one mutex from before they name the folder, and two that never
//! build for the same target, may share a folder. The rule follows the modules and the `use`
//! declarations of the file, those in the blocks of a test included, from the test to the mutex that
//! it names. If they do not lead to one, the path stands for the mutex as it is written, and a bare
//! `TURN` in a file with two of that name counts as two, unless a `*` can bring it in. The rule does
//! not read a `cfg` on a `use`, an item that a macro writes, what a `*` brings in from another file,
//! or a `*` of a module that another `*` brings in. Two tests that reach one mutex by two paths, one
//! of them through any of these, can be reported: write the same path in both. In `src/bin/NAME.rs`
//! and `src/bin/NAME/`, a mutex in `crate` and one of the same name in `crate::bin::NAME` count as
//! one, because a binary and a module of a library can have the same file name. Changed-lines mode
//! checks every line of the test, and of the function that makes its folder.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

use super::flow::{callables, lent, locals, path_start, plain_let, writes};
use super::os_paths::operand_boundary;
use super::random_source::captures;
use super::thread_spawn::ends_with_word;
use super::{
    CI_TARGETS, File, Hit, Rule, Target, TestFn, WINDOWS_TARGET, angle_end, block_close, bound_at, calls_at, cfg_spans_of, cfg_value, cfgs_at,
    closure_param_patterns, enclosing_open, find, find_all, in_regions, inline_module_name, is_ident, item_at, let_binding, let_pattern_end,
    matching, name_at, norm, norm_words, pattern_binds, pattern_names, skip_ws, split_args, statement_end, statement_start, unescape, words,
};

type Span = (usize, usize);

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let mut hits = shared_folders(file, module_cfgs);
    hits.extend(shared_colors(file));
    hits
}

/// The text and the end of the plain string literal at `at`.
pub(super) fn literal(file: &File, at: usize) -> Option<(String, usize)> {
    let close = find(&file.m, b"\"", at + 1).filter(|_| file.m.get(at) == Some(&b'"'))?;
    Some((unescape(std::str::from_utf8(&file.src[at + 1..close]).ok()?), close + 1))
}

/// Whether `t` runs only when someone asks for it, on every target: `#[ignore]`, not a
/// `cfg_attr` that ignores it on some.
pub(super) fn ignored(file: &File, t: &TestFn) -> bool {
    words(&file.m, b"ignore", t.attr, t.fn_at)
        .into_iter()
        .any(|at| file.m[..at].trim_ascii_end().strip_suffix(b"[").is_some_and(|before| before.trim_ascii_end().ends_with(b"#")))
}

/// The functions that start a test in a process of its own.
const GUARDS: [&[u8]; 2] = [b"in_own_process", b"in_own_process_without_env"];

/// Whether `t` starts a process before `at`, and returns in the one it shares.
fn isolated(file: &File, t: &TestFn, at: usize) -> bool {
    isolating(file, (t.open, at)).is_some()
}

/// The calls of [`GUARDS`] from `from` on that keep `at` out of the process `t` shares; empty where `t`
/// starts itself again without one. `None` where the shared process comes to `at`.
fn isolating(file: &File, (from, at): Span) -> Option<Vec<usize>> {
    let m = &file.m;
    let any = |names: &[&str], (from, to): Span| names.iter().any(|name| !words(m, name.as_bytes(), from, to).is_empty());
    // A direct return from a guard at the top of this body keeps execution from reaching `at`.
    let returns = |start: usize, (open, close): Span| {
        close < at
            && enclosing_brace(m, open) == Some(from)
            && words(m, b"return", start, close).into_iter().any(|at| enclosing_brace(m, at) == Some(open))
    };
    // `if !in_own_process(…) { … return … }` before `at`, or `if in_own_process(…) { … }` around it.
    let guarded = |child: usize| {
        let path = child - m[..child].iter().rev().take_while(|&&c| is_ident(c) || c == b':').count();
        // The call is the whole condition.
        let args = child + m[child..].iter().take_while(|&&c| is_ident(c)).count();
        let Some(open) = matching(m, args).map(|end| skip_ws(m, end + 1)).filter(|&open| open < at && m[open] == b'{') else { return false };
        let Some(close) = matching(m, open) else { return false };
        let condition = m[..path].trim_ascii_end();
        match condition.strip_suffix(b"!").map(<[u8]>::trim_ascii_end) {
            Some(head) => head.ends_with(b"if") && before_else(&head[..head.len() - 2]).is_none() && returns(open, (open, close)),
            None => condition.ends_with(b"if") && at < close,
        }
    };
    // The block that starts the test binary again, reads how it went and returns. It is a branch
    // of an `if` (or its `else`) that reads, and nothing else, a variable or an argument that the
    // child is given under the same name, and it is the one a process without them takes.
    let marked = |open: usize, close: usize| {
        // The end of the `if` block: the branch itself, or the one its `else` follows.
        let otherwise = before_else(&m[..open]);
        let then_close = match otherwise {
            Some(h) => h.len().checked_sub(1).filter(|&c| m[c] == b'}'),
            None => Some(close),
        };
        let condition = words(m, b"if", from, open)
            .into_iter()
            .rev()
            .filter_map(|iff| if_block(m, iff).map(|then_open| (iff + 2, then_open)))
            .find(|&(_, then_open)| then_close.is_some() && matching(m, then_open) == then_close);
        let Some((from, to)) = condition else { return false };
        let text = norm(&m[from..to]);
        if before_else(&m[..from - 2]).is_some() || unmarked_value(&text) != Some(otherwise.is_none()) {
            return false;
        }
        // The arguments of each call of `call`: the first one, or all of them.
        let given = |call: &str, (from, to): Span, first: bool| -> BTreeSet<String> {
            words(m, call.as_bytes(), from, to)
                .into_iter()
                .filter_map(|at| {
                    let list = skip_ws(m, at + call.len());
                    let end = matching(m, list).filter(|_| m[list] == b'(')?;
                    if first { split_args(m, list + 1, end).first().copied() } else { Some((list + 1, end)) }
                })
                .flat_map(|span| names(file, span))
                .collect()
        };
        let both = |a: &[BTreeSet<String>], b: &[BTreeSet<String>]| a.iter().any(|a| b.iter().any(|b| !a.is_disjoint(b)));
        let branch = (open, close);
        let variables = [given("var", (from, to), true), given("var_os", (from, to), true)];
        // `std::env::args().any(|a| a == NAME)` compares after the call.
        let reads = [&b"args"[..], b"args_os"].into_iter().flat_map(|call| words(m, call, from, to));
        let arguments: Vec<_> = reads.map(|at| names(file, (at, to))).collect();
        // The comparison decides alone: a closure's block holds nothing else.
        !["&&", "||", ";"].iter().any(|other| text.contains(other))
            && !any(&["if", "match"], (from, to))
            && (both(&variables, &[given("env", branch, true), given("envs", branch, false)])
                || both(&arguments, &[given("arg", branch, false), given("args", branch, false)]))
    };
    let starts_child = |exe: usize| {
        enclosing_brace(m, exe).is_some_and(|open| {
            let Some(close) = matching(m, open) else { return false };
            marked(open, close) && any(&["Command"], (open, close)) && any(&["output", "status"], (open, close)) && returns(exe, (open, close))
        })
    };
    // A `cfg` on the guard alone leaves it out of a build that still reaches `at`.
    let cfgs = if any(&["cfg", "cfg_attr"], (from, at)) { cfg_spans_of(m, file.src, true) } else { vec![] };
    let built = |guard: &usize| !cfgs.iter().any(|cfg| cfg.span.0 <= *guard && *guard <= cfg.span.1 && cfg.span.1 < at);
    let calls = GUARDS.iter().flat_map(|name| words(m, name, from, at));
    let guards: Vec<usize> = calls.filter(|guard| built(guard) && guarded(*guard)).collect();
    let isolated = !guards.is_empty() || words(m, b"current_exe", from, at).into_iter().filter(built).any(starts_child);
    isolated.then_some(guards)
}

/// The `{` of the block of the `if` at `iff`: the first one that is not inside the brackets of its
/// condition, where a closure can have a block of its own.
fn if_block(m: &[u8], iff: usize) -> Option<usize> {
    let mut at = iff + 2;
    loop {
        match m.get(at)? {
            b'{' => return Some(at),
            b'(' | b'[' => at = matching(m, at)? + 1,
            b';' | b'}' | b')' | b']' => return None,
            _ => at += 1,
        }
    }
}

/// What `head` holds before the `else` it ends with. An `if` after an `else` may not run at all.
fn before_else(head: &[u8]) -> Option<&[u8]> {
    let before = head.trim_ascii_end().strip_suffix(b"else")?;
    (!before.last().is_some_and(|&c| is_ident(c))).then(|| before.trim_ascii_end())
}

/// What a condition is in a process that is not given the variable or argument it reads, which is
/// the one that has to start the child. `condition` has no whitespace; `None` is a condition
/// written in a way that this does not work out.
fn unmarked_value(condition: &str) -> Option<bool> {
    let m = condition.as_bytes();
    if let Some(rest) = condition.strip_prefix('!') {
        return unmarked_value(rest).map(|value| !value);
    }
    if m.first() == Some(&b'(') && matching(m, 0) == Some(m.len() - 1) {
        return unmarked_value(&condition[1..m.len() - 1]);
    }
    // `let Some(_) = var_os(…)`, `matches!(var_os(…), Some(_))`, and a comparison of `var(…)` with
    // a value.
    let matched = || {
        let list = "matches!".len();
        let close = matching(m, list).filter(|&close| condition.starts_with("matches!") && close + 1 == m.len())?;
        let parts = split_args(m, list + 1, close);
        let &[(a, b), (c, d)] = parts.as_slice() else { return None };
        Some((&condition[c..d], &condition[a..b]))
    };
    if let Some((pattern, value)) = condition.strip_prefix("let").and_then(|rest| rest.split_once('=')).or_else(matched) {
        return unset_variable(value).filter(|rest| rest.is_empty()).and_then(|_| unset_is(pattern, true));
    }
    let mut depth = 0i32;
    for (at, &c) in m.iter().enumerate() {
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'=' | b'!' if depth == 0 && m.get(at + 1) == Some(&b'=') => {
                let (left, right) = (&condition[..at], &condition[at + 2..]);
                let other =
                    if unset_variable(left) == Some("") { right } else { unset_variable(right).filter(|rest| rest.is_empty()).map(|_| left)? };
                return unset_is(other, false).map(|same| same == (c == b'='));
            }
            _ => {}
        }
    }
    // The arguments of the last call, when it is the whole of `rest`.
    let last = |rest: &str, call: &str| -> Option<String> {
        let open = call.len();
        let close = matching(rest.as_bytes(), open).filter(|&close| rest.starts_with(call) && close + 1 == rest.len())?;
        Some(rest[open + 1..close].to_owned())
    };
    if let Some(rest) = unset_variable(condition) {
        let tests = [
            (".is_none", true),
            (".is_err", true),
            (".is_none_or", true),
            (".is_some", false),
            (".is_ok", false),
            (".is_some_and", false),
            (".is_ok_and", false),
        ];
        return tests.into_iter().find(|(call, _)| last(rest, call).is_some()).map(|(_, value)| value);
    }
    // `args().any(|a| a == NAME)`, and the same with `all` and `!=`. `args().skip(1)` passes over the
    // path of the program.
    let (_, rest) = call_of(condition, &["args", "args_os"]).filter(|(args, _)| args.is_empty())?;
    let rest = rest.strip_prefix(".skip(1)").unwrap_or(rest);
    let compares = |predicate: String, op: &str, value: bool| {
        let (argument, body) = predicate.strip_prefix('|')?.split_once('|')?;
        let body = body.strip_prefix('{').and_then(|body| body.strip_suffix('}')).unwrap_or(body);
        let (left, right) = body.split_once(op)?;
        // The argument itself, with a name or a string: not its length, and nothing after it.
        let plain = |side: &str| side.trim_start_matches(['&', '*']).to_owned();
        let (left, right) = (plain(left), plain(right));
        let argument = argument.trim_start_matches('&');
        let is_argument = |side: &str| side.strip_suffix(".as_str()").unwrap_or(side) == argument;
        let is_marker = |side: &str| {
            let text = side.strip_prefix('"').and_then(|text| text.strip_suffix('"')).is_some_and(|text| !text.contains('"'));
            text || (!side.is_empty() && side != argument && side.bytes().all(|c| is_ident(c) || c == b':'))
        };
        (is_argument(&left) && is_marker(&right) || is_marker(&left) && is_argument(&right)).then_some(value)
    };
    match last(rest, ".any") {
        Some(predicate) => compares(predicate, "==", false),
        None => compares(last(rest, ".all")?, "!=", true),
    }
}

/// The arguments and the rest of an expression that starts with a call of one of `names`,
/// whatever module its path names.
fn call_of<'a>(text: &'a str, names: &[&str]) -> Option<(&'a str, &'a str)> {
    let open = text.bytes().take_while(|&c| is_ident(c) || c == b':').count();
    let close = matching(text.as_bytes(), open).filter(|_| text.as_bytes()[open] == b'(')?;
    names.contains(&text[..open].rsplit("::").next()?).then(|| (&text[open + 1..close], &text[close + 1..]))
}

/// What follows the read of a variable, after the calls that keep `None` and `Err` as they are.
fn unset_variable(text: &str) -> Option<&str> {
    let (_, mut rest) = call_of(text, &["var", "var_os"])?;
    while let Some(after) = [".as_deref()", ".as_ref()", ".ok()"].iter().find_map(|call| rest.strip_prefix(call)) {
        rest = after;
    }
    Some(rest)
}

/// Whether the read of a variable that is not set gives `value`, an expression or, with `pattern`,
/// a pattern: `None` and `Err(_)`, not `Some(…)` or `Ok(…)`.
fn unset_is(value: &str, pattern: bool) -> Option<bool> {
    let whole = |of: &str| {
        let open = of.len();
        let close = matching(value.as_bytes(), open).filter(|&close| value.starts_with(of) && close + 1 == value.len())?;
        Some(&value[open + 1..close])
    };
    if value == "None" {
        return Some(true);
    }
    if whole("Some").is_some() || whole("Ok").is_some() {
        return Some(false);
    }
    // `Err(VarError::NotUnicode(_))` is a variable that is set. A name in a pattern takes any error.
    let any_error = |error: &str| pattern && error.bytes().all(|c| is_ident(c) && !c.is_ascii_uppercase());
    whole("Err").filter(|error| error.rsplit("::").next() == Some("NotPresent") || any_error(error)).map(|_| true)
}

/// The string literals, with a `"` before their text, and the constants in a span, the names it
/// compares with `==` or `!=`, and the name that is the whole span.
fn names(file: &File, (from, to): Span) -> BTreeSet<String> {
    let m = &file.m;
    let mut out = BTreeSet::new();
    let whole = norm(&m[from..to]);
    let whole = whole.trim_start_matches('&');
    if !whole.is_empty() && whole.bytes().all(is_ident) {
        out.insert(whole.to_owned());
    }
    let mut at = from;
    while at < to {
        if let Some((text, end)) = literal(file, at) {
            out.insert(format!("\"{text}"));
            at = end;
            continue;
        }
        let word = &m[at..at + m[at..to].iter().take_while(|&&c| is_ident(c)).count()];
        let constant = word.iter().any(u8::is_ascii_uppercase) && !word.iter().any(u8::is_ascii_lowercase);
        let before = norm(&m[from..at]);
        let before = before.trim_end_matches(['&', '*']);
        let after = norm(&m[at + word.len()..to]);
        let compared = !word.is_empty()
            && (["==", "!="].iter().any(|op| before.ends_with(op)) || !before.ends_with('.') && ["==", "!="].iter().any(|op| after.starts_with(op)));
        if constant || compared {
            out.insert(String::from_utf8_lossy(word).into_owned());
        }
        at += word.len().max(1);
    }
    out
}

/// The `{` of the innermost block that holds `at`.
pub(super) fn enclosing_brace(m: &[u8], mut at: usize) -> Option<usize> {
    loop {
        at = enclosing_open(m, at)?;
        if m[at] == b'{' {
            return Some(at);
        }
    }
}

/// The paths of the `static` mutexes (`GLOBAL`, `tests::TURN`) locked in `t` before `to`, which
/// names a folder, whose guard has a name and lasts to the last mention of that folder. A mutex in
/// a local name can be another one in each test. `scope` keeps the [`Scope`] of the file.
fn locks(file: &File, scope: &OnceCell<Scope>, t: &TestFn, to: usize) -> BTreeSet<String> {
    let (m, from) = (&file.m[..], t.open);
    let last = bound_to(m, to).and_then(|folder| words(m, folder.as_bytes(), to, t.close).pop()).unwrap_or(to);
    let name = |at: usize| {
        bound_to(m, at).filter(|guard| {
            let dropped = words(m, b"drop", at, last).into_iter().any(|drop| {
                let open = skip_ws(m, drop + 4);
                matching(m, open).is_some_and(|close| norm(&m[open + 1..close]) == *guard)
            });
            // `TURN.lock().unwrap()` keeps the guard; `.clone()` after it keeps a copy of the data.
            let kept = matching(m, skip_ws(m, at + 4)).is_some_and(|close| {
                let end = statement_end(m, close + 1);
                // `.unwrap()` or `.expect(…)` with its whole argument list.
                let dot = skip_ws(m, close + 1);
                let call = skip_ws(m, dot + 1);
                let unwrapped = (m.get(dot) == Some(&b'.'))
                    .then(|| {
                        [&b"unwrap"[..], b"expect"].into_iter().find_map(|name| {
                            let after = call + name.len();
                            (m[call..].starts_with(name) && !m.get(after).is_some_and(|&c| is_ident(c)))
                                .then(|| matching(m, skip_ws(m, after)))
                                .flatten()
                        })
                    })
                    .flatten();
                match unwrapped {
                    Some(call_close) => call_close < end && ["", ";"].contains(&norm(&m[call_close + 1..end]).as_str()),
                    None => ["", ";", "?", "?;"].contains(&norm(&m[close + 1..end]).as_str()),
                }
            });
            guard != "_" && kept && !dropped && block_close(m, at) >= last
        })?;
        let owner = m[from..at].trim_ascii_end().strip_suffix(b".")?.trim_ascii_end();
        let len = owner.iter().rev().take_while(|&&c| is_ident(c) || c == b':').count();
        // `*TURN.lock().unwrap()` copies the data and drops the guard; `&*` and `&mut *` borrow it
        // and keep it.
        if copied(&owner[..owner.len() - len]) {
            return None;
        }
        let path = norm(&owner[owner.len() - len..]);
        let name = path.rsplit("::").next()?;
        let mutex = !name.is_empty() && !name.contains(|c: char| c.is_ascii_lowercase());
        mutex.then(|| one_item(file, scope.get_or_init(|| Scope::of(file)), &path, at)).flatten()
    };
    words(m, b"lock", from, to).into_iter().filter_map(name).collect()
}

/// Whether the value after `before` is copied out of what holds it (`*TURN.lock().unwrap()`).
pub(super) fn copied(before: &[u8]) -> bool {
    before.trim_ascii_end().strip_suffix(b"*").is_some_and(|rest| !borrowed(rest))
}

/// Whether the value after `before` is borrowed: `&value`, `&mut value`.
pub(super) fn borrowed(before: &[u8]) -> bool {
    let rest = before.trim_ascii_end();
    let rest = rest.strip_suffix(b"mut").filter(|head| !head.last().is_some_and(|&c| is_ident(c))).map_or(rest, <[u8]>::trim_ascii_end);
    rest.ends_with(b"&")
}

/// The path of the mutex, or of the function of [`Scope::of_functions`], that `path` names at `at`,
/// from the crate, or `path` as it is written when the modules and imports of the file do not lead to
/// one. A bare `TURN` is then `None` in a file that has two, unless a `*` around it can bring it in.
pub(super) fn one_item(file: &File, scope: &Scope, path: &str, at: usize) -> Option<String> {
    let parts: Vec<String> = path.split("::").map(str::to_owned).collect();
    let here = scope_at(&file.m, at);
    let named = scope.follow(&here, &parts, true, &mut Seen::default()).unwrap_or_else(|_| {
        let brought_in = scope.imports.iter().any(|i| i.name == "*" && here.starts_with(&i.scope));
        let several = scope.statics.iter().filter(|path| path.ends_with(&parts) && !in_block(&path[..path.len() - 1])).count() > 1;
        if parts.len() == 1 && several && !brought_in { vec![] } else { scope.absolute(&here, &parts) }
    });
    (!named.is_empty()).then(|| named.join("::"))
}

/// The `impl Kit for Case` or `trait Kit` whose block holds the function at `at` directly, up to its `{`.
pub(super) fn type_head(m: &[u8], at: usize) -> Option<(usize, usize)> {
    let open = enclosing_brace(m, at)?;
    let head = head_start(m, open);
    let holds = |word: &[u8]| !words(m, word, head, open).is_empty();
    ((holds(b"impl") || holds(b"trait")) && !holds(b"fn")).then_some((head, open))
}

/// Where the head of the block that opens at `open` starts: after the `;`, `{` or `}` before it. The `;` of an array
/// type (`[u8; 4]`) and the braces of a const argument (`Row<{ 4 }>`) are part of the head.
pub(super) fn head_start(m: &[u8], open: usize) -> usize {
    let mut at = open;
    while let Some(before) = at.checked_sub(1) {
        let ends_group = match m[before] {
            b';' | b'{' => return at,
            b'}' if !matches!(m.get(skip_ws(m, at)), Some(b'>' | b',')) => return at,
            c => matches!(c, b')' | b']' | b'}'),
        };
        at = if ends_group { enclosing_open(m, before).unwrap_or(0) } else { before };
    }
    0
}

/// The inline modules and the blocks around `at`, the outermost first: a module by its name, and a
/// block as a `{` with its offset.
pub(super) fn scope_at(m: &[u8], at: usize) -> Vec<String> {
    let around = std::iter::successors(enclosing_brace(m, at), |&open| enclosing_brace(m, open));
    let mut scope: Vec<String> = around
        .map(|open| inline_module_name(&m[..open]).map_or_else(|| format!("{{{open}"), |name| String::from_utf8_lossy(name).into_owned()))
        .collect();
    scope.reverse();
    scope
}

/// Whether the innermost part of a scope is a block, not a module.
fn in_block(scope: &[String]) -> bool {
    scope.last().is_some_and(|last| last.starts_with('{'))
}

/// One name that a `use` brings in, or `*`.
struct Import {
    /// Where it is written, as [`scope_at`] gives it.
    scope: Vec<String>,
    name: String,
    /// The path it stands for; for `*`, the path of the module.
    path: Vec<String>,
    /// The `use` statement.
    span: Span,
}

/// The names of the `use` tree in `m[from..to]`, each with the path it stands for.
pub(super) fn use_tree(m: &[u8], (from, to): Span, prefix: &[String], out: &mut Vec<(String, Vec<String>)>) {
    let group = m[from..to].iter().position(|&c| c == b'{').map(|p| from + p);
    let text = norm_words(&m[from..group.unwrap_or(to)]);
    let (path, alias) = text.split_once(" as ").map_or((text.as_str(), None), |(path, alias)| (path, Some(alias)));
    let mut full = prefix.to_vec();
    full.extend(path.split("::").map(str::trim).filter(|part| !part.is_empty()).map(str::to_owned));
    if let Some(open) = group {
        for tree in matching(m, open).map(|close| split_args(m, open + 1, close)).unwrap_or_default() {
            use_tree(m, tree, &full, out);
        }
        return;
    }
    // `a::{self}` is `a`, and `a::*` is every name in `a`.
    let every = full.last().is_some_and(|last| last == "*");
    if every || full.len() > 1 && full.last().is_some_and(|last| last == "self") {
        full.pop();
    }
    let name = if every { Some("*") } else { alias.or(full.last().map(String::as_str)) };
    if let Some(name) = name.map(str::to_owned) {
        out.push((name, full));
    }
}

/// Why a path leads to no static.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Miss {
    /// The file does not show what it names.
    Unknown,
    /// It needs a path that is still being looked up, the one with that many lookups around it: two
    /// modules can import everything from each other. It adds nothing to what that lookup finds.
    Loop(usize),
}

type Named = Result<Vec<String>, Miss>;

/// The lookups of one path.
#[derive(Default)]
struct Seen {
    /// What each path names, by the arguments of [`Scope::find`].
    paths: BTreeMap<(Vec<String>, Vec<String>, bool), Named>,
    /// The lookups that have not ended.
    open: usize,
    /// All lookups so far.
    count: usize,
    /// The `use` statements that the lookups went through. A `*` and the scope around a block give what no
    /// other import of the scope names, so each import there is one of them.
    uses: BTreeSet<Span>,
}

/// The statics and imports of a file, to work out which static a path names.
pub(super) struct Scope {
    /// The path of each `static`, from the top of the file: its scope and its name. The functions of
    /// one name in [`Scope::of_functions`].
    statics: BTreeSet<Vec<String>>,
    /// The path of each `mod name;`, from the top of the file. What it holds is in another file.
    files: BTreeSet<Vec<String>>,
    imports: Vec<Import>,
    /// The path of the file's own module from the crate, without `binary`.
    file: Vec<String>,
    /// `bin` and `NAME` for `src/bin/NAME.rs` and a file in `src/bin/NAME/`. That is a crate of its
    /// own, or the module `crate::bin::NAME` of a library. The file alone does not tell which, so
    /// `crate` and `crate::bin::NAME` are one path in it. Only `bin` for `src/bin/NAME/mod.rs`.
    binary: Vec<String>,
}

impl Scope {
    /// [`Scope::of`] with the functions `name` in place of the statics, to work out which one a call
    /// runs. A function of an `impl` or a `trait` is left out: a path has to name its type.
    pub(super) fn of_functions(file: &File, name: &str) -> Scope {
        let m = &file.m;
        let functions = words(m, b"fn", 0, m.len()).into_iter().filter(|&at| {
            let from = skip_ws(m, at + "fn".len());
            let to = from + m[from..].iter().take_while(|&&c| is_ident(c)).count();
            &m[from..to] == name.as_bytes() && type_head(m, at).is_none()
        });
        let statics = functions.map(|at| [scope_at(m, at), vec![name.to_owned()]].concat()).collect();
        Scope { statics, ..Scope::of(file) }
    }

    /// The scope with the items `name` that an `include!` brings into the file, each by its scope
    /// ([`scope_at`]) and its name.
    pub(super) fn including(mut self, name: &str, included: &[Vec<String>]) -> Scope {
        self.statics.extend(included.iter().filter(|path| path.last().is_some_and(|last| last == name)).cloned());
        self
    }

    /// The path from the crate of the function `name` declared at `at`.
    pub(super) fn declared(&self, file: &File, name: &str, at: usize) -> Vec<String> {
        self.crate_path(&[scope_at(&file.m, at), vec![name.to_owned()]].concat())
    }

    /// The path from the crate of the item that `path` names at `at`, when the file leads to one.
    pub(super) fn leads_to(&self, file: &File, path: &str, at: usize) -> Option<Vec<String>> {
        let parts: Vec<String> = path.split("::").map(str::to_owned).collect();
        self.follow(&scope_at(&file.m, at), &parts, true, &mut Seen::default()).ok()
    }

    /// The `use` statements that lead `path` at `at` to an item. Empty when the file leads to none.
    pub(super) fn led_by(&self, file: &File, path: &str, at: usize) -> BTreeSet<Span> {
        let parts: Vec<String> = path.split("::").map(str::to_owned).collect();
        let mut seen = Seen::default();
        let found = self.follow(&scope_at(&file.m, at), &parts, true, &mut seen);
        found.map_or(BTreeSet::new(), |_| seen.uses)
    }

    /// Whether an import that writes `name` out is in scope at `at`: in its module, or in a block
    /// around it.
    pub(super) fn imports(&self, file: &File, name: &str, at: usize) -> bool {
        self.importing(file, name, at).is_some()
    }

    /// The offset of the block around `at` whose import [`Scope::imports`] finds. `None` when it is an
    /// import of the module, or there is none.
    pub(super) fn importing_block(&self, file: &File, name: &str, at: usize) -> Option<usize> {
        self.importing(file, name, at)?.last()?.strip_prefix('{')?.parse().ok()
    }

    /// The nearest scope around `at` with an import that writes `name` out.
    fn importing(&self, file: &File, name: &str, at: usize) -> Option<Vec<String>> {
        let mut here = scope_at(&file.m, at);
        while !self.imports.iter().any(|i| i.scope == here && i.name == name) {
            if !in_block(&here) {
                return None;
            }
            here.pop();
        }
        Some(here)
    }

    pub(super) fn of(file: &File) -> Scope {
        let m = &file.m;
        let statics = words(m, b"static", 0, m.len())
            .into_iter()
            .filter(|&at| !m[..at].ends_with(b"'"))
            .filter_map(|at| {
                let declared = norm_words(&m[at + "static".len()..statement_end(m, at)]);
                let name = declared.split(':').next()?.trim_start_matches("mut ").to_owned();
                Some([scope_at(m, at), vec![name]].concat())
            })
            .collect();
        let files = words(m, b"mod", 0, m.len())
            .into_iter()
            .filter_map(|at| {
                let from = skip_ws(m, at + "mod".len());
                let to = from + m[from..].iter().take_while(|&&c| is_ident(c)).count();
                let name = String::from_utf8_lossy(&m[from..to]).into_owned();
                (m.get(skip_ws(m, to)) == Some(&b';')).then(|| [scope_at(m, at), vec![name]].concat())
            })
            .collect();
        let mut imports = vec![];
        for at in words(m, b"use", 0, m.len()) {
            let from = at + "use".len();
            // `impl Trait + use<'a>` captures a lifetime.
            if m.get(skip_ws(m, from)) == Some(&b'<') {
                continue;
            }
            let mut names = vec![];
            let span = (at, statement_end(m, from));
            use_tree(m, (from, span.1), &[], &mut names);
            let scope = scope_at(m, at);
            imports.extend(names.into_iter().map(|(name, path)| Import { scope: scope.clone(), name, path, span }));
        }
        // `tests/it/sub.rs` is the module `sub` of the crate that `tests/it/main.rs` starts.
        let beside = || file.path.split_once("tests/").and_then(|(_, path)| path.split_once('/'));
        let path = file.path.split_once("src/").or_else(beside).map_or("", |(_, path)| path).trim_end_matches(".rs");
        let mut parts: Vec<String> = path.split('/').filter(|part| !part.is_empty()).map(str::to_owned).collect();
        // `src/bin/NAME/mod.rs` is a module of a binary beside `NAME`, or of a library.
        let binary = match parts.as_slice() {
            [bin, _, last] if bin == "bin" && last == "mod" => 1,
            [bin, name, ..] if bin == "bin" && name != "mod" => 2,
            _ => 0,
        };
        let binary = parts.drain(..if file.path.contains("src/") { binary } else { 0 }).collect();
        if parts.last().is_some_and(|last| matches!(last.as_str(), "lib" | "main" | "mod")) {
            parts.pop();
        }
        Scope { statics, files, imports, file: parts, binary }
    }

    /// The path from the crate of the static that `path` names in the scope `here`: declared there or
    /// in a module of it, or imported there or, for a block, in a scope around it. The `*` imports of
    /// `here` count with `globs`: the path of one is not looked up through itself.
    fn find(&self, here: &[String], path: &[String], globs: bool, seen: &mut Seen) -> Named {
        let key = (here.to_vec(), path.to_vec(), globs);
        if let Some(known) = seen.paths.get(&key) {
            return known.clone();
        }
        // Two imports can each start with the name of the other (`use a::b; use b::a;`), which makes
        // the path longer each time.
        if seen.count >= 64 {
            return Err(Miss::Unknown);
        }
        let around = seen.open;
        seen.count += 1;
        seen.open += 1;
        seen.paths.insert(key.clone(), Err(Miss::Loop(around)));
        let found = match self.look_up(here, path, globs, seen) {
            // It needs only itself.
            Err(Miss::Loop(needed)) if needed >= around => Err(Miss::Unknown),
            found => found,
        };
        seen.open -= 1;
        if matches!(found, Err(Miss::Loop(_))) {
            // Once the path that it needs is known, it can lead to a static.
            seen.paths.remove(&key);
        } else {
            seen.paths.insert(key, found.clone());
        }
        found
    }

    fn look_up(&self, here: &[String], path: &[String], globs: bool, seen: &mut Seen) -> Named {
        let (first, rest) = path.split_first().ok_or(Miss::Unknown)?;
        let child = [here, std::slice::from_ref(first)].concat();
        if rest.is_empty() && self.statics.contains(&child) {
            return Ok(self.crate_path(&child));
        }
        let declared = self.statics.iter().chain(&self.files).any(|path| path.len() > child.len() && path.starts_with(&child))
            || self.imports.iter().any(|i| i.scope.starts_with(&child));
        if !rest.is_empty() && declared {
            return self.find(&child, rest, true, seen);
        }
        if !rest.is_empty() && self.files.contains(&child) {
            return Ok([&self.crate_path(&child), rest].concat());
        }
        let imported = self.imported(here, path, globs, seen);
        if imported.is_ok() || !in_block(here) {
            return imported;
        }
        seen.uses.extend(self.uses_in(here));
        self.find(&here[..here.len() - 1], path, true, seen)
    }

    /// The `use` statements written in the scope `here`.
    fn uses_in(&self, here: &[String]) -> impl Iterator<Item = Span> {
        self.imports.iter().filter(move |i| i.scope == here).map(|i| i.span)
    }

    /// The one static that `path` names through the imports written in `here`. An import that names
    /// it comes before a `*`, and one from outside the file stands for itself.
    fn imported(&self, here: &[String], path: &[String], globs: bool, seen: &mut Seen) -> Named {
        let (first, rest) = path.split_first().ok_or(Miss::Unknown)?;
        let by_name: Vec<&Import> = self.imports.iter().filter(|i| i.scope == here && i.name == *first).collect();
        if by_name.is_empty() {
            return if globs { self.starred(here, path, seen) } else { Err(Miss::Unknown) };
        }
        seen.uses.extend(by_name.iter().map(|import| import.span));
        let named = by_name.into_iter().map(|import| {
            let target = [&import.path, rest].concat();
            let inside = if import.path.first() == Some(first) {
                // The first `a` of `use a::a` is not the name that the import brings in. It comes from
                // a `*`, from a scope around the block, or it is a crate.
                match if globs { self.starred(here, &target, seen) } else { Err(Miss::Unknown) } {
                    Err(_) if in_block(here) => self.find(&here[..here.len() - 1], &target, true, seen),
                    found => found,
                }
            } else {
                self.follow(here, &target, true, seen)
            };
            if inside == Err(Miss::Unknown) { Ok(self.absolute(here, &target)) } else { inside }
        });
        the_one(named.collect())
    }

    /// The one static that `path` names through the `*` imports written in `here`.
    fn starred(&self, here: &[String], path: &[String], seen: &mut Seen) -> Named {
        let mut named = vec![];
        for import in self.imports.iter().filter(|i| i.scope == here && i.name == "*") {
            // Another file may not have the name at all. No item has an empty name, so the module
            // leads to one only when it is not in this file.
            let mut inside = |path: &[String]| self.follow(here, &[&import.path, path].concat(), false, seen);
            if inside(&[String::new()]).is_err() {
                named.push(inside(path));
            }
        }
        if named.iter().any(Result::is_ok) {
            seen.uses.extend(self.uses_in(here));
        }
        the_one(named)
    }

    /// [`Scope::find`] for a path that can start with `crate`, `self` or `super`.
    fn follow(&self, here: &[String], path: &[String], globs: bool, seen: &mut Seen) -> Named {
        let full = self.absolute(here, path);
        if full.first().is_some_and(|first| first == "crate") {
            self.find(&[], full[1..].strip_prefix(self.file.as_slice()).ok_or(Miss::Unknown)?, globs, seen)
        } else {
            self.find(here, path, globs, seen)
        }
    }

    /// `path`, written in the scope `here`, from the crate when it starts with `self` or `super`.
    fn absolute(&self, here: &[String], path: &[String]) -> Vec<String> {
        let ups = path.iter().take_while(|part| matches!(part.as_str(), "self" | "super")).count();
        // The module that a scope is in: the scope without its blocks.
        let module = |scope: &[String]| scope.iter().rposition(|part| !part.starts_with('{')).map_or(vec![], |last| scope[..=last].to_vec());
        let mut out = if ups == 0 { vec![] } else { module(&[&["crate".to_owned()][..], &self.binary, &self.file, here].concat()) };
        for _ in path[..ups].iter().filter(|part| *part == "super") {
            if out.len() > 1 {
                out = module(&out[..out.len() - 1]);
            }
        }
        out.extend_from_slice(&path[ups..]);
        if out.first().is_some_and(|first| first == "crate") && out[1..].starts_with(&self.binary) {
            out.drain(1..=self.binary.len());
        }
        out
    }

    /// The path from the crate of what `path` names from the top of the file.
    pub(super) fn crate_path(&self, path: &[String]) -> Vec<String> {
        [&["crate".to_owned()][..], &self.file, path].concat()
    }
}

/// The one static that `named` holds. A path in a loop leads to what the rest of the loop finds, so it
/// counts only when nothing else is found.
fn the_one(named: Vec<Named>) -> Named {
    let needed = named.iter().filter_map(|named| if let Err(Miss::Loop(needed)) = named { Some(*needed) } else { None }).min();
    let mut found: BTreeSet<Vec<String>> = named.into_iter().flatten().collect();
    match found.pop_first() {
        Some(one) if found.is_empty() => Ok(one),
        None => Err(needed.map_or(Miss::Unknown, Miss::Loop)),
        Some(_) => Err(Miss::Unknown),
    }
}

/// `hit` for a finding that a change of any line of `t` can make.
pub(super) fn anywhere_in(file: &File, t: &TestFn, mut hit: Hit) -> Hit {
    hit.gates.extend(file.lines.of(t.attr)..=file.lines.of(t.close));
    hit
}

// ---- shared-folder ----

/// What stands for the process id in a folder's name.
const PROCESS_ID: &str = "{process id}";

/// A piece of a folder's name.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    /// The parameter of that index of the function that makes the folder.
    Param(usize),
}

/// A folder under the system temporary folder that a function names.
struct Folder {
    at: usize,
    name: Vec<Part>,
    /// The name it is bound to, when it is.
    bound: Option<String>,
}

/// A folder one test uses.
struct Use<'a> {
    test: &'a TestFn,
    at: usize,
    name: String,
    removed: bool,
    locks: BTreeSet<String>,
    targets: Vec<bool>,
    /// The function that makes the folder, from its `fn` to its closing brace.
    made: Span,
}

fn shared_folders(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let m = &file.m;
    let sites: Vec<usize> = words(m, b"temp_dir", 0, m.len()).into_iter().filter(|&at| in_regions(&file.regions, at)).collect();
    if sites.is_empty() {
        return vec![];
    }
    let cfgs = cfg_spans_of(m, file.src, true);
    let targets: Vec<Target> = CI_TARGETS.iter().copied().chain([WINDOWS_TARGET]).collect();
    let runs = |at: usize| -> Vec<bool> {
        let preds: Vec<String> = module_cfgs.iter().cloned().chain(cfgs_at(&cfgs, at).into_iter().map(|(pred, ..)| pred)).collect();
        targets.iter().map(|t| !preds.iter().any(|p| cfg_value(p, t) == Some(false))).collect()
    };
    let functions: Vec<(usize, &[u8], usize, usize)> =
        words(m, b"fn", 0, m.len()).into_iter().filter_map(|f| item_at(m, f).map(|(name, _, open, close)| (f, name, open, close))).collect();
    let scope = OnceCell::new();
    let mut uses: Vec<Use> = vec![];
    for at in sites {
        let Some(&(f, name, open, close)) = functions.iter().filter(|&&(_, _, open, close)| open < at && at < close).max_by_key(|f| f.2) else {
            continue;
        };
        let params: Vec<String> = parameters(m, f, open);
        let Some(folder) = folder(file, at, &params) else { continue };
        let removed = folder.bound.as_deref().is_some_and(|bound| removes(m, bound, open, close));
        // Where the path before `temp_dir` starts (`std::env::`).
        let start = at - m[..at].iter().rev().take_while(|&&c| is_ident(c) || c == b':').count();
        if let Some(test) = file.tests.iter().find(|t| t.open == open) {
            if let Some(name) = spelled(&folder.name, &[]) {
                uses.push(Use { test, at: folder.at, name, removed, locks: locks(file, &scope, test, at), targets: runs(at), made: (f, close) });
            }
            continue;
        }
        // A folder kept in a `static` is made once for every test, which then names a file in it.
        if !words(m, b"static", open, close).is_empty() {
            continue;
        }
        let owner = owner(m, f);
        // The value a call gives is the folder itself, not a file in it.
        let tail = m[open + 1..close].iter().rposition(|&c| matches!(c, b';' | b'}')).map_or(open + 1, |p| open + 2 + p);
        let gives_folder = skip_ws(m, tail) == start || folder.bound.as_deref() == Some(norm(&m[tail..close]).as_str());
        // Two functions of one name cannot be told apart by their calls.
        if functions.iter().filter(|g| g.1 == name && self::owner(m, g.0) == owner).count() != 1 || params.iter().any(|p| p == "self") {
            continue;
        }
        for test in &file.tests {
            for call in words(m, name, test.open, test.close) {
                let paren = skip_ws(m, call + name.len());
                let Some(end) = matching(m, paren).filter(|_| m.get(paren) == Some(&b'(')) else { continue };
                if !calls(m, call, owner.as_deref()) {
                    continue;
                }
                let args: Vec<Option<String>> = split_args(m, paren + 1, end)
                    .into_iter()
                    .map(|(a, b)| literal(file, skip_ws(m, a)).filter(|&(_, stop)| skip_ws(m, stop) >= b).map(|(text, _)| text))
                    .collect();
                let Some(name) = spelled(&folder.name, &args) else { continue };
                let removed = removed || gives_folder && bound_to(m, call).is_some_and(|bound| removes(m, &bound, test.open, test.close));
                let locks = locks(file, &scope, test, call);
                let targets = runs(at).iter().zip(runs(call)).map(|(a, b)| *a && b).collect();
                uses.push(Use { test, at: call, name, removed, locks, targets, made: (f, close) });
            }
        }
    }
    // Only a name with the process id in it is another one in a process of its own.
    uses.retain(|u| !ignored(file, u.test) && !(u.name.contains(PROCESS_ID) && runs_alone(file, u.test, u.test, u.at)));
    // A test that starts another one never makes its folder.
    let (idle, uses): (Vec<Use>, Vec<Use>) = uses.into_iter().partition(|u| starts_another(file, u.test, u.at));
    let idle = idle.iter().map(|u| idle_hit(file, u.test, u.at, Rule::SharedFolder));
    uses.iter()
        .filter_map(|u| {
            let other = uses.iter().find(|o| {
                o.test.fn_at != u.test.fn_at
                    && o.name == u.name
                    && (o.removed || u.removed)
                    && o.locks.is_disjoint(&u.locks)
                    && o.targets.iter().zip(&u.targets).any(|(a, b)| *a && *b)
            })?;
            let note = format!("`{}` uses the folder `{}` too, and one of them removes it", other.test.name, u.name);
            let mut hit = anywhere_in(file, u.test, file.hit(u.at, Rule::SharedFolder, &u.test.name, note));
            hit.gates.extend(file.lines.of(u.made.0)..=file.lines.of(u.made.1));
            Some(hit)
        })
        .chain(idle)
        .collect()
}

/// The folder that the `temp_dir` at `at` starts, with each name joined to it.
fn folder(file: &File, at: usize, params: &[String]) -> Option<Folder> {
    let m = &file.m;
    let open = skip_ws(m, at + b"temp_dir".len());
    // `std::env::temp_dir` takes nothing; a test kit's function of that name takes the folder's.
    let mut end = matching(m, open).filter(|&close| m.get(open) == Some(&b'(') && skip_ws(m, open + 1) == close)? + 1;
    let mut name = vec![];
    loop {
        let dot = skip_ws(m, end);
        let join = skip_ws(m, dot + 1);
        if m.get(dot) != Some(&b'.') || !m[join..].starts_with(b"join") || m.get(join + 4).copied().is_some_and(is_ident) {
            break;
        }
        let open = skip_ws(m, join + 4);
        end = matching(m, open).filter(|_| m.get(open) == Some(&b'('))? + 1;
        name.push(Part::Text("/".into()));
        name.extend(joined(file, (open + 1, end - 1), params)?);
    }
    (!name.is_empty()).then(|| Folder { at, name, bound: bound_to(m, at) })
}

/// The name in the argument of a `join`: a literal, or a `format!` of text, the process id and
/// the function's parameters.
fn joined(file: &File, (from, to): Span, params: &[String]) -> Option<Vec<Part>> {
    let m = &file.m;
    let mut from = skip_ws(m, from);
    from = if m.get(from) == Some(&b'&') { skip_ws(m, from + 1) } else { from };
    if let Some((text, end)) = literal(file, from) {
        return (skip_ws(m, end) >= to).then(|| vec![Part::Text(text)]);
    }
    let text = norm(&m[from..to]);
    if let Some(i) = params.iter().position(|p| *p == text) {
        return Some(vec![Part::Param(i)]);
    }
    let open = from + text.starts_with("format!(").then_some(()).and_then(|()| m[from..to].iter().position(|&c| c == b'('))?;
    let args = split_args(m, open + 1, matching(m, open).filter(|&close| skip_ws(m, close + 1) >= to)?);
    let (template, _) = literal(file, skip_ws(m, args.first()?.0))?;
    let values: Vec<String> = args[1..].iter().map(|&(a, b)| norm(&m[a..b])).collect();
    let (mut rest, mut next, mut out) = (template.as_str(), 0, vec![]);
    while let Some(open) = rest.find(['{', '}']) {
        out.push(Part::Text(rest[..open].to_owned()));
        if let Some(after) = rest[open..].strip_prefix("{{").or_else(|| rest[open..].strip_prefix("}}")) {
            out.push(Part::Text(rest[open..=open].to_owned()));
            rest = after;
            continue;
        }
        let close = open + rest[open..].find('}')?;
        let (key, format) = rest[open + 1..close].split_once(':').unwrap_or((&rest[open + 1..close], ""));
        let key = key.trim();
        // A width or another base writes the value as other text.
        if !format.is_empty() {
            return None;
        }
        let value = if key.is_empty() {
            next += 1;
            values.get(next - 1)?.clone()
        } else if let Ok(i) = key.parse::<usize>() {
            values.get(i)?.clone()
        } else {
            values.iter().find_map(|v| v.strip_prefix(key)?.strip_prefix('=').map(str::to_owned)).unwrap_or_else(|| key.to_owned())
        };
        out.push(match params.iter().position(|p| *p == value) {
            Some(i) => Part::Param(i),
            None => process_id(m, &value, from).then(|| Part::Text(PROCESS_ID.into()))?,
        });
        rest = &rest[close + 1..];
    }
    out.push(Part::Text(rest.to_owned()));
    Some(out)
}

/// Whether `value` is the process id at `at`, directly or through a local name.
fn process_id(m: &[u8], value: &str, at: usize) -> bool {
    let direct = |v: &str| matches!(v, "std::process::id()" | "process::id()");
    direct(value)
        || (value.bytes().all(is_ident)
            && let_binding(m, value.as_bytes(), at).is_some_and(|at| {
                let eq = let_pattern_end(m, at + 3);
                direct(&norm(&m[(eq + 1).min(m.len())..statement_end(m, eq)]))
            }))
}

/// A folder's name with the arguments of a call in place of the parameters.
fn spelled(name: &[Part], args: &[Option<String>]) -> Option<String> {
    let mut out = String::new();
    for part in name {
        out += match part {
            Part::Text(text) => text,
            Part::Param(i) => args.get(*i)?.as_deref()?,
        };
    }
    Some(out.trim_start_matches('/').to_owned())
}

/// The names of the parameters of the function at `f`.
fn parameters(m: &[u8], f: usize, open: usize) -> Vec<String> {
    let Some(list) = (f..open).find(|&p| m[p] == b'(') else { return vec![] };
    let Some(close) = matching(m, list) else { return vec![] };
    let name = |(a, b): Span| norm(&m[a..b]).split(':').next().unwrap_or_default().trim_start_matches(['&', '*']).to_owned();
    super::reach::param_spans(m, (list + 1, close)).into_iter().map(name).collect()
}

/// The type whose `impl` block holds the function at `f`.
fn owner(m: &[u8], f: usize) -> Option<String> {
    let open = enclosing_open(m, f)?;
    let start = m[..open].iter().rposition(|&c| matches!(c, b';' | b'{' | b'}')).map_or(0, |p| p + 1);
    let at = words(m, b"impl", start, open).into_iter().next()?;
    // `impl<T> Type<T>` declares its parameters before the type.
    let declared = skip_ws(m, at + "impl".len());
    let declared = if m.get(declared) == Some(&b'<') { angle_end(m, declared).min(open) } else { declared };
    let from = words(m, b"for", declared, open).last().map_or(declared, |p| p + "for".len());
    let name = norm(&m[from..open]);
    Some(name.split('<').next().unwrap_or_default().rsplit("::").next().unwrap_or_default().to_owned())
}

/// Whether the name at `call` calls the function of that name of `owner`, or the free one.
fn calls(m: &[u8], call: usize, owner: Option<&str>) -> bool {
    let before = m[..call].trim_ascii_end();
    match (owner, before.strip_suffix(b"::").map(<[u8]>::trim_ascii_end)) {
        (Some(owner), Some(path)) if ends_with_word(path, "Self") => self_type(m, call).is_some_and(|own| own == owner),
        (Some(owner), Some(path)) => ends_with_word(path, owner),
        (None, Some(path)) => ends_with_word(path, "super") || ends_with_word(path, "self"),
        (Some(_), None) => false,
        (None, None) => !before.ends_with(b".") && !before.ends_with(b"fn"),
    }
}

/// The type that `Self` is at `at`: that of the `impl` block around it. `None` in a trait, whose `Self` can be each type.
fn self_type(m: &[u8], at: usize) -> Option<String> {
    let around = std::iter::successors(enclosing_brace(m, at), |&open| enclosing_brace(m, open));
    around.map(|open| open + 1).find(|&inside| type_head(m, inside).is_some()).and_then(|inside| owner(m, inside))
}

/// The plain name a `let` gives the value that the expression at `at` starts.
fn bound_to(m: &[u8], at: usize) -> Option<String> {
    let start = m[..at].iter().rposition(|&c| matches!(c, b';' | b'{' | b'}')).map_or(0, |p| p + 1);
    let eq = start + m[start..at].iter().position(|&c| c == b'=')?;
    let pattern = m[start..eq].trim_ascii().strip_prefix(b"let ")?.trim_ascii_start();
    let pattern = norm(pattern.strip_prefix(b"mut ").unwrap_or(pattern));
    let name = pattern.split(':').next()?;
    (!name.is_empty() && name.bytes().all(is_ident)).then(|| name.to_owned())
}

/// Whether `m[from..to]` removes `name` as a file or folder.
fn removes(m: &[u8], name: &str, from: usize, to: usize) -> bool {
    [&b"remove_dir_all"[..], b"remove_dir", b"remove_file"].iter().any(|remove| {
        words(m, remove, from, to).into_iter().any(|at| {
            let open = skip_ws(m, at + remove.len());
            matching(m, open).filter(|_| m.get(open) == Some(&b'(')).is_some_and(|close| {
                let arg = norm(&m[open + 1..close]);
                arg.trim_start_matches('&').trim_end_matches(',') == name
            })
        })
    })
}

// ---- shared-color ----

/// The parameters of `edit.colorSettings` that change a setting.
const COLOR_SETTINGS: &[&str] = &["rgb", "cmyk", "intent", "bpc", "rgbPolicy", "cmykPolicy", "askMismatchOpen", "askMismatchPaste", "askMissingOpen"];

fn shared_colors(file: &File) -> Vec<Hit> {
    // An integration test has a binary of its own, whose tests take turns on a lock.
    if !file.path.contains("/src/") {
        return vec![];
    }
    // Without the nested functions and the closures that nothing calls.
    let code = super::reach::run_code(&file.m);
    let helpers = color_helpers(file, &code);
    let mut hits = vec![];
    for t in file.tests.iter().filter(|t| !ignored(file, t)) {
        let direct = color_changes(file, &code, (t.open, t.close)).into_iter().filter(|&at| !runs_alone(file, t, t, at)).min();
        let below = changes_below(file, &code, &helpers, t);
        let Some(at) = direct.or(below.call) else { continue };
        let other = stopping_helper(file, &code, &helpers, &below.path, t);
        let note = if isolated(file, t, at) {
            STARTS_ANOTHER.to_owned()
        } else if direct.is_some() {
            "changes the color settings that the tests beside it read".to_owned()
        } else if let Some(helper) = other {
            format!("`{}` {STARTS_ANOTHER}", helper.run.name)
        } else {
            let name = below.path.last().map_or("", |h| h.run.name.as_str());
            format!("`{name}` changes the color settings that the tests beside this one read")
        };
        let mut hit = anywhere_in(file, t, file.hit(at, Rule::SharedColor, &t.name, note));
        for helper in below.changers {
            hit.gates.extend(file.lines.of(helper.run.fn_at)..=file.lines.of(helper.run.close));
        }
        hits.push(hit);
    }
    hits
}

/// Where the `code` of the file changes the color settings in use, in `from..to`.
fn color_changes(file: &File, code: &[u8], (from, to): Span) -> Vec<usize> {
    let m = code;
    let direct = [&b"use_document_profiles"[..], b"set_active"].into_iter().flat_map(|name| {
        words(m, name, from, to).into_iter().filter(move |&at| {
            let open = skip_ws(m, at + name.len());
            m.get(open) == Some(&b'(')
                && (name != b"set_active" || m[..at].trim_ascii_end().ends_with(b"cms::"))
                && !matching(m, open).is_some_and(|close| expected_to_fail(m, (open, close)))
        })
    });
    direct.chain((from..to).filter(|&at| m[at] == b'"' && changes_color(file, at))).collect()
}

/// A function of the test code that is not a test and is not declared in another function.
struct Helper {
    /// The type of its `impl` block.
    owner: Option<String>,
    /// The inline modules around it ([`modules`]).
    modules: Vec<String>,
    /// The function, read the way a test is.
    run: TestFn,
    changes: Vec<usize>,
}

/// The helpers of `file`, or none when none of them changes the color settings itself. `code` is what runs of the
/// file.
fn color_helpers(file: &File, code: &[u8]) -> Vec<Helper> {
    let m = &file.m;
    let mut found: Vec<(TestFn, Vec<usize>)> = vec![];
    let mut end = 0;
    for at in words(m, b"fn", 0, m.len()) {
        let Some((name, _, open, close)) = item_at(m, at).filter(|_| at >= end) else { continue };
        end = close;
        if in_regions(&file.regions, at) && !file.tests.iter().any(|t| t.open == open) {
            let run = TestFn { name: String::from_utf8_lossy(name).into_owned(), attr: at, fn_at: at, open, close };
            found.push((run, color_changes(file, code, (open, close))));
        }
    }
    if found.iter().all(|(_, changes)| changes.is_empty()) {
        return vec![];
    }
    // The type and the modules of a function are read from the start of the file on.
    found.into_iter().map(|(run, changes)| Helper { owner: owner(m, run.fn_at), modules: modules(m, run.fn_at), run, changes }).collect()
}

/// The names of the inline modules around `at`, the outermost first.
fn modules(m: &[u8], at: usize) -> Vec<String> {
    scope_at(m, at).into_iter().filter(|part| !part.starts_with('{')).collect()
}

/// Changes to the color settings through helpers in the process the test shares.
#[derive(Default)]
struct Below<'a> {
    /// The first call in the test that leads to a change.
    call: Option<usize>,
    /// The helpers from that call through the helper that makes a change.
    path: Vec<&'a Helper>,
    /// All helpers that make or lead to a change from any call in the test.
    changers: Vec<&'a Helper>,
}

fn changes_below<'a>(file: &File, code: &[u8], helpers: &'a [Helper], t: &TestFn) -> Below<'a> {
    if helpers.is_empty() {
        return Below::default();
    }
    let from_test = helper_calls(file, code, helpers, t, t);
    let mut reached = vec![false; helpers.len()];
    let mut callers: Vec<Vec<usize>> = vec![vec![]; helpers.len()];
    let mut to_read: Vec<usize> = from_test.iter().map(|&(_, i)| i).collect();
    while let Some(i) = to_read.pop() {
        if std::mem::replace(&mut reached[i], true) {
            continue;
        }
        for (_, called) in helper_calls(file, code, helpers, t, &helpers[i].run) {
            callers[called].push(i);
            to_read.push(called);
        }
    }
    let makes_one = |h: &Helper| h.changes.iter().any(|&at| !runs_alone(file, &h.run, t, at));
    let mut leads: Vec<bool> = helpers.iter().zip(&reached).map(|(h, &reached)| reached && makes_one(h)).collect();
    let mut changers: Vec<usize> = (0..helpers.len()).filter(|&i| leads[i]).collect();
    // Each new caller points to a helper already known to lead to a change.
    let mut toward_change = vec![None; helpers.len()];
    let mut next = 0;
    while let Some(&changer) = changers.get(next) {
        next += 1;
        for &caller in &callers[changer] {
            if !std::mem::replace(&mut leads[caller], true) {
                changers.push(caller);
                toward_change[caller] = Some(changer);
            }
        }
    }
    let Some((at, first)) = from_test.into_iter().find(|&(_, i)| leads[i]) else { return Below::default() };
    let path = std::iter::successors(Some(first), |&i| toward_change[i]).map(|i| &helpers[i]).collect();
    Below { call: Some(at), path, changers: changers.into_iter().map(|i| &helpers[i]).collect() }
}

/// Where `caller`, the test `t` or a helper, calls a helper in the process that `t` shares, and the
/// index of that helper. `code` is what runs of the file.
fn helper_calls(file: &File, code: &[u8], helpers: &[Helper], t: &TestFn, caller: &TestFn) -> Vec<(usize, usize)> {
    let m = &file.m;
    let within = modules(m, caller.fn_at);
    let mut found = vec![];
    for (at, name, _) in calls_at(code, caller.open, caller.close) {
        // A helper is in the module of the call or in one around it. The nearest one counts, and
        // two in one module cannot be told apart.
        let named = |h: &Helper| h.run.name == name && within.starts_with(&h.modules) && calls(m, at, h.owner.as_deref());
        let mut called: Vec<(usize, &Helper)> = helpers.iter().enumerate().filter(|(_, h)| named(h)).collect();
        let nearest = called.iter().map(|(_, h)| h.modules.len()).max();
        let depth = written_depth(m, at, within.len()).unwrap_or(nearest);
        called.retain(|(_, h)| Some(h.modules.len()) == depth);
        let [(i, helper)] = called[..] else { continue };
        let qualified = m[..at].trim_ascii_end().ends_with(b"::");
        let hidden = || declares(m, caller, &name, at) || imports_another(file, &name, at, helper.run.fn_at);
        if (qualified || !hidden()) && !runs_alone(file, caller, t, at) {
            found.push((at, i));
        }
    }
    found
}

/// Whether an import gives `name` at `at` to another function than the one declared at `declared`:
/// `use self::noop as tagged;`.
fn imports_another(file: &File, name: &str, at: usize, declared: usize) -> bool {
    let scope = Scope::of_functions(file, name);
    if !scope.imports(file, name, at) {
        return false;
    }
    let own = scope.declared(file, name, declared);
    // `use crate::tagged;` can be a `pub use` of the module that holds the function.
    let shared = |led: &[String]| led.split_last().is_some_and(|(last, module)| last == name && own.starts_with(module));
    scope.leads_to(file, name, at).is_some_and(|led| !shared(&led))
}

/// How many inline modules are around the function that `self::name` or `super::name` calls at `at`,
/// a place with `depth` of them around it: `Some(None)` for one outside the file, and `None` for a
/// call without such a path.
fn written_depth(m: &[u8], at: usize, depth: usize) -> Option<Option<usize>> {
    // The code before the path's part `name` and the `::` after it, with whitespace around each or without.
    let before = |path: &[u8], name: &str| {
        let part = path.trim_ascii_end().strip_suffix(b"::")?.trim_ascii_end();
        ends_with_word(part, name).then(|| part.len() - name.len())
    };
    let (mut from, mut up) = (at, 0);
    while let Some(start) = before(&m[..from], "super") {
        from = start;
        up += 1;
    }
    (up > 0 || before(&m[..from], "self").is_some()).then(|| depth.checked_sub(up))
}

/// Whether a local name hides the helper at this call.
fn declares(m: &[u8], caller: &TestFn, name: &str, call: usize) -> bool {
    parameter_binding(m, caller, name.as_bytes()) || declares_in(m, (caller.open, caller.close), name, call)
}

/// Whether the code in `m[from..to]` gives `name` to a local or to a function of a block that the call at `call` sees.
pub(super) fn declares_in(m: &[u8], (from, to): Span, name: &str, call: usize) -> bool {
    let name = name.as_bytes();
    bound_at(&m[from..to], name, call - from)
        || words(m, b"fn", from, to).into_iter().any(|at| {
            item_at(m, at).is_some_and(|(found, _, _, _)| found == name)
                && enclosing_brace(m, at).is_some_and(|open| open < call && matching(m, open).is_some_and(|close| call < close))
        })
}

/// Whether the caller's own parameter list binds the name.
fn parameter_binding(m: &[u8], caller: &TestFn, name: &[u8]) -> bool {
    let start = skip_ws(m, caller.fn_at + 2);
    let start = start + usize::from(m[start..].starts_with(b"r#")) * 2;
    let mut list = skip_ws(m, name_at(m, start).1);
    if m.get(list) == Some(&b'<') {
        list = skip_ws(m, angle_end(m, list));
    }
    m.get(list) == Some(&b'(')
        && matching(m, list)
            .filter(|&close| close < caller.open)
            .is_some_and(|close| super::reach::param_spans(m, (list + 1, close)).into_iter().any(|(from, to)| pattern_binds(m, name, from, to)))
}

/// Whether `run`, the test `t` or a helper that it calls, is in a process of its own when it comes
/// to `at`. A guard that names another test starts that one, and `t` does nothing.
pub(super) fn runs_alone(file: &File, run: &TestFn, t: &TestFn, at: usize) -> bool {
    starts_itself(file, t, (run.open, at)) == Some(true)
}

/// Whether a guard of `t` before `at` starts another test, so `t` never comes to `at` in any process.
pub(super) fn starts_another(file: &File, t: &TestFn, at: usize) -> bool {
    starts_itself(file, t, (t.open, at)) == Some(false)
}

/// Whether the guards between the start of a body and a use start `t`. Returns `None` if the
/// shared process reaches the use.
pub(super) fn starts_itself(file: &File, t: &TestFn, span: Span) -> Option<bool> {
    isolating(file, span).map(|guards| all_start(file, t, guards))
}

/// Whether the code after the `guards` runs in the process that they start for `t`. The shared process returns
/// at the first guard, so that one has to name `t`. In the process that it started, a later guard lets the code go
/// on when it names `t` too, or when the crate's helper takes each started process for its own.
fn all_start(file: &File, t: &TestFn, mut guards: Vec<usize>) -> bool {
    guards.sort_unstable();
    // Each later guard keeps a process back by what its own helper does.
    let first = guards.first().copied();
    guards.retain(|&guard| Some(guard) == first || !any_process_goes_on(file, guard, GUARDS.len()));
    guards.into_iter().all(|guard| guarded_test(file, guard).is_none_or(|path| names_test(file, &path, t)))
}

/// Whether the helper that the call of one of [`GUARDS`] at `guard` runs lets each started process go on, whatever test
/// it was started for. One that the file declares does so when it only reads whether the variable of a started process is
/// there, or compares it with a text that is the same for each test, and not with what its caller asks for
/// ([`from_parameters`]). It can also leave that to another helper of the file, through at most `steps`
/// calls. The helper that the engine crates share is like that, and those of the other crates compare the variable with
/// the name of the test.
fn any_process_goes_on(file: &File, guard: usize, steps: usize) -> bool {
    let m = &file.m;
    let end = guard + m[guard..].iter().take_while(|&&c| is_ident(c)).count();
    let name = String::from_utf8_lossy(&m[guard..end]);
    // The modules and imports of the file lead to the helper. One of the same name in another module is not read.
    let scope = Scope::of_functions(file, &name);
    let led = scope.leads_to(file, &norm(&m[path_start(m, guard)..end]), guard);
    let named = words(m, name.as_bytes(), 0, m.len()).into_iter().filter(|&at| ends_with_word(m[..at].trim_ascii_end(), "fn"));
    let helpers = named.filter(|&at| type_head(m, at).is_none() && led.as_ref() == Some(&scope.declared(file, &name, at)));
    let mut goes_on = vec![];
    for at in helpers {
        let list = skip_ws(m, at + name.len());
        let Some(params) = matching(m, list) else { continue };
        let Some(open) = m[params..].iter().position(|&c| c == b'{').map(|brace| params + brace) else { continue };
        let Some(close) = matching(m, open) else { continue };
        // The condition or the `let` around a place.
        let ends = |c: &u8| matches!(c, b'{' | b'}' | b';');
        let around = |at: usize| {
            let from = m[..at].iter().rposition(ends).map_or(0, |end| end + 1);
            (from, m[at..].iter().position(ends).map_or(close, |end| at + end))
        };
        let asked = from_parameters(file, (list + 1, params), (open, close));
        let compares = |(from, to): Span| {
            let mut equals = find_all(&m[from..to], b"==").map(|at| from + at);
            equals.any(|at| {
                // A block right after the `==` is an operand, and one after an operand is the body of an `if`.
                let right = skip_ws(m, at + "==".len());
                let block = matching(m, right).filter(|_| m[right] == b'{');
                reads_one(file, &asked, (operand_boundary(m, at, true), block.unwrap_or_else(|| operand_boundary(m, right, false))))
            })
        };
        goes_on.extend([&b"var"[..], b"var_os"].into_iter().flat_map(|read| words(m, read, open + 1, close)).map(|read| {
            let statement = around(read);
            // The names that a `let` gives the value, which a later condition can compare.
            let binding = words(m, b"let", statement.0, read).first().map(|&at| {
                let equals = m[at..read].iter().position(|&c| c == b'=').map_or(read, |equals| at + equals);
                String::from_utf8_lossy(&m[at + 3..equals])
            });
            let kept: Vec<String> = binding.map(|pattern| pattern_names(&pattern).collect()).unwrap_or_default();
            let mut later = kept.iter().flat_map(|name| words(m, name.as_bytes(), statement.1, close));
            !compares(statement) && !later.any(|at| compares(around(at)))
        }));
        if let Some(steps) = steps.checked_sub(1) {
            let calls = GUARDS.iter().flat_map(|name| words(m, name, open + 1, close));
            goes_on.extend(calls.map(|call| any_process_goes_on(file, call, steps)));
        }
    }
    if goes_on.is_empty() { file.path.starts_with("crates/engine") } else { !goes_on.contains(&false) }
}

/// The names in the function `m[open..close]` whose values come from its caller: those of the parameters in `list`, and
/// those of the locals that a `let` or a later change gives a value made from one of them.
fn from_parameters(file: &File, list: Span, (open, close): Span) -> BTreeSet<String> {
    let m = &file.m;
    let all = callables(m);
    let statement = |at: usize| (statement_start(m, open, at), statement_end(m, at));
    let list = String::from_utf8_lossy(&m[list.0..list.1]);
    let mut asked: BTreeSet<String> = closure_param_patterns(&list).into_iter().flat_map(pattern_names).collect();
    // The names that each `let` binds, and the code that gives them a value.
    let bound = words(m, b"let", open, close).into_iter().map(|at| {
        let (names, value): (Vec<String>, Span) = plain_let(m, at).map_or_else(
            || {
                let start = at + "let".len();
                let equals = let_pattern_end(m, start);
                // The value of an `if let` ends at its block.
                let end = m[equals..].iter().position(|c| matches!(c, b'{' | b';')).map_or(close, |end| equals + end);
                (pattern_names(&String::from_utf8_lossy(&m[start..equals])).collect(), (equals, end))
            },
            |(name, value)| (vec![name], value),
        );
        // `wanted = name` and `wanted.push_str(name)`.
        let mut given = vec![value];
        for name in &names {
            given.extend(writes(m, &all, name, (at, close)).map(|(place, _)| statement(place)));
            given.extend(lent(m, &all, name, (at, close)).map(statement));
        }
        (names, given)
    });
    let bound: Vec<(Vec<String>, Vec<Span>)> = bound.collect();
    // A later `let` can hold the value that an earlier local gets after it.
    let mut known = 0;
    while asked.len() > known {
        known = asked.len();
        for (names, given) in &bound {
            if given.iter().any(|&code| reads_one(file, &asked, code)) {
                asked.extend(names.iter().cloned());
            }
        }
    }
    asked
}

/// Whether the code in `span` reads one of `names`, also in a text that captures it (`format!("{name}")`).
fn reads_one(file: &File, names: &BTreeSet<String>, span: Span) -> bool {
    locals(&file.m, span).iter().any(|(_, name)| names.contains(name))
        || captures(file.src, &file.m, span).iter().any(|(_, name)| names.contains(&*String::from_utf8_lossy(name)))
}

/// What a guard for another test does.
pub(super) const STARTS_ANOTHER: &str = "starts another test in a process of its own, and nothing after that runs for this one";

/// The hit of `rule` for `t`, which [`starts_another`] test before `at`.
pub(super) fn idle_hit(file: &File, t: &TestFn, at: usize, rule: Rule) -> Hit {
    anywhere_in(file, t, file.hit(at, rule, &t.name, format!("{STARTS_ANOTHER}, so name `{}` in `in_own_process`", t.name)))
}

/// Whether `path` is that of the test `t`: its name alone, to which a guard can add the modules itself, or the name
/// after all its modules. Where the modules of the file are not known, the path has to end as that of the test does.
fn names_test(file: &File, path: &str, t: &TestFn) -> bool {
    // How many names of `path`, from its end, are those of the test, when they do not differ.
    let shared = |t: &TestFn| {
        let mut own = modules(&file.m, t.fn_at);
        own.push(t.name.clone());
        let parts = path.rsplit("::").zip(own.iter().rev());
        parts.map(|(part, own)| part == own).try_fold(0, |count, same| same.then_some(count + 1))
    };
    let Some(named) = shared(t) else { return false };
    // The modules are compared in full only where the place of the file gives its module.
    let below = file.path.split_once("/src/").filter(|(root, _)| !root.split('/').any(|part| matches!(part, "tests" | "benches" | "examples")));
    let below = below.map(|(_, below)| below);
    if file.alternate_module
        || file.path.split('/').any(|part| part == "support")
        || below.is_none_or(|below| {
            below.starts_with("bin/")
                || !below.strip_suffix(".rs").is_some_and(|stem| {
                    stem.split('/').all(|part| {
                        part.as_bytes()
                            .split_first()
                            .is_some_and(|(&first, rest)| (first.is_ascii_alphabetic() || first == b'_') && rest.iter().copied().all(is_ident))
                    })
                })
        })
    {
        // A test of the same name in an inner module can be the one that a longer path names.
        let inner = |other: &TestFn| other.fn_at != t.fn_at && other.name == t.name && shared(other).is_some_and(|count| count > named);
        return !file.tests.iter().any(inner);
    }
    let own = super::counted_rows::file_modules(file.path, &modules(&file.m, t.fn_at));
    path.rsplit_once("::").is_none_or(|(of_test, _)| of_test.split("::").eq(own))
}

/// The first helper on the `path` from the test `t` to a change of the color settings whose `in_own_process` calls keep
/// `t` from going on along it. `code` is what runs of the file.
fn stopping_helper<'a>(file: &File, code: &[u8], helpers: &[Helper], path: &[&'a Helper], t: &TestFn) -> Option<&'a Helper> {
    path.iter().enumerate().find_map(|(i, &helper)| {
        let run = &helper.run;
        // Where the helper calls the next one, or changes the settings itself.
        let on = match path.get(i + 1) {
            Some(&next) => {
                helper_calls(file, code, helpers, t, run).into_iter().find(|&(_, called)| std::ptr::eq(&helpers[called], next)).map(|call| call.0)
            }
            None => helper.changes.iter().copied().find(|&at| !runs_alone(file, run, t, at)),
        };
        let guards = GUARDS.iter().flat_map(|name| words(code, name, run.open, on.unwrap_or(run.close))).collect();
        (!all_start(file, t, guards)).then_some(helper)
    })
}

/// The path of the test that the call of one of [`GUARDS`] at `guard` names with a literal.
fn guarded_test(file: &File, guard: usize) -> Option<String> {
    let m = &file.m;
    let open = skip_ws(m, guard + m[guard..].iter().take_while(|&&c| is_ident(c)).count());
    let name = (m.get(open) == Some(&b'(')).then(|| skip_ws(m, open + 1))?;
    literal(file, name).map(|(path, _)| path)
}

/// Whether the test asserts that the call whose arguments are in `open..=close` returns an error.
pub(super) fn expected_to_fail(m: &[u8], (open, close): Span) -> bool {
    let after = norm(&m[close + 1..statement_end(m, close + 1)]);
    // `assert!(app.run(…).is_err())`, not `!app.run(…).is_err()`.
    let asserted = || {
        let outer = enclosing_open(m, open).filter(|&outer| m[..outer].trim_ascii_end().ends_with(b"assert!"))?;
        let condition = split_args(m, outer + 1, matching(m, outer)?).into_iter().next().filter(|&(_, end)| close < end)?;
        let (from, to) = required_operand(m, condition, open)?;
        let (before, after) = (norm(&m[from..open]), norm(&m[close + 1..to]));
        let and = ".is_err_and";
        let fails = after == ".is_err()" || (after.starts_with(and) && matching(after.as_bytes(), and.len()) == Some(after.len() - 1));
        Some(fails && !before.starts_with('!') && !compares(m, (from, open)))
    };
    [".unwrap_err()", ".expect_err("].iter().any(|e| after.starts_with(e)) || asserted() == Some(true)
}

/// Whether the code has a comparison outside its brackets. Generic arguments (`app::<Fake>()`) and
/// the type of a path (`<App as Make>::new()`) are in brackets too.
fn compares(m: &[u8], (from, to): Span) -> bool {
    let mut at = from;
    while at < to {
        let opens_type = || matches!(m[from..at].trim_ascii_end().last(), None | Some(b':' | b'&'));
        at = match m[at] {
            b'(' | b'[' | b'{' => matching(m, at).map_or(to, |close| close + 1),
            b'<' if opens_type() => angle_end(m, at),
            b'<' | b'>' => return true,
            b'=' | b'!' if m[at + 1] == b'=' => return true,
            _ => at + 1,
        };
    }
    false
}

/// The operand with the bracket at `at` that has to be true for the condition in `from..to` to be:
/// the whole condition, or the part between two `&&`. With a `||` beside it, none has to be.
fn required_operand(m: &[u8], (from, to): Span, at: usize) -> Option<Span> {
    let (mut start, mut end, mut depth) = (from, to, 0usize);
    // The last `|` or `^` before the bracket. One after it is a part of what follows the call.
    let mut joined = None;
    for i in from..to {
        match m[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b'|' if depth == 0 && m[i + 1] == b'|' => return None,
            b'|' | b'^' if depth == 0 && i < at => joined = Some(i),
            b'&' if depth == 0 && m[i + 1] == b'&' => {
                if i < at {
                    start = i + 2;
                } else {
                    end = end.min(i);
                }
            }
            _ => {}
        }
    }
    joined.is_none_or(|i| i < start).then_some((start, end))
}

/// Whether the string at `at` is a command that changes the color settings in use, with
/// parameters that do: an intent, a policy, a switch, or a profile other than the working sRGB
/// written as a name, a constant or a plain variable. The working RGB space is sRGB until a test
/// changes it, which this rule reports there, so sRGB and `null` put it back. A value read from
/// something else, such as `working.rgb`, can be the one in use already. A command the test
/// expects to fail, or compares with the ones it gets, changes nothing.
fn changes_color(file: &File, at: usize) -> bool {
    let keys: &[&str] = match literal(file, at) {
        Some((id, _)) if id == "edit.assignProfile" => &["rgb", "cmyk"],
        Some((id, _)) if id == "edit.colorSettings" => COLOR_SETTINGS,
        _ => return false,
    };
    let m = &file.m;
    let Some((open, close)) = enclosing_open(m, at).and_then(|open| Some((open, matching(m, open)?))) else { return false };
    if m[open] == b'(' && expected_to_fail(m, (open, close)) {
        return false;
    }
    let mut outer = Some(open);
    while let Some(at) = outer {
        let before = m[..at].trim_ascii_end();
        // A batch the test runs, also inside the assertion on its result.
        if m[at] == b'(' && [&b"execute"[..], b"run"].iter().any(|run| before.ends_with(run)) {
            break;
        }
        if before.strip_suffix(b"!").is_some_and(|name| [&b"assert_eq"[..], b"assert_ne"].iter().any(|a| name.ends_with(a))) && m[open] != b'(' {
            return false;
        }
        outer = enclosing_open(m, at);
    }
    let params = file.src_norm((at, close.min(statement_end(m, at))));
    keys.iter().any(|key| {
        params.split_once(&format!("\"{key}\":")).is_some_and(|(_, value)| {
            let value = value.split([',', '}']).next().unwrap_or_default();
            if *key == "bpc" || key.starts_with("ask") {
                return matches!(value, "true" | "false");
            }
            if value.starts_with('"') {
                return !value.starts_with("\"sRGB");
            }
            let name = value.rsplit_once("cms::").map_or(value, |(_, name)| name);
            !matches!(name, "SRGB" | "null" | "true" | "false") && name.bytes().all(is_ident) && !name.starts_with(|c: char| c.is_ascii_digit())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn found(path: &str, src: &str, rule: &str) -> Vec<(usize, String)> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == rule).map(|h| (h.line, h.test)).collect()
    }

    fn folders(src: &str) -> Vec<(usize, String)> {
        found("crates/x/src/tests.rs", src, "shared-folder")
    }

    fn colors(src: &str) -> Vec<(usize, String)> {
        found("crates/x/src/tests.rs", src, "shared-color")
    }

    #[test]
    fn a_process_guard_names_the_tests_file_module() {
        let check = |file, path: &str| {
            let body = format!("    if !in_own_process(\"{path}\") {{ return; }}\n");
            found(file, &assigning(&body), "shared-color").len()
        };
        let test = "image_theme_uses_the_working_space";
        for file in ["crates/x/src/art/current.rs", "crates/x/src/art/current/mod.rs"] {
            assert_eq!(check(file, &format!("art::other::{test}")), 1);
            assert_eq!(check(file, &format!("art::current::{test}")), 0);
            assert_eq!(check(file, test), 0, "the guard can add the modules");
        }
        // The path has a module less or more than that of the test. The test of a crate root has no module.
        for (file, path) in
            [("crates/x/src/art/current.rs", "current"), ("crates/x/src/art/current.rs", "other::art::current"), ("crates/x/src/lib.rs", "other")]
        {
            assert_eq!(check(file, &format!("{path}::{test}")), 1, "{file}: {path}");
        }
        assert_eq!(check("crates/x/src/lib.rs", test), 0);
        for file in ["crates/x/src/bin/current.rs", "crates/x/src/support/current.rs"] {
            assert_eq!(check(file, &format!("other::{test}")), 0);
        }
        let src = assigning(&format!("    if !in_own_process(\"other::{test}\") {{ return; }}\n"));
        let path = "crates/x/src/current.rs";
        let parent = "crates/x/src/lib.rs";
        for decl in ["include!(\n    \"current.rs\"\n);", "#[path = \"current.rs\"]\nmod other;"] {
            let sources = [(parent, decl)];
            let overrides = super::super::path_overrides(sources);
            let ctx = Ctx { alternate_modules: super::super::alternate_modules(&overrides, sources), ..Ctx::default() };
            assert!(lint_file(path, &src, &ctx).iter().all(|hit| hit.rule.id() != "shared-color"));
        }
    }

    /// Two tests that name their folder with `one` and `two`.
    fn pair(one: &str, two: &str) -> String {
        let test = |name: &str, folder: &str| {
            format!(
                "#[test]\nfn {name}() {{\n    let dir = std::env::temp_dir().join({folder});\n    std::fs::create_dir_all(&dir).unwrap();\n    \
                 assert_eq!(write(&dir), 1);\n    std::fs::remove_dir_all(&dir).unwrap();\n}}\n"
            )
        };
        test("one", one) + &test("two", two)
    }

    const HARD: &str = "format!(\"vectorcraft-cut-file-hard-{}\", std::process::id())";

    /// The two hard-link tests of the cutting files shared a folder, and each removed it.
    #[test]
    fn two_tests_of_one_folder_are_found_and_a_name_each_passes() {
        let shared = [(3, "one".to_owned()), (10, "two".to_owned())];
        assert_eq!(folders(&pair(HARD, HARD)), shared);
        assert!(folders(&pair(HARD, &HARD.replace("hard", "claimed"))).is_empty());
        assert_eq!(folders(&pair("\"vectorcraft-links\"", "\"vectorcraft-links\"")), shared);
        assert!(folders(&pair(HARD, &HARD.replace("{}", "{:08x}"))).is_empty(), "written another way");
        assert!(folders(&pair("\"vectorcraft\").join(\"a\"", "\"vectorcraft\").join(\"b\"")).is_empty());
        let named = HARD.replace("{}", "{pid}").replace(", std::process::id()", "");
        let local = pair(&named, HARD).replace("    let dir", "    let pid = std::process::id();\n    let dir");
        assert_eq!(folders(&local).len(), 2);
    }

    /// The helper of the Save tests empties the folder it is given the name of.
    #[test]
    fn a_function_called_with_one_name_twice_is_found() {
        let src = "fn dir(tag: &str) -> PathBuf {\n    let d = std::env::temp_dir().join(format!(\"vectorcraft-save-{tag}-{}\", std::process::id()));\n    \
                   let _ = std::fs::remove_dir_all(&d);\n    d\n}\n\
                   #[test]\nfn the_format_is_kept() { assert_eq!(save(&dir(\"save-link-format\")), 1); }\n\
                   #[test]\nfn the_warnings_are_kept() { assert_eq!(save(&dir(\"save-link-format\")), 2); }\n";
        assert_eq!(folders(src), [(7, "the_format_is_kept".to_owned()), (9, "the_warnings_are_kept".to_owned())]);
        assert!(folders(&src.replacen("&dir(\"save-link-format\")", "&dir(\"save-link-warnings\")", 1)).is_empty());
        let guard = src
            .replace("fn dir(tag: &str) -> PathBuf {", "impl Folder {\nfn new(tag: &str) -> Self {")
            .replace("    d\n}\n", "    Self(d)\n}\n}\n")
            .replace("&dir(", "&Folder::new(");
        assert_eq!(folders(&guard).len(), 2);
        assert!(folders(&guard.replacen("Folder::new(\"", "Other::new(\"", 1)).is_empty());
    }

    /// Each test removes its own file of a folder that both keep.
    #[test]
    fn files_of_one_kept_folder_pass() {
        let kept = "fn tmp(name: &str) -> PathBuf {\n    let d = std::env::temp_dir().join(\"vectorcraft-cli\");\n    std::fs::create_dir_all(&d).unwrap();\n    \
                    d.join(name)\n}\n\
                    #[test]\nfn one() { let out = tmp(\"a.png\"); assert_eq!(save(&out), 1); std::fs::remove_file(&out).unwrap(); }\n\
                    #[test]\nfn two() { let out = tmp(\"b.png\"); assert_eq!(save(&out), 1); std::fs::remove_file(&out).unwrap(); }\n";
        assert!(folders(kept).is_empty());
        let once = kept
            .replace("    let d = std", "    static DIR: OnceLock<PathBuf> = OnceLock::new();\n    let dir = DIR.get_or_init(|| {\n    let d = std")
            .replace("    std::fs::create", "    let _ = std::fs::remove_dir_all(&d);\n    std::fs::create")
            .replace("    d.join(name)", "    d\n    });\n    dir.join(name)");
        assert!(once.contains("    dir.join(name)") && folders(&once).is_empty(), "made once");
        let whole = kept.replace("    d.join(name)\n", "    d\n");
        assert_eq!(folders(&whole).len(), 2, "the folder itself");
        assert!(folders(&pair("\"a\"", "\"a\"").replace("std::env::temp_dir()", "vectorcraft_testkit::temp_dir(name)")).is_empty());
    }

    /// Two modules, `x` and `y`, can each have an `a` of its own with a `TURN` in it.
    #[test]
    fn one_path_in_two_modules_is_two_mutexes() {
        let shared = pair(HARD, HARD);
        let (one, two) = shared.split_once("}\n#[test]").unwrap();
        let inner = "mod a {\n    pub static TURN: Mutex<()> = Mutex::new(());\n}\n";
        let turn = |test: &str, lock: &str| test.replace("    let dir", &format!("    let _turn = {lock}.lock().unwrap();\n    let dir"));
        let split =
            |lock: &str, y: &str| folders(&format!("mod x {{\n{inner}{}}}\n}}\nmod y {{\n{y}#[test]{}}}\n", turn(one, lock), turn(two, lock))).len();
        assert_eq!(split("a::TURN", inner), 2, "one path, two mutexes");
        assert_eq!(split("a::TURN", "use super::x::a;\n"), 0, "the only `a` of the file");
        assert_eq!(split("crate::x::a::TURN", inner), 0, "a path from the crate");
        let renamed = format!(
            "mod x {{\n{inner}{}}}\n}}\nmod z {{\n{inner}}}\nmod y {{\nuse crate::z as x;\n#[test]{}}}\n",
            turn(one, "a::TURN"),
            turn(two, "x::a::TURN")
        );
        assert_eq!(folders(&renamed).len(), 2, "another module under the name of the first");
        let beside = |outer: &str| folders(&format!("{outer}mod x {{\n{inner}}}\n{}", turn(&shared, "a::TURN"))).len();
        assert_eq!((beside(inner), beside("use x::a;\n")), (0, 0), "both tests name the `a` beside them, or the only one");
        assert_eq!(beside(&format!("mod y {{\n{inner}}}\nuse x::a;\n")), 0, "both tests name the `a` their module imports");
        let own = |test: &str, import: &str| turn(test, "a::TURN").replacen("    let _turn", &format!("    use {import};\n    let _turn"), 1);
        let imported =
            |a: &str, b: &str| folders(&format!("mod x {{\n{inner}}}\nmod y {{\n{inner}}}\n{}}}\n#[test]{}", own(one, a), own(two, b))).len();
        assert_eq!((imported("x::a", "y::a"), imported("x::*", "y::*")), (2, 2), "each test imports an `a` of its own");
        assert_eq!(imported("std::io::Write", "std::io::Read"), 0, "imports of other names");
        assert_eq!((imported("x::a", "x::a"), imported("x::*", "x::a")), (0, 0), "each test imports the same `a`");
        let chosen = |module: &str| format!("crate::tests::{module} as chosen;\n    use chosen::a");
        assert_eq!(imported(&chosen("x"), &chosen("y")), 2, "an import through another import of the test");
        assert_eq!((imported(&chosen("x"), &chosen("x")), imported(&chosen("x"), "x::a")), (0, 0), "the same `a` through one");
        let spelled = format!("mod x {{\n{inner}}}\n{}}}\n#[test]{}", own(one, "x::a"), turn(two, "x::a::TURN"));
        assert_eq!(folders(&spelled).len(), 0, "the only `TURN` of the file, by two paths");
        let local = format!("{inner}{}}}\n#[test]{}", turn(one, "a::TURN"), turn(two, "self::a::TURN"));
        let own_module = local.replacen("    let _turn", &format!("{inner}    let _turn"), 1);
        assert_eq!((folders(&local).len(), folders(&own_module).len()), (0, 2), "a module that a test declares in its own block");
        let beside_main = local.replace("self::a", "crate::a");
        assert_eq!(found("crates/x/tests/it/sub.rs", &beside_main, "shared-folder").len(), 2, "the `a` of another file of the test crate");
        assert_eq!(found("crates/x/tests/it.rs", &beside_main, "shared-folder").len(), 0, "the `a` of the only file");
        let child_file = format!("mod a;\n{}}}\nmod x {{\nuse super::a;\n#[test]{}}}\n", turn(one, "a::TURN"), turn(two, "a::TURN"));
        assert_eq!(folders(&child_file).len(), 0, "a module of this file that another file holds");
        let wrapped = child_file.replace("mod a;", "mod z {\npub mod a;\n}\nuse z::a;").replace("use super::a;", "use super::z::a;");
        assert_eq!(folders(&wrapped).len(), 0, "a module of an inline module that another file holds");
        let starred = |a: &str, b: &str| {
            let both = own(one, &format!("{a}::*;\n    use far::*")) + "}\n#[test]" + &own(two, &format!("{b}::*;\n    use far::*"));
            folders(&format!("mod far;\nmod x {{\n{inner}}}\nmod y {{\n{inner}}}\n{both}")).len()
        };
        assert_eq!((starred("x", "y"), starred("x", "x")), (2, 0), "what a `*` of another file can hold does not count");
        let two_statics = format!("mod x {{\n{inner}}}\nmod y {{\n{inner}}}\n{}", turn(&shared, "TURN"));
        assert_eq!(folders(&two_statics).len(), 2, "a `TURN` that nothing brings in");
        assert_eq!(folders(&format!("use super::*;\n{two_statics}")).len(), 0, "one `TURN` that another file can declare");
        let nested = |import: &str| {
            let block = |from: &str| format!("    {{\n    use {from};\n    let _turn");
            let test = own(one, "y::a").replacen("    let _turn", &block(import), 1) + "    }\n";
            folders(&format!("mod x {{\n{inner}}}\nmod y {{\n{inner}}}\n{test}}}\n#[test]{}", own(two, "x::a"))).len()
        };
        assert_eq!((nested("x::*"), nested("std::io::Read")), (0, 2), "the import of the innermost block comes first");
    }

    /// `src/bin/foo.rs` starts a binary, or is a module of a library.
    #[test]
    fn a_path_from_the_crate_names_the_mutex_of_a_binary() {
        let shared = pair(HARD, HARD);
        let (one, two) = shared.split_once("}\n#[test]").unwrap();
        let turn = |test: &str, lock: &str| test.replace("    let dir", &format!("    let _turn = {lock}::TURN.lock().unwrap();\n    let dir"));
        let within = |path: &str, a: &str, b: &str| {
            let src = format!("mod a {{\n    pub static TURN: Mutex<()> = Mutex::new(());\n}}\n{}}}\n#[test]{}", turn(one, a), turn(two, b));
            found(&format!("crates/x/{path}"), &src, "shared-folder").len()
        };
        for root in ["src/bin/foo.rs", "src/bin/foo/main.rs"] {
            assert_eq!(within(root, "a", "crate::a"), 0, "{root} starts a binary");
            assert_eq!(within(root, "a", "crate::bin::foo::a"), 0, "{root} is a module of a library");
        }
        assert_eq!(within("src/bin/foo.rs", "super::far::a", "crate::bin::far::a"), 0, "a file beside a module of a library");
        let sub = |a: &str, b: &str| within("src/bin/foo/sub.rs", a, b);
        assert_eq!((sub("a", "crate::sub::a"), sub("a", "crate::a")), (0, 2), "a module of a binary");
        assert_eq!(sub("super::far::a", "crate::far::a"), 0, "a file beside a module of a binary");
        let below = |b: &str| within("src/bin/foo/mod.rs", "a", b);
        assert_eq!((below("crate::foo::a"), below("crate::bin::foo::a"), below("crate::a")), (0, 0, 2), "a module that `foo/mod.rs` holds");
        assert_eq!(within("tests/it/bin/foo.rs", "a", "crate::a"), 2, "a module `bin` of a test crate");
    }

    /// The first `a` of `use a::a` is not the name that the import brings in.
    #[test]
    fn an_import_of_the_name_it_starts_with_is_looked_up_around_it() {
        let shared = pair(HARD, HARD);
        let (one, two) = shared.split_once("}\n#[test]").unwrap();
        let own = |test: &str, import: &str| {
            test.replacen("    let dir", &format!("    use {import};\n    let _turn = a::TURN.lock().unwrap();\n    let dir"), 1)
        };
        let nested = "pub mod a {\npub mod a {\n    pub static TURN: Mutex<()> = Mutex::new(());\n}\n}\n";
        let imported = |a: &str, b: &str| {
            folders(&format!("{nested}mod x {{\n{nested}}}\nmod y {{\n{nested}}}\n{}}}\n#[test]{}", own(one, a), own(two, b))).len()
        };
        assert_eq!((imported("a::a", "crate::tests::a::a"), imported("a::a", "x::a::a")), (0, 2), "the `a` around the block");
        let starred = "x::*;\n    use a::a";
        assert_eq!((imported(starred, "x::a::a"), imported(starred, "y::a::a")), (0, 2), "the `a` that a `*` brings in");
    }

    /// The modules `common` and `other` can each have an `a` with a `TURN` in it, and the modules
    /// `x` and `y` can import the same one.
    #[test]
    fn an_import_names_the_mutex_it_leads_to() {
        let shared = pair(HARD, HARD);
        let (one, two) = shared.split_once("}\n#[test]").unwrap();
        let inner = "mod a {\n    pub static TURN: Mutex<()> = Mutex::new(());\n}\n";
        let turn = |test: &str, lock: &str| test.replace("    let dir", &format!("    let _turn = {lock}.lock().unwrap();\n    let dir"));
        let found = |x: (&str, &str), y: (&str, &str)| {
            let declared = format!("mod common {{\npub {inner}}}\nmod other {{\npub {inner}}}\nmod again {{\npub use super::common::a;\n}}\n");
            let tests = |name: &str, import: &str, test: String| format!("mod {name} {{\n{import}\n{test}}}\n}}\n");
            let (one, two) = (turn(one, x.1), format!("#[test]{}", turn(two, y.1).trim_end_matches("}\n")));
            folders(&(declared + &tests("x", x.0, one) + &tests("y", y.0, two))).len()
        };
        let common = ("use crate::tests::common::a;", "a::TURN");
        assert_eq!(found(common, common), 0, "both modules import one `a`");
        assert_eq!(found(common, ("use crate::tests::other::a;", "a::TURN")), 2, "each module imports an `a` of its own");
        for same in [
            ("use super::common::a;", "a::TURN"),
            ("use super::common::{self, a};", "a::TURN"),
            ("use super::common::a::{self};", "a::TURN"),
            ("use super::{common::{a}, other};", "a::TURN"),
            ("use super::other as b;\nuse super::common::a;", "a::TURN"),
            ("use super::common::*;", "a::TURN"),
            ("use super::again::a;", "a::TURN"),
            ("use super::common::a::TURN;", "TURN"),
            ("", "crate::tests::common::a::TURN"),
        ] {
            assert_eq!(found(common, same), 0, "{same:?} is the same mutex");
            assert_eq!(found(("use super::other::a;", "a::TURN"), same), 2, "{same:?} is another mutex");
        }
        let far = ("use crate::far::a;", "a::TURN");
        assert_eq!((found(far, far), found(far, common)), (0, 2), "a module of another file");
        let below = |import: &str| found((import, "a::TURN"), ("use crate::tests::far::a;", "a::TURN"));
        assert_eq!((below("use super::far::a;"), below("use super::super::far::a;")), (0, 2), "a file below this one, then one beside it");
        let renamed = ("use super::common::a as b;", "b::TURN");
        assert_eq!((found(renamed, common), found(renamed, ("use super::other::a as b;", "b::TURN"))), (0, 2), "a name of the import's own");
        let twice = |of: &str| {
            format!("mod p {{\npub use crate::tests::{of}::a;\n}}\nmod q {{\npub use crate::tests::{of}::a;\n}}\nuse self::{{p::*, q::*}};")
        };
        assert_eq!(found((&twice("common"), "a::TURN"), (&twice("other"), "a::TURN")), 2, "two imports that lead to one `a`");
        assert_eq!(found((&twice("common"), "a::TURN"), common), 0, "the same `a` by one import");
        // `q` takes `a` from `p`, which takes every name from `q`.
        let circle = |of: &str| {
            format!("pub mod p {{\npub use super::q::*;\npub use crate::{of}::*;\n}}\nmod q {{\npub use super::p::a;\n}}\nuse self::p::a;")
        };
        assert_eq!(found((&circle("tests::common"), "a::TURN"), common), 0, "an import that leads back adds nothing");
        assert_eq!(found((&circle("tests::other"), "a::TURN"), common), 2, "another `a` through such a circle");
        assert_eq!(found((&circle("far"), "a::TURN"), ("", "crate::tests::x::p::a::TURN")), 0, "a circle that the file does not end");
        for own in ["use a::a;", "use a::b;\nuse b::a;"] {
            assert_eq!(found((own, "a::TURN"), (own, "a::TURN")), 0, "{own} ends");
        }
        let every = ("use crate::far::*;", "a::TURN");
        assert_eq!(found(every, every), 0, "names that the file does not show");
        assert_eq!(found(("use super::y::*;", "a::TURN"), ("use super::x::*;", "a::TURN")), 0, "two modules that import each other");
    }

    #[test]
    fn folders_the_tests_do_not_share_at_once_pass() {
        let shared = pair(HARD, HARD);
        assert!(folders(&shared.replace("    std::fs::remove_dir_all(&dir).unwrap();\n", "")).is_empty(), "never removed");
        assert!(folders(&shared.replace("    let dir", "    let _turn = TURN.lock().unwrap();\n    let dir")).is_empty(), "one at a time");
        let turns = |statics: &str| {
            folders(&format!("{statics}{}", shared.replace("    let dir", "    let _turn = TURN.lock().unwrap();\n    let dir"))).len()
        };
        let one = "static TURN: Mutex<()> = Mutex::new(());\n";
        let two = "mod a {\n    static TURN: Mutex<()> = Mutex::new(());\n}\nmod b {\n    static mut TURN: Mutex<()> = Mutex::new(());\n}\n";
        assert_eq!((turns(one), turns(two)), (0, 2), "one mutex, then two of one name");
        let named = folders(&format!("{two}{}", shared.replace("    let dir", "    let _turn = a::TURN.lock().unwrap();\n    let dir")));
        assert!(named.is_empty(), "the path names one of the two");
        let two_locks = shared
            .replacen("    let dir", "    let _a = A.lock();\n    let dir", 1)
            .replace("}\n#[test]\nfn two() {\n", "}\n#[test]\nfn two() {\n    let _b = B.lock();\n");
        assert_eq!((two_locks.matches(".lock()").count(), folders(&two_locks).len()), (2, 2), "two locks do not take turns");
        assert_eq!(folders(&two_locks.replace("A.lock", "a::TURN.lock").replace("B.lock", "b::TURN.lock")).len(), 2, "one name, two locks");
        let held = shared.replace("    let dir", "    let turn = TURN.lock();\n    let dir");
        assert_eq!(folders(&shared.replace("let dir", "let mut dir")).len(), 2, "a folder in a binding that changes");
        let copied = shared.replace("    let dir", "    let _turn = TURN.lock().unwrap().clone();\n    let dir");
        assert_eq!(folders(&copied).len(), 2, "a copy of what the lock holds");
        assert!(
            folders(&shared.replace("    let dir", "    let _turn = TURN.lock().expect(\"turn\");\n    let dir")).is_empty(),
            "expect keeps the guard"
        );
        assert!(
            folders(&shared.replace("    let dir", "    let _turn = TURN.lock().expect(&message());\n    let dir")).is_empty(),
            "expect with a call in its message keeps the guard"
        );
        let deref =
            |prefix: &str| folders(&shared.replace("    let dir", &format!("    let turn = {prefix}TURN.lock().unwrap();\n    let dir"))).len();
        assert_eq!((deref("*"), deref("&*"), deref("&mut *")), (2, 0, 0), "a copy of the data, then borrows of the guard");
        let some = |attr: &str| folders(&shared.replace("#[test]\nfn two", &format!("#[test]\n{attr}\nfn two"))).len();
        assert_eq!((some("#[ignore]"), some("#[cfg_attr(windows, ignore = \"slow\")]")), (0, 2), "ignored on some targets only");
        assert_eq!((some("# [ignore]"), some("#\n[ ignore ]")), (0, 0), "space inside the attribute");
        assert!(folders(&held.replace("(&dir).unwrap();\n}", "(&dir).unwrap();\n    drop(turn);\n}")).is_empty(), "dropped at the end");
        assert_eq!(folders(&held.replace("    assert_eq!", "    drop(turn);\n    assert_eq!")).len(), 2, "dropped before the folder is removed");
        let own = |name: &str| {
            let guard =
                format!("    if !in_own_process(\"tests::one\") {{\n        return;\n    }}\n    let dir = std::env::temp_dir().join({name});");
            folders(&pair(name, name).replacen(&format!("    let dir = std::env::temp_dir().join({name});"), &guard, 1)).len()
        };
        assert_eq!((own(HARD), own("\"vectorcraft-links\"")), (0, 2), "a fixed name is the same in every process");
        for apart in ["let _ = TURN.lock().unwrap();", "{ let _turn = TURN.lock().unwrap(); }", "let _turn = turn.lock().unwrap();"] {
            assert_eq!(folders(&shared.replace("    let dir", &format!("    {apart}\n    let dir"))).len(), 2, "{apart}");
        }
        assert!(folders(&shared.replacen("#[test]", "#[cfg(windows)]\n#[test]", 1).replace("}\n#[test]", "}\n#[cfg(unix)]\n#[test]")).is_empty());
        assert_eq!(folders(&shared.replacen("#[test]", "#[cfg(unix)]\n#[test]", 1)).len(), 2, "both run on FreeBSD");
        assert!(folders(&shared.replacen("    let dir", "    if !in_own_process(\"tests::one\") { return; }\n    let dir", 1)).is_empty());
        // `one` starts `two`, so only `two` makes the folder.
        for name in [HARD, "\"vectorcraft-links\""] {
            let two = pair(name, name).replacen("    let dir", "    if !in_own_process(\"tests::two\") { return; }\n    let dir", 1);
            let found: Vec<(String, String)> = lint_file("crates/x/src/tests.rs", &two, &Ctx::default())
                .into_iter()
                .filter(|hit| hit.rule.id() == "shared-folder")
                .map(|hit| (hit.test, hit.note))
                .collect();
            assert_eq!(found.len(), 1, "{name}: {found:?}");
            assert!(found[0].0 == "one" && found[0].1.starts_with(super::STARTS_ANOTHER), "{name}: {found:?}");
        }
        // Both tests have the name `one`, and the longer path is that of the one in the inner module.
        let one = pair(HARD, HARD).split_once("#[test]\nfn two").unwrap().0.to_owned();
        let guard = |path: &str| one.replace("    let dir", &format!("    if !in_own_process(\"{path}\") {{ return; }}\n    let dir"));
        let nested = |outer: &str, inner: &str| {
            let src = format!("mod tests {{\n{}mod {inner} {{\n{}}}\n}}\n", guard(outer), guard(&format!("tests::{inner}::one")));
            found("crates/x/src/lib.rs", &src, "shared-folder").len()
        };
        assert_eq!([nested("tests::one", "inner"), nested("tests::one", "tests")], [0, 0], "each guard names its own test");
        assert_eq!([nested("tests::inner::one", "inner"), nested("tests::tests::one", "tests")], [1, 1], "the outer guard names the inner test");
        // `tests.rs` gives its own test the path `tests::one`, and the one in its module `tests` `tests::tests::one`.
        for (path, count) in [("tests::one", 0), ("tests::tests::one", 1)] {
            let src = format!("{}mod tests {{\n{}}}\n", guard(path), guard("tests::tests::one"));
            assert_eq!(folders(&src).len(), count, "{path}");
        }
        // The shared process returns at the first guard, and the process that it starts can return at the second.
        for (first, second, in_engine, in_other) in [("tests::one", "tests::two", 0, 1), ("tests::two", "tests::one", 1, 1)] {
            let both = [first, second].map(|path| format!("    if !in_own_process(\"{path}\") {{ return; }}\n")).concat();
            let own = |path: &str| format!("    if !in_own_process(\"{path}\") {{ return; }}\n");
            let src = shared.replacen("    let dir", &format!("{both}    let dir"), 1);
            let (one, two) = src.split_once("#[test]\nfn two").unwrap();
            let src = format!("{one}#[test]\nfn two{}", two.replacen("    let dir", &format!("{}    let dir", own("tests::two")), 1));
            let reported = |path: &str| found(path, &src, "shared-folder").len();
            assert_eq!([reported("crates/engine/src/tests.rs"), reported("crates/x/src/tests.rs")], [in_engine, in_other], "{first} first");
        }
        // Only the guard that the folder is behind names the test that runs.
        let both = "    if !in_own_process(\"tests::one\") { return; }\n    #[cfg(any())]\n    in_own_process(\"tests::two\");\n    let dir";
        assert!(folders(&shared.replacen("    let dir", both, 1)).is_empty(), "a call that guards nothing");
        let counted = "format!(\"vectorcraft-{}\", NEXT.fetch_add(1, Ordering::Relaxed))";
        assert!(folders(&pair(counted, counted)).is_empty(), "a name the rule cannot work out");
    }

    /// A test of the recolor panel's image theme, with `guard` before it assigns the profile.
    fn assigning(guard: &str) -> String {
        format!(
            "#[test]\nfn image_theme_uses_the_working_space() {{\n{guard}    cms::with_active(profile(), || {{\n        let mut s = session();\n        \
             s.execute(\"edit.assignProfile\", &json!({{\"rgb\": cms::PROPHOTO_RGB}})).unwrap();\n        assert_eq!(theme(&s), 1);\n    }});\n}}\n"
        )
    }

    /// A guard that starts the test again in a process of its own, marked by a variable.
    const STARTS_CHILD: &str = "    if std::env::var_os(CHILD).is_none() {\n        assert!(Command::new(std::env::current_exe().unwrap()).arg(NAME).env(CHILD, \"1\").status().unwrap().success());\n        return;\n    }\n";

    /// `with_active` holds only for its own thread, so the assigned profile reaches other tests.
    #[test]
    fn a_profile_assigned_beside_other_tests_is_found() {
        let shared = assigning("");
        assert_eq!(colors(&shared), [(5, "image_theme_uses_the_working_space".to_owned())]);
        let guard = "    if !crate::tests::in_own_process(\"tests::image_theme_uses_the_working_space\") {\n        return;\n    }\n";
        assert!(colors(&assigning(guard)).is_empty());
        assert_eq!(colors(&assigning(&guard.replace("::image_theme", "::another"))).len(), 1, "the guard starts another test");
        let nested =
            assigning(&guard.replace("if !crate", "if crate").replace("        return;\n    }\n", "")).replace("    });\n}\n", "    });\n    }\n}\n");
        assert!(colors(&nested).is_empty());
        assert_eq!(colors(&nested.replace("if crate", "if !crate")).len(), 1);
        let child = STARTS_CHILD;
        assert!(colors(&assigning(child)).is_empty());
        let unmarked = |condition: &str, child: &str| colors(&assigning(&child.replace("if std::env::var_os(CHILD).is_none()", condition))).len();
        assert_eq!(unmarked("if skipped()", child), 1, "the branch reads no marker of the child");
        assert_eq!(unmarked("if std::env::var_os(CHILD).is_none() && skipped()", child), 1, "another condition decides");
        let otherwise = child.replace("is_none() {\n", "is_some() {\n        run();\n    } else {\n");
        assert!(colors(&assigning(&otherwise)).is_empty(), "the child starts in the `else`");
        assert_eq!(
            colors(&assigning(&otherwise.replace("if std::env::var_os(CHILD).is_some()", "if skipped()"))).len(),
            1,
            "an `else` of another condition"
        );
        assert_eq!(colors(&assigning(&child.replace(".arg(NAME).env(CHILD, \"1\")", ""))).len(), 1, "the child is given no marker");
        assert_eq!(colors(&assigning("    let exe = std::env::current_exe().unwrap();\n")).len(), 1, "starts nothing");
        assert_eq!(colors(&assigning(&guard.replace("        return;\n", ""))).len(), 1, "goes on in the shared process");
        let unread = "    let _child = in_own_process(\"tests::t\");\n    if skipped() {\n        return;\n    }\n";
        assert_eq!(colors(&assigning(unread)).len(), 1, "the return is another condition's");
        let sometimes = guard.replace("        return;\n", "        if skipped() {\n            return;\n        }\n");
        assert_eq!(colors(&assigning(&sometimes)).len(), 1, "the shared process can go on");
        assert_eq!(colors(&assigning(&format!("    if skipped() {{\n{guard}    }}\n"))).len(), 1, "the guard may not run");
        assert_eq!(colors(&assigning(&guard.replacen(") {", ") && skipped() {", 1))).len(), 1, "another condition decides");
        assert_eq!(colors(&assigning(&format!("    #[cfg(unix)]\n{guard}"))).len(), 1, "no guard on Windows");
        // Taking the guard out of a test changes the lines beside it, not the one that assigns.
        let hits = lint_file("crates/x/src/tests.rs", &shared, &Ctx::default());
        let reported: Vec<usize> = (0..12).filter(|&line| touches(&hits[0], Some(&[line].into()))).collect();
        assert_eq!(reported, (1..=8).collect::<Vec<_>>());
        for (from, to) in [
            ("\"rgb\": cms::PROPHOTO_RGB", "\"rgb\": null"),
            ("\"rgb\": cms::PROPHOTO_RGB", "\"rgb\": cms::SRGB"),
            (".unwrap();\n        assert_eq!", ".unwrap_err();\n        assert_eq!"),
            ("\"rgb\": cms::PROPHOTO_RGB", "\"rgb\": working.rgb"),
            ("\"rgb\": cms::PROPHOTO_RGB", "\"rgb\": 5"),
            ("edit.assignProfile", "edit.convertToProfile"),
        ] {
            assert!(colors(&shared.replace(from, to)).is_empty(), "{to}");
        }
        assert!(found("crates/x/tests/color_settings.rs", &shared, "shared-color").is_empty(), "a binary of its own");
    }

    /// A change in a function of the file is the change of the test that calls it, here or through
    /// another function.
    #[test]
    fn a_profile_assigned_in_a_helper_is_found() {
        let helper = "fn tagged(working: &str) {\n    let mut s = session();\n    \
                      s.execute(\"edit.assignProfile\", &json!({\"rgb\": working})).unwrap();\n    assert_eq!(theme(&s), 1);\n}\n";
        let test = |name: &str, body: &str| format!("#[test]\nfn {name}() {{\n{body}}}\n");
        let guard = |name: &str| format!("    if !crate::tests::in_own_process(\"tests::{name}\") {{\n        return;\n    }}\n");
        let call = "    tagged(cms::DISPLAY_P3);\n";
        assert_eq!(colors(&(test("one", call) + helper)), [(3, "one".to_owned())]);
        assert!(colors(&(test("one", &(guard("one") + call)) + helper)).is_empty(), "the test runs in a process of its own");
        let through = "fn both() {\n    tagged(cms::DISPLAY_P3);\n}\n";
        assert_eq!(colors(&(test("one", "    both();\n") + through + helper)), [(3, "one".to_owned())]);

        // A guard in the helper starts the test it names, whichever test calls the helper.
        let guarded = helper.replacen("{\n", &format!("{{\n{}", guard("one")), 1);
        let two = test("one", call) + &test("two", call) + &guarded;
        assert_eq!(colors(&two), [(7, "two".to_owned())]);
        let hits = lint_file("crates/x/src/tests.rs", &two, &Ctx::default());
        let color: Vec<_> = hits.iter().filter(|h| h.rule.id() == "shared-color").collect();
        assert_eq!(color.len(), 1);
        assert!(color[0].note.contains("`tagged` starts another test"), "{}", color[0].note);
        // A change of the helper, which starts on line 9, is a change of the hit.
        let reported: Vec<usize> = (1..=20).filter(|&line| touches(color[0], Some(&[line].into()))).collect();
        assert_eq!(reported, (5..=16).collect::<Vec<_>>());

        // Every helper that makes a change counts, also after the first.
        let other = "fn printed() {\n    cms::use_document_profiles(None, Some(name));\n}\n";
        let both = test("one", "    tagged(cms::DISPLAY_P3);\n    printed();\n") + helper + other;
        let hits = lint_file("crates/x/src/tests.rs", &both, &Ctx::default());
        let color: Vec<_> = hits.iter().filter(|h| h.rule.id() == "shared-color").collect();
        assert_eq!(color.len(), 1);
        let reported: Vec<usize> = (1..=20).filter(|&line| touches(color[0], Some(&[line].into()))).collect();
        assert_eq!(reported, (1..=13).collect::<Vec<_>>());

        // A module sees its own functions and those around it, not the ones of the module beside it.
        let module = |name: &str, body: &str| format!("mod {name} {{\nuse super::*;\n{body}}}\n");
        let beside = module("a", helper) + &module("b", &test("one", call));
        assert!(colors(&beside).is_empty(), "the call is of a function that another file declares");
        assert_eq!(colors(&(helper.to_owned() + &module("b", &test("one", call)))), [(10, "one".to_owned())]);
        assert_eq!(colors(&module("a", &(helper.to_owned() + &test("one", call)))), [(10, "one".to_owned())]);
        // `super::` names the function of the module around it, also beside one of the same name.
        let plain = "fn tagged(_: &str) {}\n";
        let parent = |outer: &str, call: &str| outer.to_owned() + &module("b", &(plain.to_owned() + &test("one", call)));
        assert!(colors(&parent(helper, call)).is_empty());
        assert_eq!(colors(&parent(helper, "    super::tagged(cms::DISPLAY_P3);\n")).len(), 1);
        assert!(colors(&parent(helper, "    super::super::tagged(cms::DISPLAY_P3);\n")).is_empty(), "a function of another file");
        // Two tests of one name in two modules are two tests.
        let one = module("a", &test("one", &(guard("a::one") + call)));
        assert!(colors(&(one.clone() + helper)).is_empty());
        assert_eq!(colors(&(one.replace("mod a", "mod b") + helper)), [(8, "one".to_owned())]);

        for (passes, why) in [
            (test("one", "    let tagged = |_: &str| ();\n    tagged(cms::DISPLAY_P3);\n") + helper, "a closure of the test's own"),
            (test("one", &format!("    let tagged: &dyn Fn(&str) = &|_| ();\n{call}")) + helper, "a closure with a written type"),
            (test("one", &format!("    let tagged: fn(&str) = printed;\n{call}")) + helper, "a function under another name"),
            (test("one", "    run(|_| ());\n") + "fn run(tagged: impl Fn(&str)) {\n" + call + "}\n" + helper, "a parameter of a helper"),
            (test("one", "    s.tagged(cms::DISPLAY_P3);\n") + helper, "a method of another type"),
            (test("one", call) + &helper.replace("working}", "cms::SRGB}"), "the profile in use already"),
            (test("one", call) + &helper.replace(".unwrap();\n    assert", ".unwrap_err();\n    assert"), "a refused change"),
            (test("one", "") + helper, "a helper that the test does not call"),
        ] {
            assert!(colors(&passes).is_empty(), "{why}");
        }
        let shown = test("one", "    let tagged = tagged(cms::DISPLAY_P3);\n") + helper;
        assert_eq!(colors(&shown).len(), 1, "a value named after the helper that makes it");
        // Outside test code, the function is the app's own.
        let app = helper.to_owned() + "#[cfg(test)]\nmod tests {\nuse super::*;\n" + &test("one", call) + "}\n";
        assert!(found("crates/x/src/lib.rs", &app, "shared-color").is_empty());
    }

    #[test]
    fn qualified_color_helpers_are_visible_beside_local_bindings() {
        for (prefix, helper) in
            [("self", "fn tagged() { cms::set_active(profile()); }"), ("Type", "impl Type { fn tagged() { cms::set_active(profile()); } }")]
        {
            let src = format!("#[test]\nfn one() {{\n    let tagged = || ();\n    {prefix}::tagged();\n}}\n{helper}");
            assert_eq!(colors(&src), [(4, "one".to_owned())], "{prefix}");
        }
        let src =
            "fn tagged() { cms::set_active(profile()); }\nmod tests {\n#[test]\nfn one() {\n    let tagged = || ();\n    super::tagged();\n}\n}";
        assert_eq!(colors(src), [(6, "one".to_owned())]);
    }

    #[test]
    fn the_path_of_a_color_helper_is_read_whatever_space_is_in_it() {
        for (path, count) in
            [("super:: ", 1), ("super ::", 1), ("super /* outer */ :: ", 1), ("self :: super :: ", 1), ("self:: ", 0), ("super :: super :: ", 0)]
        {
            let src = format!(
                "fn tagged() {{ cms::set_active(profile()); }}\nmod inner {{\n    fn tagged() {{}}\n    #[test]\n    fn one() {{ {path}tagged(); }}\n}}\n"
            );
            assert_eq!(colors(&src).len(), count, "{path}");
        }
    }

    #[test]
    fn self_names_the_type_of_the_block_around_the_call() {
        let tagged = "fn tagged() { cms::set_active(profile()); }";
        for (types, count) in [
            (format!("impl Type {{ fn outer() {{ Self::tagged(); }} {tagged} }}"), 1),
            (format!("impl Type {{ fn outer() {{ if ready() {{ Self :: tagged(); }} }} }}\nimpl Type {{ {tagged} }}"), 1),
            (format!("impl<T: Draw> Type<T> {{ fn outer() {{ Self::tagged(); }} {tagged} }}"), 1),
            (format!("impl Type {{ fn outer() {{ Self::tagged(); }} }}\nimpl Other {{ {tagged} }}"), 0),
            (format!("impl<T> Type<T> {{ fn outer() {{ Self::tagged(); }} }}\nimpl<T> Other<T> {{ {tagged} }}"), 0),
        ] {
            let src = format!("#[test]\nfn one() {{\n    Type::outer();\n}}\n{types}\n");
            assert_eq!(colors(&src).len(), count, "{types}");
        }
    }

    /// The engine's helper lets a started process go on at every guard, and most others only at a guard for the test that
    /// the process was started for.
    #[test]
    fn a_later_guard_for_another_test_counts_by_the_helper_of_the_crate() {
        let guard = |name: &str| format!("    if !in_own_process(\"tests::{name}\") {{ return; }}\n");
        let (one, two) = (guard("one"), guard("two"));
        for (guards, in_engine, in_app) in
            [(one.clone(), 0, 0), (format!("{one}{one}"), 0, 0), (format!("{one}{two}"), 0, 1), (format!("{two}{one}"), 1, 1)]
        {
            let src = format!(
                "#[test]\nfn one() {{\n{guards}    cms::set_active(profile());\n    assert_eq!(value(), expected());\n}}\n#[test]\nfn two() {{}}\n"
            );
            for (path, count) in
                [("crates/engine/src/tests.rs", in_engine), ("crates/ui-egui/src/tests.rs", in_app), ("crates/render/src/tests.rs", in_app)]
            {
                assert_eq!(found(path, &src, "shared-color").len(), count, "{path}: {guards}");
            }
        }
        // A helper in the file itself decides for the file, wherever that is.
        for (read, count) in [
            ("if std::env::var_os(CHILD).is_some() { return true; }", 0),
            ("if std::env::var_os(CHILD).is_some_and(|v| v == name) { return true; }", 1),
            ("let child = std::env::var_os(CHILD);\n    if child.is_some() { return true; }", 0),
            ("let child: Option<OsString> = std::env::var_os(CHILD);\n    if child.is_some_and(|v| v == name) { return true; }", 1),
            ("if let Some(child) = std::env::var_os(CHILD) { return child == name; }", 1),
            ("let wanted = format!(\"{name}=1\");\n    if std::env::var_os(CHILD).is_some_and(|v| v == *wanted) { return true; }", 1),
            (
                "let mut wanted = String::new();\n    wanted.push_str(name);\n    if std::env::var_os(CHILD).is_some_and(|v| v == *wanted) { return true; }",
                1,
            ),
            ("let mut wanted = \"\";\n    wanted = name;\n    if std::env::var_os(CHILD).is_some_and(|v| v == *wanted) { return true; }", 1),
            (
                "let mut wanted = \"\";\n    let own = name.trim();\n    wanted = own;\n    if std::env::var_os(CHILD).is_some_and(|v| v == *wanted) { return true; }",
                1,
            ),
            ("if std::env::var_os(CHILD).is_some_and(|v| v == { name.trim() }) { return true; }", 1),
            // A text that is the same for each test tells none apart.
            ("if std::env::var_os(CHILD).is_some_and(|v| v == { \"1\" }) { return true; }", 0),
            (
                "let mut wanted = String::new();\n    wanted.push_str(\"1\");\n    if std::env::var_os(CHILD).is_some_and(|v| v == *wanted) { return true; }",
                0,
            ),
            ("if std::env::var_os(CHILD).is_some_and(|v| v == \"1\") { return true; }", 0),
            ("if !name.is_empty() && std::env::var(CHILD).as_deref() == Ok(\"1\") { return true; }", 0),
            ("let child = std::env::var_os(CHILD);\n    if child.is_some_and(|v| v == \"1\") { return true; }", 0),
            ("if let Some(child) = std::env::var_os(CHILD) { return child == MARK; }", 0),
        ] {
            let helper =
                format!("fn in_own_process(name: &str) -> bool {{\n    {read}\n    assert!(start(name).code() == Some(0));\n    false\n}}\n");
            let src = format!("{helper}#[test]\nfn one() {{\n{one}{two}    cms::set_active(profile());\n}}\n");
            for path in ["crates/engine/src/tests.rs", "crates/ui-egui/src/tests.rs"] {
                assert_eq!(found(path, &src, "shared-color").len(), count, "{path}: {read}");
            }
        }
    }

    /// A helper of the same name in another module does not decide for a guard.
    #[test]
    fn a_guard_counts_by_the_helper_that_it_calls() {
        let helper = |name: &str, body: &str| format!("fn {name}(name: &str) -> bool {{\n    {body}\n}}\n");
        let any = "std::env::var_os(CHILD).is_some()";
        let same = "std::env::var_os(CHILD).is_some_and(|v| v == name)";
        let guard = |path: &str, name: &str| format!("    if !{path}(\"tests::{name}\") {{ return; }}\n");
        let one = guard("in_own_process", "one");
        for (own, other, second, count) in [
            (any, same, "in_own_process", 0),
            (same, any, "in_own_process", 1),
            (any, same, "other::in_own_process", 1),
            (same, any, "other::in_own_process", 0),
        ] {
            let helpers = format!("{}mod other {{\npub {}}}\n", helper("in_own_process", own), helper("in_own_process", other));
            let src = format!("{helpers}#[test]\nfn one() {{\n{one}{}    cms::set_active(profile());\n}}\n", guard(second, "two"));
            assert_eq!(found("crates/engine/src/tests.rs", &src, "shared-color").len(), count, "{second}: {src}");
        }
        // A helper that calls the other one does what that one does.
        for (read, count) in [(any, 0), (same, 1)] {
            let helpers = helper("in_own_process", "in_own_process_without_env(name)") + &helper("in_own_process_without_env", read);
            let src = format!("{helpers}#[test]\nfn one() {{\n{one}{}    cms::set_active(profile());\n}}\n", guard("in_own_process", "two"));
            for path in ["crates/engine/src/tests.rs", "crates/ui-egui/src/tests.rs"] {
                assert_eq!(found(path, &src, "shared-color").len(), count, "{path}: {read}");
            }
        }
    }

    #[test]
    fn local_color_helper_names_follow_block_scope() {
        for (before, after, expected) in [
            ("", "let tagged = || ();", 1),
            ("{ let tagged: fn() = other; }", "", 1),
            ("{ fn tagged() {} }", "", 1),
            ("", "fn tagged() {}", 0),
            ("let tagged = other;", "", 0),
        ] {
            let src = format!("#[test]\nfn one() {{\n    {before}\n    tagged();\n    {after}\n}}\nfn tagged() {{ cms::set_active(profile()); }}");
            assert_eq!(colors(&src).len(), expected, "{before} / {after}");
        }
        let src = "#[test]\nfn one() {\n    (|tagged: fn()| tagged())(noop);\n    tagged();\n}\nfn tagged() { cms::set_active(profile()); }";
        assert_eq!(colors(src), [(4, "one".to_owned())]);
    }

    #[test]
    fn a_nested_function_changes_the_color_only_when_it_is_called() {
        for (nested, count) in [
            ("fn unused() { tagged(); }\n    assert_eq!(value(), expected());", 0),
            ("fn unused() { cms::set_active(profile()); }\n    assert_eq!(value(), expected());", 0),
            ("fn used() { tagged(); }\n    used();", 1),
            ("fn used() { cms::set_active(profile()); }\n    used();", 1),
        ] {
            let src = format!("#[test]\nfn one() {{\n    {nested}\n}}\nfn tagged() {{ cms::set_active(profile()); }}");
            assert_eq!(colors(&src).len(), count, "{nested}");
        }
    }

    #[test]
    fn an_import_decides_which_color_helper_a_call_names() {
        for (import, count) in [
            ("use self::noop as tagged;", 0),
            ("use self::noop::tagged;", 0),
            ("use super::tagged;", 1),
            ("use super::*;", 1),
            ("use super::tagged as other;", 1),
        ] {
            let src = format!(
                "fn tagged() {{ cms::set_active(profile()); }}\nmod inner {{\n    {import}\n    fn noop() {{}}\n    mod noop {{\n        pub fn tagged() {{}}\n    }}\n    \
                 #[test]\n    fn one() {{ tagged(); }}\n}}\n"
            );
            assert_eq!(colors(&src).len(), count, "{import}");
        }
    }

    #[test]
    fn only_the_callers_parameter_bindings_hide_color_helpers() {
        for params in ["Config { tagged: _ }: Config", "f: fn(tagged: u8)"] {
            let src =
                format!("#[test]\nfn one() {{\n    run(arg);\n}}\nfn run({params}) {{ tagged(); }}\nfn tagged() {{ cms::set_active(profile()); }}");
            assert_eq!(colors(&src), [(3, "one".to_owned())], "{params}");
        }
    }

    #[test]
    fn color_helper_notes_follow_the_reported_call() {
        let change = "cms::set_active(profile());";
        let guard = "if !in_own_process(\"tests::other\") { return; }";
        let src = |earlier, bridge| {
            format!(
                "fn earlier() {{ {earlier} {change} }}\nfn tagged() {{ {change} }}\nfn bridge() {{ {bridge} tagged(); }}\n\
                 #[test]\nfn one() {{\n    bridge();\n    earlier();\n}}"
            )
        };
        for (earlier, bridge, expected) in [
            (guard, "", "`tagged` changes the color settings that the tests beside this one read"),
            (
                "",
                "fn unused() { if !in_own_process(\"tests::other\") { return; } }",
                "`tagged` changes the color settings that the tests beside this one read",
            ),
            ("", guard, "`bridge` starts another test in a process of its own, and nothing after that runs for this one"),
            (
                "",
                "if !in_own_process(\"tests::other\") { return; } if !in_own_process(\"tests::one\") { return; }",
                "`bridge` starts another test in a process of its own, and nothing after that runs for this one",
            ),
            // The guards come after a change that the shared process has made by then.
            (
                "",
                "cms::set_active(profile()); if !in_own_process(\"tests::one\") { return; } if !in_own_process(\"tests::other\") { return; }",
                "`bridge` changes the color settings that the tests beside this one read",
            ),
        ] {
            let hits = lint_file("crates/x/src/tests.rs", &src(earlier, bridge), &Ctx::default());
            let color: Vec<_> = hits.iter().filter(|h| h.rule.id() == "shared-color").collect();
            assert_eq!(color.len(), 1);
            assert_eq!(color[0].note, expected);
            let reported: Vec<_> = (1..=9).filter(|&line| touches(color[0], Some(&[line].into()))).collect();
            assert_eq!(reported, [1, 2, 3, 4, 5, 6, 7, 8]);
        }
    }

    /// The lines of two functions that call each other are both part of the hit, whichever of them
    /// the test calls.
    #[test]
    fn a_profile_assigned_in_helpers_that_call_each_other_is_found() {
        let helpers = "fn both() {\n    tagged();\n}\nfn tagged() {\n    cms::use_document_profiles(None, Some(name));\n    both();\n}\n";
        for called in ["both", "tagged"] {
            let text = format!("#[test]\nfn one() {{\n    {called}();\n}}\n{helpers}");
            let hits = lint_file("crates/x/src/tests.rs", &text, &Ctx::default());
            let color: Vec<_> = hits.iter().filter(|h| h.rule.id() == "shared-color").collect();
            assert_eq!(color.len(), 1, "{called}");
            assert!(color[0].note.contains("`tagged` changes the color settings"), "{}", color[0].note);
            let reported: Vec<usize> = (1..=20).filter(|&line| touches(color[0], Some(&[line].into()))).collect();
            assert_eq!(reported, (1..=11).collect::<Vec<_>>(), "{called}");
        }
    }

    /// The condition reads the variable or argument that the child is given, by the same name.
    #[test]
    fn the_child_is_given_the_marker_that_the_condition_reads() {
        let child = STARTS_CHILD;
        let args = child.replace("std::env::var_os(CHILD).is_none()", "!std::env::args().any(|a| a == NAME)").replace(".env(CHILD, \"1\")", "");
        assert!(colors(&assigning(&args)).is_empty(), "an argument marks the child");
        let braced = args.replace("|a| a == NAME", "|a| { a == NAME }");
        assert!(colors(&assigning(&braced)).is_empty(), "a closure with a block of its own");
        let braced_else = braced.replace("if !std", "if std").replace("NAME }) {\n", "NAME }) {\n        run();\n    } else {\n");
        assert!(braced_else.contains("} else {") && colors(&assigning(&braced_else)).is_empty(), "the `else` after such a closure");
        assert_eq!(colors(&assigning(&braced.replace("NAME })", "NAME || skipped() })"))).len(), 1, "another condition in the closure");
        for body in ["if cfg!(windows) { true } else { a == NAME }", "let _ = a == NAME; true", "match a { _ => a == NAME }"] {
            assert_eq!(colors(&assigning(&braced.replace("a == NAME", body))).len(), 1, "the comparison does not decide alone: {body}");
        }
        assert!(colors(&assigning(&args.replace("NAME", "marker"))).is_empty(), "an argument bound by `let`");
        assert_eq!(colors(&assigning(&args.replace("== NAME", "== marker"))).len(), 1, "another argument");
        for (from, to) in [("a == NAME", "a == \"--child\""), ("a == NAME", "a == OTHER"), (".arg(NAME)", ".arg(\"tests::t\")")] {
            assert_eq!(colors(&assigning(&args.replace(from, to))).len(), 1, "the child is not given the argument: {to}");
        }
        let literal = args.replace("a == NAME", "a == \"--child\"").replace(".arg(NAME)", ".args([\"--exact\", \"--child\"])");
        assert!(colors(&assigning(&literal)).is_empty(), "one of a list of arguments");
        assert_eq!(colors(&assigning(&child.replace(".env(CHILD,", ".env(OTHER,"))).len(), 1, "the child is given another variable");
        let value = child.replace("var_os(CHILD).is_none()", "var(CHILD).as_deref() != Ok(\"1\")");
        assert!(colors(&assigning(&value)).is_empty(), "the value of the variable");
        assert_eq!(colors(&assigning(&value.replace(".env(CHILD,", ".env(OTHER,"))).len(), 1, "the same value of another variable");
        assert!(colors(&assigning(&child.replace("CHILD", "marker"))).is_empty(), "a name bound by `let`");
    }

    /// The process the tests share is the one that starts the child and returns. When only the
    /// child does, the shared process goes on to change the settings.
    #[test]
    fn the_shared_process_is_the_one_that_starts_the_child() {
        // The findings when the branch starts the child, and when its `else` does.
        let when = |condition: &str| {
            let then = STARTS_CHILD.replace("std::env::var_os(CHILD).is_none()", condition);
            let otherwise = then.replacen(" {\n", " {\n        run();\n    } else {\n", 1);
            (colors(&assigning(&then)).len(), colors(&assigning(&otherwise)).len())
        };
        for unmarked in [
            "std::env::var_os(CHILD).is_none()",
            "!std::env::var_os(CHILD).is_some()",
            "!(env::var_os(CHILD).is_some())",
            "std::env::var(CHILD).is_err()",
            "std::env::var(CHILD).as_deref() != Ok(\"1\")",
            "Some(\"1\") != std::env::var(CHILD).ok().as_deref()",
            "std::env::var_os(CHILD) == None",
            "std::env::var(CHILD) == Err(VarError::NotPresent)",
            "let None = std::env::var_os(CHILD)",
            "let Err(_) = std::env::var(CHILD)",
            "matches!(std::env::var_os(CHILD), None)",
            "!std::env::args().any(|a| a == NAME)",
            "std::env::args().all(|a| a != NAME)",
            "!std::env::args().skip(1).any(|a| a == NAME)",
            "!std::env::args_os().any(|a| a == NAME)",
        ] {
            assert_eq!(when(unmarked), (0, 1), "the shared process takes the branch: {unmarked}");
        }
        for marked in [
            "std::env::var_os(CHILD).is_some()",
            "!std::env::var_os(CHILD).is_none()",
            "std::env::var(CHILD).is_ok()",
            "std::env::var(CHILD).is_ok_and(|v| v != \"0\")",
            "std::env::var(CHILD).as_deref() == Ok(\"1\")",
            "std::env::var_os(CHILD) != None",
            "let Some(_) = std::env::var_os(CHILD)",
            "let Ok(\"1\") = std::env::var(CHILD).as_deref()",
            "matches!(std::env::var(CHILD).as_deref(), Ok(\"1\"))",
            "std::env::args().any(|a| a == NAME)",
            "std::env::args().any(|a| &a == NAME)",
            "std::env::args().skip(1).any(|a| a == NAME)",
            "std::env::args_os().any(|a| a == NAME)",
        ] {
            assert_eq!(when(marked), (1, 0), "the shared process passes the branch over: {marked}");
        }
        for unknown in [
            "std::env::args().any(|a| a != NAME)",
            "std::env::args().any(|a| !(a == NAME))",
            "std::env::args().any(|a| a.len() == NAME.len())",
            "std::env::args().any(|a| NAME == NAME)",
            "std::env::args().any(|NAME| NAME == NAME)",
            "std::env::var(CHILD) == Err(expected)",
            "std::env::var(CHILD) == Err(VarError::NotUnicode(value))",
            "matches!(std::env::var_os(CHILD), None | Some(_))",
            "matches!(std::env::var_os(CHILD), None if skipped())",
            "std::env::var(CHILD).err().is_none()",
            "started(std::env::var_os(CHILD))",
        ] {
            assert_eq!(when(unknown), (1, 1), "either process can take the branch: {unknown}");
        }
        let after = |guard: &str| colors(&assigning(&format!("    if skipped() {{\n        run();\n    }} else {}", guard.trim_start()))).len();
        assert_eq!(after(STARTS_CHILD), 1, "an `else if` that the shared process can pass over");
        assert_eq!(after("if !in_own_process(\"tests::t\") {\n        return;\n    }\n"), 1, "the helper in such an `else if`");
    }

    #[test]
    fn every_way_to_change_the_color_settings_is_read() {
        for change in [
            "cms::set_active(&settings).unwrap();",
            "cms::use_document_profiles(Some(name), None);",
            "app.run(\"edit.colorSettings\", json!({\"intent\": \"saturation\"})).unwrap();",
            "app.run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"off\"})).unwrap();",
            "assert!(!app.run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"off\"})).is_err());",
            "assert!(app.run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"off\"})).is_err_and(|e| e.contains(\"a\")) || fallback);",
            // The assertion can hold after the command changed the setting.
            "assert!(app.run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"off\"})).is_err_and(|_| true) && extra || fallback);",
            "assert!(fallback || app.run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"off\"})).is_err());",
            "assert!(fallback | app.run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"off\"})).is_err());",
            "assert!(extra && !app.run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"off\"})).is_err());",
            "assert!(refused == app.run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"off\"})).is_err());",
            "assert!(true > app.run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"off\"})).is_err());",
            "assert!(false <= app.run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"off\"})).is_err());",
            "assert!(false==app.run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"off\"})).is_err());",
            "assert!(true>app::<Fake>().run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"off\"})).is_err());",
            "app.run(\"edit.colorSettings\", json!({\"askMissingOpen\": true})).unwrap();",
            "app.run(\"command.batch\", json!([{\"command\": \"edit.assignProfile\", \"params\": {\"cmyk\": name}}])).unwrap();",
            "assert_eq!(s.execute(\"command.batch\", &json!([{\"command\": \"edit.assignProfile\", \"params\": {\"rgb\": name}}])).unwrap(), 1);",
        ] {
            assert_eq!(colors(&format!("#[test]\nfn t() {{\n    {change}\n    assert_eq!(f(), 1);\n}}\n")).len(), 1, "{change}");
        }
        for other in [
            "app.session.set_active(0);",
            "cms::set_active(&unknown).unwrap_err();",
            "app.run(\"edit.colorSettings\", json!({})).unwrap();",
            "assert!(app.run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"of\"})).is_err());",
            "assert!(app.run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"of\"})).is_err(), \"no such policy\");",
            "assert!(app.run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"of\"})).is_err_and(|e| e.contains(\"a\") || e.contains(\"b\")));",
            "assert!(extra && app.run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"of\"})).is_err() && (one || two), \"no such policy\");",
            "assert!(app::<Fake>().run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"of\"})).is_err());",
            "assert!(<App as Make>::new().run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"of\"})).is_err());",
            "assert!((if one > two { &mut app } else { &mut other }).run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"of\"})).is_err());",
            "assert!(one > two && app.run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"of\"})).is_err());",
            "assert!(one | two && app.run(\"edit.colorSettings\", json!({\"rgbPolicy\": \"of\"})).is_err() && one | two);",
            "let c = \"edit.colorSettings\";\n    refused(c, json!({\"rgb\": \"none\"}));",
            "assert_eq!(steps(), vec![json!({\"command\": \"edit.assignProfile\", \"params\": {\"cmyk\": name}})]);",
        ] {
            assert!(colors(&format!("#[test]\nfn t() {{\n    {other}\n    assert_eq!(f(), 1);\n}}\n")).is_empty(), "{other}");
        }
    }

    #[test]
    fn the_advice_names_the_fix_and_a_reason_allows_a_line() {
        let src = pair(HARD, HARD) + &assigning("");
        let hits = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("vectorcraft_testkit::TempDir") && failed.contains("in_own_process"), "{failed}");
        let allowed = src
            .replace("    let dir", "    // test-lint: allow shared-folder the binary runs its tests one at a time\n    let dir")
            .replace("        s.execute", "        // test-lint: allow shared-color the binary runs its tests one at a time\n        s.execute");
        assert_eq!(hits.len(), 3);
        assert!(lint_file("crates/x/src/tests.rs", &allowed, &Ctx::default()).is_empty());
    }
}
