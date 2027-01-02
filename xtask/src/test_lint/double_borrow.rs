//! The `double-borrow` rule: a test that takes a guard of a cell while it still holds another one.
//!
//! ```text
//! assert_eq!((text_at(&panel.app(), into), undo_steps(&panel.app())), ("abcd".into(), steps));
//! ```
//!
//! `Panel::app()` gives a `RefMut`. A guard that no local holds lives to the end of its statement, so
//! the second `app()` panics with `RefCell already mutably borrowed` each time the test runs. With a
//! `Mutex` the test hangs. A clean build does not show it: only a run of the test does.
//!
//! In test code, the rule reports the second of two of the guards that `message-borrow` knows
//! (`app()`, `borrow_mut()`, `borrow()`, `lock()`, `write()`, `read()` …) on the same value, when at
//! least one of the two is exclusive and the first is still held:
//!
//! - in the same statement, also in a `format!`, a `vec!` or the compared operands of an assertion;
//! - in the arms or the block of a `match`, an `if let`, a `while let` or a `for` that reads a guard in
//!   its head;
//! - in the block of a `let` that keeps the guard (`let app = panel.app();`) or a borrow of a field of it
//!   (`let ui = &mut panel.app().ui;`), up to the first use that can give the guard away (`drop(app)`).
//!
//! The condition of an `if`, a `while` or an `assert!`, each side of `&&` and `||`, a block, a closure and
//! a function that gets the guard itself drop it earlier, and the rule follows that. It does not report:
//!
//! - a second guard in a closure, an `async` block or a function, which can run later;
//! - a value that a call gives (`panel.app().store.borrow_mut()`), which can be another one each time;
//! - two fields of a struct literal, or the arguments of a macro that it does not know;
//! - a guard that the test moves to another local (`let kept = app;`, `let (app, n) = …`), into a `vec!`
//!   that a local keeps, to a name in the pattern of a `matches!`, out of a block or through a call that
//!   gives it back (`RefMut::map(app, …)`), or that it drops on one of two paths only;
//! - a guard that the pattern of a `match`, an `if let`, a `while let` or a `for` gives a name, after the
//!   first use in any arm that can give away what the pattern names, or one item of a list;
//! - a `write()` or a `read()` without an `unwrap()`, which can be the one of a file, and the lock that an
//!   `if let Ok(state) = state.lock()` takes;
//! - a guard after which an inner block drops another local of the same name, or a condition holds a
//!   block of its own;
//! - a guard that a helper takes for itself, except for the lock of the image store, which a function gives.
//!   `images::store().remove(&blobs::blob_key(&blob).0)` waits for itself: `blob_key` locks the store too
//!   ([`RELOCKS`]).
//!
//! `message-borrow` reports the message of an `assert_eq!` that takes a guard which its operands hold.

use std::cell::OnceCell;
use std::collections::BTreeMap;

use super::fill_presence::repeats;
use super::flow::{Callable, Span, binding, callables, destructured, locals, path_start, place_end, plain_let, unborrowed};
use super::message_borrow::{COMPARING, GUARDS, Guard, guard_end, guards, shared_app};
use super::name_scopes::binders;
use super::{
    File, Hit, Rule, calls_at, closure_body_end, closure_params_end, contains, enclosing_open, find, in_regions, is_assignment, is_ident, item_at,
    let_pattern_end, matching, name_at, norm, skip_turbofish, skip_ws, split_args, statement_end, words,
};

/// The macros that drop the temporary values of their condition before they write the message.
const CHECKING: &[&str] = &["assert", "debug_assert", "prop_assert"];

/// The macros that hold the temporary values of all of their arguments, and drop them at their end.
const FORMATTING: &[&str] = &["eprint", "eprintln", "format", "panic", "print", "println"];

/// The macros whose arguments live as long as those of a call.
const PLAIN: &[&str] = &["format_args", "matches", "vec", "write", "writeln"];

/// The functions of `crates/render` that lock the image store, which `images::store()` gives locked.
const RELOCKS: &[&str] = &[
    "blob_id",
    "blob_key",
    "blob_key_with",
    "blob_pixmap",
    "blob_pixmap_with",
    "forget_closed_images",
    "image_cache_bytes",
    "image_cached",
    "image_decodable",
    "image_known_decodable",
    "image_mip",
    "keep_decoded_image",
    "lookup",
    "newly_undecodable",
    "remember_size",
    "set_image_cache_budget",
    "store",
    "undecodable_images_noted",
];

/// The words that start a statement which ends with its block.
const BLOCKS: &[&str] = &["async", "enum", "extern", "fn", "for", "if", "impl", "loop", "match", "mod", "pub", "struct", "trait", "unsafe", "while"];

/// Those of them with a value or a pattern in front of the block.
const HEADS: &[&str] = &["for", "if", "match", "while"];

/// The words after which an expression starts.
const BEFORE_VALUE: &[&str] = &["async", "break", "else", "if", "in", "match", "move", "return", "while"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !GUARDS.iter().any(|&(name, exclusive)| exclusive && contains(m, format!(".{name}").as_bytes())) {
        return relocked(file);
    }
    let mut taken = guards(m, (0, m.len()), shared_app(file));
    taken.retain(|g| !g.of.contains('(') && in_regions(&file.regions, g.at) && is_guard(m, g));
    let all = OnceCell::new();
    // Each guard that is taken too early once, by its place.
    let mut hits: BTreeMap<usize, Hit> = BTreeMap::new();
    for (i, held) in taken.iter().enumerate() {
        let until = held_until(m, held);
        let clash = |again: &&Guard| {
            again.of == held.of
                && (again.exclusive || held.exclusive)
                && !runs_later(m, held.span.1, again.at)
                && !gone_before_assigning(m, held, again, until)
                && same_value(file, all.get_or_init(|| callables(m)), held, again)
        };
        for again in taken[i + 1..].iter().take_while(|again| again.at < until).filter(clash) {
            let first = file.lines.of(held.at);
            let hit = hits.entry(again.at).or_insert_with(|| {
                let note = format!("`{}.{}()` is taken while the `{}()` of line {first} is held", again.of, again.name, held.name);
                file.hit(again.at, Rule::DoubleBorrow, file.test_at(again.at), note)
            });
            // A change between the two, such as a removed `drop`, can make the first one last this long.
            hit.gates.extend(first..hit.line);
        }
    }
    hits.into_values().chain(relocked(file)).collect()
}

