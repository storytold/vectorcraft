//! The `unseen-move` rule: a move that a test checks only against the object after it.
//!
//! ```ignore
//! s.execute("perspective.move", &json!({"ids": [id.0], "from": [500, 380], "to": [505, 380]})).unwrap();
//! assert_same_box(box_on_plane(&s, id), grid(&s).map(bounds(&s, id)), "moved");
//! ```
//!
//! Both sides are read after the command, so they agree as well when it moves nothing.
//!
//! The rule reports a command of [`MOVES`] that is the last change of the session in the test, when every
//! check after it compares two reads of one object, in the session as it is then. A check that an object
//! which the command before put on a perspective plane is still on it
//! (`assert_eq!(attached(&s, id), Some((Plane::Right, 0.0)))`) can stand beside them.
//!
//! One check with anything else in it is enough to leave the test alone: a value from before the command, a
//! number, a constant, a text, a calculation, a comparison, a name that a loop or a parameter gives, or an
//! assertion that the rule cannot read. So is a check of one moved object against another one, or of one part
//! of an object against another one, which had to move to agree.

use std::collections::BTreeSet;

use super::double_borrow::has_left;
use super::flow::{
    Callable, Source, Span, arguments, binding, callables, called, destructured, holder, locals, path_start, place_end, receiver, unborrowed,
    whole_call,
};
use super::{
    File, Hit, Rule, angle_end, annotation_start, calls_at, closure_body_start, contains, enclosing_open, is_assert_macro, is_assignment, is_ident,
    let_pattern_end, macro_calls, matching, norm, skip_ws, split_args, statement_end, words,
};

/// The commands that move whole objects. After one that moves an anchor or changes a size, two parts of an
/// object can agree that did not before.
const MOVES: &[&str] = &["object.move", "perspective.move"];

/// The words in the name of a field or a function that measures one part of an object.
const MEASURES: &[&str] = &[
    "bottom", "center", "corner", "end", "first", "height", "last", "left", "mask", "max", "middle", "min", "origin", "right", "start", "top",
    "width", "x", "x0", "x1", "y", "y0", "y1",
];

/// Methods that give what they are called on, a part of it, or its place on a plane. Any other one can
/// calculate a number: `left(&s, id).abs()` agrees with `left(&s, id)` only for some places.
const READS: &[&str] = &[
    "as_deref",
    "as_ref",
    "as_slice",
    "borrow",
    "bounds",
    "center",
    "clone",
    "cloned",
    "copied",
    "doc",
    "expect",
    "first",
    "geometric_bounds",
    "get",
    "height",
    "homography",
    "inverse",
    "iter",
    "last",
    "map",
    "map_rect_bbox",
    "max",
    "min",
    "node",
    "origin",
    "plane_bounds",
    "to_owned",
    "to_vec",
    "unwrap",
    "visual_bounds",
    "width",
];

/// How many locals and closures a value is followed through.
const STEPS: usize = 6;

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b"execute") || !MOVES.iter().any(|id| contains(file.src, format!("\"{id}\"").as_bytes())) {
        return vec![];
    }
    let all = callables(m);
    let mut hits = vec![];
    for t in &file.tests {
        // The last one: a command after it changes the session.
        let Some((at, ..)) = calls_at(m, t.open, t.close).into_iter().rfind(|(_, name, method)| *method && name == "execute") else { continue };
        let Some(test) = After::of(file, &all, at, t.close) else { continue };
        if test.compares_reads() != Some(true) {
            continue;
        }
        let note = format!("checks {} only by comparing what the test reads after it, which also agrees when nothing moves", test.command);
        let mut hit = file.hit(at, Rule::UnseenMove, &t.name, note);
        // A check that a change takes away after it can be the one that saw the move.
        hit.gates.extend(file.lines.of(at)..=file.lines.of(t.close));
        hits.push(hit);
    }
    hits
}

/// The test after a command that moves something.
struct After<'a> {
    file: &'a File<'a>,
    all: &'a [Callable],
    command: &'a str,
    /// The local that holds the session.
    session: String,
    /// From the end of the command's statement to the end of the test.
    rest: Span,
    /// The `perspective.attach` that is the command right before, when the move names no plane.
    attached: Option<Span>,
}

/// What a side of a check is made of, when it is read after the command.
#[derive(Default)]
struct Read {
    session: bool,
    /// The names of the objects, each with where the name got its value (0 when nothing in the test gives it one).
    of: BTreeSet<(String, usize)>,
    /// The fields and functions that measure one part of an object: `x0`, `top_edge`.
    measures: BTreeSet<String>,
}

