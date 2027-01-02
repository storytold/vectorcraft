//! The `catalog-rows` step: the strings that a test needs a row for, against the language catalogs.
//!
//! A string without a translation is shown in English and fails nothing, but a few tests of the
//! interface list strings that every catalog has to translate. Those tests run in the shards. This step
//! finds the same missing rows in the text of the sources and the catalogs, without building the
//! interface: after a change that adds a language, adds a string to one of the lists or edits the English
//! text of a row.
//!
//! [`LISTS`] names each list and the test that checks it. The step reads the strings that are written out
//! in the list and looks them up as `craft-i18n` does: by context and English text, in the catalog of the
//! language and then, for a region (`pt-br`), in the one of its parent. It leaves out a row that the app
//! drops when it reads the catalog. Strings that a test collects while it runs, such as the menus of the
//! Command Palette's results that share a name, are not checked.
//!
//! The step also finds a `@msg` row that no message reaches: an earlier row of the catalog has the same text
//! with other names for the placeholders, as `no swatch {name}` after `no swatch {n}`. The app takes the first
//! of them for every message, so the translation of the other one is never shown.

use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use super::flow::{Span, unborrowed};
use super::{calls_at, in_regions, item_at, literals_in, mask, matching, read_all, skip_ws, split_args, test_regions, tests_in, unescape, words};

/// Where the catalogs are, one `<code>.tsv` for each language.
const CATALOGS: &str = "crates/ui-egui/src/i18n/";

const I18N_TESTS: &str = "crates/ui-egui/src/i18n/tests.rs";
const PALETTE: &str = "crates/ui-egui/src/palette.rs";

/// The catalogs whose languages translate status and error messages: a constant of [`I18N_TESTS`].
const COMPLETE_MESSAGES: &str = "COMPLETE_MESSAGES";

/// The literals of [`Strings::Messages`] that are not shown as messages: a constant of [`I18N_TESTS`].
const NOT_MESSAGES: &str = "NOT_MESSAGES";

/// Strings that a test needs a row for.
struct List {
    /// The file and the name of the test.
    test: (&'static str, &'static str),
    /// The file that lists the strings.
    file: &'static str,
    strings: Strings,
    /// The contexts of the rows that the test accepts.
    contexts: &'static [&'static str],
    needs: Needs,
    /// The strings that the test leaves out.
    except: &'static [&'static str],
}

/// What the test of a [`List`] needs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Needs {
    /// A row in every catalog.
    Rows,
    /// A row in the catalogs of [`COMPLETE_MESSAGES`].
    MessageRows,
    /// As `MessageRows`, with a translation that is not the English text.
    TranslatedMessages,
}

