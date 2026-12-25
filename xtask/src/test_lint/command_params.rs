//! The `unlisted-param` rule: a test that gives a command a parameter which the command's params
//! text does not list.
//!
//! `s.execute("text.setFormat", &json!({"ids": [t], "tabs": tabs})).unwrap()` sets no tabs: the
//! command does not read `tabs`. The commands in `UNCHECKED` of `crates/engine/src/cmd/params.rs`,
//! and the ones whose text refers to one of those, are not checked for unlisted keys, so the test goes
//! on without the setting it is about.
//!
//! The rule reads the id and the params text of each `cmd!` in the engine, and the text as the
//! engine reads it: the keys of the params object, of the objects it can take instead (`{…} or {…}`)
//! and of the commands that a `…` entry names. In test code, it checks the keys written in the
//! `json!` of an `execute` or a `preview` whose failure fails the test (`unwrap()`, `expect(…)`, `?`,
//! `unwrap_or_else` with a panic), also when a function or a closure of the file passes the id or the
//! parameters on to it, or gives its error to a caller that needs it to succeed, directly or through
//! more functions. It does not report a call that the test expects to be refused, a key that another
//! command of the same function takes, parameters that a local holds, or a command whose text leaves
//! its keys open.
//!
//! A function gives an error to its caller with a `?`, with a `return`, or as its value, which can come
//! from a branch of an `if` or a `match`.
//!
//! The rule reads one file at a time. It takes a run with a `?`, in a function that nothing in the file
//! calls, or that only functions which call each other call, to need to succeed. When a test of another
//! file expects the function to give the error, the key takes a `test-lint: allow` with the reason.

use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap};

use super::flow::{Callable, Source, Span, arguments, callables, calls_of, holder, receiver, source, unborrowed, unnamed};
use super::{
    File, Hit, Rule, calls_at, contains, enclosing_open, in_regions, is_ident, mask, matching, norm, skip_turbofish, skip_ws, split_args, unescape,
    words,
};

/// The keys each command takes, by its id. A command that takes other keys too is left out.
pub(super) type Params = HashMap<String, BTreeSet<String>>;

/// The methods of a session that run a command with new parameters.
const RUNS: &[&str] = &["execute", "preview"];

/// The most `…` entries that lead from one text to the next, as in the engine.
const MAX_DEPTH: usize = 4;

/// The id or the keys of a run.
enum Given<T> {
    Written(T),
    /// The parameter of the function around the run that holds them.
    Param(usize),
}

/// What an error of a call does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fails {
    /// It ends the test.
    Test,
    /// The function around the call gives it to its caller.
    Caller,
    Neither,
}

/// A run of a command in a function that is given the id or the keys, by the function's index.
struct Run {
    at: usize,
    callee: usize,
    id: Given<String>,
    keys: Given<Vec<(usize, String)>>,
    fails: Fails,
}

/// The calls of each function, by its index: where each is, and its arguments.
type Calls = HashMap<usize, Vec<(usize, Vec<Span>)>>;

/// Whether the file can declare commands of the engine.
pub(super) fn declares(path: &str) -> bool {
    path == "crates/engine/src/cmd.rs" || path.starts_with("crates/engine/src/cmd/")
}

/// The keys of the commands that `files` declare.
pub(super) fn listed(files: &[(String, String)]) -> Params {
    let mut texts = HashMap::new();
    for (_, src) in files.iter().filter(|(path, src)| declares(path) && src.contains("cmd!(")) {
        let m = mask(src);
        for (at, _, _) in calls_at(&m, 0, m.len()).into_iter().filter(|(_, name, _)| name == "cmd!") {
            let Some(open) = m[at..].iter().position(|&c| c == b'(').map(|i| at + i) else { continue };
            let Some(close) = matching(&m, open) else { continue };
            let args = split_args(&m, open + 1, close);
            let [first, _, _, _, text, ..] = args[..] else { continue };
            let from = skip_ws(&m, first.0);
            let id = if m[from..].starts_with(b"query") { from + "query".len() } else { from };
            if let (Some(id), Some(text)) = (literal(src.as_bytes(), &m, (id, first.1)), literal(src.as_bytes(), &m, text)) {
                texts.entry(id).or_insert(text);
            }
        }
    }
    texts.iter().filter_map(|(id, text)| Some((id.clone(), accepted(&texts, text, 0)?))).collect()
}

