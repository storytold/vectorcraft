//! The `short-limit` rule: a test that gives the code under test a short real time limit, and then needs it to
//! succeed.
//!
//! `scanner.receive(&job, TransferLimits { retry: Duration::from_millis(650), ..limits }).unwrap()` over a real
//! socket compares no time itself, so `wall-clock` says nothing. The code under test gives up after 650 ms, and a
//! busy runner needs longer than that for a few requests. A test that expects the limit to end the work is right
//! to use a short one.
//!
//! The rule reads one function of test code at a time. A limit is a length of time above 0 and below [`ENOUGH`]:
//!
//! - in a field of a struct literal, in an argument or in an assignment to a field, when the name of the field, the
//!   function, its parameter or the argument has a word of [`LIMITS`];
//! - in any field of a type whose name ends as in [`LIMIT_TYPES`], unless a word of [`PACES`] is in its name. A
//!   whole number in a field such as `wall_time_ms` is a length of time too.
//!
//! It can be a constant or a local, also a constant of another file of the crate. From there the rule follows the
//! value through the call that takes it, the methods called on that, and the locals that hold it. It reports the limit
//! when the test needs the outcome: `unwrap()`, `expect(…)`, `?`, an `unwrap_or_else` or a `match` arm that panics,
//! `assert!(….is_ok())`, `assert_eq!(…, Ok(…))`.
//!
//! These are not reported:
//!
//! - A test that expects the limit to end the work: `unwrap_err()`, `is_err()`, `let _ = …`, or a panic for the
//!   other errors only.
//! - A function that mentions a clock (`with_clock(…)`, `Clock::Fixed(…)`), because the test decides how much
//!   time passes.
//! - A function where nothing takes real time: no socket, pipe, thread, program, file lock or wait for another
//!   thread, in it or in the functions of the file that it calls, or in the one that takes the limit.
//! - A pace (`poll`, `debounce`, `after`), also from a local named `timeout`. A late runner does no harm to one. A
//!   parameter of the function that has the name of a limit is one all the same.
//! - A value that a function of another file unwraps, and a client that a field of `self` holds.
//! - What `timed-gate` reports.
//! - A test in a file that did not change, when a constant in another file gets a shorter time. `--all` reports it.
//!
//! The rule of the same name in the `craft-design-lint` crate of craft-libs has the same words and the same limit. A
//! change to one belongs in the other too. Two things are of this repository, whose plug-ins get their limits in
//! milliseconds and before they run: the whole numbers with `wall`, and the limits of a value that is made with them.

use std::collections::{HashMap, HashSet};

use super::flow::{Callable, Source, Span, arguments, binding, callables, path_start, plain_let, receiver, source, unborrowed};
use super::reach::Functions;
use super::{
    File, Hit, Rule, calls_at, crate_of, enclosing_block, enclosing_open, in_regions, is_assignment, is_ident, let_pattern_end, mask, matching,
    parallel, skip_turbofish, skip_ws, statement_end, timed_gate, words,
};

/// The seconds from which on a busy runner does not reach a limit. Runners have stopped for more than one.
const ENOUGH: f64 = 5.0;
/// The words in the name of a field, a parameter or a function that say that a duration is a limit.
const LIMITS: &[&str] = &[
    "budget", "deadline", "expiry", "grace", "headers", "idle", "lease", "limit", "limits", "patience", "retry", "timeout", "timeouts", "ttl",
    "wait", "waits", "wall", "window", "within",
];
/// The words that say that a duration is a pace or a pause.
const PACES: &[&str] = &["after", "backoff", "debounce", "delay", "every", "interval", "pause", "poll", "sleep", "step", "tick"];
/// How the name of a type of limits ends.
const LIMIT_TYPES: &[&str] = &["Budget", "Deadlines", "Limits", "Timeouts", "Waits"];
/// The ends of the name of a field that holds a length of time as a whole number, with the seconds of one.
const UNITS: &[(&str, f64)] = &[("_ms", 1e-3), ("_millis", 1e-3), ("_secs", 1.0), ("_seconds", 1.0)];
/// Methods that keep the outcome of the call before them.
const SAME: &[&str] =
    &["and_then", "as_deref", "as_mut", "as_ref", "clone", "flatten", "inspect", "inspect_err", "map", "map_err", "ok", "ok_or_else"];
/// The first word of methods that only make or start something, or wait for a thread to end. What it does with its
/// limit comes later.
const STARTS: &[&str] = &["bind", "boot", "build", "connect", "join", "listen", "open", "serve", "spawn", "start", "try", "with"];
/// The first word of methods that do not wait for the other side.
const SENDS: &[&str] = &["flush", "send", "write"];
/// The first word of the methods that look at a value and wait for nothing.
const LOOKS: &[&str] = &["contains", "ends", "is", "starts"];
/// What the name of an error or its kind says when the time ran out, or when the test stopped the work.
const ENDED: &[&str] = &["Cancel", "Deadline", "Expired", "Hung", "TimedOut", "Timeout", "WouldBlock"];
/// Methods that say how a socket or a value is, without a wait.
const QUIET: &[&str] = &["err", "expect_err", "is_err", "is_none", "local_addr", "peer_addr", "shutdown", "take_error", "unwrap_err"];
/// The types whose use is real I/O.
const IO_TYPES: &[&str] = &["TcpListener", "TcpStream", "UdpSocket", "UnixDatagram", "UnixListener", "UnixStream"];
/// The calls that start a thread or a program, lock a file or wait for another thread.
const IO_CALLS: &[&str] = &[
    "lock_exclusive",
    "lock_shared",
    "pipe",
    "recv_deadline",
    "recv_timeout",
    "spawn",
    "spawn_scoped",
    "try_lock_exclusive",
    "try_lock_shared",
    "wait_timeout",
    "wait_timeout_while",
];
/// The macros that fail the test when their condition does not hold.
const ASSERTS: &[&str] = &["assert", "debug_assert", "prop_assert"];

/// By crate, what its files declare that the rule needs.
pub type Limits = HashMap<String, Declared>;

/// What a file or a crate declares. A name that two places give another meaning has none.
#[derive(Default)]
pub struct Declared {
    /// The constants that are a duration, in seconds.
    durations: HashMap<String, Option<f64>>,
    /// The functions with a parameter whose name or type means a limit.
    functions: HashMap<String, Option<Taker>>,
}

/// A function that takes a limit, or a type of limits.
#[derive(Clone, PartialEq)]
struct Taker {
    /// Which of its parameters have the name of a limit, without `self`.
    limits: Vec<bool>,
    /// Whether it does real work.
    works: bool,
}

impl Declared {
    fn of(m: &[u8], functions: &Functions) -> Self {
        let mut declared = Self::default();
        let mut unread: Vec<(&str, Span)> = vec![];
        for at in words(m, b"const", 0, m.len()).into_iter().chain(words(m, b"static", 0, m.len())) {
            let from = skip_ws(m, at + m[at..].iter().take_while(|&&c| is_ident(c)).count());
            let name = word_at(m, from);
            let equals = let_pattern_end(m, from);
            if !name.is_empty() && m.get(equals) == Some(&b'=') && !words(m, b"Duration", from, equals).is_empty() {
                unread.push((name, (equals + 1, statement_end(m, equals))));
            }
        }
        // A constant can be made from one that comes after it.
        loop {
            let lengths = Lengths { m, all: &[], own: &declared, others: None };
            let read: Vec<Option<f64>> = unread.iter().map(|&(_, value)| lengths.of(value, value.0)).collect();
            let done = read.iter().all(Option::is_none);
            let mut left = vec![];
            for (constant, value) in unread.into_iter().zip(read) {
                if value.is_some() || done {
                    declared.add_duration(constant.0, value);
                } else {
                    left.push(constant);
                }
            }
            if done {
                break;
            }
            unread = left;
        }
        for at in words(m, b"fn", 0, m.len()) {
            let name = word_at(m, skip_ws(m, at + "fn".len()));
            let Some(f) = functions.named(name).find(|f| f.span.0 == at) else { continue };
            let limits: Vec<bool> = f.params.iter().map(|param| names_a_limit(param)).collect();
            let head = &m[f.span.0..f.body.0];
            let typed = head.split(|&c| !is_ident(c)).any(|word| LIMIT_TYPES.iter().any(|end| word.ends_with(end.as_bytes())));
            let taker = (typed || limits.contains(&true)).then(|| Taker { limits, works: works(m, functions, f.body) });
            declared.add_function(name, taker);
        }
        declared
    }

