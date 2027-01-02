//! The `random-source` rule: a random value made from the time or the process id, or without the random
//! numbers it asked for.
//!
//! A key, a salt, a token or an id has to be a value that no other run gets. The time and the process id
//! repeat: two copies of the app can start in one clock step, a system gives a process id again, and a hash
//! of the two repeats with them. `getrandom` gives random numbers on each system and in the browser, and an
//! error when there are none.
//!
//! In code that ships, the rule reports two things:
//!
//! - The time (`SystemTime::now()`, `now_unix()`) or `process::id()` in the value of a name that says it is
//!   random or stands for one thing ([`RANDOM`]), such as `let salt = …`, `token: …`, `seed_from_u64(…)`
//!   or a return value of `fn new_token()`, or in what a hash reads (`h.write_u32(process::id())`).
//!   It follows the locals of the function: `let now = SystemTime::now(); let salt = mix(now);`.
//! - A read of the system's random numbers (`getrandom::fill`, `getrandom::u64`, `try_fill_bytes`) whose
//!   error is dropped (`let _ = …;`, `.ok();`) or gives another value (`.unwrap_or_default()`).
//!
//! It does not follow the time into another function or a field, and it does not read `Instant::now()`, which
//! code uses for deadlines. A parameter of a closure, a loop or a match arm holds the time when it is made from
//! it (`now.map(|since| …)`), and it hides a local of its name. The error of a `Result` is followed on its own:
//! `map` keeps the one it gets, and `ok_or` or `map_err` gives another one. A default is no other value when it
//! is that of an `Option`, and neither is a fallback that gives an error, no value or a second answer of the
//! system. The rule does not find an error that a `match` or an `if` drops. `RandomState` is a row of
//! [`super::shared_method`].

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};

use super::empty_maximum::{call_end, last_value};
use super::flow::{Callable, arguments, block_expression, callables, closure_body, is_some, name_before, plain_let, receiver, unborrowed};
use super::loops::{is_word, shipped};
use super::name_scopes::{Binders, binders};
use super::reach::param_spans;
use super::thread_spawn::{Import, builds, ends_with_word, imports, parameter_list};
use super::{
    CfgSpan, File, Hit, Rule, angle_end, annotation_start, block_like_close, block_tail, calls_at, cfg_spans_of, conditional_let, contains,
    enclosing_block, enclosing_open, inline_module_name, is_assignment, is_ident, let_pattern_end, matching, name_at, norm, pattern_names,
    skip_turbofish, skip_ws, split_args, stamp_after_attrs, statement_end, statement_start, top_level_at, turbofish_head, words,
};

type Span = (usize, usize);

/// The words of a name whose value no other run may get.
const RANDOM: &[&str] = &["entropy", "guid", "id", "key", "nonce", "salt", "secret", "seed", "token", "uuid"];

/// What gives the time or the number of the process: the functions after a type or a module.
const CLOCKS: &[(&str, &[&str])] = &[
    ("SystemTime", &["now"]),
    ("Utc", &["now"]),
    ("Local", &["now"]),
    ("Date", &["now"]),
    ("OffsetDateTime", &["now_utc", "now_local"]),
    ("process", &["id"]),
];

/// The functions of the workspace that give the time.
const OWN_CLOCKS: &[&str] = &["now_unix"];

/// The functions and the methods whose arguments a hash reads. `hash` reads the value before it.
const HASHES: &[&str] = &["chain_update", "digest", "hash_one"];

/// The methods of a hash that other types have too.
const WRITES: &[&str] = &["update", "write", "write_i64", "write_u128", "write_u32", "write_u64", "write_usize"];

/// What the names of the types that hash hold.
const HASHERS: &[&str] = &["Digest", "Hasher", "Hmac", "Md5", "RandomState", "Sha"];

/// The methods that write into a buffer.
const FILLS: &[&str] = &["copy_from_slice", "extend", "extend_from_slice", "fill"];

/// The methods that choose among the values in front of them, look at them or give them another error. Their arguments
/// give no value.
const CHOICES: &[&str] = &[
    "filter",
    "find",
    "inspect",
    "inspect_err",
    "map_err",
    "max_by",
    "max_by_key",
    "min_by",
    "min_by_key",
    "ok_or",
    "ok_or_else",
    "partition",
    "rfind",
    "skip_while",
    "take_while",
];

/// The methods that give the first parameter of their closure the value before the closure, and the others what the
/// method is called on.
const FOLDS: &[&str] = &["fold", "rfold", "scan", "try_fold", "try_rfold"];

/// The other methods whose value is only what their closure makes of its parameter.
const MAPS: &[&str] = &["and_then", "filter_map", "flat_map", "map", "map_or", "map_or_else", "map_while"];

/// The methods that give their closure the error of what they are called on. `map_or_else` gives it to its first one.
const ERRORS: &[&str] = &["inspect_err", "is_err_and", "map_err", "or_else", "unwrap_or_else"];

/// The methods whose value is the error of what they are called on.
const TAKEN_ERRORS: &[&str] = &["err", "expect_err", "unwrap_err"];

/// The methods of `Result` and `Option` that give a failure on when the value they are called on has one.
/// <https://doc.rust-lang.org/std/result/enum.Result.html>
const PASSES: &[&str] = &[
    "and",
    "and_then",
    "as_deref",
    "as_mut",
    "as_ref",
    "cloned",
    "copied",
    "filter",
    "flatten",
    "inspect",
    "inspect_err",
    "map",
    "map_err",
    "ok",
    "ok_or",
    "ok_or_else",
    "transpose",
    "zip",
];

/// The words in front of the name of an item.
const ITEMS: &[&str] = &["const", "enum", "fn", "mod", "static", "struct", "trait", "type", "union"];

/// The macros that make a text of the names in the braces of a string, with the place of that string among the
/// arguments. <https://doc.rust-lang.org/std/fmt/#named-parameters>
const FORMATS: &[(&str, usize)] = &[("format", 0), ("format_args", 0), ("write", 1), ("writeln", 1)];

