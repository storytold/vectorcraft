//! The `optional-part` rule: a warning, a status or an error with a part that is empty in some cases.
//!
//! ```text
//! let of = if boards > 1 { format!(" of artboard {n}") } else { String::new() };
//! warnings.push(format!("the plot{of} is empty"));
//! ```
//!
//! A catalog translates the message with a row for `the plot{of} is empty`. A placeholder of a row never
//! matches an empty text, so without the part the message stays in English, and with it the part has no row of
//! its own. One whole message for each case gives each a row.
//!
//! The rule reads the code of `crates` and `apps` that ships. It reports a `format!` whose text has a space and
//! a letter, when
//!
//! - one of its values is an `if … else` or a `match` that gives an empty text in one case, or a text that
//!   starts with a space, `:`, `;` or `,`; a made text with `unwrap_or_default()`, `unwrap_or("")` or
//!   `map_or(String::new(), …)`; or a `String::new()` that only an `if` adds to;
//! - and the text becomes a message: it goes into an error, a status or a list of warnings, or into a local, a
//!   field or the result of a function whose name says so ([`NAMES`]).
//!
//! The rule follows a value through locals and, in the same file, through functions. It leaves out a
//! placeholder between quotes, which also matches an empty text, and one with `?`. In `crates` it also leaves out
//! the singular and the plural of a word, such as `""` and `"s"`, which `spliced-plural` reports there. It does
//! not find a value from a tuple, a field or a method, a text that `write!` or `push_str` adds to a message, a
//! message that goes through a local with another name, or one that goes directly to a function the rule does not
//! recognize as taking a message.

use super::flow::{
    Callable, KEYWORDS, Source, Span, arguments, braced_start, callables, called, plain_let, receiver, source, unborrowed, value_of, whole_call,
};
use super::joined_warning::value_end;
use super::loops::{is_word, shipped};
use super::name_scopes;
use super::spliced_plural::{self, choice_spans, if_blocks, match_values, named_value};
use super::{
    File, Hit, Rule, calls_at, contains, enclosing_open, find, is_assignment, is_ident, literals_in, matching, name_at, norm, skip_ws, split_args,
    words,
};

/// What the name of a local, a field, a list or a function has when it holds a message.
const NAMES: [&str; 9] = ["error", "message", "msg", "note", "notice", "reason", "refus", "status", "warn"];

/// How an empty text is written.
const EMPTY: [&str; 6] = ["\"\"", "\"\".into()", "\"\".to_owned()", "\"\".to_string()", "String::new()", "String::default()"];

/// The functions that give an empty text, as they are passed by name.
const MAKES_EMPTY: [&str; 2] = ["String::new", "String::default"];

/// The calls that give the text on: the message is what is made of their result.
const GIVES_ON: [&str; 15] = [
    "Box::new",
    "Cow::Owned",
    "Cow::from",
    "Ok",
    "Some",
    "String::from",
    "and_then",
    "json!",
    "map",
    "map_or",
    "map_or_else",
    "then",
    "then_some",
    "unwrap_or_else",
    "vec!",
];

/// The calls whose text is a message.
const TAKES_MESSAGE: [&str; 28] = [
    "Err",
    "anyhow!",
    "bad",
    "bail!",
    "confirm_tell",
    "ended_with_error",
    "fail",
    "map_err",
    "notice",
    "ok_or",
    "ok_or_else",
    "pause_notice",
    "prints_not_sent",
    "refuse_location",
    "set_command_error",
    "set_command_warning",
    "set_status",
    "show_printed",
    "show_warnings",
    "show_with_kept_notes",
    "show_with_notes",
    "status",
    "status_first",
    "status_with_command_warnings",
    "status_with_warnings",
    "stop_after_meshes",
    "tell",
    "warn",
];

/// The methods that put a text into a list or a map.
const ADDS: [&str; 4] = ["extend", "get_or_insert", "insert", "push"];

