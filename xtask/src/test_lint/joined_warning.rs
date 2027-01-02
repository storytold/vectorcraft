//! The `joined-warning` rule: several warnings that leave the engine as one text.
//!
//! The interface translates a reply's warnings one by one, from `warningDetails`. When the reply has
//! only `warning`, the interface looks up the whole text, and no catalog has a row for two joined
//! warnings, so they stay in English.
//!
//! In the code of `crates/engine/src` that ships, the rule reports
//!
//! - a `warning` of a reply that is made with `join("; ")` or `join(". ")`, also through one local,
//!   unless the same block, or a block around it, sets `warningDetails` of that reply;
//! - a function that gives `Option<String>` and returns such a joined text. Its caller cannot take the
//!   warnings apart again.
//!
//! It does not report a list inside a `format!`, which is a part of one sentence. It does not find a
//! separator that is not a literal, warnings that `format!` puts together, a local that a function
//! returns, a function with another return type, or a `return` between `warning` and the
//! `warningDetails` after it.

use super::flow::{Callable, Source, Span, arguments, arm_arrow, binding, callables, holder, locals, plain_let, receiver, source, unnamed};
use super::loops::{is_word, shipped};
use super::types::after_attributes;
use super::unknown_command::statement;
use super::{File, Hit, Rule, calls_at, contains, enclosing_open, find, is_assignment, is_ident, matching, name_at, norm, skip_ws};

/// The separators that stand between two warnings, as they are written in the code.
const SEPARATORS: [&[u8]; 2] = [b"\"; \"", b"\". \""];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !file.path.starts_with("crates/engine/src/") || !contains(&file.m, b"join") || !SEPARATORS.iter().any(|text| contains(file.src, text)) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let joins = joins(file, m);
    if joins.is_empty() {
        return vec![];
    }
    let all = callables(m);
    let details = writes(file, m, &all, "warningDetails");
    let unlisted = writes(file, m, &all, "warning")
        .into_iter()
        .filter(|write| joined(m, &all, &joins, write.value) && !details.iter().any(|list| list.same_reply(write) && list.reaches(write.at)));
    let mut hits: Vec<Hit> = unlisted
        .map(|write| {
            let mut hit = file.hit(write.at, Rule::JoinedWarning, "", "joins several warnings and does not list them in `warningDetails`".to_owned());
            hit.last = file.lines.of(write.value.1);
            hit.column = file.lines.column(write.at);
            hit
        })
        .collect();
    hits.extend(joins.iter().filter_map(|&at| {
        let function = &all[holder(&all, at)?];
        let note = || format!("`{}` returns several warnings as one text", function.name);
        let hit = || Hit { column: file.lines.column(at), ..file.hit(at, Rule::JoinedWarning, "", note()) };
        (gives_text(m, function) && returned(m, &all, function.body.1, at)).then(hit)
    }));
    hits
}

/// A place that sets a field of a reply.
struct Write {
    /// Where the name of the field is.
    at: usize,
    /// What the field belongs to, as it is written. `None` for a field of a `json!` object that no name gets.
    reply: Option<String>,
    /// Where the local that `reply` starts with is bound. Another local can have the same name.
    bound: Option<usize>,
    value: Span,
    /// The braces around it.
    block: Span,
}

impl Write {
    /// Whether `at` is in the block of this write.
    fn reaches(&self, at: usize) -> bool {
        self.block.0 < at && at < self.block.1
    }

    /// Whether both set a field of one reply. Two fields without a name are in one only in the same object.
    fn same_reply(&self, other: &Write) -> bool {
        self.reply == other.reply && self.bound == other.bound && (self.reply.is_some() || self.block == other.block)
    }
}

/// The places that set `field`: `out["field"] = …`, `map.insert("field".into(), …)` and
/// `json!({"field": …})`.
fn writes(file: &File, m: &[u8], all: &[Callable], field: &str) -> Vec<Write> {
    let literal = format!("\"{field}\"");
    let places = std::iter::successors(find(file.src, literal.as_bytes(), 0), |at| find(file.src, literal.as_bytes(), at + literal.len()));
    // The mask keeps the quotes of a literal, and nothing of a comment or of a longer literal's text.
    places.filter(|&at| m[at] == b'"').filter_map(|at| write_at(file, m, all, (at, at + literal.len()))).collect()
}

