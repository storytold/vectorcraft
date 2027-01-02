//! The `spliced-plural` rule checks for singular or plural fragments inserted into messages.
//!
//! `format!("{n} page{} left out", if n == 1 { " was" } else { "s were" })` leaves no whole sentence in the
//! source. The list of messages for translators reads the text of the `format!`, so it does not show what
//! the user sees, and a language whose plural changes other words of the sentence cannot be written as a
//! translation of the parts.
//!
//! The rule reads the code of `crates` that ships. It reports an `if … else` or a `match` that gives one of
//! two texts which differ only in number (`""` and `"s"`, `"was"` and `"were"`, `"page"` and `"pages"`), when
//! the value goes into the text of a `format!`, `format_args!`, `write!` or `writeln!` that has a space.
//! The rule follows macro arguments, local variables, and functions or closures that return the value.
//! It skips forms of three or more words each when the format text has no letters outside its placeholders.
//! Doubled braces are literal text.
//!
//! It does not find a form that comes from a tuple, a field or a method, or one with `.to_string()`.

use std::collections::BTreeMap;

use super::flow::{Callable, KEYWORDS, Source, Span, callables, called, source, unborrowed, value_of, whole_call};
use super::loops::shipped;
use super::name_scopes::{self, Arm};
use super::thread_spawn::ends_with_word;
use super::{
    File, Hit, Rule, calls_at, contains, enclosing_open, is_assignment, is_ident, literals_in, matching, name_at, qualified_path_end, skip_turbofish,
    skip_ws, split_args, words,
};

/// The macros that put values into a text, with the place of that text among the arguments.
const FORMATS: &[(&str, usize)] = &[("format!", 0), ("format_args!", 0), ("write!", 1), ("writeln!", 1)];

/// The words that have a plural of their own, besides those that take `s`, `es` or `ies`.
const PAIRS: &[(&str, &str)] = &[
    ("was", "were"),
    ("is", "are"),
    ("has", "have"),
    ("does", "do"),
    ("it", "them"),
    ("it", "they"),
    ("its", "their"),
    ("this", "these"),
    ("that", "those"),
];

/// How many steps a value is followed. A call takes one, and a local that is an argument or the value of
/// another local takes two.
const STEPS: usize = 4;

/// An `if` or `match` that gives the singular or the plural of a text.
struct Choice {
    span: Span,
    forms: (String, String),
}

/// Finds plural forms that are spliced into format text in the shipped parts of the file.
pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !file.path.starts_with("crates/") || !FORMATS.iter().any(|(name, _)| contains(&file.m, name.trim_end_matches('!').as_bytes())) {
        return vec![];
    }
    // Few files have such a choice, and the rest is only read for them.
    if choices(file.src, &file.m).is_empty() {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let code = Code { file, choices: choices(file.src, &m), all: callables(&m), m: &m };
    let mut found: BTreeMap<usize, Vec<Span>> = BTreeMap::new();
    for (at, name, _) in calls_at(&m, 0, m.len()) {
        let Some(&(_, text)) = FORMATS.iter().find(|(format, _)| *format == name) else { continue };
        // The `!` can have space before it.
        let open = skip_ws(&m, skip_ws(&m, at + name.len() - 1) + 1);
        let Some(close) = matching(&m, open) else { continue };
        for choice in code.spliced((open, close), text) {
            found.entry(choice).or_default().push((at, close));
        }
    }
    let hit = |(choice, uses): (usize, Vec<Span>)| {
        let Choice { span, forms: (one, other) } = &code.choices[choice];
        let line = file.lines.of(uses[0].0);
        let note = format!("`{one}` or `{other}` goes into the text on line {line}, so no whole sentence is there to translate");
        let mut hit = file.hit(span.0, Rule::SplicedPlural, "", note);
        hit.last = file.lines.of(span.1 - 1);
        // A new text can use a form that an older line gives.
        hit.gates.extend(uses.into_iter().flat_map(|(at, close)| file.lines.of(at)..=file.lines.of(close)));
        hit
    };
    found.into_iter().map(hit).collect()
}

/// The code that ships, with what the rule looks up in it.
struct Code<'a> {
    file: &'a File<'a>,
    m: &'a [u8],
    all: Vec<Callable>,
    choices: Vec<Choice>,
}