pub(super) fn hits(file: &File, params: &Params) -> Vec<Hit> {
    let m = &file.m;
    if params.is_empty() || !RUNS.iter().any(|name| contains(m, name.as_bytes())) {
        return vec![];
    }
    let functions = OnceCell::new();
    let all = || -> &Vec<Callable> { functions.get_or_init(|| callables(m)) };
    let mut calls = Calls::new();
    let mut found = vec![];
    let mut passed: Vec<Run> = vec![];
    for (at, name, method) in calls_at(m, 0, m.len()) {
        if !method || !RUNS.contains(&name.as_str()) || !in_regions(&file.regions, at) {
            continue;
        }
        let [id, given] = arguments(m, at)[..] else { continue };
        let (named, written) = (literal(file.src, m, id), keys(file, given));
        if let (Some(id), Some(keys)) = (&named, &written) {
            let followed = if unwraps(m, at) { Some(vec![at]) } else { must_succeed(file, all(), &mut calls, at) };
            if let Some(followed) = followed {
                let mut hits = check(file, params, at, id, keys);
                hits.iter_mut().for_each(|(_, hit)| hit.gates.extend(followed.iter().flat_map(|&at| lines_of(file, at))));
                found.extend(hits);
            }
            continue;
        }
        let id = named.map(|id| (None, Given::Written(id))).or_else(|| parameter(m, all(), id).map(|(own, i)| (Some(own), Given::Param(i))));
        let keys =
            written.map(|keys| (None, Given::Written(keys))).or_else(|| parameter(m, all(), given).map(|(own, i)| (Some(own), Given::Param(i))));
        let (Some((of_id, id)), Some((of_keys, keys))) = (id, keys) else { continue };
        let Some(callee) = of_keys.or(of_id).filter(|&own| of_id.is_none_or(|of_id| of_id == own)) else { continue };
        let fails = match holder(all(), at).filter(|&own| own == callee) {
            _ if unwraps(m, at) => Fails::Test,
            Some(own) if gives_error(m, all(), own, at) => Fails::Caller,
            _ => Fails::Neither,
        };
        passed.push(Run { at, callee, id, keys, fails });
    }
    for (index, run) in passed.iter().enumerate().filter(|(_, run)| run.fails != Fails::Neither) {
        let callers = calls.entry(run.callee).or_insert_with(|| calls_of(file, all(), run.callee)).clone();
        for (at, args) in &callers {
            let followed = if run.fails == Fails::Test { Some(vec![]) } else { must_succeed(file, all(), &mut calls, *at) };
            let Some(followed) = followed else { continue };
            let id_of = |run: &Run| match &run.id {
                Given::Written(id) => Some(id.clone()),
                Given::Param(id) => args.get(*id).and_then(|&arg| literal(file.src, m, arg)),
            };
            let given = match &run.keys {
                Given::Written(keys) => Some(keys.clone()),
                Given::Param(index) => args.get(*index).and_then(|&arg| keys(file, arg)),
            };
            let (Some(id), Some(mut given)) = (id_of(run), given) else { continue };
            // A function can give the parameters to the command that takes them: `match kind { … }`.
            let same = |other: &Run| matches!((&other.keys, &run.keys), (Given::Param(a), Given::Param(b)) if a == b);
            let others = passed.iter().enumerate().filter(|&(i, other)| i != index && other.callee == run.callee && same(other));
            for (_, other) in others {
                let listed = id_of(other).and_then(|id| params.get(&id));
                given.retain(|(_, key)| listed.is_some_and(|listed| !listed.contains(key)));
            }
            let mut hits = check(file, params, *at, &id, &given);
            hits.iter_mut().for_each(|(_, hit)| hit.gates.extend(followed.iter().chain([&run.at]).flat_map(|&at| lines_of(file, at))));
            found.extend(hits);
        }
    }
    // One key can reach several runs: a change of any of them counts.
    let mut hits: Vec<(usize, Hit)> = vec![];
    for (key, hit) in found {
        match hits.iter_mut().find(|(seen, _)| *seen == key) {
            Some((_, seen)) => seen.gates.extend(hit.gates),
            None => hits.push((key, hit)),
        }
    }
    hits.into_iter().map(|(_, hit)| hit).collect()
}

/// A hit for each of the `keys` that the command does not list, with where the key is.
fn check(file: &File, params: &Params, at: usize, id: &str, keys: &[(usize, String)]) -> Vec<(usize, Hit)> {
    let Some(listed) = params.get(id) else { return vec![] };
    let unlisted = keys.iter().filter(|(_, key)| !listed.contains(key));
    unlisted
        .map(|(key_at, key)| {
            let mut hit = file.hit(*key_at, Rule::UnlistedParam, file.test_at(at), format!("the params text of `{id}` does not list `{key}`"));
            hit.gates.extend(lines_of(file, at));
            (*key_at, hit)
        })
        .collect()
}

/// The lines of the call at `at`, up to the `.` or the `?` after it.
fn lines_of(file: &File, at: usize) -> std::ops::RangeInclusive<usize> {
    let end = after(&file.m, at).filter(|&next| matches!(file.m.get(next), Some(b'.' | b'?')));
    let end = end.or_else(|| arguments(&file.m, at).last().map(|&(_, to)| to)).unwrap_or(at);
    file.lines.of(at)..=file.lines.of(end)
}

/// Where the code after the call whose name starts at `at` starts.
fn after(m: &[u8], at: usize) -> Option<usize> {
    let name = m[at..].iter().take_while(|&&c| is_ident(c)).count();
    let open = skip_turbofish(m, skip_ws(m, at + name));
    Some(skip_ws(m, matching(m, open)? + 1))
}

/// Whether a `?` comes after the call at `at`.
fn asks(m: &[u8], at: usize) -> bool {
    after(m, at).is_some_and(|next| m.get(next) == Some(&b'?'))
}

