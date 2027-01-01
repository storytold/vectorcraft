//! Whether a test expects an error from the code that gets a value, for the rules that leave out such a value.
//!
//! The search starts where the value is written and goes on to each place that it reaches:
//!
//! - the uses of a name that gets it from a `let`, a `const`, a loop, a `match` or a closure;
//! - the uses of the parameter with which a function or a closure of the file takes it;
//! - the code around a block or a closure that gives it, and the calls of the helper that holds it.
//!
//! The test expects an error when the code at one of these places calls one of the [`REFUSALS`] on what it makes from the
//! value, or has an `Err` beside it. A test with `#[should_panic]` expects one too. A variant whose code only fails the test
//! tells the opposite: `Err(e) => panic!("{e}")` takes the value without an error, and `Ok(_) => panic!()` expects one.
//!
//! An error of something else leaves a doubt: one that a loop or a helper with the value also names, and one of a local
//! that the code uses with the value, as in `store.add(text); assert!(store.load().is_err());`. In doubt the test counts
//! as one that expects the error, unless the code takes the value without one ([`ACCEPTED`]), as in
//! `install(text).unwrap(); assert!(other().is_err());`. Code that writes the value to a file does not take it, and then
//! each error that the function names later leaves a doubt.

use std::collections::{BTreeSet, HashSet};
use std::ops::Range;

use super::command_params::block_start;
use super::double_borrow::{holds_fields, is_labeled, last_word, statement};
use super::flow::{Callable, Span, arguments, binding, callables, called, holder, is_declared, is_method, locals, plain_let, receiver, unnamed};
use super::name_scopes::binders;
use super::{
    File, block_like_close, conditional_body, enclosing_open, matching, name_at, pattern_names, should_panic_attr, skip_turbofish, skip_ws, words,
};

/// The methods that take the error of a result, or tell that it has one.
const REFUSALS: &[&[u8]] = &[b"err", b"expect_err", b"is_err", b"is_err_and", b"unwrap_err"];

/// The `?` and the methods that take the value of a result, or tell that it has one.
const ACCEPTED: &[&[u8]] = &[b"?", b"expect", b"is_ok", b"is_ok_and", b"unwrap"];

/// A place that the value reaches.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Place {
    /// The expression that has the value.
    span: Span,
    /// It is in a function that gets the value through a parameter. The other calls of that function do not get it.
    is_passed: bool,
    /// It has a local that the code uses with the value, and not the value.
    is_beside: bool,
}

/// The code around a place.
struct Code<'m> {
    /// The statement, or the value of a `match` arm.
    statement: Span,
    /// The `{` of the block around the statement.
    block: Option<usize>,
    /// What the statement does with the value, from the inside out.
    calls: Vec<Call<'m>>,
}

/// A call that gets the value or what is made from it, or the name of a method on that. A `?` is such a name.
struct Call<'m> {
    name: &'m [u8],
    /// The brackets of the arguments.
    args: Span,
}

struct Search<'f> {
    file: &'f File<'f>,
    all: Vec<Callable>,
}

/// Whether the test expects an error from the code that gets the `value`.
pub(super) fn expects_error(file: &File, value: Span) -> bool {
    let m = &file.m[..];
    let search = Search { file, all: callables(m) };
    let (mut places, mut seen) = (vec![Place { span: value, is_passed: false, is_beside: false }], HashSet::new());
    let (mut in_doubt, mut is_taken, mut is_written, mut fails_later) = (false, false, false, false);
    while let Some(place) = places.pop() {
        // A local beside the value can only leave a doubt.
        if !seen.insert(place) || place.is_beside && (in_doubt || is_taken) {
            continue;
        }
        let (code, (at, end)) = (search.code(place), place.span);
        if !place.is_beside {
            if search.is_refused(&code, at) {
                return true;
            }
            is_taken |= search.is_taken(&code, at);
            is_written |= code.calls.iter().any(Call::writes);
            fails_later |= search.function(at).is_some_and(|(_, close)| names_error(m, (code.statement.1, close)));
            places.extend(search.beside(&code, place));
        }
        let takers = search.takers(&code, place.span);
        let bodies = takers.iter().map(|&(callee, _)| search.all[callee].body);
        in_doubt |= [(code.statement.0, at), (end, code.statement.1)].into_iter().chain(bodies).any(|part| names_error(m, part));
        places.extend(search.around(&code, place));
        places.extend(search.passed(takers, place));
        places.extend(search.named(&code, place));
    }
    (in_doubt || is_written && fails_later) && !is_taken
}

