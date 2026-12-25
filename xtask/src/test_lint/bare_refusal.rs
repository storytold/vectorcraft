//! The `bare-refusal` rule: a loop over commands that checks the refusal of a bad parameter without the
//! parameters that the commands need.
//!
//! ```text
//! for (cmd, p) in [("arrange.size", json!({"width": 30})), ("arrange.swap", json!({}))] {
//!     refuses(&mut s, cmd, &[json!({"patterns": "no"})]);
//!     s.execute(cmd, &p).unwrap();
//! }
//! ```
//!
//! `arrange.size` is refused because it has no `width`, whatever `patterns` holds, so the check also
//! passes when the command ignores `patterns`. The test has to clone the parameters of the row and
//! change only the one it is about, or look for the name of the parameter in the error.
//!
//! The rule reads the loops of test code over a list of rows written in the test, where a row gives a
//! command's id and its parameters, and the loop also runs the command with these parameters. It reports
//! a refusal that the test checks only with `assert!(….is_err())`, itself or in a function of the file,
//! when the `json!` given has a parameter that no row has and lacks one that a row has.
//!
//! These are not reported:
//!
//! - A refusal whose error the test reads (`unwrap_err()`).
//! - A call or a function of the file that adds the bad parameter to the ones of the row, and a function
//!   that changes the parameters it gets before it runs the command.
//! - A `json!` with only parameters that the rows have, or with none: a missing one can be the point of
//!   the test.
//! - Parameters that the rule cannot read, such as a local or a `json!` with a key from a local.

use std::collections::BTreeSet;

use super::command_params::keys;
use super::flow::{Callable, Source, Span, arguments, callables, called, receiver, source, unborrowed};
use super::unheld_answer::asserted;
use super::{
    File, Hit, Rule, calls_at, contains, enclosing_open, in_regions, is_assignment, is_ident, matching, norm, skip_turbofish, skip_ws, split_args,
    words,
};

/// The methods and functions that run a command.
const RUNS: &[&str] = &["execute", "run", "preview"];

/// A loop over rows that are written in the test.
struct Table {
    /// The names that the pattern gives the parts of a row; empty for a part that is no plain name.
    names: Vec<String>,
    /// The parts of each row.
    rows: Vec<Vec<Span>>,
    /// The list.
    list: Span,
    body: Span,
}

/// A refusal that the test asks for.
struct Refusal {
    /// The code that asks for it: the `assert!` with the call, or the functions that the call can run.
    asks: Vec<Span>,
    /// The arguments of the call that can be the parameters of the command, with the item when it is one of
    /// a list.
    given: Vec<(usize, Option<usize>)>,
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b"is_err") || !contains(m, b"json!") {
        return vec![];
    }
    let all = callables(m);
    let loops = words(m, b"for", 0, m.len()).into_iter().filter(|&at| in_regions(&file.regions, at));
    let mut hits: Vec<Hit> = vec![];
    for table in loops.filter_map(|at| table(m, &all, at)) {
        let calls = calls_at(m, table.body.0, table.body.1).into_iter().filter(|(_, name, _)| !name.ends_with('!'));
        let calls: Vec<_> = calls.map(|(at, name, method)| (at, name, method, arguments(m, at))).collect();
        for (params, rows) in (0..table.names.len()).filter_map(|i| Some((i, row_keys(file, &table, i)?))) {
            for id in (0..table.names.len()).filter(|&i| table.rows.iter().all(|row| is_text(m, row[i]))) {
                let (id, params) = (&table.names[id], &table.names[params]);
                let place = |args: &[Span], name: &str| args.iter().position(|&arg| is_name(m, arg, name));
                let refusal = |(at, name, method, args): &(usize, String, bool, Vec<Span>)| {
                    let i = place(args, id)?;
                    match fails(m, *at) {
                        Some(asks) => Some(Refusal { asks: vec![asks], given: (0..args.len()).map(|i| (i, None)).collect() }),
                        None if *method => None,
                        None => refuses(file, &all, name, *at, i),
                    }
                };
                // `shows(&s, cmd, &want)` does not run the command with what the row expects of it.
                let works = |call: &(usize, String, bool, Vec<Span>)| {
                    RUNS.contains(&call.1.as_str()) && place(&call.3, id).is_some() && place(&call.3, params).is_some()
                };
                if !calls.iter().any(|call| works(call) && refusal(call).is_none() && !can_fail(m, call.0)) {
                    continue;
                }
                // A call that also takes the parameters of the row can add the bad one to them.
                for call in calls.iter().filter(|call| place(&call.3, params).is_none()) {
                    let Some(Refusal { asks, given }) = refusal(call) else { continue };
                    let (at, _, _, args) = call;
                    let found = given.iter().find_map(|&(i, item)| lacking(file, *args.get(i)?, item, &rows));
                    let Some((new, missing)) = found else { continue };
                    let note = format!("a row of the loop gives `{missing}`, and `{id}` can be refused without it, whatever `{new}` holds");
                    let mut hit = file.hit(*at, Rule::BareRefusal, file.test_at(*at), note);
                    hit.last = file.lines.of(args.last().map_or(*at, |arg| arg.1));
                    // A row that gains a parameter makes an older check of a refusal prove nothing.
                    hit.gates.extend(file.lines.of(table.list.0)..=file.lines.of(table.list.1 - 1));
                    // `.is_err()` can be on a line after the arguments, and a function that no longer reads the
                    // error or adds the other parameters makes an older call of it prove nothing.
                    for (from, to) in asks {
                        hit.gates.extend(file.lines.of(from)..=file.lines.of(to - 1));
                    }
                    if hits.iter().all(|seen| (seen.line, &seen.note) != (hit.line, &hit.note)) {
                        hits.push(hit);
                    }
                }
            }
        }
    }
    hits
}