/// The arguments of a method of `images::store()` that call one of [`RELOCKS`].
fn relocked(file: &File) -> Vec<Hit> {
    let m = &file.m;
    let mut hits = vec![];
    for at in words(m, b"images", 0, m.len()).into_iter().filter(|&at| in_regions(&file.regions, at)) {
        let Some(dot) = repeats(m, at, "images::store().") else { continue };
        let name = skip_ws(m, dot);
        let open = skip_ws(m, name + m[name..].iter().take_while(|&&c| is_ident(c)).count());
        let Some(close) = matching(m, open).filter(|_| m[open] == b'(') else { continue };
        // A name alone can be a function of the file, and a path can lead to another module.
        let is_render = |call: usize, name: &str| {
            let path = norm(&m[path_start(m, call)..call]);
            if path.is_empty() { !contains(m, format!("fn {name}(").as_bytes()) } else { path.ends_with("images::") || path.ends_with("blobs::") }
        };
        let again = |(call, name, method): &(usize, String, bool)| {
            !method && RELOCKS.contains(&name.as_str()) && is_render(*call, name) && !runs_later(m, open, *call)
        };
        if let Some((call, name, _)) = calls_at(m, open, close).into_iter().find(again) {
            let first = file.lines.of(at);
            let note = format!("`{name}` locks the image store while the `images::store()` of line {first} is held");
            let mut hit = file.hit(call, Rule::DoubleBorrow, file.test_at(call), note);
            hit.gates.extend(first..hit.line);
            hits.push(hit);
        }
    }
    hits
}

/// Whether the call surely gives a guard. A `write()` or a `read()` whose result nobody unwraps can be
/// the one of a file, and `if let Ok(state) = state.lock() { … }` moves the guard to a local.
fn is_guard(m: &[u8], guard: &Guard) -> bool {
    let end = guard_end(m, guard);
    match guard.name.as_str() {
        "write" | "read" => end > guard.span.1,
        "lock" => end > guard.span.1 || m.get(skip_ws(m, end)) != Some(&b'{'),
        _ => true,
    }
}

/// Where the guard is dropped.
fn held_until(m: &[u8], held: &Guard) -> usize {
    // The guard, then the tuple or the `Some(…)` that holds it.
    let mut value = (held.span.0, guard_end(m, held));
    let mut at = value.0;
    while let Some(open) = enclosing_open(m, at) {
        if let Some(until) = released_by_pattern(m, value) {
            return until;
        }
        let Some(close) = matching(m, open) else { break };
        let name = macro_name(&m[..open]);
        if m[open] == b'{' && name.is_empty() {
            let part = statement(m, open + 1, at);
            return dropped_early(m, part, at).unwrap_or_else(|| kept_by_let(m, part, value, close));
        }
        let args = split_args(m, open + 1, close);
        let Some(index) = args.iter().position(|&(from, to)| from <= at && at < to) else { break };
        if let Some(until) = dropped_early(m, args[index], at) {
            return until;
        }
        if COMPARING.contains(&name) {
            return if index < 2 { args[(args.len() - 1).min(1)].1 } else { close };
        }
        if CHECKING.contains(&name) {
            return if index == 0 { args[0].1 } else { close };
        }
        if FORMATTING.contains(&name) || moved_by_matches(m, open, value).is_some() {
            return close;
        }
        if !name.is_empty() && !PLAIN.contains(&name) {
            break;
        }
        if name.is_empty() && skip_ws(m, args[index].0) == value.0 && skip_ws(m, value.1) >= args[index].1 {
            // A function that gets the guard itself drops it, but `Some(…)` and a tuple keep it.
            let head = m[..open].trim_ascii_end();
            let callee = Some(last_word(head)).filter(|word| !BEFORE_VALUE.iter().any(|before| before.as_bytes() == *word)).unwrap_or_default();
            if callee.first().is_some_and(|c| !c.is_ascii_uppercase()) || m[..open].ends_with(b">") {
                return close;
            }
            value = (if callee.is_empty() { open } else { path_start(m, head.len() - callee.len()) }, close + 1);
        }
        at = open;
    }
    value.1
}

/// The `vec` of a `head` that ends with `vec!`, or nothing, as for the `!` of `if !(a == b)`.
fn macro_name(head: &[u8]) -> &str {
    let head = head.trim_ascii_end().strip_suffix(b"!").unwrap_or_default();
    let name = std::str::from_utf8(last_word(head.trim_ascii_end())).unwrap_or_default();
    if BEFORE_VALUE.contains(&name) { "" } else { name }
}

/// The name that `head` ends with, or nothing.
pub(super) fn last_word(head: &[u8]) -> &[u8] {
    &head[head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count()..]
}

