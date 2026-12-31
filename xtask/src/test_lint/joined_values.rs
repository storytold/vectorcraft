//! The `joined-values` rule: a message with two values side by side.
//!
//! The app finds the translation of a message by its text: the row
//! `need more than {limit} of them: {list}` matches the English message, and the words between the values
//! tell where each value ends. Nothing tells where `{list}` ends in `{list}{more}`, so the catalogs leave
//! out a row with two placeholders side by side, and the message stays in English in every language. The
//! interface's tests find such a message only when they run.
//!
//! In the code of `crates` that ships, the rule reports the text of a `format!` with two placeholders side
//! by side and three words or more besides them, on one line. A placeholder with the name of a constant
//! (`{NOTE_PREFIX}{why}`) is text that the message always has, so it is no value here. Text with a `<`
//! or `=` is markup or code and is not read, and neither is text that starts or ends as a part of
//! another one.
//!
//! The rule does not look at where the text goes. It does not find a value beside the text of another
//! `format!`, or placeholders that stand side by side in a string that is not the text of a `format!`. Raw
//! strings (`r"…"`) hold markup, paths and JSON in this repository, and it does not read them.

use super::loops::shipped;
use super::{File, Hit, Rule, calls_at, contains, literals_in, matching, norm, skip_ws, split_args, unescape};

/// The fewest words that a message has besides its values.
const MIN_WORDS: usize = 3;

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !file.path.starts_with("crates/") || !contains(file.src, b"}{") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let mut hits = vec![];
    for (at, _, _) in calls_at(&m, 0, m.len()).into_iter().filter(|(_, name, _)| name == "format!") {
        let bang = skip_ws(&m, at + "format".len());
        let open = skip_ws(&m, bang + 1);
        let Some(close) = matching(&m, open) else { continue };
        let Some(&(from, to)) = split_args(&m, open + 1, close).first() else { continue };
        if norm(&m[from..to]) != "\"\"" {
            continue;
        }
        let Some(text) = literals_in(file.src, &m, from, to).first().map(|text| unescape(&String::from_utf8_lossy(text))) else { continue };
        let Some((left, right)) = side_by_side(&text) else { continue };
        let mut hit = file.hit(at, Rule::JoinedValues, "", format!("no translation can match a message with `{{{left}}}{{{right}}}`"));
        hit.last = file.lines.of(to);
        hits.push(hit);
    }
    hits
}

/// The names of the first two placeholders side by side in the message `text`, or `None` when it has none
/// or is no message.
fn side_by_side(text: &str) -> Option<(&str, &str)> {
    let piece = text.starts_with([' ', ',', ';', '.']) || text.ends_with([' ', '(']);
    if piece || text.contains(['<', '=', '\n']) {
        return None;
    }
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
            let value = Some(name).filter(|name| !is_constant(name));
            found = found.or(before.zip(value));
            (before, rest) = (value, tail);
            words.push(' ');
        } else {
            words.push(c);
            (before, rest) = (None, &rest[c.len_utf8()..]);
        }
    }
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
    use super::{Hit, side_by_side};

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
}