impl Code<'_> {
    /// Finds choices inserted into the format string at argument index `text`.
    fn spliced(&self, (open, close): Span, text: usize) -> Vec<usize> {
        let m = self.m;
        let args = split_args(m, open + 1, close);
        let Some(&template) = args.get(text) else { return vec![] };
        let sentence = literals_in(self.file.src, m, template.0, template.1).concat();
        if !sentence.contains(&b' ') {
            return vec![];
        }
        let sentence = String::from_utf8_lossy(&sentence);
        let (has_letters, names) = format_parts(&sentence);
        let given = args[text + 1..].iter().flat_map(|&arg| self.choice_of(named_value(m, arg).1, STEPS));
        // `{s}` is the argument `s = …` when there is one, and a local otherwise.
        let named: Vec<&[u8]> = args[text + 1..].iter().filter_map(|&arg| named_value(m, arg).0).collect();
        let inline = names.into_iter().filter(|name| !named.contains(&name.as_bytes()));
        let inline = inline.flat_map(|name| self.choice_behind(name, template.0, STEPS));
        let mut out: Vec<usize> = given.chain(inline).filter(|&choice| has_letters || !self.choices[choice].has_whole_forms()).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Finds all choices that the expression can give.
    fn choice_of(&self, span: Span, steps: usize) -> Vec<usize> {
        let (mut from, mut to) = unborrowed(self.m, span);
        // `(if … )` and `{ if … }` give the value inside them.
        while matches!(self.m.get(from), Some(b'(' | b'{')) && matching(self.m, from) == Some(to - 1) && !self.m[from..to].contains(&b';') {
            (from, to) = unborrowed(self.m, (from + 1, to - 1));
        }
        if let Some(own) = self.choices.iter().position(|choice| choice.span == (from, to)) {
            return vec![own];
        }
        let Some(steps) = steps.checked_sub(1) else { return vec![] };
        let (start, end) = name_at(self.m, from);
        if (start, end) == (from, to) {
            let Some(name) = std::str::from_utf8(&self.m[from..to]).ok().filter(|name| !KEYWORDS.contains(name)) else { return vec![] };
            return self.choice_behind(name, from, steps);
        }
        let Some((at, name)) = whole_call(self.m, (from, to)) else { return vec![] };
        let runs = called(self.file, &self.all, &name, at);
        runs.into_iter().filter_map(|own| value_of(self.m, &self.all[own])).flat_map(|value| self.choice_of(value, steps)).collect()
    }

    /// Finds all choices that the local `name` can hold at `at`.
    fn choice_behind(&self, name: &str, at: usize, steps: usize) -> Vec<usize> {
        let Some(steps) = steps.checked_sub(1) else { return vec![] };
        let Some(Source::Let(value)) = source(self.m, &self.all, name, at) else { return vec![] };
        self.choice_of(value, steps)
    }
}

impl Choice {
    /// Checks whether both forms have at least three words.
    fn has_whole_forms(&self) -> bool {
        [&self.forms.0, &self.forms.1].into_iter().all(|form| form.split_whitespace().nth(2).is_some())
    }
}

/// Splits a macro argument into its optional name and its value.
fn named_value(m: &[u8], (from, to): Span) -> (Option<&[u8]>, Span) {
    let (start, end) = name_at(m, from);
    let equals = skip_ws(m, end);
    if equals < to && is_assignment(m, equals) { (Some(&m[start..end]), (equals + 1, to)) } else { (None, (from, to)) }
}

/// Finds letters in literal format text and names in placeholders. Doubled braces are literal.
fn format_parts(mut text: &str) -> (bool, Vec<&str>) {
    let mut has_letters = false;
    let mut names = Vec::new();
    while let Some(brace) = text.find(['{', '}']) {
        has_letters |= text[..brace].chars().any(char::is_alphabetic);
        text = &text[brace..];
        if let Some(rest) = text.strip_prefix("{{").or_else(|| text.strip_prefix("}}")) {
            text = rest;
        } else if let Some((hole, rest)) = text.strip_prefix('{').and_then(|hole| hole.split_once('}')) {
            let name = hole.split_once(':').map_or(hole, |(name, _)| name).trim();
            if !name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit()) {
                names.push(name);
            }
            text = rest;
        } else {
            text = &text[1..];
        }
    }
    (has_letters || text.chars().any(char::is_alphabetic), names)
}

/// Finds every `if … else` and `match` that gives two forms of a text.
fn choices(src: &[u8], m: &[u8]) -> Vec<Choice> {
    let ifs = words(m, b"else", 0, m.len()).into_iter().filter_map(|at| if_choice(src, m, at));
    let binders = name_scopes::binders(m);
    let matches = words(m, b"match", 0, m.len()).into_iter().filter_map(|at| match_choice(src, m, binders.arms(), at));
    ifs.chain(matches).collect()
}