/// How a file writes the strings of a [`List`].
enum Strings {
    /// The value of a constant.
    Const(&'static str, Pick),
    /// The value of a local of the test.
    Local(&'static str, Pick),
    /// The message that each call of this helper outside tests gives as its second argument: a literal, or
    /// a `format!` with one. A message that the file gives another way, as in `ok_or("…")`, is left to the
    /// test.
    Messages(&'static str),
    /// This string, which the test itself writes out.
    Literal(&'static str),
}

/// The strings of a value.
#[derive(Clone, Copy)]
enum Pick {
    /// The value is a string, or a list of strings.
    All,
    /// The value is a list of tuples whose field at this index is a string or a list of strings.
    Field(usize),
    /// As `Field`, for paths whose parts (`Window › Show Panel`) have a row each.
    PathField(usize),
    /// The value is such a path.
    Path,
}

/// The tests that fail when a catalog has no row for a string that a source writes out.
const LISTS: &[List] = &[
    List {
        test: (I18N_TESTS, "strings_the_ui_shows_are_in_every_complete_catalog"),
        file: I18N_TESTS,
        strings: Strings::Const("UI_STRINGS", Pick::Field(1)),
        contexts: &[""],
        needs: Needs::Rows,
        except: &[],
    },
    List {
        test: (I18N_TESTS, "save_panel_file_types_are_in_complete_catalogs"),
        file: "crates/ui-egui/src/io/save.rs",
        strings: Strings::Const("FILE_TYPES", Pick::Field(0)),
        contexts: &["file-filter", ""],
        needs: Needs::Rows,
        except: &["CSS", "PostScript"],
    },
    List {
        test: (I18N_TESTS, "every_complete_catalog_names_the_page_boxes"),
        file: I18N_TESTS,
        strings: Strings::Local("boxes", Pick::All),
        contexts: &["page-box"],
        needs: Needs::Rows,
        except: &[],
    },
    List {
        test: (PALETTE, "catalogs_translate_the_kind_and_home_words"),
        file: PALETTE,
        strings: Strings::Local("words", Pick::All),
        contexts: &[""],
        needs: Needs::Rows,
        except: &[],
    },
    List {
        test: (PALETTE, "the_paths_of_results_that_share_a_name_translate"),
        file: PALETTE,
        strings: Strings::Const("CONTEXTS", Pick::PathField(1)),
        contexts: &[""],
        needs: Needs::Rows,
        except: &[],
    },
    List {
        test: (PALETTE, "the_paths_of_results_that_share_a_name_translate"),
        file: PALETTE,
        strings: Strings::Const("PANEL_PATH", Pick::Path),
        contexts: &[""],
        needs: Needs::Rows,
        except: &[],
    },
    List {
        test: (PALETTE, "the_paths_of_results_that_share_a_name_translate"),
        file: PALETTE,
        strings: Strings::Literal("Tools"),
        contexts: &[""],
        needs: Needs::Rows,
        except: &[],
    },
    List {
        test: (I18N_TESTS, "script_warning_off_question_is_translated"),
        file: "crates/engine/src/script/dom/preferences.rs",
        strings: Strings::Const("WARNING_OFF_QUESTION", Pick::All),
        contexts: &["@msg"],
        needs: Needs::TranslatedMessages,
        except: &[],
    },
    List {
        test: (I18N_TESTS, "banner_and_recovery_messages_are_translated_in_every_complete_catalog"),
        file: "crates/engine/src/cmd/addons/cutting/banner.rs",
        strings: Strings::Messages("bad"),
        contexts: &["@msg"],
        needs: Needs::MessageRows,
        except: &[],
    },
    List {
        test: (I18N_TESTS, "banner_and_recovery_messages_are_translated_in_every_complete_catalog"),
        file: I18N_TESTS,
        strings: Strings::Local("recovery", Pick::All),
        contexts: &["@msg"],
        needs: Needs::MessageRows,
        except: &[],
    },
];

/// `cargo xtask catalog-rows`: fails when a catalog lacks a row that a test needs.
pub fn run(root: &Path) -> Result<(), String> {
    let catalogs: Vec<String> = crate::repo_files(root)?.into_iter().filter(|path| is_catalog(path)).collect();
    let files: BTreeSet<&str> = LISTS.iter().flat_map(|list| [list.test.0, list.file]).chain([I18N_TESTS]).collect();
    let files: Vec<String> = files.into_iter().map(str::to_owned).collect();
    let catalogs = read_all(root, &catalogs)?;
    let Checked { strings, languages, missing } = check(LISTS, &read_all(root, &files)?, &catalogs)?;
    let hidden: Vec<String> = catalogs.iter().flat_map(|(path, text)| hidden_rows(path, text)).collect();
    let mut problems = vec![];
    if !missing.is_empty() {
        problems.push(format!(
            "catalog-rows: {} string(s) without a row that a test needs:\n{}\nAdd the row to each catalog named, `{CATALOGS}<code>.tsv`. When the English text of a string changes, change it in the rows too.",
            missing.len(),
            missing.join("\n")
        ));
    }
    if !hidden.is_empty() {
        problems.push(format!(
            "catalog-rows: {} message row(s) that an earlier row hides, because the two differ only in the names of their placeholders:\n{}\nKeep one of the two rows, with the names that `message_whole` in crates/ui-egui/src/i18n.rs asks for when it translates a value of the message. The names are not shown, so the row also translates the messages of the other one.",
            hidden.len(),
            hidden.join("\n")
        ));
    }
    if problems.is_empty() {
        println!("catalog-rows: {languages} catalogs have the rows that tests need for {strings} strings, and no message row hides another");
        return Ok(());
    }
    Err(problems.join("\n"))
}

/// Whether the file at `path` is a translation catalog.
pub(super) fn is_catalog(path: &str) -> bool {
    path.strip_prefix(CATALOGS).is_some_and(|name| !name.contains('/') && name.ends_with(".tsv"))
}

/// The `@msg` rows of the catalog `text` whose English text is the one of an earlier row with other names for
/// the placeholders, each with both lines. Two rows with one English text are left to the test of the catalogs.
fn hidden_rows(path: &str, text: &str) -> Vec<String> {
    let mut first: HashMap<String, (usize, String)> = HashMap::new();
    let mut hidden = vec![];
    for (n, line) in lines_of(text).enumerate().filter(|(_, line)| line.starts_with("@msg\t")) {
        let Some(((_, english), _)) = row(line) else { continue };
        match first.entry(shape(&english)) {
            Entry::Vacant(place) => {
                place.insert((n + 1, english));
            }
            Entry::Occupied(place) => {
                let (at, earlier) = place.get();
                if *earlier != english {
                    hidden.push(format!("  {path}:{}: {english:?}, after {earlier:?} on line {at}", n + 1));
                }
            }
        }
    }
    hidden
}

/// The template of a message with the number of each placeholder in place of its name. A name that occurs twice
/// has one number.
fn shape(template: &str) -> String {
    let (mut out, mut rest, mut names) = (String::new(), template, vec![]);
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        if let Some(after) = after.strip_prefix('{') {
            out.push_str("{{");
            rest = after;
        } else if let Some((name, after)) = after.split_once('}') {
            let number = names.iter().position(|known| *known == name).unwrap_or_else(|| {
                names.push(name);
                names.len() - 1
            });
            out.push_str(&format!("{{{number}}}"));
            rest = after;
        } else {
            out.push('{');
            rest = after;
        }
    }
    out + rest
}

/// What [`check`] found.
#[derive(Debug, PartialEq, Eq)]
struct Checked {
    /// How many strings the lists hold.
    strings: usize,
    languages: usize,
    /// Each string that has no row somewhere, with its test and the languages.
    missing: Vec<String>,
}

/// The strings of `lists`, written in `sources`, that one of `catalogs` lacks. An error when a list or its
/// test is not where the entry says, or when a string is not written out.
fn check(lists: &[List], sources: &[(String, String)], catalogs: &[(String, String)]) -> Result<Checked, String> {
    let sources: HashMap<&str, Source> = sources.iter().map(|(path, src)| (path.as_str(), Source::new(path, src))).collect();
    let source = |path: &str| sources.get(path).ok_or_else(|| format!("catalog-rows: {path} was not read"));
    let mut rows: HashMap<String, Rows> = HashMap::new();
    for (path, text) in catalogs {
        // The first of two catalogs whose codes differ in case alone counts, as in the app.
        if let Some(code) = code(path) {
            rows.entry(code).or_insert_with(|| rows_of(text));
        }
    }
    let mut every: Vec<&str> = rows.keys().map(String::as_str).collect();
    every.sort_unstable();
    if every.is_empty() {
        return Err(format!("catalog-rows: no catalogs in {CATALOGS}"));
    }
    let i18n = source(I18N_TESTS)?;
    let constant = |name| i18n.value(name, None).and_then(|value| texts(&value, Pick::All)).map_err(|e| format!("catalog-rows: {I18N_TESTS}: {e}"));
    let (messages, not_messages) = (constant(COMPLETE_MESSAGES)?, constant(NOT_MESSAGES)?);
    if let Some(unknown) = messages.iter().find(|code| !rows.contains_key(code.as_str())) {
        return Err(format!("catalog-rows: {I18N_TESTS}: `{COMPLETE_MESSAGES}` names `{unknown}`, which has no catalog in {CATALOGS}"));
    }
    let (mut strings, mut missing) = (0, vec![]);
    for list in lists {
        let (test_file, test) = list.test;
        if source(test_file)?.function(test).is_none() {
            return Err(format!("catalog-rows: {test_file} has no test `{test}`: change or remove its entry in `LISTS` of {}", file!()));
        }
        let found = source(list.file)?.strings(list, &not_messages).map_err(|e| format!("catalog-rows: {}: {e}", list.file))?;
        let mut needed: Vec<String> = vec![];
        for text in found {
            if !list.except.contains(&text.as_str()) && !needed.contains(&text) {
                needed.push(text);
            }
        }
        strings += needed.len();
        for text in needed {
            // The braces of a message that is looked up as it is shown are doubled in its row.
            let key = if list.needs == Needs::TranslatedMessages { doubled(&text) } else { text.clone() };
            let has = |code: &str| {
                let mut found = list.contexts.iter().filter_map(|context| translation(&rows, code, context, &key));
                found.any(|shown| list.needs != Needs::TranslatedMessages || shown != key)
            };
            let needs = |code: &str| list.needs == Needs::Rows || messages.iter().any(|m| m == code);
            let lacking: Vec<&str> = every.iter().copied().filter(|code| needs(code) && !has(code)).collect();
            if !lacking.is_empty() {
                missing.push(format!("  {text:?} ({}, test `{test}`): {}", list.file, lacking.join(", ")));
            }
        }
    }
    Ok(Checked { strings, languages: every.len(), missing })
}

/// The language of the catalog at `path`, in lowercase as `craft-i18n` names it. `None` for a code that it
/// keeps for itself and reads no catalog for.
fn code(path: &str) -> Option<String> {
    let code = path.rsplit('/').next()?.strip_suffix(".tsv")?.to_ascii_lowercase();
    (!["en", "pseudo"].contains(&code.as_str())).then_some(code)
}

/// The translation of each row, by its context and its English text.
type Rows = HashMap<(String, String), String>;

/// The translation in the catalog of `code`, else in the one of the language it is a region of.
fn translation<'a>(rows: &'a HashMap<String, Rows>, code: &str, context: &str, text: &str) -> Option<&'a str> {
    let key = (context.to_owned(), text.to_owned());
    let region = |r: &str| (r.len() == 2 && r.bytes().all(|c| c.is_ascii_alphabetic())) || (r.len() == 3 && r.bytes().all(|c| c.is_ascii_digit()));
    let parent = code.rsplit_once('-').filter(|(_, r)| region(r)).map(|(parent, _)| parent);
    [Some(code), parent].into_iter().flatten().find_map(|code| rows.get(code)?.get(&key)).map(String::as_str)
}

/// The lines of a catalog, without a byte order mark before the first one.
pub(super) fn lines_of(text: &str) -> impl Iterator<Item = &str> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line))
}

