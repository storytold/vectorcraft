//! The part of the `catalog-rows` step that looks up the messages which the interface's tests expect of a crate.
//!
//! The tests of [`I18N_TESTS`] scan the sources for the messages that the app shows, and some of them name a
//! message with the crate that has to give it: `message_literals_in(&["color"])` has to hold
//! `the color book is cut short`. The scans read the strings of the sources. Such a test fails when a part of the
//! message comes from a local, when the message is spelled another way and when it moves to another crate, and it
//! runs in the shards.
//!
//! The step reads the texts that the tests write out for the functions of [`SCANS`], also through a local and in the
//! lists that a loop goes through, and looks for each one among the strings in the code of its crate that ships. A
//! string gives the text of its catalog row: a placeholder without its format, or doubled braces when it is no
//! format string, and the text of a constant for its name in braces. The strings of a `concat!` count as one.
//!
//! A text that a test takes from a constant of another crate is not looked up, and neither is one that a test expects
//! to be absent (`!engine.contains(text)`). The step does not tell whether a scan reads the place where the string
//! stands. The test itself does.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use super::catalog_rows::{I18N_TESTS, Source, Value, doubled, template};
use super::flow::{Span, arguments, plain_let, receiver, unborrowed};
use super::{
    TestFn, calls_at, contains, enclosing_open, in_regions, is_ident, is_test_file, matching, norm, parallel, read_all, skip_ws, split_args,
    statement_end, test_regions, tests_in, unescape, words,
};

/// The other tests of the interface's catalogs.
const MORE_TESTS: &str = "crates/ui-egui/src/i18n/tests/";

/// The functions of those tests that give the messages of the crates named in an array.
const SCANS: &[&str] = &["message_literals_in", "warning_literals_in"];

/// How many texts of the constants with one name are tried in its place.
const MOST_TEXTS: usize = 8;

/// A text that a test expects among the messages of a crate.
#[derive(Debug, PartialEq, Eq)]
struct Expected {
    /// The file and the name of the test.
    test: (String, String),
    /// The name of the crate's folder in `crates`.
    krate: String,
    text: String,
    /// It is a whole message, and not a part of one.
    whole: bool,
}

/// Fails when no string of a crate gives a message that a test expects of it. `files` are the files of the tree at
/// `root`.
pub(super) fn check(root: &Path, files: &[String]) -> Result<(), String> {
    let tests: Vec<String> = files.iter().filter(|path| *path == I18N_TESTS || path.starts_with(MORE_TESTS)).cloned().collect();
    let expected: Vec<Expected> = read_all(root, &tests)?.iter().flat_map(|(path, src)| expected(&Source::new(path, src))).collect();
    if expected.is_empty() {
        return Err(format!("catalog-rows: no test in {I18N_TESTS} or {MORE_TESTS} names a message of a crate: change `SCANS` of {}", file!()));
    }
    let crates: BTreeSet<&str> = expected.iter().map(|e| e.krate.as_str()).collect();
    let read = |path: &String| krate(path).is_some_and(|krate| crates.contains(krate)) && !is_test_file(path);
    let sources: Vec<String> = files.iter().filter(|path| read(path)).cloned().collect();
    let missing = missing(&expected, &read_all(root, &sources)?);
    if missing.is_empty() {
        println!("catalog-rows: the crates have strings for the {} messages that tests expect of them", expected.len());
        return Ok(());
    }
    let lines: Vec<String> = missing.iter().map(|e| format!("  {:?} ({}, test `{}`): crates/{}", e.text, e.test.0, e.test.1, e.krate)).collect();
    Err(format!(
        "catalog-rows: {} message(s) that a test expects of a crate and that no string there gives:\n{}\nThe tests read the strings of the sources. Write the whole message in one string, where a constant can stand in the braces and the end of a sentence in a local cannot. When the text of a message changes, change it in the test too.",
        missing.len(),
        lines.join("\n")
    ))
}