/// Finds the plural choice for the final `else` at `at`. The span covers the entire conditional.
fn if_choice(src: &[u8], m: &[u8], at: usize) -> Option<Choice> {
    let open = skip_ws(m, at + "else".len());
    let close = matching(m, open).filter(|_| m[open] == b'{')?;
    let mut texts = Vec::from_iter(whole_text(src, m, (open, close + 1)));
    let mut last = at;
    let start = loop {
        let (start, then) = if_before(m, last)?;
        texts.extend(whole_text(src, m, then));
        let before = m[..start].trim_ascii_end();
        if !ends_with_word(before, "else") {
            break start;
        }
        last = before.len() - "else".len();
    };
    Some(Choice { span: (start, close + 1), forms: forms_among(&texts)? })
}

/// Finds the first pair of texts that differ only in number.
fn forms_among(texts: &[&str]) -> Option<(String, String)> {
    texts.iter().enumerate().find_map(|(i, one)| texts[i + 1..].iter().find_map(|other| number_forms(one, other)))
}

/// Finds the `if` and its block before the `else` at `at`.
fn if_before(m: &[u8], at: usize) -> Option<(usize, Span)> {
    let close = m[..at].trim_ascii_end().len().checked_sub(1).filter(|&close| m[close] == b'}')?;
    let open = enclosing_open(m, close)?;
    let around = enclosing_open(m, open);
    let ifs = words(m, b"if", around.map_or(0, |open| open + 1), open);
    let own = ifs.into_iter().rev().find(|&start| enclosing_open(m, start) == around)?;
    Some((own, (open, close + 1)))
}

/// Finds the plural choice in the arms of the `match` at `at`. `arms` are those of all of `m`.
fn match_choice(src: &[u8], m: &[u8], arms: &[Arm], at: usize) -> Option<Choice> {
    let from = at + "match".len();
    let mut open = from;
    let close = loop {
        open = match m.get(open)? {
            b'{' => {
                let close = matching(m, open)?;
                if arms.iter().any(|arm| arm.owner.is_some_and(|(owner, _)| owner == open)) {
                    break close;
                }
                // `match { n } { … }` asks for the value of a block. A word starts other code after an empty `match`.
                let next = skip_ws(m, close + 1);
                if m.get(next).is_none_or(|&c| is_ident(c)) {
                    return None;
                }
                next
            }
            b'(' | b'[' => matching(m, open)? + 1,
            b';' | b',' | b')' | b']' | b'}' => return None,
            // The commas of `value::<u8, usize>(n)` and `<N as Of<u8, u8>>::count(n)` end nothing.
            _ => skip_turbofish(m, open).max(qualified_path_end(m, from, open)).max(open + 1),
        };
    };
    let mut arms = arms.iter().filter(|arm| arm.owner.is_some_and(|(owner, _)| owner == open)).peekable();
    let mut texts = Vec::new();
    while let Some(arm) = arms.next() {
        // Without a comma, a pattern such as `-1` can look like a continuation of the block.
        let end = arms.peek().map_or(arm.end, |next| arm.end.min(next.start));
        texts.extend(whole_text(src, m, (arm.arrow + 2, end)));
    }
    Some(Choice { span: (at, close + 1), forms: forms_among(&texts)? })
}

/// Reads a span that consists of a string literal, optionally wrapped in a block.
fn whole_text<'a>(src: &'a [u8], m: &[u8], (from, to): Span) -> Option<&'a str> {
    let start = skip_ws(m, from);
    let code = m.get(start..to)?.trim_ascii_end();
    if code.first() == Some(&b'{') {
        return matching(m, start).filter(|&close| close + 1 == start + code.len()).and_then(|close| whole_text(src, m, (start + 1, close)));
    }
    let open = code.iter().position(|&byte| byte == b'"')?;
    let hashes = match &code[..open] {
        [] => &[][..],
        [b'r', hashes @ ..] if hashes.iter().all(|&byte| byte == b'#') => hashes,
        _ => return None,
    };
    let inner = code[open + 1..].strip_suffix(hashes)?.strip_suffix(b"\"")?;
    if inner.contains(&b'"') {
        return None;
    }
    let body = start + open + 1;
    std::str::from_utf8(&src[body..body + inner.len()]).ok()
}