    fn add_duration(&mut self, name: &str, value: Option<f64>) {
        self.durations.entry(name.to_owned()).and_modify(|known| *known = known.filter(|_| *known == value)).or_insert(value);
    }

    fn add_function(&mut self, name: &str, taker: Option<Taker>) {
        let known = self.functions.entry(name.to_owned()).or_insert_with(|| taker.clone());
        if *known != taker {
            *known = None;
        }
    }
}

/// What the crates that `files` belong to declare.
pub(super) fn limits(files: &[(String, String)]) -> Limits {
    let read = parallel::map(files, |(_, src)| {
        (src.contains("Duration") || LIMIT_TYPES.iter().any(|end| src.contains(end))).then(|| {
            let m = mask(src);
            Declared::of(&m, &Functions::of(&m))
        })
    });
    let mut found = Limits::new();
    for ((path, _), declared) in files.iter().zip(read) {
        let Some(declared) = declared else { continue };
        let known = found.entry(crate_of(path)).or_default();
        declared.durations.iter().for_each(|(name, value)| known.add_duration(name, *value));
        declared.functions.into_iter().for_each(|(name, taker)| known.add_function(&name, taker));
    }
    found
}

pub(super) fn hits(file: &File, limits: &Limits) -> Vec<Hit> {
    let m = &file.m;
    let others = limits.get(&crate_of(file.path));
    let names_one = |name: &str| super::contains(m, name.as_bytes());
    let known = || others.is_some_and(|others| others.durations.keys().any(|name| names_one(name)));
    if file.regions.is_empty() || !(names_one("Duration") || UNITS.iter().any(|(unit, _)| names_one(unit)) || known()) {
        return vec![];
    }
    let (all, functions) = (callables(m), Functions::of(m));
    let own = Declared::of(m, &functions);
    let lengths = Lengths { m, all: &all, own: &own, others };
    let mut found: Vec<Hit> = vec![];
    for limit in lengths.limits() {
        let Some(function) = all.iter().filter(|c| c.scope.is_none() && c.body.0 < limit.at && limit.at < c.body.1).max_by_key(|c| c.body.0) else {
            continue;
        };
        if !in_regions(&file.regions, limit.at) || has_a_clock(m, function.span) || timed_gate::reports(m, limit.call) {
            continue;
        }
        let mut flow = Flow { lengths: &lengths, m, all: &all, end: function.body.1, held: HashSet::new(), works: limit.works };
        if flow.needs(&limit) && (flow.works || works(m, &functions, function.body)) {
            let note = "the code under test gets this short time limit and has to finish within it".to_owned();
            let mut hit = file.hit(limit.at, Rule::ShortLimit, file.test_at(limit.at), note);
            hit.last = file.lines.of(statement_end(m, limit.at).min(function.body.1));
            found.push(hit);
        }
    }
    found
}

/// Whether the body, or that of a function of the file that it calls, does what takes real time.
fn works(m: &[u8], functions: &Functions, body: Span) -> bool {
    functions.reached(body).into_iter().any(|(from, to)| {
        IO_TYPES.iter().any(|name| !words(m, name.as_bytes(), from, to).is_empty())
            || functions.calls_in((from, to)).iter().any(|call| {
                IO_CALLS.contains(&call.name.as_str()) || (call.name == "new" && m[path_start(m, call.at)..call.at].ends_with(b"Command::"))
            })
    })
}

/// Whether the function has a name with `clock` in it, other than a local that holds the current instant.
fn has_a_clock(m: &[u8], (from, to): Span) -> bool {
    let lets = words(m, b"let", from, to).into_iter().filter_map(|at| plain_let(m, at));
    let instants: Vec<String> = lets.filter(|&(_, value)| is_now(m, value)).map(|(name, _)| name).collect();
    m[from..to]
        .split(|&c| !is_ident(c))
        .filter(|name| name.windows("clock".len()).any(|word| word.eq_ignore_ascii_case(b"clock")))
        .any(|name| !instants.iter().any(|instant| instant.as_bytes() == name))
}

/// Whether the expression reads the current instant.
fn is_now(m: &[u8], (from, to): Span) -> bool {
    m[from..to].trim_ascii_end().ends_with(b"now()")
}

fn has_word(name: &str, list: &[&str]) -> bool {
    name.split('_').any(|word| list.contains(&word.to_ascii_lowercase().as_str()))
}

fn names_a_limit(name: &str) -> bool {
    has_word(name, LIMITS) && !has_word(name, PACES)
}

/// The name that starts at `at`, or nothing.
fn word_at(m: &[u8], at: usize) -> &str {
    let rest = m.get(at..).unwrap_or_default();
    std::str::from_utf8(&rest[..rest.iter().take_while(|&&c| is_ident(c)).count()]).unwrap_or_default()
}

/// Where the name that ends at `end` starts.
fn word_start(m: &[u8], end: usize) -> usize {
    end - m[..end].iter().rev().take_while(|&&c| is_ident(c)).count()
}

fn number(text: &[u8]) -> Option<f64> {
    let text = std::str::from_utf8(text.trim_ascii()).ok()?.replace('_', "");
    let text = ["u64", "u32", "f64", "f32"].iter().find_map(|kind| text.strip_suffix(kind)).unwrap_or(&text);
    text.starts_with(|c: char| c.is_ascii_digit()).then(|| text.parse().ok()).flatten()
}

/// The name of the call whose arguments open at `open`: where it starts, and whether it is a macro.
fn callee(m: &[u8], open: usize) -> Option<(usize, bool)> {
    let before = before_generics(m[..open].trim_ascii_end());
    let name = before.strip_suffix(b"!").map(<[u8]>::trim_ascii_end);
    let at = word_start(m, name.unwrap_or(before).len());
    let is_name = at < name.unwrap_or(before).len() && !matches!(word_at(m, at), "if" | "while" | "match" | "in" | "return" | "move" | "for" | "let");
    (m[open] == b'(' && is_name).then_some((at, name.is_some()))
}

/// `text` without the `::<…>` at its end.
fn before_generics(text: &[u8]) -> &[u8] {
    let mut depth = 0usize;
    for at in (0..text.len()).rev() {
        match text[at] {
            b'>' if at == 0 || text[at - 1] != b'-' => depth += 1,
            b'<' if depth > 0 => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return text[..at].trim_ascii_end().strip_suffix(b"::").filter(|_| text[at] == b'<').unwrap_or(text);
        }
    }
    text
}

/// A short limit that the code under test gets.
struct Limit {
    /// The limit itself.
    at: usize,
    /// The start of the name of the call or the struct that takes it, or of the assigned place.
    call: usize,
    taker: By,
    /// The work that it ends.
    does: Does,
    /// Whether it is for real work, whatever else the test does: the run of a plug-in.
    works: bool,
}

#[derive(Clone, Copy)]
enum By {
    /// A call, from the parenthesis that opens its arguments.
    Call(usize),
    /// A struct literal, from its brace.
    Struct(usize),
    Assignment,
}

/// Reads lengths of time.
struct Lengths<'a> {
    m: &'a [u8],
    all: &'a [Callable],
    own: &'a Declared,
    others: Option<&'a Declared>,
}