/// How many steps a value is followed: a local takes one, and a call another.
const STEPS: usize = 4;

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let can_be_empty = ["String::new", "String::default", "\"\"", "unwrap_or_default", "else", "match"];
    if !["crates/", "apps/"].iter().any(|folder| file.path.starts_with(folder))
        || !contains(&file.m, b"format")
        || !can_be_empty.iter().any(|text| contains(file.src, text.as_bytes()))
    {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let options = options(file, &m);
    if options.is_empty() {
        return vec![];
    }
    let code = Code { file, m: &m, all: callables(&m), options };
    calls_at(&m, 0, m.len()).into_iter().filter(|(_, name, _)| name == "format!").filter_map(|(at, ..)| code.hit(at)).collect()
}

/// The code that ships, with what the rule looks up in it.
struct Code<'a> {
    file: &'a File<'a>,
    m: &'a [u8],
    all: Vec<Callable>,
    /// The values that are empty or start with a separator in some cases.
    options: Vec<Span>,
}

impl Code<'_> {
    /// The hit for the `format!` at `at`, when one of its values is an option and its text is a message.
    fn hit(&self, at: usize) -> Option<Hit> {
        let (file, m) = (self.file, self.m);
        let open = skip_ws(m, skip_ws(m, at + "format".len()) + 1);
        let close = matching(m, open)?;
        let found = self.optional(split_args(m, open + 1, close))?;
        if !self.is_message(at) {
            return None;
        }
        let (from, to) = self.options[found];
        let note = format!("a part of the message is empty or starts with a separator in some cases (line {})", file.lines.of(from));
        let mut hit = file.hit(at, Rule::OptionalPart, "", note);
        hit.last = file.lines.of(close);
        hit.gates.extend(file.lines.of(from)..=file.lines.of(to));
        Some(hit)
    }

    /// The first option among the values that the arguments of a `format!` put into its text.
    fn optional(&self, args: Vec<Span>) -> Option<usize> {
        let (&template, values) = args.split_first()?;
        let text = literals_in(self.file.src, self.m, template.0, template.1).concat();
        let text = String::from_utf8_lossy(&text);
        let (is_sentence, holes) = holes(&text);
        if !is_sentence {
            return None;
        }
        let values: Vec<(Option<&[u8]>, Span)> = values.iter().map(|&value| named_value(self.m, value)).collect();
        let value = |hole: &str| match hole.parse::<usize>() {
            Ok(place) => values.get(place).map(|&(_, value)| value),
            Err(_) => values.iter().find(|(name, _)| *name == Some(hole.as_bytes())).map(|&(_, value)| value),
        };
        holes.iter().find_map(|hole| match value(hole) {
            Some(value) => self.option_of(value, STEPS),
            None => self.option_behind(hole, template.0, STEPS),
        })
    }

    /// The option that the expression gives.
    fn option_of(&self, span: Span, steps: usize) -> Option<usize> {
        let (from, to) = unborrowed(self.m, span);
        if let Some(own) = self.options.iter().position(|&option| option == (from, to)) {
            return Some(own);
        }
        let steps = steps.checked_sub(1)?;
        if name_at(self.m, from) == (from, to) {
            let name = std::str::from_utf8(&self.m[from..to]).ok().filter(|name| !KEYWORDS.contains(name))?;
            return self.option_behind(name, from, steps);
        }
        let (at, name) = whole_call(self.m, (from, to))?;
        let runs = called(self.file, &self.all, &name, at);
        runs.into_iter().filter_map(|own| result_of(self.m, &self.all[own])).find_map(|value| self.option_of(value, steps))
    }

    /// The option that the local `name` holds at `at`.
    fn option_behind(&self, name: &str, at: usize, steps: usize) -> Option<usize> {
        let steps = steps.checked_sub(1)?;
        let Some(Source::Let(value)) = source(self.m, &self.all, name, at) else { return None };
        self.option_of(value, steps)
    }

    /// Whether the text of the `format!` at `at` becomes a message.
    fn is_message(&self, mut at: usize) -> bool {
        while let Some(open) = enclosing_open(self.m, at) {
            let next = match self.m[open] {
                b'(' => self.through_call(open),
                b'[' => Goes::On(open),
                _ => self.through_block(open, at),
            };
            match next {
                Goes::On(outer) => at = outer,
                Goes::Message(is_message) => return is_message,
            }
        }
        false
    }

    /// Where a text among the arguments of the call at `open` goes.
    fn through_call(&self, open: usize) -> Goes {
        let m = self.m;
        let head = m[..open].trim_ascii_end();
        let end = head.strip_suffix(b"!").unwrap_or(head).trim_ascii_end().len();
        let start = m[..end].iter().rposition(|&c| !is_ident(c) && c != b':').map_or(0, |before| before + 1);
        if start == end {
            return Goes::On(open);
        }
        let path = String::from_utf8_lossy(&m[start..head.len()]);
        let name = path.rsplit("::").next().unwrap_or_default();
        let of = m[..start].trim_ascii_end().ends_with(b".").then(|| receiver(m, start));
        if name == "announce" {
            // UI announcements take three arguments. Recovery-store announcements take a lock key as a method.
            return Goes::Message(of.is_none() && matching(m, open).is_some_and(|close| split_args(m, open + 1, close).len() == 3));
        }
        // `EngineError::Other(…)`, `Note::loss(…)`
        if TAKES_MESSAGE.contains(&name) || path.contains("Error::") || path.starts_with("Note::") {
            return Goes::Message(true);
        }
        if let Some(list) = of.filter(|_| ADDS.contains(&name)) {
            let list = norm(&m[list.0..list.1]);
            let key = arguments(m, start).first().map(|&key| self.file.src_norm(key)).filter(|key| name == "insert" && key.starts_with('"'));
            return Goes::Message(names_message(list.rsplit('.').next().unwrap_or_default()) || key.is_some_and(|key| names_message(&key)));
        }
        if GIVES_ON.contains(&name) || GIVES_ON.contains(&path.as_ref()) { Goes::On(of.map_or(start, |list| list.0)) } else { Goes::Message(false) }
    }

    /// Where the text of the expression at `at` goes, which is directly in the braces at `open`.
    fn through_block(&self, open: usize, at: usize) -> Goes {
        let m = self.m;
        let head = m[open + 1..at].trim_ascii_end();
        let begin = open + 1 + head.iter().rposition(|c| b";{}".contains(c)).map_or(0, |end| end + 1);
        let first = skip_ws(m, begin);
        if is_word(m, first, b"let") {
            return Goes::Message(plain_let(m, first).is_some_and(|(name, _)| names_message(&name)));
        }
        if head.ends_with(b"=>") {
            return Goes::On(braced_start(m, open));
        }
        // The name of a field, or the key of a `json!` object.
        if head.ends_with(b":") && !head.ends_with(b"::") {
            let from = open + 1 + head.iter().rposition(|c| b",;{}".contains(c)).map_or(0, |end| end + 1);
            return Goes::Message(names_message(&self.file.src_norm((from, open + head.len()))));
        }
        let function = || self.all.iter().filter(|own| own.body.0 <= open && at <= own.body.1).max_by_key(|own| own.body.0);
        let in_result = || Goes::Message(function().is_some_and(|own| names_message(&own.name)));
        if is_word(m, first, b"return") {
            return in_result();
        }
        let equals = open + head.len();
        if first < equals && is_assignment(m, equals) {
            let target = self.file.src_norm((first, equals));
            return Goes::Message(names_message(target.rsplit('.').next().unwrap_or_default()));
        }
        // The last value of the block.
        if first < at || m.get(value_end(m, at)) != Some(&b'}') {
            return Goes::Message(false);
        }
        if function().is_some_and(|own| own.body.0 == open) {
            return in_result();
        }
        // The body of a closure is an argument of the call around it, or the value of a `let`.
        Goes::On(if m[..open].trim_ascii_end().ends_with(b"|") { open } else { braced_start(m, open) })
    }
}