/// The rows of a catalog that the app keeps, the first of two with the same context and English text.
fn rows_of(text: &str) -> Rows {
    let mut rows = Rows::new();
    for (key, translation) in lines_of(text).filter(|line| !line.starts_with('#')).filter_map(row) {
        rows.entry(key).or_insert(translation);
    }
    rows
}

/// The context and the English text of a row, and its translation. `None` when `craft-i18n` drops the row:
/// it has other than three columns, a control character, an unknown escape or an empty column, the
/// translation has other placeholders or another ending `…` than the English text, or no message can be
/// matched with its template.
pub(super) fn row(line: &str) -> Option<((String, String), String)> {
    let columns: Vec<&str> = line.split('\t').collect();
    let [context, source, translation] = columns[..] else { return None };
    if line.chars().any(|c| c != '\t' && (c.is_control() || c == '\u{feff}')) {
        return None;
    }
    let (context, source, translation) = (column(context)?, column(source)?, column(translation)?);
    if source.is_empty() || translation.is_empty() {
        return None;
    }
    // The rows of these contexts have other rules, and no list needs one.
    let other = ["@id", "@plural", "@msgplural"].contains(&context.as_str());
    let agrees = placeholders(&source) == placeholders(&translation) && source.ends_with('…') == translation.ends_with('…');
    let kept = other || (agrees && (context != "@msg" || matchable(&source)));
    kept.then_some(((context, source), translation))
}

