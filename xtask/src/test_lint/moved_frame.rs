//! The `moved-frame` rule: a test that gives point type an area frame and compares with that frame where it
//! was.
//!
//! `TextObject::point(Point::new(5.0, 60.0), …)` keeps its origin in `xf`. After
//! `t.kind = TextKind::Area { frame: shapes::rectangle(frame) }`, `xf` moves the frame too, so the bounds of
//! the object in the document are not those of `frame`.
//!
//! The rule reads each assignment of an area to the `kind` of a local in test code. It reports one when
//!
//! - the local is point type with an origin other than (0, 0), or the type of an object that a function of
//!   the file makes of such type;
//! - the outline of the frame is made of one local, such as `shapes::rectangle(frame)`;
//! - an assertion after it, or a call of a function whose name starts with `assert`, takes that local, or
//!   one that a `let` or a `for` computes from it, together with the type, its object or something made
//!   with them, such as a document that has the object.
//!
//! When the local is a parameter of the function or of a closure that a `let` names, the rule reads the calls of
//! it in the same way, each with the local that it passes.
//!
//! An assertion in a closure is read with what the closure gets: the value that its method is called on, as in
//! `n.geometric_bounds().map(|b| …)`, or the arguments of the call of a named closure that has the most of the
//! above. Only the methods of [`TAKES_VALUE`] count. The parameters of a closure that a function takes, or that
//! has two and no name, are not followed.
//!
//! These are not reported:
//!
//! - A function that names an `xf` or calls the method `transform`, and an object from a function that
//!   names an `xf`.
//! - A function that adds the origin, as `frame + Vec2::new(5.0, 60.0)` or a call of `to_vec2` does.
//! - An assertion that takes only the width, the height, the size or the area of the rectangle.
//! - An assertion that reads the rectangle's locals only for coordinates on an axis with a zero origin.
//! - A boolean assertion with the object and rectangle only in separate `&&` or `||` parts.
//! - One that checks that the two are different, with `assert_ne!`, `!=` or a `!` in front.
//! - An operand that orders the object and the rectangle with `<`, `<=`, `>` or `>=`.
//! - An `assert_eq!` of the distance between the two and something other than 0.
//! - One that also reads the `kind` or the `local_bounds` of the type, which `xf` does not move.
//! - A frame that is written out in the assignment, as in `shapes::rectangle(Rect::new(…))`.

use std::collections::HashSet;

use super::flow::{
    Callable, Source, Span, arguments, bare, binding, callables, called, calls_of, locals, path_start, plain_let, receiver, source, unborrowed,
    whole_call,
};
use super::name_scopes::{Arm, Closure, binders};
use super::{
    File, Hit, Rule, annotation_start, arm_end, block_close, block_tail, bracket_depth, calls_at, conditional_let, contains, enclosing_block,
    enclosing_open, float_value, guard_arg_count, in_regions, inner_binding, is_assert_macro, is_assignment, is_ident, let_pattern_end, loop_body,
    macro_calls, matching, name_at, norm, pattern_names, skip_turbofish, skip_ws, split_args, statement_end, words,
};

/// Calls that make the outline of a rectangle.
const OUTLINES: &[&str] = &["rectangle", "rect", "from_bezpath", "to_path", "into", "clone"];

/// Methods that make a rectangle or a place from another one.
const RECTS: &[&str] = &["union", "intersect", "inflate", "inset", "abs", "to_rect", "center", "origin"];

/// The types whose `new` makes a rectangle or a place from numbers.
const PLACES: &[&str] = &["Rect::", "Point::", "Vec2::"];

/// Methods whose result is the same for a moved rectangle.
const SIZES: &[&str] = &["width", "height", "size", "area"];

/// What type has in its own coordinates, before `xf` applies.
const BEFORE_XF: &[&str] = &["kind", "local_bounds", "estimate_bounds", "letters_box"];

/// Methods that call their closure with the value they are called on, or with a part of it.
const TAKES_VALUE: &[&str] = &[
    "all",
    "and_then",
    "any",
    "filter",
    "filter_map",
    "find",
    "find_map",
    "flat_map",
    "for_each",
    "inspect",
    "is_none_or",
    "is_ok_and",
    "is_some_and",
    "map",
    "position",
    "walk",
    "walk_art",
];

/// Methods of a list or an iterator whose entries are still those of the list.
const KEEPS_ENTRIES: &[&str] = &[
    "as_slice",
    "chain",
    "cloned",
    "copied",
    "cycle",
    "filter",
    "inspect",
    "into_iter",
    "iter",
    "peekable",
    "rev",
    "skip",
    "skip_while",
    "step_by",
    "take",
    "take_while",
    "to_vec",
];

/// How many locals an outline or an argument is followed through.
const STEPS: usize = 4;

/// An assignment `text.kind = TextKind::Area { frame: … }`.
struct Change {
    text: String,
    /// The end of the statement.
    end: usize,
    /// The local that the outline is made of, and where the assignment has it.
    rect: (usize, String),
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b"TextKind::Area") {
        return vec![];
    }
    let is_change = |at: usize| in_regions(&file.regions, at).then(|| Some((at, change(m, at)?))).flatten();
    let changes: Vec<(usize, Change)> = words(m, b"kind", 0, m.len()).into_iter().filter_map(is_change).collect();
    if changes.is_empty() {
        return vec![];
    }
    let all = callables(m);
    let found = changes.into_iter().filter_map(|(at, change)| {
        let origin = origin_of(file, &all, &change.text, at)?;
        let compared = compared(file, &all, at, &change, &origin)?;
        let line = file.lines.of(compared.at);
        let note = format!("the origin of the point type moves the frame, and line {line} compares with `{}` where it was", change.rect.1);
        let mut hit = file.hit(at, Rule::MovedFrame, file.test_at(at), note);
        hit.gates.extend([compared.at, origin.at, origin.made].into_iter().chain(compared.through).map(|at| file.lines.of(at)));
        Some(hit)
    });
    found.collect()
}

/// The assignment to the field `kind` at `at`, when it gives a local an area whose outline is made of one local.
fn change(m: &[u8], at: usize) -> Option<Change> {
    let equals = skip_ws(m, at + "kind".len());
    let (from, to) = receiver(m, at);
    if !is_assignment(m, equals) || from == to || !m[from..to].iter().all(|&c| is_ident(c)) {
        return None;
    }
    let end = statement_end(m, equals);
    let area = words(m, b"Area", equals, end).into_iter().find(|&area| m[..area].ends_with(b"TextKind::"))?;
    let open = skip_ws(m, area + "Area".len());
    let close = matching(m, open).filter(|_| m[open] == b'{')?;
    Some(Change { text: String::from_utf8_lossy(&m[from..to]).into_owned(), end, rect: outlined(m, (open + 1, close))? })
}

/// The only local in the expression, when nothing but [`OUTLINES`] is called and no field of it is read.
fn outlined(m: &[u8], span: Span) -> Option<(usize, String)> {
    let mut names = locals(m, span);
    let (at, name) = names.pop().filter(|_| names.is_empty())?;
    let dot = skip_ws(m, at + name.len());
    let reads_field = m.get(dot) == Some(&b'.') && m.get(skip_ws(m, name_at(m, dot + 1).1)) != Some(&b'(');
    (!reads_field && calls_at(m, span.0, span.1).iter().all(|(_, called, _)| OUTLINES.contains(&called.as_str()))).then_some((at, name))
}

/// Where an assertion takes the rectangle of the change at `at` as if nothing moved it.
fn compared(file: &File, all: &[Callable], at: usize, change: &Change, origin: &Origin) -> Option<Compared> {
    let m = &file.m;
    let own = function(all, at)?;
    if moves(m, all[own].body) || origin.is_added(m, all[own].body) {
        return None;
    }
    // `let outline = shapes::rectangle(frame);` leads to `frame`.
    let mut rect = change.rect.clone();
    for _ in 0..STEPS {
        let Some(Source::Let(value)) = source(m, all, &rect.1, rect.0) else { break };
        let Some(inner) = outlined(m, value) else { break };
        rect = inner;
    }
    let (made, from) = binding(m, all, &rect.1, rect.0)?;
    // The function, or the closure of a local, that has the rectangle as a parameter.
    let param = match from {
        Some(Source::Param(holder, index)) if holder == own || all[holder].scope.is_some() => Some((holder, index)),
        _ => None,
    };
    let to = all[param.map_or(own, |(holder, _)| holder)].body.1;
    let here = Reach { from: made, to, after: change.end, made: at, origin: origin.made, fixed: origin.fixed };
    let in_callers = || {
        let (holder, index) = param?;
        calls_of(file, all, holder).into_iter().find_map(|(call, args)| {
            let body = all[function(all, call)?].body;
            let (at, name) = outlined(m, *args.get(index)?)?;
            let made = binding(m, all, &name, at)?.0;
            if moves(m, body) || origin.is_added(m, body) {
                return None;
            }
            let reach = Reach { from: made, to: body.1, after: call, made: call, origin: call, fixed: origin.fixed };
            let mut compared = assertion(file, all, &name, &[], &reach)?;
            compared.through.push(call);
            Some(compared)
        })
    };
    assertion(file, all, &rect.1, &origin.holders, &here).or_else(in_callers)
}