/// The crate whose sources the file at `path` belongs to.
fn krate(path: &str) -> Option<&str> {
    let (krate, file) = path.strip_prefix("crates/")?.split_once("/src/")?;
    file.ends_with(".rs").then_some(krate)
}

/// The messages that the tests of `source` write out for one crate.
fn expected(source: &Source) -> Vec<Expected> {
    let m = &source.m;
    let mut found = vec![];
    for t in tests_in(m) {
        let scans = calls_at(m, t.open, t.close).into_iter().filter(|(_, name, method)| !method && SCANS.contains(&name.as_str()));
        for (at, ..) in scans {
            let Some(&crates) = arguments(m, at).first() else { continue };
            let [krate] = items(m, crates)[..] else { continue };
            let krate = held(source, &t, krate);
            for (text, whole) in asked(m, &t, at) {
                let named = pairs(&krate, &held(source, &t, text)).into_iter();
                let test = (source.path.to_owned(), t.name.clone());
                found.extend(named.map(|(krate, text)| Expected { test: test.clone(), krate, text, whole }));
            }
        }
    }
    found
}

/// The items of the array that is all of `span`.
fn items(m: &[u8], span: Span) -> Vec<Span> {
    let (from, to) = unborrowed(m, span);
    if m.get(from) == Some(&b'[') && matching(m, from).is_some_and(|close| close + 1 == to) { split_args(m, from + 1, to - 1) } else { vec![] }
}

/// Where the value of the local starts that `span` of the test names: the last one of that name in the blocks around it.
fn local_value(m: &[u8], t: &TestFn, (from, to): Span) -> Option<usize> {
    let named = |at: usize| plain_let(m, at).filter(|(name, value)| m[from..to] == *name.as_bytes() && value.1 <= from);
    let is_around = |at: usize| enclosing_open(m, at).and_then(|open| matching(m, open)).is_some_and(|close| from < close);
    words(m, b"let", t.open, from).into_iter().rev().find(|&at| named(at).is_some() && is_around(at)).and_then(named).map(|(_, value)| value.0)
}

/// The texts that the test looks for in what the scan at `at` gives, in the same expression or through a local, each
/// with whether it is a whole message.
fn asked(m: &[u8], t: &TestFn, at: usize) -> Vec<(Span, bool)> {
    let of_scan = |span: Span| span.0 == at || local_value(m, t, span) == Some(at);
    let mut found = vec![];
    for (place, name, _) in calls_at(m, t.open, t.close).into_iter().filter(|(_, _, method)| *method) {
        let Some(&argument) = arguments(m, place).first() else { continue };
        let (from, to) = receiver(m, place);
        // `assert!(!messages.contains(text))` expects that no string gives the text.
        if m[..from].trim_ascii_end().ends_with(b"!") {
            continue;
        }
        if name == "contains" && of_scan((from, to)) {
            found.push((argument, true));
        } else if name == "any" && m[from..to].strip_suffix(b".iter()").is_some_and(|scan| of_scan((from, from + scan.len()))) {
            // `engine.iter().any(|m| m.contains(part))`
            let inner = calls_at(m, argument.0, argument.1).into_iter().find(|(_, name, method)| *method && name == "contains");
            found.extend(inner.and_then(|(inner, ..)| arguments(m, inner).first().copied()).map(|part| (part, false)));
        }
    }
    found
}

/// What an expression of a test stands for.
enum Held {
    One(Value),
    /// The value in each pass of the loop that starts here.
    Each(usize, Vec<Value>),
}

/// What the expression `span` of the test stands for: a value that is written there, the one of a local, or those
/// that a loop takes from a list.
fn held(source: &Source, t: &TestFn, span: Span) -> Held {
    let m = &source.m;
    let (from, to) = unborrowed(m, span);
    if from == to || !m[from..to].iter().all(|&c| is_ident(c)) {
        return Held::One(source.read(from, to));
    }
    let loops = words(m, b"for", t.open, from).into_iter().rev();
    if let Some((at, values)) = loops.into_iter().find_map(|at| Some((at, each(source, t, at, (from, to))?))) {
        return Held::Each(at, values);
    }
    let name = String::from_utf8_lossy(&m[from..to]).into_owned();
    Held::One(source.value(&name, Some(&t.name)).unwrap_or(Value::Other(name)))
}

