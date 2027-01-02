//! The `joined-values` rule: a message with two values side by side, or with nothing besides a value.
//!
//! The app finds the translation of a message by its text: the row
//! `need more than {limit} of them: {list}` matches the English message, and the words between the values
//! tell where each value ends. Nothing tells where `{list}` ends in `{list}{more}`, so the catalogs leave
//! out a row with two placeholders side by side, and one without any text. The message then stays in English
//! in every language. The interface's tests find such a message only when they run.
//!
//! In the code of `crates` that ships, the rule reports the text of a `format!` or of an `#[error("…")]` with
//! two placeholders side by side and three words or more besides them, on one line. A placeholder with the name of a constant
//! (`{NOTE_PREFIX}{why}`) is text that the message always has, so it is no value here. Text with a `<`
//! or `=` is markup or code and is not read, and neither is text that starts or ends as a part of
//! another one.
//!
//! Where the interface's tests look for a message, the rule reports every text that no row can match, however
//! few words it has, and a constant is a placeholder like any other. The lists of those tests ([`Places`]) name
//! the crates, the code before a message (`Err(`, `.status(`) and the helpers that take one
//! (`bad(cmd, …)`). The argument of an error's variant (`PsError::Limit(…)`) is such a place too, and so is each value
//! that a closure given to `.map_err` returns: a text in a condition is none, and neither is one that other code makes
//! another value from (`.len()`). The text of a message that a local holds first is not read this way. In those crates an
//! `#[error("…")]` is reported for two placeholders side by side, and not for a value alone (`#[error("{0}")]`), which
//! passes on the message of another error.
//!
//! The rule does not find a value beside the text of another `format!`, or placeholders that stand side by
//! side in a string that is not one of these texts. Raw strings (`r"…"`) hold markup, paths and JSON in
//! this repository, and it does not read them.

use std::path::Path;

use super::cache_key::{after_conversions, without_conversions};
use super::catalog_rows::{I18N_TESTS, Pick, Source, matchable, texts};
use super::flow::{Span, callables, closure_around, path_start, unborrowed};
use super::loops::{self, shipped};
use super::name_scopes::binders;
use super::{
    File, Hit, Rule, arm_end, block_tail, calls_at, closure_body_end, closure_body_start, closure_params_end, conditional_body, contains,
    enclosing_open, is_ident, literals_in, matching, norm, read_all, skip_ws, split_args, unescape, words,
};

/// The fewest words that a message has besides its values.
const MIN_WORDS: usize = 3;

/// The replies of the control channel. They are English in every language, and the interface's tests leave the
/// file out.
const CONTROL: &str = "crates/ui-egui/src/control.rs";

/// Where the interface's tests look for messages in the sources, as the constants of [`I18N_TESTS`] list it.
#[derive(Clone, Default)]
pub struct Places {
    /// `MESSAGE_CRATES`: the folders in `crates` whose messages are translated.
    crates: Vec<String>,
    /// `MESSAGE_MARKERS`: the code before a message.
    markers: Vec<String>,
    /// `ERROR_HELPERS`: the calls that take a message.
    helpers: Vec<Helper>,
    /// `NAME_VARIANTS`: the variants of an error that take a name and no message.
    names: Vec<String>,
    /// `LATER_MESSAGE_VARIANTS`: the variants with other arguments before the message, and how many.
    later: Vec<(String, usize)>,
    /// `NOT_MESSAGES`: the texts that are no messages.
    others: Vec<String>,
}

/// A call that takes a message.
#[derive(Clone)]
struct Helper {
    krate: String,
    /// The code up to its arguments: `bad(`, or `.over(` for a method.
    start: String,
    /// How many arguments stand before the message.
    before: usize,
}

impl Places {
    /// The lists in the tree at `root`, or none when it has no folder for the translations.
    pub(super) fn read(root: &Path) -> Result<Places, String> {
        if !root.join(I18N_TESTS).parent().is_some_and(Path::is_dir) {
            return Ok(Places::default());
        }
        let files = read_all(root, &[I18N_TESTS.to_owned()])?;
        files.first().map_or_else(|| Ok(Places::default()), |(_, src)| Places::of(src))
    }

    /// The lists in `src`. An error when one of them is gone or is written in another way.
    fn of(src: &str) -> Result<Places, String> {
        Places::lists(&Source::new(I18N_TESTS, src)).map_err(|e| format!("joined-values: {I18N_TESTS}: {e}"))
    }