impl<'a> After<'a> {
    fn of(file: &'a File, all: &'a [Callable], at: usize, close: usize) -> Option<After<'a>> {
        let m = &file.m;
        let args = arguments(m, at);
        let &(from, to) = args.first()?;
        let id = std::str::from_utf8(&file.src[from..to]).ok()?.trim().strip_prefix('"')?.strip_suffix('"')?;
        let command = *MOVES.iter().find(|own| **own == id)?;
        let (from, to) = receiver(m, at);
        let session = std::str::from_utf8(&m[from..to]).ok().filter(|name| !name.is_empty() && name.bytes().all(is_ident))?.to_owned();
        let end = own_statement(m, at, close)?;
        // A closure can run it more than once.
        let own = holder(all, at).filter(|&own| all[own].scope.is_none())?;
        // Without `"ids"` it moves the selection, which can be a part of a path.
        let &(from, to) = args.get(1)?;
        // The mask keeps the quotes of a literal, and nothing of a comment.
        let ids = |at: usize| m[at] == b'"' && file.src[at..to].starts_with(b"\"ids\"") && m.get(skip_ws(m, at + "\"ids\"".len())) == Some(&b':');
        if !(from..to).any(ids) {
            return None;
        }
        let run = calls_at(m, all[own].body.0, at).into_iter().rfind(|(_, name, method)| *method && name == "execute");
        let attached = run.and_then(|(run, ..)| Some((run, own_statement(m, run, at)?))).filter(|&(run, end)| {
            let named = arguments(m, run).first().is_some_and(|&(from, to)| file.src[from..to].trim_ascii() == b"\"perspective.attach\"");
            let (start, stop) = receiver(m, run);
            // In the block of the move, so that it runs whenever the move does, and with nothing between
            // the two that can release the object.
            let before = m[start..stop] == *session.as_bytes()
                && enclosing_open(m, run) == enclosing_open(m, at)
                && words(m, session.as_bytes(), end, receiver(m, at).0).is_empty();
            named && before && ![&b"\"plane\""[..], b"\"perpendicular\""].iter().any(|key| contains(&file.src[from..to], key))
        });
        let test = After { file, all, command, session, rest: (end, close), attached };
        test.unchanged().then_some(test)
    }

    /// Whether the rest of the test only reads the session: through `&s` and `s.doc()`.
    fn unchanged(&self) -> bool {
        let m = &self.file.m;
        words(m, self.session.as_bytes(), self.rest.0, self.rest.1).into_iter().all(|at| {
            let head = m[..at].trim_ascii_end();
            let next = &m[skip_ws(m, at + self.session.len())..];
            let read = next.starts_with(b".") && {
                let name = skip_ws(m, skip_ws(m, at + self.session.len()) + 1);
                m[name..].starts_with(b"doc") && m.get(name + 3).is_some_and(|&c| !is_ident(c))
            };
            read || head.ends_with(b"&") && !next.starts_with(b".")
        })
    }

    /// Whether a check after the command compares two reads. `None` when one of the checks can see the move.
    fn compares_reads(&self) -> Option<bool> {
        let m = &self.file.m;
        let (from, to) = self.rest;
        let mut compared = false;
        // `if bounds(&s, id) == was { return Err(…); }`
        if [&b"return"[..], b"Err"].iter().any(|word| !words(m, word, from, to).is_empty()) {
            return None;
        }
        // `let _ = check(was, bounds(&s, id)).unwrap();`
        for at in words(m, b"let", from, to) {
            let equals = let_pattern_end(m, at + "let".len());
            if m.get(equals) != Some(&b'=') || norm(&m[at + "let".len()..equals]) == "_" {
                return None;
            }
            self.read((equals + 1, statement_end(m, equals)))?;
        }
        for call in macro_calls(m, from, to) {
            let name = call.name.as_str();
            if matches!(name, "panic" | "unreachable" | "todo" | "unimplemented") {
                return None;
            }
            if !is_assert_macro(name) {
                continue;
            }
            compared |= match call.args.as_slice() {
                [left, right, ..] if name.ends_with("_eq") => self.compares(&[*left, *right])?,
                // `assert!(same_box(got, want), "moved")`
                [condition, ..] if name.ends_with("assert") => self.compares(&self.sides(whole_call(m, *condition)?.0))?,
                _ => return None,
            };
        }
        for (at, name, method) in calls_at(m, from, to) {
            let start = if method { receiver(m, at).0 } else { path_start(m, at) };
            if name.ends_with('!') || !starts_statement(m, start) || !method && name == "drop" {
                continue;
            }
            // A statement of its own can check what it gets.
            if method {
                return None;
            }
            compared |= self.compares(&self.sides(at))?;
        }
        Some(compared)
    }

    /// The arguments of a function that compares, without the text of its message at the end.
    fn sides(&self, at: usize) -> Vec<Span> {
        let m = &self.file.m;
        let name = String::from_utf8_lossy(&m[at..at + m[at..].iter().take_while(|&&c| is_ident(c)).count()]).into_owned();
        let own = called(self.file, self.all, &name, at);
        let texts: Vec<bool> = own.first().map_or(vec![], |&own| {
            let Callable { span, body, scope, .. } = &self.all[own];
            let after = skip_ws(m, skip_ws(m, span.0 + "fn".len()) + name.len());
            let list = if m.get(after) == Some(&b'<') { skip_ws(m, angle_end(m, after)) } else { after };
            let types = matching(m, list).filter(|&close| scope.is_none() && close < body.0).map(|close| split_args(m, list + 1, close));
            // `&str` and `&'static str`, not `stride: f64`.
            let is_text = |(from, to): Span| {
                let kind = m[annotation_start(m, from, to)..to].trim_ascii_end();
                kind.strip_suffix(b"str").is_some_and(|head| {
                    let borrow = head.strip_prefix(b":").map_or(head, <[u8]>::trim_ascii_start);
                    borrow.starts_with(b"&") && !borrow.last().copied().is_some_and(is_ident) && !borrow.iter().any(|c| b"<([".contains(c))
                })
            };
            types.unwrap_or_default().into_iter().map(is_text).collect()
        });
        let mut sides = arguments(m, at);
        let message = sides.last().is_some_and(|&(from, to)| {
            let text = norm(&m[from..to]);
            let text = text.trim_start_matches('&');
            text.starts_with('"') || text.starts_with("format!") || texts.get(sides.len() - 1) == Some(&true)
        });
        if message {
            sides.pop();
        }
        sides
    }

    /// Whether the check compares two reads that agree when nothing moves. `Some(false)` for a check that the
    /// object is still attached to its plane, and `None` for a check that can see the move.
    fn compares(&self, sides: &[Span]) -> Option<bool> {
        let &[left, right] = sides else { return None };
        if self.still_attached(left, right) || self.still_attached(right, left) {
            return Some(false);
        }
        // `(got.x0, got.y0)` and `(want.y0, want.x0)`: the entries at the same place belong together.
        let m = &self.file.m;
        if let (Some(left), Some(right)) = (entries(m, left), entries(m, right)) {
            let same = |(&left, &right): (&Span, &Span)| self.compares(&[left, right]) == Some(true);
            return (left.len() == right.len() && left.iter().zip(&right).all(same)).then_some(true);
        }
        // `anchors(&s, id)[0]` and `anchors(&s, id)[1]`: the command can bring one to the other.
        let parts = (self.part(left, 0), self.part(right, 0));
        if !parts.0.is_empty() && !parts.1.is_empty() && parts.0 != parts.1 {
            return None;
        }
        let (left, right) = (self.read(left)?, self.read(right)?);
        let measures = left.measures.is_empty() || right.measures.is_empty() || left.measures == right.measures;
        (left.session && right.session && measures && left.of.len() == 1 && left.of == right.of).then_some(true)
    }

    /// Whether `plane` is where the command before the move put the object that `read` reads:
    /// `Some((Plane::Right, 0.0))` after a `perspective.attach` with `"plane": "right"`.
    fn still_attached(&self, read: Span, plane: Span) -> bool {
        let m = &self.file.m;
        let text = norm(&m[plane.0..plane.1]);
        let Some(plane) = text.strip_prefix("Some((Plane::").and_then(|plane| plane.strip_suffix(",0.0))")) else { return false };
        self.attached.zip(self.read(read)).is_some_and(|((from, to), read)| {
            read.session
                && !read.of.is_empty()
                && contains(&self.file.src[from..to], format!("\"{}\"", plane.to_lowercase()).as_bytes())
                && read.of.iter().all(|(name, set)| {
                    // `id = target;` after the attach makes the read one of another object.
                    let local = &name[..name.bytes().take_while(|&c| is_ident(c)).count()];
                    !words(m, name.as_bytes(), from, to).is_empty() && *set <= from && set_again(m, local, (to, self.rest.0)).is_none()
                })
        })
    }

    /// Which part of what it reads the expression takes: `.x0`, `.width()`, `[1]`, or the name that a pattern
    /// gives it.
    fn part(&self, span: Span, steps: usize) -> String {
        let m = &self.file.m;
        let (from, mut end) = unborrowed(m, span);
        let mut part = String::new();
        loop {
            let text = m[from..end].trim_ascii_end();
            end = from + text.len();
            let name = text.strip_suffix(b"()").unwrap_or(text);
            let cut = if text.ends_with(b"]") {
                text.iter().rposition(|&c| c == b'[')
            } else {
                name.iter().rposition(|&c| !is_ident(c)).filter(|&dot| name[dot] == b'.')
            };
            let Some(cut) = cut else { break };
            let step = norm(&text[cut..]);
            if !matches!(step.as_str(), ".unwrap()" | ".clone()") {
                part.insert_str(0, &step);
            }
            end = from + cut;
        }
        let name = String::from_utf8_lossy(&m[from..end]).into_owned();
        if name.is_empty() || !name.bytes().all(is_ident) || steps > STEPS {
            return part;
        }
        match binding(m, self.all, &name, from) {
            Some((_, Some(Source::Let(value)))) => self.part(value, steps + 1) + &part,
            Some((_, None)) => format!("{name}{part}"),
            _ => part,
        }
    }

    fn read(&self, span: Span) -> Option<Read> {
        let mut read = Read::default();
        self.follow(span, &self.session, 0, &mut read).then_some(read)
    }

    /// Adds what the expression reads. `false` for one that holds something else than the session as it is
    /// after the command. `session` is its name there: a parameter in the body of a closure.
    fn follow(&self, (from, to): Span, session: &str, steps: usize, read: &mut Read) -> bool {
        let m = &self.file.m;
        // `-right(&s, id)` is a place that the object has to come to, and `x0 < y0` holds for some places only.
        let other = |c: &u8| matches!(c, b'"' | b'\'' | b'|' | b'+' | b'-' | b'*' | b'/' | b'%' | b'^' | b'!' | b'<' | b'>');
        if steps > STEPS || m[from..to].iter().any(other) || self.holds_value((from, to)) || combines(m, (from, to)) {
            return false;
        }
        let names = m[from..to].split(|&c| !is_ident(c)).map(|name| String::from_utf8_lossy(name).into_owned());
        read.measures.extend(names.filter(|name| name.split('_').any(|word| MEASURES.contains(&word))));
        for (at, name) in locals(m, (from, to)) {
            if name == session {
                read.session = true;
            } else if is_object(m, at, from, session) {
                // `ids[0]` and `ids[1]`, `pair.0` and `pair.1`: two objects.
                let end = place_end(m, at + name.len()).min(to);
                let bound = binding(m, self.all, &name, at);
                // The parameter of a closure is what the call gives it, which is read there.
                let given = bound.is_some_and(|(_, source)| matches!(source, Some(Source::Param(own, _)) if self.all[own].scope.is_some()));
                if !given || end != at + name.len() {
                    // `id = target;` between two reads makes them reads of two objects.
                    let set = set_again(m, &name, (self.rest.0, at)).max(bound.map(|(bound, _)| bound));
                    read.of.insert((norm(&m[at..end]), set.unwrap_or(0)));
                }
            } else {
                let bound =
                    binding(m, self.all, &name, at).map(|(bound, _)| bound).filter(|&bound| bound > self.rest.0 && m[bound..].starts_with(b"let"));
                let Some(bound) = bound else { return false };
                let equals = let_pattern_end(m, bound + "let".len());
                let end = statement_end(m, equals);
                let again = set_again(m, &name, (end, at)).is_some();
                if m.get(equals) != Some(&b'=') || again || !self.follow((equals + 1, end), session, steps + 1, read) {
                    return false;
                }
            }
        }
        calls_at(m, from, to).into_iter().all(|(at, name, method)| {
            let args = arguments(m, at);
            if method {
                return READS.contains(&name.as_str())
                    && match name.as_str() {
                        // `bounds.min()` is a corner, and `x.min(y)` a calculation.
                        "min" | "max" => args.is_empty(),
                        // `plane.map(bounds(&s, id))` places what it reads, and `x.map(f64::exp2)` calculates.
                        "map" => args.iter().all(|&arg| !locals(m, arg).is_empty()),
                        _ => true,
                    };
            }
            // What `want()` gives does not come from the session, and `f64::round(x)` is a calculation.
            if name.ends_with('!') || !args.iter().any(|&arg| starts_with_session(m, arg, session)) {
                return false;
            }
            let closure = called(self.file, self.all, &name, at).into_iter().map(|own| &self.all[own]).find(|own| own.scope.is_some());
            closure.is_none_or(|closure| {
                let (open, close) = closure.body;
                let is_session = |&(from, to): &Span| norm(&m[from..to]).trim_start_matches('&') == session;
                let Some(given) = args.iter().position(is_session).and_then(|i| closure.params.get(i)) else { return false };
                self.follow((closure_body_start(m, open, close + 1), close + 1), given, steps + 1, read)
            })
        })
    }

    /// Whether the expression holds a number, a truth value or a constant. An index is none.
    fn holds_value(&self, (from, to): Span) -> bool {
        let m = &self.file.m;
        (from..to).filter(|&at| is_ident(m[at]) && !m[..at].last().copied().is_some_and(is_ident)).any(|at| {
            let word = &m[at..at + m[at..to].iter().take_while(|&&c| is_ident(c)).count()];
            let head = m[..at].trim_ascii_end();
            if word[0].is_ascii_digit() {
                let index = head.strip_suffix(b"[").and_then(|list| list.last()).is_some_and(|&c| is_ident(c) || matches!(c, b')' | b']'));
                return !index && !head.ends_with(b".");
            }
            let constant = word.len() > 1 && word[0].is_ascii_uppercase() && !word.iter().any(u8::is_ascii_lowercase);
            constant || matches!(word, b"true" | b"false")
        })
    }
}