/// The English text of the row of a message that is not a format string.
fn doubled(message: &str) -> String {
    message.replace('{', "{{").replace('}', "}}")
}

/// Whether a message can be matched with this template: it has literal text, and text between any two
/// placeholders. `{{` and `}}` are literal braces, and so is a `{` that nothing closes.
fn matchable(template: &str) -> bool {
    let (mut rest, mut literal, mut after_placeholder) = (template, false, false);
    while let Some(c) = rest.chars().next() {
        let doubled = rest.starts_with("{{") || rest.starts_with("}}");
        let closed = if c == '{' && !doubled { rest.find('}') } else { None };
        if let Some(end) = closed {
            if after_placeholder {
                return false;
            }
            after_placeholder = true;
            rest = &rest[end + 1..];
        } else {
            (literal, after_placeholder) = (true, false);
            rest = &rest[if doubled { 2 } else { c.len_utf8() }..];
        }
    }
    literal
}

/// A column with its escapes read.
fn column(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        out.push(match c {
            '\\' => match chars.next()? {
                'n' => '\n',
                't' => '\t',
                '\\' => '\\',
                _ => return None,
            },
            c => c,
        });
    }
    Some(out)
}

/// The `{name}` placeholders of `text`, sorted.
fn placeholders(text: &str) -> Vec<&str> {
    let (mut names, mut rest) = (vec![], text);
    while let Some((name, after)) = rest.split_once('{').and_then(|(_, after)| after.split_once('}')) {
        names.push(name);
        rest = after;
    }
    names.sort_unstable();
    names
}

/// A value written in a source.
#[derive(Debug, PartialEq, Eq)]
enum Value {
    Text(String),
    /// An array or a tuple.
    List(Vec<Value>),
    /// Any other code, as it is written.
    Other(String),
}

pub(super) struct Source<'a> {
    pub(super) path: &'a str,
    pub(super) src: &'a str,
    pub(super) m: Vec<u8>,
}

