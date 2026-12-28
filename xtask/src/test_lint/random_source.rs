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
//! code uses for deadlines. It does not find an error that a `match` or an `if` drops. `RandomState` is a
//! row of [`super::shared_method`].

use std::collections::BTreeMap;

use super::empty_maximum::{call_end, last_value};
use super::flow::{Callable, arguments, callables, receiver};
use super::loops::shipped;
use super::thread_spawn::{Import, builds, ends_with_word, imports};
use super::{
    CfgSpan, File, Hit, Rule, angle_end, annotation_start, calls_at, cfg_spans_of, contains, enclosing_block, enclosing_open, inline_module_name,
    is_ident, let_pattern_end, matching, skip_ws, stamp_after_attrs, statement_end, statement_start, words,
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
        (from < end && end < m.len()).then(|| Callable { name, params: vec![], span: (at, end), body: (from, end), scope: None })
    };
    words(m, b"static", 0, m.len()).into_iter().filter(is_item).filter_map(value).collect()
}

/// The locals of one function that hold the time or the process id.
struct Timed<'a> {
    src: &'a [u8],
    m: &'a [u8],
    clocks: Vec<usize>,
    /// Each `let` and each assignment in its order: the names, where they hold the value, and whether that is
    /// the time or the process id.
    locals: Vec<(Vec<&'a [u8]>, Span, bool)>,
}

impl<'a> Timed<'a> {
    fn of(src: &'a [u8], m: &'a [u8], own: &Callable, clocks: Vec<usize>) -> Self {
        let mut timed = Timed { src, m, clocks, locals: vec![] };
        for (at, name) in names(m, own.body) {
            if name != b"let" {
                timed.assign(own, at, name);
                continue;
            }
            let pattern = at + "let".len();
            let Some(equals) = binding_equals(m, pattern) else { continue };
            let condition = {
                let before = m[..at].trim_ascii_end();
                ends_with_word(before, "if") || ends_with_word(before, "while") || before.ends_with(b"&&")
            };
            let end = if condition { m[equals..].iter().position(|&c| c == b'{').map_or(m.len(), |i| equals + i) } else { statement_end(m, equals) };
            let block = if condition { Some(end) } else { enclosing_open(m, at) };
            let holds = (end, block.and_then(|open| matching(m, open)).unwrap_or(own.body.1));
            let annotation = annotation_start(m, pattern, equals);
            let names = names(m, (pattern, annotation)).map(|(_, name)| name).collect();
            let clock = timed.reads((equals, end));
            timed.locals.push((names, holds, clock));
        }
        timed
    }

    /// Takes in the assignment to the local `name` at `at`, if it is one. The time stays in the local until
    /// its own block ends, and another value only until the block of the assignment ends, which may not run.
    fn assign(&mut self, own: &Callable, at: usize, name: &'a [u8]) {
        let m = self.m;
        let next = skip_ws(m, at + name.len());
        if !m[statement_start(m, own.body.0, at)..at].trim_ascii().is_empty() {
            return;
        }
        let Some(value) = assigned(m, next) else { return };
        let Some(&(_, (_, until), _)) = self.locals.iter().rfind(|(names, (from, to), _)| names.contains(&name) && *from <= at && at < *to) else {
            return;
        };
        let clock = self.reads(value);
        let block = enclosing_open(m, at).and_then(|open| matching(m, open)).unwrap_or(until);
        // `n += 1` keeps what `n` had.
        if clock || m[next] == b'=' {
            self.locals.push((vec![name], (value.1, if clock { until } else { until.min(block) }), clock));
        }
    }

