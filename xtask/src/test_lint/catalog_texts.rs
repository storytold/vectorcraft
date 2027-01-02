//! The second check of the `catalog-rows` step: the rows of the language catalogs whose English text is in
//! no string of the code.
//!
//! The app finds a translation by its English text. After a change that rewords a label and leaves its rows
//! as they are, the label is shown in English in every language, and no test fails. This check compares the
//! rows with the strings in the code that ships, of this repository and of the crates of craft-libs that it
//! uses. A row passes when one of these is true:
//!
//! - A string has its English text. A row of plural forms (`@plural`) needs a string for each form.
//! - A string has the text with another ending (none, `:` or `…`), and the same catalog has a row for that
//!   string. The app adds or removes such an ending before it looks some labels up.
//! - The app makes the text from the name of a parameter of a command or an effect ([`parameter_labels`]).
//!   For example, `strokeWidth` gives `Stroke Width`.
//! - [`BUILT`] names the text, which the code puts together while it runs.
//! - [`KNOWN`] lists the row. A change can take lines out of that file and cannot add one.
//!
//! The rows of the other contexts that start with `@` are not compared. An `@id` row names a thing by an
//! identifier, and the text of a message (`@msg`, `@msgplural`) can come from several strings. The check
//! reads no texts from data files.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use serde_json::Value;

use super::catalog_rows::{CATALOGS, Rows, code, rows_of};
use super::removed_message::kept_to_tests_in;
use super::{
    File, command_params, command_specs, find_base, is_scanned, is_test_file, loops, parallel, read_all, read_small, skip_ws, texts_at, unescape,
};
use crate::pdf_deps::REPO;
use crate::ui_commands::MIRROR;

/// The rows that may lack a text, one on each line: the context, a tab and the English text as a catalog
/// writes them. A space at the end of a line is written as `\s`.
const KNOWN: &str = "xtask/catalog-rows-without-text.txt";

/// The file with `humanize`, which makes a label from the name of a parameter. Its strings are the labels of
/// the names that have one of their own, with the `:` that the app takes off before it looks a label up.
const HUMANIZE: &str = "crates/ui-dialogs/src/form.rs";

/// The folder with the commands of the engine.
const COMMANDS: &str = "crates/engine/src/";

/// The folder with the effects. The keys of its JSON objects are the names of their parameters.
const EFFECTS: &str = "crates/effects/src/";

/// Files, and the texts that the code puts together from the words in their strings. A comma separates two
/// texts.
type Built<'a> = (&'a [&'a str], &'a str);

/// The texts with a row that the code puts together while it runs.
const BUILT: &[Built] = &[
    (
        &["crates/color/src/libraries.rs", "crates/color/src/harmony.rs"],
        "Amber Glow, Amber to Lime, Analogous Coral, Analogous Teal, Azure Glow, Azure to Violet, Blue Glow, \
         Blue to Magenta, Complementary Coral, Complementary Teal, Coral and Navy, Cyan Glow, Cyan to Blue, Deep Amber, \
         Deep Azure, Deep Cyan, Deep Green, Deep Lime, Deep Magenta, Deep Orange, Deep Teal, Deep Violet, Forest and Rose, \
         Green Glow, Green to Cyan, Indigo and Peach, Lime Glow, Lime to Teal, Magenta Glow, Magenta to Orange, \
         Orange Glow, Orange to Yellow, Pastel Amber, Pastel Azure, Pastel Blue, Pastel Cyan, Pastel Green, Pastel Lime, \
         Pastel Magenta, Pastel Orange, Pastel Red, Pastel Teal, Pastel Violet, Pastel Yellow, Pentagram Coral, \
         Pentagram Teal, Plum and Lime, Red Glow, Red to Amber, Soft Amber, Soft Azure, Soft Blue, Soft Cyan, Soft Green, \
         Soft Lime, Soft Magenta, Soft Orange, Soft Red, Soft Teal, Soft Violet, Soft Yellow, Split Complementary Coral, \
         Split Complementary Teal, Teal Glow, Teal and Gold, Teal to Azure, Tetrad Coral, Tetrad Teal, Triad Coral, \
         Triad Teal, Violet Glow, Violet to Red, Vivid Amber, Vivid Azure, Vivid Blue, Vivid Cyan, Vivid Green, \
         Vivid Lime, Vivid Magenta, Vivid Orange, Vivid Red, Vivid Teal, Vivid Violet, Vivid Yellow, Yellow Glow, \
         Yellow to Green",
    ),
    (
        &["crates/engine/src/font_collection.rs", "crates/font/src/opentype.rs"],
        "(Bold Italic drawing), (Bold drawing), (Italic drawing), (Regular drawing)",
    ),
];

/// How many of the closest texts a report names for a row.
const CLOSEST: usize = 3;

/// The context and the English text of a row.
type Row = (String, String);

/// A string in the code, with its escapes read.
struct Literal {
    text: String,
    /// Whether it is the key of an entry in a JSON object: a colon follows it.
    is_key: bool,
}

/// What [`check`] compares.
struct Input<'a> {
    /// The path and the text of each source file, tests included.
    sources: &'a [(String, String)],
    catalogs: &'a [(String, String)],
    built: &'a [Built<'a>],
    /// The text of [`KNOWN`].
    known: &'a str,
    /// The text of [`KNOWN`] at the base of the change. `None` when the file is not there.
    base: Option<&'a str>,
}