/// The index in `all` of the innermost function around `at`.
fn function(all: &[Callable], at: usize) -> Option<usize> {
    (0..all.len()).filter(|&i| all[i].scope.is_none() && all[i].body.0 < at && at < all[i].body.1).max_by_key(|&i| all[i].body.0)
}

/// Whether the code can move an object: it names an `xf` or calls the method `transform`.
fn moves(m: &[u8], (from, to): Span) -> bool {
    !words(m, b"xf", from, to).is_empty() || calls_at(m, from, to).iter().any(|(_, name, method)| *method && name == "transform")
}

/// The origin of point type, when it is not (0, 0).
struct Origin {
    /// Where the code gives it.
    at: usize,
    /// Where the function gets the type, or the object that holds it.
    made: usize,
    /// Its coordinates, as [`coordinate`] gives them.
    numbers: Vec<String>,
    /// The coordinate names on an axis where the origin is zero.
    fixed: &'static [&'static str],
    /// The locals that are the type, or the object that holds it.
    holders: Vec<String>,
}

impl Origin {
    /// Whether the code uses the numbers for more than the place of a point, as `Vec2::new(5.0, 60.0)` does, or
    /// makes a vector of a point.
    fn is_added(&self, m: &[u8], (from, to): Span) -> bool {
        let is_vector = |open: usize| {
            let Some(close) = matching(m, open).filter(|_| m[open] == b'(' && !m[..open].trim_ascii_end().ends_with(b"Point::new")) else {
                return false;
            };
            split_args(m, open + 1, close).into_iter().map(|arg| coordinate(m, arg)).eq(self.numbers.iter().cloned())
        };
        !words(m, b"to_vec2", from, to).is_empty() || (from..to).any(is_vector)
    }
}

/// The origin of the point type that the local `text` is at `at`.
fn origin_of(file: &File, all: &[Callable], text: &str, at: usize) -> Option<Origin> {
    let m = &file.m;
    if let Some(Source::Let(value)) = source(m, all, text, at) {
        return origin_in(m, all, value, value.0).map(|origin| Origin { holders: vec![text.to_owned()], ..origin });
    }
    // `NodeKind::Text(t) = &mut n.kind`.
    let (bound, _) = binding(m, all, text, at)?;
    let object = words(m, text.as_bytes(), bound, at).into_iter().rev().find_map(|name| {
        let close = skip_ws(m, name + text.len());
        let equals = skip_ws(m, close + 1);
        if !m[..name].trim_ascii_end().ends_with(b"Text(") || m.get(close) != Some(&b')') || !is_assignment(m, equals) {
            return None;
        }
        let (from, to) = name_at(m, unborrowed(m, (equals + 1, at)).0);
        m[to..].starts_with(b".kind").then(|| (from, String::from_utf8_lossy(&m[from..to]).into_owned()))
    });
    let (from, object) = object?;
    let Some(Source::Let(value)) = source(m, all, &object, from) else { return None };
    let in_maker = || {
        let (call, name) = whole_call(m, value)?;
        let mut makers = called(file, all, &name, call).into_iter().filter(|&maker| !moves(m, all[maker].body));
        makers.find_map(|maker| origin_in(m, all, all[maker].body, value.0))
    };
    let origin = origin_in(m, all, value, value.0).or_else(in_maker)?;
    Some(Origin { holders: vec![text.to_owned(), object], ..origin })
}

/// The coordinate in `span`, written the same way for each way to write its number: `5.0` for `5.0_f64`.
fn coordinate(m: &[u8], (from, to): Span) -> String {
    let text = norm(&m[from..to]);
    float_value(&text).map_or(text, |value| format!("{value:?}"))
}

/// The origin of the point type that the code gives, when it is not (0, 0). `made` is for [`Origin::made`]. With
/// several objects of point type in the code, it is that of the ones that the code gives as its value, and there is
/// none when these differ.
fn origin_in(m: &[u8], all: &[Callable], span: Span, made: usize) -> Option<Origin> {
    let numbers = |found: &Option<Origin>| found.as_ref().map(|origin| origin.numbers.clone());
    let differ = |found: &[Option<Origin>]| found.iter().any(|other| numbers(other) != numbers(&found[0]));
    let mut found = origins(m, span, made);
    if differ(&found) {
        found = returned_origins(m, all, span, made, STEPS);
        if differ(&found) {
            return None;
        }
    }
    found.into_iter().next().flatten()
}

/// The origins of the point type in the value that the code ends with, also through its locals.
fn returned_origins(m: &[u8], all: &[Callable], (from, to): Span, made: usize, steps: usize) -> Vec<Option<Origin>> {
    // The body of a function comes without its last brace.
    let to = if matching(m, from) == Some(to) { to + 1 } else { to };
    let mut tail = block_tail(m, from, to);
    if tail.0 == tail.1
        && let Some(at) = words(m, b"return", from, to).pop()
    {
        tail = (at + "return".len(), statement_end(m, at));
    }
    let mut found = origins(m, tail, made);
    if found.is_empty() && steps > 0 {
        for (at, name) in locals(m, tail) {
            if let Some(Source::Let(value)) = source(m, all, &name, at) {
                found.extend(returned_origins(m, all, value, made, steps - 1));
            }
        }
    }
    found
}

/// The origin of each `TextObject::point(Point::new(…), …)` of the code, or `None` for one without a number other
/// than 0.
fn origins(m: &[u8], (from, to): Span, made: usize) -> Vec<Option<Origin>> {
    let is_away = |number: &str| number.parse::<f64>().is_ok_and(|number| number.abs() > 0.0);
    let types = calls_at(m, from, to).into_iter().filter(|(at, name, _)| name == "point" && m[path_start(m, *at)..*at].ends_with(b"TextObject::"));
    let origin = |(at, ..): (usize, String, bool)| {
        let (new, name) = whole_call(m, *arguments(m, at).first()?)?;
        let is_point = name == "new" && m[path_start(m, new)..new].ends_with(b"Point::");
        let args = arguments(m, new);
        let fixed: &[&str] = match args.as_slice() {
            [x, _] if is_zero(m, *x) => &["x0", "x1", "min_x", "max_x"],
            [_, y] if is_zero(m, *y) => &["y0", "y1", "min_y", "max_y"],
            _ => &[],
        };
        let numbers: Vec<String> = args.into_iter().map(|arg| coordinate(m, arg)).collect();
        (is_point && numbers.iter().any(|number| is_away(number))).then(|| Origin { at: new, made, numbers, fixed, holders: vec![] })
    };
    types.map(origin).collect()
}

/// The code in which a rectangle is followed.
struct Reach {
    /// Where the rectangle gets its name.
    from: usize,
    /// The end of the function.
    to: usize,
    /// The assertions after this place count.
    after: usize,
    /// The change of the type, or the call of the function that has it.
    made: usize,
    /// The initializer of the original holder.
    origin: usize,
    /// The coordinates that the origin leaves in place.
    fixed: &'static [&'static str],
}

/// An assertion that takes the rectangle where it was.
struct Compared {
    at: usize,
    /// The statements that lead from the rectangle to the assertion.
    through: Vec<usize>,
}

/// A statement that [`assertion`] reads.
enum Step {
    /// A `let`, with the end of its value and the end of the code that has its names.
    Let {
        at: usize,
        value_end: usize,
        end: usize,
    },
    /// The pattern of a match arm, with the value that it takes, if it is known.
    Bind {
        pattern: Span,
        value: Span,
        end: usize,
    },
    /// The parameters of a closure, with what each call gives them ([`passed`]).
    Params {
        patterns: Vec<Span>,
        calls: Vec<(usize, Vec<Span>)>,
        end: usize,
    },
    For {
        at: usize,
        pattern: Span,
        list: Span,
    },
    /// Another value for a local. `branches` are the ends of the blocks around it that run only at times and that the
    /// local is from outside of, the innermost first.
    Assign {
        name: String,
        value: Span,
        branches: Vec<usize>,
    },
    /// A call that can put an object into another one, with the start of its receiver if it is a method.
    Call(Option<usize>, Vec<Span>),
    /// What the assertion takes, without its message, and whether it is an equality macro.
    Assert(Vec<Span>, bool),
}

/// The first assertion that takes both the rectangle `rect`, or a local computed from it, and one of the
/// `holders` of the type, or a local made with it. It reads nothing of [`BEFORE_XF`] and has no `!=`.
fn assertion(file: &File, all: &[Callable], rect: &str, holders: &[String], reach: &Reach) -> Option<Compared> {
    let m = &file.m;
    let mut followed = Followed {
        m,
        reach,
        rects: HashSet::from([rect.to_owned()]),
        holders: holders.iter().cloned().collect(),
        differences: HashSet::new(),
        shadows: vec![],
        through: vec![],
    };
    for (at, step) in steps(file, all, reach) {
        followed.restore(at);
        match step {
            Step::Let { at, value_end, end } => followed.read_let(at, value_end, end),
            Step::Bind { pattern, value, end } => followed.bind_value(at, pattern, value, end),
            Step::Assign { name, value, branches } => followed.assign(at, &name, value, &branches),
            Step::Params { patterns, calls, end } => followed.read_params(&patterns, &calls, end),
            Step::For { at: start, pattern, list } => followed.read_for(start, at, pattern, list),
            Step::Call(receiver, args) => followed.read_call(receiver, &args),
            Step::Assert(taken, equality) => {
                if followed.is_compared(&taken, equality) {
                    return Some(Compared { at, through: followed.through });
                }
            }
        }
    }
    None
}