/// The statement, or the arm of a `match`, that holds `at` in the block whose code starts at `from`.
pub(super) fn statement(m: &[u8], from: usize, at: usize) -> Span {
    let is_let = |start: usize| is_word(m, first_word(m, start), "let");
    let (mut start, mut next) = (from, from);
    while next < at {
        match m[next] {
            // The `,` in the type of a `let` ends nothing.
            b',' if is_let(start) => next += 1,
            b';' | b',' => {
                next += 1;
                start = next;
            }
            b'=' if m.get(next + 1) == Some(&b'>') => {
                next += 2;
                start = next;
            }
            b'(' | b'[' | b'{' => {
                let Some(close) = matching(m, next) else { return (start, at) };
                // Braces around `at` are in the statement.
                if close < at && ends_with_block(m, start, next, close) {
                    start = close + 1;
                }
                next = close + 1;
            }
            // The `,` in `collect::<HashMap<_, _>>()` ends nothing either.
            _ => next = skip_turbofish(m, next).max(next + 1),
        }
    }
    while next < m.len() {
        match m[next] {
            b',' if is_let(start) => next += 1,
            b';' | b',' | b')' | b']' | b'}' => break,
            b'=' if m.get(next + 1) == Some(&b'>') => break,
            b'(' | b'[' | b'{' => {
                let Some(close) = matching(m, next) else { break };
                let last = ends_with_block(m, start, next, close);
                next = close + 1;
                if last {
                    break;
                }
            }
            _ => next = skip_turbofish(m, next).max(next + 1),
        }
    }
    (start, next.min(m.len()))
}

/// Whether the statement at `start` ends with the block from `open` to `close`.
fn ends_with_block(m: &[u8], start: usize, open: usize, close: usize) -> bool {
    let first = first_word(m, start);
    let after = skip_ws(m, close + 1);
    // `for Row { id, .. } in rows {`
    let in_head = || HEADS.iter().any(|word| is_word(m, first, word)) && holds_fields(m, open);
    m[open] == b'{'
        && (first == open || BLOCKS.iter().any(|word| is_word(m, first, word)) || m[first..open].trim_ascii_end().ends_with(b"!"))
        && !is_word(m, after, "else")
        && !matches!(m.get(after), Some(b'.' | b'?'))
        && !in_head()
}

/// Whether the braces at `open` hold fields, as in `json!({"id": 1})` and `Row { id, .. }`, and no code.
pub(super) fn holds_fields(m: &[u8], open: usize) -> bool {
    let first = skip_ws(m, open + 1);
    let end = match m.get(first) {
        Some(b'"') => find(m, b"\"", first + 1).map_or(first, |quote| quote + 1),
        _ => name_at(m, first).1,
    };
    // `Row { id }` has a type in front of it. In `if READY { id }` that is a constant, and `-> Value { id }` is the body
    // of a function.
    let head = m[..open].trim_ascii_end();
    let name = last_word(head);
    let is_type = name.first().is_some_and(u8::is_ascii_uppercase) && name.iter().any(u8::is_ascii_lowercase);
    let is_body = m[..path_start(m, head.len() - name.len())].trim_ascii_end().ends_with(b"->");
    let is_field = first < end && matches!(m.get(skip_ws(m, end)), Some(b',' | b'}'));
    first < end && is_labeled(m, end) || is_type && !is_body && (is_field || m[first..].starts_with(b".."))
}

/// Whether one `:` follows the name that ends at `end`, as it does after the name of a field, a parameter or a constant.
pub(super) fn is_labeled(m: &[u8], end: usize) -> bool {
    let next = skip_ws(m, end);
    m.get(next) == Some(&b':') && m.get(next + 1) != Some(&b':')
}

/// Where the statement at `start` begins, after its attributes and its label.
fn first_word(m: &[u8], start: usize) -> usize {
    let mut at = skip_ws(m, start);
    while m.get(at) == Some(&b'#') {
        let Some(close) = matching(m, skip_ws(m, at + 1)) else { return at };
        at = skip_ws(m, close + 1);
    }
    if m.get(at) != Some(&b'\'') {
        return at;
    }
    let colon = at + 1 + m[at + 1..].iter().take_while(|&&c| is_ident(c)).count();
    if m.get(colon) == Some(&b':') { skip_ws(m, colon + 1) } else { at }
}

/// What the code in front of a guard says about its life.
#[derive(Default)]
struct Head {
    /// The guard is in the condition of an `if` or a `while`.
    condition: bool,
    /// The guard is in the value of a `let` of that condition.
    pattern: bool,
    /// A `&&` or `||` comes before the guard.
    operand: bool,
    /// The guard is in the body of a closure.
    closure: bool,
}

/// Where the statement or the argument `part` drops the temporary value at `at` before its own end or
/// at it. `None` when the value lives on in the code around an argument, or to the end of a statement.
/// The brackets of `part` that do not hold `at` are skipped.
fn dropped_early(m: &[u8], part: Span, at: usize) -> Option<usize> {
    let (head, to) = head_of(m, part, at)?;
    let mut next = at;
    // `… + if a && b { … } else { … }` has an `else` and a `&&` of its own.
    let mut branch = false;
    while next < to {
        match m[next] {
            b'{' if head.condition => return if head.pattern { matching(m, next) } else { Some(next) },
            b'{' if head.operand => return Some(next),
            b'(' | b'[' | b'{' => next = matching(m, next)?,
            _ if branch => {}
            _ if is_word(m, next, "if") => branch = true,
            // `let Some(id) = … else { … };`
            _ if is_word(m, next, "else") || !head.pattern && is_lazy(m, next) => return Some(next),
            _ => {}
        }
        next += 1;
    }
    (head.condition || head.operand || head.closure).then_some(to)
}

