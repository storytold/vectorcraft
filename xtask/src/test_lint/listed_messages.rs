//! The part of the `catalog-rows` step that looks up the messages which the interface's tests expect of a crate.
//!
//! The tests of [`I18N_TESTS`] scan the sources for the messages that the app shows, and some of them name a
//! message with the crate that has to give it: `message_literals_in(&["color"])` has to hold
//! `the color book is cut short`. The scans read the strings of the sources. Such a test fails when a part of the
//! message comes from a local, when the message is spelled another way and when it moves to another crate, and it
//! runs in the shards.
//!
//! The step reads the texts that an `assert!` looks for in what a function of [`SCANS`] gives: a whole message
//! (`messages.contains(text)`) or a part of one (`messages.iter().any(|m| m.contains(part))`). The scan, its crate and
//! the text can each be written there or come through a local or a list that a loop goes through, and a name stands for
//! what binds it at that place. The step looks for each text among the strings in the code of its crate that ships. A
//! string gives the text of its catalog row: a placeholder without its format, or doubled braces when it is no
//! format string, and the text of a constant for its name in braces. The strings of a `concat!` count as one.
//!
//! A text that a test takes from a constant of another crate is not looked up, and neither is one in a condition that
//! can hold without it (`!`, `||` or a comparison), or one that comes through a `let mut`. An `assert!` in a branch
//! counts as one that always runs. The step does not tell
//! whether a scan reads the place where the string stands, or whether code fills in the placeholders of the string. The
//! test itself does.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use super::asserted::{asserted_in, parts};
use super::catalog_rows::{I18N_TESTS, Source, Value, doubled, template};
use super::flow::{self, Callable, Span, arguments, bare, binding, callables, receiver, unborrowed, whole_call};
use super::loops::is_word;
use super::{
    block_tail, calls_at, closure_body_start, closure_params_end, contains, in_regions, is_ident, is_test_file, loop_body, matching, name_byte, norm,
    parallel, read_all, skip_turbofish, skip_ws, split_args, statement_end, test_regions, tests_in, unescape, words,
};

/// The other tests of the interface's catalogs.
const MORE_TESTS: &str = "crates/ui-egui/src/i18n/tests/";