/// The text of a reply, with the text of its keys, since `out["first"]` is not `out["second"]`, and where the local that
/// it starts with is bound.
fn reply_at(file: &File, m: &[u8], all: &[Callable], place: Span) -> Option<(String, Option<usize>)> {
    let (from, to) = name_at(m, place.0);
    let bound = binding(m, all, &String::from_utf8_lossy(&m[from..to]), from).map(|(bound, _)| bound);
    Some((file.src_norm(place), bound))
}

/// The write whose field is named by the literal from `at` to `end`.
fn write_at(file: &File, m: &[u8], all: &[Callable], (at, end): Span) -> Option<Write> {
    let open = enclosing_open(m, at)?;
    let next = skip_ws(m, end);
    let of = |at: usize| reply_at(file, m, all, receiver(m, at));
    let (reply, value) = match m[open] {
        b'[' if m.get(next) == Some(&b']') => {
            let equals = skip_ws(m, next + 1);
            is_assignment(m, equals).then(|| (of(open), (equals + 1, value_end(m, equals + 1))))?
        }
        b'(' => {
            let insert = m[..open].trim_ascii_end().strip_suffix(b"insert")?.len();
            let [key, value] = arguments(m, insert)[..] else { return None };
            (skip_ws(m, key.0) == at).then(|| (of(insert), value))?
        }
        b'{' if m.get(next) == Some(&b':') => (object_name(file, m, all, open), (next + 1, value_end(m, next + 1))),
        _ => return None,
    };
    // The fields of an object with a name are there for the code after it.
    let inside = if m[open] == b'{' && reply.is_some() { enclosing_open(m, open) } else { Some(open) };
    let block = std::iter::successors(inside, |&open| enclosing_open(m, open)).find(|&open| m[open] == b'{')?;
    let (reply, bound) = reply.unzip();
    Some(Write { at, reply, bound: bound.flatten(), value, block: (block, matching(m, block)?) })
}

/// The name that gets the `json!` object which opens at `open`, as [`reply_at`] gives it: `out` in
/// `let mut out = json!({…})` and in `out = json!({…})`.
fn object_name(file: &File, m: &[u8], all: &[Callable], open: usize) -> Option<(String, Option<usize>)> {
    let call = enclosing_open(m, open)?;
    let mut before = m[..call].trim_ascii_end().strip_suffix(b"json!")?.trim_ascii_end();
    while let Some(path) = before.strip_suffix(b"::") {
        let (from, _) = receiver(m, path.trim_ascii_end().len());
        before = m[..from].trim_ascii_end();
    }
    let place = before.strip_suffix(b"=")?.trim_ascii_end().len();
    let start = after_attributes(m, statement(m, call), m.len());
    if is_word(m, start, b"let") {
        return plain_let(m, start).map(|(name, _)| (name, Some(start)));
    }
    reply_at(file, m, all, receiver(m, place))
}

/// Where the value that starts at `from` ends: at a `;` or a `,` outside brackets, or at the end of the
/// block or the list around it.
fn value_end(m: &[u8], from: usize) -> usize {
    let mut at = from;
    while at < m.len() && !b";,)]}".contains(&m[at]) {
        at = matching(m, at).map_or(at + 1, |close| close + 1);
    }
    at.min(m.len())
}

/// The methods that give the text on.
const GIVES_ON: [&[u8]; 5] = [b"as_str", b"clone", b"into", b"to_owned", b"to_string"];

/// Whether the text that ends at `end` is only tested or cut, as in `warning.is_empty()`.
fn only_read(m: &[u8], end: usize) -> bool {
    let dot = skip_ws(m, end);
    let method = skip_ws(m, dot + 1);
    m.get(dot) == Some(&b'.') && !GIVES_ON.iter().any(|name| is_word(m, method, name))
}