/// The end of the statement of the `execute` at `at`, when it is one of its own that has to succeed: nothing
/// checks its answer or expects a refusal.
fn own_statement(m: &[u8], at: usize, close: usize) -> Option<usize> {
    let after = matching(m, skip_ws(m, at + "execute".len()))? + 1;
    let end = statement_end(&m[..close], after);
    let answer = norm(&m[after..end]);
    (starts_statement(m, receiver(m, at).0) && (answer == ".unwrap()" || answer.starts_with(".expect("))).then_some(end)
}

/// Where the local `name` or a part of it last gets another value in `m[from..to]`: `got.x0 += 1.0;`,
/// `ids[0] = target;`, `(id, other) = (other, id);` and `&mut got`. A `let` of the name makes another local.
fn set_again(m: &[u8], name: &str, (from, to): Span) -> Option<usize> {
    words(m, name.as_bytes(), from, to).into_iter().rfind(|&own| {
        let head = m[..own].trim_ascii_end();
        let mutable = head.strip_suffix(b"mut").map(<[u8]>::trim_ascii_end);
        if mutable.is_some_and(|head| head.ends_with(b"&")) {
            return true;
        }
        if mutable.unwrap_or(head).ends_with(b"let") || head.ends_with(b".") {
            return false;
        }
        let end = place_end(m, own + name.len());
        let next = skip_ws(m, end);
        is_assignment(m, next)
            || m.get(next + 1) == Some(&b'=') && matches!(m[next], b'+' | b'-' | b'*' | b'/')
            || destructured(m, (own, end)).is_some()
    })
}

