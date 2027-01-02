//! The `unscoped-field` rule: a field that records an undo step for each value that is typed in it.
//!
//! A number field gives a value for each digit, each step of a drag and each repeat of an arrow key.
//! `if let Some(v) = field.show(ui).edit.events.landed() { run(app, "stroke.set", json!({ "width": v })) }`
//! runs the command for each of them, so typing `125` records three undo steps. The functions of `edits.rs`
//! that apply an edit as a gesture ([`gestures`]) record one.
//!
//! The rule reads the code of the desktop app that ships, without its dialogs, which change a copy of the
//! settings until OK. It follows each value that `landed()` or `value()` reads from an edit through the
//! locals, the functions and the closures of the file. It reports the read when the value, or a condition on
//! it, leads to a call that gets the ID of a command and whose name begins with `run`, `execute` or `invoke`.
//! It leaves out:
//!
//! - controls that give one value for each click ([`PICKS`]), also when a local holds one;
//! - code that waits for the end of the edit ([`ENDS`]), where the name of a local or a parameter counts by the
//!   value that it gets;
//! - code of a named closure that is only passed to the functions that apply an edit as a gesture;
//! - commands that set a preference or an option of a tool ([`OPTIONS`]), which record no undo step.
//!
//! It does not find a field that is bound to a local (`Bind::bound`), code that goes through the events itself
//! or gets the edit as a parameter, a value that goes on through a name in an arm of a `match` or that is kept
//! in a field of a struct or in a list, a command that a method or another file runs, or an ID that is not
//! written in its call.

use std::collections::{HashSet, VecDeque};

use super::command_params::literal;
use super::double_borrow::{first_word, statement};
use super::flow::{
    Callable, Source, Span, arguments, binding, block_expression, callables, called, calls_of, closure_body, is_declared, locals, name_before,
    plain_let, receiver,
};
use super::loops::{is_word, shipped};
use super::thread_spawn::ends_with_word;
use super::unknown_command::is_id;
use super::untargeted_field::{gestures, in_panel};
use super::{
    File, Hit, Rule, block_after, calls_at, enclosing_open, is_assignment, is_ident, let_pattern_end, matching, name_at, pattern_names, skip_ws,
    top_level_at, words,
};

/// The methods that read a value of an edit.
const READS: [&str; 2] = ["landed", "value"];

/// The controls that give one value for each click. `Select` is not one: the arrow keys and the wheel go through its entries.
const PICKS: [&str; 8] = ["Checkbox", "RadioGroup", "ReferencePoint", "Segmented", "Swatch", "Switch", "ToggleButton", "link_toggle"];

/// The names of what tells where an edit ends.
const ENDS: [&str; 4] = ["Commit", "committed", "ended", "phase"];

/// The first word in the name of a function that runs a command.
const RUNS: [&str; 3] = ["execute", "invoke", "run"];

/// The start of the IDs of the commands that set a preference or an option of a tool.
const OPTIONS: [&str; 3] = ["magicWand.", "prefs.", "tool."];

/// A call: where its name starts, the name, and whether it is a method.
type Call = (usize, String, bool);

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !in_panel(file.path) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let mut reads = calls_at(&m, 0, m.len());
    reads.retain(|(_, name, method)| *method && READS.contains(&name.as_str()));
    if reads.is_empty() {
        return vec![];
    }
    let code = Code { file, all: callables(&m), m };
    let mut hits = vec![];
    for (at, name, _) in reads {
        let value = (at, at + name.len());
        let Some(place) = code.place(value).filter(|_| code.is_read(at, &name)) else { continue };
        let start = first_word(&code.m, place.statement.0);
        if code.is_pick((start, at)) {
            continue;
        }
        let Some(id) = code.command_with(value) else { continue };
        let note = format!("each value that is typed here runs `{id}` and records an undo step");
        let mut hit = file.hit(at, Rule::UnscopedField, "", note);
        hit.first = file.lines.of(start);
        hits.push(hit);
    }
    hits
}

/// The code of a file that ships, with its functions and its named closures.
struct Code<'a> {
    file: &'a File<'a>,
    m: Vec<u8>,
    all: Vec<Callable>,
}

/// Where an expression is.
struct Place {
    /// The bracket around the statement.
    open: usize,
    /// The statement, the arm of a `match`, or the assignment that is the body of a closure.
    statement: Span,
    /// The expression with the brackets around it in the statement.
    outer: Span,
    /// The calls that have the expression in their arguments.
    calls: Vec<Call>,
}

/// What a value leads to.
enum Next {
    /// The ID of the command that it runs.
    Command(String),
    /// The places where it goes on.
    Values(Vec<Span>),
}