impl Lengths<'_> {
    /// The seconds of the expression, which stands at `pos`.
    fn of(&self, span: Span, pos: usize) -> Option<f64> {
        self.length(span, pos, 0)
    }

    fn length(&self, span: Span, pos: usize, depth: usize) -> Option<f64> {
        let m = self.m;
        let (from, to) = unborrowed(m, span);
        if from >= to || depth > 8 {
            return None;
        }
        let length = |span| self.length(span, pos, depth + 1);
        if m[from] == b'(' && matching(m, from) == Some(to - 1) {
            return length((from + 1, to - 1));
        }
        if let Some(plus) = operator(m, (from, to), b"+") {
            // `Instant::now() + LIMIT` ends this much later than now.
            let left = if self.is_instant((from, plus), pos) { 0.0 } else { length((from, plus))? };
            return Some(left + length((plus + 1, to))?);
        }
        if let Some(by) = operator(m, (from, to), b"*/") {
            let (left, right) = ((from, by), (by + 1, to));
            return if m[by] == b'/' {
                Some(length(left)? / number(&m[right.0..right.1])?)
            } else {
                let times = |time, count: Span| Some(length(time)? * number(&m[count.0..count.1])?);
                times(left, right).or_else(|| times(right, left))
            };
        }
        let name_end = from + m[from..to].iter().take_while(|&&c| is_ident(c) || c == b':').count();
        let name = word_at(m, word_start(m, name_end));
        if name_end == to {
            return self.named(name, (from, to), pos, depth);
        }
        let [argument] = arguments(m, word_start(m, name_end))[..] else { return None };
        if matching(m, skip_ws(m, name_end)) != Some(to - 1) {
            return None;
        }
        let unit = match name {
            "Some" => return length(argument),
            "from_nanos" => 1e-9,
            "from_micros" => 1e-6,
            "from_millis" => 1e-3,
            "from_secs" | "from_secs_f32" | "from_secs_f64" => 1.0,
            "from_mins" => 60.0,
            _ => return None,
        };
        Some(unit * number(&m[argument.0..argument.1])?)
    }

    /// Whether the expression is the current instant, or a local that holds one.
    fn is_instant(&self, span: Span, pos: usize) -> bool {
        let m = self.m;
        let (from, to) = unborrowed(m, span);
        let name = word_at(m, from);
        is_now(m, (from, to)) || to - from == name.len() && matches!(source(m, self.all, name, pos), Some(Source::Let(value)) if is_now(m, value))
    }

    /// The seconds of the local or the constant.
    fn named(&self, name: &str, (from, to): Span, pos: usize, depth: usize) -> Option<f64> {
        if to - from == name.len()
            && let Some((_, value)) = binding(self.m, self.all, name, pos)
        {
            let Some(Source::Let(value)) = value.and_then(|_| source(self.m, self.all, name, pos)) else { return None };
            return self.length(value, value.0, depth + 1);
        }
        self.own.durations.get(name).or_else(|| self.others?.durations.get(name)).copied().flatten()
    }

    fn is_short(&self, span: Span) -> bool {
        self.of(span, span.0).is_some_and(|length| length > 0.0 && length < ENOUGH)
    }

    fn taker(&self, name: &str) -> Option<&Taker> {
        self.own.functions.get(name).or_else(|| self.others?.functions.get(name)).and_then(Option::as_ref)
    }

    fn limits(&self) -> Vec<Limit> {
        let mut found = self.in_calls();
        found.extend(self.in_structs());
        found.extend(self.assigned());
        found.sort_by_key(|limit| limit.at);
        found.dedup_by_key(|limit| limit.at);
        found
    }

    fn in_calls(&self) -> Vec<Limit> {
        let m = self.m;
        let mut found = vec![];
        for (at, name, _) in calls_at(m, 0, m.len()) {
            // A `Duration::from_millis(5)` is the limit, and does not take one.
            if name.ends_with('!') || name.starts_with("from_") || name == "Some" {
                continue;
            }
            let open = skip_turbofish(m, skip_ws(m, at + name.len()));
            let taker = self.taker(&name);
            for (i, argument) in arguments(m, at).into_iter().enumerate() {
                let (from, to) = unborrowed(m, argument);
                let parameter = taker.is_some_and(|taker| taker.limits.get(i) == Some(&true));
                // `timeout`, `Some(timeout)`.
                let end = if m[from..to].starts_with(b"Some(") { to - 1 } else { to };
                let local = word_at(m, word_start(m, m[..end].trim_ascii_end().len()));
                // In `poll_every(timeout)` the function says that it is a pace.
                let limit = parameter || names_a_limit(&name) || names_a_limit(local) && !has_word(&name, PACES);
                if limit && self.is_short(argument) {
                    found.push(Limit { at: from, call: at, taker: By::Call(open), does: limited_by(&name), works: false });
                }
            }
        }
        found
    }

    fn in_structs(&self) -> Vec<Limit> {
        let m = self.m;
        let mut found = vec![];
        for open in (0..m.len()).filter(|&open| m[open] == b'{') {
            let start = word_start(m, m[..open].trim_ascii_end().len());
            let name = word_at(m, start);
            if !name.starts_with(|c: char| c.is_ascii_uppercase()) {
                continue;
            }
            let Some(close) = matching(m, open) else { continue };
            let of_limits = LIMIT_TYPES.iter().any(|end| name.ends_with(end));
            for (from, to) in super::split_args(m, open + 1, close) {
                let at = skip_ws(m, from);
                let field = word_at(m, at);
                let colon = skip_ws(m, at + field.len());
                let value = if m.get(colon) == Some(&b':') { (skip_ws(m, colon + 1), to) } else { (at, to) };
                if field.is_empty() || !(names_a_limit(field) || of_limits && !has_word(field, PACES)) {
                    continue;
                }
                let whole = whole_number(m, field, value);
                if whole || self.is_short(value) {
                    let works = whole && is_of_a_plug_in(field);
                    found.push(Limit { at: value.0, call: start, taker: By::Struct(open), does: limited_by(field), works });
                }
            }
        }
        found
    }

    fn assigned(&self) -> Vec<Limit> {
        let m = self.m;
        let mut found = vec![];
        for equals in (0..m.len()).filter(|&at| is_assignment(m, at)) {
            let end = m[..equals].trim_ascii_end().len();
            let field = word_start(m, end);
            let name = word_at(m, field);
            if !m[..field].ends_with(b".") || !names_a_limit(name) {
                continue;
            }
            let value = (skip_ws(m, equals + 1), statement_end(m, equals));
            let whole = whole_number(m, name, value);
            if whole || self.is_short(value) {
                let works = whole && is_of_a_plug_in(name);
                found.push(Limit { at: value.0, call: field, taker: By::Assignment, does: limited_by(name), works });
            }
        }
        found
    }
}

/// Whether the field, such as `wall_time_ms`, limits the run of a plug-in. Another number of milliseconds can be a
/// setting that the test only reads back.
fn is_of_a_plug_in(field: &str) -> bool {
    has_word(field, &["wall"])
}

/// Whether the field `name` gets a short length of time as a whole number.
fn whole_number(m: &[u8], name: &str, (from, to): Span) -> bool {
    let unit = UNITS.iter().find(|(end, _)| name.ends_with(end)).map(|&(_, unit)| unit);
    unit.zip(number(&m[from..to])).is_some_and(|(unit, count)| count > 0.0 && unit * count < ENOUGH)
}

/// The last of the `operators` in the expression, outside brackets, with something on both sides.
fn operator(m: &[u8], (from, to): Span, operators: &[u8]) -> Option<usize> {
    let mut at = from;
    let mut last = None;
    while at < to {
        if let Some(close) = matching(m, at) {
            at = close;
        } else if at > from && operators.contains(&m[at]) {
            last = Some(at);
        }
        at += 1;
    }
    last
}

/// What a value is that depends on a limit.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    /// Something that has a limit and did no work under it yet, such as a client.
    Made(Does),
    /// The outcome of work under a limit.
    Outcome,
}

/// The work that a limit ends.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Does {
    /// What waits for the other side: a read, a request, a run.
    Waits,
    Writes,
}

/// Follows a limit to where the test needs the work under it to succeed.
struct Flow<'a> {
    lengths: &'a Lengths<'a>,
    m: &'a [u8],
    all: &'a [Callable],
    /// The end of the function that has the limit.
    end: usize,
    /// The locals that were followed: where each is bound, and what it holds.
    held: HashSet<(usize, String, Kind)>,
    /// Whether something that gets the limit does real work, whatever else the test does.
    works: bool,
}