impl<'a> Source<'a> {
    pub(super) fn new(path: &'a str, src: &'a str) -> Source<'a> {
        Source { path, src, m: mask(src) }
    }

    /// The body of the function `name`.
    pub(super) fn function(&self, name: &str) -> Option<Span> {
        let m = &self.m;
        let items = words(m, b"fn", 0, m.len()).into_iter().filter_map(|at| item_at(m, at));
        items.into_iter().find(|(found, ..)| *found == name.as_bytes()).map(|(_, _, open, close)| (open, close))
    }

    fn strings(&self, list: &List, not_messages: &[String]) -> Result<Vec<String>, String> {
        let found = match list.strings {
            Strings::Const(name, pick) => texts(&self.value(name, None)?, pick)?,
            Strings::Local(name, pick) => texts(&self.value(name, Some(list.test.1))?, pick)?,
            Strings::Messages(helper) => self.messages(helper, not_messages),
            Strings::Literal(text) => {
                let (from, to) = self.function(list.test.1).unwrap_or_default();
                let written = literals_in(self.src.as_bytes(), &self.m, from, to);
                written.iter().any(|found| *found == text.as_bytes()).then(|| text.to_owned()).into_iter().collect()
            }
        };
        if found.is_empty() { Err("found no strings to check".into()) } else { Ok(found) }
    }

    /// The value of the constant `name`, or of the local `name` of the function `within`.
    fn value(&self, name: &str, within: Option<&str>) -> Result<Value, String> {
        let m = &self.m;
        let span = match within {
            None => Some((0, m.len())),
            Some(function) => self.function(function),
        };
        let keyword: &[u8] = if within.is_some() { b"let" } else { b"const" };
        let defined = span.and_then(|(from, to)| {
            let named = |&at: &usize| words(m, keyword, from, at).last().is_some_and(|k| skip_ws(m, k + keyword.len()) == at);
            let at = words(m, name.as_bytes(), from, to).into_iter().find(named)?;
            let start = at + m[at..to].iter().position(|&c| c == b'=')? + 1;
            Some((start, end_of(m, start, to)?))
        });
        let (from, to) = defined.ok_or_else(|| format!("`{name}` is not defined"))?;
        Ok(self.read(from, to))
    }

    /// The value written in `from..to`.
    fn read(&self, from: usize, to: usize) -> Value {
        let m = &self.m;
        let (start, to) = unborrowed(m, (from, to));
        if let Some(text) = self.text(start, to) {
            return Value::Text(text);
        }
        if start < to && matches!(m[start], b'[' | b'(') && matching(m, start) == Some(to - 1) {
            let parts = split_args(m, start + 1, to - 1);
            return Value::List(parts.into_iter().filter(|&(a, b)| !m[a..b].trim_ascii().is_empty()).map(|(a, b)| self.read(a, b)).collect());
        }
        Value::Other(self.src.get(start..to).unwrap_or_default().to_owned())
    }

    /// The string literal, raw or not, that is all of `from..to`.
    pub(super) fn text(&self, from: usize, to: usize) -> Option<String> {
        let m = self.m.get(from..to)?;
        let raw = m.strip_prefix(b"r");
        let hashes = raw.map_or(0, |rest| rest.iter().take_while(|&&c| c == b'#').count());
        let open = usize::from(raw.is_some()) + hashes;
        let close = open + 1 + m.get(open + 1..)?.iter().position(|&c| c == b'"')?;
        if m[open] != b'"' || close + 1 + hashes != m.len() {
            return None;
        }
        let body = self.src.get(from + open + 1..from + close)?;
        Some(if raw.is_some() { body.to_owned() } else { unescape(body) })
    }

    /// The templates of the messages that calls of `helper` outside tests write out. As in the scan of the
    /// interface's tests, a text without a word, the name of a key in backticks and one of `not_messages`
    /// are not messages.
    fn messages(&self, helper: &str, not_messages: &[String]) -> Vec<String> {
        let m = &self.m;
        let is_message = |text: &String| {
            let word = text.as_bytes().windows(3).any(|w| w.iter().all(u8::is_ascii_lowercase));
            let key = text.len() > 1 && text.starts_with('`') && text.ends_with('`') && !text.contains(' ');
            word && !key && !not_messages.contains(text)
        };
        let regions = test_regions(self.path, m, &tests_in(m));
        let calls = calls_at(m, 0, m.len()).into_iter().filter(|(at, name, method)| name == helper && !method && !in_regions(&regions, *at));
        let message = |(at, ..): (usize, String, bool)| {
            let open = at + m[at..].iter().position(|&c| c == b'(')?;
            let (from, to) = unborrowed(m, *split_args(m, open + 1, matching(m, open)?).get(1)?);
            if let Some(text) = self.text(from, to) {
                return Some(text).filter(is_message).map(|text| doubled(&text));
            }
            let open = m[from..to].strip_prefix(b"format!").map(|_| skip_ws(m, from + "format!".len()))?;
            let (from, to) = unborrowed(m, *split_args(m, open + 1, matching(m, open)?).first()?);
            self.text(from, to).filter(is_message).map(|text| template(&text))
        };
        calls.filter_map(message).collect()
    }
}

/// The `;` that ends the statement whose value starts at `from`.
fn end_of(m: &[u8], from: usize, to: usize) -> Option<usize> {
    let mut i = from;
    while i < to {
        i = match m[i] {
            b';' => return Some(i),
            b'(' | b'[' | b'{' => matching(m, i)? + 1,
            _ => i + 1,
        };
    }
    None
}

/// A format string as the English text of its row: a placeholder without its format, and one without a name
/// as `{_1}`, `{_2}` and so on.
fn template(format: &str) -> String {
    let (mut out, mut rest, mut unnamed) = (String::new(), format, 0);
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        if let Some(after) = after.strip_prefix('{') {
            out.push_str("{{");
            rest = after;
            continue;
        }
        let Some((inside, after)) = after.split_once('}') else {
            out.push('{');
            rest = after;
            continue;
        };
        let name = inside.split(':').next().unwrap_or_default();
        if name.is_empty() {
            unnamed += 1;
            out.push_str(&format!("{{_{unnamed}}}"));
        } else {
            out.push_str(&format!("{{{name}}}"));
        }
        rest = after;
    }
    out + rest
}