/// What the value of a name is.
#[derive(Clone, Copy, Default)]
struct Known {
    rect: bool,
    holder: bool,
    difference: bool,
}

impl Known {
    /// What a name is that can have either value.
    fn or(self, other: Known) -> Known {
        Known { rect: self.rect || other.rect, holder: self.holder || other.holder, difference: self.difference || other.difference }
    }
}

/// What a name is after `end`, the end of a binding that hides it or of a branch that can give it another value.
struct Shadow {
    end: usize,
    name: String,
    /// What it was before the binding or the branch.
    before: Known,
    /// Whether it is a branch, after which the name can also have the value that the branch left it with.
    branch: bool,
}

/// The locals that are known at a place of a function.
struct Followed<'a> {
    m: &'a [u8],
    reach: &'a Reach,
    /// The ones with the rectangle, or with one computed from it.
    rects: HashSet<String>,
    /// The ones with the type, or with something made with it.
    holders: HashSet<String>,
    /// The ones with the difference between a holder and the rectangle.
    differences: HashSet<String>,
    shadows: Vec<Shadow>,
    /// The statements that gave a local such a rectangle.
    through: Vec<usize>,
}

impl Followed<'_> {
    fn read_let(&mut self, at: usize, value_end: usize, end: usize) {
        if let Some((name, (from, _))) = plain_let(self.m, at) {
            let value = (from.min(value_end), value_end);
            // A copy from before the change is still point type.
            let is_after = at > self.reach.after || (value.0..value.1).contains(&self.reach.made);
            let is_origin = (value.0..value.1).contains(&self.reach.origin) && self.holders.contains(&name);
            let mut known = self.known(value);
            known.holder &= is_after;
            known.holder |= is_origin && !known.difference && !reads_before_xf(self.m, value);
            self.shadow(&name, end);
            self.set(&name, known);
            if known.rect {
                self.through.push(at);
            }
            return;
        }
        // `let Some(bounds) = n.geometric_bounds() else { … };`
        let pattern = at + "let".len();
        let split = let_pattern_end(self.m, pattern).min(value_end);
        if pattern < split {
            let value = (skip_ws(self.m, split + 1).min(value_end), value_end);
            self.bind_value(at, (pattern, split), value, end);
        }
    }

    /// The local `name` gets another value from the statement or the arm that ends at `at`.
    fn assign(&mut self, at: usize, name: &str, value: Span, branches: &[usize]) {
        let before = self.of_name(name);
        let mut known = self.known(value);
        // A copy from before the change is still point type.
        known.holder &= at > self.reach.after || (value.0..value.1).contains(&self.reach.made);
        self.set(name, known);
        if known.rect {
            self.through.push(at);
        }
        // A second assignment in a branch replaces the value of the first one, not the value before the branch.
        for &end in branches {
            if self.shadows.iter().any(|shadow| shadow.branch && shadow.end == end && shadow.name == name) {
                continue;
            }
            // The binding of the name can end with the branch, and comes after it then.
            let place = self.shadows.partition_point(|shadow| shadow.end >= end);
            self.shadows.insert(place, Shadow { end, name: name.to_owned(), before, branch: true });
        }
    }

    /// What the value is, read with what is known of the locals in it.
    fn known(&self, value: Span) -> Known {
        let before = reads_before_xf(self.m, value);
        // The distance on an axis that the origin leaves in place is no sign of a moved frame.
        let still = self.reads_only_fixed_coordinates(&[value]);
        let apart = self.is_difference(value);
        let difference = !before && (apart && !still || self.takes_difference(value));
        let holder = !before && !apart && !difference && self.has_holder(value);
        Known { rect: !difference && self.is_rect(value), holder, difference }
    }

    /// What is known of the local.
    fn of_name(&self, name: &str) -> Known {
        Known { rect: self.rects.contains(name), holder: self.holders.contains(name), difference: self.differences.contains(name) }
    }

    fn set(&mut self, name: &str, known: Known) {
        for (names, known) in [(&mut self.rects, known.rect), (&mut self.holders, known.holder), (&mut self.differences, known.difference)] {
            if known {
                names.insert(name.to_owned());
            } else {
                names.remove(name);
            }
        }
    }

    /// Whether the value is a rectangle computed from a known one. One coordinate on an axis that the origin leaves in
    /// place is none.
    fn is_rect(&self, value: Span) -> bool {
        carries(self.m, value, &self.rects) && !self.is_difference(value) && !self.reads_only_fixed_coordinates(&[value])
    }

    /// The names in the pattern that get a known rectangle from the part of `value` in the same place.
    fn paired_rects(&self, pattern: Span, value: Span) -> Vec<String> {
        let m = self.m;
        let pattern = unborrowed(m, (pattern.0, annotation_start(m, pattern.0, pattern.1)));
        let (names, values) = (parts(m, pattern), parts(m, value));
        if names.as_slice() != [pattern] {
            let pairs = names.into_iter().zip(values.iter().copied()).filter(|_| values.len() > 1);
            return pairs.flat_map(|(pattern, value)| self.paired_rects(pattern, value)).collect();
        }
        let text = String::from_utf8_lossy(&m[pattern.0..pattern.1]).into_owned();
        let name = text.strip_prefix("ref ").unwrap_or(&text).trim_start();
        let name = name.strip_prefix("mut ").unwrap_or(name).trim();
        let is_name = !name.is_empty() && name != "_" && name.bytes().all(is_ident);
        if is_name && self.is_rect(value) { vec![name.to_owned()] } else { vec![] }
    }

    /// The names of the pattern that get a known rectangle from a `list` that is written out.
    fn listed_rects(&self, pattern: Span, list: Span) -> Vec<String> {
        let passes = passes(self.m, pattern, list).into_iter();
        passes.filter(|(_, values)| values.iter().any(|&value| self.is_rect(value))).map(|(name, _)| name).collect()
    }

    /// The parameters of a closure get the values of the call that gives the most of what is followed.
    fn read_params(&mut self, patterns: &[Span], calls: &[(usize, Vec<Span>)], end: usize) {
        let m = self.m;
        let is_known = |&&value: &&Span| self.is_rect(value) || self.has_holder(value) && !reads_before_xf(m, value);
        let known = |(_, args): &&(usize, Vec<Span>)| args.iter().filter(is_known).count();
        // The first one of several with the same number.
        let call = calls.iter().rev().max_by_key(known);
        let mut rects: Vec<String> = vec![];
        for (i, &pattern) in patterns.iter().enumerate() {
            let Some(&value) = call.and_then(|(_, args)| args.get(i)) else { continue };
            // The span of an unknown value is empty.
            let is_list = value.0 < value.1 && m[value.0] == b'[';
            let list = written_list(m, value);
            let pattern = (pattern.0, annotation_start(m, pattern.0, pattern.1));
            rects.extend(list.into_iter().flat_map(|list| self.listed_rects(pattern, list)));
            let (from, to) = unborrowed(m, pattern);
            let name = m[from..to].strip_prefix(b"mut ").unwrap_or(&m[from..to]);
            if !is_list && self.is_rect(value) && name.iter().all(|&c| is_ident(c)) {
                rects.push(String::from_utf8_lossy(name).into_owned());
            }
        }
        let mut bindings = vec![];
        for (i, &pattern) in patterns.iter().enumerate() {
            let value = call.and_then(|(_, args)| args.get(i)).copied().unwrap_or((pattern.0, pattern.0));
            bindings.extend(self.pattern_bindings(pattern, value, end));
        }
        self.bind_names(bindings, end);
        for name in rects {
            self.name_rect(&name, call.map_or(end, |&(at, _)| at));
        }
    }

    fn read_for(&mut self, at: usize, ready: usize, pattern: Span, list: Span) {
        let rects = self.listed_rects(pattern, list);
        self.bind_pattern(pattern, list, block_close(self.m, ready));
        for name in rects {
            self.name_rect(&name, at);
        }
    }

    /// `d.insert(None, 0, n)` and `add(&mut d, n)` put the object into `d`.
    fn read_call(&mut self, receiver: Option<usize>, args: &[Span]) {
        if !args.iter().any(|&arg| self.has_holder(arg)) {
            return;
        }
        let changed =
            args.iter().filter(|&&(from, to)| self.m[from..to].trim_ascii_start().starts_with(b"&mut ")).map(|&arg| unborrowed(self.m, arg).0);
        let names: Vec<String> = receiver.into_iter().chain(changed).filter_map(|from| name_of(self.m, from)).collect();
        self.holders.extend(names);
    }

    fn is_compared(&self, taken: &[Span], equality: bool) -> bool {
        if !self.reach.fixed.is_empty() && self.reads_only_fixed_coordinates(taken) {
            return false;
        }
        if let (false, &[span]) = (equality, taken) {
            return conditions(self.m, span).into_iter().any(|part| self.compares_operands(&[part], false));
        }
        self.compares_operands(taken, equality)
    }

    fn reads_only_fixed_coordinates(&self, taken: &[Span]) -> bool {
        let m = self.m;
        let mut seen = false;
        for (at, name) in taken.iter().flat_map(|&span| locals(m, span)).filter(|(_, name)| self.rects.contains(name)) {
            let dot = skip_ws(m, at + name.len());
            if m.get(dot) != Some(&b'.') {
                return false;
            }
            let (from, to) = name_at(m, dot + 1);
            let member = &m[from..to];
            // A size is the same for a moved rectangle.
            if SIZES.iter().any(|size| size.as_bytes() == member) {
                continue;
            }
            if !self.reach.fixed.iter().any(|name| name.as_bytes() == member) {
                return false;
            }
            if matches!(member, b"min_x" | b"max_x" | b"min_y" | b"max_y") {
                let open = skip_ws(m, to);
                if m.get(open) != Some(&b'(') || m.get(skip_ws(m, open + 1)) != Some(&b')') {
                    return false;
                }
            }
            seen = true;
        }
        seen
    }

    fn compares_operands(&self, taken: &[Span], equality: bool) -> bool {
        let is_left_out = |&(from, to): &Span| {
            let code = self.m[from..to].trim_ascii_start();
            code.starts_with(b"!") || contains(code, b"!=") || reads_before_xf(self.m, (from, to))
        };
        if taken.iter().any(is_left_out) {
            return false;
        }
        let taken: Vec<Span> = taken.iter().copied().filter(|&span| !self.orders_frame(span)).collect();
        let difference = |span| self.is_difference(span) || self.takes_difference(span);
        if let (true, &[left, right]) = (equality, taken.as_slice())
            && (difference(left) && !is_zero(self.m, right) || difference(right) && !is_zero(self.m, left))
        {
            return false;
        }
        taken.iter().any(|&span| self.takes_difference(span))
            || taken.iter().any(|&span| takes(self.m, span, &self.rects)) && taken.iter().any(|&span| self.has_holder(span))
    }

    /// Whether an ordering comparison puts the holder and rectangle on opposite sides.
    fn orders_frame(&self, (from, to): Span) -> bool {
        let m = self.m;
        let mut at = from;
        while at < to {
            if let Some(close) = matching(m, at) {
                at = close + 1;
                continue;
            }
            let next = skip_turbofish(m, at);
            if next > at {
                at = next;
                continue;
            }
            if matches!(m[at], b'<' | b'>') && m.get(at + 1) == Some(&m[at]) {
                at += 2;
                continue;
            }
            if matches!(m[at], b'<' | b'>') && !m[..at].ends_with(b"-") && !m[..at].ends_with(b"=") {
                let right = at + 1 + usize::from(m.get(at + 1) == Some(&b'='));
                let sides = |span| (self.has_holder(span), takes(m, span, &self.rects));
                if matches!((sides((from, at)), sides((right.min(to), to))), ((true, false), (false, true)) | ((false, true), (true, false))) {
                    return true;
                }
            }
            at += 1;
        }
        false
    }

    fn takes_difference(&self, span: Span) -> bool {
        !self.has_holder(span) && !takes(self.m, span, &self.rects) && locals(self.m, span).iter().any(|(_, name)| self.differences.contains(name))
    }

    /// Whether a subtraction has the holder on one side and the rectangle on the other.
    fn is_difference(&self, span: Span) -> bool {
        if !contains(&self.m[span.0..span.1], b"-") || !self.has_holder(span) || !takes(self.m, span, &self.rects) {
            return false;
        }
        let mut pending = vec![span];
        while let Some((from, to)) = pending.pop() {
            let mut at = from;
            while at < to {
                if let Some(close) = matching(self.m, at).filter(|&close| close < to) {
                    pending.extend(split_args(self.m, at + 1, close));
                    at = close + 1;
                    continue;
                }
                if self.m[at] == b'-' && binary_minus(self.m, from, at, to) {
                    let (left, right) = ((from, at), (at + 1, to));
                    let rect = |span| takes(self.m, span, &self.rects);
                    if self.has_holder(left) && rect(right) || rect(left) && self.has_holder(right) {
                        return true;
                    }
                }
                at += 1;
            }
        }
        false
    }

    /// The statement at `at` gives `name` a known rectangle.
    fn name_rect(&mut self, name: &str, at: usize) {
        self.rects.insert(name.to_owned());
        self.through.push(at);
    }

    /// Binds the names in the pattern of the `let` or the arm at `at` to what the value reads.
    fn bind_value(&mut self, at: usize, pattern: Span, value: Span, end: usize) {
        let rects = self.paired_rects(pattern, value);
        self.bind_pattern(pattern, value, end);
        for name in rects {
            self.name_rect(&name, at);
        }
    }

    /// Binds the names in the pattern to the holders the value reads, each part of a tuple on its own.
    fn bind_pattern(&mut self, pattern: Span, value: Span, end: usize) {
        self.bind_names(self.pattern_bindings(pattern, value, end), end);
    }

    fn pattern_bindings(&self, (from, to): Span, value: Span, end: usize) -> Vec<(String, bool)> {
        let m = self.m;
        let pattern = (from, annotation_start(m, from, to));
        let (names, values) = (parts(m, pattern), parts(m, value));
        let pairs = if names.len() == values.len() { names.into_iter().zip(values).collect() } else { vec![(pattern, value)] };
        let mut bound: Vec<(String, bool)> = vec![];
        for (pattern, value) in pairs {
            // `if let NodeKind::Text(t) = &mut n.kind { … }` around the change gives the type itself.
            let is_type = (value.1..end).contains(&self.reach.made) && contains(&m[value.0..value.1], b".kind");
            let holder = (is_type || !reads_before_xf(m, value)) && self.has_holder(value);
            bound.extend(pattern_names(&String::from_utf8_lossy(&m[pattern.0..pattern.1])).map(|name| (name, holder)));
        }
        bound
    }

    fn bind_names(&mut self, bindings: Vec<(String, bool)>, end: usize) {
        for (name, holder) in bindings {
            self.shadow(&name, end);
            if holder {
                self.holders.insert(name);
            }
        }
    }

    fn shadow(&mut self, name: &str, end: usize) {
        let before = self.of_name(name);
        self.set(name, Known::default());
        if end < self.reach.to {
            self.shadows.push(Shadow { end, name: name.to_owned(), before, branch: false });
        }
    }

    fn restore(&mut self, at: usize) {
        while self.shadows.last().is_some_and(|shadow| shadow.end <= at) {
            let Some(Shadow { name, before, branch, .. }) = self.shadows.pop() else { break };
            let known = if branch { before.or(self.of_name(&name)) } else { before };
            self.set(&name, known);
        }
    }

    fn has_holder(&self, (from, to): Span) -> bool {
        (from..to).contains(&self.reach.made)
            || locals(self.m, (from, to)).iter().any(|(at, name)| self.holders.contains(name) && !is_bound_within(self.m, from, *at, name))
    }
}