    fn lists(source: &Source) -> Result<Places, String> {
        let strings = |name: &str| texts(&source.value(name, None)?, Pick::All);
        let helper = |row: &[&str]| match row {
            [krate, start, before] => Some(Helper { krate: (*krate).to_owned(), start: (*start).to_owned(), before: before.parse().ok()? }),
            _ => None,
        };
        let later = |row: &[&str]| match row {
            [variant, before] => Some(((*variant).to_owned(), before.parse().ok()?)),
            _ => None,
        };
        Ok(Places {
            crates: strings("MESSAGE_CRATES")?,
            markers: strings("MESSAGE_MARKERS")?,
            helpers: rows(source, "ERROR_HELPERS", helper)?,
            names: strings("NAME_VARIANTS")?,
            later: rows(source, "LATER_MESSAGE_VARIANTS", later)?,
            others: strings("NOT_MESSAGES")?,
        })
    }

    /// The crate of the file at `path`, or `None` when the tests do not read its messages.
    fn krate<'p>(&self, path: &'p str) -> Option<&'p str> {
        let (krate, _) = path.strip_prefix("crates/")?.split_once("/src/")?;
        (path != CONTROL && self.crates.iter().any(|name| name == krate)).then_some(krate)
    }

    /// Whether the tests take what the call at `at` gives for a message of `krate`. Its arguments open at `open`.
    fn hold(&self, krate: &str, m: &[u8], at: usize, open: usize) -> bool {
        let Some(close) = matching(m, open).filter(|&close| is_whole(m, close + 1)) else { return false };
        let from = path_start(m, at);
        let before = m[..from].trim_ascii_end();
        let before = before.strip_suffix(b"&").map_or(before, <[u8]>::trim_ascii_end);
        let helper = |code: &[u8], index: usize| {
            self.helpers.iter().any(|helper| helper.krate == krate && helper.before == index && ends_with_start(code, &helper.start))
        };
        // The start of a helper can hold the `format!(` itself, as `let label = format!(` does.
        if self.markers.iter().any(|marker| before.ends_with(marker.trim_end().as_bytes())) || helper(&m[..=open], 0) {
            return true;
        }
        let Some(outer) = enclosing_open(m, from) else { return false };
        if m[outer] != b'(' || before.ends_with(b"|") || is_group(m, outer) {
            return gives_error(m, (from, close + 1));
        }
        let call = &m[..=outer];
        let arguments = matching(m, outer).map_or_else(Vec::new, |close| split_args(m, outer + 1, close));
        let index = arguments.into_iter().position(|span| unborrowed(m, span).0 == from);
        index.is_some_and(|index| helper(call, index) || self.before_message(call) == Some(index))
    }

    /// How many arguments stand before the message of the error's variant that `code` ends with the start of
    /// (`PsError::Limit(`). `None` for another call, and for a variant that takes a name.
    fn before_message(&self, code: &[u8]) -> Option<usize> {
        let path = code.strip_suffix(b"(")?;
        let (path, variant) = path.split_at(path.len() - last_name(path).len());
        let is = |name: &str| name.as_bytes() == variant;
        let takes = variant.first().is_some_and(u8::is_ascii_uppercase) && !self.names.iter().any(|name| is(name));
        (takes && (path.ends_with(b"Error::") || path.ends_with(b"Fail::")))
            .then(|| self.later.iter().find(|(name, _)| is(name)).map_or(0, |&(_, before)| before))
    }
}

/// Whether the expression of the call that ends at `to` gives its text. Calls that keep the text can follow, and no code
/// that makes another value from it (`.len()`, `== key`).
fn is_whole(m: &[u8], to: usize) -> bool {
    m.get(after_conversions(m, to)).is_none_or(|c| b"),;]}".contains(c))
}

/// Whether the call `text` makes a value that a closure given to `.map_err` returns.
fn gives_error(m: &[u8], text: Span) -> bool {
    let mut around = std::iter::successors(enclosing_open(m, text.0), |&open| enclosing_open(m, open));
    let around = around.find(|&open| m[open] != b'{' && !is_group(m, open));
    let Some(open) = around.filter(|&open| m[..=open].ends_with(b".map_err(")) else { return false };
    let body = || {
        let close = matching(m, open)?;
        let pipe = open + m[open..close].iter().position(|&c| c == b'|')?;
        Some((closure_body_start(m, closure_params_end(m, pipe, close)?, close), closure_body_end(m, pipe, close)? + 1))
    };
    // A `return` in a closure or a function inside this one gives the value of the inner one.
    let is_own = |at: usize| closure_around(m, &callables(m), at).is_some_and(|((from, _), _)| from == skip_ws(m, open + 1));
    let is_returned = words(m, b"return", open, text.0).into_iter().any(|at| {
        let value = at + "return".len();
        gives(m, (value, arm_end(m, value)), text) && is_own(at)
    });
    is_returned || body().is_some_and(|body| gives(m, body, text))
}