/// What [`check`] found.
#[derive(Debug)]
struct Found {
    /// How many rows were compared. The same row in several catalogs counts once.
    rows: usize,
    languages: usize,
    lost: Vec<Lost>,
    /// The lines of [`KNOWN`] to remove, each with the reason.
    lines: Vec<(String, &'static str)>,
    /// The texts of [`BUILT`] to remove or correct, each with the reason.
    built: Vec<(String, String)>,
}

/// A row whose English text is in no string of the code.
#[derive(Debug, PartialEq, Eq)]
struct Lost {
    context: String,
    text: String,
    languages: Vec<String>,
    /// The closest texts of the code that have no row.
    closest: Vec<String>,
}

/// The second check of `cargo xtask catalog-rows`: fails when a catalog has a row whose English text is in no
/// string of the code.
pub fn run(root: &Path) -> Result<(), String> {
    let files = crate::repo_files(root)?;
    let read = |is_read: &dyn Fn(&str) -> bool| {
        let paths: Vec<String> = files.iter().filter(|path| is_read(path)).cloned().collect();
        read_all(root, &paths)
    };
    let catalogs = read(&|path| path.strip_prefix(CATALOGS).is_some_and(|name| !name.contains('/') && name.ends_with(".tsv")))?;
    let mut sources = read(&|path| is_scanned(path) && !path.starts_with("xtask/"))?;
    parameters_have_files(&sources)?;
    sources.extend(shared(&crate::pdf_deps::resolved(root)?)?);
    let known = read_small(root, KNOWN).unwrap_or_default();
    let base = match find_base(root, None)? {
        Some(revision) => texts_at(root, &revision, &[KNOWN.to_owned()])?.remove(KNOWN),
        None => {
            println!("catalog-rows: {KNOWN} is not compared with main, because this clone has no upstream/main or origin/main");
            None
        }
    };
    let found = check(&Input { sources: &sources, catalogs: &catalogs, built: BUILT, known: &known, base: base.as_deref() })?;
    let report = report(&found);
    if !report.is_empty() {
        return Err(report);
    }
    println!("catalog-rows: the English text of {} rows in {} catalogs is in the code or in {KNOWN}", found.rows, found.languages);
    Ok(())
}

/// What `found` says to change. It is empty when there is nothing to change.
fn report(found: &Found) -> String {
    let mut parts = vec![];
    if !found.lost.is_empty() {
        let quoted = |texts: &[String]| texts.iter().map(|text| format!("{text:?}")).collect::<Vec<_>>().join(", ");
        let row = |lost: &Lost| {
            let context = if lost.context.is_empty() { String::new() } else { format!(" with the context `{}`", lost.context) };
            let languages = if lost.languages.len() == found.languages { "every catalog".to_owned() } else { lost.languages.join(", ") };
            let closest = if lost.closest.is_empty() { String::new() } else { format!(": close to {}", quoted(&lost.closest)) };
            format!("  {:?}{context} ({languages}){closest}", lost.text)
        };
        parts.push(format!(
            "catalog-rows: {} row(s) whose English text is in no string of the code:\n{}\n\
             Give the row the new English text in each catalog named, `{CATALOGS}<code>.tsv`, and keep its translation when the \
             meaning is the same. Remove the row when the app no longer shows the text. Add a text that the code puts together \
             while it runs to `BUILT` in {}. A change cannot add a row to {KNOWN}.",
            found.lost.len(),
            found.lost.iter().map(row).collect::<Vec<_>>().join("\n"),
            file!()
        ));
    }
    if !found.lines.is_empty() {
        let lines: Vec<String> = found.lines.iter().map(|(line, why)| format!("  {line}: {why}")).collect();
        parts.push(format!("catalog-rows: remove {} line(s) from {KNOWN}:\n{}", lines.len(), lines.join("\n")));
    }
    if !found.built.is_empty() {
        let texts: Vec<String> = found.built.iter().map(|(text, why)| format!("  {text:?}: {why}")).collect();
        parts.push(format!("catalog-rows: remove or correct {} text(s) of `BUILT` in {}:\n{}", texts.len(), file!(), texts.join("\n")));
    }
    parts.join("\n")
}

/// An error when `sources` has no file at [`HUMANIZE`], [`COMMANDS`] or [`EFFECTS`], where [`parameter_labels`] reads.
fn parameters_have_files(sources: &[(String, String)]) -> Result<(), String> {
    let places = [HUMANIZE, COMMANDS, EFFECTS];
    let missing: Vec<&str> = places.into_iter().filter(|place| !sources.iter().any(|(path, _)| path.starts_with(place))).collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(format!("catalog-rows: there is no source file at {}. Correct the path in {}.", missing.join(", "), file!()))
}

/// The entries of an array in the output of `cargo metadata`.
fn entries(array: &Value) -> impl Iterator<Item = &Value> {
    array.as_array().into_iter().flatten()
}

/// The ids of the packages whose code can ship, from `metadata`, the output of `cargo metadata`: the packages of
/// this repository without `xtask` and the crates for tests, and each package that one of these uses through a
/// dependency that is not only for tests or build scripts.
fn packages_that_ship(metadata: &Value) -> HashSet<&str> {
    let root = Path::new(metadata["workspace_root"].as_str().unwrap_or_default());
    let members: HashSet<&str> = entries(&metadata["workspace_members"]).filter_map(Value::as_str).collect();
    let ships = |package: &&Value| {
        let manifest = Path::new(package["manifest_path"].as_str().unwrap_or_default());
        let path = manifest.strip_prefix(root).unwrap_or(manifest).to_string_lossy().replace('\\', "/");
        !path.starts_with("xtask/") && !is_test_file(&path)
    };
    let packages = entries(&metadata["packages"]).filter(ships).filter_map(|package| package["id"].as_str());
    let mut open: Vec<&str> = packages.filter(|id| members.contains(id)).collect();

    let is_normal = |dependency: &&Value| entries(&dependency["dep_kinds"]).any(|kind| kind["kind"].is_null());
    let mut used: HashMap<&str, Vec<&str>> = HashMap::new();
    for node in entries(&metadata["resolve"]["nodes"]) {
        let packages = entries(&node["deps"]).filter(is_normal).filter_map(|dependency| dependency["pkg"].as_str());
        used.insert(node["id"].as_str().unwrap_or_default(), packages.collect());
    }
    let mut found = HashSet::new();
    while let Some(id) = open.pop() {
        if found.insert(id) {
            open.extend(used.get(id).into_iter().flatten());
        }
    }
    found
}

/// The sources of the crates of craft-libs whose code can ship, from `metadata`, the output of `cargo metadata`.
/// Each crate is named as a folder of `craft-libs/crates`, so that the module files of two crates stay apart. The tests
/// are among them. They show which files only tests include.
fn shared(metadata: &Value) -> Result<Vec<(String, String)>, String> {
    let source = format!("git+{REPO}?");
    let used = packages_that_ship(metadata);
    let mut read = vec![];
    for package in entries(&metadata["packages"]) {
        let text = |key: &str| package[key].as_str().unwrap_or_default();
        if !text("source").starts_with(&source) || !used.contains(text("id")) {
            continue;
        }
        let Some(folder) = Path::new(text("manifest_path")).parent() else { continue };
        let mut files = vec![];
        crate::grant_sites::sources_and_tests(folder, &mut files);
        let inside = files.iter().filter_map(|file| file.strip_prefix(folder).ok());
        let inside: Vec<String> = inside.map(|path| path.to_string_lossy().replace('\\', "/")).collect();
        let sources = read_all(folder, &inside).map_err(|e| format!("{}: {e}", folder.display()))?;
        read.extend(sources.into_iter().map(|(path, src)| (format!("craft-libs/crates/{}/{path}", text("name")), src)));
    }
    if read.is_empty() {
        return Err(format!("catalog-rows: cargo metadata names no crate of {REPO} that the app uses"));
    }
    Ok(read)
}

/// Compares the rows of the catalogs with the strings of the code. An error when there is no catalog.
fn check(input: &Input) -> Result<Found, String> {
    let mut catalogs: BTreeMap<String, Rows> = BTreeMap::new();
    for (path, text) in input.catalogs {
        // The first of two catalogs whose codes differ in case alone counts, as in the app.
        if let Some(code) = code(path) {
            catalogs.entry(code).or_insert_with(|| rows_of(text));
        }
    }
    if catalogs.is_empty() {
        return Err(format!("catalog-rows: no catalogs in {CATALOGS}"));
    }
    // Each row that is compared, with its languages.
    let mut rows: HashMap<&Row, Vec<&str>> = HashMap::new();
    for (code, of_language) in &catalogs {
        for row in of_language.keys().filter(|(context, _)| !context.starts_with('@') || context == "@plural") {
            rows.entry(row).or_default().push(code);
        }
    }

    let files = strings(input.sources);
    let texts: HashSet<&str> = files.iter().flat_map(|(_, strings)| strings).map(|string| string.text.as_str()).collect();
    let made = parameter_labels(input.sources, &files);
    let built: HashSet<&str> = input.built.iter().flat_map(|(_, list)| list.split(", ")).collect();
    let has_text = |(context, text): &Row| match context.as_str() {
        "@plural" => text.split('|').all(|form| texts.contains(form)),
        "" => texts.contains(text.as_str()) || made.contains(text) || built.contains(text.as_str()),
        _ => texts.contains(text.as_str()),
    };
    let mut lost: BTreeMap<String, (&Row, Vec<&str>)> = BTreeMap::new();
    for (&row, languages) in &rows {
        let (context, text) = row;
        if has_text(row) {
            continue;
        }
        let others = endings(text).filter(|other| !context.starts_with('@') && texts.contains(other.as_str()));
        let others: Vec<Row> = others.map(|other| (context.clone(), other)).collect();
        let has_other = |code: &str| catalogs.get(code).is_some_and(|rows| others.iter().any(|other| rows.contains_key(other)));
        let languages: Vec<&str> = languages.iter().copied().filter(|code| !has_other(code)).collect();
        if !languages.is_empty() {
            lost.insert(written(row), (row, languages));
        }
    }

    let (known, at_base) = (listed(input.known), input.base.map(listed));
    let every: HashSet<String> = rows.keys().copied().map(written).collect();
    let mut lines = vec![];
    for &line in known.iter().filter(|line| !lost.contains_key(**line)) {
        lines.push((line.to_owned(), if every.contains(line) { "the code has the text" } else { "no catalog has the row" }));
    }
    let is_known = |line: &str| known.contains(line) && at_base.as_ref().is_none_or(|base| base.contains(line));
    let lost: Vec<(&Row, Vec<&str>)> = lost.into_iter().filter(|(line, _)| !is_known(line)).map(|(_, row)| row).collect();

    let mut labels: Vec<(&str, BTreeSet<String>)> = vec![];
    if !lost.is_empty() {
        let made = made.iter().map(String::as_str).filter(|label| !texts.contains(label));
        labels.extend(texts.iter().copied().chain(made).filter(|text| is_label(text)).map(|text| (text, words_of(text))));
    }
    let lost = parallel::map(&lost, |(row, languages)| {
        let (context, text) = *row;
        let lacks_row = |label: &str| {
            let row = (context.clone(), label.to_owned());
            languages.iter().any(|code| catalogs.get(*code).is_some_and(|rows| !rows.contains_key(&row)))
        };
        let closest = closest(text, &labels, &lacks_row);
        Lost { context: context.clone(), text: text.clone(), languages: languages.iter().map(|code| (*code).to_owned()).collect(), closest }
    });
    let built = input.built.iter().flat_map(|entry| unused_texts(entry, &files, &rows)).collect();
    Ok(Found { rows: rows.len(), languages: catalogs.len(), lost, lines, built })
}

/// The texts of an entry of [`BUILT`] that no catalog has a row for, or with a word that is in no string of the
/// files of the entry, each with the reason.
fn unused_texts((paths, list): &Built, files: &[(String, Vec<Literal>)], rows: &HashMap<&Row, Vec<&str>>) -> Vec<(String, String)> {
    let strings = files.iter().filter(|(path, _)| paths.contains(&path.as_str())).flat_map(|(_, strings)| strings);
    let words: BTreeSet<String> = strings.flat_map(|string| words_of(&string.text)).collect();
    let mut unused = vec![];
    for text in list.split(", ") {
        if let Some(word) = words_of(text).difference(&words).next() {
            unused.push((text.to_owned(), format!("no string of {} has the word `{word}`", paths.join(" or "))));
        } else if !rows.contains_key(&(String::new(), text.to_owned())) {
            unused.push((text.to_owned(), "no catalog has the row".to_owned()));
        }
    }
    unused
}

/// Each file of `sources` with code that ships, and the strings of that code.
fn strings(sources: &[(String, String)]) -> Vec<(String, Vec<Literal>)> {
    let code: Vec<&(String, String)> = sources.iter().filter(|(path, _)| !is_test_file(path)).collect();
    let found = parallel::map(&code, |(path, src)| (path.clone(), strings_of(path, src)));
    let found: Vec<_> = found.into_iter().filter(|(_, strings)| !strings.is_empty()).collect();
    let paths: Vec<String> = found.iter().map(|(path, _)| path.clone()).collect();
    let of_tests = kept_to_tests_in(&paths, sources);
    found.into_iter().filter(|(path, _)| !of_tests.contains(path)).collect()
}

/// The strings in the code of `src` that ships when its module does.
fn strings_of(path: &str, src: &str) -> Vec<Literal> {
    // The compiler reads a line break of Windows as `\n`, also inside a string.
    let src = &src.replace("\r\n", "\n");
    let file = File::new(path, src);
    let Some(m) = loops::shipped(&file, &[]) else { return vec![] };
    let quotes: Vec<usize> = (0..m.len()).filter(|&at| m[at] == b'"').collect();
    let string = |&[open, close]: &[usize; 2]| {
        // The `r` of a raw string is before its quote and its `#` signs.
        let is_raw = m[..open].iter().rev().find(|&&c| c != b'#') == Some(&b'r');
        let text = &src[open + 1..close];
        let text = if is_raw { text.to_owned() } else { unescape(text) };
        Literal { text, is_key: m.get(skip_ws(&m, close + 1)) == Some(&b':') }
    };
    quotes.as_chunks::<2>().0.iter().map(string).collect()
}

/// The labels of parameters, without the colon. The strings of [`HUMANIZE`] are the labels of some names, and
/// [`label_of`] makes the labels of the others. The names are in the params texts of the commands, which are in
/// [`COMMANDS`] for the engine and in [`MIRROR`] for the app, and they are the keys of the JSON objects in
/// [`EFFECTS`]. `files` has the strings of the files of `sources` that ship. A command in another file or in a
/// test gives no label.
fn parameter_labels(sources: &[(String, String)], files: &[(String, Vec<Literal>)]) -> HashSet<String> {
    let (codes, specs) = command_specs::specs(sources);
    let shipped: HashSet<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
    let ships = |spec: &&command_specs::Spec| shipped.contains(codes[spec.code].path.as_str()) && codes[spec.code].ships(spec.at);
    let keys = specs.iter().filter(ships).filter_map(|spec| command_params::listed_keys(&spec.text)).flatten();
    let mut labels: HashSet<String> = keys.map(|name| label_of(&name)).collect();
    for (path, strings) in files {
        match path.as_str() {
            HUMANIZE => labels.extend(strings.iter().filter_map(|string| string.text.strip_suffix(':')).map(str::to_owned)),
            MIRROR => {
                let keys = strings.iter().filter_map(|string| command_params::listed_keys(&string.text)).flatten();
                labels.extend(keys.map(|name| label_of(&name)));
            }
            path if path.starts_with(EFFECTS) => labels.extend(strings.iter().filter(|string| string.is_key).map(|string| label_of(&string.text))),
            _ => {}
        }
    }
    labels
}

/// The label that `humanize` in [`HUMANIZE`] makes from `name` when the name has no label of its own, without
/// the colon: the first letter is uppercase, and each later uppercase letter has a space before it.
fn label_of(name: &str) -> String {
    let mut letters = name.chars();
    let mut label: String = letters.next().into_iter().flat_map(char::to_uppercase).collect();
    for letter in letters {
        if letter.is_uppercase() {
            label.push(' ');
        }
        label.push(letter);
    }
    label
}

/// A row as [`KNOWN`] lists it.
fn written((context, text): &Row) -> String {
    let column = |text: &str| text.replace('\\', "\\\\").replace('\n', "\\n").replace('\t', "\\t");
    let line = format!("{}\t{}", column(context), column(text));
    match line.strip_suffix(' ') {
        Some(start) => format!("{start}\\s"),
        None => line,
    }
}

/// The rows that the text of [`KNOWN`] lists. A line that starts with `#` is a comment.
fn listed(known: &str) -> BTreeSet<&str> {
    known.lines().filter(|line| !line.trim().is_empty() && !line.starts_with('#')).collect()
}

/// `text` with each other ending of a label: none, `:` or `…`.
fn endings(text: &str) -> impl Iterator<Item = String> {
    let stem = text.strip_suffix([':', '…']).unwrap_or(text);
    ["", ":", "…"].into_iter().map(move |ending| format!("{stem}{ending}")).filter(move |other| other != text)
}

/// Whether `text` can be a label: it has a letter, and it has a space or starts with an uppercase letter.
fn is_label(text: &str) -> bool {
    text.len() < 200 && text.contains(char::is_alphabetic) && (text.contains(' ') || text.starts_with(char::is_uppercase))
}

/// The words of `text` in lowercase.
fn words_of(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_lowercase).collect()
}