/// The [`Head`] of the value at `at` in `part`, with the end of the closure around it or of `part`.
fn head_of(m: &[u8], (from, mut to): Span, at: usize) -> Option<(Head, usize)> {
    let mut head = Head::default();
    let mut next = from;
    while next < at {
        if m[next] == b'|' && !has_left(m, next) {
            if let Some(last) = closure_body_end(m, next, to) {
                if last < at {
                    next = last + 1;
                    continue;
                }
                next = closure_params_end(m, next, to)?;
                to = last + 1;
                head = Head { closure: true, ..Head::default() };
            }
        } else if matches!(m[next], b'(' | b'[' | b'{') {
            if m[next] == b'{' {
                head = Head { closure: head.closure, ..Head::default() };
            }
            next = matching(m, next)?;
        } else if is_lazy(m, next) {
            (head.operand, head.pattern) = (true, false);
            next += 1;
        } else if is_word(m, next, "if") || is_word(m, next, "while") {
            head = Head { condition: true, closure: head.closure, ..Head::default() };
        } else if is_word(m, next, "let") {
            head.pattern = head.condition;
        }
        next += 1;
    }
    Some((head, to))
}

/// Whether a `&&` or a `||` between two values is at `at`, not a borrow of a borrow or a closure.
fn is_lazy(m: &[u8], at: usize) -> bool {
    (m[at..].starts_with(b"&&") || m[at..].starts_with(b"||")) && has_left(m, at)
}

/// Whether a value ends before `at`.
pub(super) fn has_left(m: &[u8], at: usize) -> bool {
    let head = m[..at].trim_ascii_end();
    let word = last_word(head);
    head.last().is_some_and(|&c| is_ident(c) || matches!(c, b')' | b']' | b'}' | b'"' | b'\'' | b'?'))
        && !BEFORE_VALUE.iter().any(|before| before.as_bytes() == word)
}

fn is_word(m: &[u8], at: usize, word: &str) -> bool {
    m.get(at..).is_some_and(|code| code.starts_with(word.as_bytes()))
        && !m[..at].last().copied().is_some_and(is_ident)
        && !m.get(at + word.len()).copied().is_some_and(is_ident)
}

/// Where the guard of the statement from `start` to `to` is dropped, in the block that ends at `close`:
/// at the end of the block when a `let` keeps it.
fn kept_by_let(m: &[u8], (start, to): Span, guard: Span, close: usize) -> usize {
    let at = first_word(m, start);
    let Some((name, value)) = is_word(m, at, "let").then(|| plain_let(m, at)).flatten() else { return to };
    let Some(rest) = m.get(guard.1..value.1).map(<[u8]>::trim_ascii) else { return to };
    if value.0 == guard.0 && rest.is_empty() {
        // `let _ = panel.app();` keeps nothing, but `let _ = &*panel.app();` keeps the guard behind its borrow.
        return if name == "_" { to } else { given_away(m, &name, value.1, close).unwrap_or(close) };
    }
    // `let ui = &mut panel.app().ui;`, `let app = &mut *panel.app();`
    let mut place = unborrowed(m, value).0;
    while m.get(place) == Some(&b'*') {
        place = skip_ws(m, place + 1);
    }
    let fields = rest.iter().all(|&c| is_ident(c) || c.is_ascii_whitespace() || matches!(c, b'.' | b'[' | b']'));
    if m[value.0] == b'&' && place == guard.0 && fields { close } else { to }
}

/// The first place from `from` to `to` where the code can move the guard `name`: `drop(app)`. An
/// assignment to it drops the old guard after its new value has run.
fn given_away(m: &[u8], name: &str, from: usize, to: usize) -> Option<usize> {
    words(m, name.as_bytes(), from, to).into_iter().find_map(|at| {
        // `drop(pair.0)` moves the guard out of a tuple.
        let end = at + name.len();
        let entry = m.get(end + 1..).filter(|_| m[end] == b'.').map_or(0, |rest| rest.iter().take_while(|c| c.is_ascii_digit()).count());
        let (start, end) = grouped(m, (at, if entry > 0 { end + 1 + entry } else { end }));
        let after = skip_ws(m, end);
        let head = m[from.min(start)..start].trim_ascii_end();
        // A borrow, a member of another value, or a new local of the name, which does not drop this one.
        // `let _ = held;` does not move it.
        let stays = [&b"&"[..], b"*", b".", b"let", b"mut"].iter().any(|end| head.ends_with(end))
            || head.strip_suffix(b"=").is_some_and(|head| last_word(head.trim_ascii_end()) == b"_");
        if stays {
            return None;
        }
        let open = enclosing_open(m, start);
        if let Some(close) = open.and_then(|open| moved_by_matches(m, open, (start, end))) {
            return Some(close);
        }
        // `println!("{:?}", held)` borrows what it writes.
        let written = || {
            let name = open.map_or("", |open| macro_name(&m[..open]));
            [CHECKING, COMPARING, FORMATTING, PLAIN].iter().any(|names| names.contains(&name)) && name != "vec"
        };
        let moved = !matches!(m.get(after), Some(b'.' | b'[')) && !written();
        moved.then(|| if is_assignment(m, after) { statement_end(m, after) } else { at })
    })
}

/// The value with the parentheses that hold nothing else: `((held))`, but not those of `drop(held)`.
fn grouped(m: &[u8], mut value: Span) -> Span {
    while let Some(open) = enclosing_open(m, value.0).filter(|&open| m[open] == b'(' && skip_ws(m, open + 1) == value.0) {
        let head = m[..open].trim_ascii_end();
        let call = has_left(m, open) || head.ends_with(b"!") || head.ends_with(b">") && !head.ends_with(b"=>");
        let Some(close) = matching(m, open).filter(|&close| !call && skip_ws(m, value.1) == close) else { break };
        value = (open, close + 1);
    }
    value
}

