//! The commands that the engine's source declares, each with its id, its params text and the code that
//! runs it.
//!
//! A command is a `cmd!(…)`, or a call of a function of the file that gives a `CommandSpec` and has
//! parameters named `id`, `params` and `run`, as `spec(…)` of `cmd/textstyles.rs`. Such a call can also
//! stand in a `macro_rules!` of the file: each use of the macro declares its commands with the values it
//! gives. An id and a text are string literals, constants of the file, or a `concat!` of these. A
//! declaration with another id or text is left out. [`ids`] needs only the id.

use std::collections::{HashMap, HashSet};

use super::command_reads::is_attribute;
use super::flow::{Span, arguments, callables, unborrowed};
use super::moved_code::attribute_end;
use super::{
    Lines, calls_at, cfg_requires_test, contains, in_regions, is_ident, item_at, macro_args, mask, matching, skip_ws, split_args, statement_end,
    test_regions, tests_in, unescape, words,
};

/// How many constants and `concat!`s a text is followed through.
const STEPS: usize = 8;

/// Code that declares commands: a file, or what one use of a macro of the file stands for.
pub(super) struct Code {
    pub(super) path: String,
    /// The line of the use of the macro.
    pub(super) used_at: Option<usize>,
    pub(super) src: String,
    pub(super) m: Vec<u8>,
    /// Its test code. What a use of a macro in test code stands for is all test code.
    pub(super) tests: Vec<Span>,
    /// The bodies of its macros that declare commands and that only its test code uses.
    for_tests: Vec<Span>,
}

impl Code {
    /// The code `src` of the file `path`.
    pub(super) fn of_file(path: &str, src: &str) -> Code {
        let m = mask(src);
        let mut tests = test_regions(path, &m, &tests_in(&m));
        tests.extend(words(&m, b"cfg", 0, m.len()).into_iter().filter_map(|at| test_part(&m, at)));
        Code { path: path.to_owned(), used_at: None, src: src.to_owned(), m, tests, for_tests: vec![] }
    }

    /// Whether `at` is in test code.
    pub(super) fn is_test(&self, at: usize) -> bool {
        in_regions(&self.tests, at)
    }

    /// Whether a command that is declared at `at` can be in a build that ships.
    pub(super) fn ships(&self, at: usize) -> bool {
        !self.is_test(at) && !in_regions(&self.for_tests, at)
    }
}

/// The item, the statement or the element of a list that the attribute `#[cfg(test)]` with its `cfg` at `at` is for, up to
/// its `;`, its `,` or the end of its block. [`test_regions`] has only the ones with a block.
fn test_part(m: &[u8], at: usize) -> Option<Span> {
    let open = skip_ws(m, at + "cfg".len());
    (m.get(open) == Some(&b'(') && is_attribute(m, open)).then_some(())?;
    let close = matching(m, open).filter(|&close| cfg_requires_test(&m[open + 1..close]))?;
    let mut end = skip_ws(m, skip_ws(m, close + 1) + 1);
    while let Some(close) = attribute_end(m, end) {
        end = skip_ws(m, close + 1);
    }
    // The type of a `let` can have commas.
    if m.get(end..)?.strip_prefix(b"let").is_some_and(|rest| rest.first().is_some_and(u8::is_ascii_whitespace)) {
        return Some((at, statement_end(m, end)));
    }
    while let Some(&c) = m.get(end) {
        match c {
            b'{' => return matching(m, end).map(|close| (at, close)),
            b'(' | b'[' => end = matching(m, end)? + 1,
            b';' | b',' | b')' | b']' | b'}' => return Some((at, end - 1)),
            _ => end += 1,
        }
    }
    None
}

pub(super) struct Spec {
    pub(super) id: String,
    pub(super) text: String,
    /// The index of its [`Code`].
    pub(super) code: usize,
    /// What runs it: a function by its path, or a closure.
    pub(super) run: Span,
    /// Where its id is in the code.
    pub(super) at: usize,
    /// Whether it only answers: undo and scripts do not record it.
    pub(super) query: bool,
    /// Whether it has a default shortcut.
    pub(super) shortcut: bool,
}