/// The value of the name at `place` in each pass of the `for` at `at`, when it is in the body, the loop binds it and
/// the list is written out.
fn each(source: &Source, t: &TestFn, at: usize, place: Span) -> Option<Vec<Value>> {
    let m = &source.m;
    let name = &m[place.0..place.1];
    let open = at + m[at..place.0].iter().position(|&c| c == b'{')?;
    matching(m, open).filter(|&close| place.0 < close)?;
    let of = *words(m, b"in", at, open).first()?;
    let pattern = unborrowed(m, (at + "for".len(), of));
    let field = if m[pattern.0..pattern.1] == *name {
        None
    } else {
        let fields = if m[pattern.0] == b'(' { split_args(m, pattern.0 + 1, pattern.1 - 1) } else { vec![] };
        Some(fields.into_iter().map(|field| unborrowed(m, field)).position(|(from, to)| m[from..to] == *name)?)
    };
    let (from, to) = unborrowed(m, (of + "in".len(), open));
    let list = [&b".into_iter()"[..], b".iter()"].iter().find_map(|end| m[from..to].strip_suffix(*end)).unwrap_or(&m[from..to]);
    let value = if list.iter().all(|&c| is_ident(c)) {
        source.value(&String::from_utf8_lossy(list), Some(&t.name)).ok()?
    } else {
        source.read(from, from + list.len())
    };
    let Value::List(rows) = value else { return None };
    let Some(field) = field else { return Some(rows) };
    let fields = rows.into_iter().map(|row| match row {
        Value::List(fields) => fields.into_iter().nth(field),
        _ => None,
    });
    fields.collect()
}

/// The crates and the texts that belong together, as far as both are written out.
fn pairs(krate: &Held, text: &Held) -> Vec<(String, String)> {
    let both = |krate: &Value, text: &Value| match (krate, text) {
        (Value::Text(krate), Value::Text(text)) => Some((krate.clone(), text.clone())),
        _ => None,
    };
    match (krate, text) {
        (Held::One(krate), Held::One(text)) => both(krate, text).into_iter().collect(),
        (Held::One(krate), Held::Each(_, texts)) => texts.iter().filter_map(|text| both(krate, text)).collect(),
        (Held::Each(of, crates), Held::Each(at, texts)) if of == at => {
            crates.iter().zip(texts).filter_map(|(krate, text)| both(krate, text)).collect()
        }
        (Held::Each(..), _) => vec![],
    }
}

/// The messages of `expected` that no string in the `sources` of its crate gives.
fn missing<'e>(expected: &'e [Expected], sources: &[(String, String)]) -> Vec<&'e Expected> {
    let given = parallel::map(sources, |(path, src)| given(path, src, expected));
    let mut found: BTreeSet<usize> = given.iter().flat_map(|file| file.found.iter().copied()).collect();
    let mut constants: HashMap<(&str, &str), Vec<&str>> = HashMap::new();
    for ((path, _), file) in sources.iter().zip(&given) {
        for (name, text) in &file.constants {
            constants.entry((krate(path).unwrap_or_default(), name)).or_default().push(text);
        }
    }
    for ((path, _), file) in sources.iter().zip(&given) {
        let krate = krate(path).unwrap_or_default();
        // A constant of the file itself counts before those of the crate.
        let texts = |name: &str| {
            let own: Vec<&str> = file.constants.iter().filter(|(own, _)| own == name).map(|(_, text)| text.as_str()).collect();
            if own.is_empty() { constants.get(&(krate, name)).cloned().unwrap_or_default() } else { own }
        };
        for text in file.named.iter().flat_map(|text| filled(text, texts)) {
            found.extend(given_by(krate, &text, expected));
        }
    }
    expected.iter().enumerate().filter(|(at, _)| !found.contains(at)).map(|(_, e)| e).collect()
}