/// The strings that `pick` takes from `value`.
fn texts(value: &Value, pick: Pick) -> Result<Vec<String>, String> {
    let parts = |paths: Vec<String>| -> Vec<String> { paths.iter().flat_map(|path| path.split(" › ")).map(str::to_owned).collect() };
    let field = |at: usize| match value {
        Value::List(rows) => rows
            .iter()
            .map(|row| match row {
                Value::List(fields) => fields.get(at).ok_or_else(|| format!("a row has no field {at}")).and_then(|field| texts(field, Pick::All)),
                other => Err(format!("not a row of strings: {}", other.show())),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(|rows| rows.concat()),
        other => Err(format!("not a list of rows: {}", other.show())),
    };
    match pick {
        Pick::All => match value {
            Value::Text(text) => Ok(vec![text.clone()]),
            Value::List(values) => Ok(values.iter().map(|value| texts(value, Pick::All)).collect::<Result<Vec<_>, _>>()?.concat()),
            other @ Value::Other(_) => Err(format!("write the string out, so that this step can look it up: {}", other.show())),
        },
        Pick::Field(at) => field(at),
        Pick::PathField(at) => field(at).map(parts),
        Pick::Path => texts(value, Pick::All).map(parts),
    }
}

impl Value {
    fn show(&self) -> String {
        match self {
            Value::Text(text) => format!("{text:?}"),
            Value::List(values) => format!("a list of {}", values.len()),
            Value::Other(code) => format!("`{}`", code.lines().next().unwrap_or_default()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TESTS: &str = r#"
/// Strings of the dialogs.
const UI_STRINGS: &[(&str, &[&str])] = &[
    // const UI_STRINGS: in a comment
    ("fonts", &["Install {family}", "Cap Height"]),
    ("notes", &["How colors outside the \"gamut\" are \
        separated."]),
];
#[test]
fn strings() {
    for (family, keys) in UI_STRINGS {}
}
#[test]
fn question() {
    let words = ["Toolbar", r"C:\Fonts"];
    let recovery = "{saving} failed: {e}";
}
const COMPLETE_MESSAGES: &[&str] = &["de"];
const NOT_MESSAGES: &[&str] = &["quit"];
"#;
    const DE: &str =
        "# German\n\tInstall {family}\t{family} installieren\n\tCap Height\tVersalhöhe\n\tHow colors outside the \"gamut\" are separated.\tWie\n";
    const LO: &str = "\tInstall {family}\tຕິດຕັ້ງ {family}\n\tCap Height\tຄວາມສູງ\n\tHow colors outside the \"gamut\" are separated.\tວິທີ\n";

    const UI_STRINGS: List = List {
        test: (I18N_TESTS, "strings"),
        file: I18N_TESTS,
        strings: Strings::Const("UI_STRINGS", Pick::Field(1)),
        contexts: &[""],
        needs: Needs::Rows,
        except: &[],
    };

    fn owned(files: &[(&str, &str)]) -> Vec<(String, String)> {
        files.iter().map(|(path, text)| (path.to_string(), text.to_string())).collect()
    }

    /// What `lists` miss in catalogs given as (code, text), with [`TESTS`] and `sources`.
    fn missing(lists: &[List], sources: &[(&str, &str)], catalogs: &[(&str, &str)]) -> Vec<String> {
        let sources = [owned(&[(I18N_TESTS, TESTS)]), owned(sources)].concat();
        let catalogs: Vec<_> = catalogs.iter().map(|(code, text)| (format!("{CATALOGS}{code}.tsv"), text.to_string())).collect();
        check(lists, &sources, &catalogs).unwrap().missing
    }

    #[test]
    fn a_catalog_without_the_row_of_a_listed_string_is_reported() {
        let full = [("de", DE), ("lo", LO)];
        let catalogs = full.map(|(code, text)| (format!("{CATALOGS}{code}.tsv"), text.to_string()));
        let checked = check(&[UI_STRINGS], &owned(&[(I18N_TESTS, TESTS)]), &catalogs).unwrap();
        assert_eq!(checked, Checked { strings: 3, languages: 2, missing: vec![] });
        let without = LO.replace("\tCap Height\t", "\tCap height\t");
        assert_eq!(missing(&[UI_STRINGS], &[], &[("de", DE), ("lo", &without)]), [format!("  \"Cap Height\" ({I18N_TESTS}, test `strings`): lo")]);
        // The English text of the row is another spelling of the string.
        let spelled = without.replace("How colors", "How colours");
        let found = missing(&[UI_STRINGS], &[], &[("de", &spelled), ("lo", &spelled)]);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[1].contains("How colors outside the") && found[1].ends_with(": de, lo"), "{found:?}");
    }

    #[test]
    fn a_row_that_the_app_drops_or_reads_as_a_comment_does_not_count() {
        for (row, kept) in [
            ("\tCap Height\tVersalhöhe", true),
            ("\tCap Height\tVersalhöhe\r", true),
            ("#\tCap Height\tVersalhöhe", false),
            ("menu\tCap Height\tVersalhöhe", false),
            ("\tCap Height\t", false),
            ("\tCap Height\tVersalhöhe\tMore", false),
            ("\tCap Height\tVersalhöhe {n}", false),
            ("\tCap Height\tVersalhöhe…", false),
            ("\tCap Height\tVersal\\höhe", false),
        ] {
            let catalog = DE.replace("\tCap Height\tVersalhöhe", row);
            assert_eq!(missing(&[UI_STRINGS], &[], &[("de", &catalog)]).is_empty(), kept, "{row:?}");
        }
    }

    #[test]
    fn a_region_uses_the_rows_of_its_language_and_a_script_does_not() {
        assert!(missing(&[UI_STRINGS], &[], &[("de", DE), ("en", ""), ("pseudo", "")]).is_empty(), "the app reads no such catalogs");
        assert!(missing(&[UI_STRINGS], &[], &[("DE", DE), ("de", "")]).is_empty(), "the app reads the first of the two");
        assert!(missing(&[UI_STRINGS], &[], &[("de", DE), ("de-at", "")]).is_empty());
        let found = missing(&[UI_STRINGS], &[], &[("de", DE), ("de-latn", "")]);
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(found.iter().all(|line| line.ends_with(": de-latn")), "{found:?}");
    }

    #[test]
    fn a_file_type_counts_with_either_row_and_the_format_names_are_left_out() {
        let list = || List {
            test: (I18N_TESTS, "strings"),
            file: "crates/x/save.rs",
            strings: Strings::Const("FILE_TYPES", Pick::Field(0)),
            contexts: &["file-filter", ""],
            needs: Needs::Rows,
            except: &["CSS"],
        };
        let save = "use a::FILE_TYPES;\npub(crate) const FILE_TYPES: &[(&str, &[&str])] = &[(\"Libraries\", other::EXTS), (\"Presets\", &[\"x\"]), (\"CSS\", &[\"css\"])];\n";
        let source = [("crates/x/save.rs", save)];
        assert!(missing(&[list()], &source, &[("de", "file-filter\tLibraries\tBibliotheken\n\tPresets\tVorgaben\n")]).is_empty());
        let found = missing(&[list()], &source, &[("de", "menu\tLibraries\tBibliotheken\n\tPresets\tVorgaben\n")]);
        assert_eq!(found, ["  \"Libraries\" (crates/x/save.rs, test `strings`): de"]);
    }

    #[test]
    fn only_the_languages_with_messages_need_the_rows_of_messages() {
        let banner = "const BANNER: &str = \"banner\";\nfn mark() -> Result<()> {\n    Err(bad(BANNER, \"turn on {one} side\"))?;\n    Err(bad(BANNER, &format!(\"`{key:?}` is {} of {}\", a, b)))?;\n    Err(bad(BANNER, e))?;\n    Err(bad(BANNER, \"No ID\"))?;\n    Err(bad(BANNER, \"`side`\"))?;\n    Err(bad(BANNER, \"quit\"))\n}\n#[cfg(test)]\nmod tests {\n    fn t() { bad(BANNER, \"only a test\"); }\n}\n";
        let list =
            |strings, file| List { test: (I18N_TESTS, "question"), file, strings, contexts: &["@msg"], needs: Needs::MessageRows, except: &[] };
        let lists = || [list(Strings::Messages("bad"), "crates/x/banner.rs"), list(Strings::Local("recovery", Pick::All), I18N_TESTS)];
        let source = [("crates/x/banner.rs", banner)];
        let de = "@msg\tturn on {{one}} side\tAn {{one}}\n@msg\t`{key}` is {_1} of {_2}\t`{key}` ist {_1} von {_2}\n@msg\t{saving} failed: {e}\t{saving}: {e}\n";
        assert!(missing(&lists(), &source, &[("de", de), ("lo", "")]).is_empty());
        let found = missing(&lists(), &source, &[("de", ""), ("lo", "")]);
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(found.iter().all(|line| line.ends_with(": de")), "{found:?}");
    }

    #[test]
    fn a_message_needs_a_template_that_can_be_matched_and_a_question_another_text() {
        let list = |needs| List {
            test: (I18N_TESTS, "question"),
            file: "crates/x/ask.rs",
            strings: Strings::Const("QUESTION", Pick::All),
            contexts: &["@msg"],
            needs,
            except: &[],
        };
        let found = |needs, text: &str, translation: &str| {
            let source = format!("pub const QUESTION: &str = {text:?};\n");
            missing(&[list(needs)], &[("crates/x/ask.rs", &source)], &[("DE", &format!("@msg\t{text}\t{translation}\n"))]).len()
        };
        assert_eq!(found(Needs::MessageRows, "Off?", "Off?"), 0);
        assert_eq!(found(Needs::TranslatedMessages, "Off?", "Off?"), 1);
        assert_eq!(found(Needs::TranslatedMessages, "Off?", "Aus?"), 0);
        let source = [("crates/x/ask.rs", "const QUESTION: &str = \"Off {x}?\";\n")];
        assert!(missing(&[list(Needs::TranslatedMessages)], &source, &[("de", "@msg\tOff {{x}}?\tAus {{x}}?\n")]).is_empty());
        for (text, rows) in [("{a} of {b}", 0), ("{{{a}}}{b}", 0), ("{a}, {{b}}", 0), ("Size {a}{b}", 1), ("{a}", 1), ("{a} {", 0)] {
            assert_eq!(found(Needs::MessageRows, text, text), rows, "{text}");
        }
    }

    #[test]
    fn a_message_row_that_an_earlier_one_hides_is_reported() {
        let hidden = |rows: &str| hidden_rows("de.tsv", rows);
        assert_eq!(
            hidden("@msg\tno swatch {n}\tkein Feld {n}\r\n@msg\tno brush {n}\tkein Pinsel {n}\n@msg\tno swatch {name}\tFeld {name} fehlt\n"),
            ["  de.tsv:3: \"no swatch {name}\", after \"no swatch {n}\" on line 1"]
        );
        // A byte order mark before the first row.
        assert_eq!(hidden("\u{feff}@msg\tno swatch {n}\tkein Feld {n}\n@msg\tno swatch {name}\tFeld {name} fehlt\n").len(), 1);
        // Each of them after the first one.
        assert_eq!(hidden("@msg\t{a}: {b}\t{a}: {b}\n@msg\t{b}: {a}\t{b}: {a}\n@msg\t{path}: {e}\t{path}: {e}\n").len(), 2);
        for (second, why) in [
            ("@msg\tno swatch {n}\tFeld {n} fehlt", "one English text"),
            ("@msg\tno swatch {{name}}\tkein {{name}}", "braces of the text"),
            ("@msg\tno swatch '{name}'\tkein Feld '{name}'", "another text"),
            ("\tno swatch {name}\tkein Feld {name}", "no message row"),
            ("#@msg\tno swatch {name}\tkein Feld {name}", "a comment"),
            ("@msg\tno swatch {name}\tkein Feld", "the app drops the row"),
        ] {
            assert_eq!(hidden(&format!("@msg\tno swatch {{n}}\tkein Feld {{n}}\n{second}\n")), Vec::<String>::new(), "{why}");
        }
        // One name for two places asks for the same text in both.
        assert!(hidden("@msg\t{a} and {a}\t{a} und {a}\n@msg\t{a} and {b}\t{a} und {b}\n").is_empty());
    }

    #[test]
    fn a_string_that_the_test_writes_itself_needs_a_row() {
        let list = |text| [List { test: (I18N_TESTS, "question"), strings: Strings::Literal(text), ..UI_STRINGS }];
        assert_eq!(missing(&list("Toolbar"), &[], &[("de", "")]).len(), 1);
        assert!(missing(&list("Toolbar"), &[], &[("de", "\tToolbar\tLeiste\n")]).is_empty());
        let de = [(format!("{CATALOGS}de.tsv"), DE.to_owned())];
        let gone = check(&list("Tools"), &owned(&[(I18N_TESTS, TESTS)]), &de).unwrap_err();
        assert!(gone.ends_with("found no strings to check"), "{gone}");
    }

    #[test]
    fn each_part_of_a_path_and_each_word_of_a_local_needs_a_row() {
        let list = |strings, file| List { test: (I18N_TESTS, "question"), file, strings, contexts: &[""], needs: Needs::Rows, except: &[] };
        let palette =
            "const PATH: &str = \"Window › Panel\";\nconst CONTEXTS: &[(&str, &str)] = &[(\"file.open\", \"File › Open\"), (\"x\", \"Panel\")];\n";
        let source = [("crates/x/palette.rs", palette)];
        let lists = [
            list(Strings::Const("PATH", Pick::Path), "crates/x/palette.rs"),
            list(Strings::Const("CONTEXTS", Pick::PathField(1)), "crates/x/palette.rs"),
            list(Strings::Local("words", Pick::All), I18N_TESTS),
        ];
        let found = missing(&lists, &source, &[("de", "\tPanel\tBedienfeld\n\tToolbar\tLeiste\n")]);
        let texts: Vec<&str> = found.iter().filter_map(|line| line.trim_start().split(" (").next()).collect();
        assert_eq!(texts, ["\"Window\"", "\"File\"", "\"Open\"", "\"C:\\\\Fonts\""]);
    }

    #[test]
    fn a_list_that_cannot_be_read_is_an_error() {
        let error = |list: List, tests: &str, catalogs: &[(String, String)]| check(&[list], &owned(&[(I18N_TESTS, tests)]), catalogs).unwrap_err();
        let de = [(format!("{CATALOGS}de.tsv"), DE.to_owned())];
        let built = TESTS.replace("\"Cap Height\"", "crate::CAP");
        assert!(error(UI_STRINGS, &built, &de).ends_with("`crate::CAP`"));
        let renamed = TESTS.replace("const UI_STRINGS", "const STRINGS");
        assert!(error(UI_STRINGS, &renamed, &de).ends_with("`UI_STRINGS` is not defined"));
        let removed = TESTS.replace("fn strings()", "fn others()");
        assert!(error(UI_STRINGS, &removed, &de).contains("has no test `strings`"));
        let empty = List { strings: Strings::Messages("bad"), ..UI_STRINGS };
        assert!(error(empty, TESTS, &de).ends_with("found no strings to check"));
        let unknown = TESTS.replace("&[\"de\"]", "&[\"de\", \"xx\"]");
        assert!(error(UI_STRINGS, &unknown, &de).contains("names `xx`"));
        assert!(error(UI_STRINGS, TESTS, &[]).contains("no catalogs"));
    }
}