/// The entries of a tuple or an array of two or more.
fn entries(m: &[u8], span: Span) -> Option<Vec<Span>> {
    let (from, to) = unborrowed(m, span);
    let close = matching(m, from).filter(|&close| matches!(m[from], b'(' | b'[') && close + 1 == to)?;
    let args = split_args(m, from + 1, close);
    match args.as_slice() {
        [] => None,
        // `((x, y))`
        [one] => entries(m, *one).filter(|_| m[from] == b'('),
        _ => Some(args),
    }
}

/// Whether the expression puts more than one value together, in an order that the rule does not follow: a tuple
/// or an array of two or more, a struct, `a == b` or `a && b`.
fn combines(m: &[u8], (from, to): Span) -> bool {
    (from..to).any(|at| {
        let head = m[from..at].trim_ascii_end();
        match m[at] {
            // `Point { x, y }`, not the block of a closure.
            b'{' => head.last().copied().is_some_and(is_ident),
            b'(' | b'[' if !has_left(m, at) => matching(m, at).is_some_and(|close| split_args(m, at + 1, close).len() > 1),
            b'=' => m.get(at + 1) == Some(&b'='),
            b'&' => has_left(m, at),
            _ => false,
        }
    })
}

/// Whether what is at `at` starts a statement.
fn starts_statement(m: &[u8], at: usize) -> bool {
    matches!(m[..at].trim_ascii_end().last(), Some(b';' | b'{' | b'}'))
}

