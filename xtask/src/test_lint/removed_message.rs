//! The `removed-message` rule: a test that compares with a message which the change removed from the code.
//!
//! A change of `"the file has no artboard to export"` fails each `assert_eq!(e, "the file has no artboard to
//! export")` in a run of that crate's tests. `assert_ne!` and `!s.contains(…)` with the old text pass
//! whatever the code does.
//!
//! The rule takes the string literals of at least [`WORDS`] words that the change takes out of code that ships.
//! A file that only a `#[cfg(test)] mod support;` loads does not ship, nor does an example, a fuzz target or a
//! build script.
//!
//! It reports a literal with exactly one of these texts that a test compares: an operand of `==`, `!=`,
//! `assert_eq!` or `assert_ne!`, also in `Some(…)`, `Ok(…)`, `Err(…)` or parentheses, or the argument of
//! `contains`, `starts_with` or `ends_with`.
//!
//! It leaves a text alone when something in the repository can still give it:
//!
//! - a literal that contains it and that is not such an operand, in the code or in a test;
//! - a `{…}` template of the code that ships and can write it, or a literal of two words or more that is a
//!   part of it;
//! - a file that is no Rust source, such as a plug-in, a fixture or a translation. The Markdown files and
//!   the source column of a translation catalog do not count.
//!
//! A message can also come from a library. The rule reports nothing when the change edits `Cargo.lock` or
//! adds a line that names a crate of craft-libs.
//!
//! It misses a test that has only a part of the message, and a text with an escape or a `{…}`. `--all` has no
//! base and leaves this rule out.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use super::loaded::included;
use super::{
    File, Hit, Overrides, Rule, Via, allows, cached_read, changed_files, crate_of, discover_path_overrides, enclosing_open, git, git_search,
    in_regions, is_allowed, is_ident, is_scanned, is_test_file, literals_in, loops, mask, matching, module_cfgs, module_gate, module_parent,
    parallel, path_overrides, read_small, skip_ws, split_args, texts_at, unescape, with_root_routes,
};

/// The fewest words of a message. The code can put a shorter one together from single words.
const WORDS: usize = 4;
/// The longest message, in bytes.
const LONGEST: usize = 200;
/// How many messages one `git grep` looks for.
const GREPPED: usize = 50;
/// How many `include!`s a file is followed through.
const INCLUDES: usize = 16;

/// The messages that the change removed, each with a file that had it.
type Removed = BTreeMap<String, String>;