/// The calls of `join` with one of the [`SEPARATORS`], except those in a `format!` and those whose text
/// is only read.
fn joins(file: &File, m: &[u8]) -> Vec<usize> {
    let calls = calls_at(m, 0, m.len()).into_iter().filter(|(_, name, method)| *method && name == "join").map(|(at, ..)| at);
    calls
        .filter(|&at| {
            let [(from, to)] = arguments(m, at)[..] else { return false };
            let end = enclosing_open(m, from).and_then(|open| matching(m, open));
            SEPARATORS.contains(&file.src[from..to].trim_ascii()) && !in_format(m, at) && end.is_some_and(|close| !only_read(m, close + 1))
        })
        .collect()
}

/// Whether `at` is in the arguments of a `format!`.
fn in_format(m: &[u8], at: usize) -> bool {
    std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open)).any(|open| m[..open].trim_ascii_end().ends_with(b"format!"))
}

/// Whether the value holds one of `joins`, or a local whose `let` does.
fn joined(m: &[u8], all: &[Callable], joins: &[usize], value: Span) -> bool {
    let holds = |(from, to): Span| joins.iter().any(|&at| from <= at && at < to);
    let from_local = |(at, name): &(usize, String)| matches!(source(m, all, name, *at), Some(Source::Let(value)) if holds(value));
    let given = |(at, name): &(usize, String)| !in_format(m, *at) && !only_read(m, at + name.len());
    holds(value) || locals(m, value).iter().any(|local| given(local) && from_local(local))
}

/// Whether the function gives `Option<String>`.
fn gives_text(m: &[u8], function: &Callable) -> bool {
    let head = norm(&m[function.span.0..function.body.0]);
    function.scope.is_none() && (head.ends_with(")->Option<String>") || head.contains(")->Option<String>where"))
}

/// Whether the function whose body ends at `body_end` returns the text of the `join` at `at`: as its
/// last value, through the blocks and the `match` arms around it, or with `return`. `Some(…)`,
/// `then(|| …)` and `then_some(…)` pass the text on. A `return` in a closure without a name gives the text to what
/// takes the closure. A closure that is called where it is written, as in `(|| …)()`, gives it to that call.
fn returned(m: &[u8], all: &[Callable], body_end: usize, at: usize) -> bool {
    // A comma after the last argument is a part of the call.
    let past = |at: usize| {
        let next = skip_ws(m, at);
        let more = skip_ws(m, next + 1);
        if m.get(next) == Some(&b',') && m.get(more) == Some(&b')') { more } else { next }
    };
    let after = |open: usize| matching(m, open).map(|close| past(close + 1));
    // The start of what gives the text so far, and the code after it.
    let mut from = at;
    let mut end = find(m, b"(", at).and_then(after);
    while let Some(next) = end.filter(|&next| next < body_end) {
        // Of the groups that pass the text on, only one with a closure can be called.
        if m[from] == b'(' && m[next] == b'(' {
            end = after(next);
            continue;
        }
        let last = matches!(m[next], b')' | b'}');
        let Some(open) = enclosing_open(m, from).filter(|&open| last || m[open] == b'{') else { return false };
        if !passes_text(m, open) {
            return false;
        }
        if m[open] == b'{' && b";,}".contains(&m[next]) && is_word(m, expression_start(m, from), b"return") {
            let Some((start, stop)) = unnamed(m, all, from) else { return true };
            (from, end) = (start, Some(past(stop)));
            continue;
        }
        let arm = m[from] == b'{' && m[..from].trim_ascii_end().ends_with(b"=>");
        if !(last || arm || m[next] == b',') {
            return false;
        }
        (from, end) = (open, after(open).and_then(|end| after_else(m, end)));
    }
    end == Some(body_end)
}