/// Every call that takes an error of the call at `at` to where it fails a test, `at` among them: a call
/// that panics, or one whose function gives the error to a caller that does. `None` when no test needs
/// the call to succeed.
fn must_succeed(file: &File, all: &[Callable], calls: &mut Calls, at: usize) -> Option<Vec<usize>> {
    let m = &file.m;
    // The calls that the error can go through, each once, and the pairs of a call and a caller of the
    // function around it. Two paths can meet in one caller, and functions can call each other.
    let (mut reached, mut steps) = (vec![at], vec![]);
    let mut fails = vec![];
    let mut next = 0;
    while let Some(&at) = reached.get(next) {
        next += 1;
        if unwraps(m, at) {
            fails.push(at);
            continue;
        }
        let Some(own) = holder(all, at).filter(|&own| gives_error(m, all, own, at)) else { continue };
        let callers = calls.entry(own).or_insert_with(|| calls_of(file, all, own)).iter().map(|&(at, _)| at);
        // A call of the function in itself gives the error to the same callers.
        let callers: Vec<usize> = callers.filter(|&at| holder(all, at) != Some(own) || unwraps(m, at)).collect();
        // A test, or a function that only other files call, also through functions that call each other.
        let test = || file.tests.iter().any(|t| t.open == all[own].body.0);
        if callers.is_empty() && (asks(m, at) || test()) || !callers.is_empty() && asks(m, at) && starts_elsewhere(file, all, calls, own) {
            fails.push(at);
        }
        for caller in callers {
            steps.push((at, caller));
            if !reached.contains(&caller) {
                reached.push(caller);
            }
        }
    }
    // Back from the calls that fail a test to the ones that lead to them.
    let mut next = 0;
    while let Some(&failing) = fails.get(next) {
        next += 1;
        for &(at, _) in steps.iter().filter(|&&(_, caller)| caller == failing) {
            if !fails.contains(&at) {
                fails.push(at);
            }
        }
    }
    fails.contains(&at).then_some(fails)
}

/// Whether `own` gives an error of the call at `at` in its body to its caller: with a `?`, or as a value
/// of its own ([`is_value`]).
fn gives_error(m: &[u8], all: &[Callable], own: usize, at: usize) -> bool {
    asks(m, at) || after(m, at).is_some_and(|next| is_value(m, all, own, receiver(m, at).0, next))
}

/// Whether the expression from `from`, with the code after it from `next`, is a value of `own`: the last
/// one of its body, one after a `return`, or one of an `if`, a `match` or a block that is such a value.
fn is_value(m: &[u8], all: &[Callable], own: usize, mut from: usize, mut next: usize) -> bool {
    let close = all[own].body.1;
    loop {
        if next > close || (next == close && m[close] == b'}') {
            return true;
        }
        let head = m[..from].trim_ascii_end();
        let ends = matches!(m[next], b';' | b',' | b'}');
        if ends && head.strip_suffix(b"return").is_some_and(|head| !head.last().copied().is_some_and(is_ident)) {
            // A `return` in a closure without a name gives the value to what calls the closure.
            return unnamed(m, all, from).is_none();
        }
        // The value of a `match` arm, whose `,` can be left out after a block, or the last one of a block.
        let arm = head.ends_with(b"=>") && (ends || m[from] == b'{');
        if !arm && !(m[next] == b'}' && matches!(head.last(), Some(b'{' | b';' | b'}'))) {
            return false;
        }
        let Some(open) = enclosing_open(m, from).filter(|&open| m[open] == b'{') else { return false };
        let (Some(end), Some(start)) = (matching(m, open), block_start(m, open)) else { return false };
        (from, next) = (start, skip_ws(m, end + 1));
        while words(m, b"else", next, m.len().min(next + "else".len())) == [next] {
            let mut open = next;
            while !matches!(m.get(open), None | Some(b'{')) {
                open = if matches!(m[open], b'(' | b'[') { matching(m, open).map_or(m.len(), |close| close + 1) } else { open + 1 };
            }
            let Some(end) = matching(m, open) else { return false };
            next = skip_ws(m, end + 1);
        }
    }
}

/// Where the `if`, the `match` or the plain block with the `{` at `open` starts, the first `if` for an
/// `else`. `None` for a block that gives its last value to nothing around it, such as a loop.
fn block_start(m: &[u8], mut open: usize) -> Option<usize> {
    loop {
        let mut from = open;
        while from > 0 && !matches!(m[from - 1], b';' | b'{' | b'}' | b',' | b'(' | b'[') && !m[..from].ends_with(b"=>") {
            from = if matches!(m[from - 1], b')' | b']') { enclosing_open(m, from - 1)? } else { from - 1 };
        }
        let head = skip_ws(m, from);
        if m[head..].starts_with(b"else") && m[..from].ends_with(b"}") {
            open = enclosing_open(m, from - 1)?;
            continue;
        }
        let first = |word: &[u8]| words(m, word, from, open).first().copied();
        return match first(b"if").into_iter().chain(first(b"match")).min() {
            Some(at) => Some(at),
            None if head == open || norm(&m[head..open]) == "unsafe" => Some(head),
            None if norm(&m[head..open]) == "return" => Some(open),
            None => None,
        };
    }
}

/// Whether only `own` and functions that it calls in turn call it in the file, each to give its error
/// on: then only other files start them.
fn starts_elsewhere(file: &File, all: &[Callable], calls: &mut Calls, own: usize) -> bool {
    let mut above = |own: usize| {
        let mut found = vec![own];
        let mut own_calls = false;
        let mut next = 0;
        while let Some(&callee) = found.get(next) {
            next += 1;
            for &(at, _) in calls.entry(callee).or_insert_with(|| calls_of(file, all, callee)).iter() {
                let caller = holder(all, at).filter(|&caller| gives_error(&file.m, all, caller, at))?;
                own_calls |= caller == own;
                if !found.contains(&caller) {
                    found.push(caller);
                }
            }
        }
        Some((found, own_calls))
    };
    above(own).is_some_and(|(callers, _)| callers.len() == 1 || callers.iter().all(|&caller| above(caller).is_some_and(|(_, own)| own)))
}