/// Whether the `(` at `open` only groups an expression or starts a tuple, and is not the one of a call.
fn is_group(m: &[u8], open: usize) -> bool {
    let head = m[..open].trim_ascii_end();
    let is_called = head.last().is_some_and(|c| b"!>)]".contains(c)) && !head.ends_with(b"=>");
    m[open] == b'(' && !is_called && matches!(last_name(head), b"" | b"return")
}

/// Whether the expression can have the value of the call `text`: the call is the whole expression, or the last one of its
/// block, of a branch of its `if` or of an arm of its `match`. Calls that keep the text can follow each of them.
fn gives(m: &[u8], (from, to): Span, text: Span) -> bool {
    let inner = without_conversions(m, unborrowed(m, block_tail(m, from, to)));
    if inner != (from, to) {
        return gives(m, inner, text);
    }
    let values = match m[from..to].split(|&c| !is_ident(c)).next() {
        Some(b"if") => branches(m, inner),
        Some(b"match") => arms(m, inner),
        _ => return inner == text,
    };
    values.into_iter().flatten().any(|value| value.0 <= text.0 && text.1 <= value.1 && gives(m, value, text))
}

/// The blocks of the `if` that is the whole expression, without those in its conditions.
fn branches(m: &[u8], (from, to): Span) -> Option<Vec<Span>> {
    let mut blocks = vec![];
    let mut at = from;
    loop {
        let open = if loops::is_word(m, at, b"if") { conditional_body(m, at + "if".len())? } else { at };
        let end = matching(m, open)? + 1;
        blocks.push((open, end));
        if end >= to {
            return Some(blocks);
        }
        let after = skip_ws(m, end);
        if !loops::is_word(m, after, b"else") {
            return None;
        }
        at = skip_ws(m, after + "else".len());
    }
}

/// The values of the arms of the `match` that is the whole expression.
fn arms(m: &[u8], (from, to): Span) -> Option<Vec<Span>> {
    let open = conditional_body(m, from + "match".len())?;
    let binders = binders(m);
    let own = binders.arms().iter().filter(|arm| arm.owner == Some((open, to - 1)));
    Some(own.map(|arm| (arm.arrow + "=>".len(), arm.end)).collect())
}

/// The rows of the constant `name`, as `read` takes them from their values.
fn rows<T>(source: &Source, name: &str, read: impl Fn(&[&str]) -> Option<T>) -> Result<Vec<T>, String> {
    let value = source.value(name, None)?;
    let rows = value.rows()?;
    rows.iter().map(|row| read(row).ok_or_else(|| format!("`{name}` has a row of another kind: {row:?}"))).collect()
}

/// Whether `code` ends with `start`, the start of a call of a method (`.over(`) or of a function that is no
/// function of a type (`Grays::param(`).
fn ends_with_start(code: &[u8], start: &str) -> bool {
    let Some(before) = code.strip_suffix(start.as_bytes()) else { return false };
    let owner = last_name(before.strip_suffix(b"::").unwrap_or_default());
    let named = before.last().is_some_and(|&c| is_ident(c) || c == b'.') || owner.first().is_some_and(u8::is_ascii_uppercase);
    start.starts_with('.') || !named
}

/// The name that `code` ends with.
fn last_name(code: &[u8]) -> &[u8] {
    &code[code.len() - code.iter().rev().take_while(|&&c| is_ident(c)).count()..]
}