/// The loop whose `for` is at `at`, when its pattern takes the rows of a written list apart.
fn table(m: &[u8], all: &[Callable], at: usize) -> Option<Table> {
    let open = skip_ws(m, at + "for".len());
    let close = matching(m, open).filter(|_| m[open] == b'(')?;
    let names: Vec<String> = split_args(m, open + 1, close).into_iter().map(|part| plain_name(m, part)).collect();
    let word = skip_ws(m, close + 1);
    if words(m, b"in", word, m.len().min(word + "in".len() + 1)).first() != Some(&word) {
        return None;
    }
    let from = skip_ws(m, word + "in".len());
    let mut to = from;
    while m.get(to).is_some_and(|&c| c != b'{') {
        to = if matches!(m[to], b'(' | b'[') { matching(m, to)? + 1 } else { to + 1 };
    }
    let body = (to, matching(m, to)?);
    let mut list = unborrowed(m, (from, to));
    // `for (cmd, p) in cases {`
    if let Some(name) = std::str::from_utf8(&m[list.0..list.1]).ok().filter(|name| !name.is_empty() && name.bytes().all(is_ident)) {
        let Some(Source::Let(value)) = source(m, all, name, list.0) else { return None };
        list = unborrowed(m, value);
    }
    let start = if m[list.0..list.1].starts_with(b"vec!") { skip_ws(m, list.0 + "vec!".len()) } else { list.0 };
    let end = matching(m, start).filter(|_| m[start] == b'[')?;
    let rest = m.get(end + 1..list.1)?;
    if !matches!(norm(rest).as_str(), "" | ".iter()" | ".into_iter()") {
        return None;
    }
    let row = |(from, _): Span| {
        let open = skip_ws(m, from);
        let close = matching(m, open).filter(|_| m[open] == b'(')?;
        Some(split_args(m, open + 1, close)).filter(|parts| parts.len() == names.len())
    };
    let rows = split_args(m, start + 1, end).into_iter().map(row).collect::<Option<Vec<_>>>().filter(|rows| !rows.is_empty())?;
    Some(Table { names, rows, list: (start, end + 1), body })
}

/// The name that `part` of a pattern gives a value, without a `mut` or a `&`.
fn plain_name(m: &[u8], part: Span) -> String {
    let (from, to) = unborrowed(m, part);
    let name = m[from..to].strip_prefix(b"mut ").unwrap_or(&m[from..to]).trim_ascii();
    if name.iter().all(|&c| is_ident(c)) { String::from_utf8_lossy(name).into_owned() } else { String::new() }
}