/// What the strings of a file give.
struct Given {
    /// The messages that they give, by their place in the list of the expected ones.
    found: Vec<usize>,
    /// The strings with the name of a constant in braces.
    named: Vec<String>,
    /// The names and the texts of the constants that are strings.
    constants: Vec<(String, String)>,
}

fn given(path: &str, src: &str, expected: &[Expected]) -> Given {
    let source = Source::new(path, src);
    let regions = test_regions(path, &source.m, &tests_in(&source.m));
    let strings = strings(&source, &regions);
    let krate = krate(path).unwrap_or_default();
    let found = strings.iter().flat_map(|text| given_by(krate, text, expected)).collect();
    let named = strings.into_iter().filter(|text| text.split('{').skip(1).any(|rest| constant(rest).is_some())).collect();
    Given { found, named, constants: constants(&source, &regions) }
}

/// The strings outside the test code in `regions`, with each `concat!` of strings as one.
fn strings(source: &Source, regions: &[Span]) -> Vec<String> {
    let m = &source.m;
    let calls = if contains(m, b"concat!") { calls_at(m, 0, m.len()) } else { vec![] };
    let calls = calls.into_iter().filter(|(at, name, _)| name == "concat!" && !in_regions(regions, *at));
    let joined = calls.filter_map(|(at, ..)| {
        let close = matching(m, skip_ws(m, skip_ws(m, at + "concat".len()) + 1))?;
        match source.read(at, close + 1) {
            Value::Text(text) => Some(((at, close), text)),
            _ => None,
        }
    });
    let (joined, mut found): (Vec<Span>, Vec<String>) = joined.unzip();
    let quotes: Vec<usize> = (0..m.len()).filter(|&at| m[at] == b'"').collect();
    let literal = |&[open, close]: &[usize; 2]| {
        let hashes = m[..open].iter().rev().take_while(|&&c| c == b'#').count();
        let text = source.src.get(open + 1..close).filter(|_| !in_regions(regions, open) && !in_regions(&joined, open))?;
        Some(if m[..open - hashes].ends_with(b"r") { text.to_owned() } else { unescape(text) })
    };
    found.extend(quotes.as_chunks::<2>().0.iter().filter_map(literal));
    found
}

/// The names and the texts of the constants outside the test code in `regions` that are strings.
fn constants(source: &Source, regions: &[Span]) -> Vec<(String, String)> {
    let m = &source.m;
    let read = |at: usize| {
        let from = skip_ws(m, at + "const".len());
        let to = from + m[from..].iter().take_while(|&&c| is_ident(c)).count();
        let end = statement_end(m, to);
        let equals = to + m[to..end].iter().position(|&c| c == b'=')?;
        if !matches!(norm(&m[to..equals]).as_str(), ":&str" | ":&'staticstr") {
            return None;
        }
        match source.read(equals + 1, end) {
            Value::Text(text) => Some((source.src.get(from..to)?.to_owned(), text)),
            _ => None,
        }
    };
    words(m, b"const", 0, m.len()).into_iter().filter(|&at| !in_regions(regions, at)).filter_map(read).collect()
}

/// The places in `expected` of the messages that `text`, a string of `krate`, gives.
fn given_by(krate: &str, text: &str, expected: &[Expected]) -> Vec<usize> {
    let rows = if text.contains(['{', '}']) { vec![template(text), doubled(text)] } else { vec![text.to_owned()] };
    let gives = |e: &Expected| e.krate == krate && rows.iter().any(|row| if e.whole { *row == e.text } else { row.contains(&e.text) });
    expected.iter().enumerate().filter(|(_, e)| gives(e)).map(|(at, _)| at).collect()
}

/// The name of the constant that `rest`, the text after a `{`, starts with, and what follows its `}`.
fn constant(rest: &str) -> Option<(&str, &str)> {
    rest.split_once('}').filter(|(name, _)| name.len() > 2 && name.bytes().all(|c| c.is_ascii_uppercase() || c == b'_'))
}