/// Whether a closure, an arm or a loop after `from` gives the name at `at` to something else, as `any(|n| n == frame)`
/// does with `n`.
fn is_bound_within(m: &[u8], from: usize, at: usize, name: &str) -> bool {
    inner_binding(m, name, at).is_some_and(|binding| binding >= from)
}

fn reads_before_xf(m: &[u8], (from, to): Span) -> bool {
    BEFORE_XF.iter().any(|name| !words(m, name.as_bytes(), from, to).is_empty())
}

/// The parts of a boolean operand separated by `&&` or `||` outside brackets.
fn boolean_parts(m: &[u8], (from, to): Span) -> Vec<Span> {
    let mut parts = vec![];
    let (mut start, mut at) = (from, from);
    while at < to {
        let next = matching(m, at).map_or_else(|| skip_turbofish(m, at), |close| close + 1);
        if next > at {
            at = next;
        } else if matches!(&m[at..to], [b'&', b'&', ..] | [b'|', b'|', ..]) {
            parts.push((start, at));
            at += 2;
            start = at;
        } else {
            at += 1;
        }
    }
    parts.push((start, to));
    parts
}

/// The [`boolean_parts`] of a condition and of the groups in it: `a`, `b` and `c` of `((a && b) || c)`.
fn conditions(m: &[u8], span: Span) -> Vec<Span> {
    let parts = boolean_parts(m, bare(m, span));
    if parts.len() == 1 { parts } else { parts.into_iter().flat_map(|part| conditions(m, part)).collect() }
}

/// Whether the minus has a value on its left and is outside a number.
fn binary_minus(m: &[u8], from: usize, at: usize, to: usize) -> bool {
    let left = m[from..at].trim_ascii_end();
    let right = &m[at + 1..to];
    let exponent = left.strip_suffix(b"e").or_else(|| left.strip_suffix(b"E")).is_some_and(|digits| {
        let start = digits.iter().rposition(|&c| !is_ident(c)).map_or(0, |at| at + 1);
        digits.get(start).is_some_and(u8::is_ascii_digit) && digits[start..].iter().all(|c| c.is_ascii_digit() || *c == b'_')
    });
    left.last().is_some_and(|&c| is_ident(c) || matches!(c, b')' | b']' | b'}'))
        && !matches!(right.first(), None | Some(b'=' | b'>'))
        && !(exponent && left.len() == at - from && right.first().is_some_and(u8::is_ascii_digit))
}