/// The functions of `getrandom`, with the one that it had before version 0.3.
const SYSTEM: &[&str] = &["fill", "fill_uninit", "getrandom", "u32", "u64"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let asks = contains(&file.m, b"getrandom") || contains(&file.m, b"try_fill_bytes");
    let timed = CLOCKS.iter().any(|(owner, _)| contains(&file.m, owner.as_bytes())) || OWN_CLOCKS.iter().any(|f| contains(&file.m, f.as_bytes()));
    if !asks && !timed {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let mut cfgs = cfg_spans_of(&file.m, file.src, true);
    cfgs.extend(module_cfgs.iter().cloned().map(|pred| CfgSpan { pred, at: 0, end: 0, span: (0, m.len()) }));
    // One hit for a line.
    let mut found: BTreeMap<usize, (usize, String)> = BTreeMap::new();
    for code in builds(&m, &cfgs) {
        if asks {
            for (at, name) in dropped_errors(&code) {
                let note = format!("`{name}` can fail, and this drops the error, so the value is not random");
                found.entry(file.lines.of(at)).or_insert((at, note));
            }
        }
        if timed {
            for (at, what) in clock_values(file.src, &code) {
                let note = format!("{what} is made from the time or the process id, which repeat");
                found.entry(file.lines.of(at)).or_insert((at, note));
            }
        }
    }
    found.into_values().map(|(at, note)| file.hit(at, Rule::RandomSource, "", note)).collect()
}

/// Finds random values made from clocks in one build.
fn clock_values(src: &[u8], m: &[u8]) -> Vec<(usize, String)> {
    let clocks = clocks(m);
    let mut functions = callables(m);
    functions.extend(statics(m, &functions));
    let mut found = vec![];
    for own in functions.iter().filter(|own| own.scope.is_none()) {
        let inside = |at: usize| own.body.0 <= at && at <= own.body.1;
        // A nested function has its own locals.
        let nested: Vec<Span> = functions.iter().filter(|f| f.scope.is_none() && inside(f.span.0)).map(|f| f.span).collect();
        let its = |at: usize| inside(at) && !nested.iter().any(|&(from, to)| from <= at && at <= to);
        let clocks: Vec<usize> = clocks.iter().copied().filter(|&at| its(at)).collect();
        if clocks.is_empty() {
            continue;
        }
        found.extend(timed_values(&Timed::of(src, m, own, clocks), own, &nested).into_iter().filter(|(at, _)| its(*at) || *at == own.span.0));
    }
    found
}

/// Where `m` reads the time or the process id.
fn clocks(m: &[u8]) -> Vec<usize> {
    let imported = imports(m);
    calls_at(m, 0, m.len())
        .into_iter()
        .filter(|(at, name, method)| OWN_CLOCKS.contains(&name.as_str()) || !method && clock_call(m, &imported, *at, name))
        .map(|(at, _, _)| at)
        .collect()
}

/// Checks a clock call through a path or an imported function.
fn clock_call(m: &[u8], imported: &[Import], at: usize, name: &str) -> bool {
    if m[..at].trim_ascii_end().ends_with(b"::") {
        return call_owner(m, imported, at).is_some_and(|owner| clock_member(owner, name));
    }
    !ends_with_word(m[..at].trim_ascii_end(), "fn")
        && visible_import(m, imported, at, name)
            .is_some_and(|import| matches!(import.path.as_slice(), [.., owner, function] if clock_member(owner, function)))
}

fn clock_member(owner: &str, name: &str) -> bool {
    CLOCKS.iter().any(|&(ty, members)| owner == ty && members.contains(&name))
}

/// The statics outside of the `functions`, each as a function whose body is the value.
fn statics(m: &[u8], functions: &[Callable]) -> Vec<Callable> {
    let is_item = |&at: &usize| !m[..at].ends_with(b"'") && !functions.iter().any(|f| f.body.0 < at && at < f.body.1);
    let value = |at: usize| {
        let pattern = at + "static".len();
        let equals = binding_equals(m, pattern)?;
        let end = statement_end(m, equals);
        let from = skip_ws(m, equals + 1);
        let (_, name) = names(m, (pattern, equals)).find(|(_, name)| *name != b"mut")?;
        let name = String::from_utf8_lossy(name).into_owned();
        (from < end && end < m.len()).then(|| Callable { name, params: vec![], list: (from, from), span: (at, end), body: (from, end), scope: None })
    };
    words(m, b"static", 0, m.len()).into_iter().filter(is_item).filter_map(value).collect()
}

#[cfg(test)]
thread_local! {
    /// How many values this thread has followed to find where an error comes from or goes.
    static FOLLOWED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn count_followed() {
    #[cfg(test)]
    FOLLOWED.set(FOLLOWED.get() + 1);
}

/// What gives names of a function their value.
enum Step {
    /// A `let`, or a parameter of the function, a closure, a loop or a match arm: the names in `pattern` have a value
    /// from one of the `sources` in all of `holds`. There is none for a value that the rule does not follow.
    Bind { pattern: Span, sources: Vec<Source>, holds: Span },
    /// `name = value;`
    Assign { name: Span, value: Span },
}

/// What a name gets of the value of some code.
#[derive(Clone, Copy)]
enum Part {
    /// All of it: `row` in `let row = …;`.
    Whole,
    /// What it holds, or a part of that: `n` in `Ok(n)`, and `a` in `(a, b)`.
    Value,
    /// Its error: `e` in `Err(e)`.
    Error,
}

/// The part of the value of the code in a span.
type Source = (Part, Span);

/// The steps of the function `own`, each after the code that its value is made from.
fn steps(m: &[u8], own: &Callable) -> Vec<Step> {
    let known = binders(m);
    let mut steps = parameters(m, &known, own);
    for (at, name) in names(m, own.body) {
        steps.extend(if name == b"let" { declared(m, &known, own, at) } else { assignment(m, own, (at, at + name.len())) });
    }
    steps.sort_by_key(|&(known, _)| known);
    steps.into_iter().map(|(_, step)| step).collect()
}

/// The parameters of the function and of each closure, loop and match arm in it, with the place where their value is
/// known.
fn parameters(m: &[u8], known: &Binders, own: &Callable) -> Vec<(usize, Step)> {
    let inside = |at: usize| own.body.0 <= at && at <= own.body.1;
    let patterns = |list: Span| param_spans(m, list).into_iter().map(|(from, to)| (from, annotation_start(m, from, to)));
    let mut found = vec![];
    for pattern in parameter_list(m, own).into_iter().flat_map(patterns) {
        found.push((own.body.0, Step::Bind { pattern, sources: vec![], holds: own.body }));
    }
    for closure in known.closures().iter().filter(|closure| inside(closure.open)) {
        let Some(end) = closure.end else { continue };
        for (index, pattern) in patterns((closure.open + 1, closure.close)).enumerate() {
            let sources = passed_to(m, closure.open, index).into_iter().collect();
            found.push((closure.open, Step::Bind { pattern, sources, holds: (closure.open, end) }));
        }
    }
    for each in known.loops().iter().filter(|each| inside(each.at)) {
        let sources = vec![(Part::Value, (each.pattern.1 + "in".len(), each.scope.0))];
        found.push((each.scope.0, Step::Bind { pattern: each.pattern, sources, holds: each.scope }));
    }
    for arm in known.arms().iter().filter(|arm| inside(arm.start)) {
        let pattern = (arm.start, arm.guard);
        let sources = matched(m, arm.start).map_or(vec![], |value| taken(m, pattern, value));
        found.push((arm.start, Step::Bind { pattern, sources, holds: (arm.start, arm.end) }));
    }
    found
}

/// The `let` at `at`, with the end of its value. The conditions after the value in a chain, and the `else` of a
/// `let … else`, are no part of the value.
fn declared(m: &[u8], known: &Binders, own: &Callable, at: usize) -> Option<(usize, Step)> {
    let start = at + "let".len();
    let equals = binding_equals(m, start)?;
    let (value, holds) = if conditional_let(m, at) {
        let holds = known.condition_names(at)?;
        ((equals + 1, holds.0), holds)
    } else {
        let end = statement_end(m, equals);
        let close = enclosing_open(m, at).and_then(|open| matching(m, open)).unwrap_or(own.body.1);
        (before_else(m, (equals + 1, end)), (end, close))
    };
    let pattern = (start, annotation_start(m, start, equals));
    Some((holds.0, Step::Bind { pattern, sources: taken(m, pattern, value), holds }))
}

/// The value in `span` without the `else` block of a `let … else`.
fn before_else(m: &[u8], (from, to): Span) -> Span {
    let end = from + m[from..to].trim_ascii_end().len();
    let block = m[from..end].ends_with(b"}").then(|| enclosing_open(m, end - 1)).flatten().filter(|&open| open > from);
    let head = block.map(|open| m[from..open].trim_ascii_end()).filter(|head| ends_with_word(head, "else"));
    let value = head.map(|head| head[..head.len() - "else".len()].trim_ascii_end());
    // The value of a `let … else` ends with no `}`, and `if ready { a } else { b }` is a value itself.
    value.filter(|value| !value.ends_with(b"}")).map_or((from, to), |value| (from, from + value.len()))
}

/// What the names in the `pattern` get of the value of the code in `of`, for each alternative of the pattern
/// (`Ok(n) | Err(n)`).
fn taken(m: &[u8], (from, to): Span, of: Span) -> Vec<Source> {
    // `let (Ok(n) | Err(n)) = …;`
    let (from, to) = block_tail(m, stamp_after_attrs(m, from, to), to);
    if !m[from..to].iter().any(|c| matches!(c, b'(' | b'[' | b'{')) {
        return vec![(Part::Whole, of)];
    }
    let part = |at: usize| if last_name(m, unborrowed(m, (at, to)).0) == b"Err" { Part::Error } else { Part::Value };
    let bars = top_level_at(&String::from_utf8_lossy(&m[from..to]), "|");
    let starts = std::iter::once(from).chain(bars.into_iter().map(|bar| from + bar + 1));
    // A pattern can start with a `|`.
    starts.filter(|&at| m.get(skip_ws(m, at)) != Some(&b'|')).map(|at| (part(at), of)).collect()
}

/// The last name of the path at `at`: `Err` in `Result::Err(e)`.
fn last_name(m: &[u8], at: usize) -> &[u8] {
    let mut name = name_at(m, at);
    loop {
        let next = skip_turbofish(m, skip_ws(m, name.1));
        if !m[next..].starts_with(b"::") {
            return &m[name.0..name.1];
        }
        name = name_at(m, next + 2);
    }
}

/// The assignment to the name in `span`, with the end of its value. `None` for a name that is no statement of its own.
fn assignment(m: &[u8], own: &Callable, name: Span) -> Option<(usize, Step)> {
    let value = assigned(m, skip_ws(m, name.1)).filter(|_| m[statement_start(m, own.body.0, name.0)..name.0].trim_ascii().is_empty())?;
    Some((value.1, Step::Assign { name, value }))
}

/// The value that a [`Step`] gives.
struct Local {
    names: Vec<String>,
    /// Where the names hold the value.
    holds: Span,
    /// Whether the value is made from the time or the process id.
    clock: bool,
    /// Whether the error of the value is, for a `Result`.
    error: bool,
}

/// The names of one function that hold the time or the process id.
struct Timed<'a> {
    src: &'a [u8],
    m: &'a [u8],
    clocks: Vec<usize>,
    /// Method calls, each with the code that gives their value nothing by itself: the arguments of the [`CHOICES`], and
    /// what a method is called on that hands it to a closure ([`MAPS`], [`FOLDS`]) or gives its error ([`TAKEN_ERRORS`]).
    left_out: Vec<(usize, Span)>,
    /// The calls of the [`TAKEN_ERRORS`], each with what it is called on.
    errors: Vec<(usize, Span)>,
    /// The patterns that bind a name. They read none.
    patterns: Vec<Span>,
    /// One for each step, in their order.
    locals: Vec<Local>,
    /// The answers of [`Self::error_reads`], each for the span of some code. The names in the code get their value from
    /// steps before its end, so that a later step changes no answer.
    known: RefCell<HashMap<Span, bool>>,
}

impl<'a> Timed<'a> {
    fn of(src: &'a [u8], m: &'a [u8], own: &Callable, clocks: Vec<usize>) -> Self {
        let (mut left_out, mut errors) = (vec![], vec![]);
        for (at, name, _) in calls_at(m, own.body.0, own.body.1).into_iter().filter(|(_, _, method)| *method) {
            let (name, given) = (name.as_str(), arguments(m, at));
            // The last argument gets the value. `map_or_else(|_| 0, mix)` gives it to a function.
            let to_closure = given.last().is_some_and(|&last| closure_body(m, last).is_some());
            if CHOICES.contains(&name) {
                left_out.extend(given.first().zip(given.last()).map(|(first, last)| (at, (first.0, last.1))));
            } else if TAKEN_ERRORS.contains(&name) {
                errors.push((at, receiver(m, at)));
            } else if to_closure && (MAPS.contains(&name) || FOLDS.contains(&name)) {
                left_out.push((at, receiver(m, at)));
            }
        }
        left_out.extend(errors.iter().copied());
        let steps = steps(m, own);
        let patterns = steps.iter().filter_map(|step| match step {
            Step::Bind { pattern, .. } => Some(*pattern),
            Step::Assign { .. } => None,
        });
        let patterns = patterns.collect();
        let mut timed = Timed { src, m, clocks, left_out, errors, patterns, locals: vec![], known: RefCell::default() };
        for step in steps {
            match step {
                Step::Bind { pattern: (from, to), sources, holds } => {
                    let gets: Vec<(bool, bool)> = sources.into_iter().map(|source| timed.gives(source)).collect();
                    let (clock, error) = (gets.iter().any(|gets| gets.0), gets.iter().any(|gets| gets.1));
                    let names = pattern_names(&String::from_utf8_lossy(&m[from..to])).collect();
                    timed.locals.push(Local { names, holds, clock, error });
                }
                Step::Assign { name, value } => timed.assign(name, value),
            }
        }
        timed
    }

    /// The last value of the local `name` that holds at `at`. A parameter of a closure, a loop or a match arm hides
    /// a local of its name from around it.
    fn local(&self, name: &[u8], at: usize) -> Option<&Local> {
        self.locals.iter().rfind(|local| local.holds.0 <= at && at < local.holds.1 && local.names.iter().any(|own| own.as_bytes() == name))
    }

    /// Whether the `name` at `at` is a local that holds the time or the process id.
    fn holds_clock(&self, name: &[u8], at: usize) -> bool {
        self.local(name, at).is_some_and(|local| local.clock)
    }

    /// Takes in an assignment. After its block, which may not run, the local has the value of the assignment or the one
    /// from before it.
    fn assign(&mut self, (at, end): Span, value: Span) {
        let m = self.m;
        let name = &m[at..end];
        let Some(before) = self.local(name, at) else { return };
        let (until, clock, error) = (before.holds.1, before.clock, before.error);
        let made = self.gives((Part::Whole, value));
        let either = (made.0 || clock, made.1 || error);
        // `n += 1` keeps what `n` had.
        let inside = if m[skip_ws(m, end)] == b'=' { made } else { either };
        let block = enclosing_open(m, at).and_then(|open| matching(m, open)).unwrap_or(until);
        for (end, (clock, error)) in [(until, either), (until.min(block), inside)] {
            let names = vec![String::from_utf8_lossy(name).into_owned()];
            self.locals.push(Local { names, holds: (value.1, end), clock, error });
        }
    }

    /// Whether what a name gets from the source is made from a clock, and whether the error of that is.
    fn gives(&self, (part, span): Source) -> (bool, bool) {
        let clock = match part {
            Part::Whole => return (self.reads(span), self.error_reads(span)),
            Part::Value => self.reads(span),
            Part::Error => self.error_reads(span),
        };
        (clock, clock)
    }

    /// Whether the value of the code in `span` is made from a clock or a local that holds one, also in the text of a
    /// `format!` and in an error that the code takes out ([`Self::errors`]). What a method in the code leaves out
    /// ([`Self::left_out`]) is no part of the value.
    fn reads(&self, (from, to): Span) -> bool {
        let m = self.m;
        let leaves = |at: usize, (call, (open, close)): (usize, Span)| from <= call && call < to && open <= at && at < close;
        let counts = |at: usize| !self.left_out.iter().any(|&left_out| leaves(at, left_out));
        self.clocks.iter().any(|&at| from <= at && at < to && counts(at))
            || self.errors.iter().any(|&(call, of)| from <= call && call < to && counts(call) && self.error_reads(of))
            || names(m, (from, to)).any(|(at, name)| {
                let before = m[..at].trim_ascii_end();
                let field = before.ends_with(b".") && !before.ends_with(b"..");
                let next = skip_ws(m, at + name.len());
                let path = before.ends_with(b"::") || m[next..].starts_with(b"::");
                let binds = self.patterns.iter().any(|&(from, to)| from <= at && at < to);
                // `n = 3` gives a value to `n`, or to a parameter of a macro.
                !field && !path && !binds && !is_assignment(m, next) && self.holds_clock(name, at) && counts(at)
            })
            || captures(self.src, m, (from, to)).into_iter().any(|(at, name)| self.holds_clock(name, at) && counts(at))
    }

    /// Whether the error of the `Result` that the code in `span` gives is made from a clock or a local that holds one.
    fn error_reads(&self, span: Span) -> bool {
        if let Some(&known) = self.known.borrow().get(&span) {
            return known;
        }
        let reads = self.error_is_timed(span);
        self.known.borrow_mut().insert(span, reads);
        reads
    }

    /// The answer of [`Self::error_reads`] for code that it has not read. Methods such as `map` keep the error of what
    /// they are called on, and `ok_or` or `map_err` gives another one.
    fn error_is_timed(&self, span: Span) -> bool {
        count_followed();
        let m = self.m;
        let (from, to) = unborrowed(m, span);
        let span = block_tail(m, from, to);
        let Some(at) = last_method(m, span) else {
            return self.local(&m[span.0..span.1], span.0).map_or_else(|| self.reads(span), |local| local.error);
        };
        let (from, to) = name_at(m, at);
        let argument = arguments(m, at).first().copied().unwrap_or((to, to));
        let gives = |reads: &dyn Fn(Span) -> bool| given(m, argument).into_iter().any(reads);
        let gives_clock = || gives(&|span| self.reads(span));
        let gives_error = || gives(&|span| self.error_reads(span));
        let keeps = || self.error_reads(receiver(m, at));
        // `map_err(mix)` gives the error to a function.
        let to_function = closure_body(m, argument).is_none();
        match &m[from..to] {
            // An `Option` has no error.
            b"ok" => false,
            b"ok_or" | b"ok_or_else" => gives_clock(),
            b"map_err" => gives_clock() || to_function && keeps(),
            b"or" => gives_error(),
            b"or_else" => gives_error() || to_function && keeps(),
            b"and" | b"and_then" => keeps() || gives_error(),
            // The value can be a `Result` of its own, whose error this gives too.
            b"flatten" | b"transpose" => keeps() || self.reads(span),
            name if PASSES.iter().any(|own| own.as_bytes() == name) => keeps(),
            _ => self.reads(span),
        }
    }
}

/// What the closure at `pipe` gets its parameter `index` from: the value that its method is called on, the error of that
/// value, or what one of the [`FOLDS`] gets before the closure. `None` for a closure that no method gets.
fn passed_to(m: &[u8], pipe: usize, index: usize) -> Option<Source> {
    let open = enclosing_open(m, pipe).filter(|&open| m[open] == b'(')?;
    let at = method_before(m, open)?;
    let (from, to) = name_at(m, at);
    let one_of = |methods: &[&str]| methods.iter().any(|name| name.as_bytes() == &m[from..to]);
    if index == 0 && one_of(FOLDS) {
        return Some((Part::Value, (open + 1, pipe)));
    }
    let is_first = arguments(m, at).first().is_some_and(|&(_, end)| pipe < end);
    let part = if one_of(ERRORS) || is_first && one_of(&["map_or_else"]) { Part::Error } else { Part::Value };
    Some((part, receiver(m, at)))
}

/// The values that the argument in `span` can give: the one that it ends with and, for a closure, those of each `return`.
fn given(m: &[u8], span: Span) -> Vec<Span> {
    let body = closure_body(m, span);
    let (from, to) = unborrowed(m, (body.unwrap_or(span.0), span.1));
    let returns = if body.is_some() { words(m, b"return", from, to) } else { vec![] };
    let returned = returns.into_iter().map(|at| at + "return".len()).map(|from| (from, value_end(m, from, b"")));
    std::iter::once(block_tail(m, from, to)).chain(returned).collect()
}

/// The method whose arguments start at the bracket at `open`.
fn method_before(m: &[u8], open: usize) -> Option<usize> {
    let head = turbofish_head(m[..open].trim_ascii_end());
    let name = head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count();
    let before = head[..name].trim_ascii_end();
    (name < head.len() && before.ends_with(b".") && !before.ends_with(b"..")).then_some(name)
}

/// The method that the expression in `span` ends with a call of: `ok` in `now.elapsed().ok()`.
fn last_method(m: &[u8], (from, to): Span) -> Option<usize> {
    let close = to.checked_sub(1).filter(|&close| from < close && m[close] == b')')?;
    method_before(m, enclosing_open(m, close)?).filter(|&at| from < at)
}

/// What the `match` with the arm at `from` reads.
fn matched(m: &[u8], from: usize) -> Option<Span> {
    let (open, start) = enclosing_block(m, from)?;
    Some((words(m, b"match", start, open).last()? + "match".len(), open))
}

/// The names that the texts of the formatting macros in `span` capture: `n` in `format!("{n:x}")`.
pub(super) fn captures<'a>(src: &'a [u8], m: &[u8], span: Span) -> Vec<(usize, &'a [u8])> {
    let mut found = vec![];
    for (at, name) in names(m, span) {
        let Some(&(_, text)) = FORMATS.iter().find(|(format, _)| format.as_bytes() == name) else { continue };
        let bang = skip_ws(m, at + name.len());
        let open = skip_ws(m, bang + 1);
        let Some(close) = matching(m, open).filter(|_| m[bang] == b'!') else { continue };
        found.extend(captured(src, m, split_args(m, open + 1, close).get(text..).unwrap_or_default()));
    }
    found
}