/// Where a function that gives a `CommandSpec` takes the id, the text and what runs the command, and
/// whether undo and scripts record it. Such a command has no default shortcut.
struct Maker {
    name: String,
    id: usize,
    params: usize,
    run: usize,
    journal: Option<usize>,
}

/// A macro with one rule, whose pattern is a list of `$name:kind` and `label: $name:kind`.
struct Macro {
    name: String,
    /// The label and the name of each part.
    parts: Vec<(String, String)>,
    /// The text between the braces of what it stands for.
    body: Span,
}

/// A command as its declaration writes it.
pub(super) struct Declared {
    pub(super) id: String,
    /// `None` when the text cannot be read.
    pub(super) text: Option<String>,
    run: Span,
    /// Where its id is in the code.
    pub(super) at: usize,
    query: bool,
    shortcut: bool,
}

/// Whether the file can declare commands of the engine.
pub(super) fn declares(path: &str) -> bool {
    path.starts_with("crates/engine/src/") && !super::is_test_file(path)
}

/// The commands that `files` declare, and the code that declares them.
pub(super) fn specs(files: &[(String, String)]) -> (Vec<Code>, Vec<Spec>) {
    let (codes, found) = declared_in(files);
    let spec = |(code, declared): (usize, Declared)| {
        let Declared { id, text, run, at, query, shortcut } = declared;
        Some(Spec { id, text: text?, code, run, at, query, shortcut })
    };
    (codes, found.into_iter().filter_map(spec).collect())
}

/// The ids of the commands that `files` declare, with the ones whose text cannot be read.
pub(super) fn ids(files: &[(String, String)]) -> HashSet<String> {
    declared_in(files).1.into_iter().map(|(_, declared)| declared.id).collect()
}

/// The code that declares commands, and each command with the index of its code.
pub(super) fn declared_in(files: &[(String, String)]) -> (Vec<Code>, Vec<(usize, Declared)>) {
    let (mut codes, mut found) = (vec![], vec![]);
    for (path, src) in files {
        if !declares(path) || !(src.contains("cmd!") || src.contains("-> CommandSpec")) {
            continue;
        }
        let mut file = Code::of_file(path, src);
        let makers = if contains(&file.m, b"-> CommandSpec") { makers(&file.m) } else { vec![] };
        let consts = constants(src, &file.m);
        // A module below the macro can use it in a file of its own.
        let elsewhere = |name: &str| {
            files.iter().filter(|(other, src)| other != path && src.contains(name)).any(|(other, src)| {
                let other = Code::of_file(other, src);
                calls_at(&other.m, 0, other.m.len()).iter().any(|&(at, call, _)| call.strip_suffix('!') == Some(name) && !other.is_test(at))
            })
        };
        let (uses, for_tests) = if makers.is_empty() { (vec![], vec![]) } else { uses(&file, &makers, &elsewhere) };
        file.for_tests = for_tests;
        for code in std::iter::once(file).chain(uses) {
            found.extend(in_code(&code, &makers, &consts).into_iter().map(|declared| (codes.len(), declared)));
            codes.push(code);
        }
    }
    (codes, found)
}

/// What each use of a macro of `file` that declares commands stands for, and the bodies of the macros that only test code
/// of the file uses. `elsewhere` tells whether code that ships uses a macro of a name in another file.
fn uses(file: &Code, makers: &[Maker], elsewhere: &dyn Fn(&str) -> bool) -> (Vec<Code>, Vec<Span>) {
    let (src, m) = (file.src.as_str(), file.m.as_slice());
    let (lines, calls) = (Lines::new(src), calls_at(m, 0, m.len()));
    let (mut found, mut for_tests) = (vec![], vec![]);
    for made in macros(src, m).into_iter().filter(|made| declared(&m[made.body.0..made.body.1], makers)) {
        let used = calls.iter().filter(|(_, name, _)| name.strip_suffix('!') == Some(made.name.as_str()));
        let used: Vec<usize> = used.map(|&(at, ..)| at).collect();
        if !used.is_empty() && used.iter().all(|&at| file.is_test(at)) && !elsewhere(&made.name) {
            for_tests.push(made.body);
        }
        for at in used {
            let Some(expanded) = expand(src, m, &made, at) else { continue };
            let mut code = Code::of_file(&file.path, &expanded);
            code.used_at = Some(lines.of(at));
            if file.is_test(at) {
                code.tests = vec![(0, code.m.len())];
            }
            found.push(code);
        }
    }
    (found, for_tests)
}