fn is_zero(m: &[u8], span: Span) -> bool {
    let (from, to) = bare(m, span);
    let text = norm(&m[from..to]);
    super::integer_literal(&text) == Some(0) || float_value(&text) == Some(0.0)
}

/// The local that an expression starts with.
fn name_of(m: &[u8], from: usize) -> Option<String> {
    let (from, to) = name_at(m, from);
    (from < to).then(|| String::from_utf8_lossy(&m[from..to]).into_owned())
}

/// The `let` at `at`, with the place where its names come into scope.
fn let_step(m: &[u8], at: usize) -> Option<(usize, Step)> {
    if !conditional_let(m, at) {
        let ready = statement_end(m, at);
        return Some((ready, Step::Let { at, value_end: ready, end: block_close(m, at) }));
    }
    let (ready, end) = binders(m).condition_scope(at)?;
    // The value ends at the `&&` before the next condition.
    let value = (let_pattern_end(m, at + "let".len()) + 1).min(ready);
    let mut ends = boolean_parts(m, (value, ready)).into_iter().map(|(_, end)| end);
    let value_end = ends.find(|&end| !m[value..end].trim_ascii().is_empty()).unwrap_or(ready);
    Some((ready, Step::Let { at, value_end, end }))
}

/// The assignment with the `=` at `equals`, when it gives a local another value. `from` is where the code that is read
/// starts.
fn assign_step(m: &[u8], all: &[Callable], equals: usize, from: usize) -> Option<(usize, Step)> {
    let end = m[..equals].trim_ascii_end().len();
    let at = end - m[..end].iter().rev().take_while(|&&c| is_ident(c)).count();
    let head = m[..at].trim_ascii_end();
    // At the start of a statement, or as the whole body of an arm or a closure.
    let starts = head.ends_with(b"=>") || head.last().is_some_and(|c| b";{}|".contains(c));
    if at == end || !starts || !is_assignment(m, equals) {
        return None;
    }
    let name = String::from_utf8_lossy(&m[at..end]).into_owned();
    let bound = binding(m, all, &name, at).map_or(from, |(bound, _)| bound.max(from));
    let mut branches = vec![];
    let mut inside = at;
    while let Some((open, start)) = enclosing_block(m, inside).filter(|&(open, _)| open > bound) {
        let runs = [&b"else"[..], b"for", b"if", b"loop", b"match", b"while"].iter().all(|word| words(m, word, start, open).is_empty());
        if !runs || contains(&m[start..open], b"=>") || m[start..open].contains(&b'|') {
            branches.extend(matching(m, open));
        }
        inside = open;
    }
    let value = (equals + 1, arm_end(m, equals + 1));
    Some((value.1, Step::Assign { name, value, branches }))
}

/// The match arms and the parameters of closures in the code, each with the place where its names come into
/// scope.
fn bindings(file: &File, all: &[Callable], (from, to): Span) -> Vec<(usize, Step)> {
    let m = &file.m;
    let binders = binders(m);
    let within = |at: usize| from <= at && at < to;
    let mut found: Vec<(usize, Step)> = vec![];
    for arm in binders.arms().iter().filter(|arm| within(arm.arrow)) {
        found.push((arm.arrow, Step::Bind { pattern: (arm.start, arm.guard), value: matched(m, arm, from), end: arm.end }));
    }
    for closure in binders.closures().iter().filter(|closure| within(closure.open)) {
        let Some(end) = closure.end else { continue };
        let patterns = split_args(m, closure.open + 1, closure.close);
        let calls = passed(file, all, closure, patterns.len());
        found.push((closure.close, Step::Params { patterns, calls, end }));
    }
    found
}

/// What the parameters of a closure can get: the arguments of each call of the local that a `let` gives it to, or
/// what its method is called on, for a closure with one parameter. Each comes with the place of the call.
fn passed(file: &File, all: &[Callable], closure: &Closure, count: usize) -> Vec<(usize, Vec<Span>)> {
    let m = &file.m;
    if let Some(named) = all.iter().position(|c| c.scope.is_some() && c.body.0 == closure.close) {
        // A local that gets its value after the closure gives that value, as in `let want = frame; check(want);`, or an
        // empty span when the value is not known.
        let given = |arg: Span| {
            let mut value = unborrowed(m, arg);
            for _ in 0..STEPS {
                let name = String::from_utf8_lossy(&m[value.0..value.1]);
                if name.is_empty() || !name.bytes().all(is_ident) {
                    break;
                }
                let bound = binding(m, all, &name, value.0);
                if bound == binding(m, all, &name, closure.open) {
                    break;
                }
                let Some((_, Some(Source::Let(next)))) = bound else { return (arg.0, arg.0) };
                value = unborrowed(m, next);
            }
            // In `drawn(&n)`, another object can have the name of the one that the closure sees.
            let is_same = |(at, name): &(usize, String)| binding(m, all, name, *at) == binding(m, all, name, closure.open);
            if locals(m, value).iter().all(is_same) { value } else { (arg.0, arg.0) }
        };
        let calls = calls_of(file, all, named).into_iter().filter(|(_, args)| args.len() == count);
        return calls.map(|(at, args)| (at, args.into_iter().map(given).collect())).collect();
    }
    let method = || {
        let open = enclosing_open(m, closure.open).filter(|&open| m[open] == b'(')?;
        // `for_each(|b| …)`, `walk(&mut |c| …)`: the closure is the first argument.
        let lead = norm(&m[open + 1..closure.open]);
        let head = m[..open].trim_ascii_end();
        let name = head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count();
        let is_method = m[..name].trim_ascii_end().ends_with(b".") && TAKES_VALUE.iter().any(|method| head[name..] == *method.as_bytes());
        let first = matches!(lead.as_str(), "" | "move" | "&" | "&mut" | "&mutmove");
        (count == 1 && is_method && first).then(|| (name, vec![receiver(m, name)]))
    };
    method().into_iter().collect()
}

/// What the `match` of the arm reads, or nothing when it starts before `from`.
fn matched(m: &[u8], arm: &Arm, from: usize) -> Span {
    let value = arm.owner.and_then(|(open, _)| {
        let value = words(m, b"match", from, open).pop()? + "match".len();
        loop_body(m, value).filter(|&(block, _)| block == open).map(|_| (value, open))
    });
    value.unwrap_or((arm.start, arm.start))
}

/// The bindings after the start of `reach`, and its assertions and calls, in their order. Those of a function declared
/// in it are left out: such a function sees no local of the code around it.
fn steps(file: &File, all: &[Callable], reach: &Reach) -> Vec<(usize, Step)> {
    let m = &file.m;
    let (from, to) = (reach.from + 1, reach.to);
    let own = function(all, reach.made);
    let is_own = |at: usize| function(all, at) == own;
    // The names of an arm come before those of a `let` in its guard.
    let mut found = bindings(file, all, (from, to));
    found.extend(words(m, b"let", from, to).into_iter().filter_map(|at| let_step(m, at)).filter(|&(ready, _)| ready < to));
    found.extend(words(m, b"for", from, to).into_iter().filter_map(|at| {
        let (pattern, list, block) = for_parts(m, at, to)?;
        Some((block + 1, Step::For { at, pattern, list }))
    }));
    found.retain(|&(at, _)| is_own(at));
    found.extend((from..to).filter(|&at| m[at] == b'=' && is_own(at)).filter_map(|equals| assign_step(m, all, equals, from)));
    let start = reach.after.min(to);
    // `assert_ne!` checks that the frame moved.
    for call in macro_calls(m, start, to).into_iter().filter(|call| is_assert_macro(&call.name) && !call.name.ends_with("_ne") && is_own(call.at)) {
        let operands = match guard_arg_count(&call.name) {
            0 => call.args.len(),
            count => count,
        };
        found.push((call.at, Step::Assert(call.args.into_iter().take(operands).collect(), operands == 2 && call.name.ends_with("_eq"))));
    }
    for (at, name, method) in calls_at(m, start, to).into_iter().filter(|(at, name, _)| !name.ends_with('!') && is_own(*at)) {
        let args = arguments(m, at);
        let is_check = !method && name.starts_with("assert");
        found.push((at, if is_check { Step::Assert(args, false) } else { Step::Call(method.then(|| receiver(m, at).0), args) }));
    }
    found.sort_by_key(|&(at, _)| at);
    found
}

/// The pattern of the `for` at `at` and what it goes over: a list that is written out, or the code before the
/// block.
fn for_parts(m: &[u8], at: usize, to: usize) -> Option<(Span, Span, usize)> {
    let from = at + "for".len();
    let within = words(m, b"in", from, to).into_iter().find(|&within| !m[from..within].contains(&b';') && bracket_depth(&m[from..within]) == 0)?;
    let open = skip_ws(m, within + "in".len());
    let (block, _) = loop_body(m, open)?;
    Some(((from, within), written_list(m, (open, block)).unwrap_or((open, block)), block))
}