pub(super) fn hits(file: &File, module_cfgs: &[String], places: &Places) -> Vec<Hit> {
    let krate = places.krate(file.path);
    let read = contains(file.src, b"}{") || (krate.is_some() && contains(file.src, b"}\""));
    if !file.path.starts_with("crates/") || !read {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let mut hits = vec![];
    for (at, name, method) in calls_at(&m, 0, m.len()) {
        // The interface's `fmt` fills in a template that is translated.
        let formats = name == "format!";
        let fills = || matches!(norm(&m[path_start(&m, at)..at]).as_str(), "" | "i18n::" | "crate::i18n::");
        // The text that `#[error("…")]` gives a variant of an error.
        let is_error = name == "error" && m[..at].trim_ascii_end().ends_with(b"#[");
        if !formats && !is_error && (krate.is_none() || method || name != "fmt" || !fills()) {
            continue;
        }
        let Some((open, text, to)) = text_of(file, &m, at, &name) else { continue };
        let sentence = side_by_side(&text).filter(|_| formats || is_error).map(joined);
        let message = || {
            let krate = krate.filter(|_| !places.others.contains(&text))?;
            // `#[error("{0}")]` passes on the message of another error.
            if is_error { parts(&text, |_| true).1.map(joined) } else { unmatched(&text).filter(|_| places.hold(krate, &m, at, open)) }
        };
        let Some(note) = sentence.or_else(message) else { continue };
        let mut hit = file.hit(at, Rule::JoinedValues, "", note);
        hit.last = file.lines.of(to);
        hits.push(hit);
    }
    hits
}

/// The text that the call of `name` at `at` fills in, with where its arguments open and where the text ends.
/// `None` when the first argument is no string, or a raw one.
fn text_of(file: &File, m: &[u8], at: usize, name: &str) -> Option<(usize, String, usize)> {
    let end = skip_ws(m, at + name.trim_end_matches('!').len());
    let open = if name.ends_with('!') { skip_ws(m, end + 1) } else { end };
    let &(from, to) = split_args(m, open + 1, matching(m, open)?).first()?;
    if norm(&m[from..to]) != "\"\"" {
        return None;
    }
    let text = literals_in(file.src, m, from, to).first().map(|text| unescape(&String::from_utf8_lossy(text)))?;
    Some((open, text, to))
}

/// What is wrong with a message that has the values `left` and `right` side by side.
fn joined((left, right): (&str, &str)) -> String {
    format!("no translation can match a message with `{{{left}}}{{{right}}}`")
}

/// Why no row of a catalog can match the message `text`, or `None` when one can.
fn unmatched(text: &str) -> Option<String> {
    if matchable(text) || !text.contains('{') {
        return None;
    }
    let (_, pair) = parts(text, |_| true);
    Some(pair.map_or_else(|| format!("no translation can match a message without words of its own, `{text}`"), joined))
}

/// The names of the first two placeholders side by side in the message `text`, or `None` when it has none
/// or is no message.
fn side_by_side(text: &str) -> Option<(&str, &str)> {
    let piece = text.starts_with([' ', ',', ';', '.']) || text.ends_with([' ', '(']);
    if piece || text.contains(['<', '=', '\n']) {
        return None;
    }
    let (words, found) = parts(text, |name| !is_constant(name));
    let pair = found?;
    let mut short_words = 0;
    let mut other_words = 0;
    for word in words.split_whitespace() {
        let word = word.trim_start_matches(['"', '\'', '`', '(']).trim_end_matches(|c: char| c.is_ascii_punctuation());
        if matches!(word, "a" | "A" | "I") {
            short_words += 1;
        } else if is_word(word) {
            other_words += 1;
        }
    }
    // Count one-letter words only with at least two other words, since SVG paths also use `a` and `A`.
    (other_words >= 2 && other_words + short_words >= MIN_WORDS).then_some(pair)
}

/// `text` with a space for each placeholder, and the names of the first two side by side that `is_value` takes
/// for values.
fn parts(text: &str, is_value: impl Fn(&str) -> bool) -> (String, Option<(&str, &str)>) {
    let mut words = String::new();
    let mut found = None;
    let mut before: Option<&str> = None;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if let Some(tail) = rest.strip_prefix("{{").or_else(|| rest.strip_prefix("}}")) {
            (before, rest) = (None, tail);
            words.push('{');
        } else if let Some((held, tail)) = rest.strip_prefix('{').and_then(|inner| inner.split_once('}')) {
            let name = held.split(':').next().unwrap_or(held);
            let value = Some(name).filter(|name| is_value(name));
            found = found.or(before.zip(value));
            (before, rest) = (value, tail);
            words.push(' ');
        } else {
            words.push(c);
            (before, rest) = (None, &rest[c.len_utf8()..]);
        }
    }
    (words, found)
}

/// Whether `word` has at least two letters or word punctuation after trimming the surrounding punctuation.
/// The commands of an SVG path (`M`) and the parts of a style rule (`;font-weight:`) do not count here.
fn is_word(word: &str) -> bool {
    word.chars().count() > 1 && word.chars().all(|c| c.is_alphabetic() || matches!(c, '\'' | '’' | '-'))
}