/// Whether the call at `at` panics when it gives an error.
fn unwraps(m: &[u8], at: usize) -> bool {
    let Some(next) = after(m, at).filter(|&next| m.get(next) == Some(&b'.')) else { return false };
    let from = skip_ws(m, next + 1);
    let to = from + m[from..].iter().take_while(|&&c| is_ident(c)).count();
    match &m[from..to] {
        b"unwrap" | b"expect" => true,
        b"unwrap_or_else" => arguments(m, from).first().is_some_and(|&(from, to)| contains(&m[from..to], b"panic!")),
        _ => false,
    }
}

/// The function whose parameter `arg` is, and the index of the parameter.
fn parameter(m: &[u8], all: &[Callable], arg: Span) -> Option<(usize, usize)> {
    let (from, to) = unborrowed(m, arg);
    let name = std::str::from_utf8(&m[from..to]).ok().filter(|name| !name.is_empty() && name.bytes().all(is_ident))?;
    match source(m, all, name, from)? {
        Source::Param(callee, index) => Some((callee, index)),
        Source::Let(_) => None,
    }
}

/// The keys written in the object of a `json!`, with where each is. `None` for another expression.
pub(super) fn keys(file: &File, arg: Span) -> Option<Vec<(usize, String)>> {
    let m = &file.m;
    let (from, to) = unborrowed(m, arg);
    let from = if m[from..to].starts_with(b"serde_json::") { from + "serde_json::".len() } else { from };
    let open = from + m[from..to].strip_prefix(b"json!").map(|rest| "json!".len() + skip_ws(rest, 0))?;
    if m.get(open) != Some(&b'(') || matching(m, open) != Some(to - 1) {
        return None;
    }
    let object = skip_ws(m, open + 1);
    let close = matching(m, object).filter(|&close| m[object] == b'{' && skip_ws(m, close + 1) == to - 1)?;
    let key = |(from, to): Span| {
        let from = skip_ws(m, from);
        let end = from + 1 + m[from..to].strip_prefix(b"\"")?.iter().position(|&c| c == b'"')?;
        let name = unescape(&String::from_utf8_lossy(&file.src[from + 1..end]));
        (m.get(skip_ws(m, end + 1)) == Some(&b':')).then_some((from, name))
    };
    Some(split_args(m, object + 1, close).into_iter().filter_map(key).collect())
}

/// The value of `arg` when it is a string literal and nothing else.
fn literal(src: &[u8], m: &[u8], arg: Span) -> Option<String> {
    let (from, to) = unborrowed(m, arg);
    let inside = m[from..to].strip_prefix(b"\"")?.strip_suffix(b"\"")?;
    (!inside.contains(&b'"')).then(|| unescape(&String::from_utf8_lossy(&src[from + 1..to - 1])))
}

/// Every key that a command with this params text takes, or `None` when it takes others too or the
/// text does not read: `accepted` of `crates/engine/src/cmd/params.rs`.
fn accepted(texts: &HashMap<String, String>, text: &str, depth: usize) -> Option<BTreeSet<String>> {
    let (mut keys, more) = text_keys(text)?;
    for entry in more {
        let words: Vec<&str> = entry.split_whitespace().collect();
        let id = |word: &str| texts.get(word.trim_matches(|c: char| !c.is_ascii_alphanumeric()));
        let named: Vec<&String> = words.windows(2).filter(|pair| matches!(pair[0], "as" | "of")).filter_map(|pair| id(pair[1])).collect();
        if named.is_empty() || depth > MAX_DEPTH {
            return None;
        }
        for text in named {
            keys.extend(accepted(texts, text, depth + 1)?);
        }
    }
    Some(keys)
}

/// The keys that a params text names, and its `…` entries: `doc_keys` of
/// `crates/engine/src/cmd/params.rs`.
fn text_keys(text: &str) -> Option<(BTreeSet<String>, Vec<&str>)> {
    let (mut keys, mut more) = (BTreeSet::new(), vec![]);
    let mut next = Some(text);
    while let Some(text) = next {
        let (body, rest) = object_body(text)?;
        let rest = rest.trim_start();
        next = rest.strip_prefix("or ").or_else(|| rest.strip_prefix("| ")).filter(|rest| rest.starts_with('{'));
        for entry in split_top(body, ',').into_iter().map(str::trim).filter(|entry| !entry.is_empty()) {
            if let Some(entry) = entry.strip_prefix('…') {
                more.push(entry);
                continue;
            }
            // `a?|b?: note` and `a?: note | b?: note` name two keys. In `a?: x|y` the `y` is a value.
            let mut noted = false;
            for part in split_top(entry, '|') {
                let head = part.split([':', '=', '(']).next().unwrap_or_default();
                let note = &part[head.len()..];
                let name = head.trim().trim_end_matches('?').trim_end();
                let is_key = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && name.bytes().all(is_ident);
                if !noted {
                    if !is_key {
                        return None;
                    }
                    keys.insert(name.to_owned());
                    noted = !note.is_empty();
                } else if is_key && (head.trim_end().ends_with('?') || note.starts_with(':')) {
                    keys.insert(name.to_owned());
                }
            }
        }
    }
    Some((keys, more))
}

/// The text between the braces of the object that `text` starts with, and the text after it.
fn object_body(text: &str) -> Option<(&str, &str)> {
    let close = top_level(text).find(|&(_, c, depth)| c == '}' && depth == 0)?.0;
    text.starts_with('{').then(|| (&text[1..close], &text[close + 1..]))
}