/// The keys that each row gives in its part `i`. `None` when a row has something else there than a
/// `json!` that the rule can read, or when no row gives a key.
fn row_keys(file: &File, table: &Table, i: usize) -> Option<Vec<BTreeSet<String>>> {
    let rows = table.rows.iter().map(|row| written(file, row[i])).collect::<Option<Vec<_>>>()?;
    rows.iter().any(|keys| !keys.is_empty()).then_some(rows)
}

/// The keys of the `json!` object `arg`. `None` for something else, or with a key that is not a literal.
fn written(file: &File, arg: Span) -> Option<BTreeSet<String>> {
    let m = &file.m;
    let keys = keys(file, arg)?;
    let (from, to) = unborrowed(m, arg);
    let open = from + m[from..to].iter().position(|&c| c == b'{')?;
    let entries = split_args(m, open + 1, matching(m, open)?).len();
    (entries == keys.len()).then(|| keys.into_iter().map(|(_, key)| key).collect())
}

/// A key of the `json!` that `arg` is, or of one in the list that it is, which no row gives, with a key
/// of a row that it lacks. With `item`, only that one of the list counts.
fn lacking(file: &File, arg: Span, item: Option<usize>, rows: &[BTreeSet<String>]) -> Option<(String, String)> {
    let m = &file.m;
    let (from, to) = unborrowed(m, arg);
    let mut given = vec![(from, to)];
    if m.get(from) == Some(&b'[') {
        given = split_args(m, from + 1, matching(m, from)?);
        if let Some(item) = item {
            given = vec![*given.get(item)?];
        }
    }
    given.into_iter().filter_map(|one| written(file, one)).find_map(|keys| {
        let new = keys.iter().find(|key| rows.iter().all(|row| !row.contains(*key)))?;
        let missing = rows.iter().flatten().find(|key| !keys.contains(*key))?;
        Some((new.clone(), missing.clone()))
    })
}

/// Whether `arg` is the value of `name`, also as `&name`, `*name` or `name.clone()`.
fn is_name(m: &[u8], arg: Span, name: &str) -> bool {
    let (from, to) = unborrowed(m, arg);
    let value = norm(&m[from..to]);
    let value = value.strip_prefix('*').unwrap_or(&value);
    !name.is_empty() && value.strip_suffix(".clone()").unwrap_or(value) == name
}

/// Whether the expression is a string literal.
fn is_text(m: &[u8], span: Span) -> bool {
    let (from, to) = unborrowed(m, span);
    to > from + 1 && m[from] == b'"' && !m[from + 1..to - 1].contains(&b'"') && m[to - 1] == b'"'
}

/// The method called on the result of the call at `at`, and where its call ends.
fn next_method(m: &[u8], at: usize) -> Option<(&[u8], usize)> {
    let name = m[at..].iter().take_while(|&&c| is_ident(c)).count();
    let close = matching(m, skip_turbofish(m, skip_ws(m, at + name)))?;
    let dot = skip_ws(m, close + 1);
    let from = skip_ws(m, dot + 1);
    let len = m.get(from..)?.iter().take_while(|&&c| is_ident(c)).count();
    let end = matching(m, skip_turbofish(m, skip_ws(m, from + len))).filter(|_| m.get(dot) == Some(&b'.'))?;
    Some((&m[from..from + len], end + 1))
}

/// The `assert!` that asks only that the call at `at` fails, to the end of its condition.
fn fails(m: &[u8], at: usize) -> Option<Span> {
    let (_, end) = next_method(m, at).filter(|(name, _)| name == b"is_err")?;
    asserted(m, (receiver(m, at).0, end))
}

/// Whether the test asks if the call at `at` fails, or reads its error.
fn can_fail(m: &[u8], at: usize) -> bool {
    matches!(next_method(m, at), Some((b"unwrap_err" | b"expect_err" | b"err" | b"is_err", _)))
}