/// What becomes of a text.
enum Goes {
    /// It is the value, or a part of the value, of the expression that starts here.
    On(usize),
    /// It ends here, in a message or in something else.
    Message(bool),
}

/// Whether a local, a field or a function of this name holds a message.
fn names_message(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.trim_matches('"') == "why" || NAMES.iter().any(|word| name.contains(word))
}

/// The last value of a function or a closure, when it is one expression or a name after other statements.
fn result_of(m: &[u8], callable: &Callable) -> Option<Span> {
    value_of(m, callable).or_else(|| {
        let (open, close) = callable.body;
        let body = m[open..close].trim_ascii_end();
        let to = open + body.len();
        let from = to - body.iter().rev().take_while(|&&c| is_ident(c)).count();
        (from < to && matches!(m[..from].trim_ascii_end().last(), Some(b';' | b'}'))).then_some((from, to))
    })
}

/// Whether the format text has a space and a letter outside its placeholders, and the placeholders that a
/// catalog row cannot match with an empty text: the name or the place of each.
fn holes(text: &str) -> (bool, Vec<String>) {
    let (mut words, mut found, mut unnamed) = (String::new(), vec![], 0);
    let mut rest = text;
    while let Some(at) = rest.find(['{', '}']) {
        words.push_str(&rest[..at]);
        rest = &rest[at..];
        if let Some(after) = rest.strip_prefix("{{").or_else(|| rest.strip_prefix("}}")) {
            words.push('{');
            rest = after;
            continue;
        }
        let Some((hole, after)) = rest[1..].split_once('}') else { break };
        let (name, format) = hole.split_once(':').unwrap_or((hole, ""));
        let name = if name.trim().is_empty() {
            unnamed += 1;
            (unnamed - 1).to_string()
        } else {
            name.trim().to_owned()
        };
        // The quotes of a text that is written between quotes have a `\` before them.
        let after_hole = after.trim_start_matches('\\').chars().next();
        let quoted = words.chars().last().is_some_and(|quote| "'\"`".contains(quote) && after_hole == Some(quote));
        if !quoted && !format.contains('?') {
            found.push(name);
        }
        // Not a quote, so that the next placeholder is not taken for a quoted one.
        words.push('\u{fffc}');
        rest = after;
    }
    words.push_str(rest);
    (words.contains(' ') && words.contains(char::is_alphabetic), found)
}