/// The tests that compare with a message that the change since `base` removed. `files` are the files of the
/// work tree.
pub(super) fn since(root: &Path, base: &str, files: &[String]) -> Result<Vec<Hit>, String> {
    let changed = changed_files(root, base)?;
    let before = texts_at(root, base, &changed.iter().cloned().collect::<Vec<_>>())?;
    let now: Vec<(&String, String)> = changed.iter().filter_map(|path| Some((path, read_small(root, path)?))).collect();
    let has_library = |(path, text): &(&String, String)| gains_library(before.get(*path).map_or("", String::as_str), text);
    if now.iter().any(has_library) || !git(root, &["diff", "--name-only", base, "--", "Cargo.lock"])?.is_empty() {
        return Ok(vec![]);
    }
    let with_messages = |path: &String, src: &str| Some((path.clone(), messages(path, src))).filter(|(_, texts)| !texts.is_empty());
    let old: Vec<(String, Vec<String>)> = changed.iter().filter_map(|path| with_messages(path, before.get(path)?)).collect();
    if old.is_empty() {
        return Ok(vec![]);
    }
    let read = cached_read(|path| read_small(root, path));
    let read_old = cached_read(|path| if changed.contains(path) { before.get(path).cloned() } else { read(path) });
    let overrides = with_root_routes(discover_path_overrides(root, None, &read)?, files);
    let mut old_overrides = with_root_routes(discover_path_overrides(root, None, &read_old)?, files);
    // The search in the work tree does not find a file that the change deletes.
    for (child, routes) in path_overrides(before.iter().map(|(path, src)| (path.as_str(), src.as_str()))) {
        old_overrides.entry(child).or_default().extend(routes);
    }

    let old = that_ship(old, &read_old, &old_overrides);
    let mut removed: Removed = old.into_iter().flat_map(|(path, texts)| texts.into_iter().map(move |text| (text, path.clone()))).collect();
    let new = that_ship(now.iter().filter_map(|(path, src)| with_messages(path, src)).collect(), &read, &overrides);
    let still_there: HashSet<String> = new.into_iter().flat_map(|(_, texts)| texts).collect();
    removed.retain(|text, _| !still_there.contains(text));

    let mut hits = vec![];
    let mut kept = BTreeSet::new();
    let named: Vec<String> = files_with(root, &removed)?.into_iter().collect();
    let of_tests = kept_to_tests(&named, &read, &overrides);
    let uses_in = |path: &String| read_small(root, path).map(|text| uses(path, &text, &removed, of_tests.contains(path))).unwrap_or_default();
    for (tested, given) in parallel::map(&named, uses_in) {
        hits.extend(tested);
        kept.extend(given);
    }
    removed.retain(|text, _| !kept.contains(text) && hits.iter().any(|(tested, _)| tested == text));
    if removed.is_empty() {
        return Ok(vec![]);
    }
    let shipping: Vec<&String> = files.iter().filter(|path| is_scanned(path) && !is_test_file(path) && !path.starts_with("xtask/")).collect();
    let made = parallel::map(&shipping, |path| {
        let texts = made_by(path, &read_small(root, path)?, &removed);
        (!texts.is_empty()).then(|| ((*path).clone(), texts))
    });
    for (_, texts) in that_ship(made.into_iter().flatten().collect(), &read, &overrides) {
        removed.retain(|text, _| !texts.contains(text));
    }
    Ok(hits.into_iter().filter(|(text, _)| removed.contains_key(text)).map(|(_, hit)| hit).collect())
}

/// Those of the files `found`, each with what was found in it, that code which ships can load: no `cfg` on a
/// `mod` declaration above them keeps them to test builds.
fn that_ship<T>(found: Vec<(String, T)>, read: &dyn Fn(&str) -> Option<String>, overrides: &Overrides) -> impl Iterator<Item = (String, T)> {
    let paths: Vec<String> = found.iter().map(|(path, _)| path.clone()).collect();
    let of_tests = kept_to_tests(&paths, read, overrides);
    found.into_iter().filter(move |(path, _)| !of_tests.contains(path))
}

/// Those of `paths` that a `cfg` on a `mod` declaration above them keeps to test builds.
fn kept_to_tests(paths: &[String], read: &dyn Fn(&str) -> Option<String>, overrides: &Overrides) -> HashSet<String> {
    let is_kept = |preds: &[String]| preds.iter().any(|pred| loops::test_only(pred));
    module_cfgs(paths, read, overrides).into_iter().filter(|(_, preds)| is_kept(preds)).map(|(path, _)| path).collect()
}

/// Those of `paths` that only test builds read: a `cfg` on a `mod` declaration above them keeps them to test builds, and
/// every `include!` of them is in test code. `sources` has the path and the text of each file.
pub(super) fn kept_to_tests_in(paths: &[String], sources: &[(String, String)]) -> HashSet<String> {
    let by_path: HashMap<&str, &str> = sources.iter().map(|(path, src)| (path.as_str(), src.as_str())).collect();
    let read = cached_read(|path| by_path.get(path).map(|src| (*src).to_owned()));
    let overrides = path_overrides(sources.iter().map(|(path, src)| (path.as_str(), src.as_str())));
    let ways = Ways { read: &read, overrides: &overrides, includes: includes(sources) };
    paths.iter().filter(|path| ways.are_of_tests(path, INCLUDES)).cloned().collect()
}

/// The `include!`s of each file that one takes: the file with the `include!`, and whether it is in test code there.
type Includes = HashMap<String, BTreeSet<(String, bool)>>;