/// The call of `name` at `at`, when it runs a function of the file that asks only that the command in its
/// argument `id` fails, with parameters that the function does not make itself.
fn refuses(file: &File, all: &[Callable], name: &str, at: usize, id: usize) -> Option<Refusal> {
    let m = &file.m;
    // The parameters of the function that it gives the command, with the item when it gives one of a list.
    let forwarded = |own: usize| {
        let Callable { params, body, span, .. } = &all[own];
        let Some(id) = params.get(id) else { return vec![] };
        let lent = |name: &str| is_mut_ref(m, name, (span.0, body.0));
        // An error in a local can be read, or given to the caller.
        if [&b"unwrap_err"[..], b"expect_err", b"Err", b"err"].iter().any(|word| !words(m, word, body.0, body.1).is_empty()) {
            return vec![];
        }
        // `for p in bad`, `for p in bad.iter()`
        let each = |local: &str, run: usize| {
            words(m, b"for", body.0, run).into_iter().find_map(|at| {
                let open = at + m[at..run].iter().position(|&c| c == b'{').unwrap_or(0);
                let head = norm(&m[at..open]);
                let list = head.strip_prefix("for")?.trim_start_matches('&').strip_prefix(local)?.strip_prefix("in")?.trim_start_matches('&');
                let list = list.strip_suffix(".iter()").unwrap_or(list);
                let index = params.iter().position(|param| param == list)?;
                let around = matching(m, open).is_some_and(|close| close > run);
                (around && !changes(m, list, lent(list), (body.0, at)) && !changes(m, local, lent(list), (open, run))).then_some(index)
            })
        };
        // `p`, `&p`, `p.clone()` or `&bad[0]` of a parameter that the function has not changed, and not
        // `with(&p, bad)`.
        let given = |arg: Span| {
            let (from, to) = unborrowed(m, arg);
            let name = m[from..to].iter().take_while(|&&c| is_ident(c)).count();
            let rest = &m[from + name..to];
            let local = std::str::from_utf8(&m[from..from + name]).unwrap_or_default();
            if name == 0 || !(rest.is_empty() || rest == b".clone()" || rest.starts_with(b"[")) {
                return vec![];
            }
            match source(m, all, local, from) {
                Some(Source::Param(..)) if changes(m, local, lent(local), (body.0, from)) => vec![],
                Some(Source::Param(owner, index)) if owner == own => {
                    let item = rest.strip_prefix(b"[").and_then(|rest| rest.strip_suffix(b"]"));
                    vec![(index, item.and_then(|item| std::str::from_utf8(item).ok()?.trim().parse::<usize>().ok()))]
                }
                // A closure in the function can get any of them: `bad.iter().for_each(check)`.
                Some(Source::Param(..)) => (0..params.len()).map(|index| (index, None)).collect(),
                Some(Source::Let(_)) => vec![],
                None => each(local, from).map(|index| (index, None)).into_iter().collect(),
            }
        };
        let runs = |run: usize| {
            let args = arguments(m, run);
            let after = args.iter().position(|&arg| is_name(m, arg, id)).map_or(args.len(), |i| i + 1);
            args[after..].iter().flat_map(|&arg| given(arg)).collect::<Vec<_>>()
        };
        calls_at(m, body.0, body.1).into_iter().filter(|&(run, ..)| fails(m, run).is_some()).flat_map(|(run, ..)| runs(run)).collect()
    };
    let mut refusal = Refusal { asks: vec![], given: vec![] };
    for own in called(file, all, name, at) {
        let given = forwarded(own);
        if !given.is_empty() {
            refusal.asks.push((all[own].span.0, all[own].span.1 + 1));
            refusal.given.extend(given);
        }
    }
    (!refusal.given.is_empty()).then_some(refusal)
}

/// Whether the parameter `name` in the list `span` of a function or closure is a `&mut`.
fn is_mut_ref(m: &[u8], name: &str, (from, to): Span) -> bool {
    words(m, name.as_bytes(), from, to).into_iter().any(|at| {
        let after = norm(&m[at + name.len()..to]);
        let kind = after.split([',', ')']).next().unwrap_or_default();
        // `&'a mut [Value]`
        kind.strip_prefix(":&").is_some_and(|kind| kind.starts_with("mut") || kind.starts_with('\'') && kind.contains("mut"))
    })
}