/// Every value in the code that is empty or starts with a separator in some cases.
fn options(file: &File, m: &[u8]) -> Vec<Span> {
    let binders = name_scopes::binders(m);
    let ifs = words(m, b"else", 0, m.len()).into_iter().filter_map(|at| if_blocks(m, at));
    let matches = words(m, b"match", 0, m.len()).into_iter().filter_map(|at| match_values(m, binders.arms(), at));
    let choices = ifs.chain(matches).filter(|(_, values)| has_option(file, values)).map(|(span, _)| span);
    let made = calls_at(m, 0, m.len()).into_iter().filter(|(_, _, method)| *method).filter_map(|(at, name, _)| made_or_empty(file, m, at, &name));
    let added = words(m, b"let", 0, m.len()).into_iter().filter_map(|at| added_to(file, m, at));
    // `spliced-plural` reports these in the files that it reads.
    let plural = if spliced_plural::reads(file.path) { choice_spans(file.src, m) } else { vec![] };
    choices.chain(made).chain(added).filter(|span| !plural.contains(span)).collect()
}

/// Whether one of the `values` is empty and another is not, or one starts with a separator.
fn has_option(file: &File, values: &[Span]) -> bool {
    let values: Vec<String> = values.iter().map(|&value| written(file, value)).collect();
    let is_empty = |value: &String| EMPTY.contains(&value.as_str());
    let is_joined = |value: &String| made_text(value).is_some_and(|text| text.starts_with([' ', ':', ';', ',']));
    (values.iter().any(is_empty) && !values.iter().all(is_empty)) || values.iter().any(is_joined)
}

/// The code of a value, without the space and the comments in it, the braces around it and the comma after it.
fn written(file: &File, value: Span) -> String {
    let code = file.src_norm(value);
    let code = code.trim_end_matches(',');
    let inner = code.strip_prefix('{').and_then(|code| code.strip_suffix('}')).unwrap_or(code);
    inner.to_owned()
}