/// The names that a format text captures. `arguments` are the text and what follows it.
pub(super) fn captured<'a>(src: &'a [u8], m: &[u8], arguments: &[Span]) -> Vec<(usize, &'a [u8])> {
    let Some((&text, given)) = arguments.split_first() else { return vec![] };
    // `format!("{n}", n = 3)` captures no local.
    let is_given = |name: &[u8]| {
        given.iter().any(|&(from, _)| {
            let (from, to) = name_at(m, from);
            &m[from..to] == name && is_assignment(m, skip_ws(m, to))
        })
    };
    placeholders(src, m, text).into_iter().filter(|(_, name)| !is_given(name)).collect()
}

/// The names in the braces of a format text. `{{` is a brace of the text.
fn placeholders<'a>(src: &'a [u8], m: &[u8], (from, to): Span) -> Vec<(usize, &'a [u8])> {
    let mut found = vec![];
    let mut at = skip_ws(m, from);
    // The braces of `\u{e9}` hold a character, except in a raw string or after a `\\`.
    let is_raw = m.get(at) == Some(&b'r');
    let is_character = |brace: usize| {
        let escape = src[..brace].strip_suffix(b"u").unwrap_or_default();
        !is_raw && escape.iter().rev().take_while(|&&c| c == b'\\').count() % 2 == 1
    };
    // A comment is blank here, also one after the text.
    let to = m[..to].trim_ascii_end().len();
    while at < to {
        let name = at + 1;
        if src[at] != b'{' || m[at] == b'{' {
            at += 1;
        } else if src.get(name) == Some(&b'{') {
            at += 2;
        } else {
            let end = name + src[name..to].iter().take_while(|&&c| is_ident(c)).count();
            if end > name && matches!(src.get(end), Some(b'}' | b':')) && !is_character(at) {
                found.push((name, &src[name..end]));
            }
            at = end;
        }
    }
    found
}