/// The list `[…]` that is written out at the start of the expression, when what follows it keeps its entries, as
/// `.iter()` does. An adapter such as `map` or `enumerate` gives something else.
fn written_list(m: &[u8], (from, to): Span) -> Option<Span> {
    let close = matching(m, from).filter(|&close| m[from] == b'[' && close < to)?;
    let mut end = close + 1;
    loop {
        let dot = skip_ws(m, end);
        if dot >= to {
            return Some((from, close + 1));
        }
        let (start, stop) = name_at(m, dot + 1);
        if m[dot] != b'.' || !KEEPS_ENTRIES.iter().any(|name| name.as_bytes() == &m[start..stop]) {
            return None;
        }
        let open = skip_turbofish(m, skip_ws(m, stop));
        end = matching(m, open).filter(|_| m[open] == b'(')? + 1;
    }
}

/// The names in the pattern of a `for`, each with its values in a `list` that is written out:
/// `for (turn, placed) in [(0, frame), (180, turned)]`.
fn passes(m: &[u8], pattern: Span, (open, end): Span) -> Vec<(String, Vec<Span>)> {
    if m.get(open) != Some(&b'[') || matching(m, open) != end.checked_sub(1) {
        return vec![];
    }
    let names = parts(m, pattern);
    let rows: Vec<Vec<Span>> =
        split_args(m, open + 1, end - 1).into_iter().map(|row| if names.len() == 1 { vec![row] } else { parts(m, row) }).collect();
    let values = |i: usize| -> Vec<Span> { rows.iter().filter_map(|row| row.get(i).copied()).collect() };
    names.iter().enumerate().map(|(i, &(from, to))| (norm(&m[from..to]), values(i))).collect()
}

/// The parts of a tuple, or the whole of anything else.
fn parts(m: &[u8], span: Span) -> Vec<Span> {
    let (from, to) = unborrowed(m, span);
    if m.get(from) == Some(&b'(') && matching(m, from) == to.checked_sub(1) { split_args(m, from + 1, to - 1) } else { vec![(from, to)] }
}

/// Whether the expression computes a rectangle or a place from one of the locals `known`.
fn carries(m: &[u8], span: Span, known: &HashSet<String>) -> bool {
    let is_plain = |at: usize, name: &str| match name {
        "new" => PLACES.iter().any(|place| m[path_start(m, at)..at].ends_with(place.as_bytes())),
        _ => OUTLINES.contains(&name) || RECTS.contains(&name) || SIZES.contains(&name),
    };
    let calls = calls_at(m, span.0, span.1);
    takes(m, span, known) && !m[span.0..span.1].contains(&b'|') && calls.iter().all(|(at, name, _)| is_plain(*at, name))
}