/// The statement, or the value of a `match` arm, that holds `at`.
pub(super) fn statement_around(m: &[u8], at: usize) -> Span {
    statement(m, block_around(m, at).map_or(0, |open| open + 1), at)
}

impl Call<'_> {
    /// Whether it writes its arguments to a file: `std::fs::write(path, text)`, `writeln!(file, "{text}")`.
    fn writes(&self) -> bool {
        self.name.starts_with(b"write")
    }
}

impl Search<'_> {
    fn code(&self, place: Place) -> Code<'_> {
        let m = &self.file.m[..];
        let statement = statement_around(m, place.span.0);
        Code { statement, block: block_around(m, place.span.0), calls: calls_with(m, statement.0, place.span) }
    }

    /// The outermost function around `at`.
    fn function(&self, at: usize) -> Option<Span> {
        self.all.iter().map(|c| c.span).filter(|&(from, to)| from < at && at < to).min()
    }

    /// Whether the code expects an error from what it makes of the value at `at`.
    fn is_refused(&self, code: &Code, at: usize) -> bool {
        let test = self.file.tests.iter().find(|t| t.open < at && at < t.close);
        code.calls.iter().any(|call| REFUSALS.contains(&call.name))
            || self.has_variant(code, at, b"Err", false)
            || self.has_variant(code, at, b"Ok", true)
            || test.is_some_and(|t| should_panic_attr(&self.file.m, t.attr, t.fn_at))
    }

    /// Whether the code takes the value at `at` without an error. A call does not tell it when its other arguments name an
    /// error, as in `with_plugin(text, || assert!(load().is_err())).unwrap()`.
    fn is_taken(&self, code: &Code, at: usize) -> bool {
        let mut plain = code.calls.iter().take_while(|call| !call.writes() && !names_error(&self.file.m, call.args));
        plain.any(|call| ACCEPTED.contains(&call.name)) || self.has_variant(code, at, b"Ok", false) || self.has_variant(code, at, b"Err", true)
    }

    /// Whether the statement has the `variant` of a result for the value at `at`, as in `install(text) == Err(…)` and
    /// `let Ok(_) = install(text)`. One in another block is for something else, and so is one in a macro without the
    /// value: `matches!(other(), Err(_))`. `fails` asks for one whose code only fails the test, or for one of the others.
    fn has_variant(&self, code: &Code, at: usize, variant: &[u8], fails: bool) -> bool {
        let m = &self.file.m[..];
        let (from, to) = code.statement;
        let holds = |open: usize| open < at && matching(m, open).is_some_and(|close| at < close);
        let is_other = |open: usize| is_macro(m, open) && !holds(open);
        words(m, variant, from, to).into_iter().any(|own| {
            let mut around = std::iter::successors(enclosing_open(m, own), |&open| enclosing_open(m, open)).take_while(|&open| open >= from);
            block_around(m, own) == code.block && !around.any(is_other) && fails_the_test(m, own, own + variant.len()) == fails
        })
    }

    /// What binds `name` at `at`.
    fn bound(&self, name: &str, at: usize) -> Option<usize> {
        binding(&self.file.m, &self.all, name, at).map(|(by, _)| by)
    }

    /// Where the code in `from..to` uses the value of `name`, also in the braces of a format string.
    fn uses(&self, name: &str, (from, to): Span) -> Vec<Span> {
        let (m, src, binders) = (&self.file.m[..], self.file.src, binders(&self.file.m));
        let in_pattern = |at: usize| binders.let_declares(name.as_bytes(), at) || binders.closures().iter().any(|c| c.open < at && at < c.close);
        let is_filled_in = |at: usize| m[at] == b' ' && src[..at].ends_with(b"{") && matches!(src.get(at + name.len()), Some(b'}' | b':'));
        let written = words(m, name.as_bytes(), from, to).into_iter().filter(|&at| is_value(m, at, at + name.len()) && !in_pattern(at));
        let filled_in = words(src, name.as_bytes(), from, to).into_iter().filter(|&at| is_filled_in(at));
        written.chain(filled_in).map(|at| (at, at + name.len())).collect()
    }

    /// The uses of the names that the statement gives the value.
    fn named(&self, code: &Code, place: Place) -> Vec<Place> {
        let m = &self.file.m[..];
        let (at, (from, _)) = (place.span.0, code.statement);
        let function = self.function(at).unwrap_or((0, m.len()));
        let mut found = vec![];
        if let Some(name) = constant(m, from, at) {
            found.extend(self.uses(&name, function).into_iter().filter(|span| self.bound(&name, span.0).is_none()));
        } else {
            // `locals` leaves out a name before its type: `let text: &str = …`.
            let typed = words(m, b"let", from, at).into_iter().filter_map(|own| plain_let(m, own)).map(|(name, _)| name);
            let names: BTreeSet<String> = locals(m, code.statement).into_iter().map(|(_, name)| name).chain(typed).collect();
            for name in names {
                let own = self.bound(&name, at);
                let is_given = |span: &Span| self.bound(&name, span.0).is_some_and(|by| Some(by) != own && gives(m, code, place.span, by));
                found.extend(self.uses(&name, (from, function.1)).into_iter().filter(is_given));
            }
        }
        found.into_iter().map(|span| Place { span, ..place }).collect()
    }

    /// The uses after the statement of the other locals in it: each of them can hold the value from then on.
    fn beside(&self, code: &Code, place: Place) -> Vec<Place> {
        let m = &self.file.m[..];
        let (from, to) = code.statement;
        let Some((_, close)) = self.function(from) else { return vec![] };
        let mut found = vec![];
        for (at, name) in locals(m, code.statement) {
            let by = self.bound(&name, at);
            let is_known = name == "self" || by.is_some_and(|by| by < from);
            let is_other = !(place.span.0..place.span.1).contains(&at) && is_value(m, at, at + name.len());
            if is_known && is_other && block_around(m, at) == code.block {
                let uses = self.uses(&name, (to, close)).into_iter().filter(|span| self.bound(&name, span.0) == by);
                found.extend(uses.map(|span| Place { span, is_beside: true, ..place }));
            }
        }
        found
    }

    /// The functions and the closures of the file that the statement names, each with the parameters that get the value.
    fn takers(&self, code: &Code, value: Span) -> Vec<(usize, Range<usize>)> {
        let names: BTreeSet<&str> = self.all.iter().map(|c| c.name.as_str()).collect();
        let mut found = vec![];
        for name in names {
            let used = words(&self.file.m, name.as_bytes(), code.statement.0, code.statement.1).into_iter();
            for own in used.filter(|own| !(value.0..value.1).contains(own)) {
                found.extend(self.takers_named(name, own, value.0));
            }
        }
        found
    }

    /// Those of the [`Search::takers`] that the `name` at `own` stands for, for the value at `at`.
    fn takers_named(&self, name: &str, own: usize, at: usize) -> Vec<(usize, Range<usize>)> {
        let m = &self.file.m[..];
        let is_member = m[..own].trim_ascii_end().ends_with(b".");
        let callees = if is_member {
            (0..self.all.len()).filter(|&callee| self.all[callee].name == name && is_method(&self.all[callee])).collect()
        } else {
            called(self.file, &self.all, name, own)
        };
        let holds = |(from, to): Span| from <= at && at < to;
        let is_called = m.get(skip_turbofish(m, skip_ws(m, own + name.len()))) == Some(&b'(');
        let argument = arguments(m, own).into_iter().position(holds).map(|index| index + usize::from(is_member));
        let params = |callee: usize| match argument {
            Some(index) => index..index + 1,
            // The `self` of a method.
            None if is_member => 0..usize::from(holds(receiver(m, own))),
            None if is_called => 0..0,
            // `texts.for_each(refused)`
            None => 0..self.all[callee].params.len(),
        };
        callees.into_iter().map(|callee| (callee, params(callee))).collect()
    }

    /// The uses of the parameters that get the value in the bodies of the `takers`.
    fn passed(&self, takers: Vec<(usize, Range<usize>)>, place: Place) -> Vec<Place> {
        let mut found = vec![];
        for (callee, params) in takers {
            let c = &self.all[callee];
            for name in c.params.get(params).unwrap_or_default().iter().flat_map(|param| pattern_names(param)) {
                let uses = self.uses(&name, (c.body.0, c.body.1 + 1)).into_iter();
                let uses = uses.filter(|span| self.bound(&name, span.0).is_none_or(|by| by <= c.body.0));
                found.extend(uses.map(|span| Place { span, is_passed: true, ..place }));
            }
        }
        found
    }

    /// Where the code around the statement gives the value: a closure without a name, a block whose last value it is, and
    /// the calls of the helper that holds it.
    fn around(&self, code: &Code, place: Place) -> Vec<Place> {
        let m = &self.file.m[..];
        let (at, (from, to)) = (place.span.0, code.statement);
        let is_last = m[..from].trim_ascii_end().ends_with(b"=>") || m.get(skip_ws(m, to)) == Some(&b'}');
        let block = code.block.filter(|_| is_last).and_then(|open| {
            let start = if m[..open].trim_ascii_end().ends_with(b"=") { open } else { block_start(m, open)? };
            Some((start, block_like_close(m, start)? + 1))
        });
        let mut found: Vec<Span> = unnamed(m, &self.all, at).into_iter().chain(block).collect();
        let is_test = |c: &Callable| self.file.tests.iter().any(|t| t.open == c.body.0);
        if let Some(own) = holder(&self.all, at).filter(|&own| !place.is_passed && !is_test(&self.all[own])) {
            let Callable { name, span, scope, .. } = &self.all[own];
            let (from, to) = scope.unwrap_or((0, m.len()));
            let is_call = |&call: &usize| {
                let callees = called(self.file, &self.all, name, call);
                !(span.0..span.1).contains(&call) && !is_declared(m, call) && (callees.is_empty() || callees.contains(&own))
            };
            found.extend(words(m, name.as_bytes(), from, to).into_iter().filter(is_call).map(|call| (call, call + name.len())));
        }
        found.into_iter().map(|span| Place { span, ..place }).collect()
    }
}