impl Flow<'_> {
    fn needs(&mut self, limit: &Limit) -> bool {
        let m = self.m;
        match limit.taker {
            By::Call(open) => self.passed(open, limit.does),
            By::Struct(open) => matching(m, open).is_some_and(|close| self.follow((path_start(m, limit.call), close + 1), Kind::Made(limit.does))),
            By::Assignment => self.hold_root(receiver(m, limit.call), limit.call, statement_end(m, limit.at), limit.does),
        }
    }

    /// Whether the call whose arguments open at `open`, one of which has the limit, needs to succeed.
    fn passed(&mut self, open: usize, does: Does) -> bool {
        let m = self.m;
        let (Some((at, is_macro)), Some(close)) = (callee(m, open), matching(m, open)) else { return false };
        let name = word_at(m, at);
        // The limits in the closure of a thread are for the thread.
        if is_macro || matches!(name, "spawn" | "spawn_scoped" | "scope" | "drop") {
            return false;
        }
        self.works |= self.lengths.taker(name).is_some_and(|taker| taker.works);
        let method = m[..at].trim_ascii_end().ends_with(b".");
        if method {
            let on = receiver(m, at);
            if name.starts_with("set_") {
                return self.hold_root(on, at, close, does);
            }
            return self.follow((on.0, close + 1), kind_of(name, does));
        }
        let start = path_start(m, at);
        let owner = m[start..at].strip_suffix(b"::").map(|path| word_at(path, word_start(path, path.len())));
        let constructor = owner.is_some_and(|owner| owner.starts_with(|c: char| c.is_ascii_uppercase())) && !names_a_limit(name);
        self.follow((start, close + 1), if constructor { Kind::Made(does) } else { Kind::Outcome })
    }

    /// Follows the local that the place starts with, from `from` on, until the setter or the field at `setting` gets
    /// another value. A place that starts with a call is followed as a value:
    /// `Builder::new().set_timeout(limit).build()`.
    fn hold_root(&mut self, (start, end): Span, setting: usize, from: usize, does: Does) -> bool {
        let m = self.m;
        let name = word_at(m, start);
        match name {
            "" | "self" => false,
            _ if binding(m, self.all, name, start).is_some() => {
                let whole = self.end;
                self.end = self.replaced(&m[start..end], setting, from).unwrap_or(whole);
                let needed = self.hold(name, start, from, Kind::Made(does));
                self.end = whole;
                needed
            }
            _ => self.follow((start, end), Kind::Made(does)),
        }
    }

    /// Where the setter or the field at `setting` of `place` gets another value after `from`, in the block of the first
    /// one or in one around it.
    fn replaced(&self, place: &[u8], setting: usize, from: usize) -> Option<usize> {
        let m = self.m;
        let (method, name) = (m[skip_ws(m, setting + word_at(m, setting).len())] == b'(', word_at(m, setting));
        words(m, name.as_bytes(), from, self.end).into_iter().find(|&at| {
            let next = skip_ws(m, at + name.len());
            let sets = if method { m[next] == b'(' } else { is_assignment(m, next) };
            let (start, end) = receiver(m, at);
            let block = enclosing_block(m, at).map(|(open, _)| open);
            sets && &m[start..end] == place && block.is_some_and(|open| open < setting)
        })
    }

    /// Whether a mention of the local `name` after `from` needs the work to succeed. `known` is a place where the
    /// name has the meaning that is followed.
    fn hold(&mut self, name: &str, known: usize, from: usize, kind: Kind) -> bool {
        let m = self.m;
        let Some((bound, _)) = binding(m, self.all, name, known) else { return false };
        if !self.held.insert((bound, name.to_owned(), kind)) {
            return false;
        }
        for at in words(m, name.as_bytes(), from, self.end) {
            let head = m[..at].trim_ascii_end();
            let next = skip_ws(m, at + name.len());
            let other = (head.ends_with(b".") && !head.ends_with(b"..")) || m.get(next) == Some(&b':');
            if other || at > self.end || binding(m, self.all, name, at).is_none_or(|(own, _)| own != bound) {
                continue;
            }
            // Another value for the local, in the block of the first one or in one around it.
            if is_assignment(m, next) && enclosing_block(m, at).is_some_and(|(open, _)| open < from) {
                return false;
            }
            if self.follow((at, at + name.len()), kind) {
                return true;
            }
        }
        false
    }

    /// Follows the methods called on the value that ends at `end`, then what the code around it does with it.
    fn follow(&mut self, (start, mut end): Span, mut kind: Kind) -> bool {
        let m = self.m;
        loop {
            let next = skip_ws(m, end);
            if m.get(next) == Some(&b'?') {
                if kind == Kind::Outcome {
                    return true;
                }
                end = next + 1;
                continue;
            }
            if m.get(next) != Some(&b'.') || m.get(next + 1) == Some(&b'.') {
                break;
            }
            let at = skip_ws(m, next + 1);
            let name = word_at(m, at);
            let open = skip_turbofish(m, skip_ws(m, at + name.len()));
            let Some(close) = matching(m, open).filter(|_| m[open] == b'(') else {
                // A field, or `.await`.
                end = at + name.len().max(1);
                continue;
            };
            end = close + 1;
            kind = match self.called(name, start, (open, close), kind) {
                Ok(kind) => kind,
                Err(needed) => return needed,
            };
        }
        self.around((start, end), kind)
    }

    /// What the method `name` makes of the value that starts at `start`, or whether the test needs the work, when the
    /// method settles that.
    fn called(&self, name: &str, start: usize, (open, close): Span, kind: Kind) -> Result<Kind, bool> {
        let outcome = kind == Kind::Outcome;
        match name {
            "is_ok" | "is_ok_and" | "is_some" | "is_some_and" => return Err(outcome && self.asserted(start, false)),
            "timed_out" => return Err(self.asserted(start, true)),
            "unwrap" | "expect" => return if outcome { Err(true) } else { Ok(kind) },
            "unwrap_or_else" => return if outcome { Err(fails_in_time(self.m, (open + 1, close))) } else { Ok(kind) },
            _ if QUIET.contains(&name) || name.starts_with("set_") => return Err(false),
            _ => {}
        }
        let does = match kind {
            Kind::Made(does) if !SAME.contains(&name) => does,
            // A method that keeps the outcome, or takes something from it.
            _ => return Ok(kind),
        };
        let makes = kind_of(name, does) != Kind::Outcome;
        if !makes && SENDS.contains(&first_word(name)) != (does == Does::Writes) {
            return Err(false);
        }
        let kind = kind_of(name, does);
        // `assert!(watcher.changed())`, but not `assert!(watcher.is_open())`.
        if kind == Kind::Outcome && !LOOKS.contains(&first_word(name)) && self.asserted_alone(start, close + 1) { Err(true) } else { Ok(kind) }
    }

    /// What the code around the whole value does with it.
    fn around(&mut self, (start, end): Span, kind: Kind) -> bool {
        let m = self.m;
        let start = before_borrow(m, start);
        let head = m[..start].trim_ascii_end();
        if let Some(equals) = head.len().checked_sub(1).filter(|&at| is_assignment(m, at)) {
            return self.bound(equals, end, kind);
        }
        if word_at(m, word_start(m, head.len())) == "match" {
            return kind == Kind::Outcome && m.get(skip_ws(m, end)) == Some(&b'{') && fails_in_an_arm(m, skip_ws(m, end));
        }
        let Some(open) = enclosing_open(m, start) else { return false };
        let Some(close) = matching(m, open) else { return false };
        if m[open] == b'{' {
            let name = word_start(m, m[..open].trim_ascii_end().len());
            let in_literal = head.ends_with(b":") || matches!(head.last(), Some(b'{' | b',')) && matches!(m.get(skip_ws(m, end)), Some(b'}' | b','));
            let literal = in_literal && m[name].is_ascii_uppercase();
            return literal && self.follow((path_start(m, name), close + 1), kind);
        }
        if m[open] != b'(' {
            return false;
        }
        match callee(m, open) {
            None => self.follow((open, close + 1), kind),
            Some((at, true)) => kind == Kind::Outcome && self.in_macro(at, (open, close), (start, end)),
            Some((at, false)) if matches!(word_at(m, at), "Some" | "Ok") => self.follow((at, close + 1), kind),
            Some(_) => self.passed(open, if let Kind::Made(does) = kind { does } else { Does::Waits }),
        }
    }

    /// Whether the macro at `at` fails the test when the work whose outcome is `value` does not succeed.
    fn in_macro(&self, at: usize, (open, close): Span, value: Span) -> bool {
        match word_at(self.m, at) {
            "assert_eq" | "debug_assert_eq" | "prop_assert_eq" => equals_success(self.m, (open, close), value.0),
            "matches" => {
                let succeeds = ["Ok", "Some"].iter().any(|name| !words(self.m, name.as_bytes(), value.1, close).is_empty());
                succeeds && self.asserted(at, false)
            }
            _ => self.asserted_alone(value.0, value.1),
        }
    }

    /// Follows the value that goes to the place before the `=` at `equals`.
    fn bound(&mut self, equals: usize, end: usize, kind: Kind) -> bool {
        let m = self.m;
        let from = enclosing_open(m, equals).unwrap_or(0);
        let Some(at) = words(m, b"let", from, equals).into_iter().rfind(|&at| let_pattern_end(m, at + "let".len()) == equals) else {
            let place = m[..equals].trim_ascii_end().len();
            let name = word_start(m, place);
            return !m[..name].ends_with(b".") && self.hold(word_at(m, name), name, end, kind);
        };
        let pattern = (at + "let".len(), equals);
        let head = m[..at].trim_ascii_end();
        let condition = matches!(word_at(m, word_start(m, head.len())), "if" | "while") || head.ends_with(b"&&");
        let next = skip_ws(m, end);
        if condition {
            // `if let Err(e) = read(&mut stream) { panic!("{e}") }`
            let fails = !words(m, b"Err", pattern.0, pattern.1).is_empty() && m.get(next) == Some(&b'{');
            let other = || names_one_error(&m[pattern.0..pattern.1]) && !says_ended(&m[pattern.0..pattern.1]);
            return kind == Kind::Outcome && fails && !other() && matching(m, next).is_some_and(|close| fails_in_time(m, (next + 1, close)));
        }
        if word_at(m, next) == "else" {
            // `let Err(Timeout) = … else { panic!() }` expects the time to run out.
            let ended = [&b"Err"[..], b"None"].iter().any(|word| !words(m, word, pattern.0, pattern.1).is_empty());
            return kind == Kind::Outcome && !ended && panics(&m[next..statement_end(m, next)]);
        }
        let names: Vec<String> = pattern_names(m, pattern);
        // The names hold the value once the statement has ended.
        names.iter().any(|name| self.hold(name, next + 1, end, kind))
    }

    /// Whether an `assert!` needs the condition that starts at `start`, with a `!` in front when `negated`.
    fn asserted(&self, start: usize, negated: bool) -> bool {
        let m = self.m;
        let Some(open) = enclosing_open(m, start) else { return false };
        if !callee(m, open).is_some_and(|(at, is_macro)| is_macro && ASSERTS.contains(&word_at(m, at))) {
            return false;
        }
        // `reply.is_ok() || timed_out(&reply)` also holds when the time runs out.
        let condition = matching(m, open).and_then(|close| super::split_args(m, open + 1, close).into_iter().next());
        if condition.is_none_or(|condition| operator(m, condition, b"|").is_some()) {
            return false;
        }
        let head = m[..start].trim_ascii_end();
        let (head, not) = head.strip_suffix(b"!").map_or((head, false), |head| (head.trim_ascii_end(), true));
        not == negated && (head.len() == open + 1 || head.ends_with(b"&&"))
    }

    /// Whether the value is a whole condition of an `assert!`: `assert!(watcher.wait(limit))`.
    fn asserted_alone(&self, start: usize, end: usize) -> bool {
        let next = skip_ws(self.m, end);
        self.asserted(start, false) && (matches!(self.m.get(next), Some(b',' | b')')) || self.m[next..].starts_with(b"&&"))
    }
}