/// The commands that `code` declares, less the ones whose id cannot be read.
fn in_code(code: &Code, makers: &[Maker], consts: &HashMap<String, String>) -> Vec<Declared> {
    let (src, m) = (code.src.as_str(), &code.m);
    let mut found = vec![];
    for (at, name, method) in calls_at(m, 0, m.len()) {
        let (id, text, run, query, shortcut) = if name == "cmd!" {
            let Some((open, close)) = macro_args(m, at) else { continue };
            let args = split_args(m, open + 1, close);
            let [first, _, _, shortcut, text, _, run, ..] = args[..] else { continue };
            let from = skip_ws(m, first.0);
            let query = m[from..].starts_with(b"query");
            let id = if query { from + "query".len() } else { from };
            ((id, first.1), text, run, query, m[shortcut.0..shortcut.1].trim_ascii() != b"None")
        } else {
            let Some(maker) = makers.iter().find(|maker| !method && maker.name == name) else { continue };
            let args = arguments(m, at);
            let (Some(&id), Some(&text), Some(&run)) = (args.get(maker.id), args.get(maker.params), args.get(maker.run)) else { continue };
            let journal = maker.journal.and_then(|journal| args.get(journal));
            (id, text, run, journal.is_some_and(|&(from, to)| m[from..to].trim_ascii() == b"false"), false)
        };
        let at = skip_ws(m, id.0);
        if let Some(id) = text_of(src, m, id, consts, 0) {
            found.push(Declared { id, text: text_of(src, m, text, consts, 0), run, at, query, shortcut });
        }
    }
    found
}

fn declared(body: &[u8], makers: &[Maker]) -> bool {
    makers.iter().any(|maker| !words(body, maker.name.as_bytes(), 0, body.len()).is_empty())
}

fn makers(m: &[u8]) -> Vec<Maker> {
    let gives = |span: Span, body: Span| m[span.0..body.0].trim_ascii_end().ends_with(b"-> CommandSpec");
    let functions = callables(m).into_iter().filter(|c| c.scope.is_none() && gives(c.span, c.body));
    functions
        .filter_map(|c| {
            let at = |name: &str| c.params.iter().position(|p| p == name);
            Some(Maker { id: at("id")?, params: at("params")?, run: at("run")?, journal: at("journal"), name: c.name })
        })
        .collect()
}

/// The name of each constant that the file declares, of any type.
pub(super) fn constant_names(src: &str, m: &[u8]) -> HashSet<String> {
    let name = |at: usize| {
        let from = skip_ws(m, at + "const".len());
        src[from..from + m[from..].iter().take_while(|&&c| is_ident(c)).count()].to_owned()
    };
    words(m, b"const", 0, m.len()).into_iter().map(name).collect()
}

/// The string constants of the file, by name. One declared twice is left out.
pub(super) fn constants(src: &str, m: &[u8]) -> HashMap<String, String> {
    let mut found: HashMap<String, Option<Span>> = HashMap::new();
    for at in words(m, b"const", 0, m.len()) {
        let from = skip_ws(m, at + "const".len());
        let name = m[from..].iter().take_while(|&&c| is_ident(c)).count();
        let end = statement_end(m, from);
        let Some(equals) = m[from..end].iter().position(|&c| c == b'=').map(|i| from + i) else { continue };
        if name > 0 && m[from + name..equals].trim_ascii_end().ends_with(b"str") {
            let value = (equals + 1, end);
            found.entry(src[from..from + name].to_owned()).and_modify(|seen| *seen = None).or_insert(Some(value));
        }
    }
    let mut texts = HashMap::new();
    // A constant can name one before it or after it.
    for _ in 0..STEPS {
        let more: Vec<(String, String)> = found
            .iter()
            .filter(|(name, _)| !texts.contains_key(*name))
            .filter_map(|(name, value)| Some((name.clone(), text_of(src, m, (*value)?, &texts, 0)?)))
            .collect();
        if more.is_empty() {
            break;
        }
        texts.extend(more);
    }
    texts
}