/// `text` split at each `separator` outside brackets, quotes and backticks.
fn split_top(text: &str, separator: char) -> Vec<&str> {
    let mut start = 0;
    let mut parts = vec![];
    for (at, c, depth) in top_level(text) {
        if c == separator && depth == 0 {
            parts.push(&text[start..at]);
            start = at + c.len_utf8();
        }
    }
    parts.push(&text[start..]);
    parts
}

/// The characters of `text` outside quotes and backticks, with the count of brackets open after each.
fn top_level(text: &str) -> impl Iterator<Item = (usize, char, usize)> + '_ {
    let (mut depth, mut quote) = (0usize, None);
    text.char_indices().filter_map(move |(at, c)| {
        match (quote, c) {
            (Some(open), _) => {
                quote = (c != open).then_some(open);
                return None;
            }
            (None, '"' | '`') => {
                quote = Some(c);
                return None;
            }
            (None, '{' | '[' | '(') => depth += 1,
            (None, '}' | ']' | ')') => depth = depth.saturating_sub(1),
            _ => {}
        }
        Some((at, c, depth))
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::{Params, listed, text_keys};

    /// Commands as the engine declares them: one with two forms, one that refers to another, one that
    /// takes any key, and one with a quote in its text.
    const COMMANDS: &str = r#"
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!("text.setFormat", "Format", [], None, "{ids?|id?, leftIndent?: pt, align?: \"left\"|\"right\"} the paragraphs or {marks: [{id, start}]} alone", ok, run),
        cmd!("text.setStyle", "Style", ["Type"], None, "{ids?, tracking?: 1/1000 em, weight?: {value, axis?} (as `a, b`)} sets it", |s| s.has(), run),
        cmd!(query "paint.setStroke", "Stroke", [], None, "{mode?, …the paint as text.setStyle (or none)}", ok, run, schema: &SCHEMA),
        cmd!("effect.apply", "Effect", [], None, "{effect, …the settings of the effect}", ok, run),
    ]
}
"#;

    fn params() -> Params {
        listed(&[("crates/engine/src/cmd/text.rs".to_owned(), COMMANDS.to_owned())])
    }

    fn hits(src: &str) -> Vec<super::Hit> {
        let ctx = Ctx { params: params(), ..Ctx::default() };
        lint_file("crates/x/src/tests.rs", src, &ctx).into_iter().filter(|h| h.rule.id() == "unlisted-param").collect()
    }

    fn notes(body: &str) -> Vec<String> {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).into_iter().map(|h| h.note).collect()
    }

    #[test]
    fn the_params_text_gives_the_keys_of_each_form_and_of_the_commands_it_names() {
        let params = params();
        let keys = |id: &str| params.get(id).map(|keys| keys.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(keys("text.setFormat"), Some(vec!["align", "id", "ids", "leftIndent"]), "a text after the object hides the next one");
        assert_eq!(keys("text.setStyle"), Some(vec!["ids", "tracking", "weight"]));
        assert_eq!(keys("paint.setStroke"), Some(vec!["ids", "mode", "tracking", "weight"]));
        assert_eq!(keys("effect.apply"), None, "a `…` entry that names no command");
        let (both, more) = text_keys("{a: x|y, b?: 1 | c?: 2} or {d} | {e?=3, …f as g.h} does it, {i}").unwrap();
        assert_eq!((both.iter().map(String::as_str).collect::<Vec<_>>(), more), (vec!["a", "b", "c", "d", "e"], vec!["f as g.h"]));
        assert!(text_keys("no object").is_none() && text_keys("{a").is_none() && text_keys("{1}").is_none());
        let elsewhere = listed(&[("crates/ui-egui/src/cmd.rs".to_owned(), COMMANDS.to_owned())]);
        assert!(elsewhere.is_empty(), "a command of the window has its own parameters: {elsewhere:?}");
    }

    #[test]
    fn a_key_that_the_command_does_not_list_is_reported() {
        let tracking = "the params text of `text.setFormat` does not list `tracking`";
        for body in [
            "s.execute(\"text.setFormat\", &json!({\"ids\": [1], \"tracking\": 100})).unwrap();",
            "s.preview(\"text.setFormat\", &serde_json::json!({\"tracking\": [1, 2], \"align\": \"left\"})).expect(\"runs\");",
            "s.execute(\n    \"text.setFormat\",\n    &json!({\n        // The spacing.\n        \"tracking\": {\"align\": 1},\n    }),\n)\n.unwrap();",
            "s.execute(\"text.setFormat\", &json!({\"tracking\": 1})).unwrap_or_else(|e| panic!(\"{e}\"));",
            "let run = |s: &mut Session, id: &str, p: Value| s.execute(id, &p).unwrap();\nrun(&mut s, \"text.setFormat\", json!({\"tracking\": 1}));",
            "let run = |s: &mut Session, id: &str| s.execute(id, &json!({\"tracking\": 1})).unwrap();\nrun(&mut s, \"text.setFormat\");",
            "let run = |s: &mut Session, p: Value| s.execute(\"text.setFormat\", &p);\nrun(&mut s, json!({\"tracking\": 1})).unwrap();",
            "let run = |s: &mut Session, p: Value| {\n    s.execute(\"text.setFormat\", &p)\n};\nrun(&mut s, json!({\"tracking\": 1})).unwrap();",
        ] {
            assert_eq!(notes(body), [tracking], "{body}");
        }
        let two = notes("s.execute(\"paint.setStroke\", &json!({\"width\": 1, \"mode\": 2, \"x\": 3})).unwrap();");
        assert_eq!(two, ["`width`", "`x`"].map(|key| format!("the params text of `paint.setStroke` does not list {key}")));
        let helpers = "fn run(s: &mut Session, id: &str, p: Value) -> Value {\n    s.execute(id, &p).unwrap_or_else(|e| panic!(\"{id}: {e}\"))\n}\n\
                       fn format(s: &mut Session, p: &Value) -> Result<()> {\n    s.execute(\"text.setFormat\", p)?;\n    Ok(())\n}\n";
        let calls = "#[test]\nfn t() {\n    run(&mut s, \"text.setFormat\", json!({\"tracking\": 1}));\n    format(&mut s, &json!({\"tracking\": 2})).unwrap();\n}\n";
        let found = hits(&format!("{helpers}{calls}"));
        assert_eq!(found.iter().map(|h| (h.line, h.note.as_str())).collect::<Vec<_>>(), [(10, tracking), (11, tracking)]);
    }

    #[test]
    fn a_listed_key_a_refusal_and_open_parameters_are_not_reported() {
        for body in [
            "s.execute(\"text.setFormat\", &json!({\"ids\": [1], \"align\": {\"tracking\": 1}})).unwrap();",
            "s.execute(\"paint.setStroke\", &json!({\"tracking\": 1})).unwrap();",
            "s.execute(\"text.setFormat\", &json!({\"al\\x69gn\": 1})).unwrap();",
            "s.execute(\"effect.apply\", &json!({\"effect\": \"blur\", \"radius\": 1})).unwrap();",
            "s.execute(\"plugin.run\", &json!({\"any\": 1})).unwrap();",
            "s.execute(\"text.setFormat\", &json!([\"tracking\"])).unwrap();",
            "assert!(s.execute(\"text.setFormat\", &json!({\"tracking\": 1})).is_err());",
            "let e = s.execute(\"text.setFormat\", &json!({\"tracking\": 1})).unwrap_err();",
            "let r = s.execute(\"text.setFormat\", &json!({\"tracking\": 1}));\nassert!(r.unwrap_err().to_string().contains(\"tracking\"));",
            "let e = s.execute(\"text.setFormat\", &json!({\"tracking\": 1})).map(|_| String::new()).unwrap_or_else(|e| e.to_string());",
            "s.replay(\"text.setFormat\", &json!({\"tracking\": 1})).unwrap();",
            "app.run(\"text.setFormat\", json!({\"tracking\": 1})).unwrap();",
            "let refused = |s: &mut Session, id: &str, p: Value| s.execute(id, &p).unwrap_err();\nrefused(&mut s, \"text.setFormat\", json!({\"tracking\": 1}));",
        ] {
            assert_eq!(notes(body), [""; 0], "{body}");
        }
        let refused = "fn format(s: &mut Session, p: &Value) -> Result<()> {\n    s.execute(\"text.setFormat\", p)?;\n    Ok(())\n}\n\
                       #[test]\nfn t() {\n    assert!(format(&mut s, &json!({\"tracking\": 1})).is_err());\n    format(&mut s, &json!({\"tracking\": 1})).unwrap_err();\n}\n";
        let found = hits(refused);
        assert!(found.is_empty(), "the test expects the function to give the error: {found:?}");
        let bad = "fn bad(s: &mut Session) -> Result<()> {\n    s.execute(\"text.setFormat\", &json!({\"tracking\": 1}))?;\n    Ok(())\n}\n\
                   #[test]\nfn t() {\n    assert!(bad(&mut s).is_err());\n}\n";
        assert_eq!(hits(bad).len(), 0, "the same with the parameters in the function");
        assert_eq!(hits(&bad.replace("assert!(bad(&mut s).is_err())", "bad(&mut s).unwrap()")).len(), 1);
        let choice = "fn run(s: &mut Session, kind: &str, p: Value) {\n    match kind {\n        \"style\" => s.execute(\"text.setStyle\", &p).unwrap(),\n        \
                      _ => s.execute(\"text.setFormat\", &p).unwrap(),\n    };\n}\n\
                      #[test]\nfn t() {\n    run(&mut s, \"style\", json!({\"tracking\": 1}));\n}\n";
        assert_eq!(hits(choice).len(), 0, "one of the commands takes the key");
        let neither = hits(&choice.replace("tracking", "width"));
        assert_eq!(neither.len(), 1, "one key, one hit");
        assert!([3, 4].iter().all(|&line| touches(&neither[0], Some(&[line].into()))), "a change of either run");
        let shipped = "pub fn set(s: &mut Session) {\n    s.execute(\"text.setFormat\", &json!({\"tracking\": 1})).unwrap();\n}\n";
        let found = lint_file("crates/x/src/format.rs", shipped, &Ctx { params: params(), ..Ctx::default() });
        assert!(found.is_empty(), "code that ships: {found:?}");
    }

    #[test]
    fn an_error_is_followed_through_each_function_that_gives_it_to_its_caller() {
        let written = "fn inner(s: &mut Session) -> Result<()> {\n    s.execute(\"text.setFormat\", &json!({\"tracking\": 1}))?;\n    Ok(())\n}\n";
        let passed = "fn inner(s: &mut Session, p: Value) -> Result<()> {\n    s.execute(\"text.setFormat\", &p)?;\n    Ok(())\n}\n";
        for (inner, call) in [(written, "inner(s)"), (passed, "inner(s, json!({\"tracking\": 1}))")] {
            let asked = format!("{call}?;\n    Ok(())");
            let again = format!("if again {{\n        outer(s, false)?;\n    }}\n    {call}");
            for body in [asked.as_str(), call, again.as_str()] {
                let outer = format!("{inner}fn outer(s: &mut Session, again: bool) -> Result<()> {{\n    {body}\n}}\n");
                let found = |test: &str| hits(&format!("{outer}#[test]\n{test}\n"));
                let refused = found("fn t() {\n    assert!(outer(&mut s, true).is_err());\n}");
                assert!(refused.is_empty(), "the test expects the error that both functions give: {body}: {refused:?}");
                assert_eq!(found("fn t() {\n    outer(&mut s, true).unwrap();\n}").len(), 1, "{body}");
                assert_eq!(found("fn t() -> Result<()> {\n    outer(&mut s, true)?;\n    Ok(())\n}").len(), 1, "{body}");
                assert_eq!(found("fn t() -> Result<()> {\n    outer(&mut s, true)\n}").len(), 1, "the value of the test: {body}");
            }
            // The key is on line 2 or 6.
            let src =
                format!("{inner}fn outer(s: &mut Session) -> Result<()> {{\n    {asked}\n}}\n#[test]\nfn t() {{\n    outer(&mut s).unwrap();\n}}\n");
            let lines: Vec<usize> = (1..=12).filter(|&line| touches(&hits(&src)[0], Some(&[line].into()))).collect();
            assert_eq!(lines, [2, 6, 11], "a change of the run or of a call that leads to it");
            let more =
                format!("{src}#[test]\nfn u() {{\n    outer(&mut s).unwrap();\n}}\n#[test]\nfn v() {{\n    assert!(outer(&mut s).is_err());\n}}\n");
            let lines: Vec<usize> = (9..=20).filter(|&line| touches(&hits(&more)[0], Some(&[line].into()))).collect();
            assert_eq!(lines, [11, 15], "each test that needs the run to succeed, and not the one that expects a refusal");
        }
        let lines = |src: &str| {
            let found = hits(src);
            assert_eq!(found.len(), 1, "{found:?}");
            (1..=30).filter(|&line| touches(&found[0], Some(&[line].into()))).collect::<Vec<usize>>()
        };
        // `left` calls `inner` on line 6 and `right` on line 10. `both` calls the two on lines 14 and 15.
        let way = |name: &str| format!("fn {name}(s: &mut Session) -> Result<()> {{\n    inner(s)?;\n    Ok(())\n}}\n");
        let both = "fn both(s: &mut Session) -> Result<()> {\n    left(s)?;\n    right(s)?;\n    Ok(())\n}\n";
        let tests = "#[test]\nfn t() {\n    both(&mut s).unwrap();\n}\n#[test]\nfn u() {\n    assert!(right(&mut s).is_err());\n}\n";
        let meeting = format!("{written}{}{}{both}{tests}", way("left"), way("right"));
        assert_eq!(lines(&meeting), [2, 6, 10, 14, 15, 20], "each of the ways that meet in one caller");
        // `outer` calls `again` on line 6 and `inner` on line 7, and `again` calls `outer` on line 10.
        let turns = "fn outer(s: &mut Session, n: u8) -> Result<()> {\n    again(s, n)?;\n    inner(s)\n}\n\
                     fn again(s: &mut Session, n: u8) -> Result<()> {\n    outer(s, n - 1)\n}\n";
        let needed = format!("{written}{turns}#[test]\nfn t() {{\n    outer(&mut s, 1).unwrap();\n}}\n");
        assert_eq!(lines(&needed), [2, 6, 7, 10, 14], "functions that call each other");
        let refused = hits(&needed.replace("outer(&mut s, 1).unwrap()", "assert!(outer(&mut s, 1).is_err())"));
        assert!(refused.is_empty(), "the test expects the error of functions that call each other: {refused:?}");
        let uncalled = "pub fn seed(s: &mut Session, again: bool) -> Result<()> {\n    if again {\n        seed(s, false)?;\n    }\n    \
                        s.execute(\"text.setFormat\", &json!({\"tracking\": 1}))?;\n    Ok(())\n}\n";
        assert_eq!(hits(uncalled).len(), 1, "a function that only other files and itself call");
    }

    #[test]
    fn an_error_is_followed_from_a_return_and_from_a_branch() {
        let run = "s.execute(\"text.setFormat\", &json!({\"tracking\": 1}))";
        let found = |body: &str, test: &str| {
            let body = body.replace("RUN", run);
            hits(&format!("fn seed(s: &mut Session, n: u8) -> Result<Value> {{\n    {body}\n}}\n#[test]\nfn t() {{\n    {test}\n}}\n")).len()
        };
        for body in [
            "return RUN;",
            "if n > 0 {\n        return RUN;\n    }\n    other(s)",
            "match n {\n        0 => return RUN,\n        _ => {}\n    }\n    other(s)",
            "if n > 0 { RUN } else { other(s) }",
            "if n < 2 { other(s) } else if let Some(n) = next(n) { step(n); RUN } else if n < 4 { other(s) } else { last(s) }",
            "if n < 2 { other(s) } else { step(n); RUN }",
            "match n {\n        0 => RUN,\n        _ => other(s),\n    }",
            "match n {\n        0 => other(s),\n        _ => RUN\n    }",
            "match n {\n        n if n < 3 => {\n            step(n);\n            RUN\n        }\n        _ => other(s),\n    }",
            "match n {\n        0 => if ready(s) { RUN } else { other(s) },\n        _ => other(s),\n    }",
            "return if n > 0 { RUN } else { other(s) };",
            "return match n {\n        0 => RUN,\n        _ => other(s),\n    };",
            "{\n        step(n);\n        RUN\n    }",
        ] {
            assert_eq!(found(body, "seed(&mut s, 1).unwrap();"), 1, "{body}");
            assert_eq!(found(body, "assert!(seed(&mut s, 1).is_err());"), 0, "the test expects the error: {body}");
        }
        for body in [
            // The error goes to a local, to a closure's caller or nowhere.
            "let run = if n > 0 { RUN } else { other(s) };\n    check(run)",
            "let run = match n {\n        0 => RUN,\n        _ => other(s),\n    };\n    check(run)",
            "check(|s| {\n        return RUN;\n    })",
            "check(|s| if n > 0 { RUN } else { other(s) })",
            "if RUN.is_err() {\n        return other(s);\n    }\n    other(s)",
            "return Ok(json!([RUN.is_ok()]));",
            "let _ = RUN;\n    other(s)",
            "keep(match n {\n        0 => RUN,\n        _ => other(s),\n    })",
            "let kept = Kept { run: RUN };\n    check(kept)",
        ] {
            assert_eq!(found(body, "seed(&mut s, 1).unwrap();"), 0, "{body}");
        }
        // The parameters come from the test, and the run is in a branch.
        let given = "fn put(s: &mut Session, id: &str, p: Value) -> Result<Value> {\n    match s.ready() {\n        false => other(s),\n        true => s.execute(id, &p),\n    }\n}\n\
                     #[test]\nfn t() {\n    put(&mut s, \"text.setFormat\", json!({\"tracking\": 1})).unwrap();\n}\n";
        assert_eq!(hits(given).len(), 1);
        assert_eq!(hits(&given.replace(".unwrap()", ".unwrap_err()")).len(), 0);
    }

    #[test]
    fn functions_that_only_other_files_start_need_the_run_to_succeed() {
        let run = "s.execute(\"text.setFormat\", &json!({\"tracking\": 1}))?;";
        let seed = format!(
            "pub fn seed(s: &mut Session, n: u8) -> Result<()> {{\n    {run}\n    if n > 0 {{\n        again(s, n - 1)?;\n    }}\n    Ok(())\n}}\n"
        );
        let again = "fn again(s: &mut Session, n: u8) -> Result<()> {\n    seed(s, n)\n}\n";
        assert_eq!(hits(&format!("{seed}{again}")).len(), 1, "two functions that call each other");
        let third = format!("{seed}{}fn more(s: &mut Session, n: u8) -> Result<()> {{\n    seed(s, n)\n}}\n", again.replace("seed(", "more("));
        assert_eq!(hits(&third).len(), 1, "three functions");
        let inner = format!("fn inner(s: &mut Session) -> Result<()> {{\n    {run}\n    Ok(())\n}}\n{}{again}", seed.replace(run, "inner(s)?;"));
        assert_eq!(hits(&inner).len(), 1, "a function that they call");
        for (test, count) in [("assert!(again(&mut s, 1).is_err());", 0), ("again(&mut s, 1).unwrap();", 1)] {
            let src = format!("{seed}{again}#[test]\nfn t() {{\n    {test}\n}}\n");
            assert_eq!(hits(&src).len(), count, "a test of the file calls them: {test}");
        }
        let refused = again.replace("    seed(s, n)\n", "    assert!(seed(s, n).is_err());\n    Ok(())\n");
        assert_eq!(hits(&format!("{seed}{refused}")).len(), 0, "one of them expects the error of the other");
    }

    #[test]
    fn the_hit_is_on_the_key_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\ns.execute(\n    \"text.setFormat\",\n    &json!({\n        \"tracking\": 100\n    }),\n)\n.unwrap();\n}\n";
        let found = hits(src);
        assert_eq!(found.iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(6, "t")]);
        assert!(touches(&found[0], Some(&[6].into())), "the key");
        for (line, what) in [(3, "the call"), (4, "the id"), (9, "the `unwrap`")] {
            assert!(touches(&found[0], Some(&[line].into())), "{what}");
        }
        for (line, what) in [(2, "the line above"), (10, "the line below")] {
            assert!(!touches(&found[0], Some(&[line].into())), "{what}");
        }
        let helper = "fn set(s: &mut Session, p: Value) {\n    s.execute(\"text.setFormat\", &p)\n        .unwrap();\n}\n#[test]\nfn t() {\n    set(&mut s, json!({\"tracking\": 1}));\n}\n";
        let through = hits(helper);
        assert_eq!(through.iter().map(|h| h.line).collect::<Vec<_>>(), [7]);
        assert_eq!([1, 2, 3, 4].map(|line| touches(&through[0], Some(&[line].into()))), [false, true, true, false], "the run in the function");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("unlisted-param") && failed.contains("the command that takes the parameter"), "{failed}");
        let allowed = src.replace("        \"tracking\"", "        // test-lint: allow unlisted-param the key changes nothing\n        \"tracking\"");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