/// The names to which a pattern can move what it matches: not `_`, and not the `r` of `ref r` and `ref mut r`,
/// which borrows it.
fn moving_names(m: &[u8], pattern: Span) -> Vec<String> {
    let moves = |&(at, ref name): &(usize, String)| {
        let head = m[..at].trim_ascii_end();
        name != "_" && last_word(head.strip_suffix(b"mut").unwrap_or(head).trim_ascii_end()) != b"ref"
    };
    locals(m, pattern).into_iter().filter(moves).map(|(_, name)| name).collect()
}

/// The end of the `matches!` that opens at `open`, when it reads `value` and its pattern can move that:
/// `matches!(held, guard if guard.len() == 1)`.
fn moved_by_matches(m: &[u8], open: usize, value: Span) -> Option<usize> {
    let close = matching(m, open).filter(|_| macro_name(&m[..open]) == "matches")?;
    let args = split_args(m, open + 1, close);
    let &[first, pattern, ..] = args.as_slice() else { return None };
    let whole = skip_ws(m, first.0) == value.0 && skip_ws(m, value.1) >= first.1;
    // The names after the `if` are not the pattern's own.
    let end = words(m, b"if", pattern.0, pattern.1).first().copied().unwrap_or(pattern.1);
    (whole && !moving_names(m, (pattern.0, end)).is_empty()).then_some(close)
}

/// The first place where the names that a pattern gives the guard in `value` can move it:
/// `if let Some(held) = Some(cell.borrow_mut()) { drop(held); … }`. `None` when `value` is not all that a
/// `match`, an `if let`, a `while let` or a `for` reads, so that the names hold a part or a copy of it.
fn released_by_pattern(m: &[u8], value: Span) -> Option<usize> {
    let head = m[..value.0].trim_ascii_end();
    let next = skip_ws(m, value.1);
    let block = m.get(next) == Some(&b'{');
    let release = |pattern: Span, body: Span| moving_names(m, pattern).iter().filter_map(|name| given_away(m, name, body.0, body.1)).min();
    let word = last_word(head);
    if block && word == b"match" {
        let close = matching(m, next)?;
        let binders = binders(&m[next..=close]);
        let arms = binders.arms().iter().filter(|arm| arm.owner.is_some_and(|(open, _)| open == 0));
        let released = arms.filter_map(|arm| {
            let (from, arrow) = (next + arm.start, next + arm.arrow);
            // The names after the `if` of an arm are not its own.
            let pattern = (from, words(m, b"if", from, arrow).first().copied().unwrap_or(arrow));
            release(pattern, (pattern.1, next + arm.end))
        });
        return released.min();
    }
    let floor = enclosing_open(m, value.0)?;
    if block && word == b"in" {
        let from = words(m, b"for", floor, value.0).pop()?;
        return release((from + "for".len(), head.len() - "in".len()), (next, matching(m, next)?));
    }
    if !head.ends_with(b"=") || !block && !m[next..].starts_with(b"&&") {
        return None;
    }
    let from = words(m, b"let", floor, value.0).pop()?;
    let lead = m[..from].trim_ascii_end();
    let condition = lead.ends_with(b"&&") || matches!(last_word(lead), b"if" | b"while");
    if !condition || let_pattern_end(m, from + "let".len()) + 1 != head.len() {
        return None;
    }
    let mut open = next;
    while *m.get(open)? != b'{' {
        open = if matches!(m[open], b'(' | b'[') { matching(m, open)? } else { open } + 1;
    }
    release((from + "let".len(), head.len() - 1), (value.1, matching(m, open)?))
}

/// Whether `again` is in the new value of an assignment to the place of `held`, which runs first, and is
/// dropped there: `*cell.borrow_mut() = { cell.borrow().len() };`. `+=` runs it first for numbers only,
/// which the source does not tell, so it is left out as well.
fn gone_before_assigning(m: &[u8], held: &Guard, again: &Guard, until: usize) -> bool {
    let mut next = held.span.1;
    while next < again.at && !matches!(m[next], b';' | b',' | b'{' | b'}') {
        if is_assignment(m, next) {
            return held_until(m, again) < until;
        }
        next = matching(m, next).unwrap_or(next) + 1;
    }
    false
}

/// Whether the code at `at` is in a closure, an `async` block or a function that starts after `from`, or
/// in the arguments of a macro that the rule does not know, which can leave them out (`stringify!`).
fn runs_later(m: &[u8], from: usize, at: usize) -> bool {
    let mut around = std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open)).take_while(|&open| open > from);
    let unknown = |name: &str| !name.is_empty() && ![CHECKING, COMPARING, FORMATTING, PLAIN].iter().any(|names| names.contains(&name));
    if around.any(|open| unknown(macro_name(&m[..open]))) {
        return true;
    }
    let closure = |next: usize| m[next] == b'|' && !has_left(m, next) && closure_body_end(m, next, m.len()).is_some_and(|last| at <= last);
    let function = |next: usize| item_at(m, next).is_some_and(|(_, _, open, close)| open < at && at < close);
    let block = |next: usize| {
        let after = skip_ws(m, next + "async".len());
        let open = if is_word(m, after, "move") { skip_ws(m, after + "move".len()) } else { after };
        m.get(open) == Some(&b'{') && matching(m, open).is_some_and(|close| open < at && at < close)
    };
    (from..at).any(closure) || words(m, b"fn", from, at).into_iter().any(function) || words(m, b"async", from, at).into_iter().any(block)
}