/// What a method called on a value with a limit gives.
fn kind_of(name: &str, does: Does) -> Kind {
    // The `Result` of a condition variable tells whether another thread panicked, not whether the time ran out.
    let makes = STARTS.contains(&first_word(name)) || name.starts_with("wait_timeout");
    if makes { Kind::Made(does) } else { Kind::Outcome }
}

/// The work that the limit of the setter ends.
fn limited_by(name: &str) -> Does {
    if has_word(name, &["write"]) { Does::Writes } else { Does::Waits }
}

fn first_word(name: &str) -> &str {
    name.split('_').next().unwrap_or_default()
}

/// The start of the value with the `&`, `&mut` and `*` in front of it.
fn before_borrow(m: &[u8], mut start: usize) -> usize {
    loop {
        let head = m[..start].trim_ascii_end();
        start = match head.last() {
            Some(b'&') if !head.ends_with(b"&&") => head.len() - 1,
            Some(b'*') => head.len() - 1,
            _ if head.ends_with(b"mut") && head[..head.len() - 3].trim_ascii_end().ends_with(b"&") => head.len() - 3,
            _ => return start,
        };
    }
}

fn panics(text: &[u8]) -> bool {
    [&b"panic"[..], b"unreachable"].iter().any(|word| !words(text, word, 0, text.len()).is_empty())
}

/// Whether the code names an error that says that the time ran out. The type of `RecvTimeoutError::Disconnected` alone
/// does not.
fn says_ended(text: &[u8]) -> bool {
    let mut at = 0;
    while at < text.len() {
        let name = word_at(text, at);
        let end = at + name.len();
        if ENDED.iter().any(|ended| *ended != "Cancel" && name.contains(ended)) && !text[skip_ws(text, end).min(text.len())..].starts_with(b"::") {
            return true;
        }
        at = end.max(at + 1);
    }
    false
}

/// Whether the pattern is one error by its name, as `Err(RecvTimeoutError::Disconnected)`, and binds nothing. The time
/// can have run out in `Err(e)` and in `Err(Error::Io(e))`.
fn names_one_error(pattern: &[u8]) -> bool {
    let names: Vec<&[u8]> = pattern.split(|&c| !is_ident(c)).filter(|name| !name.is_empty() && !matches!(*name, b"Err" | b"None")).collect();
    // The modules of a path are in small letters too.
    let path = |name: &[u8]| words(pattern, name, 0, pattern.len()).into_iter().any(|at| pattern[at + name.len()..].starts_with(b"::"));
    !names.is_empty() && names.iter().all(|name| name[0].is_ascii_uppercase() || path(name))
}

/// The arms of the `match` whose block opens at `open`: the pattern of each with its guard, and its body.
fn arms(m: &[u8], open: usize) -> Vec<(Span, Span)> {
    let Some(close) = matching(m, open) else { return vec![] };
    let mut found = vec![];
    let (mut at, mut from) = (open + 1, open + 1);
    while at < close {
        if m[at..].starts_with(b"=>") {
            let body = skip_ws(m, at + 2);
            let end = if m[body] == b'{' { matching(m, body).unwrap_or(close) } else { arm_end(m, body, close) };
            found.push(((from, at), (body, end)));
            (at, from) = (end + 1, end + 1);
        } else {
            at = matching(m, at).unwrap_or(at) + 1;
        }
    }
    found
}

/// Whether the `match` whose block opens at `open` fails the test when the time runs out.
fn fails_in_an_arm(m: &[u8], open: usize) -> bool {
    let arms = arms(m, open);
    let text = |span: Span| &m[span.0..span.1];
    let is_error = |pattern: Span| [&b"Err"[..], b"None"].iter().any(|word| !words(m, word, pattern.0, pattern.1).is_empty());
    let failed: Vec<_> = arms.iter().filter(|&&(pattern, _)| is_error(pattern)).copied().collect();
    decided(m, &failed).unwrap_or_else(|| {
        // An arm for another error says nothing of the time when a later arm takes the rest.
        let rest = |pattern: Span| !names_one_error(text(pattern)) && (is_error(pattern) || text(pattern).trim_ascii() == b"_");
        let has_rest = arms.iter().any(|&(pattern, _)| rest(pattern));
        failed.iter().any(|&(pattern, body)| !(has_rest && names_one_error(text(pattern))) && fails_in_time(m, body))
    })
}

/// Whether the condition holds for the other errors than the one it names.
fn is_negated(condition: &[u8]) -> bool {
    [&b"!="[..], b"!matches", b"!("].iter().any(|not| {
        let mut found = condition.windows(not.len()).enumerate().filter(|(_, part)| part == not);
        // Not the `!(` of `matches!(…)`.
        found.any(|(at, _)| at == 0 || !is_ident(condition[at - 1]))
    })
}