    /// Whether the code of `span` reads a clock or a local that holds one, also in the text of a `format!`.
    fn reads(&self, (from, to): Span) -> bool {
        let (src, m) = (self.src, self.m);
        // The last `let` of the name gives it the value.
        let is_local = |name: &[u8], at: usize| {
            let holds = |(names, (from, to), _): &&(Vec<&[u8]>, Span, bool)| names.contains(&name) && *from <= at && at < *to;
            self.locals.iter().rfind(holds).is_some_and(|&(_, _, clock)| clock)
        };
        self.clocks.iter().any(|&at| from <= at && at < to)
            || names(m, (from, to)).any(|(at, name)| {
                let before = m[..at].trim_ascii_end();
                let field = before.ends_with(b".") && !before.ends_with(b"..");
                let path = before.ends_with(b"::") || m[skip_ws(m, at + name.len())..].starts_with(b"::");
                !field && !path && is_local(name, at)
            })
            || (from..to).filter(|&at| src[at] == b'{' && m[at] != b'{').any(|at| {
                let len = src[at + 1..to].iter().take_while(|&&c| is_ident(c)).count();
                matches!(src.get(at + 1 + len), Some(b'}' | b':')) && is_local(&src[at + 1..at + 1 + len], at)
            })
    }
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
    (assigns && m.get(equals) == Some(&b'=') && !matches!(m.get(equals + 1), Some(b'=' | b'>'))).then(|| (equals, value_end(m, equals + 1, b"")))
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
    calls_at(m, 0, m.len())
        .into_iter()
        .filter_map(|(at, name, method)| {
            let path = m[..at].trim_ascii_end();
            let called = if method {
                (name == "try_fill_bytes").then_some(name)
            } else if path.ends_with(b"::") {
                match call_owner(m, &imported, at)? {
                    "TryRng" if name == "try_fill_bytes" => Some("TryRng::try_fill_bytes".to_owned()),
                    "getrandom" if SYSTEM.contains(&name.as_str()) => Some(format!("getrandom::{name}")),
                    _ => None,
                }
            } else if ends_with_word(path, "fn") {
                None
            } else {
                imported_function(m, &imported, at, &name).map(|function| format!("getrandom::{function}"))
            }?;
            drops_error(m, at).then_some((at, called))
        })
        .collect()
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
fn visible_import<'a>(m: &[u8], imports: &'a [Import], at: usize, name: &str) -> Option<&'a Import> {
    let mut named = imports.iter().filter(|import| import.name == name).peekable();
    named.peek()?;
    let mut block = enclosing_block(m, at).map(|(open, _)| open);
    loop {
        if let Some(import) = named.clone().find(|import| import.block == block) {
            return Some(import);
        }
        let open = block?;
        if inline_module_name(&m[..open]).is_some() {
            return None;
        }
        block = enclosing_block(m, open).map(|(parent, _)| parent);
    }
}

/// Whether nothing sees the error of the call at `at`.
fn drops_error(m: &[u8], at: usize) -> bool {
    let Some(mut end) = call_end(m, at) else { return false };
    loop {
        let next = skip_ws(m, end);
        if m.get(next) != Some(&b'.') {
            break;
        }
        let method = skip_ws(m, next + 1);
        let len = m[method..].iter().take_while(|&&c| is_ident(c)).count();
        let Some(after) = call_end(m, method) else { return false };
        match &m[method..method + len] {
            b"and_then" | b"inspect" | b"inspect_err" | b"map" | b"map_err" | b"ok" => end = after,
            b"map_or_default" | b"unwrap_or_default" => return true,
            // The fallback can give no value, return an error, stop the work or retry.
            b"map_or" | b"map_or_else" | b"or" | b"or_else" | b"unwrap_or" | b"unwrap_or_else" => {
                let (from, to) = arguments(m, method).first().copied().unwrap_or((after, after));
                let has = |names: &[&str]| names.iter().any(|name| !words(m, name.as_bytes(), from, to).is_empty());
                if !has(&["Err", "None", "abort", "exit", "getrandom", "panic", "resume_unwind", "try_fill_bytes"]) {
                    return true;
                }
                end = after;
            }
            _ => return false,
        }
    }
    let next = skip_ws(m, end);
    match m.get(next) {
        Some(b';') => drops_statement(m, at, next + 1),
        // `drop(getrandom::fill(&mut salt));`
        Some(b')') => enclosing_open(m, at).is_some_and(|open| ends_with_word(m[..open].trim_ascii_end(), "drop")),
        _ => false,
    }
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
        ] {
            assert_eq!(lines(body), [0; 0], "{body}");
        }
        // The locals of a function are not those of the one inside it.
        let nested = "fn f() {\n    let n = now_unix();\n    fn g(n: u8) {\n        let seed = n;\n    }\n    g(1);\n    log(n);\n}\n";
        assert_eq!(hits_in("crates/x/src/key.rs", nested), []);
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
            "let id = getrandom::u64().unwrap_or_else(|e| panic!(\"{e}\"));",
            "let id = getrandom::u64().or_else(|_| getrandom::u64())?;",
            "let id = getrandom::u64().or(getrandom::u64())?;",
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