/// Whether `name` is the name of a constant.
fn is_constant(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_uppercase()) && !name.contains(|c: char| c.is_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::{Hit, Places, side_by_side};

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "joined-values").collect()
    }

    #[test]
    fn values_side_by_side_are_found() {
        for (text, pair) in [
            ("some stops were left out: {list}{more}", ("list", "more")),
            ("`aspect` must be from {lo} to {hi}{mirrored}", ("hi", "mirrored")),
            ("{}{:?} can not be read", ("", "")),
            ("{count:>3}{unit} of the art was left out", ("count", "unit")),
            ("{a} and {b}{c} are too large", ("b", "c")),
            ("Not a valid {value}{unit}", ("value", "unit")),
            ("A valid value: {value}{unit}", ("value", "unit")),
            ("I found value {value}{unit}", ("value", "unit")),
        ] {
            assert_eq!(side_by_side(text), Some(pair), "{text}");
        }
    }

    #[test]
    fn other_texts_are_not_messages_with_joined_values() {
        for text in [
            "some stops were left out: {list} and {more} more",
            // Literal braces are text between the values.
            "the set {a}{{}}{b} is too large",
            // The constant is text that the message always has.
            "{NOTE_PREFIX}{why}, so its colors were not converted",
            "its colors were not converted: {why}{NOTE_END}",
            // Names, numbers and markup.
            "{first}{second}",
            "{value}{unit} wide",
            "<text{id}{tr} x is the place of the text>",
            "the path is here\n{first}{rest}",
            "M{x} {y}H{}{arc} {right} {}V{}{arc} {} {bottom}H{}{arc} {x} {}Z",
            "M{x} {y} a {r}{s} a {t} a",
            "@font-face{{font-family:{};font-weight:{};font-style:{}{stretch};src:url(data:{mime};base64,{}) format(\"{format}\"){range}}}",
            // A part of another text.
            " and {n}{unit} more of them",
            "the stops of {name}{suffix} were left out (",
        ] {
            assert_eq!(side_by_side(text), None, "{text}");
        }
    }

    const CODE: &str = "fn warn(list: &str, more: &str) -> String {\n    let limit = 100;\n    format!(\n        \"some stops were left out of gradients with more than {limit} of them: {list}{more}\"\n    )\n}\n";

    #[test]
    fn only_the_text_of_a_format_in_code_that_ships_is_read() {
        assert_eq!(hits_in("crates/x/src/save.rs", CODE).len(), 1);
        for path in ["xtask/src/main.rs", "crates/x/examples/bench.rs", "crates/x/src/tests.rs"] {
            assert_eq!(hits_in(path, CODE), [], "{path}");
        }
        for src in [
            format!("#[cfg(test)]\nmod tests {{\n{CODE}}}\n"),
            CODE.replace("format!(", "panic!("),
            CODE.replace("format!(", "text("),
            CODE.replace("format!(\n        \"", "format!(\n        \"{}\", \""),
            CODE.replace("{list}{more}", "{list}\\n{more}"),
        ] {
            assert_ne!(src, CODE);
            assert_eq!(hits_in("crates/x/src/save.rs", &src), [], "{src}");
        }
    }

    #[test]
    fn format_with_brackets_or_braces_is_read() {
        for (text, pair) in [
            ("format![\"some stops were left out: {list}{more}\"]", ("list", "more")),
            ("format!{\"some stops were left out: {list}{more}\"}", ("list", "more")),
        ] {
            let src = format!("fn warn(list: &str, more: &str) -> String {{ {text} }}");
            let hits = hits_in("crates/x/src/save.rs", &src);
            let (left, right) = pair;
            assert_eq!(hits.len(), 1, "{text}");
            assert_eq!(hits[0].note, format!("no translation can match a message with `{{{left}}}{{{right}}}`"));
        }
    }

    #[test]
    fn the_sentence_of_an_error_is_read_in_every_crate() {
        let error = |text: &str| format!("enum Failed {{\n    #[error(\"{text}\")]\n    Stops(String, String),\n}}\n");
        let found = hits_in("crates/x/src/save.rs", &error("some stops were left out: {0}{1}"));
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.note.as_str())).collect();
        assert_eq!(shown, [(2, "no translation can match a message with `{0}{1}`")]);
        assert_eq!(hits_in("crates/x/src/save.rs", &error("some stops were left out: {0} and {1}")), []);
    }

    #[test]
    fn the_hit_names_the_values_and_takes_a_reason() {
        let found = hits_in("crates/x/src/save.rs", CODE);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.note.as_str())).collect();
        assert_eq!(shown, [(3, "no translation can match a message with `{list}{more}`")]);
        assert!(touches(&found[0], Some(&[4].into())), "the line of the text");
        assert!(!touches(&found[0], Some(&[2].into())), "the line above");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("joined-values") && failed.contains("whole sentence"), "{failed}");
        let allowed = CODE.replace("    format!(", "    // test-lint: allow joined-values a script reads the text\n    format!(");
        assert_ne!(CODE, allowed);
        assert_eq!(hits_in("crates/x/src/save.rs", &allowed), []);
    }

    /// The lists of the interface's tests, with fewer entries.
    const LISTS: &str = r##"
const MESSAGE_CRATES: &[&str] = &["engine", "ui-egui"];
const MESSAGE_MARKERS: &[&str] = &[".status(", "Err(", "ok_or_else(|| ", "#[error("];
const ERROR_HELPERS: &[(&str, &str, usize)] =
    &[("engine", "bad(", 1), ("engine", ".over(", 0), ("script", "fail(", 0), ("ui-egui", "let label = format!(", 0)];