/// `text` with one of the `texts` of each constant that it names in braces, in every combination.
fn filled<'t>(text: &str, texts: impl Fn(&str) -> Vec<&'t str>) -> Vec<String> {
    let mut all = vec![String::new()];
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('{') {
        let named = constant(after).map(|(name, after)| (texts(name), after)).filter(|(texts, _)| !texts.is_empty());
        let (added, after) = named.map_or_else(
            || (vec!["{".to_owned()], after),
            |(texts, after)| (texts.iter().take(MOST_TEXTS).map(|text| doubled(text)).collect(), after),
        );
        all = all.iter().flat_map(|start| added.iter().map(move |text| format!("{start}{before}{text}"))).collect();
        rest = after;
    }
    all.into_iter().map(|start| start + rest).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TESTS: &str = r##"
#[test]
fn listed_warnings() {
    let reported = reported_messages();
    let listed = [
        ("cad", "gradients are written as one color"),
        ("engine", vectorcraft_engine::cmd::WARNING),
        ("eps-read", concat!("the file's layers weren't read ({why}): ", "they come from its PDF part")),
    ];
    for (krate, warning) in listed {
        assert!(warning_literals_in(&[krate]).contains(warning), "{krate}: {warning}");
        assert!(reported.contains(warning), "the report skips {krate}: {warning}");
    }
}
#[test]
fn named_messages() {
    let recovery = "{saving} failed: {e}";
    assert!(message_literals_in(&["ui-egui"]).contains(recovery), "the scan skips {recovery:?}");
    assert!(message_literals_in(&["js"]).contains("regular expression too large") && others.contains("a text of no crate"));
    assert!(message_literals_in(MESSAGE_CRATES).contains("a text of any crate"));
    let engine = message_literals_in(&["engine"]);
    for m in ["page {page} has {n} page", "page {page} has {n} pages"] {
        assert!(engine.contains(m), "{m}");
    }
    for part in ["writes {n} other files"].iter() {
        assert!(engine.iter().any(|m| m.contains(part)), "{part}");
    }
    assert!(!engine.contains("a message that no string may give"));
    assert!(!message_literals_in(&["js"]).iter().any(|m| m.contains("a part that no string may give")));
    {
        let engine = message_literals_in(&["render"]);
        assert!(engine.contains("the picture is cut short"));
    }
    assert!(engine.contains("the file is cut short"));
    let engine = message_literals_in(&["color"]);
    assert!(engine.contains("the color book is cut short"));
}
"##;

    fn expect(krate: &str, text: &str, whole: bool) -> Expected {
        Expected { test: (I18N_TESTS.to_owned(), "named_messages".to_owned()), krate: krate.to_owned(), text: text.to_owned(), whole }
    }

    /// Whether the sources, as (path, source), give `text` as a message of `eps-read`.
    fn gives(text: &str, sources: &[(&str, &str)]) -> bool {
        let sources: Vec<(String, String)> = sources.iter().map(|(path, src)| (path.to_string(), src.to_string())).collect();
        missing(&[expect("eps-read", text, true)], &sources).is_empty()
    }

    const EPS: &str = "crates/eps-read/src/layers.rs";
    const FROM_PDF: &str = "the file's layers weren't read ({why}): they come from its PDF part";

    #[test]
    fn the_messages_that_tests_write_out_are_read_with_their_crates() {
        let found = expected(&Source::new(I18N_TESTS, TESTS));
        let shown: Vec<_> = found.iter().map(|e| (e.test.1.as_str(), e.krate.as_str(), e.text.as_str(), e.whole)).collect();
        assert_eq!(
            shown,
            [
                ("listed_warnings", "cad", "gradients are written as one color", true),
                ("listed_warnings", "eps-read", FROM_PDF, true),
                ("named_messages", "ui-egui", "{saving} failed: {e}", true),
                ("named_messages", "js", "regular expression too large", true),
                ("named_messages", "engine", "page {page} has {n} page", true),
                ("named_messages", "engine", "page {page} has {n} pages", true),
                ("named_messages", "engine", "writes {n} other files", false),
                ("named_messages", "engine", "the file is cut short", true),
                ("named_messages", "render", "the picture is cut short", true),
                ("named_messages", "color", "the color book is cut short", true),
            ]
        );
        let real = |path: &str| std::fs::read_to_string(crate::root().join(path)).unwrap();
        let warnings = format!("{MORE_TESTS}warnings.rs");
        for (path, krate) in [(I18N_TESTS, "ui-egui"), (I18N_TESTS, "text-import"), (warnings.as_str(), "svg"), (warnings.as_str(), "metafile")] {
            let src = real(path);
            assert!(expected(&Source::new(path, &src)).iter().any(|e| e.krate == krate), "{path}: {krate}");
        }
    }

    #[test]
    fn a_message_with_a_part_in_a_local_is_missing() {
        let local = "fn f() {\n    let now = \"they come from its PDF part\";\n    notes.push(format!(\"the file's layers weren't read ({why}): {now}\"));\n}\n";
        assert!(!gives(FROM_PDF, &[(EPS, local)]));
        let whole = "fn f() {\n    notes.push(format!(\"the file's layers weren't read ({why}): they come from its PDF part\"));\n}\n";
        assert!(gives(FROM_PDF, &[(EPS, whole)]));
        for (path, src) in [
            ("crates/eps/src/layers.rs", whole.to_owned()),
            ("crates/eps-read/src/layers/tests.rs", whole.to_owned()),
            (EPS, whole.replace("weren't read", "could not be read")),
            (EPS, format!("#[cfg(test)]\nmod tests {{\n{whole}}}\n")),
            (EPS, whole.replace("notes.push", "// notes.push")),
            (EPS, whole.replace("{why}", "{reason}")),
            (EPS, format!("const NOTE: &str = concat!(\"{FROM_PDF}\", \", without its hidden layers\");\n")),
        ] {
            assert!(!gives(FROM_PDF, &[(path, &src)]), "{path}: {src}");
        }
    }

    #[test]
    fn a_string_gives_a_message_in_each_form_that_the_scans_read() {
        let constant = "const FROM_PDF_PART: &str = \"they come from its PDF part\";\nfn f() {\n    notes.push(format!(\"the file's layers weren't read ({why:?}): {FROM_PDF_PART}\"));\n}\n";
        assert!(gives(FROM_PDF, &[(EPS, constant)]));
        let (declared, used) = constant.split_at(constant.find("fn f").unwrap());
        assert!(gives(FROM_PDF, &[(EPS, used), ("crates/eps-read/src/notes.rs", declared)]), "a constant of the crate");
        assert!(!gives(FROM_PDF, &[(EPS, used), ("crates/eps/src/notes.rs", declared)]), "a constant of another crate");
        for src in [
            "const NOTE: &str = concat!(\"the file's layers weren't read ({why}): \", \"they come from its PDF part\");\n",
            "const NOTE: &str = \"the file's layers weren't read ({why}): \\\n    they come from its PDF part\";\n",
            "const NOTE: &str = r\"the file's layers weren't read ({why}): they come from its PDF part\";\n",
        ] {
            assert!(gives(FROM_PDF, &[(EPS, src)]), "{src}");
        }
        assert!(gives("turn on {{one}} side of {_1}", &[(EPS, "fn f() { bad(format!(\"turn on {{one}} side of {}\", n)) }")]));
        assert!(gives("turn on {{one}} side", &[(EPS, "fn f() { bad(\"turn on {one} side\") }")]));
        let part = [expect("eps-read", "writes {n} other files", false)];
        let source = |src: &str| [(EPS.to_owned(), src.to_owned())];
        assert!(missing(&part, &source("fn f() { bad(format!(\"`{name}` writes {n} other files with it\")) }")).is_empty());
        assert_eq!(missing(&part, &source("fn f() { bad(format!(\"`{name}` writes {n} files with it\")) }")).len(), 1);
    }
}