/// Whether the two guards are taken from the same value: the keys in it (`cells["left"]`) are equal, and
/// its locals are the same ones and do not get another value in between.
fn same_value(file: &File, all: &[Callable], held: &Guard, again: &Guard) -> bool {
    let m = &file.m;
    let bound = |name: &str, at: usize| binding(m, all, name, at).map(|(from, _)| from);
    let receiver = file.src_norm((held.span.0, held.at));
    let assigned = |name: &str| {
        words(m, name.as_bytes(), held.span.1, again.at).into_iter().any(|at| {
            // The fields and the entries after it: `pair.0 = &other`
            let end = place_end(m, at + name.len());
            let after = skip_ws(m, end);
            // `i += 1` or `cell = &other`
            let operator = m[after..].iter().take_while(|c| b"+-*/%&|^".contains(c)).count();
            let set = is_assignment(m, after) || operator > 0 && m.get(after + operator) == Some(&b'=');
            // `options.i = 2` changes a field with the name of the local.
            !m[..at].trim_ascii_end().ends_with(b".")
                && (set || destructured(m, (at, end)).is_some())
                && (end == at + name.len() || receiver.contains(&file.src_norm((at, end))))
        })
    };
    receiver == file.src_norm((again.span.0, again.at))
        && locals(m, (held.span.0, held.at)).iter().all(|(_, name)| bound(name, held.span.0) == bound(name, again.span.0) && !assigned(name))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "double-borrow").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_second_guard_in_the_statement_of_the_first_is_reported() {
        for body in [
            "assert_eq!((text_at(&panel.app(), into), undo_steps(&panel.app())), (a, b), \"nothing\");",
            "assert_eq!(left(&panel.app()), right(&panel.app()));",
            "assert!(left(&panel.app()) < right(&panel.app()));",
            "assert!(ok, \"{} {}\", panel.app().a, panel.app().b);",
            "assert!(!(left(&panel.app()) == right(&panel.app())));",
            "let sum = left(&panel.app()) + right(&panel.app());",
            "let text = format!(\"{} {}\", panel.app().a, panel.app().b);",
            "let list = vec![panel.app().a, panel.app().b];",
            "let x = if panel.app().a == panel.app().b { 1 } else { 2 };",
            "if ready && panel.app().a == panel.app().b {}",
            "panel.app().run(\"a\", width(&panel.app()));",
            "panel.app().ui.width = panel.app().ui.height;",
            "swap(panel.app(), panel.app());",
            "ids.iter().map(|id| left(&panel.app(), id) + right(&panel.app(), id)).sum::<f64>();",
            "app.panels[0].app().run(app.panels[0].app().len());",
            "p.app_mut().run(p.app_mut().len());",
            "log.lock().unwrap().push(log.lock().unwrap().len());",
            "*state.write().unwrap() = state.read().unwrap().next;",
            "cell.borrow_mut().push(cell.borrow().len());",
            "f(cell.borrow().len(), cell.borrow_mut().pop());",
            "let n = cell.borrow_mut().len() + if flag { 0 } else { cell.borrow().len() };",
            "cell.borrow_mut().iter().map(pair).collect::<HashMap<_, _>>().insert(cell.borrow().len(), 1);",
            "if !(cell.borrow_mut().is_empty() == cell.borrow().is_empty()) {}",
            "let pair = (Some(cell.borrow_mut()), cell.borrow());",
            "assert_eq! { cell.borrow_mut().len(), cell.borrow().len() }",
            "note(format_args!(\"{:?}\", cell.borrow_mut()), cell.borrow().len());",
            "f(cells[\"left\"].borrow_mut().len(), cells[\"left\"].borrow().len());",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    #[test]
    fn a_function_that_locks_the_image_store_again_is_reported() {
        for body in [
            // As it was in the tests of placed documents.
            "crate::images::store().remove(&blobs::blob_key(blob).0);",
            "let kept = images::store()\n    .peek(&crate::blobs::blob_key_with(&blob, true).0);",
            "images::store().insert(key, make(images::blob_id(&blob)));",
            "images::store().remove(&blobs::blob_pixmap(&blob, false).unwrap().0);",
            "images::store().remove(&blobs::blob_pixmap_with(&blob, false, true).unwrap().0);",
            "images::store().insert(key, blobs::image_mip(&key, 2));",
            "images::store().remove(&blob_key(&blob).0);\nlog.lock().unwrap().push(1);",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
        for body in [
            "let (key, _, _) = blobs::blob_key(&blob);\nimages::store().remove(&key);",
            "images::store().remove(&key);\nlet (key, _, _) = blobs::blob_key(&blob);",
            "images::store().retain(|key| *key != blob_key(&blob).0);",
            "plans::store().remove(&blobs::blob_key(&blob).0);",
            "images::store_size().max(blobs::blob_key(&blob).0);",
            "images::store().remove(&keys.blob_key(&blob).0);",
            "images::store().remove(&keys::lookup(id));",
            "fn blob_key(id: u32) -> Key {\n    Key(id)\n}\nimages::store().remove(&blob_key(3));",
            "let note = \"images::store().remove(&blob_key(blob).0)\";",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
        let split = "#[test]\nfn t() {\nimages::store()\n.remove(\n&blob_key(&blob).0);\n}\n";
        let shown: Vec<_> = hits(split).into_iter().map(|h| (h.line, h.gates, h.note)).collect();
        assert_eq!(shown, [(5, vec![3, 4], "`blob_key` locks the image store while the `images::store()` of line 3 is held".to_owned())]);
    }

    #[test]
    fn a_second_guard_in_the_block_that_holds_the_first_is_reported() {
        for body in [
            "match panel.app().ui.tool {\n    Tool::Pen => panel.app().ui.width = 1.0,\n    _ => {}\n}",
            "if let Some(id) = panel.app().ui.picked {\n    panel.app().select(id);\n}",
            "if let Some(id) = panel.app().ui.picked && panel.app().ready {}",
            "while let Some(id) = panel.app().ui.queue.pop() {\n    panel.app().select(id);\n}",
            "for id in panel.app().ids() {\n    panel.app().select(id);\n}",
            "let app = panel.app();\nlet other = panel.app().ui.width;",
            "let mut app = panel.app();\napp.ui.width = 1.0;\nif wide {\n    panel.app().run(\"a\");\n}\ndrop(app);",
            "let app: RefMut<App> = panel.app();\nshow(&app);\npanel.app().run(\"a\");",
            "let app = panel.app();\nlet app = panel.app();",
            "let ui = &mut panel.app().ui;\nui.width = panel.app().width;",
            "let app = &mut *panel.app();\npanel.app().run(\"a\");",
            "let kept = cell.borrow();\ncell.borrow_mut().push(kept.len());",
            "let held = log.lock().unwrap();\nlog.lock().unwrap().push(1);",
            "let held: RefMut<'_, Vec<u8>> = cell.borrow_mut();\ncell.borrow();",
            "let held = log.lock()?;\nlog.lock()?.push(1);",
            "let pair = (Some(cell.borrow_mut()), 1);\ncell.borrow();",
            "let held = cells[i].borrow_mut();\nlet inside = i <= max;\ncells[i].borrow();",
            "match (cell.borrow_mut(), 1) {\n    _ => cell.borrow(),\n};",
            "let held = cells[i].borrow_mut();\noptions.i = 2;\ncells[i].borrow();",
            "let held = pair.0.borrow_mut();\npair.1 = 2;\npair.0.borrow_mut().push(1);",
            "let held = cell.borrow_mut();\nlet _ = held;\ncell.borrow();",
            "let held = cell.borrow_mut();\nlet _ = ((held));\ncell.borrow();",
            "let _ = &*cell.borrow_mut();\ncell.borrow();",
            "if let Some(held) = Some(cell.borrow_mut()) {\n    cell.borrow();\n    drop(held);\n}",
            "if let Some(id) = cell.borrow_mut().picked {\n    drop(id);\n    cell.borrow();\n}",
            "match Some(cell.borrow_mut()) {\n    Some(held) => {\n        cell.borrow();\n        drop(held);\n    }\n    None => {}\n}",
            "let mut held = cell.borrow_mut();\nheld = cell.borrow_mut();",
            "let held = cell.borrow_mut();\nprintln!(\"{:?}\", held);\ncell.borrow();",
            // A pattern that names nothing, or only borrows, leaves the guard where it is.
            "let held = cell.borrow_mut();\nassert!(matches!(held, _));\ncell.borrow();",
            "let held = cell.borrow_mut();\nassert!(matches!(held, ref guard if guard.len() == 1));\ncell.borrow();",
            "let held = cell.borrow_mut();\nassert!(matches!(held.len(), n if n == 1));\ncell.borrow();",
            "let held = cell.borrow_mut();\nassert!(matches!(held, guard if cell.borrow().is_empty()));",
            "match Some(cell.borrow_mut()) {\n    Some(ref r) => {\n        drop(r);\n        cell.borrow();\n    }\n    _ => {}\n}",
            "if let Some(ref mut r) = Some(cell.borrow_mut()) {\n    drop(r);\n    cell.borrow();\n}",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
        let twice = "let app = p.app();\nif wide {\n    p.app().run(\"a\");\n}\np.app().run(\"b\");";
        assert_eq!(in_test(twice), 2, "each guard that is taken too early");
    }

    #[test]
    fn a_guard_that_is_gone_before_the_next_is_not_reported() {
        for body in [
            "let a = left(&panel.app());\nlet b = right(&panel.app());\nassert_eq!((a, b), wanted);",
            "{\n    let app = panel.app();\n    app.run(\"a\");\n}\npanel.app().run(\"b\");",
            "let app = panel.app();\nlet a = app.ui.a;\ndrop(app);\npanel.app().run(\"b\");",
            "let app = panel.app();\nfinish(app);\npanel.app().run(\"b\");",
            "let app = panel.app();\nassert_eq!((text_at(&app, into), undo_steps(&app)), (a, b));",
            "let mut held = cell.borrow_mut();\nheld = other.borrow_mut();\ncell.borrow();",
            "let _ = panel.app();\npanel.app().run(\"b\");",
            "let pair = (cell.borrow_mut(), 1);\ndrop(pair.0);\ncell.borrow();",
            "if let Ok(held) = log.lock() {\n    drop(held);\n    log.lock();\n}",
            "let held = cell.borrow_mut();\ndrop((held));\ncell.borrow();",
            "let _ = (cell.borrow_mut());\ncell.borrow();",
            "if let Some(held) = Some(cell.borrow_mut()) {\n    drop(held);\n    cell.borrow();\n}",
            "if let Some(held) = Some(cell.borrow_mut()) && ready {\n    drop(held);\n    cell.borrow();\n}",
            "while let Some(held) = Some(cell.borrow_mut()) {\n    drop(held);\n    cell.borrow();\n}",
            "for held in Some(cell.borrow_mut()) {\n    drop(held);\n    cell.borrow();\n}",
            "match Some(cell.borrow_mut()) {\n    Some(held) if ready => {\n        drop(held);\n        cell.borrow();\n    }\n    _ => {}\n}",
            "let n = (drop /* the guard */ (cell.borrow_mut()), cell.borrow().len());",
            "let held = cell.borrow_mut();\nassert!(matches!(held, guard if guard.len() == 1));\ncell.borrow();",
            "let held = Some(cell.borrow_mut());\nassert!(matches!((held), Some(guard)));\ncell.borrow();",
            "let n = (matches!(cell.borrow_mut(), guard if guard.is_empty()), cell.borrow().len());",
            "drop(panel.app());\npanel.app().run(\"b\");",
            "let n = (drop(Some((cell.borrow_mut(), 1))), cell.borrow().len());",
            "assert!(!panel.app().a && !panel.app().b);",
            "let both = panel.app().a || panel.app().b;",
            "assert!(panel.app().a, \"{}\", panel.app().b);",
            "if panel.app().a {\n    panel.app().run(\"b\");\n} else if panel.app().c {\n    panel.app().run(\"d\");\n}",
            "while panel.app().a {\n    panel.app().run(\"b\");\n}",
            "if let Some(id) = panel.app().ui.picked {\n    go(id);\n} else {\n    panel.app().run(\"b\");\n}",
            "let Some(id) = panel.app().ui.picked else { panic!(\"{}\", panel.app().ui.status) };",
            "match kind {\n    A => panel.app().a = 1,\n    B => panel.app().b = 1,\n}",
            "match kind {\n    A if panel.app().a => panel.app().b = 1,\n    _ => {}\n}",
            "match panel.app().a {\n    1 => {}\n    _ => {}\n}\npanel.app().run(\"b\");",
            "for Row { id, .. } in panel.app().rows() {\n    select(id);\n}\npanel.app().run(\"b\");",
            "if let Row { id: Some(id) } = panel.app().row {\n    select(id);\n}\npanel.app().run(\"b\");",
            "for id in ids {\n    panel.app().select(id);\n}\npanel.app().run(\"b\");",
            "let n = { panel.app().a } + panel.app().b;",
            "let text = format!(\"{}\", panel.app().a) + &panel.app().b;",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
    }

    #[test]
    fn guards_of_other_values_shared_ones_and_later_code_are_not_reported() {
        for body in [
            "let n = left(&one.app()) + right(&two.app());",
            "let n = cell.borrow().len() + cell.borrow().len();",
            "let app = one.app();\nlet one = other();\none.app().run(\"b\");",
            "let app = p.app();\nfor p in others {\n    p.app().run(\"b\");\n}",
            "let held = cell.borrow_mut();\ncell = &other;\ncell.borrow_mut().push(1);",
            "let held = pair.0.borrow_mut();\npair.0 = &other;\npair.0.borrow_mut().push(1);",
            "let held = pair.0.borrow_mut();\npair /* the other cell */ .0 = &other;\npair.0.borrow();",
            "let held = pair.0.borrow_mut();\npair\n    . 0 = &other;\npair.0.borrow();",
            "let held = cell.borrow_mut();\n(cell, other) = (other, cell);\ncell.borrow();",
            "let held = cells[state.at].borrow_mut();\nstate.at = 1;\ncells[state.at].borrow_mut().push(1);",
            "let held = cells[i].borrow_mut();\ni += 1;\ncells[i].borrow_mut().push(1);",
            "f(cells[\"left\"].borrow_mut().len(), cells[\"right\"].borrow().len());",
            "let held = cell.borrow_mut();\nlet text = stringify!(cell.borrow());",
            "let held = cell.borrow_mut();\ndiscard!(cell.borrow());\ndrop(held);",
            // The new value of an assignment runs before the place that gets it.
            "*cell.borrow_mut() = { let old = cell.borrow(); *old + 1 };",
            "let text = stringify! { cell.borrow_mut(), cell.borrow() };",
            "let n = next().borrow_mut().len() + next().borrow_mut().len();",
            "panel.app().ui.later = Some(Box::new(move || panel.app().run(\"b\")));",
            "let app = panel.app();\nspawn(async move { panel.app().run(\"b\") });",
            "let read = || panel.app().a;\nlet n = panel.app().b;",
            "let v = json!({\"a\": panel.app().a, \"b\": panel.app().b});",
            "let n = file.read(&mut one) + file.read(&mut two);",
            "assert_eq!(file.write(), file.write());",
            // `message-borrow` reports it.
            "assert_eq!(lefts(&panel.app()), [10.0], \"{}\", panel.app().ui.status);",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
        let same = "let sum = left(&p.app()) + right(&p.app());";
        let lent =
            format!("impl Kit {{\n    fn app(&self) -> Ref<'_, App> {{\n        self.app.borrow()\n    }}\n}}\n#[test]\nfn t() {{\n{same}\n}}\n");
        assert_eq!(hits(&lent).len(), 0, "a fixture that lends its app");
        assert_eq!(hits(&lent.replace("Ref<", "RefMut<")).len(), 1);
    }

    #[test]
    fn the_hit_is_on_the_second_guard_and_counts_for_a_change_since_the_first() {
        let src = "#[test]\nfn t() {\nlet p = panel();\nlet app = p.app();\napp.run();\np.app().run();\np.frame();\n}\n";
        let found = hits(src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(shown, [(6, "t", "`p.app()` is taken while the `app()` of line 4 is held")]);
        assert!(touches(&found[0], Some(&[4].into())), "the first guard");
        assert!(touches(&found[0], Some(&[6].into())), "the second guard");
        assert!(touches(&found[0], Some(&[5].into())), "a line between them, where a `drop` was");
        assert!(!touches(&found[0], Some(&[3].into())), "the line above");
        assert!(!touches(&found[0], Some(&[7].into())), "the line below");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("double-borrow") && failed.contains("local"), "{failed}");
        let allowed = src.replace("p.app().run();", "// test-lint: allow double-borrow this `app` returns a copy\np.app().run();");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }

    #[test]
    fn code_outside_tests_is_not_read() {
        let body = "c.borrow_mut().push(c.borrow().len());";
        let shipped = format!("fn add(c: &List) {{\n{body}\n}}\n");
        let in_file = |src: &str| lint_file("crates/x/src/list.rs", src, &Ctx::default()).iter().filter(|h| h.rule.id() == "double-borrow").count();
        assert_eq!(in_file(&shipped), 0);
        assert_eq!(in_file(&format!("{shipped}#[test]\nfn t() {{\n{body}\n}}\n")), 1);
    }
}