/// Returns both texts when their words differ only in number.
fn number_forms(a: &str, b: &str) -> Option<(String, String)> {
    // `""` and `"s"`, `" was"` and `"s were"`, `"y"` and `"ies"` go on from a word of the text.
    let goes_on = [a, b].iter().any(|text| text.is_empty() || text.starts_with(' ')) || matches!((a, b), ("y", "ies") | ("ies", "y"));
    let stem = if goes_on { "word" } else { "" };
    let (a_text, b_text) = (format!("{stem}{a}"), format!("{stem}{b}"));
    let (left, right): (Vec<&str>, Vec<&str>) = (a_text.split_whitespace().collect(), b_text.split_whitespace().collect());
    let differ: Vec<_> = left.iter().zip(&right).filter(|(one, other)| one != other).collect();
    let is_same_but_number = left.len() == right.len()
        && !differ.is_empty()
        && differ.iter().all(|(one, other)| {
            let (one, other) = trim_shared_punctuation(one, other);
            is_plural(one, other) || is_plural(other, one)
        });
    is_same_but_number.then(|| (a.to_owned(), b.to_owned()))
}

/// Removes matching punctuation from the end and start of both words.
fn trim_shared_punctuation<'a>(mut a: &'a str, mut b: &'a str) -> (&'a str, &'a str) {
    while a.as_bytes().last().is_some_and(|byte| byte.is_ascii_punctuation() && b.as_bytes().last() == Some(byte)) {
        a = &a[..a.len() - 1];
        b = &b[..b.len() - 1];
    }
    while a.as_bytes().first().is_some_and(|byte| byte.is_ascii_punctuation() && b.as_bytes().first() == Some(byte)) {
        a = &a[1..];
        b = &b[1..];
    }
    (a, b)
}