/// Up to [`CLOSEST`] of the `labels` that `lacks_row` accepts and that share at least half of their words with
/// `text` and half of the words of `text`. The label that shares the most words is first, and of two that share
/// as many the shorter one.
fn closest(text: &str, labels: &[(&str, BTreeSet<String>)], lacks_row: &dyn Fn(&str) -> bool) -> Vec<String> {
    let words = words_of(text);
    let mut close: Vec<(Reverse<usize>, usize, &str)> = vec![];
    for (label, others) in labels {
        let shared = words.intersection(others).count();
        if shared > 0 && 2 * shared >= words.len().max(others.len()) && lacks_row(label) {
            close.push((Reverse(shared), label.len(), *label));
        }
    }
    close.sort_unstable();
    close.into_iter().take(CLOSEST).map(|(_, _, label)| label.to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;

    use super::*;

    const APP: &str = "crates/app/src/lib.rs";

    fn owned(files: &[(&str, &str)]) -> Vec<(String, String)> {
        files.iter().map(|&(path, text)| (path.to_owned(), text.to_owned())).collect()
    }

    /// The rows of a catalog for these English texts, which are written as a catalog writes them.
    fn rows(texts: &[&str]) -> String {
        texts.iter().map(|text| format!("\t{text}\t{text}\n")).collect()
    }

    /// The code of an app that shows `labels`.
    fn app(labels: &[&str]) -> String {
        format!("fn labels() {{ show(&{labels:?}); }}\n")
    }

    /// What the check finds for the code `app` and for `catalogs`, each a language and its rows.
    fn found(app: &str, catalogs: &[(&str, &str)], built: &[Built], known: &str, base: Option<&str>) -> Found {
        found_in(&[(APP, app)], catalogs, built, known, base)
    }

    fn found_in(sources: &[(&str, &str)], catalogs: &[(&str, &str)], built: &[Built], known: &str, base: Option<&str>) -> Found {
        let catalogs: Vec<(String, String)> = catalogs.iter().map(|(code, rows)| (format!("{CATALOGS}{code}.tsv"), (*rows).to_owned())).collect();
        check(&Input { sources: &owned(sources), catalogs: &catalogs, built, known, base }).unwrap()
    }

    fn texts(found: &Found) -> Vec<&str> {
        found.lost.iter().map(|lost| lost.text.as_str()).collect()
    }

    /// A string in a comment, in a test, in a module that only test builds load or in a file that only tests include is not
    /// shown.
    #[test]
    fn a_row_needs_its_text_in_code_that_ships() {
        let sources = [
            (APP, "mod panel;\n#[cfg(test)]\nmod fixture;\n#[cfg(test)]\n#[path = r\"data/names.rs\"]\nmod names;\n"),
            ("crates/app/src/fixture.rs", "pub const NAME: &str = \"Fixture\";\n"),
            ("crates/app/src/data/names.rs", "pub const NAME: &str = \"Named\";\n"),
            (
                "crates/app/src/panel.rs",
                "// \"Comment\"\nconst TITLE: &str = \"Layers\";\ninclude!(\"both.rs\");\n#[cfg(test)]\nmod checks {\n    \
                 const TITLE: &str = \"Tested\";\n    include!(\"included.rs\");\n    include!(\"both.rs\");\n}\n",
            ),
            ("crates/app/src/included.rs", "const NAME: &str = \"Included\";\n"),
            ("crates/app/src/both.rs", "const KIND: &str = \"Shared\";\n"),
            ("crates/app/tests/panel.rs", "const TITLE: &str = \"Integration\";\n"),
        ];
        let rows = rows(&["Comment", "Fixture", "Included", "Integration", "Layers", "Named", "Shared", "Tested"]);
        let found = found_in(&sources, &[("de", &rows)], &[], "", None);
        assert_eq!(texts(&found), ["Comment", "Fixture", "Included", "Integration", "Named", "Tested"]);
        assert_eq!((found.rows, found.languages), (8, 1));
    }

    #[test]
    fn the_strings_are_compared_with_their_escapes_read() {
        let code = r##"fn labels() { show(&["First\nSecond", "C:\\old", r"C:\new", r#"Say "Yes""#, "More\u{2026}", "One \
            line"]); }"##;
        let rows = rows(&[r"First\nSecond", r"C:\\old", r"C:\\new", r#"Say "Yes""#, "More…", "One line", r"Third\nFourth"]);
        let found = found(code, &[("de", &rows)], &[], "", None);
        assert_eq!(texts(&found), ["Third\nFourth"]);
    }

    /// An escape in a string stays as the code writes it.
    #[test]
    fn a_string_over_two_lines_has_one_line_break_in_a_file_from_windows() {
        let code = "fn labels() {\r\n    show(&[\"Left\r\nRight\", r\"Top\r\nBottom\", \"One \\\r\n        line\", \"Tab\\r\\nKey\"]);\r\n}\r\n";
        let rows = rows(&[r"Left\nRight", r"Top\nBottom", "One line", r"Tab\nKey"]);
        let found = found(code, &[("de", &rows)], &[], "", None);
        assert_eq!(texts(&found), ["Tab\nKey"]);
    }

    /// Each plural form is a string of its own. The rows of ids and messages are not compared.
    #[test]
    fn the_context_says_what_a_row_needs() {
        let rows = "@plural\t{n} path|{n} paths\t{n} Pfad|{n} Pfade\n@plural\t{n} layer|{n} layers\t{n} Ebene|{n} Ebenen\n\
                    @id\tlanguage.name\tDeutsch\n@msg\tCannot open {name}.\t{name} kann nicht geöffnet werden.\n\
                    menu\tOpen\tÖffnen\nstate\tClosed\tGeschlossen\n";
        let found = found(&app(&["{n} path", "{n} paths", "{n} layer", "Open"]), &[("de", rows)], &[], "", None);
        let lost: Vec<(&str, &str)> = found.lost.iter().map(|lost| (lost.context.as_str(), lost.text.as_str())).collect();
        assert_eq!(lost, [("@plural", "{n} layer|{n} layers"), ("state", "Closed")]);
        assert_eq!(found.rows, 4);
    }

    /// The French catalog has no row for the label without the colon.
    #[test]
    fn a_text_with_another_ending_needs_a_row_for_that_ending() {
        let german = "\tWithin:\tInnerhalb:\n\tWithin\tInnerhalb\n\tExport\tExportieren\n\tExport…\tExportieren…\n";
        let found = found(&app(&["Within", "Export…"]), &[("de", german), ("fr", "\tWithin:\tÀ moins de :\n")], &[], "", None);
        let lost = Lost { context: String::new(), text: "Within:".into(), languages: vec!["fr".into()], closest: vec!["Within".into()] };
        assert_eq!(found.lost, [lost]);
    }

    /// The values of parameters and the names in other texts and files give no label. Such a label has no colon, and its
    /// row has no context.
    #[test]
    fn a_label_that_the_app_makes_from_the_name_of_a_parameter_counts() {
        let commands = r#"
pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!("text.area", "Area Options…", [], None, "{ids?, firstBaseline?: capHeight|ascent, rowGap: pt} sets the frame", ok, run)]
}
const UNIT: &str = "{lineGap} mm";
"#;
        let mirror = r#"
pub const UI_COMMANDS: &[(&str, &str, &str, &str)] = &[
    ("view.rotate", "Rotate View", "", "{viewAngle: degrees} turns the view"),
];
"#;
        let sources = [
            ("crates/effects/src/registry.rs", "fn defaults() { json!({ \"strokeWidth\": 2, \"join\" : \"roundJoin\" }); }\n"),
            ("crates/engine/src/cmd/text.rs", commands),
            (MIRROR, mirror),
            (HUMANIZE, "fn humanize() { show(\"Dash 1:\"); }\n"),
            (APP, "fn values() { show(json!({ \"lineHeight\": 1 }), \"Gap 1:\", \"{tabWidth}\"); }\n"),
        ];
        let labels = [
            "Cap Height",
            "Dash 1",
            "First Baseline",
            "Gap 1",
            "Join",
            "Line Gap",
            "Line Height",
            "Round Join",
            "Row Gap",
            "Stroke Width",
            "Stroke Width:",
            "Tab Width",
            "View Angle",
        ];
        let rows = format!("{}menu\tStroke Width\tKonturbreite\n", rows(&labels));
        let found = found_in(&sources, &[("de", &rows)], &[], "", None);
        let lost: Vec<(&str, &str)> = found.lost.iter().map(|lost| (lost.context.as_str(), lost.text.as_str())).collect();
        assert_eq!(
            lost,
            [
                ("", "Cap Height"),
                ("", "Gap 1"),
                ("", "Line Gap"),
                ("", "Line Height"),
                ("", "Round Join"),
                ("", "Stroke Width:"),
                ("", "Tab Width"),
                ("menu", "Stroke Width")
            ]
        );
    }

    #[test]
    fn a_command_that_only_test_builds_have_gives_no_label() {
        let command = |params: &str| {
            format!("fn specs() -> Vec<CommandSpec> {{\n    vec![cmd!(\"text.area\", \"Area Options…\", [], None, \"{params}\", ok, run)]\n}}\n")
        };
        let fixture = command("{fileName?}");
        let text = format!("{}#[cfg(test)]\nmod checks {{\n{}}}\n", command("{rowGap?}"), command("{oldName?}"));
        let sources = [
            ("crates/engine/src/lib.rs", "mod text;\n#[cfg(test)]\nmod fixture;\n"),
            ("crates/engine/src/fixture.rs", fixture.as_str()),
            ("crates/engine/src/text.rs", text.as_str()),
        ];
        let found = found_in(&sources, &[("de", &rows(&["File Name", "Old Name", "Row Gap"]))], &[], "", None);
        assert_eq!(texts(&found), ["File Name", "Old Name"]);
    }

    #[test]
    fn a_command_of_a_macro_gives_a_label_where_code_that_ships_uses_the_macro() {
        // The second macro has the parameters in its own text.
        let text = r#"
const fn spec(id: &'static str, label: &'static str, params: &'static str, run: Run) -> CommandSpec {
    CommandSpec { id, label, params, run }
}
macro_rules! area {
    ($id:literal, $params:literal) => {
        vec![spec($id, "Area", $params, run)]
    };
}
macro_rules! fixed {
    ($run:expr) => {
        vec![spec("text.fixed", "Fixed", "{fixedName?}", $run)]
    };
}
fn specs() -> Vec<CommandSpec> {
    let mut v = area!("text.area", "{lineGap?}");
    #[cfg(test)]
    let late: Result<Vec<CommandSpec>, Error> = Ok(area!("text.late", "{lateName?}"));
    #[cfg(test)]
    if late.is_ok() {
        v.extend(late);
    } else {
        v.extend(area!("text.next", "{nextName?}"));
    }
    v
}
#[cfg(test)]
mod checks {
    fn specs() -> Vec<CommandSpec> {
        let mut v = area!("text.old", "{oldName?}");
        v.extend(fixed!(run));
        v
    }
}
"#;
        let lost = |text: &str, other: &str| -> Vec<String> {
            let lib = ("crates/engine/src/lib.rs", "#[macro_use]\nmod text;\nmod other;\n");
            let sources = [lib, ("crates/engine/src/text.rs", text), ("crates/engine/src/other.rs", other)];
            let rows = rows(&["Fixed Name", "Late Name", "Line Gap", "Next Name", "Old Name"]);
            let found = found_in(&sources, &[("de", &rows)], &[], "", None);
            texts(&found).into_iter().map(str::to_owned).collect()
        };
        assert_eq!(lost(text, ""), ["Fixed Name", "Late Name", "Next Name", "Old Name"]);
        assert_eq!(lost(&text.replace("#[cfg(test)]\n", ""), ""), [""; 0], "all of the code ships");
        let other = "fn specs() -> Vec<CommandSpec> {\n    fixed!(run)\n}\n";
        assert_eq!(lost(text, other), ["Late Name", "Next Name", "Old Name"], "another file uses the macro");
        let other = format!("// See `fixed!(run)`.\n#[cfg(test)]\nmod checks {{\n{other}}}\n");
        assert_eq!(lost(text, &other), ["Fixed Name", "Late Name", "Next Name", "Old Name"], "a test of another file uses the macro");
    }

    #[test]
    fn the_row_of_a_renamed_parameter_is_reported_with_its_new_label() {
        let effects = "fn defaults() { json!({ \"strokeLength\": 2, \"edgeWidth\": 1 }); }\n";
        let found = found_in(&[("crates/effects/src/registry.rs", effects)], &[("de", &rows(&["Edge Width", "Stroke Width"]))], &[], "", None);
        let lost = Lost { context: String::new(), text: "Stroke Width".into(), languages: vec!["de".into()], closest: vec!["Stroke Length".into()] };
        assert_eq!(found.lost, [lost]);
    }

    #[test]
    fn a_moved_file_with_names_of_parameters_is_an_error() {
        let mut sources = owned(&[(HUMANIZE, ""), ("crates/effects/src/lib.rs", "")]);
        let error = parameters_have_files(&sources).unwrap_err();
        assert!(error.contains(COMMANDS) && !error.contains(HUMANIZE) && !error.contains(EFFECTS), "{error}");
        sources.push(("crates/engine/src/cmd/text.rs".into(), String::new()));
        assert_eq!(parameters_have_files(&sources), Ok(()));
        sources.remove(0);
        let error = parameters_have_files(&sources).unwrap_err();
        assert!(error.contains(HUMANIZE) && !error.contains(COMMANDS) && !error.contains(EFFECTS), "{error}");
    }

    #[test]
    fn a_reworded_label_is_reported_with_the_closest_text_that_has_no_row() {
        let labels = [
            "Align Text to Bottom",
            "Align Text to Top",
            "Align Top Edges",
            "Center Text Vertically",
            "Close paths when ends are within",
            "Edit selected paths",
            "Edit selected paths within",
            "Justify Text Vertically",
        ];
        let old =
            ["Align Bottom", "Align Center", "Align Top", "Close paths when ends are within:", "Edit selected paths within:", "Justify Vertically"];
        let rows = rows(&[&old[..], &["Align Top Edges"]].concat());
        let found = found(&app(&labels), &[("de", &rows), ("fr", &rows)], &[], "", None);
        let closest: Vec<(&str, Vec<&str>)> =
            found.lost.iter().map(|lost| (lost.text.as_str(), lost.closest.iter().map(String::as_str).collect())).collect();
        let expected = [
            ("Align Bottom", vec!["Align Text to Bottom"]),
            ("Align Center", vec![]),
            ("Align Top", vec!["Align Text to Top"]),
            ("Close paths when ends are within:", vec!["Close paths when ends are within"]),
            ("Edit selected paths within:", vec!["Edit selected paths within", "Edit selected paths"]),
            ("Justify Vertically", vec!["Justify Text Vertically"]),
        ];
        assert_eq!(closest, expected);
    }

    #[test]
    fn the_closest_texts_share_the_most_words() {
        let labels = ["Open Recent File", "Open File", "Open a Recent Document", "Close File", "Open the File", "Open File in New Window", "File"];
        let labels: Vec<(&str, BTreeSet<String>)> = labels.iter().map(|label| (*label, words_of(label))).collect();
        assert_eq!(closest("Open file…", &labels, &|_| true), ["Open File", "Open the File", "Open Recent File"]);
        assert_eq!(closest("Open file…", &labels, &|label| label != "Open File"), ["Open the File", "Open Recent File", "File"]);
        assert_eq!(closest("…", &labels, &|_| true), Vec::<String>::new());
    }

    /// A space at the end of a row is `\s` in its line, and the file can have the line endings of Windows.
    #[test]
    fn a_listed_row_needs_no_text() {
        let rows = format!("{}menu\tOld\tAlt\n", rows(&["Gone", "Gone  ", "Left ", r"Two\nlines", "Back", "Lost"]));
        let known = "# Rows without a text.\r\n\r\n\tBack\r\n\tGone \\s\r\n\tLeft\r\n\tTwo\\nlines\r\nmenu\tOld\r\n";
        let found = found(&app(&["Back"]), &[("de", &rows)], &[], known, None);
        assert_eq!(texts(&found), ["Gone", "Left ", "Lost"]);
        let lines: Vec<&str> = found.lines.iter().map(|(line, _)| line.as_str()).collect();
        assert_eq!(lines, ["\tBack", "\tLeft"]);
        assert_ne!(found.lines[0].1, found.lines[1].1);
    }

    #[test]
    fn a_change_cannot_add_a_line_to_the_list() {
        let rows = rows(&["Older", "Reworded"]);
        let found = |base| found(&app(&["New"]), &[("de", &rows)], &[], "\tOlder\n\tReworded\n", base);
        assert_eq!(texts(&found(Some("\tOlder\n\tRemoved\n"))), ["Reworded"]);
        // The change that adds the file lists the rows that it finds.
        assert_eq!(texts(&found(None)), [""; 0]);
    }

    #[test]
    fn a_text_that_the_code_builds_needs_its_words_and_a_row() {
        let code = "fn names() { [\"Amber\", \"Teal\"].map(|hue| format!(\"{hue} Glow\")) }";
        let built: &[Built] = &[(&[APP], "Amber Glow, Amber Shine, Teal Glow"), (&["crates/app/src/gone.rs"], "Amber Fade")];
        let rows = rows(&["Amber Fade", "Amber Glow", "Amber Shine", "Red Glow"]);
        let found = found(code, &[("de", &rows)], built, "", None);
        assert_eq!(texts(&found), ["Red Glow"]);
        let unused: Vec<&str> = found.built.iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(unused, ["Amber Shine", "Teal Glow", "Amber Fade"]);
        assert!(found.built[0].1.contains(APP) && found.built[0].1.contains("`shine`"), "{}", found.built[0].1);
    }

    /// A package that another one uses, and the kind of the dependency.
    type Used<'a> = (&'a str, Option<&'a str>);

    /// The folder of a package, its source, which a package of this repository lacks, and the packages that it uses.
    type Package<'a> = (&'a str, Option<&'a str>, &'a [Used<'a>]);

    /// The output of `cargo metadata` for `packages` with their folders in `folder`.
    fn metadata(folder: &Path, packages: &[Package]) -> Value {
        let id = |path: &str| format!("id of {path}");
        let package = |&(path, source, _): &Package| {
            let name = path.rsplit('/').next();
            json!({ "id": id(path), "name": name, "source": source, "manifest_path": folder.join(path).join("Cargo.toml") })
        };
        let node = |&(path, _, used): &Package| {
            let used: Vec<Value> =
                used.iter().map(|&(path, kind)| json!({ "pkg": id(path), "dep_kinds": [{ "kind": kind, "target": null }] })).collect();
            json!({ "id": id(path), "deps": used })
        };
        let members: Vec<String> = packages.iter().filter(|(_, source, _)| source.is_none()).map(|(path, ..)| id(path)).collect();
        json!({
            "packages": packages.iter().map(package).collect::<Vec<_>>(),
            "resolve": { "nodes": packages.iter().map(node).collect::<Vec<_>>() },
            "workspace_members": members,
            "workspace_root": folder,
        })
    }

    /// The crates of craft-libs are found by their source. The texts of their tests, and of a file that only tests include,
    /// do not count.
    #[test]
    fn a_text_of_a_shared_crate_counts() {
        let folder = tempfile::tempdir().unwrap();
        for (path, text) in [
            ("dials/src/lib.rs", "mod knob;\n#[cfg(test)]\nmod tests;\n"),
            ("dials/src/knob.rs", "const TITLE: &str = \"Knob\";\n"),
            ("dials/src/tests.rs", "include!(\"fixture.rs\");\n"),
            ("dials/src/fixture.rs", "const TITLE: &str = \"Only Tests\";\n"),
            ("dials/tests/knob.rs", "const TITLE: &str = \"Tested\";\n"),
            ("other/src/lib.rs", "const TITLE: &str = \"Other\";\n"),
        ] {
            let path = folder.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let source = format!("git+{REPO}?rev=1#1");
        let app: Package = ("crates/app", None, &[("dials", None), ("other", None)]);
        let other: Package = ("other", Some("registry+https://github.com/rust-lang/crates.io-index"), &[]);
        let mut sources = shared(&metadata(folder.path(), &[app, ("dials", Some(&source), &[]), other])).unwrap();
        sources.sort();
        let paths: Vec<&str> = sources.iter().map(|(path, _)| path.as_str()).collect();
        let expected = ["src/fixture.rs", "src/knob.rs", "src/lib.rs", "src/tests.rs", "tests/knob.rs"];
        assert_eq!(paths, expected.map(|path| format!("craft-libs/crates/dials/{path}")));

        let catalogs = [(format!("{CATALOGS}de.tsv"), rows(&["Knob", "Only Tests", "Other", "Tested"]))];
        let found = check(&Input { sources: &sources, catalogs: &catalogs, built: &[], known: "", base: None }).unwrap();
        assert_eq!(texts(&found), ["Only Tests", "Other", "Tested"]);

        let error = shared(&metadata(folder.path(), &[app, other])).unwrap_err();
        assert!(error.contains(REPO), "{error}");
    }

    /// The app uses `dials`, which uses `knobs`. Only tests, a build script and `xtask` use the others.
    #[test]
    fn a_shared_crate_that_only_tests_use_does_not_ship() {
        let source = format!("git+{REPO}?rev=1#1");
        let source = Some(source.as_str());
        let metadata = metadata(
            Path::new("C:/work"),
            &[
                ("crates/app", None, &[("dials", None), ("fixtures", Some("dev")), ("icons", Some("build"))]),
                ("crates/testkit", None, &[("samples", None), ("crates/app", None)]),
                ("xtask", None, &[("reports", None)]),
                ("dials", source, &[("knobs", None), ("fixtures", Some("dev"))]),
                ("knobs", source, &[("dials", None)]),
                ("fixtures", source, &[("samples", None)]),
                ("icons", source, &[]),
                ("samples", source, &[]),
                ("reports", source, &[]),
            ],
        );
        let mut shipped: Vec<&str> = packages_that_ship(&metadata).into_iter().collect();
        shipped.sort_unstable();
        assert_eq!(shipped, ["id of crates/app", "id of dials", "id of knobs"]);
    }

    #[test]
    fn the_report_names_what_to_change() {
        let (both, german) = (rows(&["Align Top"]), format!("menu\tOld\tAlt\n{}", rows(&["Align Top", "Layers"])));
        let built: &[Built] = &[(&[APP], "Layers Glow")];
        let found = found(&app(&["Align Text to Top", "Layers"]), &[("de", &german), ("fr", &both)], built, "\tLayers\n", None);
        let report = report(&found);
        let rows: Vec<&str> = report.lines().filter(|line| line.starts_with("  ")).collect();
        let [first, second, line, text] = rows[..] else { panic!("{report}") };
        assert_eq!(first, "  \"Align Top\" (every catalog): close to \"Align Text to Top\"");
        assert_eq!(second, "  \"Old\" with the context `menu` (de)");
        assert!(line.starts_with("  \tLayers: "), "{line}");
        assert!(text.starts_with("  \"Layers Glow\": "), "{text}");
        assert!(report.contains(KNOWN) && report.contains("`BUILT`"), "{report}");
    }

    #[test]
    fn the_report_is_empty_when_every_row_has_a_text() {
        let found = found(&app(&["Layers"]), &[("de", &rows(&["Layers"]))], &[], "", None);
        assert_eq!((report(&found).as_str(), found.rows), ("", 1));
    }

    /// The catalogs of `en` and `pseudo` are not read, as in the app.
    #[test]
    fn a_tree_without_catalogs_is_an_error() {
        let catalogs = [(format!("{CATALOGS}en.tsv"), rows(&["Layers"]))];
        let error = check(&Input { sources: &[], catalogs: &catalogs, built: &[], known: "", base: None }).unwrap_err();
        assert!(error.contains(CATALOGS), "{error}");
    }
}