/// The calls in the statement from `from` on that get the `value` or what is made from it: `parse`, `install` and `unwrap`
/// in `install(text.parse()).unwrap()`.
fn calls_with(m: &[u8], from: usize, value: Span) -> Vec<Call<'_>> {
    let (mut at, mut end) = value;
    let mut found = vec![];
    loop {
        let next = skip_ws(m, end);
        match m.get(next) {
            // The end of `r#"…"#`.
            Some(b'#') => end = next + 1,
            Some(b'?') => {
                found.push(Call { name: &m[next..=next], args: (next, next) });
                end = next + 1;
            }
            Some(b'.') => {
                let (start, to) = name_at(m, next + 1);
                found.push(Call { name: &m[start..to], args: (to, to) });
                end = skip_turbofish(m, to);
            }
            Some(b'(' | b'[') => {
                let close = matching(m, next).unwrap_or(m.len());
                found.push(Call { name: b"", args: (next, close) });
                end = close + 1;
            }
            _ => {
                let Some(open) = enclosing_open(m, at).filter(|&open| open >= from) else { return found };
                let close = matching(m, open).unwrap_or(m.len());
                let head = m[..open].trim_ascii_end();
                found.push(Call { name: last_word(head.strip_suffix(b"!").unwrap_or(head)), args: (open, close) });
                (at, end) = (open, close + 1);
            }
        }
    }
}