impl Code<'_> {
    /// Whether the method `name` at `at` reads a value of an edit.
    fn is_read(&self, at: usize, name: &str) -> bool {
        name == "landed" || self.is_edit(receiver(&self.m, at).1)
    }

    /// Whether the expression that ends at `end` is an edit or its events: `field.show(ui)`, `out.edit`,
    /// `edit.events`, or a local that holds one.
    fn is_edit(&self, mut end: usize) -> bool {
        let m = &self.m;
        let mut seen = HashSet::new();
        while seen.insert(end) {
            let head = m[..end].trim_ascii_end();
            if head.ends_with(b")") {
                return enclosing_open(m, head.len() - 1).is_some_and(|open| is_member(m[..open].trim_ascii_end(), "show"));
            }
            if ends_with_word(head, "events") || is_member(head, "edit") {
                return true;
            }
            let Some(start) = name_before(head) else { return false };
            let before = m[..start].trim_ascii_end();
            if before.ends_with(b".") || before.ends_with(b"::") {
                return false;
            }
            let name = String::from_utf8_lossy(&head[start..]);
            let Some((_, Some(Source::Let((_, to))))) = binding(m, &self.all, &name, start) else { return false };
            end = to;
        }
        false
    }

    /// Whether the code names a control that gives one value for each click, also through the locals in it.
    fn is_pick(&self, code: Span) -> bool {
        let m = &self.m;
        let mut seen = HashSet::from([code]);
        let mut spans = vec![code];
        while let Some((from, to)) = spans.pop() {
            if PICKS.iter().any(|name| !words(m, name.as_bytes(), from, to).is_empty()) {
                return true;
            }
            for (at, name) in locals(m, (from, to)) {
                // The value of its `let`, also when the local is set again: `button = button.icon(icon)`.
                let bound = binding(m, &self.all, &name, at).map(|(own, _)| own).filter(|&own| is_word(m, own, b"let"));
                if let Some((_, value)) = bound.and_then(|own| plain_let(m, own))
                    && seen.insert(value)
                {
                    spans.push(value);
                }
            }
        }
        false
    }

    /// The ID of the command that runs with the value, or because of it.
    fn command_with(&self, value: Span) -> Option<String> {
        let mut seen = HashSet::from([value]);
        let mut values = VecDeque::from([value]);
        while let Some(value) = values.pop_front() {
            match self.next(value) {
                Next::Command(id) => return Some(id),
                Next::Values(next) => values.extend(next.into_iter().filter(|value| seen.insert(*value))),
            }
        }
        None
    }

    /// Where the value is. `None` outside a block.
    fn place(&self, value: Span) -> Option<Place> {
        let m = &self.m;
        let (mut outer, mut calls) = (value, vec![]);
        loop {
            let open = enclosing_open(m, outer.0)?;
            let head = m[..open].trim_ascii_end();
            // Braces after a `(`, a `[`, a `,` or a `:` are part of an expression: `json!({ "width": v })`.
            if m[open] == b'{' && !matches!(head.last(), Some(b'(' | b'[' | b',' | b':')) {
                return Some(Place { open, statement: statement(m, open + 1, outer.0), outer, calls });
            }
            if let Some(start) = name_before(head).filter(|_| m[open] == b'(') {
                let argument = arguments(m, start).into_iter().find(|(from, to)| (*from..*to).contains(&outer.0));
                let body = argument.and_then(|argument| Some((closure_body(m, argument)?, argument.1)));
                // `|ui| width = field.show(ui).value()`
                if let Some(statement) = body.filter(|(from, _)| assigned(m, *from).is_some()) {
                    return Some(Place { open, statement, outer, calls });
                }
                let before = m[..start].trim_ascii_end();
                let method = before.ends_with(b".") && !before.ends_with(b"..");
                calls.push((start, String::from_utf8_lossy(&head[start..]).into_owned(), method));
            }
            outer = (open, matching(m, open)? + 1);
        }
    }

    /// The command that runs in the statement of the value or in the block of a condition on it, or else where the
    /// value goes on.
    fn next(&self, value: Span) -> Next {
        let m = &self.m;
        let Some(Place { open, statement: (start, end), outer, calls }) = self.place(value) else { return Next::Values(vec![]) };
        if self.waits(value.0) || self.is_held_back(value.0) || calls.iter().any(|(_, name, _)| gestures().contains(name)) {
            return Next::Values(vec![]);
        }
        let first = first_word(m, start);
        let last = |word: &str| self.own_words(word, (first, outer.0), open).pop();
        let condition = ["for", "if", "match", "while"].into_iter().filter_map(last).max();
        let body = condition.and_then(|_| block_after(m, outer.1));
        let close = matching(m, open).unwrap_or(m.len());
        // `let Some(v) = … else { return };`: the code after it runs only with a value.
        let refuses = || is_word(m, first, b"let") && !self.own_words("else", (outer.1, end), open).is_empty();
        let to = match body {
            Some((_, close)) => close,
            None if refuses() => close,
            None => end,
        };
        let ends_edit = condition.zip(body).is_some_and(|(from, (open, _))| is_word(m, from, b"if") && self.looks_at_end((from, open), true));
        let calls = if ends_edit {
            body.and_then(|(_, close)| self.else_body(close)).map_or_else(Vec::new, |alternative| self.calls_in(alternative))
        } else {
            calls.into_iter().chain(self.calls_in((value.1, to))).collect()
        };
        if let Some(id) = self.command_of(calls) {
            return Next::Command(id);
        }
        let Some(own) = last("let") else { return Next::Values(self.passed_on(open, (start, end))) };
        let pattern = own + "let".len();
        let names: Vec<String> = pattern_names(&String::from_utf8_lossy(&m[pattern..let_pattern_end(m, pattern)])).collect();
        // The names of an `if let` are for its block.
        let inside = body.filter(|_| condition < Some(own));
        Next::Values(self.uses(&names, own, inside.unwrap_or((end, close))))
    }

    /// Where the word is in the span, outside the brackets that open in the one at `open`.
    fn own_words(&self, word: &str, (from, to): Span, open: usize) -> Vec<usize> {
        words(&self.m, word.as_bytes(), from, to).into_iter().filter(|&at| enclosing_open(&self.m, at) == Some(open)).collect()
    }

    /// Where the value of a statement goes on: in the local that the statement sets, or after the function, the
    /// closure, the `if` or the `match` that gives it, when the statement is the last one or an arm.
    fn passed_on(&self, open: usize, (start, end): Span) -> Vec<Span> {
        let m = &self.m;
        let first = first_word(m, start);
        if let Some(name) = assigned(m, first) {
            let around = self.all.iter().filter(|c| c.scope.is_none() && c.body.0 < first && first < c.body.1).map(|c| c.body.1).max();
            let Some((own, close)) = binding(m, &self.all, &name, first).map(|(own, _)| own).zip(around) else { return vec![] };
            return self.uses(&[name], own, (end, close));
        }
        if !m[..start].ends_with(b"=>") && matching(m, open) != Some(skip_ws(m, end)) {
            return vec![];
        }
        let Some(own) = self.all.iter().position(|c| c.scope.is_none() && c.body.0 == open) else {
            return block_expression(m, open).into_iter().collect();
        };
        // The calls in tests, which `m` leaves blank, do not count.
        let calls = calls_of(self.file, &self.all, own).into_iter().filter(|(at, _)| is_ident(m[*at]));
        calls.map(|(at, _)| (at, name_at(m, at).1)).collect()
    }

    /// Where the span uses the names that the binding at `own` gives.
    fn uses(&self, names: &[String], own: usize, span: Span) -> Vec<Span> {
        let m = &self.m;
        // A name in the pattern of a `let` or in front of a `=` gets another value there.
        let lets = words(m, b"let", span.0, span.1);
        let patterns: Vec<Span> = lets.into_iter().map(|at| (at, let_pattern_end(m, at + "let".len()))).collect();
        let is_set = |at: usize| patterns.iter().any(|(from, to)| (*from..*to).contains(&at)) || assigned(m, at).is_some();
        let calls = calls_at(m, span.0, span.1).into_iter().filter(|(_, _, method)| !method).map(|(at, name, _)| (at, name));
        let named = locals(m, span).into_iter().chain(calls).filter(|(at, name)| names.contains(name) && !is_set(*at));
        let own_names = named.filter(|(at, name)| binding(m, &self.all, name, *at).is_some_and(|(from, _)| from == own));
        let ends: Vec<_> = names.iter().map(|name| (name, self.replaced_at(name, own, span))).collect();
        own_names.filter(|(at, name)| ends.iter().any(|&(local, end)| local == name && *at < end)).map(|(at, name)| (at, at + name.len())).collect()
    }

    /// Finds the first standalone assignment that replaces the value in the binding or starting block.
    fn replaced_at(&self, name: &str, own: usize, (from, to): Span) -> usize {
        let m = &self.m;
        let binding_block = enclosing_open(m, own);
        let start_block = if m.get(from) == Some(&b'{') { Some(from) } else { enclosing_open(m, from) };
        words(m, name.as_bytes(), from, to)
            .into_iter()
            .find(|&at| {
                let equals = skip_ws(m, at + name.len());
                if !is_assignment(m, equals) {
                    return false;
                }
                let Some(block) = enclosing_open(m, at).filter(|&open| m[open] == b'{') else { return false };
                if Some(block) != binding_block && Some(block) != start_block {
                    return false;
                }
                let (start, end) = statement(m, block + 1, at);
                first_word(m, start) == at
                    && m.get(end) == Some(&b';')
                    && binding(m, &self.all, name, at).is_some_and(|(bound, _)| bound == own)
                    && !locals(m, (equals + 1, end)).iter().any(|(_, local)| local == name)
                    && !calls_at(m, equals + 1, end).iter().any(|(_, call, method)| !*method && call == name)
            })
            .unwrap_or(to)
    }

    /// Whether the code at `at` is in the branch that waits for the edit to end, or follows a guard that returns early.
    fn waits(&self, at: usize) -> bool {
        let m = &self.m;
        let in_function = |open: &usize| !self.all.iter().any(|c| c.scope.is_none() && c.body.0 == *open);
        for open in std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open)).filter(|&open| m[open] == b'{') {
            if self.follows_end_guard(open, at) {
                return true;
            }
            if !in_function(&open) {
                break;
            }
            let (head, alternative) = self.branch_head(open);
            if (!alternative || is_word(m, first_word(m, head.0), b"if")) && self.looks_at_end(head, !alternative) {
                return true;
            }
        }
        false
    }

    /// The head of the block, or the head of its condition and `true` for an `else` block.
    fn branch_head(&self, open: usize) -> (Span, bool) {
        let m = &self.m;
        let before = m[..open].trim_ascii_end();
        let outer = enclosing_open(m, open);
        let from = outer.map_or(0, |outer| outer + 1);
        let head = |end| {
            let start = statement(m, from, end).0;
            outer.and_then(|outer| self.own_words("if", (start, end), outer).pop()).unwrap_or(start)
        };
        if ends_with_word(before, "else") {
            let before_else = before[..before.len() - "else".len()].trim_ascii_end();
            if before_else.ends_with(b"}")
                && let Some(then) = enclosing_open(m, before_else.len() - 1)
            {
                return ((head(then), then), true);
            }
            return ((head(open), before_else.len()), true);
        }
        ((head(open), open), false)
    }

    /// The code inside the `else` block that follows the closing brace at `close`.
    fn else_body(&self, close: usize) -> Option<Span> {
        let m = &self.m;
        let after = skip_ws(m, close + 1);
        let open = skip_ws(m, after + "else".len());
        if is_word(m, after, b"else") && m.get(open) == Some(&b'{') { Some((open + 1, matching(m, open)?)) } else { None }
    }

    /// Whether an earlier guard in this block returns before the edit ends.
    fn follows_end_guard(&self, block: usize, at: usize) -> bool {
        let m = &self.m;
        words(m, b"return", block + 1, at).into_iter().any(|ret| {
            let Some(open) = enclosing_open(m, ret) else { return false };
            if m[open] != b'{' || enclosing_open(m, open) != Some(block) || first_word(m, open + 1) != ret {
                return false;
            }
            let Some(close) = matching(m, open).filter(|&close| close < at) else { return false };
            let (head, alternative) = self.branch_head(open);
            let first = first_word(m, head.0);
            if alternative && is_word(m, first, b"let") {
                return is_word(m, skip_ws(m, first + "let".len()), b"Some") && self.looks_at_end(head, true);
            }
            is_word(m, first, b"if") && !is_word(m, skip_ws(m, close + 1), b"else") && self.looks_at_end(head, alternative)
        })
    }

    /// Returns whether the edit must have ended for the condition to produce `when`.
    fn looks_at_end(&self, (from, to): Span, when: bool) -> bool {
        let m = &self.m;
        let from = skip_ws(m, from);
        let from = if is_word(m, from, b"if") { from + "if".len() } else { from };
        self.end_condition((from, to), when, true)
    }

    /// Checks the operands that can determine the condition's result.
    fn end_condition(&self, (from, to): Span, when: bool, follow_param: bool) -> bool {
        let m = &self.m;
        let from = skip_ws(m, from).min(to);
        let code = m[from..to].trim_ascii_end();
        let Ok(expr) = std::str::from_utf8(code) else { return false };
        // A true disjunction or a false conjunction can get its result from any one operand.
        for (op, all) in [("||", when), ("&&", !when)] {
            let splits = top_level_at(expr, op);
            if !splits.is_empty() {
                let starts = std::iter::once(0).chain(splits.iter().map(|at| at + op.len()));
                let ends = splits.iter().copied().chain(std::iter::once(code.len()));
                let mut operands = starts.zip(ends).map(|(a, b)| self.end_condition((from + a, from + b), when, follow_param));
                return if all { operands.all(|ends| ends) } else { operands.any(|ends| ends) };
            }
        }
        if let Some(((a, b), equals)) = compared_with_bool(expr) {
            return self.end_condition((from + a, from + b), when == equals, follow_param);
        }
        if code.first() == Some(&b'!') {
            return self.end_condition((from + 1, to), !when, follow_param);
        }
        if code.first() == Some(&b'(') && matching(m, from) == Some(from + code.len() - 1) {
            return self.end_condition((from + 1, from + code.len() - 1), when, follow_param);
        }
        self.end_test((from, to)) == Some(when) || self.name_checks_end(from, expr, when, follow_param)
    }

    /// Checks whether the local used as a condition gets an end test as its value, or, with `follow_param`, whether each
    /// call in the file passes one for the parameter used as a condition.
    fn name_checks_end(&self, at: usize, name: &str, when: bool, follow_param: bool) -> bool {
        let m = &self.m;
        if name.is_empty() || !name.bytes().all(is_ident) {
            return false;
        }
        let (own, index) = match binding(m, &self.all, name, at) {
            Some((_, Some(Source::Let(value)))) => return self.end_condition(value, when, false),
            Some((_, Some(Source::Param(own, index)))) if follow_param => (own, index),
            _ => return false,
        };
        let mut calls = calls_of(self.file, &self.all, own).into_iter().filter(|(at, _)| is_ident(m[*at]));
        let checks_end = |(_, args): (usize, Vec<Span>)| args.get(index).is_some_and(|&arg| self.end_condition(arg, when, false));
        calls.next().is_some_and(checks_end) && calls.all(checks_end)
    }

    /// Identifies whether a single test checks for an edit that has ended or is still in progress.
    fn end_test(&self, (from, to): Span) -> Option<bool> {
        let m = &self.m;
        let mentions = |word: &str| !words(m, word.as_bytes(), from, to).is_empty();
        let checks_phase = mentions("phase") || mentions("GesturePhase");
        if checks_phase && (!mentions("Commit") || ["Begin", "Update", "_"].into_iter().any(mentions)) {
            return None;
        }
        let mut named: Vec<(usize, &str)> =
            ENDS.into_iter().flat_map(|name| words(m, name.as_bytes(), from, to).into_iter().map(move |at| (at, name))).collect();
        named.sort_unstable();
        let (at, name, inner) =
            named.into_iter().find_map(|(at, name)| Some((at, name, if checks_phase { true } else { self.tells_end(at, name)? })))?;
        // A fallback that can supply a live value makes this test inconclusive.
        if calls_at(m, from, to).into_iter().any(|(at, name, method)| {
            method
                && match name.as_str() {
                    "or" | "or_else" | "xor" | "is_none_or" => true,
                    "unwrap_or" | "map_or" => !arguments(m, at).first().is_some_and(|&(a, b)| m[a..b].trim_ascii() == b"false"),
                    _ => false,
                }
        }) {
            return None;
        }
        let (start, _) = receiver(m, at);
        let after = skip_ws(m, at + name.len());
        let after = if m.get(after) == Some(&b'(') { matching(m, after).map_or(after, |close| close + 1) } else { after };
        let suffix = m.get(after..to).unwrap_or_default().trim_ascii_start();
        let negated = m[from..start.max(from)].trim_ascii_end().ends_with(b"!") || self.in_negation(at, from);
        let unequal = if checks_phase { !top_level_at(std::str::from_utf8(&m[from..to]).ok()?, "!=").is_empty() } else { suffix.starts_with(b"!=") };
        Some((negated ^ (suffix.starts_with(b".is_none()") || unequal)) != inner)
    }

    /// Whether the `name` of [`ENDS`] at `at` is for an edit that has ended (`true`) or for one in progress. A method, a
    /// field or a path is for one that has ended. The name of a local counts by the value that the local gets, and
    /// another name alone, such as that of a parameter, tells nothing.
    fn tells_end(&self, at: usize, name: &str) -> Option<bool> {
        let m = &self.m;
        if is_member(&m[..at + name.len()], name) || m[..at].trim_ascii_end().ends_with(b"::") {
            return Some(true);
        }
        let Some((_, Some(Source::Let(value)))) = binding(m, &self.all, name, at) else { return None };
        [true, false].into_iter().find(|&when| self.end_condition(value, when, false))
    }

    /// Whether the name is inside a negated group or macro call.
    fn in_negation(&self, at: usize, from: usize) -> bool {
        let m = &self.m;
        std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open)).take_while(|&open| open >= from).any(|open| {
            let before = m[from..open].trim_ascii_end();
            let Some(prefix) = before.strip_suffix(b"!") else { return false };
            name_before(prefix).is_none_or(|name| prefix[..name].trim_ascii_end().ends_with(b"!"))
        })
    }

    /// The calls in the span, without the ones in the arguments of a function that applies an edit as a gesture, also
    /// when the closure with them has a name ([`Code::is_held_back`]).
    fn calls_in(&self, (from, to): Span) -> Vec<Call> {
        let m = &self.m;
        let mut calls = calls_at(m, from, to);
        let applied = self.applied(&calls);
        calls.retain(|(at, name, _)| {
            !name.ends_with('!') && !is_declared(m, *at) && !applied.iter().any(|(from, to)| (*from..*to).contains(at)) && !self.is_held_back(*at)
        });
        calls
    }

    /// The arguments of the calls that apply an edit as a gesture.
    fn applied(&self, calls: &[Call]) -> Vec<Span> {
        calls.iter().filter(|(_, name, _)| gestures().contains(name)).flat_map(|(at, ..)| arguments(&self.m, *at)).collect()
    }

    /// Whether the code at `at` is in a named closure, or in a function inside a function, that is only used in the
    /// arguments of a function that applies an edit as a gesture, or in code that waits for the end of the edit.
    fn is_held_back(&self, at: usize) -> bool {
        self.held_back(at, &mut Vec::new())
    }

    /// [`Code::is_held_back`], where `around` has the callables whose uses are being checked.
    fn held_back(&self, at: usize, around: &mut Vec<usize>) -> bool {
        (0..self.all.len()).filter(|&own| self.all[own].body.0 <= at && at <= self.all[own].body.1).any(|own| {
            let uses = self.local_uses(own);
            if uses.is_empty() {
                return false;
            }
            // A function that uses itself does not run because of that.
            if around.contains(&own) {
                return true;
            }
            around.push(own);
            let held = uses.into_iter().all(|(at, applied)| applied || self.waits(at) || self.held_back(at, around));
            around.pop();
            held
        })
    }

    /// Where the code uses the named closure, or the function inside a function, `own`, and whether that is in the
    /// arguments of a function that applies an edit as a gesture. Empty for another function.
    fn local_uses(&self, own: usize) -> Vec<(usize, bool)> {
        let m = &self.m;
        let Callable { name, span, scope, .. } = &self.all[own];
        let nested = || self.all.iter().any(|c| c.body.0 < span.0 && span.1 < c.body.1);
        let block = || enclosing_open(m, span.0).filter(|_| nested()).and_then(|open| Some((open + 1, matching(m, open)?)));
        let Some((from, to)) = scope.or_else(block) else { return vec![] };
        let applied = self.applied(&calls_at(m, from, to));
        let is_use = |at: usize| {
            let bound = binding(m, &self.all, name, at).map(|(from, _)| from);
            let inside = span.0 <= at && at <= span.1;
            !inside && !is_member(&m[..at + name.len()], name) && bound == scope.map(|_| span.0)
        };
        let uses = words(m, name.as_bytes(), from, to).into_iter().filter(|&at| is_use(at));
        uses.map(|at| (at, applied.iter().any(|(from, to)| (*from..*to).contains(&at)))).collect()
    }

    /// The ID of the first command that the calls run, also through the functions and the closures of the file.
    fn command_of(&self, calls: Vec<Call>) -> Option<String> {
        let mut seen = HashSet::new();
        let mut calls = VecDeque::from(calls);
        while let Some((at, name, method)) = calls.pop_front() {
            if self.waits(at) {
                continue;
            }
            let id = self.command(at, &name);
            if id.is_some() {
                return id;
            }
            if method {
                continue;
            }
            for own in called(self.file, &self.all, &name, at) {
                let body = self.all[own].body;
                if seen.insert(own) {
                    calls.extend(self.calls_in(body));
                }
            }
        }
        None
    }

    /// The ID of the command that the call of `name` at `at` runs.
    fn command(&self, at: usize, name: &str) -> Option<String> {
        if !RUNS.contains(&name.split('_').next().unwrap_or_default()) {
            return None;
        }
        // The app or the session can come before the ID.
        let first = arguments(&self.m, at).into_iter().take(3);
        let mut ids = first.filter_map(|argument| literal(self.file.src, &self.m, argument)).filter(|text| is_id(text));
        ids.find(|id| !OPTIONS.iter().any(|start| id.starts_with(start)))
    }
}