/// Whether the expression has one of the locals `known` for more than its size.
fn takes(m: &[u8], span: Span, known: &HashSet<String>) -> bool {
    locals(m, span).iter().any(|(at, name)| {
        let dot = skip_ws(m, at + name.len());
        let (from, to) = name_at(m, dot + 1);
        let reads_size = m.get(dot) == Some(&b'.') && SIZES.iter().any(|size| size.as_bytes() == &m[from..to]);
        known.contains(name) && !reads_size && !is_bound_within(m, span.0, *at, name)
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file};
    use super::Hit;

    /// Helpers that make an object of point type at (5, 60), of one at (0, 0) and of one that is moved back.
    const HELPERS: &str = "fn type_node(id: u64) -> Node {\n    \
         let t = TextObject::point(Point::new(5.0, 60.0), \"II\", style());\n    Node::new(NodeId(id), NodeKind::Text(Box::new(t)))\n}\n\
         fn type_at_zero(id: u64) -> Node {\n    \
         Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(Point::new(0.0, 0.0), \"II\", style()))))\n}\n\
         fn type_moved_back(id: u64) -> Node {\n    \
         let mut t = TextObject::point(Point::new(5.0, 60.0), \"II\", style());\n    t.xf = Affine::IDENTITY;\n    \
         Node::new(NodeId(id), NodeKind::Text(Box::new(t)))\n}\n";

    /// An area frame for the object `n` of the function `type_node`.
    const AREA: &str = "let frame = Rect::new(0.0, 0.0, 200.0, 150.0);\nlet mut n = type_node(4);\n\
         if let NodeKind::Text(t) = &mut n.kind {\n    t.kind = TextKind::Area { frame: shapes::rectangle(frame) };\n}\n";

    fn hits(src: &str) -> Vec<Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "moved-frame").collect()
    }

    /// How many hits the test with this body has.
    fn in_test(body: &str) -> usize {
        hits(&format!("{HELPERS}#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_comparison_with_the_frame_before_it_moved_is_reported() {
        for compared in [
            "assert_eq!(n.geometric_bounds(), Some(frame));",
            "assert!((drawn(&n).x0 - frame.x0).abs() < 1e-6);",
            "assert!(drawn(&n).x0 == raw.parse::<f64>().unwrap() + frame.x0);",
            "assert!(n.geometric_bounds().is_some() && drawn(&n) == frame);",
            "assert!(drawn(&n) != other || drawn(&n) == frame);",
            "assert!(near(drawn(&n), apply(|| -> Rect { frame })) || ready);",
            "assert_eq!(n.geometric_bounds().is_some() && ready, frame.x0 == 0.0 || ready);",
            "assert!(near(drawn(&n).x0, match frame.x0 { x => x }));",
            "assert!(near(drawn(&n), frame));",
            "assert!(drawn(&n) == frame);",
            "assert_eq!(drawn(&n).x0 - frame.x0, 0.0);",
            "let dx = drawn(&n).x0 - frame.x0;\nassert_eq!(0.0_f64, dx);",
            "assert_eq!(drawn(&n).x0, -frame.x0);",
            "assert_eq!(drawn(&n).x0 + 1e-6 + frame.x0, 5.0);",
            "assert!(rects_near(&marks_in(&n), &[framed(frame, 1.0)]), \"marks\");",
            "let want = frame + Vec2::new(40.0, 0.0);\nassert_eq!(n.visual_bounds(), Some(want));",
            "let turned = Rect::new(-frame.x1, -frame.y1, 0.0, 0.0);\nfor (turn, placed) in [(0, frame), (180, turned)] {\n    \
             let want = placed.inflate(1.0, 1.0);\n    assert!(near(drawn(&n, turn), want));\n}",
            "for want in [frame] {\n    assert_eq!(drawn(&n), want);\n}",
            "for want in [frame, other].iter().rev().copied() {\n    assert_eq!(drawn(&n), want);\n}",
            "for (want, turn) in [(frame, 0)] {\n    assert_eq!(drawn(&n, turn), want);\n}",
            "let (want, _) = (frame, 0);\nassert_eq!(drawn(&n), want);",
            "let ((mut want, _), _) = ((frame, 0), 1);\nassert_eq!(drawn(&n), want);",
            "match frame { want => assert_eq!(drawn(&n), want) }",
            "match (0, frame) { (0, want) => assert_eq!(drawn(&n), want), _ => {} }",
            "assert!((n.geometric_bounds().is_some() && drawn(&n) == frame));",
            "let mut want = other;\nwant = frame;\nassert_eq!(drawn(&n), want);",
            "let mut want = frame;\nif ready { want = other; }\nassert_eq!(drawn(&n), want);",
            "let mut want = other;\nif ready { want = third; want = frame; }\nassert_eq!(drawn(&n), want);",
            "let mut want = frame;\n{ let mut want = frame; want = other; }\nassert_eq!(drawn(&n), want);",
            "let mut want = other;\nif ready { want = frame; if again { want = third; } }\nassert_eq!(drawn(&n), want);",
            "let mut want = other;\nif ready { if again { want = frame; } want.y0 += 1.0; }\nassert_eq!(drawn(&n), want);",
            "let mut want = frame;\nif ready { if again { want = other; } want = third; }\nassert_eq!(drawn(&n), want);",
            "let mut want = frame;\nfn reset(mut want: Rect) { want = Rect::ZERO; }\nassert_eq!(drawn(&n), want);",
            "let mut want = frame;\nfn reset(mut want: Rect) { want = Rect::ZERO }\nassert_eq!(drawn(&n), want);",
            "let mut bounds = other;\nbounds = n.geometric_bounds().unwrap();\nassert_eq!(bounds, frame);",
            "let y = frame.y0;\nassert_eq!(drawn(&n).y0, y);",
            "assert_marks_at_each_depth(&n, frame);",
            "let mut d = Document::new(9.0, 9.0);\nd.layers.push(Arc::new(n));\nlet marks = marks_in(&d);\nassert_eq!(marks, [frame]);",
            "let mut d = document();\n{ d.layers.push(Arc::new(n)); }\nassert_eq!(marks_in(&d), [frame]);",
            "let mut d = document();\nadd(&mut d, n);\nlet Some(bounds) = d.bounds() else { panic!(\"art\") };\nassert_eq!(bounds, frame);",
            "{ let n = 0; assert_eq!(n, 0); }\nassert_eq!(n.geometric_bounds(), Some(frame));",
            "{ let frame = other(); { let frame = other(); } }\nassert_eq!(drawn(&n), frame);",
            "for n in [0] { assert_eq!(n, 0); }\nassert_eq!(drawn(&n), frame);",
            "if let Some(n) = other() { assert_eq!(n, 0); }\nassert_eq!(drawn(&n), frame);",
            "while let Some(frame) = next() { use_frame(frame); }\nassert_eq!(drawn(&n), frame);",
            "let dx = drawn(&n).x0 - frame.x0;\n{ let dx = 1.0; }\nassert_eq!(dx, 0.0);",
            "if ready && let Some(b) = n.geometric_bounds() { assert_eq!(b, frame); }",
            "if let Some(b) = n.geometric_bounds() && n.kind == other { assert_eq!(b, frame); }",
            "if ready && let Some(n) = other() { assert_eq!(n, 0); }\nassert_eq!(drawn(&n), frame);",
            "match n.geometric_bounds() { Some(b) => assert_eq!(b, frame), None => {} }",
            "match other() { Some(n) => assert_eq!(n, 0), None => {} }\nassert_eq!(drawn(&n), frame);",
            "match 0 { _ if ready && let Some(b) = n.geometric_bounds() => assert_eq!(b, frame), _ => {} }",
            "let (b, count) = (n.geometric_bounds(), 0);\nassert_eq!(b, Some(frame));",
            "items().iter().for_each(|n| assert_eq!(n.id, 0));\nassert_eq!(drawn(&n), frame);",
            "n.geometric_bounds().map(|b| assert_eq!(b, frame));",
            "n.geometric_bounds().into_iter().for_each(|mut b: Rect| { b = b.abs(); assert_eq!(b, frame); });",
            "let mut d = document();\nadd(&mut d, n);\nd.walk(&mut |c| assert_eq!(drawn(c), frame));",
            "[(0, frame), (180, other)].into_iter().for_each(|(turn, want)| assert_eq!(drawn(&n, turn), want));",
            "let check = |b: Rect, want: Rect| assert_eq!(b, want);\ncheck(other, other);\ncheck(drawn(&n), frame);",
            "let check = |n: &Node, b: Rect, want: Rect| assert_eq!(b, want);\ncheck(&other, drawn(&n), frame);",
            "let check = |want: Rect| { assert_eq!(drawn(&n), want); };\ncheck(frame);",
            "let check = |b: Rect, want: Rect| assert_eq!(b, want);\nlet (b, want) = other();\nlet want = frame;\nlet b = drawn(&n);\ncheck(b, want);",
        ] {
            assert_eq!(in_test(&format!("{AREA}{compared}")), 1, "{compared}");
        }
    }

    #[test]
    fn the_type_can_be_a_local_of_the_test() {
        let moved = "let rect = Rect::new(0.0, 0.0, 9.0, 9.0);\nlet frame = shapes::rectangle(rect);\n\
             let mut t = TextObject::point(ORIGIN, \"II\", style());\nt.kind = vectorcraft_doc::TextKind::Area { frame };\n";
        let whole = "let n = node_of(t);\nassert_eq!(n.geometric_bounds(), Some(rect));";
        for (origin, compared, count) in [
            ("Point::new(300.0, 0.0)", whole, 1),
            ("craft_geom::Point::new(0.0, -5.0)", whole, 1),
            ("Point::new(0.0, 0.0)", whole, 0),
            ("Point::ZERO", whole, 0),
            ("Point::new(x, y)", whole, 0),
            ("Point::new(300.0, 0.0)", "assert_eq!(t.bounds().y0, rect.y0);", 0),
            ("Point::new(300.0, 0.0)", "assert_eq!(t.bounds().x0, rect.x0);", 1),
            ("Point::new(0.0, -5.0)", "assert_eq!(t.bounds().x1, rect.max_x());", 0),
            ("Point::new(0.0, -5.0)", "assert_eq!(t.bounds().y0, rect.min_y());", 1),
            ("Point::new(300.0, 0.0)", "let want = rect;\nassert_eq!(t.bounds().y1, want.max_y());", 0),
            ("Point::new(300.0_f64, 0.0)", whole, 1),
            ("Point::new(3_000.0, 0.0)", whole, 1),
            ("Point::new(0_f64, 0.0_f32)", whole, 0),
            ("Point::new(300.0_f64, 0.0)", "assert_eq!(t.bounds(), rect + Vec2::new(300.0, 0.0));", 0),
            ("Point::new(300.0, 0.0)", "let y = rect.y0;\nassert_eq!(t.bounds().y0, y);", 0),
            ("Point::new(300.0, 0.0)", "let y = rect.y0 + rect.height();\nassert_eq!(t.bounds().y1, y);", 0),
            ("Point::new(300.0, 0.0)", "let x = rect.x0;\nassert_eq!(t.bounds().x0, x);", 1),
            ("Point::new(300.0, 0.0)", "let dy = t.bounds().y0 - rect.y0;\nassert_eq!(dy, 0.0);", 0),
            ("Point::new(300.0, 0.0)", "let dx = t.bounds().x0 - rect.x0;\nassert_eq!(dx, 0.0);", 1),
            ("Point::new(300.0, 0.0)", "assert_eq!(t.bounds().y0, rect.y0 + rect.min_x());", 1),
            ("Point::new(300.0, 0.0)", "assert_eq!(t.bounds().y0, rect.y0 + read(rect));", 1),
        ] {
            assert_eq!(in_test(&format!("{}{compared}", moved.replace("ORIGIN", origin))), count, "{origin}: {compared}");
        }
        // `bounds` applies `xf`, and `local_bounds` does not.
        for (read, count) in [("t.bounds()", 1), ("Some(t.local_bounds())", 0)] {
            let own = format!("{moved}{whole}").replace("ORIGIN", "Point::new(300.0, 0.0)").replace("n.geometric_bounds()", read);
            assert_eq!(in_test(&own), count, "{read}");
        }
    }

    #[test]
    fn type_that_nothing_moves_is_not_reported() {
        let compared = "assert_eq!(n.geometric_bounds(), Some(frame));";
        for maker in ["type_at_zero", "type_moved_back", "other_type"] {
            assert_eq!(in_test(&format!("{}{compared}", AREA.replace("type_node", maker))), 0, "{maker}");
        }
        let away = "TextObject::point(Point::new(5.0, 60.0), \"II\", style())";
        let zero = "TextObject::point(Point::ZERO, \"II\", style())";
        for (first, last, count) in [(away, zero, 0), (zero, away, 1)] {
            for value in [
                format!("{{ let probe = {first}; measure(&probe); node_of({last}) }}"),
                format!("{{ let probe = {first}; let t = {last}; measure(&probe); node_of(t) }}"),
            ] {
                let own = AREA.replace("type_node(4)", &value);
                assert_eq!(in_test(&format!("{own}{compared}")), count, "{value}");
                let maker = format!("fn made() -> Node {value}\n#[test]\nfn t() {{\n{}{compared}\n}}\n", AREA.replace("type_node(4)", "made()"));
                assert_eq!(hits(&maker).len(), count, "{maker}");
            }
        }
        let either = AREA.replace("type_node(4)", &format!("if ready {{ {away} }} else {{ {zero} }}"));
        assert_eq!(in_test(&format!("{either}{compared}")), 0, "one of two origins");
        let unmoved = AREA.replace("t.kind =", "t.xf = Affine::IDENTITY;\n    t.kind =");
        assert_eq!(in_test(&format!("{unmoved}{compared}")), 0, "the test sets the transform");
        assert_eq!(in_test(&format!("{AREA}n.transform(back, false);\n{compared}")), 0, "the test moves the object");
    }

    #[test]
    fn assertions_without_the_place_of_the_frame_are_not_reported() {
        for other in [
            "assert_eq!(drawn(&n), drawn(&copy));",
            "assert!(n.geometric_bounds().is_some() && frame.x0 == 0.0);",
            "assert!(n.geometric_bounds().is_some() || frame.x0 == 0.0);",
            "assert!((n.geometric_bounds().is_some() && frame.x0 == 0.0));",
            "assert!(((n.geometric_bounds().is_some() && frame.x0 == 0.0) || ready));",
            "let mut want = frame;\nwant = n.geometric_bounds().unwrap();\nassert_eq!(n.geometric_bounds(), Some(want));",
            "let mut want = other;\nif ready { want = frame; want = third; }\nassert_eq!(drawn(&n), want);",
            "let mut want = other;\nif ready { if again { want = frame; } want = third; }\nassert_eq!(drawn(&n), want);",
            "fn check(n: &Node, frame: Rect) { assert_eq!(drawn(n), frame); }\ncheck(&other, moved);",
            "let mut bounds = drawn(&n);\nbounds = other;\nassert_eq!(bounds, frame);",
            "for want in [frame].map(|_| n.geometric_bounds().unwrap()) {\n    assert_eq!(n.geometric_bounds(), Some(want));\n}",
            "for (i, want) in [frame].iter().map(moved).enumerate() {\n    assert_eq!(drawn(&n, i), want);\n}",
            "for (turn, want) in lists(frame) {\n    assert_eq!(drawn(&n, turn), want);\n}",
            "let (want, _) = (other, frame);\nassert_eq!(drawn(&n), want);",
            "match (frame, other) { (_, want) => assert_eq!(drawn(&n), want) }",
            "assert!(near(drawn(&n).x0, 1.0) && apply(|| -> bool { frame.x0 > 0.0 }));",
            "let placed = drawn(&n);\nassert_eq!(placed.x0 - frame.x0, 5.0);",
            "let placed = drawn(&n);\nlet dx = placed.x0 - frame.x0;\ndebug_assert_eq!(5.0, dx);",
            "let dx = n.x0 - frame.x0;\nassert_eq!(drawn(&n).x0, dx);",
            "let dx = n.x0 - frame.x0;\nassert!(near(drawn(&n).x0, dx));",
            "let n = n.local_bounds();\nassert_eq!(n, frame);",
            "let Some(bounds) = n.estimate_bounds() else { return };\nassert_eq!(bounds, frame);",
            "for n in n.letters_box() { assert_eq!(n, frame); }",
            "assert_eq!(n.geometric_bounds().map(|b| b.width()), Some(frame.width()));",
            "assert_eq!(n.geometric_bounds(), Some(frame + Vec2::new(5.0, 60.0)));",
            "let want = frame + Point::new(5.0, 60.0).to_vec2();\nassert_eq!(drawn(&n), want);",
            "assert!(near(drawn(&n), moved), \"not at {}\", frame);",
            "let frame = drawn(&n);\nassert_eq!(frame, moved);",
            "let art = outline(frame);\nassert_eq!(art, drawn(&n));",
            "let made = |x: f64| frame.x0 + x;\nassert_eq!(made, drawn(&n));",
            "assert_ne!(drawn(&n), frame);",
            "assert!(drawn(&n) != frame);",
            "assert!(n.geometric_bounds().unwrap().x0 > frame.x0);",
            "assert!(frame.x0 < drawn(&n).x0);",
            "assert!(drawn(&n).x0 >= frame.x0);",
            "assert!(frame.x0 <= drawn(&n).x0 + raw.parse::<f64>().unwrap());",
            "{ let n = other(); assert_eq!(drawn(&n), frame); }",
            "for n in items() { assert_eq!(drawn(&n), frame); }",
            "if let Some(n) = other() { assert_eq!(drawn(&n), frame); }",
            "if ready && let Some(n) = other() { assert_eq!(drawn(&n), frame); }",
            "if let Some(a) = other() && let Some(b) = n.geometric_bounds() { assert_eq!(a, frame); }",
            "match other() { Some(n) => assert_eq!(drawn(&n), frame), None => {} }",
            "match 0 { _ if let Some(n) = other() => assert_eq!(drawn(&n), frame), _ => {} }",
            "match (other(), n.geometric_bounds()) { (Some(a), Some(b)) => assert_eq!(a, frame), _ => {} }",
            "items().iter().for_each(|n| assert_eq!(drawn(n), frame));",
            "assert!(items().iter().any(|n| drawn(n) == frame));",
            "other().map(|b| assert_eq!(b, frame));",
            "n.local_bounds().map(|b| assert_eq!(b, frame));",
            "items().walk(&mut |n| assert_eq!(drawn(n), frame));",
            "n.geometric_bounds().ok_or(frame).map_err(|b| assert_eq!(b, frame));",
            "let check = |b: Rect, want: Rect| assert_eq!(b, want);\nlet n = other();\ncheck(n, frame);",
            "let check = |b: Rect, want: Rect| assert_eq!(b, want);\nlet n = other();\ncheck(drawn(&n), frame);",
            "[frame].into_iter().map(|r| placed_by(&t, r)).for_each(|want| assert_eq!(drawn(&n), want));",
            "let mut placed = frame;\nlet check = |want: Rect| assert_eq!(drawn(&n), want);\nplaced = other;\ncheck(placed);",
            "let check = |b: Rect, want: Rect| assert_eq!(b, want);\ncheck(drawn(&n), other);\ncheck(other, frame);",
            "let check = |n: &Node, want: Rect| assert_eq!(drawn(n), want);\ncheck(&other, frame);",
            "let d = document();\n{ let mut d = document(); d.layers.push(Arc::new(n)); }\nassert_eq!(marks_in(&d), [frame]);",
            "assert!(!near(drawn(&n), frame));",
            "let back = shape(frame);\nassert_eq!(back.geometric_bounds(), Some(frame));",
        ] {
            assert_eq!(in_test(&format!("{AREA}{other}")), 0, "{other}");
        }
        let local = AREA.replace(
            "    t.kind = TextKind::Area { frame: shapes::rectangle(frame) };",
            "    t.kind = TextKind::Area { frame: shapes::rectangle(frame) };\n    let bounds = t.local_bounds();\n    assert_eq!(bounds, frame);",
        );
        assert_eq!(in_test(&local), 0, "a local keeps the bounds before the transform");
        assert_eq!(in_test(&local.replace("local_bounds", "bounds")), 1, "bounds after the transform, in the block of the change");
        let copied = AREA.replace("type_node(4);\n", "type_node(4);\nlet copy = n.clone();\n");
        assert_eq!(in_test(&format!("{copied}assert_eq!(drawn(&copy), frame);")), 0, "a copy from before the change");
        let assigned = AREA.replace("type_node(4);\n", "type_node(4);\nlet mut copy = other;\ncopy = n.clone();\n");
        assert_eq!(in_test(&format!("{assigned}assert_eq!(drawn(&copy), frame);")), 0, "a copy assigned before the change");
        assert_eq!(in_test(&format!("{assigned}copy = n.clone();\nassert_eq!(drawn(&copy), frame);")), 1, "a copy assigned after the change");
        assert_eq!(in_test(&AREA.replace("let mut n", "assert_eq!(frame, whole);\nlet mut n")), 0, "an assertion before the change");
        let written = AREA.replace("rectangle(frame)", "rectangle(Rect::new(0.0, 0.0, 9.0, 9.0))");
        assert_eq!(in_test(&format!("{written}assert_eq!(drawn(&n), frame);")), 0, "another rectangle");
    }

    #[test]
    fn a_helper_that_takes_the_rectangle_is_read_with_its_callers() {
        let helper = "fn area_node(id: u64, rect: Rect) -> Node {\n    let mut n = type_node(id);\n    \
             if let NodeKind::Text(t) = &mut n.kind {\n        t.kind = TextKind::Area { frame: shapes::rectangle(rect) };\n    }\n    n\n}\n";
        let test = |helper: &str, compared: &str| {
            let body = format!("let frame = Rect::new(0.0, 0.0, 9.0, 9.0);\n    let n = area_node(4, frame);\n    {compared}");
            hits(&format!("{HELPERS}{helper}#[test]\nfn t() {{\n    {body}\n}}\n")).len()
        };
        assert_eq!(test(helper, "assert_eq!(n.geometric_bounds(), Some(frame));"), 1);
        assert_eq!(test(helper, "assert_eq!(drawn(&n), drawn(&copy));"), 0);
        let unmoved = helper.replace("t.kind =", "t.xf = Affine::IDENTITY;\n        t.kind =");
        assert_eq!(test(&unmoved, "assert_eq!(n.geometric_bounds(), Some(frame));"), 0);
    }

    #[test]
    fn a_closure_that_takes_the_rectangle_is_read_with_its_calls() {
        let area = "let area_node = |id: u64, rect: Rect| {\n    let mut n = type_node(id);\n    if let NodeKind::Text(t) = &mut n.kind {\n        \
             t.kind = TextKind::Area { frame: shapes::rectangle(rect) };\n    }\n    n\n};\nlet frame = Rect::new(0.0, 0.0, 9.0, 9.0);\n\
             let n = area_node(4, frame);\n";
        assert_eq!(in_test(&format!("{area}assert_eq!(n.geometric_bounds(), Some(frame));")), 1);
        assert_eq!(in_test(&format!("{area}assert_eq!(n.geometric_bounds(), Some(other));")), 0);
        let within = area.replace("    n\n}", "    assert_eq!(drawn(&n), rect);\n    n\n}");
        assert_eq!(in_test(&within), 1, "an assertion in the closure");
    }

    #[test]
    fn the_hit_is_the_change_of_the_kind_and_takes_a_reason() {
        let src = |above: &str| {
            let area = AREA.replace("    t.kind", &format!("{above}    t.kind"));
            format!("{HELPERS}#[test]\nfn t() {{\n{area}assert_eq!(drawn(&n), frame);\n}}\n")
        };
        let plain = src("");
        let found = hits(&plain);
        let line = |text: &str| plain.lines().position(|line| line.contains(text)).map(|at| at + 1);
        assert_eq!(found.iter().map(|hit| (Some(hit.line), hit.test.as_str())).collect::<Vec<_>>(), [(line("t.kind = "), "t")]);
        // A change of the assertion, of the origin or of the object counts too.
        let gates: Vec<Option<usize>> = found[0].gates.iter().copied().map(Some).collect();
        assert_eq!(gates, ["assert_eq!(drawn", "Point::new(5.0, 60.0)", "let mut n = type_node(4)"].map(line));
        let through = plain.replace("assert_eq!(drawn(&n), frame)", "let want = frame;\nassert_eq!(drawn(&n), want)");
        let want = through.lines().position(|line| line == "let want = frame;").map(|at| at + 1);
        assert_eq!(hits(&through)[0].gates.last().copied(), want, "the local that has the frame");
        assert!(finish(&found, 0, 1, "base").is_err(), "the hit fails the check");
        assert_eq!(hits(&src("    // test-lint: allow moved-frame the outline is read before the transform\n")).len(), 0);
    }
}