/// The text that a string literal, a constant or a `concat!` of these gives.
pub(super) fn text_of(src: &str, m: &[u8], span: Span, consts: &HashMap<String, String>, steps: usize) -> Option<String> {
    let (from, to) = unborrowed(m, span);
    if let Some(inside) = m[from..to].strip_prefix(b"\"").and_then(|rest| rest.strip_suffix(b"\"")) {
        return (!inside.contains(&b'"')).then(|| unescape(&src[from + 1..to - 1]));
    }
    if let Some(rest) = m[from..to].strip_prefix(b"concat!") {
        let open = from + "concat!".len() + skip_ws(rest, 0);
        let close = matching(m, open).filter(|&close| close + 1 == to && steps < STEPS)?;
        return split_args(m, open + 1, close).into_iter().map(|part| text_of(src, m, part, consts, steps + 1)).collect();
    }
    consts.get(&src[from..to]).cloned()
}

/// The macros of the file that [`expand`] can write out.
fn macros(src: &str, m: &[u8]) -> Vec<Macro> {
    let read = |at: usize| {
        let (name, _, open, close) = item_at(m, at)?;
        let pattern = skip_ws(m, open + 1);
        let pattern_end = matching(m, pattern)?;
        let arrow = skip_ws(m, pattern_end + 1);
        let body = m[arrow..].starts_with(b"=>").then(|| skip_ws(m, arrow + 2))?;
        let body_end = matching(m, body)?;
        // Another rule after it is not read.
        m[body_end + 1..close].iter().all(|&c| c == b';' || c.is_ascii_whitespace()).then_some(())?;
        let part = |(from, to): Span| {
            let (label, rest) = src[from..to].trim().split_once('$')?;
            let name = rest.split(':').next()?.trim();
            (!name.is_empty() && name.bytes().all(is_ident)).then(|| (label.trim().to_owned(), name.to_owned()))
        };
        let parts = split_args(m, pattern + 1, pattern_end).into_iter().map(part).collect::<Option<Vec<_>>>()?;
        Some(Macro { name: String::from_utf8_lossy(name).into_owned(), parts, body: (body + 1, body_end) })
    };
    words(m, b"macro_rules", 0, m.len()).into_iter().filter_map(read).collect()
}

/// What the use of `made` at `at` stands for.
fn expand(src: &str, m: &[u8], made: &Macro, at: usize) -> Option<String> {
    let open = skip_ws(m, at + made.name.len());
    let open = skip_ws(m, open + usize::from(m.get(open) == Some(&b'!')));
    let given = split_args(m, open + 1, matching(m, open)?);
    if given.len() != made.parts.len() {
        return None;
    }
    let mut values = HashMap::new();
    for ((label, name), (from, to)) in made.parts.iter().zip(given) {
        values.insert(name.as_str(), src[from..to].trim().strip_prefix(label.as_str())?.trim_start());
    }
    let (from, to) = made.body;
    let (mut out, mut at) = (String::with_capacity(to - from), from);
    while let Some(dollar) = m[at..to].iter().position(|&c| c == b'$').map(|i| at + i) {
        let name = m[dollar + 1..to].iter().take_while(|&&c| is_ident(c)).count();
        out.push_str(&src[at..dollar]);
        out.push_str(values.get(&src[dollar + 1..dollar + 1 + name])?);
        at = dollar + 1 + name;
    }
    out.push_str(&src[at..to]);
    Some(out)
}