/// What the first arm for the error that says that the time ran out does: whether it fails the test. `None` without
/// such an arm. A guard with `!=` is for the other errors, and one with `&&` can leave the time to a later arm.
fn decided(m: &[u8], arms: &[(Span, Span)]) -> Option<bool> {
    let (of_time, rest): (Vec<_>, Vec<_>) = arms.iter().partition(|&&((from, to), _)| says_ended(&m[from..to]));
    if of_time.is_empty() {
        return None;
    }
    for &((from, to), body) in of_time.into_iter().filter(|&&((from, to), _)| !is_negated(&m[from..to])) {
        let fails = fails_in_time(m, body);
        if fails || !super::contains(&m[from..to], b"&&") {
            return Some(fails);
        }
    }
    Some(rest.into_iter().any(|&((from, to), body)| !names_one_error(&m[from..to]) && fails_in_time(m, body)))
}

/// Whether the code that an error runs fails the test when that error says that the time ran out. It can tell the
/// errors apart in a `match` or an `if` of its own.
fn fails_in_time(m: &[u8], (from, to): Span) -> bool {
    if !panics(&m[from..to]) {
        return false;
    }
    let block = |at: usize| (at..to).find(|&open| m[open] == b'{' && enclosing_open(m, open) == enclosing_open(m, at));
    for at in words(m, b"match", from, to) {
        if let Some(fails) = block(at).and_then(|open| decided(m, &arms(m, open))) {
            return fails;
        }
    }
    let condition = words(m, b"if", from, to).into_iter().find_map(|at| Some((at, block(at)?)).filter(|&(at, open)| says_ended(&m[at..open])));
    let Some((at, open)) = condition else { return true };
    let Some(close) = matching(m, open).filter(|&close| close < to) else { return true };
    if is_negated(&m[at..open]) {
        // The time runs what comes after the block, also its `else`.
        return fails_in_time(m, (close + 1, to));
    }
    let other = skip_ws(m, close + 1);
    let other = if word_at(m, other) == "else" { block(other).and_then(|open| matching(m, open)).unwrap_or(close) } else { close };
    let body = &m[open..close];
    let leaves = [&b"return"[..], b"break", b"continue"].iter().any(|word| !words(body, word, 0, body.len()).is_empty());
    panics(body) || !leaves && fails_in_time(m, (other + 1, to))
}

/// The comma that ends the arm whose body starts at `from`, or `close`.
fn arm_end(m: &[u8], from: usize, close: usize) -> usize {
    super::arm_end(m, from).min(close)
}

/// Whether the other operand of the `assert_eq!` than the one at `start` is a success, or an error that says nothing of
/// the time.
fn equals_success(m: &[u8], (open, close): Span, start: usize) -> bool {
    let operands: Vec<Span> = super::split_args(m, open + 1, close).into_iter().take(2).collect();
    let mut others = operands.iter().filter(|&&(from, to)| !(from <= start && start < to));
    others.any(|&(from, to)| {
        let has = |word: &str| super::contains(&m[from..to], word.as_bytes());
        let succeeds = matches!(word_at(m, unborrowed(m, (from, to)).0), "Ok" | "Some");
        succeeds || has("ErrorKind") && !ENDED.iter().any(|ended| has(ended))
    })
}

/// The names that the pattern binds, without those of its type.
fn pattern_names(m: &[u8], (from, to): Span) -> Vec<String> {
    let mut depth = 0i32;
    let colon = (from..to).find(|&at| {
        depth += i32::from(matches!(m[at], b'(' | b'[' | b'{')) - i32::from(matches!(m[at], b')' | b']' | b'}'));
        depth == 0 && m[at] == b':' && m[at + 1] != b':' && m[at - 1] != b':'
    });
    let text = String::from_utf8_lossy(&m[from..colon.unwrap_or(to)]).into_owned();
    let words = text.split(|c: char| !(c.is_alphanumeric() || c == '_'));
    let names = words.filter(|word| word.starts_with(|c: char| c.is_lowercase() || c == '_') && !matches!(*word, "_" | "mut" | "ref"));
    names.map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, Hit, Origin, asserting_helpers, base_hits, counts_unchanged, finish, lint_file, was_reported};
    use super::{arm_end, limits};

    #[test]
    fn an_arm_ends_after_the_parameters_of_its_closure() {
        for (arm, end) in [("|a, b| a + b, _ => c", 12), ("f::<A, B>(a, b), _ => c", 15), ("a, _ => c", 1), ("a | b", 5)] {
            assert_eq!(arm_end(arm.as_bytes(), 0, arm.len()), end, "{arm}");
        }
    }

    const RULE: &str = "short-limit";
    /// The lines around the statements of a test with a real socket.
    const HEAD: &str = "#[test]\nfn reads() {\n    let listener = TcpListener::bind(\"127.0.0.1:0\").unwrap();\n";

    fn hits_with(path: &str, src: &str, ctx: &Ctx) -> Vec<Hit> {
        lint_file(path, src, ctx).into_iter().filter(|hit| hit.rule.id() == RULE).collect()
    }

    fn hits(src: &str) -> Vec<Hit> {
        hits_with("crates/x/src/tests.rs", src, &Ctx::default())
    }

    /// How many hits the statements have in a test with a real socket.
    fn in_test(body: &str) -> usize {
        hits(&format!("{HEAD}{body}\n}}\n")).len()
    }

    /// The test of a scanner that failed on a busy runner, in short form.
    const SCANNER: &str = r#"
#[test]
fn a_long_retry_after_still_leaves_the_final_status_read_its_time() {
    for images in [2, 1] {
        confirmed_by_the_final_status_read(images);
    }
}