/// Whether the code in `from..to` can change the parameters that the local `name` holds:
/// `name["width"] = …`, `name.as_object_mut()`, `&mut name`, or `add_width(name)` of a `name` that is
/// `lent` as a `&mut`.
fn changes(m: &[u8], name: &str, lent: bool, (from, to): Span) -> bool {
    words(m, name.as_bytes(), from, to).into_iter().any(|at| {
        let head = m[..at].trim_ascii_end();
        if head.ends_with(b".") {
            return false;
        }
        if head.strip_suffix(b"*").unwrap_or(head).trim_ascii_end().ends_with(b"&mut") {
            return true;
        }
        let mut next = skip_ws(m, at + name.len());
        if lent && matches!(head.last(), Some(b'(' | b',')) && matches!(m.get(next), Some(b')' | b',')) {
            // A macro only reads it, and so does a command.
            let call = enclosing_open(m, at).filter(|&open| m[open] == b'(').map_or(&b""[..], |open| m[..open].trim_ascii_end());
            let callee = &call[call.len() - call.iter().rev().take_while(|&&c| is_ident(c)).count()..];
            return !callee.is_empty() && RUNS.iter().all(|run| run.as_bytes() != callee);
        }
        // Over the indexes and the fields to the assignment or to the first method.
        loop {
            match m.get(next) {
                Some(b'[') => {
                    let Some(close) = matching(m, next) else { return false };
                    next = skip_ws(m, close + 1);
                }
                Some(b'.') => {
                    let field = skip_ws(m, next + 1);
                    let end = field + m[field..].iter().take_while(|&&c| is_ident(c)).count();
                    next = skip_ws(m, end);
                    if end == field || m.get(next) == Some(&b'(') {
                        return m[field..end].ends_with(b"_mut");
                    }
                }
                _ => return is_assignment(m, next),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    const ROWS: &str = "[\n(\"arrange.size\", json!({\"width\": 30})),\n(\"arrange.swap\", json!({})),\n]";
    const REFUSES: &str =
        "fn refuses(s: &mut Session, cmd: &str, bad: &[Value]) {\nfor p in bad {\nassert!(s.execute(cmd, p).is_err(), \"{cmd} {p}\");\n}\n}\n";

    fn hits(path: &str, src: &str) -> Vec<super::Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "bare-refusal").collect()
    }

    /// The hits in a test that loops over `rows` as `(cmd, p)` with the body `body`.
    fn in_loop(rows: &str, body: &str) -> usize {
        hits("crates/x/src/tests.rs", &format!("{REFUSES}#[test]\nfn t() {{\nfor (cmd, p) in {rows} {{\n{body}\n}}\n}}\n")).len()
    }

    #[test]
    fn a_refusal_without_the_parameters_of_the_row_is_reported() {
        for body in [
            "refuses(&mut s, cmd, &[json!({\"patterns\": 0}), json!({\"patterns\": \"no\"})]);\ns.execute(cmd, &p).unwrap();",
            "assert!(s.execute(cmd, &json!({\"patterns\": 0})).is_err());\ns.execute(cmd, &p).unwrap();",
            "assert!(s.execute(cmd, &json!({\"patterns\": 0})).is_err(), \"{cmd}\");\nrun(&mut s, cmd, p.clone());",
            "s.execute(cmd, &p).unwrap();\nif strict {\nassert!(app.run(cmd, json!({\"patterns\": 0})).is_err());\n}",
        ] {
            assert_eq!(in_loop(ROWS, body), 1, "{body}");
        }
        let body = "assert!(s.execute(cmd, &json!({\"patterns\": 0})).is_err());\ns.execute(cmd, &p).unwrap();";
        for rows in [format!("&{ROWS}"), format!("{ROWS}.into_iter()"), format!("vec!{ROWS}")] {
            assert_eq!(in_loop(&rows, body), 1, "{rows}");
        }
        let named = format!("#[test]\nfn t() {{\nlet cases = {ROWS};\nfor (cmd, p) in cases {{\n{body}\n}}\n}}\n");
        assert_eq!(hits("crates/x/src/tests.rs", &named).len(), 1);
    }

    #[test]
    fn a_refusal_that_is_about_the_parameter_is_not_reported() {
        for body in [
            // The parameters of the row, with one changed.
            "let mut given = p.clone();\ngiven[\"patterns\"] = json!(0);\nrefuses(&mut s, cmd, &[given]);\ns.execute(cmd, &p).unwrap();",
            "assert!(run_with(&mut s, cmd, &p, json!({\"patterns\": 0})).is_err());\ns.execute(cmd, &p).unwrap();",
            // The error says what is wrong.
            "let e = s.execute(cmd, &json!({\"patterns\": 0})).unwrap_err().to_string();\nassert!(e.contains(\"patterns\"));\ns.execute(cmd, &p).unwrap();",
            // A missing parameter is the point.
            "assert!(s.execute(cmd, &json!({})).is_err());\ns.execute(cmd, &p).unwrap();",
            "assert!(s.execute(cmd, &json!({\"width\": 0})).is_err());\ns.execute(cmd, &p).unwrap();",
            // It has every parameter of the rows.
            "assert!(s.execute(cmd, &json!({\"width\": 30, \"patterns\": 0})).is_err());\ns.execute(cmd, &p).unwrap();",
            // A key that the rule cannot read.
            "assert!(s.execute(cmd, &json!({key: 0, \"patterns\": 0})).is_err());\ns.execute(cmd, &p).unwrap();",
            // Another command.
            "assert!(s.execute(\"arrange.sort\", &json!({\"patterns\": 0})).is_err());\ns.execute(cmd, &p).unwrap();",
            // It has to work.
            "assert!(!s.execute(cmd, &json!({\"patterns\": 0})).is_err());\ns.execute(cmd, &p).unwrap();",
            "s.execute(cmd, &json!({\"patterns\": 0})).unwrap();\ns.execute(cmd, &p).unwrap();",
            "assert_eq!(s.execute(cmd, &json!({\"patterns\": 0})).is_err(), false);\ns.execute(cmd, &p).unwrap();",
            // The rows hold no parameters that work.
            "assert!(s.execute(cmd, &json!({\"patterns\": 0})).is_err());\ns.execute(cmd, &json!({})).unwrap();\nshows(&s, cmd, &p);",
            "assert!(s.execute(cmd, &json!({\"patterns\": 0})).is_err());\nassert!(s.execute(cmd, &p).is_err());",
            "assert!(s.execute(cmd, &json!({\"patterns\": 0})).is_err());\nassert_eq!(p[\"width\"], 30);",
        ] {
            assert_eq!(in_loop(ROWS, body), 0, "{body}");
        }
        let body = "assert!(s.execute(cmd, &json!({\"patterns\": 0})).is_err());\ns.execute(cmd, &p).unwrap();";
        for rows in ["[(\"a\", json!({})), (\"b\", json!({}))]", "[(\"a\", sized(30)), (\"b\", json!({\"width\": 3}))]", "ROWS", "rows()"] {
            assert_eq!(in_loop(rows, body), 0, "{rows}");
        }
        let without = body.replace("&p", "&json!({\"width\": 3})");
        let single = format!("#[test]\nfn t() {{\nfor cmd in [\"a\", \"b\"] {{\n{without}\n}}\n}}\n");
        assert!(hits("crates/x/src/tests.rs", &single).is_empty(), "no row gives parameters");
    }

    #[test]
    fn a_helper_that_reads_the_error_or_adds_the_other_parameters_is_not_reported() {
        let test = format!(
            "#[test]\nfn t() {{\nfor (cmd, p) in {ROWS} {{\nrefuses(&mut s, cmd, &[json!({{\"patterns\": 0}})]);\ns.execute(cmd, &p).unwrap();\n}}\n}}\n"
        );
        assert_eq!(hits("crates/x/src/tests.rs", &format!("{REFUSES}{test}")).len(), 1);
        for helper in [
            "fn refuses(s: &mut Session, cmd: &str, bad: &[Value]) {\nfor p in bad {\nlet e = s.execute(cmd, p).unwrap_err();\nassert!(e.contains(\"patterns\"));\n}\n}\n",
            "fn refuses(s: &mut Session, cmd: &str, bad: &[Value]) {\nlet all = with(&works(cmd), &bad[0]);\nassert!(s.execute(cmd, &all).is_err());\n}\n",
            "fn refuses(s: &mut Session, cmd: &str, bad: &[Value]) {\nassert!(s.execute(cmd, &with(&works(cmd), &bad[0])).is_err());\n}\n",
            "fn refuses(s: &mut Session, cmd: &str, bad: &[Value]) {\nfor p in bad.iter().map(|b| with(&works(cmd), b)) {\nassert!(s.execute(cmd, &p).is_err());\n}\n}\n",
            "fn refuses(s: &mut Session, cmd: &str, bad: &[Value]) {\ns.execute(cmd, &bad[0]).unwrap();\n}\n",
            "fn refuses(s: &mut Session, cmd: &str, bad: &[Value]) {\nassert!(s.execute(\"arrange.sort\", &bad[0]).is_err());\nlog(cmd);\n}\n",
            // The function writes the other parameter into the one that it gets.
            "fn refuses(s: &mut Session, cmd: &str, mut bad: Vec<Value>) {\nbad[0][\"width\"] = json!(30);\nassert!(s.execute(cmd, &bad[0]).is_err());\n}\n",
            "fn refuses(s: &mut Session, cmd: &str, mut bad: Vec<Value>) {\nbad[0].as_object_mut().unwrap().insert(\"width\".into(), json!(30));\nassert!(s.execute(cmd, &bad[0]).is_err());\n}\n",
            "fn refuses(s: &mut Session, cmd: &str, mut bad: Vec<Value>) {\nadd_width(&mut bad[0]);\nassert!(s.execute(cmd, &bad[0]).is_err());\n}\n",
            "fn refuses(s: &mut Session, cmd: &str, bad: &mut [Value]) {\nfor p in bad {\np[\"width\"] = json!(30);\nassert!(s.execute(cmd, p).is_err());\n}\n}\n",
            "fn refuses(s: &mut Session, cmd: &str, mut bad: Vec<Value>) {\nadd_width(&mut bad);\nfor p in &bad {\nassert!(s.execute(cmd, p).is_err());\n}\n}\n",
            "fn refuses(s: &mut Session, cmd: &str, bad: &mut [Value]) {\nfor p in bad {\nadd_width(p);\nassert!(s.execute(cmd, p).is_err());\n}\n}\n",
            "fn refuses(s: &mut Session, cmd: &str, bad: &mut Vec<Value>) {\nadd_width(bad);\nassert!(s.execute(cmd, &bad[0]).is_err());\n}\n",
            "fn refuses(s: &mut Session, cmd: &str, mut bad: Vec<Value>) {\nfor p in &bad {\nlog(p);\n}\nadd_width(&mut bad);\nfor p in &bad {\nassert!(s.execute(cmd, p).is_err());\n}\n}\n",
        ] {
            assert!(hits("crates/x/src/tests.rs", &format!("{helper}{test}")).is_empty(), "{helper}");
        }
        // It reads the parameter, or changes it after the refusal.
        for helper in [
            "fn refuses(s: &mut Session, cmd: &str, bad: &[Value]) {\nassert!(bad[0][\"width\"] == Value::Null);\nlog(bad.len());\nassert!(s.execute(cmd, &bad[0]).is_err());\n}\n",
            "fn refuses(s: &mut Session, cmd: &str, mut bad: Vec<Value>) {\nassert!(s.execute(cmd, &bad[0]).is_err());\nbad[0][\"width\"] = json!(30);\ns.execute(cmd, &bad[0]).unwrap();\n}\n",
            "fn refuses(s: &mut Session, cmd: &str, mut bad: Vec<Value>) {\nbad.extend([Value::Null]);\nfor p in &bad {\nlog(p);\nassert!(s.execute(cmd, p).is_err());\n}\n}\n",
            "fn refuses(s: &mut Session, cmd: &str, bad: &[Value]) {\nlet check = |p: &Value| assert!(s.execute(cmd, p).is_err());\nbad.iter().for_each(check);\n}\n",
        ] {
            assert_eq!(hits("crates/x/src/tests.rs", &format!("{helper}{test}")).len(), 1, "{helper}");
        }
    }

    #[test]
    fn only_the_parameters_that_a_helper_gives_the_command_count() {
        let (all, lacks) = ("json!({\"width\": 30, \"patterns\": \"no\"})", "json!({\"patterns\": 0})");
        let two =
            "fn refuses(s: &mut Session, cmd: &str, context: &Value, bad: &Value) {\nlog(context);\nassert!(s.execute(cmd, bad).is_err());\n}\n";
        let each = "fn refuses(s: &mut Session, cmd: &str, context: &Value, bad: &[Value]) {\nlog(context);\nfor p in bad {\nassert!(s.execute(cmd, p).is_err());\n}\n}\n";
        let second = "fn refuses(s: &mut Session, cmd: &str, bad: &[Value]) {\nlog(&bad[0]);\nassert!(s.execute(cmd, &bad[1]).is_err());\n}\n";
        for (helper, args, count) in [
            (two, format!("&{lacks}, &{all}"), 0),
            (two, format!("&{all}, &{lacks}"), 1),
            (each, format!("&{lacks}, &[{all}]"), 0),
            (each, format!("&{all}, &[{all}, {lacks}]"), 1),
            (second, format!("&[{lacks}, {all}]"), 0),
            (second, format!("&[{all}, {lacks}]"), 1),
        ] {
            let test =
                format!("#[test]\nfn t() {{\nfor (cmd, p) in {ROWS} {{\nrefuses(&mut s, cmd, {args});\ns.execute(cmd, &p).unwrap();\n}}\n}}\n");
            assert_eq!(hits("crates/x/src/tests.rs", &format!("{helper}{test}")).len(), count, "{helper}{args}");
        }
    }

    #[test]
    fn a_change_of_the_helper_that_asks_for_the_refusal_counts() {
        let src = format!(
            "{REFUSES}fn other() {{}}\n#[test]\nfn t() {{\nfor (cmd, p) in {ROWS} {{\nrefuses(&mut s, cmd, &[json!({{\"patterns\": 0}})]);\ns.execute(cmd, &p).unwrap();\n}}\n}}\n"
        );
        let found = hits("crates/x/src/tests.rs", &src);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [13]);
        for (line, touched) in [(1, true), (2, true), (3, true), (5, true), (6, false), (8, false), (13, true), (14, false)] {
            assert_eq!(touches(&found[0], Some(&[line].into())), touched, "line {line}");
        }
    }

    #[test]
    fn a_change_of_any_line_of_the_condition_counts() {
        let src = format!(
            "#[test]\nfn t() {{\nfor (cmd, p) in {ROWS} {{\nassert!(\ns.execute(cmd, &json!({{\"patterns\": 0}}))\n.is_err(),\n\"{{cmd}}\"\n);\ns.execute(cmd, &p).unwrap();\n}}\n}}\n"
        );
        let found = hits("crates/x/src/tests.rs", &src);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [8]);
        for (line, touched) in [(7, true), (8, true), (9, true), (10, false), (12, false)] {
            assert_eq!(touches(&found[0], Some(&[line].into())), touched, "line {line}");
        }
    }

    #[test]
    fn a_change_of_a_row_counts_and_a_reason_exempts_the_check() {
        let src = format!(
            "#[test]\nfn t() {{\nfor (cmd, p) in {ROWS} {{\nlet mut s = session();\nassert!(s.execute(cmd, &json!({{\"patterns\": 0}})).is_err());\ns.execute(cmd, &p).unwrap();\n}}\n}}\n"
        );
        let found = hits("crates/x/src/tests.rs", &src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(shown, [(8, "t", "a row of the loop gives `width`, and `cmd` can be refused without it, whatever `patterns` holds")]);
        for (line, touched) in [(2, false), (4, true), (7, false), (8, true), (9, false)] {
            assert_eq!(touches(&found[0], Some(&[line].into())), touched, "line {line}");
        }
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("[bare-refusal]") && failed.contains("bare-refusal: clone the parameters"), "{failed}");
        let allowed = src.replace("assert!(s", "// test-lint: allow bare-refusal both commands work without parameters\nassert!(s");
        assert_ne!(src, allowed);
        assert!(hits("crates/x/src/tests.rs", &allowed).is_empty());
        assert!(hits("crates/x/src/run.rs", &src.replace("#[test]\n", "")).is_empty(), "code that ships");
    }
}