fn includes(sources: &[(String, String)]) -> Includes {
    let with_include: Vec<&(String, String)> = sources.iter().filter(|(_, src)| src.contains("include")).collect();
    let found = parallel::map(&with_include, |(path, src)| {
        let loads = included(path, &crate_of(path), src, &mask(src));
        if loads.is_empty() {
            return vec![];
        }
        // The code without its tests has a space in place of an `include!` in test code.
        let shipped = if is_test_file(path) { None } else { Some(loops::without_tests(&File::new(path, src))) };
        let is_tested = |at: usize| shipped.as_ref().is_none_or(|m| m[at] == b' ');
        loads.into_iter().map(|load| (load.file, (path.clone(), is_tested(load.at)))).collect::<Vec<_>>()
    });
    let mut includes = Includes::new();
    for (file, place) in found.into_iter().flatten() {
        includes.entry(file).or_default().insert(place);
    }
    includes
}

/// The ways in which a crate takes a file: a `mod`, with the `#[path]`s in `overrides`, and an `include!`.
struct Ways<'a> {
    read: &'a dyn Fn(&str) -> Option<String>,
    overrides: &'a Overrides,
    includes: Includes,
}

impl Ways<'_> {
    /// Whether only test builds read the file `path`. A file with an `include!` of it is followed in turn, through `steps`
    /// files.
    fn are_of_tests(&self, path: &str, steps: usize) -> bool {
        let gates = module_gate(path, self.read, self.overrides, 0, Via::Any);
        let is_gated = gates.preds.iter().any(|pred| loops::test_only(pred));
        let Some(places) = self.includes.get(path) else { return is_gated };
        // The first file of a target has no `mod`, and the target reads it.
        if steps == 0 || module_parent(path).is_none() {
            return false;
        }
        (is_gated || gates.sources.is_empty()) && places.iter().all(|(file, is_tested)| *is_tested || self.are_of_tests(file, steps - 1))
    }
}