/// Whether the expression is the session or goes on from it: `&s`, `&s.doc().unwrap().doc`.
fn starts_with_session(m: &[u8], span: Span, session: &str) -> bool {
    let (from, to) = unborrowed(m, span);
    m[from..to].strip_prefix(session.as_bytes()).is_some_and(|rest| !rest.first().copied().is_some_and(is_ident))
}

/// Whether the name at `at` tells a call which object of the session to read: an argument beside the session,
/// as in `bounds(&s, id)` and `grid.plane_bounds(&s.doc().unwrap().doc, &[id])`, or one of a method of it, as
/// in `s.doc().unwrap().doc.node(id)`. The expression starts at `from`.
fn is_object(m: &[u8], at: usize, from: usize, session: &str) -> bool {
    let starts = |span: Span| starts_with_session(m, span, session);
    let mut open = enclosing_open(m, at);
    while open.is_some_and(|open| m[open] == b'[') {
        open = open.and_then(|open| enclosing_open(m, open));
    }
    let Some((open, close)) = open.filter(|&open| open >= from && m[open] == b'(').and_then(|open| Some((open, matching(m, open)?))) else {
        return false;
    };
    let end = m[..open].trim_ascii_end().len();
    let name = end - m[..end].iter().rev().take_while(|&&c| is_ident(c)).count();
    let of_session = name < end && m[..name].trim_ascii_end().ends_with(b".") && starts(receiver(m, name));
    name < end && (of_session || split_args(m, open + 1, close).into_iter().any(starts))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use std::collections::BTreeSet;

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "unseen-move").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("{SAME}#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    const SAME: &str = "fn assert_same_box(got: Rect, want: Rect, what: &str) {\n    assert!((got.x0 - want.x0).abs() < 1e-6, \"{what}\");\n}\n";
    const MOVE: &str = "let was = bounds(&s, id);\ns.execute(\"object.move\", &json!({\"ids\": [id.0], \"dx\": 5, \"dy\": 0})).unwrap();\n";

    #[test]
    fn a_move_checked_against_the_object_after_it_is_reported() {
        for check in [
            "assert_eq!(bounds(&s, id), drawn(&s, id));",
            "assert_same_box(bounds(&s, id), drawn(&s, id), \"moved\");",
            "assert!(close(bounds(&s, id), drawn(&s, id)), \"moved\");",
            "let got = bounds(&s, id);\nassert_eq!(got, s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap());",
            "let g = grid(&s);\nlet (_, _, got) = g.plane_bounds(&s.doc().unwrap().doc, &[id]).unwrap();\n\
             assert_eq!(got, g.homography(Plane::Right).unwrap().map(bounds(&s, id)));",
            "assert_eq!(anchors(&s, id)[0], drawn(&s, id)[0]);",
            "assert_eq!(anchors(&s, id).as_slice(), drawn(&s, id).as_slice());",
            "let got = bounds(&s, id);\nlet x0 = got.x0;\nassert_eq!(x0, drawn(&s, id).x0);",
            "let id = moved(&s);\nassert_eq!(bounds(&s, id), drawn(&s, id));",
            "assert_eq!(bounds(&s, id), drawn(&s, id));\nid = target;",
            "assert_eq!((bounds(&s, id).x0, bounds(&s, id).y0), (drawn(&s, id).x0, drawn(&s, id).y0));",
            "assert_eq!([left(&s, id), top_edge(&s, id)], [left(&s, id), top_edge(&s, id)]);",
            "let got = bounds(&s, id);\nlist[id] = 1;\n(list[id], other) = (1, 2);\nassert_eq!(got, drawn(&s, id));",
        ] {
            assert_eq!(in_test(&format!("{MOVE}{check}")), 1, "{check}");
        }
        let read = format!("let read = |s: &Session, node: NodeId| bounds(s, node);\n{MOVE}assert_eq!(read(&s, id), drawn(&s, id));");
        assert_eq!(in_test(&read), 1, "a closure that takes the object");
        assert_eq!(in_test(&read.replace("drawn(&s, id)", "drawn(&s, target)")), 0, "a closure that takes another object");
        // One of the boxes comes from a closure.
        let envelope = "for (symbol, at) in [(\"Long\", (500.0, 380.0)), (\"Art\", (250.0, 60.0))] {\n\
             let own_box = |s: &Session| node(s, envelope).geometric_bounds().unwrap();\n\
             assert_same_box(own_box(&s), PLACED, symbol);\n\
             s.execute(\"perspective.attach\", &json!({\"ids\": [envelope.0], \"plane\": \"right\"})).unwrap();\n\
             s.execute(\"perspective.move\", &json!({\"ids\": [envelope.0], \"from\": [500, 380], \"to\": [505, 380]})).unwrap();\n\
             assert_eq!(attached(&s, envelope), Some((Plane::Right, 0.0)), \"{symbol}\");\n\
             let g = grid(&s);\n\
             let (_, _, got) = g.plane_bounds(&s.doc().unwrap().doc, &[envelope]).unwrap();\n\
             let hi = g.homography(Plane::Right).unwrap().inverse().unwrap();\n\
             assert_same_box(got, hi.map_rect_bbox(own_box(&s)).unwrap(), symbol);\n}";
        assert_eq!(in_test(envelope), 1);
        for (from, to) in [
            ("perspective.attach", "perspective.release"),
            ("s.execute(\"perspective.attach\"", "other.execute(\"perspective.attach\""),
            ("\"right\"})).unwrap()", "\"right\"})).unwrap_err()"),
            ("\"right\"})).unwrap();", "\"right\"})).unwrap();\nrelease(&mut s);"),
            ("\"from\"", "\"plane\": \"right\", \"from\""),
            ("\"from\"", "\"perpendicular\": true, \"from\""),
            ("[envelope.0], \"plane\"", "[other.0], \"plane\""),
            ("\"plane\": \"right\"", "\"plane\": \"left\""),
        ] {
            assert!(envelope.contains(from), "{from}");
            assert_eq!(in_test(&envelope.replace(from, to)), 0, "{to}: the move can attach it");
        }
        let attach = "s.execute(\"perspective.attach\", &json!({\"ids\": [envelope.0], \"plane\": \"right\"})).unwrap();";
        assert!(envelope.contains(attach));
        assert_eq!(in_test(&envelope.replace(attach, &format!("if at.0 > 300.0 {{\n{attach}\n}}"))), 0, "the attach can be skipped");
    }

    #[test]
    fn an_attached_object_is_the_one_that_the_name_held_at_the_attach() {
        let body = |attached: &str, moved: &str| {
            format!(
                "s.execute(\"perspective.attach\", &json!({{\"ids\": [id.0], \"plane\": \"right\"}})).unwrap();\n{attached}\
                 s.execute(\"perspective.move\", &json!({{\"ids\": [id.0], \"from\": [500, 380], \"to\": [505, 380]}})).unwrap();\n{moved}\
                 assert_eq!(attached(&s, id), Some((Plane::Right, 0.0)));\nassert_eq!(bounds(&s, id), drawn(&s, id));"
            )
        };
        assert_eq!(in_test(&body("", "")), 1);
        assert_eq!(in_test(&body("let other = target;\n", "")), 1, "another local");
        for set in ["let id = target;\n", "id = target;\n"] {
            assert_eq!(in_test(&body(set, "")), 0, "{set}: the move can attach the target");
            assert_eq!(in_test(&body("", set)), 0, "{set}: the test reads the target");
        }
    }

    #[test]
    fn a_check_that_sees_the_move_is_enough() {
        let weak = "assert_eq!(bounds(&s, id), drawn(&s, id));";
        assert_eq!(in_test(&format!("{MOVE}{weak}")), 1);
        for check in [
            "assert_ne!(bounds(&s, id), was);",
            "assert_eq!(bounds(&s, id), was.offset(5.0, 0.0));",
            "assert_eq!(bounds(&s, id).x0, 5.0);",
            "assert_eq!(bounds(&s, id).x0, 0.0);",
            "assert_eq!(bounds(&s, id), PLACED);",
            "assert_eq!(attached(&s, id), Some((Plane::Right, 0.0)));",
            "assert_eq!(attached(&s, id), None);",
            // The move brought one to the other.
            "assert_eq!(anchors(&s, id)[0], anchors(&s, id)[1]);",
            "assert_eq!(bounds(&s, id).width(), bounds(&s, id).height());",
            "assert_eq!(left(&s, id), -left(&s, id));",
            "assert_eq!(left(&s, id), top_edge(&s, id));",
            "assert_eq!(f64::round(bounds(&s, id).x0), f64::round(bounds(&s, id).y0));",
            "assert_eq!(bounds(&s, id).x0, f64::round(bounds(&s, id).x0));",
            "assert_eq!(left(&s, id), left(&s, id).abs());",
            "assert_eq!(left(&s, id), left(&s, id).max(left(&s, id)));",
            "assert_eq!(left(&s, id), left(&s, id).exp2());",
            "assert_eq!(left(&s, id), left(&s, id).atan2(anchor(&s, id)));",
            "assert_eq!(place(&s, id), place(&s, id).map(f64::exp2));",
            "let got = bounds(&s, id);\nid = target;\nassert_eq!(got, bounds(&s, id));",
            "let got = bounds(&s, id);\nlet id = other(&s);\nassert_eq!(got, bounds(&s, id));",
            "let got = bounds(&s, ids[0]);\nids[0] = target;\nassert_eq!(got, bounds(&s, ids[0]));",
            "let got = bounds(&s, pair.0);\npair /* the other one */ .0 = target;\nassert_eq!(got, bounds(&s, pair.0));",
            "assert_eq!(bounds(&s, pair .0), bounds(&s, pair .1));",
            "let got = bounds(&s, id);\n(id, target) = (target, id);\nassert_eq!(got, bounds(&s, id));",
            "let got = bounds(&s, id);\n[_, (id, _)] = [first, second];\nassert_eq!(got, bounds(&s, id));",
            "let got = bounds(&s, id);\nPair { id, .. } = other;\nassert_eq!(got, bounds(&s, id));",
            "let got = bounds(&s, ids[0]);\n(ids[0], other) = (target, 1);\nassert_eq!(got, bounds(&s, ids[0]));",
            // The move brought each part to the place of the other.
            "assert_eq!((bounds(&s, id).x0, bounds(&s, id).y0), (bounds(&s, id).y0, bounds(&s, id).x0));",
            "assert_eq!([left(&s, id), top_edge(&s, id)], [top_edge(&s, id), left(&s, id)]);",
            "let got = (bounds(&s, id).x0, bounds(&s, id).y0);\nassert_eq!(got, (bounds(&s, id).y0, bounds(&s, id).x0));",
            "assert_eq!(Point { x: left(&s, id), y: top_edge(&s, id) }, Point { x: top_edge(&s, id), y: left(&s, id) });",
            // A comparison holds for some places only.
            "assert_eq!(bounds(&s, id).x0 < bounds(&s, id).y0, bounds(&s, id).x0 > bounds(&s, id).y0);",
            "assert_eq!(bounds(&s, id).x0 <= bounds(&s, id).y0, bounds(&s, id).x0 >= bounds(&s, id).y0);",
            "assert_eq!(left(&s, id) == top_edge(&s, id), left(&s, id) != top_edge(&s, id));",
            "assert_eq!(fits(&s, id), !fits(&s, id));",
            "assert_eq!(fits(&s, id), fits(&s, id) && shown(&s, id));",
            "assert_eq!(art_bounds(&s, id).x0, mask_bounds(&s, id).x0);",
            "let _ = check(was, bounds(&s, id)).unwrap();",
            "let by = distance(was, bounds(&s, id)).unwrap();",
            "if bounds(&s, id) == was {\nreturn Err(\"it stays\".into());\n}",
            "assert_gap(bounds(&s, id), drawn(&s, id), 0.05);",
            "assert_eq!(bounds(&s, ids[0]).x0, bounds(&s, ids[1]).x0);",
            "assert_eq!(offset(&s, id, target), offset(&s, target, id));",
            "let (first, last) = ends(&s, id);\nassert_eq!(first, last);",
            "let got = bounds(&s, id);\nlet (x, y) = (got.x0, got.y0);\nassert_eq!(x, y);",
            "assert_eq!(path(&s, id), \"M5 0 L15 0\");",
            "assert_same_box(bounds(&s, id), was, \"moved\");",
            "assert!(moved(&s, id));",
            "assert!(bounds(&s, id).x0 > was.x0);",
            "check_moved(&s, id);",
            "let by = bounds(&s, id).x0 - was.x0;\nassert_eq!(by, drawn(&s, id).x0);",
            "let mut got = bounds(&s, id);\ngot.x0 -= 5.0;\nassert_eq!(got, drawn(&s, id));",
            "for (got, want) in list(&s).iter().zip(wanted) {\nassert_eq!(got, want);\n}",
            "if bounds(&s, id) == was {\npanic!(\"it stays\");\n}",
            "list.iter().for_each(|id| check(*id));",
        ] {
            for body in [format!("{MOVE}{weak}\n{check}"), format!("{MOVE}{check}\n{weak}")] {
                assert_eq!(in_test(&body), 0, "{body}");
            }
        }
        // Only a text at the end is a message.
        for (last, value, found) in [("stride: f64", "0.05", 0), ("strict: bool", "loose()", 0), ("what: &'static str", "name()", 1)] {
            let check = format!("fn assert_gap(got: Rect, want: Rect, {last}) {{}}\n");
            let test = format!("#[test]\nfn t() {{\n{MOVE}assert_gap(bounds(&s, id), drawn(&s, id), {value});\n}}\n");
            assert_eq!(hits(&format!("{check}{test}")).len(), found, "{last}");
        }
    }

    #[test]
    fn a_move_that_is_not_what_the_test_checks_last_is_left_alone() {
        let weak = "assert_eq!(bounds(&s, id), drawn(&s, id));";
        for body in [
            // Another object: this one had to move to agree.
            format!("{MOVE}assert_eq!(bounds(&s, id), bounds(&s, target));"),
            // The same command moves both of them, each by its own distance.
            "for (id, dx) in [(a, 5), (b, 3)] {\ns.execute(\"object.move\", &json!({\"ids\": [id.0], \"dx\": dx})).unwrap();\n}\n\
             assert_eq!(bounds(&s, a).x0, bounds(&s, b).x0);"
                .to_owned(),
            // The selected anchors, and a size.
            format!("{}{weak}", MOVE.replace("\"ids\": [id.0], ", "")),
            format!("{}{weak}", MOVE.replace("\"ids\": [id.0], ", "/* no \"ids\": */ ")),
            format!("{}{weak}", MOVE.replace("\"ids\": [id.0], ", "\"of\": \"ids\", ")),
            format!("{}{weak}", MOVE.replace("object.move", "object.scale")),
            // Another session.
            format!("{MOVE}assert_eq!(bounds(&s, id), bounds(&other, id));"),
            // A step after the move, and nothing to compare.
            format!("{MOVE}s.execute(\"edit.undo\", &json!({{}})).unwrap();\n{weak}"),
            format!("{MOVE}save(&mut s);\n{weak}"),
            format!("{MOVE}s.finish();\n{weak}"),
            MOVE.to_owned(),
            format!("{MOVE}assert_eq!(attached(&s, id), None);"),
            format!("{}{weak}", MOVE.replace(".unwrap();\n", ".unwrap_err();\n")),
            // Its answer.
            format!("{}{weak}", MOVE.replace("s.execute(", "let moved = s.execute(")),
            format!("{}{weak}", MOVE.replace("s.execute(", "assert_ne!(s.execute(").replace(".unwrap();\n", ".unwrap(), old);\n")),
            format!("{}{weak}", MOVE.replace("object.move", "object.group")),
        ] {
            assert_eq!(in_test(&body), 0, "{body}");
        }
    }

    #[test]
    fn a_change_from_the_move_to_the_end_of_the_test_is_a_change_of_the_hit() {
        let src = format!("#[test]\nfn t() {{\nlet a = 1;\n{MOVE}\nassert_same_box(\nbounds(&s, id),\ndrawn(&s, id),\n);\ndrop(a);\n}}\n");
        let found = hits(&src);
        assert_eq!(found.iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(5, "t")]);
        for (line, changed) in [(3, false), (5, true), (6, true), (9, true), (12, true), (13, false)] {
            assert_eq!(touches(&found[0], Some(&BTreeSet::from([line]))), changed, "line {line}");
        }
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("unseen-move") && failed.contains("before the command"), "{failed}");
        let allowed = src.replace("s.execute(", "// test-lint: allow unseen-move the move only opens the panel\ns.execute(");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