/// Whether the statement gives the `value` to the names that are bound at `by`: in the pattern of its `let`, its loop or
/// its `match`, or as the parameters of a closure in one of its calls.
fn gives(m: &[u8], code: &Code, value: Span, by: usize) -> bool {
    let (from, to) = code.statement;
    if !(from..to).contains(&by) || (value.0..value.1).contains(&by) {
        return false;
    }
    if m[by] != b'|' {
        return block_around(m, by) == code.block;
    }
    let open = enclosing_open(m, by);
    code.calls.iter().any(|call| open == Some(call.args.0))
}

/// Whether the code names an error: an `Err`, or one of the [`REFUSALS`] as a method. A local `err` is none.
fn names_error(m: &[u8], (from, to): Span) -> bool {
    let is_called = |at: usize| [&b"."[..], b"::"].into_iter().any(|before| m[..at].trim_ascii_end().ends_with(before));
    REFUSALS.iter().any(|name| words(m, name, from, to).into_iter().any(is_called)) || !words(m, b"Err", from, to).is_empty()
}

/// Whether the variant with the name in `from..to` is the pattern of code that starts with a panic: `Err(e) => panic!("{e}")`,
/// or `if let Err(e) = install(text) { panic!("{e}") }`.
fn fails_the_test(m: &[u8], from: usize, to: usize) -> bool {
    let open = skip_ws(m, to);
    let Some(close) = matching(m, open).filter(|_| m[open] == b'(') else { return false };
    let next = skip_ws(m, close + 1);
    let is_if_let = || m[..from].trim_ascii_end().strip_suffix(b"let").is_some_and(|head| last_word(head.trim_ascii_end()) == b"if");
    let body = if m[next..].starts_with(b"=>") {
        Some(next + "=>".len())
    } else if m.get(next) == Some(&b'=') && is_if_let() {
        conditional_body(m, next + 1)
    } else {
        None
    };
    let Some(start) = body.map(|at| skip_ws(m, at)) else { return false };
    let first = if m.get(start) == Some(&b'{') { skip_ws(m, start + 1) } else { start };
    [&b"panic!"[..], b"unreachable!"].into_iter().any(|call| m[first..].starts_with(call))
}