/// What follows the first quote of a value that is a literal or a `format!`.
fn made_text(value: &str) -> Option<&str> {
    value.strip_prefix("format!(").unwrap_or(value).strip_prefix('"')
}

/// The whole expression when the method `name` at `at` gives an empty text in place of a missing one.
fn made_or_empty(file: &File, m: &[u8], at: usize, name: &str) -> Option<Span> {
    let args = arguments(m, at);
    let empty = |value: Span| {
        let code = written(file, value);
        MAKES_EMPTY.contains(&code.as_str()) || EMPTY.contains(&code.strip_prefix("||").unwrap_or(&code))
    };
    // The value of a closure, or the value itself.
    let makes_text = |value: Span| {
        let code = written(file, value);
        let code = code.strip_prefix("move").unwrap_or(&code);
        let body = code.strip_prefix('|').and_then(|rest| rest.split_once('|')).map_or(code, |(_, body)| body);
        made_text(body.strip_prefix('{').unwrap_or(body)).is_some()
    };
    let own = receiver(m, at);
    let made_before = || {
        let maps = |name: &str| matches!(name, "and_then" | "map" | "then" | "then_some");
        let calls = calls_at(m, own.0, own.1);
        calls.into_iter().any(|(at, name, method)| method && maps(&name) && arguments(m, at).first().is_some_and(|&value| makes_text(value)))
    };
    let is_option = match (name, &args[..]) {
        ("unwrap_or_default", []) => made_before(),
        ("unwrap_or" | "unwrap_or_else", &[other]) => empty(other) && made_before(),
        ("map_or" | "map_or_else", &[other, some]) => empty(other) && makes_text(some),
        _ => false,
    };
    let close = matching(m, find(m, b"(", at)?).filter(|_| is_option)?;
    Some((own.0, close + 1))
}

/// The `String::new()` of the `let` at `at`, when the code after it adds text only in an `if` without `else`.
fn added_to(file: &File, m: &[u8], at: usize) -> Option<Span> {
    let (name, value) = plain_let(m, at).filter(|_| is_word(m, skip_ws(m, at + "let".len()), b"mut"))?;
    let value = unborrowed(m, value);
    if !EMPTY.contains(&written(file, value).as_str()) {
        return None;
    }
    let around = enclosing_open(m, at)?;
    let adds = |&own: &usize| {
        let next = skip_ws(m, own + name.len());
        let head = m[..own].trim_ascii_end();
        let head = head.strip_suffix(b"&mut").unwrap_or(head).trim_ascii_end();
        [&b".push("[..], b".push_str("].iter().any(|call| m[next..].starts_with(call))
            || [&b"write!("[..], b"writeln!("].iter().any(|call| head.ends_with(call))
    };
    let places: Vec<usize> = words(m, name.as_bytes(), value.1, matching(m, around)?).into_iter().filter(adds).collect();
    let in_if = |&own: &usize| {
        let block = std::iter::successors(enclosing_open(m, own), |&open| enclosing_open(m, open)).find(|&open| m[open] == b'{');
        block.is_some_and(|open| {
            let close = matching(m, open).map_or(m.len(), |close| close + 1);
            let start = braced_start(m, open);
            enclosing_open(m, open) == Some(around) && is_word(m, start, b"if") && !is_word(m, skip_ws(m, close), b"else") && !is_else(m, open)
        })
    };
    (!places.is_empty() && places.iter().all(in_if)).then_some(value)
}