/// Checks whether `many` is the plural of `one`. Words of one or two letters can be units such as `m` and `ms`.
fn is_plural(one: &str, many: &str) -> bool {
    let regular = || {
        let ending = many.strip_prefix(one).is_some_and(|end| matches!(end, "s" | "es"));
        one.chars().count() > 2
            && one.chars().all(char::is_alphabetic)
            && (ending || one.strip_suffix('y').is_some_and(|stem| many == format!("{stem}ies")))
    };
    PAIRS.contains(&(one, many)) || regular()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    /// Runs the lint and returns the hits from this rule.
    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "spliced-plural").collect()
    }

    /// Returns the line of each hit in a function with `body`.
    fn lines(body: &str) -> Vec<usize> {
        hits_in("crates/x/src/lib.rs", &format!("fn note(n: usize) -> String {{\n{body}\n}}\n")).iter().map(|h| h.line).collect()
    }

    /// Checks that plural fragments in format text are reported.
    #[test]
    fn a_form_that_goes_into_a_sentence_is_reported() {
        for body in [
            r#"format!("{n} page{} left out", if n == 1 { "" } else { "s" })"#,
            r#"format!("{n} page{} left out", if n == 1 { " was" } else { "s were" })"#,
            r#"format!("{n} entr{} left out", if n == 1 { "y" } else { "ies" })"#,
            r#"format!("{n} pages {} left out", if n != 1 { "were" } else { "was" })"#,
            r#"format!("Count: {n} {}", if n == 1 { "(was, page.)" } else { "(were, pages.)" })"#,
            r##"format!("{n} {}", if n == 1 { r"page" } else { r#"pages"# })"##,
            r#"format!("{n} page{s} left out", s = if n == 1 { "" } else { "s" })"#,
            r#"format!("{n} {} left out", if n == 0 { "none" } else if n == 1 { "page was" } else { "pages were" })"#,
            r#"format!("{n} {} left out", if n == 1 { "page" } else if n > 1 { "pages" } else { "nothing" })"#,
            r#"format!("{n} {}", match n { 1 => "entry", _ => "entries" })"#,
            r#"format!("{n} {}", match n { 1 => { "entry" }, _ => { "entries" } })"#,
            // A value in parentheses or in a block, and a block that `match` asks for.
            r#"format!("{n} page{} left out", (if n == 1 { "" } else { "s" }))"#,
            r#"format!("{n} page{} left out", { if n == 1 { "" } else { "s" } })"#,
            r#"format!("{n} page{} left out", &({ (if n == 1 { "" } else { "s" }) }))"#,
            r#"let s = |n: usize| (if n == 1 { "" } else { "s" }); format!("{n} page{} left out", s(n))"#,
            r#"format!("{n} {} left out", match { n } { 1 => "page", _ => "pages" })"#,
            r#"format!("{n} {} left out", match { n }.min(2) { 1 => "page", _ => "pages" })"#,
            r#"format!("{n} {}", match value::<u8, usize>(n) { 1 => "page", _ => "pages" })"#,
            r#"format!("{n} {}", match <N as Of<u8, u8>>::count(n) { 1 => "page", _ => "pages" })"#,
            r#"format!("{n} {}", match n << 1 { 2 => "page", _ => "pages" })"#,
            r#"format!("{n} {}", match n as isize { 1 => { "page" } -1 => { "pages" } _ => { "other" } })"#,
            r#"let detail = if n == 1 { "The page was skipped" } else { "The pages were skipped" }; format!("{{Import}} {detail}")"#,
            r#"let pages = if n == 1 { "page" } else { "pages" }; format!("{n} {pages} left out")"#,
            r#"let pages = if n == 1 { "page" } else { "pages" }; format!("{n} {:>9} left out", pages)"#,
            r#"let s = |n: usize| if n == 1 { "" } else { "s" }; format!("{n} page{} left out", s(n))"#,
            r#"format_args!("{n} page{} left out", if n == 1 { "" } else { "s" }).to_string()"#,
            r#"let mut out = String::new(); writeln!(out, "{n} page{} left out", if n == 1 { "" } else { "s" }).unwrap(); out"#,
            r#"let mut out = String::new(); write!(out,"{n} page{} left out", if n == 1 { "" } else { "s" }).unwrap(); out"#,
        ] {
            assert_eq!(lines(body), [2], "{body}");
        }
    }

    /// Checks that two calls using the same plural choice produce one hit.
    #[test]
    fn a_function_that_gives_the_form_is_reported_once() {
        let src = r#"fn s(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}
fn pages(n: usize) -> String {
    let end = s(n);
    format!("{n} page{end} left out")
}
fn boards(n: usize) -> String {
    format! (
        "{n} artboard{} left out",
        s(n)
    )
}
"#;
        let found = hits_in("crates/x/src/lib.rs", src);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [2]);
        // A new sentence that uses the function counts as a change to the hit.
        assert!(touches(&found[0], Some(&[11].into())) && !touches(&found[0], Some(&[4].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("[spliced-plural]") && failed.contains("two whole sentences"), "{failed}");
        let allowed = src.replace("    if n", "    // test-lint: allow spliced-plural the text is not shown\n    if n");
        assert_ne!(allowed, src);
        assert_eq!(hits_in("crates/x/src/lib.rs", &allowed), []);
    }

    /// Checks that each definition of a helper selected by `cfg` gets a hit.
    #[test]
    fn both_cfg_definitions_that_give_forms_are_reported() {
        let src = r#"#[cfg(feature = "preview")]
fn label(n: usize) -> &'static str {
    if n == 1 { "page" } else { "pages" }
}
#[cfg(not(feature = "preview"))]
fn label(n: usize) -> &'static str {
    if n == 1 { "sheet" } else { "sheets" }
}
fn note(n: usize) -> String {
    let form = label(n);
    format!("{n} {form} left out")
}
"#;
        let found = hits_in("crates/x/src/lib.rs", src);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [3, 7]);
    }

    /// Checks that complete messages and unrelated text pass the lint.
    #[test]
    fn whole_sentences_and_other_texts_are_not_reported() {
        for body in [
            r#"if n == 1 { format!("{n} page was left out") } else { format!("{n} pages were left out") }"#,
            r#"let detail = if n == 1 { "The page was skipped" } else { "The pages were skipped" }; format!("{path}: {{{detail}}}")"#,
            r#"let label = if n == 1 { "Delete Guide" } else { "Delete Guides" }; label.to_string()"#,
            r#"format!("{n} {}", if n == 1 { "m" } else { "ms" })"#,
            r#"format!("{n} {} left out", if n == 1 { "page" } else { "artboards" })"#,
            r#"format!("{n} {} left out", { log(if n == 1 { "page" } else { "pages" }); other })"#,
            r#"format!("ui.{}", if n == 1 { "layer" } else { "layers" })"#,
            r#"let pages = if n == 1 { "page" } else { "pages" }; log(pages); let pages = "all"; format!("{n} {pages} left out")"#,
            r#"let pages = if n == 1 { "page" } else { "pages" }; log(pages); format!("{n} {{pages}} left out")"#,
            r#"let pages = if n == 1 { "page" } else { "pages" }; log(pages); format!("{n} {pages} left out", pages = "of them")"#,
        ] {
            assert_eq!(lines(body), Vec::<usize>::new(), "{body}");
        }
    }

    /// Checks that the rule only reads code that ships in crates.
    #[test]
    fn only_the_code_of_crates_that_ships_is_read() {
        let src = "fn note(n: usize) -> String {\n    format!(\"{n} page{} left out\", if n == 1 { \"\" } else { \"s\" })\n}\n";
        assert_eq!(hits_in("crates/x/src/lib.rs", src).len(), 1);
        for path in ["xtask/src/size.rs", "crates/x/src/tests.rs", "crates/x/examples/show.rs"] {
            assert_eq!(hits_in(path, src), [], "{path}");
        }
        assert_eq!(hits_in("crates/x/src/lib.rs", &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
    }
}