/// The `{` of the innermost block of code around `at`. The pattern of a `match` arm is in the block around the `match`.
fn block_around(m: &[u8], at: usize) -> Option<usize> {
    let binders = binders(m);
    let in_pattern = |open: usize| {
        let mut arms = binders.arms().iter().filter(|arm| arm.start <= at && at <= arm.arrow);
        arms.any(|arm| arm.owner.is_some_and(|(own, _)| own == open))
    };
    let mut around = std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open));
    around.find(|&open| m[open] == b'{' && !is_macro(m, open) && !holds_fields(m, open) && !in_pattern(open))
}

/// Whether the bracket at `open` holds the arguments of a macro.
fn is_macro(m: &[u8], open: usize) -> bool {
    m[..open].trim_ascii_end().ends_with(b"!")
}

/// Whether the word in `from..to` stands for a value, and is no field, no label and not the `r` of a raw string.
fn is_value(m: &[u8], from: usize, to: usize) -> bool {
    let head = m[..from].trim_ascii_end();
    let is_field = head.ends_with(b".") && !head.ends_with(b"..");
    !is_field && !is_labeled(m, to) && !matches!(m.get(to), Some(b'"' | b'\'' | b'#'))
}

/// The name of the `const` or the `static` that the statement from `from` on gives the value at `at`.
fn constant(m: &[u8], from: usize, at: usize) -> Option<String> {
    let keywords = [&b"const"[..], b"static"].into_iter();
    // `const OLD: &str`, and not `&'static str`, `*const u8` or `const fn`.
    let mut names = keywords.flat_map(|word| words(m, word, from, at).into_iter().map(move |own| name_at(m, own + word.len())));
    let (start, end) = names.find(|&(start, end)| start < end && is_labeled(m, end))?;
    Some(String::from_utf8_lossy(&m[start..end]).into_owned())
}