/// For a comparison with `true` or `false`, where the other side is, and the value of that side for which the comparison
/// is true: `false` for `edit.ended() == false`.
fn compared_with_bool(expr: &str) -> Option<(Span, bool)> {
    let (at, equal) = match (top_level_at(expr, "==").as_slice(), top_level_at(expr, "!=").as_slice()) {
        ([at], []) => (*at, true),
        ([], [at]) => (*at, false),
        _ => return None,
    };
    let (left, right) = ((0, at), (at + "==".len(), expr.len()));
    [(left, right), (right, left)].into_iter().find_map(|(literal, other)| {
        let value = match expr[literal.0..literal.1].trim() {
            "true" => true,
            "false" => false,
            _ => return None,
        };
        Some((other, value == equal))
    })
}

/// Whether the code ends with the field or the method `name`.
fn is_member(code: &[u8], name: &str) -> bool {
    code.strip_suffix(name.as_bytes()).is_some_and(|before| before.trim_ascii_end().ends_with(b"."))
}

/// The local that gets a value in the assignment at `at`: `width` in `width = Some(v)`.
fn assigned(m: &[u8], at: usize) -> Option<String> {
    let (start, end) = name_at(m, at);
    (end > start && is_assignment(m, skip_ws(m, end))).then(|| String::from_utf8_lossy(&m[start..end]).into_owned())
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, counts_unchanged, finish, lint_file};
    use super::Hit;

    const PANEL: &str = "crates/ui-egui/src/panels/fold.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "unscoped-field").collect()
    }

    /// A panel with the code, in which `field` is a number field and `RUN` runs a command with `v`.
    fn panel(code: &str) -> String {
        let code = code.replace("RUN", "run(app, \"stroke.set\", json!({ \"width\": v }))");
        format!("fn show(app: &mut App, ui: &mut Ui) {{\n    let field = NumberField::new(tl!(\"Width\"), Bind::given(Some(w)));\n    {code}\n}}\n")
    }

    /// Asserts that the one read of a value in the code is reported.
    fn assert_reported(code: &str) {
        let src = panel(code);
        let reads: Vec<usize> =
            (1..).zip(src.lines()).filter(|(_, line)| line.contains("landed()") || line.contains("value()")).map(|(n, _)| n).collect();
        assert_eq!(reads.len(), 1, "{code}");
        assert_eq!(hits_in(PANEL, &src).iter().map(|hit| hit.line).collect::<Vec<_>>(), reads, "{code}");
    }

    #[test]
    fn a_command_that_runs_for_each_value_is_reported() {
        for code in [
            "if let Some(v) = field.show(ui).edit.events.landed() { RUN; }",
            "if let Some(v) = field.show(ui).edit.value() { RUN; }",
            "if let Some(v) = field.show(ui).value().copied().flatten() { RUN; }",
            "if wide && let Some(v) = field.show(ui).value() { RUN; }",
            "if field.show(ui).value().is_some() { RUN; }",
            "for v in field.show(ui).value() { RUN; }",
            "match field.show(ui).value() { Some(v) => RUN, None => {} }",
            "field.show(ui).value().map(|v| RUN);",
            "app.run(\"stroke.set\", json!({ \"width\": field.show(ui).value() })).ok();",
            "if let Some(v) = field.show(ui).value() { crate::menus::invoke(app, \"stroke.set\", json!({ \"width\": v })); }",
            "if let Some(v) = field.show(ui).value() { app.session.execute(\"stroke.set\", &json!({ \"width\": v })).ok(); }",
            // The arrow keys and the wheel go through the entries of a menu.
            "if let Some(v) = Select::new(tl!(\"Cap\"), Bind::given(cap), &caps).show(ui).events.landed() { RUN; }",
            "labeled(ui, tl!(\"Width\"), |ui| { if let Some(v) = field.show(ui).value() { RUN; } });",
        ] {
            assert_reported(code);
        }
    }

    #[test]
    fn a_value_is_followed_through_locals() {
        for code in [
            "let Some(v) = field.show(ui).value() else { return };\n    RUN;",
            "let edit = field.show(ui).edit;\n    if let Some(v) = edit.value() { RUN; }",
            "let out = field.show(ui);\n    let edit = out;\n    if let Some(v) = edit.value() { RUN; }",
            "let landed = field.show(ui).edit.events.landed().copied();\n    if let Some(v) = landed { RUN; }",
            "let v = match field.show(ui).value() { Some(v) => *v, None => return };\n    RUN;",
            "let v = if wide { field.show(ui).value() } else { None };\n    if v.is_some() { RUN; }",
            "let v = match kind { Kind::Width => field.show(ui).value(), Kind::Gap => None };\n    if v.is_some() { RUN; }",
            "let mut wanted = None;\n    if let Some(v) = field.show(ui).value() { wanted = Some(v); }\n    if let Some(v) = wanted { RUN; }",
            "let mut wanted = None;\n    row(ui, |ui, _| { wanted = field.show(ui).value(); });\n    if let Some(v) = wanted { RUN; }",
            "let mut wanted = None;\n    row(ui, |ui, _| wanted = field.show(ui).value());\n    if let Some(v) = wanted { RUN; }",
            "let wanted = row(ui, |ui, _| field.show(ui).value());\n    if let Some(v) = wanted { RUN; }",
            "let wanted = row(ui, |ui, _| {\n        ui.space();\n        field.show(ui).value()\n    });\n    if let Some(v) = wanted { RUN; }",
            "let mut v = field.show(ui).value(); v = normalize(v); if clicked { RUN; }",
            "let mut v = field.show(ui).value(); if reset { v = 1.0; } if clicked { RUN; }",
            "let mut v = field.show(ui).value(); for _ in items { v = 1.0; } if clicked { RUN; }",
            "let mut v = field.show(ui).value(); let reset = || { v = 1.0; }; if clicked { RUN; }",
            "let mut v = field.show(ui).value(); let reset = || v = 1.0; if clicked { RUN; }",
            "let mut v = field.show(ui).value(); if clicked { RUN; } v = 1.0;",
            "let mut v = field.show(ui).value(); let saved = v; v = 1.0; if let Some(v) = saved { RUN; }",
        ] {
            assert_reported(code);
        }
    }

    #[test]
    fn the_branch_that_runs_before_the_end_of_the_edit_is_reported() {
        for code in [
            "let edit = field.show(ui).edit; if !edit.ended() { if let Some(v) = edit.value() { RUN; } }",
            "let edit = field.show(ui).edit; if edit.events.committed().is_none() && let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit; if edit.phase() != Some(GesturePhase::Commit) { if let Some(v) = edit.value() { RUN; } }",
            "let edit = field.show(ui).edit; if edit.phase() == Some(GesturePhase::Update) { if let Some(v) = edit.value() { RUN; } }",
            "let edit = field.show(ui).edit; if edit.phase() != Some(GesturePhase::Update) { return; } if let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit; if matches!(edit.phase(), Some(GesturePhase::Commit | GesturePhase::Begin)) {\n    \
             if let Some(v) = edit.value() { RUN; }\n}",
            "let edit = field.show(ui).edit; if matches!(edit.events.ended().and(edit.phase()), Some(GesturePhase::Update)) {\n    \
             if let Some(v) = edit.value() { RUN; }\n}",
            "let edit = field.show(ui).edit; if matches!(edit.phase(), Some(GesturePhase::Commit) | _) { if let Some(v) = edit.value() { RUN; } }",
            "let edit = field.show(ui).edit; if edit.ended() {} else if let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit; if edit.events.committed().is_some() {} else { if let Some(v) = edit.value() { RUN; } }",
            "let edit = field.show(ui).edit; if edit.events.committed().is_some() && edit.value().is_none() {} else { RUN; }",
            "let edit = field.show(ui).edit; if edit.ended() { return; } if let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit; if edit.events.committed().is_some() || live { if let Some(v) = edit.value() { RUN; } }",
            "let edit = field.show(ui).edit; if let Some(v) = edit.events.committed().or(edit.events.landed()) { RUN; }",
            "let edit = field.show(ui).edit; if (edit.ended() || live) && let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit; if !edit.ended() && other { return; } if let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit; if !edit.ended() && other {} else { if let Some(v) = edit.value() { RUN; } }",
            "let edit = field.show(ui).edit;\n    if let Some(v) = edit.value() { set(app, v, edit.events.committed().is_some() || live); }\n}\n\n\
             fn set(app: &mut App, v: f64, done: bool) {\n    if done { RUN; }",
            "let edit = field.show(ui).edit; if edit.ended() && edit.value().is_none() {} else {\n    \
             if edit.ended() || live { run(app, \"stroke.set\", json!({})); }\n}",
            // A comparison with a literal.
            "let edit = field.show(ui).edit; if edit.ended() == false { if let Some(v) = edit.value() { RUN; } }",
            "let edit = field.show(ui).edit; if edit.ended() != true { if let Some(v) = edit.value() { RUN; } }",
            "let edit = field.show(ui).edit; if false == edit.ended() && let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit; if !edit.ended() != false { if let Some(v) = edit.value() { RUN; } }",
            // The name of a parameter or a local is no end test.
            "let edit = field.show(ui).edit;\n    if let Some(v) = edit.value() { set(app, v, true); }\n}\n\n\
             fn set(app: &mut App, v: f64, committed: bool) {\n    if committed { RUN; }",
            "let edit = field.show(ui).edit; let committed = live; if committed && let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit; let ended = !edit.ended(); if ended { if let Some(v) = edit.value() { RUN; } }",
            "let edit = field.show(ui).edit; let done = edit.events.committed().is_none(); if done && let Some(v) = edit.value() { RUN; }",
        ] {
            assert_reported(code);
        }
    }

    #[test]
    fn a_value_is_followed_through_the_functions_and_closures_of_the_file() {
        for code in [
            "let read = |ui: &mut Ui| field.show(ui).value();\n    if let Some(v) = read(ui) { RUN; }",
            "let set = |app: &mut App, v: f64| RUN;\n    if let Some(v) = field.show(ui).value() { set(app, v); }",
            "if let Some(v) = field.show(ui).value() { set(app, v); }\n}\n\nfn set(app: &mut App, v: f64) {\n    send(app, v);\n}\n\n\
             fn send(app: &mut App, v: f64) {\n    RUN;",
            "if let Some(v) = gap(ui) { RUN; }\n}\n\nfn gap(ui: &mut Ui) -> Option<f64> {\n    \
             NumberField::new(tl!(\"Gap\"), Bind::given(None)).show(ui).value()",
            "set(app, field.show(ui).value());\n}\n\nfn set(app: &mut App, v: Option<f64>) {\n    if v.is_some() { RUN; }",
            // Another function can run the closure for each value.
            "if let Some(v) = field.show(ui).value() { let set = |app: &mut App, v: f64| RUN; set(app, v); }",
            "if let Some(v) = field.show(ui).value() { let set = |app: &mut App| RUN; later(app, set); }",
            "let edit = field.show(ui).edit;\n    if let Some(v) = edit.value() {\n        let set = |app: &mut App, v: f64| RUN;\n        \
             apply_scoped_number(app, &edit.events, set);\n        set(app, v);\n    }",
            "if let Some(v) = field.show(ui).value() { fn set(app: &mut App, v: f64) { RUN; } set(app, v); }",
        ] {
            assert_reported(code);
        }
    }

    #[test]
    fn an_edit_with_one_undo_step_is_not_reported() {
        for code in [
            // The edit is applied as a gesture.
            "let edit = field.show(ui).edit;\n    if edit.value().is_some() { apply_scoped_number(app, &edit.events, |app, v| RUN); }",
            "let edit = field.show(ui).edit;\n    if let Some(v) = edit.value() {\n        let apply = |app: &mut App, v: f64| RUN;\n        \
             apply_scoped_number(app, &edit.events, apply);\n    }",
            "let edit = field.show(ui).edit;\n    if let Some(v) = edit.value() {\n        let apply = |app: &mut App| RUN;\n        \
             apply_scoped_number(app, &edit.events, apply);\n    }",
            "let edit = field.show(ui).edit;\n    if let Some(v) = edit.value() {\n        let set = |app: &mut App, v: f64| RUN;\n        \
             let apply = |app: &mut App, v: f64| set(app, v);\n        apply_scoped_number(app, &edit.events, apply);\n    }",
            "let edit = field.show(ui).edit;\n    if let Some(v) = edit.value() {\n        fn apply(app: &mut App, v: f64) { RUN; }\n        \
             apply_scoped_number(app, &edit.events, apply);\n    }",
            // One value for each click.
            "if let Some(v) = Checkbox::new(Bind::given(on)).show(ui).value() { RUN; }",
            "let link = link_toggle(tl!(\"Link\"), Bind::given(on));\n    let out = link.show(ui);\n    if let Some(v) = out.value() { RUN; }",
            "let mut link = ToggleButton::new(tl!(\"Link\"), Bind::given(on));\n    link = link.tooltip(tip);\n    \
             if let Some(v) = link.show(ui).value() { RUN; }",
            // The command runs at the end of the edit.
            "let edit = field.show(ui).edit;\n    if edit.events.committed().is_some() && let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit; if let Some(v) = edit.value().filter(|_| edit.events.committed().map_or(false, |_| true)) { RUN; }",
            "let edit = field.show(ui).edit;\n    if edit.events.ended().is_some() {\n        if let Some(v) = edit.value() { RUN; }\n    }",
            "let edit = field.show(ui).edit;\n    let Some(v) = edit.value() else { return };\n    if edit.events.committed().is_some() { RUN; }",
            "let edit = field.show(ui).edit; if !edit.ended() {} else { if let Some(v) = edit.value() { RUN; } }",
            "let edit = field.show(ui).edit; if edit.events.committed().is_none() {} else { if let Some(v) = edit.value() { RUN; } }",
            "let edit = field.show(ui).edit; if edit.phase() != Some(GesturePhase::Commit) {} else { if let Some(v) = edit.value() { RUN; } }",
            "let edit = field.show(ui).edit; if Some(GesturePhase::Commit) != edit.phase() { return; } if let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit; if !edit.ended() { return; } if let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit; if !edit.ended() || other { return; } if let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit; if ready && edit.ended() && let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit; if !(live || !edit.ended()) && let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit; if matches!(edit.phase(), Some(GesturePhase::Commit) | None) {\n    \
             if let Some(v) = edit.value() { RUN; }\n}",
            "let edit = field.show(ui).edit; if edit.events.committed().is_none() { return; } if let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit; if !matches!(edit.phase(), Some(GesturePhase::Commit) | None) { return; }\n    \
             if let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit; let Some(x) = edit.committed() else { return }; if let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit;\n    if let Some(v) = edit.value() { set(app, v, edit.events.committed().is_some()); }\n}\n\n\
             fn set(app: &mut App, v: f64, done: bool) {\n    if done { RUN; }",
            "let edit = field.show(ui).edit; if edit.ended() != false { if let Some(v) = edit.value() { RUN; } }",
            "let edit = field.show(ui).edit; if edit.ended() == true && let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit; if true == edit.ended() { if let Some(v) = edit.value() { RUN; } }",
            "let edit = field.show(ui).edit; if edit.ended() == false { return; } if let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit;\n    if let Some(v) = edit.value() { set(app, v, edit.events.committed().is_some()); }\n}\n\n\
             fn set(app: &mut App, v: f64, committed: bool) {\n    if committed { RUN; }",
            "let edit = field.show(ui).edit; let committed = edit.events.committed(); if committed.is_some() && let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit; let done = edit.ended(); if done && let Some(v) = edit.value() { RUN; }",
            "let edit = field.show(ui).edit; let ended = !edit.ended(); if !ended { if let Some(v) = edit.value() { RUN; } }",
            "let edit = field.show(ui).edit; let ended = matches!(edit.phase(), Some(GesturePhase::Commit) | None);\n    \
             if let Some(v) = edit.value().filter(|_| ended) { RUN; }",
            // These commands record no undo step.
            "if let Some(v) = field.show(ui).value() { run(app, \"tool.setOption\", json!({ \"gap\": v })); }",
            "if let Some(v) = field.show(ui).value() { run(app, \"prefs.set\", json!({ \"value\": v })); }",
            "if let Some(v) = field.show(ui).value() { run(app, \"magicWand.set\", json!({ \"tolerance\": v })); }",
        ] {
            assert_eq!(hits_in(PANEL, &panel(code)), [], "{code}");
        }
    }

    #[test]
    fn a_command_that_runs_without_the_value_is_not_reported() {
        for code in [
            "if let Some(v) = field.show(ui).value() { app.ui.width = v; }\n    RUN;",
            "if let Some(v) = field.show(ui).value() { preview(v); } else if ui.button(\"Reset\").clicked() {\n    \
             run(app, \"stroke.set\", json!({}));\n}",
            "if let Some(v) = field.show(ui).value() { preview(v); } else {\n    \
             if clicked { run(app, \"stroke.set\", json!({})); }\n}",
            "let edit = field.show(ui).edit; if (edit.ended() || live) && let Some(v) = edit.value() { preview(v); } else {\n    \
             if clicked { run(app, \"stroke.set\", json!({})); }\n}",
            // The name gets another value.
            "let v = field.show(ui).value();\n    app.ui.width = v;\n    let v = 1.0;\n    RUN;",
            "let mut v = field.show(ui).value(); preview(v); v = 1.0; if clicked { RUN; }",
            "let mut v = None; v = field.show(ui).value(); preview(v); v = 1.0; if clicked { RUN; }",
            "let mut v = None; if hover { v = field.show(ui).value(); preview(v); v = None; if clicked { RUN; } }",
            "let mut done = field.show(ui).value().is_some();\n    app.ui.done = done;\n    done = run(app, \"stroke.set\", json!({}));",
            "let wide = match kind { Kind::Width => field.show(ui).value(), Kind::Gap => { RUN; None } };\n    app.ui.width = wide;",
            "let wide = field.show(ui).value().map_or(0.0, |v| if v > 1.0 { v } else { 1.0 });\n    app.ui.width = wide;\n    RUN;",
            // No edit gives this value.
            "if let Some(v) = cell.value() { RUN; }",
        ] {
            assert_eq!(hits_in(PANEL, &panel(code)), [], "{code}");
        }
    }

    #[test]
    fn dialogs_other_crates_and_tests_are_not_read() {
        let src = panel("if let Some(v) = field.show(ui).value() { RUN; }");
        assert_eq!(hits_in(PANEL, &src).len(), 1);
        for path in ["crates/ui-egui/src/dialogs/fold.rs", "crates/ui-egui/src/prefs_dialog/rows.rs", "crates/ui-dialogs/src/fold.rs"] {
            assert_eq!(hits_in(path, &src), [], "{path}");
        }
        assert_eq!(hits_in(PANEL, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
    }

    #[test]
    fn the_hit_names_the_command_and_takes_a_reason() {
        // The value is read in the second line of its statement.
        let src = panel("if let (Some(v), Some(style)) =\n        (field.show(ui).value(), style) { RUN; }");
        let hits = hits_in(PANEL, &src);
        assert_eq!(hits.iter().map(|hit| (hit.first, hit.line)).collect::<Vec<_>>(), [(3, 4)]);
        assert!(counts_unchanged(&hits[0]), "a function on another line can lose its gesture");
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("unscoped-field") && failed.contains("`stroke.set`") && failed.contains("apply_scoped_number"), "{failed}");
        let allowed = src.replace("    if let", "    // test-lint: allow unscoped-field it records no step\n    if let");
        assert_ne!(src, allowed);
        assert_eq!(hits_in(PANEL, &allowed), []);
    }
}