fn confirmed_by_the_final_status_read(images: u32) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let scanner = Scanner::new(&listener.local_addr().unwrap().to_string()).unwrap();
    let worker = std::thread::spawn(move || answer(&listener, images));
    let mut output = Acquisition::default();
    let result = scanner.receive_with_limits(
        &mut output,
        &|| false,
        TransferLimits { inter_document: Duration::ZERO, retry: Duration::from_millis(650), ..Default::default() },
    );
    worker.join().unwrap();
    assert_eq!(output.documents, [b"%PDF-A"]);
    result.unwrap_or_else(|e| panic!("the final status read confirms what arrived ({images}): {e}"));
}
"#;

    #[test]
    fn the_scanner_test_is_reported_and_no_other_rule_reports_it() {
        let path = "crates/scanner/src/tests.rs";
        let helpers = asserting_helpers(&[(path.to_owned(), SCANNER.to_owned())]);
        let found = lint_file(path, SCANNER, &Ctx { helpers, ..Ctx::default() });
        let found: Vec<_> = found.iter().map(|hit| (hit.rule.id(), hit.line)).collect();
        assert_eq!(found, [(RULE, 17)]);
        assert_eq!(hits(&SCANNER.replace("from_millis(650)", "from_secs(30)")).len(), 0, "a limit that no runner reaches");
        assert_eq!(hits(&SCANNER.replace("Scanner::new(", "Scanner::with_clock(clock, ")).len(), 0, "a clock of the test");
        assert_eq!(hits(&SCANNER.replace("result.unwrap_or_else(|e| panic!(", "drop((")).len(), 0, "an outcome that is not needed");
    }

    #[test]
    fn a_short_limit_on_work_that_has_to_succeed_is_reported() {
        for body in [
            "Client::new(Timeouts { connect: Duration::from_secs(1) }).get(url).unwrap();",
            "let client = Client::new(HttpLimits { headers: Duration::from_millis(500) }).unwrap();\nclient.get(url).unwrap();",
            "let mut options = Options::default();\noptions.timeout = Duration::from_millis(300);\nfetch(url, &options).expect(\"it answers\");",
            "let timeout = Duration::from_millis(300);\nassert!(fetch(url, timeout).is_ok(), \"it answers\");",
            "assert_eq!(fetch(url, Some(TIMEOUT)), Ok(7));\nconst TIMEOUT: Duration = Duration::from_millis(100);",
            "let (mut stream, _) = listener.accept().unwrap();\nstream.set_read_timeout(Some(Duration::from_secs(1))).unwrap();\nstream.read_exact(&mut buf).unwrap();",
            "stream_of(&listener, |stream| {\n    stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();\n    let mut lines = BufReader::new(&stream).lines();\n    lines.next().unwrap();\n});",
            "let reply = replies.recv_timeout(Duration::from_millis(500)).unwrap();",
            "let reply = replies.recv_timeout(Duration::from_millis(500));\nassert_eq!(reply, Ok(3));",
            "let Ok(reply) = replies.recv_timeout(Duration::from_millis(500)) else { panic!(\"no reply\") };",
            "match replies.recv_timeout(Duration::from_secs(2)) {\n    Ok(reply) => check(reply),\n    Err(e) => panic!(\"no reply: {e}\"),\n}",
            "if let Err(e) = replies.recv_timeout(Duration::from_secs(2)) {\n    panic!(\"no reply: {e}\");\n}",
            "match replies.recv_timeout(Duration::from_secs(2)) {\n    Ok(reply) => check(reply),\n    Err(RecvTimeoutError::Timeout) => panic!(\"no reply\"),\n    Err(RecvTimeoutError::Disconnected) => {}\n}",
            "match replies.recv_timeout(Duration::from_secs(2)) {\n    Ok(reply) => check(reply),\n    Err(e) if e == RecvTimeoutError::Timeout && retry => {}\n    Err(e) => panic!(\"no reply: {e}\"),\n}",
            "match fetch_within(url, Duration::from_secs(2)) {\n    Ok(reply) => check(reply),\n    Err(Error::Io(e)) => panic!(\"no reply: {e}\"),\n    Err(_) => {}\n}",
            "let reply = replies.recv_timeout(Duration::from_secs(2)).unwrap_or_else(|e| match e {\n    RecvTimeoutError::Timeout => panic!(\"no reply\"),\n    RecvTimeoutError::Disconnected => 0,\n});",
            "let reply = replies.recv_timeout(Duration::from_secs(2)).unwrap_or_else(|e| {\n    if e == RecvTimeoutError::Timeout { panic!(\"no reply\") }\n    0\n});",
            "assert_eq!(fetch(url, Some(TIMEOUT)), Ok(7));\nconst TIMEOUT: Duration = BASE;\nconst BASE: Duration = Duration::from_millis(100);",
            "let (guard, out) = ready.wait_timeout(guard, Duration::from_secs(1)).unwrap();\nassert!(!out.timed_out());",
            "assert!(watcher.wait(Duration::from_secs(1)), \"the change is seen\");",
            "assert!(matches!(fetch_within(url, 2 * Duration::from_secs(1)), Ok(7)));",
            "let deadline = Instant::now() + Duration::from_secs(1);\nfetch_until(url, deadline).unwrap();",
            "let options = Options { write_timeout: Duration::from_secs(1) };\nClient::new(options).write_all(b\"x\").unwrap();",
            "fetch_within::<Vec<Reply>>(url, Duration::from_secs(1)).unwrap();",
            "let clock_start = Instant::now();\nlet deadline = clock_start + Duration::from_secs(1);\nfetch_until(url, deadline).unwrap();",
            "let (mut stream, _) = listener.accept().unwrap();\nstream.set_read_timeout(Some(Duration::from_secs(1))).unwrap();\nif slow {\n    stream.set_read_timeout(Some(WAIT)).unwrap();\n}\nstream.read(&mut buf).unwrap();",
            "let timed = fetch(url, Limits { read: Duration::from_millis(100) });\nassert_eq!(timed.unwrap_err().kind(), io::ErrorKind::TimedOut);\nfetch(url, Limits { read: Duration::from_millis(200) }).unwrap();",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    /// Neither a shorter time in the local above nor a check that the test gets later changes the line of the hit.
    #[test]
    fn an_edit_beside_the_limit_brings_the_hit_in() {
        let path = "crates/x/src/tests.rs";
        let test = |time: &str, end: &str| {
            format!(
                "{HEAD}    let timeout = Duration::from_secs({time});\n    let reply = fetch(url, timeout);\n    let kept = 1;\n    reply{end};\n}}\n"
            )
        };
        let now = test("1", ".unwrap()");
        let found = hits(&now);
        assert_eq!(found.iter().map(|hit| hit.line).collect::<Vec<_>>(), [5]);
        for (before, new) in [(test("30", ".unwrap()"), true), (test("1", ".unwrap_err()"), true), (now.replace("kept = 1", "kept = 2"), false)] {
            let known = base_hits([path].into(), &|_| Some(before.clone()), &Ctx::default());
            let origin = Origin { path: path.to_owned(), lines: (5, 5), moved: false };
            assert_eq!(counts_unchanged(&found[0]) && !was_reported(&found[0], Some(&origin), &known), new, "{before}");
        }
    }

    #[test]
    fn a_limit_that_harms_no_test_is_not_reported() {
        for body in [
            // The limit is what the test is about.
            "let e = fetch(url, Limits { read: Duration::from_millis(100) }).unwrap_err();\nassert_eq!(e.kind(), io::ErrorKind::TimedOut);",
            "assert_eq!(fetch_within(url, Duration::from_millis(100)), Err(io::ErrorKind::TimedOut));",
            "assert_eq!(fetch_within(url, Duration::from_millis(100)).map_err(|e| e.kind()), Err(io::ErrorKind::TimedOut));",
            "window.set_sign_in_timeout(Duration::from_millis(50));\nlet e = window.call(edit(1)).unwrap_err();",
            "let _ = gate.recv_timeout(Duration::from_millis(100));",
            "match go.recv_timeout(Duration::from_millis(5)) {\n    Ok(()) => return,\n    Err(RecvTimeoutError::Timeout) => {}\n}",
            "let Err(RecvTimeoutError::Timeout) = replies.recv_timeout(Duration::from_millis(50)) else { panic!(\"a reply\") };",
            // The second read has another limit.
            "let (mut stream, _) = listener.accept().unwrap();\nstream.set_read_timeout(Some(Duration::from_millis(50))).unwrap();\nstream.read(&mut buf).unwrap_err();\nstream.set_read_timeout(Some(WAIT)).unwrap();\nstream.read(&mut buf).unwrap();",
            "let Ok(_) = replies.recv_timeout(Duration::from_millis(50)) else { return };\npanic!(\"a reply\");",
            "let reply = replies.recv_timeout(Duration::from_millis(50));\nassert!(reply.is_ok() || ended(&reply));",
            "let options = Options { write_timeout: Duration::from_secs(1) };\nClient::new(options).read_all().unwrap();",
            // The second outcome is of another wait.
            "let mut reply = replies.recv_timeout(Duration::from_millis(50));\nassert!(reply.is_err());\nreply = replies.recv();\nreply.unwrap();",
            // The time is long enough, or none at all.
            "fetch_within(url, base_limit() + Duration::from_secs(1)).unwrap();",
            "fetch_within(url, Duration::from_secs(5)).unwrap();",
            "fetch_within(url, Duration::from_millis(50) * 1_000).unwrap();",
            "fetch_within(url, Duration::ZERO).unwrap();",
            "let wait = limit_for(url);\nfetch_within(url, wait).unwrap();",
            // No limit.
            "let store = Store::open(StoreOptions { debounce: Duration::from_millis(100) }).unwrap();\nstore.save(1).unwrap();",
            "poll_every(Duration::from_millis(5), &listener).unwrap();",
            "let timeout = Duration::from_millis(50);\npoll_every(timeout, &listener).unwrap();",
            // Only another error than the one of the time fails the test.
            "match replies.recv_timeout(Duration::from_millis(5)) {\n    Ok(reply) => check(reply),\n    Err(RecvTimeoutError::Timeout) => {}\n    Err(RecvTimeoutError::Disconnected) => panic!(\"gone\"),\n}",
            "match replies.recv_timeout(Duration::from_millis(5)) {\n    Ok(reply) => check(reply),\n    Err(mpsc::RecvTimeoutError::Disconnected) => panic!(\"gone\"),\n    _ => {}\n}",
            "match replies.recv_timeout(Duration::from_millis(5)) {\n    Ok(reply) => check(reply),\n    Err(e) if e != RecvTimeoutError::Timeout => panic!(\"{e}\"),\n    Err(_) => {}\n}",
            "match stream.read_within(Duration::from_millis(5)) {\n    Ok(n) => check(n),\n    Err(e) if matches!(e.kind(), ErrorKind::TimedOut) => {}\n    Err(e) => panic!(\"{e}\"),\n}",
            "replies.recv_timeout(Duration::from_millis(5)).unwrap_or_else(|e| match e {\n    RecvTimeoutError::Timeout => 0,\n    RecvTimeoutError::Disconnected => panic!(\"gone\"),\n});",
            "replies.recv_timeout(Duration::from_millis(5)).unwrap_or_else(|e| {\n    if e == RecvTimeoutError::Timeout { return 0; }\n    panic!(\"{e}\");\n});",
            "replies.recv_timeout(Duration::from_millis(5)).unwrap_or_else(|e| if e != RecvTimeoutError::Timeout { panic!(\"{e}\") } else { 0 });",
            "if let Err(RecvTimeoutError::Disconnected) = replies.recv_timeout(Duration::from_millis(5)) {\n    panic!(\"gone\");\n}",
            "if let Err(e) = replies.recv_timeout(Duration::from_millis(5)) {\n    if !matches!(e, RecvTimeoutError::Timeout) { panic!(\"{e}\"); }\n}",
            "server.busy_after(Duration::from_millis(50)).run().unwrap();",
            "file.set_modified(stamp + Duration::from_secs(2)).unwrap();",
            // The time for a read does not end a write, and it takes no time to ask for an address.
            "let (mut stream, _) = listener.accept().unwrap();\nstream.set_read_timeout(Some(Duration::from_secs(1))).unwrap();\nstream.write_all(b\"x\").unwrap();\nstream.local_addr().unwrap();",
            // Another local of the name.
            "let client = Client::new(HttpLimits { headers: Duration::from_millis(500) });\n{\n    let client = Client::steady();\n    client.get(url).unwrap();\n}",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
        let still = "#[test]\nfn plans() {\n    let steps = plan_within(Duration::from_secs(1)).unwrap();\n    assert_eq!(steps, 3);\n}\n";
        assert_eq!(hits(still).len(), 0, "nothing takes real time");
        assert_eq!(hits_with("crates/x/src/lib.rs", &still.replace("#[test]\n", ""), &Ctx::default()).len(), 0, "the code that ships");
    }

    #[test]
    fn a_plug_in_with_a_short_time_is_reported() {
        let run = |limits: &str, end: &str| {
            hits(&format!("#[test]\nfn runs() {{\n    let plugin = Plugin::load(&wasm, Limits {{ {limits}, ..Limits::default() }}).unwrap();\n    let out = plugin.run(&input){end};\n}}\n")).len()
        };
        assert_eq!(run("wall_time_ms: 50", ".unwrap()"), 1);
        assert_eq!(run("wall_time_ms: 50", ".unwrap_err()"), 0, "the time ends the run");
        assert_eq!(run("wall_time_ms: 0", ".unwrap()"), 0);
        assert_eq!(run("wall_time_ms: 8_000", ".unwrap()"), 0);
        assert_eq!(run("fuel_base: 50", ".unwrap()"), 0, "not a length of time");
        let assigned =
            "#[test]\nfn runs() {\n    let mut limits = Limits::default();\n    limits.wall_time_ms = 50;\n    run(&limits).unwrap();\n}\n";
        assert_eq!(hits(assigned).len(), 1);
        // Another whole number is a limit only where something takes real time.
        for other in [run("timeout_ms: 50", ".unwrap()"), hits(&assigned.replace("wall_time_ms", "timeout_ms")).len()] {
            assert_eq!(other, 0);
        }
        assert_eq!(in_test("fetch(url, Limits { timeout_ms: 50 }).unwrap();"), 1);
    }

    #[test]
    fn the_constants_and_the_parameters_of_the_crate_are_known() {
        let device = "pub const READ_TIMEOUT: Duration = Duration::from_secs(1);\n\
                      pub fn bounded(limit: Duration, work: impl FnOnce()) -> io::Result<u8> {\n    std::thread::spawn(work);\n    end.recv()\n}\n\
                      pub fn planned(limit: Duration) -> io::Result<u8> {\n    Ok(1)\n}\n";
        let with = |files: &[(&str, &str)]| {
            let files: Vec<_> = files.iter().map(|(path, src)| ((*path).to_owned(), (*src).to_owned())).collect();
            Ctx { limits: limits(&files), ..Ctx::default() }
        };
        let ctx = with(&[("crates/x/src/device.rs", device)]);
        let reads = format!(
            "{HEAD}    let (stream, _) = listener.accept().unwrap();\n    stream.set_read_timeout(Some(READ_TIMEOUT)).unwrap();\n    stream.peek(&mut first).unwrap();\n}}\n"
        );
        assert_eq!(hits_with("crates/x/src/device/tests.rs", &reads, &ctx).len(), 1);
        assert_eq!(hits_with("crates/y/src/tests.rs", &reads, &ctx).len(), 0, "a constant of another crate");
        let runs = "#[test]\nfn runs() {\n    assert_eq!(bounded(Duration::from_millis(1), || {}).unwrap(), 7);\n}\n";
        assert_eq!(hits_with("crates/x/src/device/tests.rs", runs, &ctx).len(), 1, "the function starts a thread");
        assert_eq!(hits_with("crates/x/src/device/tests.rs", &runs.replace("bounded", "planned"), &ctx).len(), 0, "it takes no real time");
        let ready = "pub fn poll_until_ready(socket: &TcpStream, timeout: Duration) -> io::Result<u8> {\n    socket.peek(&mut [0])\n}\n";
        let ready = with(&[("crates/x/src/device.rs", ready)]);
        let polls = "#[test]\nfn polls() {\n    poll_until_ready(&socket, Duration::from_millis(1)).unwrap();\n}\n";
        assert_eq!(hits_with("crates/x/src/device/tests.rs", polls, &ready).len(), 0, "CONTROL: nothing in the function starts work");
        let connects = polls.replace("    poll", "    let socket = TcpStream::connect(ADDRESS).unwrap();\n    poll");
        assert_eq!(hits_with("crates/x/src/device/tests.rs", &connects, &ready).len(), 1, "the parameter is a limit");
        let client = "pub fn fetch(timeouts: &Timeouts) -> io::Result<u8> {\n    TcpStream::connect(ADDRESS)?;\n    Ok(1)\n}\n";
        let with_client = with(&[("crates/x/src/client.rs", client)]);
        let fetches = "#[test]\nfn fetches() {\n    let timeouts = Timeouts { read: Duration::from_millis(500) };\n    assert_eq!(fetch(&timeouts).unwrap(), 1);\n}\n";
        assert_eq!(hits_with("crates/x/src/tests.rs", fetches, &with_client).len(), 1, "the function opens a socket");
        assert_eq!(hits_with("crates/x/src/tests.rs", fetches, &ctx).len(), 0, "no function is known to work");
        let other = "pub const READ_TIMEOUT: Duration = Duration::from_secs(60);\n";
        let two = with(&[("crates/x/src/device.rs", device), ("crates/x/src/other.rs", other)]);
        assert_eq!(hits_with("crates/x/src/device/tests.rs", &reads, &two).len(), 0, "a name with two values");
    }

    #[test]
    fn a_wait_of_a_fake_belongs_to_timed_gate() {
        let fake = "impl Store for Fake {\n    fn install(&self) {\n        self.gate.recv_timeout(Duration::from_secs(1)).unwrap();\n    }\n}\n";
        let found: Vec<_> = lint_file("crates/x/src/tests.rs", fake, &Ctx::default()).iter().map(|hit| hit.rule.id()).collect();
        assert_eq!(found, ["timed-gate"]);
    }

    #[test]
    fn a_hit_fails_the_check_and_a_marker_with_a_reason_exempts_it() {
        let found = hits(SCANNER);
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains(RULE) && failed.contains("a clock that the test controls"), "{failed}");
        let marked = SCANNER.replace(
            "        TransferLimits {",
            "        // test-lint: allow short-limit the server of the test answers from memory\n        TransferLimits {",
        );
        assert_eq!(hits(&marked).len(), 0);
    }
}