/// The names in `span`, with their places.
fn names(m: &[u8], (from, to): Span) -> impl Iterator<Item = (usize, &[u8])> {
    let starts = move |&at: &usize| (m[at].is_ascii_alphabetic() || m[at] == b'_') && !at.checked_sub(1).is_some_and(|i| is_ident(m[i]));
    (from..to).filter(starts).map(move |at| (at, &m[at..at + m[at..to].iter().take_while(|&&c| is_ident(c)).count()]))
}

/// Whether the name says that its value is random.
fn is_random(name: &[u8]) -> bool {
    name.split(|&c| c == b'_').any(|word| RANDOM.iter().any(|random| word.eq_ignore_ascii_case(random.as_bytes())))
}

/// The random values and the hashes of the function `own` that the time or the process id goes into.
fn timed_values(timed: &Timed, own: &Callable, nested: &[Span]) -> Vec<(usize, String)> {
    let m = timed.m;
    let mut found = vec![];
    if is_random(own.name.as_bytes()) && (last_value(m, own).is_some_and(|value| timed.reads(value)) || returns_clock(timed, own, nested)) {
        found.push((own.span.0, format!("the value of `{}`", own.name)));
    }
    for (at, name) in names(m, own.body).filter(|(_, name)| is_random(name)) {
        if value_of(m, at, name).is_some_and(|value| timed.reads(value)) {
            found.push((at, format!("`{}`", String::from_utf8_lossy(name))));
        }
    }
    for (at, name, method) in calls_at(m, own.body.0, own.body.1) {
        let arguments = arguments(m, at);
        let read = if method && name == "hash" {
            !arguments.is_empty() && timed.reads(receiver(m, at))
        } else {
            (HASHES.contains(&name.as_str()) || method && WRITES.contains(&name.as_str()) && is_of_hasher(m, own, at))
                && arguments.into_iter().any(|argument| timed.reads(argument))
        };
        if read {
            found.push((at, format!("what `{name}` reads")));
        }
    }
    found
}

/// Checks explicit returns outside nested functions.
fn returns_clock(timed: &Timed, own: &Callable, nested: &[Span]) -> bool {
    let m = timed.m;
    words(m, b"return", own.body.0, own.body.1).into_iter().any(|at| {
        let from = at + "return".len();
        !nested.iter().any(|&(start, end)| start <= at && at <= end) && timed.reads((from, value_end(m, from, b"")))
    })
}

/// Whether the method at `at` is one of a hash: the code before it in the statement names a hasher, or the
/// local or the parameter that it is called on gets one.
fn is_of_hasher(m: &[u8], own: &Callable, at: usize) -> bool {
    let named = |(from, to): Span| HASHERS.iter().any(|hasher| contains(&m[from..to], hasher.as_bytes()));
    let start = statement_start(m, own.body.0, at);
    let Some((of, receiver)) = names(m, (start, at)).last().filter(|(of, name)| m[of + name.len()..at].trim_ascii() == b".") else {
        return named((start, at));
    };
    let is_field = m[..of].trim_ascii_end().ends_with(b".");
    let gets = |(at, name): (usize, &[u8])| name == receiver && value_of(m, at, name).is_some_and(named);
    named((start, at)) || !is_field && names(m, own.span).any(gets)
}

/// What the `name` at `at` gets: the value after its `=` or its `:`, the arguments of the function that it
/// is, or what a method writes into it.
fn value_of(m: &[u8], at: usize, name: &[u8]) -> Option<Span> {
    let next = skip_ws(m, at + name.len());
    match m.get(next)? {
        b':' if m.get(next + 1) != Some(&b':') && is_binding_name(&m[..at]) => assigned(m, binding_equals(m, at)?),
        // The type of a closure's parameter ends at the `|`.
        b':' if m.get(next + 1) != Some(&b':') => Some((next, value_end(m, next + 1, b"|"))),
        b'(' => matching(m, next).map(|close| (next, close)),
        b'.' | b'[' => {
            let end = value_end(m, next, b"");
            calls_at(m, next, end).into_iter().any(|(_, method, _)| FILLS.contains(&method.as_str())).then_some((next, end))
        }
        _ => assigned(m, next),
    }
}

/// Checks whether the code before a name declares a local or a static.
fn is_binding_name(before: &[u8]) -> bool {
    let before = before.trim_ascii_end();
    let before = if ends_with_word(before, "mut") { before[..before.len() - 3].trim_ascii_end() } else { before };
    ends_with_word(before, "let") || ends_with_word(before, "static")
}

/// Finds the initializer after a binding's pattern and type.
fn binding_equals(m: &[u8], pattern: usize) -> Option<usize> {
    let end = let_pattern_end(m, pattern);
    let annotation = annotation_start(m, pattern, end);
    if annotation == end {
        return (m.get(end) == Some(&b'=')).then_some(end);
    }
    let mut at = annotation + 1;
    while let Some(&c) = m.get(at) {
        at = match c {
            b'=' => return Some(at),
            b';' | b',' | b')' | b']' | b'}' | b'|' => return None,
            b'<' => angle_end(m, at),
            b'(' | b'[' | b'{' => matching(m, at)? + 1,
            _ => at + 1,
        };
    }
    None
}

/// The value after the `=`, the `^=` or the like at `at`.
fn assigned(m: &[u8], at: usize) -> Option<Span> {
    let operator = m[at..].iter().take(2).take_while(|c| b"+-*/%&|^<>".contains(c)).count();
    // A shift has two characters before the `=`, and `<=` compares.
    let assigns = operator == 0 || operator == 2 && matches!(m[at], b'<' | b'>') || operator == 1 && !matches!(m[at], b'<' | b'>');
    let equals = at + operator;
    let value = equals + 1;
    (assigns && m.get(equals) == Some(&b'=') && !matches!(m.get(value), Some(b'=' | b'>'))).then(|| (value, value_end(m, value, b"")))
}

/// The end of the value at `from`: the `,` or the `;` after it, one of the characters of `ends`, or the end
/// of the block or the list.
fn value_end(m: &[u8], from: usize, ends: &[u8]) -> usize {
    let mut at = from;
    while at < m.len() {
        match m[at] {
            c if ends.contains(&c) => return at,
            b',' | b';' | b')' | b']' | b'}' => return at,
            b'(' | b'[' | b'{' => at = matching(m, at).map_or(m.len(), |close| close + 1),
            _ => at += 1,
        }
    }
    m.len()
}

/// The reads of the system's random numbers whose error nothing sees, with the name of each function.
fn dropped_errors(m: &[u8]) -> Vec<(usize, String)> {
    let imported = imports(m);
    let failures = Failures { m, imported: &imported, kept: RefCell::default() };
    calls_at(m, 0, m.len())
        .into_iter()
        .filter_map(|(at, name, method)| {
            let called = system_call(m, &imported, at, &name, method)?;
            failures.drops_error(at).then_some((at, called))
        })
        .collect()
}

/// The function that the call of `name` at `at` is, if it reads the system's random numbers.
fn system_call(m: &[u8], imported: &[Import], at: usize, name: &str, method: bool) -> Option<String> {
    let path = m[..at].trim_ascii_end();
    if method {
        return (name == "try_fill_bytes").then(|| name.to_owned());
    }
    if path.ends_with(b"::") {
        return match call_owner(m, imported, at)? {
            "TryRng" if name == "try_fill_bytes" => Some("TryRng::try_fill_bytes".to_owned()),
            "getrandom" if SYSTEM.contains(&name) => Some(format!("getrandom::{name}")),
            _ => None,
        };
    }
    if ends_with_word(path, "fn") {
        return None;
    }
    imported_function(m, imported, at, name).map(|function| format!("getrandom::{function}"))
}

/// Finds the imported system random function visible at the call.
fn imported_function<'a>(m: &[u8], imports: &'a [Import], at: usize, name: &str) -> Option<&'a str> {
    match visible_import(m, imports, at, name)?.path.as_slice() {
        [owner, function] if owner == "getrandom" && SYSTEM.contains(&function.as_str()) => Some(function),
        _ => None,
    }
}

/// Finds the name before the call's `::` separator and resolves it if it is an imported name.
fn call_owner<'a>(m: &'a [u8], imports: &'a [Import], at: usize) -> Option<&'a str> {
    let path = m[..at].trim_ascii_end().strip_suffix(b"::")?.trim_ascii_end();
    let len = path.iter().rev().take_while(|&&c| is_ident(c)).count();
    let start = path.len() - len;
    let owner = std::str::from_utf8(&path[start..]).ok()?;
    if !path[..start].trim_ascii_end().ends_with(b"::")
        && let Some(import) = visible_import(m, imports, at, owner)
    {
        return import.path.last().map(String::as_str);
    }
    Some(owner)
}

/// Finds the nearest import of a name without crossing a module boundary.
pub(super) fn visible_import<'a>(m: &[u8], imports: &'a [Import], at: usize, name: &str) -> Option<&'a Import> {
    let mut named = imports.iter().filter(|import| import.name == name).peekable();
    named.peek()?;
    in_scope(m, at, |block| named.clone().find(|import| import.block == block))
}