/// Whether `new` has a line that names a crate of craft-libs and that `old` does not have.
fn gains_library(old: &str, new: &str) -> bool {
    let names_one = |line: &str| {
        line.match_indices("craft").any(|(at, name)| {
            let after = &line[at + name.len()..];
            !line[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_') && (after.starts_with("::") || after.starts_with('_'))
        })
    };
    let old: HashSet<&str> = old.lines().map(str::trim).collect();
    new.lines().map(str::trim).any(|line| names_one(line) && !old.contains(line))
}

/// The messages in the code of `src` that ships when its module does.
fn messages(path: &str, src: &str) -> Vec<String> {
    let file = File::new(path, src);
    let Some(m) = loops::shipped(&file, &[]) else { return vec![] };
    let texts = literals_in(file.src, &m, 0, m.len()).into_iter().filter_map(|text| String::from_utf8(text).ok());
    texts.filter(|text| is_message(text)).collect()
}

fn is_message(text: &str) -> bool {
    let is_plain = !text.contains(|c: char| matches!(c, '\\' | '"' | '{' | '}') || c.is_control());
    is_plain && text.len() <= LONGEST && text.split_whitespace().count() >= WORDS && text.trim() == text
}

/// The files of the work tree that have one of the messages, without the Markdown files.
fn files_with(root: &Path, removed: &Removed) -> Result<BTreeSet<String>, String> {
    let texts: Vec<&str> = removed.keys().map(String::as_str).collect();
    let mut found = BTreeSet::new();
    for texts in texts.chunks(GREPPED) {
        let mut args = vec!["grep", "--untracked", "-l", "-z", "-I", "-F"];
        args.extend(texts.iter().flat_map(|text| ["-e", text]));
        let list = git_search(root, &args)?;
        found.extend(list.split('\0').filter(|path| !path.is_empty() && !path.ends_with(".md")).map(str::to_owned));
    }
    Ok(found)
}

/// The hits of `src` when nothing gives its messages, each with its message, and the messages of `removed`
/// that `src` can give. All of `src` is test code when `of_tests` is true.
fn uses(path: &str, src: &str, removed: &Removed, of_tests: bool) -> (Vec<(String, Hit)>, Vec<String>) {
    let has = |text: &str| -> Vec<String> { removed.keys().filter(|message| text.contains(message.as_str())).cloned().collect() };
    if path.ends_with(".tsv") && path.contains("/i18n/") {
        return (vec![], src.lines().flat_map(|line| line.split('\t').skip(2)).flat_map(has).collect());
    }
    if !path.ends_with(".rs") {
        return (vec![], has(src));
    }
    let file = File::new(path, src);
    let exempt = allows(src, &file.m);
    let (mut hits, mut given) = (vec![], vec![]);
    for (open, close, text) in literals(src, &file.m) {
        let held = has(&text);
        if held.is_empty() {
            continue;
        }
        if !(of_tests || in_regions(&file.regions, open)) || !is_compared(&file.m, open, close + 1) {
            given.extend(held);
            continue;
        }
        let Some(from) = removed.get(&text) else { continue };
        let line = file.lines.of(open);
        if !is_allowed(&exempt, Rule::RemovedMessage, line, line) {
            let note = format!("nothing gives \"{text}\", which the change removed from {from}");
            hits.push((text, file.hit(open, Rule::RemovedMessage, file.test_at(open), note)));
        }
    }
    (hits, given)
}

/// The string literals of `src`, with the offsets of their quotes and with their escapes decoded.
fn literals(src: &str, m: &[u8]) -> Vec<(usize, usize, String)> {
    let quotes: Vec<usize> = (0..m.len()).filter(|&at| m[at] == b'"').collect();
    quotes.as_chunks::<2>().0.iter().map(|&[open, close]| (open, close, unescape(&src[open + 1..close]))).collect()
}

/// Whether the literal `from..to` of the masked code `m` is only compared.
fn is_compared(m: &[u8], from: usize, to: usize) -> bool {
    // The `r#` and the `#` of a raw string.
    let mut from = from - m[..from].iter().rev().take_while(|&&c| c == b'#' || is_ident(c)).count();
    let mut to = to + m[to..].iter().take_while(|&&c| c == b'#').count();
    loop {
        for method in [&b".to_owned()"[..], b".to_string()", b".into()"] {
            // A chain can go on in the next line.
            let after = skip_ws(m, to);
            if m[after..].starts_with(method) {
                to = after + method.len();
            }
        }
        while from > 0 && (m[from - 1].is_ascii_whitespace() || m[from - 1] == b'&') {
            from -= 1;
        }
        let after = m[to..].trim_ascii_start();
        if [&b"=="[..], b"!="].iter().any(|op| m[..from].ends_with(op) || after.starts_with(op)) {
            return true;
        }
        let Some(open) = enclosing_open(m, from).filter(|&open| m[open] == b'(') else { return false };
        let Some(close) = matching(m, open) else { return false };
        let is_macro = m[..open].ends_with(b"!");
        let end = open - usize::from(is_macro);
        let start = end - m[..end].iter().rev().take_while(|&&c| is_ident(c)).count();
        let args = split_args(m, open + 1, close);
        let place = args.iter().position(|&(start, end)| start <= from && to <= end && m[start..from].trim_ascii().is_empty());
        let Some(place) = place.filter(|&place| m[to..args[place].1].trim_ascii().is_empty()) else { return false };
        match (&m[start..end], is_macro) {
            (b"assert_eq" | b"assert_ne", true) => return place < 2,
            (b"contains" | b"starts_with" | b"ends_with", false) => return args.len() == 1 && m[..start].ends_with(b"."),
            (b"Some" | b"Ok" | b"Err", false) if args.len() == 1 => (from, to) = (start, close + 1),
            (b"", false) if groups(m, open) && args[0].1 == close => (from, to) = (open, close + 1),
            _ => return false,
        }
    }
}

/// Whether the `(` at `open` starts an expression. After a name, `>`, `)` or `]`, also with a comment in between,
/// it starts the arguments of a call. A keyword counts as a name.
fn groups(m: &[u8], open: usize) -> bool {
    m[..open].trim_ascii_end().last().is_none_or(|&c| !matches!(c, b'>' | b')' | b']') && !is_ident(c) && c < 0x80)
}

/// The messages of `removed` that a literal of the code of `src` that ships when its module does can write or be
/// a part of.
fn made_by(path: &str, src: &str, removed: &Removed) -> Vec<String> {
    let mut made = vec![];
    // Only a file with such a literal needs the code that ships told apart. An example has none.
    let mut shipped = None;
    for (open, _, text) in literals(src, &mask(src)) {
        let found: Vec<&String> = removed.keys().filter(|message| can_give(&text, message)).collect();
        if !found.is_empty() && shipped.get_or_insert_with(|| loops::shipped(&File::new(path, src), &[]).unwrap_or_default()).get(open) == Some(&b'"')
        {
            made.extend(found.into_iter().cloned());
        }
    }
    made
}

/// Whether the literal `text` contains `message`, writes it as a template, or is a part of two words or more.
fn can_give(text: &str, message: &str) -> bool {
    if text.contains(message) {
        return true;
    }
    if !text.contains('{') {
        return text.split_whitespace().count() >= 2 && message.contains(text.trim());
    }
    let mut fixed = vec![];
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('{') {
        fixed.push(before);
        rest = after.split_once('}').map_or("", |(_, after)| after);
    }
    // `{}: {}` writes any text, and its parts are literals too.
    if !fixed.iter().chain([&rest]).any(|part| part.contains(char::is_alphabetic)) {
        return false;
    }
    let mut left = message;
    for (at, part) in fixed.into_iter().enumerate() {
        let Some(found) = left.find(part).filter(|&found| at > 0 || found == 0) else { return false };
        left = &left[found + part.len()..];
    }
    left.ends_with(rest)
}

#[cfg(test)]
mod tests {
    use super::super::{finish, git};
    use super::{can_give, since};

    const APP: &str = "crates/app/src/lib.rs";
    const TESTS: &str = "crates/app/src/tests.rs";
    const SUPPORT: &str = "crates/app/src/support.rs";
    const OLD: &str = "the file has no artboard to export";
    const NEW: &str = "there is no artboard to export";
    const NONE: [usize; 0] = [];

    /// The lines of the hits in the tests, when the change replaces the files `base` with `work`.
    fn hits(base: &[(&str, &str)], work: &[(&str, &str)]) -> Vec<usize> {
        let repo = tempfile::Builder::new().prefix("test-lint-removed-message-").tempdir().unwrap();
        let root = repo.path();
        let write = |files: &[(&str, &str)]| {
            for (path, text) in files {
                std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
                std::fs::write(root.join(path), text).unwrap();
            }
        };
        git(root, &["init", "--quiet"]).unwrap();
        write(base);
        git(root, &["add", "-A"]).unwrap();
        let tree = git(root, &["write-tree"]).unwrap();
        for (path, _) in base {
            std::fs::remove_file(root.join(path)).unwrap();
        }
        write(work);
        let found = since(root, &tree, &crate::repo_files(root).unwrap()).unwrap();
        if !found.is_empty() {
            let failed = finish(&found, 0, 1, "main").unwrap_err();
            let from = if base.iter().any(|(path, _)| *path == SUPPORT) { SUPPORT } else { APP };
            assert!(failed.contains("[removed-message]") && failed.contains(OLD) && failed.contains(from), "{failed}");
        }
        assert!(found.iter().all(|hit| hit.path == TESTS));
        found.iter().map(|hit| hit.line).collect()
    }

    /// The hits when the message of the app changes from [`OLD`] to [`NEW`], and `tests` is there before and
    /// after.
    fn after_change(tests: &str) -> Vec<usize> {
        let app = |text: &str| format!("pub fn export() -> Result<(), String> {{ Err(\"{text}\".into()) }}\n");
        hits(&[(APP, &app(OLD)), (TESTS, tests)], &[(APP, &app(NEW)), (TESTS, tests)])
    }

    fn test(body: &str) -> String {
        format!("#[test]\nfn t() {{\n    {body}\n}}\n")
    }

    #[test]
    fn a_test_that_compares_with_a_removed_message_is_reported() {
        for body in [
            format!("assert_eq!(export().unwrap_err(), \"{OLD}\");"),
            format!("assert_eq!(\"{OLD}\", export().unwrap_err(), \"the error\");"),
            format!("assert_ne!(export().unwrap_err(), \"{OLD}\");"),
            format!("assert_eq!(export(), Err(\"{OLD}\".to_owned()));"),
            format!("assert_eq!(status(), Some(\"{OLD}\"));"),
            format!("assert_eq!(status(), r#\"{OLD}\"#);"),
            format!("assert!(export().unwrap_err() == \"{OLD}\");"),
            format!("assert_ne!(status(), (\"{OLD}\"));"),
            format!("assert_eq!(status(), Some(&(\"{OLD}\".to_owned())));"),
            format!("assert!((\"{OLD}\") != status());"),
            format!("assert_eq!(status(), \"{OLD}\"\n        .to_owned());"),
            format!("assert!(!status().contains(\"{OLD}\"));"),
            format!("assert!(status().starts_with(&\"{OLD}\"));"),
        ] {
            assert_eq!(after_change(&test(&body)), [3], "{body}");
        }
    }

    #[test]
    fn a_text_that_something_still_gives_is_not_reported() {
        let compared = format!("assert_eq!(export().unwrap_err(), \"{OLD}\");");
        let given = test(&format!("let given = \"{OLD}\";\n    {compared}"));
        assert_eq!(after_change(&given), NONE, "a text of the test");
        for call in ["parse::<Status>", "handlers[0]", "handler()", "show", "show /* the text */ "] {
            let called = test(&format!("assert_eq!({call}(\"{OLD}\"), 1);\n    {compared}"));
            assert_eq!(after_change(&called), NONE, "the argument of {call}");
        }
        let longer = test(&format!("{compared}\n    assert_eq!(status(), \"Error: {OLD}\");"));
        assert_eq!(after_change(&longer), [3], "a longer text that a test compares with");
        assert_eq!(after_change(&longer.replace("assert_eq!(status(), ", "show(")), NONE, "a longer text of the test");
        assert_eq!(after_change(&test(&compared.replace(OLD, "no artboard to export"))), NONE, "a part of the message");
        assert_eq!(after_change(&test(&compared.replace(OLD, NEW))), NONE, "the new message");

        let tests = test(&compared);
        let old = format!("fn e() -> &'static str {{ \"{OLD}\" }}\n");
        let base = [(APP, old.as_str()), (TESTS, tests.as_str())];
        let other = |path: &str, text: &str| hits(&base, &[(APP, "fn e() {}\n"), (TESTS, &tests), (path, text)]);
        assert_eq!(other("crates/app/src/other.rs", "fn f() {}\n"), [3], "nothing has the text");
        assert_eq!(other("crates/app/src/other.rs", &old), NONE, "the message moved");
        assert_eq!(
            other("crates/app/src/other.rs", "fn f(n: &str) -> String { format!(\"the {n} has no artboard to export\") }\n"),
            NONE,
            "a template"
        );
        assert_eq!(other("crates/app/src/other.rs", "const END: &str = \"no artboard to export\";\n"), NONE, "a part");
        assert_eq!(other("crates/app/src/other.rs", "#[test]\nfn f() { g(\"no artboard to export\"); }\n"), [3], "a part in a test");
        for path in ["crates/app/examples/show.rs", "crates/app/fuzz/show.rs", "crates/app/build.rs"] {
            assert_eq!(other(path, "fn main() { show(\"no artboard to export\"); }\n"), [3], "a part in {path}");
        }
        assert_eq!(other("crates/app/plugin.js", &format!("throw '{OLD}'")), NONE, "a script");
        assert_eq!(other("docs/errors.md", OLD), [3], "a page");
        assert_eq!(other("crates/app/src/i18n/cs.tsv", &format!("@msg\t{OLD}\tnelze")), [3], "the source of a translation");
        assert_eq!(other("crates/app/src/i18n/en-gb.tsv", &format!("@msg\tother\t{OLD}")), NONE, "a translation");
        assert_eq!(other("Cargo.lock", "version = 4\n"), [3], "a file that Git does not track");
    }

    #[test]
    fn a_module_that_only_test_builds_load_does_not_ship() {
        let tests = test(&format!("assert_ne!(status(), \"{OLD}\");"));
        let note = format!("pub const NOTE: &str = \"{OLD}\";\n");
        let (shipped, gated) = ("mod support;\n", "#[cfg(test)]\nmod support;\n");
        // The change deletes the text of the module.
        let removed = |app: &str| {
            let base = [(APP, app), (SUPPORT, note.as_str()), (TESTS, tests.as_str())];
            hits(&base, &[base[0], (SUPPORT, "pub const NOTE: &str = \"\";\n"), base[2]])
        };
        assert_eq!((removed(shipped), removed(gated)), (vec![3], vec![]));
        // The change deletes the module too.
        let deleted = |app: &str| {
            let base = [(APP, app), (SUPPORT, note.as_str()), (TESTS, tests.as_str())];
            hits(&base, &[(APP, "fn f() {}\n"), base[2]])
        };
        assert_eq!((deleted(shipped), deleted(gated)), (vec![3], vec![]));
        // The module has a part of the message.
        let part = "pub const END: &str = \"no artboard to export\";\n";
        let given = |app: &str| {
            let old = format!("{app}fn e() -> &'static str {{ \"{OLD}\" }}\n");
            hits(&[(APP, &old), (TESTS, &tests)], &[(APP, app), (SUPPORT, part), (TESTS, &tests)])
        };
        assert_eq!((given(shipped), given(gated)), (vec![], vec![3]));
        // The module compares with the message, outside a test function.
        let reason = "// test-lint: allow removed-message the old text misled";
        let check = format!("pub fn check(s: &str) {{\n    {reason}\n    assert_ne!(s, \"{OLD}\");\n}}\n");
        let compared = |app: &str| {
            let old = format!("{app}fn e() -> &'static str {{ \"{OLD}\" }}\n");
            hits(&[(APP, &old), (TESTS, &tests)], &[(APP, app), (SUPPORT, &check), (TESTS, &tests)])
        };
        assert_eq!((compared(shipped), compared(gated)), (vec![], vec![3]));
    }

    #[test]
    fn a_message_that_a_library_can_give_is_not_reported() {
        let old = format!("fn e() -> String {{ \"{OLD}\".into() }}\n");
        let tests = test(&format!("assert_eq!(e(), \"{OLD}\");"));
        let base = [(APP, old.as_str()), (TESTS, tests.as_str()), ("Cargo.lock", "version = 3\n")];
        assert_eq!(hits(&base, &[(APP, "fn e() {}\n"), base[1], base[2]]), [3]);
        assert_eq!(hits(&base, &[(APP, "fn e() {}\n"), base[1], ("Cargo.lock", "version = 4\n")]), NONE);
        assert_eq!(hits(&base, &[(APP, "fn e() -> String { craft::export::error() }\n"), base[1], base[2]]), NONE);
        assert_eq!(hits(&base, &[(APP, "fn e() -> String { vectorcraft_doc::error() }\n"), base[1], base[2]]), [3]);
    }

    #[test]
    fn an_allow_comment_keeps_the_test() {
        let compared = format!("assert_ne!(export().unwrap_err(), \"{OLD}\");");
        assert_eq!(after_change(&test(&format!("// test-lint: allow removed-message the old text misled\n    {compared}"))), NONE);
        assert_eq!(after_change(&test(&format!("// the old text misled\n    {compared}"))), [4]);
    }

    #[test]
    fn a_template_gives_the_texts_that_have_its_fixed_parts_in_order() {
        for text in [
            "{n} has no artboard to export",
            "the {} has no {} to export",
            "the file {why}",
            "the file",
            "Error: the file has no artboard to export!",
        ] {
            assert!(can_give(text, OLD), "{text}");
        }
        for text in ["{n} has two artboards to export", "a {} has no {}", "to {} the file {}", "the {} has no artboard", "{}: {}", "{} {}", "file"] {
            assert!(!can_give(text, OLD), "{text}");
        }
    }
}