/// Whether the block at `open` belongs to an `else`.
fn is_else(m: &[u8], open: usize) -> bool {
    let begin = m[..open].iter().rposition(|c| b";{}".contains(c)).map_or(0, |end| end + 1);
    is_word(m, skip_ws(m, begin), b"else")
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, Hit, counts_unchanged, finish, lint_file, touches};

    const PATH: &str = "crates/engine/src/cmd/plot.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "optional-part").collect()
    }

    /// The lines of the hits in a function with this body, whose first line is 1.
    fn lines(body: &str) -> Vec<usize> {
        let src = format!("fn plot(n: usize, list: Option<String>, warnings: &mut Vec<String>) -> Result<(), String> {{\n{body}\n}}\n");
        hits_in(PATH, &src).into_iter().map(|h| h.line - 1).collect()
    }

    /// A value that is empty or only a part of a sentence in some cases.
    #[test]
    fn a_part_that_is_empty_in_some_cases_is_reported() {
        for value in [
            r#"if n > 1 { format!(" of artboard {n}") } else { String::new() }"#,
            r#"if n > 1 { " of two" } else { "" }"#,
            r#"if n > 2 { " of many".to_string() } else if n > 1 { " of two".to_string() } else { "".to_string() }"#,
            r#"match n { 0 => String::new(), 1 => name(n), _ => other(n) }"#,
            r#"match &list { Some(list) => format!(": {list}"), None => "".into() }"#,
            r#"match &list { Some(list) => format!(": {list}"), None => " as a whole".into() }"#,
            r#"list.map(|list| format!("; {list}")).unwrap_or_default()"#,
            r#"list.map(|list| format!("; {list}")).unwrap_or(String::new())"#,
            r#"list.as_ref().map(|list| { format!("; {list}") }).unwrap_or_else(String::new)"#,
            r#"(n > 1).then(|| format!("; {n}")).unwrap_or_else(|| String::new())"#,
            r#"(n > 1).then_some("; cut").unwrap_or("")"#,
            r#"list.map_or(String::new(), |list| format!("; {list}"))"#,
            r#"list.map_or_else(String::new, |list| format!("; {list}"))"#,
        ] {
            assert_eq!(lines(&format!("let of = {value};\nwarnings.push(format!(\"the plot{{of}} is empty\"));")), [2], "{value}");
            assert_eq!(lines(&format!("warnings.push(format!(\"the plot{{}} is empty\", {value}));")), [1], "{value}");
        }
        for body in [
            "let mut of = String::new();\nif n > 1 { of.push_str(\" of two\"); }\nif n > 2 { write!(of, \"; {n}\").unwrap(); }\nwarnings.push(format!(\"the plot{of} is empty\"));",
            "let of = || if n > 1 { \" of two\" } else { \"\" };\nlet name = 1;\nlog(name);\nwarnings.push(format!(\"the plot{} is empty\", of()));",
            "let of = if n > 1 { \" of two\" } else { \"\" };\n\n\nwarnings.push(format!(\"the plot{part} is empty\", part = &of));",
        ] {
            assert_eq!(lines(body), [4], "{body}");
        }
    }

    /// Each way a text becomes a message.
    #[test]
    fn the_text_of_a_message_is_found_where_it_goes() {
        let message = "format!(\"the plot{of} is empty\")";
        for (code, count) in [
            ("return Err(TEXT);", 1),
            ("return Err(EngineError::Other(TEXT));", 1),
            ("return Result::Err(Box::new(crate::Error::from(TEXT)));", 1),
            ("let run = |n: usize| {\n    warnings.push(TEXT);\n};", 1),
            ("list.ok_or_else(|| TEXT)?;", 1),
            ("list.ok_or_else(|| {\n    log(n);\n    TEXT\n})?;", 1),
            ("run(n).map_err(|e| TEXT)?;", 1),
            ("self.status = TEXT;", 1),
            ("app.set_status(TEXT);", 1),
            ("app.show_warnings(&[TEXT]);", 1),
            ("app.status_with_command_warnings(&[&first, &TEXT]);", 1),
            ("self.fail(key, TEXT);", 1),
            ("io::show_with_notes(app, TEXT, notes);", 1),
            ("out.warnings.push(TEXT);", 1),
            ("warnings.extend(list.map(|list| TEXT));", 1),
            ("warnings.push(if n > 3 { TEXT } else { other() });", 1),
            ("warnings.push(match n { 3 => TEXT, _ => other() });", 1),
            ("let message = TEXT;", 1),
            ("let why = match n {\n    3 => TEXT,\n    _ => other(),\n};", 1),
            ("let out = json!({\"id\": n, \"warning\": TEXT});", 1),
            ("out.insert(\"warning\".into(), TEXT.into());", 1),
            ("let out = Reply { id: n, note: TEXT };", 1),
            // Other texts: of a file, of the log, of a label.
            ("out.push_str(&TEXT);", 0),
            ("log::info!(\"{}\", TEXT);", 0),
            ("let label = TEXT;", 0),
            ("lines.push(TEXT);", 0),
            ("out.insert(\"label\".into(), TEXT.into());", 0),
            ("let out = json!({\"id\": n, \"label\": TEXT});", 0),
            ("self.label = TEXT;", 0),
            ("if message == TEXT { log(n); }", 0),
        ] {
            let body = format!("let of = if n > 1 {{ \" of two\" }} else {{ \"\" }};\n{}", code.replace("TEXT", message));
            assert_eq!(lines(&body).len(), count, "{code}");
        }
    }

    #[test]
    fn announce_reports_ui_messages_and_ignores_recovery_keys() {
        let body = r#"let suffix = if n > 1 { " shared" } else { "" };
store.announce(&format!("recovery area{suffix}"));
RecoveryStore::announce(store, &format!("recovery area{suffix}"));
announce(ctx, format!("recovery area{suffix}"), Politeness::Polite);
access::announce(ctx, format!("recovery area{suffix}"), Politeness::Polite);
announce(app, &format!("recovery area{suffix}"), None);"#;
        assert_eq!(lines(body), [4, 5, 6]);
    }

    /// The name of a function tells that it gives a message, and its parts can come from other functions.
    #[test]
    fn a_function_that_gives_a_message_is_read() {
        let src = r#"fn limits(cut: bool, skipped: usize) -> String {
    let mut text = String::new();
    if cut {
        text.push_str("; the limit was reached");
    }
    if skipped > 0 {
        text.push_str(&format!("; skipped: {skipped}"));
    }
    text
}
fn left_out_warning(cut: bool, n: usize) -> Option<String> {
    let limit = limits(cut, n);
    if n == 0 {
        return None;
    }
    Some(format!("{n} shapes are left out{limit}"))
}
fn label(cut: bool, n: usize) -> String {
    format!("{n} shapes{}", limits(cut, n))
}
"#;
        let found = hits_in(PATH, src);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [16]);
        assert!(found[0].note.ends_with("(line 2)"), "{}", found[0].note);
        // A part that becomes empty on another line counts as a change to the message.
        assert!(touches(&found[0], Some(&[2].into())) && !touches(&found[0], Some(&[12].into())));
    }

    /// A function that calls itself ends the search, and another function of the name is not taken for it.
    #[test]
    fn a_part_that_leads_back_to_itself_or_to_another_function_is_not_reported() {
        let note = |more: &str| format!("fn note(n: usize) -> String {{\n    format!(\"the plot{{}} is empty\", part(n))\n}}\n{more}");
        let part = "fn part(n: usize) -> &'static str {\n    if n > 1 { \" of two\" } else { \"\" }\n}\n";
        assert_eq!(hits_in(PATH, &note(part)).len(), 1);
        assert_eq!(hits_in(PATH, &note("fn part(n: usize) -> String {\n    part(n)\n}\n")), []);
        assert_eq!(hits_in(PATH, &note(&format!("impl Plot {{\n{part}}}\nuse other::part;\n"))), []);
    }

    #[test]
    fn whole_messages_and_parts_that_are_never_empty_are_not_reported() {
        for body in [
            r#"warnings.push(if n > 1 { format!("the plot of artboard {n} is empty") } else { "the plot is empty".to_string() });"#,
            r#"let kind = if n > 1 { "page" } else { "artboard" }; warnings.push(format!("the {kind} is empty"));"#,
            r#"let name = list.unwrap_or_default(); warnings.push(format!("the plot of {name} is empty"));"#,
            r#"let name = list.as_ref().map(|list| list.name("x")).unwrap_or_default(); warnings.push(format!("the plot of {name} is empty"));"#,
            // A row also matches an empty text between quotes.
            r#"let name = if n > 1 { "two" } else { "" }; warnings.push(format!("the plot `{name}` is empty"));"#,
            r#"let name = if n > 1 { "two" } else { "" }; warnings.push(format!("the plot \"{name}\" is empty"));"#,
            r#"let name = if n > 1 { "two" } else { "" }; warnings.push(format!("the plot {name:?} is empty"));"#,
            r#"let of = if n > 1 { " two" } else { "" }; log(of); warnings.push(format!("the plot {{of}} is empty: {n}"));"#,
            // No words of its own.
            r#"let of = if n > 1 { ": two" } else { "" }; warnings.push(format!("{n}{of}"));"#,
            // `spliced-plural` reports it.
            r#"let s = if n == 1 { "" } else { "s" }; warnings.push(format!("{n} page{s} left out"));"#,
            // Text is added in each case, or for each entry.
            "let mut of = String::new();\nof.push_str(\"all\");\nif n > 1 { of.push_str(\" of two\"); }\nwarnings.push(format!(\"the plot {of} is empty\"));",
            "let mut of = String::new();\nif n > 1 { of.push_str(\"two\"); } else { of.push_str(\"one\"); }\nwarnings.push(format!(\"the plot {of} is empty\"));",
            "let mut of = String::new();\nfor i in 0..n { of.push_str(\"two\"); }\nwarnings.push(format!(\"the plot {of} is empty\"));",
            // Another local of the name.
            r#"let of = if n > 1 { " of two" } else { "" }; log(of); let of = "all"; warnings.push(format!("the plot {of} is empty"));"#,
        ] {
            assert_eq!(lines(body), Vec::<usize>::new(), "{body}");
        }
    }

    /// The `spliced-plural` rule reads `crates` only, so a plural ending in an app is reported here.
    #[test]
    fn a_plural_ending_is_reported_by_one_rule_in_crates_and_in_apps() {
        for forms in [r#"if n == 1 { "" } else { "s" }"#, r#"if n == 1 { " was" } else { "s were" }"#, r#"match n { 1 => "", _ => "s" }"#] {
            let src = format!("fn note(n: usize) -> String {{\n    format!(\"{{n}} page{{}} left out\", {forms})\n}}\n");
            for (path, rule) in [(PATH, "spliced-plural"), ("apps/vectorcraft/src/printing.rs", "optional-part")] {
                let found = lint_file(path, &src, &Ctx::default());
                let found: Vec<_> =
                    found.iter().map(|h| (h.rule.id(), h.line)).filter(|(id, _)| ["optional-part", "spliced-plural"].contains(id)).collect();
                assert_eq!(found, [(rule, 2)], "{path}: {forms}");
            }
        }
    }

    #[test]
    fn only_code_that_ships_is_read_and_a_reason_keeps_the_text() {
        let src = "fn note(n: usize) -> String {\n    let of = if n > 1 { \" of two\" } else { \"\" };\n    format!(\"the plot{of} is empty\")\n}\n";
        let found = hits_in(PATH, src);
        assert_eq!(found.iter().map(|h| (h.line, counts_unchanged(h))).collect::<Vec<_>>(), [(3, true)]);
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("[optional-part]") && failed.contains("one whole message for each case"), "{failed}");
        assert_eq!(hits_in("apps/vectorcraft/src/printing.rs", src).len(), 1);
        for path in ["xtask/src/plot.rs", "crates/engine/src/cmd/plot/tests.rs", "crates/engine/examples/plot.rs"] {
            assert_eq!(hits_in(path, src), [], "{path}");
        }
        assert_eq!(hits_in(PATH, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
        let allowed = src.replace("    format!", "    // test-lint: allow optional-part the text is only in the log\n    format!");
        assert_ne!(allowed, src);
        assert_eq!(hits_in(PATH, &allowed), []);
    }
}