/// Whether the delimiter at `open` belongs to a block, a group, or a call that passes the text on.
fn passes_text(m: &[u8], open: usize) -> bool {
    let head = m[..open].trim_ascii_end();
    match m[open] {
        b'{' => !head.ends_with(b"!"),
        b'(' => {
            let start = head.iter().rposition(|&c| !is_ident(c) && c < 0x80).map_or(0, |at| at + 1);
            match &head[start..] {
                b"Some" | b"then" | b"then_some" | b"return" | b"if" | b"match" | b"while" | b"in" => true,
                b"" => head.ends_with(b"=>") || !matches!(head.last(), Some(b')' | b']' | b'?' | b'>' | b'!')),
                _ => false,
            }
        }
        _ => false,
    }
}

/// Where the statement or the value of a `match` arm that holds `at` starts.
fn expression_start(m: &[u8], at: usize) -> usize {
    let start = statement(m, at);
    arm_arrow(m, start, at).map_or(start, |arrow| skip_ws(m, arrow + "=>".len()))
}

/// The code after the `else` blocks that start at `at`, or `at` when there are none.
fn after_else(m: &[u8], mut at: usize) -> Option<usize> {
    while is_word(m, at, b"else") {
        at = skip_ws(m, matching(m, find(m, b"{", at)?)? + 1);
    }
    Some(at)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::super::{Ctx, Hit, Origin, base_hits, counts_unchanged, finish, lint_file, was_reported};

    const PATH: &str = "crates/engine/src/cmd/fonts.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "joined-warning").collect()
    }

    /// The lines of the hits in a command with this body, whose first line is 1.
    fn in_command(body: &str) -> Vec<usize> {
        let src = format!("fn reply(mut out: Value, warnings: &[String]) -> Value {{\n{body}\n    out\n}}\n");
        hits_in(PATH, &src).into_iter().map(|h| h.line - 1).collect()
    }

    /// The hits in a function with this return type and body.
    fn in_function(gives: &str, body: &str) -> usize {
        hits_in(PATH, &format!("fn font_warning(parts: Vec<String>) -> {gives} {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_joined_warning_without_its_list_is_reported() {
        for (body, line) in [
            ("out[\"warning\"] = json!(warnings.join(\"; \"));", 1),
            ("out[\"warning\"] = json!(warnings.join(\". \"));", 1),
            ("if !warnings.is_empty() {\n    out[\"warning\"] = warnings.join(\"; \").into();\n}", 2),
            ("map.insert(\"warning\".into(), warnings.join(\"; \").into());", 1),
            ("let out = json!({\"ids\": ids, \"warning\": warnings.join(\"; \")});", 1),
            (
                "let warning = warnings.join(\"; \");\nout[\"warning\"] = json!(match old {\n    Some(old) => format!(\"{old}; {warning}\"),\n    None => warning,\n});",
                2,
            ),
            // The list is read, or belongs to another reply or another branch.
            ("let old = out[\"warningDetails\"].as_array();\nout[\"warning\"] = json!(warnings.join(\"; \"));", 2),
            ("other[\"warningDetails\"] = json!(warnings);\nout[\"warning\"] = json!(warnings.join(\"; \"));", 2),
            ("out[\"a\"][\"warningDetails\"] = json!(warnings);\nout[\"b\"][\"warning\"] = json!(warnings.join(\"; \"));", 2),
            ("let other = json!({\"warningDetails\": warnings});\nout[\"warning\"] = json!(warnings.join(\"; \"));", 2),
            ("send(json!({\"warningDetails\": warnings}));\nsend(json!({\"warning\": warnings.join(\"; \")}));", 2),
            ("out[\"warning\"] = json!(warnings.join(\"; \"));\nif a {\n    out[\"warningDetails\"] = json!(warnings);\n}", 1),
            // The name is the one of another reply in the block.
            (
                "out[\"warningDetails\"] = json!(warnings);\n{\n    let mut out = json!({});\n    out[\"warning\"] = json!(warnings.join(\"; \"));\n    send(out);\n}",
                4,
            ),
            ("out[\"warningDetails\"] = json!(warnings);\n{\n    let out = json!({\"warning\": warnings.join(\"; \")});\n    send(out);\n}", 3),
            ("if a {\n    out[\"warningDetails\"] = json!(warnings);\n} else {\n    out[\"warning\"] = json!(warnings.join(\"; \"));\n}", 4),
        ] {
            assert_eq!(in_command(body), [line], "{body}");
        }
    }

    #[test]
    fn a_listed_warning_and_a_single_one_are_not_reported() {
        for body in [
            "out[\"warning\"] = json!(warnings.join(\"; \"));\nout[\"warningDetails\"] = json!(warnings);",
            "if a {\n    out[\"warning\"] = json!(warnings.join(\"; \"));\n}\nout[\"warningDetails\"] = json!(warnings);",
            "let w = Value::String(warnings.join(\"; \"));\nmap.insert(\"warning\".into(), w.clone());\nmap.insert(\"warningDetails\".into(), warnings.into());",
            "let out = json!({\"warning\": warnings.join(\"; \"), \"warningDetails\": warnings});",
            "let mut r = json!({\"warning\": warnings.join(\"; \")});\nr[\"warningDetails\"] = json!(warnings);",
            "let mut out = json!({\"warningDetails\": warnings});\nout[\"warning\"] = json!(warnings.join(\"; \"));",
            "#[allow(unused_mut)]\n#[cfg(unix)]\nlet mut out = json!({\"warningDetails\": warnings});\nout[\"warning\"] = json!(warnings.join(\"; \"));",
            concat!(
                "let mut reply = serde_json::json!({\"warningDetails\": warnings});\n",
                "reply[\"warning\"] = json!(warnings.join(\"; \"));\n",
                "out = serde_json::json!({\"warning\": warnings.join(\"; \")});\n",
                "out[\"warningDetails\"] = json!(warnings);",
            ),
            "out[\"warning\"] = json!(if warnings.join(\"; \").contains(query) { FIRST } else { SECOND });",
            "let text = warnings.join(\"; \");\nout[\"warning\"] = json!(if text.is_empty() { NONE } else { SOME });",
            // The names in one sentence.
            "out[\"warning\"] = json!(format!(\"objects left: {}\", names.join(\"; \")));",
            "let names = names.join(\"; \");\nout[\"warning\"] = json!(format!(\"objects left: {}\", names));",
            "out[\"warning\"] = json!(names.join(\", \"));",
            "out[\"note\"] = json!(warnings.join(\"; \"));",
            "assert(out[\"warning\"] == warnings.join(\"; \"));",
        ] {
            assert!(in_command(body).is_empty(), "{body}");
        }
    }

    #[test]
    fn a_function_that_returns_joined_warnings_is_reported() {
        for body in [
            "(!parts.is_empty()).then(|| parts.join(\"; \"))",
            "(!parts.is_empty()).then_some(parts.join(\"; \"))",
            "if parts.is_empty() {\n    return None;\n}\nSome(parts.join(\"; \"))",
            "if parts.is_empty() { None } else { Some(parts.join(\". \")) }",
            "if parts.len() > 0 { Some(parts.join(\"; \")) } else if a { other() } else { None }",
            "match parts.len() {\n    0 => None,\n    1 => { Some(parts.join(\"; \")) }\n    _ => Some(parts.join(\", \")),\n}",
            "match parts.len() {\n    2 => Some(parts.join(\"; \")),\n    _ => None,\n}",
            "if a {\n    return Some(parts.join(\"; \"));\n}\nNone",
            "Some(\n    parts.join(\"; \"),\n)",
            "match a {\n    true => return Some(parts.join(\"; \")),\n    false => {}\n}\nNone",
            "(!parts.is_empty()).then(|| {\n    return parts.join(\"; \");\n})",
            // A closure that is called where it is written.
            "(|| {\n    return Some(parts.join(\"; \"));\n})()",
            "return (|| Some(parts.join(\"; \")))();",
            "(move |parts: Vec<String>| {\n    if a { return None; }\n    Some(parts.join(\"; \"))\n})(parts)",
            // The `=>` of the condition is not the one of an arm with the `return`.
            "if a {\n    return is(match b {\n        true => c,\n        _ => d,\n    })\n    .then(|| parts.join(\"; \"));\n}\nNone",
        ] {
            assert_eq!(in_function("Option<String>", body), 1, "{body}");
        }
        assert_eq!(in_function("Option<String>\nwhere\n    u8: Copy,", "Some(parts.join(\"; \"))"), 1);
    }

    #[test]
    fn a_function_that_uses_the_text_itself_is_not_reported() {
        for body in [
            "let text = parts.join(\"; \");\nSome(shown(text))",
            "let text = match a {\n    true => parts.join(\"; \"),\n    false => other(),\n};\nshown(text)",
            "log(parts.join(\"; \"));\nNone",
            // The closure returns the text, and the function does not.
            "consume(|| {\n    return Some(parts.join(\"; \"));\n});\nNone",
            "consume(move |parts| {\n    if a { return Some(parts.join(\"; \")); }\n    None\n});\nNone",
            "consume((|| {\n    return Some(parts.join(\"; \"));\n})());\nNone",
            "(|| {\n    return Some(parts.join(\"; \"));\n})();\nNone",
            "lookup(&parts.join(\"; \"))",
            "return lookup(parts.join(\"; \"), a);",
            "Some(format!(\"objects left: {}\", parts.join(\"; \")))",
            "parts.join(\"; \").lines().next().map(str::to_string)",
            "let shown = |parts: &[String]| parts.join(\"; \");\nother(shown)",
        ] {
            assert_eq!(in_function("Option<String>", body), 0, "{body}");
        }
        assert_eq!(in_function("String", "parts.join(\"; \")"), 0);
    }

    #[test]
    fn only_code_of_the_engine_that_ships_is_read() {
        let src = "fn warn(out: &mut Value) {\n    out[\"warning\"] = json!(warnings.join(\"; \"));\n}\n";
        assert_eq!(hits_in(PATH, src).len(), 1);
        for path in ["crates/ui-egui/src/app/commands.rs", "crates/engine/src/cmd/fonts/tests.rs", "crates/engine-tests-files/src/cmd/fonts.rs"] {
            assert_eq!(hits_in(path, src), [], "{path}");
        }
        assert_eq!(hits_in(PATH, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
    }

    #[test]
    fn two_replies_on_one_line_are_told_apart() {
        let listed = "fn warn(a: &mut Value, b: &mut Value) {\n    a[\"warning\"] = json!(x.join(\"; \")); b[\"warning\"] = json!(y.join(\"; \"));\n    b[\"warningDetails\"] = json!(y);\n}\n";
        let src = listed.replace("    b[\"warningDetails\"] = json!(y);\n", "");
        assert_ne!(src, listed);
        let known = base_hits([PATH].into(), &|_| Some(listed.to_owned()), &Ctx::default());
        let origin = Origin { path: PATH.to_owned(), lines: (2, 2), moved: false };
        let found = hits_in(PATH, &src);
        assert_eq!(found.iter().map(|hit| (hit.line, was_reported(hit, Some(&origin), &known))).collect::<Vec<_>>(), [(2, true), (2, false)]);
        let returned = "fn warning(x: &[String]) -> Option<String> {\n    if a { return Some(x.join(\"; \")); } Some(x.join(\". \"))\n}\n";
        let columns: BTreeSet<usize> = hits_in(PATH, returned).iter().map(|hit| hit.column).collect();
        assert_eq!(columns.len(), 2);
    }

    #[test]
    fn the_hit_counts_when_the_list_is_removed_and_takes_a_reason() {
        let src = "fn warn(out: &mut Value) {\n    out[\"warning\"] = json!(warnings.join(\"; \"));\n}\n";
        let found = hits_in(PATH, src);
        assert_eq!(found.iter().map(counts_unchanged).collect::<Vec<_>>(), [true]);
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("joined-warning") && failed.contains("warningDetails"), "{failed}");
        let allowed = src.replace("    out[", "    // test-lint: allow joined-warning the texts are one sentence\n    out[");
        assert_ne!(allowed, src);
        assert_eq!(hits_in(PATH, &allowed), []);
    }
}