/// The places of the `macro_rules!` items of `m` that hold a call of one of the functions that give a
/// `CommandSpec`: [`specs`] reads what their uses stand for instead.
pub(super) fn templates(m: &[u8]) -> Vec<Span> {
    if !contains(m, b"macro_rules") || !contains(m, b"-> CommandSpec") {
        return vec![];
    }
    let makers = makers(m);
    let items = words(m, b"macro_rules", 0, m.len()).into_iter().filter_map(|at| item_at(m, at).map(|(_, _, open, close)| (open, close)));
    items.filter(|&(open, close)| declared(&m[open..close], &makers)).collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::{ids, specs};

    /// A file that declares its commands with a function and a macro, as `cmd/textstyles.rs` does.
    pub(crate) const MADE: &str = r#"
const NAME: &str = "{name}";
const fn spec(id: &'static str, label: &'static str, params: &'static str, run: Run) -> CommandSpec {
    CommandSpec { id, label, params, run }
}
macro_rules! styles {
    ($kind:expr, $p:literal, set: $set:literal) => {
        vec![
            spec(concat!($p, ".set"), "Set", concat!("{name, ", $set, "} sets \"it\""), |s, p| set(s, p, $kind)),
            spec(concat!($p, ".delete"), "Delete", NAME, |s, p| delete(s, p, $kind)),
        ]
    };
}
pub fn specs() -> Vec<CommandSpec> {
    let mut v = styles!(Kind::Char, "charStyle", set: "attrs: {…}");
    v.extend(styles!(Kind::Para, "paraStyle", set: "attrs?: {…}, charAttrs?: {…}"));
    v.push(spec("textStyle.load", "Load", concat!("{path?, ", "name?}"), load));
    v.push(spec(made_up(), "Other", "{other}", load));
    v
}
"#;

    #[test]
    fn a_command_is_read_from_a_function_and_from_each_use_of_a_macro() {
        let files = [("crates/engine/src/cmd/textstyles.rs".to_owned(), MADE.to_owned())];
        let (codes, found) = specs(&files);
        let shown: Vec<(&str, &str, String)> = found
            .iter()
            .map(|spec| {
                let code = &codes[spec.code];
                (spec.id.as_str(), spec.text.as_str(), format!("{:?} {}", code.used_at, code.src[spec.run.0..spec.run.1].trim()))
            })
            .collect();
        let expected = [
            ("textStyle.load", "{path?, name?}", "None load"),
            ("charStyle.set", "{name, attrs: {…}} sets \"it\"", "Some(15) |s, p| set(s, p, Kind::Char)"),
            ("charStyle.delete", "{name}", "Some(15) |s, p| delete(s, p, Kind::Char)"),
            ("paraStyle.set", "{name, attrs?: {…}, charAttrs?: {…}} sets \"it\"", "Some(16) |s, p| set(s, p, Kind::Para)"),
            ("paraStyle.delete", "{name}", "Some(16) |s, p| delete(s, p, Kind::Para)"),
        ];
        assert_eq!(shown, expected.map(|(id, text, run)| (id, text, run.to_owned())), "an id that the source does not write is left out");
        let unread = MADE.replace(
            "load));\n    v.push(spec(made_up()",
            "load));\n    v.push(spec(\"textStyle.open\", \"Open\", text(), load));\n    v.push(spec(made_up()",
        );
        assert_ne!(unread, MADE);
        let files = [("crates/engine/src/textstyles.rs".to_owned(), unread)];
        assert_eq!(specs(&files).1.len(), 5, "a command whose text cannot be read is left out");
        assert!(ids(&files).contains("textStyle.open") && ids(&files).len() == 6, "but its id is known: {:?}", ids(&files));
        let elsewhere = [("crates/ui-egui/src/textstyles.rs".to_owned(), MADE.to_owned())];
        assert!(specs(&elsewhere).1.is_empty(), "only the engine's files declare its commands");
        let two_rules = MADE.replace("    };\n}\npub fn", "    };\n    () => { vec![] };\n}\npub fn");
        assert_ne!(two_rules, MADE);
        let files = [("crates/engine/src/cmd/textstyles.rs".to_owned(), two_rules)];
        let ids: Vec<String> = specs(&files).1.into_iter().map(|spec| spec.id).collect();
        assert_eq!(ids, ["textStyle.load"], "a macro with several rules is not written out");
    }

    #[test]
    fn a_command_is_read_with_a_comment_before_its_brackets_and_with_any_brackets() {
        for (call, close) in [("cmd!(", ")"), ("cmd! /* closes */ (", ")"), ("cmd![", "]")] {
            let args = "\"file.close\", \"Close\", [\"File\"], None, \"{}\", ok, run";
            let src = format!("pub fn specs() -> Vec<Spec> {{\n    vec![{call}{args}{close}, other(1)]\n}}\n");
            let found = ids(&[("crates/engine/src/cmd/file.rs".to_owned(), src)]);
            assert_eq!(found.into_iter().collect::<Vec<_>>(), ["file.close"], "{call}");
        }
    }
}