const NAME_VARIANTS: &[&str] = &["Ps"];
const LATER_MESSAGE_VARIANTS: &[(&str, usize)] = &[("Disabled", 1)];
const NOT_MESSAGES: &[&str] = &["{error}{separator}{name}"];
"##;

    const ENGINE: &str = "crates/engine/src/cmd/library/outside.rs";
    const INTERFACE: &str = "crates/ui-egui/src/app/status.rs";

    /// The line and the note of each hit in a function with `body` in the file at `path`, with the lists in `lists`.
    fn with_lists(lists: &str, path: &str, body: &str) -> Vec<(usize, String)> {
        let ctx = Ctx { places: Places::of(lists).unwrap_or_else(|e| panic!("{e}")), ..Ctx::default() };
        let hits = lint_file(path, &format!("fn f() {{\n{body}\n}}\n"), &ctx);
        hits.into_iter().filter(|h| h.rule.id() == "joined-values").map(|h| (h.line, h.note)).collect()
    }

    /// An error whose two parts come from locals, so that its text has no words.
    const PARTS: &str = "let others = if others { \". Other items open for editing were changed or deleted there too\" } else { \"\" };
let why = \"the item was changed or deleted in the library's file\";
Err(bad(cmd, format!(\"{why}{others}\")))";

    #[test]
    fn a_message_that_no_row_can_match_is_found_where_the_tests_look_for_one() {
        let pair = |values: &str| format!("no translation can match a message with `{values}`");
        let alone = |value: &str| format!("no translation can match a message without words of its own, `{value}`");
        assert_eq!(with_lists(LISTS, ENGINE, PARTS), [(4, pair("{why}{others}"))]);
        for (path, body, note) in [
            (INTERFACE, "app.status(format!(\"{n}{unit}\"));", pair("{n}{unit}")),
            (INTERFACE, "app.status(crate::i18n::fmt(\"{n}{unit}\", &[(\"n\", n)]));", pair("{n}{unit}")),
            (INTERFACE, "let label = format!(\"{verb}{name}\");", pair("{verb}{name}")),
            (ENGINE, "return Err(format!(\n\"{}{:?}\",\na,\nb\n));", pair("{}{}")),
            (ENGINE, "Err(PsError::Limit(format!(\"{what}{more} more\")))", pair("{what}{more}")),
            (ENGINE, "Err(EngineError::Disabled(id, &format!(\"{why}{end}\")))", pair("{why}{end}")),
            (ENGINE, "bad(cmd, format!(\"{TOO_DEEP}{place}, where the art is\"))", pair("{TOO_DEEP}{place}")),
            (ENGINE, "self.budget.over(&format!(\"{n}{unit}\"))", pair("{n}{unit}")),
            (ENGINE, "Err(format!(\"{why}{end}\").into())", pair("{why}{end}")),
            (ENGINE, "Err(format!(\"{why}{end}\")\n.as_str()\n.to_owned())", pair("{why}{end}")),
            (ENGINE, "read(path).map_err(|e| format!(\"{e}\"))?;", alone("{e}")),
            (ENGINE, "read(path).map_err(|why| { format!(\"{why}{details}\") })?;", pair("{why}{details}")),
            (
                ENGINE,
                "read(path).map_err(move |e| -> String { note(&e); if full { e.text() } else { format!(\"{e}{disk}\") } })?;",
                pair("{e}{disk}"),
            ),
            (ENGINE, "read(path).map_err(|e| match e { A(e) => text(e), B(e) => { format!(\"{e}\") } C(e) => e })?;", alone("{e}")),
            (ENGINE, "read(path).map_err(|e| match e { A(e) => { text(e) } B(e) if e.long() => format!(\"{e}\"), _ => text(e) })?;", alone("{e}")),
            (ENGINE, "read(path).map_err(|e| { if e.gone() { return format!(\"{e}\"); } text(e) })?;", alone("{e}")),
            // The comma in the type that the closure gives does not end it.
            (ENGINE, "read(path).map_err(|e| -> Cow<'static, str> { if e.gone() { return format!(\"{e}\").into(); } text(e) })?;", alone("{e}")),
            (ENGINE, "let text = read(path).map_err(|e| { self.clear(); format!(\"{e}\") })?;", alone("{e}")),
            // A branch and an arm after a condition with a block or a pattern of its own.
            (ENGINE, "read(path).map_err(|e| { if { note(&e); e.gone() } { format!(\"{e}\") } else { text(e) } })?;", alone("{e}")),
            (
                ENGINE,
                "read(path).map_err(|e| if full { text(e) } else if let Row { name } = row { format!(\"{name}\") } else { text(e) })?;",
                alone("{name}"),
            ),
            (
                ENGINE,
                "read(path).map_err(|e| match { note(&e); e } { A(e) => text(e), B(e) if { e.long() } => format!(\"{e}\"), _ => text(e) })?;",
                alone("{e}"),
            ),
            // Calls that keep the text, a type with a comma, and a comma after the closure.
            (ENGINE, "read(path).map_err(|e| if full { text(e) } else { &format!(\"{e}\").clone() }.to_string())?;", alone("{e}")),
            (ENGINE, "read(path).map_err(|e| -> Cow<'static, str> { format!(\"{e}\").into() },)?;", alone("{e}")),
            (ENGINE, "fonts.first().ok_or_else(|| format!(\"{family:?}\"))?;", alone("{family:?}")),
            // A branch of what a `return` gives, and parentheses around the text.
            (ENGINE, "read(path).map_err(|e| { return if full { format!(\"{e}{disk}\") } else { text(e) }; })?;", pair("{e}{disk}")),
            (ENGINE, "read(path).map_err(|e| { return match e { A(e) => format!(\"{e}\"), _ => text(e) }; })?;", alone("{e}")),
            (ENGINE, "read(path).map_err(|e| (format!(\"{e}{disk}\")))?;", pair("{e}{disk}")),
            (ENGINE, "read(path).map_err(|e| { if e.gone() { return (format!(\"{e}\")); } text(e) })?;", alone("{e}")),
            (ENGINE, "read(path).map_err(|e| match e { A(e) => (format!(\"{e}\")), _ => text(e) })?;", alone("{e}")),
            // The text of an error's variant.
            (ENGINE, "enum Failed { #[error(\"{0}{1}\")] Read(String, String) }", pair("{0}{1}")),
        ] {
            assert_eq!(with_lists(LISTS, path, body), [(2, note)], "{body}");
        }
    }

    #[test]
    fn a_message_with_words_and_a_text_at_another_place_pass() {
        for (path, body) in [
            (ENGINE, "Err(bad(cmd, format!(\"{why}. {others}\")))"),
            (ENGINE, "Err(format!(\"{e}: the file was not saved\"))"),
            (ENGINE, "Err(e.to_string())"),
            // A text that the lists name as no message.
            (ENGINE, "Err(format!(\"{error}{separator}{name}\"))"),
            // Another argument, and other functions.
            (ENGINE, "bad(&format!(\"{group}{name}\"), \"the command needs a document\")"),
            (ENGINE, "too_bad(cmd, format!(\"{a}{b}\"))"),
            (ENGINE, "Grays::bad(cmd, format!(\"{a}{b}\"))"),
            (ENGINE, "fail(format!(\"{a}{b}\"))"),
            (ENGINE, "PsError::Ps(format!(\"{a}{b}\"))"),
            // Texts in the closure of a `.map_err` that it does not return, and the closure of another call.
            (ENGINE, "read(path).map_err(|e| { let key = format!(\"{a}{b}\"); find(&key, e) })?;"),
            (ENGINE, "read(path).map_err(|e| { names.push(format!(\"{a}{b}\")); e })?;"),
            (ENGINE, "read(path).map_err(|e| if key == format!(\"{a}{b}\") { gone() } else { text(e) })?;"),
            (ENGINE, "read(path).map_err(|e| Failure { key: format!(\"{a}{b}\"), e })?;"),
            (ENGINE, "read(path).map_err(|e| { let key = || { return format!(\"{a}{b}\"); }; note(key()); text(e) })?;"),
            (ENGINE, "read(path).map_err(|e| { fn key() -> String { return format!(\"{A}{B}\"); } note(key()); text(e) })?;"),
            (ENGINE, "read(path).map(|a| { format!(\"{a}{b}\") })?;"),
            // The block of a condition, of what a `match` reads and of a guard.
            (
                ENGINE,
                "read(path).map_err(|e| { if { note(&e); format!(\"{a}{b}\") }.is_empty() { \"missing key\".to_owned() } else { e.to_string() } })?;",
            ),
            (ENGINE, "read(path).map_err(|e| if full { text(e) } else if { format!(\"{a}{b}\") }.is_empty() { gone() } else { text(e) })?;"),
            (ENGINE, "read(path).map_err(|e| match { note(&e); format!(\"{a}{b}\") }.as_str() { \"\" => gone(), _ => text(e) })?;"),
            (
                ENGINE,
                "read(path).map_err(|e| match e { A(e) => if full { gone() } else { e }, B(e) if { format!(\"{a}{b}\") }.is_empty() => e, _ => gone() })?;",
            ),
            // The place takes what other code makes from the text.
            (ENGINE, "Err(format!(\"{a}{b}\").len())"),
            (ENGINE, "Err(format!(\"{a}{b}\")\n.to_string()\n.len())"),
            (ENGINE, "Err(format!(\"{a}{b}\") == key)"),
            (ENGINE, "bad(cmd, format!(\"{a}{b}\").len())"),
            (ENGINE, "PsError::Limit(format!(\"{a}{b}\").len())"),
            (ENGINE, "fonts.first().ok_or_else(|| format!(\"{a}{b}\").len())?;"),
            (INTERFACE, "let label = format!(\"{a}{b}\").len();"),
            (ENGINE, "read(path).map_err(|e| format!(\"{a}{b}\").len())?;"),
            (ENGINE, "read(path).map_err(|e| format!(\"{a}{b}\") == key)?;"),
            (ENGINE, "read(path).map_err(|e| format!(\"{a}{b}\") + \" could not be read\")?;"),
            (ENGINE, "read(path).map_err(|e| if full { format!(\"{a}{b}\") } else { text(e) }.len())?;"),
            (ENGINE, "read(path).map_err(|e| match e { A(e) => { format!(\"{a}{b}\") }.len(), _ => 0 })?;"),
            (ENGINE, "read(path).map_err(|e| match e { A(e) => format!(\"{a}{b}\"), _ => text(e) }.len())?;"),
            (ENGINE, "read(path).map_err(|e| { if e.gone() { return format!(\"{a}{b}\").len(); } 0 })?;"),
            (ENGINE, "read(path).map_err(|e| { return if { format!(\"{a}{b}\") }.is_empty() { gone() } else { text(e) }; })?;"),
            (ENGINE, "read(path).map_err(|e| { let key = || { return if old { format!(\"{a}{b}\") } else { name() }; }; note(key()); text(e) })?;"),
            (ENGINE, "read(path).map_err(|e| (format!(\"{a}{b}\"), e))?;"),
            // The message of another error, and a function with the name of the attribute.
            (ENGINE, "enum Failed { #[error(\"{0}\")] Read(String) }"),
            (ENGINE, "error(\"{a}{b}\");"),
            // Keys, names and paths.
            (ENGINE, "let key = format!(\"{group}{name}\");"),
            (ENGINE, "names.push(format!(\"{family}\"));"),
            (ENGINE, "read(path).map_err(|e| { let key = format!(\"{group}{name}\"); self.close(&format!(\"{key}\")); bad(cmd, e) })?;"),
            (ENGINE, "read(path).map_err(|e| { let key = if old { format!(\"{name}\") } else { String::new() }; self.fail(key, e) })?;"),
            (ENGINE, "read(path).map_err(|e| { format!(\"{dir}{name}\").clone_into(&mut self.failed); e })?;"),
            (ENGINE, "read(path).map_err(|e| { match kind { _ => format!(\"{name}\") }.clone_into(&mut self.failed); e })?;"),
            (ENGINE, "names.map(|name| { self.seen += 1; format!(\"{name}\") })"),
            (INTERFACE, "let text = fmt(\"{a}{b}\", &[]);"),
            (INTERFACE, "app.status(units::fmt(\"{n}{unit}\", n));"),
            // Code whose messages the tests do not read.
            ("crates/pdf/src/save.rs", "Err(format!(\"{a}{b}\"))"),
            ("crates/engine/examples/save.rs", "Err(format!(\"{a}{b}\"))"),
            ("crates/engine/src/cmd/tests.rs", "Err(format!(\"{a}{b}\"))"),
            ("crates/ui-egui/src/control.rs", "Err(format!(\"{a}{b}\"))"),
        ] {
            assert_eq!(with_lists(LISTS, path, body), [], "{path}: {body}");
        }
    }

    #[test]
    fn the_places_come_from_the_lists_of_the_interfaces_tests() {
        let real = std::fs::read_to_string(crate::root().join(super::I18N_TESTS)).unwrap();
        assert_eq!(with_lists(&real, ENGINE, PARTS).len(), 1);
        for (list, other, why) in [
            ("const MESSAGE_CRATES", "const CRATES", "`MESSAGE_CRATES` is not defined"),
            ("&[\".status(\"", "&[STATUS", "`STATUS`"),
            ("(\"engine\", \"bad(\", 1)", "(\"engine\", \"bad(\")", "`ERROR_HELPERS` has a row of another kind"),
            ("&[(\"Disabled\", 1)]", "&[\"Disabled\"]", "not a row of values"),
        ] {
            let changed = LISTS.replace(list, other);
            assert_ne!(changed, LISTS, "{list}");
            let error = Places::of(&changed).err().unwrap_or_default();
            assert!(error.contains(why) && error.contains(super::I18N_TESTS), "{list}: {error}");
        }
    }
}