/// The functions of those tests that give the messages of the crates named in an array.
const SCANS: &[&str] = &["message_literals_in", "warning_literals_in"];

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
    let mut tests = tests_in(m);
    tests.retain(|t| SCANS.iter().any(|scan| contains(&m[t.open..t.close], scan.as_bytes())));
    if tests.is_empty() {
        return vec![];
    }
    let all = callables(m);
    let mut found = vec![];
    for t in tests {
        for part in asserted_in(m, (t.open, t.close)).into_iter().flat_map(|assert| assert.parts) {
            let Some((scan, texts, whole)) = asked(m, &all, part) else { continue };
            let Some(&crates) = arguments(m, scan).first() else { continue };
            let [krate] = items(m, local(m, &all, crates).unwrap_or(crates))[..] else { continue };
            let krate = held(source, &all, krate);
            for text in texts {
                let named = pairs(&krate, &held(source, &all, text)).into_iter();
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

/// The scan in which a part of a condition looks for texts, the texts, and whether each one is a whole message.
/// `None` for a part that can also hold when no message has the text.
fn asked(m: &[u8], all: &[Callable], part: Span) -> Option<(usize, Vec<Span>, bool)> {
    let (name, of, argument) = whole_method(m, part)?;
    if name == "contains" {
        return Some((scan(m, all, of)?, vec![argument], true));
    }
    // `engine.iter().any(|m| m.contains(part))`
    let scan = scan(m, all, iterated(m, of).filter(|_| name == "any")?)?;
    let from = skip_ws(m, argument.0);
    let pipe = if m[from..].starts_with(b"move") { skip_ws(m, from + "move".len()) } else { from };
    let params = closure_params_end(m, pipe, argument.1).filter(|_| m[pipe] == b'|')?;
    let body = closure_body_start(m, params, argument.1);
    // The last expression of a block does not tell what a `return` before it gives.
    if !words(m, b"return", body, argument.1).is_empty() {
        return None;
    }
    let is_message = |span: Span| bound(m, all, span).is_some_and(|(by, _)| by == pipe);
    let called = parts(m, block_tail(m, body, argument.1)).into_iter().filter_map(|part| whole_method(m, part));
    let asked = called.filter(|(name, of, _)| name == "contains" && is_message(*of));
    Some((scan, asked.map(|(_, _, text)| text).collect(), false))
}

/// The name of the method whose call is all of `span`, what it is called on and its only argument.
fn whole_method(m: &[u8], (from, to): Span) -> Option<(String, Span, Span)> {
    let is_whole = |&(at, ref name, method): &(usize, String, bool)| {
        method && receiver(m, at).0 == from && matching(m, skip_turbofish(m, skip_ws(m, at + name.len()))).map(|close| close + 1) == Some(to)
    };
    let (at, name, _) = calls_at(m, from, to).into_iter().find(is_whole)?;
    let [argument] = arguments(m, at)[..] else { return None };
    Some((name, receiver(m, at), argument))
}

/// The list that the iterator `span` goes through.
fn iterated(m: &[u8], (from, to): Span) -> Option<Span> {
    let list = [&b".into_iter()"[..], b".iter()"].into_iter().find_map(|end| m[from..to].strip_suffix(end))?;
    Some((from, from + list.trim_ascii_end().len()))
}

/// Where the call of a function of [`SCANS`] is whose messages the expression stands for, also through a local.
fn scan(m: &[u8], all: &[Callable], span: Span) -> Option<usize> {
    if let Some(value) = local(m, all, span) {
        return scan(m, all, value);
    }
    whole_call(m, bare(m, span)).filter(|(_, name)| SCANS.contains(&name.as_str())).map(|(at, _)| at)
}

/// The value that the `let` of a local gives it, when the expression is that local. `None` for a `let mut`, which the
/// test can change.
fn local(m: &[u8], all: &[Callable], span: Span) -> Option<Span> {
    let (at, source) = bound(m, all, span)?;
    match source? {
        flow::Source::Let(value) => words(m, b"mut", at, value.0).is_empty().then_some(value),
        flow::Source::Param(..) => None,
    }
}

/// What binds the name that is all of the expression, as [`binding`] gives it.
fn bound(m: &[u8], all: &[Callable], span: Span) -> Option<(usize, Option<flow::Source>)> {
    let (from, to) = bare(m, span);
    let name = std::str::from_utf8(&m[from..to]).ok().filter(|name| !name.is_empty() && name.bytes().all(name_byte))?;
    binding(m, all, name, from)
}

/// What an expression of a test stands for.
enum Held {
    One(Value),
    /// The value in each pass of the loop that starts here.
    Each(usize, Vec<Value>),
}

impl Held {
    fn values(&self) -> &[Value] {
        match self {
            Held::One(value) => std::slice::from_ref(value),
            Held::Each(_, values) => values,
        }
    }
}

/// What the expression `span` stands for where the test has it: a value that is written there, the one of a local, or
/// those that a loop takes from a list.
fn held(source: &Source, all: &[Callable], span: Span) -> Held {
    let m = &source.m;
    if let Some(value) = local(m, all, span) {
        return held(source, all, value);
    }
    let of_loop = bound(m, all, span).filter(|&(at, _)| is_word(m, at, b"for"));
    let values = of_loop.and_then(|(at, _)| Some((at, each(source, all, at, bare(m, span))?)));
    values.map_or_else(|| Held::One(source.read(span.0, span.1)), |(at, values)| Held::Each(at, values))
}

/// The value of the name at `place` in each pass of the `for` at `at`, which binds it, when the list of the loop is
/// written out.
fn each(source: &Source, all: &[Callable], at: usize, place: Span) -> Option<Vec<Value>> {
    let m = &source.m;
    let name = &m[place.0..place.1];
    let of = *words(m, b"in", at, place.0).first()?;
    let (open, _) = loop_body(m, of + "in".len())?;
    let pattern = unborrowed(m, (at + "for".len(), of));
    let field = if m[pattern.0..pattern.1] == *name {
        None
    } else {
        let fields = if m[pattern.0] == b'(' { split_args(m, pattern.0 + 1, pattern.1 - 1) } else { vec![] };
        Some(fields.into_iter().map(|field| unborrowed(m, field)).position(|(from, to)| m[from..to] == *name)?)
    };
    let list = unborrowed(m, (of + "in".len(), open));
    let Held::One(Value::List(rows)) = held(source, all, iterated(m, list).unwrap_or(list)) else { return None };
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
        (Held::Each(of, crates), Held::Each(at, texts)) if of == at => {
            crates.iter().zip(texts).filter_map(|(krate, text)| both(krate, text)).collect()
        }
        // The values of two loops, one in the other, and one that stays the same in a loop.
        _ => krate.values().iter().flat_map(|krate| text.values().iter().filter_map(move |text| both(krate, text))).collect(),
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
        for text in &file.named {
            let pieces = pieces(text, texts);
            found.extend(expected.iter().enumerate().filter(|(_, e)| e.krate == krate && fits(&pieces, e)).map(|(at, _)| at));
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

/// The names and the texts of each `const` and `static` outside the test code in `regions` that is a string.
fn constants(source: &Source, regions: &[Span]) -> Vec<(String, String)> {
    let m = &source.m;
    let read = |after: usize| {
        let from = skip_ws(m, after);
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
    let declared = |keyword: &'static [u8]| words(m, keyword, 0, m.len()).into_iter().map(move |at| at + keyword.len());
    declared(b"const").chain(declared(b"static")).filter(|&after| !in_regions(regions, after)).filter_map(read).collect()
}

/// The places in `expected` of the messages that `text`, a string of `krate`, gives.
fn given_by(krate: &str, text: &str, expected: &[Expected]) -> Vec<usize> {
    let rows = if text.contains(['{', '}']) { vec![template(text), doubled(text)] } else { vec![text.to_owned()] };
    let gives = |e: &Expected| e.krate == krate && rows.iter().any(|row| if e.whole { *row == e.text } else { row.contains(&e.text) });
    expected.iter().enumerate().filter(|(_, e)| gives(e)).map(|(at, _)| at).collect()
}

/// The name of the constant that `rest`, the text after a `{`, starts with, and what follows its `}`.
fn constant(rest: &str) -> Option<(&str, &str)> {
    let (inside, after) = rest.split_once('}')?;
    let name = inside.split_once(':').map_or(inside, |(name, _)| name);
    (name.len() > 2 && name.bytes().all(|c| c.is_ascii_uppercase() || c == b'_')).then_some((name, after))
}

/// A piece of a message, which is one of `texts`: those of the constant `name`, or the only text of a piece without a
/// name.
struct Piece {
    name: Option<String>,
    texts: Vec<String>,
}

/// The pieces of the messages that a format string gives with the `texts` of the constants it names. A name without
/// texts stays in its braces.
fn pieces<'t>(format: &str, texts: impl Fn(&str) -> Vec<&'t str>) -> Vec<Piece> {
    let format = template(format);
    let (mut found, mut current, mut rest) = (vec![], String::new(), format.as_str());
    while let Some((before, after)) = rest.split_once('{') {
        current += before;
        if let Some(after) = after.strip_prefix('{') {
            current += "{{";
            rest = after;
            continue;
        }
        let known = constant(after).map(|(name, after)| (name, texts(name), after)).filter(|(_, texts, _)| !texts.is_empty());
        let Some((name, mut texts, after)) = known else {
            current.push('{');
            rest = after;
            continue;
        };
        texts.sort_unstable();
        texts.dedup();
        found.push(Piece { name: None, texts: vec![std::mem::take(&mut current)] });
        found.push(Piece { name: Some(name.to_owned()), texts: texts.into_iter().map(doubled).collect() });
        rest = after;
    }
    current += rest;
    found.push(Piece { name: None, texts: vec![current] });
    found
}

/// Whether a message of these pieces gives the expected text, as the whole message or as a part of it.
fn fits(pieces: &[Piece], e: &Expected) -> bool {
    if e.whole {
        return follows(pieces, &e.text, true, &[]);
    }
    pieces.iter().enumerate().any(|(at, piece)| {
        piece.texts.iter().any(|text| {
            let chosen: Vec<_> = piece.name.as_deref().map(|name| (name, text.as_str())).into_iter().collect();
            let mut starts = text.char_indices().filter_map(|(from, _)| e.text.strip_prefix(&text[from..]));
            text.contains(&e.text) || starts.any(|rest| follows(&pieces[at + 1..], rest, false, &chosen))
        })
    })
}

/// Whether a message goes on with `rest` of an expected text where the first of `pieces` starts, and ends with it when
/// the text is a `whole` message. `chosen` has the constants of the pieces before with their texts: a constant has the
/// same text at each use.
fn follows(pieces: &[Piece], rest: &str, whole: bool, chosen: &[(&str, &str)]) -> bool {
    let Some((piece, later)) = pieces.split_first() else { return rest.is_empty() };
    if rest.is_empty() && !whole {
        return true;
    }
    let used = chosen.iter().find(|(name, _)| piece.name.as_deref() == Some(*name));
    piece.texts.iter().filter(|text| used.is_none_or(|(_, used)| *used == text.as_str())).any(|text| {
        let Some(rest) = rest.strip_prefix(text.as_str()) else { return !whole && text.starts_with(rest) };
        let chosen: Vec<_> = chosen.iter().copied().chain(piece.name.as_deref().map(|name| (name, text.as_str()))).collect();
        follows(later, rest, whole, &chosen)
    })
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
#[test]
fn messages_of_two_crates() {
    for krate in ["svg", "pdf"] {
        assert!(warning_literals_in(&[krate]).contains("the image is cut short"), "{krate}");
        for m in ["a clip is left out", "a font is missing"] {
            assert!(warning_literals_in(&[krate]).contains(m), "{krate}: {m}");
        }
    }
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
                ("named_messages", "render", "the picture is cut short", true),
                ("named_messages", "engine", "the file is cut short", true),
                ("named_messages", "color", "the color book is cut short", true),
                ("messages_of_two_crates", "svg", "the image is cut short", true),
                ("messages_of_two_crates", "pdf", "the image is cut short", true),
                ("messages_of_two_crates", "svg", "a clip is left out", true),
                ("messages_of_two_crates", "svg", "a font is missing", true),
                ("messages_of_two_crates", "pdf", "a clip is left out", true),
                ("messages_of_two_crates", "pdf", "a font is missing", true),
            ]
        );
        let real = |path: &str| std::fs::read_to_string(crate::root().join(path)).unwrap();
        let warnings = format!("{MORE_TESTS}warnings.rs");
        for (path, krate) in [
            (I18N_TESTS, "ui-egui"),
            (I18N_TESTS, "text-import"),
            (I18N_TESTS, "render"),
            (I18N_TESTS, "engine"),
            (warnings.as_str(), "svg"),
            (warnings.as_str(), "metafile"),
        ] {
            let src = real(path);
            assert!(expected(&Source::new(path, &src)).iter().any(|e| e.krate == krate), "{path}: {krate}");
        }
    }

    /// The crate and the text of each message that a test with this `body` expects.
    fn asked_by(body: &str) -> Vec<String> {
        let src = format!("#[test]\nfn scans() {{\n{body}\n}}\n");
        expected(&Source::new(I18N_TESTS, &src)).into_iter().map(|e| format!("{}: {}", e.krate, e.text)).collect()
    }

    #[test]
    fn a_name_stands_for_what_binds_it_at_the_check() {
        for (body, texts) in [
            // The name of a scan goes to another scan, for the rest of the test or for a block.
            (
                r#"
    let messages = message_literals_in(&["svg"]);
    assert!(messages.contains("of svg"));
    let messages = message_literals_in(&["pdf"]);
    assert!(messages.contains("of pdf"));"#,
                vec!["svg: of svg", "pdf: of pdf"],
            ),
            (
                r#"
    let messages = message_literals_in(&["svg"]);
    {
        let messages = message_literals_in(&["pdf"]);
        assert!(messages.iter().any(|m| m.contains("of pdf")));
    }
    assert!(messages.iter().any(|m| m.contains("of svg")));"#,
                vec!["pdf: of pdf", "svg: of svg"],
            ),
            // It goes to something else than a scan.
            (
                r#"
    let messages = message_literals_in(&["svg"]);
    assert!(messages.contains("of svg"));
    for messages in [shown(), listed()] {
        assert!(messages.contains("of a list"));
    }
    let messages = shown();
    assert!(messages.contains("of the window"));"#,
                vec!["svg: of svg"],
            ),
            // Another local holds the same scan.
            (
                r#"
    let svg = message_literals_in(&["svg"]);
    let messages = &svg;
    assert!(messages.contains("of svg"));"#,
                vec!["svg: of svg"],
            ),
            // The test adds messages of another crate.
            (
                r#"
    let mut messages = message_literals_in(&["svg"]);
    messages.extend(message_literals_in(&["pdf"]));
    assert!(messages.contains("of pdf"));"#,
                vec![],
            ),
            // The name of a text, of a crate or of a list goes to another one.
            (
                r#"
    let text = "first";
    assert!(message_literals_in(&["svg"]).contains(text));
    let text = "second";
    assert!(message_literals_in(&["svg"]).contains(text));
    let same = text;
    assert!(message_literals_in(&["pdf"]).contains(same));"#,
                vec!["svg: first", "svg: second", "pdf: second"],
            ),
            (
                r#"
    let krate = "svg";
    let messages = message_literals_in(&[krate]);
    let krate = "pdf";
    assert!(messages.contains("of svg"));
    assert!(message_literals_in(&[krate]).contains("of pdf"));"#,
                vec!["svg: of svg", "pdf: of pdf"],
            ),
            // A local holds the array of the crate.
            (
                r#"
    let crates = &["svg"];
    assert!(message_literals_in(crates).contains("of svg"));
    let crates = ["pdf"];
    assert!(message_literals_in(&crates).contains("of pdf"));
    let crates = ["svg", "pdf"];
    assert!(message_literals_in(&crates).contains("of one of them"));"#,
                vec!["svg: of svg", "pdf: of pdf"],
            ),
            (
                r#"
    let listed = ["first"];
    for text in listed {
        assert!(message_literals_in(&["svg"]).contains(text));
    }
    let listed = [("pdf", "second"), ("eps", "third")];
    for (krate, text) in listed.iter() {
        assert!(message_literals_in(&[krate]).contains(text));
    }"#,
                vec!["svg: first", "pdf: second", "eps: third"],
            ),
            // A list has braces of its own before those of the loop.
            (
                r#"
    for (krate, text) in [("pdf", "first"), ("eps", Row { text: "second" }.text)] {
        assert!(message_literals_in(&[krate]).contains(text));
    }"#,
                vec!["pdf: first"],
            ),
            // A local in the body of a loop has the name that the loop gives.
            (
                r#"
    for text in ["first", "second"] {
        let text = "third";
        assert!(message_literals_in(&["svg"]).contains(text));
    }"#,
                vec!["svg: third"],
            ),
            // The test changes the text, or a closure takes it.
            (
                r#"
    let mut text = "first";
    for next in ["second", "third"] {
        assert!(message_literals_in(&["svg"]).contains(text));
        text = next;
    }
    let check = |text: &str| assert!(message_literals_in(&["svg"]).contains(text));
    check("fourth");"#,
                vec![],
            ),
        ] {
            assert_eq!(asked_by(body), texts, "{body}");
        }
        let modules = r#"
mod svg {
    #[test]
    fn scans() {
        let text = "of svg";
        assert!(message_literals_in(&["svg"]).contains(text));
    }
}
mod pdf {
    #[test]
    fn scans() {
        let text = "of pdf";
        assert!(message_literals_in(&["pdf"]).contains(text));
    }
}
"#;
        let found = expected(&Source::new(I18N_TESTS, modules));
        let shown: Vec<_> = found.iter().map(|e| (e.krate.as_str(), e.text.as_str())).collect();
        assert_eq!(shown, [("svg", "of svg"), ("pdf", "of pdf")], "two tests with one name");
    }

    #[test]
    fn a_text_that_a_check_can_do_without_is_not_expected() {
        let asks = |statement: &str| asked_by(&format!("    let js = message_literals_in(&[\"js\"]);\n    {statement}"));
        for statement in [
            r#"assert!(!message_literals_in(&["js"]).contains("absent"));"#,
            r#"assert!(!(message_literals_in(&["js"]).contains("absent")));"#,
            r#"assert!(!((js.contains("absent"))));"#,
            r#"assert!(shown && !(js.contains("absent") || js.contains("absent too")));"#,
            r#"assert!(!(js.iter().any(|m| m.contains("absent"))));"#,
            r#"assert!(js.iter().any(|m| !m.contains("absent")));"#,
            r#"assert!(js.iter().any(|m| !(m.contains("absent"))));"#,
            r#"assert!(js.contains("absent") == false);"#,
            r#"assert_eq!(js.contains("absent"), false);"#,
            r#"assert!(js.contains("one") || js.contains("the other"));"#,
            r#"assert!(js.iter().any(|m| m.contains("one") || m.contains("the other")));"#,
            r#"assert!(js.iter().any(|m| shown.contains("another list")));"#,
            r#"assert!(js.iter().any(|m| { let m = shown(m); m.contains("a translation") }));"#,
            r#"assert!(js.iter().any(|m| { if m.is_empty() { return true; } m.contains("absent") }));"#,
            r#"assert!(js.iter().map(translated).any(|m| m.contains("a translation")));"#,
            r#"assert!(js.iter().all(|m| m.contains("any")) == js.is_empty());"#,
            r#"if js.contains("absent") { panic!("{js:?}"); }"#,
        ] {
            assert_eq!(asks(statement), Vec::<String>::new(), "{statement}");
        }
        for (statement, texts) in [
            (r#"assert!((js.contains("one") && (js).contains("two")));"#, ["js: one", "js: two"]),
            (r#"assert!(js.into_iter().any(|m| (m.contains("one") && m.contains("two"))), "{js:?}");"#, ["js: one", "js: two"]),
            (r#"assert!(js.iter().any(|m: &String| { let two = "two"; m.contains("one") && m.contains(two) }));"#, ["js: one", "js: two"]),
            (r#"assert!(js.iter().any(move |m| m.contains("one")) && js.contains("two"));"#, ["js: one", "js: two"]),
            (
                r#"assert!(
        js.contains("one")
            && js
                .iter()
                .any(|m| m.contains(
                    "two",
                ))
    );"#,
                ["js: one", "js: two"],
            ),
        ] {
            assert_eq!(asks(statement), texts, "{statement}");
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

    /// A name has the same text at each use. One in doubled braces is no name, and one without texts stays as it is.
    #[test]
    fn a_string_is_filled_with_one_text_of_each_constant() {
        let texts = |name: &str| match name {
            "ONE" => vec!["a", "b"],
            "TWO" => vec!["{c}", "d"],
            _ => vec![],
        };
        let gives = |format: &str, text: &str| fits(&pieces(format, texts), &expect("eps-read", text, true));
        let format = "{ONE} {TWO} {other} {GONE} {ONE}";
        for text in ["a d {other} {GONE} a", "a {{c}} {other} {GONE} a", "b d {other} {GONE} b", "b {{c}} {other} {GONE} b"] {
            assert!(gives(format, text), "{text}");
        }
        for text in ["a d {other} {GONE} b", "a {c} {other} {GONE} a", "a d {other} {GONE} a and", "c d {other} {GONE} c"] {
            assert!(!gives(format, text), "{text}");
        }
        assert!(gives(&"{ONE}".repeat(40), &"b".repeat(40)), "one name at many places");
        assert!(gives("{{ONE}} {ONE}", "{{ONE}} a"));
        assert!(!gives("{{ONE}}", "{a}"));
    }

    /// Every text of each constant is tried, however many there are. A part of a message can start and end in one of them.
    #[test]
    fn a_message_can_use_every_text_of_its_constants() {
        let mut src = String::from(r#"fn f() { bad(format!("before {AAA} first {BBB} then {CCC} finally {DDD} after {SAME}")) }"#);
        for name in ["AAA", "BBB", "CCC", "DDD", "SAME"] {
            for i in 0..12 {
                let value = if name == "SAME" { "same".to_owned() } else { format!("value {i}") };
                src += &format!("\nmod {}_{i} {{ const {name}: &str = \"{value}\"; }}", name.to_lowercase());
            }
        }
        let source = [(EPS.to_owned(), src)];
        let gives = |text: &str, whole: bool| missing(&[expect("eps-read", text, whole)], &source).is_empty();
        let message = "before value 0 first value 11 then value 0 finally value 7 after same";
        assert!(gives(message, true));
        for part in [message, "first", "first value 11 then value 0 finally", "lue 3 first val", "before value 1"] {
            assert!(gives(part, false), "{part}");
        }
        for (from, to) in [("value 11", "value 12"), (" then ", " again "), ("same", "other"), ("before", "long before"), ("same", "same too")] {
            let other = message.replace(from, to);
            assert!(!gives(&other, true), "{other}");
            assert!(!gives(&other, false), "a part: {other}");
        }
        for part in ["first value 0 finally", "then value 0 first"] {
            assert!(!gives(part, false), "{part}");
        }
    }

    #[test]
    fn a_string_gives_a_message_in_each_form_that_the_scans_read() {
        let constant = "const FROM_PDF_PART: &str = \"they come from its PDF part\";\nfn f() {\n    notes.push(format!(\"the file's layers weren't read ({why:?}): {FROM_PDF_PART}\"));\n}\n";
        assert!(gives(FROM_PDF, &[(EPS, constant)]));
        let (declared, used) = constant.split_at(constant.find("fn f").unwrap());
        assert!(gives(FROM_PDF, &[(EPS, used), ("crates/eps-read/src/notes.rs", declared)]), "a constant of the crate");
        assert!(!gives(FROM_PDF, &[(EPS, used), ("crates/eps/src/notes.rs", declared)]), "a constant of another crate");
        for (declaration, given) in
            [("static FROM_PDF_PART: &str", true), ("static FROM_PDF_PART: &'static str", true), ("static mut FROM_PDF_PART: &str", false)]
        {
            let src = constant.replace("const FROM_PDF_PART: &str", declaration);
            assert_eq!(gives(FROM_PDF, &[(EPS, &src)]), given, "{src}");
        }
        let formatted = constant.replace("{FROM_PDF_PART}", "{FROM_PDF_PART:}");
        for src in [
            formatted.as_str(),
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