/// What `find` gives for the innermost block around `at` that it has something for, without crossing a module
/// boundary. A block is its brace, and `None` is the top of the file.
pub(super) fn in_scope<T>(m: &[u8], at: usize, find: impl Fn(Option<usize>) -> Option<T>) -> Option<T> {
    let mut block = enclosing_block(m, at).map(|(open, _)| open);
    loop {
        if let Some(found) = find(block) {
            return Some(found);
        }
        let open = block?;
        if inline_module_name(&m[..open]).is_some() {
            return None;
        }
        block = enclosing_block(m, open).map(|(parent, _)| parent);
    }
}

/// What a method makes of the failure that the value before it has.
enum Outcome {
    /// The value of the method has it: an error, no value, or what the system answers when it is asked again.
    Kept,
    /// The method gives another value in its place.
    Replaced,
    /// The code sees the failure, or the method is not one that the rule knows.
    Other,
}

/// Where the failures of the system's random numbers go in the code of one build.
struct Failures<'a> {
    m: &'a [u8],
    imported: &'a [Import],
    /// The answers of [`Self::keeps_failure`], each for the span of a fallback.
    kept: RefCell<HashMap<Span, bool>>,
}

impl Failures<'_> {
    /// Whether nothing sees the error of the call at `at`.
    fn drops_error(&self, at: usize) -> bool {
        let m = self.m;
        let Some(end) = call_end(m, at) else { return false };
        let (end, method) = self.passed_on(end);
        if let Some(outcome) = method {
            return matches!(outcome, Outcome::Replaced);
        }
        let next = skip_ws(m, end);
        match m.get(next) {
            Some(b';') => drops_statement(m, at, next + 1),
            // `drop(getrandom::fill(&mut salt));`
            Some(b')') => enclosing_open(m, at).is_some_and(|open| ends_with_word(m[..open].trim_ascii_end(), "drop")),
            _ => false,
        }
    }

    /// The end of the methods after `end` whose values have the failure of the value before them, and what the method
    /// after those makes of it. `None` when no method follows.
    fn passed_on(&self, mut end: usize) -> (usize, Option<Outcome>) {
        let m = self.m;
        // Whether a success is an `Option`, as after `.map(Some)`.
        let mut optional = false;
        loop {
            let next = skip_ws(m, end);
            if m.get(next) != Some(&b'.') {
                return (end, None);
            }
            let method = name_at(m, next + 1);
            let Some(after) = call_end(m, method.0) else { return (end, Some(Outcome::Other)) };
            match self.outcome(method, optional) {
                (Outcome::Kept, still) => (end, optional) = (after, still),
                (outcome, _) => return (end, Some(outcome)),
            }
        }
    }

    /// What the method with the name at `from..to` makes of a failure, and whether a success is an `Option` after it.
    /// `optional` tells whether it is one before the method.
    fn outcome(&self, (from, to): Span, optional: bool) -> (Outcome, bool) {
        let (m, imported) = (self.m, self.imported);
        let argument = arguments(m, from).first().copied().unwrap_or((to, to));
        let kept = |keeps: bool| if keeps { Outcome::Kept } else { Outcome::Replaced };
        match &m[from..to] {
            b"map" => (Outcome::Kept, gives_some(m, imported, argument)),
            // The default of an `Option` is no value.
            b"unwrap_or_default" => (kept(optional), false),
            b"map_or_default" => (kept(gives_some(m, imported, argument)), false),
            b"or" | b"or_else" => (kept(self.keeps_failure(argument)), optional),
            b"map_or" | b"map_or_else" | b"unwrap_or" | b"unwrap_or_else" => (kept(self.keeps_failure(argument)), false),
            b"and" | b"and_then" | b"flatten" | b"transpose" | b"zip" => (Outcome::Kept, false),
            name if PASSES.iter().any(|own| own.as_bytes() == name) => (Outcome::Kept, optional),
            _ => (Outcome::Other, false),
        }
    }

    /// Whether the fallback in `span` can stop the work, or gives no value, an error or what the system answers when it
    /// is asked again.
    fn keeps_failure(&self, span: Span) -> bool {
        if let Some(&known) = self.kept.borrow().get(&span) {
            return known;
        }
        let keeps = self.can_fail(span);
        self.kept.borrow_mut().insert(span, keeps);
        keeps
    }

    /// The answer of [`Self::keeps_failure`] for a fallback that it has not read. Each value in the fallback is followed
    /// once, however many names lead to it.
    fn can_fail(&self, (from, to): Span) -> bool {
        let m = self.m;
        if ["abort", "exit", "panic", "resume_unwind"].iter().any(|name| !words(m, name.as_bytes(), from, to).is_empty()) {
            return true;
        }
        let code = (closure_body(m, (from, to)).unwrap_or_else(|| skip_ws(m, from)), to);
        // `None::<u64>` ends with its type.
        let typed = |end: usize| m[..skip_turbofish(m, skip_ws(m, end))].trim_ascii_end().len();
        let value = |at: usize, name: &str| (receiver(m, at).0, call_end(m, at).unwrap_or_else(|| typed(at + name.len())));
        let mut next: Vec<Span> = vec![];
        for name in ["Err", "None"] {
            next.extend(words(m, name.as_bytes(), from, to).into_iter().map(|at| value(at, name)));
        }
        for (at, name, method) in calls_at(m, from, to) {
            if system_call(m, self.imported, at, &name, method).is_none() {
                continue;
            }
            // A `loop` asks until there is an answer.
            if words(m, b"loop", code.0, at).into_iter().any(|word| block_like_close(m, word).is_some_and(|close| at < close)) {
                return true;
            }
            next.push(value(at, &name));
        }
        let mut seen = HashSet::new();
        while let Some(value) = next.pop() {
            if !seen.insert(value) {
                continue;
            }
            count_followed();
            match self.leads(code, value) {
                Some(more) => next.extend(more),
                None => return true,
            }
        }
        false
    }

    /// The values that get the failure of the value at `from..to` in the `code` of a fallback: the call that it is an
    /// argument of, the uses of its name or the block that it is the value of. `None` when the fallback gives the failure
    /// on: with a `?`, a `return` or a method that stops the work, or in the value that it gives.
    fn leads(&self, code: Span, (from, to): Span) -> Option<Vec<Span>> {
        let m = self.m;
        let (end, method) = self.passed_on(to);
        let next = skip_ws(m, end);
        if method.is_some() {
            // `unwrap()` stops the work, and `is_ok()` drops the error.
            let (from, to) = name_at(m, next + 1);
            return (!matches!(&m[from..to], b"expect" | b"unwrap")).then(Vec::new);
        }
        let head = m[..from].trim_ascii_end();
        let whole = head.len() <= code.0 && next >= code.1;
        if whole || m.get(next) == Some(&b'?') || ends_with_word(head, "return") || ends_with_word(head, "break") {
            return None;
        }
        let around = enclosing_open(m, from).filter(|&open| open >= code.0);
        let Some((open, close)) = around.and_then(|open| Some((open, matching(m, open)?))) else { return Some(vec![]) };
        if m[open] != b'{' {
            // An argument of a call, or a part of a tuple or of an array.
            let callee = turbofish_head(m[..open].trim_ascii_end());
            let part = (head.len() == open + 1 || head.ends_with(b",")) && (next == close || m[next] == b',');
            let call = (name_before(callee).map_or(open, |name| receiver(m, name).0), close + 1);
            return Some(if part && !callee.ends_with(b"!") { vec![call] } else { vec![] });
        }
        // `let again = getrandom::u64();`
        let statement = skip_ws(m, statement_start(m, open, from));
        let bound = is_word(m, statement, b"let").then(|| plain_let(m, statement)).flatten();
        if let Some((name, _)) = bound.filter(|&(_, value)| value == (from, next)) {
            return Some(words(m, name.as_bytes(), next, close).into_iter().map(|at| (at, at + name.len())).collect());
        }
        // The value of an arm or of a field, or the last one of a block.
        let valued = (head.ends_with(b"=>") || head.ends_with(b":")) && (matches!(m[next], b',' | b'}') || m[end - 1] == b'}');
        let last = next == close && matches!(head.last(), Some(b'{' | b';' | b'}'));
        Some(if valued || last { block_expression(m, open).into_iter().collect() } else { vec![] })
    }
}

/// Whether the function in `span` puts its value into the `Some` of an `Option`: `Some` itself or `|n| Some(n)`.
fn gives_some(m: &[u8], imported: &[Import], (from, to): Span) -> bool {
    let Some(body) = closure_body(m, (from, to)) else { return is_option_some(m, imported, (from, to)) };
    let Some(open) = (body..to).find(|&at| m[at] == b'(') else { return false };
    is_option_some(m, imported, (body, open)) && matching(m, open).is_some_and(|close| skip_ws(m, close + 1) >= to)
}

/// Whether the path in `span` is the `Some` of an `Option`, and no import and no item of the file gives its first name
/// another meaning there.
fn is_option_some(m: &[u8], imported: &[Import], (from, to): Span) -> bool {
    let from = skip_ws(m, from).min(to);
    let path = norm(turbofish_head(m[from..to].trim_ascii_end()));
    let first = path.split("::").next().unwrap_or_default();
    let is_std = |import: &Import| matches!(import.path.first().map(String::as_str), Some("core" | "std"));
    let meaning = |block: Option<usize>| {
        let import = imported.iter().find(|import| import.name == first && import.block == block);
        import.map(is_std).or_else(|| declares(m, first, block).then_some(false))
    };
    // `::std` is always the crate.
    is_some(&path) && (first.is_empty() || in_scope(m, from, meaning).unwrap_or(true))
}

/// Whether the block, or the file outside of every block for `None`, has an item `name`.
fn declares(m: &[u8], name: &str, block: Option<usize>) -> bool {
    let (from, to) = block.map_or((0, m.len()), |open| (open, matching(m, open).unwrap_or(m.len())));
    words(m, name.as_bytes(), from, to).into_iter().any(|at| {
        let head = m[..at].trim_ascii_end();
        ITEMS.iter().any(|word| ends_with_word(head, word)) && enclosing_block(m, at).map(|(open, _)| open) == block
    })
}

/// Checks whether the statement leaves the result unused.
fn drops_statement(m: &[u8], at: usize, after: usize) -> bool {
    let block = enclosing_open(m, at);
    let start = stamp_after_attrs(m, block.map_or(0, |open| statement_start(m, open, at)), at);
    let before = &m[start..at];
    if before.strip_prefix(b"let").is_some_and(|rest| rest.first().is_some_and(u8::is_ascii_whitespace)) {
        let block_end = block.and_then(|open| matching(m, open)).unwrap_or(m.len());
        return drops_binding(m, start + "let".len(), after, block_end);
    }
    !before.contains(&b'=') && words(before, b"return", 0, before.len()).is_empty()
}

/// A named binding loses its value only if the rest of the block never names it.
fn drops_binding(m: &[u8], pattern: usize, after: usize, block_end: usize) -> bool {
    let Some(equals) = binding_equals(m, pattern) else { return false };
    let end = annotation_start(m, pattern, equals);
    let name = m[pattern..end].trim_ascii();
    let name = name.strip_prefix(b"mut").filter(|rest| rest.first().is_some_and(u8::is_ascii_whitespace)).map_or(name, <[u8]>::trim_ascii_start);
    name == b"_" || name.starts_with(b"_") && name.iter().copied().all(is_ident) && words(m, name, after, block_end).is_empty()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, counts_unchanged, lint_file};
    use super::*;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule == Rule::RandomSource).collect()
    }

    /// The lines of `body`, in a function of code that ships, that the rule reports.
    fn lines(body: &str) -> Vec<usize> {
        hits_in("crates/x/src/key.rs", &format!("fn f() -> R {{\n{body}\n}}\n")).iter().map(|h| h.line - 1).collect()
    }

    #[test]
    fn a_value_made_from_the_time_or_the_process_id_is_reported() {
        for (body, found) in [
            ("let salt = SystemTime::now().elapsed();", vec![1]),
            ("let now = std::time::SystemTime::now();\nlet nanos = now.elapsed();\nlet mut file_key: u128 = mix(nanos);", vec![3]),
            ("let seed: Result<u64, E> = Ok(now_unix());", vec![1]),
            ("let nanos = now_unix();\nlet token = format!(\"{}-{nanos:x}\", 1);", vec![2]),
            ("let pid = std::process::id();\nStdRng::seed_from_u64(pid.into())", vec![2]),
            ("Header { version: 1, nonce: Utc::now().timestamp(), size }", vec![1]),
            ("let mut salt = [0; 8];\nsalt[..4].copy_from_slice(&process::id().to_le_bytes());", vec![2]),
            ("self.document_id = now_unix();", vec![1]),
            ("if let Ok(d) = SystemTime::now().duration_since(UNIX_EPOCH) {\n    seed = d.as_nanos();\n}", vec![2]),
            // A later local of the same name.
            ("let n = now_unix();\nlet salt = n;\nlet n = 3;", vec![2]),
            ("let n = now_unix();\n{\n    let n = 3;\n    log(n);\n}\nlet salt = n;", vec![6]),
            ("let hash = |h: &mut Sha256| h.update(now_unix().to_le_bytes());", vec![1]),
            // A value given later.
            ("let mut n = 0;\nif first {\n    n = now_unix();\n}\nlet salt = n;", vec![5]),
            ("let mut n = now_unix();\nif first {\n    n = 0;\n}\nlet salt = n;", vec![5]),
            ("let mut seed = 7;\nseed ^= now_unix();", vec![2]),
            ("static RUN_TOKEN: LazyLock<u32> = LazyLock::new(|| std::process::id());", vec![1]),
            // A closure reads the locals around it, and a parameter can be made from one of its own name.
            ("let n = now_unix();\nlet make = |m: u64| {\n    let seed = n;\n    seed + m\n};", vec![3]),
            ("let now = SystemTime::now().elapsed();\nnow.map(|now| {\n    let seed = now.as_nanos();\n    seed\n})", vec![3]),
            ("let now = SystemTime::now().elapsed();\nnow.map::<u64, _>(|now| {\n    let seed = now.as_secs();\n    seed\n})", vec![3]),
            ("let now = SystemTime::now().elapsed();\nmatch now {\n    Ok(now) => {\n        let seed = now.as_nanos();\n    }\n}", vec![4]),
            ("let now = now_unix();\nfor now in now..LAST {\n    let seed = now;\n}", vec![3]),
            ("let n = 1;\nlet make = |mut n: u64| {\n    n = now_unix();\n    let seed = n;\n};\nlet salt = n;", vec![4]),
            ("let n = 1;\nlet make = |mut n: u64| {\n    if first {\n        n = now_unix();\n    }\n    let seed = n;\n};\nlet salt = n;", vec![6]),
            ("let now = now_unix();\nrows.iter().fold(now, |now, _| {\n    let seed = now;\n    seed\n})", vec![3]),
            // A parameter with a name of its own.
            ("let now = SystemTime::now().elapsed();\nlet x = now.map(|d| {\n    let salt = d.as_nanos();\n    salt\n});", vec![3]),
            ("SystemTime::now().elapsed().map(|d: Duration| {\n    let salt = d.as_nanos();\n    salt\n})", vec![2]),
            ("match SystemTime::now().elapsed() {\n    Ok(d) => {\n        let seed = d.as_nanos();\n    }\n}", vec![3]),
            ("for n in now_unix()..LAST {\n    let seed = n;\n}", vec![2]),
            ("rows.iter().fold(now_unix(), |last, _| {\n    let seed = last;\n    seed\n})", vec![2]),
            ("let now = now_unix();\nrows.iter().map(|row| row.time + now).map(|sum| {\n    let seed = sum;\n    seed\n})", vec![3]),
            ("let make = |mut n: u64| {\n    n = now_unix();\n    let seed = n;\n};", vec![3]),
            // What a closure or a function makes of the time.
            ("let id = SystemTime::now().elapsed().map(|d| d.as_nanos());", vec![1]),
            ("let id = now_unix().checked_add(1).map(mix);", vec![1]),
            ("let id = now_unix().checked_add(1).map_or_else(|| 0, mix);", vec![1]),
            ("let id = rows.iter().fold(now_unix(), |_, row| row.id);", vec![1]),
            // An error that holds the time.
            ("SystemTime::now().duration_since(start).map_err(|e| {\n    let seed = e.duration();\n    seed\n})", vec![2]),
            ("row.time.ok_or(now_unix()).unwrap_or_else(|code| {\n    let seed = code;\n    seed\n})", vec![2]),
            ("if let Err(e) = SystemTime::now().elapsed() {\n    let seed = e.duration();\n}", vec![2]),
            ("let seed = None::<u32>.ok_or(std::process::id()).unwrap_err();", vec![1]),
            ("let seed = SystemTime::now().elapsed().map(|_| 0).unwrap_or_else(|e| e.duration().as_secs());", vec![1]),
            ("let mut r = Ok(1);\nif first {\n    r = SystemTime::now().elapsed().map(|_| 0);\n}\nlet seed = r.unwrap_err();", vec![5]),
            ("let mut r = Ok(1);\nlet last = SystemTime::now().elapsed().map(|_| 0);\nr = last;\nlet seed = r.unwrap_err();", vec![4]),
            // A pattern with two alternatives.
            ("match row.time.map_err(|_| now_unix()) {\n    Ok(n) | Err(n) => {\n        let id = n;\n        id\n    }\n}", vec![3]),
            ("let (Ok(n) | Err(n)) = row.time.map_err(|_| now_unix());\nlet id = n;", vec![2]),
            // A text that captures a local.
            ("let n = now_unix();\nlet key = format!(r\"\\u{n}\");", vec![2]),
            ("let n = now_unix();\nlet key = format!(\"\\\\u{n}\");", vec![2]),
            ("let n = now_unix();\nlet key = format!(\"{{{n}}}\");", vec![2]),
            ("let n = now_unix();\nlet key = {\n    let mut text = String::new();\n    write!(text, \"{n:x}\")?;\n    text\n};", vec![2]),
            // A hash repeats with what it reads.
            ("let mut h = DefaultHasher::new();\nh.write_u32(std::process::id());\nh.finish()", vec![2]),
            ("let mut h = DefaultHasher::new();\nSystemTime::now().hash(&mut h);\nh.finish()", vec![2]),
            ("let now = now_unix();\nSha256::digest(now.to_le_bytes())", vec![2]),
        ] {
            assert_eq!(lines(body), found, "{body}");
        }
        for item in [
            "static mut RUN_TOKEN: u32 = std::process::id();\n",
            "static SEED: Result<u64, E> = Ok(now_unix());\n",
            "static TAG: LazyLock<u64> = LazyLock::new(|| {\n    let mut h = DefaultHasher::new();\n    h.write_u32(std::process::id());\n    h.finish()\n});\n",
        ] {
            assert_eq!(hits_in("crates/x/src/key.rs", item).len(), 1, "{item}");
        }
        assert_eq!(hits_in("crates/x/src/key.rs", "static STARTED: LazyLock<i64> = LazyLock::new(|| now_unix());\n"), []);
        let function = hits_in("crates/x/src/key.rs", "pub fn new_token() -> u128 {\n    let now = SystemTime::now();\n    nanos(now)\n}\n");
        assert_eq!(
            function.iter().map(|h| (h.line, h.note.as_str())).collect::<Vec<_>>(),
            [(1, "the value of `new_token` is made from the time or the process id, which repeat")]
        );
        let parameter = hits_in("crates/x/src/key.rs", "fn f(mut n: u64) {\n    n = now_unix();\n    let seed = n;\n}\n");
        assert_eq!(parameter.iter().map(|h| h.line).collect::<Vec<_>>(), [3], "a parameter of the function");
    }

    #[test]
    fn clock_values_use_the_bindings_of_each_build() {
        let body = concat!(
            "#[cfg(feature = \"clock\")]\n",
            "let n = now_unix();\n",
            "#[cfg(not(feature = \"clock\"))]\n",
            "let n = system_random()?;\n",
            "let salt = n;",
        );
        assert_eq!(lines(body), [5]);
    }

    #[test]
    fn clock_aliases_are_checked_in_scope() {
        let body = concat!(
            "{\n",
            "    use std::{process::id as pid, time::SystemTime as Clock};\n",
            "    let salt = pid();\n",
            "    let token = Clock::now();\n",
            "    {\n",
            "        use other::{id as pid, Clock};\n",
            "        let salt = pid();\n",
            "        let token = Clock::now();\n",
            "    }\n",
            "}\n",
            "let salt = pid();\n",
            "let token = Clock::now();",
        );
        assert_eq!(lines(body), [3, 4]);
    }

    #[test]
    fn explicit_returns_count_for_their_own_function() {
        let source = concat!(
            "fn new_token() -> u32 { return std::process::id(); }\n",
            "fn new_seed() -> u32 {\n",
            "    fn nested() -> u32 { return std::process::id(); }\n",
            "    return random_number();\n",
            "}\n",
        );
        assert_eq!(hits_in("crates/x/src/key.rs", source).iter().map(|h| h.line).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn hash_reads_only_its_receiver() {
        let body =
            concat!("record(now_unix(), object.hash(&mut h));\n", "now_unix().hash(&mut h);\n", "let now = now_unix();\n", "(now, 1).hash(&mut h);",);
        assert_eq!(lines(body), [2, 4]);
    }

    #[test]
    fn other_uses_of_the_time_and_the_process_id_are_not_reported() {
        for body in [
            "let tmp = path.with_extension(format!(\"{}.tmp\", std::process::id()));\nlet key = 1;",
            "let modified = now_unix();\nlet token = system_token()?;",
            // A later local of the same name.
            "let n = now_unix();\nuse_time(n);\nlet n = 3;\nlet seed = n;",
            "let mut n = now_unix();\nuse_time(n);\nn = system_random()?;\nlet seed = n;",
            // A deadline.
            "let by = Instant::now() + LIMIT;\nlet token = read(&stream, by)?;",
            // The `update` of a type that is no hash.
            "let now = now_unix();\nself.update(now);\nlet h = DefaultHasher::new();",
            "let mut h = DefaultHasher::new();\nlet now = now_unix();\nself.h.update(now);\nview.update(now);",
            "let now = now_unix();\nlet field = |key: &str| list(now).get(key);",
            "let text = \"SystemTime::now()\";\nlet salt = text;",
            // A parameter that hides the local.
            "let n = now_unix();\nlet make = |n: u64| { let seed = n; seed };\nmake(7)",
            "let n = now_unix();\nlet make = |n: u64| -> Result<u64, E> { let seed = n; Ok(seed) };\nmake(7)",
            "let n = now_unix();\nrows.iter().map(|n| { let seed = n; seed })",
            "let n = now_unix();\nfor n in 0..3 {\n    let seed = n;\n}",
            "let n = now_unix();\nmatch count {\n    Some(n) => {\n        let seed = n;\n    }\n    None => log(n),\n}",
            "let now = now_unix();\nlet id = { let (now, n) = (1, 2); n };",
            // A parameter that the time does not go into.
            "let now = now_unix();\nrows.iter().filter(|row| row.time < now).map(|row| { let id = row.id; id })",
            "let now = now_unix();\nlet old: Vec<_> = rows.iter().filter(|row| row.time < now).collect();\nfor row in old {\n    let id = row.id;\n}",
            "rows.iter().fold(now_unix(), |last, row| { let id = row.id; last })",
            "visit(now_unix(), |row| { let id = row.id; id })",
            "if let Some(d) = SystemTime::now().elapsed().ok() {\n    let id = Some(3);\n}",
            // A closure that gives a value of its own.
            "let id = SystemTime::now().elapsed().map(|_| 42);",
            "SystemTime::now().elapsed().map(|_| 42).map(|n| { let id = n; id })",
            "let id = now_unix().checked_add(1).map_or(3, |_| 4);",
            "let id = times(now_unix()).fold(0, |n, _| n + 1);",
            // An error that holds the time, and one of its own in the place of the time.
            "let id = row.id.ok_or_else(|| now_unix())?;",
            "row.id.ok_or(now_unix()).map(|n| { let id = n; id })",
            "now_unix().checked_add(1).ok_or(7).unwrap_or_else(|code| { let id = code; id })",
            "now_unix().checked_add(1).ok_or_else(|| 7).map_or_else(|code| { let id = code; id }, |_| 3)",
            "match SystemTime::now().elapsed().map_err(|_| 7) {\n    Ok(_) => 1,\n    Err(code) => {\n        let id = code;\n        id\n    }\n}",
            // A text that captures no local.
            "let n = now_unix();\nlet key = \"{n}\";",
            "let n = now_unix();\nlet key = format!(\"{{n}}\");",
            "let n = now_unix();\nlet key = format!(\"{}\", \"{n}\");",
            "let n = now_unix();\nlet key = format!(\"{n}\", n = 3);",
            "let n = now_unix();\nlet key = format!(\"{}\" /* {n} */, 3);",
            "let e9 = now_unix();\nlet key = format!(\"\\u{e9}\");",
        ] {
            assert_eq!(lines(body), [0; 0], "{body}");
        }
        // The locals of a function are not those of the one inside it.
        let nested = "fn f() {\n    let n = now_unix();\n    fn g(n: u8) {\n        let seed = n;\n    }\n    g(1);\n    log(n);\n}\n";
        assert_eq!(hits_in("crates/x/src/key.rs", nested), []);
    }

    #[test]
    fn the_error_of_a_result_is_followed_on_its_own() {
        // Each `Result`, and whether its error is made from the time or the process id.
        for (result, timed) in [
            ("SystemTime::now().elapsed()", true),
            ("SystemTime::now().elapsed().map(|_| 0)", true),
            ("SystemTime::now().elapsed().and_then(|_| Ok(0))", true),
            ("SystemTime::now().elapsed().map(|_| Ok(0)).flatten()", true),
            ("SystemTime::now().elapsed().map_err(mix)", true),
            ("SystemTime::now().elapsed().or_else(mix)", true),
            ("SystemTime::now().elapsed().map_err(|e| { if late { return e.duration(); } Duration::ZERO })", true),
            ("SystemTime::now().elapsed().or_else(|e| { if late { return Err(e); } Ok(0) })", true),
            ("row.time.and(SystemTime::now().elapsed())", true),
            ("row.time.or(SystemTime::now().elapsed())", true),
            ("row.time.ok_or(std::process::id())", true),
            ("row.time.ok_or_else(|| now_unix())", true),
            ("now_unix().checked_add(1).ok_or(7)", false),
            ("SystemTime::now().elapsed().map_err(|_| 7)", false),
            ("SystemTime::now().elapsed().map_err(|e| { log(e); 7 })", false),
            ("SystemTime::now().elapsed().map(|_| Err(7)).ok().transpose()", false),
            ("SystemTime::now().elapsed().or(Err(7))", false),
            ("SystemTime::now().elapsed().or_else(|_| Err(7))", false),
        ] {
            // Each way to take the error out, and the line of the name that gets it.
            for (body, line) in [
                (format!("let id = {result}.unwrap_err();"), 1),
                (format!("let r = {result};\nlet id = r.expect_err(\"a code\");"), 2),
                (format!("if let Some(code) = {result}.err() {{\n    let id = code;\n}}"), 2),
                (format!("{result}.unwrap_or_else(|code| {{\n    let id = code;\n    id\n}})"), 2),
                (format!("let Err(code) = {result} else {{ return }};\nlet id = code;"), 2),
                (format!("if let Err(code) = {result} && ready(code) {{\n    let id = code;\n}}"), 2),
                (format!("if let Result::<u64, u32>::Err(code) = {result} {{\n    let id = code;\n}}"), 2),
                (format!("match {result} {{\n    Ok(_) => 1,\n    | std::result::Result::Err(code) => {{\n        let id = code;\n    }}\n}}"), 4),
            ] {
                assert_eq!(lines(&body), if timed { vec![line] } else { vec![] }, "{body}");
            }
        }
    }

    /// How many values the rule follows in `body` to find where an error comes from or goes.
    fn followed(body: &str) -> usize {
        let before = FOLLOWED.get();
        lines(body);
        FOLLOWED.get() - before
    }

    #[test]
    fn a_value_is_followed_once_for_all_the_names_that_lead_to_it() {
        // Each name is made from two uses of the one before it.
        let names = |count: usize| {
            let made: String = (1..=count).map(|n| format!("    let x{n} = choose(x{0}, x{0});\n", n - 1)).collect();
            format!("let id = getrandom::u64().unwrap_or_else(|_| {{\n    let x0 = getrandom::u64().ok();\n{made}    log(x{count});\n    7\n}});")
        };
        assert_eq!(lines(&names(2)), [1]);
        // Each error is taken out of the one before it.
        let errors = |count: usize| format!("log(now_unix());\nlet n = row.time{};", ".unwrap_err().flatten()".repeat(count));
        for bodies in [[2, 5, 8].map(names), [2, 5, 8].map(errors)] {
            let [few, more, most] = bodies.each_ref().map(|body| followed(body));
            assert!(few > 0, "{}", bodies[0]);
            assert_eq!(most - more, more - few, "{}", bodies[0]);
        }
        // Each fallback holds the ones after it.
        let depth = 8;
        let nested = (0..depth).fold("getrandom::u64()".to_owned(), |inner, _| format!("getrandom::u64().or_else(|_| {inner})"));
        let count = followed(&format!("let id = {nested}?;"));
        assert!((1..=depth * depth).contains(&count), "{count}");
    }

    #[test]
    fn a_dropped_error_of_the_random_source_is_reported() {
        for (body, found) in [
            ("let _ = getrandom::fill(&mut salt);", vec![1]),
            ("#[cfg(unix)]\nlet _ = getrandom::fill(&mut bytes);", vec![2]),
            ("use getrandom as os_random;\nlet _ = os_random::fill(&mut bytes);", vec![2]),
            ("let _unused = getrandom::u64();", vec![1]),
            ("getrandom::fill(&mut salt).ok();", vec![1]),
            ("drop(getrandom::fill(&mut salt));", vec![1]),
            ("let id = getrandom::u64().unwrap_or_default();", vec![1]),
            ("let id = getrandom::u64().map(|n| n | 1).ok().unwrap_or(7);", vec![1]),
            ("let id = getrandom::u64().unwrap_or_else(|_| counter());", vec![1]),
            ("getrandom::u64().map_or_else(|_| 0, |n| check(n).unwrap_or_else(|| panic!()))", vec![1]),
            ("getrandom::u64().map_or(0, |n| check(n).unwrap_or_else(|| panic!()))", vec![1]),
            ("let _ = rng.try_fill_bytes(&mut salt);", vec![1]),
            ("let _ = TryRng::try_fill_bytes(&mut rng, &mut salt);", vec![1]),
            ("getrandom::fill(&mut salt).or_else(|_| getrandom::fill(&mut salt)).ok();", vec![1]),
            // The value that is no longer an `Option`, or never was one.
            ("let id = getrandom::u64().ok().unwrap_or_default();", vec![1]),
            ("let id = getrandom::u64().map(Some).unwrap_or_default().unwrap_or_default();", vec![1]),
            ("let id = getrandom::u64().map(Some).unwrap_or(None).unwrap_or_default();", vec![1]),
            ("let id = getrandom::u64().map(Some).map(count).unwrap_or_default();", vec![1]),
            ("let on = getrandom::u64().map(|n| Some(n).is_some()).unwrap_or_default();", vec![1]),
            ("let id = getrandom::u64().map_or_default(mix);", vec![1]),
            ("let id = getrandom::u64().map(Key::Some).unwrap_or_default();", vec![1]),
            // A `Some` of another type.
            ("struct Some(u64);\nlet id = getrandom::u64().map(Some).unwrap_or_default();", vec![2]),
            ("use key::Some;\nlet id = getrandom::u64().map(|n| Some(n)).unwrap_or_default();", vec![2]),
            ("enum Option {\n    Some(u64),\n}\nlet id = getrandom::u64().map_or_default(Option::Some);", vec![4]),
            ("let id = getrandom::u64().map(key::Option::Some).unwrap_or_default();", vec![1]),
            // A second source that is no random one, and a retry whose error is replaced.
            ("use other as os_random;\nlet id = getrandom::u64().or_else(|_| os_random::u64())?;", vec![2]),
            ("use getrandom as os_random;\nlet id = getrandom::u64().or_else(|_| os_random::u64()).unwrap_or(7);", vec![2]),
            ("use getrandom::u64 as next;\nlet id = getrandom::u64()\n    .unwrap_or_else(|_| u64::from(next().is_ok()));", vec![2]),
            ("let id = getrandom::u64().unwrap_or_else(|_| match getrandom::u64() {\n    Ok(n) => n,\n    Err(_) => 7,\n});", vec![1]),
            ("let id = getrandom::u64().unwrap_or_else(|_| {\n    let again = getrandom::u64();\n    u64::from(again.is_ok())\n});", vec![1]),
            ("let id = getrandom::u64().unwrap_or_else(|_| {\n    log(getrandom::u64());\n    7\n});", vec![1]),
            ("let id = getrandom::u64().ok().or_else(|| getrandom::u64().map_or_else(|_| Some(7), Some))?;", vec![1]),
            ("let id = getrandom::u64().ok().filter(|&n| n != 0).unwrap_or(7);", vec![1]),
            // A fallback that only compares with an error or with no value, or names them.
            ("let id = getrandom::u64().unwrap_or_else(|_| match last {\n    Some(n) => n,\n    None => 7,\n});", vec![1]),
            ("let id = getrandom::u64().unwrap_or_else(|_| u64::from(last == None));", vec![1]),
            ("let id = getrandom::u64().unwrap_or_else(|_| u64::from(matches!(last, None)));", vec![1]),
            ("let id = getrandom::u64().unwrap_or_else(|_: getrandom::Error| 7);", vec![1]),
        ] {
            assert_eq!(lines(body), found, "{body}");
        }
        let imported = "use getrandom::{fill as random_bytes};\nfn f() {\n    let _ = random_bytes(&mut salt);\n}\n";
        assert_eq!(hits_in("crates/x/src/key.rs", imported).iter().map(|h| h.line).collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn imported_random_functions_are_checked_where_they_are_in_scope() {
        let source = concat!(
            "fn first() {\n",
            "    use getrandom::u64 as next;\n",
            "    { let _ = next(); }\n",
            "}\n",
            "fn second() {\n",
            "    fn next() -> u64 { 1 }\n",
            "    let _ = next();\n",
            "}\n",
            "mod outer {\n",
            "    use getrandom::u64 as next;\n",
            "    fn first() { let _ = next(); }\n",
            "    mod inner {\n",
            "        fn next() -> u64 { 1 }\n",
            "        fn second() { let _ = next(); }\n",
            "    }\n",
            "}\n",
        );
        assert_eq!(hits_in("crates/x/src/key.rs", source).iter().map(|h| h.line).collect::<Vec<_>>(), [3, 11]);
    }

    #[test]
    fn an_error_that_the_code_sees_is_not_reported() {
        for body in [
            "getrandom::fill(&mut salt)?;",
            "getrandom::fill(&mut salt).map_err(|e| e.to_string())?;",
            "getrandom::fill(&mut salt).ok()?;",
            "getrandom::fill(&mut salt).expect(\"random numbers\");",
            "getrandom::u64().map_or_else(|e| { log::warn!(\"{e}\"); None }, Some)",
            "getrandom::u64().map_or_else(|_| None::<u64>, Some)",
            "let id = getrandom::u64().unwrap_or_else(|e| panic!(\"{e}\"));",
            "let id = getrandom::u64().or_else(|_| getrandom::u64())?;",
            "let id = getrandom::u64().or(getrandom::u64())?;",
            "use getrandom as os_random;\nlet id = getrandom::u64().or_else(|_| os_random::u64())?;",
            "use getrandom::u64 as next;\nlet id = getrandom::u64().or_else(|_| next())?;",
            "let id = getrandom::u64().map(Some).unwrap_or_default();",
            "let id = getrandom::u64().map(|n| Some(n)).ok().unwrap_or_default();",
            "let id = getrandom::u64().map_or_default(Option::Some);",
            "let id = getrandom::u64().map(move |n| Some::<u64>(n)).unwrap_or_default();",
            "use std::option::Option::{self as Maybe, Some};\nlet id = getrandom::u64().map(Some).unwrap_or_default();",
            "mod key {\n    pub struct Some(u64);\n}\nlet id = getrandom::u64().map(Some).unwrap_or_default();",
            // A fallback that gives the second answer, or its error.
            "use getrandom::u64 as next;\nlet id = getrandom::u64().or_else(|_| next().map(|n| n | 1))?;",
            "let id = getrandom::u64().unwrap_or_else(|_| getrandom::u64().expect(\"random numbers\"));",
            "let id = getrandom::u64().or_else(|_| {\n    let again = getrandom::u64();\n    log(2);\n    again\n})?;",
            "let id = getrandom::u64().or_else(|e| if first { getrandom::u64() } else { other(e) })?;",
            "let id = getrandom::u64().or_else(|e| match kind {\n    A => other(e),\n    _ => { Err(e) }\n})?;",
            "let id = getrandom::u64().or_else(move |_| checked(getrandom::u64()))?;",
            "let id = getrandom::u64().ok().or_else(|| getrandom::u64().ok().filter(|&n| n != 0));",
            "let id = getrandom::u64().ok().or_else(|| Some(getrandom::u64().ok()).flatten())?;",
            "getrandom::u64().ok().or_else(|| getrandom::u64().map_or_else(|_| None, Some))",
            "getrandom::u64().ok().or_else(|| {\n    getrandom::u64().map(Some).unwrap_or_default()\n})",
            "getrandom::u64().ok().or_else(|| getrandom::u64().map_or_default(Some))",
            "let id = getrandom::u64().unwrap_or_else(|_| *getrandom::u64().as_ref().expect(\"random numbers\"));",
            "let id = getrandom::u64().unwrap_or_else(|_| loop {\n    if let Ok(n) = getrandom::u64() {\n        break n;\n    }\n});",
            "let id = getrandom::u64().map(Some).or_else(|_| Ok(None))?;",
            "let key = getrandom::u64().map_or_else(|_| Key { salt: None }, Key::of);",
            "let os = getrandom::fill(&mut salt).map(|()| salt);",
            "let _value = getrandom::u64();\nlet value = _value?;",
            "getrandom::u64().ok()",
            "return getrandom::u64();",
            "if getrandom::fill(&mut salt).is_err() {\n    return None;\n}",
            "let _ = buffer.fill(0);",
        ] {
            assert_eq!(lines(body), [0; 0], "{body}");
        }
    }

    #[test]
    fn only_code_that_ships_without_an_allow_comment_is_read() {
        let src = "fn salt() -> u64 {\n    now_unix()\n}\n";
        assert_eq!(hits_in("crates/x/src/key.rs", src).iter().map(|h| (h.line, counts_unchanged(h))).collect::<Vec<_>>(), [(1, true)]);
        assert_eq!(hits_in("crates/x/src/tests.rs", src), []);
        assert_eq!(hits_in("crates/x/src/key.rs", &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
        assert_eq!(hits_in("crates/x/src/key.rs", &format!("// test-lint: allow random-source it names a log\n{src}")), []);
    }
}
